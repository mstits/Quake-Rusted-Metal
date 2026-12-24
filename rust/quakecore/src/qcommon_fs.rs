//! Port of qcommon.c's file-I/O orchestration — the filesystem: the search-path
//! list, pak/dir file lookup, and load/write/copy. Engine-only. There is no
//! untrusted-input surface here (every parser is hardened in qcommon_pure /
//! qcommon.rs); this is the I/O glue over C stdio (`FILE*`, `fopen`) + the
//! `Sys_File*` platform layer + the search-path globals. Retires qcommon.c.
#![cfg(feature = "engine")]

use core::ffi::{c_char, c_int, c_long, c_short, c_void};
use core::ptr::{addr_of, addr_of_mut, null_mut};

const MAX_OSPATH: usize = 1024;
const MAX_QPATH: usize = 64;

#[repr(C)]
pub struct PackFile {
    name: [u8; MAX_QPATH],
    filepos: i32,
    filelen: i32,
}
#[repr(C)]
pub struct Pack {
    filename: [u8; MAX_OSPATH],
    handle: i32,
    numfiles: i32,
    files: *mut PackFile,
}
#[repr(C)]
pub struct SearchPath {
    filename: [u8; MAX_OSPATH],
    pack: *mut Pack,
    next: *mut SearchPath,
}

extern "C" {

    fn Sys_FileOpenRead(path: *const c_char, handle: *mut c_int) -> c_int;
    fn Sys_FileOpenWrite(path: *const c_char) -> c_int;
    fn Sys_FileRead(handle: c_int, dest: *mut c_void, count: c_int) -> c_int;
    fn Sys_FileWrite(handle: c_int, data: *const c_void, count: c_int) -> c_int;
    fn Sys_FileClose(handle: c_int);
    fn Sys_mkdir(path: *const c_char);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Sys_Printf(fmt: *const c_char, ...);
    fn snprintf(buf: *mut c_char, size: usize, fmt: *const c_char, ...) -> c_int;
}

#[no_mangle]
pub unsafe extern "C" fn COM_Path_f() {
    Con_Printf(c"Current search path:\n".as_ptr());
    let mut s = com_searchpaths;
    while !s.is_null() {
        if !(*s).pack.is_null() {
            Con_Printf(c"%s (%i files)\n".as_ptr(), (*(*s).pack).filename.as_ptr(), (*(*s).pack).numfiles);
        } else {
            Con_Printf(c"%s\n".as_ptr(), (*s).filename.as_ptr());
        }
        s = (*s).next;
    }
}

#[no_mangle]
pub unsafe extern "C" fn COM_WriteFile(filename: *const c_char, data: *mut c_void, len: c_int) {
    let mut name = [0u8; MAX_OSPATH];
    let np = name.as_mut_ptr() as *mut c_char;
    // C: sprintf(name, "%s/%s", com_gamedir, filename) — snprintf is the same for
    // the in-bounds engine paths used here, and can't overflow on a long name.
    snprintf(np, MAX_OSPATH, c"%s/%s".as_ptr(), addr_of!(com_gamedir) as *const c_char, filename);

    let handle = Sys_FileOpenWrite(np);
    if handle == -1 {
        Sys_Printf(c"COM_WriteFile: failed on %s\n".as_ptr(), np);
        return;
    }
    Sys_Printf(c"COM_WriteFile: %s\n".as_ptr(), np);
    Sys_FileWrite(handle, data, len);
    Sys_FileClose(handle);
}

#[no_mangle]
pub unsafe extern "C" fn COM_CreatePath(path: *mut c_char) {
    let mut ofs = path.add(1);
    while *ofs != 0 {
        if *ofs == b'/' as c_char {
            *ofs = 0; // temporarily terminate so Sys_mkdir sees the prefix
            Sys_mkdir(path);
            *ofs = b'/' as c_char;
        }
        ofs = ofs.add(1);
    }
}

