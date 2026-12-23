//! Pure-state port of the SV_ClientThink movement path (sv_user.c) for the
//! differential harness — diff baseline cref/sv_user_ref.c::SVU_ClientThink.
//! Same discipline as sv_phys_pure.rs: the file-static working globals and the
//! touched player fields become an explicit state struct, and the impure
//! edges (the friction dropoff SV_Move probe) become a state field the
//! harness presets. The engine's real `sv_user.rs` keeps the static/edict
//! form; this module exists so both sides can be driven from one fixture.
//!
//! Bit-exactness notes (the vanilla float/double promotion points are
//! preserved deliberately — see D-SU-1):
//! - `newspeed = speed - host_frametime*control*friction` computes in f64
//!   (host_frametime is double) and stores to f32.
//! - `accelspeed = sv_accelerate.value*wishspeed * host_frametime` rounds
//!   the float×float product FIRST, then promotes to double (vanilla C).
//! - `len -= 10*host_frametime` subtracts in double from the promoted len,
//!   storing back to float (vanilla C `len -=` compound semantics).
//! - `wishspeed *= 0.7` computes in double, stores to f32.
//! - `sv.time` is double: the teleport_time comparisons promote the f32
//!   field to f64 before comparing.

use crate::math::{AngleVectors, Length, VectorNormalize};

pub const MOVETYPE_NONE: i32 = 0;
pub const MOVETYPE_WALK: i32 = 3;
pub const MOVETYPE_NOCLIP: i32 = 8;
pub const FL_ONGROUND: i32 = 512;
pub const FL_WATERJUMP: i32 = 2048;

/// Vanilla C DotProduct: three f32 products, left-associated f32 sums.
#[inline]
fn dot3(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Inlined V_CalcRoll (view.c) over the state's roll cvar values — the
/// shared core is validated by view_parity; this is fixture plumbing.
fn state_v_calc_roll(angles: &[f32; 3], velocity: &[f32; 3], rollangle: f32, rollspeed: f32) -> f32 {
    let mut forward = [0f32; 3];
    let mut right = [0f32; 3];
    let mut up = [0f32; 3];
    AngleVectors(angles, &mut forward, &mut right, &mut up);
    let mut side = dot3(velocity, &right);
    let sign = if side < 0.0 { -1.0 } else { 1.0 };
    side = side.abs();

    let value = rollangle;
    if side < rollspeed {
        side = side * value / rollspeed;
    } else {
        side = value;
    }

    side * sign
}

#[derive(Clone, Debug)]
pub struct UserCmd {
    pub viewangles: [f32; 3],
    pub forwardmove: f32,
    pub sidemove: f32,
    pub upmove: f32,
}

impl Default for UserCmd {
    fn default() -> Self {
        UserCmd { viewangles: [0.0; 3], forwardmove: 0.0, sidemove: 0.0, upmove: 0.0 }
    }
}

#[derive(Clone, Debug)]
pub struct SvUserState {
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub angles: [f32; 3],
    pub v_angle: [f32; 3],
    pub punchangle: [f32; 3],
    pub movedir: [f32; 3],
    pub mins: [f32; 3],
    pub movetype: f32,
    pub flags: f32,
    pub health: f32,
    pub waterlevel: f32,
    pub teleport_time: f32,
    pub fixangle: f32,
    pub cmd: UserCmd,
    pub sv_time: f64,
    pub friction: f32,
    pub stopspeed: f32,
    pub maxspeed: f32,
    pub accelerate: f32,
    pub edgefriction: f32,
    pub frametime: f64,
    pub trace_fraction: f32,
    pub rollangle: f32,
    pub rollspeed: f32,
}

impl Default for SvUserState {
    fn default() -> Self {
        SvUserState {
            origin: [0.0; 3],
            velocity: [0.0; 3],
            angles: [0.0; 3],
            v_angle: [0.0; 3],
            punchangle: [0.0; 3],
            movedir: [0.0; 3],
            mins: [0.0; 3],
            movetype: MOVETYPE_WALK as f32,
            flags: 0.0,
            health: 100.0,
            waterlevel: 0.0,
            teleport_time: 0.0,
            fixangle: 0.0,
            cmd: UserCmd::default(),
            sv_time: 0.0,
            friction: 4.0,
            stopspeed: 100.0,
            maxspeed: 320.0,
            accelerate: 10.0,
            edgefriction: 2.0,
            frametime: 0.0,
            trace_fraction: 0.0,
            rollangle: 2.0,
            rollspeed: 200.0,
        }
    }
}

struct Work {
    forward: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    wishdir: [f32; 3],
    wishspeed: f32,
    onground: i32,
}

fn svu_user_friction(s: &mut SvUserState, w: &mut Work) {
    let speed = ((s.velocity[0] * s.velocity[0] + s.velocity[1] * s.velocity[1]) as f64).sqrt() as f32;
    if speed == 0.0 {
        return;
    }

    // if the leading edge is over a dropoff, increase friction
    let start0 = s.origin[0] + s.velocity[0] / speed * 16.0;
    let start1 = s.origin[1] + s.velocity[1] / speed * 16.0;
    let _ = (start0, start1); // the probe start/stop only feed SV_Move, whose
    let _ = w; // fraction arrives via s.trace_fraction
    let friction = if s.trace_fraction == 1.0 {
        s.friction * s.edgefriction
    } else {
        s.friction
    };

    // apply friction
    let control = if speed < s.stopspeed { s.stopspeed } else { speed };
    let mut newspeed = (speed as f64 - s.frametime * control as f64 * friction as f64) as f32;
    if newspeed < 0.0 {
        newspeed = 0.0;
    }
    newspeed /= speed;

    s.velocity[0] *= newspeed;
    s.velocity[1] *= newspeed;
    s.velocity[2] *= newspeed;
}

fn svu_accelerate(s: &mut SvUserState, w: &mut Work) {
    let currentspeed = dot3(&s.velocity, &w.wishdir);
    let addspeed = w.wishspeed - currentspeed;
    if addspeed <= 0.0 {
        return;
    }
    let mut accelspeed = (s.accelerate as f64 * s.frametime * w.wishspeed as f64) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        s.velocity[i] += accelspeed * w.wishdir[i];
    }
}

