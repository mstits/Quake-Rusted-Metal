//! Port of world.c (Phase 4 — the simulation pivot) — server-side world query:
//! BSP hull collision tracing and the entity area tree.
//!
//! This first slice is the pure trace core — `SV_HullPointContents` (point →
//! contents) and `SV_RecursiveHullCheck` (line → trace) plus the box-hull setup
//! (`SV_InitBoxHull`/`SV_HullForBox`) that turns a bounding box into a 6-node
//! BSP so everything clips uniformly. These take a `hull_t` + points and return
//! a result with no `sv`/edict dependency, so they are diff-tested directly
//! against the frozen C reference over box hulls and random clipnode trees.
//!
//! Regime A (not yet promoted): plain Rust fns, harness-driven. The entangled
//! orchestration (SV_Move/SV_LinkEdict/area tree) and the promote follow, with
//! the parallel-sim ownership pivot after byte-exact parity.
#![allow(non_snake_case, non_upper_case_globals)]

use crate::ffi::{dclipnode_t, hull_t, mplane_t, trace_t};
use core::ffi::{c_int, c_short};

extern "C" {
    fn Sys_Error(error: *const core::ffi::c_char, ...);
    fn Con_DPrintf(fmt: *const core::ffi::c_char, ...);
}

const CONTENTS_EMPTY: c_int = -1;
const CONTENTS_SOLID: c_int = -2;
// 1/32 epsilon to keep floating point happy
const DIST_EPSILON: f32 = 0.03125;

#[inline]
unsafe fn dot(n: *const f32, p: *const f32) -> f32 {
    *n * *p + *n.add(1) * *p.add(1) + *n.add(2) * *p.add(2)
}

// ---- box hulls (file-local statics in C) ----
const Z_CLIP: dclipnode_t = dclipnode_t { planenum: 0, children: [0, 0] };
const Z_PLANE: mplane_t = mplane_t {
    normal: [0.0; 3],
    dist: 0.0,
    type_: 0,
    signbits: 0,
    pad: [0; 2],
};
static mut BOX_HULL: hull_t = hull_t {
    clipnodes: core::ptr::null_mut(),
    planes: core::ptr::null_mut(),
    firstclipnode: 0,
    lastclipnode: 0,
    clip_mins: [0.0; 3],
    clip_maxs: [0.0; 3],
};
static mut BOX_CLIPNODES: [dclipnode_t; 6] = [Z_CLIP; 6];
static mut BOX_PLANES: [mplane_t; 6] = [Z_PLANE; 6];

/// Set up the planes and clipnodes so the six floats of a bounding box can be
/// stored out and get a proper hull_t.
pub unsafe fn sv_init_box_hull() {
    BOX_HULL.clipnodes = core::ptr::addr_of_mut!(BOX_CLIPNODES) as *mut dclipnode_t;
    BOX_HULL.planes = core::ptr::addr_of_mut!(BOX_PLANES) as *mut mplane_t;
    BOX_HULL.firstclipnode = 0;
    BOX_HULL.lastclipnode = 5;

    for i in 0..6usize {
        BOX_CLIPNODES[i].planenum = i as c_int;
        let side = i & 1;
        BOX_CLIPNODES[i].children[side] = CONTENTS_EMPTY as c_short;
        if i != 5 {
            BOX_CLIPNODES[i].children[side ^ 1] = (i + 1) as c_short;
        } else {
            BOX_CLIPNODES[i].children[side ^ 1] = CONTENTS_SOLID as c_short;
        }
        BOX_PLANES[i].type_ = (i >> 1) as u8;
        BOX_PLANES[i].normal[i >> 1] = 1.0;
    }
}

/// Bounding boxes are turned into small BSP trees instead of being compared
/// directly. Returns the shared box hull with its six plane distances set.
pub unsafe fn sv_hull_for_box(mins: *const f32, maxs: *const f32) -> *mut hull_t {
    BOX_PLANES[0].dist = *maxs;
    BOX_PLANES[1].dist = *mins;
    BOX_PLANES[2].dist = *maxs.add(1);
    BOX_PLANES[3].dist = *mins.add(1);
    BOX_PLANES[4].dist = *maxs.add(2);
    BOX_PLANES[5].dist = *mins.add(2);
    core::ptr::addr_of_mut!(BOX_HULL)
}

