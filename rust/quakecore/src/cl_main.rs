//! Port of cl_main.c — the client main loop and the OWNER of the central client
//! state: cl (client_state_t), cls (client_static_t), cl_entities/cl_dlights/
//! cl_lightstyle/cl_static_entities/cl_efrags/cl_visedicts, and the cl_*/m_*/look*
//! cvars. The whole client reads these (the Metal renderer, sbar, screen, view,
//! sound, host, and the other Rust client modules), so this is the highest-blast-
//! radius client file — it mirrors how sv_main.rs owns sv/svs.
//!
//! Not an untrusted-input surface (CL_ReadFromServer hands the bytes to the
//! already-Rust cl_parse via the bounds-checked MSG cursor). Engine-gated; the
//! demo path runs CL_ReadFromServer -> CL_ParseServerMessage -> CL_RelinkEntities,
//! so the timedemo gate (969/985/1090) validates the parse/relink loop. Entity
//! interpolation FEEL is faithful line-for-line but playtest-verified. QUAKE2
//! (EF_DARK*/EF_LIGHT/EF_NODRAW) paths are not compiled.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{
    client_state_t, client_static_t, dlight_t, efrag_s, entity_t, lightstyle_t, server_t,
};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::addr_of_mut;

const MAX_EFRAGS: usize = 4096;
const MAX_EDICTS: usize = 2048;
const MAX_STATIC_ENTITIES: usize = 1024;
const MAX_LIGHTSTYLES: usize = 64;
const MAX_DLIGHTS: usize = 64;
const MAX_VISEDICTS: c_int = 2048;
const MAX_DEMOS: c_int = 8;
const SIGNONS: c_int = 4;

const CLC_DISCONNECT: c_int = 2;
const CLC_STRINGCMD: c_int = 4;

const CA_DEDICATED: c_uint = 0;
const CA_DISCONNECTED: c_uint = 1;
const CA_CONNECTED: c_uint = 2;

// model->flags (trail/rotate behaviour)
const EFM_ROCKET: c_int = 1;
const EFM_GRENADE: c_int = 2;
const EFM_GIB: c_int = 4;
const EFM_ROTATE: c_int = 8;
const EFM_TRACER: c_int = 16;
const EFM_ZOMGIB: c_int = 32;
const EFM_TRACER2: c_int = 64;
const EFM_TRACER3: c_int = 128;
// ent->effects (dynamic-light / particle effects)
const EF_BRIGHTFIELD: c_int = 1;
const EF_MUZZLEFLASH: c_int = 2;
const EF_BRIGHTLIGHT: c_int = 4;
const EF_DIMLIGHT: c_int = 8;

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

const fn cvar(name: &core::ffi::CStr, val: &core::ffi::CStr, archive: c_uint) -> CvarT {
    CvarT { name: name.as_ptr(), string: val.as_ptr(), archive, server: 0, value: 0.0, next: core::ptr::null_mut() }
}

#[no_mangle] static mut cl_name: CvarT = cvar(c"_cl_name", c"player", 1);
#[no_mangle] static mut cl_color: CvarT = cvar(c"_cl_color", c"0", 1);
#[no_mangle] static mut cl_shownet: CvarT = cvar(c"cl_shownet", c"0", 0);
#[no_mangle] static mut cl_nolerp: CvarT = cvar(c"cl_nolerp", c"0", 0);
#[no_mangle] static mut lookspring: CvarT = cvar(c"lookspring", c"0", 1);
#[no_mangle] static mut lookstrafe: CvarT = cvar(c"lookstrafe", c"0", 1);
#[no_mangle] static mut sensitivity: CvarT = cvar(c"sensitivity", c"3", 1);
#[no_mangle] static mut m_pitch: CvarT = cvar(c"m_pitch", c"0.022", 1);
#[no_mangle] static mut m_yaw: CvarT = cvar(c"m_yaw", c"0.022", 1);
#[no_mangle] static mut m_forward: CvarT = cvar(c"m_forward", c"1", 1);
#[no_mangle] static mut m_side: CvarT = cvar(c"m_side", c"0.8", 1);

