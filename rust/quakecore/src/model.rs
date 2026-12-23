//! Port of model.c (Phase 2b) — the .bsp/.mdl/.spr loaders.
//!
//! These decode untrusted on-disk model data into engine `model_t`/Hunk
//! structures. The classic Quake exploit vector: lump/element offsets and
//! counts come straight from the file with no bounds checks, so a malicious
//! asset walks pointers off the buffer. The Rust loaders read every on-disk
//! field through a bounds-checked cursor over the file slice (sized by
//! `com_filesize`), turning an over-read into a controlled error instead of UB,
//! while producing byte-identical Hunk output on valid assets.
//!
//! Still Regime A: the Hunk is C-owned; Rust calls `Hunk_AllocName` and writes
//! into the returned memory. On-disk little-endian reads use `from_le_bytes`,
//! which equals the engine's `LittleLong`/`LittleFloat` on this LE-only target.
//!
//! Cluster 1: sprites (.spr). bit-exact vs cref/model_ref.c via rust/difftest.
#![allow(non_snake_case)]

use crate::ffi::{model_t, mspriteframe_t, mspritegroup_t, msprite_t};
use core::ffi::{c_char, c_int, c_void};
use core::mem::size_of;

extern "C" {
    fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
    fn Hunk_LowMark() -> c_int;
    fn Hunk_FreeToLowMark(mark: c_int);
    fn Cache_Alloc(c: *mut crate::ffi::cache_user_t, size: c_int, name: *const c_char)
        -> *mut c_void;
    fn Sys_Error(error: *const c_char, ...);
    static r_pixbytes: c_int; // 1 (8-bit) or 2 (16-bit) — set by the video driver
    static d_8to16table: [u16; 256];
}

// Engine services used only by the gated orchestration.
#[cfg(feature = "engine")]
extern "C" {
    fn Cache_Check(c: *mut crate::ffi::cache_user_t) -> *mut c_void;
    fn Cache_Free(c: *mut crate::ffi::cache_user_t);
    fn Con_Printf(fmt: *const c_char, ...);
    fn COM_LoadStackFile(path: *const c_char, buffer: *mut c_void, bufsize: c_int) -> *mut c_void;
    fn COM_FileBase(inp: *const c_char, out: *mut c_char);
}

// ---- model state, now Rust-owned (was model.c file-globals) ----
#[cfg(feature = "engine")]
const MAX_MOD_KNOWN: usize = 256;
#[cfg(feature = "engine")]
const NOVIS_BYTES: usize = 8192 / 8; // MAX_MAP_LEAFS/8

// `loadname` is a cosmetic Hunk tag; keep it internal.
static mut LOADNAME: [c_char; 32] = [0; 32];
/// Set by Mod_LoadModel before dispatching; the lump loaders thread `mod`
/// explicitly, but a few cross-checks still read it.
#[cfg(feature = "engine")]
#[no_mangle]
pub static mut loadmodel: *mut model_t = core::ptr::null_mut();
#[cfg(feature = "engine")]
#[no_mangle]
pub static mut mod_base: *mut u8 = core::ptr::null_mut();
/// The model pool. Exported because the Metal renderer (vid_metal.cpp) iterates it.
#[cfg(feature = "engine")]
#[no_mangle]
pub static mut mod_known: [model_t; MAX_MOD_KNOWN] =
    unsafe { core::mem::transmute([0u8; core::mem::size_of::<model_t>() * MAX_MOD_KNOWN]) };
#[cfg(feature = "engine")]
#[no_mangle]
pub static mut mod_numknown: c_int = 0;
#[cfg(feature = "engine")]
static mut MOD_NOVIS: [u8; NOVIS_BYTES] = [0; NOVIS_BYTES];

// needload values (orchestration only)
#[cfg(feature = "engine")]
const NL_PRESENT: u32 = 0;
#[cfg(feature = "engine")]
const NL_NEEDS_LOADED: u32 = 1;
#[cfg(feature = "engine")]
const NL_UNREFERENCED: u32 = 2;
#[cfg(feature = "engine")]
const MOD_SPRITE_T: u32 = 1; // modtype_t mod_sprite
#[cfg(feature = "engine")]
const MOD_ALIAS_T: u32 = 2; // modtype_t mod_alias
#[cfg(feature = "engine")]
const IDPOLYHEADER: i32 = (('O' as i32) << 24) + (('P' as i32) << 16) + (('D' as i32) << 8) + ('I' as i32);
#[cfg(feature = "engine")]
const IDSPRITEHEADER: i32 = (('P' as i32) << 24) + (('S' as i32) << 16) + (('D' as i32) << 8) + ('I' as i32);

const SPRITE_VERSION: i32 = 1;
const SPR_SINGLE: i32 = 0;
const MOD_SPRITE: u32 = 1; // modtype_t { mod_brush=0, mod_sprite=1, mod_alias=2 }

// ---- bounds-checked little-endian reads over the file slice ----

#[inline]
unsafe fn oob() -> ! {
    Sys_Error(b"Mod_Load: model data past end of file\0".as_ptr() as *const c_char);
    // Sys_Error does not return; satisfy the `!` type if it ever did.
    core::hint::unreachable_unchecked()
}

