//! Port of console.c — the dev console: the text scrollback ring, the notify
//! overlay, Con_CheckResize/Con_Init, the console + notify drawing, and the
//! toggle / clear / messagemode commands. Engine-gated like cvar.rs / keys.rs:
//! the whole file is FFI (globals shared with draw.c / screen.c / keys.rs, the
//! Draw_* / SCR_* / Sys_* glue), so there is no pure core to unit-test in
//! isolation — it is validated in-game.
//!
//! VARIADIC HOLDOUT: Con_Printf / Con_DPrintf / Con_SafePrintf / Con_DebugLog
//! `va_start`+`vsprintf` their own arguments. Stable Rust cannot *define* a
//! C-variadic function (that needs nightly `#![feature(c_variadic)]`), so —
//! exactly like `va()` in com_va.c — those four entry points must stay in C
//! (console.c). Everything they do *after* formatting into a buffer is ported
//! here as `con_printf_msg` / `con_dprintf_msg` / `con_safeprintf_msg`, so the
//! remaining C is the thinnest possible vsprintf shim. They are NOT `#[no_mangle]`
//! here, so they don't collide with the C definitions still in console.c.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_static_t, viddef_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::{addr_of, addr_of_mut};

// console.c #defines
const CON_TEXTSIZE: usize = 16384;
const NUM_CON_TIMES: usize = 4;
const MAXCMDLINE: usize = 256; // keys.h
const MAXPRINTMSG: usize = 4096;
const MAXGAMEDIRLEN: usize = 1000;
const MAX_OSPATH: usize = 1024;

// client.h: SIGNONS, cactive_t {ca_dedicated=0, ca_disconnected=1, ca_connected=2}
const SIGNONS: c_int = 4;
const CA_DEDICATED: c_uint = 0;
const CA_CONNECTED: c_uint = 2;

// keys.h keydest_t {key_game=0, key_console=1, key_message=2, key_menu=3}
const KEY_GAME: c_int = 0;
const KEY_CONSOLE: c_int = 1;
const KEY_MESSAGE: c_int = 2;

// open() flags for Con_DebugLog (fcntl.h on the target)
const O_WRONLY: c_int = 0x0001;
const O_CREAT: c_int = 0x0200;
const O_APPEND: c_int = 0x0008;

// cvar_t mirror — same layout as cvar.h / cvar.rs's CvarT (the Cvar_* API the
// difftest build links speaks this struct).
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

// xcommand_t — void(*)(void)
type Xcommand = Option<unsafe extern "C" fn()>;

// ---------------------------------------------------------------------------
// console.c file globals (same C initializers / zero-init)
// ---------------------------------------------------------------------------
#[no_mangle]
pub static mut con_linewidth: c_int = 0;

#[no_mangle]
pub static mut con_cursorspeed: f32 = 4.0;

#[no_mangle]
pub static mut con_forcedup: c_uint = 0; // qboolean

#[no_mangle]
pub static mut con_totallines: c_int = 0; // total lines in console scrollback
#[no_mangle]
pub static mut con_backscroll: c_int = 0; // lines up from bottom to display
#[no_mangle]
pub static mut con_current: c_int = 0; // where next message will be printed
#[no_mangle]
pub static mut con_x: c_int = 0; // offset in current line for next print
#[no_mangle]
pub static mut con_text: *mut c_char = core::ptr::null_mut();

#[no_mangle]
static mut con_notifytime: CvarT = CvarT {
    name: c"con_notifytime".as_ptr(),
    string: c"3".as_ptr(),
    archive: 0,
    server: 0,
    value: 0.0,
    next: core::ptr::null_mut(),
}; // seconds

#[no_mangle]
pub static mut con_times: [f32; NUM_CON_TIMES] = [0.0; NUM_CON_TIMES]; // realtime
                                                                       // the line was generated, for transparent notify lines

