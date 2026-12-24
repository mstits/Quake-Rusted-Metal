//! Port of sbar.c — the status bar / HUD. The pure leaves (`Sbar_itoa`, the HUD
//! integer formatter, and `Sbar_ColorForMap`) live at module scope and are
//! diff-/unit-tested (`sbar_parity`); everything else is Draw_* / cl-reading glue
//! and lives in the engine-gated `engine` module. The drawing routines read the
//! central client state `cl` (client_state_t — cl.stats[], cl.items, cl.scores,
//! cl.time, …) and `vid` (viddef_t) by extern, exactly as cl_main.rs owns them.
//! Faithful line-for-line; the qpic caches (sb_nums/sb_weapons/sb_faces/…) are
//! the same `static mut` pointer tables sbar.c keeps, populated from the WAD at
//! Sbar_Init. The hipnotic/rogue branches port verbatim. Engine-gated; the C
//! symbols stay until the integrator drops sbar.c from the link.

/// `Sbar_itoa` — write `num` as decimal into `buf` (NUL-terminated), returning
/// the digit count (the '-' included, the NUL not). Reproduces the original's
/// pow10 walk; defined for |num| < 1e9 (above that the C itself overflows pow10).
pub fn sbar_itoa(mut num: i32, buf: &mut [u8]) -> i32 {
    let mut pos = 0usize;

    if num < 0 {
        buf[pos] = b'-';
        pos += 1;
        num = num.wrapping_neg();
    }

    let mut pow10 = 10i32;
    while num >= pow10 {
        pow10 = pow10.wrapping_mul(10);
    }

    loop {
        pow10 /= 10;
        let dig = num / pow10;
        buf[pos] = b'0'.wrapping_add(dig as u8);
        pos += 1;
        num -= dig.wrapping_mul(pow10);
        if pow10 == 1 {
            break;
        }
    }

    buf[pos] = 0;
    pos as i32
}

/// `Sbar_ColorForMap` — the original's `m < 128 ? m+8 : m+8`, i.e. always `m+8`.
pub fn sbar_color_for_map(m: i32) -> i32 {
    m + 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_for_map() {
        for m in [0, 1, 127, 128, 200, -3] {
            assert_eq!(sbar_color_for_map(m), m + 8);
        }
    }

    #[test]
    fn itoa_spot_checks() {
        let mut buf = [0u8; 16];
        let cases: &[(i32, &str)] = &[
            (0, "0"), (5, "5"), (9, "9"), (10, "10"), (100, "100"),
            (-1, "-1"), (-42, "-42"), (255, "255"), (999999999, "999999999"),
        ];
        for &(n, s) in cases {
            let len = sbar_itoa(n, &mut buf);
            assert_eq!(len as usize, s.len(), "len for {n}");
            assert_eq!(&buf[..s.len()], s.as_bytes(), "str for {n}");
            assert_eq!(buf[s.len()], 0, "nul for {n}");
        }
    }
}

/// Engine glue for sbar.c: the `#[no_mangle]` FFI wrappers, sbar.c's file globals
/// (sb_lines, sb_updates, the sb_*/rsb_*/hsb_* qpic caches, the fragsort/
/// scoreboard scratch), and the HUD drawing. The integer formatter and color map
/// delegate to the pure cores above (`crate::sbar::sbar_itoa` /
/// `sbar_color_for_map`). Engine-gated; the C symbols stay until the integrator
/// drops sbar.c from the link.
#[cfg(feature = "engine")]
#[allow(non_snake_case, non_upper_case_globals)]
pub mod engine {
    use super::{sbar_color_for_map, sbar_itoa};
    use crate::ffi::{client_state_t, viddef_t};
    use core::ffi::{c_char, c_int, c_void};
    use core::ptr::{addr_of, addr_of_mut};

    // qpic_t — only width/height are read here; data is a trailing flex array.
    #[repr(C)]
    pub struct qpic_t {
        pub width: c_int,
        pub height: c_int,
        pub data: [u8; 4],
    }

    // cvar_t — matches src/core/cvar.h; only .value is read (teamplay, vid_rtx).
    #[repr(C)]
    pub struct cvar_t {
        pub name: *const c_char,
        pub string: *const c_char,
        pub archive: c_int,
        pub server: c_int,
        pub value: f32,
        pub next: *mut cvar_t,
    }
    unsafe impl Sync for cvar_t {}

    type Xcommand = Option<unsafe extern "C" fn()>;

    // --- constants from src/core/quakedef_part0.h ---
    const STAT_HEALTH: usize = 0;
    const STAT_AMMO: usize = 3;
    const STAT_ARMOR: usize = 4;
    const STAT_SHELLS: usize = 6;
    const STAT_ACTIVEWEAPON: usize = 10;
    const STAT_TOTALSECRETS: usize = 11;
    const STAT_TOTALMONSTERS: usize = 12;
    const STAT_SECRETS: usize = 13;
    const STAT_MONSTERS: usize = 14;

    const IT_SHOTGUN: c_int = 1;
    const IT_SHELLS: c_int = 256;
    const IT_NAILS: c_int = 512;
    const IT_ROCKETS: c_int = 1024;
    const IT_CELLS: c_int = 2048;
    const IT_ARMOR1: c_int = 8192;
    const IT_ARMOR2: c_int = 16384;
    const IT_ARMOR3: c_int = 32768;
    const IT_KEY1: c_int = 131072;
    const IT_KEY2: c_int = 262144;
    const IT_INVISIBILITY: c_int = 524288;
    const IT_INVULNERABILITY: c_int = 1048576;
    const IT_QUAD: c_int = 4194304;

    // rogue (RIT_*)
    const RIT_SHELLS: c_int = 128;
    const RIT_NAILS: c_int = 256;
    const RIT_ROCKETS: c_int = 512;
    const RIT_CELLS: c_int = 1024;
    const RIT_LAVA_NAILGUN: c_int = 4096;
    const RIT_ARMOR1: c_int = 8388608;
    const RIT_ARMOR2: c_int = 16777216;
    const RIT_ARMOR3: c_int = 33554432;
    const RIT_LAVA_NAILS: c_int = 67108864;
    const RIT_PLASMA_AMMO: c_int = 134217728;
    const RIT_MULTI_ROCKETS: c_int = 268435456;

    // hipnotic (HIT_*)
    const HIT_PROXIMITY_GUN_BIT: c_int = 16;
    const HIT_MJOLNIR_BIT: c_int = 7;
    const HIT_LASER_CANNON_BIT: c_int = 23;
    const HIT_PROXIMITY_GUN: c_int = 1 << HIT_PROXIMITY_GUN_BIT;

