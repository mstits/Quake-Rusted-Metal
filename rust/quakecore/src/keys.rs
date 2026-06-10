//! Port of keys.c's key-name mapping: the `keynames[]` table and the
//! string<->keynum lookups used by bind/unbind. A deterministic table lookup
//! (no float math), verified by unit tests that pin every entry's value and the
//! special cases; the engine-gated `#[no_mangle]` wrappers added at promote read
//! Cmd args / write into a static buffer and call these.

/// (name, keynum), terminating NULL row dropped — matches keys.c's `keynames[]`.
pub static KEYNAMES: &[(&str, i32)] = &[
    ("TAB", 9), ("ENTER", 13), ("ESCAPE", 27), ("SPACE", 32),
    ("BACKSPACE", 127), ("UPARROW", 128), ("DOWNARROW", 129),
    ("LEFTARROW", 130), ("RIGHTARROW", 131), ("ALT", 132), ("CTRL", 133),
    ("SHIFT", 134),
    ("F1", 135), ("F2", 136), ("F3", 137), ("F4", 138), ("F5", 139),
    ("F6", 140), ("F7", 141), ("F8", 142), ("F9", 143), ("F10", 144),
    ("F11", 145), ("F12", 146),
    ("INS", 147), ("DEL", 148), ("PGDN", 149), ("PGUP", 150),
    ("HOME", 151), ("END", 152),
    ("MOUSE1", 200), ("MOUSE2", 201), ("MOUSE3", 202),
    ("JOY1", 203), ("JOY2", 204), ("JOY3", 205), ("JOY4", 206),
    ("AUX1", 207), ("AUX2", 208), ("AUX3", 209), ("AUX4", 210), ("AUX5", 211),
    ("AUX6", 212), ("AUX7", 213), ("AUX8", 214), ("AUX9", 215), ("AUX10", 216),
    ("AUX11", 217), ("AUX12", 218), ("AUX13", 219), ("AUX14", 220), ("AUX15", 221),
    ("AUX16", 222), ("AUX17", 223), ("AUX18", 224), ("AUX19", 225), ("AUX20", 226),
    ("AUX21", 227), ("AUX22", 228), ("AUX23", 229), ("AUX24", 230), ("AUX25", 231),
    ("AUX26", 232), ("AUX27", 233), ("AUX28", 234), ("AUX29", 235), ("AUX30", 236),
    ("AUX31", 237), ("AUX32", 238),
    ("PAUSE", 255),
    ("MWHEELUP", 239), ("MWHEELDOWN", 240),
    ("SEMICOLON", 59), // ';' — because a raw semicolon separates commands
];

/// What `Key_KeynumToString` returns: a fixed label or a single printable char.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyName {
    Label(&'static str),
    Char(u8),
}

/// `Key_StringToKeynum` — name (or single char) -> keynum, or -1.
pub fn key_string_to_keynum(s: &[u8]) -> i32 {
    if s.is_empty() || s[0] == 0 {
        return -1;
    }
    if s.len() == 1 || s[1] == 0 {
        return s[0] as i8 as i32; // str[0] (signed char on the target)
    }
    // up to the NUL if the slice is a C string; compare the printable prefix
    let name: &[u8] = match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    };
    for &(kn_name, keynum) in KEYNAMES.iter() {
        if name.eq_ignore_ascii_case(kn_name.as_bytes()) {
            return keynum;
        }
    }
    -1
}

