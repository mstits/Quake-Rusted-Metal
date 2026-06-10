// Frozen C reference for snd_mem.c's ResampleSfx resampling kernel, adapted to
// take its inputs as parameters instead of the sfx/shm/loadas8bit globals so
// quakecore::snd_mem::resample_sfx can be diff-tested bit-for-bit. The loop body
// is verbatim from src/core/snd_mem.c. LittleShort is identity on the
// little-endian target (arm64), matching the C build.

#include <string.h>

typedef unsigned char byte;

static short LittleShort(short l) { return l; }

int sndref_resample(const byte *data, int in_length, int inrate, int outrate,
                    int inwidth, int loadas8bit, byte *out, int *out_width_p) {
    int outcount, srcsample, i, sample, samplefrac, fracstep, out_width;
    float stepscale;

    stepscale = (float)inrate / outrate; // this is usually 0.5, 1, or 2
    outcount = in_length / stepscale;
    out_width = loadas8bit ? 1 : inwidth;

    if (stepscale == 1 && inwidth == 1 && out_width == 1) {
        for (i = 0; i < outcount; i++)
            ((signed char *)out)[i] = (int)((unsigned char)(data[i]) - 128);
    } else {
        samplefrac = 0;
        fracstep = stepscale * 256;
        for (i = 0; i < outcount; i++) {
            srcsample = samplefrac >> 8;
            samplefrac += fracstep;
            if (inwidth == 2)
                sample = LittleShort(((short *)data)[srcsample]);
            else
                sample = (int)((unsigned char)(data[srcsample]) - 128) << 8;
            if (out_width == 2)
                ((short *)out)[i] = sample;
            else
                ((signed char *)out)[i] = sample >> 8;
        }
    }

    *out_width_p = out_width;
    return outcount;
}

// ---- WAV header parser (GetWavinfo + helpers), frozen from snd_mem.c ----
// Globals and helpers verbatim; Con_Printf/Sys_Error are no-op stubs (the test
// avoids the Sys_Error path), Q_strncmp is the stock Quake version.

typedef struct { int rate, width, channels, loopstart, samples, dataofs; } wavinfo_t;

static byte *data_p;
static byte *iff_end;
static byte *last_chunk;
static byte *iff_data;
static int   iff_chunk_len;

static int Q_strncmp(const char *s1, const char *s2, int count) {
    while (1) {
        if (!count--) return 0;
        if (*s1 != *s2) return -1;
        if (!*s1) return 0;
        s1++; s2++;
    }
}
static void Con_Printf(const char *fmt, ...) { (void)fmt; }
static void Sys_Error(const char *fmt, ...) { (void)fmt; }

static short GetLittleShort(void) {
    short val = 0;
    val = *data_p;
    val = val + (*(data_p + 1) << 8);
    data_p += 2;
    return val;
}
static int GetLittleLong(void) {
    int val = 0;
    val = *data_p;
    val = val + (*(data_p + 1) << 8);
    val = val + (*(data_p + 2) << 16);
    val = val + (*(data_p + 3) << 24);
    data_p += 4;
    return val;
}
static void FindNextChunk(char *name) {
    while (1) {
        data_p = last_chunk;
        if (data_p >= iff_end) { data_p = NULL; return; }
        data_p += 4;
        iff_chunk_len = GetLittleLong();
        if (iff_chunk_len < 0) { data_p = NULL; return; }
        data_p -= 8;
        last_chunk = data_p + 8 + ((iff_chunk_len + 1) & ~1);
        if (!Q_strncmp((char *)data_p, name, 4)) return;
    }
}
static void FindChunk(char *name) { last_chunk = iff_data; FindNextChunk(name); }

static wavinfo_t GetWavinfo(char *name, byte *wav, int wavlength) {
    wavinfo_t info; int i, format, samples;
    memset(&info, 0, sizeof(info));
    if (!wav) return info;
    iff_data = wav;
    iff_end = wav + wavlength;
    FindChunk("RIFF");
    if (!(data_p && !Q_strncmp((char *)(data_p + 8), "WAVE", 4))) { Con_Printf("Missing RIFF/WAVE chunks\n"); return info; }
    iff_data = data_p + 12;
    FindChunk("fmt ");
    if (!data_p) { Con_Printf("Missing fmt chunk\n"); return info; }
    data_p += 8;
    format = GetLittleShort();
    if (format != 1) { Con_Printf("Microsoft PCM format only\n"); return info; }
    info.channels = GetLittleShort();
    info.rate = GetLittleLong();
    data_p += 4 + 2;
    info.width = GetLittleShort() / 8;
    FindChunk("cue ");
    if (data_p) {
        data_p += 32;
        info.loopstart = GetLittleLong();
        FindNextChunk("LIST");
        if (data_p) {
            if (!strncmp((const char *)(data_p + 28), "mark", 4)) {
                data_p += 24;
                i = GetLittleLong();
                info.samples = info.loopstart + i;
            }
        }
    } else info.loopstart = -1;
    FindChunk("data");
    if (!data_p) { Con_Printf("Missing data chunk\n"); return info; }
    data_p += 4;
    samples = GetLittleLong() / info.width;
    if (info.samples) { if (samples < info.samples) Sys_Error("Sound %s has a bad loop length", name); }
    else info.samples = samples;
    info.dataofs = data_p - wav;
    return info;
}

void sndref_getwavinfo(const unsigned char *wav, int wavlength, wavinfo_t *out) {
    *out = GetWavinfo("test", (byte *)wav, wavlength);
}

// load_sound_len — S_LoadSound's cache-buffer size computation (frozen).
int sndref_load_sound_len(int samples, int rate, int speed, int width, int channels) {
    float stepscale = (float)rate / speed;
    int len = samples / stepscale;
    len = len * width * channels;
    return len;
}
