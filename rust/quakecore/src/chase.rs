//! Port of chase.c (Phase 5-adjacent) — the chase (3rd-person) camera. Small and
//! isolated: it traces a line through the world hull (the now-Rust
//! SV_RecursiveHullCheck) and positions the view. Engine-gated; the renderer
//! reads chase_active; validated at runtime.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_state_t, hull_t, refdef_t, trace_t};
use core::ffi::{c_char, c_int, c_uint};

const M_PI: f64 = 3.14159265358979323846;
const PITCH: usize = 0;

#[repr(C)]
struct CvarT {
    name: *const c_char,
    string: *const c_char,
    archive: c_uint,
    server: c_uint,
    value: f32,
    next: *mut CvarT,
}
unsafe impl Sync for CvarT {}
macro_rules! cvar {
    ($n:ident, $cn:literal, $s:literal) => {
        #[no_mangle]
        static mut $n: CvarT = CvarT {
            name: $cn.as_ptr(),
            string: $s.as_ptr(),
            archive: 0,
            server: 0,
            value: 0.0,
            next: core::ptr::null_mut(),
        };
    };
}
cvar!(chase_back, c"chase_back", c"100");
cvar!(chase_up, c"chase_up", c"16");
cvar!(chase_right, c"chase_right", c"0");
cvar!(chase_active, c"chase_active", c"0");

extern "C" {
    static mut cl: client_state_t;
    static mut r_refdef: refdef_t;
    fn Cvar_RegisterVariable(v: *mut CvarT);
    fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
    fn SV_RecursiveHullCheck(
        hull: *mut hull_t,
        num: c_int,
        p1f: f32,
        p2f: f32,
        p1: *mut f32,
        p2: *mut f32,
        trace: *mut trace_t,
    ) -> c_int;
    fn atan(x: f64) -> f64;
}

#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[no_mangle]
pub unsafe extern "C" fn Chase_Init() {
    Cvar_RegisterVariable(core::ptr::addr_of_mut!(chase_back));
    Cvar_RegisterVariable(core::ptr::addr_of_mut!(chase_up));
    Cvar_RegisterVariable(core::ptr::addr_of_mut!(chase_right));
    Cvar_RegisterVariable(core::ptr::addr_of_mut!(chase_active));
}

#[no_mangle]
pub unsafe extern "C" fn Chase_Reset() {
    // for respawning and teleporting (no-op in the C source too)
}

unsafe fn trace_line(start: *mut f32, end: *mut f32, impact: *mut f32) {
    let mut trace: trace_t = core::mem::zeroed();
    SV_RecursiveHullCheck(
        (*cl.worldmodel).hulls.as_mut_ptr(),
        0,
        0.0,
        1.0,
        start,
        end,
        &mut trace,
    );
    for i in 0..3 {
        *impact.add(i) = trace.endpos[i];
    }
}

#[no_mangle]
pub unsafe extern "C" fn Chase_Update() {
    let mut forward = [0f32; 3];
    let mut up = [0f32; 3];
    let mut right = [0f32; 3];

    AngleVectors(
        core::ptr::addr_of!(cl.viewangles) as *const f32,
        forward.as_mut_ptr(),
        right.as_mut_ptr(),
        up.as_mut_ptr(),
    );

    let vo = r_refdef.vieworg;
    let mut chase_dest = [0f32; 3];
    for i in 0..3 {
        chase_dest[i] = vo[i] - forward[i] * chase_back.value - right[i] * chase_right.value;
    }
    chase_dest[2] = vo[2] + chase_up.value;

    // find the spot the player is looking at
    let mut dest = [0f32; 3];
    for i in 0..3 {
        dest[i] = vo[i] + 4096.0 * forward[i];
    }
    let mut stop = [0f32; 3];
    trace_line(
        core::ptr::addr_of_mut!(r_refdef.vieworg) as *mut f32,
        dest.as_mut_ptr(),
        stop.as_mut_ptr(),
    );

    // pitch to look at the same spot from the camera
    for i in 0..3 {
        stop[i] -= vo[i];
    }
    let mut dist = dot(&stop, &forward);
    if dist < 1.0 {
        dist = 1.0;
    }
    r_refdef.viewangles[PITCH] = (-atan((stop[2] / dist) as f64) / M_PI * 180.0) as f32;

    r_refdef.vieworg = chase_dest;
}
