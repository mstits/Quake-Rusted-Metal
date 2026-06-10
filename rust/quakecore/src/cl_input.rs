//! Port of cl_input.c — builds the intended movement command (usercmd_t) from
//! LOCAL key/mouse state and sends it to the server. NOT an untrusted-input
//! surface (input is local); this is client-side game logic. Owns the in_*
//! key-button state, in_impulse, and the cl_*speed / look cvars; the +/-command
//! handlers register through the (Rust) command system.
//!
//! Engine-gated. The +map loopback exercises CL_SendCmd->CL_BaseMove->CL_SendMove
//! every frame (zero input -> zero-move cmds the server accepts), and timedemo is
//! unaffected (CL_SendMove early-returns under demoplayback). The movement MATH
//! with real input is faithful line-for-line but playtest-verified, not demo-
//! verified. QUAKE2 lightlevel paths are not compiled.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_state_t, client_static_t, kbutton_t, sizebuf_t, usercmd_t};
use core::ffi::{c_char, c_int, c_uint};
use core::ptr::addr_of_mut;

const SIGNONS: c_int = 4;
const PITCH: usize = 0;
const YAW: usize = 1;
const ROLL: usize = 2;
const CLC_MOVE: c_int = 3;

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

const ZK: kbutton_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };

#[no_mangle] pub static mut in_mlook: kbutton_t = ZK;
#[no_mangle] pub static mut in_klook: kbutton_t = ZK;
#[no_mangle] pub static mut in_left: kbutton_t = ZK;
#[no_mangle] pub static mut in_right: kbutton_t = ZK;
#[no_mangle] pub static mut in_forward: kbutton_t = ZK;
#[no_mangle] pub static mut in_back: kbutton_t = ZK;
#[no_mangle] pub static mut in_lookup: kbutton_t = ZK;
#[no_mangle] pub static mut in_lookdown: kbutton_t = ZK;
#[no_mangle] pub static mut in_moveleft: kbutton_t = ZK;
#[no_mangle] pub static mut in_moveright: kbutton_t = ZK;
#[no_mangle] pub static mut in_strafe: kbutton_t = ZK;
#[no_mangle] pub static mut in_speed: kbutton_t = ZK;
#[no_mangle] pub static mut in_use: kbutton_t = ZK;
#[no_mangle] pub static mut in_jump: kbutton_t = ZK;
#[no_mangle] pub static mut in_attack: kbutton_t = ZK;
#[no_mangle] pub static mut in_up: kbutton_t = ZK;
#[no_mangle] pub static mut in_down: kbutton_t = ZK;

#[no_mangle] pub static mut in_impulse: c_int = 0;

// movement cvars (registered by cl_main.c via Cvar_RegisterVariable). archive
// flags match the C originals (cl_forwardspeed / cl_backspeed persist).
#[no_mangle] static mut cl_upspeed: CvarT = cvar(c"cl_upspeed", c"200", 0);
#[no_mangle] static mut cl_forwardspeed: CvarT = cvar(c"cl_forwardspeed", c"200", 1);
#[no_mangle] static mut cl_backspeed: CvarT = cvar(c"cl_backspeed", c"200", 1);
#[no_mangle] static mut cl_sidespeed: CvarT = cvar(c"cl_sidespeed", c"350", 0);
#[no_mangle] static mut cl_movespeedkey: CvarT = cvar(c"cl_movespeedkey", c"2.0", 0);
#[no_mangle] static mut cl_yawspeed: CvarT = cvar(c"cl_yawspeed", c"140", 0);
#[no_mangle] static mut cl_pitchspeed: CvarT = cvar(c"cl_pitchspeed", c"150", 0);
#[no_mangle] static mut cl_anglespeedkey: CvarT = cvar(c"cl_anglespeedkey", c"1.5", 0);

const fn cvar(name: &core::ffi::CStr, val: &core::ffi::CStr, archive: c_uint) -> CvarT {
    CvarT {
        name: name.as_ptr(),
        string: val.as_ptr(),
        archive,
        server: 0,
        value: 0.0,
        next: core::ptr::null_mut(),
    }
}

