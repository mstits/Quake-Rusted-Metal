//! The edict-arena access layer — the bounds-checked, single-point accessors for
//! the server entity array (`sv.edicts`): EDICT_NUM / NUM_FOR_EDICT / ED_ClearEdict
//! / ED_Alloc. Extracted into a non-engine-gated module so the differential
//! harness can diff them against the frozen C reference, and as the first step of
//! the Phase-4 ownership pivot: this is where a safe, Rust-owned arena API will
//! grow. The engine's `#[no_mangle]` exports in pr_edict delegate here, so this
//! is the single source of truth.
//!
//! These read/write the shared VM+server globals (`sv`/`svs`/`progs`/
//! `pr_edict_size`) — provided by the other Rust modules in the game and by the
//! diff stubs in the harness. No behavior change vs the original in-place code.
#![allow(non_snake_case)]

use crate::ffi::{dprograms_t, edict_t, server_static_t, server_t};
use core::ffi::{c_char, c_int, c_void};

const MAX_EDICTS: c_int = 2048;

extern "C" {
    static mut sv: server_t;
    static mut svs: server_static_t;
    static progs: *mut dprograms_t;
    static pr_edict_size: c_int;
    fn Sys_Error(error: *const c_char, ...);
    fn SV_UnlinkEdict(ed: *mut edict_t);
    fn memset(s: *mut c_void, c: c_int, n: usize) -> *mut c_void;
}

/// 16-byte-aligned storage chunk, so the Rust-owned arena matches the alignment
/// (and zero-fill) the C `Hunk_AllocName` gave the edict array. The bytes are
/// reached through the raw `sv.edicts` view, not this field.
#[repr(align(16))]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Align16([u8; 16]);

/// Rust-owned backing storage for the edict arena. The server still reaches it
/// through the raw `sv.edicts` view, but the *memory's lifetime is now Rust's*,
/// not the C Hunk's — the ownership move at the heart of the Phase-4 pivot.
/// Replaced (the previous map's arena dropped) on each `alloc_arena`.
static mut EDICT_STORAGE: Option<Vec<Align16>> = None;

/// Allocate a fresh, zeroed `max_edicts * stride`-byte arena owned by Rust and
/// return its base pointer for `sv.edicts`. 16-byte aligned + zeroed like the old
/// `Hunk_AllocName("edicts")`. Drops the previous arena.
pub unsafe fn alloc_arena(max_edicts: c_int, stride: c_int) -> *mut edict_t {
    let bytes = max_edicts as usize * stride as usize;
    let chunks = bytes.div_ceil(16);
    let mut v = vec![Align16([0u8; 16]); chunks];
    let base = v.as_mut_ptr() as *mut edict_t;
    *core::ptr::addr_of_mut!(EDICT_STORAGE) = Some(v); // drops the previous map's arena
    base
}

/// A bounds-checked handle to the edict arena's backing storage: base address,
/// per-edict stride, and slot capacity. The single point of pointer arithmetic
/// into `sv.edicts`. Today it *views* the Hunk-allocated buffer the server owns;
/// it is the seam where the ownership pivot will move the backing storage into
/// Rust (a `Vec`) so the arena becomes a self-contained, `Send`/`Sync` value
/// instead of a raw pointer into a global. The math is byte-identical to the C
/// EDICT_NUM / NUM_FOR_EDICT macros.
pub struct EdictArena {
    base: *mut u8,
    stride: c_int,
    max: c_int,
}

impl EdictArena {
    /// Build a handle from the live server globals.
    #[inline]
    pub unsafe fn current() -> Self {
        EdictArena { base: sv.edicts as *mut u8, stride: pr_edict_size, max: sv.max_edicts }
    }

    /// Build a handle over an explicit buffer — for benchmarks/tests that own
    /// their own arena rather than viewing the live `sv.edicts`.
    #[inline]
    pub fn from_raw(base: *mut u8, stride: c_int, max: c_int) -> Self {
        EdictArena { base, stride, max }
    }

