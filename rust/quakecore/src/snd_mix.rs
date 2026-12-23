//! Port of snd_mix.c's DSP kernels — the volume scale table, the channel paint
//! mixers (8- and 16-bit), and the clip-and-write to the 16-bit output. Pure:
//! buffers + volumes in, mixed/clipped samples out, no hardware globals.
//! Diff-tested bit-for-bit against the C original (`snd_mix_parity`). The
//! engine-gated wrappers added at promote read channel_t/sfxcache_t and the
//! shared paintbuffer and call into these.

/// A stereo mix sample (paintbuffer element): 32-bit accumulators per channel.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct SamplePair {
    pub left: i32,
    pub right: i32,
}

/// `SND_InitScaletable` — `[volume>>3][sample] = (i8)sample * (volume>>3 index) * 8`.
pub fn snd_init_scaletable() -> [[i32; 256]; 32] {
    let mut t = [[0i32; 256]; 32];
    for i in 0..32 {
        for j in 0..256 {
            t[i][j] = (j as i8 as i32) * i as i32 * 8;
        }
    }
    t
}

/// `Snd_WriteLinearBlastStereo16` — scale by snd_vol, clip to i16, interleaved.
/// Walks `[0, count)` in steps of two (L/R already interleaved in snd_p).
pub fn snd_write_linear_blast_stereo16(snd_p: &[i32], snd_vol: i32, count: usize, snd_out: &mut [i16]) {
    let mut i = 0;
    while i < count {
        for k in 0..2 {
            let val = (snd_p[i + k].wrapping_mul(snd_vol)) >> 8;
            snd_out[i + k] = if val > 0x7fff {
                0x7fff
            } else if val < -0x8000 {
                -0x8000
            } else {
                val as i16
            };
        }
        i += 2;
    }
}

/// `SND_PaintChannelFrom8` — accumulate an 8-bit channel into `paintbuffer` via
/// the scale table. Volumes are clamped to 255 (so `>>3` indexes 0..31).
pub fn snd_paint_channel_from8(
    paintbuffer: &mut [SamplePair],
    sfx: &[u8],
    leftvol: i32,
    rightvol: i32,
    count: usize,
    scaletable: &[[i32; 256]; 32],
) {
    let leftvol = if leftvol > 255 { 255 } else { leftvol };
    let rightvol = if rightvol > 255 { 255 } else { rightvol };
    let lscale = &scaletable[(leftvol >> 3) as usize];
    let rscale = &scaletable[(rightvol >> 3) as usize];
    for i in 0..count {
        let data = sfx[i] as usize;
        paintbuffer[i].left = paintbuffer[i].left.wrapping_add(lscale[data]);
        paintbuffer[i].right = paintbuffer[i].right.wrapping_add(rscale[data]);
    }
}

/// One channel's mutable mix state, as S_PaintChannels touches it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelPaint {
    pub leftvol: i32,
    pub rightvol: i32,
    pub pos: i32,
    pub end: i32,
    pub active: i32, // qboolean: sfx still playing
}

/// The per-channel inner loop of `S_PaintChannels` for an 8-bit sound: paint
/// `[paintedtime, end)` of this channel into `paintbuffer`, walking the sound and
/// restarting at `loopstart` (or stopping). Mirrors the original including the
/// `ch->leftvol`/`rightvol` clamp-to-255 side effect that SND_PaintChannelFrom8
/// applies, and the paint-from-index-0 behavior. (The 16-bit loop is identical
/// minus the clamp; it selects snd_paint_channel_from16.)
#[allow(clippy::too_many_arguments)]
pub fn paint_channel8(
    ch: &mut ChannelPaint,
    data: &[u8],
    sc_length: i32,
    sc_loopstart: i32,
    paintbuffer: &mut [SamplePair],
    scaletable: &[[i32; 256]; 32],
    paintedtime: i32,
    end: i32,
) {
    let mut ltime = paintedtime;
    while ltime < end {
        let count = if ch.end < end { ch.end - ltime } else { end - ltime };
        if count > 0 {
            // SND_PaintChannelFrom8 clamps the channel's volumes in place
            if ch.leftvol > 255 {
                ch.leftvol = 255;
            }
            if ch.rightvol > 255 {
                ch.rightvol = 255;
            }
            snd_paint_channel_from8(
                paintbuffer,
                &data[ch.pos as usize..],
                ch.leftvol,
                ch.rightvol,
                count as usize,
                scaletable,
            );
            ch.pos += count;
            ltime += count;
        }

        if ltime >= ch.end {
            // at the end of the sound: loop or stop
            if sc_loopstart >= 0 {
                ch.pos = sc_loopstart;
                ch.end = ltime + sc_length - ch.pos;
            } else {
                ch.active = 0;
                break;
            }
        }
    }
}

