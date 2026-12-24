//! Port of host_cmd.c — the console command handlers: server transitions
//! (map/changelevel/restart/connect), the load/save game text I/O, player
//! commands (god/noclip/fly/name/color/kill/say/tell/kick/give/pause), the
//! signon protocol (prespawn/spawn/begin), the viewthing debug tools, the demo
//! loop controls, and Host_InitCommands.
//!
//! This is console-command glue: heavy variadic-printf FFI (Con_Printf /
//! SV_ClientPrintf / Sys_Printf / fprintf / fscanf / sprintf), savegame stdio
//! text I/O whose format must stay byte-identical for .sav compatibility, and
//! ~60 extern symbols into the C engine + the other Rust modules. Owns the
//! `current_skill` and `noclip_anglehack` globals. Engine-gated.
//!
//! Stays C (a small host_cmd.c subset): Host_Version_f (uses the C __TIME__/
//! __DATE__ macros) and Host_MetalQuakeInfo_f (reads the Apple-layer
//! MetalQuakeSettings); Host_InitCommands references both via extern. QUAKE2 and
//! IDGODS paths are not compiled.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{
    aliashdr_t, client_state_t, client_static_t, client_t, edict_t, eval_t, globalvars_t,
    maliasframedesc_t, model_s, server_static_t, server_t,
};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::{addr_of, addr_of_mut};

type FILE = c_void;
type Xcommand = Option<unsafe extern "C" fn()>;
type PrintFn = unsafe extern "C" fn(*const c_char, ...);

const VERSION: f64 = 1.09;
const SAVEGAME_VERSION: c_int = 5;
const SAVEGAME_COMMENT_LENGTH: usize = 39;
const NUM_PING_TIMES: usize = 16;
const NUM_SPAWN_PARMS: usize = 16;
const MAX_LIGHTSTYLES: usize = 64;
const MAX_QPATH: usize = 64;
const MAX_MODELS: usize = 256; // cl.model_precache[]
const MAX_OSPATH: usize = 1024;
const MAX_DEMOS: c_int = 8;
const MAX_DEMONAME: usize = 16;
const STRSIZE: usize = 32768;

const SRC_COMMAND: c_int = 1;
const KEY_GAME: c_int = 0;
const KEY_CONSOLE: c_int = 1;
const CA_DEDICATED: c_uint = 0;
const CA_CONNECTED: c_uint = 2;

const FL_GODMODE: c_int = 64;
const FL_NOTARGET: c_int = 128;
const MOVETYPE_WALK: f32 = 3.0;
const MOVETYPE_FLY: f32 = 5.0;
const MOVETYPE_NOCLIP: f32 = 8.0;

const STAT_TOTALSECRETS: c_int = 11;
const STAT_TOTALMONSTERS: c_int = 12;
const STAT_SECRETS: c_int = 13;
const STAT_MONSTERS: c_int = 14;

const IT_SHOTGUN: c_int = 1;
const IT_GRENADE_LAUNCHER: c_int = 16;
const IT_LIGHTNING: c_int = 64;
const HIT_PROXIMITY_GUN: c_int = 1 << 16;
const HIT_MJOLNIR: c_int = 1 << 7;
const HIT_LASER_CANNON: c_int = 1 << 23;

const SVC_TIME: c_int = 7;
const SVC_UPDATESTAT: c_int = 3;
const SVC_SETANGLE: c_int = 10;
const SVC_LIGHTSTYLE: c_int = 12;
const SVC_UPDATENAME: c_int = 13;
const SVC_UPDATEFRAGS: c_int = 14;
const SVC_UPDATECOLORS: c_int = 17;
const SVC_SETPAUSE: c_int = 24;
const SVC_SIGNONNUM: c_int = 25;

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

// globals owned here (were C globals in host_cmd.c)
#[no_mangle]
pub static mut current_skill: c_int = 0;
#[no_mangle]
pub static mut noclip_anglehack: c_uint = 0;

