//! D-HARNESS-5: byte-exact parity between quakecore::clparse_pure (Rust) and
//! cref/cl_parse_ref.c (frozen C) for CL_ParseServerMessage.
//!
//! Both sides consume the same server-message bytes under identical inputs
//! (seed, shownet, signon, maxclients, ...) and emit a byte dump of the full
//! client parse state + capture stream. Every case asserts the two dumps are
//! byte-identical. Run with --test-threads=1 (HUNK_LOCK).

mod common;
use common::HUNK_LOCK;

use quakecore::clparse_pure::{run_and_dump, ClParseState};

use std::os::raw::{c_int, c_void};

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
    fn next_byte(&mut self) -> u8 {
        self.next_u32() as u8
    }
}

extern "C" {
    fn clp_new(seed: u32) -> *mut c_void;
    fn clp_free(handle: *mut c_void);
    fn clp_set_msg(handle: *mut c_void, data: *const u8, len: c_int);
    fn clp_set_shownet(handle: *mut c_void, v: f32);
    fn clp_set_signon(handle: *mut c_void, v: c_int);
    fn clp_set_maxclients(handle: *mut c_void, v: c_int);
    fn clp_set_standard_quake(handle: *mut c_void, v: c_int);
    fn clp_set_sv_active(handle: *mut c_void, v: c_int);
    fn clp_set_developer(handle: *mut c_void, v: c_int);
    fn clp_set_fail_model_at(handle: *mut c_void, v: c_int);
    fn clp_set_time(handle: *mut c_void, t: f64);
    fn clp_set_kick(handle: *mut c_void, roll: f32, pitch: f32, time: f32);
    fn clp_set_colormap(handle: *mut c_void, cm: *const u8);
    fn clp_set_demo(
        handle: *mut c_void,
        playback: c_int,
        recording: c_int,
        forcetrack: c_int,
    );
    fn clp_set_model_syn(handle: *mut c_void, slot: c_int, syn: c_int);
    fn clp_run(handle: *mut c_void) -> c_int;
    fn clp_dump(handle: *mut c_void, out: *mut u8, out_cap: c_int) -> c_int;
}

// ---- message builder (mirrors MSG_Write* wire format) ----

struct Msg {
    buf: Vec<u8>,
}

