// Frozen C reference for snd_dma.c's SND_Spatialize, adapted to take the
// channel/listener fields as parameters instead of channel_t/cl/listener_*/shm
// globals, so quakecore::snd_dma::snd_spatialize can be diff-tested bit-for-bit.
// The body is verbatim from src/core/snd_dma.c. VectorNormalize is linked from
// mathlib.c (built -ffp-contract=off); DotProduct/VectorSubtract are the stock
// mathlib.h macros.

typedef float vec_t;
typedef vec_t vec3_t[3];

#define DotProduct(x, y) (x[0] * y[0] + x[1] * y[1] + x[2] * y[2])
#define VectorSubtract(a, b, c) { c[0] = a[0] - b[0]; c[1] = a[1] - b[1]; c[2] = a[2] - b[2]; }

extern vec_t VectorNormalize(vec3_t v);

void sndref_spatialize(int entnum, int viewentity, int master_vol,
                       const float *origin, const float *listener_origin,
                       const float *listener_right, float dist_mult, int channels,
                       int *leftvol_out, int *rightvol_out) {
    vec_t dot;
    vec_t dist;
    vec_t lscale, rscale, scale;
    vec3_t source_vec;
    int leftvol, rightvol;

    if (entnum == viewentity) {
        *leftvol_out = master_vol;
        *rightvol_out = master_vol;
        return;
    }

    VectorSubtract(origin, listener_origin, source_vec);

    dist = VectorNormalize(source_vec) * dist_mult;

    dot = DotProduct(listener_right, source_vec);

    if (channels == 1) {
        rscale = 1.0;
        lscale = 1.0;
    } else {
        rscale = 1.0 + dot;
        lscale = 1.0 - dot;
    }

    scale = (1.0 - dist) * rscale;
    rightvol = (int)(master_vol * scale);
    if (rightvol < 0)
        rightvol = 0;

    scale = (1.0 - dist) * lscale;
    leftvol = (int)(master_vol * scale);
    if (leftvol < 0)
        leftvol = 0;

    *leftvol_out = leftvol;
    *rightvol_out = rightvol;
}

// ---- SND_PickChannel, frozen from snd_dma.c (globals -> params) ----
typedef struct { int entnum, entchannel, has_sfx, end; } pickchannel_t;

int sndref_pick_channel(pickchannel_t *channels, int num_ambients, int max_dynamic,
                        int entnum, int entchannel, int viewentity, int paintedtime) {
    int ch_idx, first_to_die = -1, life_left = 0x7fffffff;
    for (ch_idx = num_ambients; ch_idx < num_ambients + max_dynamic; ch_idx++) {
        if (entchannel != 0 && channels[ch_idx].entnum == entnum
            && (channels[ch_idx].entchannel == entchannel || entchannel == -1)) {
            first_to_die = ch_idx;
            break;
        }
        if (channels[ch_idx].entnum == viewentity && entnum != viewentity && channels[ch_idx].has_sfx)
            continue;
        if (channels[ch_idx].end - paintedtime < life_left) {
            life_left = channels[ch_idx].end - paintedtime;
            first_to_die = ch_idx;
        }
    }
    if (first_to_die == -1) return -1;
    if (channels[first_to_die].has_sfx) channels[first_to_die].has_sfx = 0;
    return first_to_die;
}

// S_UpdateAmbientSounds per-channel ramp, frozen from snd_dma.c.
int sndref_update_ambient_channel(int master_vol, float ambient_level, int sound_level,
                                  double host_frametime, float ambient_fade) {
    float vol = ambient_level * sound_level;
    if (vol < 8) vol = 0;
    if (master_vol < vol) {
        master_vol += host_frametime * ambient_fade;
        if (master_vol > vol) master_vol = vol;
    } else if (master_vol > vol) {
        master_vol -= host_frametime * ambient_fade;
        if (master_vol < vol) master_vol = vol;
    }
    return master_vol;
}

// GetSoundtime core, frozen from snd_dma.c (statics/globals -> params,
// S_StopAllSounds -> the should_stop flag).
int sndref_get_soundtime(int samplepos, int *buffers, int *oldsamplepos, int *paintedtime,
                         int samples, int channels, int *should_stop) {
    int fullsamples = samples / channels;
    *should_stop = 0;
    if (samplepos < *oldsamplepos) {
        (*buffers)++;
        if (*paintedtime > 0x40000000) {
            *buffers = 0;
            *paintedtime = fullsamples;
            *should_stop = 1;
        }
    }
    *oldsamplepos = samplepos;
    return (*buffers) * fullsamples + samplepos / channels;
}

// S_Update_'s mix-ahead window, frozen from snd_dma.c — the unsigned/float
// arithmetic (endtime = (unsigned)((float)soundtime + mixahead*speed)) that an
// integer add gets wrong once soundtime passes 2^24 sample-pairs.
int sndref_update_endtime(int soundtime, float snd_mixahead, int speed, int samples, int channels) {
    unsigned endtime;
    int samps;
    endtime = soundtime + snd_mixahead * speed;
    samps = samples >> (channels - 1);
    if (endtime - soundtime > samps)
        endtime = soundtime + samps;
    return (int)endtime;
}
