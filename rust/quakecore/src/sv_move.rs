//! Port of sv_move.c (Phase 4) — monster movement: step/slope adjustment,
//! ground checks, and goal/chase direction picking.
//!
//! All of it is entangled with `sv`, the edict arena, and the QuakeC VM (it
//! calls SV_Move/SV_PointContents/SV_LinkEdict — now Rust — and the PF_changeyaw
//! builtin), so the whole module is engine-gated and validated at runtime
//! (monsters walk/chase during +map). rand()/cos()/sin() go through libc/libm so
//! the values match C exactly.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{edict_t, globalvars_t, server_t, trace_t};
use core::ffi::{c_int, c_uint};

const STEPSIZE: f32 = 18.0;
const CONTENTS_EMPTY: c_int = -1;
const CONTENTS_SOLID: c_int = -2;
const FL_FLY: c_int = 1;
const FL_SWIM: c_int = 2;
const FL_ONGROUND: c_int = 512;
const FL_PARTIALGROUND: c_int = 1024;
const YAW: usize = 1;
const DI_NODIR: f32 = -1.0;
const OFS_RETURN: usize = 1;
const OFS_PARM0: usize = 4;
const M_PI: f64 = 3.14159265358979323846;

extern "C" {
    static mut sv: server_t;
    static mut pr_global_struct: *mut globalvars_t;
    static pr_globals: *mut f32;
    fn SV_Move(
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
        type_: c_int,
        passedict: *mut edict_t,
    ) -> trace_t;
    fn SV_PointContents(p: *const f32) -> c_int;
    fn SV_LinkEdict(ent: *mut edict_t, touch_triggers: c_uint);
    fn PF_changeyaw();
    // libc / libm — matched against C for byte-exact monster paths
    fn rand() -> c_int;
    fn cos(x: f64) -> f64;
    fn sin(x: f64) -> f64;
}

// debug counters (file-local in C)
static mut C_YES: c_int = 0;
static mut C_NO: c_int = 0;

#[inline]
unsafe fn prog_to_edict(e: c_int) -> *mut edict_t {
    (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
}
#[inline]
unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
    (e as isize - sv.edicts as isize) as c_int
}
const ZERO: [f32; 3] = [0.0; 3];

/// false if any part of the bottom of the entity is off an edge that is not a
/// staircase.
#[no_mangle]
pub unsafe extern "C" fn SV_CheckBottom(ent: *mut edict_t) -> c_int {
    let mut mins = [0f32; 3];
    let mut maxs = [0f32; 3];
    let mut start = [0f32; 3];
    let mut stop = [0f32; 3];
    for i in 0..3 {
        mins[i] = (*ent).v.origin[i] + (*ent).v.mins[i];
        maxs[i] = (*ent).v.origin[i] + (*ent).v.maxs[i];
    }

    // if all of the points under the corners are solid world, take the easy out
    start[2] = mins[2] - 1.0;
    let mut realcheck = false;
    'corners: for x in 0..2 {
        for y in 0..2 {
            start[0] = if x == 1 { maxs[0] } else { mins[0] };
            start[1] = if y == 1 { maxs[1] } else { mins[1] };
            if SV_PointContents(start.as_ptr()) != CONTENTS_SOLID {
                realcheck = true;
                break 'corners;
            }
        }
    }
    if !realcheck {
        C_YES += 1;
        return 1; // we got out easy
    }

    C_NO += 1;
    // check it for real
    start[2] = mins[2];
    start[0] = (mins[0] + maxs[0]) * 0.5;
    stop[0] = start[0];
    start[1] = (mins[1] + maxs[1]) * 0.5;
    stop[1] = start[1];
    stop[2] = start[2] - 2.0 * STEPSIZE;
    let trace = SV_Move(start.as_ptr(), ZERO.as_ptr(), ZERO.as_ptr(), stop.as_ptr(), 1, ent);

    if trace.fraction == 1.0 {
        return 0;
    }
    let mid = trace.endpos[2];
    let mut bottom = mid;

    for x in 0..2 {
        for y in 0..2 {
            start[0] = if x == 1 { maxs[0] } else { mins[0] };
            stop[0] = start[0];
            start[1] = if y == 1 { maxs[1] } else { mins[1] };
            stop[1] = start[1];
            let trace = SV_Move(start.as_ptr(), ZERO.as_ptr(), ZERO.as_ptr(), stop.as_ptr(), 1, ent);
            if trace.fraction != 1.0 && trace.endpos[2] > bottom {
                bottom = trace.endpos[2];
            }
            if trace.fraction == 1.0 || mid - trace.endpos[2] > STEPSIZE {
                return 0;
            }
        }
    }

    C_YES += 1;
    1
}

