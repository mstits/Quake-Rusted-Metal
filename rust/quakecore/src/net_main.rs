//! Port of net_main.c — the network framework that sits above the per-protocol
//! drivers (loopback, datagram, vcr). It owns the qsocket free/active lists, the
//! shared `net_message` buffer, the slist (server browser) poll machinery, the
//! `NET_*` public API the host/server/client call, and the net cvars + statistic
//! counters. It also owns the net_drivers[] dispatch table (formerly
//! net_macos.c — pure data whose pointers all resolve to net_loop.rs /
//! net_dgrm.rs). The drivers themselves and the LAN-driver table
//! (net_landrivers[], owned by net_dgrm.rs) are externed.
//!
//! qsocket_t reuses the bindgen `crate::ffi::qsocket_s` (16560 bytes, offset-
//! asserted by bindgen) rather than re-transcribing it; net_loop.rs/net_vcr.rs
//! hand-rolled it before bindgen emitted it, but the C field names (canSend,
//! sendNext, lastMessageTime, ...) come straight from net.h here.
//!
//! Engine-only; this is link-completeness while net_main.c is retired. The VCR
//! record/playback bookkeeping is preserved bit-for-bit (the vcr* file records
//! are written at the same offsets/sizes).
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_static_t, qsockaddr, qsocket_s, server_static_t, server_t, sizebuf_t};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{addr_of, addr_of_mut, null_mut};

const NET_NAMELEN: usize = 64;
const NET_MAXMESSAGE: c_int = 8192;
const HOSTCACHESIZE: usize = 8;
const MAX_SCOREBOARD: usize = 16;
const VCR_OP_CONNECT: c_int = 1;
const VCR_OP_GETMESSAGE: c_int = 2;
const VCR_OP_SENDMESSAGE: c_int = 3;
const VCR_OP_CANSENDMESSAGE: c_int = 4;
const CA_DEDICATED: u32 = 0; // cls.state == ca_dedicated

// ---------------------------------------------------------------------------
// Hand-transcribed structs not in the bindgen allowlist. cvar_t / net_driver_t /
// hostcache_t / PollProcedure mirror net.h exactly.
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct CvarT {
    name: *const c_char,
    string: *const c_char,
    archive: c_int,
    server: c_int,
    value: f32,
    next: *mut CvarT,
}
unsafe impl Sync for CvarT {}

/// net_driver_t (net.h) — the high-level driver dispatch table. We only read
/// `initialized`, `controlSock`, and call the function pointers, so the exact
/// fn-pointer signatures matter only for the calls below.
#[repr(C)]
struct NetDriver {
    name: *const c_char,
    initialized: c_int,
    Init: Option<unsafe extern "C" fn() -> c_int>,
    Listen: Option<unsafe extern "C" fn(c_int)>,
    SearchForHosts: Option<unsafe extern "C" fn(c_int)>,
    Connect: Option<unsafe extern "C" fn(*mut c_char) -> *mut qsocket_s>,
    CheckNewConnections: Option<unsafe extern "C" fn() -> *mut qsocket_s>,
    QGetMessage: Option<unsafe extern "C" fn(*mut qsocket_s) -> c_int>,
    QSendMessage: Option<unsafe extern "C" fn(*mut qsocket_s, *mut sizebuf_t) -> c_int>,
    SendUnreliableMessage: Option<unsafe extern "C" fn(*mut qsocket_s, *mut sizebuf_t) -> c_int>,
    CanSendMessage: Option<unsafe extern "C" fn(*mut qsocket_s) -> c_int>,
    CanSendUnreliableMessage: Option<unsafe extern "C" fn(*mut qsocket_s) -> c_int>,
    Close: Option<unsafe extern "C" fn(*mut qsocket_s)>,
    Shutdown: Option<unsafe extern "C" fn()>,
    controlSock: c_int,
}

/// hostcache_t (net.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HostCache {
    name: [c_char; 16],
    map: [c_char; 16],
    cname: [c_char; 32],
    users: c_int,
    maxusers: c_int,
    driver: c_int,
    ldriver: c_int,
    addr: qsockaddr,
}

/// PollProcedure (net.h) — the scheduled-poll linked-list node.
#[repr(C)]
pub struct PollProcedure {
    next: *mut PollProcedure,
    nextTime: f64,
    procedure: Option<unsafe extern "C" fn(*mut c_void)>,
    arg: *mut c_void,
}
unsafe impl Sync for PollProcedure {}

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<HostCache>() == 96);
    assert!(size_of::<qsockaddr>() == 16);
    assert!(align_of::<NetDriver>() == 8);
    // net_driver_t (net.h): name(8) + initialized(4+4 pad) + 12 fn ptrs (96)
    // + controlSock(4+4 pad). The Rust-owned net_drivers[] table must keep
    // this exact layout — net.h's extern declaration is still the C view.
    assert!(size_of::<NetDriver>() == 120);
};

// ---------------------------------------------------------------------------
// net_main.c globals, now Rust-owned.
// ---------------------------------------------------------------------------

#[no_mangle]
pub static mut net_activeSockets: *mut qsocket_s = null_mut();
#[no_mangle]
pub static mut net_freeSockets: *mut qsocket_s = null_mut();
#[no_mangle]
pub static mut net_numsockets: c_int = 0;