/// `Key_KeynumToString` — keynum -> label / printable char.
pub fn key_keynum_to_string(keynum: i32) -> KeyName {
    if keynum == -1 {
        return KeyName::Label("<KEY NOT FOUND>");
    }
    if keynum > 32 && keynum < 127 {
        return KeyName::Char(keynum as u8); // printable ascii
    }
    for &(name, kn) in KEYNAMES.iter() {
        if keynum == kn {
            return KeyName::Label(name);
        }
    }
    KeyName::Label("<UNKNOWN KEYNUM>")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every (name, keynum) pinned to its keys.h value, in table order.
    const EXPECT: &[(&str, i32)] = KEYNAMES;

    #[test]
    fn string_to_keynum_table() {
        for &(name, keynum) in EXPECT {
            assert_eq!(key_string_to_keynum(name.as_bytes()), keynum, "name {name}");
            // case-insensitive (Q_strcasecmp)
            assert_eq!(key_string_to_keynum(name.to_lowercase().as_bytes()), keynum, "lower {name}");
        }
    }

    #[test]
    fn string_to_keynum_special() {
        assert_eq!(key_string_to_keynum(b""), -1); // empty
        assert_eq!(key_string_to_keynum(b"a"), b'a' as i32); // single char -> its code
        assert_eq!(key_string_to_keynum(b"Z"), b'Z' as i32);
        assert_eq!(key_string_to_keynum(b"\x00"), -1); // leading NUL
        assert_eq!(key_string_to_keynum(b"NOTAKEY"), -1); // unknown multi-char
    }

    #[test]
    fn keynum_to_string_table() {
        // table keynums round-trip to their label, EXCEPT codes the printable-ascii
        // branch claims first (SPACE=32 is not >32; SEMICOLON=59 is printable ascii)
        for &(name, keynum) in EXPECT {
            let got = key_keynum_to_string(keynum);
            if keynum > 32 && keynum < 127 {
                assert_eq!(got, KeyName::Char(keynum as u8), "printable {name}");
            } else {
                assert_eq!(got, KeyName::Label(name), "label {name}");
            }
        }
    }

    #[test]
    fn keynum_to_string_special() {
        assert_eq!(key_keynum_to_string(-1), KeyName::Label("<KEY NOT FOUND>"));
        assert_eq!(key_keynum_to_string(b'A' as i32), KeyName::Char(b'A')); // printable
        assert_eq!(key_keynum_to_string(33), KeyName::Char(33)); // '!'
        assert_eq!(key_keynum_to_string(126), KeyName::Char(126)); // '~'
        assert_eq!(key_keynum_to_string(32), KeyName::Label("SPACE")); // boundary: not printable branch
        assert_eq!(key_keynum_to_string(999), KeyName::Label("<UNKNOWN KEYNUM>"));
    }
}

/// Engine glue for keys.c: the `#[no_mangle]` FFI wrappers, keys.c's file
/// globals, and the console / message / bind editing. The string<->keynum
/// lookups delegate to the pure cores above (`crate::keys::key_string_to_keynum`
/// / `key_keynum_to_string`). Engine-gated; the C symbols stay until the
/// integrator drops keys.c from the link.
#[cfg(feature = "engine")]
#[allow(non_snake_case, non_upper_case_globals)]
pub mod engine {
    use super::{key_keynum_to_string, key_string_to_keynum, KeyName};
    use crate::ffi::{client_static_t, viddef_t};
    use core::ffi::{c_char, c_int, c_void};
    use core::ptr::{addr_of, addr_of_mut};

    const MAXCMDLINE: usize = 256;

    // src/core/keys.h key numbers
    const K_TAB: c_int = 9;
    const K_ENTER: c_int = 13;
    const K_ESCAPE: c_int = 27;
    const K_BACKSPACE: c_int = 127;
    const K_UPARROW: c_int = 128;
    const K_DOWNARROW: c_int = 129;
    const K_LEFTARROW: c_int = 130;
    const K_RIGHTARROW: c_int = 131;
    const K_SHIFT: c_int = 134;
    const K_F1: c_int = 135;
    const K_PGDN: c_int = 149;
    const K_PGUP: c_int = 150;
    const K_HOME: c_int = 151;
    const K_END: c_int = 152;
    const K_PAUSE: c_int = 255;
    const K_MWHEELUP: c_int = 239;
    const K_MWHEELDOWN: c_int = 240;

    // keydest_t {key_game, key_console, key_message, key_menu}
    const KEY_GAME: c_int = 0;
    const KEY_CONSOLE: c_int = 1;
    const KEY_MESSAGE: c_int = 2;
    const KEY_MENU: c_int = 3;

