// mq_sprites — CPU->GPU bridge for the Metal/RTX sprite render pass.
//
// Mirrors mq_particles. The software rasterizer path (R_DrawSprite ->
// D_DrawSprite) splats texture-mapped, alpha-keyed billboards (explosions,
// bubbles, glows) into the 8bpp framebuffer. When the path tracer is active
// that framebuffer is the HUD/overlay layer, not the lit scene, so sprites
// drawn there would float over the RT image with no depth relationship to it.
// Instead R_DrawSprite stages the world-space quad here each frame and
// vid_metal.cpp draws each one as a camera-projected textured quad into
// _pRTOutputTexture, depth-tested against the path tracer's depth buffer.

#ifndef MQ_SPRITES_H
#define MQ_SPRITES_H

#define MQ_MAX_SPRITES 256

#ifdef __cplusplus
extern "C" {
#endif

// One staged sprite billboard. `corner` is the world-space quad, ordered to
// match the UVs the Metal pass assigns (see vid_metal.cpp):
//   corner[0] = bottom-left  (UV 0,1)
//   corner[1] = top-left     (UV 0,0)
//   corner[2] = top-right    (UV 1,0)
//   corner[3] = bottom-right (UV 1,1)
// `frame` is the mspriteframe_t* used as the texture-cache key (stable after
// model load). `pixels` is the indexed (8bpp palette) texel data, width*height.
typedef struct {
    float                corner[4][3];
    const void          *frame;
    const unsigned char *pixels;
    int                  width;
    int                  height;
} mq_sprite_t;

extern mq_sprite_t mq_sprites[MQ_MAX_SPRITES];
extern int         mq_sprite_count;

void MQ_ClearSprites(void);
void MQ_AddSprite(const float corner[4][3], const void *frame,
                  const unsigned char *pixels, int width, int height);

#ifdef __cplusplus
}
#endif

#endif // MQ_SPRITES_H