pub unsafe fn sv_hull_point_contents(hull: *mut hull_t, mut num: c_int, p: *const f32) -> c_int {
    while num >= 0 {
        if num < (*hull).firstclipnode || num > (*hull).lastclipnode {
            Sys_Error(c"SV_HullPointContents: bad node number".as_ptr());
        }
        let node = (*hull).clipnodes.offset(num as isize);
        let plane = (*hull).planes.offset((*node).planenum as isize);
        let d = if (*plane).type_ < 3 {
            *p.offset((*plane).type_ as isize) - (*plane).dist
        } else {
            dot((*plane).normal.as_ptr(), p) - (*plane).dist
        };
        num = if d < 0.0 {
            (*node).children[1] as c_int
        } else {
            (*node).children[0] as c_int
        };
    }
    num
}

pub unsafe fn sv_recursive_hull_check(
    hull: *mut hull_t,
    num: c_int,
    p1f: f32,
    p2f: f32,
    p1: *const f32,
    p2: *const f32,
    trace: *mut trace_t,
) -> c_int {
    // check for empty
    if num < 0 {
        if num != CONTENTS_SOLID {
            (*trace).allsolid = 0;
            if num == CONTENTS_EMPTY {
                (*trace).inopen = 1;
            } else {
                (*trace).inwater = 1;
            }
        } else {
            (*trace).startsolid = 1;
        }
        return 1; // empty
    }

    if num < (*hull).firstclipnode || num > (*hull).lastclipnode {
        Sys_Error(c"SV_RecursiveHullCheck: bad node number".as_ptr());
    }

    // find the point distances
    let node = (*hull).clipnodes.offset(num as isize);
    let plane = (*hull).planes.offset((*node).planenum as isize);

    let (t1, t2);
    if (*plane).type_ < 3 {
        t1 = *p1.offset((*plane).type_ as isize) - (*plane).dist;
        t2 = *p2.offset((*plane).type_ as isize) - (*plane).dist;
    } else {
        t1 = dot((*plane).normal.as_ptr(), p1) - (*plane).dist;
        t2 = dot((*plane).normal.as_ptr(), p2) - (*plane).dist;
    }

    if t1 >= 0.0 && t2 >= 0.0 {
        return sv_recursive_hull_check(hull, (*node).children[0] as c_int, p1f, p2f, p1, p2, trace);
    }
    if t1 < 0.0 && t2 < 0.0 {
        return sv_recursive_hull_check(hull, (*node).children[1] as c_int, p1f, p2f, p1, p2, trace);
    }

    // put the crosspoint DIST_EPSILON on the near side
    let mut frac = if t1 < 0.0 {
        (t1 + DIST_EPSILON) / (t1 - t2)
    } else {
        (t1 - DIST_EPSILON) / (t1 - t2)
    };
    if frac < 0.0 {
        frac = 0.0;
    }
    if frac > 1.0 {
        frac = 1.0;
    }

    let mut midf = p1f + (p2f - p1f) * frac;
    let mut mid = [0f32; 3];
    for i in 0..3 {
        mid[i] = *p1.add(i) + frac * (*p2.add(i) - *p1.add(i));
    }

    let side = (t1 < 0.0) as usize;

    // move up to the node
    if sv_recursive_hull_check(
        hull,
        (*node).children[side] as c_int,
        p1f,
        midf,
        p1,
        mid.as_ptr(),
        trace,
    ) == 0
    {
        return 0;
    }

    if sv_hull_point_contents(hull, (*node).children[side ^ 1] as c_int, mid.as_ptr())
        != CONTENTS_SOLID
    {
        // go past the node
        return sv_recursive_hull_check(
            hull,
            (*node).children[side ^ 1] as c_int,
            midf,
            p2f,
            mid.as_ptr(),
            p2,
            trace,
        );
    }

    if (*trace).allsolid != 0 {
        return 0; // never got out of the solid area
    }

    // the other side of the node is solid, this is the impact point
    if side == 0 {
        (*trace).plane.normal = (*plane).normal;
        (*trace).plane.dist = (*plane).dist;
    } else {
        for k in 0..3 {
            (*trace).plane.normal[k] = 0.0 - (*plane).normal[k];
        }
        (*trace).plane.dist = -(*plane).dist;
    }

    while sv_hull_point_contents(hull, (*hull).firstclipnode, mid.as_ptr()) == CONTENTS_SOLID {
        // shouldn't really happen, but does occasionally
        frac -= 0.1;
        if frac < 0.0 {
            (*trace).fraction = midf;
            (*trace).endpos = mid;
            Con_DPrintf(c"backup past 0\n".as_ptr());
            return 0;
        }
        midf = p1f + (p2f - p1f) * frac;
        for i in 0..3 {
            mid[i] = *p1.add(i) + frac * (*p2.add(i) - *p1.add(i));
        }
    }

    (*trace).fraction = midf;
    (*trace).endpos = mid;
    0
}

