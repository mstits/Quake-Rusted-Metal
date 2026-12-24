//! Port of cl_demo.c — client demo recording and playback. CL_GetMessage's
//! playback path reads UNTRUSTED .dem FILE data (a 4-byte message length, three
//! view angles, then that many message bytes) before the bytes ever reach the
//! Rust MSG cursor / cl_parse, so it's a real file-parse attack surface: the
//! `cursize > MAX_MSGLEN` guard (kept faithfully) stops a malicious demo from
//! overflowing net_message.data. Also ports record/play/timedemo + the demo
//! header parse. No data globals — all state lives in cls/cl (owned elsewhere).
//!
//! Engine-gated; the timedemo regression IS this code (it drives CL_GetMessage),
//! so a wrong read keeps the demo from replaying to its exact frame count.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_state_t, client_static_t, sizebuf_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::{addr_of, addr_of_mut};

// FILE* is typed c_void to match the rest of the crate's libc externs. The
// bindgen cls.demofile field is *mut crate::ffi::FILE; df() casts it across.
type FILE = c_void;

const SIGNONS: c_int = 4;
const SVC_NOP: c_int = 1;
const SVC_DISCONNECT: c_int = 2;
const SRC_COMMAND: c_int = 1;
const CA_DISCONNECTED: c_uint = 1;
const CA_CONNECTED: c_uint = 2;
const MAX_OSPATH: usize = 1024;

extern "C" {
    static mut cls: client_static_t;
    static mut cl: client_state_t;
    fn Q_strncpy(dst: *mut c_char, src: *const c_char, count: c_int);
    static mut net_message: sizebuf_t;
    static host_framecount: c_int;
    static realtime: f64;
    static mut cmd_source: c_int;
    static com_gamedir: [c_char; MAX_OSPATH];

    // byte-order conversion (C function-pointer globals, set by COM_InitArgv)
    static LittleLong: unsafe extern "C" fn(c_int) -> c_int;
    static LittleFloat: unsafe extern "C" fn(f32) -> f32;

    // engine services
    fn NET_GetMessage(sock: *mut c_void) -> c_int;
    fn CL_Disconnect();
    fn COM_CheckParm(parm: *const c_char) -> c_int;
    fn Host_ShutdownServer(crash: c_uint);
    fn Sys_Quit();
    fn Sys_FloatTime() -> f64;
    fn SCR_EndLoadingPlaque();
    fn COM_FOpenFile(filename: *const c_char, file: *mut *mut FILE) -> c_int;
    fn COM_DefaultExtension(path: *mut c_char, extension: *const c_char);
    fn Cmd_Argc() -> c_int;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_ExecuteString(text: *const c_char, src: c_int);
    fn SZ_Clear(b: *mut sizebuf_t);
    fn MSG_WriteByte(b: *mut sizebuf_t, c: c_int);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Sys_Error(fmt: *const c_char, ...);
    fn va(fmt: *const c_char, ...) -> *mut c_char;

    // libc
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut FILE;
    fn fclose(f: *mut FILE) -> c_int;
    fn fread(ptr: *mut c_void, size: usize, n: usize, f: *mut FILE) -> usize;
    fn fwrite(ptr: *const c_void, size: usize, n: usize, f: *mut FILE) -> usize;
    fn fprintf(f: *mut FILE, fmt: *const c_char, ...) -> c_int;
    fn fflush(f: *mut FILE) -> c_int;
    fn getc(f: *mut FILE) -> c_int;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn strstr(haystack: *const c_char, needle: *const c_char) -> *mut c_char;
    fn atoi(s: *const c_char) -> c_int;
}

#[inline]
unsafe fn df() -> *mut FILE {
    cls.demofile as *mut FILE
}

