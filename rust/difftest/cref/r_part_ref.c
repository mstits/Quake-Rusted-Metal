// Frozen verbatim copy of the r_part.c cores (R_ClearParticles,
// R_EntityParticles, the effect spawners, R_RocketTrail, R_DrawParticles)
// for the differential harness, compared bit-for-bit against
// quakecore::r_part. The only adaptations: the globals the originals used
// (cl.time, cl.oldtime, sv_gravity.value, particles/r_numparticles, the
// active_particles/free_particles list heads, avelocities, R_RocketTrail's
// static tracercount) are passed as parameters, and R_DrawParticles' call to
// MQ_AddParticle stages into caller-provided arrays (same append+cast,
// mirroring mq_particles.c) so the test can record the active-list order.
// Every expression is otherwise unchanged. rand() is the process-wide libc
// rand(): the harness srand()s the same seed before the C and Rust passes so
// both consume identical streams — any call-count or call-order divergence in
// the port shows up as a bit mismatch.

#include "quakedef.h"
#include <stdlib.h>

static int ramp1[8] = {0x6f, 0x6d, 0x6b, 0x69, 0x67, 0x65, 0x63, 0x61};
static int ramp2[8] = {0x6f, 0x6e, 0x6d, 0x6c, 0x6b, 0x6a, 0x68, 0x66};
static int ramp3[8] = {0x6d, 0x6b, 6, 5, 4, 3};

#define NUMVERTEXNORMALS 162
static float r_avertexnormals[NUMVERTEXNORMALS][3] = {
#include "anorms.h"
};
static float beamlength = 16;

void Ref_R_ClearParticles(particle_t *particles, int r_numparticles,
                          particle_t **active_particles,
                          particle_t **free_particles) {
  int i;

  *free_particles = &particles[0];
  *active_particles = NULL;

  for (i = 0; i < r_numparticles; i++)
    particles[i].next = &particles[i + 1];
  particles[r_numparticles - 1].next = NULL;
}

void Ref_R_EntityParticles(vec3_t ent_origin, double cl_time,
                           vec3_t *avelocities, particle_t **active_particles,
                           particle_t **free_particles) {
  int i;
  particle_t *p;
  float angle;
  float sr, sp, sy, cr, cp, cy;
  vec3_t forward;
  float dist;

  dist = 64;

  if (!avelocities[0][0]) {
    for (i = 0; i < NUMVERTEXNORMALS * 3; i++)
      avelocities[0][i] = (rand() & 255) * 0.01;
  }

  for (i = 0; i < NUMVERTEXNORMALS; i++) {
    angle = cl_time * avelocities[i][0];
    sy = sin(angle);
    cy = cos(angle);
    angle = cl_time * avelocities[i][1];
    sp = sin(angle);
    cp = cos(angle);
    angle = cl_time * avelocities[i][2];
    sr = sin(angle);
    cr = cos(angle);
    (void)sr;
    (void)cr;

    forward[0] = cp * cy;
    forward[1] = cp * sy;
    forward[2] = -sp;

    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    p->die = cl_time + 0.01;
    p->color = 0x6f;
    p->type = pt_explode;

    p->org[0] =
        ent_origin[0] + r_avertexnormals[i][0] * dist + forward[0] * beamlength;
    p->org[1] =
        ent_origin[1] + r_avertexnormals[i][1] * dist + forward[1] * beamlength;
    p->org[2] =
        ent_origin[2] + r_avertexnormals[i][2] * dist + forward[2] * beamlength;
  }
}

void Ref_R_ParticleExplosion(vec3_t org, double cl_time,
                             particle_t **active_particles,
                             particle_t **free_particles) {
  int i, j;
  particle_t *p;

  for (i = 0; i < 1024; i++) {
    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    p->die = cl_time + 5;
    p->color = ramp1[0];
    p->ramp = rand() & 3;
    if (i & 1) {
      p->type = pt_explode;
      for (j = 0; j < 3; j++) {
        p->org[j] = org[j] + ((rand() % 32) - 16);
        p->vel[j] = (rand() % 512) - 256;
      }
    } else {
      p->type = pt_explode2;
      for (j = 0; j < 3; j++) {
        p->org[j] = org[j] + ((rand() % 32) - 16);
        p->vel[j] = (rand() % 512) - 256;
      }
    }
  }
}

void Ref_R_ParticleExplosion2(vec3_t org, int colorStart, int colorLength,
                              double cl_time, particle_t **active_particles,
                              particle_t **free_particles) {
  int i, j;
  particle_t *p;
  int colorMod = 0;

  for (i = 0; i < 512; i++) {
    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    p->die = cl_time + 0.3;
    p->color = colorStart + (colorMod % colorLength);
    colorMod++;

    p->type = pt_blob;
    for (j = 0; j < 3; j++) {
      p->org[j] = org[j] + ((rand() % 32) - 16);
      p->vel[j] = (rand() % 512) - 256;
    }
  }
}