impl Msg {
    fn new() -> Msg {
        Msg { buf: Vec::new() }
    }
    fn byte(&mut self, b: u8) {
        self.buf.push(b);
    }
    fn push(&mut self, b: u8) {
        self.buf.push(b);
    }
    fn short(&mut self, v: i16) {
        self.buf.extend_from_slice(&(v as u16).to_le_bytes());
    }
    fn long(&mut self, v: i32) {
        self.buf.extend_from_slice(&(v as u32).to_le_bytes());
    }
    fn float(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    /// wire coord: short * (1/8)
    fn coord(&mut self, v: f32) {
        let s = (v * 8.0) as i16;
        self.short(s);
    }
    /// wire angle: char * (360/256)
    fn angle(&mut self, v: f32) {
        let c = ((v * (256.0 / 360.0)) as i8) as u8;
        self.buf.push(c);
    }
    fn string(&mut self, s: &str) {
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    fn bit_coord(&mut self, v: f32) {
        let b = ((v * 8.0) as i16) as u16;
        self.buf.push(b as u8);
        self.buf.push((b >> 8) as u8);
    }
}

// svc ids
const SVC_NOP: u8 = 1;
const SVC_DISCONNECT: u8 = 2;
const SVC_UPDATESTAT: u8 = 3;
const SVC_VERSION: u8 = 4;
const SVC_SETVIEW: u8 = 5;
const SVC_SOUND: u8 = 6;
const SVC_TIME: u8 = 7;
const SVC_PRINT: u8 = 8;
const SVC_STUFFTEXT: u8 = 9;
const SVC_SETANGLE: u8 = 10;
const SVC_SERVERINFO: u8 = 11;
const SVC_LIGHTSTYLE: u8 = 12;
const SVC_UPDATENAME: u8 = 13;
const SVC_UPDATEFRAGS: u8 = 14;
const SVC_CLIENTDATA: u8 = 15;
const SVC_STOPSOUND: u8 = 16;
const SVC_UPDATECOLORS: u8 = 17;
const SVC_PARTICLE: u8 = 18;
const SVC_DAMAGE: u8 = 19;
const SVC_SPAWNSTATIC: u8 = 20;
const SVC_SPAWNBASELINE: u8 = 22;
const SVC_TEMP_ENTITY: u8 = 23;
const SVC_SETPAUSE: u8 = 24;
const SVC_SIGNONNUM: u8 = 25;
const SVC_CENTERPRINT: u8 = 26;
const SVC_KILLEDMONSTER: u8 = 27;
const SVC_FOUNDSECRET: u8 = 28;
const SVC_SPAWNSTATICSOUND: u8 = 29;
const SVC_INTERMISSION: u8 = 30;
const SVC_FINALE: u8 = 31;
const SVC_CDTRACK: u8 = 32;
const SVC_SELLSCREEN: u8 = 33;
const SVC_CUTSCENE: u8 = 34;

// ---- per-case inputs ----

struct Inputs {
    seed: u32,
    shownet: f32,
    signon: c_int,
    maxclients: c_int,
    standard_quake: c_int,
    developer: c_int,
    fail_model_at: c_int,
    time: f64,
    kick_roll: f32,
    kick_pitch: f32,
    kick_time: f32,
    demo: (c_int, c_int, c_int), // (playback, recording, forcetrack)
    model_syn: Vec<(c_int, c_int)>,
}

impl Inputs {
    fn default(seed: u32) -> Inputs {
        Inputs {
            seed,
            shownet: 0.0,
            signon: 0,
            maxclients: 0,
            standard_quake: 1,
            developer: 0,
            fail_model_at: -1,
            time: 0.0,
            kick_roll: 0.0,
            kick_pitch: 0.0,
            kick_time: 0.0,
            demo: (0, 0, -1),
            model_syn: Vec::new(),
        }
    }
}

/// deterministic colormap fill (16384 bytes), identical bytes handed to both sides
fn make_colormap(seed: u32) -> Vec<u8> {
    let mut r = Rng::new(seed as u64);
    (0..16384u32).map(|_| r.next_byte()).collect()
}

fn apply_inputs_rust(st: &mut ClParseState, inp: &Inputs, msg: &[u8], colormap: &[u8]) {
    st.msg[..msg.len()].copy_from_slice(msg);
    st.msg_len = msg.len();
    st.cl_shownet = inp.shownet;
    st.signon = inp.signon;
    st.maxclients = inp.maxclients;
    st.standard_quake = inp.standard_quake;
    st.developer = inp.developer;
    st.fail_model_at = inp.fail_model_at;
    st.time = inp.time;
    st.v_kickroll = inp.kick_roll;
    st.v_kickpitch = inp.kick_pitch;
    st.v_kicktime = inp.kick_time;
    st.demoplayback = inp.demo.0;
    st.demorecording = inp.demo.1;
    st.forcetrack = inp.demo.2;
    st.vid_colormap.copy_from_slice(colormap);
    for (slot, syn) in &inp.model_syn {
        st.model_syn[*slot as usize] = *syn;
    }
}

fn run_case(name: &str, inp: &Inputs, msg: &[u8]) {
    let _lock = HUNK_LOCK.lock().unwrap();
    let colormap = make_colormap(inp.seed);

    // ---- Rust side ----
    let mut st = ClParseState::new(inp.seed);
    apply_inputs_rust(&mut st, inp, msg, &colormap);
    let rust_dump = unsafe { run_and_dump(&mut st) };
    // D-HARNESS-5 probe: expose the pool counters for the failing cases
    if std::env::var("QRM_PARITY_PROBE").is_ok() {
        eprintln!(
            "[probe {}] ne={} ns={} mtime={:?} e5: mt={} fl={} mo0={:?} a0={:?} model={}",
            name,
            st.num_entities,
            st.num_statics,
            st.mtime,
            st.ents[5].msgtime,
            st.ents[5].forcelink,
            st.ents[5].msg_origins[0],
            st.ents[5].msg_angles[0],
            st.ents[5].model,
        );
    }

    // ---- C side ----
    unsafe {
        let h = clp_new(inp.seed);
        assert!(!h.is_null(), "{}: clp_new failed", name);
        clp_set_msg(h, msg.as_ptr(), msg.len() as c_int);
        clp_set_shownet(h, inp.shownet);
        clp_set_signon(h, inp.signon);
        clp_set_maxclients(h, inp.maxclients);
        clp_set_standard_quake(h, inp.standard_quake);
        clp_set_sv_active(h, 0);
        clp_set_developer(h, inp.developer);
        clp_set_fail_model_at(h, inp.fail_model_at);
        clp_set_time(h, inp.time);
        clp_set_kick(h, inp.kick_roll, inp.kick_pitch, inp.kick_time);
        clp_set_colormap(h, colormap.as_ptr());
        clp_set_demo(h, inp.demo.0, inp.demo.1, inp.demo.2);
        for (slot, syn) in &inp.model_syn {
            clp_set_model_syn(h, *slot, *syn);
        }
        let rc = clp_run(h);
        assert!(
            (0..=3).contains(&rc),
            "{}: clp_run rc {} (expected an ERR kind)",
            name,
            rc
        );
        let mut c_dump = vec![0u8; 1 << 22];
        let n = clp_dump(h, c_dump.as_mut_ptr(), c_dump.len() as c_int);
        assert!(n > 0, "{}: clp_dump rc {}", name, n);
        c_dump.truncate(n as usize);
        clp_free(h);
        if rust_dump != c_dump {
            // D-HARNESS-5 debug: leave both dumps on disk for byte-level diffing
            let _ = std::fs::write(
                format!("/tmp/qrm_parity_{}.rust.bin", name),
                &rust_dump,
            );
            let _ = std::fs::write(format!("/tmp/qrm_parity_{}.c.bin", name), &c_dump);
        }
        assert_eq!(
            rust_dump,
            c_dump,
            "{}: dumps differ (rust {} bytes, c {} bytes)",
            name,
            rust_dump.len(),
            c_dump.len()
        );
    }
}

// ---- fixtures ----

/// serverinfo: version, maxclients 8, gametype, levelname, models + sounds, NP
fn msg_serverinfo_full(seed: u32) -> Vec<u8> {
    let mut m = Msg::new();    m.push(SVC_VERSION);
    m.long(15);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.push(8); // maxclients
    m.push(0); // gametype
    m.string("e1m1");
    // models (plain NUL-terminated names, vanilla serverinfo format)
    m.string("maps/e1m1.bsp");
    m.string("progs/armor.mdl");
    m.byte(0); // end of model list
    // sounds
    m.string("weapons/shotgun.wav");
    m.byte(0); // end of sound list
    // entity updates: 1 update with U_MOREBITS
    let mut r = Rng::new(seed as u64);
    let _ = r.next_u32();
    m.push(SVC_SPAWNBASELINE);
    m.short(1);
    m.byte(1); // modelindex 1
    m.byte(0);
    m.byte(0);
    m.byte(0);
    m.coord(100.0);
    m.coord(200.0);
    m.coord(300.0);
    m.angle(10.0);
    m.angle(20.0);
    m.angle(30.0);
    m.push(SVC_SIGNONNUM);
    m.byte(2);
    m.push(SVC_NOP);
    m.buf
}

fn msg_serverinfo_badmaxclients() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(17); // maxclients out of range
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(0);
    m.push(SVC_NOP);
    m.buf
}

fn msg_serverinfo_badversion() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SERVERINFO);
    m.long(14); // wrong protocol
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(0);
    m.push(SVC_NOP);
    m.buf
}

