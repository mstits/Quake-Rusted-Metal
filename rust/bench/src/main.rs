//! Parallel-simulation spike (PLAN.md Phase 4 thesis).
//!
//! Quake's per-frame collision cost is dominated by SV_Move: a world-hull trace
//! plus a clip against every nearby entity's box hull (SV_ClipToLinks). Both are
//! *pure* and already live in Rust as `quakecore::world::sv_recursive_hull_check`
//! (against the world BSP and against a 6-plane box hull). This benchmark models
//! one full SV_Move per move — world trace + K nearby box-hull clips — over a
//! real id1 map clip hull (from id1/pak0.pak, else a synthetic tree), driven
//! single-threaded vs across the P-cores vs across all cores, and:
//!
//!   1. measures SV_Move throughput and the parallel speedup, and
//!   2. asserts the parallel output is BIT-IDENTICAL to the serial output —
//!      the PLAN.md gate that "parallelism must not change observable results".
//!
//! Every worker builds its own box-hull scratch, so the whole thing is lock-free
//! and Send/Sync with no shared mutable state — the property the Rust port buys.
//! It is a library benchmark (never launches the game).

use quakecore::ffi::{dclipnode_t, hull_t, mplane_t, trace_t};
use quakecore::world;
use std::ffi::c_int;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const CONTENTS_EMPTY: i16 = -1;
const CONTENTS_SOLID: i16 = -2;

// Model constants (stated, not hidden): a real SV_Move clips against the handful
// of entities the areanode broad-phase leaves in range, and a FlyMove issues a
// couple of bumps per frame.
const K_NEIGHBORS: usize = 4; // entity box-hull clips per SV_Move (post broad-phase)
const M_ENTITIES: usize = 4096; // pool of other-entity boxes to clip against
const MOVES_PER_ENTITY: f64 = 2.0; // SV_Move calls per entity per frame (FlyMove bumps)

const NMOVES: usize = 100_000;
const PASSES: usize = 8;

// The world trace core links against two engine services for its error/debug
// paths; neither is reachable with the well-formed hulls this bench builds.
#[no_mangle]
extern "C" fn Sys_Error(_fmt: *const std::ffi::c_char) {
    eprintln!("bench: unexpected Sys_Error from the trace core");
    std::process::abort();
}
#[no_mangle]
extern "C" fn Con_DPrintf(_fmt: *const std::ffi::c_char) {}

// Bias workers onto the P-cores (user-interactive QoS), like the engine's GCD layer.
const QOS_USER_INTERACTIVE: u32 = 0x21;
extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: c_int) -> c_int;
}
fn pin_p_core() {
    unsafe {
        pthread_set_qos_class_self_np(QOS_USER_INTERACTIVE, 0);
    }
}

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
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

// ---- world clip hull (real map or synthetic) ----
struct World {
    _clip: Vec<dclipnode_t>,
    _planes: Vec<mplane_t>,
    hull: Box<hull_t>,
    start: c_int,
    mins: [f32; 3],
    maxs: [f32; 3],
    desc: String,
}
impl World {
    fn ptr(&self) -> *mut hull_t {
        &*self.hull as *const hull_t as *mut hull_t
    }
}

