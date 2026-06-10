//! Differential parity for the live r_efrag.c cores: the frozen C reference
//! (cref/r_efrag_ref.c) vs quakecore::r_efrag, over random synthetic BSP
//! trees with real mleaf_t leaves, a synthetic efrag free pool, and fuzzed
//! add/remove sequences. After each identical sequence the FULL final state
//! is compared: per-leaf chain contents AND order, per-entity chains, the
//! free-list order, every entity's topnode, and the count of "Too many
//! efrags!" overflow events. Covered: R_AddEfrags / R_SplitEntityOnNode /
//! R_RemoveEfrags (R_SplitEntityOnNode2 and R_StoreEfrags are dead in the
//! compiled set and were deleted, not ported).

use quakecore::ffi::{efrag_t, entity_t, mleaf_t, mnode_t, model_t, mplane_t};
use quakecore::r_efrag;
use std::ffi::c_int;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};

extern "C" {
    fn Ref_R_RemoveEfrags(ent: *mut entity_t, free_efrags: *mut *mut efrag_t);
    fn Ref_R_AddEfrags(
        ent: *mut entity_t,
        world_ent: *mut entity_t,
        world_nodes: *mut mnode_t,
        free_efrags: *mut *mut efrag_t,
        on_exhausted: unsafe extern "C" fn(),
    );
}

static EXHAUSTED: AtomicU64 = AtomicU64::new(0);
unsafe extern "C" fn count_exhausted() {
    EXHAUSTED.fetch_add(1, Ordering::Relaxed);
}

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
    /// float in [-range, range]
    fn frange(&mut self, range: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        ((t * 2.0 - 1.0) * range as f64) as f32
    }
}

/// A synthetic world: nodes whose children are either real mleaf_t (contents
/// < 0, cast to *mut mnode_t exactly like the engine) or strictly-later nodes
/// (so traversal terminates), an efrag free pool, and entities with random
/// bboxes. entities[0] plays the cl_entities world slot.
struct SynthWorld {
    nodes: Vec<mnode_t>,
    leaves: Vec<mleaf_t>,
    efrags: Vec<efrag_t>,
    free_head: *mut efrag_t,
    entities: Vec<entity_t>,
    _models: Vec<model_t>,
    _planes: Vec<mplane_t>,
}

fn build_world(rng: &mut Rng) -> SynthWorld {
    let nnodes = 1 + (rng.u32() % 24) as usize;
    let nleaves = 4 + (rng.u32() % 8) as usize;
    let nefrags = 4 + (rng.u32() % 96) as usize;
    let nents = 4 + (rng.u32() % 16) as usize;

    let mut planes: Vec<mplane_t> = Vec::with_capacity(nnodes);
    for _ in 0..nnodes {
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        let r = rng.u32() % 4;
        if r < 3 {
            // axial: the BOX_ON_PLANE_SIDE macro fast path
            pl.type_ = r as u8;
            pl.normal[r as usize] = 1.0;
        } else {
            pl.type_ = 3;
            pl.normal = [rng.frange(1.0), rng.frange(1.0), rng.frange(1.0)];
        }
        // snap half the dists to the same 16-grid the entity boxes use so the
        // macro's <= / >= boundaries actually tie
        pl.dist = if rng.u32() % 2 == 0 {
            ((rng.u32() % 128) as f32 - 64.0) * 16.0
        } else {
            rng.frange(900.0)
        };
        let mut signbits = 0u8;
        for (i, n) in pl.normal.iter().enumerate() {
            if *n < 0.0 {
                signbits |= 1 << i;
            }
        }
        pl.signbits = signbits;
        planes.push(pl);
    }

    // leaves: real mleaf_t with live efrags fields; contents -1..-6 so both
    // the CONTENTS_SOLID (-2) early-out and the chaining path are exercised
    let mut leaves: Vec<mleaf_t> = Vec::with_capacity(nleaves);
    for _ in 0..nleaves {
        let mut leaf: mleaf_t = unsafe { std::mem::zeroed() };
        leaf.contents = -(1 + (rng.u32() % 6) as c_int);
        leaves.push(leaf);
    }

    // nodes, children wired in a second pass (stable addresses)
    let mut nodes: Vec<mnode_t> = Vec::with_capacity(nnodes);
    for i in 0..nnodes {
        let mut nd: mnode_t = unsafe { std::mem::zeroed() };
        nd.contents = 0;
        nd.plane = &mut planes[i] as *mut mplane_t;
        nodes.push(nd);
    }
    for i in 0..nnodes {
        for s in 0..2 {
            let child = if i + 1 >= nnodes || rng.u32() % 2 == 0 {
                &mut leaves[(rng.u32() as usize) % nleaves] as *mut mleaf_t as *mut mnode_t
            } else {
                let lo = i + 1;
                let pick = lo + (rng.u32() as usize) % (nnodes - lo);
                &mut nodes[pick] as *mut mnode_t
            };
            nodes[i].children[s] = child;
        }
    }

    let efrags: Vec<efrag_t> = vec![unsafe { std::mem::zeroed() }; nefrags];

    let mut models: Vec<model_t> = Vec::with_capacity(nents);
    let mut entities: Vec<entity_t> = Vec::with_capacity(nents);
    for _ in 0..nents {
        let mut m: model_t = unsafe { std::mem::zeroed() };
        for i in 0..3 {
            // sometimes 16-grid-aligned so plane dists tie exactly
            if rng.u32() % 2 == 0 {
                m.mins[i] = -((rng.u32() % 16) as f32) * 16.0;
                m.maxs[i] = (1 + rng.u32() % 16) as f32 * 16.0;
            } else {
                let a = rng.frange(300.0);
                let b = rng.frange(300.0);
                m.mins[i] = a.min(b);
                m.maxs[i] = a.max(b);
            }
        }
        models.push(m);

        let mut e: entity_t = unsafe { std::mem::zeroed() };
        for i in 0..3 {
            e.origin[i] = if rng.u32() % 2 == 0 {
                ((rng.u32() % 128) as f32 - 64.0) * 16.0
            } else {
                rng.frange(1000.0)
            };
        }
        entities.push(e);
    }
    // model pointers wired after both vecs stop growing; ~1/8 get no model
    // (the R_AddEfrags early-return)
    for (i, e) in entities.iter_mut().enumerate() {
        e.model = if rng.u32() % 8 == 0 {
            null_mut()
        } else {
            &mut models[i] as *mut model_t
        };
    }

    let mut w = SynthWorld {
        nodes,
        leaves,
        efrags,
        free_head: null_mut(),
        entities,
        _models: models,
        _planes: planes,
    };
    reset_world(&mut w);
    w
}

