//! Port of r_efrag.c — the static-entity fragment linker: R_AddEfrags splits
//! an entity's bbox down the world BSP and chains an efrag into every leaf it
//! touches (and onto the entity), R_RemoveEfrags unlinks them back onto the
//! free list. Second slice of the render front-end port
//! (RASTERIZER_FRONTEND_DECISION.md Option A), parity-first: the cores below
//! take the C globals (r_addent, r_emins/r_emaxs, r_pefragtopnode, lastlink,
//! cl.free_efrags) as explicit parameters so rust/difftest can drive the
//! frozen C (cref/r_efrag_ref.c) and this code over synthetic BSP trees and
//! compare the full final linkage. Chain ORDER is preserved exactly: entity
//! chains append through `lastlink`, leaf chains push at the head.
//!
//! R_SplitEntityOnNode2 and R_StoreEfrags are DEAD in the compiled set (their
//! only consumers died with the software rasterizer) and are deleted, not
//! ported.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{efrag_t, entity_t, mleaf_t, mnode_t, mplane_t};
use core::ffi::c_int;
use core::ptr::{addr_of_mut, null_mut};

const CONTENTS_SOLID: c_int = -2;

/// Hook for the free-list-exhausted path; the engine wrapper passes
/// Con_Printf("Too many efrags!\n"), the parity harness counts invocations.
pub type ExhaustedFn = Option<unsafe extern "C" fn()>;

/// The BOX_ON_PLANE_SIDE macro from mathlib.h: the axial fast path
/// short-circuits BEFORE calling BoxOnPlaneSide, exactly as the macro expands.
#[inline]
unsafe fn box_on_plane_side(emins: &[f32; 3], emaxs: &[f32; 3], p: *const mplane_t) -> c_int {
    if (*p).type_ < 3 {
        let t = (*p).type_ as usize;
        if (*p).dist <= emins[t] {
            1
        } else if (*p).dist >= emaxs[t] {
            2
        } else {
            3
        }
    } else {
        crate::math::BoxOnPlaneSide(emins, emaxs, &*p)
    }
}

/// R_RemoveEfrags core: unlink every fragment of `ent` from its leaf chain
/// and return it to the free list (head of `*free_efrags`), preserving C's
/// exact unlink-then-free order.
///
/// # Safety
/// `ent` must be a valid entity whose `efrag` chain (if any) links efrags
/// whose `leaf` pointers are live; `free_efrags` must point at the writable
/// free-list head.
pub unsafe fn remove_efrags(ent: *mut entity_t, free_efrags: *mut *mut efrag_t) {
    let mut ef = (*ent).efrag;

    while !ef.is_null() {
        let mut prev: *mut *mut efrag_t = addr_of_mut!((*(*ef).leaf).efrags);
        loop {
            let walk = *prev;
            if walk.is_null() {
                break;
            }
            if walk == ef {
                // remove this fragment
                *prev = (*ef).leafnext;
                break;
            } else {
                prev = addr_of_mut!((*walk).leafnext);
            }
        }

        let old = ef;
        ef = (*ef).entnext;

        // put it on the free list
        (*old).entnext = *free_efrags;
        *free_efrags = old;
    }

    (*ent).efrag = null_mut();
}

