//! Differential parity tests: C reference (mathlib.c, built -ffp-contract=off)
//! vs the Rust port, bit-for-bit. Float comparisons use `to_bits()` so NaN,
//! ±0, denormals, and infinities are diffed exactly rather than by `==`.

use quakecore::crc;
use quakecore::ffi::mplane_t;
use quakecore::math;

/// The C reference symbols (compiled by build.rs). Leading-underscore C names
/// like `_DotProduct` resolve correctly via the platform symbol prefix.
mod cref {
    use quakecore::ffi::mplane_t;
    extern "C" {
        pub fn ProjectPointOnPlane(dst: *mut f32, p: *const f32, normal: *const f32);
        pub fn PerpendicularVector(dst: *mut f32, src: *const f32);
        pub fn RotatePointAroundVector(
            dst: *mut f32,
            dir: *const f32,
            point: *const f32,
            degrees: f32,
        );
        pub fn anglemod(a: f32) -> f32;
        pub fn BoxOnPlaneSide(emins: *const f32, emaxs: *const f32, p: *const mplane_t) -> i32;
        pub fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
        pub fn VectorCompare(v1: *const f32, v2: *const f32) -> i32;
        pub fn VectorMA(veca: *const f32, scale: f32, vecb: *const f32, vecc: *mut f32);
        pub fn _DotProduct(v1: *const f32, v2: *const f32) -> f32;
        pub fn _VectorSubtract(a: *const f32, b: *const f32, out: *mut f32);
        pub fn _VectorAdd(a: *const f32, b: *const f32, out: *mut f32);
        pub fn _VectorCopy(inv: *const f32, out: *mut f32);
        pub fn CrossProduct(v1: *const f32, v2: *const f32, cross: *mut f32);
        pub fn Length(v: *const f32) -> f32;
        pub fn VectorNormalize(v: *mut f32) -> f32;
        pub fn VectorInverse(v: *mut f32);
        pub fn VectorScale(inv: *const f32, scale: f32, out: *mut f32);
        pub fn Q_log2(val: i32) -> i32;
        pub fn R_ConcatRotations(in1: *const f32, in2: *const f32, out: *mut f32);
        pub fn R_ConcatTransforms(in1: *const f32, in2: *const f32, out: *mut f32);
        pub fn FloorDivMod(numer: f64, denom: f64, quotient: *mut i32, rem: *mut i32);
        pub fn GreatestCommonDivisor(i1: i32, i2: i32) -> i32;
        pub fn Invert24To16(val: i32) -> i32;
        pub fn CRC_Init(crcvalue: *mut u16);
        pub fn CRC_ProcessByte(crcvalue: *mut u16, data: u8);
        pub fn CRC_Value(crcvalue: u16) -> u16;
    }
}

// ---- deterministic input generation ------------------------------------

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed)
    }
    fn next_u64(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    /// A finite f32 biased toward edge cases (±0, ±1, denormals, huge values).
    ///
    /// Deliberately excludes NaN/inf *inputs*. NaN payload/sign bits are not a
    /// behavioral contract: clang preserves an injected NaN's payload while LLVM
    /// is free to canonicalize it, and `-1*x` (clang `fneg`) vs `-1.0*x` (Rust
    /// `fmul`) flip NaN signs differently — all irrelevant to the engine, which
    /// never feeds NaN/inf into mathlib. Huge finite values still exercise the
    /// overflow→inf and invalid-op→canonical-NaN paths, which DO match bit-for-
    /// bit (a freshly generated default NaN, not a propagated payload).
    fn f32_finite(&mut self) -> f32 {
        let r = self.next_u64();
        match r % 12 {
            0 => 0.0,
            1 => -0.0,
            2 => 1.0,
            3 => -1.0,
            4 => f32::MIN_POSITIVE,
            5 => f32::from_bits(1), // smallest denormal
            6 => f32::MAX,
            7 => f32::MIN,
            _ => {
                // random finite: force exponent != 0xFF so it's never inf/NaN
                let mut b = self.next_u32();
                if (b >> 23) & 0xFF == 0xFF {
                    b &= !(1u32 << 30);
                }
                f32::from_bits(b)
            }
        }
    }
    fn vec_any(&mut self) -> [f32; 3] {
        [self.f32_finite(), self.f32_finite(), self.f32_finite()]
    }
    fn f32_range(&mut self, lo: f64, hi: f64) -> f32 {
        let t = (self.next_u32() as f64) / (u32::MAX as f64);
        (lo + t * (hi - lo)) as f32
    }
    fn f64_range(&mut self, lo: f64, hi: f64) -> f64 {
        let t = (self.next_u64() as f64) / (u64::MAX as f64);
        lo + t * (hi - lo)
    }
    fn i32_range(&mut self, lo: i32, hi: i32) -> i32 {
        let span = (hi as i64 - lo as i64) as u64;
        (lo as i64 + (self.next_u64() % span) as i64) as i32
    }
}