    // cactive_t: ca_dedicated=0, ca_disconnected=1, ca_connected=2
    const CA_DISCONNECTED: u32 = 1;

    // ---- keys.c file globals (same C initializers) ----
    #[no_mangle]
    pub static mut key_lines: [[u8; MAXCMDLINE]; 32] = [[0; MAXCMDLINE]; 32];
    #[no_mangle]
    pub static mut key_linepos: c_int = 0;
    #[no_mangle]
    pub static mut shift_down: c_int = 0;
    #[no_mangle]
    pub static mut key_lastpress: c_int = 0;

    #[no_mangle]
    pub static mut edit_line: c_int = 0;
    #[no_mangle]
    pub static mut history_line: c_int = 0;

    #[no_mangle]
    pub static mut key_dest: c_int = 0;

    #[no_mangle]
    pub static mut key_count: c_int = 0;

    #[no_mangle]
    pub static mut keybindings: [*mut c_char; 256] = [core::ptr::null_mut(); 256];
    #[no_mangle]
    pub static mut consolekeys: [c_int; 256] = [0; 256];
    #[no_mangle]
    pub static mut menubound: [c_int; 256] = [0; 256];
    #[no_mangle]
    pub static mut keyshift: [c_int; 256] = [0; 256];
    #[no_mangle]
    pub static mut key_repeats: [c_int; 256] = [0; 256];
    #[no_mangle]
    pub static mut keydown: [c_int; 256] = [0; 256];

    #[no_mangle]
    pub static mut chat_buffer: [u8; 32] = [0; 32];
    #[no_mangle]
    pub static mut team_message: c_int = 0;

    // Key_Message's `static int chat_bufferlen = 0;`
    static mut chat_bufferlen: c_int = 0;

    // Key_KeynumToString's `static char tinystr[2];`
    static mut tinystr: [c_char; 2] = [0; 2];

    extern "C" {
        // central client state (owned by cl_main.rs) and the C globals
        static mut cls: client_static_t;
        static mut vid: viddef_t;
        static mut con_backscroll: c_int;
        static mut con_totallines: c_int;
        static con_forcedup: u32;

        fn Cbuf_AddText(text: *const c_char);
        fn Con_Printf(fmt: *const c_char, ...);
        fn Cmd_Argc() -> c_int;
        fn Cmd_Argv(arg: c_int) -> *mut c_char;
        fn Cmd_CompleteCommand(partial: *const c_char) -> *mut c_char;
        fn Cvar_CompleteVariable(partial: *const c_char) -> *mut c_char;
        fn Cmd_AddCommand(name: *const c_char, function: Option<unsafe extern "C" fn()>);
        fn SCR_UpdateScreen();
        fn M_Keydown(key: c_int);
        fn M_ToggleMenu_f();
        fn Sys_Error(error: *const c_char, ...);
        fn Z_Free(ptr: *mut c_void);
        fn Z_Malloc(size: c_int) -> *mut c_void;
        fn Q_strcpy(dest: *mut c_char, src: *const c_char);
        fn Q_strlen(s: *const c_char) -> c_int;
        fn strcat(dest: *mut c_char, src: *const c_char) -> *mut c_char;
        fn snprintf(buf: *mut c_char, size: usize, fmt: *const c_char, ...) -> c_int;
        fn fprintf(stream: *mut c_void, fmt: *const c_char, ...) -> c_int;
    }

    // key_lines[i] as a *mut c_char (start of the 256-byte line buffer)
    #[inline]
    unsafe fn line_ptr(i: c_int) -> *mut c_char {
        addr_of_mut!(key_lines[i as usize][0]) as *mut c_char
    }

