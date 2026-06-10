// mq_sprites — CPU side of the Metal/RTX sprite bridge. See mq_sprites.h.
//
// Single-producer / single-consumer per frame: R_DrawSprite (main thread)
// appends one billboard per visible sprite entity, and the Metal renderer
// reads the snapshot when it builds the sprite quads. No locking is needed
// because both run on the same thread within one VID_Update cycle. The list is
// cleared once per frame before the sprite/entity loop walks the visedicts.

#include "mq_sprites.h"

mq_sprite_t mq_sprites[MQ_MAX_SPRITES];
int         mq_sprite_count = 0;

void MQ_ClearSprites(void)
{
    mq_sprite_count = 0;
}

void MQ_AddSprite(const float corner[4][3], const void *frame,
                  const unsigned char *pixels, int width, int height)
{
    int c, k;

    if (mq_sprite_count >= MQ_MAX_SPRITES)
        return;

    mq_sprite_t *s = &mq_sprites[mq_sprite_count];
    for (c = 0; c < 4; c++)
        for (k = 0; k < 3; k++)
            s->corner[c][k] = corner[c][k];
    s->frame  = frame;
    s->pixels = pixels;
    s->width  = width;
    s->height = height;
    mq_sprite_count++;
}
