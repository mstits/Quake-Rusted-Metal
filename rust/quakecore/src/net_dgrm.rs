//! Port of net_dgrm.c — the datagram (UDP) net driver. It sits below the
//! net_main.rs framework (one entry in net_drivers[]) and above the platform LAN
//! drivers (net_landrivers[] below, UDP_* in net_apple.cpp). It owns:
//!   - the reliable datagram protocol (sequenced send/ack/resend, EOM
//!     reassembly) in Datagram_SendMessage / SendMessageNext / ReSendMessage /
//!     Datagram_GetMessage,
//!   - the CCREQ/CCREP connection-control handshake (connect, server-info,
//!     player-info, rule-info, ban) over the control socket,
//!   - the slist host-discovery responder (_Datagram_SearchForHosts),
//!   - the `test`/`test2`/`ban`/`net_stats` console commands.
//!
//! The byte-level wire format must stay bit-faithful: every control packet is
//! framed `[BigLong(NETFLAG_CTL | len), payload...]` and the reliable header is
//! `[BigLong(len | flags), BigLong(sequence)]`. BigLong/BigShort are the engine's
//! byte-swap function pointers (qcommon_fs.rs), not Rust intrinsics, so the
//! swap matches the host endianness decision the engine made at startup.
//!
//! Engine-only; link-completeness while net_dgrm.c is retired. Untrusted input
//! (the control packets + datagrams) is parsed via the bounds-checked MSG_Read*
//! readers (msg.rs) exactly as the C did, so a short/forged packet can't walk off
//! the buffer.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_t, qsockaddr, qsocket_s, server_static_t, server_t, sizebuf_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::{addr_of, addr_of_mut, null_mut};

/// cvar_t (cvar.h) — not in the bindgen allowlist, hand-transcribed (matches
/// cvar.rs's CvarT). Used by the CCREQ_RULE_INFO walk over cvar_vars.
#[repr(C)]
struct CvarT {
    name: *mut c_char,
    string: *mut c_char,
    archive: c_int,
    server: c_int,
    value: f32,
    next: *mut CvarT,
}

// --- constants (net.h / quakedef.h) ---
const MAX_DATAGRAM: usize = 4096;
const NET_HEADERSIZE: c_uint = 8; // 2 * sizeof(unsigned int)
const NET_DATAGRAMSIZE: c_int = (MAX_DATAGRAM + NET_HEADERSIZE as usize) as c_int;
const MAX_SCOREBOARD: c_int = 16;
const HOSTCACHESIZE: c_int = 8;

const NETFLAG_LENGTH_MASK: c_uint = 0x0000ffff;
const NETFLAG_DATA: c_uint = 0x00010000;
const NETFLAG_ACK: c_uint = 0x00020000;
const NETFLAG_NAK: c_uint = 0x00040000;
const NETFLAG_EOM: c_uint = 0x00080000;
const NETFLAG_UNRELIABLE: c_uint = 0x00100000;
const NETFLAG_CTL: c_uint = 0x80000000;

const NET_PROTOCOL_VERSION: c_int = 3;

const CCREQ_CONNECT: c_int = 0x01;
const CCREQ_SERVER_INFO: c_int = 0x02;
const CCREQ_PLAYER_INFO: c_int = 0x03;
const CCREQ_RULE_INFO: c_int = 0x04;

const CCREP_ACCEPT: c_int = 0x81;
const CCREP_REJECT: c_int = 0x82;
const CCREP_SERVER_INFO: c_int = 0x83;
const CCREP_PLAYER_INFO: c_int = 0x84;
const CCREP_RULE_INFO: c_int = 0x85;

const SRC_COMMAND: c_int = 1; // cmd_source == src_command (src_client=0, src_command=1)
const AF_INET: c_int = 2;
const KEY_MENU: c_int = 3; // keydest_t key_menu

// --- net_landriver_t (net.h) — the platform LAN-driver dispatch table ---
#[repr(C)]
struct NetLanDriver {
    name: *const c_char,
    initialized: c_int,
    controlSock: c_int,
    Init: Option<unsafe extern "C" fn() -> c_int>,
    Shutdown: Option<unsafe extern "C" fn()>,
    Listen: Option<unsafe extern "C" fn(c_int)>,
    OpenSocket: Option<unsafe extern "C" fn(c_int) -> c_int>,
    CloseSocket: Option<unsafe extern "C" fn(c_int) -> c_int>,
    Connect: Option<unsafe extern "C" fn(c_int, *mut qsockaddr) -> c_int>,
    CheckNewConnections: Option<unsafe extern "C" fn() -> c_int>,
    Read: Option<unsafe extern "C" fn(c_int, *mut u8, c_int, *mut qsockaddr) -> c_int>,
    Write: Option<unsafe extern "C" fn(c_int, *mut u8, c_int, *mut qsockaddr) -> c_int>,
    Broadcast: Option<unsafe extern "C" fn(c_int, *mut u8, c_int) -> c_int>,
    AddrToString: Option<unsafe extern "C" fn(*mut qsockaddr) -> *mut c_char>,
    StringToAddr: Option<unsafe extern "C" fn(*mut c_char, *mut qsockaddr) -> c_int>,
    GetSocketAddr: Option<unsafe extern "C" fn(c_int, *mut qsockaddr) -> c_int>,
    GetNameFromAddr: Option<unsafe extern "C" fn(*mut qsockaddr, *mut c_char) -> c_int>,
    GetAddrFromName: Option<unsafe extern "C" fn(*mut c_char, *mut qsockaddr) -> c_int>,
    AddrCompare: Option<unsafe extern "C" fn(*mut qsockaddr, *mut qsockaddr) -> c_int>,
    GetSocketPort: Option<unsafe extern "C" fn(*mut qsockaddr) -> c_int>,
    SetSocketPort: Option<unsafe extern "C" fn(*mut qsockaddr, c_int) -> c_int>,
}

/// The LAN-driver dispatch table, formerly net_macos.c (the last platform
/// net file). One live entry — the Network.framework UDP driver
/// (net_apple.cpp) — and a zeroed tail, exactly as the C array had.
/// Datagram_Init writes `initialized` and `controlSock`, hence `static mut`.
const EMPTY_LAN_DRIVER: NetLanDriver = NetLanDriver {
    name: core::ptr::null(),
    initialized: 0,
    controlSock: 0,
    Init: None,
    Shutdown: None,
    Listen: None,
    OpenSocket: None,
    CloseSocket: None,
    Connect: None,
    CheckNewConnections: None,
    Read: None,
    Write: None,
    Broadcast: None,
    AddrToString: None,
    StringToAddr: None,
    GetSocketAddr: None,
    GetNameFromAddr: None,
    GetAddrFromName: None,
    AddrCompare: None,
    GetSocketPort: None,
    SetSocketPort: None,
};

#[no_mangle]
static mut net_landrivers: [NetLanDriver; 8] = [
    NetLanDriver {
        name: c"UDP".as_ptr(),
        initialized: 0,
        controlSock: 0,
        Init: Some(UDP_Init),
        Shutdown: Some(UDP_Shutdown),
        Listen: Some(UDP_Listen),
        OpenSocket: Some(UDP_OpenSocket),
        CloseSocket: Some(UDP_CloseSocket),
        Connect: Some(UDP_Connect),
        CheckNewConnections: Some(UDP_CheckNewConnections),
        Read: Some(UDP_Read),
        Write: Some(UDP_Write),
        Broadcast: Some(UDP_Broadcast),
        AddrToString: Some(UDP_AddrToString),
        StringToAddr: Some(UDP_StringToAddr),
        GetSocketAddr: Some(UDP_GetSocketAddr),
        GetNameFromAddr: Some(UDP_GetNameFromAddr),
        GetAddrFromName: Some(UDP_GetAddrFromName),
        AddrCompare: Some(UDP_AddrCompare),
        GetSocketPort: Some(UDP_GetSocketPort),
        SetSocketPort: Some(UDP_SetSocketPort),
    },
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
    EMPTY_LAN_DRIVER,
];

#[no_mangle]
static net_numlandrivers: c_int = 1;

const _: () = {
    use core::mem::size_of;
    // net_landriver_t (net.h): name(8) + initialized(4) + controlSock(4)
    // + 18 fn ptrs (144). net.h's extern declaration is still the C view,
    // so the Rust-owned table must keep this exact layout.
    assert!(size_of::<NetLanDriver>() == 160);
};

#[repr(C)]
pub struct PollProcedure {
    next: *mut PollProcedure,
    nextTime: f64,
    procedure: Option<unsafe extern "C" fn(*mut c_void)>,
    arg: *mut c_void,
}
unsafe impl Sync for PollProcedure {}

/// hostcache_t (net.h) — mirrors net_main.rs's HostCache; same 96-byte layout.
#[repr(C)]
struct HostCache {
    name: [c_char; 16],
    map: [c_char; 16],
    cname: [c_char; 32],
    users: c_int,
    maxusers: c_int,
    driver: c_int,
    ldriver: c_int,
    addr: qsockaddr,
}

type IntFn = unsafe extern "C" fn(c_int) -> c_int;

// `packetBuffer` — the wire buffer: { uint length; uint sequence; byte data[]. }
#[repr(C)]
struct PacketBuffer {
    length: c_uint,
    sequence: c_uint,
    data: [u8; MAX_DATAGRAM],
}
static mut packetBuffer: PacketBuffer = PacketBuffer {
    length: 0,
    sequence: 0,
    data: [0; MAX_DATAGRAM],
};

