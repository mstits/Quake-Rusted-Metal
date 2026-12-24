//! Port of snd_dma.c's per-channel spatialization (SND_Spatialize) — pure
//! geometry: entity/listener positions + the listener's right vector in, the
//! channel's left/right volumes out. Diff-tested bit-for-bit against the C
//! original (`snd_dma_parity`). The engine-gated wrapper added at promote reads
//! channel_t/cl/listener_*/shm and calls into this.
//!
//! The `1.0` literals are C doubles, so `1.0 +/- dot` and `(1.0 - dist) * scale`
//! promote dot/dist/scale to double and truncate back to float — reproduced
//! exactly. The final `master_vol * scale` is int*float (not double).

use crate::math;

/// The wrap-counting state of `GetSoundtime` (its statics + paintedtime).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundtimeState {
    pub buffers: i32,
    pub oldsamplepos: i32,
    pub paintedtime: i32,
}

/// `GetSoundtime` core — track DMA buffer wraps (samplepos going backwards) to
/// extend the hardware sample position into a monotonic `soundtime`, resetting
/// near the 32-bit limit. Returns `(soundtime, stop_all_sounds)` where the flag
/// stands in for the engine's S_StopAllSounds(true) on the reset.
pub fn get_soundtime(s: &mut SoundtimeState, samplepos: i32, samples: i32, channels: i32) -> (i32, bool) {
    let fullsamples = samples / channels;
    let mut stop = false;

    if samplepos < s.oldsamplepos {
        s.buffers += 1; // buffer wrapped
        if s.paintedtime > 0x4000_0000 {
            // chop things off to avoid 32-bit limits
            s.buffers = 0;
            s.paintedtime = fullsamples;
            stop = true; // S_StopAllSounds(true)
        }
    }
    s.oldsamplepos = samplepos;

    let soundtime = s.buffers.wrapping_mul(fullsamples).wrapping_add(samplepos / channels);
    (soundtime, stop)
}

/// The per-channel ramp from `S_UpdateAmbientSounds`: ease the (integer)
/// `master_vol` toward its target `ambient_level * sound_level` (zeroed under 8),
/// stepping by `host_frametime * ambient_fade` per frame. Returns the new
/// master_vol (which also becomes left/right vol). Reproduces the int<-float
/// truncation at each step exactly.
pub fn s_update_ambient_channel(
    master_vol: i32,
    ambient_level: f32,
    sound_level: i32,
    host_frametime: f64,
    ambient_fade: f32,
) -> i32 {
    let mut vol = ambient_level * sound_level as f32;
    if vol < 8.0 {
        vol = 0.0;
    }

    let mut mv = master_vol;
    if (mv as f32) < vol {
        mv = (mv as f64 + host_frametime * ambient_fade as f64) as i32;
        if (mv as f32) > vol {
            mv = vol as i32;
        }
    } else if (mv as f32) > vol {
        mv = (mv as f64 - host_frametime * ambient_fade as f64) as i32;
        if (mv as f32) < vol {
            mv = vol as i32;
        }
    }
    mv
}

/// The channel fields SND_PickChannel inspects/mutates.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PickChannel {
    pub entnum: i32,
    pub entchannel: i32,
    pub has_sfx: i32, // sfx != NULL
    pub end: i32,
}

/// `SND_PickChannel` — choose the dynamic channel `[num_ambients,
/// num_ambients+max_dynamic)` to (re)use for a sound on `entnum`/`entchannel`:
/// override the same entity+channel immediately, never let a non-view entity
/// steal a still-playing view-entity channel, else take the one closest to
/// ending. Returns the chosen index (and clears its sfx), or -1 if none.
#[allow(clippy::too_many_arguments)]
pub fn snd_pick_channel(
    channels: &mut [PickChannel],
    num_ambients: usize,
    max_dynamic: usize,
    entnum: i32,
    entchannel: i32,
    viewentity: i32,
    paintedtime: i32,
) -> i32 {
    let mut first_to_die: i32 = -1;
    let mut life_left: i32 = 0x7fff_ffff;

    for ch_idx in num_ambients..num_ambients + max_dynamic {
        let ch = channels[ch_idx];
        // channel 0 never overrides; same entity+channel always overrides
        if entchannel != 0
            && ch.entnum == entnum
            && (ch.entchannel == entchannel || entchannel == -1)
        {
            first_to_die = ch_idx as i32;
            break;
        }

        // don't let monster sounds override player sounds
        if ch.entnum == viewentity && entnum != viewentity && ch.has_sfx != 0 {
            continue;
        }

        if ch.end.wrapping_sub(paintedtime) < life_left {
            life_left = ch.end.wrapping_sub(paintedtime);
            first_to_die = ch_idx as i32;
        }
    }

    if first_to_die == -1 {
        return -1;
    }

    if channels[first_to_die as usize].has_sfx != 0 {
        channels[first_to_die as usize].has_sfx = 0;
    }
    first_to_die
}

