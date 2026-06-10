//! Port of r_part.c — the particle system: the fixed pool with its free/active
//! linked lists, the effect spawners (explosions, splashes, trails), and the
//! per-frame physics walk that also stages live particles for the Metal
//! point-sprite pass. Second slice of the render front-end
//! (RASTERIZER_FRONTEND_DECISION.md Option A), ported parity-first: the cores
//! below take their inputs explicitly (no globals) so rust/difftest can drive
//! the frozen C (cref/r_part_ref.c) and this code over identical libc rand()
//! streams and compare every particle bit-for-bit, including list order. The
//! engine entry points are thin `#[no_mangle]` wrappers over the same globals
//! the C read.
//!
//! Determinism contract: every rand() here is the process-wide libc rand() —
//! NOT a Rust RNG — called in exactly the order and count the C did, so a
//! running game stays byte-exact against the C engine (other modules share
//! the same stream). The free/active lists keep C's exact splice order: which
//! particle is recycled when the pool is full is observable.
//!
//! Float discipline: every expression keeps C's evaluation shape under
//! -ffp-contract=off (f64 where C promoted to double, f32 elsewhere; no fused
//! ops, same order), and C's float-to-int assignments are truncating casts.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::particle_t;
use crate::math::VectorNormalize;
use core::ffi::c_int;

// ptype_t (d_iface.h) — bindgen mirrors the enum as c_uint constants.
use crate::ffi::{
    ptype_t_pt_blob as pt_blob, ptype_t_pt_blob2 as pt_blob2, ptype_t_pt_explode as pt_explode,
    ptype_t_pt_explode2 as pt_explode2, ptype_t_pt_fire as pt_fire, ptype_t_pt_grav as pt_grav,
    ptype_t_pt_slowgrav as pt_slowgrav, ptype_t_pt_static as pt_static,
};

extern "C" {
    /// libc rand() — the shared engine-wide stream (see module docs).
    fn rand() -> c_int;
}

pub const NUMVERTEXNORMALS: usize = 162;

const RAMP1: [c_int; 8] = [0x6f, 0x6d, 0x6b, 0x69, 0x67, 0x65, 0x63, 0x61];
const RAMP2: [c_int; 8] = [0x6f, 0x6e, 0x6d, 0x6c, 0x6b, 0x6a, 0x68, 0x66];
// C wrote `int ramp3[8] = {0x6d, 0x6b, 6, 5, 4, 3}` — trailing two zero-fill.
const RAMP3: [c_int; 8] = [0x6d, 0x6b, 6, 5, 4, 3, 0, 0];

/// C indexed the ramp tables with `(int)p->ramp` straight off a float. The
/// guards in the callers keep the index in range whenever ramp >= 0; a
/// negative ramp (possible only under a backwards frametime) was a benign
/// out-of-bounds read in C — mirrored here as a 0 instead of a panic.
#[inline]
fn ramp_color(table: &[c_int; 8], ramp: f32) -> f32 {
    let idx = ramp as c_int;
    table.get(idx as usize).copied().unwrap_or(0) as f32
}

/// `beamlength` from r_part.c (never written after init).
const BEAMLENGTH: f32 = 16.0;