extern "C" {
    // server / client / VM state
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut cl: client_state_t;
    static mut cls: client_static_t;
    static mut host_client: *mut client_t;
    static mut sv_player: *mut edict_t;
    static mut pr_global_struct: *mut globalvars_t;
    static progs: *mut crate::ffi::dprograms_t;
    static mut cmd_source: c_int;
    static mut key_dest: c_int;

    // misc engine globals
    static mut net_time: f64;
    static mut net_activeconnections: c_int;
    static tcpipAvailable: c_uint;
    static ipxAvailable: c_uint;
    static my_tcpip_address: [c_char; 64];
    static my_ipx_address: [c_char; 64];
    static hipnotic: c_uint;
    static rogue: c_uint;
    static com_gamedir: [c_char; MAX_OSPATH];
    static mut com_token: [c_char; 1024];

    // cvars (owned elsewhere; read .value/.string via CvarT)
    static pausable: CvarT;
    static teamplay: CvarT;
    static hostname: CvarT;
    static cl_name: CvarT;
    static cl_color: CvarT;

    // host_cmd.c subset that stays C
    fn Host_Version_f();
    fn Host_MetalQuakeInfo_f();

    // engine services (stay C)
    fn M_Menu_Quit_f();
    fn CL_Disconnect();
    fn CL_Disconnect_f();
    fn CL_EstablishConnection(host: *const c_char);
    fn CL_StopPlayback();
    fn CL_NextDemo();
    fn Host_ShutdownServer(crash: c_uint);
    fn SCR_BeginLoadingPlaque();
    fn SCR_EndLoadingPlaque();
    fn Sys_Quit();
    fn Sys_FloatTime() -> f64;
    fn SV_DropClient(crash: c_uint);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Sys_Printf(fmt: *const c_char, ...);
    fn Sys_Error(fmt: *const c_char, ...);
    fn SV_ClientPrintf(fmt: *const c_char, ...);
    fn SV_BroadcastPrintf(fmt: *const c_char, ...);

    // Rust core (other modules)
    fn Cmd_Argc() -> c_int;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_Args() -> *mut c_char;
    fn Cmd_AddCommand(name: *const c_char, function: Xcommand);
    fn Cmd_ForwardToServer();
    fn Cmd_ExecuteString(text: *const c_char, src: c_int);
    fn Cbuf_AddText(text: *const c_char);
    fn Cvar_VariableString(name: *const c_char) -> *mut c_char;
    fn Cvar_Set(name: *const c_char, value: *const c_char);
    fn Cvar_SetValue(name: *const c_char, value: f32);
    fn COM_Parse(data: *mut c_char) -> *mut c_char;
    fn COM_DefaultExtension(path: *mut c_char, extension: *const c_char);
    fn Q_strlen(s: *const c_char) -> c_int;
    fn Q_strcpy(dest: *mut c_char, src: *const c_char);
    fn Q_strcat(dest: *mut c_char, src: *const c_char);
    fn Q_strcmp(s1: *const c_char, s2: *const c_char) -> c_int;
    fn Q_strcasecmp(s1: *const c_char, s2: *const c_char) -> c_int;
    fn Q_atof(s: *const c_char) -> f32;
    fn Hunk_Alloc(size: c_int) -> *mut c_void;
    fn EDICT_NUM(n: c_int) -> *mut edict_t;
    fn NUM_FOR_EDICT(e: *mut edict_t) -> c_int;
    fn PR_ExecuteProgram(fnum: c_int);
    fn PR_GetString(num: c_int) -> *mut c_char;
    fn PR_SetEngineString(s: *const c_char) -> c_int;
    fn GetEdictFieldValue(ent: *mut edict_t, field: *const c_char) -> *mut eval_t;
    fn ED_Write(f: *mut FILE, ed: *mut edict_t);
    fn ED_WriteGlobals(f: *mut FILE);
    fn ED_ParseGlobals(data: *mut c_char);
    fn ED_ParseEdict(data: *mut c_char, ent: *mut edict_t) -> *mut c_char;
    fn SV_SpawnServer(server: *const c_char);
    fn SV_SaveSpawnparms();
    fn SV_LinkEdict(ent: *mut edict_t, touch_triggers: c_uint);
    fn SV_WriteClientdataToMessage(ent: *mut edict_t, msg: *mut crate::ffi::sizebuf_t);
    fn Mod_ForName(name: *const c_char, crash: c_uint) -> *mut model_s;
    fn Mod_Extradata(m: *mut model_s) -> *mut c_void;
    fn Mod_Print();
    fn MSG_WriteByte(b: *mut crate::ffi::sizebuf_t, c: c_int);
    fn MSG_WriteShort(b: *mut crate::ffi::sizebuf_t, c: c_int);
    fn MSG_WriteLong(b: *mut crate::ffi::sizebuf_t, c: c_int);
    fn MSG_WriteFloat(b: *mut crate::ffi::sizebuf_t, f: f32);
    fn MSG_WriteAngle(b: *mut crate::ffi::sizebuf_t, f: f32);
    fn MSG_WriteString(b: *mut crate::ffi::sizebuf_t, s: *const c_char);
    fn SZ_Clear(b: *mut crate::ffi::sizebuf_t);
    fn SZ_Write(b: *mut crate::ffi::sizebuf_t, data: *const c_void, length: c_int);

    // libc
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut FILE;
    fn fclose(f: *mut FILE) -> c_int;
    fn fprintf(f: *mut FILE, fmt: *const c_char, ...) -> c_int;
    fn fscanf(f: *mut FILE, fmt: *const c_char, ...) -> c_int;
    fn fgetc(f: *mut FILE) -> c_int;
    fn feof(f: *mut FILE) -> c_int;
    fn fflush(f: *mut FILE) -> c_int;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn Q_strncpy(dst: *mut c_char, src: *const c_char, count: c_int);
    fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn strstr(haystack: *const c_char, needle: *const c_char) -> *mut c_char;
    fn strlen(s: *const c_char) -> usize;
    fn atoi(s: *const c_char) -> c_int;
    fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void;
}

#[inline]
unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
    (e as isize - sv.edicts as isize) as c_int
}

// ===========================================================================

#[no_mangle]
pub unsafe extern "C" fn Host_Quit_f() {
    if key_dest != KEY_CONSOLE && cls.state != CA_DEDICATED {
        M_Menu_Quit_f();
        return;
    }
    CL_Disconnect();
    Host_ShutdownServer(0);
    Sys_Quit();
}

