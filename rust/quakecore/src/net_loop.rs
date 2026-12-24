//! Pure core of net_loop.c (the single-player loopback driver) — the
//! length-prefixed message framing that Loop_SendMessage / Loop_GetMessage move
//! between the two local qsockets' buffers, plus IntAlign. Diff-tested bit-for-bit
//! (`net_loop_parity`). The engine-gated Loop_* wrappers added at promote read
//! the qsocket buffers / net_message and call these.

/// `IntAlign` — round up to the next multiple of 4 (sizeof int). Lengths are
/// non-negative here, so the C's unsigned arithmetic and this agree.
pub fn int_align(value: i32) -> i32 {
    (value + 3) & !3
}

/// `Loop_SendMessage` / `Loop_SendUnreliableMessage` framing: append one message
/// to `buffer` at `buffer_len` — `[type, len_lo, len_hi, <align byte left as-is>,
/// data...]` — and return the new (IntAligned) buffer length. The 4th (align)
/// byte is skipped, not written, exactly as the C does.
pub fn loop_frame_message(buffer: &mut [u8], buffer_len: i32, msg_type: u8, data: &[u8]) -> i32 {
    let cursize = data.len();
    let mut b = buffer_len as usize;
    buffer[b] = msg_type;
    b += 1;
    buffer[b] = (cursize & 0xff) as u8;
    b += 1;
    buffer[b] = ((cursize >> 8) & 0xff) as u8;
    b += 1;
    b += 1; // align byte: skipped, left as-is
    buffer[b..b + cursize].copy_from_slice(data);
    int_align(buffer_len + cursize as i32 + 4)
}

/// `Loop_GetMessage` framing: pull the first message out of `receive_message`
/// (`receive_len` valid bytes) into `out`, shift the remainder down, and return
/// `(ret_type, new_receive_len)`. `out` receives the message payload (where the C
/// SZ_Writes into net_message).
pub fn loop_unframe_message(receive_message: &mut [u8], receive_len: i32, out: &mut Vec<u8>) -> (i32, i32) {
    let ret = receive_message[0] as i32;
    let length = receive_message[1] as i32 + ((receive_message[2] as i32) << 8);

    out.clear();
    out.extend_from_slice(&receive_message[4..4 + length as usize]);

    let consumed = int_align(length + 4);
    let new_len = receive_len - consumed;
    if new_len > 0 {
        // Q_memcpy(receiveMessage, &receiveMessage[consumed], new_len): a forward
        // copy with dst < src, i.e. memmove semantics.
        receive_message.copy_within(consumed as usize..(consumed + new_len) as usize, 0);
    }
    (ret, new_len)
}

/// `NET_MAXMESSAGE` (net.h) — the per-qsocket message buffer size.
const NET_MAXMESSAGE: i32 = 8192;

/// The overflow guard in `Loop_SendMessage` / `Loop_SendUnreliableMessage`. The
/// two paths reserve *different* slack: the reliable path uses `+ 4` (type +
/// len-lo + len-hi + align), but the unreliable path uses only
/// `sizeof(byte) + sizeof(short)` = `+ 3`. Returns true if the framed message
/// would not fit. (The buffer *advance* in `loop_frame_message` is `+ 4` for
/// both paths — only this guard differs between them.)
pub fn loop_send_overflows(buffer_len: i32, cursize: i32, unreliable: bool) -> bool {
    let extra = if unreliable { 3 } else { 4 };
    buffer_len + cursize + extra > NET_MAXMESSAGE
}

// ===========================================================================
// Engine-gated promotion of net_loop.c — the single-player loopback driver. The
// message movement (super::loop_*) is diff-tested; qsocket_t's offsets are pinned
// below; this is the thin connection/accept/send/get glue over both. The big
// structs (server_t/sizebuf_t) reuse crate::ffi; SZ_* reuse crate::msg.
// ===========================================================================
#[cfg(feature = "engine")]
mod engine {
    use super::{loop_frame_message, loop_send_overflows, loop_unframe_message};
    use crate::ffi::{client_static_t, server_static_t, server_t, sizebuf_t};
    use crate::msg::{SZ_Clear, SZ_Write};
    use core::ffi::{c_char, c_void};
    use core::ptr::{addr_of, addr_of_mut, null_mut};

    const CA_DEDICATED: u32 = 0; // cls.state is a u32 enum in the ffi

    #[repr(C)]
    struct CvarT {
        name: *mut c_char,
        string: *mut c_char,
        archive: i32,
        server: i32,
        value: f32,
        next: *mut CvarT,
    }

