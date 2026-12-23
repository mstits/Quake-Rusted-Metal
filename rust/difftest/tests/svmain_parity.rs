//! Differential parity for the deterministic sv_main.c path — frozen C
//! reference (cref/sv_main_ref.c, bodies verbatim from sv_main.c) vs
//! quakecore::sv_main_pure (D-HARNESS-4). The `sv` server state becomes an
//! explicit state struct on both sides; NUM_FOR_EDICT is replaced by an
//! ent_num parameter with the entity origin/mins/maxs passed directly;
//! Sys_Error becomes an exact-text errbuf the test bit-compares. The byte
//! layout comes from the shared MSG writers on both sides, so what is under
//! test is sv_main's usage: the datagram room checks, the write ordering,
//! the dir*16 clamp, the precache bounds, and the float/double promotion
//! points (`attenuation * 64.0` in double; the entity-center coord with the
//! float mins/maxs add).

use core::ffi::{c_char, c_int};
use quakecore::sv_main_pure::{SvMainState, SVM_ERRBUF, svm_model_index, svm_start_particle,
    svm_start_sound};

mod common;
use common::HUNK_LOCK;

#[repr(C)]
struct CSizebuf {
    allowoverflow: c_int,
    overflowed: c_int,
    data: *mut u8,
    maxsize: c_int,
    cursize: c_int,
}

/// Field order mirrors cref/sv_main_ref.c's svmain_state_t exactly (repr(C)).
#[repr(C)]
struct CState {
    datagram: CSizebuf,
    model_precache: [*mut c_char; 256],
    sound_precache: [*mut c_char; 256],
}

extern "C" {
    fn SVM_Init(st: *mut CState, buf: *mut u8, maxsize: c_int);
    fn SVM_PreFill(st: *mut CState, cursize: c_int, fill_byte: c_int);
    fn SVM_StartParticle(st: *mut CState, org: *const f32, dir: *const f32, color: c_int,
        count: c_int) -> c_int;
    fn SVM_StartSound(st: *mut CState, origin: *const f32, mins: *const f32, maxs: *const f32,
        ent_num: c_int, channel: c_int, sample: *const c_char, volume: c_int,
        attenuation: f32, errbuf: *mut c_char) -> c_int;
    fn SVM_ModelIndex(st: *mut CState, name: *const c_char, errbuf: *mut c_char) -> c_int;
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
    fn pick3(&mut self, lo: f32, hi: f32) -> [f32; 3] {
        [self.f32v(lo, hi), self.f32v(lo, hi), self.f32v(lo, hi)]
    }
}

fn c_errbuf_bytes(buf: &[u8; SVM_ERRBUF]) -> &[u8] {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(SVM_ERRBUF);
    &buf[..end]
}

/// A precache table with `n` occupied slots (indices 1..=n), backed by
/// CStrings that must outlive the states. Model slot 0 is the empty string
/// (vanilla SV_SpawnServer: `sv.model_precache[0] = pr_strings` — "no
/// model"); sound slot 0 stays NULL (SV_StartSound scans from 1).
struct Table {
    strings: Vec<std::ffi::CString>,
}
impl Table {
    fn build(n: usize, prefix: &str, rng: &mut Rng) -> Table {
        let mut strings = Vec::new();
        for i in 1..=n {
            // names vary in length to exercise strcmp paths
            let len = 1 + (rng.pick(24) as usize);
            let name = format!("{prefix}{i:03}{}", "x".repeat(len));
            strings.push(std::ffi::CString::new(name).unwrap());
        }
        Table { strings }
    }
    /// Slot i (1..=n) -> strings[i-1]; the caller handles slot 0 per convention.
    fn ptrs(&self) -> Vec<*mut c_char> {
        self.strings.iter().map(|s| s.as_ptr() as *mut c_char).collect()
    }
}

/// The `pr_strings` empty string (slot 0 of the model table).
static EMPTY: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();
fn empty_cstr() -> *mut c_char {
    EMPTY.get_or_init(|| std::ffi::CString::new("").unwrap()).as_ptr() as *mut c_char
}