fn svu_air_accelerate(s: &mut SvUserState, w: &mut Work, wishveloc: &mut [f32; 3]) {
    let mut wishspd = VectorNormalize(wishveloc);
    if wishspd > 30.0 {
        wishspd = 30.0;
    }
    let currentspeed = dot3(&s.velocity, wishveloc);
    let addspeed = wishspd - currentspeed;
    if addspeed <= 0.0 {
        return;
    }
    // vanilla: the float*float product rounds to f32 BEFORE the double widen
    let mut accelspeed = ((s.accelerate * w.wishspeed) as f64 * s.frametime) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        s.velocity[i] += accelspeed * wishveloc[i];
    }
}

fn svu_drop_punch_angle(s: &mut SvUserState, _w: &mut Work) {
    let mut len = VectorNormalize(&mut s.punchangle);
    // vanilla: len -= 10*host_frametime  (double subtract, then f32 store)
    len = (len as f64 - 10.0 * s.frametime) as f32;
    if len < 0.0 {
        len = 0.0;
    }
    for i in 0..3 {
        s.punchangle[i] *= len;
    }
}

fn svu_water_move(s: &mut SvUserState, w: &mut Work) {
    AngleVectors(&s.v_angle, &mut w.forward, &mut w.right, &mut w.up);

    let mut wishvel = [0f32; 3];
    for i in 0..3 {
        wishvel[i] = w.forward[i] * s.cmd.forwardmove + w.right[i] * s.cmd.sidemove;
    }

    if s.cmd.forwardmove == 0.0 && s.cmd.sidemove == 0.0 && s.cmd.upmove == 0.0 {
        wishvel[2] -= 60.0; // drift towards bottom
    } else {
        wishvel[2] += s.cmd.upmove;
    }

    let mut wishspeed = Length(&wishvel);
    if wishspeed > s.maxspeed {
        let scale = s.maxspeed / wishspeed;
        for i in 0..3 {
            wishvel[i] *= scale;
        }
        wishspeed = s.maxspeed;
    }
    wishspeed = (wishspeed as f64 * 0.7) as f32;

    // water friction
    let speed = Length(&s.velocity);
    let newspeed = if speed != 0.0 {
        let mut ns = (speed as f64 - s.frametime * speed as f64 * s.friction as f64) as f32;
        if ns < 0.0 {
            ns = 0.0;
        }
        let scale = ns / speed;
        for i in 0..3 {
            s.velocity[i] *= scale;
        }
        ns
    } else {
        0.0
    };

    // water acceleration
    if wishspeed == 0.0 {
        return;
    }
    let addspeed = wishspeed - newspeed;
    if addspeed <= 0.0 {
        return;
    }
    VectorNormalize(&mut wishvel);
    // vanilla: float*float product first, then double widen
    let mut accelspeed = ((s.accelerate * wishspeed) as f64 * s.frametime) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        s.velocity[i] += accelspeed * wishvel[i];
    }
}

