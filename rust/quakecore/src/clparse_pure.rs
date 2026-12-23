//! Pure-state port of the client network message parser for the differential
//! harness — diff baseline cref/cl_parse_ref.c (D-HARNESS-5). Same discipline
//! as sv_main_pure.rs / sv_user_pure.rs: every global the parser touches
//! becomes a field of `ClParseState`, every engine side effect (S_/R_/V_/
//! Sbar_/CDAudio_/SCR_/Cbuf_/MQ_ services, Host_Error/EndGame/Sys_Error)
//! becomes a capture record in `cap`, and the MSG cursor is the same pure
//! `crate::msg` readers the engine path validates with msg_parity.
//!
//! The logic mirrors rust/quakecore/src/cl_parse.rs exactly, INCLUDING the
//! documented D-CL-* deviations (warn-and-skip where the 1996 C Host_Error'd
//! or read out of bounds) — cref/cl_parse_ref.c is the vanilla C verbatim
//! with only the impure edges renamed, so:
//!   - streams where vanilla C and the port are defined-identical must
//!     produce byte-identical dumps (valid-input parity, plus the clean
//!     error paths both sides share: badread loop-top, illegible cmd);
//!   - streams where the port deliberately deviates are asserted per side
//!     against the exact texts in DEVIATIONS.md (the hostile-server replay
//!     the audit deferred — now executable).
//!
//! Determinism notes:
//! - `rand()` (ST_RAND syncbase) is a shared xorshift32 seeded by the test,
//!   identical on both sides — libc rand differs per platform and would make
//!   syncbase unreproducible; syncbase only phases cosmetic torch animation.
//! - `Sys_FloatTime`/`NET_SendMessage`/`CL_GetMessage` edges are unreachable:
//!   fixtures run with sv.active (keepalive early-return) and no demo I/O.
//! - svc_temp_entity's CL_ParseTEnt is captured as a no-consume stub on both
//!   sides (its 700-line body is out of scope for v1); fixtures avoid it.

#![allow(non_snake_case, non_upper_case_globals)]

use crate::math::{AngleVectors, VectorNormalize, _DotProduct};
use crate::msg::{read_angle, read_byte, read_char, read_coord, read_float, read_long,
    read_short, read_string};
use core::ffi::c_int;

pub const PROTOCOL_VERSION: c_int = 15;
pub const SIGNONS: c_int = 4;
pub const MAX_MODELS: usize = 256;
pub const MAX_SOUNDS: usize = 256;
pub const MAX_QPATH: usize = 64;
pub const MAX_SCOREBOARD: usize = 16;
pub const MAX_SCOREBOARDNAME: usize = 32;
pub const MAX_EDICTS: c_int = 2048;
pub const MAX_STATIC_ENTITIES: usize = 1024;
pub const MAX_LIGHTSTYLES: usize = 64;
pub const MAX_CL_STATS: usize = 32;
pub const DEFAULT_VIEWHEIGHT: f32 = 22.0;
pub const DEFAULT_SOUND_PACKET_VOLUME: c_int = 255;
pub const DEFAULT_SOUND_PACKET_ATTENUATION: f32 = 1.0;
pub const VID_GRADES: usize = 64;
pub const COLORMAP_BYTES: usize = VID_GRADES * 256; // 16384
pub const TOP_RANGE: usize = 16;
pub const BOTTOM_RANGE: usize = 96;
pub const ST_RAND: c_int = 1;
pub const CLP_ERRBUF: usize = 160;
pub const MSG_BUF: usize = 8192;
pub const STRING_BUF: usize = 2048;

// update bits (U_*)
const U_MOREBITS: c_int = 1 << 0;
const U_ORIGIN1: c_int = 1 << 1;
const U_ORIGIN2: c_int = 1 << 2;
const U_ORIGIN3: c_int = 1 << 3;
const U_ANGLE2: c_int = 1 << 4;
const U_NOLERP: c_int = 1 << 5;
const U_FRAME: c_int = 1 << 6;
const U_ANGLE1: c_int = 1 << 8;
const U_ANGLE3: c_int = 1 << 9;
const U_MODEL: c_int = 1 << 10;
const U_COLORMAP: c_int = 1 << 11;
const U_SKIN: c_int = 1 << 12;
const U_EFFECTS: c_int = 1 << 13;
const U_LONGENTITY: c_int = 1 << 14;

// clientdata bits (SU_*)
const SU_VIEWHEIGHT: c_int = 1 << 0;
const SU_IDEALPITCH: c_int = 1 << 1;
const SU_PUNCH1: c_int = 1 << 2;
const SU_VELOCITY1: c_int = 1 << 5;
const SU_ONGROUND: c_int = 1 << 10;
const SU_INWATER: c_int = 1 << 11;
const SU_WEAPONFRAME: c_int = 1 << 12;
const SU_ARMOR: c_int = 1 << 13;
const SU_WEAPON: c_int = 1 << 14;

// sound bits
const SND_VOLUME: c_int = 1 << 0;
const SND_ATTENUATION: c_int = 1 << 1;

// stats indices
const STAT_HEALTH: usize = 0;
const STAT_WEAPON: usize = 2;
const STAT_AMMO: usize = 3;
const STAT_ARMOR: usize = 4;
const STAT_WEAPONFRAME: usize = 5;
const STAT_SHELLS: usize = 6;
const STAT_ACTIVEWEAPON: usize = 10;
const STAT_SECRETS: usize = 13;
const STAT_MONSTERS: usize = 14;

// svc_* server commands
const SVC_NOP: c_int = 1;
const SVC_DISCONNECT: c_int = 2;
const SVC_UPDATESTAT: c_int = 3;
const SVC_VERSION: c_int = 4;
const SVC_SETVIEW: c_int = 5;
const SVC_SOUND: c_int = 6;
const SVC_TIME: c_int = 7;
const SVC_PRINT: c_int = 8;
const SVC_STUFFTEXT: c_int = 9;
const SVC_SETANGLE: c_int = 10;
const SVC_SERVERINFO: c_int = 11;
const SVC_LIGHTSTYLE: c_int = 12;
const SVC_UPDATENAME: c_int = 13;
const SVC_UPDATEFRAGS: c_int = 14;
const SVC_CLIENTDATA: c_int = 15;
const SVC_STOPSOUND: c_int = 16;
const SVC_UPDATECOLORS: c_int = 17;
const SVC_PARTICLE: c_int = 18;
const SVC_DAMAGE: c_int = 19;
const SVC_SPAWNSTATIC: c_int = 20;
const SVC_SPAWNBASELINE: c_int = 22;
const SVC_TEMP_ENTITY: c_int = 23;
const SVC_SETPAUSE: c_int = 24;
const SVC_SIGNONNUM: c_int = 25;
const SVC_CENTERPRINT: c_int = 26;
const SVC_KILLEDMONSTER: c_int = 27;
const SVC_FOUNDSECRET: c_int = 28;
const SVC_SPAWNSTATICSOUND: c_int = 29;
const SVC_INTERMISSION: c_int = 30;
const SVC_FINALE: c_int = 31;
const SVC_CDTRACK: c_int = 32;
const SVC_SELLSCREEN: c_int = 33;
const SVC_CUTSCENE: c_int = 34;

const SRC_COMMAND: c_int = 1;

// capture tags (shared with cref/cl_parse_ref.c — keep in sync)
pub const CAP_S_STARTSOUND: u8 = 1;
pub const CAP_S_STOPSOUND: u8 = 2;
pub const CAP_S_STATICSOUND: u8 = 3;
pub const CAP_S_TOUCHSOUND: u8 = 4;
pub const CAP_S_BEGINPREC: u8 = 5;
pub const CAP_S_ENDPREC: u8 = 6;
pub const CAP_S_PRECACHE: u8 = 7;
pub const CAP_MOD_TOUCH: u8 = 8;
pub const CAP_MOD_FORNAME: u8 = 9;
pub const CAP_R_NEWMAP: u8 = 10;
pub const CAP_R_ADDEFRAG: u8 = 11;
pub const CAP_R_PARTICLE: u8 = 12;
pub const CAP_PRINT: u8 = 13;
pub const CAP_DPRINT: u8 = 14;
pub const CAP_CENTERPRINT: u8 = 15;
pub const CAP_STUFFTEXT: u8 = 16;
pub const CAP_CMDEXEC: u8 = 17;
pub const CAP_SBAR_CHANGED: u8 = 18;
pub const CAP_CD_PLAY: u8 = 19;
pub const CAP_CD_PAUSE: u8 = 20;
pub const CAP_CD_RESUME: u8 = 21;
pub const CAP_VID_PAUSE: u8 = 22;
pub const CAP_SIGNONREPLY: u8 = 23;
pub const CAP_DMG_HAPTIC: u8 = 24;
pub const CAP_WEAPON_HAPTIC: u8 = 25;
pub const CAP_MQ_OCC: u8 = 26;
pub const CAP_MQ_INTERMISSION: u8 = 27;
pub const CAP_HUNK_ALLOC: u8 = 28;
pub const CAP_HUNK_CHECK: u8 = 29;
pub const CAP_TENT: u8 = 30;
pub const CAP_CLEARSTATE: u8 = 31;