#[no_mangle]
pub static mut con_vislines: c_int = 0;

#[no_mangle]
pub static mut con_debuglog: c_uint = 0; // qboolean

#[no_mangle]
pub static mut con_initialized: c_uint = 0; // qboolean

#[no_mangle]
pub static mut con_notifylines: c_int = 0; // scan lines to clear for notify lines

// Con_Print's `static int cr;`
static mut con_print_cr: c_int = 0;
// Con_Printf's `static qboolean inupdate;`
static mut con_printf_inupdate: c_uint = 0;
// Con_DebugLog's `static char data[1024];`
#[no_mangle]
pub static mut con_debuglog_data: [c_char; 1024] = [0; 1024];

// ---------------------------------------------------------------------------
// externs
// ---------------------------------------------------------------------------
extern "C" {
    // central client state + the video def (owned by cl_main.rs / the engine)
    static mut cls: client_static_t;
    static mut vid: viddef_t;

    // keys.c globals — now owned by keys.rs (engine module #[no_mangle] statics)
    static mut key_dest: c_int; // keydest_t
    static mut key_count: c_int;
    static mut key_lines: [[u8; MAXCMDLINE]; 32];
    static mut edit_line: c_int;
    static mut key_linepos: c_int;
    static mut team_message: c_int; // qboolean
    static mut chat_buffer: [u8; 32];

    // screen.c globals
    static mut clearnotify: c_int;
    static mut scr_copytop: c_int;
    static mut scr_disabled_for_loading: c_int; // qboolean
    // host.c / quakedef.h
    static mut realtime: f64;
    static developer: CvarT;
    // qcommon.c
    static com_gamedir: [c_char; MAX_OSPATH];

    // --- functions called from console.c ---
    // draw.c
    fn Draw_Character(x: c_int, y: c_int, num: c_int);
    fn Draw_String(x: c_int, y: c_int, str_: *const c_char);
    fn Draw_ConsoleBackground(lines: c_int);

    // screen.c
    fn SCR_UpdateScreen();
    fn SCR_EndLoadingPlaque();

    // menu.c
    fn M_Menu_Main_f();

    // sound.c
    fn S_LocalSound(s: *const c_char);

    // sys
    fn Sys_Printf(fmt: *const c_char, ...);
    fn Sys_FloatTime() -> f64;
    fn Sys_SendKeyEvents();

    // common / zone
    fn COM_CheckParm(parm: *const c_char) -> c_int;
    fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
    fn va(fmt: *const c_char, ...) -> *mut c_char;

    // cvar / cmd
    fn Cvar_RegisterVariable(variable: *mut CvarT);
    fn Cmd_AddCommand(cmd_name: *const c_char, function: Xcommand);

    // Q_* string / mem helpers (qcommon.rs — count is c_int, matching the C macros)
    fn Q_memset(dest: *mut c_void, fill: c_int, count: c_int);
    fn Q_memcpy(dest: *mut c_void, src: *const c_void, count: c_int);

    // libc
    fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void;
    fn strlen(s: *const c_char) -> usize;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn unlink(path: *const c_char) -> c_int;
    fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
    fn write(fd: c_int, buf: *const c_void, nbyte: usize) -> isize;
    fn close(fd: c_int) -> c_int;
}

// con_text[i] as a writable byte pointer (con_text is `char*`)
#[inline]
unsafe fn con_text_at(i: c_int) -> *mut c_char {
    con_text.offset(i as isize)
}

