//! Model-loader parity: frozen C reference (cref/model_ref.c) vs the Rust port,
//! against real assets from the user's id1/pak0.pak. The C reference and the
//! Rust loader run sequentially into the same bump Hunk (reset between), so the
//! allocated bytes are directly comparable; the model_t output is compared too.
//!
//! Skips cleanly if pak0.pak isn't present (it's user-provided, not in the repo).

mod common;

use common::*;
use quakecore::ffi::model_t;
use quakecore::model;
use std::ffi::c_void;

extern "C" {
    // frozen C reference + the file-size global it/the Rust wrapper key off
    fn Mod_LoadSpriteModel(mod_: *mut model_t, buffer: *mut c_void);
    fn Mod_LoadAliasModel(mod_: *mut model_t, buffer: *mut c_void);
    fn Mod_LoadBrushModel(mod_: *mut model_t, buffer: *mut c_void);
    fn mq_cache_last_size() -> std::os::raw::c_long;
    fn mq_modpool_reset();
    static mut com_filesize: i32;
    static mut loadmodel: *mut model_t;
}

unsafe fn model_bytes(m: &model_t) -> &[u8] {
    std::slice::from_raw_parts(m as *const model_t as *const u8, std::mem::size_of::<model_t>())
}

/// Run the C reference and the Rust port on the same sprite bytes and assert the
/// resulting Hunk bytes and model_t outputs are byte-identical.
unsafe fn check_sprite(bytes: &[u8]) {
    com_filesize = bytes.len() as i32;

    // --- C reference ---
    mq_hunk_reset();
    let mut mc: model_t = std::mem::zeroed();
    Mod_LoadSpriteModel(&mut mc, bytes.as_ptr() as *mut c_void);
    let hunk_c = hunk_snapshot();

    // --- Rust port ---
    mq_hunk_reset();
    let mut mr: model_t = std::mem::zeroed();
    model::load_sprite_model(&mut mr, bytes);
    let hunk_r = hunk_snapshot();

    assert_eq!(hunk_c.len(), hunk_r.len(), "Hunk usage differs");
    assert!(hunk_c == hunk_r, "Hunk bytes differ");

    // model_t fields the sprite loader sets (cache.data is identical because the
    // arena is reset between runs, so the first allocation lands at the same addr)
    assert_eq!(mc.type_, mr.type_, "model.type");
    assert_eq!(mc.synctype, mr.synctype, "model.synctype");
    assert_eq!(mc.numframes, mr.numframes, "model.numframes");
    assert_eq!(mc.flags, mr.flags, "model.flags");
    assert_eq!(mc.mins, mr.mins, "model.mins");
    assert_eq!(mc.maxs, mr.maxs, "model.maxs");
    assert_eq!(mc.cache.data, mr.cache.data, "model.cache.data");
}

#[test]
fn sprite_loader_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let path = pak0_path();
    let pak = match std::fs::read(&path) {
        Ok(d) => d,
        Err(_) => {
            eprintln!("skipping: {} not present", path.display());
            return;
        }
    };

    // every .spr in shareware pak0
    let mut tested = 0;
    for name in ["progs/s_bubble.spr", "progs/s_explod.spr", "progs/s_light.spr"] {
        if let Some(bytes) = pak_extract(&pak, name) {
            unsafe { check_sprite(&bytes) };
            tested += 1;
        }
    }
    assert!(tested > 0, "no .spr fixtures found in pak0");
    eprintln!("sprite_loader_parity: {tested} sprites bit-exact");
}

/// Alias models build a relocatable blob copied to cache; compare the blobs
/// (offset-based, so content comparison is valid) plus the model_t outputs.
unsafe fn check_alias(bytes: &[u8]) {
    com_filesize = bytes.len() as i32;

    mq_hunk_reset();
    let mut mc: model_t = std::mem::zeroed();
    Mod_LoadAliasModel(&mut mc, bytes.as_ptr() as *mut c_void);
    let total_c = mq_cache_last_size() as usize;
    let blob_c = std::slice::from_raw_parts(mc.cache.data as *const u8, total_c).to_vec();

    mq_hunk_reset();
    let mut mr: model_t = std::mem::zeroed();
    quakecore::model::load_alias_model(&mut mr, bytes);
    let total_r = mq_cache_last_size() as usize;
    let blob_r = std::slice::from_raw_parts(mr.cache.data as *const u8, total_r);

    assert_eq!(total_c, total_r, "cache blob size differs");
    assert!(blob_c == blob_r, "alias cache blob bytes differ");
    assert_eq!(mc.type_, mr.type_, "model.type");
    assert_eq!(mc.synctype, mr.synctype, "model.synctype");
    assert_eq!(mc.numframes, mr.numframes, "model.numframes");
    assert_eq!(mc.flags, mr.flags, "model.flags");
    assert_eq!(mc.mins, mr.mins, "model.mins");
    assert_eq!(mc.maxs, mr.maxs, "model.maxs");
}

unsafe fn check_brush(bytes: &[u8]) {
    com_filesize = bytes.len() as i32;

    mq_hunk_reset();
    mq_modpool_reset();
    let mut mc: model_t = std::mem::zeroed();
    loadmodel = &mut mc; // C lump loaders write through the global
    Mod_LoadBrushModel(&mut mc, bytes.as_ptr() as *mut c_void);
    let hunk_c = hunk_snapshot();
    let mbytes_c = model_bytes(&mc).to_vec();

    mq_hunk_reset();
    mq_modpool_reset();
    let mut mr: model_t = std::mem::zeroed();
    quakecore::model::load_brush_model(&mut mr, bytes);
    let hunk_r = hunk_snapshot();

    assert_eq!(hunk_c.len(), hunk_r.len(), "brush Hunk size differs");
    assert!(hunk_c == hunk_r, "brush Hunk bytes differ");
    assert!(mbytes_c == model_bytes(&mr), "brush model_t differs");
}

#[test]
fn brush_loader_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let path = pak0_path();
    let pak = match std::fs::read(&path) {
        Ok(d) => d,
        Err(_) => {
            eprintln!("skipping: {} not present", path.display());
            return;
        }
    };
    let mut tested = 0;
    // brush-model entities (single submodel) first, then full maps
    let mut names = pak_list_ext(&pak, ".bsp");
    names.sort();
    for name in names {
        if let Some(bytes) = pak_extract(&pak, &name) {
            unsafe { check_brush(&bytes) };
            tested += 1;
        }
    }
    assert!(tested > 0, "no .bsp fixtures found in pak0");
    eprintln!("brush_loader_parity: {tested} brush models bit-exact");
}

#[test]
fn alias_loader_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let path = pak0_path();
    let pak = match std::fs::read(&path) {
        Ok(d) => d,
        Err(_) => {
            eprintln!("skipping: {} not present", path.display());
            return;
        }
    };

    let mut tested = 0;
    for name in pak_list_ext(&pak, ".mdl") {
        if let Some(bytes) = pak_extract(&pak, &name) {
            unsafe { check_alias(&bytes) };
            tested += 1;
        }
    }
    assert!(tested > 0, "no .mdl fixtures found in pak0");
    eprintln!("alias_loader_parity: {tested} alias models bit-exact");
}