#[no_mangle]
pub unsafe extern "C" fn Host_Status_f() {
    let mut hours: c_int;

    let print: PrintFn = if cmd_source == SRC_COMMAND {
        if sv.active == 0 {
            Cmd_ForwardToServer();
            return;
        }
        Con_Printf as PrintFn
    } else {
        SV_ClientPrintf as PrintFn
    };

    print(c"host:    %s\n".as_ptr(), Cvar_VariableString(c"hostname".as_ptr()));
    print(c"version: %4.2f\n".as_ptr(), VERSION);
    if tcpipAvailable != 0 {
        print(c"tcp/ip:  %s\n".as_ptr(), addr_of!(my_tcpip_address) as *const c_char);
    }
    if ipxAvailable != 0 {
        print(c"ipx:     %s\n".as_ptr(), addr_of!(my_ipx_address) as *const c_char);
    }
    print(c"map:     %s\n".as_ptr(), addr_of!(sv.name) as *const c_char);
    print(c"players: %i active (%i max)\n\n".as_ptr(), net_activeconnections, svs.maxclients);
    let mut j = 0;
    while j < svs.maxclients {
        let client = svs.clients.offset(j as isize);
        if (*client).active == 0 {
            j += 1;
            continue;
        }
        let mut seconds = (net_time - (*(*client).netconnection).connecttime) as c_int;
        let minutes = seconds / 60;
        if minutes != 0 {
            seconds -= minutes * 60;
            hours = minutes / 60;
        } else {
            hours = 0;
        }
        let minutes = if minutes != 0 && hours != 0 { minutes - hours * 60 } else { minutes };
        print(
            c"#%-2u %-16.16s  %3i  %2i:%02i:%02i\n".as_ptr(),
            j + 1,
            (*client).name.as_ptr(),
            (*(*client).edict).v.frags as c_int,
            hours,
            minutes,
            seconds,
        );
        print(c"   %s\n".as_ptr(), (*(*client).netconnection).address.as_ptr());
        j += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_God_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }
    (*sv_player).v.flags = (((*sv_player).v.flags as c_int) ^ FL_GODMODE) as f32;
    if ((*sv_player).v.flags as c_int) & FL_GODMODE == 0 {
        SV_ClientPrintf(c"godmode OFF\n".as_ptr());
    } else {
        SV_ClientPrintf(c"godmode ON\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Notarget_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }
    (*sv_player).v.flags = (((*sv_player).v.flags as c_int) ^ FL_NOTARGET) as f32;
    if ((*sv_player).v.flags as c_int) & FL_NOTARGET == 0 {
        SV_ClientPrintf(c"notarget OFF\n".as_ptr());
    } else {
        SV_ClientPrintf(c"notarget ON\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Noclip_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }
    if (*sv_player).v.movetype != MOVETYPE_NOCLIP {
        noclip_anglehack = 1;
        (*sv_player).v.movetype = MOVETYPE_NOCLIP;
        SV_ClientPrintf(c"noclip ON\n".as_ptr());
    } else {
        noclip_anglehack = 0;
        (*sv_player).v.movetype = MOVETYPE_WALK;
        SV_ClientPrintf(c"noclip OFF\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Fly_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }
    if (*sv_player).v.movetype != MOVETYPE_FLY {
        (*sv_player).v.movetype = MOVETYPE_FLY;
        SV_ClientPrintf(c"flymode ON\n".as_ptr());
    } else {
        (*sv_player).v.movetype = MOVETYPE_WALK;
        SV_ClientPrintf(c"flymode OFF\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Ping_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    SV_ClientPrintf(c"Client ping times:\n".as_ptr());
    let mut i = 0;
    while i < svs.maxclients {
        let client = svs.clients.offset(i as isize);
        if (*client).active == 0 {
            i += 1;
            continue;
        }
        let mut total: f32 = 0.0;
        for j in 0..NUM_PING_TIMES {
            total += (*client).ping_times[j];
        }
        total /= NUM_PING_TIMES as f32;
        SV_ClientPrintf(c"%4i %s\n".as_ptr(), (total * 1000.0f32) as c_int, (*client).name.as_ptr());
        i += 1;
    }
}

// ---- SERVER TRANSITIONS ----

#[no_mangle]
pub unsafe extern "C" fn Host_Map_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }

    cls.demonum = -1; // stop demo loop in case this fails

    CL_Disconnect();
    Host_ShutdownServer(0);

    key_dest = KEY_GAME; // remove console or menu
    SCR_BeginLoadingPlaque();

    cls.mapstring[0] = 0;
    let mapstring = addr_of_mut!(cls.mapstring) as *mut c_char;
    for i in 0..Cmd_Argc() {
        strcat(mapstring, Cmd_Argv(i));
        strcat(mapstring, c" ".as_ptr());
    }
    strcat(mapstring, c"\n".as_ptr());

    svs.serverflags = 0; // haven't completed an episode yet
    let mut name: [c_char; MAX_QPATH] = [0; MAX_QPATH];
    // D-CMD-1 (audit fix): C strcpy'd the argument (<= 2047 bytes; remote via
    // svc_stufftext) into name[MAX_QPATH=64]. Q_strncpy writes <= 64 bytes.
    // See DEVIATIONS.md.
    Q_strncpy(name.as_mut_ptr(), Cmd_Argv(1), 63);
    SV_SpawnServer(name.as_ptr());
    if sv.active == 0 {
        SCR_EndLoadingPlaque();
        return;
    }

    if cls.state != CA_DEDICATED {
        strcpy(addr_of_mut!(cls.spawnparms) as *mut c_char, c"".as_ptr());

        let mut i = 2;
        while i < Cmd_Argc() {
            strcat(addr_of_mut!(cls.spawnparms) as *mut c_char, Cmd_Argv(i));
            strcat(addr_of_mut!(cls.spawnparms) as *mut c_char, c" ".as_ptr());
            i += 1;
        }

        Cmd_ExecuteString(c"connect local".as_ptr(), SRC_COMMAND);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Changelevel_f() {
    if Cmd_Argc() != 2 {
        Con_Printf(c"changelevel <levelname> : continue game on a new level\n".as_ptr());
        return;
    }
    if sv.active == 0 || cls.demoplayback != 0 {
        Con_Printf(c"Only the server may changelevel\n".as_ptr());
        return;
    }
    SV_SaveSpawnparms();
    let mut level: [c_char; MAX_QPATH] = [0; MAX_QPATH];
    // D-CMD-1 (audit fix): clamped copy as in Host_Map_f. See DEVIATIONS.md.
    Q_strncpy(level.as_mut_ptr(), Cmd_Argv(1), 63);
    SV_SpawnServer(level.as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn Host_Restart_f() {
    if cls.demoplayback != 0 || sv.active == 0 {
        return;
    }
    if cmd_source != SRC_COMMAND {
        return;
    }
    let mut mapname: [c_char; MAX_QPATH] = [0; MAX_QPATH];
    strcpy(mapname.as_mut_ptr(), addr_of!(sv.name) as *const c_char); // must copy out, gets cleared in spawnserver
    SV_SpawnServer(mapname.as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn Host_Reconnect_f() {
    SCR_BeginLoadingPlaque();
    cls.signon = 0; // need new connection messages
}

#[no_mangle]
pub unsafe extern "C" fn Host_Connect_f() {
    let mut name: [c_char; MAX_QPATH] = [0; MAX_QPATH];

    cls.demonum = -1; // stop demo loop in case this fails
    if cls.demoplayback != 0 {
        CL_StopPlayback();
        CL_Disconnect();
    }
    // D-CMD-1 (audit fix): C strcpy'd the argument (<= 2047 bytes; reachable
    // remotely via svc_stufftext -> SRC_COMMAND) into name[MAX_QPATH=64] —
    // ~940B of stack smash on `connect <~1000B>`. Q_strncpy writes <= 64
    // bytes. See DEVIATIONS.md.
    Q_strncpy(name.as_mut_ptr(), Cmd_Argv(1), 63);
    CL_EstablishConnection(name.as_ptr());
    Host_Reconnect_f();
}

// ---- LOAD / SAVE GAME ----

#[no_mangle]
pub unsafe extern "C" fn Host_SavegameComment(text: *mut c_char) {
    let mut kills: [c_char; 20] = [0; 20];

    for i in 0..SAVEGAME_COMMENT_LENGTH {
        *text.add(i) = b' ' as c_char;
    }
    memcpy(
        text as *mut c_void,
        addr_of!(cl.levelname) as *const c_void,
        strlen(addr_of!(cl.levelname) as *const c_char),
    );
    sprintf(
        kills.as_mut_ptr(),
        c"kills:%3i/%3i".as_ptr(),
        cl.stats[STAT_MONSTERS as usize],
        cl.stats[STAT_TOTALMONSTERS as usize],
    );
    memcpy(text.add(22) as *mut c_void, kills.as_ptr() as *const c_void, strlen(kills.as_ptr()));
    // convert space to _ to make stdio happy
    for i in 0..SAVEGAME_COMMENT_LENGTH {
        if *text.add(i) == b' ' as c_char {
            *text.add(i) = b'_' as c_char;
        }
    }
    *text.add(SAVEGAME_COMMENT_LENGTH) = 0;
}

#[no_mangle]
pub unsafe extern "C" fn Host_Savegame_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }
    if sv.active == 0 {
        Con_Printf(c"Not playing a local game.\n".as_ptr());
        return;
    }
    if cl.intermission != 0 {
        Con_Printf(c"Can't save in intermission.\n".as_ptr());
        return;
    }
    if svs.maxclients != 1 {
        Con_Printf(c"Can't save multiplayer games.\n".as_ptr());
        return;
    }
    if Cmd_Argc() != 2 {
        Con_Printf(c"save <savename> : save a game\n".as_ptr());
        return;
    }
    if !strstr(Cmd_Argv(1), c"..".as_ptr()).is_null() {
        Con_Printf(c"Relative pathnames are not allowed.\n".as_ptr());
        return;
    }
    for i in 0..svs.maxclients {
        let cl_i = svs.clients.offset(i as isize);
        if (*cl_i).active != 0 && (*(*cl_i).edict).v.health <= 0.0 {
            Con_Printf(c"Can't savegame with a dead player\n".as_ptr());
            return;
        }
    }

    let mut name: [c_char; 256] = [0; 256];
    sprintf(name.as_mut_ptr(), c"%s/%s".as_ptr(), addr_of!(com_gamedir) as *const c_char, Cmd_Argv(1));
    COM_DefaultExtension(name.as_mut_ptr(), c".sav".as_ptr());

    Con_Printf(c"Saving game to %s...\n".as_ptr(), name.as_ptr());
    let f = fopen(name.as_ptr(), c"w".as_ptr());
    if f.is_null() {
        Con_Printf(c"ERROR: couldn't open.\n".as_ptr());
        return;
    }

    fprintf(f, c"%i\n".as_ptr(), SAVEGAME_VERSION);
    let mut comment: [c_char; SAVEGAME_COMMENT_LENGTH + 1] = [0; SAVEGAME_COMMENT_LENGTH + 1];
    Host_SavegameComment(comment.as_mut_ptr());
    fprintf(f, c"%s\n".as_ptr(), comment.as_ptr());
    for i in 0..NUM_SPAWN_PARMS {
        fprintf(f, c"%f\n".as_ptr(), (*svs.clients).spawn_parms[i] as f64);
    }
    fprintf(f, c"%d\n".as_ptr(), current_skill);
    fprintf(f, c"%s\n".as_ptr(), addr_of!(sv.name) as *const c_char);
    fprintf(f, c"%f\n".as_ptr(), sv.time);

    // write the light styles
    for i in 0..MAX_LIGHTSTYLES {
        if !sv.lightstyles[i].is_null() {
            fprintf(f, c"%s\n".as_ptr(), sv.lightstyles[i]);
        } else {
            fprintf(f, c"m\n".as_ptr());
        }
    }

    ED_WriteGlobals(f);
    for i in 0..sv.num_edicts {
        ED_Write(f, EDICT_NUM(i));
        fflush(f);
    }
    fclose(f);
    Con_Printf(c"done.\n".as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn Host_Loadgame_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }
    if Cmd_Argc() != 2 {
        Con_Printf(c"load <savename> : load a game\n".as_ptr());
        return;
    }

    cls.demonum = -1; // stop demo loop in case this fails

    let mut name: [c_char; MAX_OSPATH] = [0; MAX_OSPATH];
    sprintf(name.as_mut_ptr(), c"%s/%s".as_ptr(), addr_of!(com_gamedir) as *const c_char, Cmd_Argv(1));
    COM_DefaultExtension(name.as_mut_ptr(), c".sav".as_ptr());

    Con_Printf(c"Loading game from %s...\n".as_ptr(), name.as_ptr());
    let f = fopen(name.as_ptr(), c"r".as_ptr());
    if f.is_null() {
        SCR_EndLoadingPlaque();
        Con_Printf(c"ERROR: couldn't open.\n".as_ptr());
        return;
    }

    let mut version: c_int = 0;
    fscanf(f, c"%i\n".as_ptr(), addr_of_mut!(version));
    if version != SAVEGAME_VERSION {
        SCR_EndLoadingPlaque();
        fclose(f);
        Con_Printf(c"Savegame is version %i, not %i\n".as_ptr(), version, SAVEGAME_VERSION);
        return;
    }
    let mut str_buf: [c_char; STRSIZE] = [0; STRSIZE];
    fscanf(f, c"%s\n".as_ptr(), str_buf.as_mut_ptr());
    let mut spawn_parms: [f32; NUM_SPAWN_PARMS] = [0.0; NUM_SPAWN_PARMS];
    for i in 0..NUM_SPAWN_PARMS {
        fscanf(f, c"%f\n".as_ptr(), addr_of_mut!(spawn_parms[i]));
    }
    // this silliness is so we can load 1.06 save files, which have float skill
    let mut tfloat: f32 = 0.0;
    fscanf(f, c"%f\n".as_ptr(), addr_of_mut!(tfloat));
    current_skill = (tfloat + 0.1) as c_int;
    Cvar_SetValue(c"skill".as_ptr(), current_skill as f32);

    let mut mapname: [c_char; MAX_QPATH] = [0; MAX_QPATH];
    fscanf(f, c"%s\n".as_ptr(), mapname.as_mut_ptr());
    let mut time: f32 = 0.0;
    fscanf(f, c"%f\n".as_ptr(), addr_of_mut!(time));

    CL_Disconnect_f();

    SV_SpawnServer(mapname.as_ptr());
    if sv.active == 0 {
        fclose(f);
        SCR_EndLoadingPlaque();
        Con_Printf(c"Couldn't load map\n".as_ptr());
        return;
    }
    sv.paused = 1; // pause until all clients connect
    sv.loadgame = 1;

    // load the light styles
    for i in 0..MAX_LIGHTSTYLES {
        fscanf(f, c"%s\n".as_ptr(), str_buf.as_mut_ptr());
        sv.lightstyles[i] = Hunk_Alloc(strlen(str_buf.as_ptr()) as c_int + 1) as *mut c_char;
        strcpy(sv.lightstyles[i], str_buf.as_ptr());
    }

    // load the edicts out of the savegame file
    let mut entnum: c_int = -1; // -1 is the globals
    while feof(f) == 0 {
        let mut i: c_int = 0;
        while (i as usize) < STRSIZE - 1 {
            let r = fgetc(f);
            if r == -1 || r == 0 {
                break;
            }
            str_buf[i as usize] = r as c_char;
            if r == b'}' as c_int {
                i += 1;
                break;
            }
            i += 1;
        }
        if i as usize == STRSIZE - 1 {
            Sys_Error(c"Loadgame buffer overflow".as_ptr());
        }
        str_buf[i as usize] = 0;
        let start = COM_Parse(str_buf.as_mut_ptr());
        if com_token[0] == 0 {
            break; // end of file
        }
        if strcmp(addr_of!(com_token) as *const c_char, c"{".as_ptr()) != 0 {
            Sys_Error(c"First token isn't a brace".as_ptr());
        }

        if entnum == -1 {
            // parse the global vars
            ED_ParseGlobals(start);
        } else {
            // parse an edict
            let ent = EDICT_NUM(entnum);
            memset(addr_of_mut!((*ent).v) as *mut c_void, 0, ((*progs).entityfields * 4) as usize);
            (*ent).free = 0;
            ED_ParseEdict(start, ent);

            // link it into the bsp tree
            if (*ent).free == 0 {
                SV_LinkEdict(ent, 0);
            }
        }

        entnum += 1;
    }

    sv.num_edicts = entnum;
    sv.time = time as f64;

    fclose(f);

    for i in 0..NUM_SPAWN_PARMS {
        (*svs.clients).spawn_parms[i] = spawn_parms[i];
    }

    if cls.state != CA_DEDICATED {
        CL_EstablishConnection(c"local".as_ptr());
        Host_Reconnect_f();
    }
}

// ===========================================================================

#[no_mangle]
pub unsafe extern "C" fn Host_Name_f() {
    if Cmd_Argc() == 1 {
        Con_Printf(c"\"name\" is \"%s\"\n".as_ptr(), cl_name.string);
        return;
    }
    let newName = if Cmd_Argc() == 2 { Cmd_Argv(1) } else { Cmd_Args() };
    *newName.add(15) = 0;

    if cmd_source == SRC_COMMAND {
        if Q_strcmp(cl_name.string, newName) == 0 {
            return;
        }
        Cvar_Set(c"_cl_name".as_ptr(), newName);
        if cls.state == CA_CONNECTED {
            Cmd_ForwardToServer();
        }
        return;
    }

    if (*host_client).name[0] != 0 && strcmp((*host_client).name.as_ptr(), c"unconnected".as_ptr()) != 0
    {
        if Q_strcmp((*host_client).name.as_ptr(), newName) != 0 {
            Con_Printf(c"%s renamed to %s\n".as_ptr(), (*host_client).name.as_ptr(), newName);
        }
    }
    Q_strcpy((*host_client).name.as_mut_ptr(), newName);
    (*(*host_client).edict).v.netname = PR_SetEngineString((*host_client).name.as_ptr());

    // send notification to all clients
    MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), SVC_UPDATENAME);
    MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), host_client.offset_from(svs.clients) as c_int);
    MSG_WriteString(addr_of_mut!(sv.reliable_datagram), (*host_client).name.as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn Host_DumpCvars_f() {
    let mut count = 0;
    let mut v = CVAR_VARS;
    while !v.is_null() {
        Con_Printf(c"%-24s %s\n".as_ptr(), (*v).name, (*v).string);
        count += 1;
        v = (*v).next;
    }
    Con_Printf(c"(%d cvars)\n".as_ptr(), count);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Say(teamonly: c_uint) {
    let mut fromServer = false;
    let mut teamonly = teamonly;

    if cmd_source == SRC_COMMAND {
        if cls.state == CA_DEDICATED {
            fromServer = true;
            teamonly = 0;
        } else {
            Cmd_ForwardToServer();
            return;
        }
    }

    if Cmd_Argc() < 2 {
        return;
    }

    let save = host_client;

    let mut p = Cmd_Args();
    // remove quotes if present
    if *p == b'"' as c_char {
        p = p.add(1);
        *p.offset(Q_strlen(p) as isize - 1) = 0;
    }

    // turn on color set 1
    let mut text: [c_char; 64] = [0; 64];
    if !fromServer {
        sprintf(text.as_mut_ptr(), c"%c%s: ".as_ptr(), 1 as c_int, (*save).name.as_ptr());
    } else {
        sprintf(text.as_mut_ptr(), c"%c<%s> ".as_ptr(), 1 as c_int, hostname.string);
    }

    let j = 64 - 2 - Q_strlen(text.as_ptr()); // -2 for /n and null terminator
    if Q_strlen(p) > j {
        *p.offset(j as isize) = 0;
    }

    strcat(text.as_mut_ptr(), p);
    strcat(text.as_mut_ptr(), c"\n".as_ptr());

    let mut i = 0;
    while i < svs.maxclients {
        let client = svs.clients.offset(i as isize);
        if (*client).active == 0 || (*client).spawned == 0 {
            i += 1;
            continue;
        }
        if teamplay.value != 0.0
            && teamonly != 0
            && (*(*client).edict).v.team != (*(*save).edict).v.team
        {
            i += 1;
            continue;
        }
        host_client = client;
        SV_ClientPrintf(c"%s".as_ptr(), text.as_ptr());
        i += 1;
    }
    host_client = save;

    Sys_Printf(c"%s".as_ptr(), text.as_ptr().add(1));
}

#[no_mangle]
pub unsafe extern "C" fn Host_Say_f() {
    Host_Say(0);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Say_Team_f() {
    Host_Say(1);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Tell_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if Cmd_Argc() < 3 {
        return;
    }

    let mut text: [c_char; 64] = [0; 64];
    Q_strcpy(text.as_mut_ptr(), (*host_client).name.as_ptr());
    Q_strcat(text.as_mut_ptr(), c": ".as_ptr());

    let mut p = Cmd_Args();
    // remove quotes if present
    if *p == b'"' as c_char {
        p = p.add(1);
        *p.offset(Q_strlen(p) as isize - 1) = 0;
    }

    // check length & truncate if necessary
    let j = 64 - 2 - Q_strlen(text.as_ptr()); // -2 for /n and null terminator
    if Q_strlen(p) > j {
        *p.offset(j as isize) = 0;
    }

    strcat(text.as_mut_ptr(), p);
    strcat(text.as_mut_ptr(), c"\n".as_ptr());

    let save = host_client;
    let mut i = 0;
    while i < svs.maxclients {
        let client = svs.clients.offset(i as isize);
        if (*client).active == 0 || (*client).spawned == 0 {
            i += 1;
            continue;
        }
        if Q_strcasecmp((*client).name.as_ptr(), Cmd_Argv(1)) != 0 {
            i += 1;
            continue;
        }
        host_client = client;
        SV_ClientPrintf(c"%s".as_ptr(), text.as_ptr());
        break;
    }
    host_client = save;
}

#[no_mangle]
pub unsafe extern "C" fn Host_Color_f() {
    if Cmd_Argc() == 1 {
        Con_Printf(
            c"\"color\" is \"%i %i\"\n".as_ptr(),
            (cl_color.value as c_int) >> 4,
            (cl_color.value as c_int) & 0x0f,
        );
        Con_Printf(c"color <0-13> [0-13]\n".as_ptr());
        return;
    }

    let (mut top, mut bottom);
    if Cmd_Argc() == 2 {
        top = atoi(Cmd_Argv(1));
        bottom = top;
    } else {
        top = atoi(Cmd_Argv(1));
        bottom = atoi(Cmd_Argv(2));
    }

    top &= 15;
    if top > 13 {
        top = 13;
    }
    bottom &= 15;
    if bottom > 13 {
        bottom = 13;
    }

    let playercolor = top * 16 + bottom;

    if cmd_source == SRC_COMMAND {
        Cvar_SetValue(c"_cl_color".as_ptr(), playercolor as f32);
        if cls.state == CA_CONNECTED {
            Cmd_ForwardToServer();
        }
        return;
    }

    (*host_client).colors = playercolor;
    (*(*host_client).edict).v.team = (bottom + 1) as f32;

    // send notification to all clients
    MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), SVC_UPDATECOLORS);
    MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), host_client.offset_from(svs.clients) as c_int);
    MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), (*host_client).colors);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Kill_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*sv_player).v.health <= 0.0 {
        SV_ClientPrintf(c"Can't suicide -- allready dead!\n".as_ptr());
        return;
    }
    (*pr_global_struct).time = sv.time as f32;
    (*pr_global_struct).self_ = edict_to_prog(sv_player);
    PR_ExecuteProgram((*pr_global_struct).ClientKill);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Pause_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if pausable.value == 0.0 {
        SV_ClientPrintf(c"Pause not allowed.\n".as_ptr());
    } else {
        sv.paused ^= 1;

        if sv.paused != 0 {
            SV_BroadcastPrintf(c"%s paused the game\n".as_ptr(), PR_GetString((*sv_player).v.netname));
        } else {
            SV_BroadcastPrintf(
                c"%s unpaused the game\n".as_ptr(),
                PR_GetString((*sv_player).v.netname),
            );
        }

        // send notification to all clients
        MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), SVC_SETPAUSE);
        MSG_WriteByte(addr_of_mut!(sv.reliable_datagram), sv.paused as c_int);
    }
}

// ===========================================================================

#[no_mangle]
pub unsafe extern "C" fn Host_PreSpawn_f() {
    if cmd_source == SRC_COMMAND {
        Con_Printf(c"prespawn is not valid from the console\n".as_ptr());
        return;
    }
    if (*host_client).spawned != 0 {
        Con_Printf(c"prespawn not valid -- allready spawned\n".as_ptr());
        return;
    }

    SZ_Write(
        addr_of_mut!((*host_client).message),
        sv.signon.data as *const c_void,
        sv.signon.cursize,
    );
    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_SIGNONNUM);
    MSG_WriteByte(addr_of_mut!((*host_client).message), 2);
    (*host_client).sendsignon = 1;
}

