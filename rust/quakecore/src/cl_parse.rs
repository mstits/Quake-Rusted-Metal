//! Port of cl_parse.c (Phase 2, deferred) — the client network message parser:
//! CL_ParseServerMessage and the svc_* dispatch, plus entity/baseline/clientdata
//! updates, serverinfo + precache, static entities, and sounds.
//!
//! This consumes attacker-controlled NETWORK data through the bounds-checked Rust
//! MSG cursor (msg.rs), so a malicious server can't walk off the buffer. It
//! mutates the C-owned client state (cl/cls/cl_entities/cl_lightstyle/vid) by
//! FFI and fires the ~40 subsystem side effects (S_/R_/V_/Sbar_/CDAudio_/CL_).
//! Engine-gated; validated by demo replay — timedemo desync is a precise failure
//! signal. (GLQUAKE skin paths are not compiled.)
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{
    client_state_t, client_static_t, entity_t, lightstyle_t, model_s, scoreboard_t, server_t,
    sfx_s, sizebuf_t, viddef_t,
};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::addr_of_mut;

const PROTOCOL_VERSION: c_int = 15;
const SIGNONS: c_int = 4;
const MAX_MODELS: usize = 256;
const MAX_SOUNDS: usize = 256;
const MAX_QPATH: usize = 64;
const MAX_SCOREBOARD: c_int = 16;
const MAX_EDICTS: c_int = 2048;
const MAX_STATIC_ENTITIES: c_int = 1024;
const MAX_LIGHTSTYLES: c_int = 64;
const MAX_CL_STATS: c_int = 32;
const DEFAULT_VIEWHEIGHT: f32 = 22.0;
const DEFAULT_SOUND_PACKET_VOLUME: c_int = 255;
const DEFAULT_SOUND_PACKET_ATTENUATION: f32 = 1.0;
const VID_GRADES: usize = 64;
const TOP_RANGE: usize = 16;
const BOTTOM_RANGE: usize = 96;
const ST_RAND: c_int = 1;

// update bits (U_*)
const U_MOREBITS: c_int = 1 << 0;
const U_ORIGIN1: c_int = 1 << 1;
const U_ORIGIN2: c_int = 1 << 2;
const U_ORIGIN3: c_int = 1 << 3;
const U_ANGLE2: c_int = 1 << 4;
const U_NOLERP: c_int = 1 << 5;
const U_FRAME: c_int = 1 << 6;
const U_ANGLE1: c_int = 1 << 8;
const U_ANGLE3: c_int = 1 << 9;
const U_MODEL: c_int = 1 << 10;
const U_COLORMAP: c_int = 1 << 11;
const U_SKIN: c_int = 1 << 12;
const U_EFFECTS: c_int = 1 << 13;
const U_LONGENTITY: c_int = 1 << 14;

// clientdata bits (SU_*)
const SU_VIEWHEIGHT: c_int = 1 << 0;
const SU_IDEALPITCH: c_int = 1 << 1;
const SU_PUNCH1: c_int = 1 << 2;
const SU_VELOCITY1: c_int = 1 << 5;
const SU_ONGROUND: c_int = 1 << 10;
const SU_INWATER: c_int = 1 << 11;
const SU_WEAPONFRAME: c_int = 1 << 12;
const SU_ARMOR: c_int = 1 << 13;
const SU_WEAPON: c_int = 1 << 14;

// sound bits
const SND_VOLUME: c_int = 1 << 0;
const SND_ATTENUATION: c_int = 1 << 1;

// stats indices
const STAT_HEALTH: usize = 0;
const STAT_WEAPON: usize = 2;
const STAT_AMMO: usize = 3;
const STAT_ARMOR: usize = 4;
const STAT_WEAPONFRAME: usize = 5;
const STAT_SHELLS: usize = 6;
const STAT_ACTIVEWEAPON: usize = 10;
const STAT_SECRETS: usize = 13;
const STAT_MONSTERS: usize = 14;

// svc_* server commands
const SVC_NOP: c_int = 1;
const SVC_DISCONNECT: c_int = 2;
const SVC_UPDATESTAT: c_int = 3;
const SVC_VERSION: c_int = 4;
const SVC_SETVIEW: c_int = 5;
const SVC_SOUND: c_int = 6;
const SVC_TIME: c_int = 7;
const SVC_PRINT: c_int = 8;
const SVC_STUFFTEXT: c_int = 9;
const SVC_SETANGLE: c_int = 10;
const SVC_SERVERINFO: c_int = 11;
const SVC_LIGHTSTYLE: c_int = 12;
const SVC_UPDATENAME: c_int = 13;
const SVC_UPDATEFRAGS: c_int = 14;
const SVC_CLIENTDATA: c_int = 15;
const SVC_STOPSOUND: c_int = 16;
const SVC_UPDATECOLORS: c_int = 17;
const SVC_PARTICLE: c_int = 18;
const SVC_DAMAGE: c_int = 19;
const SVC_SPAWNSTATIC: c_int = 20;
const SVC_SPAWNBASELINE: c_int = 22;
const SVC_TEMP_ENTITY: c_int = 23;
const SVC_SETPAUSE: c_int = 24;
const SVC_SIGNONNUM: c_int = 25;
const SVC_CENTERPRINT: c_int = 26;
const SVC_KILLEDMONSTER: c_int = 27;
const SVC_FOUNDSECRET: c_int = 28;
const SVC_SPAWNSTATICSOUND: c_int = 29;
const SVC_INTERMISSION: c_int = 30;
const SVC_FINALE: c_int = 31;
const SVC_CDTRACK: c_int = 32;
const SVC_SELLSCREEN: c_int = 33;
const SVC_CUTSCENE: c_int = 34;