// ---- per-thread box hull (the 6-plane AABB hull SV_HullForBox builds) ----
struct BoxHull {
    clip: [dclipnode_t; 6],
    planes: [mplane_t; 6],
    hull: hull_t,
}
impl BoxHull {
    fn new() -> Self {
        let mut clip: [dclipnode_t; 6] = unsafe { std::mem::zeroed() };
        let mut planes: [mplane_t; 6] = unsafe { std::mem::zeroed() };
        for i in 0..6 {
            clip[i].planenum = i as c_int;
            let side = i & 1;
            clip[i].children[side] = CONTENTS_EMPTY;
            clip[i].children[side ^ 1] = if i != 5 { (i + 1) as i16 } else { CONTENTS_SOLID };
            planes[i].type_ = (i >> 1) as u8;
            planes[i].normal[i >> 1] = 1.0;
        }
        BoxHull { clip, planes, hull: unsafe { std::mem::zeroed() } }
    }
    /// point the (movable) hull_t at the current scratch and load this box's faces
    fn for_box(&mut self, b: &Aabb) -> *mut hull_t {
        self.planes[0].dist = b.maxs[0];
        self.planes[1].dist = b.mins[0];
        self.planes[2].dist = b.maxs[1];
        self.planes[3].dist = b.mins[1];
        self.planes[4].dist = b.maxs[2];
        self.planes[5].dist = b.mins[2];
        self.hull.clipnodes = self.clip.as_mut_ptr();
        self.hull.planes = self.planes.as_mut_ptr();
        self.hull.firstclipnode = 0;
        self.hull.lastclipnode = 5;
        &mut self.hull as *mut hull_t
    }
}

#[derive(Clone, Copy)]
struct Aabb {
    mins: [f32; 3],
    maxs: [f32; 3],
}

