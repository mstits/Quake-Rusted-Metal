/* Frozen verbatim copy of the r_sprite.c cores (R_GetSpriteframe, the
 * R_DrawSprite orientation block, R_RotateSprite, and R_SetupAndDrawSprite's
 * cull + worldspace-corner staging) for the differential harness, compared
 * bit-for-bit against quakecore::r_sprite. The only adaptations: the globals
 * the originals read (currententity->frame/angles/syncbase, cl.time,
 * r_spritedesc, modelorg, r_entorigin, vpn/vright/vup) are passed as
 * parameters; the orientation block returns a status instead of Sys_Error'ing
 * on a bad type; and the staging core writes the corners it would have handed
 * MQ_AddSprite into an out array. Every expression is otherwise unchanged. */

#include "quakedef.h"

mspriteframe_t *Ref_R_GetSpriteframe(msprite_t *psprite, int frame,
                                     double cltime, float syncbase) {
  mspritegroup_t *pspritegroup;
  mspriteframe_t *pspriteframe;
  int i, numframes;
  float *pintervals, fullinterval, targettime, time;

  if ((frame >= psprite->numframes) || (frame < 0)) {
    Con_Printf("R_DrawSprite: no such frame %d\n", frame);
    frame = 0;
  }

  if (psprite->frames[frame].type == SPR_SINGLE) {
    pspriteframe = psprite->frames[frame].frameptr;
  } else {
    pspritegroup = (mspritegroup_t *)psprite->frames[frame].frameptr;
    pintervals = pspritegroup->intervals;
    numframes = pspritegroup->numframes;
    fullinterval = pintervals[numframes - 1];

    time = cltime + syncbase;

    // when loading in Mod_LoadSpriteGroup, we guaranteed all interval values
    // are positive, so we don't have to worry about division by 0
    targettime = time - ((int)(time / fullinterval)) * fullinterval;

    for (i = 0; i < (numframes - 1); i++) {
      if (pintervals[i] > targettime)
        break;
    }

    pspriteframe = pspritegroup->frames[i];
  }

  return pspriteframe;
}

/* The R_DrawSprite orientation block. Returns 1 = axes produced,
 * 0 = the <1-degree degenerate skip, -1 = bad sprite type (the engine
 * Sys_Errors there). */
