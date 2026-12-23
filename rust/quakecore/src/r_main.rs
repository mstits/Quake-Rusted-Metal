//! Port of r_main.c + r_misc.c — the final render front-end slice, closing
//! Option A (RASTERIZER_FRONTEND_DECISION.md). r_main owned the shared render
//! globals every earlier slice externed (r_refdef, vpn/vright/vup, r_origin,
//! r_framecount, d_lightstylevalue, r_viewleaf, currententity, r_notexture_mip);
//! they all move to `#[no_mangle]` Rust statics here, and vid_metal.cpp's
//! `extern` declarations now resolve against this module at link.
//!
//! Ported parity-first where the math is pure: `set_vrect`, `view_changed_core`
//! (the projection/scale/screen-edge computation), and `init_textures_core`
//! (the checkerboard fallback texture) are parametrized cores diffed against
//! cref/r_main_ref.c. The rest (R_SetupFrame / R_MarkLeaves / R_RenderView /
//! R_Init / R_NewMap) is frame-orchestration glue over already-proven pieces
//! (AngleVectors, Mod_PointInLeaf, R_AnimateLight, R_SetSkyFrame,
//! R_DrawParticles, R_DrawSprite) — verified by build + nm + verify-sim, with
//! r_capframe eyes-on as the visual gate.
//!
//! Deleted with the files, per the vestigial-residue convention (zero compiled
//! readers): R_InitTurb + sintable/intsintable, TransformVector,
//! R_TransformPlane, R_TransformFrustum, R_SetUpFrustumIndexes, the base_*
//! vector saves, and the software-raster frame counters (d_spanpixcount,
//! r_polycount, ...). view_clipplanes stays defined in d_stubs.c; nothing
//! reads the flag/plane state the deleted code wrote into it.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::vrect_t;
use core::ffi::c_int;
use core::ptr::addr_of;

const XCENTERING: f64 = 1.0 / 2.0;
const YCENTERING: f64 = 1.0 / 2.0;
const PLANE_ANYZ: u8 = 5;
const R_ALIASUVSCALE: f64 = 1.0;

// ---------------------------------------------------------------------------
// Pure cores (difftest-visible).
// ---------------------------------------------------------------------------

/// R_SetVrect core: compute the refresh rect from the full-screen rect, the
/// viewsize cvar, the sbar height, and the intermission/lcd_x state. C's
/// int-from-float assignments are explicit truncations here.
///
/// # Safety
/// `pvrectin`/`pvrect` must point to valid vrect_t.
pub unsafe fn set_vrect(
    pvrectin: *const vrect_t,
    pvrect: *mut vrect_t,
    mut lineadj: c_int,
    scr_viewsize: f32,
    intermission: bool,
    lcd_x_on: bool,
) {
    let mut size = if scr_viewsize > 100.0 { 100.0f32 } else { scr_viewsize };
    if intermission {
        size = 100.0;
        lineadj = 0;
    }
    size /= 100.0;

    let h = (*pvrectin).height - lineadj;

    (*pvrect).width = ((*pvrectin).width as f32 * size) as c_int;
    if (*pvrect).width < 96 {
        size = (96.0f64 / (*pvrectin).width as f64) as f32;
        (*pvrect).width = 96; // min for icons
    }
    (*pvrect).width &= !7;

    (*pvrect).height = ((*pvrectin).height as f32 * size) as c_int;
    if (*pvrect).height > (*pvrectin).height - lineadj {
        (*pvrect).height = (*pvrectin).height - lineadj;
    }
    (*pvrect).height &= !1;

    (*pvrect).x = ((*pvrectin).width - (*pvrect).width) / 2;
    (*pvrect).y = (h - (*pvrect).height) / 2;

    if lcd_x_on {
        (*pvrect).y >>= 1;
        (*pvrect).height >>= 1;
    }
}

/// Flat output layout of [`view_changed_core`]'s side products (everything
/// R_ViewChanged wrote to file-scope globals). Indices:
/// 0 xcenter · 1 ycenter · 2 xscale · 3 yscale · 4 xscaleinv · 5 yscaleinv ·
/// 6 xscaleshrink · 7 yscaleshrink · 8 aliasxscale · 9 aliasyscale ·
/// 10 aliasxcenter · 11 aliasycenter · 12 pixelAspect · 13 screenAspect ·
/// 14 verticalFieldOfView · 15 xOrigin · 16 yOrigin · 17 r_aliastransition ·
/// 18 r_resfudge · 19 fov_greater_than_90 (0/1) · 20..31 screenedge[0..3].normal
pub const VIEW_CHANGED_OUT: usize = 32;

