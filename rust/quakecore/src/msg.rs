//! Port of the MSG/SZ layer from qcommon.c (Phase 2).
//!
//! This is the first untrusted-input seam. The `MSG_Read*` family parses
//! attacker-controlled network packets and demo streams; in C two of them
//! (`MSG_ReadFloat`, `MSG_ReadString`) index the message buffer with no bounds
//! check at all. The Rust readers are a bounds-checked cursor over `&[u8]`: an
//! over-read becomes a clean `badread` + safe value instead of undefined
//! behavior, while staying byte-identical to C on valid input.
//!
//! Still Regime A — C owns the bytes. The readers borrow the global
//! `net_message`'s buffer; the writers/SZ functions write into a caller-owned
//! `sizebuf_t` backed by Hunk memory. Bit-exactness is proven against the
//! frozen reference (rust/difftest/cref/msg_ref.c) by the diff harness.
#![allow(non_snake_case)]

use crate::ffi::sizebuf_t;

// ============================ readers (pure cursor) ============================
//
// `data` is the valid prefix of the message (len == net_message.cursize). `pos`
// mirrors msg_readcount (i32); `badread` mirrors msg_badread. The bounds checks
// reproduce C's `msg_readcount + N > cursize` exactly.

/// returns -1 and sets badread if no more characters are available
pub fn read_char(data: &[u8], pos: &mut i32, badread: &mut bool) -> i32 {
    if *pos + 1 > data.len() as i32 {
        *badread = true;
        return -1;
    }
    let c = data[*pos as usize] as i8 as i32; // (signed char)
    *pos += 1;
    c
}

pub fn read_byte(data: &[u8], pos: &mut i32, badread: &mut bool) -> i32 {
    if *pos + 1 > data.len() as i32 {
        *badread = true;
        return -1;
    }
    let c = data[*pos as usize] as i32; // (unsigned char)
    *pos += 1;
    c
}

pub fn read_short(data: &[u8], pos: &mut i32, badread: &mut bool) -> i32 {
    if *pos + 2 > data.len() as i32 {
        *badread = true;
        return -1;
    }
    let p = *pos as usize;
    // (short)(b0 + (b1 << 8)) — i16 little-endian, sign-extended to int
    let c = i16::from_le_bytes([data[p], data[p + 1]]) as i32;
    *pos += 2;
    c
}

pub fn read_long(data: &[u8], pos: &mut i32, badread: &mut bool) -> i32 {
    if *pos + 4 > data.len() as i32 {
        *badread = true;
        return -1;
    }
    let p = *pos as usize;
    let c = i32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
    *pos += 4;
    c
}

/// C `MSG_ReadFloat` had NO bounds check — a short packet read out of bounds
/// (UB). Here an over-read sets badread and returns 0.0. On valid input the
/// little-endian decode is bit-identical.
pub fn read_float(data: &[u8], pos: &mut i32, badread: &mut bool) -> f32 {
    if *pos + 4 > data.len() as i32 {
        *badread = true;
        *pos += 4; // C advances the cursor unconditionally; keep that
        return 0.0;
    }
    let p = *pos as usize;
    let f = f32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
    *pos += 4;
    f
}

/// Reads into a 2048-byte buffer like C's `static char string[2048]`, returning
/// the string length (excluding the NUL it writes at `out[len]`). A `0xFF` byte
/// reads as signed -1 and ends the string, exactly as in C.
pub fn read_string(data: &[u8], pos: &mut i32, badread: &mut bool, out: &mut [u8; 2048]) -> usize {
    let mut l = 0usize;
    loop {
        let c = read_char(data, pos, badread);
        if c == -1 || c == 0 {
            break;
        }
        out[l] = c as u8;
        l += 1;
        if l >= out.len() - 1 {
            break;
        }
    }
    out[l] = 0;
    l
}

pub fn read_coord(data: &[u8], pos: &mut i32, badread: &mut bool) -> f32 {
    (read_short(data, pos, badread) as f64 * (1.0 / 8.0)) as f32
}

pub fn read_angle(data: &[u8], pos: &mut i32, badread: &mut bool) -> f32 {
    (read_char(data, pos, badread) as f64 * (360.0 / 256.0)) as f32
}

// ============================ SZ + writers ============================
//
// These operate on a caller-owned `sizebuf_t` whose `data` points at Hunk
// memory (C-owned). Unsafe raw-pointer writes mirror the C exactly; the safety
// win is the readers above, not here (we serialize our own trusted data).

unsafe fn strlen(mut s: *const u8) -> i32 {
    let mut n = 0i32;
    while *s != 0 {
        s = s.add(1);
        n += 1;
    }
    n
}

