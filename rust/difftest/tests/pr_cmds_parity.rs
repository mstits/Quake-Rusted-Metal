//! Differential parity for the pure QuakeC math builtins: frozen C reference
//! (cref/pr_cmds_ref.c) vs quakecore::pr_cmds_pure. Covered: PF_normalize,
//! PF_vlen, PF_vectoyaw, PF_vectoangles, PF_rint, PF_floor, PF_ceil, PF_fabs —
//! plus the explicit-input cores of PF_ftos / PF_vtos (the temp-string
//! formatters) and PF_changeyaw (the anglemod stepping).
//!
//! Both sides read the same `pr_globals` (defined in stubs.c, set per-iteration
//! by the harness). For each input we write OFS_PARM0, run the C builtin, snap
//! OFS_RETURN, then run the Rust builtin over the same block and bit-compare.
//! OFS_RETURN is reset to a NaN sentinel between runs so a missing write fails.
//! The ftos/vtos/changeyaw cores take their inputs explicitly instead (buffer /
//! edict fields supplied by the engine wrapper), so those tests compare the
//! produced C strings byte-for-byte and the returned angle bit-for-bit.

mod common;

use quakecore::pr_cmds_pure as rs;

extern "C" {
    static mut pr_globals: *mut f32;
    fn PF_normalize();
    fn PF_vlen();
    fn PF_vectoyaw();
    fn PF_vectoangles();
    fn PF_rint();
    fn PF_floor();
    fn PF_ceil();
    fn PF_fabs();
}

const OFS_RETURN: usize = 1;
const OFS_PARM0: usize = 4;
const NG: usize = 64;
const SENT: [u32; 3] = [0x7FC0_1234, 0x7FC0_5678, 0x7FC0_9ABC]; // quiet-NaN sentinels

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
    fn frange(&mut self, range: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        ((t * 2.0 - 1.0) * range as f64) as f32
    }
}

fn next_up(f: f32) -> f32 {
    f32::from_bits(f.to_bits().wrapping_add(1))
}
fn next_down(f: f32) -> f32 {
    f32::from_bits(f.to_bits().wrapping_sub(1))
}

/// Run the C builtin then the Rust builtin over the same `pr_globals` block and
/// bit-compare the first `ret_len` OFS_RETURN slots.
unsafe fn diff(
    buf: &mut [f32],
    cfn: unsafe extern "C" fn(),
    rfn: unsafe extern "C" fn(),
    ret_len: usize,
    ctx: &str,
) {
    pr_globals = buf.as_mut_ptr();
    for k in 0..3 {
        buf[OFS_RETURN + k] = f32::from_bits(SENT[k]);
    }
    cfn();
    let cret = [
        buf[OFS_RETURN].to_bits(),
        buf[OFS_RETURN + 1].to_bits(),
        buf[OFS_RETURN + 2].to_bits(),
    ];
    for k in 0..3 {
        buf[OFS_RETURN + k] = f32::from_bits(SENT[k]);
    }
    rfn();
    for k in 0..ret_len {
        let got = buf[OFS_RETURN + k].to_bits();
        assert_eq!(
            cret[k], got,
            "{ctx}: OFS_RETURN+{k}  C=0x{:08x} ({})  Rust=0x{:08x} ({})  parm=[{},{},{}]",
            cret[k],
            f32::from_bits(cret[k]),
            got,
            f32::from_bits(got),
            buf[OFS_PARM0],
            buf[OFS_PARM0 + 1],
            buf[OFS_PARM0 + 2],
        );
    }
}

fn gen_vec(rng: &mut Rng) -> [f32; 3] {
    match rng.u32() % 8 {
        0 => [0.0, 0.0, 0.0],
        1 => [0.0, 0.0, rng.frange(500.0)],
        2 => [0.0, 0.0, if rng.u32() & 1 == 0 { 0.0 } else { rng.frange(500.0) }],
        3 => {
            let mut v = [0.0; 3];
            v[(rng.u32() % 3) as usize] = if rng.u32() & 1 == 0 { 1.0 } else { -1.0 };
            v
        }
        4 => [rng.frange(0.001), rng.frange(0.001), rng.frange(0.001)],
        _ => [rng.frange(1000.0), rng.frange(1000.0), rng.frange(1000.0)],
    }
}

