//! Differential parity for the LIVE r_sky.c cores: the frozen C reference
//! (cref/r_sky_ref.c) vs quakecore::r_sky. Covered: R_InitSky (splitting a
//! fuzzed 256x128 sky texture into the top-overlay/bottom-layer/mask buffers,
//! compared byte-for-byte) and R_SetSkyFrame (the cl.time -> scroll-phase
//! math, compared on .to_bits()). The dead compositors (R_MakeSky /
//! R_GenSkyTile / R_GenSkyTile16) were deleted, not ported — no suite.

use quakecore::r_sky;
use std::ffi::c_int;

extern "C" {
    fn Ref_R_InitSky(src: *const u8, newsky: *mut u8, bottomsky: *mut u8, bottommask: *mut u8);
    fn Ref_R_SetSkyFrame(
        cltime: f64,
        iskyspeed: c_int,
        iskyspeed2: c_int,
        out_skyspeed: *mut f32,
        out_skyspeed2: *mut f32,
        out_skytime: *mut f32,
    );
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
}

#[test]
fn init_sky_parity() {
    let mut rng = Rng::new(0x5C1E);
    for round in 0..2_000 {
        // a fuzzed 256x128 sky texture; zero-heavy so the transparent-texel
        // mask branch is exercised as often as the opaque one
        let mut src = vec![0u8; r_sky::SKY_SRC_BYTES];
        let zero_bias = rng.u32() % 4; // 0..=3 of 4 lanes forced transparent
        for b in src.iter_mut() {
            let v = rng.u32();
            *b = if v % 4 < zero_bias { 0 } else { (v >> 8) as u8 };
        }

        let mut c_newsky = vec![0u8; r_sky::NEWSKY_BYTES];
        let mut c_bottomsky = vec![0u8; r_sky::BOTTOMSKY_BYTES];
        let mut c_bottommask = vec![0u8; r_sky::BOTTOMSKY_BYTES];
        let mut r_newsky = vec![0u8; r_sky::NEWSKY_BYTES];
        let mut r_bottomsky = vec![0u8; r_sky::BOTTOMSKY_BYTES];
        let mut r_bottommask = vec![0u8; r_sky::BOTTOMSKY_BYTES];

        unsafe {
            Ref_R_InitSky(
                src.as_ptr(),
                c_newsky.as_mut_ptr(),
                c_bottomsky.as_mut_ptr(),
                c_bottommask.as_mut_ptr(),
            );
            r_sky::init_sky(
                src.as_ptr(),
                r_newsky.as_mut_ptr(),
                r_bottomsky.as_mut_ptr(),
                r_bottommask.as_mut_ptr(),
            );
        }

        assert_eq!(c_newsky, r_newsky, "round {round} newsky");
        assert_eq!(c_bottomsky, r_bottomsky, "round {round} bottomsky");
        assert_eq!(c_bottommask, r_bottommask, "round {round} bottommask");
    }
    eprintln!("init_sky_parity: 2000 sky textures byte-exact");
}

#[test]
fn set_sky_frame_parity() {
    let mut rng = Rng::new(0x5e7_5c1);
    for round in 0..200_000u64 {
        // cl.time is non-negative for the life of a connection
        let cltime = (rng.u32() as f64 / u32::MAX as f64) * 1.0e6;
        // the engine's values are the constants 8/2; fuzz positive pairs too
        let (s1, s2) = if rng.u32() % 4 == 0 {
            (8, 2)
        } else {
            (1 + (rng.u32() % 64) as c_int, 1 + (rng.u32() % 64) as c_int)
        };

        let mut c_speed = 0.0f32;
        let mut c_speed2 = 0.0f32;
        let mut c_time = 0.0f32;
        unsafe {
            Ref_R_SetSkyFrame(cltime, s1, s2, &mut c_speed, &mut c_speed2, &mut c_time);
        }
        let (r_speed, r_speed2, r_time) = r_sky::set_sky_frame(cltime, s1, s2);

        assert_eq!(
            (c_speed.to_bits(), c_speed2.to_bits(), c_time.to_bits()),
            (r_speed.to_bits(), r_speed2.to_bits(), r_time.to_bits()),
            "round {round} cltime {cltime} speeds {s1}/{s2}"
        );
    }
    eprintln!("set_sky_frame_parity: 200000 frames bit-exact");
}
