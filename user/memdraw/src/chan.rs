//! Image channel descriptors, translated from
//! `sys/src/libdraw/chan.c` and the descriptor macros and constants
//! in `sys/include/draw.h`.
//!
//! A channel descriptor packs up to four (type, nbits) bytes; the
//! first channel named in a `CHANn(...)` descriptor occupies the
//! most significant byte. The textual form (`"r8g8b8a8"`) is what
//! the draw protocol carries.
//!
//! Per the typed-interface rule in the repository `AGENTS.md`,
//! the packed `u32` is the *wire representation only*. The domain
//! types are [`ChannelKind`] (a finite semantic choice, so an
//! enum), [`ChannelComponent`] (a kind paired with a validated
//! width) and [`ChannelDescriptor`] (a validated packed
//! descriptor). Raw integers enter and leave only through the
//! checked conversions at this boundary — `TryFrom<u32>`,
//! `FromStr`, `to_wire`/`From<ChannelDescriptor> for u32` and
//! `Display` — which preserve the exact upstream discriminants,
//! packed bit layout and byte order while rejecting invalid,
//! truncated or out-of-range encodings instead of masking them
//! the way the C `__DC`/`CHANn` macros did. There are no public
//! raw constructors to bypass the validation.

use alloc::string::String;
use core::fmt;

/// The error returned when a raw value does not encode a valid
/// channel descriptor: an unknown channel kind, a width outside
/// 1..=8, more than four components, or a total depth the draw
/// protocol cannot represent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InvalidChannelDescriptor;

impl fmt::Display for InvalidChannelDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid channel descriptor")
    }
}

impl core::error::Error for InvalidChannelDescriptor {}

/// A channel kind (`enum { CRed, CGreen, ... }` in draw.h). The
/// discriminants are the upstream wire values, preserved exactly;
/// they are an encoding detail of the boundary conversions, not
/// an API for callers to do arithmetic on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ChannelKind {
    Red = 0,
    Green = 1,
    Blue = 2,
    Grey = 3,
    Alpha = 4,
    Map = 5,
    Ignore = 6,
}

/// Number of channel kinds; the size of the per-kind tables in
/// `memimage`.
pub const NCHAN: usize = 7;

impl ChannelKind {
    /// Every channel kind, in wire order.
    pub const ALL: [ChannelKind; NCHAN] = [
        ChannelKind::Red,
        ChannelKind::Green,
        ChannelKind::Blue,
        ChannelKind::Grey,
        ChannelKind::Alpha,
        ChannelKind::Map,
        ChannelKind::Ignore,
    ];

    /// The packed type field for this kind (the upstream
    /// discriminant).
    pub const fn to_wire(self) -> u32 {
        self as u32
    }

    /// The `chantostr`/`strtochan` name character for this kind.
    pub const fn name_char(self) -> u8 {
        match self {
            ChannelKind::Red => b'r',
            ChannelKind::Green => b'g',
            ChannelKind::Blue => b'b',
            ChannelKind::Grey => b'k',
            ChannelKind::Alpha => b'a',
            ChannelKind::Map => b'm',
            ChannelKind::Ignore => b'x',
        }
    }

    /// The channel kind named by a `strtochan` character, if any.
    fn from_name_char(b: u8) -> Option<ChannelKind> {
        Some(match b {
            b'r' => ChannelKind::Red,
            b'g' => ChannelKind::Green,
            b'b' => ChannelKind::Blue,
            b'k' => ChannelKind::Grey,
            b'a' => ChannelKind::Alpha,
            b'm' => ChannelKind::Map,
            b'x' => ChannelKind::Ignore,
            _ => return None,
        })
    }
}

impl TryFrom<u32> for ChannelKind {
    type Error = InvalidChannelDescriptor;

    /// Checked conversion from a packed descriptor byte's type
    /// field; an error for values outside `CRed..CIgnore`,
    /// including the reserved `NCHAN` value itself.
    fn try_from(t: u32) -> Result<ChannelKind, InvalidChannelDescriptor> {
        Ok(match t {
            0 => ChannelKind::Red,
            1 => ChannelKind::Green,
            2 => ChannelKind::Blue,
            3 => ChannelKind::Grey,
            4 => ChannelKind::Alpha,
            5 => ChannelKind::Map,
            6 => ChannelKind::Ignore,
            _ => return Err(InvalidChannelDescriptor),
        })
    }
}