#[no_mangle]
pub unsafe extern "C" fn CL_StopPlayback() {
    if cls.demoplayback == 0 {
        return;
    }
    fclose(df());
    cls.demoplayback = 0;
    cls.demofile = core::ptr::null_mut();
    cls.state = CA_DISCONNECTED;
    if cls.signon < SIGNONS { SCR_EndLoadingPlaque(); }

    if cls.timedemo != 0 {
        CL_FinishTimeDemo();
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_WriteDemoMessage() {
    let len = LittleLong(net_message.cursize);
    fwrite(addr_of!(len) as *const c_void, 4, 1, df());
    for i in 0..3 {
        let f = LittleFloat(cl.viewangles[i]);
        fwrite(addr_of!(f) as *const c_void, 4, 1, df());
    }
    fwrite(net_message.data as *const c_void, net_message.cursize as usize, 1, df());
    fflush(df());
}

#[no_mangle]
pub unsafe extern "C" fn CL_GetMessage() -> c_int {
    if cls.demoplayback != 0 {
        // decide if it is time to grab the next message
        if cls.signon == SIGNONS {
            // always grab until fully connected
            if cls.timedemo != 0 {
                if host_framecount == cls.td_lastframe {
                    return 0; // already read this frame's message
                }
                cls.td_lastframe = host_framecount;
                if let Some(window) = (*addr_of_mut!(BENCH)).as_mut() {
                    window.record(Sys_FloatTime());
                }
                // if this is the second frame, grab the real td_starttime so the
                // bogus time on the first frame doesn't count
                if host_framecount == cls.td_startframe + 1 {
                    cls.td_starttime = realtime as f32;
                }
            } else if cl.time <= cl.mtime[0] {
                return 0; // don't need another message yet
            }
        }

        // get the next message
        fread(addr_of_mut!(net_message.cursize) as *mut c_void, 4, 1, df());
        cl.mviewangles[1] = cl.mviewangles[0];
        for i in 0..3 {
            let mut f: f32 = 0.0;
            fread(addr_of_mut!(f) as *mut c_void, 4, 1, df());
            cl.mviewangles[0][i] = LittleFloat(f);
        }

        net_message.cursize = LittleLong(net_message.cursize);
        // A negative cursize slipped past C's guard and reached fread as a
        // huge size_t (the read came up short and playback stopped, but only
        // by accident). It is exactly the malicious-demo case this guard
        // exists for — reject it the same way as oversized.
        // D-DEMO-1 (audit fix): guard against the REAL buffer size. The port
        // bumped MAX_MSGLEN to 32000 while net_message stays SZ_Alloc'd
        // NET_MAXMESSAGE (8192); vanilla's guard constant (8000) sat BELOW
        // its buffer (8192), so capping at maxsize restores the vanilla
        // invariant — 32000 bytes poisoned the msg cursor 8KB past the end.
        // See DEVIATIONS.md.
        if net_message.cursize > net_message.maxsize || net_message.cursize < 0 {
            Sys_Error(c"Demo message > MAX_MSGLEN".as_ptr());
        }
        let r = fread(net_message.data as *mut c_void, net_message.cursize as usize, 1, df());
        if r != 1 {
            CL_StopPlayback();
            return 0;
        }

        return 1;
    }

    let mut r;
    loop {
        r = NET_GetMessage(cls.netcon as *mut c_void);

        if r != 1 && r != 2 {
            return r;
        }

        // discard nop keepalive message
        if net_message.cursize == 1 && *net_message.data == SVC_NOP as u8 {
            Con_Printf(c"<-- server to client keepalive\n".as_ptr());
        } else {
            break;
        }
    }

    if cls.demorecording != 0 {
        CL_WriteDemoMessage();
    }

    r
}

#[no_mangle]
pub unsafe extern "C" fn CL_Stop_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }
    if cls.demorecording == 0 {
        Con_Printf(c"Not recording a demo.\n".as_ptr());
        return;
    }

    // write a disconnect message to the demo file
    SZ_Clear(addr_of_mut!(net_message));
    MSG_WriteByte(addr_of_mut!(net_message), SVC_DISCONNECT);
    CL_WriteDemoMessage();

    // finish up
    fclose(df());
    cls.demofile = core::ptr::null_mut();
    cls.demorecording = 0;
    Con_Printf(c"Completed demo\n".as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn CL_Record_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }

    let c = Cmd_Argc();
    if c != 2 && c != 3 && c != 4 {
        Con_Printf(c"record <demoname> [<map> [cd track]]\n".as_ptr());
        return;
    }

    if !strstr(Cmd_Argv(1), c"..".as_ptr()).is_null() {
        Con_Printf(c"Relative pathnames are not allowed.\n".as_ptr());
        return;
    }

    if c == 2 && cls.state == CA_CONNECTED {
        Con_Printf(c"Can not record - already connected to server\nClient demo recording must be started before connecting\n".as_ptr());
        return;
    }

    // write the forced cd track number, or -1
    let track;
    if c == 4 {
        track = atoi(Cmd_Argv(3));
        Con_Printf(c"Forcing CD track to %i\n".as_ptr(), cls.forcetrack);
    } else {
        track = -1;
    }

    let mut name: [c_char; MAX_OSPATH] = [0; MAX_OSPATH];
    sprintf(name.as_mut_ptr(), c"%s/%s".as_ptr(), addr_of!(com_gamedir) as *const c_char, Cmd_Argv(1));

    // start the map up
    if c > 2 {
        Cmd_ExecuteString(va(c"map %s".as_ptr(), Cmd_Argv(2)), SRC_COMMAND);
    }

    // open the demo file
    COM_DefaultExtension(name.as_mut_ptr(), c".dem".as_ptr());

    Con_Printf(c"recording to %s.\n".as_ptr(), name.as_ptr());
    cls.demofile = fopen(name.as_ptr(), c"wb".as_ptr()) as *mut crate::ffi::FILE;
    if cls.demofile.is_null() {
        Con_Printf(c"ERROR: couldn't open.\n".as_ptr());
        return;
    }

    cls.forcetrack = track;
    fprintf(df(), c"%i\n".as_ptr(), cls.forcetrack);

    cls.demorecording = 1;
}