fn fill_c_state(c: &mut CState, t_model: &Table, t_sound: &Table) {
    let mp = t_model.ptrs();
    let sp = t_sound.ptrs();
    for i in 0..256 {
        c.model_precache[i] = if i == 0 {
            empty_cstr()
        } else {
            mp.get(i - 1).copied().unwrap_or(core::ptr::null_mut())
        };
        c.sound_precache[i] = if i == 0 {
            core::ptr::null_mut()
        } else {
            sp.get(i - 1).copied().unwrap_or(core::ptr::null_mut())
        };
    }
}

fn fill_r_state(r: &mut SvMainState, t_model: &Table, t_sound: &Table) {
    let mp = t_model.ptrs();
    let sp = t_sound.ptrs();
    for i in 0..256 {
        r.model_precache[i] = if i == 0 {
            empty_cstr()
        } else {
            mp.get(i - 1).copied().unwrap_or(core::ptr::null_mut())
        };
        r.sound_precache[i] = if i == 0 {
            core::ptr::null_mut()
        } else {
            sp.get(i - 1).copied().unwrap_or(core::ptr::null_mut())
        };
    }
}

#[test]
fn start_particle_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x5E2_7A_1);
    let mut cbuf = [0u8; 4096];
    let mut rbuf = [0u8; 4096];
    let mut c = unsafe { core::mem::zeroed::<CState>() };
    unsafe { SVM_Init(&mut c, cbuf.as_mut_ptr(), 4096) };
    let mut r = SvMainState::new(&mut rbuf);

    for iter in 0..20_000u32 {
        // cursize: heavy on the room-check boundary (MAX_DATAGRAM-16 = 4080)
        let cursize = match rng.pick(6) {
            0 => 0,
            1 => 4080,
            2 => 4079,
            3 => 4081,
            4 => rng.pick(4097) as c_int,
            _ => rng.f32v(4000.0, 4096.0) as c_int,
        };
        let fill = (rng.pick(256)) as u8;
        unsafe {
            SVM_PreFill(&mut c, cursize, fill as c_int);
        }
        r.prefill(cursize, fill);

        let org = rng.pick3(-4096.0, 4096.0);
        let mut dir = rng.pick3(-16.0, 16.0);
        if rng.pick(4) == 0 {
            // clamp-boundary bias: dir*16 crosses 127 / -128
            let t = rng.pick(5);
            let i = rng.pick(3) as usize;
            dir[i] = match t {
                0 => 8.0,         // *16 = 128 -> clamp 127
                1 => 7.9375,      // *16 = 127 -> stays
                2 => -8.0,        // *16 = -128 -> stays
                3 => -8.0625,     // *16 = -129 -> clamp -128
                _ => 7.96875,     // *16 = 127.5 -> trunc 127
            };
        }
        let color = match rng.pick(8) {
            0 => 255,
            1 => 256, // byte wrap
            2 => -1,  // byte wrap
            _ => rng.pick(256) as c_int,
        };
        let count = match rng.pick(8) {
            0 => 0,
            1 => 255,
            2 => -1,
            _ => rng.pick(256) as c_int,
        };

        let cr = unsafe { SVM_StartParticle(&mut c, org.as_ptr(), dir.as_ptr(), color, count) };
        let rr = unsafe { svm_start_particle(&mut r, &org, &dir, color, count) };

        assert_eq!(cr != 0, rr, "particle drop mismatch at iter {iter}: cursize {cursize}");
        assert_eq!(
            c.datagram.cursize, r.datagram.cursize,
            "particle cursize at iter {iter}: cursize {cursize}"
        );
        assert_eq!(
            cbuf[..c.datagram.cursize as usize],
            rbuf[..r.datagram.cursize as usize],
            "particle bytes at iter {iter}: cursize {cursize} org {org:?} dir {dir:?} color {color} count {count}"
        );
    }
}

