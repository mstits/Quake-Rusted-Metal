//! Port of `mathlib.c` (Phase 1).
//!
//! These are plain Rust translations of the C math primitives. The C reference
//! is compiled with `-ffp-contract=off` (see difftest/build.rs), so the C side
//! performs ordinary rounded multiply/add with no FMA fusion — which ordinary
//! Rust arithmetic matches bit-for-bit. Transcendentals call the same libm the
//! C engine links, so `sin`/`cos`/`floor` results are identical.
//!
//! Float/double promotion is replicated exactly: where C stores a result into a
//! `float`, the Rust code truncates with `as f32`; where C computes in `double`
//! (libm calls, the angle/DEG2RAD scaling), the Rust code computes in `f64`.
//!
//! Parity phase: only plain functions live here, exercised by the difftest
//! harness. The `#[no_mangle]` canonical exports are added at promote (the same
//! commit that removes mathlib.c from build.sh).
#![allow(non_snake_case)]

use crate::ffi::mplane_t;

// The same libm the C engine links. Quake's math stores float angles, promotes
// to double for the call, and truncates the result back to float.
extern "C" {
    fn sin(x: f64) -> f64;
    fn cos(x: f64) -> f64;
    fn floor(x: f64) -> f64;
}

/// matches quakedef.h's M_PI (== glibc/Apple libm M_PI)
const M_PI: f64 = 3.14159265358979323846;

const PITCH: usize = 0;
const YAW: usize = 1;
const ROLL: usize = 2;

/// `DotProduct` macro / `_DotProduct` body: left-associative sum of products.
#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn ProjectPointOnPlane(dst: &mut [f32; 3], p: &[f32; 3], normal: &[f32; 3]) {
    let inv_denom = 1.0f32 / dot(normal, normal);
    let d = dot(normal, p) * inv_denom;
    let n = [
        normal[0] * inv_denom,
        normal[1] * inv_denom,
        normal[2] * inv_denom,
    ];
    dst[0] = p[0] - d * n[0];
    dst[1] = p[1] - d * n[1];
    dst[2] = p[2] - d * n[2];
}

/// assumes `src` is normalized
pub fn PerpendicularVector(dst: &mut [f32; 3], src: &[f32; 3]) {
    // find the smallest magnitude axially aligned vector
    let mut pos = 0usize;
    let mut minelem = 1.0f32;
    for i in 0..3 {
        if src[i].abs() < minelem {
            pos = i;
            minelem = src[i].abs();
        }
    }
    let mut tempvec = [0.0f32; 3];
    tempvec[pos] = 1.0f32;

    // project the point onto the plane defined by src, then normalize
    ProjectPointOnPlane(dst, &tempvec, src);
    VectorNormalize(dst);
}

pub fn RotatePointAroundVector(
    dst: &mut [f32; 3],
    dir: &[f32; 3],
    point: &[f32; 3],
    degrees: f32,
) {
    let vf = *dir;
    let mut vr = [0.0f32; 3];
    PerpendicularVector(&mut vr, dir);
    let mut vup = [0.0f32; 3];
    CrossProduct(&vr, &vf, &mut vup);

    let mut m = [[0.0f32; 3]; 3];
    m[0][0] = vr[0];
    m[1][0] = vr[1];
    m[2][0] = vr[2];
    m[0][1] = vup[0];
    m[1][1] = vup[1];
    m[2][1] = vup[2];
    m[0][2] = vf[0];
    m[1][2] = vf[1];
    m[2][2] = vf[2];

    let mut im = m; // memcpy(im, m, sizeof(im))
    im[0][1] = m[1][0];
    im[0][2] = m[2][0];
    im[1][0] = m[0][1];
    im[1][2] = m[2][1];
    im[2][0] = m[0][2];
    im[2][1] = m[1][2];

    // DEG2RAD(a) == (a * M_PI) / 180.0F, computed in double; same arg each call.
    let rad = (degrees as f64 * M_PI) / 180.0;
    let mut zrot = [[0.0f32; 3]; 3];
    zrot[2][2] = 1.0f32;
    zrot[0][0] = unsafe { cos(rad) } as f32;
    zrot[0][1] = unsafe { sin(rad) } as f32;
    zrot[1][0] = unsafe { -sin(rad) } as f32;
    zrot[1][1] = unsafe { cos(rad) } as f32;

    let mut tmpmat = [[0.0f32; 3]; 3];
    R_ConcatRotations(&m, &zrot, &mut tmpmat);
    let mut rot = [[0.0f32; 3]; 3];
    R_ConcatRotations(&tmpmat, &im, &mut rot);

    for i in 0..3 {
        dst[i] = rot[i][0] * point[0] + rot[i][1] * point[1] + rot[i][2] * point[2];
    }
}

