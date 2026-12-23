//! Differential parity for the QuakeC interpreter: the frozen C reference
//! (cref/pr_exec_ref.c) vs the Rust port, over synthetic random bytecode.
//!
//! Both interpreters read the same VM-state globals (pr_globals/pr_statements/
//! pr_functions/progs). A random program runs through C, then over a fresh copy
//! of the initial globals through Rust; the resulting pr_globals are compared
//! bit-for-bit. Scalar arithmetic/compare/store opcodes (no edict/call/string),
//! over moderate finite values so the `(int)` casts in BITAND/BITOR are defined.

mod common;

use quakecore::ffi::{
    dfunction_t, dprograms_t, dstatement_t, edict_t, globalvars_t, server_state_t_ss_loading,
    server_t,
};
use quakecore::pr_exec;

extern "C" {
    fn PR_ExecuteProgram(fnum: i32);
    static mut pr_globals: *mut f32;
    static mut pr_statements: *mut dstatement_t;
    static mut pr_functions: *mut dfunction_t;
    static mut pr_global_struct: *mut globalvars_t;
    static mut progs: *mut dprograms_t;
    static mut pr_depth: i32;
    static mut localstack_used: i32;
    static mut sv: server_t;
    // D-HARNESS-1: the C reference's real PR_GetString reads these
    static mut pr_strings: *mut std::ffi::c_char;
    static mut pr_stringssize: i32;
    static mut pr_newstrings: *mut std::ffi::c_char;
}

const OP_DONE: u16 = 0;
// scalar opcodes (write a single float to c, or store to b)
const SCALAR_OPS: &[u16] = &[
    1, 5, 6, 8, // MUL_F, DIV_F, ADD_F, SUB_F
    10, 15, // EQ_F, NE_F
    20, 21, 22, 23, // LE, GE, LT, GT
    44, // NOT_F
    62, 63, 64, 65, // AND, OR, BITAND, BITOR
    31, // STORE_F
];

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn u32(&mut self) -> u32 {
        self.u64() as u32
    }
    /// moderate finite float — keeps (int) casts in BITAND/BITOR well-defined
    fn fval(&mut self) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        (t * 2_000_000.0 - 1_000_000.0) as f32
    }
}

const NG: usize = 256;

fn zeroed_func() -> dfunction_t {
    unsafe { std::mem::zeroed() }
}

/// global operand index leaving room for a 3-float (vector) access
fn gidx(rng: &mut Rng) -> i16 {
    (30 + rng.u32() % (NG as u32 - 33)) as i16
}

/// Run entry function 1 through the C reference, then over a fresh copy of the
/// same initial globals through the Rust port, and assert pr_globals match.
unsafe fn run_program(init: &[f32], stmts: &mut [dstatement_t], funcs: &mut [dfunction_t]) {
    let mut prog: dprograms_t = std::mem::zeroed();
    prog.numfunctions = funcs.len() as i32;
    prog.numstatements = stmts.len() as i32;
    prog.numglobals = init.len() as i32;

    pr_statements = stmts.as_mut_ptr();
    pr_functions = funcs.as_mut_ptr();
    progs = &mut prog;

    let mut g_c = init.to_vec();
    pr_globals = g_c.as_mut_ptr();
    pr_global_struct = g_c.as_mut_ptr() as *mut globalvars_t;
    pr_depth = 0;
    localstack_used = 0;
    PR_ExecuteProgram(1);

    let mut g_r = init.to_vec();
    pr_globals = g_r.as_mut_ptr();
    pr_global_struct = g_r.as_mut_ptr() as *mut globalvars_t;
    pr_exec::pr_execute_program(1);

    for i in 0..init.len() {
        assert_eq!(
            g_c[i].to_bits(),
            g_r[i].to_bits(),
            "global[{i}]: C={} Rust={}",
            g_c[i],
            g_r[i]
        );
    }
}

