//! Port of r_sprite.c — sprite frame selection (single frames and timed frame
//! groups) and the five-type billboard orientation math. Third slice of the
//! render front-end port (RASTERIZER_FRONTEND_DECISION.md Option A), done
//! parity-first: the cores below take their inputs explicitly (no globals) so
//! rust/difftest can drive the frozen C (cref/r_sprite_ref.c) and this code
//! over synthetic sprite models and fuzzed view states, comparing bit-for-bit.
//!
//! In this engine the software rasterizer is gone: R_DrawSprite no longer
//! spans into the framebuffer, it stages the sprite's world-space quad for the
//! Metal textured-quad pass (MQ_AddSprite, src/macos/mq_sprites.c), which owns
//! projection, depth test against the path tracer, alpha keying, and palette
//! lookup. The engine wrapper keeps exactly that staging.
//!
//! Float discipline: every f32 expression keeps C's evaluation shape under
//! -ffp-contract=off (no fused ops, same order); double-promoted comparisons
//! (the cos-1-degree guards) and float-from-double stores are explicit.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{msprite_t, mspriteframe_t, mspritegroup_t, spriteframetype_t_SPR_SINGLE};
use crate::math::{AngleVectors, VectorNormalize};
use core::ffi::c_int;
use core::ptr::{addr_of, addr_of_mut};

// The same libm the C engine links (see math.rs).
extern "C" {
    fn sin(x: f64) -> f64;
    fn cos(x: f64) -> f64;
}

/// matches quakedef.h's M_PI
const M_PI: f64 = 3.14159265358979323846;
const ROLL: usize = 2;

// sprite orientation types (spritegn.h)
pub const SPR_VP_PARALLEL_UPRIGHT: c_int = 0;
pub const SPR_FACING_UPRIGHT: c_int = 1;
pub const SPR_VP_PARALLEL: c_int = 2;
pub const SPR_ORIENTED: c_int = 3;
pub const SPR_VP_PARALLEL_ORIENTED: c_int = 4;

/// DotProduct macro: left-associative sum of products.
#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// R_GetSpriteframe core: select the mspriteframe for `frame` at time
/// `cl.time + syncbase`, walking a group's interval table for SPR_GROUP
/// entries. An out-of-range frame clamps to 0 (the Con_Printf diagnostic for
/// that case lives in the engine wrapper, which owns the console).
///
/// C stored `cl.time + currententity->syncbase` into a float, so the f64 sum
/// is truncated here the same way.
///
/// # Safety
/// `psprite` must point to a loaded msprite_t whose framedescs reference valid
/// frames/groups; group interval values are positive (Mod_LoadSpriteGroup
/// guarantees this), so the interval division cannot be by zero.
pub unsafe fn get_spriteframe(
    psprite: *const msprite_t,
    frame: c_int,
    cltime: f64,
    syncbase: f32,
) -> *mut mspriteframe_t {
    let mut frame = frame;
    if frame >= (*psprite).numframes || frame < 0 {
        frame = 0;
    }

    let desc = (core::ptr::addr_of!((*psprite).frames) as *const crate::ffi::mspriteframedesc_t)
        .add(frame as usize);

    if (*desc).type_ == spriteframetype_t_SPR_SINGLE {
        (*desc).frameptr
    } else {
        let pspritegroup = (*desc).frameptr as *const mspritegroup_t;
        let pintervals = (*pspritegroup).intervals;
        let numframes = (*pspritegroup).numframes;
        let fullinterval = *pintervals.add((numframes - 1) as usize);

        let time = (cltime + syncbase as f64) as f32;

        // when loading in Mod_LoadSpriteGroup, we guaranteed all interval
        // values are positive, so we don't have to worry about division by 0
        let targettime = time - ((time / fullinterval) as c_int) as f32 * fullinterval;

        let mut i = 0usize;
        while i < (numframes - 1) as usize {
            if *pintervals.add(i) > targettime {
                break;
            }
            i += 1;
        }

        let frames =
            core::ptr::addr_of!((*pspritegroup).frames) as *const *mut mspriteframe_t;
        *frames.add(i)
    }
}

