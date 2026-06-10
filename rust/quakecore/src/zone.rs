//! Port of zone.c (foundational — the memory allocator). Three allocators: the
//! Zone (Z_*, small strings/structs, free-list with coalescing), the Hunk
//! (Hunk_*, a low/high bump allocator — most big things), and the Cache (Cache_*,
//! LRU-flushable data between the hunk marks). Highest blast radius in the engine
//! (everything allocates through it), so this is a line-for-line faithful port.
//! The header structs are private to this allocator, so their exact size need
//! only be self-consistent (callers get opaque buffer pointers).
//!
//! Engine-gated. NOTE: promoted with link + diff-suite checks only this session
//! (no Quake run by request) — runtime-validate next run.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::cache_user_t;
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::mem::size_of;

const DYNAMIC_SIZE: c_int = 0x80000;
const ZONEID: c_int = 0x1d4a11;
const MINFRAGMENT: c_int = 64;
const HUNK_SENTINAL: c_int = 0x1df001ed;

#[repr(C)]
struct MemBlock {
    size: c_int, // including header and possibly tiny fragments
    tag: c_int,  // 0 = free
    id: c_int,   // ZONEID
    next: *mut MemBlock,
    prev: *mut MemBlock,
    pad: c_int,
}
#[repr(C)]
struct MemZone {
    size: c_int,
    blocklist: MemBlock,
    rover: *mut MemBlock,
}
#[repr(C)]
struct Hunk {
    sentinal: c_int,
    size: c_int, // including sizeof(Hunk)
    name: [c_char; 8],
}
#[repr(C)]
struct CacheSystem {
    size: c_int, // including this header
    user: *mut cache_user_t,
    name: [c_char; 16],
    prev: *mut CacheSystem,
    next: *mut CacheSystem,
    lru_prev: *mut CacheSystem,
    lru_next: *mut CacheSystem,
}

static mut mainzone: *mut MemZone = core::ptr::null_mut();
#[no_mangle]
pub static mut hunk_base: *mut u8 = core::ptr::null_mut();
#[no_mangle]
pub static mut hunk_size: c_int = 0;
static mut hunk_low_used: c_int = 0;
static mut hunk_high_used: c_int = 0;
static mut hunk_tempactive: c_int = 0;
static mut hunk_tempmark: c_int = 0;
static mut cache_head: CacheSystem = unsafe { core::mem::MaybeUninit::zeroed().assume_init() };

extern "C" {
    fn Sys_Error(error: *const c_char, ...);
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Q_memset(d: *mut c_void, fill: c_int, count: c_int);
    fn Q_memcpy(d: *mut c_void, s: *const c_void, count: c_int);
    fn Q_strncpy(d: *mut c_char, s: *const c_char, count: c_int);
    fn Q_atoi(s: *const c_char) -> c_int;
    fn COM_CheckParm(parm: *const c_char) -> c_int;
    static com_argc: c_int;
    static com_argv: *mut *mut c_char;
    fn Cmd_AddCommand(name: *const c_char, func: Option<unsafe extern "C" fn()>);
    fn memset(d: *mut c_void, c: c_int, n: usize) -> *mut c_void;
    fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void;
    fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char;
    fn strncmp(a: *const c_char, b: *const c_char, n: usize) -> c_int;
}

// ===================== ZONE =====================

unsafe fn Z_ClearZone(zone: *mut MemZone, size: c_int) {
    let block = (zone as *mut u8).add(size_of::<MemZone>()) as *mut MemBlock;
    (*zone).blocklist.next = block;
    (*zone).blocklist.prev = block;
    (*zone).blocklist.tag = 1; // in-use cap
    (*zone).blocklist.id = 0;
    (*zone).blocklist.size = 0;
    (*zone).rover = block;

    (*block).prev = core::ptr::addr_of_mut!((*zone).blocklist);
    (*block).next = core::ptr::addr_of_mut!((*zone).blocklist);
    (*block).tag = 0; // free
    (*block).id = ZONEID;
    (*block).size = size - size_of::<MemZone>() as c_int;
}