/// fast update: all entity-state bit combos
fn msg_fast_update_full() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    // fast update: the low 7 bits of the cmd byte ARE the first U_ bits byte
    // (vanilla: bits = cmd & 127; MOREBITS pulls one more byte for bits 8-14)
    m.push(128 | 0x5F); // MOREBITS|ORIGIN1|ORIGIN2|ORIGIN3|ANGLE2|FRAME
    m.byte(0x74); // bits 8-14: MODEL|SKIN|EFFECTS|LONGENTITY
    m.short(5); // U_LONGENTITY
    m.byte(3); // U_MODEL
    m.byte(7); // U_FRAME
    m.byte(2); // U_SKIN
    m.byte(9); // U_EFFECTS
    m.coord(1.0); // U_ORIGIN1
    m.coord(2.0); // U_ORIGIN2
    m.angle(45.0); // U_ANGLE2 (read between ORIGIN2 and ORIGIN3)
    m.coord(3.0); // U_ORIGIN3
    m.push(SVC_NOP);
    m.buf
}

fn msg_fast_update_nolerp_and_colormap() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(128 | 9);
    let bits = (1 << 5) | (1 << 11); // NOLERP | COLORMAP
    m.byte(bits as u8);
    m.byte(4); // colormap
    m.byte(1); // angle1
    m.byte(3); // angle3
    m.byte(2); // frame
    m.push(SVC_NOP);
    m.buf
}