#[test]
fn interpreter_vector_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x7EC0);
    // ADD_V, SUB_V, MUL_V, MUL_FV, MUL_VF, EQ_V, NE_V, NOT_V, STORE_V
    const VOPS: &[u16] = &[7, 9, 2, 3, 4, 11, 16, 45, 32];
    for _ in 0..20_000 {
        let init: Vec<f32> = (0..NG).map(|_| rng.fval()).collect();
        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        for _ in 0..(1 + rng.u32() % 40) {
            let op = VOPS[rng.u32() as usize % VOPS.len()];
            stmts.push(dstatement_t { op, a: gidx(&mut rng), b: gidx(&mut rng), c: gidx(&mut rng) });
        }
        stmts.push(dstatement_t { op: 43, a: gidx(&mut rng), b: 0, c: 0 });
        let mut funcs = vec![zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1;
        unsafe { run_program(&init, &mut stmts, &mut funcs) };
    }
    eprintln!("interpreter_vector_parity: 20000 vector programs bit-exact");
}

#[test]
fn interpreter_controlflow_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x60F0);
    for _ in 0..20_000 {
        // some exact zeros so IF/IFNOT exercises both branches
        let init: Vec<f32> = (0..NG)
            .map(|_| if rng.u32() % 4 == 0 { 0.0 } else { rng.fval() })
            .collect();
        let n = 5 + (rng.u32() % 40) as usize;
        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        for i in 1..=n {
            let r = rng.u32() % 10;
            if r < 6 {
                let op = SCALAR_OPS[rng.u32() as usize % SCALAR_OPS.len()];
                stmts.push(dstatement_t { op, a: gidx(&mut rng), b: gidx(&mut rng), c: gidx(&mut rng) });
            } else {
                // forward-only jump: target i+off in [i+1, n+1] (statement n+1 is RETURN)
                let off = (1 + rng.u32() % (n + 1 - i) as u32) as i16;
                match r {
                    6 => stmts.push(dstatement_t { op: 49, a: gidx(&mut rng), b: off, c: 0 }), // IF
                    7 => stmts.push(dstatement_t { op: 50, a: gidx(&mut rng), b: off, c: 0 }), // IFNOT
                    _ => stmts.push(dstatement_t { op: 61, a: off, b: 0, c: 0 }),              // GOTO
                }
            }
        }
        stmts.push(dstatement_t { op: 43, a: gidx(&mut rng), b: 0, c: 0 }); // RETURN at n+1
        let mut funcs = vec![zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1;
        unsafe { run_program(&init, &mut stmts, &mut funcs) };
    }
    eprintln!("interpreter_controlflow_parity: 20000 jump programs bit-exact");
}

#[test]
fn interpreter_call_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0xCA11);
    // func1 (entry) passes a parameter to func2 and stores the return; func2 has
    // a parm + locals at globals[40..48] and clobbers them — PR_EnterFunction /
    // PR_LeaveFunction must save & restore that region across the call.
    for _ in 0..20_000 {
        let mut init: Vec<f32> = (0..NG).map(|_| rng.fval()).collect();
        init[50] = f32::from_bits(2); // func reference: func2 is pr_functions[2]

        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        // func1 @1: STORE arg into OFS_PARM0(=4); CALL1 func2; RETURN
        stmts.push(dstatement_t { op: 31, a: 10, b: 4, c: 0 }); // STORE_F g[10] -> OFS_PARM0
        stmts.push(dstatement_t { op: 52, a: 50, b: 0, c: 0 }); // CALL1 func2
        stmts.push(dstatement_t { op: 43, a: 1, b: 0, c: 0 }); // RETURN OFS_RETURN
        let func2_start = stmts.len() as i32; // = 4
        // func2 body: random arithmetic over its parm/locals (40..48) + OFS_RETURN
        for _ in 0..(2 + rng.u32() % 8) {
            let op = SCALAR_OPS[rng.u32() as usize % SCALAR_OPS.len()];
            let a = (40 + rng.u32() % 8) as i16;
            let b = (40 + rng.u32() % 8) as i16;
            let c = if rng.u32() % 3 == 0 { 1 } else { (40 + rng.u32() % 8) as i16 }; // sometimes write OFS_RETURN
            stmts.push(dstatement_t { op, a, b, c });
        }
        stmts.push(dstatement_t { op: 43, a: 1, b: 0, c: 0 }); // func2 RETURN

        let mut funcs = vec![zeroed_func(), zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1; // func1
        funcs[2].first_statement = func2_start; // func2
        funcs[2].parm_start = 40;
        funcs[2].locals = 8;
        funcs[2].numparms = 1;
        funcs[2].parm_size[0] = 1;
        unsafe { run_program(&init, &mut stmts, &mut funcs) };
    }
    eprintln!("interpreter_call_parity: 20000 call programs bit-exact");
}

