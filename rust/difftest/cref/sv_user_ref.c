/*
 * Frozen reference copy of the SV_ClientThink movement path from sv_user.c
 * for the differential harness. Diff baseline for
 * rust/quakecore/src/sv_user_pure.rs::svu_client_think.
 * Same discipline as sv_phys_ref.c: the file-static working globals
 * (velocity/origin/angles/wishdir/cmd/onground) and the player fields the
 * path touches become an explicit state struct; the impure edges become
 * caller-supplied hooks:
 *   - the SV_UserFriction dropoff probe (SV_Move over the leading edge)
 *     becomes SVU_DropoffProbe(), returning the trace fraction;
 *   - V_CalcRoll comes from view_ref.c, AngleVectors from the real
 *     mathlib.c, and SV_CheckVelocity's clamp is inlined verbatim.
 * The bodies are otherwise the 1996 C verbatim — float/double promotion
 * points preserved exactly (e.g. `wishspeed *= 0.7` and `len -= 10 *
 * host_frametime` compute in double before storing back to float).
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include <math.h>
#include "quakedef.h"

#define MOVETYPE_NONE_ID 0
#define MOVETYPE_WALK_ID 3
#define MOVETYPE_NOCLIP_ID 8

typedef struct {
  vec3_t origin;
  vec3_t velocity;
  vec3_t angles;
  vec3_t v_angle;
  vec3_t punchangle;
  vec3_t movedir;
  vec3_t mins;
  float movetype;
  float flags;
  float health;
  float waterlevel;
  float teleport_time;
  float fixangle;
  usercmd_t cmd;
  double sv_time; /* sv.time is double */
  float friction;
  float stopspeed;
  float maxspeed;
  float accelerate;
  float edgefriction;
  double frametime; /* host_frametime is double */
  float trace_fraction;
  float rollangle;
  float rollspeed;
} svuser_state_t;

static svuser_state_t *suv; /* the state being processed this call */

/* The one impure edge: the friction dropoff probe — the harness presets
 * trace_fraction; the real SV_Move never runs here. */
float SVU_DropoffProbe(void) { return suv->trace_fraction; }

/* Inlined V_CalcRoll (view.c) over the state's roll cvar values — the
 * shared core is validated by view_parity; this is fixture plumbing. */
static float SVU_CalcRoll(vec3_t angles, vec3_t velocity) {
  vec3_t forward, right, up;
  float side, sign, value;

  AngleVectors(angles, forward, right, up);
  side = DotProduct(velocity, right);
  sign = side < 0 ? -1 : 1;
  side = fabs(side);

  value = suv->rollangle;
  if (side < suv->rollspeed)
    side = side * value / suv->rollspeed;
  else
    side = value;

  return side * sign;
}

static vec3_t suv_forward, suv_right, suv_up;
static vec3_t suv_wishdir;
static float suv_wishspeed;
static qboolean suv_onground;

static void SVU_UserFriction(void) {
  float *vel;
  float speed, newspeed, control;
  vec3_t start, stop;
  float friction;

  vel = suv->velocity;

  speed = sqrt(vel[0] * vel[0] + vel[1] * vel[1]);
  if (!speed)
    return;

  // if the leading edge is over a dropoff, increase friction
  start[0] = stop[0] = suv->origin[0] + vel[0] / speed * 16;
  start[1] = stop[1] = suv->origin[1] + vel[1] / speed * 16;
  start[2] = suv->origin[2] + suv->mins[2];
  stop[2] = start[2] - 34;

  if (SVU_DropoffProbe() == 1.0)
    friction = suv->friction * suv->edgefriction;
  else
    friction = suv->friction;

  // apply friction
  control = speed < suv->stopspeed ? suv->stopspeed : speed;
  newspeed = speed - suv->frametime * control * friction;

  if (newspeed < 0)
    newspeed = 0;
  newspeed /= speed;

  vel[0] = vel[0] * newspeed;
  vel[1] = vel[1] * newspeed;
  vel[2] = vel[2] * newspeed;
}

static void SVU_Accelerate(void) {
  int i;
  float addspeed, accelspeed, currentspeed;

  currentspeed = DotProduct(suv->velocity, suv_wishdir);
  addspeed = suv_wishspeed - currentspeed;
  if (addspeed <= 0)
    return;
  accelspeed = suv->accelerate * suv->frametime * suv_wishspeed;
  if (accelspeed > addspeed)
    accelspeed = addspeed;

  for (i = 0; i < 3; i++)
    suv->velocity[i] += accelspeed * suv_wishdir[i];
}

static void SVU_AirAccelerate(vec3_t wishveloc) {
  int i;
  float addspeed, wishspd, accelspeed, currentspeed;

  wishspd = VectorNormalize(wishveloc);
  if (wishspd > 30)
    wishspd = 30;
  currentspeed = DotProduct(suv->velocity, wishveloc);
  addspeed = wishspd - currentspeed;
  if (addspeed <= 0)
    return;
  accelspeed = suv->accelerate * suv_wishspeed * suv->frametime;
  if (accelspeed > addspeed)
    accelspeed = addspeed;

  for (i = 0; i < 3; i++)
    suv->velocity[i] += accelspeed * wishveloc[i];
}

