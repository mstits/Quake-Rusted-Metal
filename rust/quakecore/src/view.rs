//! Port of view.c's view-feel math — the camera roll from sideways motion and
//! the walk bob. These are pure functions taking the cvar / client state as
//! parameters, so they diff-test bit-for-bit against the C original
//! (`view_parity`); the engine-gated `#[no_mangle]` wrappers added at promote
//! read the globals (cl_rollangle, cl.time, ...) and call straight into these.
//!
//! Byte-exactness lives in the float/double promotions: C promotes float to
//! double across `M_PI * x`, `sqrt(...)`, `sin(...)` and the `0.3`/`0.7`
//! double literals, then truncates back to the `float` result. The casts below
//! reproduce that exactly.

use crate::math::AngleVectors;
use core::f64::consts::PI;

#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `V_CalcRoll` — camera roll induced by sideways velocity. `rollangle` and
/// `rollspeed` are cl_rollangle.value / cl_rollspeed.value.
pub fn v_calc_roll(angles: &[f32; 3], velocity: &[f32; 3], rollangle: f32, rollspeed: f32) -> f32 {
    let mut forward = [0.0f32; 3];
    let mut right = [0.0f32; 3];
    let mut up = [0.0f32; 3];
    AngleVectors(angles, &mut forward, &mut right, &mut up);

    let side0 = dot(velocity, &right);
    let sign = if side0 < 0.0 { -1.0f32 } else { 1.0f32 };
    let mut side = side0.abs(); // C: fabs(double) of the float, exact for abs

    let value = rollangle;
    if side < rollspeed {
        side = side * value / rollspeed;
    } else {
        side = value;
    }
    side * sign
}

/// `V_CalcBob` — view bob proportional to xy-plane speed. `time` is cl.time;
/// `bob`/`bobcycle`/`bobup` are cl_bob / cl_bobcycle / cl_bobup .value.
pub fn v_calc_bob(time: f64, velocity: &[f32; 3], bob: f32, bobcycle: f32, bobup: f32) -> f32 {
    // cycle = cl.time - (int)(cl.time/bobcycle)*bobcycle;  then  cycle /= bobcycle
    let q = (time / bobcycle as f64) as i32; // (int)(cl.time / value)
    let mut cycle = (time - (q as f32 * bobcycle) as f64) as f32;
    cycle /= bobcycle;
    if cycle < bobup {
        cycle = (PI * cycle as f64 / bobup as f64) as f32;
    } else {
        cycle = (PI + PI * (cycle - bobup) as f64 / (1.0 - bobup as f64)) as f32;
    }

    // bob = sqrt(vx*vx + vy*vy) * bob;  (sqrt/* in double, result truncated)
    let mag2 = velocity[0] * velocity[0] + velocity[1] * velocity[1];
    let mut b = ((mag2 as f64).sqrt() * bob as f64) as f32;
    // bob = bob*0.3 + bob*0.7*sin(cycle);
    b = (b as f64 * 0.3 + b as f64 * 0.7 * (cycle as f64).sin()) as f32;
    if b > 4.0 {
        b = 4.0;
    } else if b < -7.0 {
        b = -7.0;
    }
    b
}

// Quake angle-vector order.
const PITCH: usize = 0;
const YAW: usize = 1;
const ROLL: usize = 2;

/// One color-shift layer (cl.cshifts[]): a destination color and a 0..255 percent.
#[derive(Clone, Copy)]
pub struct CShift {
    pub destcolor: [i32; 3],
    pub percent: i32,
}

/// Number of screen color-shift layers (contents / damage / bonus / powerup).
pub const NUM_CSHIFTS: usize = 4;

/// `V_CalcBlend` — composite the cshift layers into the screen blend
/// `[r, g, b, a]` (0..1). `cshiftpercent` is gl_cshiftpercent.value.
pub fn v_calc_blend(cshifts: &[CShift; NUM_CSHIFTS], cshiftpercent: f32) -> [f32; 4] {
    let mut r = 0.0f32;
    let mut g = 0.0f32;
    let mut b = 0.0f32;
    let mut a = 0.0f32;

    for cs in cshifts.iter() {
        if cshiftpercent == 0.0 {
            continue;
        }
        // a2 = ((percent * cshiftpercent) / 100.0) / 255.0;  (int*float in float, /100/255 in double)
        let a2 = ((cs.percent as f32 * cshiftpercent) as f64 / 100.0 / 255.0) as f32;
        if a2 == 0.0 {
            continue;
        }
        a += a2 * (1.0 - a);
        let a2 = a2 / a;
        r = r * (1.0 - a2) + cs.destcolor[0] as f32 * a2;
        g = g * (1.0 - a2) + cs.destcolor[1] as f32 * a2;
        b = b * (1.0 - a2) + cs.destcolor[2] as f32 * a2;
    }

    let mut blend = [(r as f64 / 255.0) as f32, (g as f64 / 255.0) as f32, (b as f64 / 255.0) as f32, a];
    if blend[3] > 1.0 {
        blend[3] = 1.0;
    }
    if blend[3] < 0.0 {
        blend[3] = 0.0;
    }
    blend
}

/// `V_AddIdle` — add the idle view sway (sin of time per axis) into `viewangles`
/// `[pitch, yaw, roll]` in place. Each term is computed in double and added to
/// the float angle. The cvars are v_idlescale and the per-axis cycle/level.
#[allow(clippy::too_many_arguments)]
pub fn v_add_idle(
    viewangles: &mut [f32; 3],
    time: f64,
    idlescale: f32,
    iroll_cycle: f32,
    iroll_level: f32,
    ipitch_cycle: f32,
    ipitch_level: f32,
    iyaw_cycle: f32,
    iyaw_level: f32,
) {
    viewangles[ROLL] = (viewangles[ROLL] as f64
        + idlescale as f64 * (time * iroll_cycle as f64).sin() * iroll_level as f64)
        as f32;
    viewangles[PITCH] = (viewangles[PITCH] as f64
        + idlescale as f64 * (time * ipitch_cycle as f64).sin() * ipitch_level as f64)
        as f32;
    viewangles[YAW] = (viewangles[YAW] as f64
        + idlescale as f64 * (time * iyaw_cycle as f64).sin() * iyaw_level as f64)
        as f32;
}

