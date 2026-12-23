//! Port of sv_phys.c (Phase 4) — the server physics: per-entity movement
//! dispatch (push/walk/toss/step/fly/noclip), gravity, the sliding FlyMove clip,
//! pusher (door/plat) movement, water checks, and stuck recovery.
//!
//! Built entirely on the now-Rust collision (SV_Move/SV_LinkEdict/PointContents/
//! TestEntityPosition), monster ground check (SV_CheckBottom), and QuakeC VM. It
//! owns the sv_* physics cvars. The whole module is engine-gated and validated
//! at runtime — physics runs every frame of +map (player gravity/stepping, item
//! toss-settle, pushers, monster freefall). host_frametime is double, so the
//! mixed float/double arithmetic mirrors C. (QUAKE2 paths are not compiled.)
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{edict_t, globalvars_t, server_static_t, server_t, trace_t};
use crate::sv_phys_pure::clip_velocity;
use core::ffi::{c_char, c_int, c_uint};

const MOVETYPE_NONE: c_int = 0;
const MOVETYPE_WALK: c_int = 3;
const MOVETYPE_STEP: c_int = 4;
const MOVETYPE_FLY: c_int = 5;
const MOVETYPE_TOSS: c_int = 6;
const MOVETYPE_PUSH: c_int = 7;
const MOVETYPE_NOCLIP: c_int = 8;
const MOVETYPE_FLYMISSILE: c_int = 9;
const MOVETYPE_BOUNCE: c_int = 10;

const SOLID_NOT: c_int = 0;
const SOLID_TRIGGER: c_int = 1;
const SOLID_BSP: c_int = 4;

const FL_FLY: c_int = 1;
const FL_SWIM: c_int = 2;
const FL_ONGROUND: c_int = 512;
const FL_WATERJUMP: c_int = 2048;

const MOVE_NORMAL: c_int = 0;
const MOVE_NOMONSTERS: c_int = 1;
const MOVE_MISSILE: c_int = 2;

const CONTENTS_EMPTY: c_int = -1;
const CONTENTS_WATER: c_int = -3;

const MAX_EDICTS: usize = 2048;
const STEPSIZE: f32 = 18.0;
const NANMASK: u32 = 255 << 23;

#[repr(C)]
struct CvarT {
    name: *const c_char,
    string: *const c_char,
    archive: c_uint,
    server: c_uint,
    value: f32,
    next: *mut CvarT,
}
unsafe impl Sync for CvarT {}
macro_rules! cvar {
    ($n:ident, $cn:literal, $s:literal, $srv:expr) => {
        #[no_mangle]
        static mut $n: CvarT = CvarT {
            name: $cn.as_ptr(),
            string: $s.as_ptr(),
            archive: 0,
            server: $srv,
            value: 0.0,
            next: core::ptr::null_mut(),
        };
    };
}
cvar!(sv_friction, c"sv_friction", c"4", 1);
cvar!(sv_stopspeed, c"sv_stopspeed", c"100", 0);
cvar!(sv_gravity, c"sv_gravity", c"800", 1);
cvar!(sv_maxvelocity, c"sv_maxvelocity", c"2000", 0);
cvar!(sv_nostep, c"sv_nostep", c"0", 0);
// 0 = serial; 1 = hybrid (parallel-safe entities across the pool, the rest
// serial — DEFAULT, gated by tests/verify_sim.sh's bit-exact serial-vs-parallel
// diff); 2 = hybrid + per-frame serial-vs-parallel self-check (the serial
// result stands, so mode 2 is a validation harness, not a faster mode).
cvar!(sv_parallel, c"sv_parallel", c"1", 0);
// 0 = off; 1 = log a deterministic checksum of the whole sim's QC state after each
// SV_Physics (the cross-run determinism harness). Run with host_framerate 0.05 for
// a fixed timestep; compare the STATEHASH sequences between runs / against frozen C.
cvar!(sv_statehash, c"sv_statehash", c"0", 0);
// Headless harness support (tests/verify_sim.sh): when > 0 and sv_statehash is
// on, queue `quit` after this many hashed sim frames, so a scripted -dedicated
// run terminates by itself once its STATEHASH stream is complete.
cvar!(sv_simframes, c"sv_simframes", c"0", 0);
// Persistent engine-owned battlefield debris: when on, a QuakeC bounce entity
// coming to rest (a gib landing) spawns a few engine-side SOLID_NOT bounce
// chunks that never despawn — every fight leaves wreckage, simulated by the
// parallel set for free. Off by default: spawning edicts is observable to
// progs (num_edicts grows), so vanilla behavior only changes when opted in.
cvar!(sv_debris, c"sv_debris", c"0", 0);
// Print a once-a-second rolling average of SV_Physics wall time + the
// parallel-set size — the live-frame measurement PIVOT.md's gate asks for.
cvar!(sv_simprof, c"sv_simprof", c"0", 0);

extern "C" {
    static mut sv: server_t;
    static mut svs: server_static_t;
    static sv_player: *mut edict_t;
    static mut pr_global_struct: *mut globalvars_t;
    static mut host_frametime: f64;
    static mut pr_edict_size: c_int;
    fn SV_Move(
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
        type_: c_int,
        passedict: *mut edict_t,
    ) -> trace_t;
    fn SV_LinkEdict(ent: *mut edict_t, touch_triggers: c_uint);
    fn SV_PointContents(p: *const f32) -> c_int;
    fn SV_TestEntityPosition(ent: *mut edict_t) -> *mut edict_t;
    fn GetEdictFieldValue(ent: *mut edict_t, field: *const c_char) -> *mut crate::ffi::eval_t;
    fn PR_GetString(num: c_int) -> *mut c_char;
    fn SV_StartSound(ent: *mut edict_t, channel: c_int, sample: *const c_char, vol: c_int, atten: f32);
    fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Cbuf_AddText(text: *const c_char);
    fn Sys_FloatTime() -> f64;
    fn SV_ModelIndex(name: *const c_char) -> c_int;
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn fabs(x: f64) -> f64;
}

#[inline]
unsafe fn next_edict(e: *mut edict_t) -> *mut edict_t {
    (e as *mut u8).offset(pr_edict_size as isize) as *mut edict_t
}
#[inline]
unsafe fn prog_to_edict(e: c_int) -> *mut edict_t {
    (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
}
#[inline]
unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
    (e as isize - sv.edicts as isize) as c_int
}
#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn is_nan(x: f32) -> bool {
    (x.to_bits() & NANMASK) == NANMASK
}