fn msg_update_st_rand_model() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(128 | 2);
    let bits = (1 << 0) | (1 << 10); // MOREBITS | MODEL
    m.byte(bits as u8);
    m.byte(0); // modelindex 0 -> ST_RAND
    m.byte(1); // angle1
    m.push(SVC_NOP);
    m.buf
}

fn msg_update_bad_modelnum() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(128 | 3);
    let bits = (1 << 0) | (1 << 10);
    m.byte(bits as u8);
    m.byte(200); // modelindex 200 -> out of range
    m.byte(1); // angle1
    m.push(SVC_NOP);
    m.buf
}

fn msg_clientdata_full() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_CLIENTDATA);
    let bits = (1 << 0) // VIEWHEIGHT
        | (1 << 1) // IDEALPITCH
        | (1 << 2) // PUNCH1
        | (1 << 5) // VELOCITY1
        | (1 << 10) // ONGROUND
        | (1 << 11) // INWATER
        | (1 << 12) // WEAPONFRAME
        | (1 << 13) // ARMOR
        | (1 << 14); // WEAPON
    m.byte(bits as u8);
    m.byte(22); // viewheight
    m.byte(10); // idealpitch
    m.byte(3); // punchangle x
    m.byte((-2i8) as u8); // punchangle z
    m.short(150); // velocity[0]
    m.short(-40); // velocity[1]
    m.byte(5); // weaponframe
    m.long(77); // armor
    m.byte(4); // weapon
    m.push(SVC_NOP);
    m.buf
}

fn msg_clientdata_items_flash() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_CLIENTDATA);
    let bits = (1 << 4) | (1 << 7) | (1 << 8) | (1 << 9); // ITEMS (bits 4..=9)
    m.byte(bits as u8);
    m.long(0x00FF); // items
    m.byte(1); // item bits 1 flash
    m.byte(0); // item bits 2 flash
    m.byte(1); // item bits 3 flash
    m.byte(0); // item bits 4 flash
    m.push(SVC_NOP);
    m.buf
}

fn msg_damage() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_DAMAGE);
    m.byte(60); // armor
    m.byte(30); // blood
    m.coord(10.0);
    m.coord(20.0);
    m.coord(30.0);
    m.push(SVC_NOP);
    m.buf
}

fn msg_damage_blood_only() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_DAMAGE);
    m.byte(0); // armor
    m.byte(45); // blood
    m.coord(-1.0);
    m.coord(0.0);
    m.coord(2.0);
    m.push(SVC_NOP);
    m.buf
}

fn msg_particle_255() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_PARTICLE);
    m.coord(1.5);
    m.coord(2.5);
    m.coord(3.5);
    for _ in 0..3 {
        m.byte(0x40); // dir
    }
    m.byte(200); // count
    m.byte(15); // color
    m.buf
}

fn msg_particle_normal() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_PARTICLE);
    m.coord(-2.0);
    m.coord(0.0);
    m.coord(4.0);
    for i in 0..3 {
        m.byte(3 + i);
    }
    m.byte(12);
    m.byte(200);
    m.buf
}

fn msg_scoreboard_arm(seed: u32) -> Vec<u8> {
    let _ = seed;
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO); // to set maxclients
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(0);
    m.push(SVC_UPDATENAME);
    m.byte(3);
    m.string("player3");
    m.push(SVC_UPDATEFRAGS);
    m.byte(3);
    m.short(-17);
    m.push(SVC_UPDATECOLORS);
    m.byte(3);
    m.byte(0x14); // top=1, bottom=4
    m.push(SVC_NOP);
    m.buf
}

fn msg_lightstyle_normal() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_LIGHTSTYLE);
    m.byte(3);
    m.string("az");
    m.push(SVC_NOP);
    m.buf
}

fn msg_sound_all_fields() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(1);
    m.string("weapons/shotgun.wav");
    m.byte(0);
    m.push(SVC_SOUND);
    m.byte(1 | 2 | 4 | 8 | 16); // VOLUME | ATTENUATION | ENTITY | CHANNEL | ENTITY_SHORT?
    m.byte(1); // sound_num
    m.byte(200); // volume
    m.byte(2); // attenuation
    m.short(300); // entity
    m.byte(1); // channel
    m.coord(5.0);
    m.coord(6.0);
    m.coord(7.0);
    m.push(SVC_NOP);
    m.buf
}