#[no_mangle]
pub unsafe extern "C" fn COM_CopyFile(netpath: *const c_char, cachepath: *mut c_char) {
    let mut in_handle: c_int = 0;
    let mut remaining = Sys_FileOpenRead(netpath, &mut in_handle);
    COM_CreatePath(cachepath); // create directories up to the cache file
    let out_handle = Sys_FileOpenWrite(cachepath);

    let mut buf = [0u8; 4096];
    while remaining != 0 {
        let count = if (remaining as usize) < buf.len() { remaining } else { buf.len() as c_int };
        Sys_FileRead(in_handle, buf.as_mut_ptr() as *mut c_void, count);
        Sys_FileWrite(out_handle, buf.as_mut_ptr() as *mut c_void, count);
        remaining -= count;
    }

    Sys_FileClose(in_handle);
    Sys_FileClose(out_handle);
}

// =========================================================================
// Batch 2 — the asset-load core: COM_FindFile + Open/FOpen/Close.
// =========================================================================
const SEEK_SET: c_int = 0;

extern "C" {
    fn Sys_FileSeek(handle: c_int, position: c_int);
    fn Sys_FileTime(path: *const c_char) -> c_int;
    fn Sys_Error(fmt: *const c_char, ...);
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void; // FILE*
    fn fseek(file: *mut c_void, offset: c_long, whence: c_int) -> c_int;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn strchr(s: *const c_char, c: c_int) -> *mut c_char;
    fn strcpy(d: *mut c_char, s: *const c_char) -> *mut c_char;
}

/// `COM_FindFile` — find a file in the search path; set com_filesize and one of
/// handle/file. Ported line-by-line; sets the same Sys_Printf trace the C did.
#[no_mangle]
pub unsafe extern "C" fn COM_FindFile(filename: *const c_char, handle: *mut c_int, file: *mut *mut c_void) -> c_int {
    if !file.is_null() && !handle.is_null() {
        Sys_Error(c"COM_FindFile: both handle and file set".as_ptr());
    }
    if file.is_null() && handle.is_null() {
        Sys_Error(c"COM_FindFile: neither handle or file set".as_ptr());
    }

    let mut search = *addr_of!(com_searchpaths);
    if *addr_of!(proghack) != 0 && strcmp(filename, c"progs.dat".as_ptr()) == 0 {
        search = (*search).next; // gross hack: quake1 progs with quake2 maps
    }

    while !search.is_null() {
        if !(*search).pack.is_null() {
            let pak = (*search).pack;
            let mut i = 0;
            while i < (*pak).numfiles {
                let pf = (*pak).files.offset(i as isize);
                if strcmp((*pf).name.as_ptr() as *const c_char, filename) == 0 {
                    Sys_Printf(c"PackFile: %s : %s\n".as_ptr(), (*pak).filename.as_ptr(), filename);
                    if !handle.is_null() {
                        *handle = (*pak).handle;
                        Sys_FileSeek((*pak).handle, (*pf).filepos);
                    } else {
                        *file = fopen((*pak).filename.as_ptr() as *const c_char, c"rb".as_ptr());
                        if !(*file).is_null() {
                            fseek(*file, (*pf).filepos as c_long, SEEK_SET);
                        }
                    }
                    let fs = (*pf).filelen;
                    *addr_of_mut!(com_filesize) = fs;
                    return fs;
                }
                i += 1;
            }
        } else {
            if static_registered == 0
                && (!strchr(filename, b'/' as c_int).is_null() || !strchr(filename, b'\\' as c_int).is_null())
            {
                search = (*search).next; // unregistered: never go beyond base
                continue;
            }

            let mut netpath = [0u8; MAX_OSPATH];
            let np = netpath.as_mut_ptr() as *mut c_char;
            snprintf(np, MAX_OSPATH, c"%s/%s".as_ptr(), (*search).filename.as_ptr(), filename);

            let findtime = Sys_FileTime(np);
            if findtime == -1 {
                search = (*search).next;
                continue;
            }

            let mut cachepath = [0u8; MAX_OSPATH];
            let cp = cachepath.as_mut_ptr() as *mut c_char;
            if (*addr_of!(com_cachedir))[0] == 0 {
                strcpy(cp, np);
            } else {
                snprintf(cp, MAX_OSPATH, c"%s%s".as_ptr(), addr_of!(com_cachedir) as *const c_char, np);
                let cachetime = Sys_FileTime(cp);
                if cachetime < findtime {
                    COM_CopyFile(np, cp);
                }
                strcpy(np, cp);
            }

            Sys_Printf(c"FindFile: %s\n".as_ptr(), np);
            let mut i: c_int = 0;
            let fs = Sys_FileOpenRead(np, &mut i);
            *addr_of_mut!(com_filesize) = fs;
            if !handle.is_null() {
                *handle = i;
            } else {
                Sys_FileClose(i);
                *file = fopen(np, c"rb".as_ptr());
            }
            return fs;
        }
        search = (*search).next;
    }

    Sys_Printf(c"FindFile: can't find %s\n".as_ptr(), filename);
    if !handle.is_null() {
        *handle = -1;
    } else {
        *file = null_mut();
    }
    *addr_of_mut!(com_filesize) = -1;
    -1
}