const CLC_NOP: c_int = 1;
const SRC_COMMAND: c_int = 1;

extern "C" {
    static mut cl: client_state_t;
    static mut cls: client_static_t;
    static mut cl_entities: [entity_t; 2048];
    static mut cl_static_entities: [entity_t; 1024];
    static mut cl_lightstyle: [lightstyle_t; 64];
    static mut vid: viddef_t;
    static mut sv: server_t;
    static mut net_message: sizebuf_t;
    static mut msg_badread: c_uint;
    static msg_readcount: c_int;
    static mut noclip_anglehack: c_uint;
    static standard_quake: c_uint;
    static cl_shownet: CvarT;

    // MSG cursor (Rust msg.rs)
    fn MSG_BeginReading();
    fn MSG_ReadChar() -> c_int;
    fn MSG_ReadByte() -> c_int;
    fn MSG_ReadShort() -> c_int;
    fn MSG_ReadLong() -> c_int;
    fn MSG_ReadFloat() -> f32;
    fn MSG_ReadCoord() -> f32;
    fn MSG_ReadAngle() -> f32;
    fn MSG_ReadString() -> *mut c_char;
    fn MSG_WriteByte(buf: *mut sizebuf_t, c: c_int);
    fn SZ_Clear(buf: *mut sizebuf_t);

    // engine services (stay C)
    fn Host_Error(error: *const c_char, ...);
    fn Host_EndGame(message: *const c_char, ...);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn Sys_FloatTime() -> f64;
    fn CL_ClearState();
    fn CL_SignonReply();
    fn CL_GetMessage() -> c_int;
    fn CL_ParseTEnt();
    fn S_StartSound(ent: c_int, ch: c_int, sfx: *mut sfx_s, origin: *mut f32, vol: f32, atten: f32);
    fn S_StopSound(ent: c_int, ch: c_int);
    fn S_TouchSound(name: *const c_char);
    fn S_BeginPrecaching();
    fn S_PrecacheSound(name: *const c_char) -> *mut sfx_s;
    fn S_EndPrecaching();
    fn S_StaticSound(sfx: *mut sfx_s, org: *mut f32, vol: c_int, atten: c_int);
    fn Mod_TouchModel(name: *const c_char);
    fn Mod_ForName(name: *const c_char, crash: c_uint) -> *mut model_s;
    fn R_NewMap();
    fn R_AddEfrags(ent: *mut entity_t);
    fn R_ParseParticleEffect();
    fn V_ParseDamage();
    fn Sbar_Changed();
    fn CDAudio_Pause();
    fn CDAudio_Resume();
    fn CDAudio_Play(track: u8, looping: c_uint);
    fn VID_HandlePause(pause: c_uint);
    fn SCR_CenterPrint(s: *mut c_char);
    fn Cbuf_AddText(text: *const c_char);
    fn Cmd_ExecuteString(text: *const c_char, src: c_int);
    fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
    fn Hunk_Check();
    fn NET_SendMessage(sock: *mut c_void, data: *mut sizebuf_t) -> c_int;
    fn MQ_PHASE_BuildOcclusionFromBSP();
    fn MQ_Ecosystem_OnIntermission(map_name: *const c_char, completed_time: f32);
    fn IN_PlayWeaponHaptic(weapon_id: c_int);
    // libc
    fn rand() -> c_int;
    fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char;
    fn Q_strncpy(dst: *mut c_char, src: *const c_char, count: c_int);
}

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

static mut BITCOUNTS: [c_int; 16] = [0; 16];

#[cfg(feature = "engine")]
static SVC_STRINGS: [&[u8]; 35] = [
    b"svc_bad\0", b"svc_nop\0", b"svc_disconnect\0", b"svc_updatestat\0", b"svc_version\0",
    b"svc_setview\0", b"svc_sound\0", b"svc_time\0", b"svc_print\0", b"svc_stufftext\0",
    b"svc_setangle\0", b"svc_serverinfo\0", b"svc_lightstyle\0", b"svc_updatename\0",
    b"svc_updatefrags\0", b"svc_clientdata\0", b"svc_stopsound\0", b"svc_updatecolors\0",
    b"svc_particle\0", b"svc_damage\0", b"svc_spawnstatic\0", b"OBSOLETE svc_spawnbinary\0",
    b"svc_spawnbaseline\0", b"svc_temp_entity\0", b"svc_setpause\0", b"svc_signonnum\0",
    b"svc_centerprint\0", b"svc_killedmonster\0", b"svc_foundsecret\0", b"svc_spawnstaticsound\0",
    b"svc_intermission\0", b"svc_finale\0", b"svc_cdtrack\0", b"svc_sellscreen\0", b"svc_cutscene\0",
];

#[inline]
unsafe fn shownet(x: *const c_char) {
    if cl_shownet.value == 2.0 {
        Con_Printf(c"%3i:%s\n".as_ptr(), msg_readcount - 1, x);
    }
}