static void SVU_DropPunchAngle(void) {
  float len;

  len = VectorNormalize(suv->punchangle);

  len -= 10 * suv->frametime;
  if (len < 0)
    len = 0;
  VectorScale(suv->punchangle, len, suv->punchangle);
}

static void SVU_WaterMove(void) {
  int i;
  vec3_t wishvel;
  float speed, newspeed, wishspeed, addspeed, accelspeed;

  // user intentions
  AngleVectors(suv->v_angle, suv_forward, suv_right, suv_up);

  for (i = 0; i < 3; i++)
    wishvel[i] = suv_forward[i] * suv->cmd.forwardmove +
                 suv_right[i] * suv->cmd.sidemove;

  if (!suv->cmd.forwardmove && !suv->cmd.sidemove && !suv->cmd.upmove)
    wishvel[2] -= 60; // drift towards bottom
  else
    wishvel[2] += suv->cmd.upmove;

  wishspeed = Length(wishvel);
  if (wishspeed > suv->maxspeed) {
    VectorScale(wishvel, suv->maxspeed / wishspeed, wishvel);
    wishspeed = suv->maxspeed;
  }
  wishspeed *= 0.7;

  // water friction
  speed = Length(suv->velocity);
  if (speed) {
    newspeed = speed - suv->frametime * speed * suv->friction;
    if (newspeed < 0)
      newspeed = 0;
    VectorScale(suv->velocity, newspeed / speed, suv->velocity);
  } else
    newspeed = 0;

  // water acceleration
  if (!wishspeed)
    return;

  addspeed = wishspeed - newspeed;
  if (addspeed <= 0)
    return;

  VectorNormalize(wishvel);
  accelspeed = suv->accelerate * wishspeed * suv->frametime;
  if (accelspeed > addspeed)
    accelspeed = addspeed;

  for (i = 0; i < 3; i++)
    suv->velocity[i] += accelspeed * wishvel[i];
}

static void SVU_WaterJump(void) {
  if (suv->sv_time > suv->teleport_time || !suv->waterlevel) {
    suv->flags = (int)suv->flags & ~FL_WATERJUMP;
    suv->teleport_time = 0;
  }
  suv->velocity[0] = suv->movedir[0];
  suv->velocity[1] = suv->movedir[1];
}

static void SVU_AirMove(void) {
  int i;
  vec3_t wishvel;
  float fmove, smove;

  AngleVectors(suv->angles, suv_forward, suv_right, suv_up);

  fmove = suv->cmd.forwardmove;
  smove = suv->cmd.sidemove;

  // hack to not let you back into teleporter
  if (suv->sv_time < suv->teleport_time && fmove < 0)
    fmove = 0;

  for (i = 0; i < 3; i++)
    wishvel[i] = suv_forward[i] * fmove + suv_right[i] * smove;

  if ((int)suv->movetype != MOVETYPE_WALK)
    wishvel[2] = suv->cmd.upmove;
  else
    wishvel[2] = 0;

  VectorCopy(wishvel, suv_wishdir);
  suv_wishspeed = VectorNormalize(suv_wishdir);
  if (suv_wishspeed > suv->maxspeed) {
    VectorScale(wishvel, suv->maxspeed / suv_wishspeed, wishvel);
    suv_wishspeed = suv->maxspeed;
  }

  if (suv->movetype == MOVETYPE_NOCLIP) { // noclip
    VectorCopy(wishvel, suv->velocity);
  } else if (suv_onground) {
    SVU_UserFriction();
    SVU_Accelerate();
  } else { // not on ground, so little effect on velocity
    SVU_AirAccelerate(wishvel);
  }
}

void SVU_ClientThink(svuser_state_t *s) {
  vec3_t v_angle;

  suv = s;

  if ((int)suv->movetype == MOVETYPE_NONE_ID)
    return;

  suv_onground = (int)suv->flags & FL_ONGROUND;

  SVU_DropPunchAngle();

  // if dead, behave differently
  if (suv->health <= 0)
    return;

  // angles: show 1/3 the pitch angle and all the roll angle
  {
    float *angles = suv->angles;
    v_angle[0] = suv->v_angle[0] + suv->punchangle[0];
    v_angle[1] = suv->v_angle[1] + suv->punchangle[1];
    v_angle[2] = suv->v_angle[2] + suv->punchangle[2];
    angles[2] = SVU_CalcRoll(suv->angles, suv->velocity) * 4;
    if (suv->fixangle == 0) {
      angles[0] = -v_angle[0] / 3;
      angles[1] = v_angle[1];
    }
  }

  if ((int)suv->flags & FL_WATERJUMP) {
    SVU_WaterJump();
    return;
  }
  // walk
  if (suv->waterlevel >= 2 && (int)suv->movetype != MOVETYPE_NOCLIP_ID) {
    SVU_WaterMove();
    return;
  }

  SVU_AirMove();
}