/// The anorms.h vertex-normal table. R_EntityParticles is its only live
/// consumer (the software alias renderer that shared it is deleted).
#[rustfmt::skip]
pub const R_AVERTEXNORMALS: [[f32; 3]; NUMVERTEXNORMALS] = [
    [-0.525731, 0.000000, 0.850651],
    [-0.442863, 0.238856, 0.864188],
    [-0.295242, 0.000000, 0.955423],
    [-0.309017, 0.500000, 0.809017],
    [-0.162460, 0.262866, 0.951056],
    [0.000000, 0.000000, 1.000000],
    [0.000000, 0.850651, 0.525731],
    [-0.147621, 0.716567, 0.681718],
    [0.147621, 0.716567, 0.681718],
    [0.000000, 0.525731, 0.850651],
    [0.309017, 0.500000, 0.809017],
    [0.525731, 0.000000, 0.850651],
    [0.295242, 0.000000, 0.955423],
    [0.442863, 0.238856, 0.864188],
    [0.162460, 0.262866, 0.951056],
    [-0.681718, 0.147621, 0.716567],
    [-0.809017, 0.309017, 0.500000],
    [-0.587785, 0.425325, 0.688191],
    [-0.850651, 0.525731, 0.000000],
    [-0.864188, 0.442863, 0.238856],
    [-0.716567, 0.681718, 0.147621],
    [-0.688191, 0.587785, 0.425325],
    [-0.500000, 0.809017, 0.309017],
    [-0.238856, 0.864188, 0.442863],
    [-0.425325, 0.688191, 0.587785],
    [-0.716567, 0.681718, -0.147621],
    [-0.500000, 0.809017, -0.309017],
    [-0.525731, 0.850651, 0.000000],
    [0.000000, 0.850651, -0.525731],
    [-0.238856, 0.864188, -0.442863],
    [0.000000, 0.955423, -0.295242],
    [-0.262866, 0.951056, -0.162460],
    [0.000000, 1.000000, 0.000000],
    [0.000000, 0.955423, 0.295242],
    [-0.262866, 0.951056, 0.162460],
    [0.238856, 0.864188, 0.442863],
    [0.262866, 0.951056, 0.162460],
    [0.500000, 0.809017, 0.309017],
    [0.238856, 0.864188, -0.442863],
    [0.262866, 0.951056, -0.162460],
    [0.500000, 0.809017, -0.309017],
    [0.850651, 0.525731, 0.000000],
    [0.716567, 0.681718, 0.147621],
    [0.716567, 0.681718, -0.147621],
    [0.525731, 0.850651, 0.000000],
    [0.425325, 0.688191, 0.587785],
    [0.864188, 0.442863, 0.238856],
    [0.688191, 0.587785, 0.425325],
    [0.809017, 0.309017, 0.500000],
    [0.681718, 0.147621, 0.716567],
    [0.587785, 0.425325, 0.688191],
    [0.955423, 0.295242, 0.000000],
    [1.000000, 0.000000, 0.000000],
    [0.951056, 0.162460, 0.262866],
    [0.850651, -0.525731, 0.000000],
    [0.955423, -0.295242, 0.000000],
    [0.864188, -0.442863, 0.238856],
    [0.951056, -0.162460, 0.262866],
    [0.809017, -0.309017, 0.500000],
    [0.681718, -0.147621, 0.716567],
    [0.850651, 0.000000, 0.525731],
    [0.864188, 0.442863, -0.238856],
    [0.809017, 0.309017, -0.500000],
    [0.951056, 0.162460, -0.262866],
    [0.525731, 0.000000, -0.850651],
    [0.681718, 0.147621, -0.716567],
    [0.681718, -0.147621, -0.716567],
    [0.850651, 0.000000, -0.525731],
    [0.809017, -0.309017, -0.500000],
    [0.864188, -0.442863, -0.238856],
    [0.951056, -0.162460, -0.262866],
    [0.147621, 0.716567, -0.681718],
    [0.309017, 0.500000, -0.809017],
    [0.425325, 0.688191, -0.587785],
    [0.442863, 0.238856, -0.864188],
    [0.587785, 0.425325, -0.688191],
    [0.688191, 0.587785, -0.425325],
    [-0.147621, 0.716567, -0.681718],
    [-0.309017, 0.500000, -0.809017],
    [0.000000, 0.525731, -0.850651],
    [-0.525731, 0.000000, -0.850651],
    [-0.442863, 0.238856, -0.864188],
    [-0.295242, 0.000000, -0.955423],
    [-0.162460, 0.262866, -0.951056],
    [0.000000, 0.000000, -1.000000],
    [0.295242, 0.000000, -0.955423],
    [0.162460, 0.262866, -0.951056],
    [-0.442863, -0.238856, -0.864188],
    [-0.309017, -0.500000, -0.809017],
    [-0.162460, -0.262866, -0.951056],
    [0.000000, -0.850651, -0.525731],
    [-0.147621, -0.716567, -0.681718],
    [0.147621, -0.716567, -0.681718],
    [0.000000, -0.525731, -0.850651],
    [0.309017, -0.500000, -0.809017],
    [0.442863, -0.238856, -0.864188],
    [0.162460, -0.262866, -0.951056],
    [0.238856, -0.864188, -0.442863],
    [0.500000, -0.809017, -0.309017],
    [0.425325, -0.688191, -0.587785],
    [0.716567, -0.681718, -0.147621],
    [0.688191, -0.587785, -0.425325],
    [0.587785, -0.425325, -0.688191],
    [0.000000, -0.955423, -0.295242],
    [0.000000, -1.000000, 0.000000],
    [0.262866, -0.951056, -0.162460],
    [0.000000, -0.850651, 0.525731],
    [0.000000, -0.955423, 0.295242],
    [0.238856, -0.864188, 0.442863],
    [0.262866, -0.951056, 0.162460],
    [0.500000, -0.809017, 0.309017],
    [0.716567, -0.681718, 0.147621],
    [0.525731, -0.850651, 0.000000],
    [-0.238856, -0.864188, -0.442863],
    [-0.500000, -0.809017, -0.309017],
    [-0.262866, -0.951056, -0.162460],
    [-0.850651, -0.525731, 0.000000],
    [-0.716567, -0.681718, -0.147621],
    [-0.716567, -0.681718, 0.147621],
    [-0.525731, -0.850651, 0.000000],
    [-0.500000, -0.809017, 0.309017],
    [-0.238856, -0.864188, 0.442863],
    [-0.262866, -0.951056, 0.162460],
    [-0.864188, -0.442863, 0.238856],
    [-0.809017, -0.309017, 0.500000],
    [-0.688191, -0.587785, 0.425325],
    [-0.681718, -0.147621, 0.716567],
    [-0.442863, -0.238856, 0.864188],
    [-0.587785, -0.425325, 0.688191],
    [-0.309017, -0.500000, 0.809017],
    [-0.147621, -0.716567, 0.681718],
    [-0.425325, -0.688191, 0.587785],
    [-0.162460, -0.262866, 0.951056],
    [0.442863, -0.238856, 0.864188],
    [0.162460, -0.262866, 0.951056],
    [0.309017, -0.500000, 0.809017],
    [0.147621, -0.716567, 0.681718],
    [0.000000, -0.525731, 0.850651],
    [0.425325, -0.688191, 0.587785],
    [0.587785, -0.425325, 0.688191],
    [0.688191, -0.587785, 0.425325],
    [-0.955423, 0.295242, 0.000000],
    [-0.951056, 0.162460, 0.262866],
    [-1.000000, 0.000000, 0.000000],
    [-0.850651, 0.000000, 0.525731],
    [-0.955423, -0.295242, 0.000000],
    [-0.951056, -0.162460, 0.262866],
    [-0.864188, 0.442863, -0.238856],
    [-0.951056, 0.162460, -0.262866],
    [-0.809017, 0.309017, -0.500000],
    [-0.864188, -0.442863, -0.238856],
    [-0.951056, -0.162460, -0.262866],
    [-0.809017, -0.309017, -0.500000],
    [-0.681718, 0.147621, -0.716567],
    [-0.681718, -0.147621, -0.716567],
    [-0.850651, 0.000000, -0.525731],
    [-0.688191, 0.587785, -0.425325],
    [-0.587785, 0.425325, -0.688191],
    [-0.425325, 0.688191, -0.587785],
    [-0.425325, -0.688191, -0.587785],
    [-0.587785, -0.425325, -0.688191],
    [-0.688191, -0.587785, -0.425325],
];