/// runs thinking code if it's time; false if the entity removed itself
unsafe fn sv_run_think(ent: *mut edict_t) -> c_int {
    let mut thinktime = (*ent).v.nextthink;
    if thinktime <= 0.0 || thinktime as f64 > sv.time + host_frametime {
        return 1;
    }
    if (thinktime as f64) < sv.time {
        thinktime = sv.time as f32; // don't let things stay in the past
    }
    (*ent).v.nextthink = 0.0;
    (*pr_global_struct).time = thinktime;
    (*pr_global_struct).self_ = edict_to_prog(ent);
    (*pr_global_struct).other = edict_to_prog(sv.edicts);
    crate::pr_exec::pr_execute_program((*ent).v.think);
    ((*ent).free == 0) as c_int
}

unsafe fn sv_impact(e1: *mut edict_t, e2: *mut edict_t) {
    let old_self = (*pr_global_struct).self_;
    let old_other = (*pr_global_struct).other;

    (*pr_global_struct).time = sv.time as f32;
    if (*e1).v.touch != 0 && (*e1).v.solid != SOLID_NOT as f32 {
        (*pr_global_struct).self_ = edict_to_prog(e1);
        (*pr_global_struct).other = edict_to_prog(e2);
        crate::pr_exec::pr_execute_program((*e1).v.touch);
    }
    if (*e2).v.touch != 0 && (*e2).v.solid != SOLID_NOT as f32 {
        (*pr_global_struct).self_ = edict_to_prog(e2);
        (*pr_global_struct).other = edict_to_prog(e1);
        crate::pr_exec::pr_execute_program((*e2).v.touch);
    }

    (*pr_global_struct).self_ = old_self;
    (*pr_global_struct).other = old_other;
}

unsafe fn sv_check_velocity(ent: *mut edict_t) {
    for i in 0..3 {
        if is_nan((*ent).v.velocity[i]) {
            Con_Printf(c"Got a NaN velocity on %s\n".as_ptr(), PR_GetString((*ent).v.classname));
            (*ent).v.velocity[i] = 0.0;
        }
        if is_nan((*ent).v.origin[i]) {
            Con_Printf(c"Got a NaN origin on %s\n".as_ptr(), PR_GetString((*ent).v.classname));
            (*ent).v.origin[i] = 0.0;
        }
        if (*ent).v.velocity[i] > sv_maxvelocity.value {
            (*ent).v.velocity[i] = sv_maxvelocity.value;
        } else if (*ent).v.velocity[i] < -sv_maxvelocity.value {
            (*ent).v.velocity[i] = -sv_maxvelocity.value;
        }
    }
}

/// FlyMoveDriver over a live edict: SV_Move traces, FL_ONGROUND/steptrace
/// bookkeeping, and SV_Impact (syncing origin/velocity around the QuakeC call,
/// which may mutate them or free the entity). The loop itself is the pure
/// `sv_phys_pure::fly_move`, shared with the differential harness.
struct EdictFlyDriver {
    ent: *mut edict_t,
    steptrace: *mut trace_t,
    trace: trace_t,
}

impl crate::sv_phys_pure::FlyMoveDriver for EdictFlyDriver {
    fn trace(&mut self, start: &[f32; 3], end: &[f32; 3], _bump: usize) -> crate::sv_phys_pure::FlyTrace {
        unsafe {
            self.trace = SV_Move(
                start.as_ptr(),
                (*self.ent).v.mins.as_ptr(),
                (*self.ent).v.maxs.as_ptr(),
                end.as_ptr(),
                0,
                self.ent,
            );
            crate::sv_phys_pure::FlyTrace {
                allsolid: self.trace.allsolid != 0,
                fraction: self.trace.fraction,
                endpos: self.trace.endpos,
                plane_normal: self.trace.plane.normal,
                has_ent: !self.trace.ent.is_null(),
                ent_solid_bsp: !self.trace.ent.is_null()
                    && (*self.trace.ent).v.solid == SOLID_BSP as f32,
            }
        }
    }

    fn hit_floor(&mut self, _bump: usize) {
        unsafe {
            (*self.ent).v.flags = ((*self.ent).v.flags as c_int | FL_ONGROUND) as f32;
            (*self.ent).v.groundentity = edict_to_prog(self.trace.ent);
        }
    }

    fn hit_step(&mut self, _bump: usize) {
        unsafe {
            if !self.steptrace.is_null() {
                *self.steptrace = self.trace; // save for player extrafriction
            }
        }
    }

    fn impact(&mut self, origin: &mut [f32; 3], velocity: &mut [f32; 3], _bump: usize) -> bool {
        unsafe {
            (*self.ent).v.origin = *origin;
            (*self.ent).v.velocity = *velocity;
            sv_impact(self.ent, self.trace.ent);
            *origin = (*self.ent).v.origin;
            *velocity = (*self.ent).v.velocity;
            (*self.ent).free != 0
        }
    }

    fn trace_ent_missing(&mut self) -> ! {
        unsafe { Sys_Error(c"SV_FlyMove: !trace.ent".as_ptr()) };
        unreachable!()
    }
}

unsafe fn sv_fly_move(ent: *mut edict_t, time: f32, steptrace: *mut trace_t) -> c_int {
    let mut origin = (*ent).v.origin;
    let mut velocity = (*ent).v.velocity;
    let mut drv = EdictFlyDriver { ent, steptrace, trace: core::mem::zeroed() };
    let blocked = crate::sv_phys_pure::fly_move(&mut drv, &mut origin, &mut velocity, time);
    (*ent).v.origin = origin;
    (*ent).v.velocity = velocity;
    blocked
}

unsafe fn sv_add_gravity(ent: *mut edict_t) {
    let val = GetEdictFieldValue(ent, c"gravity".as_ptr());
    let ent_gravity = if !val.is_null() && (*val)._float != 0.0 {
        (*val)._float
    } else {
        1.0
    };
    (*ent).v.velocity[2] = ((*ent).v.velocity[2] as f64
        - (ent_gravity * sv_gravity.value) as f64 * host_frametime) as f32;
}

