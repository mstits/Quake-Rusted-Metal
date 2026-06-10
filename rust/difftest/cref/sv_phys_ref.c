/*
 * Frozen reference copies of ClipVelocity and the SV_FlyMove loop from
 * sv_phys.c for the differential harness. Diff baselines for
 * rust/quakecore/src/sv_phys_pure.rs::clip_velocity and ::fly_move.
 * ClipVelocity is pure as-is (velocity + plane normal + overbounce in, clipped
 * velocity + blocked flags out). SV_FlyMoveCore is the SV_FlyMove body with the
 * entity state passed explicitly: origin/velocity stand in for
 * ent->v.origin/velocity and the impure edges (SV_Move, the FL_ONGROUND /
 * steptrace bookkeeping, SV_Impact) become caller-supplied callbacks invoked at
 * the exact points the original performs those side effects.
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include "quakedef.h"

#define STOP_EPSILON 0.1

int ClipVelocity(vec3_t in, vec3_t normal, vec3_t out, float overbounce) {
  float backoff;
  float change;
  int i, blocked;

  blocked = 0;
  if (normal[2] > 0)
    blocked |= 1; // floor
  if (!normal[2])
    blocked |= 2; // step

  backoff = DotProduct(in, normal) * overbounce;

  for (i = 0; i < 3; i++) {
    change = normal[i] * backoff;
    out[i] = in[i] - change;
    if (out[i] > -STOP_EPSILON && out[i] < STOP_EPSILON)
      out[i] = 0;
  }

  return blocked;
}

/* the slice of an SV_Move trace_t that SV_FlyMove's loop actually consumes */
typedef struct {
  int allsolid;
  float fraction;
  vec3_t endpos;
  vec3_t plane_normal;
  int has_ent;       /* trace.ent != NULL */
  int ent_solid_bsp; /* trace.ent->v.solid == SOLID_BSP */
} mq_flytrace_t;

/* SV_Move(start, ent->v.mins, ent->v.maxs, end, false, ent) */
typedef void (*mq_fly_trace_fn)(void *ctx, const vec3_t start, const vec3_t end,
                                int bump, mq_flytrace_t *out);
/* floor hit on SOLID_BSP (set FL_ONGROUND) / wall hit (save steptrace) */
typedef void (*mq_fly_hit_fn)(void *ctx, int bump);
/* SV_Impact: may mutate origin/velocity; returns ent->free */
typedef int (*mq_fly_impact_fn)(void *ctx, vec3_t origin, vec3_t velocity, int bump);

/*
============
SV_FlyMoveCore

The basic solid body movement clip that slides along multiple planes
Returns the clipflags if the velocity was modified (hit something solid)
1 = floor
2 = wall / step
4 = dead stop
============
*/
#define MAX_CLIP_PLANES 5
int SV_FlyMoveCore(vec3_t origin, vec3_t velocity, float time,
                   mq_fly_trace_fn trace_fn, mq_fly_hit_fn hit_floor,
                   mq_fly_hit_fn hit_step, mq_fly_impact_fn impact_fn,
                   void *ctx) {
  int bumpcount, numbumps;
  vec3_t dir;
  float d;
  int numplanes;
  vec3_t planes[MAX_CLIP_PLANES];
  vec3_t primal_velocity, original_velocity, new_velocity;
  int i, j;
  mq_flytrace_t trace;
  vec3_t end;
  float time_left;
  int blocked;

  numbumps = 4;

  blocked = 0;
  VectorCopy(velocity, original_velocity);
  VectorCopy(velocity, primal_velocity);
  numplanes = 0;

  time_left = time;

  for (bumpcount = 0; bumpcount < numbumps; bumpcount++) {
    if (!velocity[0] && !velocity[1] && !velocity[2])
      break;

    for (i = 0; i < 3; i++)
      end[i] = origin[i] + time_left * velocity[i];

    trace_fn(ctx, origin, end, bumpcount, &trace);

    if (trace.allsolid) { // entity is trapped in another solid
      VectorCopy(vec3_origin, velocity);
      return 3;
    }

    if (trace.fraction > 0) { // actually covered some distance
      VectorCopy(trace.endpos, origin);
      VectorCopy(velocity, original_velocity);
      numplanes = 0;
    }

    if (trace.fraction == 1)
      break; // moved the entire distance

    if (!trace.has_ent)
      Sys_Error("SV_FlyMove: !trace.ent");

    if (trace.plane_normal[2] > 0.7) {
      blocked |= 1; // floor
      if (trace.ent_solid_bsp)
        hit_floor(ctx, bumpcount);
    }
    if (!trace.plane_normal[2]) {
      blocked |= 2; // step
      hit_step(ctx, bumpcount);
    }

    //
    // run the impact function
    //
    if (impact_fn(ctx, origin, velocity, bumpcount))
      break; // removed by the impact function

    time_left -= time_left * trace.fraction;

    // cliped to another plane
    if (numplanes >= MAX_CLIP_PLANES) { // this shouldn't really happen
      VectorCopy(vec3_origin, velocity);
      return 3;
    }

    VectorCopy(trace.plane_normal, planes[numplanes]);
    numplanes++;

    //
    // modify original_velocity so it parallels all of the clip planes
    //
    for (i = 0; i < numplanes; i++) {
      ClipVelocity(original_velocity, planes[i], new_velocity, 1);
      for (j = 0; j < numplanes; j++)
        if (j != i) {
          if (DotProduct(new_velocity, planes[j]) < 0)
            break; // not ok
        }
      if (j == numplanes)
        break;
    }

    if (i != numplanes) { // go along this plane
      VectorCopy(new_velocity, velocity);
    } else { // go along the crease
      if (numplanes != 2) {
        VectorCopy(vec3_origin, velocity);
        return 7;
      }
      CrossProduct(planes[0], planes[1], dir);
      d = DotProduct(dir, velocity);
      VectorScale(dir, d, velocity);
    }

    //
    // if original velocity is against the original velocity, stop dead
    // to avoid tiny occilations in sloping corners
    //
    if (DotProduct(velocity, primal_velocity) <= 0) {
      VectorCopy(vec3_origin, velocity);
      return blocked;
    }
  }

  return blocked;
}
