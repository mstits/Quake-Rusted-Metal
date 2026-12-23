//! Port of pr_edict.c (Phase 3) — the QuakeC progs.dat loader, the entity
//! dictionary (edict alloc/free, field/global/function lookup), the textual
//! entity parser used for map load and savegames, and the savegame/debug
//! serializers.
//!
//! The load path is the sandbox boundary: progs.dat and the map entity strings
//! are untrusted. C derives raw pointers from the progs.dat header with no
//! checks; `validate_progs` (below) closes that hole, checking every lump
//! offset/count, function window, def offset, and statement operand against the
//! file before anything is wired up, so a hostile progs.dat becomes a clean
//! error instead of arena corruption.
//!
//! `validate_progs` is pure and lives in the harness-visible (ungated) part of
//! this module; it is fuzz-verified directly. The rest — the engine
//! implementation — is gated behind the `engine` feature: it owns the VM state
//! globals (shared with pr_exec.rs) and the entity machinery, uses the engine's
//! services (COM_Parse / Hunk_Alloc / Cvar / Cmd / sv) by FFI, and is validated
//! at runtime by map load + demo replay. The only piece left in C is the
//! variadic PR_RunError (vsprintf), which is not expressible on stable Rust.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{dfunction_t, dprograms_t};
use core::mem::size_of;

const PROG_VERSION: i32 = 6;
const PROGHEADER_CRC: i32 = 5927;
const DEF_SAVEGLOBAL: u16 = 1 << 15;

const D_HEADER: usize = size_of::<dprograms_t>();
const D_STATEMENT: usize = 8; // {op:u16, a,b,c:i16}
const D_FUNCTION: usize = size_of::<dfunction_t>();
const D_DEF: usize = 8; // {type:u16, ofs:u16, s_name:i32}

// jump opcodes whose a/b are statement offsets, not global indices
const OP_IF: u16 = 49;
const OP_IFNOT: u16 = 50;
const OP_GOTO: u16 = 61;

/// What's wrong with a progs.dat (for diagnostics / the fuzz harness).
#[derive(Debug, PartialEq, Eq)]
pub enum ProgsError {
    TooSmall,
    BadVersion,
    BadCrc,
    LumpOutOfBounds(&'static str),
    BadFunction(usize),
    BadDef(usize),
    SaveGlobalField(usize),
    BadOperand(usize),
    BadJump(usize),
}

#[inline]
fn rd_i32(buf: &[u8], off: usize) -> Option<i32> {
    let e = off.checked_add(4)?;
    if e > buf.len() {
        return None;
    }
    Some(i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]))
}
#[inline]
fn rd_i16(buf: &[u8], off: usize) -> i16 {
    i16::from_le_bytes([buf[off], buf[off + 1]])
}
#[inline]
fn rd_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

/// header field offsets in dprograms_t (all c_int, in declared order)
mod hdr {
    pub const VERSION: usize = 0;
    pub const CRC: usize = 4;
    pub const OFS_STATEMENTS: usize = 8;
    pub const NUMSTATEMENTS: usize = 12;
    pub const OFS_GLOBALDEFS: usize = 16;
    pub const NUMGLOBALDEFS: usize = 20;
    pub const OFS_FIELDDEFS: usize = 24;
    pub const NUMFIELDDEFS: usize = 28;
    pub const OFS_FUNCTIONS: usize = 32;
    pub const NUMFUNCTIONS: usize = 36;
    pub const OFS_STRINGS: usize = 40;
    pub const NUMSTRINGS: usize = 44;
    pub const OFS_GLOBALS: usize = 48;
    pub const NUMGLOBALS: usize = 52;
    pub const ENTITYFIELDS: usize = 56;
}