/// R_ViewChanged core: recompute every projection/scale value from the new
/// vrect. Writes the refdef's vrect/fvrect/alias fields in place and the
/// former file-scope globals into `out` (see [`VIEW_CHANGED_OUT`]). The
/// screenedge normals are normalized through the same VectorNormalize the C
/// reference uses.
///
/// # Safety
/// `refdef` must point to a valid refdef_t, `out` to VIEW_CHANGED_OUT f32.
pub unsafe fn view_changed_core(
    refdef: *mut crate::ffi::refdef_t,
    pvrect: *const vrect_t,
    lineadj: c_int,
    aspect: f32,
    scr_viewsize: f32,
    intermission: bool,
    lcd_x_on: bool,
    scr_fov: f32,
    aliastransbase: f32,
    aliastransadj: f32,
    out: *mut f32,
) {
    extern "C" {
        fn VectorNormalize(v: *mut f32) -> f32;
    }
    let r = &mut *refdef;

    set_vrect(pvrect, &mut r.vrect, lineadj, scr_viewsize, intermission, lcd_x_on);

    r.horizontalFieldOfView = (2.0f64 * (((r.fov_x / 360.0) as f64) * core::f64::consts::PI).tan()) as f32;
    r.fvrectx = r.vrect.x as f32;
    r.fvrectx_adj = (r.vrect.x as f32 as f64 - 0.5) as f32;
    r.vrect_x_adj_shift20 = (r.vrect.x << 20) + (1 << 19) - 1;
    r.fvrecty = r.vrect.y as f32;
    r.fvrecty_adj = (r.vrect.y as f32 as f64 - 0.5) as f32;
    r.vrectright = r.vrect.x + r.vrect.width;
    r.vrectright_adj_shift20 = (r.vrectright << 20) + (1 << 19) - 1;
    r.fvrectright = r.vrectright as f32;
    r.fvrectright_adj = (r.vrectright as f32 as f64 - 0.5) as f32;
    r.vrectrightedge = (r.vrectright as f32 as f64 - 0.99) as f32;
    r.vrectbottom = r.vrect.y + r.vrect.height;
    r.fvrectbottom = r.vrectbottom as f32;
    r.fvrectbottom_adj = (r.vrectbottom as f32 as f64 - 0.5) as f32;

    r.aliasvrect.x = (r.vrect.x as f64 * R_ALIASUVSCALE) as c_int;
    r.aliasvrect.y = (r.vrect.y as f64 * R_ALIASUVSCALE) as c_int;
    r.aliasvrect.width = (r.vrect.width as f64 * R_ALIASUVSCALE) as c_int;
    r.aliasvrect.height = (r.vrect.height as f64 * R_ALIASUVSCALE) as c_int;
    r.aliasvrectright = r.aliasvrect.x + r.aliasvrect.width;
    r.aliasvrectbottom = r.aliasvrect.y + r.aliasvrect.height;

    let pixel_aspect = aspect;
    let x_origin = r.xOrigin;
    let y_origin = r.yOrigin;

    let screen_aspect = r.vrect.width as f32 * pixel_aspect / r.vrect.height as f32;
    let vertical_fov = r.horizontalFieldOfView / screen_aspect;

    let xcenter = (r.vrect.width as f32 as f64 * XCENTERING + r.vrect.x as f64 - 0.5) as f32;
    let aliasxcenter = (xcenter as f64 * R_ALIASUVSCALE) as f32;
    let ycenter = (r.vrect.height as f32 as f64 * YCENTERING + r.vrect.y as f64 - 0.5) as f32;
    let aliasycenter = (ycenter as f64 * R_ALIASUVSCALE) as f32;

    let xscale = r.vrect.width as f32 / r.horizontalFieldOfView;
    let aliasxscale = (xscale as f64 * R_ALIASUVSCALE) as f32;
    let xscaleinv = (1.0f64 / xscale as f64) as f32;
    let yscale = xscale * pixel_aspect;
    let aliasyscale = (yscale as f64 * R_ALIASUVSCALE) as f32;
    let yscaleinv = (1.0f64 / yscale as f64) as f32;
    let xscaleshrink = (r.vrect.width - 6) as f32 / r.horizontalFieldOfView;
    let yscaleshrink = xscaleshrink * pixel_aspect;

    // The four screen edge clip plane normals (left/right/top/bottom).
    // Promotion care: edges 0/2 multiply two floats BEFORE the double
    // divide (xOrigin*hFOV is an f32 product in C), while edges 1/3 are
    // all-double because their (1.0 - origin) promotes first.
    let mut edges = [[0f32; 3]; 4];
    edges[0][0] = (-1.0f64 / ((x_origin * r.horizontalFieldOfView) as f64)) as f32;
    edges[0][1] = 0.0;
    edges[0][2] = 1.0;
    edges[1][0] = (1.0f64 / ((1.0 - x_origin as f64) * r.horizontalFieldOfView as f64)) as f32;
    edges[1][1] = 0.0;
    edges[1][2] = 1.0;
    edges[2][0] = 0.0;
    edges[2][1] = (-1.0f64 / ((y_origin * vertical_fov) as f64)) as f32;
    edges[2][2] = 1.0;
    edges[3][0] = 0.0;
    edges[3][1] = (1.0f64 / ((1.0 - y_origin as f64) * vertical_fov as f64)) as f32;
    edges[3][2] = 1.0;
    let _ = PLANE_ANYZ; // type tag kept for documentation; no live reader
    for e in edges.iter_mut() {
        VectorNormalize(e.as_mut_ptr());
    }

    // C's res_scale is a float local: the double expression narrows BEFORE
    // the f32 multiplies below — keeping it f64 here is a 1-ULP divergence
    // (caught by view_changed_parity on its first round).
    let res_scale = (((r.vrect.width * r.vrect.height) as f64 / (320.0 * 152.0)).sqrt()
        * (2.0f64 / r.horizontalFieldOfView as f64)) as f32;
    let r_aliastransition = aliastransbase * res_scale;
    let r_resfudge = aliastransadj * res_scale;

    let fov_gt_90 = scr_fov > 90.0;

    let o = core::slice::from_raw_parts_mut(out, VIEW_CHANGED_OUT);
    o[0] = xcenter;
    o[1] = ycenter;
    o[2] = xscale;
    o[3] = yscale;
    o[4] = xscaleinv;
    o[5] = yscaleinv;
    o[6] = xscaleshrink;
    o[7] = yscaleshrink;
    o[8] = aliasxscale;
    o[9] = aliasyscale;
    o[10] = aliasxcenter;
    o[11] = aliasycenter;
    o[12] = pixel_aspect;
    o[13] = screen_aspect;
    o[14] = vertical_fov;
    o[15] = x_origin;
    o[16] = y_origin;
    o[17] = r_aliastransition;
    o[18] = r_resfudge;
    o[19] = if fov_gt_90 { 1.0 } else { 0.0 };
    for i in 0..4 {
        for j in 0..3 {
            o[20 + i * 3 + j] = edges[i][j];
        }
    }
}

