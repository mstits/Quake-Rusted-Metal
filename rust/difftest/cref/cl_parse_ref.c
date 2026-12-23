/*
 * Frozen reference copy of the client network-message parser for the
 * differential harness (D-HARNESS-5). Diff baseline for
 * rust/quakecore/src/clparse_pure.rs.
 *
 * Same discipline as sv_main_ref.c / sv_user_ref.c: the `cl`/`cls` client
 * state becomes an explicit clparse_state_t (an opaque handle for the
 * harness), and every impure edge becomes a capture record:
 *   - engine subsystem calls (S_/R_/Sbar_/CDAudio_/SCR_/Cbuf_/VID_/MQ_)
 *     append a one-byte tag plus their args to st->cap, little-endian —
 *     tag values are the registry at the top of clparse_pure.rs;
 *   - Host_Error/Host_EndGame/Sys_Error format the identical text into
 *     st->errbuf (vsnprintf per D-SHIM-1) and stop the parse (err_kind
 *     1/2/3), where the engine aborts the process;
 *   - Con_Printf appends CAP_PRINT plus the formatted bytes; Con_DPrintf is
 *     gated on the developer fixture like the engine's cvar (default 0 =
 *     silent, CAP_DPRINT);
 *   - MSG_* readers come from the real msg_ref.c, so the byte layout is
 *     identical by construction and what is under test is cl_parse's usage:
 *     the bit fields, the order, the clamps, the bounds and the state;
 *   - the precache tables hold fixture slot ids (-1 = not loaded) instead of
 *     pointers; Mod_ForName/S_PrecacheSound capture and return counters.
 * The bodies are otherwise the fork's C verbatim. The documented deviation
 * semantics (DEVIATIONS.md) are frozen here exactly as the engine port chose
 * them: D-CL-1/2/3/5/12/13/14/16/17 warn-and-skip so a hostile message
 * cannot desync the stream (1996 C Host_Error'd — a one-packet kill), and
 * D-CL-6/7/8/9/10 keep the vanilla in-range behavior with bounded copies.
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "quakedef.h"

/* ---- local message readers ----
   The pure side's state (clparse_state_t) owns the read cursor; this frozen
   copy reads net_message with its own file-scope cursor. Named CLP_* to keep
   the archive member msg_ref.o (and quakecore's engine MSG_* exports) out of
   the link — the same MSG_Read* symbols must not appear twice in one binary
   (D-HARNESS-5 locking decision). */

static int clp_readcount;
static qboolean clp_badread;

static void CLP_BeginReading(void) {
  clp_readcount = 0;
  clp_badread = false;
}

static int CLP_ReadChar(void) {
  int c;
  if (clp_readcount + 1 > net_message.cursize) {
    clp_badread = true;
    return -1;
  }
  c = (signed char)net_message.data[clp_readcount];
  clp_readcount++;
  return c;
}

static int CLP_ReadByte(void) {
  int c;
  if (clp_readcount + 1 > net_message.cursize) {
    clp_badread = true;
    return -1;
  }
  c = (unsigned char)net_message.data[clp_readcount];
  clp_readcount++;
  return c;
}

static int CLP_ReadShort(void) {
  int c;
  if (clp_readcount + 2 > net_message.cursize) {
    clp_badread = true;
    return -1;
  }
  c = (short)(net_message.data[clp_readcount] +
              (net_message.data[clp_readcount + 1] << 8));
  clp_readcount += 2;
  return c;
}

static int CLP_ReadLong(void) {
  int c;
  if (clp_readcount + 4 > net_message.cursize) {
    clp_badread = true;
    return -1;
  }
  c = net_message.data[clp_readcount] +
      (net_message.data[clp_readcount + 1] << 8) +
      (net_message.data[clp_readcount + 2] << 16) +
      (net_message.data[clp_readcount + 3] << 24);
  clp_readcount += 4;
  return c;
}

static float CLP_ReadFloat(void) {
  union {
    byte b[4];
    float f;
    int l;
  } dat;
  dat.b[0] = net_message.data[clp_readcount];
  dat.b[1] = net_message.data[clp_readcount + 1];
  dat.b[2] = net_message.data[clp_readcount + 2];
  dat.b[3] = net_message.data[clp_readcount + 3];
  clp_readcount += 4;
  dat.l = LittleLong(dat.l);
  return dat.f;
}

static char *CLP_ReadString(void) {
  static char string[2048];
  int l, c;
  l = 0;
  do {
    c = CLP_ReadChar();
    if (c == -1 || c == 0)
      break;
    string[l] = c;
    l++;
  } while (l < (int)sizeof(string) - 1);
  string[l] = 0;
  return string;
}

static float CLP_ReadCoord(void) { return CLP_ReadShort() * (1.0 / 8); }
static float CLP_ReadAngle(void) { return CLP_ReadChar() * (360.0 / 256); }

#ifndef DEFAULT_VIEWHEIGHT
#define DEFAULT_VIEWHEIGHT 22
#endif
#ifndef DEFAULT_SOUND_PACKET_VOLUME
#define DEFAULT_SOUND_PACKET_VOLUME 255
#endif
#ifndef DEFAULT_SOUND_PACKET_ATTENUATION
#define DEFAULT_SOUND_PACKET_ATTENUATION 1.0
#endif
#ifndef VID_GRADES
#define VID_GRADES 64
#endif
#ifndef TOP_RANGE
#define TOP_RANGE 16 // sorcerer top tone
#endif
#ifndef BOTTOM_RANGE
#define BOTTOM_RANGE 96 // sorcerer bottom tone
#endif
#ifndef MAX_SCOREBOARDNAME
#define MAX_SCOREBOARDNAME 32
#endif
#ifndef COLORMAP_BYTES
#define COLORMAP_BYTES 64 * 256
#endif

#define CLP_ERRBUF 160
#define CLP_CAPMAX (1 << 20)
#define SIGNONS 4
#define MAX_SCOREBOARD 16
#define MAX_CL_STATS 32
#define MAX_LIGHTSTYLES 64
#define MAX_MODELS 256
#define MAX_SOUNDS 256
#define MAX_QPATH 64
#define MAX_EDICTS 2048
#define MAX_STATIC_ENTITIES 1024
#define PROTOCOL_VERSION 15
#define STAT_HEALTH 0
#define STAT_WEAPON 2
#define STAT_AMMO 3
#define STAT_ARMOR 4
#define STAT_WEAPONFRAME 5
#define STAT_SHELLS 6
#define STAT_ACTIVEWEAPON 10
#define STAT_SECRETS 13
#define STAT_MONSTERS 14
#define SVC_NOP_ID 1
#define SVC_DISCONNECT_ID 2
#define SVC_UPDATESTAT_ID 3
#define SVC_VERSION_ID 4
#define SVC_SETVIEW_ID 5
#define SVC_SOUND_ID 6
#define SVC_TIME_ID 7
#define SVC_PRINT_ID 8
#define SVC_STUFFTEXT_ID 9
#define SVC_SETANGLE_ID 10
#define SVC_SERVERINFO_ID 11
#define SVC_LIGHTSTYLE_ID 12
#define SVC_UPDATENAME_ID 13
#define SVC_UPDATEFRAGS_ID 14
#define SVC_CLIENTDATA_ID 15
#define SVC_STOPSOUND_ID 16
#define SVC_UPDATECOLORS_ID 17
#define SVC_PARTICLE_ID 18
#define SVC_DAMAGE_ID 19
#define SVC_SPAWNSTATIC_ID 20
#define SVC_SPAWNBASELINE_ID 22
#define SVC_TEMP_ENTITY_ID 23
#define SVC_SETPAUSE_ID 24
#define SVC_SIGNONNUM_ID 25
#define SVC_CENTERPRINT_ID 26
#define SVC_KILLEDMONSTER_ID 27
#define SVC_FOUNDSECRET_ID 28
#define SVC_SPAWNSTATICSOUND_ID 29
#define SVC_INTERMISSION_ID 30
#define SVC_FINALE_ID 31
#define SVC_CDTRACK_ID 32
#define SVC_SELLSCREEN_ID 33
#define SVC_CUTSCENE_ID 34
#define SRC_COMMAND_ID 1
#define SU_VIEWHEIGHT (1 << 0)
#define SU_IDEALPITCH (1 << 1)
#define SU_PUNCH1 (1 << 2)
#define SU_VELOCITY1 (1 << 5)
#define SU_ONGROUND (1 << 10)
#define SU_INWATER (1 << 11)
#define SU_WEAPONFRAME (1 << 12)
#define SU_ARMOR (1 << 13)
#define SU_WEAPON (1 << 14)
#define U_MOREBITS (1 << 0)
#define U_ORIGIN1 (1 << 1)
#define U_ORIGIN2 (1 << 2)
#define U_ORIGIN3 (1 << 3)
#define U_ANGLE2 (1 << 4)
#define U_NOLERP (1 << 5)
#define U_FRAME (1 << 6)
#define U_ANGLE1 (1 << 8)
#define U_ANGLE3 (1 << 9)
#define U_MODEL (1 << 10)
#define U_COLORMAP (1 << 11)
#define U_SKIN (1 << 12)
#define U_EFFECTS (1 << 13)
#define U_LONGENTITY (1 << 14)
#define ST_RAND 1