const _: () = {
    use core::mem::size_of;
    assert!(size_of::<HostCache>() == 96);
    // length+sequence header sits at offset 0/4, data at 8 — matches NET_HEADERSIZE.
    assert!(core::mem::offset_of!(PacketBuffer, data) == 8);
};

// --- statistic counters (net_dgrm.c globals, Rust-owned) ---
#[no_mangle]
pub static mut packetsSent: c_int = 0;
#[no_mangle]
pub static mut packetsReSent: c_int = 0;
#[no_mangle]
pub static mut packetsReceived: c_int = 0;
#[no_mangle]
pub static mut receivedDuplicateCount: c_int = 0;
#[no_mangle]
pub static mut shortPacketCount: c_int = 0;
#[no_mangle]
pub static mut droppedDatagrams: c_int = 0;

static mut net_landriverlevel: c_int = 0;
static mut myDriverLevel: c_int = 0;

// --- BAN_TEST state ---
#[no_mangle]
pub static mut banAddr: c_uint = 0x00000000;
#[no_mangle]
pub static mut banMask: c_uint = 0xffffffff;

// --- test / test2 console-command state ---
static mut testInProgress: c_int = 0;
static mut testPollCount: c_int = 0;
static mut testDriver: c_int = 0;
static mut testSocket: c_int = 0;
#[no_mangle]
pub static mut testPollProcedure: PollProcedure = PollProcedure {
    next: null_mut(),
    nextTime: 0.0,
    procedure: Some(Test_Poll),
    arg: null_mut(),
};

static mut test2InProgress: c_int = 0;
static mut test2Driver: c_int = 0;
static mut test2Socket: c_int = 0;
#[no_mangle]
pub static mut test2PollProcedure: PollProcedure = PollProcedure {
    next: null_mut(),
    nextTime: 0.0,
    procedure: Some(Test2_Poll),
    arg: null_mut(),
};

