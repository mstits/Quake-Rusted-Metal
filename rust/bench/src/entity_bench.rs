//! Parallel per-entity simulation at scale, on the real Rust-owned arena type.
//!
//! The payoff demonstration of the Phase-4 pivot: the edict arena is owned by
//! Rust (`pr_edict_arena`) and carries a determinism-gated parallel iterator
//! (`EdictArena::par_each`), so an independent per-entity physics step — gravity
//! + a world-hull collision trace + ClipVelocity + integrate, the shape of a
//! real MOVETYPE_TOSS/FLY/BOUNCE step — runs across all cores with the borrow
//! checker guaranteeing no data races. The collision trace is the dominant cost
//! (a cheap clamp-only step is memory-bandwidth-bound and won't scale); that's
//! exactly the work the collision benchmark showed parallelizes ~14x.
//!
//! Vanilla Quake's ~200 entities are far too few to matter — the win is at the
//! scale the port unlocks. Reports serial vs all-cores throughput and asserts
//! the parallel result is byte-identical to the serial one.

// Mirrors the C SV_Move shape (index loops over vec3); the doc prose wraps lines
// starting with `+`/`-` which the linter reads as list items.
#![allow(clippy::doc_lazy_continuation, clippy::needless_range_loop)]

use quakecore::ffi::{dclipnode_t, edict_t, hull_t, mplane_t, trace_t};
use quakecore::{pr_edict_arena::EdictArena, sv_phys_pure, workpool, world};
use std::ffi::c_int;
use std::hint::black_box;
use std::time::{Duration, Instant};

// The world trace core links these for its error/debug paths; unreachable with
// the well-formed hull below.
#[no_mangle]
extern "C" fn Sys_Error(_: *const std::ffi::c_char) {
    std::process::abort();
}
#[no_mangle]
extern "C" fn Con_DPrintf(_: *const std::ffi::c_char) {}

const DT: f32 = 0.05;
const GRAVITY: f32 = 800.0;
const MAXVEL: f32 = 2000.0;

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
    fn f(&mut self, range: f32) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 * range - range
    }
}

/// One independent per-entity physics step: gravity, SV_CheckVelocity, then an
/// SV_FlyMove-style slide of up to 4 collision bumps against the shared world
/// hull (trace -> move to impact -> ClipVelocity -> repeat with the remaining
/// time), then settle. Reads only the shared (read-only) hull and this entity's
/// own state — the shape of a real MOVETYPE_TOSS/FLY/BOUNCE frame.
#[inline]
unsafe fn step_entity(e: *mut edict_t, hull: *mut hull_t, hstart: c_int) {
    let v = &mut (*e).v;
    // gravity
    v.velocity[2] -= GRAVITY * DT;
    // SV_CheckVelocity clamp
    for k in 0..3 {
        let x = v.velocity[k];
        v.velocity[k] = if x.is_nan() { 0.0 } else { x.clamp(-MAXVEL, MAXVEL) };
    }

    // SV_FlyMove: up to 4 bumps
    let mut time_left = DT;
    for _ in 0..4 {
        if v.velocity == [0.0, 0.0, 0.0] {
            break;
        }
        let p1 = v.origin;
        let end = [
            p1[0] + v.velocity[0] * time_left,
            p1[1] + v.velocity[1] * time_left,
            p1[2] + v.velocity[2] * time_left,
        ];
        let mut t: trace_t = std::mem::zeroed();
        t.fraction = 1.0;
        t.allsolid = 1;
        t.endpos = end;
        world::sv_recursive_hull_check(hull, hstart, 0.0, 1.0, p1.as_ptr(), end.as_ptr(), &mut t);
        v.origin = t.endpos;
        if t.fraction >= 1.0 {
            break; // moved the whole way
        }
        // slide along the impact plane and keep going with the remaining time
        let mut nv = [0f32; 3];
        sv_phys_pure::clip_velocity(&v.velocity, &t.plane.normal, &mut nv, 1.0);
        v.velocity = nv;
        time_left -= time_left * t.fraction;
    }
}

/// The same physics step, but over Structure-of-Arrays hot fields: it touches
/// only this entity's velocity (12 B) + origin (12 B), contiguous in their own
/// arrays, instead of dragging the 528-byte AoS edict through cache. Identical
/// math, so the result matches the AoS path bit-for-bit.
#[inline]
unsafe fn step_soa(i: usize, vel: *mut [f32; 3], org: *mut [f32; 3], hull: *mut hull_t, hstart: c_int) {
    let v = &mut *vel.add(i);
    let o = &mut *org.add(i);
    v[2] -= GRAVITY * DT;
    for k in 0..3 {
        v[k] = if v[k].is_nan() { 0.0 } else { v[k].clamp(-MAXVEL, MAXVEL) };
    }
    let mut time_left = DT;
    for _ in 0..4 {
        if *v == [0.0, 0.0, 0.0] {
            break;
        }
        let p1 = *o;
        let end = [p1[0] + v[0] * time_left, p1[1] + v[1] * time_left, p1[2] + v[2] * time_left];
        let mut t: trace_t = std::mem::zeroed();
        t.fraction = 1.0;
        t.allsolid = 1;
        t.endpos = end;
        world::sv_recursive_hull_check(hull, hstart, 0.0, 1.0, p1.as_ptr(), end.as_ptr(), &mut t);
        *o = t.endpos;
        if t.fraction >= 1.0 {
            break;
        }
        let mut nv = [0f32; 3];
        sv_phys_pure::clip_velocity(v, &t.plane.normal, &mut nv, 1.0);
        *v = nv;
        time_left -= time_left * t.fraction;
    }
}