unsafe fn sv_push_entity(ent: *mut edict_t, push: &[f32; 3]) -> trace_t {
    let mut end = [0f32; 3];
    for i in 0..3 {
        end[i] = (*ent).v.origin[i] + push[i];
    }

    let trace = if (*ent).v.movetype == MOVETYPE_FLYMISSILE as f32 {
        SV_Move(
            (*ent).v.origin.as_ptr(),
            (*ent).v.mins.as_ptr(),
            (*ent).v.maxs.as_ptr(),
            end.as_ptr(),
            MOVE_MISSILE,
            ent,
        )
    } else if (*ent).v.solid == SOLID_TRIGGER as f32 || (*ent).v.solid == SOLID_NOT as f32 {
        SV_Move(
            (*ent).v.origin.as_ptr(),
            (*ent).v.mins.as_ptr(),
            (*ent).v.maxs.as_ptr(),
            end.as_ptr(),
            MOVE_NOMONSTERS,
            ent,
        )
    } else {
        SV_Move(
            (*ent).v.origin.as_ptr(),
            (*ent).v.mins.as_ptr(),
            (*ent).v.maxs.as_ptr(),
            end.as_ptr(),
            MOVE_NORMAL,
            ent,
        )
    };

    (*ent).v.origin = trace.endpos;
    SV_LinkEdict(ent, 1);

    if !trace.ent.is_null() {
        sv_impact(ent, trace.ent);
    }
    trace
}

unsafe fn sv_push_move(pusher: *mut edict_t, movetime: f32) {
    if (*pusher).v.velocity[0] == 0.0
        && (*pusher).v.velocity[1] == 0.0
        && (*pusher).v.velocity[2] == 0.0
    {
        (*pusher).v.ltime += movetime;
        return;
    }

    let mut mins = [0f32; 3];
    let mut maxs = [0f32; 3];
    let mut mv = [0f32; 3];
    for i in 0..3 {
        mv[i] = (*pusher).v.velocity[i] * movetime;
        mins[i] = (*pusher).v.absmin[i] + mv[i];
        maxs[i] = (*pusher).v.absmax[i] + mv[i];
    }

    let pushorig = (*pusher).v.origin;
    for i in 0..3 {
        (*pusher).v.origin[i] += mv[i];
    }
    (*pusher).v.ltime += movetime;
    SV_LinkEdict(pusher, 0);

    let mut moved_edict: [*mut edict_t; MAX_EDICTS] = [core::ptr::null_mut(); MAX_EDICTS];
    let mut moved_from = [[0f32; 3]; MAX_EDICTS];
    let mut num_moved = 0usize;
    let mut check = next_edict(sv.edicts);
    let mut e = 1;
    while e < sv.num_edicts {
        'cont: {
            if (*check).free != 0 {
                break 'cont;
            }
            let mt = (*check).v.movetype as c_int;
            if mt == MOVETYPE_PUSH || mt == MOVETYPE_NONE || mt == MOVETYPE_NOCLIP {
                break 'cont;
            }

            // if the entity is standing on the pusher it will definitely move
            if !((*check).v.flags as c_int & FL_ONGROUND != 0
                && prog_to_edict((*check).v.groundentity) == pusher)
            {
                if (*check).v.absmin[0] >= maxs[0]
                    || (*check).v.absmin[1] >= maxs[1]
                    || (*check).v.absmin[2] >= maxs[2]
                    || (*check).v.absmax[0] <= mins[0]
                    || (*check).v.absmax[1] <= mins[1]
                    || (*check).v.absmax[2] <= mins[2]
                {
                    break 'cont;
                }
                if SV_TestEntityPosition(check).is_null() {
                    break 'cont;
                }
            }

            // remove the onground flag for non-players
            if (*check).v.movetype != MOVETYPE_WALK as f32 {
                (*check).v.flags = ((*check).v.flags as c_int & !FL_ONGROUND) as f32;
            }

            let entorig = (*check).v.origin;
            moved_from[num_moved] = (*check).v.origin;
            moved_edict[num_moved] = check;
            num_moved += 1;

            // try moving the contacted entity
            (*pusher).v.solid = SOLID_NOT as f32;
            sv_push_entity(check, &mv);
            (*pusher).v.solid = SOLID_BSP as f32;

            // if still inside the pusher, block
            let block = SV_TestEntityPosition(check);
            if !block.is_null() {
                if (*check).v.mins[0] == (*check).v.maxs[0] {
                    break 'cont;
                }
                if (*check).v.solid == SOLID_NOT as f32 || (*check).v.solid == SOLID_TRIGGER as f32 {
                    // corpse
                    (*check).v.mins[0] = 0.0;
                    (*check).v.mins[1] = 0.0;
                    (*check).v.maxs = (*check).v.mins;
                    break 'cont;
                }

                (*check).v.origin = entorig;
                SV_LinkEdict(check, 1);

                (*pusher).v.origin = pushorig;
                SV_LinkEdict(pusher, 0);
                (*pusher).v.ltime -= movetime;

                if (*pusher).v.blocked != 0 {
                    (*pr_global_struct).self_ = edict_to_prog(pusher);
                    (*pr_global_struct).other = edict_to_prog(check);
                    crate::pr_exec::pr_execute_program((*pusher).v.blocked);
                }

                // move back any entities we already moved
                for i in 0..num_moved {
                    (*moved_edict[i]).v.origin = moved_from[i];
                    SV_LinkEdict(moved_edict[i], 0);
                }
                return;
            }
        }
        e += 1;
        check = next_edict(check);
    }
}

unsafe fn sv_physics_pusher(ent: *mut edict_t) {
    let oldltime = (*ent).v.ltime;
    let thinktime = (*ent).v.nextthink;
    let movetime = if thinktime < (*ent).v.ltime + host_frametime as f32 {
        let m = thinktime - (*ent).v.ltime;
        if m < 0.0 {
            0.0
        } else {
            m
        }
    } else {
        host_frametime as f32
    };

    if movetime != 0.0 {
        sv_push_move(ent, movetime); // advances ent->v.ltime if not blocked
    }

    if thinktime > oldltime && thinktime <= (*ent).v.ltime {
        (*ent).v.nextthink = 0.0;
        (*pr_global_struct).time = sv.time as f32;
        (*pr_global_struct).self_ = edict_to_prog(ent);
        (*pr_global_struct).other = edict_to_prog(sv.edicts);
        crate::pr_exec::pr_execute_program((*ent).v.think);
        if (*ent).free != 0 {}
    }
}