// ---------------------------------------------------------------------------
// Externs: framework globals (net_main.rs), the LAN-driver table (net_macos.c),
// byte-swap pointers (qcommon_fs.rs), MSG/SZ (msg.rs), and engine services.
// ---------------------------------------------------------------------------
extern "C" {
    // net_main.rs
    static mut net_activeSockets: *mut qsocket_s;
    static mut net_message: sizebuf_t;
    static mut net_driverlevel: c_int;
    static mut net_time: f64;
    static mut net_activeconnections: c_int;
    static mut hostCacheCount: c_int;
    static mut hostcache: [HostCache; 8];
    static mut net_freeSockets: *mut qsocket_s; // for PrintStats walk
    static mut messagesSent: c_int;
    static mut messagesReceived: c_int;
    static mut unreliableMessagesSent: c_int;
    static mut unreliableMessagesReceived: c_int;
    static hostname: CvarT;
    fn NET_NewQSocket() -> *mut qsocket_s;
    fn NET_FreeQSocket(sock: *mut qsocket_s);
    fn NET_Close(sock: *mut qsocket_s);
    fn SetNetTime() -> f64;
    fn SchedulePollProcedure(proc_: *mut PollProcedure, timeOffset: f64);

    // Network.framework LAN driver entry points (src/macos/net_apple.cpp,
    // all extern "C"). The net_landrivers[] table below is built from these;
    // it lived in net_macos.c until the table moved to the Rust side.
    fn UDP_Init() -> c_int;
    fn UDP_Shutdown();
    fn UDP_Listen(state: c_int);
    fn UDP_OpenSocket(port: c_int) -> c_int;
    fn UDP_CloseSocket(socket: c_int) -> c_int;
    fn UDP_Connect(socket: c_int, addr: *mut qsockaddr) -> c_int;
    fn UDP_CheckNewConnections() -> c_int;
    fn UDP_Read(socket: c_int, buf: *mut u8, len: c_int, addr: *mut qsockaddr) -> c_int;
    fn UDP_Write(socket: c_int, buf: *mut u8, len: c_int, addr: *mut qsockaddr) -> c_int;
    fn UDP_Broadcast(socket: c_int, buf: *mut u8, len: c_int) -> c_int;
    fn UDP_AddrToString(addr: *mut qsockaddr) -> *mut c_char;
    fn UDP_StringToAddr(string: *mut c_char, addr: *mut qsockaddr) -> c_int;
    fn UDP_GetSocketAddr(socket: c_int, addr: *mut qsockaddr) -> c_int;
    fn UDP_GetNameFromAddr(addr: *mut qsockaddr, name: *mut c_char) -> c_int;
    fn UDP_GetAddrFromName(name: *mut c_char, addr: *mut qsockaddr) -> c_int;
    fn UDP_AddrCompare(addr1: *mut qsockaddr, addr2: *mut qsockaddr) -> c_int;
    fn UDP_GetSocketPort(addr: *mut qsockaddr) -> c_int;
    fn UDP_SetSocketPort(addr: *mut qsockaddr, port: c_int) -> c_int;

    // byte-swap function pointers (qcommon_fs.rs)
    static mut BigLong: Option<IntFn>;

    // server / client state
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut host_client: *mut client_t;
    static mut pr_global_struct: *mut crate::ffi::globalvars_t;
    static mut cvar_vars: *mut CvarT;

    // menu return path (menu.c)
    static mut m_return_state: c_int;
    static mut m_state: c_int;
    static mut m_return_onerror: c_int;
    static mut m_return_reason: [c_char; 32];
    static mut key_dest: c_int;
    static mut cmd_source: c_int;

    // MSG / SZ (msg.rs)
    fn SZ_Clear(buf: *mut sizebuf_t);
    fn SZ_Write(buf: *mut sizebuf_t, data: *const c_void, length: c_int);
    fn MSG_BeginReading();
    fn MSG_ReadLong() -> c_int;
    fn MSG_ReadByte() -> c_int;
    fn MSG_ReadString() -> *mut c_char;
    fn MSG_WriteLong(sb: *mut sizebuf_t, c: c_int);
    fn MSG_WriteByte(sb: *mut sizebuf_t, c: c_int);
    fn MSG_WriteString(sb: *mut sizebuf_t, s: *const c_char);

    // cvar lookup (cvar.rs)
    fn Cvar_FindVar(var_name: *const c_char) -> *mut CvarT;

    // engine services
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Sys_Error(fmt: *const c_char, ...);
    fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
    fn Cmd_Argc() -> c_int;
    fn Cmd_Argv(arg: c_int) -> *mut c_char;
    fn Cmd_ForwardToServer();
    fn COM_CheckParm(parm: *const c_char) -> c_int;
    fn Q_strcpy(dst: *mut c_char, src: *const c_char);
    fn Q_strncpy(dst: *mut c_char, src: *const c_char, count: c_int);
    fn Q_strcat(dst: *mut c_char, src: *const c_char);
    fn Q_strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_strcasecmp(a: *const c_char, b: *const c_char) -> c_int;
    fn Q_strlen(s: *const c_char) -> c_int;
    fn Q_memcpy(dst: *mut c_void, src: *const c_void, count: c_int);
    fn SV_ClientPrintf(fmt: *const c_char, ...);
    fn SCR_UpdateScreen();
    fn inet_addr(cp: *const c_char) -> c_uint;
    fn inet_ntoa(addr: in_addr) -> *mut c_char;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct in_addr {
    s_addr: c_uint,
}

// macro replacements: sfunc = net_landrivers[sock->landriver],
// dfunc = net_landrivers[net_landriverlevel].
#[inline]
unsafe fn sfunc(sock: *mut qsocket_s) -> *mut NetLanDriver {
    addr_of_mut!(net_landrivers[(*sock).landriver as usize])
}
#[inline]
unsafe fn dfunc() -> *mut NetLanDriver {
    addr_of_mut!(net_landrivers[net_landriverlevel as usize])
}
#[inline]
unsafe fn big_long(v: c_int) -> c_int {
    (BigLong.unwrap())(v)
}

// ===========================================================================
// BAN_TEST
// ===========================================================================
#[no_mangle]
pub unsafe extern "C" fn NET_Ban_f() {
    let mut addrStr = [0 as c_char; 32];
    let mut maskStr = [0 as c_char; 32];
    // print = Con_Printf or SV_ClientPrintf
    let print: unsafe extern "C" fn(*const c_char, ...);

    if cmd_source == SRC_COMMAND {
        if sv.active == 0 {
            Cmd_ForwardToServer();
            return;
        }
        print = Con_Printf;
    } else {
        if (*pr_global_struct).deathmatch != 0.0 && (*host_client).privileged == 0 {
            return;
        }
        print = SV_ClientPrintf;
    }

    match Cmd_Argc() {
        1 => {
            if (*(addr_of!(banAddr) as *const in_addr)).s_addr != 0 {
                Q_strcpy(
                    addrStr.as_mut_ptr(),
                    inet_ntoa(*(addr_of!(banAddr) as *const in_addr)),
                );
                Q_strcpy(
                    maskStr.as_mut_ptr(),
                    inet_ntoa(*(addr_of!(banMask) as *const in_addr)),
                );
                print(c"Banning %s [%s]\n".as_ptr(), addrStr.as_ptr(), maskStr.as_ptr());
            } else {
                print(c"Banning not active\n".as_ptr());
            }
        }
        2 => {
            if Q_strcasecmp(Cmd_Argv(1), c"off".as_ptr()) == 0 {
                banAddr = 0x00000000;
            } else {
                banAddr = inet_addr(Cmd_Argv(1));
            }
            banMask = 0xffffffff;
        }
        3 => {
            banAddr = inet_addr(Cmd_Argv(1));
            banMask = inet_addr(Cmd_Argv(2));
        }
        _ => {
            print(c"BAN ip_address [mask]\n".as_ptr());
        }
    }
}

// ===========================================================================
// Reliable send path
// ===========================================================================
#[no_mangle]
pub unsafe extern "C" fn Datagram_SendMessage(sock: *mut qsocket_s, data: *mut sizebuf_t) -> c_int {
    let dataLen: c_uint;
    let eom: c_uint;

    if (*data).cursize > NET_MAXMESSAGE as c_int {
        // D-NET-6 (audit fix): C's guard sits inside #ifdef DEBUG
        // (net_dgrm.c:143); the port's MAX_MSGLEN bump to 32000 made the
        // sendMessage[8192] overflow reachable, so the guard is live here.
        // See DEVIATIONS.md.
        Sys_Error(
            c"Datagram_SendMessage: message too big %i\n".as_ptr(),
            (*data).cursize,
        );
    }
    Q_memcpy(
        (*sock).sendMessage.as_mut_ptr() as *mut c_void,
        (*data).data as *const c_void,
        (*data).cursize,
    );
    (*sock).sendMessageLength = (*data).cursize;

    if (*data).cursize as usize <= MAX_DATAGRAM {
        dataLen = (*data).cursize as c_uint;
        eom = NETFLAG_EOM;
    } else {
        dataLen = MAX_DATAGRAM as c_uint;
        eom = 0;
    }
    let packetLen = NET_HEADERSIZE + dataLen;

    packetBuffer.length = big_long((packetLen | (NETFLAG_DATA | eom)) as c_int) as c_uint;
    packetBuffer.sequence = big_long((*sock).sendSequence as c_int) as c_uint;
    (*sock).sendSequence = (*sock).sendSequence.wrapping_add(1);
    Q_memcpy(
        addr_of_mut!(packetBuffer.data) as *mut c_void,
        (*sock).sendMessage.as_ptr() as *const c_void,
        dataLen as c_int,
    );

    (*sock).canSend = 0; // false

    if (write_lan(sfunc(sock), (*sock).socket, addr_of_mut!(packetBuffer) as *mut u8, packetLen as c_int, addr_of_mut!((*sock).addr))) == -1 {
        return -1;
    }

    (*sock).lastSendTime = net_time;
    packetsSent += 1;
    1
}

#[no_mangle]
pub unsafe extern "C" fn SendMessageNext(sock: *mut qsocket_s) -> c_int {
    let dataLen: c_uint;
    let eom: c_uint;

    if (*sock).sendMessageLength as usize <= MAX_DATAGRAM {
        dataLen = (*sock).sendMessageLength as c_uint;
        eom = NETFLAG_EOM;
    } else {
        dataLen = MAX_DATAGRAM as c_uint;
        eom = 0;
    }
    let packetLen = NET_HEADERSIZE + dataLen;

    packetBuffer.length = big_long((packetLen | (NETFLAG_DATA | eom)) as c_int) as c_uint;
    packetBuffer.sequence = big_long((*sock).sendSequence as c_int) as c_uint;
    (*sock).sendSequence = (*sock).sendSequence.wrapping_add(1);
    Q_memcpy(
        addr_of_mut!(packetBuffer.data) as *mut c_void,
        (*sock).sendMessage.as_ptr() as *const c_void,
        dataLen as c_int,
    );

    (*sock).sendNext = 0; // false

    if write_lan(sfunc(sock), (*sock).socket, addr_of_mut!(packetBuffer) as *mut u8, packetLen as c_int, addr_of_mut!((*sock).addr)) == -1 {
        return -1;
    }

    (*sock).lastSendTime = net_time;
    packetsSent += 1;
    1
}

#[no_mangle]
pub unsafe extern "C" fn ReSendMessage(sock: *mut qsocket_s) -> c_int {
    let dataLen: c_uint;
    let eom: c_uint;

    if (*sock).sendMessageLength as usize <= MAX_DATAGRAM {
        dataLen = (*sock).sendMessageLength as c_uint;
        eom = NETFLAG_EOM;
    } else {
        dataLen = MAX_DATAGRAM as c_uint;
        eom = 0;
    }
    let packetLen = NET_HEADERSIZE + dataLen;

    packetBuffer.length = big_long((packetLen | (NETFLAG_DATA | eom)) as c_int) as c_uint;
    packetBuffer.sequence = big_long((*sock).sendSequence.wrapping_sub(1) as c_int) as c_uint;
    Q_memcpy(
        addr_of_mut!(packetBuffer.data) as *mut c_void,
        (*sock).sendMessage.as_ptr() as *const c_void,
        dataLen as c_int,
    );

    (*sock).sendNext = 0; // false

    if write_lan(sfunc(sock), (*sock).socket, addr_of_mut!(packetBuffer) as *mut u8, packetLen as c_int, addr_of_mut!((*sock).addr)) == -1 {
        return -1;
    }

    (*sock).lastSendTime = net_time;
    packetsReSent += 1;
    1
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_CanSendMessage(sock: *mut qsocket_s) -> c_int {
    if (*sock).sendNext != 0 {
        SendMessageNext(sock);
    }
    (*sock).canSend as c_int
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_CanSendUnreliableMessage(_sock: *mut qsocket_s) -> c_int {
    1 // true
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_SendUnreliableMessage(
    sock: *mut qsocket_s,
    data: *mut sizebuf_t,
) -> c_int {
    if (*data).cursize > MAX_DATAGRAM as c_int {
        // D-NET-6 (audit fix): C's guard sits inside #ifdef DEBUG
        // (net_dgrm.c:269); made live here — an oversized unreliable send
        // would memcpy past packetBuffer.data. See DEVIATIONS.md.
        Sys_Error(
            c"Datagram_SendUnreliableMessage: message too big %i\n".as_ptr(),
            (*data).cursize,
        );
    }
    let packetLen = NET_HEADERSIZE as c_int + (*data).cursize;

    packetBuffer.length = big_long((packetLen as c_uint | NETFLAG_UNRELIABLE) as c_int) as c_uint;
    packetBuffer.sequence = big_long((*sock).unreliableSendSequence as c_int) as c_uint;
    (*sock).unreliableSendSequence = (*sock).unreliableSendSequence.wrapping_add(1);
    Q_memcpy(
        addr_of_mut!(packetBuffer.data) as *mut c_void,
        (*data).data as *const c_void,
        (*data).cursize,
    );

    if write_lan(sfunc(sock), (*sock).socket, addr_of_mut!(packetBuffer) as *mut u8, packetLen, addr_of_mut!((*sock).addr)) == -1 {
        return -1;
    }

    packetsSent += 1;
    1
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_GetMessage(sock: *mut qsocket_s) -> c_int {
    let mut length: c_uint;
    let mut flags: c_uint;
    let mut ret: c_int = 0;
    let mut readaddr: qsockaddr = core::mem::zeroed();
    let mut sequence: c_uint;
    let count: c_uint;

    if (*sock).canSend == 0 && (net_time - (*sock).lastSendTime) > 1.0 {
        ReSendMessage(sock);
    }

    loop {
        length = read_lan(
            sfunc(sock),
            (*sock).socket,
            addr_of_mut!(packetBuffer) as *mut u8,
            NET_DATAGRAMSIZE,
            addr_of_mut!(readaddr),
        ) as c_uint;

        if length == 0 {
            break;
        }

        if length == (-1i32) as c_uint {
            Con_Printf(c"Read error\n".as_ptr());
            return -1;
        }

        if addrcompare_lan(sfunc(sock), addr_of_mut!(readaddr), addr_of_mut!((*sock).addr)) != 0 {
            continue;
        }

        if length < NET_HEADERSIZE {
            shortPacketCount += 1;
            continue;
        }

        length = big_long(packetBuffer.length as c_int) as c_uint;
        flags = length & !NETFLAG_LENGTH_MASK;
        length &= NETFLAG_LENGTH_MASK;

        if flags & NETFLAG_CTL != 0 {
            continue;
        }

        sequence = big_long(packetBuffer.sequence as c_int) as c_uint;
        packetsReceived += 1;

        if flags & NETFLAG_UNRELIABLE != 0 {
            if sequence < (*sock).unreliableReceiveSequence {
                Con_DPrintf(c"Got a stale datagram\n".as_ptr());
                ret = 0;
                break;
            }
            if sequence != (*sock).unreliableReceiveSequence {
                count = sequence - (*sock).unreliableReceiveSequence;
                droppedDatagrams += count as c_int;
                Con_DPrintf(c"Dropped %u datagram(s)\n".as_ptr(), count);
            }
            (*sock).unreliableReceiveSequence = sequence + 1;

            length -= NET_HEADERSIZE;

            if length > net_message.maxsize as c_uint {
                // D-NET-2 (audit fix): C SZ_Write'd an attacker-declared
                // length into the 8192-byte net_message and SZ_GetSpace
                // Sys_Error'd (one-packet kill). Drop the packet instead.
                // Unsigned compare: also catches a length underflow below 8.
                shortPacketCount += 1;
                ret = 0;
                break;
            }

            SZ_Clear(addr_of_mut!(net_message));
            SZ_Write(
                addr_of_mut!(net_message),
                addr_of!(packetBuffer.data) as *const c_void,
                length as c_int,
            );

            ret = 2;
            break;
        }

        if flags & NETFLAG_ACK != 0 {
            if sequence != (*sock).sendSequence.wrapping_sub(1) {
                Con_DPrintf(c"Stale ACK received\n".as_ptr());
                continue;
            }
            if sequence == (*sock).ackSequence {
                (*sock).ackSequence = (*sock).ackSequence.wrapping_add(1);
                if (*sock).ackSequence != (*sock).sendSequence {
                    Con_DPrintf(c"ack sequencing error\n".as_ptr());
                }
            } else {
                Con_DPrintf(c"Duplicate ACK received\n".as_ptr());
                continue;
            }
            (*sock).sendMessageLength -= MAX_DATAGRAM as c_int;
            if (*sock).sendMessageLength > 0 {
                Q_memcpy(
                    (*sock).sendMessage.as_mut_ptr() as *mut c_void,
                    (*sock).sendMessage.as_ptr().add(MAX_DATAGRAM) as *const c_void,
                    (*sock).sendMessageLength,
                );
                (*sock).sendNext = 1; // true
            } else {
                (*sock).sendMessageLength = 0;
                (*sock).canSend = 1; // true
            }
            continue;
        }

        if flags & NETFLAG_DATA != 0 {
            packetBuffer.length = big_long((NET_HEADERSIZE | NETFLAG_ACK) as c_int) as c_uint;
            packetBuffer.sequence = big_long(sequence as c_int) as c_uint;
            write_lan(
                sfunc(sock),
                (*sock).socket,
                addr_of_mut!(packetBuffer) as *mut u8,
                NET_HEADERSIZE as c_int,
                addr_of_mut!(readaddr),
            );

            if sequence != (*sock).receiveSequence {
                receivedDuplicateCount += 1;
                continue;
            }
            (*sock).receiveSequence = (*sock).receiveSequence.wrapping_add(1);

            length -= NET_HEADERSIZE;

            if flags & NETFLAG_EOM != 0 {
                if ((*sock).receiveMessageLength as c_uint).saturating_add(length)
                    > net_message.maxsize as c_uint
                {
                    // D-NET-3 (audit fix): C assembled past net_message
                    // capacity and SZ_GetSpace Sys_Error'd (one-packet
                    // kill). Abandon the partial reassembly and drop.
                    (*sock).receiveMessageLength = 0;
                    shortPacketCount += 1;
                    ret = 0;
                    break;
                }
                SZ_Clear(addr_of_mut!(net_message));
                SZ_Write(
                    addr_of_mut!(net_message),
                    (*sock).receiveMessage.as_ptr() as *const c_void,
                    (*sock).receiveMessageLength,
                );
                SZ_Write(
                    addr_of_mut!(net_message),
                    addr_of!(packetBuffer.data) as *const c_void,
                    length as c_int,
                );
                (*sock).receiveMessageLength = 0;

                ret = 1;
                break;
            }

            if !net_channel_room_available((*sock).receiveMessageLength, length as c_int) {
                // D-NET-1 (audit fix): C memcpy'd the attacker-declared
                // length into receiveMessage[8192] at a growing offset
                // (remote memory corruption; when length exceeded the
                // received packet it also read past packetBuffer — info
                // leak). Abandon the reassembly and drop. See DEVIATIONS.md.
                (*sock).receiveMessageLength = 0;
                shortPacketCount += 1;
                ret = 0;
                break;
            }
            Q_memcpy(
                (*sock).receiveMessage.as_mut_ptr().add((*sock).receiveMessageLength as usize)
                    as *mut c_void,
                addr_of!(packetBuffer.data) as *const c_void,
                length as c_int,
            );
            (*sock).receiveMessageLength += length as c_int;
            continue;
        }
    }

    if (*sock).sendNext != 0 {
        SendMessageNext(sock);
    }

    ret
}

#[no_mangle]
pub unsafe extern "C" fn PrintStats(s: *mut qsocket_s) {
    Con_Printf(c"canSend = %4u   \n".as_ptr(), (*s).canSend);
    Con_Printf(c"sendSeq = %4u   ".as_ptr(), (*s).sendSequence);
    Con_Printf(c"recvSeq = %4u   \n".as_ptr(), (*s).receiveSequence);
    Con_Printf(c"\n".as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn NET_Stats_f() {
    if Cmd_Argc() == 1 {
        Con_Printf(c"unreliable messages sent   = %i\n".as_ptr(), unreliableMessagesSent);
        Con_Printf(c"unreliable messages recv   = %i\n".as_ptr(), unreliableMessagesReceived);
        Con_Printf(c"reliable messages sent     = %i\n".as_ptr(), messagesSent);
        Con_Printf(c"reliable messages received = %i\n".as_ptr(), messagesReceived);
        Con_Printf(c"packetsSent                = %i\n".as_ptr(), packetsSent);
        Con_Printf(c"packetsReSent              = %i\n".as_ptr(), packetsReSent);
        Con_Printf(c"packetsReceived            = %i\n".as_ptr(), packetsReceived);
        Con_Printf(c"receivedDuplicateCount     = %i\n".as_ptr(), receivedDuplicateCount);
        Con_Printf(c"shortPacketCount           = %i\n".as_ptr(), shortPacketCount);
        Con_Printf(c"droppedDatagrams           = %i\n".as_ptr(), droppedDatagrams);
    } else if Q_strcmp(Cmd_Argv(1), c"*".as_ptr()) == 0 {
        let mut s = net_activeSockets;
        while !s.is_null() {
            PrintStats(s);
            s = (*s).next;
        }
        s = net_freeSockets;
        while !s.is_null() {
            PrintStats(s);
            s = (*s).next;
        }
    } else {
        let mut s = net_activeSockets;
        while !s.is_null() {
            if Q_strcasecmp(Cmd_Argv(1), (*s).address.as_ptr()) == 0 {
                break;
            }
            s = (*s).next;
        }
        if s.is_null() {
            s = net_freeSockets;
            while !s.is_null() {
                if Q_strcasecmp(Cmd_Argv(1), (*s).address.as_ptr()) == 0 {
                    break;
                }
                s = (*s).next;
            }
        }
        if s.is_null() {
            return;
        }
        PrintStats(s);
    }
}

// ===========================================================================
// test / test2 console commands (player-info / rule-info probes)
// ===========================================================================
unsafe extern "C" fn Test_Poll(_arg: *mut c_void) {
    let mut clientaddr: qsockaddr = core::mem::zeroed();
    let mut control: c_int;
    let mut name = [0 as c_char; 32];
    let mut address = [0 as c_char; 64];
    let mut colors: c_int;
    let mut frags: c_int;
    let mut connectTime: c_int;
    let mut playerNumber: u8;

    net_landriverlevel = testDriver;

    loop {
        let len = read_lan(
            dfunc(),
            testSocket,
            net_message.data,
            net_message.maxsize,
            addr_of_mut!(clientaddr),
        );
        if (len as usize) < core::mem::size_of::<c_int>() {
            break;
        }

        net_message.cursize = len;

        MSG_BeginReading();
        control = big_long(*(net_message.data as *const c_int));
        MSG_ReadLong();
        if control == -1 {
            break;
        }
        if (control as c_uint & !NETFLAG_LENGTH_MASK) != NETFLAG_CTL {
            break;
        }
        if (control as c_uint & NETFLAG_LENGTH_MASK) != len as c_uint {
            break;
        }

        if MSG_ReadByte() != CCREP_PLAYER_INFO {
            Sys_Error(c"Unexpected repsonse to Player Info request\n".as_ptr());
        }

        playerNumber = MSG_ReadByte() as u8;
        // D-NET-7 (audit fix): C strcpy'd attacker strings into fixed
        // stack buffers. Q_strncpy(dst, src, cap-1) writes <= cap bytes.
        Q_strncpy(name.as_mut_ptr(), MSG_ReadString(), 31);
        colors = MSG_ReadLong();
        frags = MSG_ReadLong();
        connectTime = MSG_ReadLong();
        Q_strncpy(address.as_mut_ptr(), MSG_ReadString(), 63);

        let _ = playerNumber;
        Con_Printf(
            c"%s\n  frags:%3i  colors:%u %u  time:%u\n  %s\n".as_ptr(),
            name.as_ptr(),
            frags,
            colors >> 4,
            colors & 0x0f,
            connectTime / 60,
            address.as_ptr(),
        );
    }

    testPollCount -= 1;
    if testPollCount != 0 {
        SchedulePollProcedure(addr_of_mut!(testPollProcedure), 0.1);
    } else {
        closesocket_lan(dfunc(), testSocket);
        testInProgress = 0;
    }
}

unsafe extern "C" fn Test_f() {
    let host = Cmd_Argv(1);
    let mut n: c_int;
    let mut max = MAX_SCOREBOARD;
    let mut sendaddr: qsockaddr = core::mem::zeroed();

    if testInProgress != 0 {
        return;
    }

    let mut just_do_it = false;

    if !host.is_null() && hostCacheCount != 0 {
        n = 0;
        while n < hostCacheCount {
            if Q_strcasecmp(host, hostcache[n as usize].name.as_ptr()) == 0 {
                if hostcache[n as usize].driver != myDriverLevel {
                    n += 1;
                    continue;
                }
                net_landriverlevel = hostcache[n as usize].ldriver;
                max = hostcache[n as usize].maxusers;
                Q_memcpy(
                    addr_of_mut!(sendaddr) as *mut c_void,
                    addr_of!(hostcache[n as usize].addr) as *const c_void,
                    core::mem::size_of::<qsockaddr>() as c_int,
                );
                break;
            }
            n += 1;
        }
        if n < hostCacheCount {
            just_do_it = true;
        }
    }

    if !just_do_it {
        net_landriverlevel = 0;
        while net_landriverlevel < net_numlandrivers {
            if net_landrivers[net_landriverlevel as usize].initialized != 0
                && getaddrfromname_lan(dfunc(), host, addr_of_mut!(sendaddr)) != -1
            {
                break;
            }
            net_landriverlevel += 1;
        }
        if net_landriverlevel == net_numlandrivers {
            return;
        }
    }

    // JustDoIt:
    testSocket = opensocket_lan(dfunc(), 0);
    if testSocket == -1 {
        return;
    }

    testInProgress = 1;
    testPollCount = 20;
    testDriver = net_landriverlevel;

    n = 0;
    while n < max {
        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREQ_PLAYER_INFO);
        MSG_WriteByte(addr_of_mut!(net_message), n);
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), testSocket, net_message.data, net_message.cursize, addr_of_mut!(sendaddr));
        n += 1;
    }
    SZ_Clear(addr_of_mut!(net_message));
    SchedulePollProcedure(addr_of_mut!(testPollProcedure), 0.1);
}

unsafe extern "C" fn Test2_Poll(_arg: *mut c_void) {
    let mut clientaddr: qsockaddr = core::mem::zeroed();
    let control: c_int;
    let mut name = [0 as c_char; 256];
    let mut value = [0 as c_char; 256];

    net_landriverlevel = test2Driver;
    name[0] = 0;

    // Mirrors the C `for (;;)` fallthrough shape: each pass ends in `return`
    // or `break` to the shared Error tail, so the body runs at most once
    // (clippy never_loop flags it; the C shape is kept for auditability).
    #[allow(clippy::never_loop)]
    'block: loop {
        let len = read_lan(
            dfunc(),
            test2Socket,
            net_message.data,
            net_message.maxsize,
            addr_of_mut!(clientaddr),
        );
        if (len as usize) < core::mem::size_of::<c_int>() {
            // Reschedule
            SchedulePollProcedure(addr_of_mut!(test2PollProcedure), 0.05);
            return;
        }

        net_message.cursize = len;

        MSG_BeginReading();
        control = big_long(*(net_message.data as *const c_int));
        MSG_ReadLong();
        if control == -1 {
            break 'block; // Error
        }
        if (control as c_uint & !NETFLAG_LENGTH_MASK) != NETFLAG_CTL {
            break 'block;
        }
        if (control as c_uint & NETFLAG_LENGTH_MASK) != len as c_uint {
            break 'block;
        }

        if MSG_ReadByte() != CCREP_RULE_INFO {
            break 'block;
        }

        // D-NET-7 (audit fix): clamped copies; see Test_Poll.
        Q_strncpy(name.as_mut_ptr(), MSG_ReadString(), 255);
        if name[0] == 0 {
            // Done
            closesocket_lan(dfunc(), test2Socket);
            test2InProgress = 0;
            return;
        }
        Q_strncpy(value.as_mut_ptr(), MSG_ReadString(), 255);

        Con_Printf(c"%-16.16s  %-16.16s\n".as_ptr(), name.as_ptr(), value.as_ptr());

        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREQ_RULE_INFO);
        MSG_WriteString(addr_of_mut!(net_message), name.as_ptr());
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), test2Socket, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));

        // Reschedule
        SchedulePollProcedure(addr_of_mut!(test2PollProcedure), 0.05);
        return;
    }

    // Error:
    Con_Printf(c"Unexpected repsonse to Rule Info request\n".as_ptr());
    // Done:
    closesocket_lan(dfunc(), test2Socket);
    test2InProgress = 0;
}

