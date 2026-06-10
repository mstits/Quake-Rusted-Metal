//! Differential parity for the MSG/SZ layer: the frozen C reference
//! (cref/msg_ref.c) vs the Rust port, bit-for-bit.
//!
//! Readers are driven in lockstep over the same buffer, comparing each return
//! value plus the cursor (msg_readcount) and badread flag after every read.
//! MSG_ReadFloat is only issued to C when >= 4 bytes remain (C reads out of
//! bounds otherwise — the very UB this port fixes); a separate test exercises
//! the Rust readers' OOB safety directly.

use quakecore::ffi::sizebuf_t;
use quakecore::msg;
use std::ffi::CStr;

extern "C" {
    // frozen C reference (msg_ref.c) + the globals it reads
    static mut net_message: sizebuf_t;
    static mut msg_readcount: i32;
    static mut msg_badread: u32;
    fn MSG_BeginReading();
    fn MSG_ReadChar() -> i32;
    fn MSG_ReadByte() -> i32;
    fn MSG_ReadShort() -> i32;
    fn MSG_ReadLong() -> i32;
    fn MSG_ReadFloat() -> f32;
    fn MSG_ReadString() -> *const std::os::raw::c_char;
    fn MSG_ReadCoord() -> f32;
    fn MSG_ReadAngle() -> f32;

    fn MSG_WriteChar(sb: *mut sizebuf_t, c: i32);
    fn MSG_WriteByte(sb: *mut sizebuf_t, c: i32);
    fn MSG_WriteShort(sb: *mut sizebuf_t, c: i32);
    fn MSG_WriteLong(sb: *mut sizebuf_t, c: i32);
    fn MSG_WriteFloat(sb: *mut sizebuf_t, f: f32);
    fn MSG_WriteString(sb: *mut sizebuf_t, s: *const std::os::raw::c_char);
    fn MSG_WriteCoord(sb: *mut sizebuf_t, f: f32);
    fn MSG_WriteAngle(sb: *mut sizebuf_t, f: f32);
    fn SZ_Write(sb: *mut sizebuf_t, data: *const std::os::raw::c_void, length: i32);
    fn SZ_Print(sb: *mut sizebuf_t, data: *const std::os::raw::c_char);
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
}

fn new_sizebuf(buf: &mut [u8], allowoverflow: u32) -> sizebuf_t {
    sizebuf_t {
        allowoverflow,
        overflowed: 0,
        data: buf.as_mut_ptr(),
        maxsize: buf.len() as i32,
        cursize: 0,
    }
}

#[test]
fn reader_sequence_parity() {
    let mut rng = Rng::new(100);
    for _ in 0..60_000 {
        // small buffers (incl. 0) so read sequences cross the end boundary often
        let len = (rng.u32() % 48) as usize;
        let mut buf: Vec<u8> = (0..len).map(|_| rng.u32() as u8).collect();
        unsafe {
            net_message.data = buf.as_mut_ptr();
            net_message.cursize = len as i32;
            net_message.maxsize = len as i32;
            net_message.allowoverflow = 0;
            net_message.overflowed = 0;
            MSG_BeginReading();
        }
        let mut pos = 0i32;
        let mut bad = false;
        let data = &buf[..];

        for _ in 0..16 {
            let remaining = len as i32 - pos;
            // avoid issuing ReadFloat to C when it would read OOB
            let mut kind = rng.u32() % 8;
            if kind == 4 && remaining < 4 {
                kind = 1; // substitute a checked byte read to stay in lockstep
            }
            match kind {
                0 => {
                    let c = unsafe { MSG_ReadChar() };
                    let r = msg::read_char(data, &mut pos, &mut bad);
                    assert_eq!(c, r, "ReadChar");
                }
                1 => {
                    let c = unsafe { MSG_ReadByte() };
                    let r = msg::read_byte(data, &mut pos, &mut bad);
                    assert_eq!(c, r, "ReadByte");
                }
                2 => {
                    let c = unsafe { MSG_ReadShort() };
                    let r = msg::read_short(data, &mut pos, &mut bad);
                    assert_eq!(c, r, "ReadShort");
                }
                3 => {
                    let c = unsafe { MSG_ReadLong() };
                    let r = msg::read_long(data, &mut pos, &mut bad);
                    assert_eq!(c, r, "ReadLong");
                }
                4 => {
                    let c = unsafe { MSG_ReadFloat() };
                    let r = msg::read_float(data, &mut pos, &mut bad);
                    assert_eq!(c.to_bits(), r.to_bits(), "ReadFloat");
                }
                5 => {
                    let c = unsafe { MSG_ReadCoord() };
                    let r = msg::read_coord(data, &mut pos, &mut bad);
                    assert_eq!(c.to_bits(), r.to_bits(), "ReadCoord");
                }
                6 => {
                    let c = unsafe { MSG_ReadAngle() };
                    let r = msg::read_angle(data, &mut pos, &mut bad);
                    assert_eq!(c.to_bits(), r.to_bits(), "ReadAngle");
                }
                7 => {
                    let cs = unsafe { CStr::from_ptr(MSG_ReadString()) }.to_bytes().to_vec();
                    let mut out = [0u8; 2048];
                    let l = msg::read_string(data, &mut pos, &mut bad, &mut out);
                    assert_eq!(cs.as_slice(), &out[..l], "ReadString content");
                }
                _ => unreachable!(),
            }
            let (c_count, c_bad) = unsafe {
                (
                    core::ptr::addr_of!(msg_readcount).read(),
                    core::ptr::addr_of!(msg_badread).read(),
                )
            };
            assert_eq!(c_count, pos, "msg_readcount diverged");
            assert_eq!(c_bad != 0, bad, "msg_badread diverged");
        }
    }
}