#[no_mangle]
pub unsafe extern "C" fn SV_movestep(ent: *mut edict_t, move_: *mut f32, relink: c_uint) -> c_int {
    let mut oldorg = [0f32; 3];
    let mut neworg = [0f32; 3];

    for i in 0..3 {
        oldorg[i] = (*ent).v.origin[i];
        neworg[i] = (*ent).v.origin[i] + *move_.add(i);
    }

    // flying/swimming monsters don't step up
    if (*ent).v.flags as c_int & (FL_SWIM | FL_FLY) != 0 {
        for i in 0..2 {
            for k in 0..3 {
                neworg[k] = (*ent).v.origin[k] + *move_.add(k);
            }
            let enemy = prog_to_edict((*ent).v.enemy);
            if i == 0 && enemy != sv.edicts {
                let dz = (*ent).v.origin[2] - (*prog_to_edict((*ent).v.enemy)).v.origin[2];
                if dz > 40.0 {
                    neworg[2] -= 8.0;
                }
                if dz < 30.0 {
                    neworg[2] += 8.0;
                }
            }
            let trace = SV_Move(
                (*ent).v.origin.as_ptr(),
                (*ent).v.mins.as_ptr(),
                (*ent).v.maxs.as_ptr(),
                neworg.as_ptr(),
                0,
                ent,
            );

            if trace.fraction == 1.0 {
                if (*ent).v.flags as c_int & FL_SWIM != 0
                    && SV_PointContents(trace.endpos.as_ptr()) == CONTENTS_EMPTY
                {
                    return 0; // swim monster left water
                }
                (*ent).v.origin = trace.endpos;
                if relink != 0 {
                    SV_LinkEdict(ent, 1);
                }
                return 1;
            }

            if enemy == sv.edicts {
                break;
            }
        }
        return 0;
    }

    // push down from a step height above the wished position
    neworg[2] += STEPSIZE;
    let mut end = neworg;
    end[2] -= STEPSIZE * 2.0;

    let mut trace = SV_Move(
        neworg.as_ptr(),
        (*ent).v.mins.as_ptr(),
        (*ent).v.maxs.as_ptr(),
        end.as_ptr(),
        0,
        ent,
    );

    if trace.allsolid != 0 {
        return 0;
    }

    if trace.startsolid != 0 {
        neworg[2] -= STEPSIZE;
        trace = SV_Move(
            neworg.as_ptr(),
            (*ent).v.mins.as_ptr(),
            (*ent).v.maxs.as_ptr(),
            end.as_ptr(),
            0,
            ent,
        );
        if trace.allsolid != 0 || trace.startsolid != 0 {
            return 0;
        }
    }
    if trace.fraction == 1.0 {
        // if monster had the ground pulled out, go ahead and fall
        if (*ent).v.flags as c_int & FL_PARTIALGROUND != 0 {
            for i in 0..3 {
                (*ent).v.origin[i] += *move_.add(i);
            }
            if relink != 0 {
                SV_LinkEdict(ent, 1);
            }
            (*ent).v.flags = ((*ent).v.flags as c_int & !FL_ONGROUND) as f32;
            return 1;
        }
        return 0; // walked off an edge
    }

    // check point traces down for dangling corners
    (*ent).v.origin = trace.endpos;

    if SV_CheckBottom(ent) == 0 {
        if (*ent).v.flags as c_int & FL_PARTIALGROUND != 0 {
            // floor mostly pulled out from under it and it is trying to correct
            if relink != 0 {
                SV_LinkEdict(ent, 1);
            }
            return 1;
        }
        (*ent).v.origin = oldorg;
        return 0;
    }

    if (*ent).v.flags as c_int & FL_PARTIALGROUND != 0 {
        (*ent).v.flags = ((*ent).v.flags as c_int & !FL_PARTIALGROUND) as f32;
    }
    (*ent).v.groundentity = edict_to_prog(trace.ent);

    // the move is ok
    if relink != 0 {
        SV_LinkEdict(ent, 1);
    }
    1
}

/// Turns to the movement direction, and walks the current distance if facing it.
unsafe fn sv_step_direction(ent: *mut edict_t, yaw: f32, dist: f32) -> c_int {
    let mut move_ = [0f32; 3];

    (*ent).v.ideal_yaw = yaw;
    PF_changeyaw();

    let yawr = (yaw as f64 * M_PI * 2.0 / 360.0) as f32;
    move_[0] = (cos(yawr as f64) * dist as f64) as f32;
    move_[1] = (sin(yawr as f64) * dist as f64) as f32;
    move_[2] = 0.0;

    let oldorigin = (*ent).v.origin;
    if SV_movestep(ent, move_.as_mut_ptr(), 0) != 0 {
        let delta = (*ent).v.angles[YAW] - (*ent).v.ideal_yaw;
        if delta > 45.0 && delta < 315.0 {
            // not turned far enough, so don't take the step
            (*ent).v.origin = oldorigin;
        }
        SV_LinkEdict(ent, 1);
        return 1;
    }
    SV_LinkEdict(ent, 1);
    0
}