/// Entity-field opcodes: ADDRESS computes a byte offset from a WORD field index
/// (`(byte*)((int*)&ed->v + b) - sv.edicts`), LOAD reads a WORD field index
/// (`(int*)&ed->v + b`), STOREP writes through the byte offset ADDRESS produced.
/// The earlier scalar/vector/control/call fuzzers never touched these, which let
/// a byte-vs-word offset bug in LOAD/ADDRESS reach runtime. This drives an edict
/// arena through C and Rust and compares both pr_globals AND the arena.
#[test]
fn interpreter_entity_field_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0xED1C);

    const EDSIZE: usize = std::mem::size_of::<edict_t>();
    let ofs_v = std::mem::offset_of!(edict_t, v); // entvars start within an edict
    const NEDICTS: usize = 4;
    const ARENA_U64: usize = NEDICTS * EDSIZE / 8;
    assert!(EDSIZE % 8 == 0);
    // headroom: max access is (NEDICTS-1)*EDSIZE + ofs_v + 9*4 + 12
    assert!(ofs_v + 9 * 4 + 12 <= EDSIZE);

    // opcodes
    const ADDRESS: u16 = 30;
    const STOREP_F: u16 = 37;
    const STOREP_V: u16 = 38;
    const LOAD_F: u16 = 24;
    const LOAD_V: u16 = 25;

    for _ in 0..20_000 {
        let mut init: Vec<f32> = (0..NG).map(|_| rng.fval()).collect();
        // entity references (prog byte offsets) at 30.., field word offsets at 40..
        for ei in 0..NEDICTS {
            init[30 + ei] = f32::from_bits((ei * EDSIZE) as u32);
        }
        for j in 0..10 {
            init[40 + j] = f32::from_bits(j as u32);
        }
        // random initial arena bytes so LOAD reads varied values
        let arena: Vec<u64> = (0..ARENA_U64).map(|_| rng.u64()).collect();

        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        for _ in 0..(2 + rng.u32() % 6) {
            let ent_g = (30 + rng.u32() % NEDICTS as u32) as i16;
            let fld_g = (40 + rng.u32() % 10) as i16;
            let ptr_g = (60 + rng.u32() % 20) as i16;
            let val_g = (100 + rng.u32() % 40) as i16;
            let dst_g = (150 + rng.u32() % 40) as i16;
            stmts.push(dstatement_t { op: ADDRESS, a: ent_g, b: fld_g, c: ptr_g });
            let sop = if rng.u32() % 2 == 0 { STOREP_F } else { STOREP_V };
            stmts.push(dstatement_t { op: sop, a: val_g, b: ptr_g, c: 0 });
            let lop = if rng.u32() % 2 == 0 { LOAD_F } else { LOAD_V };
            stmts.push(dstatement_t { op: lop, a: ent_g, b: fld_g, c: dst_g });
        }
        stmts.push(dstatement_t { op: 43, a: 30, b: 0, c: 0 }); // RETURN

        let mut funcs = vec![zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1;

        unsafe {
            let mut prog: dprograms_t = std::mem::zeroed();
            prog.numfunctions = funcs.len() as i32;
            prog.numstatements = stmts.len() as i32;
            prog.numglobals = NG as i32;
            pr_statements = stmts.as_mut_ptr();
            pr_functions = funcs.as_mut_ptr();
            progs = &mut prog;
            sv.state = server_state_t_ss_loading; // ADDRESS world-entity guard off

            // ---- C reference ----
            let mut g_c = init.clone();
            let mut a_c = arena.clone();
            pr_globals = g_c.as_mut_ptr();
            pr_global_struct = g_c.as_mut_ptr() as *mut globalvars_t;
            sv.edicts = a_c.as_mut_ptr() as *mut edict_t;
            pr_depth = 0;
            localstack_used = 0;
            PR_ExecuteProgram(1);

            // ---- Rust port ----
            let mut g_r = init.clone();
            let mut a_r = arena.clone();
            pr_globals = g_r.as_mut_ptr();
            pr_global_struct = g_r.as_mut_ptr() as *mut globalvars_t;
            sv.edicts = a_r.as_mut_ptr() as *mut edict_t;
            pr_exec::pr_execute_program(1);

            for i in 0..NG {
                assert_eq!(
                    g_c[i].to_bits(),
                    g_r[i].to_bits(),
                    "global[{i}] diverged (ofs_v={ofs_v})"
                );
            }
            assert!(a_c == a_r, "edict arena diverged (ofs_v={ofs_v})");
        }
    }
    eprintln!("interpreter_entity_field_parity: 20000 LOAD/ADDRESS/STOREP programs bit-exact");
}