// ---- bit-exact comparison helpers --------------------------------------

#[track_caller]
fn eq_f32(c: f32, r: f32, what: &str) {
    assert_eq!(
        c.to_bits(),
        r.to_bits(),
        "{what}: C={c:?} (0x{:08x}) != Rust={r:?} (0x{:08x})",
        c.to_bits(),
        r.to_bits()
    );
}

#[track_caller]
fn eq_vec(c: &[f32; 3], r: &[f32; 3], what: &str) {
    for i in 0..3 {
        eq_f32(c[i], r[i], &format!("{what}[{i}]"));
    }
}

const N: usize = 300_000;

// ---- the per-function parity tests -------------------------------------

#[test]
fn dot_product_parity() {
    let mut rng = Rng::new(1);
    for _ in 0..N {
        let (a, b) = (rng.vec_any(), rng.vec_any());
        let c = unsafe { cref::_DotProduct(a.as_ptr(), b.as_ptr()) };
        let r = math::_DotProduct(&a, &b);
        eq_f32(c, r, "DotProduct");
    }
}

#[test]
fn cross_product_parity() {
    let mut rng = Rng::new(2);
    for _ in 0..N {
        let (a, b) = (rng.vec_any(), rng.vec_any());
        let mut cc = [0.0f32; 3];
        let mut rc = [0.0f32; 3];
        unsafe { cref::CrossProduct(a.as_ptr(), b.as_ptr(), cc.as_mut_ptr()) };
        math::CrossProduct(&a, &b, &mut rc);
        eq_vec(&cc, &rc, "CrossProduct");
    }
}

#[test]
fn vector_ma_parity() {
    let mut rng = Rng::new(3);
    for _ in 0..N {
        let (a, b) = (rng.vec_any(), rng.vec_any());
        let s = rng.f32_finite();
        let mut cc = [0.0f32; 3];
        let mut rc = [0.0f32; 3];
        unsafe { cref::VectorMA(a.as_ptr(), s, b.as_ptr(), cc.as_mut_ptr()) };
        math::VectorMA(&a, s, &b, &mut rc);
        eq_vec(&cc, &rc, "VectorMA");
    }
}