/* capture tags — identical values to the registry in clparse_pure.rs */
#define CAP_S_STARTSOUND 1
#define CAP_S_STOPSOUND 2
#define CAP_S_STATICSOUND 3
#define CAP_S_TOUCHSOUND 4
#define CAP_S_BEGINPREC 5
#define CAP_S_ENDPREC 6
#define CAP_S_PRECACHE 7
#define CAP_MOD_TOUCH 8
#define CAP_MOD_FORNAME 9
#define CAP_R_NEWMAP 10
#define CAP_R_ADDEFRAG 11
#define CAP_R_PARTICLE 12
#define CAP_PRINT 13
#define CAP_DPRINT 14
#define CAP_CENTERPRINT 15
#define CAP_STUFFTEXT 16
#define CAP_CMDEXEC 17
#define CAP_SBAR_CHANGED 18
#define CAP_CD_PLAY 19
#define CAP_CD_PAUSE 20
#define CAP_CD_RESUME 21
#define CAP_VID_PAUSE 22
#define CAP_SIGNONREPLY 23
#define CAP_DMG_HAPTIC 24
#define CAP_WEAPON_HAPTIC 25
#define CAP_MQ_OCC 26
#define CAP_MQ_INTERMISSION 27
#define CAP_HUNK_ALLOC 28
#define CAP_HUNK_CHECK 29
#define CAP_TENT 30
#define CAP_CLEARSTATE 31

/* error kinds (err_kind field) */
#define ERR_NONE 0
#define ERR_HOST_ERROR 1
#define ERR_ENDGAME 2
#define ERR_SYS_ERROR 3

typedef struct {
  int forcelink;
  float baseline_origin[3];
  float baseline_angles[3];
  int baseline_modelindex;
  int baseline_frame;
  int baseline_colormap;
  int baseline_skin;
  int baseline_effects;
  double msgtime;
  float msg_origins[2][3];
  float origin[3];
  float msg_angles[2][3];
  float angles[3];
  int model;
  int frame;
  float syncbase;
  int colormap;
  int effects;
  int skinnum;
} clp_ent_t;

typedef struct {
  char name[MAX_SCOREBOARDNAME];
  float entertime; /* engine scoreboard_t field; unused by the harness but
                      keeps sizeof == SCOREBOARD_SIZE == 16428 */
  int frags;
  int colors;
  byte translations[VID_GRADES * 256];
} clp_score_t;

typedef struct {
  /* cl (client_state_t subset) */
  int maxclients;
  int gametype;
  char levelname[40];
  clp_score_t scores[MAX_SCOREBOARD];
  int stats[MAX_CL_STATS];
  int items;
  float item_gettime[32];
  float faceanimtime;
  int cshift_percent;
  int cshift_dest[3];
  double mtime[2];
  double time;
  int paused;
  int onground;
  int inwater;
  int viewentity;
  float viewangles[3];
  float viewheight;
  float idealpitch;
  float punchangle[3];
  float mvelocity[2][3];
  int cdtrack;
  int looptrack;
  int intermission;
  int completed_time;
  int worldmodel; /* -1 = NULL */
  int num_statics;
  int num_entities;
  clp_ent_t ents[MAX_EDICTS];
  clp_ent_t statics[MAX_STATIC_ENTITIES];
  char ls_map[MAX_LIGHTSTYLES][64];
  int ls_len[MAX_LIGHTSTYLES];
  byte vid_colormap[COLORMAP_BYTES];
  int recalc_refdef;

  /* cls (client_static_t subset) */
  int signon;
  int demoplayback;
  int demorecording;
  int forcetrack;

  /* precache tables (fixture slot ids, not pointers) */
  int model_used[MAX_MODELS];
  int model_syn[MAX_MODELS];
  char model_names[MAX_MODELS][MAX_QPATH];
  int sound_used[MAX_SOUNDS];
  char sound_names[MAX_SOUNDS][MAX_QPATH];
  int mod_calls;
  int sfx_calls;
  int model_count;
  int sound_count;

  /* misc globals */
  int standard_quake;
  float cl_shownet;
  int noclip_anglehack;
  int sv_active;
  int developer;
  float v_kickroll;
  float v_kickpitch;
  float v_kicktime;
  float v_dmg_roll;
  float v_dmg_pitch;
  float v_dmg_time;
  int bitcounts[16];

  /* capture + error surface */
  byte cap[CLP_CAPMAX];
  int cap_len;
  char errbuf[CLP_ERRBUF];
  int err_kind;
  int err_len;
  int stopped;

  /* deterministic rand shim + fixtures */
  unsigned int rng;
  int fail_model_at;
  double lastmsg;
} clparse_state_t;

static const char *svc_strings[35] = {
    "svc_bad",          "svc_nop",        "svc_disconnect",
    "svc_updatestat",   "svc_version",    "svc_setview",
    "svc_sound",        "svc_time",       "svc_print",
    "svc_stufftext",    "svc_setangle",   "svc_serverinfo",
    "svc_lightstyle",   "svc_updatename", "svc_updatefrags",
    "svc_clientdata",   "svc_stopsound",  "svc_updatecolors",
    "svc_particle",     "svc_damage",     "svc_spawnstatic",
    "OBSOLETE svc_spawnbinary",           "svc_spawnbaseline",
    "svc_temp_entity",  "svc_setpause",   "svc_signonnum",
    "svc_centerprint",  "svc_killedmonster", "svc_foundsecret",
    "svc_spawnstaticsound",               "svc_intermission",
    "svc_finale",       "svc_cdtrack",    "svc_sellscreen",
    "svc_cutscene",
};

/* ---- capture helpers (little-endian, mirroring clparse_pure.rs) ---- */

static void clp_cap1(clparse_state_t *st, byte v) {
  if (st->cap_len < CLP_CAPMAX)
    st->cap[st->cap_len++] = v;
}

static void clp_cap_i32(clparse_state_t *st, int v) {
  clp_cap1(st, (byte)(v & 0xff));
  clp_cap1(st, (byte)((v >> 8) & 0xff));
  clp_cap1(st, (byte)((v >> 16) & 0xff));
  clp_cap1(st, (byte)((v >> 24) & 0xff));
}

static void clp_cap_f32(clparse_state_t *st, float f) {
  int bits;
  memcpy(&bits, &f, 4);
  clp_cap_i32(st, bits);
}

static void clp_cap_str(clparse_state_t *st, const char *s) {
  int n = (int)strlen(s);
  clp_cap_i32(st, n);
  while (n--) {
    clp_cap1(st, (byte)*s);
    s++;
  }
}

static void clp_record(clparse_state_t *st, int tag) { clp_cap1(st, (byte)tag); }

static void clp_cap_bytes_text(clparse_state_t *st, const char *b, int n);

/* Con_Printf capture: tag + text bytes. The pure side pre-formats with
   format!(); the C uses printf — byte-identical for the %i/%u/%s/%3i/%c
   sites in this file. */
static void clp_printf(clparse_state_t *st, const char *fmt, ...) {
  char text[1024];
  va_list ap;
  int n;
  va_start(ap, fmt);
  n = vsnprintf(text, sizeof(text), fmt, ap);
  va_end(ap);
  if (n < 0)
    n = 0;
  if (n > (int)sizeof(text) - 1)
    n = (int)sizeof(text) - 1;
  clp_record(st, CAP_PRINT);
  clp_cap_bytes_text(st, text, n);
}

static void clp_cap_bytes_text(clparse_state_t *st, const char *b, int n) {
  clp_cap_i32(st, n);
  while (n--) {
    clp_cap1(st, (byte)*b);
    b++;
  }
}

static void clp_c_dprintf(clparse_state_t *st, const char *text) {
  if (st->developer == 0)
    return;
  clp_record(st, CAP_DPRINT);
  clp_cap_str(st, text);
}

/* Host_Error/Host_EndGame/Sys_Error in the engine abort; the harness copy
   formats the identical text into errbuf and stops the parse. */
static void clp_copy_err(clparse_state_t *st, int kind, const char *text) {
  int n = (int)strlen(text);
  if (st->err_kind)
    return; /* first error wins (matches the engine's abort) */
  if (n > CLP_ERRBUF - 1)
    n = CLP_ERRBUF - 1;
  memcpy(st->errbuf, text, (size_t)n);
  st->errbuf[n] = 0;
  st->err_kind = kind;
  st->err_len = n;
  st->stopped = 1;
}

/* ---- deterministic rand shim (xorshift32, shared with the pure side) ---- */

static int clp_rand(clparse_state_t *st) {
  unsigned int x = st->rng;
  x ^= x << 13;
  x ^= x >> 17;
  x ^= x << 5;
  st->rng = x;
  return (int)x;
}

/* ---- engine-service stubs (capture-only) ---- */

static int clp_mod_for_name(clparse_state_t *st, const char *name, int slot) {
  int n = st->mod_calls;
  clp_record(st, CAP_MOD_FORNAME);
  clp_cap_str(st, name);
  if (slot >= 0 && slot == st->fail_model_at) {
    clp_cap_i32(st, -1);
    return -1;
  }
  clp_cap_i32(st, n);
  st->mod_calls++;
  return n;
}

static void clp_mod_touch_model(clparse_state_t *st, const char *name) {
  clp_record(st, CAP_MOD_TOUCH);
  clp_cap_str(st, name);
}