void Ref_R_BlobExplosion(vec3_t org, double cl_time,
                         particle_t **active_particles,
                         particle_t **free_particles) {
  int i, j;
  particle_t *p;

  for (i = 0; i < 1024; i++) {
    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    p->die = cl_time + 1 + (rand() & 8) * 0.05;

    if (i & 1) {
      p->type = pt_blob;
      p->color = 66 + rand() % 6;
      for (j = 0; j < 3; j++) {
        p->org[j] = org[j] + ((rand() % 32) - 16);
        p->vel[j] = (rand() % 512) - 256;
      }
    } else {
      p->type = pt_blob2;
      p->color = 150 + rand() % 6;
      for (j = 0; j < 3; j++) {
        p->org[j] = org[j] + ((rand() % 32) - 16);
        p->vel[j] = (rand() % 512) - 256;
      }
    }
  }
}

void Ref_R_RunParticleEffect(vec3_t org, vec3_t dir, int color, int count,
                             double cl_time, particle_t **active_particles,
                             particle_t **free_particles) {
  int i, j;
  particle_t *p;

  for (i = 0; i < count; i++) {
    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    if (count == 1024) { // rocket explosion
      p->die = cl_time + 5;
      p->color = ramp1[0];
      p->ramp = rand() & 3;
      if (i & 1) {
        p->type = pt_explode;
        for (j = 0; j < 3; j++) {
          p->org[j] = org[j] + ((rand() % 32) - 16);
          p->vel[j] = (rand() % 512) - 256;
        }
      } else {
        p->type = pt_explode2;
        for (j = 0; j < 3; j++) {
          p->org[j] = org[j] + ((rand() % 32) - 16);
          p->vel[j] = (rand() % 512) - 256;
        }
      }
    } else {
      p->die = cl_time + 0.1 * (rand() % 5);
      p->color = (color & ~7) + (rand() & 7);
      p->type = pt_slowgrav;
      for (j = 0; j < 3; j++) {
        p->org[j] = org[j] + ((rand() & 15) - 8);
        p->vel[j] = dir[j] * 15; // + (rand()%300)-150;
      }
    }
  }
}

void Ref_R_LavaSplash(vec3_t org, double cl_time,
                      particle_t **active_particles,
                      particle_t **free_particles) {
  int i, j, k;
  particle_t *p;
  float vel;
  vec3_t dir;

  for (i = -16; i < 16; i++)
    for (j = -16; j < 16; j++)
      for (k = 0; k < 1; k++) {
        if (!*free_particles)
          return;
        p = *free_particles;
        *free_particles = p->next;
        p->next = *active_particles;
        *active_particles = p;

        p->die = cl_time + 2 + (rand() & 31) * 0.02;
        p->color = 224 + (rand() & 7);
        p->type = pt_slowgrav;

        dir[0] = j * 8 + (rand() & 7);
        dir[1] = i * 8 + (rand() & 7);
        dir[2] = 256;

        p->org[0] = org[0] + dir[0];
        p->org[1] = org[1] + dir[1];
        p->org[2] = org[2] + (rand() & 63);

        VectorNormalize(dir);
        vel = 50 + (rand() & 63);
        VectorScale(dir, vel, p->vel);
      }
}

void Ref_R_TeleportSplash(vec3_t org, double cl_time,
                          particle_t **active_particles,
                          particle_t **free_particles) {
  int i, j, k;
  particle_t *p;
  float vel;
  vec3_t dir;

  for (i = -16; i < 16; i += 4)
    for (j = -16; j < 16; j += 4)
      for (k = -24; k < 32; k += 4) {
        if (!*free_particles)
          return;
        p = *free_particles;
        *free_particles = p->next;
        p->next = *active_particles;
        *active_particles = p;

        p->die = cl_time + 0.2 + (rand() & 7) * 0.02;
        p->color = 7 + (rand() & 7);
        p->type = pt_slowgrav;

        dir[0] = j * 8;
        dir[1] = i * 8;
        dir[2] = k * 8;

        p->org[0] = org[0] + i + (rand() & 3);
        p->org[1] = org[1] + j + (rand() & 3);
        p->org[2] = org[2] + k + (rand() & 3);

        VectorNormalize(dir);
        vel = 50 + (rand() & 63);
        VectorScale(dir, vel, p->vel);
      }
}

