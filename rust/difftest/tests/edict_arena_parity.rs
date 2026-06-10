//! Differential parity for the edict-arena accessors — the first verifiable step
//! of the Phase-4 ownership pivot. Frozen C reference (cref/pr_edict_arena_ref.c)
//! vs quakecore::pr_edict_arena (EDICT_NUM / NUM_FOR_EDICT / ED_ClearEdict /
//! ED_Alloc). Both sides read/write the same sv/svs/progs/pr_edict_size globals
//! (defined in stubs.c).
//!
//! ED_Alloc's free-list reuse + "relax during the first couple seconds" window is
//! the byte-exactness-sensitive part: which freed slot gets reused, and when.
//! This drives a fuzzed alloc/free/time sequence; at each ED_Alloc it forks the
//! shared state, runs the C and Rust allocators from the *same* start, and
//! asserts identical returned index, num_edicts, and arena bytes.

#![allow(static_mut_refs)] // harness drives the shared C globals directly

mod common;

use quakecore::ffi::{dprograms_t, edict_t, entvars_t, server_static_t, server_t};
use quakecore::pr_edict_arena as rs;
use std::ffi::c_int;

extern "C" {
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut progs: *mut dprograms_t;
    static mut pr_edict_size: c_int;
    fn ED_Alloc() -> *mut edict_t;
    fn ED_Free(ed: *mut edict_t);
}

const MAXCLIENTS: c_int = 4;
const MAX_EDICTS: c_int = 200; // sv.max_edicts; kept well under the hard 2048 cap

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
}

#[test]
fn ed_alloc_lifecycle_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap(); // shared sv/svs/progs globals
    let mut rng = Rng::new(0xED1C_A11C);

    let stride = std::mem::size_of::<edict_t>();
    let arena_bytes = MAX_EDICTS as usize * stride;
    let mut arena = vec![0u8; arena_bytes];
    let mut prog: dprograms_t = unsafe { std::mem::zeroed() };
    prog.entityfields = (std::mem::size_of::<entvars_t>() / 4) as c_int;

    let slot = |arena: &mut [u8], i: c_int| -> *mut edict_t {
        unsafe { arena.as_mut_ptr().add(i as usize * stride) as *mut edict_t }
    };

    unsafe {
        pr_edict_size = stride as c_int;
        progs = &mut prog;
        svs.maxclients = MAXCLIENTS;
        sv.max_edicts = MAX_EDICTS;
        sv.edicts = arena.as_mut_ptr() as *mut edict_t;
        sv.num_edicts = MAXCLIENTS + 1;
        sv.time = 0.0;
    }

    let mut allocs = 0u64;
    for _ in 0..300_000 {
        unsafe {
            // advance server time occasionally so the relax window is exercised
            // on both sides of the 2.0s / 0.5s thresholds
            if rng.u32() % 16 == 0 {
                sv.time += (rng.u32() % 100) as f64 * 0.05;
            }

            let live = sv.num_edicts - (MAXCLIENTS + 1);
            let action = rng.u32() % 3;
            if action == 0 && live > 0 {
                // free a random in-use slot: mark free + stamp freetime, exactly
                // as ED_Free's relevant fields would (no SV_UnlinkEdict needed —
                // these slots are never linked in this harness)
                let i = MAXCLIENTS + 1 + (rng.u32() % live as u32) as c_int;
                let e = slot(&mut arena, i);
                (*e).free = 1;
                // freetime spread across the relax thresholds
                (*e).freetime = match rng.u32() % 3 {
                    0 => (rng.u32() % 3) as f32,             // < 2.0 (always reusable)
                    1 => sv.time as f32 - 0.25,              // recent (within 0.5s)
                    _ => sv.time as f32 - (rng.u32() % 5) as f32, // older
                };
            } else {
                // fork the mutable shared state, run both allocators from it
                let snap = arena.clone();
                let snap_num = sv.num_edicts;

                let c_e = ED_Alloc();
                let c_idx = (c_e as usize - arena.as_ptr() as usize) / stride;
                let c_num = sv.num_edicts;
                let c_arena = arena.clone();

                arena.copy_from_slice(&snap);
                sv.num_edicts = snap_num;

                let r_e = rs::ed_alloc();
                let r_idx = (r_e as usize - arena.as_ptr() as usize) / stride;

                assert_eq!(c_idx, r_idx, "ED_Alloc returned slot (time={})", sv.time);
                assert_eq!(c_num, sv.num_edicts, "num_edicts after ED_Alloc");
                assert!(arena == c_arena, "arena bytes after ED_Alloc (slot {c_idx})");
                allocs += 1;
            }

            // keep num_edicts comfortably under the cap by freeing the tail when high
            if sv.num_edicts > MAX_EDICTS - 8 {
                for i in (MAXCLIENTS + 1)..sv.num_edicts {
                    let e = slot(&mut arena, i);
                    (*e).free = 1;
                    (*e).freetime = 0.0;
                }
            }
        }
    }
    eprintln!("ed_alloc_lifecycle_parity: {allocs} ED_Alloc ops bit-exact");
}

