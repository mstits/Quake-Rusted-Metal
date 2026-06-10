//! Differential parity for the SV_FlyMove loop — the multi-plane slide that
//! every walking/flying/stepping entity runs each tick: frozen C reference
//! (cref/sv_phys_ref.c::SV_FlyMoveCore) vs quakecore::sv_phys_pure::fly_move.
//!
//! The loop's impure edges (the SV_Move trace, the FL_ONGROUND/steptrace
//! bookkeeping, SV_Impact running QuakeC touch functions) are driven through
//! callbacks on both sides. The harness supplies ONE scripted implementation —
//! shared Rust methods called from the C function pointers and from the Rust
//! FlyMoveDriver — so the trace results and impact perturbations are identical
//! by construction and any divergence isolates the ported loop itself: the
//! numplanes accumulation, the ClipVelocity interactions, the i/j
//! plane-conflict resolution, the crease cross-product, and the blocked-flags
//! computation. Compared bit-for-bit: the return code, the final
//! origin/velocity, and the full event log (every callback with its float
//! arguments). Scripted traces always carry an entity — the !trace.ent path is
//! a divergent Sys_Error on both sides and cannot be compared.

use quakecore::sv_phys_pure::{self, FlyMoveDriver, FlyTrace};
use std::ffi::{c_int, c_void};

/// mirrors cref/sv_phys_ref.c's mq_flytrace_t
#[repr(C)]
struct MqFlyTrace {
    allsolid: c_int,
    fraction: f32,
    endpos: [f32; 3],
    plane_normal: [f32; 3],
    has_ent: c_int,
    ent_solid_bsp: c_int,
}

type CTraceFn =
    unsafe extern "C" fn(*mut c_void, *const f32, *const f32, c_int, *mut MqFlyTrace);
type CHitFn = unsafe extern "C" fn(*mut c_void, c_int);
type CImpactFn = unsafe extern "C" fn(*mut c_void, *mut f32, *mut f32, c_int) -> c_int;