    /// `arena[n]`, bounds-checked against capacity (Sys_Error on a bad index).
    #[inline]
    pub unsafe fn at(&self, n: c_int) -> *mut edict_t {
        if n < 0 || n >= self.max {
            Sys_Error(c"EDICT_NUM: bad number %i".as_ptr(), n);
        }
        self.base.offset((n * self.stride) as isize) as *mut edict_t
    }

    /// Index of an edict pointer, bounds-checked against the live `count`.
    #[inline]
    pub unsafe fn index_of(&self, e: *mut edict_t, count: c_int) -> c_int {
        let b = (e as isize - self.base as isize) as c_int / self.stride;
        if b < 0 || b >= count {
            Sys_Error(c"NUM_FOR_EDICT: bad pointer".as_ptr());
        }
        b
    }

    /// Apply `f` to each edict in `[start, end)` across all cores. The range is
    /// split into disjoint, non-overlapping slices — one per worker — so the
    /// edicts a worker touches alias no other worker's. `f` must therefore be
    /// per-entity-independent (it reads/writes only the edict it is handed); the
    /// caller guarantees that, which is why this is `unsafe`.
    ///
    /// This is the primitive the parallel server simulation is built on: the
    /// edict arena being Rust-owned is what lets the borrow split be sound. The
    /// benchmark (rust/bench) showed this pattern scales ~14x; the determinism
    /// test proves a parallel pass is bit-identical to the serial one — the
    /// PLAN.md gate that parallelism must not change observable results.
    pub unsafe fn par_each<F>(&self, start: c_int, end: c_int, f: F)
    where
        F: Fn(*mut edict_t) + Sync,
    {
        // usize is Send; reconstitute the edict pointer per index inside the pool.
        let base = self.base as usize;
        let stride = self.stride as usize;
        crate::workpool::for_each(start.max(0) as usize, end.max(0) as usize, move |i| {
            f((base + i * stride) as *mut edict_t)
        });
    }
}

/// `sv.edicts[n]` with the C bounds check (EDICT_NUM).
pub unsafe fn edict_num(n: c_int) -> *mut edict_t {
    EdictArena::current().at(n)
}

/// Inverse of `edict_num`: the index of an edict pointer, bounds-checked.
pub unsafe fn num_for_edict(e: *mut edict_t) -> c_int {
    EdictArena::current().index_of(e, sv.num_edicts)
}

/// Zero an edict's entvars region and mark it in-use.
pub unsafe fn ed_clear_edict(e: *mut edict_t) {
    memset(
        core::ptr::addr_of_mut!((*e).v) as *mut c_void,
        0,
        ((*progs).entityfields * 4) as usize,
    );
    (*e).free = 0;
}

/// Allocate an edict: reuse a freed slot (after the relax window) if one exists,
/// else append. Byte-exact port of ED_Alloc.
pub unsafe fn ed_alloc() -> *mut edict_t {
    let mut i = svs.maxclients + 1;
    while i < sv.num_edicts {
        let e = edict_num(i);
        // relax replacement during the first couple seconds of server time
        if (*e).free != 0 && ((*e).freetime < 2.0 || sv.time - (*e).freetime as f64 > 0.5) {
            ed_clear_edict(e);
            return e;
        }
        i += 1;
    }
    if i == MAX_EDICTS {
        Sys_Error(c"ED_Alloc: no free edicts".as_ptr());
    }
    sv.num_edicts += 1;
    let e = edict_num(i);
    ed_clear_edict(e);
    e
}

/// Mark an edict free for later reuse: unlink it from the world, clear the fields
/// the engine resets on free, and stamp freetime. Byte-exact port of ED_Free.
pub unsafe fn ed_free(ed: *mut edict_t) {
    SV_UnlinkEdict(ed); // unlink from world

    (*ed).free = 1;
    (*ed).v.model = 0;
    (*ed).v.takedamage = 0.0;
    (*ed).v.modelindex = 0.0;
    (*ed).v.colormap = 0.0;
    (*ed).v.skin = 0.0;
    (*ed).v.frame = 0.0;
    (*ed).v.origin = [0.0; 3];
    (*ed).v.angles = [0.0; 3];
    (*ed).v.nextthink = -1.0;
    (*ed).v.solid = 0.0;

    (*ed).freetime = sv.time as f32;
}
