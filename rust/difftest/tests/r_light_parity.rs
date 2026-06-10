//! Differential parity for the r_light.c cores: the frozen C reference
//! (cref/r_light_ref.c) vs quakecore::r_light, over fuzzed lightstyle tables
//! and random synthetic lightmapped BSP trees — the renderer front-end's
//! first byte-exact safety net (RASTERIZER_FRONTEND_DECISION.md Option A).
//! Covered: R_AnimateLight (style-string animation), R_LightPoint /
//! RecursiveLightPoint (lightmap sampling down the BSP), and R_MarkLights
//! (dynamic-light surface marking).

use quakecore::ffi::{dlight_t, lightstyle_t, mnode_t, mplane_t, msurface_t, mtexinfo_t};
use quakecore::r_light;
use std::ffi::{c_double, c_int};

extern "C" {
    fn Ref_R_AnimateLight(cltime: c_double, styles: *const lightstyle_t, stylevalue: *mut c_int);
    fn Ref_R_MarkLights(
        light: *const dlight_t,
        bit: c_int,
        node: *mut mnode_t,
        surfaces: *mut msurface_t,
        dlightframecount: c_int,
    );
    fn Ref_R_LightPoint(
        p: *const f32,
        nodes: *const mnode_t,
        surfaces: *const msurface_t,
        stylevalue: *const c_int,
        has_lightdata: c_int,
        ambientlight: c_int,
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

#[test]
fn animate_light_parity() {
    let mut rng = Rng::new(0x11A_7E57);
    for round in 0..50_000 {
        let mut styles: Vec<lightstyle_t> = Vec::with_capacity(64);
        for _ in 0..64 {
            let mut st: lightstyle_t = unsafe { std::mem::zeroed() };
            st.length = (rng.u32() % 64) as c_int; // 0 exercises the 256 path
            for k in 0..64 {
                // mostly the real 'a'..='z' range, occasionally arbitrary
                // printable bytes (a hostile server controls these strings)
                st.map[k] = if rng.u32() % 8 == 0 {
                    (rng.u32() % 96 + 32) as i8
                } else {
                    (b'a' + (rng.u32() % 26) as u8) as i8
                };
            }
            styles.push(st);
        }
        // cl.time is non-negative for the life of a connection
        let time = (rng.u32() as f64 / u32::MAX as f64) * 1.0e6;

        let mut out_c = [0 as c_int; 64];
        let mut out_r = [0 as c_int; 64];
        unsafe {
            Ref_R_AnimateLight(time, styles.as_ptr(), out_c.as_mut_ptr());
            r_light::animate_light(time, styles.as_ptr(), out_r.as_mut_ptr());
        }
        assert_eq!(out_c, out_r, "round {round}, time {time}");
    }
    eprintln!("animate_light_parity: 50000 style tables bit-exact");
}

/// A synthetic lightmapped BSP: nodes whose children are either leaves
/// (contents < 0) or strictly-later nodes (so traversal terminates), each
/// node owning a slice of surfaces with texinfo + lightmap samples.
struct SynthTree {
    nodes: Vec<mnode_t>,
    leaves: Vec<mnode_t>,
    surfaces: Vec<msurface_t>,
    _texinfos: Vec<mtexinfo_t>,
    _planes: Vec<mplane_t>,
    _lightmaps: Vec<Vec<u8>>,
}

fn build_tree(rng: &mut Rng) -> SynthTree {
    let nnodes = 1 + (rng.u32() % 16) as usize;

    let mut planes: Vec<mplane_t> = Vec::with_capacity(nnodes);
    for _ in 0..nnodes {
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        let r = rng.u32() % 4;
        if r < 3 {
            pl.type_ = r as u8;
            pl.normal[r as usize] = 1.0;
        } else {
            pl.type_ = 3;
            pl.normal = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
        }
        pl.dist = rng.frange(1000.0);
        planes.push(pl);
    }

    // surfaces with lightmaps
    let mut texinfos: Vec<mtexinfo_t> = Vec::new();
    let mut lightmaps: Vec<Vec<u8>> = Vec::new();
    let mut surfaces: Vec<msurface_t> = Vec::new();
    let mut node_surf_ranges: Vec<(u16, u16)> = Vec::new();
    for _ in 0..nnodes {
        let first = surfaces.len() as u16;
        let count = (rng.u32() % 5) as u16; // 0..=4 surfaces per node
        for _ in 0..count {
            let mut ti: mtexinfo_t = unsafe { std::mem::zeroed() };
            for axis in 0..2 {
                ti.vecs[axis] = [
                    rng.frange(1.0),
                    rng.frange(1.0),
                    rng.frange(1.0),
                    rng.frange(1000.0),
                ];
            }
            texinfos.push(ti);

            let mut s: msurface_t = unsafe { std::mem::zeroed() };
            s.flags = if rng.u32() % 4 == 0 { 0x20 } else { 0 }; // SURF_DRAWTILED
            s.texturemins = [
                ((rng.u32() % 64) as i16 - 32) * 16,
                ((rng.u32() % 64) as i16 - 32) * 16,
            ];
            s.extents = [
                (1 + rng.u32() % 16) as i16 * 16,
                (1 + rng.u32() % 16) as i16 * 16,
            ];
            let nstyles = (rng.u32() % 5) as usize; // 0..=4 live style layers
            for m in 0..4 {
                s.styles[m] = if m < nstyles { (rng.u32() % 64) as u8 } else { 255 };
            }
            if rng.u32() % 8 == 0 {
                s.samples = std::ptr::null_mut(); // the `return 0` path
            } else {
                let w = ((s.extents[0] as i32 >> 4) + 1) as usize;
                let h = ((s.extents[1] as i32 >> 4) + 1) as usize;
                let mut lm = vec![0u8; w * h * 4]; // room for all 4 layers
                for b in lm.iter_mut() {
                    *b = (rng.u32() & 0xff) as u8;
                }
                lightmaps.push(lm);
                s.samples = lightmaps.last_mut().unwrap().as_mut_ptr();
            }
            surfaces.push(s);
        }
        node_surf_ranges.push((first, count));
    }
    // surfaces vec is complete — fix up texinfo pointers now that it (and
    // texinfos) will not reallocate
    for (i, s) in surfaces.iter_mut().enumerate() {
        s.texinfo = &mut texinfos[i] as *mut mtexinfo_t;
    }

    // leaves: a small pool of contents<0 terminators
    let mut leaves: Vec<mnode_t> = Vec::with_capacity(4);
    for c in 1..=4 {
        let mut leaf: mnode_t = unsafe { std::mem::zeroed() };
        leaf.contents = -c;
        leaves.push(leaf);
    }

    // nodes, children wired in a second pass (stable addresses)
    let mut nodes: Vec<mnode_t> = Vec::with_capacity(nnodes);
    for i in 0..nnodes {
        let mut nd: mnode_t = unsafe { std::mem::zeroed() };
        nd.contents = 0;
        nd.plane = &mut planes[i] as *mut mplane_t;
        nd.firstsurface = node_surf_ranges[i].0;
        nd.numsurfaces = node_surf_ranges[i].1;
        nodes.push(nd);
    }
    for i in 0..nnodes {
        for s in 0..2 {
            let child = if i + 1 >= nnodes || rng.u32() % 2 == 0 {
                &mut leaves[(rng.u32() % 4) as usize] as *mut mnode_t
            } else {
                let lo = i + 1;
                let pick = lo + (rng.u32() as usize) % (nnodes - lo);
                &mut nodes[pick] as *mut mnode_t
            };
            nodes[i].children[s] = child;
        }
    }

    SynthTree { nodes, leaves, surfaces, _texinfos: texinfos, _planes: planes, _lightmaps: lightmaps }
}

#[test]
fn light_point_parity() {
    let mut rng = Rng::new(0x11);
    let mut total = 0u64;
    for _ in 0..12_000 {
        let tree = build_tree(&mut rng);
        let mut stylevalue = [0 as c_int; 256];
        for v in stylevalue.iter_mut() {
            *v = (rng.u32() % 551) as c_int; // ('z'-'a')*22 = 550 max
        }
        let root = tree.nodes.as_ptr();
        let surfs = tree.surfaces.as_ptr();

        for _ in 0..8 {
            let p = [rng.frange(1500.0), rng.frange(1500.0), rng.frange(1500.0)];
            let has_light = rng.u32() % 16 != 0; // occasionally the fullbright path
            let ambient = (rng.u32() % 129) as c_int;
            unsafe {
                let c = Ref_R_LightPoint(
                    p.as_ptr(),
                    root,
                    surfs,
                    stylevalue.as_ptr(),
                    has_light as c_int,
                    ambient,
                );
                let r = r_light::light_point(
                    &p,
                    root,
                    surfs,
                    stylevalue.as_ptr(),
                    has_light,
                    ambient,
                );
                assert_eq!(c, r, "light_point p={p:?} ambient={ambient}");
            }
            total += 1;
        }
    }
    eprintln!("light_point_parity: {total} samples bit-exact");
}

#[test]
fn mark_lights_parity() {
    let mut rng = Rng::new(0xD11);
    for round in 0..12_000 {
        let mut tree = build_tree(&mut rng);
        // marking only mutates surfaces, so run C on the originals, snapshot,
        // restore, and run Rust over the identical pristine state
        let pristine = tree.surfaces.clone();

        // a fixed sequence of lights, identical for both passes
        let base = [rng.frange(1200.0), rng.frange(1200.0), rng.frange(1200.0)];
        let radius = rng.frange(400.0).abs() + 1.0;
        let framecount = 1 + (rng.u32() % 1000) as c_int;
        let nlights = 1 + rng.u32() % 8;
        let mut lights: Vec<dlight_t> = Vec::new();
        for li in 0..nlights {
            let mut l: dlight_t = unsafe { std::mem::zeroed() };
            l.origin = [base[0] + li as f32 * 40.0, base[1], base[2]];
            l.radius = radius;
            lights.push(l);
        }

        let root = tree.nodes.as_mut_ptr();

        unsafe {
            for (li, l) in lights.iter().enumerate() {
                Ref_R_MarkLights(l, 1 << li, root, tree.surfaces.as_mut_ptr(), framecount);
            }
        }
        let after_c: Vec<(c_int, c_int)> =
            tree.surfaces.iter().map(|s| (s.dlightframe, s.dlightbits)).collect();

        tree.surfaces.copy_from_slice(&pristine);
        unsafe {
            for (li, l) in lights.iter().enumerate() {
                r_light::mark_lights(l, 1 << li, root, tree.surfaces.as_mut_ptr(), framecount);
            }
        }
        let after_r: Vec<(c_int, c_int)> =
            tree.surfaces.iter().map(|s| (s.dlightframe, s.dlightbits)).collect();

        assert_eq!(after_c, after_r, "round {round}");
    }
    eprintln!("mark_lights_parity: 12000 trees bit-exact");
}