pub fn anglemod(a: f32) -> f32 {
    // (360.0 / 65536) * ((int)(a * (65536 / 360.0)) & 65535)
    let n = (a as f64 * (65536.0 / 360.0)) as i32;
    ((360.0f64 / 65536.0) * ((n & 65535) as f64)) as f32
}

/// Returns 1, 2, or 1 + 2. `signbits` outside 0..=7 is the C `BOPS_Error` path
/// (it calls `Sys_Error` and never returns); the harness only fuzzes 0..=7, and
/// the `#[no_mangle]` export added at promote dispatches that case to Sys_Error.
pub fn BoxOnPlaneSide(emins: &[f32; 3], emaxs: &[f32; 3], p: &mplane_t) -> i32 {
    let n = &p.normal;
    let (dist1, dist2) = match p.signbits {
        0 => (
            n[0] * emaxs[0] + n[1] * emaxs[1] + n[2] * emaxs[2],
            n[0] * emins[0] + n[1] * emins[1] + n[2] * emins[2],
        ),
        1 => (
            n[0] * emins[0] + n[1] * emaxs[1] + n[2] * emaxs[2],
            n[0] * emaxs[0] + n[1] * emins[1] + n[2] * emins[2],
        ),
        2 => (
            n[0] * emaxs[0] + n[1] * emins[1] + n[2] * emaxs[2],
            n[0] * emins[0] + n[1] * emaxs[1] + n[2] * emins[2],
        ),
        3 => (
            n[0] * emins[0] + n[1] * emins[1] + n[2] * emaxs[2],
            n[0] * emaxs[0] + n[1] * emaxs[1] + n[2] * emins[2],
        ),
        4 => (
            n[0] * emaxs[0] + n[1] * emaxs[1] + n[2] * emins[2],
            n[0] * emins[0] + n[1] * emins[1] + n[2] * emaxs[2],
        ),
        5 => (
            n[0] * emins[0] + n[1] * emaxs[1] + n[2] * emins[2],
            n[0] * emaxs[0] + n[1] * emins[1] + n[2] * emaxs[2],
        ),
        6 => (
            n[0] * emaxs[0] + n[1] * emins[1] + n[2] * emins[2],
            n[0] * emins[0] + n[1] * emaxs[1] + n[2] * emaxs[2],
        ),
        7 => (
            n[0] * emins[0] + n[1] * emins[1] + n[2] * emins[2],
            n[0] * emaxs[0] + n[1] * emaxs[1] + n[2] * emaxs[2],
        ),
        _ => (0.0, 0.0), // BOPS_Error in C; unreachable in the fuzz domain
    };

    let mut sides = 0;
    if dist1 >= p.dist {
        sides = 1;
    }
    if dist2 < p.dist {
        sides |= 2;
    }
    sides
}

pub fn AngleVectors(
    angles: &[f32; 3],
    forward: &mut [f32; 3],
    right: &mut [f32; 3],
    up: &mut [f32; 3],
) {
    let scale = M_PI * 2.0 / 360.0;
    let angle = (angles[YAW] as f64 * scale) as f32;
    let sy = unsafe { sin(angle as f64) } as f32;
    let cy = unsafe { cos(angle as f64) } as f32;
    let angle = (angles[PITCH] as f64 * scale) as f32;
    let sp = unsafe { sin(angle as f64) } as f32;
    let cp = unsafe { cos(angle as f64) } as f32;
    let angle = (angles[ROLL] as f64 * scale) as f32;
    let sr = unsafe { sin(angle as f64) } as f32;
    let cr = unsafe { cos(angle as f64) } as f32;

    forward[0] = cp * cy;
    forward[1] = cp * sy;
    forward[2] = -sp;
    right[0] = -1.0f32 * sr * sp * cy + -1.0f32 * cr * -sy;
    right[1] = -1.0f32 * sr * sp * sy + -1.0f32 * cr * cy;
    right[2] = -1.0f32 * sr * cp;
    up[0] = cr * sp * cy + -sr * -sy;
    up[1] = cr * sp * sy + -sr * cy;
    up[2] = cr * cp;
}