/// R_InitTextures core: build the 16x16 checkerboard fallback texture
/// (texture_t header + 4 mip levels) into a caller-provided buffer of
/// `size_of::<texture_t>() + 16*16 + 8*8 + 4*4 + 2*2` zeroed bytes.
///
/// # Safety
/// `dest` must point to a zeroed buffer of at least NOTEXTURE_SIZE bytes.
pub const NOTEXTURE_SIZE: usize =
    core::mem::size_of::<crate::ffi::texture_t>() + 16 * 16 + 8 * 8 + 4 * 4 + 2 * 2;

pub unsafe fn init_textures_core(dest: *mut u8) {
    let tex = dest as *mut crate::ffi::texture_t;
    (*tex).width = 16;
    (*tex).height = 16;
    (*tex).offsets[0] = core::mem::size_of::<crate::ffi::texture_t>() as u32;
    (*tex).offsets[1] = (*tex).offsets[0] + 16 * 16;
    (*tex).offsets[2] = (*tex).offsets[1] + 8 * 8;
    (*tex).offsets[3] = (*tex).offsets[2] + 4 * 4;

    for m in 0..4 {
        let mut p = dest.add((*tex).offsets[m] as usize);
        let dim = 16 >> m;
        let half = 8 >> m;
        for y in 0..dim {
            for x in 0..dim {
                *p = if ((y < half) as c_int ^ (x < half) as c_int) != 0 { 0 } else { 0xff };
                p = p.add(1);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Engine entry points + the Rust-owned render globals.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::{
        client_state_t, client_static_t, entity_t, mleaf_t, model_t, refdef_t, server_t,
        texture_t, viddef_t,
    };
    use core::ffi::{c_char, c_uint, c_void};
    use core::ptr::{addr_of_mut, null_mut};

    // --- the shared render globals, formerly r_main.c, now Rust-owned ---
    #[no_mangle]
    pub static mut r_refdef: refdef_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
    #[no_mangle]
    pub static mut vpn: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut vright: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut vup: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut r_origin: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut modelorg: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut r_entorigin: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut currententity: *mut entity_t = null_mut();
    #[no_mangle]
    pub static mut r_viewleaf: *mut mleaf_t = null_mut();
    #[no_mangle]
    pub static mut r_oldviewleaf: *mut mleaf_t = null_mut();
    // so frame counts initialized to 0 don't match
    #[no_mangle]
    pub static mut r_framecount: c_int = 1;
    #[no_mangle]
    pub static mut r_visframecount: c_int = 0;
    #[no_mangle]
    pub static mut d_lightstylevalue: [c_int; 256] = [0; 256];
    #[no_mangle]
    pub static mut r_notexture_mip: *mut texture_t = null_mut();
    // r_part.rs scales the particle billboard axes by these (the one live
    // consumer of R_ViewChanged's former file-scope outputs).
    #[no_mangle]
    pub static mut xscaleshrink: f32 = 0.0;
    #[no_mangle]
    pub static mut yscaleshrink: f32 = 0.0;
    // draw.rs branches on the 8-vs-16-bit pixel size; always 1 here.
    #[no_mangle]
    pub static r_pixbytes: c_int = 1;

    static mut R_DOWARP: bool = false;
    static mut R_DOWARPOLD: bool = false;
    static mut R_VIEWCHANGED: bool = false;
    static mut R_STACK_START: usize = 0;
    static mut VIEW_CHANGED_SCRATCH: [f32; VIEW_CHANGED_OUT] = [0.0; VIEW_CHANGED_OUT];

    #[repr(C)]
    struct CvarT {
        name: *const c_char,
        string: *const c_char,
        archive: c_int,
        server: c_int,
        value: f32,
        next: *mut CvarT,
    }
    unsafe impl Sync for CvarT {}
    macro_rules! cvar {
        ($n:ident, $cn:literal, $s:literal) => {
            #[no_mangle]
            static mut $n: CvarT = CvarT {
                name: $cn.as_ptr(),
                string: $s.as_ptr(),
                archive: 0,
                server: 0,
                value: 0.0,
                next: core::ptr::null_mut(),
            };
        };
    }
    cvar!(r_draworder, c"r_draworder", c"0");
    cvar!(r_speeds, c"r_speeds", c"0");
    cvar!(r_timegraph, c"r_timegraph", c"0");
    cvar!(r_graphheight, c"r_graphheight", c"10");
    cvar!(r_clearcolor, c"r_clearcolor", c"2");
    cvar!(r_waterwarp, c"r_waterwarp", c"1");
    cvar!(r_fullbright, c"r_fullbright", c"0");
    cvar!(r_drawentities, c"r_drawentities", c"1");
    cvar!(r_drawviewmodel, c"r_drawviewmodel", c"1");
    cvar!(r_aliasstats, c"r_polymodelstats", c"0");
    cvar!(r_dspeeds, c"r_dspeeds", c"0");
    cvar!(r_drawflat, c"r_drawflat", c"0");
    cvar!(r_ambient, c"r_ambient", c"0");
    cvar!(r_reportsurfout, c"r_reportsurfout", c"0");
    cvar!(r_maxsurfs, c"r_maxsurfs", c"0");
    cvar!(r_numsurfs, c"r_numsurfs", c"0");
    cvar!(r_reportedgeout, c"r_reportedgeout", c"0");
    cvar!(r_maxedges, c"r_maxedges", c"0");
    cvar!(r_numedges, c"r_numedges", c"0");
    cvar!(r_aliastransbase, c"r_aliastransbase", c"200");
    cvar!(r_aliastransadj, c"r_aliastransadj", c"100");

    const NUMSTACKEDGES: f32 = 65536.0;
    const NUMSTACKSURFACES: f32 = 16384.0;
    const SIGNONS: c_int = 4;
    const MAX_VISEDICTS: usize = 2048;

    extern "C" {
        static mut cl: client_state_t;
        static cls: client_static_t;
        static mut sv: server_t;
        static mut vid: viddef_t;
        static sb_lines: c_int; // sbar.rs
        static scr_viewsize: CvarT; // screen.rs
        static scr_fov: CvarT; // screen.rs
        static lcd_x: CvarT; // view.rs
        static vid_rtx: CvarT; // vid_metal.cpp
        static mut cl_numvisedicts: c_int; // cl_main.rs
        static mut cl_visedicts: [*mut entity_t; MAX_VISEDICTS]; // cl_main.rs
        static mut r_cache_thrash: c_uint; // vid_metal.cpp owns it; cleared per frame

        fn Cvar_RegisterVariable(v: *mut CvarT);
        fn Cvar_Set(name: *const c_char, value: *const c_char);
        fn Cvar_SetValue(name: *const c_char, value: f32);
        fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
        fn Con_Printf(fmt: *const c_char, ...);
        fn Sys_Error(fmt: *const c_char, ...);
        fn Sys_FloatTime() -> f64;
        fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
        fn Hunk_LowMark() -> c_int;
        fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
        fn Mod_PointInLeaf(p: *const f32, model: *mut model_t) -> *mut mleaf_t;
        fn Mod_LeafPVS(leaf: *mut mleaf_t, model: *mut model_t) -> *mut u8;
        fn V_SetContentsColor(contents: c_int);

        // already-Rust front-end slices (same archive, C linkage)
        fn R_AnimateLight();
        fn R_SetSkyFrame();
        fn R_InitParticles();
        fn R_ClearParticles();
        fn R_DrawParticles();
        fn R_ReadPointFile_f();
        fn R_DrawSprite();

        // Apple layer
        fn MQ_ParallelMarkLeaves(vis: *mut u8, numleafs: c_int, leaves: *mut c_void, visframecount: c_int);
        fn MQ_ClearSprites();
        fn VID_Update(rects: *mut vrect_t);

        // d_stubs.c no-ops, kept for the call shape
        fn D_Init();
        fn D_FlushCaches();
        fn D_ViewChanged();
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_InitTextures() {
        // create a simple checkerboard texture for the default
        r_notexture_mip =
            Hunk_AllocName(NOTEXTURE_SIZE as c_int, c"notexture".as_ptr()) as *mut texture_t;
        init_textures_core(r_notexture_mip as *mut u8);
    }

    unsafe fn r_check_variables() {
        static mut OLDBRIGHT: f32 = 0.0;
        if r_fullbright.value != OLDBRIGHT {
            OLDBRIGHT = r_fullbright.value;
            D_FlushCaches(); // so all lighting changes
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_SetVrect(pvrectin: *mut vrect_t, pvrect: *mut vrect_t, lineadj: c_int) {
        set_vrect(
            pvrectin,
            pvrect,
            lineadj,
            scr_viewsize.value,
            cl.intermission != 0,
            lcd_x.value != 0.0,
        );
    }

    /// Called every time the vid structure or r_refdef changes.
    /// Guaranteed to be called before the first refresh.
    #[no_mangle]
    pub unsafe extern "C" fn R_ViewChanged(pvrect: *mut vrect_t, lineadj: c_int, aspect: f32) {
        R_VIEWCHANGED = true;
        view_changed_core(
            addr_of_mut!(r_refdef),
            pvrect,
            lineadj,
            aspect,
            scr_viewsize.value,
            cl.intermission != 0,
            lcd_x.value != 0.0,
            scr_fov.value,
            r_aliastransbase.value,
            r_aliastransadj.value,
            addr_of_mut!(VIEW_CHANGED_SCRATCH) as *mut _,
        );
        xscaleshrink = VIEW_CHANGED_SCRATCH[6];
        yscaleshrink = VIEW_CHANGED_SCRATCH[7];
        D_ViewChanged();
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_Init() {
        let dummy: c_int = 0;
        Con_Printf(c"R_Init: Starting...\n".as_ptr());
        // get stack position so we can guess if we are going to overflow
        R_STACK_START = &dummy as *const c_int as usize;

        Cmd_AddCommand(c"timerefresh".as_ptr(), Some(R_TimeRefresh_f));
        Cmd_AddCommand(c"pointfile".as_ptr(), Some(R_ReadPointFile_f));

        Cvar_RegisterVariable(addr_of_mut!(r_draworder));
        Cvar_RegisterVariable(addr_of_mut!(r_speeds));
        Cvar_RegisterVariable(addr_of_mut!(r_timegraph));
        Cvar_RegisterVariable(addr_of_mut!(r_graphheight));
        Cvar_RegisterVariable(addr_of_mut!(r_drawflat));
        Cvar_RegisterVariable(addr_of_mut!(r_ambient));
        Cvar_RegisterVariable(addr_of_mut!(r_clearcolor));
        Cvar_RegisterVariable(addr_of_mut!(r_waterwarp));
        Cvar_RegisterVariable(addr_of_mut!(r_fullbright));
        Cvar_RegisterVariable(addr_of_mut!(r_drawentities));
        Cvar_RegisterVariable(addr_of_mut!(r_drawviewmodel));
        Cvar_RegisterVariable(addr_of_mut!(r_aliasstats));
        Cvar_RegisterVariable(addr_of_mut!(r_dspeeds));
        Cvar_RegisterVariable(addr_of_mut!(r_reportsurfout));
        Cvar_RegisterVariable(addr_of_mut!(r_maxsurfs));
        Cvar_RegisterVariable(addr_of_mut!(r_numsurfs));
        Cvar_RegisterVariable(addr_of_mut!(r_reportedgeout));
        Cvar_RegisterVariable(addr_of_mut!(r_maxedges));
        Cvar_RegisterVariable(addr_of_mut!(r_numedges));
        Cvar_RegisterVariable(addr_of_mut!(r_aliastransbase));
        Cvar_RegisterVariable(addr_of_mut!(r_aliastransadj));

        Cvar_SetValue(c"r_maxedges".as_ptr(), NUMSTACKEDGES);
        Cvar_SetValue(c"r_maxsurfs".as_ptr(), NUMSTACKSURFACES);

        r_refdef.xOrigin = XCENTERING as f32;
        r_refdef.yOrigin = YCENTERING as f32;

        R_InitParticles();

        D_Init();
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_NewMap() {
        // clear out efrags in case the level hasn't been reloaded
        for i in 0..(*cl.worldmodel).numleafs as isize {
            (*(*cl.worldmodel).leafs.offset(i)).efrags = null_mut();
        }
        r_viewleaf = null_mut();
        R_ClearParticles();

        R_DOWARPOLD = false;
        R_VIEWCHANGED = false;
    }

    unsafe fn r_setup_frame() {
        // don't allow cheats in multiplayer
        if cl.maxclients > 1 {
            Cvar_Set(c"r_draworder".as_ptr(), c"0".as_ptr());
            Cvar_Set(c"r_fullbright".as_ptr(), c"0".as_ptr());
            Cvar_Set(c"r_ambient".as_ptr(), c"0".as_ptr());
            Cvar_Set(c"r_drawflat".as_ptr(), c"0".as_ptr());
        }

        r_refdef.ambientlight = r_ambient.value as c_int;
        if r_refdef.ambientlight < 0 {
            r_refdef.ambientlight = 0;
        }

        if sv.active == 0 {
            r_draworder.value = 0.0; // don't let cheaters look behind walls
        }

        r_check_variables();
        R_AnimateLight();
        r_framecount += 1;

        // build the transformation vectors for the given view angles
        modelorg = r_refdef.vieworg;
        r_origin = r_refdef.vieworg;
        AngleVectors(
            addr_of!(r_refdef.viewangles) as *const _,
            addr_of_mut!(vpn) as *mut _,
            addr_of_mut!(vright) as *mut _,
            addr_of_mut!(vup) as *mut _,
        );

        // current viewleaf
        r_oldviewleaf = r_viewleaf;
        r_viewleaf = Mod_PointInLeaf(addr_of!(r_origin) as *const _, cl.worldmodel);

        // Warp rendering stays force-disabled (the software warp path is
        // gone); the flag pair is kept so the view-changed trigger below
        // keeps C's exact shape.
        R_DOWARPOLD = R_DOWARP;
        R_DOWARP = false;

        if (R_DOWARP != R_DOWARPOLD) || R_VIEWCHANGED || lcd_x.value != 0.0 {
            let mut vrect: vrect_t = core::mem::zeroed();
            vrect.x = 0;
            vrect.y = 0;
            vrect.width = vid.width as c_int;
            vrect.height = vid.height as c_int;
            R_ViewChanged(&mut vrect, sb_lines, vid.aspect);
            R_VIEWCHANGED = false;
        }

        R_SetSkyFrame();

        r_cache_thrash = 0;
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_MarkLeaves() {
        if r_oldviewleaf == r_viewleaf {
            return;
        }

        r_visframecount += 1;
        r_oldviewleaf = r_viewleaf;

        let vis = Mod_LeafPVS(r_viewleaf, cl.worldmodel);

        // GCD parallel leaf marking — dispatch across P-cores
        MQ_ParallelMarkLeaves(
            vis,
            (*cl.worldmodel).numleafs,
            (*cl.worldmodel).leafs as *mut c_void,
            r_visframecount,
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_RenderView() {
        // The 1996 stack guard, widened for the Cocoa run loop's call depth
        // (see the original r_main.c note): only a pathological recursion
        // should trip it on an 8 MB main-thread stack.
        let dummy: c_int = 0;
        let delta = &dummy as *const c_int as isize - R_STACK_START as isize;
        if delta < -4 * 1024 * 1024 || delta > 4 * 1024 * 1024 {
            Sys_Error(c"R_RenderView: called without enough stack".as_ptr());
        }

        if Hunk_LowMark() & 3 != 0 {
            Sys_Error(c"Hunk is missaligned".as_ptr());
        }

        // The Metal path tracer is the only renderer; vid_rtx is locked on.
        if vid_rtx.value != 1.0 {
            Cvar_SetValue(c"vid_rtx".as_ptr(), 1.0);
        }

        // Safety: skip RT during map transitions when BSP data may be freed
        if cl.worldmodel.is_null()
            || (*cl.worldmodel).surfaces.is_null()
            || cls.signon < SIGNONS
        {
            core::ptr::write_bytes(vid.buffer, 254, (vid.width * vid.height) as usize);
            return;
        }

        r_setup_frame();
        R_MarkLeaves();

        // Clear the 3D view to the Metal compositor's transparent chroma key
        // (254); the path tracer renders the world, and particles/sprites
        // depth-test against _pRTDepthTexture on the GPU.
        core::ptr::write_bytes(vid.buffer, 254, (vid.width * vid.height) as usize);

        R_DrawParticles();

        // Stage sprite entities (explosions, bubbles) for the Metal
        // textured-quad pass; reset the per-frame snapshot first, mirroring
        // how R_DrawParticles clears MQ particles. The Metal renderer
        // consumes mq_sprites later this frame in VID_Update.
        MQ_ClearSprites();
        for si in 0..cl_numvisedicts as usize {
            currententity = cl_visedicts[si];
            if (*currententity).model.is_null() {
                continue;
            }
            if (*(*currententity).model).type_ == crate::ffi::modtype_t_mod_sprite {
                r_entorigin = (*currententity).origin;
                for k in 0..3 {
                    modelorg[k] = r_origin[k] - r_entorigin[k];
                }
                R_DrawSprite();
            }
        }

        // Set contents color for underwater tint
        if !r_viewleaf.is_null() {
            V_SetContentsColor((*r_viewleaf).contents);
        }
    }

    /// `timerefresh` — re-render the view 128 times sweeping the yaw and
    /// report the framerate.
    unsafe extern "C" fn R_TimeRefresh_f() {
        let startangle = r_refdef.viewangles[1] as c_int;

        let start = Sys_FloatTime() as f32;
        for i in 0..128 {
            r_refdef.viewangles[1] = (i as f64 / 128.0 * 360.0) as f32;

            R_RenderView(); // VID_Lock/UnlockBuffer are empty macros here

            let mut vr: vrect_t = core::mem::zeroed();
            vr.x = r_refdef.vrect.x;
            vr.y = r_refdef.vrect.y;
            vr.width = r_refdef.vrect.width;
            vr.height = r_refdef.vrect.height;
            vr.pnext = null_mut();
            VID_Update(&mut vr);
        }
        let stop = Sys_FloatTime() as f32;
        let time = stop - start;
        Con_Printf(
            c"%f seconds (%f fps)\n".as_ptr(),
            time as f64,
            (128.0f32 / time) as f64,
        );

        r_refdef.viewangles[1] = startangle as f32;
    }
}