/// The per-channel inner loop of `S_PaintChannels` for a 16-bit sound — identical
/// to [`paint_channel8`] but without the volume clamp (SND_PaintChannelFrom16
/// doesn't clamp) and reading i16 samples.
pub fn paint_channel16(
    ch: &mut ChannelPaint,
    data: &[i16],
    sc_length: i32,
    sc_loopstart: i32,
    paintbuffer: &mut [SamplePair],
    paintedtime: i32,
    end: i32,
) {
    let mut ltime = paintedtime;
    while ltime < end {
        let count = if ch.end < end { ch.end - ltime } else { end - ltime };
        if count > 0 {
            snd_paint_channel_from16(
                paintbuffer,
                &data[ch.pos as usize..],
                ch.leftvol,
                ch.rightvol,
                count as usize,
            );
            ch.pos += count;
            ltime += count;
        }

        if ltime >= ch.end {
            if sc_loopstart >= 0 {
                ch.pos = sc_loopstart;
                ch.end = ltime + sc_length - ch.pos;
            } else {
                ch.active = 0;
                break;
            }
        }
    }
}

/// `S_TransferStereo16` — copy the mixed `paintbuffer` (as interleaved L/R ints,
/// from `paintedtime`) into the 16-bit DMA ring `out` (`samples` shorts), scaling
/// by the master volume and clipping, handling the recirculating wrap. Reuses the
/// clip kernel. `samples>>1` must be a power of two (the ring mask).
pub fn s_transfer_stereo16(
    paintbuffer: &[i32],
    paintedtime: i32,
    endtime: i32,
    samples: i32,
    volume_value: f32,
    out: &mut [i16],
) {
    let snd_vol = (volume_value * 256.0_f32) as i32;
    let mut snd_p_base = 0usize;
    let mut lpaintedtime = paintedtime;

    while lpaintedtime < endtime {
        // handle recirculating buffer issues
        let lpos = lpaintedtime & ((samples >> 1) - 1);
        let out_off = (lpos << 1) as usize;

        let mut snd_linear_count = (samples >> 1) - lpos;
        if lpaintedtime + snd_linear_count > endtime {
            snd_linear_count = endtime - lpaintedtime;
        }
        snd_linear_count <<= 1;

        snd_write_linear_blast_stereo16(
            &paintbuffer[snd_p_base..],
            snd_vol,
            snd_linear_count as usize,
            &mut out[out_off..],
        );

        snd_p_base += snd_linear_count as usize;
        lpaintedtime += snd_linear_count >> 1;
    }
}

/// `SND_PaintChannelFrom16` — accumulate a 16-bit channel into `paintbuffer`.
pub fn snd_paint_channel_from16(
    paintbuffer: &mut [SamplePair],
    sfx: &[i16],
    leftvol: i32,
    rightvol: i32,
    count: usize,
) {
    for i in 0..count {
        let data = sfx[i] as i32;
        let left = (data.wrapping_mul(leftvol)) >> 8;
        let right = (data.wrapping_mul(rightvol)) >> 8;
        paintbuffer[i].left = paintbuffer[i].left.wrapping_add(left);
        paintbuffer[i].right = paintbuffer[i].right.wrapping_add(right);
    }
}

// ===========================================================================
// Engine-gated promotion of snd_mix.c. The diff-tested cores above carry every
// sample of arithmetic; this is the thin orchestration that reads the still-C
// channel/dma globals (snd_dma.c) and drives those cores. paintbuffer and the
// scale table — used only inside snd_mix.c — become Rust-internal here.
// ===========================================================================
#[cfg(feature = "engine")]
mod engine {
    use super::{
        paint_channel8, paint_channel16, s_transfer_stereo16, snd_init_scaletable, ChannelPaint, SamplePair,
    };
    use crate::snd_ffi::{ChannelT, CvarT, DmaT, SfxCache, SfxT};
    use core::ptr::{addr_of, addr_of_mut};

    const PAINTBUFFER_SIZE: i32 = 512;

    // Sound FFI struct layouts (sfxcache_t/dma_t/channel_t/cvar_t) live in
    // crate::snd_ffi, shared with snd_mem (and snd_dma at promote).
    extern "C" {
        static mut paintedtime: i32;
        static mut shm: *mut DmaT;
        static mut channels: ChannelT; // really channel_t[MAX_CHANNELS]; the symbol is element 0
        static total_channels: i32;
        static volume: CvarT;
        fn S_LoadSound(sfx: *mut SfxT) -> *mut SfxCache;
    }

    // snd_mix.c-only globals, now owned here.
    static mut PAINTBUFFER: [SamplePair; PAINTBUFFER_SIZE as usize] =
        [SamplePair { left: 0, right: 0 }; PAINTBUFFER_SIZE as usize];
    static mut SCALETABLE: [[i32; 256]; 32] = [[0; 256]; 32];

    /// `SND_InitScaletable` — fill the now-Rust-owned scale table.
    #[no_mangle]
    pub unsafe extern "C" fn SND_InitScaletable() {
        *addr_of_mut!(SCALETABLE) = snd_init_scaletable();
    }