/// ED_Free clears a fixed set of entvars fields and stamps freetime. Fill a slot
/// with random garbage, run the C and Rust frees from the same start at the same
/// sv.time, and assert identical bytes — catches any field the port clears
/// differently (or misses).
#[test]
fn ed_free_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0xF2EE_ED1C);
    let stride = std::mem::size_of::<edict_t>();
    let mut arena = vec![0u8; stride];

    unsafe {
        sv.edicts = arena.as_mut_ptr() as *mut edict_t;
    }
    let e = arena.as_mut_ptr() as *mut edict_t;

    for _ in 0..200_000 {
        let garbage: Vec<u8> = (0..stride).map(|_| rng.u32() as u8).collect();
        // freetime source: spread over the float range, incl. exact integers
        let t = match rng.u32() % 3 {
            0 => (rng.u32() % 8) as f64,
            1 => 0.0,
            _ => rng.u32() as f64 * 1e-3,
        };
        unsafe {
            sv.time = t;

            arena.copy_from_slice(&garbage);
            ED_Free(e);
            let c_bytes = arena.clone();

            arena.copy_from_slice(&garbage);
            rs::ed_free(e);

            assert!(arena == c_bytes, "ED_Free cleared bytes diverged (t={t})");
        }
    }
    eprintln!("ed_free_parity: 200000 ED_Free ops bit-exact");
}

/// A representative per-entity-independent op (SV_CheckVelocity-style clamp +
/// NaN scrub): reads/writes only the edict it is handed.
unsafe fn check_velocity(e: *mut edict_t) {
    const MAXVEL: f32 = 2000.0;
    for k in 0..3 {
        let v = (*e).v.velocity[k];
        (*e).v.velocity[k] = if v.is_nan() {
            0.0
        } else if v > MAXVEL {
            MAXVEL
        } else if v < -MAXVEL {
            -MAXVEL
        } else {
            v
        };
    }
}

/// The payoff property: a parallel per-entity pass over the Rust-owned arena
/// (EdictArena::par_each) must produce byte-identical results to the serial loop.
/// This is the PLAN.md gate — "parallelism must not change observable results" —
/// proven on the real arena type rather than the standalone benchmark.
#[test]
fn arena_par_each_determinism() {
    let _g = common::HUNK_LOCK.lock().unwrap(); // shared sv globals
    let mut rng = Rng::new(0x9A7A_11E1);
    let stride = std::mem::size_of::<edict_t>();
    const COUNT: c_int = 8192;

    let mut a = vec![0u8; COUNT as usize * stride];
    // populate velocities: mostly finite, some > maxvel, some NaN — to exercise
    // every clamp branch
    for i in 0..COUNT as usize {
        let e = unsafe { a.as_mut_ptr().add(i * stride) as *mut edict_t };
        for k in 0..3 {
            let r = rng.u32();
            let v = match r % 8 {
                0 => f32::NAN,
                1 => 5000.0 - (r % 10000) as f32, // often out of range
                _ => (r as f32 / u32::MAX as f32) * 4000.0 - 2000.0,
            };
            unsafe {
                (*e).v.velocity[k] = v;
            }
        }
    }
    let mut b = a.clone();

    // serial pass over A
    for i in 0..COUNT as usize {
        unsafe { check_velocity(a.as_mut_ptr().add(i * stride) as *mut edict_t) };
    }

    // parallel pass over B, through the owned arena handle (all cores)
    unsafe {
        pr_edict_size = stride as c_int;
        sv.edicts = b.as_mut_ptr() as *mut edict_t;
        sv.max_edicts = COUNT;
        rs::EdictArena::current().par_each(0, COUNT, |e| check_velocity(e));
    }

    assert!(a == b, "parallel par_each diverged from the serial pass");
    eprintln!("arena_par_each_determinism: {COUNT} edicts, parallel == serial bit-exact");
}
