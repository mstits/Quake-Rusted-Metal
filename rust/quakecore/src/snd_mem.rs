//! Port of snd_mem.c's resampling kernel (the core of ResampleSfx) — pure: input
//! PCM + rates + widths in, output PCM out, no cache/hardware globals. Diff-tested
//! bit-for-bit against the C original (`snd_mem_parity`). The engine-gated wrapper
//! added at promote reads sfx/shm/loadas8bit and calls straight into this.
//!
//! Byte handling matches the C exactly: 16-bit samples are little-endian (`LittleShort`
//! is identity on the target), and the `(unsigned char) - 128` 8-bit centering, the
//! `<< 8` / `>> 8` width conversions, and the fixed-point 24.8 accumulator are
//! reproduced verbatim.

/// Parsed WAV header — mirrors wavinfo_t (sound.h); field order/types match.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct WavInfo {
    pub rate: i32,
    pub width: i32,
    pub channels: i32,
    pub loopstart: i32,
    pub samples: i32,
    pub dataofs: i32,
}

/// Cursor over the WAV bytes — the data_p/iff_* globals of snd_mem.c, made local.
/// Reads are bounds-checked: a read past the end yields `None`, and the parser
/// returns the info accumulated so far (where the C silently over-reads). On
/// well-formed input no read goes out of bounds, so the result is bit-identical.
struct WavCursor<'a> {
    wav: &'a [u8],
    data_p: Option<usize>,
    iff_end: usize,
    last_chunk: usize,
    iff_data: usize,
    iff_chunk_len: i32,
}

impl WavCursor<'_> {
    fn get_little_short(&mut self) -> Option<i16> {
        let p = self.data_p?;
        let b = self.wav.get(p..p + 2)?;
        self.data_p = Some(p + 2);
        Some(i16::from_le_bytes([b[0], b[1]]))
    }

    fn get_little_long(&mut self) -> Option<i32> {
        let p = self.data_p?;
        let b = self.wav.get(p..p + 4)?;
        self.data_p = Some(p + 4);
        Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// FindNextChunk — scan from last_chunk for a 4-byte chunk id; sets data_p to
    /// the chunk header (or None if not found / bad length / OOB).
    fn find_next_chunk(&mut self, name: &[u8; 4]) {
        loop {
            let lc = self.last_chunk;
            if lc >= self.iff_end {
                self.data_p = None; // didn't find the chunk
                return;
            }
            self.data_p = Some(lc + 4); // read length at lc+4
            self.iff_chunk_len = match self.get_little_long() {
                Some(v) => v,
                None => {
                    self.data_p = None;
                    return;
                }
            };
            if self.iff_chunk_len < 0 {
                self.data_p = None;
                return;
            }
            self.data_p = Some(lc); // data_p -= 8
            self.last_chunk = lc + 8 + ((self.iff_chunk_len + 1) & !1) as usize;
            match self.wav.get(lc..lc + 4) {
                Some(id) if id == name => return,
                Some(_) => continue,
                None => {
                    self.data_p = None;
                    return;
                }
            }
        }
    }

    fn find_chunk(&mut self, name: &[u8; 4]) {
        self.last_chunk = self.iff_data;
        self.find_next_chunk(name);
    }
}

/// `GetWavinfo` — parse a Microsoft PCM WAV header into a [`WavInfo`].
pub fn get_wavinfo(wav: &[u8]) -> WavInfo {
    let mut info = WavInfo::default();
    if wav.is_empty() {
        return info;
    }

    let mut c = WavCursor {
        wav,
        data_p: None,
        iff_end: wav.len(),
        last_chunk: 0,
        iff_data: 0,
        iff_chunk_len: 0,
    };

    // find "RIFF" chunk, require "WAVE" right after
    c.find_chunk(b"RIFF");
    match c.data_p {
        Some(p) if matches!(wav.get(p + 8..p + 12), Some(b"WAVE")) => {}
        _ => return info, // Missing RIFF/WAVE chunks
    }
    let riff = c.data_p.unwrap();

    // get "fmt " chunk
    c.iff_data = riff + 12;
    c.find_chunk(b"fmt ");
    let Some(fmt) = c.data_p else {
        return info; // Missing fmt chunk
    };
    c.data_p = Some(fmt + 8);
    let format = match c.get_little_short() {
        Some(v) => v,
        None => return info,
    };
    if format != 1 {
        return info; // Microsoft PCM only
    }

    info.channels = match c.get_little_short() {
        Some(v) => v as i32,
        None => return info,
    };
    info.rate = match c.get_little_long() {
        Some(v) => v,
        None => return info,
    };
    c.data_p = Some(c.data_p.unwrap() + 4 + 2);
    info.width = match c.get_little_short() {
        Some(v) => (v / 8) as i32,
        None => return info,
    };

    // get cue chunk
    c.find_chunk(b"cue ");
    if let Some(cue) = c.data_p {
        c.data_p = Some(cue + 32);
        info.loopstart = match c.get_little_long() {
            Some(v) => v,
            None => return info,
        };

        // if the next chunk is a LIST chunk, look for a cue length marker
        c.find_next_chunk(b"LIST");
        if let Some(p) = c.data_p {
            if matches!(wav.get(p + 28..p + 32), Some(b"mark")) {
                c.data_p = Some(p + 24);
                let i = match c.get_little_long() {
                    Some(v) => v,
                    None => return info,
                };
                info.samples = info.loopstart + i; // samples in loop
            }
        }
    } else {
        info.loopstart = -1;
    }

    // find data chunk
    c.find_chunk(b"data");
    let Some(data) = c.data_p else {
        return info; // Missing data chunk
    };
    c.data_p = Some(data + 4);
    let samples = if info.width != 0 {
        match c.get_little_long() {
            Some(v) => v / info.width,
            None => return info,
        }
    } else {
        0
    };

    if info.samples == 0 {
        info.samples = samples;
    }
    // (C aborts via Sys_Error if a declared loop is longer than the data; we keep
    // the looped info.samples — that path kills the engine anyway.)

    info.dataofs = c.data_p.unwrap() as i32;
    info
}

