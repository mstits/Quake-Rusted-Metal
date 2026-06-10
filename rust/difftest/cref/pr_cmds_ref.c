/*
 * Frozen reference copy of the pure math builtins from pr_cmds.c for the
 * differential harness. Diff baseline for rust/quakecore/src/pr_cmds_pure.rs
 * (PF_normalize / PF_vlen / PF_vectoyaw / PF_vectoangles / PF_rint / PF_floor /
 * PF_ceil / PF_fabs). Both sides read the same pr_globals (defined in stubs.c);
 * the harness writes OFS_PARM0 and compares OFS_RETURN bit-for-bit.
 *
 * Also the explicit-input cores of PF_ftos / PF_vtos (the sprintf into
 * pr_string_temp, with the buffer passed by the caller) and PF_changeyaw (the
 * anglemod stepping with the edict fields passed by the caller) — diff
 * baselines for pr_cmds_pure.rs::ftos / ::vtos / ::change_yaw_step.
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include "quakedef.h"
#include <math.h>
#include <stdio.h>

void PF_normalize(void) {
  float *value1;
  vec3_t newvalue;
  float new;

  value1 = G_VECTOR(OFS_PARM0);

  new = value1[0] * value1[0] + value1[1] * value1[1] + value1[2] * value1[2];
  new = sqrt(new);

  if (new == 0)
    newvalue[0] = newvalue[1] = newvalue[2] = 0;
  else {
    new = 1 / new;
    newvalue[0] = value1[0] * new;
    newvalue[1] = value1[1] * new;
    newvalue[2] = value1[2] * new;
  }

  VectorCopy(newvalue, G_VECTOR(OFS_RETURN));
}

void PF_vlen(void) {
  float *value1;
  float new;

  value1 = G_VECTOR(OFS_PARM0);

  new = value1[0] * value1[0] + value1[1] * value1[1] + value1[2] * value1[2];
  new = sqrt(new);

  G_FLOAT(OFS_RETURN) = new;
}

void PF_vectoyaw(void) {
  float *value1;
  float yaw;

  value1 = G_VECTOR(OFS_PARM0);

  if (value1[1] == 0 && value1[0] == 0)
    yaw = 0;
  else {
    yaw = (int)(atan2(value1[1], value1[0]) * 180 / M_PI);
    if (yaw < 0)
      yaw += 360;
  }

  G_FLOAT(OFS_RETURN) = yaw;
}

void PF_vectoangles(void) {
  float *value1;
  float forward;
  float yaw, pitch;

  value1 = G_VECTOR(OFS_PARM0);

  if (value1[1] == 0 && value1[0] == 0) {
    yaw = 0;
    if (value1[2] > 0)
      pitch = 90;
    else
      pitch = 270;
  } else {
    yaw = (int)(atan2(value1[1], value1[0]) * 180 / M_PI);
    if (yaw < 0)
      yaw += 360;

    forward = sqrt(value1[0] * value1[0] + value1[1] * value1[1]);
    pitch = (int)(atan2(value1[2], forward) * 180 / M_PI);
    if (pitch < 0)
      pitch += 360;
  }

  G_FLOAT(OFS_RETURN + 0) = pitch;
  G_FLOAT(OFS_RETURN + 1) = yaw;
  G_FLOAT(OFS_RETURN + 2) = 0;
}

void PF_rint(void) {
  float f;
  f = G_FLOAT(OFS_PARM0);
  if (f > 0)
    G_FLOAT(OFS_RETURN) = (int)(f + 0.5);
  else
    G_FLOAT(OFS_RETURN) = (int)(f - 0.5);
}

void PF_floor(void) { G_FLOAT(OFS_RETURN) = floor(G_FLOAT(OFS_PARM0)); }

void PF_ceil(void) { G_FLOAT(OFS_RETURN) = ceil(G_FLOAT(OFS_PARM0)); }

void PF_fabs(void) {
  float v;
  v = G_FLOAT(OFS_PARM0);
  G_FLOAT(OFS_RETURN) = fabs(v);
}

/* PF_ftos's formatter (the builtin then returns the temp string's offset) */
void PF_ftos_core(float v, char *s) {
  if (v == (int)v)
    sprintf(s, "%d", (int)v);
  else
    sprintf(s, "%5.1f", v);
}

/* PF_vtos's formatter */
void PF_vtos_core(vec3_t v, char *s) {
  sprintf(s, "'%5.1f %5.1f %5.1f'", v[0], v[1], v[2]);
}

/*
==============
PF_changeyaw

This was a major timewaster in progs, so it was converted to C
==============
*/
/* explicit-input core: angle = ent->v.angles[1], ideal = ent->v.ideal_yaw,
 * speed = ent->v.yaw_speed; returns the new angles[1] (unchanged raw angle on
 * the early return, which leaves ent->v.angles[1] unwritten in the builtin) */
float PF_changeyaw_core(float angle, float ideal, float speed) {
  float current, move;

  current = anglemod(angle);

  if (current == ideal)
    return angle;
  move = ideal - current;
  if (ideal > current) {
    if (move >= 180)
      move = move - 360;
  } else {
    if (move <= -180)
      move = move + 360;
  }
  if (move > 0) {
    if (move > speed)
      move = speed;
  } else {
    if (move < -speed)
      move = -speed;
  }

  return anglemod(current + move);
}