impl From<ChannelKind> for u32 {
    fn from(kind: ChannelKind) -> u32 {
        kind.to_wire()
    }
}

/// One component of a channel descriptor: a channel kind paired
/// with its bit width, validated to 1..=8 (the range the packed
/// byte and `chantodepth` admit). Construction is the only way to
/// obtain one, so an invalid width is unrepresentable — unlike
/// the C `__DC(type, nbits)` macro, which masked both fields and
/// silently turned e.g. width 24 into width 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelComponent {
    kind: ChannelKind,
    nbits: u32,
}

impl ChannelComponent {
    /// A component of `kind` occupying `nbits` bits, or `None`
    /// unless `nbits` is in 1..=8.
    pub const fn new(kind: ChannelKind, nbits: u32) -> Option<ChannelComponent> {
        if nbits == 0 || nbits > 8 {
            return None;
        }
        Some(ChannelComponent { kind, nbits })
    }

    /// The component's channel kind.
    pub const fn kind(self) -> ChannelKind {
        self.kind
    }

    /// The component's bit width, in 1..=8.
    pub const fn nbits(self) -> u32 {
        self.nbits
    }

    /// The packed descriptor byte for this component:
    /// `(type << 4) | nbits`, upstream's `__DC`.
    const fn to_wire(self) -> u8 {
        ((self.kind.to_wire() << 4) | self.nbits) as u8
    }

    /// The component packed in a descriptor byte, or `None` for
    /// an unknown kind or an out-of-range width. The byte is the
    /// whole input — nothing is masked away.
    fn from_wire(byte: u8) -> Option<ChannelComponent> {
        let kind = ChannelKind::try_from(u32::from(byte >> 4)).ok()?;
        ChannelComponent::new(kind, u32::from(byte & 0xF))
    }
}

/// Compile-time component constructor for the named descriptors
/// below; panics at compile time on an invalid width, which the
/// `new` check makes a programming error, never a runtime input.
const fn comp(kind: ChannelKind, nbits: u32) -> ChannelComponent {
    match ChannelComponent::new(kind, nbits) {
        Some(c) => c,
        None => panic!("invalid channel component width"),
    }
}

/// Compile-time descriptor constructor for the named descriptors
/// below; panics at compile time on an invalid combination.
const fn descriptor(parts: &[ChannelComponent]) -> ChannelDescriptor {
    match ChannelDescriptor::from_components(parts) {
        Some(d) => d,
        None => panic!("invalid channel descriptor"),
    }
}

/// A validated channel descriptor: up to four components whose
/// total depth the draw protocol can represent (the
/// `chantodepth` rules). The packed `u32` is private and only
/// ever holds a value that passed validation, so every
/// `ChannelDescriptor` in existence is decodable; the raw form
/// crosses the boundary only through `TryFrom<u32>` (decode),
/// `to_wire`/`From` (encode), `FromStr` and `Display` (the
/// textual protocol form).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelDescriptor(u32);

impl ChannelDescriptor {
    /// A descriptor from typed components, in naming order (the
    /// first component occupies the most significant byte), or
    /// `None` unless there are 1..=4 components whose widths sum
    /// to a representable depth.
    pub const fn from_components(parts: &[ChannelComponent]) -> Option<ChannelDescriptor> {
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut wire = 0u32;
        let mut total = 0u32;
        let mut i = 0;
        while i < parts.len() {
            wire = (wire << 8) | parts[i].to_wire() as u32;
            total += parts[i].nbits();
            i += 1;
        }
        if !depth_is_representable(total) {
            return None;
        }
        Some(ChannelDescriptor(wire))
    }

    /// The packed wire form of this descriptor, unchanged from
    /// upstream's `CHANn(...)` values.
    pub const fn to_wire(self) -> u32 {
        self.0
    }

    /// `chantodepth(c)`: total bits per pixel. Always in 1..=32
    /// and representable, by construction.
    pub const fn depth(self) -> u32 {
        let mut total = 0u32;
        let mut rest = self.0;
        while rest != 0 {
            total += rest & 0xF;
            rest >>= 8;
        }
        total
    }

