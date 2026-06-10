//! Port of cvar.c (foundational) — the console-variable registry. Owns the
//! cvar_vars linked list every cvar_t (C and Rust) registers into. High
//! reference surface but simple. Engine-gated; validated at runtime (the game
//! can't start without working cvars). Q_atof is used (not libc atof) — it
//! parses hex/char literals the engine relies on.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::server_t;
use core::ffi::{c_char, c_int, c_uint, c_void};

#[repr(C)]
struct CvarT {
    name: *mut c_char,
    string: *mut c_char,
    archive: c_uint,
    server: c_uint,
    value: f32,
    next: *mut CvarT,
}

#[no_mangle]
static mut cvar_vars: *mut CvarT = core::ptr::null_mut();

extern "C" {
    static mut sv: server_t;
    fn Z_Malloc(size: c_int) -> *mut c_void;
    fn Z_Free(ptr: *mut c_void);
    fn Q_strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_strncmp(a: *const c_char, b: *const c_char, n: c_int) -> c_int;
    fn Q_strlen(s: *const c_char) -> c_int;
    fn Q_strcpy(d: *mut c_char, s: *const c_char);
    fn Q_atof(s: *const c_char) -> f32;
    fn Con_Printf(fmt: *const c_char, ...);
    fn Cmd_Exists(name: *const c_char) -> c_uint;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_Argc() -> c_int;
    fn SV_BroadcastPrintf(fmt: *const c_char, ...);
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn fprintf(stream: *mut c_void, fmt: *const c_char, ...) -> c_int;
}

#[no_mangle]
unsafe extern "C" fn Cvar_FindVar(var_name: *const c_char) -> *mut CvarT {
    let mut var = cvar_vars;
    while !var.is_null() {
        if Q_strcmp(var_name, (*var).name) == 0 {
            return var;
        }
        var = (*var).next;
    }
    core::ptr::null_mut()
}

#[no_mangle]
unsafe extern "C" fn Cvar_VariableValue(var_name: *const c_char) -> f32 {
    let var = Cvar_FindVar(var_name);
    if var.is_null() {
        return 0.0;
    }
    Q_atof((*var).string)
}

#[no_mangle]
unsafe extern "C" fn Cvar_VariableString(var_name: *const c_char) -> *mut c_char {
    let var = Cvar_FindVar(var_name);
    if var.is_null() {
        return c"".as_ptr() as *mut c_char;
    }
    (*var).string
}

#[no_mangle]
unsafe extern "C" fn Cvar_CompleteVariable(partial: *const c_char) -> *mut c_char {
    let len = Q_strlen(partial);
    if len == 0 {
        return core::ptr::null_mut();
    }
    let mut cvar = cvar_vars;
    while !cvar.is_null() {
        if Q_strncmp(partial, (*cvar).name, len) == 0 {
            return (*cvar).name;
        }
        cvar = (*cvar).next;
    }
    core::ptr::null_mut()
}

#[no_mangle]
unsafe extern "C" fn Cvar_Set(var_name: *const c_char, value: *const c_char) {
    let var = Cvar_FindVar(var_name);
    if var.is_null() {
        // there is an error in C code if this happens
        Con_Printf(c"Cvar_Set: variable %s not found\n".as_ptr(), var_name);
        return;
    }

    let changed = Q_strcmp((*var).string, value);

    Z_Free((*var).string as *mut c_void);
    (*var).string = Z_Malloc(Q_strlen(value) + 1) as *mut c_char;
    Q_strcpy((*var).string, value);
    (*var).value = Q_atof((*var).string);

    if (*var).server != 0 && changed != 0 && sv.active != 0 {
        SV_BroadcastPrintf(
            c"\"%s\" changed to \"%s\"\n".as_ptr(),
            (*var).name,
            (*var).string,
        );
    }
}

#[no_mangle]
unsafe extern "C" fn Cvar_SetValue(var_name: *const c_char, value: f32) {
    let mut val = [0 as c_char; 32];
    sprintf(val.as_mut_ptr(), c"%f".as_ptr(), value as f64);
    Cvar_Set(var_name, val.as_ptr());
}

#[no_mangle]
unsafe extern "C" fn Cvar_RegisterVariable(variable: *mut CvarT) {
    // already defined?
    if !Cvar_FindVar((*variable).name).is_null() {
        Con_Printf(c"Can't register variable %s, allready defined\n".as_ptr(), (*variable).name);
        return;
    }
    // overlaps a command?
    if Cmd_Exists((*variable).name) != 0 {
        Con_Printf(c"Cvar_RegisterVariable: %s is a command\n".as_ptr(), (*variable).name);
        return;
    }

    // copy the value off (future sets Z_Free it)
    let oldstr = (*variable).string;
    (*variable).string = Z_Malloc(Q_strlen(oldstr) + 1) as *mut c_char;
    Q_strcpy((*variable).string, oldstr);
    (*variable).value = Q_atof((*variable).string);

    // link it in
    (*variable).next = cvar_vars;
    cvar_vars = variable;
}

#[no_mangle]
unsafe extern "C" fn Cvar_Command() -> c_int {
    let v = Cvar_FindVar(Cmd_Argv(0));
    if v.is_null() {
        return 0;
    }
    if Cmd_Argc() == 1 {
        Con_Printf(c"\"%s\" is \"%s\"\n".as_ptr(), (*v).name, (*v).string);
        return 1;
    }
    Cvar_Set((*v).name, Cmd_Argv(1));
    1
}

#[no_mangle]
unsafe extern "C" fn Cvar_WriteVariables(f: *mut c_void) {
    let mut var = cvar_vars;
    while !var.is_null() {
        if (*var).archive != 0 {
            fprintf(f, c"%s \"%s\"\n".as_ptr(), (*var).name, (*var).string);
        }
        var = (*var).next;
    }
}