/// Outcome of the R_DrawSprite orientation block.
pub enum SpriteAxes {
    /// The sprite poster's worldspace axes: (vup, vright, vpn).
    Draw([f32; 3], [f32; 3], [f32; 3]),
    /// View within 1 degree of straight up/down for an upright type — the
    /// cross product degenerates, so the sprite is not drawn this frame.
    Skip,
    /// Unknown sprite type — the engine wrapper Sys_Errors with C's message.
    BadType,
}

/// The R_DrawSprite orientation block, lifted to parameters: compute the
/// sprite's worldspace axes (r_spritedesc.vup/vright/vpn) from the sprite
/// type, the entity angles, the entity-relative view origin (`modelorg`), and
/// the view axes (`vpn`/`vright`/`vup`).
pub fn sprite_axes(
    stype: c_int,
    ent_angles: &[f32; 3],
    modelorg: &[f32; 3],
    vpn: &[f32; 3],
    vright: &[f32; 3],
    vup: &[f32; 3],
) -> SpriteAxes {
    if stype == SPR_FACING_UPRIGHT {
        // generate the sprite's axes, with vup straight up in worldspace, and
        // vright perpendicular to modelorg. Don't draw if the view direction
        // is within 1 degree of straight up/down (degenerate cross product).
        let mut tvec = [-modelorg[0], -modelorg[1], -modelorg[2]];
        VectorNormalize(&mut tvec);
        let dot = tvec[2]; // same as DotProduct(tvec, s_vup): s_vup is 0,0,1
                           // C compares the float against double literals
        if dot as f64 > 0.999848 || (dot as f64) < -0.999848 {
            // cos(1 degree) = 0.999848
            return SpriteAxes::Skip;
        }
        let s_vup = [0.0, 0.0, 1.0];
        // CrossProduct(s_vup, -modelorg, s_vright)
        let mut s_vright = [tvec[1], -tvec[0], 0.0];
        VectorNormalize(&mut s_vright);
        // CrossProduct(s_vright, s_vup, s_vpn)
        let s_vpn = [-s_vright[1], s_vright[0], 0.0];
        SpriteAxes::Draw(s_vup, s_vright, s_vpn)
    } else if stype == SPR_VP_PARALLEL {
        // axes completely parallel to the viewplane — no problem situations
        SpriteAxes::Draw(*vup, *vright, *vpn)
    } else if stype == SPR_VP_PARALLEL_UPRIGHT {
        // vup straight up in worldspace, vright parallel to the viewplane;
        // same 1-degree degenerate guard as SPR_FACING_UPRIGHT
        let dot = vpn[2]; // same as DotProduct(vpn, s_vup): s_vup is 0,0,1
        if dot as f64 > 0.999848 || (dot as f64) < -0.999848 {
            // cos(1 degree) = 0.999848
            return SpriteAxes::Skip;
        }
        let s_vup = [0.0, 0.0, 1.0];
        // CrossProduct(s_vup, vpn, s_vright)
        let mut s_vright = [vpn[1], -vpn[0], 0.0];
        VectorNormalize(&mut s_vright);
        // CrossProduct(s_vright, s_vup, s_vpn)
        let s_vpn = [-s_vright[1], s_vright[0], 0.0];
        SpriteAxes::Draw(s_vup, s_vright, s_vpn)
    } else if stype == SPR_ORIENTED {
        // axes according to the sprite's world orientation
        let mut s_vpn = [0.0f32; 3];
        let mut s_vright = [0.0f32; 3];
        let mut s_vup = [0.0f32; 3];
        AngleVectors(ent_angles, &mut s_vpn, &mut s_vright, &mut s_vup);
        SpriteAxes::Draw(s_vup, s_vright, s_vpn)
    } else if stype == SPR_VP_PARALLEL_ORIENTED {
        // parallel to the viewplane, but rotated in that plane around the
        // center by the entity's roll angle: vpn stays, vright/vup rotate.
        // C: `angle = angles[ROLL] * (M_PI*2 / 360)` — double math, float store
        let angle = (ent_angles[ROLL] as f64 * (M_PI * 2.0 / 360.0)) as f32;
        let sr = unsafe { sin(angle as f64) } as f32;
        let cr = unsafe { cos(angle as f64) } as f32;

        let mut s_vpn = [0.0f32; 3];
        let mut s_vright = [0.0f32; 3];
        let mut s_vup = [0.0f32; 3];
        for i in 0..3 {
            s_vpn[i] = vpn[i];
            s_vright[i] = vright[i] * cr + vup[i] * sr;
            s_vup[i] = vright[i] * -sr + vup[i] * cr;
        }
        SpriteAxes::Draw(s_vup, s_vright, s_vpn)
    } else {
        SpriteAxes::BadType
    }
}