unsafe fn sv_check_stuck(ent: *mut edict_t) {
    if SV_TestEntityPosition(ent).is_null() {
        (*ent).v.oldorigin = (*ent).v.origin;
        return;
    }

    let org = (*ent).v.origin;
    (*ent).v.origin = (*ent).v.oldorigin;
    if SV_TestEntityPosition(ent).is_null() {
        Con_DPrintf(c"Unstuck.\n".as_ptr());
        SV_LinkEdict(ent, 1);
        return;
    }

    let mut z = 0;
    while z < 18 {
        let mut i = -1;
        while i <= 1 {
            let mut j = -1;
            while j <= 1 {
                (*ent).v.origin[0] = org[0] + i as f32;
                (*ent).v.origin[1] = org[1] + j as f32;
                (*ent).v.origin[2] = org[2] + z as f32;
                if SV_TestEntityPosition(ent).is_null() {
                    Con_DPrintf(c"Unstuck.\n".as_ptr());
                    SV_LinkEdict(ent, 1);
                    return;
                }
                j += 1;
            }
            i += 1;
        }
        z += 1;
    }

    (*ent).v.origin = org;
    Con_DPrintf(c"player is stuck.\n".as_ptr());
}

unsafe fn sv_check_water(ent: *mut edict_t) -> c_int {
    let mut point = [0f32; 3];
    point[0] = (*ent).v.origin[0];
    point[1] = (*ent).v.origin[1];
    point[2] = (*ent).v.origin[2] + (*ent).v.mins[2] + 1.0;

    (*ent).v.waterlevel = 0.0;
    (*ent).v.watertype = CONTENTS_EMPTY as f32;
    let mut cont = SV_PointContents(point.as_ptr());
    if cont <= CONTENTS_WATER {
        (*ent).v.watertype = cont as f32;
        (*ent).v.waterlevel = 1.0;
        point[2] = (*ent).v.origin[2] + ((*ent).v.mins[2] + (*ent).v.maxs[2]) * 0.5;
        cont = SV_PointContents(point.as_ptr());
        if cont <= CONTENTS_WATER {
            (*ent).v.waterlevel = 2.0;
            point[2] = (*ent).v.origin[2] + (*ent).v.view_ofs[2];
            cont = SV_PointContents(point.as_ptr());
            if cont <= CONTENTS_WATER {
                (*ent).v.waterlevel = 3.0;
            }
        }
    }

    ((*ent).v.waterlevel > 1.0) as c_int
}

unsafe fn sv_wall_friction(ent: *mut edict_t, trace: *mut trace_t) {
    let mut forward = [0f32; 3];
    let mut right = [0f32; 3];
    let mut up = [0f32; 3];
    AngleVectors(
        (*ent).v.v_angle.as_ptr(),
        forward.as_mut_ptr(),
        right.as_mut_ptr(),
        up.as_mut_ptr(),
    );
    let mut d = dot(&(*trace).plane.normal, &forward);

    d += 0.5;
    if d >= 0.0 {
        return;
    }

    // cut the tangential velocity
    let i = dot(&(*trace).plane.normal, &(*ent).v.velocity);
    let mut into = [0f32; 3];
    for k in 0..3 {
        into[k] = (*trace).plane.normal[k] * i;
    }
    let mut side = [0f32; 3];
    for k in 0..3 {
        side[k] = (*ent).v.velocity[k] - into[k];
    }

    (*ent).v.velocity[0] = side[0] * (1.0 + d);
    (*ent).v.velocity[1] = side[1] * (1.0 + d);
}

unsafe fn sv_try_unstick(ent: *mut edict_t, oldvel: &[f32; 3]) -> c_int {
    let oldorg = (*ent).v.origin;
    let mut dir = [0f32; 3];

    for i in 0..8 {
        match i {
            0 => {
                dir[0] = 2.0;
                dir[1] = 0.0;
            }
            1 => {
                dir[0] = 0.0;
                dir[1] = 2.0;
            }
            2 => {
                dir[0] = -2.0;
                dir[1] = 0.0;
            }
            3 => {
                dir[0] = 0.0;
                dir[1] = -2.0;
            }
            4 => {
                dir[0] = 2.0;
                dir[1] = 2.0;
            }
            5 => {
                dir[0] = -2.0;
                dir[1] = 2.0;
            }
            6 => {
                dir[0] = 2.0;
                dir[1] = -2.0;
            }
            _ => {
                dir[0] = -2.0;
                dir[1] = -2.0;
            }
        }

        sv_push_entity(ent, &dir);

        // retry the original move
        (*ent).v.velocity[0] = oldvel[0];
        (*ent).v.velocity[1] = oldvel[1];
        (*ent).v.velocity[2] = 0.0;
        let mut steptrace: trace_t = core::mem::zeroed();
        let clip = sv_fly_move(ent, 0.1, &mut steptrace);

        if fabs((oldorg[1] - (*ent).v.origin[1]) as f64) > 4.0
            || fabs((oldorg[0] - (*ent).v.origin[0]) as f64) > 4.0
        {
            return clip;
        }

        // go back and try again
        (*ent).v.origin = oldorg;
    }

    (*ent).v.velocity = [0.0; 3];
    7 // still not moving
}