/// `SND_Spatialize` — returns `(leftvol, rightvol)` for a channel. View-entity
/// sounds are full volume; others get stereo separation (dot with listener_right)
/// and distance attenuation (`dist_mult` scaling the normalized distance).
#[allow(clippy::too_many_arguments)]
pub fn snd_spatialize(
    entnum: i32,
    viewentity: i32,
    master_vol: i32,
    origin: &[f32; 3],
    listener_origin: &[f32; 3],
    listener_right: &[f32; 3],
    dist_mult: f32,
    channels: i32,
) -> (i32, i32) {
    // anything coming from the view entity is always full volume
    if entnum == viewentity {
        return (master_vol, master_vol);
    }

    let mut source_vec = [
        origin[0] - listener_origin[0],
        origin[1] - listener_origin[1],
        origin[2] - listener_origin[2],
    ];

    let dist = math::VectorNormalize(&mut source_vec) * dist_mult;
    let dot = math::_DotProduct(listener_right, &source_vec);

    let (lscale, rscale) = if channels == 1 {
        (1.0f32, 1.0f32)
    } else {
        ((1.0 - dot as f64) as f32, (1.0 + dot as f64) as f32)
    };

    // add in distance effect
    let scale = ((1.0 - dist as f64) * rscale as f64) as f32;
    let mut rightvol = (master_vol as f32 * scale) as i32;
    if rightvol < 0 {
        rightvol = 0;
    }

    let scale = ((1.0 - dist as f64) * lscale as f64) as f32;
    let mut leftvol = (master_vol as f32 * scale) as i32;
    if leftvol < 0 {
        leftvol = 0;
    }

    (leftvol, rightvol)
}

/// `S_Update_`'s mix-ahead window. The C is `unsigned endtime = soundtime +
/// _snd_mixahead.value * shm->speed;` — the product is float, so `soundtime`
/// promotes to f32 and the **sum is computed in f32** (lossy once soundtime
/// exceeds 2^24 ≈ 16.7M sample-pairs, ~12 min at 22050 Hz), then truncated to
/// `unsigned`. The overshoot clamp `endtime - soundtime > samps` is unsigned too.
/// Reproduced exactly here — an integer add would diverge on long sessions.
/// Returns endtime as i32 (S_PaintChannels takes int).
pub fn s_update_endtime(soundtime: i32, snd_mixahead: f32, speed: i32, samples: i32, channels: i32) -> i32 {
    let mut endtime = (soundtime as f32 + snd_mixahead * speed as f32) as u32;
    let samps = samples >> (channels - 1);
    if endtime.wrapping_sub(soundtime as u32) > samps as u32 {
        endtime = (soundtime + samps) as u32;
    }
    endtime as i32
}

// ===========================================================================
// Engine-gated promotion of snd_dma.c — the sound-system ownership pivot. Rust
// now OWNS the sound globals (channels/shm/sn/listener/painted/known_sfx + the
// 11 cvars); the diff-tested cores above carry the arithmetic (spatialize, pick,
// soundtime, ambient ramp); this is the driver orchestration over them and the
// CoreAudio (SNDDMA_*) / Apple (MQ_PHASE_*/subtitles) boundary.
// ===========================================================================
#[cfg(feature = "engine")]
#[allow(non_upper_case_globals)]
mod engine {
    use super::{get_soundtime, s_update_ambient_channel, snd_pick_channel, snd_spatialize, PickChannel, SoundtimeState};
    use crate::ffi::{client_state_t, mleaf_t, model_t};
    use crate::snd_ffi::{ChannelT, CvarT, DmaT, SfxCache, SfxT};
    use core::ffi::{c_char, c_void};
    use core::ptr::{addr_of, addr_of_mut, null_mut};

    const MAX_CHANNELS: usize = 128;
    const MAX_DYNAMIC_CHANNELS: usize = 8;
    const NUM_AMBIENTS: usize = 4;
    const MAX_SFX: i32 = 512;
    const MAX_QPATH: i32 = 64;
    const AMBIENT_WATER: usize = 0;
    const AMBIENT_SKY: usize = 1;

    #[repr(C)]
    struct QuakeParms {
        basedir: *mut c_char,
        cachedir: *mut c_char,
        argc: i32,
        argv: *mut *mut c_char,
        membase: *mut c_void,
        memsize: i32,
    }