// error kinds (err_kind field)
pub const ERR_NONE: u8 = 0;
pub const ERR_HOST_ERROR: u8 = 1;
pub const ERR_ENDGAME: u8 = 2;
pub const ERR_SYS_ERROR: u8 = 3;

/// sizeof(scoreboard_t) per src/core/client.h: name[32] + entertime float +
/// frags int + colors int + translations[VID_GRADES*256].
pub const SCOREBOARD_SIZE: usize = 32 + 4 + 4 + 4 + 64 * 256;

pub const SVC_STRINGS: [&[u8]; 35] = [
    b"svc_bad\0", b"svc_nop\0", b"svc_disconnect\0", b"svc_updatestat\0", b"svc_version\0",
    b"svc_setview\0", b"svc_sound\0", b"svc_time\0", b"svc_print\0", b"svc_stufftext\0",
    b"svc_setangle\0", b"svc_serverinfo\0", b"svc_lightstyle\0", b"svc_updatename\0",
    b"svc_updatefrags\0", b"svc_clientdata\0", b"svc_stopsound\0", b"svc_updatecolors\0",
    b"svc_particle\0", b"svc_damage\0", b"svc_spawnstatic\0", b"OBSOLETE svc_spawnbinary\0",
    b"svc_spawnbaseline\0", b"svc_temp_entity\0", b"svc_setpause\0", b"svc_signonnum\0",
    b"svc_centerprint\0", b"svc_killedmonster\0", b"svc_foundsecret\0", b"svc_spawnstaticsound\0",
    b"svc_intermission\0", b"svc_finale\0", b"svc_cdtrack\0", b"svc_sellscreen\0",
    b"svc_cutscene\0",
];

#[derive(Clone, Copy, PartialEq)]
pub struct EntityState {
    pub origin: [f32; 3],
    pub angles: [f32; 3],
    pub modelindex: i32,
    pub frame: i32,
    pub colormap: i32,
    pub skin: i32,
    pub effects: i32,
}

/// entity_t fields the parser touches; `model` is the precache INDEX
/// (-1 = NULL) instead of a pointer.
#[derive(Clone, Copy)]
pub struct EntState {
    pub forcelink: i32,
    pub baseline: EntityState,
    pub msgtime: f64,
    pub msg_origins: [[f32; 3]; 2],
    pub origin: [f32; 3],
    pub msg_angles: [[f32; 3]; 2],
    pub angles: [f32; 3],
    pub model: i32, // -1 = NULL
    pub frame: i32,
    pub syncbase: f32,
    pub colormap: i32, // 0 = vid.colormap, else 1+scores index
    pub effects: i32,
    pub skinnum: i32,
}

pub struct Scoreboard {
    pub name: [u8; MAX_SCOREBOARDNAME],
    pub frags: i32,
    pub colors: u32,
    pub translations: [u8; COLORMAP_BYTES],
}

/// The client/parser state: every global cl_parse.c touches, made explicit.
pub struct ClParseState {
    // message cursor (the shared pure readers operate on these)
    pub msg: [u8; MSG_BUF],
    pub msg_len: usize,
    pub pos: i32,
    pub badread: bool,
    string_scratch: [u8; STRING_BUF],

    // cl (client_state_t subset)
    pub maxclients: i32,
    pub gametype: i32,
    pub levelname: [u8; 40],
    pub scores: [Scoreboard; MAX_SCOREBOARD],
    pub stats: [i32; MAX_CL_STATS],
    pub items: i32,
    pub item_gettime: [f32; 32],
    pub faceanimtime: f32,
    pub cshift_percent: i32,   // cshifts[CSHIFT_DAMAGE].percent
    pub cshift_dest: [i32; 3], // cshifts[CSHIFT_DAMAGE].destcolor (int[3] in C)
    pub mtime: [f64; 2],
    pub time: f64,
    pub paused: i32,
    pub onground: i32,
    pub inwater: i32,
    pub viewentity: i32,
    pub viewangles: [f32; 3],
    pub viewheight: f32,
    pub idealpitch: f32,
    pub punchangle: [f32; 3],
    pub mvelocity: [[f32; 3]; 2],
    pub cdtrack: i32,
    pub looptrack: i32,
    pub intermission: i32,
    pub completed_time: i32,
    pub worldmodel: i32, // -1 = NULL
    pub num_statics: i32,

    // cls (client_static_t subset)
    pub signon: i32,
    pub demoplayback: i32,
    pub demorecording: i32,
    pub forcetrack: i32,

    // pools
    pub num_entities: i32,
    pub ents: [EntState; MAX_EDICTS as usize],
    pub statics: [EntState; MAX_STATIC_ENTITIES],

    // lightstyles
    pub ls_map: [[u8; 64]; MAX_LIGHTSTYLES],
    pub ls_len: [i32; MAX_LIGHTSTYLES],

    // vid
    pub vid_colormap: [u8; COLORMAP_BYTES],
    pub recalc_refdef: i32,

    // precache tables (indices, not pointers)
    pub model_used: [i32; MAX_MODELS],  // -1 unloaded, else table index
    pub model_syn: [i32; MAX_MODELS],   // fixture-provided synctype per slot
    pub model_names: [[u8; MAX_QPATH]; MAX_MODELS],
    pub sound_used: [i32; MAX_SOUNDS],  // -1 none, else table index
    pub sound_names: [[u8; MAX_QPATH]; MAX_SOUNDS],
    pub mod_calls: i32,
    pub sfx_calls: i32,

    // misc globals
    pub standard_quake: i32,
    pub cl_shownet: f32,
    pub noclip_anglehack: i32,
    pub sv_active: i32, // keepalive early-return
    pub developer: i32, // Con_DPrintf gate (engine cvar fixture)
    pub v_kickroll: f32,
    pub v_kickpitch: f32,
    pub v_kicktime: f32,
    pub v_dmg_roll: f32,
    pub v_dmg_pitch: f32,
    pub v_dmg_time: f32,
    pub bitcounts: [i32; 16],

    // capture + error surface
    pub cap: Vec<u8>,
    pub errbuf: [u8; CLP_ERRBUF],
    pub err_kind: u8,
    pub err_len: usize,
    pub stopped: bool,

    // deterministic rand shim (both sides run the same xorshift32)
    pub rng: u32,
    // fixture: Mod_ForName fails (returns NULL) at this precache slot
    pub fail_model_at: i32,
    // keepalive static
    pub lastmsg: f64,
    // model/sound table counters for serverinfo
    pub model_count: i32,
    pub sound_count: i32,
}

impl ClParseState {
    pub fn new(seed: u32) -> ClParseState {
        let mut st = ClParseState {
            msg: [0; MSG_BUF],
            msg_len: 0,
            pos: 0,
            badread: false,
            string_scratch: [0; STRING_BUF],
            maxclients: 0,
            gametype: 0,
            levelname: [0; 40],
            scores: unsafe { core::mem::zeroed() },
            stats: [0; MAX_CL_STATS],
            items: 0,
            item_gettime: [0.0; 32],
            faceanimtime: 0.0,
            cshift_percent: 0,
            cshift_dest: [0; 3],
            mtime: [0.0; 2],
            time: 0.0,
            paused: 0,
            onground: 0,
            inwater: 0,
            viewentity: 0,
            viewangles: [0.0; 3],
            viewheight: 0.0,
            idealpitch: 0.0,
            punchangle: [0.0; 3],
            mvelocity: [[0.0; 3]; 2],
            cdtrack: 0,
            looptrack: 0,
            intermission: 0,
            completed_time: 0,
            worldmodel: -1,
            num_statics: 0,
            signon: 0,
            demoplayback: 0,
            demorecording: 0,
            forcetrack: -1,
            num_entities: 0,
            ents: unsafe { core::mem::zeroed() },
            statics: unsafe { core::mem::zeroed() },
            ls_map: unsafe { core::mem::zeroed() },
            ls_len: [0; MAX_LIGHTSTYLES],
            vid_colormap: [0; COLORMAP_BYTES],
            recalc_refdef: 0,
            developer: 0,
            model_used: [-1; MAX_MODELS],
            model_syn: [0; MAX_MODELS],
            model_names: unsafe { core::mem::zeroed() },
            sound_used: [-1; MAX_SOUNDS],
            sound_names: unsafe { core::mem::zeroed() },
            mod_calls: 0,
            sfx_calls: 0,
            standard_quake: 1,
            cl_shownet: 0.0,
            noclip_anglehack: 0,
            sv_active: 1,
            v_kickroll: 0.0,
            v_kickpitch: 0.0,
            v_kicktime: 0.0,
            v_dmg_roll: 0.0,
            v_dmg_pitch: 0.0,
            v_dmg_time: 0.0,
            bitcounts: [0; 16],
            cap: Vec::new(),
            errbuf: [0; CLP_ERRBUF],
            err_kind: ERR_NONE,
            err_len: 0,
            stopped: false,
            rng: seed | 1,
            fail_model_at: -1,
            lastmsg: 0.0,
            model_count: 0,
            sound_count: 0,
        };
        for e in st.ents.iter_mut() {
            e.model = -1;
        }
        for e in st.statics.iter_mut() {
            e.model = -1;
        }
        st
    }

