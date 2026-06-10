//! Port of cd_null.c — the null CD-audio backend. Every entry point is a stub
//! (the macOS build has no CD playback), so this is pure C-ABI surface with no
//! testable logic; it exists only to provide the CDAudio_* symbols the engine
//! links. Engine-only.
#![cfg(feature = "engine")]

use core::ffi::c_int;

#[no_mangle]
pub extern "C" fn CDAudio_Play(_track: u8, _looping: c_int) {}

#[no_mangle]
pub extern "C" fn CDAudio_Stop() {}

#[no_mangle]
pub extern "C" fn CDAudio_Pause() {}

#[no_mangle]
pub extern "C" fn CDAudio_Resume() {}

#[no_mangle]
pub extern "C" fn CDAudio_Update() {}

#[no_mangle]
pub extern "C" fn CDAudio_Init() -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn CDAudio_Shutdown() {}
