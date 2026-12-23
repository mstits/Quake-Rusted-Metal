//! Pure QuakeC math builtins extracted from pr_cmds.c so the differential harness
//! can diff them against the frozen C reference without compiling the
//! engine-gated `pr_cmds` module. These read/write only the VM global block
//! `pr_globals` (provided by pr_edict in the game, by the diff stubs in the
//! harness) and libm — no server/edict state. `pr_cmds`'s dispatch table imports
//! these, so this module is the single source of truth for them.
//!
//! Also home to the explicit-input pure cores of the string/angle builtins
//! (`ftos`/`vtos`/`change_yaw_step`): the engine wrappers in `pr_cmds` supply
//! the edict fields / temp-string buffer, the logic lives here.
#![allow(non_snake_case, non_upper_case_globals)]

const OFS_RETURN: usize = 1;
const OFS_PARM0: usize = 4;
const M_PI: f64 = 3.14159265358979323846;

extern "C" {
    static pr_globals: *mut f32;
    fn sqrt(x: f64) -> f64;
    fn atan2(y: f64, x: f64) -> f64;
    fn floor(x: f64) -> f64;
    fn ceil(x: f64) -> f64;
    fn fabs(x: f64) -> f64;
}

#[inline]
unsafe fn gf(o: usize) -> f32 {
    *pr_globals.add(o)
}
#[inline]
unsafe fn set_gf(o: usize, v: f32) {
    *pr_globals.add(o) = v;
}
#[inline]
unsafe fn gv(o: usize) -> *mut f32 {
    pr_globals.add(o)
}

pub unsafe extern "C" fn PF_normalize() {
    let v = gv(OFS_PARM0);
    let s = *v * *v + *v.add(1) * *v.add(1) + *v.add(2) * *v.add(2);
    let mut new = sqrt(s as f64) as f32;
    let mut nv = [0f32; 3];
    if new == 0.0 {
        nv = [0.0; 3];
    } else {
        new = 1.0 / new;
        nv[0] = *v * new;
        nv[1] = *v.add(1) * new;
        nv[2] = *v.add(2) * new;
    }
    let r = gv(OFS_RETURN);
    for i in 0..3 {
        *r.add(i) = nv[i];
    }
}

pub unsafe extern "C" fn PF_vlen() {
    let v = gv(OFS_PARM0);
    let s = *v * *v + *v.add(1) * *v.add(1) + *v.add(2) * *v.add(2);
    set_gf(OFS_RETURN, sqrt(s as f64) as f32);
}

pub unsafe extern "C" fn PF_vectoyaw() {
    let v = gv(OFS_PARM0);
    let yaw = if *v.add(1) == 0.0 && *v == 0.0 {
        0.0
    } else {
        let mut y = (atan2(*v.add(1) as f64, *v as f64) * 180.0 / M_PI) as i32 as f32;
        if y < 0.0 {
            y += 360.0;
        }
        y
    };
    set_gf(OFS_RETURN, yaw);
}

pub unsafe extern "C" fn PF_vectoangles() {
    let v = gv(OFS_PARM0);
    let (yaw, pitch);
    if *v.add(1) == 0.0 && *v == 0.0 {
        yaw = 0.0;
        pitch = if *v.add(2) > 0.0 { 90.0 } else { 270.0 };
    } else {
        let mut y = (atan2(*v.add(1) as f64, *v as f64) * 180.0 / M_PI) as i32 as f32;
        if y < 0.0 {
            y += 360.0;
        }
        let forward = sqrt((*v * *v + *v.add(1) * *v.add(1)) as f64) as f32;
        let mut p = (atan2(*v.add(2) as f64, forward as f64) * 180.0 / M_PI) as i32 as f32;
        if p < 0.0 {
            p += 360.0;
        }
        yaw = y;
        pitch = p;
    }
    set_gf(OFS_RETURN, pitch);
    set_gf(OFS_RETURN + 1, yaw);
    set_gf(OFS_RETURN + 2, 0.0);
}

