//! Port of sv_user.c (Phase 4) — server-side player handling: client move/cmd
//! reading (SV_ReadClientMessage/Move — untrusted client input), player movement
//! (SV_ClientThink → air/water move, friction, acceleration), and SV_SetIdealPitch.
//!
//! Built on the now-Rust collision/MSG/math. Entangled with host_client / sv /
//! the net+cmd layer (FFI), no isolatable pure core, so engine-gated and
//! validated at runtime: the single-player loopback client runs through
//! SV_RunClients → SV_ReadClientMessage → SV_ClientThink every frame of +map.
//! host_frametime is double; movement arithmetic mirrors C's promotions. (QUAKE2
//! light-level read omitted.)
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_t, edict_t, server_static_t, server_t, trace_t, usercmd_t};
use core::ffi::{c_char, c_int, c_uint, c_void};

const FL_ONGROUND: c_int = 512;
const FL_WATERJUMP: c_int = 2048;
const MOVETYPE_WALK: c_int = 3;
const MOVETYPE_NOCLIP: c_int = 8;
const MOVETYPE_NONE: c_int = 0;
const PITCH: usize = 0;
const YAW: usize = 1;
const ROLL: usize = 2;
const ON_EPSILON: f32 = 0.1;
const MAX_FORWARD: usize = 6;
const NUM_PING_TIMES: c_int = 16;
const M_PI: f64 = 3.14159265358979323846;
const SRC_CLIENT: c_int = 0;
const KEY_GAME: c_uint = 0;
const CLC_NOP: c_int = 1;
const CLC_DISCONNECT: c_int = 2;
const CLC_MOVE: c_int = 3;
const CLC_STRINGCMD: c_int = 4;

#[no_mangle]
pub static mut sv_player: *mut edict_t = core::ptr::null_mut();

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
cvar!(sv_edgefriction, c"edgefriction", c"2", 0);
cvar!(sv_idealpitchscale, c"sv_idealpitchscale", c"0.8", 0);
cvar!(sv_maxspeed, c"sv_maxspeed", c"320", 1);
cvar!(sv_accelerate, c"sv_accelerate", c"10", 0);

extern "C" {
    static sv_friction: CvarT;
    static sv_stopspeed: CvarT;
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut host_client: *mut client_t;
    static key_dest: c_uint;
    static mut host_frametime: f64;
    fn SV_Move(
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
        type_: c_int,
        passedict: *mut edict_t,
    ) -> trace_t;
    fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
    fn V_CalcRoll(angles: *const f32, velocity: *const f32) -> f32;
    fn SV_DropClient(crash: c_uint);
    fn NET_GetMessage(sock: *mut c_void) -> c_int;
    fn Cmd_ExecuteString(text: *const c_char, src: c_int);
    fn Cbuf_InsertText(text: *const c_char);
    fn Q_strncasecmp(a: *const c_char, b: *const c_char, n: c_int) -> c_int;
    fn MSG_BeginReading();
    fn MSG_ReadChar() -> c_int;
    fn MSG_ReadByte() -> c_int;
    fn MSG_ReadShort() -> c_int;
    fn MSG_ReadFloat() -> f32;
    fn MSG_ReadAngle() -> f32;
    fn MSG_ReadString() -> *mut c_char;
    static mut msg_badread: c_uint;
    fn Sys_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn sin(x: f64) -> f64;
    fn cos(x: f64) -> f64;
    fn sqrt(x: f64) -> f64;
}

// file-local working globals (aliases into sv_player->v)
static mut WISHDIR: [f32; 3] = [0.0; 3];
static mut WISHSPEED: f32 = 0.0;
static mut ANGLES: *mut f32 = core::ptr::null_mut();
static mut ORIGIN: *mut f32 = core::ptr::null_mut();
static mut VELOCITY: *mut f32 = core::ptr::null_mut();
static mut ONGROUND: c_int = 0;
static mut CMD: usercmd_t = usercmd_t {
    viewangles: [0.0; 3],
    forwardmove: 0.0,
    sidemove: 0.0,
    upmove: 0.0,
};