unsafe fn sv_walk_move(ent: *mut edict_t) {
    let oldonground = (*ent).v.flags as c_int & FL_ONGROUND;
    (*ent).v.flags = ((*ent).v.flags as c_int & !FL_ONGROUND) as f32;

    let oldorg = (*ent).v.origin;
    let oldvel = (*ent).v.velocity;

    let mut steptrace: trace_t = core::mem::zeroed();
    let mut clip = sv_fly_move(ent, host_frametime as f32, &mut steptrace);

    if clip & 2 == 0 {
        return; // move didn't block on a step
    }
    if oldonground == 0 && (*ent).v.waterlevel == 0.0 {
        return; // don't stair up while jumping
    }
    if (*ent).v.movetype != MOVETYPE_WALK as f32 {
        return; // gibbed by a trigger
    }
    if sv_nostep.value != 0.0 {
        return;
    }
    if (*sv_player).v.flags as c_int & FL_WATERJUMP != 0 {
        return;
    }

    let nosteporg = (*ent).v.origin;
    let nostepvel = (*ent).v.velocity;

    // try moving up and forward to go up a step
    (*ent).v.origin = oldorg; // back to start pos

    let mut upmove = [0f32; 3];
    let mut downmove = [0f32; 3];
    upmove[2] = STEPSIZE;
    // C: `-STEPSIZE + oldvel[2]*host_frametime` is one double expression rounded
    // once to float on store. Rounding the product to f32 first would double-round
    // and could flip the ground decision; keep it all in f64, round once.
    downmove[2] = (-(STEPSIZE as f64) + oldvel[2] as f64 * host_frametime) as f32;

    // move up
    sv_push_entity(ent, &upmove);

    // move forward
    (*ent).v.velocity[0] = oldvel[0];
    (*ent).v.velocity[1] = oldvel[1];
    (*ent).v.velocity[2] = 0.0;
    clip = sv_fly_move(ent, host_frametime as f32, &mut steptrace);

    // check for stuckness (limited float precision in the clipping hulls)
    if clip != 0
        && fabs((oldorg[1] - (*ent).v.origin[1]) as f64) < 0.03125
        && fabs((oldorg[0] - (*ent).v.origin[0]) as f64) < 0.03125
    {
        clip = sv_try_unstick(ent, &oldvel);
    }

    // extra friction based on view angle
    if clip & 2 != 0 {
        sv_wall_friction(ent, &mut steptrace);
    }

    // move down
    let downtrace = sv_push_entity(ent, &downmove);

    if downtrace.plane.normal[2] > 0.7 {
        if (*ent).v.solid == SOLID_BSP as f32 {
            (*ent).v.flags = ((*ent).v.flags as c_int | FL_ONGROUND) as f32;
            (*ent).v.groundentity = edict_to_prog(downtrace.ent);
        }
    } else {
        // push down didn't end on good ground — use the no-step move
        (*ent).v.origin = nosteporg;
        (*ent).v.velocity = nostepvel;
    }
}

unsafe fn sv_physics_client(ent: *mut edict_t, num: c_int, par: bool) {
    if (*svs.clients.offset((num - 1) as isize)).active == 0 {
        return; // unconnected slot
    }

    // standard client pre-think
    (*pr_global_struct).time = sv.time as f32;
    (*pr_global_struct).self_ = edict_to_prog(ent);
    crate::pr_exec::pr_execute_program((*pr_global_struct).PlayerPreThink);

    sv_check_velocity(ent);

    match (*ent).v.movetype as c_int {
        MOVETYPE_NONE => {
            if sv_run_think(ent) == 0 {
                return;
            }
        }
        MOVETYPE_WALK => {
            if sv_run_think(ent) == 0 {
                return;
            }
            if sv_check_water(ent) == 0 && (*ent).v.flags as c_int & FL_WATERJUMP == 0 {
                sv_add_gravity(ent);
            }
            sv_check_stuck(ent);
            sv_walk_move(ent);
        }
        MOVETYPE_TOSS | MOVETYPE_BOUNCE => {
            sv_physics_toss(ent, par);
        }
        MOVETYPE_FLY => {
            if sv_run_think(ent) == 0 {
                return;
            }
            sv_fly_move(ent, host_frametime as f32, core::ptr::null_mut());
        }
        MOVETYPE_NOCLIP => {
            if sv_run_think(ent) == 0 {
                return;
            }
            for i in 0..3 {
                (*ent).v.origin[i] =
                    ((*ent).v.origin[i] as f64 + host_frametime * (*ent).v.velocity[i] as f64) as f32;
            }
        }
        mt => {
            Sys_Error(c"SV_Physics_client: bad movetype %i".as_ptr(), mt);
        }
    }

    // standard player post-think
    SV_LinkEdict(ent, 1);
    (*pr_global_struct).time = sv.time as f32;
    (*pr_global_struct).self_ = edict_to_prog(ent);
    crate::pr_exec::pr_execute_program((*pr_global_struct).PlayerPostThink);
}

unsafe fn sv_physics_none(ent: *mut edict_t) {
    sv_run_think(ent);
}

unsafe fn sv_physics_noclip(ent: *mut edict_t) {
    if sv_run_think(ent) == 0 {
        return;
    }
    for i in 0..3 {
        (*ent).v.angles[i] =
            ((*ent).v.angles[i] as f64 + host_frametime * (*ent).v.avelocity[i] as f64) as f32;
        (*ent).v.origin[i] =
            ((*ent).v.origin[i] as f64 + host_frametime * (*ent).v.velocity[i] as f64) as f32;
    }
    SV_LinkEdict(ent, 0);
}

unsafe fn sv_check_water_transition(ent: *mut edict_t, par: bool) {
    let cont = SV_PointContents((*ent).v.origin.as_ptr());
    if (*ent).v.watertype == 0.0 {
        // just spawned here
        (*ent).v.watertype = cont as f32;
        (*ent).v.waterlevel = 1.0;
        return;
    }

    if cont <= CONTENTS_WATER {
        if (*ent).v.watertype == CONTENTS_EMPTY as f32 {
            splash_sound(ent, par);
        }
        (*ent).v.watertype = cont as f32;
        (*ent).v.waterlevel = 1.0;
    } else {
        if (*ent).v.watertype != CONTENTS_EMPTY as f32 {
            splash_sound(ent, par);
        }
        (*ent).v.watertype = CONTENTS_EMPTY as f32;
        (*ent).v.waterlevel = cont as f32;
    }
}

