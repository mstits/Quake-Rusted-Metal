//! Differential parity for snd_mem.c's resampling kernel: the frozen C reference
//! (cref/snd_mem_ref.c) vs quakecore::snd_mem::resample_sfx. Random PCM at random
//! in/out rates and 8/16-bit widths must produce bit-identical output (bytes,
//! count, width) — including the 24.8 fixed-point walk and the width conversions.

use quakecore::snd_mem::{self, WavInfo};

extern "C" {
    fn sndref_resample(
        data: *const u8,
        in_length: i32,
        inrate: i32,
        outrate: i32,
        inwidth: i32,
        loadas8bit: i32,
        out: *mut u8,
        out_width: *mut i32,
    ) -> i32;
    fn sndref_getwavinfo(wav: *const u8, wavlength: i32, out: *mut WavInfo);
}

/// Build a structurally-valid Microsoft PCM WAV (optionally with a cue/loop) so
/// neither parser over-reads; the field values are fuzzed.
fn build_wav(format: i16, channels: i16, rate: i32, bits: i16, data: &[u8], cue: Option<i32>) -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&0i32.to_le_bytes()); // riff len (unvalidated by the parser)
    w.extend_from_slice(b"WAVE");
    w.extend_from_slice(b"fmt ");
    w.extend_from_slice(&16i32.to_le_bytes());
    w.extend_from_slice(&format.to_le_bytes());
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&0i32.to_le_bytes()); // byterate
    w.extend_from_slice(&0i16.to_le_bytes()); // blockalign
    w.extend_from_slice(&bits.to_le_bytes());
    if let Some(loopstart) = cue {
        w.extend_from_slice(b"cue ");
        w.extend_from_slice(&28i32.to_le_bytes()); // covers loopstart at data offset 24
        let mut cuedata = [0u8; 28];
        cuedata[24..28].copy_from_slice(&loopstart.to_le_bytes());
        w.extend_from_slice(&cuedata);
    }
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as i32).to_le_bytes());
    w.extend_from_slice(data);
    w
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
fn resample_sfx_parity() {
    let mut rng = Rng::new(0x5005_2A1E);
    let rates = [11025i32, 22050, 44100, 8000];
    for _ in 0..100_000 {
        let inwidth = if rng.next() & 1 == 0 { 1 } else { 2 };
        let in_length = (rng.next() % 800 + 1) as i32;
        let inrate = rates[(rng.next() % rates.len() as u64) as usize];
        let outrate = rates[(rng.next() % rates.len() as u64) as usize];
        let loadas8bit = (rng.next() & 1) as i32;

        // input: in_length samples * inwidth bytes, plus a few bytes of headroom
        // for the fixed-point walk's last srcsample rounding.
        let in_bytes = (in_length * inwidth) as usize;
        let data: Vec<u8> = (0..in_bytes + 8).map(|_| (rng.next() & 0xff) as u8).collect();

        // outcount <= in_length * max(outrate/inrate) = 44100/8000 ~ 5.5; width <= 2.
        let cap = (in_length as usize) * 16 + 64;
        let mut out_c = vec![0u8; cap];
        let mut out_r = vec![0u8; cap];
        let mut ow_c = 0i32;

        let cnt_c = unsafe {
            sndref_resample(data.as_ptr(), in_length, inrate, outrate, inwidth, loadas8bit, out_c.as_mut_ptr(), &mut ow_c)
        };
        let (cnt_r, ow_r) = snd_mem::resample_sfx(&data, in_length, inrate, outrate, inwidth, loadas8bit != 0, &mut out_r);

        let tag = format!("inw {inwidth} len {in_length} in {inrate} out {outrate} l8 {loadas8bit}");
        assert_eq!(cnt_c, cnt_r, "outcount: {tag}");
        assert_eq!(ow_c, ow_r, "out_width: {tag}");
        let nbytes = (cnt_c.max(0) * ow_c) as usize;
        assert_eq!(&out_c[..nbytes], &out_r[..nbytes], "output bytes: {tag}");
    }
}

#[test]
fn get_wavinfo_parity() {
    let mut rng = Rng::new(0x5741_17F0);
    for _ in 0..100_000 {
        // mostly valid (format 1); sometimes a bad format to hit that early return
        let format = if rng.next() % 8 == 0 { (rng.next() % 4) as i16 } else { 1 };
        let channels = (rng.next() % 4 + 1) as i16;
        let rate = [8000i32, 11025, 22050, 44100][(rng.next() % 4) as usize];
        let bits = [8i16, 16][(rng.next() % 2) as usize];
        let datalen = (rng.next() % 1000) as usize;
        let data: Vec<u8> = (0..datalen).map(|_| (rng.next() & 0xff) as u8).collect();
        let cue = if rng.next() % 3 == 0 { Some((rng.next() % 1000) as i32) } else { None };
        let wav = build_wav(format, channels, rate, bits, &data, cue);

        let mut c_info = WavInfo::default();
        unsafe { sndref_getwavinfo(wav.as_ptr(), wav.len() as i32, &mut c_info) };
        let r_info = snd_mem::get_wavinfo(&wav);
        assert_eq!(c_info, r_info, "fmt {format} ch {channels} rate {rate} bits {bits} datalen {datalen} cue {cue:?}");
    }
}

#[test]
fn get_wavinfo_robustness() {
    // truncated/garbage input must never panic or UB (the C over-reads here, so no
    // comparison — this only asserts the Rust parser stays in bounds and returns).
    let mut rng = Rng::new(0x12B0_0005);
    for _ in 0..200_000 {
        let len = (rng.next() % 80) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| (rng.next() & 0xff) as u8).collect();
        // bias some toward looking WAV-ish to reach deeper code
        if rng.next() % 2 == 0 && bytes.len() >= 12 {
            bytes[0..4].copy_from_slice(b"RIFF");
            bytes[8..12].copy_from_slice(b"WAVE");
        }
        let _ = snd_mem::get_wavinfo(&bytes); // must return, not panic
    }
}

extern "C" {
    fn sndref_load_sound_len(samples: i32, rate: i32, speed: i32, width: i32, channels: i32) -> i32;
}

#[test]
fn load_sound_len_parity() {
    let mut rng = Rng::new(0x10AD_5_1E0);
    let rates = [8000i32, 11025, 22050, 44100];
    for _ in 0..200_000 {
        let samples = (rng.next() % 200_000) as i32;
        let rate = rates[(rng.next() % 4) as usize];
        let speed = rates[(rng.next() % 4) as usize];
        let width = [1i32, 2][(rng.next() % 2) as usize];
        let channels = 1; // S_LoadSound rejects non-mono before this
        let c = unsafe { sndref_load_sound_len(samples, rate, speed, width, channels) };
        let r = snd_mem::load_sound_len(samples, rate, speed, width, channels);
        assert_eq!(c, r, "samples {samples} rate {rate} speed {speed} width {width}");
    }
}
