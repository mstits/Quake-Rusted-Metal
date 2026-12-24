//! Port of wad.c (Phase 5-adjacent) — the WAD2 lump archive reader (gfx.wad).
//! Untrusted file input: parses the header + lump directory and looks lumps up
//! by name. LittleLong is identity on this little-endian target. Engine-gated;
//! validated at runtime (the renderer loads gfx.wad lumps at startup).
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use core::ffi::{c_char, c_int, c_void};
use core::mem::size_of;

const TYP_QPIC: c_char = 66;

#[repr(C)]
struct qpic_t {
    width: c_int,
    height: c_int,
    data: [u8; 4],
}
#[repr(C)]
struct wadinfo_t {
    identification: [c_char; 4],
    numlumps: c_int,
    infotableofs: c_int,
}
#[repr(C)]
struct lumpinfo_t {
    filepos: c_int,
    disksize: c_int,
    size: c_int,
    type_: c_char,
    compression: c_char,
    pad1: c_char,
    pad2: c_char,
    name: [c_char; 16],
}

static mut WAD_NUMLUMPS: c_int = 0;
static mut WAD_LUMPS: *mut lumpinfo_t = core::ptr::null_mut();
static mut WAD_BASE: *mut u8 = core::ptr::null_mut();

extern "C" {
    fn COM_LoadHunkFile(path: *const c_char) -> *mut c_void;
    fn Sys_Error(error: *const c_char, ...);
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
}

/// Lowercase `in`, pad with zeros to 16 chars (matches lumpinfo_t.name); safe
/// in place.
unsafe fn w_cleanup_name(input: *const c_char, out: *mut c_char) {
    let mut i = 0;
    while i < 16 {
        let c = *input.add(i);
        if c == 0 {
            break;
        }
        let c = if c >= b'A' as c_char && c <= b'Z' as c_char {
            c + (b'a' as c_char - b'A' as c_char)
        } else {
            c
        };
        *out.add(i) = c;
        i += 1;
    }
    while i < 16 {
        *out.add(i) = 0;
        i += 1;
    }
}

#[no_mangle]
unsafe extern "C" fn SwapPic(_pic: *mut qpic_t) {
    // LittleLong is identity on this LE target, so this is a no-op (kept for ABI)
}

/// D-WAD-3: failure taxonomy for the WAD2 load-time validation, so the
/// hostile-input tests can drive the exact checks W_LoadWadFile performs
/// without tripping Sys_Error's C longjmp (same pattern as
/// model.rs::face_indices_error). W_LoadWadFile maps each variant to its
/// exact Sys_Error message byte-for-byte.
#[derive(Debug)]
enum WadCheckError {
    BadId,
    CorruptDirectory,
    LumpOutOfBounds(c_int),
    QpicOverflow { lump_index: c_int, name: *const c_char },
}

