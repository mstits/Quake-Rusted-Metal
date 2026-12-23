//! Port of r_light.c — light-style animation, dynamic-light BSP marking, and
//! the lightmap point sampler. The first slice of the 7-file render front-end
//! (RASTERIZER_FRONTEND_DECISION.md Option A), ported parity-first: the cores
//! below take their inputs explicitly (no globals) so rust/difftest can drive
//! the frozen C (cref/r_light_ref.c) and this code over synthetic lightmapped
//! BSP trees and compare bit-for-bit. The engine entry points are thin
//! `#[no_mangle]` wrappers over the cores, reading the same globals the C did.
//!
//! Float discipline: every f32 expression keeps C's evaluation shape under
//! -ffp-contract=off (no fused ops, same order), and C's int-from-float
//! assignments are explicit truncating casts here.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{dlight_t, lightstyle_t, mnode_t, msurface_t};
use core::ffi::{c_int, c_uint};
use core::ptr::{addr_of, addr_of_mut};

pub const MAX_LIGHTSTYLES: usize = 64;
pub const MAX_DLIGHTS: usize = 64;
const SURF_DRAWTILED: c_int = 0x20;
const MAXLIGHTMAPS: usize = 4;

#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// DotProduct of a point against the xyz of a texinfo vecs row ([s/t][4]).
#[inline]
fn dot_vecs(a: &[f32; 3], v: &[f32; 4]) -> f32 {
    a[0] * v[0] + a[1] * v[1] + a[2] * v[2]
}

/// R_AnimateLight core: map the lightstyle strings ('a' dark .. 'z' double
/// bright, 22 units per step) to the current 8.8 style values. `styles` is
/// the cl_lightstyle array (MAX_LIGHTSTYLES entries), `stylevalue` the
/// d_lightstylevalue output array.
///
/// # Safety
/// `styles` must point to MAX_LIGHTSTYLES lightstyle_t and `stylevalue` to
/// MAX_LIGHTSTYLES writable c_int.
pub unsafe fn animate_light(cl_time: f64, styles: *const lightstyle_t, stylevalue: *mut c_int) {
    let i = (cl_time * 10.0) as c_int;
    for j in 0..MAX_LIGHTSTYLES {
        let style = &*styles.add(j);
        if style.length == 0 {
            *stylevalue.add(j) = 256;
            continue;
        }
        let k = i % style.length;
        // C: `k = map[k] - 'a'` on (signed) char — preserve the signedness
        let k = style.map[k as usize] as c_int - 'a' as c_int;
        *stylevalue.add(j) = k * 22;
    }
}

/// R_MarkLights core: descend the node tree, mark every surface on nodes the
/// light's radius spans with this light's bit. `surfaces` is the worldmodel
/// surface array base (C read it through cl.worldmodel).
///
/// # Safety
/// `node` must root a finite tree whose firstsurface/numsurfaces ranges lie
/// inside `surfaces`; leaves are flagged by negative `contents`.
pub unsafe fn mark_lights(
    light: *const dlight_t,
    bit: c_int,
    node: *mut mnode_t,
    surfaces: *mut msurface_t,
    dlightframecount: c_int,
) {
    if (*node).contents < 0 {
        return;
    }

    let splitplane = (*node).plane;
    let dist = dot(&(*light).origin, &(*splitplane).normal) - (*splitplane).dist;

    if dist > (*light).radius {
        mark_lights(light, bit, (*node).children[0], surfaces, dlightframecount);
        return;
    }
    if dist < -(*light).radius {
        mark_lights(light, bit, (*node).children[1], surfaces, dlightframecount);
        return;
    }

    // mark the polygons
    let mut surf = surfaces.add((*node).firstsurface as usize);
    for _ in 0..(*node).numsurfaces {
        if (*surf).dlightframe != dlightframecount {
            (*surf).dlightbits = 0;
            (*surf).dlightframe = dlightframecount;
        }
        (*surf).dlightbits |= bit;
        surf = surf.add(1);
    }

    mark_lights(light, bit, (*node).children[0], surfaces, dlightframecount);
    mark_lights(light, bit, (*node).children[1], surfaces, dlightframecount);
}

