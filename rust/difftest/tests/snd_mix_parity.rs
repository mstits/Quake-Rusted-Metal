//! Differential parity for snd_mix.c's DSP kernels: the frozen C reference
//! (cref/snd_mix_ref.c) vs quakecore::snd_mix. The scale table, the 8/16-bit
//! channel paints into the mix buffer, and the clip-and-write to 16-bit output
//! must all match bit-for-bit.

use quakecore::snd_mix::{self, ChannelPaint, SamplePair};

extern "C" {
    fn sndmix_init_scaletable(out: *mut i32);
    fn sndmix_write_linear_blast_stereo16(snd_p: *const i32, snd_vol: i32, count: i32, snd_out: *mut i16);
    fn sndmix_paint8(pb: *mut SamplePair, sfx: *const u8, leftvol: i32, rightvol: i32, count: i32, scaletable: *const i32);
    fn sndmix_paint16(pb: *mut SamplePair, sfx: *const i16, leftvol: i32, rightvol: i32, count: i32);
    fn sndmix_transfer_stereo16(
        paintbuffer: *const i32,
        paintedtime: i32,
        endtime: i32,
        samples: i32,
        volume_value: f32,
        out: *mut i16,
    );
    #[allow(clippy::too_many_arguments)]
    fn sndmix_paint_channel8(
        ch: *mut ChannelPaint,
        data: *const u8,
        sc_length: i32,
        sc_loopstart: i32,
        paintbuffer: *mut SamplePair,
        scaletable: *const i32,
        paintedtime: i32,
        end: i32,
    );
    fn sndmix_paint_channel16(
        ch: *mut ChannelPaint,
        data: *const i16,
        sc_length: i32,
        sc_loopstart: i32,
        paintbuffer: *mut SamplePair,
        paintedtime: i32,
        end: i32,
    );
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
fn init_scaletable_parity() {
    let mut c = vec![0i32; 32 * 256];
    unsafe { sndmix_init_scaletable(c.as_mut_ptr()) };
    let r = snd_mix::snd_init_scaletable();
    for i in 0..32 {
        for j in 0..256 {
            assert_eq!(c[i * 256 + j], r[i][j], "scaletable[{i}][{j}]");
        }
    }
}

#[test]
fn write_linear_blast_parity() {
    let mut rng = Rng::new(0x5337_2A01);
    for _ in 0..100_000 {
        let count = ((rng.next() % 256 + 1) * 2) as usize; // even, interleaved L/R
        let snd_vol = (rng.next() % 257) as i32;
        // ~±1M so (p*vol)>>8 straddles the i16 clip both ways without i32 overflow
        let snd_p: Vec<i32> = (0..count).map(|_| (rng.next() % 2_000_001) as i32 - 1_000_000).collect();
        let mut c = vec![0i16; count];
        let mut r = vec![0i16; count];
        unsafe { sndmix_write_linear_blast_stereo16(snd_p.as_ptr(), snd_vol, count as i32, c.as_mut_ptr()) };
        snd_mix::snd_write_linear_blast_stereo16(&snd_p, snd_vol, count, &mut r);
        assert_eq!(c, r, "snd_out: count {count} vol {snd_vol}");
    }
}

#[test]
fn paint8_parity() {
    let table = snd_mix::snd_init_scaletable();
    let flat: Vec<i32> = table.iter().flatten().copied().collect();
    let mut rng = Rng::new(0x8A1_7E11);
    for _ in 0..80_000 {
        let count = (rng.next() % 512 + 1) as usize;
        let leftvol = (rng.next() % 400) as i32; // some >255 -> clamp
        let rightvol = (rng.next() % 400) as i32;
        let sfx: Vec<u8> = (0..count).map(|_| (rng.next() & 0xff) as u8).collect();
        let pb0: Vec<SamplePair> = (0..count)
            .map(|_| SamplePair { left: (rng.next() as i32) >> 8, right: (rng.next() as i32) >> 8 })
            .collect();
        let mut c = pb0.clone();
        let mut r = pb0.clone();
        unsafe { sndmix_paint8(c.as_mut_ptr(), sfx.as_ptr(), leftvol, rightvol, count as i32, flat.as_ptr()) };
        snd_mix::snd_paint_channel_from8(&mut r, &sfx, leftvol, rightvol, count, &table);
        assert_eq!(c, r, "paint8: count {count} lv {leftvol} rv {rightvol}");
    }
}

#[test]
fn paint16_parity() {
    let mut rng = Rng::new(0x16_3D_4C_09);
    for _ in 0..80_000 {
        let count = (rng.next() % 512 + 1) as usize;
        let leftvol = (rng.next() % 256) as i32;
        let rightvol = (rng.next() % 256) as i32;
        let sfx: Vec<i16> = (0..count).map(|_| rng.next() as i16).collect();
        let pb0: Vec<SamplePair> = (0..count)
            .map(|_| SamplePair { left: (rng.next() as i32) >> 8, right: (rng.next() as i32) >> 8 })
            .collect();
        let mut c = pb0.clone();
        let mut r = pb0.clone();
        unsafe { sndmix_paint16(c.as_mut_ptr(), sfx.as_ptr(), leftvol, rightvol, count as i32) };
        snd_mix::snd_paint_channel_from16(&mut r, &sfx, leftvol, rightvol, count);
        assert_eq!(c, r, "paint16: count {count} lv {leftvol} rv {rightvol}");
    }
}

#[test]
fn transfer_stereo16_parity() {
    let mut rng = Rng::new(0x77A_5_3E10);
    let sizes = [512i32, 1024, 2048, 4096]; // samples; samples>>1 is a power of two
    for _ in 0..80_000 {
        let samples = sizes[(rng.next() % 4) as usize];
        let paintedtime = (rng.next() % 100_000) as i32;
        let count = (rng.next() % (samples as u64) + 1) as i32; // 1..=samples, may wrap the ring
        let endtime = paintedtime + count;
        let volume = (rng.next() % 1001) as f32 / 1000.0; // 0..1
        // paintbuffer needs count*2 ints (interleaved L/R) + a little headroom
        let n = (count * 2) as usize;
        let pb: Vec<i32> = (0..n + 4).map(|_| (rng.next() % 4_000_001) as i32 - 2_000_000).collect();
        let mut out_c = vec![0i16; samples as usize];
        let mut out_r = vec![0i16; samples as usize];
        unsafe { sndmix_transfer_stereo16(pb.as_ptr(), paintedtime, endtime, samples, volume, out_c.as_mut_ptr()) };
        snd_mix::s_transfer_stereo16(&pb, paintedtime, endtime, samples, volume, &mut out_r);
        assert_eq!(out_c, out_r, "transfer: samples {samples} pt {paintedtime} count {count} vol {volume}");
    }
}

#[test]
fn paint_channel8_parity() {
    let table = snd_mix::snd_init_scaletable();
    let flat: Vec<i32> = table.iter().flatten().copied().collect();
    let mut rng = Rng::new(0x9A1_7_C0DE);
    for _ in 0..120_000 {
        let length = (rng.next() % 451 + 50) as i32; // 50..=500
        // 1/3 non-looping; otherwise loopstart in 0..length (keeps the restart progressing)
        let loopstart = if rng.next() % 3 == 0 { -1 } else { (rng.next() % length as u64) as i32 };
        let pos0 = (rng.next() % length as u64) as i32;
        let paintedtime = (rng.next() % 10_000) as i32;
        let chunk = ((rng.next() % (2 * length as u64) + 1) as i32).min(1024);
        let end = paintedtime + chunk;
        let leftvol = (rng.next() % 400) as i32; // some >255 -> clamp
        let rightvol = (rng.next() % 400) as i32;
        let ch_end = paintedtime + (length - pos0); // sound ends after (length-pos0) samples

        let data: Vec<u8> = (0..(length + chunk + 16) as usize).map(|_| (rng.next() & 0xff) as u8).collect();
        let pb0: Vec<SamplePair> = (0..chunk as usize)
            .map(|_| SamplePair { left: (rng.next() as i32) >> 8, right: (rng.next() as i32) >> 8 })
            .collect();

        let ch0 = ChannelPaint { leftvol, rightvol, pos: pos0, end: ch_end, active: 1 };
        let (mut ch_c, mut ch_r) = (ch0, ch0);
        let (mut pb_c, mut pb_r) = (pb0.clone(), pb0.clone());
        unsafe {
            sndmix_paint_channel8(&mut ch_c, data.as_ptr(), length, loopstart, pb_c.as_mut_ptr(), flat.as_ptr(), paintedtime, end)
        };
        snd_mix::paint_channel8(&mut ch_r, &data, length, loopstart, &mut pb_r, &table, paintedtime, end);

        let tag = format!("len {length} loop {loopstart} pos0 {pos0} pt {paintedtime} chunk {chunk}");
        assert_eq!(ch_c, ch_r, "channel state: {tag}");
        assert_eq!(pb_c, pb_r, "paintbuffer: {tag}");
    }
}

#[test]
fn paint_channel16_parity() {
    let mut rng = Rng::new(0x16_C0DE_77);
    for _ in 0..120_000 {
        let length = (rng.next() % 451 + 50) as i32;
        let loopstart = if rng.next() % 3 == 0 { -1 } else { (rng.next() % length as u64) as i32 };
        let pos0 = (rng.next() % length as u64) as i32;
        let paintedtime = (rng.next() % 10_000) as i32;
        let chunk = ((rng.next() % (2 * length as u64) + 1) as i32).min(1024);
        let end = paintedtime + chunk;
        let leftvol = (rng.next() % 256) as i32;
        let rightvol = (rng.next() % 256) as i32;
        let ch_end = paintedtime + (length - pos0);

        let data: Vec<i16> = (0..(length + chunk + 16) as usize).map(|_| rng.next() as i16).collect();
        let pb0: Vec<SamplePair> = (0..chunk as usize)
            .map(|_| SamplePair { left: (rng.next() as i32) >> 8, right: (rng.next() as i32) >> 8 })
            .collect();

        let ch0 = ChannelPaint { leftvol, rightvol, pos: pos0, end: ch_end, active: 1 };
        let (mut ch_c, mut ch_r) = (ch0, ch0);
        let (mut pb_c, mut pb_r) = (pb0.clone(), pb0.clone());
        unsafe {
            sndmix_paint_channel16(&mut ch_c, data.as_ptr(), length, loopstart, pb_c.as_mut_ptr(), paintedtime, end)
        };
        snd_mix::paint_channel16(&mut ch_r, &data, length, loopstart, &mut pb_r, paintedtime, end);

        let tag = format!("len {length} loop {loopstart} pos0 {pos0} chunk {chunk}");
        assert_eq!(ch_c, ch_r, "channel state: {tag}");
        assert_eq!(pb_c, pb_r, "paintbuffer: {tag}");
    }
}