/// R_RotateSprite core: shift the entity origin back along the sprite's view
/// normal by `beamlength` (and the entity-relative view origin forward).
pub fn rotate_sprite(
    beamlength: f32,
    desc_vpn: &[f32; 3],
    r_entorigin: &mut [f32; 3],
    modelorg: &mut [f32; 3],
) {
    if beamlength == 0.0 {
        return;
    }

    // VectorScale(desc_vpn, -beamlength, vec)
    let vec = [
        desc_vpn[0] * -beamlength,
        desc_vpn[1] * -beamlength,
        desc_vpn[2] * -beamlength,
    ];
    // VectorAdd(r_entorigin, vec, r_entorigin)
    r_entorigin[0] = r_entorigin[0] + vec[0];
    r_entorigin[1] = r_entorigin[1] + vec[1];
    r_entorigin[2] = r_entorigin[2] + vec[2];
    // VectorSubtract(modelorg, vec, modelorg)
    modelorg[0] = modelorg[0] - vec[0];
    modelorg[1] = modelorg[1] - vec[1];
    modelorg[2] = modelorg[2] - vec[2];
}

/// R_SetupAndDrawSprite core: backface-cull, then build the sprite poster's
/// four worldspace corners from the frame extents. Returns None when culled.
/// Corner order MUST match the UV assignment in vid_metal.cpp's sprite pass:
/// [0] down+left (UV 0,1), [1] up+left (UV 0,0), [2] up+right (UV 1,0),
/// [3] down+right (UV 1,1). `frame_up`/`frame_left` are the positive top/left
/// offsets and `frame_down`/`frame_right` the (typically negative) bottom/
/// right offsets.
#[allow(clippy::too_many_arguments)]
pub fn sprite_quad(
    desc_vup: &[f32; 3],
    desc_vright: &[f32; 3],
    desc_vpn: &[f32; 3],
    frame_up: f32,
    frame_down: f32,
    frame_left: f32,
    frame_right: f32,
    r_entorigin: &[f32; 3],
    modelorg: &[f32; 3],
) -> Option<[[f32; 3]; 4]> {
    let dot = dot(desc_vpn, modelorg);

    // backface cull
    if dot >= 0.0 {
        return None;
    }

    // build the sprite poster in worldspace
    let right = [
        desc_vright[0] * frame_right,
        desc_vright[1] * frame_right,
        desc_vright[2] * frame_right,
    ];
    let up = [
        desc_vup[0] * frame_up,
        desc_vup[1] * frame_up,
        desc_vup[2] * frame_up,
    ];
    let left = [
        desc_vright[0] * frame_left,
        desc_vright[1] * frame_left,
        desc_vright[2] * frame_left,
    ];
    let down = [
        desc_vup[0] * frame_down,
        desc_vup[1] * frame_down,
        desc_vup[2] * frame_down,
    ];

    let mut corner = [[0.0f32; 3]; 4];
    for k in 0..3 {
        corner[0][k] = r_entorigin[k] + down[k] + left[k]; // bottom-left
        corner[1][k] = r_entorigin[k] + up[k] + left[k]; // top-left
        corner[2][k] = r_entorigin[k] + up[k] + right[k]; // top-right
        corner[3][k] = r_entorigin[k] + down[k] + right[k]; // bottom-right
    }
    Some(corner)
}

