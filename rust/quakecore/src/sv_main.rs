//! Port of sv_main.c (Phase 4) — the server main: spawn (SV_SpawnServer),
//! client connect/serverinfo, the per-frame client message build
//! (SV_SendClientMessages + entity-delta/clientdata writers + FatPVS), event
//! messages (SV_StartSound/StartParticle), SV_ModelIndex, SV_CreateBaseline,
//! and SV_Init's cvar registration.
//!
//! Owns the central sv/svs server state (#[no_mangle]) and localmodels. Heavy
//! MSG/net/client FFI; load-bearing (the game can't start or run a frame if this
//! is wrong, so breakage is immediate, not silent). Engine-gated, validated at
//! runtime: +map spawns the server and SV_SendClientMessages runs every frame.
//! QUAKE2 paths are not compiled.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_t, edict_t, globalvars_t, mnode_t, model_s, server_static_t, server_t,
    sizebuf_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::addr_of_mut;

#[no_mangle]
pub static mut sv: server_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle]
pub static mut svs: server_static_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };

static mut LOCALMODELS: [[c_char; 5]; MAX_MODELS] = [[0; 5]; MAX_MODELS];
static mut FATBYTES: c_int = 0;
static mut FATPVS: [u8; MAX_MAP_LEAFS / 8] = [0; MAX_MAP_LEAFS / 8];

const MAX_MODELS: usize = 256;
const MAX_SOUNDS: usize = 256;
const MAX_EDICTS: c_int = 2048;
const MAX_MAP_LEAFS: usize = 8192;
const MAX_DATAGRAM: c_int = 4096;
const NUM_SPAWN_PARMS: usize = 16;
const VERSION: f64 = 1.09;
const PROTOCOL_VERSION: c_int = 15;
const GAME_COOP: c_int = 0;
const GAME_DEATHMATCH: c_int = 1;
const DEFAULT_SOUND_PACKET_VOLUME: c_int = 255;
const DEFAULT_SOUND_PACKET_ATTENUATION: f32 = 1.0;
const DEFAULT_VIEWHEIGHT: f32 = 22.0;

const SS_LOADING: c_uint = 0;
const CA_DEDICATED: c_uint = 0;
const SRC_COMMAND: c_int = 1;

const CONTENTS_SOLID: c_int = -2;
const SOLID_BSP: f32 = 4.0;
const MOVETYPE_PUSH: f32 = 7.0;
const MOVETYPE_STEP: f32 = 4.0;
const FL_ONGROUND: c_int = 512;
const EF_MUZZLEFLASH: c_int = 2;

// svc_*
const SVC_NOP: c_int = 1;
const SVC_DAMAGE: c_int = 19;
const SVC_SETANGLE: c_int = 10;
const SVC_PARTICLE: c_int = 18;
const SVC_SOUND: c_int = 6;
const SVC_PRINT: c_int = 8;
const SVC_STUFFTEXT: c_int = 9;
const SVC_SERVERINFO: c_int = 11;
const SVC_SETVIEW: c_int = 5;
const SVC_CDTRACK: c_int = 32;
const SVC_SIGNONNUM: c_int = 25;
const SVC_TIME: c_int = 7;
const SVC_CLIENTDATA: c_int = 15;
const SVC_UPDATEFRAGS: c_int = 14;
const SVC_SPAWNBASELINE: c_int = 22;

const SND_VOLUME: c_int = 1 << 0;
const SND_ATTENUATION: c_int = 1 << 1;

// update bits
const U_MOREBITS: c_int = 1 << 0;
const U_ORIGIN1: c_int = 1 << 1;
const U_ANGLE1: c_int = 1 << 8;
const U_ANGLE2: c_int = 1 << 4;
const U_ANGLE3: c_int = 1 << 9;
const U_NOLERP: c_int = 1 << 5;
const U_FRAME: c_int = 1 << 6;
const U_SIGNAL: c_int = 1 << 7;
const U_COLORMAP: c_int = 1 << 11;
const U_SKIN: c_int = 1 << 12;
const U_EFFECTS: c_int = 1 << 13;
const U_MODEL: c_int = 1 << 10;
const U_LONGENTITY: c_int = 1 << 14;

// clientdata bits
const SU_VIEWHEIGHT: c_int = 1 << 0;
const SU_IDEALPITCH: c_int = 1 << 1;
const SU_PUNCH1: c_int = 1 << 2;
const SU_VELOCITY1: c_int = 1 << 5;
const SU_ITEMS: c_int = 1 << 9;
const SU_ONGROUND: c_int = 1 << 10;
const SU_INWATER: c_int = 1 << 11;
const SU_WEAPONFRAME: c_int = 1 << 12;
const SU_ARMOR: c_int = 1 << 13;
const SU_WEAPON: c_int = 1 << 14;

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