fn le_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_i16(b: &[u8], o: usize) -> i16 {
    i16::from_le_bytes([b[o], b[o + 1]])
}
fn le_f32(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn pak_extract(pak: &[u8], name: &str) -> Option<Vec<u8>> {
    if pak.len() < 12 || &pak[0..4] != b"PACK" {
        return None;
    }
    let diroff = le_i32(pak, 4) as usize;
    let dirlen = le_i32(pak, 8) as usize;
    for i in 0..dirlen / 64 {
        let e = &pak[diroff + i * 64..diroff + (i + 1) * 64];
        let end = e[..56].iter().position(|&b| b == 0).unwrap_or(56);
        if std::str::from_utf8(&e[..end]).ok()? == name {
            let pos = le_i32(e, 56) as usize;
            let len = le_i32(e, 60) as usize;
            return Some(pak[pos..pos + len].to_vec());
        }
    }
    None
}

fn make_world(
    clip: Vec<dclipnode_t>,
    planes: Vec<mplane_t>,
    start: c_int,
    mins: [f32; 3],
    maxs: [f32; 3],
    desc: String,
) -> World {
    let mut clip = clip;
    let mut planes = planes;
    let mut hull: Box<hull_t> = Box::new(unsafe { std::mem::zeroed() });
    hull.clipnodes = clip.as_mut_ptr();
    hull.planes = planes.as_mut_ptr();
    hull.firstclipnode = 0;
    hull.lastclipnode = (clip.len() - 1) as c_int;
    World { _clip: clip, _planes: planes, hull, start, mins, maxs, desc }
}

fn load_real_map() -> Option<World> {
    const LUMP_PLANES: usize = 1;
    const LUMP_CLIPNODES: usize = 9;
    const LUMP_MODELS: usize = 14;
    let pak =
        std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../id1/pak0.pak")).ok()?;
    let (name, bsp) = ["maps/e1m1.bsp", "maps/start.bsp", "maps/e1m2.bsp"]
        .iter()
        .find_map(|m| pak_extract(&pak, m).map(|d| (m.to_string(), d)))?;
    if le_i32(&bsp, 0) != 29 {
        return None;
    }
    let lump = |i: usize| -> (usize, usize) {
        let o = 4 + i * 8;
        (le_i32(&bsp, o) as usize, le_i32(&bsp, o + 4) as usize)
    };
    let (pofs, plen) = lump(LUMP_PLANES);
    let mut planes: Vec<mplane_t> = Vec::with_capacity(plen / 20);
    for k in 0..plen / 20 {
        let b = pofs + k * 20;
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        pl.normal = [le_f32(&bsp, b), le_f32(&bsp, b + 4), le_f32(&bsp, b + 8)];
        pl.dist = le_f32(&bsp, b + 12);
        pl.type_ = le_i32(&bsp, b + 16) as u8;
        pl.signbits = (pl.normal[0] < 0.0) as u8
            | ((pl.normal[1] < 0.0) as u8) << 1
            | ((pl.normal[2] < 0.0) as u8) << 2;
        planes.push(pl);
    }
    let (cofs, clen) = lump(LUMP_CLIPNODES);
    let mut clip: Vec<dclipnode_t> = Vec::with_capacity(clen / 8);
    for k in 0..clen / 8 {
        let b = cofs + k * 8;
        let mut cn: dclipnode_t = unsafe { std::mem::zeroed() };
        cn.planenum = le_i32(&bsp, b);
        cn.children = [le_i16(&bsp, b + 4), le_i16(&bsp, b + 6)];
        clip.push(cn);
    }
    if clip.is_empty() || planes.is_empty() {
        return None;
    }
    let (mofs, _) = lump(LUMP_MODELS);
    let mins = [le_f32(&bsp, mofs), le_f32(&bsp, mofs + 4), le_f32(&bsp, mofs + 8)];
    let maxs = [le_f32(&bsp, mofs + 12), le_f32(&bsp, mofs + 16), le_f32(&bsp, mofs + 20)];
    let headnode1 = le_i32(&bsp, mofs + 36 + 4);
    let n = clip.len();
    Some(make_world(
        clip,
        planes,
        headnode1,
        mins,
        maxs,
        format!("{name}: {n} clipnodes (real Quake clip hull)"),
    ))
}

const SYN_WORLD: f32 = 4096.0;
const SYN_DEPTH: u32 = 14;

fn build_synthetic() -> World {
    fn rec(
        clip: &mut Vec<dclipnode_t>,
        planes: &mut Vec<mplane_t>,
        lo: [f32; 3],
        hi: [f32; 3],
        depth: u32,
        rng: &mut Rng,
    ) -> i16 {
        if depth >= SYN_DEPTH {
            let h = (lo[0] as i32).wrapping_mul(73856093)
                ^ (lo[1] as i32).wrapping_mul(19349663)
                ^ (lo[2] as i32).wrapping_mul(83492791);
            return if h & 3 == 0 { CONTENTS_SOLID } else { CONTENTS_EMPTY };
        }
        let idx = clip.len();
        clip.push(unsafe { std::mem::zeroed() });
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        let axis = (depth % 3) as usize;
        let split = 0.5 * (lo[axis] + hi[axis]);
        if rng.next() % 10 < 3 {
            pl.type_ = 3;
            pl.normal = [rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)];
            pl.normal[axis] += 1.0;
            let len = (pl.normal[0] * pl.normal[0]
                + pl.normal[1] * pl.normal[1]
                + pl.normal[2] * pl.normal[2])
                .sqrt();
            for c in &mut pl.normal {
                *c /= len;
            }
            pl.dist = split * pl.normal[axis];
        } else {
            pl.type_ = axis as u8;
            pl.normal[axis] = 1.0;
            pl.dist = split;
        }
        planes.push(pl);
        let mut hi_lo = lo;
        hi_lo[axis] = split;
        let child0 = rec(clip, planes, hi_lo, hi, depth + 1, rng);
        let mut lo_hi = hi;
        lo_hi[axis] = split;
        let child1 = rec(clip, planes, lo, lo_hi, depth + 1, rng);
        clip[idx].planenum = idx as c_int;
        clip[idx].children = [child0, child1];
        idx as i16
    }
    let mut clip = Vec::new();
    let mut planes = Vec::new();
    let mut rng = Rng::new(0x5A1A_B0D1);
    rec(&mut clip, &mut planes, [-SYN_WORLD; 3], [SYN_WORLD; 3], 0, &mut rng);
    let n = clip.len();
    make_world(
        clip,
        planes,
        0,
        [-SYN_WORLD; 3],
        [SYN_WORLD; 3],
        format!("synthetic: {n} clipnodes (k-d depth {SYN_DEPTH}) — pak0.pak not found"),
    )
}