    // ---- owned globals (snd_dma.c's file-scope state, now Rust-owned) ----
    #[no_mangle] pub static mut channels: [ChannelT; MAX_CHANNELS] = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
    #[no_mangle] pub static mut total_channels: i32 = 0;
    #[no_mangle] pub static mut snd_blocked: i32 = 0;
    #[no_mangle] pub static mut snd_initialized: i32 = 0;
    #[no_mangle] pub static mut shm: *mut DmaT = null_mut();
    #[no_mangle] pub static mut sn: DmaT = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
    #[no_mangle] pub static mut listener_origin: [f32; 3] = [0.0; 3];
    #[no_mangle] pub static mut listener_forward: [f32; 3] = [0.0; 3];
    #[no_mangle] pub static mut listener_right: [f32; 3] = [0.0; 3];
    #[no_mangle] pub static mut listener_up: [f32; 3] = [0.0; 3];
    #[no_mangle] pub static mut sound_nominal_clip_dist: f32 = 1000.0;
    #[no_mangle] pub static mut soundtime: i32 = 0;
    #[no_mangle] pub static mut paintedtime: i32 = 0;
    #[no_mangle] pub static mut known_sfx: *mut SfxT = null_mut();
    #[no_mangle] pub static mut num_sfx: i32 = 0;
    #[no_mangle] pub static mut sound_started: i32 = 0;
    #[no_mangle] pub static mut desired_speed: i32 = 11025;
    #[no_mangle] pub static mut desired_bits: i32 = 16;
    #[no_mangle] pub static mut fakedma: i32 = 0;
    #[no_mangle] pub static mut fakedma_updates: i32 = 15;
    static mut snd_ambient: i32 = 1; // `static` in C — file-private
    static mut ambient_sfx: [*mut SfxT; NUM_AMBIENTS] = [null_mut(); NUM_AMBIENTS];
    static mut SOUNDTIME: SoundtimeState = SoundtimeState { buffers: 0, oldsamplepos: 0, paintedtime: 0 };

    macro_rules! cvar {
        ($n:expr, $v:expr, $a:expr) => {
            CvarT { name: $n.as_ptr() as *mut c_char, string: $v.as_ptr() as *mut c_char, archive: $a, server: 0, value: 0.0, next: null_mut() }
        };
    }
    #[no_mangle] pub static mut bgmvolume: CvarT = cvar!(c"bgmvolume", c"1", 1);
    #[no_mangle] pub static mut volume: CvarT = cvar!(c"volume", c"0.7", 1);
    #[no_mangle] pub static mut nosound: CvarT = cvar!(c"nosound", c"0", 0);
    #[no_mangle] pub static mut precache: CvarT = cvar!(c"precache", c"1", 0);
    #[no_mangle] pub static mut loadas8bit: CvarT = cvar!(c"loadas8bit", c"0", 0);
    #[no_mangle] pub static mut bgmbuffer: CvarT = cvar!(c"bgmbuffer", c"4096", 0);
    #[no_mangle] pub static mut ambient_level: CvarT = cvar!(c"ambient_level", c"0.3", 0);
    #[no_mangle] pub static mut ambient_fade: CvarT = cvar!(c"ambient_fade", c"100", 0);
    #[no_mangle] pub static mut snd_noextraupdate: CvarT = cvar!(c"snd_noextraupdate", c"0", 0);
    #[no_mangle] pub static mut snd_show: CvarT = cvar!(c"snd_show", c"0", 0);
    #[no_mangle] pub static mut _snd_mixahead: CvarT = cvar!(c"_snd_mixahead", c"0.1", 1);