    /// The number of components, in 1..=4.
    pub const fn len(self) -> usize {
        let mut n = 0usize;
        let mut rest = self.0;
        while rest != 0 {
            n += 1;
            rest >>= 8;
        }
        n
    }

    /// Whether the descriptor has no components. Always false —
    /// an empty descriptor is invalid and cannot be constructed —
    /// provided for idiomatic completeness alongside `len`.
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The component at `index` in naming order (0 is the first
    /// named, most significant component), or `None` past the
    /// last component.
    pub fn component(self, index: usize) -> Option<ChannelComponent> {
        let len = self.len();
        if index >= len {
            return None;
        }
        let shift = 8 * (len - 1 - index);
        // The descriptor was validated at construction, so every
        // significant byte decodes.
        Some(
            ChannelComponent::from_wire((self.0 >> shift) as u8)
                .expect("validated descriptor byte"),
        )
    }

    // Named channel descriptors from draw.h, as typed constants.
    // Their wire values are upstream's `CHANn(...)` results,
    // pinned by the tests below.

    /// `GREY1` — `CHAN1(CGREY, 1)`.
    pub const GREY1: ChannelDescriptor = descriptor(&[comp(ChannelKind::Grey, 1)]);
    /// `GREY2` — `CHAN1(CGREY, 2)`.
    pub const GREY2: ChannelDescriptor = descriptor(&[comp(ChannelKind::Grey, 2)]);
    /// `GREY4` — `CHAN1(CGREY, 4)`.
    pub const GREY4: ChannelDescriptor = descriptor(&[comp(ChannelKind::Grey, 4)]);
    /// `GREY8` — `CHAN1(CGREY, 8)`.
    pub const GREY8: ChannelDescriptor = descriptor(&[comp(ChannelKind::Grey, 8)]);
    /// `CMAP8` — `CHAN1(CMAP, 8)`.
    pub const CMAP8: ChannelDescriptor = descriptor(&[comp(ChannelKind::Map, 8)]);
    /// `RGB15` — `CHAN4(CIGNORE, 1, CRED, 5, CGREEN, 5, CBLUE, 5)`.
    pub const RGB15: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Ignore, 1),
        comp(ChannelKind::Red, 5),
        comp(ChannelKind::Green, 5),
        comp(ChannelKind::Blue, 5),
    ]);
    /// `RGB16` — `CHAN3(CRED, 5, CGREEN, 6, CBLUE, 5)`.
    pub const RGB16: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Red, 5),
        comp(ChannelKind::Green, 6),
        comp(ChannelKind::Blue, 5),
    ]);
    /// `RGB24` — `CHAN3(CRED, 8, CGREEN, 8, CBLUE, 8)`.
    pub const RGB24: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Red, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Blue, 8),
    ]);
    /// `RGBA32` — `CHAN4(CRED, 8, CGREEN, 8, CBLUE, 8, CALPHA, 8)`.
    pub const RGBA32: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Red, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Blue, 8),
        comp(ChannelKind::Alpha, 8),
    ]);
    /// `ARGB32` — `CHAN4(CALPHA, 8, CRED, 8, CGREEN, 8, CBLUE, 8)`.
    pub const ARGB32: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Alpha, 8),
        comp(ChannelKind::Red, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Blue, 8),
    ]);
    /// `XRGB32` — `CHAN4(CIGNORE, 8, CRED, 8, CGREEN, 8, CBLUE, 8)`.
    pub const XRGB32: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Ignore, 8),
        comp(ChannelKind::Red, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Blue, 8),
    ]);
    /// `BGR24` — `CHAN3(CBLUE, 8, CGREEN, 8, CRED, 8)`.
    pub const BGR24: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Blue, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Red, 8),
    ]);
    /// `ABGR32` — `CHAN4(CALPHA, 8, CBLUE, 8, CGREEN, 8, CRED, 8)`.
    pub const ABGR32: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Alpha, 8),
        comp(ChannelKind::Blue, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Red, 8),
    ]);
    /// `XBGR32` — `CHAN4(CIGNORE, 8, CBLUE, 8, CGREEN, 8, CRED, 8)`.
    pub const XBGR32: ChannelDescriptor = descriptor(&[
        comp(ChannelKind::Ignore, 8),
        comp(ChannelKind::Blue, 8),
        comp(ChannelKind::Green, 8),
        comp(ChannelKind::Red, 8),
    ]);
}