/// error-checks and grows cl.num_entities up to `num`
unsafe fn cl_entity_num(num: c_int) -> *mut entity_t {
    let ce = addr_of_mut!(cl_entities) as *mut entity_t;
    // Scratch entity for discarded updates (D-CL-12, P2): C Host_Error'd on
    // any out-of-range index — a hostile server could kill the client with
    // one negative/oversized entity number (U_LONGENTITY, svc_spawnbaseline).
    // The update now parses into this dummy so the message stream stays in
    // sync; in-range indices behave exactly as vanilla.
    static mut SCRATCH_ENTITY: core::mem::MaybeUninit<entity_t> = core::mem::MaybeUninit::uninit();
    if num < 0 || num >= MAX_EDICTS {
        Con_Printf(c"CL_EntityNum: %i is an invalid number\n".as_ptr(), num);
        return addr_of_mut!(SCRATCH_ENTITY).cast::<entity_t>();
    }
    if num >= cl.num_entities {
        while cl.num_entities <= num {
            (*ce.offset(cl.num_entities as isize)).colormap = vid.colormap as *mut u8;
            cl.num_entities += 1;
        }
    }
    ce.offset(num as isize)
}

unsafe fn cl_parse_start_sound_packet() {
    let field_mask = MSG_ReadByte();

    let volume = if field_mask & SND_VOLUME != 0 {
        MSG_ReadByte()
    } else {
        DEFAULT_SOUND_PACKET_VOLUME
    };
    let attenuation = if field_mask & SND_ATTENUATION != 0 {
        (MSG_ReadByte() as f64 / 64.0) as f32
    } else {
        DEFAULT_SOUND_PACKET_ATTENUATION
    };

    let mut channel = MSG_ReadShort();
    let sound_num = MSG_ReadByte();

    let ent = channel >> 3;
    channel &= 7;

    if ent > MAX_EDICTS {
        // D-CL-13 (P2): C Host_Error'd — a hostile server kills the client
        // with one byte. All packet fields are consumed by now, so skipping
        // the sound keeps the stream in sync.
        Con_Printf(c"CL_ParseStartSoundPacket: ent = %i\n".as_ptr(), ent);
        return;
    }

    let mut pos = [0f32; 3];
    for i in 0..3 {
        pos[i] = MSG_ReadCoord();
    }

    // On a truncated message MSG_ReadByte returns -1 and C read the word just
    // before sound_precache (a benign over-read, typically NULL); the loop top
    // Host_Errors on the badread next iteration. Don't abort: fall back to a
    // null sfx, which S_StartSound ignores.
    let sfx = if (sound_num as usize) < MAX_SOUNDS {
        cl.sound_precache[sound_num as usize]
    } else {
        core::ptr::null_mut()
    };
    S_StartSound(
        ent,
        channel,
        sfx,
        pos.as_mut_ptr(),
        (volume as f64 / 255.0) as f32,
        attenuation,
    );
}

unsafe fn cl_keepalive_message() {
    if sv.active != 0 {
        return; // no need if server is local
    }
    if cls.demoplayback != 0 {
        return;
    }

    // read messages from server, should just be nops
    let old = net_message;
    let mut olddata = [0u8; 8192];
    memcpy(
        olddata.as_mut_ptr() as *mut c_void,
        net_message.data as *const c_void,
        net_message.cursize as usize,
    );

    loop {
        let ret = CL_GetMessage();
        match ret {
            0 => break,
            1 => {
                Host_Error(c"CL_KeepaliveMessage: received a message".as_ptr());
            }
            2 => {
                if MSG_ReadByte() != SVC_NOP {
                    Host_Error(c"CL_KeepaliveMessage: datagram wasn't a nop".as_ptr());
                }
            }
            _ => {
                Host_Error(c"CL_KeepaliveMessage: CL_GetMessage failed".as_ptr());
            }
        }
        if ret == 0 {
            break;
        }
    }

    net_message = old;
    memcpy(
        net_message.data as *mut c_void,
        olddata.as_ptr() as *const c_void,
        net_message.cursize as usize,
    );

    // check time
    let time = Sys_FloatTime();
    static mut LASTMSG: f64 = 0.0;
    if time - LASTMSG < 5.0 {
        return;
    }
    LASTMSG = time;

    Con_Printf(c"--> client to server keepalive\n".as_ptr());

    MSG_WriteByte(addr_of_mut!(cls.message), CLC_NOP);
    NET_SendMessage(cls.netcon as *mut c_void, addr_of_mut!(cls.message));
    SZ_Clear(addr_of_mut!(cls.message));
}