#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
const ZERO: [f32; 3] = [0.0; 3];

#[no_mangle]
pub unsafe extern "C" fn SV_SetIdealPitch() {
    if (*sv_player).v.flags as c_int & FL_ONGROUND == 0 {
        return;
    }

    // C: `float angleval = ...` rounds the double expression to f32 before sin/cos
    // (which then promote it back to double). Round here too, or the low bits of
    // sinval/cosval — and thus the trace start and idealpitch — can diverge.
    let angleval = ((*sv_player).v.angles[YAW] as f64 * M_PI * 2.0 / 360.0) as f32;
    let sinval = sin(angleval as f64) as f32;
    let cosval = cos(angleval as f64) as f32;

    let mut z = [0f32; MAX_FORWARD];
    let mut i = 0usize;
    while i < MAX_FORWARD {
        let mut top = [0f32; 3];
        let mut bottom = [0f32; 3];
        top[0] = (*sv_player).v.origin[0] + cosval * (i as f32 + 3.0) * 12.0;
        top[1] = (*sv_player).v.origin[1] + sinval * (i as f32 + 3.0) * 12.0;
        top[2] = (*sv_player).v.origin[2] + (*sv_player).v.view_ofs[2];
        bottom[0] = top[0];
        bottom[1] = top[1];
        bottom[2] = top[2] - 160.0;

        let tr = SV_Move(top.as_ptr(), ZERO.as_ptr(), ZERO.as_ptr(), bottom.as_ptr(), 1, sv_player);
        if tr.allsolid != 0 {
            return; // looking at a wall
        }
        if tr.fraction == 1.0 {
            return; // near a dropoff
        }
        z[i] = top[2] + tr.fraction * (bottom[2] - top[2]);
        i += 1;
    }

    // C declares step/dir/steps as int: the float z-deltas truncate toward zero,
    // so the "flat" test only skips integer-zero steps and idealpitch is built
    // from an integer dir. Keep these as c_int to match byte-for-byte.
    let mut dir: c_int = 0;
    let mut steps: c_int = 0;
    for j in 1..i {
        let step = (z[j] - z[j - 1]) as c_int;
        if (step as f32) > -ON_EPSILON && (step as f32) < ON_EPSILON {
            continue;
        }
        if dir != 0 && (((step - dir) as f32) > ON_EPSILON || ((step - dir) as f32) < -ON_EPSILON) {
            return; // mixed changes
        }
        steps += 1;
        dir = step;
    }

    if dir == 0 {
        (*sv_player).v.idealpitch = 0.0;
        return;
    }
    if steps < 2 {
        return;
    }
    (*sv_player).v.idealpitch = -(dir as f32) * sv_idealpitchscale.value;
}

unsafe fn sv_user_friction() {
    let vel = VELOCITY;
    let speed = sqrt((*vel * *vel + *vel.add(1) * *vel.add(1)) as f64) as f32;
    if speed == 0.0 {
        return;
    }

    // if the leading edge is over a dropoff, increase friction
    let mut start = [0f32; 3];
    let mut stop = [0f32; 3];
    start[0] = *ORIGIN + *vel / speed * 16.0;
    stop[0] = start[0];
    start[1] = *ORIGIN.add(1) + *vel.add(1) / speed * 16.0;
    stop[1] = start[1];
    start[2] = *ORIGIN.add(2) + (*sv_player).v.mins[2];
    stop[2] = start[2] - 34.0;

    let trace = SV_Move(start.as_ptr(), ZERO.as_ptr(), ZERO.as_ptr(), stop.as_ptr(), 1, sv_player);

    let friction = if trace.fraction == 1.0 {
        sv_friction.value * sv_edgefriction.value
    } else {
        sv_friction.value
    };

    // apply friction
    let control = if speed < sv_stopspeed.value {
        sv_stopspeed.value
    } else {
        speed
    };
    let mut newspeed = (speed as f64 - host_frametime * control as f64 * friction as f64) as f32;
    if newspeed < 0.0 {
        newspeed = 0.0;
    }
    newspeed /= speed;

    *vel *= newspeed;
    *vel.add(1) *= newspeed;
    *vel.add(2) *= newspeed;
}