/// The validation + directory-setup core of W_LoadWadFile, factored for
/// testing: operates on an in-memory WAD2 image and returns the directory
/// (numlumps, lump-table pointer) on success. Performs, in order: the WAD2
/// id check, the header/directory bounds check, then per lump the
/// file-bounds check, the in-place name cleanup, and the TYP_QPIC
/// width*height+8 cross-check.
unsafe fn w_process_wad(base: *mut u8, filesize: i64) -> Result<(c_int, *mut lumpinfo_t), WadCheckError> {
    let header = base as *mut wadinfo_t;
    let id = (*header).identification;
    if id[0] != b'W' as c_char
        || id[1] != b'A' as c_char
        || id[2] != b'D' as c_char
        || id[3] != b'2' as c_char
    {
        return Err(WadCheckError::BadId);
    }

    let numlumps = (*header).numlumps; // LittleLong = identity (LE)
    let infotableofs = (*header).infotableofs;
    // D-WAD-2: the header and every directory entry used to be trusted raw.
    // A huge numlumps made the in-place cleanup loop below lowercase names
    // far past the hunk (an OOB WRITE — the first exploitable step); a bogus
    // infotableofs pointed the directory outside the file. Reject cleanly at
    // load; identical for every well-formed WAD.
    if numlumps < 0
        || infotableofs < 0
        || infotableofs as i64 + numlumps as i64 * size_of::<lumpinfo_t>() as i64 > filesize
    {
        return Err(WadCheckError::CorruptDirectory);
    }
    let lumps = base.offset(infotableofs as isize) as *mut lumpinfo_t;

    let mut i = 0;
    while i < numlumps {
        let lump = lumps.offset(i as isize);
        // filepos/size LittleLong = identity (LE)
        let namep = core::ptr::addr_of_mut!((*lump).name) as *mut c_char;
        // D-WAD-2: each lump must lie inside the file, or consumers reading
        // base+filepos walk past the hunk
        if ((*lump).filepos as i64) < 0
            || ((*lump).size as i64) < 0
            || (*lump).filepos as i64 + (*lump).size as i64 > filesize
        {
            return Err(WadCheckError::LumpOutOfBounds(i));
        }
        w_cleanup_name(namep, namep);
        if (*lump).type_ == TYP_QPIC {
            // D-WAD-2: cross-check the qpic header against the lump bounds —
            // Draw_PicFromWad used to trust width/height and read past the
            // hunk for a truncated/corrupt pic
            let pic = base.offset((*lump).filepos as isize) as *const qpic_t;
            if (*pic).width < 0
                || (*pic).height < 0
                || 8 + (*pic).width as i64 * (*pic).height as i64 > (*lump).size as i64
            {
                return Err(WadCheckError::QpicOverflow { lump_index: i, name: namep });
            }
            SwapPic(base.offset((*lump).filepos as isize) as *mut qpic_t);
        }
        i += 1;
    }

    Ok((numlumps, lumps))
}

#[no_mangle]
pub unsafe extern "C" fn W_LoadWadFile(filename: *const c_char) {
    WAD_BASE = COM_LoadHunkFile(filename) as *mut u8;
    if WAD_BASE.is_null() {
        Sys_Error(c"W_LoadWadFile: couldn't load %s".as_ptr(), filename);
    }

    let filesize = crate::qcommon_fs::com_filesize as i64;
    match w_process_wad(WAD_BASE, filesize) {
        Ok((numlumps, lumps)) => {
            WAD_NUMLUMPS = numlumps;
            WAD_LUMPS = lumps;
        }
        Err(WadCheckError::BadId) => {
            Sys_Error(c"Wad file %s doesn't have WAD2 id\n".as_ptr(), filename);
        }
        Err(WadCheckError::CorruptDirectory) => {
            Sys_Error(c"W_LoadWadFile: corrupt WAD2 directory\n".as_ptr());
        }
        Err(WadCheckError::LumpOutOfBounds(i)) => {
            Sys_Error(c"W_LoadWadFile: lump %i out of file bounds\n".as_ptr(), i);
        }
        Err(WadCheckError::QpicOverflow { name, lump_index }) => {
            Sys_Error(c"W_LoadWadFile: qpic %.16s overflows lump %d\n".as_ptr(), name, lump_index);
        }
    }
}