// central client state (the whole engine reaches these by extern)
#[no_mangle] pub static mut cls: client_static_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl: client_state_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_efrags: [efrag_s; MAX_EFRAGS] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_entities: [entity_t; MAX_EDICTS] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_static_entities: [entity_t; MAX_STATIC_ENTITIES] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_lightstyle: [lightstyle_t; MAX_LIGHTSTYLES] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_dlights: [dlight_t; MAX_DLIGHTS] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle] pub static mut cl_numvisedicts: c_int = 0;
#[no_mangle] pub static mut cl_visedicts: [*mut entity_t; MAX_VISEDICTS as usize] = [core::ptr::null_mut(); MAX_VISEDICTS as usize];

type Xcommand = Option<unsafe extern "C" fn()>;

extern "C" {
    static mut sv: server_t;
    static mut host_frametime: f64;
    static realtime: f64;
    static chase_active: CvarT;

    // cl_input.rs cvars (registered here)
    static mut cl_upspeed: CvarT;
    static mut cl_forwardspeed: CvarT;
    static mut cl_backspeed: CvarT;
    static mut cl_sidespeed: CvarT;
    static mut cl_movespeedkey: CvarT;
    static mut cl_yawspeed: CvarT;
    static mut cl_pitchspeed: CvarT;
    static mut cl_anglespeedkey: CvarT;
    // cl_tent.rs arrays (cleared in CL_ClearState)
    static mut cl_temp_entities: [entity_t; 256];
    static mut cl_beams: [crate::ffi::beam_t; 64];

    fn Host_ClearMemory();
    fn Host_Error(error: *const c_char, ...);
    fn Host_ShutdownServer(crash: c_uint);
    fn S_StopAllSounds(clear: c_uint);
    fn SZ_Clear(b: *mut crate::ffi::sizebuf_t);
    fn SZ_Alloc(b: *mut crate::ffi::sizebuf_t, startsize: c_int);
    fn MSG_WriteByte(b: *mut crate::ffi::sizebuf_t, c: c_int);
    fn MSG_WriteString(b: *mut crate::ffi::sizebuf_t, s: *const c_char);
    fn NET_Connect(host: *const c_char) -> *mut c_void;
    fn NET_Close(sock: *mut c_void);
    fn NET_SendUnreliableMessage(sock: *mut c_void, data: *mut crate::ffi::sizebuf_t) -> c_int;
    fn NET_SendMessage(sock: *mut c_void, data: *mut crate::ffi::sizebuf_t) -> c_int;
    fn NET_CanSendMessage(sock: *mut c_void) -> c_uint;
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Cache_Report();
    fn SCR_BeginLoadingPlaque();
    fn SCR_EndLoadingPlaque();
    fn Cbuf_InsertText(text: *const c_char);
    fn Cmd_AddCommand(name: *const c_char, function: Xcommand);
    fn Cvar_RegisterVariable(v: *mut CvarT);
    fn anglemod(a: f32) -> f32;
    fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
    fn VectorMA(veca: *const f32, scale: f32, vecb: *const f32, vecc: *mut f32);
    fn R_RemoveEfrags(ent: *mut entity_t);
    fn R_EntityParticles(ent: *mut entity_t);
    fn R_RocketTrail(start: *mut f32, end: *mut f32, typ: c_int);
    fn CL_GetMessage() -> c_int;
    fn CL_ParseServerMessage();
    fn CL_UpdateTEnts();
    fn CL_BaseMove(cmd: *mut crate::ffi::usercmd_t);
    fn CL_SendMove(cmd: *mut crate::ffi::usercmd_t);
    fn IN_Move(cmd: *mut crate::ffi::usercmd_t);
    fn CL_InitInput();
    fn CL_InitTEnts();
    fn CL_Record_f();
    fn CL_Stop_f();
    fn CL_PlayDemo_f();
    fn CL_TimeDemo_f();
    fn CL_StopPlayback();
    fn va(fmt: *const c_char, ...) -> *mut c_char;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void;
    fn rand() -> c_int;
}