unsafe fn sv_physics_toss(ent: *mut edict_t, par: bool) {
    // regular thinking
    if sv_run_think(ent) == 0 {
        return;
    }

    // if onground, return without moving
    if (*ent).v.flags as c_int & FL_ONGROUND != 0 {
        return;
    }

    sv_check_velocity(ent);

    // add gravity
    if (*ent).v.movetype != MOVETYPE_FLY as f32 && (*ent).v.movetype != MOVETYPE_FLYMISSILE as f32 {
        sv_add_gravity(ent);
    }

    // move angles
    for i in 0..3 {
        (*ent).v.angles[i] =
            ((*ent).v.angles[i] as f64 + host_frametime * (*ent).v.avelocity[i] as f64) as f32;
    }

    // move origin
    let mut move_ = [0f32; 3];
    for i in 0..3 {
        move_[i] = (*ent).v.velocity[i] * host_frametime as f32;
    }
    let trace = sv_push_entity(ent, &move_);
    if trace.fraction == 1.0 {
        return;
    }
    if (*ent).free != 0 {
        return;
    }

    let backoff = if (*ent).v.movetype == MOVETYPE_BOUNCE as f32 {
        1.5
    } else {
        1.0
    };

    let v = (*ent).v.velocity;
    let mut out = [0f32; 3];
    clip_velocity(&v, &trace.plane.normal, &mut out, backoff);
    (*ent).v.velocity = out;

    // stop if on ground
    if trace.plane.normal[2] > 0.7
        && ((*ent).v.velocity[2] < 60.0 || (*ent).v.movetype != MOVETYPE_BOUNCE as f32)
    {
        (*ent).v.flags = ((*ent).v.flags as c_int | FL_ONGROUND) as f32;
        (*ent).v.groundentity = edict_to_prog(trace.ent);
        (*ent).v.velocity = [0.0; 3];
        (*ent).v.avelocity = [0.0; 3];

        // sv_debris: a QuakeC bounce entity coming to rest leaves permanent
        // engine-owned chunks. Only QC entities qualify (classname != 0) —
        // engine debris and gibstorm gibs have classname 0, so chunks can't
        // recursively spawn chunks. The spawn itself is DEFERRED: this code
        // runs inside the parallel pass, where allocating edicts would make
        // arena order (and thus the statehash) depend on thread scheduling.
        // Requests queue up here and sv_spawn_debris() drains them serially,
        // sorted by entity index, after the physics loops.
        if sv_debris.value != 0.0
            && (*ent).v.classname != 0
            && (*ent).v.movetype == MOVETYPE_BOUNCE as f32
        {
            let idx =
                ((ent as usize - sv.edicts as usize) / pr_edict_size as usize) as c_int;
            if let Ok(mut q) = DEBRIS_QUEUE.lock() {
                q.push(DebrisReq { idx, org: (*ent).v.origin });
            }
        }
    }

    sv_check_water_transition(ent, par);
}

/// Emit (or defer, in the parallel pass) an entity's water-entry/exit splash.
/// D-SV-2: `SV_StartSound` appends to the C `sv.datagram`, which is not
/// thread-safe — the parallel pass queues the request instead and
/// `sv_flush_deferred_sounds` replays it after the physics loops in entity
/// index order (deterministic, race-free). Serial behavior is unchanged.
unsafe fn splash_sound(ent: *mut edict_t, par: bool) {
    if par {
        let idx =
            ((ent as usize - sv.edicts as usize) / pr_edict_size as usize) as c_int;
        if let Ok(mut q) = SOUND_QUEUE.lock() {
            q.push(idx);
        }
    } else {
        SV_StartSound(ent, 0, c"misc/h2ohit1.wav".as_ptr(), 255, 1.0);
    }
}

/// Deferred sound requests from the parallel pass — see splash_sound.
static SOUND_QUEUE: std::sync::Mutex<Vec<c_int>> = std::sync::Mutex::new(Vec::new());

/// Replay deferred splash sounds after the physics loops, sorted by entity
/// index. An entity can transition at most once per frame, so index order is
/// total and the replay matches what a serial pass would have emitted.
unsafe fn sv_flush_deferred_sounds() {
    let reqs = match SOUND_QUEUE.lock() {
        Ok(mut q) => {
            if q.is_empty() {
                return;
            }
            q.sort_unstable();
            std::mem::take(&mut *q)
        }
        Err(_) => return,
    };
    for idx in reqs {
        let e = edict_at(idx, pr_edict_size as usize);
        SV_StartSound(e, 0, c"misc/h2ohit1.wav".as_ptr(), 255, 1.0);
    }
}

/// A deferred debris-spawn request — see the sv_debris hook in
/// sv_physics_toss. Sorted by `idx` before spawning so the edict allocation
/// order (and the resulting statehash) is independent of which thread
/// processed the impact.
struct DebrisReq {
    idx: c_int,
    org: [f32; 3],
}
static DEBRIS_QUEUE: std::sync::Mutex<Vec<DebrisReq>> = std::sync::Mutex::new(Vec::new());

/// Drain the deferred debris queue: spawn 3 persistent SOLID_NOT bounce
/// chunks per rest event, seeded deterministically from the impact (entity
/// index + quantized origin), so two runs of the same sim produce
/// bit-identical debris. Chunks have no think and never despawn.
unsafe fn sv_spawn_debris() {
    let mut q = match DEBRIS_QUEUE.lock() {
        Ok(q) => q,
        Err(_) => return,
    };
    if q.is_empty() {
        return;
    }
    q.sort_by_key(|r| r.idx);
    let model = SV_ModelIndex(c"progs/player.mdl".as_ptr()); // always precached
    for req in q.drain(..) {
        let mut seed = (req.idx as u32).wrapping_mul(2654435761)
            ^ req.org[0].to_bits()
            ^ req.org[1].to_bits().rotate_left(11)
            ^ req.org[2].to_bits().rotate_left(22);
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5 // -0.5 ..= 0.5
        };
        for _ in 0..3 {
            if sv.num_edicts >= sv.max_edicts - 4 {
                return; // arena nearly full — debris yields to live entities
            }
            let e = crate::pr_edict_arena::ed_alloc();
            (*e).v.movetype = MOVETYPE_BOUNCE as f32;
            (*e).v.solid = 0.0; // SOLID_NOT — no areanode mutation
            (*e).v.modelindex = model as f32;
            (*e).v.nextthink = 0.0; // no think — parallel-safe, never removed
            (*e).v.origin =
                [req.org[0] + rnd() * 16.0, req.org[1] + rnd() * 16.0, req.org[2] + 8.0];
            (*e).v.velocity = [rnd() * 300.0, rnd() * 300.0, 120.0 + (rnd() + 0.5) * 160.0];
            (*e).v.avelocity = [rnd() * 600.0, rnd() * 600.0, rnd() * 600.0];
            SV_LinkEdict(e, 0);
        }
    }
}

unsafe fn sv_physics_step(ent: *mut edict_t, par: bool) {
    // freefall if not onground
    if (*ent).v.flags as c_int & (FL_ONGROUND | FL_FLY | FL_SWIM) == 0 {
        let hitsound = (*ent).v.velocity[2] < sv_gravity.value * -0.1;

        sv_add_gravity(ent);
        sv_check_velocity(ent);
        sv_fly_move(ent, host_frametime as f32, core::ptr::null_mut());
        SV_LinkEdict(ent, 1);

        if (*ent).v.flags as c_int & FL_ONGROUND != 0 && hitsound {
            // just hit ground
            SV_StartSound(ent, 0, c"demon/dland2.wav".as_ptr(), 255, 1.0);
        }
    }

    sv_run_think(ent);
    sv_check_water_transition(ent, par);
}

