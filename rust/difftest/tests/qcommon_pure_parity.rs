//! Differential parity for qcommon.c's Q_atoi / Q_atof: cref/qcommon_pure_ref.c
//! vs quakecore::qcommon_pure. Random number-ish strings (signs, 0x hex, 'char,
//! decimals with fractions, garbage, embedded high bytes) must parse identically.

use quakecore::qcommon_pure as qp;
use std::ffi::c_char;

extern "C" {
    fn qcref_atoi(s: *const c_char) -> i32;
    fn qcref_atof(s: *const c_char) -> f32;
}

struct Rng(u64);
impl Rng {
    fn new(s: u64) -> Self {
        Rng(s)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

// charset biased toward parser-relevant bytes (digits, sign, hex, dot, quote)
const CHARSET: &[u8] = b"0123456789-+.xX'abcdefABCDEF0123456789 zZ\x80\xff";

#[test]
fn q_atoi_atof_parity() {
    let mut rng = Rng::new(0xA70_1_A70F);
    for _ in 0..400_000 {
        let len = (rng.next() % 13) as usize;
        let mut s: Vec<u8> = (0..len)
            .map(|_| CHARSET[(rng.next() % CHARSET.len() as u64) as usize])
            .collect();
        s.push(0); // NUL terminator

        let ci = unsafe { qcref_atoi(s.as_ptr() as *const c_char) };
        let ri = qp::q_atoi(&s);
        assert_eq!(ci, ri, "Q_atoi {:?}", String::from_utf8_lossy(&s));

        let cf = unsafe { qcref_atof(s.as_ptr() as *const c_char) };
        let rf = qp::q_atof(&s);
        assert_eq!(cf.to_bits(), rf.to_bits(), "Q_atof {:?} -> c {cf} r {rf}", String::from_utf8_lossy(&s));
    }
}

extern "C" {
    fn qcref_skip_path(s: *const c_char) -> i32;
    fn qcref_strip_extension(s: *const c_char, out: *mut c_char);
    fn qcref_file_extension(s: *const c_char, out: *mut c_char);
}

// path-ish charset: letters, digits, separators, dots + a couple high bytes
const PCHARS: &[u8] = b"abcXYZ012/./.foo_bar-/.\x80\xff";

#[test]
fn com_path_utils_parity() {
    let mut rng = Rng::new(0x9A7_4_C0DE);
    for _ in 0..300_000 {
        let len = (rng.next() % 17) as usize;
        let mut s: Vec<u8> = (0..len)
            .map(|_| PCHARS[(rng.next() % PCHARS.len() as u64) as usize])
            .collect();
        s.push(0);

        // COM_SkipPath -> offset
        let c_off = unsafe { qcref_skip_path(s.as_ptr() as *const c_char) };
        let r_off = qp::com_skip_path(&s);
        assert_eq!(c_off as usize, r_off, "skip_path {:?}", String::from_utf8_lossy(&s));

        // COM_StripExtension -> out buffer
        let mut oc = vec![0u8; len + 8];
        let mut or = vec![0u8; len + 8];
        unsafe { qcref_strip_extension(s.as_ptr() as *const c_char, oc.as_mut_ptr() as *mut c_char) };
        qp::com_strip_extension(&s, &mut or);
        assert_eq!(oc, or, "strip_extension {:?}", String::from_utf8_lossy(&s));

        // COM_FileExtension -> 8-byte buffer
        let mut ec = [0u8; 8];
        unsafe { qcref_file_extension(s.as_ptr() as *const c_char, ec.as_mut_ptr() as *mut c_char) };
        let er = qp::com_file_extension(&s);
        assert_eq!(ec, er, "file_extension {:?}", String::from_utf8_lossy(&s));
    }
}

extern "C" {
    fn qcref_default_extension(path: *const c_char, ext: *const c_char, out: *mut c_char);
}

#[test]
fn com_default_extension_parity() {
    let mut rng = Rng::new(0xDE_F_E_77);
    for _ in 0..300_000 {
        // non-empty path (the C reads path[-1] on empty); path-ish bytes
        let plen = (rng.next() % 16 + 1) as usize;
        let mut path: Vec<u8> = (0..plen).map(|_| PCHARS[(rng.next() % PCHARS.len() as u64) as usize]).filter(|&b| b != 0).collect();
        if path.is_empty() { path.push(b'a'); }
        path.push(0);
        let ext: Vec<u8> = {
            let mut e: Vec<u8> = b".xyz".to_vec();
            // sometimes a fuzzed ext
            if rng.next() % 2 == 0 { e = (0..(rng.next() % 5 + 1) as usize).map(|_| PCHARS[(rng.next() % PCHARS.len() as u64) as usize]).filter(|&b| b != 0).collect(); }
            e.push(0);
            e
        };
        let cap = path.len() + ext.len() + 8;
        let mut oc = vec![0u8; cap];
        let mut or = vec![0u8; cap];
        unsafe { qcref_default_extension(path.as_ptr() as *const c_char, ext.as_ptr() as *const c_char, oc.as_mut_ptr() as *mut c_char) };
        qp::com_default_extension(&path, &ext, &mut or);
        assert_eq!(oc, or, "path {:?} ext {:?}", String::from_utf8_lossy(&path), String::from_utf8_lossy(&ext));
    }
}

extern "C" {
    fn qcref_file_base(s: *const c_char, out: *mut c_char);
}

#[test]
fn com_file_base_parity() {
    // well-formed paths only: prefix '/' middle '.' suffix, alnum parts (no '.'/'/'
    // in the parts) so there is always a '/' before the last '.' (the C over-reads
    // otherwise). Exercises the base extraction + the "?model?" short case.
    const ALNUM: &[u8] = b"abcXYZ0129_-";
    let mut rng = Rng::new(0xF11E_BA5E);
    for _ in 0..300_000 {
        let part = |rng: &mut Rng, lo: usize, hi: usize| -> Vec<u8> {
            let n = lo + (rng.next() as usize % (hi - lo + 1));
            (0..n).map(|_| ALNUM[(rng.next() % ALNUM.len() as u64) as usize]).collect()
        };
        let mut s = part(&mut rng, 1, 6);
        s.push(b'/');
        s.extend(part(&mut rng, 0, 6));
        s.push(b'.');
        s.extend(part(&mut rng, 0, 4));
        s.push(0);

        let mut oc = vec![0u8; s.len() + 8];
        let mut or = vec![0u8; s.len() + 8];
        unsafe { qcref_file_base(s.as_ptr() as *const c_char, oc.as_mut_ptr() as *mut c_char) };
        qp::com_file_base(&s, &mut or);
        assert_eq!(oc, or, "file_base {:?}", String::from_utf8_lossy(&s));
    }
}

extern "C" {
    fn comparse_ref(data: *const c_char, out: *mut c_char) -> i32;
}

// charset biased toward COM_Parse's branches: whitespace, quote, // comment,
// single-char delimiters, words, and high bytes (signed-char → word terminators)
const PARSE_CHARSET: &[u8] = b"abcXYZ09 {}():'\"/\n\t .\x80\xfe\xff";

/// COM_Parse — the script tokenizer — must tokenize identically: the new offset,
/// and the com_token bytes, across whitespace/comment/quote/single/word paths.
#[test]
fn com_parse_parity() {
    let mut rng = Rng::new(0x0C0_3A5E_1);
    for _ in 0..300_000 {
        let n = (rng.next() % 180) as usize; // tokens stay well under the 1024 buffer
        let input: Vec<u8> = (0..n)
            .map(|_| PARSE_CHARSET[(rng.next() as usize) % PARSE_CHARSET.len()])
            .collect();
        let mut cinput = input.clone();
        cinput.push(0); // C needs NUL-termination; charset has no embedded NUL

        let mut out_c = vec![0u8; 1024];
        let mut out_r = vec![0u8; 1024];
        let off_c = unsafe { comparse_ref(cinput.as_ptr() as *const c_char, out_c.as_mut_ptr() as *mut c_char) };
        match qp::com_parse(&input, 0, &mut out_r) {
            None => assert_eq!(off_c, -1, "None vs off {off_c} for {input:?}"),
            Some(p) => {
                assert_eq!(off_c, p as i32, "offset for {input:?}");
                assert_eq!(out_c, out_r, "token for {input:?}");
            }
        }
    }
}

extern "C" {
    fn qcref_strcmp(s1: *const c_char, s2: *const c_char) -> i32;
    fn qcref_strncmp(s1: *const c_char, s2: *const c_char, count: i32) -> i32;
    fn qcref_strncasecmp(s1: *const c_char, s2: *const c_char, n: i32) -> i32;
}

const CMP_CHARSET: &[u8] = b"abABcdCD12 /.\x80\xff";

/// Q_strcmp/strncmp/strncasecmp (equal=0 / differ=-1 semantics, case-fold, signed
/// char) must match — s2 is biased to share a prefix with s1 to hit equal + differ.
#[test]
fn strcmp_parity() {
    let mut rng = Rng::new(0x57_7C03_19);
    for _ in 0..300_000 {
        let pick = |r: u64| CMP_CHARSET[(r as usize) % CMP_CHARSET.len()];
        let n1 = (rng.next() % 12) as usize;
        let mut s1: Vec<u8> = (0..n1).map(|_| pick(rng.next())).collect();
        let mut s2: Vec<u8> = if rng.next() & 1 == 0 {
            let mut t = s1.clone();
            if !t.is_empty() && rng.next() & 1 == 0 {
                let k = (rng.next() as usize) % t.len();
                t[k] = pick(rng.next());
            }
            t
        } else {
            (0..(rng.next() % 12) as usize).map(|_| pick(rng.next())).collect()
        };
        let count = (rng.next() % 14) as i32;
        let s1s = s1.clone();
        let s2s = s2.clone();
        s1.push(0);
        s2.push(0);
        let (c1, c2) = (s1.as_ptr() as *const c_char, s2.as_ptr() as *const c_char);
        assert_eq!(unsafe { qcref_strcmp(c1, c2) }, qp::q_strcmp(&s1s, &s2s), "strcmp");
        assert_eq!(unsafe { qcref_strncmp(c1, c2, count) }, qp::q_strncmp(&s1s, &s2s, count), "strncmp {count}");
        assert_eq!(unsafe { qcref_strncasecmp(c1, c2, count) }, qp::q_strncasecmp(&s1s, &s2s, count), "strncasecmp {count}");
    }
}

extern "C" { fn packref_parse(info: *const u8, n: i32, out: *mut u8); }

/// COM_LoadPackFile's directory parse must be bit-identical on valid (NUL-terminated)
/// names — the bounds-hardening only changes behavior on hostile unterminated names.
#[test]
fn parse_pack_directory_parity() {
    let mut rng = Rng::new(0x9AC_1F_03);
    for _ in 0..100_000 {
        let n = (rng.next() % 8) as usize + 1;
        let mut info = vec![0u8; n * 64];
        for i in 0..n {
            let nl = (rng.next() % 55) as usize; // name len; byte nl stays 0 (NUL)
            for k in 0..nl { info[i*64 + k] = ((rng.next() % 94) as u8) + 33; }
            for k in 56..64 { info[i*64 + k] = (rng.next() & 0xff) as u8; }
        }
        let mut out_c = vec![0u8; n * 72];
        let mut out_r = vec![0u8; n * 72];
        unsafe { packref_parse(info.as_ptr(), n as i32, out_c.as_mut_ptr()); }
        qp::parse_pack_directory(&info, n, &mut out_r);
        assert_eq!(out_c, out_r, "pak dir n={n}");
    }
}
