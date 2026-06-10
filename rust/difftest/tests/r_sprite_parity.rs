//! Differential parity for the r_sprite.c cores: the frozen C reference
//! (cref/r_sprite_ref.c) vs quakecore::r_sprite, over synthetic sprite models
//! (random single/group framedesc mixes with fuzzed interval tables) and
//! fuzzed view states. Covered: R_GetSpriteframe (frame/group selection by
//! time), the R_DrawSprite orientation block (all 5 sprite types incl. the
//! cos-1-degree degenerate skips), R_RotateSprite (beamlength shift), and
//! R_SetupAndDrawSprite's backface cull + worldspace corner build — the quad
//! handed to the Metal sprite pass.

use quakecore::ffi::{
    msprite_t, mspriteframe_t, mspriteframedesc_t, mspritegroup_t, spriteframetype_t_SPR_GROUP,
    spriteframetype_t_SPR_SINGLE,
};
use quakecore::r_sprite::{self, SpriteAxes};
use std::ffi::c_int;
use std::mem::size_of;

extern "C" {
    fn Ref_R_GetSpriteframe(
        psprite: *const msprite_t,
        frame: c_int,
        cltime: f64,
        syncbase: f32,
    ) -> *mut mspriteframe_t;
    fn Ref_R_SpriteAxes(
        stype: c_int,
        ent_angles: *const f32,
        modelorg: *const f32,
        vpn: *const f32,
        vright: *const f32,
        vup: *const f32,
        out_vup: *mut f32,
        out_vright: *mut f32,
        out_vpn: *mut f32,
    ) -> c_int;
    fn Ref_R_RotateSprite(
        beamlength: f32,
        desc_vpn: *const f32,
        r_entorigin: *mut f32,
        modelorg: *mut f32,
    );
    fn Ref_R_SetupSpriteQuad(
        desc_vup: *const f32,
        desc_vright: *const f32,
        desc_vpn: *const f32,
        f_up: f32,
        f_down: f32,
        f_left: f32,
        f_right: f32,
        r_entorigin: *const f32,
        modelorg: *const f32,
        corner: *mut [f32; 3],
    ) -> c_int;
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

fn bits(v: &[f32; 3]) -> [u32; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

// ---------------------------------------------------------------------------
// R_GetSpriteframe over synthetic msprite_t / mspritegroup_t structures
// ---------------------------------------------------------------------------

/// A synthetic loaded sprite model: an msprite_t with its flexible framedesc
/// tail, each desc either a single frame or a group with a positive interval
/// table — the exact in-memory shape Mod_LoadSpriteModel builds.
struct SynthSprite {
    sprite: Vec<u64>, // msprite_t + extra framedescs (u64 for 8-byte alignment)
    numframes: c_int,
    _groups: Vec<Vec<u64>>, // mspritegroup_t + extra frame pointers
    _intervals: Vec<Vec<f32>>,
    _frames: Vec<Box<mspriteframe_t>>,
}

fn alloc_aligned(bytes: usize) -> Vec<u64> {
    vec![0u64; bytes.div_ceil(8)]
}

fn build_sprite(rng: &mut Rng) -> SynthSprite {
    let numframes = 1 + (rng.u32() % 6) as c_int;
    let mut frames: Vec<Box<mspriteframe_t>> = Vec::new();
    let mut groups: Vec<Vec<u64>> = Vec::new();
    let mut intervals_store: Vec<Vec<f32>> = Vec::new();

    let bytes =
        size_of::<msprite_t>() + (numframes as usize - 1) * size_of::<mspriteframedesc_t>();
    let mut sprite = alloc_aligned(bytes);
    let ps = sprite.as_mut_ptr() as *mut msprite_t;

    unsafe {
        (*ps).numframes = numframes;
        let descs = core::ptr::addr_of_mut!((*ps).frames) as *mut mspriteframedesc_t;
        for f in 0..numframes as usize {
            if rng.u32() % 2 == 0 {
                // SPR_SINGLE
                let mut fr: Box<mspriteframe_t> = Box::new(std::mem::zeroed());
                (*descs.add(f)).type_ = spriteframetype_t_SPR_SINGLE;
                (*descs.add(f)).frameptr = &mut *fr as *mut mspriteframe_t;
                frames.push(fr);
            } else {
                // SPR_GROUP
                let gn = 1 + (rng.u32() % 5) as usize;
                let gbytes =
                    size_of::<mspritegroup_t>() + (gn - 1) * size_of::<*mut mspriteframe_t>();
                let mut g = alloc_aligned(gbytes);
                let pg = g.as_mut_ptr() as *mut mspritegroup_t;
                (*pg).numframes = gn as c_int;

                // Mod_LoadSpriteGroup only guarantees the intervals are
                // positive — build ascending tables (the real shape from
                // authored .spr files), occasionally shuffled
                let mut iv: Vec<f32> = Vec::with_capacity(gn);
                let mut acc = 0.0f32;
                for _ in 0..gn {
                    acc += 0.01 + (rng.u32() % 2000) as f32 / 100.0;
                    iv.push(acc);
                }
                if gn > 1 && rng.u32() % 4 == 0 {
                    let a = (rng.u32() as usize) % gn;
                    let b = (rng.u32() as usize) % gn;
                    iv.swap(a, b);
                }
                (*pg).intervals = iv.as_mut_ptr();
                intervals_store.push(iv);

                let gframes = core::ptr::addr_of_mut!((*pg).frames) as *mut *mut mspriteframe_t;
                for gi in 0..gn {
                    let mut fr: Box<mspriteframe_t> = Box::new(std::mem::zeroed());
                    *gframes.add(gi) = &mut *fr;
                    frames.push(fr);
                }

                (*descs.add(f)).type_ = spriteframetype_t_SPR_GROUP;
                (*descs.add(f)).frameptr = pg as *mut mspriteframe_t;
                groups.push(g);
            }
        }
    }

    SynthSprite {
        sprite,
        numframes,
        _groups: groups,
        _intervals: intervals_store,
        _frames: frames,
    }
}

#[test]
fn get_spriteframe_parity() {
    let mut rng = Rng::new(0x5912_7E57);
    let mut total = 0u64;
    for _ in 0..20_000 {
        let s = build_sprite(&mut rng);
        let ps = s.sprite.as_ptr() as *const msprite_t;
        for _ in 0..10 {
            // frames straddle the valid range to exercise the clamp-to-0 path
            let frame = (rng.u32() % (s.numframes as u32 + 4)) as c_int - 2;
            // cl.time is non-negative for the life of a connection
            let cltime = (rng.u32() as f64 / u32::MAX as f64) * 1.0e5;
            let syncbase = (rng.u32() % 1000) as f32 / 100.0;
            unsafe {
                let c = Ref_R_GetSpriteframe(ps, frame, cltime, syncbase);
                let r = r_sprite::get_spriteframe(ps, frame, cltime, syncbase);
                assert_eq!(c, r, "frame {frame} cltime {cltime} syncbase {syncbase}");
            }
            total += 1;
        }
    }
    eprintln!("get_spriteframe_parity: {total} lookups pointer-identical");
}

// ---------------------------------------------------------------------------
// The 5-type orientation block over fuzzed angles / view axes
// ---------------------------------------------------------------------------

/// A realistic view basis: AngleVectors over random view angles gives an
/// orthonormal forward/right/up triple — identical input bits to both sides.
fn view_axes(rng: &mut Rng) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let angles = [rng.frange(180.0), rng.frange(180.0), rng.frange(180.0)];
    let mut f = [0.0f32; 3];
    let mut r = [0.0f32; 3];
    let mut u = [0.0f32; 3];
    quakecore::math::AngleVectors(&angles, &mut f, &mut r, &mut u);
    (f, r, u)
}

#[test]
fn sprite_axes_parity() {
    let mut rng = Rng::new(0xA0E5);
    let mut skips = 0u64;
    for round in 0..200_000u64 {
        // valid types mostly; occasionally garbage for the bad-type status
        let stype = if rng.u32() % 32 == 0 {
            (rng.u32() % 64) as c_int - 8
        } else {
            (rng.u32() % 5) as c_int
        };
        let ent_angles = [rng.frange(1080.0), rng.frange(1080.0), rng.frange(1080.0)];
        let (mut vpn, vright, vup) = view_axes(&mut rng);
        let mut modelorg = [rng.frange(2000.0), rng.frange(2000.0), rng.frange(2000.0)];

        // bias some rounds toward the cos(1 degree) degenerate guards
        match rng.u32() % 8 {
            0 => {
                // view nearly straight up/down (SPR_VP_PARALLEL_UPRIGHT skip)
                vpn = [
                    rng.frange(0.02),
                    rng.frange(0.02),
                    (0.9996 + (rng.u32() % 1000) as f32 * 1.0e-6)
                        * if rng.u32() % 2 == 0 { 1.0 } else { -1.0 },
                ];
            }
            1 => {
                // entity nearly straight above/below (SPR_FACING_UPRIGHT skip)
                modelorg = [
                    rng.frange(0.5),
                    rng.frange(0.5),
                    rng.frange(500.0) + 500.0_f32.copysign(rng.frange(1.0)),
                ];
            }
            _ => {}
        }

        let mut c_vup = [0.0f32; 3];
        let mut c_vright = [0.0f32; 3];
        let mut c_vpn = [0.0f32; 3];
        let status = unsafe {
            Ref_R_SpriteAxes(
                stype,
                ent_angles.as_ptr(),
                modelorg.as_ptr(),
                vpn.as_ptr(),
                vright.as_ptr(),
                vup.as_ptr(),
                c_vup.as_mut_ptr(),
                c_vright.as_mut_ptr(),
                c_vpn.as_mut_ptr(),
            )
        };

        match r_sprite::sprite_axes(stype, &ent_angles, &modelorg, &vpn, &vright, &vup) {
            SpriteAxes::Draw(r_vup, r_vright, r_vpn) => {
                assert_eq!(status, 1, "round {round} type {stype}: C skipped, Rust drew");
                assert_eq!(bits(&c_vup), bits(&r_vup), "round {round} type {stype} vup");
                assert_eq!(
                    bits(&c_vright),
                    bits(&r_vright),
                    "round {round} type {stype} vright"
                );
                assert_eq!(bits(&c_vpn), bits(&r_vpn), "round {round} type {stype} vpn");
            }
            SpriteAxes::Skip => {
                assert_eq!(status, 0, "round {round} type {stype}: C drew, Rust skipped");
                skips += 1;
            }
            SpriteAxes::BadType => {
                assert_eq!(status, -1, "round {round} type {stype}: bad-type disagreement");
            }
        }
    }
    eprintln!("sprite_axes_parity: 200000 orientations bit-exact ({skips} degenerate skips)");
}

// ---------------------------------------------------------------------------
// R_RotateSprite + the cull/corner staging core
// ---------------------------------------------------------------------------

#[test]
fn rotate_sprite_parity() {
    let mut rng = Rng::new(0xB0BE);
    for round in 0..100_000u64 {
        // beamlength == 0.0 (the common case: only beam sprites set it) and
        // arbitrary values both ways
        let beamlength = if rng.u32() % 2 == 0 { 0.0 } else { rng.frange(200.0) };
        let (vpn, _, _) = view_axes(&mut rng);
        let ent = [rng.frange(2000.0), rng.frange(2000.0), rng.frange(2000.0)];
        let org = [rng.frange(2000.0), rng.frange(2000.0), rng.frange(2000.0)];

        let mut c_ent = ent;
        let mut c_org = org;
        unsafe {
            Ref_R_RotateSprite(beamlength, vpn.as_ptr(), c_ent.as_mut_ptr(), c_org.as_mut_ptr());
        }

        let mut r_ent = ent;
        let mut r_org = org;
        r_sprite::rotate_sprite(beamlength, &vpn, &mut r_ent, &mut r_org);

        assert_eq!(bits(&c_ent), bits(&r_ent), "round {round} r_entorigin");
        assert_eq!(bits(&c_org), bits(&r_org), "round {round} modelorg");
    }
    eprintln!("rotate_sprite_parity: 100000 rotations bit-exact");
}

#[test]
fn sprite_quad_parity() {
    let mut rng = Rng::new(0x0AD5);
    let mut drawn = 0u64;
    for round in 0..100_000u64 {
        let (vpn, vright, vup) = view_axes(&mut rng);
        // real frame extents: up/right positive, down/left negative — but the
        // math must agree on arbitrary signs too
        let (f_up, f_down, f_left, f_right) = if rng.u32() % 4 == 0 {
            (
                rng.frange(128.0),
                rng.frange(128.0),
                rng.frange(128.0),
                rng.frange(128.0),
            )
        } else {
            let w = 1.0 + (rng.u32() % 128) as f32;
            let h = 1.0 + (rng.u32() % 128) as f32;
            (h / 2.0, -h / 2.0, -w / 2.0, w / 2.0)
        };
        let ent = [rng.frange(2000.0), rng.frange(2000.0), rng.frange(2000.0)];
        let org = [rng.frange(2000.0), rng.frange(2000.0), rng.frange(2000.0)];

        let mut c_corner = [[0.0f32; 3]; 4];
        let c_drawn = unsafe {
            Ref_R_SetupSpriteQuad(
                vup.as_ptr(),
                vright.as_ptr(),
                vpn.as_ptr(),
                f_up,
                f_down,
                f_left,
                f_right,
                ent.as_ptr(),
                org.as_ptr(),
                c_corner.as_mut_ptr(),
            )
        };

        match r_sprite::sprite_quad(&vup, &vright, &vpn, f_up, f_down, f_left, f_right, &ent, &org)
        {
            Some(r_corner) => {
                assert_eq!(c_drawn, 1, "round {round}: C culled, Rust drew");
                for c in 0..4 {
                    assert_eq!(
                        bits(&c_corner[c]),
                        bits(&r_corner[c]),
                        "round {round} corner {c}"
                    );
                }
                drawn += 1;
            }
            None => assert_eq!(c_drawn, 0, "round {round}: C drew, Rust culled"),
        }
    }
    eprintln!("sprite_quad_parity: 100000 quads bit-exact ({drawn} drawn)");
}