/// Resample `data` (the first `in_length` input samples at `inrate`/`inwidth`)
/// to `outrate`, writing into `out`. Returns `(outcount, out_width)`.
/// `loadas8bit` forces 8-bit output (matching the loadas8bit cvar).
pub fn resample_sfx(
    data: &[u8],
    in_length: i32,
    inrate: i32,
    outrate: i32,
    inwidth: i32,
    loadas8bit: bool,
    out: &mut [u8],
) -> (i32, i32) {
    let stepscale = inrate as f32 / outrate as f32; // usually 0.5, 1, or 2
    let out_width = if loadas8bit { 1 } else { inwidth };
    // A zero (or non-finite) rate makes stepscale 0/NaN -> outcount +inf ->
    // i32::MAX and the loop walks far past `out`. Valid input never hits
    // this (all callers gate the rate), so the difftest kernel is unaffected.
    if !(stepscale > 0.0) {
        return (0, out_width);
    }
    let outcount = (in_length as f32 / stepscale) as i32;

    if stepscale == 1.0 && inwidth == 1 && out_width == 1 {
        // fast special case: 8-bit unsigned -> signed, 1:1
        for i in 0..outcount as usize {
            out[i] = ((data[i] as i32) - 128) as i8 as u8;
        }
    } else {
        // general case: 24.8 fixed-point walk over the source
        let mut samplefrac: i32 = 0;
        let fracstep = (stepscale * 256.0) as i32;
        for i in 0..outcount as usize {
            let srcsample = (samplefrac >> 8) as usize;
            samplefrac = samplefrac.wrapping_add(fracstep);
            let sample: i32 = if inwidth == 2 {
                i16::from_le_bytes([data[srcsample * 2], data[srcsample * 2 + 1]]) as i32
            } else {
                ((data[srcsample] as i32) - 128) << 8
            };
            if out_width == 2 {
                let s = sample as i16;
                out[i * 2..i * 2 + 2].copy_from_slice(&s.to_le_bytes());
            } else {
                out[i] = (sample >> 8) as i8 as u8;
            }
        }
    }

    (outcount, out_width)
}

/// The cache-buffer size S_LoadSound allocates for a resampled sound: the output
/// sample count (`samples / stepscale`) times width times channels. Extracted so
/// the critical allocation size — a mismatch over/under-allocates the resample
/// target — is diff-tested. `stepscale = rate / speed` (float, as in the C).
pub fn load_sound_len(samples: i32, rate: i32, speed: i32, width: i32, channels: i32) -> i32 {
    let stepscale = rate as f32 / speed as f32;
    let len = (samples as f32 / stepscale) as i32;
    len.wrapping_mul(width).wrapping_mul(channels)
}

// ===========================================================================
// Engine-gated promotion of snd_mem.c. resample_sfx/get_wavinfo/load_sound_len
// above are diff-tested; this is the file/cache glue: S_LoadSound (load a WAV,
// parse it, allocate the cache, resample into it) and the ResampleSfx wrapper.
// ===========================================================================
#[cfg(feature = "engine")]
mod engine {
    use super::{get_wavinfo, load_sound_len, resample_sfx};
    use core::ffi::{c_char, c_void};
    use core::ptr::addr_of;

    use crate::ffi::cache_user_t;
    use crate::snd_ffi::{CvarT, DmaT, SfxCache, SfxT};

    // Sound FFI struct layouts (sfx_t/sfxcache_t/dma_t/cvar_t) live in
    // crate::snd_ffi, shared with snd_mix (and snd_dma at promote).
    extern "C" {
        static mut shm: *mut DmaT;
        static loadas8bit: CvarT;
        static mut com_filesize: i32;
        fn Cache_Check(c: *mut cache_user_t) -> *mut c_void;
        fn Cache_Alloc(c: *mut cache_user_t, size: i32, name: *const c_char) -> *mut c_void;
        fn COM_LoadStackFile(path: *const c_char, buffer: *mut c_void, bufsize: i32) -> *mut c_void;
        fn Con_Printf(fmt: *const c_char, ...);
    }