/// `V_BoundOffsets` — clamp the refresh origin to within the view entity's
/// clipping hull so the camera can't end up inside a wall (±14 xy, -22..+30 z).
pub fn v_bound_offsets(vieworg: &mut [f32; 3], ent_origin: &[f32; 3]) {
    if vieworg[0] < ent_origin[0] - 14.0 {
        vieworg[0] = ent_origin[0] - 14.0;
    } else if vieworg[0] > ent_origin[0] + 14.0 {
        vieworg[0] = ent_origin[0] + 14.0;
    }
    if vieworg[1] < ent_origin[1] - 14.0 {
        vieworg[1] = ent_origin[1] - 14.0;
    } else if vieworg[1] > ent_origin[1] + 14.0 {
        vieworg[1] = ent_origin[1] + 14.0;
    }
    if vieworg[2] < ent_origin[2] - 22.0 {
        vieworg[2] = ent_origin[2] - 22.0;
    } else if vieworg[2] > ent_origin[2] + 30.0 {
        vieworg[2] = ent_origin[2] + 30.0;
    }
}

/// `V_CalcViewRoll` — roll from movement (via `v_calc_roll`) plus the damage
/// kick, applied to `viewangles` in place; advances `dmg_time` and forces the
/// dead-view roll when health <= 0. `rollangle`/`rollspeed` feed v_calc_roll.
#[allow(clippy::too_many_arguments)]
pub fn v_calc_view_roll(
    viewangles: &mut [f32; 3],
    ent_angles: &[f32; 3],
    velocity: &[f32; 3],
    rollangle: f32,
    rollspeed: f32,
    dmg_time: &mut f32,
    kicktime: f32,
    dmg_roll: f32,
    dmg_pitch: f32,
    host_frametime: f64,
    health: i32,
) {
    let side = v_calc_roll(ent_angles, velocity, rollangle, rollspeed);
    viewangles[ROLL] += side;

    if *dmg_time > 0.0 {
        viewangles[ROLL] += *dmg_time / kicktime * dmg_roll;
        viewangles[PITCH] += *dmg_time / kicktime * dmg_pitch;
        *dmg_time = (*dmg_time as f64 - host_frametime) as f32;
    }

    if health <= 0 {
        viewangles[ROLL] = 80.0; // dead view angle
    }
}

/// Client pitch-drift state (cl.pitchvel / driftmove / nodrift / laststop).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchDrift {
    pub pitchvel: f32,
    pub driftmove: f32,
    pub nodrift: i32, // qboolean
    pub laststop: f64,
}

/// `V_StartPitchDrift` — begin recentering the view pitch (unless something just
/// stopped it this frame). `time` is cl.time; `centerspeed` is v_centerspeed.
pub fn v_start_pitch_drift(d: &mut PitchDrift, time: f64, centerspeed: f32) {
    if d.laststop == time {
        return; // something else is keeping it from drifting
    }
    if d.nodrift != 0 || d.pitchvel == 0.0 {
        d.pitchvel = centerspeed;
        d.nodrift = 0;
        d.driftmove = 0.0;
    }
}

/// `V_StopPitchDrift`.
pub fn v_stop_pitch_drift(d: &mut PitchDrift, time: f64) {
    d.laststop = time;
    d.nodrift = 1;
    d.pitchvel = 0.0;
}

/// `V_DriftPitch` — ease the client pitch toward `idealpitch` (the server's),
/// modifying `d` and `viewangles_pitch` in place. Mirrors the original's
/// float/double mix exactly (host_frametime is double).
#[allow(clippy::too_many_arguments)]
pub fn v_drift_pitch(
    d: &mut PitchDrift,
    viewangles_pitch: &mut f32,
    noclip_anglehack: bool,
    onground: bool,
    demoplayback: bool,
    forwardmove: f32,
    forwardspeed: f32,
    host_frametime: f64,
    centermove: f32,
    centerspeed: f32,
    idealpitch: f32,
    time: f64,
) {
    if noclip_anglehack || !onground || demoplayback {
        d.driftmove = 0.0;
        d.pitchvel = 0.0;
        return;
    }

    if d.nodrift != 0 {
        if (forwardmove as f64).abs() < forwardspeed as f64 {
            d.driftmove = 0.0;
        } else {
            d.driftmove = (d.driftmove as f64 + host_frametime) as f32;
        }
        if d.driftmove > centermove {
            v_start_pitch_drift(d, time, centerspeed);
        }
        return;
    }

    let delta = idealpitch - *viewangles_pitch;
    if delta == 0.0 {
        d.pitchvel = 0.0;
        return;
    }

    let mut mv = (host_frametime * d.pitchvel as f64) as f32;
    d.pitchvel = (d.pitchvel as f64 + host_frametime * centerspeed as f64) as f32;

    if delta > 0.0 {
        if mv > delta {
            d.pitchvel = 0.0;
            mv = delta;
        }
        *viewangles_pitch += mv;
    } else if delta < 0.0 {
        if mv > -delta {
            d.pitchvel = 0.0;
            mv = -delta;
        }
        *viewangles_pitch -= mv;
    }
}

const CONTENTS_EMPTY: i32 = -1;
const CONTENTS_SOLID: i32 = -2;
const CONTENTS_SLIME: i32 = -4;
const CONTENTS_LAVA: i32 = -5;

const IT_INVISIBILITY: i32 = 524288;
const IT_INVULNERABILITY: i32 = 1048576;
const IT_SUIT: i32 = 2097152;
const IT_QUAD: i32 = 4194304;

const CSHIFT_EMPTY: CShift = CShift { destcolor: [130, 80, 50], percent: 0 };
const CSHIFT_WATER: CShift = CShift { destcolor: [130, 80, 50], percent: 128 };
const CSHIFT_SLIME: CShift = CShift { destcolor: [0, 25, 5], percent: 150 };
const CSHIFT_LAVA: CShift = CShift { destcolor: [255, 80, 0], percent: 150 };

