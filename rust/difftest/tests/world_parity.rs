//! Differential parity for the world.c trace core: the frozen C reference
//! (cref/world_ref.c) vs quakecore::world. Both take the same hull_t + points
//! and must produce bit-identical contents / traces. Covered: box-hull setup,
//! box-hull traces (the path every non-BSP entity uses), and random synthetic
//! clipnode trees (broad structural coverage the box hull alone can't reach).

mod common;

use quakecore::ffi::{dclipnode_t, hull_t, mplane_t, trace_t};
use quakecore::world;
use std::ffi::c_int;

extern "C" {
    fn SV_InitBoxHull();
    fn SV_HullForBox(mins: *const f32, maxs: *const f32) -> *mut hull_t;
    fn SV_HullPointContents(hull: *mut hull_t, num: c_int, p: *const f32) -> c_int;
    fn SV_RecursiveHullCheck(
        hull: *mut hull_t,
        num: c_int,
        p1f: f32,
        p2f: f32,
        p1: *const f32,
        p2: *const f32,
        trace: *mut trace_t,
    ) -> c_int;
}

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
    /// float in [-range, range]
    fn frange(&mut self, range: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        ((t * 2.0 - 1.0) * range as f64) as f32
    }
}

fn fresh_trace(end: [f32; 3]) -> trace_t {
    let mut t: trace_t = unsafe { std::mem::zeroed() };
    t.fraction = 1.0;
    t.allsolid = 1; // true — matches SV_ClipMoveToEntity's default
    t.endpos = end;
    t
}

/// compare the result-bearing fields of two traces bit-for-bit (ent is never
/// set by the trace core, so it is excluded)
fn assert_trace_eq(c: &trace_t, r: &trace_t, ctx: &str) {
    assert_eq!(c.allsolid, r.allsolid, "{ctx}: allsolid");
    assert_eq!(c.startsolid, r.startsolid, "{ctx}: startsolid");
    assert_eq!(c.inopen, r.inopen, "{ctx}: inopen");
    assert_eq!(c.inwater, r.inwater, "{ctx}: inwater");
    assert_eq!(c.fraction.to_bits(), r.fraction.to_bits(), "{ctx}: fraction");
    for k in 0..3 {
        assert_eq!(c.endpos[k].to_bits(), r.endpos[k].to_bits(), "{ctx}: endpos[{k}]");
        assert_eq!(
            c.plane.normal[k].to_bits(),
            r.plane.normal[k].to_bits(),
            "{ctx}: plane.normal[{k}]"
        );
    }
    assert_eq!(c.plane.dist.to_bits(), r.plane.dist.to_bits(), "{ctx}: plane.dist");
}

#[test]
fn box_hull_setup_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap(); // C box_hull is a shared static
    let mut rng = Rng::new(0xB0C5);
    for _ in 0..5_000 {
        let mn = [rng.frange(500.0), rng.frange(500.0), rng.frange(500.0)];
        let mx = [
            mn[0] + rng.frange(500.0).abs(),
            mn[1] + rng.frange(500.0).abs(),
            mn[2] + rng.frange(500.0).abs(),
        ];
        unsafe {
            SV_InitBoxHull();
            let c = &*SV_HullForBox(mn.as_ptr(), mx.as_ptr());
            world::sv_init_box_hull();
            let r = &*world::sv_hull_for_box(mn.as_ptr(), mx.as_ptr());
            assert_eq!(c.firstclipnode, r.firstclipnode);
            assert_eq!(c.lastclipnode, r.lastclipnode);
            for i in 0..6isize {
                let cn = &*c.clipnodes.offset(i);
                let rn = &*r.clipnodes.offset(i);
                assert_eq!(cn.planenum, rn.planenum, "clipnode[{i}].planenum");
                assert_eq!(cn.children, rn.children, "clipnode[{i}].children");
                let cp = &*c.planes.offset(i);
                let rp = &*r.planes.offset(i);
                assert_eq!(cp.type_, rp.type_, "plane[{i}].type");
                assert_eq!(cp.dist.to_bits(), rp.dist.to_bits(), "plane[{i}].dist");
                for k in 0..3 {
                    assert_eq!(
                        cp.normal[k].to_bits(),
                        rp.normal[k].to_bits(),
                        "plane[{i}].normal[{k}]"
                    );
                }
            }
        }
    }
    eprintln!("box_hull_setup_parity: 5000 box hulls bit-exact");
}