/// Whether a total depth is one the draw protocol represents:
/// upstream `chantodepth` rejects a total of 0, a total over 8
/// that is not a multiple of 8, and a total under 8 that does not
/// divide 8.
const fn depth_is_representable(total: u32) -> bool {
    total != 0 && (total <= 8 || total % 8 == 0) && (total >= 8 || 8 % total == 0)
}

impl TryFrom<u32> for ChannelDescriptor {
    type Error = InvalidChannelDescriptor;

    /// Decode a packed descriptor from the wire. Every
    /// significant byte must name a known kind with a width in
    /// 1..=8 — including interior bytes, so a zero byte between
    /// nonzero ones is an error, not a terminator — and the
    /// total depth must be representable. Nothing is masked or
    /// truncated: the raw values the C macros silently mangled
    /// (a type field of 16, a width of 24) decode as different
    /// bytes here and fail validation on their own terms.
    fn try_from(wire: u32) -> Result<ChannelDescriptor, InvalidChannelDescriptor> {
        if wire == 0 {
            return Err(InvalidChannelDescriptor);
        }
        let mut total = 0u32;
        let mut rest = wire;
        while rest != 0 {
            let part =
                ChannelComponent::from_wire((rest & 0xFF) as u8).ok_or(InvalidChannelDescriptor)?;
            total += part.nbits();
            rest >>= 8;
        }
        if !depth_is_representable(total) {
            return Err(InvalidChannelDescriptor);
        }
        Ok(ChannelDescriptor(wire))
    }
}

impl From<ChannelDescriptor> for u32 {
    fn from(desc: ChannelDescriptor) -> u32 {
        desc.to_wire()
    }
}

impl fmt::Display for ChannelDescriptor {
    /// The textual form (`chantostr`): e.g. `r8g8b8a8`. Always
    /// succeeds — a descriptor is valid by construction, where
    /// upstream returned `nil` for invalid input.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for i in 0..self.len() {
            let part = self.component(i).expect("component within len");
            write!(f, "{}{}", part.kind().name_char() as char, part.nbits())?;
        }
        Ok(())
    }
}

impl core::str::FromStr for ChannelDescriptor {
    type Err = InvalidChannelDescriptor;

    /// Parse the textual form (`strtochan`); see [`strtochan`]
    /// for the accepted syntax and the hardening divergences.
    fn from_str(s: &str) -> Result<ChannelDescriptor, InvalidChannelDescriptor> {
        strtochan(s).ok_or(InvalidChannelDescriptor)
    }
}

