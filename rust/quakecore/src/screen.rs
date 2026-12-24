//! Port of screen.c — the screen-update orchestrator: SCR_UpdateScreen (the
//! V_RenderView + 2D HUD/console draw + VID_Update/Metal present pipeline), the
//! refdef recalc, the loading plaque / pause / turtle / net / fps / ram overlays,
//! center printing, the screenshot command, and SCR_Init with the screen cvars.
//!
//! The pure leaves — `calc_fov` (horizontal->vertical FOV trig) and `pcx_encode`
//! (the screenshot PCX packer) — stay at module scope and are diff-tested
//! bit-for-bit (`screen_parity`). Everything else is FFI glue and lives in the
//! engine-gated `engine` module, which delegates back into those leaves.
//!
//! Engine-gated like console.rs / sbar.rs: the screen.c file globals become
//! `#[no_mangle] pub static mut` here (scr_con_current / scr_copytop /
//! scr_copyeverything / scr_fullupdate / scr_disabled_for_loading / clearnotify /
//! scr_centertime_off ... are already externed by console.rs / sbar.rs /
//! sv_main.rs), while sb_lines stays owned by sbar.rs (externed here). The C
//! symbols stay until the integrator drops screen.c from the link.

use core::f64::consts::PI;

/// `CalcFov` — given the horizontal field of view `fov_x` (degrees, the caller
/// guarantees 1..=179; the C `Sys_Error`s otherwise) and the viewport `width`/
/// `height`, return the vertical FOV in degrees.
pub fn calc_fov(fov_x: f32, width: f32, height: f32) -> f32 {
    // x = width / tan(fov_x/360 * M_PI)   — fov_x/360 is float, then promotes to double
    let x = (width as f64 / ((fov_x / 360.0_f32) as f64 * PI).tan()) as f32;
    // a = atan(height/x)                  — height/x is float, promotes to double for atan
    let a = ((height / x) as f64).atan() as f32;
    // a = a*360 / M_PI                     — a*360 is float, then promotes to double
    ((a * 360.0_f32) as f64 / PI) as f32
}

/// `WritePCXfile`'s encoder: pack `data` (width x height, `rowbytes` row stride)
/// as a 256-color PCX into `out` (the caller pre-zeroes it). The 128-byte header,
/// the run-escape packing (pixels with the top two bits set are written as
/// `0xc1, pixel` so they aren't read as PCX run headers), and the 0x0c-tagged
/// 768-byte palette. Returns the encoded length. Shorts are little-endian
/// (LittleShort is identity on the target).
pub fn pcx_encode(
    data: &[u8],
    width: i32,
    height: i32,
    rowbytes: i32,
    palette: &[u8; 768],
    out: &mut [u8],
) -> usize {
    out[0] = 0x0a; // manufacturer (PCX id)
    out[1] = 5; // version (256 color)
    out[2] = 1; // encoding
    out[3] = 8; // bits_per_pixel
    // xmin/ymin at 4..8 stay 0
    out[8..10].copy_from_slice(&((width - 1) as i16).to_le_bytes()); // xmax
    out[10..12].copy_from_slice(&((height - 1) as i16).to_le_bytes()); // ymax
    out[12..14].copy_from_slice(&(width as i16).to_le_bytes()); // hres
    out[14..16].copy_from_slice(&(height as i16).to_le_bytes()); // vres
    // palette[16..64], reserved[64] stay 0
    out[65] = 1; // color_planes (chunky)
    out[66..68].copy_from_slice(&(width as i16).to_le_bytes()); // bytes_per_line
    out[68..70].copy_from_slice(&2i16.to_le_bytes()); // palette_type (not greyscale)
    // filler[70..128] stays 0

    let mut pack = 128usize; // &pcx->data
    let mut di = 0usize;
    for _ in 0..height {
        for _ in 0..width {
            let px = data[di];
            di += 1;
            if (px & 0xc0) != 0xc0 {
                out[pack] = px;
                pack += 1;
            } else {
                out[pack] = 0xc1;
                out[pack + 1] = px;
                pack += 2;
            }
        }
        di += (rowbytes - width) as usize;
    }

    out[pack] = 0x0c; // palette ID byte
    pack += 1;
    out[pack..pack + 768].copy_from_slice(palette);
    pack + 768
}

/// Engine glue for screen.c: the `#[no_mangle]` FFI wrappers, screen.c's file
/// globals (the screen cvars, scr_con_current / scr_copytop / scr_copyeverything /
/// scr_fullupdate / clearconsole / clearnotify / the center-print scratch / ...),
/// and the per-frame SCR_UpdateScreen orchestration. CalcFov / WritePCXfile
/// delegate to the pure cores above. Engine-gated; the C symbols stay until the
/// integrator drops screen.c from the link.
#[cfg(feature = "engine")]
#[allow(non_snake_case, non_upper_case_globals)]
pub mod engine {
    use super::{calc_fov, pcx_encode};
    use crate::ffi::{client_state_t, client_static_t, refdef_t, viddef_t, vrect_t};
    use core::ffi::{c_char, c_int, c_uint, c_void};
    use core::ptr::{addr_of, addr_of_mut};

