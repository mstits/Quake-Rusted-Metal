//! Differential parity for ClipVelocity — the slide/backoff every SV_FlyMove
//! bounce and step uses: frozen C reference (cref/sv_phys_ref.c) vs
//! quakecore::sv_phys_pure::clip_velocity. Pure function (velocity + plane normal
//! + overbounce in, clipped velocity + blocked flags out), no shared state — just
//! fuzz the inputs and bit-compare the outputs.

use quakecore::sv_phys_pure;
use std::ffi::c_int;

extern "C" {
    fn ClipVelocity(v_in: *const f32, normal: *const f32, out: *mut f32, overbounce: f32) -> c_int;
}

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

/// Plane normals that exercise every branch: floor (z>0), step (z==0), ceiling
/// (z<0), axis-aligned, and arbitrary directions (the DotProduct path).
fn pick_normal(rng: &mut Rng) -> [f32; 3] {
    match rng.u32() % 6 {
        0 => [0.0, 0.0, 1.0],
        1 => [0.0, 0.0, -1.0],
        2 => [rng.frange(1.0), rng.frange(1.0), 0.0], // normal[2] exactly 0
        3 => {
            let mut n = [0.0; 3];
            n[(rng.u32() % 2) as usize] = if rng.u32() & 1 == 0 { 1.0 } else { -1.0 };
            n
        }
        _ => {
            let mut n = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len > 1e-6 {
                for c in &mut n {
                    *c /= len;
                }
            }
            n
        }
    }
}

#[test]
fn clip_velocity_parity() {
    let mut rng = Rng::new(0xC11F_B0FF);
    for _ in 0..1_000_000 {
        // mostly modest, occasionally tiny so the STOP_EPSILON clamp (|out| < 0.1
        // -> 0) fires and is compared on both sides.
        let scale = if rng.u32() % 8 == 0 { 0.2 } else { 800.0 };
        let v_in = [rng.frange(scale), rng.frange(scale), rng.frange(scale)];
        let normal = pick_normal(&mut rng);
        let overbounce = match rng.u32() % 4 {
            0 => 1.0,
            1 => 1.5,
            2 => 2.0,
            _ => 1.0 + rng.frange(1.0).abs(),
        };

        unsafe {
            let mut out_c = [0f32; 3];
            let b_c = ClipVelocity(v_in.as_ptr(), normal.as_ptr(), out_c.as_mut_ptr(), overbounce);
            let mut out_r = [0f32; 3];
            let b_r = sv_phys_pure::clip_velocity(&v_in, &normal, &mut out_r, overbounce);

            assert_eq!(b_c, b_r, "blocked: v={v_in:?} n={normal:?} ob={overbounce}");
            for k in 0..3 {
                assert_eq!(
                    out_c[k].to_bits(),
                    out_r[k].to_bits(),
                    "out[{k}]: v={v_in:?} n={normal:?} ob={overbounce} (C={} Rust={})",
                    out_c[k],
                    out_r[k]
                );
            }
        }
    }
    eprintln!("clip_velocity_parity: 1000000 clips bit-exact");
}