#[inline]
unsafe fn rd_i32(buf: &[u8], off: usize) -> i32 {
    if off + 4 > buf.len() {
        oob();
    }
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
unsafe fn rd_f32(buf: &[u8], off: usize) -> f32 {
    if off + 4 > buf.len() {
        oob();
    }
    f32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
/// D-MDL-3 (audit fix): lump-derived counts * element size are computed in
/// usize and refused if they would wrap the i32 hunk allocation. A hostile
/// BSP (~1.9GB+) previously wrapped the multiply, hunk'd a tiny buffer, and
/// then the loader wrote the full count into it. See DEVIATIONS.md.
fn hunk_count_bytes(count: usize, elem: usize) -> i32 {
    match count.checked_mul(elem) {
        Some(b) if b <= i32::MAX as usize => b as i32,
        _ => panic!("Mod_Load: element count exceeds hunk range"),
    }
}

unsafe fn hunk(size: i32) -> *mut u8 {
    Hunk_AllocName(size, core::ptr::addr_of!(LOADNAME) as *const c_char) as *mut u8
}

// on-disk struct sizes (verified == C sizeof by bindgen layout asserts)
const D_SPRITE: usize = size_of::<crate::ffi::dsprite_t>();
const D_SPRITEFRAME: usize = size_of::<crate::ffi::dspriteframe_t>();
const D_SPRITEGROUP: usize = size_of::<crate::ffi::dspritegroup_t>();
const D_SPRITEINTERVAL: usize = size_of::<crate::ffi::dspriteinterval_t>();
const D_SPRITEFRAMETYPE: usize = size_of::<crate::ffi::dspriteframetype_t>();

/// Decode one sprite frame at `off`; returns the offset just past its pixels.
unsafe fn load_sprite_frame(buf: &[u8], off: usize, ppframe: *mut *mut mspriteframe_t) -> usize {
    // dspriteframe_t { origin[2]@0, width@8, height@12 }
    let width = rd_i32(buf, off + 8);
    let height = rd_i32(buf, off + 12);
    let size = width.wrapping_mul(height);
    let pixoff = off + D_SPRITEFRAME;
    if size < 0 || pixoff + size as usize > buf.len() {
        oob();
    }

    let pspriteframe =
        hunk(size_of::<mspriteframe_t>() as i32 + size * r_pixbytes) as *mut mspriteframe_t;
    // Hunk_AllocName zero-fills, matching the C Q_memset of the new frame.
    *ppframe = pspriteframe;

    (*pspriteframe).width = width;
    (*pspriteframe).height = height;
    let origin0 = rd_i32(buf, off);
    let origin1 = rd_i32(buf, off + 4);
    (*pspriteframe).up = origin1 as f32;
    (*pspriteframe).down = origin1.wrapping_sub(height) as f32;
    (*pspriteframe).left = origin0 as f32;
    (*pspriteframe).right = width.wrapping_add(origin0) as f32;

    let pixels = core::ptr::addr_of_mut!((*pspriteframe).pixels) as *mut u8;
    let src = buf.as_ptr().add(pixoff);
    if r_pixbytes == 1 {
        core::ptr::copy_nonoverlapping(src, pixels, size as usize);
    } else if r_pixbytes == 2 {
        let out = pixels as *mut u16;
        for i in 0..size as usize {
            *out.add(i) = d_8to16table[*src.add(i) as usize];
        }
    } else {
        Sys_Error(
            b"Mod_LoadSpriteFrame: driver set invalid r_pixbytes: %d\n\0".as_ptr()
                as *const c_char,
            r_pixbytes,
        );
    }

    pixoff + size as usize
}

/// Decode a grouped sprite frame at `off`; returns the offset just past it.
unsafe fn load_sprite_group(buf: &[u8], off: usize, ppframe: *mut *mut mspriteframe_t) -> usize {
    // dspritegroup_t { numframes@0 }
    let numframes = rd_i32(buf, off);

    let pspritegroup = hunk(
        size_of::<mspritegroup_t>() as i32
            + numframes.wrapping_sub(1) * size_of::<*mut mspriteframe_t>() as i32,
    ) as *mut mspritegroup_t;
    (*pspritegroup).numframes = numframes;
    *ppframe = pspritegroup as *mut mspriteframe_t;

    let intervals_off = off + D_SPRITEGROUP;
    let poutintervals = hunk(numframes * size_of::<f32>() as i32) as *mut f32;
    (*pspritegroup).intervals = poutintervals;

    for i in 0..numframes as usize {
        let v = rd_f32(buf, intervals_off + i * D_SPRITEINTERVAL);
        *poutintervals.add(i) = v;
        if v <= 0.0 {
            Sys_Error(b"Mod_LoadSpriteGroup: interval<=0\0".as_ptr() as *const c_char);
        }
    }

    let mut ptemp = intervals_off + numframes as usize * D_SPRITEINTERVAL;
    let frames = core::ptr::addr_of_mut!((*pspritegroup).frames) as *mut *mut mspriteframe_t;
    for i in 0..numframes as usize {
        ptemp = load_sprite_frame(buf, ptemp, frames.add(i));
    }
    ptemp
}

/// Entry for the sprite cluster. `buf` is the file image (len == com_filesize).
pub unsafe fn load_sprite_model(mod_: *mut model_t, buf: &[u8]) {
    // dsprite_t { ident@0, version@4, type@8, boundingradius@12, width@16,
    //             height@20, numframes@24, beamlength@28, synctype@32 }
    let version = rd_i32(buf, 4);
    if version != SPRITE_VERSION {
        Sys_Error(
            b"%s has wrong version number (%i should be %i)\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
            version,
            SPRITE_VERSION,
        );
    }

    let numframes = rd_i32(buf, 24);
    // D-MDL-4 (audit fix): C trusted the header count; a hostile sprite with
    // a huge or negative numframes wrapped the hunk size. Real sprites have a
    // handful of frames; 65536 is a generous ceiling. See DEVIATIONS.md.
    if numframes < 1 || numframes > 65536 {
        Sys_Error(
            b"Mod_LoadSpriteModel: invalid numframes %i\0".as_ptr() as *const c_char,
            numframes,
        );
    }
    let size = size_of::<msprite_t>() as i32
        + (numframes - 1) * size_of::<crate::ffi::mspriteframedesc_t>() as i32;
    let psprite = hunk(size) as *mut msprite_t;
    (*mod_).cache.data = psprite as *mut c_void;

    (*psprite).type_ = rd_i32(buf, 8);
    (*psprite).maxwidth = rd_i32(buf, 16);
    (*psprite).maxheight = rd_i32(buf, 20);
    (*psprite).beamlength = rd_f32(buf, 28);
    (*mod_).synctype = rd_i32(buf, 32) as u32;
    (*psprite).numframes = numframes;

    let mw = (*psprite).maxwidth;
    let mh = (*psprite).maxheight;
    (*mod_).mins[0] = (-mw / 2) as f32;
    (*mod_).mins[1] = (-mw / 2) as f32;
    (*mod_).maxs[0] = (mw / 2) as f32;
    (*mod_).maxs[1] = (mw / 2) as f32;
    (*mod_).mins[2] = (-mh / 2) as f32;
    (*mod_).maxs[2] = (mh / 2) as f32;

    if numframes < 1 {
        Sys_Error(
            b"Mod_LoadSpriteModel: Invalid # of frames: %d\n\0".as_ptr() as *const c_char,
            numframes,
        );
    }

    (*mod_).numframes = numframes;
    (*mod_).flags = 0;

    let mut pframetype = D_SPRITE;
    let descs = core::ptr::addr_of_mut!((*psprite).frames) as *mut crate::ffi::mspriteframedesc_t;
    for i in 0..numframes as usize {
        // dspriteframetype_t { type@0 }
        let frametype = rd_i32(buf, pframetype);
        (*descs.add(i)).type_ = frametype as u32;
        let frameptr = core::ptr::addr_of_mut!((*descs.add(i)).frameptr);
        pframetype = if frametype == SPR_SINGLE {
            load_sprite_frame(buf, pframetype + D_SPRITEFRAMETYPE, frameptr)
        } else {
            load_sprite_group(buf, pframetype + D_SPRITEFRAMETYPE, frameptr)
        };
    }

    (*mod_).type_ = MOD_SPRITE;
}

// =============================== alias models (.mdl) ===============================
//
// Alias models are built position-independently in the Hunk (offsets are stored
// relative to `pheader`), then copied to relocatable cache memory. Because the
// blob uses internal byte-offsets rather than pointers, it compares byte-for-byte
// across runs directly.

use crate::ffi::{
    aliashdr_t, maliasframedesc_t, maliasgroup_t, maliasgroupframedesc_t, maliasskindesc_t,
    maliasskingroup_t, mdl_t, mtriangle_t, stvert_t, trivertx_t,
};

const ALIAS_VERSION: i32 = 6;
const ALIAS_SINGLE: i32 = 0;
const ALIAS_SKIN_SINGLE: i32 = 0;
const MAX_LBM_HEIGHT: i32 = 480; // d_iface.h
const MAXALIASVERTS: i32 = 2000; // r_local.h
const MOD_ALIAS: u32 = 2;

const D_MDL: usize = size_of::<mdl_t>();
const D_TRIVERTX: usize = size_of::<trivertx_t>();
const D_STVERT: usize = size_of::<stvert_t>();
const D_DTRIANGLE: usize = 16; // dtriangle_t { facesfront, vertindex[3] }
const D_DALIASFRAME: usize = size_of::<crate::ffi::daliasframe_t>();
const D_DALIASGROUP: usize = size_of::<crate::ffi::daliasgroup_t>();
const D_DALIASSKINGROUP: usize = size_of::<crate::ffi::daliasskingroup_t>();
const D_DALIASTYPE: usize = 4; // dalias{skin,frame}type_t { type }

/// byte offset of a Hunk pointer relative to pheader (the relocatable base)
#[inline]
fn hoff(ptr: *const u8, base: *const u8) -> i32 {
    (ptr as usize).wrapping_sub(base as usize) as i32
}

#[inline]
unsafe fn copy_in(buf: &[u8], off: usize, dst: *mut u8, n: usize) {
    if off + n > buf.len() {
        oob();
    }
    core::ptr::copy_nonoverlapping(buf.as_ptr().add(off), dst, n);
}

/// strcpy from the file into `dst` (NUL-terminated, bounded to `max` like the
/// fixed-size on-disk name field; a valid model is terminated within it).
unsafe fn strcpy_in(buf: &[u8], off: usize, dst: *mut c_char, max: usize) {
    let d = dst as *mut u8;
    let mut i = 0;
    loop {
        if off + i >= buf.len() {
            oob();
        }
        let b = buf[off + i];
        *d.add(i) = b;
        if b == 0 || i + 1 >= max {
            break;
        }
        i += 1;
    }
}

unsafe fn load_alias_skin(
    buf: &[u8],
    off: usize,
    pskinindex: *mut i32,
    skinsize: i32,
    pheader: *mut u8,
) -> usize {
    let pskin = hunk(skinsize * r_pixbytes);
    *pskinindex = hoff(pskin, pheader);
    if r_pixbytes == 1 {
        copy_in(buf, off, pskin, skinsize as usize);
    } else if r_pixbytes == 2 {
        if off + skinsize as usize > buf.len() {
            oob();
        }
        let out = pskin as *mut u16;
        for i in 0..skinsize as usize {
            *out.add(i) = d_8to16table[buf[off + i] as usize];
        }
    } else {
        Sys_Error(
            b"Mod_LoadAliasSkin: driver set invalid r_pixbytes: %d\n\0".as_ptr() as *const c_char,
            r_pixbytes,
        );
    }
    off + skinsize as usize
}

unsafe fn load_alias_skin_group(
    buf: &[u8],
    off: usize,
    pskinindex: *mut i32,
    skinsize: i32,
    pheader: *mut u8,
) -> usize {
    let numskins = rd_i32(buf, off); // daliasskingroup_t { numskins@0 }
    let grp = hunk(
        size_of::<maliasskingroup_t>() as i32
            + numskins.wrapping_sub(1) * size_of::<maliasskindesc_t>() as i32,
    ) as *mut maliasskingroup_t;
    (*grp).numskins = numskins;
    *pskinindex = hoff(grp as *mut u8, pheader);

    let intervals_off = off + D_DALIASSKINGROUP;
    let pout = hunk(numskins * 4) as *mut f32;
    (*grp).intervals = hoff(pout as *mut u8, pheader);
    for i in 0..numskins as usize {
        let v = rd_f32(buf, intervals_off + i * 4); // daliasskininterval_t { interval }
        *pout.add(i) = v;
        if v <= 0.0 {
            Sys_Error(b"Mod_LoadAliasSkinGroup: interval<=0\0".as_ptr() as *const c_char);
        }
    }

    let mut ptemp = intervals_off + numskins as usize * 4;
    let descs = core::ptr::addr_of_mut!((*grp).skindescs) as *mut maliasskindesc_t;
    for i in 0..numskins as usize {
        ptemp = load_alias_skin(
            buf,
            ptemp,
            core::ptr::addr_of_mut!((*descs.add(i)).skin),
            skinsize,
            pheader,
        );
    }
    ptemp
}

unsafe fn load_alias_frame(
    buf: &[u8],
    off: usize,
    pframeindex: *mut i32,
    numv: i32,
    pbboxmin: *mut trivertx_t,
    pbboxmax: *mut trivertx_t,
    pheader: *mut u8,
    name: *mut c_char,
) -> usize {
    // daliasframe_t { bboxmin@0, bboxmax@4, name@8[16] }
    strcpy_in(buf, off + 8, name, 16);
    for i in 0..3 {
        (*pbboxmin).v[i] = buf[off + i]; // byte values, no endianness
        (*pbboxmax).v[i] = buf[off + 4 + i];
    }
    let pinframe = off + D_DALIASFRAME;
    let pframe = hunk(numv * D_TRIVERTX as i32);
    *pframeindex = hoff(pframe, pheader);
    // trivertx_t is { v[3], lightnormalindex } — 4 byte values, copy verbatim
    copy_in(buf, pinframe, pframe, numv as usize * D_TRIVERTX);
    pinframe + numv as usize * D_TRIVERTX
}

unsafe fn load_alias_group(
    buf: &[u8],
    off: usize,
    pframeindex: *mut i32,
    numv: i32,
    pbboxmin: *mut trivertx_t,
    pbboxmax: *mut trivertx_t,
    pheader: *mut u8,
    name: *mut c_char,
) -> usize {
    // daliasgroup_t { numframes@0, bboxmin@4, bboxmax@8 }
    let numframes = rd_i32(buf, off);
    let grp = hunk(
        size_of::<maliasgroup_t>() as i32
            + numframes.wrapping_sub(1) * size_of::<maliasgroupframedesc_t>() as i32,
    ) as *mut maliasgroup_t;
    (*grp).numframes = numframes;
    for i in 0..3 {
        (*pbboxmin).v[i] = buf[off + 4 + i];
        (*pbboxmax).v[i] = buf[off + 8 + i];
    }
    *pframeindex = hoff(grp as *mut u8, pheader);

    let intervals_off = off + D_DALIASGROUP;
    let pout = hunk(numframes * 4) as *mut f32;
    (*grp).intervals = hoff(pout as *mut u8, pheader);
    for i in 0..numframes as usize {
        let v = rd_f32(buf, intervals_off + i * 4);
        *pout.add(i) = v;
        if v <= 0.0 {
            Sys_Error(b"Mod_LoadAliasGroup: interval<=0\0".as_ptr() as *const c_char);
        }
    }

    let mut ptemp = intervals_off + numframes as usize * 4;
    let frames = core::ptr::addr_of_mut!((*grp).frames) as *mut maliasgroupframedesc_t;
    for i in 0..numframes as usize {
        let fr = frames.add(i);
        ptemp = load_alias_frame(
            buf,
            ptemp,
            core::ptr::addr_of_mut!((*fr).frame),
            numv,
            core::ptr::addr_of_mut!((*fr).bboxmin),
            core::ptr::addr_of_mut!((*fr).bboxmax),
            pheader,
            name,
        );
    }
    ptemp
}

/// Entry for the alias cluster. `buf` is the file image (len == com_filesize).
pub unsafe fn load_alias_model(mod_: *mut model_t, buf: &[u8]) {
    let start = Hunk_LowMark();

    // mdl_t header (on-disk): ident@0 version@4 scale@8 scale_origin@20
    // boundingradius@32 eyeposition@36 numskins@48 skinwidth@52 skinheight@56
    // numverts@60 numtris@64 numframes@68 synctype@72 flags@76 size@80
    let version = rd_i32(buf, 4);
    if version != ALIAS_VERSION {
        Sys_Error(
            b"%s has wrong version number (%i should be %i)\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
            version,
            ALIAS_VERSION,
        );
    }

    let in_numframes = rd_i32(buf, 68);
    let in_numverts = rd_i32(buf, 60);
    let in_numtris = rd_i32(buf, 64);
    let size = size_of::<aliashdr_t>() as i32
        + in_numframes.wrapping_sub(1) * size_of::<maliasframedesc_t>() as i32
        + D_MDL as i32
        + in_numverts * D_STVERT as i32
        + in_numtris * size_of::<mtriangle_t>() as i32;

    let pheader = hunk(size);
    let phdr = pheader as *mut aliashdr_t;
    let pmodel = pheader.add(
        size_of::<aliashdr_t>() + in_numframes.wrapping_sub(1) as usize * size_of::<maliasframedesc_t>(),
    ) as *mut mdl_t;

    (*mod_).flags = rd_i32(buf, 76);

    (*pmodel).boundingradius = rd_f32(buf, 32);
    (*pmodel).numskins = rd_i32(buf, 48);
    (*pmodel).skinwidth = rd_i32(buf, 52);
    (*pmodel).skinheight = rd_i32(buf, 56);
    if (*pmodel).skinheight > MAX_LBM_HEIGHT {
        Sys_Error(
            b"model %s has a skin taller than %d\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
            MAX_LBM_HEIGHT,
        );
    }
    (*pmodel).numverts = rd_i32(buf, 60);
    if (*pmodel).numverts <= 0 {
        Sys_Error(
            b"model %s has no vertices\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
        );
    }
    if (*pmodel).numverts > MAXALIASVERTS {
        Sys_Error(
            b"model %s has too many vertices\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
        );
    }
    (*pmodel).numtris = rd_i32(buf, 64);
    if (*pmodel).numtris <= 0 {
        Sys_Error(
            b"model %s has no triangles\0".as_ptr() as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
        );
    }
    (*pmodel).numframes = rd_i32(buf, 68);
    (*pmodel).size = (rd_f32(buf, 80) as f64 * (1.0 / 11.0)) as f32; // * ALIAS_BASE_SIZE_RATIO
    (*mod_).synctype = rd_i32(buf, 72) as u32;
    (*mod_).numframes = (*pmodel).numframes;

    for i in 0..3 {
        (*pmodel).scale[i] = rd_f32(buf, 8 + i * 4);
        (*pmodel).scale_origin[i] = rd_f32(buf, 20 + i * 4);
        (*pmodel).eyeposition[i] = rd_f32(buf, 36 + i * 4);
    }

    let numskins = (*pmodel).numskins;
    let numframes = (*pmodel).numframes;
    if (*pmodel).skinwidth & 0x03 != 0 {
        Sys_Error(b"Mod_LoadAliasModel: skinwidth not multiple of 4\0".as_ptr() as *const c_char);
    }
    (*phdr).model = hoff(pmodel as *mut u8, pheader);

    // skins
    let skinsize = (*pmodel).skinheight * (*pmodel).skinwidth;
    if numskins < 1 {
        Sys_Error(
            b"Mod_LoadAliasModel: Invalid # of skins: %d\n\0".as_ptr() as *const c_char,
            numskins,
        );
    }
    let mut pskintype = D_MDL; // &pinmodel[1]
    let pskindesc = hunk(numskins * size_of::<maliasskindesc_t>() as i32) as *mut maliasskindesc_t;
    (*phdr).skindesc = hoff(pskindesc as *mut u8, pheader);
    for i in 0..numskins as usize {
        let skintype = rd_i32(buf, pskintype);
        (*pskindesc.add(i)).type_ = skintype as u32;
        let skinidx = core::ptr::addr_of_mut!((*pskindesc.add(i)).skin);
        pskintype = if skintype == ALIAS_SKIN_SINGLE {
            load_alias_skin(buf, pskintype + D_DALIASTYPE, skinidx, skinsize, pheader)
        } else {
            load_alias_skin_group(buf, pskintype + D_DALIASTYPE, skinidx, skinsize, pheader)
        };
    }

    // base s/t verts: pstverts = &pmodel[1]; pinstverts = (stvert_t*)pskintype
    let numverts = (*pmodel).numverts as usize;
    let pstverts = (pmodel as *mut u8).add(D_MDL);
    let pinstverts = pskintype;
    (*phdr).stverts = hoff(pstverts, pheader);
    for i in 0..numverts {
        let so = pinstverts + i * D_STVERT; // stvert_t { onseam@0, s@4, t@8 }
        let dst = pstverts.add(i * D_STVERT) as *mut i32;
        *dst = rd_i32(buf, so);
        *dst.add(1) = rd_i32(buf, so + 4).wrapping_shl(16); // s in 16.16
        *dst.add(2) = rd_i32(buf, so + 8).wrapping_shl(16); // t in 16.16
    }

    // triangles: ptri = &pstverts[numverts]; pintriangles = &pinstverts[numverts]
    let ptri = pstverts.add(numverts * D_STVERT);
    let pintri = pinstverts + numverts * D_STVERT;
    (*phdr).triangles = hoff(ptri, pheader);
    for i in 0..(*pmodel).numtris as usize {
        let to = pintri + i * D_DTRIANGLE; // dtriangle_t { facesfront@0, vertindex[3]@4 }
        let dst = ptri.add(i * size_of::<mtriangle_t>()) as *mut i32;
        *dst = rd_i32(buf, to);
        for j in 0..3 {
            *dst.add(1 + j) = rd_i32(buf, to + 4 + j * 4);
        }
    }

    // frames
    if numframes < 1 {
        Sys_Error(
            b"Mod_LoadAliasModel: Invalid # of frames: %d\n\0".as_ptr() as *const c_char,
            numframes,
        );
    }
    let mut pframetype = pintri + (*pmodel).numtris as usize * D_DTRIANGLE;
    let frames = core::ptr::addr_of_mut!((*phdr).frames) as *mut maliasframedesc_t;
    for i in 0..numframes as usize {
        let frametype = rd_i32(buf, pframetype);
        (*frames.add(i)).type_ = frametype as u32;
        let fr = frames.add(i);
        let args = (
            core::ptr::addr_of_mut!((*fr).frame),
            core::ptr::addr_of_mut!((*fr).bboxmin),
            core::ptr::addr_of_mut!((*fr).bboxmax),
            core::ptr::addr_of_mut!((*fr).name) as *mut c_char,
        );
        pframetype = if frametype == ALIAS_SINGLE {
            load_alias_frame(buf, pframetype + D_DALIASTYPE, args.0, in_numverts, args.1, args.2, pheader, args.3)
        } else {
            load_alias_group(buf, pframetype + D_DALIASTYPE, args.0, in_numverts, args.1, args.2, pheader, args.3)
        };
    }

    (*mod_).type_ = MOD_ALIAS;

    (*mod_).mins = [-16.0, -16.0, -16.0];
    (*mod_).maxs = [16.0, 16.0, 16.0];

    // move the relocatable model into the cache
    let end = Hunk_LowMark();
    let total = end - start;
    Cache_Alloc(
        core::ptr::addr_of_mut!((*mod_).cache),
        total,
        core::ptr::addr_of!(LOADNAME) as *const c_char,
    );
    if (*mod_).cache.data.is_null() {
        return;
    }
    core::ptr::copy_nonoverlapping(pheader, (*mod_).cache.data as *mut u8, total as usize);
    Hunk_FreeToLowMark(start);
}

// =============================== brush models (.bsp) ===============================
//
// The headline exploit surface: lump offsets/counts come straight from the file
// and the C loaders never check a lump lies inside the buffer. Here every lump
// is bounds-validated against the file slice before decoding. Output lands in
// the Hunk; because both runs allocate identically, the embedded pointers are
// identical addresses and the Hunk compares byte-for-byte.

use crate::ffi::{
    dclipnode_t, hull_t, medge_t, mleaf_t, mnode_t, mplane_t, msurface_t, mtexinfo_t, mvertex_t,
    texture_t,
};

extern "C" {
    static r_notexture_mip: *mut texture_t;
    fn R_InitSky(mt: *mut texture_t);
    // Resolved by the gated Rust export in the game; stubbed in the harness.
    fn Mod_FindName(name: *const c_char) -> *mut model_t;
}

const BSPVERSION: i32 = 29;
const MAX_MAP_HULLS: usize = 4;
const MIPLEVELS: usize = 4;
const MAXLIGHTMAPS: usize = 4;
const TEX_SPECIAL: i32 = 1;
const SURF_PLANEBACK: i32 = 2;
const SURF_DRAWSKY: i32 = 4;
const SURF_DRAWTURB: i32 = 0x10;
const SURF_DRAWTILED: i32 = 0x20;
const ANIM_CYCLE: i32 = 2;
const MOD_BRUSH: u32 = 0;

const D_VERTEX: usize = 12;
const D_EDGE: usize = 4;
const D_FACE: usize = 20;
const D_NODE: usize = 24;
const D_LEAF: usize = 28;
const D_PLANE: usize = 20;
const D_CLIPNODE: usize = 8;
const D_TEXINFO: usize = 40;
const D_MODEL: usize = 64;

#[inline]
unsafe fn rd_i16(buf: &[u8], off: usize) -> i32 {
    if off + 2 > buf.len() {
        oob();
    }
    i16::from_le_bytes([buf[off], buf[off + 1]]) as i32
}
#[inline]
unsafe fn rd_u16(buf: &[u8], off: usize) -> u16 {
    if off + 2 > buf.len() {
        oob();
    }
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

/// (fileofs, filelen) of lump `idx`, bounds-checked to lie in the file.
unsafe fn lump(buf: &[u8], idx: usize) -> (usize, usize) {
    let fileofs = rd_i32(buf, 4 + idx * 8);
    let filelen = rd_i32(buf, 4 + idx * 8 + 4);
    if fileofs < 0 || filelen < 0 || fileofs as usize + filelen as usize > buf.len() {
        oob();
    }
    (fileofs as usize, filelen as usize)
}

unsafe fn funny_if(cond: bool) {
    if cond {
        Sys_Error(b"MOD_LoadBmodel: funny lump size\0".as_ptr() as *const c_char);
    }
}

unsafe fn load_vertexes(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_VERTEX != 0);
    let count = l.1 / D_VERTEX;
    let out = hunk(hunk_count_bytes(count, size_of::<mvertex_t>())) as *mut mvertex_t;
    (*m).vertexes = out;
    (*m).numvertexes = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_VERTEX;
        (*out.add(i)).position = [rd_f32(buf, o), rd_f32(buf, o + 4), rd_f32(buf, o + 8)];
    }
}

unsafe fn load_edges(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_EDGE != 0);
    let count = l.1 / D_EDGE;
    let out = hunk(((count + 1) * size_of::<medge_t>()) as i32) as *mut medge_t;
    (*m).edges = out;
    (*m).numedges = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_EDGE;
        (*out.add(i)).v = [rd_u16(buf, o), rd_u16(buf, o + 2)];
    }
}

