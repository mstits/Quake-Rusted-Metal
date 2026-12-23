//! Entity-island classification for the parallel server simulation.
//!
//! `SV_Physics` is sequential because entities interact: a `think` can touch or
//! spawn anything, a pusher moves whatever it overlaps, and a mover's collision
//! clips against — and fires touch functions on — other entities, all resolved
//! in index order. To parallelize byte-exactly you must *prove* an entity can't
//! interact with any other this frame.
//!
//! `classify` does exactly that, conservatively: an entity is parallel-safe only
//! if it is active, no `think` will run for it this frame, it is not a pusher,
//! and its swept bounding box is disjoint from every other active entity's swept
//! box. Any doubt -> left serial. The parallel-safe set steps via the work pool;
//! everyone else runs in the original index-ordered loop, so observable results
//! are unchanged.
//!
//! This module is pure (per-entity descriptors in, a bool mask out — no globals)
//! so it is unit-testable on its own, ahead of the live `SV_Physics` wiring. The
//! engine builds the descriptors from each edict (absmin/absmax expanded by the
//! frame's move, nextthink vs sv.time, movetype).

use crate::ffi::edict_t;
use std::collections::HashMap;

const MOVETYPE_PUSH: f32 = 7.0;
/// Collision epsilon + slop, added to every face of the swept box so the overlap
/// test is conservative (it must never miss a possible interaction).
const SWEEP_MARGIN: f32 = 1.0;

/// Build an island descriptor from an edict's live state for this frame.
///
/// The swept box conservatively covers the entity's whole potential move: its
/// abs box (origin +/- size, as SV_LinkEdict set it) extended by `velocity *
/// frametime` in the move direction, with the extra downward gravity displacement
/// on z and a margin on every face. FlyMove only ever moves *less* than
/// `velocity * frametime` (it slides and stops), so this is an over-estimate —
/// which is the safe direction: an over-large box marks more entities serial,
/// never fewer. `think_safe` mirrors SV_RunThink's "nextthink is due" test.
///
/// # Safety
/// `ent` must point to a live edict.
pub unsafe fn describe(ent: *const edict_t, sv_time: f64, frametime: f64, gravity: f32) -> EntDesc {
    let v = &(*ent).v;
    let ft = frametime as f32;
    let mut min = v.absmin;
    let mut max = v.absmax;
    for k in 0..3 {
        let mut m = v.velocity[k] * ft;
        if k == 2 {
            m -= gravity * ft * ft; // gravity adds downward displacement this frame
        }
        if m < 0.0 {
            min[k] += m;
        } else {
            max[k] += m;
        }
        min[k] -= SWEEP_MARGIN;
        max[k] += SWEEP_MARGIN;
    }
    let nextthink = v.nextthink;
    EntDesc {
        bounds: Aabb { min, max },
        // SV_RunThink runs the think iff 0 < nextthink <= sv.time + frametime
        think_safe: nextthink <= 0.0 || (nextthink as f64) > sv_time + frametime,
        is_pusher: v.movetype == MOVETYPE_PUSH,
        active: (*ent).free == 0,
    }
}

/// Axis-aligned box.
#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    #[inline]
    pub fn overlaps(&self, o: &Aabb) -> bool {
        self.min[0] <= o.max[0]
            && self.max[0] >= o.min[0]
            && self.min[1] <= o.max[1]
            && self.max[1] >= o.min[1]
            && self.min[2] <= o.max[2]
            && self.max[2] >= o.min[2]
    }
}

/// Per-entity input to the classifier.
#[derive(Clone, Copy, Debug)]
pub struct EntDesc {
    /// The entity's bounding box for this frame, already expanded by the move it
    /// is about to make (so an overlap means a *possible* collision).
    pub bounds: Aabb,
    /// No `think` will run for this entity this frame (nextthink not due).
    pub think_safe: bool,
    /// MOVETYPE_PUSH — moves other entities, never parallel-safe.
    pub is_pusher: bool,
    /// A real, in-use entity the physics loop steps (not free / the world).
    pub active: bool,
}

/// Grid cell size for the broad phase. A touch larger than a typical entity's
/// per-frame swept box keeps occupancy low while spanning few cells.
const CELL: f32 = 128.0;

#[inline]
fn cell(p: f32) -> i32 {
    (p / CELL).floor() as i32
}

/// D-SI-1: a non-finite bound (hostile QC `setorigin(e, 1e30)` or an
/// overflowing velocity reaching the swept box) saturates `cell()` to
/// ±i32::MAX — the span loop below would sweep ~2^31 cells per axis and hang
/// the server for the frame. Such an entity is never parallel-safe (it runs
/// on the vanilla serial path instead) and must never enter the grid.
#[inline]
fn bounds_finite(b: &Aabb) -> bool {
    b.min.iter().chain(b.max.iter()).all(|v| v.is_finite())
}

