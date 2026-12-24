//! Port of cmd.c (foundational) — the console command system: the command-text
//! buffer (Cbuf_*), tokenizer, command registry (Cmd_*), and aliases. High
//! reference surface (every console command / config exec / `stuffcmds`).
//! Engine-gated. NOTE: promoted without a runtime check this session — link +
//! diff-suite only; validate with +map / config exec next run.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_static_t, sizebuf_t};
use core::ffi::{c_char, c_int, c_uint, c_void};

const MAX_ALIAS_NAME: usize = 32;
const MAX_ARGS: usize = 80;
const CLC_STRINGCMD: c_int = 4;
const CA_CONNECTED: c_uint = 2; // cactive_t: ca_dedicated=0, ca_disconnected=1, ca_connected=2
const SRC_COMMAND: c_int = 1;

type Xcommand = Option<unsafe extern "C" fn()>;

#[repr(C)]
struct CmdFunction {
    next: *mut CmdFunction,
    name: *const c_char,
    function: Xcommand,
}
#[repr(C)]
struct CmdAlias {
    next: *mut CmdAlias,
    name: [c_char; MAX_ALIAS_NAME],
    value: *mut c_char,
}

static mut cmd_alias: *mut CmdAlias = core::ptr::null_mut();
static mut cmd_wait: c_int = 0;
static mut cmd_text: sizebuf_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
static mut cmd_argc: c_int = 0;
static mut cmd_argv: [*mut c_char; MAX_ARGS] = [core::ptr::null_mut(); MAX_ARGS];
static mut cmd_args: *mut c_char = core::ptr::null_mut();
static mut cmd_functions: *mut CmdFunction = core::ptr::null_mut();
#[no_mangle]
static mut cmd_source: c_int = 0;

