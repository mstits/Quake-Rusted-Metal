//! Multi-step (frame-level) differential parity for the collision+response core.
//!
//! Every prior parity test is single-shot. Physics is a *feedback loop*: each
//! tick applies gravity, traces the desired move against the world (the BSP hull
//! trace), moves to the impact point, and slides the velocity along the impact
//! plane (ClipVelocity) — and the next tick depends on the result. A bug that is
//! invisible in one step can accumulate or diverge over many.
//!
//! This runs an SV_FlyMove-style fall-and-slide integrator for N ticks and
//! bit-compares the entire trajectory (position + velocity every tick) between
//! two backends: the frozen C reference primitives (SV_RecursiveHullCheck +
//! ClipVelocity) and the Rust port (world::sv_recursive_hull_check +
//! sv_phys_pure::clip_velocity). Crucially the integrator itself is ONE Rust
//! function — only the per-tick trace/clip calls branch on the backend — so the
//! gravity/position arithmetic is identical by construction and any divergence
//! is purely the ported collision primitives under feedback.

mod common;

use quakecore::ffi::{dclipnode_t, hull_t, mplane_t, trace_t};
use quakecore::{sv_phys_pure, world};
use std::ffi::c_int;

extern "C" {
    fn SV_RecursiveHullCheck(
        hull: *mut hull_t,
        num: c_int,
        p1f: f32,
        p2f: f32,
        p1: *const f32,
        p2: *const f32,
        trace: *mut trace_t,
    ) -> c_int;
    fn ClipVelocity(v_in: *const f32, normal: *const f32, out: *mut f32, overbounce: f32) -> c_int;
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
    fn frange(&mut self, range: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        ((t * 2.0 - 1.0) * range as f64) as f32
    }
}

const GRAVITY: f32 = 800.0;
const DT: f32 = 0.05; // 20 Hz tick, like the server FPS_20 path
const TICKS: usize = 80;

#[derive(Clone, Copy, PartialEq)]
struct State {
    pos: [f32; 3],
    vel: [f32; 3],
}

fn fresh_trace(end: [f32; 3]) -> trace_t {
    let mut t: trace_t = unsafe { std::mem::zeroed() };
    t.fraction = 1.0;
    t.allsolid = 1; // SV_ClipMoveToEntity's default
    t.endpos = end;
    t
}

/// One integrator, two backends. The gravity/move arithmetic is identical for
/// both; only the trace + clip calls differ, so a trajectory divergence isolates
/// the ported collision primitives composed under feedback.
unsafe fn simulate(use_c: bool, hull: *mut hull_t, start: c_int, mut s: State) -> Vec<State> {
    let mut traj = Vec::with_capacity(TICKS);
    for _ in 0..TICKS {
        // gravity
        s.vel[2] -= GRAVITY * DT;
        // desired move
        let end = [s.pos[0] + s.vel[0] * DT, s.pos[1] + s.vel[1] * DT, s.pos[2] + s.vel[2] * DT];

        let mut t = fresh_trace(end);
        if use_c {
            SV_RecursiveHullCheck(hull, start, 0.0, 1.0, s.pos.as_ptr(), end.as_ptr(), &mut t);
        } else {
            world::sv_recursive_hull_check(hull, start, 0.0, 1.0, s.pos.as_ptr(), end.as_ptr(), &mut t);
        }
        s.pos = t.endpos;

        // slide along the impact plane if we hit something
        if t.fraction < 1.0 {
            let n = t.plane.normal;
            let mut nv = [0f32; 3];
            if use_c {
                ClipVelocity(s.vel.as_ptr(), n.as_ptr(), nv.as_mut_ptr(), 1.0);
            } else {
                sv_phys_pure::clip_velocity(&s.vel, &n, &mut nv, 1.0);
            }
            s.vel = nv;
        }
        traj.push(s);
    }
    traj
}

/// Random clipnode tree (axis-aligned + general planes), termination guaranteed
/// by pointing children at strictly-deeper nodes or negative-contents leaves.
/// Same construction as world_parity's synthetic hull.
fn build_hull(rng: &mut Rng, nclip: usize) -> (Vec<dclipnode_t>, Vec<mplane_t>) {
    let mut clip: Vec<dclipnode_t> = Vec::with_capacity(nclip);
    let mut planes: Vec<mplane_t> = Vec::with_capacity(nclip);
    for i in 0..nclip {
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        let r = rng.u32() % 4;
        if r < 3 {
            pl.type_ = r as u8;
            pl.normal[r as usize] = 1.0;
        } else {
            pl.type_ = 3;
            pl.normal = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
        }
        pl.dist = rng.frange(500.0);
        planes.push(pl);

        let mut cn: dclipnode_t = unsafe { std::mem::zeroed() };
        cn.planenum = i as c_int;
        for s in 0..2 {
            if i + 1 >= nclip || rng.u32() % 2 == 0 {
                cn.children[s] = -(1 + (rng.u32() % 3) as i16); // leaf: -1/-2/-3
            } else {
                let lo = (i + 1) as u32;
                cn.children[s] = (lo + rng.u32() % (nclip as u32 - lo)) as i16;
            }
        }
        clip.push(cn);
    }
    (clip, planes)
}

#[test]
fn fall_and_slide_trajectory_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap(); // synthetic hull shared via raw ptrs
    let mut rng = Rng::new(0xF00D_5EED);
    let mut worlds = 0;
    let mut ticks_compared = 0u64;

    for _ in 0..20_000 {
        let nclip = 1 + (rng.u32() % 24) as usize;
        let (mut clip, mut planes) = build_hull(&mut rng, nclip);
        let mut hull: hull_t = unsafe { std::mem::zeroed() };
        hull.clipnodes = clip.as_mut_ptr();
        hull.planes = planes.as_mut_ptr();
        hull.firstclipnode = 0;
        hull.lastclipnode = (nclip - 1) as c_int;
        let hp: *mut hull_t = &mut hull;
        worlds += 1;

        for _ in 0..3 {
            let s0 = State {
                pos: [rng.frange(600.0), rng.frange(600.0), rng.frange(600.0)],
                vel: [rng.frange(400.0), rng.frange(400.0), rng.frange(400.0)],
            };
            unsafe {
                let c = simulate(true, hp, 0, s0);
                let r = simulate(false, hp, 0, s0);
                for (tick, (cs, rs)) in c.iter().zip(r.iter()).enumerate() {
                    for k in 0..3 {
                        assert_eq!(
                            cs.pos[k].to_bits(),
                            rs.pos[k].to_bits(),
                            "tick {tick} pos[{k}] diverged (nclip={nclip})"
                        );
                        assert_eq!(
                            cs.vel[k].to_bits(),
                            rs.vel[k].to_bits(),
                            "tick {tick} vel[{k}] diverged (nclip={nclip})"
                        );
                    }
                    ticks_compared += 1;
                }
            }
        }
    }
    eprintln!(
        "fall_and_slide_trajectory_parity: {worlds} worlds, {ticks_compared} ticks bit-exact over {TICKS}-tick sims"
    );
}