/// Re-zero all mutable linkage: the efrag pool (re-chained onto the free
/// list in index order, as CL_ClearState does), leaf chains, entity chains
/// and topnodes. Run before each implementation so both see identical state.
fn reset_world(w: &mut SynthWorld) {
    let n = w.efrags.len();
    let base = w.efrags.as_mut_ptr();
    for i in 0..n {
        w.efrags[i] = unsafe { std::mem::zeroed() };
        w.efrags[i].entnext = if i + 1 < n { unsafe { base.add(i + 1) } } else { null_mut() };
    }
    w.free_head = base;
    for leaf in w.leaves.iter_mut() {
        leaf.efrags = null_mut();
    }
    for e in w.entities.iter_mut() {
        e.efrag = null_mut();
        e.topnode = null_mut();
    }
}

/// The final state, normalized to pool/array indices so the C and Rust runs
/// (same memory, run twice) compare exactly — including chain order.
#[derive(Debug, PartialEq)]
struct Snapshot {
    leaf_chains: Vec<Vec<(usize, usize)>>, // per leaf: (efrag idx, entity idx) in chain order
    ent_chains: Vec<Vec<(usize, usize)>>,  // per entity: (efrag idx, leaf idx) in chain order
    ent_topnode: Vec<isize>,               // -1 none, node idx, or 10000+leaf idx
    free_list: Vec<usize>,                 // efrag idx in list order
    exhausted: u64,
}

/// Index of `p` inside the pool starting at `base` with `len` elements,
/// via address arithmetic (a stray pointer panics instead of being UB).
fn pool_idx<T>(p: *const T, base: *const T, len: usize, what: &str) -> usize {
    let off = (p as usize).wrapping_sub(base as usize);
    let size = std::mem::size_of::<T>();
    assert!(
        off % size == 0 && off / size < len,
        "{what} ptr {p:?} outside pool {base:?}+{len}"
    );
    off / size
}