unsafe fn load_surfedges(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % 4 != 0);
    let count = l.1 / 4;
    let out = hunk(hunk_count_bytes(count, 4)) as *mut i32;
    (*m).surfedges = out;
    (*m).numsurfedges = count as i32;
    for i in 0..count {
        *out.add(i) = rd_i32(buf, l.0 + i * 4);
    }
}

unsafe fn load_textures(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    if l.1 == 0 {
        (*m).textures = core::ptr::null_mut();
        return;
    }
    let mbase = l.0; // dmiptexlump_t at mod_base + fileofs
    let nummiptex = rd_i32(buf, mbase);
    (*m).numtextures = nummiptex;
    let texlist =
        hunk(nummiptex.wrapping_mul(size_of::<*mut texture_t>() as i32)) as *mut *mut texture_t;
    (*m).textures = texlist;

    for i in 0..nummiptex as usize {
        let dataofs = rd_i32(buf, mbase + 4 + i * 4);
        if dataofs == -1 {
            *texlist.add(i) = core::ptr::null_mut();
            continue;
        }
        let mtoff = mbase + dataofs as usize; // miptex_t
        let width = rd_i32(buf, mtoff + 16);
        let height = rd_i32(buf, mtoff + 20);
        if width & 15 != 0 || height & 15 != 0 {
            Sys_Error(b"Texture is not 16 aligned\0".as_ptr() as *const c_char);
        }
        // C computes pixels in unsigned (miptex width/height are unsigned), so the
        // /64 and *85 wrap/divide as unsigned. Mirror that exactly for crafted dims
        // whose product exceeds 2^31 (signed /64 of a negative would diverge).
        let pixels = ((width as u32).wrapping_mul(height as u32) / 64).wrapping_mul(85) as i32;
        let tx = hunk(size_of::<texture_t>() as i32 + pixels) as *mut texture_t;
        *texlist.add(i) = tx;
        // name[16]
        copy_in(buf, mtoff, core::ptr::addr_of_mut!((*tx).name) as *mut u8, 16);
        (*tx).width = width as u32;
        (*tx).height = height as u32;
        for j in 0..MIPLEVELS {
            let ofs = rd_i32(buf, mtoff + 24 + j * 4);
            (*tx).offsets[j] =
                (ofs + size_of::<texture_t>() as i32 - 40 /*sizeof miptex_t*/) as u32;
        }
        // pixels immediately follow the structures
        copy_in(buf, mtoff + 40, tx.add(1) as *mut u8, pixels as usize);
        if buf.get(mtoff..mtoff + 3) == Some(b"sky") {
            R_InitSky(tx);
        }
    }

    // sequence the animations
    for i in 0..nummiptex as usize {
        let tx = *texlist.add(i);
        if tx.is_null() || (*tx).name[0] != b'+' as c_char {
            continue;
        }
        if !(*tx).anim_next.is_null() {
            continue;
        }
        let mut anims: [*mut texture_t; 10] = [core::ptr::null_mut(); 10];
        let mut altanims: [*mut texture_t; 10] = [core::ptr::null_mut(); 10];
        let mut max;
        let mut altmax;
        let c1 = (*tx).name[1] as u8;
        let mut mx = c1 as i32;
        if (b'a'..=b'z').contains(&(mx as u8)) {
            mx -= ('a' as i32) - ('A' as i32);
        }
        if (b'0'..=b'9').contains(&(mx as u8)) {
            mx -= '0' as i32;
            altmax = 0i32;
            anims[mx as usize] = tx;
            max = mx + 1;
        } else if (b'A'..=b'J').contains(&(mx as u8)) {
            altmax = mx - ('A' as i32);
            max = 0;
            altanims[altmax as usize] = tx;
            altmax += 1;
        } else {
            Sys_Error(b"Bad animating texture\0".as_ptr() as *const c_char);
            return;
        }

        for j in (i + 1)..nummiptex as usize {
            let tx2 = *texlist.add(j);
            if tx2.is_null() || (*tx2).name[0] != b'+' as c_char {
                continue;
            }
            // strcmp(tx2->name+2, tx->name+2)
            if !name_eq_from2(&(*tx2).name, &(*tx).name) {
                continue;
            }
            let mut num = (*tx2).name[1] as u8 as i32;
            if (b'a'..=b'z').contains(&(num as u8)) {
                num -= ('a' as i32) - ('A' as i32);
            }
            if (b'0'..=b'9').contains(&(num as u8)) {
                num -= '0' as i32;
                anims[num as usize] = tx2;
                if num + 1 > max {
                    max = num + 1;
                }
            } else if (b'A'..=b'J').contains(&(num as u8)) {
                num -= 'A' as i32;
                altanims[num as usize] = tx2;
                if num + 1 > altmax {
                    altmax = num + 1;
                }
            } else {
                Sys_Error(b"Bad animating texture\0".as_ptr() as *const c_char);
            }
        }

        for j in 0..max as usize {
            let tx2 = anims[j];
            if tx2.is_null() {
                Sys_Error(b"Missing frame of animation\0".as_ptr() as *const c_char);
            }
            (*tx2).anim_total = max * ANIM_CYCLE;
            (*tx2).anim_min = j as i32 * ANIM_CYCLE;
            (*tx2).anim_max = (j as i32 + 1) * ANIM_CYCLE;
            (*tx2).anim_next = anims[(j + 1) % max as usize];
            if altmax != 0 {
                (*tx2).alternate_anims = altanims[0];
            }
        }
        for j in 0..altmax as usize {
            let tx2 = altanims[j];
            if tx2.is_null() {
                Sys_Error(b"Missing frame of animation\0".as_ptr() as *const c_char);
            }
            (*tx2).anim_total = altmax * ANIM_CYCLE;
            (*tx2).anim_min = j as i32 * ANIM_CYCLE;
            (*tx2).anim_max = (j as i32 + 1) * ANIM_CYCLE;
            (*tx2).anim_next = altanims[(j + 1) % altmax as usize];
            if max != 0 {
                (*tx2).alternate_anims = anims[0];
            }
        }
    }
}