static int clp_s_precache_sound(clparse_state_t *st, const char *name) {
  int n = st->sfx_calls;
  clp_record(st, CAP_S_PRECACHE);
  clp_cap_str(st, name);
  clp_cap_i32(st, n);
  st->sfx_calls++;
  return n;
}

static void clp_s_touch_sound(clparse_state_t *st, const char *name) {
  clp_record(st, CAP_S_TOUCHSOUND);
  clp_cap_str(st, name);
}

static void clp_s_start_sound(clparse_state_t *st, int ent, int ch, int sfx_idx,
                              const float *pos, float vol, float atten) {
  clp_record(st, CAP_S_STARTSOUND);
  clp_cap_i32(st, ent);
  clp_cap_i32(st, ch);
  clp_cap_i32(st, sfx_idx);
  clp_cap_f32(st, pos[0]);
  clp_cap_f32(st, pos[1]);
  clp_cap_f32(st, pos[2]);
  clp_cap_f32(st, vol);
  clp_cap_f32(st, atten);
}

static void clp_s_stop_sound(clparse_state_t *st, int ent, int ch) {
  clp_record(st, CAP_S_STOPSOUND);
  clp_cap_i32(st, ent);
  clp_cap_i32(st, ch);
}

static void clp_s_static_sound(clparse_state_t *st, int sfx_idx,
                               const float *org, int vol, int atten) {
  clp_record(st, CAP_S_STATICSOUND);
  clp_cap_i32(st, sfx_idx);
  clp_cap_f32(st, org[0]);
  clp_cap_f32(st, org[1]);
  clp_cap_f32(st, org[2]);
  clp_cap_i32(st, vol);
  clp_cap_i32(st, atten);
}

static void clp_sbar_changed(clparse_state_t *st) {
  clp_record(st, CAP_SBAR_CHANGED);
}

static void clp_cdaudio_play(clparse_state_t *st, int track, int looping) {
  clp_record(st, CAP_CD_PLAY);
  clp_cap_i32(st, track);
  clp_cap_i32(st, looping);
}

static void clp_cdaudio_pause(clparse_state_t *st) { clp_record(st, CAP_CD_PAUSE); }

static void clp_cdaudio_resume(clparse_state_t *st) { clp_record(st, CAP_CD_RESUME); }

static void clp_vid_handle_pause(clparse_state_t *st, int pause) {
  clp_record(st, CAP_VID_PAUSE);
  clp_cap_i32(st, pause);
}

static void clp_signon_reply(clparse_state_t *st) {
  clp_record(st, CAP_SIGNONREPLY);
  clp_cap_i32(st, st->signon);
}

static void clp_cmd_exec(clparse_state_t *st, const char *text, int src) {
  clp_record(st, CAP_CMDEXEC);
  clp_cap_str(st, text);
  clp_cap_i32(st, src);
}

static void clp_in_play_weapon_haptic(clparse_state_t *st, int weapon) {
  clp_record(st, CAP_WEAPON_HAPTIC);
  clp_cap_i32(st, weapon);
}

static void clp_in_play_damage_haptic(clparse_state_t *st, float count) {
  clp_record(st, CAP_DMG_HAPTIC);
  clp_cap_f32(st, count);
}

static void clp_mq_on_intermission(clparse_state_t *st, const char *name,
                                   float completed_time) {
  clp_record(st, CAP_MQ_INTERMISSION);
  clp_cap_str(st, name);
  clp_cap_f32(st, completed_time);
}

static void clp_mq_phase_occlusion(clparse_state_t *st) {
  clp_record(st, CAP_MQ_OCC);
}

static void clp_r_newmap(clparse_state_t *st) { clp_record(st, CAP_R_NEWMAP); }

static void clp_hunk_check(clparse_state_t *st) { clp_record(st, CAP_HUNK_CHECK); }

static void clp_r_add_efrag(clparse_state_t *st, int slot) {
  clp_record(st, CAP_R_ADDEFRAG);
  clp_cap_i32(st, slot);
}

/* Q_strncpy from the engine: copies up to n-1 bytes and NUL-pads the rest. */
static void clp_q_strncpy(char *dest, const char *src, int n) {
  int i;
  for (i = 0; i < n; i++) {
    if (!src[i]) {
      memset(&dest[i], 0, (size_t)(n - i));
      return;
    }
    dest[i] = src[i];
  }
}

/* ---- CL_NewTranslation (fork's client.h layout) ---- */

static void cl_new_translation(clparse_state_t *st, int entnum) {
  int i, j;
  byte *dest, *source;
  int top, bottom;

  if (entnum < 0 || entnum >= st->maxclients) {
    /* the guard cl_parse.c relies on; the caller checks too */
    return;
  }

  dest = st->scores[entnum].translations;
  source = st->vid_colormap;
  /* vanilla starts with a FULL 16KB copy of the colormap into the
     translations, then remaps the top/bottom ranges on top of it. */
  memcpy(dest, st->vid_colormap, sizeof(st->scores[entnum].translations));
  top = st->scores[entnum].colors & 0xf0;
  bottom = (st->scores[entnum].colors & 15) << 4;

  for (i = 0; i < VID_GRADES; i++, dest += 256, source += 256) {
    if (top < 128) { /* the artists made some backwards ranges. sigh. */
      memcpy(dest + TOP_RANGE, source + top, 16);
    } else {
      for (j = 0; j < 16; j++)
        dest[TOP_RANGE + j] = source[top + 15 - j];
    }

    if (bottom < 128)
      memcpy(dest + BOTTOM_RANGE, source + bottom, 16);
    else
      for (j = 0; j < 16; j++)
        dest[BOTTOM_RANGE + j] = source[bottom + 15 - j];
  }
}

/* ---- CL_EntityNum (deviation semantics D-CL-12) ---- */

static int cl_entity_num(clparse_state_t *st, int num) {
  if (num >= st->num_entities) {
    if (num >= MAX_EDICTS) {
      /* D-CL-12: 1996 C Host_Error'd (one-packet kill); warn and parse into
         the scratch entity (-1) so the message stream stays in sync. */
      clp_printf(st, "CL_EntityNum: %i is an invalid number\n", num);
      return -1;
    }
    while (st->num_entities <= num) {
      st->ents[st->num_entities].colormap = 0; /* = vid.colormap */
      st->num_entities++;
    }
  }
  return num;
}

/* ---- CL_ParseStartSoundPacket ---- */

static void cl_parse_start_sound_packet(clparse_state_t *st) {
  float pos[3];
  int channel, ent, sound_num, volume, field_mask, i;
  float attenuation;
  int sfx_idx;

  field_mask = CLP_ReadByte();

  if (field_mask & SND_VOLUME)
    volume = CLP_ReadByte();
  else
    volume = DEFAULT_SOUND_PACKET_VOLUME;

  if (field_mask & SND_ATTENUATION)
    attenuation = (float)(CLP_ReadByte() / 64.0);
  else
    attenuation = DEFAULT_SOUND_PACKET_ATTENUATION;

  channel = CLP_ReadShort();
  sound_num = CLP_ReadByte();

  ent = channel >> 3;
  channel &= 7;

  if (ent > MAX_EDICTS) {
    /* D-CL-13: 1996 C Host_Error'd (one-packet kill); all fields are
       consumed by now, so warn and keep the stream in sync. */
    clp_printf(st, "CL_ParseStartSoundPacket: ent = %i\n", ent);
    return;
  }

  for (i = 0; i < 3; i++)
    pos[i] = CLP_ReadCoord();

  /* sound_num is -1 on badread (C over-read sound_precache[-1], UB): the
     harness treats it as a null sfx. */
  sfx_idx = (sound_num >= 0 && sound_num < MAX_SOUNDS) ? st->sound_used[sound_num] : -1;

  clp_s_start_sound(st, ent, channel, sfx_idx, pos,
                    (float)(volume / 255.0), attenuation);
}

/* ---- CL_KeepaliveMessage (unreachable with sv.active; verbatim shape) ---- */

static void cl_keepalive_message(clparse_state_t *st) {
  if (st->sv_active)
    return; /* no need if server is local */
  if (st->demoplayback)
    return;
  /* The harness always runs with sv.active set; the network loop below is
     unreachable. (Transcribed for completeness; Sys_FloatTime side effect
     lives in st->lastmsg.) */
  st->lastmsg = st->lastmsg;
}

/* ---- CL_ClearState (mirrors clparse_pure.rs cl_clear_state exactly) ---- */