/// The high-level driver dispatch table, formerly net_macos.c. Pure data:
/// every entry points at Rust (net_loop.rs / net_dgrm.rs), so the table
/// itself moves to the Rust side whole. NET_Init writes `initialized` and
/// the loopback driver's entry is consulted every frame, hence `static mut`.
/// Slots past `net_numdrivers` stay empty exactly as the C array's
/// zero-initialized tail did.
const EMPTY_NET_DRIVER: NetDriver = NetDriver {
    name: core::ptr::null(),
    initialized: 0,
    Init: None,
    Listen: None,
    SearchForHosts: None,
    Connect: None,
    CheckNewConnections: None,
    QGetMessage: None,
    QSendMessage: None,
    SendUnreliableMessage: None,
    CanSendMessage: None,
    CanSendUnreliableMessage: None,
    Close: None,
    Shutdown: None,
    controlSock: 0,
};

#[no_mangle]
static mut net_drivers: [NetDriver; 8] = [
    NetDriver {
        name: c"Loopback".as_ptr(),
        initialized: 0,
        Init: Some(Loop_Init),
        Listen: Some(Loop_Listen),
        SearchForHosts: Some(Loop_SearchForHosts),
        Connect: Some(Loop_Connect),
        CheckNewConnections: Some(Loop_CheckNewConnections),
        QGetMessage: Some(Loop_GetMessage),
        QSendMessage: Some(Loop_SendMessage),
        SendUnreliableMessage: Some(Loop_SendUnreliableMessage),
        CanSendMessage: Some(Loop_CanSendMessage),
        CanSendUnreliableMessage: Some(Loop_CanSendUnreliableMessage),
        Close: Some(Loop_Close),
        Shutdown: Some(Loop_Shutdown),
        controlSock: 0,
    },
    NetDriver {
        name: c"Datagram".as_ptr(),
        initialized: 0,
        Init: Some(Datagram_Init),
        Listen: Some(Datagram_Listen),
        SearchForHosts: Some(Datagram_SearchForHosts),
        Connect: Some(Datagram_Connect),
        CheckNewConnections: Some(Datagram_CheckNewConnections),
        QGetMessage: Some(Datagram_GetMessage),
        QSendMessage: Some(Datagram_SendMessage),
        SendUnreliableMessage: Some(Datagram_SendUnreliableMessage),
        CanSendMessage: Some(Datagram_CanSendMessage),
        CanSendUnreliableMessage: Some(Datagram_CanSendUnreliableMessage),
        Close: Some(Datagram_Close),
        Shutdown: Some(Datagram_Shutdown),
        controlSock: 0,
    },
    EMPTY_NET_DRIVER,
    EMPTY_NET_DRIVER,
    EMPTY_NET_DRIVER,
    EMPTY_NET_DRIVER,
    EMPTY_NET_DRIVER,
    EMPTY_NET_DRIVER,
];

#[no_mangle]
static mut net_numdrivers: c_int = 2;

#[no_mangle]
pub static mut serialAvailable: c_int = 0;
#[no_mangle]
pub static mut ipxAvailable: c_int = 0;
#[no_mangle]
pub static mut tcpipAvailable: c_int = 0;

#[no_mangle]
pub static mut net_hostport: c_int = 0;
#[no_mangle]
pub static mut DEFAULTnet_hostport: c_int = 26000;

#[no_mangle]
pub static mut my_ipx_address: [c_char; NET_NAMELEN] = [0; NET_NAMELEN];
#[no_mangle]
pub static mut my_tcpip_address: [c_char; NET_NAMELEN] = [0; NET_NAMELEN];

#[no_mangle]
pub static mut GetComPortConfig: Option<
    unsafe extern "C" fn(c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int),
> = None;
#[no_mangle]
pub static mut SetComPortConfig: Option<
    unsafe extern "C" fn(c_int, c_int, c_int, c_int, c_int),
> = None;
#[no_mangle]
pub static mut GetModemConfig: Option<
    unsafe extern "C" fn(c_int, *mut c_char, *mut c_char, *mut c_char, *mut c_char),
> = None;
#[no_mangle]
pub static mut SetModemConfig: Option<
    unsafe extern "C" fn(c_int, *mut c_char, *mut c_char, *mut c_char, *mut c_char),
> = None;

static mut listening: c_int = 0;

#[no_mangle]
pub static mut slistInProgress: c_int = 0;
#[no_mangle]
pub static mut slistSilent: c_int = 0;
#[no_mangle]
pub static mut slistLocal: c_int = 1;
static mut slistStartTime: f64 = 0.0;
static mut slistLastShown: c_int = 0;

#[no_mangle]
pub static mut slistSendProcedure: PollProcedure = PollProcedure {
    next: null_mut(),
    nextTime: 0.0,
    procedure: Some(Slist_Send),
    arg: null_mut(),
};
#[no_mangle]
pub static mut slistPollProcedure: PollProcedure = PollProcedure {
    next: null_mut(),
    nextTime: 0.0,
    procedure: Some(Slist_Poll),
    arg: null_mut(),
};