unsafe fn sv_fix_check_bottom(ent: *mut edict_t) {
    (*ent).v.flags = ((*ent).v.flags as c_int | FL_PARTIALGROUND) as f32;
}

unsafe fn sv_new_chase_dir(actor: *mut edict_t, enemy: *mut edict_t, dist: f32) {
    let olddir = crate::math::anglemod((((*actor).v.ideal_yaw / 45.0) as i32 * 45) as f32);
    let turnaround = crate::math::anglemod(olddir - 180.0);

    let deltax = (*enemy).v.origin[0] - (*actor).v.origin[0];
    let deltay = (*enemy).v.origin[1] - (*actor).v.origin[1];
    let mut d = [0f32; 3];
    d[1] = if deltax > 10.0 {
        0.0
    } else if deltax < -10.0 {
        180.0
    } else {
        DI_NODIR
    };
    d[2] = if deltay < -10.0 {
        270.0
    } else if deltay > 10.0 {
        90.0
    } else {
        DI_NODIR
    };

    // try direct route
    if d[1] != DI_NODIR && d[2] != DI_NODIR {
        let tdir = if d[1] == 0.0 {
            if d[2] == 90.0 {
                45.0
            } else {
                315.0
            }
        } else if d[2] == 90.0 {
            135.0
        } else {
            215.0
        };
        if tdir != turnaround && sv_step_direction(actor, tdir, dist) != 0 {
            return;
        }
    }

    // try other directions
    if ((crate::sv_phys::sv_det_rand() & 3) & 1) != 0 || (deltay as f64).abs() > (deltax as f64).abs() {
        let tdir = d[1];
        d[1] = d[2];
        d[2] = tdir;
    }

    if d[1] != DI_NODIR && d[1] != turnaround && sv_step_direction(actor, d[1], dist) != 0 {
        return;
    }
    if d[2] != DI_NODIR && d[2] != turnaround && sv_step_direction(actor, d[2], dist) != 0 {
        return;
    }

    // no direct path; pick another direction
    if olddir != DI_NODIR && sv_step_direction(actor, olddir, dist) != 0 {
        return;
    }

    if crate::sv_phys::sv_det_rand() & 1 != 0 {
        let mut tdir = 0.0f32;
        while tdir <= 315.0 {
            if tdir != turnaround && sv_step_direction(actor, tdir, dist) != 0 {
                return;
            }
            tdir += 45.0;
        }
    } else {
        let mut tdir = 315.0f32;
        while tdir >= 0.0 {
            if tdir != turnaround && sv_step_direction(actor, tdir, dist) != 0 {
                return;
            }
            tdir -= 45.0;
        }
    }

    if turnaround != DI_NODIR && sv_step_direction(actor, turnaround, dist) != 0 {
        return;
    }

    (*actor).v.ideal_yaw = olddir; // can't move

    if SV_CheckBottom(actor) == 0 {
        sv_fix_check_bottom(actor);
    }
}

unsafe fn sv_close_enough(ent: *mut edict_t, goal: *mut edict_t, dist: f32) -> c_int {
    for i in 0..3 {
        if (*goal).v.absmin[i] > (*ent).v.absmax[i] + dist {
            return 0;
        }
        if (*goal).v.absmax[i] < (*ent).v.absmin[i] - dist {
            return 0;
        }
    }
    1
}

#[no_mangle]
pub unsafe extern "C" fn SV_MoveToGoal() {
    let ent = prog_to_edict((*pr_global_struct).self_);
    let goal = prog_to_edict((*ent).v.goalentity);
    let dist = *pr_globals.add(OFS_PARM0);

    if (*ent).v.flags as c_int & (FL_ONGROUND | FL_FLY | FL_SWIM) == 0 {
        *pr_globals.add(OFS_RETURN) = 0.0;
        return;
    }

    // if the next step hits the enemy, return immediately
    if prog_to_edict((*ent).v.enemy) != sv.edicts && sv_close_enough(ent, goal, dist) != 0 {
        return;
    }

    // bump around...
    if (crate::sv_phys::sv_det_rand() & 3) == 1 || sv_step_direction(ent, (*ent).v.ideal_yaw, dist) == 0 {
        sv_new_chase_dir(ent, goal, dist);
    }
}