// ===========================================================================
// Engine orchestration (Regime A → promote). SV_Move and the entity area tree.
// Entangled with sv / the edict arena / the QuakeC VM, so validated at runtime
// (map load drives SV_LinkEdict for every entity + SV_Move via droptofloor).
// ===========================================================================

#[cfg(feature = "engine")]
mod engine {
    use super::{sv_hull_for_box, sv_hull_point_contents, sv_init_box_hull, sv_recursive_hull_check};
    use crate::ffi::{
        edict_t, globalvars_t, hull_t, link_t, mleaf_t, mnode_t, mplane_t, server_t, trace_t,
    };
    use core::ffi::{c_char, c_int, c_uint};
    use core::ptr::{addr_of_mut, null_mut};

    const SOLID_NOT: c_int = 0;
    const SOLID_TRIGGER: c_int = 1;
    const SOLID_BSP: c_int = 4;
    const MOVETYPE_PUSH: c_int = 7;
    const MOVE_NOMONSTERS: c_int = 1;
    const MOVE_MISSILE: c_int = 2;
    const FL_ITEM: c_int = 256;
    const FL_MONSTER: c_int = 32;
    const MAX_ENT_LEAFS: c_int = 16;
    const CONTENTS_SOLID: c_int = -2;
    const CONTENTS_WATER: c_int = -3;
    const CONTENTS_CURRENT_0: c_int = -9;
    const CONTENTS_CURRENT_DOWN: c_int = -14;
    const AREA_DEPTH: c_int = 4;
    const AREA_NODES: usize = 32;

    extern "C" {
        static mut sv: server_t;
        static mut pr_global_struct: *mut globalvars_t;
        fn ClearLink(l: *mut link_t);
        fn RemoveLink(l: *mut link_t);
        fn InsertLinkBefore(l: *mut link_t, before: *mut link_t);
        fn Sys_Error(error: *const c_char, ...);
    }

    #[repr(C)]
    struct AreaNode {
        axis: c_int, // -1 = leaf node
        dist: f32,
        children: [*mut AreaNode; 2],
        trigger_edicts: link_t,
        solid_edicts: link_t,
    }
    const ZERO_LINK: link_t = link_t { prev: null_mut(), next: null_mut() };
    const ZERO_AREANODE: AreaNode = AreaNode {
        axis: 0,
        dist: 0.0,
        children: [null_mut(); 2],
        trigger_edicts: ZERO_LINK,
        solid_edicts: ZERO_LINK,
    };
    static mut SV_AREANODES: [AreaNode; AREA_NODES] = [ZERO_AREANODE; AREA_NODES];
    static mut SV_NUMAREANODES: c_int = 0;

    // mirrors the C moveclip_t local
    struct MoveClip {
        boxmins: [f32; 3],
        boxmaxs: [f32; 3],
        mins: *const f32,
        maxs: *const f32,
        mins2: [f32; 3],
        maxs2: [f32; 3],
        start: *const f32,
        end: *const f32,
        trace: trace_t,
        type_: c_int,
        passedict: *mut edict_t,
    }

    #[inline]
    unsafe fn prog_to_edict(e: c_int) -> *mut edict_t {
        (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
    }
    #[inline]
    unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
        (e as isize - sv.edicts as isize) as c_int
    }
    #[inline]
    unsafe fn edict_from_area(l: *mut link_t) -> *mut edict_t {
        (l as *mut u8).offset(-(core::mem::offset_of!(edict_t, area) as isize)) as *mut edict_t
    }
    // BOX_ON_PLANE_SIDE macro: axis-aligned fast path, else BoxOnPlaneSide()
    #[inline]
    unsafe fn box_on_plane_side(emins: *const f32, emaxs: *const f32, p: *mut mplane_t) -> c_int {
        if (*p).type_ < 3 {
            let t = (*p).type_ as isize;
            if (*p).dist <= *emins.offset(t) {
                1
            } else if (*p).dist >= *emaxs.offset(t) {
                2
            } else {
                3
            }
        } else {
            crate::math::BoxOnPlaneSide(&*(emins as *const [f32; 3]), &*(emaxs as *const [f32; 3]), &*p)
        }
    }