#[inline]
unsafe fn vcopy(src: *const f32, dst: *mut f32) {
    *dst = *src;
    *dst.add(1) = *src.add(1);
    *dst.add(2) = *src.add(2);
}

#[inline]
fn SetPal(_i: c_int) {} // debug flash, #if 0 in C

#[no_mangle]
pub unsafe extern "C" fn CL_ClearState() {
    if sv.active == 0 {
        Host_ClearMemory();
    }

    // wipe the entire cl structure
    memset(addr_of_mut!(cl) as *mut c_void, 0, core::mem::size_of::<client_state_t>());
    SZ_Clear(addr_of_mut!(cls.message));

    // clear other arrays
    memset(addr_of_mut!(cl_efrags) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_efrags)));
    memset(addr_of_mut!(cl_entities) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_entities)));
    memset(addr_of_mut!(cl_dlights) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_dlights)));
    memset(addr_of_mut!(cl_lightstyle) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_lightstyle)));
    memset(addr_of_mut!(cl_temp_entities) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_temp_entities)));
    memset(addr_of_mut!(cl_beams) as *mut c_void, 0, core::mem::size_of_val(&*addr_of_mut!(cl_beams)));

    // allocate the efrags and chain together into a free list
    cl.free_efrags = addr_of_mut!(cl_efrags) as *mut efrag_s;
    for i in 0..MAX_EFRAGS - 1 {
        (*cl.free_efrags.add(i)).entnext = cl.free_efrags.add(i + 1);
    }
    (*cl.free_efrags.add(MAX_EFRAGS - 1)).entnext = core::ptr::null_mut();
}

#[no_mangle]
pub unsafe extern "C" fn CL_Disconnect() {
    // stop sounds (especially looping!)
    S_StopAllSounds(1);

    // if running a local server, shut it down
    if cls.demoplayback != 0 {
        CL_StopPlayback();
    } else if cls.state == CA_CONNECTED {
        if cls.demorecording != 0 {
            CL_Stop_f();
        }

        Con_DPrintf(c"Sending clc_disconnect\n".as_ptr());
        SZ_Clear(addr_of_mut!(cls.message));
        MSG_WriteByte(addr_of_mut!(cls.message), CLC_DISCONNECT);
        NET_SendUnreliableMessage(cls.netcon as *mut c_void, addr_of_mut!(cls.message));
        SZ_Clear(addr_of_mut!(cls.message));
        NET_Close(cls.netcon as *mut c_void);

        cls.state = CA_DISCONNECTED;
        if sv.active != 0 {
            Host_ShutdownServer(0);
        }
    }

    cls.demoplayback = 0;
    cls.timedemo = 0;
    cls.signon = 0;
}