/// `V_SetContentsColor` — the contents color-shift (cl.cshifts[CSHIFT_CONTENTS])
/// for the leaf the view is in.
pub fn v_set_contents_color(contents: i32) -> CShift {
    match contents {
        CONTENTS_EMPTY | CONTENTS_SOLID => CSHIFT_EMPTY,
        CONTENTS_LAVA => CSHIFT_LAVA,
        CONTENTS_SLIME => CSHIFT_SLIME,
        _ => CSHIFT_WATER,
    }
}

/// `V_CalcPowerupCshift` — set the powerup color-shift (cl.cshifts[CSHIFT_POWERUP])
/// from the active items, in place. With no powerup only the percent is cleared
/// (destcolor is left untouched), matching the original.
pub fn v_calc_powerup_cshift(cshift: &mut CShift, items: i32) {
    if items & IT_QUAD != 0 {
        cshift.destcolor = [0, 0, 255];
        cshift.percent = 30;
    } else if items & IT_SUIT != 0 {
        cshift.destcolor = [0, 255, 0];
        cshift.percent = 20;
    } else if items & IT_INVISIBILITY != 0 {
        cshift.destcolor = [100, 100, 100];
        cshift.percent = 100;
    } else if items & IT_INVULNERABILITY != 0 {
        cshift.destcolor = [255, 255, 0];
        cshift.percent = 30;
    } else {
        cshift.percent = 0;
    }
}

/// Engine glue for view.c: the `#[no_mangle]` FFI wrappers, view.c's file globals
/// (the cvars, `v_dmg_time`/`v_dmg_roll`/`v_dmg_pitch`, the `cshift_*` defaults,
/// `gammatable`/`ramps`/`v_blend`, the file-global `forward`/`right`/`up`), and
/// the view-positioning / palette-flash routines. The float-feel math
/// (bob/roll/drift/blend/idle) delegates to the pure cores above
/// (`crate::view::v_calc_roll` / `v_calc_bob` / `v_calc_blend` / `v_add_idle`
/// / `v_drift_pitch` / `v_calc_view_roll` / `v_bound_offsets` /
/// `v_set_contents_color` / `v_calc_powerup_cshift`). This is the !GLQUAKE
/// (software) build: `V_UpdatePalette` is the palette-rebuild path, and the
/// crosshair is drawn in `V_RenderView`. Engine-gated; the C symbols stay until
/// the integrator drops view.c from the link.
#[cfg(feature = "engine")]
#[allow(non_snake_case, non_upper_case_globals)]
pub mod engine {
    use super::{
        v_add_idle, v_bound_offsets, v_calc_blend, v_calc_bob, v_calc_powerup_cshift,
        v_calc_roll, v_calc_view_roll, v_drift_pitch, v_set_contents_color, CShift, PitchDrift,
        NUM_CSHIFTS, PITCH, ROLL, YAW,
    };
    use crate::ffi::{client_state_t, cshift_t, entity_t, refdef_t, viddef_t, vrect_t};
    use core::ffi::{c_char, c_int, c_uint};
    use core::ptr::{addr_of, addr_of_mut};

    // --- constants from src/core/quakedef_part0.h / bspfile.h ---
    const STAT_HEALTH: usize = 0;
    const STAT_WEAPON: usize = 2;
    const STAT_WEAPONFRAME: usize = 5;

    // src/core/client.h
    const CSHIFT_CONTENTS: usize = 0;
    const CSHIFT_DAMAGE: usize = 1;
    const CSHIFT_BONUS: usize = 2;
    const CSHIFT_POWERUP: usize = 3;

    // --- cvar_t — matches src/core/cvar.h (cl_input.rs / chase.rs layout) ---
    #[repr(C)]
    pub struct CvarT {
        pub name: *const c_char,
        pub string: *const c_char,
        pub archive: c_uint,
        pub server: c_uint,
        pub value: f32,
        pub next: *mut CvarT,
    }
    unsafe impl Sync for CvarT {}

    const fn cvar(name: &core::ffi::CStr, val: &core::ffi::CStr, archive: c_uint) -> CvarT {
        CvarT {
            name: name.as_ptr(),
            string: val.as_ptr(),
            archive,
            server: 0,
            value: 0.0,
            next: core::ptr::null_mut(),
        }
    }

    type Xcommand = Option<unsafe extern "C" fn()>;

    // ---- view.c cvars (same C names / defaults / archive flags) ----
    #[no_mangle]
    pub static mut lcd_x: CvarT = cvar(c"lcd_x", c"0", 0);
    #[no_mangle]
    pub static mut lcd_yaw: CvarT = cvar(c"lcd_yaw", c"0", 0);

    #[no_mangle]
    pub static mut scr_ofsx: CvarT = cvar(c"scr_ofsx", c"0", 0);
    #[no_mangle]
    pub static mut scr_ofsy: CvarT = cvar(c"scr_ofsy", c"0", 0);
    #[no_mangle]
    pub static mut scr_ofsz: CvarT = cvar(c"scr_ofsz", c"0", 0);

    #[no_mangle]
    pub static mut cl_rollspeed: CvarT = cvar(c"cl_rollspeed", c"200", 0);
    #[no_mangle]
    pub static mut cl_rollangle: CvarT = cvar(c"cl_rollangle", c"2.0", 0);

    #[no_mangle]
    pub static mut cl_bob: CvarT = cvar(c"cl_bob", c"0.02", 0);
    #[no_mangle]
    pub static mut cl_bobcycle: CvarT = cvar(c"cl_bobcycle", c"0.6", 0);
    #[no_mangle]
    pub static mut cl_bobup: CvarT = cvar(c"cl_bobup", c"0.5", 0);

    #[no_mangle]
    pub static mut v_kicktime: CvarT = cvar(c"v_kicktime", c"0.5", 0);
    #[no_mangle]
    pub static mut v_kickroll: CvarT = cvar(c"v_kickroll", c"0.6", 0);
    #[no_mangle]
    pub static mut v_kickpitch: CvarT = cvar(c"v_kickpitch", c"0.6", 0);

