//! Port of qcommon.c's pure core (subset promote) — the library-replacement
//! string/mem functions (Q_*), the link-list ops, the byte-order swaps, and the
//! COM_* path/parse string utilities. These are FFI'd from across the engine
//! (and the other Rust modules). The filesystem (PAK/COM_LoadFile), COM_Init/
//! InitArgv, the byte-order function pointers, com_* globals, and the variadic
//! `va` stay in qcommon.c. Engine-gated.
//!
//! NOTE: promoted with link + diff-suite checks only this session (no Quake run
//! by request). The subtle C idioms here (Q_strncpy's `count--`, Q_atoi/Q_atof
//! parsing) are ported line-for-line but NOT runtime-validated — verify next run.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::link_t;
use core::ffi::{c_char, c_int, c_void};

// com_token is now Rust-owned (was qcommon.c); COM_Parse writes into it. Defined
// here (non-gated) because COM_Parse is non-gated; the C side resolves to it.
#[no_mangle]
pub static mut com_token: [c_char; 1024] = [0; 1024];

extern "C" {
    static com_argc: c_int;
    static com_argv: *mut *mut c_char;
    fn strlen(s: *const c_char) -> usize;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char;
    fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char;
}

// ---- link list ops ----
#[no_mangle]
pub unsafe extern "C" fn ClearLink(l: *mut link_t) {
    (*l).prev = l;
    (*l).next = l;
}
#[no_mangle]
pub unsafe extern "C" fn RemoveLink(l: *mut link_t) {
    (*(*l).next).prev = (*l).prev;
    (*(*l).prev).next = (*l).next;
}
#[no_mangle]
pub unsafe extern "C" fn InsertLinkBefore(l: *mut link_t, before: *mut link_t) {
    (*l).next = before;
    (*l).prev = (*before).prev;
    (*(*l).prev).next = l;
    (*(*l).next).prev = l;
}
#[no_mangle]
pub unsafe extern "C" fn InsertLinkAfter(l: *mut link_t, after: *mut link_t) {
    (*l).next = (*after).next;
    (*l).prev = after;
    (*(*l).prev).next = l;
    (*(*l).next).prev = l;
}