#[test]
fn box_hull_trace_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x7ACE);
    unsafe { SV_InitBoxHull() };
    for _ in 0..100_000 {
        // a box somewhere near the origin
        let half = [
            1.0 + rng.frange(200.0).abs(),
            1.0 + rng.frange(200.0).abs(),
            1.0 + rng.frange(200.0).abs(),
        ];
        let mn = [-half[0], -half[1], -half[2]];
        let mx = half;
        // build the (shared) box hull once via C; both sides read it
        let hull = unsafe { SV_HullForBox(mn.as_ptr(), mx.as_ptr()) };

        let p1 = [rng.frange(400.0), rng.frange(400.0), rng.frange(400.0)];
        let p2 = [rng.frange(400.0), rng.frange(400.0), rng.frange(400.0)];

        unsafe {
            let fc = (*hull).firstclipnode;
            let mut tc = fresh_trace(p2);
            let rc_c = SV_RecursiveHullCheck(hull, fc, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut tc);
            let mut tr = fresh_trace(p2);
            let rc_r =
                world::sv_recursive_hull_check(hull, fc, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut tr);
            assert_eq!(rc_c, rc_r, "box trace return");
            assert_trace_eq(&tc, &tr, "box trace");

            // point contents over the box too
            let pp = [rng.frange(400.0), rng.frange(400.0), rng.frange(400.0)];
            let cc = SV_HullPointContents(hull, fc, pp.as_ptr());
            let cr = world::sv_hull_point_contents(hull, fc, pp.as_ptr());
            assert_eq!(cc, cr, "box point contents");
        }
    }
    eprintln!("box_hull_trace_parity: 100000 box traces bit-exact");
}

#[test]
fn synthetic_hull_trace_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x5EED);
    for _ in 0..60_000 {
        let nclip = 1 + (rng.u32() % 16) as usize;
        let mut clip: Vec<dclipnode_t> = Vec::with_capacity(nclip);
        let mut planes: Vec<mplane_t> = Vec::with_capacity(nclip);
        for i in 0..nclip {
            let mut pl: mplane_t = unsafe { std::mem::zeroed() };
            let r = rng.u32() % 4;
            if r < 3 {
                pl.type_ = r as u8; // axis-aligned (type < 3)
                pl.normal[r as usize] = 1.0;
            } else {
                pl.type_ = 3; // general normal (exercises the DotProduct path)
                pl.normal = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
            }
            pl.dist = rng.frange(1000.0);
            planes.push(pl);

            let mut cn: dclipnode_t = unsafe { std::mem::zeroed() };
            cn.planenum = i as c_int;
            for s in 0..2 {
                // child is a leaf (negative contents) or a node STRICTLY below
                // (i+1..nclip) so traversal always terminates at a leaf
                if i + 1 >= nclip || rng.u32() % 2 == 0 {
                    cn.children[s] = -(1 + (rng.u32() % 3) as i16); // -1/-2/-3
                } else {
                    let lo = (i + 1) as u32;
                    cn.children[s] = (lo + rng.u32() % (nclip as u32 - lo)) as i16;
                }
            }
            clip.push(cn);
        }

        let mut hull: hull_t = unsafe { std::mem::zeroed() };
        hull.clipnodes = clip.as_mut_ptr();
        hull.planes = planes.as_mut_ptr();
        hull.firstclipnode = 0;
        hull.lastclipnode = (nclip - 1) as c_int;
        let hp: *mut hull_t = &mut hull;

        for _ in 0..3 {
            let p1 = [rng.frange(1500.0), rng.frange(1500.0), rng.frange(1500.0)];
            let p2 = [rng.frange(1500.0), rng.frange(1500.0), rng.frange(1500.0)];
            unsafe {
                let mut tc = fresh_trace(p2);
                let rc_c =
                    SV_RecursiveHullCheck(hp, 0, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut tc);
                let mut tr = fresh_trace(p2);
                let rc_r =
                    world::sv_recursive_hull_check(hp, 0, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut tr);
                assert_eq!(rc_c, rc_r, "synthetic trace return (nclip={nclip})");
                assert_trace_eq(&tc, &tr, "synthetic trace");

                let pp = [rng.frange(1500.0), rng.frange(1500.0), rng.frange(1500.0)];
                assert_eq!(
                    SV_HullPointContents(hp, 0, pp.as_ptr()),
                    world::sv_hull_point_contents(hp, 0, pp.as_ptr()),
                    "synthetic point contents"
                );
            }
        }
    }
    eprintln!("synthetic_hull_trace_parity: 60000 hulls x3 traces bit-exact");
}