pub fn VectorCompare(v1: &[f32; 3], v2: &[f32; 3]) -> i32 {
    for i in 0..3 {
        if v1[i] != v2[i] {
            return 0;
        }
    }
    1
}

pub fn VectorMA(veca: &[f32; 3], scale: f32, vecb: &[f32; 3], vecc: &mut [f32; 3]) {
    vecc[0] = veca[0] + scale * vecb[0];
    vecc[1] = veca[1] + scale * vecb[1];
    vecc[2] = veca[2] + scale * vecb[2];
}

pub fn _DotProduct(v1: &[f32; 3], v2: &[f32; 3]) -> f32 {
    dot(v1, v2)
}

pub fn _VectorSubtract(veca: &[f32; 3], vecb: &[f32; 3], out: &mut [f32; 3]) {
    out[0] = veca[0] - vecb[0];
    out[1] = veca[1] - vecb[1];
    out[2] = veca[2] - vecb[2];
}

pub fn _VectorAdd(veca: &[f32; 3], vecb: &[f32; 3], out: &mut [f32; 3]) {
    out[0] = veca[0] + vecb[0];
    out[1] = veca[1] + vecb[1];
    out[2] = veca[2] + vecb[2];
}

pub fn _VectorCopy(inv: &[f32; 3], out: &mut [f32; 3]) {
    out[0] = inv[0];
    out[1] = inv[1];
    out[2] = inv[2];
}

pub fn CrossProduct(v1: &[f32; 3], v2: &[f32; 3], cross: &mut [f32; 3]) {
    cross[0] = v1[1] * v2[2] - v1[2] * v2[1];
    cross[1] = v1[2] * v2[0] - v1[0] * v2[2];
    cross[2] = v1[0] * v2[1] - v1[1] * v2[0];
}

pub fn Length(v: &[f32; 3]) -> f32 {
    let mut length = 0.0f32;
    for i in 0..3 {
        length += v[i] * v[i];
    }
    length.sqrt() // sqrtf — IEEE correctly-rounded, identical to C
}

pub fn VectorNormalize(v: &mut [f32; 3]) -> f32 {
    let mut length = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    length = length.sqrt();

    if length != 0.0 {
        let ilength = 1.0f32 / length;
        v[0] *= ilength;
        v[1] *= ilength;
        v[2] *= ilength;
    }

    length
}

pub fn VectorInverse(v: &mut [f32; 3]) {
    v[0] = -v[0];
    v[1] = -v[1];
    v[2] = -v[2];
}

pub fn VectorScale(inv: &[f32; 3], scale: f32, out: &mut [f32; 3]) {
    out[0] = inv[0] * scale;
    out[1] = inv[1] * scale;
    out[2] = inv[2] * scale;
}

pub fn Q_log2(mut val: i32) -> i32 {
    let mut answer = 0;
    loop {
        val >>= 1;
        if val == 0 {
            break;
        }
        answer += 1;
    }
    answer
}

pub fn R_ConcatRotations(in1: &[[f32; 3]; 3], in2: &[[f32; 3]; 3], out: &mut [[f32; 3]; 3]) {
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = in1[r][0] * in2[0][c] + in1[r][1] * in2[1][c] + in1[r][2] * in2[2][c];
        }
    }
}

pub fn R_ConcatTransforms(in1: &[[f32; 4]; 3], in2: &[[f32; 4]; 3], out: &mut [[f32; 4]; 3]) {
    for r in 0..3 {
        out[r][0] = in1[r][0] * in2[0][0] + in1[r][1] * in2[1][0] + in1[r][2] * in2[2][0];
        out[r][1] = in1[r][0] * in2[0][1] + in1[r][1] * in2[1][1] + in1[r][2] * in2[2][1];
        out[r][2] = in1[r][0] * in2[0][2] + in1[r][1] * in2[1][2] + in1[r][2] * in2[2][2];
        out[r][3] =
            in1[r][0] * in2[0][3] + in1[r][1] * in2[1][3] + in1[r][2] * in2[2][3] + in1[r][3];
    }
}