unsafe fn cl_parse_server_info() {
    Con_DPrintf(c"Serverinfo packet received.\n".as_ptr());
    CL_ClearState();

    let i = MSG_ReadLong();
    if i != PROTOCOL_VERSION {
        Con_Printf(c"Server returned version %i, not %i".as_ptr(), i, PROTOCOL_VERSION);
        return;
    }

    cl.maxclients = MSG_ReadByte();
    if cl.maxclients < 1 || cl.maxclients > MAX_SCOREBOARD {
        Con_Printf(c"Bad maxclients (%u) from server\n".as_ptr(), cl.maxclients);
        return;
    }
    cl.scores = Hunk_AllocName(
        cl.maxclients * core::mem::size_of::<scoreboard_t>() as c_int,
        c"scores".as_ptr(),
    ) as *mut scoreboard_t;

    cl.gametype = MSG_ReadByte();

    let str_ = MSG_ReadString();
    strncpy(addr_of_mut!(cl.levelname) as *mut c_char, str_, 40 - 1); // levelname[40]

    Con_Printf(c"\n\n\x1d".as_ptr());
    // 35 horizontal-rule chars (\36) then the end-cap (\37)
    static BAR: [u8; 38] = {
        let mut b = [0x1eu8; 38];
        b[35] = 0x1f;
        b[36] = b'\n';
        b[37] = 0;
        b
    };
    Con_Printf(BAR.as_ptr() as *const c_char);
    Con_Printf(c"\n\n".as_ptr());
    Con_Printf(c"%c%s\n".as_ptr(), 2, str_);

    // precache models
    core::ptr::write_bytes(addr_of_mut!(cl.model_precache) as *mut *mut model_s, 0, MAX_MODELS);
    let mut model_precache = [[0 as c_char; MAX_QPATH]; MAX_MODELS];
    let mut nummodels = 1usize;
    loop {
        let str_ = MSG_ReadString();
        if *str_ == 0 {
            break;
        }
        if nummodels == MAX_MODELS {
            Con_Printf(c"Server sent too many model precaches\n".as_ptr());
            return;
        }
        // D-CL-9 (audit fix): C strcpy'd attacker strings into MAX_QPATH
        // slots (64 bytes); a longer name smashed the following stack
        // entries. Q_strncpy writes <= MAX_QPATH bytes. See DEVIATIONS.md.
        Q_strncpy(model_precache[nummodels].as_mut_ptr(), str_, 63);
        Mod_TouchModel(str_);
        nummodels += 1;
    }

    // precache sounds
    core::ptr::write_bytes(addr_of_mut!(cl.sound_precache) as *mut *mut sfx_s, 0, MAX_SOUNDS);
    let mut sound_precache = [[0 as c_char; MAX_QPATH]; MAX_SOUNDS];
    let mut numsounds = 1usize;
    loop {
        let str_ = MSG_ReadString();
        if *str_ == 0 {
            break;
        }
        if numsounds == MAX_SOUNDS {
            Con_Printf(c"Server sent too many sound precaches\n".as_ptr());
            return;
        }
        // D-CL-9 (audit fix): as above for the sound table.
        Q_strncpy(sound_precache[numsounds].as_mut_ptr(), str_, 63);
        S_TouchSound(str_);
        numsounds += 1;
    }

    // load everything else
    for i in 1..nummodels {
        cl.model_precache[i] = Mod_ForName(model_precache[i].as_ptr(), 0);
        if cl.model_precache[i].is_null() {
            Con_Printf(c"Model %s not found\n".as_ptr(), model_precache[i].as_ptr());
            return;
        }
        cl_keepalive_message();
    }

    S_BeginPrecaching();
    for i in 1..numsounds {
        cl.sound_precache[i] = S_PrecacheSound(sound_precache[i].as_ptr());
        cl_keepalive_message();
    }
    S_EndPrecaching();

    // local state
    cl.worldmodel = cl.model_precache[1];
    (*(addr_of_mut!(cl_entities) as *mut entity_t)).model = cl.model_precache[1];

    R_NewMap();
    MQ_PHASE_BuildOcclusionFromBSP();
    Hunk_Check();

    noclip_anglehack = 0;
}