fn msg_sound_no_channel() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(1);
    m.string("weapons/shotgun.wav");
    m.byte(0);
    m.push(SVC_SOUND);
    m.byte(1 | 2 | 4); // VOLUME | ATTENUATION | ENTITY
    m.byte(1);
    m.byte(255);
    m.byte(1);
    m.short(12);
    m.coord(1.0);
    m.coord(2.0);
    m.coord(3.0);
    m.push(SVC_NOP);
    m.buf
}

fn msg_sound_big_ent() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(0);
    m.byte(1);
    m.string("weapons/shotgun.wav");
    m.byte(0);
    m.push(SVC_SOUND);
    m.byte(1 | 4); // VOLUME | ENTITY
    m.byte(1);
    m.byte(100);
    m.short(5000); // entity > MAX_EDICTS
    m.push(SVC_NOP);
    m.buf
}

fn msg_static_and_staticsound() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(1);
    m.string("progs/torch.mdl");
    m.byte(0);
    m.byte(1);
    m.string("ambience/fire1.wav");
    m.byte(0);
    m.push(SVC_SPAWNSTATIC);
    m.byte(1); // modelindex
    m.byte(2); // frame
    m.byte(3); // colormap
    m.byte(0); // skin
    m.coord(11.0);
    m.coord(22.0);
    m.coord(33.0);
    m.angle(0.0);
    m.angle(90.0);
    m.angle(180.0);
    m.push(SVC_SPAWNSTATICSOUND);
    m.byte(1);
    m.coord(1.0);
    m.coord(2.0);
    m.coord(3.0);
    m.byte(180);
    m.byte(2);
    m.push(SVC_NOP);
    m.buf
}

fn msg_signon_sequence() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(1);
    m.push(SVC_NOP);
    m.push(SVC_SIGNONNUM);
    m.byte(2);
    m.push(SVC_NOP);
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_NOP);
    m.push(SVC_SIGNONNUM);
    m.byte(4);
    m.push(SVC_NOP);
    m.buf
}

fn msg_misc_small_arms() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_TIME);
    m.float(3.25);
    m.push(SVC_CDTRACK);
    m.byte(5);
    m.byte(7);
    m.push(SVC_SETPAUSE);
    m.byte(1);
    m.push(SVC_SETPAUSE);
    m.byte(0);
    m.push(SVC_KILLEDMONSTER);
    m.push(SVC_KILLEDMONSTER);
    m.push(SVC_FOUNDSECRET);
    m.push(SVC_UPDATESTAT);
    m.byte(0);
    m.long(95);
    m.push(SVC_UPDATESTAT);
    m.byte(10);
    m.long(3);
    m.push(SVC_NOP);
    m.buf
}

fn msg_intermission_finale_cutscene() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SERVERINFO);
    m.long(15);
    m.byte(8);
    m.push(0);
    m.string("e1m1");
    m.byte(1);
    m.string("maps/e1m1.bsp");
    m.byte(0);
    m.byte(0);
    m.push(SVC_INTERMISSION);
    m.push(SVC_FINALE);
    m.string("the end");
    m.push(SVC_CUTSCENE);
    m.string("cutscene text");
    m.push(SVC_NOP);
    m.buf
}

fn msg_cvars_and_setangle_stufftext() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_SETANGLE);
    m.angle(10.0);
    m.angle(20.0);
    m.angle(30.0);
    m.push(SVC_STUFFTEXT);
    m.string("impulse 7\n");
    m.push(SVC_NOP);
    m.buf
}

fn msg_disconnect_endgame() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_DISCONNECT);
    m.push(SVC_NOP);
    m.buf
}

fn msg_illegible_cmd() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(35); // valid byte, illegal cmd (svc_strings[35] exists but cmd 35 is illegal)
    m.push(SVC_NOP);
    m.buf
}

fn msg_illegible_cmd_90() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(90); // > 35, no svc_strings entry
    m.push(SVC_NOP);
    m.buf
}

fn msg_truncated_updatestat() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_UPDATESTAT);
    m.byte(0);
    // long missing -> truncated stream -> badread
    m.buf
}

fn msg_truncated_clientdata() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_CLIENTDATA);
    m.byte((1 << 14) as u8); // WEAPON bit set, no byte follows
    m.buf
}

fn msg_entitynum_out_of_range() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(128 | 5);
    let bits = (1 << 0) | (1 << 14); // MOREBITS | LONGENTITY
    m.byte(bits as u8);
    m.short(3000); // entity out of range
    m.byte(1); // angle1
    m.push(SVC_NOP);
    m.buf
}