// ---- library replacement (Q_*) ----
#[no_mangle]
pub unsafe extern "C" fn Q_memset(dest: *mut c_void, mut fill: c_int, mut count: c_int) {
    if (dest as usize | count as usize) & 3 == 0 {
        count >>= 2;
        fill = fill | (fill << 8) | (fill << 16) | (fill << 24);
        let d = dest as *mut c_int;
        for i in 0..count {
            *d.offset(i as isize) = fill;
        }
    } else {
        let d = dest as *mut u8;
        for i in 0..count {
            *d.offset(i as isize) = fill as u8;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Q_memcpy(dest: *mut c_void, src: *const c_void, mut count: c_int) {
    if (dest as usize | src as usize | count as usize) & 3 == 0 {
        count >>= 2;
        let (d, s) = (dest as *mut c_int, src as *const c_int);
        for i in 0..count {
            *d.offset(i as isize) = *s.offset(i as isize);
        }
    } else {
        let (d, s) = (dest as *mut u8, src as *const u8);
        for i in 0..count {
            *d.offset(i as isize) = *s.offset(i as isize);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Q_memcmp(m1: *const c_void, m2: *const c_void, mut count: c_int) -> c_int {
    let (a, b) = (m1 as *const u8, m2 as *const u8);
    while count != 0 {
        count -= 1;
        if *a.offset(count as isize) != *b.offset(count as isize) {
            return -1;
        }
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn Q_strcpy(mut dest: *mut c_char, mut src: *const c_char) {
    while *src != 0 {
        *dest = *src;
        dest = dest.add(1);
        src = src.add(1);
    }
    *dest = 0;
}

#[no_mangle]
pub unsafe extern "C" fn Q_strncpy(mut dest: *mut c_char, mut src: *const c_char, mut count: c_int) {
    // faithful to C's `while (*src && count--)`: count-- yields the old value
    // then decrements, so count can end at -1 (which keeps the trailing 0 write)
    while *src != 0 && {
        let old = count;
        count -= 1;
        old != 0
    } {
        *dest = *src;
        dest = dest.add(1);
        src = src.add(1);
    }
    if count != 0 {
        *dest = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Q_strlen(str_: *const c_char) -> c_int {
    let mut count = 0;
    while *str_.offset(count as isize) != 0 {
        count += 1;
    }
    count
}

#[no_mangle]
pub unsafe extern "C" fn Q_strrchr(s: *mut c_char, c: c_char) -> *mut c_char {
    let mut len = Q_strlen(s);
    let mut p = s.offset(len as isize);
    while len != 0 {
        len -= 1;
        p = p.offset(-1);
        if *p == c {
            return p;
        }
    }
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn Q_strcat(dest: *mut c_char, src: *const c_char) {
    Q_strcpy(dest.offset(Q_strlen(dest) as isize), src);
}

#[no_mangle]
pub unsafe extern "C" fn Q_strcmp(s1: *const c_char, s2: *const c_char) -> c_int {
    let mut n1 = 0; while *s1.add(n1) != 0 { n1 += 1; }
    let mut n2 = 0; while *s2.add(n2) != 0 { n2 += 1; }
    crate::qcommon_pure::q_strcmp(
        core::slice::from_raw_parts(s1 as *const u8, n1),
        core::slice::from_raw_parts(s2 as *const u8, n2))
}

#[no_mangle]
pub unsafe extern "C" fn Q_strncmp(s1: *const c_char, s2: *const c_char, count: c_int) -> c_int {
    let mut n1 = 0; while *s1.add(n1) != 0 { n1 += 1; }
    let mut n2 = 0; while *s2.add(n2) != 0 { n2 += 1; }
    crate::qcommon_pure::q_strncmp(
        core::slice::from_raw_parts(s1 as *const u8, n1),
        core::slice::from_raw_parts(s2 as *const u8, n2), count)
}

#[no_mangle]
pub unsafe extern "C" fn Q_strncasecmp(s1: *const c_char, s2: *const c_char, n: c_int) -> c_int {
    let mut n1 = 0; while *s1.add(n1) != 0 { n1 += 1; }
    let mut n2 = 0; while *s2.add(n2) != 0 { n2 += 1; }
    crate::qcommon_pure::q_strncasecmp(
        core::slice::from_raw_parts(s1 as *const u8, n1),
        core::slice::from_raw_parts(s2 as *const u8, n2), n)
}

#[no_mangle]
pub unsafe extern "C" fn Q_strcasecmp(s1: *const c_char, s2: *const c_char) -> c_int {
    Q_strncasecmp(s1, s2, 99999)
}

#[no_mangle]
pub unsafe extern "C" fn Q_atoi(str_: *const c_char) -> c_int {
    let mut n = 0;
    while *str_.add(n) != 0 { n += 1; }
    crate::qcommon_pure::q_atoi(core::slice::from_raw_parts(str_ as *const u8, n))
}

#[no_mangle]
pub unsafe extern "C" fn Q_atof(str_: *const c_char) -> f32 {
    let mut n = 0;
    while *str_.add(n) != 0 { n += 1; }
    crate::qcommon_pure::q_atof(core::slice::from_raw_parts(str_ as *const u8, n))
}

// ---- byte order ----
#[no_mangle]
pub unsafe extern "C" fn ShortSwap(l: i16) -> i16 {
    let b1 = (l & 255) as i32;
    let b2 = ((l >> 8) & 255) as i32;
    ((b1 << 8) + b2) as i16
}
#[no_mangle]
pub unsafe extern "C" fn ShortNoSwap(l: i16) -> i16 {
    l
}
#[no_mangle]
pub unsafe extern "C" fn LongSwap(l: c_int) -> c_int {
    let b1 = l & 255;
    let b2 = (l >> 8) & 255;
    let b3 = (l >> 16) & 255;
    let b4 = (l >> 24) & 255;
    (b1 << 24) + (b2 << 16) + (b3 << 8) + b4
}
#[no_mangle]
pub unsafe extern "C" fn LongNoSwap(l: c_int) -> c_int {
    l
}
#[no_mangle]
pub unsafe extern "C" fn FloatSwap(f: f32) -> f32 {
    let b = f.to_ne_bytes();
    f32::from_ne_bytes([b[3], b[2], b[1], b[0]])
}
#[no_mangle]
pub unsafe extern "C" fn FloatNoSwap(f: f32) -> f32 {
    f
}

// ---- COM_* path / parse ----
#[no_mangle]
pub unsafe extern "C" fn COM_SkipPath(pathname: *mut c_char) -> *mut c_char {
    let mut n = 0;
    while *pathname.add(n) != 0 { n += 1; }
    pathname.add(crate::qcommon_pure::com_skip_path(core::slice::from_raw_parts(pathname as *const u8, n)))
}

#[no_mangle]
pub unsafe extern "C" fn COM_StripExtension(input: *const c_char, out: *mut c_char) {
    let mut n = 0;
    while *input.add(n) != 0 { n += 1; }
    let in_slice = core::slice::from_raw_parts(input as *const u8, n);
    let out_slice = core::slice::from_raw_parts_mut(out as *mut u8, n + 1);
    crate::qcommon_pure::com_strip_extension(in_slice, out_slice);
}

#[no_mangle]
pub unsafe extern "C" fn COM_FileExtension(input: *mut c_char) -> *mut c_char {
    static mut EXTEN: [u8; 8] = [0; 8];
    let mut n = 0;
    while *input.add(n) != 0 { n += 1; }
    let ext = crate::qcommon_pure::com_file_extension(core::slice::from_raw_parts(input as *const u8, n));
    core::ptr::addr_of_mut!(EXTEN).write(ext);
    core::ptr::addr_of_mut!(EXTEN) as *mut c_char
}

#[no_mangle]
pub unsafe extern "C" fn COM_FileBase(input: *const c_char, out: *mut c_char) {
    let mut n = 0;
    while *input.add(n) != 0 { n += 1; }
    let in_slice = core::slice::from_raw_parts(input as *const u8, n);
    let cap = if n + 1 > 8 { n + 1 } else { 8 }; // base name, or "?model?" (8 bytes)
    let out_slice = core::slice::from_raw_parts_mut(out as *mut u8, cap);
    crate::qcommon_pure::com_file_base(in_slice, out_slice);
}

#[no_mangle]
pub unsafe extern "C" fn COM_DefaultExtension(path: *mut c_char, extension: *const c_char) {
    let mut n = 0;
    while *path.add(n) != 0 { n += 1; }
    let mut en = 0;
    while *extension.add(en) != 0 { en += 1; }
    let mut tmp = [0u8; 1024];
    let cap_n = n.min(tmp.len().saturating_sub(en + 1)); // keep plen+elen within tmp
    let path_slice = core::slice::from_raw_parts(path as *const u8, cap_n);
    let ext_slice = core::slice::from_raw_parts(extension as *const u8, en);
    crate::qcommon_pure::com_default_extension(path_slice, ext_slice, &mut tmp);
    let outlen = tmp.iter().position(|&b| b == 0).unwrap_or(tmp.len());
    core::ptr::copy_nonoverlapping(tmp.as_ptr(), path as *mut u8, outlen + 1);
}

#[no_mangle]
pub unsafe extern "C" fn COM_Parse(data: *mut c_char) -> *mut c_char {
    // Delegates to the bounds-checked, diff-tested core (qcommon_pure::com_parse):
    // the original C wrote com_token[len] with no bound and overflowed on a token
    // longer than the 1024-byte buffer; the core clamps every write.
    let out = core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(com_token) as *mut u8, 1024);
    if data.is_null() {
        out[0] = 0;
        return core::ptr::null_mut();
    }
    let mut n = 0usize;
    while *data.add(n) != 0 {
        n += 1;
    }
    let slice = core::slice::from_raw_parts(data as *const u8, n);
    match crate::qcommon_pure::com_parse(slice, 0, out) {
        Some(p) => data.add(p),
        None => core::ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn COM_ParsePackDirectory(info: *const u8, numpackfiles: c_int, newfiles: *mut u8) {
    let n = numpackfiles.max(0) as usize;
    crate::qcommon_pure::parse_pack_directory(
        core::slice::from_raw_parts(info, n * 64),
        n,
        core::slice::from_raw_parts_mut(newfiles, n * 72),
    );
}

#[no_mangle]
pub unsafe extern "C" fn COM_CheckParm(parm: *const c_char) -> c_int {
    for i in 1..com_argc {
        let a = *com_argv.offset(i as isize);
        if a.is_null() {
            continue;
        }
        if Q_strcmp(parm, a) == 0 {
            return i;
        }
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn memsearch(start: *const u8, count: c_int, search: c_int) -> c_int {
    for i in 0..count {
        if *start.offset(i as isize) as c_int == search {
            return i;
        }
    }
    -1
}