fn is_space(b: u8) -> bool {
    // Upstream's local isspace: space, tab, CR, LF (not VT/FF).
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// `strtochan(s)`: parse a textual descriptor, or `None` if
/// invalid (upstream returns 0, its error value; the typed API
/// has no need of a sentinel). Upstream takes a NUL-terminated
/// string; here the whole slice is the string, and parsing stops
/// at the first space byte, as upstream.
///
/// Deliberate hardening over upstream (documented divergence):
/// upstream's parser accepts a channel width digit of 0 or 9
/// (`"r0g8"` parses to a 24-bit descriptor, `"r9g7"` to a
/// nonsense one) and silently truncates a fifth channel, because
/// it never re-validates the result with `chantodepth`. Here
/// each width must be in 1..=8, at most four channels are
/// admitted (the packed descriptor's capacity), and the summed
/// widths must form a representable depth. Invalid input is
/// `None`, never a truncated or masked descriptor.
pub fn strtochan(s: &str) -> Option<ChannelDescriptor> {
    let bytes = s.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() && is_space(bytes[p]) {
        p += 1;
    }
    let mut parts: [ChannelComponent; 4] = [comp(ChannelKind::Red, 1); 4];
    let mut nparts = 0usize;
    while p < bytes.len() && !is_space(bytes[p]) {
        let kind = ChannelKind::from_name_char(bytes[p])?;
        if p + 1 >= bytes.len() || !bytes[p + 1].is_ascii_digit() {
            return None;
        }
        let part = ChannelComponent::new(kind, u32::from(bytes[p + 1] - b'0'))?;
        if nparts >= parts.len() {
            return None;
        }
        parts[nparts] = part;
        nparts += 1;
        p += 2;
    }
    ChannelDescriptor::from_components(&parts[..nparts])
}

/// `chantostr(cc)`: the textual form of a descriptor, as a
/// convenience over the `Display` implementation.
pub fn chantostr(desc: ChannelDescriptor) -> String {
    alloc::format!("{desc}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn depths() {
        assert_eq!(ChannelDescriptor::GREY1.depth(), 1);
        assert_eq!(ChannelDescriptor::GREY2.depth(), 2);
        assert_eq!(ChannelDescriptor::GREY4.depth(), 4);
        assert_eq!(ChannelDescriptor::GREY8.depth(), 8);
        assert_eq!(ChannelDescriptor::CMAP8.depth(), 8);
        assert_eq!(ChannelDescriptor::RGB15.depth(), 16);
        assert_eq!(ChannelDescriptor::RGB16.depth(), 16);
        assert_eq!(ChannelDescriptor::RGB24.depth(), 24);
        assert_eq!(ChannelDescriptor::RGBA32.depth(), 32);
        // A 7-bit total and a 12-bit total are not representable.
        assert_eq!(ChannelDescriptor::from_components(&[comp(ChannelKind::Grey, 7)]), None);
        assert_eq!(
            ChannelDescriptor::from_components(&[
                comp(ChannelKind::Red, 6),
                comp(ChannelKind::Green, 6),
            ]),
            None
        );
        // Five components exceed the packed capacity.
        assert_eq!(ChannelDescriptor::from_components(&[comp(ChannelKind::Red, 8); 5]), None);
    }

    #[test]
    fn wire_values_unchanged() {
        // The typed API preserves the upstream packed values
        // exactly: GREY1 is CHAN1(CGREY,1) = 0x31, RGBA32 is
        // CHAN4(CRED,8,CGREEN,8,CBLUE,8,CALPHA,8) = 0x08182848.
        assert_eq!(ChannelDescriptor::GREY1.to_wire(), 0x31);
        assert_eq!(ChannelDescriptor::GREY8.to_wire(), 0x38);
        assert_eq!(ChannelDescriptor::CMAP8.to_wire(), 0x58);
        assert_eq!(ChannelDescriptor::RGB15.to_wire(), 0x61_05_15_25);
        assert_eq!(ChannelDescriptor::RGB16.to_wire(), 0x00_05_16_25);
        assert_eq!(ChannelDescriptor::RGBA32.to_wire(), 0x08_18_28_48);
        assert_eq!(u32::from(ChannelDescriptor::RGB24), 0x00_08_18_28);
    }

    #[test]
    fn roundtrip_named_formats() {
        for (chan, name) in [
            (ChannelDescriptor::GREY1, "k1"),
            (ChannelDescriptor::GREY8, "k8"),
            (ChannelDescriptor::CMAP8, "m8"),
            (ChannelDescriptor::RGB15, "x1r5g5b5"),
            (ChannelDescriptor::RGB16, "r5g6b5"),
            (ChannelDescriptor::RGB24, "r8g8b8"),
            (ChannelDescriptor::RGBA32, "r8g8b8a8"),
            (ChannelDescriptor::ARGB32, "a8r8g8b8"),
            (ChannelDescriptor::XRGB32, "x8r8g8b8"),
            (ChannelDescriptor::BGR24, "b8g8r8"),
            (ChannelDescriptor::ABGR32, "a8b8g8r8"),
            (ChannelDescriptor::XBGR32, "x8b8g8r8"),
        ] {
            assert_eq!(chan.to_string(), name, "Display {name}");
            assert_eq!(chantostr(chan), name, "chantostr {name}");
            assert_eq!(strtochan(name), Some(chan), "strtochan {name}");
            assert_eq!(name.parse::<ChannelDescriptor>(), Ok(chan), "FromStr {name}");
            // The packed form round-trips through the checked
            // wire conversion.
            assert_eq!(ChannelDescriptor::try_from(chan.to_wire()), Ok(chan));
        }
    }

    #[test]
    fn strtochan_rejects_garbage() {
        assert_eq!(strtochan(""), None);
        assert_eq!(strtochan("z8"), None);
        assert_eq!(strtochan("r"), None);
        assert_eq!(strtochan("r9"), None);
        assert_eq!(strtochan("  r8g8b8"), Some(ChannelDescriptor::RGB24));
        assert_eq!(strtochan("r8g8b8 "), Some(ChannelDescriptor::RGB24));
        assert_eq!("".parse::<ChannelDescriptor>(), Err(InvalidChannelDescriptor));
    }

    #[test]
    fn strtochan_rejects_out_of_range_widths_and_overflow() {
        // Upstream accepted both of these; the hardening documented
        // on strtochan rejects them.
        assert_eq!(strtochan("r0g8"), None);
        assert_eq!(strtochan("r9g7"), None);
        assert_eq!(strtochan("k0"), None);
        // A fifth channel exceeds the packed descriptor's capacity;
        // upstream silently truncated it.
        assert_eq!(strtochan("r8g8b8a8x8"), None);
        // Widths that sum to a non-viable depth stay rejected.
        assert_eq!(strtochan("r8g8b8a8"), Some(ChannelDescriptor::RGBA32));
        assert_eq!(strtochan("r6g6"), None);
    }

    #[test]
    fn raw_wire_rejects_invalid_encodings() {
        // The values the C macros used to mask into validity are
        // rejected on their own terms now: __DC(16, 8) masked the
        // type to 0 and produced a valid Red8 byte; as a raw
        // descriptor 0x108 is two components (r8, r1) totalling
        // 9 bits, which is not representable.
        assert_eq!(ChannelDescriptor::try_from(0x108), Err(InvalidChannelDescriptor));
        // __DC(CRED, 24) masked the width to 8; a width of 24 is
        // simply not constructible as a component.
        assert_eq!(ChannelComponent::new(ChannelKind::Red, 24), None);
        assert_eq!(ChannelComponent::new(ChannelKind::Red, 0), None);
        assert_eq!(ChannelComponent::new(ChannelKind::Red, 9), None);
        // Unknown and reserved kinds are rejected, including the
        // NCHAN value itself and a kind nibble of 9.
        assert_eq!(ChannelKind::try_from(7), Err(InvalidChannelDescriptor));
        assert_eq!(ChannelKind::try_from(15), Err(InvalidChannelDescriptor));
        assert_eq!(ChannelDescriptor::try_from(0x98), Err(InvalidChannelDescriptor));
        // A zero byte between nonzero bytes is invalid, not a
        // terminator: 0x080008 has an interior 0x00 byte.
        assert_eq!(ChannelDescriptor::try_from(0x080008), Err(InvalidChannelDescriptor));
        // The empty descriptor is invalid.
        assert_eq!(ChannelDescriptor::try_from(0), Err(InvalidChannelDescriptor));
        // A width nibble of 0 or 9+ anywhere is invalid.
        assert_eq!(ChannelDescriptor::try_from(0x30), Err(InvalidChannelDescriptor));
        assert_eq!(ChannelDescriptor::try_from(0x39), Err(InvalidChannelDescriptor));
    }

    #[test]
    fn kind_typed_boundary() {
        for (t, kind, name) in [
            (0, ChannelKind::Red, b'r'),
            (1, ChannelKind::Green, b'g'),
            (2, ChannelKind::Blue, b'b'),
            (3, ChannelKind::Grey, b'k'),
            (4, ChannelKind::Alpha, b'a'),
            (5, ChannelKind::Map, b'm'),
            (6, ChannelKind::Ignore, b'x'),
        ] {
            assert_eq!(ChannelKind::try_from(t), Ok(kind));
            assert_eq!(kind.to_wire(), t);
            assert_eq!(u32::from(kind), t);
            assert_eq!(kind.name_char(), name);
        }
        assert_eq!(ChannelKind::ALL.len(), NCHAN);
        // Components decode in naming order: RGBA32's first named
        // component is Red and its last is Alpha.
        let rgba = ChannelDescriptor::RGBA32;
        assert_eq!(rgba.len(), 4);
        assert!(!rgba.is_empty());
        assert_eq!(rgba.component(0), Some(comp(ChannelKind::Red, 8)));
        assert_eq!(rgba.component(3), Some(comp(ChannelKind::Alpha, 8)));
        assert_eq!(rgba.component(4), None);
    }
}