#[no_mangle]
pub unsafe extern "C" fn Host_Spawn_f() {
    if cmd_source == SRC_COMMAND {
        Con_Printf(c"spawn is not valid from the console\n".as_ptr());
        return;
    }
    if (*host_client).spawned != 0 {
        Con_Printf(c"Spawn not valid -- allready spawned\n".as_ptr());
        return;
    }

    // run the entrance script
    if sv.loadgame != 0 {
        // loaded games are fully inited allready; if this is the last client to
        // be connected, unpause
        sv.paused = 0;
    } else {
        // set up the edict
        let ent = (*host_client).edict;

        memset(addr_of_mut!((*ent).v) as *mut c_void, 0, ((*progs).entityfields * 4) as usize);
        (*ent).v.colormap = NUM_FOR_EDICT(ent) as f32;
        (*ent).v.team = (((*host_client).colors & 15) + 1) as f32;
        (*ent).v.netname = PR_SetEngineString((*host_client).name.as_ptr());

        // copy spawn parms out of the client_t
        let parm1 = addr_of_mut!((*pr_global_struct).parm1);
        for i in 0..NUM_SPAWN_PARMS {
            *parm1.offset(i as isize) = (*host_client).spawn_parms[i];
        }

        // call the spawn function
        (*pr_global_struct).time = sv.time as f32;
        (*pr_global_struct).self_ = edict_to_prog(sv_player);
        PR_ExecuteProgram((*pr_global_struct).ClientConnect);

        if Sys_FloatTime() - (*(*host_client).netconnection).connecttime <= sv.time {
            Sys_Printf(c"%s entered the game\n".as_ptr(), (*host_client).name.as_ptr());
        }

        PR_ExecuteProgram((*pr_global_struct).PutClientInServer);
    }

    // send all current names, colors, and frag counts
    SZ_Clear(addr_of_mut!((*host_client).message));

    // send time of update
    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_TIME);
    MSG_WriteFloat(addr_of_mut!((*host_client).message), sv.time as f32);

    let mut i = 0;
    while i < svs.maxclients {
        let client = svs.clients.offset(i as isize);
        MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATENAME);
        MSG_WriteByte(addr_of_mut!((*host_client).message), i);
        MSG_WriteString(addr_of_mut!((*host_client).message), (*client).name.as_ptr());
        MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATEFRAGS);
        MSG_WriteByte(addr_of_mut!((*host_client).message), i);
        MSG_WriteShort(addr_of_mut!((*host_client).message), (*client).old_frags);
        MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATECOLORS);
        MSG_WriteByte(addr_of_mut!((*host_client).message), i);
        MSG_WriteByte(addr_of_mut!((*host_client).message), (*client).colors);
        i += 1;
    }

    // send all current light styles
    for i in 0..MAX_LIGHTSTYLES {
        MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_LIGHTSTYLE);
        MSG_WriteByte(addr_of_mut!((*host_client).message), i as c_char as c_int);
        MSG_WriteString(addr_of_mut!((*host_client).message), sv.lightstyles[i]);
    }

    // send some stats
    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATESTAT);
    MSG_WriteByte(addr_of_mut!((*host_client).message), STAT_TOTALSECRETS);
    MSG_WriteLong(addr_of_mut!((*host_client).message), (*pr_global_struct).total_secrets as c_int);

    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATESTAT);
    MSG_WriteByte(addr_of_mut!((*host_client).message), STAT_TOTALMONSTERS);
    MSG_WriteLong(addr_of_mut!((*host_client).message), (*pr_global_struct).total_monsters as c_int);

    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATESTAT);
    MSG_WriteByte(addr_of_mut!((*host_client).message), STAT_SECRETS);
    MSG_WriteLong(addr_of_mut!((*host_client).message), (*pr_global_struct).found_secrets as c_int);

    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_UPDATESTAT);
    MSG_WriteByte(addr_of_mut!((*host_client).message), STAT_MONSTERS);
    MSG_WriteLong(addr_of_mut!((*host_client).message), (*pr_global_struct).killed_monsters as c_int);

    // send a fixangle (never send a roll angle, see C comment)
    let ent = EDICT_NUM(1 + host_client.offset_from(svs.clients) as c_int);
    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_SETANGLE);
    for i in 0..2 {
        MSG_WriteAngle(addr_of_mut!((*host_client).message), (*ent).v.angles[i]);
    }
    MSG_WriteAngle(addr_of_mut!((*host_client).message), 0.0);

    SV_WriteClientdataToMessage(sv_player, addr_of_mut!((*host_client).message));

    MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_SIGNONNUM);
    MSG_WriteByte(addr_of_mut!((*host_client).message), 3);
    (*host_client).sendsignon = 1;
}