const WORLD: f32 = 4096.0;

/// Synthetic balanced k-d BSP hull (shared, read-only): depth-13 axis-aligned
/// midpoint splits, ~8k clipnodes — like world_parity's synthetic hull.
fn build_hull() -> (Vec<dclipnode_t>, Vec<mplane_t>) {
    fn rec(c: &mut Vec<dclipnode_t>, p: &mut Vec<mplane_t>, lo: [f32; 3], hi: [f32; 3], d: u32) -> i16 {
        if d >= 13 {
            let h = (lo[0] as i32).wrapping_mul(73856093) ^ (lo[1] as i32).wrapping_mul(19349663);
            return if h & 3 == 0 { -2 } else { -1 };
        }
        let i = c.len();
        c.push(unsafe { std::mem::zeroed() });
        let mut pl: mplane_t = unsafe { std::mem::zeroed() };
        let ax = (d % 3) as usize;
        let split = 0.5 * (lo[ax] + hi[ax]);
        pl.type_ = ax as u8;
        pl.normal[ax] = 1.0;
        pl.dist = split;
        p.push(pl);
        let mut hl = lo;
        hl[ax] = split;
        let c0 = rec(c, p, hl, hi, d + 1);
        let mut lh = hi;
        lh[ax] = split;
        let c1 = rec(c, p, lo, lh, d + 1);
        c[i].planenum = i as c_int;
        c[i].children = [c0, c1];
        i as i16
    }
    let mut clip = Vec::new();
    let mut planes = Vec::new();
    rec(&mut clip, &mut planes, [-WORLD; 3], [WORLD; 3], 0);
    (clip, planes)
}

fn make_entities(n: usize, rng: &mut Rng) -> Vec<edict_t> {
    (0..n)
        .map(|_| unsafe {
            let mut e: edict_t = std::mem::zeroed();
            e.v.velocity = [rng.f(1500.0), rng.f(1500.0), rng.f(1500.0)];
            e.v.origin = [rng.f(WORLD), rng.f(WORLD), rng.f(WORLD)];
            e
        })
        .collect()
}

const FRAMES: usize = 60;

fn best<F: FnMut()>(mut f: F) -> Duration {
    f();
    let mut b = Duration::MAX;
    for _ in 0..4 {
        let t0 = Instant::now();
        f();
        b = b.min(t0.elapsed());
    }
    b
}