/// Validate every offset, count, def, function, and statement operand against
/// the file image before any pointer is derived. On valid progs.dat this is a
/// no-op (real progs are well-formed); on a malicious one it pinpoints the
/// problem so the loader can fail cleanly.
pub fn validate_progs(buf: &[u8]) -> Result<(), ProgsError> {
    use ProgsError::*;
    if buf.len() < D_HEADER {
        return Err(TooSmall);
    }
    let h = |o: usize| rd_i32(buf, o).unwrap();
    if h(hdr::VERSION) != PROG_VERSION {
        return Err(BadVersion);
    }
    if h(hdr::CRC) != PROGHEADER_CRC {
        return Err(BadCrc);
    }

    // helper: a lump [ofs .. ofs + count*elem] must lie inside the file
    let lump = |ofs: i32, count: i32, elem: usize, name: &'static str| -> Result<usize, ProgsError> {
        if ofs < 0 || count < 0 {
            return Err(LumpOutOfBounds(name));
        }
        let end = (ofs as usize)
            .checked_add((count as usize).checked_mul(elem).ok_or(LumpOutOfBounds(name))?)
            .ok_or(LumpOutOfBounds(name))?;
        if end > buf.len() {
            return Err(LumpOutOfBounds(name));
        }
        Ok(ofs as usize)
    };

    let numstatements = h(hdr::NUMSTATEMENTS);
    let numfunctions = h(hdr::NUMFUNCTIONS);
    let numglobaldefs = h(hdr::NUMGLOBALDEFS);
    let numfielddefs = h(hdr::NUMFIELDDEFS);
    let numglobals = h(hdr::NUMGLOBALS);
    let numstrings = h(hdr::NUMSTRINGS);
    let entityfields = h(hdr::ENTITYFIELDS);

    let ofs_st = lump(h(hdr::OFS_STATEMENTS), numstatements, D_STATEMENT, "statements")?;
    let ofs_fn = lump(h(hdr::OFS_FUNCTIONS), numfunctions, D_FUNCTION, "functions")?;
    let ofs_gd = lump(h(hdr::OFS_GLOBALDEFS), numglobaldefs, D_DEF, "globaldefs")?;
    let ofs_fd = lump(h(hdr::OFS_FIELDDEFS), numfielddefs, D_DEF, "fielddefs")?;
    lump(h(hdr::OFS_STRINGS), numstrings, 1, "strings")?;
    lump(h(hdr::OFS_GLOBALS), numglobals, 4, "globals")?;
    if entityfields < 0 {
        return Err(LumpOutOfBounds("entityfields"));
    }

    // functions: first_statement (>=0 → a statement index), parm_start+locals in globals
    for i in 0..numfunctions as usize {
        let o = ofs_fn + i * D_FUNCTION;
        let first = rd_i32(buf, o).unwrap(); // dfunction_t.first_statement@0
        let parm_start = rd_i32(buf, o + 4).unwrap();
        let locals = rd_i32(buf, o + 8).unwrap();
        if first >= numstatements {
            return Err(BadFunction(i));
        }
        if first >= 0 {
            // QC function: its locals window must lie inside the global block
            if parm_start < 0 || locals < 0 || parm_start as i64 + locals as i64 > numglobals as i64
            {
                return Err(BadFunction(i));
            }
            // D-QC-6: numparms/parm_size windows. Vanilla trusted the record;
            // pr_enter_function copies sum(parm_size) words to parm_start and
            // reads the OFS_PARM0 source window, so a hostile progs with
            // locals=0, numparms=8, parm_size=127 wrote 1016 words past the
            // globals block. Params occupy the first `locals` words, so the
            // copy destination must also stay inside the block, and the parm
            // source window must exist (OFS_PARM0 = word 4, 3 words per parm
            // — the fixed QC ABI the VM's pr_exec.rs mirrors).
            let numparms = rd_i32(buf, o + 24).unwrap(); // dfunction_t.numparms@24
            if !(0..=8).contains(&numparms) {
                return Err(BadFunction(i));
            }
            let mut parm_sum: i64 = 0;
            for p in 0..numparms as usize {
                // parm_size[8] bytes start at 28; every u8 is a legal size
                let ps = buf[o + 28 + p] as i64;
                parm_sum += ps;
            }
            if parm_start as i64 + parm_sum > numglobals as i64 {
                return Err(BadFunction(i));
            }
            if numparms > 0 {
                let last_ps = buf[o + 28 + numparms as usize - 1] as i64;
                if 4 + (numparms as i64 - 1) * 3 + last_ps > numglobals as i64 {
                    return Err(BadFunction(i));
                }
            }
        }
    }

    // defs: ofs within the global block (globaldefs) / entity fields (fielddefs)
    for i in 0..numglobaldefs as usize {
        let ofs = rd_u16(buf, ofs_gd + i * D_DEF + 2) as i32; // ddef_t.ofs@2
        if ofs >= numglobals {
            return Err(BadDef(i));
        }
    }
    for i in 0..numfielddefs as usize {
        let ty = rd_u16(buf, ofs_fd + i * D_DEF);
        if ty & DEF_SAVEGLOBAL != 0 {
            return Err(SaveGlobalField(i));
        }
        let ofs = rd_u16(buf, ofs_fd + i * D_DEF + 2) as i32;
        if ofs >= entityfields {
            return Err(BadDef(i));
        }
    }

    // statements: index operands < numglobals; jump targets inside the lump
    for i in 0..numstatements as usize {
        let o = ofs_st + i * D_STATEMENT;
        let op = rd_u16(buf, o);
        let a = rd_i16(buf, o + 2) as i32;
        let b = rd_i16(buf, o + 4) as i32;
        let c = rd_i16(buf, o + 6) as i32;
        let idx_ok = |v: i32| v >= 0 && v < numglobals;
        match op {
            OP_GOTO => {
                let t = i as i64 + a as i64;
                if t < 0 || t >= numstatements as i64 {
                    return Err(BadJump(i));
                }
            }
            OP_IF | OP_IFNOT => {
                if !idx_ok(a) {
                    return Err(BadOperand(i));
                }
                let t = i as i64 + b as i64;
                if t < 0 || t >= numstatements as i64 {
                    return Err(BadJump(i));
                }
            }
            _ => {
                // every other opcode treats a/b/c as global indices (0 = unused)
                if !idx_ok(a) || !idx_ok(b) || !idx_ok(c) {
                    return Err(BadOperand(i));
                }
            }
        }
    }
    Ok(())
}

// ===========================================================================
// Engine implementation (Regime A → promote). Owns the VM state globals and
// the entity machinery. Gated behind `engine`; validated at runtime by map
// load + demo replay.
// ===========================================================================

#[cfg(feature = "engine")]
mod engine {
    use super::{validate_progs, DEF_SAVEGLOBAL, PROGHEADER_CRC, PROG_VERSION};
    use crate::ffi::{
        ddef_t, dfunction_t, dprograms_t, dstatement_t, edict_t, entvars_t, eval_t, func_t,
        globalvars_t, server_t, string_t,
    };
    use core::ffi::{c_char, c_int, c_uint, c_void};
    use core::mem::size_of;

    // ---- VM state, owned here, shared with pr_exec.rs via the C symbol name --
    #[no_mangle]
    pub static mut progs: *mut dprograms_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_functions: *mut dfunction_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_strings: *mut c_char = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_stringssize: c_int = 0;
    #[no_mangle]
    pub static mut pr_globaldefs: *mut ddef_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_fielddefs: *mut ddef_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_statements: *mut dstatement_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_global_struct: *mut globalvars_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_globals: *mut f32 = core::ptr::null_mut();
    #[no_mangle]
    pub static mut pr_edict_size: c_int = 0;
    #[no_mangle]
    pub static mut pr_crc: u16 = 0;

    // pr_strings overflow area for ED_NewString (file-local in C).
    static mut pr_newstrings: *mut c_char = core::ptr::null_mut();
    static mut pr_newstringssize: c_int = 0;

