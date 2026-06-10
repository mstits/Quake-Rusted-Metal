// Frozen verbatim copies of the r_main.c pure cores (R_SetVrect,
// R_ViewChanged's projection/scale/screen-edge computation, R_InitTextures'
// checkerboard builder) for the differential harness, compared bit-for-bit
// against quakecore::r_main. Adaptation: the globals the originals read
// (scr_viewsize/cl.intermission/lcd_x, scr_fov, the r_aliastrans* cvars) are
// parameters, and R_ViewChanged's file-scope outputs (xcenter/xscale/...,
// screenedge normals, r_aliastransition/r_resfudge, the fov flag) land in a
// caller-provided flat float[32] with the same layout the Rust core uses.

#include "quakedef.h"

#define REF_XCENTERING (1.0 / 2.0)
#define REF_YCENTERING (1.0 / 2.0)
#define REF_ALIASUVSCALE 1.0

void Ref_R_SetVrect(vrect_t *pvrectin, vrect_t *pvrect, int lineadj,
                    float viewsize, int intermission, int lcd_x_on) {
  int h;
  float size;

  size = viewsize > 100 ? 100 : viewsize;
  if (intermission) {
    size = 100;
    lineadj = 0;
  }
  size /= 100;

  h = pvrectin->height - lineadj;
  pvrect->width = pvrectin->width * size;
  if (pvrect->width < 96) {
    size = 96.0 / pvrectin->width;
    pvrect->width = 96; // min for icons
  }
  pvrect->width &= ~7;
  pvrect->height = pvrectin->height * size;
  if (pvrect->height > pvrectin->height - lineadj)
    pvrect->height = pvrectin->height - lineadj;

  pvrect->height &= ~1;

  pvrect->x = (pvrectin->width - pvrect->width) / 2;
  pvrect->y = (h - pvrect->height) / 2;

  {
    if (lcd_x_on) {
      pvrect->y >>= 1;
      pvrect->height >>= 1;
    }
  }
}