#[no_mangle]
pub unsafe extern "C" fn CL_Disconnect_f() {
    CL_Disconnect();
    if sv.active != 0 {
        Host_ShutdownServer(0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_EstablishConnection(host: *const c_char) {
    if cls.state == CA_DEDICATED {
        return;
    }
    if cls.demoplayback != 0 {
        return;
    }

    CL_Disconnect();

    cls.netcon = NET_Connect(host) as *mut crate::ffi::qsocket_s;
    if cls.netcon.is_null() {
        Host_Error(c"CL_Connect: connect failed\n".as_ptr());
    }
    Con_DPrintf(c"CL_EstablishConnection: connected to %s\n".as_ptr(), host);

    cls.demonum = -1; // not in the demo loop now
    cls.state = CA_CONNECTED;
    cls.signon = 0; // need all the signon messages before playing
}

#[no_mangle]
pub unsafe extern "C" fn CL_SignonReply() {
    let mut str_buf: [c_char; 8192] = [0; 8192];

    Con_DPrintf(c"CL_SignonReply: %i\n".as_ptr(), cls.signon);

    match cls.signon {
        1 => {
            MSG_WriteByte(addr_of_mut!(cls.message), CLC_STRINGCMD);
            MSG_WriteString(addr_of_mut!(cls.message), c"prespawn".as_ptr());
        }
        2 => {
            MSG_WriteByte(addr_of_mut!(cls.message), CLC_STRINGCMD);
            MSG_WriteString(addr_of_mut!(cls.message), va(c"name \"%s\"\n".as_ptr(), cl_name.string));

            MSG_WriteByte(addr_of_mut!(cls.message), CLC_STRINGCMD);
            MSG_WriteString(
                addr_of_mut!(cls.message),
                va(c"color %i %i\n".as_ptr(), (cl_color.value as c_int) >> 4, (cl_color.value as c_int) & 15),
            );

            MSG_WriteByte(addr_of_mut!(cls.message), CLC_STRINGCMD);
            sprintf(str_buf.as_mut_ptr(), c"spawn %s".as_ptr(), addr_of_mut!(cls.spawnparms) as *const c_char);
            MSG_WriteString(addr_of_mut!(cls.message), str_buf.as_ptr());
        }
        3 => {
            MSG_WriteByte(addr_of_mut!(cls.message), CLC_STRINGCMD);
            MSG_WriteString(addr_of_mut!(cls.message), c"begin".as_ptr());
            Cache_Report(); // print remaining memory
        }
        4 => {
            SCR_EndLoadingPlaque(); // allow normal screen updates
        }
        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_NextDemo() {
    let mut str_buf: [c_char; 1024] = [0; 1024];

    if cls.demonum == -1 {
        return; // don't play demos
    }

    SCR_BeginLoadingPlaque();

    // C: `if (!demos[demonum][0] || demonum == MAX_DEMOS)` reads demos[demonum]
    // before the bound check; with a full startdemos list demonum reaches
    // MAX_DEMOS (8) and demos[8] is a benign over-read in C but a hard panic in
    // Rust. Test the bound first — same boolean result, no out-of-bounds index.
    if cls.demonum == MAX_DEMOS || cls.demos[cls.demonum as usize][0] == 0 {
        cls.demonum = 0;
        if cls.demos[cls.demonum as usize][0] == 0 {
            Con_Printf(c"No demos listed with startdemos\n".as_ptr());
            cls.demonum = -1;
            return;
        }
    }

    sprintf(
        str_buf.as_mut_ptr(),
        c"playdemo %s\n".as_ptr(),
        addr_of_mut!(cls.demos[cls.demonum as usize]) as *const c_char,
    );
    Cbuf_InsertText(str_buf.as_ptr());
    cls.demonum += 1;
}

#[no_mangle]
pub unsafe extern "C" fn CL_PrintEntities_f() {
    for i in 0..cl.num_entities {
        let ent = addr_of_mut!(cl_entities[i as usize]);
        Con_Printf(c"%3i:".as_ptr(), i);
        if (*ent).model.is_null() {
            Con_Printf(c"EMPTY\n".as_ptr());
            continue;
        }
        Con_Printf(
            c"%s:%2i  (%5.1f,%5.1f,%5.1f) [%5.1f %5.1f %5.1f]\n".as_ptr(),
            (*(*ent).model).name.as_ptr(),
            (*ent).frame,
            (*ent).origin[0] as f64,
            (*ent).origin[1] as f64,
            (*ent).origin[2] as f64,
            (*ent).angles[0] as f64,
            (*ent).angles[1] as f64,
            (*ent).angles[2] as f64,
        );
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_AllocDlight(key: c_int) -> *mut dlight_t {
    // first look for an exact key match
    if key != 0 {
        for i in 0..MAX_DLIGHTS {
            let dl = addr_of_mut!(cl_dlights[i]);
            if (*dl).key == key {
                memset(dl as *mut c_void, 0, core::mem::size_of::<dlight_t>());
                (*dl).key = key;
                return dl;
            }
        }
    }

    // then look for anything else
    for i in 0..MAX_DLIGHTS {
        let dl = addr_of_mut!(cl_dlights[i]);
        if ((*dl).die as f64) < cl.time {
            memset(dl as *mut c_void, 0, core::mem::size_of::<dlight_t>());
            (*dl).key = key;
            return dl;
        }
    }

    let dl = addr_of_mut!(cl_dlights[0]);
    memset(dl as *mut c_void, 0, core::mem::size_of::<dlight_t>());
    (*dl).key = key;
    dl
}

#[no_mangle]
pub unsafe extern "C" fn CL_DecayLights() {
    let time = (cl.time - cl.oldtime) as f32;

    for i in 0..MAX_DLIGHTS {
        let dl = addr_of_mut!(cl_dlights[i]);
        if ((*dl).die as f64) < cl.time || (*dl).radius == 0.0 {
            continue;
        }
        (*dl).radius -= time * (*dl).decay;
        if (*dl).radius < 0.0 {
            (*dl).radius = 0.0;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_LerpPoint() -> f32 {
    let f: f32 = (cl.mtime[0] - cl.mtime[1]) as f32;

    if f == 0.0 || cl_nolerp.value != 0.0 || cls.timedemo != 0 || sv.active != 0 {
        cl.time = cl.mtime[0];
        return 1.0;
    }

    let mut f = f;
    if f as f64 > 0.1 {
        // dropped packet, or start of demo
        cl.mtime[1] = cl.mtime[0] - 0.1;
        f = 0.1;
    }
    let mut frac = ((cl.time - cl.mtime[1]) / f as f64) as f32;
    if frac < 0.0 {
        if frac < -0.01 {
            SetPal(1);
            cl.time = cl.mtime[1];
        }
        frac = 0.0;
    } else if frac > 1.0 {
        if frac > 1.01 {
            SetPal(2);
            cl.time = cl.mtime[0];
        }
        frac = 1.0;
    } else {
        SetPal(0);
    }

    frac
}

#[no_mangle]
pub unsafe extern "C" fn CL_RelinkEntities() {
    // determine partial update time
    let frac = CL_LerpPoint();

    cl_numvisedicts = 0;

    // interpolate player info
    for i in 0..3 {
        cl.velocity[i] = cl.mvelocity[1][i] + frac * (cl.mvelocity[0][i] - cl.mvelocity[1][i]);
    }

    if cls.demoplayback != 0 {
        // interpolate the angles
        for j in 0..3 {
            let mut d = cl.mviewangles[0][j] - cl.mviewangles[1][j];
            if d > 180.0 {
                d -= 360.0;
            } else if d < -180.0 {
                d += 360.0;
            }
            cl.viewangles[j] = cl.mviewangles[1][j] + frac * d;
        }
    }

    let bobjrotate = anglemod((100.0 * cl.time) as f32);

    // start on the entity after the world
    let mut i = 1;
    while i < cl.num_entities {
        let ent = addr_of_mut!(cl_entities[i as usize]);

        if (*ent).model.is_null() {
            // empty slot
            if (*ent).forcelink != 0 {
                R_RemoveEfrags(ent); // just became empty
            }
            i += 1;
            continue;
        }

        // if the object wasn't included in the last packet, remove it
        if (*ent).msgtime != cl.mtime[0] {
            (*ent).model = core::ptr::null_mut();
            i += 1;
            continue;
        }

        let mut oldorg = [0f32; 3];
        vcopy((*ent).origin.as_ptr(), oldorg.as_mut_ptr());

        if (*ent).forcelink != 0 {
            // the entity was not updated in the last message, so move to the final spot
            (*ent).origin = (*ent).msg_origins[0];
            (*ent).angles = (*ent).msg_angles[0];
        } else {
            // if the delta is large, assume a teleport and don't lerp
            let mut f = frac;
            let mut delta = [0f32; 3];
            for j in 0..3 {
                delta[j] = (*ent).msg_origins[0][j] - (*ent).msg_origins[1][j];
                if delta[j] > 100.0 || delta[j] < -100.0 {
                    f = 1.0; // assume a teleportation, not a motion
                }
            }

            // interpolate the origin and angles
            for j in 0..3 {
                (*ent).origin[j] = (*ent).msg_origins[1][j] + f * delta[j];

                let mut d = (*ent).msg_angles[0][j] - (*ent).msg_angles[1][j];
                if d > 180.0 {
                    d -= 360.0;
                } else if d < -180.0 {
                    d += 360.0;
                }
                (*ent).angles[j] = (*ent).msg_angles[1][j] + f * d;
            }
        }

        let mflags = (*(*ent).model).flags;

        // rotate binary objects locally
        if mflags & EFM_ROTATE != 0 {
            (*ent).angles[1] = bobjrotate;
        }

        if (*ent).effects & EF_BRIGHTFIELD != 0 {
            R_EntityParticles(ent);
        }
        if (*ent).effects & EF_MUZZLEFLASH != 0 {
            let mut fv = [0f32; 3];
            let mut rv = [0f32; 3];
            let mut uv = [0f32; 3];
            let dl = CL_AllocDlight(i);
            vcopy((*ent).origin.as_ptr(), (*dl).origin.as_mut_ptr());
            (*dl).origin[2] += 16.0;
            AngleVectors((*ent).angles.as_ptr(), fv.as_mut_ptr(), rv.as_mut_ptr(), uv.as_mut_ptr());
            VectorMA((*dl).origin.as_ptr(), 18.0, fv.as_ptr(), (*dl).origin.as_mut_ptr());
            (*dl).radius = 200.0 + (rand() & 31) as f32;
            (*dl).minlight = 32.0;
            (*dl).die = (cl.time + 0.1) as f32;
        }
        if (*ent).effects & EF_BRIGHTLIGHT != 0 {
            let dl = CL_AllocDlight(i);
            vcopy((*ent).origin.as_ptr(), (*dl).origin.as_mut_ptr());
            (*dl).origin[2] += 16.0;
            (*dl).radius = 400.0 + (rand() & 31) as f32;
            (*dl).die = (cl.time + 0.001) as f32;
        }
        if (*ent).effects & EF_DIMLIGHT != 0 {
            let dl = CL_AllocDlight(i);
            vcopy((*ent).origin.as_ptr(), (*dl).origin.as_mut_ptr());
            (*dl).radius = 200.0 + (rand() & 31) as f32;
            (*dl).die = (cl.time + 0.001) as f32;
        }

        if mflags & EFM_GIB != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 2);
        } else if mflags & EFM_ZOMGIB != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 4);
        } else if mflags & EFM_TRACER != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 3);
        } else if mflags & EFM_TRACER2 != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 5);
        } else if mflags & EFM_ROCKET != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 0);
            let dl = CL_AllocDlight(i);
            vcopy((*ent).origin.as_ptr(), (*dl).origin.as_mut_ptr());
            (*dl).radius = 200.0;
            (*dl).die = (cl.time + 0.01) as f32;
        } else if mflags & EFM_GRENADE != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 1);
        } else if mflags & EFM_TRACER3 != 0 {
            R_RocketTrail(oldorg.as_mut_ptr(), (*ent).origin.as_mut_ptr(), 6);
        }

        (*ent).forcelink = 0;

        if i == cl.viewentity && chase_active.value == 0.0 {
            i += 1;
            continue;
        }

        if cl_numvisedicts < MAX_VISEDICTS {
            cl_visedicts[cl_numvisedicts as usize] = ent;
            cl_numvisedicts += 1;
        }
        i += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_ReadFromServer() -> c_int {
    cl.oldtime = cl.time;
    cl.time += host_frametime;

    let mut ret;
    loop {
        ret = CL_GetMessage();
        if ret == -1 {
            Host_Error(c"CL_ReadFromServer: lost server connection".as_ptr());
        }
        if ret == 0 {
            break;
        }
        cl.last_received_message = realtime as f32;
        CL_ParseServerMessage();
        if ret == 0 || cls.state != CA_CONNECTED {
            break;
        }
    }

    if cl_shownet.value != 0.0 {
        Con_Printf(c"\n".as_ptr());
    }

    CL_RelinkEntities();
    CL_UpdateTEnts();

    0
}