#[no_mangle]
pub unsafe extern "C" fn Host_Begin_f() {
    if cmd_source == SRC_COMMAND {
        Con_Printf(c"begin is not valid from the console\n".as_ptr());
        return;
    }
    (*host_client).spawned = 1;
}

// ===========================================================================

#[no_mangle]
pub unsafe extern "C" fn Host_Kick_f() {
    let who: *const c_char;
    let mut message: *mut c_char = core::ptr::null_mut();
    let mut byNumber = false;

    if cmd_source == SRC_COMMAND {
        if sv.active == 0 {
            Cmd_ForwardToServer();
            return;
        }
    } else if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }

    let save = host_client;

    let mut i;
    if Cmd_Argc() > 2 && Q_strcmp(Cmd_Argv(1), c"#".as_ptr()) == 0 {
        i = (Q_atof(Cmd_Argv(2)) - 1.0) as c_int;
        if i < 0 || i >= svs.maxclients {
            return;
        }
        if (*svs.clients.offset(i as isize)).active == 0 {
            return;
        }
        host_client = svs.clients.offset(i as isize);
        byNumber = true;
    } else {
        i = 0;
        host_client = svs.clients;
        while i < svs.maxclients {
            if (*host_client).active != 0
                && Q_strcasecmp((*host_client).name.as_ptr(), Cmd_Argv(1)) == 0
            {
                break;
            }
            i += 1;
            host_client = svs.clients.offset(i as isize);
        }
    }

    if i < svs.maxclients {
        if cmd_source == SRC_COMMAND {
            if cls.state == CA_DEDICATED {
                who = c"Console".as_ptr();
            } else {
                who = cl_name.string;
            }
        } else {
            who = (*save).name.as_ptr();
        }

        // can't kick yourself!
        if host_client == save {
            return;
        }

        if Cmd_Argc() > 2 {
            message = COM_Parse(Cmd_Args());
            if byNumber {
                message = message.add(1); // skip the #
                while *message == b' ' as c_char {
                    // skip white space
                    message = message.add(1);
                }
                message = message.offset(Q_strlen(Cmd_Argv(2)) as isize); // skip the number
            }
            while *message != 0 && *message == b' ' as c_char {
                message = message.add(1);
            }
        }
        if !message.is_null() {
            SV_ClientPrintf(c"Kicked by %s: %s\n".as_ptr(), who, message);
        } else {
            SV_ClientPrintf(c"Kicked by %s\n".as_ptr(), who);
        }
        SV_DropClient(0);
    }

    host_client = save;
}

