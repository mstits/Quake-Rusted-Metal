// Frozen C reference for snd_mix.c's DSP kernels (SND_InitScaletable,
// Snd_WriteLinearBlastStereo16, SND_PaintChannelFrom8/16), adapted to take their
// buffers/volumes as parameters instead of the channel_t/sfxcache_t/paintbuffer
// globals, so quakecore::snd_mix can be diff-tested bit-for-bit. The loop bodies
// are verbatim from src/core/snd_mix.c. No mutable globals -> tests may run in
// parallel.

typedef struct { int left; int right; } portable_samplepair_t;

void sndmix_init_scaletable(int *out /* [32*256] row-major */) {
    int i, j;
    for (i = 0; i < 32; i++)
        for (j = 0; j < 256; j++)
            out[i*256 + j] = ((signed char)j) * i * 8;
}

void sndmix_write_linear_blast_stereo16(const int *snd_p, int snd_vol, int count, short *snd_out) {
    int i, val;
    for (i = 0; i < count; i += 2) {
        val = (snd_p[i] * snd_vol) >> 8;
        if (val > 0x7fff)
            snd_out[i] = 0x7fff;
        else if (val < (short)0x8000)
            snd_out[i] = (short)0x8000;
        else
            snd_out[i] = val;

        val = (snd_p[i + 1] * snd_vol) >> 8;
        if (val > 0x7fff)
            snd_out[i + 1] = 0x7fff;
        else if (val < (short)0x8000)
            snd_out[i + 1] = (short)0x8000;
        else
            snd_out[i + 1] = val;
    }
}

void sndmix_paint8(portable_samplepair_t *paintbuffer, const unsigned char *sfx,
                   int leftvol, int rightvol, int count, const int *scaletable) {
    const int *lscale, *rscale;
    int i, data;

    if (leftvol > 255)
        leftvol = 255;
    if (rightvol > 255)
        rightvol = 255;

    lscale = scaletable + (leftvol >> 3) * 256;
    rscale = scaletable + (rightvol >> 3) * 256;

    for (i = 0; i < count; i++) {
        data = sfx[i];
        paintbuffer[i].left += lscale[data];
        paintbuffer[i].right += rscale[data];
    }
}

void sndmix_transfer_stereo16(const int *paintbuffer, int paintedtime, int endtime,
                              int samples, float volume_value, short *out) {
    int snd_vol = volume_value * 256;
    const int *snd_p = paintbuffer;
    int lpaintedtime = paintedtime;
    int snd_linear_count, lpos;

    while (lpaintedtime < endtime) {
        lpos = lpaintedtime & ((samples >> 1) - 1);
        short *snd_out = out + (lpos << 1);

        snd_linear_count = (samples >> 1) - lpos;
        if (lpaintedtime + snd_linear_count > endtime)
            snd_linear_count = endtime - lpaintedtime;

        snd_linear_count <<= 1;

        sndmix_write_linear_blast_stereo16(snd_p, snd_vol, snd_linear_count, snd_out);

        snd_p += snd_linear_count;
        lpaintedtime += (snd_linear_count >> 1);
    }
}

void sndmix_paint16(portable_samplepair_t *paintbuffer, const short *sfx,
                    int leftvol, int rightvol, int count) {
    int i, data, left, right;
    for (i = 0; i < count; i++) {
        data = sfx[i];
        left = (data * leftvol) >> 8;
        right = (data * rightvol) >> 8;
        paintbuffer[i].left += left;
        paintbuffer[i].right += right;
    }
}

typedef struct { int leftvol, rightvol, pos, end, active; } chpaint_t;

// The per-channel inner loop of S_PaintChannels (8-bit), verbatim, with the
// SND_PaintChannelFrom8 channel-volume clamp inlined (it would also clamp inside,
// to the same result).
void sndmix_paint_channel8(chpaint_t *ch, const unsigned char *data, int sc_length,
                           int sc_loopstart, portable_samplepair_t *paintbuffer,
                           const int *scaletable, int paintedtime, int end) {
    int ltime = paintedtime, count;
    while (ltime < end) {
        if (ch->end < end)
            count = ch->end - ltime;
        else
            count = end - ltime;

        if (count > 0) {
            if (ch->leftvol > 255) ch->leftvol = 255;
            if (ch->rightvol > 255) ch->rightvol = 255;
            sndmix_paint8(paintbuffer, data + ch->pos, ch->leftvol, ch->rightvol, count, scaletable);
            ch->pos += count;
            ltime += count;
        }

        if (ltime >= ch->end) {
            if (sc_loopstart >= 0) {
                ch->pos = sc_loopstart;
                ch->end = ltime + sc_length - ch->pos;
            } else {
                ch->active = 0;
                break;
            }
        }
    }
}

void sndmix_paint_channel16(chpaint_t *ch, const short *data, int sc_length,
                            int sc_loopstart, portable_samplepair_t *paintbuffer,
                            int paintedtime, int end) {
    int ltime = paintedtime, count;
    while (ltime < end) {
        if (ch->end < end)
            count = ch->end - ltime;
        else
            count = end - ltime;

        if (count > 0) {
            sndmix_paint16(paintbuffer, data + ch->pos, ch->leftvol, ch->rightvol, count);
            ch->pos += count;
            ltime += count;
        }

        if (ltime >= ch->end) {
            if (sc_loopstart >= 0) {
                ch->pos = sc_loopstart;
                ch->end = ltime + sc_length - ch->pos;
            } else {
                ch->active = 0;
                break;
            }
        }
    }
}