#[no_mangle]
pub unsafe extern "C" fn COM_OpenFile(filename: *const c_char, handle: *mut c_int) -> c_int {
    COM_FindFile(filename, handle, null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn COM_FOpenFile(filename: *const c_char, file: *mut *mut c_void) -> c_int {
    COM_FindFile(filename, null_mut(), file)
}

#[no_mangle]
pub unsafe extern "C" fn COM_CloseFile(h: c_int) {
    let mut s = *addr_of!(com_searchpaths);
    while !s.is_null() {
        if !(*s).pack.is_null() && (*(*s).pack).handle == h {
            return; // pak file handle — don't really close it
        }
        s = (*s).next;
    }
    Sys_FileClose(h);
}

// =========================================================================
// Batch 3 — the loaders: COM_LoadFile (+ Hunk/Temp/Cache/Stack variants).
// loadcache/loadbuf/loadsize are private to these (only set by the Cache/Stack
// entry points, only read by COM_LoadFile), so Rust owns them outright.
// =========================================================================
static mut LOADCACHE: *mut c_void = null_mut();
static mut LOADBUF: *mut u8 = null_mut();
static mut LOADSIZE: c_int = 0;

extern "C" {
    fn Hunk_AllocName(size: c_int, name: *const c_char) -> *mut c_void;
    fn Hunk_TempAlloc(size: c_int) -> *mut c_void;
    fn Z_Malloc(size: c_int) -> *mut c_void;
    fn Cache_Alloc(cu: *mut crate::ffi::cache_user_t, size: c_int, name: *const c_char) -> *mut c_void;
    fn Draw_BeginDisc();
    fn Draw_EndDisc();
}

/// `COM_LoadFile` — open via the search path, allocate per `usehunk`, read in,
/// NUL-terminate. usehunk: 1=hunk(named) 2=temp 0=zone 3=cache 4=stack-or-temp.
#[no_mangle]
pub unsafe extern "C" fn COM_LoadFile(path: *const c_char, usehunk: c_int) -> *mut u8 {
    let mut h: c_int = 0;
    let len = COM_OpenFile(path, &mut h);
    if h == -1 {
        return null_mut();
    }

    let mut base = [0u8; 32];
    crate::qcommon::COM_FileBase(path, base.as_mut_ptr() as *mut c_char);
    let basep = base.as_ptr() as *const c_char;

    let buf: *mut u8 = if usehunk == 1 {
        Hunk_AllocName(len + 1, basep) as *mut u8
    } else if usehunk == 2 {
        Hunk_TempAlloc(len + 1) as *mut u8
    } else if usehunk == 0 {
        Z_Malloc(len + 1) as *mut u8
    } else if usehunk == 3 {
        Cache_Alloc((*addr_of!(LOADCACHE)).cast(), len + 1, basep) as *mut u8
    } else if usehunk == 4 {
        if len + 1 > *addr_of!(LOADSIZE) {
            Hunk_TempAlloc(len + 1) as *mut u8
        } else {
            *addr_of!(LOADBUF)
        }
    } else {
        Sys_Error(c"COM_LoadFile: bad usehunk".as_ptr());
        null_mut()
    };

    if buf.is_null() {
        Sys_Error(c"COM_LoadFile: not enough space for %s".as_ptr(), path);
    }

    *buf.offset(len as isize) = 0;

    Draw_BeginDisc();
    Sys_FileRead(h, buf as *mut c_void, len);
    COM_CloseFile(h);
    Draw_EndDisc();

    buf
}

#[no_mangle]
pub unsafe extern "C" fn COM_LoadHunkFile(path: *const c_char) -> *mut u8 {
    COM_LoadFile(path, 1)
}

#[no_mangle]
pub unsafe extern "C" fn COM_LoadTempFile(path: *const c_char) -> *mut u8 {
    COM_LoadFile(path, 2)
}

#[no_mangle]
pub unsafe extern "C" fn COM_LoadCacheFile(path: *const c_char, cu: *mut c_void) {
    *addr_of_mut!(LOADCACHE) = cu;
    COM_LoadFile(path, 3);
}

/// uses temp hunk if larger than bufsize
#[no_mangle]
pub unsafe extern "C" fn COM_LoadStackFile(path: *const c_char, buffer: *mut c_void, bufsize: c_int) -> *mut u8 {
    *addr_of_mut!(LOADBUF) = buffer as *mut u8;
    *addr_of_mut!(LOADSIZE) = bufsize;
    COM_LoadFile(path, 4)
}

// =========================================================================
// Batch 4 — search-path setup: COM_LoadPackFile + COM_AddGameDirectory.
// =========================================================================
const MAX_FILES_IN_PACK: usize = 2048;
const PAK0_COUNT: c_int = 339;
const PAK0_CRC: u16 = 32981;

#[repr(C)]
struct DPackHeader {
    id: [u8; 4],
    dirofs: i32,
    dirlen: i32,
}

extern "C" {
    fn Hunk_Alloc(size: c_int) -> *mut c_void;
    fn CRC_Init(crcvalue: *mut u16);
    fn CRC_ProcessByte(crcvalue: *mut u16, data: u8);
}

/// `COM_LoadPackFile` — open a pak, validate the header, CRC + parse the directory,
/// return a Hunk-allocated pack. The directory read and CRC are bounded to the
/// info buffer (the C `Sys_FileRead(info, dirlen)` could overrun it by up to
/// sizeof(dpackfile_t)-1); the name parse is hardened in qcommon_pure. Valid paks
/// are bit-identical. LittleLong is identity on the little-endian target.
#[no_mangle]
pub unsafe extern "C" fn COM_LoadPackFile(packfile: *const c_char) -> *mut Pack {
    let mut packhandle: c_int = 0;
    if Sys_FileOpenRead(packfile, &mut packhandle) == -1 {
        return null_mut();
    }

    let mut header = DPackHeader { id: [0; 4], dirofs: 0, dirlen: 0 };
    Sys_FileRead(packhandle, addr_of_mut!(header) as *mut c_void, core::mem::size_of::<DPackHeader>() as c_int);
    if header.id != *b"PACK" {
        Sys_Error(c"%s is not a packfile".as_ptr(), packfile);
    }
    let dirofs = header.dirofs;
    let dirlen = header.dirlen as usize;

    let numpackfiles = dirlen / 64; // sizeof(dpackfile_t)
    if numpackfiles > MAX_FILES_IN_PACK {
        Sys_Error(c"%s has %i files".as_ptr(), packfile, numpackfiles as c_int);
    }
    if numpackfiles as c_int != PAK0_COUNT {
        *addr_of_mut!(com_modified) = 1; // not the original file
    }

    let newfiles = Hunk_AllocName((numpackfiles * 72) as c_int, c"packfile".as_ptr()) as *mut u8;

    let mut info = [0u8; MAX_FILES_IN_PACK * 64];
    let readlen = dirlen.min(info.len());
    Sys_FileSeek(packhandle, dirofs);
    Sys_FileRead(packhandle, info.as_mut_ptr() as *mut c_void, readlen as c_int);

    // crc the directory to check for modifications
    let mut crc: u16 = 0;
    CRC_Init(&mut crc);
    for i in 0..readlen {
        CRC_ProcessByte(&mut crc, info[i]);
    }
    if crc != PAK0_CRC {
        *addr_of_mut!(com_modified) = 1;
    }

    crate::qcommon::COM_ParsePackDirectory(info.as_ptr(), numpackfiles as c_int, newfiles);

    let pack = Hunk_Alloc(core::mem::size_of::<Pack>() as c_int) as *mut Pack;
    strcpy((*pack).filename.as_mut_ptr() as *mut c_char, packfile);
    (*pack).handle = packhandle;
    (*pack).numfiles = numpackfiles as c_int;
    (*pack).files = newfiles as *mut PackFile;

    Con_Printf(c"Added packfile %s (%i files)\n".as_ptr(), packfile, numpackfiles as c_int);
    pack
}

/// `COM_AddGameDirectory` — set com_gamedir, push the dir onto the search path,
/// then load pak0.pak, pak1.pak, ... until one is missing.
#[no_mangle]
pub unsafe extern "C" fn COM_AddGameDirectory(dir: *const c_char) {
    strcpy(addr_of_mut!(com_gamedir) as *mut c_char, dir);

    let search = Hunk_Alloc(core::mem::size_of::<SearchPath>() as c_int) as *mut SearchPath;
    strcpy((*search).filename.as_mut_ptr() as *mut c_char, dir);
    (*search).next = *addr_of!(com_searchpaths);
    *addr_of_mut!(com_searchpaths) = search;

    let mut i = 0;
    loop {
        let mut pakfile = [0u8; MAX_OSPATH];
        snprintf(pakfile.as_mut_ptr() as *mut c_char, MAX_OSPATH, c"%s/pak%i.pak".as_ptr(), dir, i);
        let pak = COM_LoadPackFile(pakfile.as_ptr() as *const c_char);
        if pak.is_null() {
            break;
        }
        let search = Hunk_Alloc(core::mem::size_of::<SearchPath>() as c_int) as *mut SearchPath;
        (*search).pack = pak;
        (*search).next = *addr_of!(com_searchpaths);
        *addr_of_mut!(com_searchpaths) = search;
        i += 1;
    }
}

// =========================================================================
// Batch 5 — COM_InitFilesystem (the last filesystem function). The C used
// va("%s/...") for the game-dir paths; stable Rust can't forward a va_list, so
// each is built with a local snprintf instead (identical result).
// =========================================================================
#[repr(C)]
struct QuakeParms {
    basedir: *const c_char,
    cachedir: *const c_char,
    argc: c_int,
    argv: *mut *mut c_char,
    membase: *mut c_void,
    memsize: c_int,
}

extern "C" {
    static host_parms: QuakeParms;
    fn strlen(s: *const c_char) -> usize;
}

#[no_mangle]
pub unsafe extern "C" fn COM_InitFilesystem() {
    let mut basedir = [0u8; MAX_OSPATH];
    let bp = basedir.as_mut_ptr() as *mut c_char;

    // -basedir <path>
    let i = crate::qcommon::COM_CheckParm(c"-basedir".as_ptr());
    if i != 0 && i < com_argc - 1 {
        strcpy(bp, *com_argv.offset((i + 1) as isize));
    } else {
        strcpy(bp, host_parms.basedir);
    }

    let j = strlen(bp);
    if j > 0 {
        let last = *bp.add(j - 1);
        if last == b'\\' as c_char || last == b'/' as c_char {
            *bp.add(j - 1) = 0;
        }
    }

    // -cachedir <path> ('-' disables caching)
    let i = crate::qcommon::COM_CheckParm(c"-cachedir".as_ptr());
    let cachep = addr_of_mut!(com_cachedir) as *mut c_char;
    if i != 0 && i < com_argc - 1 {
        let a = *com_argv.offset((i + 1) as isize);
        if *a == b'-' as c_char {
            *cachep = 0;
        } else {
            strcpy(cachep, a);
        }
    } else if !host_parms.cachedir.is_null() {
        strcpy(cachep, host_parms.cachedir);
    } else {
        *cachep = 0;
    }

    // start with GAMENAME (id1) by default
    let mut g = [0u8; MAX_OSPATH];
    snprintf(g.as_mut_ptr() as *mut c_char, MAX_OSPATH, c"%s/id1".as_ptr(), bp);
    COM_AddGameDirectory(g.as_ptr() as *const c_char);

    if crate::qcommon::COM_CheckParm(c"-rogue".as_ptr()) != 0 {
        let mut t = [0u8; MAX_OSPATH];
        snprintf(t.as_mut_ptr() as *mut c_char, MAX_OSPATH, c"%s/rogue".as_ptr(), bp);
        COM_AddGameDirectory(t.as_ptr() as *const c_char);
    }
    if crate::qcommon::COM_CheckParm(c"-hipnotic".as_ptr()) != 0 {
        let mut t = [0u8; MAX_OSPATH];
        snprintf(t.as_mut_ptr() as *mut c_char, MAX_OSPATH, c"%s/hipnotic".as_ptr(), bp);
        COM_AddGameDirectory(t.as_ptr() as *const c_char);
    }

    // -game <gamedir>
    let i = crate::qcommon::COM_CheckParm(c"-game".as_ptr());
    if i != 0 && i < com_argc - 1 {
        *addr_of_mut!(com_modified) = 1;
        let mut t = [0u8; MAX_OSPATH];
        snprintf(t.as_mut_ptr() as *mut c_char, MAX_OSPATH, c"%s/%s".as_ptr(), bp, *com_argv.offset((i + 1) as isize));
        COM_AddGameDirectory(t.as_ptr() as *const c_char);
    }

    // -path <dir or packfile> ... fully overrides the search path
    let mut i = crate::qcommon::COM_CheckParm(c"-path".as_ptr());
    if i != 0 {
        *addr_of_mut!(com_modified) = 1;
        *addr_of_mut!(com_searchpaths) = null_mut();
        i += 1;
        while i < com_argc {
            let arg = *com_argv.offset(i as isize);
            if arg.is_null() || *arg == b'+' as c_char || *arg == b'-' as c_char {
                break;
            }
            let search = Hunk_Alloc(core::mem::size_of::<SearchPath>() as c_int) as *mut SearchPath;
            if strcmp(crate::qcommon::COM_FileExtension(arg), c"pak".as_ptr()) == 0 {
                (*search).pack = COM_LoadPackFile(arg);
                if (*search).pack.is_null() {
                    Sys_Error(c"Couldn't load packfile: %s".as_ptr(), arg);
                }
            } else {
                strcpy((*search).filename.as_mut_ptr() as *mut c_char, arg);
            }
            (*search).next = *addr_of!(com_searchpaths);
            *addr_of_mut!(com_searchpaths) = search;
            i += 1;
        }
    }

    if crate::qcommon::COM_CheckParm(c"-proghack".as_ptr()) != 0 {
        *addr_of_mut!(proghack) = 1;
    }
}

// =========================================================================
// Batch 6 — the general init: COM_CheckRegistered, COM_InitArgv, COM_Init.
// Globals stay C-owned (externed) for now; the pivot that defines them in Rust
// and removes qcommon.c is a separate step.
// =========================================================================
const CMDLINE_LENGTH: usize = 256;
const MAX_NUM_ARGVS: usize = 50;
const NUM_SAFE_ARGVS: usize = 7;

#[repr(C)]
pub struct CvarT {
    name: *const c_char,
    string: *const c_char,
    archive: u32,
    server: u32,
    value: f32,
    next: *mut CvarT,
}

type ShortFn = unsafe extern "C" fn(c_short) -> c_short;
type IntFn = unsafe extern "C" fn(c_int) -> c_int;
type FloatFn = unsafe extern "C" fn(f32) -> f32;

extern "C" {
    fn Cvar_Set(name: *const c_char, value: *const c_char);
    fn Cvar_RegisterVariable(v: *mut CvarT);
    fn Cmd_AddCommand(name: *const c_char, func: Option<unsafe extern "C" fn()>);
}

// largv/argvdummy/safeargvs were file-static in qcommon.c (private to InitArgv);
// Rust owns them now. com_argv ends up pointing into LARGV.
static mut LARGV: [*mut c_char; MAX_NUM_ARGVS + NUM_SAFE_ARGVS + 1] =
    [null_mut(); MAX_NUM_ARGVS + NUM_SAFE_ARGVS + 1];
static ARGVDUMMY: &[u8] = b" \0";
static SAFEARGVS: [&[u8]; NUM_SAFE_ARGVS] = [
    b"-stdvid\0", b"-nolan\0", b"-nosound\0", b"-nocdaudio\0", b"-nojoy\0", b"-nomouse\0", b"-dibonly\0",
];

#[no_mangle]
pub unsafe extern "C" fn COM_CheckRegistered() {
    let mut h: c_int = 0;
    COM_OpenFile(c"gfx/pop.lmp".as_ptr(), &mut h);
    static_registered = 0;

    if h == -1 {
        Con_Printf(c"Playing shareware version.\n".as_ptr());
        if com_modified != 0 {
            Sys_Error(c"You must have the registered version to use modified games".as_ptr());
        }
        return;
    }

    let mut check = [0u16; 128];
    Sys_FileRead(h, check.as_mut_ptr() as *mut c_void, core::mem::size_of_val(&check) as c_int);
    COM_CloseFile(h);
    // the pop[] integrity loop is disabled in the C source (for i=0; i<0) — skipped.

    Cvar_Set(c"cmdline".as_ptr(), addr_of!(com_cmdline) as *const c_char);
    Cvar_Set(c"registered".as_ptr(), c"1".as_ptr());
    static_registered = 1;
    Con_Printf(c"Playing registered version.\n".as_ptr());
}

#[no_mangle]
pub unsafe extern "C" fn COM_InitArgv(argc: c_int, argv: *mut *mut c_char) {
    let cmd = addr_of_mut!(com_cmdline) as *mut u8;
    let largv = addr_of_mut!(LARGV) as *mut *mut c_char;

    // reconstitute the command line for the cmdline cvar
    let mut n = 0usize;
    let mut j = 0usize;
    while j < MAX_NUM_ARGVS && (j as c_int) < argc {
        let arg = *argv.add(j);
        let mut i = 0usize;
        while n < CMDLINE_LENGTH - 1 && *arg.add(i) != 0 {
            *cmd.add(n) = *arg.add(i) as u8;
            n += 1;
            i += 1;
        }
        if n < CMDLINE_LENGTH - 1 {
            *cmd.add(n) = b' ';
            n += 1;
        } else {
            break;
        }
        j += 1;
    }
    *cmd.add(n) = 0;

    let mut safe = false;
    com_argc = 0;
    while (com_argc as usize) < MAX_NUM_ARGVS && com_argc < argc {
        *largv.add(com_argc as usize) = *argv.add(com_argc as usize);
        if crate::qcommon::Q_strcmp(c"-safe".as_ptr(), *argv.add(com_argc as usize)) == 0 {
            safe = true;
        }
        com_argc += 1;
    }

    if safe {
        for i in 0..NUM_SAFE_ARGVS {
            *largv.add(com_argc as usize) = SAFEARGVS[i].as_ptr() as *mut c_char;
            com_argc += 1;
        }
    }

    *largv.add(com_argc as usize) = ARGVDUMMY.as_ptr() as *mut c_char;
    com_argv = largv;

    if crate::qcommon::COM_CheckParm(c"-rogue".as_ptr()) != 0 {
        rogue = 1;
        standard_quake = 0;
    }
    if crate::qcommon::COM_CheckParm(c"-hipnotic".as_ptr()) != 0 {
        hipnotic = 1;
        standard_quake = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn COM_Init(_basedir: *const c_char) {
    // set the byte swapping variables in a portable manner
    let swaptest: [u8; 2] = [1, 0];
    if i16::from_ne_bytes(swaptest) == 1 {
        bigendien = 0;
        BigShort = Some(crate::qcommon::ShortSwap);
        LittleShort = Some(crate::qcommon::ShortNoSwap);
        BigLong = Some(crate::qcommon::LongSwap);
        LittleLong = Some(crate::qcommon::LongNoSwap);
        BigFloat = Some(crate::qcommon::FloatSwap);
        LittleFloat = Some(crate::qcommon::FloatNoSwap);
    } else {
        bigendien = 1;
        BigShort = Some(crate::qcommon::ShortNoSwap);
        LittleShort = Some(crate::qcommon::ShortSwap);
        BigLong = Some(crate::qcommon::LongNoSwap);
        LittleLong = Some(crate::qcommon::LongSwap);
        BigFloat = Some(crate::qcommon::FloatNoSwap);
        LittleFloat = Some(crate::qcommon::FloatSwap);
    }

    Cvar_RegisterVariable(addr_of_mut!(registered));
    Cvar_RegisterVariable(addr_of_mut!(cmdline));
    Cmd_AddCommand(c"path".as_ptr(), Some(COM_Path_f));

    COM_InitFilesystem();
    COM_CheckRegistered();
}

// =========================================================================
// Globals pivot — Rust now OWNS qcommon.c's data globals (was C). With these plus
// the init/FS functions ported, all that's left of qcommon.c is va() (-> com_va.c,
// since stable Rust can't forward a va_list).
// =========================================================================
#[no_mangle] pub static mut com_searchpaths: *mut SearchPath = null_mut();
#[no_mangle] pub static mut com_gamedir: [u8; MAX_OSPATH] = [0; MAX_OSPATH];
#[no_mangle] pub static mut com_cachedir: [u8; MAX_OSPATH] = [0; MAX_OSPATH];
#[no_mangle] pub static mut com_filesize: c_int = 0;
#[no_mangle] pub static mut com_modified: c_int = 0;
#[no_mangle] pub static mut com_argc: c_int = 0;
#[no_mangle] pub static mut com_argv: *mut *mut c_char = null_mut();
#[no_mangle] pub static mut com_cmdline: [u8; CMDLINE_LENGTH] = [0; CMDLINE_LENGTH];
#[no_mangle] pub static mut static_registered: c_int = 1;
#[no_mangle] pub static mut proghack: c_int = 0;
#[no_mangle] pub static mut rogue: c_int = 0;
#[no_mangle] pub static mut hipnotic: c_int = 0;
#[no_mangle] pub static mut standard_quake: c_int = 1;
#[no_mangle] pub static mut bigendien: c_int = 0;
#[no_mangle] pub static mut msg_suppress_1: c_int = 0;
#[no_mangle] pub static mut BigShort: Option<ShortFn> = None;
#[no_mangle] pub static mut LittleShort: Option<ShortFn> = None;
#[no_mangle] pub static mut BigLong: Option<IntFn> = None;
#[no_mangle] pub static mut LittleLong: Option<IntFn> = None;
#[no_mangle] pub static mut BigFloat: Option<FloatFn> = None;
#[no_mangle] pub static mut LittleFloat: Option<FloatFn> = None;
#[no_mangle] pub static mut registered: CvarT =
    CvarT { name: c"registered".as_ptr(), string: c"0".as_ptr(), archive: 0, server: 0, value: 0.0, next: null_mut() };
#[no_mangle] pub static mut cmdline: CvarT =
    CvarT { name: c"cmdline".as_ptr(), string: c"0".as_ptr(), archive: 0, server: 1, value: 0.0, next: null_mut() };