extern "C" {
    static mut pr_global_struct: *mut globalvars_t;
    static pr_crc: u16;
    static pr_strings: *mut c_char;
    static pr_edict_size: c_int;
    static progs: *mut crate::ffi::dprograms_t;
    static mut host_frametime: f64;
    static realtime: f64;
    static mut current_skill: c_int;
    static mut host_client: *mut client_t;
    static cls: crate::ffi::client_static_t;
    static mut net_activeconnections: c_int;
    static mut scr_centertime_off: f32;
    static standard_quake: c_uint;
    // cvars (owned elsewhere)
    static coop: CvarT;
    static deathmatch: CvarT;
    static skill: CvarT;
    static hostname: CvarT;
    // sv_* cvars to register (owned by sv_phys.rs/sv_user.rs/pr_cmds.rs)
    static mut sv_maxvelocity: CvarT;
    static mut sv_gravity: CvarT;
    static mut sv_friction: CvarT;
    static mut sv_edgefriction: CvarT;
    static mut sv_stopspeed: CvarT;
    static mut sv_maxspeed: CvarT;
    static mut sv_accelerate: CvarT;
    static mut sv_idealpitchscale: CvarT;
    static mut sv_aim: CvarT;
    static mut sv_nostep: CvarT;
    static mut sv_parallel: CvarT;
    static mut sv_statehash: CvarT;
    static mut sv_simframes: CvarT;
    static mut sv_debris: CvarT;
    static mut sv_simprof: CvarT;

    // Rust core
    fn NUM_FOR_EDICT(e: *mut edict_t) -> c_int;
    fn EDICT_NUM(n: c_int) -> *mut edict_t;
    fn PR_LoadProgs();
    fn PR_ExecuteProgram(fnum: c_int);
    fn PR_GetString(num: c_int) -> *mut c_char;
    fn PR_SetEngineString(s: *const c_char) -> c_int;
    fn PR_ResetNewStrings();
    fn ED_LoadFromFile(data: *mut c_char);
    fn SV_ClearWorld();
    fn SV_Physics();
    fn SV_SetIdealPitch();
    fn GetEdictFieldValue(ent: *mut edict_t, field: *const c_char) -> *mut crate::ffi::eval_t;
    fn Mod_ForName(name: *const c_char, crash: c_uint) -> *mut model_s;
    fn Mod_LeafPVS(leaf: *mut crate::ffi::mleaf_t, model: *mut model_s) -> *mut u8;
    fn MSG_WriteChar(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteByte(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteShort(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteLong(b: *mut sizebuf_t, c: c_int);
    fn MSG_WriteFloat(b: *mut sizebuf_t, f: f32);
    fn MSG_WriteCoord(b: *mut sizebuf_t, f: f32);
    fn MSG_WriteAngle(b: *mut sizebuf_t, f: f32);
    fn MSG_WriteString(b: *mut sizebuf_t, s: *const c_char);
    fn SZ_Clear(b: *mut sizebuf_t);
    fn SZ_Write(b: *mut sizebuf_t, data: *const c_void, length: c_int);

    // engine services (stay C)
    fn NET_CheckNewConnections() -> *mut c_void;
    fn NET_SendMessage(sock: *mut c_void, data: *mut sizebuf_t) -> c_int;
    fn NET_SendUnreliableMessage(sock: *mut c_void, data: *mut sizebuf_t) -> c_int;
    fn NET_SendToAll(data: *mut sizebuf_t, blocktime: c_int) -> c_int;
    fn NET_CanSendMessage(sock: *mut c_void) -> c_uint;
    fn SV_DropClient(crash: c_uint);
    fn Host_ClearMemory();
    fn Cvar_RegisterVariable(v: *mut CvarT);
    fn Cvar_Set(name: *const c_char, value: *const c_char);
    fn Cvar_SetValue(name: *const c_char, value: f32);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn Cmd_ExecuteString(text: *const c_char, src: c_int);
    fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
    fn Cmd_Argc() -> c_int;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn SV_LinkEdict(ent: *mut edict_t, touch_triggers: c_uint);
    fn atoi(s: *const c_char) -> c_int;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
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

/// `gibstorm [n]` — spawn a cloud of n SOLID_NOT bounce gibs spread around the
/// player. These are exactly the parallel-safe entities the sv_parallel hybrid
/// targets (no think, SOLID_NOT so no areanode mutation, spread out so the
/// classifier finds them island-disjoint), so it both stress-tests the live
/// parallel physics and lets you watch thousands of entities simulated at once.
unsafe extern "C" fn SV_GibStorm_f() {
    if sv.active == 0 {
        Con_Printf(c"gibstorm: no server running\n".as_ptr());
        return;
    }
    let count = if Cmd_Argc() > 1 { atoi(Cmd_Argv(1)) } else { 1500 };
    // `gibstorm n 1` tags the gibs with worldspawn's classname (a valid
    // string offset that always exists) so they count as QC entities — the
    // way to exercise the sv_debris rest-impact hook from a scripted
    // harness run, where no real combat produces QC gibs.
    let qc_tag = Cmd_Argc() > 2 && atoi(Cmd_Argv(2)) != 0;
    let model = SV_ModelIndex(c"progs/player.mdl".as_ptr()); // always precached
    let player = prog_to_edict(pr_edict_size); // edict index 1 (the local client)
    let center = (*player).v.origin;
    let mut seed: u32 = 0x1234_5678;
    let mut rnd = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5 // -0.5 ..= 0.5
    };
    let mut spawned = 0;
    for _ in 0..count.max(0) {
        if sv.num_edicts >= sv.max_edicts - 2 {
            break;
        }
        let e = crate::pr_edict_arena::ed_alloc();
        (*e).v.movetype = 10.0; // MOVETYPE_BOUNCE
        (*e).v.solid = 0.0; // SOLID_NOT — SV_LinkEdict skips the areanode insert
        if qc_tag {
            (*e).v.classname = (*sv.edicts).v.classname; // "worldspawn"
        }
        (*e).v.modelindex = model as f32;
        (*e).v.nextthink = 0.0; // no think -> island think_safe
        (*e).v.origin =
            [center[0] + rnd() * 3000.0, center[1] + rnd() * 3000.0, center[2] + rnd() * 1200.0];
        (*e).v.velocity = [rnd() * 600.0, rnd() * 600.0, rnd() * 400.0];
        SV_LinkEdict(e, 0);
        spawned += 1;
    }
    Con_Printf(
        c"gibstorm: spawned %i bounce gibs (num_edicts %i / %i)\n".as_ptr(),
        spawned,
        sv.num_edicts,
        sv.max_edicts,
    );
}

#[no_mangle]
pub unsafe extern "C" fn SV_Init() {
    Cmd_AddCommand(c"gibstorm".as_ptr(), Some(SV_GibStorm_f));
    Cvar_RegisterVariable(addr_of_mut!(sv_maxvelocity));
    Cvar_RegisterVariable(addr_of_mut!(sv_gravity));
    Cvar_RegisterVariable(addr_of_mut!(sv_friction));
    Cvar_RegisterVariable(addr_of_mut!(sv_edgefriction));
    Cvar_RegisterVariable(addr_of_mut!(sv_stopspeed));
    Cvar_RegisterVariable(addr_of_mut!(sv_maxspeed));
    Cvar_RegisterVariable(addr_of_mut!(sv_accelerate));
    Cvar_RegisterVariable(addr_of_mut!(sv_idealpitchscale));
    Cvar_RegisterVariable(addr_of_mut!(sv_aim));
    Cvar_RegisterVariable(addr_of_mut!(sv_nostep));
    Cvar_RegisterVariable(addr_of_mut!(sv_parallel));
    Cvar_RegisterVariable(addr_of_mut!(sv_statehash));
    Cvar_RegisterVariable(addr_of_mut!(sv_simframes));
    Cvar_RegisterVariable(addr_of_mut!(sv_debris));
    Cvar_RegisterVariable(addr_of_mut!(sv_simprof));

    for i in 0..MAX_MODELS {
        sprintf(addr_of_mut!(LOCALMODELS[i]) as *mut c_char, c"*%i".as_ptr(), i as c_int);
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_StartParticle(org: *const f32, dir: *const f32, color: c_int, count: c_int) {
    if sv.datagram.cursize > MAX_DATAGRAM - 16 {
        return;
    }
    let d = addr_of_mut!(sv.datagram);
    MSG_WriteByte(d, SVC_PARTICLE);
    MSG_WriteCoord(d, *org);
    MSG_WriteCoord(d, *org.add(1));
    MSG_WriteCoord(d, *org.add(2));
    for i in 0..3 {
        let mut v = (*dir.add(i) * 16.0) as c_int;
        if v > 127 {
            v = 127;
        } else if v < -128 {
            v = -128;
        }
        MSG_WriteChar(d, v);
    }
    MSG_WriteByte(d, count);
    MSG_WriteByte(d, color);
}

#[no_mangle]
pub unsafe extern "C" fn SV_StartSound(entity: *mut edict_t, mut channel: c_int, sample: *const c_char, volume: c_int, attenuation: f32) {
    if volume < 0 || volume > 255 {
        Sys_Error(c"SV_StartSound: volume = %i".as_ptr(), volume);
    }
    if attenuation < 0.0 || attenuation > 4.0 {
        Sys_Error(c"SV_StartSound: attenuation = %f".as_ptr(), attenuation as f64);
    }
    if channel < 0 || channel > 7 {
        Sys_Error(c"SV_StartSound: channel = %i".as_ptr(), channel);
    }
    if sv.datagram.cursize > MAX_DATAGRAM - 16 {
        return;
    }

    // find precache number for sound
    let mut sound_num = 1;
    while sound_num < MAX_SOUNDS && !sv.sound_precache[sound_num].is_null() {
        if strcmp(sample, sv.sound_precache[sound_num]) == 0 {
            break;
        }
        sound_num += 1;
    }
    if sound_num == MAX_SOUNDS || sv.sound_precache[sound_num].is_null() {
        Con_Printf(c"SV_StartSound: %s not precacheed\n".as_ptr(), sample);
        return;
    }

    let ent = NUM_FOR_EDICT(entity);
    channel = (ent << 3) | channel;

    let mut field_mask = 0;
    if volume != DEFAULT_SOUND_PACKET_VOLUME {
        field_mask |= SND_VOLUME;
    }
    if attenuation != DEFAULT_SOUND_PACKET_ATTENUATION {
        field_mask |= SND_ATTENUATION;
    }

    let d = addr_of_mut!(sv.datagram);
    MSG_WriteByte(d, SVC_SOUND);
    MSG_WriteByte(d, field_mask);
    if field_mask & SND_VOLUME != 0 {
        MSG_WriteByte(d, volume);
    }
    if field_mask & SND_ATTENUATION != 0 {
        MSG_WriteByte(d, (attenuation * 64.0) as c_int);
    }
    MSG_WriteShort(d, channel);
    MSG_WriteByte(d, sound_num as c_int);
    for i in 0..3 {
        MSG_WriteCoord(d, (*entity).v.origin[i] + 0.5 * ((*entity).v.mins[i] + (*entity).v.maxs[i]));
    }
}

unsafe fn sv_send_serverinfo(client: *mut client_t) {
    let m = addr_of_mut!((*client).message);
    let mut message = [0 as c_char; 2048];
    let mb = message.as_mut_ptr();

    MSG_WriteByte(m, SVC_PRINT);
    sprintf(mb, c"%c\nVERSION %4.2f SERVER (%i CRC)".as_ptr(), 2, VERSION, pr_crc as c_int);
    MSG_WriteString(m, mb);

    MSG_WriteByte(m, SVC_SERVERINFO);
    MSG_WriteLong(m, PROTOCOL_VERSION);
    MSG_WriteByte(m, svs.maxclients);

    if coop.value == 0.0 && deathmatch.value != 0.0 {
        MSG_WriteByte(m, GAME_DEATHMATCH);
    } else {
        MSG_WriteByte(m, GAME_COOP);
    }

    sprintf(mb, PR_GetString((*sv.edicts).v.message));
    MSG_WriteString(m, mb);

    let mut i = 1;
    while !sv.model_precache[i].is_null() {
        MSG_WriteString(m, sv.model_precache[i]);
        i += 1;
    }
    MSG_WriteByte(m, 0);

    let mut i = 1;
    while !sv.sound_precache[i].is_null() {
        MSG_WriteString(m, sv.sound_precache[i]);
        i += 1;
    }
    MSG_WriteByte(m, 0);

    MSG_WriteByte(m, SVC_CDTRACK);
    MSG_WriteByte(m, (*sv.edicts).v.sounds as c_int);
    MSG_WriteByte(m, (*sv.edicts).v.sounds as c_int);

    MSG_WriteByte(m, SVC_SETVIEW);
    MSG_WriteShort(m, NUM_FOR_EDICT((*client).edict));

    MSG_WriteByte(m, SVC_SIGNONNUM);
    MSG_WriteByte(m, 1);

    (*client).sendsignon = 1;
    (*client).spawned = 0;
}

unsafe fn sv_connect_client(clientnum: c_int) {
    let client = svs.clients.offset(clientnum as isize);
    Con_DPrintf(c"Client %s connected\n".as_ptr(), c"".as_ptr());

    let edictnum = clientnum + 1;
    let ent = EDICT_NUM(edictnum);
    let netconnection = (*client).netconnection;

    let mut spawn_parms = [0f32; NUM_SPAWN_PARMS];
    if sv.loadgame != 0 {
        spawn_parms = (*client).spawn_parms;
    }
    core::ptr::write_bytes(client, 0, 1);
    (*client).netconnection = netconnection;

    strcpy((*client).name.as_mut_ptr(), c"unconnected".as_ptr());
    (*client).active = 1;
    (*client).spawned = 0;
    (*client).edict = ent;
    (*client).message.data = (*client).msgbuf.as_mut_ptr();
    (*client).message.maxsize = core::mem::size_of_val(&(*client).msgbuf) as c_int;
    (*client).message.allowoverflow = 1;
    (*client).privileged = 0;

    if sv.loadgame != 0 {
        (*client).spawn_parms = spawn_parms;
    } else {
        PR_ExecuteProgram((*pr_global_struct).SetNewParms);
        let parm1 = addr_of_mut!((*pr_global_struct).parm1);
        for i in 0..NUM_SPAWN_PARMS {
            (*client).spawn_parms[i] = *parm1.add(i);
        }
    }

    sv_send_serverinfo(client);
}

#[no_mangle]
pub unsafe extern "C" fn SV_CheckForNewClients() {
    loop {
        let ret = NET_CheckNewConnections();
        if ret.is_null() {
            break;
        }
        let mut i = 0;
        while i < svs.maxclients {
            if (*svs.clients.offset(i as isize)).active == 0 {
                break;
            }
            i += 1;
        }
        if i == svs.maxclients {
            Sys_Error(c"Host_CheckForNewClients: no free clients".as_ptr());
        }
        (*svs.clients.offset(i as isize)).netconnection = ret as *mut crate::ffi::qsocket_s;
        sv_connect_client(i);
        net_activeconnections += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_ClearDatagram() {
    SZ_Clear(addr_of_mut!(sv.datagram));
}

unsafe fn sv_add_to_fat_pvs(org: *const f32, mut node: *mut mnode_t) {
    loop {
        if (*node).contents < 0 {
            if (*node).contents != CONTENTS_SOLID {
                let pvs = Mod_LeafPVS(node as *mut crate::ffi::mleaf_t, sv.worldmodel);
                for i in 0..FATBYTES as isize {
                    FATPVS[i as usize] |= *pvs.offset(i);
                }
            }
            return;
        }
        let plane = (*node).plane;
        let d = (*plane).normal[0] * *org
            + (*plane).normal[1] * *org.add(1)
            + (*plane).normal[2] * *org.add(2)
            - (*plane).dist;
        if d > 8.0 {
            node = (*node).children[0];
        } else if d < -8.0 {
            node = (*node).children[1];
        } else {
            sv_add_to_fat_pvs(org, (*node).children[0]);
            node = (*node).children[1];
        }
    }
}

unsafe fn sv_fat_pvs(org: *const f32) -> *mut u8 {
    FATBYTES = ((*sv.worldmodel).numleafs + 31) >> 3;
    core::ptr::write_bytes(addr_of_mut!(FATPVS) as *mut u8, 0, FATBYTES as usize);
    sv_add_to_fat_pvs(org, (*sv.worldmodel).nodes);
    addr_of_mut!(FATPVS) as *mut u8
}

unsafe fn sv_write_entities_to_client(clent: *mut edict_t, msg: *mut sizebuf_t) {
    let mut org = [0f32; 3];
    for i in 0..3 {
        org[i] = (*clent).v.origin[i] + (*clent).v.view_ofs[i];
    }
    let pvs = sv_fat_pvs(org.as_ptr());

    let mut ent = next_edict(sv.edicts);
    let mut e = 1;
    while e < sv.num_edicts {
        'cont: {
            if ent != clent {
                if (*ent).v.modelindex == 0.0 || *PR_GetString((*ent).v.model) == 0 {
                    break 'cont;
                }
                let mut i = 0;
                while i < (*ent).num_leafs {
                    let ln = (*ent).leafnums[i as usize] as c_int;
                    if *pvs.offset((ln >> 3) as isize) & (1 << (ln & 7)) != 0 {
                        break;
                    }
                    i += 1;
                }
                if i == (*ent).num_leafs {
                    break 'cont; // not visible
                }
            }

            if (*msg).maxsize - (*msg).cursize < 16 {
                Con_Printf(c"packet overflow\n".as_ptr());
                return;
            }

            let mut bits = 0;
            for i in 0..3 {
                let miss = (*ent).v.origin[i] - (*ent).baseline.origin[i];
                if miss < -0.1 || miss > 0.1 {
                    bits |= U_ORIGIN1 << i;
                }
            }
            if (*ent).v.angles[0] != (*ent).baseline.angles[0] {
                bits |= U_ANGLE1;
            }
            if (*ent).v.angles[1] != (*ent).baseline.angles[1] {
                bits |= U_ANGLE2;
            }
            if (*ent).v.angles[2] != (*ent).baseline.angles[2] {
                bits |= U_ANGLE3;
            }
            if (*ent).v.movetype == MOVETYPE_STEP {
                bits |= U_NOLERP;
            }
            if (*ent).baseline.colormap != (*ent).v.colormap as c_int {
                bits |= U_COLORMAP;
            }
            if (*ent).baseline.skin != (*ent).v.skin as c_int {
                bits |= U_SKIN;
            }
            if (*ent).baseline.frame != (*ent).v.frame as c_int {
                bits |= U_FRAME;
            }
            if (*ent).baseline.effects != (*ent).v.effects as c_int {
                bits |= U_EFFECTS;
            }
            if (*ent).baseline.modelindex != (*ent).v.modelindex as c_int {
                bits |= U_MODEL;
            }
            if e >= 256 {
                bits |= U_LONGENTITY;
            }
            if bits >= 256 {
                bits |= U_MOREBITS;
            }

            MSG_WriteByte(msg, bits | U_SIGNAL);
            if bits & U_MOREBITS != 0 {
                MSG_WriteByte(msg, bits >> 8);
            }
            if bits & U_LONGENTITY != 0 {
                MSG_WriteShort(msg, e);
            } else {
                MSG_WriteByte(msg, e);
            }
            if bits & U_MODEL != 0 {
                MSG_WriteByte(msg, (*ent).v.modelindex as c_int);
            }
            if bits & U_FRAME != 0 {
                MSG_WriteByte(msg, (*ent).v.frame as c_int);
            }
            if bits & U_COLORMAP != 0 {
                MSG_WriteByte(msg, (*ent).v.colormap as c_int);
            }
            if bits & U_SKIN != 0 {
                MSG_WriteByte(msg, (*ent).v.skin as c_int);
            }
            if bits & U_EFFECTS != 0 {
                MSG_WriteByte(msg, (*ent).v.effects as c_int);
            }
            if bits & U_ORIGIN1 != 0 {
                MSG_WriteCoord(msg, (*ent).v.origin[0]);
            }
            if bits & U_ANGLE1 != 0 {
                MSG_WriteAngle(msg, (*ent).v.angles[0]);
            }
            if bits & (U_ORIGIN1 << 1) != 0 {
                MSG_WriteCoord(msg, (*ent).v.origin[1]);
            }
            if bits & U_ANGLE2 != 0 {
                MSG_WriteAngle(msg, (*ent).v.angles[1]);
            }
            if bits & (U_ORIGIN1 << 2) != 0 {
                MSG_WriteCoord(msg, (*ent).v.origin[2]);
            }
            if bits & U_ANGLE3 != 0 {
                MSG_WriteAngle(msg, (*ent).v.angles[2]);
            }
        }
        e += 1;
        ent = next_edict(ent);
    }
}

unsafe fn sv_cleanup_ents() {
    let mut ent = next_edict(sv.edicts);
    let mut e = 1;
    while e < sv.num_edicts {
        (*ent).v.effects = ((*ent).v.effects as c_int & !EF_MUZZLEFLASH) as f32;
        e += 1;
        ent = next_edict(ent);
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_WriteClientdataToMessage(ent: *mut edict_t, msg: *mut sizebuf_t) {
    if (*ent).v.dmg_take != 0.0 || (*ent).v.dmg_save != 0.0 {
        let other = prog_to_edict((*ent).v.dmg_inflictor);
        MSG_WriteByte(msg, SVC_DAMAGE);
        MSG_WriteByte(msg, (*ent).v.dmg_save as c_int);
        MSG_WriteByte(msg, (*ent).v.dmg_take as c_int);
        for i in 0..3 {
            MSG_WriteCoord(msg, (*other).v.origin[i] + 0.5 * ((*other).v.mins[i] + (*other).v.maxs[i]));
        }
        (*ent).v.dmg_take = 0.0;
        (*ent).v.dmg_save = 0.0;
    }

    SV_SetIdealPitch();

    if (*ent).v.fixangle != 0.0 {
        MSG_WriteByte(msg, SVC_SETANGLE);
        for i in 0..3 {
            MSG_WriteAngle(msg, (*ent).v.angles[i]);
        }
        (*ent).v.fixangle = 0.0;
    }

    let mut bits = 0;
    if (*ent).v.view_ofs[2] != DEFAULT_VIEWHEIGHT {
        bits |= SU_VIEWHEIGHT;
    }
    if (*ent).v.idealpitch != 0.0 {
        bits |= SU_IDEALPITCH;
    }

    let val = GetEdictFieldValue(ent, c"items2".as_ptr());
    let items = if !val.is_null() {
        (*ent).v.items as c_int | (((*val)._float as c_int) << 23)
    } else {
        (*ent).v.items as c_int | (((*pr_global_struct).serverflags as c_int) << 28)
    };

    bits |= SU_ITEMS;
    if (*ent).v.flags as c_int & FL_ONGROUND != 0 {
        bits |= SU_ONGROUND;
    }
    if (*ent).v.waterlevel >= 2.0 {
        bits |= SU_INWATER;
    }
    for i in 0..3 {
        if (*ent).v.punchangle[i] != 0.0 {
            bits |= SU_PUNCH1 << i;
        }
        if (*ent).v.velocity[i] != 0.0 {
            bits |= SU_VELOCITY1 << i;
        }
    }
    if (*ent).v.weaponframe != 0.0 {
        bits |= SU_WEAPONFRAME;
    }
    if (*ent).v.armorvalue != 0.0 {
        bits |= SU_ARMOR;
    }
    bits |= SU_WEAPON;

    MSG_WriteByte(msg, SVC_CLIENTDATA);
    MSG_WriteShort(msg, bits);

    if bits & SU_VIEWHEIGHT != 0 {
        MSG_WriteChar(msg, (*ent).v.view_ofs[2] as c_int);
    }
    if bits & SU_IDEALPITCH != 0 {
        MSG_WriteChar(msg, (*ent).v.idealpitch as c_int);
    }
    for i in 0..3 {
        if bits & (SU_PUNCH1 << i) != 0 {
            MSG_WriteChar(msg, (*ent).v.punchangle[i] as c_int);
        }
        if bits & (SU_VELOCITY1 << i) != 0 {
            MSG_WriteChar(msg, ((*ent).v.velocity[i] / 16.0) as c_int);
        }
    }
    MSG_WriteLong(msg, items);
    if bits & SU_WEAPONFRAME != 0 {
        MSG_WriteByte(msg, (*ent).v.weaponframe as c_int);
    }
    if bits & SU_ARMOR != 0 {
        MSG_WriteByte(msg, (*ent).v.armorvalue as c_int);
    }
    if bits & SU_WEAPON != 0 {
        MSG_WriteByte(msg, SV_ModelIndex(PR_GetString((*ent).v.weaponmodel)));
    }
    MSG_WriteShort(msg, (*ent).v.health as c_int);
    MSG_WriteByte(msg, (*ent).v.currentammo as c_int);
    MSG_WriteByte(msg, (*ent).v.ammo_shells as c_int);
    MSG_WriteByte(msg, (*ent).v.ammo_nails as c_int);
    MSG_WriteByte(msg, (*ent).v.ammo_rockets as c_int);
    MSG_WriteByte(msg, (*ent).v.ammo_cells as c_int);

    if standard_quake != 0 {
        MSG_WriteByte(msg, (*ent).v.weapon as c_int);
    } else {
        for i in 0..32 {
            if (*ent).v.weapon as c_int & (1 << i) != 0 {
                MSG_WriteByte(msg, i);
                break;
            }
        }
    }
}

unsafe fn sv_send_client_datagram(client: *mut client_t) -> c_int {
    let mut buf = [0u8; MAX_DATAGRAM as usize];
    let mut msg: sizebuf_t = core::mem::zeroed();
    msg.data = buf.as_mut_ptr();
    msg.maxsize = MAX_DATAGRAM;
    msg.cursize = 0;

    MSG_WriteByte(&mut msg, SVC_TIME);
    MSG_WriteFloat(&mut msg, sv.time as f32);

    SV_WriteClientdataToMessage((*client).edict, &mut msg);
    sv_write_entities_to_client((*client).edict, &mut msg);

    if msg.cursize + sv.datagram.cursize < msg.maxsize {
        SZ_Write(&mut msg, sv.datagram.data as *const c_void, sv.datagram.cursize);
    }

    if NET_SendUnreliableMessage((*client).netconnection as *mut c_void, &mut msg) == -1 {
        SV_DropClient(1);
        return 0;
    }
    1
}

unsafe fn sv_update_to_reliable_messages() {
    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        if (*host_client).old_frags != (*(*host_client).edict).v.frags as c_int {
            let mut j = 0;
            while j < svs.maxclients {
                let client = svs.clients.offset(j as isize);
                if (*client).active != 0 {
                    let m = addr_of_mut!((*client).message);
                    MSG_WriteByte(m, SVC_UPDATEFRAGS);
                    MSG_WriteByte(m, i);
                    MSG_WriteShort(m, (*(*host_client).edict).v.frags as c_int);
                }
                j += 1;
            }
            (*host_client).old_frags = (*(*host_client).edict).v.frags as c_int;
        }
        i += 1;
        host_client = host_client.add(1);
    }

    let mut j = 0;
    while j < svs.maxclients {
        let client = svs.clients.offset(j as isize);
        if (*client).active != 0 {
            SZ_Write(addr_of_mut!((*client).message), sv.reliable_datagram.data as *const c_void, sv.reliable_datagram.cursize);
        }
        j += 1;
    }
    SZ_Clear(addr_of_mut!(sv.reliable_datagram));
}

unsafe fn sv_send_nop(client: *mut client_t) {
    let mut buf = [0u8; 4];
    let mut msg: sizebuf_t = core::mem::zeroed();
    msg.data = buf.as_mut_ptr();
    msg.maxsize = 4;
    msg.cursize = 0;
    MSG_WriteChar(&mut msg, SVC_NOP);
    if NET_SendUnreliableMessage((*client).netconnection as *mut c_void, &mut msg) == -1 {
        SV_DropClient(1);
    }
    (*client).last_message = realtime;
}

#[no_mangle]
pub unsafe extern "C" fn SV_SendClientMessages() {
    sv_update_to_reliable_messages();

    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        'cont: {
            if (*host_client).active == 0 {
                break 'cont;
            }
            if (*host_client).spawned != 0 {
                if sv_send_client_datagram(host_client) == 0 {
                    break 'cont;
                }
            } else if (*host_client).sendsignon == 0 {
                if realtime - (*host_client).last_message > 5.0 {
                    sv_send_nop(host_client);
                }
                break 'cont;
            }

            if (*host_client).message.overflowed != 0 {
                SV_DropClient(1);
                (*host_client).message.overflowed = 0;
                break 'cont;
            }

            if (*host_client).message.cursize != 0 || (*host_client).dropasap != 0 {
                if NET_CanSendMessage((*host_client).netconnection as *mut c_void) == 0 {
                    break 'cont;
                }
                if (*host_client).dropasap != 0 {
                    SV_DropClient(0);
                } else {
                    if NET_SendMessage((*host_client).netconnection as *mut c_void, addr_of_mut!((*host_client).message)) == -1 {
                        SV_DropClient(1);
                    }
                    SZ_Clear(addr_of_mut!((*host_client).message));
                    (*host_client).last_message = realtime;
                    (*host_client).sendsignon = 0;
                }
            }
        }
        i += 1;
        host_client = host_client.add(1);
    }

    sv_cleanup_ents();
}

#[no_mangle]
pub unsafe extern "C" fn SV_ModelIndex(name: *const c_char) -> c_int {
    if name.is_null() || *name == 0 {
        return 0;
    }
    let mut i = 0;
    while i < MAX_MODELS && !sv.model_precache[i].is_null() {
        if strcmp(sv.model_precache[i], name) == 0 {
            return i as c_int;
        }
        i += 1;
    }
    if i == MAX_MODELS || sv.model_precache[i].is_null() {
        Sys_Error(c"SV_ModelIndex: model %s not precached".as_ptr(), name);
    }
    i as c_int
}

unsafe fn sv_create_baseline() {
    for entnum in 0..sv.num_edicts {
        let svent = EDICT_NUM(entnum);
        if (*svent).free != 0 {
            continue;
        }
        if entnum > svs.maxclients && (*svent).v.modelindex == 0.0 {
            continue;
        }

        (*svent).baseline.origin = (*svent).v.origin;
        (*svent).baseline.angles = (*svent).v.angles;
        (*svent).baseline.frame = (*svent).v.frame as c_int;
        (*svent).baseline.skin = (*svent).v.skin as c_int;
        if entnum > 0 && entnum <= svs.maxclients {
            (*svent).baseline.colormap = entnum;
            (*svent).baseline.modelindex = SV_ModelIndex(c"progs/player.mdl".as_ptr());
        } else {
            (*svent).baseline.colormap = 0;
            if (*svent).v.model != 0 && (*svent).v.model < MAX_EDICTS * 256 {
                (*svent).baseline.modelindex = SV_ModelIndex(PR_GetString((*svent).v.model));
            } else {
                (*svent).baseline.modelindex = 0;
            }
        }

        let sig = addr_of_mut!(sv.signon);
        MSG_WriteByte(sig, SVC_SPAWNBASELINE);
        MSG_WriteShort(sig, entnum);
        MSG_WriteByte(sig, (*svent).baseline.modelindex);
        MSG_WriteByte(sig, (*svent).baseline.frame);
        MSG_WriteByte(sig, (*svent).baseline.colormap);
        MSG_WriteByte(sig, (*svent).baseline.skin);
        for i in 0..3 {
            MSG_WriteCoord(sig, (*svent).baseline.origin[i]);
            MSG_WriteAngle(sig, (*svent).baseline.angles[i]);
        }
    }
}

unsafe fn sv_send_reconnect() {
    let mut data = [0 as c_char; 128];
    let mut msg: sizebuf_t = core::mem::zeroed();
    msg.data = data.as_mut_ptr() as *mut u8;
    msg.cursize = 0;
    msg.maxsize = 128;
    MSG_WriteChar(&mut msg, SVC_STUFFTEXT);
    MSG_WriteString(&mut msg, c"reconnect\n".as_ptr());
    NET_SendToAll(&mut msg, 5);
    if cls.state != CA_DEDICATED {
        Cmd_ExecuteString(c"reconnect\n".as_ptr(), SRC_COMMAND);
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_SaveSpawnparms() {
    svs.serverflags = (*pr_global_struct).serverflags as c_int;
    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        if (*host_client).active != 0 {
            (*pr_global_struct).self_ = edict_to_prog((*host_client).edict);
            PR_ExecuteProgram((*pr_global_struct).SetChangeParms);
            let parm1 = addr_of_mut!((*pr_global_struct).parm1);
            for j in 0..NUM_SPAWN_PARMS {
                (*host_client).spawn_parms[j] = *parm1.add(j);
            }
        }
        i += 1;
        host_client = host_client.add(1);
    }
}

#[no_mangle]
pub unsafe extern "C" fn SV_SpawnServer(server: *mut c_char) {
    if hostname.string.is_null() || *hostname.string == 0 {
        Cvar_Set(c"hostname".as_ptr(), c"UNNAMED".as_ptr());
    }
    scr_centertime_off = 0.0;

    Con_DPrintf(c"SpawnServer: %s\n".as_ptr(), server);
    svs.changelevel_issued = 0;

    if sv.active != 0 {
        sv_send_reconnect();
    }

    if coop.value != 0.0 {
        Cvar_SetValue(c"deathmatch".as_ptr(), 0.0);
    }
    current_skill = (skill.value + 0.5) as c_int;
    if current_skill < 0 {
        current_skill = 0;
    }
    if current_skill > 3 {
        current_skill = 3;
    }
    Cvar_SetValue(c"skill".as_ptr(), current_skill as f32);

    Host_ClearMemory();
    core::ptr::write_bytes(addr_of_mut!(sv), 0, 1);
    strcpy(addr_of_mut!(sv.name) as *mut c_char, server);

    PR_LoadProgs();

    sv.max_edicts = MAX_EDICTS;
    // The edict arena is now Rust-owned (a Vec in pr_edict_arena) rather than
    // Hunk-allocated: same 16-aligned, zeroed bytes, but its lifetime is Rust's.
    sv.edicts = crate::pr_edict_arena::alloc_arena(sv.max_edicts, pr_edict_size);

    sv.datagram.maxsize = 4096; // sizeof datagram_buf
    sv.datagram.cursize = 0;
    sv.datagram.data = addr_of_mut!(sv.datagram_buf) as *mut u8;
    sv.reliable_datagram.maxsize = 4096; // sizeof reliable_datagram_buf
    sv.reliable_datagram.cursize = 0;
    sv.reliable_datagram.data = addr_of_mut!(sv.reliable_datagram_buf) as *mut u8;
    sv.signon.maxsize = 8192; // sizeof signon_buf
    sv.signon.cursize = 0;
    sv.signon.data = addr_of_mut!(sv.signon_buf) as *mut u8;

    sv.num_edicts = svs.maxclients + 1;
    for i in 0..svs.maxclients {
        let ent = EDICT_NUM(i + 1);
        (*svs.clients.offset(i as isize)).edict = ent;
    }

    sv.state = SS_LOADING;
    sv.paused = 0;
    sv.time = 1.0;

    strcpy(addr_of_mut!(sv.name) as *mut c_char, server);
    let modelname = addr_of_mut!(sv.modelname) as *mut c_char;
    sprintf(modelname, c"maps/%s.bsp".as_ptr(), server);
    sv.worldmodel = Mod_ForName(modelname, 0);
    if sv.worldmodel.is_null() {
        Con_Printf(c"Couldn't spawn server %s\n".as_ptr(), modelname);
        sv.active = 0;
        return;
    }
    sv.models[1] = sv.worldmodel;

    SV_ClearWorld();

    sv.sound_precache[0] = pr_strings;
    sv.model_precache[0] = pr_strings;
    sv.model_precache[1] = modelname;
    for i in 1..(*sv.worldmodel).numsubmodels {
        let lm = addr_of_mut!(LOCALMODELS[i as usize]) as *mut c_char;
        sv.model_precache[(1 + i) as usize] = lm;
        sv.models[(i + 1) as usize] = Mod_ForName(lm, 0);
    }

    let ent = EDICT_NUM(0);
    core::ptr::write_bytes(addr_of_mut!((*ent).v) as *mut u8, 0, ((*progs).entityfields * 4) as usize);
    (*ent).free = 0;
    (*ent).v.model = PR_SetEngineString((*sv.worldmodel).name.as_ptr());
    (*ent).v.modelindex = 1.0;
    (*ent).v.solid = SOLID_BSP;
    (*ent).v.movetype = MOVETYPE_PUSH;

    if coop.value != 0.0 {
        (*pr_global_struct).coop = coop.value;
    } else {
        (*pr_global_struct).deathmatch = deathmatch.value;
    }

    (*pr_global_struct).mapname = PR_SetEngineString(addr_of_mut!(sv.name) as *const c_char);
    (*pr_global_struct).serverflags = svs.serverflags as f32;

    PR_ResetNewStrings();
    ED_LoadFromFile((*sv.worldmodel).entities);

    sv.active = 1;
    sv.state = 1; // ss_active

    host_frametime = 0.1;
    SV_Physics();
    SV_Physics();

    sv_create_baseline();

    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        if (*host_client).active != 0 {
            sv_send_serverinfo(host_client);
        }
        i += 1;
        host_client = host_client.add(1);
    }

    Con_DPrintf(c"Server spawned.\n".as_ptr());
}