/*
================
Con_ToggleConsole_f
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_ToggleConsole_f() {
    if key_dest == KEY_CONSOLE {
        if cls.state == CA_CONNECTED {
            key_dest = KEY_GAME;
            key_lines[edit_line as usize][1] = 0; // clear any typing
            key_linepos = 1;
        } else {
            M_Menu_Main_f();
        }
    } else {
        key_dest = KEY_CONSOLE;
    }

    SCR_EndLoadingPlaque();
    memset(
        addr_of_mut!(con_times) as *mut c_void,
        0,
        core::mem::size_of_val(&*addr_of!(con_times)),
    );
}

/*
================
Con_Clear_f
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_Clear_f() {
    if !con_text.is_null() {
        Q_memset(con_text as *mut c_void, b' ' as c_int, CON_TEXTSIZE as c_int);
    }
}

/*
================
Con_ClearNotify
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_ClearNotify() {
    for i in 0..NUM_CON_TIMES {
        con_times[i] = 0.0;
    }
}

/*
================
Con_MessageMode_f
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_MessageMode_f() {
    key_dest = KEY_MESSAGE;
    team_message = 0; // false
}

/*
================
Con_MessageMode2_f
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_MessageMode2_f() {
    key_dest = KEY_MESSAGE;
    team_message = 1; // true
}

/*
================
Con_CheckResize

If the line width has changed, reformat the buffer.
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_CheckResize() {
    // C: int width = (vid.width >> 3) - 2;  (vid.width is unsigned, result -> int)
    let width: c_int = ((vid.width >> 3) as c_int) - 2;

    if width == con_linewidth {
        return;
    }

    if width < 1 {
        // video hasn't been initialized yet
        let width = 38;
        con_linewidth = width;
        con_totallines = CON_TEXTSIZE as c_int / con_linewidth;
        Q_memset(con_text as *mut c_void, b' ' as c_int, CON_TEXTSIZE as c_int);
    } else {
        let oldwidth = con_linewidth;
        con_linewidth = width;
        let oldtotallines = con_totallines;
        con_totallines = CON_TEXTSIZE as c_int / con_linewidth;
        let mut numlines = oldtotallines;

        if con_totallines < numlines {
            numlines = con_totallines;
        }

        let mut numchars = oldwidth;

        if con_linewidth < numchars {
            numchars = con_linewidth;
        }

        // char tbuf[CON_TEXTSIZE];
        let mut tbuf = [0 as c_char; CON_TEXTSIZE];
        Q_memcpy(
            tbuf.as_mut_ptr() as *mut c_void,
            con_text as *const c_void,
            CON_TEXTSIZE as c_int,
        );
        Q_memset(con_text as *mut c_void, b' ' as c_int, CON_TEXTSIZE as c_int);

        for i in 0..numlines {
            for j in 0..numchars {
                let dst = (con_totallines - 1 - i) * con_linewidth + j;
                let src = ((con_current - i + oldtotallines) % oldtotallines) * oldwidth + j;
                *con_text_at(dst) = tbuf[src as usize];
            }
        }

        Con_ClearNotify();
    }

    con_backscroll = 0;
    con_current = con_totallines - 1;
}

/*
================
Con_Init
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_Init() {
    let mut temp = [0 as c_char; MAXGAMEDIRLEN + 1];
    let t2 = c"/qconsole.log";

    con_debuglog = COM_CheckParm(c"-condebug".as_ptr()) as c_uint;

    if con_debuglog != 0 {
        if strlen(addr_of!(com_gamedir) as *const c_char)
            < (MAXGAMEDIRLEN - strlen(t2.as_ptr()))
        {
            sprintf(
                temp.as_mut_ptr(),
                c"%s%s".as_ptr(),
                addr_of!(com_gamedir) as *const c_char,
                t2.as_ptr(),
            );
            unlink(temp.as_ptr());
        }
    }

    con_text = Hunk_AllocName(CON_TEXTSIZE as c_int, c"context".as_ptr()) as *mut c_char;
    Q_memset(con_text as *mut c_void, b' ' as c_int, CON_TEXTSIZE as c_int);
    con_linewidth = -1;
    Con_CheckResize();

    Con_Printf(c"Console initialized.\n".as_ptr());

    //
    // register our commands
    //
    Cvar_RegisterVariable(addr_of_mut!(con_notifytime));

    Cmd_AddCommand(c"toggleconsole".as_ptr(), Some(Con_ToggleConsole_f));
    Cmd_AddCommand(c"messagemode".as_ptr(), Some(Con_MessageMode_f));
    Cmd_AddCommand(c"messagemode2".as_ptr(), Some(Con_MessageMode2_f));
    Cmd_AddCommand(c"clear".as_ptr(), Some(Con_Clear_f));
    con_initialized = 1; // true
}

/*
===============
Con_Linefeed
===============
*/
#[no_mangle]
pub unsafe extern "C" fn Con_Linefeed() {
    con_x = 0;
    con_current += 1;
    Q_memset(
        con_text_at((con_current % con_totallines) * con_linewidth) as *mut c_void,
        b' ' as c_int,
        con_linewidth,
    );
}

