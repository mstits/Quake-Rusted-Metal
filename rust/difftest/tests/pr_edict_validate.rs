//! Validation/fuzz tests for the progs.dat load-time sandbox check
//! (quakecore::pr_edict::validate_progs). It's a pure function over the file
//! image, so no C reference is needed: it must accept the real progs.dat,
//! reject structural corruption, and — the safety property — never panic or
//! read out of bounds on ANY input.

mod common;

use common::{pak0_path, pak_extract};
use quakecore::pr_edict::{validate_progs, ProgsError};

fn load_progs() -> Option<Vec<u8>> {
    let pak = std::fs::read(pak0_path()).ok()?;
    pak_extract(&pak, "progs.dat")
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
fn real_progs_validates() {
    let Some(p) = load_progs() else {
        eprintln!("skip: id1/pak0.pak not present");
        return;
    };
    assert_eq!(validate_progs(&p), Ok(()), "the real progs.dat must validate");
    eprintln!("real_progs_validates: progs.dat ({} bytes) OK", p.len());
}

#[test]
fn corrupt_progs_rejected_without_panic() {
    let Some(base) = load_progs() else {
        eprintln!("skip: id1/pak0.pak not present");
        return;
    };

    // Targeted: pushing any lump offset past EOF must be rejected, not read OOB.
    // (header field offsets: ofs_statements@8, ofs_functions@32, strings@40, globals@48)
    for field in [8usize, 16, 24, 32, 40, 48] {
        let mut p = base.clone();
        let bad = (base.len() as i32 + 4096).to_le_bytes();
        p[field..field + 4].copy_from_slice(&bad);
        assert!(
            matches!(validate_progs(&p), Err(ProgsError::LumpOutOfBounds(_))),
            "out-of-bounds lump offset @{field} must be rejected"
        );
    }
    // Negative count must be rejected.
    {
        let mut p = base.clone();
        p[12..16].copy_from_slice(&(-1i32).to_le_bytes()); // numstatements = -1
        assert!(validate_progs(&p).is_err(), "negative count must be rejected");
    }

    // The safety property: never panic / read OOB on ANY input.
    let mut rng = Rng::new(0x9001);
    for _ in 0..300_000 {
        let mut p = base.clone();
        for _ in 0..(1 + rng.u32() % 12) {
            let i = (rng.u32() as usize) % p.len();
            p[i] = rng.u32() as u8;
        }
        let _ = validate_progs(&p); // must return, never panic
    }
    // Every truncation prefix must also be safe.
    for len in 0..base.len().min(4096) {
        let _ = validate_progs(&base[..len]);
    }
    // Pure garbage of assorted sizes.
    for n in [0usize, 1, 4, 55, 56, 60, 100, 1000] {
        let g: Vec<u8> = (0..n).map(|_| rng.u32() as u8).collect();
        let _ = validate_progs(&g);
    }
    eprintln!("corrupt_progs_rejected_without_panic: 300k mutations, no panic");
}