unsafe fn w_get_lumpinfo(name: *const c_char) -> *mut lumpinfo_t {
    let mut clean = [0 as c_char; 16];
    w_cleanup_name(name, clean.as_mut_ptr());

    let mut i = 0;
    while i < WAD_NUMLUMPS {
        let lump = WAD_LUMPS.offset(i as isize);
        if strcmp(clean.as_ptr(), core::ptr::addr_of!((*lump).name) as *const c_char) == 0 {
            return lump;
        }
        i += 1;
    }
    Sys_Error(c"W_GetLumpinfo: %s not found".as_ptr(), name);
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn W_GetLumpName(name: *const c_char) -> *mut c_void {
    let lump = w_get_lumpinfo(name);
    WAD_BASE.offset((*lump).filepos as isize) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn W_GetLumpNum(num: c_int) -> *mut c_void {
    // D-WAD-1: C checked `num > wad_numlumps`, letting num == wad_numlumps
    // read one lumpinfo past the array (inherited 1996 bug; no in-tree
    // caller). Bound it correctly here.
    if num < 0 || num >= WAD_NUMLUMPS {
        Sys_Error(c"W_GetLumpNum: bad number: %i".as_ptr(), num);
    }
    let lump = WAD_LUMPS.offset(num as isize);
    WAD_BASE.offset((*lump).filepos as isize) as *mut c_void
}

#[cfg(test)]
mod hostile_wad_tests {
    use super::*;

    // WAD2 image builder: header at 0, one qpic lump payload at 12, the
    // directory right after the payload. Mirrors the real gfx.wad layout the
    // engine loads. size = 32-byte lumpinfo_t, header = 12 bytes.
    const LUMPINFO_SIZE: usize = 32;
    const HEADER_SIZE: usize = 12;

    struct LumpSpec {
        name: &'static [u8],   // up to 16 bytes, no NUL needed
        type_: c_char,
        width: c_int,          // used when type_ == TYP_QPIC
        height: c_int,
        payload_len: usize,    // bytes after the qpic header inside the lump
        filepos_override: Option<c_int>,
        size_override: Option<c_int>,
        disksize: c_int,
    }

    struct WadImage {
        // lumpinfo_t/qpic_t reads need 4-byte alignment; the engine loads
        // WADs into the (aligned) hunk, so the fixture mirrors that. u64
        // elements keep every byte at an 8-aligned base.
        aligned: Vec<u64>,
        len: usize,
    }

    impl WadImage {
        fn bytes(&mut self) -> &mut [u8] {
            unsafe {
                std::slice::from_raw_parts_mut(self.aligned.as_mut_ptr() as *mut u8, self.len)
            }
        }

        fn check(&mut self) -> Result<(c_int, *mut lumpinfo_t), WadCheckError> {
            let filesize = self.len as i64;
            unsafe { w_process_wad(self.aligned.as_mut_ptr() as *mut u8, filesize) }
        }

        fn build(
            numlumps_override: Option<c_int>,
            infotableofs_override: Option<c_int>,
            lumps: &[LumpSpec],
        ) -> WadImage {
            let mut img: Vec<u8> = Vec::new();
            img.extend_from_slice(b"WAD2");
            // real WAD2 files keep the directory 4-aligned (the loader casts
            // it to lumpinfo_t); decide the padded offset BEFORE writing the
            // header so infotableofs matches where the directory actually lands
            let dir_ofs = (HEADER_SIZE
                + lumps
                    .iter()
                    .map(|l| 8 + l.payload_len)
                    .sum::<usize>()
                + 3)
                & !3;
            let numlumps = numlumps_override.unwrap_or(lumps.len() as c_int);
            img.extend_from_slice(&numlumps.to_le_bytes());
            img.extend_from_slice(&(infotableofs_override.unwrap_or(dir_ofs as c_int)).to_le_bytes());
            for l in lumps {
                if l.type_ == TYP_QPIC {
                    img.extend_from_slice(&l.width.to_le_bytes());
                    img.extend_from_slice(&l.height.to_le_bytes());
                }
                img.extend(std::iter::repeat(0u8).take(l.payload_len));
            }
            // pad the payload area exactly to the directory offset
            img.extend(std::iter::repeat(0u8).take(dir_ofs - img.len()));
            for l in lumps {
                let filepos = l.filepos_override.unwrap_or(HEADER_SIZE as c_int);
                let size = l.size_override.unwrap_or((8 + l.payload_len) as c_int);
                img.extend_from_slice(&filepos.to_le_bytes());
                img.extend_from_slice(&l.disksize.to_le_bytes());
                img.extend_from_slice(&size.to_le_bytes());
                img.push(l.type_ as u8);
                img.push(0); // compression
                img.push(0);
                img.push(0);
                let mut name = [0u8; 16];
                for (i, b) in l.name.iter().enumerate() {
                    name[i] = *b;
                }
                img.extend_from_slice(&name);
            }
            let len = img.len();
            let mut aligned = vec![0u64; (len + 7) / 8];
            unsafe {
                std::slice::from_raw_parts_mut(aligned.as_mut_ptr() as *mut u8, len)
                    .copy_from_slice(&img);
            }
            WadImage { aligned, len }
        }
    }

    fn colormap_lump(payload_len: usize) -> LumpSpec {
        LumpSpec {
            name: b"COLORMAP",
            type_: TYP_QPIC,
            width: 2,
            height: 1,
            payload_len,
            filepos_override: None,
            size_override: None,
            disksize: (8 + payload_len) as c_int,
        }
    }

    #[test]
    fn well_formed_wad_loads_and_cleans_names() {
        let mut w = WadImage::build(None, None, &[colormap_lump(2)]);
        let r = w.check();
        match r {
            Ok((numlumps, lumps)) => {
                assert_eq!(numlumps, 1);
                unsafe {
                    assert_eq!((*lumps).type_, TYP_QPIC);
                    // in-place cleanup lowercased the name
                    let name = core::ptr::addr_of!((*lumps).name);
                    assert_eq!((*name)[0], b'c' as c_char);
                    assert_eq!((*name)[7], b'p' as c_char);
                    assert_eq!((*name)[8], 0);
                }
            }
            Err(_) => panic!("well-formed WAD2 must load"),
        }
    }

    #[test]
    fn bad_id_rejected() {
        let mut w = WadImage::build(None, None, &[colormap_lump(2)]);
        w.bytes()[0] = b'X';
        assert!(matches!(w.check(), Err(WadCheckError::BadId)));
    }

    #[test]
    fn huge_numlumps_rejected_before_name_cleanup() {
        // the original D-WAD-2 OOB WRITE: numlumps = i32::MAX made the
        // cleanup loop lowercase memory far past the hunk. The directory
        // bounds check must reject it before any lump is touched.
        let mut w = WadImage::build(Some(c_int::MAX), None, &[colormap_lump(2)]);
        assert!(matches!(w.check(), Err(WadCheckError::CorruptDirectory)));
    }

    #[test]
    fn negative_numlumps_rejected() {
        let mut w = WadImage::build(Some(-1), None, &[]);
        assert!(matches!(w.check(), Err(WadCheckError::CorruptDirectory)));
    }

    #[test]
    fn directory_past_file_rejected() {
        let mut w = WadImage::build(None, Some(1 << 30), &[colormap_lump(2)]);
        assert!(matches!(w.check(), Err(WadCheckError::CorruptDirectory)));
    }

    #[test]
    fn lump_past_file_rejected() {
        let mut l = colormap_lump(2);
        l.size_override = Some(1 << 20); // filepos+size > filesize
        let mut w = WadImage::build(None, None, &[l]);
        assert!(matches!(w.check(), Err(WadCheckError::LumpOutOfBounds(0))));
    }

    #[test]
    fn negative_filepos_rejected() {
        let mut l = colormap_lump(2);
        l.filepos_override = Some(-5);
        let mut w = WadImage::build(None, None, &[l]);
        assert!(matches!(w.check(), Err(WadCheckError::LumpOutOfBounds(0))));
    }

    #[test]
    fn truncated_qpic_rejected() {
        // header says 2x100 but the lump only holds 8+2 bytes
        let mut l = colormap_lump(2);
        l.height = 100;
        let mut w = WadImage::build(None, None, &[l]);
        match w.check() {
            Err(WadCheckError::QpicOverflow { lump_index: 0, .. }) => {}
            other => panic!("expected QpicOverflow, got {other:?}"),
        }
    }

    #[test]
    fn negative_qpic_dimensions_rejected() {
        let mut l = colormap_lump(2);
        l.width = -1;
        let mut w = WadImage::build(None, None, &[l]);
        assert!(matches!(w.check(), Err(WadCheckError::QpicOverflow { .. })));
    }

    #[test]
    fn second_lump_index_reported() {
        // two lumps: the first clean, the second past the file -> index 1
        let good = colormap_lump(2);
        let mut bad = colormap_lump(2);
        bad.name = b"BADMOUTH";
        bad.size_override = Some(1 << 20);
        let mut w = WadImage::build(None, None, &[good, bad]);
        assert!(matches!(w.check(), Err(WadCheckError::LumpOutOfBounds(1))));
    }
}
