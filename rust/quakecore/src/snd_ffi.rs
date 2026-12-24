//! Shared `#[repr(C)]` FFI mirrors for the sound system (sound.h: `sfx_t`,
//! `sfxcache_t`, `dma_t`, `channel_t`; cvar.h: `cvar_t`). Consolidated here so
//! `snd_mix`, `snd_mem`, and (at promote) `snd_dma` share one definition instead
//! of re-declaring them per module. Engine-only; layouts pinned by the size
//! asserts below.
#![cfg(feature = "engine")]

use crate::ffi::cache_user_t;
use core::ffi::{c_char, c_void};

/// `sfx_t` — a registered sound effect (name + cache handle).
#[repr(C)]
pub struct SfxT {
    pub name: [u8; 64], // MAX_QPATH
    pub cache: cache_user_t,
}

/// `sfxcache_t` — a decoded/resampled sound in the cache (header + variable tail).
#[repr(C)]
pub struct SfxCache {
    pub length: i32,
    pub loopstart: i32,
    pub speed: i32,
    pub width: i32,
    pub stereo: i32,
    pub data: [u8; 1], // variable-sized tail
}

/// `dma_t` — the sound DMA / shared-memory buffer descriptor (`shm`).
#[repr(C)]
pub struct DmaT {
    pub gamealive: i32,
    pub soundalive: i32,
    pub splitbuffer: i32,
    pub channels: i32,
    pub samples: i32,
    pub submission_chunk: i32,
    pub samplepos: i32,
    pub samplebits: i32,
    pub speed: i32,
    pub buffer: *mut u8,
}

/// `channel_t` — a playing sound channel.
#[repr(C)]
pub struct ChannelT {
    pub sfx: *mut c_void,
    pub leftvol: i32,
    pub rightvol: i32,
    pub end: i32,
    pub pos: i32,
    pub looping: i32,
    pub entnum: i32,
    pub entchannel: i32,
    pub origin: [f32; 3],
    pub dist_mult: f32,
    pub master_vol: i32,
}

/// `cvar_t` — a console variable.
#[repr(C)]
pub struct CvarT {
    pub name: *const c_char,
    pub string: *const c_char,
    pub archive: u32,
    pub server: u32,
    pub value: f32,
    pub next: *mut CvarT,
}

const _: () = assert!(core::mem::size_of::<ChannelT>() == 56);
const _: () = assert!(core::mem::size_of::<DmaT>() == 48);
const _: () = assert!(core::mem::size_of::<SfxT>() == 72);