/// The shared allocation idiom: unlink the head of the free list and push it
/// onto the active list. Returns null when the pool is exhausted (C's
/// `if (!free_particles) return;`).
///
/// # Safety
/// `active`/`free` must point at the list heads of one consistent pool.
#[inline]
unsafe fn alloc_particle(
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) -> *mut particle_t {
    if (*free_particles).is_null() {
        return core::ptr::null_mut();
    }
    let p = *free_particles;
    *free_particles = (*p).next;
    (*p).next = *active_particles;
    *active_particles = p;
    p
}

/// R_ClearParticles core: thread the whole pool onto the free list in index
/// order, empty the active list.
///
/// # Safety
/// `particles` must point at `r_numparticles` (>= 1) writable particle_t.
pub unsafe fn clear_particles(
    particles: *mut particle_t,
    r_numparticles: c_int,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    *free_particles = particles;
    *active_particles = core::ptr::null_mut();

    for i in 0..r_numparticles {
        (*particles.offset(i as isize)).next = particles.offset((i + 1) as isize);
    }
    (*particles.offset((r_numparticles - 1) as isize)).next = core::ptr::null_mut();
}

/// R_EntityParticles core: a swirl of pt_explode tracers around the entity,
/// one per vertex normal. First call lazily seeds `avelocities` from rand()
/// (486 calls — part of the determinism contract).
///
/// # Safety
/// `avelocities` must point at NUMVERTEXNORMALS vec3s; lists as in
/// [`alloc_particle`].
pub unsafe fn entity_particles(
    ent_origin: &[f32; 3],
    cl_time: f64,
    avelocities: *mut [f32; 3],
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    let dist: f32 = 64.0;

    if (*avelocities)[0] == 0.0 {
        // C filled the [162][3] array through a flat float pointer
        let flat = avelocities as *mut f32;
        for i in 0..NUMVERTEXNORMALS * 3 {
            *flat.add(i) = ((rand() & 255) as f64 * 0.01) as f32;
        }
    }

    for i in 0..NUMVERTEXNORMALS {
        let av = &*avelocities.add(i);
        let angle = (cl_time * av[0] as f64) as f32;
        let sy = (angle as f64).sin() as f32;
        let cy = (angle as f64).cos() as f32;
        let angle = (cl_time * av[1] as f64) as f32;
        let sp = (angle as f64).sin() as f32;
        let cp = (angle as f64).cos() as f32;
        // C computes sr/cr from avelocities[i][2] but never uses them; the
        // calls have no side effects, so they are dropped here.

        let forward = [cp * cy, cp * sy, -sp];

        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        (*p).die = (cl_time + 0.01) as f32;
        (*p).color = 0x6f as f32;
        (*p).type_ = pt_explode;

        (*p).org[0] = ent_origin[0] + R_AVERTEXNORMALS[i][0] * dist + forward[0] * BEAMLENGTH;
        (*p).org[1] = ent_origin[1] + R_AVERTEXNORMALS[i][1] * dist + forward[1] * BEAMLENGTH;
        (*p).org[2] = ent_origin[2] + R_AVERTEXNORMALS[i][2] * dist + forward[2] * BEAMLENGTH;
    }
}

