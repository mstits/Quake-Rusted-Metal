/* Externals the frozen C reference sources reference but that the differential
 * harness does not link the rest of the engine for. mathlib.c needs Sys_Error;
 * msg_ref.c needs net_message + a handful of engine services. These are only
 * here so the references link — the parity tests drive the readers/writers
 * directly and never exercise the error/print paths. */
#include "quakedef.h"
#include <stdlib.h>
#include <string.h>

void Sys_Error(char *error, ...) {
    (void)error;
    abort();
}

void Con_Printf(char *fmt, ...) {
    (void)fmt; /* no-op */
}

void Con_DPrintf(char *fmt, ...) {
    (void)fmt; /* no-op */
}

/* The harness manipulates this directly to feed the readers. */
sizebuf_t net_message;

/* arm64 is little-endian, so the engine wires LittleLong to identity. */
static int identity_long(int l) { return l; }
int (*LittleLong)(int) = identity_long;

int Q_strlen(char *str) { return (int)strlen(str); }

void Q_memcpy(void *dest, void *src, int count) { memcpy(dest, src, (size_t)count); }
void Q_memset(void *dest, int fill, int count) { memset(dest, fill, (size_t)count); }

static float identity_float(float f) { return f; }
float (*LittleFloat)(float) = identity_float;
static short identity_short(short s) { return s; }
short (*LittleShort)(short) = identity_short;

/* ---- model.c globals the harness drives ---- */
char loadname[32] = "difftest";
int r_pixbytes = 1;              /* software renderer default */
unsigned short d_8to16table[256];
int com_filesize;               /* set by the model harness before each load */

/* ---- controllable bump Hunk for model-loader parity ----
 * Both the frozen C reference and the Rust port call this same Hunk_AllocName.
 * The harness runs them SEQUENTIALLY with mq_hunk_reset() between, so each gets
 * an identical allocation sequence into the same arena — the resulting bytes are
 * directly comparable. Zero-fills like the real Hunk_Alloc. */
#define MQ_HUNK_CAP (64 * 1024 * 1024)
static unsigned char mq_hunk[MQ_HUNK_CAP];
static long mq_hunk_off = 0;

void *Hunk_AllocName(int size, char *name) {
    (void)name;
    if (size < 0) abort();
    long aligned = (size + 15) & ~15L; /* 16-byte align, deterministic */
    if (mq_hunk_off + aligned > MQ_HUNK_CAP) abort();
    void *p = &mq_hunk[mq_hunk_off];
    memset(p, 0, (size_t)aligned);
    mq_hunk_off += aligned;
    return p;
}

void mq_hunk_reset(void) { mq_hunk_off = 0; }
long mq_hunk_used(void) { return mq_hunk_off; }
unsigned char *mq_hunk_base(void) { return mq_hunk; }

int Hunk_LowMark(void) { return (int)mq_hunk_off; }
void Hunk_FreeToLowMark(int mark) { mq_hunk_off = mark; }

/* Cache: alias models build in the Hunk then copy to cache. We just hand back a
 * buffer and record the size so the test can compare the relocatable blob. */
static long mq_cache_size;
void *Cache_Alloc(cache_user_t *c, int size, char *name) {
    (void)name;
    mq_cache_size = size;
    c->data = malloc((size_t)size);
    return c->data;
}
long mq_cache_last_size(void) { return mq_cache_size; }

/* ---- brush-model (.bsp) deps ---- */
model_t *loadmodel;
byte *mod_base;

int Q_strncmp(char *s1, char *s2, int count) { return strncmp(s1, s2, (size_t)count); }

/* r_notexture_mip: the engine's checkerboard fallback. Both the C reference and
 * the Rust port reference this same pointer, so the value stored into the model
 * matches; its contents are irrelevant to the loader. */
static texture_t mq_notexture;
texture_t *r_notexture_mip = &mq_notexture;

void R_InitSky(texture_t *mt) { (void)mt; /* renderer-side; no model output */ }

/* Mod_FindName: only reached for multi-submodel maps. Minimal pool so those can
 * be exercised; single-submodel .bsp never call it. */
#define MQ_MAXMODELS 512
static model_t mq_modpool[MQ_MAXMODELS];
static int mq_modcount;
model_t *Mod_FindName(char *name) {
    int i;
    for (i = 0; i < mq_modcount; i++)
        if (!strcmp(mq_modpool[i].name, name))
            return &mq_modpool[i];
    strcpy(mq_modpool[mq_modcount].name, name);
    return &mq_modpool[mq_modcount++];
}
void mq_modpool_reset(void) { mq_modcount = 0; }

/* ---- QuakeC VM state (the pr_exec harness sets these up) ---- */
float *pr_globals;
dstatement_t *pr_statements;
dfunction_t *pr_functions;
globalvars_t *pr_global_struct;
dprograms_t *progs;
builtin_t *pr_builtins;
int pr_numbuiltins;
server_t sv;

/* D-HARNESS-1: un-stub PR_GetString. It used to return "" for everything,
 * which made EQ_S/NE_S vacuous (every string compared equal) and left
 * string-op semantics untested. This is the frozen C implementation
 * verbatim (src/core/pr_edict.c); the string-parity test points
 * pr_strings at a shared table. Note: negative offsets return "" here —
 * the Rust ENGINE build's ENGINE_STRINGS extension is a documented
 * deviation (pr_edict.rs:287), not exercised by this reference. */
char *pr_strings;
int   pr_stringssize;
char *pr_newstrings;
char *PR_GetString(int offset) {
  if (!pr_strings)
    return "<pr_strings NULL>";
  if (offset >= 0 && offset < pr_stringssize)
    return pr_strings + offset;
  else if (pr_newstrings && offset >= pr_stringssize) {
    if ((offset - pr_stringssize) > 0x1000000) /* 16MB sanity limit */
      return "<bad offset>";
    return pr_newstrings + (offset - pr_stringssize);
  }
  return "";
}
char *PR_GlobalString(int ofs) { (void)ofs; return ""; }
char *PR_GlobalStringNoContents(int ofs) { (void)ofs; return ""; }

/* ---- edict-arena state (the pr_edict_arena harness sets these up) ---- */
server_static_t svs;
int pr_edict_size;
/* ED_Free unlinks from the world bsp; the arena harness never links its edicts,
 * so this matches SV_UnlinkEdict's early-out (area.prev == NULL) path. */
void SV_UnlinkEdict(edict_t *ed) { (void)ed; }

void ED_Print(edict_t *ed) { (void)ed; }
void Host_Error(char *fmt, ...) { (void)fmt; abort(); }
/* (old PR_GetString/PR_GlobalString stubs removed by D-HARNESS-1 — the real
 * implementations live above, shared by the string-parity harness) */