    #[no_mangle]
    pub static mut v_iyaw_cycle: CvarT = cvar(c"v_iyaw_cycle", c"2", 0);
    #[no_mangle]
    pub static mut v_iroll_cycle: CvarT = cvar(c"v_iroll_cycle", c"0.5", 0);
    #[no_mangle]
    pub static mut v_ipitch_cycle: CvarT = cvar(c"v_ipitch_cycle", c"1", 0);
    #[no_mangle]
    pub static mut v_iyaw_level: CvarT = cvar(c"v_iyaw_level", c"0.3", 0);
    #[no_mangle]
    pub static mut v_iroll_level: CvarT = cvar(c"v_iroll_level", c"0.1", 0);
    #[no_mangle]
    pub static mut v_ipitch_level: CvarT = cvar(c"v_ipitch_level", c"0.3", 0);

    #[no_mangle]
    pub static mut v_idlescale: CvarT = cvar(c"v_idlescale", c"0", 0);

    #[no_mangle]
    pub static mut crosshair: CvarT = cvar(c"crosshair", c"0", 1);
    #[no_mangle]
    pub static mut cl_crossx: CvarT = cvar(c"cl_crossx", c"0", 0);
    #[no_mangle]
    pub static mut cl_crossy: CvarT = cvar(c"cl_crossy", c"0", 0);

    #[no_mangle]
    pub static mut gl_cshiftpercent: CvarT = cvar(c"gl_cshiftpercent", c"100", 0);

    #[no_mangle]
    pub static mut v_centermove: CvarT = cvar(c"v_centermove", c"0.15", 0);
    #[no_mangle]
    pub static mut v_centerspeed: CvarT = cvar(c"v_centerspeed", c"500", 0);

    #[no_mangle]
    pub static mut v_gamma: CvarT = cvar(c"gamma", c"1", 1);

    // ---- view.c file globals ----
    #[no_mangle]
    pub static mut v_dmg_time: f32 = 0.0;
    #[no_mangle]
    pub static mut v_dmg_roll: f32 = 0.0;
    #[no_mangle]
    pub static mut v_dmg_pitch: f32 = 0.0;

    // V_CalcRoll / V_CalcRefdef scratch with external linkage in the C source.
    #[no_mangle]
    pub static mut forward: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut right: [f32; 3] = [0.0; 3];
    #[no_mangle]
    pub static mut up: [f32; 3] = [0.0; 3];

    // cshift_t defaults (V_cshift_f edits cshift_empty; V_SetContentsColor copies).
    #[no_mangle]
    pub static mut cshift_empty: cshift_t = cshift_t { destcolor: [130, 80, 50], percent: 0 };
    #[no_mangle]
    pub static mut cshift_water: cshift_t = cshift_t { destcolor: [130, 80, 50], percent: 128 };
    #[no_mangle]
    pub static mut cshift_slime: cshift_t = cshift_t { destcolor: [0, 25, 5], percent: 150 };
    #[no_mangle]
    pub static mut cshift_lava: cshift_t = cshift_t { destcolor: [255, 80, 0], percent: 150 };

    // palette is sent through this; read by menu.c too.
    #[no_mangle]
    pub static mut gammatable: [u8; 256] = [0; 256];
    // GL-only palette ramps (kept for symbol parity; unused on the software path).
    #[no_mangle]
    pub static mut ramps: [[u8; 256]; 3] = [[0; 256]; 3];
    // rgba 0.0 - 1.0 (declared in view.h; produced by V_CalcBlend).
    #[no_mangle]
    pub static mut v_blend: [f32; 4] = [0.0; 4];

    extern "C" {
        // central client state + globals (owned by cl_main.rs / others)
        static mut cl: client_state_t;
        static mut cl_entities: [entity_t; 0]; // MAX_EDICTS array; index by cl.viewentity
        static mut r_refdef: refdef_t;
        static mut vid: viddef_t;
        static mut host_frametime: f64;
        static host_basepal: *mut u8;
        static con_forcedup: c_uint; // console.rs (qboolean)
        static noclip_anglehack: c_uint; // host_cmd.rs (qboolean)
        static scr_vrect: vrect_t; // d_iface.h (screen.c)

        // cvars owned elsewhere
        static cl_forwardspeed: CvarT; // cl_input.rs
        static scr_viewsize: CvarT; // screen.c
        static chase_active: CvarT; // chase.rs

        // mathlib (math.rs)
        fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
        fn VectorNormalize(v: *mut f32) -> f32;

        // refresh / chase
        fn R_RenderView();
        fn R_PushDlights();
        fn Chase_Update();

        // net read (msg.rs)
        fn MSG_ReadByte() -> c_int;
        fn MSG_ReadCoord() -> f32;

        // cmd / cvar registration
        fn Cvar_RegisterVariable(v: *mut CvarT);
        fn Cvar_Set(var_name: *const c_char, value: *const c_char);
        fn Cmd_AddCommand(name: *const c_char, function: Xcommand);
        fn Cmd_Argv(arg: c_int) -> *mut c_char;
        fn atoi(s: *const c_char) -> c_int;
        fn pow(x: f64, y: f64) -> f64;

        // draw / video
        fn Draw_Character(x: c_int, y: c_int, num: c_int);
        fn VID_ShiftPalette(palette: *mut u8);

        // haptics (src/macos)
        fn IN_PlayDamageHaptic(count: f32);
    }

    // cl_entities[] is declared as a zero-length placeholder above; this resolves
    // the i-th entity through the symbol's real (MAX_EDICTS) storage.
    #[inline]
    unsafe fn cl_entity(i: c_int) -> *mut entity_t {
        (addr_of_mut!(cl_entities) as *mut entity_t).add(i as usize)
    }

    /*
    ===============
    V_CalcRoll — used by view and sv_user
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_CalcRoll(angles: *const f32, velocity: *const f32) -> f32 {
        let a = *(angles as *const [f32; 3]);
        let v = *(velocity as *const [f32; 3]);
        // V_CalcRoll writes the file-global forward/right/up via AngleVectors;
        // mirror that side effect so a later read (e.g. V_RenderView's lcd path)
        // sees the same vectors the C original would.
        AngleVectors(
            angles,
            addr_of_mut!(forward) as *mut f32,
            addr_of_mut!(right) as *mut f32,
            addr_of_mut!(up) as *mut f32,
        );
        v_calc_roll(&a, &v, cl_rollangle.value, cl_rollspeed.value)
    }

    #[inline]
    unsafe fn V_CalcBob() -> f32 {
        v_calc_bob(
            cl.time,
            &*addr_of!(cl.velocity),
            cl_bob.value,
            cl_bobcycle.value,
            cl_bobup.value,
        )
    }

    /*
    ===============
    V_StartPitchDrift / V_StopPitchDrift / V_DriftPitch
    ===============
    */
    #[inline]
    unsafe fn read_drift() -> PitchDrift {
        PitchDrift {
            pitchvel: cl.pitchvel,
            driftmove: cl.driftmove,
            nodrift: cl.nodrift as i32,
            laststop: cl.laststop,
        }
    }
    #[inline]
    unsafe fn write_drift(d: &PitchDrift) {
        cl.pitchvel = d.pitchvel;
        cl.driftmove = d.driftmove;
        cl.nodrift = d.nodrift as c_uint;
        cl.laststop = d.laststop;
    }