#[test]
fn vector_builtins_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap(); // shared pr_globals
    let mut rng = Rng::new(0x7EC0_FACE);
    let mut buf = vec![0f32; NG];
    for _ in 0..200_000 {
        let v = gen_vec(&mut rng);
        unsafe {
            for k in 0..3 {
                buf[OFS_PARM0 + k] = v[k];
            }
            diff(&mut buf, PF_normalize, rs::PF_normalize, 3, "normalize");
            diff(&mut buf, PF_vlen, rs::PF_vlen, 1, "vlen");
            diff(&mut buf, PF_vectoyaw, rs::PF_vectoyaw, 1, "vectoyaw");
            diff(&mut buf, PF_vectoangles, rs::PF_vectoangles, 3, "vectoangles");
        }
    }
    eprintln!("vector_builtins_parity: 200000 x4 builtins bit-exact");
}

/// Single floats biased toward half-integer boundaries (k+0.5 +/- a few ULPs),
/// where rint's rounding is most fragile, plus exact integers and general values.
fn gen_scalar(rng: &mut Rng) -> f32 {
    match rng.u32() % 6 {
        0 | 1 => {
            let k = (rng.u32() % 200_000) as i32 - 100_000;
            let mut b = k as f32 + 0.5;
            let steps = (rng.u32() % 9) as i32 - 4;
            for _ in 0..steps.abs() {
                b = if steps >= 0 { next_up(b) } else { next_down(b) };
            }
            b
        }
        2 => (rng.u32() % 200_000) as f32 - 100_000.0,
        3 => rng.frange(1.0),
        _ => rng.frange(1.0e6),
    }
}

/// PF_rint is `(int)(f +/- 0.5)`. In C the `0.5` literal is a double, so the add
/// happens in f64; the Rust port did it in f32. Those round differently right at
/// the half-integer boundaries — sweep them exhaustively to catch any divergence
/// (random fuzzing almost never lands on the exact `next_down(k+0.5)` values).
#[test]
fn rint_boundary_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut buf = vec![0f32; NG];
    for k in -100_000i32..=100_000 {
        let base = k as f32 + 0.5;
        for f in [next_down(base), base, next_up(base), k as f32, k as f32 + 0.25] {
            unsafe {
                buf[OFS_PARM0] = f;
                diff(&mut buf, PF_rint, rs::PF_rint, 1, "rint-boundary");
            }
        }
    }
    eprintln!("rint_boundary_parity: half-integer boundaries bit-exact");
}

#[test]
fn scalar_round_builtins_parity() {
    let _g = common::HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x5CA1_A123);
    let mut buf = vec![0f32; NG];
    for _ in 0..300_000 {
        let f = gen_scalar(&mut rng);
        unsafe {
            buf[OFS_PARM0] = f;
            diff(&mut buf, PF_rint, rs::PF_rint, 1, "rint");
            diff(&mut buf, PF_floor, rs::PF_floor, 1, "floor");
            diff(&mut buf, PF_ceil, rs::PF_ceil, 1, "ceil");
            diff(&mut buf, PF_fabs, rs::PF_fabs, 1, "fabs");
        }
    }
    eprintln!("scalar_round_builtins_parity: 300000 x4 builtins bit-exact");
}

// ---- ftos / vtos / changeyaw cores (explicit inputs, no pr_globals) ----

extern "C" {
    fn PF_ftos_core(v: f32, s: *mut std::ffi::c_char);
    fn PF_vtos_core(v: *const f32, s: *mut std::ffi::c_char);
    fn PF_changeyaw_core(angle: f32, ideal: f32, speed: f32) -> f32;
}

fn cstr(buf: &[u8]) -> &[u8] {
    &buf[..buf.iter().position(|&b| b == 0).expect("unterminated")]
}

