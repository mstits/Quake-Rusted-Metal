//! Differential parity for the r_part.c cores: the frozen C reference
//! (cref/r_part_ref.c) vs quakecore::r_part, over scripted effect spawns and
//! multi-frame physics runs — the renderer front-end's second byte-exact
//! safety net (RASTERIZER_FRONTEND_DECISION.md Option A).
//!
//! r_part is rand()-coupled: the effects draw from the process-wide libc
//! rand() stream, so (like physstep_parity's shared-state discipline) each
//! comparison runs the C pass and the Rust pass under separately-seeded
//! srand() epochs with the identical op script. That makes the test sensitive
//! to call ORDER and COUNT as well as arithmetic: one missing or reordered
//! rand() desynchronizes the stream and every later particle mismatches.
//!
//! Compared bit-for-bit after every script: each pool slot's
//! org/vel/color/ramp/die/type plus its next link (as a pool index — the
//! free/active lists' exact shape), the live-list ORDER (both the walked
//! active/free chains and the per-frame staged MQ sequence, which records
//! pre-update positions in active order), R_RocketTrail's start-vector
//! mutation and tracercount, and pool-exhaustion behavior (small pools).

use quakecore::ffi::particle_t;
use quakecore::r_part;
use std::ffi::{c_double, c_int, c_uint};
use std::sync::Mutex;

