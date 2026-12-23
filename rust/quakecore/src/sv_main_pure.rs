//! Pure-state port of the deterministic sv_main.c message-emission and
//! precache-lookup path for the differential harness — diff baseline
//! cref/sv_main_ref.c (D-HARNESS-4). Same discipline as sv_user_pure.rs:
//! the `sv` server state becomes an explicit state struct (the datagram
//! sizebuf plus the two precache tables) and the impure edges become
//! parameters (ent_num instead of NUM_FOR_EDICT; origin/mins/maxs passed
//! directly; Sys_Error becomes an exact-text errbuf). The byte layout is
//! produced by the same shared MSG writers the engine path uses, so what
//! is under test is sv_main's usage: the room checks, the ordering, the
//! clamps, and the precache bounds.
//!
//! Bit-exactness notes (the vanilla float/double promotion points are
//! preserved deliberately — same discipline as D-SU-1):
//! - `v = dir[i] * 16` is a float multiply truncated to int.
//! - `(int)(attenuation * 64.0)` promotes attenuation to double BEFORE the
//!   multiply (C `64.0` is a double literal).
//! - the entity-center coord `origin[i] + 0.5 * (mins[i] + maxs[i])` does
//!   the mins/maxs add in float, then everything else in double, rounding
//!   once to float at the call.

use crate::ffi::sizebuf_t;
use core::ffi::{c_char, c_int};

pub const MAX_MODELS: usize = 256;
pub const MAX_SOUNDS: usize = 256;
pub const MAX_DATAGRAM: c_int = 4096;
pub const SVC_PARTICLE: c_int = 18;
pub const SVC_SOUND: c_int = 6;
pub const SND_VOLUME: c_int = 1 << 0;
pub const SND_ATTENUATION: c_int = 1 << 1;
pub const DEFAULT_SOUND_PACKET_VOLUME: c_int = 255;
pub const DEFAULT_SOUND_PACKET_ATTENUATION: f32 = 1.0;
pub const SVM_ERRBUF: usize = 160;

/// Vanilla strcmp semantics (byte compare, difference of the first
/// differing unsigned bytes) — the pure module avoids the extern so it
/// builds without the engine feature.
#[inline]
unsafe fn cstrcmp(a: *const c_char, b: *const c_char) -> c_int {
    let mut i = 0isize;
    loop {
        let ca = *a.offset(i) as u8;
        let cb = *b.offset(i) as u8;
        if ca != cb {
            return (ca as c_int).wrapping_sub(cb as c_int);
        }
        if ca == 0 {
            return 0;
        }
        i += 1;
    }
}

/// Mirrors the `sv` fields the three paths touch: the datagram sizebuf and
/// the two precache tables (char* arrays, NUL-terminated, index 0 unused
/// except by convention).
pub struct SvMainState {
    pub datagram: sizebuf_t,
    pub model_precache: [*mut c_char; MAX_MODELS],
    pub sound_precache: [*mut c_char; MAX_SOUNDS],
}

impl SvMainState {
    /// SVM_Init: zero the state, bind the caller-owned byte buffer.
    pub fn new(buf: &mut [u8]) -> SvMainState {
        let mut st = SvMainState {
            datagram: unsafe { core::mem::zeroed() },
            model_precache: [core::ptr::null_mut(); MAX_MODELS],
            sound_precache: [core::ptr::null_mut(); MAX_SOUNDS],
        };
        st.datagram.data = buf.as_mut_ptr();
        st.datagram.maxsize = buf.len() as c_int;
        st.datagram.cursize = 0;
        st
    }

    /// SVM_PreFill: fill cursize bytes with fill_byte and set cursize.
    pub fn prefill(&mut self, cursize: c_int, fill_byte: u8) {
        assert!(cursize >= 0 && cursize <= self.datagram.maxsize);
        unsafe {
            core::ptr::write_bytes(self.datagram.data, fill_byte, cursize as usize);
        }
        self.datagram.cursize = cursize;
    }
}

#[inline]
unsafe fn write_byte(st: &mut SvMainState, c: c_int) {
    crate::msg::MSG_WriteByte(&mut st.datagram, c);
}

#[inline]
unsafe fn write_char(st: &mut SvMainState, c: c_int) {
    crate::msg::MSG_WriteChar(&mut st.datagram, c);
}

#[inline]
unsafe fn write_short(st: &mut SvMainState, c: c_int) {
    crate::msg::MSG_WriteShort(&mut st.datagram, c);
}

#[inline]
unsafe fn write_coord(st: &mut SvMainState, f: f32) {
    crate::msg::MSG_WriteCoord(&mut st.datagram, f);
}

/// SV_StartParticle. Returns false exactly where the engine returns
/// silently (the datagram room check).
pub unsafe fn svm_start_particle(
    st: &mut SvMainState,
    org: &[f32; 3],
    dir: &[f32; 3],
    color: c_int,
    count: c_int,
) -> bool {
    if st.datagram.cursize > MAX_DATAGRAM - 16 {
        return false;
    }
    write_byte(st, SVC_PARTICLE);
    write_coord(st, org[0]);
    write_coord(st, org[1]);
    write_coord(st, org[2]);
    for i in 0..3 {
        let mut v = (dir[i] * 16.0) as c_int;
        if v > 127 {
            v = 127;
        } else if v < -128 {
            v = -128;
        }
        write_char(st, v);
    }
    write_byte(st, count);
    write_byte(st, color);
    true
}