unsafe fn cl_parse_update(mut bits: c_int) {
    if cls.signon == SIGNONS - 1 {
        // first update is the final signon stage
        cls.signon = SIGNONS;
        CL_SignonReply();
    }

    if bits & U_MOREBITS != 0 {
        let i = MSG_ReadByte();
        bits |= i << 8;
    }

    let num = if bits & U_LONGENTITY != 0 {
        MSG_ReadShort()
    } else {
        MSG_ReadByte()
    };

    let ent = cl_entity_num(num);

    for i in 0..16 {
        if bits & (1 << i) != 0 {
            BITCOUNTS[i] += 1;
        }
    }

    let forcelink = (*ent).msgtime != cl.mtime[1];
    (*ent).msgtime = cl.mtime[0];

    let modnum = if bits & U_MODEL != 0 {
        let m = MSG_ReadByte();
        if m >= MAX_MODELS as c_int {
            // D-CL-14 (P2): C Host_Error'd (badread -1 or a hostile value);
            // fall back to the null-model path below instead.
            Con_Printf(c"CL_ParseModel: bad modnum %i\n".as_ptr(), m);
            -1
        } else {
            m
        }
    } else {
        (*ent).baseline.modelindex
    };

    // modnum is -1 when the message ran out (badread): C read the word before
    // model_precache (benign over-read) and the loop top Host_Errors right
    // after this update returns. Don't abort: treat it as a null model, which
    // the forcelink branch below already handles.
    let model = if (modnum as usize) < MAX_MODELS {
        cl.model_precache[modnum as usize]
    } else {
        core::ptr::null_mut()
    };
    let mut forcelink = forcelink;
    if model != (*ent).model {
        (*ent).model = model;
        if !model.is_null() {
            if (*model).synctype == ST_RAND as u32 {
                (*ent).syncbase = (rand() & 0x7fff) as f32 / 0x7fff as f32;
            } else {
                (*ent).syncbase = 0.0;
            }
        } else {
            forcelink = true; // make null model players work
        }
    }

    (*ent).frame = if bits & U_FRAME != 0 {
        MSG_ReadByte()
    } else {
        (*ent).baseline.frame
    };

    let i = if bits & U_COLORMAP != 0 {
        MSG_ReadByte()
    } else {
        (*ent).baseline.colormap
    };
    if i == 0 || i > cl.maxclients {
        // D-CL-2 (audit fix): C Sys_Error'd on i > cl.maxclients (one-packet
        // kill); fall back to the default colormap instead. i == 0 behaves
        // exactly as before. See DEVIATIONS.md.
        (*ent).colormap = vid.colormap as *mut u8;
    } else {
        (*ent).colormap = (*cl.scores.offset((i - 1) as isize)).translations.as_mut_ptr();
    }

    (*ent).skinnum = if bits & U_SKIN != 0 {
        MSG_ReadByte()
    } else {
        (*ent).baseline.skin
    };

    (*ent).effects = if bits & U_EFFECTS != 0 {
        MSG_ReadByte()
    } else {
        (*ent).baseline.effects
    };

    // shift known values for interpolation
    (*ent).msg_origins[1] = (*ent).msg_origins[0];
    (*ent).msg_angles[1] = (*ent).msg_angles[0];

    (*ent).msg_origins[0][0] = if bits & U_ORIGIN1 != 0 {
        MSG_ReadCoord()
    } else {
        (*ent).baseline.origin[0]
    };
    (*ent).msg_angles[0][0] = if bits & U_ANGLE1 != 0 {
        MSG_ReadAngle()
    } else {
        (*ent).baseline.angles[0]
    };
    (*ent).msg_origins[0][1] = if bits & U_ORIGIN2 != 0 {
        MSG_ReadCoord()
    } else {
        (*ent).baseline.origin[1]
    };
    (*ent).msg_angles[0][1] = if bits & U_ANGLE2 != 0 {
        MSG_ReadAngle()
    } else {
        (*ent).baseline.angles[1]
    };
    (*ent).msg_origins[0][2] = if bits & U_ORIGIN3 != 0 {
        MSG_ReadCoord()
    } else {
        (*ent).baseline.origin[2]
    };
    (*ent).msg_angles[0][2] = if bits & U_ANGLE3 != 0 {
        MSG_ReadAngle()
    } else {
        (*ent).baseline.angles[2]
    };

    if bits & U_NOLERP != 0 {
        (*ent).forcelink = 1;
    }

    if forcelink {
        // didn't have an update last message
        (*ent).msg_origins[1] = (*ent).msg_origins[0];
        (*ent).origin = (*ent).msg_origins[0];
        (*ent).msg_angles[1] = (*ent).msg_angles[0];
        (*ent).angles = (*ent).msg_angles[0];
        (*ent).forcelink = 1;
    }
}

unsafe fn cl_parse_baseline(ent: *mut entity_t) {
    (*ent).baseline.modelindex = MSG_ReadByte();
    (*ent).baseline.frame = MSG_ReadByte();
    (*ent).baseline.colormap = MSG_ReadByte();
    (*ent).baseline.skin = MSG_ReadByte();
    for i in 0..3 {
        (*ent).baseline.origin[i] = MSG_ReadCoord();
        (*ent).baseline.angles[i] = MSG_ReadAngle();
    }
}

unsafe fn cl_parse_clientdata(bits: c_int) {
    cl.viewheight = if bits & SU_VIEWHEIGHT != 0 {
        MSG_ReadChar() as f32
    } else {
        DEFAULT_VIEWHEIGHT
    };
    cl.idealpitch = if bits & SU_IDEALPITCH != 0 {
        MSG_ReadChar() as f32
    } else {
        0.0
    };

    cl.mvelocity[1] = cl.mvelocity[0];
    for i in 0..3 {
        cl.punchangle[i] = if bits & (SU_PUNCH1 << i) != 0 {
            MSG_ReadChar() as f32
        } else {
            0.0
        };
        cl.mvelocity[0][i] = if bits & (SU_VELOCITY1 << i) != 0 {
            (MSG_ReadChar() * 16) as f32
        } else {
            0.0
        };
    }

    if cl.punchangle[0] != 0.0 || cl.punchangle[1] != 0.0 || cl.punchangle[2] != 0.0 {
        IN_PlayWeaponHaptic(cl.stats[STAT_ACTIVEWEAPON]);
    }

    // [always sent] SU_ITEMS
    let mut i = MSG_ReadLong();

    if cl.items != i {
        Sbar_Changed();
        for j in 0..32 {
            if i & (1 << j) != 0 && cl.items & (1 << j) == 0 {
                cl.item_gettime[j] = cl.time as f32;
            }
        }
        cl.items = i;
    }

    cl.onground = (bits & SU_ONGROUND != 0) as c_uint;
    cl.inwater = (bits & SU_INWATER != 0) as c_uint;

    cl.stats[STAT_WEAPONFRAME] = if bits & SU_WEAPONFRAME != 0 {
        MSG_ReadByte()
    } else {
        0
    };

    i = if bits & SU_ARMOR != 0 { MSG_ReadByte() } else { 0 };
    if cl.stats[STAT_ARMOR] != i {
        cl.stats[STAT_ARMOR] = i;
        Sbar_Changed();
    }

    i = if bits & SU_WEAPON != 0 { MSG_ReadByte() } else { 0 };
    if cl.stats[STAT_WEAPON] != i {
        cl.stats[STAT_WEAPON] = i;
        Sbar_Changed();
    }

    i = MSG_ReadShort();
    if cl.stats[STAT_HEALTH] != i {
        cl.stats[STAT_HEALTH] = i;
        Sbar_Changed();
    }

    i = MSG_ReadByte();
    if cl.stats[STAT_AMMO] != i {
        cl.stats[STAT_AMMO] = i;
        Sbar_Changed();
    }

    for k in 0..4 {
        let j = MSG_ReadByte();
        if cl.stats[STAT_SHELLS + k] != j {
            cl.stats[STAT_SHELLS + k] = j;
            Sbar_Changed();
        }
    }

    i = MSG_ReadByte();
    if standard_quake != 0 {
        if cl.stats[STAT_ACTIVEWEAPON] != i {
            cl.stats[STAT_ACTIVEWEAPON] = i;
            Sbar_Changed();
        }
    } else if cl.stats[STAT_ACTIVEWEAPON] != (1 << i) {
        cl.stats[STAT_ACTIVEWEAPON] = 1 << i;
        Sbar_Changed();
    }
}