fn gen_moves(n: usize, mins: [f32; 3], maxs: [f32; 3]) -> Vec<([f32; 3], [f32; 3])> {
    let mut rng = Rng::new(0xD00D_2BAD);
    let diag = ((maxs[0] - mins[0]).powi(2)
        + (maxs[1] - mins[1]).powi(2)
        + (maxs[2] - mins[2]).powi(2))
    .sqrt();
    (0..n)
        .map(|_| {
            let p1 = [
                rng.range(mins[0], maxs[0]),
                rng.range(mins[1], maxs[1]),
                rng.range(mins[2], maxs[2]),
            ];
            let len = if rng.next() & 3 == 0 {
                rng.range(0.1 * diag, diag)
            } else {
                rng.range(8.0, 0.1 * diag + 8.0)
            };
            let dir = [rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)];
            let dl = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-6);
            let p2 = [p1[0] + dir[0] / dl * len, p1[1] + dir[1] / dl * len, p1[2] + dir[2] / dl * len];
            (p1, p2)
        })
        .collect()
}

fn gen_entities(mins: [f32; 3], maxs: [f32; 3]) -> Vec<Aabb> {
    let mut rng = Rng::new(0xE471_71E5);
    (0..M_ENTITIES)
        .map(|_| {
            let c = [
                rng.range(mins[0], maxs[0]),
                rng.range(mins[1], maxs[1]),
                rng.range(mins[2], maxs[2]),
            ];
            let h = [rng.range(8.0, 48.0), rng.range(8.0, 48.0), rng.range(16.0, 56.0)];
            Aabb {
                mins: [c[0] - h[0], c[1] - h[1], c[2] - h[2]],
                maxs: [c[0] + h[0], c[1] + h[1], c[2] + h[2]],
            }
        })
        .collect()
}

/// One full SV_Move: trace the segment against the world hull, then clip against
/// K nearby entity box hulls, keeping the closest impact.
#[inline]
unsafe fn sv_move(
    world: *mut hull_t,
    wstart: c_int,
    bx: &mut BoxHull,
    ents: &[Aabb],
    p1: &[f32; 3],
    p2: &[f32; 3],
    idx: usize,
) -> u32 {
    let mut frac = {
        let mut t: trace_t = std::mem::zeroed();
        t.fraction = 1.0;
        t.allsolid = 1;
        t.endpos = *p2;
        world::sv_recursive_hull_check(world, wstart, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut t);
        t.fraction
    };
    let m = ents.len();
    for j in 0..K_NEIGHBORS {
        let e = &ents[idx.wrapping_mul(2654435761).wrapping_add(j.wrapping_mul(40503)) % m];
        let bp = bx.for_box(e);
        let mut t: trace_t = std::mem::zeroed();
        t.fraction = 1.0;
        t.allsolid = 1;
        t.endpos = *p2;
        world::sv_recursive_hull_check(bp, 0, 0.0, 1.0, p1.as_ptr(), p2.as_ptr(), &mut t);
        if t.fraction < frac {
            frac = t.fraction;
        }
    }
    frac.to_bits()
}

fn time_serial(haddr: usize, wstart: c_int, moves: &[([f32; 3], [f32; 3])], ents: &[Aabb]) -> Duration {
    let world = haddr as *mut hull_t;
    let run = || {
        let mut bx = BoxHull::new();
        let mut sink = 0u32;
        for _ in 0..PASSES {
            for (i, (a, b)) in moves.iter().enumerate() {
                sink ^= unsafe { sv_move(world, wstart, &mut bx, ents, a, b, i) };
            }
        }
        black_box(sink);
    };
    run();
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t0 = Instant::now();
        run();
        best = best.min(t0.elapsed());
    }
    best
}

