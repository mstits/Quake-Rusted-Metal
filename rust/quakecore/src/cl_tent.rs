//! Port of cl_tent.c — client-side temporary entities. CL_ParseTEnt and
//! CL_ParseBeam consume attacker-controlled NETWORK data (the svc_temp_entity
//! payload: a type byte, then coords / entity index / color bytes) through the
//! bounds-checked Rust MSG cursor (msg.rs), so a malicious server can't walk off
//! the message buffer. They drive the visual/audio side effects (R_* particles,
//! S_StartSound, CL_AllocDlight, the explosion haptic) and the beam bookkeeping.
//! CL_UpdateTEnts rebuilds the lightning-bolt temp entities each frame.
//!
//! Engine-gated; validated by demo replay (temp entities — explosions, gunshots,
//! lightning — fire during demos, so a wrong read-length desyncs the timedemo).
//! QUAKE2 (TE_IMPLOSION/TE_RAILTRAIL) and GLTEST/GLQUAKE paths are not compiled.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{beam_t, client_state_t, entity_t, model_s, sfx_s, viddef_t};
use core::ffi::{c_char, c_int};
use core::ptr::{addr_of, addr_of_mut};

const MAX_TEMP_ENTITIES: usize = 256;
const MAX_BEAMS: usize = 64;
const MAX_VISEDICTS: c_int = 2048;
const MAX_EDICTS: usize = 2048; // cl_entities[]

// temp-entity type bytes (svc_temp_entity payload)
const TE_SPIKE: c_int = 0;
const TE_SUPERSPIKE: c_int = 1;
const TE_GUNSHOT: c_int = 2;
const TE_EXPLOSION: c_int = 3;
const TE_TAREXPLOSION: c_int = 4;
const TE_LIGHTNING1: c_int = 5;
const TE_LIGHTNING2: c_int = 6;
const TE_WIZSPIKE: c_int = 7;
const TE_KNIGHTSPIKE: c_int = 8;
const TE_LIGHTNING3: c_int = 9;
const TE_LAVASPLASH: c_int = 10;
const TE_TELEPORT: c_int = 11;
const TE_EXPLOSION2: c_int = 12;
const TE_BEAM: c_int = 13;

const M_PI: f64 = 3.14159265358979323846;

#[no_mangle]
pub static mut num_temp_entities: c_int = 0;
#[no_mangle]
pub static mut cl_temp_entities: [entity_t; MAX_TEMP_ENTITIES] =
    unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle]
pub static mut cl_beams: [beam_t; MAX_BEAMS] =
    unsafe { core::mem::MaybeUninit::zeroed().assume_init() };

#[no_mangle]
pub static mut cl_sfx_wizhit: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_knighthit: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_tink1: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_ric1: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_ric2: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_ric3: *mut sfx_s = core::ptr::null_mut();
#[no_mangle]
pub static mut cl_sfx_r_exp3: *mut sfx_s = core::ptr::null_mut();

extern "C" {
    static mut cl: client_state_t;
    static mut vid: viddef_t;
    static mut cl_entities: [entity_t; 2048];
    static mut cl_visedicts: [*mut entity_t; 2048];
    static mut cl_numvisedicts: c_int;
    static vec3_origin: [f32; 3];

    // MSG cursor (Rust msg.rs)
    fn MSG_ReadByte() -> c_int;
    fn MSG_ReadShort() -> c_int;
    fn MSG_ReadCoord() -> f32;

    // sound (C)
    fn S_PrecacheSound(sample: *const c_char) -> *mut sfx_s;
    fn S_StartSound(entnum: c_int, entchannel: c_int, sfx: *mut sfx_s, origin: *mut f32, fvol: f32, attenuation: f32);

    // renderer effects (C)
    fn R_RunParticleEffect(org: *const f32, dir: *const f32, color: c_int, count: c_int);
    fn R_ParticleExplosion(org: *const f32);
    fn R_ParticleExplosion2(org: *const f32, color_start: c_int, color_length: c_int);
    fn R_BlobExplosion(org: *const f32);
    fn R_LavaSplash(org: *const f32);
    fn R_TeleportSplash(org: *const f32);

    // client / model (C + Rust)
    fn CL_AllocDlight(key: c_int) -> *mut crate::ffi::dlight_t;
    fn Mod_ForName(name: *const c_char, crash: u32) -> *mut model_s;

    fn Con_Printf(fmt: *const c_char, ...);
    fn Sys_Error(fmt: *const c_char, ...);
    fn IN_PlayExplosionHaptic(distance: f32);
    fn rand() -> c_int;
    fn sqrt(x: f64) -> f64;
    fn atan2(y: f64, x: f64) -> f64;
    fn memset(dest: *mut core::ffi::c_void, c: c_int, n: usize) -> *mut core::ffi::c_void;
}