    unsafe fn transfer_paint_buffer(endtime: i32) {
        let dma = &*(*addr_of!(shm));
        let pt = *addr_of!(paintedtime);
        let vol = (*addr_of!(volume)).value;
        let pb = core::slice::from_raw_parts(addr_of!(PAINTBUFFER) as *const i32, PAINTBUFFER_SIZE as usize * 2);

        if dma.samplebits == 16 && dma.channels == 2 {
            let out = core::slice::from_raw_parts_mut(dma.buffer as *mut i16, dma.samples as usize);
            s_transfer_stereo16(pb, pt, endtime, dma.samples, vol, out);
            return;
        }

        // mono 16-bit / 8-bit: the correct single-pass transfer (this build's
        // extra outer while-loop is dead on macOS — always 16-bit stereo — and
        // would spin; the original engine has no such loop).
        let mut count = (endtime - pt) * dma.channels;
        let out_mask = dma.samples - 1;
        let mut out_idx = (pt * dma.channels) & out_mask;
        let step = (3 - dma.channels) as usize;
        let snd_vol = (vol * 256.0_f32) as i32;
        let mut pi = 0usize;
        let clip = |v: i32| if v > 0x7fff { 0x7fff } else if v < -0x8000 { -0x8000 } else { v };
        if dma.samplebits == 16 {
            let out = dma.buffer as *mut i16;
            while count > 0 {
                count -= 1;
                let val = clip(pb[pi].wrapping_mul(snd_vol) >> 8);
                pi += step;
                *out.add(out_idx as usize) = val as i16;
                out_idx = (out_idx + 1) & out_mask;
            }
        } else if dma.samplebits == 8 {
            let out = dma.buffer;
            while count > 0 {
                count -= 1;
                let val = clip(pb[pi].wrapping_mul(snd_vol) >> 8);
                pi += step;
                *out.add(out_idx as usize) = ((val >> 8) + 128) as u8;
                out_idx = (out_idx + 1) & out_mask;
            }
        }
    }

    /// `S_PaintChannels` — the outer chunk loop: clear the buffer, mix every
    /// active channel via the proven paint loops, transfer out.
    #[no_mangle]
    pub unsafe extern "C" fn S_PaintChannels(endtime: i32) {
        let chan0 = addr_of_mut!(channels) as *mut ChannelT;
        let nchan = *addr_of!(total_channels);

        while *addr_of!(paintedtime) < endtime {
            let pt = *addr_of!(paintedtime);
            let mut end = endtime;
            if endtime - pt > PAINTBUFFER_SIZE {
                end = pt + PAINTBUFFER_SIZE;
            }
            let n = (end - pt) as usize;

            // Scope the &mut to PAINTBUFFER so it drops before the transfer reads it.
            {
                let pb: &mut [SamplePair] = core::slice::from_raw_parts_mut(
                    addr_of_mut!(PAINTBUFFER) as *mut SamplePair,
                    PAINTBUFFER_SIZE as usize,
                );
                let table = &*addr_of!(SCALETABLE);

                // clear the paint buffer for this chunk
                for s in pb[..n].iter_mut() {
                    *s = SamplePair { left: 0, right: 0 };
                }

                for i in 0..nchan {
                    let ch = &mut *chan0.add(i as usize);
                    if ch.sfx.is_null() || (ch.leftvol == 0 && ch.rightvol == 0) {
                        continue;
                    }
                    // ch.sfx is stored as *mut c_void in the FFI channel struct;
                    // S_LoadSound takes the typed view (same pointer bits).
                    let sc = S_LoadSound(ch.sfx as *mut SfxT);
                    if sc.is_null() {
                        continue;
                    }
                    let sc = &*sc;
                    let mut cp = ChannelPaint {
                        leftvol: ch.leftvol,
                        rightvol: ch.rightvol,
                        pos: ch.pos,
                        end: ch.end,
                        active: 1,
                    };
                    if sc.width == 1 {
                        let data = core::slice::from_raw_parts(sc.data.as_ptr(), sc.length as usize);
                        paint_channel8(&mut cp, data, sc.length, sc.loopstart, &mut pb[..n], table, pt, end);
                    } else {
                        let data = core::slice::from_raw_parts(sc.data.as_ptr() as *const i16, sc.length as usize);
                        paint_channel16(&mut cp, data, sc.length, sc.loopstart, &mut pb[..n], pt, end);
                    }
                    ch.leftvol = cp.leftvol;
                    ch.rightvol = cp.rightvol;
                    ch.pos = cp.pos;
                    ch.end = cp.end;
                    if cp.active == 0 {
                        ch.sfx = core::ptr::null_mut(); // channel stopped
                    }
                }
            }

            transfer_paint_buffer(end);
            *addr_of_mut!(paintedtime) = end;
        }
    }
}