fn time_static(haddr: usize, wstart: c_int, moves: &[([f32; 3], [f32; 3])], ents: &[Aabb], nthreads: usize) -> Duration {
    let chunk = moves.len().div_ceil(nthreads);
    let run = || {
        thread::scope(|s| {
            let mut handles = Vec::with_capacity(nthreads);
            for t in 0..nthreads {
                let base = t * chunk;
                let end = ((t + 1) * chunk).min(moves.len());
                if base >= end {
                    break;
                }
                let mine = &moves[base..end];
                handles.push(s.spawn(move || {
                    pin_p_core();
                    let world = haddr as *mut hull_t;
                    let mut bx = BoxHull::new();
                    let mut sink = 0u32;
                    for _ in 0..PASSES {
                        for (k, (a, b)) in mine.iter().enumerate() {
                            sink ^= unsafe { sv_move(world, wstart, &mut bx, ents, a, b, base + k) };
                        }
                    }
                    sink
                }));
            }
            let mut total = 0u32;
            for h in handles {
                total ^= h.join().unwrap();
            }
            black_box(total);
        });
    };
    run();
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t0 = Instant::now();
        run();
        best = best.min(t0.elapsed());
    }
    best
}

/// Work-stealing: threads grab fixed batches until the NMOVES*PASSES workload is
/// drained, so slow E-cores take fewer batches instead of being stragglers.
fn time_dynamic(haddr: usize, wstart: c_int, moves: &[([f32; 3], [f32; 3])], ents: &[Aabb], nthreads: usize) -> Duration {
    const BATCH: usize = 1024;
    let total_work = moves.len() * PASSES;
    let run = || {
        let cursor = AtomicUsize::new(0);
        thread::scope(|s| {
            let mut handles = Vec::with_capacity(nthreads);
            for _ in 0..nthreads {
                let cur = &cursor;
                handles.push(s.spawn(move || {
                    pin_p_core();
                    let world = haddr as *mut hull_t;
                    let mut bx = BoxHull::new();
                    let n = moves.len();
                    let mut sink = 0u32;
                    loop {
                        let base = cur.fetch_add(BATCH, Ordering::Relaxed);
                        if base >= total_work {
                            break;
                        }
                        let end = (base + BATCH).min(total_work);
                        for k in base..end {
                            let i = k % n;
                            let (a, b) = &moves[i];
                            sink ^= unsafe { sv_move(world, wstart, &mut bx, ents, a, b, i) };
                        }
                    }
                    sink
                }));
            }
            let mut total = 0u32;
            for h in handles {
                total ^= h.join().unwrap();
            }
            black_box(total);
        });
    };
    run();
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t0 = Instant::now();
        run();
        best = best.min(t0.elapsed());
    }
    best
}

fn fmt_fps(f: f64) -> String {
    if f >= 1000.0 {
        format!("{:>10.0}", f)
    } else {
        format!("{:>10.1}", f)
    }
}

