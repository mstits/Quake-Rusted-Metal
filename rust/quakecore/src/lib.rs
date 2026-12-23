//! quakecore — incremental Rust port of the Quake engine core.
//!
//! Phase 0 is link-only: this crate builds into `libquakecore.a` and is linked
//! alongside the C objects by build.sh, but replaces no C function yet. It
//! exports a single ABI probe symbol so the archive carries a C-visible symbol,
//! and a trivial pure function the differential harness uses to validate the
//! C-vs-Rust comparison pipeline end to end.
//!
//! Each ported module (Phase 1+) will expose plain Rust functions plus thin
//! `#[no_mangle] pub extern "C"` wrappers under the canonical C names; the C
//! original is removed from build.sh in the same commit that enables the
//! wrapper ("promote"). See PLAN.md.

// This crate is a *byte-exact* C→Rust port: the ported functions deliberately
// mirror the 1996 C source — index loops, manual clamps / range / ascii checks,
// the full M_PI digit string from quakedef.h. Clippy's idiomatic-Rust rewrites
// here would either change behavior (`.clamp()` panics on NaN and reorders the
// min/max test; `.is_ascii_*()` differs on signed-char promotion) or obscure the
// 1:1 correspondence with the C, so they're allowed crate-wide. The #[no_mangle]
// exports are a C-ABI boundary, so a `# Safety` section targets the C caller.
#![allow(
    clippy::approx_constant,
    clippy::excessive_precision,
    clippy::missing_safety_doc,
    clippy::needless_range_loop,
    clippy::manual_clamp,
    clippy::manual_range_contains,
    clippy::manual_is_ascii_check,
    clippy::manual_is_multiple_of,
    clippy::manual_c_str_literals,
    clippy::neg_multiply,
    clippy::too_many_arguments,
)]

pub mod cd_null;
pub mod chase;
pub mod cl_demo;
pub mod cl_input;
pub mod cl_main;
pub mod cl_parse;
pub mod clparse_pure;
pub mod cl_tent;
pub mod cmd;
pub mod console;
pub mod crc;
pub mod cvar;
pub mod draw;
pub mod ffi;
pub mod host;
pub mod host_cmd;
pub mod keys;
pub mod math;
pub mod menu;
pub mod model;
pub mod msg;
pub mod net_loop;
pub mod net_dgrm;
pub mod net_main;
pub mod net_vcr;
pub mod nonintel;
pub mod pr_cmds;
pub mod pr_cmds_pure;
pub mod pr_edict;
pub mod pr_edict_arena;
pub mod pr_exec;
pub mod qcommon;
pub mod r_efrag;
pub mod r_light;
pub mod r_main;
pub mod r_sky;
pub mod r_sprite;
pub mod r_part;
pub mod qcommon_fs;
pub mod qcommon_pure;
pub mod sbar;
pub mod screen;
pub mod sim_islands;
pub mod snd_dma;
pub mod snd_ffi;
pub mod snd_mem;
pub mod snd_mix;
pub mod sv_main;
pub mod sv_main_pure;
pub mod sv_move;
pub mod sv_phys;
pub mod sv_phys_pure;
pub mod sv_user;
pub mod sv_user_pure;
pub mod view;
pub mod wad;
pub mod workpool;
pub mod world;
pub mod zone;

// jemalloc as the global allocator for the shipping engine (engine feature only;
// the difftest harness keeps the default system allocator). On macOS this mainly
// governs the parallel-sim path's per-frame allocations; the C engine and Metal
// renderer keep using system malloc.
#[cfg(feature = "engine")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// ABI probe: a stable C-visible export for the C side to sanity-check it is
/// linked against this archive.
#[no_mangle]
pub extern "C" fn rs_quakecore_abi_version() -> u32 {
    1
}
