//! Port of menu.c — the Quake menu system: M_Init / M_Draw / M_Keydown /
//! M_ToggleMenu_f plus every menu screen (Main, SinglePlayer, Load, Save,
//! MultiPlayer, Setup, Net, Options, Keys, Video, Help, Quit, GameOptions,
//! Serial/Modem/LAN config, Search, ServerList) with their _f command handlers,
//! _Draw and _Key functions, and the shared drawing primitives (M_DrawCharacter,
//! M_Print, M_PrintWhite, M_DrawPic, M_DrawTransPic, M_DrawTransPicTranslate,
//! M_DrawTextBox, M_DrawCheckbox, M_BuildTranslationTable, M_DrawSlider,
//! M_FindKeysForCommand, ...).
//!
//! This is pure FFI glue: it reads the central client/server state (cl/cls/sv/
//! svs/vid) by extern exactly as cl_main.rs / sv_main.rs own them, calls back
//! into Draw_* (draw.rs), Key_* + keybindings (keys.rs), Con_* (console.rs),
//! S_LocalSound (snd_dma.rs), SCR_* (screen.rs) and the net subsystem. menu.c's
//! file globals become `#[no_mangle] pub static mut` here; m_state is the int
//! the C enum compiles to. Faithful line-for-line. The whole module is
//! engine-gated; the C symbols stay until the integrator drops menu.c from the
//! link.
#![cfg(feature = "engine")]
#![allow(non_snake_case, non_upper_case_globals, non_camel_case_types)]

use crate::ffi::{client_state_t, client_static_t, server_static_t, server_t, viddef_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::{addr_of, addr_of_mut};

// ---------------------------------------------------------------------------
// repr(C) mirrors of the few engine types menu.c touches that bindgen doesn't
// emit. qpic_t and cvar_t match draw.rs / cvar.rs; hostcache_t matches net.h.
// ---------------------------------------------------------------------------

// wad.h qpic_t — only width is read here; data is a trailing flex array.
#[repr(C)]
pub struct qpic_t {
    pub width: c_int,
    pub height: c_int,
    pub data: [u8; 4],
}

// cvar.h cvar_t — menu.c reads .value and .string and writes .value directly.
#[repr(C)]
pub struct cvar_t {
    pub name: *const c_char,
    pub string: *const c_char,
    pub archive: c_uint,
    pub server: c_uint,
    pub value: f32,
    pub next: *mut cvar_t,
}
unsafe impl Sync for cvar_t {}

// net.h qsockaddr { short sa_family; unsigned char sa_data[14]; } (16 bytes)
#[repr(C)]
#[derive(Copy, Clone)]
pub struct qsockaddr {
    pub sa_family: i16,
    pub sa_data: [u8; 14],
}

// net.h hostcache_t — copied wholesale during the slist sort.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct hostcache_t {
    pub name: [c_char; 16],
    pub map: [c_char; 16],
    pub cname: [c_char; 32],
    pub users: c_int,
    pub maxusers: c_int,
    pub driver: c_int,
    pub ldriver: c_int,
    pub addr: qsockaddr,
}

type Xcommand = Option<unsafe extern "C" fn()>;
// (*GetComPortConfig) / (*SetComPortConfig) / (*GetModemConfig) / (*SetModemConfig)
type GetComPortConfig_t =
    Option<unsafe extern "C" fn(c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int)>;
type SetComPortConfig_t = Option<unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_int)>;
type GetModemConfig_t = Option<
    unsafe extern "C" fn(c_int, *mut c_char, *mut c_char, *mut c_char, *mut c_char),
>;
type SetModemConfig_t = Option<
    unsafe extern "C" fn(c_int, *mut c_char, *mut c_char, *mut c_char, *mut c_char),
>;

// ---------------------------------------------------------------------------
// constants from the src/core headers (looked up, not assumed)
// ---------------------------------------------------------------------------

// keys.h
const K_ENTER: c_int = 13;
const K_ESCAPE: c_int = 27;
const K_SPACE: c_int = 32;
const K_BACKSPACE: c_int = 127;
const K_UPARROW: c_int = 128;
const K_DOWNARROW: c_int = 129;
const K_LEFTARROW: c_int = 130;
const K_RIGHTARROW: c_int = 131;
const K_DEL: c_int = 148;

// keys.h keydest_t {key_game, key_console, key_message, key_menu}
const KEY_GAME: c_int = 0;
const KEY_CONSOLE: c_int = 1;
const KEY_MENU: c_int = 3;

// client.h cactive_t {ca_dedicated, ca_disconnected, ca_connected}
const CA_CONNECTED: c_uint = 2;

// render.h
const TOP_RANGE: usize = 16;
const BOTTOM_RANGE: usize = 96;

// quakedef_part0.h
const MAX_OSPATH: usize = 1024;
const SAVEGAME_COMMENT_LENGTH: usize = 39;

// m_state enum (menu.c top): the values the C enum compiles to.
const m_none: c_int = 0;
const m_main: c_int = 1;
const m_singleplayer: c_int = 2;
const m_load: c_int = 3;
const m_save: c_int = 4;
const m_multiplayer: c_int = 5;
const m_setup: c_int = 6;
const m_net: c_int = 7;
const m_options: c_int = 8;
const m_video: c_int = 9;
const m_keys: c_int = 10;
const m_help: c_int = 11;
const m_quit: c_int = 12;
const m_serialconfig: c_int = 13;
const m_modemconfig: c_int = 14;
const m_lanconfig: c_int = 15;
const m_gameoptions: c_int = 16;
const m_search: c_int = 17;
const m_slist: c_int = 18;

// ---------------------------------------------------------------------------
// menu.c file globals (same C initializers)
// ---------------------------------------------------------------------------

// vid_menudrawfn/vid_menukeyfn are owned by the platform video driver
// (src/macos/vid_metal.cpp sets them to VID_MenuDraw/VID_MenuKey); menu only reads them.
extern "C" {
    static mut vid_menudrawfn: Option<unsafe extern "C" fn()>;
    static mut vid_menukeyfn: Option<unsafe extern "C" fn(c_int)>;
}

#[no_mangle]
pub static mut m_state: c_int = 0;

#[no_mangle]
pub static mut m_entersound: c_int = 0; // play after drawing a frame
#[no_mangle]
pub static mut m_recursiveDraw: c_int = 0;

#[no_mangle]
pub static mut m_return_state: c_int = 0;
#[no_mangle]
pub static mut m_return_onerror: c_int = 0;
#[no_mangle]
pub static mut m_return_reason: [c_char; 32] = [0; 32];

#[no_mangle]
pub static mut identityTable: [u8; 256] = [0; 256];
#[no_mangle]
pub static mut translationTable: [u8; 256] = [0; 256];

#[no_mangle]
pub static mut m_save_demonum: c_int = 0;

#[no_mangle]
pub static mut m_main_cursor: c_int = 0;
#[no_mangle]
pub static mut m_singleplayer_cursor: c_int = 0;

#[no_mangle]
pub static mut load_cursor: c_int = 0; // 0 < load_cursor < MAX_SAVEGAMES

const MAX_SAVEGAMES: usize = 12;
#[no_mangle]
pub static mut m_filenames: [[c_char; SAVEGAME_COMMENT_LENGTH + 1]; MAX_SAVEGAMES] =
    [[0; SAVEGAME_COMMENT_LENGTH + 1]; MAX_SAVEGAMES];
#[no_mangle]
pub static mut loadable: [c_int; MAX_SAVEGAMES] = [0; MAX_SAVEGAMES];

#[no_mangle]
pub static mut m_multiplayer_cursor: c_int = 0;

#[no_mangle]
pub static mut setup_cursor: c_int = 4;
#[no_mangle]
pub static mut setup_cursor_table: [c_int; 5] = [40, 56, 80, 104, 140];

#[no_mangle]
pub static mut setup_hostname: [c_char; 16] = [0; 16];
#[no_mangle]
pub static mut setup_myname: [c_char; 16] = [0; 16];
#[no_mangle]
pub static mut setup_oldtop: c_int = 0;
#[no_mangle]
pub static mut setup_oldbottom: c_int = 0;
#[no_mangle]
pub static mut setup_top: c_int = 0;
#[no_mangle]
pub static mut setup_bottom: c_int = 0;

#[no_mangle]
pub static mut m_net_cursor: c_int = 0;
#[no_mangle]
pub static mut m_net_items: c_int = 0;
#[no_mangle]
pub static mut m_net_saveHeight: c_int = 0;

// net_helpMessage[] — 16 fixed 24-char strings (4 per net item).
static NET_HELP_MESSAGE: [&core::ffi::CStr; 16] = [
    c"                        ",
    c" Two computers connected",
    c"   through two modems.  ",
    c"                        ",
    c"                        ",
    c" Two computers connected",
    c" by a null-modem cable. ",
    c"                        ",
    c" Novell network LANs    ",
    c" or Windows 95 DOS-box. ",
    c"                        ",
    c"(LAN=Local Area Network)",
    c" Commonly used to play  ",
    c" over the Internet, but ",
    c" also used on a Local   ",
    c" Area Network.          ",
];

#[no_mangle]
pub static mut options_cursor: c_int = 0;

#[no_mangle]
pub static mut keys_cursor: c_int = 0;
#[no_mangle]
pub static mut bind_grab: c_int = 0;

// bindnames[][2] — (command, label) pairs the Keys menu walks.
static BINDNAMES: [(&core::ffi::CStr, &core::ffi::CStr); 18] = [
    (c"+attack", c"attack"),
    (c"impulse 10", c"change weapon"),
    (c"+jump", c"jump / swim up"),
    (c"+forward", c"walk forward"),
    (c"+back", c"backpedal"),
    (c"+left", c"turn left"),
    (c"+right", c"turn right"),
    (c"+speed", c"run"),
    (c"+moveleft", c"step left"),
    (c"+moveright", c"step right"),
    (c"+strafe", c"sidestep"),
    (c"+lookup", c"look up"),
    (c"+lookdown", c"look down"),
    (c"centerview", c"center view"),
    (c"+mlook", c"mouse look"),
    (c"+klook", c"keyboard look"),
    (c"+moveup", c"swim up"),
    (c"+movedown", c"swim down"),
];
const NUMCOMMANDS: c_int = BINDNAMES.len() as c_int;

#[no_mangle]
pub static mut help_page: c_int = 0;
const NUM_HELP_PAGES: c_int = 6;

#[no_mangle]
pub static mut msgNumber: c_int = 0;
#[no_mangle]
pub static mut m_quit_prevstate: c_int = 0;
#[no_mangle]
pub static mut wasInMenus: c_int = 0;

// quitMessage[] — 32 fixed 24-char strings (4 per of 8 messages).
static QUIT_MESSAGE: [&core::ffi::CStr; 32] = [
    c"  Are you gonna quit    ",
    c"  this game just like   ",
    c"   everything else?     ",
    c"                        ",
    c" Milord, methinks that  ",
    c"   thou art a lowly     ",
    c" quitter. Is this true? ",
    c"                        ",
    c" Do I need to bust your ",
    c"  face open for trying  ",
    c"        to quit?        ",
    c"                        ",
    c" Man, I oughta smack you",
    c"   for trying to quit!  ",
    c"     Press Y to get     ",
    c"      smacked out.      ",
    c" Press Y to quit like a ",
    c"   big loser in life.   ",
    c"  Press N to stay proud ",
    c"    and successful!     ",
    c"   If you press Y to    ",
    c"  quit, I will summon   ",
    c"  Satan all over your   ",
    c"      hard drive!       ",
    c"  Um, Asmodeus dislikes ",
    c" his children trying to ",
    c" quit. Press Y to return",
    c"   to your Tinkertoys.  ",
    c"  If you quit now, I'll ",
    c"  throw a blanket-party ",
    c"   for you next time!   ",
    c"                        ",
];

#[no_mangle]
pub static mut serialConfig_cursor: c_int = 0;
#[no_mangle]
pub static mut serialConfig_cursor_table: [c_int; 6] = [48, 64, 80, 96, 112, 132];

static ISA_uarts: [c_int; 4] = [0x3f8, 0x2f8, 0x3e8, 0x2e8];
static ISA_IRQs: [c_int; 4] = [4, 3, 4, 3];
#[no_mangle]
pub static mut serialConfig_baudrate: [c_int; 6] = [9600, 14400, 19200, 28800, 38400, 57600];

#[no_mangle]
pub static mut serialConfig_comport: c_int = 0;
#[no_mangle]
pub static mut serialConfig_irq: c_int = 0;
#[no_mangle]
pub static mut serialConfig_baud: c_int = 0;
#[no_mangle]
pub static mut serialConfig_phone: [c_char; 16] = [0; 16];

#[no_mangle]
pub static mut modemConfig_cursor: c_int = 0;
#[no_mangle]
pub static mut modemConfig_cursor_table: [c_int; 5] = [40, 56, 88, 120, 156];

#[no_mangle]
pub static mut modemConfig_dialing: c_char = 0;
#[no_mangle]
pub static mut modemConfig_clear: [c_char; 16] = [0; 16];
#[no_mangle]
pub static mut modemConfig_init: [c_char; 32] = [0; 32];
#[no_mangle]
pub static mut modemConfig_hangup: [c_char; 16] = [0; 16];

#[no_mangle]
pub static mut lanConfig_cursor: c_int = -1;
#[no_mangle]
pub static mut lanConfig_cursor_table: [c_int; 3] = [72, 92, 124];

#[no_mangle]
pub static mut lanConfig_port: c_int = 0;
#[no_mangle]
pub static mut lanConfig_portname: [c_char; 6] = [0; 6];
#[no_mangle]
pub static mut lanConfig_joinname: [c_char; 22] = [0; 22];