unsafe extern "C" fn Test2_f() {
    let host = Cmd_Argv(1);
    let mut n: c_int;
    let mut sendaddr: qsockaddr = core::mem::zeroed();

    if test2InProgress != 0 {
        return;
    }

    let mut just_do_it = false;

    if !host.is_null() && hostCacheCount != 0 {
        n = 0;
        while n < hostCacheCount {
            if Q_strcasecmp(host, hostcache[n as usize].name.as_ptr()) == 0 {
                if hostcache[n as usize].driver != myDriverLevel {
                    n += 1;
                    continue;
                }
                net_landriverlevel = hostcache[n as usize].ldriver;
                Q_memcpy(
                    addr_of_mut!(sendaddr) as *mut c_void,
                    addr_of!(hostcache[n as usize].addr) as *const c_void,
                    core::mem::size_of::<qsockaddr>() as c_int,
                );
                break;
            }
            n += 1;
        }
        if n < hostCacheCount {
            just_do_it = true;
        }
    }

    if !just_do_it {
        net_landriverlevel = 0;
        while net_landriverlevel < net_numlandrivers {
            if net_landrivers[net_landriverlevel as usize].initialized != 0
                && getaddrfromname_lan(dfunc(), host, addr_of_mut!(sendaddr)) != -1
            {
                break;
            }
            net_landriverlevel += 1;
        }
        if net_landriverlevel == net_numlandrivers {
            return;
        }
    }

    // JustDoIt:
    test2Socket = opensocket_lan(dfunc(), 0);
    if test2Socket == -1 {
        return;
    }

    test2InProgress = 1;
    test2Driver = net_landriverlevel;

    SZ_Clear(addr_of_mut!(net_message));
    MSG_WriteLong(addr_of_mut!(net_message), 0);
    MSG_WriteByte(addr_of_mut!(net_message), CCREQ_RULE_INFO);
    MSG_WriteString(addr_of_mut!(net_message), c"".as_ptr());
    *(net_message.data as *mut c_int) =
        big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
    write_lan(dfunc(), test2Socket, net_message.data, net_message.cursize, addr_of_mut!(sendaddr));
    SZ_Clear(addr_of_mut!(net_message));
    SchedulePollProcedure(addr_of_mut!(test2PollProcedure), 0.05);
}

