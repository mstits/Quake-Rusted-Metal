//! Pure (engine-independent) helpers extracted from sv_phys.c so the differential
//! harness can diff them against the frozen C reference without compiling the
//! engine-gated `sv_phys` module. No global state, no FFI — just math, plus the
//! SV_FlyMove loop with its impure edges (trace/onground/steptrace/impact)
//! abstracted behind the caller-supplied `FlyMoveDriver`.
#![allow(non_snake_case, non_upper_case_globals)]

use core::ffi::c_int;

const STOP_EPSILON: f32 = 0.1;

pub const MAX_CLIP_PLANES: usize = 5;

#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// slide off the impacting object; returns blocked flags (1=floor, 2=step/wall).
/// Byte-exact port of ClipVelocity from sv_phys.c.
pub fn clip_velocity(v_in: &[f32; 3], normal: &[f32; 3], out: &mut [f32; 3], overbounce: f32) -> c_int {
    let mut blocked = 0;
    if normal[2] > 0.0 {
        blocked |= 1; // floor
    }
    if normal[2] == 0.0 {
        blocked |= 2; // step
    }
    let backoff = dot(v_in, normal) * overbounce;
    for i in 0..3 {
        let change = normal[i] * backoff;
        out[i] = v_in[i] - change;
        if out[i] > -STOP_EPSILON && out[i] < STOP_EPSILON {
            out[i] = 0.0;
        }
    }
    blocked
}

/// The slice of an SV_Move `trace_t` that SV_FlyMove's loop actually consumes.
pub struct FlyTrace {
    pub allsolid: bool,
    pub fraction: f32,
    pub endpos: [f32; 3],
    pub plane_normal: [f32; 3],
    /// `trace.ent != NULL` (false trips the `SV_FlyMove: !trace.ent` error).
    pub has_ent: bool,
    /// `trace.ent->v.solid == SOLID_BSP` (gates the FL_ONGROUND bookkeeping).
    pub ent_solid_bsp: bool,
}

/// SV_FlyMove's impure edges, supplied by the caller: the SV_Move trace, the
/// FL_ONGROUND/groundentity and steptrace bookkeeping, and SV_Impact — which
/// runs QuakeC touch functions that may mutate origin/velocity and may free
/// the entity. Each hook is invoked at exactly the point the C loop performs
/// the corresponding side effect, with `bump` the current bump iteration.
pub trait FlyMoveDriver {
    /// `SV_Move(start, ent->v.mins, ent->v.maxs, end, false, ent)`.
    fn trace(&mut self, start: &[f32; 3], end: &[f32; 3], bump: usize) -> FlyTrace;
    /// floor hit on a SOLID_BSP entity: set FL_ONGROUND + groundentity.
    fn hit_floor(&mut self, bump: usize);
    /// vertical-wall hit: save the steptrace for player extrafriction.
    fn hit_step(&mut self, bump: usize);
    /// `SV_Impact(ent, trace.ent)`; sync origin/velocity both ways around the
    /// QuakeC call. Returns true if the entity was freed (the loop breaks).
    fn impact(&mut self, origin: &mut [f32; 3], velocity: &mut [f32; 3], bump: usize) -> bool;
    /// the `Sys_Error("SV_FlyMove: !trace.ent")` path; must diverge.
    fn trace_ent_missing(&mut self) -> ! {
        panic!("SV_FlyMove: !trace.ent");
    }
}

/// The basic solid body movement clip that slides along multiple planes.
/// Byte-exact port of the SV_FlyMove loop from sv_phys.c with the entity state
/// passed explicitly: `origin`/`velocity` stand in for ent->v.origin/velocity,
/// and the driver supplies the trace + side-effect edges. Returns the
/// clipflags: 1 = floor, 2 = wall/step, 4 = dead stop.
pub fn fly_move(
    drv: &mut impl FlyMoveDriver,
    origin: &mut [f32; 3],
    velocity: &mut [f32; 3],
    time: f32,
) -> c_int {
    let numbumps = 4;
    let mut blocked = 0;
    let mut original_velocity = *velocity;
    let primal_velocity = *velocity;
    let mut numplanes = 0usize;
    let mut time_left = time;
    let mut planes = [[0f32; 3]; MAX_CLIP_PLANES];

    for bump in 0..numbumps {
        if velocity[0] == 0.0 && velocity[1] == 0.0 && velocity[2] == 0.0 {
            break;
        }

        let mut end = [0f32; 3];
        for i in 0..3 {
            end[i] = origin[i] + time_left * velocity[i];
        }

        let trace = drv.trace(origin, &end, bump);

        if trace.allsolid {
            // entity is trapped in another solid
            *velocity = [0.0; 3];
            return 3;
        }

        if trace.fraction > 0.0 {
            // actually covered some distance
            *origin = trace.endpos;
            original_velocity = *velocity;
            numplanes = 0;
        }

        if trace.fraction == 1.0 {
            break; // moved the entire distance
        }

        if !trace.has_ent {
            drv.trace_ent_missing();
        }

        if trace.plane_normal[2] > 0.7 {
            blocked |= 1; // floor
            if trace.ent_solid_bsp {
                drv.hit_floor(bump);
            }
        }
        if trace.plane_normal[2] == 0.0 {
            blocked |= 2; // step
            drv.hit_step(bump);
        }

        // run the impact function
        if drv.impact(origin, velocity, bump) {
            break; // removed by the impact function
        }

        time_left -= time_left * trace.fraction;

        // cliped to another plane
        if numplanes >= MAX_CLIP_PLANES {
            // this shouldn't really happen
            *velocity = [0.0; 3];
            return 3;
        }

        planes[numplanes] = trace.plane_normal;
        numplanes += 1;

        // modify original_velocity so it parallels all of the clip planes
        let mut i = 0;
        let mut new_velocity = [0f32; 3];
        while i < numplanes {
            clip_velocity(&original_velocity, &planes[i], &mut new_velocity, 1.0);
            let mut j = 0;
            while j < numplanes {
                if j != i && dot(&new_velocity, &planes[j]) < 0.0 {
                    break; // not ok
                }
                j += 1;
            }
            if j == numplanes {
                break;
            }
            i += 1;
        }

        if i != numplanes {
            // go along this plane
            *velocity = new_velocity;
        } else {
            // go along the crease
            if numplanes != 2 {
                *velocity = [0.0; 3];
                return 7;
            }
            let dir = [
                planes[0][1] * planes[1][2] - planes[0][2] * planes[1][1],
                planes[0][2] * planes[1][0] - planes[0][0] * planes[1][2],
                planes[0][0] * planes[1][1] - planes[0][1] * planes[1][0],
            ];
            let d = dot(&dir, velocity);
            for k in 0..3 {
                velocity[k] = dir[k] * d;
            }
        }

        // if original velocity is against the original velocity, stop dead
        // to avoid tiny occilations in sloping corners
        if dot(velocity, &primal_velocity) <= 0.0 {
            *velocity = [0.0; 3];
            return blocked;
        }
    }

    blocked
}
