//! Pure leaves extracted from qcommon.c (the non-engine-gated single source of
//! truth, diff-tested in `qcommon_pure_parity`): Q_atoi / Q_atof, Quake's custom
//! string->number parsers (sign, 0x hex, 'char, decimal with fraction). These
//! are the untrusted-input class — they walk a NUL-terminated string; reads are
//! bounds-checked (past the end reads as 0/NUL, where the C would read the
//! terminator and stop), so valid input is bit-identical and garbage can't OOB.

/// `str[i]` as a *signed* char promoted to int (char is signed on the target),
/// or 0 (NUL) past the end.
#[inline]
fn at(s: &[u8], i: usize) -> i32 {
    s.get(i).copied().unwrap_or(0) as i8 as i32
}

/// Length of the NUL-terminated string in `s` (index of the first NUL).
fn strlen(s: &[u8]) -> usize {
    s.iter().position(|&b| b == 0).unwrap_or(s.len())
}

/// `COM_DefaultExtension` — write `path` into `out`, appending `ext` unless
/// `path` already has an extension (a `.` scanning back from the end before a
/// `/` or the start; index 0 is never checked, matching the C). The C's
/// backward scan is bounded by `src != path`, so only an empty `path` (where it
/// would read `path[-1]`) is unsafe — that case appends here.
pub fn com_default_extension(path: &[u8], ext: &[u8], out: &mut [u8]) {
    let plen = strlen(path);
    let elen = strlen(ext);

    let mut has_ext = false;
    if plen > 0 {
        let mut si = plen - 1;
        loop {
            if path[si] == b'/' || si == 0 {
                break; // *src == '/' || src == path -> stop
            }
            if path[si] == b'.' {
                has_ext = true;
                break;
            }
            si -= 1;
        }
    }

    out[..plen].copy_from_slice(&path[..plen]);
    if has_ext {
        out[plen] = 0;
    } else {
        out[plen..plen + elen].copy_from_slice(&ext[..elen]);
        out[plen + elen] = 0;
    }
}

/// `COM_FileBase` — extract the base name (between the last `/` and the last
/// `.`) into `out`, or `"?model?"` if it's too short. The C's `s2` walk scans
/// backward for a `/` with no lower bound — it reads before the string on a path
/// with no `/` before the last `.`; here the scan is clamped to index 0, so such
/// inputs stay in bounds (and won't match the C's over-read, which is why the
/// diff test uses only well-formed `dir/base.ext` paths).
pub fn com_file_base(s: &[u8], out: &mut [u8]) {
    let inlen = strlen(s);
    if inlen == 0 {
        out[..7].copy_from_slice(b"?model?");
        out[7] = 0;
        return;
    }

    let mut si = inlen - 1; // s = last char
    while si != 0 && s[si] != b'.' {
        si -= 1;
    }

    let mut s2: isize = si as isize; // for (s2 = s; *s2 && *s2 != '/'; s2--)
    while s2 >= 0 && s[s2 as usize] != 0 && s[s2 as usize] != b'/' {
        s2 -= 1;
    }

    if si as isize - s2 < 2 {
        out[..7].copy_from_slice(b"?model?");
        out[7] = 0;
    } else {
        let count = (si as isize - 1 - s2) as usize; // s--; then s - s2
        for k in 0..count {
            out[k] = s[(s2 + 1) as usize + k];
        }
        out[count] = 0;
    }
}

/// `COM_SkipPath` — index of the basename: one past the last `/`, or 0.
pub fn com_skip_path(s: &[u8]) -> usize {
    let mut last = 0;
    let mut i = 0;
    while at(s, i) != 0 {
        if at(s, i) == b'/' as i32 {
            last = i + 1;
        }
        i += 1;
    }
    last
}

/// `COM_StripExtension` — copy `s` up to the first `.` (or NUL) into `out`,
/// NUL-terminating it.
pub fn com_strip_extension(s: &[u8], out: &mut [u8]) {
    let mut i = 0;
    let mut o = 0;
    while at(s, i) != 0 && at(s, i) != b'.' as i32 {
        out[o] = s[i];
        o += 1;
        i += 1;
    }
    out[o] = 0;
}

/// `COM_FileExtension` — up to 7 bytes after the first `.` (NUL-terminated in an
/// 8-byte buffer); empty if there is no `.`.
pub fn com_file_extension(s: &[u8]) -> [u8; 8] {
    let mut exten = [0u8; 8];
    let mut i = 0;
    while at(s, i) != 0 && at(s, i) != b'.' as i32 {
        i += 1;
    }
    if at(s, i) == 0 {
        return exten; // no extension -> ""
    }
    i += 1; // skip the '.'
    let mut k = 0;
    while k < 7 && at(s, i) != 0 {
        exten[k] = s[i];
        k += 1;
        i += 1;
    }
    exten[k] = 0;
    exten
}

