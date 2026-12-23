//! Differential parity for the SV_ClientThink movement path — frozen C
//! reference (cref/sv_user_ref.c, bodies verbatim from sv_user.c) vs
//! quakecore::sv_user_pure::svu_client_think. The file-static working
//! globals and the touched player fields become an explicit state struct on
//! both sides; the friction dropoff probe (SV_Move) is preset per call via
//! trace_fraction. Fuzzes every branch: movetypes (incl. NONE early-out and
//! the noclip velocity copy), FL_ONGROUND/FL_WATERJUMP, waterlevel (the
//! >=2 water branch), dead, fixangle, the teleporter-backup hack
//! (sv.time vs teleport_time), edge friction (trace_fraction == 1), cvar
//! ranges, and the f32/f64 promotion points noted in sv_user_pure.rs.

use quakecore::sv_user_pure::{SvUserState, UserCmd};

mod common;

// The C reference keeps its working globals as file-scope statics
// (suv/suv_wishdir/...), so the two tests below must not run concurrently —
// same discipline as the other C-ref suites (HUNK_LOCK).
use common::HUNK_LOCK;

#[repr(C)]
#[derive(Clone, Copy)]
struct CCmd {
    viewangles: [f32; 3],
    forwardmove: f32,
    sidemove: f32,
    upmove: f32,
}

/// Field order mirrors cref/sv_user_ref.c's svuser_state_t exactly (repr(C)).
#[repr(C)]
#[derive(Clone, Copy)]
struct CState {
    origin: [f32; 3],
    velocity: [f32; 3],
    angles: [f32; 3],
    v_angle: [f32; 3],
    punchangle: [f32; 3],
    movedir: [f32; 3],
    mins: [f32; 3],
    movetype: f32,
    flags: f32,
    health: f32,
    waterlevel: f32,
    teleport_time: f32,
    fixangle: f32,
    cmd: CCmd,
    sv_time: f64,
    friction: f32,
    stopspeed: f32,
    maxspeed: f32,
    accelerate: f32,
    edgefriction: f32,
    frametime: f64,
    trace_fraction: f32,
    rollangle: f32,
    rollspeed: f32,
}

extern "C" {
    fn SVU_ClientThink(s: *mut CState);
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
    fn f32v(&mut self, lo: f32, hi: f32) -> f32 {
        let t = (self.u32() as f64) / (u32::MAX as f64);
        (lo as f64 + t * (hi - lo) as f64) as f32
    }
    fn pick(&mut self, n: u32) -> u32 {
        self.u32() % n
    }
}

/// The movetypes the real server sees, plus a non-integral value exercising
/// the (int) casts.
fn pick_movetype(rng: &mut Rng) -> f32 {
    match rng.pick(8) {
        0 => 0.0,          // NONE (early return)
        1 => 3.0,          // WALK
        2 => 5.0,          // FLY
        3 => 6.0,          // TOSS
        4 => 8.0,          // NOCLIP
        5 => 9.0,          // FLYMISSILE
        6 => 10.0,         // BOUNCE
        _ => rng.f32v(-2.0, 12.0),
    }
}

fn fill(rng: &mut Rng) -> SvUserState {
    let mut s = SvUserState::default();
    s.origin = [rng.f32v(-2048.0, 2048.0), rng.f32v(-2048.0, 2048.0), rng.f32v(-512.0, 1024.0)];
    s.velocity = [
        rng.f32v(-400.0, 400.0),
        rng.f32v(-400.0, 400.0),
        rng.f32v(-400.0, 400.0),
    ];
    s.angles = [rng.f32v(-80.0, 80.0), rng.f32v(-180.0, 180.0), 0.0];
    s.v_angle = [rng.f32v(-80.0, 80.0), rng.f32v(-180.0, 180.0), 0.0];
    s.punchangle = [
        rng.f32v(-30.0, 30.0),
        rng.f32v(-30.0, 30.0),
        rng.f32v(-30.0, 30.0),
    ];
    s.movedir = [rng.f32v(-300.0, 300.0), rng.f32v(-300.0, 300.0), 0.0];
    s.mins[2] = rng.f32v(-24.0, 0.0);
    s.movetype = pick_movetype(rng);
    // flags: ONGROUND (512) / WATERJUMP (2048) / both / neither / noise
    let fl = match rng.pick(6) {
        0 => 512,
        1 => 2048,
        2 => 512 | 2048,
        3 => 0,
        4 => 4 | 8, // CLIENT|INWATER noise
        _ => rng.u32() as i32,
    };
    s.flags = fl as f32;
    s.health = if rng.pick(5) == 0 { rng.f32v(-50.0, 0.0) } else { rng.f32v(1.0, 100.0) };
    s.waterlevel = rng.pick(4) as f32;
    s.teleport_time = rng.f32v(-1.0, 10.0);
    s.fixangle = if rng.pick(2) == 0 { 0.0 } else { 1.0 };
    s.cmd = UserCmd {
        viewangles: [0.0; 3],
        forwardmove: rng.f32v(-400.0, 400.0),
        sidemove: rng.f32v(-400.0, 400.0),
        upmove: rng.f32v(-400.0, 400.0),
    };
    s.sv_time = rng.f32v(-1.0, 12.0) as f64;
    s.friction = rng.f32v(0.0, 8.0);
    s.stopspeed = if rng.pick(3) == 0 { 100.0 } else { rng.f32v(50.0, 200.0) };
    s.maxspeed = rng.f32v(50.0, 500.0);
    s.accelerate = rng.f32v(0.0, 20.0);
    s.edgefriction = rng.f32v(0.0, 4.0);
    s.frametime = rng.f32v(0.0, 0.05) as f64;
    // the dropoff probe: exactly 1.0 (edge friction), fractional, or 0
    s.trace_fraction = match rng.pick(4) {
        0 => 1.0,
        1 => 0.0,
        2 => rng.f32v(0.0, 1.0),
        _ => rng.f32v(0.0, 2.0),
    };
    s.rollangle = rng.f32v(0.0, 8.0);
    s.rollspeed = rng.f32v(1.0, 400.0);
    s
}

