//! Differential parity for view.c's view-feel math: the frozen C reference
//! (cref/view_ref.c) vs quakecore::view. V_CalcRoll (camera roll from sideways
//! velocity) and V_CalcBob (walk bob) must match bit-for-bit — including every
//! C float<->double promotion through AngleVectors / sqrt / sin / M_PI.

use quakecore::view;
use std::sync::Mutex;

// view_ref.c reaches the C originals through shared file-scope statics (cl,
// cvars, forward/right/up). cargo runs #[test] fns in parallel, so serialize
// every call into the cref behind this lock.
static CREF: Mutex<()> = Mutex::new(());

extern "C" {
    fn vref_calc_roll(angles: *const f32, velocity: *const f32, rollangle: f32, rollspeed: f32) -> f32;
    fn vref_calc_bob(time: f64, velocity: *const f32, bob: f32, bobcycle: f32, bobup: f32) -> f32;
    fn vref_calc_blend(percents: *const i32, destcolors: *const i32, cshiftpercent: f32, out: *mut f32);
    #[allow(clippy::too_many_arguments)]
    fn vref_add_idle(
        viewangles: *mut f32,
        time: f64,
        idlescale: f32,
        iroll_cycle: f32,
        iroll_level: f32,
        ipitch_cycle: f32,
        ipitch_level: f32,
        iyaw_cycle: f32,
        iyaw_level: f32,
    );
    fn vref_bound_offsets(vieworg: *mut f32, ent_origin: *const f32);
    fn vref_set_contents_color(contents: i32, out_destcolor: *mut i32, out_percent: *mut i32);
    fn vref_calc_powerup_cshift(destcolor: *mut i32, percent: *mut i32, items: i32);
    #[allow(clippy::too_many_arguments)]
    fn vref_drift_pitch(
        pitchvel: *mut f32,
        driftmove: *mut f32,
        nodrift: *mut i32,
        laststop: *mut f64,
        viewangles_pitch: *mut f32,
        nclip: i32,
        onground: i32,
        demoplayback: i32,
        forwardmove: f32,
        forwardspeed: f32,
        frametime: f64,
        centermove: f32,
        centerspeed: f32,
        idealpitch: f32,
        time: f64,
    );
    #[allow(clippy::too_many_arguments)]
    fn vref_calc_view_roll(
        viewangles: *mut f32,
        ent_angles: *const f32,
        velocity: *const f32,
        rollangle: f32,
        rollspeed: f32,
        dmg_time: *mut f32,
        kicktime: f32,
        dmg_roll: f32,
        dmg_pitch: f32,
        frametime: f64,
        health: i32,
    );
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
    /// f32 in [-range, range]
    fn f(&mut self, range: f32) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 * range - range
    }
    /// f32 in [lo, hi]
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

#[test]
fn v_calc_roll_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x2317_4011);
    for _ in 0..300_000 {
        let angles = [rng.f(360.0), rng.f(360.0), rng.f(360.0)];
        let velocity = [rng.f(900.0), rng.f(900.0), rng.f(900.0)];
        let rollangle = rng.range(0.0, 20.0); // cl_rollangle default 2.0
        let rollspeed = rng.range(1.0, 400.0); // cl_rollspeed default 200
        let c = unsafe { vref_calc_roll(angles.as_ptr(), velocity.as_ptr(), rollangle, rollspeed) };
        let r = view::v_calc_roll(&angles, &velocity, rollangle, rollspeed);
        assert_eq!(
            c.to_bits(),
            r.to_bits(),
            "V_CalcRoll: angles {angles:?} vel {velocity:?} ra {rollangle} rs {rollspeed} -> c {c} r {r}"
        );
    }
}

#[test]
fn v_calc_bob_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x5AB0_FACE);
    for _ in 0..300_000 {
        let time = rng.range(0.0, 1000.0) as f64;
        let velocity = [rng.f(900.0), rng.f(900.0), rng.f(900.0)];
        let bob = rng.range(0.0, 0.06); // cl_bob default 0.02
        let bobcycle = rng.range(0.05, 2.0); // cl_bobcycle default 0.6 (keeps time/cycle in int range)
        let bobup = rng.range(0.02, 0.98); // cl_bobup default 0.5 (in (0,1): no /0 either branch)
        let c = unsafe { vref_calc_bob(time, velocity.as_ptr(), bob, bobcycle, bobup) };
        let r = view::v_calc_bob(time, &velocity, bob, bobcycle, bobup);
        assert_eq!(
            c.to_bits(),
            r.to_bits(),
            "V_CalcBob: t {time} vel {velocity:?} bob {bob} cyc {bobcycle} up {bobup} -> c {c} r {r}"
        );
    }
}

