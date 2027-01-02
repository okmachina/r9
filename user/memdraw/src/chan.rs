//! Image channel descriptors, translated from
//! `sys/src/libdraw/chan.c` and the descriptor macros and constants
//! in `sys/include/draw.h`.
//!
//! A channel descriptor packs up to four (type, nbits) bytes; the
//! first channel named in a `CHANn(...)` descriptor occupies the
//! most significant byte. `chantostr`/`strtochan` convert to and
//! from the textual form (`"r8g8b8a8"`), used by the draw protocol.

use alloc::string::String;

/// Channel types (`enum { CRed, CGreen, ... }` in draw.h).
pub const CRED: u32 = 0;
pub const CGREEN: u32 = 1;
pub const CBLUE: u32 = 2;
pub const CGREY: u32 = 3;
pub const CALPHA: u32 = 4;
pub const CMAP: u32 = 5;
pub const CIGNORE: u32 = 6;
pub const NCHAN: u32 = 7;

/// `__DC(type, nbits)`.
pub const fn dc(ctype: u32, nbits: u32) -> u32 {
    ((ctype & 15) << 4) | (nbits & 15)
}

/// `NBITS(c)`: bit width of the least significant descriptor byte.
pub const fn nbits(c: u32) -> u32 {
    c & 15
}

/// `TYPE(c)`: channel type of the least significant descriptor byte.
pub const fn ctype(c: u32) -> u32 {
    (c >> 4) & 15
}

/// `CHAN1(a, b)`.
pub const fn chan1(a: u32, b: u32) -> u32 {
    dc(a, b)
}

/// `CHAN2(a, b, c, d)`.
pub const fn chan2(a: u32, b: u32, c: u32, d: u32) -> u32 {
    (chan1(a, b) << 8) | dc(c, d)
}

/// `CHAN3(a, b, c, d, e, f)`.
pub const fn chan3(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32) -> u32 {
    (chan2(a, b, c, d) << 8) | dc(e, f)
}

/// `CHAN4(a, b, c, d, e, f, g, h)`.
#[allow(clippy::too_many_arguments)]
pub const fn chan4(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32) -> u32 {
    (chan3(a, b, c, d, e, f) << 8) | dc(g, h)
}

/// Named channel descriptors from draw.h.
pub const GREY1: u32 = chan1(CGREY, 1);
pub const GREY2: u32 = chan1(CGREY, 2);
pub const GREY4: u32 = chan1(CGREY, 4);
pub const GREY8: u32 = chan1(CGREY, 8);
pub const CMAP8: u32 = chan1(CMAP, 8);
pub const RGB15: u32 = chan4(CIGNORE, 1, CRED, 5, CGREEN, 5, CBLUE, 5);
pub const RGB16: u32 = chan3(CRED, 5, CGREEN, 6, CBLUE, 5);
pub const RGB24: u32 = chan3(CRED, 8, CGREEN, 8, CBLUE, 8);
pub const RGBA32: u32 = chan4(CRED, 8, CGREEN, 8, CBLUE, 8, CALPHA, 8);
pub const ARGB32: u32 = chan4(CALPHA, 8, CRED, 8, CGREEN, 8, CBLUE, 8);
pub const XRGB32: u32 = chan4(CIGNORE, 8, CRED, 8, CGREEN, 8, CBLUE, 8);
pub const BGR24: u32 = chan3(CBLUE, 8, CGREEN, 8, CRED, 8);
pub const ABGR32: u32 = chan4(CALPHA, 8, CBLUE, 8, CGREEN, 8, CRED, 8);
pub const XBGR32: u32 = chan4(CIGNORE, 8, CBLUE, 8, CGREEN, 8, CRED, 8);

const CHANNAMES: &[u8; 7] = b"rgbkamx";

/// `chantodepth(c)`: total bits per pixel for a descriptor, or 0 if
/// the descriptor is invalid. Upstream returns `int`; 0 is its error
/// value, preserved here.
pub fn chantodepth(mut c: u32) -> u32 {
    let mut n = 0u32;
    while c != 0 {
        if ctype(c) >= NCHAN || nbits(c) > 8 || nbits(c) == 0 {
            return 0;
        }
        n += nbits(c);
        c >>= 8;
    }
    if n == 0 || (n > 8 && n % 8 != 0) || (n < 8 && 8 % n != 0) {
        return 0;
    }
    n
}