    extern "C" {
        static mut cl: client_state_t;
        static mut host_frametime: f64;
        static host_parms: QuakeParms;
        static vec3_origin: [f32; 3];
        fn SNDDMA_Init() -> i32;
        fn SNDDMA_GetDMAPos() -> i32;
        fn SNDDMA_Submit();
        fn SNDDMA_Shutdown();
        fn S_LoadSound(sfx: *mut SfxT) -> *mut SfxCache;
        fn S_PaintChannels(endtime: i32);
        fn SND_InitScaletable();
        fn Mod_PointInLeaf(p: *const f32, model: *mut model_t) -> *mut mleaf_t;
        fn Cmd_AddCommand(name: *const c_char, func: Option<unsafe extern "C" fn()>);
        fn Cmd_Argc() -> i32;
        fn Cmd_Argv(i: i32) -> *mut c_char;
        fn Cvar_RegisterVariable(v: *mut CvarT);
        fn Cvar_Set(name: *const c_char, value: *const c_char);
        fn Hunk_AllocName(size: i32, name: *const c_char) -> *mut c_void;
        fn COM_CheckParm(parm: *const c_char) -> i32;
        fn Con_Printf(fmt: *const c_char, ...);
        fn Sys_Error(fmt: *const c_char, ...);
        fn Cache_Check(c: *mut crate::ffi::cache_user_t) -> *mut c_void;
        fn Q_strlen(s: *const c_char) -> i32;
        fn Q_strcmp(a: *const c_char, b: *const c_char) -> i32;
        fn Q_strcpy(d: *mut c_char, s: *const c_char);
        fn Q_strcat(d: *mut c_char, s: *const c_char);
        fn Q_strrchr(s: *const c_char, c: i32) -> *mut c_char;
        fn Q_atof(s: *const c_char) -> f32;
        fn rand() -> i32;
        fn MQ_Subtitles_Enabled() -> i32;
        fn MQ_PHASE_IsEnabled() -> i32;
        fn MQ_PHASE_StopChannel(slot: i32);
        fn MQ_PHASE_StopAll();
        fn MQ_PHASE_PlaySound(slot: i32, origin: *const f32, name: *const c_char, data: *const u8,
                              frames: i32, rate: i32, width: i32, gain: f32) -> i32;
        fn MQ_PHASE_UpdateListener(origin: *const f32, forward: *const f32, right: *const f32, up: *const f32);
    }

    #[inline] unsafe fn chan(i: usize) -> *mut ChannelT { (addr_of_mut!(channels) as *mut ChannelT).add(i) }
    #[inline] unsafe fn sfx_at(i: i32) -> *mut SfxT { known_sfx.add(i as usize) }

    #[no_mangle] pub unsafe extern "C" fn S_AmbientOff() { snd_ambient = 0; }
    #[no_mangle] pub unsafe extern "C" fn S_AmbientOn() { snd_ambient = 1; }