/// strcmp(a+2, b+2) == 0 over the 16-byte name fields
unsafe fn name_eq_from2(a: &[c_char; 16], b: &[c_char; 16]) -> bool {
    for k in 2..16 {
        let ca = a[k] as u8;
        let cb = b[k] as u8;
        if ca != cb {
            return false;
        }
        if ca == 0 {
            return true;
        }
    }
    true
}

unsafe fn load_lump_bytes(buf: &[u8], l: (usize, usize), field: *mut *mut u8) {
    if l.1 == 0 {
        *field = core::ptr::null_mut();
        return;
    }
    let out = hunk(l.1 as i32);
    copy_in(buf, l.0, out, l.1);
    *field = out;
}

unsafe fn load_planes(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_PLANE != 0);
    let count = l.1 / D_PLANE;
    let out = hunk(hunk_count_bytes(count * 2, size_of::<mplane_t>())) as *mut mplane_t; // 2x like C
    (*m).planes = out;
    (*m).numplanes = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_PLANE;
        let p = out.add(i);
        let mut bits = 0i32;
        for j in 0..3 {
            let n = rd_f32(buf, o + j * 4);
            (*p).normal[j] = n;
            if n < 0.0 {
                bits |= 1 << j;
            }
        }
        (*p).dist = rd_f32(buf, o + 12);
        (*p).type_ = rd_i32(buf, o + 16) as u8;
        (*p).signbits = bits as u8;
    }
}

unsafe fn load_texinfo(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_TEXINFO != 0);
    let count = l.1 / D_TEXINFO;
    let out = hunk(hunk_count_bytes(count, size_of::<mtexinfo_t>())) as *mut mtexinfo_t;
    (*m).texinfo = out;
    (*m).numtexinfo = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_TEXINFO;
        let t = out.add(i);
        for j in 0..8 {
            let row = j / 4;
            let col = j % 4;
            (*t).vecs[row][col] = rd_f32(buf, o + j * 4);
        }
        // Length reads only the first 3 of the float[4] rows
        let v0 = [(*t).vecs[0][0], (*t).vecs[0][1], (*t).vecs[0][2]];
        let v1 = [(*t).vecs[1][0], (*t).vecs[1][1], (*t).vecs[1][2]];
        let len1 = crate::math::Length(&v0);
        let len2 = crate::math::Length(&v1);
        let len = (len1 + len2) / 2.0;
        (*t).mipadjust = if len < 0.32 {
            4.0
        } else if len < 0.49 {
            3.0
        } else if len < 0.99 {
            2.0
        } else {
            1.0
        };
        let miptex = rd_i32(buf, o + 32);
        (*t).flags = rd_i32(buf, o + 36);
        if (*m).textures.is_null() {
            (*t).texture = r_notexture_mip;
            (*t).flags = 0;
        } else {
            if miptex >= (*m).numtextures {
                Sys_Error(b"miptex >= loadmodel->numtextures\0".as_ptr() as *const c_char);
            }
            (*t).texture = *(*m).textures.add(miptex as usize);
            if (*t).texture.is_null() {
                (*t).texture = r_notexture_mip;
                (*t).flags = 0;
            }
        }
    }
}

unsafe fn calc_surface_extents(m: *mut model_t, s: *mut msurface_t) {
    let mut mins = [999999.0f32; 2];
    let mut maxs = [-99999.0f32; 2];
    let tex = (*s).texinfo;
    for i in 0..(*s).numedges {
        let e = *(*m).surfedges.add(((*s).firstedge + i) as usize);
        let v = if e >= 0 {
            &(*(*m).vertexes.add((*(*m).edges.add(e as usize)).v[0] as usize))
        } else {
            &(*(*m).vertexes.add((*(*m).edges.add((-e) as usize)).v[1] as usize))
        };
        for j in 0..2 {
            let val = v.position[0] * (*tex).vecs[j][0]
                + v.position[1] * (*tex).vecs[j][1]
                + v.position[2] * (*tex).vecs[j][2]
                + (*tex).vecs[j][3];
            if val < mins[j] {
                mins[j] = val;
            }
            if val > maxs[j] {
                maxs[j] = val;
            }
        }
    }
    for i in 0..2 {
        let bmin = (mins[i] as f64 / 16.0).floor() as i32;
        let bmax = (maxs[i] as f64 / 16.0).ceil() as i32;
        (*s).texturemins[i] = (bmin * 16) as i16;
        (*s).extents[i] = ((bmax - bmin) * 16) as i16;
        if (*tex).flags & TEX_SPECIAL == 0 && (*s).extents[i] > 256 {
            Sys_Error(b"Bad surface extents\0".as_ptr() as *const c_char);
        }
    }
}

/// D-MDL-6: per-face load-time index validation, extracted for testability.
/// Returns the Sys_Error message (NUL-terminated) for the first violated
/// bound, or None when every file-supplied index in the face is in range.
/// Checks: planenum/texinfo against the plane/texinfo arrays, the surfedge
/// window against the surfedges array, every edge index against the edges
/// array (with the negative-edge convention, i32::MIN negation done in i64),
/// every edge's two vertex indices against the vertexes array, and lightofs
/// (only the -1 sentinel may be negative — any other negative value wrapped
/// to a huge usize offset below the lightdata block).
unsafe fn face_indices_error(
    m: *const model_t,
    planenum: i32,
    texnum: i32,
    firstedge: i32,
    numedges: i32,
    lightofs: i32,
) -> Option<&'static [u8]> {
    if (planenum as i64) < 0
        || (planenum as i64) >= (*m).numplanes as i64
        || (texnum as i64) < 0
        || (texnum as i64) >= (*m).numtexinfo as i64
    {
        return Some(b"Mod_LoadBSPModel: bad face plane/texinfo index\0");
    }
    let firstedge = firstedge as i64;
    let nedges = numedges as i64;
    if firstedge < 0 || firstedge + nedges > (*m).numsurfedges as i64 {
        return Some(b"Mod_LoadBSPModel: bad face edge range\0");
    }
    for i in 0..nedges {
        let e = *(*m).surfedges.add((firstedge + i) as usize) as i64;
        // widen before negating: e == i32::MIN must not overflow
        let ei = if e >= 0 { e } else { -e };
        if ei >= (*m).numedges as i64 {
            return Some(b"Mod_LoadBSPModel: bad face edge index\0");
        }
        let v0 = (*(*m).edges.add(ei as usize)).v[0] as i64;
        let v1 = (*(*m).edges.add(ei as usize)).v[1] as i64;
        if v0 < 0
            || v0 >= (*m).numvertexes as i64
            || v1 < 0
            || v1 >= (*m).numvertexes as i64
        {
            return Some(b"Mod_LoadBSPModel: bad face vertex index\0");
        }
    }
    if lightofs < -1 {
        return Some(b"Mod_LoadBSPModel: bad face lightofs\0");
    }
    None
}

