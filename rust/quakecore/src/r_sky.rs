//! Port of the LIVE remainder of r_sky.c — fourth slice of the render
//! front-end port (RASTERIZER_FRONTEND_DECISION.md Option A).
//!
//! What was live (ported here, parity-tested via cref/r_sky_ref.c):
//!   - R_InitSky: at level load (model.rs's Mod_LoadTextures) splits the
//!     256x128 sky texture into the opaque bottom layer + mask and the
//!     top overlay packed into newsky's right half.
//!   - R_SetSkyFrame: every frame from R_SetupFrame (r_misc.c) — the sky
//!     scroll phase (skytime/skyspeed) from cl.time.
//!
//! What was dead (deleted with the file, NOT ported — PLAN.md blesses
//! dropping vestigial software-raster residue):
//!   - R_MakeSky, R_GenSkyTile, R_GenSkyTile16: the software sky compositors.
//!     Their only callers were the deleted D_*/surf rasterizer; the Metal path
//!     tracer renders sky procedurally in rt_shader (vid_metal.cpp).
//!   - r_skysource / r_skymade / r_skydirect: handshake state between the
//!     compositors and the deleted span drawers; no compiled reader remains.
//!
//! The layer buffers and scroll phase stay module-private: no compiled C
//! reads the old externs (newsky/bottomsky/bottommask/skyspeed/skytime), but
//! the data is kept Rust-side for a future RT/atlas sky consumer.
//!
//! Float discipline: R_SetSkyFrame's skytime keeps C's mixed double/float
//! shape exactly (double divide, int truncation, float multiply, double
//! subtract, float store).
#![allow(non_snake_case, non_upper_case_globals)]

use core::ffi::c_int;
use core::ptr::addr_of_mut;

/// d_iface.h: SKYSIZE = 1 << SKYSHIFT
pub const SKYSIZE: c_int = 1 << 7;

/// A sky texture is 256*128, with the right side being a masked overlay.
pub const SKY_SRC_BYTES: usize = 128 * 256;
/// newsky packs 128 bytes of composited sky + 131 bytes of top overlay per
/// 256-byte scan (the old low-level drawers needed 256-byte scan widths).
pub const NEWSKY_BYTES: usize = 128 * 256;
/// bottomsky/bottommask carry 131 columns per scan for unaligned overreads.
pub const BOTTOMSKY_BYTES: usize = 128 * 131;

/// R_InitSky core: split the 256x128 sky texture at `src` into the top
/// overlay (right half of `newsky`) and the wrapped opaque bottom layer +
/// transparency mask (`bottomsky`/`bottommask`).
///
/// # Safety
/// `src` must point to at least [`SKY_SRC_BYTES`] readable bytes; `newsky` to
/// [`NEWSKY_BYTES`] and `bottomsky`/`bottommask` to [`BOTTOMSKY_BYTES`]
/// writable bytes each.
pub unsafe fn init_sky(src: *const u8, newsky: *mut u8, bottomsky: *mut u8, bottommask: *mut u8) {
    for i in 0..128usize {
        for j in 0..128usize {
            *newsky.add(i * 256 + j + 128) = *src.add(i * 256 + j + 128);
        }
    }

    for i in 0..128usize {
        for j in 0..131usize {
            if *src.add(i * 256 + (j & 0x7F)) != 0 {
                *bottomsky.add(i * 131 + j) = *src.add(i * 256 + (j & 0x7F));
                *bottommask.add(i * 131 + j) = 0;
            } else {
                *bottomsky.add(i * 131 + j) = 0;
                *bottommask.add(i * 131 + j) = 0xff;
            }
        }
    }
}

/// R_SetSkyFrame core: derive the sky scroll state from cl.time. Returns
/// (skyspeed, skyspeed2, skytime). The speeds are the int inputs stored to
/// float; skytime wraps cl.time into the combined scroll period.
pub fn set_sky_frame(cltime: f64, iskyspeed: c_int, iskyspeed2: c_int) -> (f32, f32, f32) {
    let skyspeed = iskyspeed as f32;
    let skyspeed2 = iskyspeed2 as f32;

    let g = crate::math::GreatestCommonDivisor(iskyspeed, iskyspeed2);
    let s1 = iskyspeed / g;
    let s2 = iskyspeed2 / g;
    // C: `float temp = SKYSIZE * s1 * s2` — int multiply chain, float store
    let temp = (SKYSIZE * s1 * s2) as f32;

    // C: `skytime = cl.time - ((int)(cl.time / temp) * temp)` — double
    // divide, int truncation, int->float multiply, double subtract, float
    // store
    let skytime = (cltime - (((cltime / temp as f64) as c_int) as f32 * temp) as f64) as f32;

    (skyspeed, skyspeed2, skytime)
}

// ---------------------------------------------------------------------------
// Engine entry points. iskyspeed/iskyspeed2 were file-scope ints (8/2) that
// nothing ever wrote, so they are constants here. r_skymade kept its
// "stale" reset for fidelity even though its reader (R_MakeSky) is gone.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::{client_state_t, texture_t};

    const ISKYSPEED: c_int = 8;
    const ISKYSPEED2: c_int = 2;

    static mut newsky: [u8; NEWSKY_BYTES] = [0; NEWSKY_BYTES];
    static mut bottomsky: [u8; BOTTOMSKY_BYTES] = [0; BOTTOMSKY_BYTES];
    static mut bottommask: [u8; BOTTOMSKY_BYTES] = [0; BOTTOMSKY_BYTES];

    static mut skyspeed: f32 = 0.0;
    static mut skyspeed2: f32 = 0.0;
    static mut skytime: f32 = 0.0;
    static mut r_skymade: c_int = 0;

    extern "C" {
        static cl: client_state_t;
    }

    /// A sky texture is 256*128, with the right side being a masked overlay.
    #[no_mangle]
    pub unsafe extern "C" fn R_InitSky(mt: *mut texture_t) {
        let src = (mt as *const u8).add((*mt).offsets[0] as usize);
        init_sky(
            src,
            addr_of_mut!(newsky) as *mut _,
            addr_of_mut!(bottomsky) as *mut _,
            addr_of_mut!(bottommask) as *mut _,
        );
        // C also set `r_skysource = newsky` here; the only readers were the
        // deleted software compositors, so the alias died with them.
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_SetSkyFrame() {
        let (s, s2, t) = set_sky_frame(cl.time, ISKYSPEED, ISKYSPEED2);
        skyspeed = s;
        skyspeed2 = s2;
        skytime = t;
        r_skymade = 0;
    }
}