/// One entity's physics step — the body of the SV_Physics loop, factored so both
/// the serial loop and the parallel pass dispatch through it.
#[inline]
unsafe fn step_one(ent: *mut edict_t, i: c_int, par: bool) {
    if (*pr_global_struct).force_retouch != 0.0 {
        SV_LinkEdict(ent, 1); // force retouch even for stationary
    }
    if i > 0 && i <= svs.maxclients {
        sv_physics_client(ent, i, par);
    } else {
        match (*ent).v.movetype as c_int {
            MOVETYPE_PUSH => sv_physics_pusher(ent),
            MOVETYPE_NONE => sv_physics_none(ent),
            MOVETYPE_NOCLIP => sv_physics_noclip(ent),
            MOVETYPE_STEP => sv_physics_step(ent, par),
            MOVETYPE_TOSS | MOVETYPE_BOUNCE | MOVETYPE_FLY | MOVETYPE_FLYMISSILE => {
                sv_physics_toss(ent, par)
            }
            mt => {
                Sys_Error(c"SV_Physics: bad movetype %i".as_ptr(), mt);
            }
        }
    }
}

#[inline]
unsafe fn edict_at(i: c_int, stride: usize) -> *mut edict_t {
    (sv.edicts as *mut u8).add(i as usize * stride) as *mut edict_t
}

/// Step the parallel-safe set across the work pool. An entity qualifies only if
/// it is active, non-client (`i > maxclients`), classified island-safe, and
/// SOLID_NOT — that last point is what makes it sound to run concurrently:
/// SV_LinkEdict skips the areanode insertion for SOLID_NOT, so these entities
/// mutate no shared structure, and being island-disjoint they neither read nor
/// fire touch on anyone. The closure recomputes the index from the pointer.
unsafe fn run_parallel_set(n: c_int, base: usize, stride: usize, maxcl: c_int, safe: &[bool]) {
    crate::pr_edict_arena::EdictArena::current().par_each(0, n, move |e| {
        let i = ((e as usize - base) / stride) as c_int;
        if i > maxcl && safe[i as usize] && (*e).free == 0 && (*e).v.solid == SOLID_NOT as f32 {
            step_one(e, i, true);
        }
    });
}

// Persistent per-frame buffers for the hybrid path, reused across server frames
// so it doesn't allocate a fresh descriptor Vec + island grid every frame. Only
// touched on the main thread (the parallel pass merely reads the resulting mask).
static mut ISLAND_DESCS: Vec<crate::sim_islands::EntDesc> = Vec::new();
static mut ISLAND_SCRATCH: Option<crate::sim_islands::ClassifyScratch> = None;
// Snapshot buffers for the sv_parallel >= 2 self-check — two full edict-arena
// copies per frame in that mode, so reuse the backing storage instead of
// allocating ~2×1MB fresh each frame. Main-thread only, like the above.
static mut CHECK_SNAP: Vec<u8> = Vec::new();
static mut CHECK_PAR: Vec<u8> = Vec::new();

/// Hybrid SV_Physics: parallel-safe entities across the pool, everyone else
/// serial in index order. Byte-identical to the serial loop by construction.
/// `sv_parallel >= 2` adds a per-frame serial-vs-parallel self-check on the
/// parallel set (a runtime byte-exactness gate).
unsafe fn sv_physics_parallel(n: c_int) {
    let ft = host_frametime;
    let grav = sv_gravity.value;
    let maxcl = svs.maxclients;
    let base = sv.edicts as usize;
    let stride = pr_edict_size as usize;

    // descriptors + island classification, reusing persistent buffers
    let descs = &mut *core::ptr::addr_of_mut!(ISLAND_DESCS);
    descs.clear();
    for i in 0..n {
        descs.push(crate::sim_islands::describe(edict_at(i, stride), sv.time, ft, grav));
    }
    let scratch =
        (*core::ptr::addr_of_mut!(ISLAND_SCRATCH)).get_or_insert_with(Default::default);
    let safe = scratch.classify(descs.as_slice());

    let par_ok = |i: c_int| -> bool {
        let e = edict_at(i, stride);
        (*e).free == 0 && i > maxcl && safe[i as usize] && (*e).v.solid == SOLID_NOT as f32
    };

    if sv_parallel.value >= 2.0 {
        let nsafe = (0..n).filter(|&i| par_ok(i)).count() as c_int;
        Con_DPrintf(c"sv_parallel: %i/%i entities parallel-safe\n".as_ptr(), nsafe, n);
        // run the parallel set both ways from the same start state and compare
        // (usize math: n * pr_edict_size in c_int could overflow for a hostile
        // progs that bloats pr_edict_size)
        let bytes = (n as usize) * (pr_edict_size as usize);
        let snap = &mut *core::ptr::addr_of_mut!(CHECK_SNAP);
        snap.clear();
        snap.extend_from_slice(core::slice::from_raw_parts(sv.edicts as *const u8, bytes));
        run_parallel_set(n, base, stride, maxcl, safe);
        let par_result = &mut *core::ptr::addr_of_mut!(CHECK_PAR);
        par_result.clear();
        par_result.extend_from_slice(core::slice::from_raw_parts(sv.edicts as *const u8, bytes));
        core::ptr::copy_nonoverlapping(snap.as_ptr(), sv.edicts as *mut u8, bytes);
        // the probe run queued its own debris/sound requests; the serial rerun
        // below re-queues the same impacts — drop the probe's copies
        if let Ok(mut q) = DEBRIS_QUEUE.lock() {
            q.clear();
        }
        if let Ok(mut q) = SOUND_QUEUE.lock() {
            q.clear();
        }
        let mut ent = sv.edicts;
        let mut i = 0;
        while i < n {
            if par_ok(i) {
                step_one(ent, i, false);
            }
            i += 1;
            ent = next_edict(ent);
        }
        if core::slice::from_raw_parts(sv.edicts as *const u8, bytes) != par_result.as_slice() {
            Con_Printf(c"sv_parallel: DIVERGENCE serial vs parallel this frame!\n".as_ptr());
        }
    } else {
        // Parallel pay-off needs a real batch: pool dispatch over a handful
        // of entities costs more than stepping them in place, and the result
        // is identical by construction either way. Vanilla play (a few dozen
        // safe entities at most) stays on the serial path; gibstorm/debris
        // scale crosses the threshold immediately.
        let nsafe = (0..n).filter(|&i| par_ok(i)).count();
        if nsafe >= 32 {
            run_parallel_set(n, base, stride, maxcl, safe);
        } else {
            let mut ent = sv.edicts;
            let mut i = 0;
            while i < n {
                if par_ok(i) {
                    step_one(ent, i, false);
                }
                i += 1;
                ent = next_edict(ent);
            }
        }
    }

    // everyone else, serial, in index order
    let mut ent = sv.edicts;
    let mut i = 0;
    while i < n {
        if (*ent).free == 0 && !par_ok(i) {
            step_one(ent, i, false);
        }
        i += 1;
        ent = next_edict(ent);
    }
}