    #[no_mangle]
    pub unsafe extern "C" fn V_StartPitchDrift() {
        let mut d = read_drift();
        super::v_start_pitch_drift(&mut d, cl.time, v_centerspeed.value);
        write_drift(&d);
    }

    #[no_mangle]
    pub unsafe extern "C" fn V_StopPitchDrift() {
        let mut d = read_drift();
        super::v_stop_pitch_drift(&mut d, cl.time);
        write_drift(&d);
    }

    #[no_mangle]
    pub unsafe extern "C" fn V_DriftPitch() {
        let mut d = read_drift();
        let mut pitch = cl.viewangles[PITCH];
        v_drift_pitch(
            &mut d,
            &mut pitch,
            noclip_anglehack != 0,
            cl.onground != 0,
            cls_demoplayback(),
            cl.cmd.forwardmove,
            cl_forwardspeed.value,
            host_frametime,
            v_centermove.value,
            v_centerspeed.value,
            cl.idealpitch,
            cl.time,
        );
        cl.viewangles[PITCH] = pitch;
        write_drift(&d);
    }

    // cls.demoplayback lives in client_static_t (owned by cl_main.rs). It is read
    // through the cls extern; pulled out so V_DriftPitch reads one bool.
    #[inline]
    unsafe fn cls_demoplayback() -> bool {
        extern "C" {
            static mut cls: crate::ffi::client_static_t;
        }
        cls.demoplayback != 0
    }