unsafe fn cl_new_translation(slot: c_int) {
    if slot < 0 || slot >= cl.maxclients {
        // D-CL-6 (audit fix): C checked only the upper bound and Sys_Error'd
        // (one-packet kill); a negative slot would have read scores[-1] and
        // memcpy'd 16KB from OOB. Guard both ends, skip bad slots.
        // See DEVIATIONS.md.
        Con_Printf(c"CL_NewTranslation: bad slot %i\n".as_ptr(), slot);
        return;
    }
    let sb = cl.scores.offset(slot as isize);
    let dest0 = (*sb).translations.as_mut_ptr();
    let source0 = vid.colormap as *mut u8;
    memcpy(
        dest0 as *mut c_void,
        source0 as *const c_void,
        core::mem::size_of_val(&(*sb).translations),
    );
    let top = (*sb).colors & 0xf0;
    let bottom = ((*sb).colors & 15) << 4;

    let mut dest = dest0;
    let mut source = source0;
    for _ in 0..VID_GRADES {
        if top < 128 {
            memcpy(
                dest.add(TOP_RANGE) as *mut c_void,
                source.offset(top as isize) as *const c_void,
                16,
            );
        } else {
            for j in 0..16 {
                *dest.add(TOP_RANGE + j) = *source.offset((top + 15 - j as c_int) as isize);
            }
        }
        if bottom < 128 {
            memcpy(
                dest.add(BOTTOM_RANGE) as *mut c_void,
                source.offset(bottom as isize) as *const c_void,
                16,
            );
        } else {
            for j in 0..16 {
                *dest.add(BOTTOM_RANGE + j) = *source.offset((bottom + 15 - j as c_int) as isize);
            }
        }
        dest = dest.add(256);
        source = source.add(256);
    }
}

unsafe fn cl_parse_static() {
    let i = cl.num_statics;
    if i >= MAX_STATIC_ENTITIES {
        // D-CL-15 (P2): C Host_Error'd — a hostile map/server could kill the
        // client with one extra static. Consume the baseline into the scratch
        // entity and drop the static, keeping the stream in sync.
        cl_parse_baseline(cl_entity_num(-1));
        return;
    }
    let ent = (addr_of_mut!(cl_static_entities) as *mut entity_t).offset(i as isize);
    cl.num_statics += 1;
    cl_parse_baseline(ent);

    // copy to the current state
    // baseline.modelindex is -1 when the message ran out (badread): C read the
    // word before model_precache (benign over-read) and the parse loop
    // Host_Errors next iteration. Don't abort: a null model is skipped by
    // R_AddEfrags below.
    (*ent).model = if ((*ent).baseline.modelindex as usize) < MAX_MODELS {
        cl.model_precache[(*ent).baseline.modelindex as usize]
    } else {
        core::ptr::null_mut()
    };
    (*ent).frame = (*ent).baseline.frame;
    (*ent).colormap = vid.colormap as *mut u8;
    (*ent).skinnum = (*ent).baseline.skin;
    (*ent).effects = (*ent).baseline.effects;

    (*ent).origin = (*ent).baseline.origin;
    (*ent).angles = (*ent).baseline.angles;
    R_AddEfrags(ent);
}

unsafe fn cl_parse_static_sound() {
    let mut org = [0f32; 3];
    for i in 0..3 {
        org[i] = MSG_ReadCoord();
    }
    let sound_num = MSG_ReadByte();
    let vol = MSG_ReadByte();
    let atten = MSG_ReadByte();
    // sound_num is -1 when the message ran out (badread): C read the word
    // before sound_precache (benign over-read) and the parse loop Host_Errors
    // next iteration. Don't abort: S_StaticSound ignores a null sfx.
    let sfx = if (sound_num as usize) < MAX_SOUNDS {
        cl.sound_precache[sound_num as usize]
    } else {
        core::ptr::null_mut()
    };
    S_StaticSound(sfx, org.as_mut_ptr(), vol, atten);
}