/// Reusable working buffers for `classify`, so the per-frame server hot path can
/// keep them across frames instead of allocating a fresh grid + mask each time.
#[derive(Default)]
pub struct ClassifyScratch {
    grid: HashMap<(i32, i32, i32), Vec<usize>>,
    safe: Vec<bool>,
}

impl ClassifyScratch {
    /// Classify reusing the internal buffers; returns the safe-mask slice.
    /// Same result as the free `classify`, no per-call allocation in steady state
    /// (the grid keeps its buckets via `clear`, the mask its capacity).
    pub fn classify(&mut self, ents: &[EntDesc]) -> &[bool] {
        // first cut: think-safe, non-pusher, active, finite bounds (D-SI-1)
        self.safe.clear();
        self.safe.extend(
            ents.iter()
                .map(|e| e.active && e.think_safe && !e.is_pusher && bounds_finite(&e.bounds)),
        );

        // broad phase: bucket every active entity into the grid cells its box spans.
        // clear() per cell keeps the inner Vec allocations; remove fully-empty cells.
        for v in self.grid.values_mut() {
            v.clear();
        }
        for (i, e) in ents.iter().enumerate() {
            if !e.active || !bounds_finite(&e.bounds) {
                continue;
            }
            let b = &e.bounds;
            for cx in cell(b.min[0])..=cell(b.max[0]) {
                for cy in cell(b.min[1])..=cell(b.max[1]) {
                    for cz in cell(b.min[2])..=cell(b.max[2]) {
                        self.grid.entry((cx, cy, cz)).or_default().push(i);
                    }
                }
            }
        }

        // any overlapping pair of active entities disqualifies BOTH (a mover that
        // can touch another, or be touched, must stay in the serial order)
        for occ in self.grid.values() {
            for a in 0..occ.len() {
                for b in (a + 1)..occ.len() {
                    let (i, j) = (occ[a], occ[b]);
                    if ents[i].bounds.overlaps(&ents[j].bounds) {
                        self.safe[i] = false;
                        self.safe[j] = false;
                    }
                }
            }
        }
        &self.safe
    }
}