// ---------------------------------------------------------------------------
// Engine entry point: R_DrawSprite over the same globals r_sprite.c read
// (currententity/modelorg/r_entorigin from r_main.c, the view axes, cl.time),
// staging the surviving quad to the Metal sprite bridge. r_spritedesc died
// with the file: it was only ever scratch state between these stages and no
// other compiled code reads it, so the axes/frame flow through locals now.
// R_GetSpriteframe / R_RotateSprite / R_SetupAndDrawSprite had no callers
// outside this file, so only R_DrawSprite keeps its C linkage.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::{client_state_t, entity_t};
    use core::ffi::{c_char, c_void};

    extern "C" {
        static mut cl: client_state_t;
        static mut currententity: *mut entity_t; // r_main.c
        static mut modelorg: [f32; 3]; // r_main.c
        static mut r_entorigin: [f32; 3]; // r_main.c
        static vpn: [f32; 3]; // r_main.c
        static vright: [f32; 3]; // r_main.c
        static vup: [f32; 3]; // r_main.c
        fn Con_Printf(fmt: *const c_char, ...);
        fn Sys_Error(fmt: *const c_char, ...);
        // src/macos/mq_sprites.c — CPU->GPU bridge for the Metal sprite pass
        fn MQ_AddSprite(
            corner: *const [f32; 3],
            frame: *const c_void,
            pixels: *const u8,
            width: c_int,
            height: c_int,
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_DrawSprite() {
        let ent = currententity;
        let psprite = (*(*ent).model).cache.data as *const msprite_t;

        // R_GetSpriteframe's bad-frame diagnostic (the core clamps to 0)
        let frame = (*ent).frame;
        if frame >= (*psprite).numframes || frame < 0 {
            Con_Printf(
                b"R_DrawSprite: no such frame %d\n\0".as_ptr() as *const c_char,
                frame,
            );
        }
        let pspriteframe = get_spriteframe(psprite, frame, cl.time, (*ent).syncbase);

        let (desc_vup, desc_vright, desc_vpn) = match sprite_axes(
            (*psprite).type_,
            &(*ent).angles,
            &*addr_of!(modelorg),
            &vpn,
            &vright,
            &vup,
        ) {
            SpriteAxes::Draw(u, r, p) => (u, r, p),
            SpriteAxes::Skip => return,
            SpriteAxes::BadType => {
                Sys_Error(
                    b"R_DrawSprite: Bad sprite type %d\0".as_ptr() as *const c_char,
                    (*psprite).type_,
                );
                return;
            }
        };

        rotate_sprite(
            (*psprite).beamlength,
            &desc_vpn,
            &mut *addr_of_mut!(r_entorigin),
            &mut *addr_of_mut!(modelorg),
        );

        // Stage the world-space quad for the Metal textured-quad pass
        // (depth-tested against the path tracer's depth). The Metal pass owns
        // projection, the alpha key (index 255 -> discard), and palette
        // lookup, so we just hand it the four corners + the indexed texels.
        if let Some(corner) = sprite_quad(
            &desc_vup,
            &desc_vright,
            &desc_vpn,
            (*pspriteframe).up,
            (*pspriteframe).down,
            (*pspriteframe).left,
            (*pspriteframe).right,
            &*addr_of!(r_entorigin),
            &*addr_of!(modelorg),
        ) {
            MQ_AddSprite(
                corner.as_ptr(),
                pspriteframe as *const c_void,
                core::ptr::addr_of!((*pspriteframe).pixels) as *const u8,
                (*pspriteframe).width,
                (*pspriteframe).height,
            );
        }
    }
}