unsafe fn load_faces(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_FACE != 0);
    let count = l.1 / D_FACE;
    let out = hunk(hunk_count_bytes(count, size_of::<msurface_t>())) as *mut msurface_t;
    (*m).surfaces = out;
    (*m).numsurfaces = count as i32;
    for sn in 0..count {
        let o = l.0 + sn * D_FACE;
        let s = out.add(sn);
        (*s).firstedge = rd_i32(buf, o + 4);
        (*s).numedges = rd_i16(buf, o + 8);
        (*s).flags = 0;
        let planenum = rd_i16(buf, o);
        let side = rd_i16(buf, o + 2);
        if side != 0 {
            (*s).flags |= SURF_PLANEBACK;
        }
        // D-MDL-6: validate this face's indices before any deref. The
        // file-driven planenum/texinfo/surfedge/edge/vertex indices used to be
        // dereferenced right here — during load, BEFORE the full validator
        // runs at the end of mod_load_bspmodel — so a hostile .bsp took a
        // wild deref/SEGV inside load_faces. Clean Sys_Error instead;
        // identical behavior for valid maps (same predicates, checked earlier).
        let lightofs = rd_i32(buf, o + 16);
        if let Some(w) = face_indices_error(
            m,
            planenum,
            rd_i16(buf, o + 10),
            (*s).firstedge,
            (*s).numedges,
            lightofs,
        ) {
            Sys_Error(w.as_ptr() as *const c_char);
        }
        (*s).plane = (*m).planes.add(planenum as usize);
        (*s).texinfo = (*m).texinfo.add(rd_i16(buf, o + 10) as usize);
        calc_surface_extents(m, s);
        for i in 0..MAXLIGHTMAPS {
            (*s).styles[i] = buf[o + 12 + i];
        }
        if lightofs == -1 {
            (*s).samples = core::ptr::null_mut();
        } else {
            (*s).samples = (*m).lightdata.add(lightofs as usize);
        }
        let texname = &(*(*(*s).texinfo).texture).name;
        if name_starts(texname, b"sky") {
            (*s).flags |= SURF_DRAWSKY | SURF_DRAWTILED;
            continue;
        }
        if name_starts(texname, b"*") {
            (*s).flags |= SURF_DRAWTURB | SURF_DRAWTILED;
            for i in 0..2 {
                (*s).extents[i] = 16384;
                (*s).texturemins[i] = -8192;
            }
            continue;
        }
    }
}

unsafe fn name_starts(name: &[c_char; 16], prefix: &[u8]) -> bool {
    for (k, &p) in prefix.iter().enumerate() {
        if name[k] as u8 != p {
            return false;
        }
    }
    true
}

unsafe fn set_parent(node: *mut mnode_t, parent: *mut mnode_t) {
    (*node).parent = parent;
    if (*node).contents < 0 {
        return;
    }
    set_parent((*node).children[0], node);
    set_parent((*node).children[1], node);
}

unsafe fn load_nodes(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_NODE != 0);
    let count = l.1 / D_NODE;
    let out = hunk(hunk_count_bytes(count, size_of::<mnode_t>())) as *mut mnode_t;
    (*m).nodes = out;
    (*m).numnodes = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_NODE;
        let n = out.add(i);
        // dnode_t: planenum@0, children[2]@4, mins[3]@8, maxs[3]@14, firstface@20, numfaces@22
        for j in 0..3 {
            (*n).minmaxs[j] = rd_i16(buf, o + 8 + j * 2) as i16;
            (*n).minmaxs[3 + j] = rd_i16(buf, o + 14 + j * 2) as i16;
        }
        let p = rd_i32(buf, o);
        (*n).plane = (*m).planes.add(p as usize);
        (*n).firstsurface = rd_u16(buf, o + 20);
        (*n).numsurfaces = rd_u16(buf, o + 22);
        for j in 0..2 {
            let c = rd_i16(buf, o + 4 + j * 2);
            (*n).children[j] = if c >= 0 {
                (*m).nodes.add(c as usize)
            } else {
                (*m).leafs.add((-1 - c) as usize) as *mut mnode_t
            };
        }
    }
    // set_parent is deferred to after validate_bsp_refs (see mod_load_bspmodel):
    // a hostile cyclic node tree would recurse forever here.
}

unsafe fn load_leafs(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_LEAF != 0);
    let count = l.1 / D_LEAF;
    // Every PVS consumer sizes its buffer to MAX_MAP_LEAFS/8 (Mod_DecompressVis'
    // static row buffer, sv_main's FATPVS) — C had no load-time check and a
    // hostile BSP with more leaves silently overflowed those statics. Refuse
    // the map up front instead; 8192 is qbsp's own hard limit, so no real map
    // ever trips this.
    if count > 8192 {
        Sys_Error(b"Mod_LoadLeafs: %i leafs exceeds MAX_MAP_LEAFS (8192)\0".as_ptr()
            as *const c_char, count as c_int);
    }
    let out = hunk(hunk_count_bytes(count, size_of::<mleaf_t>())) as *mut mleaf_t;
    (*m).leafs = out;
    (*m).numleafs = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_LEAF;
        let lf = out.add(i);
        // dleaf_t: contents@0, visofs@4, mins[3]@8, maxs[3]@14, firstmark@20, nummark@22, ambient[4]@24
        for j in 0..3 {
            (*lf).minmaxs[j] = rd_i16(buf, o + 8 + j * 2) as i16;
            (*lf).minmaxs[3 + j] = rd_i16(buf, o + 14 + j * 2) as i16;
        }
        (*lf).contents = rd_i32(buf, o);
        // C reads these via LittleShort (signed short), not unsigned: for values
        // >= 0x8000 the index/count is negative, matching the signed `mins`/`maxs`
        // reads two lines up. Use rd_i16 so oversized/crafted maps stay byte-exact.
        (*lf).firstmarksurface = (*m).marksurfaces.offset(rd_i16(buf, o + 20) as isize);
        (*lf).nummarksurfaces = rd_i16(buf, o + 22);
        let visofs = rd_i32(buf, o + 4);
        (*lf).compressed_vis = if visofs == -1 {
            core::ptr::null_mut()
        } else {
            (*m).visdata.add(visofs as usize)
        };
        (*lf).efrags = core::ptr::null_mut();
        for j in 0..4 {
            (*lf).ambient_sound_level[j] = buf[o + 24 + j];
        }
    }
}

unsafe fn load_clipnodes(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_CLIPNODE != 0);
    let count = l.1 / D_CLIPNODE;
    let out = hunk(hunk_count_bytes(count, size_of::<dclipnode_t>())) as *mut dclipnode_t;
    (*m).clipnodes = out;
    (*m).numclipnodes = count as i32;

    let planes = (*m).planes;
    for (hi, mins, maxs) in [
        (1usize, [-16.0f32, -16.0, -24.0], [16.0f32, 16.0, 32.0]),
        (2usize, [-32.0f32, -32.0, -24.0], [32.0f32, 32.0, 64.0]),
    ] {
        let h: *mut hull_t = core::ptr::addr_of_mut!((*m).hulls[hi]);
        (*h).clipnodes = out;
        (*h).firstclipnode = 0;
        (*h).lastclipnode = count as i32 - 1;
        (*h).planes = planes;
        (*h).clip_mins = mins;
        (*h).clip_maxs = maxs;
    }

    for i in 0..count {
        let o = l.0 + i * D_CLIPNODE;
        (*out.add(i)).planenum = rd_i32(buf, o);
        (*out.add(i)).children[0] = rd_i16(buf, o + 4) as i16;
        (*out.add(i)).children[1] = rd_i16(buf, o + 6) as i16;
    }
}

unsafe fn make_hull0(m: *mut model_t) {
    let hull = core::ptr::addr_of_mut!((*m).hulls[0]);
    let inn = (*m).nodes;
    let count = (*m).numnodes;
    let out = hunk((count as usize * size_of::<dclipnode_t>()) as i32) as *mut dclipnode_t;
    (*hull).clipnodes = out;
    (*hull).firstclipnode = 0;
    (*hull).lastclipnode = count - 1;
    (*hull).planes = (*m).planes;
    for i in 0..count as usize {
        let innode = inn.add(i);
        let o = out.add(i);
        (*o).planenum = (*innode).plane.offset_from((*m).planes) as i32;
        for j in 0..2 {
            let child = (*innode).children[j];
            (*o).children[j] = if (*child).contents < 0 {
                (*child).contents as i16
            } else {
                child.offset_from((*m).nodes) as i16
            };
        }
    }
}

unsafe fn load_marksurfaces(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % 2 != 0);
    let count = l.1 / 2;
    let out = hunk(hunk_count_bytes(count, size_of::<*mut msurface_t>())) as *mut *mut msurface_t;
    (*m).marksurfaces = out;
    (*m).nummarksurfaces = count as i32;
    for i in 0..count {
        let j = rd_i16(buf, l.0 + i * 2);
        if j >= (*m).numsurfaces {
            Sys_Error(b"Mod_ParseMarksurfaces: bad surface number\0".as_ptr() as *const c_char);
        }
        *out.add(i) = (*m).surfaces.add(j as usize);
    }
}

unsafe fn load_submodels(buf: &[u8], m: *mut model_t, l: (usize, usize)) {
    funny_if(l.1 % D_MODEL != 0);
    let count = l.1 / D_MODEL;
    let out = hunk(hunk_count_bytes(count, size_of::<crate::ffi::dmodel_t>()))
        as *mut crate::ffi::dmodel_t;
    (*m).submodels = out;
    (*m).numsubmodels = count as i32;
    for i in 0..count {
        let o = l.0 + i * D_MODEL;
        let d = out.add(i);
        for j in 0..3 {
            (*d).mins[j] = rd_f32(buf, o + j * 4) - 1.0;
            (*d).maxs[j] = rd_f32(buf, o + 12 + j * 4) + 1.0;
            (*d).origin[j] = rd_f32(buf, o + 24 + j * 4);
        }
        for j in 0..MAX_MAP_HULLS {
            (*d).headnode[j] = rd_i32(buf, o + 36 + j * 4);
        }
        (*d).visleafs = rd_i32(buf, o + 52);
        (*d).firstface = rd_i32(buf, o + 56);
        (*d).numfaces = rd_i32(buf, o + 60);
    }
}

fn radius_from_bounds(mins: &[f32; 3], maxs: &[f32; 3]) -> f32 {
    let mut corner = [0.0f32; 3];
    for i in 0..3 {
        corner[i] = if (mins[i] as f64).abs() > (maxs[i] as f64).abs() {
            (mins[i] as f64).abs() as f32
        } else {
            (maxs[i] as f64).abs() as f32
        };
    }
    crate::math::Length(&corner)
}

