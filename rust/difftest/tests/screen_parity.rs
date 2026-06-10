//! Differential parity for screen.c's CalcFov: cref/screen_ref.c vs
//! quakecore::screen::calc_fov. The horizontal->vertical FOV trig (tan/atan/M_PI
//! in double, the 360 int divisors keeping partials in float) must match bit-exact.

use quakecore::screen;

extern "C" {
    fn screenref_calc_fov(fov_x: f32, width: f32, height: f32) -> f32;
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
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

#[test]
fn calc_fov_parity() {
    let mut rng = Rng::new(0xF0F_CA1C);
    for _ in 0..500_000 {
        let fov_x = rng.f(1.0, 179.0); // valid range (C Sys_Errors outside)
        let width = rng.f(1.0, 5000.0);
        let height = rng.f(1.0, 5000.0);
        let c = unsafe { screenref_calc_fov(fov_x, width, height) };
        let r = screen::calc_fov(fov_x, width, height);
        assert_eq!(c.to_bits(), r.to_bits(), "fov_x {fov_x} w {width} h {height} -> c {c} r {r}");
    }
}

extern "C" {
    fn screenref_pcx_encode(data: *const u8, width: i32, height: i32, rowbytes: i32, palette: *const u8, out: *mut u8) -> i32;
}

#[test]
fn pcx_encode_parity() {
    let mut rng = Rng::new(0x9C_E_70F);
    for _ in 0..60_000 {
        let width = (rng.next() % 64 + 1) as i32;
        let height = (rng.next() % 64 + 1) as i32;
        let rowbytes = width + (rng.next() % 8) as i32; // row stride >= width
        let data: Vec<u8> = (0..(height * rowbytes) as usize).map(|_| (rng.next() & 0xff) as u8).collect();
        let palette: Vec<u8> = (0..768).map(|_| (rng.next() & 0xff) as u8).collect();
        let pal: &[u8; 768] = palette.as_slice().try_into().unwrap();
        let cap = 128 + (width * height * 2) as usize + 1 + 768 + 16;
        let mut out_c = vec![0u8; cap];
        let mut out_r = vec![0u8; cap];
        let len_c = unsafe {
            screenref_pcx_encode(data.as_ptr(), width, height, rowbytes, palette.as_ptr(), out_c.as_mut_ptr())
        };
        let len_r = screen::pcx_encode(&data, width, height, rowbytes, pal, &mut out_r);
        assert_eq!(len_c as usize, len_r, "length: w {width} h {height} rb {rowbytes}");
        assert_eq!(&out_c[..len_r], &out_r[..len_r], "bytes: w {width} h {height} rb {rowbytes}");
    }
}