    // wad.h qpic_t — only width/height are read here; data is a trailing flex
    // array. Mirrors draw.rs / sbar.rs.
    #[repr(C)]
    pub struct qpic_t {
        pub width: c_int,
        pub height: c_int,
        pub data: [u8; 4],
    }

    // cvar_t — matches src/core/cvar.h / cvar.rs's CvarT. Only .value is read by
    // screen.c, but the full layout is needed for Cvar_RegisterVariable.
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

    const fn cvar(name: &core::ffi::CStr, val: &core::ffi::CStr, archive: c_uint) -> cvar_t {
        cvar_t {
            name: name.as_ptr(),
            string: val.as_ptr(),
            archive,
            server: 0,
            value: 0.0,
            next: core::ptr::null_mut(),
        }
    }

    type Xcommand = Option<unsafe extern "C" fn()>;

    // --- constants from src/core headers ---
    const SIGNONS: c_int = 4; // client.h
    const MAX_OSPATH: usize = 1024; // quakedef_part0.h
    const K_ESCAPE: c_int = 27; // keys.h

    // keydest_t {key_game=0, key_console=1, key_message=2, key_menu=3} (keys.h)
    const KEY_GAME: c_int = 0;
    const KEY_CONSOLE: c_int = 1;
    const KEY_MESSAGE: c_int = 2;

    // cactive_t {ca_dedicated=0, ca_disconnected=1, ca_connected=2} (client.h)
    const CA_DEDICATED: c_uint = 0;
    const CA_CONNECTED: c_uint = 2;

    // ---------------------------------------------------------------------------
    // screen.c file globals (same C initializers / zero-init). The ones externed
    // by console.rs / sbar.rs / sv_main.rs are owned here with matching types.
    // ---------------------------------------------------------------------------

    // only the refresh window will be updated unless these are flagged
    #[no_mangle]
    pub static mut scr_copytop: c_int = 0;
    #[no_mangle]
    pub static mut scr_copyeverything: c_int = 0;

    #[no_mangle]
    pub static mut scr_con_current: f32 = 0.0;
    #[no_mangle]
    pub static mut scr_conlines: f32 = 0.0; // lines of console to display

    #[no_mangle]
    pub static mut oldscreensize: f32 = 0.0;
    #[no_mangle]
    pub static mut oldfov: f32 = 0.0;

    #[no_mangle]
    pub static mut scr_viewsize: cvar_t = cvar(c"viewsize", c"100", 1);
    #[no_mangle]
    pub static mut scr_fov: cvar_t = cvar(c"fov", c"90", 0); // 10 - 170
    #[no_mangle]
    pub static mut scr_conspeed: cvar_t = cvar(c"scr_conspeed", c"300", 0);
    #[no_mangle]
    pub static mut scr_centertime: cvar_t = cvar(c"scr_centertime", c"2", 0);
    #[no_mangle]
    pub static mut scr_showram: cvar_t = cvar(c"showram", c"1", 0);
    #[no_mangle]
    pub static mut scr_showturtle: cvar_t = cvar(c"showturtle", c"0", 0);
    #[no_mangle]
    pub static mut scr_showfps: cvar_t = cvar(c"showfps", c"0", 1); // archived
    #[no_mangle]
    pub static mut scr_showpause: cvar_t = cvar(c"showpause", c"1", 0);
    #[no_mangle]
    pub static mut scr_printspeed: cvar_t = cvar(c"scr_printspeed", c"8", 0);

    #[no_mangle]
    pub static mut scr_initialized: c_uint = 0; // qboolean — ready to draw

    #[no_mangle]
    pub static mut scr_ram: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut scr_net: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut scr_turtle: *mut qpic_t = core::ptr::null_mut();

    #[no_mangle]
    pub static mut scr_fullupdate: c_int = 0;

    #[no_mangle]
    pub static mut clearconsole: c_int = 0;
    #[no_mangle]
    pub static mut clearnotify: c_int = 0;

    #[no_mangle]
    pub static mut pconupdate: *mut vrect_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut scr_vrect: vrect_t = vrect_t {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        pnext: core::ptr::null_mut(),
    };

    #[no_mangle]
    pub static mut scr_disabled_for_loading: c_int = 0; // qboolean
    #[no_mangle]
    pub static mut scr_drawloading: c_int = 0; // qboolean
    #[no_mangle]
    pub static mut scr_disabled_time: f32 = 0.0;
    #[no_mangle]
    pub static mut scr_skipupdate: c_int = 0; // qboolean

    #[no_mangle]
    pub static mut block_drawing: c_int = 0; // qboolean

    // --- center printing ---
    #[no_mangle]
    pub static mut scr_centerstring: [c_char; 1024] = [0; 1024];
    #[no_mangle]
    pub static mut scr_centertime_start: f32 = 0.0; // for slow victory printing
    #[no_mangle]
    pub static mut scr_centertime_off: f32 = 0.0;
    #[no_mangle]
    pub static mut scr_center_lines: c_int = 0;
    #[no_mangle]
    pub static mut scr_erase_lines: c_int = 0;
    #[no_mangle]
    pub static mut scr_erase_center: c_int = 0;