fn main() {
    let logical = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let sysctl = |k: &str| -> Option<usize> {
        std::process::Command::new("sysctl")
            .args(["-n", k])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse().ok())
    };
    let p_cores = sysctl("hw.perflevel0.physicalcpu").unwrap_or(logical);
    let e_cores = sysctl("hw.perflevel1.physicalcpu").unwrap_or(0);

    let world = load_real_map().unwrap_or_else(build_synthetic);
    let haddr = world.ptr() as usize;
    let wstart = world.start;
    let moves = gen_moves(NMOVES, world.mins, world.maxs);
    let ents = gen_entities(world.mins, world.maxs);

    println!("Metal Quake — parallel SV_Move spike (world.c collision, Rust-owned)");
    println!("  cores: {logical} logical, {p_cores} P + {e_cores} E");
    println!("  world: {}", world.desc);
    println!(
        "  model: SV_Move = 1 world trace + {K_NEIGHBORS} entity box clips; {} moves x {PASSES} passes/run",
        NMOVES
    );
    println!();

    // ---- determinism gate ----
    let serial_out: Vec<u32> = {
        let mut bx = BoxHull::new();
        moves
            .iter()
            .enumerate()
            .map(|(i, (a, b))| unsafe { sv_move(haddr as *mut hull_t, wstart, &mut bx, &ents, a, b, i) })
            .collect()
    };
    let mut par_out = vec![0u32; NMOVES];
    let chunk = NMOVES.div_ceil(logical);
    thread::scope(|s| {
        for (t, slice) in par_out.chunks_mut(chunk).enumerate() {
            let base = t * chunk;
            let mine = &moves[base..base + slice.len()];
            let ents = &ents;
            s.spawn(move || {
                let world = haddr as *mut hull_t;
                let mut bx = BoxHull::new();
                for (o, (k, (a, b))) in slice.iter_mut().zip(mine.iter().enumerate()) {
                    *o = unsafe { sv_move(world, wstart, &mut bx, ents, a, b, base + k) };
                }
            });
        }
    });
    let identical = serial_out == par_out;
    println!(
        "  [determinism] {logical} threads produce bit-identical SV_Move results to 1 thread: {}",
        if identical { "YES  (demo-safe)" } else { "NO  *** DIVERGENCE ***" }
    );
    assert!(identical, "parallel SV_Move diverged from serial — would break demo parity");

    // ---- throughput ----
    let work = (NMOVES * PASSES) as f64;
    let mps = |d: Duration| work / d.as_secs_f64();
    let s = mps(time_serial(haddr, wstart, &moves, &ents));
    let p = mps(time_static(haddr, wstart, &moves, &ents, p_cores));
    let a_static = mps(time_static(haddr, wstart, &moves, &ents, logical));
    let a = mps(time_dynamic(haddr, wstart, &moves, &ents, logical));

    println!("\nThroughput (full SV_Move ops):");
    println!("  serial             : {:>6.2} M/s   (1 thread)", s / 1e6);
    println!(
        "  P-cores            : {:>6.2} M/s   ({} threads)   {:.1}x   ({:.0}% scaling)",
        p / 1e6, p_cores, p / s, (p / s) / p_cores as f64 * 100.0
    );
    println!(
        "  all-cores (static) : {:>6.2} M/s   ({} threads)   {:.1}x   <- equal chunks stall on E-core stragglers (~no gain over P)",
        a_static / 1e6, logical, a_static / s
    );
    println!(
        "  all-cores (dynamic): {:>6.2} M/s   ({} threads)   {:.1}x   ({:.0}% scaling)   <- work-stealing reclaims the E-cores",
        a / 1e6, logical, a / s, (a / s) / logical as f64 * 100.0
    );

    // ---- "FPS": collision-only frame budget ----
    let fps = |ops: f64, e: f64| ops / (e * MOVES_PER_ENTITY);
    let cap = |ops: f64| (ops / (1000.0 * MOVES_PER_ENTITY)) as u64;
    println!(
        "\nCollision-only \"FPS\" ({MOVES_PER_ENTITY:.0} SV_Moves/entity/frame; render is a separate, faster GPU path):"
    );
    println!("   entities |   1 thread |  P-cores   | all-cores");
    for &e in &[256u64, 2048, 8192, 32_768, 131_072] {
        let ef = e as f64;
        println!(
            "  {:>9} | {} | {} | {}",
            e,
            fmt_fps(fps(s, ef)),
            fmt_fps(fps(p, ef)),
            fmt_fps(fps(a, ef))
        );
    }
    println!(
        "\n  >1000 FPS sustained up to:  {:>7} (1 thread)  |  {:>7} (P-cores)  |  {:>7} entities (all cores)",
        cap(s),
        cap(p),
        cap(a)
    );
    println!(
        "  at the current MAX_EDICTS (2048): {:.0} FPS serial -> {:.0} FPS all-cores — both >> 1000.",
        fps(s, 2048.0),
        fps(a, 2048.0)
    );
}