#[no_mangle]
pub unsafe extern "C" fn Z_Free(ptr: *mut c_void) {
    if ptr.is_null() {
        Sys_Error(c"Z_Free: NULL pointer".as_ptr());
    }
    let block = (ptr as *mut u8).sub(size_of::<MemBlock>()) as *mut MemBlock;
    if (*block).id != ZONEID {
        Sys_Error(c"Z_Free: freed a pointer without ZONEID".as_ptr());
    }
    if (*block).tag == 0 {
        Sys_Error(c"Z_Free: freed a freed pointer".as_ptr());
    }

    (*block).tag = 0;

    let mut block = block;
    let other = (*block).prev;
    if (*other).tag == 0 {
        // merge with previous free block
        (*other).size += (*block).size;
        (*other).next = (*block).next;
        (*(*other).next).prev = other;
        if block == (*mainzone).rover {
            (*mainzone).rover = other;
        }
        block = other;
    }

    let other = (*block).next;
    if (*other).tag == 0 {
        // merge the next free block onto the end
        (*block).size += (*other).size;
        (*block).next = (*other).next;
        (*(*block).next).prev = block;
        if other == (*mainzone).rover {
            (*mainzone).rover = block;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Z_Malloc(size: c_int) -> *mut c_void {
    Z_CheckHeap();
    let buf = Z_TagMalloc(size, 1);
    if buf.is_null() {
        Sys_Error(c"Z_Malloc: failed on allocation of %i bytes".as_ptr(), size);
    }
    Q_memset(buf, 0, size);
    buf
}

#[no_mangle]
pub unsafe extern "C" fn Z_TagMalloc(mut size: c_int, tag: c_int) -> *mut c_void {
    if tag == 0 {
        Sys_Error(c"Z_TagMalloc: tried to use a 0 tag".as_ptr());
    }

    size += size_of::<MemBlock>() as c_int; // header
    size += 4; // trash tester
    size = (size + 7) & !7; // 8-byte align

    let mut base = (*mainzone).rover;
    let mut rover = base;
    let start = (*base).prev;

    loop {
        if rover == start {
            return core::ptr::null_mut(); // scanned the whole list
        }
        if (*rover).tag != 0 {
            rover = (*rover).next;
            base = rover;
        } else {
            rover = (*rover).next;
        }
        if !((*base).tag != 0 || (*base).size < size) {
            break;
        }
    }

    // found a block big enough
    let extra = (*base).size - size;
    if extra > MINFRAGMENT {
        // free fragment after the allocated block
        let new_block = (base as *mut u8).offset(size as isize) as *mut MemBlock;
        (*new_block).size = extra;
        (*new_block).tag = 0;
        (*new_block).prev = base;
        (*new_block).id = ZONEID;
        (*new_block).next = (*base).next;
        (*(*new_block).next).prev = new_block;
        (*base).next = new_block;
        (*base).size = size;
    }

    (*base).tag = tag;
    (*mainzone).rover = (*base).next;
    (*base).id = ZONEID;

    // trash marker
    *((base as *mut u8).offset(((*base).size - 4) as isize) as *mut c_int) = ZONEID;

    (base as *mut u8).add(size_of::<MemBlock>()) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn Z_CheckHeap() {
    let mut block = (*mainzone).blocklist.next;
    loop {
        if (*block).next == core::ptr::addr_of_mut!((*mainzone).blocklist) {
            break;
        }
        if (block as *mut u8).offset((*block).size as isize) != (*block).next as *mut u8 {
            Sys_Error(c"Z_CheckHeap: block size does not touch the next block\n".as_ptr());
        }
        if (*(*block).next).prev != block {
            Sys_Error(c"Z_CheckHeap: next block doesn't have proper back link\n".as_ptr());
        }
        if (*block).tag == 0 && (*(*block).next).tag == 0 {
            Sys_Error(c"Z_CheckHeap: two consecutive free blocks\n".as_ptr());
        }
        block = (*block).next;
    }
}

// ===================== HUNK =====================

#[no_mangle]
pub unsafe extern "C" fn Hunk_Check() {
    let mut h = hunk_base as *mut Hunk;
    while h as *mut u8 != hunk_base.offset(hunk_low_used as isize) {
        if (*h).sentinal != HUNK_SENTINAL {
            Sys_Error(c"Hunk_Check: trahsed sentinal".as_ptr());
        }
        if (*h).size < 16 || (*h).size + (h as *mut u8).offset_from(hunk_base) as c_int > hunk_size {
            Sys_Error(c"Hunk_Check: bad size".as_ptr());
        }
        h = (h as *mut u8).offset((*h).size as isize) as *mut Hunk;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_AllocName(mut size: c_int, name: *const c_char) -> *mut c_void {
    if size < 0 {
        Sys_Error(c"Hunk_Alloc: bad size: %i".as_ptr(), size);
    }
    size = size_of::<Hunk>() as c_int + ((size + 15) & !15);

    if hunk_size - hunk_low_used - hunk_high_used < size {
        Sys_Error(c"Hunk_Alloc: failed on %i bytes".as_ptr(), size);
    }

    let h = hunk_base.offset(hunk_low_used as isize) as *mut Hunk;
    hunk_low_used += size;

    Cache_FreeLow(hunk_low_used);

    memset(h as *mut c_void, 0, size as usize);
    (*h).size = size;
    (*h).sentinal = HUNK_SENTINAL;
    Q_strncpy((*h).name.as_mut_ptr(), name, 8);

    h.add(1) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_Alloc(size: c_int) -> *mut c_void {
    Hunk_AllocName(size, c"unknown".as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_LowMark() -> c_int {
    hunk_low_used
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_FreeToLowMark(mark: c_int) {
    if mark < 0 || mark > hunk_low_used {
        Sys_Error(c"Hunk_FreeToLowMark: bad mark %i".as_ptr(), mark);
    }
    memset(hunk_base.offset(mark as isize) as *mut c_void, 0, (hunk_low_used - mark) as usize);
    hunk_low_used = mark;
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_HighMark() -> c_int {
    if hunk_tempactive != 0 {
        hunk_tempactive = 0;
        Hunk_FreeToHighMark(hunk_tempmark);
    }
    hunk_high_used
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_FreeToHighMark(mark: c_int) {
    if hunk_tempactive != 0 {
        hunk_tempactive = 0;
        Hunk_FreeToHighMark(hunk_tempmark);
    }
    if mark < 0 || mark > hunk_high_used {
        Sys_Error(c"Hunk_FreeToHighMark: bad mark %i".as_ptr(), mark);
    }
    memset(
        hunk_base.offset((hunk_size - hunk_high_used) as isize) as *mut c_void,
        0,
        (hunk_high_used - mark) as usize,
    );
    hunk_high_used = mark;
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_HighAllocName(mut size: c_int, name: *const c_char) -> *mut c_void {
    if size < 0 {
        Sys_Error(c"Hunk_HighAllocName: bad size: %i".as_ptr(), size);
    }
    if hunk_tempactive != 0 {
        Hunk_FreeToHighMark(hunk_tempmark);
        hunk_tempactive = 0;
    }
    size = size_of::<Hunk>() as c_int + ((size + 15) & !15);

    if hunk_size - hunk_low_used - hunk_high_used < size {
        Con_Printf(c"Hunk_HighAlloc: failed on %i bytes\n".as_ptr(), size);
        return core::ptr::null_mut();
    }

    hunk_high_used += size;
    Cache_FreeHigh(hunk_high_used);

    let h = hunk_base.offset((hunk_size - hunk_high_used) as isize) as *mut Hunk;
    memset(h as *mut c_void, 0, size as usize);
    (*h).size = size;
    (*h).sentinal = HUNK_SENTINAL;
    Q_strncpy((*h).name.as_mut_ptr(), name, 8);

    h.add(1) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_TempAlloc(mut size: c_int) -> *mut c_void {
    size = (size + 15) & !15;
    if hunk_tempactive != 0 {
        Hunk_FreeToHighMark(hunk_tempmark);
        hunk_tempactive = 0;
    }
    hunk_tempmark = Hunk_HighMark();
    let buf = Hunk_HighAllocName(size, c"temp".as_ptr());
    hunk_tempactive = 1;
    buf
}

// ===================== CACHE =====================

unsafe fn Cache_Move(c: *mut CacheSystem) {
    let new_cs = Cache_TryAlloc((*c).size, 1);
    if !new_cs.is_null() {
        Q_memcpy(
            new_cs.add(1) as *mut c_void,
            c.add(1) as *const c_void,
            (*c).size - size_of::<CacheSystem>() as c_int,
        );
        (*new_cs).user = (*c).user;
        Q_memcpy(
            (*new_cs).name.as_mut_ptr() as *mut c_void,
            (*c).name.as_ptr() as *const c_void,
            size_of::<[c_char; 16]>() as c_int,
        );
        Cache_Free((*c).user);
        (*(*new_cs).user).data = new_cs.add(1) as *mut c_void;
    } else {
        Cache_Free((*c).user); // tough luck
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cache_FreeLow(new_low_hunk: c_int) {
    loop {
        let c = cache_head.next;
        if c == core::ptr::addr_of_mut!(cache_head) {
            return;
        }
        if c as *mut u8 >= hunk_base.offset(new_low_hunk as isize) {
            return; // room to grow
        }
        Cache_Move(c);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cache_FreeHigh(new_high_hunk: c_int) {
    let mut prev: *mut CacheSystem = core::ptr::null_mut();
    loop {
        let c = cache_head.prev;
        if c == core::ptr::addr_of_mut!(cache_head) {
            return;
        }
        if (c as *mut u8).offset((*c).size as isize)
            <= hunk_base.offset((hunk_size - new_high_hunk) as isize)
        {
            return;
        }
        if c == prev {
            Cache_Free((*c).user); // didn't move out of the way
        } else {
            Cache_Move(c);
            prev = c;
        }
    }
}

unsafe fn Cache_UnlinkLRU(cs: *mut CacheSystem) {
    if (*cs).lru_next.is_null() || (*cs).lru_prev.is_null() {
        Sys_Error(c"Cache_UnlinkLRU: NULL link".as_ptr());
    }
    (*(*cs).lru_next).lru_prev = (*cs).lru_prev;
    (*(*cs).lru_prev).lru_next = (*cs).lru_next;
    (*cs).lru_prev = core::ptr::null_mut();
    (*cs).lru_next = core::ptr::null_mut();
}

unsafe fn Cache_MakeLRU(cs: *mut CacheSystem) {
    if !(*cs).lru_next.is_null() || !(*cs).lru_prev.is_null() {
        Sys_Error(c"Cache_MakeLRU: active link".as_ptr());
    }
    let head = core::ptr::addr_of_mut!(cache_head);
    (*cache_head.lru_next).lru_prev = cs;
    (*cs).lru_next = cache_head.lru_next;
    (*cs).lru_prev = head;
    cache_head.lru_next = cs;
}

unsafe fn Cache_TryAlloc(size: c_int, nobottom: c_int) -> *mut CacheSystem {
    let head = core::ptr::addr_of_mut!(cache_head);

    // completely empty?
    if nobottom == 0 && cache_head.prev == head {
        if hunk_size - hunk_high_used - hunk_low_used < size {
            Sys_Error(c"Cache_TryAlloc: %i is greater then free hunk".as_ptr(), size);
        }
        let new_cs = hunk_base.offset(hunk_low_used as isize) as *mut CacheSystem;
        memset(new_cs as *mut c_void, 0, size_of::<CacheSystem>());
        (*new_cs).size = size;
        cache_head.prev = new_cs;
        cache_head.next = new_cs;
        (*new_cs).prev = head;
        (*new_cs).next = head;
        Cache_MakeLRU(new_cs);
        return new_cs;
    }

    // search from the bottom up for space
    let mut new_cs = hunk_base.offset(hunk_low_used as isize) as *mut CacheSystem;
    let mut cs = cache_head.next;
    loop {
        if nobottom == 0 || cs != cache_head.next {
            if (cs as *mut u8).offset_from(new_cs as *mut u8) as c_int >= size {
                // found space
                memset(new_cs as *mut c_void, 0, size_of::<CacheSystem>());
                (*new_cs).size = size;
                (*new_cs).next = cs;
                (*new_cs).prev = (*cs).prev;
                (*(*cs).prev).next = new_cs;
                (*cs).prev = new_cs;
                Cache_MakeLRU(new_cs);
                return new_cs;
            }
        }
        new_cs = (cs as *mut u8).offset((*cs).size as isize) as *mut CacheSystem;
        cs = (*cs).next;
        if cs == head {
            break;
        }
    }

    // try at the very end
    if hunk_base.offset((hunk_size - hunk_high_used) as isize).offset_from(new_cs as *mut u8) as c_int
        >= size
    {
        memset(new_cs as *mut c_void, 0, size_of::<CacheSystem>());
        (*new_cs).size = size;
        (*new_cs).next = head;
        (*new_cs).prev = cache_head.prev;
        (*cache_head.prev).next = new_cs;
        cache_head.prev = new_cs;
        Cache_MakeLRU(new_cs);
        return new_cs;
    }

    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Flush() {
    while cache_head.next != core::ptr::addr_of_mut!(cache_head) {
        Cache_Free((*cache_head.next).user);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Report() {
    Con_DPrintf(
        c"%4.1f megabyte data cache\n".as_ptr(),
        ((hunk_size - hunk_high_used - hunk_low_used) as f64) / (1024.0 * 1024.0),
    );
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Compact() {}

#[no_mangle]
pub unsafe extern "C" fn Cache_Init() {
    let head = core::ptr::addr_of_mut!(cache_head);
    cache_head.next = head;
    cache_head.prev = head;
    cache_head.lru_next = head;
    cache_head.lru_prev = head;
    Cmd_AddCommand(c"flush".as_ptr(), Some(Cache_Flush));
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Free(c: *mut cache_user_t) {
    if (*c).data.is_null() {
        Sys_Error(c"Cache_Free: not allocated".as_ptr());
    }
    let cs = ((*c).data as *mut CacheSystem).sub(1);
    (*(*cs).prev).next = (*cs).next;
    (*(*cs).next).prev = (*cs).prev;
    (*cs).next = core::ptr::null_mut();
    (*cs).prev = core::ptr::null_mut();
    (*c).data = core::ptr::null_mut();
    Cache_UnlinkLRU(cs);
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Check(c: *mut cache_user_t) -> *mut c_void {
    if (*c).data.is_null() {
        return core::ptr::null_mut();
    }
    let cs = ((*c).data as *mut CacheSystem).sub(1);
    Cache_UnlinkLRU(cs);
    Cache_MakeLRU(cs);
    (*c).data
}

#[no_mangle]
pub unsafe extern "C" fn Cache_Alloc(c: *mut cache_user_t, mut size: c_int, name: *const c_char) -> *mut c_void {
    if !(*c).data.is_null() {
        Sys_Error(c"Cache_Alloc: allready allocated".as_ptr());
    }
    if size <= 0 {
        Sys_Error(c"Cache_Alloc: size %i".as_ptr(), size);
    }
    size = (size + size_of::<CacheSystem>() as c_int + 15) & !15;

    loop {
        let cs = Cache_TryAlloc(size, 0);
        if !cs.is_null() {
            strncpy((*cs).name.as_mut_ptr(), name, 16 - 1);
            (*c).data = cs.add(1) as *mut c_void;
            (*cs).user = c;
            break;
        }
        if cache_head.lru_prev == core::ptr::addr_of_mut!(cache_head) {
            Sys_Error(c"Cache_Alloc: out of memory".as_ptr());
        }
        Cache_Free((*cache_head.lru_prev).user);
    }

    Cache_Check(c)
}

// ===================== INIT =====================

#[no_mangle]
pub unsafe extern "C" fn Memory_Init(buf: *mut c_void, size: c_int) {
    let mut zonesize = DYNAMIC_SIZE;
    hunk_base = buf as *mut u8;
    hunk_size = size;
    hunk_low_used = 0;
    hunk_high_used = 0;

    Cache_Init();
    let p = COM_CheckParm(c"-zone".as_ptr());
    if p != 0 {
        if p < com_argc - 1 {
            zonesize = Q_atoi(*com_argv.offset((p + 1) as isize)) * 1024;
        } else {
            Sys_Error(c"Memory_Init: you must specify a size in KB after -zone".as_ptr());
        }
    }
    mainzone = Hunk_AllocName(zonesize, c"zone".as_ptr()) as *mut MemZone;
    Z_ClearZone(mainzone, zonesize);
}

#[no_mangle]
unsafe extern "C" fn Z_Print(zone: *mut MemZone) {
    Con_Printf(c"zone size: %i  location: %p\n".as_ptr(), (*mainzone).size, mainzone);
    let mut block = (*zone).blocklist.next;
    loop {
        Con_Printf(c"block:%p    size:%7i    tag:%3i\n".as_ptr(), block, (*block).size, (*block).tag);
        if (*block).next == core::ptr::addr_of_mut!((*zone).blocklist) {
            break;
        }
        if (block as *mut u8).offset((*block).size as isize) != (*block).next as *mut u8 {
            Con_Printf(c"ERROR: block size does not touch the next block\n".as_ptr());
        }
        if (*(*block).next).prev != block {
            Con_Printf(c"ERROR: next block doesn't have proper back link\n".as_ptr());
        }
        if (*block).tag == 0 && (*(*block).next).tag == 0 {
            Con_Printf(c"ERROR: two consecutive free blocks\n".as_ptr());
        }
        block = (*block).next;
    }
}

#[no_mangle]
pub unsafe extern "C" fn Hunk_Print(all: c_uint) {
    let mut name = [0 as c_char; 9];
    name[8] = 0;
    let mut count = 0;
    let mut sum = 0;
    let mut totalblocks = 0;

    let mut h = hunk_base as *mut Hunk;
    let endlow = hunk_base.offset(hunk_low_used as isize) as *mut Hunk;
    let starthigh = hunk_base.offset((hunk_size - hunk_high_used) as isize) as *mut Hunk;
    let endhigh = hunk_base.offset(hunk_size as isize) as *mut Hunk;

    Con_Printf(c"          :%8i total hunk size\n".as_ptr(), hunk_size);
    Con_Printf(c"-------------------------\n".as_ptr());

    loop {
        if h == endlow {
            Con_Printf(c"-------------------------\n".as_ptr());
            Con_Printf(c"          :%8i REMAINING\n".as_ptr(), hunk_size - hunk_low_used - hunk_high_used);
            Con_Printf(c"-------------------------\n".as_ptr());
            h = starthigh;
        }
        if h == endhigh {
            break;
        }
        if (*h).sentinal != HUNK_SENTINAL {
            Sys_Error(c"Hunk_Check: trahsed sentinal".as_ptr());
        }
        if (*h).size < 16 || (*h).size + (h as *mut u8).offset_from(hunk_base) as c_int > hunk_size {
            Sys_Error(c"Hunk_Check: bad size".as_ptr());
        }
        let next = (h as *mut u8).offset((*h).size as isize) as *mut Hunk;
        count += 1;
        totalblocks += 1;
        sum += (*h).size;

        memcpy(name.as_mut_ptr() as *mut c_void, (*h).name.as_ptr() as *const c_void, 8);
        if all != 0 {
            Con_Printf(c"%8p :%8i %8s\n".as_ptr(), h, (*h).size, name.as_ptr());
        }
        if next == endlow
            || next == endhigh
            || strncmp((*h).name.as_ptr(), (*next).name.as_ptr(), 8) != 0
        {
            if all == 0 {
                Con_Printf(c"          :%8i %8s (TOTAL)\n".as_ptr(), sum, name.as_ptr());
            }
            count = 0;
            sum = 0;
        }
        let _ = count;
        h = next;
    }

    Con_Printf(c"-------------------------\n".as_ptr());
    Con_Printf(c"%8i total blocks\n".as_ptr(), totalblocks);
}
