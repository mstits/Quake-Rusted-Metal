// Frozen verbatim copy of the r_light.c cores (R_AnimateLight,
// R_MarkLights, RecursiveLightPoint, R_LightPoint) for the differential
// harness, compared bit-for-bit against quakecore::r_light. The only
// adaptation: the globals the originals read (cl.time, cl_lightstyle,
// d_lightstylevalue, cl.worldmodel->surfaces, r_dlightframecount,
// r_refdef.ambientlight) are passed as parameters so the test can drive
// synthetic lightmapped BSP trees; every expression is otherwise unchanged.

#include "quakedef.h"

void Ref_R_AnimateLight(double cltime, lightstyle_t *styles, int *stylevalue) {
  int i, j, k;

  // 'm' is normal light, 'a' is no light, 'z' is double bright
  i = (int)(cltime * 10);
  for (j = 0; j < MAX_LIGHTSTYLES; j++) {
    if (!styles[j].length) {
      stylevalue[j] = 256;
      continue;
    }
    k = i % styles[j].length;
    k = styles[j].map[k] - 'a';
    k = k * 22;
    stylevalue[j] = k;
  }
}

void Ref_R_MarkLights(dlight_t *light, int bit, mnode_t *node,
                      msurface_t *surfaces, int dlightframecount) {
  mplane_t *splitplane;
  float dist;
  msurface_t *surf;
  int i;

  if (node->contents < 0)
    return;

  splitplane = node->plane;
  dist = DotProduct(light->origin, splitplane->normal) - splitplane->dist;

  if (dist > light->radius) {
    Ref_R_MarkLights(light, bit, node->children[0], surfaces, dlightframecount);
    return;
  }
  if (dist < -light->radius) {
    Ref_R_MarkLights(light, bit, node->children[1], surfaces, dlightframecount);
    return;
  }

  // mark the polygons
  surf = surfaces + node->firstsurface;
  for (i = 0; i < node->numsurfaces; i++, surf++) {
    if (surf->dlightframe != dlightframecount) {
      surf->dlightbits = 0;
      surf->dlightframe = dlightframecount;
    }
    surf->dlightbits |= bit;
  }

  Ref_R_MarkLights(light, bit, node->children[0], surfaces, dlightframecount);
  Ref_R_MarkLights(light, bit, node->children[1], surfaces, dlightframecount);
}

int Ref_RecursiveLightPoint(mnode_t *node, vec3_t start, vec3_t end,
                            msurface_t *surfaces, int *stylevalue) {
  int r;
  float front, back, frac;
  int side;
  mplane_t *plane;
  vec3_t mid;
  msurface_t *surf;
  int s, t, ds, dt;
  int i;
  mtexinfo_t *tex;
  byte *lightmap;
  unsigned scale;
  int maps;

  if (node->contents < 0)
    return -1; // didn't hit anything

  // calculate mid point

  // FIXME: optimize for axial
  plane = node->plane;
  front = DotProduct(start, plane->normal) - plane->dist;
  back = DotProduct(end, plane->normal) - plane->dist;
  side = front < 0;

  if ((back < 0) == side)
    return Ref_RecursiveLightPoint(node->children[side], start, end, surfaces,
                                   stylevalue);

  frac = front / (front - back);
  mid[0] = start[0] + (end[0] - start[0]) * frac;
  mid[1] = start[1] + (end[1] - start[1]) * frac;
  mid[2] = start[2] + (end[2] - start[2]) * frac;

  // go down front side
  r = Ref_RecursiveLightPoint(node->children[side], start, mid, surfaces,
                              stylevalue);
  if (r >= 0)
    return r; // hit something

  if ((back < 0) == side)
    return -1; // didn't hit anuthing

  // check for impact on this node

  surf = surfaces + node->firstsurface;
  for (i = 0; i < node->numsurfaces; i++, surf++) {
    if (surf->flags & SURF_DRAWTILED)
      continue; // no lightmaps

    tex = surf->texinfo;

    s = DotProduct(mid, tex->vecs[0]) + tex->vecs[0][3];
    t = DotProduct(mid, tex->vecs[1]) + tex->vecs[1][3];
    ;

    if (s < surf->texturemins[0] || t < surf->texturemins[1])
      continue;

    ds = s - surf->texturemins[0];
    dt = t - surf->texturemins[1];

    if (ds > surf->extents[0] || dt > surf->extents[1])
      continue;

    if (!surf->samples)
      return 0;

    ds >>= 4;
    dt >>= 4;

    lightmap = surf->samples;
    r = 0;
    if (lightmap) {

      lightmap += dt * ((surf->extents[0] >> 4) + 1) + ds;

      for (maps = 0; maps < MAXLIGHTMAPS && surf->styles[maps] != 255; maps++) {
        scale = stylevalue[surf->styles[maps]];
        r += *lightmap * scale;
        lightmap +=
            ((surf->extents[0] >> 4) + 1) * ((surf->extents[1] >> 4) + 1);
      }

      r >>= 8;
    }

    return r;
  }

  // go down back side
  return Ref_RecursiveLightPoint(node->children[!side], mid, end, surfaces,
                                 stylevalue);
}

int Ref_R_LightPoint(vec3_t p, mnode_t *nodes, msurface_t *surfaces,
                     int *stylevalue, int has_lightdata, int ambientlight) {
  vec3_t end;
  int r;

  if (!has_lightdata)
    return 255;

  end[0] = p[0];
  end[1] = p[1];
  end[2] = p[2] - 2048;

  r = Ref_RecursiveLightPoint(nodes, p, end, surfaces, stylevalue);

  if (r == -1)
    r = 0;

  if (r < ambientlight)
    r = ambientlight;

  return r;
}