#[test]
fn interpreter_scalar_parity() {
    let _guard = common::HUNK_LOCK.lock().unwrap(); // shared VM-state globals
    let mut rng = Rng::new(0xC0DE);

    for _ in 0..30_000 {
        // initial globals
        let init: Vec<f32> = (0..NG).map(|_| rng.fval()).collect();

        // program: statement[0] is a never-reached DONE; func 1 starts at 1.
        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        let nstmt = 1 + (rng.u32() % 50) as usize;
        for _ in 0..nstmt {
            let op = SCALAR_OPS[(rng.u32() as usize) % SCALAR_OPS.len()];
            // operands: valid global indices, avoiding the reserved 0..30 block
            let a = (30 + rng.u32() % (NG as u32 - 30)) as i16;
            let b = (30 + rng.u32() % (NG as u32 - 30)) as i16;
            let c = (30 + rng.u32() % (NG as u32 - 30)) as i16;
            stmts.push(dstatement_t { op, a, b, c });
        }
        stmts.push(dstatement_t {
            op: 43, // OP_RETURN
            a: (30 + rng.u32() % (NG as u32 - 33)) as i16,
            b: 0,
            c: 0,
        });

        let mut funcs = vec![zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1;
        funcs[1].parm_start = 0;
        funcs[1].locals = 0;
        funcs[1].numparms = 0;

        let mut prog: dprograms_t = unsafe { std::mem::zeroed() };
        prog.numfunctions = funcs.len() as i32;
        prog.numstatements = stmts.len() as i32;
        prog.numglobals = NG as i32;

        // ---- C reference ----
        let mut g_c = init.clone();
        unsafe {
            pr_statements = stmts.as_mut_ptr();
            pr_functions = funcs.as_mut_ptr();
            progs = &mut prog;
            pr_globals = g_c.as_mut_ptr();
            pr_global_struct = g_c.as_mut_ptr() as *mut globalvars_t;
            pr_depth = 0;
            localstack_used = 0;
            PR_ExecuteProgram(1);
        }

        // ---- Rust port ----
        let mut g_r = init.clone();
        unsafe {
            pr_globals = g_r.as_mut_ptr();
            pr_global_struct = g_r.as_mut_ptr() as *mut globalvars_t;
            pr_exec::pr_execute_program(1);
        }

        for i in 0..NG {
            assert_eq!(
                g_c[i].to_bits(),
                g_r[i].to_bits(),
                "global[{i}] diverged: C={} Rust={}",
                g_c[i],
                g_r[i]
            );
        }
    }
    eprintln!("interpreter_scalar_parity: 30000 random programs bit-exact");
}

/// D-HARNESS-1: string-op parity. PR_GetString used to be stubbed to "" in
/// the C reference, which made EQ_S/NE_S vacuous (every string compared
/// equal). The stub now implements the frozen C resolution over a real
/// string table that this test installs, so EQ_S/NE_S/NOT_S compare actual
/// distinct strings. Both VMs resolve through the same C PR_GetString in
/// this binary, so what is under test is the opcode-side semantics (the
/// .string field handling and the strcmp wiring), not PR_GetString itself.
#[test]
fn interpreter_string_parity() {
    const OP_EQ_S: u16 = 12;
    const OP_NE_S: u16 = 17;
    const OP_NOT_S: u16 = 46;
    const OP_RETURN: u16 = 43;
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x51A1);

    // A real string table: "" "a" "b" "ab" "xyz" — offsets 0,1,3,5,8, and
    // 12 is one-past-the-end (resolves to "" via the size guard).
    let mut table: Vec<u8> = Vec::new();
    let mut put = |s: &[u8], table: &mut Vec<u8>| -> i32 {
        let off = table.len() as i32;
        table.extend_from_slice(s);
        table.push(0);
        off
    };
    let off_empty = put(b"", &mut table);
    let off_a = put(b"a", &mut table);
    let off_b = put(b"b", &mut table);
    let off_ab = put(b"ab", &mut table);
    let off_xyz = put(b"xyz", &mut table);
    let ssize = table.len() as i32;
    let offs = [off_empty, off_a, off_b, off_ab, off_xyz, ssize];
    let n_offs = offs.len();

    unsafe {
        pr_newstrings = std::ptr::null_mut();
        pr_strings = table.as_mut_ptr() as *mut std::ffi::c_char;
        pr_stringssize = ssize;
    }

    for _ in 0..20_000 {
        let mut init: Vec<f32> = (0..NG).map(|_| rng.fval()).collect();
        // dedicated string globals: 32..36 hold string offsets; 36/37 hold
        // an offset past the table ("") and a plain float for NOT_F noise
        for slot in 32..36usize {
            init[slot] = offs[rng.u32() as usize % n_offs] as f32;
        }
        init[36] = ssize as f32; // == table end -> ""
        init[37] = rng.fval();

        let n = 5 + (rng.u32() % 40) as usize;
        let mut stmts = vec![dstatement_t { op: OP_DONE, a: 0, b: 0, c: 0 }];
        for _ in 0..n {
            let r = rng.u32() % 3;
            let a = (32 + rng.u32() % 5) as i16; // one of the string slots
            let b = (32 + rng.u32() % 6) as i16; // slots + the end sentinel
            let c = (32 + rng.u32() % 5) as i16;
            match r {
                0 => stmts.push(dstatement_t { op: OP_EQ_S, a, b, c }),
                1 => stmts.push(dstatement_t { op: OP_NE_S, a, b, c }),
                _ => stmts.push(dstatement_t { op: OP_NOT_S, a, b: 0, c }),
            }
        }
        stmts.push(dstatement_t { op: OP_RETURN, a: 0, b: 0, c: 0 });

        let mut funcs = vec![zeroed_func(), zeroed_func()];
        funcs[1].first_statement = 1;
        funcs[1].locals = 0;
        funcs[1].numparms = 0;

        let mut prog: dprograms_t = unsafe { std::mem::zeroed() };
        prog.numfunctions = funcs.len() as i32;
        prog.numstatements = stmts.len() as i32;
        prog.numglobals = NG as i32;

        // ---- C reference ----
        let mut g_c = init.clone();
        unsafe {
            pr_statements = stmts.as_mut_ptr();
            pr_functions = funcs.as_mut_ptr();
            progs = &mut prog;
            pr_globals = g_c.as_mut_ptr();
            pr_global_struct = g_c.as_mut_ptr() as *mut globalvars_t;
            pr_depth = 0;
            localstack_used = 0;
            PR_ExecuteProgram(1);
        }

        // ---- Rust port ----
        let mut g_r = init.clone();
        unsafe {
            pr_globals = g_r.as_mut_ptr();
            pr_global_struct = g_r.as_mut_ptr() as *mut globalvars_t;
            pr_exec::pr_execute_program(1);
        }

        for i in 0..NG {
            assert_eq!(
                g_c[i].to_bits(),
                g_r[i].to_bits(),
                "global[{i}] diverged: C={} Rust={}",
                g_c[i],
                g_r[i]
            );
        }
    }
    eprintln!("interpreter_string_parity: 20000 string programs bit-exact");
}
