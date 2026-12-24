//! Port of host.c — the engine core loop: Host_Init / Host_Shutdown,
//! Host_Frame / _Host_Frame, Host_FilterTime, Host_ServerFrame, Host_InitLocal /
//! Host_FindMaxClients, Host_WriteConfiguration, Host_ShutdownServer /
//! Host_ClearMemory / Host_EndGame / Host_Error / Host_ClientCommands, the
//! console-command pump, and Host_InitVCR.
//!
//! Two layers:
//!   * a tiny PURE core — `host_filter_time` over a `FilterTime` snapshot — that
//!     is the determinism-critical per-frame timestep, diff-tested bit-for-bit
//!     against frozen C (`host_parity`). Compiled even without the engine feature.
//!   * the engine glue (`pub mod engine`) — the `#[no_mangle]` FFI ports and
//!     host.c's file globals (host_frametime / host_time / realtime / oldrealtime /
//!     host_initialized / host_hunklevel / host_framecount + the host cvars). The
//!     engine-gated `Host_FilterTime` wrapper delegates to the pure core so the
//!     live timestep is provably the same arithmetic the parity test froze.
//!
//! VARIADIC HOLDOUT: Host_EndGame / Host_Error / Host_ClientCommands take
//! `(char *fmt, ...)` + vsprintf, which stable Rust cannot define. Each keeps a
//! thin vsprintf shim in host.c; the post-format work is ported here as
//! `host_endgame_msg` / `host_error_msg` / `host_clientcommands_msg`. Those are
//! `#[no_mangle]` (the C shim calls them); the variadic entry points are NOT, so
//! they don't collide with the C definitions.

/// The realtime-clock state Host_FilterTime advances (all doubles, as in C).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterTime {
    pub realtime: f64,
    pub oldrealtime: f64,
    pub host_frametime: f64,
}

/// `Host_FilterTime` — advance `realtime` by `time`, and decide whether enough
/// has elapsed to run a frame (the `host_maxfps` render cap; uncapped at 0, and
/// `timedemo` ignores the cap). On a frame, set `host_frametime` (forced to
/// `host_framerate` if >0, else clamped to [0.001, 0.1]) and return true.
pub fn host_filter_time(
    s: &mut FilterTime,
    time: f32,
    host_maxfps: f32,
    host_framerate: f32,
    timedemo: bool,
) -> bool {
    s.realtime += time as f64;

    let minframetime = if host_maxfps > 0.0 {
        1.0 / host_maxfps as f64
    } else {
        0.0
    };
    if !timedemo && s.realtime - s.oldrealtime < minframetime {
        return false; // framerate is too high
    }

    s.host_frametime = s.realtime - s.oldrealtime;
    s.oldrealtime = s.realtime;

    if host_framerate > 0.0 {
        s.host_frametime = host_framerate as f64;
    } else {
        // don't allow really long or short frames
        if s.host_frametime > 0.1 {
            s.host_frametime = 0.1;
        }
        if s.host_frametime < 0.001 {
            s.host_frametime = 0.001;
        }
    }

    true
}

/// Engine glue for host.c: the `#[no_mangle]` FFI entry points, host.c's file
/// globals (the host cvars + the realtime/frametime clock + host_initialized /
/// host_hunklevel / host_framecount / host_client / host_parms / host_basepal /
/// host_colormap), and the per-frame orchestration. Host_FilterTime delegates to
/// the pure `host_filter_time` core above. Engine-gated; the C symbols in a thin
/// residual host.c (the three variadic shims) stay until the integrator drops them.
#[cfg(feature = "engine")]
#[allow(non_snake_case, non_upper_case_globals)]
pub mod engine {
    use super::{host_filter_time, FilterTime};
    use crate::ffi::{client_t, mleaf_t, server_static_t, server_t};
    use core::ffi::{c_char, c_int, c_uint, c_void};
    use core::ptr::{addr_of, addr_of_mut, null_mut};

    type FILE = c_void;

    // cvar_t — matches src/core/cvar.h / cvar.rs's CvarT. host.c only reads
    // .value, but the full layout is needed for Cvar_RegisterVariable.
    #[repr(C)]
    pub struct cvar_t {
        pub name: *const c_char,
        pub string: *const c_char,
        pub archive: c_uint,
        pub server: c_uint,
        pub value: f32,
        pub next: *mut cvar_t,
    }
    unsafe impl Sync for cvar_t {}

    const fn cvar(name: &core::ffi::CStr, val: &core::ffi::CStr, archive: c_uint, server: c_uint) -> cvar_t {
        cvar_t {
            name: name.as_ptr(),
            string: val.as_ptr(),
            archive,
            server,
            value: 0.0,
            next: null_mut(),
        }
    }