    // protocol.h
    const GAME_DEATHMATCH: c_int = 1;

    // quakedef_part0.h
    const MAX_SCOREBOARD: usize = 16;
    // sbar.h
    const SBAR_HEIGHT: c_int = 24;
    // num frame for '-' stats digit
    const STAT_MINUS: usize = 10;

    // ---- sbar.c file globals (same C initializers) ----
    #[no_mangle]
    pub static mut sb_updates: c_int = 0; // if >= vid.numpages, no update needed

    #[no_mangle]
    pub static mut sb_nums: [[*mut qpic_t; 11]; 2] = [[core::ptr::null_mut(); 11]; 2];
    #[no_mangle]
    pub static mut sb_colon: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_slash: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_ibar: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_sbar: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_scorebar: *mut qpic_t = core::ptr::null_mut();

    // 0 is active, 1 is owned, 2-5 are flashes
    #[no_mangle]
    pub static mut sb_weapons: [[*mut qpic_t; 8]; 7] = [[core::ptr::null_mut(); 8]; 7];
    #[no_mangle]
    pub static mut sb_ammo: [*mut qpic_t; 4] = [core::ptr::null_mut(); 4];
    #[no_mangle]
    pub static mut sb_sigil: [*mut qpic_t; 4] = [core::ptr::null_mut(); 4];
    #[no_mangle]
    pub static mut sb_armor: [*mut qpic_t; 3] = [core::ptr::null_mut(); 3];
    #[no_mangle]
    pub static mut sb_items: [*mut qpic_t; 32] = [core::ptr::null_mut(); 32];

    // 0 is gibbed, 1 is dead, 2-6 are alive; 0 is static, 1 is temp animation
    #[no_mangle]
    pub static mut sb_faces: [[*mut qpic_t; 2]; 7] = [[core::ptr::null_mut(); 2]; 7];
    #[no_mangle]
    pub static mut sb_face_invis: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_face_quad: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_face_invuln: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut sb_face_invis_invuln: *mut qpic_t = core::ptr::null_mut();

    #[no_mangle]
    pub static mut sb_showscores: c_int = 0;

    #[no_mangle]
    pub static mut sb_lines: c_int = 0; // scan lines to draw

    #[no_mangle]
    pub static mut rsb_invbar: [*mut qpic_t; 2] = [core::ptr::null_mut(); 2];
    #[no_mangle]
    pub static mut rsb_weapons: [*mut qpic_t; 5] = [core::ptr::null_mut(); 5];
    #[no_mangle]
    pub static mut rsb_items: [*mut qpic_t; 2] = [core::ptr::null_mut(); 2];
    #[no_mangle]
    pub static mut rsb_ammo: [*mut qpic_t; 3] = [core::ptr::null_mut(); 3];
    #[no_mangle]
    pub static mut rsb_teambord: *mut qpic_t = core::ptr::null_mut(); // PGM team color border

    // MED 01/04/97 added two more weapons + 3 alternates for grenade launcher
    #[no_mangle]
    pub static mut hsb_weapons: [[*mut qpic_t; 5]; 7] = [[core::ptr::null_mut(); 5]; 7];
    // MED 01/04/97 added array to simplify weapon parsing
    #[no_mangle]
    pub static mut hipweapons: [c_int; 4] = [
        HIT_LASER_CANNON_BIT,
        HIT_MJOLNIR_BIT,
        4,
        HIT_PROXIMITY_GUN_BIT,
    ];
    // MED 01/04/97 added hipnotic items array
    #[no_mangle]
    pub static mut hsb_items: [*mut qpic_t; 2] = [core::ptr::null_mut(); 2];

    // scoreboard scratch
    #[no_mangle]
    pub static mut fragsort: [c_int; MAX_SCOREBOARD] = [0; MAX_SCOREBOARD];
    #[no_mangle]
    pub static mut scoreboardtext: [[c_char; 20]; MAX_SCOREBOARD] = [[0; 20]; MAX_SCOREBOARD];
    #[no_mangle]
    pub static mut scoreboardtop: [c_int; MAX_SCOREBOARD] = [0; MAX_SCOREBOARD];
    #[no_mangle]
    pub static mut scoreboardbottom: [c_int; MAX_SCOREBOARD] = [0; MAX_SCOREBOARD];
    #[no_mangle]
    pub static mut scoreboardcount: [c_int; MAX_SCOREBOARD] = [0; MAX_SCOREBOARD];
    #[no_mangle]
    pub static mut scoreboardlines: c_int = 0;

    extern "C" {
        // central client state (owned by cl_main.rs) and the C globals
        static mut cl: client_state_t;
        static mut vid: viddef_t;

        // screen.c globals
        static scr_con_current: f32;
        static mut scr_copyeverything: c_int;
        static mut scr_fullupdate: c_int;

        // draw.c
        static mut draw_disc: *mut qpic_t;

        // common.c game-flavor flags (owned by qcommon_fs.rs)
        static rogue: c_int;
        static hipnotic: c_int;

        // cvars
        static teamplay: cvar_t; // server.h
        static vid_rtx: cvar_t; // r_main.c

        fn Draw_Pic(x: c_int, y: c_int, pic: *mut qpic_t);
        fn Draw_TransPic(x: c_int, y: c_int, pic: *mut qpic_t);
        fn Draw_Character(x: c_int, y: c_int, num: c_int);
        fn Draw_String(x: c_int, y: c_int, str_: *const c_char);
        fn Draw_Fill(x: c_int, y: c_int, w: c_int, h: c_int, c: c_int);
        fn Draw_TileClear(x: c_int, y: c_int, w: c_int, h: c_int);
        fn Draw_PicFromWad(name: *const c_char) -> *mut qpic_t;
        fn Draw_CachePic(path: *const c_char) -> *mut qpic_t;
        fn M_DrawPic(x: c_int, y: c_int, pic: *mut qpic_t);

        fn Cmd_AddCommand(name: *const c_char, function: Xcommand);

        fn va(fmt: *const c_char, ...) -> *mut c_char;
        fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
        fn snprintf(buf: *mut c_char, n: usize, fmt: *const c_char, ...) -> c_int;
        fn memset(dest: *mut c_void, c: c_int, n: usize) -> *mut c_void;
        fn strlen(s: *const c_char) -> usize;
    }

