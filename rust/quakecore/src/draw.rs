//! Port of draw.c — the 2D drawing layer, the only file outside the refresh
//! that touches the vid buffer. Writes 8-bit color indices into the software
//! framebuffer (`vid.buffer` / `vid.conbuffer`), sourcing from WAD graphics
//! (conchars/disc/backtile) and the menu pic cache (`gfx/*.lmp` via
//! `Draw_CachePic`). The pixel loops are byte-faithful to the C: same pointer
//! arithmetic, same transparent-color skips, same 8-pixel unrolled inner loops.
//!
//! Engine-gated like keys.rs: the whole module is `#[cfg(feature = "engine")]`
//! `mod engine`, exporting the C symbols (`Draw_*`, `R_DrawRect*`, the file
//! globals `draw_chars`/`draw_disc`/`draw_backtile`/`menu_*`) until the
//! integrator drops draw.c from the link. r_pixbytes / d_8to16table / vid are
//! C-owned externs (matching model.rs/keys.rs).

#![cfg(feature = "engine")]
#![allow(non_snake_case, non_upper_case_globals)]

pub mod engine {
    use crate::ffi::{cache_user_t, viddef_t};
    use core::ffi::{c_char, c_int, c_void};
    use core::ptr::addr_of_mut;

    // src/core/quakedef_part0.h
    const MAX_QPATH: usize = 64;
    // src/core/d_iface.h
    const TRANSPARENT_COLOR: u8 = 0xFF;
    // VERSION is 1.09 in quakedef.h (a float literal); used by sprintf("%4.2f").
    const VERSION: f64 = 1.09;

    // draw.c: #define MAX_CACHED_PICS 128
    const MAX_CACHED_PICS: usize = 128;

    /// wad.h qpic_t — { int width, height; byte data[4] (variably sized) }.
    /// Not in the bindgen allowlist, so mirrored locally (matches wad.rs).
    #[repr(C)]
    pub struct qpic_t {
        pub width: c_int,
        pub height: c_int,
        pub data: [u8; 4],
    }

    /// vid.h vrect_t — { int x,y,width,height; struct vrect_s *pnext }.
    /// Not in the allowlist; mirrored locally (only the int fields are read).
    #[repr(C)]
    pub struct vrect_t {
        pub x: c_int,
        pub y: c_int,
        pub width: c_int,
        pub height: c_int,
        pub pnext: *mut vrect_t,
    }

    /// draw.c file-static rectdesc_t.
    #[repr(C)]
    pub struct rectdesc_t {
        pub rect: vrect_t,
        pub width: c_int,
        pub height: c_int,
        pub ptexbytes: *mut u8,
        pub rowbytes: c_int,
    }

    /// draw.c cachepic_t — { char name[MAX_QPATH]; cache_user_t cache }.
    #[repr(C)]
    pub struct cachepic_t {
        pub name: [c_char; MAX_QPATH],
        pub cache: cache_user_t,
    }

    // ---- draw.c file globals (same C initializers / zero-init) ----

    // static rectdesc_t r_rectdesc;
    #[no_mangle]
    pub static mut r_rectdesc: rectdesc_t = rectdesc_t {
        rect: vrect_t {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            pnext: core::ptr::null_mut(),
        },
        width: 0,
        height: 0,
        ptexbytes: core::ptr::null_mut(),
        rowbytes: 0,
    };

    #[no_mangle]
    pub static mut draw_chars: *mut u8 = core::ptr::null_mut(); // 8*8 graphic characters
    #[no_mangle]
    pub static mut draw_disc: *mut qpic_t = core::ptr::null_mut();
    #[no_mangle]
    pub static mut draw_backtile: *mut qpic_t = core::ptr::null_mut();

    #[no_mangle]
    pub static mut menu_cachepics: [cachepic_t; MAX_CACHED_PICS] = {
        const EMPTY: cachepic_t = cachepic_t {
            name: [0; MAX_QPATH],
            cache: cache_user_t {
                data: core::ptr::null_mut(),
            },
        };
        [EMPTY; MAX_CACHED_PICS]
    };
    #[no_mangle]
    pub static mut menu_numcachepics: c_int = 0;