unsafe fn sv_do_accelerate() {
    let currentspeed = dot(&*(VELOCITY as *const [f32; 3]), &*core::ptr::addr_of!(WISHDIR));
    let addspeed = WISHSPEED - currentspeed;
    if addspeed <= 0.0 {
        return;
    }
    let mut accelspeed = (sv_accelerate.value as f64 * host_frametime * WISHSPEED as f64) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        *VELOCITY.add(i) += accelspeed * WISHDIR[i];
    }
}

unsafe fn sv_air_accelerate(wishveloc: &mut [f32; 3]) {
    let mut wishspd = crate::math::VectorNormalize(wishveloc);
    if wishspd > 30.0 {
        wishspd = 30.0;
    }
    let currentspeed = dot(&*(VELOCITY as *const [f32; 3]), wishveloc);
    let addspeed = wishspd - currentspeed;
    if addspeed <= 0.0 {
        return;
    }
    let mut accelspeed = ((sv_accelerate.value * WISHSPEED) as f64 * host_frametime) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        *VELOCITY.add(i) += accelspeed * wishveloc[i];
    }
}

unsafe fn drop_punch_angle() {
    let mut len = crate::math::VectorNormalize(&mut (*sv_player).v.punchangle);
    // vanilla: `len -= 10*host_frametime` — the subtract happens in double
    // (len promoted), then stores back to float. Doing the subtract in f32
    // double-rounds and can diverge by one ULP (D-SU-1).
    len = (len as f64 - 10.0 * host_frametime) as f32;
    if len < 0.0 {
        len = 0.0;
    }
    for i in 0..3 {
        (*sv_player).v.punchangle[i] *= len;
    }
}