    unsafe fn sv_hull_for_entity(
        ent: *mut edict_t,
        mins: *const f32,
        maxs: *const f32,
        offset: *mut f32,
    ) -> *mut hull_t {
        if (*ent).v.solid == SOLID_BSP as f32 {
            // explicit hulls in the BSP model
            if (*ent).v.movetype != MOVETYPE_PUSH as f32 {
                Sys_Error(c"SOLID_BSP without MOVETYPE_PUSH".as_ptr());
            }
            let model = sv.models[(*ent).v.modelindex as i32 as usize];
            if model.is_null() || (*model).type_ != crate::ffi::modtype_t_mod_brush {
                Sys_Error(c"MOVETYPE_PUSH with a non bsp model".as_ptr());
            }
            let mut size = [0f32; 3];
            for i in 0..3 {
                size[i] = *maxs.add(i) - *mins.add(i);
            }
            let hull = if size[0] < 3.0 {
                addr_of_mut!((*model).hulls[0])
            } else if size[0] <= 32.0 {
                addr_of_mut!((*model).hulls[1])
            } else {
                addr_of_mut!((*model).hulls[2])
            };
            // offset = hull->clip_mins - mins + ent->origin
            for i in 0..3 {
                *offset.add(i) = (*hull).clip_mins[i] - *mins.add(i) + (*ent).v.origin[i];
            }
            hull
        } else {
            // temp hull from bounding box sizes
            let mut hullmins = [0f32; 3];
            let mut hullmaxs = [0f32; 3];
            for i in 0..3 {
                hullmins[i] = (*ent).v.mins[i] - *maxs.add(i);
                hullmaxs[i] = (*ent).v.maxs[i] - *mins.add(i);
            }
            let hull = sv_hull_for_box(hullmins.as_ptr(), hullmaxs.as_ptr());
            for i in 0..3 {
                *offset.add(i) = (*ent).v.origin[i];
            }
            hull
        }
    }