int Ref_R_SpriteAxes(int type, vec3_t ent_angles, vec3_t modelorg, vec3_t vpn,
                     vec3_t vright, vec3_t vup, vec3_t out_vup,
                     vec3_t out_vright, vec3_t out_vpn) {
  int i;
  vec3_t tvec;
  float dot, angle, sr, cr;

  if (type == SPR_FACING_UPRIGHT) {
    // generate the sprite's axes, with vup straight up in worldspace, and
    // out_vright perpendicular to modelorg.
    // This will not work if the view direction is very close to straight up
    // or down, because the cross product will be between two nearly parallel
    // vectors and starts to approach an undefined state, so we don't draw if
    // the two vectors are less than 1 degree apart
    tvec[0] = -modelorg[0];
    tvec[1] = -modelorg[1];
    tvec[2] = -modelorg[2];
    VectorNormalize(tvec);
    dot = tvec[2]; // same as DotProduct (tvec, out_vup) because
                   //  out_vup is 0, 0, 1
    if ((dot > 0.999848) || (dot < -0.999848)) // cos(1 degree) = 0.999848
      return 0;
    out_vup[0] = 0;
    out_vup[1] = 0;
    out_vup[2] = 1;
    out_vright[0] = tvec[1];
    // CrossProduct(out_vup, -modelorg,
    out_vright[1] = -tvec[0];
    //              out_vright)
    out_vright[2] = 0;
    VectorNormalize(out_vright);
    out_vpn[0] = -out_vright[1];
    out_vpn[1] = out_vright[0];
    out_vpn[2] = 0;
    // CrossProduct (out_vright, out_vup,
    //  out_vpn)
  } else if (type == SPR_VP_PARALLEL) {
    // generate the sprite's axes, completely parallel to the viewplane. There
    // are no problem situations, because the sprite is always in the same
    // position relative to the viewer
    for (i = 0; i < 3; i++) {
      out_vup[i] = vup[i];
      out_vright[i] = vright[i];
      out_vpn[i] = vpn[i];
    }
  } else if (type == SPR_VP_PARALLEL_UPRIGHT) {
    // generate the sprite's axes, with vup straight up in worldspace, and
    // out_vright parallel to the viewplane.
    // This will not work if the view direction is very close to straight up
    // or down, because the cross product will be between two nearly parallel
    // vectors and starts to approach an undefined state, so we don't draw if
    // the two vectors are less than 1 degree apart
    dot = vpn[2]; // same as DotProduct (vpn, out_vup) because
                  //  out_vup is 0, 0, 1
    if ((dot > 0.999848) || (dot < -0.999848)) // cos(1 degree) = 0.999848
      return 0;
    out_vup[0] = 0;
    out_vup[1] = 0;
    out_vup[2] = 1;
    out_vright[0] = vpn[1];
    // CrossProduct (out_vup, vpn,
    out_vright[1] = -vpn[0]; //  out_vright)
    out_vright[2] = 0;
    VectorNormalize(out_vright);
    out_vpn[0] = -out_vright[1];
    out_vpn[1] = out_vright[0];
    out_vpn[2] = 0;
    // CrossProduct (out_vright, out_vup,
    //  out_vpn)
  } else if (type == SPR_ORIENTED) {
    // generate the sprite's axes, according to the sprite's world orientation
    AngleVectors(ent_angles, out_vpn, out_vright, out_vup);
  } else if (type == SPR_VP_PARALLEL_ORIENTED) {
    // generate the sprite's axes, parallel to the viewplane, but rotated in
    // that plane around the center according to the sprite entity's roll
    // angle. So vpn stays the same, but vright and vup rotate
    angle = ent_angles[ROLL] * (M_PI * 2 / 360);
    sr = sin(angle);
    cr = cos(angle);

    for (i = 0; i < 3; i++) {
      out_vpn[i] = vpn[i];
      out_vright[i] = vright[i] * cr + vup[i] * sr;
      out_vup[i] = vright[i] * -sr + vup[i] * cr;
    }
  } else {
    return -1; /* engine: Sys_Error ("R_DrawSprite: Bad sprite type %d") */
  }

  return 1;
}

void Ref_R_RotateSprite(float beamlength, vec3_t desc_vpn, vec3_t r_entorigin,
                        vec3_t modelorg) {
  vec3_t vec;

  if (beamlength == 0.0)
    return;

  VectorScale(desc_vpn, -beamlength, vec);
  VectorAdd(r_entorigin, vec, r_entorigin);
  VectorSubtract(modelorg, vec, modelorg);
}

/* R_SetupAndDrawSprite's cull + poster build. Returns 0 = backface culled,
 * 1 = drawn (corners written where MQ_AddSprite would have been handed them).
 * f_up/f_down/f_left/f_right are r_spritedesc.pspriteframe's extents. */
int Ref_R_SetupSpriteQuad(vec3_t desc_vup, vec3_t desc_vright, vec3_t desc_vpn,
                          float f_up, float f_down, float f_left,
                          float f_right, vec3_t r_entorigin, vec3_t modelorg,
                          float corner[4][3]) {
  float dot;
  vec3_t left, up, right, down;
  int k;

  dot = DotProduct(desc_vpn, modelorg);

  // backface cull
  if (dot >= 0)
    return 0;

  // build the sprite poster in worldspace
  VectorScale(desc_vright, f_right, right);
  VectorScale(desc_vup, f_up, up);
  VectorScale(desc_vright, f_left, left);
  VectorScale(desc_vup, f_down, down);

  for (k = 0; k < 3; k++) {
    corner[0][k] = r_entorigin[k] + down[k] + left[k];  // bottom-left
    corner[1][k] = r_entorigin[k] + up[k] + left[k];    // top-left
    corner[2][k] = r_entorigin[k] + up[k] + right[k];   // top-right
    corner[3][k] = r_entorigin[k] + down[k] + right[k]; // bottom-right
  }

  return 1;
}
