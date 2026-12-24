//! Port of net_vcr.c — the VCR debug net driver (records/replays network traffic
//! for deterministic debugging). Dead in normal play: VCR_Init only runs under
//! -record/-playback (net_main.c sets net_drivers[0].Init = VCR_Init only then),
//! so this is link-completeness when retiring net_vcr.c; a bug touches only the
//! VCR path. Engine-only. The qsocket_t layout is re-transcribed from net.h and
//! offset-asserted (same struct net_loop uses; the asserts catch any drift).
#![cfg(feature = "engine")]

use crate::ffi::sizebuf_t;
use core::ffi::{c_char, c_void};
use core::mem::size_of;
use core::ptr::{addr_of_mut, null_mut};

const VCR_OP_CONNECT: i32 = 1;
const VCR_OP_GETMESSAGE: i32 = 2;
const VCR_OP_SENDMESSAGE: i32 = 3;
const VCR_OP_CANSENDMESSAGE: i32 = 4;
const VCR_MAX_MESSAGE: i32 = 4;
const NET_NAMELEN: i32 = 64;

#[repr(C)]
struct QSockAddr {
    sa_family: i16,
    sa_data: [u8; 14],
}

#[repr(C)]
pub struct QSocket {
    next: *mut QSocket,
    connecttime: f64,
    last_message_time: f64,
    last_send_time: f64,
    disconnected: i32,
    can_send: i32,
    send_next: i32,
    driver: i32,
    landriver: i32,
    socket: i32,
    driverdata: *mut c_void,
    ack_sequence: u32,
    send_sequence: u32,
    unreliable_send_sequence: u32,
    send_message_length: i32,
    send_message: [u8; 8192],
    receive_sequence: u32,
    unreliable_receive_sequence: u32,
    receive_message_length: i32,
    receive_message: [u8; 8192],
    addr: QSockAddr,
    address: [u8; 64],
}

const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(QSocket, driverdata) == 56);
    assert!(offset_of!(QSocket, address) == 16492);
    assert!(size_of::<QSocket>() == 16560);
};

/// net_driver_t (net.h) — the driver dispatch table; VCR_Init overwrites
/// net_drivers[0]'s entries with the VCR functions.
#[repr(C)]
struct NetDriver {
    name: *mut c_char,
    initialized: i32,
    init: Option<unsafe extern "C" fn() -> i32>,
    listen: Option<unsafe extern "C" fn(i32)>,
    search_for_hosts: Option<unsafe extern "C" fn(i32)>,
    connect: Option<unsafe extern "C" fn(*mut c_char) -> *mut QSocket>,
    check_new_connections: Option<unsafe extern "C" fn() -> *mut QSocket>,
    q_get_message: Option<unsafe extern "C" fn(*mut QSocket) -> i32>,
    q_send_message: Option<unsafe extern "C" fn(*mut QSocket, *mut sizebuf_t) -> i32>,
    send_unreliable_message: Option<unsafe extern "C" fn(*mut QSocket, *mut sizebuf_t) -> i32>,
    can_send_message: Option<unsafe extern "C" fn(*mut QSocket) -> i32>,
    can_send_unreliable_message: Option<unsafe extern "C" fn(*mut QSocket) -> i32>,
    close: Option<unsafe extern "C" fn(*mut QSocket)>,
    shutdown: Option<unsafe extern "C" fn()>,
    control_sock: i32,
}

/// net_vcr.c's file-scope `next` record (the upcoming replay event).
#[repr(C)]
#[derive(Clone, Copy)]
struct Next {
    time: f64,
    op: i32,
    session: i64,
}
static mut NEXT: Next = Next { time: 0.0, op: 0, session: 0 };

extern "C" {
    static mut net_drivers: NetDriver; // net_drivers[]; the symbol is element 0
    static mut vcrFile: i32;
    static host_time: f64;
    static mut net_message: sizebuf_t;
    fn Sys_FileRead(handle: i32, dest: *mut c_void, count: i32) -> i32;
    fn Sys_Error(fmt: *const c_char, ...);
    fn NET_NewQSocket() -> *mut crate::ffi::qsocket_s;
}