/// R_SplitEntityOnNode core: descend from `node`, and in every non-solid leaf
/// the r_emins/r_emaxs box touches, grab an efrag off the free list and chain
/// it onto the entity (appended via `lastlink`) and the leaf (pushed at the
/// head). `r_pefragtopnode` records the first leaf reached or the first plane
/// that splits the box.
///
/// # Safety
/// `node` must root a finite tree whose leaves are real mleaf_t flagged by
/// negative `contents`; the lifted globals must all be valid writable
/// pointers, with `*lastlink` pointing at the entity chain's tail link.
pub unsafe fn split_entity_on_node(
    node: *mut mnode_t,
    r_addent: *mut entity_t,
    r_emins: &[f32; 3],
    r_emaxs: &[f32; 3],
    r_pefragtopnode: *mut *mut mnode_t,
    lastlink: *mut *mut *mut efrag_t,
    free_efrags: *mut *mut efrag_t,
    on_exhausted: ExhaustedFn,
) {
    if (*node).contents == CONTENTS_SOLID {
        return;
    }

    // add an efrag if the node is a leaf

    if (*node).contents < 0 {
        if (*r_pefragtopnode).is_null() {
            *r_pefragtopnode = node;
        }

        let leaf = node as *mut mleaf_t;

        // grab an efrag off the free list
        let ef = *free_efrags;
        if ef.is_null() {
            if let Some(hook) = on_exhausted {
                hook(); // Con_Printf ("Too many efrags!\n");
            }
            return; // no free fragments...
        }
        *free_efrags = (*ef).entnext;

        (*ef).entity = r_addent;

        // add the entity link
        **lastlink = ef;
        *lastlink = addr_of_mut!((*ef).entnext);
        (*ef).entnext = null_mut();

        // set the leaf links
        (*ef).leaf = leaf;
        (*ef).leafnext = (*leaf).efrags;
        (*leaf).efrags = ef;

        return;
    }

    // NODE_MIXED

    let splitplane = (*node).plane;
    let sides = box_on_plane_side(r_emins, r_emaxs, splitplane);

    if sides == 3 {
        // split on this plane
        // if this is the first splitter of this bmodel, remember it
        if (*r_pefragtopnode).is_null() {
            *r_pefragtopnode = node;
        }
    }

    // recurse down the contacted sides
    if sides & 1 != 0 {
        split_entity_on_node(
            (*node).children[0],
            r_addent,
            r_emins,
            r_emaxs,
            r_pefragtopnode,
            lastlink,
            free_efrags,
            on_exhausted,
        );
    }

    if sides & 2 != 0 {
        split_entity_on_node(
            (*node).children[1],
            r_addent,
            r_emins,
            r_emaxs,
            r_pefragtopnode,
            lastlink,
            free_efrags,
            on_exhausted,
        );
    }
}

/// R_AddEfrags core: link `ent` into every leaf its model's bbox touches.
/// `world_ent` is the cl_entities base (the world is never added) and
/// `world_nodes` is cl.worldmodel->nodes, both lifted to parameters.
///
/// # Safety
/// Same tree requirements as [`split_entity_on_node`]; `ent` and its model
/// must be valid, and `ent->efrag` must be a well-formed (possibly empty)
/// chain.
pub unsafe fn add_efrags(
    ent: *mut entity_t,
    world_ent: *const entity_t,
    world_nodes: *mut mnode_t,
    free_efrags: *mut *mut efrag_t,
    on_exhausted: ExhaustedFn,
) {
    if (*ent).model.is_null() {
        return;
    }

    if ent as *const entity_t == world_ent {
        return; // never add the world
    }

    let r_addent = ent;

    let mut lastlink: *mut *mut efrag_t = addr_of_mut!((*ent).efrag);
    let mut r_pefragtopnode: *mut mnode_t = null_mut();

    let entmodel = (*ent).model;

    let mut r_emins = [0.0f32; 3];
    let mut r_emaxs = [0.0f32; 3];
    for i in 0..3 {
        r_emins[i] = (*ent).origin[i] + (*entmodel).mins[i];
        r_emaxs[i] = (*ent).origin[i] + (*entmodel).maxs[i];
    }

    split_entity_on_node(
        world_nodes,
        r_addent,
        &r_emins,
        &r_emaxs,
        &mut r_pefragtopnode,
        &mut lastlink,
        free_efrags,
        on_exhausted,
    );

    (*ent).topnode = r_pefragtopnode;
}

// ---------------------------------------------------------------------------
// Engine entry points: the C names, over the same globals r_efrag.c used.
// r_pefragtopnode/lastlink/r_emins/r_emaxs/r_addent had no readers outside
// this file in the compiled set, so they become call-local state here.
// ---------------------------------------------------------------------------

#[cfg(feature = "engine")]
mod engine {
    use super::*;
    use crate::ffi::client_state_t;
    use core::ffi::c_char;
    use core::ptr::addr_of;

    const MAX_EDICTS: usize = 2048;

    extern "C" {
        static mut cl: client_state_t;
        static mut cl_entities: [entity_t; MAX_EDICTS];
        fn Con_Printf(fmt: *const c_char, ...);
    }

    unsafe extern "C" fn too_many_efrags() {
        Con_Printf(c"Too many efrags!\n".as_ptr());
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_AddEfrags(ent: *mut entity_t) {
        add_efrags(
            ent,
            addr_of!(cl_entities) as *const entity_t,
            (*cl.worldmodel).nodes,
            addr_of_mut!(cl.free_efrags),
            Some(too_many_efrags),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn R_RemoveEfrags(ent: *mut entity_t) {
        remove_efrags(ent, addr_of_mut!(cl.free_efrags));
    }
}