    // Engine string table: pointers the engine exposes to QuakeC that live
    // outside the progs string table and the ED_NewString overflow — client
    // names, model names, sv.name, the ftos/vtos temp buffer. They are encoded
    // as NEGATIVE string_t indices (num < 0 -> ENGINE_STRINGS[-num - 1]). This
    // keeps the bounds check on positive (progs) offsets while restoring the
    // original-Quake idiom of exposing an arbitrary engine buffer as a QC
    // string (which there relied on `pr_strings + (ptr - pr_strings) == ptr`,
    // an identity this port's bounds-checked PR_GetString deliberately breaks).
    // Mirrors modern Quake's PR_SetEngineString. Reset per progs load.
    const MAX_ENGINE_STRINGS: usize = 8192;
    static mut ENGINE_STRINGS: [*const c_char; MAX_ENGINE_STRINGS] =
        [core::ptr::null(); MAX_ENGINE_STRINGS];
    static mut NUM_ENGINE_STRINGS: usize = 0;

    #[no_mangle]
    pub unsafe extern "C" fn PR_SetEngineString(s: *const c_char) -> c_int {
        if s.is_null() {
            return 0; // offset 0 is the empty string at pr_strings[0]
        }
        // already inside the progs string table -> a normal positive offset
        if !pr_strings.is_null() {
            let off = s as isize - pr_strings as isize;
            if off >= 0 && off < pr_stringssize as isize {
                return off as c_int;
            }
        }
        // dedupe against the known engine pointers so stable buffers (the client
        // names, the temp buffer) occupy a single slot instead of growing the
        // table on every call
        let mut i = 0;
        while i < NUM_ENGINE_STRINGS {
            if ENGINE_STRINGS[i] == s {
                return -(i as c_int) - 1;
            }
            i += 1;
        }
        if NUM_ENGINE_STRINGS >= MAX_ENGINE_STRINGS {
            return 0; // table exhausted -> "" (bounded; reset each progs load)
        }
        ENGINE_STRINGS[NUM_ENGINE_STRINGS] = s;
        NUM_ENGINE_STRINGS += 1;
        -(NUM_ENGINE_STRINGS as c_int) // -(index + 1)
    }

    // type_size[etype_t] in 4-byte words (string_t/func_t = int → 1; void* → 2)
    const TYPE_SIZE: [c_int; 8] = [1, 1, 1, 3, 1, 1, 1, 2];

    const MOVETYPE_STEP: c_int = 4;
    const SPAWNFLAG_NOT_EASY: c_int = 256;
    const SPAWNFLAG_NOT_MEDIUM: c_int = 512;
    const SPAWNFLAG_NOT_HARD: c_int = 1024;
    const SPAWNFLAG_NOT_DEATHMATCH: c_int = 2048;

    // etype_t
    const EV_STRING: c_int = 1;
    const EV_FLOAT: c_int = 2;
    const EV_VECTOR: c_int = 3;
    const EV_ENTITY: c_int = 4;
    const EV_FIELD: c_int = 5;
    const EV_FUNCTION: c_int = 6;
    const EV_POINTER: c_int = 7;

    #[repr(C)]
    pub struct CvarT {
        pub name: *const c_char,
        pub string: *const c_char,
        pub archive: c_uint,
        pub server: c_uint,
        pub value: f32,
        pub next: *mut CvarT,
    }
    unsafe impl Sync for CvarT {}

    macro_rules! cvar {
        ($name:ident, $cname:literal, $arch:expr) => {
            #[no_mangle]
            pub static mut $name: CvarT = CvarT {
                name: $cname.as_ptr(),
                string: c"0".as_ptr(),
                archive: $arch,
                server: 0,
                value: 0.0,
                next: core::ptr::null_mut(),
            };
        };
    }
    cvar!(nomonsters, c"nomonsters", 0);
    cvar!(gamecfg, c"gamecfg", 0);
    cvar!(scratch1, c"scratch1", 0);
    cvar!(scratch2, c"scratch2", 0);
    cvar!(scratch3, c"scratch3", 0);
    cvar!(scratch4, c"scratch4", 0);
    cvar!(savedgamecfg, c"savedgamecfg", 1);
    cvar!(saved1, c"saved1", 1);
    cvar!(saved2, c"saved2", 1);
    cvar!(saved3, c"saved3", 1);
    cvar!(saved4, c"saved4", 1);

    // GetEdictFieldValue lookup cache (pr_edict.c's file-local gefvCache).
    const MAX_FIELD_LEN: usize = 64;
    struct GefvCache {
        pcache: *mut ddef_t,
        field: [c_char; MAX_FIELD_LEN],
    }
    static mut GEFV_CACHE: [GefvCache; 2] = [
        GefvCache { pcache: core::ptr::null_mut(), field: [0; MAX_FIELD_LEN] },
        GefvCache { pcache: core::ptr::null_mut(), field: [0; MAX_FIELD_LEN] },
    ];
    static mut GEFV_REP: c_int = 0;

    // static return buffers (pr_edict.c's `static char line[...]`)
    static mut VALUE_LINE: [c_char; 256] = [0; 256];
    static mut UGLY_LINE: [c_char; 256] = [0; 256];
    static mut GLOBAL_LINE: [c_char; 128] = [0; 128];
    static mut GLOBALNC_LINE: [c_char; 128] = [0; 128];

