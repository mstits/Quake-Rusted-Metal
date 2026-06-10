// mq_particles — CPU side of the Metal/RTX particle bridge. See mq_particles.h.
//
// Single-producer / single-consumer per frame: R_DrawParticles (main thread)
// clears the list, appends every live particle, and the Metal renderer reads
// the snapshot when it builds the particle vertex buffer. No locking is needed
// because both run on the same thread within one VID_Update cycle.

#include "mq_particles.h"

float         mq_part_org[MQ_MAX_PARTICLES][3];
unsigned char mq_part_color[MQ_MAX_PARTICLES];
int           mq_part_count = 0;

void MQ_ClearParticles(void)
{
    mq_part_count = 0;
}

void MQ_AddParticle(const float *org, unsigned char color)
{
    if (mq_part_count >= MQ_MAX_PARTICLES)
        return;
    mq_part_org[mq_part_count][0] = org[0];
    mq_part_org[mq_part_count][1] = org[1];
    mq_part_org[mq_part_count][2] = org[2];
    mq_part_color[mq_part_count]  = color;
    mq_part_count++;
}