pub unsafe fn SZ_Clear(buf: &mut sizebuf_t) {
    buf.cursize = 0;
}

pub unsafe fn SZ_GetSpace(buf: &mut sizebuf_t, length: i32) -> *mut u8 {
    if buf.cursize + length > buf.maxsize {
        if buf.allowoverflow == 0 {
            ffi_hooks::Sys_Error(
                b"SZ_GetSpace: overflow without allowoverflow set\0".as_ptr() as _,
            );
        }
        if length > buf.maxsize {
            ffi_hooks::Sys_Error(b"SZ_GetSpace: %i is > full buffer size\0".as_ptr() as _, length);
        }
        buf.overflowed = 1; // true
        ffi_hooks::Con_Printf(b"SZ_GetSpace: overflow\0".as_ptr() as _);
        SZ_Clear(buf);
    }

    let data = buf.data.add(buf.cursize as usize);
    buf.cursize += length;
    data
}

pub unsafe fn SZ_Write(buf: &mut sizebuf_t, data: *const u8, length: i32) {
    let dst = SZ_GetSpace(buf, length);
    core::ptr::copy_nonoverlapping(data, dst, length as usize);
}

pub unsafe fn SZ_Print(buf: &mut sizebuf_t, data: *const u8) {
    let len = strlen(data) + 1;
    // byte * cast to keep VC++ happy (matches C's trailing-NUL coalescing)
    if *buf.data.add((buf.cursize - 1) as usize) != 0 {
        let dst = SZ_GetSpace(buf, len); // no trailing 0
        core::ptr::copy_nonoverlapping(data, dst, len as usize);
    } else {
        let dst = SZ_GetSpace(buf, len - 1).offset(-1); // write over trailing 0
        core::ptr::copy_nonoverlapping(data, dst, len as usize);
    }
}

pub unsafe fn MSG_WriteChar(sb: &mut sizebuf_t, c: i32) {
    let buf = SZ_GetSpace(sb, 1);
    *buf = c as u8;
}

pub unsafe fn MSG_WriteByte(sb: &mut sizebuf_t, c: i32) {
    let buf = SZ_GetSpace(sb, 1);
    *buf = c as u8;
}

pub unsafe fn MSG_WriteShort(sb: &mut sizebuf_t, c: i32) {
    let buf = SZ_GetSpace(sb, 2);
    *buf = (c & 0xff) as u8;
    *buf.add(1) = (c >> 8) as u8;
}

pub unsafe fn MSG_WriteLong(sb: &mut sizebuf_t, c: i32) {
    let buf = SZ_GetSpace(sb, 4);
    *buf = (c & 0xff) as u8;
    *buf.add(1) = ((c >> 8) & 0xff) as u8;
    *buf.add(2) = ((c >> 16) & 0xff) as u8;
    *buf.add(3) = (c >> 24) as u8;
}

pub unsafe fn MSG_WriteFloat(sb: &mut sizebuf_t, f: f32) {
    // union { float; int l; }; l = LittleLong(l); SZ_Write 4 bytes.
    let le = f.to_le_bytes();
    SZ_Write(sb, le.as_ptr(), 4);
}

pub unsafe fn MSG_WriteString(sb: &mut sizebuf_t, s: *const u8) {
    if s.is_null() {
        SZ_Write(sb, b"\0".as_ptr(), 1);
    } else {
        SZ_Write(sb, s, strlen(s) + 1);
    }
}

pub unsafe fn MSG_WriteCoord(sb: &mut sizebuf_t, f: f32) {
    MSG_WriteShort(sb, (f * 8.0) as i32);
}

pub unsafe fn MSG_WriteAngle(sb: &mut sizebuf_t, f: f32) {
    MSG_WriteByte(sb, ((f as i32) * 256 / 360) & 255);
}

// FFI hooks live in a child module so the rest of this file is hook-agnostic.
mod ffi_hooks {
    use core::ffi::c_char;
    extern "C" {
        pub fn Sys_Error(error: *const c_char, ...);
        pub fn Con_Printf(fmt: *const c_char, ...);
    }
}

// ============================ C ABI exports (promote) ============================
pub mod exports {
    use super::*;
    use crate::ffi::sizebuf_t;
    use core::ffi::{c_char, c_int, c_uint, c_void};

    extern "C" {
        // C-owned message buffer (defined in net_main.c). Read-only here.
        static mut net_message: sizebuf_t;
        fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
    }