#[no_mangle]
pub static mut net_message: sizebuf_t = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };
#[no_mangle]
pub static mut net_activeconnections: c_int = 0;

#[no_mangle]
pub static mut messagesSent: c_int = 0;
#[no_mangle]
pub static mut messagesReceived: c_int = 0;
#[no_mangle]
pub static mut unreliableMessagesSent: c_int = 0;
#[no_mangle]
pub static mut unreliableMessagesReceived: c_int = 0;

#[no_mangle]
pub static mut net_messagetimeout: CvarT = CvarT {
    name: c"net_messagetimeout".as_ptr(),
    string: c"300".as_ptr(),
    archive: 0,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut hostname: CvarT = CvarT {
    name: c"hostname".as_ptr(),
    string: c"UNNAMED".as_ptr(),
    archive: 0,
    server: 0,
    value: 0.0,
    next: null_mut(),
};

#[no_mangle]
pub static mut configRestored: c_int = 0;
#[no_mangle]
pub static mut config_com_port: CvarT = CvarT {
    name: c"_config_com_port".as_ptr(),
    string: c"0x3f8".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_com_irq: CvarT = CvarT {
    name: c"_config_com_irq".as_ptr(),
    string: c"4".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_com_baud: CvarT = CvarT {
    name: c"_config_com_baud".as_ptr(),
    string: c"57600".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_com_modem: CvarT = CvarT {
    name: c"_config_com_modem".as_ptr(),
    string: c"1".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_modem_dialtype: CvarT = CvarT {
    name: c"_config_modem_dialtype".as_ptr(),
    string: c"T".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_modem_clear: CvarT = CvarT {
    name: c"_config_modem_clear".as_ptr(),
    string: c"ATZ".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_modem_init: CvarT = CvarT {
    name: c"_config_modem_init".as_ptr(),
    string: c"".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};
#[no_mangle]
pub static mut config_modem_hangup: CvarT = CvarT {
    name: c"_config_modem_hangup".as_ptr(),
    string: c"AT H".as_ptr(),
    archive: 1,
    server: 0,
    value: 0.0,
    next: null_mut(),
};

#[no_mangle]
pub static mut vcrFile: c_int = -1;
#[no_mangle]
pub static mut recording: c_int = 0;

#[no_mangle]
pub static mut net_driverlevel: c_int = 0;

#[no_mangle]
pub static mut net_time: f64 = 0.0;

#[no_mangle]
pub static mut hostCacheCount: c_int = 0;
#[no_mangle]
pub static mut hostcache: [HostCache; HOSTCACHESIZE] = [HostCache {
    name: [0; 16],
    map: [0; 16],
    cname: [0; 32],
    users: 0,
    maxusers: 0,
    driver: 0,
    ldriver: 0,
    addr: qsockaddr { sa_family: 0, sa_data: [0; 14] },
}; HOSTCACHESIZE];

// The vcr record buffers written to the VCR file. Layout must match net_main.c's
// anonymous structs (double, int, long, [int, int]).
#[repr(C)]
struct VcrConnect {
    time: f64,
    op: c_int,
    session: i64,
}
static mut vcrConnect: VcrConnect = VcrConnect { time: 0.0, op: 0, session: 0 };

#[repr(C)]
struct VcrGetMessage {
    time: f64,
    op: c_int,
    session: i64,
    ret: c_int,
    len: c_int,
}
static mut vcrGetMessage: VcrGetMessage =
    VcrGetMessage { time: 0.0, op: 0, session: 0, ret: 0, len: 0 };

#[repr(C)]
struct VcrSendMessage {
    time: f64,
    op: c_int,
    session: i64,
    r: c_int,
}
static mut vcrSendMessage: VcrSendMessage =
    VcrSendMessage { time: 0.0, op: 0, session: 0, r: 0 };

static mut pollProcedureList: *mut PollProcedure = null_mut();

// ---------------------------------------------------------------------------
// Externs: the VCR driver (net_vcr.rs), the driver entry points the dispatch
// table below is built from (net_loop.rs / net_dgrm.rs), and the engine
// services that stay C / live in other Rust modules.
// ---------------------------------------------------------------------------

extern "C" {
    // Driver entry points for net_drivers[]. Declared with the NetDriver
    // field signatures; the defining modules (net_loop.rs / net_dgrm.rs) use
    // ABI-identical pointer types of their own.
    fn Loop_Init() -> c_int;
    fn Loop_Listen(state: c_int);
    fn Loop_SearchForHosts(xmit: c_int);
    fn Loop_Connect(host: *mut c_char) -> *mut qsocket_s;
    fn Loop_CheckNewConnections() -> *mut qsocket_s;
    fn Loop_GetMessage(sock: *mut qsocket_s) -> c_int;
    fn Loop_SendMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int;
    fn Loop_SendUnreliableMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int;
    fn Loop_CanSendMessage(sock: *mut qsocket_s) -> c_int;
    fn Loop_CanSendUnreliableMessage(sock: *mut qsocket_s) -> c_int;
    fn Loop_Close(sock: *mut qsocket_s);
    fn Loop_Shutdown();
    fn Datagram_Init() -> c_int;
    fn Datagram_Listen(state: c_int);
    fn Datagram_SearchForHosts(xmit: c_int);
    fn Datagram_Connect(host: *mut c_char) -> *mut qsocket_s;
    fn Datagram_CheckNewConnections() -> *mut qsocket_s;
    fn Datagram_GetMessage(sock: *mut qsocket_s) -> c_int;
    fn Datagram_SendMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int;
    fn Datagram_SendUnreliableMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int;
    fn Datagram_CanSendMessage(sock: *mut qsocket_s) -> c_int;
    fn Datagram_CanSendUnreliableMessage(sock: *mut qsocket_s) -> c_int;
    fn Datagram_Close(sock: *mut qsocket_s);
    fn Datagram_Shutdown();

    static mut sv: server_t;
    static mut svs: server_static_t;
    static cls: client_static_t;
    static host_time: f64;
    static mut host_client: *mut crate::ffi::client_t;

    static mut com_argc: c_int;
    static mut com_argv: *mut *mut c_char;

    fn VCR_Init() -> c_int;

    fn Sys_FloatTime() -> f64;
    fn Sys_Error(fmt: *const c_char, ...);
    fn Sys_FileWrite(handle: c_int, data: *const c_void, count: c_int) -> c_int;
    fn Sys_FileClose(handle: c_int);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Cmd_Argc() -> c_int;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
    fn Cbuf_AddText(text: *const c_char);
    fn Cvar_RegisterVariable(v: *mut CvarT);
    fn Cvar_Set(name: *const c_char, value: *const c_char);
    fn Cvar_SetValue(name: *const c_char, value: f32);
    fn Q_strcpy(dst: *mut c_char, src: *const c_char);
    fn Q_strcasecmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_atoi(s: *const c_char) -> c_int;
    fn COM_CheckParm(parm: *const c_char) -> c_int;
    fn SZ_Alloc(buf: *mut sizebuf_t, startsize: c_int);
    fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
}

#[no_mangle]
pub unsafe extern "C" fn SetNetTime() -> f64 {
    net_time = Sys_FloatTime();
    net_time
}

/*
===================
NET_NewQSocket
===================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_NewQSocket() -> *mut qsocket_s {
    if net_freeSockets.is_null() {
        return null_mut();
    }

    if net_activeconnections >= svs.maxclients {
        return null_mut();
    }

    // get one from free list
    let sock = net_freeSockets;
    net_freeSockets = (*sock).next;

    // add it to active list
    (*sock).next = net_activeSockets;
    net_activeSockets = sock;

    (*sock).disconnected = 0; // false
    (*sock).connecttime = net_time;
    Q_strcpy((*sock).address.as_mut_ptr(), c"UNSET ADDRESS".as_ptr());
    (*sock).driver = net_driverlevel;
    (*sock).socket = 0;
    (*sock).driverdata = null_mut();
    (*sock).canSend = 1; // true
    (*sock).sendNext = 0; // false
    (*sock).lastMessageTime = net_time;
    (*sock).ackSequence = 0;
    (*sock).sendSequence = 0;
    (*sock).unreliableSendSequence = 0;
    (*sock).sendMessageLength = 0;
    (*sock).receiveSequence = 0;
    (*sock).unreliableReceiveSequence = 0;
    (*sock).receiveMessageLength = 0;

    sock
}

#[no_mangle]
pub unsafe extern "C" fn NET_FreeQSocket(sock: *mut qsocket_s) {
    // remove it from active list
    if sock == net_activeSockets {
        net_activeSockets = (*net_activeSockets).next;
    } else {
        let mut s = net_activeSockets;
        while !s.is_null() {
            if (*s).next == sock {
                (*s).next = (*sock).next;
                break;
            }
            s = (*s).next;
        }
        if s.is_null() {
            Sys_Error(c"NET_FreeQSocket: not active\n".as_ptr());
        }
    }

    // add it to free list
    (*sock).next = net_freeSockets;
    net_freeSockets = sock;
    (*sock).disconnected = 1; // true
}

unsafe extern "C" fn NET_Listen_f() {
    if Cmd_Argc() != 2 {
        Con_Printf(c"\"listen\" is \"%u\"\n".as_ptr(), if listening != 0 { 1 } else { 0 });
        return;
    }

    listening = if Q_atoi(Cmd_Argv(1)) != 0 { 1 } else { 0 };

    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        if net_drivers[net_driverlevel as usize].initialized != 0 {
            (net_drivers[net_driverlevel as usize].Listen.unwrap())(listening);
        }
        net_driverlevel += 1;
    }
}

unsafe extern "C" fn MaxPlayers_f() {
    if Cmd_Argc() != 2 {
        Con_Printf(c"\"maxplayers\" is \"%u\"\n".as_ptr(), svs.maxclients);
        return;
    }

    if sv.active != 0 {
        Con_Printf(c"maxplayers can not be changed while a server is running.\n".as_ptr());
        return;
    }

    let mut n = Q_atoi(Cmd_Argv(1));
    if n < 1 {
        n = 1;
    }
    if n > svs.maxclientslimit {
        n = svs.maxclientslimit;
        Con_Printf(c"\"maxplayers\" set to \"%u\"\n".as_ptr(), n);
    }

    if n == 1 && listening != 0 {
        Cbuf_AddText(c"listen 0\n".as_ptr());
    }

    if n > 1 && listening == 0 {
        Cbuf_AddText(c"listen 1\n".as_ptr());
    }

    svs.maxclients = n;
    if n == 1 {
        Cvar_Set(c"deathmatch".as_ptr(), c"0".as_ptr());
    } else {
        Cvar_Set(c"deathmatch".as_ptr(), c"1".as_ptr());
    }
}

unsafe extern "C" fn NET_Port_f() {
    if Cmd_Argc() != 2 {
        Con_Printf(c"\"port\" is \"%u\"\n".as_ptr(), net_hostport);
        return;
    }

    let n = Q_atoi(Cmd_Argv(1));
    if n < 1 || n > 65534 {
        Con_Printf(c"Bad value, must be between 1 and 65534\n".as_ptr());
        return;
    }

    DEFAULTnet_hostport = n;
    net_hostport = n;

    if listening != 0 {
        // force a change to the new port
        Cbuf_AddText(c"listen 0\n".as_ptr());
        Cbuf_AddText(c"listen 1\n".as_ptr());
    }
}

unsafe fn PrintSlistHeader() {
    Con_Printf(c"Server          Map             Users\n".as_ptr());
    Con_Printf(c"--------------- --------------- -----\n".as_ptr());
    slistLastShown = 0;
}

unsafe fn PrintSlist() {
    let mut n = slistLastShown;
    while n < hostCacheCount {
        let hc = &hostcache[n as usize];
        if hc.maxusers != 0 {
            Con_Printf(
                c"%-15.15s %-15.15s %2u/%2u\n".as_ptr(),
                hc.name.as_ptr(),
                hc.map.as_ptr(),
                hc.users,
                hc.maxusers,
            );
        } else {
            Con_Printf(c"%-15.15s %-15.15s\n".as_ptr(), hc.name.as_ptr(), hc.map.as_ptr());
        }
        n += 1;
    }
    slistLastShown = n;
}

unsafe fn PrintSlistTrailer() {
    if hostCacheCount != 0 {
        Con_Printf(c"== end list ==\n\n".as_ptr());
    } else {
        Con_Printf(c"No Quake servers found.\n\n".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn NET_Slist_f() {
    if slistInProgress != 0 {
        return;
    }

    if slistSilent == 0 {
        Con_Printf(c"Looking for Quake servers...\n".as_ptr());
        PrintSlistHeader();
    }

    slistInProgress = 1;
    slistStartTime = Sys_FloatTime();

    SchedulePollProcedure(addr_of_mut!(slistSendProcedure), 0.0);
    SchedulePollProcedure(addr_of_mut!(slistPollProcedure), 0.1);

    hostCacheCount = 0;
}

unsafe extern "C" fn Slist_Send(_arg: *mut c_void) {
    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        if !(slistLocal == 0 && net_driverlevel == 0)
            && net_drivers[net_driverlevel as usize].initialized != 0
        {
            (net_drivers[net_driverlevel as usize].SearchForHosts.unwrap())(1);
        }
        net_driverlevel += 1;
    }

    if (Sys_FloatTime() - slistStartTime) < 0.5 {
        SchedulePollProcedure(addr_of_mut!(slistSendProcedure), 0.75);
    }
}

unsafe extern "C" fn Slist_Poll(_arg: *mut c_void) {
    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        if !(slistLocal == 0 && net_driverlevel == 0)
            && net_drivers[net_driverlevel as usize].initialized != 0
        {
            (net_drivers[net_driverlevel as usize].SearchForHosts.unwrap())(0);
        }
        net_driverlevel += 1;
    }

    if slistSilent == 0 {
        PrintSlist();
    }

    if (Sys_FloatTime() - slistStartTime) < 1.5 {
        SchedulePollProcedure(addr_of_mut!(slistPollProcedure), 0.1);
        return;
    }

    if slistSilent == 0 {
        PrintSlistTrailer();
    }
    slistInProgress = 0;
    slistSilent = 0;
    slistLocal = 1;
}

/*
===================
NET_Connect
===================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_Connect(mut host: *mut c_char) -> *mut qsocket_s {
    let mut n: c_int;
    let mut numdrivers = net_numdrivers;

    SetNetTime();

    if !host.is_null() && *host == 0 {
        host = null_mut();
    }

    let mut just_do_it = false;

    if !host.is_null() {
        if Q_strcasecmp(host, c"local".as_ptr()) == 0 {
            numdrivers = 1;
            just_do_it = true;
        } else if hostCacheCount != 0 {
            n = 0;
            while n < hostCacheCount {
                if Q_strcasecmp(host, hostcache[n as usize].name.as_ptr()) == 0 {
                    host = hostcache[n as usize].cname.as_mut_ptr();
                    break;
                }
                n += 1;
            }
            if n < hostCacheCount {
                just_do_it = true;
            }
        }
    }

    if !just_do_it {
        slistSilent = if !host.is_null() { 1 } else { 0 };
        NET_Slist_f();

        while slistInProgress != 0 {
            NET_Poll();
        }

        if host.is_null() {
            if hostCacheCount != 1 {
                return null_mut();
            }
            host = hostcache[0].cname.as_mut_ptr();
            Con_Printf(
                c"Connecting to...\n%s @ %s\n\n".as_ptr(),
                hostcache[0].name.as_ptr(),
                host,
            );
        }

        if hostCacheCount != 0 {
            n = 0;
            while n < hostCacheCount {
                if Q_strcasecmp(host, hostcache[n as usize].name.as_ptr()) == 0 {
                    host = hostcache[n as usize].cname.as_mut_ptr();
                    break;
                }
                n += 1;
            }
        }
    }

    // JustDoIt:
    net_driverlevel = 0;
    while net_driverlevel < numdrivers {
        if net_drivers[net_driverlevel as usize].initialized != 0 {
            let ret = (net_drivers[net_driverlevel as usize].Connect.unwrap())(host);
            if !ret.is_null() {
                return ret;
            }
        }
        net_driverlevel += 1;
    }

    if !host.is_null() {
        Con_Printf(c"\n".as_ptr());
        PrintSlistHeader();
        PrintSlist();
        PrintSlistTrailer();
    }

    null_mut()
}

/*
===================
NET_CheckNewConnections
===================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_CheckNewConnections() -> *mut qsocket_s {
    SetNetTime();

    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        if net_drivers[net_driverlevel as usize].initialized != 0
            && !(net_driverlevel != 0 && listening == 0)
        {
            let ret = (net_drivers[net_driverlevel as usize].CheckNewConnections.unwrap())();
            if !ret.is_null() {
                if recording != 0 {
                    vcrConnect.time = host_time;
                    vcrConnect.op = VCR_OP_CONNECT;
                    vcrConnect.session = ret as i64;
                    Sys_FileWrite(
                        vcrFile,
                        addr_of!(vcrConnect) as *const c_void,
                        core::mem::size_of::<VcrConnect>() as c_int,
                    );
                    Sys_FileWrite(
                        vcrFile,
                        (*ret).address.as_ptr() as *const c_void,
                        NET_NAMELEN as c_int,
                    );
                }
                return ret;
            }
        }
        net_driverlevel += 1;
    }

    if recording != 0 {
        vcrConnect.time = host_time;
        vcrConnect.op = VCR_OP_CONNECT;
        vcrConnect.session = 0;
        Sys_FileWrite(
            vcrFile,
            addr_of!(vcrConnect) as *const c_void,
            core::mem::size_of::<VcrConnect>() as c_int,
        );
    }

    null_mut()
}

/*
===================
NET_Close
===================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_Close(sock: *mut qsocket_s) {
    if sock.is_null() {
        return;
    }

    if (*sock).disconnected != 0 {
        return;
    }

    SetNetTime();

    // call the driver_Close function
    (net_drivers[(*sock).driver as usize].Close.unwrap())(sock);

    NET_FreeQSocket(sock);
}

/*
=================
NET_GetMessage
=================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_GetMessage(sock: *mut qsocket_s) -> c_int {
    if sock.is_null() {
        return -1;
    }

    if (*sock).disconnected != 0 {
        Con_Printf(c"NET_GetMessage: disconnected socket\n".as_ptr());
        return -1;
    }

    SetNetTime();

    let ret = (net_drivers[(*sock).driver as usize].QGetMessage.unwrap())(sock);

    // see if this connection has timed out
    if ret == 0 && (*sock).driver != 0 {
        if net_time - (*sock).lastMessageTime > net_messagetimeout.value as f64 {
            NET_Close(sock);
            return -1;
        }
    }

    if ret > 0 {
        if (*sock).driver != 0 {
            (*sock).lastMessageTime = net_time;
            if ret == 1 {
                messagesReceived += 1;
            } else if ret == 2 {
                unreliableMessagesReceived += 1;
            }
        }

        if recording != 0 {
            vcrGetMessage.time = host_time;
            vcrGetMessage.op = VCR_OP_GETMESSAGE;
            vcrGetMessage.session = sock as i64;
            vcrGetMessage.ret = ret;
            vcrGetMessage.len = net_message.cursize;
            Sys_FileWrite(vcrFile, addr_of!(vcrGetMessage) as *const c_void, 24);
            Sys_FileWrite(vcrFile, net_message.data as *const c_void, net_message.cursize);
        }
    } else if recording != 0 {
        vcrGetMessage.time = host_time;
        vcrGetMessage.op = VCR_OP_GETMESSAGE;
        vcrGetMessage.session = sock as i64;
        vcrGetMessage.ret = ret;
        Sys_FileWrite(vcrFile, addr_of!(vcrGetMessage) as *const c_void, 20);
    }

    ret
}

/*
==================
NET_SendMessage
==================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_SendMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int {
    if sock.is_null() {
        return -1;
    }

    if (*sock).disconnected != 0 {
        Con_Printf(c"NET_SendMessage: disconnected socket\n".as_ptr());
        return -1;
    }

    SetNetTime();
    let r = (net_drivers[(*sock).driver as usize].QSendMessage.unwrap())(sock, data);
    if r == 1 && (*sock).driver != 0 {
        messagesSent += 1;
    }

    if recording != 0 {
        vcrSendMessage.time = host_time;
        vcrSendMessage.op = VCR_OP_SENDMESSAGE;
        vcrSendMessage.session = sock as i64;
        vcrSendMessage.r = r;
        Sys_FileWrite(vcrFile, addr_of!(vcrSendMessage) as *const c_void, 20);
    }

    r
}

#[no_mangle]
pub unsafe extern "C" fn NET_SendUnreliableMessage(
    sock: *mut qsocket_s,
    data: *mut sizebuf_t,
) -> c_int {
    if sock.is_null() {
        return -1;
    }

    if (*sock).disconnected != 0 {
        Con_Printf(c"NET_SendMessage: disconnected socket\n".as_ptr());
        return -1;
    }

    SetNetTime();
    let r = (net_drivers[(*sock).driver as usize].SendUnreliableMessage.unwrap())(sock, data);
    if r == 1 && (*sock).driver != 0 {
        unreliableMessagesSent += 1;
    }

    if recording != 0 {
        vcrSendMessage.time = host_time;
        vcrSendMessage.op = VCR_OP_SENDMESSAGE;
        vcrSendMessage.session = sock as i64;
        vcrSendMessage.r = r;
        Sys_FileWrite(vcrFile, addr_of!(vcrSendMessage) as *const c_void, 20);
    }

    r
}

/*
==================
NET_CanSendMessage
==================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_CanSendMessage(sock: *mut qsocket_s) -> c_int {
    if sock.is_null() {
        return 0;
    }

    if (*sock).disconnected != 0 {
        return 0;
    }

    SetNetTime();

    let r = (net_drivers[(*sock).driver as usize].CanSendMessage.unwrap())(sock);

    if recording != 0 {
        vcrSendMessage.time = host_time;
        vcrSendMessage.op = VCR_OP_CANSENDMESSAGE;
        vcrSendMessage.session = sock as i64;
        vcrSendMessage.r = r;
        Sys_FileWrite(vcrFile, addr_of!(vcrSendMessage) as *const c_void, 20);
    }

    r
}

#[no_mangle]
pub unsafe extern "C" fn NET_SendToAll(data: *mut sizebuf_t, blocktime: c_int) -> c_int {
    let mut count: c_int = 0;
    let mut state1 = [0i32; MAX_SCOREBOARD];
    let mut state2 = [0i32; MAX_SCOREBOARD];

    host_client = svs.clients;
    let mut i = 0;
    while i < svs.maxclients {
        if (*host_client).netconnection.is_null() {
            i += 1;
            host_client = host_client.add(1);
            continue;
        }
        if (*host_client).active != 0 {
            if (*(*host_client).netconnection).driver == 0 {
                NET_SendMessage((*host_client).netconnection, data);
                state1[i as usize] = 1;
                state2[i as usize] = 1;
                i += 1;
                host_client = host_client.add(1);
                continue;
            }
            count += 1;
            state1[i as usize] = 0;
            state2[i as usize] = 0;
        } else {
            state1[i as usize] = 1;
            state2[i as usize] = 1;
        }
        i += 1;
        host_client = host_client.add(1);
    }

    let start = Sys_FloatTime();
    while count != 0 {
        count = 0;
        host_client = svs.clients;
        i = 0;
        while i < svs.maxclients {
            if state1[i as usize] == 0 {
                if NET_CanSendMessage((*host_client).netconnection) != 0 {
                    state1[i as usize] = 1;
                    NET_SendMessage((*host_client).netconnection, data);
                } else {
                    NET_GetMessage((*host_client).netconnection);
                }
                count += 1;
                i += 1;
                host_client = host_client.add(1);
                continue;
            }

            if state2[i as usize] == 0 {
                if NET_CanSendMessage((*host_client).netconnection) != 0 {
                    state2[i as usize] = 1;
                } else {
                    NET_GetMessage((*host_client).netconnection);
                }
                count += 1;
            }
            i += 1;
            host_client = host_client.add(1);
        }
        if (Sys_FloatTime() - start) > blocktime as f64 {
            break;
        }
    }
    count
}

//=============================================================================

/*
====================
NET_Init
====================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_Init() {
    if COM_CheckParm(c"-playback".as_ptr()) != 0 {
        net_numdrivers = 1;
        net_drivers[0].Init = Some(VCR_Init);
    }

    if COM_CheckParm(c"-record".as_ptr()) != 0 {
        recording = 1;
    }

    let mut i = COM_CheckParm(c"-port".as_ptr());
    if i == 0 {
        i = COM_CheckParm(c"-udpport".as_ptr());
    }
    if i == 0 {
        i = COM_CheckParm(c"-ipxport".as_ptr());
    }

    if i != 0 {
        if i < com_argc - 1 {
            DEFAULTnet_hostport = Q_atoi(*com_argv.add((i + 1) as usize));
        } else {
            Sys_Error(c"NET_Init: you must specify a number after -port".as_ptr());
        }
    }
    net_hostport = DEFAULTnet_hostport;

    if COM_CheckParm(c"-listen".as_ptr()) != 0 || cls.state == CA_DEDICATED {
        listening = 1;
    }
    net_numsockets = svs.maxclientslimit;
    if cls.state != CA_DEDICATED {
        net_numsockets += 1;
    }

    SetNetTime();

    i = 0;
    while i < net_numsockets {
        let s = Hunk_AllocName(
            core::mem::size_of::<qsocket_s>() as c_int,
            c"qsocket".as_ptr(),
        ) as *mut qsocket_s;
        (*s).next = net_freeSockets;
        net_freeSockets = s;
        (*s).disconnected = 1; // true
        i += 1;
    }

    // allocate space for network message buffer
    SZ_Alloc(addr_of_mut!(net_message), NET_MAXMESSAGE);

    Cvar_RegisterVariable(addr_of_mut!(net_messagetimeout));
    Cvar_RegisterVariable(addr_of_mut!(hostname));
    Cvar_RegisterVariable(addr_of_mut!(config_com_port));
    Cvar_RegisterVariable(addr_of_mut!(config_com_irq));
    Cvar_RegisterVariable(addr_of_mut!(config_com_baud));
    Cvar_RegisterVariable(addr_of_mut!(config_com_modem));
    Cvar_RegisterVariable(addr_of_mut!(config_modem_dialtype));
    Cvar_RegisterVariable(addr_of_mut!(config_modem_clear));
    Cvar_RegisterVariable(addr_of_mut!(config_modem_init));
    Cvar_RegisterVariable(addr_of_mut!(config_modem_hangup));

    Cmd_AddCommand(c"slist".as_ptr(), Some(NET_Slist_f));
    Cmd_AddCommand(c"listen".as_ptr(), Some(NET_Listen_f));
    Cmd_AddCommand(c"maxplayers".as_ptr(), Some(MaxPlayers_f));
    Cmd_AddCommand(c"port".as_ptr(), Some(NET_Port_f));

    // initialize all the drivers
    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        let control_socket = (net_drivers[net_driverlevel as usize].Init.unwrap())();
        if control_socket != -1 {
            net_drivers[net_driverlevel as usize].initialized = 1;
            net_drivers[net_driverlevel as usize].controlSock = control_socket;
            if listening != 0 {
                (net_drivers[net_driverlevel as usize].Listen.unwrap())(1);
            }
        }
        net_driverlevel += 1;
    }

    if my_ipx_address[0] != 0 {
        Con_DPrintf(c"IPX address %s\n".as_ptr(), addr_of!(my_ipx_address) as *const c_char);
    }
    if my_tcpip_address[0] != 0 {
        Con_DPrintf(c"TCP/IP address %s\n".as_ptr(), addr_of!(my_tcpip_address) as *const c_char);
    }
}

/*
====================
NET_Shutdown
====================
*/
#[no_mangle]
pub unsafe extern "C" fn NET_Shutdown() {
    SetNetTime();

    let mut sock = net_activeSockets;
    while !sock.is_null() {
        NET_Close(sock);
        sock = (*sock).next;
    }

    // shutdown the drivers
    net_driverlevel = 0;
    while net_driverlevel < net_numdrivers {
        if net_drivers[net_driverlevel as usize].initialized != 0 {
            (net_drivers[net_driverlevel as usize].Shutdown.unwrap())();
            net_drivers[net_driverlevel as usize].initialized = 0;
        }
        net_driverlevel += 1;
    }

    if vcrFile != -1 {
        Con_Printf(c"Closing vcrfile.\n".as_ptr());
        Sys_FileClose(vcrFile);
    }
}

#[no_mangle]
pub unsafe extern "C" fn NET_Poll() {
    if configRestored == 0 {
        if serialAvailable != 0 {
            let useModem = if config_com_modem.value == 1.0 { 1 } else { 0 };
            (SetComPortConfig.unwrap())(
                0,
                config_com_port.value as c_int,
                config_com_irq.value as c_int,
                config_com_baud.value as c_int,
                useModem,
            );
            (SetModemConfig.unwrap())(
                0,
                config_modem_dialtype.string as *mut c_char,
                config_modem_clear.string as *mut c_char,
                config_modem_init.string as *mut c_char,
                config_modem_hangup.string as *mut c_char,
            );
        }
        configRestored = 1;
    }

    SetNetTime();

    let mut pp = pollProcedureList;
    while !pp.is_null() {
        if (*pp).nextTime > net_time {
            break;
        }
        pollProcedureList = (*pp).next;
        ((*pp).procedure.unwrap())((*pp).arg);
        pp = pollProcedureList;
    }
}

#[no_mangle]
pub unsafe extern "C" fn SchedulePollProcedure(proc_: *mut PollProcedure, timeOffset: f64) {
    (*proc_).nextTime = Sys_FloatTime() + timeOffset;
    let mut pp = pollProcedureList;
    let mut prev: *mut PollProcedure = null_mut();
    while !pp.is_null() {
        if (*pp).nextTime >= (*proc_).nextTime {
            break;
        }
        prev = pp;
        pp = (*pp).next;
    }

    if prev.is_null() {
        (*proc_).next = pollProcedureList;
        pollProcedureList = proc_;
        return;
    }

    (*proc_).next = pp;
    (*prev).next = proc_;
}