// ===========================================================================
// init / shutdown / listen / close
// ===========================================================================
#[no_mangle]
pub unsafe extern "C" fn Datagram_Init() -> c_int {
    myDriverLevel = net_driverlevel;
    Cmd_AddCommand(c"net_stats".as_ptr(), Some(NET_Stats_f));

    if COM_CheckParm(c"-nolan".as_ptr()) != 0 {
        return -1;
    }

    let mut i = 0;
    while i < net_numlandrivers {
        let csock = (net_landrivers[i as usize].Init.unwrap())();
        if csock != -1 {
            net_landrivers[i as usize].initialized = 1;
            net_landrivers[i as usize].controlSock = csock;
        }
        i += 1;
    }

    Cmd_AddCommand(c"ban".as_ptr(), Some(NET_Ban_f));
    Cmd_AddCommand(c"test".as_ptr(), Some(Test_f));
    Cmd_AddCommand(c"test2".as_ptr(), Some(Test2_f));

    0
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_Shutdown() {
    let mut i = 0;
    while i < net_numlandrivers {
        if net_landrivers[i as usize].initialized != 0 {
            (net_landrivers[i as usize].Shutdown.unwrap())();
            net_landrivers[i as usize].initialized = 0;
        }
        i += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_Close(sock: *mut qsocket_s) {
    (((*sfunc(sock)).CloseSocket).unwrap())((*sock).socket);
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_Listen(state: c_int) {
    let mut i = 0;
    while i < net_numlandrivers {
        if net_landrivers[i as usize].initialized != 0 {
            (net_landrivers[i as usize].Listen.unwrap())(state);
        }
        i += 1;
    }
}

// ===========================================================================
// _Datagram_CheckNewConnections — the CCREQ/CCREP control-message handler
// ===========================================================================
unsafe fn _Datagram_CheckNewConnections() -> *mut qsocket_s {
    let mut clientaddr: qsockaddr = core::mem::zeroed();
    let mut newaddr: qsockaddr = core::mem::zeroed();
    let newsock: c_int;
    let acceptsock: c_int;
    let sock: *mut qsocket_s;
    let mut s: *mut qsocket_s;
    let len: c_int;
    let command: c_int;
    let control: c_int;
    let mut ret: c_int;

    acceptsock = (((*dfunc()).CheckNewConnections).unwrap())();
    if acceptsock == -1 {
        return null_mut();
    }

    SZ_Clear(addr_of_mut!(net_message));

    len = read_lan(dfunc(), acceptsock, net_message.data, net_message.maxsize, addr_of_mut!(clientaddr));
    if (len as usize) < core::mem::size_of::<c_int>() {
        return null_mut();
    }
    net_message.cursize = len;

    MSG_BeginReading();
    control = big_long(*(net_message.data as *const c_int));
    MSG_ReadLong();
    if control == -1 {
        return null_mut();
    }
    if (control as c_uint & !NETFLAG_LENGTH_MASK) != NETFLAG_CTL {
        return null_mut();
    }
    if (control as c_uint & NETFLAG_LENGTH_MASK) != len as c_uint {
        return null_mut();
    }

    command = MSG_ReadByte();
    if command == CCREQ_SERVER_INFO {
        if Q_strcmp(MSG_ReadString(), c"QUAKE".as_ptr()) != 0 {
            return null_mut();
        }

        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREP_SERVER_INFO);
        getsocketaddr_lan(dfunc(), acceptsock, addr_of_mut!(newaddr));
        MSG_WriteString(addr_of_mut!(net_message), addrtostring_lan(dfunc(), addr_of_mut!(newaddr)));
        MSG_WriteString(addr_of_mut!(net_message), hostname.string);
        MSG_WriteString(addr_of_mut!(net_message), addr_of!(sv.name) as *const c_char);
        MSG_WriteByte(addr_of_mut!(net_message), net_activeconnections);
        MSG_WriteByte(addr_of_mut!(net_message), svs.maxclients);
        MSG_WriteByte(addr_of_mut!(net_message), NET_PROTOCOL_VERSION);
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));
        return null_mut();
    }

    if command == CCREQ_PLAYER_INFO {
        let playerNumber: c_int;
        let mut activeNumber: c_int;
        let mut clientNumber: c_int;
        let mut client: *mut client_t;

        playerNumber = MSG_ReadByte();
        activeNumber = -1;
        clientNumber = 0;
        client = svs.clients;
        while clientNumber < svs.maxclients {
            if (*client).active != 0 {
                activeNumber += 1;
                if activeNumber == playerNumber {
                    break;
                }
            }
            clientNumber += 1;
            client = client.add(1);
        }
        if clientNumber == svs.maxclients {
            return null_mut();
        }

        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREP_PLAYER_INFO);
        MSG_WriteByte(addr_of_mut!(net_message), playerNumber);
        MSG_WriteString(addr_of_mut!(net_message), (*client).name.as_ptr());
        MSG_WriteLong(addr_of_mut!(net_message), (*client).colors);
        MSG_WriteLong(addr_of_mut!(net_message), (*(*client).edict).v.frags as c_int);
        MSG_WriteLong(
            addr_of_mut!(net_message),
            (net_time - (*(*client).netconnection).connecttime) as c_int,
        );
        MSG_WriteString(addr_of_mut!(net_message), (*(*client).netconnection).address.as_ptr());
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));

        return null_mut();
    }

    if command == CCREQ_RULE_INFO {
        let prevCvarName: *mut c_char;
        let mut var: *mut CvarT;

        // find the search start location
        prevCvarName = MSG_ReadString();
        if *prevCvarName != 0 {
            var = Cvar_FindVar(prevCvarName);
            if var.is_null() {
                return null_mut();
            }
            var = (*var).next;
        } else {
            var = cvar_vars;
        }

        // search for the next server cvar
        while !var.is_null() {
            if (*var).server != 0 {
                break;
            }
            var = (*var).next;
        }

        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREP_RULE_INFO);
        if !var.is_null() {
            MSG_WriteString(addr_of_mut!(net_message), (*var).name);
            MSG_WriteString(addr_of_mut!(net_message), (*var).string);
        }
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));

        return null_mut();
    }

    if command != CCREQ_CONNECT {
        return null_mut();
    }

    if Q_strcmp(MSG_ReadString(), c"QUAKE".as_ptr()) != 0 {
        return null_mut();
    }

    if MSG_ReadByte() != NET_PROTOCOL_VERSION {
        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREP_REJECT);
        MSG_WriteString(addr_of_mut!(net_message), c"Incompatible version.\n".as_ptr());
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));
        return null_mut();
    }

    // check for a ban (BAN_TEST); clientaddr.sa_family == AF_INET
    if clientaddr.sa_family as c_int == AF_INET {
        // testAddr = ((struct sockaddr_in *)&clientaddr)->sin_addr.s_addr;
        // sockaddr_in: { sa_len(1) sin_family(1) sin_port(2) sin_addr(4) ... },
        // sin_addr is at byte offset 4 in the BSD sockaddr (== qsockaddr.sa_data[2]).
        let testAddr =
            *((addr_of!(clientaddr) as *const u8).add(4) as *const c_uint);
        if (testAddr & banMask) == banAddr {
            SZ_Clear(addr_of_mut!(net_message));
            MSG_WriteLong(addr_of_mut!(net_message), 0);
            MSG_WriteByte(addr_of_mut!(net_message), CCREP_REJECT);
            MSG_WriteString(addr_of_mut!(net_message), c"You have been banned.\n".as_ptr());
            *(net_message.data as *mut c_int) = big_long(
                (NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int,
            );
            write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
            SZ_Clear(addr_of_mut!(net_message));
            return null_mut();
        }
    }

    // see if this guy is already connected
    s = net_activeSockets;
    while !s.is_null() {
        if (*s).driver != net_driverlevel {
            s = (*s).next;
            continue;
        }
        ret = addrcompare_lan(dfunc(), addr_of_mut!(clientaddr), addr_of_mut!((*s).addr));
        if ret >= 0 {
            // is this a duplicate connection request?
            if ret == 0 && net_time - (*s).connecttime < 2.0 {
                SZ_Clear(addr_of_mut!(net_message));
                MSG_WriteLong(addr_of_mut!(net_message), 0);
                MSG_WriteByte(addr_of_mut!(net_message), CCREP_ACCEPT);
                getsocketaddr_lan(dfunc(), (*s).socket, addr_of_mut!(newaddr));
                MSG_WriteLong(addr_of_mut!(net_message), getsocketport_lan(dfunc(), addr_of_mut!(newaddr)));
                *(net_message.data as *mut c_int) = big_long(
                    (NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int,
                );
                write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
                SZ_Clear(addr_of_mut!(net_message));
                return null_mut();
            }
            // somebody coming back from a crash/disconnect; close old qsocket
            NET_Close(s);
            return null_mut();
        }
        s = (*s).next;
    }

    // allocate a QSocket
    sock = NET_NewQSocket();
    if sock.is_null() {
        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREP_REJECT);
        MSG_WriteString(addr_of_mut!(net_message), c"Server is full.\n".as_ptr());
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
        SZ_Clear(addr_of_mut!(net_message));
        return null_mut();
    }

    // allocate a network socket
    newsock = opensocket_lan(dfunc(), 0);
    if newsock == -1 {
        NET_FreeQSocket(sock);
        return null_mut();
    }

    // connect to the client
    if connect_lan(dfunc(), newsock, addr_of_mut!(clientaddr)) == -1 {
        closesocket_lan(dfunc(), newsock);
        NET_FreeQSocket(sock);
        return null_mut();
    }

    // everything is allocated, just fill in the details
    (*sock).socket = newsock;
    (*sock).landriver = net_landriverlevel;
    (*sock).addr = clientaddr;
    Q_strcpy((*sock).address.as_mut_ptr(), addrtostring_lan(dfunc(), addr_of_mut!(clientaddr)));

    // send him back the info about the server connection he has been allocated
    SZ_Clear(addr_of_mut!(net_message));
    MSG_WriteLong(addr_of_mut!(net_message), 0);
    MSG_WriteByte(addr_of_mut!(net_message), CCREP_ACCEPT);
    getsocketaddr_lan(dfunc(), newsock, addr_of_mut!(newaddr));
    MSG_WriteLong(addr_of_mut!(net_message), getsocketport_lan(dfunc(), addr_of_mut!(newaddr)));
    *(net_message.data as *mut c_int) =
        big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
    write_lan(dfunc(), acceptsock, net_message.data, net_message.cursize, addr_of_mut!(clientaddr));
    SZ_Clear(addr_of_mut!(net_message));

    sock
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_CheckNewConnections() -> *mut qsocket_s {
    let mut ret: *mut qsocket_s = null_mut();

    net_landriverlevel = 0;
    while net_landriverlevel < net_numlandrivers {
        if net_landrivers[net_landriverlevel as usize].initialized != 0 {
            ret = _Datagram_CheckNewConnections();
            if !ret.is_null() {
                break;
            }
        }
        net_landriverlevel += 1;
    }
    ret
}

// ===========================================================================
// _Datagram_SearchForHosts — slist host discovery / cache population
// ===========================================================================
unsafe fn _Datagram_SearchForHosts(xmit: c_int) {
    let mut ret: c_int;
    let mut n: c_int;
    let mut i: c_int;
    let mut readaddr: qsockaddr = core::mem::zeroed();
    let mut myaddr: qsockaddr = core::mem::zeroed();
    let mut control: c_int;

    getsocketaddr_lan(dfunc(), (*dfunc()).controlSock, addr_of_mut!(myaddr));
    if xmit != 0 {
        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREQ_SERVER_INFO);
        MSG_WriteString(addr_of_mut!(net_message), c"QUAKE".as_ptr());
        MSG_WriteByte(addr_of_mut!(net_message), NET_PROTOCOL_VERSION);
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        broadcast_lan(dfunc(), (*dfunc()).controlSock, net_message.data, net_message.cursize);
        SZ_Clear(addr_of_mut!(net_message));
    }

    loop {
        ret = read_lan(dfunc(), (*dfunc()).controlSock, net_message.data, net_message.maxsize, addr_of_mut!(readaddr));
        if ret <= 0 {
            break;
        }
        if (ret as usize) < core::mem::size_of::<c_int>() {
            continue;
        }
        net_message.cursize = ret;

        // don't answer our own query
        if addrcompare_lan(dfunc(), addr_of_mut!(readaddr), addr_of_mut!(myaddr)) >= 0 {
            continue;
        }

        // is the cache full?
        if hostCacheCount == HOSTCACHESIZE {
            continue;
        }

        MSG_BeginReading();
        control = big_long(*(net_message.data as *const c_int));
        MSG_ReadLong();
        if control == -1 {
            continue;
        }
        if (control as c_uint & !NETFLAG_LENGTH_MASK) != NETFLAG_CTL {
            continue;
        }
        if (control as c_uint & NETFLAG_LENGTH_MASK) != ret as c_uint {
            continue;
        }

        if MSG_ReadByte() != CCREP_SERVER_INFO {
            continue;
        }

        getaddrfromname_lan(dfunc(), MSG_ReadString(), addr_of_mut!(readaddr));
        // search the cache for this server
        n = 0;
        while n < hostCacheCount {
            if addrcompare_lan(dfunc(), addr_of_mut!(readaddr), addr_of_mut!(hostcache[n as usize].addr)) == 0 {
                break;
            }
            n += 1;
        }

        // is it already there?
        if n < hostCacheCount {
            continue;
        }

        // add it
        hostCacheCount += 1;
        // D-NET-4 (audit fix): C strcpy'd/strcat'd attacker-controlled
        // names through the 16-byte hostcache fields (net_dgrm.c:1141).
        // Clamped copies (<= 15 chars + NUL) keep vanilla's in-bounds
        // behavior. See DEVIATIONS.md.
        Q_strncpy(hostcache[n as usize].name.as_mut_ptr(), MSG_ReadString(), 15);
        Q_strncpy(hostcache[n as usize].map.as_mut_ptr(), MSG_ReadString(), 15);
        hostcache[n as usize].users = MSG_ReadByte();
        hostcache[n as usize].maxusers = MSG_ReadByte();
        if MSG_ReadByte() != NET_PROTOCOL_VERSION {
            Q_strncpy(
                hostcache[n as usize].cname.as_mut_ptr(),
                hostcache[n as usize].name.as_ptr(),
                15,
            );
            hostcache[n as usize].cname[14] = 0;
            hostcache[n as usize].name[0] = b'*' as c_char;
            Q_strncpy(
                hostcache[n as usize].name.as_mut_ptr().add(1),
                hostcache[n as usize].cname.as_ptr(),
                14,
            );
        }
        Q_memcpy(
            addr_of_mut!(hostcache[n as usize].addr) as *mut c_void,
            addr_of!(readaddr) as *const c_void,
            core::mem::size_of::<qsockaddr>() as c_int,
        );
        hostcache[n as usize].driver = net_driverlevel;
        hostcache[n as usize].ldriver = net_landriverlevel;
        Q_strcpy(hostcache[n as usize].cname.as_mut_ptr(), addrtostring_lan(dfunc(), addr_of_mut!(readaddr)));

        // check for a name conflict
        i = 0;
        while i < hostCacheCount {
            if i == n {
                i += 1;
                continue;
            }
            if Q_strcasecmp(hostcache[n as usize].name.as_ptr(), hostcache[i as usize].name.as_ptr()) == 0 {
                // D-NET-5 (audit fix): the vanilla index arithmetic hit
                // name[-1] on empty names and name[i]/name[i+1] past [16]
                // on overflowed names (Rust: bounds panic = abort).
                // Now a checked helper. See DEVIATIONS.md.
                hostcache_bump_suffix(addr_of_mut!(hostcache[n as usize].name).as_mut().unwrap());
                i = -1;
            }
            i += 1;
        }
    }
}