#[no_mangle]
pub unsafe extern "C" fn CL_ParseServerMessage() {
    if cl_shownet.value == 1.0 {
        Con_Printf(c"%i ".as_ptr(), net_message.cursize);
    } else if cl_shownet.value == 2.0 {
        Con_Printf(c"------------------\n".as_ptr());
    }

    cl.onground = 0; // unless the server says otherwise
    MSG_BeginReading();

    loop {
        if msg_badread != 0 {
            Host_Error(c"CL_ParseServerMessage: Bad server message".as_ptr());
        }

        let cmd = MSG_ReadByte();
        if cmd == -1 {
            shownet(c"END OF MESSAGE".as_ptr());
            return; // end of message
        }

        // fast update if the high bit is set
        if cmd & 128 != 0 {
            shownet(c"fast update".as_ptr());
            cl_parse_update(cmd & 127);
            continue;
        }

        // C only evaluates svc_strings[cmd] inside the cl_shownet==2 guard, so an
        // illegal cmd (35..127) never indexes the table on the normal path — it
        // falls straight to the Host_Error default. Mirror that: guard the index
        // and clamp it so a hostile server/demo byte can't panic the process.
        if cl_shownet.value == 2.0 {
            let s = SVC_STRINGS.get(cmd as usize).copied().unwrap_or(b"svc_bad\0");
            shownet(s.as_ptr() as *const c_char);
        }

        match cmd {
            SVC_NOP => {}
            SVC_TIME => {
                cl.mtime[1] = cl.mtime[0];
                cl.mtime[0] = MSG_ReadFloat() as f64;
            }
            SVC_CLIENTDATA => {
                let i = MSG_ReadShort();
                cl_parse_clientdata(i);
            }
            SVC_VERSION => {
                let i = MSG_ReadLong();
                if i != PROTOCOL_VERSION {
                    // D-CL-16 (P2): C Host_Error'd — the long is consumed, so
                    // warn and keep going instead of dying on one packet.
                    Con_Printf(
                        c"CL_ParseServerMessage: Server is protocol %i instead of %i\n".as_ptr(),
                        i,
                        PROTOCOL_VERSION,
                    );
                }
            }
            SVC_DISCONNECT => {
                Host_EndGame(c"Server disconnected\n".as_ptr());
            }
            SVC_PRINT => {
                Con_Printf(c"%s".as_ptr(), MSG_ReadString());
            }
            SVC_CENTERPRINT => {
                SCR_CenterPrint(MSG_ReadString());
            }
            SVC_STUFFTEXT => {
                Cbuf_AddText(MSG_ReadString());
            }
            SVC_DAMAGE => {
                V_ParseDamage();
            }
            SVC_SERVERINFO => {
                cl_parse_server_info();
                vid.recalc_refdef = 1; // leave intermission full screen
            }
            SVC_SETANGLE => {
                for i in 0..3 {
                    cl.viewangles[i] = MSG_ReadAngle();
                }
            }
            SVC_SETVIEW => {
                let i = MSG_ReadShort();
                // D-CL-7 (audit fix): C stored any short; a negative or
                // out-of-range viewentity dereferenced cl_entities[viewentity]
                // wildly in the view code. Ignore values outside the edict
                // range. See DEVIATIONS.md.
                if i >= 0 && i < MAX_EDICTS {
                    cl.viewentity = i;
                }
            }
            SVC_LIGHTSTYLE => {
                let i = MSG_ReadByte();
                if i >= MAX_LIGHTSTYLES {
                    // D-CL-1 (audit fix): C Sys_Error'd (one-packet kill);
                    // consume the string and skip the style so the stream
                    // stays aligned. See DEVIATIONS.md.
                    Con_Printf(c"svc_lightstyle > MAX_LIGHTSTYLES\n".as_ptr());
                    let _ = MSG_ReadString();
                } else {
                    let ls = (addr_of_mut!(cl_lightstyle) as *mut lightstyle_t).offset(i as isize);
                    // D-CL-8 (audit fix): C strcpy'd unbounded into map[64]
                    // (overflow + strlen walk); the truncated copy also keeps
                    // R_AnimateLight's index in bounds. See DEVIATIONS.md.
                    Q_strncpy((*ls).map.as_mut_ptr(), MSG_ReadString(), 63);
                    (*ls).length = libc_strlen((*ls).map.as_ptr());
                }
            }
            SVC_SOUND => {
                cl_parse_start_sound_packet();
            }
            SVC_STOPSOUND => {
                let i = MSG_ReadShort();
                S_StopSound(i >> 3, i & 7);
            }
            SVC_UPDATENAME => {
                Sbar_Changed();
                let i = MSG_ReadByte();
                if i >= cl.maxclients {
                    // D-CL-5 (audit fix): C Host_Error'd (one-packet kill);
                    // consume the name and skip the slot to stay aligned.
                    // See DEVIATIONS.md.
                    Con_Printf(
                        c"CL_ParseServerMessage: svc_updatename > MAX_SCOREBOARD\n".as_ptr(),
                    );
                    let _ = MSG_ReadString();
                } else {
                    // D-CL-10 (audit fix): C strcpy'd unbounded into
                    // name[MAX_SCOREBOARDNAME=32]. See DEVIATIONS.md.
                    Q_strncpy(
                        (*cl.scores.offset(i as isize)).name.as_mut_ptr(),
                        MSG_ReadString(),
                        31,
                    );
                }
            }
            SVC_UPDATEFRAGS => {
                Sbar_Changed();
                let i = MSG_ReadByte();
                if i >= cl.maxclients {
                    // D-CL-5 (audit fix): consume the value and skip.
                    Con_Printf(
                        c"CL_ParseServerMessage: svc_updatefrags > MAX_SCOREBOARD\n".as_ptr(),
                    );
                    let _ = MSG_ReadShort();
                } else {
                    (*cl.scores.offset(i as isize)).frags = MSG_ReadShort();
                }
            }
            SVC_UPDATECOLORS => {
                Sbar_Changed();
                let i = MSG_ReadByte();
                if i >= cl.maxclients {
                    // D-CL-5 (audit fix): consume the value and skip.
                    Con_Printf(
                        c"CL_ParseServerMessage: svc_updatecolors > MAX_SCOREBOARD\n".as_ptr(),
                    );
                    let _ = MSG_ReadByte();
                } else {
                    (*cl.scores.offset(i as isize)).colors = MSG_ReadByte();
                    cl_new_translation(i);
                }
            }
            SVC_PARTICLE => {
                R_ParseParticleEffect();
            }
            SVC_SPAWNBASELINE => {
                let i = MSG_ReadShort();
                cl_parse_baseline(cl_entity_num(i));
            }
            SVC_SPAWNSTATIC => {
                cl_parse_static();
            }
            SVC_TEMP_ENTITY => {
                CL_ParseTEnt();
            }
            SVC_SETPAUSE => {
                cl.paused = MSG_ReadByte() as c_uint;
                if cl.paused != 0 {
                    CDAudio_Pause();
                    VID_HandlePause(1);
                } else {
                    CDAudio_Resume();
                    VID_HandlePause(0);
                }
            }
            SVC_SIGNONNUM => {
                let i = MSG_ReadByte();
                if i <= cls.signon {
                    // D-CL-17 (P2): C Host_Error'd on a stale signon state —
                    // one hostile byte killed the client. Ignore and continue.
                    Con_Printf(
                        c"CL_ParseServerMessage: signon %i when at %i\n".as_ptr(),
                        i,
                        cls.signon,
                    );
                } else {
                    cls.signon = i;
                    CL_SignonReply();
                }
            }
            SVC_KILLEDMONSTER => {
                cl.stats[STAT_MONSTERS] += 1;
            }
            SVC_FOUNDSECRET => {
                cl.stats[STAT_SECRETS] += 1;
            }
            SVC_UPDATESTAT => {
                let i = MSG_ReadByte();
                if i < 0 || i >= MAX_CL_STATS {
                    // D-CL-3 (audit fix): C Sys_Error'd (one-packet kill);
                    // consume the value and skip the stat so the stream
                    // stays aligned. See DEVIATIONS.md.
                    Con_Printf(c"svc_updatestat: %i is invalid\n".as_ptr(), i);
                    let _ = MSG_ReadLong();
                } else {
                    cl.stats[i as usize] = MSG_ReadLong();
                }
            }
            SVC_SPAWNSTATICSOUND => {
                cl_parse_static_sound();
            }
            SVC_CDTRACK => {
                cl.cdtrack = MSG_ReadByte();
                cl.looptrack = MSG_ReadByte();
                if (cls.demoplayback != 0 || cls.demorecording != 0) && cls.forcetrack != -1 {
                    CDAudio_Play(cls.forcetrack as u8, 1);
                } else {
                    CDAudio_Play(cl.cdtrack as u8, 1);
                }
            }
            SVC_INTERMISSION => {
                cl.intermission = 1;
                cl.completed_time = cl.time as c_int;
                vid.recalc_refdef = 1;
                let name = if !cl.worldmodel.is_null() {
                    (*cl.worldmodel).name.as_ptr()
                } else {
                    c"".as_ptr()
                };
                MQ_Ecosystem_OnIntermission(name, cl.completed_time as f32);
            }
            SVC_FINALE => {
                cl.intermission = 2;
                cl.completed_time = cl.time as c_int;
                vid.recalc_refdef = 1;
                SCR_CenterPrint(MSG_ReadString());
                let name = if !cl.worldmodel.is_null() {
                    (*cl.worldmodel).name.as_ptr()
                } else {
                    c"".as_ptr()
                };
                MQ_Ecosystem_OnIntermission(name, cl.completed_time as f32);
            }
            SVC_CUTSCENE => {
                cl.intermission = 3;
                cl.completed_time = cl.time as c_int;
                vid.recalc_refdef = 1;
                SCR_CenterPrint(MSG_ReadString());
            }
            SVC_SELLSCREEN => {
                Cmd_ExecuteString(c"help".as_ptr(), SRC_COMMAND);
            }
            _ => {
                Host_Error(c"CL_ParseServerMessage: Illegible server message\n".as_ptr());
            }
        }
    }
}

#[inline]
unsafe fn libc_strlen(s: *const c_char) -> c_int {
    let mut n = 0;
    while *s.offset(n as isize) != 0 {
        n += 1;
    }
    n
}