    /*
    ===============
    Gamma — BuildGammaTable / V_CheckGamma
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn BuildGammaTable(g: f32) {
        if g == 1.0 {
            for i in 0..256 {
                gammatable[i] = i as u8;
            }
            return;
        }
        for i in 0..256 {
            // inf = 255 * pow((i+0.5)/255.5, g) + 0.5  (double math, then trunc to int)
            let mut inf = (255.0 * pow((i as f64 + 0.5) / 255.5, g as f64) + 0.5) as i32;
            if inf < 0 {
                inf = 0;
            }
            if inf > 255 {
                inf = 255;
            }
            gammatable[i] = inf as u8;
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn V_CheckGamma() -> c_uint {
        static mut OLDGAMMAVALUE: f32 = 0.0;
        if v_gamma.value == OLDGAMMAVALUE {
            return 0;
        }
        OLDGAMMAVALUE = v_gamma.value;
        BuildGammaTable(v_gamma.value);
        vid.recalc_refdef = 1; // force a surface cache flush
        1
    }

    /*
    ===============
    V_ParseDamage
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_ParseDamage() {
        let armor = MSG_ReadByte();
        let blood = MSG_ReadByte();
        let mut from = [0.0f32; 3];
        for f in from.iter_mut() {
            *f = MSG_ReadCoord();
        }

        let mut count = blood as f32 * 0.5 + armor as f32 * 0.5;
        if count < 10.0 {
            count = 10.0;
        }

        cl.faceanimtime = (cl.time + 0.2) as f32; // sbar face into pain frame

        cl.cshifts[CSHIFT_DAMAGE].percent += (3.0 * count) as i32;
        if cl.cshifts[CSHIFT_DAMAGE].percent < 0 {
            cl.cshifts[CSHIFT_DAMAGE].percent = 0;
        }
        if cl.cshifts[CSHIFT_DAMAGE].percent > 150 {
            cl.cshifts[CSHIFT_DAMAGE].percent = 150;
        }

        if armor > blood {
            cl.cshifts[CSHIFT_DAMAGE].destcolor = [200, 100, 100];
        } else if armor != 0 {
            cl.cshifts[CSHIFT_DAMAGE].destcolor = [220, 50, 50];
        } else {
            cl.cshifts[CSHIFT_DAMAGE].destcolor = [255, 0, 0];
        }

        // calculate view angle kicks
        let ent = cl_entity(cl.viewentity);

        for i in 0..3 {
            from[i] -= (*ent).origin[i];
        }
        VectorNormalize(from.as_mut_ptr());

        AngleVectors(
            addr_of!((*ent).angles) as *const f32,
            addr_of_mut!(forward) as *mut _,
            addr_of_mut!(right) as *mut _,
            addr_of_mut!(up) as *mut _,
        );

        let side = dot(&from, &*addr_of!(right));
        v_dmg_roll = count * side * v_kickroll.value;

        let side = dot(&from, &*addr_of!(forward));
        v_dmg_pitch = count * side * v_kickpitch.value;

        v_dmg_time = v_kicktime.value;

        // Metal Quake: haptic feedback proportional to damage severity
        IN_PlayDamageHaptic(count);
    }

    #[inline]
    fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    /*
    ==================
    V_cshift_f
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_cshift_f() {
        cshift_empty.destcolor[0] = atoi(Cmd_Argv(1));
        cshift_empty.destcolor[1] = atoi(Cmd_Argv(2));
        cshift_empty.destcolor[2] = atoi(Cmd_Argv(3));
        cshift_empty.percent = atoi(Cmd_Argv(4));
    }

    /*
    ==================
    V_BonusFlash_f — server sends this when you run over an item
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_BonusFlash_f() {
        cl.cshifts[CSHIFT_BONUS].destcolor = [215, 186, 69];
        cl.cshifts[CSHIFT_BONUS].percent = 50;
    }

    /*
    =============
    V_SetContentsColor — underwater, lava, etc each has a color shift
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_SetContentsColor(contents: c_int) {
        // The defaults can be retuned at runtime (v_cshift / cshift_empty), so read
        // the live globals rather than the compile-time constants in the core.
        let cs = match contents {
            -1 | -2 => cshift_empty, // CONTENTS_EMPTY / CONTENTS_SOLID
            -5 => cshift_lava,       // CONTENTS_LAVA
            -4 => cshift_slime,      // CONTENTS_SLIME
            _ => cshift_water,
        };
        cl.cshifts[CSHIFT_CONTENTS] = cs;
        let _ = v_set_contents_color; // pure core retained for parity tests
    }

    /*
    =============
    V_CalcPowerupCshift
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_CalcPowerupCshift() {
        let mut cs = CShift {
            destcolor: cl.cshifts[CSHIFT_POWERUP].destcolor,
            percent: cl.cshifts[CSHIFT_POWERUP].percent,
        };
        v_calc_powerup_cshift(&mut cs, cl.items);
        cl.cshifts[CSHIFT_POWERUP].destcolor = cs.destcolor;
        cl.cshifts[CSHIFT_POWERUP].percent = cs.percent;
    }

    /*
    =============
    V_CalcBlend — composite the cshift layers into v_blend (GLQUAKE in the C, but
    kept here for completeness; produces the same rgba the GL path would).
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_CalcBlend() {
        let cshifts = [
            CShift {
                destcolor: cl.cshifts[0].destcolor,
                percent: cl.cshifts[0].percent,
            },
            CShift {
                destcolor: cl.cshifts[1].destcolor,
                percent: cl.cshifts[1].percent,
            },
            CShift {
                destcolor: cl.cshifts[2].destcolor,
                percent: cl.cshifts[2].percent,
            },
            CShift {
                destcolor: cl.cshifts[3].destcolor,
                percent: cl.cshifts[3].percent,
            },
        ];
        v_blend = v_calc_blend(&cshifts, gl_cshiftpercent.value);
    }

    /*
    =============
    V_UpdatePalette — !GLQUAKE (software) palette rebuild.
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_UpdatePalette() {
        V_CalcPowerupCshift();

        let mut new = false;
        for i in 0..NUM_CSHIFTS {
            if cl.cshifts[i].percent != cl.prev_cshifts[i].percent {
                new = true;
                cl.prev_cshifts[i].percent = cl.cshifts[i].percent;
            }
            for j in 0..3 {
                if cl.cshifts[i].destcolor[j] != cl.prev_cshifts[i].destcolor[j] {
                    new = true;
                    cl.prev_cshifts[i].destcolor[j] = cl.cshifts[i].destcolor[j];
                }
            }
        }

        // drop the damage value
        cl.cshifts[CSHIFT_DAMAGE].percent -= (host_frametime * 150.0) as i32;
        if cl.cshifts[CSHIFT_DAMAGE].percent <= 0 {
            cl.cshifts[CSHIFT_DAMAGE].percent = 0;
        }

        // drop the bonus value
        cl.cshifts[CSHIFT_BONUS].percent -= (host_frametime * 100.0) as i32;
        if cl.cshifts[CSHIFT_BONUS].percent <= 0 {
            cl.cshifts[CSHIFT_BONUS].percent = 0;
        }

        let force = V_CheckGamma();
        if !new && force == 0 {
            return;
        }

        let mut pal = [0u8; 768];
        let mut basepal = host_basepal;
        let mut np = 0usize;

        for _ in 0..256 {
            let mut r = *basepal.add(0) as i32;
            let mut g = *basepal.add(1) as i32;
            let mut b = *basepal.add(2) as i32;
            basepal = basepal.add(3);

            for j in 0..NUM_CSHIFTS {
                let cs = &cl.cshifts[j];
                r += (cs.percent * (cs.destcolor[0] - r)) >> 8;
                g += (cs.percent * (cs.destcolor[1] - g)) >> 8;
                b += (cs.percent * (cs.destcolor[2] - b)) >> 8;
            }

            // D-VIEW-1: the cshift percent is attacker-influenced (a hostile
            // server can spam "bf" via stufftext; damage flashes stack too),
            // so r/g/b can leave [0,255] — the C read the 1024-byte
            // gammatable out of bounds (UB); clamp instead. For percent in
            // [0,255] the blend math already stays in range, so legit output
            // is unchanged.
            pal[np] = gammatable[r.clamp(0, 255) as usize];
            pal[np + 1] = gammatable[g.clamp(0, 255) as usize];
            pal[np + 2] = gammatable[b.clamp(0, 255) as usize];
            np += 3;
        }

        VID_ShiftPalette(pal.as_mut_ptr());
    }

    /*
    ============================================================================
                            VIEW RENDERING
    ============================================================================
    */

    fn angledelta(a: f32) -> f32 {
        let mut a = crate::math::anglemod(a);
        if a > 180.0 {
            a -= 360.0;
        }
        a
    }

    /*
    ==================
    CalcGunAngle
    ==================
    */
    unsafe fn CalcGunAngle() {
        static mut OLDYAW: f32 = 0.0;
        static mut OLDPITCH: f32 = 0.0;

        let mut yaw = r_refdef.viewangles[YAW];
        let mut pitch = -r_refdef.viewangles[PITCH];

        yaw = angledelta(yaw - r_refdef.viewangles[YAW]) * 0.4;
        if yaw > 10.0 {
            yaw = 10.0;
        }
        if yaw < -10.0 {
            yaw = -10.0;
        }
        pitch = angledelta(-pitch - r_refdef.viewangles[PITCH]) * 0.4;
        if pitch > 10.0 {
            pitch = 10.0;
        }
        if pitch < -10.0 {
            pitch = -10.0;
        }
        let move_ = (host_frametime * 20.0) as f32;
        if yaw > OLDYAW {
            if OLDYAW + move_ < yaw {
                yaw = OLDYAW + move_;
            }
        } else if OLDYAW - move_ > yaw {
            yaw = OLDYAW - move_;
        }

        if pitch > OLDPITCH {
            if OLDPITCH + move_ < pitch {
                pitch = OLDPITCH + move_;
            }
        } else if OLDPITCH - move_ > pitch {
            pitch = OLDPITCH - move_;
        }

        OLDYAW = yaw;
        OLDPITCH = pitch;

        cl.viewent.angles[YAW] = r_refdef.viewangles[YAW] + yaw;
        cl.viewent.angles[PITCH] = -(r_refdef.viewangles[PITCH] + pitch);

        cl.viewent.angles[ROLL] = (cl.viewent.angles[ROLL] as f64
            - v_idlescale.value as f64
                * (cl.time * v_iroll_cycle.value as f64).sin()
                * v_iroll_level.value as f64) as f32;
        cl.viewent.angles[PITCH] = (cl.viewent.angles[PITCH] as f64
            - v_idlescale.value as f64
                * (cl.time * v_ipitch_cycle.value as f64).sin()
                * v_ipitch_level.value as f64) as f32;
        cl.viewent.angles[YAW] = (cl.viewent.angles[YAW] as f64
            - v_idlescale.value as f64
                * (cl.time * v_iyaw_cycle.value as f64).sin()
                * v_iyaw_level.value as f64) as f32;
    }

