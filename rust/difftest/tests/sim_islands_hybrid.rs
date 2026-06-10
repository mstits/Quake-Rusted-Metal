//! The island-partitioning payoff: a hybrid frame — step the parallel-safe set
//! (sim_islands::classify) across the pool, then the rest serially in index order
//! — must be byte-identical to the fully-serial, index-ordered frame. This is the
//! gate the live SV_Physics integration will be held to.
//!
//! The per-entity step models an *order-dependent* interaction (a separation push
//! that reads overlapping neighbours' current positions), the kind of cross-entity
//! coupling that forces Quake's sim to be sequential. classify proves the
//! parallel-safe entities are disjoint from every other entity, so they neither
//! read nor are read by anyone — making the reorder sound. We run a fully-serial
//! sim and a hybrid sim for many frames and assert the arenas stay bit-identical.

use quakecore::sim_islands::{classify, Aabb, EntDesc};
use quakecore::workpool;

const DT: f32 = 0.05;
const GRAVITY: f32 = 800.0;
const SEP: f32 = 6000.0;

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

const HALF: f32 = 16.0; // entity half-extent

fn bounds_of(org: [f32; 3], vel: [f32; 3]) -> Aabb {
    // current box expanded by the frame's move
    let mut mn = [0f32; 3];
    let mut mx = [0f32; 3];
    for k in 0..3 {
        let a = org[k] - HALF;
        let b = org[k] + HALF;
        let m = vel[k] * DT;
        mn[k] = a.min(a + m);
        mx[k] = b.max(b + m);
    }
    Aabb { min: mn, max: mx }
}

/// Overlapping-neighbour adjacency from the swept boxes (brute force — obviously
/// correct, and it finds exactly the overlaps classify's grid does).
fn adjacency(org: &[[f32; 3]], vel: &[[f32; 3]]) -> Vec<Vec<usize>> {
    let n = org.len();
    let b: Vec<Aabb> = (0..n).map(|i| bounds_of(org[i], vel[i])).collect();
    let mut adj = vec![Vec::new(); n];
    for i in 0..n {
        for j in (i + 1)..n {
            if b[i].overlaps(&b[j]) {
                adj[i].push(j);
                adj[j].push(i);
            }
        }
    }
    adj
}

/// One per-entity step: gravity + a separation push away from each overlapping
/// neighbour (reads the neighbour's *current* origin — order-dependent) + move.
#[inline]
unsafe fn step(i: usize, org: *mut [f32; 3], vel: *mut [f32; 3], adj: &[usize]) {
    let o = &mut *org.add(i);
    let v = &mut *vel.add(i);
    v[2] -= GRAVITY * DT;
    for &j in adj {
        let oj = *org.add(j); // current position of the neighbour
        let d = [o[0] - oj[0], o[1] - oj[1], o[2] - oj[2]];
        let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if d2 > 1e-3 {
            let s = SEP / d2;
            for k in 0..3 {
                v[k] += d[k] * s;
            }
        }
    }
    for k in 0..3 {
        o[k] += v[k] * DT;
    }
}

#[test]
fn hybrid_island_frame_matches_serial() {
    let mut rng = Rng::new(0x15_1A_4D);

    // a population of mostly-isolated entities plus dense clusters that must stay
    // serial — so the classifier has real work to partition
    let mut org: Vec<[f32; 3]> = Vec::new();
    let mut vel: Vec<[f32; 3]> = Vec::new();
    for _ in 0..6000 {
        // isolated: spread far apart (cells of 256), so the swept boxes are disjoint
        org.push([rng.f(-60000.0, 60000.0), rng.f(-60000.0, 60000.0), rng.f(-2000.0, 2000.0)]);
        vel.push([rng.f(-200.0, 200.0), rng.f(-200.0, 200.0), rng.f(-200.0, 200.0)]);
    }
    for _ in 0..150 {
        // clusters: 4-8 entities packed within ~20 units -> all overlap -> serial
        let c = [rng.f(-60000.0, 60000.0), rng.f(-60000.0, 60000.0), rng.f(-2000.0, 2000.0)];
        for _ in 0..(4 + (rng.next() % 5) as usize) {
            org.push([c[0] + rng.f(-10.0, 10.0), c[1] + rng.f(-10.0, 10.0), c[2] + rng.f(-10.0, 10.0)]);
            vel.push([rng.f(-200.0, 200.0), rng.f(-200.0, 200.0), rng.f(-200.0, 200.0)]);
        }
    }
    let n = org.len();

    // two independent copies: serial baseline vs hybrid
    let (mut so, mut sv) = (org.clone(), vel.clone());
    let (mut ho, mut hv) = (org.clone(), vel.clone());

    let mut total_safe = 0u64;
    let mut total = 0u64;

    for _ in 0..20 {
        // ---- fully serial, index order ----
        {
            let adj = adjacency(&so, &sv);
            let (op, vp) = (so.as_mut_ptr(), sv.as_mut_ptr());
            for i in 0..n {
                unsafe { step(i, op, vp, &adj[i]) };
            }
        }

        // ---- hybrid: classify, parallel-safe set, then the rest serial ----
        {
            let adj = adjacency(&ho, &hv);
            let descs: Vec<EntDesc> = (0..n)
                .map(|i| EntDesc {
                    bounds: bounds_of(ho[i], hv[i]),
                    think_safe: true,
                    is_pusher: false,
                    active: true,
                })
                .collect();
            let safe = classify(&descs);
            // sanity: classify's safe set is exactly the entities with no neighbours
            for i in 0..n {
                assert_eq!(safe[i], adj[i].is_empty(), "classify disagrees with adjacency at {i}");
            }
            total += n as u64;
            total_safe += safe.iter().filter(|&&s| s).count() as u64;

            let (op, vp) = (ho.as_mut_ptr() as usize, hv.as_mut_ptr() as usize);
            // safe entities are disjoint from all -> their adj is empty -> they read
            // no one; run them across the pool
            let adj_ref = &adj;
            let safe_ref = &safe;
            workpool::for_each(0, n, |i| {
                if safe_ref[i] {
                    unsafe { step(i, op as *mut [f32; 3], vp as *mut [f32; 3], &adj_ref[i]) };
                }
            });
            // the rest, serial, in index order (matches the baseline's relative order)
            for i in 0..n {
                if !safe[i] {
                    unsafe { step(i, op as *mut [f32; 3], vp as *mut [f32; 3], &adj[i]) };
                }
            }
        }

        // bit-for-bit identical every frame
        for i in 0..n {
            for k in 0..3 {
                assert_eq!(so[i][k].to_bits(), ho[i][k].to_bits(), "origin diverged at ent {i}");
                assert_eq!(sv[i][k].to_bits(), hv[i][k].to_bits(), "velocity diverged at ent {i}");
            }
        }
    }

    eprintln!(
        "hybrid_island_frame_matches_serial: {n} entities x 20 frames bit-exact; \
         {:.0}% parallel-safe per frame on average",
        total_safe as f64 / total as f64 * 100.0
    );
}