/*
================
Con_Print

Handles cursor positioning, line wrapping, etc
All console printing must go through this in order to be logged to disk
If no console is visible, the notify window will pop up.
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_Print(mut txt: *const c_char) {
    con_backscroll = 0;

    // txt[0] is a `char` (signed on the target); compared against int 1/2
    let mask: c_int;
    if (*txt as c_int) == 1 {
        mask = 128; // go to colored text
        S_LocalSound(c"misc/talk.wav".as_ptr()); // play talk wav
        txt = txt.add(1);
    } else if (*txt as c_int) == 2 {
        mask = 128; // go to colored text
        txt = txt.add(1);
    } else {
        mask = 0;
    }

    loop {
        let c = *txt as c_int; // signed char promotion, matching C
        if c == 0 {
            break;
        }

        // count word length
        let mut l = 0;
        while l < con_linewidth {
            // txt[l] <= ' ' — signed char compare against int 32
            if (*txt.offset(l as isize) as c_int) <= b' ' as c_int {
                break;
            }
            l += 1;
        }

        // word wrap
        if l != con_linewidth && (con_x + l > con_linewidth) {
            con_x = 0;
        }

        txt = txt.add(1);

        if con_print_cr != 0 {
            con_current -= 1;
            con_print_cr = 0; // false
        }

        if con_x == 0 {
            Con_Linefeed();
            // mark time for transparent overlay
            if con_current >= 0 {
                con_times[(con_current % NUM_CON_TIMES as c_int) as usize] = realtime as f32;
            }
        }

        match c {
            n if n == b'\n' as c_int => {
                con_x = 0;
            }
            n if n == b'\r' as c_int => {
                con_x = 0;
                con_print_cr = 1;
            }
            _ => {
                // display character and advance
                let y = con_current % con_totallines;
                *con_text_at(y * con_linewidth + con_x) = (c | mask) as c_char;
                con_x += 1;
                if con_x >= con_linewidth {
                    con_x = 0;
                }
            }
        }
    }
}

/*
================
Con_DebugLog

VARIADIC HOLDOUT — must stay in console.c (see file header). The post-format
work (open/append/close) is `con_debuglog_write`, which a C shim of the form
    void Con_DebugLog(char *file, char *fmt, ...) {
        va_list a; va_start(a, fmt);
        vsprintf(con_debuglog_data, fmt, a); va_end(a);
        con_debuglog_write(file);
    }
can call. Here we expose only the post-format half.
================
*/
#[no_mangle]
pub unsafe extern "C" fn con_debuglog_write(file: *const c_char) {
    let fd = open(file, O_WRONLY | O_CREAT | O_APPEND, 0o666);
    write(
        fd,
        addr_of!(con_debuglog_data) as *const c_void,
        strlen(addr_of!(con_debuglog_data) as *const c_char),
    );
    close(fd);
}

