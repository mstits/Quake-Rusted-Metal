// mq_particles — CPU->GPU bridge for the Metal/RTX particle render pass.
//
// The software rasterizer path (D_DrawParticle) splats particles into the
// 8bpp framebuffer. When the path tracer is active that framebuffer is the
// HUD/overlay layer, not the lit scene, so particles drawn there would float
// over the RT image with no depth relationship to it. Instead R_DrawParticles
// stages the live particle set here each frame and vid_metal.cpp draws them as
// camera-projected points into _pRTOutputTexture, depth-tested against the
// path tracer's depth buffer.

#ifndef MQ_PARTICLES_H
#define MQ_PARTICLES_H

#define MQ_MAX_PARTICLES 8192

#ifdef __cplusplus
extern "C" {
#endif

extern float         mq_part_org[MQ_MAX_PARTICLES][3];
extern unsigned char mq_part_color[MQ_MAX_PARTICLES];
extern int           mq_part_count;

void MQ_ClearParticles(void);
void MQ_AddParticle(const float *org, unsigned char color);

#ifdef __cplusplus
}
#endif

#endif // MQ_PARTICLES_H