// ===========================================================================
// Hostile-input hardening (P0 audit fixes). Every behavioral deviation from
// the frozen C on hostile input is documented in DEVIATIONS.md (D-NET-*).
// ===========================================================================

/// `NET_MAXMESSAGE` (net.h) — the per-qsocket receiveMessage/sendMessage
/// channel size. Mirrors net_main.rs:26 (kept private there).
const NET_MAXMESSAGE: c_int = 8192;

/// Room rule for the reliable reassembly channel (the C had none): a DATA
/// fragment of `incoming` bytes may be appended to the 8192-byte
/// receiveMessage only while it fits. Zero-length fragments are allowed
/// (vanilla memcpy'd 0 bytes and advanced the sequence; harmless).
fn net_channel_room_available(receive_message_len: c_int, incoming: c_int) -> bool {
    incoming >= 0
        && receive_message_len >= 0
        && receive_message_len <= NET_MAXMESSAGE as c_int
        && incoming <= NET_MAXMESSAGE as c_int - receive_message_len
}

/// Vanilla's hostcache name-conflict suffix bump (net_dgrm.c:1163-1170),
/// made memory-safe. C indexed name[-1] on empty names and name[i]/name[i+1]
/// past [16] on overflowed names; Rust's bounds checks turned those into
/// process aborts. Call with the CLAMPED copy (<= 15 chars + NUL).
fn hostcache_bump_suffix(name: &mut [c_char; 16]) {
    // strlen of the clamped copy: a NUL always exists within the 16 bytes.
    let len = name.iter().position(|&c| c == 0).unwrap_or(16);
    if len == 0 {
        return; // D-NET-5: C read name[-1] here; nothing to suffix
    }
    let i = len;
    if i < 15 && name[i - 1] > b'8' as c_char {
        name[i] = b'0' as c_char;
        if i + 1 < 16 {
            name[i + 1] = 0;
        }
    } else {
        name[i - 1] = name[i - 1].wrapping_add(1); // C's char++ wraps
    }
}