extern "C" {
    fn SV_FlyMoveCore(
        origin: *mut f32,
        velocity: *mut f32,
        time: f32,
        trace_fn: CTraceFn,
        hit_floor: CHitFn,
        hit_step: CHitFn,
        impact_fn: CImpactFn,
        ctx: *mut c_void,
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
    fn frange(&mut self, range: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        ((t * 2.0 - 1.0) * range as f64) as f32
    }
    fn f01(&mut self) -> f32 {
        ((self.u32() as f64) / (u32::MAX as f64)) as f32
    }
}

/// one scripted bump: the trace SV_Move would return plus what the touch
/// function does at the SV_Impact point.
#[derive(Clone)]
struct Bump {
    allsolid: bool,
    fraction: f32,
    normal: [f32; 3],
    ent_solid_bsp: bool,
    /// touch-function velocity perturbation (component-wise scale), like a
    /// trigger_push / damage knockback rewriting ent->v.velocity mid-loop
    impact_scale: Option<[f32; 3]>,
    /// touch function removed the entity (ent->free)
    impact_frees: bool,
}

// event-log tags (bump index is added to the tag)
const EV_TRACE: u64 = 0x1000;
const EV_FLOOR: u64 = 0x2000;
const EV_STEP: u64 = 0x3000;
const EV_IMPACT: u64 = 0x4000;

/// Shared script + event log. The C callbacks and the Rust driver both call
/// do_trace/do_impact, so the scripted inputs are identical by construction;
/// the log captures every callback invocation with its float arguments
/// bit-exactly for comparison after the two runs.
struct Ctx {
    bumps: Vec<Bump>,
    log: Vec<u64>,
}

impl Ctx {
    fn log3(&mut self, v: &[f32; 3]) {
        for k in 0..3 {
            self.log.push(v[k].to_bits() as u64);
        }
    }
    fn do_trace(&mut self, start: &[f32; 3], end: &[f32; 3], bump: usize) -> FlyTrace {
        self.log.push(EV_TRACE + bump as u64);
        self.log3(start);
        self.log3(end);
        let b = self.bumps[bump].clone();
        let mut endpos = [0f32; 3];
        for k in 0..3 {
            endpos[k] = start[k] + b.fraction * (end[k] - start[k]);
        }
        FlyTrace {
            allsolid: b.allsolid,
            fraction: b.fraction,
            endpos,
            plane_normal: b.normal,
            has_ent: true,
            ent_solid_bsp: b.ent_solid_bsp,
        }
    }
    fn do_impact(&mut self, origin: &mut [f32; 3], velocity: &mut [f32; 3], bump: usize) -> bool {
        self.log.push(EV_IMPACT + bump as u64);
        let o = *origin;
        let v = *velocity;
        self.log3(&o);
        self.log3(&v);
        let b = self.bumps[bump].clone();
        if let Some(s) = b.impact_scale {
            for k in 0..3 {
                velocity[k] *= s[k];
            }
        }
        b.impact_frees
    }
}

unsafe extern "C" fn c_trace(
    ctx: *mut c_void,
    start: *const f32,
    end: *const f32,
    bump: c_int,
    out: *mut MqFlyTrace,
) {
    let ctx = &mut *(ctx as *mut Ctx);
    let s = [*start, *start.add(1), *start.add(2)];
    let e = [*end, *end.add(1), *end.add(2)];
    let t = ctx.do_trace(&s, &e, bump as usize);
    (*out).allsolid = t.allsolid as c_int;
    (*out).fraction = t.fraction;
    (*out).endpos = t.endpos;
    (*out).plane_normal = t.plane_normal;
    (*out).has_ent = t.has_ent as c_int;
    (*out).ent_solid_bsp = t.ent_solid_bsp as c_int;
}

unsafe extern "C" fn c_hit_floor(ctx: *mut c_void, bump: c_int) {
    (*(ctx as *mut Ctx)).log.push(EV_FLOOR + bump as u64);
}

unsafe extern "C" fn c_hit_step(ctx: *mut c_void, bump: c_int) {
    (*(ctx as *mut Ctx)).log.push(EV_STEP + bump as u64);
}

unsafe extern "C" fn c_impact(
    ctx: *mut c_void,
    origin: *mut f32,
    velocity: *mut f32,
    bump: c_int,
) -> c_int {
    let ctx = &mut *(ctx as *mut Ctx);
    let mut o = [*origin, *origin.add(1), *origin.add(2)];
    let mut v = [*velocity, *velocity.add(1), *velocity.add(2)];
    let freed = ctx.do_impact(&mut o, &mut v, bump as usize);
    for k in 0..3 {
        *origin.add(k) = o[k];
        *velocity.add(k) = v[k];
    }
    freed as c_int
}

struct RsDriver<'a>(&'a mut Ctx);
impl FlyMoveDriver for RsDriver<'_> {
    fn trace(&mut self, start: &[f32; 3], end: &[f32; 3], bump: usize) -> FlyTrace {
        self.0.do_trace(start, end, bump)
    }
    fn hit_floor(&mut self, bump: usize) {
        self.0.log.push(EV_FLOOR + bump as u64);
    }
    fn hit_step(&mut self, bump: usize) {
        self.0.log.push(EV_STEP + bump as u64);
    }
    fn impact(&mut self, origin: &mut [f32; 3], velocity: &mut [f32; 3], bump: usize) -> bool {
        self.0.do_impact(origin, velocity, bump)
    }
}

