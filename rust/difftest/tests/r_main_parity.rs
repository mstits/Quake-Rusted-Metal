//! Differential parity for the r_main.c pure cores: the frozen C reference
//! (cref/r_main_ref.c) vs quakecore::r_main — R_SetVrect (refresh-rect
//! sizing), R_ViewChanged's projection/scale/screen-edge computation, and the
//! R_InitTextures checkerboard. The last front-end slice's mechanical net;
//! the frame-orchestration glue on top is gated by build + verify-sim +
//! r_capframe.

use quakecore::ffi::{refdef_t, vrect_t};
use quakecore::r_main;
use std::ffi::c_int;

extern "C" {
    fn Ref_R_SetVrect(
        pvrectin: *mut vrect_t,
        pvrect: *mut vrect_t,
        lineadj: c_int,
        viewsize: f32,
        intermission: c_int,
        lcd_x_on: c_int,
    );
    fn Ref_R_ViewChanged(
        rd: *mut refdef_t,
        pvrect: *mut vrect_t,
        lineadj: c_int,
        aspect: f32,
        viewsize: f32,
        intermission: c_int,
        lcd_x_on: c_int,
        fov: f32,
        aliastransbase: f32,
        aliastransadj: f32,
        out: *mut f32,
    );
    fn Ref_R_InitTextures(dest: *mut u8);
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
    fn f01(&mut self) -> f32 {
        (self.u32() as f64 / u32::MAX as f64) as f32
    }
}

fn rect_eq(a: &vrect_t, b: &vrect_t, ctx: &str) {
    assert_eq!(a.x, b.x, "{ctx}: x");
    assert_eq!(a.y, b.y, "{ctx}: y");
    assert_eq!(a.width, b.width, "{ctx}: width");
    assert_eq!(a.height, b.height, "{ctx}: height");
}

#[test]
fn set_vrect_parity() {
    let mut rng = Rng::new(0x5E7);
    for round in 0..200_000 {
        let mut vin: vrect_t = unsafe { std::mem::zeroed() };
        vin.width = 64 + (rng.u32() % 8192) as c_int;
        vin.height = 64 + (rng.u32() % 8192) as c_int;
        let lineadj = (rng.u32() % 120) as c_int;
        let viewsize = rng.f01() * 130.0;
        let intermission = rng.u32() % 4 == 0;
        let lcd = rng.u32() % 8 == 0;

        let mut out_c: vrect_t = unsafe { std::mem::zeroed() };
        let mut out_r: vrect_t = unsafe { std::mem::zeroed() };
        unsafe {
            Ref_R_SetVrect(&mut vin, &mut out_c, lineadj, viewsize, intermission as c_int, lcd as c_int);
            r_main::set_vrect(&vin, &mut out_r, lineadj, viewsize, intermission, lcd);
        }
        rect_eq(&out_c, &out_r, &format!("round {round}"));
    }
    eprintln!("set_vrect_parity: 200000 rects bit-exact");
}

#[test]
fn view_changed_parity() {
    let mut rng = Rng::new(0x71EC);
    for round in 0..100_000 {
        let mut rd: refdef_t = unsafe { std::mem::zeroed() };
        rd.fov_x = 1.0 + rng.f01() * 178.0;
        rd.xOrigin = 0.05 + rng.f01() * 0.9;
        rd.yOrigin = 0.05 + rng.f01() * 0.9;

        let mut vin: vrect_t = unsafe { std::mem::zeroed() };
        vin.width = 96 + (rng.u32() % 8192) as c_int;
        vin.height = 96 + (rng.u32() % 8192) as c_int;
        let lineadj = (rng.u32() % 120) as c_int;
        let aspect = 0.5 + rng.f01() * 2.0;
        let viewsize = rng.f01() * 130.0;
        let intermission = rng.u32() % 4 == 0;
        let lcd = rng.u32() % 8 == 0;
        let fov = 10.0 + rng.f01() * 160.0;
        let tbase = rng.f01() * 400.0;
        let tadj = rng.f01() * 200.0;

        let mut rd_c = rd;
        let mut rd_r = rd;
        let mut out_c = [0f32; r_main::VIEW_CHANGED_OUT];
        let mut out_r = [0f32; r_main::VIEW_CHANGED_OUT];
        unsafe {
            Ref_R_ViewChanged(
                &mut rd_c, &mut vin, lineadj, aspect, viewsize, intermission as c_int,
                lcd as c_int, fov, tbase, tadj, out_c.as_mut_ptr(),
            );
            r_main::view_changed_core(
                &mut rd_r, &vin, lineadj, aspect, viewsize, intermission, lcd, fov,
                tbase, tadj, out_r.as_mut_ptr(),
            );
        }
        // the refdef is plain-old-data (ints + floats, no pointers): compare
        // the whole struct bytewise so every fvrect*/alias field is covered
        let bc: &[u8] = unsafe {
            std::slice::from_raw_parts(&rd_c as *const _ as *const u8, std::mem::size_of::<refdef_t>())
        };
        let br: &[u8] = unsafe {
            std::slice::from_raw_parts(&rd_r as *const _ as *const u8, std::mem::size_of::<refdef_t>())
        };
        assert_eq!(bc, br, "round {round}: refdef bytes");
        for i in 0..r_main::VIEW_CHANGED_OUT {
            assert_eq!(
                out_c[i].to_bits(),
                out_r[i].to_bits(),
                "round {round}: out[{i}]"
            );
        }
    }
    eprintln!("view_changed_parity: 100000 view changes bit-exact");
}

#[test]
fn init_textures_parity() {
    let mut buf_c = vec![0u8; r_main::NOTEXTURE_SIZE];
    let mut buf_r = vec![0u8; r_main::NOTEXTURE_SIZE];
    unsafe {
        Ref_R_InitTextures(buf_c.as_mut_ptr());
        r_main::init_textures_core(buf_r.as_mut_ptr());
    }
    assert_eq!(buf_c, buf_r, "checkerboard texture bytes");
    eprintln!("init_textures_parity: {} bytes bit-exact", r_main::NOTEXTURE_SIZE);
}
