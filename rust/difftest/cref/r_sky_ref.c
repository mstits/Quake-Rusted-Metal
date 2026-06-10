/* Frozen verbatim copy of the LIVE r_sky.c cores (R_InitSky, R_SetSkyFrame)
 * for the differential harness, compared bit-for-bit against
 * quakecore::r_sky. The only adaptation: the globals the originals read
 * ((byte*)mt + mt->offsets[0], the newsky/bottomsky/bottommask buffers,
 * cl.time, iskyspeed/iskyspeed2) are passed as parameters; every expression
 * is otherwise unchanged. The dead compositors (R_MakeSky, R_GenSkyTile,
 * R_GenSkyTile16) were deleted with the file, not ported, so they have no
 * reference here. */

#include "quakedef.h"

/*
=============
Ref_R_InitSky

A sky texture is 256*128, with the right side being a masked overlay
==============
*/
void Ref_R_InitSky(byte *src, byte *newsky, byte *bottomsky,
                   byte *bottommask) {
  int i, j;

  for (i = 0; i < 128; i++) {
    for (j = 0; j < 128; j++) {
      newsky[(i * 256) + j + 128] = src[i * 256 + j + 128];
    }
  }

  for (i = 0; i < 128; i++) {
    for (j = 0; j < 131; j++) {
      if (src[i * 256 + (j & 0x7F)]) {
        bottomsky[(i * 131) + j] = src[i * 256 + (j & 0x7F)];
        bottommask[(i * 131) + j] = 0;
      } else {
        bottomsky[(i * 131) + j] = 0;
        bottommask[(i * 131) + j] = 0xff;
      }
    }
  }
}

/*
=============
Ref_R_SetSkyFrame
==============
*/
void Ref_R_SetSkyFrame(double cltime, int iskyspeed, int iskyspeed2,
                       float *out_skyspeed, float *out_skyspeed2,
                       float *out_skytime) {
  int g, s1, s2;
  float temp;
  float skyspeed, skyspeed2, skytime;

  skyspeed = iskyspeed;
  skyspeed2 = iskyspeed2;

  g = GreatestCommonDivisor(iskyspeed, iskyspeed2);
  s1 = iskyspeed / g;
  s2 = iskyspeed2 / g;
  temp = SKYSIZE * s1 * s2;

  skytime = cltime - ((int)(cltime / temp) * temp);

  *out_skyspeed = skyspeed;
  *out_skyspeed2 = skyspeed2;
  *out_skytime = skytime;
}
