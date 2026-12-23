/*
 * Frozen reference copy of the deterministic sv_main.c message-emission and
 * precache-lookup path for the differential harness. Diff baseline for
 * rust/quakecore/src/sv_main_pure.rs (D-HARNESS-4).
 * Same discipline as sv_user_ref.c: the `sv` server state becomes an
 * explicit svmain_state_t (the datagram sizebuf plus the two precache
 * tables), and the impure edges become parameters:
 *   - NUM_FOR_EDICT(entity) is replaced by an ent_num argument; the entity
 *     origin/mins/maxs are passed directly (no edict pool needed);
 *   - Sys_Error becomes an exact-text errbuf the caller bit-compares
 *     (the engine aborts; the ref returns and reports the same text);
 *   - MSG_WriteByte/Char/Short/Coord come from the real msg.c, so the byte
 *     layout is identical by construction and what is under test is
 *     sv_main's usage: the room checks, the ordering, the clamps, and the
 *     precache bounds.
 * The bodies are otherwise the 1996 C verbatim — the dir*16 clamp, the
 * (int)(f*8) coord truncation, and the float/double promotion points
 * (`attenuation * 64.0` computes in double; the entity-center coord
 * computes `0.5 * (mins[i]+maxs[i])` in double after a float add)
 * preserved exactly.
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include "quakedef.h"

#define SVC_PARTICLE_ID 18
#define SVC_SOUND_ID 6
#define DEFAULT_SOUND_PACKET_VOLUME 255
#define DEFAULT_SOUND_PACKET_ATTENUATION 1.0
#define SVM_ERRBUF 160

typedef struct {
  sizebuf_t datagram;
  char *model_precache[MAX_MODELS];
  char *sound_precache[MAX_SOUNDS];
} svmain_state_t;

/* Sys_Error in the engine aborts; the harness copy formats the identical
   text into errbuf and returns. vsnprintf per D-SHIM-1 discipline. */
static void SVM_CopyErr(char *errbuf, const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(errbuf, SVM_ERRBUF, fmt, ap);
  va_end(ap);
}

void SVM_Init(svmain_state_t *st, byte *buf, int maxsize) {
  memset(st, 0, sizeof(*st));
  st->datagram.data = buf;
  st->datagram.maxsize = maxsize;
  st->datagram.cursize = 0;
}

void SVM_PreFill(svmain_state_t *st, int cursize, int fill_byte) {
  memset(st->datagram.data, fill_byte, cursize);
  st->datagram.cursize = cursize;
}

int SVM_StartParticle(svmain_state_t *st, vec3_t org, vec3_t dir, int color,
                      int count) {
  int i, v;

  if (st->datagram.cursize > MAX_DATAGRAM - 16)
    return 0;
  MSG_WriteByte(&st->datagram, SVC_PARTICLE_ID);
  MSG_WriteCoord(&st->datagram, org[0]);
  MSG_WriteCoord(&st->datagram, org[1]);
  MSG_WriteCoord(&st->datagram, org[2]);
  for (i = 0; i < 3; i++) {
    v = dir[i] * 16;
    if (v > 127)
      v = 127;
    else if (v < -128)
      v = -128;
    MSG_WriteChar(&st->datagram, v);
  }
  MSG_WriteByte(&st->datagram, count);
  MSG_WriteByte(&st->datagram, color);
  return 1;
}

int SVM_StartSound(svmain_state_t *st, vec3_t origin, vec3_t mins, vec3_t maxs,
                   int ent_num, int channel, char *sample, int volume,
                   float attenuation, char *errbuf) {
  int sound_num;
  int field_mask;
  int i;
  int ent;

  errbuf[0] = '\0';
  if (volume < 0 || volume > 255) {
    SVM_CopyErr(errbuf, "SV_StartSound: volume = %i", volume);
    return 0;
  }

  if (attenuation < 0 || attenuation > 4) {
    SVM_CopyErr(errbuf, "SV_StartSound: attenuation = %f", attenuation);
    return 0;
  }

  if (channel < 0 || channel > 7) {
    SVM_CopyErr(errbuf, "SV_StartSound: channel = %i", channel);
    return 0;
  }

  if (st->datagram.cursize > MAX_DATAGRAM - 16)
    return 0;

  // find precache number for sound
  for (sound_num = 1; sound_num < MAX_SOUNDS && st->sound_precache[sound_num];
       sound_num++)
    if (!strcmp(sample, st->sound_precache[sound_num]))
      break;

  if (sound_num == MAX_SOUNDS || !st->sound_precache[sound_num]) {
    SVM_CopyErr(errbuf, "SV_StartSound: %s not precacheed\n", sample);
    return 0;
  }

  ent = ent_num; /* was NUM_FOR_EDICT(entity) */

  channel = (ent << 3) | channel;

  field_mask = 0;
  if (volume != DEFAULT_SOUND_PACKET_VOLUME)
    field_mask |= SND_VOLUME;
  if (attenuation != DEFAULT_SOUND_PACKET_ATTENUATION)
    field_mask |= SND_ATTENUATION;

  MSG_WriteByte(&st->datagram, SVC_SOUND_ID);
  MSG_WriteByte(&st->datagram, field_mask);
  if (field_mask & SND_VOLUME)
    MSG_WriteByte(&st->datagram, volume);
  if (field_mask & SND_ATTENUATION)
    MSG_WriteByte(&st->datagram, (int)(attenuation * 64.0));
  MSG_WriteShort(&st->datagram, channel);
  MSG_WriteByte(&st->datagram, sound_num);
  for (i = 0; i < 3; i++)
    MSG_WriteCoord(&st->datagram,
                   origin[i] + 0.5 * (mins[i] + maxs[i]));
  return 1;
}

int SVM_ModelIndex(svmain_state_t *st, char *name, char *errbuf) {
  int i;

  errbuf[0] = '\0';
  if (!name || !name[0])
    return 0;

  for (i = 0; i < MAX_MODELS && st->model_precache[i]; i++)
    if (!strcmp(st->model_precache[i], name))
      return i;
  if (i == MAX_MODELS || !st->model_precache[i]) {
    SVM_CopyErr(errbuf, "SV_ModelIndex: model %s not precached", name);
    return -1; /* the engine Sys_Errors here */
  }
  return i;
}