static void cl_clear_state(clparse_state_t *st) {
  int i;

  clp_record(st, CAP_CLEARSTATE);

  st->maxclients = 0;
  st->gametype = 0;
  memset(st->levelname, 0, sizeof(st->levelname));
  memset(st->scores, 0, sizeof(st->scores));
  memset(st->stats, 0, sizeof(st->stats));
  st->items = 0;
  memset(st->item_gettime, 0, sizeof(st->item_gettime));
  st->faceanimtime = 0.0f;
  st->cshift_percent = 0;
  st->cshift_dest[0] = 0;
  st->cshift_dest[1] = 0;
  st->cshift_dest[2] = 0;
  st->mtime[0] = 0.0;
  st->mtime[1] = 0.0;
  /* cl.time persists (host clock — never reset by CL_ClearState) */
  st->paused = 0;
  st->onground = 0;
  st->inwater = 0;
  st->viewentity = 0;
  st->viewangles[0] = st->viewangles[1] = st->viewangles[2] = 0.0f;
  st->viewheight = 0.0f;
  st->idealpitch = 0.0f;
  st->punchangle[0] = st->punchangle[1] = st->punchangle[2] = 0.0f;
  memset(st->mvelocity, 0, sizeof(st->mvelocity));
  st->cdtrack = 0;
  st->looptrack = 0;
  st->intermission = 0;
  st->completed_time = 0;
  st->worldmodel = -1;
  st->num_statics = 0;
  st->num_entities = 0;
  for (i = 0; i < MAX_EDICTS; i++) {
    memset(&st->ents[i], 0, sizeof(st->ents[i]));
    st->ents[i].model = -1;
  }
  for (i = 0; i < MAX_STATIC_ENTITIES; i++) {
    memset(&st->statics[i], 0, sizeof(st->statics[i]));
    st->statics[i].model = -1;
  }
  memset(st->ls_map, 0, sizeof(st->ls_map));
  memset(st->ls_len, 0, sizeof(st->ls_len));
  memset(st->model_used, -1, sizeof(st->model_used));
  memset(st->sound_used, -1, sizeof(st->sound_used));
  st->mod_calls = 0;
  st->sfx_calls = 0;
  st->model_count = 0;
  st->sound_count = 0;
  st->noclip_anglehack = 0;
}

/* ---- CL_ParseServerInfo ---- */

static void cl_parse_server_info(clparse_state_t *st) {
  char *str;
  int i, j;
  int nummodels, numsounds;
  char model_precache[MAX_MODELS][MAX_QPATH];
  char sound_precache[MAX_SOUNDS][MAX_QPATH];

  clp_c_dprintf(st, "Serverinfo packet received.\n");
  cl_clear_state(st);

  /* parse protocol version number */
  i = CLP_ReadLong();
  if (i != PROTOCOL_VERSION) {
    clp_printf(st, "Server returned version %i, not %i", i, PROTOCOL_VERSION);
    return;
  }

  /* parse maxclients */
  st->maxclients = CLP_ReadByte();
  if (st->maxclients < 1 || st->maxclients > MAX_SCOREBOARD) {
    clp_printf(st, "Bad maxclients (%u) from server\n", st->maxclients);
    return;
  }
  /* cl.scores = Hunk_AllocName(maxclients * sizeof(scoreboard_t), "scores") */
  clp_record(st, CAP_HUNK_ALLOC);
  clp_cap_i32(st, st->maxclients * (int)sizeof(clp_score_t));
  clp_cap_str(st, "scores");

  /* parse gametype */
  st->gametype = CLP_ReadByte();

  /* parse signon message */
  str = CLP_ReadString();
  strncpy(st->levelname, str, sizeof(st->levelname) - 1);
  st->levelname[sizeof(st->levelname) - 1] = 0;

  /* seperate the printfs so the server message can have a color */
  clp_printf(st, "\n\n\35");
  clp_printf(st,
             "\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36"
             "\36\36\36\36\36\36\36\36\36\36\36\36\36\36\36\37\n");
  clp_printf(st, "\n\n");
  clp_printf(st, "%c%s\n", 2, str);

  /* first we go through and touch all of the precache data that still
     happens to be in the cache, so precaching something else doesn't
     needlessly purge it */

  /* precache models */
  memset(st->model_used, -1, sizeof(st->model_used));
  memset(st->model_names, 0, sizeof(st->model_names));
  memset(model_precache, 0, sizeof(model_precache));
  for (nummodels = 1;; nummodels++) {
    str = CLP_ReadString();
    if (!str[0])
      break;
    if (nummodels == MAX_MODELS) {
      clp_printf(st, "Server sent too many model precaches\n");
      return;
    }
    /* D-CL-9: 1996 C strcpy'd attacker strings into 64-byte slots; Q_strncpy
       writes at most MAX_QPATH bytes. */
    clp_q_strncpy(model_precache[nummodels], str, MAX_QPATH - 1);
    clp_mod_touch_model(st, str);
  }
  st->model_count = nummodels;

  /* precache sounds */
  memset(st->sound_used, -1, sizeof(st->sound_used));
  memset(st->sound_names, 0, sizeof(st->sound_names));
  memset(sound_precache, 0, sizeof(sound_precache));
  for (numsounds = 1;; numsounds++) {
    str = CLP_ReadString();
    if (!str[0])
      break;
    if (numsounds == MAX_SOUNDS) {
      clp_printf(st, "Server sent too many sound precaches\n");
      return;
    }
    clp_q_strncpy(sound_precache[numsounds], str, MAX_QPATH - 1);
    clp_s_touch_sound(st, str);
  }
  st->sound_count = numsounds;

  /* now we try to load everything else until a cache allocation fails */

  for (i = 1; i < nummodels; i++) {
    st->model_used[i] = clp_mod_for_name(st, model_precache[i], i);
    if (st->model_used[i] < 0) {
      clp_printf(st, "Model %s not found\n", model_precache[i]);
      return;
    }
    cl_keepalive_message(st);
  }

  clp_record(st, CAP_S_BEGINPREC);
  for (i = 1; i < numsounds; i++) {
    st->sound_used[i] = clp_s_precache_sound(st, sound_precache[i]);
    cl_keepalive_message(st);
  }
  clp_record(st, CAP_S_ENDPREC);

  /* local state */
  st->worldmodel = st->model_used[1];
  st->ents[0].model = st->model_used[1];

  clp_r_newmap(st);

  /* Metal Quake: rebuild PHASE occlusion geometry for the new map */
  clp_mq_phase_occlusion(st);

  clp_hunk_check(st);

  st->noclip_anglehack = 0; /* noclip is turned off at start */
}

/* ---- CL_ParseUpdate ---- */

static void cl_parse_update(clparse_state_t *st, int bits_in) {
  int bits = bits_in;
  int i, num, ent_i, is_scratch;
  double forcelink_prev;
  qboolean forcelink;
  int modnum, model_used_idx, prev_model, frame, colormap, skinnum, effects;
  float o0[3], a0[3];
  const float *mo0, *ma0;
  clp_ent_t *ent;

  if (st->signon == SIGNONS - 1) {
    /* first update is the final signon stage */
    st->signon = SIGNONS;
    clp_signon_reply(st);
  }

  if (bits & U_MOREBITS) {
    i = CLP_ReadByte();
    bits |= i << 8;
  }

  if (bits & U_LONGENTITY)
    num = CLP_ReadShort();
  else
    num = CLP_ReadByte();

  ent_i = cl_entity_num(st, num);

  for (i = 0; i < 16; i++)
    if (bits & (1 << i))
      st->bitcounts[i]++;

  /* D-CL-12: out-of-range numbers parse into the scratch entity (-1) so the
     message stream stays in sync; in-range indices behave exactly as
     vanilla. */
  is_scratch = ent_i < 0;

  forcelink_prev = is_scratch ? 0.0 : st->ents[ent_i].msgtime;
  forcelink = forcelink_prev != st->mtime[1];
  if (!is_scratch)
    st->ents[ent_i].msgtime = st->mtime[0];

  if (bits & U_MODEL) {
    modnum = CLP_ReadByte();
    if (modnum >= MAX_MODELS) {
      /* D-CL-14: 1996 C Host_Error'd "CL_ParseModel: bad modnum" (no \n;
         badread -1 or a hostile value); fall back to the null-model path. */
      clp_printf(st, "CL_ParseModel: bad modnum %i\n", modnum);
      modnum = -1;
    }
  } else if (is_scratch) {
    modnum = 0; /* scratch baseline is zeroed */
  } else {
    modnum = st->ents[ent_i].baseline_modelindex;
  }

  /* modnum is -1 when the message ran out (badread): C read the word before
     model_precache (benign over-read) and the loop top Host_Errors right
     after this update returns. Treat it as a null model. */
  model_used_idx =
      (modnum >= 0 && modnum < MAX_MODELS) ? st->model_used[modnum] : -1;
  prev_model = is_scratch ? -1 : st->ents[ent_i].model;
  if (model_used_idx != prev_model) {
    if (!is_scratch)
      st->ents[ent_i].model = model_used_idx;
    if (model_used_idx >= 0) {
      if (st->model_syn[model_used_idx] == ST_RAND) {
        float syncbase = (clp_rand(st) & 0x7fff) / (float)0x7fff;
        if (!is_scratch)
          st->ents[ent_i].syncbase = syncbase;
      } else if (!is_scratch) {
        st->ents[ent_i].syncbase = 0.0f;
      }
    } else {
      forcelink = true; /* make null model players work */
    }
  }

  if (bits & U_FRAME)
    frame = CLP_ReadByte();
  else if (is_scratch)
    frame = 0;
  else
    frame = st->ents[ent_i].baseline_frame;

  if (bits & U_COLORMAP)
    i = CLP_ReadByte();
  else if (is_scratch)
    i = 0;
  else
    i = st->ents[ent_i].baseline_colormap;
  if (i == 0 || i > st->maxclients) {
    /* D-CL-2: 1996 C Sys_Error'd on i > cl.maxclients (one-packet kill);
       fall back to the default colormap. i == 0 behaves exactly as before. */
    colormap = 0; /* vid.colormap */
  } else {
    colormap = i; /* scores[i-1].translations */
  }

  if (bits & U_SKIN)
    skinnum = CLP_ReadByte();
  else if (is_scratch)
    skinnum = 0;
  else
    skinnum = st->ents[ent_i].baseline_skin;

  if (bits & U_EFFECTS)
    effects = CLP_ReadByte();
  else if (is_scratch)
    effects = 0;
  else
    effects = st->ents[ent_i].baseline_effects;

  /* scratch writes vanish; in-range writes mirror the entity */
  if (!is_scratch) {
    ent = &st->ents[ent_i];
    ent->frame = frame;
    ent->colormap = colormap;
    ent->skinnum = skinnum;
    ent->effects = effects;
  }

  /* shift the known values for interpolation */
  mo0 = is_scratch ? NULL : st->ents[ent_i].msg_origins[0];
  ma0 = is_scratch ? NULL : st->ents[ent_i].msg_angles[0];

  o0[0] = (bits & U_ORIGIN1)  ? CLP_ReadCoord()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_origin[0];
  o0[1] = (bits & U_ORIGIN2)  ? CLP_ReadCoord()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_origin[1];
  o0[2] = (bits & U_ORIGIN3)  ? CLP_ReadCoord()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_origin[2];
  a0[0] = (bits & U_ANGLE1)   ? CLP_ReadAngle()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_angles[0];
  a0[1] = (bits & U_ANGLE2)   ? CLP_ReadAngle()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_angles[1];
  a0[2] = (bits & U_ANGLE3)   ? CLP_ReadAngle()
          : is_scratch        ? 0.0f
                              : st->ents[ent_i].baseline_angles[2];

  if (bits & U_NOLERP)
    forcelink = true;

  if (is_scratch)
    return;

  ent = &st->ents[ent_i];
  ent->msg_origins[1][0] = mo0[0];
  ent->msg_origins[1][1] = mo0[1];
  ent->msg_origins[1][2] = mo0[2];
  ent->msg_angles[1][0] = ma0[0];
  ent->msg_angles[1][1] = ma0[1];
  ent->msg_angles[1][2] = ma0[2];
  ent->msg_origins[0][0] = o0[0];
  ent->msg_origins[0][1] = o0[1];
  ent->msg_origins[0][2] = o0[2];
  ent->msg_angles[0][0] = a0[0];
  ent->msg_angles[0][1] = a0[1];
  ent->msg_angles[0][2] = a0[2];

  if (forcelink) {
    /* didn't have an update last message */
    ent->msg_origins[1][0] = ent->msg_origins[0][0];
    ent->msg_origins[1][1] = ent->msg_origins[0][1];
    ent->msg_origins[1][2] = ent->msg_origins[0][2];
    ent->origin[0] = ent->msg_origins[0][0];
    ent->origin[1] = ent->msg_origins[0][1];
    ent->origin[2] = ent->msg_origins[0][2];
    ent->msg_angles[1][0] = ent->msg_angles[0][0];
    ent->msg_angles[1][1] = ent->msg_angles[0][1];
    ent->msg_angles[1][2] = ent->msg_angles[0][2];
    ent->angles[0] = ent->msg_angles[0][0];
    ent->angles[1] = ent->msg_angles[0][1];
    ent->angles[2] = ent->msg_angles[0][2];
    ent->forcelink = 1;
  }
}

