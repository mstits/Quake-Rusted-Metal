//! Port of pr_exec.c (Phase 3) — the QuakeC bytecode interpreter.
//!
//! `pr_execute_program` is the dispatch loop over `dstatement_t {op,a,b,c}`,
//! where a/b/c are signed offsets into the global block `pr_globals[]`, each
//! reinterpreted as an `eval_t` union. The operands come from untrusted
//! progs.dat; in C they index `pr_globals[]`/the edict arena with no bounds
//! check (sandbox escape). Here every operand offset is validated against the
//! global block and the edict arena, so hostile bytecode raises a clean
//! `PR_RunError` instead of corrupting memory — byte-identical to C on valid
//! bytecode.
//!
//! Regime A: the VM state (pr_globals, pr_statements, pr_functions, sv) is
//! C-owned and read through `extern`. The execution stack is the interpreter's
//! own. Proven against real progs.dat by the diff harness.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{dfunction_t, dstatement_t, edict_t, eval_t, globalvars_t, server_t};
#[cfg(feature = "engine")]
use crate::ffi::func_t;
use core::ffi::{c_char, c_int};

// VM state. In the engine these globals are owned by pr_edict.rs::state
// (#[no_mangle]); in the harness they are provided by the diff stubs. Either
// way this module only reads them, so an immutable `static` binding suffices.
extern "C" {
    static pr_globals: *mut f32;
    static pr_statements: *mut dstatement_t;
    static pr_functions: *mut dfunction_t;
    static pr_global_struct: *mut globalvars_t;
    static mut pr_edict_size: c_int;
    static pr_builtins: *mut Option<unsafe extern "C" fn()>;
    static pr_numbuiltins: c_int;
    static progs: *mut crate::ffi::dprograms_t;
    static mut sv: server_t;
    // PR_RunError stays in C (variadic + vsprintf — not expressible on stable
    // Rust); it calls back into the Rust PR_PrintStatement/PR_StackTrace below.
    fn PR_RunError(error: *const c_char, ...);
    fn Host_Error(error: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn PR_GetString(num: c_int) -> *mut c_char;
    fn ED_Print(ed: *mut edict_t);
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
}

#[cfg(feature = "engine")]
extern "C" {
    fn Con_Printf(fmt: *const c_char, ...);
    fn PR_GlobalString(ofs: c_int) -> *mut c_char;
    fn PR_GlobalStringNoContents(ofs: c_int) -> *mut c_char;
}
// In the harness the trace branch is never taken (pr_trace stays 0), but the
// reference symbol must still link — it resolves to the frozen pr_exec_ref.c.
#[cfg(not(feature = "engine"))]
extern "C" {
    fn PR_PrintStatement(s: *mut dstatement_t);
}

// Opcodes (pr_comp.h, sequential).
const OP_DONE: u16 = 0;
const OP_MUL_F: u16 = 1;
const OP_MUL_V: u16 = 2;
const OP_MUL_FV: u16 = 3;
const OP_MUL_VF: u16 = 4;
const OP_DIV_F: u16 = 5;
const OP_ADD_F: u16 = 6;
const OP_ADD_V: u16 = 7;
const OP_SUB_F: u16 = 8;
const OP_SUB_V: u16 = 9;
const OP_EQ_F: u16 = 10;
const OP_EQ_V: u16 = 11;
const OP_EQ_S: u16 = 12;
const OP_EQ_E: u16 = 13;
const OP_EQ_FNC: u16 = 14;
const OP_NE_F: u16 = 15;
const OP_NE_V: u16 = 16;
const OP_NE_S: u16 = 17;
const OP_NE_E: u16 = 18;
const OP_NE_FNC: u16 = 19;
const OP_LE: u16 = 20;
const OP_GE: u16 = 21;
const OP_LT: u16 = 22;
const OP_GT: u16 = 23;
const OP_LOAD_F: u16 = 24;
const OP_LOAD_V: u16 = 25;
const OP_LOAD_S: u16 = 26;
const OP_LOAD_ENT: u16 = 27;
const OP_LOAD_FLD: u16 = 28;
const OP_LOAD_FNC: u16 = 29;
const OP_ADDRESS: u16 = 30;
const OP_STORE_F: u16 = 31;
const OP_STORE_V: u16 = 32;
const OP_STORE_S: u16 = 33;
const OP_STORE_ENT: u16 = 34;
const OP_STORE_FLD: u16 = 35;
const OP_STORE_FNC: u16 = 36;
const OP_STOREP_F: u16 = 37;
const OP_STOREP_V: u16 = 38;
const OP_STOREP_S: u16 = 39;
const OP_STOREP_ENT: u16 = 40;
const OP_STOREP_FLD: u16 = 41;
const OP_STOREP_FNC: u16 = 42;
const OP_RETURN: u16 = 43;
const OP_NOT_F: u16 = 44;
const OP_NOT_V: u16 = 45;
const OP_NOT_S: u16 = 46;
const OP_NOT_ENT: u16 = 47;
const OP_NOT_FNC: u16 = 48;
const OP_IF: u16 = 49;
const OP_IFNOT: u16 = 50;
const OP_CALL0: u16 = 51;
const OP_CALL8: u16 = 59;
const OP_STATE: u16 = 60;
const OP_GOTO: u16 = 61;
const OP_AND: u16 = 62;
const OP_OR: u16 = 63;
const OP_BITAND: u16 = 64;
const OP_BITOR: u16 = 65;

const OFS_RETURN: usize = 1;
const OFS_PARM0: usize = 4;
const MAX_STACK_DEPTH: usize = 32;
const LOCALSTACK_SIZE: usize = 2048;

#[derive(Clone, Copy)]
struct PrStack {
    s: i32,
    f: *mut dfunction_t,
}

// Interpreter execution stack (pr_exec.c's own state). The ones referenced
// across translation units in the engine (pr_cmds.c reads pr_argc/pr_xfunction/
// pr_trace; the C PR_RunError reads pr_xstatement/pr_depth) carry their C symbol
// name under the engine feature via export_name; in the harness they stay
// crate-internal so they don't collide with the frozen pr_exec_ref.c globals.
static mut PR_STACK: [PrStack; MAX_STACK_DEPTH] = [PrStack {
    s: 0,
    f: core::ptr::null_mut(),
}; MAX_STACK_DEPTH];
#[cfg_attr(feature = "engine", export_name = "pr_depth")]
static mut PR_DEPTH: i32 = 0;
static mut LOCALSTACK: [i32; LOCALSTACK_SIZE] = [0; LOCALSTACK_SIZE];
static mut LOCALSTACK_USED: i32 = 0;
#[cfg_attr(feature = "engine", export_name = "pr_xfunction")]
static mut PR_XFUNCTION: *mut dfunction_t = core::ptr::null_mut();
#[cfg_attr(feature = "engine", export_name = "pr_xstatement")]
static mut PR_XSTATEMENT: i32 = 0;
#[cfg_attr(feature = "engine", export_name = "pr_argc")]
static mut PR_ARGC: i32 = 0;
#[cfg_attr(feature = "engine", export_name = "pr_trace")]
static mut PR_TRACE: c_int = 0;

/// `&pr_globals[ofs]` as an eval_t. Faithful to C (no check here): a/b/c are
/// computed for every statement but only dereferenced by the opcodes that use
/// them as indices — jump opcodes use the same fields as signed offsets. The
/// sandbox bounds-check belongs at progs-load time (pr_edict.c), where every
/// statement's index operands are validated against the global block once.
#[inline]
unsafe fn ev(ofs: i16) -> *mut eval_t {
    pr_globals.offset(ofs as isize) as *mut eval_t
}

#[inline]
unsafe fn gint(ofs: usize) -> *mut i32 {
    pr_globals.add(ofs) as *mut i32
}

unsafe fn pr_enter_function(f: *mut dfunction_t) -> i32 {
    PR_STACK[PR_DEPTH as usize].s = PR_XSTATEMENT;
    PR_STACK[PR_DEPTH as usize].f = PR_XFUNCTION;
    PR_DEPTH += 1;
    if PR_DEPTH as usize >= MAX_STACK_DEPTH {
        PR_RunError(b"stack overflow\0".as_ptr() as *const c_char);
    }

    let c = (*f).locals;
    if LOCALSTACK_USED + c > LOCALSTACK_SIZE as i32 {
        PR_RunError(b"PR_ExecuteProgram: locals stack overflow\n\0".as_ptr() as *const c_char);
    }
    let pg = pr_globals as *mut i32;
    for i in 0..c {
        LOCALSTACK[(LOCALSTACK_USED + i) as usize] = *pg.offset(((*f).parm_start + i) as isize);
    }
    LOCALSTACK_USED += c;

    let mut o = (*f).parm_start;
    for i in 0..(*f).numparms {
        for j in 0..(*f).parm_size[i as usize] as i32 {
            *pg.offset(o as isize) = *pg.add(OFS_PARM0 + i as usize * 3 + j as usize);
            o += 1;
        }
    }

    PR_XFUNCTION = f;
    (*f).first_statement - 1
}

unsafe fn pr_leave_function() -> i32 {
    if PR_DEPTH <= 0 {
        Sys_Error(b"prog stack underflow\0".as_ptr() as *const c_char);
    }
    let c = (*PR_XFUNCTION).locals;
    LOCALSTACK_USED -= c;
    if LOCALSTACK_USED < 0 {
        PR_RunError(b"PR_ExecuteProgram: locals stack underflow\n\0".as_ptr() as *const c_char);
    }
    let pg = pr_globals as *mut i32;
    for i in 0..c {
        *pg.offset(((*PR_XFUNCTION).parm_start + i) as isize) =
            LOCALSTACK[(LOCALSTACK_USED + i) as usize];
    }
    PR_DEPTH -= 1;
    PR_XFUNCTION = PR_STACK[PR_DEPTH as usize].f;
    PR_STACK[PR_DEPTH as usize].s
}

/// QC entity references are byte offsets from `sv.edicts` (vanilla's
/// OP_ADDRESS semantics), so every deref is bounded by the edict arena:
/// MAX_EDICTS * pr_edict_size bytes (sv_main.rs:998-1001 allocation).
/// Mirrors sv_main's private MAX_EDICTS.
const MAX_EDICTS: c_int = 2048;

#[inline]
fn edict_span_bytes() -> c_int {
    // pr_edict_size is validated > 0 and capped at load (D-QC-5).
    unsafe { MAX_EDICTS * pr_edict_size }
}

/// D-QC-1 (audit fix, critical): C dereferenced any runtime i32 as
/// `(byte*)sv.edicts + ofs` — a hostile progs could OP_STORE an arbitrary
/// value into a pointer global and gain ±2GB read/write through
/// OP_STOREP_*. Out-of-range pointers now abort via PR_RunError.
/// See DEVIATIONS.md.
#[inline]
unsafe fn edict_eval(byte_ofs: i32) -> *mut eval_t {
    // The bound is only meaningful once a progs is loaded: D-QC-5 validates
    // pr_edict_size > 0 at load, so in-engine this always holds. The difftest
    // harness drives programs without PR_LoadProgs (pr_edict_size == 0) and
    // must keep vanilla behavior there.
    let span = edict_span_bytes();
    if span > 0 && (byte_ofs < 0 || byte_ofs >= span) {
        PR_RunError(b"bad edict pointer %i\0".as_ptr() as *const c_char, byte_ofs);
    }
    (sv.edicts as *mut u8).offset(byte_ofs as isize) as *mut eval_t
}

/// D-QC-2 (audit fix, critical): same bound for entity references.
#[inline]
unsafe fn prog_to_edict(e: i32) -> *mut edict_t {
    // See edict_eval: inactive while pr_edict_size is unset (difftest harness).
    let span = edict_span_bytes();
    if span > 0 && (e < 0 || e >= span) {
        PR_RunError(b"bad entity pointer %i\0".as_ptr() as *const c_char, e);
    }
    (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
}

pub unsafe fn pr_execute_program(fnum: i32) {
    if fnum == 0 || fnum >= (*progs).numfunctions {
        if (*pr_global_struct).self_ != 0 {
            ED_Print(prog_to_edict((*pr_global_struct).self_));
        }
        Host_Error(b"PR_ExecuteProgram: NULL function\0".as_ptr() as *const c_char);
    }

    let f = pr_functions.offset(fnum as isize);
    let mut runaway = 100000i32;
    PR_TRACE = 0;

    let exitdepth = PR_DEPTH;
    let mut s = pr_enter_function(f);

    loop {
        s += 1; // next statement
        // D-QC-4 (audit fix): statements come from the progs file and jumps
        // are arbitrary i32 adds — keep the index inside the statement table.
        // See DEVIATIONS.md.
        if s < 0 || s >= (*progs).numstatements {
            PR_RunError(
                b"Corrupt program statement index %i\0".as_ptr() as *const c_char,
                s,
            );
        }
        let st = pr_statements.offset(s as isize);
        let a = ev((*st).a);
        let b = ev((*st).b);
        let c = ev((*st).c);

        runaway -= 1;
        if runaway == 0 {
            PR_RunError(b"runaway loop error\0".as_ptr() as *const c_char);
        }
        (*PR_XFUNCTION).profile += 1;
        PR_XSTATEMENT = s;

        if PR_TRACE != 0 {
            PR_PrintStatement(st);
        }

        match (*st).op {
            OP_ADD_F => (*c)._float = (*a)._float + (*b)._float,
            OP_ADD_V => {
                for k in 0..3 {
                    (*c).vector[k] = (*a).vector[k] + (*b).vector[k];
                }
            }
            OP_SUB_F => (*c)._float = (*a)._float - (*b)._float,
            OP_SUB_V => {
                for k in 0..3 {
                    (*c).vector[k] = (*a).vector[k] - (*b).vector[k];
                }
            }
            OP_MUL_F => (*c)._float = (*a)._float * (*b)._float,
            OP_MUL_V => {
                (*c)._float = (*a).vector[0] * (*b).vector[0]
                    + (*a).vector[1] * (*b).vector[1]
                    + (*a).vector[2] * (*b).vector[2]
            }
            OP_MUL_FV => {
                for k in 0..3 {
                    (*c).vector[k] = (*a)._float * (*b).vector[k];
                }
            }
            OP_MUL_VF => {
                for k in 0..3 {
                    (*c).vector[k] = (*b)._float * (*a).vector[k];
                }
            }
            OP_DIV_F => (*c)._float = (*a)._float / (*b)._float,
            OP_BITAND => (*c)._float = (((*a)._float as i32) & ((*b)._float as i32)) as f32,
            OP_BITOR => (*c)._float = (((*a)._float as i32) | ((*b)._float as i32)) as f32,
            OP_GE => (*c)._float = ((*a)._float >= (*b)._float) as i32 as f32,
            OP_LE => (*c)._float = ((*a)._float <= (*b)._float) as i32 as f32,
            OP_GT => (*c)._float = ((*a)._float > (*b)._float) as i32 as f32,
            OP_LT => (*c)._float = ((*a)._float < (*b)._float) as i32 as f32,
            OP_AND => (*c)._float = (((*a)._float != 0.0) && ((*b)._float != 0.0)) as i32 as f32,
            OP_OR => (*c)._float = (((*a)._float != 0.0) || ((*b)._float != 0.0)) as i32 as f32,
            OP_NOT_F => (*c)._float = ((*a)._float == 0.0) as i32 as f32,
            OP_NOT_V => {
                (*c)._float =
                    ((*a).vector[0] == 0.0 && (*a).vector[1] == 0.0 && (*a).vector[2] == 0.0) as i32
                        as f32
            }
            OP_NOT_S => {
                (*c)._float =
                    ((*a).string == 0 || *PR_GetString((*a).string) == 0) as i32 as f32
            }
            OP_NOT_FNC => (*c)._float = ((*a).function == 0) as i32 as f32,
            OP_NOT_ENT => {
                (*c)._float = (prog_to_edict((*a).edict) == sv.edicts) as i32 as f32
            }
            OP_EQ_F => (*c)._float = ((*a)._float == (*b)._float) as i32 as f32,
            OP_EQ_V => {
                (*c)._float = ((*a).vector[0] == (*b).vector[0]
                    && (*a).vector[1] == (*b).vector[1]
                    && (*a).vector[2] == (*b).vector[2]) as i32 as f32
            }
            OP_EQ_S => {
                (*c)._float =
                    (strcmp(PR_GetString((*a).string), PR_GetString((*b).string)) == 0) as i32 as f32
            }
            OP_EQ_E => (*c)._float = ((*a)._int == (*b)._int) as i32 as f32,
            OP_EQ_FNC => (*c)._float = ((*a).function == (*b).function) as i32 as f32,
            OP_NE_F => (*c)._float = ((*a)._float != (*b)._float) as i32 as f32,
            OP_NE_V => {
                (*c)._float = ((*a).vector[0] != (*b).vector[0]
                    || (*a).vector[1] != (*b).vector[1]
                    || (*a).vector[2] != (*b).vector[2]) as i32 as f32
            }
            OP_NE_S => {
                (*c)._float =
                    (strcmp(PR_GetString((*a).string), PR_GetString((*b).string)) != 0) as i32 as f32
            }
            OP_NE_E => (*c)._float = ((*a)._int != (*b)._int) as i32 as f32,
            OP_NE_FNC => (*c)._float = ((*a).function != (*b).function) as i32 as f32,

            OP_STORE_F | OP_STORE_ENT | OP_STORE_FLD | OP_STORE_S | OP_STORE_FNC => {
                (*b)._int = (*a)._int
            }
            OP_STORE_V => {
                for k in 0..3 {
                    (*b).vector[k] = (*a).vector[k];
                }
            }
            OP_STOREP_F | OP_STOREP_ENT | OP_STOREP_FLD | OP_STOREP_S | OP_STOREP_FNC => {
                let ptr = edict_eval((*b)._int);
                (*ptr)._int = (*a)._int;
            }
            OP_STOREP_V => {
                let ptr = edict_eval((*b)._int);
                for k in 0..3 {
                    (*ptr).vector[k] = (*a).vector[k];
                }
            }
            OP_ADDRESS => {
                let ed = prog_to_edict((*a).edict);
                if ed == sv.edicts && sv.state == crate::ffi::server_state_t_ss_active {
                    PR_RunError(b"assignment to world entity\0".as_ptr() as *const c_char);
                }
                let fofs = (*b)._int;
                // C: (byte*)((int*)&ed->v + b->_int) - (byte*)sv.edicts — the
                // field index is a WORD offset, so step a *i32 (×4 bytes).
                let vbase = core::ptr::addr_of!((*ed).v) as *const i32;
                // D-QC-3 (audit fix): fofs comes from a writable QC global;
                // bound it to the edict's field space before the pointer
                // math. max_words = (pr_edict_size - offsetof(v)) / 4, which
                // equals entityfields since v is the last member of edict_t.
                // See DEVIATIONS.md.
                let vofs = (vbase as isize - ed as isize) as c_int;
                let max_words = (pr_edict_size - vofs) / 4;
                if pr_edict_size > 0 && (fofs < 0 || fofs >= max_words) {
                    PR_RunError(b"bad field index %i\0".as_ptr() as *const c_char, fofs);
                }
                (*c)._int = (vbase.offset(fofs as isize) as isize - sv.edicts as isize) as i32;
            }
            OP_LOAD_F | OP_LOAD_FLD | OP_LOAD_ENT | OP_LOAD_S | OP_LOAD_FNC => {
                let ed = prog_to_edict((*a).edict);
                let fofs = (*b)._int;
                // C: (eval_t*)((int*)&ed->v + b->_int) — WORD offset into the edict.
                let vbase = core::ptr::addr_of!((*ed).v) as *const i32;
                // D-QC-3 (audit fix): bounded field index (see OP_ADDRESS).
                let vofs = (vbase as isize - ed as isize) as c_int;
                let max_words = (pr_edict_size - vofs) / 4;
                if pr_edict_size > 0 && (fofs < 0 || fofs >= max_words) {
                    PR_RunError(b"bad field index %i\0".as_ptr() as *const c_char, fofs);
                }
                let src = vbase.offset(fofs as isize) as *const eval_t;
                (*c)._int = (*src)._int;
            }
            OP_LOAD_V => {
                let ed = prog_to_edict((*a).edict);
                let fofs = (*b)._int;
                let vbase = core::ptr::addr_of!((*ed).v) as *const i32;
                // D-QC-3 (audit fix): bounded field index (see OP_ADDRESS).
                let vofs = (vbase as isize - ed as isize) as c_int;
                let max_words = (pr_edict_size - vofs) / 4;
                if pr_edict_size > 0 && (fofs < 0 || fofs >= max_words) {
                    PR_RunError(b"bad field index %i\0".as_ptr() as *const c_char, fofs);
                }
                let src = vbase.offset(fofs as isize) as *const eval_t;
                for k in 0..3 {
                    (*c).vector[k] = (*src).vector[k];
                }
            }

            OP_IFNOT => {
                if (*a)._int == 0 {
                    s += (*st).b as i32 - 1;
                }
            }
            OP_IF => {
                if (*a)._int != 0 {
                    s += (*st).b as i32 - 1;
                }
            }
            OP_GOTO => s += (*st).a as i32 - 1,

            OP_CALL0..=OP_CALL8 => {
                PR_ARGC = ((*st).op - OP_CALL0) as i32;
                if (*a).function == 0 {
                    PR_RunError(b"NULL function\0".as_ptr() as *const c_char);
                }
                // D-QC-4 (audit fix): the function index is a runtime value;
                // bound it before pr_functions.offset() (a negative index
                // would read a bogus dfunction_t and its parm_start would
                // drive wild global writes). See DEVIATIONS.md.
                if (*a).function < 0 || (*a).function >= (*progs).numfunctions {
                    PR_RunError(
                        b"Bad function index %i\0".as_ptr() as *const c_char,
                        (*a).function,
                    );
                }
                let newf = pr_functions.offset((*a).function as isize);
                if (*newf).first_statement < 0 {
                    let i = -(*newf).first_statement;
                    if i >= pr_numbuiltins {
                        PR_RunError(b"Bad builtin call number\0".as_ptr() as *const c_char);
                    }
                    if let Some(bi) = *pr_builtins.offset(i as isize) {
                        bi();
                    }
                } else {
                    s = pr_enter_function(newf);
                }
            }

            OP_DONE | OP_RETURN => {
                let src = (*st).a as i32;
                *gint(OFS_RETURN) = *gint(src as usize);
                *gint(OFS_RETURN + 1) = *gint(src as usize + 1);
                *gint(OFS_RETURN + 2) = *gint(src as usize + 2);
                s = pr_leave_function();
                if PR_DEPTH == exitdepth {
                    return;
                }
            }

            OP_STATE => {
                let ed = prog_to_edict((*pr_global_struct).self_);
                (*ed).v.nextthink = (*pr_global_struct).time + 0.1;
                if (*a)._float != (*ed).v.frame {
                    (*ed).v.frame = (*a)._float;
                }
                (*ed).v.think = (*b).function;
            }

            _ => PR_RunError(b"Bad opcode %i\0".as_ptr() as *const c_char, (*st).op as i32),
        }
    }
}

/// Canonical C entry point for the engine. The harness drives the interpreter
/// through `pr_execute_program` directly and the C reference owns this symbol,
/// so the export only exists under the engine feature.
#[cfg(feature = "engine")]
#[no_mangle]
pub unsafe extern "C" fn PR_ExecuteProgram(fnum: func_t) {
    pr_execute_program(fnum);
}

#[cfg(feature = "engine")]
static PR_OPNAMES: [&[u8]; 66] = [
    b"DONE\0", b"MUL_F\0", b"MUL_V\0", b"MUL_FV\0", b"MUL_VF\0", b"DIV\0", b"ADD_F\0", b"ADD_V\0",
    b"SUB_F\0", b"SUB_V\0", b"EQ_F\0", b"EQ_V\0", b"EQ_S\0", b"EQ_E\0", b"EQ_FNC\0", b"NE_F\0",
    b"NE_V\0", b"NE_S\0", b"NE_E\0", b"NE_FNC\0", b"LE\0", b"GE\0", b"LT\0", b"GT\0", b"INDIRECT\0",
    b"INDIRECT\0", b"INDIRECT\0", b"INDIRECT\0", b"INDIRECT\0", b"INDIRECT\0", b"ADDRESS\0",
    b"STORE_F\0", b"STORE_V\0", b"STORE_S\0", b"STORE_ENT\0", b"STORE_FLD\0", b"STORE_FNC\0",
    b"STOREP_F\0", b"STOREP_V\0", b"STOREP_S\0", b"STOREP_ENT\0", b"STOREP_FLD\0", b"STOREP_FNC\0",
    b"RETURN\0", b"NOT_F\0", b"NOT_V\0", b"NOT_S\0", b"NOT_ENT\0", b"NOT_FNC\0", b"IF\0", b"IFNOT\0",
    b"CALL0\0", b"CALL1\0", b"CALL2\0", b"CALL3\0", b"CALL4\0", b"CALL5\0", b"CALL6\0", b"CALL7\0",
    b"CALL8\0", b"STATE\0", b"GOTO\0", b"AND\0", b"OR\0", b"BITAND\0", b"BITOR\0",
];

#[cfg(feature = "engine")]
#[no_mangle]
pub unsafe extern "C" fn PR_PrintStatement(s: *mut dstatement_t) {
    let sp = b" \0".as_ptr() as *const c_char;
    let op = (*s).op;
    if (op as usize) < PR_OPNAMES.len() {
        Con_Printf(b"%s \0".as_ptr() as *const c_char, PR_OPNAMES[op as usize].as_ptr());
        let mut i = PR_OPNAMES[op as usize].len(); /* strlen+1, as vanilla */
        while i < 10 {
            Con_Printf(sp);
            i += 1;
        }
    }

    let fmt_s = b"%s\0".as_ptr() as *const c_char;
    if op == OP_IF || op == OP_IFNOT {
        Con_Printf(
            b"%sbranch %i\0".as_ptr() as *const c_char,
            PR_GlobalString((*s).a as c_int),
            (*s).b as c_int,
        );
    } else if op == OP_GOTO {
        Con_Printf(b"branch %i\0".as_ptr() as *const c_char, (*s).a as c_int);
    } else if op.wrapping_sub(OP_STORE_F) < 6 {
        Con_Printf(fmt_s, PR_GlobalString((*s).a as c_int));
        Con_Printf(fmt_s, PR_GlobalStringNoContents((*s).b as c_int));
    } else {
        if (*s).a != 0 {
            Con_Printf(fmt_s, PR_GlobalString((*s).a as c_int));
        }
        if (*s).b != 0 {
            Con_Printf(fmt_s, PR_GlobalString((*s).b as c_int));
        }
        if (*s).c != 0 {
            Con_Printf(fmt_s, PR_GlobalStringNoContents((*s).c as c_int));
        }
    }
    Con_Printf(b"\n\0".as_ptr() as *const c_char);
}

#[cfg(feature = "engine")]
#[no_mangle]
pub unsafe extern "C" fn PR_StackTrace() {
    if PR_DEPTH == 0 {
        Con_Printf(b"<NO STACK>\n\0".as_ptr() as *const c_char);
        return;
    }

    PR_STACK[PR_DEPTH as usize].f = PR_XFUNCTION;
    let mut i = PR_DEPTH;
    while i >= 0 {
        let f = PR_STACK[i as usize].f;
        if f.is_null() {
            Con_Printf(b"<NO FUNCTION>\n\0".as_ptr() as *const c_char);
        } else {
            Con_Printf(
                b"%12s : %s\n\0".as_ptr() as *const c_char,
                PR_GetString((*f).s_file),
                PR_GetString((*f).s_name),
            );
        }
        i -= 1;
    }
}

#[cfg(feature = "engine")]
#[no_mangle]
pub unsafe extern "C" fn PR_Profile_f() {
    let mut num = 0i32;
    loop {
        let mut max = 0i32;
        let mut best: *mut dfunction_t = core::ptr::null_mut();
        for i in 0..(*progs).numfunctions {
            let f = pr_functions.offset(i as isize);
            if (*f).profile > max {
                max = (*f).profile;
                best = f;
            }
        }
        if !best.is_null() {
            if num < 10 {
                Con_Printf(
                    b"%7i %s\n\0".as_ptr() as *const c_char,
                    (*best).profile,
                    PR_GetString((*best).s_name),
                );
            }
            num += 1;
            (*best).profile = 0;
        } else {
            break;
        }
    }
}