/// Floats for the formatters: exact integers (the %d path, including the
/// saturating casts at the i32 edge), near-integers a few ULPs off, exact
/// quarters (the decimal half-to-even ties: 0.25 -> "  0.2"), tiny magnitudes
/// (the " -0.0" sign boundary), huge magnitudes (full 31-digit expansions),
/// non-finites, and general values.
fn gen_fmt_float(rng: &mut Rng) -> f32 {
    match rng.u32() % 10 {
        0 => ((rng.u32() % 200_001) as f32 - 100_000.0) as i32 as f32,
        1 => {
            let mut f = (rng.u32() % 200_001) as f32 - 100_000.0;
            for _ in 0..rng.u32() % 3 {
                f = if rng.u32() & 1 == 0 { next_up(f) } else { next_down(f) };
            }
            f
        }
        2 => ((rng.u32() % 400_001) as f32 - 200_000.0) / 4.0,
        3 => rng.frange(1e-3),
        4 => rng.frange(1e-40),
        5 => rng.frange(3e9), // straddles the i32 saturation edge
        6 => rng.frange(1e30),
        7 => match rng.u32() % 4 {
            0 => f32::NAN,
            1 => -f32::NAN,
            2 => f32::INFINITY,
            _ => f32::NEG_INFINITY,
        },
        _ => rng.frange(1000.0),
    }
}

#[test]
fn ftos_vtos_parity() {
    let mut rng = Rng::new(0xF705_5EED);
    for iter in 0..300_000 {
        let v = [gen_fmt_float(&mut rng), gen_fmt_float(&mut rng), gen_fmt_float(&mut rng)];

        // 256, not pr_string_temp's 128: three max-magnitude %5.1f expansions
        // exceed 128 and C sprintf would scribble past a smaller buffer
        let mut cbuf = [0xAAu8; 256];
        let mut rbuf = [0xAAu8; 256];
        unsafe { PF_ftos_core(v[0], cbuf.as_mut_ptr() as *mut std::ffi::c_char) };
        rs::ftos(v[0], &mut rbuf);
        assert_eq!(
            cstr(&cbuf),
            cstr(&rbuf),
            "iter {iter}: ftos({}) C={:?} Rust={:?}",
            v[0],
            String::from_utf8_lossy(cstr(&cbuf)),
            String::from_utf8_lossy(cstr(&rbuf))
        );

        let mut cbuf = [0xAAu8; 256];
        let mut rbuf = [0xAAu8; 256];
        unsafe { PF_vtos_core(v.as_ptr(), cbuf.as_mut_ptr() as *mut std::ffi::c_char) };
        rs::vtos(&v, &mut rbuf);
        assert_eq!(
            cstr(&cbuf),
            cstr(&rbuf),
            "iter {iter}: vtos({v:?}) C={:?} Rust={:?}",
            String::from_utf8_lossy(cstr(&cbuf)),
            String::from_utf8_lossy(cstr(&rbuf))
        );
    }
    eprintln!("ftos_vtos_parity: 300000 x2 formatters byte-exact");
}

/// Angles biased toward the interesting seams: ideal values exactly on the
/// anglemod lattice (where `current == ideal` early-outs), the +/-180 wrap,
/// and speed clamps (0, tiny, and larger than the remaining move).
#[test]
fn changeyaw_step_parity() {
    let mut rng = Rng::new(0xC4A6_E7A3);
    for iter in 0..1_000_000 {
        let angle = match rng.u32() % 4 {
            0 => (rng.u32() % 720) as f32 - 360.0,
            _ => rng.frange(10_000.0),
        };
        let ideal = match rng.u32() % 4 {
            // on-lattice: what vectoyaw/anglemod actually store in ideal_yaw
            0 | 1 => quakecore::math::anglemod(rng.frange(10_000.0)),
            2 => quakecore::math::anglemod(angle), // force the early-out
            _ => rng.frange(720.0),
        };
        let speed = match rng.u32() % 8 {
            0 => 0.0,
            1 => rng.frange(0.01).abs(),
            _ => rng.frange(45.0).abs(),
        };

        let c = unsafe { PF_changeyaw_core(angle, ideal, speed) };
        let r = rs::change_yaw_step(angle, ideal, speed);
        assert_eq!(
            c.to_bits(),
            r.to_bits(),
            "iter {iter}: changeyaw(angle={angle} ideal={ideal} speed={speed}) C={c} Rust={r}"
        );
    }
    eprintln!("changeyaw_step_parity: 1000000 steps bit-exact");
}