    /*
    ==============
    V_BoundOffsets
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_BoundOffsets() {
        let ent = cl_entity(cl.viewentity);
        let mut vo = r_refdef.vieworg;
        v_bound_offsets(&mut vo, &(*ent).origin);
        r_refdef.vieworg = vo;
    }

    /*
    ==============
    V_AddIdle — idle swaying
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_AddIdle() {
        let mut va = r_refdef.viewangles;
        v_add_idle(
            &mut va,
            cl.time,
            v_idlescale.value,
            v_iroll_cycle.value,
            v_iroll_level.value,
            v_ipitch_cycle.value,
            v_ipitch_level.value,
            v_iyaw_cycle.value,
            v_iyaw_level.value,
        );
        r_refdef.viewangles = va;
    }

    /*
    ==============
    V_CalcViewRoll — roll is induced by movement and damage
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_CalcViewRoll() {
        let ent = cl_entity(cl.viewentity);
        let mut va = r_refdef.viewangles;
        v_calc_view_roll(
            &mut va,
            &(*ent).angles,
            &*addr_of!(cl.velocity),
            cl_rollangle.value,
            cl_rollspeed.value,
            &mut *addr_of_mut!(v_dmg_time),
            v_kicktime.value,
            v_dmg_roll,
            v_dmg_pitch,
            host_frametime,
            cl.stats[STAT_HEALTH],
        );
        r_refdef.viewangles = va;
        // v_calc_roll's AngleVectors side effect on the file-global forward/right/up
        // (V_RenderView's lcd path reads `right`).
        AngleVectors(
            addr_of!((*ent).angles) as *const f32,
            addr_of_mut!(forward) as *mut f32,
            addr_of_mut!(right) as *mut f32,
            addr_of_mut!(up) as *mut f32,
        );
    }

    /*
    ==================
    V_CalcIntermissionRefdef
    ==================
    */
    unsafe fn V_CalcIntermissionRefdef() {
        let ent = cl_entity(cl.viewentity); // player model (visible out of body)
        let view = addr_of_mut!(cl.viewent); // weapon model (visible inside body)

        r_refdef.vieworg = (*ent).origin;
        r_refdef.viewangles = (*ent).angles;
        (*view).model = core::ptr::null_mut();

        // always idle in intermission
        let old = v_idlescale.value;
        v_idlescale.value = 1.0;
        V_AddIdle();
        v_idlescale.value = old;
    }

    /*
    ==================
    V_CalcRefdef
    ==================
    */
    unsafe fn V_CalcRefdef() {
        static mut OLDZ: f32 = 0.0;

        V_DriftPitch();

        let ent = cl_entity(cl.viewentity); // player model
        let view = addr_of_mut!(cl.viewent); // weapon model

        // transform the view offset by the model's matrix; the model faces the view dir
        (*ent).angles[YAW] = cl.viewangles[YAW];
        (*ent).angles[PITCH] = -cl.viewangles[PITCH];

        let bob = V_CalcBob();

        // refresh position
        r_refdef.vieworg = (*ent).origin;
        r_refdef.vieworg[2] += cl.viewheight + bob;

        // never let it sit exactly on a node line (the protocol is only 1/16
        // pixel-accurate, so nudge 1/32 each axis)
        r_refdef.vieworg[0] += 1.0 / 32.0;
        r_refdef.vieworg[1] += 1.0 / 32.0;
        r_refdef.vieworg[2] += 1.0 / 32.0;

        r_refdef.viewangles = cl.viewangles;
        V_CalcViewRoll();
        V_AddIdle();

        // offsets
        let mut angles = [0.0f32; 3];
        angles[PITCH] = -(*ent).angles[PITCH]; // entity pitches are actually backward
        angles[YAW] = (*ent).angles[YAW];
        angles[ROLL] = (*ent).angles[ROLL];

        let mut fwd = [0.0f32; 3];
        let mut rgt = [0.0f32; 3];
        let mut upv = [0.0f32; 3];
        AngleVectors(
            angles.as_ptr(),
            fwd.as_mut_ptr(),
            rgt.as_mut_ptr(),
            upv.as_mut_ptr(),
        );

        for i in 0..3 {
            r_refdef.vieworg[i] +=
                scr_ofsx.value * fwd[i] + scr_ofsy.value * rgt[i] + scr_ofsz.value * upv[i];
        }

        V_BoundOffsets();

        // set up gun position
        (*view).angles = cl.viewangles;

        CalcGunAngle();

        (*view).origin = (*ent).origin;
        (*view).origin[2] += cl.viewheight;

        for i in 0..3 {
            (*view).origin[i] += fwd[i] * bob * 0.4;
        }
        (*view).origin[2] += bob;

        // fudge position to keep weapon visibility roughly equal across FOV
        if scr_viewsize.value == 110.0 {
            (*view).origin[2] += 1.0;
        } else if scr_viewsize.value == 100.0 {
            (*view).origin[2] += 2.0;
        } else if scr_viewsize.value == 90.0 {
            (*view).origin[2] += 1.0;
        } else if scr_viewsize.value == 80.0 {
            (*view).origin[2] += 0.5;
        }

        // STAT_WEAPON is a raw server-sent stat (svc_updatestat / the -1
        // badread sentinel): C read adjacent memory benignly on an
        // out-of-range value; don't abort — a null viewmodel just doesn't
        // draw this frame.
        const MAX_MODELS: usize = 256;
        let widx = cl.stats[STAT_WEAPON] as usize;
        (*view).model = if widx < MAX_MODELS {
            cl.model_precache[widx]
        } else {
            core::ptr::null_mut()
        };
        (*view).frame = cl.stats[STAT_WEAPONFRAME];
        (*view).colormap = vid.colormap;

        // set up the refresh position
        for i in 0..3 {
            r_refdef.viewangles[i] += cl.punchangle[i];
        }

        // smooth out stair step ups
        if cl.onground != 0 && (*ent).origin[2] - OLDZ > 0.0 {
            let mut steptime = (cl.time - cl.oldtime) as f32;
            // Demo playback / server pauses legitimately roll cl.time backwards, so
            // a negative steptime is not an error — just no ground tracking this
            // frame. Clamp to keep the view stable (the old I_Error killed the
            // process on any demo rewind).
            if steptime < 0.0 {
                steptime = 0.0;
            }

            OLDZ += steptime * 80.0;
            if OLDZ > (*ent).origin[2] {
                OLDZ = (*ent).origin[2];
            }
            if (*ent).origin[2] - OLDZ > 12.0 {
                OLDZ = (*ent).origin[2] - 12.0;
            }
            r_refdef.vieworg[2] += OLDZ - (*ent).origin[2];
            (*view).origin[2] += OLDZ - (*ent).origin[2];
        } else {
            OLDZ = (*ent).origin[2];
        }

        if chase_active.value != 0.0 {
            Chase_Update();
        }
    }