fn svu_water_jump(s: &mut SvUserState, _w: &mut Work) {
    if s.sv_time > s.teleport_time as f64 || s.waterlevel == 0.0 {
        s.flags = (s.flags as i32 & !FL_WATERJUMP) as f32;
        s.teleport_time = 0.0;
    }
    s.velocity[0] = s.movedir[0];
    s.velocity[1] = s.movedir[1];
}

fn svu_air_move(s: &mut SvUserState, w: &mut Work) {
    AngleVectors(&s.angles, &mut w.forward, &mut w.right, &mut w.up);

    let mut fmove = s.cmd.forwardmove;
    let smove = s.cmd.sidemove;

    // hack to not let you back into teleporter
    if s.sv_time < s.teleport_time as f64 && fmove < 0.0 {
        fmove = 0.0;
    }

    let mut wishvel = [0f32; 3];
    for i in 0..3 {
        wishvel[i] = w.forward[i] * fmove + w.right[i] * smove;
    }

    if s.movetype as i32 != MOVETYPE_WALK {
        wishvel[2] = s.cmd.upmove;
    } else {
        wishvel[2] = 0.0;
    }

    w.wishdir = wishvel;
    w.wishspeed = VectorNormalize(&mut w.wishdir);
    if w.wishspeed > s.maxspeed {
        let scale = s.maxspeed / w.wishspeed;
        for i in 0..3 {
            wishvel[i] *= scale;
        }
        w.wishspeed = s.maxspeed;
    }

    if s.movetype == MOVETYPE_NOCLIP as f32 {
        s.velocity = wishvel;
    } else if w.onground != 0 {
        svu_user_friction(s, w);
        svu_accelerate(s, w);
    } else {
        svu_air_accelerate(s, w, &mut wishvel);
    }
}

/// The full SV_ClientThink path over an explicit state. Behavior-identical to
/// the engine's `SV_ClientThink` on the same field values (see module docs for
/// the promotion-point notes; D-SU-1 aligns the engine copy with these).
pub fn svu_client_think(s: &mut SvUserState) {
    if s.movetype as i32 == MOVETYPE_NONE {
        return;
    }

    let mut w = Work {
        forward: [0.0; 3],
        right: [0.0; 3],
        up: [0.0; 3],
        wishdir: [0.0; 3],
        wishspeed: 0.0,
        onground: s.flags as i32 & FL_ONGROUND,
    };

    svu_drop_punch_angle(s, &mut w);

    // if dead, behave differently
    if s.health <= 0.0 {
        return;
    }

    // angles: show 1/3 the pitch angle and all the roll angle
    let mut v_angle = [0f32; 3];
    for i in 0..3 {
        v_angle[i] = s.v_angle[i] + s.punchangle[i];
    }
    s.angles[2] = state_v_calc_roll(&s.angles, &s.velocity, s.rollangle, s.rollspeed) * 4.0;
    if s.fixangle == 0.0 {
        s.angles[0] = -v_angle[0] / 3.0;
        s.angles[1] = v_angle[1];
    }

    if s.flags as i32 & FL_WATERJUMP != 0 {
        svu_water_jump(s, &mut w);
        return;
    }
    // walk
    if s.waterlevel >= 2.0 && s.movetype as i32 != MOVETYPE_NOCLIP {
        svu_water_move(s, &mut w);
        return;
    }

    svu_air_move(s, &mut w);
}