void Ref_R_ViewChanged(refdef_t *rd, vrect_t *pvrect, int lineadj, float aspect,
                       float viewsize, int intermission, int lcd_x_on,
                       float fov, float aliastransbase, float aliastransadj,
                       float *out) {
  int i;
  float res_scale;
  float pixelAspect, screenAspect, verticalFieldOfView, xOrigin, yOrigin;
  float xcenter, ycenter, xscale, yscale, xscaleinv, yscaleinv;
  float xscaleshrink, yscaleshrink;
  float aliasxscale, aliasyscale, aliasxcenter, aliasycenter;
  float r_aliastransition, r_resfudge;
  mplane_t screenedge[4];

  Ref_R_SetVrect(pvrect, &rd->vrect, lineadj, viewsize, intermission, lcd_x_on);

  rd->horizontalFieldOfView = 2.0 * tan(rd->fov_x / 360 * M_PI);
  rd->fvrectx = (float)rd->vrect.x;
  rd->fvrectx_adj = (float)rd->vrect.x - 0.5;
  rd->vrect_x_adj_shift20 = (rd->vrect.x << 20) + (1 << 19) - 1;
  rd->fvrecty = (float)rd->vrect.y;
  rd->fvrecty_adj = (float)rd->vrect.y - 0.5;
  rd->vrectright = rd->vrect.x + rd->vrect.width;
  rd->vrectright_adj_shift20 = (rd->vrectright << 20) + (1 << 19) - 1;
  rd->fvrectright = (float)rd->vrectright;
  rd->fvrectright_adj = (float)rd->vrectright - 0.5;
  rd->vrectrightedge = (float)rd->vrectright - 0.99;
  rd->vrectbottom = rd->vrect.y + rd->vrect.height;
  rd->fvrectbottom = (float)rd->vrectbottom;
  rd->fvrectbottom_adj = (float)rd->vrectbottom - 0.5;

  rd->aliasvrect.x = (int)(rd->vrect.x * REF_ALIASUVSCALE);
  rd->aliasvrect.y = (int)(rd->vrect.y * REF_ALIASUVSCALE);
  rd->aliasvrect.width = (int)(rd->vrect.width * REF_ALIASUVSCALE);
  rd->aliasvrect.height = (int)(rd->vrect.height * REF_ALIASUVSCALE);
  rd->aliasvrectright = rd->aliasvrect.x + rd->aliasvrect.width;
  rd->aliasvrectbottom = rd->aliasvrect.y + rd->aliasvrect.height;

  pixelAspect = aspect;
  xOrigin = rd->xOrigin;
  yOrigin = rd->yOrigin;

  screenAspect = rd->vrect.width * pixelAspect / rd->vrect.height;

  verticalFieldOfView = rd->horizontalFieldOfView / screenAspect;

  xcenter = ((float)rd->vrect.width * REF_XCENTERING) + rd->vrect.x - 0.5;
  aliasxcenter = xcenter * REF_ALIASUVSCALE;
  ycenter = ((float)rd->vrect.height * REF_YCENTERING) + rd->vrect.y - 0.5;
  aliasycenter = ycenter * REF_ALIASUVSCALE;

  xscale = rd->vrect.width / rd->horizontalFieldOfView;
  aliasxscale = xscale * REF_ALIASUVSCALE;
  xscaleinv = 1.0 / xscale;
  yscale = xscale * pixelAspect;
  aliasyscale = yscale * REF_ALIASUVSCALE;
  yscaleinv = 1.0 / yscale;
  xscaleshrink = (rd->vrect.width - 6) / rd->horizontalFieldOfView;
  yscaleshrink = xscaleshrink * pixelAspect;

  // left side clip
  screenedge[0].normal[0] = -1.0 / (xOrigin * rd->horizontalFieldOfView);
  screenedge[0].normal[1] = 0;
  screenedge[0].normal[2] = 1;

  // right side clip
  screenedge[1].normal[0] = 1.0 / ((1.0 - xOrigin) * rd->horizontalFieldOfView);
  screenedge[1].normal[1] = 0;
  screenedge[1].normal[2] = 1;

  // top side clip
  screenedge[2].normal[0] = 0;
  screenedge[2].normal[1] = -1.0 / (yOrigin * verticalFieldOfView);
  screenedge[2].normal[2] = 1;

  // bottom side clip
  screenedge[3].normal[0] = 0;
  screenedge[3].normal[1] = 1.0 / ((1.0 - yOrigin) * verticalFieldOfView);
  screenedge[3].normal[2] = 1;

  for (i = 0; i < 4; i++)
    VectorNormalize(screenedge[i].normal);

  res_scale = sqrt((double)(rd->vrect.width * rd->vrect.height) /
                   (320.0 * 152.0)) *
              (2.0 / rd->horizontalFieldOfView);
  r_aliastransition = aliastransbase * res_scale;
  r_resfudge = aliastransadj * res_scale;

  out[0] = xcenter;
  out[1] = ycenter;
  out[2] = xscale;
  out[3] = yscale;
  out[4] = xscaleinv;
  out[5] = yscaleinv;
  out[6] = xscaleshrink;
  out[7] = yscaleshrink;
  out[8] = aliasxscale;
  out[9] = aliasyscale;
  out[10] = aliasxcenter;
  out[11] = aliasycenter;
  out[12] = pixelAspect;
  out[13] = screenAspect;
  out[14] = verticalFieldOfView;
  out[15] = xOrigin;
  out[16] = yOrigin;
  out[17] = r_aliastransition;
  out[18] = r_resfudge;
  out[19] = fov <= 90.0 ? 0.0f : 1.0f;
  for (i = 0; i < 4; i++) {
    out[20 + i * 3 + 0] = screenedge[i].normal[0];
    out[20 + i * 3 + 1] = screenedge[i].normal[1];
    out[20 + i * 3 + 2] = screenedge[i].normal[2];
  }
}

void Ref_R_InitTextures(byte *dest) {
  int x, y, m;
  byte *p;
  texture_t *tex = (texture_t *)dest;

  tex->width = tex->height = 16;
  tex->offsets[0] = sizeof(texture_t);
  tex->offsets[1] = tex->offsets[0] + 16 * 16;
  tex->offsets[2] = tex->offsets[1] + 8 * 8;
  tex->offsets[3] = tex->offsets[2] + 4 * 4;

  for (m = 0; m < 4; m++) {
    p = dest + tex->offsets[m];
    for (y = 0; y < (16 >> m); y++)
      for (x = 0; x < (16 >> m); x++) {
        if ((y < (8 >> m)) ^ (x < (8 >> m)))
          *p++ = 0;
        else
          *p++ = 0xff;
      }
  }
}
