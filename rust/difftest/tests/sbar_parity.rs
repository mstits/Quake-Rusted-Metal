//! Differential parity for sbar.c's Sbar_itoa: the frozen C reference
//! (cref/sbar_ref.c) vs quakecore::sbar::sbar_itoa. The formatted bytes and the
//! returned length must match bit-for-bit across the valid range (|num| < 1e9).

use quakecore::sbar;

extern "C" {
    fn sbar_ref_itoa(num: i32, buf: *mut u8) -> i32;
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
}

#[test]
fn sbar_itoa_parity() {
    let mut rng = Rng::new(0x5BA2_17A0);
    for _ in 0..500_000 {
        // valid range: |num| < 1e9 (above that the C overflows pow10). Bias toward
        // small magnitudes (HUD values) but cover up to 9 digits and the sign.
        let mag = (rng.next() % 1_000_000_000) as i32;
        let num = if rng.next() & 1 == 0 { mag } else { -mag };

        let mut cbuf = [0u8; 16];
        let mut rbuf = [0u8; 16];
        let clen = unsafe { sbar_ref_itoa(num, cbuf.as_mut_ptr()) };
        let rlen = sbar::sbar_itoa(num, &mut rbuf);

        assert_eq!(clen, rlen, "Sbar_itoa len for {num}");
        assert_eq!(cbuf, rbuf, "Sbar_itoa bytes for {num}");
    }
}