/// Entry for the brush cluster. `buf` is the whole .bsp file image.
pub unsafe fn load_brush_model(mod_: *mut model_t, buf: &[u8]) {
    (*mod_).type_ = MOD_BRUSH;
    let version = rd_i32(buf, 0);
    if version != BSPVERSION {
        Sys_Error(
            b"Mod_LoadBrushModel: %s has wrong version number (%i should be %i)\0".as_ptr()
                as *const c_char,
            core::ptr::addr_of!((*mod_).name) as *const c_char,
            version,
            BSPVERSION,
        );
    }
    // header is little-endian-swapped in place by C; identity on this target.

    load_vertexes(buf, mod_, lump(buf, 3)); // LUMP_VERTEXES
    load_edges(buf, mod_, lump(buf, 12)); // LUMP_EDGES
    load_surfedges(buf, mod_, lump(buf, 13)); // LUMP_SURFEDGES
    load_textures(buf, mod_, lump(buf, 2)); // LUMP_TEXTURES
    load_lump_bytes(buf, lump(buf, 8), core::ptr::addr_of_mut!((*mod_).lightdata)); // LIGHTING
    load_planes(buf, mod_, lump(buf, 1)); // LUMP_PLANES
    load_texinfo(buf, mod_, lump(buf, 6)); // LUMP_TEXINFO
    load_faces(buf, mod_, lump(buf, 7)); // LUMP_FACES
    load_marksurfaces(buf, mod_, lump(buf, 11)); // LUMP_MARKSURFACES
    load_lump_bytes(buf, lump(buf, 4), core::ptr::addr_of_mut!((*mod_).visdata)); // VISIBILITY
    load_leafs(buf, mod_, lump(buf, 10)); // LUMP_LEAFS
    load_nodes(buf, mod_, lump(buf, 5)); // LUMP_NODES
    load_clipnodes(buf, mod_, lump(buf, 9)); // LUMP_CLIPNODES
    load_lump_bytes(buf, lump(buf, 0), core::ptr::addr_of_mut!((*mod_).entities) as *mut *mut u8); // ENTITIES
    load_submodels(buf, mod_, lump(buf, 14)); // LUMP_MODELS

    make_hull0(mod_);

    // D-MDL-5 (audit fix): validate every BSP cross-reference before the tree
    // is traversed. Vanilla trusted all of these; a hostile map could make
    // rendering/collision walk far out of bounds (and make set_parent recurse
    // forever). Refuse the map instead. Legit maps pass untouched.
    // See DEVIATIONS.md.
    if let Some((what, i)) = validate_bsp_refs(mod_) {
        Sys_Error(
            b"Mod_LoadBSPModel: corrupt %s reference %i\0".as_ptr() as *const c_char,
            what.as_ptr() as *const c_char,
            i,
        );
    }
    if (*mod_).numnodes > 0 {
        set_parent((*mod_).nodes, core::ptr::null_mut());
    }

    (*mod_).numframes = 2;
    (*mod_).flags = 0;

    // set up the submodels
    let mut mod_ = mod_;
    let numsubmodels = (*mod_).numsubmodels;
    for i in 0..numsubmodels {
        let bm = (*mod_).submodels.add(i as usize);
        // D-MDL-5: per-submodel header references are attacker-controlled
        // header data too — check the face range and hull headnodes before
        // they are copied into the hulls.
        if (*bm).firstface < 0
            || (*bm).numfaces < 0
            || ((*bm).firstface as i64 + (*bm).numfaces as i64) > (*mod_).numsurfaces as i64
        {
            Sys_Error(
                b"Mod_LoadBSPModel: corrupt submodel face range\0".as_ptr() as *const c_char,
            );
        }
        for j in 0..MAX_MAP_HULLS {
            let hn = (*bm).headnode[j];
            // hull[0] indexes the nodes array (make_hull0), hulls 1..3 the
            // clipnodes. -1 is tolerated as an empty hull.
            let bound = if j == 0 {
                (*mod_).numnodes
            } else {
                (*mod_).numclipnodes
            };
            if hn != -1 && (hn < 0 || hn >= bound) {
                Sys_Error(
                    b"Mod_LoadBSPModel: corrupt hull %i headnode %i\0".as_ptr() as *const c_char,
                    j,
                    hn,
                );
            }
        }
        (*mod_).hulls[0].firstclipnode = (*bm).headnode[0];
        for j in 1..MAX_MAP_HULLS {
            (*mod_).hulls[j].firstclipnode = (*bm).headnode[j];
            (*mod_).hulls[j].lastclipnode = (*mod_).numclipnodes - 1;
        }
        (*mod_).firstmodelsurface = (*bm).firstface;
        (*mod_).nummodelsurfaces = (*bm).numfaces;
        (*mod_).maxs = (*bm).maxs;
        (*mod_).mins = (*bm).mins;
        (*mod_).radius = radius_from_bounds(&(*mod_).mins, &(*mod_).maxs);
        // D-MDL-1 (audit fix, critical): load_leafs refuses maps with more
        // than 8192 leafs, but the per-submodel visleafs field bypassed that
        // guard and Mod_DecompressVis sizes its row from numleafs — a hostile
        // header value overflowed the 1024-byte static. Clamp to the same
        // bound and refuse negatives. Legit maps are unaffected.
        // See DEVIATIONS.md.
        let visleafs = (*bm).visleafs;
        (*mod_).numleafs = if visleafs < 0 {
            0
        } else if visleafs > 8192 {
            8192
        } else {
            visleafs
        };

        if i < numsubmodels - 1 {
            // sprintf(name, "*%i", i+1); loadmodel = Mod_FindName(name); *loadmodel = *mod; ...
            let mut name = [0u8; 10];
            let s = format_submodel_name(&mut name, i + 1);
            let next = Mod_FindName(s.as_ptr() as *const c_char);
            *next = *mod_;
            copy_in_name(&mut (*next).name, s);
            mod_ = next;
        }
    }
}

/// writes "*<n>\0" into `buf`, returns the bytes incl. NUL
fn format_submodel_name(buf: &mut [u8; 10], n: i32) -> &[u8] {
    buf[0] = b'*';
    let mut len = 1;
    // n is small and positive here
    let digits = n.to_string();
    for (k, b) in digits.bytes().enumerate() {
        buf[1 + k] = b;
        len = 2 + k;
    }
    buf[len] = 0;
    &buf[..=len]
}

unsafe fn copy_in_name(dst: &mut [c_char; 64], src: &[u8]) {
    for (k, &b) in src.iter().enumerate() {
        dst[k] = b as c_char;
    }
}

// =============================== orchestration ===============================
//
// The model pool, dispatch, cache and PVS helpers. These manage stateful pool /
// cache lifecycle (Cache_*, file I/O) that is ultimately validated at runtime;
// the pure helpers (Mod_DecompressVis, Mod_PointInLeaf) are diff-tested.

#[cfg(feature = "engine")]
#[inline]
unsafe fn name_eq(a: *const c_char, b: *const c_char) -> bool {
    let mut i = 0isize;
    loop {
        let ca = *a.offset(i) as u8;
        let cb = *b.offset(i) as u8;
        if ca != cb {
            return false;
        }
        if ca == 0 {
            return true;
        }
        i += 1;
    }
}

#[cfg(feature = "engine")]
unsafe fn mod_pool() -> *mut model_t {
    core::ptr::addr_of_mut!(mod_known) as *mut model_t
}

#[cfg(feature = "engine")]
/// Mod_DecompressVis — RLE-expand a leaf's PVS into a static buffer.
unsafe fn mod_decompress_vis(inp: *mut u8, model: *mut model_t) -> *mut u8 {
    let out0 = core::ptr::addr_of_mut!(MOD_NOVIS) as *mut u8; // reuse a sized static below
    // C uses a private static `decompressed[MAX_MAP_LEAFS/8]`; keep our own.
    static mut DECOMPRESSED: [u8; NOVIS_BYTES] = [0; NOVIS_BYTES];
    let _ = out0;
    let row = ((*model).numleafs + 7) >> 3;
    let dec = core::ptr::addr_of_mut!(DECOMPRESSED) as *mut u8;
    let mut out = dec;

    if inp.is_null() {
        let mut r = row;
        while r != 0 {
            *out = 0xff;
            out = out.add(1);
            r -= 1;
        }
        return dec;
    }

    let mut inp = inp;
    // D-MDL-2 (audit fix): C wrote past the static row buffer when a hostile
    // PVS stream contained a long zero-run near the end (the overflow check
    // ran only AFTER each run) and when row itself was oversized (closed by
    // the D-MDL-1 visleafs clamp). Cap every write at the row end; excess
    // bytes are dropped — PVS output for legit maps is unchanged.
    // See DEVIATIONS.md.
    let row_end = dec.add(row as usize); // row <= NOVIS_BYTES after D-MDL-1
    loop {
        if (out as usize - dec as usize) >= row as usize {
            break;
        }
        if *inp != 0 {
            *out = *inp;
            out = out.add(1);
            inp = inp.add(1);
            if (out as usize - dec as usize) < row as usize {
                continue;
            } else {
                break;
            }
        }
        let mut c = *inp.add(1) as i32;
        inp = inp.add(2);
        while c != 0 {
            if out == row_end {
                break;
            }
            *out = 0;
            out = out.add(1);
            c -= 1;
        }
        if (out as usize - dec as usize) >= row as usize {
            break;
        }
    }
    dec
}

#[cfg(feature = "engine")]
unsafe fn mod_point_in_leaf(p: *const f32, model: *mut model_t) -> *mut mleaf_t {
    if model.is_null() || (*model).nodes.is_null() {
        Sys_Error(b"Mod_PointInLeaf: bad model\0".as_ptr() as *const c_char);
    }
    let pp = &*(p as *const [f32; 3]);
    let mut node = (*model).nodes;
    loop {
        if (*node).contents < 0 {
            return node as *mut mleaf_t;
        }
        let plane = (*node).plane;
        let d = pp[0] * (*plane).normal[0] + pp[1] * (*plane).normal[1] + pp[2] * (*plane).normal[2]
            - (*plane).dist;
        node = if d > 0.0 {
            (*node).children[0]
        } else {
            (*node).children[1]
        };
    }
}

#[cfg(feature = "engine")]
unsafe fn mod_find_name(name: *const c_char) -> *mut model_t {
    if *name == 0 {
        Sys_Error(b"Mod_ForName: NULL name\0".as_ptr() as *const c_char);
    }
    let pool = mod_pool();
    let mut avail: *mut model_t = core::ptr::null_mut();
    let mut i = 0;
    while i < mod_numknown {
        let mod_ = pool.add(i as usize);
        if name_eq(core::ptr::addr_of!((*mod_).name) as *const c_char, name) {
            break;
        }
        if (*mod_).needload == NL_UNREFERENCED
            && (avail.is_null() || (*mod_).type_ != MOD_ALIAS_T)
        {
            avail = mod_;
        }
        i += 1;
    }

    let mod_;
    if i == mod_numknown {
        if mod_numknown == MAX_MOD_KNOWN as i32 {
            if !avail.is_null() {
                mod_ = avail;
                if (*mod_).type_ == MOD_ALIAS_T && !Cache_Check(core::ptr::addr_of_mut!((*mod_).cache)).is_null() {
                    Cache_Free(core::ptr::addr_of_mut!((*mod_).cache));
                }
            } else {
                Sys_Error(b"mod_numknown == MAX_MOD_KNOWN\0".as_ptr() as *const c_char);
                return core::ptr::null_mut();
            }
        } else {
            mod_ = pool.add(mod_numknown as usize);
            mod_numknown += 1;
        }
        strcpy_c(core::ptr::addr_of_mut!((*mod_).name) as *mut c_char, name);
        (*mod_).needload = NL_NEEDS_LOADED;
    } else {
        mod_ = pool.add(i as usize);
    }
    mod_
}