#[test]
fn v_calc_blend_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x1B_1E_4D_77);
    for _ in 0..300_000 {
        let mut percents = [0i32; 4];
        let mut destcolors = [0i32; 12];
        let mut cshifts = [view::CShift { destcolor: [0; 3], percent: 0 }; view::NUM_CSHIFTS];
        for j in 0..4 {
            let p = rng.range(0.0, 100.0) as i32;
            percents[j] = p;
            cshifts[j].percent = p;
            for k in 0..3 {
                let c = rng.range(0.0, 255.0) as i32;
                destcolors[j * 3 + k] = c;
                cshifts[j].destcolor[k] = c;
            }
        }
        let cshiftpercent = rng.range(0.0, 100.0);
        let mut cout = [0f32; 4];
        unsafe { vref_calc_blend(percents.as_ptr(), destcolors.as_ptr(), cshiftpercent, cout.as_mut_ptr()) };
        let r = view::v_calc_blend(&cshifts, cshiftpercent);
        for i in 0..4 {
            assert_eq!(cout[i].to_bits(), r[i].to_bits(), "V_CalcBlend[{i}]: pct {percents:?} cp {cshiftpercent} -> c {} r {}", cout[i], r[i]);
        }
    }
}

#[test]
fn v_add_idle_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x2C_1D_1E_05);
    for _ in 0..300_000 {
        let mut va_c = [rng.f(180.0), rng.f(180.0), rng.f(180.0)];
        let mut va_r = va_c;
        let time = rng.range(0.0, 1000.0) as f64;
        let idle = rng.range(0.0, 2.0);
        let (irc, irl) = (rng.range(0.1, 1.0), rng.range(0.0, 1.0));
        let (ipc, ipl) = (rng.range(0.1, 1.0), rng.range(0.0, 1.0));
        let (iyc, iyl) = (rng.range(0.1, 1.0), rng.range(0.0, 1.0));
        unsafe { vref_add_idle(va_c.as_mut_ptr(), time, idle, irc, irl, ipc, ipl, iyc, iyl) };
        view::v_add_idle(&mut va_r, time, idle, irc, irl, ipc, ipl, iyc, iyl);
        for i in 0..3 {
            assert_eq!(va_c[i].to_bits(), va_r[i].to_bits(), "V_AddIdle[{i}]: t {time} idle {idle} -> c {} r {}", va_c[i], va_r[i]);
        }
    }
}

#[test]
fn v_bound_offsets_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x30_1A_77_42);
    for _ in 0..300_000 {
        let ent = [rng.f(2000.0), rng.f(2000.0), rng.f(2000.0)];
        // near the entity so both the clamp and no-clamp branches get hit
        let vo = [ent[0] + rng.f(40.0), ent[1] + rng.f(40.0), ent[2] + rng.f(50.0)];
        let mut vc = vo;
        let mut vr = vo;
        unsafe { vref_bound_offsets(vc.as_mut_ptr(), ent.as_ptr()) };
        view::v_bound_offsets(&mut vr, &ent);
        for i in 0..3 {
            assert_eq!(vc[i].to_bits(), vr[i].to_bits(), "V_BoundOffsets[{i}]: ent {ent:?} vo {vo:?} -> c {} r {}", vc[i], vr[i]);
        }
    }
}

#[test]
fn v_calc_view_roll_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x41_2B_18_C0);
    for _ in 0..300_000 {
        let viewangles = [rng.f(180.0), rng.f(180.0), rng.f(180.0)];
        let ent_angles = [rng.f(360.0), rng.f(360.0), rng.f(360.0)];
        let velocity = [rng.f(900.0), rng.f(900.0), rng.f(900.0)];
        let rollangle = rng.range(0.0, 20.0);
        let rollspeed = rng.range(1.0, 400.0);
        let dmg0 = rng.range(-1.0, 2.0); // some <=0 (no kick), some >0
        let kicktime = rng.range(0.1, 1.0);
        let dmg_roll = rng.f(60.0);
        let dmg_pitch = rng.f(60.0);
        let frametime = rng.range(0.0, 0.1) as f64;
        let health = rng.range(-50.0, 200.0) as i32; // some <=0 (dead angle)
        let (mut vc, mut vr) = (viewangles, viewangles);
        let (mut dc, mut dr) = (dmg0, dmg0);
        unsafe {
            vref_calc_view_roll(vc.as_mut_ptr(), ent_angles.as_ptr(), velocity.as_ptr(), rollangle, rollspeed, &mut dc, kicktime, dmg_roll, dmg_pitch, frametime, health)
        };
        view::v_calc_view_roll(&mut vr, &ent_angles, &velocity, rollangle, rollspeed, &mut dr, kicktime, dmg_roll, dmg_pitch, frametime, health);
        for i in 0..3 {
            assert_eq!(vc[i].to_bits(), vr[i].to_bits(),
                "V_CalcViewRoll angle[{i}]: va {viewangles:?} dmg0 {dmg0} kt {kicktime} dr {dmg_roll} dp {dmg_pitch} ft {frametime} health {health} -> c {} r {}", vc[i], vr[i]);
        }
        assert_eq!(dc.to_bits(), dr.to_bits(), "V_CalcViewRoll dmg_time: dmg0 {dmg0} ft {frametime} -> c {dc} r {dr}");
    }
}