extern "C" {
    static mut cls: client_static_t;
    static host_initialized: c_uint;
    static mut com_token: [c_char; 1024];
    static com_argc: c_int;
    static com_argv: *mut *mut c_char;
    fn SZ_Alloc(buf: *mut sizebuf_t, startsize: c_int);
    fn SZ_Write(buf: *mut sizebuf_t, data: *const c_void, length: c_int);
    fn SZ_Clear(buf: *mut sizebuf_t);
    fn SZ_Print(buf: *mut sizebuf_t, data: *const c_char);
    fn MSG_WriteByte(buf: *mut sizebuf_t, c: c_int);
    fn Z_Malloc(size: c_int) -> *mut c_void;
    fn Z_Free(ptr: *mut c_void);
    fn Hunk_Alloc(size: c_int) -> *mut c_void;
    fn Hunk_LowMark() -> c_int;
    fn Hunk_FreeToLowMark(mark: c_int);
    fn COM_LoadHunkFile(path: *const c_char) -> *mut c_void;
    fn COM_Parse(data: *mut c_char) -> *mut c_char;
    fn Cvar_VariableString(name: *const c_char) -> *mut c_char;
    fn Cvar_Command() -> c_int;
    fn MQBridge_RestoreAudio();
    fn Con_Printf(fmt: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn Q_strlen(s: *const c_char) -> c_int;
    fn Q_strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_strcasecmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_strncmp(a: *const c_char, b: *const c_char, n: c_int) -> c_int;
    fn Q_strcpy(d: *mut c_char, s: *const c_char);
    fn Q_strcat(d: *mut c_char, s: *const c_char);
    fn Q_memcpy(d: *mut c_void, s: *const c_void, n: c_int);
    fn strlen(s: *const c_char) -> usize;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void;
}

unsafe extern "C" fn Cmd_Wait_f() {
    cmd_wait = 1;
}

// ---- command buffer ----
#[no_mangle]
pub unsafe extern "C" fn Cbuf_Init() {
    SZ_Alloc(core::ptr::addr_of_mut!(cmd_text), 8192);
}

#[no_mangle]
pub unsafe extern "C" fn Cbuf_AddText(text: *const c_char) {
    let l = Q_strlen(text);
    if cmd_text.cursize + l >= cmd_text.maxsize {
        Con_Printf(c"Cbuf_AddText: overflow\n".as_ptr());
        return;
    }
    SZ_Write(core::ptr::addr_of_mut!(cmd_text), text as *const c_void, l);
}

#[no_mangle]
pub unsafe extern "C" fn Cbuf_InsertText(text: *const c_char) {
    let templen = cmd_text.cursize;
    let temp = if templen != 0 {
        let t = Z_Malloc(templen);
        Q_memcpy(t, cmd_text.data as *const c_void, templen);
        SZ_Clear(core::ptr::addr_of_mut!(cmd_text));
        t
    } else {
        core::ptr::null_mut()
    };

    Cbuf_AddText(text);

    if templen != 0 {
        SZ_Write(core::ptr::addr_of_mut!(cmd_text), temp, templen);
        Z_Free(temp);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cbuf_Execute() {
    let mut line = [0 as c_char; 1024];
    while cmd_text.cursize != 0 {
        // find a \n or ; line break (not inside quotes)
        let text = cmd_text.data as *mut c_char;
        let mut quotes = 0;
        let mut i = 0;
        while i < cmd_text.cursize {
            if *text.offset(i as isize) == b'"' as c_char {
                quotes += 1;
            }
            if quotes & 1 == 0 && *text.offset(i as isize) == b';' as c_char {
                break;
            }
            if *text.offset(i as isize) == b'\n' as c_char {
                break;
            }
            i += 1;
        }

        // C memcpy'd up to cursize (8192) bytes into the 1024-byte stack
        // buffer and wrote the NUL past it (stack smash on a >=1024-char line,
        // e.g. hostile stufftext). Don't abort: truncate the command to fit.
        let n = (i as usize).min(line.len() - 1);
        memcpy(line.as_mut_ptr() as *mut c_void, text as *const c_void, n);
        line[n] = 0;

        // delete the text from the buffer and move remaining down
        if i == cmd_text.cursize {
            cmd_text.cursize = 0;
        } else {
            i += 1;
            cmd_text.cursize -= i;
            Q_memcpy(text as *mut c_void, text.offset(i as isize) as *const c_void, cmd_text.cursize);
        }

        Cmd_ExecuteString(line.as_ptr(), SRC_COMMAND);

        if cmd_wait != 0 {
            // leave the rest for next frame
            cmd_wait = 0;
            break;
        }
    }
}

// ---- script commands ----
unsafe extern "C" fn Cmd_StuffCmds_f() {
    if Cmd_Argc() != 1 {
        Con_Printf(c"stuffcmds : execute command line parameters\n".as_ptr());
        return;
    }

    MQBridge_RestoreAudio(); // Mods may skip autoexec.cfg.
    let mut s = 0;
    for i in 1..com_argc {
        let a = *com_argv.offset(i as isize);
        if a.is_null() {
            continue;
        }
        s += Q_strlen(a) + 1;
    }
    if s == 0 {
        return;
    }

    let text = Z_Malloc(s + 1) as *mut c_char;
    *text = 0;
    for i in 1..com_argc {
        let a = *com_argv.offset(i as isize);
        if a.is_null() {
            continue;
        }
        Q_strcat(text, a);
        if i != com_argc - 1 {
            Q_strcat(text, c" ".as_ptr());
        }
    }

    let build = Z_Malloc(s + 1) as *mut c_char;
    *build = 0;
    let mut i = 0;
    while i < s - 1 {
        if *text.offset(i as isize) == b'+' as c_char {
            i += 1;
            let mut j = i;
            while *text.offset(j as isize) != b'+' as c_char
                && *text.offset(j as isize) != b'-' as c_char
                && *text.offset(j as isize) != 0
            {
                j += 1;
            }
            let c = *text.offset(j as isize);
            *text.offset(j as isize) = 0;
            Q_strcat(build, text.offset(i as isize));
            Q_strcat(build, c"\n".as_ptr());
            *text.offset(j as isize) = c;
            i = j - 1;
        }
        i += 1;
    }

    if *build != 0 {
        Cbuf_InsertText(build);
    }
    Z_Free(text as *mut c_void);
    Z_Free(build as *mut c_void);
}

unsafe extern "C" fn Cmd_Exec_f() {
    if Cmd_Argc() != 2 {
        Con_Printf(c"exec <filename> : execute a script file\n".as_ptr());
        return;
    }
    if Q_strcasecmp(Cmd_Argv(1), c"autoexec.cfg".as_ptr()) == 0 {
        MQBridge_RestoreAudio();
    }
    let mark = Hunk_LowMark();
    let f = COM_LoadHunkFile(Cmd_Argv(1)) as *mut c_char;
    if f.is_null() {
        Con_Printf(c"couldn't exec %s\n".as_ptr(), Cmd_Argv(1));
        return;
    }
    Con_Printf(c"execing %s\n".as_ptr(), Cmd_Argv(1));
    Cbuf_InsertText(f);
    Hunk_FreeToLowMark(mark);
}

unsafe extern "C" fn Cmd_Echo_f() {
    for i in 1..Cmd_Argc() {
        Con_Printf(c"%s ".as_ptr(), Cmd_Argv(i));
    }
    Con_Printf(c"\n".as_ptr());
}

unsafe fn copy_string(input: *const c_char) -> *mut c_char {
    let out = Z_Malloc(strlen(input) as c_int + 1) as *mut c_char;
    strcpy(out, input);
    out
}

unsafe extern "C" fn Cmd_Alias_f() {
    if Cmd_Argc() == 1 {
        Con_Printf(c"Current alias commands:\n".as_ptr());
        let mut a = cmd_alias;
        while !a.is_null() {
            Con_Printf(c"%s : %s\n".as_ptr(), (*a).name.as_ptr(), (*a).value);
            a = (*a).next;
        }
        return;
    }

    let s = Cmd_Argv(1);
    if strlen(s) >= MAX_ALIAS_NAME {
        Con_Printf(c"Alias name is too long\n".as_ptr());
        return;
    }

    // reuse existing alias if present
    let mut a = cmd_alias;
    while !a.is_null() {
        if strcmp(s, (*a).name.as_ptr()) == 0 {
            Z_Free((*a).value as *mut c_void);
            break;
        }
        a = (*a).next;
    }

    if a.is_null() {
        a = Z_Malloc(core::mem::size_of::<CmdAlias>() as c_int) as *mut CmdAlias;
        (*a).next = cmd_alias;
        cmd_alias = a;
    }
    strcpy((*a).name.as_mut_ptr(), s);

    // copy the rest of the command line
    let mut cmd = [0 as c_char; 1024];
    cmd[0] = 0;
    let c = Cmd_Argc();
    for i in 2..c {
        strcat(cmd.as_mut_ptr(), Cmd_Argv(i));
        if i != c {
            strcat(cmd.as_mut_ptr(), c" ".as_ptr());
        }
    }
    strcat(cmd.as_mut_ptr(), c"\n".as_ptr());
    (*a).value = copy_string(cmd.as_ptr());
}

// ---- command execution ----
#[no_mangle]
pub unsafe extern "C" fn Cmd_Init() {
    Cmd_AddCommand(c"stuffcmds".as_ptr(), Some(Cmd_StuffCmds_f));
    Cmd_AddCommand(c"exec".as_ptr(), Some(Cmd_Exec_f));
    Cmd_AddCommand(c"echo".as_ptr(), Some(Cmd_Echo_f));
    Cmd_AddCommand(c"alias".as_ptr(), Some(Cmd_Alias_f));
    Cmd_AddCommand(c"cmd".as_ptr(), Some(Cmd_ForwardToServer));
    Cmd_AddCommand(c"wait".as_ptr(), Some(Cmd_Wait_f));
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_Argc() -> c_int {
    cmd_argc
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_Argv(arg: c_int) -> *mut c_char {
    if (arg as c_uint) >= cmd_argc as c_uint {
        return c"".as_ptr() as *mut c_char;
    }
    cmd_argv[arg as usize]
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_Args() -> *mut c_char {
    cmd_args
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_TokenizeString(mut text: *mut c_char) {
    for i in 0..cmd_argc {
        Z_Free(cmd_argv[i as usize] as *mut c_void);
    }
    cmd_argc = 0;
    cmd_args = core::ptr::null_mut();
    let ct = core::ptr::addr_of_mut!(com_token) as *mut c_char;

    loop {
        // skip whitespace up to a newline
        while *text != 0 && *text <= b' ' as c_char && *text != b'\n' as c_char {
            text = text.add(1);
        }
        if *text == b'\n' as c_char {
            break; // newline separates commands; remaining text is unused after the loop
        }
        if *text == 0 {
            return;
        }
        if cmd_argc == 1 {
            cmd_args = text;
        }
        text = COM_Parse(text);
        if text.is_null() {
            return;
        }
        if (cmd_argc as usize) < MAX_ARGS {
            cmd_argv[cmd_argc as usize] = Z_Malloc(Q_strlen(ct) + 1) as *mut c_char;
            Q_strcpy(cmd_argv[cmd_argc as usize], ct);
            cmd_argc += 1;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_AddCommand(cmd_name: *const c_char, function: Xcommand) {
    if host_initialized != 0 {
        Sys_Error(c"Cmd_AddCommand after host_initialized".as_ptr());
    }
    if *Cvar_VariableString(cmd_name) != 0 {
        Con_Printf(c"Cmd_AddCommand: %s already defined as a var\n".as_ptr(), cmd_name);
        return;
    }
    let mut cmd = cmd_functions;
    while !cmd.is_null() {
        if Q_strcmp(cmd_name, (*cmd).name) == 0 {
            Con_Printf(c"Cmd_AddCommand: %s already defined\n".as_ptr(), cmd_name);
            return;
        }
        cmd = (*cmd).next;
    }
    let cmd = Hunk_Alloc(core::mem::size_of::<CmdFunction>() as c_int) as *mut CmdFunction;
    (*cmd).name = cmd_name;
    (*cmd).function = function;
    (*cmd).next = cmd_functions;
    cmd_functions = cmd;
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_Exists(cmd_name: *const c_char) -> c_int {
    let mut cmd = cmd_functions;
    while !cmd.is_null() {
        if Q_strcmp(cmd_name, (*cmd).name) == 0 {
            return 1;
        }
        cmd = (*cmd).next;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_CompleteCommand(partial: *const c_char) -> *mut c_char {
    let len = Q_strlen(partial);
    if len == 0 {
        return core::ptr::null_mut();
    }
    let mut cmd = cmd_functions;
    while !cmd.is_null() {
        if Q_strncmp(partial, (*cmd).name, len) == 0 {
            return (*cmd).name as *mut c_char;
        }
        cmd = (*cmd).next;
    }
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_ExecuteString(text: *const c_char, src: c_int) {
    cmd_source = src;
    Cmd_TokenizeString(text as *mut c_char);

    if Cmd_Argc() == 0 {
        return; // no tokens
    }

    // check functions
    let mut cmd = cmd_functions;
    while !cmd.is_null() {
        if Q_strcasecmp(cmd_argv[0], (*cmd).name) == 0 {
            if let Some(f) = (*cmd).function {
                f();
            }
            return;
        }
        cmd = (*cmd).next;
    }

    // check aliases
    let mut a = cmd_alias;
    while !a.is_null() {
        if Q_strcasecmp(cmd_argv[0], (*a).name.as_ptr()) == 0 {
            Cbuf_InsertText((*a).value);
            return;
        }
        a = (*a).next;
    }

    // check cvars
    if Cvar_Command() == 0 {
        Con_Printf(c"Unknown command \"%s\"\n".as_ptr(), Cmd_Argv(0));
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_ForwardToServer() {
    if cls.state != CA_CONNECTED {
        Con_Printf(c"Can't \"%s\", not connected\n".as_ptr(), Cmd_Argv(0));
        return;
    }
    if cls.demoplayback != 0 {
        return;
    }
    let m = core::ptr::addr_of_mut!(cls.message);
    MSG_WriteByte(m, CLC_STRINGCMD);
    if Q_strcasecmp(Cmd_Argv(0), c"cmd".as_ptr()) != 0 {
        SZ_Print(m, Cmd_Argv(0));
        SZ_Print(m, c" ".as_ptr());
    }
    if Cmd_Argc() > 1 {
        SZ_Print(m, Cmd_Args());
    } else {
        SZ_Print(m, c"\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cmd_CheckParm(parm: *const c_char) -> c_int {
    if parm.is_null() {
        Sys_Error(c"Cmd_CheckParm: NULL".as_ptr());
    }
    for i in 1..Cmd_Argc() {
        if Q_strcasecmp(parm, Cmd_Argv(i)) == 0 {
            return i;
        }
    }
    0
}