fn msg_shownet_mix() -> Vec<u8> {
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(3);
    m.push(SVC_TIME);
    m.float(1.5);
    m.push(SVC_PARTICLE);
    m.coord(1.0);
    m.coord(2.0);
    m.coord(3.0);
    m.byte(1);
    m.byte(2);
    m.byte(3);
    m.byte(4);
    m.byte(5);
    m.push(SVC_NOP);
    m.buf
}

fn msg_signon_stale() -> Vec<u8> {
    // parsed with signon already at 3 -> "signon 2 when at 3" warn path
    let mut m = Msg::new();
    m.push(SVC_SIGNONNUM);
    m.byte(2);
    m.push(SVC_NOP);
    m.buf
}

// ---- the cases ----

#[test]
fn d_harness5_parity() {
    let cases: Vec<(&str, Inputs, Vec<u8>)> = vec![        ("serverinfo_full", Inputs::default(0x3B0DE1), msg_serverinfo_full(0x3B0DE1)),
        ("serverinfo_badmaxclients", Inputs::default(11), msg_serverinfo_badmaxclients()),
        ("serverinfo_badversion", Inputs::default(12), msg_serverinfo_badversion()),
        ("fast_update_full", Inputs::default(21), msg_fast_update_full()),
        ("fast_update_nolerp_colormap", Inputs::default(22), msg_fast_update_nolerp_and_colormap()),
        ("update_st_rand", Inputs::default(23), msg_update_st_rand_model()),
        ("update_bad_modelnum", Inputs::default(24), msg_update_bad_modelnum()),
        ("clientdata_full", Inputs::default(31), msg_clientdata_full()),
        ("clientdata_items_flash", Inputs::default(32), msg_clientdata_items_flash()),
        ("damage_mixed", Inputs::default(41), msg_damage()),
        ("damage_blood_only", Inputs::default(42), msg_damage_blood_only()),
        ("particle_255", Inputs::default(51), msg_particle_255()),
        ("particle_normal", Inputs::default(52), msg_particle_normal()),
        ("scoreboard_arm", Inputs::default(61), msg_scoreboard_arm(61)),
        ("lightstyle_normal", Inputs::default(71), msg_lightstyle_normal()),
        ("sound_all_fields", Inputs::default(81), msg_sound_all_fields()),
        ("sound_no_channel", Inputs::default(82), msg_sound_no_channel()),
        ("sound_big_ent", Inputs::default(83), msg_sound_big_ent()),
        ("static_and_staticsound", Inputs::default(91), msg_static_and_staticsound()),
        ("signon_sequence", Inputs::default(101), msg_signon_sequence()),
        ("misc_small_arms", Inputs::default(111), msg_misc_small_arms()),
        ("intermission_finale_cutscene", Inputs::default(121), msg_intermission_finale_cutscene()),
        ("cvars_setangle_stufftext", Inputs::default(131), msg_cvars_and_setangle_stufftext()),
        ("disconnect_endgame", Inputs::default(141), msg_disconnect_endgame()),
        ("illegible_cmd_35", Inputs::default(151), msg_illegible_cmd()),
        ("illegible_cmd_90", Inputs::default(152), msg_illegible_cmd_90()),
        ("truncated_updatestat", Inputs::default(161), msg_truncated_updatestat()),
        ("truncated_clientdata", Inputs::default(162), msg_truncated_clientdata()),
        ("entitynum_out_of_range", Inputs::default(171), msg_entitynum_out_of_range()),
        ("signon_stale", {
            let mut i = Inputs::default(181);
            i.signon = 3;
            i
        }, msg_signon_stale()),
        ("shownet1_mix", {
            let mut i = Inputs::default(191);
            i.shownet = 1.0;
            i
        }, msg_shownet_mix()),
        ("shownet2_mix", {
            let mut i = Inputs::default(192);
            i.shownet = 2.0;
            i
        }, msg_shownet_mix()),
        ("developer_dprintf", {
            let mut i = Inputs::default(201);
            i.developer = 1;
            i
        }, msg_serverinfo_full(201)),
        ("mod_fail_fixture", {
            let mut i = Inputs::default(211);
            i.fail_model_at = 1;
            i
        }, msg_serverinfo_full(211)),
    ];

    // ClParseState is ~760KB on the stack; run the loop on a big-stack thread.
    let handle = std::thread::Builder::new()
       .stack_size(64 * 1024 * 1024)
       .spawn(move || {
           for (name, inp, msg) in &cases {
               run_case(name, inp, msg);
           }
       })
       .unwrap();
    handle.join().unwrap();
    }