extern "C" {
    fn srand(seed: c_uint);

    fn Ref_R_ClearParticles(
        particles: *mut particle_t,
        r_numparticles: c_int,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_EntityParticles(
        ent_origin: *const f32,
        cl_time: c_double,
        avelocities: *mut [f32; 3],
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_ParticleExplosion(
        org: *const f32,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_ParticleExplosion2(
        org: *const f32,
        color_start: c_int,
        color_length: c_int,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_BlobExplosion(
        org: *const f32,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_RunParticleEffect(
        org: *const f32,
        dir: *const f32,
        color: c_int,
        count: c_int,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_LavaSplash(
        org: *const f32,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_TeleportSplash(
        org: *const f32,
        cl_time: c_double,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    fn Ref_R_RocketTrail(
        start: *mut f32,
        end: *mut f32,
        type_: c_int,
        cl_time: c_double,
        tracercount: *mut c_int,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
    );
    #[allow(clippy::too_many_arguments)]
    fn Ref_R_DrawParticles(
        cl_time: c_double,
        cl_oldtime: c_double,
        sv_gravity_value: f32,
        active: *mut *mut particle_t,
        free: *mut *mut particle_t,
        out_org: *mut [f32; 3],
        out_color: *mut u8,
        out_count: *mut c_int,
        out_max: c_int,
    );
}

/// libc rand()/srand() state is process-wide; the tests in this binary must
/// not interleave their epochs across threads.
static RAND_LOCK: Mutex<()> = Mutex::new(());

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
    fn vec(&mut self, range: f32) -> [f32; 3] {
        [self.frange(range), self.frange(range), self.frange(range)]
    }
}

/// One scripted operation, identical for the C and Rust passes.
#[derive(Clone, Debug)]
enum Op {
    Explosion([f32; 3]),
    Explosion2([f32; 3], c_int, c_int),
    Blob([f32; 3]),
    RunEffect([f32; 3], [f32; 3], c_int, c_int),
    Lava([f32; 3]),
    Teleport([f32; 3]),
    Trail([f32; 3], [f32; 3], c_int),
    Entity([f32; 3]),
    /// Advance cl.time by dt and run one R_DrawParticles physics step.
    Frame(f64),
}

/// One pass's particle pool + the lifted globals.
struct Pool {
    parts: Vec<particle_t>,
    active: *mut particle_t,
    free: *mut particle_t,
    avel: Vec<[f32; 3]>, // avelocities, zeroed => first Entity op seeds it
    tracercount: c_int,
}

impl Pool {
    fn new(n: usize) -> Pool {
        Pool {
            parts: (0..n).map(|_| unsafe { std::mem::zeroed() }).collect(),
            active: std::ptr::null_mut(),
            free: std::ptr::null_mut(),
            avel: vec![[0.0; 3]; 162],
            tracercount: 0,
        }
    }
    fn idx(&self, p: *const particle_t) -> i32 {
        if p.is_null() {
            -1
        } else {
            ((p as usize - self.parts.as_ptr() as usize) / std::mem::size_of::<particle_t>()) as i32
        }
    }
}

/// Everything observable from one pass, in comparable (bit) form.
#[derive(PartialEq, Debug, Default)]
struct Log {
    /// (org bits, color byte) per staged particle per frame — the MQ feed,
    /// which doubles as the active-list order probe.
    staged: Vec<([u32; 3], u8)>,
    /// start-vector bits after each Trail op (C mutates the caller's vec3).
    trail_starts: Vec<[u32; 3]>,
    tracercount: c_int,
}

#[derive(PartialEq, Debug)]
struct Snapshot {
    /// per slot: org, vel (bits), color/ramp/die (bits), type, next (index)
    slots: Vec<([u32; 3], [u32; 3], u32, u32, u32, u32, i32)>,
    active_order: Vec<i32>,
    free_order: Vec<i32>,
}

fn bits3(v: &[f32; 3]) -> [u32; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

unsafe fn snapshot(pool: &Pool) -> Snapshot {
    let slots = pool
        .parts
        .iter()
        .map(|p| {
            (
                bits3(&p.org),
                bits3(&p.vel),
                p.color.to_bits(),
                p.ramp.to_bits(),
                p.die.to_bits(),
                p.type_,
                pool.idx(p.next),
            )
        })
        .collect();

    let mut active_order = Vec::new();
    let mut p = pool.active as *const particle_t;
    while !p.is_null() {
        active_order.push(pool.idx(p));
        p = (*p).next;
    }
    let mut free_order = Vec::new();
    let mut p = pool.free as *const particle_t;
    while !p.is_null() {
        free_order.push(pool.idx(p));
        p = (*p).next;
    }

    Snapshot { slots, active_order, free_order }
}

/// Run the op script over a fresh pool. `use_c` selects the backend; the
/// caller srand()s immediately before so both backends consume the identical
/// libc rand() stream.
unsafe fn run(pool: &mut Pool, ops: &[Op], t0: f64, gravity: f32, use_c: bool) -> Log {
    let n = pool.parts.len();
    let base = pool.parts.as_mut_ptr();
    let active: *mut *mut particle_t = &mut pool.active;
    let free: *mut *mut particle_t = &mut pool.free;
    let mut log = Log::default();
    let mut time = t0;

    if use_c {
        Ref_R_ClearParticles(base, n as c_int, active, free);
    } else {
        r_part::clear_particles(base, n as c_int, active, free);
    }

    for op in ops {
        match *op {
            Op::Explosion(org) => {
                if use_c {
                    Ref_R_ParticleExplosion(org.as_ptr(), time, active, free);
                } else {
                    r_part::particle_explosion(&org, time, active, free);
                }
            }
            Op::Explosion2(org, cs, cl) => {
                if use_c {
                    Ref_R_ParticleExplosion2(org.as_ptr(), cs, cl, time, active, free);
                } else {
                    r_part::particle_explosion2(&org, cs, cl, time, active, free);
                }
            }
            Op::Blob(org) => {
                if use_c {
                    Ref_R_BlobExplosion(org.as_ptr(), time, active, free);
                } else {
                    r_part::blob_explosion(&org, time, active, free);
                }
            }
            Op::RunEffect(org, dir, color, count) => {
                if use_c {
                    Ref_R_RunParticleEffect(
                        org.as_ptr(),
                        dir.as_ptr(),
                        color,
                        count,
                        time,
                        active,
                        free,
                    );
                } else {
                    r_part::run_particle_effect(&org, &dir, color, count, time, active, free);
                }
            }
            Op::Lava(org) => {
                if use_c {
                    Ref_R_LavaSplash(org.as_ptr(), time, active, free);
                } else {
                    r_part::lava_splash(&org, time, active, free);
                }
            }
            Op::Teleport(org) => {
                if use_c {
                    Ref_R_TeleportSplash(org.as_ptr(), time, active, free);
                } else {
                    r_part::teleport_splash(&org, time, active, free);
                }
            }
            Op::Trail(start, end, typ) => {
                let mut s = start;
                let mut e = end;
                if use_c {
                    Ref_R_RocketTrail(
                        s.as_mut_ptr(),
                        e.as_mut_ptr(),
                        typ,
                        time,
                        &mut pool.tracercount,
                        active,
                        free,
                    );
                } else {
                    r_part::rocket_trail(
                        s.as_mut_ptr(),
                        &e,
                        typ,
                        time,
                        &mut pool.tracercount,
                        active,
                        free,
                    );
                }
                log.trail_starts.push(bits3(&s));
            }
            Op::Entity(org) => {
                if use_c {
                    Ref_R_EntityParticles(
                        org.as_ptr(),
                        time,
                        pool.avel.as_mut_ptr(),
                        active,
                        free,
                    );
                } else {
                    r_part::entity_particles(&org, time, pool.avel.as_mut_ptr(), active, free);
                }
            }
            Op::Frame(dt) => {
                let old = time;
                time = old + dt;
                if use_c {
                    let mut out_org = vec![[0f32; 3]; n];
                    let mut out_color = vec![0u8; n];
                    let mut out_count: c_int = 0;
                    Ref_R_DrawParticles(
                        time,
                        old,
                        gravity,
                        active,
                        free,
                        out_org.as_mut_ptr(),
                        out_color.as_mut_ptr(),
                        &mut out_count,
                        n as c_int,
                    );
                    for i in 0..out_count as usize {
                        log.staged.push((bits3(&out_org[i]), out_color[i]));
                    }
                } else {
                    r_part::draw_particles(time, old, gravity, active, free, |org, color| {
                        log.staged.push((bits3(org), color));
                    });
                }
            }
        }
    }

    log.tracercount = pool.tracercount;
    log
}

/// srand(seed) + C pass, srand(seed) + Rust pass, then compare everything.
fn compare_round(round: usize, n: usize, seed: u32, ops: &[Op], t0: f64, gravity: f32) {
    unsafe {
        let mut pool_c = Pool::new(n);
        srand(seed);
        let log_c = run(&mut pool_c, ops, t0, gravity, true);
        let snap_c = snapshot(&pool_c);

        let mut pool_r = Pool::new(n);
        srand(seed);
        let log_r = run(&mut pool_r, ops, t0, gravity, false);
        let snap_r = snapshot(&pool_r);

        // first-divergence diagnostics before the full equality assert
        assert_eq!(
            log_c.staged.len(),
            log_r.staged.len(),
            "round {round}: staged count diverged (rand stream desync?)"
        );
        for (i, (c, r)) in log_c.staged.iter().zip(log_r.staged.iter()).enumerate() {
            assert_eq!(c, r, "round {round}: staged particle {i} diverged");
        }
        assert_eq!(log_c, log_r, "round {round}: log diverged");

        for (i, (c, r)) in snap_c.slots.iter().zip(snap_r.slots.iter()).enumerate() {
            assert_eq!(c, r, "round {round}: pool slot {i} diverged");
        }
        assert_eq!(
            snap_c.active_order, snap_r.active_order,
            "round {round}: active-list order diverged"
        );
        assert_eq!(
            snap_c.free_order, snap_r.free_order,
            "round {round}: free-list order diverged"
        );

        // identical avelocities seeding (Entity ops)
        let av_c: Vec<[u32; 3]> = pool_c.avel.iter().map(bits3).collect();
        let av_r: Vec<[u32; 3]> = pool_r.avel.iter().map(bits3).collect();
        assert_eq!(av_c, av_r, "round {round}: avelocities diverged");
    }
}

fn random_spawn(rng: &mut Rng) -> Op {
    match rng.u32() % 8 {
        0 => Op::Explosion(rng.vec(1000.0)),
        1 => Op::Explosion2(
            rng.vec(1000.0),
            (rng.u32() % 224) as c_int,
            (1 + rng.u32() % 16) as c_int, // 0 is UB in the C (% 0)
        ),
        2 => Op::Blob(rng.vec(1000.0)),
        3 => {
            // both the count==1024 rocket-explosion branch and small kicks
            let count = if rng.u32() % 4 == 0 { 1024 } else { (1 + rng.u32() % 40) as c_int };
            Op::RunEffect(rng.vec(1000.0), rng.vec(2.0), (rng.u32() % 256) as c_int, count)
        }
        4 => Op::Lava(rng.vec(1000.0)),
        5 => Op::Teleport(rng.vec(1000.0)),
        6 => {
            let start = rng.vec(500.0);
            let end = [
                start[0] + rng.frange(150.0),
                start[1] + rng.frange(150.0),
                start[2] + rng.frange(150.0),
            ];
            // all 7 trail types, plus the >=128 dec=1 variants
            let typ = (rng.u32() % 7) as c_int + if rng.u32() % 2 == 0 { 128 } else { 0 };
            Op::Trail(start, end, typ)
        }
        _ => Op::Entity(rng.vec(500.0)),
    }
}

#[test]
fn effect_spawn_parity() {
    let _g = RAND_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x9A87_1C1E);
    let mut spawned_pools = 0u32;
    for round in 0..400 {
        // small pools exercise exhaustion (1024-particle effects overflow 256)
        let n = [64, 256, 1024, 2048, 4096][(rng.u32() % 5) as usize];
        let t0 = 1.0 + (rng.u32() % 1000) as f64 * 0.1;
        let gravity = 100.0 + (rng.u32() % 8) as f32 * 100.0;
        let nops = 4 + (rng.u32() % 12) as usize;
        let ops: Vec<Op> = (0..nops).map(|_| random_spawn(&mut rng)).collect();
        let seed = rng.u32();
        compare_round(round, n, seed, &ops, t0, gravity);
        spawned_pools += 1;
    }
    eprintln!("effect_spawn_parity: {spawned_pools} pools / spawn scripts bit-exact");
}

#[test]
fn trajectory_parity() {
    let _g = RAND_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x7E57_0DD5);
    let mut frames = 0u64;
    for round in 0..150 {
        let n = [256, 512, 1024, 4096][(rng.u32() % 4) as usize];
        let t0 = 1.0 + (rng.u32() % 1000) as f64 * 0.1;
        let gravity = 100.0 + (rng.u32() % 8) as f32 * 100.0;

        // a burst of spawns, then frames with spawns interleaved so killed
        // particles get recycled mid-run (free-list order under churn)
        let mut ops: Vec<Op> = (0..3 + (rng.u32() % 4) as usize)
            .map(|_| random_spawn(&mut rng))
            .collect();
        for _ in 0..24 + (rng.u32() % 16) {
            let dt = match rng.u32() % 8 {
                // mostly play-like steps; occasionally a long stall that
                // sweeps even die=+5 particles into the kill loops
                0 => 0.5 + (rng.u32() % 64) as f64 / 16.0,
                _ => 0.001 + (rng.u32() % 1000) as f64 * 0.0001,
            };
            ops.push(Op::Frame(dt));
            frames += 1;
            if rng.u32() % 3 == 0 {
                ops.push(random_spawn(&mut rng));
            }
        }
        let seed = rng.u32();
        compare_round(round, n, seed, &ops, t0, gravity);
    }
    eprintln!("trajectory_parity: 150 pools, {frames} physics frames bit-exact");
}

#[test]
fn rocket_trail_parity() {
    let _g = RAND_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x0C4E_7124);
    let mut trails = 0u32;
    for round in 0..300 {
        let n = [128, 1024][(rng.u32() % 2) as usize];
        let t0 = 1.0 + (rng.u32() % 1000) as f64 * 0.1;
        let gravity = 100.0 + (rng.u32() % 8) as f32 * 100.0;

        // every trail variant in sequence over one shared tracercount, with
        // physics frames between (tracer particles are pt_static; rocket/
        // smoke are pt_fire; blood is pt_grav)
        let mut ops: Vec<Op> = Vec::new();
        for typ in [0, 1, 2, 3, 4, 5, 6, 128, 129, 130, 131, 132, 133, 134] {
            let start = rng.vec(500.0);
            let end = [
                start[0] + rng.frange(120.0),
                start[1] + rng.frange(120.0),
                start[2] + rng.frange(120.0),
            ];
            ops.push(Op::Trail(start, end, typ));
            trails += 1;
            if rng.u32() % 2 == 0 {
                ops.push(Op::Frame(0.001 + (rng.u32() % 500) as f64 * 0.0001));
            }
        }
        let seed = rng.u32();
        compare_round(round, n, seed, &ops, t0, gravity);
    }
    eprintln!("rocket_trail_parity: {trails} trails (all 14 type variants) bit-exact");
}