fn to_c(s: &SvUserState) -> CState {
    CState {
        origin: s.origin,
        velocity: s.velocity,
        angles: s.angles,
        v_angle: s.v_angle,
        punchangle: s.punchangle,
        movedir: s.movedir,
        mins: s.mins,
        movetype: s.movetype,
        flags: s.flags,
        health: s.health,
        waterlevel: s.waterlevel,
        teleport_time: s.teleport_time,
        fixangle: s.fixangle,
        cmd: CCmd {
            viewangles: s.cmd.viewangles,
            forwardmove: s.cmd.forwardmove,
            sidemove: s.cmd.sidemove,
            upmove: s.cmd.upmove,
        },
        sv_time: s.sv_time,
        friction: s.friction,
        stopspeed: s.stopspeed,
        maxspeed: s.maxspeed,
        accelerate: s.accelerate,
        edgefriction: s.edgefriction,
        frametime: s.frametime,
        trace_fraction: s.trace_fraction,
        rollangle: s.rollangle,
        rollspeed: s.rollspeed,
    }
}

fn bits3(v: &[f32; 3]) -> [u32; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

#[test]
fn client_think_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x517_0C_1);
    for i in 0..40_000u32 {
        let s = fill(&mut rng);

        let mut c_state = to_c(&s);
        let mut r_state = s.clone();
        unsafe { SVU_ClientThink(&mut c_state) };
        quakecore::sv_user_pure::svu_client_think(&mut r_state);

        let ctx = format!(
            "iter {i}: movetype {} flags {} health {} waterlevel {} trace {}",
            c_state.movetype, c_state.flags, c_state.health, c_state.waterlevel,
            c_state.trace_fraction
        );
        assert_eq!(bits3(&c_state.velocity), bits3(&r_state.velocity), "velocity: {ctx} (C {:?} R {:?})", c_state.velocity, r_state.velocity);
        assert_eq!(bits3(&c_state.angles), bits3(&r_state.angles), "angles: {ctx} (C {:?} R {:?})", c_state.angles, r_state.angles);
        assert_eq!(bits3(&c_state.punchangle), bits3(&r_state.punchangle), "punchangle: {ctx} (C {:?} R {:?})", c_state.punchangle, r_state.punchangle);
        assert_eq!(c_state.flags.to_bits(), r_state.flags.to_bits(), "flags: {ctx}");
        assert_eq!(c_state.teleport_time.to_bits(), r_state.teleport_time.to_bits(), "teleport_time: {ctx}");
        assert_eq!(bits3(&c_state.origin), bits3(&r_state.origin), "origin must not change: {ctx}");
    }
    eprintln!("client_think_parity: 40000 movement states bit-exact");
}

/// A long random walk: feed each output state back in as the next input so
/// accumulated rounding has time to diverge (the demo-determinism concern).
#[test]
fn client_think_walk_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x57A1C);
    for walk in 0..200u32 {
        let mut s = fill(&mut rng);
        for _ in 0..200 {
            let mut c_state = to_c(&s);
            unsafe { SVU_ClientThink(&mut c_state) };
            quakecore::sv_user_pure::svu_client_think(&mut s);

            let ctx = format!("walk {walk}: {:?}", s.movetype);
            assert_eq!(bits3(&c_state.velocity), bits3(&s.velocity), "velocity: {ctx}");
            assert_eq!(bits3(&c_state.angles), bits3(&s.angles), "angles: {ctx}");
            assert_eq!(c_state.teleport_time.to_bits(), s.teleport_time.to_bits(), "teleport: {ctx}");
            assert_eq!(c_state.flags.to_bits(), s.flags.to_bits(), "flags: {ctx}");

            // feed the post-move state forward; also randomize the cmd and
            // cvars a little so the walk crosses branches
            s.cmd.forwardmove = rng.f32v(-400.0, 400.0);
            s.cmd.sidemove = rng.f32v(-400.0, 400.0);
            s.cmd.upmove = rng.f32v(-400.0, 400.0);
            s.sv_time += s.frametime;
            s.trace_fraction = if rng.pick(3) == 0 { 1.0 } else { rng.f32v(0.0, 1.0) };
        }
    }
    eprintln!("client_think_walk_parity: 200x200 chained moves bit-exact");
}