/// `Q_atoi` — parse an int: optional `-`, then `0x`/`0X` hex, or `'c` char code,
/// or decimal. Stops at the first non-matching byte. Integer overflow wraps (as
/// the C's does).
pub fn q_atoi(s: &[u8]) -> i32 {
    let (mut i, sign): (usize, i32) = if at(s, 0) == b'-' as i32 { (1, -1) } else { (0, 1) };
    let mut val: i32 = 0;

    if at(s, i) == b'0' as i32 && (at(s, i + 1) == b'x' as i32 || at(s, i + 1) == b'X' as i32) {
        i += 2;
        loop {
            let c = at(s, i);
            i += 1;
            if (b'0' as i32..=b'9' as i32).contains(&c) {
                val = (val << 4).wrapping_add(c).wrapping_sub(b'0' as i32);
            } else if (b'a' as i32..=b'f' as i32).contains(&c) {
                val = (val << 4).wrapping_add(c).wrapping_sub(b'a' as i32).wrapping_add(10);
            } else if (b'A' as i32..=b'F' as i32).contains(&c) {
                val = (val << 4).wrapping_add(c).wrapping_sub(b'A' as i32).wrapping_add(10);
            } else {
                return val.wrapping_mul(sign);
            }
        }
    }

    if at(s, i) == b'\'' as i32 {
        return sign.wrapping_mul(at(s, i + 1));
    }

    loop {
        let c = at(s, i);
        i += 1;
        if c < b'0' as i32 || c > b'9' as i32 {
            return val.wrapping_mul(sign);
        }
        val = val.wrapping_mul(10).wrapping_add(c).wrapping_sub(b'0' as i32);
    }
}

/// `Q_atof` — the float counterpart: same sign/hex/char prefixes, then decimal
/// with an optional `.` fraction (the digits accumulate in a double, then divide
/// down by the fractional count). All arithmetic is double, truncated to float on
/// return, with the C's exact left-to-right operation order preserved.
pub fn q_atof(s: &[u8]) -> f32 {
    let (mut i, sign): (usize, i32) = if at(s, 0) == b'-' as i32 { (1, -1) } else { (0, 1) };
    let mut val: f64 = 0.0;

    if at(s, i) == b'0' as i32 && (at(s, i + 1) == b'x' as i32 || at(s, i + 1) == b'X' as i32) {
        i += 2;
        loop {
            let c = at(s, i);
            i += 1;
            if (b'0' as i32..=b'9' as i32).contains(&c) {
                val = val * 16.0 + c as f64 - b'0' as f64;
            } else if (b'a' as i32..=b'f' as i32).contains(&c) {
                val = val * 16.0 + c as f64 - b'a' as f64 + 10.0;
            } else if (b'A' as i32..=b'F' as i32).contains(&c) {
                val = val * 16.0 + c as f64 - b'A' as f64 + 10.0;
            } else {
                return (val * sign as f64) as f32;
            }
        }
    }

    if at(s, i) == b'\'' as i32 {
        return (sign * at(s, i + 1)) as f32;
    }

    let mut decimal: i32 = -1;
    let mut total: i32 = 0;
    loop {
        let c = at(s, i);
        i += 1;
        if c == b'.' as i32 {
            decimal = total;
            continue;
        }
        if c < b'0' as i32 || c > b'9' as i32 {
            break;
        }
        val = val * 10.0 + c as f64 - b'0' as f64;
        total += 1;
    }

    if decimal == -1 {
        return (val * sign as f64) as f32;
    }
    while total > decimal {
        val /= 10.0;
        total -= 1;
    }
    (val * sign as f64) as f32
}

#[inline]
fn is_single(c: i32) -> bool {
    c == b'{' as i32
        || c == b'}' as i32
        || c == b')' as i32
        || c == b'(' as i32
        || c == b'\'' as i32
        || c == b':' as i32
}

/// NUL-terminate `out` at `len`, clamped so an oversized token can't write OOB.
#[inline]
fn term(out: &mut [u8], len: usize) {
    let cap = out.len();
    if len < cap {
        out[len] = 0;
    } else if cap > 0 {
        out[cap - 1] = 0;
    }
}