/* ---- CL_ParseBaseline: reads the baseline fields from the message
   (5 bytes + 3 coord + 3 angle); the caller decides which entity receives
   them (SPAWNBASELINE -> ents[], SPAWNSTATIC -> statics[]), matching the
   1996 C out-param design. ---- */

static void cl_parse_baseline_fields(clparse_state_t *st, clp_ent_t *target) {
  int mi, fr, cm, sk, i;
  float origin[3], angles[3];

  mi = CLP_ReadByte();
  fr = CLP_ReadByte();
  cm = CLP_ReadByte();
  sk = CLP_ReadByte();
  for (i = 0; i < 3; i++) {
    origin[i] = CLP_ReadCoord();
    angles[i] = CLP_ReadAngle();
  }
  if (!target)
    return; /* scratch baseline (D-CL-12/15 path): parsed, discarded */

  target->baseline_modelindex = mi;
  target->baseline_frame = fr;
  target->baseline_colormap = cm;
  target->baseline_skin = sk;
  target->baseline_origin[0] = origin[0];
  target->baseline_origin[1] = origin[1];
  target->baseline_origin[2] = origin[2];
  target->baseline_angles[0] = angles[0];
  target->baseline_angles[1] = angles[1];
  target->baseline_angles[2] = angles[2];
}

/* ---- CL_ParseClientdata ---- */

static void cl_parse_clientdata(clparse_state_t *st, int bits) {
  int i, j, k;

  st->viewheight = (bits & SU_VIEWHEIGHT) ? (float)CLP_ReadChar()
                                          : DEFAULT_VIEWHEIGHT;
  st->idealpitch = (bits & SU_IDEALPITCH) ? (float)CLP_ReadChar() : 0.0f;

  st->mvelocity[1][0] = st->mvelocity[0][0];
  st->mvelocity[1][1] = st->mvelocity[0][1];
  st->mvelocity[1][2] = st->mvelocity[0][2];
  for (i = 0; i < 3; i++) {
    st->punchangle[i] = (bits & (SU_PUNCH1 << i)) ? (float)CLP_ReadChar() : 0.0f;
    st->mvelocity[0][i] =
        (bits & (SU_VELOCITY1 << i)) ? (float)(CLP_ReadChar() * 16) : 0.0f;
  }

  /* Metal Quake: per-weapon haptic on weapon fire (punchangle != 0) */
  if (st->punchangle[0] != 0.0f || st->punchangle[1] != 0.0f ||
      st->punchangle[2] != 0.0f) {
    clp_in_play_weapon_haptic(st, st->stats[STAT_ACTIVEWEAPON]);
  }

  /* [always sent] SU_ITEMS */
  i = CLP_ReadLong();

  if (st->items != i) {
    clp_sbar_changed(st);
    for (j = 0; j < 32; j++)
      if ((i & (1 << j)) && !(st->items & (1 << j)))
        st->item_gettime[j] = (float)st->time;
    st->items = i;
  }

  st->onground = (bits & SU_ONGROUND) != 0;
  st->inwater = (bits & SU_INWATER) != 0;

  st->stats[STAT_WEAPONFRAME] =
      (bits & SU_WEAPONFRAME) ? CLP_ReadByte() : 0;

  i = (bits & SU_ARMOR) ? CLP_ReadByte() : 0;
  if (st->stats[STAT_ARMOR] != i) {
    st->stats[STAT_ARMOR] = i;
    clp_sbar_changed(st);
  }

  i = (bits & SU_WEAPON) ? CLP_ReadByte() : 0;
  if (st->stats[STAT_WEAPON] != i) {
    st->stats[STAT_WEAPON] = i;
    clp_sbar_changed(st);
  }

  i = CLP_ReadShort();
  if (st->stats[STAT_HEALTH] != i) {
    st->stats[STAT_HEALTH] = i;
    clp_sbar_changed(st);
  }

  i = CLP_ReadByte();
  if (st->stats[STAT_AMMO] != i) {
    st->stats[STAT_AMMO] = i;
    clp_sbar_changed(st);
  }

  for (k = 0; k < 4; k++) {
    j = CLP_ReadByte();
    if (st->stats[STAT_SHELLS + k] != j) {
      st->stats[STAT_SHELLS + k] = j;
      clp_sbar_changed(st);
    }
  }

  i = CLP_ReadByte();

  if (st->standard_quake) {
    if (st->stats[STAT_ACTIVEWEAPON] != i) {
      st->stats[STAT_ACTIVEWEAPON] = i;
      clp_sbar_changed(st);
    }
  } else if (st->stats[STAT_ACTIVEWEAPON] != (1 << i)) {
    st->stats[STAT_ACTIVEWEAPON] = 1 << i;
    clp_sbar_changed(st);
  }
}

/* ---- CL_NewTranslation dispatch (svc_updatecolors) ----
   (cl_new_translation above) */

/* ---- CL_ParseStatic ---- */

static void cl_parse_static(clparse_state_t *st) {
  int i;

  i = st->num_statics;
  if (i >= MAX_STATIC_ENTITIES) {
    /* D-CL-15: 1996 C Host_Error'd "Too many static entities"; consume the
       baseline into the scratch and drop the static. */
    cl_parse_baseline_fields(st, NULL);
    return;
  }
  cl_parse_baseline_fields(st, &st->statics[i]);
  st->num_statics++;

  /* copy it to the current state */
  /* baseline_modelindex is -1 on badread (C benign over-read): null model */
  st->statics[i].model =
      (st->statics[i].baseline_modelindex >= 0 &&
       st->statics[i].baseline_modelindex < MAX_MODELS)
          ? st->model_used[st->statics[i].baseline_modelindex]
          : -1;
  st->statics[i].frame = st->statics[i].baseline_frame;
  st->statics[i].colormap = 0; /* vid.colormap */
  st->statics[i].skinnum = st->statics[i].baseline_skin;
  st->statics[i].effects = st->statics[i].baseline_effects;
  st->statics[i].origin[0] = st->statics[i].baseline_origin[0];
  st->statics[i].origin[1] = st->statics[i].baseline_origin[1];
  st->statics[i].origin[2] = st->statics[i].baseline_origin[2];
  st->statics[i].angles[0] = st->statics[i].baseline_angles[0];
  st->statics[i].angles[1] = st->statics[i].baseline_angles[1];
  st->statics[i].angles[2] = st->statics[i].baseline_angles[2];
  clp_r_add_efrag(st, i);
}