/// Deterministic FNV-1a checksum of the whole sim's QC field state — the entvars
/// block of every edict (origin/angles/velocity/frame/think/... — all floats, ints,
/// string + function offsets, NO engine pointers). Skips the edict header (the
/// `free` flag and `area` link pointers), whose addresses differ across processes,
/// so the hash is reproducible run-to-run and comparable against a frozen-C build.
// Server-local deterministic RNG for the statehash harness. With the harness OFF
// this is plain libc rand() (normal play is byte-exact); with it ON, server
// randomness is isolated from libc rand() — which the client and startup also draw
// from at render-timing-dependent rates, the actual source of run-to-run sim
// divergence. All server-side rand() sites (PF_random + the SV_NewChaseDir /
// SV_MoveToGoal monster-pathing draws) route through this.
static mut SV_RNG: u32 = 0x2545_f491;
extern "C" {
    fn rand() -> c_int;
}
pub(crate) unsafe fn sv_det_rand() -> c_int {
    if sv_statehash.value != 0.0 {
        SV_RNG = SV_RNG.wrapping_mul(1103515245).wrapping_add(12345);
        ((SV_RNG >> 16) & 0x7fff) as c_int
    } else {
        rand()
    }
}

unsafe fn edict_qc_hash(i: usize) -> u64 {
    let stride = pr_edict_size as usize;
    let base = sv.edicts as *const u8;
    let v_off = core::ptr::addr_of!((*sv.edicts).v) as *const u8 as usize - sv.edicts as usize;
    let qc = core::slice::from_raw_parts(base.add(i * stride + v_off), stride - v_off);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a
    for &b in qc {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

unsafe fn sv_state_checksum() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for i in 0..sv.num_edicts as usize {
        h ^= edict_qc_hash(i);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[no_mangle]
pub unsafe extern "C" fn SV_Physics() {
    let prof_t0 = if sv_simprof.value != 0.0 { Sys_FloatTime() } else { 0.0 };

    // let the progs know a new frame has started
    (*pr_global_struct).self_ = edict_to_prog(sv.edicts);
    (*pr_global_struct).other = edict_to_prog(sv.edicts);
    (*pr_global_struct).time = sv.time as f32;
    crate::pr_exec::pr_execute_program((*pr_global_struct).StartFrame);

    let n = sv.num_edicts;
    // hybrid only when enabled AND no forced retouch (force_retouch re-links every
    // entity into the shared areanode tree — not parallel-safe)
    if sv_parallel.value != 0.0 && (*pr_global_struct).force_retouch == 0.0 {
        sv_physics_parallel(n);
    } else {
        // treat each object in turn
        let mut ent = sv.edicts;
        let mut i = 0;
        while i < n {
            if (*ent).free == 0 {
                step_one(ent, i, false);
            }
            i += 1;
            ent = next_edict(ent);
        }
    }

    if (*pr_global_struct).force_retouch != 0.0 {
        (*pr_global_struct).force_retouch -= 1.0;
    }

    // spawn this frame's deferred battlefield debris (no-op unless sv_debris
    // queued requests) — serial, index-sorted, after all physics ran
    sv_spawn_debris();
    sv_flush_deferred_sounds();

    sv.time += host_frametime;

    if sv_simprof.value != 0.0 {
        static mut PROF_ACC: f64 = 0.0;
        static mut PROF_CNT: u32 = 0;
        PROF_ACC += Sys_FloatTime() - prof_t0;
        PROF_CNT += 1;
        if PROF_CNT >= 72 {
            Con_Printf(
                c"sv_simprof: SV_Physics %.3f ms/frame avg (%i edicts, sv_parallel %i)\n".as_ptr(),
                PROF_ACC / PROF_CNT as f64 * 1000.0,
                sv.num_edicts,
                sv_parallel.value as c_int,
            );
            PROF_ACC = 0.0;
            PROF_CNT = 0;
        }
    }

    if sv_statehash.value != 0.0 {
        static mut FRAME: u32 = 0;
        FRAME += 1;
        Con_Printf(c"STATEHASH %016llx\n".as_ptr(), sv_state_checksum());
        // verify-sim self-termination: after the requested number of hashed
        // frames the scripted -dedicated run has produced its full stream;
        // queue `quit` so the harness gets its exit without timeouts.
        if sv_simframes.value > 0.0 && FRAME >= sv_simframes.value as u32 {
            Cbuf_AddText(c"quit\n".as_ptr());
        }
        // sv_statehash >= 2: per-entity dump (index, classname, origin, per-entity
        // hash) for the first frames, to pinpoint which entity/field diverges when
        // two runs' STATEHASH sequences differ.
        if sv_statehash.value >= 2.0 && FRAME <= 64 {
            let stride = pr_edict_size as usize;
            for i in 0..sv.num_edicts as usize {
                let e = (sv.edicts as *const u8).add(i * stride) as *const edict_t;
                if (*e).free == 0 {
                    let o = (*e).v.origin;
                    Con_Printf(
                        c"EDUMP f%i i%i cls=%i org=%.3f,%.3f,%.3f h=%016llx\n".as_ptr(),
                        FRAME, i as c_int, (*e).v.classname, o[0] as f64, o[1] as f64, o[2] as f64,
                        edict_qc_hash(i),
                    );
                }
            }
        }
    }
}