fn main() {
    let logical = std::thread::available_parallelism().map(|p| p.get()).unwrap_or(1);
    let p_cores = std::process::Command::new("sysctl")
        .args(["-n", "hw.perflevel0.physicalcpu"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(logical);

    let (mut clip, mut planes) = build_hull();
    let mut hull: hull_t = unsafe { std::mem::zeroed() };
    hull.clipnodes = clip.as_mut_ptr();
    hull.planes = planes.as_mut_ptr();
    hull.firstclipnode = 0;
    hull.lastclipnode = (clip.len() - 1) as c_int;
    let haddr = (&mut hull as *mut hull_t) as usize;

    let n: usize = 50_000;
    let stride = std::mem::size_of::<edict_t>();
    let mut rng = Rng::new(0x5111_E471);
    let initial = make_entities(n, &mut rng);

    println!("Metal Quake — parallel per-entity physics on the Rust-owned EdictArena");
    println!("  cores: {logical} logical ({p_cores} P)");
    println!("  world: {} BSP clipnodes (shared, read-only)", clip.len());
    println!("  arena: {n} entities x {stride} B = {} MB (Rust-owned)", n * stride / (1024 * 1024));
    println!("  step : gravity + world collision trace + ClipVelocity + integrate; {FRAMES} frames/run\n");

    let run_serial = |buf: &mut [edict_t]| {
        let hull = haddr as *mut hull_t;
        for _ in 0..FRAMES {
            for e in buf.iter_mut() {
                unsafe { step_entity(e, hull, 0) };
            }
        }
    };
    let run_par = |buf: &mut [edict_t]| {
        let arena = EdictArena::from_raw(buf.as_mut_ptr() as *mut u8, stride as c_int, n as c_int);
        for _ in 0..FRAMES {
            unsafe { arena.par_each(0, n as c_int, |e| step_entity(e, haddr as *mut hull_t, 0)) };
        }
    };

    // ---- determinism gate ----
    let mut a = initial.clone();
    run_serial(&mut a);
    let mut b = initial.clone();
    run_par(&mut b);
    let identical = unsafe {
        std::slice::from_raw_parts(a.as_ptr() as *const u8, n * stride)
            == std::slice::from_raw_parts(b.as_ptr() as *const u8, n * stride)
    };
    println!(
        "  [determinism] all-cores result byte-identical to serial: {}",
        if identical { "YES  (no observable change)" } else { "NO  *** DIVERGENCE ***" }
    );
    assert!(identical, "parallel per-entity physics diverged from serial");

    // ---- throughput ----
    let steps = (n * FRAMES) as f64;
    let mut sbuf = initial.clone();
    let t_ser = best(|| {
        run_serial(&mut sbuf);
        black_box(sbuf[0].v.origin[0]);
    });
    let mut pbuf = initial.clone();
    let t_par = best(|| {
        run_par(&mut pbuf);
        black_box(pbuf[0].v.origin[0]);
    });

    let ser = steps / t_ser.as_secs_f64();
    let par = steps / t_par.as_secs_f64();

    // ---- SoA: same physics, hot fields (velocity+origin) in their own arrays ----
    let init_vel: Vec<[f32; 3]> = initial.iter().map(|e| e.v.velocity).collect();
    let init_org: Vec<[f32; 3]> = initial.iter().map(|e| e.v.origin).collect();
    let run_soa = |par: bool, vel: &mut [[f32; 3]], org: &mut [[f32; 3]]| {
        let (vp, op, h) = (vel.as_mut_ptr() as usize, org.as_mut_ptr() as usize, haddr);
        for _ in 0..FRAMES {
            if par {
                workpool::for_each(0, n, |i| unsafe {
                    step_soa(i, vp as *mut [f32; 3], op as *mut [f32; 3], h as *mut hull_t, 0)
                });
            } else {
                for i in 0..n {
                    unsafe { step_soa(i, vp as *mut [f32; 3], op as *mut [f32; 3], haddr as *mut hull_t, 0) };
                }
            }
        }
    };
    // determinism: SoA serial vs SoA parallel, and SoA must match the AoS result
    let (mut sv1, mut so1) = (init_vel.clone(), init_org.clone());
    run_soa(false, &mut sv1, &mut so1);
    let (mut sv2, mut so2) = (init_vel.clone(), init_org.clone());
    run_soa(true, &mut sv2, &mut so2);
    let soa_det = sv1 == sv2 && so1 == so2;
    let soa_eq_aos = (0..n).all(|i| a[i].v.velocity == sv1[i] && a[i].v.origin == so1[i]);
    assert!(soa_det && soa_eq_aos, "SoA path diverged");

    let (mut svb, mut sob) = (init_vel.clone(), init_org.clone());
    let t_sser = best(|| {
        run_soa(false, &mut svb, &mut sob);
        black_box(sob[0][0]);
    });
    let (mut svp, mut sopv) = (init_vel.clone(), init_org.clone());
    let t_spar = best(|| {
        run_soa(true, &mut svp, &mut sopv);
        black_box(sopv[0][0]);
    });
    let sser = steps / t_sser.as_secs_f64();
    let spar = steps / t_spar.as_secs_f64();

    println!("  [SoA check ] SoA parallel == SoA serial == AoS: YES\n");
    println!("Throughput (full per-entity physics steps/s)        serial -> all-cores ({logical}t):");
    println!(
        "  AoS (528 B/edict) : {:>6.2} -> {:>6.2} M/s   {:.1}x  ({:.0}% scaling)",
        ser / 1e6, par / 1e6, par / ser, (par / ser) / logical as f64 * 100.0
    );
    println!(
        "  SoA (24 B hot)    : {:>6.2} -> {:>6.2} M/s   {:.1}x  ({:.0}% scaling)",
        sser / 1e6, spar / 1e6, spar / sser, (spar / sser) / logical as f64 * 100.0
    );
    let fps = |tps: f64| tps / n as f64;
    println!("\nPhysics-frame FPS at {n} entities (all cores):  AoS {:.0}  ->  SoA {:.0}", fps(par), fps(spar));
    println!(
        "\n  Same physics, bit-identical. The big lever was the pool's *dynamic* dispatch\n  (work-stealing batches): it reclaimed the E-cores that static chunks stall on,\n  lifting scaling from ~7x to ~{:.0}x. SoA (hot velocity/origin in their own arrays)\n  adds ~{:.0}% absolute throughput on top by cutting cache traffic. 50k entities of\n  full collision physics at ~{:.0} fps, sound because Rust owns the arena.",
        par / ser,
        (spar / par - 1.0) * 100.0,
        fps(spar),
    );
}