// level_t / episode_t tables for the GameOptions menu.
#[repr(C)]
#[derive(Copy, Clone)]
struct level_t {
    name: *const c_char,
    description: *const c_char,
}
unsafe impl Sync for level_t {}
const fn lvl(name: &core::ffi::CStr, desc: &core::ffi::CStr) -> level_t {
    level_t {
        name: name.as_ptr(),
        description: desc.as_ptr(),
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
struct episode_t {
    description: *const c_char,
    firstLevel: c_int,
    levels: c_int,
}
unsafe impl Sync for episode_t {}
const fn epi(desc: &core::ffi::CStr, first: c_int, nlevels: c_int) -> episode_t {
    episode_t {
        description: desc.as_ptr(),
        firstLevel: first,
        levels: nlevels,
    }
}

static levels: [level_t; 38] = [
    lvl(c"start", c"Entrance"),
    lvl(c"e1m1", c"Slipgate Complex"),
    lvl(c"e1m2", c"Castle of the Damned"),
    lvl(c"e1m3", c"The Necropolis"),
    lvl(c"e1m4", c"The Grisly Grotto"),
    lvl(c"e1m5", c"Gloom Keep"),
    lvl(c"e1m6", c"The Door To Chthon"),
    lvl(c"e1m7", c"The House of Chthon"),
    lvl(c"e1m8", c"Ziggurat Vertigo"),
    lvl(c"e2m1", c"The Installation"),
    lvl(c"e2m2", c"Ogre Citadel"),
    lvl(c"e2m3", c"Crypt of Decay"),
    lvl(c"e2m4", c"The Ebon Fortress"),
    lvl(c"e2m5", c"The Wizard's Manse"),
    lvl(c"e2m6", c"The Dismal Oubliette"),
    lvl(c"e2m7", c"Underearth"),
    lvl(c"e3m1", c"Termination Central"),
    lvl(c"e3m2", c"The Vaults of Zin"),
    lvl(c"e3m3", c"The Tomb of Terror"),
    lvl(c"e3m4", c"Satan's Dark Delight"),
    lvl(c"e3m5", c"Wind Tunnels"),
    lvl(c"e3m6", c"Chambers of Torment"),
    lvl(c"e3m7", c"The Haunted Halls"),
    lvl(c"e4m1", c"The Sewage System"),
    lvl(c"e4m2", c"The Tower of Despair"),
    lvl(c"e4m3", c"The Elder God Shrine"),
    lvl(c"e4m4", c"The Palace of Hate"),
    lvl(c"e4m5", c"Hell's Atrium"),
    lvl(c"e4m6", c"The Pain Maze"),
    lvl(c"e4m7", c"Azure Agony"),
    lvl(c"e4m8", c"The Nameless City"),
    lvl(c"end", c"Shub-Niggurath's Pit"),
    lvl(c"dm1", c"Place of Two Deaths"),
    lvl(c"dm2", c"Claustrophobopolis"),
    lvl(c"dm3", c"The Abandoned Base"),
    lvl(c"dm4", c"The Bad Place"),
    lvl(c"dm5", c"The Cistern"),
    lvl(c"dm6", c"The Dark Zone"),
];

static hipnoticlevels: [level_t; 18] = [
    lvl(c"start", c"Command HQ"),
    lvl(c"hip1m1", c"The Pumping Station"),
    lvl(c"hip1m2", c"Storage Facility"),
    lvl(c"hip1m3", c"The Lost Mine"),
    lvl(c"hip1m4", c"Research Facility"),
    lvl(c"hip1m5", c"Military Complex"),
    lvl(c"hip2m1", c"Ancient Realms"),
    lvl(c"hip2m2", c"The Black Cathedral"),
    lvl(c"hip2m3", c"The Catacombs"),
    lvl(c"hip2m4", c"The Crypt"),
    lvl(c"hip2m5", c"Mortum's Keep"),
    lvl(c"hip2m6", c"The Gremlin's Domain"),
    lvl(c"hip3m1", c"Tur Torment"),
    lvl(c"hip3m2", c"Pandemonium"),
    lvl(c"hip3m3", c"Limbo"),
    lvl(c"hip3m4", c"The Gauntlet"),
    lvl(c"hipend", c"Armagon's Lair"),
    lvl(c"hipdm1", c"The Edge of Oblivion"),
];

static roguelevels: [level_t; 17] = [
    lvl(c"start", c"Split Decision"),
    lvl(c"r1m1", c"Deviant's Domain"),
    lvl(c"r1m2", c"Dread Portal"),
    lvl(c"r1m3", c"Judgement Call"),
    lvl(c"r1m4", c"Cave of Death"),
    lvl(c"r1m5", c"Towers of Wrath"),
    lvl(c"r1m6", c"Temple of Pain"),
    lvl(c"r1m7", c"Tomb of the Overlord"),
    lvl(c"r2m1", c"Tempus Fugit"),
    lvl(c"r2m2", c"Elemental Fury I"),
    lvl(c"r2m3", c"Elemental Fury II"),
    lvl(c"r2m4", c"Curse of Osiris"),
    lvl(c"r2m5", c"Wizard's Keep"),
    lvl(c"r2m6", c"Blood Sacrifice"),
    lvl(c"r2m7", c"Last Bastion"),
    lvl(c"r2m8", c"Source of Evil"),
    lvl(c"ctf1", c"Division of Change"),
];

static episodes: [episode_t; 7] = [
    epi(c"Welcome to Quake", 0, 1),
    epi(c"Doomed Dimension", 1, 8),
    epi(c"Realm of Black Magic", 9, 7),
    epi(c"Netherworld", 16, 7),
    epi(c"The Elder World", 23, 8),
    epi(c"Final Level", 31, 1),
    epi(c"Deathmatch Arena", 32, 6),
];

static hipnoticepisodes: [episode_t; 6] = [
    epi(c"Scourge of Armagon", 0, 1),
    epi(c"Fortress of the Dead", 1, 5),
    epi(c"Dominion of Darkness", 6, 6),
    epi(c"The Rift", 12, 4),
    epi(c"Final Level", 16, 1),
    epi(c"Deathmatch Arena", 17, 1),
];

static rogueepisodes: [episode_t; 4] = [
    epi(c"Introduction", 0, 1),
    epi(c"Hell's Fortress", 1, 7),
    epi(c"Corridors of Time", 8, 8),
    epi(c"Deathmatch Arena", 16, 1),
];

#[no_mangle]
pub static mut startepisode: c_int = 0;
#[no_mangle]
pub static mut startlevel: c_int = 0;
#[no_mangle]
pub static mut maxplayers: c_int = 0;
#[no_mangle]
pub static mut m_serverInfoMessage: c_int = 0;
#[no_mangle]
pub static mut m_serverInfoMessageTime: f64 = 0.0;

#[no_mangle]
pub static mut gameoptions_cursor_table: [c_int; 9] = [40, 56, 64, 72, 80, 88, 96, 112, 120];
const NUM_GAMEOPTIONS: c_int = 9;
#[no_mangle]
pub static mut gameoptions_cursor: c_int = 0;

#[no_mangle]
pub static mut searchComplete: c_int = 0;
#[no_mangle]
pub static mut searchCompleteTime: f64 = 0.0;

#[no_mangle]
pub static mut slist_cursor: c_int = 0;
#[no_mangle]
pub static mut slist_sorted: c_int = 0;

// ---------------------------------------------------------------------------
// externs — globals and functions defined elsewhere
// ---------------------------------------------------------------------------

extern "C" {
    // central client/server state (cl_main.rs / sv_main.rs) + vid
    static mut cls: client_static_t;
    static mut cl: client_state_t;
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut vid: viddef_t;

    // keys.c (keys.rs)
    static mut key_dest: c_int;
    static mut keybindings: [*mut c_char; 256];

    // screen.c (screen.rs)
    static scr_con_current: f32;
    static mut scr_copyeverything: c_int;
    static mut scr_fullupdate: c_int;

    // host.c
    static host_time: f64;
    static realtime: f64;

    // common.c game-flavor flags (qcommon_fs.rs) + gamedir
    static rogue: c_int;
    static hipnotic: c_int;
    static com_gamedir: [c_char; MAX_OSPATH];

    // cvars (read .value / .string, sometimes write .value)
    static mut cl_name: cvar_t; // cl_main.rs
    static mut cl_color: cvar_t; // cl_main.rs
    static mut sensitivity: cvar_t; // cl_main.rs
    static mut m_pitch: cvar_t; // cl_main.rs
    static mut lookspring: cvar_t; // cl_main.rs
    static mut lookstrafe: cvar_t; // cl_main.rs
    static mut cl_forwardspeed: cvar_t; // cl_input.rs
    static mut scr_viewsize: cvar_t; // screen.rs
    static mut v_gamma: cvar_t; // view.rs
    static mut bgmvolume: cvar_t; // snd_dma.rs
    static mut volume: cvar_t; // snd_dma.rs
    static registered: cvar_t; // qcommon_fs.rs
    static mut hostname: cvar_t; // host_cmd.c
    static mut coop: cvar_t; // host.c
    static mut teamplay: cvar_t; // host.c
    static mut skill: cvar_t; // host.c
    static mut fraglimit: cvar_t; // host.c
    static mut timelimit: cvar_t; // host.c

    // net.c globals + function pointers
    static serialAvailable: c_int;
    static ipxAvailable: c_int;
    static tcpipAvailable: c_int;
    static my_ipx_address: [c_char; 64];
    static my_tcpip_address: [c_char; 64];
    static mut net_hostport: c_int;
    static DEFAULTnet_hostport: c_int;
    static mut slistInProgress: c_int;
    static mut slistSilent: c_int;
    static mut slistLocal: c_int;
    static mut hostCacheCount: c_int;
    static mut hostcache: [hostcache_t; 8];
    static GetComPortConfig: GetComPortConfig_t;
    static SetComPortConfig: SetComPortConfig_t;
    static GetModemConfig: GetModemConfig_t;
    static SetModemConfig: SetModemConfig_t;

    // draw.c (draw.rs)
    fn Draw_Character(x: c_int, y: c_int, num: c_int);
    fn Draw_Pic(x: c_int, y: c_int, pic: *mut qpic_t);
    fn Draw_TransPic(x: c_int, y: c_int, pic: *mut qpic_t);
    fn Draw_TransPicTranslate(x: c_int, y: c_int, pic: *mut qpic_t, translation: *mut u8);
    fn Draw_CachePic(path: *const c_char) -> *mut qpic_t;
    fn Draw_ConsoleBackground(lines: c_int);
    fn Draw_FadeScreen();

    // keys.c (keys.rs)
    fn Key_KeynumToString(keynum: c_int) -> *mut c_char;
    fn Key_SetBinding(keynum: c_int, binding: *mut c_char);

    // console.c (console.rs)
    fn Con_ToggleConsole_f();

    // client.c (cl_main.rs / cl_demo.rs)
    fn CL_NextDemo();

    // host.c
    fn Host_Quit_f();

    // screen.c (screen.rs)
    fn SCR_BeginLoadingPlaque();
    fn SCR_ModalMessage(text: *mut c_char) -> c_int;

    // sound (snd_dma.rs)
    fn S_LocalSound(sound: *const c_char);
    fn S_ExtraUpdate();

    // net.c
    fn NET_Slist_f();
    fn NET_Poll();

    // cmd.c / cvar.c (cmd.rs / cvar.rs)
    fn Cmd_AddCommand(name: *const c_char, function: Xcommand);
    fn Cbuf_AddText(text: *const c_char);
    fn Cbuf_InsertText(text: *const c_char);
    fn Cvar_Set(var_name: *const c_char, value: *const c_char);
    fn Cvar_SetValue(var_name: *const c_char, value: f32);

    // qcommon.c (string/io helpers) + libc
    fn Q_strcmp(s1: *const c_char, s2: *const c_char) -> c_int;
    fn Q_atoi(str_: *const c_char) -> c_int;
    fn Q_memcpy(dest: *mut c_void, src: *const c_void, count: c_int);
    fn va(fmt: *const c_char, ...) -> *mut c_char;
    fn strlen(s: *const c_char) -> usize;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn strncmp(a: *const c_char, b: *const c_char, n: usize) -> c_int;
    fn strncpy(dest: *mut c_char, src: *const c_char, n: usize) -> *mut c_char;
    fn strcpy(dest: *mut c_char, src: *const c_char) -> *mut c_char;
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
    fn fclose(stream: *mut c_void) -> c_int;
    fn fscanf(stream: *mut c_void, fmt: *const c_char, ...) -> c_int;
    fn rand() -> c_int;
}

// VID_LockBuffer() / VID_UnlockBuffer() are empty macros on the target.
#[inline]
unsafe fn VID_LockBuffer() {}
#[inline]
unsafe fn VID_UnlockBuffer() {}

// the StartingGame / JoiningGame / SerialConfig / ... macros from menu.c
#[inline]
unsafe fn StartingGame() -> bool {
    m_multiplayer_cursor == 1
}
#[inline]
unsafe fn JoiningGame() -> bool {
    m_multiplayer_cursor == 0
}
#[inline]
unsafe fn SerialConfig() -> bool {
    m_net_cursor == 0
}
#[inline]
unsafe fn DirectConfig() -> bool {
    m_net_cursor == 1
}
#[inline]
unsafe fn IPXConfig() -> bool {
    m_net_cursor == 2
}
#[inline]
unsafe fn TCPIPConfig() -> bool {
    m_net_cursor == 3
}

// helper: a [c_char; N] static (by raw pointer) as *mut c_char, avoiding a
// reference to the mutable static.
#[inline]
unsafe fn cstr_mut<const N: usize>(buf: *mut [c_char; N]) -> *mut c_char {
    buf as *mut c_char
}

/*
================
M_DrawCharacter

Draws one solid graphics character
================
*/
#[no_mangle]
pub unsafe extern "C" fn M_DrawCharacter(cx: c_int, line: c_int, num: c_int) {
    Draw_Character(cx + ((vid.width as c_int - 320) >> 1), line, num);
}

#[no_mangle]
pub unsafe extern "C" fn M_Print(cx: c_int, cy: c_int, str_: *mut c_char) {
    let mut s = str_;
    let mut cx = cx;
    while *s != 0 {
        M_DrawCharacter(cx, cy, (*s as c_int) + 128);
        s = s.add(1);
        cx += 8;
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_PrintWhite(cx: c_int, cy: c_int, str_: *mut c_char) {
    let mut s = str_;
    let mut cx = cx;
    while *s != 0 {
        M_DrawCharacter(cx, cy, *s as c_int);
        s = s.add(1);
        cx += 8;
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawTransPic(x: c_int, y: c_int, pic: *mut qpic_t) {
    Draw_TransPic(x + ((vid.width as c_int - 320) >> 1), y, pic);
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawPic(x: c_int, y: c_int, pic: *mut qpic_t) {
    Draw_Pic(x + ((vid.width as c_int - 320) >> 1), y, pic);
}

#[no_mangle]
pub unsafe extern "C" fn M_BuildTranslationTable(top: c_int, bottom: c_int) {
    for j in 0..256 {
        identityTable[j] = j as u8;
    }
    let dest = addr_of_mut!(translationTable) as *mut u8;
    let source = addr_of_mut!(identityTable) as *mut u8;
    memcpy(dest as *mut c_void, source as *const c_void, 256);

    if top < 128 {
        // the artists made some backwards ranges.  sigh.
        memcpy(
            dest.add(TOP_RANGE) as *mut c_void,
            source.add(top as usize) as *const c_void,
            16,
        );
    } else {
        for j in 0..16 {
            *dest.add(TOP_RANGE + j) = *source.add(top as usize + 15 - j);
        }
    }

    if bottom < 128 {
        memcpy(
            dest.add(BOTTOM_RANGE) as *mut c_void,
            source.add(bottom as usize) as *const c_void,
            16,
        );
    } else {
        for j in 0..16 {
            *dest.add(BOTTOM_RANGE + j) = *source.add(bottom as usize + 15 - j);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawTransPicTranslate(x: c_int, y: c_int, pic: *mut qpic_t) {
    Draw_TransPicTranslate(
        x + ((vid.width as c_int - 320) >> 1),
        y,
        pic,
        addr_of_mut!(translationTable) as *mut u8,
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawTextBox(x: c_int, y: c_int, mut width: c_int, lines: c_int) {
    let mut p: *mut qpic_t;

    // draw left side
    let mut cx = x;
    let mut cy = y;
    p = Draw_CachePic(c"gfx/box_tl.lmp".as_ptr() as *mut c_char);
    M_DrawTransPic(cx, cy, p);
    p = Draw_CachePic(c"gfx/box_ml.lmp".as_ptr() as *mut c_char);
    for _ in 0..lines {
        cy += 8;
        M_DrawTransPic(cx, cy, p);
    }
    p = Draw_CachePic(c"gfx/box_bl.lmp".as_ptr() as *mut c_char);
    M_DrawTransPic(cx, cy + 8, p);

    // draw middle
    cx += 8;
    while width > 0 {
        cy = y;
        p = Draw_CachePic(c"gfx/box_tm.lmp".as_ptr() as *mut c_char);
        M_DrawTransPic(cx, cy, p);
        p = Draw_CachePic(c"gfx/box_mm.lmp".as_ptr() as *mut c_char);
        for n in 0..lines {
            cy += 8;
            if n == 1 {
                p = Draw_CachePic(c"gfx/box_mm2.lmp".as_ptr() as *mut c_char);
            }
            M_DrawTransPic(cx, cy, p);
        }
        p = Draw_CachePic(c"gfx/box_bm.lmp".as_ptr() as *mut c_char);
        M_DrawTransPic(cx, cy + 8, p);
        width -= 2;
        cx += 16;
    }

    // draw right side
    cy = y;
    p = Draw_CachePic(c"gfx/box_tr.lmp".as_ptr() as *mut c_char);
    M_DrawTransPic(cx, cy, p);
    p = Draw_CachePic(c"gfx/box_mr.lmp".as_ptr() as *mut c_char);
    for _ in 0..lines {
        cy += 8;
        M_DrawTransPic(cx, cy, p);
    }
    p = Draw_CachePic(c"gfx/box_br.lmp".as_ptr() as *mut c_char);
    M_DrawTransPic(cx, cy + 8, p);
}

//=============================================================================

/*
================
M_ToggleMenu_f
================
*/
#[no_mangle]
pub unsafe extern "C" fn M_ToggleMenu_f() {
    m_entersound = 1;

    if key_dest == KEY_MENU {
        if m_state != m_main {
            M_Menu_Main_f();
            return;
        }
        key_dest = KEY_GAME;
        m_state = m_none;
        return;
    }
    if key_dest == KEY_CONSOLE {
        Con_ToggleConsole_f();
    } else {
        M_Menu_Main_f();
    }
}

//=============================================================================
/* MAIN MENU */

const MAIN_ITEMS: c_int = 5;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Main_f() {
    if key_dest != KEY_MENU {
        m_save_demonum = cls.demonum;
        cls.demonum = -1;
    }
    key_dest = KEY_MENU;
    m_state = m_main;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_Main_Draw() {
    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    let p = Draw_CachePic(c"gfx/ttl_main.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);
    M_DrawTransPic(72, 32, Draw_CachePic(c"gfx/mainmenu.lmp".as_ptr() as *mut c_char));

    let f = (host_time * 10.0) as c_int % 6;

    M_DrawTransPic(
        54,
        32 + m_main_cursor * 20,
        Draw_CachePic(va(c"gfx/menudot%i.lmp".as_ptr(), f + 1)),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_Main_Key(key: c_int) {
    match key {
        K_ESCAPE => {
            key_dest = KEY_GAME;
            m_state = m_none;
            cls.demonum = m_save_demonum;
            if cls.demonum != -1 && cls.demoplayback == 0 && cls.state != CA_CONNECTED {
                CL_NextDemo();
            }
        }

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_main_cursor += 1;
            if m_main_cursor >= MAIN_ITEMS {
                m_main_cursor = 0;
            }
        }

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_main_cursor -= 1;
            if m_main_cursor < 0 {
                m_main_cursor = MAIN_ITEMS - 1;
            }
        }

        K_ENTER => {
            m_entersound = 1;

            match m_main_cursor {
                0 => M_Menu_SinglePlayer_f(),
                1 => M_Menu_MultiPlayer_f(),
                2 => M_Menu_Options_f(),
                3 => M_Menu_Help_f(),
                4 => M_Menu_Quit_f(),
                _ => {}
            }
        }
        _ => {}
    }
}

//=============================================================================
/* SINGLE PLAYER MENU */

const SINGLEPLAYER_ITEMS: c_int = 3;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_SinglePlayer_f() {
    key_dest = KEY_MENU;
    m_state = m_singleplayer;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_SinglePlayer_Draw() {
    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    let p = Draw_CachePic(c"gfx/ttl_sgl.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);
    M_DrawTransPic(72, 32, Draw_CachePic(c"gfx/sp_menu.lmp".as_ptr() as *mut c_char));

    let f = (host_time * 10.0) as c_int % 6;

    M_DrawTransPic(
        54,
        32 + m_singleplayer_cursor * 20,
        Draw_CachePic(va(c"gfx/menudot%i.lmp".as_ptr(), f + 1)),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_SinglePlayer_Key(key: c_int) {
    match key {
        K_ESCAPE => M_Menu_Main_f(),

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_singleplayer_cursor += 1;
            if m_singleplayer_cursor >= SINGLEPLAYER_ITEMS {
                m_singleplayer_cursor = 0;
            }
        }

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_singleplayer_cursor -= 1;
            if m_singleplayer_cursor < 0 {
                m_singleplayer_cursor = SINGLEPLAYER_ITEMS - 1;
            }
        }

        K_ENTER => {
            m_entersound = 1;

            match m_singleplayer_cursor {
                0 => {
                    if sv.active != 0
                        && SCR_ModalMessage(
                            c"Are you sure you want to\nstart a new game?\n".as_ptr() as *mut c_char,
                        ) == 0
                    {
                        return;
                    }
                    key_dest = KEY_GAME;
                    if sv.active != 0 {
                        Cbuf_AddText(c"disconnect\n".as_ptr());
                    }
                    Cbuf_AddText(c"maxplayers 1\n".as_ptr());
                    Cbuf_AddText(c"map start\n".as_ptr());
                }
                1 => M_Menu_Load_f(),
                2 => M_Menu_Save_f(),
                _ => {}
            }
        }
        _ => {}
    }
}

//=============================================================================
/* LOAD/SAVE MENU */

#[no_mangle]
pub unsafe extern "C" fn M_ScanSaves() {
    let mut name = [0 as c_char; MAX_OSPATH];

    for i in 0..MAX_SAVEGAMES {
        strcpy(
            cstr_mut(addr_of_mut!(m_filenames[i])),
            c"--- UNUSED SLOT ---".as_ptr(),
        );
        loadable[i] = 0;
        sprintf(
            name.as_mut_ptr(),
            c"%s/s%i.sav".as_ptr(),
            addr_of!(com_gamedir) as *const c_char,
            i as c_int,
        );
        let f = fopen(name.as_ptr(), c"r".as_ptr());
        if f.is_null() {
            continue;
        }
        let mut version: c_int = 0;
        fscanf(f, c"%i\n".as_ptr(), addr_of_mut!(version));
        fscanf(f, c"%79s\n".as_ptr(), name.as_mut_ptr());
        strncpy(
            cstr_mut(addr_of_mut!(m_filenames[i])),
            name.as_ptr(),
            m_filenames[i].len() - 1,
        );

        // change _ back to space
        for j in 0..SAVEGAME_COMMENT_LENGTH {
            if m_filenames[i][j] == b'_' as c_char {
                m_filenames[i][j] = b' ' as c_char;
            }
        }
        loadable[i] = 1;
        fclose(f);
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Load_f() {
    m_entersound = 1;
    m_state = m_load;
    key_dest = KEY_MENU;
    M_ScanSaves();
}

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Save_f() {
    if sv.active == 0 {
        return;
    }
    if cl.intermission != 0 {
        return;
    }
    if svs.maxclients != 1 {
        return;
    }
    m_entersound = 1;
    m_state = m_save;
    key_dest = KEY_MENU;
    M_ScanSaves();
}

#[no_mangle]
pub unsafe extern "C" fn M_Load_Draw() {
    let p = Draw_CachePic(c"gfx/p_load.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    for i in 0..MAX_SAVEGAMES {
        M_Print(16, 32 + 8 * i as c_int, cstr_mut(addr_of_mut!(m_filenames[i])));
    }

    // line cursor
    M_DrawCharacter(8, 32 + load_cursor * 8, 12 + ((realtime * 4.0) as c_int & 1));
}

#[no_mangle]
pub unsafe extern "C" fn M_Save_Draw() {
    let p = Draw_CachePic(c"gfx/p_save.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    for i in 0..MAX_SAVEGAMES {
        M_Print(16, 32 + 8 * i as c_int, cstr_mut(addr_of_mut!(m_filenames[i])));
    }

    // line cursor
    M_DrawCharacter(8, 32 + load_cursor * 8, 12 + ((realtime * 4.0) as c_int & 1));
}

#[no_mangle]
pub unsafe extern "C" fn M_Load_Key(k: c_int) {
    match k {
        K_ESCAPE => M_Menu_SinglePlayer_f(),

        K_ENTER => {
            S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
            if loadable[load_cursor as usize] == 0 {
                return;
            }
            m_state = m_none;
            key_dest = KEY_GAME;

            // Host_Loadgame_f can't bring up the loading plaque because too much
            // stack space has been used, so do it now
            SCR_BeginLoadingPlaque();

            // issue the load command
            Cbuf_AddText(va(c"load s%i\n".as_ptr(), load_cursor));
        }

        K_UPARROW | K_LEFTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            load_cursor -= 1;
            if load_cursor < 0 {
                load_cursor = MAX_SAVEGAMES as c_int - 1;
            }
        }

        K_DOWNARROW | K_RIGHTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            load_cursor += 1;
            if load_cursor >= MAX_SAVEGAMES as c_int {
                load_cursor = 0;
            }
        }
        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Save_Key(k: c_int) {
    match k {
        K_ESCAPE => M_Menu_SinglePlayer_f(),

        K_ENTER => {
            m_state = m_none;
            key_dest = KEY_GAME;
            Cbuf_AddText(va(c"save s%i\n".as_ptr(), load_cursor));
        }

        K_UPARROW | K_LEFTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            load_cursor -= 1;
            if load_cursor < 0 {
                load_cursor = MAX_SAVEGAMES as c_int - 1;
            }
        }

        K_DOWNARROW | K_RIGHTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            load_cursor += 1;
            if load_cursor >= MAX_SAVEGAMES as c_int {
                load_cursor = 0;
            }
        }
        _ => {}
    }
}

//=============================================================================
/* MULTIPLAYER MENU */

const MULTIPLAYER_ITEMS: c_int = 3;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_MultiPlayer_f() {
    key_dest = KEY_MENU;
    m_state = m_multiplayer;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_MultiPlayer_Draw() {
    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    let p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);
    M_DrawTransPic(72, 32, Draw_CachePic(c"gfx/mp_menu.lmp".as_ptr() as *mut c_char));

    let f = (host_time * 10.0) as c_int % 6;

    M_DrawTransPic(
        54,
        32 + m_multiplayer_cursor * 20,
        Draw_CachePic(va(c"gfx/menudot%i.lmp".as_ptr(), f + 1)),
    );

    if serialAvailable != 0 || ipxAvailable != 0 || tcpipAvailable != 0 {
        return;
    }
    M_PrintWhite(
        (320 / 2) - ((27 * 8) / 2),
        148,
        c"No Communications Available".as_ptr() as *mut c_char,
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_MultiPlayer_Key(key: c_int) {
    match key {
        K_ESCAPE => M_Menu_Main_f(),

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_multiplayer_cursor += 1;
            if m_multiplayer_cursor >= MULTIPLAYER_ITEMS {
                m_multiplayer_cursor = 0;
            }
        }

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            m_multiplayer_cursor -= 1;
            if m_multiplayer_cursor < 0 {
                m_multiplayer_cursor = MULTIPLAYER_ITEMS - 1;
            }
        }

        K_ENTER => {
            m_entersound = 1;
            match m_multiplayer_cursor {
                0 => {
                    if serialAvailable != 0 || ipxAvailable != 0 || tcpipAvailable != 0 {
                        M_Menu_Net_f();
                    }
                }
                1 => {
                    if serialAvailable != 0 || ipxAvailable != 0 || tcpipAvailable != 0 {
                        M_Menu_Net_f();
                    }
                }
                2 => M_Menu_Setup_f(),
                _ => {}
            }
        }
        _ => {}
    }
}

//=============================================================================
/* SETUP MENU */

const NUM_SETUP_CMDS: c_int = 5;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Setup_f() {
    key_dest = KEY_MENU;
    m_state = m_setup;
    m_entersound = 1;
    // _cl_name/hostname are unbounded cvar strings; C strcpy'd them into these
    // 16-byte buffers (overflowing adjacent statics on a >15-char value) and
    // the editor's strlen-derived indices then abort in Rust. Don't: truncate
    // on entry — the setup fields only edit and display 15 characters anyway.
    strncpy(cstr_mut(addr_of_mut!(setup_myname)), cl_name.string, 15);
    setup_myname[15] = 0;
    strncpy(cstr_mut(addr_of_mut!(setup_hostname)), hostname.string, 15);
    setup_hostname[15] = 0;
    setup_top = (cl_color.value as c_int) >> 4;
    setup_oldtop = setup_top;
    setup_bottom = (cl_color.value as c_int) & 15;
    setup_oldbottom = setup_bottom;
}

#[no_mangle]
pub unsafe extern "C" fn M_Setup_Draw() {
    let mut p: *mut qpic_t;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    M_Print(64, 40, c"Hostname".as_ptr() as *mut c_char);
    M_DrawTextBox(160, 32, 16, 1);
    M_Print(168, 40, cstr_mut(addr_of_mut!(setup_hostname)));

    M_Print(64, 56, c"Your name".as_ptr() as *mut c_char);
    M_DrawTextBox(160, 48, 16, 1);
    M_Print(168, 56, cstr_mut(addr_of_mut!(setup_myname)));

    M_Print(64, 80, c"Shirt color".as_ptr() as *mut c_char);
    M_Print(64, 104, c"Pants color".as_ptr() as *mut c_char);

    M_DrawTextBox(64, 140 - 8, 14, 1);
    M_Print(72, 140, c"Accept Changes".as_ptr() as *mut c_char);

    p = Draw_CachePic(c"gfx/bigbox.lmp".as_ptr() as *mut c_char);
    M_DrawTransPic(160, 64, p);
    p = Draw_CachePic(c"gfx/menuplyr.lmp".as_ptr() as *mut c_char);
    M_BuildTranslationTable(setup_top * 16, setup_bottom * 16);
    M_DrawTransPicTranslate(172, 72, p);

    M_DrawCharacter(
        56,
        setup_cursor_table[setup_cursor as usize],
        12 + ((realtime * 4.0) as c_int & 1),
    );

    if setup_cursor == 0 {
        M_DrawCharacter(
            168 + 8 * strlen(addr_of!(setup_hostname) as *const c_char) as c_int,
            setup_cursor_table[setup_cursor as usize],
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    if setup_cursor == 1 {
        M_DrawCharacter(
            168 + 8 * strlen(addr_of!(setup_myname) as *const c_char) as c_int,
            setup_cursor_table[setup_cursor as usize],
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Setup_Key(k: c_int) {
    // Mirrors the C `for (;;)` fallthrough shape: every arm returns or breaks
    // to the shared tail, so the loop body runs at most once (clippy
    // never_loop flags it; keeping the C shape for line-by-line auditability).
    #[allow(clippy::never_loop)]
    'forward: loop {
        match k {
            K_ESCAPE => M_Menu_MultiPlayer_f(),

            K_UPARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                setup_cursor -= 1;
                if setup_cursor < 0 {
                    setup_cursor = NUM_SETUP_CMDS - 1;
                }
            }

            K_DOWNARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                setup_cursor += 1;
                if setup_cursor >= NUM_SETUP_CMDS {
                    setup_cursor = 0;
                }
            }

            K_LEFTARROW => {
                if setup_cursor < 2 {
                    return;
                }
                S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);
                if setup_cursor == 2 {
                    setup_top -= 1;
                }
                if setup_cursor == 3 {
                    setup_bottom -= 1;
                }
            }
            K_RIGHTARROW => {
                if setup_cursor < 2 {
                    return;
                }
                // forward:
                S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);
                if setup_cursor == 2 {
                    setup_top += 1;
                }
                if setup_cursor == 3 {
                    setup_bottom += 1;
                }
            }

            K_ENTER => {
                if setup_cursor == 0 || setup_cursor == 1 {
                    return;
                }

                if setup_cursor == 2 || setup_cursor == 3 {
                    // goto forward
                    S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);
                    if setup_cursor == 2 {
                        setup_top += 1;
                    }
                    if setup_cursor == 3 {
                        setup_bottom += 1;
                    }
                    break 'forward;
                }

                // setup_cursor == 4 (OK)
                if Q_strcmp(cl_name.string, addr_of!(setup_myname) as *const c_char) != 0 {
                    Cbuf_AddText(va(
                        c"name \"%s\"\n".as_ptr(),
                        addr_of!(setup_myname) as *const c_char,
                    ));
                }
                if Q_strcmp(hostname.string, addr_of!(setup_hostname) as *const c_char) != 0 {
                    Cvar_Set(c"hostname".as_ptr(), addr_of!(setup_hostname) as *const c_char);
                }
                if setup_top != setup_oldtop || setup_bottom != setup_oldbottom {
                    Cbuf_AddText(va(c"color %i %i\n".as_ptr(), setup_top, setup_bottom));
                }
                m_entersound = 1;
                M_Menu_MultiPlayer_f();
            }

            K_BACKSPACE => {
                if setup_cursor == 0 {
                    let n = strlen(addr_of!(setup_hostname) as *const c_char);
                    if n != 0 {
                        setup_hostname[n - 1] = 0;
                    }
                }

                if setup_cursor == 1 {
                    let n = strlen(addr_of!(setup_myname) as *const c_char);
                    if n != 0 {
                        setup_myname[n - 1] = 0;
                    }
                }
            }

            _ => {
                if k < 32 || k > 127 {
                    break 'forward;
                }
                if setup_cursor == 0 {
                    let n = strlen(addr_of!(setup_hostname) as *const c_char) as c_int;
                    if n < 15 {
                        setup_hostname[(n + 1) as usize] = 0;
                        setup_hostname[n as usize] = k as c_char;
                    }
                }
                if setup_cursor == 1 {
                    let n = strlen(addr_of!(setup_myname) as *const c_char) as c_int;
                    if n < 15 {
                        setup_myname[(n + 1) as usize] = 0;
                        setup_myname[n as usize] = k as c_char;
                    }
                }
            }
        }
        break 'forward;
    }

    if setup_top > 13 {
        setup_top = 0;
    }
    if setup_top < 0 {
        setup_top = 13;
    }
    if setup_bottom > 13 {
        setup_bottom = 0;
    }
    if setup_bottom < 0 {
        setup_bottom = 13;
    }
}

//=============================================================================
/* NET MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Net_f() {
    key_dest = KEY_MENU;
    m_state = m_net;
    m_entersound = 1;
    m_net_items = 4;

    if m_net_cursor >= m_net_items {
        m_net_cursor = 0;
    }
    m_net_cursor -= 1;
    M_Net_Key(K_DOWNARROW);
}

#[no_mangle]
pub unsafe extern "C" fn M_Net_Draw() {
    let mut p: *mut qpic_t;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    let mut f = 32;

    if serialAvailable != 0 {
        p = Draw_CachePic(c"gfx/netmen1.lmp".as_ptr() as *mut c_char);
    } else {
        p = Draw_CachePic(c"gfx/dim_modm.lmp".as_ptr() as *mut c_char);
    }

    if !p.is_null() {
        M_DrawTransPic(72, f, p);
    }

    f += 19;

    if serialAvailable != 0 {
        p = Draw_CachePic(c"gfx/netmen2.lmp".as_ptr() as *mut c_char);
    } else {
        p = Draw_CachePic(c"gfx/dim_drct.lmp".as_ptr() as *mut c_char);
    }

    if !p.is_null() {
        M_DrawTransPic(72, f, p);
    }

    f += 19;
    if ipxAvailable != 0 {
        p = Draw_CachePic(c"gfx/netmen3.lmp".as_ptr() as *mut c_char);
    } else {
        p = Draw_CachePic(c"gfx/dim_ipx.lmp".as_ptr() as *mut c_char);
    }
    M_DrawTransPic(72, f, p);

    f += 19;
    if tcpipAvailable != 0 {
        p = Draw_CachePic(c"gfx/netmen4.lmp".as_ptr() as *mut c_char);
    } else {
        p = Draw_CachePic(c"gfx/dim_tcp.lmp".as_ptr() as *mut c_char);
    }
    M_DrawTransPic(72, f, p);

    if m_net_items == 5
    // JDC, could just be removed
    {
        f += 19;
        p = Draw_CachePic(c"gfx/netmen5.lmp".as_ptr() as *mut c_char);
        M_DrawTransPic(72, f, p);
    }

    f = (320 - 26 * 8) / 2;
    M_DrawTextBox(f, 134, 24, 4);
    f += 8;
    M_Print(f, 142, NET_HELP_MESSAGE[(m_net_cursor * 4 + 0) as usize].as_ptr() as *mut c_char);
    M_Print(f, 150, NET_HELP_MESSAGE[(m_net_cursor * 4 + 1) as usize].as_ptr() as *mut c_char);
    M_Print(f, 158, NET_HELP_MESSAGE[(m_net_cursor * 4 + 2) as usize].as_ptr() as *mut c_char);
    M_Print(f, 166, NET_HELP_MESSAGE[(m_net_cursor * 4 + 3) as usize].as_ptr() as *mut c_char);

    f = (host_time * 10.0) as c_int % 6;
    M_DrawTransPic(
        54,
        32 + m_net_cursor * 20,
        Draw_CachePic(va(c"gfx/menudot%i.lmp".as_ptr(), f + 1)),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_Net_Key(k: c_int) {
    loop {
        // again:
        match k {
            K_ESCAPE => M_Menu_MultiPlayer_f(),

            K_DOWNARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                m_net_cursor += 1;
                if m_net_cursor >= m_net_items {
                    m_net_cursor = 0;
                }
            }

            K_UPARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                m_net_cursor -= 1;
                if m_net_cursor < 0 {
                    m_net_cursor = m_net_items - 1;
                }
            }

            K_ENTER => {
                m_entersound = 1;

                match m_net_cursor {
                    0 => M_Menu_SerialConfig_f(),
                    1 => M_Menu_SerialConfig_f(),
                    2 => M_Menu_LanConfig_f(),
                    3 => M_Menu_LanConfig_f(),
                    4 => {} // multiprotocol
                    _ => {}
                }
            }
            _ => {}
        }

        if m_net_cursor == 0 && serialAvailable == 0 {
            continue;
        }
        if m_net_cursor == 1 && serialAvailable == 0 {
            continue;
        }
        if m_net_cursor == 2 && ipxAvailable == 0 {
            continue;
        }
        if m_net_cursor == 3 && tcpipAvailable == 0 {
            continue;
        }
        break;
    }
}

//=============================================================================
/* OPTIONS MENU */

const OPTIONS_ITEMS: c_int = 13;

const SLIDER_RANGE: c_int = 10;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Options_f() {
    key_dest = KEY_MENU;
    m_state = m_options;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_AdjustSliders(dir: c_int) {
    S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);

    match options_cursor {
        3 => {
            // screen size
            scr_viewsize.value += dir as f32 * 10.0;
            if scr_viewsize.value < 30.0 {
                scr_viewsize.value = 30.0;
            }
            if scr_viewsize.value > 120.0 {
                scr_viewsize.value = 120.0;
            }
            Cvar_SetValue(c"viewsize".as_ptr(), scr_viewsize.value);
        }
        4 => {
            // gamma
            v_gamma.value -= dir as f32 * 0.05;
            if v_gamma.value < 0.5 {
                v_gamma.value = 0.5;
            }
            if v_gamma.value > 1.0 {
                v_gamma.value = 1.0;
            }
            Cvar_SetValue(c"gamma".as_ptr(), v_gamma.value);
        }
        5 => {
            // mouse speed
            sensitivity.value += dir as f32 * 0.5;
            if sensitivity.value < 1.0 {
                sensitivity.value = 1.0;
            }
            if sensitivity.value > 11.0 {
                sensitivity.value = 11.0;
            }
            Cvar_SetValue(c"sensitivity".as_ptr(), sensitivity.value);
        }
        6 => {
            // music volume
            bgmvolume.value += dir as f32 * 0.1;
            if bgmvolume.value < 0.0 {
                bgmvolume.value = 0.0;
            }
            if bgmvolume.value > 1.0 {
                bgmvolume.value = 1.0;
            }
            Cvar_SetValue(c"bgmvolume".as_ptr(), bgmvolume.value);
        }
        7 => {
            // sfx volume
            volume.value += dir as f32 * 0.1;
            if volume.value < 0.0 {
                volume.value = 0.0;
            }
            if volume.value > 1.0 {
                volume.value = 1.0;
            }
            Cvar_SetValue(c"volume".as_ptr(), volume.value);
        }

        8 => {
            // allways run
            if cl_forwardspeed.value > 200.0 {
                Cvar_SetValue(c"cl_forwardspeed".as_ptr(), 200.0);
                Cvar_SetValue(c"cl_backspeed".as_ptr(), 200.0);
            } else {
                Cvar_SetValue(c"cl_forwardspeed".as_ptr(), 400.0);
                Cvar_SetValue(c"cl_backspeed".as_ptr(), 400.0);
            }
        }

        9 => {
            // invert mouse
            Cvar_SetValue(c"m_pitch".as_ptr(), -m_pitch.value);
        }

        10 => {
            // lookspring
            Cvar_SetValue(c"lookspring".as_ptr(), (lookspring.value == 0.0) as c_int as f32);
        }

        11 => {
            // lookstrafe
            Cvar_SetValue(c"lookstrafe".as_ptr(), (lookstrafe.value == 0.0) as c_int as f32);
        }
        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawSlider(x: c_int, y: c_int, mut range: f32) {
    if range < 0.0 {
        range = 0.0;
    }
    if range > 1.0 {
        range = 1.0;
    }
    M_DrawCharacter(x - 8, y, 128);
    let mut i = 0;
    while i < SLIDER_RANGE {
        M_DrawCharacter(x + i * 8, y, 129);
        i += 1;
    }
    M_DrawCharacter(x + i * 8, y, 130);
    // C: x + (SLIDER_RANGE-1)*8*range, computed in float then truncated to int.
    // x (int) promotes to float for the add, then the result truncates back to int.
    M_DrawCharacter(
        (x as f32 + (SLIDER_RANGE - 1) as f32 * 8.0 * range) as c_int,
        y,
        131,
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_DrawCheckbox(x: c_int, y: c_int, on: c_int) {
    if on != 0 {
        M_Print(x, y, c"on".as_ptr() as *mut c_char);
    } else {
        M_Print(x, y, c"off".as_ptr() as *mut c_char);
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Options_Draw() {
    let mut r: f32;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    let p = Draw_CachePic(c"gfx/p_option.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    M_Print(16, 32, c"    Customize controls".as_ptr() as *mut c_char);
    M_Print(16, 40, c"         Go to console".as_ptr() as *mut c_char);
    M_Print(16, 48, c"     Reset to defaults".as_ptr() as *mut c_char);

    M_Print(16, 56, c"           Screen size".as_ptr() as *mut c_char);
    r = (scr_viewsize.value - 30.0) / (120.0 - 30.0);
    M_DrawSlider(220, 56, r);

    M_Print(16, 64, c"            Brightness".as_ptr() as *mut c_char);
    r = (1.0 - v_gamma.value) / 0.5;
    M_DrawSlider(220, 64, r);

    M_Print(16, 72, c"           Mouse Speed".as_ptr() as *mut c_char);
    r = (sensitivity.value - 1.0) / 10.0;
    M_DrawSlider(220, 72, r);

    M_Print(16, 80, c"       CD Music Volume".as_ptr() as *mut c_char);
    r = bgmvolume.value;
    M_DrawSlider(220, 80, r);

    M_Print(16, 88, c"          Sound Volume".as_ptr() as *mut c_char);
    r = volume.value;
    M_DrawSlider(220, 88, r);

    M_Print(16, 96, c"            Always Run".as_ptr() as *mut c_char);
    M_DrawCheckbox(220, 96, (cl_forwardspeed.value > 200.0) as c_int);

    M_Print(16, 104, c"          Invert Mouse".as_ptr() as *mut c_char);
    M_DrawCheckbox(220, 104, (m_pitch.value < 0.0) as c_int);

    M_Print(16, 112, c"            Lookspring".as_ptr() as *mut c_char);
    M_DrawCheckbox(220, 112, (lookspring.value != 0.0) as c_int);

    M_Print(16, 120, c"            Lookstrafe".as_ptr() as *mut c_char);
    M_DrawCheckbox(220, 120, (lookstrafe.value != 0.0) as c_int);

    if addr_of!(vid_menudrawfn).read().is_some() {
        M_Print(16, 128, c"         Video Options".as_ptr() as *mut c_char);
    }

    // cursor
    M_DrawCharacter(
        200,
        32 + options_cursor * 8,
        12 + ((realtime * 4.0) as c_int & 1),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_Options_Key(k: c_int) {
    match k {
        K_ESCAPE => M_Menu_Main_f(),

        K_ENTER => {
            m_entersound = 1;
            match options_cursor {
                0 => M_Menu_Keys_f(),
                1 => {
                    m_state = m_none;
                    Con_ToggleConsole_f();
                }
                2 => {
                    Cbuf_AddText(c"exec default.cfg\n".as_ptr());
                }
                12 => M_Menu_Video_f(),
                _ => M_AdjustSliders(1),
            }
            return;
        }

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            options_cursor -= 1;
            if options_cursor < 0 {
                options_cursor = OPTIONS_ITEMS - 1;
            }
        }

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            options_cursor += 1;
            if options_cursor >= OPTIONS_ITEMS {
                options_cursor = 0;
            }
        }

        K_LEFTARROW => M_AdjustSliders(-1),

        K_RIGHTARROW => M_AdjustSliders(1),
        _ => {}
    }

    if options_cursor == 12 && addr_of!(vid_menudrawfn).read().is_none() {
        if k == K_UPARROW {
            options_cursor = 11;
        } else {
            options_cursor = 0;
        }
    }
}

//=============================================================================
/* KEYS MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Keys_f() {
    key_dest = KEY_MENU;
    m_state = m_keys;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_FindKeysForCommand(command: *mut c_char, twokeys: *mut c_int) {
    *twokeys.add(0) = -1;
    *twokeys.add(1) = -1;
    let l = strlen(command);
    let mut count = 0;

    for j in 0..256 {
        let b = keybindings[j];
        if b.is_null() {
            continue;
        }
        if strncmp(b, command, l) == 0 {
            *twokeys.add(count) = j as c_int;
            count += 1;
            if count == 2 {
                break;
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_UnbindCommand(command: *mut c_char) {
    let l = strlen(command);

    for j in 0..256 {
        let b = keybindings[j];
        if b.is_null() {
            continue;
        }
        if strncmp(b, command, l) == 0 {
            Key_SetBinding(j as c_int, c"".as_ptr() as *mut c_char);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Keys_Draw() {
    let mut keys = [0 as c_int; 2];

    let p = Draw_CachePic(c"gfx/ttl_cstm.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    if bind_grab != 0 {
        M_Print(12, 32, c"Press a key or button for this action".as_ptr() as *mut c_char);
    } else {
        M_Print(18, 32, c"Enter to change, backspace to clear".as_ptr() as *mut c_char);
    }

    // search for known bindings
    for i in 0..NUMCOMMANDS {
        let y = 48 + 8 * i;

        M_Print(16, y, BINDNAMES[i as usize].1.as_ptr() as *mut c_char);

        let _l = strlen(BINDNAMES[i as usize].0.as_ptr());

        M_FindKeysForCommand(
            BINDNAMES[i as usize].0.as_ptr() as *mut c_char,
            keys.as_mut_ptr(),
        );

        if keys[0] == -1 {
            M_Print(140, y, c"???".as_ptr() as *mut c_char);
        } else {
            let name = Key_KeynumToString(keys[0]);
            M_Print(140, y, name);
            let x = strlen(name) as c_int * 8;
            if keys[1] != -1 {
                M_Print(140 + x + 8, y, c"or".as_ptr() as *mut c_char);
                M_Print(140 + x + 32, y, Key_KeynumToString(keys[1]));
            }
        }
    }

    if bind_grab != 0 {
        M_DrawCharacter(130, 48 + keys_cursor * 8, b'=' as c_int);
    } else {
        M_DrawCharacter(
            130,
            48 + keys_cursor * 8,
            12 + ((realtime * 4.0) as c_int & 1),
        );
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Keys_Key(k: c_int) {
    let mut cmd = [0 as c_char; 80];
    let mut keys = [0 as c_int; 2];

    if bind_grab != 0 {
        // defining a key
        S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
        if k == K_ESCAPE {
            bind_grab = 0;
        } else if k != '`' as c_int {
            sprintf(
                cmd.as_mut_ptr(),
                c"bind \"%s\" \"%s\"\n".as_ptr(),
                Key_KeynumToString(k),
                BINDNAMES[keys_cursor as usize].0.as_ptr(),
            );
            Cbuf_InsertText(cmd.as_ptr());
        }

        bind_grab = 0;
        return;
    }

    match k {
        K_ESCAPE => M_Menu_Options_f(),

        K_LEFTARROW | K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            keys_cursor -= 1;
            if keys_cursor < 0 {
                keys_cursor = NUMCOMMANDS - 1;
            }
        }

        K_DOWNARROW | K_RIGHTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            keys_cursor += 1;
            if keys_cursor >= NUMCOMMANDS {
                keys_cursor = 0;
            }
        }

        K_ENTER => {
            // go into bind mode
            M_FindKeysForCommand(
                BINDNAMES[keys_cursor as usize].0.as_ptr() as *mut c_char,
                keys.as_mut_ptr(),
            );
            S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
            if keys[1] != -1 {
                M_UnbindCommand(BINDNAMES[keys_cursor as usize].0.as_ptr() as *mut c_char);
            }
            bind_grab = 1;
        }

        K_BACKSPACE | K_DEL => {
            // delete bindings
            S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
            M_UnbindCommand(BINDNAMES[keys_cursor as usize].0.as_ptr() as *mut c_char);
        }
        _ => {}
    }
}

//=============================================================================
/* VIDEO MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Video_f() {
    key_dest = KEY_MENU;
    m_state = m_video;
    m_entersound = 1;
}

#[no_mangle]
pub unsafe extern "C" fn M_Video_Draw() {
    if let Some(f) = addr_of!(vid_menudrawfn).read() {
        f();
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Video_Key(key: c_int) {
    if let Some(f) = vid_menukeyfn {
        f(key);
    }
}

//=============================================================================
/* HELP MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Help_f() {
    key_dest = KEY_MENU;
    m_state = m_help;
    m_entersound = 1;
    help_page = 0;
}

#[no_mangle]
pub unsafe extern "C" fn M_Help_Draw() {
    M_DrawPic(0, 0, Draw_CachePic(va(c"gfx/help%i.lmp".as_ptr(), help_page)));
}

#[no_mangle]
pub unsafe extern "C" fn M_Help_Key(key: c_int) {
    match key {
        K_ESCAPE => M_Menu_Main_f(),

        K_UPARROW | K_RIGHTARROW => {
            m_entersound = 1;
            help_page += 1;
            if help_page >= NUM_HELP_PAGES {
                help_page = 0;
            }
        }

        K_DOWNARROW | K_LEFTARROW => {
            m_entersound = 1;
            help_page -= 1;
            if help_page < 0 {
                help_page = NUM_HELP_PAGES - 1;
            }
        }
        _ => {}
    }
}

//=============================================================================
/* QUIT MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Quit_f() {
    if m_state == m_quit {
        return;
    }
    wasInMenus = (key_dest == KEY_MENU) as c_int;
    key_dest = KEY_MENU;
    m_quit_prevstate = m_state;
    m_state = m_quit;
    m_entersound = 1;
    msgNumber = rand() & 7;
}

#[no_mangle]
pub unsafe extern "C" fn M_Quit_Key(key: c_int) {
    const N_LOWER: c_int = b'n' as c_int;
    const N_UPPER: c_int = b'N' as c_int;
    const Y_LOWER: c_int = b'y' as c_int;
    const Y_UPPER: c_int = b'Y' as c_int;
    match key {
        K_ESCAPE | N_LOWER | N_UPPER => {
            if wasInMenus != 0 {
                m_state = m_quit_prevstate;
                m_entersound = 1;
            } else {
                key_dest = KEY_GAME;
                m_state = m_none;
            }
        }

        Y_UPPER | Y_LOWER => {
            key_dest = KEY_CONSOLE;
            Host_Quit_f();
        }

        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_Quit_Draw() {
    if wasInMenus != 0 {
        m_state = m_quit_prevstate;
        m_recursiveDraw = 1;
        M_Draw();
        m_state = m_quit;
    }

    M_DrawTextBox(56, 76, 24, 4);
    M_Print(64, 84, QUIT_MESSAGE[(msgNumber * 4 + 0) as usize].as_ptr() as *mut c_char);
    M_Print(64, 92, QUIT_MESSAGE[(msgNumber * 4 + 1) as usize].as_ptr() as *mut c_char);
    M_Print(64, 100, QUIT_MESSAGE[(msgNumber * 4 + 2) as usize].as_ptr() as *mut c_char);
    M_Print(64, 108, QUIT_MESSAGE[(msgNumber * 4 + 3) as usize].as_ptr() as *mut c_char);
}

//=============================================================================

/* SERIAL CONFIG MENU */

const NUM_SERIALCONFIG_CMDS: c_int = 6;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_SerialConfig_f() {
    let mut port: c_int = 0;
    let mut baudrate: c_int = 0;
    let mut useModem: c_int = 0;

    key_dest = KEY_MENU;
    m_state = m_serialconfig;
    m_entersound = 1;
    if JoiningGame() && SerialConfig() {
        serialConfig_cursor = 4;
    } else {
        serialConfig_cursor = 5;
    }

    (GetComPortConfig.unwrap())(
        0,
        addr_of_mut!(port),
        addr_of_mut!(serialConfig_irq),
        addr_of_mut!(baudrate),
        addr_of_mut!(useModem),
    );

    // map uart's port to COMx
    let mut n = 0;
    while n < 4 {
        if ISA_uarts[n as usize] == port {
            break;
        }
        n += 1;
    }
    if n == 4 {
        n = 0;
        serialConfig_irq = 4;
    }
    serialConfig_comport = n + 1;

    // map baudrate to index
    let mut n = 0;
    while n < 6 {
        if serialConfig_baudrate[n as usize] == baudrate {
            break;
        }
        n += 1;
    }
    if n == 6 {
        n = 5;
    }
    serialConfig_baud = n;

    m_return_onerror = 0;
    m_return_reason[0] = 0;
}

#[no_mangle]
pub unsafe extern "C" fn M_SerialConfig_Draw() {
    let p: *mut qpic_t;
    let mut basex: c_int;
    let startJoin: *const c_char;
    let directModem: *const c_char;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    basex = (320 - (*p).width) / 2;
    M_DrawPic(basex, 4, p);

    if StartingGame() {
        startJoin = c"New Game".as_ptr();
    } else {
        startJoin = c"Join Game".as_ptr();
    }
    if SerialConfig() {
        directModem = c"Modem".as_ptr();
    } else {
        directModem = c"Direct Connect".as_ptr();
    }
    M_Print(basex, 32, va(c"%s - %s".as_ptr(), startJoin, directModem));
    basex += 8;

    M_Print(basex, serialConfig_cursor_table[0], c"Port".as_ptr() as *mut c_char);
    M_DrawTextBox(160, 40, 4, 1);
    M_Print(
        168,
        serialConfig_cursor_table[0],
        va(c"COM%u".as_ptr(), serialConfig_comport),
    );

    M_Print(basex, serialConfig_cursor_table[1], c"IRQ".as_ptr() as *mut c_char);
    M_DrawTextBox(160, serialConfig_cursor_table[1] - 8, 1, 1);
    M_Print(
        168,
        serialConfig_cursor_table[1],
        va(c"%u".as_ptr(), serialConfig_irq),
    );

    M_Print(basex, serialConfig_cursor_table[2], c"Baud".as_ptr() as *mut c_char);
    M_DrawTextBox(160, serialConfig_cursor_table[2] - 8, 5, 1);
    M_Print(
        168,
        serialConfig_cursor_table[2],
        va(
            c"%u".as_ptr(),
            serialConfig_baudrate[serialConfig_baud as usize],
        ),
    );

    if SerialConfig() {
        M_Print(
            basex,
            serialConfig_cursor_table[3],
            c"Modem Setup...".as_ptr() as *mut c_char,
        );
        if JoiningGame() {
            M_Print(
                basex,
                serialConfig_cursor_table[4],
                c"Phone number".as_ptr() as *mut c_char,
            );
            M_DrawTextBox(160, serialConfig_cursor_table[4] - 8, 16, 1);
            M_Print(168, serialConfig_cursor_table[4], cstr_mut(addr_of_mut!(serialConfig_phone)));
        }
    }

    if JoiningGame() {
        M_DrawTextBox(basex, serialConfig_cursor_table[5] - 8, 7, 1);
        M_Print(
            basex + 8,
            serialConfig_cursor_table[5],
            c"Connect".as_ptr() as *mut c_char,
        );
    } else {
        M_DrawTextBox(basex, serialConfig_cursor_table[5] - 8, 2, 1);
        M_Print(basex + 8, serialConfig_cursor_table[5], c"OK".as_ptr() as *mut c_char);
    }

    M_DrawCharacter(
        basex - 8,
        serialConfig_cursor_table[serialConfig_cursor as usize],
        12 + ((realtime * 4.0) as c_int & 1),
    );

    if serialConfig_cursor == 4 {
        M_DrawCharacter(
            168 + 8 * strlen(addr_of!(serialConfig_phone) as *const c_char) as c_int,
            serialConfig_cursor_table[serialConfig_cursor as usize],
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    if m_return_reason[0] != 0 {
        M_PrintWhite(basex, 148, cstr_mut(addr_of_mut!(m_return_reason)));
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_SerialConfig_Key(key: c_int) {
    // Mirrors the C `for (;;)` fallthrough shape (see M_Setup_Key).
    #[allow(clippy::never_loop)]
    'forward: loop {
        match key {
            K_ESCAPE => M_Menu_Net_f(),

            K_UPARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                serialConfig_cursor -= 1;
                if serialConfig_cursor < 0 {
                    serialConfig_cursor = NUM_SERIALCONFIG_CMDS - 1;
                }
            }

            K_DOWNARROW => {
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
                serialConfig_cursor += 1;
                if serialConfig_cursor >= NUM_SERIALCONFIG_CMDS {
                    serialConfig_cursor = 0;
                }
            }

            K_LEFTARROW => {
                if serialConfig_cursor > 2 {
                    break 'forward;
                }
                S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);

                if serialConfig_cursor == 0 {
                    serialConfig_comport -= 1;
                    if serialConfig_comport == 0 {
                        serialConfig_comport = 4;
                    }
                    serialConfig_irq = ISA_IRQs[(serialConfig_comport - 1) as usize];
                }

                if serialConfig_cursor == 1 {
                    serialConfig_irq -= 1;
                    if serialConfig_irq == 6 {
                        serialConfig_irq = 5;
                    }
                    if serialConfig_irq == 1 {
                        serialConfig_irq = 7;
                    }
                }

                if serialConfig_cursor == 2 {
                    serialConfig_baud -= 1;
                    if serialConfig_baud < 0 {
                        serialConfig_baud = 5;
                    }
                }
            }

            K_RIGHTARROW => {
                if serialConfig_cursor > 2 {
                    break 'forward;
                }
                // forward:
                serial_forward();
            }

            K_ENTER => {
                if serialConfig_cursor < 3 {
                    // goto forward
                    serial_forward();
                    break 'forward;
                }

                m_entersound = 1;

                if serialConfig_cursor == 3 {
                    (SetComPortConfig.unwrap())(
                        0,
                        ISA_uarts[(serialConfig_comport - 1) as usize],
                        serialConfig_irq,
                        serialConfig_baudrate[serialConfig_baud as usize],
                        SerialConfig() as c_int,
                    );

                    M_Menu_ModemConfig_f();
                    break 'forward;
                }

                if serialConfig_cursor == 4 {
                    serialConfig_cursor = 5;
                    break 'forward;
                }

                // serialConfig_cursor == 5 (OK/CONNECT)
                (SetComPortConfig.unwrap())(
                    0,
                    ISA_uarts[(serialConfig_comport - 1) as usize],
                    serialConfig_irq,
                    serialConfig_baudrate[serialConfig_baud as usize],
                    SerialConfig() as c_int,
                );

                M_ConfigureNetSubsystem();

                if StartingGame() {
                    M_Menu_GameOptions_f();
                    break 'forward;
                }

                m_return_state = m_state;
                m_return_onerror = 1;
                key_dest = KEY_GAME;
                m_state = m_none;

                if SerialConfig() {
                    Cbuf_AddText(va(
                        c"connect \"%s\"\n".as_ptr(),
                        addr_of!(serialConfig_phone) as *const c_char,
                    ));
                } else {
                    Cbuf_AddText(c"connect\n".as_ptr());
                }
            }

            K_BACKSPACE => {
                if serialConfig_cursor == 4 {
                    let n = strlen(addr_of!(serialConfig_phone) as *const c_char);
                    if n != 0 {
                        serialConfig_phone[n - 1] = 0;
                    }
                }
            }

            _ => {
                if key < 32 || key > 127 {
                    break 'forward;
                }
                if serialConfig_cursor == 4 {
                    let n = strlen(addr_of!(serialConfig_phone) as *const c_char) as c_int;
                    if n < 15 {
                        serialConfig_phone[(n + 1) as usize] = 0;
                        serialConfig_phone[n as usize] = key as c_char;
                    }
                }
            }
        }
        break 'forward;
    }

    if DirectConfig() && (serialConfig_cursor == 3 || serialConfig_cursor == 4) {
        if key == K_UPARROW {
            serialConfig_cursor = 2;
        } else {
            serialConfig_cursor = 5;
        }
    }

    if SerialConfig() && StartingGame() && serialConfig_cursor == 4 {
        if key == K_UPARROW {
            serialConfig_cursor = 3;
        } else {
            serialConfig_cursor = 5;
        }
    }
}

// menu.c's `forward:` block in M_SerialConfig_Key, factored out.
unsafe fn serial_forward() {
    S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);

    if serialConfig_cursor == 0 {
        serialConfig_comport += 1;
        if serialConfig_comport > 4 {
            serialConfig_comport = 1;
        }
        serialConfig_irq = ISA_IRQs[(serialConfig_comport - 1) as usize];
    }

    if serialConfig_cursor == 1 {
        serialConfig_irq += 1;
        if serialConfig_irq == 6 {
            serialConfig_irq = 7;
        }
        if serialConfig_irq == 8 {
            serialConfig_irq = 2;
        }
    }

    if serialConfig_cursor == 2 {
        serialConfig_baud += 1;
        if serialConfig_baud > 5 {
            serialConfig_baud = 0;
        }
    }
}

//=============================================================================
/* MODEM CONFIG MENU */

const NUM_MODEMCONFIG_CMDS: c_int = 5;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_ModemConfig_f() {
    key_dest = KEY_MENU;
    m_state = m_modemconfig;
    m_entersound = 1;
    (GetModemConfig.unwrap())(
        0,
        addr_of_mut!(modemConfig_dialing),
        cstr_mut(addr_of_mut!(modemConfig_clear)),
        cstr_mut(addr_of_mut!(modemConfig_init)),
        cstr_mut(addr_of_mut!(modemConfig_hangup)),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_ModemConfig_Draw() {
    let p: *mut qpic_t;
    let mut basex: c_int;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    basex = (320 - (*p).width) / 2;
    M_DrawPic(basex, 4, p);
    basex += 8;

    if modemConfig_dialing == b'P' as c_char {
        M_Print(
            basex,
            modemConfig_cursor_table[0],
            c"Pulse Dialing".as_ptr() as *mut c_char,
        );
    } else {
        M_Print(
            basex,
            modemConfig_cursor_table[0],
            c"Touch Tone Dialing".as_ptr() as *mut c_char,
        );
    }

    M_Print(basex, modemConfig_cursor_table[1], c"Clear".as_ptr() as *mut c_char);
    M_DrawTextBox(basex, modemConfig_cursor_table[1] + 4, 16, 1);
    M_Print(
        basex + 8,
        modemConfig_cursor_table[1] + 12,
        cstr_mut(addr_of_mut!(modemConfig_clear)),
    );
    if modemConfig_cursor == 1 {
        M_DrawCharacter(
            basex + 8 + 8 * strlen(addr_of!(modemConfig_clear) as *const c_char) as c_int,
            modemConfig_cursor_table[1] + 12,
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    M_Print(basex, modemConfig_cursor_table[2], c"Init".as_ptr() as *mut c_char);
    M_DrawTextBox(basex, modemConfig_cursor_table[2] + 4, 30, 1);
    M_Print(
        basex + 8,
        modemConfig_cursor_table[2] + 12,
        cstr_mut(addr_of_mut!(modemConfig_init)),
    );
    if modemConfig_cursor == 2 {
        M_DrawCharacter(
            basex + 8 + 8 * strlen(addr_of!(modemConfig_init) as *const c_char) as c_int,
            modemConfig_cursor_table[2] + 12,
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    M_Print(basex, modemConfig_cursor_table[3], c"Hangup".as_ptr() as *mut c_char);
    M_DrawTextBox(basex, modemConfig_cursor_table[3] + 4, 16, 1);
    M_Print(
        basex + 8,
        modemConfig_cursor_table[3] + 12,
        cstr_mut(addr_of_mut!(modemConfig_hangup)),
    );
    if modemConfig_cursor == 3 {
        M_DrawCharacter(
            basex + 8 + 8 * strlen(addr_of!(modemConfig_hangup) as *const c_char) as c_int,
            modemConfig_cursor_table[3] + 12,
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    M_DrawTextBox(basex, modemConfig_cursor_table[4] - 8, 2, 1);
    M_Print(basex + 8, modemConfig_cursor_table[4], c"OK".as_ptr() as *mut c_char);

    M_DrawCharacter(
        basex - 8,
        modemConfig_cursor_table[modemConfig_cursor as usize],
        12 + ((realtime * 4.0) as c_int & 1),
    );
}

#[no_mangle]
pub unsafe extern "C" fn M_ModemConfig_Key(key: c_int) {
    match key {
        K_ESCAPE => M_Menu_SerialConfig_f(),

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            modemConfig_cursor -= 1;
            if modemConfig_cursor < 0 {
                modemConfig_cursor = NUM_MODEMCONFIG_CMDS - 1;
            }
        }

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            modemConfig_cursor += 1;
            if modemConfig_cursor >= NUM_MODEMCONFIG_CMDS {
                modemConfig_cursor = 0;
            }
        }

        K_LEFTARROW | K_RIGHTARROW => {
            if modemConfig_cursor == 0 {
                if modemConfig_dialing == b'P' as c_char {
                    modemConfig_dialing = b'T' as c_char;
                } else {
                    modemConfig_dialing = b'P' as c_char;
                }
                S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            }
        }

        K_ENTER => {
            if modemConfig_cursor == 0 {
                if modemConfig_dialing == b'P' as c_char {
                    modemConfig_dialing = b'T' as c_char;
                } else {
                    modemConfig_dialing = b'P' as c_char;
                }
                m_entersound = 1;
            }

            if modemConfig_cursor == 4 {
                (SetModemConfig.unwrap())(
                    0,
                    va(c"%c".as_ptr(), modemConfig_dialing as c_int),
                    cstr_mut(addr_of_mut!(modemConfig_clear)),
                    cstr_mut(addr_of_mut!(modemConfig_init)),
                    cstr_mut(addr_of_mut!(modemConfig_hangup)),
                );
                m_entersound = 1;
                M_Menu_SerialConfig_f();
            }
        }

        K_BACKSPACE => {
            if modemConfig_cursor == 1 {
                let n = strlen(addr_of!(modemConfig_clear) as *const c_char);
                if n != 0 {
                    modemConfig_clear[n - 1] = 0;
                }
            }

            if modemConfig_cursor == 2 {
                let n = strlen(addr_of!(modemConfig_init) as *const c_char);
                if n != 0 {
                    modemConfig_init[n - 1] = 0;
                }
            }

            if modemConfig_cursor == 3 {
                let n = strlen(addr_of!(modemConfig_hangup) as *const c_char);
                if n != 0 {
                    modemConfig_hangup[n - 1] = 0;
                }
            }
        }

        _ => {
            if key < 32 || key > 127 {
                return;
            }

            if modemConfig_cursor == 1 {
                let n = strlen(addr_of!(modemConfig_clear) as *const c_char) as c_int;
                if n < 15 {
                    modemConfig_clear[(n + 1) as usize] = 0;
                    modemConfig_clear[n as usize] = key as c_char;
                }
            }

            if modemConfig_cursor == 2 {
                let n = strlen(addr_of!(modemConfig_init) as *const c_char) as c_int;
                if n < 29 {
                    modemConfig_init[(n + 1) as usize] = 0;
                    modemConfig_init[n as usize] = key as c_char;
                }
            }

            if modemConfig_cursor == 3 {
                let n = strlen(addr_of!(modemConfig_hangup) as *const c_char) as c_int;
                if n < 15 {
                    modemConfig_hangup[(n + 1) as usize] = 0;
                    modemConfig_hangup[n as usize] = key as c_char;
                }
            }
        }
    }
}

//=============================================================================
/* LAN CONFIG MENU */

const NUM_LANCONFIG_CMDS: c_int = 3;

#[no_mangle]
pub unsafe extern "C" fn M_Menu_LanConfig_f() {
    key_dest = KEY_MENU;
    m_state = m_lanconfig;
    m_entersound = 1;
    if lanConfig_cursor == -1 {
        if JoiningGame() && TCPIPConfig() {
            lanConfig_cursor = 2;
        } else {
            lanConfig_cursor = 1;
        }
    }
    if StartingGame() && lanConfig_cursor == 2 {
        lanConfig_cursor = 1;
    }
    lanConfig_port = DEFAULTnet_hostport;
    sprintf(
        cstr_mut(addr_of_mut!(lanConfig_portname)),
        c"%u".as_ptr(),
        lanConfig_port,
    );

    m_return_onerror = 0;
    m_return_reason[0] = 0;
}

#[no_mangle]
pub unsafe extern "C" fn M_LanConfig_Draw() {
    let p: *mut qpic_t;
    let mut basex: c_int;
    let startJoin: *const c_char;
    let protocol: *const c_char;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    basex = (320 - (*p).width) / 2;
    M_DrawPic(basex, 4, p);

    if StartingGame() {
        startJoin = c"New Game".as_ptr();
    } else {
        startJoin = c"Join Game".as_ptr();
    }
    if IPXConfig() {
        protocol = c"IPX".as_ptr();
    } else {
        protocol = c"TCP/IP".as_ptr();
    }
    M_Print(basex, 32, va(c"%s - %s".as_ptr(), startJoin, protocol));
    basex += 8;

    M_Print(basex, 52, c"Address:".as_ptr() as *mut c_char);
    if IPXConfig() {
        M_Print(basex + 9 * 8, 52, addr_of!(my_ipx_address) as *mut c_char);
    } else {
        M_Print(basex + 9 * 8, 52, addr_of!(my_tcpip_address) as *mut c_char);
    }

    M_Print(basex, lanConfig_cursor_table[0], c"Port".as_ptr() as *mut c_char);
    M_DrawTextBox(basex + 8 * 8, lanConfig_cursor_table[0] - 8, 6, 1);
    M_Print(basex + 9 * 8, lanConfig_cursor_table[0], cstr_mut(addr_of_mut!(lanConfig_portname)));

    if JoiningGame() {
        M_Print(
            basex,
            lanConfig_cursor_table[1],
            c"Search for local games...".as_ptr() as *mut c_char,
        );
        M_Print(basex, 108, c"Join game at:".as_ptr() as *mut c_char);
        M_DrawTextBox(basex + 8, lanConfig_cursor_table[2] - 8, 22, 1);
        M_Print(basex + 16, lanConfig_cursor_table[2], cstr_mut(addr_of_mut!(lanConfig_joinname)));
    } else {
        M_DrawTextBox(basex, lanConfig_cursor_table[1] - 8, 2, 1);
        M_Print(basex + 8, lanConfig_cursor_table[1], c"OK".as_ptr() as *mut c_char);
    }

    M_DrawCharacter(
        basex - 8,
        lanConfig_cursor_table[lanConfig_cursor as usize],
        12 + ((realtime * 4.0) as c_int & 1),
    );

    if lanConfig_cursor == 0 {
        M_DrawCharacter(
            basex + 9 * 8 + 8 * strlen(addr_of!(lanConfig_portname) as *const c_char) as c_int,
            lanConfig_cursor_table[0],
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    if lanConfig_cursor == 2 {
        M_DrawCharacter(
            basex + 16 + 8 * strlen(addr_of!(lanConfig_joinname) as *const c_char) as c_int,
            lanConfig_cursor_table[2],
            10 + ((realtime * 4.0) as c_int & 1),
        );
    }

    if m_return_reason[0] != 0 {
        M_PrintWhite(basex, 148, cstr_mut(addr_of_mut!(m_return_reason)));
    }
}

#[no_mangle]
// M_LanConfig_Key keeps the vanilla dead store `l = lanConfig_port;` in the
// overflow branch (the C discards l there; lanConfig_port is intentionally
// left unchanged for ports > 65535).
#[allow(unused_assignments)]
pub unsafe extern "C" fn M_LanConfig_Key(key: c_int) {
    let mut l: c_int;

    match key {
        K_ESCAPE => M_Menu_Net_f(),

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            lanConfig_cursor -= 1;
            if lanConfig_cursor < 0 {
                lanConfig_cursor = NUM_LANCONFIG_CMDS - 1;
            }
        }

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            lanConfig_cursor += 1;
            if lanConfig_cursor >= NUM_LANCONFIG_CMDS {
                lanConfig_cursor = 0;
            }
        }

        K_ENTER => {
            'enter: {
                if lanConfig_cursor == 0 {
                    break 'enter;
                }

                m_entersound = 1;

                M_ConfigureNetSubsystem();

                if lanConfig_cursor == 1 {
                    if StartingGame() {
                        M_Menu_GameOptions_f();
                        break 'enter;
                    }
                    M_Menu_Search_f();
                    break 'enter;
                }

                if lanConfig_cursor == 2 {
                    m_return_state = m_state;
                    m_return_onerror = 1;
                    key_dest = KEY_GAME;
                    m_state = m_none;
                    Cbuf_AddText(va(
                        c"connect \"%s\"\n".as_ptr(),
                        addr_of!(lanConfig_joinname) as *const c_char,
                    ));
                    break 'enter;
                }
            }
        }

        K_BACKSPACE => {
            if lanConfig_cursor == 0 {
                let n = strlen(addr_of!(lanConfig_portname) as *const c_char);
                if n != 0 {
                    lanConfig_portname[n - 1] = 0;
                }
            }

            if lanConfig_cursor == 2 {
                let n = strlen(addr_of!(lanConfig_joinname) as *const c_char);
                if n != 0 {
                    lanConfig_joinname[n - 1] = 0;
                }
            }
        }

        _ => 'default: {
            if key < 32 || key > 127 {
                break 'default;
            }

            if lanConfig_cursor == 2 {
                let n = strlen(addr_of!(lanConfig_joinname) as *const c_char) as c_int;
                if n < 21 {
                    lanConfig_joinname[(n + 1) as usize] = 0;
                    lanConfig_joinname[n as usize] = key as c_char;
                }
            }

            if key < '0' as c_int || key > '9' as c_int {
                break 'default;
            }
            if lanConfig_cursor == 0 {
                let n = strlen(addr_of!(lanConfig_portname) as *const c_char) as c_int;
                if n < 5 {
                    lanConfig_portname[(n + 1) as usize] = 0;
                    lanConfig_portname[n as usize] = key as c_char;
                }
            }
        }
    }

    if StartingGame() && lanConfig_cursor == 2 {
        if key == K_UPARROW {
            lanConfig_cursor = 1;
        } else {
            lanConfig_cursor = 0;
        }
    }

    l = Q_atoi(addr_of!(lanConfig_portname) as *const c_char);
    if l > 65535 {
        l = lanConfig_port;
    } else {
        lanConfig_port = l;
    }
    sprintf(
        cstr_mut(addr_of_mut!(lanConfig_portname)),
        c"%u".as_ptr(),
        lanConfig_port,
    );
}

//=============================================================================
/* GAME OPTIONS MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_GameOptions_f() {
    key_dest = KEY_MENU;
    m_state = m_gameoptions;
    m_entersound = 1;
    if maxplayers == 0 {
        maxplayers = svs.maxclients;
    }
    if maxplayers < 2 {
        maxplayers = svs.maxclientslimit;
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_GameOptions_Draw() {
    let p: *mut qpic_t;
    let mut x: c_int;

    M_DrawTransPic(16, 4, Draw_CachePic(c"gfx/qplaque.lmp".as_ptr() as *mut c_char));
    p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);

    M_DrawTextBox(152, 32, 10, 1);
    M_Print(160, 40, c"begin game".as_ptr() as *mut c_char);

    M_Print(0, 56, c"      Max players".as_ptr() as *mut c_char);
    M_Print(160, 56, va(c"%i".as_ptr(), maxplayers));

    M_Print(0, 64, c"        Game Type".as_ptr() as *mut c_char);
    if coop.value != 0.0 {
        M_Print(160, 64, c"Cooperative".as_ptr() as *mut c_char);
    } else {
        M_Print(160, 64, c"Deathmatch".as_ptr() as *mut c_char);
    }

    M_Print(0, 72, c"        Teamplay".as_ptr() as *mut c_char);
    if rogue != 0 {
        let msg: *const c_char = match teamplay.value as c_int {
            1 => c"No Friendly Fire".as_ptr(),
            2 => c"Friendly Fire".as_ptr(),
            3 => c"Tag".as_ptr(),
            4 => c"Capture the Flag".as_ptr(),
            5 => c"One Flag CTF".as_ptr(),
            6 => c"Three Team CTF".as_ptr(),
            _ => c"Off".as_ptr(),
        };
        M_Print(160, 72, msg as *mut c_char);
    } else {
        let msg: *const c_char = match teamplay.value as c_int {
            1 => c"No Friendly Fire".as_ptr(),
            2 => c"Friendly Fire".as_ptr(),
            _ => c"Off".as_ptr(),
        };
        M_Print(160, 72, msg as *mut c_char);
    }

    M_Print(0, 80, c"            Skill".as_ptr() as *mut c_char);
    if skill.value == 0.0 {
        M_Print(160, 80, c"Easy difficulty".as_ptr() as *mut c_char);
    } else if skill.value == 1.0 {
        M_Print(160, 80, c"Normal difficulty".as_ptr() as *mut c_char);
    } else if skill.value == 2.0 {
        M_Print(160, 80, c"Hard difficulty".as_ptr() as *mut c_char);
    } else {
        M_Print(160, 80, c"Nightmare difficulty".as_ptr() as *mut c_char);
    }

    M_Print(0, 88, c"       Frag Limit".as_ptr() as *mut c_char);
    if fraglimit.value == 0.0 {
        M_Print(160, 88, c"none".as_ptr() as *mut c_char);
    } else {
        M_Print(160, 88, va(c"%i frags".as_ptr(), fraglimit.value as c_int));
    }

    M_Print(0, 96, c"       Time Limit".as_ptr() as *mut c_char);
    if timelimit.value == 0.0 {
        M_Print(160, 96, c"none".as_ptr() as *mut c_char);
    } else {
        M_Print(160, 96, va(c"%i minutes".as_ptr(), timelimit.value as c_int));
    }

    M_Print(0, 112, c"         Episode".as_ptr() as *mut c_char);
    // MED 01/06/97 added hipnotic episodes
    if hipnotic != 0 {
        M_Print(
            160,
            112,
            hipnoticepisodes[startepisode as usize].description as *mut c_char,
        );
    }
    // PGM 01/07/97 added rogue episodes
    else if rogue != 0 {
        M_Print(
            160,
            112,
            rogueepisodes[startepisode as usize].description as *mut c_char,
        );
    } else {
        M_Print(
            160,
            112,
            episodes[startepisode as usize].description as *mut c_char,
        );
    }

    M_Print(0, 120, c"           Level".as_ptr() as *mut c_char);
    // MED 01/06/97 added hipnotic episodes
    if hipnotic != 0 {
        let idx =
            (hipnoticepisodes[startepisode as usize].firstLevel + startlevel) as usize;
        M_Print(160, 120, hipnoticlevels[idx].description as *mut c_char);
        M_Print(160, 128, hipnoticlevels[idx].name as *mut c_char);
    }
    // PGM 01/07/97 added rogue episodes
    else if rogue != 0 {
        let idx = (rogueepisodes[startepisode as usize].firstLevel + startlevel) as usize;
        M_Print(160, 120, roguelevels[idx].description as *mut c_char);
        M_Print(160, 128, roguelevels[idx].name as *mut c_char);
    } else {
        let idx = (episodes[startepisode as usize].firstLevel + startlevel) as usize;
        M_Print(160, 120, levels[idx].description as *mut c_char);
        M_Print(160, 128, levels[idx].name as *mut c_char);
    }

    // line cursor
    M_DrawCharacter(
        144,
        gameoptions_cursor_table[gameoptions_cursor as usize],
        12 + ((realtime * 4.0) as c_int & 1),
    );

    if m_serverInfoMessage != 0 {
        if (realtime - m_serverInfoMessageTime) < 5.0 {
            x = (320 - 26 * 8) / 2;
            M_DrawTextBox(x, 138, 24, 4);
            x += 8;
            M_Print(x, 146, c"  More than 4 players   ".as_ptr() as *mut c_char);
            M_Print(x, 154, c" requires using command ".as_ptr() as *mut c_char);
            M_Print(x, 162, c"line parameters; please ".as_ptr() as *mut c_char);
            M_Print(x, 170, c"   see techinfo.txt.    ".as_ptr() as *mut c_char);
        } else {
            m_serverInfoMessage = 0;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_NetStart_Change(dir: c_int) {
    let count: c_int;

    match gameoptions_cursor {
        1 => {
            maxplayers += dir;
            if maxplayers > svs.maxclientslimit {
                maxplayers = svs.maxclientslimit;
                m_serverInfoMessage = 1;
                m_serverInfoMessageTime = realtime;
            }
            if maxplayers < 2 {
                maxplayers = 2;
            }
        }

        2 => {
            Cvar_SetValue(c"coop".as_ptr(), if coop.value != 0.0 { 0.0 } else { 1.0 });
        }

        3 => {
            if rogue != 0 {
                count = 6;
            } else {
                count = 2;
            }

            Cvar_SetValue(c"teamplay".as_ptr(), teamplay.value + dir as f32);
            if teamplay.value > count as f32 {
                Cvar_SetValue(c"teamplay".as_ptr(), 0.0);
            } else if teamplay.value < 0.0 {
                Cvar_SetValue(c"teamplay".as_ptr(), count as f32);
            }
        }

        4 => {
            Cvar_SetValue(c"skill".as_ptr(), skill.value + dir as f32);
            if skill.value > 3.0 {
                Cvar_SetValue(c"skill".as_ptr(), 0.0);
            }
            if skill.value < 0.0 {
                Cvar_SetValue(c"skill".as_ptr(), 3.0);
            }
        }

        5 => {
            Cvar_SetValue(c"fraglimit".as_ptr(), fraglimit.value + dir as f32 * 10.0);
            if fraglimit.value > 100.0 {
                Cvar_SetValue(c"fraglimit".as_ptr(), 0.0);
            }
            if fraglimit.value < 0.0 {
                Cvar_SetValue(c"fraglimit".as_ptr(), 100.0);
            }
        }

        6 => {
            Cvar_SetValue(c"timelimit".as_ptr(), timelimit.value + dir as f32 * 5.0);
            if timelimit.value > 60.0 {
                Cvar_SetValue(c"timelimit".as_ptr(), 0.0);
            }
            if timelimit.value < 0.0 {
                Cvar_SetValue(c"timelimit".as_ptr(), 60.0);
            }
        }

        7 => {
            startepisode += dir;
            // MED 01/06/97 added hipnotic count
            let count = if hipnotic != 0 {
                6
            }
            // PGM 01/07/97 added rogue count
            // PGM 03/02/97 added 1 for dmatch episode
            else if rogue != 0 {
                4
            } else if registered.value != 0.0 {
                7
            } else {
                2
            };

            if startepisode < 0 {
                startepisode = count - 1;
            }

            if startepisode >= count {
                startepisode = 0;
            }

            startlevel = 0;
        }

        8 => {
            startlevel += dir;
            // MED 01/06/97 added hipnotic episodes
            let count = if hipnotic != 0 {
                hipnoticepisodes[startepisode as usize].levels
            }
            // PGM 01/06/97 added hipnotic episodes
            else if rogue != 0 {
                rogueepisodes[startepisode as usize].levels
            } else {
                episodes[startepisode as usize].levels
            };

            if startlevel < 0 {
                startlevel = count - 1;
            }

            if startlevel >= count {
                startlevel = 0;
            }
        }
        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_GameOptions_Key(key: c_int) {
    match key {
        K_ESCAPE => M_Menu_Net_f(),

        K_UPARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            gameoptions_cursor -= 1;
            if gameoptions_cursor < 0 {
                gameoptions_cursor = NUM_GAMEOPTIONS - 1;
            }
        }

        K_DOWNARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            gameoptions_cursor += 1;
            if gameoptions_cursor >= NUM_GAMEOPTIONS {
                gameoptions_cursor = 0;
            }
        }

        K_LEFTARROW => {
            if gameoptions_cursor == 0 {
                return;
            }
            S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);
            M_NetStart_Change(-1);
        }

        K_RIGHTARROW => {
            if gameoptions_cursor == 0 {
                return;
            }
            S_LocalSound(c"misc/menu3.wav".as_ptr() as *mut c_char);
            M_NetStart_Change(1);
        }

        K_ENTER => {
            S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
            if gameoptions_cursor == 0 {
                if sv.active != 0 {
                    Cbuf_AddText(c"disconnect\n".as_ptr());
                }
                Cbuf_AddText(c"listen 0\n".as_ptr()); // so host_netport will be re-examined
                Cbuf_AddText(va(c"maxplayers %u\n".as_ptr(), maxplayers));
                SCR_BeginLoadingPlaque();

                if hipnotic != 0 {
                    let idx =
                        (hipnoticepisodes[startepisode as usize].firstLevel + startlevel) as usize;
                    Cbuf_AddText(va(c"map %s\n".as_ptr(), hipnoticlevels[idx].name));
                } else if rogue != 0 {
                    let idx =
                        (rogueepisodes[startepisode as usize].firstLevel + startlevel) as usize;
                    Cbuf_AddText(va(c"map %s\n".as_ptr(), roguelevels[idx].name));
                } else {
                    let idx = (episodes[startepisode as usize].firstLevel + startlevel) as usize;
                    Cbuf_AddText(va(c"map %s\n".as_ptr(), levels[idx].name));
                }

                return;
            }

            M_NetStart_Change(1);
        }
        _ => {}
    }
}

//=============================================================================
/* SEARCH MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_Search_f() {
    key_dest = KEY_MENU;
    m_state = m_search;
    m_entersound = 0;
    slistSilent = 1;
    slistLocal = 0;
    searchComplete = 0;
    NET_Slist_f();
}

#[no_mangle]
pub unsafe extern "C" fn M_Search_Draw() {
    let p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);
    let x = (320 / 2) - ((12 * 8) / 2) + 4;
    M_DrawTextBox(x - 8, 32, 12, 1);
    M_Print(x, 40, c"Searching...".as_ptr() as *mut c_char);

    if slistInProgress != 0 {
        NET_Poll();
        return;
    }

    if searchComplete == 0 {
        searchComplete = 1;
        searchCompleteTime = realtime;
    }

    if hostCacheCount != 0 {
        M_Menu_ServerList_f();
        return;
    }

    M_PrintWhite(
        (320 / 2) - ((22 * 8) / 2),
        64,
        c"No Quake servers found".as_ptr() as *mut c_char,
    );
    if (realtime - searchCompleteTime) < 3.0 {
        return;
    }

    M_Menu_LanConfig_f();
}

#[no_mangle]
pub unsafe extern "C" fn M_Search_Key(_key: c_int) {}

//=============================================================================
/* SLIST MENU */

#[no_mangle]
pub unsafe extern "C" fn M_Menu_ServerList_f() {
    key_dest = KEY_MENU;
    m_state = m_slist;
    m_entersound = 1;
    slist_cursor = 0;
    m_return_onerror = 0;
    m_return_reason[0] = 0;
    slist_sorted = 0;
}

#[no_mangle]
pub unsafe extern "C" fn M_ServerList_Draw() {
    let mut string = [0 as c_char; 64];

    if slist_sorted == 0 {
        if hostCacheCount > 1 {
            let mut temp: hostcache_t = core::mem::zeroed();
            for i in 0..hostCacheCount {
                for j in (i + 1)..hostCacheCount {
                    if strcmp(
                        addr_of!(hostcache[j as usize].name) as *const c_char,
                        addr_of!(hostcache[i as usize].name) as *const c_char,
                    ) < 0
                    {
                        Q_memcpy(
                            addr_of_mut!(temp) as *mut c_void,
                            addr_of!(hostcache[j as usize]) as *const c_void,
                            core::mem::size_of::<hostcache_t>() as c_int,
                        );
                        Q_memcpy(
                            addr_of_mut!(hostcache[j as usize]) as *mut c_void,
                            addr_of!(hostcache[i as usize]) as *const c_void,
                            core::mem::size_of::<hostcache_t>() as c_int,
                        );
                        Q_memcpy(
                            addr_of_mut!(hostcache[i as usize]) as *mut c_void,
                            addr_of!(temp) as *const c_void,
                            core::mem::size_of::<hostcache_t>() as c_int,
                        );
                    }
                }
            }
        }
        slist_sorted = 1;
    }

    let p = Draw_CachePic(c"gfx/p_multi.lmp".as_ptr() as *mut c_char);
    M_DrawPic((320 - (*p).width) / 2, 4, p);
    for n in 0..hostCacheCount {
        if hostcache[n as usize].maxusers != 0 {
            sprintf(
                string.as_mut_ptr(),
                c"%-15.15s %-15.15s %2u/%2u\n".as_ptr(),
                addr_of!(hostcache[n as usize].name) as *const c_char,
                addr_of!(hostcache[n as usize].map) as *const c_char,
                hostcache[n as usize].users,
                hostcache[n as usize].maxusers,
            );
        } else {
            sprintf(
                string.as_mut_ptr(),
                c"%-15.15s %-15.15s\n".as_ptr(),
                addr_of!(hostcache[n as usize].name) as *const c_char,
                addr_of!(hostcache[n as usize].map) as *const c_char,
            );
        }
        M_Print(16, 32 + 8 * n, string.as_mut_ptr());
    }
    M_DrawCharacter(0, 32 + slist_cursor * 8, 12 + ((realtime * 4.0) as c_int & 1));

    if m_return_reason[0] != 0 {
        M_PrintWhite(16, 148, cstr_mut(addr_of_mut!(m_return_reason)));
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_ServerList_Key(k: c_int) {
    match k {
        K_ESCAPE => M_Menu_LanConfig_f(),

        K_SPACE => M_Menu_Search_f(),

        K_UPARROW | K_LEFTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            slist_cursor -= 1;
            if slist_cursor < 0 {
                slist_cursor = hostCacheCount - 1;
            }
        }

        K_DOWNARROW | K_RIGHTARROW => {
            S_LocalSound(c"misc/menu1.wav".as_ptr() as *mut c_char);
            slist_cursor += 1;
            if slist_cursor >= hostCacheCount {
                slist_cursor = 0;
            }
        }

        K_ENTER => {
            S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
            m_return_state = m_state;
            m_return_onerror = 1;
            slist_sorted = 0;
            key_dest = KEY_GAME;
            m_state = m_none;
            Cbuf_AddText(va(
                c"connect \"%s\"\n".as_ptr(),
                addr_of!(hostcache[slist_cursor as usize].cname) as *const c_char,
            ));
        }

        _ => {}
    }
}

//=============================================================================
/* Menu Subsystem */

#[no_mangle]
pub unsafe extern "C" fn M_Init() {
    Cmd_AddCommand(c"togglemenu".as_ptr(), Some(M_ToggleMenu_f));

    Cmd_AddCommand(c"menu_main".as_ptr(), Some(M_Menu_Main_f));
    Cmd_AddCommand(c"menu_singleplayer".as_ptr(), Some(M_Menu_SinglePlayer_f));
    Cmd_AddCommand(c"menu_load".as_ptr(), Some(M_Menu_Load_f));
    Cmd_AddCommand(c"menu_save".as_ptr(), Some(M_Menu_Save_f));
    Cmd_AddCommand(c"menu_multiplayer".as_ptr(), Some(M_Menu_MultiPlayer_f));
    Cmd_AddCommand(c"menu_setup".as_ptr(), Some(M_Menu_Setup_f));
    Cmd_AddCommand(c"menu_options".as_ptr(), Some(M_Menu_Options_f));
    Cmd_AddCommand(c"menu_keys".as_ptr(), Some(M_Menu_Keys_f));
    Cmd_AddCommand(c"menu_video".as_ptr(), Some(M_Menu_Video_f));
    Cmd_AddCommand(c"help".as_ptr(), Some(M_Menu_Help_f));
    Cmd_AddCommand(c"menu_quit".as_ptr(), Some(M_Menu_Quit_f));
}

#[no_mangle]
pub unsafe extern "C" fn M_Draw() {
    if m_state == m_none || key_dest != KEY_MENU {
        return;
    }

    if m_recursiveDraw == 0 {
        scr_copyeverything = 1;

        if scr_con_current != 0.0 {
            Draw_ConsoleBackground(vid.height as c_int);
            VID_UnlockBuffer();
            S_ExtraUpdate();
            VID_LockBuffer();
        } else {
            Draw_FadeScreen();
        }

        scr_fullupdate = 0;
    } else {
        m_recursiveDraw = 0;
    }

    match m_state {
        m_none => {}
        m_main => M_Main_Draw(),
        m_singleplayer => M_SinglePlayer_Draw(),
        m_load => M_Load_Draw(),
        m_save => M_Save_Draw(),
        m_multiplayer => M_MultiPlayer_Draw(),
        m_setup => M_Setup_Draw(),
        m_net => M_Net_Draw(),
        m_options => M_Options_Draw(),
        m_keys => M_Keys_Draw(),
        m_video => M_Video_Draw(),
        m_help => M_Help_Draw(),
        m_quit => M_Quit_Draw(),
        m_serialconfig => M_SerialConfig_Draw(),
        m_modemconfig => M_ModemConfig_Draw(),
        m_lanconfig => M_LanConfig_Draw(),
        m_gameoptions => M_GameOptions_Draw(),
        m_search => M_Search_Draw(),
        m_slist => M_ServerList_Draw(),
        _ => {}
    }

    if m_entersound != 0 {
        S_LocalSound(c"misc/menu2.wav".as_ptr() as *mut c_char);
        m_entersound = 0;
    }

    VID_UnlockBuffer();
    S_ExtraUpdate();
    VID_LockBuffer();
}

#[no_mangle]
pub unsafe extern "C" fn M_Keydown(key: c_int) {
    match m_state {
        m_none => {}
        m_main => M_Main_Key(key),
        m_singleplayer => M_SinglePlayer_Key(key),
        m_load => M_Load_Key(key),
        m_save => M_Save_Key(key),
        m_multiplayer => M_MultiPlayer_Key(key),
        m_setup => M_Setup_Key(key),
        m_net => M_Net_Key(key),
        m_options => M_Options_Key(key),
        m_keys => M_Keys_Key(key),
        m_video => M_Video_Key(key),
        m_help => M_Help_Key(key),
        m_quit => M_Quit_Key(key),
        m_serialconfig => M_SerialConfig_Key(key),
        m_modemconfig => M_ModemConfig_Key(key),
        m_lanconfig => M_LanConfig_Key(key),
        m_gameoptions => M_GameOptions_Key(key),
        m_search => M_Search_Key(key),
        m_slist => M_ServerList_Key(key),
        _ => {}
    }
}

#[no_mangle]
pub unsafe extern "C" fn M_ConfigureNetSubsystem() {
    // enable/disable net systems to match desired config

    Cbuf_AddText(c"stopdemo\n".as_ptr());
    if SerialConfig() || DirectConfig() {
        Cbuf_AddText(c"com1 enable\n".as_ptr());
    }

    if IPXConfig() || TCPIPConfig() {
        net_hostport = lanConfig_port;
    }
}