#[cfg(feature = "engine")]
unsafe fn strcpy_c(dst: *mut c_char, src: *const c_char) {
    let mut i = 0isize;
    loop {
        let b = *src.offset(i);
        *dst.offset(i) = b;
        if b == 0 {
            break;
        }
        i += 1;
    }
}

#[cfg(feature = "engine")]
unsafe fn mod_load_model(mod_: *mut model_t, crash: u32) -> *mut model_t {
    if (*mod_).type_ == MOD_ALIAS_T {
        if !Cache_Check(core::ptr::addr_of_mut!((*mod_).cache)).is_null() {
            (*mod_).needload = NL_PRESENT;
            return mod_;
        }
    } else if (*mod_).needload == NL_PRESENT {
        return mod_;
    }

    let mut stackbuf = [0u8; 1024];
    let buf = COM_LoadStackFile(
        core::ptr::addr_of!((*mod_).name) as *const c_char,
        stackbuf.as_mut_ptr() as *mut c_void,
        1024,
    ) as *mut u8;
    if buf.is_null() {
        if crash != 0 {
            Sys_Error(
                b"Mod_NumForName: %s not found\0".as_ptr() as *const c_char,
                core::ptr::addr_of!((*mod_).name) as *const c_char,
            );
        }
        return core::ptr::null_mut();
    }

    COM_FileBase(
        core::ptr::addr_of!((*mod_).name) as *const c_char,
        core::ptr::addr_of_mut!(LOADNAME) as *mut c_char,
    );
    loadmodel = mod_;
    (*mod_).needload = NL_PRESENT;

    // file image length for the bounds-checked loaders: COM_LoadStackFile set
    // com_filesize. The loaders read it via the export wrappers; here we pass a
    // slice over the loaded buffer.
    let len = com_filesize() as usize;
    let slice = core::slice::from_raw_parts(buf, len);
    let magic = i32::from_le_bytes([*buf, *buf.add(1), *buf.add(2), *buf.add(3)]);
    match magic {
        x if x == IDPOLYHEADER => load_alias_model(mod_, slice),
        x if x == IDSPRITEHEADER => load_sprite_model(mod_, slice),
        _ => load_brush_model(mod_, slice),
    }
    mod_
}

#[cfg(feature = "engine")]
extern "C" {
    #[link_name = "com_filesize"]
    static COM_FILESIZE: c_int;
}
#[cfg(feature = "engine")]
#[inline]
unsafe fn com_filesize() -> c_int {
    core::ptr::addr_of!(COM_FILESIZE).read()
}

// =============================== C ABI exports (promote) ===============================
#[cfg(feature = "engine")]
pub mod exports {
    use super::*;

