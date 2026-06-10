//! Differential parity for host.c's Host_FilterTime: the frozen C reference
//! (cref/host_ref.c) vs quakecore::host::host_filter_time. The realtime clock
//! advance, the render-cap gate, and the frametime clamp must match bit-for-bit
//! (all double-precision; the cvars promote to double).

use quakecore::host::{self, FilterTime};

extern "C" {
    fn hostref_filter_time(
        realtime: *mut f64,
        oldrealtime: *mut f64,
        host_frametime: *mut f64,
        time: f32,
        host_maxfps: f32,
        host_framerate: f32,
        timedemo: i32,
    ) -> i32;
}

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f64r(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * ((self.next() >> 11) as f64 / (1u64 << 53) as f64)
    }
}

#[test]
fn host_filter_time_parity() {
    let mut rng = Rng::new(0x405_71_7E);
    for _ in 0..500_000 {
        let oldrealtime = rng.f64r(0.0, 1000.0);
        // realtime usually just ahead of oldrealtime (a frame's worth)
        let realtime = oldrealtime + rng.f64r(0.0, 0.2);
        let time = rng.f64r(0.0, 0.1) as f32;
        let host_maxfps = [0.0f32, 60.0, 72.0, 144.0, 300.0][(rng.next() % 5) as usize];
        let host_framerate = if rng.next() % 8 == 0 { rng.f64r(0.0, 0.05) as f32 } else { 0.0 };
        let timedemo = (rng.next() % 4 == 0) as i32;

        let (mut rt_c, mut ort_c, mut hft_c) = (realtime, oldrealtime, 0.0f64);
        let ret_c = unsafe {
            hostref_filter_time(&mut rt_c, &mut ort_c, &mut hft_c, time, host_maxfps, host_framerate, timedemo)
        };

        let mut s = FilterTime { realtime, oldrealtime, host_frametime: 0.0 };
        let ret_r = host::host_filter_time(&mut s, time, host_maxfps, host_framerate, timedemo != 0);

        let tag = format!("rt {realtime} ort {oldrealtime} t {time} mfps {host_maxfps} fr {host_framerate} td {timedemo}");
        assert_eq!(ret_c != 0, ret_r, "return: {tag}");
        assert_eq!(rt_c.to_bits(), s.realtime.to_bits(), "realtime: {tag}");
        assert_eq!(ort_c.to_bits(), s.oldrealtime.to_bits(), "oldrealtime: {tag}");
        // host_frametime only meaningful when a frame runs
        if ret_r {
            assert_eq!(hft_c.to_bits(), s.host_frametime.to_bits(), "host_frametime: {tag}");
        }
    }
}