    extern "C" {
        fn Con_Printf(fmt: *const c_char, ...);
        fn Con_DPrintf(fmt: *const c_char, ...);
        fn Sys_Error(error: *const c_char, ...);
        fn Host_Error(error: *const c_char, ...);
        fn Cmd_AddCommand(name: *const c_char, func: Option<unsafe extern "C" fn()>);
        fn Cmd_Argv(arg: c_int) -> *mut c_char;
        fn Cvar_RegisterVariable(v: *mut CvarT);
        fn COM_Parse(data: *mut c_char) -> *mut c_char;
        fn COM_LoadHunkFile(path: *const c_char) -> *mut c_void;
        fn Hunk_Alloc(size: c_int) -> *mut c_void;
        fn Q_atoi(s: *const c_char) -> c_int;
        // libc
        fn snprintf(buf: *mut c_char, n: usize, fmt: *const c_char, ...) -> c_int;
        fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
        fn fprintf(stream: *mut c_void, fmt: *const c_char, ...) -> c_int;
        fn strlen(s: *const c_char) -> usize;
        fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
        fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
        fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char;
        fn atof(s: *const c_char) -> f64;
        fn atoi(s: *const c_char) -> c_int;
        fn memset(d: *mut c_void, c: c_int, n: usize) -> *mut c_void;
        // engine globals
        static mut com_token: [c_char; 1024];
        static com_filesize: c_int;
        static deathmatch: CvarT;
        static current_skill: c_int;
        static mut sv: server_t;
    }