#[no_mangle]
pub unsafe extern "C" fn CL_PlayDemo_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }
    if Cmd_Argc() != 2 {
        Con_Printf(c"play <demoname> : plays a demo\n".as_ptr());
        return;
    }

    // disconnect from server
    CL_Disconnect();

    // open the demo file
    let mut name: [c_char; 256] = [0; 256];
    // D-DEMO-2 (audit fix): C strcpy'd the argument (<= 2047 bytes, also
    // reachable remotely via svc_stufftext -> SRC_COMMAND) into name[256].
    // Q_strncpy writes <= 256 bytes total. See DEVIATIONS.md.
    Q_strncpy(name.as_mut_ptr(), Cmd_Argv(1), 255);
    COM_DefaultExtension(name.as_mut_ptr(), c".dem".as_ptr());

    Con_Printf(c"Playing demo from %s.\n".as_ptr(), name.as_ptr());
    COM_FOpenFile(name.as_ptr(), addr_of_mut!(cls.demofile) as *mut *mut FILE);
    if cls.demofile.is_null() {
        Con_Printf(c"ERROR: couldn't open.\n".as_ptr());
        SCR_EndLoadingPlaque();
        cls.demonum = -1; // stop demo loop
        return;
    }

    cls.demoplayback = 1;
    cls.state = CA_CONNECTED;
    cls.forcetrack = 0;

    // parse the leading "forcetrack\n" header (ZOID: fscanf is evil)
    let mut neg = false;
    loop {
        let ch = getc(df());
        if ch == b'\n' as c_int {
            break;
        }
        // D-DEMO-3 (audit fix): a demo truncated before the newline spun
        // this loop on EOF forever (vanilla hangs identically). End
        // playback gracefully instead. See DEVIATIONS.md.
        if ch < 0 {
            Con_Printf(c"Unexpected EOF reading forcetrack.\n".as_ptr());
            CL_StopPlayback();
            return;
        }
        if ch == b'-' as c_int {
            neg = true;
        } else {
            // C int arithmetic wraps; wrapping ops keep that shape in
            // debug builds too (a 10+ digit track value would panic).
            cls.forcetrack = cls
                .forcetrack
                .wrapping_mul(10)
                .wrapping_add(ch - b'0' as c_int);
        }
    }
    if neg {
        cls.forcetrack = cls.forcetrack.wrapping_neg();
    }
}