// ---- DEBUGGING TOOLS ----

#[no_mangle]
pub unsafe extern "C" fn Host_Give_f() {
    if cmd_source == SRC_COMMAND {
        Cmd_ForwardToServer();
        return;
    }
    if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
        return;
    }

    let t = Cmd_Argv(1);
    let v = atoi(Cmd_Argv(2));
    let t0 = *t as u8;

    match t0 {
        b'0'..=b'9' => {
            // MED 01/04/97 added hipnotic give stuff
            if hipnotic != 0 {
                if t0 == b'6' {
                    if *t.add(1) == b'a' as c_char {
                        (*sv_player).v.items =
                            (((*sv_player).v.items as c_int) | HIT_PROXIMITY_GUN) as f32;
                    } else {
                        (*sv_player).v.items =
                            (((*sv_player).v.items as c_int) | IT_GRENADE_LAUNCHER) as f32;
                    }
                } else if t0 == b'9' {
                    (*sv_player).v.items = (((*sv_player).v.items as c_int) | HIT_LASER_CANNON) as f32;
                } else if t0 == b'0' {
                    (*sv_player).v.items = (((*sv_player).v.items as c_int) | HIT_MJOLNIR) as f32;
                } else if t0 >= b'2' {
                    (*sv_player).v.items = (((*sv_player).v.items as c_int)
                        | (IT_SHOTGUN << (t0 as c_int - b'2' as c_int)))
                        as f32;
                }
            } else if t0 >= b'2' {
                (*sv_player).v.items =
                    (((*sv_player).v.items as c_int) | (IT_SHOTGUN << (t0 as c_int - b'2' as c_int))) as f32;
            }
        }
        b's' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_shells1".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                }
            }
            (*sv_player).v.ammo_shells = v as f32;
        }
        b'n' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_nails1".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon <= IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_nails = v as f32;
                    }
                }
            } else {
                (*sv_player).v.ammo_nails = v as f32;
            }
        }
        b'l' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_lava_nails".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon > IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_nails = v as f32;
                    }
                }
            }
        }
        b'r' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_rockets1".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon <= IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_rockets = v as f32;
                    }
                }
            } else {
                (*sv_player).v.ammo_rockets = v as f32;
            }
        }
        b'm' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_multi_rockets".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon > IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_rockets = v as f32;
                    }
                }
            }
        }
        b'h' => {
            (*sv_player).v.health = v as f32;
        }
        b'c' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_cells1".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon <= IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_cells = v as f32;
                    }
                }
            } else {
                (*sv_player).v.ammo_cells = v as f32;
            }
        }
        b'p' => {
            if rogue != 0 {
                let val = GetEdictFieldValue(sv_player, c"ammo_plasma".as_ptr());
                if !val.is_null() {
                    (*val)._float = v as f32;
                    if (*sv_player).v.weapon > IT_LIGHTNING as f32 {
                        (*sv_player).v.ammo_cells = v as f32;
                    }
                }
            }
        }
        _ => {}
    }
}