fn snapshot(w: &SynthWorld, exhausted: u64) -> Snapshot {
    let cap = w.efrags.len() + 1;
    let ef_idx = |p: *const efrag_t| pool_idx(p, w.efrags.as_ptr(), w.efrags.len(), "efrag");
    let ent_idx = |p: *const entity_t| pool_idx(p, w.entities.as_ptr(), w.entities.len(), "entity");
    let leaf_idx = |p: *const mleaf_t| pool_idx(p, w.leaves.as_ptr(), w.leaves.len(), "leaf");

    let mut leaf_chains = Vec::with_capacity(w.leaves.len());
    for leaf in w.leaves.iter() {
        let mut chain = Vec::new();
        let mut ef = leaf.efrags as *const efrag_t;
        while !ef.is_null() {
            assert!(chain.len() < cap, "leaf chain cycle");
            unsafe { chain.push((ef_idx(ef), ent_idx((*ef).entity))) };
            ef = unsafe { (*ef).leafnext };
        }
        leaf_chains.push(chain);
    }

    let mut ent_chains = Vec::with_capacity(w.entities.len());
    let mut ent_topnode = Vec::with_capacity(w.entities.len());
    for e in w.entities.iter() {
        let mut chain = Vec::new();
        let mut ef = e.efrag as *const efrag_t;
        while !ef.is_null() {
            assert!(chain.len() < cap, "entity chain cycle");
            unsafe { chain.push((ef_idx(ef), leaf_idx((*ef).leaf))) };
            ef = unsafe { (*ef).entnext };
        }
        ent_chains.push(chain);

        let tn = e.topnode;
        ent_topnode.push(if tn.is_null() {
            -1
        } else {
            // topnode is either a real node or a leaf the engine cast
            let off = (tn as usize).wrapping_sub(w.nodes.as_ptr() as usize);
            let size = std::mem::size_of::<mnode_t>();
            if off % size == 0 && off / size < w.nodes.len() {
                (off / size) as isize
            } else {
                10000 + leaf_idx(tn as *const mleaf_t) as isize
            }
        });
    }

    let mut free_list = Vec::new();
    let mut ef = w.free_head as *const efrag_t;
    while !ef.is_null() {
        assert!(free_list.len() < cap, "free list cycle");
        free_list.push(ef_idx(ef));
        ef = unsafe { (*ef).entnext };
    }

    Snapshot { leaf_chains, ent_chains, ent_topnode, free_list, exhausted }
}

#[derive(Clone, Copy)]
enum Op {
    Add(usize),
    Remove(usize),
}

#[test]
fn efrag_add_remove_parity() {
    let mut rng = Rng::new(0xEF_4A6);
    let mut total_ops = 0u64;
    let mut total_exhausted = 0u64;
    for round in 0..10_000 {
        let mut w = build_world(&mut rng);

        // identical op sequence for both implementations; index 0 (the world
        // slot) and re-adds of already-linked entities are deliberately
        // included — both sides must mirror even the degenerate paths
        let nops = 16 + (rng.u32() % 64) as usize;
        let mut ops: Vec<Op> = Vec::with_capacity(nops);
        for _ in 0..nops {
            let ei = (rng.u32() as usize) % w.entities.len();
            if rng.u32() % 3 == 0 {
                ops.push(Op::Remove(ei));
            } else {
                ops.push(Op::Add(ei));
            }
        }

        let world_ent = w.entities.as_mut_ptr();
        let root = w.nodes.as_mut_ptr();

        EXHAUSTED.store(0, Ordering::Relaxed);
        unsafe {
            for op in &ops {
                match *op {
                    Op::Add(ei) => Ref_R_AddEfrags(
                        w.entities.as_mut_ptr().add(ei),
                        world_ent,
                        root,
                        &mut w.free_head,
                        count_exhausted,
                    ),
                    Op::Remove(ei) => {
                        Ref_R_RemoveEfrags(w.entities.as_mut_ptr().add(ei), &mut w.free_head)
                    }
                }
            }
        }
        let snap_c = snapshot(&w, EXHAUSTED.load(Ordering::Relaxed));

        reset_world(&mut w);
        EXHAUSTED.store(0, Ordering::Relaxed);
        unsafe {
            for op in &ops {
                match *op {
                    Op::Add(ei) => r_efrag::add_efrags(
                        w.entities.as_mut_ptr().add(ei),
                        world_ent,
                        root,
                        &mut w.free_head,
                        Some(count_exhausted),
                    ),
                    Op::Remove(ei) => {
                        r_efrag::remove_efrags(w.entities.as_mut_ptr().add(ei), &mut w.free_head)
                    }
                }
            }
        }
        let snap_r = snapshot(&w, EXHAUSTED.load(Ordering::Relaxed));

        assert_eq!(snap_c, snap_r, "round {round}");
        total_ops += ops.len() as u64;
        total_exhausted += snap_c.exhausted;
    }
    eprintln!(
        "efrag_add_remove_parity: 10000 worlds, {total_ops} ops, \
         {total_exhausted} overflow events — final linkage identical"
    );
}