#[cfg(test)]
mod hostile_net_tests {
    use super::*;

    fn cstr16(buf: &mut [c_char; 16], s: &[u8]) {
        for (i, &b) in s.iter().enumerate() {
            buf[i] = b as c_char;
        }
        buf[s.len()] = 0;
    }

    #[test]
    fn channel_room_rule() {
        assert!(net_channel_room_available(0, 8192)); // fills exactly
        assert!(net_channel_room_available(8000, 192));
        assert!(!net_channel_room_available(8000, 193));
        assert!(net_channel_room_available(8192, 0)); // zero-length append
        assert!(!net_channel_room_available(8192, 1));
        assert!(!net_channel_room_available(0, 8193)); // attacker-declared 0xFFFF
        assert!(!net_channel_room_available(0, -1)); // defensive
        assert!(!net_channel_room_available(-1, 0)); // defensive
    }

    #[test]
    fn hostcache_bump_matches_vanilla_for_in_bounds_names() {
        // Vanilla: i = strlen; if (i < 15 && name[i-1] > '8') { name[i]='0'; name[i+1]=0; }
        //         else { name[i-1]++; }
        let mut n = [0 as c_char; 16];
        cstr16(&mut n, b"abc"); // last 'c' > '8' -> append '0'
        hostcache_bump_suffix(&mut n);
        assert_eq!(
            &n[..5],
            &[b'a' as c_char, b'b' as c_char, b'c' as c_char, b'0' as c_char, 0]
        );

        let mut n = [0 as c_char; 16];
        cstr16(&mut n, b"abc8"); // '8' is not > '8' -> bump in place
        hostcache_bump_suffix(&mut n);
        assert_eq!(n[3], b'9' as c_char);

        let mut n = [0 as c_char; 16];
        cstr16(&mut n, b"abc9"); // '9' > '8' -> append '0' (vanilla quirk)
        hostcache_bump_suffix(&mut n);
        assert_eq!(n[3], b'9' as c_char);
        assert_eq!(n[4], b'0' as c_char);
    }