#[test]
fn reader_oob_safety() {
    // Rust readers must never read past the slice: bounded reads return safely
    // and set badread (this test simply running to completion proves no panic).
    let mut rng = Rng::new(101);
    for _ in 0..50_000 {
        let len = (rng.u32() % 6) as usize;
        let buf: Vec<u8> = (0..len).map(|_| rng.u32() as u8).collect();
        let data = &buf[..];
        let mut pos = (rng.u32() % 8) as i32; // may start at/after the end
        let mut bad = false;
        let _ = msg::read_float(data, &mut pos, &mut bad);
        let _ = msg::read_long(data, &mut pos, &mut bad);
        let mut out = [0u8; 2048];
        let _ = msg::read_string(data, &mut pos, &mut bad, &mut out);
        // if any read went past the end, badread must be set
        if (len as i32) < pos {
            assert!(bad, "badread should be set after over-read");
        }
    }
}

#[test]
fn writer_sequence_parity() {
    let mut rng = Rng::new(200);
    const CAP: usize = 8192;
    for _ in 0..40_000 {
        let mut cbuf = vec![0u8; CAP];
        let mut rbuf = vec![0u8; CAP];
        let mut csb = new_sizebuf(&mut cbuf, 0);
        let mut rsb = new_sizebuf(&mut rbuf, 0);

        for _ in 0..12 {
            // keep well under CAP so no overflow path is taken
            match rng.u32() % 8 {
                0 => {
                    let v = rng.u32() as i32;
                    unsafe {
                        MSG_WriteChar(&mut csb, v);
                        msg::MSG_WriteChar(&mut rsb, v);
                    }
                }
                1 => {
                    let v = rng.u32() as i32;
                    unsafe {
                        MSG_WriteByte(&mut csb, v);
                        msg::MSG_WriteByte(&mut rsb, v);
                    }
                }
                2 => {
                    let v = rng.u32() as i32;
                    unsafe {
                        MSG_WriteShort(&mut csb, v);
                        msg::MSG_WriteShort(&mut rsb, v);
                    }
                }
                3 => {
                    let v = rng.u32() as i32;
                    unsafe {
                        MSG_WriteLong(&mut csb, v);
                        msg::MSG_WriteLong(&mut rsb, v);
                    }
                }
                4 => {
                    let v = f32::from_bits(rng.u32());
                    unsafe {
                        MSG_WriteFloat(&mut csb, v);
                        msg::MSG_WriteFloat(&mut rsb, v);
                    }
                }
                5 => {
                    // f in a sane range so (int)(f*8) / (int)f are well-defined
                    let v = (rng.u32() as f32 / u32::MAX as f32) * 8000.0 - 4000.0;
                    unsafe {
                        MSG_WriteCoord(&mut csb, v);
                        msg::MSG_WriteCoord(&mut rsb, v);
                    }
                }
                6 => {
                    let v = (rng.u32() as f32 / u32::MAX as f32) * 1000.0 - 500.0;
                    unsafe {
                        MSG_WriteAngle(&mut csb, v);
                        msg::MSG_WriteAngle(&mut rsb, v);
                    }
                }
                7 => {
                    let slen = (rng.u32() % 24) as usize;
                    let mut s: Vec<u8> = (0..slen).map(|_| (rng.u32() as u8 % 254) + 1).collect();
                    s.push(0);
                    unsafe {
                        MSG_WriteString(&mut csb, s.as_ptr() as *const _);
                        msg::MSG_WriteString(&mut rsb, s.as_ptr());
                    }
                }
                _ => unreachable!(),
            }
            assert_eq!(csb.cursize, rsb.cursize, "writer cursize diverged");
            let n = csb.cursize as usize;
            assert_eq!(&cbuf[..n], &rbuf[..n], "writer bytes diverged");
        }
    }
}

#[test]
fn sz_write_and_print_parity() {
    let mut rng = Rng::new(300);
    const CAP: usize = 8192;
    for _ in 0..30_000 {
        let mut cbuf = vec![0u8; CAP];
        let mut rbuf = vec![0u8; CAP];
        let mut csb = new_sizebuf(&mut cbuf, 0);
        let mut rsb = new_sizebuf(&mut rbuf, 0);

        for _ in 0..10 {
            if rng.u32() % 2 == 0 {
                let n = (rng.u32() % 32) as i32;
                let chunk: Vec<u8> = (0..n).map(|_| rng.u32() as u8).collect();
                unsafe {
                    SZ_Write(&mut csb, chunk.as_ptr() as *const _, n);
                    msg::SZ_Write(&mut rsb, chunk.as_ptr(), n);
                }
            } else if csb.cursize > 0 {
                // SZ_Print reads data[cursize-1]; only call once there's content
                let slen = (rng.u32() % 24) as usize;
                let mut s: Vec<u8> = (0..slen).map(|_| (rng.u32() as u8 % 254) + 1).collect();
                s.push(0);
                unsafe {
                    SZ_Print(&mut csb, s.as_ptr() as *const _);
                    msg::SZ_Print(&mut rsb, s.as_ptr());
                }
            }
            assert_eq!(csb.cursize, rsb.cursize, "SZ cursize diverged");
            let n = csb.cursize as usize;
            assert_eq!(&cbuf[..n], &rbuf[..n], "SZ bytes diverged");
        }
    }
}