/* ---- CL_ParseStaticSound ---- */

static void cl_parse_static_sound(clparse_state_t *st) {
  float org[3];
  int sound_num, vol, atten, i, sfx_idx;

  for (i = 0; i < 3; i++)
    org[i] = CLP_ReadCoord();
  sound_num = CLP_ReadByte();
  vol = CLP_ReadByte();
  atten = CLP_ReadByte();

  /* sound_num is -1 on badread (C benign over-read): null sfx, ignored. */
  sfx_idx = (sound_num >= 0 && sound_num < MAX_SOUNDS) ? st->sound_used[sound_num] : -1;
  clp_s_static_sound(st, sfx_idx, org, vol, atten);
}

/* ---- V_ParseDamage (view.c, copied verbatim with edges captured) ---- */

static void v_parse_damage(clparse_state_t *st) {
  int i, armor, blood;
  float from[3], count;
  float dir[3], ent_origin[3], ent_angles[3];
  float forward[3], right[3], up[3];
  int ve;

  armor = CLP_ReadByte();
  blood = CLP_ReadByte();
  for (i = 0; i < 3; i++)
    from[i] = CLP_ReadCoord();

  /* count = blood*0.5 + armor*0.5 — the 0.5 literals are double in C, so
     the adds compute in double and round once into the float. */
  count = (float)((double)blood * 0.5 + (double)armor * 0.5);
  if (count < 10.0f)
    count = 10.0f;

  st->faceanimtime = (float)(st->time + 0.2); /* but sbar face into pain frame */

  st->cshift_percent += (int)(3.0f * count);
  if (st->cshift_percent < 0)
    st->cshift_percent = 0;
  if (st->cshift_percent > 150)
    st->cshift_percent = 150;

  if (armor > blood) {
    st->cshift_dest[0] = 200;
    st->cshift_dest[1] = 100;
    st->cshift_dest[2] = 100;
  } else if (armor) {
    st->cshift_dest[0] = 220;
    st->cshift_dest[1] = 50;
    st->cshift_dest[2] = 50;
  } else {
    st->cshift_dest[0] = 255;
    st->cshift_dest[1] = 0;
    st->cshift_dest[2] = 0;
  }

  /* calculate view angle kicks */
  ve = st->viewentity;
  if (ve < 0)
    ve = 0;
  if (ve > MAX_EDICTS - 1)
    ve = MAX_EDICTS - 1;
  ent_origin[0] = st->ents[ve].origin[0];
  ent_origin[1] = st->ents[ve].origin[1];
  ent_origin[2] = st->ents[ve].origin[2];
  ent_angles[0] = st->ents[ve].angles[0];
  ent_angles[1] = st->ents[ve].angles[1];
  ent_angles[2] = st->ents[ve].angles[2];

  dir[0] = from[0] - ent_origin[0];
  dir[1] = from[1] - ent_origin[1];
  dir[2] = from[2] - ent_origin[2];
  VectorNormalize(dir);

  AngleVectors(ent_angles, forward, right, up);

  st->v_dmg_roll = count * DotProduct(dir, right) * st->v_kickroll;
  st->v_dmg_pitch = count * DotProduct(dir, forward) * st->v_kickpitch;
  st->v_dmg_time = st->v_kicktime;

  /* Metal Quake: haptic feedback proportional to damage severity */
  clp_in_play_damage_haptic(st, count);
}

/* ---- R_ParseParticleEffect (r_part.c, copied verbatim, edges captured) ---- */

static void r_parse_particle_effect(clparse_state_t *st) {
  int i, msgcount, color, count;
  float org[3], dir[3];

  for (i = 0; i < 3; i++)
    org[i] = CLP_ReadCoord();
  for (i = 0; i < 3; i++)
    dir[i] = (float)(CLP_ReadChar() * (1.0 / 16));
  msgcount = CLP_ReadByte();
  color = CLP_ReadByte();

  count = (msgcount == 255) ? 1024 : msgcount;

  /* R_RunParticleEffect(org, dir, color, count) — the harness captures the
     exact args instead of spawning particles. */
  clp_record(st, CAP_R_PARTICLE);
  clp_cap_f32(st, org[0]);
  clp_cap_f32(st, org[1]);
  clp_cap_f32(st, org[2]);
  clp_cap_f32(st, dir[0]);
  clp_cap_f32(st, dir[1]);
  clp_cap_f32(st, dir[2]);
  clp_cap_i32(st, color);
  clp_cap_i32(st, count);
}

/* ---- CL_ParseServerMessage ---- */

static void clp_shownet_print(clparse_state_t *st, const char *name) {
  if (st->cl_shownet == 2.0f)
    /* vanilla SHOWNET prints msg_readcount-1; the local CLP_* readers move
       clp_readcount, not the stub global — print the local cursor. */
    clp_printf(st, "%3i:%s\n", clp_readcount - 1, name);
}