/// Floor-based quotient/remainder. `denom <= 0` is the C `Sys_Error` path; this
/// plain function assumes `denom > 0` (the export added at promote guards it).
pub fn FloorDivMod(numer: f64, denom: f64) -> (i32, i32) {
    let q;
    let r;
    if numer >= 0.0 {
        let x = unsafe { floor(numer / denom) };
        q = x as i32;
        r = unsafe { floor(numer - (x * denom)) } as i32;
    } else {
        let x = unsafe { floor(-numer / denom) };
        let mut qq = -(x as i32);
        let mut rr = unsafe { floor(-numer - (x * denom)) } as i32;
        if rr != 0 {
            qq -= 1;
            rr = denom as i32 - rr;
        }
        q = qq;
        r = rr;
    }
    (q, r)
}

pub fn GreatestCommonDivisor(i1: i32, i2: i32) -> i32 {
    if i1 > i2 {
        if i2 == 0 {
            i1
        } else {
            GreatestCommonDivisor(i2, i1 % i2)
        }
    } else if i1 == 0 {
        i2
    } else {
        GreatestCommonDivisor(i1, i2 % i1)
    }
}

/// Inverts an 8.24 value to a 16.16 value.
pub fn Invert24To16(val: i32) -> i32 {
    if val < 256 {
        return -1; // 0xFFFFFFFF stored into int
    }
    ((65536.0f64 * 16777216.0f64 / (val as f64)) + 0.5) as i32
}

// =====================================================================
// C ABI exports (promote).
//
// These `#[no_mangle]` wrappers carry the canonical Quake symbol names so the C
// engine links against the Rust implementations once mathlib.c is removed from
// build.sh. They adapt C's `(vec3_t == float*)` / `float[3][N]` pointer ABI to
// the plain functions above. Living in a child module keeps the C-named symbols
// from colliding with the equally-named plain fns (whose symbols are mangled).
// =====================================================================
pub mod exports {
    use super::*;
    use core::ffi::{c_char, c_int};

    // The engine's fatal-error handler (sys layer). Used on the same invalid
    // inputs the C originals reject; it does not return.
    extern "C" {
        fn Sys_Error(error: *const c_char, ...);
    }

    #[inline]
    unsafe fn v3<'a>(p: *const f32) -> &'a [f32; 3] {
        &*(p as *const [f32; 3])
    }
    #[inline]
    unsafe fn v3m<'a>(p: *mut f32) -> &'a mut [f32; 3] {
        &mut *(p as *mut [f32; 3])
    }

    /// `vec3_t vec3_origin = {0,0,0};` — the engine-wide zero vector (read-only).
    #[no_mangle]
    pub static vec3_origin: [f32; 3] = [0.0, 0.0, 0.0];

    /// `int nanmask = 255 << 23;` — exponent mask used by the IS_NAN macro.
    #[no_mangle]
    pub static nanmask: c_int = 255 << 23;

    #[no_mangle]
    pub unsafe extern "C" fn ProjectPointOnPlane(dst: *mut f32, p: *const f32, normal: *const f32) {
        super::ProjectPointOnPlane(v3m(dst), v3(p), v3(normal));
    }

    #[no_mangle]
    pub unsafe extern "C" fn PerpendicularVector(dst: *mut f32, src: *const f32) {
        super::PerpendicularVector(v3m(dst), v3(src));
    }

    #[no_mangle]
    pub unsafe extern "C" fn RotatePointAroundVector(
        dst: *mut f32,
        dir: *const f32,
        point: *const f32,
        degrees: f32,
    ) {
        super::RotatePointAroundVector(v3m(dst), v3(dir), v3(point), degrees);
    }

    #[no_mangle]
    pub extern "C" fn anglemod(a: f32) -> f32 {
        super::anglemod(a)
    }

    /// Split out like the C original so ASM could call it; aborts via Sys_Error.
    #[no_mangle]
    pub unsafe extern "C" fn BOPS_Error() {
        Sys_Error(b"BoxOnPlaneSide:  Bad signbits\0".as_ptr() as *const c_char);
    }