#[test]
fn add_sub_copy_scale_inverse_parity() {
    let mut rng = Rng::new(4);
    for _ in 0..N {
        let (a, b) = (rng.vec_any(), rng.vec_any());
        let s = rng.f32_finite();
        let (mut c1, mut r1) = ([0.0f32; 3], [0.0f32; 3]);
        unsafe { cref::_VectorAdd(a.as_ptr(), b.as_ptr(), c1.as_mut_ptr()) };
        math::_VectorAdd(&a, &b, &mut r1);
        eq_vec(&c1, &r1, "VectorAdd");

        unsafe { cref::_VectorSubtract(a.as_ptr(), b.as_ptr(), c1.as_mut_ptr()) };
        math::_VectorSubtract(&a, &b, &mut r1);
        eq_vec(&c1, &r1, "VectorSubtract");

        unsafe { cref::_VectorCopy(a.as_ptr(), c1.as_mut_ptr()) };
        math::_VectorCopy(&a, &mut r1);
        eq_vec(&c1, &r1, "VectorCopy");

        unsafe { cref::VectorScale(a.as_ptr(), s, c1.as_mut_ptr()) };
        math::VectorScale(&a, s, &mut r1);
        eq_vec(&c1, &r1, "VectorScale");

        let mut cv = a;
        let mut rv = a;
        unsafe { cref::VectorInverse(cv.as_mut_ptr()) };
        math::VectorInverse(&mut rv);
        eq_vec(&cv, &rv, "VectorInverse");
    }
}

#[test]
fn vector_compare_parity() {
    let mut rng = Rng::new(5);
    for _ in 0..N {
        // mix of equal and unequal vectors
        let a = rng.vec_any();
        let b = if rng.next_u64() % 3 == 0 { a } else { rng.vec_any() };
        let c = unsafe { cref::VectorCompare(a.as_ptr(), b.as_ptr()) };
        let r = math::VectorCompare(&a, &b);
        assert_eq!(c, r, "VectorCompare C={c} Rust={r} a={a:?} b={b:?}");
    }
}

#[test]
fn length_and_normalize_parity() {
    let mut rng = Rng::new(6);
    for _ in 0..N {
        let v = rng.vec_any();
        let cl = unsafe { cref::Length(v.as_ptr()) };
        let rl = math::Length(&v);
        eq_f32(cl, rl, "Length");

        let mut cv = v;
        let mut rv = v;
        let cret = unsafe { cref::VectorNormalize(cv.as_mut_ptr()) };
        let rret = math::VectorNormalize(&mut rv);
        eq_f32(cret, rret, "VectorNormalize ret");
        eq_vec(&cv, &rv, "VectorNormalize vec");
    }
}

#[test]
fn project_and_perpendicular_parity() {
    let mut rng = Rng::new(7);
    for _ in 0..N {
        let (p, normal) = (rng.vec_any(), rng.vec_any());
        let mut cd = [0.0f32; 3];
        let mut rd = [0.0f32; 3];
        unsafe { cref::ProjectPointOnPlane(cd.as_mut_ptr(), p.as_ptr(), normal.as_ptr()) };
        math::ProjectPointOnPlane(&mut rd, &p, &normal);
        eq_vec(&cd, &rd, "ProjectPointOnPlane");

        let src = rng.vec_any();
        unsafe { cref::PerpendicularVector(cd.as_mut_ptr(), src.as_ptr()) };
        math::PerpendicularVector(&mut rd, &src);
        eq_vec(&cd, &rd, "PerpendicularVector");
    }
}

#[test]
fn angle_vectors_parity() {
    let mut rng = Rng::new(8);
    for _ in 0..N {
        // Finite angles. (inf/NaN angles make sin/cos return NaN, whose sign
        // then diverges under -1*x vs -1.0*x — not an engine-relevant domain.)
        let angles = [
            rng.f32_range(-1000.0, 1000.0),
            rng.f32_range(-1000.0, 1000.0),
            rng.f32_range(-1000.0, 1000.0),
        ];
        let (mut cf, mut cr, mut cu) = ([0.0f32; 3], [0.0f32; 3], [0.0f32; 3]);
        let (mut rf, mut rr, mut ru) = ([0.0f32; 3], [0.0f32; 3], [0.0f32; 3]);
        unsafe {
            cref::AngleVectors(angles.as_ptr(), cf.as_mut_ptr(), cr.as_mut_ptr(), cu.as_mut_ptr())
        };
        math::AngleVectors(&angles, &mut rf, &mut rr, &mut ru);
        eq_vec(&cf, &rf, "AngleVectors forward");
        eq_vec(&cr, &rr, "AngleVectors right");
        eq_vec(&cu, &ru, "AngleVectors up");
    }
}