#[test]
fn start_sound_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x50E_1D_2);
    let mut cbuf = [0u8; 4096];
    let mut rbuf = [0u8; 4096];
    let mut c = unsafe { core::mem::zeroed::<CState>() };
    unsafe { SVM_Init(&mut c, cbuf.as_mut_ptr(), 4096) };
    let mut c_err = [0u8; SVM_ERRBUF];
    let mut r_err = [0u8; SVM_ERRBUF];

    for iter in 0..20_000u32 {
        let n_sound = rng.pick(257) as usize; // 0..=255 occupied slots
        let t_sound = Table::build(n_sound, "snd", &mut rng);
        fill_c_state(&mut c, &Table { strings: Vec::new() }, &t_sound);
        let mut r = SvMainState::new(&mut rbuf);
        fill_r_state(&mut r, &Table { strings: Vec::new() }, &t_sound);

        let cursize = match rng.pick(6) {
            0 => 0,
            1 => 4080,
            2 => 4079,
            3 => 4081,
            4 => rng.pick(4097) as c_int,
            _ => rng.f32v(4000.0, 4096.0) as c_int,
        };
        let fill = (rng.pick(256)) as u8;
        unsafe {
            SVM_PreFill(&mut c, cursize, fill as c_int);
        }
        r.prefill(cursize, fill);

        // sample: hit at a random occupied slot, or a miss
        let miss = match rng.pick(4) {
            0 => true,
            _ => false,
        };
        let sample_cstr = if !miss && n_sound > 0 {
            let k = 1 + rng.pick(n_sound as u32) as usize;
            t_sound.strings[k - 1].clone()
        } else {
            std::ffi::CString::new(format!("miss{:05}.wav", iter)).unwrap()
        };

        let volume = match rng.pick(8) {
            0 => -1,
            1 => 0,
            2 => 255,
            3 => 256, // Sys_Error path
            _ => rng.pick(256) as c_int,
        };
        let attenuation = match rng.pick(8) {
            0 => 0.0,
            1 => 1.0, // DEFAULT_SOUND_PACKET_ATTENUATION
            2 => 4.0,
            3 => 4.03125, // Sys_Error path
            4 => -0.5,    // Sys_Error path
            _ => rng.f32v(0.0, 4.0),
        };
        let channel = match rng.pick(6) {
            0 => -1, // Sys_Error path
            1 => 0,
            2 => 7,
            3 => 8, // Sys_Error path
            _ => rng.pick(8) as c_int,
        };
        let ent_num = rng.pick(2048) as c_int;
        // origin/mins/maxs with coord-truncation boundary bias (f*8)
        let mut origin = rng.pick3(-4096.0, 4096.0);
        let mut mins = rng.pick3(-64.0, 64.0);
        let mut maxs = rng.pick3(-64.0, 64.0);
        if rng.pick(2) == 0 {
            let i = rng.pick(3) as usize;
            mins[i] = (mins[i] * 8.0).round() / 8.0;
            maxs[i] = (maxs[i] * 8.0).round() / 8.0;
            origin[i] = (origin[i] * 8.0).round() / 8.0;
        }

        let cr = unsafe {
            SVM_StartSound(
                &mut c,
                origin.as_ptr(),
                mins.as_ptr(),
                maxs.as_ptr(),
                ent_num,
                channel,
                sample_cstr.as_ptr() as *const c_char,
                volume,
                attenuation,
                c_err.as_mut_ptr() as *mut c_char,
            )
        };
        let rr = unsafe {
            svm_start_sound(
                &mut r,
                &origin,
                &mins,
                &maxs,
                ent_num,
                channel,
                sample_cstr.as_ptr() as *const c_char,
                volume,
                attenuation,
                &mut r_err,
            )
        };

        assert_eq!(cr != 0, rr, "sound drop mismatch at iter {iter}");
        assert_eq!(
            c_err, r_err,
            "sound errbuf at iter {iter}: vol {volume} atten {attenuation} chan {channel} sample {:?} n_sound {n_sound}",
            c_err_bytes(&c_err)
        );
        assert_eq!(
            c.datagram.cursize, r.datagram.cursize,
            "sound cursize at iter {iter}"
        );
        assert_eq!(
            cbuf[..c.datagram.cursize as usize],
            rbuf[..r.datagram.cursize as usize],
            "sound bytes at iter {iter}: cursize {cursize} ent {ent_num} chan {channel} vol {volume} atten {attenuation} mins {mins:?} maxs {maxs:?}"
        );
    }

    fn c_err_bytes(buf: &[u8; SVM_ERRBUF]) -> &[u8] {
        c_errbuf_bytes(buf)
    }
}