static void cl_parse_server_message(clparse_state_t *st) {
  int cmd, i, j, k;

  if (st->cl_shownet == 1.0f)
    clp_printf(st, "%i ", net_message.cursize);
  else if (st->cl_shownet == 2.0f)
    clp_printf(st, "------------------\n");

  st->onground = 0; /* unless the server says otherwise */

  CLP_BeginReading();

  for (;;) {
    /* The CLP_* local readers set clp_badread (not the global msg_badread
       from stubs.c) — checking the wrong flag made overruns invisible and
       let truncated messages end "cleanly" instead of Host_Error'ing. */
    if (clp_badread) {
      clp_copy_err(st, ERR_HOST_ERROR,
                   "CL_ParseServerMessage: Bad server message");
      return;
    }

    cmd = CLP_ReadByte();

    if (cmd == -1) {
      clp_shownet_print(st, "END OF MESSAGE");
      return; /* end of message */
    }

    /* fast update if the high bit is set */
    if (cmd & 128) {
      clp_shownet_print(st, "fast update");
      cl_parse_update(st, cmd & 127);
      if (st->stopped)
        return;
      continue;
    }

    /* C only evaluates svc_strings[cmd] inside the cl_shownet==2 guard, so
       an illegal cmd (35..127) never indexes the table on the normal path —
       it falls straight to the Host_Error default. Guard the index. */
    if (st->cl_shownet == 2.0f)
      clp_shownet_print(st, (cmd >= 0 && cmd < 35) ? svc_strings[cmd] : "svc_bad");

    switch (cmd) {
    default:
      clp_copy_err(st, ERR_HOST_ERROR,
                   "CL_ParseServerMessage: Illegible server message\n");
      return;

    case SVC_NOP_ID:
      break;

    case SVC_DISCONNECT_ID:
      /* vanilla has NO break after Host_EndGame — unreachable fallthrough
         into the next case; the harness stops the parse at the same
         logical point. */
      clp_copy_err(st, ERR_ENDGAME, "Server disconnected\n");
      return;

    case SVC_UPDATESTAT_ID:
      i = CLP_ReadByte();
      if (i < 0 || i >= MAX_CL_STATS) {
        /* D-CL-3: 1996 C Sys_Error'd (one-packet kill); consume the long
           and skip the stat so the stream stays aligned. */
        clp_printf(st, "svc_updatestat: %i is invalid\n", i);
        (void)CLP_ReadLong();
      } else
        st->stats[i] = CLP_ReadLong();
      break;

    case SVC_VERSION_ID:
      i = CLP_ReadLong();
      if (i != PROTOCOL_VERSION) {
        /* D-CL-16: 1996 C Host_Error'd (one-packet kill); the long is
           consumed, so warn and keep going. */
        clp_printf(st,
                   "CL_ParseServerMessage: Server is protocol %i instead of %i\n",
                   i, PROTOCOL_VERSION);
      }
      break;

    case SVC_SETVIEW_ID:
      i = CLP_ReadShort();
      /* D-CL-7: the C out-of-range setview is the deathmatch bug (leave
         viewentity alone, the worldmodel path keeps it honest); in-range
         behaves exactly as vanilla. */
      if (i >= 0 && i < MAX_EDICTS)
        st->viewentity = i;
      break;

    case SVC_SOUND_ID:
      cl_parse_start_sound_packet(st);
      break;

    case SVC_TIME_ID:
      st->mtime[1] = st->mtime[0];
      st->mtime[0] = CLP_ReadFloat();
      break;

    case SVC_PRINT_ID: {
      char *s = CLP_ReadString();
      clp_record(st, CAP_PRINT);
      clp_cap_str(st, s);
      break;
    }

    case SVC_STUFFTEXT_ID: {
      char *s = CLP_ReadString();
      clp_record(st, CAP_STUFFTEXT);
      clp_cap_str(st, s);
      break;
    }

    case SVC_SETANGLE_ID:
      for (i = 0; i < 3; i++)
        st->viewangles[i] = CLP_ReadAngle();
      break;

    case SVC_SERVERINFO_ID:
      cl_parse_server_info(st);
      st->recalc_refdef = 1; /* leave intermission full screen */
      break;

    case SVC_LIGHTSTYLE_ID:
      i = CLP_ReadByte();
      if (i >= MAX_LIGHTSTYLES) {
        /* D-CL-1: 1996 C Sys_Error'd (one-packet kill); consume the string
           and skip the style so the stream stays aligned. */
        clp_printf(st, "svc_lightstyle > MAX_LIGHTSTYLES\n");
        (void)CLP_ReadString();
      } else {
        char *s = CLP_ReadString();
        /* D-CL-8: 1996 C Q_strcpy'd into the 64-byte map slot (overflow +
           strlen walk); Q_strncpy writes at most 63 bytes + NUL. */
        clp_q_strncpy(st->ls_map[i], s, 63);
        st->ls_map[i][63] = 0;
        st->ls_len[i] = (int)strlen(st->ls_map[i]);
      }
      break;

    case SVC_UPDATENAME_ID:
      clp_sbar_changed(st);
      i = CLP_ReadByte();
      if (i >= st->maxclients) {
        /* D-CL-5: 1996 C Sys_Error'd (one-packet kill); consume the name
           and skip the slot to stay aligned. */
        clp_printf(st,
                   "CL_ParseServerMessage: svc_updatename > MAX_SCOREBOARD\n");
        (void)CLP_ReadString();
      } else {
        char *s = CLP_ReadString();
        /* D-CL-10: 1996 C strcpy'd into the 32-byte name; Q_strncpy 31. */
        clp_q_strncpy(st->scores[i].name, s, 31);
        st->scores[i].name[31] = 0;
      }
      break;

    case SVC_UPDATEFRAGS_ID:
      clp_sbar_changed(st);
      i = CLP_ReadByte();
      if (i >= st->maxclients) {
        /* D-CL-5: consume the value and skip. */
        clp_printf(st,
                   "CL_ParseServerMessage: svc_updatefrags > MAX_SCOREBOARD\n");
        (void)CLP_ReadShort();
      } else
        st->scores[i].frags = CLP_ReadShort();
      break;

    case SVC_CLIENTDATA_ID:
      i = CLP_ReadShort();
      cl_parse_clientdata(st, i);
      break;

    case SVC_STOPSOUND_ID:
      i = CLP_ReadShort();
      clp_s_stop_sound(st, i >> 3, i & 7);
      break;

    case SVC_UPDATECOLORS_ID:
      clp_sbar_changed(st);
      i = CLP_ReadByte();
      if (i >= st->maxclients) {
        /* D-CL-5: consume the value and skip. */
        clp_printf(st,
                   "CL_ParseServerMessage: svc_updatecolors > MAX_SCOREBOARD\n");
        (void)CLP_ReadByte();
      } else {
        st->scores[i].colors = CLP_ReadByte();
        cl_new_translation(st, i);
      }
      break;

    case SVC_PARTICLE_ID:
      r_parse_particle_effect(st);
      break;

    case SVC_DAMAGE_ID:
      v_parse_damage(st);
      break;

    case SVC_SPAWNSTATIC_ID:
      cl_parse_static(st);
      break;

    case SVC_SPAWNBASELINE_ID:
      i = CLP_ReadShort();
      j = cl_entity_num(st, i);
      cl_parse_baseline_fields(st, j >= 0 ? &st->ents[j] : NULL);
      break;

    case SVC_TEMP_ENTITY_ID:
      /* CL_ParseTEnt body is out of scope for v1: both sides capture the
         marker and skip the stream (fixtures avoid it). */
      clp_record(st, CAP_TENT);
      break;

    case SVC_SETPAUSE_ID:
      st->paused = CLP_ReadByte();
      if (st->paused) {
        clp_cdaudio_pause(st);
        clp_vid_handle_pause(st, 1);
      } else {
        clp_cdaudio_resume(st);
        clp_vid_handle_pause(st, 0);
      }
      break;

    case SVC_SIGNONNUM_ID:
      i = CLP_ReadByte();
      if (i <= st->signon) {
        /* D-CL-17: 1996 C Host_Error'd on a stale signon state (one-packet
           kill); warn and keep the stream in sync. */
        clp_printf(st, "CL_ParseServerMessage: signon %i when at %i\n", i,
                   st->signon);
      } else {
        st->signon = i;
        clp_signon_reply(st);
      }
      break;

    case SVC_CENTERPRINT_ID: {
      char *s = CLP_ReadString();
      clp_record(st, CAP_CENTERPRINT);
      clp_cap_str(st, s);
      break;
    }

    case SVC_KILLEDMONSTER_ID:
      st->stats[STAT_MONSTERS]++;
      break;

    case SVC_FOUNDSECRET_ID:
      st->stats[STAT_SECRETS]++;
      break;

    case SVC_SPAWNSTATICSOUND_ID:
      cl_parse_static_sound(st);
      break;

    case SVC_INTERMISSION_ID:
      st->intermission = 1;
      st->completed_time = (int)st->time;
      st->recalc_refdef = 1;
      /* worldmodel may be NULL before serverinfo: "" on both sides */
      clp_mq_on_intermission(st,
                             st->worldmodel >= 0 ? st->model_names[st->worldmodel] : "",
                             (float)st->completed_time);
      break;

    case SVC_FINALE_ID:
      st->intermission = 2;
      st->completed_time = (int)st->time;
      st->recalc_refdef = 1;
      {
        char *s = CLP_ReadString();
        clp_record(st, CAP_CENTERPRINT);
        clp_cap_str(st, s);
      }
      clp_mq_on_intermission(st,
                             st->worldmodel >= 0 ? st->model_names[st->worldmodel] : "",
                             (float)st->completed_time);
      break;

    case SVC_CDTRACK_ID:
      st->cdtrack = CLP_ReadByte();
      st->looptrack = CLP_ReadByte();
      /* if (cls.demoplayback || cls.demorecording) return */
      if ((st->demoplayback || st->demorecording) && st->forcetrack != -1)
        clp_cdaudio_play(st, st->forcetrack, 1);
      else
        clp_cdaudio_play(st, st->cdtrack, 1);
      break;

    case SVC_SELLSCREEN_ID:
      clp_cmd_exec(st, "help", SRC_COMMAND_ID);
      break;

    case SVC_CUTSCENE_ID:
      st->intermission = 3;
      st->completed_time = (int)st->time;
      st->recalc_refdef = 1;
      {
        char *s = CLP_ReadString();
        clp_record(st, CAP_CENTERPRINT);
        clp_cap_str(st, s);
      }
      break;
    }

    if (st->stopped)
      return;
  }
}

/* ---- harness API (opaque handle) ---- */

void *clp_new(unsigned int seed) {
  clparse_state_t *st = (clparse_state_t *)calloc(1, sizeof(clparse_state_t));
  if (!st)
    return NULL;
  st->rng = seed | 1u;
  st->fail_model_at = -1;
  st->worldmodel = -1;
  st->num_entities = 0;
  st->forcetrack = -1;
  memset(st->model_used, -1, sizeof(st->model_used));
  memset(st->sound_used, -1, sizeof(st->sound_used));
  /* vanilla CL_ClearState memsets cl_entities -> ent->model = NULL; in the
     index representation NULL model = -1 (the model_used sentinel), matching
     the pure's cl_clear_state. Needed so the null-model forcelink hack
     (frozen cl_parse.c:385 `if (model != ent->model)`) sees "no change" on a
     first update that resolves to a null model. */
  for (int i = 0; i < MAX_EDICTS; i++)
    st->ents[i].model = -1;
  for (int i = 0; i < MAX_STATIC_ENTITIES; i++)
    st->statics[i].model = -1;
  return st;
}

void clp_free(void *handle) { free(handle); }

static clparse_state_t *clp_cast(void *handle) {
  return (clparse_state_t *)handle;
}

static byte clp_msgbuf[8192];

void clp_set_msg(void *handle, const byte *data, int len) {
  if (len < 0)
    len = 0;
  if (len > (int)sizeof(clp_msgbuf))
    len = (int)sizeof(clp_msgbuf);
  /* msg_ref.c reads net_message (the shared sizebuf_t from stubs.c) */
  memcpy(clp_msgbuf, data, (size_t)len);
  net_message.data = clp_msgbuf;
  net_message.cursize = len;
  net_message.maxsize = (int)sizeof(clp_msgbuf);
}

void clp_set_shownet(void *handle, float v) { clp_cast(handle)->cl_shownet = v; }
void clp_set_signon(void *handle, int v) { clp_cast(handle)->signon = v; }
void clp_set_maxclients(void *handle, int v) { clp_cast(handle)->maxclients = v; }
void clp_set_standard_quake(void *handle, int v) { clp_cast(handle)->standard_quake = v; }
void clp_set_sv_active(void *handle, int v) { clp_cast(handle)->sv_active = v; }
void clp_set_developer(void *handle, int v) { clp_cast(handle)->developer = v; }
void clp_set_fail_model_at(void *handle, int v) { clp_cast(handle)->fail_model_at = v; }
void clp_set_time(void *handle, double t) { clp_cast(handle)->time = t; }
void clp_set_kick(void *handle, float roll, float pitch, float time) {
  clparse_state_t *st = clp_cast(handle);
  st->v_kickroll = roll;
  st->v_kickpitch = pitch;
  st->v_kicktime = time;
}
void clp_set_colormap(void *handle, const byte *cm) {
  clparse_state_t *st = clp_cast(handle);
  memcpy(st->vid_colormap, cm, sizeof(st->vid_colormap));
}
void clp_set_demo(void *handle, int playback, int recording, int forcetrack) {
  clparse_state_t *st = clp_cast(handle);
  st->demoplayback = playback;
  st->demorecording = recording;
  st->forcetrack = forcetrack;
}
void clp_set_model_syn(void *handle, int slot, int syn) {
  clparse_state_t *st = clp_cast(handle);
  if (slot >= 0 && slot < MAX_MODELS)
    st->model_syn[slot] = syn;
}