#[no_mangle]
pub unsafe extern "C" fn CL_InitTEnts() {
    cl_sfx_wizhit = S_PrecacheSound(c"wizard/hit.wav".as_ptr());
    cl_sfx_knighthit = S_PrecacheSound(c"hknight/hit.wav".as_ptr());
    cl_sfx_tink1 = S_PrecacheSound(c"weapons/tink1.wav".as_ptr());
    cl_sfx_ric1 = S_PrecacheSound(c"weapons/ric1.wav".as_ptr());
    cl_sfx_ric2 = S_PrecacheSound(c"weapons/ric2.wav".as_ptr());
    cl_sfx_ric3 = S_PrecacheSound(c"weapons/ric3.wav".as_ptr());
    cl_sfx_r_exp3 = S_PrecacheSound(c"weapons/r_exp3.wav".as_ptr());
}

unsafe fn CL_ParseBeam(m: *mut model_s) {
    let ent = MSG_ReadShort();

    let start = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
    let end = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];

    // override any beam with the same entity
    let mut i = 0;
    while i < MAX_BEAMS {
        let b = addr_of_mut!(cl_beams[i]);
        if (*b).entity == ent {
            (*b).entity = ent;
            (*b).model = m;
            (*b).endtime = (cl.time + 0.2) as f32;
            (*b).start = start;
            (*b).end = end;
            return;
        }
        i += 1;
    }

    // find a free beam
    let mut i = 0;
    while i < MAX_BEAMS {
        let b = addr_of_mut!(cl_beams[i]);
        if (*b).model.is_null() || ((*b).endtime as f64) < cl.time {
            (*b).entity = ent;
            (*b).model = m;
            (*b).endtime = (cl.time + 0.2) as f32;
            (*b).start = start;
            (*b).end = end;
            return;
        }
        i += 1;
    }
    Con_Printf(c"beam list overflow!\n".as_ptr());
}

#[inline]
unsafe fn ric_sound(pos: *const f32) {
    // shared by TE_SPIKE / TE_SUPERSPIKE: 4-in-5 tink, else a random ricochet
    if rand() % 5 != 0 {
        S_StartSound(-1, 0, cl_sfx_tink1, pos as *mut f32, 1.0, 1.0);
    } else {
        let rnd = rand() & 3;
        if rnd == 1 {
            S_StartSound(-1, 0, cl_sfx_ric1, pos as *mut f32, 1.0, 1.0);
        } else if rnd == 2 {
            S_StartSound(-1, 0, cl_sfx_ric2, pos as *mut f32, 1.0, 1.0);
        } else {
            S_StartSound(-1, 0, cl_sfx_ric3, pos as *mut f32, 1.0, 1.0);
        }
    }
}

#[inline]
unsafe fn explosion_dlight(pos: *const f32) {
    let dl = CL_AllocDlight(0);
    (*dl).origin = [*pos, *pos.add(1), *pos.add(2)];
    (*dl).radius = 350.0;
    (*dl).die = (cl.time + 0.5) as f32;
    (*dl).decay = 300.0;
}