pub unsafe extern "C" fn PF_rint() {
    let f = gf(OFS_PARM0);
    // C's `(int)(f + 0.5)` adds in f64 (the 0.5 literal is a double); doing the
    // add in f32 rounds differently right at the half-integer boundaries (e.g.
    // -0.49999997 -> -1 in f32 vs 0 in C). Add in f64 to stay byte-exact.
    set_gf(
        OFS_RETURN,
        if f > 0.0 {
            (f as f64 + 0.5) as i32 as f32
        } else {
            (f as f64 - 0.5) as i32 as f32
        },
    );
}

pub unsafe extern "C" fn PF_floor() {
    set_gf(OFS_RETURN, floor(gf(OFS_PARM0) as f64) as f32);
}

pub unsafe extern "C" fn PF_ceil() {
    set_gf(OFS_RETURN, ceil(gf(OFS_PARM0) as f64) as f32);
}

pub unsafe extern "C" fn PF_fabs() {
    set_gf(OFS_RETURN, fabs(gf(OFS_PARM0) as f64) as f32);
}

/// core::fmt sink into a caller-supplied byte buffer (the PF_ftos/PF_vtos
/// temp-string formatter writes through this instead of libc sprintf).
struct FixedBuf<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl core::fmt::Write for FixedBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        // leave room for the NUL terminator
        if self.len + b.len() >= self.buf.len() {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }
}

/// one `%5.1f` conversion: C promotes the float argument to double, and
/// `{:5.1}` on f64 is the same correctly-rounded right-aligned conversion
/// (both round decimal ties half-to-even, e.g. 0.25 -> "  0.2"). The
/// non-finite spellings are libc's ("  nan" unsigned, "  inf"/" -inf").
fn write_f51(w: &mut FixedBuf, v: f32) {
    use core::fmt::Write;
    // `v != v` is the C `v != v` NaN idiom, kept verbatim for auditability
    // (clippy::eq_op is deny-by-default; this is the one intentional site).
    #[allow(clippy::eq_op)]
    if v != v {
        let _ = w.write_str("  nan");
    } else if v == f32::INFINITY {
        let _ = w.write_str("  inf");
    } else if v == f32::NEG_INFINITY {
        let _ = w.write_str(" -inf");
    } else {
        let _ = write!(w, "{:5.1}", v as f64);
    }
}

/// PF_ftos's formatter: `%d` if the value is integral (the float-to-int cast
/// saturates, matching arm64 fcvtzs), else `%5.1f`. Writes a NUL-terminated C
/// string into `out`; returns the length excluding the NUL.
pub fn ftos(v: f32, out: &mut [u8]) -> usize {
    use core::fmt::Write;
    let mut w = FixedBuf { buf: out, len: 0 };
    if v == v as i32 as f32 {
        let _ = write!(w, "{}", v as i32);
    } else {
        write_f51(&mut w, v);
    }
    let n = w.len;
    w.buf[n] = 0;
    n
}

/// PF_vtos's formatter: `'%5.1f %5.1f %5.1f'`. Writes a NUL-terminated C
/// string into `out`; returns the length excluding the NUL.
pub fn vtos(v: &[f32; 3], out: &mut [u8]) -> usize {
    use core::fmt::Write;
    let mut w = FixedBuf { buf: out, len: 0 };
    let _ = w.write_str("'");
    write_f51(&mut w, v[0]);
    let _ = w.write_str(" ");
    write_f51(&mut w, v[1]);
    let _ = w.write_str(" ");
    write_f51(&mut w, v[2]);
    let _ = w.write_str("'");
    let n = w.len;
    w.buf[n] = 0;
    n
}

/// PF_changeyaw's stepping core: one tick of turning `angle` (the raw
/// ent->v.angles[1]) toward `ideal` at up to `speed` degrees. Returns the new
/// angles[1]; when the wrapped angle already equals ideal the C builtin returns
/// without writing, so the raw input comes back unchanged.
pub fn change_yaw_step(angle: f32, ideal: f32, speed: f32) -> f32 {
    let current = crate::math::anglemod(angle);
    if current == ideal {
        return angle;
    }
    let mut move_ = ideal - current;
    if ideal > current {
        if move_ >= 180.0 {
            move_ -= 360.0;
        }
    } else if move_ <= -180.0 {
        move_ += 360.0;
    }
    if move_ > 0.0 {
        if move_ > speed {
            move_ = speed;
        }
    } else if move_ < -speed {
        move_ = -speed;
    }
    crate::math::anglemod(current + move_)
}