/// SV_StartSound. Returns false on the Sys_Error paths (with the exact
/// message in errbuf) and on the silent drops (room check, not-precacheed
/// with its exact Con_Printf text in errbuf).
pub unsafe fn svm_start_sound(
    st: &mut SvMainState,
    origin: &[f32; 3],
    mins: &[f32; 3],
    maxs: &[f32; 3],
    ent_num: c_int,
    channel: c_int,
    sample: *const c_char,
    volume: c_int,
    attenuation: f32,
    errbuf: &mut [u8; SVM_ERRBUF],
) -> bool {
    errbuf[0] = 0;
    if volume < 0 || volume > 255 {
        copy_err(errbuf, b"SV_StartSound: volume = %i\0", &[ErrArg::Int(volume)]);
        return false;
    }
    if attenuation < 0.0 || attenuation > 4.0 {
        copy_err(
            errbuf,
            b"SV_StartSound: attenuation = %f\0",
            &[ErrArg::Double(attenuation as f64)],
        );
        return false;
    }
    if channel < 0 || channel > 7 {
        copy_err(errbuf, b"SV_StartSound: channel = %i\0", &[ErrArg::Int(channel)]);
        return false;
    }
    if st.datagram.cursize > MAX_DATAGRAM - 16 {
        return false;
    }

    // find precache number for sound
    let mut sound_num = 1usize;
    while sound_num < MAX_SOUNDS && !st.sound_precache[sound_num].is_null() {
        if cstrcmp(sample, st.sound_precache[sound_num]) == 0 {
            break;
        }
        sound_num += 1;
    }
    if sound_num == MAX_SOUNDS || st.sound_precache[sound_num].is_null() {
        copy_err(
            errbuf,
            b"SV_StartSound: %s not precacheed\n\0",
            &[ErrArg::Ptr(sample as *const core::ffi::c_void)],
        );
        return false;
    }

    let ent = ent_num; /* was NUM_FOR_EDICT(entity) */
    let channel = (ent << 3) | channel;

    let mut field_mask = 0;
    if volume != DEFAULT_SOUND_PACKET_VOLUME {
        field_mask |= SND_VOLUME;
    }
    if attenuation != DEFAULT_SOUND_PACKET_ATTENUATION {
        field_mask |= SND_ATTENUATION;
    }

    write_byte(st, SVC_SOUND);
    write_byte(st, field_mask);
    if field_mask & SND_VOLUME != 0 {
        write_byte(st, volume);
    }
    if field_mask & SND_ATTENUATION != 0 {
        // vanilla: attenuation promotes to double for * 64.0
        write_byte(st, ((attenuation as f64) * 64.0) as c_int);
    }
    write_short(st, channel);
    write_byte(st, sound_num as c_int);
    for i in 0..3 {
        // vanilla: float mins/maxs add, then the rest in double, rounding
        // once to float at the call
        let center = (origin[i] as f64) + 0.5 * ((mins[i] + maxs[i]) as f64);
        write_coord(st, center as f32);
    }
    true
}

/// SV_ModelIndex. Returns -1 with the exact Sys_Error text in errbuf where
/// the engine aborts (the engine call never returns); the return convention
/// is harness-only.
pub unsafe fn svm_model_index(
    st: &mut SvMainState,
    name: *const c_char,
    errbuf: &mut [u8; SVM_ERRBUF],
) -> c_int {
    errbuf[0] = 0;
    if name.is_null() || *name == 0 {
        return 0;
    }
    let mut i = 0usize;
    while i < MAX_MODELS && !st.model_precache[i].is_null() {
        if cstrcmp(st.model_precache[i], name) == 0 {
            return i as c_int;
        }
        i += 1;
    }
    if i == MAX_MODELS || st.model_precache[i].is_null() {
        copy_err(
            errbuf,
            b"SV_ModelIndex: model %s not precached\0",
            &[ErrArg::Ptr(name as *const core::ffi::c_void)],
        );
        return -1;
    }
    i as c_int
}

enum ErrArg {
    Int(c_int),
    Double(f64),
    Ptr(*const core::ffi::c_void),
}

/// Formats one-argument C printf messages exactly like the engine's
/// Sys_Error/Con_Printf calls do (%i decimal, %f %.6f-style decimal,
/// %s NUL-terminated). Only the exact forms used above are implemented —
/// this keeps the harness message text bit-comparable without pulling in
/// the engine's printf.
fn copy_err(errbuf: &mut [u8], fmt: &[u8], args: &[ErrArg]) {
    let mut out = 0usize;
    let mut ai = 0usize;
    let mut fi = 0usize;
    while fi + 1 < fmt.len() && out + 1 < errbuf.len() {
        if fmt[fi] == b'%' && fi + 2 < fmt.len() && fmt[fi + 1] != b'%' {
            // one-arg conversion: %i %f %s
            let conv = fmt[fi + 1];
            let s: Vec<u8> = match (&args[ai], conv) {
                (ErrArg::Int(v), b'i') => format!("{}", v).into_bytes(),
                (ErrArg::Double(v), b'f') => {
                    // C %f prints six fraction digits
                    format!("{:.6}", v).into_bytes()
                }
                (ErrArg::Ptr(p), b's') => {
                    let mut s = Vec::new();
                    let mut q = *p as *const u8;
                    while !q.is_null() && unsafe { *q } != 0 {
                        unsafe {
                            s.push(*q);
                            q = q.add(1);
                        }
                    }
                    s
                }
                _ => panic!("copy_err: unhandled conversion"),
            };
            ai += 1;
            for b in s {
                if out + 1 >= errbuf.len() {
                    break;
                }
                errbuf[out] = b;
                out += 1;
            }
            fi += 2;
        } else {
            errbuf[out] = fmt[fi];
            out += 1;
            fi += 1;
        }
    }
    errbuf[out] = 0;
}
