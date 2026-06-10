//! Port of wad.c (Phase 5-adjacent) — the WAD2 lump archive reader (gfx.wad).
//! Untrusted file input: parses the header + lump directory and looks lumps up
//! by name. LittleLong is identity on this little-endian target. Engine-gated;
//! validated at runtime (the renderer loads gfx.wad lumps at startup).
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use core::ffi::{c_char, c_int, c_void};

const TYP_QPIC: c_char = 66;

#[repr(C)]
struct qpic_t {
    width: c_int,
    height: c_int,
    data: [u8; 4],
}
#[repr(C)]
struct wadinfo_t {
    identification: [c_char; 4],
    numlumps: c_int,
    infotableofs: c_int,
}
#[repr(C)]
struct lumpinfo_t {
    filepos: c_int,
    disksize: c_int,
    size: c_int,
    type_: c_char,
    compression: c_char,
    pad1: c_char,
    pad2: c_char,
    name: [c_char; 16],
}

static mut WAD_NUMLUMPS: c_int = 0;
static mut WAD_LUMPS: *mut lumpinfo_t = core::ptr::null_mut();
static mut WAD_BASE: *mut u8 = core::ptr::null_mut();

extern "C" {
    fn COM_LoadHunkFile(path: *const c_char) -> *mut c_void;
    fn Sys_Error(error: *const c_char, ...);
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
}

/// Lowercase `in`, pad with zeros to 16 chars (matches lumpinfo_t.name); safe
/// in place.
unsafe fn w_cleanup_name(input: *const c_char, out: *mut c_char) {
    let mut i = 0;
    while i < 16 {
        let c = *input.add(i);
        if c == 0 {
            break;
        }
        let c = if c >= b'A' as c_char && c <= b'Z' as c_char {
            c + (b'a' as c_char - b'A' as c_char)
        } else {
            c
        };
        *out.add(i) = c;
        i += 1;
    }
    while i < 16 {
        *out.add(i) = 0;
        i += 1;
    }
}

#[no_mangle]
unsafe extern "C" fn SwapPic(_pic: *mut qpic_t) {
    // LittleLong is identity on this LE target, so this is a no-op (kept for ABI)
}

#[no_mangle]
pub unsafe extern "C" fn W_LoadWadFile(filename: *const c_char) {
    WAD_BASE = COM_LoadHunkFile(filename) as *mut u8;
    if WAD_BASE.is_null() {
        Sys_Error(c"W_LoadWadFile: couldn't load %s".as_ptr(), filename);
    }

    let header = WAD_BASE as *mut wadinfo_t;
    let id = (*header).identification;
    if id[0] != b'W' as c_char
        || id[1] != b'A' as c_char
        || id[2] != b'D' as c_char
        || id[3] != b'2' as c_char
    {
        Sys_Error(c"Wad file %s doesn't have WAD2 id\n".as_ptr(), filename);
    }

    WAD_NUMLUMPS = (*header).numlumps; // LittleLong = identity (LE)
    let infotableofs = (*header).infotableofs;
    WAD_LUMPS = WAD_BASE.offset(infotableofs as isize) as *mut lumpinfo_t;

    let mut i = 0;
    while i < WAD_NUMLUMPS {
        let lump = WAD_LUMPS.offset(i as isize);
        // filepos/size LittleLong = identity (LE)
        let namep = core::ptr::addr_of_mut!((*lump).name) as *mut c_char;
        w_cleanup_name(namep, namep);
        if (*lump).type_ == TYP_QPIC {
            SwapPic(WAD_BASE.offset((*lump).filepos as isize) as *mut qpic_t);
        }
        i += 1;
    }
}

unsafe fn w_get_lumpinfo(name: *const c_char) -> *mut lumpinfo_t {
    let mut clean = [0 as c_char; 16];
    w_cleanup_name(name, clean.as_mut_ptr());

    let mut i = 0;
    while i < WAD_NUMLUMPS {
        let lump = WAD_LUMPS.offset(i as isize);
        if strcmp(clean.as_ptr(), core::ptr::addr_of!((*lump).name) as *const c_char) == 0 {
            return lump;
        }
        i += 1;
    }
    Sys_Error(c"W_GetLumpinfo: %s not found".as_ptr(), name);
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn W_GetLumpName(name: *const c_char) -> *mut c_void {
    let lump = w_get_lumpinfo(name);
    WAD_BASE.offset((*lump).filepos as isize) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn W_GetLumpNum(num: c_int) -> *mut c_void {
    if num < 0 || num > WAD_NUMLUMPS {
        Sys_Error(c"W_GetLumpNum: bad number: %i".as_ptr(), num);
    }
    let lump = WAD_LUMPS.offset(num as isize);
    WAD_BASE.offset((*lump).filepos as isize) as *mut c_void
}