// Timedemos read one message per frame after sign-on. Measure consecutive
// frames on the monotonic clock, independent of the simulation time clamp.
struct FrameWindow {
    times: [f64; 60],
    count: usize,
    peak: f64,
}
impl Default for FrameWindow {
    fn default() -> Self {
        Self { times: [0.0; 60], count: 0, peak: 0.0 }
    }
}
impl FrameWindow {
    fn record(&mut self, now: f64) {
        let n = self.times.len();
        let slot = self.count % n;
        let elapsed = now - self.times[slot];
        if self.count >= n && elapsed > 0.0 {
            self.peak = self.peak.max(n as f64 / elapsed);
        }
        self.times[slot] = now;
        self.count += 1;
    }
}

// Like cls.timedemo, accessed exclusively on the host thread.
static mut BENCH: Option<FrameWindow> = None;

#[test]
fn peak_requires_sixty_complete_intervals() {
    let mut window = FrameWindow::default();
    for i in 0..60 { window.record(i as f64 / 120.0); }
    assert_eq!(window.peak, 0.0);
    window.record(0.5);
    assert_eq!(window.peak, 120.0);
    for i in 1..=60 { window.record(0.5 + i as f64 / 240.0); }
    window.record(2.0);
    assert_eq!(window.peak, 240.0);
}

#[no_mangle]
pub unsafe extern "C" fn CL_FinishTimeDemo() {
    cls.timedemo = 0;

    // the first frame didn't count
    let frames = (host_framecount - cls.td_startframe) - 1;
    let mut time = realtime as f32 - cls.td_starttime;
    if time == 0.0 {
        time = 1.0;
    }
    Con_Printf(
        c"%i frames %5.1f seconds %5.1f fps\n".as_ptr(),
        frames,
        time as f64,
        (frames as f32 / time) as f64,
    );

    if let Some(window) = (*addr_of_mut!(BENCH)).take() {
        if window.peak > 0.0 {
            Con_Printf(c"timedemo peak (60 frames): %.1f fps\n".as_ptr(), window.peak);
        }
    }

    // -timedemoexit: scripted benchmark mode (tests/bench_timedemo.sh). Quit
    // directly — Host_Quit_f would pop the confirm menu in-game and the
    // harness would hang on it.
    if COM_CheckParm(c"-timedemoexit".as_ptr()) != 0 {
        CL_Disconnect();
        Host_ShutdownServer(0);
        Sys_Quit();
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_TimeDemo_f() {
    if cmd_source != SRC_COMMAND {
        return;
    }
    if Cmd_Argc() != 2 {
        Con_Printf(c"timedemo <demoname> : gets demo speeds\n".as_ptr());
        return;
    }

    CL_PlayDemo_f();
    if cls.demoplayback == 0 { return; }
    BENCH = if COM_CheckParm(c"-benchstats".as_ptr()) != 0 {
        Some(FrameWindow::default())
    } else {
        None
    };

    // cls.td_starttime will be grabbed at the second frame of the demo, so all
    // the loading time doesn't get counted
    cls.timedemo = 1;
    cls.td_startframe = host_framecount;
    cls.td_lastframe = -1; // get a new message this frame
}