#[test]
fn v_set_contents_color_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    // the named contents plus arbitrary others (which fall through to water)
    for c in [-1i32, -2, -3, -4, -5, -6, -7, 0, 1, 42, -100, 100] {
        let mut dc = [0i32; 3];
        let mut pc = 0i32;
        unsafe { vref_set_contents_color(c, dc.as_mut_ptr(), &mut pc) };
        let r = view::v_set_contents_color(c);
        assert_eq!((dc, pc), (r.destcolor, r.percent), "V_SetContentsColor contents {c}");
    }
}

#[test]
fn v_calc_powerup_cshift_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x9D_0E_77_1A);
    for _ in 0..200_000 {
        // random item bits (the powerup flags land ~50% each) + random initial shift
        let items = rng.next() as i32;
        let dc0 = [(rng.next() % 256) as i32, (rng.next() % 256) as i32, (rng.next() % 256) as i32];
        let pc0 = (rng.next() % 256) as i32;
        let (mut dc, mut pc) = (dc0, pc0);
        let mut cshift = view::CShift { destcolor: dc0, percent: pc0 };
        unsafe { vref_calc_powerup_cshift(dc.as_mut_ptr(), &mut pc, items) };
        view::v_calc_powerup_cshift(&mut cshift, items);
        assert_eq!((dc, pc), (cshift.destcolor, cshift.percent), "V_CalcPowerupCshift items {items:#x} dc0 {dc0:?} pc0 {pc0}");
    }
}

#[test]
fn v_drift_pitch_parity() {
    let _g = CREF.lock().unwrap_or_else(|e| e.into_inner());
    let mut rng = Rng::new(0x7D_1F_3E_2B);
    for _ in 0..300_000 {
        let time = rng.range(0.0, 100.0) as f64;
        let pv0 = rng.f(500.0);
        let dm0 = rng.range(0.0, 1.0);
        let nd0 = (rng.next() & 1) as i32;
        // half the time laststop == time (exercises V_StartPitchDrift's early out)
        let ls0 = if rng.next() & 1 == 0 { time } else { rng.range(0.0, 100.0) as f64 };
        let vap0 = rng.f(90.0);
        let nclip = (rng.next() % 8 == 0) as i32;
        let onground = (rng.next() % 8 != 0) as i32;
        let demo = (rng.next() % 8 == 0) as i32;
        let fwd = rng.f(400.0);
        let fwdspeed = rng.range(50.0, 300.0);
        let ft = rng.range(0.0, 0.1) as f64;
        let cmove = rng.range(0.05, 0.5);
        let cspeed = rng.range(100.0, 800.0);
        let ideal = rng.f(90.0);

        let (mut pv, mut dm, mut nd, mut ls, mut vap) = (pv0, dm0, nd0, ls0, vap0);
        unsafe {
            vref_drift_pitch(&mut pv, &mut dm, &mut nd, &mut ls, &mut vap, nclip, onground, demo, fwd, fwdspeed, ft, cmove, cspeed, ideal, time)
        };
        let mut d = view::PitchDrift { pitchvel: pv0, driftmove: dm0, nodrift: nd0, laststop: ls0 };
        let mut vap_r = vap0;
        view::v_drift_pitch(&mut d, &mut vap_r, nclip != 0, onground != 0, demo != 0, fwd, fwdspeed, ft, cmove, cspeed, ideal, time);

        let tag = format!("nd0 {nd0} nclip {nclip} og {onground} demo {demo} fwd {fwd} ideal {ideal} vap0 {vap0}");
        assert_eq!(pv.to_bits(), d.pitchvel.to_bits(), "pitchvel: {tag}");
        assert_eq!(dm.to_bits(), d.driftmove.to_bits(), "driftmove: {tag}");
        assert_eq!(nd, d.nodrift, "nodrift: {tag}");
        assert_eq!(ls.to_bits(), d.laststop.to_bits(), "laststop: {tag}");
        assert_eq!(vap.to_bits(), vap_r.to_bits(), "viewangles_pitch: {tag}");
    }
}
