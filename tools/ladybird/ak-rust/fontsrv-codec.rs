// Cleaned from C2Rust 0.22.1 translation of Plan9port fontsrv/main.c,
// pin 5eb5c9fab5b89313c0ccc53e0fe48bddeb9fd33e, MIT license.
// qpath/dostat/xwalk1/xread/packinfo; backend fills actual glyph bytes.
// This module is a scratch portable codec, not a running service.
extern crate alloc;
use alloc::{format, string::ToString, vec::Vec};
use core::num::NonZeroU8;

pub const RANGE_SIZE: u32 = 32;
const RANGE_COUNT: u32 = 0x110000 / RANGE_SIZE;
const KINDS: u64 = 0xf;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Node {
    Root,
    Face { face: u16 },
    Size { face: u16, points: NonZeroU8, antialias: bool },
    Font { face: u16, points: NonZeroU8, antialias: bool },
    Subfont { face: u16, points: NonZeroU8, antialias: bool, range: u32 },
}

impl Node {
    pub fn qpath(self) -> Option<u64> {
        let (kind, face, size, aa, range) = match self {
            Self::Root => (0, 0, 0, false, 0),
            Self::Face { face } => (1, face, 0, false, 0),
            Self::Size { face, points, antialias } => (2, face, points.get(), antialias, 0),
            Self::Font { face, points, antialias } => (3, face, points.get(), antialias, 0),
            Self::Subfont { face, points, antialias, range } => {
                (4, face, points.get(), antialias, range)
            }
        };
        if range >= RANGE_COUNT {
            return None;
        }
        Some(
            kind | u64::from(face) << 4
                | u64::from(size) << 20
                | u64::from(aa) << 28
                | u64::from(range) << 29,
        )
    }

    pub fn from_qpath(path: u64) -> Option<Self> {
        let face = ((path >> 4) & 0xffff) as u16;
        let points = NonZeroU8::new(((path >> 20) & 0xff) as u8);
        let antialias = (path >> 28) & 1 != 0;
        let range = u32::try_from(path >> 29).ok()?;
        let node = match path & KINDS {
            0 => Self::Root,
            1 => Self::Face { face },
            2 => Self::Size { face, points: points?, antialias },
            3 => Self::Font { face, points: points?, antialias },
            4 => Self::Subfont { face, points: points?, antialias, range },
            _ => return None,
        };
        (node.qpath()? == path).then_some(node)
    }
}

pub fn parse_size(name: &str) -> Option<(NonZeroU8, bool)> {
    let (digits, aa) = name.strip_suffix('a').map_or((name, false), |s| (s, true));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let points = NonZeroU8::new(digits.parse().ok()?)?;
    // Canonical paths only, including no aliases via leading zeros.
    (points.get().to_string() == digits).then_some((points, aa))
}

pub fn parse_subfont(name: &str) -> Option<u32> {
    let digits = name.strip_prefix('x')?.strip_suffix(".bit")?;
    if digits.len() != 6
        || !digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let first = u32::from_str_radix(digits, 16).ok()?;
    (first < 0x110000 && first % RANGE_SIZE == 0).then_some(first / RANGE_SIZE)
}

pub fn descriptor(height: u8, ascent: u8, ranges: &[u32]) -> Option<Vec<u8>> {
    use core::fmt::Write;
    if height == 0
        || ascent > height
        || ascent > i8::MAX as u8
        || ranges.iter().any(|r| *r >= RANGE_COUNT)
        || ranges.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return None;
    }
    let mut out = format!("{height:11} {ascent:11}\n");
    for range in ranges {
        let lo = range * RANGE_SIZE;
        let hi = lo + RANGE_SIZE - 1;
        writeln!(&mut out, "0x{lo:06x} 0x{hi:06x} x{lo:06x}.bit").ok()?;
    }
    Some(out.into_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fontchar {
    pub x: u16,
    pub top: u8,
    pub bottom: u8,
    pub left: i8,
    pub width: u8,
}

fn pack_info(chars: &[Fontchar]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(chars.len() * 6);
    for fc in chars {
        bytes.extend_from_slice(&fc.x.to_le_bytes());
        bytes.extend_from_slice(&[fc.top, fc.bottom, fc.left as u8, fc.width]);
    }
    bytes
}

pub fn subfont(
    width: u16,
    height: u8,
    ascent: u8,
    aa: bool,
    bits: &[u8],
    chars: &[Fontchar; 33],
) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || ascent > height
        || ascent > i8::MAX as u8
        || (aa && width % 4 != 0)
        || (!aa && width % 32 != 0)
        || chars[0].x != 0
        || chars.windows(2).any(|pair| pair[0].x > pair[1].x)
        || chars[32].x > width
        || chars[..32].iter().any(|c| c.top > c.bottom || c.bottom > height)
    {
        return None;
    }
    let stride = if aa { usize::from(width) } else { usize::from(width) / 8 };
    if bits.len() != stride.checked_mul(usize::from(height))? {
        return None;
    }
    let chan = if aa { "k8" } else { "k1" };
    let mut out = format!("{chan:>11} {:11} {:11} {width:11} {height:11} ", 0, 0).into_bytes();
    out.extend_from_slice(bits);
    out.extend_from_slice(format!("{RANGE_SIZE:11} {height:11} {ascent:11} ").as_bytes());
    // The original format ignores sentinel fields except its x.
    let mut chars = *chars;
    chars[32] = Fontchar { x: chars[32].x, top: 0, bottom: 0, left: 0, width: 0 };
    out.extend(pack_info(&chars));
    Some(out)
}

pub fn read_at(data: &[u8], offset: u64, count: u32) -> &[u8] {
    let Ok(offset) = usize::try_from(offset) else {
        return &[];
    };
    let Some(rest) = data.get(offset..) else {
        return &[];
    };
    &rest[..rest.len().min(count as usize)]
}
