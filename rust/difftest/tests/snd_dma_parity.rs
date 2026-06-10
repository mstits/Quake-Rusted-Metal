//! Differential parity for snd_dma.c's SND_Spatialize: the frozen C reference
//! (cref/snd_dma_ref.c, calling mathlib.c's VectorNormalize) vs
//! quakecore::snd_dma::snd_spatialize. Random listener/source geometry must
//! yield bit-identical left/right volumes — through the normalize, the dot, the
//! 1.0-double promotions and the distance clamp.

use quakecore::snd_dma;

extern "C" {
    #[allow(clippy::too_many_arguments)]
    fn sndref_spatialize(
        entnum: i32,
        viewentity: i32,
        master_vol: i32,
        origin: *const f32,
        listener_origin: *const f32,
        listener_right: *const f32,
        dist_mult: f32,
        channels: i32,
        leftvol_out: *mut i32,
        rightvol_out: *mut i32,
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
    fn f(&mut self, range: f32) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 * range - range
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

#[test]
fn snd_spatialize_parity() {
    let mut rng = Rng::new(0x5A0_D_3A11);
    for _ in 0..300_000 {
        let viewentity = (rng.next() % 100) as i32;
        // ~1/4 of the time entnum == viewentity (full-volume early return)
        let entnum = if rng.next() % 4 == 0 { viewentity } else { (rng.next() % 100) as i32 };
        let master_vol = (rng.next() % 256) as i32;
        let origin = [rng.f(2000.0), rng.f(2000.0), rng.f(2000.0)];
        let listener_origin = [rng.f(2000.0), rng.f(2000.0), rng.f(2000.0)];
        let listener_right = [rng.f(1.5), rng.f(1.5), rng.f(1.5)];
        let dist_mult = rng.range(0.0, 0.002); // dist spans [0, ~5] -> exercises the clamp
        let channels = if rng.next() & 1 == 0 { 1 } else { 2 };

        let (mut lv_c, mut rv_c) = (0i32, 0i32);
        unsafe {
            sndref_spatialize(
                entnum, viewentity, master_vol, origin.as_ptr(), listener_origin.as_ptr(),
                listener_right.as_ptr(), dist_mult, channels, &mut lv_c, &mut rv_c,
            )
        };
        let (lv_r, rv_r) = snd_dma::snd_spatialize(
            entnum, viewentity, master_vol, &origin, &listener_origin, &listener_right, dist_mult, channels,
        );
        assert_eq!(
            (lv_c, rv_c),
            (lv_r, rv_r),
            "SND_Spatialize: ent {entnum} view {viewentity} mv {master_vol} dm {dist_mult} ch {channels}"
        );
    }
}

use quakecore::snd_dma::PickChannel;

extern "C" {
    fn sndref_pick_channel(
        channels: *mut PickChannel,
        num_ambients: i32,
        max_dynamic: i32,
        entnum: i32,
        entchannel: i32,
        viewentity: i32,
        paintedtime: i32,
    ) -> i32;
}

#[test]
fn snd_pick_channel_parity() {
    const NUM_AMBIENTS: usize = 4;
    const MAX_DYNAMIC: usize = 8;
    let total = NUM_AMBIENTS + MAX_DYNAMIC;
    let mut rng = Rng::new(0x91C_4_3A0);
    for _ in 0..300_000 {
        // small entity space so override/view collisions actually happen
        let chans: Vec<PickChannel> = (0..total)
            .map(|_| PickChannel {
                entnum: (rng.next() % 6) as i32,
                entchannel: (rng.next() % 4) as i32 - 1, // -1..2
                has_sfx: (rng.next() % 2) as i32,
                end: (rng.next() % 20_000) as i32,
            })
            .collect();
        let entnum = (rng.next() % 6) as i32;
        let entchannel = (rng.next() % 4) as i32 - 1;
        let viewentity = (rng.next() % 6) as i32;
        let paintedtime = (rng.next() % 20_000) as i32;

        let mut c = chans.clone();
        let mut r = chans.clone();
        let ci = unsafe {
            sndref_pick_channel(c.as_mut_ptr(), NUM_AMBIENTS as i32, MAX_DYNAMIC as i32, entnum, entchannel, viewentity, paintedtime)
        };
        let ri = snd_dma::snd_pick_channel(&mut r, NUM_AMBIENTS, MAX_DYNAMIC, entnum, entchannel, viewentity, paintedtime);
        assert_eq!(ci, ri, "index: en {entnum} ec {entchannel} ve {viewentity} pt {paintedtime}");
        assert_eq!(c, r, "channels after: en {entnum} ec {entchannel}");
    }
}

extern "C" {
    fn sndref_update_ambient_channel(master_vol: i32, ambient_level: f32, sound_level: i32, host_frametime: f64, ambient_fade: f32) -> i32;
}

#[test]
fn s_update_ambient_channel_parity() {
    let mut rng = Rng::new(0xA_B_1_E_70);
    for _ in 0..300_000 {
        let master_vol = (rng.next() % 300) as i32;
        let ambient_level = rng.range(0.0, 1.0); // ambient_level cvar (~0.3)
        let sound_level = (rng.next() % 256) as i32; // leaf ambient byte
        let host_frametime = rng.range(0.0, 0.1) as f64;
        let ambient_fade = rng.range(0.0, 200.0); // ambient_fade cvar (~100)
        let c = unsafe { sndref_update_ambient_channel(master_vol, ambient_level, sound_level, host_frametime, ambient_fade) };
        let r = snd_dma::s_update_ambient_channel(master_vol, ambient_level, sound_level, host_frametime, ambient_fade);
        assert_eq!(c, r, "mv {master_vol} al {ambient_level} sl {sound_level} ft {host_frametime} af {ambient_fade}");
    }
}

use quakecore::snd_dma::SoundtimeState;

extern "C" {
    fn sndref_get_soundtime(samplepos: i32, buffers: *mut i32, oldsamplepos: *mut i32, paintedtime: *mut i32, samples: i32, channels: i32, should_stop: *mut i32) -> i32;
}

#[test]
fn get_soundtime_parity() {
    let mut rng = Rng::new(0x5_0_7_71E);
    let sizes = [512i32, 1024, 2048, 4096];
    for _ in 0..300_000 {
        let samples = sizes[(rng.next() % 4) as usize];
        let channels = if rng.next() & 1 == 0 { 1 } else { 2 };
        let samplepos = (rng.next() % (samples as u64 + 1)) as i32;
        let oldsamplepos = (rng.next() % (samples as u64 + 1)) as i32; // sometimes > samplepos -> wrap
        let buffers = (rng.next() % 2_000_000) as i32;
        // paintedtime sometimes past the 0x40000000 reset threshold
        let paintedtime = if rng.next() % 4 == 0 { (0x4000_0000i64 + (rng.next() % 0x1000_0000) as i64) as i32 } else { (rng.next() % 0x4000_0000) as i32 };

        let (mut b_c, mut o_c, mut p_c, mut stop_c) = (buffers, oldsamplepos, paintedtime, 0i32);
        let st_c = unsafe { sndref_get_soundtime(samplepos, &mut b_c, &mut o_c, &mut p_c, samples, channels, &mut stop_c) };

        let mut s = SoundtimeState { buffers, oldsamplepos, paintedtime };
        let (st_r, stop_r) = snd_dma::get_soundtime(&mut s, samplepos, samples, channels);

        let tag = format!("sp {samplepos} osp {oldsamplepos} buf {buffers} pt {paintedtime} smp {samples} ch {channels}");
        assert_eq!(st_c, st_r, "soundtime: {tag}");
        assert_eq!((b_c, o_c, p_c, stop_c != 0), (s.buffers, s.oldsamplepos, s.paintedtime, stop_r), "state: {tag}");
    }
}

extern "C" {
    fn sndref_update_endtime(soundtime: i32, snd_mixahead: f32, speed: i32, samples: i32, channels: i32) -> i32;
}

/// S_Update_'s mix-ahead window must match bit-for-bit — especially past 2^24
/// sample-pairs, where the C's f32 sum goes lossy and an integer add diverges.
#[test]
fn update_endtime_parity() {
    let mut rng = Rng::new(0x5E4_771_3E);
    for _ in 0..500_000 {
        let soundtime = (rng.next() % 200_000_000) as i32; // spans well past 2^24
        let snd_mixahead = rng.range(0.0, 0.5); // the cvar's realistic range
        let speed = if rng.next() & 1 == 0 { 22050 } else { 48000 };
        let channels = if rng.next() & 1 == 0 { 1 } else { 2 };
        let samples = 1i32 << (10 + (rng.next() % 7) as u32); // 1024..65536
        let c = unsafe { sndref_update_endtime(soundtime, snd_mixahead, speed, samples, channels) };
        let r = snd_dma::s_update_endtime(soundtime, snd_mixahead, speed, samples, channels);
        assert_eq!(c, r, "endtime: st={soundtime} mix={snd_mixahead} sp={speed} sa={samples} ch={channels}");
    }
}