/// RecursiveLightPoint core: walk the ray down the BSP, and at the first
/// lightmapped surface the midpoint lands on, sum the styled lightmap
/// samples. Returns -1 for "hit nothing", otherwise the 8.8-descaled light
/// value. `stylevalue` is the d_lightstylevalue array (256 entries).
///
/// # Safety
/// Same tree/surface requirements as [`mark_lights`]; surfaces with non-null
/// `samples` must carry ((extents[0]>>4)+1)*((extents[1]>>4)+1) bytes per
/// live style layer.
pub unsafe fn recursive_light_point(
    node: *const mnode_t,
    start: &[f32; 3],
    end: &[f32; 3],
    surfaces: *const msurface_t,
    stylevalue: *const c_int,
) -> c_int {
    if (*node).contents < 0 {
        return -1; // didn't hit anything
    }

    // calculate mid point
    let plane = (*node).plane;
    let front = dot(start, &(*plane).normal) - (*plane).dist;
    let back = dot(end, &(*plane).normal) - (*plane).dist;
    let side = (front < 0.0) as usize;

    if ((back < 0.0) as usize) == side {
        return recursive_light_point((*node).children[side], start, end, surfaces, stylevalue);
    }

    let frac = front / (front - back);
    let mid = [
        start[0] + (end[0] - start[0]) * frac,
        start[1] + (end[1] - start[1]) * frac,
        start[2] + (end[2] - start[2]) * frac,
    ];

    // go down front side
    let r = recursive_light_point((*node).children[side], start, &mid, surfaces, stylevalue);
    if r >= 0 {
        return r; // hit something
    }

    if ((back < 0.0) as usize) == side {
        return -1; // didn't hit anything
    }

    // check for impact on this node
    let mut surf = surfaces.add((*node).firstsurface as usize);
    for _ in 0..(*node).numsurfaces {
        if (*surf).flags & SURF_DRAWTILED != 0 {
            surf = surf.add(1);
            continue; // no lightmaps
        }

        let tex = (*surf).texinfo;

        // C assigns the float dot products straight into ints — truncation
        let s = (dot_vecs(&mid, &(*tex).vecs[0]) + (*tex).vecs[0][3]) as c_int;
        let t = (dot_vecs(&mid, &(*tex).vecs[1]) + (*tex).vecs[1][3]) as c_int;

        if s < (*surf).texturemins[0] as c_int || t < (*surf).texturemins[1] as c_int {
            surf = surf.add(1);
            continue;
        }

        let mut ds = s - (*surf).texturemins[0] as c_int;
        let mut dt = t - (*surf).texturemins[1] as c_int;

        if ds > (*surf).extents[0] as c_int || dt > (*surf).extents[1] as c_int {
            surf = surf.add(1);
            continue;
        }

        if (*surf).samples.is_null() {
            return 0;
        }

        ds >>= 4;
        dt >>= 4;

        let mut lightmap = (*surf).samples;
        // C: `r += *lightmap * scale` with unsigned scale — the mixed
        // int/unsigned arithmetic wraps, mirrored here via u32
        let mut r: c_int = 0;
        lightmap = lightmap
            .offset((dt * (((*surf).extents[0] as c_int >> 4) + 1) + ds) as isize);

        let mut maps = 0;
        while maps < MAXLIGHTMAPS && (*surf).styles[maps] != 255 {
            let scale = *stylevalue.add((*surf).styles[maps] as usize) as c_uint;
            r = (r as u32).wrapping_add((*lightmap as u32).wrapping_mul(scale)) as c_int;
            lightmap = lightmap.offset(
                ((((*surf).extents[0] as c_int >> 4) + 1)
                    * (((*surf).extents[1] as c_int >> 4) + 1)) as isize,
            );
            maps += 1;
        }

        r >>= 8;

        return r;
    }

    // go down back side
    recursive_light_point((*node).children[side ^ 1], &mid, end, surfaces, stylevalue)
}

/// R_LightPoint core: sample the world light value under `p` (a straight-down
/// 2048-unit ray), clamped to the ambient floor. `has_lightdata` mirrors the
/// `!cl.worldmodel->lightdata` fullbright check.
///
/// # Safety
/// Same requirements as [`recursive_light_point`].
pub unsafe fn light_point(
    p: &[f32; 3],
    nodes: *const mnode_t,
    surfaces: *const msurface_t,
    stylevalue: *const c_int,
    has_lightdata: bool,
    ambientlight: c_int,
) -> c_int {
    if !has_lightdata {
        return 255;
    }

    let end = [p[0], p[1], p[2] - 2048.0];
    let mut r = recursive_light_point(nodes, p, &end, surfaces, stylevalue);

    if r == -1 {
        r = 0;
    }
    if r < ambientlight {
        r = ambientlight;
    }
    r
}

// ---------------------------------------------------------------------------
// Engine entry points: the C names, over the same globals r_light.c read.
// r_dlightframecount moves to Rust ownership with the file; d_lightstylevalue
// and r_framecount stay with r_main.c until that slice ports.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::{client_state_t, refdef_t};

    #[no_mangle]
    pub static mut r_dlightframecount: c_int = 0;

    extern "C" {
        static mut cl: client_state_t;
        static mut cl_lightstyle: [lightstyle_t; MAX_LIGHTSTYLES];
        static mut cl_dlights: [dlight_t; MAX_DLIGHTS];
        static mut d_lightstylevalue: [c_int; 256]; // r_main.c
        static r_framecount: c_int; // r_main.c
        static r_refdef: refdef_t; // r_main.c
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_AnimateLight() {
        animate_light(
            cl.time,
            addr_of!(cl_lightstyle) as *const _,
            addr_of_mut!(d_lightstylevalue) as *mut _,
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_MarkLights(light: *mut dlight_t, bit: c_int, node: *mut mnode_t) {
        mark_lights(light, bit, node, (*cl.worldmodel).surfaces, r_dlightframecount);
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_PushDlights() {
        // because the count hasn't advanced yet for this frame
        r_dlightframecount = r_framecount + 1;

        for i in 0..MAX_DLIGHTS {
            let l = &mut cl_dlights[i];
            if (l.die as f64) < cl.time || l.radius == 0.0 {
                continue;
            }
            R_MarkLights(l, 1 << i, (*cl.worldmodel).nodes);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_LightPoint(p: *const f32) -> c_int {
        light_point(
            &*(p as *const [f32; 3]),
            (*cl.worldmodel).nodes,
            (*cl.worldmodel).surfaces,
            addr_of!(d_lightstylevalue) as *const _,
            !(*cl.worldmodel).lightdata.is_null(),
            r_refdef.ambientlight,
        )
    }
}