    // --- modal / notify dialog ---
    #[no_mangle]
    pub static mut scr_notifystring: *mut c_char = core::ptr::null_mut();
    #[no_mangle]
    pub static mut scr_drawdialog: c_int = 0; // qboolean

    // SCR_DrawTurtle's `static int count;`
    static mut scr_drawturtle_count: c_int = 0;
    // SCR_DrawFPS's statics
    static mut scr_fps_lastCalc: f64 = 0.0;
    static mut scr_fps_lastFPS: f64 = 60.0;
    static mut scr_fps_frames: c_int = 0;
    // SCR_UpdateScreen's `static float oldscr_viewsize / oldlcd_x;`
    static mut scr_update_oldscr_viewsize: f32 = 0.0;
    static mut scr_update_oldlcd_x: f32 = 0.0;
    // host_speeds accumulators inside SCR_UpdateScreen
    static mut scr_hs_ar: f64 = 0.0;
    static mut scr_hs_ao: f64 = 0.0;
    static mut scr_hs_ap: f64 = 0.0;
    static mut scr_hs_nn: c_int = 0;

    // ---------------------------------------------------------------------------
    // externs
    // ---------------------------------------------------------------------------
    extern "C" {
        // central client state + video def + the refresh def (owned elsewhere)
        static mut cls: client_static_t;
        static mut cl: client_state_t;
        static mut vid: viddef_t;
        static mut r_refdef: refdef_t;

        // host.c / quakedef.h
        static mut host_frametime: f64;
        static mut realtime: f64;
        static host_speeds: cvar_t;
        static mut host_basepal: *mut u8;

        // sbar.c (now sbar.rs) — sb_lines is OWNED there; written by SCR_CalcRefdef
        static mut sb_lines: c_int;

        // keys.c (now keys.rs)
        static mut key_dest: c_int; // keydest_t
        static mut key_count: c_int;
        static mut key_lastpress: c_int;

        // r_main.c — surface-cache thrash flag, dynamic lights, the view setup
        static mut r_cache_thrash: c_uint; // qboolean
        static mut lcd_x: cvar_t; // view.c

        // qcommon.c
        static com_gamedir: [c_char; MAX_OSPATH];

        // console.c (now console.rs)
        static mut con_initialized: c_uint; // qboolean
        static mut con_forcedup: c_uint; // qboolean
        static mut con_notifylines: c_int;

        // --- functions called from screen.c ---
        // draw.c (draw.rs)
        fn Draw_Character(x: c_int, y: c_int, num: c_int);
        fn Draw_String(x: c_int, y: c_int, str_: *const c_char);
        fn Draw_Pic(x: c_int, y: c_int, pic: *mut qpic_t);
        fn Draw_TileClear(x: c_int, y: c_int, w: c_int, h: c_int);
        fn Draw_FadeScreen();
        fn Draw_PicFromWad(name: *const c_char) -> *mut qpic_t;
        fn Draw_CachePic(path: *const c_char) -> *mut qpic_t;

        // console.c (console.rs)
        fn Con_CheckResize();
        fn Con_DrawConsole(lines: c_int, drawinput: c_uint);
        fn Con_DrawNotify();
        fn Con_ClearNotify();
        fn Con_Printf(fmt: *const c_char, ...);

        // view.c (view.rs) — the 3D refresh + palette blend
        fn V_RenderView();
        fn V_UpdatePalette();

        // sbar.c (sbar.rs)
        fn Sbar_Changed();
        fn Sbar_Draw();
        fn Sbar_IntermissionOverlay();
        fn Sbar_FinaleOverlay();

        // menu.c
        fn M_Draw();

        // r_main.c — refresh viewport recompute
        fn R_SetVrect(pvrect: *mut vrect_t, pvrectin: *mut vrect_t, lineadj: c_int);
        fn R_ViewChanged(pvrect: *mut vrect_t, lineadj: c_int, aspect: f32);

        // d_*: back-buffer access toggles + rect flush + vid present + palette
        fn D_EnableBackBufferAccess();
        fn D_DisableBackBufferAccess();
        fn D_UpdateRects(prect: *mut vrect_t);
        fn VID_Update(rects: *mut vrect_t);
        fn VID_SetPalette(palette: *mut u8);

        // sound.c
        fn S_StopAllSounds(clear: c_uint);
        fn S_ClearBuffer();

        // cvar / cmd
        fn Cvar_RegisterVariable(variable: *mut cvar_t);
        fn Cvar_Set(var_name: *const c_char, value: *const c_char);
        fn Cvar_SetValue(var_name: *const c_char, value: f32);
        fn Cmd_AddCommand(cmd_name: *const c_char, function: Xcommand);

        // sys
        fn Sys_Error(error: *const c_char, ...);
        fn Sys_FloatTime() -> f64;
        fn Sys_FileTime(path: *const c_char) -> c_int;
        fn Sys_SendKeyEvents();

        // common / zone
        fn COM_WriteFile(filename: *const c_char, data: *const c_void, len: c_int);
        fn Hunk_TempAlloc(size: c_int) -> *mut c_void;

        // libc
        fn strncpy(dst: *mut c_char, src: *const c_char, n: usize) -> *mut c_char;
        fn strcpy(dst: *mut c_char, src: *const c_char) -> *mut c_char;
        fn strlen(s: *const c_char) -> usize;
        fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
        fn snprintf(buf: *mut c_char, n: usize, fmt: *const c_char, ...) -> c_int;
    }