    #[repr(C)]
    pub(crate) struct QSockAddr {
        sa_family: i16,
        sa_data: [u8; 14],
    }

    /// qsocket_t (net.h) — the per-connection socket. 16 KB, mostly the two 8192-
    /// byte message buffers. Only a handful of fields are touched by the loopback
    /// driver (can_send, driverdata, the *_message buffers + lengths, address).
    #[repr(C)]
    pub(crate) struct QSocket {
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

    #[repr(C)]
    pub(crate) struct HostCache {
        name: [u8; 16],
        map: [u8; 16],
        cname: [u8; 32],
        users: i32,
        maxusers: i32,
        driver: i32,
        ldriver: i32,
        addr: QSockAddr,
    }

    const _: () = {
        use core::mem::{offset_of, size_of};
        assert!(size_of::<QSockAddr>() == 16);
        // the fields the loopback driver actually reads/writes:
        assert!(offset_of!(QSocket, can_send) == 36);
        assert!(offset_of!(QSocket, driverdata) == 56);
        assert!(offset_of!(QSocket, send_message_length) == 76);
        assert!(offset_of!(QSocket, send_message) == 80);
        assert!(offset_of!(QSocket, receive_message_length) == 8280);
        assert!(offset_of!(QSocket, receive_message) == 8284);
        assert!(offset_of!(QSocket, address) == 16492);
        assert!(size_of::<QSocket>() == 16560);
        // hostcache_t — also hand-transcribed; pin the fields Loop_SearchForHosts writes.
        assert!(offset_of!(HostCache, name) == 0);
        assert!(offset_of!(HostCache, map) == 16);
        assert!(offset_of!(HostCache, cname) == 32);
        assert!(offset_of!(HostCache, users) == 64);
        assert!(offset_of!(HostCache, driver) == 72);
        assert!(size_of::<HostCache>() == 96);
    };

    extern "C" {
        static mut net_message: sizebuf_t;
        static mut hostcache: HostCache; // hostcache[HOSTCACHESIZE]; symbol = element 0
        static mut hostCacheCount: i32;
        static net_activeconnections: i32;
        static net_driverlevel: i32;
        static hostname: CvarT;
        static sv: server_t;
        static svs: server_static_t;
        static cls: client_static_t;
        fn NET_NewQSocket() -> *mut crate::ffi::qsocket_s;
        fn Con_Printf(fmt: *const c_char, ...);
        fn Sys_Error(fmt: *const c_char, ...);
        fn Q_strcmp(a: *const c_char, b: *const c_char) -> i32;
        fn Q_strcpy(dst: *mut c_char, src: *const c_char);
    }

    // net_loop.c's file-scope globals, now Rust-owned.
    static mut LOCALCONNECTPENDING: bool = false;
    static mut LOOP_CLIENT: *mut QSocket = null_mut();
    static mut LOOP_SERVER: *mut QSocket = null_mut();