#[no_mangle]
pub unsafe extern "C" fn CL_SendCmd() {
    let mut cmd: crate::ffi::usercmd_t = core::mem::zeroed();

    if cls.state != CA_CONNECTED {
        return;
    }

    if cls.signon == SIGNONS {
        // get basic movement from keyboard
        CL_BaseMove(addr_of_mut!(cmd));
        // allow mice or other external controllers to add to the move
        IN_Move(addr_of_mut!(cmd));
        // send the unreliable message
        CL_SendMove(addr_of_mut!(cmd));
    }

    if cls.demoplayback != 0 {
        SZ_Clear(addr_of_mut!(cls.message));
        return;
    }

    // send the reliable message
    if cls.message.cursize == 0 {
        return; // no message at all
    }

    if NET_CanSendMessage(cls.netcon as *mut c_void) == 0 {
        Con_DPrintf(c"CL_WriteToServer: can't send\n".as_ptr());
        return;
    }

    if NET_SendMessage(cls.netcon as *mut c_void, addr_of_mut!(cls.message)) == -1 {
        Host_Error(c"CL_WriteToServer: lost server connection".as_ptr());
    }

    SZ_Clear(addr_of_mut!(cls.message));
}

#[no_mangle]
pub unsafe extern "C" fn CL_Init() {
    SZ_Alloc(addr_of_mut!(cls.message), 1024);

    CL_InitInput();
    CL_InitTEnts();

    // register our commands
    Cvar_RegisterVariable(addr_of_mut!(cl_name));
    Cvar_RegisterVariable(addr_of_mut!(cl_color));
    Cvar_RegisterVariable(addr_of_mut!(cl_upspeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_forwardspeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_backspeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_sidespeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_movespeedkey));
    Cvar_RegisterVariable(addr_of_mut!(cl_yawspeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_pitchspeed));
    Cvar_RegisterVariable(addr_of_mut!(cl_anglespeedkey));
    Cvar_RegisterVariable(addr_of_mut!(cl_shownet));
    Cvar_RegisterVariable(addr_of_mut!(cl_nolerp));
    Cvar_RegisterVariable(addr_of_mut!(lookspring));
    Cvar_RegisterVariable(addr_of_mut!(lookstrafe));
    Cvar_RegisterVariable(addr_of_mut!(sensitivity));
    Cvar_RegisterVariable(addr_of_mut!(m_pitch));
    Cvar_RegisterVariable(addr_of_mut!(m_yaw));
    Cvar_RegisterVariable(addr_of_mut!(m_forward));
    Cvar_RegisterVariable(addr_of_mut!(m_side));

    Cmd_AddCommand(c"entities".as_ptr(), Some(CL_PrintEntities_f));
    Cmd_AddCommand(c"disconnect".as_ptr(), Some(CL_Disconnect_f));
    Cmd_AddCommand(c"record".as_ptr(), Some(CL_Record_f));
    Cmd_AddCommand(c"stop".as_ptr(), Some(CL_Stop_f));
    Cmd_AddCommand(c"playdemo".as_ptr(), Some(CL_PlayDemo_f));
    Cmd_AddCommand(c"timedemo".as_ptr(), Some(CL_TimeDemo_f));
}