    // VID_LockBuffer() / VID_UnlockBuffer() are empty macros on the target
    // (quakedef.h), so they are no-ops here.
    #[inline]
    unsafe fn VID_LockBuffer() {}
    #[inline]
    unsafe fn VID_UnlockBuffer() {}

    /*
    ===============================================================================

    CENTER PRINTING

    ===============================================================================
    */

    /*
    ==============
    SCR_CenterPrint

    Called for important messages that should stay in the center of the screen
    for a few moments
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_CenterPrint(mut str_: *mut c_char) {
        // sizeof(scr_centerstring)-1 == 1024-1
        strncpy(addr_of_mut!(scr_centerstring[0]), str_, 1024 - 1);
        scr_centertime_off = scr_centertime.value;
        scr_centertime_start = cl.time as f32;

        // count the number of lines for centering
        scr_center_lines = 1;
        while *str_ != 0 {
            if *str_ == b'\n' as c_char {
                scr_center_lines += 1;
            }
            str_ = str_.add(1);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn SCR_EraseCenterString() {
        let y: c_int;

        let old = scr_erase_center;
        scr_erase_center += 1;
        if old > vid.numpages {
            scr_erase_lines = 0;
            return;
        }

        if scr_center_lines <= 4 {
            y = (vid.height as f32 * 0.35) as c_int;
        } else {
            y = 48;
        }

        scr_copytop = 1;
        Draw_TileClear(0, y, vid.width as c_int, 8 * scr_erase_lines);
    }

    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawCenterString() {
        let mut x: c_int;
        let y: c_int;
        let remaining: c_int;

        // the finale prints the characters one at a time
        if cl.intermission != 0 {
            remaining =
                (scr_printspeed.value * (cl.time as f32 - scr_centertime_start)) as c_int;
        } else {
            remaining = 9999;
        }
        let mut remaining = remaining;

        scr_erase_center = 0;
        let mut start: *mut c_char = addr_of_mut!(scr_centerstring[0]);

        if scr_center_lines <= 4 {
            y = (vid.height as f32 * 0.35) as c_int;
        } else {
            y = 48;
        }
        let mut y = y;

        loop {
            // scan the width of the line
            let mut l: c_int = 0;
            while l < 40 {
                if *start.offset(l as isize) == b'\n' as c_char
                    || *start.offset(l as isize) == 0
                {
                    break;
                }
                l += 1;
            }
            x = (vid.width as c_int - l * 8) / 2;
            let mut j: c_int = 0;
            while j < l {
                Draw_Character(x, y, *start.offset(j as isize) as c_int);
                let old = remaining;
                remaining -= 1;
                if old == 0 {
                    return;
                }
                j += 1;
                x += 8;
            }

            y += 8;

            while *start != 0 && *start != b'\n' as c_char {
                start = start.add(1);
            }

            if *start == 0 {
                break;
            }
            start = start.add(1); // skip the \n
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn SCR_CheckDrawCenterString() {
        scr_copytop = 1;
        if scr_center_lines > scr_erase_lines {
            scr_erase_lines = scr_center_lines;
        }

        scr_centertime_off -= host_frametime as f32;

        if scr_centertime_off <= 0.0 && cl.intermission == 0 {
            return;
        }
        if key_dest != KEY_GAME {
            return;
        }

        SCR_DrawCenterString();
    }

    //=============================================================================

    /*
    ====================
    CalcFov
    ====================
    */
    #[no_mangle]
    pub unsafe extern "C" fn CalcFov(fov_x: f32, width: f32, height: f32) -> f32 {
        if fov_x < 1.0 || fov_x > 179.0 {
            Sys_Error(c"Bad fov: %f".as_ptr(), fov_x as f64);
        }
        calc_fov(fov_x, width, height)
    }