    extern "C" {
        // global video state + the driver-set pixel format / palette table
        static mut vid: viddef_t;
        static r_pixbytes: c_int;
        static d_8to16table: [u16; 256];

        // wad.c (now wad.rs): returns the lump payload; SwapPic is a no-op on LE.
        fn W_GetLumpName(name: *const c_char) -> *mut c_void;
        fn SwapPic(pic: *mut qpic_t);

        // qcommon (qcommon_fs.rs) + zone/host
        fn COM_LoadCacheFile(path: *const c_char, cu: *mut c_void);
        fn Sys_Error(error: *const c_char, ...);

        // libc
        fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
        fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
        fn strlen(s: *const c_char) -> usize;
        fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void;
        fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> c_int;
    }

    //=========================================================================
    /* Support Routines */

    /*
    =============
    Draw_PicFromWad
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_PicFromWad(name: *const c_char) -> *mut qpic_t {
        W_GetLumpName(name) as *mut qpic_t
    }

    /*
    ================
    Draw_CachePic
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_CachePic(path: *const c_char) -> *mut qpic_t {
        // for (pic=menu_cachepics, i=0 ; i<menu_numcachepics ; pic++, i++)
        let base = addr_of_mut!(menu_cachepics[0]);
        let mut i: c_int = 0;
        let mut pic: *mut cachepic_t = base;
        while i < menu_numcachepics {
            if strcmp(path, addr_of_mut!((*pic).name[0]) as *const c_char) == 0 {
                break;
            }
            pic = pic.add(1);
            i += 1;
        }

        if i == menu_numcachepics {
            if menu_numcachepics == MAX_CACHED_PICS as c_int {
                Sys_Error(c"menu_numcachepics == MAX_CACHED_PICS".as_ptr());
            }
            menu_numcachepics += 1;
            strcpy(addr_of_mut!((*pic).name[0]) as *mut c_char, path);
        }

        let mut dat = (*pic).cache.data as *mut qpic_t;

        if !dat.is_null() {
            return dat;
        }

        //
        // load the pic from disk
        //
        COM_LoadCacheFile(path, addr_of_mut!((*pic).cache) as *mut c_void);

        dat = (*pic).cache.data as *mut qpic_t;
        if dat.is_null() {
            Sys_Error(c"Draw_CachePic: failed to load %s".as_ptr(), path);
        }

        SwapPic(dat);

        dat
    }

    /*
    ===============
    Draw_Init
    ===============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_Init() {
        draw_chars = W_GetLumpName(c"conchars".as_ptr()) as *mut u8;
        draw_disc = W_GetLumpName(c"disc".as_ptr()) as *mut qpic_t;
        SwapPic(draw_disc);
        draw_backtile = W_GetLumpName(c"backtile".as_ptr()) as *mut qpic_t;
        SwapPic(draw_backtile);

        r_rectdesc.width = (*draw_backtile).width;
        r_rectdesc.height = (*draw_backtile).height;
        r_rectdesc.ptexbytes = addr_of_mut!((*draw_backtile).data[0]);
        r_rectdesc.rowbytes = (*draw_backtile).width;
    }

    /*
    ================
    Draw_Character

    Draws one 8*8 graphics character with 0 being transparent.
    It can be clipped to the top of the screen to allow the console to be
    smoothly scrolled off.
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_Character(x: c_int, mut y: c_int, mut num: c_int) {
        num &= 255;

        if y <= -8 {
            return; // totally off screen
        }

        let row = num >> 4;
        let col = num & 15;
        let mut source = draw_chars.offset(((row << 10) + (col << 3)) as isize);

        let mut drawline: c_int;
        if y < 0 {
            // clipped
            drawline = 8 + y;
            source = source.offset((-(128 * y)) as isize);
            y = 0;
        } else {
            drawline = 8;
        }

        if r_pixbytes == 1 {
            let mut dest = vid
                .conbuffer
                .offset((y as u32 * vid.conrowbytes as u32) as isize + x as isize);

            while {
                let go = drawline != 0;
                drawline -= 1;
                go
            } {
                if *source.add(0) != 0 {
                    *dest.add(0) = *source.add(0);
                }
                if *source.add(1) != 0 {
                    *dest.add(1) = *source.add(1);
                }
                if *source.add(2) != 0 {
                    *dest.add(2) = *source.add(2);
                }
                if *source.add(3) != 0 {
                    *dest.add(3) = *source.add(3);
                }
                if *source.add(4) != 0 {
                    *dest.add(4) = *source.add(4);
                }
                if *source.add(5) != 0 {
                    *dest.add(5) = *source.add(5);
                }
                if *source.add(6) != 0 {
                    *dest.add(6) = *source.add(6);
                }
                if *source.add(7) != 0 {
                    *dest.add(7) = *source.add(7);
                }
                source = source.add(128);
                dest = dest.offset(vid.conrowbytes as isize);
            }
        } else {
            // FIXME: pre-expand to native format?
            let mut pusdest = (vid.conbuffer as *mut u8)
                .offset((y as u32 * vid.conrowbytes as u32) as isize + ((x << 1) as isize))
                as *mut u16;

            while {
                let go = drawline != 0;
                drawline -= 1;
                go
            } {
                if *source.add(0) != 0 {
                    *pusdest.add(0) = d_8to16table[*source.add(0) as usize];
                }
                if *source.add(1) != 0 {
                    *pusdest.add(1) = d_8to16table[*source.add(1) as usize];
                }
                if *source.add(2) != 0 {
                    *pusdest.add(2) = d_8to16table[*source.add(2) as usize];
                }
                if *source.add(3) != 0 {
                    *pusdest.add(3) = d_8to16table[*source.add(3) as usize];
                }
                if *source.add(4) != 0 {
                    *pusdest.add(4) = d_8to16table[*source.add(4) as usize];
                }
                if *source.add(5) != 0 {
                    *pusdest.add(5) = d_8to16table[*source.add(5) as usize];
                }
                if *source.add(6) != 0 {
                    *pusdest.add(6) = d_8to16table[*source.add(6) as usize];
                }
                if *source.add(7) != 0 {
                    *pusdest.add(7) = d_8to16table[*source.add(7) as usize];
                }

                source = source.add(128);
                pusdest = pusdest.offset((vid.conrowbytes >> 1) as isize);
            }
        }
    }

    /*
    ================
    Draw_String
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_String(mut x: c_int, y: c_int, mut str_: *const c_char) {
        while *str_ != 0 {
            Draw_Character(x, y, *str_ as c_int);
            str_ = str_.add(1);
            x += 8;
        }
    }

    /*
    ================
    Draw_DebugChar

    Draws a single character directly to the upper right corner of the screen.
    This is for debugging lockups by drawing different chars in different parts
    of the code.
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_DebugChar(num: c_char) {
        if vid.direct.is_null() {
            return; // don't have direct FB access, so no debugchars...
        }

        let mut drawline: c_int = 8;

        // C: `char num` is signed on the target; row/col use the signed value.
        let row = (num as c_int) >> 4;
        let col = (num as c_int) & 15;
        let mut source = draw_chars.offset(((row << 10) + (col << 3)) as isize);

        let mut dest = vid.direct.offset(312);

        while {
            let go = drawline != 0;
            drawline -= 1;
            go
        } {
            *dest.add(0) = *source.add(0);
            *dest.add(1) = *source.add(1);
            *dest.add(2) = *source.add(2);
            *dest.add(3) = *source.add(3);
            *dest.add(4) = *source.add(4);
            *dest.add(5) = *source.add(5);
            *dest.add(6) = *source.add(6);
            *dest.add(7) = *source.add(7);
            source = source.add(128);
            dest = dest.offset(320);
        }
    }

    /*
    =============
    Draw_Pic
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_Pic(x: c_int, y: c_int, pic: *mut qpic_t) {
        if (x < 0)
            || (x + (*pic).width > vid.width as c_int)
            || (y < 0)
            || (y + (*pic).height > vid.height as c_int)
        {
            Sys_Error(
                c"Draw_Pic: bad coordinates (%d, %d) for %dx%d".as_ptr(),
                x,
                y,
                (*pic).width,
                (*pic).height,
            );
        }

        let mut source = addr_of_mut!((*pic).data[0]);

        if r_pixbytes == 1 {
            let mut dest = vid
                .buffer
                .offset((y as u32 * vid.rowbytes) as isize + x as isize);

            for _ in 0..(*pic).height {
                memcpy(
                    dest as *mut c_void,
                    source as *const c_void,
                    (*pic).width as usize,
                );
                dest = dest.offset(vid.rowbytes as isize);
                source = source.offset((*pic).width as isize);
            }
        } else {
            // FIXME: pretranslate at load time?
            let mut pusdest = (vid.buffer as *mut u16)
                .offset((y as u32 * (vid.rowbytes >> 1)) as isize + x as isize);

            for _ in 0..(*pic).height {
                for u in 0..(*pic).width {
                    *pusdest.offset(u as isize) = d_8to16table[*source.offset(u as isize) as usize];
                }

                pusdest = pusdest.offset((vid.rowbytes >> 1) as isize);
                source = source.offset((*pic).width as isize);
            }
        }
    }

    /*
    =============
    Draw_TransPic
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_TransPic(x: c_int, y: c_int, pic: *mut qpic_t) {
        if x < 0
            || (x + (*pic).width) as u32 > vid.width
            || y < 0
            || (y + (*pic).height) as u32 > vid.height
        {
            Sys_Error(c"Draw_TransPic: bad coordinates".as_ptr());
        }

        let mut source = addr_of_mut!((*pic).data[0]);

        if r_pixbytes == 1 {
            let mut dest = vid
                .buffer
                .offset((y as u32 * vid.rowbytes) as isize + x as isize);

            if (*pic).width & 7 != 0 {
                // general
                for _ in 0..(*pic).height {
                    for u in 0..(*pic).width {
                        let tbyte = *source.offset(u as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset(u as isize) = tbyte;
                        }
                    }

                    dest = dest.offset(vid.rowbytes as isize);
                    source = source.offset((*pic).width as isize);
                }
            } else {
                // unwound
                for _ in 0..(*pic).height {
                    let mut u = 0;
                    while u < (*pic).width {
                        let mut tbyte = *source.offset(u as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset(u as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 1) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 1) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 2) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 2) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 3) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 3) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 4) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 4) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 5) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 5) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 6) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 6) as isize) = tbyte;
                        }
                        tbyte = *source.offset((u + 7) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 7) as isize) = tbyte;
                        }
                        u += 8;
                    }
                    dest = dest.offset(vid.rowbytes as isize);
                    source = source.offset((*pic).width as isize);
                }
            }
        } else {
            // FIXME: pretranslate at load time?
            let mut pusdest = (vid.buffer as *mut u16)
                .offset((y as u32 * (vid.rowbytes >> 1)) as isize + x as isize);

            for _ in 0..(*pic).height {
                for u in 0..(*pic).width {
                    let tbyte = *source.offset(u as isize);

                    if tbyte != TRANSPARENT_COLOR {
                        *pusdest.offset(u as isize) = d_8to16table[tbyte as usize];
                    }
                }

                pusdest = pusdest.offset((vid.rowbytes >> 1) as isize);
                source = source.offset((*pic).width as isize);
            }
        }
    }

    /*
    =============
    Draw_TransPicTranslate
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_TransPicTranslate(
        x: c_int,
        y: c_int,
        pic: *mut qpic_t,
        translation: *const u8,
    ) {
        if x < 0
            || (x + (*pic).width) as u32 > vid.width
            || y < 0
            || (y + (*pic).height) as u32 > vid.height
        {
            Sys_Error(c"Draw_TransPic: bad coordinates".as_ptr());
        }

        let mut source = addr_of_mut!((*pic).data[0]);

        if r_pixbytes == 1 {
            let mut dest = vid
                .buffer
                .offset((y as u32 * vid.rowbytes) as isize + x as isize);

            if (*pic).width & 7 != 0 {
                // general
                for _ in 0..(*pic).height {
                    for u in 0..(*pic).width {
                        let tbyte = *source.offset(u as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset(u as isize) = *translation.offset(tbyte as isize);
                        }
                    }

                    dest = dest.offset(vid.rowbytes as isize);
                    source = source.offset((*pic).width as isize);
                }
            } else {
                // unwound
                for _ in 0..(*pic).height {
                    let mut u = 0;
                    while u < (*pic).width {
                        let mut tbyte = *source.offset(u as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset(u as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 1) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 1) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 2) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 2) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 3) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 3) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 4) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 4) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 5) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 5) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 6) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 6) as isize) = *translation.offset(tbyte as isize);
                        }
                        tbyte = *source.offset((u + 7) as isize);
                        if tbyte != TRANSPARENT_COLOR {
                            *dest.offset((u + 7) as isize) = *translation.offset(tbyte as isize);
                        }
                        u += 8;
                    }
                    dest = dest.offset(vid.rowbytes as isize);
                    source = source.offset((*pic).width as isize);
                }
            }
        } else {
            // FIXME: pretranslate at load time?
            let mut pusdest = (vid.buffer as *mut u16)
                .offset((y as u32 * (vid.rowbytes >> 1)) as isize + x as isize);

            for _ in 0..(*pic).height {
                for u in 0..(*pic).width {
                    let tbyte = *source.offset(u as isize);

                    if tbyte != TRANSPARENT_COLOR {
                        *pusdest.offset(u as isize) = d_8to16table[tbyte as usize];
                    }
                }

                pusdest = pusdest.offset((vid.rowbytes >> 1) as isize);
                source = source.offset((*pic).width as isize);
            }
        }
    }

    /*
    Draw_CharToConback
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_CharToConback(num: c_int, mut dest: *mut u8) {
        if draw_chars.is_null() {
            return;
        }

        let row = num >> 4;
        let col = num & 15;
        let mut source = draw_chars.offset(((row << 10) + (col << 3)) as isize);

        let mut drawline: c_int = 8;

        while {
            let go = drawline != 0;
            drawline -= 1;
            go
        } {
            for x in 0..8 {
                if *source.add(x) != 0 {
                    *dest.add(x) = 0x60 + *source.add(x);
                }
            }
            source = source.add(128);
            dest = dest.offset(320);
        }
    }

    /*
    ================
    Draw_ConsoleBackground

    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_ConsoleBackground(lines: c_int) {
        let mut ver = [0 as c_char; 100];

        let conback = Draw_CachePic(c"gfx/conback.lmp".as_ptr());
        if conback.is_null() {
            return;
        }

        // hack the version number directly into the pic
        let mut dest = addr_of_mut!((*conback).data[0]).offset(320 - 43 + 320 * 186);
        sprintf(ver.as_mut_ptr(), c"%4.2f (Metal)".as_ptr(), VERSION);

        let verlen = strlen(ver.as_ptr()) as c_int;
        for x in 0..verlen {
            Draw_CharToConback(
                ver[x as usize] as c_int,
                dest.offset((x << 3) as isize),
            );
        }

        // draw the pic
        if r_pixbytes == 1 {
            dest = vid.conbuffer;

            for y in 0..lines {
                // C: vid.conheight is unsigned, so (conheight - lines + y)*200 /
                // conheight runs in unsigned, then stores into int v.
                let v = (vid.conheight.wrapping_sub(lines as u32).wrapping_add(y as u32)
                    * 200
                    / vid.conheight) as c_int;
                let src = addr_of_mut!((*conback).data[0]).offset((v * 320) as isize);
                if vid.conwidth == 320 {
                    memcpy(
                        dest as *mut c_void,
                        src as *const c_void,
                        vid.conwidth as usize,
                    );
                } else {
                    let mut f: c_int = 0;
                    // C: int-constant 320*0x10000 converted to unsigned for the
                    // divide by vid.conwidth (unsigned), then stored into int.
                    let fstep: c_int = (320u32 * 0x10000 / vid.conwidth) as c_int;
                    let mut x = 0;
                    while x < vid.conwidth as c_int {
                        *dest.offset(x as isize) = *src.offset((f >> 16) as isize);
                        f += fstep;
                        *dest.offset((x + 1) as isize) = *src.offset((f >> 16) as isize);
                        f += fstep;
                        *dest.offset((x + 2) as isize) = *src.offset((f >> 16) as isize);
                        f += fstep;
                        *dest.offset((x + 3) as isize) = *src.offset((f >> 16) as isize);
                        f += fstep;
                        x += 4;
                    }
                }
                dest = dest.offset(vid.conrowbytes as isize);
            }
        } else {
            let mut pusdest = vid.conbuffer as *mut u16;

            for y in 0..lines {
                // FIXME: pre-expand to native format?
                // FIXME: does the endian switching go away in production?
                let v = (vid.conheight.wrapping_sub(lines as u32).wrapping_add(y as u32)
                    * 200
                    / vid.conheight) as c_int;
                let src = addr_of_mut!((*conback).data[0]).offset((v * 320) as isize);
                let mut f: c_int = 0;
                let fstep: c_int = (320u32 * 0x10000 / vid.conwidth) as c_int;
                let mut x = 0;
                while x < vid.conwidth as c_int {
                    *pusdest.offset(x as isize) =
                        d_8to16table[*src.offset((f >> 16) as isize) as usize];
                    f += fstep;
                    *pusdest.offset((x + 1) as isize) =
                        d_8to16table[*src.offset((f >> 16) as isize) as usize];
                    f += fstep;
                    *pusdest.offset((x + 2) as isize) =
                        d_8to16table[*src.offset((f >> 16) as isize) as usize];
                    f += fstep;
                    *pusdest.offset((x + 3) as isize) =
                        d_8to16table[*src.offset((f >> 16) as isize) as usize];
                    f += fstep;
                    x += 4;
                }
                pusdest = pusdest.offset((vid.conrowbytes >> 1) as isize);
            }
        }
    }

    /*
    ==============
    R_DrawRect8
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn R_DrawRect8(
        prect: *mut vrect_t,
        rowbytes: c_int,
        mut psrc: *mut u8,
        transparent: c_int,
    ) {
        let mut pdest = vid
            .buffer
            .offset(((*prect).y as u32 * vid.rowbytes) as isize + (*prect).x as isize);

        let srcdelta = rowbytes - (*prect).width;
        let destdelta = vid.rowbytes as c_int - (*prect).width;

        if transparent != 0 {
            for _ in 0..(*prect).height {
                for _ in 0..(*prect).width {
                    let t = *psrc;
                    if t != TRANSPARENT_COLOR {
                        *pdest = t;
                    }

                    psrc = psrc.add(1);
                    pdest = pdest.add(1);
                }

                psrc = psrc.offset(srcdelta as isize);
                pdest = pdest.offset(destdelta as isize);
            }
        } else {
            for _ in 0..(*prect).height {
                memcpy(
                    pdest as *mut c_void,
                    psrc as *const c_void,
                    (*prect).width as usize,
                );
                psrc = psrc.offset(rowbytes as isize);
                pdest = pdest.offset(vid.rowbytes as isize);
            }
        }
    }

    /*
    ==============
    R_DrawRect16
    ==============
    */
    #[no_mangle]
    pub unsafe extern "C" fn R_DrawRect16(
        prect: *mut vrect_t,
        rowbytes: c_int,
        mut psrc: *mut u8,
        transparent: c_int,
    ) {
        // FIXME: would it be better to pre-expand native-format versions?

        let mut pdest = (vid.buffer as *mut u16)
            .offset(((*prect).y as u32 * (vid.rowbytes >> 1)) as isize + (*prect).x as isize);

        let srcdelta = rowbytes - (*prect).width;
        let destdelta = (vid.rowbytes >> 1) as c_int - (*prect).width;

        if transparent != 0 {
            for _ in 0..(*prect).height {
                for _ in 0..(*prect).width {
                    let t = *psrc;
                    if t != TRANSPARENT_COLOR {
                        *pdest = d_8to16table[t as usize];
                    }

                    psrc = psrc.add(1);
                    pdest = pdest.add(1);
                }

                psrc = psrc.offset(srcdelta as isize);
                pdest = pdest.offset(destdelta as isize);
            }
        } else {
            for _ in 0..(*prect).height {
                for _ in 0..(*prect).width {
                    *pdest = d_8to16table[*psrc as usize];
                    psrc = psrc.add(1);
                    pdest = pdest.add(1);
                }

                psrc = psrc.offset(srcdelta as isize);
                pdest = pdest.offset(destdelta as isize);
            }
        }
    }