/// `chantostr(buf, cc)`: the textual form of a descriptor, or `None`
/// where upstream returns `nil` (invalid descriptor).
pub fn chantostr(cc: u32) -> Option<String> {
    if chantodepth(cc) == 0 {
        return None;
    }
    // Reverse the descriptor so the string comes out in order.
    let mut rc = 0u32;
    let mut c = cc;
    while c != 0 {
        rc = (rc << 8) | (c & 0xFF);
        c >>= 8;
    }
    let mut s = String::new();
    let mut c = rc;
    while c != 0 {
        s.push(CHANNAMES[ctype(c) as usize] as char);
        s.push(char::from(b'0' + nbits(c) as u8));
        c >>= 8;
    }
    Some(s)
}

fn is_space(b: u8) -> bool {
    // Upstream's local isspace: space, tab, CR, LF (not VT/FF).
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// `strtochan(s)`: parse a textual descriptor; 0 if invalid, as
/// upstream. Upstream takes a NUL-terminated string; here the whole
/// slice is the string, and parsing stops at the first space byte,
/// as upstream.
pub fn strtochan(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() && is_space(bytes[p]) {
        p += 1;
    }
    let mut c = 0u32;
    let mut d = 0u32;
    while p < bytes.len() && !is_space(bytes[p]) {
        let Some(t) = CHANNAMES.iter().position(|&n| n == bytes[p]) else {
            return 0;
        };
        if p + 1 >= bytes.len() || !bytes[p + 1].is_ascii_digit() {
            return 0;
        }
        let n = u32::from(bytes[p + 1] - b'0');
        d += n;
        c = (c << 8) | dc(t as u32, n);
        p += 2;
    }
    if d == 0 || (d > 8 && d % 8 != 0) || (d < 8 && 8 % d != 0) {
        return 0;
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depths() {
        assert_eq!(chantodepth(GREY1), 1);
        assert_eq!(chantodepth(GREY2), 2);
        assert_eq!(chantodepth(GREY4), 4);
        assert_eq!(chantodepth(GREY8), 8);
        assert_eq!(chantodepth(CMAP8), 8);
        assert_eq!(chantodepth(RGB15), 16);
        assert_eq!(chantodepth(RGB16), 16);
        assert_eq!(chantodepth(RGB24), 24);
        assert_eq!(chantodepth(RGBA32), 32);
        assert_eq!(chantodepth(0), 0);
        // A 7-bit channel and a 12-bit total are both invalid.
        assert_eq!(chantodepth(chan1(CGREY, 7)), 0);
        assert_eq!(chantodepth(chan2(CRED, 6, CGREEN, 6)), 0);
        // Channel type out of range.
        assert_eq!(chantodepth(dc(9, 8)), 0);
    }

    #[test]
    fn roundtrip_named_formats() {
        for (chan, name) in [
            (GREY1, "k1"),
            (GREY8, "k8"),
            (CMAP8, "m8"),
            (RGB15, "x1r5g5b5"),
            (RGB16, "r5g6b5"),
            (RGB24, "r8g8b8"),
            (RGBA32, "r8g8b8a8"),
            (ARGB32, "a8r8g8b8"),
            (XRGB32, "x8r8g8b8"),
            (BGR24, "b8g8r8"),
            (ABGR32, "a8b8g8r8"),
            (XBGR32, "x8b8g8r8"),
        ] {
            assert_eq!(chantostr(chan).as_deref(), Some(name), "chantostr {name}");
            assert_eq!(strtochan(name), chan, "strtochan {name}");
        }
    }

    #[test]
    fn strtochan_rejects_garbage() {
        assert_eq!(strtochan(""), 0);
        assert_eq!(strtochan("z8"), 0);
        assert_eq!(strtochan("r"), 0);
        assert_eq!(strtochan("r9"), 0);
        assert_eq!(strtochan("  r8g8b8"), RGB24);
        assert_eq!(strtochan("r8g8b8 "), RGB24);
    }
}