    // quakeparms_t — quakedef.h. Not in the bindgen allowlist, mirrored here.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct quakeparms_t {
        pub basedir: *mut c_char,
        pub cachedir: *mut c_char,
        pub argc: c_int,
        pub argv: *mut *mut c_char,
        pub membase: *mut c_void,
        pub memsize: c_int,
    }

    // --- constants from src/core headers ---
    const SIGNONS: c_int = 4; // client.h
    const MAX_SCOREBOARD: c_int = 16; // quakedef_part0.h
    const MINIMUM_MEMORY: c_int = 0x550000; // quakedef_part0.h
    const MINIMUM_MEMORY_LEVELPAK: c_int = MINIMUM_MEMORY + 0x100000;
    const VCR_SIGNATURE: c_int = 0x56435231; // "VCR1"

    // keydest_t {key_game=0, ...} (keys.h)
    const KEY_GAME: c_int = 0;

    // cactive_t {ca_dedicated=0, ca_disconnected=1, ca_connected=2} (client.h)
    const CA_DEDICATED: c_uint = 0;
    const CA_DISCONNECTED: c_uint = 1;
    const CA_CONNECTED: c_uint = 2;

    // svc_* (protocol.h)
    const SVC_DISCONNECT: c_int = 2;
    const SVC_STUFFTEXT: c_int = 9;

    // ---------------------------------------------------------------------------
    // host.c file globals (same C initializers / zero-init).
    // ---------------------------------------------------------------------------
    #[no_mangle]
    pub static mut host_parms: quakeparms_t = quakeparms_t {
        basedir: null_mut(),
        cachedir: null_mut(),
        argc: 0,
        argv: null_mut(),
        membase: null_mut(),
        memsize: 0,
    };

    #[no_mangle]
    pub static mut host_initialized: c_uint = 0; // qboolean — true if into command execution

    #[no_mangle]
    pub static mut host_frametime: f64 = 0.0;
    #[no_mangle]
    pub static mut host_time: f64 = 0.0;
    #[no_mangle]
    pub static mut realtime: f64 = 0.0; // without any filtering or bounding
    #[no_mangle]
    pub static mut oldrealtime: f64 = 0.0; // last frame run
    #[no_mangle]
    pub static mut host_framecount: c_int = 0;

    #[no_mangle]
    pub static mut host_hunklevel: c_int = 0;

    #[no_mangle]
    pub static mut minimum_memory: c_int = 0;

    #[no_mangle]
    pub static mut host_client: *mut client_t = null_mut(); // current client

    #[no_mangle]
    pub static mut host_basepal: *mut u8 = null_mut();
    #[no_mangle]
    pub static mut host_colormap: *mut u8 = null_mut();

    // NOTE: host_abortserver (the jmp_buf setjmp/longjmp target) cannot be ported.
    // setjmp must return into its *own* still-live stack frame, so it cannot be
    // hidden behind an FFI call that returns; and jmp_buf has no portable Rust type.
    // Therefore the setjmp landing pad keeps a 2-line `_Host_Frame` in C:
    //     void _Host_Frame (float time) {
    //         if (setjmp (host_abortserver)) return; // server disconnected / Host_Error
    //         host_frame_body (time);
    //     }
    // and Host_Error / Host_EndGame keep their tail `longjmp (host_abortserver, 1)`
    // in their C shims. Everything else (`host_frame_body`, the error/endgame bodies)
    // is ported below.

    #[no_mangle]
    pub static mut host_framerate: cvar_t = cvar(c"host_framerate", c"0", 0, 0); // set for slow motion
    #[no_mangle]
    pub static mut host_maxfps: cvar_t = cvar(c"host_maxfps", c"72", 1, 0); // render cap; 0 = uncapped (archived)
    #[no_mangle]
    pub static mut host_speeds: cvar_t = cvar(c"host_speeds", c"0", 0, 0); // set for running times

    #[no_mangle]
    pub static mut sys_ticrate: cvar_t = cvar(c"sys_ticrate", c"0.05", 0, 0);
    #[no_mangle]
    pub static mut serverprofile: cvar_t = cvar(c"serverprofile", c"0", 0, 0);

    #[no_mangle]
    pub static mut fraglimit: cvar_t = cvar(c"fraglimit", c"0", 0, 1);
    #[no_mangle]
    pub static mut timelimit: cvar_t = cvar(c"timelimit", c"0", 0, 1);
    #[no_mangle]
    pub static mut teamplay: cvar_t = cvar(c"teamplay", c"0", 0, 1);

    #[no_mangle]
    pub static mut samelevel: cvar_t = cvar(c"samelevel", c"0", 0, 0);
    #[no_mangle]
    pub static mut noexit: cvar_t = cvar(c"noexit", c"0", 0, 1);

    #[no_mangle]
    pub static mut developer: cvar_t = cvar(c"developer", c"0", 0, 0);

    #[no_mangle]
    pub static mut skill: cvar_t = cvar(c"skill", c"1", 0, 0); // 0 - 3
    #[no_mangle]
    pub static mut deathmatch: cvar_t = cvar(c"deathmatch", c"0", 0, 0); // 0, 1, or 2
    #[no_mangle]
    pub static mut coop: cvar_t = cvar(c"coop", c"0", 0, 0); // 0 or 1

    #[no_mangle]
    pub static mut pausable: cvar_t = cvar(c"pausable", c"1", 0, 0);

    #[no_mangle]
    pub static mut temp1: cvar_t = cvar(c"temp1", c"0", 0, 0);

    // _Host_Frame's `static double time1/time2/time3` (host_speeds profiling).
    static mut _hf_time1: f64 = 0.0;
    static mut _hf_time2: f64 = 0.0;
    static mut _hf_time3: f64 = 0.0;

    // Host_Frame's serverprofile `static double timetotal; static int timecount;`
    static mut hf_timetotal: f64 = 0.0;
    static mut hf_timecount: c_int = 0;

    // Host_Error's `static qboolean inerror`
    static mut host_error_inerror: c_uint = 0;

    // Host_Shutdown's `static qboolean isdown`
    static mut host_shutdown_isdown: c_uint = 0;

    // ---------------------------------------------------------------------------
    // externs
    // ---------------------------------------------------------------------------
    extern "C" {
        // central server / client state (owned by sv_main.rs / cl_main.rs)
        static mut sv: server_t;
        static mut svs: server_static_t;
        static mut cls: crate::ffi::client_static_t;
        static mut cl: crate::ffi::client_state_t;

        // owned elsewhere
        static mut scr_disabled_for_loading: c_int; // qboolean (screen.rs)
        static mut key_dest: c_int; // keys.rs
        static mut com_argc: c_int; // qcommon_fs.rs
        static mut com_argv: *mut *mut c_char; // qcommon_fs.rs
        static com_gamedir: [c_char; 1024]; // qcommon_fs.rs
        static standard_quake: c_int; // qcommon_fs.rs
        static mut vcrFile: c_int; // net_vcr.c
        static isDedicated: c_uint; // qboolean
        static mut pr_global_struct: *mut crate::ffi::globalvars_t;

        // render globals (vec3_t = [f32;3]); r_viewleaf is *mut mleaf_t
        static r_origin: [f32; 3];
        static vpn: [f32; 3];
        static vright: [f32; 3];
        static vup: [f32; 3];
        static vec3_origin: [f32; 3];
        static r_viewleaf: *mut mleaf_t;

        // --- functions ---
        // cvar / cmd / cbuf
        fn Cvar_RegisterVariable(v: *mut cvar_t);
        fn Cvar_SetValue(var_name: *const c_char, value: f32);
        fn Cbuf_Init();
        fn Cbuf_Execute();
        fn Cbuf_AddText(text: *const c_char);
        fn Cbuf_InsertText(text: *const c_char);
        fn Cmd_Init();

        // common / zone
        fn COM_Init(basedir: *const c_char);
        fn COM_CheckParm(parm: *const c_char) -> c_int;
        fn COM_LoadHunkFile(path: *const c_char) -> *mut c_void;
        fn Q_atoi(s: *const c_char) -> c_int;
        fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
        fn Hunk_LowMark() -> c_int;
        fn Hunk_FreeToLowMark(mark: c_int);
        fn Memory_Init(buf: *mut c_void, size: c_int);
        fn va(fmt: *const c_char, ...) -> *mut c_char;

        // host commands (host_cmd.rs)
        fn Host_InitCommands();

        // PROGS
        fn PR_Init();

        // model / draw / render
        fn Mod_Init();
        fn Mod_ClearAll();
        fn D_FlushCaches();
        fn R_InitTextures();
        fn R_Init();
        fn Draw_Init();
        fn W_LoadWadFile(filename: *const c_char);

        // net
        fn NET_Init();
        fn NET_Shutdown();
        fn NET_Poll();
        fn NET_CanSendMessage(sock: *mut c_void) -> c_uint;
        fn NET_SendMessage(sock: *mut c_void, data: *mut crate::ffi::sizebuf_t) -> c_int;
        fn NET_GetMessage(sock: *mut c_void) -> c_int;
        fn NET_SendToAll(data: *mut crate::ffi::sizebuf_t, blocktime: c_int) -> c_int;

        // server
        fn SV_Init();
        fn SV_ClearDatagram();
        fn SV_CheckForNewClients();
        fn SV_RunClients();
        fn SV_Physics();
        fn SV_SendClientMessages();

        // MSG / SZ
        fn MSG_WriteByte(b: *mut crate::ffi::sizebuf_t, c: c_int);
        fn MSG_WriteString(b: *mut crate::ffi::sizebuf_t, s: *const c_char);
        fn SZ_Clear(b: *mut crate::ffi::sizebuf_t);

        // client
        fn CL_Init();
        fn CL_Disconnect();
        fn CL_NextDemo();
        fn CL_SendCmd();
        fn CL_ReadFromServer();
        fn CL_DecayLights();

        // sound / cd
        fn S_Init();
        fn S_Shutdown();
        fn S_Update(origin: *const f32, forward: *const f32, right: *const f32, up: *const f32);
        fn CDAudio_Init();
        fn CDAudio_Update();
        fn CDAudio_Shutdown();

        // misc engine subsystems
        fn V_Init();
        fn Chase_Init();
        fn Key_Init();
        fn Key_WriteBindings(f: *mut FILE);
        fn Cvar_WriteVariables(f: *mut FILE);
        fn Con_Init();
        fn M_Init();
        fn SCR_Init();
        fn SCR_UpdateScreen();
        fn SCR_EndLoadingPlaque();
        fn IN_Init();
        fn IN_Commands();
        fn IN_Shutdown();
        fn VID_Init(palette: *mut u8);
        fn VID_Shutdown();
        fn Sbar_Init();

        // sys
        fn Sys_Error(error: *const c_char, ...);
        fn Sys_Printf(fmt: *const c_char, ...);
        fn Sys_FloatTime() -> f64;
        fn Sys_SendKeyEvents();
        fn Sys_ConsoleInput() -> *mut c_char;
        fn Sys_FileOpenRead(path: *const c_char, handle: *mut c_int) -> c_int;
        fn Sys_FileOpenWrite(path: *const c_char) -> c_int;
        fn Sys_FileRead(handle: c_int, dest: *mut c_void, count: c_int) -> c_int;
        fn Sys_FileWrite(handle: c_int, data: *const c_void, count: c_int) -> c_int;

        // console (variadic — stay in console.c shim)
        fn Con_Printf(fmt: *const c_char, ...);
        fn Con_DPrintf(fmt: *const c_char, ...);

        // Metal Quake glue
        fn MQ_SaveSettings(path: *const c_char);
        fn MQ_InitSettings();
        fn MQ_LoadSettings(path: *const c_char);
        fn MQ_PHASE_Init();
        fn MQ_PHASE_Shutdown();
        fn MQ_PHASE_UpdateListener(origin: *const f32, forward: *const f32, right: *const f32, up: *const f32);
        fn MQ_PHASE_UpdateListenerEnvironment(contents: c_int);
        fn MQ_HighFreqMouse_Init();
        fn MQ_SharePlay_Init();
        fn MQ_TasksShutdown();
        fn MQ_CoreML_Shutdown();

        // _Host_Frame: the 2-line C setjmp wrapper around host_frame_body (the
        // setjmp landing pad can't be ported; see the host_abortserver note above).
        fn _Host_Frame(time: f32);

        // libc
        fn rand() -> c_int;
        fn malloc(size: usize) -> *mut c_void;
        fn fopen(path: *const c_char, mode: *const c_char) -> *mut FILE;
        fn fclose(f: *mut FILE) -> c_int;
        fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void;
        fn Q_strlen(s: *const c_char) -> c_int;
    }

    /*
    ================
    Host_EndGame

    VARIADIC HOLDOUT. `host_endgame_msg` is everything Host_EndGame does after the
    `vsprintf(string, message, argptr)`; the thin C shim formats then forwards.
    The longjmp(host_abortserver, 1) at the tail also stays in the C shim — stable
    Rust cannot longjmp.
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn host_endgame_msg(string: *const c_char) {
        Con_DPrintf(c"Host_EndGame: %s\n".as_ptr(), string);

        if sv.active != 0 {
            Host_ShutdownServer(0); // false
        }

        if cls.state == CA_DEDICATED {
            Sys_Error(c"Host_EndGame: %s\n".as_ptr(), string); // dedicated servers exit
        }

        if cls.demonum != -1 {
            CL_NextDemo();
        } else {
            CL_Disconnect();
        }

        // longjmp (host_abortserver, 1) — done by the C shim after this returns.
    }

    /*
    ================
    Host_Error

    This shuts down both the client and server.

    VARIADIC HOLDOUT. `host_error_msg` is the post-format half. The recursion guard
    and `longjmp` straddle the format call, so the C shim is:
        void Host_Error (char *error, ...) {
            va_list a; char string[1024];
            if (host_error_begin()) Sys_Error("Host_Error: recursively entered");
            SCR_EndLoadingPlaque();
            va_start(a,error); vsprintf(string,error,a); va_end(a);
            host_error_msg(string);
            longjmp(host_abortserver, 1);
        }
    so the recursion-guard set, the screen re-enable, the post-format body, and the
    guard-clear are all ported here.
    ================
    */
    /// Returns nonzero if Host_Error was re-entered (the C shim then Sys_Errors).
    /// On first entry, sets the guard and re-enables screen updates.
    #[no_mangle]
    pub unsafe extern "C" fn host_error_begin() -> c_uint {
        if host_error_inerror != 0 {
            return 1; // shim calls Sys_Error("Host_Error: recursively entered")
        }
        host_error_inerror = 1; // true
        SCR_EndLoadingPlaque(); // reenable screen updates
        0
    }

    #[no_mangle]
    pub unsafe extern "C" fn host_error_msg(string: *const c_char) {
        Con_Printf(c"Host_Error: %s\n".as_ptr(), string);

        if sv.active != 0 {
            Host_ShutdownServer(0); // false
        }

        if cls.state == CA_DEDICATED {
            Sys_Error(c"Host_Error: %s\n".as_ptr(), string); // dedicated servers exit
        }

        CL_Disconnect();
        cls.demonum = -1;

        host_error_inerror = 0; // false

        // longjmp (host_abortserver, 1) — done by the C shim after this returns.
    }

    /*
    ================
    Host_FindMaxClients
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_FindMaxClients() {
        svs.maxclients = 1;

        let i = COM_CheckParm(c"-dedicated".as_ptr());
        if i != 0 {
            cls.state = CA_DEDICATED;
            if i != com_argc - 1 {
                svs.maxclients = Q_atoi(*com_argv.offset((i + 1) as isize));
            } else {
                svs.maxclients = 8;
            }
        } else {
            cls.state = CA_DISCONNECTED;
        }

        let i = COM_CheckParm(c"-listen".as_ptr());
        if i != 0 {
            if cls.state == CA_DEDICATED {
                Sys_Error(c"Only one of -dedicated or -listen can be specified".as_ptr());
            }
            if i != com_argc - 1 {
                svs.maxclients = Q_atoi(*com_argv.offset((i + 1) as isize));
            } else {
                svs.maxclients = 8;
            }
        }
        if svs.maxclients < 1 {
            svs.maxclients = 8;
        } else if svs.maxclients > MAX_SCOREBOARD {
            svs.maxclients = MAX_SCOREBOARD;
        }

        svs.maxclientslimit = svs.maxclients;
        if svs.maxclientslimit < 4 {
            svs.maxclientslimit = 4;
        }
        svs.clients = Hunk_AllocName(
            svs.maxclientslimit * core::mem::size_of::<client_t>() as c_int,
            c"clients".as_ptr(),
        ) as *mut client_t;

        if svs.maxclients > 1 {
            Cvar_SetValue(c"deathmatch".as_ptr(), 1.0);
        } else {
            Cvar_SetValue(c"deathmatch".as_ptr(), 0.0);
        }
    }

    /*
    =======================
    Host_InitLocal
    ======================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_InitLocal() {
        Host_InitCommands();

        Cvar_RegisterVariable(addr_of_mut!(host_framerate));
        // Let the display pace clients. Keep the dedicated server at 72 Hz.
        // Archived config and command-line overrides are applied after init.
        if COM_CheckParm(c"-dedicated".as_ptr()) == 0 {
            host_maxfps.string = c"0".as_ptr() as *mut c_char;
        }
        Cvar_RegisterVariable(addr_of_mut!(host_maxfps));
        Cvar_RegisterVariable(addr_of_mut!(host_speeds));

        Cvar_RegisterVariable(addr_of_mut!(sys_ticrate));
        Cvar_RegisterVariable(addr_of_mut!(serverprofile));

        Cvar_RegisterVariable(addr_of_mut!(fraglimit));
        Cvar_RegisterVariable(addr_of_mut!(timelimit));
        Cvar_RegisterVariable(addr_of_mut!(teamplay));
        Cvar_RegisterVariable(addr_of_mut!(samelevel));
        Cvar_RegisterVariable(addr_of_mut!(noexit));
        Cvar_RegisterVariable(addr_of_mut!(skill));
        Cvar_RegisterVariable(addr_of_mut!(developer));
        Cvar_RegisterVariable(addr_of_mut!(deathmatch));
        Cvar_RegisterVariable(addr_of_mut!(coop));

        Cvar_RegisterVariable(addr_of_mut!(pausable));

        Cvar_RegisterVariable(addr_of_mut!(temp1));

        Host_FindMaxClients();

        host_time = 1.0; // so a think at time 0 won't get called
    }

    /*
    ===============
    Host_WriteConfiguration

    Writes key bindings and archived cvars to config.cfg
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_WriteConfiguration() {
        // dedicated servers initialize the host but don't parse and set the
        // config.cfg cvars. C does a *bitwise* `&` of host_initialized & !isDedicated.
        if (host_initialized & (!isDedicated)) != 0 {
            let f = fopen(va(c"%s/config.cfg".as_ptr(), addr_of!(com_gamedir)), c"w".as_ptr());
            if f.is_null() {
                Con_Printf(c"Couldn't write config.cfg.\n".as_ptr());
                return;
            }

            Key_WriteBindings(f);
            Cvar_WriteVariables(f);

            fclose(f);

            // Metal Quake: persist settings
            MQ_SaveSettings(va(c"%s/metal_quake.cfg".as_ptr(), addr_of!(com_gamedir)));
        }
    }

    /*
    =================
    Host_ClientCommands

    Send text over to the client to be executed.

    VARIADIC HOLDOUT. `host_clientcommands_msg` is the post-format half; the C shim
    vsprintf's then forwards (host_client, string).
    =================
    */
    #[no_mangle]
    pub unsafe extern "C" fn host_clientcommands_msg(string: *const c_char) {
        MSG_WriteByte(addr_of_mut!((*host_client).message), SVC_STUFFTEXT);
        MSG_WriteString(addr_of_mut!((*host_client).message), string);
    }

    /*
    ==================
    Host_ShutdownServer

    This only happens at the end of a game, not between levels.
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_ShutdownServer(crash: c_uint) {
        if sv.active == 0 {
            return;
        }

        sv.active = 0; // false

        // stop all client sounds immediately
        if cls.state == CA_CONNECTED {
            CL_Disconnect();
        }

        // flush any pending messages - like the score!!!
        let start = Sys_FloatTime();
        loop {
            let mut count = 0;
            host_client = svs.clients;
            let mut i = 0;
            while i < svs.maxclients {
                if (*host_client).active != 0 && (*host_client).message.cursize != 0 {
                    if NET_CanSendMessage((*host_client).netconnection as *mut c_void) != 0 {
                        NET_SendMessage(
                            (*host_client).netconnection as *mut c_void,
                            addr_of_mut!((*host_client).message),
                        );
                        SZ_Clear(addr_of_mut!((*host_client).message));
                    } else {
                        NET_GetMessage((*host_client).netconnection as *mut c_void);
                        count += 1;
                    }
                }
                i += 1;
                host_client = host_client.add(1);
            }
            if Sys_FloatTime() - start > 3.0 {
                break;
            }
            if count == 0 {
                break;
            }
        }

        // make sure all the clients know we're disconnecting
        let mut message = [0 as c_char; 4];
        let mut buf: crate::ffi::sizebuf_t = core::mem::zeroed();
        buf.data = message.as_mut_ptr() as *mut u8;
        buf.maxsize = 4;
        buf.cursize = 0;
        MSG_WriteByte(addr_of_mut!(buf), SVC_DISCONNECT);
        let count = NET_SendToAll(addr_of_mut!(buf), 5);
        if count != 0 {
            Con_Printf(
                c"Host_ShutdownServer: NET_SendToAll failed for %u clients\n".as_ptr(),
                count,
            );
        }

        host_client = svs.clients;
        let mut i = 0;
        while i < svs.maxclients {
            if (*host_client).active != 0 {
                SV_DropClient(crash);
            }
            i += 1;
            host_client = host_client.add(1);
        }

        //
        // clear structures
        //
        memset(addr_of_mut!(sv) as *mut c_void, 0, core::mem::size_of::<server_t>());
        memset(
            svs.clients as *mut c_void,
            0,
            (svs.maxclientslimit as usize) * core::mem::size_of::<client_t>(),
        );
    }

    /*
    ================
    Host_ClearMemory

    This clears all the memory used by both the client and server, but does
    not reinitialize anything.
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_ClearMemory() {
        Con_DPrintf(c"Clearing memory\n".as_ptr());
        D_FlushCaches();
        Mod_ClearAll();
        if host_hunklevel != 0 {
            Hunk_FreeToLowMark(host_hunklevel);
        }

        cls.signon = 0;
        memset(
            addr_of_mut!(sv) as *mut c_void,
            0,
            core::mem::size_of::<server_t>(),
        );
        memset(
            addr_of_mut!(cl) as *mut c_void,
            0,
            core::mem::size_of::<crate::ffi::client_state_t>(),
        );
    }

    //============================================================================

    /*
    ===================
    Host_FilterTime

    Returns false if the time is too short to run a frame. Delegates to the pure
    `host_filter_time` core (the determinism-critical timestep) so the live engine
    runs exactly the arithmetic the `host_parity` differential test froze.
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_FilterTime(time: f32) -> c_uint {
        let mut s = FilterTime {
            realtime,
            oldrealtime,
            host_frametime,
        };
        let ran = host_filter_time(
            &mut s,
            time,
            host_maxfps.value,
            host_framerate.value,
            cls.timedemo != 0,
        );
        realtime = s.realtime;
        oldrealtime = s.oldrealtime;
        host_frametime = s.host_frametime;
        ran as c_uint
    }

    /*
    ===================
    Host_GetConsoleCommands

    Add them exactly as if they had been typed at the console.
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_GetConsoleCommands() {
        loop {
            let cmd = Sys_ConsoleInput();
            if cmd.is_null() {
                break;
            }
            Cbuf_AddText(cmd);
        }
    }

    /*
    ==================
    Host_ServerFrame
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_ServerFrame() {
        // run the world state
        (*pr_global_struct).frametime = host_frametime as f32;

        // set the time and clear the general datagram
        SV_ClearDatagram();

        // check for new clients
        SV_CheckForNewClients();

        // read client messages
        SV_RunClients();

        // move things around and think
        // always pause in single player if in console or menus
        if sv.paused == 0 && (svs.maxclients > 1 || key_dest == KEY_GAME) {
            SV_Physics();
        }

        // send all messages to the clients
        SV_SendClientMessages();
    }

    /*
    ==================
    host_frame_body

    The ported body of _Host_Frame (runs all active servers). The setjmp landing
    pad — `if (setjmp(host_abortserver)) return;` — stays in the 2-line C
    `_Host_Frame`, which calls this. setjmp must return into its own live frame,
    so it cannot be ported behind an FFI boundary; see the host_abortserver note.
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn host_frame_body(time: f32) {
        // keep the random time dependent
        rand();

        // decide the simulation time
        if Host_FilterTime(time) == 0 {
            return; // don't run too fast, or packets will flood out
        }

        // get new key events
        Sys_SendKeyEvents();

        // allow mice or other external controllers to add commands
        IN_Commands();

        // process console commands
        Cbuf_Execute();

        NET_Poll();

        // if running the server locally, make intentions now
        if sv.active != 0 {
            CL_SendCmd();
        }

        //-------------------
        //
        // server operations
        //
        //-------------------

        // check for commands typed to the host
        Host_GetConsoleCommands();

        if sv.active != 0 {
            Host_ServerFrame();
        }

        //-------------------
        //
        // client operations
        //
        //-------------------

        // if running the server remotely, send intentions now after
        // the incoming messages have been read
        if sv.active == 0 {
            CL_SendCmd();
        }

        host_time += host_frametime;

        // fetch results from server
        if cls.state == CA_CONNECTED {
            CL_ReadFromServer();
        }

        // update video
        if host_speeds.value != 0.0 {
            _hf_time1 = Sys_FloatTime();
        }

        SCR_UpdateScreen();

        if host_speeds.value != 0.0 {
            _hf_time2 = Sys_FloatTime();
        }

        // update audio
        if cls.signon == SIGNONS {
            S_Update(
                addr_of!(r_origin) as *const f32,
                addr_of!(vpn) as *const f32,
                addr_of!(vright) as *const f32,
                addr_of!(vup) as *const f32,
            );
            CL_DecayLights();

            // Metal Quake: update PHASE listener + environment contents.
            MQ_PHASE_UpdateListener(
                addr_of!(r_origin) as *const f32,
                addr_of!(vpn) as *const f32,
                addr_of!(vright) as *const f32,
                addr_of!(vup) as *const f32,
            );
            if !r_viewleaf.is_null() {
                MQ_PHASE_UpdateListenerEnvironment((*r_viewleaf).contents);
            }
        } else {
            S_Update(
                addr_of!(vec3_origin) as *const f32,
                addr_of!(vec3_origin) as *const f32,
                addr_of!(vec3_origin) as *const f32,
                addr_of!(vec3_origin) as *const f32,
            );
        }

        CDAudio_Update();

        if host_speeds.value != 0.0 {
            let pass1 = ((_hf_time1 - _hf_time3) * 1000.0) as c_int;
            _hf_time3 = Sys_FloatTime();
            let pass2 = ((_hf_time2 - _hf_time1) * 1000.0) as c_int;
            let pass3 = ((_hf_time3 - _hf_time2) * 1000.0) as c_int;
            Con_Printf(
                c"%3i tot %3i server %3i gfx %3i snd\n".as_ptr(),
                pass1 + pass2 + pass3,
                pass1,
                pass2,
                pass3,
            );
        }

        host_framecount += 1;
    }

    /*
    ==================
    Host_Frame
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_Frame(time: f32) {
        if serverprofile.value == 0.0 {
            _Host_Frame(time); // C: the 2-line setjmp wrapper around host_frame_body
            return;
        }

        let time1 = Sys_FloatTime();
        _Host_Frame(time);
        let time2 = Sys_FloatTime();

        hf_timetotal += time2 - time1;
        hf_timecount += 1;

        if hf_timecount < 1000 {
            return;
        }

        let m = (hf_timetotal * 1000.0 / hf_timecount as f64) as c_int;
        hf_timecount = 0;
        hf_timetotal = 0.0;
        let mut c = 0;
        let mut i = 0;
        while i < svs.maxclients {
            if (*svs.clients.offset(i as isize)).active != 0 {
                c += 1;
            }
            i += 1;
        }

        Con_Printf(c"serverprofile: %2i clients %2i msec\n".as_ptr(), c, m);
    }

    //============================================================================

    /*
    ==================
    Host_InitVCR
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_InitVCR(parms: *mut quakeparms_t) {
        if COM_CheckParm(c"-playback".as_ptr()) != 0 {
            if com_argc != 2 {
                Sys_Error(c"No other parameters allowed with -playback\n".as_ptr());
            }

            Sys_FileOpenRead(c"quake.vcr".as_ptr(), addr_of_mut!(vcrFile));
            if vcrFile == -1 {
                Sys_Error(c"playback file not found\n".as_ptr());
            }

            let mut i: c_int = 0;
            Sys_FileRead(
                vcrFile,
                addr_of_mut!(i) as *mut c_void,
                core::mem::size_of::<c_int>() as c_int,
            );
            if i != VCR_SIGNATURE {
                Sys_Error(c"Invalid signature in vcr file\n".as_ptr());
            }

            Sys_FileRead(
                vcrFile,
                addr_of_mut!(com_argc) as *mut c_void,
                core::mem::size_of::<c_int>() as c_int,
            );
            com_argv = malloc(com_argc as usize * core::mem::size_of::<*mut c_char>())
                as *mut *mut c_char;
            *com_argv.offset(0) = *(*parms).argv.offset(0);
            let mut j = 0;
            while j < com_argc {
                let mut len: c_int = 0;
                Sys_FileRead(
                    vcrFile,
                    addr_of_mut!(len) as *mut c_void,
                    core::mem::size_of::<c_int>() as c_int,
                );
                let p = malloc(len as usize) as *mut c_char;
                Sys_FileRead(vcrFile, p as *mut c_void, len);
                *com_argv.offset((j + 1) as isize) = p;
                j += 1;
            }
            com_argc += 1; // add one for arg[0]
            (*parms).argc = com_argc;
            (*parms).argv = com_argv;
        }

        let n = COM_CheckParm(c"-record".as_ptr());
        if n != 0 {
            vcrFile = Sys_FileOpenWrite(c"quake.vcr".as_ptr());

            let mut i: c_int = VCR_SIGNATURE;
            Sys_FileWrite(
                vcrFile,
                addr_of!(i) as *const c_void,
                core::mem::size_of::<c_int>() as c_int,
            );
            i = com_argc - 1;
            Sys_FileWrite(
                vcrFile,
                addr_of!(i) as *const c_void,
                core::mem::size_of::<c_int>() as c_int,
            );
            let mut k = 1;
            while k < com_argc {
                if k == n {
                    let len: c_int = 10;
                    Sys_FileWrite(
                        vcrFile,
                        addr_of!(len) as *const c_void,
                        core::mem::size_of::<c_int>() as c_int,
                    );
                    Sys_FileWrite(vcrFile, c"-playback".as_ptr() as *const c_void, len);
                    k += 1;
                    continue;
                }
                let len: c_int = Q_strlen(*com_argv.offset(k as isize)) + 1;
                Sys_FileWrite(
                    vcrFile,
                    addr_of!(len) as *const c_void,
                    core::mem::size_of::<c_int>() as c_int,
                );
                Sys_FileWrite(vcrFile, *com_argv.offset(k as isize) as *const c_void, len);
                k += 1;
            }
        }
    }

    /*
    ====================
    Host_Init
    ====================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_Init(parms: *mut quakeparms_t) {
        if standard_quake != 0 {
            minimum_memory = MINIMUM_MEMORY;
        } else {
            minimum_memory = MINIMUM_MEMORY_LEVELPAK;
        }

        if COM_CheckParm(c"-minmemory".as_ptr()) != 0 {
            (*parms).memsize = minimum_memory;
        }

        host_parms = *parms;

        if (*parms).memsize < minimum_memory {
            Sys_Error(
                c"Only %4.1f megs of memory available, can't execute game".as_ptr(),
                (*parms).memsize as f64 / 0x100000 as f64,
            );
        }

        com_argc = (*parms).argc;
        com_argv = (*parms).argv;

        Memory_Init((*parms).membase, (*parms).memsize);
        Cbuf_Init();
        Cmd_Init();
        V_Init();
        Chase_Init();
        Host_InitVCR(parms);
        COM_Init((*parms).basedir);
        Host_InitLocal();
        W_LoadWadFile(c"gfx.wad".as_ptr());
        Key_Init();
        Con_Init();
        M_Init();

        // prevent screen updates during initialization
        scr_disabled_for_loading = 1; // true

        PR_Init();
        Mod_Init();
        NET_Init();
        SV_Init();

        // C: Con_Printf("Exe: "__TIME__" "__DATE__"\n") — the compiler concatenates
        // the build-time __TIME__/__DATE__ string literals into one. Stable Rust has
        // no equivalent compile-time macro, so this banner (cosmetic console output,
        // not determinism-affecting) prints a fixed build tag in their place.
        Con_Printf(c"Exe: rust\n".as_ptr());
        Con_Printf(
            c"%4.1f megabyte heap\n".as_ptr(),
            (*parms).memsize as f64 / (1024.0 * 1024.0),
        );
        Con_Printf(c"Metal Quake 1.4.x \xe2\x80\x94 type `mq_info` for hardware + feature detail\n".as_ptr());

        R_InitTextures(); // needed even for dedicated servers

        if cls.state != CA_DEDICATED {
            host_basepal = COM_LoadHunkFile(c"gfx/palette.lmp".as_ptr()) as *mut u8;
            if host_basepal.is_null() {
                Sys_Error(c"Couldn't load gfx/palette.lmp".as_ptr());
            }
            host_colormap = COM_LoadHunkFile(c"gfx/colormap.lmp".as_ptr()) as *mut u8;
            if host_colormap.is_null() {
                Sys_Error(c"Couldn't load gfx/colormap.lmp".as_ptr());
            }

            IN_Init();
            VID_Init(host_basepal);

            Draw_Init();
            SCR_Init();
            R_Init();

            S_Init();

            // Metal Quake: initialize Apple subsystems
            MQ_PHASE_Init();
            MQ_HighFreqMouse_Init();
            MQ_SharePlay_Init();

            // Metal Quake: initialize settings
            MQ_InitSettings();
            MQ_LoadSettings(va(c"%s/metal_quake.cfg".as_ptr(), addr_of!(com_gamedir)));

            CDAudio_Init();
            Sbar_Init();
            CL_Init();
        }

        Cbuf_InsertText(c"exec quake.rc\n".as_ptr());

        Hunk_AllocName(0, c"-HOST_HUNKLEVEL-".as_ptr());
        host_hunklevel = Hunk_LowMark();

        host_initialized = 1; // true

        scr_disabled_for_loading = 0; // false

        Sys_Printf(c"========Quake Initialized=========\n".as_ptr());
    }

    /*
    ===============
    Host_Shutdown

    FIXME: this is a callback from Sys_Quit and Sys_Error.
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Host_Shutdown() {
        if host_shutdown_isdown != 0 {
            return;
        }
        host_shutdown_isdown = 1; // true

        // keep Con_Printf from trying to update the screen
        scr_disabled_for_loading = 1; // true

        // Benchmarks override fullscreen, quality and other archived cvars.
        if cls.state != CA_DEDICATED
            && COM_CheckParm(c"-timedemoexit".as_ptr()) == 0
            && COM_CheckParm(c"-mqbench".as_ptr()) == 0
        {
            Host_WriteConfiguration();
        }

        CDAudio_Shutdown();
        NET_Shutdown();
        S_Shutdown();

        // Metal Quake: shutdown Apple subsystems
        MQ_PHASE_Shutdown();
        MQ_TasksShutdown();
        MQ_CoreML_Shutdown();

        IN_Shutdown();

        if cls.state != CA_DEDICATED {
            VID_Shutdown();
        }
    }

    // SV_DropClient stays in host.c (it is not in this port's scope per the file
    // header — SV_ClientPrintf / SV_BroadcastPrintf / SV_DropClient remain C).
    extern "C" {
        fn SV_DropClient(crash: c_uint);
    }
}