    /*
    =================
    SCR_CalcRefdef

    Must be called whenever vid changes
    Internal use only
    =================
    */
    unsafe fn SCR_CalcRefdef() {
        let mut vrect = vrect_t {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            pnext: core::ptr::null_mut(),
        };
        let size: f32;

        scr_fullupdate = 0; // force a background redraw
        vid.recalc_refdef = 0;

        // force the status bar to redraw
        Sbar_Changed();

        //========================================

        // bound viewsize
        if scr_viewsize.value < 30.0 {
            Cvar_Set(c"viewsize".as_ptr(), c"30".as_ptr());
        }
        if scr_viewsize.value > 120.0 {
            Cvar_Set(c"viewsize".as_ptr(), c"120".as_ptr());
        }

        // bound field of view
        if scr_fov.value < 10.0 {
            Cvar_Set(c"fov".as_ptr(), c"10".as_ptr());
        }
        if scr_fov.value > 170.0 {
            Cvar_Set(c"fov".as_ptr(), c"170".as_ptr());
        }

        r_refdef.fov_x = scr_fov.value;
        r_refdef.fov_y = CalcFov(r_refdef.fov_x, r_refdef.vrect.width as f32, r_refdef.vrect.height as f32);

        // intermission is always full screen
        if cl.intermission != 0 {
            size = 120.0;
        } else {
            size = scr_viewsize.value;
        }

        if size >= 120.0 {
            sb_lines = 0; // no status bar at all
        } else if size >= 110.0 {
            sb_lines = 24; // no inventory
        } else {
            sb_lines = 24 + 16 + 8;
        }

        // these calculations mirror those in R_Init() for r_refdef, but take no
        // account of water warping
        vrect.x = 0;
        vrect.y = 0;
        vrect.width = vid.width as c_int;
        vrect.height = vid.height as c_int;

        R_SetVrect(addr_of_mut!(vrect), addr_of_mut!(scr_vrect), sb_lines);

        // guard against going from one mode to another that's less than half the
        // vertical resolution
        if scr_con_current > vid.height as f32 {
            scr_con_current = vid.height as f32;
        }

        // notify the refresh of the change
        R_ViewChanged(addr_of_mut!(vrect), sb_lines, vid.aspect);
    }

    /*
    =================
    SCR_SizeUp_f

    Keybinding command
    =================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_SizeUp_f() {
        Cvar_SetValue(c"viewsize".as_ptr(), scr_viewsize.value + 10.0);
        vid.recalc_refdef = 1;
    }

    /*
    =================
    SCR_SizeDown_f

    Keybinding command
    =================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_SizeDown_f() {
        Cvar_SetValue(c"viewsize".as_ptr(), scr_viewsize.value - 10.0);
        vid.recalc_refdef = 1;
    }

    //============================================================================

    /*
    ==================
    SCR_Init
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_Init() {
        Cvar_RegisterVariable(addr_of_mut!(scr_fov));
        Cvar_RegisterVariable(addr_of_mut!(scr_viewsize));
        Cvar_RegisterVariable(addr_of_mut!(scr_conspeed));
        Cvar_RegisterVariable(addr_of_mut!(scr_showram));
        Cvar_RegisterVariable(addr_of_mut!(scr_showturtle));
        Cvar_RegisterVariable(addr_of_mut!(scr_showfps));
        Cvar_RegisterVariable(addr_of_mut!(scr_showpause));
        Cvar_RegisterVariable(addr_of_mut!(scr_centertime));
        Cvar_RegisterVariable(addr_of_mut!(scr_printspeed));

        //
        // register our commands
        //
        Cmd_AddCommand(c"screenshot".as_ptr(), Some(SCR_ScreenShot_f));
        Cmd_AddCommand(c"sizeup".as_ptr(), Some(SCR_SizeUp_f));
        Cmd_AddCommand(c"sizedown".as_ptr(), Some(SCR_SizeDown_f));

        scr_ram = Draw_PicFromWad(c"ram".as_ptr());
        scr_net = Draw_PicFromWad(c"net".as_ptr());
        scr_turtle = Draw_PicFromWad(c"turtle".as_ptr());

        scr_initialized = 1; // true
    }

    /*
    ==============
    SCR_DrawRam
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawRam() {
        if scr_showram.value == 0.0 {
            return;
        }

        if r_cache_thrash == 0 {
            return;
        }

        Draw_Pic(scr_vrect.x + 32, scr_vrect.y, scr_ram);
    }

    /*
    ==============
    SCR_DrawTurtle
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawTurtle() {
        if scr_showturtle.value == 0.0 {
            return;
        }

        if host_frametime < 0.1 {
            scr_drawturtle_count = 0;
            return;
        }

        scr_drawturtle_count += 1;
        if scr_drawturtle_count < 3 {
            return;
        }

        Draw_Pic(scr_vrect.x, scr_vrect.y, scr_turtle);
    }

    /*
    ==============
    SCR_DrawFPS — top-right corner FPS counter, gated by `showfps`. Smooths over a
    0.25s window so the number is readable instead of flickering every frame.
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawFPS() {
        if scr_showfps.value == 0.0 {
            return;
        }

        scr_fps_frames += 1;
        if realtime - scr_fps_lastCalc >= 0.25 {
            scr_fps_lastFPS = scr_fps_frames as f64 / (realtime - scr_fps_lastCalc);
            scr_fps_lastCalc = realtime;
            scr_fps_frames = 0;
        }

        let mut buf = [0 as c_char; 16];
        snprintf(
            buf.as_mut_ptr(),
            core::mem::size_of_val(&buf),
            c"%.0f fps".as_ptr(),
            scr_fps_lastFPS,
        );
        // Top-right corner with 4px padding.
        let len = strlen(buf.as_ptr()) as c_int;
        Draw_String(vid.width as c_int - len * 8 - 4, 4, buf.as_ptr());
    }

    /*
    ==============
    SCR_DrawNet
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawNet() {
        if realtime - (cl.last_received_message as f64) < 0.3 {
            return;
        }
        if cls.demoplayback != 0 {
            return;
        }

        Draw_Pic(scr_vrect.x + 64, scr_vrect.y, scr_net);
    }

    /*
    ==============
    DrawPause
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawPause() {
        if scr_showpause.value == 0.0 {
            // turn off for screenshots
            return;
        }

        if cl.paused == 0 {
            return;
        }

        let pic = Draw_CachePic(c"gfx/pause.lmp".as_ptr());
        Draw_Pic(
            (vid.width as c_int - (*pic).width) / 2,
            (vid.height as c_int - 48 - (*pic).height) / 2,
            pic,
        );
    }

    /*
    ==============
    SCR_DrawLoading
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawLoading() {
        if scr_drawloading == 0 {
            return;
        }

        let pic = Draw_CachePic(c"gfx/loading.lmp".as_ptr());
        Draw_Pic(
            (vid.width as c_int - (*pic).width) / 2,
            (vid.height as c_int - 48 - (*pic).height) / 2,
            pic,
        );
    }

    //=============================================================================

    /*
    ==================
    SCR_SetUpToDrawConsole
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_SetUpToDrawConsole() {
        Con_CheckResize();

        if scr_drawloading != 0 {
            return; // never a console with loading plaque
        }

        // decide on the height of the console
        con_forcedup = (cl.worldmodel.is_null() || cls.signon != SIGNONS) as c_uint;

        if con_forcedup != 0 {
            scr_conlines = vid.height as f32; // full screen
            scr_con_current = scr_conlines;
        } else if key_dest == KEY_CONSOLE {
            scr_conlines = (vid.height / 2) as f32; // half screen
        } else {
            scr_conlines = 0.0; // none visible
        }

        if scr_conlines < scr_con_current {
            scr_con_current -= scr_conspeed.value * host_frametime as f32;
            if scr_conlines > scr_con_current {
                scr_con_current = scr_conlines;
            }
        } else if scr_conlines > scr_con_current {
            scr_con_current += scr_conspeed.value * host_frametime as f32;
            if scr_conlines < scr_con_current {
                scr_con_current = scr_conlines;
            }
        }

        let cc = clearconsole;
        clearconsole += 1;
        if cc < vid.numpages {
            scr_copytop = 1;
            Draw_TileClear(
                0,
                scr_con_current as c_int,
                vid.width as c_int,
                vid.height as c_int - scr_con_current as c_int,
            );
            Sbar_Changed();
        } else {
            let cn = clearnotify;
            clearnotify += 1;
            if cn < vid.numpages {
                scr_copytop = 1;
                Draw_TileClear(0, 0, vid.width as c_int, con_notifylines);
            } else {
                con_notifylines = 0;
            }
        }
    }

    /*
    ==================
    SCR_DrawConsole
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawConsole() {
        if scr_con_current != 0.0 {
            scr_copyeverything = 1;
            Con_DrawConsole(scr_con_current as c_int, 1);
            clearconsole = 0;
        } else if key_dest == KEY_GAME || key_dest == KEY_MESSAGE {
            Con_DrawNotify(); // only draw notify in game
        }
    }

    /*
    ==============================================================================

                            SCREEN SHOTS

    ==============================================================================
    */

