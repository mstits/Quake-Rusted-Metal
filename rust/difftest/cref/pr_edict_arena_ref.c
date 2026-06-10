/*
 * Frozen reference copy of the edict-arena accessors from pr_edict.c
 * (EDICT_NUM / NUM_FOR_EDICT / ED_ClearEdict / ED_Alloc) for the differential
 * harness. Diff baseline for rust/quakecore/src/pr_edict_arena.rs. Both sides
 * read/write the same sv/svs/progs/pr_edict_size (defined in stubs.c).
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include "quakedef.h"
#include <string.h>

void ED_Free(edict_t *ed) {
  SV_UnlinkEdict(ed); // unlink from world bsp

  ed->free = true;
  ed->v.model = 0;
  ed->v.takedamage = 0;
  ed->v.modelindex = 0;
  ed->v.colormap = 0;
  ed->v.skin = 0;
  ed->v.frame = 0;
  VectorCopy(vec3_origin, ed->v.origin);
  VectorCopy(vec3_origin, ed->v.angles);
  ed->v.nextthink = -1;
  ed->v.solid = 0;

  ed->freetime = sv.time;
}

edict_t *EDICT_NUM(int n) {
  if (n < 0 || n >= sv.max_edicts)
    Sys_Error("EDICT_NUM: bad number %i", n);
  return (edict_t *)((byte *)sv.edicts + (n)*pr_edict_size);
}

int NUM_FOR_EDICT(edict_t *e) {
  int b;

  b = (byte *)e - (byte *)sv.edicts;
  b = b / pr_edict_size;

  if (b < 0 || b >= sv.num_edicts)
    Sys_Error("NUM_FOR_EDICT: bad pointer");
  return b;
}

void ED_ClearEdict(edict_t *e) {
  memset(&e->v, 0, progs->entityfields * 4);
  e->free = false;
}

edict_t *ED_Alloc(void) {
  int i;
  edict_t *e;

  for (i = svs.maxclients + 1; i < sv.num_edicts; i++) {
    e = EDICT_NUM(i);
    // the first couple seconds of server time can involve a lot of
    // freeing and allocating, so relax the replacement policy
    if (e->free && (e->freetime < 2 || sv.time - e->freetime > 0.5)) {
      ED_ClearEdict(e);
      return e;
    }
  }

  if (i == MAX_EDICTS)
    Sys_Error("ED_Alloc: no free edicts");

  sv.num_edicts++;
  e = EDICT_NUM(i);
  ED_ClearEdict(e);

  return e;
}