    #[no_mangle] pub extern "C" fn S_SoundInfo_f() {
        unsafe {
            if sound_started == 0 || shm.is_null() {
                Con_Printf(c"sound system not started\n".as_ptr());
                return;
            }
            Con_Printf(c"%5d stereo\n".as_ptr(), (*shm).channels - 1);
            Con_Printf(c"%5d samples\n".as_ptr(), (*shm).samples);
            Con_Printf(c"%5d samplepos\n".as_ptr(), (*shm).samplepos);
            Con_Printf(c"%5d samplebits\n".as_ptr(), (*shm).samplebits);
            Con_Printf(c"%5d submission_chunk\n".as_ptr(), (*shm).submission_chunk);
            Con_Printf(c"%5d speed\n".as_ptr(), (*shm).speed);
            Con_Printf(c"0x%x dma buffer\n".as_ptr(), (*shm).buffer);
            Con_Printf(c"%5d total_channels\n".as_ptr(), total_channels);
        }
    }

    #[no_mangle] pub unsafe extern "C" fn S_Startup() {
        if snd_initialized == 0 { return; }
        if fakedma == 0 {
            let rc = SNDDMA_Init();
            if rc == 0 {
                Con_Printf(c"S_Startup: SNDDMA_Init failed.\n".as_ptr());
                sound_started = 0;
                return;
            }
        }
        sound_started = 1;
    }

    #[no_mangle] pub extern "C" fn S_Init() {
        unsafe {
            Con_Printf(c"\nSound Initialization\n".as_ptr());
            if COM_CheckParm(c"-nosound".as_ptr()) != 0 { return; }
            if COM_CheckParm(c"-simsound".as_ptr()) != 0 { fakedma = 1; }
            Cmd_AddCommand(c"play".as_ptr(), Some(S_Play));
            Cmd_AddCommand(c"playvol".as_ptr(), Some(S_PlayVol));
            Cmd_AddCommand(c"stopsound".as_ptr(), Some(S_StopAllSoundsC));
            Cmd_AddCommand(c"soundlist".as_ptr(), Some(S_SoundList));
            Cmd_AddCommand(c"soundinfo".as_ptr(), Some(S_SoundInfo_f));
            Cvar_RegisterVariable(addr_of_mut!(nosound));
            Cvar_RegisterVariable(addr_of_mut!(volume));
            Cvar_RegisterVariable(addr_of_mut!(precache));
            Cvar_RegisterVariable(addr_of_mut!(loadas8bit));
            Cvar_RegisterVariable(addr_of_mut!(bgmvolume));
            Cvar_RegisterVariable(addr_of_mut!(bgmbuffer));
            Cvar_RegisterVariable(addr_of_mut!(ambient_level));
            Cvar_RegisterVariable(addr_of_mut!(ambient_fade));
            Cvar_RegisterVariable(addr_of_mut!(snd_noextraupdate));
            Cvar_RegisterVariable(addr_of_mut!(snd_show));
            Cvar_RegisterVariable(addr_of_mut!(_snd_mixahead));
            if (*addr_of!(host_parms)).memsize < 0x800000 {
                Cvar_Set(c"loadas8bit".as_ptr(), c"1".as_ptr());
                Con_Printf(c"loading all sounds as 8bit\n".as_ptr());
            }
            snd_initialized = 1;
            S_Startup();
            SND_InitScaletable();
            known_sfx = Hunk_AllocName(MAX_SFX * core::mem::size_of::<SfxT>() as i32, c"sfx_t".as_ptr()) as *mut SfxT;
            num_sfx = 0;
            if fakedma != 0 {
                shm = Hunk_AllocName(core::mem::size_of::<DmaT>() as i32, c"shm".as_ptr()) as *mut DmaT;
                (*shm).splitbuffer = 0;
                (*shm).samplebits = 16;
                (*shm).speed = 22050;
                (*shm).channels = 2;
                (*shm).samples = 32768;
                (*shm).samplepos = 0;
                (*shm).soundalive = 1;
                (*shm).gamealive = 1;
                (*shm).submission_chunk = 1;
                (*shm).buffer = Hunk_AllocName(1 << 16, c"shmbuf".as_ptr()) as *mut u8;
            }
            if !shm.is_null() {
                Con_Printf(c"Sound sampling rate: %i\n".as_ptr(), (*shm).speed);
            }
            ambient_sfx[AMBIENT_WATER] = S_PrecacheSound(c"ambience/water1.wav".as_ptr() as *mut c_char);
            ambient_sfx[AMBIENT_SKY] = S_PrecacheSound(c"ambience/wind2.wav".as_ptr() as *mut c_char);
            S_StopAllSounds(1);
        }
    }

    #[no_mangle] pub unsafe extern "C" fn S_Shutdown() {
        if sound_started == 0 { return; }
        if !shm.is_null() { (*shm).gamealive = 0; }
        shm = null_mut();
        sound_started = 0;
        if fakedma == 0 { SNDDMA_Shutdown(); }
    }

    #[no_mangle] pub unsafe extern "C" fn S_FindName(name: *mut c_char) -> *mut SfxT {
        if name.is_null() { Sys_Error(c"S_FindName: NULL\n".as_ptr()); }
        if Q_strlen(name) >= MAX_QPATH { Sys_Error(c"Sound name too long: %s".as_ptr(), name); }
        let mut i = 0;
        while i < num_sfx {
            if Q_strcmp((*sfx_at(i)).name.as_ptr() as *const c_char, name) == 0 {
                return sfx_at(i);
            }
            i += 1;
        }
        if num_sfx == MAX_SFX { Sys_Error(c"S_FindName: out of sfx_t".as_ptr()); }
        let sfx = sfx_at(i);
        Q_strcpy((*sfx).name.as_mut_ptr() as *mut c_char, name);
        num_sfx += 1;
        sfx
    }

    #[no_mangle] pub unsafe extern "C" fn S_TouchSound(name: *mut c_char) {
        if sound_started == 0 { return; }
        let sfx = S_FindName(name);
        Cache_Check(addr_of_mut!((*sfx).cache));
    }

    #[no_mangle] pub unsafe extern "C" fn S_PrecacheSound(name: *mut c_char) -> *mut SfxT {
        if sound_started == 0 || nosound.value != 0.0 { return null_mut(); }
        let sfx = S_FindName(name);
        if precache.value != 0.0 { S_LoadSound(sfx); }
        sfx
    }

    #[no_mangle] pub unsafe extern "C" fn SND_PickChannel(entnum: i32, entchannel: i32) -> *mut ChannelT {
        let mut pc: [PickChannel; NUM_AMBIENTS + MAX_DYNAMIC_CHANNELS] = core::array::from_fn(|i| {
            let c = &*chan(i);
            PickChannel { entnum: c.entnum, entchannel: c.entchannel, has_sfx: if c.sfx.is_null() { 0 } else { 1 }, end: c.end }
        });
        let idx = snd_pick_channel(&mut pc, NUM_AMBIENTS, MAX_DYNAMIC_CHANNELS, entnum, entchannel, cl.viewentity, paintedtime);
        if idx == -1 { return null_mut(); }
        MQ_PHASE_StopChannel(idx);
        if !(*chan(idx as usize)).sfx.is_null() { (*chan(idx as usize)).sfx = null_mut(); }
        chan(idx as usize)
    }

    #[no_mangle] pub unsafe extern "C" fn SND_Spatialize(ch: *mut ChannelT) {
        let c = &mut *ch;
        let (lv, rv) = snd_spatialize(
            c.entnum, cl.viewentity, c.master_vol, &c.origin,
            &*addr_of!(listener_origin), &*addr_of!(listener_right), c.dist_mult, (*shm).channels,
        );
        c.leftvol = lv;
        c.rightvol = rv;
    }

    #[no_mangle] pub unsafe extern "C" fn S_StartSound(entnum: i32, entchannel: i32, sfx: *mut SfxT, origin: *mut f32, fvol: f32, attenuation: f32) {
        if sound_started == 0 || sfx.is_null() || nosound.value != 0.0 { return; }
        if (*sfx).name[0] != 0 && MQ_Subtitles_Enabled() != 0 {
            Con_Printf(c"[sfx] %s\n".as_ptr(), (*sfx).name.as_ptr());
        }
        let vol = (fvol * 255.0) as i32;
        let target_chan = SND_PickChannel(entnum, entchannel);
        if target_chan.is_null() { return; }
        core::ptr::write_bytes(target_chan, 0, 1);
        (*target_chan).origin.copy_from_slice(core::slice::from_raw_parts(origin, 3));
        (*target_chan).dist_mult = attenuation / sound_nominal_clip_dist;
        (*target_chan).master_vol = vol;
        (*target_chan).entnum = entnum;
        (*target_chan).entchannel = entchannel;
        SND_Spatialize(target_chan);
        if (*target_chan).leftvol == 0 && (*target_chan).rightvol == 0 { return; }
        let sc = S_LoadSound(sfx);
        if sc.is_null() { (*target_chan).sfx = null_mut(); return; }
        (*target_chan).sfx = sfx as *mut c_void;
        (*target_chan).pos = 0;
        (*target_chan).end = paintedtime + (*sc).length;
        // Keep local UI, player sounds and loops on the software mixer.
        // A spatial one-shot owns the slot until its end time or replacement.
        if entnum != cl.viewentity && attenuation > 0.0 && (*sc).loopstart < 0
            && (*sc).stereo == 0 && MQ_PHASE_IsEnabled() != 0
        {
            let slot = target_chan.offset_from(chan(0)) as i32;
            let gain = (*target_chan).leftvol.max((*target_chan).rightvol) as f32 / 255.0;
            if MQ_PHASE_PlaySound(slot, origin, (*sfx).name.as_ptr().cast(), (*sc).data.as_ptr(),
                                  (*sc).length, (*sc).speed, (*sc).width, gain) != 0 {
                (*target_chan).sfx = null_mut();
                return;
            }
        }
        let mut ch_idx = NUM_AMBIENTS;
        while ch_idx < NUM_AMBIENTS + MAX_DYNAMIC_CHANNELS {
            let check = chan(ch_idx);
            if check != target_chan && (*check).sfx == sfx as *mut c_void && (*check).pos == 0 {
                let mut skip = rand() % ((0.1 * (*shm).speed as f64) as i32);
                if skip >= (*target_chan).end { skip = (*target_chan).end - 1; }
                (*target_chan).pos += skip;
                (*target_chan).end -= skip;
                break;
            }
            ch_idx += 1;
        }
    }

    #[no_mangle] pub unsafe extern "C" fn S_StopSound(entnum: i32, entchannel: i32) {
        let mut i = NUM_AMBIENTS;
        while i < NUM_AMBIENTS + MAX_DYNAMIC_CHANNELS {
            if (*chan(i)).entnum == entnum && (*chan(i)).entchannel == entchannel {
                MQ_PHASE_StopChannel(i as i32);
                (*chan(i)).end = 0;
                (*chan(i)).sfx = null_mut();
                return;
            }
            i += 1;
        }
    }

    #[no_mangle] pub unsafe extern "C" fn S_StopAllSounds(clear: i32) {
        if sound_started == 0 { return; }
        MQ_PHASE_StopAll();
        total_channels = (MAX_DYNAMIC_CHANNELS + NUM_AMBIENTS) as i32;
        let mut i = 0;
        while i < MAX_CHANNELS {
            if !(*chan(i)).sfx.is_null() { (*chan(i)).sfx = null_mut(); }
            i += 1;
        }
        core::ptr::write_bytes(addr_of_mut!(channels) as *mut ChannelT, 0, MAX_CHANNELS);
        if clear != 0 { S_ClearBuffer(); }
    }

    #[no_mangle] pub extern "C" fn S_StopAllSoundsC() { unsafe { S_StopAllSounds(1); } }

    #[no_mangle] pub unsafe extern "C" fn S_ClearBuffer() {
        if sound_started == 0 || shm.is_null() || (*shm).buffer.is_null() { return; }
        let clear = if (*shm).samplebits == 8 { 0x80u8 } else { 0u8 };
        core::ptr::write_bytes((*shm).buffer, clear, ((*shm).samples * (*shm).samplebits / 8) as usize);
    }

    #[no_mangle] pub unsafe extern "C" fn S_StaticSound(sfx: *mut SfxT, origin: *mut f32, vol: f32, attenuation: f32) {
        if sfx.is_null() { return; }
        if total_channels == MAX_CHANNELS as i32 {
            Con_Printf(c"total_channels == MAX_CHANNELS\n".as_ptr());
            return;
        }
        let ss = chan(total_channels as usize);
        total_channels += 1;
        let sc = S_LoadSound(sfx);
        if sc.is_null() { return; }
        if (*sc).loopstart == -1 {
            Con_Printf(c"Sound %s not looped\n".as_ptr(), (*sfx).name.as_ptr());
            return;
        }
        (*ss).sfx = sfx as *mut c_void;
        (*ss).origin.copy_from_slice(core::slice::from_raw_parts(origin, 3));
        (*ss).master_vol = vol as i32;
        (*ss).dist_mult = (attenuation / 64.0) / sound_nominal_clip_dist;
        (*ss).end = paintedtime + (*sc).length;
        SND_Spatialize(ss);
    }

    #[no_mangle] pub unsafe extern "C" fn S_UpdateAmbientSounds() {
        if snd_ambient == 0 { return; }
        if cl.worldmodel.is_null() { return; }
        let l = Mod_PointInLeaf(addr_of!(listener_origin) as *const f32, cl.worldmodel);
        if l.is_null() || ambient_level.value == 0.0 {
            for ac in 0..NUM_AMBIENTS { (*chan(ac)).sfx = null_mut(); }
            return;
        }
        for ac in 0..NUM_AMBIENTS {
            let c = chan(ac);
            (*c).sfx = ambient_sfx[ac] as *mut c_void;
            let sound_level = (*l).ambient_sound_level[ac] as i32;
            let nv = s_update_ambient_channel((*c).master_vol, ambient_level.value, sound_level, host_frametime, ambient_fade.value);
            (*c).master_vol = nv;
            (*c).leftvol = nv;
            (*c).rightvol = nv;
        }
    }

    #[no_mangle] pub unsafe extern "C" fn GetSoundtime() {
        let samplepos = SNDDMA_GetDMAPos();
        let st = &mut *addr_of_mut!(SOUNDTIME);
        st.paintedtime = paintedtime;
        let (stime, stop) = get_soundtime(st, samplepos, (*shm).samples, (*shm).channels);
        paintedtime = st.paintedtime;
        soundtime = stime;
        if stop { S_StopAllSounds(1); }
    }

    #[no_mangle] pub unsafe extern "C" fn S_Update_() {
        if sound_started == 0 || snd_blocked > 0 { return; }
        GetSoundtime();
        if paintedtime < soundtime { paintedtime = soundtime; }
        let endtime = super::s_update_endtime(soundtime, _snd_mixahead.value, (*shm).speed, (*shm).samples, (*shm).channels);
        S_PaintChannels(endtime);
        SNDDMA_Submit();
    }

    #[no_mangle] pub unsafe extern "C" fn S_ExtraUpdate() {
        if snd_noextraupdate.value != 0.0 { return; }
        S_Update_();
    }

    #[no_mangle] pub unsafe extern "C" fn S_Update(origin: *const f32, forward: *const f32, right: *const f32, up: *const f32) {
        if sound_started == 0 || snd_blocked > 0 { return; }
        (*addr_of_mut!(listener_origin)).copy_from_slice(core::slice::from_raw_parts(origin, 3));
        (*addr_of_mut!(listener_forward)).copy_from_slice(core::slice::from_raw_parts(forward, 3));
        (*addr_of_mut!(listener_right)).copy_from_slice(core::slice::from_raw_parts(right, 3));
        (*addr_of_mut!(listener_up)).copy_from_slice(core::slice::from_raw_parts(up, 3));
        if MQ_PHASE_IsEnabled() != 0 { MQ_PHASE_UpdateListener(origin, forward, right, up); }
        S_UpdateAmbientSounds();
        let mut combine: *mut ChannelT = null_mut();
        let mut i = NUM_AMBIENTS;
        while i < total_channels as usize {
            let ch = chan(i);
            if (*ch).sfx.is_null() { i += 1; continue; }
            SND_Spatialize(ch);
            if (*ch).leftvol == 0 && (*ch).rightvol == 0 { i += 1; continue; }
            if i >= MAX_DYNAMIC_CHANNELS + NUM_AMBIENTS {
                if !combine.is_null() && (*combine).sfx == (*ch).sfx {
                    (*combine).leftvol += (*ch).leftvol;
                    (*combine).rightvol += (*ch).rightvol;
                    (*ch).leftvol = 0; (*ch).rightvol = 0;
                    i += 1; continue;
                }
                combine = chan(MAX_DYNAMIC_CHANNELS + NUM_AMBIENTS);
                let mut j = MAX_DYNAMIC_CHANNELS + NUM_AMBIENTS;
                while j < i {
                    if (*combine).sfx == (*ch).sfx { break; }
                    j += 1; combine = combine.add(1);
                }
                if j == total_channels as usize {
                    combine = null_mut();
                } else {
                    if combine != ch {
                        (*combine).leftvol += (*ch).leftvol;
                        (*combine).rightvol += (*ch).rightvol;
                        (*ch).leftvol = 0; (*ch).rightvol = 0;
                    }
                    i += 1; continue;
                }
            }
            i += 1;
        }
        if snd_show.value != 0.0 {
            let mut total = 0;
            let mut k = 0;
            while k < total_channels as usize {
                let ch = chan(k);
                if !(*ch).sfx.is_null() && ((*ch).leftvol != 0 || (*ch).rightvol != 0) { total += 1; }
                k += 1;
            }
            Con_Printf(c"----(%i)----\n".as_ptr(), total);
        }
        S_Update_();
    }

    unsafe fn play_name(i: i32, name: *mut c_char) {
        if Q_strrchr(Cmd_Argv(i), b'.' as i32).is_null() {
            Q_strcpy(name, Cmd_Argv(i));
            Q_strcat(name, c".wav".as_ptr());
        } else {
            Q_strcpy(name, Cmd_Argv(i));
        }
    }

    #[no_mangle] pub extern "C" fn S_Play() {
        unsafe {
            static mut HASH: i32 = 345;
            let mut name = [0u8; 256];
            let mut i = 1;
            while i < Cmd_Argc() {
                play_name(i, name.as_mut_ptr() as *mut c_char);
                let sfx = S_PrecacheSound(name.as_mut_ptr() as *mut c_char);
                S_StartSound(HASH, 0, sfx, addr_of_mut!(listener_origin) as *mut f32, 1.0, 1.0);
                HASH += 1;
                i += 1;
            }
        }
    }

    #[no_mangle] pub extern "C" fn S_PlayVol() {
        unsafe {
            static mut HASH: i32 = 543;
            let mut name = [0u8; 256];
            let mut i = 1;
            while i < Cmd_Argc() {
                play_name(i, name.as_mut_ptr() as *mut c_char);
                let sfx = S_PrecacheSound(name.as_mut_ptr() as *mut c_char);
                let vol = Q_atof(Cmd_Argv(i + 1));
                S_StartSound(HASH, 0, sfx, addr_of_mut!(listener_origin) as *mut f32, vol, 1.0);
                HASH += 1;
                i += 2;
            }
        }
    }

    #[no_mangle] pub extern "C" fn S_SoundList() {
        unsafe {
            let mut total = 0;
            let mut i = 0;
            while i < num_sfx {
                let sfx = sfx_at(i);
                let sc = Cache_Check(addr_of_mut!((*sfx).cache)) as *mut SfxCache;
                if !sc.is_null() {
                    let size = (*sc).length * (*sc).width * ((*sc).stereo + 1);
                    total += size;
                    if (*sc).loopstart >= 0 { Con_Printf(c"L".as_ptr()); } else { Con_Printf(c" ".as_ptr()); }
                    Con_Printf(c"(%2db) %6i : %s\n".as_ptr(), (*sc).width * 8, size, (*sfx).name.as_ptr());
                }
                i += 1;
            }
            Con_Printf(c"Total resident: %i\n".as_ptr(), total);
        }
    }

    #[no_mangle] pub unsafe extern "C" fn S_LocalSound(sound: *const c_char) {
        if nosound.value != 0.0 || sound_started == 0 { return; }
        let sfx = S_PrecacheSound(sound.cast_mut());
        if sfx.is_null() {
            Con_Printf(c"S_LocalSound: can't cache %s\n".as_ptr(), sound);
            return;
        }
        S_StartSound(cl.viewentity, -1, sfx, addr_of!(vec3_origin) as *mut f32, 1.0, 1.0);
    }

    #[no_mangle] pub unsafe extern "C" fn S_ClearPrecache() {}
    #[no_mangle] pub unsafe extern "C" fn S_BeginPrecaching() {}
    #[no_mangle] pub unsafe extern "C" fn S_EndPrecaching() {}
}
