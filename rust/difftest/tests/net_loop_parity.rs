//! Differential parity for net_loop.c's message framing: cref/net_loop_ref.c vs
//! quakecore::net_loop. The length-prefixed encode (Loop_SendMessage) and decode
//! + buffer-shift (Loop_GetMessage), plus IntAlign, must match bit-for-bit.

use quakecore::net_loop as nl;

const BUFSZ: usize = 8192;

extern "C" {
    fn loopref_int_align(value: i32) -> i32;
    fn loopref_frame_message(buffer: *mut u8, buffer_len: i32, msg_type: u8, data: *const u8, cursize: i32) -> i32;
    fn loopref_unframe_message(receive_message: *mut u8, receive_len: i32, out: *mut u8, ret_out: *mut i32) -> i32;
}

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self { Rng(s) }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[test]
fn int_align_parity() {
    let mut rng = Rng::new(0x1A_119_70);
    for _ in 0..200_000 {
        let v = (rng.next() % 100_000) as i32;
        assert_eq!(unsafe { loopref_int_align(v) }, nl::int_align(v), "int_align {v}");
    }
}

#[test]
fn frame_message_parity() {
    let mut rng = Rng::new(0xF7A_3E11);
    for _ in 0..200_000 {
        let cursize = (rng.next() % 1500) as usize;
        let buffer_len = ((rng.next() % 2000) as i32) & !3; // realistic aligned start
        let msg_type = if rng.next() & 1 == 0 { 1u8 } else { 2 };
        let data: Vec<u8> = (0..cursize).map(|_| (rng.next() & 0xff) as u8).collect();
        let mut bc = vec![0u8; BUFSZ];
        let mut br = vec![0u8; BUFSZ];
        let nc = unsafe { loopref_frame_message(bc.as_mut_ptr(), buffer_len, msg_type, data.as_ptr(), cursize as i32) };
        let nr = nl::loop_frame_message(&mut br, buffer_len, msg_type, &data);
        assert_eq!(nc, nr, "frame len: cursize {cursize} bl {buffer_len}");
        assert_eq!(bc, br, "frame bytes: cursize {cursize} bl {buffer_len}");
    }
}

#[test]
fn unframe_message_parity() {
    let mut rng = Rng::new(0x07_F7A_3E);
    for _ in 0..200_000 {
        // build a buffer with two framed messages so the decode + shift is exercised
        let mut buf = vec![0u8; BUFSZ];
        let s1 = (rng.next() % 1000) as usize;
        let s2 = (rng.next() % 1000) as usize;
        let d1: Vec<u8> = (0..s1).map(|_| (rng.next() & 0xff) as u8).collect();
        let d2: Vec<u8> = (0..s2).map(|_| (rng.next() & 0xff) as u8).collect();
        let mut len = nl::loop_frame_message(&mut buf, 0, 1, &d1);
        len = nl::loop_frame_message(&mut buf, len, 2, &d2);

        let mut bc = buf.clone();
        let mut br = buf.clone();
        let mut out_c = vec![0u8; BUFSZ];
        let mut ret_c = 0i32;
        let nlen_c = unsafe { loopref_unframe_message(bc.as_mut_ptr(), len, out_c.as_mut_ptr(), &mut ret_c) };
        let mut out_r = Vec::new();
        let (ret_r, nlen_r) = nl::loop_unframe_message(&mut br, len, &mut out_r);

        assert_eq!(ret_c, ret_r, "unframe ret: s1 {s1} s2 {s2}");
        assert_eq!(nlen_c, nlen_r, "unframe newlen");
        assert_eq!(&out_c[..s1], &out_r[..], "unframe msg");
        assert_eq!(bc, br, "unframe buffer after");
    }
}

extern "C" {
    fn loopref_send_overflows(buffer_len: i32, cursize: i32, unreliable: i32) -> i32;
}

/// Loop_SendMessage vs Loop_SendUnreliableMessage reserve different slack (+4 vs
/// +3); the guard must match at the buffer boundary (total==8189 unreliable is the
/// exact point the two diverge).
#[test]
fn send_overflows_parity() {
    let mut rng = Rng::new(0x0_F10_F70);
    for _ in 0..300_000 {
        // straddle the 8192 boundary, where +3 vs +4 actually differs
        let total = 8180 + (rng.next() % 25) as i32;
        let buffer_len = (rng.next() % (total as u64 + 1)) as i32;
        let cursize = total - buffer_len;
        let unreliable = rng.next() & 1 == 1;
        let c = unsafe { loopref_send_overflows(buffer_len, cursize, unreliable as i32) };
        let r = nl::loop_send_overflows(buffer_len, cursize, unreliable);
        assert_eq!(c != 0, r, "overflow: bl={buffer_len} cs={cursize} unrel={unreliable}");
    }
}