    /*
    ==============
    WritePCXfile
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn WritePCXfile(
        filename: *const c_char,
        data: *mut u8,
        width: c_int,
        height: c_int,
        rowbytes: c_int,
        palette: *mut u8,
    ) {
        let pcx = Hunk_TempAlloc(width * height * 2 + 1000) as *mut u8;
        if pcx.is_null() {
            Con_Printf(c"SCR_ScreenShot_f: not enough memory\n".as_ptr());
            return;
        }

        // The pure encoder takes slices; build them over the raw FFI buffers. The
        // source buffer spans the full rowbytes*height; the output buffer is the
        // Hunk_TempAlloc region (width*height*2+1000), large enough for the worst
        // case (2 bytes/pixel) + header + palette.
        let src = core::slice::from_raw_parts(data, (rowbytes * height) as usize);
        let mut pal = [0u8; 768];
        core::ptr::copy_nonoverlapping(palette, pal.as_mut_ptr(), 768);
        let out = core::slice::from_raw_parts_mut(pcx, (width * height * 2 + 1000) as usize);

        let length = pcx_encode(src, width, height, rowbytes, &pal, out);

        // write output file
        COM_WriteFile(filename, pcx as *const c_void, length as c_int);
    }

    /*
    ==================
    SCR_ScreenShot_f
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_ScreenShot_f() {
        let mut pcxname = [0 as c_char; 80];
        let mut checkname = [0 as c_char; MAX_OSPATH];

        //
        // find a file name to save it to
        //
        strcpy(pcxname.as_mut_ptr(), c"quake00.pcx".as_ptr());

        let mut i: c_int = 0;
        while i <= 99 {
            pcxname[5] = (i / 10 + '0' as c_int) as c_char;
            pcxname[6] = (i % 10 + '0' as c_int) as c_char;
            sprintf(
                checkname.as_mut_ptr(),
                c"%s/%s".as_ptr(),
                addr_of!(com_gamedir) as *const c_char,
                pcxname.as_ptr(),
            );
            if Sys_FileTime(checkname.as_ptr()) == -1 {
                break; // file doesn't exist
            }
            i += 1;
        }
        if i == 100 {
            Con_Printf(c"SCR_ScreenShot_f: Couldn't create a PCX file\n".as_ptr());
            return;
        }

        //
        // save the pcx file
        //
        D_EnableBackBufferAccess(); // enable direct drawing of console to back buffer

        WritePCXfile(
            pcxname.as_ptr(),
            vid.buffer,
            vid.width as c_int,
            vid.height as c_int,
            vid.rowbytes as c_int,
            host_basepal,
        );

        D_DisableBackBufferAccess(); // for adapters that can't stay mapped in

        Con_Printf(c"Wrote %s\n".as_ptr(), pcxname.as_ptr());
    }

    //=============================================================================

    /*
    ===============
    SCR_BeginLoadingPlaque
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_BeginLoadingPlaque() {
        S_StopAllSounds(1); // true

        if cls.state != CA_CONNECTED {
            return;
        }
        if cls.signon != SIGNONS {
            return;
        }

        // redraw with no console and the loading plaque
        Con_ClearNotify();
        scr_centertime_off = 0.0;
        scr_con_current = 0.0;

        scr_drawloading = 1; // true
        scr_fullupdate = 0;
        Sbar_Changed();
        SCR_UpdateScreen();
        scr_drawloading = 0; // false

        scr_disabled_for_loading = 1; // true
        scr_disabled_time = realtime as f32;
        scr_fullupdate = 0;
    }

    /*
    ===============
    SCR_EndLoadingPlaque
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_EndLoadingPlaque() {
        scr_drawloading = 0;
        scr_disabled_for_loading = 0; // false
        scr_fullupdate = 0;
        Con_ClearNotify();
    }

    //=============================================================================

    #[no_mangle]
    pub unsafe extern "C" fn SCR_DrawNotifyString() {
        let mut x: c_int;

        let mut start: *mut c_char = scr_notifystring;

        let mut y: c_int = (vid.height as f32 * 0.35) as c_int;

        loop {
            // scan the width of the line
            let mut l: c_int = 0;
            while l < 40 {
                if *start.offset(l as isize) == b'\n' as c_char
                    || *start.offset(l as isize) == 0
                {
                    break;
                }
                l += 1;
            }
            x = (vid.width as c_int - l * 8) / 2;
            let mut j: c_int = 0;
            while j < l {
                Draw_Character(x, y, *start.offset(j as isize) as c_int);
                j += 1;
                x += 8;
            }

            y += 8;

            while *start != 0 && *start != b'\n' as c_char {
                start = start.add(1);
            }

            if *start == 0 {
                break;
            }
            start = start.add(1); // skip the \n
        }
    }

    /*
    ==================
    SCR_ModalMessage

    Displays a text string in the center of the screen and waits for a Y or N
    keypress.
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_ModalMessage(text: *mut c_char) -> c_int {
        if cls.state == CA_DEDICATED {
            return 1; // true
        }

        scr_notifystring = text;

        // draw a fresh screen
        scr_fullupdate = 0;
        scr_drawdialog = 1; // true
        SCR_UpdateScreen();
        scr_drawdialog = 0; // false

        S_ClearBuffer(); // so dma doesn't loop current sound

        loop {
            key_count = -1; // wait for a key down and up
            Sys_SendKeyEvents();
            if key_lastpress == 'y' as c_int
                || key_lastpress == 'n' as c_int
                || key_lastpress == K_ESCAPE
            {
                break;
            }
        }

        scr_fullupdate = 0;
        SCR_UpdateScreen();

        (key_lastpress == 'y' as c_int) as c_int
    }

    //=============================================================================

    /*
    ===============
    SCR_BringDownConsole

    Brings the console down and fades the palettes back to normal
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_BringDownConsole() {
        scr_centertime_off = 0.0;

        let mut i: c_int = 0;
        while i < 20 && scr_conlines != scr_con_current {
            SCR_UpdateScreen();
            i += 1;
        }

        cl.cshifts[0].percent = 0; // no area contents palette on next frame
        VID_SetPalette(host_basepal);
    }

    /*
    ==================
    SCR_UpdateScreen

    This is called every frame, and can also be called explicitly to flush text
    to the screen.

    WARNING: be very careful calling this from elsewhere, because the refresh
    needs almost the entire 256k of stack space!
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_UpdateScreen() {
        let mut vrect = vrect_t {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            pnext: core::ptr::null_mut(),
        };

        if scr_skipupdate != 0 || block_drawing != 0 {
            return;
        }

        scr_copytop = 0;
        scr_copyeverything = 0;

        if scr_disabled_for_loading != 0 {
            if realtime - scr_disabled_time as f64 > 60.0 {
                scr_disabled_for_loading = 0; // false
                Con_Printf(c"load failed.\n".as_ptr());
            } else {
                return;
            }
        }

        if cls.state == CA_DEDICATED {
            return; // stdout only
        }

        if scr_initialized == 0 || con_initialized == 0 {
            return; // not initialized yet
        }

        if scr_viewsize.value != scr_update_oldscr_viewsize {
            scr_update_oldscr_viewsize = scr_viewsize.value;
            vid.recalc_refdef = 1;
        }

        //
        // check for vid changes
        //
        if oldfov != scr_fov.value {
            oldfov = scr_fov.value;
            vid.recalc_refdef = 1; // true
        }

        if scr_update_oldlcd_x != lcd_x.value {
            scr_update_oldlcd_x = lcd_x.value;
            vid.recalc_refdef = 1; // true
        }

        if oldscreensize != scr_viewsize.value {
            oldscreensize = scr_viewsize.value;
            vid.recalc_refdef = 1; // true
        }

        if vid.recalc_refdef != 0 {
            // something changed, so reorder the screen
            SCR_CalcRefdef();
        }

        //
        // do 3D refresh drawing, and then update the screen
        //
        D_EnableBackBufferAccess(); // of all overlay stuff if drawing directly

        let fu = scr_fullupdate;
        scr_fullupdate += 1;
        if fu < vid.numpages {
            // clear the entire screen
            scr_copyeverything = 1;
            Draw_TileClear(0, 0, vid.width as c_int, vid.height as c_int);
            Sbar_Changed();
        }

        pconupdate = core::ptr::null_mut();

        SCR_SetUpToDrawConsole();
        SCR_EraseCenterString();

        D_DisableBackBufferAccess(); // for adapters that can't stay mapped in

        let _scr_t0 = Sys_FloatTime(); // host_speeds breakdown: see end of fn
        VID_LockBuffer();

        V_RenderView();

        VID_UnlockBuffer();
        let _scr_t1 = Sys_FloatTime(); // after the software 3D raster

        D_EnableBackBufferAccess(); // of all overlay stuff if drawing directly

        if scr_drawdialog != 0 {
            Sbar_Draw();
            Draw_FadeScreen();
            SCR_DrawNotifyString();
            scr_copyeverything = 1; // true
        } else if scr_drawloading != 0 {
            SCR_DrawLoading();
            Sbar_Draw();
        } else if cl.intermission == 1 && key_dest == KEY_GAME {
            Sbar_IntermissionOverlay();
        } else if cl.intermission == 2 && key_dest == KEY_GAME {
            Sbar_FinaleOverlay();
            SCR_CheckDrawCenterString();
        } else if cl.intermission == 3 && key_dest == KEY_GAME {
            SCR_CheckDrawCenterString();
        } else {
            SCR_DrawRam();
            SCR_DrawNet();
            SCR_DrawTurtle();
            SCR_DrawFPS();
            SCR_DrawPause();
            SCR_CheckDrawCenterString();
            Sbar_Draw();
            SCR_DrawConsole();
            M_Draw();
        }

        D_DisableBackBufferAccess(); // for adapters that can't stay mapped in
        if !pconupdate.is_null() {
            D_UpdateRects(pconupdate);
        }

        V_UpdatePalette();

        //
        // update one of three areas
        //

        let _scr_t2 = Sys_FloatTime(); // before VID_Update (Metal present)
        if scr_copyeverything != 0 {
            vrect.x = 0;
            vrect.y = 0;
            vrect.width = vid.width as c_int;
            vrect.height = vid.height as c_int;
            vrect.pnext = core::ptr::null_mut();

            VID_Update(addr_of_mut!(vrect));
        } else if scr_copytop != 0 {
            vrect.x = 0;
            vrect.y = 0;
            vrect.width = vid.width as c_int;
            vrect.height = vid.height as c_int - sb_lines;
            vrect.pnext = core::ptr::null_mut();

            VID_Update(addr_of_mut!(vrect));
        } else {
            vrect.x = scr_vrect.x;
            vrect.y = scr_vrect.y;
            vrect.width = scr_vrect.width;
            vrect.height = scr_vrect.height;
            vrect.pnext = core::ptr::null_mut();

            VID_Update(addr_of_mut!(vrect));
        }

        let _scr_t3 = Sys_FloatTime(); // after the present
        if host_speeds.value != 0.0 {
            scr_hs_ar += _scr_t1 - _scr_t0; // V_RenderView (software 3D raster)
            scr_hs_ao += _scr_t2 - _scr_t1; // 2D overlays (HUD/console)
            scr_hs_ap += _scr_t3 - _scr_t2; // VID_Update (Metal encode + drawable present)
            scr_hs_nn += 1;
            if scr_hs_nn >= 60 {
                Con_Printf(
                    c"scr(avg/60): V_RenderView %.2f  overlay %.2f  present %.2f (ms)\n".as_ptr(),
                    scr_hs_ar / scr_hs_nn as f64 * 1000.0,
                    scr_hs_ao / scr_hs_nn as f64 * 1000.0,
                    scr_hs_ap / scr_hs_nn as f64 * 1000.0,
                );
                scr_hs_ar = 0.0;
                scr_hs_ao = 0.0;
                scr_hs_ap = 0.0;
                scr_hs_nn = 0;
            }
        }
    }

    /*
    ==================
    SCR_UpdateWholeScreen
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn SCR_UpdateWholeScreen() {
        scr_fullupdate = 0;
        SCR_UpdateScreen();
    }
}