    #[no_mangle]
    pub unsafe extern "C" fn Mod_Init() {
        core::ptr::write_bytes(core::ptr::addr_of_mut!(MOD_NOVIS) as *mut u8, 0xff, NOVIS_BYTES);
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_Extradata(mod_: *mut model_t) -> *mut c_void {
        let r = Cache_Check(core::ptr::addr_of_mut!((*mod_).cache));
        if !r.is_null() {
            return r;
        }
        mod_load_model(mod_, 1);
        if (*mod_).cache.data.is_null() {
            Sys_Error(b"Mod_Extradata: caching failed\0".as_ptr() as *const c_char);
        }
        (*mod_).cache.data
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_PointInLeaf(p: *const f32, model: *mut model_t) -> *mut mleaf_t {
        mod_point_in_leaf(p, model)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_DecompressVis(inp: *mut u8, model: *mut model_t) -> *mut u8 {
        mod_decompress_vis(inp, model)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_LeafPVS(leaf: *mut mleaf_t, model: *mut model_t) -> *mut u8 {
        if leaf as *mut crate::ffi::mnode_t as usize == (*model).leafs as usize {
            return core::ptr::addr_of_mut!(MOD_NOVIS) as *mut u8;
        }
        mod_decompress_vis((*leaf).compressed_vis, model)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_ClearAll() {
        let pool = mod_pool();
        for i in 0..mod_numknown {
            let m = pool.add(i as usize);
            (*m).needload = NL_UNREFERENCED;
            if (*m).type_ == MOD_SPRITE_T {
                (*m).cache.data = core::ptr::null_mut();
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_FindName(name: *const c_char) -> *mut model_t {
        mod_find_name(name)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_TouchModel(name: *const c_char) {
        let mod_ = mod_find_name(name);
        if (*mod_).needload == NL_PRESENT && (*mod_).type_ == MOD_ALIAS_T {
            Cache_Check(core::ptr::addr_of_mut!((*mod_).cache));
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_LoadModel(mod_: *mut model_t, crash: u32) -> *mut model_t {
        mod_load_model(mod_, crash)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_ForName(name: *const c_char, crash: u32) -> *mut model_t {
        let mod_ = mod_find_name(name);
        mod_load_model(mod_, crash)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Mod_Print() {
        Con_Printf(b"Cached models:\n\0".as_ptr() as *const c_char);
        let pool = mod_pool();
        for i in 0..mod_numknown {
            let m = pool.add(i as usize);
            Con_Printf(
                b"%8p : %s\0".as_ptr() as *const c_char,
                (*m).cache.data,
                core::ptr::addr_of!((*m).name) as *const c_char,
            );
            if (*m).needload & NL_UNREFERENCED != 0 {
                Con_Printf(b" (!R)\0".as_ptr() as *const c_char);
            }
            if (*m).needload & NL_NEEDS_LOADED != 0 {
                Con_Printf(b" (!P)\0".as_ptr() as *const c_char);
            }
            Con_Printf(b"\n\0".as_ptr() as *const c_char);
        }
    }

    // ---- format loaders (called by Mod_LoadModel, also externally) ----
    #[no_mangle]
    pub unsafe extern "C" fn Mod_LoadSpriteModel(mod_: *mut model_t, buffer: *mut c_void) {
        let buf = core::slice::from_raw_parts(buffer as *const u8, com_filesize() as usize);
        load_sprite_model(mod_, buf);
    }
    #[no_mangle]
    pub unsafe extern "C" fn Mod_LoadAliasModel(mod_: *mut model_t, buffer: *mut c_void) {
        let buf = core::slice::from_raw_parts(buffer as *const u8, com_filesize() as usize);
        load_alias_model(mod_, buf);
    }
    #[no_mangle]
    pub unsafe extern "C" fn Mod_LoadBrushModel(mod_: *mut model_t, buffer: *mut c_void) {
        let buf = core::slice::from_raw_parts(buffer as *const u8, com_filesize() as usize);
        load_brush_model(mod_, buf);
    }
}

/// D-MDL-5 (audit fix): BSP cross-reference validation, run once at the end
/// of load_brush_model before the tree is traversed. Vanilla trusted every
/// one of these references; a hostile map could make rendering/collision
/// walk far out of bounds or make set_parent recurse forever. Returns
/// `Some((what, index))` for the first violation, `None` when clean, so the
/// caller can `Sys_Error` and unit tests can drive it directly.
/// See DEVIATIONS.md.
unsafe fn validate_bsp_refs(m: *mut model_t) -> Option<(&'static [u8], i32)> {
    let nodes = (*m).nodes;
    let numnodes = (*m).numnodes as usize;
    let leafs = (*m).leafs;
    let numleafs = (*m).numleafs as usize;

    if numnodes > 0 {
        let n_base = nodes as usize;
        let n_end = n_base + numnodes * size_of::<mnode_t>();
        let l_base = leafs as usize;
        let l_end = l_base + numleafs * size_of::<mleaf_t>();
        // DFS from the root with a visited set: catches out-of-bounds children
        // AND cycles (which would hang set_parent / hull traversal forever).
        let mut visited = vec![0u8; numnodes];
        let mut stack: Vec<i32> = vec![0];
        while let Some(idx) = stack.pop() {
            if idx < 0 || idx as usize >= numnodes {
                return Some((b"node index\0", idx));
            }
            if visited[idx as usize] != 0 {
                return Some((b"node tree revisit\0", idx));
            }
            visited[idx as usize] = 1;
            let n = nodes.add(idx as usize);
            let p = (*n).plane as usize;
            if !(p >= (*m).planes as usize
                && p < (*m).planes as usize + (*m).numplanes as usize * size_of::<mplane_t>())
            {
                return Some((b"node plane\0", idx));
            }
            let fs = (*n).firstsurface as i64;
            if fs + (*n).numsurfaces as i64 > (*m).numsurfaces as i64 {
                return Some((b"node surface range\0", idx));
            }
            for j in 0..2 {
                let c = (*n).children[j] as usize;
                if c >= n_base && c < n_end {
                    stack.push(((c - n_base) / size_of::<mnode_t>()) as i32);
                } else if c >= l_base && c < l_end {
                    // leaf child: terminal, membership is the check
                } else {
                    return Some((b"node child\0", idx * 2 + j as i32));
                }
            }
        }
    }

    // edges -> vertexes
    for i in 0..(*m).numedges as usize {
        let ed = (*m).edges.add(i);
        for k in 0..2 {
            if (*ed).v[k] as usize >= (*m).numvertexes as usize {
                return Some((b"edge vertex\0", (*ed).v[k] as i32));
            }
        }
    }

    // surfaces -> planes, texinfo, surfedges
    for i in 0..(*m).numsurfaces as usize {
        let s = (*m).surfaces.add(i);
        let p = (*s).plane as usize;
        if !(p >= (*m).planes as usize
            && p < (*m).planes as usize + (*m).numplanes as usize * size_of::<mplane_t>())
        {
            return Some((b"surface plane\0", i as i32));
        }
        let t = (*s).texinfo as usize;
        if !(t >= (*m).texinfo as usize
            && t < (*m).texinfo as usize + (*m).numtexinfo as usize * size_of::<mtexinfo_t>())
        {
            return Some((b"surface texinfo\0", i as i32));
        }
        let fe = (*s).firstedge;
        let ne = (*s).numedges;
        if fe < 0 || ne < 0 || fe as i64 + ne as i64 > (*m).numsurfedges as i64 {
            return Some((b"surface edge range\0", i as i32));
        }
        for k in 0..ne {
            let e = *(*m).surfedges.add((fe + k) as usize);
            if e < 0 {
                if -e > (*m).numedges {
                    return Some((b"surfedge index\0", e));
                }
            } else if e >= (*m).numedges {
                return Some((b"surfedge index\0", e));
            }
        }
    }

    // leafs -> marksurfaces, visdata
    let ms_base = (*m).marksurfaces as usize;
    let ms_end = ms_base + (*m).nummarksurfaces as usize * size_of::<*mut msurface_t>();
    for i in 0..numleafs {
        let lf = leafs.add(i);
        let fm = (*lf).firstmarksurface as usize;
        let nm = (*lf).nummarksurfaces;
        if nm < 0
            || fm < ms_base
            || fm as i64 + nm as i64 * size_of::<*mut msurface_t>() as i64 > ms_end as i64
        {
            return Some((b"leaf marksurface range\0", i as i32));
        }
        let cv = (*lf).compressed_vis;
        if !cv.is_null() && (cv as usize) < (*m).visdata as usize {
            return Some((b"leaf visdata\0", i as i32));
        }
    }

    // marksurfaces -> surfaces
    for i in 0..(*m).nummarksurfaces as usize {
        let ms = *(*m).marksurfaces.add(i) as usize;
        if !(ms >= (*m).surfaces as usize
            && ms < (*m).surfaces as usize + (*m).numsurfaces as usize * size_of::<msurface_t>())
        {
            return Some((b"marksurface\0", i as i32));
        }
    }

    // clipnodes -> planes (negative children are contents values, not indices)
    for i in 0..(*m).numclipnodes as usize {
        let cn = (*m).clipnodes.add(i);
        if (*cn).planenum as usize >= (*m).numplanes as usize {
            return Some((b"clipnode plane\0", i as i32));
        }
        for j in 0..2 {
            let c = (*cn).children[j] as i32;
            if c >= 0 && c >= (*m).numclipnodes {
                return Some((b"clipnode child\0", c));
            }
        }
    }

    None
}

#[cfg(all(test, feature = "engine"))]
mod hostile_bsp_tests {
    use super::*;

    fn clean_model(
        nodes: &mut [mnode_t],
        leafs: &mut [mleaf_t],
        planes: &mut [mplane_t],
    ) -> model_t {
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.nodes = nodes.as_mut_ptr();
        m.numnodes = nodes.len() as i32;
        m.leafs = leafs.as_mut_ptr();
        m.numleafs = leafs.len() as i32;
        m.planes = planes.as_mut_ptr();
        m.numplanes = planes.len() as i32;
        m.visdata = [0u8; 16].as_mut_ptr();
        m
    }

    #[test]
    fn clean_minimal_tree_passes() {
        let mut nodes = [unsafe { core::mem::zeroed::<mnode_t>() }];
        let mut leafs = [
            unsafe { core::mem::zeroed::<mleaf_t>() },
            unsafe { core::mem::zeroed::<mleaf_t>() },
        ];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        nodes[0].plane = planes.as_mut_ptr();
        nodes[0].children[0] = leafs.as_mut_ptr() as *mut mnode_t;
        nodes[0].children[1] = (&mut leafs[1] as *mut mleaf_t) as *mut mnode_t;
        let mut m = clean_model(&mut nodes, &mut leafs, &mut planes);
        assert!(unsafe { validate_bsp_refs(&mut m) }.is_none());
    }

    #[test]
    fn node_child_oob_detected() {
        let mut nodes = [unsafe { core::mem::zeroed::<mnode_t>() }];
        let mut leafs = [unsafe { core::mem::zeroed::<mleaf_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        nodes[0].plane = planes.as_mut_ptr();
        // wild child far past the leaf array (safe arithmetic, still OOB)
        let wild = (leafs.as_ptr() as usize) + 32767 * size_of::<mleaf_t>();
        nodes[0].children[0] = wild as *mut mnode_t;
        let mut m = clean_model(&mut nodes, &mut leafs, &mut planes);
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"node child")));
    }

    #[test]
    fn node_cycle_detected() {
        let mut nodes = [
            unsafe { core::mem::zeroed::<mnode_t>() },
            unsafe { core::mem::zeroed::<mnode_t>() },
        ];
        let mut leafs = [unsafe { core::mem::zeroed::<mleaf_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        for n in nodes.iter_mut() {
            n.plane = planes.as_mut_ptr();
        }
        nodes[0].children[0] = &mut nodes[1] as *mut mnode_t;
        nodes[0].children[1] = leafs.as_mut_ptr() as *mut mnode_t;
        nodes[1].children[0] = nodes.as_mut_ptr(); // cycle back to root
        nodes[1].children[1] = leafs.as_mut_ptr() as *mut mnode_t;
        let mut m = clean_model(&mut nodes, &mut leafs, &mut planes);
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"node tree revisit")));
    }

    #[test]
    fn surface_texinfo_oob_detected() {
        let mut surfaces = [unsafe { core::mem::zeroed::<msurface_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.planes = planes.as_mut_ptr();
        m.numplanes = 1;
        m.surfaces = surfaces.as_mut_ptr();
        m.numsurfaces = 1;
        surfaces[0].plane = planes.as_mut_ptr();
        surfaces[0].texinfo = 0x1 as *mut mtexinfo_t; // wild
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"surface texinfo")));
    }

    #[test]
    fn surfedge_index_oob_detected() {
        let mut surfaces = [unsafe { core::mem::zeroed::<msurface_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut surfedges = [7i32]; // points past the (empty) edges array
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.planes = planes.as_mut_ptr();
        m.numplanes = 1;
        m.texinfo = texinfo.as_mut_ptr();
        m.numtexinfo = 1;
        m.surfaces = surfaces.as_mut_ptr();
        m.numsurfaces = 1;
        m.surfedges = surfedges.as_mut_ptr();
        m.numsurfedges = 1;
        m.numedges = 0;
        surfaces[0].plane = planes.as_mut_ptr();
        surfaces[0].texinfo = texinfo.as_mut_ptr();
        surfaces[0].firstedge = 0;
        surfaces[0].numedges = 1;
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"surfedge index")));
    }

    #[test]
    fn clipnode_child_oob_detected() {
        let mut clipnodes = [unsafe { core::mem::zeroed::<dclipnode_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.planes = planes.as_mut_ptr();
        m.numplanes = 1;
        m.clipnodes = clipnodes.as_mut_ptr();
        m.numclipnodes = 1;
        clipnodes[0].planenum = 0;
        clipnodes[0].children[0] = 5; // >= numclipnodes (1)
        clipnodes[0].children[1] = -1; // contents value: fine
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"clipnode child")));
    }

    #[test]
    fn leaf_marksurface_range_oob_detected() {
        let mut leafs = [unsafe { core::mem::zeroed::<mleaf_t>() }];
        let mut surfaces = [unsafe { core::mem::zeroed::<msurface_t>() }];
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut marks = [surfaces.as_mut_ptr()];
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.planes = planes.as_mut_ptr();
        m.numplanes = 1;
        m.texinfo = texinfo.as_mut_ptr();
        m.numtexinfo = 1;
        m.surfaces = surfaces.as_mut_ptr();
        m.numsurfaces = 1;
        surfaces[0].plane = planes.as_mut_ptr();
        surfaces[0].texinfo = texinfo.as_mut_ptr();
        m.marksurfaces = marks.as_mut_ptr();
        m.nummarksurfaces = 1;
        m.leafs = leafs.as_mut_ptr();
        m.numleafs = 1;
        // count 5 walks past the 1-entry marksurfaces array
        leafs[0].firstmarksurface = marks.as_mut_ptr();
        leafs[0].nummarksurfaces = 5;
        let v = unsafe { validate_bsp_refs(&mut m) };
        assert!(matches!(v, Some((w, _)) if w.starts_with(b"leaf marksurface range")));
    }

    // D-MDL-6: per-face load-time validation (face_indices_error). These
    // exercise the checks that now run BEFORE any deref during load_faces.
    fn face_model(
        planes: &mut [mplane_t],
        texinfo: &mut [mtexinfo_t],
        surfedges: &mut [i32],
        edges: &mut [medge_t],
        numvertexes: i32,
    ) -> model_t {
        let mut m: model_t = unsafe { core::mem::zeroed() };
        m.planes = planes.as_mut_ptr();
        m.numplanes = planes.len() as i32;
        m.texinfo = texinfo.as_mut_ptr();
        m.numtexinfo = texinfo.len() as i32;
        m.surfedges = surfedges.as_mut_ptr();
        m.numsurfedges = surfedges.len() as i32;
        m.edges = edges.as_mut_ptr();
        m.numedges = edges.len() as i32;
        m.numvertexes = numvertexes;
        m
    }

    #[test]
    fn face_indices_valid_case_passes() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        // -1 = "edge 1 reversed", so the edges array needs two entries
        let mut surfedges = [0i32, -1];
        let mut edges = [
            unsafe { core::mem::zeroed::<medge_t>() },
            unsafe { core::mem::zeroed::<medge_t>() },
        ];
        edges[0].v[0] = 0;
        edges[0].v[1] = 1;
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        assert!(unsafe { face_indices_error(&m, 0, 0, 0, 2, -1) }.is_none());
        // -1 is the only legal negative lightofs; a non-negative one is fine
        assert!(unsafe { face_indices_error(&m, 0, 0, 0, 2, 0) }.is_none());
    }

    #[test]
    fn face_bad_planenum_detected() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut surfedges = [0i32];
        let mut edges = [unsafe { core::mem::zeroed::<medge_t>() }];
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        let e = unsafe { face_indices_error(&m, 1, 0, 0, 1, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face plane")));
        let e = unsafe { face_indices_error(&m, 0, 1, 0, 1, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face plane")));
    }

    #[test]
    fn face_bad_edge_range_detected() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut surfedges = [0i32];
        let mut edges = [unsafe { core::mem::zeroed::<medge_t>() }];
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        // 2 edges starting at 0 walks past the 1-entry surfedges array
        let e = unsafe { face_indices_error(&m, 0, 0, 0, 2, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face edge range")));
    }

    #[test]
    fn face_bad_edge_index_and_imin_detected() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        // a plain OOB edge index and the i32::MIN negation case
        let mut surfedges = [7i32];
        let mut edges = [unsafe { core::mem::zeroed::<medge_t>() }];
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        let e = unsafe { face_indices_error(&m, 0, 0, 0, 1, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face edge index")));
        surfedges[0] = i32::MIN;
        let e = unsafe { face_indices_error(&m, 0, 0, 0, 1, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face edge index")));
    }

    #[test]
    fn face_bad_vertex_index_detected() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut surfedges = [0i32];
        let mut edges = [unsafe { core::mem::zeroed::<medge_t>() }];
        edges[0].v[0] = 0;
        edges[0].v[1] = 9; // >= numvertexes (2)
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        let e = unsafe { face_indices_error(&m, 0, 0, 0, 1, -1) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face vertex index")));
    }

    #[test]
    fn face_bad_lightofs_detected() {
        let mut planes = [unsafe { core::mem::zeroed::<mplane_t>() }];
        let mut texinfo = [unsafe { core::mem::zeroed::<mtexinfo_t>() }];
        let mut surfedges = [0i32];
        let mut edges = [unsafe { core::mem::zeroed::<medge_t>() }];
        edges[0].v[0] = 0;
        edges[0].v[1] = 1;
        let m = face_model(&mut planes, &mut texinfo, &mut surfedges, &mut edges, 2);
        let e = unsafe { face_indices_error(&m, 0, 0, 0, 1, -5) };
        assert!(matches!(e, Some(w) if w.starts_with(b"Mod_LoadBSPModel: bad face lightofs")));
    }
}