    #[no_mangle]
    pub unsafe extern "C" fn BoxOnPlaneSide(
        emins: *const f32,
        emaxs: *const f32,
        p: *const mplane_t,
    ) -> c_int {
        let p = &*p;
        if p.signbits > 7 {
            BOPS_Error(); // does not return
        }
        super::BoxOnPlaneSide(v3(emins), v3(emaxs), p)
    }

    #[no_mangle]
    pub unsafe extern "C" fn AngleVectors(
        angles: *const f32,
        forward: *mut f32,
        right: *mut f32,
        up: *mut f32,
    ) {
        super::AngleVectors(v3(angles), v3m(forward), v3m(right), v3m(up));
    }

    #[no_mangle]
    pub unsafe extern "C" fn VectorCompare(v1: *const f32, v2: *const f32) -> c_int {
        super::VectorCompare(v3(v1), v3(v2))
    }

    #[no_mangle]
    pub unsafe extern "C" fn VectorMA(veca: *const f32, scale: f32, vecb: *const f32, vecc: *mut f32) {
        super::VectorMA(v3(veca), scale, v3(vecb), v3m(vecc));
    }

    #[no_mangle]
    pub unsafe extern "C" fn _DotProduct(v1: *const f32, v2: *const f32) -> f32 {
        super::_DotProduct(v3(v1), v3(v2))
    }

    #[no_mangle]
    pub unsafe extern "C" fn _VectorSubtract(veca: *const f32, vecb: *const f32, out: *mut f32) {
        super::_VectorSubtract(v3(veca), v3(vecb), v3m(out));
    }

    #[no_mangle]
    pub unsafe extern "C" fn _VectorAdd(veca: *const f32, vecb: *const f32, out: *mut f32) {
        super::_VectorAdd(v3(veca), v3(vecb), v3m(out));
    }

    #[no_mangle]
    pub unsafe extern "C" fn _VectorCopy(inv: *const f32, out: *mut f32) {
        super::_VectorCopy(v3(inv), v3m(out));
    }

    #[no_mangle]
    pub unsafe extern "C" fn CrossProduct(v1: *const f32, v2: *const f32, cross: *mut f32) {
        super::CrossProduct(v3(v1), v3(v2), v3m(cross));
    }

    #[no_mangle]
    pub unsafe extern "C" fn Length(v: *const f32) -> f32 {
        super::Length(v3(v))
    }

    #[no_mangle]
    pub unsafe extern "C" fn VectorNormalize(v: *mut f32) -> f32 {
        super::VectorNormalize(v3m(v))
    }

    #[no_mangle]
    pub unsafe extern "C" fn VectorInverse(v: *mut f32) {
        super::VectorInverse(v3m(v));
    }

    #[no_mangle]
    pub unsafe extern "C" fn VectorScale(inv: *const f32, scale: f32, out: *mut f32) {
        super::VectorScale(v3(inv), scale, v3m(out));
    }

    #[no_mangle]
    pub extern "C" fn Q_log2(val: c_int) -> c_int {
        super::Q_log2(val)
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_ConcatRotations(in1: *const f32, in2: *const f32, out: *mut f32) {
        super::R_ConcatRotations(
            &*(in1 as *const [[f32; 3]; 3]),
            &*(in2 as *const [[f32; 3]; 3]),
            &mut *(out as *mut [[f32; 3]; 3]),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_ConcatTransforms(in1: *const f32, in2: *const f32, out: *mut f32) {
        super::R_ConcatTransforms(
            &*(in1 as *const [[f32; 4]; 3]),
            &*(in2 as *const [[f32; 4]; 3]),
            &mut *(out as *mut [[f32; 4]; 3]),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn FloorDivMod(
        numer: f64,
        denom: f64,
        quotient: *mut c_int,
        rem: *mut c_int,
    ) {
        if denom <= 0.0 {
            Sys_Error(b"FloorDivMod: bad denominator %d\n\0".as_ptr() as *const c_char);
        }
        let (q, r) = super::FloorDivMod(numer, denom);
        *quotient = q;
        *rem = r;
    }

    #[no_mangle]
    pub extern "C" fn GreatestCommonDivisor(i1: c_int, i2: c_int) -> c_int {
        super::GreatestCommonDivisor(i1, i2)
    }

    #[no_mangle]
    pub extern "C" fn Invert24To16(val: c_int) -> c_int {
        super::Invert24To16(val)
    }
}