#[test]
fn rotate_point_around_vector_parity() {
    let mut rng = Rng::new(9);
    for _ in 0..N {
        let dir = [
            rng.f32_range(-1.0, 1.0),
            rng.f32_range(-1.0, 1.0),
            rng.f32_range(-1.0, 1.0),
        ];
        let point = [
            rng.f32_range(-1000.0, 1000.0),
            rng.f32_range(-1000.0, 1000.0),
            rng.f32_range(-1000.0, 1000.0),
        ];
        let degrees = rng.f32_range(-720.0, 720.0);
        let mut cd = [0.0f32; 3];
        let mut rd = [0.0f32; 3];
        unsafe {
            cref::RotatePointAroundVector(cd.as_mut_ptr(), dir.as_ptr(), point.as_ptr(), degrees)
        };
        math::RotatePointAroundVector(&mut rd, &dir, &point, degrees);
        eq_vec(&cd, &rd, "RotatePointAroundVector");
    }
}

#[test]
fn concat_rotations_parity() {
    let mut rng = Rng::new(10);
    for _ in 0..N {
        let mut a = [[0.0f32; 3]; 3];
        let mut b = [[0.0f32; 3]; 3];
        for m in [&mut a, &mut b] {
            for row in m.iter_mut() {
                for x in row.iter_mut() {
                    *x = rng.f32_finite();
                }
            }
        }
        let mut co = [[0.0f32; 3]; 3];
        let mut ro = [[0.0f32; 3]; 3];
        unsafe {
            cref::R_ConcatRotations(a.as_ptr() as _, b.as_ptr() as _, co.as_mut_ptr() as _)
        };
        math::R_ConcatRotations(&a, &b, &mut ro);
        for i in 0..3 {
            eq_vec(&co[i], &ro[i], "R_ConcatRotations");
        }
    }
}

#[test]
fn concat_transforms_parity() {
    let mut rng = Rng::new(11);
    for _ in 0..N {
        let mut a = [[0.0f32; 4]; 3];
        let mut b = [[0.0f32; 4]; 3];
        for m in [&mut a, &mut b] {
            for row in m.iter_mut() {
                for x in row.iter_mut() {
                    *x = rng.f32_finite();
                }
            }
        }
        let mut co = [[0.0f32; 4]; 3];
        let mut ro = [[0.0f32; 4]; 3];
        unsafe {
            cref::R_ConcatTransforms(a.as_ptr() as _, b.as_ptr() as _, co.as_mut_ptr() as _)
        };
        math::R_ConcatTransforms(&a, &b, &mut ro);
        for i in 0..3 {
            for j in 0..4 {
                eq_f32(co[i][j], ro[i][j], "R_ConcatTransforms");
            }
        }
    }
}

#[test]
fn box_on_plane_side_parity() {
    let mut rng = Rng::new(12);
    for _ in 0..N {
        let p = mplane_t {
            normal: rng.vec_any(),
            dist: rng.f32_finite(),
            type_: rng.i32_range(0, 6) as u8,
            signbits: rng.i32_range(0, 8) as u8, // defined domain 0..=7
            pad: [0, 0],
        };
        let emins = rng.vec_any();
        let emaxs = rng.vec_any();
        let c = unsafe { cref::BoxOnPlaneSide(emins.as_ptr(), emaxs.as_ptr(), &p) };
        let r = math::BoxOnPlaneSide(&emins, &emaxs, &p);
        assert_eq!(c, r, "BoxOnPlaneSide C={c} Rust={r} signbits={}", p.signbits);
    }
}