    #[no_mangle]
    pub unsafe extern "C" fn Loop_Init() -> i32 {
        if cls.state == CA_DEDICATED {
            return -1;
        }
        0
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_Shutdown() {}

    #[no_mangle]
    pub unsafe extern "C" fn Loop_Listen(_state: i32) {}

    #[no_mangle]
    pub unsafe extern "C" fn Loop_SearchForHosts(_xmit: i32) {
        if sv.active == 0 {
            return;
        }
        *addr_of_mut!(hostCacheCount) = 1;
        let hc = &mut *addr_of_mut!(hostcache);
        if Q_strcmp(hostname.string, c"UNNAMED".as_ptr()) == 0 {
            Q_strcpy(hc.name.as_mut_ptr() as *mut c_char, c"local".as_ptr());
        } else {
            Q_strcpy(hc.name.as_mut_ptr() as *mut c_char, hostname.string);
        }
        Q_strcpy(hc.map.as_mut_ptr() as *mut c_char, sv.name.as_ptr() as *const c_char);
        hc.users = *addr_of!(net_activeconnections);
        hc.maxusers = svs.maxclients;
        hc.driver = *addr_of!(net_driverlevel);
        Q_strcpy(hc.cname.as_mut_ptr() as *mut c_char, c"local".as_ptr());
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_Connect(host: *const c_char) -> *mut QSocket {
        if Q_strcmp(host, c"local".as_ptr()) != 0 {
            return null_mut();
        }
        LOCALCONNECTPENDING = true;

        if LOOP_CLIENT.is_null() {
            LOOP_CLIENT = NET_NewQSocket().cast();
            if LOOP_CLIENT.is_null() {
                Con_Printf(c"Loop_Connect: no qsocket available\n".as_ptr());
                return null_mut();
            }
            Q_strcpy((*LOOP_CLIENT).address.as_mut_ptr() as *mut c_char, c"localhost".as_ptr());
        }
        (*LOOP_CLIENT).receive_message_length = 0;
        (*LOOP_CLIENT).send_message_length = 0;
        (*LOOP_CLIENT).can_send = 1;

        if LOOP_SERVER.is_null() {
            LOOP_SERVER = NET_NewQSocket().cast();
            if LOOP_SERVER.is_null() {
                Con_Printf(c"Loop_Connect: no qsocket available\n".as_ptr());
                return null_mut();
            }
            Q_strcpy((*LOOP_SERVER).address.as_mut_ptr() as *mut c_char, c"LOCAL".as_ptr());
        }
        (*LOOP_SERVER).receive_message_length = 0;
        (*LOOP_SERVER).send_message_length = 0;
        (*LOOP_SERVER).can_send = 1;

        (*LOOP_CLIENT).driverdata = LOOP_SERVER as *mut c_void;
        (*LOOP_SERVER).driverdata = LOOP_CLIENT as *mut c_void;
        LOOP_CLIENT
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_CheckNewConnections() -> *mut QSocket {
        if !LOCALCONNECTPENDING {
            return null_mut();
        }
        LOCALCONNECTPENDING = false;
        (*LOOP_SERVER).send_message_length = 0;
        (*LOOP_SERVER).receive_message_length = 0;
        (*LOOP_SERVER).can_send = 1;
        (*LOOP_CLIENT).send_message_length = 0;
        (*LOOP_CLIENT).receive_message_length = 0;
        (*LOOP_CLIENT).can_send = 1;
        LOOP_SERVER
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_GetMessage(sock: *mut QSocket) -> i32 {
        let sock = &mut *sock;
        if sock.receive_message_length == 0 {
            return 0;
        }
        let mut msg = Vec::new();
        let (ret, new_len) = loop_unframe_message(&mut sock.receive_message, sock.receive_message_length, &mut msg);
        sock.receive_message_length = new_len;
        SZ_Clear(&mut *addr_of_mut!(net_message));
        SZ_Write(&mut *addr_of_mut!(net_message), msg.as_ptr(), msg.len() as i32);
        if !sock.driverdata.is_null() && ret == 1 {
            (*(sock.driverdata as *mut QSocket)).can_send = 1;
        }
        ret
    }

    unsafe fn send(sock: *mut QSocket, data: *mut sizebuf_t, msg_type: u8, unreliable: bool) -> i32 {
        let sock = &mut *sock;
        if sock.driverdata.is_null() {
            return -1;
        }
        let dest = &mut *(sock.driverdata as *mut QSocket);
        let data = &*data;
        let cursize = data.cursize;
        if loop_send_overflows(dest.receive_message_length, cursize, unreliable) {
            if unreliable {
                return 0;
            }
            Sys_Error(c"Loop_SendMessage: overflow\n".as_ptr());
        }
        let payload = core::slice::from_raw_parts(data.data, cursize as usize);
        dest.receive_message_length = loop_frame_message(&mut dest.receive_message, dest.receive_message_length, msg_type, payload);
        if !unreliable {
            sock.can_send = 0;
        }
        1
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_SendMessage(sock: *mut QSocket, data: *mut sizebuf_t) -> i32 {
        send(sock, data, 1, false)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_SendUnreliableMessage(sock: *mut QSocket, data: *mut sizebuf_t) -> i32 {
        send(sock, data, 2, true)
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_CanSendMessage(sock: *mut QSocket) -> i32 {
        let sock = &*sock;
        if sock.driverdata.is_null() {
            return 0;
        }
        sock.can_send
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_CanSendUnreliableMessage(_sock: *mut QSocket) -> i32 {
        1
    }

    #[no_mangle]
    pub unsafe extern "C" fn Loop_Close(sock: *mut QSocket) {
        let s = &mut *sock;
        if !s.driverdata.is_null() {
            (*(s.driverdata as *mut QSocket)).driverdata = null_mut();
        }
        s.receive_message_length = 0;
        s.send_message_length = 0;
        s.can_send = 1;
        if sock == LOOP_CLIENT {
            LOOP_CLIENT = null_mut();
        } else {
            LOOP_SERVER = null_mut();
        }
    }
}