/// Returns a mask, one bool per entity: true = safe to step in parallel this
/// frame. Conservative — any spatial overlap with another active entity, any
/// possible think, any pusher, or inactivity leaves it false (serial). Allocates;
/// the per-frame server path uses `ClassifyScratch` instead.
pub fn classify(ents: &[EntDesc]) -> Vec<bool> {
    ClassifyScratch::default().classify(ents).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(c: [f32; 3], h: f32) -> Aabb {
        Aabb { min: [c[0] - h, c[1] - h, c[2] - h], max: [c[0] + h, c[1] + h, c[2] + h] }
    }
    fn ent(c: [f32; 3], h: f32) -> EntDesc {
        EntDesc { bounds: boxed(c, h), think_safe: true, is_pusher: false, active: true }
    }

    #[test]
    fn disjoint_pair_both_safe() {
        let e = vec![ent([0.0, 0.0, 0.0], 16.0), ent([1000.0, 0.0, 0.0], 16.0)];
        assert_eq!(classify(&e), vec![true, true]);
    }

    /// D-SI-1: non-finite bounds must not hang the classifier (saturating
    /// cell casts used to sweep ~2^31 cells per axis) and the entity must
    /// fall back to the serial path (never parallel-safe). The test proving
    /// non-hang is that it completes at all.
    #[test]
    fn nonfinite_bounds_never_safe_and_never_hangs() {
        let mut e: Vec<EntDesc> = (0..64)
            .map(|i| ent([i as f32 * 500.0, 0.0, 0.0], 16.0))
            .collect();
        e.push(EntDesc {
            bounds: Aabb { min: [-f32::INFINITY; 3], max: [f32::INFINITY; 3] },
            think_safe: true,
            is_pusher: false,
            active: true,
        });
        let mask = classify(&e);
        assert!(!mask[64], "non-finite entity must not be parallel-safe");
        assert!(mask[..64].iter().all(|s| *s), "finite entities unaffected");

        let mut e2: Vec<EntDesc> = (0..8)
            .map(|i| ent([i as f32 * 500.0, 0.0, 0.0], 16.0))
            .collect();
        e2.push(EntDesc {
            bounds: Aabb { min: [f32::NAN; 3], max: [f32::NAN; 3] },
            think_safe: true,
            is_pusher: false,
            active: true,
        });
        assert!(!classify(&e2)[8]);
    }

    #[test]
    fn overlapping_pair_both_serial() {
        let e = vec![ent([0.0, 0.0, 0.0], 16.0), ent([8.0, 0.0, 0.0], 16.0)];
        assert_eq!(classify(&e), vec![false, false]);
    }

    #[test]
    fn touching_edges_overlap() {
        // boxes that share a face overlap (<= / >=) -> conservative serial
        let e = vec![ent([0.0, 0.0, 0.0], 10.0), ent([20.0, 0.0, 0.0], 10.0)];
        assert_eq!(classify(&e), vec![false, false]);
    }

    #[test]
    fn think_due_is_serial() {
        let mut a = ent([0.0, 0.0, 0.0], 16.0);
        a.think_safe = false;
        let e = vec![a, ent([1000.0, 0.0, 0.0], 16.0)];
        assert_eq!(classify(&e), vec![false, true]);
    }

    #[test]
    fn pusher_is_serial() {
        let mut a = ent([0.0, 0.0, 0.0], 16.0);
        a.is_pusher = true;
        let e = vec![a, ent([1000.0, 0.0, 0.0], 16.0)];
        assert_eq!(classify(&e), vec![false, true]);
    }

    #[test]
    fn inactive_is_never_safe() {
        let mut a = ent([0.0, 0.0, 0.0], 16.0);
        a.active = false;
        assert_eq!(classify(&[a]), vec![false]);
    }

    #[test]
    fn overlap_with_a_noncandidate_still_disqualifies() {
        // an independent mover that overlaps a thinking monster must stay serial:
        // its move could collide with and fire the monster's touch
        let mut monster = ent([0.0, 0.0, 0.0], 24.0);
        monster.think_safe = false; // a non-candidate
        let mover = ent([10.0, 0.0, 0.0], 16.0); // overlaps the monster
        let far = ent([2000.0, 0.0, 0.0], 16.0);
        assert_eq!(classify(&[monster, mover, far]), vec![false, false, true]);
    }

    #[test]
    fn chain_a_b_overlap_c_free() {
        // A overlaps B, B overlaps C is false, A-C disjoint -> only the
        // overlapping A,B go serial; C stays parallel
        let a = ent([0.0, 0.0, 0.0], 16.0);
        let b = ent([20.0, 0.0, 0.0], 16.0); // overlaps A (gap 20, half 16+16=32)
        let c = ent([3000.0, 0.0, 0.0], 16.0);
        assert_eq!(classify(&[a, b, c]), vec![false, false, true]);
    }

    #[test]
    fn cross_cell_overlap_is_found() {
        // boxes straddling a 128-grid boundary must still be detected as
        // overlapping (both inserted into the shared cells)
        let a = ent([120.0, 0.0, 0.0], 20.0); // spans cells 0 and 1 on x
        let b = ent([130.0, 0.0, 0.0], 20.0);
        assert_eq!(classify(&[a, b]), vec![false, false]);
    }

    #[test]
    fn many_disjoint_all_safe() {
        let e: Vec<EntDesc> = (0..1000).map(|i| ent([i as f32 * 500.0, 0.0, 0.0], 16.0)).collect();
        assert!(classify(&e).into_iter().all(|s| s));
    }

    fn edict() -> edict_t {
        unsafe { std::mem::zeroed() }
    }

    #[test]
    fn describe_swept_box_extends_along_velocity() {
        let mut e = edict();
        e.v.absmin = [-16.0; 3];
        e.v.absmax = [16.0; 3];
        e.v.velocity = [100.0, 0.0, 0.0]; // +x at 100 u/s
        e.v.nextthink = -1.0;
        let d = unsafe { describe(&e, 0.0, 0.05, 0.0) };
        assert!(d.bounds.max[0] >= 16.0 + 5.0); // +5 (100*0.05) + margin
        assert!(d.bounds.min[0] <= -16.0); // only the margin on the trailing face
        assert!(d.think_safe && !d.is_pusher && d.active);
    }

    #[test]
    fn describe_gravity_extends_box_down() {
        let mut e = edict();
        e.v.absmin = [-16.0; 3];
        e.v.absmax = [16.0; 3];
        e.v.nextthink = -1.0;
        let d = unsafe { describe(&e, 0.0, 0.05, 800.0) };
        // gravity*ft^2 = 800*0.0025 = 2 of extra downward sweep
        assert!(d.bounds.min[2] <= -16.0 - 2.0);
    }

    #[test]
    fn describe_think_due_is_not_safe() {
        let mut e = edict();
        e.v.nextthink = 0.04; // 0 < 0.04 <= sv.time+frametime (0.05) -> think runs
        assert!(!unsafe { describe(&e, 0.0, 0.05, 0.0) }.think_safe);
    }

    #[test]
    fn describe_think_later_is_safe() {
        let mut e = edict();
        e.v.nextthink = 1.0; // not due this frame
        assert!(unsafe { describe(&e, 0.0, 0.05, 0.0) }.think_safe);
    }

    #[test]
    fn describe_pusher_and_free() {
        let mut p = edict();
        p.v.movetype = 7.0; // MOVETYPE_PUSH
        assert!(unsafe { describe(&p, 0.0, 0.05, 0.0) }.is_pusher);

        let mut f = edict();
        f.free = 1;
        assert!(!unsafe { describe(&f, 0.0, 0.05, 0.0) }.active);
    }
}