#[test]
fn anglemod_parity() {
    let mut rng = Rng::new(13);
    for _ in 0..N {
        // bounded to the domain where C's float->int cast is defined
        let a = rng.f32_range(-100_000.0, 100_000.0);
        let c = unsafe { cref::anglemod(a) };
        let r = math::anglemod(a);
        eq_f32(c, r, "anglemod");
    }
}

#[test]
fn q_log2_parity() {
    let mut rng = Rng::new(14);
    for _ in 0..N {
        let v = rng.i32_range(1, i32::MAX); // positive (negative => infinite loop in C)
        let c = unsafe { cref::Q_log2(v) };
        let r = math::Q_log2(v);
        assert_eq!(c, r, "Q_log2({v}) C={c} Rust={r}");
    }
}

#[test]
fn gcd_parity() {
    let mut rng = Rng::new(15);
    for _ in 0..N {
        let a = rng.i32_range(0, 1_000_000);
        let b = rng.i32_range(0, 1_000_000);
        let c = unsafe { cref::GreatestCommonDivisor(a, b) };
        let r = math::GreatestCommonDivisor(a, b);
        assert_eq!(c, r, "GCD({a},{b}) C={c} Rust={r}");
    }
}

#[test]
fn invert24to16_parity() {
    let mut rng = Rng::new(16);
    for _ in 0..N {
        // < 256 (incl. negatives) => -1 branch; >= 1024 keeps the computed
        // result within i32 (C's cast is UB in the (255, ~512] gap, so skip it).
        let v = if rng.next_u64() % 2 == 0 {
            rng.i32_range(i32::MIN, 256)
        } else {
            rng.i32_range(1024, i32::MAX)
        };
        let c = unsafe { cref::Invert24To16(v) };
        let r = math::Invert24To16(v);
        assert_eq!(c, r, "Invert24To16({v}) C={c} Rust={r}");
    }
}

#[test]
fn floor_div_mod_parity() {
    let mut rng = Rng::new(17);
    for _ in 0..N {
        let numer = rng.f64_range(-1_000_000.0, 1_000_000.0);
        let denom = rng.f64_range(1.0, 10_000.0); // > 0 (denom<=0 => Sys_Error)
        let (mut cq, mut cr) = (0i32, 0i32);
        unsafe { cref::FloorDivMod(numer, denom, &mut cq, &mut cr) };
        let (rq, rr) = math::FloorDivMod(numer, denom);
        assert_eq!((cq, cr), (rq, rr), "FloorDivMod({numer},{denom})");
    }
}

#[test]
fn crc_process_byte_parity() {
    // Fuzz the full (crcvalue, data) space directly, independent of init.
    let mut rng = Rng::new(18);
    for _ in 0..N {
        let start = rng.next_u32() as u16;
        let data = rng.next_u32() as u8;
        let mut cv = start;
        let mut rv = start;
        unsafe { cref::CRC_ProcessByte(&mut cv, data) };
        crc::CRC_ProcessByte(&mut rv, data);
        assert_eq!(cv, rv, "CRC_ProcessByte(0x{start:04x}, 0x{data:02x})");
    }
}

#[test]
fn crc_full_sequence_parity() {
    // init -> process a random buffer byte by byte -> value, comparing each step.
    let mut rng = Rng::new(19);
    for _ in 0..20_000 {
        let len = (rng.next_u32() % 600) as usize;
        let mut cv = 0u16;
        let mut rv = 0u16;
        unsafe { cref::CRC_Init(&mut cv) };
        crc::CRC_Init(&mut rv);
        assert_eq!(cv, rv, "CRC_Init");
        for _ in 0..len {
            let b = rng.next_u32() as u8;
            unsafe { cref::CRC_ProcessByte(&mut cv, b) };
            crc::CRC_ProcessByte(&mut rv, b);
            assert_eq!(cv, rv, "CRC_ProcessByte step");
        }
        let cval = unsafe { cref::CRC_Value(cv) };
        let rval = crc::CRC_Value(rv);
        assert_eq!(cval, rval, "CRC_Value");
    }
}