unsafe fn FindViewthing() -> *mut edict_t {
    for i in 0..sv.num_edicts {
        let e = EDICT_NUM(i);
        if strcmp(PR_GetString((*e).v.classname), c"viewthing".as_ptr()) == 0 {
            return e;
        }
    }
    Con_Printf(c"No viewthing on map\n".as_ptr());
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn Host_Viewmodel_f() {
    let e = FindViewthing();
    if e.is_null() {
        return;
    }
    let m = Mod_ForName(Cmd_Argv(1), 0);
    if m.is_null() {
        Con_Printf(c"Can't load %s\n".as_ptr(), Cmd_Argv(1));
        return;
    }
    (*e).v.frame = 0.0;
    // The viewthing's modelindex is a QuakeC-writable float; C wild-wrote
    // through an out-of-range index (silent adjacent-memory store). Don't
    // abort: ignore the store, the dev command just does nothing.
    let idx = (*e).v.modelindex as c_int;
    if idx >= 0 && (idx as usize) < MAX_MODELS {
        cl.model_precache[idx as usize] = m;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Viewframe_f() {
    let e = FindViewthing();
    if e.is_null() {
        return;
    }
    // QuakeC-writable modelindex: C read garbage adjacent memory for an
    // out-of-range index (benign over-read). Don't abort: bail out instead.
    let idx = (*e).v.modelindex as c_int;
    if idx < 0 || idx as usize >= MAX_MODELS {
        return;
    }
    let m = cl.model_precache[idx as usize];

    let mut f = atoi(Cmd_Argv(1));
    if f >= (*m).numframes {
        f = (*m).numframes - 1;
    }
    (*e).v.frame = f as f32;
}

unsafe fn PrintFrameName(m: *mut model_s, frame: c_int) {
    let hdr = Mod_Extradata(m) as *mut aliashdr_t;
    if hdr.is_null() {
        return;
    }
    let pframedesc = (addr_of_mut!((*hdr).frames) as *mut maliasframedesc_t).offset(frame as isize);
    Con_Printf(c"frame %i: %s\n".as_ptr(), frame, (*pframedesc).name.as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn Host_Viewnext_f() {
    let e = FindViewthing();
    if e.is_null() {
        return;
    }
    // QuakeC-writable modelindex: C read garbage adjacent memory for an
    // out-of-range index (benign over-read). Don't abort: bail out instead.
    let idx = (*e).v.modelindex as c_int;
    if idx < 0 || idx as usize >= MAX_MODELS {
        return;
    }
    let m = cl.model_precache[idx as usize];

    (*e).v.frame = (*e).v.frame + 1.0;
    if (*e).v.frame >= (*m).numframes as f32 {
        (*e).v.frame = ((*m).numframes - 1) as f32;
    }
    PrintFrameName(m, (*e).v.frame as c_int);
}

#[no_mangle]
pub unsafe extern "C" fn Host_Viewprev_f() {
    let e = FindViewthing();
    if e.is_null() {
        return;
    }
    // QuakeC-writable modelindex: C read garbage adjacent memory for an
    // out-of-range index (benign over-read). Don't abort: bail out instead.
    let idx = (*e).v.modelindex as c_int;
    if idx < 0 || idx as usize >= MAX_MODELS {
        return;
    }
    let m = cl.model_precache[idx as usize];

    (*e).v.frame = (*e).v.frame - 1.0;
    if (*e).v.frame < 0.0 {
        (*e).v.frame = 0.0;
    }
    PrintFrameName(m, (*e).v.frame as c_int);
}

// ---- DEMO LOOP CONTROL ----

#[no_mangle]
pub unsafe extern "C" fn Host_Startdemos_f() {
    if cls.state == CA_DEDICATED {
        if sv.active == 0 {
            Cbuf_AddText(c"map start\n".as_ptr());
        }
        return;
    }

    let mut c = Cmd_Argc() - 1;
    if c > MAX_DEMOS {
        Con_Printf(c"Max %i demos in demoloop\n".as_ptr(), MAX_DEMOS);
        c = MAX_DEMOS;
    }
    Con_Printf(c"%i demo(s) in loop\n".as_ptr(), c);

    for i in 1..c + 1 {
        strncpy(
            addr_of_mut!(cls.demos[(i - 1) as usize]) as *mut c_char,
            Cmd_Argv(i),
            MAX_DEMONAME - 1,
        );
    }

    if sv.active == 0 && cls.demonum != -1 && cls.demoplayback == 0 {
        cls.demonum = 0;
        CL_NextDemo();
    } else {
        cls.demonum = -1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Host_Demos_f() {
    if cls.state == CA_DEDICATED {
        return;
    }
    if cls.demonum == -1 {
        cls.demonum = 1;
    }
    CL_Disconnect_f();
    CL_NextDemo();
}

#[no_mangle]
pub unsafe extern "C" fn Host_Stopdemo_f() {
    if cls.state == CA_DEDICATED {
        return;
    }
    if cls.demoplayback == 0 {
        return;
    }
    CL_StopPlayback();
    CL_Disconnect();
}

// ===========================================================================

extern "C" {
    #[link_name = "cvar_vars"]
    static CVAR_VARS: *mut CvarT;
}

#[no_mangle]
pub unsafe extern "C" fn Host_InitCommands() {
    Cmd_AddCommand(c"status".as_ptr(), Some(Host_Status_f));
    Cmd_AddCommand(c"quit".as_ptr(), Some(Host_Quit_f));
    Cmd_AddCommand(c"god".as_ptr(), Some(Host_God_f));
    Cmd_AddCommand(c"notarget".as_ptr(), Some(Host_Notarget_f));
    Cmd_AddCommand(c"fly".as_ptr(), Some(Host_Fly_f));
    Cmd_AddCommand(c"map".as_ptr(), Some(Host_Map_f));
    Cmd_AddCommand(c"restart".as_ptr(), Some(Host_Restart_f));
    Cmd_AddCommand(c"changelevel".as_ptr(), Some(Host_Changelevel_f));
    Cmd_AddCommand(c"connect".as_ptr(), Some(Host_Connect_f));
    Cmd_AddCommand(c"reconnect".as_ptr(), Some(Host_Reconnect_f));
    Cmd_AddCommand(c"name".as_ptr(), Some(Host_Name_f));
    Cmd_AddCommand(c"noclip".as_ptr(), Some(Host_Noclip_f));
    Cmd_AddCommand(c"version".as_ptr(), Some(Host_Version_f));
    Cmd_AddCommand(c"mq_info".as_ptr(), Some(Host_MetalQuakeInfo_f));
    Cmd_AddCommand(c"dumpcvars".as_ptr(), Some(Host_DumpCvars_f));
    Cmd_AddCommand(c"say".as_ptr(), Some(Host_Say_f));
    Cmd_AddCommand(c"say_team".as_ptr(), Some(Host_Say_Team_f));
    Cmd_AddCommand(c"tell".as_ptr(), Some(Host_Tell_f));
    Cmd_AddCommand(c"color".as_ptr(), Some(Host_Color_f));
    Cmd_AddCommand(c"kill".as_ptr(), Some(Host_Kill_f));
    Cmd_AddCommand(c"pause".as_ptr(), Some(Host_Pause_f));
    Cmd_AddCommand(c"spawn".as_ptr(), Some(Host_Spawn_f));
    Cmd_AddCommand(c"begin".as_ptr(), Some(Host_Begin_f));
    Cmd_AddCommand(c"prespawn".as_ptr(), Some(Host_PreSpawn_f));
    Cmd_AddCommand(c"kick".as_ptr(), Some(Host_Kick_f));
    Cmd_AddCommand(c"ping".as_ptr(), Some(Host_Ping_f));
    Cmd_AddCommand(c"load".as_ptr(), Some(Host_Loadgame_f));
    Cmd_AddCommand(c"save".as_ptr(), Some(Host_Savegame_f));
    Cmd_AddCommand(c"give".as_ptr(), Some(Host_Give_f));

    Cmd_AddCommand(c"startdemos".as_ptr(), Some(Host_Startdemos_f));
    Cmd_AddCommand(c"demos".as_ptr(), Some(Host_Demos_f));
    Cmd_AddCommand(c"stopdemo".as_ptr(), Some(Host_Stopdemo_f));

    Cmd_AddCommand(c"viewmodel".as_ptr(), Some(Host_Viewmodel_f));
    Cmd_AddCommand(c"viewframe".as_ptr(), Some(Host_Viewframe_f));
    Cmd_AddCommand(c"viewnext".as_ptr(), Some(Host_Viewnext_f));
    Cmd_AddCommand(c"viewprev".as_ptr(), Some(Host_Viewprev_f));

    Cmd_AddCommand(c"mcache".as_ptr(), Some(Mod_Print));
}