    #[test]
    fn hostcache_bump_never_indexes_out_of_bounds() {
        // Empty name: vanilla read name[-1] (UB) / Rust panicked. Keep as-is.
        let mut n = [0 as c_char; 16];
        hostcache_bump_suffix(&mut n);
        assert!(n.iter().all(|&c| c == 0));

        // Full 15-char names: only the last char may change, never index 15+.
        let mut n = [0 as c_char; 16];
        cstr16(&mut n, b"aaaaaaaaaaaaaa8"); // 15 chars
        hostcache_bump_suffix(&mut n);
        assert_eq!(n[14], b'9' as c_char);

        let mut n = [0 as c_char; 16];
        cstr16(&mut n, b"aaaaaaaaaaaaaa9"); // 15 chars, i<15 false -> bump
        hostcache_bump_suffix(&mut n);
        assert_eq!(n[14], b':' as c_char);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_SearchForHosts(xmit: c_int) {
    net_landriverlevel = 0;
    while net_landriverlevel < net_numlandrivers {
        if hostCacheCount == HOSTCACHESIZE {
            break;
        }
        if net_landrivers[net_landriverlevel as usize].initialized != 0 {
            _Datagram_SearchForHosts(xmit);
        }
        net_landriverlevel += 1;
    }
}

// ===========================================================================
// _Datagram_Connect — the client side of the CCREQ_CONNECT handshake
// ===========================================================================
unsafe fn _Datagram_Connect(host: *mut c_char) -> *mut qsocket_s {
    let mut sendaddr: qsockaddr = core::mem::zeroed();
    let mut readaddr: qsockaddr = core::mem::zeroed();
    let sock: *mut qsocket_s;
    let newsock: c_int;
    let mut ret: c_int;
    let mut reps: c_int;
    let mut start_time: f64;
    let mut control: c_int;
    let reason: *const c_char;

    // see if we can resolve the host name
    if getaddrfromname_lan(dfunc(), host, addr_of_mut!(sendaddr)) == -1 {
        return null_mut();
    }

    newsock = opensocket_lan(dfunc(), 0);
    if newsock == -1 {
        return null_mut();
    }

    sock = NET_NewQSocket();
    if sock.is_null() {
        // ErrorReturn2
        closesocket_lan(dfunc(), newsock);
        if m_return_onerror != 0 {
            key_dest = KEY_MENU;
            m_state = m_return_state;
            m_return_onerror = 0;
        }
        return null_mut();
    }
    (*sock).socket = newsock;
    (*sock).landriver = net_landriverlevel;

    // connect to the host
    if connect_lan(dfunc(), newsock, addr_of_mut!(sendaddr)) == -1 {
        return error_return(sock, newsock);
    }

    // send the connection request
    Con_Printf(c"trying...\n".as_ptr());
    SCR_UpdateScreen();
    start_time = net_time;

    ret = 0;
    reps = 0;
    while reps < 3 {
        SZ_Clear(addr_of_mut!(net_message));
        MSG_WriteLong(addr_of_mut!(net_message), 0);
        MSG_WriteByte(addr_of_mut!(net_message), CCREQ_CONNECT);
        MSG_WriteString(addr_of_mut!(net_message), c"QUAKE".as_ptr());
        MSG_WriteByte(addr_of_mut!(net_message), NET_PROTOCOL_VERSION);
        *(net_message.data as *mut c_int) =
            big_long((NETFLAG_CTL | (net_message.cursize as c_uint & NETFLAG_LENGTH_MASK)) as c_int);
        write_lan(dfunc(), newsock, net_message.data, net_message.cursize, addr_of_mut!(sendaddr));
        SZ_Clear(addr_of_mut!(net_message));
        loop {
            ret = read_lan(dfunc(), newsock, net_message.data, net_message.maxsize, addr_of_mut!(readaddr));
            // if we got something, validate it
            if ret > 0 {
                // is it from the right place?
                if addrcompare_lan(sfunc(sock), addr_of_mut!(readaddr), addr_of_mut!(sendaddr)) != 0 {
                    ret = 0;
                } else if (ret as usize) < core::mem::size_of::<c_int>() {
                    ret = 0;
                } else {
                    net_message.cursize = ret;
                    MSG_BeginReading();

                    control = big_long(*(net_message.data as *const c_int));
                    MSG_ReadLong();
                    if control == -1 {
                        ret = 0;
                    } else if (control as c_uint & !NETFLAG_LENGTH_MASK) != NETFLAG_CTL {
                        ret = 0;
                    } else if (control as c_uint & NETFLAG_LENGTH_MASK) != ret as c_uint {
                        ret = 0;
                    }
                }
            }
            if !(ret == 0 && (SetNetTime() - start_time) < 2.5) {
                break;
            }
        }
        if ret != 0 {
            break;
        }
        Con_Printf(c"still trying...\n".as_ptr());
        SCR_UpdateScreen();
        start_time = SetNetTime();
        reps += 1;
    }

    if ret == 0 {
        reason = c"No Response".as_ptr();
        Con_Printf(c"%s\n".as_ptr(), reason);
        Q_strcpy(addr_of_mut!(m_return_reason) as *mut c_char, reason);
        return error_return(sock, newsock);
    }

    if ret == -1 {
        reason = c"Network Error".as_ptr();
        Con_Printf(c"%s\n".as_ptr(), reason);
        Q_strcpy(addr_of_mut!(m_return_reason) as *mut c_char, reason);
        return error_return(sock, newsock);
    }

    ret = MSG_ReadByte();
    if ret == CCREP_REJECT {
        let reason = MSG_ReadString();
        // D-NET-8 (audit fix): C passed an attacker-controlled string as
        // the printf FORMAT (net_dgrm.c:1309) -> vsprintf stack overflow.
        // Print it as an argument instead. See DEVIATIONS.md.
        Con_Printf(c"%s".as_ptr(), reason);
        Q_strncpy(addr_of_mut!(m_return_reason) as *mut c_char, reason, 31);
        return error_return(sock, newsock);
    }

    if ret == CCREP_ACCEPT {
        Q_memcpy(
            addr_of_mut!((*sock).addr) as *mut c_void,
            addr_of!(sendaddr) as *const c_void,
            core::mem::size_of::<qsockaddr>() as c_int,
        );
        setsocketport_lan(dfunc(), addr_of_mut!((*sock).addr), MSG_ReadLong());
    } else {
        reason = c"Bad Response".as_ptr();
        Con_Printf(c"%s\n".as_ptr(), reason);
        Q_strcpy(addr_of_mut!(m_return_reason) as *mut c_char, reason);
        return error_return(sock, newsock);
    }

    getnamefromaddr_lan(dfunc(), addr_of_mut!(sendaddr), (*sock).address.as_mut_ptr());

    Con_Printf(c"Connection accepted\n".as_ptr());
    (*sock).lastMessageTime = SetNetTime();

    // switch the connection to the specified address
    if connect_lan(dfunc(), newsock, addr_of_mut!((*sock).addr)) == -1 {
        reason = c"Connect to Game failed".as_ptr();
        Con_Printf(c"%s\n".as_ptr(), reason);
        Q_strcpy(addr_of_mut!(m_return_reason) as *mut c_char, reason);
        return error_return(sock, newsock);
    }

    m_return_onerror = 0;
    sock
}

// ErrorReturn: NET_FreeQSocket then fall into ErrorReturn2.
unsafe fn error_return(sock: *mut qsocket_s, newsock: c_int) -> *mut qsocket_s {
    NET_FreeQSocket(sock);
    closesocket_lan(dfunc(), newsock);
    if m_return_onerror != 0 {
        key_dest = KEY_MENU;
        m_state = m_return_state;
        m_return_onerror = 0;
    }
    null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn Datagram_Connect(host: *mut c_char) -> *mut qsocket_s {
    let mut ret: *mut qsocket_s = null_mut();

    net_landriverlevel = 0;
    while net_landriverlevel < net_numlandrivers {
        if net_landrivers[net_landriverlevel as usize].initialized != 0 {
            ret = _Datagram_Connect(host);
            if !ret.is_null() {
                break;
            }
        }
        net_landriverlevel += 1;
    }
    ret
}

// ---------------------------------------------------------------------------
// Thin wrappers over the landriver function-pointer table (the dfunc./sfunc.
// member calls in the C). Each just unwraps the Option and forwards.
// ---------------------------------------------------------------------------
#[inline]
unsafe fn read_lan(d: *mut NetLanDriver, socket: c_int, buf: *mut u8, len: c_int, addr: *mut qsockaddr) -> c_int {
    ((*d).Read.unwrap())(socket, buf, len, addr)
}
#[inline]
unsafe fn write_lan(d: *mut NetLanDriver, socket: c_int, buf: *mut u8, len: c_int, addr: *mut qsockaddr) -> c_int {
    ((*d).Write.unwrap())(socket, buf, len, addr)
}
#[inline]
unsafe fn broadcast_lan(d: *mut NetLanDriver, socket: c_int, buf: *mut u8, len: c_int) -> c_int {
    ((*d).Broadcast.unwrap())(socket, buf, len)
}
#[inline]
unsafe fn opensocket_lan(d: *mut NetLanDriver, port: c_int) -> c_int {
    ((*d).OpenSocket.unwrap())(port)
}
#[inline]
unsafe fn closesocket_lan(d: *mut NetLanDriver, socket: c_int) -> c_int {
    ((*d).CloseSocket.unwrap())(socket)
}
#[inline]
unsafe fn connect_lan(d: *mut NetLanDriver, socket: c_int, addr: *mut qsockaddr) -> c_int {
    ((*d).Connect.unwrap())(socket, addr)
}
#[inline]
unsafe fn addrcompare_lan(d: *mut NetLanDriver, a: *mut qsockaddr, b: *mut qsockaddr) -> c_int {
    ((*d).AddrCompare.unwrap())(a, b)
}
#[inline]
unsafe fn addrtostring_lan(d: *mut NetLanDriver, addr: *mut qsockaddr) -> *mut c_char {
    ((*d).AddrToString.unwrap())(addr)
}
#[inline]
unsafe fn getsocketaddr_lan(d: *mut NetLanDriver, socket: c_int, addr: *mut qsockaddr) -> c_int {
    ((*d).GetSocketAddr.unwrap())(socket, addr)
}
#[inline]
unsafe fn getnamefromaddr_lan(d: *mut NetLanDriver, addr: *mut qsockaddr, name: *mut c_char) -> c_int {
    ((*d).GetNameFromAddr.unwrap())(addr, name)
}
#[inline]
unsafe fn getaddrfromname_lan(d: *mut NetLanDriver, name: *mut c_char, addr: *mut qsockaddr) -> c_int {
    ((*d).GetAddrFromName.unwrap())(name, addr)
}
#[inline]
unsafe fn getsocketport_lan(d: *mut NetLanDriver, addr: *mut qsockaddr) -> c_int {
    ((*d).GetSocketPort.unwrap())(addr)
}
#[inline]
unsafe fn setsocketport_lan(d: *mut NetLanDriver, addr: *mut qsockaddr, port: c_int) -> c_int {
    ((*d).SetSocketPort.unwrap())(addr, port)
}