unsafe fn sv_water_move() {
    let mut forward = [0f32; 3];
    let mut right = [0f32; 3];
    let mut up = [0f32; 3];
    AngleVectors(
        (*sv_player).v.v_angle.as_ptr(),
        forward.as_mut_ptr(),
        right.as_mut_ptr(),
        up.as_mut_ptr(),
    );

    let mut wishvel = [0f32; 3];
    for i in 0..3 {
        wishvel[i] = forward[i] * CMD.forwardmove + right[i] * CMD.sidemove;
    }

    if CMD.forwardmove == 0.0 && CMD.sidemove == 0.0 && CMD.upmove == 0.0 {
        wishvel[2] -= 60.0; // drift towards bottom
    } else {
        wishvel[2] += CMD.upmove;
    }

    let mut wishspeed = crate::math::Length(&wishvel);
    if wishspeed > sv_maxspeed.value {
        let s = sv_maxspeed.value / wishspeed;
        for i in 0..3 {
            wishvel[i] *= s;
        }
        wishspeed = sv_maxspeed.value;
    }
    wishspeed *= 0.7;

    // water friction
    let speed = crate::math::Length(&*(VELOCITY as *const [f32; 3]));
    let newspeed = if speed != 0.0 {
        let mut ns = (speed as f64 - host_frametime * speed as f64 * sv_friction.value as f64) as f32;
        if ns < 0.0 {
            ns = 0.0;
        }
        let scale = ns / speed;
        for i in 0..3 {
            *VELOCITY.add(i) *= scale;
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
    crate::math::VectorNormalize(&mut wishvel);
    // vanilla: the float*float product rounds to f32 BEFORE the double widen
    let mut accelspeed = ((sv_accelerate.value * wishspeed) as f64 * host_frametime) as f32;
    if accelspeed > addspeed {
        accelspeed = addspeed;
    }
    for i in 0..3 {
        *VELOCITY.add(i) += accelspeed * wishvel[i];
    }
}

unsafe fn sv_water_jump() {
    if sv.time > (*sv_player).v.teleport_time as f64 || (*sv_player).v.waterlevel == 0.0 {
        (*sv_player).v.flags = ((*sv_player).v.flags as c_int & !FL_WATERJUMP) as f32;
        (*sv_player).v.teleport_time = 0.0;
    }
    (*sv_player).v.velocity[0] = (*sv_player).v.movedir[0];
    (*sv_player).v.velocity[1] = (*sv_player).v.movedir[1];
}

unsafe fn sv_air_move() {
    let mut forward = [0f32; 3];
    let mut right = [0f32; 3];
    let mut up = [0f32; 3];
    AngleVectors(
        (*sv_player).v.angles.as_ptr(),
        forward.as_mut_ptr(),
        right.as_mut_ptr(),
        up.as_mut_ptr(),
    );

    let mut fmove = CMD.forwardmove;
    let smove = CMD.sidemove;

    // hack to not let you back into teleporter
    if sv.time < (*sv_player).v.teleport_time as f64 && fmove < 0.0 {
        fmove = 0.0;
    }

    let mut wishvel = [0f32; 3];
    for i in 0..3 {
        wishvel[i] = forward[i] * fmove + right[i] * smove;
    }

    if (*sv_player).v.movetype as c_int != MOVETYPE_WALK {
        wishvel[2] = CMD.upmove;
    } else {
        wishvel[2] = 0.0;
    }

    WISHDIR = wishvel;
    WISHSPEED = crate::math::VectorNormalize(&mut *core::ptr::addr_of_mut!(WISHDIR));
    if WISHSPEED > sv_maxspeed.value {
        let s = sv_maxspeed.value / WISHSPEED;
        for i in 0..3 {
            wishvel[i] *= s;
        }
        WISHSPEED = sv_maxspeed.value;
    }

    if (*sv_player).v.movetype == MOVETYPE_NOCLIP as f32 {
        for i in 0..3 {
            *VELOCITY.add(i) = wishvel[i];
        }
    } else if ONGROUND != 0 {
        sv_user_friction();
        sv_do_accelerate();
    } else {
        sv_air_accelerate(&mut wishvel);
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_ClientThink() {
    if (*sv_player).v.movetype == MOVETYPE_NONE as f32 {
        return;
    }

    ONGROUND = (*sv_player).v.flags as c_int & FL_ONGROUND;
    ORIGIN = (*sv_player).v.origin.as_mut_ptr();
    VELOCITY = (*sv_player).v.velocity.as_mut_ptr();

    drop_punch_angle();

    // if dead, behave differently
    if (*sv_player).v.health <= 0.0 {
        return;
    }

    // angles: 1/3 the pitch and all of the roll
    CMD = (*host_client).cmd;
    ANGLES = (*sv_player).v.angles.as_mut_ptr();

    let mut v_angle = [0f32; 3];
    for i in 0..3 {
        v_angle[i] = (*sv_player).v.v_angle[i] + (*sv_player).v.punchangle[i];
    }
    *ANGLES.add(ROLL) =
        V_CalcRoll((*sv_player).v.angles.as_ptr(), (*sv_player).v.velocity.as_ptr()) * 4.0;
    if (*sv_player).v.fixangle == 0.0 {
        *ANGLES.add(PITCH) = -v_angle[PITCH] / 3.0;
        *ANGLES.add(YAW) = v_angle[YAW];
    }

    if (*sv_player).v.flags as c_int & FL_WATERJUMP != 0 {
        sv_water_jump();
        return;
    }

    // walk
    if (*sv_player).v.waterlevel >= 2.0 && (*sv_player).v.movetype != MOVETYPE_NOCLIP as f32 {
        sv_water_move();
        return;
    }

    sv_air_move();
}

unsafe fn sv_read_client_move(move_: *mut usercmd_t) {
    // read ping time
    let hc = host_client;
    (*hc).ping_times[((*hc).num_pings % NUM_PING_TIMES) as usize] =
        (sv.time - MSG_ReadFloat() as f64) as f32;
    (*hc).num_pings += 1;

    // read current angles
    let mut angle = [0f32; 3];
    for i in 0..3 {
        angle[i] = MSG_ReadAngle();
    }
    (*(*hc).edict).v.v_angle = angle;

    // read movement
    (*move_).forwardmove = MSG_ReadShort() as f32;
    (*move_).sidemove = MSG_ReadShort() as f32;
    (*move_).upmove = MSG_ReadShort() as f32;

    // read buttons
    let bits = MSG_ReadByte();
    (*(*hc).edict).v.button0 = (bits & 1) as f32;
    (*(*hc).edict).v.button2 = ((bits & 2) >> 1) as f32;

    let imp = MSG_ReadByte();
    if imp != 0 {
        (*(*hc).edict).v.impulse = imp as f32;
    }
}

/// Returns false if the client should be killed. Parses untrusted client net
/// input (clc_* commands).
#[no_mangle]
pub unsafe extern "C" fn SV_ReadClientMessage() -> c_int {
    'nextmsg: loop {
        let ret = NET_GetMessage((*host_client).netconnection as *mut c_void);
        if ret == -1 {
            Sys_Printf(c"SV_ReadClientMessage: NET_GetMessage failed\n".as_ptr());
            return 0;
        }
        if ret == 0 {
            return 1;
        }

        MSG_BeginReading();

        loop {
                if (*host_client).active == 0 {
                    return 0; // a command caused an error
                }
                if msg_badread != 0 {
                    Sys_Printf(c"SV_ReadClientMessage: badread\n".as_ptr());
                    return 0;
                }

                let cmd = MSG_ReadChar();
                match cmd {
                    -1 => continue 'nextmsg, // end of message
                    CLC_NOP => {}
                    CLC_DISCONNECT => return 0,
                    CLC_MOVE => sv_read_client_move(core::ptr::addr_of_mut!((*host_client).cmd)),
                    CLC_STRINGCMD => {
                        let s = MSG_ReadString();
                        let mut r = if (*host_client).privileged != 0 { 2 } else { 0 };
                        const ALLOWED: &[(&[u8], c_int)] = &[
                            (b"status\0", 6),
                            (b"god\0", 3),
                            (b"notarget\0", 8),
                            (b"fly\0", 3),
                            (b"name\0", 4),
                            (b"noclip\0", 6),
                            (b"say\0", 3),
                            (b"say_team\0", 8),
                            (b"tell\0", 4),
                            (b"color\0", 5),
                            (b"kill\0", 4),
                            (b"pause\0", 5),
                            (b"spawn\0", 5),
                            (b"begin\0", 5),
                            (b"prespawn\0", 8),
                            (b"kick\0", 4),
                            (b"ping\0", 4),
                            (b"give\0", 4),
                            (b"ban\0", 3),
                        ];
                        for &(word, n) in ALLOWED {
                            if Q_strncasecmp(s, word.as_ptr() as *const c_char, n) == 0 {
                                r = 1;
                                break;
                            }
                        }
                        if r == 2 {
                            Cbuf_InsertText(s);
                        } else if r == 1 {
                            Cmd_ExecuteString(s, SRC_CLIENT);
                        } else {
                            Con_DPrintf(
                                c"%s tried to %s\n".as_ptr(),
                                (*host_client).name.as_ptr(),
                                s,
                            );
                        }
                    }
                    _ => {
                        Sys_Printf(c"SV_ReadClientMessage: unknown command char\n".as_ptr());
                        return 0;
                    }
                }
            }
        }
    }

#[no_mangle]
pub unsafe extern "C" fn SV_RunClients() {
    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        if (*host_client).active != 0 {
            sv_player = (*host_client).edict;

            if SV_ReadClientMessage() == 0 {
                SV_DropClient(0); // client misbehaved
            } else if (*host_client).spawned == 0 {
                // clear client movement until a new packet is received
                (*host_client).cmd = usercmd_t {
                    viewangles: [0.0; 3],
                    forwardmove: 0.0,
                    sidemove: 0.0,
                    upmove: 0.0,
                };
            } else if sv.paused == 0 && (svs.maxclients > 1 || key_dest == KEY_GAME) {
                // always pause in single player if in console or menus
                SV_ClientThink();
            }
        }
        i += 1;
        host_client = host_client.add(1);
    }
}