    unsafe fn sv_create_area_node(depth: c_int, mins: *const f32, maxs: *const f32) -> *mut AreaNode {
        let anode = addr_of_mut!(SV_AREANODES[SV_NUMAREANODES as usize]);
        SV_NUMAREANODES += 1;

        ClearLink(addr_of_mut!((*anode).trigger_edicts));
        ClearLink(addr_of_mut!((*anode).solid_edicts));

        if depth == AREA_DEPTH {
            (*anode).axis = -1;
            (*anode).children[0] = null_mut();
            (*anode).children[1] = null_mut();
            return anode;
        }

        let mut size = [0f32; 3];
        for i in 0..3 {
            size[i] = *maxs.add(i) - *mins.add(i);
        }
        (*anode).axis = if size[0] > size[1] { 0 } else { 1 };
        let ax = (*anode).axis as isize;
        (*anode).dist = 0.5 * (*maxs.offset(ax) + *mins.offset(ax));

        let mut mins1 = [0f32; 3];
        let mut maxs1 = [0f32; 3];
        let mut mins2 = [0f32; 3];
        let mut maxs2 = [0f32; 3];
        for i in 0..3 {
            mins1[i] = *mins.add(i);
            mins2[i] = *mins.add(i);
            maxs1[i] = *maxs.add(i);
            maxs2[i] = *maxs.add(i);
        }
        maxs1[ax as usize] = (*anode).dist;
        mins2[ax as usize] = (*anode).dist;

        (*anode).children[0] = sv_create_area_node(depth + 1, mins2.as_ptr(), maxs2.as_ptr());
        (*anode).children[1] = sv_create_area_node(depth + 1, mins1.as_ptr(), maxs1.as_ptr());
        anode
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_ClearWorld() {
        sv_init_box_hull();
        SV_AREANODES = [ZERO_AREANODE; AREA_NODES];
        SV_NUMAREANODES = 0;
        sv_create_area_node(
            0,
            (*sv.worldmodel).mins.as_ptr(),
            (*sv.worldmodel).maxs.as_ptr(),
        );
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_UnlinkEdict(ent: *mut edict_t) {
        if (*ent).area.prev.is_null() {
            return; // not linked in anywhere
        }
        RemoveLink(addr_of_mut!((*ent).area));
        (*ent).area.prev = null_mut();
        (*ent).area.next = null_mut();
    }

    unsafe fn sv_touch_links(ent: *mut edict_t, node: *mut AreaNode) {
        let head = addr_of_mut!((*node).trigger_edicts);
        let mut l = (*node).trigger_edicts.next;
        while l != head {
            let next = (*l).next;
            let touch = edict_from_area(l);
            'skip: {
                if touch == ent {
                    break 'skip;
                }
                if (*touch).v.touch == 0 || (*touch).v.solid != SOLID_TRIGGER as f32 {
                    break 'skip;
                }
                if (*ent).v.absmin[0] > (*touch).v.absmax[0]
                    || (*ent).v.absmin[1] > (*touch).v.absmax[1]
                    || (*ent).v.absmin[2] > (*touch).v.absmax[2]
                    || (*ent).v.absmax[0] < (*touch).v.absmin[0]
                    || (*ent).v.absmax[1] < (*touch).v.absmin[1]
                    || (*ent).v.absmax[2] < (*touch).v.absmin[2]
                {
                    break 'skip;
                }
                let old_self = (*pr_global_struct).self_;
                let old_other = (*pr_global_struct).other;

                (*pr_global_struct).self_ = edict_to_prog(touch);
                (*pr_global_struct).other = edict_to_prog(ent);
                (*pr_global_struct).time = sv.time as f32;
                crate::pr_exec::pr_execute_program((*touch).v.touch);

                (*pr_global_struct).self_ = old_self;
                (*pr_global_struct).other = old_other;
            }
            l = next;
        }

        if (*node).axis == -1 {
            return;
        }
        if (*ent).v.absmax[(*node).axis as usize] > (*node).dist {
            sv_touch_links(ent, (*node).children[0]);
        }
        if (*ent).v.absmin[(*node).axis as usize] < (*node).dist {
            sv_touch_links(ent, (*node).children[1]);
        }
    }

    unsafe fn sv_find_touched_leafs(ent: *mut edict_t, node: *mut mnode_t) {
        if (*node).contents == CONTENTS_SOLID {
            return;
        }
        if (*node).contents < 0 {
            if (*ent).num_leafs == MAX_ENT_LEAFS {
                return;
            }
            let leaf = node as *mut mleaf_t;
            let leafnum = leaf.offset_from((*sv.worldmodel).leafs) - 1;
            (*ent).leafnums[(*ent).num_leafs as usize] = leafnum as i16;
            (*ent).num_leafs += 1;
            return;
        }
        let splitplane = (*node).plane;
        let sides = box_on_plane_side((*ent).v.absmin.as_ptr(), (*ent).v.absmax.as_ptr(), splitplane);
        if sides & 1 != 0 {
            sv_find_touched_leafs(ent, (*node).children[0]);
        }
        if sides & 2 != 0 {
            sv_find_touched_leafs(ent, (*node).children[1]);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_LinkEdict(ent: *mut edict_t, touch_triggers: c_uint) {
        if !(*ent).area.prev.is_null() {
            SV_UnlinkEdict(ent); // unlink from old position
        }
        if ent == sv.edicts {
            return; // don't add the world
        }
        if (*ent).free != 0 {
            return;
        }

        // set the abs box
        for i in 0..3 {
            (*ent).v.absmin[i] = (*ent).v.origin[i] + (*ent).v.mins[i];
            (*ent).v.absmax[i] = (*ent).v.origin[i] + (*ent).v.maxs[i];
        }
        // expanded abs sizes for easier pickup
        if (*ent).v.flags as c_int & FL_ITEM != 0 {
            (*ent).v.absmin[0] -= 15.0;
            (*ent).v.absmin[1] -= 15.0;
            (*ent).v.absmax[0] += 15.0;
            (*ent).v.absmax[1] += 15.0;
        } else {
            (*ent).v.absmin[0] -= 1.0;
            (*ent).v.absmin[1] -= 1.0;
            (*ent).v.absmin[2] -= 1.0;
            (*ent).v.absmax[0] += 1.0;
            (*ent).v.absmax[1] += 1.0;
            (*ent).v.absmax[2] += 1.0;
        }

        // link to PVS leafs
        (*ent).num_leafs = 0;
        if (*ent).v.modelindex != 0.0 {
            sv_find_touched_leafs(ent, (*sv.worldmodel).nodes);
        }

        if (*ent).v.solid == SOLID_NOT as f32 {
            return;
        }

        // find the first node that the ent's box crosses
        let mut node = addr_of_mut!(SV_AREANODES[0]);
        loop {
            if (*node).axis == -1 {
                break;
            }
            if (*ent).v.absmin[(*node).axis as usize] > (*node).dist {
                node = (*node).children[0];
            } else if (*ent).v.absmax[(*node).axis as usize] < (*node).dist {
                node = (*node).children[1];
            } else {
                break; // crosses the node
            }
        }

        // link it in
        if (*ent).v.solid == SOLID_TRIGGER as f32 {
            InsertLinkBefore(addr_of_mut!((*ent).area), addr_of_mut!((*node).trigger_edicts));
        } else {
            InsertLinkBefore(addr_of_mut!((*ent).area), addr_of_mut!((*node).solid_edicts));
        }

        if touch_triggers != 0 {
            sv_touch_links(ent, addr_of_mut!(SV_AREANODES[0]));
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_PointContents(p: *const f32) -> c_int {
        let mut cont = sv_hull_point_contents(addr_of_mut!((*sv.worldmodel).hulls[0]), 0, p);
        if cont <= CONTENTS_CURRENT_0 && cont >= CONTENTS_CURRENT_DOWN {
            cont = CONTENTS_WATER;
        }
        cont
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_TruePointContents(p: *const f32) -> c_int {
        sv_hull_point_contents(addr_of_mut!((*sv.worldmodel).hulls[0]), 0, p)
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_TestEntityPosition(ent: *mut edict_t) -> *mut edict_t {
        let trace = SV_Move(
            (*ent).v.origin.as_ptr(),
            (*ent).v.mins.as_ptr(),
            (*ent).v.maxs.as_ptr(),
            (*ent).v.origin.as_ptr(),
            0,
            ent,
        );
        if trace.startsolid != 0 {
            sv.edicts
        } else {
            null_mut()
        }
    }

    // qboolean SV_RecursiveHullCheck — referenced externally (chase.c)
    #[no_mangle]
    pub unsafe extern "C" fn SV_RecursiveHullCheck(
        hull: *mut hull_t,
        num: c_int,
        p1f: f32,
        p2f: f32,
        p1: *mut f32,
        p2: *mut f32,
        trace: *mut trace_t,
    ) -> c_int {
        sv_recursive_hull_check(hull, num, p1f, p2f, p1, p2, trace)
    }

    unsafe fn sv_clip_move_to_entity(
        ent: *mut edict_t,
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
    ) -> trace_t {
        let mut trace: trace_t = core::mem::zeroed();
        trace.fraction = 1.0;
        trace.allsolid = 1;
        trace.endpos = [*end, *end.add(1), *end.add(2)];

        let mut offset = [0f32; 3];
        let hull = sv_hull_for_entity(ent, mins, maxs, offset.as_mut_ptr());

        let mut start_l = [0f32; 3];
        let mut end_l = [0f32; 3];
        for i in 0..3 {
            start_l[i] = *start.add(i) - offset[i];
            end_l[i] = *end.add(i) - offset[i];
        }

        sv_recursive_hull_check(
            hull,
            (*hull).firstclipnode,
            0.0,
            1.0,
            start_l.as_ptr(),
            end_l.as_ptr(),
            &mut trace,
        );

        if trace.fraction != 1.0 {
            for i in 0..3 {
                trace.endpos[i] += offset[i];
            }
        }
        if trace.fraction < 1.0 || trace.startsolid != 0 {
            trace.ent = ent;
        }
        trace
    }

    unsafe fn sv_clip_to_links(node: *mut AreaNode, clip: *mut MoveClip) {
        let head = addr_of_mut!((*node).solid_edicts);
        let mut l = (*node).solid_edicts.next;
        while l != head {
            let next = (*l).next;
            let touch = edict_from_area(l);
            'skip: {
                if (*touch).v.solid == SOLID_NOT as f32 {
                    break 'skip;
                }
                if touch == (*clip).passedict {
                    break 'skip;
                }
                if (*touch).v.solid == SOLID_TRIGGER as f32 {
                    Sys_Error(c"Trigger in clipping list".as_ptr());
                }
                if (*clip).type_ == MOVE_NOMONSTERS && (*touch).v.solid != SOLID_BSP as f32 {
                    break 'skip;
                }
                if (*clip).boxmins[0] > (*touch).v.absmax[0]
                    || (*clip).boxmins[1] > (*touch).v.absmax[1]
                    || (*clip).boxmins[2] > (*touch).v.absmax[2]
                    || (*clip).boxmaxs[0] < (*touch).v.absmin[0]
                    || (*clip).boxmaxs[1] < (*touch).v.absmin[1]
                    || (*clip).boxmaxs[2] < (*touch).v.absmin[2]
                {
                    break 'skip;
                }
                if !(*clip).passedict.is_null()
                    && (*(*clip).passedict).v.size[0] != 0.0
                    && (*touch).v.size[0] == 0.0
                {
                    break 'skip; // points never interact
                }
                if (*clip).trace.allsolid != 0 {
                    return;
                }
                if !(*clip).passedict.is_null() {
                    if prog_to_edict((*touch).v.owner) == (*clip).passedict {
                        break 'skip; // don't clip against own missiles
                    }
                    if prog_to_edict((*(*clip).passedict).v.owner) == touch {
                        break 'skip; // don't clip against owner
                    }
                }

                let mut trace = if (*touch).v.flags as c_int & FL_MONSTER != 0 {
                    sv_clip_move_to_entity(
                        touch,
                        (*clip).start,
                        (*clip).mins2.as_ptr(),
                        (*clip).maxs2.as_ptr(),
                        (*clip).end,
                    )
                } else {
                    sv_clip_move_to_entity(
                        touch,
                        (*clip).start,
                        (*clip).mins,
                        (*clip).maxs,
                        (*clip).end,
                    )
                };
                if trace.allsolid != 0 || trace.startsolid != 0 || trace.fraction < (*clip).trace.fraction
                {
                    trace.ent = touch;
                    if (*clip).trace.startsolid != 0 {
                        (*clip).trace = trace;
                        (*clip).trace.startsolid = 1;
                    } else {
                        (*clip).trace = trace;
                    }
                } else if trace.startsolid != 0 {
                    (*clip).trace.startsolid = 1;
                }
            }
            l = next;
        }

        if (*node).axis == -1 {
            return;
        }
        if (*clip).boxmaxs[(*node).axis as usize] > (*node).dist {
            sv_clip_to_links((*node).children[0], clip);
        }
        if (*clip).boxmins[(*node).axis as usize] < (*node).dist {
            sv_clip_to_links((*node).children[1], clip);
        }
    }

    unsafe fn sv_move_bounds(
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
        boxmins: *mut f32,
        boxmaxs: *mut f32,
    ) {
        for i in 0..3 {
            if *end.add(i) > *start.add(i) {
                *boxmins.add(i) = *start.add(i) + *mins.add(i) - 1.0;
                *boxmaxs.add(i) = *end.add(i) + *maxs.add(i) + 1.0;
            } else {
                *boxmins.add(i) = *end.add(i) + *mins.add(i) - 1.0;
                *boxmaxs.add(i) = *start.add(i) + *maxs.add(i) + 1.0;
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn SV_Move(
        start: *const f32,
        mins: *const f32,
        maxs: *const f32,
        end: *const f32,
        type_: c_int,
        passedict: *mut edict_t,
    ) -> trace_t {
        let mut clip: MoveClip = core::mem::zeroed();

        // clip to world
        clip.trace = sv_clip_move_to_entity(sv.edicts, start, mins, maxs, end);
        clip.start = start;
        clip.end = end;
        clip.mins = mins;
        clip.maxs = maxs;
        clip.type_ = type_;
        clip.passedict = passedict;

        if type_ == MOVE_MISSILE {
            for i in 0..3 {
                clip.mins2[i] = -15.0;
                clip.maxs2[i] = 15.0;
            }
        } else {
            for i in 0..3 {
                clip.mins2[i] = *mins.add(i);
                clip.maxs2[i] = *maxs.add(i);
            }
        }

        // bounding box of the entire move
        sv_move_bounds(
            start,
            clip.mins2.as_ptr(),
            clip.maxs2.as_ptr(),
            end,
            clip.boxmins.as_mut_ptr(),
            clip.boxmaxs.as_mut_ptr(),
        );

        // clip to entities
        sv_clip_to_links(addr_of_mut!(SV_AREANODES[0]), &mut clip);

        clip.trace
    }
}