    /*
    ==================
    V_RenderView

    The player's clipping box goes from (-16 -16 -24) to (16 16 32) from the
    entity origin, so any view position inside that will be valid.
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_RenderView() {
        if con_forcedup != 0 {
            return;
        }

        // don't allow cheats in multiplayer
        if cl.maxclients > 1 {
            Cvar_Set(c"scr_ofsx".as_ptr(), c"0".as_ptr());
            Cvar_Set(c"scr_ofsy".as_ptr(), c"0".as_ptr());
            Cvar_Set(c"scr_ofsz".as_ptr(), c"0".as_ptr());
        }

        if cl.intermission != 0 {
            // intermission / finale rendering
            V_CalcIntermissionRefdef();
        } else if cl.paused == 0 {
            V_CalcRefdef();
        }

        R_PushDlights();

        if lcd_x.value != 0.0 {
            // render two interleaved views
            vid.rowbytes <<= 1;
            vid.aspect *= 0.5;

            r_refdef.viewangles[YAW] -= lcd_yaw.value;
            for i in 0..3 {
                r_refdef.vieworg[i] -= right[i] * lcd_x.value;
            }
            R_RenderView();

            vid.buffer = vid.buffer.add((vid.rowbytes >> 1) as usize);

            R_PushDlights();

            r_refdef.viewangles[YAW] += lcd_yaw.value * 2.0;
            for i in 0..3 {
                r_refdef.vieworg[i] += 2.0 * right[i] * lcd_x.value;
            }
            R_RenderView();

            vid.buffer = vid.buffer.sub((vid.rowbytes >> 1) as usize);

            r_refdef.vrect.height <<= 1;

            vid.rowbytes >>= 1;
            vid.aspect *= 2.0;
        } else {
            R_RenderView();
        }

        // !GLQUAKE: software crosshair
        if crosshair.value != 0.0 {
            Draw_Character(
                scr_vrect.x + scr_vrect.width / 2 + cl_crossx.value as c_int,
                scr_vrect.y + scr_vrect.height / 2 + cl_crossy.value as c_int,
                b'+' as c_int,
            );
        }
    }

    /*
    =============
    V_Init
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn V_Init() {
        Cmd_AddCommand(c"v_cshift".as_ptr(), Some(V_cshift_f));
        Cmd_AddCommand(c"bf".as_ptr(), Some(V_BonusFlash_f));
        Cmd_AddCommand(c"centerview".as_ptr(), Some(V_StartPitchDrift));

        Cvar_RegisterVariable(addr_of_mut!(lcd_x));
        Cvar_RegisterVariable(addr_of_mut!(lcd_yaw));

        Cvar_RegisterVariable(addr_of_mut!(v_centermove));
        Cvar_RegisterVariable(addr_of_mut!(v_centerspeed));

        Cvar_RegisterVariable(addr_of_mut!(v_iyaw_cycle));
        Cvar_RegisterVariable(addr_of_mut!(v_iroll_cycle));
        Cvar_RegisterVariable(addr_of_mut!(v_ipitch_cycle));
        Cvar_RegisterVariable(addr_of_mut!(v_iyaw_level));
        Cvar_RegisterVariable(addr_of_mut!(v_iroll_level));
        Cvar_RegisterVariable(addr_of_mut!(v_ipitch_level));

        Cvar_RegisterVariable(addr_of_mut!(v_idlescale));
        Cvar_RegisterVariable(addr_of_mut!(crosshair));
        Cvar_RegisterVariable(addr_of_mut!(cl_crossx));
        Cvar_RegisterVariable(addr_of_mut!(cl_crossy));
        Cvar_RegisterVariable(addr_of_mut!(gl_cshiftpercent));

        Cvar_RegisterVariable(addr_of_mut!(scr_ofsx));
        Cvar_RegisterVariable(addr_of_mut!(scr_ofsy));
        Cvar_RegisterVariable(addr_of_mut!(scr_ofsz));
        Cvar_RegisterVariable(addr_of_mut!(cl_rollspeed));
        Cvar_RegisterVariable(addr_of_mut!(cl_rollangle));
        Cvar_RegisterVariable(addr_of_mut!(cl_bob));
        Cvar_RegisterVariable(addr_of_mut!(cl_bobcycle));
        Cvar_RegisterVariable(addr_of_mut!(cl_bobup));

        Cvar_RegisterVariable(addr_of_mut!(v_kicktime));
        Cvar_RegisterVariable(addr_of_mut!(v_kickroll));
        Cvar_RegisterVariable(addr_of_mut!(v_kickpitch));

        BuildGammaTable(1.0); // no gamma yet
        Cvar_RegisterVariable(addr_of_mut!(v_gamma));
    }
}