/// `COM_Parse` — Quake's script tokenizer (`.bsp` entity strings, configs, alias
/// commands). Writes the next token into `out` (the `com_token` buffer) and returns
/// the new index into `data`, or `None` at end of data (the C's `NULL`). `char` is
/// signed on the target, so bytes >= 128 read as negative and count as whitespace /
/// word terminators exactly as the C. Untrusted-input class: the C writes
/// `com_token[len]` with no bound and overflows on a token longer than the buffer;
/// here every write is bounds-checked, so valid input is bit-identical and an
/// oversized token is truncated instead of corrupting memory.
pub fn com_parse(data: &[u8], mut pos: usize, out: &mut [u8]) -> Option<usize> {
    let cap = out.len();
    let mut len = 0usize;
    if cap > 0 {
        out[0] = 0;
    }

    // skip whitespace and `//` comments (the C's `goto skipwhite`)
    let c;
    loop {
        loop {
            let w = at(data, pos);
            if w > b' ' as i32 {
                break;
            }
            if w == 0 {
                return None; // end of data
            }
            pos += 1;
        }
        if at(data, pos) == b'/' as i32 && at(data, pos + 1) == b'/' as i32 {
            while at(data, pos) != 0 && at(data, pos) != b'\n' as i32 {
                pos += 1;
            }
            continue;
        }
        c = at(data, pos);
        break;
    }

    // quoted string
    if c == b'"' as i32 {
        pos += 1;
        loop {
            let ch = at(data, pos);
            pos += 1;
            if ch == b'"' as i32 || ch == 0 {
                term(out, len);
                return Some(pos);
            }
            if len < cap {
                out[len] = ch as u8;
            }
            len += 1;
        }
    }

    // single special character
    if is_single(c) {
        if len < cap {
            out[len] = c as u8;
        }
        len += 1;
        term(out, len);
        return Some(pos + 1);
    }

    // a regular word
    let mut cc = c;
    loop {
        if len < cap {
            out[len] = cc as u8;
        }
        pos += 1;
        len += 1;
        cc = at(data, pos);
        if is_single(cc) || cc <= 32 {
            break;
        }
    }
    term(out, len);
    Some(pos)
}

/// `Q_strcmp` — Quake's custom compare: 0 if equal, -1 at the first differing
/// byte (NOT standard strcmp ordering). Signed-char compare, 0 past the end.
pub fn q_strcmp(s1: &[u8], s2: &[u8]) -> i32 {
    let mut i = 0;
    loop {
        let c1 = at(s1, i);
        let c2 = at(s2, i);
        if c1 != c2 { return -1; }
        if c1 == 0 { return 0; }
        i += 1;
    }
}

/// `Q_strncmp` — like q_strcmp, bounded by `count` (0 if the count runs out first).
pub fn q_strncmp(s1: &[u8], s2: &[u8], mut count: i32) -> i32 {
    let mut i = 0;
    loop {
        let dec = count;
        count -= 1;
        if dec == 0 { return 0; }
        let c1 = at(s1, i);
        let c2 = at(s2, i);
        if c1 != c2 { return -1; }
        if c1 == 0 { return 0; }
        i += 1;
    }
}

/// `Q_strncasecmp` — case-insensitive (a-z folded to A-Z), bounded by `n`. The C
/// reads (and advances) both bytes before the count check, reproduced here.
pub fn q_strncasecmp(s1: &[u8], s2: &[u8], mut n: i32) -> i32 {
    let mut i = 0;
    loop {
        let mut c1 = at(s1, i);
        let mut c2 = at(s2, i);
        i += 1;
        let dec = n;
        n -= 1;
        if dec == 0 { return 0; }
        if c1 != c2 {
            if (b'a' as i32..=b'z' as i32).contains(&c1) { c1 -= b'a' as i32 - b'A' as i32; }
            if (b'a' as i32..=b'z' as i32).contains(&c2) { c2 -= b'a' as i32 - b'A' as i32; }
            if c1 != c2 { return -1; }
        }
        if c1 == 0 { return 0; }
    }
}

/// `COM_LoadPackFile`'s directory parse — the untrusted-input piece. Each on-disk
/// `dpackfile_t` (name[56] + filepos + filelen = 64 bytes) becomes a `packfile_t`
/// (name[64] + filepos + filelen = 72 bytes). The C `strcpy`s the name with no
/// bound, so a malicious pak with an unterminated 56-byte name walks past the
/// field and overflows the 64-byte destination (Hunk corruption). Here the copy is
/// clamped to the source field (56) and the destination (63 + NUL): valid input is
/// bit-identical, a hostile name is truncated. `LittleLong` is identity on the
/// little-endian target, so filepos/filelen copy straight through.
pub fn parse_pack_directory(info: &[u8], numpackfiles: usize, out: &mut [u8]) {
    for i in 0..numpackfiles {
        let src = &info[i * 64..i * 64 + 64];
        let dst = &mut out[i * 72..i * 72 + 72];
        let nlen = src[..56].iter().position(|&b| b == 0).unwrap_or(56).min(63);
        dst[..nlen].copy_from_slice(&src[..nlen]);
        dst[nlen] = 0;
        dst[64..68].copy_from_slice(&src[56..60]);
        dst[68..72].copy_from_slice(&src[60..64]);
    }
}
