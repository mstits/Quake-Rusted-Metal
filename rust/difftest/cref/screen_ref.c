// Frozen C reference for screen.c's CalcFov (verbatim, minus the Sys_Error guard
// which the test avoids by fuzzing valid fov), so quakecore::screen::calc_fov can
// be diff-tested bit-for-bit. tan/atan/M_PI from libm.
#include <math.h>

float screenref_calc_fov(float fov_x, float width, float height) {
    float a, x;
    x = width / tan(fov_x / 360 * M_PI);
    a = atan(height / x);
    a = a * 360 / M_PI;
    return a;
}

// WritePCXfile's encoder, frozen from screen.c (struct + packing verbatim; the
// Hunk alloc + COM_WriteFile dropped, the caller passes a pre-zeroed buffer).
#include <string.h>
typedef struct {
    char manufacturer, version, encoding, bits_per_pixel;
    unsigned short xmin, ymin, xmax, ymax;
    unsigned short hres, vres;
    unsigned char palette[48];
    char reserved, color_planes;
    unsigned short bytes_per_line, palette_type;
    char filler[58];
    unsigned char data;
} pcx_t;
static short pcx_LittleShort(short l) { return l; }

int screenref_pcx_encode(const unsigned char *data, int width, int height, int rowbytes,
                         const unsigned char *palette, unsigned char *out) {
    pcx_t *pcx = (pcx_t *)out;
    unsigned char *pack;
    int i, j;
    pcx->manufacturer = 0x0a;
    pcx->version = 5;
    pcx->encoding = 1;
    pcx->bits_per_pixel = 8;
    pcx->xmin = 0; pcx->ymin = 0;
    pcx->xmax = pcx_LittleShort((short)(width - 1));
    pcx->ymax = pcx_LittleShort((short)(height - 1));
    pcx->hres = pcx_LittleShort((short)width);
    pcx->vres = pcx_LittleShort((short)height);
    memset(pcx->palette, 0, sizeof(pcx->palette));
    pcx->color_planes = 1;
    pcx->bytes_per_line = pcx_LittleShort((short)width);
    pcx->palette_type = pcx_LittleShort(2);
    memset(pcx->filler, 0, sizeof(pcx->filler));
    pack = &pcx->data;
    for (i = 0; i < height; i++) {
        for (j = 0; j < width; j++) {
            if ((*data & 0xc0) != 0xc0) *pack++ = *data++;
            else { *pack++ = 0xc1; *pack++ = *data++; }
        }
        data += rowbytes - width;
    }
    *pack++ = 0x0c;
    for (i = 0; i < 768; i++) *pack++ = *palette++;
    return pack - (unsigned char *)pcx;
}