void Ref_R_RocketTrail(vec3_t start, vec3_t end, int type, double cl_time,
                       int *tracercount, particle_t **active_particles,
                       particle_t **free_particles) {
  vec3_t vec;
  float len;
  int j;
  particle_t *p;
  int dec;

  VectorSubtract(end, start, vec);
  len = VectorNormalize(vec);
  if (type < 128)
    dec = 3;
  else {
    dec = 1;
    type -= 128;
  }

  while (len > 0) {
    len -= dec;

    if (!*free_particles)
      return;
    p = *free_particles;
    *free_particles = p->next;
    p->next = *active_particles;
    *active_particles = p;

    VectorCopy(vec3_origin, p->vel);
    p->die = cl_time + 2;

    switch (type) {
    case 0: // rocket trail
      p->ramp = (rand() & 3);
      p->color = ramp3[(int)p->ramp];
      p->type = pt_fire;
      for (j = 0; j < 3; j++)
        p->org[j] = start[j] + ((rand() % 6) - 3);
      break;

    case 1: // smoke smoke
      p->ramp = (rand() & 3) + 2;
      p->color = ramp3[(int)p->ramp];
      p->type = pt_fire;
      for (j = 0; j < 3; j++)
        p->org[j] = start[j] + ((rand() % 6) - 3);
      break;

    case 2: // blood
      p->type = pt_grav;
      p->color = 67 + (rand() & 3);
      for (j = 0; j < 3; j++)
        p->org[j] = start[j] + ((rand() % 6) - 3);
      break;

    case 3:
    case 5: // tracer
      p->die = cl_time + 0.5;
      p->type = pt_static;
      if (type == 3)
        p->color = 52 + ((*tracercount & 4) << 1);
      else
        p->color = 230 + ((*tracercount & 4) << 1);

      (*tracercount)++;

      VectorCopy(start, p->org);
      if (*tracercount & 1) {
        p->vel[0] = 30 * vec[1];
        p->vel[1] = 30 * -vec[0];
      } else {
        p->vel[0] = 30 * -vec[1];
        p->vel[1] = 30 * vec[0];
      }
      break;

    case 4: // slight blood
      p->type = pt_grav;
      p->color = 67 + (rand() & 3);
      for (j = 0; j < 3; j++)
        p->org[j] = start[j] + ((rand() % 6) - 3);
      len -= 3;
      break;

    case 6: // voor trail
      p->color = 9 * 16 + 8 + (rand() & 3);
      p->type = pt_static;
      p->die = cl_time + 0.3;
      for (j = 0; j < 3; j++)
        p->org[j] = start[j] + ((rand() & 15) - 8);
      break;
    }

    VectorAdd(start, vec, start);
  }
}

void Ref_R_DrawParticles(double cl_time, double cl_oldtime,
                         float sv_gravity_value, particle_t **active_particles,
                         particle_t **free_particles, float (*out_org)[3],
                         unsigned char *out_color, int *out_count,
                         int out_max) {
  particle_t *p, *kill;
  float grav;
  int i;
  float time2, time3;
  float time1;
  float dvel;
  float frametime;

  frametime = cl_time - cl_oldtime;
  time3 = frametime * 15;
  time2 = frametime * 10; // 15;
  time1 = frametime * 5;
  grav = frametime * sv_gravity_value * 0.05;
  dvel = 4 * frametime;

  for (;;) {
    kill = *active_particles;
    if (kill && kill->die < cl_time) {
      *active_particles = kill->next;
      kill->next = *free_particles;
      *free_particles = kill;
      continue;
    }
    break;
  }

  for (p = *active_particles; p; p = p->next) {
    for (;;) {
      kill = p->next;
      if (kill && kill->die < cl_time) {
        p->next = kill->next;
        kill->next = *free_particles;
        *free_particles = kill;
        continue;
      }
      break;
    }

    // Stage for the Metal point-sprite pass — MQ_AddParticle's append+cast,
    // into the harness's arrays.
    if (*out_count < out_max) {
      out_org[*out_count][0] = p->org[0];
      out_org[*out_count][1] = p->org[1];
      out_org[*out_count][2] = p->org[2];
      out_color[*out_count] = (unsigned char)p->color;
      (*out_count)++;
    }

    p->org[0] += p->vel[0] * frametime;
    p->org[1] += p->vel[1] * frametime;
    p->org[2] += p->vel[2] * frametime;

    switch (p->type) {
    case pt_static:
      break;
    case pt_fire:
      p->ramp += time1;
      if (p->ramp >= 6)
        p->die = -1;
      else
        p->color = ramp3[(int)p->ramp];
      p->vel[2] += grav;
      break;

    case pt_explode:
      p->ramp += time2;
      if (p->ramp >= 8)
        p->die = -1;
      else
        p->color = ramp1[(int)p->ramp];
      for (i = 0; i < 3; i++)
        p->vel[i] += p->vel[i] * dvel;
      p->vel[2] -= grav;
      break;

    case pt_explode2:
      p->ramp += time3;
      if (p->ramp >= 8)
        p->die = -1;
      else
        p->color = ramp2[(int)p->ramp];
      for (i = 0; i < 3; i++)
        p->vel[i] -= p->vel[i] * frametime;
      p->vel[2] -= grav;
      break;

    case pt_blob:
      for (i = 0; i < 3; i++)
        p->vel[i] += p->vel[i] * dvel;
      p->vel[2] -= grav;
      break;

    case pt_blob2:
      for (i = 0; i < 2; i++)
        p->vel[i] -= p->vel[i] * dvel;
      p->vel[2] -= grav;
      break;

    case pt_grav:
    case pt_slowgrav:
      p->vel[2] -= grav;
      break;
    }
  }
}
