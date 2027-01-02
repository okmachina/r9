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

/// A validated channel kind. The packed descriptor format is the
/// upstream wire representation and is unchanged: descriptors are
/// still `u32`s built with `dc`/`chan1`..`chan4`, and `ctype` /
/// `nbits` still decode their bytes. This enum is the typed API
/// surface for anything that *interprets* a descriptor, so callers
/// never match on arbitrary numeric discriminants; conversion to
/// and from the packed form happens only at this boundary, checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Channel {
    Red = CRED,
    Green = CGREEN,
    Blue = CBLUE,
    Grey = CGREY,
    Alpha = CALPHA,
    Map = CMAP,
    Ignore = CIGNORE,
}

impl Channel {
    /// Checked conversion from a packed descriptor byte's type
    /// field; `None` for values outside `CRed..CIgnore`.
    pub const fn from_type(t: u32) -> Option<Channel> {
        Some(match t {
            CRED => Channel::Red,
            CGREEN => Channel::Green,
            CBLUE => Channel::Blue,
            CGREY => Channel::Grey,
            CALPHA => Channel::Alpha,
            CMAP => Channel::Map,
            CIGNORE => Channel::Ignore,
            _ => return None,
        })
    }

    /// The packed type field for this channel kind.
    pub const fn to_type(self) -> u32 {
        self as u32
    }

    /// The `chantostr`/`strtochan` name character for this kind.
    pub const fn name_char(self) -> u8 {
        match self {
            Channel::Red => b'r',
            Channel::Green => b'g',
            Channel::Blue => b'b',
            Channel::Grey => b'k',
            Channel::Alpha => b'a',
            Channel::Map => b'm',
            Channel::Ignore => b'x',
        }
    }

    /// The channel kind named by a `strtochan` character, if any.
    fn from_name_char(b: u8) -> Option<Channel> {
        Some(match b {
            b'r' => Channel::Red,
            b'g' => Channel::Green,
            b'b' => Channel::Blue,
            b'k' => Channel::Grey,
            b'a' => Channel::Alpha,
            b'm' => Channel::Map,
            b'x' => Channel::Ignore,
            _ => return None,
        })
    }
}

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

/// `chantodepth(c)`: total bits per pixel for a descriptor, or 0 if
/// the descriptor is invalid. Upstream returns `int`; 0 is its error
/// value, preserved here.
pub fn chantodepth(mut c: u32) -> u32 {
    let mut n = 0u32;
    while c != 0 {
        if Channel::from_type(ctype(c)).is_none() || nbits(c) > 8 || nbits(c) == 0 {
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
        // chantodepth above already validated every type field.
        let kind = Channel::from_type(ctype(c))?;
        s.push(kind.name_char() as char);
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
///
/// Deliberate hardening over upstream (documented divergence):
/// upstream's parser accepts a channel width digit of 0 or 9
/// (`"r0g8"` parses to a 24-bit descriptor, `"r9g7"` to a nonsense
/// one) and silently truncates a fifth channel, because it never
/// re-validates the result with `chantodepth`. Here each width
/// must be in 1..=8, at most four channels are admitted (the
/// packed descriptor's capacity), and the result must round-trip:
/// `chantodepth` of the parsed descriptor must equal the summed
/// widths. Invalid input is 0, never a truncated descriptor.
pub fn strtochan(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() && is_space(bytes[p]) {
        p += 1;
    }
    let mut c = 0u32;
    let mut d = 0u32;
    let mut nchan = 0u32;
    while p < bytes.len() && !is_space(bytes[p]) {
        let Some(kind) = Channel::from_name_char(bytes[p]) else {
            return 0;
        };
        if p + 1 >= bytes.len() || !bytes[p + 1].is_ascii_digit() {
            return 0;
        }
        let n = u32::from(bytes[p + 1] - b'0');
        if !(1..=8).contains(&n) {
            return 0;
        }
        nchan += 1;
        if nchan > 4 {
            return 0;
        }
        d += n;
        c = (c << 8) | dc(kind.to_type(), n);
        p += 2;
    }
    if d == 0 || (d > 8 && d % 8 != 0) || (d < 8 && 8 % d != 0) {
        return 0;
    }
    if chantodepth(c) != d {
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

    #[test]
    fn strtochan_rejects_out_of_range_widths_and_overflow() {
        // Upstream accepted both of these; the hardening documented
        // on strtochan rejects them.
        assert_eq!(strtochan("r0g8"), 0);
        assert_eq!(strtochan("r9g7"), 0);
        assert_eq!(strtochan("k0"), 0);
        // A fifth channel exceeds the packed descriptor's capacity;
        // upstream silently truncated it.
        assert_eq!(strtochan("r8g8b8a8x8"), 0);
        // Widths that sum to a non-viable depth stay rejected.
        assert_eq!(strtochan("r8g8b8a8"), RGBA32);
        assert_eq!(strtochan("r6g6"), 0);
    }

    #[test]
    fn channel_typed_boundary() {
        for (t, kind, name) in [
            (CRED, Channel::Red, b'r'),
            (CGREEN, Channel::Green, b'g'),
            (CBLUE, Channel::Blue, b'b'),
            (CGREY, Channel::Grey, b'k'),
            (CALPHA, Channel::Alpha, b'a'),
            (CMAP, Channel::Map, b'm'),
            (CIGNORE, Channel::Ignore, b'x'),
        ] {
            assert_eq!(Channel::from_type(t), Some(kind));
            assert_eq!(kind.to_type(), t);
            assert_eq!(kind.name_char(), name);
        }
        assert_eq!(Channel::from_type(NCHAN), None);
        assert_eq!(Channel::from_type(15), None);
        // The typed API does not change the packed representation.
        assert_eq!(dc(Channel::Red.to_type(), 8), 0x08);
        assert_eq!(dc(Channel::Alpha.to_type(), 8), 0x48);
        assert_eq!(ctype(RGBA32), CALPHA);
    }
}