    /*
    ===============
    Sbar_ShowScores — Tab key down
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_ShowScores() {
        if sb_showscores != 0 {
            return;
        }
        sb_showscores = 1;
        sb_updates = 0;
    }

    /*
    ===============
    Sbar_DontShowScores — Tab key up
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DontShowScores() {
        sb_showscores = 0;
        sb_updates = 0;
    }

    /*
    ===============
    Sbar_Changed
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_Changed() {
        sb_updates = 0; // update next frame
    }

    /*
    ===============
    Sbar_Init
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_Init() {
        for i in 0..10 {
            sb_nums[0][i as usize] = Draw_PicFromWad(va(c"num_%i".as_ptr(), i));
            sb_nums[1][i as usize] = Draw_PicFromWad(va(c"anum_%i".as_ptr(), i));
        }

        sb_nums[0][10] = Draw_PicFromWad(c"num_minus".as_ptr() as *mut c_char);
        sb_nums[1][10] = Draw_PicFromWad(c"anum_minus".as_ptr() as *mut c_char);

        sb_colon = Draw_PicFromWad(c"num_colon".as_ptr() as *mut c_char);
        sb_slash = Draw_PicFromWad(c"num_slash".as_ptr() as *mut c_char);

        sb_weapons[0][0] = Draw_PicFromWad(c"inv_shotgun".as_ptr() as *mut c_char);
        sb_weapons[0][1] = Draw_PicFromWad(c"inv_sshotgun".as_ptr() as *mut c_char);
        sb_weapons[0][2] = Draw_PicFromWad(c"inv_nailgun".as_ptr() as *mut c_char);
        sb_weapons[0][3] = Draw_PicFromWad(c"inv_snailgun".as_ptr() as *mut c_char);
        sb_weapons[0][4] = Draw_PicFromWad(c"inv_rlaunch".as_ptr() as *mut c_char);
        sb_weapons[0][5] = Draw_PicFromWad(c"inv_srlaunch".as_ptr() as *mut c_char);
        sb_weapons[0][6] = Draw_PicFromWad(c"inv_lightng".as_ptr() as *mut c_char);

        sb_weapons[1][0] = Draw_PicFromWad(c"inv2_shotgun".as_ptr() as *mut c_char);
        sb_weapons[1][1] = Draw_PicFromWad(c"inv2_sshotgun".as_ptr() as *mut c_char);
        sb_weapons[1][2] = Draw_PicFromWad(c"inv2_nailgun".as_ptr() as *mut c_char);
        sb_weapons[1][3] = Draw_PicFromWad(c"inv2_snailgun".as_ptr() as *mut c_char);
        sb_weapons[1][4] = Draw_PicFromWad(c"inv2_rlaunch".as_ptr() as *mut c_char);
        sb_weapons[1][5] = Draw_PicFromWad(c"inv2_srlaunch".as_ptr() as *mut c_char);
        sb_weapons[1][6] = Draw_PicFromWad(c"inv2_lightng".as_ptr() as *mut c_char);

        for i in 0..5 {
            sb_weapons[(2 + i) as usize][0] = Draw_PicFromWad(va(c"inva%i_shotgun".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][1] = Draw_PicFromWad(va(c"inva%i_sshotgun".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][2] = Draw_PicFromWad(va(c"inva%i_nailgun".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][3] = Draw_PicFromWad(va(c"inva%i_snailgun".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][4] = Draw_PicFromWad(va(c"inva%i_rlaunch".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][5] = Draw_PicFromWad(va(c"inva%i_srlaunch".as_ptr(), i + 1));
            sb_weapons[(2 + i) as usize][6] = Draw_PicFromWad(va(c"inva%i_lightng".as_ptr(), i + 1));
        }

        sb_ammo[0] = Draw_PicFromWad(c"sb_shells".as_ptr() as *mut c_char);
        sb_ammo[1] = Draw_PicFromWad(c"sb_nails".as_ptr() as *mut c_char);
        sb_ammo[2] = Draw_PicFromWad(c"sb_rocket".as_ptr() as *mut c_char);
        sb_ammo[3] = Draw_PicFromWad(c"sb_cells".as_ptr() as *mut c_char);

        sb_armor[0] = Draw_PicFromWad(c"sb_armor1".as_ptr() as *mut c_char);
        sb_armor[1] = Draw_PicFromWad(c"sb_armor2".as_ptr() as *mut c_char);
        sb_armor[2] = Draw_PicFromWad(c"sb_armor3".as_ptr() as *mut c_char);

        sb_items[0] = Draw_PicFromWad(c"sb_key1".as_ptr() as *mut c_char);
        sb_items[1] = Draw_PicFromWad(c"sb_key2".as_ptr() as *mut c_char);
        sb_items[2] = Draw_PicFromWad(c"sb_invis".as_ptr() as *mut c_char);
        sb_items[3] = Draw_PicFromWad(c"sb_invuln".as_ptr() as *mut c_char);
        sb_items[4] = Draw_PicFromWad(c"sb_suit".as_ptr() as *mut c_char);
        sb_items[5] = Draw_PicFromWad(c"sb_quad".as_ptr() as *mut c_char);

        sb_sigil[0] = Draw_PicFromWad(c"sb_sigil1".as_ptr() as *mut c_char);
        sb_sigil[1] = Draw_PicFromWad(c"sb_sigil2".as_ptr() as *mut c_char);
        sb_sigil[2] = Draw_PicFromWad(c"sb_sigil3".as_ptr() as *mut c_char);
        sb_sigil[3] = Draw_PicFromWad(c"sb_sigil4".as_ptr() as *mut c_char);

        sb_faces[4][0] = Draw_PicFromWad(c"face1".as_ptr() as *mut c_char);
        sb_faces[4][1] = Draw_PicFromWad(c"face_p1".as_ptr() as *mut c_char);
        sb_faces[3][0] = Draw_PicFromWad(c"face2".as_ptr() as *mut c_char);
        sb_faces[3][1] = Draw_PicFromWad(c"face_p2".as_ptr() as *mut c_char);
        sb_faces[2][0] = Draw_PicFromWad(c"face3".as_ptr() as *mut c_char);
        sb_faces[2][1] = Draw_PicFromWad(c"face_p3".as_ptr() as *mut c_char);
        sb_faces[1][0] = Draw_PicFromWad(c"face4".as_ptr() as *mut c_char);
        sb_faces[1][1] = Draw_PicFromWad(c"face_p4".as_ptr() as *mut c_char);
        sb_faces[0][0] = Draw_PicFromWad(c"face5".as_ptr() as *mut c_char);
        sb_faces[0][1] = Draw_PicFromWad(c"face_p5".as_ptr() as *mut c_char);

        sb_face_invis = Draw_PicFromWad(c"face_invis".as_ptr() as *mut c_char);
        sb_face_invuln = Draw_PicFromWad(c"face_invul2".as_ptr() as *mut c_char);
        sb_face_invis_invuln = Draw_PicFromWad(c"face_inv2".as_ptr() as *mut c_char);
        sb_face_quad = Draw_PicFromWad(c"face_quad".as_ptr() as *mut c_char);

        Cmd_AddCommand(c"+showscores".as_ptr(), Some(Sbar_ShowScores));
        Cmd_AddCommand(c"-showscores".as_ptr(), Some(Sbar_DontShowScores));

        sb_sbar = Draw_PicFromWad(c"sbar".as_ptr() as *mut c_char);
        sb_ibar = Draw_PicFromWad(c"ibar".as_ptr() as *mut c_char);
        sb_scorebar = Draw_PicFromWad(c"scorebar".as_ptr() as *mut c_char);

        // MED 01/04/97 added new hipnotic weapons
        if hipnotic != 0 {
            hsb_weapons[0][0] = Draw_PicFromWad(c"inv_laser".as_ptr() as *mut c_char);
            hsb_weapons[0][1] = Draw_PicFromWad(c"inv_mjolnir".as_ptr() as *mut c_char);
            hsb_weapons[0][2] = Draw_PicFromWad(c"inv_gren_prox".as_ptr() as *mut c_char);
            hsb_weapons[0][3] = Draw_PicFromWad(c"inv_prox_gren".as_ptr() as *mut c_char);
            hsb_weapons[0][4] = Draw_PicFromWad(c"inv_prox".as_ptr() as *mut c_char);

            hsb_weapons[1][0] = Draw_PicFromWad(c"inv2_laser".as_ptr() as *mut c_char);
            hsb_weapons[1][1] = Draw_PicFromWad(c"inv2_mjolnir".as_ptr() as *mut c_char);
            hsb_weapons[1][2] = Draw_PicFromWad(c"inv2_gren_prox".as_ptr() as *mut c_char);
            hsb_weapons[1][3] = Draw_PicFromWad(c"inv2_prox_gren".as_ptr() as *mut c_char);
            hsb_weapons[1][4] = Draw_PicFromWad(c"inv2_prox".as_ptr() as *mut c_char);

            for i in 0..5 {
                hsb_weapons[(2 + i) as usize][0] = Draw_PicFromWad(va(c"inva%i_laser".as_ptr(), i + 1));
                hsb_weapons[(2 + i) as usize][1] = Draw_PicFromWad(va(c"inva%i_mjolnir".as_ptr(), i + 1));
                hsb_weapons[(2 + i) as usize][2] = Draw_PicFromWad(va(c"inva%i_gren_prox".as_ptr(), i + 1));
                hsb_weapons[(2 + i) as usize][3] = Draw_PicFromWad(va(c"inva%i_prox_gren".as_ptr(), i + 1));
                hsb_weapons[(2 + i) as usize][4] = Draw_PicFromWad(va(c"inva%i_prox".as_ptr(), i + 1));
            }

            hsb_items[0] = Draw_PicFromWad(c"sb_wsuit".as_ptr() as *mut c_char);
            hsb_items[1] = Draw_PicFromWad(c"sb_eshld".as_ptr() as *mut c_char);
        }

        if rogue != 0 {
            rsb_invbar[0] = Draw_PicFromWad(c"r_invbar1".as_ptr() as *mut c_char);
            rsb_invbar[1] = Draw_PicFromWad(c"r_invbar2".as_ptr() as *mut c_char);

            rsb_weapons[0] = Draw_PicFromWad(c"r_lava".as_ptr() as *mut c_char);
            rsb_weapons[1] = Draw_PicFromWad(c"r_superlava".as_ptr() as *mut c_char);
            rsb_weapons[2] = Draw_PicFromWad(c"r_gren".as_ptr() as *mut c_char);
            rsb_weapons[3] = Draw_PicFromWad(c"r_multirock".as_ptr() as *mut c_char);
            rsb_weapons[4] = Draw_PicFromWad(c"r_plasma".as_ptr() as *mut c_char);

            rsb_items[0] = Draw_PicFromWad(c"r_shield1".as_ptr() as *mut c_char);
            rsb_items[1] = Draw_PicFromWad(c"r_agrav1".as_ptr() as *mut c_char);

            // PGM 01/19/97 - team color border
            rsb_teambord = Draw_PicFromWad(c"r_teambord".as_ptr() as *mut c_char);

            rsb_ammo[0] = Draw_PicFromWad(c"r_ammolava".as_ptr() as *mut c_char);
            rsb_ammo[1] = Draw_PicFromWad(c"r_ammomulti".as_ptr() as *mut c_char);
            rsb_ammo[2] = Draw_PicFromWad(c"r_ammoplasma".as_ptr() as *mut c_char);
        }
    }

    //=========================================================================
    // drawing routines are relative to the status bar location

    /*
    =============
    Sbar_DrawPic
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawPic(x: c_int, y: c_int, pic: *mut qpic_t) {
        Draw_Pic(x, y + (vid.height as c_int - 24), pic);
    }

    /*
    =============
    Sbar_DrawTransPic
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawTransPic(x: c_int, y: c_int, pic: *mut qpic_t) {
        Draw_TransPic(x, y + (vid.height as c_int - 24), pic);
    }

    /*
    ================
    Sbar_DrawCharacter — Draws one solid graphics character
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawCharacter(x: c_int, y: c_int, num: c_int) {
        Draw_Character(x + 4, y + vid.height as c_int - 24, num);
    }

    /*
    ================
    Sbar_DrawString
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawString(x: c_int, y: c_int, str_: *mut c_char) {
        Draw_String(x, y + (vid.height as c_int - 24), str_);
    }

    /*
    =============
    Sbar_itoa
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_itoa(num: c_int, buf: *mut c_char) -> c_int {
        // delegate to the pure core; the C contract writes at most 11 chars + NUL
        // for a 32-bit int, so a 12-byte staging buffer is enough.
        let mut tmp = [0u8; 12];
        let l = sbar_itoa(num, &mut tmp);
        // copy the NUL-terminated result into the caller's buffer
        for i in 0..=(l as usize) {
            *buf.add(i) = tmp[i] as c_char;
        }
        l
    }

    /*
    =============
    Sbar_DrawNum
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawNum(mut x: c_int, y: c_int, num: c_int, digits: c_int, color: c_int) {
        let mut str_buf = [0 as c_char; 12];

        let l = Sbar_itoa(num, str_buf.as_mut_ptr());
        let mut ptr = str_buf.as_ptr();
        if l > digits {
            ptr = ptr.add((l - digits) as usize);
        }
        if l < digits {
            x += (digits - l) * 24;
        }

        while *ptr != 0 {
            let frame = if *ptr == b'-' as c_char {
                STAT_MINUS as c_int
            } else {
                (*ptr - b'0' as c_char) as c_int
            };

            Sbar_DrawTransPic(x, y, sb_nums[color as usize][frame as usize]);
            x += 24;
            ptr = ptr.add(1);
        }
    }

    //=========================================================================

    /*
    ===============
    Sbar_SortFrags
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_SortFrags() {
        // sort by frags
        scoreboardlines = 0;
        for i in 0..cl.maxclients {
            if (*cl.scores.offset(i as isize)).name[0] != 0 {
                fragsort[scoreboardlines as usize] = i;
                scoreboardlines += 1;
            }
        }

        for i in 0..scoreboardlines {
            for j in 0..scoreboardlines - 1 - i {
                if (*cl.scores.offset(fragsort[j as usize] as isize)).frags
                    < (*cl.scores.offset(fragsort[(j + 1) as usize] as isize)).frags
                {
                    let k = fragsort[j as usize];
                    fragsort[j as usize] = fragsort[(j + 1) as usize];
                    fragsort[(j + 1) as usize] = k;
                }
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn Sbar_ColorForMap(m: c_int) -> c_int {
        sbar_color_for_map(m)
    }

    /*
    ===============
    Sbar_UpdateScoreboard
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_UpdateScoreboard() {
        Sbar_SortFrags();

        // draw the text
        memset(
            addr_of_mut!(scoreboardtext) as *mut c_void,
            0,
            core::mem::size_of_val(&*addr_of_mut!(scoreboardtext)),
        );

        for i in 0..scoreboardlines {
            let k = fragsort[i as usize];
            let s = cl.scores.offset(k as isize);
            // D-SBAR-1: the row is 20 bytes; vanilla sprintf'd "%3i %s" with a
            // 31-char name at offset 1 — ~37 bytes into a 19-byte tail,
            // corrupting the following rows (and past the array for the last
            // player). Truncate instead; display reads only 20 bytes per row.
            snprintf(
                addr_of_mut!(scoreboardtext[i as usize][1]),
                20 - 1, // bytes available after offset 1, NUL included
                c"%3i %s".as_ptr(),
                (*s).frags,
                (*s).name.as_ptr(),
            );

            let top = (*s).colors & 0xf0;
            let bottom = ((*s).colors & 15) << 4;
            scoreboardtop[i as usize] = Sbar_ColorForMap(top);
            scoreboardbottom[i as usize] = Sbar_ColorForMap(bottom);
        }
    }

    /*
    ===============
    Sbar_SoloScoreboard
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_SoloScoreboard() {
        let mut str_buf = [0 as c_char; 80];

        sprintf(
            str_buf.as_mut_ptr(),
            c"Monsters:%3i /%3i".as_ptr(),
            cl.stats[STAT_MONSTERS],
            cl.stats[STAT_TOTALMONSTERS],
        );
        Sbar_DrawString(8, 4, str_buf.as_mut_ptr());

        sprintf(
            str_buf.as_mut_ptr(),
            c"Secrets :%3i /%3i".as_ptr(),
            cl.stats[STAT_SECRETS],
            cl.stats[STAT_TOTALSECRETS],
        );
        Sbar_DrawString(8, 12, str_buf.as_mut_ptr());

        // time
        let minutes = (cl.time / 60.0) as c_int;
        let seconds = cl.time as c_int - 60 * minutes;
        let tens = seconds / 10;
        let units = seconds - 10 * tens;
        sprintf(str_buf.as_mut_ptr(), c"Time :%3i:%i%i".as_ptr(), minutes, tens, units);
        Sbar_DrawString(184, 4, str_buf.as_mut_ptr());

        // draw level name
        let l = strlen(addr_of!(cl.levelname) as *const c_char) as c_int;
        Sbar_DrawString(232 - l * 4, 12, addr_of_mut!(cl.levelname) as *mut c_char);
    }

    /*
    ===============
    Sbar_DrawScoreboard
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawScoreboard() {
        Sbar_SoloScoreboard();
        if cl.gametype == GAME_DEATHMATCH {
            Sbar_DeathmatchOverlay();
        }
    }

    //=========================================================================

    /*
    ===============
    Sbar_DrawInventory
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawInventory() {
        let mut num = [0 as c_char; 6];

        if rogue != 0 {
            if cl.stats[STAT_ACTIVEWEAPON] >= RIT_LAVA_NAILGUN {
                Sbar_DrawPic(0, -24, rsb_invbar[0]);
            } else {
                Sbar_DrawPic(0, -24, rsb_invbar[1]);
            }
        } else {
            Sbar_DrawPic(0, -24, sb_ibar);
        }

        // weapons
        for i in 0..7 {
            if cl.items & (IT_SHOTGUN << i) != 0 {
                let time = cl.item_gettime[i as usize];
                let mut flashon = ((cl.time - time as f64) * 10.0) as c_int;
                if flashon >= 10 {
                    if cl.stats[STAT_ACTIVEWEAPON] == (IT_SHOTGUN << i) {
                        flashon = 1;
                    } else {
                        flashon = 0;
                    }
                } else {
                    flashon = (flashon % 5) + 2;
                }

                Sbar_DrawPic(i * 24, -16, sb_weapons[flashon as usize][i as usize]);

                if flashon > 1 {
                    sb_updates = 0; // force update to remove flash
                }
            }
        }

        // MED 01/04/97  hipnotic weapons
        if hipnotic != 0 {
            let mut grenadeflashing = 0;
            for i in 0..4 {
                if cl.items & (1 << hipweapons[i as usize]) != 0 {
                    let time = cl.item_gettime[hipweapons[i as usize] as usize];
                    let mut flashon = ((cl.time - time as f64) * 10.0) as c_int;
                    if flashon >= 10 {
                        if cl.stats[STAT_ACTIVEWEAPON] == (1 << hipweapons[i as usize]) {
                            flashon = 1;
                        } else {
                            flashon = 0;
                        }
                    } else {
                        flashon = (flashon % 5) + 2;
                    }

                    // check grenade launcher
                    if i == 2 {
                        if cl.items & HIT_PROXIMITY_GUN != 0 {
                            if flashon != 0 {
                                grenadeflashing = 1;
                                Sbar_DrawPic(96, -16, hsb_weapons[flashon as usize][2]);
                            }
                        }
                    } else if i == 3 {
                        if cl.items & (IT_SHOTGUN << 4) != 0 {
                            if flashon != 0 && grenadeflashing == 0 {
                                Sbar_DrawPic(96, -16, hsb_weapons[flashon as usize][3]);
                            } else if grenadeflashing == 0 {
                                Sbar_DrawPic(96, -16, hsb_weapons[0][3]);
                            }
                        } else {
                            Sbar_DrawPic(96, -16, hsb_weapons[flashon as usize][4]);
                        }
                    } else {
                        Sbar_DrawPic(176 + (i * 24), -16, hsb_weapons[flashon as usize][i as usize]);
                    }
                    if flashon > 1 {
                        sb_updates = 0; // force update to remove flash
                    }
                }
            }
        }

        if rogue != 0 {
            // check for powered up weapon.
            if cl.stats[STAT_ACTIVEWEAPON] >= RIT_LAVA_NAILGUN {
                for i in 0..5 {
                    if cl.stats[STAT_ACTIVEWEAPON] == (RIT_LAVA_NAILGUN << i) {
                        Sbar_DrawPic((i + 2) * 24, -16, rsb_weapons[i as usize]);
                    }
                }
            }
        }

        // ammo counts
        for i in 0..4 {
            sprintf(num.as_mut_ptr(), c"%3i".as_ptr(), cl.stats[STAT_SHELLS + i as usize]);
            if num[0] != b' ' as c_char {
                Sbar_DrawCharacter(
                    (6 * i + 1) * 8 - 2,
                    -24,
                    18 + num[0] as c_int - b'0' as c_int,
                );
            }
            if num[1] != b' ' as c_char {
                Sbar_DrawCharacter(
                    (6 * i + 2) * 8 - 2,
                    -24,
                    18 + num[1] as c_int - b'0' as c_int,
                );
            }
            if num[2] != b' ' as c_char {
                Sbar_DrawCharacter(
                    (6 * i + 3) * 8 - 2,
                    -24,
                    18 + num[2] as c_int - b'0' as c_int,
                );
            }
        }

        let flashon = 0;
        // items
        for i in 0..6 {
            if cl.items & (1 << (17 + i)) != 0 {
                let time = cl.item_gettime[(17 + i) as usize];
                if time != 0.0 && time as f64 > cl.time - 2.0 && flashon != 0 {
                    // flash frame
                    sb_updates = 0;
                } else {
                    // MED 01/04/97 changed keys
                    if hipnotic == 0 || i > 1 {
                        Sbar_DrawPic(192 + i * 16, -16, sb_items[i as usize]);
                    }
                }
                if time != 0.0 && time as f64 > cl.time - 2.0 {
                    sb_updates = 0;
                }
            }
        }
        // MED 01/04/97 added hipnotic items
        if hipnotic != 0 {
            for i in 0..2 {
                if cl.items & (1 << (24 + i)) != 0 {
                    let time = cl.item_gettime[(24 + i) as usize];
                    if time != 0.0 && time as f64 > cl.time - 2.0 && flashon != 0 {
                        // flash frame
                        sb_updates = 0;
                    } else {
                        Sbar_DrawPic(288 + i * 16, -16, hsb_items[i as usize]);
                    }
                    if time != 0.0 && time as f64 > cl.time - 2.0 {
                        sb_updates = 0;
                    }
                }
            }
        }

        if rogue != 0 {
            // new rogue items
            for i in 0..2 {
                if cl.items & (1 << (29 + i)) != 0 {
                    let time = cl.item_gettime[(29 + i) as usize];

                    if time != 0.0 && time as f64 > cl.time - 2.0 && flashon != 0 {
                        // flash frame
                        sb_updates = 0;
                    } else {
                        Sbar_DrawPic(288 + i * 16, -16, rsb_items[i as usize]);
                    }

                    if time != 0.0 && time as f64 > cl.time - 2.0 {
                        sb_updates = 0;
                    }
                }
            }
        } else {
            // sigils
            for i in 0..4 {
                if cl.items & (1 << (28 + i)) != 0 {
                    let time = cl.item_gettime[(28 + i) as usize];
                    if time != 0.0 && time as f64 > cl.time - 2.0 && flashon != 0 {
                        // flash frame
                        sb_updates = 0;
                    } else {
                        Sbar_DrawPic(320 - 32 + i * 8, -16, sb_sigil[i as usize]);
                    }
                    if time != 0.0 && time as f64 > cl.time - 2.0 {
                        sb_updates = 0;
                    }
                }
            }
        }
    }

    //=========================================================================

    /*
    ===============
    Sbar_DrawFrags
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawFrags() {
        let mut num = [0 as c_char; 12];

        Sbar_SortFrags();

        // draw the text
        let l = if scoreboardlines <= 4 { scoreboardlines } else { 4 };

        let mut x = 23;
        let xofs = if cl.gametype == GAME_DEATHMATCH {
            0
        } else {
            (vid.width as c_int - 320) >> 1
        };
        let y = vid.height as c_int - SBAR_HEIGHT - 23;

        for i in 0..l {
            let k = fragsort[i as usize];
            let s = cl.scores.offset(k as isize);
            if (*s).name[0] == 0 {
                continue;
            }

            // draw background
            let top = (*s).colors & 0xf0;
            let bottom = ((*s).colors & 15) << 4;
            let top = Sbar_ColorForMap(top);
            let bottom = Sbar_ColorForMap(bottom);

            Draw_Fill(xofs + x * 8 + 10, y, 28, 4, top);
            Draw_Fill(xofs + x * 8 + 10, y + 4, 28, 3, bottom);

            // draw number
            let f = (*s).frags;
            sprintf(num.as_mut_ptr(), c"%3i".as_ptr(), f);

            Sbar_DrawCharacter((x + 1) * 8, -24, num[0] as c_int);
            Sbar_DrawCharacter((x + 2) * 8, -24, num[1] as c_int);
            Sbar_DrawCharacter((x + 3) * 8, -24, num[2] as c_int);

            if k == cl.viewentity - 1 {
                Sbar_DrawCharacter(x * 8 + 2, -24, 16);
                Sbar_DrawCharacter((x + 4) * 8 - 4, -24, 17);
            }
            x += 4;
        }
    }

    //=========================================================================

    /*
    ===============
    Sbar_DrawFace
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DrawFace() {
        // PGM 01/19/97 - team color drawing
        // PGM 03/02/97 - fixed so color swatch only appears in CTF modes
        if rogue != 0
            && cl.maxclients != 1
            && teamplay.value > 3.0
            && teamplay.value < 7.0
        {
            let mut num = [0 as c_char; 12];

            let s = cl.scores.offset((cl.viewentity - 1) as isize);
            // draw background
            let top = (*s).colors & 0xf0;
            let bottom = ((*s).colors & 15) << 4;
            let top = Sbar_ColorForMap(top);
            let bottom = Sbar_ColorForMap(bottom);

            let xofs = if cl.gametype == GAME_DEATHMATCH {
                113
            } else {
                ((vid.width as c_int - 320) >> 1) + 113
            };

            Sbar_DrawPic(112, 0, rsb_teambord);
            Draw_Fill(xofs, vid.height as c_int - SBAR_HEIGHT + 3, 22, 9, top);
            Draw_Fill(xofs, vid.height as c_int - SBAR_HEIGHT + 12, 22, 9, bottom);

            // draw number
            let f = (*s).frags;
            sprintf(num.as_mut_ptr(), c"%3i".as_ptr(), f);

            if top == 8 {
                if num[0] != b' ' as c_char {
                    Sbar_DrawCharacter(109, 3, 18 + num[0] as c_int - b'0' as c_int);
                }
                if num[1] != b' ' as c_char {
                    Sbar_DrawCharacter(116, 3, 18 + num[1] as c_int - b'0' as c_int);
                }
                if num[2] != b' ' as c_char {
                    Sbar_DrawCharacter(123, 3, 18 + num[2] as c_int - b'0' as c_int);
                }
            } else {
                Sbar_DrawCharacter(109, 3, num[0] as c_int);
                Sbar_DrawCharacter(116, 3, num[1] as c_int);
                Sbar_DrawCharacter(123, 3, num[2] as c_int);
            }

            return;
        }
        // PGM 01/19/97 - team color drawing

        if cl.items & (IT_INVISIBILITY | IT_INVULNERABILITY)
            == (IT_INVISIBILITY | IT_INVULNERABILITY)
        {
            Sbar_DrawPic(112, 0, sb_face_invis_invuln);
            return;
        }
        if cl.items & IT_QUAD != 0 {
            Sbar_DrawPic(112, 0, sb_face_quad);
            return;
        }
        if cl.items & IT_INVISIBILITY != 0 {
            Sbar_DrawPic(112, 0, sb_face_invis);
            return;
        }
        if cl.items & IT_INVULNERABILITY != 0 {
            Sbar_DrawPic(112, 0, sb_face_invuln);
            return;
        }

        let f = if cl.stats[STAT_HEALTH] >= 100 {
            4
        } else {
            cl.stats[STAT_HEALTH] / 20
        };

        let anim = if cl.time <= cl.faceanimtime as f64 {
            sb_updates = 0; // make sure the anim gets drawn over
            1
        } else {
            0
        };
        Sbar_DrawPic(112, 0, sb_faces[f as usize][anim as usize]);
    }

    /*
    ===============
    Sbar_Draw
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_Draw() {
        if scr_con_current == vid.height as f32 {
            return; // console is full screen
        }

        if vid_rtx.value == 0.0 && sb_updates >= vid.numpages {
            return;
        }

        scr_copyeverything = 1;

        sb_updates += 1;

        if sb_lines != 0 && vid.width > 320 {
            Draw_TileClear(0, vid.height as c_int - sb_lines, vid.width as c_int, sb_lines);
        }

        if sb_lines > 24 {
            Sbar_DrawInventory();
            if cl.maxclients != 1 {
                Sbar_DrawFrags();
            }
        }

        if sb_showscores != 0 || cl.stats[STAT_HEALTH] <= 0 {
            Sbar_DrawPic(0, 0, sb_scorebar);
            Sbar_DrawScoreboard();
            sb_updates = 0;
        } else if sb_lines != 0 {
            Sbar_DrawPic(0, 0, sb_sbar);

            // keys (hipnotic only)
            // MED 01/04/97 moved keys here so they would not be overwritten
            if hipnotic != 0 {
                if cl.items & IT_KEY1 != 0 {
                    Sbar_DrawPic(209, 3, sb_items[0]);
                }
                if cl.items & IT_KEY2 != 0 {
                    Sbar_DrawPic(209, 12, sb_items[1]);
                }
            }
            // armor
            if cl.items & IT_INVULNERABILITY != 0 {
                Sbar_DrawNum(24, 0, 666, 3, 1);
                Sbar_DrawPic(0, 0, draw_disc);
            } else {
                if rogue != 0 {
                    Sbar_DrawNum(
                        24,
                        0,
                        cl.stats[STAT_ARMOR],
                        3,
                        (cl.stats[STAT_ARMOR] <= 25) as c_int,
                    );
                    if cl.items & RIT_ARMOR3 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[2]);
                    } else if cl.items & RIT_ARMOR2 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[1]);
                    } else if cl.items & RIT_ARMOR1 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[0]);
                    }
                } else {
                    Sbar_DrawNum(
                        24,
                        0,
                        cl.stats[STAT_ARMOR],
                        3,
                        (cl.stats[STAT_ARMOR] <= 25) as c_int,
                    );
                    if cl.items & IT_ARMOR3 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[2]);
                    } else if cl.items & IT_ARMOR2 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[1]);
                    } else if cl.items & IT_ARMOR1 != 0 {
                        Sbar_DrawPic(0, 0, sb_armor[0]);
                    }
                }
            }

            // face
            Sbar_DrawFace();

            // health
            Sbar_DrawNum(
                136,
                0,
                cl.stats[STAT_HEALTH],
                3,
                (cl.stats[STAT_HEALTH] <= 25) as c_int,
            );

            // ammo icon
            if rogue != 0 {
                if cl.items & RIT_SHELLS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[0]);
                } else if cl.items & RIT_NAILS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[1]);
                } else if cl.items & RIT_ROCKETS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[2]);
                } else if cl.items & RIT_CELLS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[3]);
                } else if cl.items & RIT_LAVA_NAILS != 0 {
                    Sbar_DrawPic(224, 0, rsb_ammo[0]);
                } else if cl.items & RIT_PLASMA_AMMO != 0 {
                    Sbar_DrawPic(224, 0, rsb_ammo[1]);
                } else if cl.items & RIT_MULTI_ROCKETS != 0 {
                    Sbar_DrawPic(224, 0, rsb_ammo[2]);
                }
            } else {
                if cl.items & IT_SHELLS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[0]);
                } else if cl.items & IT_NAILS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[1]);
                } else if cl.items & IT_ROCKETS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[2]);
                } else if cl.items & IT_CELLS != 0 {
                    Sbar_DrawPic(224, 0, sb_ammo[3]);
                }
            }

            Sbar_DrawNum(
                248,
                0,
                cl.stats[STAT_AMMO],
                3,
                (cl.stats[STAT_AMMO] <= 10) as c_int,
            );
        }

        if vid.width > 320 {
            if cl.gametype == GAME_DEATHMATCH {
                Sbar_MiniDeathmatchOverlay();
            }
        }
    }

    //=========================================================================

    /*
    ==================
    Sbar_IntermissionNumber
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_IntermissionNumber(
        mut x: c_int,
        y: c_int,
        num: c_int,
        digits: c_int,
        color: c_int,
    ) {
        let mut str_buf = [0 as c_char; 12];

        let l = Sbar_itoa(num, str_buf.as_mut_ptr());
        let mut ptr = str_buf.as_ptr();
        if l > digits {
            ptr = ptr.add((l - digits) as usize);
        }
        if l < digits {
            x += (digits - l) * 24;
        }

        while *ptr != 0 {
            let frame = if *ptr == b'-' as c_char {
                STAT_MINUS as c_int
            } else {
                (*ptr - b'0' as c_char) as c_int
            };

            Draw_TransPic(x, y, sb_nums[color as usize][frame as usize]);
            x += 24;
            ptr = ptr.add(1);
        }
    }

    /*
    ==================
    Sbar_DeathmatchOverlay
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_DeathmatchOverlay() {
        let mut num = [0 as c_char; 12];

        scr_copyeverything = 1;
        scr_fullupdate = 0;

        let pic = Draw_CachePic(c"gfx/ranking.lmp".as_ptr() as *mut c_char);
        M_DrawPic((320 - (*pic).width) / 2, 8, pic);

        // scores
        Sbar_SortFrags();

        // draw the text
        let l = scoreboardlines;

        let x = 80 + ((vid.width as c_int - 320) >> 1);
        let mut y = 40;
        for i in 0..l {
            let k = fragsort[i as usize];
            let s = cl.scores.offset(k as isize);
            if (*s).name[0] == 0 {
                continue;
            }

            // draw background
            let top = (*s).colors & 0xf0;
            let bottom = ((*s).colors & 15) << 4;
            let top = Sbar_ColorForMap(top);
            let bottom = Sbar_ColorForMap(bottom);

            Draw_Fill(x, y, 40, 4, top);
            Draw_Fill(x, y + 4, 40, 4, bottom);

            // draw number
            let f = (*s).frags;
            sprintf(num.as_mut_ptr(), c"%3i".as_ptr(), f);

            Draw_Character(x + 8, y, num[0] as c_int);
            Draw_Character(x + 16, y, num[1] as c_int);
            Draw_Character(x + 24, y, num[2] as c_int);

            if k == cl.viewentity - 1 {
                Draw_Character(x - 8, y, 12);
            }

            // draw name
            Draw_String(x + 64, y, (*s).name.as_ptr() as *mut c_char);

            y += 10;
        }
    }

    /*
    ==================
    Sbar_MiniDeathmatchOverlay
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_MiniDeathmatchOverlay() {
        let mut num = [0 as c_char; 12];

        if vid.width < 512 || sb_lines == 0 {
            return;
        }

        scr_copyeverything = 1;
        scr_fullupdate = 0;

        // scores
        Sbar_SortFrags();

        // draw the text
        let _l = scoreboardlines;
        let mut y = vid.height as c_int - sb_lines;
        let numlines = sb_lines / 8;
        if numlines < 3 {
            return;
        }

        // find us
        let mut i = 0;
        while i < scoreboardlines {
            if fragsort[i as usize] == cl.viewentity - 1 {
                break;
            }
            i += 1;
        }

        if i == scoreboardlines {
            // we're not there
            i = 0;
        } else {
            // figure out start
            i = i - numlines / 2;
        }

        if i > scoreboardlines - numlines {
            i = scoreboardlines - numlines;
        }
        if i < 0 {
            i = 0;
        }

        let x = 324;
        while i < scoreboardlines && y < vid.height as c_int - 8 {
            let k = fragsort[i as usize];
            let s = cl.scores.offset(k as isize);
            if (*s).name[0] == 0 {
                i += 1;
                continue;
            }

            // draw background
            let top = (*s).colors & 0xf0;
            let bottom = ((*s).colors & 15) << 4;
            let top = Sbar_ColorForMap(top);
            let bottom = Sbar_ColorForMap(bottom);

            Draw_Fill(x, y + 1, 40, 3, top);
            Draw_Fill(x, y + 4, 40, 4, bottom);

            // draw number
            let f = (*s).frags;
            sprintf(num.as_mut_ptr(), c"%3i".as_ptr(), f);

            Draw_Character(x + 8, y, num[0] as c_int);
            Draw_Character(x + 16, y, num[1] as c_int);
            Draw_Character(x + 24, y, num[2] as c_int);

            if k == cl.viewentity - 1 {
                Draw_Character(x, y, 16);
                Draw_Character(x + 32, y, 17);
            }

            // draw name
            Draw_String(x + 48, y, (*s).name.as_ptr() as *mut c_char);

            y += 8;
            i += 1;
        }
    }

    /*
    ==================
    Sbar_IntermissionOverlay
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_IntermissionOverlay() {
        scr_copyeverything = 1;
        scr_fullupdate = 0;

        if cl.gametype == GAME_DEATHMATCH {
            Sbar_DeathmatchOverlay();
            return;
        }

        let pic = Draw_CachePic(c"gfx/complete.lmp".as_ptr() as *mut c_char);
        Draw_Pic(64, 24, pic);

        let pic = Draw_CachePic(c"gfx/inter.lmp".as_ptr() as *mut c_char);
        Draw_TransPic(0, 56, pic);

        // time
        let dig = cl.completed_time / 60;
        Sbar_IntermissionNumber(160, 64, dig, 3, 0);
        let num = cl.completed_time - dig * 60;
        Draw_TransPic(234, 64, sb_colon);
        Draw_TransPic(246, 64, sb_nums[0][(num / 10) as usize]);
        Draw_TransPic(266, 64, sb_nums[0][(num % 10) as usize]);

        Sbar_IntermissionNumber(160, 104, cl.stats[STAT_SECRETS], 3, 0);
        Draw_TransPic(232, 104, sb_slash);
        Sbar_IntermissionNumber(240, 104, cl.stats[STAT_TOTALSECRETS], 3, 0);

        Sbar_IntermissionNumber(160, 144, cl.stats[STAT_MONSTERS], 3, 0);
        Draw_TransPic(232, 144, sb_slash);
        Sbar_IntermissionNumber(240, 144, cl.stats[STAT_TOTALMONSTERS], 3, 0);
    }

    /*
    ==================
    Sbar_FinaleOverlay
    ==================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Sbar_FinaleOverlay() {
        scr_copyeverything = 1;

        let pic = Draw_CachePic(c"gfx/finale.lmp".as_ptr() as *mut c_char);
        Draw_TransPic((vid.width as c_int - (*pic).width) / 2, 16, pic);
    }
}