#[no_mangle]
pub unsafe extern "C" fn CL_ParseTEnt() {
    let vorg = addr_of!(vec3_origin) as *const f32;
    let typ = MSG_ReadByte();
    match typ {
        TE_WIZSPIKE => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_RunParticleEffect(pos.as_ptr(), vorg, 20, 30);
            S_StartSound(-1, 0, cl_sfx_wizhit, pos.as_ptr() as *mut f32, 1.0, 1.0);
        }
        TE_KNIGHTSPIKE => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_RunParticleEffect(pos.as_ptr(), vorg, 226, 20);
            S_StartSound(-1, 0, cl_sfx_knighthit, pos.as_ptr() as *mut f32, 1.0, 1.0);
        }
        TE_SPIKE => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_RunParticleEffect(pos.as_ptr(), vorg, 0, 10);
            ric_sound(pos.as_ptr());
        }
        TE_SUPERSPIKE => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_RunParticleEffect(pos.as_ptr(), vorg, 0, 20);
            ric_sound(pos.as_ptr());
        }
        TE_GUNSHOT => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_RunParticleEffect(pos.as_ptr(), vorg, 0, 20);
        }
        TE_EXPLOSION => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_ParticleExplosion(pos.as_ptr());
            explosion_dlight(pos.as_ptr());
            S_StartSound(-1, 0, cl_sfx_r_exp3, pos.as_ptr() as *mut f32, 1.0, 1.0);

            // Metal Quake: distance-attenuated explosion haptic.
            // cl.viewentity is a raw short from svc_setview; C read garbage
            // adjacent memory for an out-of-range value (benign over-read).
            // Don't abort: skip the haptic when it can't name a real entity.
            if (cl.viewentity as usize) < MAX_EDICTS {
                let view = addr_of_mut!(cl_entities[cl.viewentity as usize]);
                let vo = (*view).origin;
                let diff = [pos[0] - vo[0], pos[1] - vo[1], pos[2] - vo[2]];
                let dist =
                    sqrt((diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]) as f64) as f32;
                IN_PlayExplosionHaptic(dist);
            }
        }
        TE_TAREXPLOSION => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_BlobExplosion(pos.as_ptr());
            S_StartSound(-1, 0, cl_sfx_r_exp3, pos.as_ptr() as *mut f32, 1.0, 1.0);
        }
        TE_LIGHTNING1 => CL_ParseBeam(Mod_ForName(c"progs/bolt.mdl".as_ptr(), 1)),
        TE_LIGHTNING2 => CL_ParseBeam(Mod_ForName(c"progs/bolt2.mdl".as_ptr(), 1)),
        TE_LIGHTNING3 => CL_ParseBeam(Mod_ForName(c"progs/bolt3.mdl".as_ptr(), 1)),
        TE_BEAM => CL_ParseBeam(Mod_ForName(c"progs/beam.mdl".as_ptr(), 1)),
        TE_LAVASPLASH => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_LavaSplash(pos.as_ptr());
        }
        TE_TELEPORT => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            R_TeleportSplash(pos.as_ptr());
        }
        TE_EXPLOSION2 => {
            let pos = [MSG_ReadCoord(), MSG_ReadCoord(), MSG_ReadCoord()];
            let color_start = MSG_ReadByte();
            let color_length = MSG_ReadByte();
            R_ParticleExplosion2(pos.as_ptr(), color_start, color_length);
            explosion_dlight(pos.as_ptr());
            S_StartSound(-1, 0, cl_sfx_r_exp3, pos.as_ptr() as *mut f32, 1.0, 1.0);
        }
        _ => {
            // D-CL-11 (audit fix): C Sys_Error'd on an unknown temp-entity
            // type (one-packet kill). Warn and return; the remainder of this
            // packet can no longer be interpreted (payload length unknown),
            // so parsing degrades until the next message — every parse path
            // is bounds-checked now. See DEVIATIONS.md.
            Con_Printf(c"CL_ParseTEnt: unknown type %i\n".as_ptr(), typ);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn CL_NewTempEntity() -> *mut entity_t {
    if cl_numvisedicts == MAX_VISEDICTS {
        return core::ptr::null_mut();
    }
    if num_temp_entities == MAX_TEMP_ENTITIES as c_int {
        return core::ptr::null_mut();
    }
    let ent = addr_of_mut!(cl_temp_entities[num_temp_entities as usize]);
    memset(ent as *mut core::ffi::c_void, 0, core::mem::size_of::<entity_t>());
    num_temp_entities += 1;
    cl_visedicts[cl_numvisedicts as usize] = ent;
    cl_numvisedicts += 1;

    (*ent).colormap = vid.colormap as *mut u8;
    ent
}

#[no_mangle]
pub unsafe extern "C" fn CL_UpdateTEnts() {
    num_temp_entities = 0;

    // update lightning
    let mut i = 0;
    while i < MAX_BEAMS {
        let b = addr_of_mut!(cl_beams[i]);
        i += 1;
        if (*b).model.is_null() || ((*b).endtime as f64) < cl.time {
            continue;
        }

        // if coming from the player, update the start position
        // cl.viewentity is a raw short from svc_setview; with an out-of-range
        // value C copied garbage adjacent memory into the beam start (benign
        // over-read). Don't abort: keep the start the server sent instead.
        if (*b).entity == cl.viewentity && (cl.viewentity as usize) < MAX_EDICTS {
            (*b).start = cl_entities[cl.viewentity as usize].origin;
        }

        // calculate pitch and yaw
        let mut dist = [
            (*b).end[0] - (*b).start[0],
            (*b).end[1] - (*b).start[1],
            (*b).end[2] - (*b).start[2],
        ];

        let yaw;
        let pitch;
        if dist[1] == 0.0 && dist[0] == 0.0 {
            yaw = 0.0f32;
            pitch = if dist[2] > 0.0 { 90.0 } else { 270.0 };
        } else {
            let mut y = (atan2(dist[1] as f64, dist[0] as f64) * 180.0 / M_PI) as c_int;
            if y < 0 {
                y += 360;
            }
            yaw = y as f32;

            let forward = sqrt((dist[0] * dist[0] + dist[1] * dist[1]) as f64);
            let mut p = (atan2(dist[2] as f64, forward) * 180.0 / M_PI) as c_int;
            if p < 0 {
                p += 360;
            }
            pitch = p as f32;
        }

        // add new entities for the lightning
        let mut org = (*b).start;
        let mut d = vector_normalize(&mut dist);
        while d > 0.0 {
            let ent = CL_NewTempEntity();
            if ent.is_null() {
                return;
            }
            (*ent).origin = org;
            (*ent).model = (*b).model;
            (*ent).angles[0] = pitch;
            (*ent).angles[1] = yaw;
            (*ent).angles[2] = (rand() % 360) as f32;

            for k in 0..3 {
                org[k] += dist[k] * 30.0;
            }
            d -= 30.0;
        }
    }
}

#[inline]
unsafe fn vector_normalize(v: &mut [f32; 3]) -> f32 {
    let length = sqrt((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) as f64) as f32;
    if length != 0.0 {
        let ilength = 1.0 / length;
        v[0] *= ilength;
        v[1] *= ilength;
        v[2] *= ilength;
    }
    length
}