extern "C" {
    static mut cl: client_state_t;
    static mut cls: client_static_t;
    static mut host_frametime: f64;
    static lookspring: CvarT;

    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
    fn Q_atoi(s: *const c_char) -> c_int;
    fn Q_memset(dest: *mut core::ffi::c_void, fill: c_int, count: c_int);
    fn anglemod(a: f32) -> f32;
    fn Con_Printf(fmt: *const c_char, ...);
    fn V_StartPitchDrift();
    fn V_StopPitchDrift();
    fn MSG_WriteByte(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteShort(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteFloat(b: *mut sizebuf_t, f: f32);
    fn MSG_WriteAngle(b: *mut sizebuf_t, f: f32);
    fn NET_SendUnreliableMessage(sock: *mut core::ffi::c_void, data: *mut sizebuf_t) -> c_int;
    fn CL_Disconnect();
    fn atoi(s: *const c_char) -> c_int;
}

unsafe fn KeyDown(b: *mut kbutton_t) {
    let c = Cmd_Argv(1);
    let k = if *c != 0 { atoi(c) } else { -1 }; // -1 = typed at console (continuous down)

    if k == (*b).down[0] || k == (*b).down[1] {
        return; // repeating key
    }

    if (*b).down[0] == 0 {
        (*b).down[0] = k;
    } else if (*b).down[1] == 0 {
        (*b).down[1] = k;
    } else {
        Con_Printf(c"Three keys down for a button!\n".as_ptr());
        return;
    }

    if (*b).state & 1 != 0 {
        return; // still down
    }
    (*b).state |= 1 + 2; // down + impulse down
}

unsafe fn KeyUp(b: *mut kbutton_t) {
    let c = Cmd_Argv(1);
    if *c == 0 {
        // typed manually at the console, assume for unsticking, so clear all
        (*b).down[0] = 0;
        (*b).down[1] = 0;
        (*b).state = 4; // impulse up
        return;
    }
    let k = atoi(c);

    if (*b).down[0] == k {
        (*b).down[0] = 0;
    } else if (*b).down[1] == k {
        (*b).down[1] = 0;
    } else {
        return; // key up without corresponding down (menu pass through)
    }
    if (*b).down[0] != 0 || (*b).down[1] != 0 {
        return; // some other key is still holding it down
    }

    if (*b).state & 1 == 0 {
        return; // still up (should not happen)
    }
    (*b).state &= !1; // now up
    (*b).state |= 4; // impulse up
}

#[no_mangle] pub unsafe extern "C" fn IN_KLookDown() { KeyDown(addr_of_mut!(in_klook)); }
#[no_mangle] pub unsafe extern "C" fn IN_KLookUp() { KeyUp(addr_of_mut!(in_klook)); }
#[no_mangle] pub unsafe extern "C" fn IN_MLookDown() { KeyDown(addr_of_mut!(in_mlook)); }
#[no_mangle] pub unsafe extern "C" fn IN_MLookUp() {
    KeyUp(addr_of_mut!(in_mlook));
    if in_mlook.state & 1 == 0 && lookspring.value != 0.0 {
        V_StartPitchDrift();
    }
}
#[no_mangle] pub unsafe extern "C" fn IN_UpDown() { KeyDown(addr_of_mut!(in_up)); }
#[no_mangle] pub unsafe extern "C" fn IN_UpUp() { KeyUp(addr_of_mut!(in_up)); }
#[no_mangle] pub unsafe extern "C" fn IN_DownDown() { KeyDown(addr_of_mut!(in_down)); }
#[no_mangle] pub unsafe extern "C" fn IN_DownUp() { KeyUp(addr_of_mut!(in_down)); }
#[no_mangle] pub unsafe extern "C" fn IN_LeftDown() { KeyDown(addr_of_mut!(in_left)); }
#[no_mangle] pub unsafe extern "C" fn IN_LeftUp() { KeyUp(addr_of_mut!(in_left)); }
#[no_mangle] pub unsafe extern "C" fn IN_RightDown() { KeyDown(addr_of_mut!(in_right)); }
#[no_mangle] pub unsafe extern "C" fn IN_RightUp() { KeyUp(addr_of_mut!(in_right)); }
#[no_mangle] pub unsafe extern "C" fn IN_ForwardDown() { KeyDown(addr_of_mut!(in_forward)); }
#[no_mangle] pub unsafe extern "C" fn IN_ForwardUp() { KeyUp(addr_of_mut!(in_forward)); }
#[no_mangle] pub unsafe extern "C" fn IN_BackDown() { KeyDown(addr_of_mut!(in_back)); }
#[no_mangle] pub unsafe extern "C" fn IN_BackUp() { KeyUp(addr_of_mut!(in_back)); }
#[no_mangle] pub unsafe extern "C" fn IN_LookupDown() { KeyDown(addr_of_mut!(in_lookup)); }
#[no_mangle] pub unsafe extern "C" fn IN_LookupUp() { KeyUp(addr_of_mut!(in_lookup)); }
#[no_mangle] pub unsafe extern "C" fn IN_LookdownDown() { KeyDown(addr_of_mut!(in_lookdown)); }
#[no_mangle] pub unsafe extern "C" fn IN_LookdownUp() { KeyUp(addr_of_mut!(in_lookdown)); }
#[no_mangle] pub unsafe extern "C" fn IN_MoveleftDown() { KeyDown(addr_of_mut!(in_moveleft)); }
#[no_mangle] pub unsafe extern "C" fn IN_MoveleftUp() { KeyUp(addr_of_mut!(in_moveleft)); }
#[no_mangle] pub unsafe extern "C" fn IN_MoverightDown() { KeyDown(addr_of_mut!(in_moveright)); }
#[no_mangle] pub unsafe extern "C" fn IN_MoverightUp() { KeyUp(addr_of_mut!(in_moveright)); }
#[no_mangle] pub unsafe extern "C" fn IN_SpeedDown() { KeyDown(addr_of_mut!(in_speed)); }
#[no_mangle] pub unsafe extern "C" fn IN_SpeedUp() { KeyUp(addr_of_mut!(in_speed)); }
#[no_mangle] pub unsafe extern "C" fn IN_StrafeDown() { KeyDown(addr_of_mut!(in_strafe)); }
#[no_mangle] pub unsafe extern "C" fn IN_StrafeUp() { KeyUp(addr_of_mut!(in_strafe)); }
#[no_mangle] pub unsafe extern "C" fn IN_AttackDown() { KeyDown(addr_of_mut!(in_attack)); }
#[no_mangle] pub unsafe extern "C" fn IN_AttackUp() { KeyUp(addr_of_mut!(in_attack)); }
#[no_mangle] pub unsafe extern "C" fn IN_UseDown() { KeyDown(addr_of_mut!(in_use)); }
#[no_mangle] pub unsafe extern "C" fn IN_UseUp() { KeyUp(addr_of_mut!(in_use)); }
#[no_mangle] pub unsafe extern "C" fn IN_JumpDown() { KeyDown(addr_of_mut!(in_jump)); }
#[no_mangle] pub unsafe extern "C" fn IN_JumpUp() { KeyUp(addr_of_mut!(in_jump)); }

#[no_mangle] pub unsafe extern "C" fn IN_Impulse() { in_impulse = Q_atoi(Cmd_Argv(1)); }

#[no_mangle]
pub unsafe extern "C" fn CL_KeyState(key: *mut kbutton_t) -> f32 {
    let impulsedown = (*key).state & 2;
    let impulseup = (*key).state & 4;
    let down = (*key).state & 1;
    let mut val = 0.0f32;

    if impulsedown != 0 && impulseup == 0 {
        val = if down != 0 { 0.5 } else { 0.0 }; // pressed and held this frame / err
    }
    if impulseup != 0 && impulsedown == 0 {
        val = 0.0; // released this frame (or err)
    }
    if impulsedown == 0 && impulseup == 0 {
        val = if down != 0 { 1.0 } else { 0.0 }; // held / up the entire frame
    }
    if impulsedown != 0 && impulseup != 0 {
        val = if down != 0 { 0.75 } else { 0.25 }; // re-pressed / pressed+released this frame
    }

    (*key).state &= 1; // clear impulses
    val
}

#[no_mangle]
pub unsafe extern "C" fn CL_AdjustAngles() {
    let speed = if in_speed.state & 1 != 0 {
        (host_frametime * cl_anglespeedkey.value as f64) as f32
    } else {
        host_frametime as f32
    };

    if in_strafe.state & 1 == 0 {
        cl.viewangles[YAW] -= speed * cl_yawspeed.value * CL_KeyState(addr_of_mut!(in_right));
        cl.viewangles[YAW] += speed * cl_yawspeed.value * CL_KeyState(addr_of_mut!(in_left));
        cl.viewangles[YAW] = anglemod(cl.viewangles[YAW]);
    }
    if in_klook.state & 1 != 0 {
        V_StopPitchDrift();
        cl.viewangles[PITCH] -= speed * cl_pitchspeed.value * CL_KeyState(addr_of_mut!(in_forward));
        cl.viewangles[PITCH] += speed * cl_pitchspeed.value * CL_KeyState(addr_of_mut!(in_back));
    }

    let up = CL_KeyState(addr_of_mut!(in_lookup));
    let down = CL_KeyState(addr_of_mut!(in_lookdown));

    cl.viewangles[PITCH] -= speed * cl_pitchspeed.value * up;
    cl.viewangles[PITCH] += speed * cl_pitchspeed.value * down;

    if up != 0.0 || down != 0.0 {
        V_StopPitchDrift();
    }

    if cl.viewangles[PITCH] > 80.0 {
        cl.viewangles[PITCH] = 80.0;
    }
    if cl.viewangles[PITCH] < -70.0 {
        cl.viewangles[PITCH] = -70.0;
    }
    if cl.viewangles[ROLL] > 50.0 {
        cl.viewangles[ROLL] = 50.0;
    }
    if cl.viewangles[ROLL] < -50.0 {
        cl.viewangles[ROLL] = -50.0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_BaseMove(cmd: *mut usercmd_t) {
    if cls.signon != SIGNONS {
        return;
    }

    CL_AdjustAngles();

    Q_memset(cmd as *mut core::ffi::c_void, 0, core::mem::size_of::<usercmd_t>() as c_int);

    if in_strafe.state & 1 != 0 {
        (*cmd).sidemove += cl_sidespeed.value * CL_KeyState(addr_of_mut!(in_right));
        (*cmd).sidemove -= cl_sidespeed.value * CL_KeyState(addr_of_mut!(in_left));
    }

    (*cmd).sidemove += cl_sidespeed.value * CL_KeyState(addr_of_mut!(in_moveright));
    (*cmd).sidemove -= cl_sidespeed.value * CL_KeyState(addr_of_mut!(in_moveleft));

    (*cmd).upmove += cl_upspeed.value * CL_KeyState(addr_of_mut!(in_up));
    (*cmd).upmove -= cl_upspeed.value * CL_KeyState(addr_of_mut!(in_down));

    if in_klook.state & 1 == 0 {
        (*cmd).forwardmove += cl_forwardspeed.value * CL_KeyState(addr_of_mut!(in_forward));
        (*cmd).forwardmove -= cl_backspeed.value * CL_KeyState(addr_of_mut!(in_back));
    }

    // adjust for speed key
    if in_speed.state & 1 != 0 {
        (*cmd).forwardmove *= cl_movespeedkey.value;
        (*cmd).sidemove *= cl_movespeedkey.value;
        (*cmd).upmove *= cl_movespeedkey.value;
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_SendMove(cmd: *mut usercmd_t) {
    let mut data = [0u8; 128];
    let mut buf: sizebuf_t = core::mem::zeroed();
    buf.maxsize = 128;
    buf.cursize = 0;
    buf.data = data.as_mut_ptr();

    cl.cmd = *cmd;

    // send the movement message
    MSG_WriteByte(addr_of_mut!(buf), CLC_MOVE);
    MSG_WriteFloat(addr_of_mut!(buf), cl.mtime[0] as f32); // so server can get ping times
    for i in 0..3 {
        MSG_WriteAngle(addr_of_mut!(buf), cl.viewangles[i]);
    }
    MSG_WriteShort(addr_of_mut!(buf), (*cmd).forwardmove as c_int);
    MSG_WriteShort(addr_of_mut!(buf), (*cmd).sidemove as c_int);
    MSG_WriteShort(addr_of_mut!(buf), (*cmd).upmove as c_int);

    // send button bits
    let mut bits = 0;
    if in_attack.state & 3 != 0 {
        bits |= 1;
    }
    in_attack.state &= !2;

    if in_jump.state & 3 != 0 {
        bits |= 2;
    }
    in_jump.state &= !2;

    MSG_WriteByte(addr_of_mut!(buf), bits);

    MSG_WriteByte(addr_of_mut!(buf), in_impulse);
    in_impulse = 0;

    // deliver the message
    if cls.demoplayback != 0 {
        return;
    }

    // always dump the first two messages, may contain leftover inputs from the
    // last level
    cl.movemessages += 1;
    if cl.movemessages <= 2 {
        return;
    }

    if NET_SendUnreliableMessage(cls.netcon as *mut core::ffi::c_void, addr_of_mut!(buf)) == -1 {
        Con_Printf(c"CL_SendMove: lost server connection\n".as_ptr());
        CL_Disconnect();
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_InitInput() {
    Cmd_AddCommand(c"+moveup".as_ptr(), Some(IN_UpDown));
    Cmd_AddCommand(c"-moveup".as_ptr(), Some(IN_UpUp));
    Cmd_AddCommand(c"+movedown".as_ptr(), Some(IN_DownDown));
    Cmd_AddCommand(c"-movedown".as_ptr(), Some(IN_DownUp));
    Cmd_AddCommand(c"+left".as_ptr(), Some(IN_LeftDown));
    Cmd_AddCommand(c"-left".as_ptr(), Some(IN_LeftUp));
    Cmd_AddCommand(c"+right".as_ptr(), Some(IN_RightDown));
    Cmd_AddCommand(c"-right".as_ptr(), Some(IN_RightUp));
    Cmd_AddCommand(c"+forward".as_ptr(), Some(IN_ForwardDown));
    Cmd_AddCommand(c"-forward".as_ptr(), Some(IN_ForwardUp));
    Cmd_AddCommand(c"+back".as_ptr(), Some(IN_BackDown));
    Cmd_AddCommand(c"-back".as_ptr(), Some(IN_BackUp));
    Cmd_AddCommand(c"+lookup".as_ptr(), Some(IN_LookupDown));
    Cmd_AddCommand(c"-lookup".as_ptr(), Some(IN_LookupUp));
    Cmd_AddCommand(c"+lookdown".as_ptr(), Some(IN_LookdownDown));
    Cmd_AddCommand(c"-lookdown".as_ptr(), Some(IN_LookdownUp));
    Cmd_AddCommand(c"+strafe".as_ptr(), Some(IN_StrafeDown));
    Cmd_AddCommand(c"-strafe".as_ptr(), Some(IN_StrafeUp));
    Cmd_AddCommand(c"+moveleft".as_ptr(), Some(IN_MoveleftDown));
    Cmd_AddCommand(c"-moveleft".as_ptr(), Some(IN_MoveleftUp));
    Cmd_AddCommand(c"+moveright".as_ptr(), Some(IN_MoverightDown));
    Cmd_AddCommand(c"-moveright".as_ptr(), Some(IN_MoverightUp));
    Cmd_AddCommand(c"+speed".as_ptr(), Some(IN_SpeedDown));
    Cmd_AddCommand(c"-speed".as_ptr(), Some(IN_SpeedUp));
    Cmd_AddCommand(c"+attack".as_ptr(), Some(IN_AttackDown));
    Cmd_AddCommand(c"-attack".as_ptr(), Some(IN_AttackUp));
    Cmd_AddCommand(c"+use".as_ptr(), Some(IN_UseDown));
    Cmd_AddCommand(c"-use".as_ptr(), Some(IN_UseUp));
    Cmd_AddCommand(c"+jump".as_ptr(), Some(IN_JumpDown));
    Cmd_AddCommand(c"-jump".as_ptr(), Some(IN_JumpUp));
    Cmd_AddCommand(c"impulse".as_ptr(), Some(IN_Impulse));
    Cmd_AddCommand(c"+klook".as_ptr(), Some(IN_KLookDown));
    Cmd_AddCommand(c"-klook".as_ptr(), Some(IN_KLookUp));
    Cmd_AddCommand(c"+mlook".as_ptr(), Some(IN_MLookDown));
    Cmd_AddCommand(c"-mlook".as_ptr(), Some(IN_MLookUp));
}