/*
================
Con_Printf

Handles cursor positioning, line wrapping, etc

VARIADIC HOLDOUT. `con_printf_msg` is everything Con_Printf does after the
`vsprintf(msg, fmt, argptr)`; the C shim formats into a buffer and forwards it.
================
*/
#[no_mangle]
pub unsafe extern "C" fn con_printf_msg(msg: *const c_char) {
    // also echo to debugging console
    Sys_Printf(c"%s".as_ptr(), msg);

    // log all messages to file
    if con_debuglog != 0 {
        // Con_DebugLog(va("%s/qconsole.log", com_gamedir), "%s", msg)
        let file = va(
            c"%s/qconsole.log".as_ptr(),
            addr_of!(com_gamedir) as *const c_char,
        );
        sprintf(
            addr_of_mut!(con_debuglog_data) as *mut c_char,
            c"%s".as_ptr(),
            msg,
        );
        con_debuglog_write(file);
    }

    if con_initialized == 0 {
        return;
    }

    if cls.state == CA_DEDICATED {
        return; // no graphics mode
    }

    // write it to the scrollable buffer
    Con_Print(msg);

    // update the screen if the console is displayed
    if cls.signon != SIGNONS && scr_disabled_for_loading == 0 {
        // protect against infinite loop if something in SCR_UpdateScreen calls
        // Con_Printf
        if con_printf_inupdate == 0 {
            con_printf_inupdate = 1; // true
            SCR_UpdateScreen();
            con_printf_inupdate = 0; // false
        }
    }
}

/*
================
Con_DPrintf

A Con_Printf that only shows up if the "developer" cvar is set.

VARIADIC HOLDOUT. `con_dprintf_msg` is the post-format half. Note the
`if (!developer.value) return;` guard is checked BEFORE formatting in C, so the
shim should mirror that ordering for side-effect parity (no behavioral diff,
since vsprintf has no observable effect, but kept faithful).
================
*/
#[no_mangle]
pub unsafe extern "C" fn con_dprintf_msg(msg: *const c_char) {
    if developer.value == 0.0 {
        return; // don't confuse non-developers with techie stuff...
    }
    con_printf_msg(msg);
}

/*
==================
Con_SafePrintf

Okay to call even when the screen can't be updated.

VARIADIC HOLDOUT. `con_safeprintf_msg` is the post-format half.
==================
*/
#[no_mangle]
pub unsafe extern "C" fn con_safeprintf_msg(msg: *const c_char) {
    let temp = scr_disabled_for_loading;
    scr_disabled_for_loading = 1; // true
    con_printf_msg(msg);
    scr_disabled_for_loading = temp;
}

/*
==============================================================================

DRAWING

==============================================================================
*/