    /*
    ====================
    Key_Console — interactive line editing and console scrollback
    ====================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_Console(key: c_int) {
        if key == K_ENTER {
            Cbuf_AddText(line_ptr(edit_line).add(1)); // skip the >
            Cbuf_AddText(c"\n".as_ptr());
            Con_Printf(c"%s\n".as_ptr(), line_ptr(edit_line));
            edit_line = (edit_line + 1) & 31;
            history_line = edit_line;
            key_lines[edit_line as usize][0] = b']';
            key_linepos = 1;
            if cls.state == CA_DISCONNECTED {
                SCR_UpdateScreen(); // force an update, because the command
                                    // may take some time
            }
            return;
        }

        if key == K_TAB {
            // command completion
            let mut cmd = Cmd_CompleteCommand(line_ptr(edit_line).add(1));
            if cmd.is_null() {
                cmd = Cvar_CompleteVariable(line_ptr(edit_line).add(1));
            }
            if !cmd.is_null() {
                Q_strcpy(line_ptr(edit_line).add(1), cmd);
                key_linepos = Q_strlen(cmd) + 1;
                key_lines[edit_line as usize][key_linepos as usize] = b' ';
                key_linepos += 1;
                key_lines[edit_line as usize][key_linepos as usize] = 0;
                return;
            }
        }

        if key == K_BACKSPACE || key == K_LEFTARROW {
            if key_linepos > 1 {
                key_linepos -= 1;
            }
            return;
        }

        if key == K_UPARROW {
            loop {
                history_line = (history_line - 1) & 31;
                if history_line == edit_line || key_lines[history_line as usize][1] != 0 {
                    break;
                }
            }
            if history_line == edit_line {
                history_line = (edit_line + 1) & 31;
            }
            Q_strcpy(line_ptr(edit_line), line_ptr(history_line));
            key_linepos = Q_strlen(line_ptr(edit_line));
            return;
        }

        if key == K_DOWNARROW {
            if history_line == edit_line {
                return;
            }
            loop {
                history_line = (history_line + 1) & 31;
                if history_line == edit_line || key_lines[history_line as usize][1] != 0 {
                    break;
                }
            }
            if history_line == edit_line {
                key_lines[edit_line as usize][0] = b']';
                key_linepos = 1;
            } else {
                Q_strcpy(line_ptr(edit_line), line_ptr(history_line));
                key_linepos = Q_strlen(line_ptr(edit_line));
            }
            return;
        }

        if key == K_PGUP || key == K_MWHEELUP {
            con_backscroll += 2;
            // C: con_totallines - (vid.height>>3) - 1 evaluates in unsigned int
            let limit = (con_totallines as u32)
                .wrapping_sub(vid.height >> 3)
                .wrapping_sub(1);
            if (con_backscroll as u32) > limit {
                con_backscroll = limit as c_int;
            }
            return;
        }

        if key == K_PGDN || key == K_MWHEELDOWN {
            con_backscroll -= 2;
            if con_backscroll < 0 {
                con_backscroll = 0;
            }
            return;
        }

        if key == K_HOME {
            con_backscroll = (con_totallines as u32)
                .wrapping_sub(vid.height >> 3)
                .wrapping_sub(1) as c_int;
            return;
        }

        if key == K_END {
            con_backscroll = 0;
            return;
        }

        if key < 32 || key > 127 {
            return; // non printable
        }

        if (key_linepos as usize) < MAXCMDLINE - 1 {
            key_lines[edit_line as usize][key_linepos as usize] = key as u8;
            key_linepos += 1;
            key_lines[edit_line as usize][key_linepos as usize] = 0;
        }
    }

    //============================================================================

    #[no_mangle]
    pub unsafe extern "C" fn Key_Message(key: c_int) {
        if key == K_ENTER {
            if team_message != 0 {
                Cbuf_AddText(c"say_team \"".as_ptr());
            } else {
                Cbuf_AddText(c"say \"".as_ptr());
            }
            Cbuf_AddText(addr_of!(chat_buffer[0]) as *const c_char);
            Cbuf_AddText(c"\"\n".as_ptr());

            key_dest = KEY_GAME;
            chat_bufferlen = 0;
            chat_buffer[0] = 0;
            return;
        }

        if key == K_ESCAPE {
            key_dest = KEY_GAME;
            chat_bufferlen = 0;
            chat_buffer[0] = 0;
            return;
        }

        if key < 32 || key > 127 {
            return; // non printable
        }

        if key == K_BACKSPACE {
            if chat_bufferlen != 0 {
                chat_bufferlen -= 1;
                chat_buffer[chat_bufferlen as usize] = 0;
            }
            return;
        }

        if chat_bufferlen == 31 {
            return; // all full
        }

        chat_buffer[chat_bufferlen as usize] = key as u8;
        chat_bufferlen += 1;
        chat_buffer[chat_bufferlen as usize] = 0;
    }

    //============================================================================

    /*
    ===================
    Key_StringToKeynum

    Returns a key number to be used to index keybindings[] by looking at
    the given string. Single ascii characters return themselves, while the
    K_* names are matched up.
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_StringToKeynum(str_: *const c_char) -> c_int {
        if str_.is_null() {
            return -1;
        }
        // length up to and including the NUL, so the pure core sees the C string
        let len = Q_strlen(str_) as usize;
        let slice = core::slice::from_raw_parts(str_ as *const u8, len + 1);
        key_string_to_keynum(slice)
    }

    /*
    ===================
    Key_KeynumToString

    Returns a string (either a single ascii char, or a K_* name) for the
    given keynum.
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_KeynumToString(keynum: c_int) -> *mut c_char {
        match key_keynum_to_string(keynum) {
            KeyName::Char(c) => {
                tinystr[0] = c as c_char;
                tinystr[1] = 0;
                addr_of_mut!(tinystr[0])
            }
            KeyName::Label(s) => {
                // labels are 'static, NUL-terminated string literals in keys.c
                label_cstr(s)
            }
        }
    }

    /// Map a pure-core label to its NUL-terminated 'static C string. These are
    /// the exact literals keys.c returns (the keynames[] entries and the two
    /// sentinels), so the returned pointer is stable for the program's lifetime.
    fn label_cstr(s: &'static str) -> *mut c_char {
        macro_rules! m {
            ($($lit:literal => $c:literal,)*) => {
                match s {
                    $($lit => $c.as_ptr() as *mut c_char,)*
                    // any printable-ascii label is handled by the Char arm, so
                    // only fixed labels reach here; fall back to the not-found
                    // sentinel rather than hand back a non-NUL-terminated ptr.
                    _ => c"<UNKNOWN KEYNUM>".as_ptr() as *mut c_char,
                }
            };
        }
        m! {
            "<KEY NOT FOUND>" => c"<KEY NOT FOUND>",
            "<UNKNOWN KEYNUM>" => c"<UNKNOWN KEYNUM>",
            "TAB" => c"TAB", "ENTER" => c"ENTER", "ESCAPE" => c"ESCAPE",
            "SPACE" => c"SPACE", "BACKSPACE" => c"BACKSPACE",
            "UPARROW" => c"UPARROW", "DOWNARROW" => c"DOWNARROW",
            "LEFTARROW" => c"LEFTARROW", "RIGHTARROW" => c"RIGHTARROW",
            "ALT" => c"ALT", "CTRL" => c"CTRL", "SHIFT" => c"SHIFT",
            "F1" => c"F1", "F2" => c"F2", "F3" => c"F3", "F4" => c"F4",
            "F5" => c"F5", "F6" => c"F6", "F7" => c"F7", "F8" => c"F8",
            "F9" => c"F9", "F10" => c"F10", "F11" => c"F11", "F12" => c"F12",
            "INS" => c"INS", "DEL" => c"DEL", "PGDN" => c"PGDN", "PGUP" => c"PGUP",
            "HOME" => c"HOME", "END" => c"END",
            "MOUSE1" => c"MOUSE1", "MOUSE2" => c"MOUSE2", "MOUSE3" => c"MOUSE3",
            "JOY1" => c"JOY1", "JOY2" => c"JOY2", "JOY3" => c"JOY3", "JOY4" => c"JOY4",
            "AUX1" => c"AUX1", "AUX2" => c"AUX2", "AUX3" => c"AUX3", "AUX4" => c"AUX4",
            "AUX5" => c"AUX5", "AUX6" => c"AUX6", "AUX7" => c"AUX7", "AUX8" => c"AUX8",
            "AUX9" => c"AUX9", "AUX10" => c"AUX10", "AUX11" => c"AUX11",
            "AUX12" => c"AUX12", "AUX13" => c"AUX13", "AUX14" => c"AUX14",
            "AUX15" => c"AUX15", "AUX16" => c"AUX16", "AUX17" => c"AUX17",
            "AUX18" => c"AUX18", "AUX19" => c"AUX19", "AUX20" => c"AUX20",
            "AUX21" => c"AUX21", "AUX22" => c"AUX22", "AUX23" => c"AUX23",
            "AUX24" => c"AUX24", "AUX25" => c"AUX25", "AUX26" => c"AUX26",
            "AUX27" => c"AUX27", "AUX28" => c"AUX28", "AUX29" => c"AUX29",
            "AUX30" => c"AUX30", "AUX31" => c"AUX31", "AUX32" => c"AUX32",
            "PAUSE" => c"PAUSE",
            "MWHEELUP" => c"MWHEELUP", "MWHEELDOWN" => c"MWHEELDOWN",
            "SEMICOLON" => c"SEMICOLON",
        }
    }

    /*
    ===================
    Key_SetBinding
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_SetBinding(keynum: c_int, binding: *mut c_char) {
        // Key_StringToKeynum returns the raw signed char for single-character
        // names, so a high-bit byte (e.g. "bind \xE4 ..." from a cfg or
        // stufftext) arrives as a negative keynum. C indexed keybindings[]
        // with it (silent adjacent-static access). Don't abort: ignore
        // anything outside the table, like the existing -1 path.
        if keynum < 0 || keynum >= 256 {
            return;
        }

        // free old bindings
        if !keybindings[keynum as usize].is_null() {
            Z_Free(keybindings[keynum as usize] as *mut c_void);
            keybindings[keynum as usize] = core::ptr::null_mut();
        }

        // allocate memory for new binding
        let l = Q_strlen(binding);
        let new = Z_Malloc(l + 1) as *mut c_char;
        Q_strcpy(new, binding);
        *new.offset(l as isize) = 0;
        keybindings[keynum as usize] = new;
    }

    /*
    ===================
    Key_Unbind_f
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_Unbind_f() {
        if Cmd_Argc() != 2 {
            Con_Printf(c"unbind <key> : remove commands from a key\n".as_ptr());
            return;
        }

        let b = Key_StringToKeynum(Cmd_Argv(1));
        // see Key_Bind_f: negative keynums (high-bit single chars) indexed
        // keybindings[] out of bounds in C; reject them as invalid keys.
        if b < 0 || b >= 256 {
            Con_Printf(c"\"%s\" isn't a valid key\n".as_ptr(), Cmd_Argv(1));
            return;
        }

        Key_SetBinding(b, c"".as_ptr() as *mut c_char);
    }

    #[no_mangle]
    pub unsafe extern "C" fn Key_Unbindall_f() {
        for i in 0..256 {
            if !keybindings[i as usize].is_null() {
                Key_SetBinding(i, c"".as_ptr() as *mut c_char);
            }
        }
    }

    /*
    ===================
    Key_Bind_f
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_Bind_f() {
        let mut cmd = [0 as c_char; 1024];

        let c = Cmd_Argc();

        if c != 2 && c != 3 {
            Con_Printf(c"bind <key> [command] : attach a command to a key\n".as_ptr());
            return;
        }
        let b = Key_StringToKeynum(Cmd_Argv(1));
        // Single high-bit characters come back as negative keynums (C's raw
        // signed char); C indexed keybindings[] out of bounds with them.
        // Don't abort: treat anything outside the table as an invalid key.
        if b < 0 || b >= 256 {
            Con_Printf(c"\"%s\" isn't a valid key\n".as_ptr(), Cmd_Argv(1));
            return;
        }

        if c == 2 {
            if !keybindings[b as usize].is_null() {
                Con_Printf(c"\"%s\" = \"%s\"\n".as_ptr(), Cmd_Argv(1), keybindings[b as usize]);
            } else {
                Con_Printf(c"\"%s\" is not bound\n".as_ptr(), Cmd_Argv(1));
            }
            return;
        }

        // copy the rest of the command line
        cmd[0] = 0; // start out with a null string
        for i in 2..c {
            if i > 2 {
                strcat(cmd.as_mut_ptr(), c" ".as_ptr());
            }
            strcat(cmd.as_mut_ptr(), Cmd_Argv(i));
        }

        Key_SetBinding(b, cmd.as_mut_ptr());
    }

    /*
    ============
    Key_WriteBindings

    Writes lines containing "bind key value"
    ============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_WriteBindings(f: *mut c_void) {
        for i in 0..256 {
            if !keybindings[i as usize].is_null() && *keybindings[i as usize] != 0 {
                fprintf(
                    f,
                    c"bind \"%s\" \"%s\"\n".as_ptr(),
                    Key_KeynumToString(i),
                    keybindings[i as usize],
                );
            }
        }
    }

    /*
    ===================
    Key_Init
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_Init() {
        for i in 0..32 {
            key_lines[i][0] = b']';
            key_lines[i][1] = 0;
        }
        key_linepos = 1;

        // init ascii characters in console mode
        for i in 32..128 {
            consolekeys[i] = 1;
        }
        consolekeys[K_ENTER as usize] = 1;
        consolekeys[K_TAB as usize] = 1;
        consolekeys[K_LEFTARROW as usize] = 1;
        consolekeys[K_RIGHTARROW as usize] = 1;
        consolekeys[K_UPARROW as usize] = 1;
        consolekeys[K_DOWNARROW as usize] = 1;
        consolekeys[K_BACKSPACE as usize] = 1;
        consolekeys[K_PGUP as usize] = 1;
        consolekeys[K_PGDN as usize] = 1;
        consolekeys[K_SHIFT as usize] = 1;
        consolekeys[K_MWHEELUP as usize] = 1;
        consolekeys[K_MWHEELDOWN as usize] = 1;
        consolekeys['`' as usize] = 0;
        consolekeys['~' as usize] = 0;

        for i in 0..256 {
            keyshift[i] = i as c_int;
        }
        for i in ('a' as usize)..=('z' as usize) {
            keyshift[i] = i as c_int - 'a' as c_int + 'A' as c_int;
        }
        keyshift['1' as usize] = '!' as c_int;
        keyshift['2' as usize] = '@' as c_int;
        keyshift['3' as usize] = '#' as c_int;
        keyshift['4' as usize] = '$' as c_int;
        keyshift['5' as usize] = '%' as c_int;
        keyshift['6' as usize] = '^' as c_int;
        keyshift['7' as usize] = '&' as c_int;
        keyshift['8' as usize] = '*' as c_int;
        keyshift['9' as usize] = '(' as c_int;
        keyshift['0' as usize] = ')' as c_int;
        keyshift['-' as usize] = '_' as c_int;
        keyshift['=' as usize] = '+' as c_int;
        keyshift[',' as usize] = '<' as c_int;
        keyshift['.' as usize] = '>' as c_int;
        keyshift['/' as usize] = '?' as c_int;
        keyshift[';' as usize] = ':' as c_int;
        keyshift['\'' as usize] = '"' as c_int;
        keyshift['[' as usize] = '{' as c_int;
        keyshift[']' as usize] = '}' as c_int;
        keyshift['`' as usize] = '~' as c_int;
        keyshift['\\' as usize] = '|' as c_int;

        menubound[K_ESCAPE as usize] = 1;
        for i in 0..12 {
            menubound[(K_F1 + i) as usize] = 1;
        }

        // register our functions
        Cmd_AddCommand(c"bind".as_ptr(), Some(Key_Bind_f));
        Cmd_AddCommand(c"unbind".as_ptr(), Some(Key_Unbind_f));
        Cmd_AddCommand(c"unbindall".as_ptr(), Some(Key_Unbindall_f));
    }

    /*
    ===================
    Key_Event

    Called by the system between frames for both key up and key down events.
    Should NOT be called during an interrupt!
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_Event(mut key: c_int, down: u32) {
        let mut cmd = [0 as c_char; 1024];

        keydown[key as usize] = down as c_int;

        if down == 0 {
            key_repeats[key as usize] = 0;
        }

        key_lastpress = key;
        key_count += 1;
        if key_count <= 0 {
            return; // just catching keys for Con_NotifyBox
        }

        // update auto-repeat status
        if down != 0 {
            key_repeats[key as usize] += 1;
            if key != K_BACKSPACE && key != K_PAUSE && key_repeats[key as usize] > 1 {
                return; // ignore most autorepeats
            }

            if key >= 200 && keybindings[key as usize].is_null() {
                Con_Printf(
                    c"%s is unbound, hit F4 to set.\n".as_ptr(),
                    Key_KeynumToString(key),
                );
            }
        }

        if key == K_SHIFT {
            shift_down = down as c_int;
        }

        // handle escape specialy, so the user can never unbind it
        if key == K_ESCAPE {
            if down == 0 {
                return;
            }
            match key_dest {
                KEY_MESSAGE => Key_Message(key),
                KEY_MENU => M_Keydown(key),
                KEY_GAME | KEY_CONSOLE => M_ToggleMenu_f(),
                _ => Sys_Error(c"Bad key_dest".as_ptr()),
            }
            return;
        }

        // key up events only generate commands if the game key binding is a
        // button command (leading + sign). These will occur even in console
        // mode, to keep the character from continuing an action started before
        // a console switch. Button commands include the kenum as a parameter,
        // so multiple downs can be matched with ups.
        if down == 0 {
            let mut kb = keybindings[key as usize];
            if !kb.is_null() && *kb == b'+' as c_char {
                snprintf(
                    cmd.as_mut_ptr(),
                    cmd.len(),
                    c"-%s %i\n".as_ptr(),
                    kb.add(1),
                    key,
                );
                Cbuf_AddText(cmd.as_ptr());
            }
            if keyshift[key as usize] != key {
                kb = keybindings[keyshift[key as usize] as usize];
                if !kb.is_null() && *kb == b'+' as c_char {
                    snprintf(
                        cmd.as_mut_ptr(),
                        cmd.len(),
                        c"-%s %i\n".as_ptr(),
                        kb.add(1),
                        key,
                    );
                    Cbuf_AddText(cmd.as_ptr());
                }
            }
            return;
        }

        // during demo playback, most keys bring up the main menu
        if cls.demoplayback != 0
            && down != 0
            && consolekeys[key as usize] != 0
            && key_dest == KEY_GAME
        {
            M_ToggleMenu_f();
            return;
        }

        // if not a consolekey, send to the interpreter no matter what mode is
        if (key_dest == KEY_MENU && menubound[key as usize] != 0)
            || (key_dest == KEY_CONSOLE && consolekeys[key as usize] == 0)
            || (key_dest == KEY_GAME && (con_forcedup == 0 || consolekeys[key as usize] == 0))
        {
            let kb = keybindings[key as usize];
            if !kb.is_null() {
                if *kb == b'+' as c_char {
                    // button commands add keynum as a parm
                    snprintf(cmd.as_mut_ptr(), cmd.len(), c"%s %i\n".as_ptr(), kb, key);
                    Cbuf_AddText(cmd.as_ptr());
                } else {
                    Cbuf_AddText(kb);
                    Cbuf_AddText(c"\n".as_ptr());
                }
            }
            return;
        }

        if down == 0 {
            return; // other systems only care about key down events
        }

        if shift_down != 0 {
            key = keyshift[key as usize];
        }

        match key_dest {
            KEY_MESSAGE => Key_Message(key),
            KEY_MENU => M_Keydown(key),
            KEY_GAME | KEY_CONSOLE => Key_Console(key),
            _ => Sys_Error(c"Bad key_dest".as_ptr()),
        }
    }

    /*
    ===================
    Key_ClearStates
    ===================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Key_ClearStates() {
        for i in 0..256 {
            keydown[i] = 0;
            key_repeats[i] = 0;
        }
    }
}