    /// ResampleSfx — resample `data` into the sound's cache entry `sc`, setting
    /// its header. Reuses the diff-tested kernel; the Cache_Check the C does is
    /// redundant here (S_LoadSound just allocated `sc`), so we take `sc` directly.
    unsafe fn resample_into(sc: *mut SfxCache, alloc_len: i32, inrate: i32, inwidth: i32, data: *const u8, data_len: usize) {
        let sc = &mut *sc;
        let speed = (*(*addr_of!(shm))).speed;
        let stepscale = inrate as f32 / speed as f32;
        // D-SND-2: clamp the declared sample count to the PCM bytes actually
        // loaded. A hostile (or sloppy) data-chunk length must not walk the
        // resampler past the file buffer — the C over-read adjacent heap here.
        // Well-formed files are unaffected: samples <= available bytes.
        let width_now = sc.width.max(1);
        let avail_samples = (data_len / width_now as usize) as i32;
        let in_length = sc.length.clamp(0, avail_samples); // = min(info.samples, avail)
        let load8 = (*addr_of!(loadas8bit)).value != 0.0;

        let input = core::slice::from_raw_parts(data, data_len);
        let out = core::slice::from_raw_parts_mut(sc.data.as_mut_ptr(), alloc_len.max(0) as usize);
        let (outcount, out_width) = resample_sfx(input, in_length, inrate, speed, inwidth, load8, out);

        sc.length = outcount;
        if sc.loopstart != -1 {
            sc.loopstart = (sc.loopstart as f32 / stepscale) as i32;
        }
        sc.speed = speed;
        sc.width = out_width;
        sc.stereo = 0;
    }

    /// `S_LoadSound` — load (or return cached) the WAV for `s`.
    #[no_mangle]
    pub unsafe extern "C" fn S_LoadSound(s: *mut SfxT) -> *mut SfxCache {
        let s = &mut *s;

        // already in memory?
        let cached = Cache_Check(&mut s.cache);
        if !cached.is_null() {
            return cached as *mut SfxCache;
        }

        // build "sound/<name>" (bounded; the C uses an unchecked 256-byte buffer)
        let mut namebuffer = [0u8; 256];
        let prefix = b"sound/";
        namebuffer[..prefix.len()].copy_from_slice(prefix);
        let mut n = prefix.len();
        for &b in s.name.iter() {
            if b == 0 || n >= namebuffer.len() - 1 {
                break;
            }
            namebuffer[n] = b;
            n += 1;
        }
        namebuffer[n] = 0;

        let mut stackbuf = [0u8; 1024];
        let data = COM_LoadStackFile(namebuffer.as_ptr() as *const c_char, stackbuf.as_mut_ptr() as *mut c_void, stackbuf.len() as i32) as *const u8;
        if data.is_null() {
            Con_Printf(b"Couldn't load %s\n\0".as_ptr() as *const c_char, namebuffer.as_ptr());
            return core::ptr::null_mut();
        }

        let filesize = *addr_of!(com_filesize);
        let info = get_wavinfo(core::slice::from_raw_parts(data, filesize.max(0) as usize));
        if info.channels != 1 {
            Con_Printf(b"%s is a stereo sample\n\0".as_ptr() as *const c_char, s.name.as_ptr());
            return core::ptr::null_mut();
        }

        // D-SND-1: reject unusable formats before they reach the resampler.
        // rate<=0 divides by zero (stepscale 0 -> +inf outcount); a width
        // other than 8/16-bit, or a negative sample count, corrupts the
        // cache allocation. The C crashed or wrote past buffers on these;
        // we skip the sound instead.
        if info.rate <= 0 || (info.width != 1 && info.width != 2) || info.samples < 0 {
            Con_Printf(b"S_LoadSound: %s has an unusable format\n\0".as_ptr() as *const c_char, s.name.as_ptr());
            return core::ptr::null_mut();
        }

        let speed = (*(*addr_of!(shm))).speed;
        let len = load_sound_len(info.samples, info.rate, speed, info.width, info.channels);
        if len < 0 {
            Con_Printf(b"S_LoadSound: %s is too large\n\0".as_ptr() as *const c_char, s.name.as_ptr());
            return core::ptr::null_mut();
        }

        let sc = Cache_Alloc(&mut s.cache, len + core::mem::size_of::<SfxCache>() as i32, s.name.as_ptr() as *const c_char);
        if sc.is_null() {
            return core::ptr::null_mut();
        }
        let scp = sc as *mut SfxCache;
        (*scp).length = info.samples;
        (*scp).loopstart = info.loopstart;
        (*scp).speed = info.rate;
        (*scp).width = info.width;
        (*scp).stereo = info.channels;

        // input PCM = data + dataofs, through end of file
        let in_off = info.dataofs.max(0) as usize;
        let in_len = (filesize.max(0) as usize).saturating_sub(in_off);
        resample_into(scp, len, (*scp).speed, (*scp).width, data.add(in_off), in_len);

        // scp and sc are the same address; return the typed view.
        scp
    }
}