    pub fn set_message(&mut self, bytes: &[u8]) {
        assert!(bytes.len() <= MSG_BUF);
        self.msg[..bytes.len()].copy_from_slice(bytes);
        self.msg_len = bytes.len();
        self.pos = 0;
        self.badread = false;
    }

    pub fn set_colormap(&mut self, bytes: &[u8]) {
        assert_eq!(bytes.len(), COLORMAP_BYTES);
        self.vid_colormap.copy_from_slice(bytes);
    }

    // ---- readers (thin wrappers over the shared pure msg readers) ----
    #[inline]
    fn rd_char(&mut self) -> c_int {
        read_char(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_byte(&mut self) -> c_int {
        read_byte(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_short(&mut self) -> c_int {
        read_short(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_long(&mut self) -> c_int {
        read_long(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_float(&mut self) -> f32 {
        read_float(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_coord(&mut self) -> f32 {
        read_coord(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    #[inline]
    fn rd_angle(&mut self) -> f32 {
        read_angle(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread)
    }
    /// Returns the string length (NUL excluded), scratch holds the bytes.
    #[inline]
    fn rd_string(&mut self) -> (usize, bool) {
        let mut scratch = [0u8; STRING_BUF];
        let n = read_string(&self.msg[..self.msg_len], &mut self.pos, &mut self.badread,
            &mut scratch);
        self.string_scratch = scratch;
        (n, self.badread)
    }

    // ---- capture encoding (byte-for-byte shared with the C reference) ----
    fn cap_u8(&mut self, v: u8) {
        self.cap.push(v);
    }
    fn cap_i32(&mut self, v: i32) {
        self.cap.extend_from_slice(&v.to_le_bytes());
    }
    fn cap_f32(&mut self, v: f32) {
        self.cap.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    #[allow(dead_code)] // capture-contract completeness (f64 tag unused today)
    fn cap_f64(&mut self, v: f64) {
        self.cap.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    fn cap_str(&mut self, bytes: &[u8]) {
        // length excludes the NUL; both sides encode the same way
        let n = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        self.cap_i32(n as i32);
        self.cap.extend_from_slice(&bytes[..n]);
    }
    fn cap_tag(&mut self, tag: u8) {
        self.cap_u8(tag);
    }

    fn record(&mut self, tag: u8) {
        self.cap_tag(tag);
    }
}

// ---- error paths (the engine's noreturn services, captured) ----

/// Host_Error: records the formatted text and stops the parse. The vanilla C
/// call sites that remain Host_Error on BOTH sides (badread loop-top, illegible
/// cmd) land here identically; the D-CL deviation sites print-and-continue
/// instead and never reach this.
fn host_error(st: &mut ClParseState, text: &[u8]) {
    if st.err_kind == ERR_NONE {
        st.err_kind = ERR_HOST_ERROR;
        let n = text.len().min(CLP_ERRBUF - 1);
        st.errbuf[..n].copy_from_slice(&text[..n]);
        st.err_len = n;
    }
    st.stopped = true;
}

/// Host_EndGame (svc_disconnect): records and stops, mirroring the engine's
/// noreturn session teardown at logic level.
fn host_endgame(st: &mut ClParseState, text: &[u8]) {
    if st.err_kind == ERR_NONE {
        st.err_kind = ERR_ENDGAME;
        let n = text.len().min(CLP_ERRBUF - 1);
        st.errbuf[..n].copy_from_slice(&text[..n]);
        st.err_len = n;
    }
    st.stopped = true;
}

/// Sys_Error: records and stops (engine aborts; the harness reports text).
#[allow(dead_code)] // harness-completeness mirror of host_error/host_endgame
fn sys_error(st: &mut ClParseState, text: &[u8]) {
    if st.err_kind == ERR_NONE {
        st.err_kind = ERR_SYS_ERROR;
        let n = text.len().min(CLP_ERRBUF - 1);
        st.errbuf[..n].copy_from_slice(&text[..n]);
        st.err_len = n;
    }
    st.stopped = true;
}

// ---- engine-service shims (capture-only, shared semantics with the C ref) ----

fn s_start_sound(st: &mut ClParseState, ent: c_int, ch: c_int, sfx_idx: c_int,
    pos: &[f32; 3], vol: f32, atten: f32) {
    st.record(CAP_S_STARTSOUND);
    st.cap_i32(ent);
    st.cap_i32(ch);
    st.cap_i32(sfx_idx);
    for i in 0..3 {
        st.cap_f32(pos[i]);
    }
    st.cap_f32(vol);
    st.cap_f32(atten);
}

fn s_stop_sound(st: &mut ClParseState, ent: c_int, ch: c_int) {
    st.record(CAP_S_STOPSOUND);
    st.cap_i32(ent);
    st.cap_i32(ch);
}

fn s_static_sound(st: &mut ClParseState, sfx_idx: c_int, org: &[f32; 3], vol: c_int,
    atten: c_int) {
    st.record(CAP_S_STATICSOUND);
    st.cap_i32(sfx_idx);
    for i in 0..3 {
        st.cap_f32(org[i]);
    }
    st.cap_i32(vol);
    st.cap_i32(atten);
}

/// Con_Printf capture: the text is pre-formatted by the caller with format!()
/// (Rust integer formatting == C %i/%u/%s/%c/%3i for the values these sites
/// use); the C reference formats with real vsnprintf — byte-identical output.
fn c_printf(st: &mut ClParseState, text: &[u8]) {
    st.record(CAP_PRINT);
    st.cap_str(text);
}

fn c_dprintf(st: &mut ClParseState, text: &[u8]) {
    if st.developer == 0 {
        return; // the engine gates Con_DPrintf on the developer cvar
    }
    st.record(CAP_DPRINT);
    st.cap_str(text);
}

/// CL_ClearState shim: both sides reset the identical cl subset (the vanilla
/// body Zone-frees; the harness owns no heap). Fixture-provided inputs
/// (colormap, synctype table, cvars, rng) survive.
fn cl_clear_state(st: &mut ClParseState) {
    st.record(CAP_CLEARSTATE);
    st.maxclients = 0;
    st.gametype = 0;
    st.levelname = [0; 40];
    st.scores = unsafe { core::mem::zeroed() };
    st.stats = [0; MAX_CL_STATS];
    st.items = 0;
    st.item_gettime = [0.0; 32];
    st.faceanimtime = 0.0;
    st.cshift_percent = 0;
    st.cshift_dest = [0; 3];
    st.mtime = [0.0; 2];
    // cl.time persists (host clock — never reset by CL_ClearState)
    st.paused = 0;
    st.onground = 0;
    st.inwater = 0;
    st.viewentity = 0;
    st.viewangles = [0.0; 3];
    st.viewheight = 0.0;
    st.idealpitch = 0.0;
    st.punchangle = [0.0; 3];
    st.mvelocity = [[0.0; 3]; 2];
    st.cdtrack = 0;
    st.looptrack = 0;
    st.intermission = 0;
    st.completed_time = 0;
    st.worldmodel = -1;
    st.num_statics = 0;
    st.num_entities = 0;
    for e in st.ents.iter_mut() {
        *e = unsafe { core::mem::zeroed() };
        e.model = -1;
    }
    for e in st.statics.iter_mut() {
        *e = unsafe { core::mem::zeroed() };
        e.model = -1;
    }
    st.ls_map = unsafe { core::mem::zeroed() };
    st.ls_len = [0; MAX_LIGHTSTYLES];
    st.model_used = [-1; MAX_MODELS];
    st.sound_used = [-1; MAX_SOUNDS];
    st.mod_calls = 0;
    st.sfx_calls = 0;
    st.model_count = 0;
    st.sound_count = 0;
    st.noclip_anglehack = 0;
}

/// Mod_ForName shim: returns a model-table index (call counter), carrying the
/// fixture synctype; returns -1 (NULL) at the fixture's fail slot.
fn mod_for_name(st: &mut ClParseState, name: &[u8], slot: c_int) -> c_int {
    let n = st.mod_calls;
    st.record(CAP_MOD_FORNAME);
    st.cap_str(name);
    if slot >= 0 && slot == st.fail_model_at {
        st.cap_i32(-1);
        return -1;
    }
    st.cap_i32(n);
    st.mod_calls += 1;
    n
}

fn s_precache_sound(st: &mut ClParseState, name: &[u8]) -> c_int {
    let n = st.sfx_calls;
    st.record(CAP_S_PRECACHE);
    st.cap_str(name);
    st.cap_i32(n);
    st.sfx_calls += 1;
    n
}

fn s_touch_sound(st: &mut ClParseState, name: &[u8]) {
    st.record(CAP_S_TOUCHSOUND);
    st.cap_str(name);
}

fn mod_touch_model(st: &mut ClParseState, name: &[u8]) {
    st.record(CAP_MOD_TOUCH);
    st.cap_str(name);
}

/// Deterministic rand shim shared with the C reference (xorshift32).
#[inline]
fn clp_rand(st: &mut ClParseState) -> c_int {
    let mut x = st.rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    st.rng = x;
    x as i32
}

// ---- CL_EntityNum (vanilla growth; D-CL-12 deviation marked) ----

unsafe fn cl_entity_num(st: &mut ClParseState, num: c_int) -> c_int {
    // returns the entity INDEX the caller should use; -1 encodes the
    // scratch entity (deviation path, no state effect)
    if num >= st.num_entities {
        if num >= MAX_EDICTS {
            // D-CL-12: C Host_Error'd "CL_EntityNum: %i is an invalid number"
            // (no \n, one-packet kill); warn and parse into the scratch entity
            // so the message stream stays in sync.
            let text = format!("CL_EntityNum: {} is an invalid number\n", num);
            c_printf(st, text.as_bytes());
            return -1;
        }
        while st.num_entities <= num {
            st.ents[st.num_entities as usize].colormap = 0; // = vid.colormap
            st.num_entities += 1;
        }
    }
    num
}

// ---- CL_ParseStartSoundPacket ----

unsafe fn cl_parse_start_sound_packet(st: &mut ClParseState) {
    let field_mask = st.rd_byte();

    let volume = if field_mask & SND_VOLUME != 0 {
        st.rd_byte()
    } else {
        DEFAULT_SOUND_PACKET_VOLUME
    };
    let attenuation = if field_mask & SND_ATTENUATION != 0 {
        (st.rd_byte() as f64 / 64.0) as f32
    } else {
        DEFAULT_SOUND_PACKET_ATTENUATION
    };

    let mut channel = st.rd_short();
    let sound_num = st.rd_byte();

    let ent = channel >> 3;
    channel &= 7;

    if ent > MAX_EDICTS {
        // D-CL-13: C Host_Error'd "CL_ParseStartSoundPacket: ent = %i" (no \n);
        // all fields are consumed by now, so warn and keep the stream in sync.
        let text = format!("CL_ParseStartSoundPacket: ent = {}\n", ent);
        c_printf(st, text.as_bytes());
        return;
    }

    let mut pos = [0f32; 3];
    for i in 0..3 {
        pos[i] = st.rd_coord();
    }

    // sound_num is -1 on badread (C over-read sound_precache[-1], UB): null sfx.
    let sfx_idx = if (sound_num as usize) < MAX_SOUNDS {
        st.sound_used[sound_num as usize]
    } else {
        -1
    };
    s_start_sound(st, ent, channel, sfx_idx, &pos,
        (volume as f64 / 255.0) as f32, attenuation);
}

// ---- CL_KeepaliveMessage (unreachable with sv.active; verbatim shape) ----

unsafe fn cl_keepalive_message(st: &mut ClParseState) {
    if st.sv_active != 0 {
        return; // no need if server is local
    }
    if st.demoplayback != 0 {
        return;
    }
    // The harness always runs with sv.active set; the network loop below is
    // captured as unreachable. (Transcribed for completeness.)
    let _ = &st.lastmsg;
}

// ---- CL_ParseServerInfo ----

unsafe fn cl_parse_server_info(st: &mut ClParseState) {
    c_dprintf(st, b"Serverinfo packet received.\n");
    cl_clear_state(st);

    // parse protocol version number
    let i = st.rd_long();
    if i != PROTOCOL_VERSION {
        let text = format!("Server returned version {}, not {}", i, PROTOCOL_VERSION);
        c_printf(st, text.as_bytes());
        return;
    }

    // parse maxclients
    st.maxclients = st.rd_byte();
    if st.maxclients < 1 || st.maxclients > MAX_SCOREBOARD as c_int {
        let text = format!("Bad maxclients ({}) from server\n", st.maxclients as u32);
        c_printf(st, text.as_bytes());
        return;
    }
    // cl.scores = Hunk_AllocName(...) — the harness keeps scores inline; the
    // allocation itself is captured for parity (sizeof(scoreboard_t) with
    // name[32]+float+int+int+translations[64*256]).
    st.record(CAP_HUNK_ALLOC);
    st.cap_i32(st.maxclients * SCOREBOARD_SIZE as c_int);
    st.cap_str(b"scores");

    // parse gametype
    st.gametype = st.rd_byte();

    // parse signon message
    let (n, _) = st.rd_string();
    let signon_str = st.string_scratch[..n].to_vec();
    // strncpy(cl.levelname, str, sizeof(cl.levelname)-1): NUL-pads to 39
    for k in 0..39 {
        st.levelname[k] = if k < n { signon_str[k] } else { 0 };
    }

    // seperate the printfs so the server message can have a color
    // (the engine port splits the 1996 banner into four prints)
    c_printf(st, b"\n\n\x1d");
    // pinned banner bytes: 0x1e x35 + 0x1f + '\n' (37 B)
    let mut bar = vec![0x1eu8; 35];
    bar.push(0x1f);
    bar.push(b'\n');
    st.record(CAP_PRINT);
    st.cap_str(&bar);
    c_printf(st, b"\n\n");
    let mut banner = vec![2u8];
    banner.extend_from_slice(&signon_str);
    banner.push(b'\n');
    st.record(CAP_PRINT);
    st.cap_str(&banner);

    // precache models
    st.model_used = [-1; MAX_MODELS];
    st.model_names = unsafe { core::mem::zeroed() };
    let mut nummodels = 1usize;
    loop {
        let (n, _) = st.rd_string();
        let name = st.string_scratch[..n].to_vec();
        if name.is_empty() || name[0] == 0 {
            break;
        }
        if nummodels == MAX_MODELS {
            c_printf(st, b"Server sent too many model precaches\n");
            return;
        }
        // D-CL-9: C strcpy'd attacker strings into 64-byte slots; Q_strncpy
        // writes <= MAX_QPATH bytes.
        let m = n.min(MAX_QPATH - 1);
        st.model_names[nummodels][..m].copy_from_slice(&name[..m]);
        st.model_names[nummodels][m] = 0;
        mod_touch_model(st, &name);
        nummodels += 1;
    }
    st.model_count = nummodels as c_int;

    // precache sounds
    st.sound_used = [-1; MAX_SOUNDS];
    let mut numsounds = 1usize;
    loop {
        let (n, _) = st.rd_string();
        let name = st.string_scratch[..n].to_vec();
        if name.is_empty() || name[0] == 0 {
            break;
        }
        if numsounds == MAX_SOUNDS {
            c_printf(st, b"Server sent too many sound precaches\n");
            return;
        }
        let m = n.min(MAX_QPATH - 1);
        st.sound_names[numsounds][..m].copy_from_slice(&name[..m]);
        s_touch_sound(st, &name);
        numsounds += 1;
    }
    st.sound_count = numsounds as c_int;

    // load everything else until a cache allocation fails
    for i in 1..nummodels {
        let name = st.model_names[i];
        let used = mod_for_name(st, &name, i as c_int);
        st.model_used[i] = used;
        if used < 0 {
            let text = format!(
                "Model {} not found\n",
                cstr_lossy(&st.model_names[i])
            );
            c_printf(st, text.as_bytes());
            return;
        }
        cl_keepalive_message(st);
    }

    st.record(CAP_S_BEGINPREC);
    for i in 1..numsounds {
        let name = st.sound_names[i];
        st.sound_used[i] = s_precache_sound(st, &name);
        cl_keepalive_message(st);
    }
    st.record(CAP_S_ENDPREC);

    // local state
    st.worldmodel = st.model_used[1];
    st.ents[0].model = st.model_used[1];

    st.record(CAP_R_NEWMAP);
    st.record(CAP_MQ_OCC); // MQ_PHASE_BuildOcclusionFromBSP
    st.record(CAP_HUNK_CHECK);

    st.noclip_anglehack = 0;
}

/// [u8;64] NUL-terminated slot -> String for format! text.
fn cstr_lossy(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

// ---- CL_ParseUpdate ----

unsafe fn cl_parse_update(st: &mut ClParseState, bits_in: c_int) {
    let mut bits = bits_in;
    if st.signon == SIGNONS - 1 {
        // first update is the final signon stage
        st.signon = SIGNONS;
        st.record(CAP_SIGNONREPLY);
        st.cap_i32(st.signon);
    }

    if bits & U_MOREBITS != 0 {
        let i = st.rd_byte();
        bits |= i << 8;
    }

    let num = if bits & U_LONGENTITY != 0 {
        st.rd_short()
    } else {
        st.rd_byte()
    };

    let ent_i = cl_entity_num(st, num);

    for i in 0..16 {
        if bits & (1 << i) != 0 {
            st.bitcounts[i as usize] += 1;
        }
    }

    // D-CL-12: out-of-range numbers parse into the scratch entity so the
    // message stream stays in sync; in-range indices behave exactly as vanilla.
    let is_scratch = ent_i < 0;
    let forcelink_prev = if is_scratch {
        0.0f64 // scratch starts zeroed; msgtime != mtime[1] -> forcelink
    } else {
        st.ents[ent_i as usize].msgtime
    };
    let mut forcelink = forcelink_prev != st.mtime[1];
    if !is_scratch {
        st.ents[ent_i as usize].msgtime = st.mtime[0];
    }

    let modnum = if bits & U_MODEL != 0 {
        let m = st.rd_byte();
        if m >= MAX_MODELS as c_int {
            // D-CL-14: C Host_Error'd "CL_ParseModel: bad modnum" (no \n,
            // badread -1 or a hostile value); fall back to the null-model path.
            let text = format!("CL_ParseModel: bad modnum {}\n", m);
            c_printf(st, text.as_bytes());
            -1
        } else {
            m
        }
    } else if is_scratch {
        0 // scratch baseline is zeroed
    } else {
        st.ents[ent_i as usize].baseline.modelindex
    };

    // modnum is -1 when the message ran out (badread): C read the word before
    // model_precache (benign over-read) and the loop top Host_Errors right
    // after this update returns. Treat it as a null model.
    let model_used_idx = if (modnum as usize) < MAX_MODELS && modnum >= 0 {
        st.model_used[modnum as usize]
    } else {
        -1
    };
    let prev_model = if is_scratch { -1 } else { st.ents[ent_i as usize].model };
    if model_used_idx != prev_model {
        if !is_scratch {
            st.ents[ent_i as usize].model = model_used_idx;
        }
        if model_used_idx >= 0 {
            if st.model_syn[model_used_idx as usize] == ST_RAND {
                let syncbase = (clp_rand(st) & 0x7fff) as f32 / 0x7fff as f32;
                if !is_scratch {
                    st.ents[ent_i as usize].syncbase = syncbase;
                }
            } else if !is_scratch {
                st.ents[ent_i as usize].syncbase = 0.0;
            }
        } else {
            forcelink = true; // make null model players work
        }
    }

    let frame = if bits & U_FRAME != 0 {
        st.rd_byte()
    } else if is_scratch {
        0
    } else {
        st.ents[ent_i as usize].baseline.frame
    };

    let i = if bits & U_COLORMAP != 0 {
        st.rd_byte()
    } else if is_scratch {
        0
    } else {
        st.ents[ent_i as usize].baseline.colormap
    };
    let colormap = if i == 0 || i > st.maxclients {
        // D-CL-2: C Sys_Error'd on i > cl.maxclients (one-packet kill); fall
        // back to the default colormap. i == 0 behaves exactly as before.
        0 // vid.colormap
    } else {
        i // scores[i-1].translations, captured as 1+(i-1) = i
    };

    let skinnum = if bits & U_SKIN != 0 {
        st.rd_byte()
    } else if is_scratch {
        0
    } else {
        st.ents[ent_i as usize].baseline.skin
    };

    let effects = if bits & U_EFFECTS != 0 {
        st.rd_byte()
    } else if is_scratch {
        0
    } else {
        st.ents[ent_i as usize].baseline.effects
    };

    // scratch writes vanish; in-range writes mirror the entity
    if !is_scratch {
        let ent = &mut st.ents[ent_i as usize];
        ent.frame = frame;
        ent.colormap = colormap;
        ent.skinnum = skinnum;
        ent.effects = effects;
    }

    // shift the known values for interpolation
    let (mo0, ma0) = if !is_scratch {
        (
            st.ents[ent_i as usize].msg_origins[0],
            st.ents[ent_i as usize].msg_angles[0],
        )
    } else {
        ([0.0; 3], [0.0; 3])
    };

    let o0 = [
        if bits & U_ORIGIN1 != 0 {
            st.rd_coord()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.origin[0]
        },
        if bits & U_ORIGIN2 != 0 {
            st.rd_coord()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.origin[1]
        },
        if bits & U_ORIGIN3 != 0 {
            st.rd_coord()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.origin[2]
        },
    ];
    let a0 = [
        if bits & U_ANGLE1 != 0 {
            st.rd_angle()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.angles[0]
        },
        if bits & U_ANGLE2 != 0 {
            st.rd_angle()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.angles[1]
        },
        if bits & U_ANGLE3 != 0 {
            st.rd_angle()
        } else if is_scratch {
            0.0
        } else {
            st.ents[ent_i as usize].baseline.angles[2]
        },
    ];

    if bits & U_NOLERP != 0 {
        forcelink = true;
    }

    if is_scratch {
        return;
    }

    let ent = &mut st.ents[ent_i as usize];
    ent.msg_origins[1] = mo0;
    ent.msg_angles[1] = ma0;
    ent.msg_origins[0] = o0;
    ent.msg_angles[0] = a0;

    if forcelink {
        // didn't have an update last message
        ent.msg_origins[1] = ent.msg_origins[0];
        ent.origin = ent.msg_origins[0];
        ent.msg_angles[1] = ent.msg_angles[0];
        ent.angles = ent.msg_angles[0];
        ent.forcelink = 1;
    }
}

// ---- CL_ParseBaseline ----

/// Reads the baseline fields from the message (5 bytes + 3 coord + 3 angle);
/// the caller decides which entity receives them (SPAWNBASELINE -> ents[],
/// SPAWNSTATIC -> statics[]), matching the 1996 C out-param design.
unsafe fn cl_parse_baseline_fields(st: &mut ClParseState) -> EntityState {
    let mi = st.rd_byte();
    let fr = st.rd_byte();
    let cm = st.rd_byte();
    let sk = st.rd_byte();
    let mut origin = [0f32; 3];
    let mut angles = [0f32; 3];
    for i in 0..3 {
        origin[i] = st.rd_coord();
        angles[i] = st.rd_angle();
    }
    EntityState {
        origin,
        angles,
        modelindex: mi,
        frame: fr,
        colormap: cm,
        skin: sk,
        effects: 0,
    }
}

// ---- CL_ParseClientdata ----

unsafe fn cl_parse_clientdata(st: &mut ClParseState, bits: c_int) {
    st.viewheight = if bits & SU_VIEWHEIGHT != 0 {
        st.rd_char() as f32
    } else {
        DEFAULT_VIEWHEIGHT
    };
    st.idealpitch = if bits & SU_IDEALPITCH != 0 {
        st.rd_char() as f32
    } else {
        0.0
    };

    st.mvelocity[1] = st.mvelocity[0];
    for i in 0..3 {
        st.punchangle[i] = if bits & (SU_PUNCH1 << i) != 0 {
            st.rd_char() as f32
        } else {
            0.0
        };
        st.mvelocity[0][i] = if bits & (SU_VELOCITY1 << i) != 0 {
            (st.rd_char() * 16) as f32
        } else {
            0.0
        };
    }

    // Metal Quake: per-weapon haptic on weapon fire (punchangle != 0)
    if st.punchangle[0] != 0.0 || st.punchangle[1] != 0.0 || st.punchangle[2] != 0.0 {
        st.record(CAP_WEAPON_HAPTIC);
        st.cap_i32(st.stats[STAT_ACTIVEWEAPON]);
    }

    // [always sent] SU_ITEMS
    let mut i = st.rd_long();

    if st.items != i {
        st.record(CAP_SBAR_CHANGED);
        for j in 0..32 {
            if i & (1 << j) != 0 && st.items & (1 << j) == 0 {
                st.item_gettime[j] = st.time as f32;
            }
        }
        st.items = i;
    }

    st.onground = ((bits & SU_ONGROUND) != 0) as c_int;
    st.inwater = ((bits & SU_INWATER) != 0) as c_int;

    st.stats[STAT_WEAPONFRAME] = if bits & SU_WEAPONFRAME != 0 {
        st.rd_byte()
    } else {
        0
    };

    i = if bits & SU_ARMOR != 0 { st.rd_byte() } else { 0 };
    if st.stats[STAT_ARMOR] != i {
        st.stats[STAT_ARMOR] = i;
        st.record(CAP_SBAR_CHANGED);
    }

    i = if bits & SU_WEAPON != 0 { st.rd_byte() } else { 0 };
    if st.stats[STAT_WEAPON] != i {
        st.stats[STAT_WEAPON] = i;
        st.record(CAP_SBAR_CHANGED);
    }

    i = st.rd_short();
    if st.stats[STAT_HEALTH] != i {
        st.stats[STAT_HEALTH] = i;
        st.record(CAP_SBAR_CHANGED);
    }

    i = st.rd_byte();
    if st.stats[STAT_AMMO] != i {
        st.stats[STAT_AMMO] = i;
        st.record(CAP_SBAR_CHANGED);
    }

    for k in 0..4 {
        let j = st.rd_byte();
        if st.stats[STAT_SHELLS + k] != j {
            st.stats[STAT_SHELLS + k] = j;
            st.record(CAP_SBAR_CHANGED);
        }
    }

    i = st.rd_byte();

    if st.standard_quake != 0 {
        if st.stats[STAT_ACTIVEWEAPON] != i {
            st.stats[STAT_ACTIVEWEAPON] = i;
            st.record(CAP_SBAR_CHANGED);
        }
    } else if st.stats[STAT_ACTIVEWEAPON] != (1 << i) {
        st.stats[STAT_ACTIVEWEAPON] = 1 << i;
        st.record(CAP_SBAR_CHANGED);
    }
}

// ---- CL_NewTranslation ----

unsafe fn cl_new_translation(st: &mut ClParseState, slot: c_int) {
    if slot < 0 || slot >= st.maxclients {
        // D-CL-6: C checked only the upper bound and Sys_Error'd; a negative
        // slot would read scores[-1] and memcpy 16KB from OOB. Guard both ends.
        let text = format!("CL_NewTranslation: bad slot {}\n", slot);
        c_printf(st, text.as_bytes());
        return;
    }
    let sb = &mut st.scores[slot as usize];
    sb.translations = st.vid_colormap;
    let top = (sb.colors & 0xf0) as i32;
    let bottom = ((sb.colors & 15) << 4) as i32;

    // 64 grades of 256-byte rows, TOP/BOTTOM ranges remapped
    for g in 0..VID_GRADES {
        let dest = &mut sb.translations[g * 256..(g + 1) * 256];
        let source = &st.vid_colormap[g * 256..(g + 1) * 256];
        if top < 128 {
            // the artists made some backwards ranges. sigh.
            dest[TOP_RANGE..TOP_RANGE + 16].copy_from_slice(&source[top as usize..top as usize + 16]);
        } else {
            for j in 0..16 {
                dest[TOP_RANGE + j] = source[(top + 15 - (j as i32)) as usize];
            }
        }
        if bottom < 128 {
            dest[BOTTOM_RANGE..BOTTOM_RANGE + 16]
                .copy_from_slice(&source[bottom as usize..bottom as usize + 16]);
        } else {
            for j in 0..16 {
                dest[BOTTOM_RANGE + j] = source[(bottom + 15 - (j as i32)) as usize];
            }
        }
    }
}

// ---- CL_ParseStatic ----

unsafe fn cl_parse_static(st: &mut ClParseState) {
    let i = st.num_statics;
    if i >= MAX_STATIC_ENTITIES as c_int {
        // D-CL-15: C Host_Error'd "Too many static entities"; consume the
        // baseline into the scratch and drop the static.
        let _ = cl_parse_baseline_fields(st);
        return;
    }
    st.statics[i as usize].baseline = cl_parse_baseline_fields(st);
    st.num_statics += 1;

    // copy it to the current state
    let e = &mut st.statics[i as usize];
    // baseline.modelindex is -1 on badread (C benign over-read): null model.
    e.model = if e.baseline.modelindex >= 0
        && (e.baseline.modelindex as usize) < MAX_MODELS
    {
        st.model_used[e.baseline.modelindex as usize]
    } else {
        -1
    };
    e.frame = e.baseline.frame;
    e.colormap = 0; // vid.colormap
    e.skinnum = e.baseline.skin;
    e.effects = e.baseline.effects;
    e.origin = e.baseline.origin;
    e.angles = e.baseline.angles;
    st.record(CAP_R_ADDEFRAG);
    st.cap_i32(i);
}

// ---- CL_ParseStaticSound ----

unsafe fn cl_parse_static_sound(st: &mut ClParseState) {
    let mut org = [0f32; 3];
    for i in 0..3 {
        org[i] = st.rd_coord();
    }
    let sound_num = st.rd_byte();
    let vol = st.rd_byte();
    let atten = st.rd_byte();
    // sound_num is -1 on badread (C benign over-read): null sfx, ignored.
    let sfx_idx = if (sound_num as usize) < MAX_SOUNDS {
        st.sound_used[sound_num as usize]
    } else {
        -1
    };
    s_static_sound(st, sfx_idx, &org, vol, atten);
}

// ---- V_ParseDamage (view.c, copied verbatim with edges captured) ----

unsafe fn v_parse_damage(st: &mut ClParseState) {
    let armor = st.rd_byte();
    let blood = st.rd_byte();
    let mut from = [0f32; 3];
    for i in 0..3 {
        from[i] = st.rd_coord();
    }

    // count = blood*0.5 + armor*0.5 — the 0.5 literals are double in C, so
    // the adds compute in double and round once into the float.
    let count: f32 = (blood as f64 * 0.5 + armor as f64 * 0.5) as f32;
    let count = if count < 10.0 { 10.0f32 } else { count };

    st.faceanimtime = (st.time + 0.2) as f32; // but sbar face into pain frame

    st.cshift_percent += (3.0f32 * count) as i32;
    if st.cshift_percent < 0 {
        st.cshift_percent = 0;
    }
    if st.cshift_percent > 150 {
        st.cshift_percent = 150;
    }

    if armor > blood {
        st.cshift_dest = [200, 100, 100];
    } else if armor != 0 {
        st.cshift_dest = [220, 50, 50];
    } else {
        st.cshift_dest = [255, 0, 0];
    }

    // calculate view angle kicks
    let ve = st.viewentity.clamp(0, MAX_EDICTS - 1) as usize;
    let ent_origin = st.ents[ve].origin;
    let ent_angles = st.ents[ve].angles;

    let mut dir = [from[0] - ent_origin[0], from[1] - ent_origin[1], from[2] - ent_origin[2]];
    VectorNormalize(&mut dir);

    let mut forward = [0f32; 3];
    let mut right = [0f32; 3];
    let mut up = [0f32; 3];
    AngleVectors(&ent_angles, &mut forward, &mut right, &mut up);

    let side = _DotProduct(&dir, &right);
    st.v_dmg_roll = count * side * st.v_kickroll;

    let side = _DotProduct(&dir, &forward);
    st.v_dmg_pitch = count * side * st.v_kickpitch;

    st.v_dmg_time = st.v_kicktime;

    // Metal Quake: haptic feedback proportional to damage severity
    st.record(CAP_DMG_HAPTIC);
    st.cap_f32(count);
}

// ---- CL_ParseServerMessage (the dispatch loop, verbatim shape) ----

/// Returns when the message is fully consumed, a badread forces the loop-top
/// Host_Error, or a noreturn engine edge (disconnect/error) fires — all
/// mirrored through `stopped` + `err_kind`.
pub unsafe fn cl_parse_server_message(st: &mut ClParseState) {
    if st.cl_shownet == 1.0 {
        let text = format!("{} ", st.msg_len);
        c_printf(st, text.as_bytes());
    } else if st.cl_shownet == 2.0 {
        c_printf(st, b"------------------\n");
    }

    st.onground = 0; // unless the server says otherwise

    // MSG_BeginReading: the C resets the cursor after the shownet banner
    st.pos = 0;
    st.badread = false;

    loop {
        if st.badread {
            // don't pollute quoted text
            let text = b"CL_ParseServerMessage: Bad server message".to_vec();
            host_error(st, &text);
            break;
        }

        let cmd = st.rd_byte();

        if cmd == -1 {
            shownet(st, b"END OF MESSAGE");
            break; // end of message
        }

        // fast update if the high bit is set
        if cmd & 128 != 0 {
            shownet(st, b"fast update");
            cl_parse_update(st, cmd & 127);
            if st.stopped {
                break;
            }
            continue;
        }

        // C only evaluates svc_strings[cmd] inside the cl_shownet==2 guard, so
        // an illegal cmd (35..127) never indexes the table on the normal path
        // — it falls straight to the Host_Error default. Guard the index.
        if st.cl_shownet == 2.0 {
            let name = SVC_STRINGS
                .get(cmd as usize)
                .copied()
                .unwrap_or(b"svc_bad\0");
            shownet(st, name);
        }

        match cmd {
            SVC_NOP => {}
            SVC_DISCONNECT => {
                // vanilla has NO break after Host_EndGame — unreachable
                // fallthrough into the next case; the port ends the session
                // at the same logical point. Host_EndGame's format string
                // carries the trailing \n ("Server disconnected\n").
                let text = b"Server disconnected\n".to_vec();
                host_endgame(st, &text);
                break;
            }
            SVC_UPDATESTAT => {
                let i = st.rd_byte();
                if i < 0 || i >= MAX_CL_STATS as c_int {
                    // D-CL-3: C Sys_Error'd (one-packet kill); consume the
                    // long and skip the stat so the stream stays aligned.
                    let text = format!("svc_updatestat: {} is invalid\n", i);
                    c_printf(st, text.as_bytes());
                    let _ = st.rd_long();
                } else {
                    st.stats[i as usize] = st.rd_long();
                }
            }
            SVC_VERSION => {
                let v = st.rd_long();
                if v != PROTOCOL_VERSION {
                    // D-CL-16: C Host_Error'd (one-packet kill); the long is
                    // consumed, so warn and keep going.
                    let text =
                        format!("CL_ParseServerMessage: Server is protocol {} instead of {}\n", v, PROTOCOL_VERSION);
                    c_printf(st, text.as_bytes());
                }
            }
            SVC_SETVIEW => {
                let entnum = st.rd_short();
                // D-CL-7: the C out-of-range setview is the deathmatch bug
                // (leave viewentity alone, the worldmodel path keeps it
                // honest); in-range behaves exactly as vanilla.
                if entnum >= 0 && entnum < MAX_EDICTS {
                    st.viewentity = entnum;
                }
            }
            SVC_SOUND => cl_parse_start_sound_packet(st),
            SVC_TIME => {
                st.mtime[1] = st.mtime[0];
                st.mtime[0] = st.rd_float() as f64;
            }
            SVC_PRINT => {
                let (n, _) = st.rd_string();
                let text = st.string_scratch[..n].to_vec();
                st.record(CAP_PRINT);
                st.cap_str(&text);
            }
            SVC_STUFFTEXT => {
                let (n, _) = st.rd_string();
                let text = st.string_scratch[..n].to_vec();
                st.record(CAP_STUFFTEXT);
                st.cap_str(&text);
            }
            SVC_SETANGLE => {
                for i in 0..3 {
                    st.viewangles[i] = st.rd_angle();
                }
            }
            SVC_SERVERINFO => {
                cl_parse_server_info(st);
                st.recalc_refdef = 1; // leave intermission full screen
            }
            SVC_LIGHTSTYLE => {
                let i = st.rd_byte();
                if i >= MAX_LIGHTSTYLES as c_int {
                    // D-CL-1: C Sys_Error'd (one-packet kill); consume the
                    // string and skip the style so the stream stays aligned.
                    let text = b"svc_lightstyle > MAX_LIGHTSTYLES\n".to_vec();
                    c_printf(st, &text);
                    let _ = st.rd_string();
                } else {
                    let (n, _) = st.rd_string();
                    // D-CL-8: C Q_strcpy'd into the 64-byte map slot (overflow
                    // + strlen walk); Q_strncpy writes at most 63 bytes + NUL.
                    let m = n.min(63);
                    st.ls_map[i as usize][..m].copy_from_slice(&st.string_scratch[..m]);
                    st.ls_map[i as usize][m] = 0;
                    st.ls_len[i as usize] = libc_strlen(&st.ls_map[i as usize]);
                }
            }
            SVC_UPDATENAME => {
                st.record(CAP_SBAR_CHANGED);
                let i = st.rd_byte();
                if i >= st.maxclients {
                    // D-CL-5: C Sys_Error'd (one-packet kill); consume the
                    // name and skip the slot to stay aligned.
                    let text = b"CL_ParseServerMessage: svc_updatename > MAX_SCOREBOARD\n".to_vec();
                    c_printf(st, &text);
                    let _ = st.rd_string();
                } else {
                    let (n, _) = st.rd_string();
                    // D-CL-10: C strcpy'd into the 32-byte name; Q_strncpy 31.
                    let m = n.min(31);
                    st.scores[i as usize].name[..m]
                        .copy_from_slice(&st.string_scratch[..m]);
                    st.scores[i as usize].name[m] = 0;
                }
            }
            SVC_UPDATEFRAGS => {
                st.record(CAP_SBAR_CHANGED);
                let i = st.rd_byte();
                if i >= st.maxclients {
                    // D-CL-5: consume the value and skip.
                    let text = b"CL_ParseServerMessage: svc_updatefrags > MAX_SCOREBOARD\n".to_vec();
                    c_printf(st, &text);
                    let _ = st.rd_short();
                } else {
                    st.scores[i as usize].frags = st.rd_short();
                }
            }
            SVC_CLIENTDATA => {
                let bits = st.rd_short();
                cl_parse_clientdata(st, bits);
            }
            SVC_STOPSOUND => {
                let i = st.rd_short();
                s_stop_sound(st, i >> 3, i & 7);
            }
            SVC_UPDATECOLORS => {
                st.record(CAP_SBAR_CHANGED);
                let i = st.rd_byte();
                if i >= st.maxclients {
                    // D-CL-5: consume the value and skip.
                    let text = b"CL_ParseServerMessage: svc_updatecolors > MAX_SCOREBOARD\n".to_vec();
                    c_printf(st, &text);
                    let _ = st.rd_byte();
                } else {
                    st.scores[i as usize].colors = st.rd_byte() as u32;
                    cl_new_translation(st, i);
                }
            }
            SVC_PARTICLE => {
                // R_ParseParticleEffect: org = 3 coords, dir = 3 chars scaled
                // by 1/16 (double math, one rounding into f32), count 255
                // becomes 1024.
                let mut org = [0f32; 3];
                let mut dir = [0f32; 3];
                for i in 0..3 {
                    org[i] = st.rd_coord();
                }
                for i in 0..3 {
                    dir[i] = (st.rd_char() as f64 * (1.0 / 16.0)) as f32;
                }
                let msgcount = st.rd_byte();
                let color = st.rd_byte();
                let count = if msgcount == 255 { 1024 } else { msgcount };
                st.record(CAP_R_PARTICLE);
                for i in 0..3 {
                    st.cap_f32(org[i]);
                }
                for i in 0..3 {
                    st.cap_f32(dir[i]);
                }
                st.cap_i32(color);
                st.cap_i32(count);
            }
            SVC_DAMAGE => v_parse_damage(st),
            SVC_SPAWNSTATIC => cl_parse_static(st),
            SVC_SPAWNBASELINE => {
                let entnum = st.rd_short();
                let ent_i = cl_entity_num(st, entnum);
                let baseline = cl_parse_baseline_fields(st);
                if ent_i >= 0 {
                    // D-CL-12 scratch: parsed, discarded
                    st.ents[ent_i as usize].baseline = baseline;
                }
            }
            SVC_TEMP_ENTITY => {
                // CL_ParseTEnt body is out of scope for v1: both sides
                // capture the marker and skip the stream (fixtures avoid it).
                st.record(CAP_TENT);
            }
            SVC_SETPAUSE => {
                st.paused = st.rd_byte();
                if st.paused != 0 {
                    st.record(CAP_CD_PAUSE);
                    st.record(CAP_VID_PAUSE);
                    st.cap_i32(1);
                } else {
                    st.record(CAP_CD_RESUME);
                    st.record(CAP_VID_PAUSE);
                    st.cap_i32(0);
                }
            }
            SVC_SIGNONNUM => {
                let i = st.rd_byte();
                if i <= st.signon {
                    // D-CL-17: C Host_Error'd on a stale signon state
                    // (one-packet kill); warn and keep the stream in sync.
                    let text =
                        format!("CL_ParseServerMessage: signon {} when at {}\n", i, st.signon);
                    c_printf(st, text.as_bytes());
                } else {
                    st.signon = i;
                    cl_signon_reply(st);
                }
            }
            SVC_CENTERPRINT => {
                let (n, _) = st.rd_string();
                let text = st.string_scratch[..n].to_vec();
                st.record(CAP_CENTERPRINT);
                st.cap_str(&text);
            }
            SVC_KILLEDMONSTER => {
                st.stats[STAT_MONSTERS] += 1;
            }
            SVC_FOUNDSECRET => {
                st.stats[STAT_SECRETS] += 1;
            }
            SVC_SPAWNSTATICSOUND => cl_parse_static_sound(st),
            SVC_INTERMISSION => {
                st.intermission = 1;
                st.completed_time = st.time as c_int;
                st.recalc_refdef = 1;
                // worldmodel may be NULL before serverinfo: "" on both sides
                let wm = st.worldmodel;
                st.record(CAP_MQ_INTERMISSION);
                if wm >= 0 {
                    let name = st.model_names[wm as usize];
                    st.cap_str(&name);
                } else {
                    st.cap_str(b"");
                }
                st.cap_f32(st.completed_time as f32);
            }
            SVC_FINALE => {
                st.intermission = 2;
                st.completed_time = st.time as c_int;
                st.recalc_refdef = 1;
                let (n, _) = st.rd_string();
                let text = st.string_scratch[..n].to_vec();
                st.record(CAP_CENTERPRINT);
                st.cap_str(&text);
                let wm = st.worldmodel;
                st.record(CAP_MQ_INTERMISSION);
                if wm >= 0 {
                    let name = st.model_names[wm as usize];
                    st.cap_str(&name);
                } else {
                    st.cap_str(b"");
                }
                st.cap_f32(st.completed_time as f32);
            }
            SVC_CDTRACK => {
                st.cdtrack = st.rd_byte();
                st.looptrack = st.rd_byte();
                if (st.demoplayback != 0 || st.demorecording != 0) && st.forcetrack != -1 {
                    st.record(CAP_CD_PLAY);
                    st.cap_i32(st.forcetrack);
                    st.cap_i32(1); // looping
                } else {
                    st.record(CAP_CD_PLAY);
                    st.cap_i32(st.cdtrack);
                    st.cap_i32(1); // looping
                }
            }
            SVC_SELLSCREEN => {
                st.record(CAP_CMDEXEC);
                st.cap_str(b"help");
                st.cap_i32(SRC_COMMAND);
            }
            SVC_CUTSCENE => {
                st.intermission = 3;
                st.completed_time = st.time as c_int;
                st.recalc_refdef = 1;
                let (n, _) = st.rd_string();
                let text = st.string_scratch[..n].to_vec();
                st.record(CAP_CENTERPRINT);
                st.cap_str(&text);
            }
            _ => {
                let text = b"CL_ParseServerMessage: Illegible server message\n".to_vec();
                host_error(st, &text);
            }
        }

        if st.stopped {
            break;
        }
    }
}

/// SHOWNET: prints only at cl_shownet 2, prefixed with the byte offset.
fn shownet(st: &mut ClParseState, name: &[u8]) {
    if st.cl_shownet == 2.0 {
        let n = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        let text = format!("{:>3}:{}\n", st.pos - 1, String::from_utf8_lossy(&name[..n]));
        c_printf(st, text.as_bytes());
    }
}

/// CL_SignonReply capture stub (the engine's Cbuf_AddText("begin") edge).
fn cl_signon_reply(st: &mut ClParseState) {
    st.record(CAP_SIGNONREPLY);
    st.cap_i32(st.signon);
}

/// strlen over a NUL-terminated slot (same semantics as cl_parse.rs's helper).
fn libc_strlen(s: &[u8]) -> c_int {
    let mut n = 0usize;
    while n < s.len() && s[n] != 0 {
        n += 1;
    }
    n as c_int
}

// ---- deterministic run + byte-exact state dump ----
//
// The dump is the parity contract between the pure Rust copy and the frozen C
// reference: both sides serialize the identical field list, little-endian,
// f32/f64 as raw bit patterns, fixed order. The harness compares bytes.

struct DumpSink {
    buf: Vec<u8>,
}

impl DumpSink {
    fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.buf.extend_from_slice(v);
    }
    fn ents(&mut self, e: &EntState) {
        self.i32(e.forcelink);
        self.f64(e.msgtime);
        for i in 0..3 {
            self.f32(e.origin[i]);
        }
        for i in 0..3 {
            self.f32(e.angles[i]);
        }
        for j in 0..2 {
            for i in 0..3 {
                self.f32(e.msg_origins[j][i]);
            }
        }
        for j in 0..2 {
            for i in 0..3 {
                self.f32(e.msg_angles[j][i]);
            }
        }
        self.i32(e.model);
        self.i32(e.frame);
        self.f32(e.syncbase);
        self.i32(e.colormap);
        self.i32(e.effects);
        self.i32(e.skinnum);
        // baseline
        for i in 0..3 {
            self.f32(e.baseline.origin[i]);
        }
        for i in 0..3 {
            self.f32(e.baseline.angles[i]);
        }
        self.i32(e.baseline.modelindex);
        self.i32(e.baseline.frame);
        self.i32(e.baseline.colormap);
        self.i32(e.baseline.skin);
        self.i32(e.baseline.effects);
    }
}

/// Serialize the whole post-parse state. Field order is the contract; the C
/// reference (cref/cl_parse_ref.c) mirrors it exactly.
pub unsafe fn dump_state(st: &mut ClParseState) -> Vec<u8> {
    let mut d = DumpSink { buf: Vec::new() };

    d.u32(0x5152_4D35); // "QRM5" magic

    // error surface + capture stream
    d.i32(st.err_kind as i32);
    d.i32(st.err_len as i32);
    d.bytes(&st.errbuf[..st.err_len]);
    d.i32(st.cap.len() as i32);
    d.bytes(&st.cap);

    // counters + bitcounts
    for i in 0..16 {
        d.i32(st.bitcounts[i]);
    }
    d.i32(st.mod_calls);
    d.i32(st.sfx_calls);
    d.i32(st.model_count);
    d.i32(st.sound_count);

    // precache used tables
    for i in 0..MAX_MODELS {
        d.i32(st.model_used[i]);
    }
    for i in 0..MAX_SOUNDS {
        d.i32(st.sound_used[i]);
    }

    // scalar state
    d.i32(st.signon);
    d.i32(st.maxclients);
    d.i32(st.gametype);
    d.i32(st.viewentity);
    d.i32(st.paused);
    d.i32(st.onground);
    d.i32(st.inwater);
    d.i32(st.num_statics);
    d.i32(st.intermission);
    d.i32(st.completed_time);
    d.i32(st.worldmodel);
    d.i32(st.cdtrack);
    d.i32(st.looptrack);
    d.i32(st.recalc_refdef);
    d.i32(st.standard_quake);
    d.i32(st.demoplayback);
    d.i32(st.demorecording);
    d.i32(st.forcetrack);

    d.f64(st.time);
    d.f64(st.mtime[0]);
    d.f64(st.mtime[1]);
    d.f64(st.lastmsg);

    d.f32(st.idealpitch);
    d.f32(st.viewheight);
    d.f32(st.faceanimtime);
    d.f32(st.v_kickroll);
    d.f32(st.v_kickpitch);
    d.f32(st.v_dmg_roll);
    d.f32(st.v_dmg_pitch);
    d.f32(st.v_dmg_time);
    for i in 0..3 {
        d.f32(st.viewangles[i]);
    }
    for i in 0..3 {
        d.f32(st.punchangle[i]);
    }
    for j in 0..2 {
        for i in 0..3 {
            d.f32(st.mvelocity[j][i]);
        }
    }

    for i in 0..MAX_CL_STATS {
        d.i32(st.stats[i]);
    }
    d.i32(st.items);
    for i in 0..32 {
        d.f32(st.item_gettime[i]);
    }

    d.i32(st.cshift_percent);
    for i in 0..3 {
        d.i32(st.cshift_dest[i]);
    }

    d.bytes(&st.levelname);

    for i in 0..MAX_LIGHTSTYLES {
        d.i32(st.ls_len[i]);
    }
    for i in 0..MAX_LIGHTSTYLES {
        d.bytes(&st.ls_map[i]);
    }

    // scoreboards (translations included: CL_NewTranslation writes them)
    for i in 0..MAX_SCOREBOARD {
        d.bytes(&st.scores[i].name);
        d.i32(st.scores[i].frags);
        d.i32(st.scores[i].colors as i32);
        d.bytes(&st.scores[i].translations);
    }

    // live entities 0..num_entities, statics 0..num_statics
    let ne = st.num_entities.max(0) as usize;
    d.i32(st.num_entities);
    for i in 0..ne {
        d.ents(&st.ents[i]);
    }
    let ns = st.num_statics.max(0) as usize;
    d.i32(st.num_statics);
    for i in 0..ns {
        d.ents(&st.statics[i]);
    }

    d.buf
}

/// Parse one message from st.msg[..st.msg_len] and dump the resulting state.
pub unsafe fn run_and_dump(st: &mut ClParseState) -> Vec<u8> {
    cl_parse_server_message(st);
    dump_state(st)
}