    /*
    =============
    Draw_TileClear

    This repeats a 64*64 tile graphic to fill the screen around a sized down
    refresh window.
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_TileClear(x: c_int, y: c_int, w: c_int, h: c_int) {
        if r_pixbytes == 1 {
            for v in 0..h {
                let dest = vid
                    .buffer
                    .offset(((y + v) as u32 * vid.rowbytes) as isize + x as isize);
                for u in 0..w {
                    *dest.offset(u as isize) = *addr_of_mut!((*draw_backtile).data[0])
                        .offset((((y + v) & 63) * 64 + ((x + u) & 63)) as isize);
                }
            }
        } else if r_pixbytes == 2 {
            for v in 0..h {
                let pusdest = (vid.buffer as *mut u16)
                    .offset(((y + v) as u32 * (vid.rowbytes >> 1)) as isize + x as isize);
                for u in 0..w {
                    *pusdest.offset(u as isize) = d_8to16table[*addr_of_mut!(
                        (*draw_backtile).data[0]
                    )
                    .offset((((y + v) & 63) * 64 + ((x + u) & 63)) as isize)
                        as usize];
                }
            }
        }
    }

    /*
    =============
    Draw_Fill

    Fills a box of pixels with a single color
    =============
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_Fill(x: c_int, y: c_int, w: c_int, h: c_int, c: c_int) {
        if r_pixbytes == 1 {
            let mut dest = vid
                .buffer
                .offset((y as u32 * vid.rowbytes) as isize + x as isize);
            for _ in 0..h {
                for u in 0..w {
                    *dest.offset(u as isize) = c as u8;
                }
                dest = dest.offset(vid.rowbytes as isize);
            }
        } else {
            let uc = d_8to16table[c as usize];

            let mut pusdest = (vid.buffer as *mut u16)
                .offset((y as u32 * (vid.rowbytes >> 1)) as isize + x as isize);
            for _ in 0..h {
                for u in 0..w {
                    *pusdest.offset(u as isize) = uc;
                }
                pusdest = pusdest.offset((vid.rowbytes >> 1) as isize);
            }
        }
    }

    //=========================================================================

    /*
    ================
    Draw_FadeScreen

    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_FadeScreen() {
        // C: `for (y=0; y<vid.height; ...)` compares signed y against unsigned
        // vid.height — the comparison runs in unsigned, so iterate over the
        // unsigned range and use the value as the int y/x the body expects.
        let mut y: u32 = 0;
        while y < vid.height {
            let pbuf = vid.buffer.offset((vid.rowbytes * y) as isize);
            let t = (y & 1) << 1;

            let mut x: u32 = 0;
            while x < vid.width {
                if (x & 3) != t {
                    *pbuf.offset(x as isize) = 0;
                }
                x += 1;
            }
            y += 1;
        }
    }

    //=========================================================================

    /*
    ================
    Draw_BeginDisc

    Draws the little blue disc in the corner of the screen.
    Call before beginning any disc IO.
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_BeginDisc() {}

    /*
    ================
    Draw_EndDisc

    Erases the disc icon.
    Call after completing any disc IO
    ================
    */
    #[no_mangle]
    pub unsafe extern "C" fn Draw_EndDisc() {}
}