    // Moved out of qcommon.c into Rust ownership; cl_parse.c / sv_user.c
    // reference these as the same shared globals.
    #[no_mangle]
    pub static mut msg_readcount: c_int = 0;
    #[no_mangle]
    pub static mut msg_badread: c_uint = 0;

    /// Borrow net_message's valid prefix as a slice for the bounds-checked cursor.
    #[inline]
    unsafe fn message() -> &'static [u8] {
        core::slice::from_raw_parts(net_message.data, net_message.cursize as usize)
    }

    /// Run a reader closure against (slice, msg_readcount, msg_badread), writing
    /// the cursor/flag back afterwards.
    #[inline]
    unsafe fn with_cursor<T>(f: impl FnOnce(&[u8], &mut i32, &mut bool) -> T) -> T {
        let data = message();
        let mut pos = msg_readcount;
        let mut bad = msg_badread != 0;
        let r = f(data, &mut pos, &mut bad);
        msg_readcount = pos;
        msg_badread = bad as c_uint;
        r
    }

    #[no_mangle]
    pub unsafe extern "C" fn MSG_BeginReading() {
        msg_readcount = 0;
        msg_badread = 0;
    }

    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadChar() -> c_int {
        with_cursor(read_char)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadByte() -> c_int {
        with_cursor(read_byte)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadShort() -> c_int {
        with_cursor(read_short)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadLong() -> c_int {
        with_cursor(read_long)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadFloat() -> f32 {
        with_cursor(read_float)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadCoord() -> f32 {
        with_cursor(read_coord)
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadAngle() -> f32 {
        with_cursor(read_angle)
    }

    /// Returns a pointer to a 2048-byte static buffer, like the C original.
    #[no_mangle]
    pub unsafe extern "C" fn MSG_ReadString() -> *const c_char {
        static mut STRING: [u8; 2048] = [0; 2048];
        with_cursor(|data, pos, bad| {
            read_string(data, pos, bad, &mut *core::ptr::addr_of_mut!(STRING));
        });
        core::ptr::addr_of!(STRING) as *const c_char
    }

    // ---- writers / SZ (operate on a caller-owned sizebuf_t*) ----
    #[no_mangle]
    pub unsafe extern "C" fn SZ_Clear(buf: *mut sizebuf_t) {
        super::SZ_Clear(&mut *buf);
    }
    #[no_mangle]
    pub unsafe extern "C" fn SZ_GetSpace(buf: *mut sizebuf_t, length: c_int) -> *mut c_void {
        super::SZ_GetSpace(&mut *buf, length) as *mut c_void
    }
    #[no_mangle]
    pub unsafe extern "C" fn SZ_Write(buf: *mut sizebuf_t, data: *const c_void, length: c_int) {
        super::SZ_Write(&mut *buf, data as *const u8, length);
    }
    #[no_mangle]
    pub unsafe extern "C" fn SZ_Print(buf: *mut sizebuf_t, data: *const c_char) {
        super::SZ_Print(&mut *buf, data as *const u8);
    }
    #[no_mangle]
    pub unsafe extern "C" fn SZ_Alloc(buf: *mut sizebuf_t, startsize: c_int) {
        let buf = &mut *buf;
        let startsize = if startsize < 256 { 256 } else { startsize };
        buf.data = Hunk_AllocName(startsize, b"sizebuf\0".as_ptr() as _) as *mut u8;
        buf.maxsize = startsize;
        buf.cursize = 0;
    }
    #[no_mangle]
    pub unsafe extern "C" fn SZ_Free(buf: *mut sizebuf_t) {
        (*buf).cursize = 0;
    }

    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteChar(sb: *mut sizebuf_t, c: c_int) {
        super::MSG_WriteChar(&mut *sb, c);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteByte(sb: *mut sizebuf_t, c: c_int) {
        super::MSG_WriteByte(&mut *sb, c);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteShort(sb: *mut sizebuf_t, c: c_int) {
        super::MSG_WriteShort(&mut *sb, c);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteLong(sb: *mut sizebuf_t, c: c_int) {
        super::MSG_WriteLong(&mut *sb, c);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteFloat(sb: *mut sizebuf_t, f: f32) {
        super::MSG_WriteFloat(&mut *sb, f);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteString(sb: *mut sizebuf_t, s: *const c_char) {
        super::MSG_WriteString(&mut *sb, s as *const u8);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteCoord(sb: *mut sizebuf_t, f: f32) {
        super::MSG_WriteCoord(&mut *sb, f);
    }
    #[no_mangle]
    pub unsafe extern "C" fn MSG_WriteAngle(sb: *mut sizebuf_t, f: f32) {
        super::MSG_WriteAngle(&mut *sb, f);
    }
}