#[test]
fn model_index_parity() {
    let _g = HUNK_LOCK.lock().unwrap();
    let mut rng = Rng::new(0x3B0DE1);
    let mut c = unsafe { core::mem::zeroed::<CState>() };
    let mut rbuf = [0u8; 4096];
    let mut c_err = [0u8; SVM_ERRBUF];
    let mut r_err = [0u8; SVM_ERRBUF];
    unsafe { SVM_Init(&mut c, rbuf.as_mut_ptr(), 4096) };

    // table occupancy sweep: empty, one, many, one-free-slot, full
    for &n_model in &[0usize, 1, 100, 255, 256] {
        let t_model = Table::build(n_model, "mdl", &mut rng);
        fill_c_state(&mut c, &t_model, &Table { strings: Vec::new() });
        let mut r = SvMainState::new(&mut rbuf);
        fill_r_state(&mut r, &t_model, &Table { strings: Vec::new() });

        // probes: hits at first/middle/last occupied slot, misses, empty, NULL
        let mut probes: Vec<(std::ffi::CString, bool)> = Vec::new();
        if n_model > 0 {
            probes.push((t_model.strings[0].clone(), true));
            probes.push((t_model.strings[n_model / 2].clone(), true));
            // the last SLOTTABLE string: MAX_MODELS slots (0..=255), slot 0 is
            // the empty string, so strings[255] (model #256) never fits
            probes.push((t_model.strings[(n_model - 1).min(254)].clone(), true));
        }
        probes.push((std::ffi::CString::new("nomap.bsp").unwrap(), false));
        probes.push((std::ffi::CString::new("").unwrap(), false));

        for (name, expect_hit) in probes {
            let cr = unsafe {
                SVM_ModelIndex(&mut c, name.as_ptr() as *const c_char, c_err.as_mut_ptr() as *mut c_char)
            };
            let rr = unsafe { svm_model_index(&mut r, name.as_ptr() as *const c_char, &mut r_err) };
            assert_eq!(
                cr, rr,
                "model index mismatch: n {n_model} name {expect_hit:?} {name:?} — C {cr} R {rr}"
            );
            assert_eq!(c_err, r_err, "model errbuf mismatch: n {n_model} name {name:?}");
            if expect_hit {
                assert!(
                    cr >= 0,
                    "hit must return its index, got {cr}: n {n_model} name {:?} slot1 {:?} slot2 {:?}",
                    name.to_str().unwrap(),
                    unsafe { c.model_precache[1] },
                    unsafe { c.model_precache[2] },
                );
            }
        }

        // the NULL-name probe (C: `!name` -> 0)
        let cr = unsafe { SVM_ModelIndex(&mut c, core::ptr::null(), c_err.as_mut_ptr() as *mut c_char) };
        let rr = unsafe { svm_model_index(&mut r, core::ptr::null(), &mut r_err) };
        assert_eq!(cr, 0);
        assert_eq!(rr, 0);
        assert_eq!(c_err, r_err);
    }

    // full-table miss must produce the exact Sys_Error text
    let t_full = Table::build(256, "mdl", &mut rng);
    fill_c_state(&mut c, &t_full, &Table { strings: Vec::new() });
    let mut r = SvMainState::new(&mut rbuf);
    fill_r_state(&mut r, &t_full, &Table { strings: Vec::new() });
    let miss = std::ffi::CString::new("missing.bsp").unwrap();
    let cr = unsafe {
        SVM_ModelIndex(&mut c, miss.as_ptr() as *const c_char, c_err.as_mut_ptr() as *mut c_char)
    };
    let rr = unsafe { svm_model_index(&mut r, miss.as_ptr() as *const c_char, &mut r_err) };
    assert_eq!(cr, -1);
    assert_eq!(rr, -1);
    assert_eq!(c_err, r_err);
    assert_eq!(
        c_err_bytes(&c_err),
        b"SV_ModelIndex: model missing.bsp not precached",
        "exact Sys_Error text"
    );

    fn c_err_bytes(buf: &[u8; SVM_ERRBUF]) -> &[u8] {
        c_errbuf_bytes(buf)
    }
}