unsafe fn vcr_read_next() {
    if Sys_FileRead(vcrFile, addr_of_mut!(NEXT) as *mut c_void, size_of::<Next>() as i32) == 0 {
        NEXT.op = 255;
        Sys_Error(c"=== END OF PLAYBACK===\n".as_ptr());
    }
    if NEXT.op < 1 || NEXT.op > VCR_MAX_MESSAGE {
        Sys_Error(c"VCR_ReadNext: bad op".as_ptr());
    }
}

#[no_mangle]
pub unsafe extern "C" fn VCR_Init() -> i32 {
    let d = &mut *addr_of_mut!(net_drivers);
    d.init = Some(VCR_Init);
    d.search_for_hosts = Some(VCR_SearchForHosts);
    d.connect = Some(VCR_Connect);
    d.check_new_connections = Some(VCR_CheckNewConnections);
    d.q_get_message = Some(VCR_GetMessage);
    d.q_send_message = Some(VCR_SendMessage);
    d.can_send_message = Some(VCR_CanSendMessage);
    d.close = Some(VCR_Close);
    d.shutdown = Some(VCR_Shutdown);
    Sys_FileRead(vcrFile, addr_of_mut!(NEXT) as *mut c_void, size_of::<Next>() as i32);
    0
}

#[no_mangle]
pub unsafe extern "C" fn VCR_Listen(_state: i32) {}

#[no_mangle]
pub unsafe extern "C" fn VCR_Shutdown() {}

#[no_mangle]
pub unsafe extern "C" fn VCR_SearchForHosts(_xmit: i32) {}

#[no_mangle]
pub unsafe extern "C" fn VCR_Connect(_host: *mut c_char) -> *mut QSocket {
    null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn VCR_Close(_sock: *mut QSocket) {}

#[no_mangle]
pub unsafe extern "C" fn VCR_GetMessage(sock: *mut QSocket) -> i32 {
    if host_time != NEXT.time || NEXT.op != VCR_OP_GETMESSAGE || NEXT.session != (*sock).driverdata as i64 {
        Sys_Error(c"VCR missmatch".as_ptr());
    }
    let mut ret: i32 = 0;
    Sys_FileRead(vcrFile, addr_of_mut!(ret) as *mut c_void, size_of::<i32>() as i32);
    if ret != 1 {
        vcr_read_next();
        return ret;
    }
    let nm = &mut *addr_of_mut!(net_message);
    Sys_FileRead(vcrFile, addr_of_mut!(nm.cursize) as *mut c_void, size_of::<i32>() as i32);
    Sys_FileRead(vcrFile, nm.data as *mut c_void, nm.cursize);
    vcr_read_next();
    1
}

#[no_mangle]
pub unsafe extern "C" fn VCR_SendMessage(sock: *mut QSocket, _data: *mut sizebuf_t) -> i32 {
    if host_time != NEXT.time || NEXT.op != VCR_OP_SENDMESSAGE || NEXT.session != (*sock).driverdata as i64 {
        Sys_Error(c"VCR missmatch".as_ptr());
    }
    let mut ret: i32 = 0;
    Sys_FileRead(vcrFile, addr_of_mut!(ret) as *mut c_void, size_of::<i32>() as i32);
    vcr_read_next();
    ret
}

#[no_mangle]
pub unsafe extern "C" fn VCR_CanSendMessage(sock: *mut QSocket) -> i32 {
    if host_time != NEXT.time || NEXT.op != VCR_OP_CANSENDMESSAGE || NEXT.session != (*sock).driverdata as i64 {
        Sys_Error(c"VCR missmatch".as_ptr());
    }
    let mut ret: i32 = 0;
    Sys_FileRead(vcrFile, addr_of_mut!(ret) as *mut c_void, size_of::<i32>() as i32);
    vcr_read_next();
    ret
}

#[no_mangle]
pub unsafe extern "C" fn VCR_CheckNewConnections() -> *mut QSocket {
    if host_time != NEXT.time || NEXT.op != VCR_OP_CONNECT {
        Sys_Error(c"VCR missmatch".as_ptr());
    }
    if NEXT.session == 0 {
        vcr_read_next();
        return null_mut();
    }
    let sock = NET_NewQSocket().cast::<QSocket>();
    (*sock).driverdata = NEXT.session as usize as *mut c_void;
    Sys_FileRead(vcrFile, (*sock).address.as_mut_ptr() as *mut c_void, NET_NAMELEN);
    vcr_read_next();
    sock
}