/// Plane normals that exercise every blocked-flags branch: flat floors
/// (z == 1), steep-but-floor slopes (z just above 0.7), non-floor slopes,
/// vertical walls (z exactly 0 — the steptrace path), ceilings, and arbitrary
/// unit vectors. Conflicting consecutive walls are what drives the i/j
/// resolution and the numplanes == 2 crease.
fn gen_normal(rng: &mut Rng) -> [f32; 3] {
    match rng.u32() % 8 {
        0 => [0.0, 0.0, 1.0],
        1 => [0.0, 0.0, -1.0],
        2 | 3 => {
            // wall: z exactly 0
            let mut n = [rng.frange(1.0), rng.frange(1.0), 0.0];
            let len = (n[0] * n[0] + n[1] * n[1]).sqrt();
            if len > 1e-6 {
                n[0] /= len;
                n[1] /= len;
            } else {
                n = [1.0, 0.0, 0.0];
            }
            n
        }
        4 => {
            let mut n = [0.0; 3];
            n[(rng.u32() % 2) as usize] = if rng.u32() & 1 == 0 { 1.0 } else { -1.0 };
            n
        }
        _ => {
            let mut n = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len > 1e-6 {
                for c in &mut n {
                    *c /= len;
                }
            } else {
                n = [0.0, 0.0, 1.0];
            }
            n
        }
    }
}

fn gen_bump(rng: &mut Rng) -> Bump {
    Bump {
        allsolid: rng.u32() % 16 == 0,
        // heavy on fraction == 0: numplanes only accumulates (and the crease /
        // return-7 paths only fire) when no distance is covered between hits
        fraction: match rng.u32() % 8 {
            0 | 1 | 2 => 0.0,
            3 => 1.0,
            _ => rng.f01(),
        },
        normal: gen_normal(rng),
        ent_solid_bsp: rng.u32() & 1 == 0,
        impact_scale: match rng.u32() % 8 {
            0 => Some([0.0, 0.0, 0.0]), // touch zeroed the velocity
            1 => Some([rng.frange(2.0), rng.frange(2.0), rng.frange(2.0)]),
            _ => None,
        },
        impact_frees: rng.u32() % 32 == 0,
    }
}

#[test]
fn fly_move_parity() {
    let mut rng = Rng::new(0xF1F_30F5);
    let mut rets = [0u64; 8];
    let mut events = 0u64;

    for iter in 0..200_000 {
        let bumps: Vec<Bump> = (0..4).map(|_| gen_bump(&mut rng)).collect();
        let mut ctx = Ctx { bumps, log: Vec::new() };

        let time = match rng.u32() % 4 {
            0 => 0.05,
            1 => 0.1,
            _ => rng.f01() * 0.2,
        };
        let origin0 = [rng.frange(1000.0), rng.frange(1000.0), rng.frange(1000.0)];
        let vel0 = if rng.u32() % 16 == 0 {
            [0.0; 3]
        } else {
            [rng.frange(500.0), rng.frange(500.0), rng.frange(500.0)]
        };

        // C reference
        let mut oc = origin0;
        let mut vc = vel0;
        let rc = unsafe {
            SV_FlyMoveCore(
                oc.as_mut_ptr(),
                vc.as_mut_ptr(),
                time,
                c_trace,
                c_hit_floor,
                c_hit_step,
                c_impact,
                &mut ctx as *mut Ctx as *mut c_void,
            )
        };
        let c_log = std::mem::take(&mut ctx.log);

        // Rust port over the same script
        let mut or = origin0;
        let mut vr = vel0;
        let rr = sv_phys_pure::fly_move(&mut RsDriver(&mut ctx), &mut or, &mut vr, time);

        assert_eq!(rc, rr, "iter {iter}: blocked flags (C={rc} Rust={rr})");
        for k in 0..3 {
            assert_eq!(
                oc[k].to_bits(),
                or[k].to_bits(),
                "iter {iter}: origin[{k}] (C={} Rust={})",
                oc[k],
                or[k]
            );
            assert_eq!(
                vc[k].to_bits(),
                vr[k].to_bits(),
                "iter {iter}: velocity[{k}] (C={} Rust={})",
                vc[k],
                vr[k]
            );
        }
        assert_eq!(c_log, ctx.log, "iter {iter}: event log diverged");

        events += c_log.len() as u64;
        rets[(rc & 7) as usize] += 1;
    }

    eprintln!(
        "fly_move_parity: 200000 scripted moves bit-exact ({events} logged events; \
         returns 0/1/2/3/7 = {}/{}/{}/{}/{})",
        rets[0], rets[1], rets[2], rets[3], rets[7]
    );
}