    #[inline]
    unsafe fn com_token_ptr() -> *mut c_char {
        core::ptr::addr_of_mut!(com_token) as *mut c_char
    }
    #[inline]
    unsafe fn prog_to_edict(e: c_int) -> *mut edict_t {
        (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
    }
    #[inline]
    unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
        (e as isize - sv.edicts as isize) as c_int
    }
    #[inline]
    unsafe fn pad_to_20(line: *mut c_char) {
        let mut i = strlen(line);
        while i < 20 {
            strcat(line, c" ".as_ptr());
            i += 1;
        }
        strcat(line, c" ".as_ptr());
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_GetString(offset: c_int) -> *mut c_char {
        if offset < 0 {
            let i = (-offset - 1) as usize;
            if i < NUM_ENGINE_STRINGS && !ENGINE_STRINGS[i].is_null() {
                return ENGINE_STRINGS[i] as *mut c_char;
            }
            return c"".as_ptr() as *mut c_char;
        }
        if pr_strings.is_null() {
            return c"<pr_strings NULL>".as_ptr() as *mut c_char;
        }
        if offset >= 0 && offset < pr_stringssize {
            return pr_strings.offset(offset as isize);
        } else if !pr_newstrings.is_null() && offset >= pr_stringssize {
            if (offset - pr_stringssize) > 0x1000000 {
                return c"<bad offset>".as_ptr() as *mut c_char;
            }
            return pr_newstrings.offset((offset - pr_stringssize) as isize);
        }
        c"".as_ptr() as *mut c_char
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_ResetNewStrings() {
        pr_newstrings = core::ptr::null_mut();
        pr_newstringssize = 0;
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_ClearEdict(e: *mut edict_t) {
        crate::pr_edict_arena::ed_clear_edict(e)
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_Alloc() -> *mut edict_t {
        crate::pr_edict_arena::ed_alloc()
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_Free(ed: *mut edict_t) {
        crate::pr_edict_arena::ed_free(ed)
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_GlobalAtOfs(ofs: c_int) -> *mut ddef_t {
        for i in 0..(*progs).numglobaldefs {
            let def = pr_globaldefs.offset(i as isize);
            if (*def).ofs as c_int == ofs {
                return def;
            }
        }
        core::ptr::null_mut()
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_FieldAtOfs(ofs: c_int) -> *mut ddef_t {
        for i in 0..(*progs).numfielddefs {
            let def = pr_fielddefs.offset(i as isize);
            if (*def).ofs as c_int == ofs {
                return def;
            }
        }
        core::ptr::null_mut()
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_FindField(name: *const c_char) -> *mut ddef_t {
        for i in 0..(*progs).numfielddefs {
            let def = pr_fielddefs.offset(i as isize);
            if strcmp(pr_strings.offset((*def).s_name as isize), name) == 0 {
                return def;
            }
        }
        core::ptr::null_mut()
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_FindGlobal(name: *const c_char) -> *mut ddef_t {
        for i in 0..(*progs).numglobaldefs {
            let def = pr_globaldefs.offset(i as isize);
            if strcmp(pr_strings.offset((*def).s_name as isize), name) == 0 {
                return def;
            }
        }
        core::ptr::null_mut()
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_FindFunction(name: *const c_char) -> *mut dfunction_t {
        for i in 0..(*progs).numfunctions {
            let func = pr_functions.offset(i as isize);
            if strcmp(pr_strings.offset((*func).s_name as isize), name) == 0 {
                return func;
            }
        }
        core::ptr::null_mut()
    }

    #[no_mangle]
    pub unsafe extern "C" fn GetEdictFieldValue(
        ed: *mut edict_t,
        field: *const c_char,
    ) -> *mut eval_t {
        let mut def: *mut ddef_t = core::ptr::null_mut();
        let mut hit = false;
        for i in 0..2 {
            if strcmp(field, GEFV_CACHE[i].field.as_ptr()) == 0 {
                def = GEFV_CACHE[i].pcache;
                hit = true;
                break;
            }
        }
        if !hit {
            def = ED_FindField(field);
            if strlen(field) < MAX_FIELD_LEN {
                GEFV_CACHE[GEFV_REP as usize].pcache = def;
                strcpy(GEFV_CACHE[GEFV_REP as usize].field.as_mut_ptr(), field);
                GEFV_REP ^= 1;
            }
        }
        if def.is_null() {
            return core::ptr::null_mut();
        }
        (core::ptr::addr_of_mut!((*ed).v) as *mut c_char).offset((*def).ofs as isize * 4)
            as *mut eval_t
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_ValueString(typ: c_int, val: *mut eval_t) -> *mut c_char {
        let line = core::ptr::addr_of_mut!(VALUE_LINE) as *mut c_char;
        let t = typ & !(DEF_SAVEGLOBAL as c_int);
        match t {
            EV_STRING => {
                snprintf(line, 256, c"%s".as_ptr(), PR_GetString((*val).string));
            }
            EV_ENTITY => {
                snprintf(
                    line,
                    256,
                    c"entity %i".as_ptr(),
                    NUM_FOR_EDICT(prog_to_edict((*val).edict)),
                );
            }
            EV_FUNCTION => {
                let f = pr_functions.offset((*val).function as isize);
                snprintf(line, 256, c"%s()".as_ptr(), PR_GetString((*f).s_name));
            }
            EV_FIELD => {
                let def = ED_FieldAtOfs((*val)._int);
                snprintf(line, 256, c".%s".as_ptr(), PR_GetString((*def).s_name));
            }
            EV_FLOAT => {
                snprintf(line, 256, c"%5.1f".as_ptr(), (*val)._float as f64);
            }
            EV_VECTOR => {
                snprintf(
                    line,
                    256,
                    c"'%5.1f %5.1f %5.1f'".as_ptr(),
                    (*val).vector[0] as f64,
                    (*val).vector[1] as f64,
                    (*val).vector[2] as f64,
                );
            }
            EV_POINTER => {
                snprintf(line, 256, c"pointer".as_ptr());
            }
            0 => {
                snprintf(line, 256, c"void".as_ptr());
            }
            _ => {
                snprintf(line, 256, c"bad type %i".as_ptr(), t);
            }
        }
        line
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_UglyValueString(typ: c_int, val: *mut eval_t) -> *mut c_char {
        let line = core::ptr::addr_of_mut!(UGLY_LINE) as *mut c_char;
        let t = typ & !(DEF_SAVEGLOBAL as c_int);
        match t {
            EV_STRING => {
                snprintf(line, 256, c"%s".as_ptr(), PR_GetString((*val).string));
            }
            EV_ENTITY => {
                snprintf(line, 256, c"%i".as_ptr(), NUM_FOR_EDICT(prog_to_edict((*val).edict)));
            }
            EV_FUNCTION => {
                let f = pr_functions.offset((*val).function as isize);
                snprintf(line, 256, c"%s".as_ptr(), PR_GetString((*f).s_name));
            }
            EV_FIELD => {
                let def = ED_FieldAtOfs((*val)._int);
                snprintf(line, 256, c"%s".as_ptr(), PR_GetString((*def).s_name));
            }
            EV_FLOAT => {
                snprintf(line, 256, c"%f".as_ptr(), (*val)._float as f64);
            }
            EV_VECTOR => {
                snprintf(
                    line,
                    256,
                    c"%f %f %f".as_ptr(),
                    (*val).vector[0] as f64,
                    (*val).vector[1] as f64,
                    (*val).vector[2] as f64,
                );
            }
            0 => {
                snprintf(line, 256, c"void".as_ptr());
            }
            _ => {
                snprintf(line, 256, c"bad type %i".as_ptr(), t);
            }
        }
        line
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_GlobalString(ofs: c_int) -> *mut c_char {
        let line = core::ptr::addr_of_mut!(GLOBAL_LINE) as *mut c_char;
        let val = pr_globals.offset(ofs as isize) as *mut eval_t;
        let def = ED_GlobalAtOfs(ofs);
        if def.is_null() {
            snprintf(line, 128, c"%i(???)".as_ptr(), ofs);
        } else {
            let s = PR_ValueString((*def).type_ as c_int, val);
            snprintf(line, 128, c"%i(%s)%s".as_ptr(), ofs, PR_GetString((*def).s_name), s);
        }
        pad_to_20(line);
        line
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_GlobalStringNoContents(ofs: c_int) -> *mut c_char {
        let line = core::ptr::addr_of_mut!(GLOBALNC_LINE) as *mut c_char;
        let def = ED_GlobalAtOfs(ofs);
        if def.is_null() {
            snprintf(line, 128, c"%i(???)".as_ptr(), ofs);
        } else {
            snprintf(line, 128, c"%i(%s)".as_ptr(), ofs, PR_GetString((*def).s_name));
        }
        pad_to_20(line);
        line
    }

    // shared field-skip test used by ED_Print and ED_Write
    #[inline]
    unsafe fn field_skip(d: *mut ddef_t, ed: *mut edict_t) -> Option<(*const c_char, *mut eval_t)> {
        let name = PR_GetString((*d).s_name);
        let nl = strlen(name) as isize;
        if *name.offset(nl - 2) == b'_' as c_char {
            return None; // skip _x/_y/_z
        }
        let v = (core::ptr::addr_of_mut!((*ed).v) as *mut c_char).offset((*d).ofs as isize * 4)
            as *mut c_int;
        let t = ((*d).type_ as c_int) & !(DEF_SAVEGLOBAL as c_int);
        let mut j = 0;
        while j < TYPE_SIZE[t as usize] {
            if *v.offset(j as isize) != 0 {
                break;
            }
            j += 1;
        }
        if j == TYPE_SIZE[t as usize] {
            return None; // all zero
        }
        Some((name, v as *mut eval_t))
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_Print(ed: *mut edict_t) {
        if (*ed).free != 0 {
            Con_Printf(c"FREE\n".as_ptr());
            return;
        }
        Con_Printf(c"\nEDICT %i:\n".as_ptr(), NUM_FOR_EDICT(ed));
        for i in 1..(*progs).numfielddefs {
            let d = pr_fielddefs.offset(i as isize);
            if let Some((name, v)) = field_skip(d, ed) {
                Con_Printf(c"%s".as_ptr(), name);
                let mut l = strlen(name) as c_int;
                while {
                    let old = l;
                    l += 1;
                    old
                } < 15
                {
                    Con_Printf(c" ".as_ptr());
                }
                Con_Printf(c"%s\n".as_ptr(), PR_ValueString((*d).type_ as c_int, v));
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_Write(f: *mut c_void, ed: *mut edict_t) {
        fprintf(f, c"{\n".as_ptr());
        if (*ed).free != 0 {
            fprintf(f, c"}\n".as_ptr());
            return;
        }
        for i in 1..(*progs).numfielddefs {
            let d = pr_fielddefs.offset(i as isize);
            if let Some((name, v)) = field_skip(d, ed) {
                fprintf(f, c"\"%s\" ".as_ptr(), name);
                fprintf(f, c"\"%s\"\n".as_ptr(), PR_UglyValueString((*d).type_ as c_int, v));
            }
        }
        fprintf(f, c"}\n".as_ptr());
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_PrintNum(ent: c_int) {
        ED_Print(EDICT_NUM(ent));
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_PrintEdicts() {
        Con_Printf(c"%i entities\n".as_ptr(), sv.num_edicts);
        for i in 0..sv.num_edicts {
            ED_PrintNum(i);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_PrintEdict_f() {
        let i = Q_atoi(Cmd_Argv(1));
        if i >= sv.num_edicts {
            Con_Printf(c"Bad edict number\n".as_ptr());
            return;
        }
        ED_PrintNum(i);
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_Count() {
        let (mut active, mut models, mut solid, mut step) = (0i32, 0i32, 0i32, 0i32);
        for i in 0..sv.num_edicts {
            let ent = EDICT_NUM(i);
            if (*ent).free != 0 {
                continue;
            }
            active += 1;
            if (*ent).v.solid != 0.0 {
                solid += 1;
            }
            if (*ent).v.model != 0 {
                models += 1;
            }
            if (*ent).v.movetype == MOVETYPE_STEP as f32 {
                step += 1;
            }
        }
        Con_Printf(c"num_edicts:%3i\n".as_ptr(), sv.num_edicts);
        Con_Printf(c"active    :%3i\n".as_ptr(), active);
        Con_Printf(c"view      :%3i\n".as_ptr(), models);
        Con_Printf(c"touch     :%3i\n".as_ptr(), solid);
        Con_Printf(c"step      :%3i\n".as_ptr(), step);
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_WriteGlobals(f: *mut c_void) {
        fprintf(f, c"{\n".as_ptr());
        for i in 0..(*progs).numglobaldefs {
            let def = pr_globaldefs.offset(i as isize);
            let typ = (*def).type_ as c_int;
            if typ & DEF_SAVEGLOBAL as c_int == 0 {
                continue;
            }
            let t = typ & !(DEF_SAVEGLOBAL as c_int);
            if t != EV_STRING && t != EV_FLOAT && t != EV_ENTITY {
                continue;
            }
            let name = PR_GetString((*def).s_name);
            fprintf(f, c"\"%s\" ".as_ptr(), name);
            fprintf(
                f,
                c"\"%s\"\n".as_ptr(),
                PR_UglyValueString(t, pr_globals.offset((*def).ofs as isize) as *mut eval_t),
            );
        }
        fprintf(f, c"}\n".as_ptr());
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_ParseGlobals(mut data: *mut c_char) {
        let mut keyname = [0 as c_char; 64];
        let ct = com_token_ptr();
        loop {
            data = COM_Parse(data);
            if *ct == b'}' as c_char {
                break;
            }
            if data.is_null() {
                Sys_Error(c"ED_ParseEntity: EOF without closing brace".as_ptr());
            }
            strcpy(keyname.as_mut_ptr(), ct);
            data = COM_Parse(data);
            if data.is_null() {
                Sys_Error(c"ED_ParseEntity: EOF without closing brace".as_ptr());
            }
            if *ct == b'}' as c_char {
                Sys_Error(c"ED_ParseEntity: closing brace without data".as_ptr());
            }
            let key = ED_FindGlobal(keyname.as_ptr());
            if key.is_null() {
                Con_Printf(c"'%s' is not a global\n".as_ptr(), keyname.as_ptr());
                continue;
            }
            if ED_ParseEpair(pr_globals as *mut c_void, key, ct) == 0 {
                Host_Error(c"ED_ParseGlobals: parse error".as_ptr());
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_NewString(string: *const c_char) -> string_t {
        let l = strlen(string) as c_int + 1;
        let new = Hunk_Alloc(l) as *mut c_char;
        let mut new_p = new;
        let mut i = 0;
        while i < l {
            let ch = *string.offset(i as isize);
            if ch == b'\\' as c_char && i < l - 1 {
                i += 1;
                if *string.offset(i as isize) == b'n' as c_char {
                    *new_p = b'\n' as c_char;
                } else {
                    *new_p = b'\\' as c_char;
                }
                new_p = new_p.add(1);
            } else {
                *new_p = ch;
                new_p = new_p.add(1);
            }
            i += 1;
        }
        // 64-bit extended strings: store in the overflow area, return an offset
        // past the original string table.
        if pr_newstrings.is_null() {
            pr_newstrings = new;
            pr_newstringssize = l;
            pr_stringssize
        } else {
            pr_stringssize + (new as isize - pr_newstrings as isize) as c_int
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_ParseEpair(
        base: *mut c_void,
        key: *mut ddef_t,
        s: *mut c_char,
    ) -> c_int {
        let d = (base as *mut c_int).offset((*key).ofs as isize);
        match (*key).type_ as c_int & !(DEF_SAVEGLOBAL as c_int) {
            EV_STRING => {
                *(d as *mut string_t) = ED_NewString(s);
            }
            EV_FLOAT => {
                *(d as *mut f32) = atof(s) as f32;
            }
            EV_VECTOR => {
                let mut string = [0 as c_char; 128];
                strcpy(string.as_mut_ptr(), s);
                let mut v = string.as_mut_ptr();
                let mut w = string.as_mut_ptr();
                for i in 0..3 {
                    while *v != 0 && *v != b' ' as c_char {
                        v = v.add(1);
                    }
                    *v = 0;
                    *((d as *mut f32).offset(i)) = atof(w) as f32;
                    v = v.add(1);
                    w = v;
                }
            }
            EV_ENTITY => {
                *(d as *mut c_int) = edict_to_prog(EDICT_NUM(atoi(s)));
            }
            EV_FIELD => {
                let def = ED_FindField(s);
                if def.is_null() {
                    Con_Printf(c"Can't find field %s\n".as_ptr(), s);
                    return 0;
                }
                *(d as *mut c_int) = *(pr_globals.offset((*def).ofs as isize) as *mut c_int);
            }
            EV_FUNCTION => {
                let func = ED_FindFunction(s);
                if func.is_null() {
                    Con_Printf(c"Can't find function %s\n".as_ptr(), s);
                    return 0;
                }
                *(d as *mut func_t) =
                    (func as *const dfunction_t).offset_from(pr_functions) as func_t;
            }
            _ => {}
        }
        1
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_ParseEdict(mut data: *mut c_char, ent: *mut edict_t) -> *mut c_char {
        let mut keyname = [0 as c_char; 256];
        let mut init = false;
        let ct = com_token_ptr();

        if ent != sv.edicts {
            memset(
                core::ptr::addr_of_mut!((*ent).v) as *mut c_void,
                0,
                ((*progs).entityfields * 4) as usize,
            );
        }

        loop {
            data = COM_Parse(data);
            if *ct == b'}' as c_char {
                break;
            }
            if data.is_null() {
                Sys_Error(c"ED_ParseEntity: EOF without closing brace".as_ptr());
            }

            // anglehack: QuakeEd writes a scalar "angle"; promote to "angles"
            let anglehack = if strcmp(ct, c"angle".as_ptr()) == 0 {
                strcpy(ct, c"angles".as_ptr());
                true
            } else {
                false
            };
            if strcmp(ct, c"light".as_ptr()) == 0 {
                strcpy(ct, c"light_lev".as_ptr());
            }

            strcpy(keyname.as_mut_ptr(), ct);
            // trim trailing spaces from the key
            let mut n = strlen(keyname.as_ptr()) as isize;
            while n != 0 && keyname[(n - 1) as usize] == b' ' as c_char {
                keyname[(n - 1) as usize] = 0;
                n -= 1;
            }

            data = COM_Parse(data);
            if data.is_null() {
                Sys_Error(c"ED_ParseEntity: EOF without closing brace".as_ptr());
            }
            if *ct == b'}' as c_char {
                Sys_Error(c"ED_ParseEntity: closing brace without data".as_ptr());
            }

            init = true;

            if keyname[0] == b'_' as c_char {
                continue; // utility comment
            }

            let key = ED_FindField(keyname.as_ptr());
            if key.is_null() {
                Con_Printf(c"'%s' is not a field\n".as_ptr(), keyname.as_ptr());
                continue;
            }

            if anglehack {
                let mut temp = [0 as c_char; 32];
                strcpy(temp.as_mut_ptr(), ct);
                sprintf(ct, c"0 %s 0".as_ptr(), temp.as_ptr());
            }

            if ED_ParseEpair(core::ptr::addr_of_mut!((*ent).v) as *mut c_void, key, ct) == 0 {
                Host_Error(c"ED_ParseEdict: parse error".as_ptr());
            }
        }

        if !init {
            (*ent).free = 1;
        }
        data
    }

    #[no_mangle]
    pub unsafe extern "C" fn ED_LoadFromFile(mut data: *mut c_char) {
        let mut ent: *mut edict_t = core::ptr::null_mut();
        let mut inhibit = 0;
        let ct = com_token_ptr();
        (*pr_global_struct).time = sv.time as f32;

        loop {
            data = COM_Parse(data);
            if data.is_null() {
                break;
            }
            if *ct != b'{' as c_char {
                Sys_Error(c"ED_LoadFromFile: found %s when expecting {".as_ptr(), ct);
            }

            ent = if ent.is_null() { EDICT_NUM(0) } else { ED_Alloc() };
            data = ED_ParseEdict(data, ent);

            // strip entities for other skill levels / deathmatch
            let sf = (*ent).v.spawnflags as c_int;
            if deathmatch.value != 0.0 {
                if sf & SPAWNFLAG_NOT_DEATHMATCH != 0 {
                    ED_Free(ent);
                    inhibit += 1;
                    continue;
                }
            } else if (current_skill == 0 && sf & SPAWNFLAG_NOT_EASY != 0)
                || (current_skill == 1 && sf & SPAWNFLAG_NOT_MEDIUM != 0)
                || (current_skill >= 2 && sf & SPAWNFLAG_NOT_HARD != 0)
            {
                ED_Free(ent);
                inhibit += 1;
                continue;
            }

            if (*ent).v.classname == 0 {
                Con_Printf(c"No classname for:\n".as_ptr());
                ED_Print(ent);
                ED_Free(ent);
                continue;
            }

            let func = ED_FindFunction(PR_GetString((*ent).v.classname));
            if func.is_null() {
                Con_Printf(c"No spawn function for:\n".as_ptr());
                ED_Print(ent);
                ED_Free(ent);
                continue;
            }

            (*pr_global_struct).self_ = edict_to_prog(ent);
            crate::pr_exec::pr_execute_program(
                (func as *const dfunction_t).offset_from(pr_functions) as func_t,
            );
        }

        Con_DPrintf(c"%i entities inhibited\n".as_ptr(), inhibit);
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_LoadProgs() {
        // flush the non-C variable lookup cache
        for i in 0..2 {
            GEFV_CACHE[i].field[0] = 0;
        }

        let mut crc: u16 = 0;
        crate::crc::CRC_Init(&mut crc);

        let p = COM_LoadHunkFile(c"progs.dat".as_ptr()) as *mut u8;
        if p.is_null() {
            Sys_Error(c"PR_LoadProgs: couldn't load progs.dat".as_ptr());
        }
        Con_DPrintf(c"Programs occupy %iK.\n".as_ptr(), com_filesize / 1024);

        let size = com_filesize as usize;
        let buf = core::slice::from_raw_parts(p, size);
        for &byte in buf {
            crate::crc::CRC_ProcessByte(&mut crc, byte);
        }
        pr_crc = crc;

        // header byte-swap is identity on this little-endian target; validate
        // the whole image before deriving any pointer (the sandbox boundary).
        if validate_progs(buf).is_err() {
            Sys_Error(c"PR_LoadProgs: malformed progs.dat".as_ptr());
        }

        let h = p as *mut dprograms_t;
        progs = h;
        if (*h).version != PROG_VERSION {
            Sys_Error(
                c"progs.dat has wrong version number (%i should be %i)".as_ptr(),
                (*h).version,
                PROG_VERSION,
            );
        }
        if (*h).crc != PROGHEADER_CRC {
            Sys_Error(
                c"progs.dat system vars have been modified, progdefs.h is out of date".as_ptr(),
            );
        }

        pr_functions = p.add((*h).ofs_functions as usize) as *mut dfunction_t;
        pr_strings = p.add((*h).ofs_strings as usize) as *mut c_char;
        pr_stringssize = (*h).numstrings;
        pr_newstrings = core::ptr::null_mut();
        pr_newstringssize = 0;
        NUM_ENGINE_STRINGS = 0;
        pr_globaldefs = p.add((*h).ofs_globaldefs as usize) as *mut ddef_t;
        pr_fielddefs = p.add((*h).ofs_fielddefs as usize) as *mut ddef_t;
        pr_statements = p.add((*h).ofs_statements as usize) as *mut dstatement_t;
        pr_global_struct = p.add((*h).ofs_globals as usize) as *mut globalvars_t;
        pr_globals = pr_global_struct as *mut f32;
        // D-QC-5 (audit fix): cap the entity field count before the size
        // math — pr_edict_size drives the edict arena stride
        // (sv.max_edicts * pr_edict_size) and every field-index bound. A
        // hostile progs claiming a huge entityfields would wrap the i32
        // arithmetic and/or balloon the arena. 8192 fields is far beyond any
        // real progs (vanilla id progs use ~180). See DEVIATIONS.md.
        if (*h).entityfields < 0 || (*h).entityfields > 8192 {
            Host_Error(
                b"ED_LoadFile: bad entityfields %i\0".as_ptr() as *const c_char,
                (*h).entityfields,
            );
        }
        pr_edict_size = (*h).entityfields * 4 + size_of::<edict_t>() as c_int
            - size_of::<entvars_t>() as c_int;
        if pr_edict_size <= 0 {
            Host_Error(
                b"ED_LoadFile: bad pr_edict_size %i\0".as_ptr() as *const c_char,
                pr_edict_size,
            );
        }
        // lump byte-swaps are identity on little-endian.
    }

    #[no_mangle]
    pub unsafe extern "C" fn PR_Init() {
        Cmd_AddCommand(c"edict".as_ptr(), Some(ED_PrintEdict_f as unsafe extern "C" fn()));
        Cmd_AddCommand(c"edicts".as_ptr(), Some(ED_PrintEdicts as unsafe extern "C" fn()));
        Cmd_AddCommand(c"edictcount".as_ptr(), Some(ED_Count as unsafe extern "C" fn()));
        Cmd_AddCommand(
            c"profile".as_ptr(),
            Some(crate::pr_exec::PR_Profile_f as unsafe extern "C" fn()),
        );
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(nomonsters));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(gamecfg));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(scratch1));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(scratch2));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(scratch3));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(scratch4));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(savedgamecfg));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(saved1));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(saved2));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(saved3));
        Cvar_RegisterVariable(core::ptr::addr_of_mut!(saved4));
    }

    #[no_mangle]
    pub unsafe extern "C" fn EDICT_NUM(n: c_int) -> *mut edict_t {
        crate::pr_edict_arena::edict_num(n)
    }

    #[no_mangle]
    pub unsafe extern "C" fn NUM_FOR_EDICT(e: *mut edict_t) -> c_int {
        crate::pr_edict_arena::num_for_edict(e)
    }

    // D-HARNESS-1 companion: the engine PR_GetString's engine-string path
    // (negative offsets -> ENGINE_STRINGS) is a Rust-only extension with no
    // C reference to difftest against, so it gets a direct unit test here.
    #[cfg(test)]
    mod engine_string_tests {
        use super::*;

        #[test]
        fn pr_getstring_engine_strings_roundtrip() {
            unsafe {
                // progs table absent -> positive offsets report the sentinel
                pr_strings = core::ptr::null_mut();
                assert_eq!(
                    core::ffi::CStr::from_ptr(PR_GetString(0)),
                    core::ffi::CStr::from_bytes_with_nul(b"<pr_strings NULL>\0").unwrap()
                );

                let mut buf: [u8; 8] = *b"hello\0\0\0";
                let idx = PR_SetEngineString(buf.as_ptr() as *const c_char);
                assert!(idx < 0, "engine string must encode as a negative index");
                // dedupe: the same pointer encodes to the same index
                assert_eq!(PR_SetEngineString(buf.as_ptr() as *const c_char), idx);
                // null -> 0 ("", the empty string at pr_strings[0])
                assert_eq!(PR_SetEngineString(core::ptr::null()), 0);
                // roundtrip resolves to the original bytes
                let got = PR_GetString(idx);
                assert_eq!(
                    core::ffi::CStr::from_ptr(got),
                    core::ffi::CStr::from_bytes_with_nul(b"hello\0").unwrap()
                );
                // a wild negative index past the table degrades to ""
                let wild = PR_GetString(-(NUM_ENGINE_STRINGS as c_int) - 7);
                assert_eq!(
                    core::ffi::CStr::from_ptr(wild),
                    core::ffi::CStr::from_bytes_with_nul(b"\0").unwrap()
                );
                // clean up: reset so other tests start from a fresh table
                NUM_ENGINE_STRINGS = 0;
                pr_strings = core::ptr::null_mut();
            }
        }
    }
}