/*
================
Con_DrawInput

The input line scrolls horizontally if typing goes beyond the right edge
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_DrawInput() {
    if key_dest != KEY_CONSOLE && con_forcedup == 0 {
        return; // don't draw anything
    }

    // char *text = key_lines[edit_line];
    let line_base: *mut c_char = addr_of_mut!(key_lines[edit_line as usize][0]) as *mut c_char;
    let mut text: *mut c_char = line_base;

    // add the cursor frame
    *text.offset(key_linepos as isize) =
        (10 + ((realtime * con_cursorspeed as f64) as c_int & 1)) as c_char;

    // fill out remainder with spaces
    let mut i = key_linepos + 1;
    while i < con_linewidth {
        *text.offset(i as isize) = b' ' as c_char;
        i += 1;
    }

    // prestep if horizontally scrolling
    if key_linepos >= con_linewidth {
        text = text.offset((1 + key_linepos - con_linewidth) as isize);
    }

    // draw it
    // (C computes `y = con_vislines-16;` but draws at con_vislines - 16)
    for i in 0..con_linewidth {
        Draw_Character(
            (i + 1) << 3,
            con_vislines - 16,
            *text.offset(i as isize) as c_int,
        );
    }

    // remove cursor
    key_lines[edit_line as usize][key_linepos as usize] = 0;
}

/*
================
Con_DrawNotify

Draws the last few lines of output transparently over the game top
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_DrawNotify() {
    let mut v: c_int = 0;

    let mut i = con_current - NUM_CON_TIMES as c_int + 1;
    while i <= con_current {
        if i < 0 {
            i += 1;
            continue;
        }
        let mut time = con_times[(i % NUM_CON_TIMES as c_int) as usize];
        if time == 0.0 {
            i += 1;
            continue;
        }
        time = realtime as f32 - time;
        if time > con_notifytime.value {
            i += 1;
            continue;
        }
        let text: *const c_char = con_text_at((i % con_totallines) * con_linewidth);

        clearnotify = 0;
        scr_copytop = 1;

        for x in 0..con_linewidth {
            Draw_Character((x + 1) << 3, v, *text.offset(x as isize) as c_int);
        }

        v += 8;
        i += 1;
    }

    if key_dest == KEY_MESSAGE {
        clearnotify = 0;
        scr_copytop = 1;

        let mut x: c_int = 0;

        Draw_String(8, v, c"say:".as_ptr());
        while chat_buffer[x as usize] != 0 {
            Draw_Character((x + 5) << 3, v, chat_buffer[x as usize] as c_int);
            x += 1;
        }
        Draw_Character(
            (x + 5) << 3,
            v,
            10 + ((realtime * con_cursorspeed as f64) as c_int & 1),
        );
        v += 8;
    }

    if v > con_notifylines {
        con_notifylines = v;
    }
}

/*
================
Con_DrawConsole

Draws the console with the solid background
The typing input line at the bottom should only be drawn if typing is allowed
================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_DrawConsole(lines: c_int, drawinput: c_uint) {
    if lines <= 0 {
        return;
    }

    // draw the background
    Draw_ConsoleBackground(lines);

    // draw the text
    con_vislines = lines;

    let rows = (lines - 16) >> 3; // rows of text to draw
    let mut y = lines - 16 - (rows << 3); // may start slightly negative

    let mut i = con_current - rows + 1;
    while i <= con_current {
        let mut j = i - con_backscroll;
        if j < 0 {
            j = 0;
        }
        let text: *const c_char = con_text_at((j % con_totallines) * con_linewidth);

        for x in 0..con_linewidth {
            Draw_Character((x + 1) << 3, y, *text.offset(x as isize) as c_int);
        }

        i += 1;
        y += 8;
    }

    // draw the input line
    if drawinput != 0 {
        Con_DrawInput();
    }
}

/*
==================
Con_NotifyBox
==================
*/
#[no_mangle]
pub unsafe extern "C" fn Con_NotifyBox(text: *const c_char) {
    // during startup for sound / cd warnings
    Con_Printf(
        c"\n\n\x1d\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1f\n"
            .as_ptr(),
    );

    Con_Printf(text);

    Con_Printf(c"Press a key.\n".as_ptr());
    Con_Printf(
        c"\x1d\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1e\x1f\n"
            .as_ptr(),
    );

    key_count = -2; // wait for a key down and up
    key_dest = KEY_CONSOLE;

    loop {
        let t1 = Sys_FloatTime();
        SCR_UpdateScreen();
        Sys_SendKeyEvents();
        let t2 = Sys_FloatTime();
        realtime += t2 - t1; // make the cursor blink
        if key_count >= 0 {
            break;
        }
    }

    Con_Printf(c"\n".as_ptr());
    key_dest = KEY_GAME;
    realtime = 0.0; // put the cursor back to invisible
}

// Con_Printf / Con_DPrintf / Con_SafePrintf / Con_DebugLog are declared in the
// extern block above and remain defined in console.c (the vsprintf shim). The
// post-format Rust halves (con_printf_msg / con_dprintf_msg / con_safeprintf_msg
// / con_debuglog_write) above carry the ported logic so the C shim is minimal.
extern "C" {
    fn Con_Printf(fmt: *const c_char, ...);
}
