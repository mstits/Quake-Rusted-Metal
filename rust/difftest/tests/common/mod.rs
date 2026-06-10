//! Shared harness helpers for the model-loader parity tests.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Mutex;

/// Serializes model-loader tests: they share the global C Hunk / com_filesize,
/// so they must not run on parallel test threads.
pub static HUNK_LOCK: Mutex<()> = Mutex::new(());

extern "C" {
    /// Reset the bump Hunk to empty (run C ref, snapshot, reset, run Rust).
    pub fn mq_hunk_reset();
    /// Bytes allocated since the last reset.
    pub fn mq_hunk_used() -> std::os::raw::c_long;
    /// Base of the bump arena.
    pub fn mq_hunk_base() -> *mut u8;
}

/// Path to the user-provided id1/pak0.pak (repo root / id1 / pak0.pak).
pub fn pak0_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../id1/pak0.pak")
}

/// Extract one file's bytes from a Quake PAK archive by its archive path.
pub fn pak_extract(pak: &[u8], name: &str) -> Option<Vec<u8>> {
    if pak.len() < 12 || &pak[0..4] != b"PACK" {
        return None;
    }
    let diroff = i32::from_le_bytes(pak[4..8].try_into().unwrap()) as usize;
    let dirlen = i32::from_le_bytes(pak[8..12].try_into().unwrap()) as usize;
    for i in 0..dirlen / 64 {
        let e = &pak[diroff + i * 64..diroff + (i + 1) * 64];
        let end = e[..56].iter().position(|&b| b == 0).unwrap_or(56);
        if std::str::from_utf8(&e[..end]).ok()? == name {
            let pos = i32::from_le_bytes(e[56..60].try_into().unwrap()) as usize;
            let len = i32::from_le_bytes(e[60..64].try_into().unwrap()) as usize;
            return Some(pak[pos..pos + len].to_vec());
        }
    }
    None
}

/// Snapshot the Hunk bytes used since the last reset.
pub unsafe fn hunk_snapshot() -> Vec<u8> {
    let n = mq_hunk_used() as usize;
    std::slice::from_raw_parts(mq_hunk_base(), n).to_vec()
}

/// All archive paths in a PAK ending with `ext` (e.g. ".mdl").
pub fn pak_list_ext(pak: &[u8], ext: &str) -> Vec<String> {
    let mut out = Vec::new();
    if pak.len() < 12 || &pak[0..4] != b"PACK" {
        return out;
    }
    let diroff = i32::from_le_bytes(pak[4..8].try_into().unwrap()) as usize;
    let dirlen = i32::from_le_bytes(pak[8..12].try_into().unwrap()) as usize;
    for i in 0..dirlen / 64 {
        let e = &pak[diroff + i * 64..diroff + (i + 1) * 64];
        let end = e[..56].iter().position(|&b| b == 0).unwrap_or(56);
        if let Ok(name) = std::str::from_utf8(&e[..end]) {
            if name.ends_with(ext) {
                out.push(name.to_string());
            }
        }
    }
    out
}