/// R_ParticleExplosion core: 1024 ramped explosion particles (rocket hit).
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn particle_explosion(
    org: &[f32; 3],
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    for i in 0..1024 {
        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        (*p).die = (cl_time + 5.0) as f32;
        (*p).color = RAMP1[0] as f32;
        (*p).ramp = (rand() & 3) as f32;
        if i & 1 != 0 {
            (*p).type_ = pt_explode;
            for j in 0..3 {
                (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                (*p).vel[j] = ((rand() % 512) - 256) as f32;
            }
        } else {
            (*p).type_ = pt_explode2;
            for j in 0..3 {
                (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                (*p).vel[j] = ((rand() % 512) - 256) as f32;
            }
        }
    }
}

/// R_ParticleExplosion2 core: 512 blob particles cycling a palette run.
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn particle_explosion2(
    org: &[f32; 3],
    color_start: c_int,
    color_length: c_int,
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    let mut color_mod: c_int = 0;

    for _ in 0..512 {
        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        (*p).die = (cl_time + 0.3) as f32;
        // colorLength comes off the wire; C's `% 0` is UB that arm64 sdiv
        // resolves to colorMod - mirrored, not panicked (hostile server).
        let m = if color_length != 0 { color_mod % color_length } else { color_mod };
        (*p).color = (color_start + m) as f32;
        color_mod += 1;

        (*p).type_ = pt_blob;
        for j in 0..3 {
            (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
            (*p).vel[j] = ((rand() % 512) - 256) as f32;
        }
    }
}

/// R_BlobExplosion core: 1024 tarbaby particles, alternating palettes.
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn blob_explosion(
    org: &[f32; 3],
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    for i in 0..1024 {
        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        (*p).die = ((cl_time + 1.0) + (rand() & 8) as f64 * 0.05) as f32;

        if i & 1 != 0 {
            (*p).type_ = pt_blob;
            (*p).color = (66 + rand() % 6) as f32;
            for j in 0..3 {
                (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                (*p).vel[j] = ((rand() % 512) - 256) as f32;
            }
        } else {
            (*p).type_ = pt_blob2;
            (*p).color = (150 + rand() % 6) as f32;
            for j in 0..3 {
                (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                (*p).vel[j] = ((rand() % 512) - 256) as f32;
            }
        }
    }
}

/// R_RunParticleEffect core: generic server-driven effect; count 1024 is the
/// rocket-explosion variant, anything else a colored dirt/blood kick.
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn run_particle_effect(
    org: &[f32; 3],
    dir: &[f32; 3],
    color: c_int,
    count: c_int,
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    for i in 0..count {
        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        if count == 1024 {
            // rocket explosion
            (*p).die = (cl_time + 5.0) as f32;
            (*p).color = RAMP1[0] as f32;
            (*p).ramp = (rand() & 3) as f32;
            if i & 1 != 0 {
                (*p).type_ = pt_explode;
                for j in 0..3 {
                    (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                    (*p).vel[j] = ((rand() % 512) - 256) as f32;
                }
            } else {
                (*p).type_ = pt_explode2;
                for j in 0..3 {
                    (*p).org[j] = org[j] + ((rand() % 32) - 16) as f32;
                    (*p).vel[j] = ((rand() % 512) - 256) as f32;
                }
            }
        } else {
            (*p).die = (cl_time + 0.1 * (rand() % 5) as f64) as f32;
            (*p).color = ((color & !7) + (rand() & 7)) as f32;
            (*p).type_ = pt_slowgrav;
            for j in 0..3 {
                (*p).org[j] = org[j] + ((rand() & 15) - 8) as f32;
                (*p).vel[j] = dir[j] * 15.0; // + (rand()%300)-150;
            }
        }
    }
}

/// R_LavaSplash core: a 32x32 grid of upward-fanned lava motes.
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn lava_splash(
    org: &[f32; 3],
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    let mut dir = [0f32; 3];

    for i in -16..16i32 {
        for j in -16..16i32 {
            for _k in 0..1 {
                let p = alloc_particle(active_particles, free_particles);
                if p.is_null() {
                    return;
                }

                (*p).die = ((cl_time + 2.0) + (rand() & 31) as f64 * 0.02) as f32;
                (*p).color = (224 + (rand() & 7)) as f32;
                (*p).type_ = pt_slowgrav;

                dir[0] = (j * 8 + (rand() & 7)) as f32;
                dir[1] = (i * 8 + (rand() & 7)) as f32;
                dir[2] = 256.0;

                (*p).org[0] = org[0] + dir[0];
                (*p).org[1] = org[1] + dir[1];
                (*p).org[2] = org[2] + (rand() & 63) as f32;

                VectorNormalize(&mut dir);
                let vel = (50 + (rand() & 63)) as f32;
                for m in 0..3 {
                    (*p).vel[m] = dir[m] * vel;
                }
            }
        }
    }
}

/// R_TeleportSplash core: the box-shell teleporter burst.
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn teleport_splash(
    org: &[f32; 3],
    cl_time: f64,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    let mut dir = [0f32; 3];

    let mut i = -16i32;
    while i < 16 {
        let mut j = -16i32;
        while j < 16 {
            let mut k = -24i32;
            while k < 32 {
                let p = alloc_particle(active_particles, free_particles);
                if p.is_null() {
                    return;
                }

                (*p).die = ((cl_time + 0.2) + (rand() & 7) as f64 * 0.02) as f32;
                (*p).color = (7 + (rand() & 7)) as f32;
                (*p).type_ = pt_slowgrav;

                dir[0] = (j * 8) as f32;
                dir[1] = (i * 8) as f32;
                dir[2] = (k * 8) as f32;

                // C: `org[0] + i + (rand()&3)` — two float adds (left-assoc),
                // each int operand converted separately
                (*p).org[0] = (org[0] + i as f32) + (rand() & 3) as f32;
                (*p).org[1] = (org[1] + j as f32) + (rand() & 3) as f32;
                (*p).org[2] = (org[2] + k as f32) + (rand() & 3) as f32;

                VectorNormalize(&mut dir);
                let vel = (50 + (rand() & 63)) as f32;
                for m in 0..3 {
                    (*p).vel[m] = dir[m] * vel;
                }

                k += 4;
            }
            j += 4;
        }
        i += 4;
    }
}

/// R_RocketTrail core: lay particles along start->end. `typ` selects rocket
/// fire / smoke / blood / tracer / voor variants; >= 128 drops the spacing to
/// 1 unit. C's `static int tracercount` is lifted to a parameter; `start` is
/// advanced in place exactly as C mutated the caller's vector through the
/// vec3_t pointer.
///
/// # Safety
/// `start` must point at 3 writable floats; lists as in [`alloc_particle`].
pub unsafe fn rocket_trail(
    start: *mut f32,
    end: &[f32; 3],
    mut typ: c_int,
    cl_time: f64,
    tracercount: *mut c_int,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
) {
    let mut vec = [
        end[0] - *start.add(0),
        end[1] - *start.add(1),
        end[2] - *start.add(2),
    ];
    let mut len = VectorNormalize(&mut vec);
    let dec: c_int;
    if typ < 128 {
        dec = 3;
    } else {
        dec = 1;
        typ -= 128;
    }

    while len > 0.0 {
        len -= dec as f32;

        let p = alloc_particle(active_particles, free_particles);
        if p.is_null() {
            return;
        }

        (*p).vel = [0.0; 3];
        (*p).die = (cl_time + 2.0) as f32;

        match typ {
            0 => {
                // rocket trail
                (*p).ramp = (rand() & 3) as f32;
                (*p).color = ramp_color(&RAMP3, (*p).ramp);
                (*p).type_ = pt_fire;
                for j in 0..3 {
                    (*p).org[j] = *start.add(j) + ((rand() % 6) - 3) as f32;
                }
            }
            1 => {
                // smoke smoke
                (*p).ramp = ((rand() & 3) + 2) as f32;
                (*p).color = ramp_color(&RAMP3, (*p).ramp);
                (*p).type_ = pt_fire;
                for j in 0..3 {
                    (*p).org[j] = *start.add(j) + ((rand() % 6) - 3) as f32;
                }
            }
            2 => {
                // blood
                (*p).type_ = pt_grav;
                (*p).color = (67 + (rand() & 3)) as f32;
                for j in 0..3 {
                    (*p).org[j] = *start.add(j) + ((rand() % 6) - 3) as f32;
                }
            }
            3 | 5 => {
                // tracer
                (*p).die = (cl_time + 0.5) as f32;
                (*p).type_ = pt_static;
                if typ == 3 {
                    (*p).color = (52 + ((*tracercount & 4) << 1)) as f32;
                } else {
                    (*p).color = (230 + ((*tracercount & 4) << 1)) as f32;
                }

                *tracercount += 1;

                (*p).org = [*start.add(0), *start.add(1), *start.add(2)];
                if *tracercount & 1 != 0 {
                    (*p).vel[0] = 30.0 * vec[1];
                    (*p).vel[1] = 30.0 * -vec[0];
                } else {
                    (*p).vel[0] = 30.0 * -vec[1];
                    (*p).vel[1] = 30.0 * vec[0];
                }
            }
            4 => {
                // slight blood
                (*p).type_ = pt_grav;
                (*p).color = (67 + (rand() & 3)) as f32;
                for j in 0..3 {
                    (*p).org[j] = *start.add(j) + ((rand() % 6) - 3) as f32;
                }
                len -= 3.0;
            }
            6 => {
                // voor trail
                (*p).color = (9 * 16 + 8 + (rand() & 3)) as f32;
                (*p).type_ = pt_static;
                (*p).die = (cl_time + 0.3) as f32;
                for j in 0..3 {
                    (*p).org[j] = *start.add(j) + ((rand() & 15) - 8) as f32;
                }
            }
            // any other type: C's switch fell through, leaving the recycled
            // particle's org/color/type as-is (vel/die set above)
            _ => {}
        }

        for j in 0..3 {
            *start.add(j) += vec[j];
        }
    }
}

/// R_DrawParticles core: reap expired particles (head loop + in-list loop,
/// preserving C's splice order), stage each survivor for the renderer at its
/// PRE-update position (exactly where C called MQ_AddParticle), then
/// integrate one frame of per-type physics.
///
/// `stage` receives (org, (unsigned char)color) per live particle in active-
/// list order — the engine wrapper forwards to MQ_AddParticle; the parity
/// harness records the sequence (it doubles as an order probe).
///
/// # Safety
/// Lists as in [`alloc_particle`].
pub unsafe fn draw_particles(
    cl_time: f64,
    cl_oldtime: f64,
    sv_gravity_value: f32,
    active_particles: *mut *mut particle_t,
    free_particles: *mut *mut particle_t,
    mut stage: impl FnMut(&[f32; 3], u8),
) {
    let frametime = (cl_time - cl_oldtime) as f32;
    let time3 = frametime * 15.0;
    let time2 = frametime * 10.0; // 15;
    let time1 = frametime * 5.0;
    // C: float * float, then the double literal promotes the product
    let grav = ((frametime * sv_gravity_value) as f64 * 0.05) as f32;
    let dvel = 4.0 * frametime;

    loop {
        let kill = *active_particles;
        if !kill.is_null() && ((*kill).die as f64) < cl_time {
            *active_particles = (*kill).next;
            (*kill).next = *free_particles;
            *free_particles = kill;
            continue;
        }
        break;
    }

    let mut p = *active_particles;
    while !p.is_null() {
        loop {
            let kill = (*p).next;
            if !kill.is_null() && ((*kill).die as f64) < cl_time {
                (*p).next = (*kill).next;
                (*kill).next = *free_particles;
                *free_particles = kill;
                continue;
            }
            break;
        }

        stage(&(*p).org, (*p).color as u8);

        (*p).org[0] += (*p).vel[0] * frametime;
        (*p).org[1] += (*p).vel[1] * frametime;
        (*p).org[2] += (*p).vel[2] * frametime;

        match (*p).type_ {
            t if t == pt_static => {}
            t if t == pt_fire => {
                (*p).ramp += time1;
                if (*p).ramp >= 6.0 {
                    (*p).die = -1.0;
                } else {
                    (*p).color = ramp_color(&RAMP3, (*p).ramp);
                }
                (*p).vel[2] += grav;
            }
            t if t == pt_explode => {
                (*p).ramp += time2;
                if (*p).ramp >= 8.0 {
                    (*p).die = -1.0;
                } else {
                    (*p).color = ramp_color(&RAMP1, (*p).ramp);
                }
                for i in 0..3 {
                    (*p).vel[i] += (*p).vel[i] * dvel;
                }
                (*p).vel[2] -= grav;
            }
            t if t == pt_explode2 => {
                (*p).ramp += time3;
                if (*p).ramp >= 8.0 {
                    (*p).die = -1.0;
                } else {
                    (*p).color = ramp_color(&RAMP2, (*p).ramp);
                }
                for i in 0..3 {
                    (*p).vel[i] -= (*p).vel[i] * frametime;
                }
                (*p).vel[2] -= grav;
            }
            t if t == pt_blob => {
                for i in 0..3 {
                    (*p).vel[i] += (*p).vel[i] * dvel;
                }
                (*p).vel[2] -= grav;
            }
            t if t == pt_blob2 => {
                for i in 0..2 {
                    (*p).vel[i] -= (*p).vel[i] * dvel;
                }
                (*p).vel[2] -= grav;
            }
            // pt_grav falls through to pt_slowgrav (the QUAKE2 fork is the
            // only thing that ever split them)
            t if t == pt_grav || t == pt_slowgrav => {
                (*p).vel[2] -= grav;
            }
            _ => {}
        }

        p = (*p).next;
    }
}

// ---------------------------------------------------------------------------
// Engine entry points: the C names, over the same globals r_part.c owned.
// The pool (particles / r_numparticles / the two list heads) moves to Rust
// ownership; r_pright/r_pup/r_ppn stay exported for d_iface.h's extern.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::{client_state_t, entity_t, server_t};
    use core::ffi::{c_char, c_uint, c_void};
    use core::ptr::{addr_of_mut, null_mut};

    const MAX_PARTICLES: c_int = 16384; // arm64: rich particle effects
    const ABSOLUTE_MIN_PARTICLES: c_int = 512; // no fewer than this no matter
                                               //  what's on the command line

    // cvar_t — matches src/core/cvar.h (not in the bindgen allowlist).
    #[repr(C)]
    pub struct cvar_t {
        pub name: *const c_char,
        pub string: *const c_char,
        pub archive: c_uint,
        pub server: c_uint,
        pub value: f32,
        pub next: *mut cvar_t,
    }
    unsafe impl Sync for cvar_t {}

    // The particle pool: Rust-owned now, still Hunk-backed (level lifetime).
    static mut particles: *mut particle_t = null_mut();
    static mut r_numparticles: c_int = 0;
    static mut active_particles: *mut particle_t = null_mut();
    static mut free_particles: *mut particle_t = null_mut();
    // R_EntityParticles' lazily rand()-seeded swirl table.
    static mut avelocities: [[f32; 3]; NUMVERTEXNORMALS] = [[0.0; 3]; NUMVERTEXNORMALS];
    // R_RocketTrail's C function-static.
    static mut tracercount: c_int = 0;

    // Particle-space view basis. The software D_DrawParticle consumer is
    // deleted; kept (and exported for d_iface.h's extern) so the frame setup
    // stays byte-for-byte what C did.
    #[no_mangle]
    pub static mut r_pright: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut r_pup: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut r_ppn: [f32; 3] = [0.0; 3];

    type FILE = c_void;

    extern "C" {
        static mut cl: client_state_t; // cl_main.rs
        static mut sv: server_t; // sv_main.rs
        static sv_gravity: cvar_t; // sv_phys.rs
        static vright: [f32; 3]; // r_main.c
        static vup: [f32; 3]; // r_main.c
        static vpn: [f32; 3]; // r_main.c
        static xscaleshrink: f32; // r_main.c
        static yscaleshrink: f32; // r_main.c
        static com_argv: *mut *mut c_char;
        fn COM_CheckParm(parm: *const c_char) -> c_int;
        fn Q_atoi(s: *const c_char) -> c_int;
        fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
        fn Con_Printf(fmt: *const c_char, ...);
        fn COM_FOpenFile(filename: *const c_char, file: *mut *mut FILE) -> c_int;
        fn fscanf(stream: *mut FILE, fmt: *const c_char, ...) -> c_int;
        fn fclose(stream: *mut FILE) -> c_int;
        fn MSG_ReadCoord() -> f32;
        fn MSG_ReadChar() -> c_int;
        fn MSG_ReadByte() -> c_int;
        // mq_particles.c — the CPU->GPU bridge for the Metal point-sprite pass
        fn MQ_ClearParticles();
        fn MQ_AddParticle(org: *const f32, color: u8);
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_InitParticles() {
        let i = COM_CheckParm(c"-particles".as_ptr());

        if i != 0 {
            r_numparticles = Q_atoi(*com_argv.offset((i + 1) as isize));
            if r_numparticles < ABSOLUTE_MIN_PARTICLES {
                r_numparticles = ABSOLUTE_MIN_PARTICLES;
            }
        } else {
            r_numparticles = MAX_PARTICLES;
        }

        particles = Hunk_AllocName(
            r_numparticles * core::mem::size_of::<particle_t>() as c_int,
            c"particles".as_ptr(),
        ) as *mut particle_t;
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_EntityParticles(ent: *mut entity_t) {
        entity_particles(
            &(*ent).origin,
            cl.time,
            addr_of_mut!(avelocities) as *mut [f32; 3],
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_ClearParticles() {
        clear_particles(
            particles,
            r_numparticles,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    /// The "pointfile" console command: stream maps/<map>.pts leak markers
    /// into static particles.
    #[no_mangle]
    pub unsafe extern "C" fn R_ReadPointFile_f() {
        let mut name = [0u8; 1024]; // MAX_OSPATH
        let map = core::ffi::CStr::from_ptr(core::ptr::addr_of!(sv.name) as *const c_char).to_bytes();
        let path = format!("maps/{}.pts", String::from_utf8_lossy(map));
        let n = path.len().min(name.len() - 1);
        name[..n].copy_from_slice(&path.as_bytes()[..n]);

        let mut f: *mut FILE = null_mut();
        COM_FOpenFile(name.as_ptr() as *const c_char, &mut f);
        if f.is_null() {
            Con_Printf(c"couldn't open %s\n".as_ptr(), name.as_ptr());
            return;
        }

        Con_Printf(c"Reading %s...\n".as_ptr(), name.as_ptr());
        let mut c: c_int = 0;
        let mut org = [0f32; 3];
        loop {
            let r = fscanf(
                f,
                c"%f %f %f\n".as_ptr(),
                &mut org[0] as *mut f32,
                &mut org[1] as *mut f32,
                &mut org[2] as *mut f32,
            );
            if r != 3 {
                break;
            }
            c += 1;

            let p = alloc_particle(addr_of_mut!(active_particles), addr_of_mut!(free_particles));
            if p.is_null() {
                Con_Printf(c"Not enough free particles\n".as_ptr());
                break;
            }

            (*p).die = 99999.0;
            (*p).color = (-c & 15) as f32;
            (*p).type_ = pt_static;
            (*p).vel = [0.0; 3];
            (*p).org = org;
        }

        fclose(f);
        Con_Printf(c"%i points read\n".as_ptr(), c);
    }

    /// Parse an effect out of the server message.
    #[no_mangle]
    pub unsafe extern "C" fn R_ParseParticleEffect() {
        let mut org = [0f32; 3];
        let mut dir = [0f32; 3];

        for v in org.iter_mut() {
            *v = MSG_ReadCoord();
        }
        for v in dir.iter_mut() {
            *v = (MSG_ReadChar() as f64 * (1.0 / 16.0)) as f32;
        }
        let msgcount = MSG_ReadByte();
        let color = MSG_ReadByte();

        let count = if msgcount == 255 { 1024 } else { msgcount };

        R_RunParticleEffect(org.as_ptr(), dir.as_ptr(), color, count);
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_ParticleExplosion(org: *const f32) {
        particle_explosion(
            &*(org as *const [f32; 3]),
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_ParticleExplosion2(
        org: *const f32,
        colorStart: c_int,
        colorLength: c_int,
    ) {
        particle_explosion2(
            &*(org as *const [f32; 3]),
            colorStart,
            colorLength,
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_BlobExplosion(org: *const f32) {
        blob_explosion(
            &*(org as *const [f32; 3]),
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_RunParticleEffect(
        org: *const f32,
        dir: *const f32,
        color: c_int,
        count: c_int,
    ) {
        run_particle_effect(
            &*(org as *const [f32; 3]),
            &*(dir as *const [f32; 3]),
            color,
            count,
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_LavaSplash(org: *const f32) {
        lava_splash(
            &*(org as *const [f32; 3]),
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_TeleportSplash(org: *const f32) {
        teleport_splash(
            &*(org as *const [f32; 3]),
            cl.time,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_RocketTrail(start: *mut f32, end: *mut f32, typ: c_int) {
        rocket_trail(
            start,
            &*(end as *const [f32; 3]),
            typ,
            cl.time,
            addr_of_mut!(tracercount),
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_DrawParticles() {
        // Reset the per-frame Metal particle snapshot. The walk below
        // repopulates it; the Metal renderer consumes it later this frame in
        // VID_Update.
        MQ_ClearParticles();

        for i in 0..3 {
            r_pright[i] = vright[i] * xscaleshrink;
            r_pup[i] = vup[i] * yscaleshrink;
            r_ppn[i] = vpn[i];
        }

        draw_particles(
            cl.time,
            cl.oldtime,
            sv_gravity.value,
            addr_of_mut!(active_particles),
            addr_of_mut!(free_particles),
            |org, color| MQ_AddParticle(org.as_ptr(), color),
        );
    }
}