/* run: parse the message into the state; returns err_kind */
int clp_run(void *handle) {
  clparse_state_t *st = clp_cast(handle);
  st->err_kind = ERR_NONE;
  st->err_len = 0;
  st->errbuf[0] = 0;
  st->stopped = 0;
  st->cap_len = 0;
  cl_parse_server_message(st);
  return st->err_kind;
}

/* dump: serialize the whole post-parse state in the exact order
   dump_state() in clparse_pure.rs uses. Returns bytes written. */
int clp_dump(void *handle, byte *out, int out_cap) {
  clparse_state_t *st = clp_cast(handle);
  byte *p = out;
  int i, j, k, ne, ns;

#define PUT32(v)                                                              \
  do {                                                                        \
    unsigned int _v = (unsigned int)(v);                                       \
    if (p + 4 <= out + out_cap) {                                             \
      p[0] = (byte)(_v & 0xff);                                               \
      p[1] = (byte)((_v >> 8) & 0xff);                                        \
      p[2] = (byte)((_v >> 16) & 0xff);                                       \
      p[3] = (byte)((_v >> 24) & 0xff);                                       \
    }                                                                         \
    p += 4;                                                                   \
  } while (0)
#define PUTN(src, n)                                                          \
  do {                                                                        \
    int _n = (n);                                                             \
    if (p + _n <= out + out_cap)                                              \
      memcpy(p, (src), (size_t)_n);                                           \
    p += _n;                                                                  \
  } while (0)

  PUT32(0x51524D35u); /* "QRM5" magic — matches the Rust dump */

  /* error surface + capture stream */
  PUT32(st->err_kind);
  PUT32(st->err_len);
  PUTN(st->errbuf, st->err_len);
  PUT32(st->cap_len);
  PUTN(st->cap, st->cap_len);

  /* counters + bitcounts */
  for (i = 0; i < 16; i++)
    PUT32(st->bitcounts[i]);
  PUT32(st->mod_calls);
  PUT32(st->sfx_calls);
  PUT32(st->model_count);
  PUT32(st->sound_count);

  /* precache used tables */
  for (i = 0; i < MAX_MODELS; i++)
    PUT32(st->model_used[i]);
  for (i = 0; i < MAX_SOUNDS; i++)
    PUT32(st->sound_used[i]);

  /* scalar state */
  PUT32(st->signon);
  PUT32(st->maxclients);
  PUT32(st->gametype);
  PUT32(st->viewentity);
  PUT32(st->paused);
  PUT32(st->onground);
  PUT32(st->inwater);
  PUT32(st->num_statics);
  PUT32(st->intermission);
  PUT32(st->completed_time);
  PUT32(st->worldmodel);
  PUT32(st->cdtrack);
  PUT32(st->looptrack);
  PUT32(st->recalc_refdef);
  PUT32(st->standard_quake);
  PUT32(st->demoplayback);
  PUT32(st->demorecording);
  PUT32(st->forcetrack);

  {
    double f64s[4];
    f64s[0] = st->time;
    f64s[1] = st->mtime[0];
    f64s[2] = st->mtime[1];
    f64s[3] = st->lastmsg;
    for (i = 0; i < 4; i++) {
      byte b8[8];
      memcpy(b8, &f64s[i], 8);
      PUTN(b8, 8);
    }
  }

  {
    float f32s[20];
    f32s[0] = st->idealpitch;
    f32s[1] = st->viewheight;
    f32s[2] = st->faceanimtime;
    f32s[3] = st->v_kickroll;
    f32s[4] = st->v_kickpitch;
    f32s[5] = st->v_dmg_roll;
    f32s[6] = st->v_dmg_pitch;
    f32s[7] = st->v_dmg_time;
    for (i = 0; i < 3; i++)
      f32s[8 + i] = st->viewangles[i];
    for (i = 0; i < 3; i++)
      f32s[11 + i] = st->punchangle[i];
    for (j = 0; j < 2; j++)
      for (i = 0; i < 3; i++)
        f32s[14 + j * 3 + i] = st->mvelocity[j][i];
    for (i = 0; i < 20; i++) {
      byte b4[4];
      memcpy(b4, &f32s[i], 4);
      PUTN(b4, 4);
    }
  }

  for (i = 0; i < MAX_CL_STATS; i++)
    PUT32(st->stats[i]);
  PUT32(st->items);
  for (i = 0; i < 32; i++) {
    byte b4[4];
    memcpy(b4, &st->item_gettime[i], 4);
    PUTN(b4, 4);
  }

  PUT32(st->cshift_percent);
  for (i = 0; i < 3; i++)
    PUT32(st->cshift_dest[i]);

  PUTN(st->levelname, 40);

  for (i = 0; i < MAX_LIGHTSTYLES; i++)
    PUT32(st->ls_len[i]);
  for (i = 0; i < MAX_LIGHTSTYLES; i++)
    PUTN(st->ls_map[i], 64);

  /* scoreboards (translations included: CL_NewTranslation writes them) */
  for (i = 0; i < MAX_SCOREBOARD; i++) {
    PUTN(st->scores[i].name, MAX_SCOREBOARDNAME);
    PUT32(st->scores[i].frags);
    PUT32(st->scores[i].colors);
    PUTN(st->scores[i].translations, VID_GRADES * 256);
  }

  /* live entities 0..num_entities, statics 0..num_statics */
  ne = st->num_entities > 0 ? st->num_entities : 0;
  PUT32(st->num_entities);
  for (i = 0; i < ne; i++) {
    PUT32(st->ents[i].forcelink);
    {
      byte b8[8];
      memcpy(b8, &st->ents[i].msgtime, 8);
      PUTN(b8, 8);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->ents[i].origin[k], 4);
      PUTN(b4, 4);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->ents[i].angles[k], 4);
      PUTN(b4, 4);
    }
    for (j = 0; j < 2; j++)
      for (k = 0; k < 3; k++) {
        byte b4[4];
        memcpy(b4, &st->ents[i].msg_origins[j][k], 4);
        PUTN(b4, 4);
      }
    for (j = 0; j < 2; j++)
      for (k = 0; k < 3; k++) {
        byte b4[4];
        memcpy(b4, &st->ents[i].msg_angles[j][k], 4);
        PUTN(b4, 4);
      }
    PUT32(st->ents[i].model);
    PUT32(st->ents[i].frame);
    {
      byte b4[4];
      memcpy(b4, &st->ents[i].syncbase, 4);
      PUTN(b4, 4);
    }
    PUT32(st->ents[i].colormap);
    PUT32(st->ents[i].effects);
    PUT32(st->ents[i].skinnum);
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->ents[i].baseline_origin[k], 4);
      PUTN(b4, 4);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->ents[i].baseline_angles[k], 4);
      PUTN(b4, 4);
    }
    PUT32(st->ents[i].baseline_modelindex);
    PUT32(st->ents[i].baseline_frame);
    PUT32(st->ents[i].baseline_colormap);
    PUT32(st->ents[i].baseline_skin);
    PUT32(st->ents[i].baseline_effects);
  }
  ns = st->num_statics > 0 ? st->num_statics : 0;
  PUT32(st->num_statics);
  for (i = 0; i < ns; i++) {
    PUT32(st->statics[i].forcelink);
    {
      byte b8[8];
      memcpy(b8, &st->statics[i].msgtime, 8);
      PUTN(b8, 8);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->statics[i].origin[k], 4);
      PUTN(b4, 4);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->statics[i].angles[k], 4);
      PUTN(b4, 4);
    }
    for (j = 0; j < 2; j++)
      for (k = 0; k < 3; k++) {
        byte b4[4];
        memcpy(b4, &st->statics[i].msg_origins[j][k], 4);
        PUTN(b4, 4);
      }
    for (j = 0; j < 2; j++)
      for (k = 0; k < 3; k++) {
        byte b4[4];
        memcpy(b4, &st->statics[i].msg_angles[j][k], 4);
        PUTN(b4, 4);
      }
    PUT32(st->statics[i].model);
    PUT32(st->statics[i].frame);
    {
      byte b4[4];
      memcpy(b4, &st->statics[i].syncbase, 4);
      PUTN(b4, 4);
    }
    PUT32(st->statics[i].colormap);
    PUT32(st->statics[i].effects);
    PUT32(st->statics[i].skinnum);
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->statics[i].baseline_origin[k], 4);
      PUTN(b4, 4);
    }
    for (k = 0; k < 3; k++) {
      byte b4[4];
      memcpy(b4, &st->statics[i].baseline_angles[k], 4);
      PUTN(b4, 4);
    }
    PUT32(st->statics[i].baseline_modelindex);
    PUT32(st->statics[i].baseline_frame);
    PUT32(st->statics[i].baseline_colormap);
    PUT32(st->statics[i].baseline_skin);
    PUT32(st->statics[i].baseline_effects);
  }

#undef PUT32
#undef PUTN

  return (int)(p - out);
}
