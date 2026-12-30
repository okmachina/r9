// First trusted installed face only: no anonymous webfont input, no
// shared HB handle. Borrow the verified native SFNT for each synchronous
// C++ call. All public bytes are produced by the translated classic codec.
extern crate alloc;
use crate::fontsrv_codec::{Fontchar, descriptor, subfont};
use alloc::{string::String, vec::Vec};
use core::{mem::size_of, num::NonZeroU8};

pub const LISTED_SIZES: &[u8] =
    &[4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 28];
const MAX_WIDTH: usize = 2048;
const MAX_HEIGHT: usize = 127;
const MAX_RANGES: usize = 1024;
const MAX_POINTS: u8 = 48;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CInfo {
    x: u16,
    top: u8,
    bottom: u8,
    left: i8,
    width: u8,
}
#[repr(C)]
#[derive(Default)]
struct Metrics {
    width: u16,
    height: u8,
    ascent: u8,
}
const _: () = assert!(size_of::<CInfo>() == 6);
const _: () = assert!(size_of::<Metrics>() == 4);

unsafe extern "C" {
    fn r9_classic_face_info(
        bytes: *const u8,
        len: usize,
        points: u32,
        name: *mut u8,
        name_capacity: u32,
        ranges: *mut u32,
        range_capacity: usize,
        range_count: *mut usize,
        height: *mut u8,
        ascent: *mut u8,
    ) -> bool;
    fn r9_classic_subfont(
        bytes: *const u8,
        len: usize,
        first: u32,
        points: u32,
        aa: bool,
        rgba: *mut u32,
        rgba_capacity: usize,
        bitmap: *mut u8,
        bitmap_capacity: usize,
        info: *mut CInfo,
        info_count: usize,
        metrics: *mut Metrics,
    ) -> bool;
}

pub struct Face<'a> {
    bytes: &'a [u8],
    name: String,
    ranges: Vec<u32>,
}

fn zeroed<T: Clone>(len: usize, zero: T) -> Option<Vec<T>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).ok()?;
    buf.resize(len, zero);
    Some(buf)
}

fn metadata(bytes: &[u8], points: NonZeroU8) -> Option<(String, Vec<u32>, u8, u8)> {
    if points.get() > MAX_POINTS {
        return None;
    }
    let mut name = [0u8; 256];
    let mut ranges = zeroed(MAX_RANGES, 0u32)?;
    let mut count = 0usize;
    let (mut height, mut ascent) = (0u8, 0u8);
    // SAFETY: all buffers are bounded live writable allocations for
    // this call; the readonly font blob does not survive the call.
    let ok = unsafe {
        r9_classic_face_info(
            bytes.as_ptr(),
            bytes.len(),
            points.get().into(),
            name.as_mut_ptr(),
            name.len() as u32,
            ranges.as_mut_ptr(),
            ranges.len(),
            &raw mut count,
            &raw mut height,
            &raw mut ascent,
        )
    };
    if !ok || count == 0 || count > ranges.len() || height == 0 || ascent > height {
        return None;
    }
    let nul = name.iter().position(|b| *b == 0)?;
    let name = core::str::from_utf8(&name[..nul]).ok()?;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return None;
    }
    ranges.truncate(count);
    if ranges[0] != 0
        || ranges.windows(2).any(|pair| pair[0] >= pair[1])
        || ranges.last().is_some_and(|r| *r >= 0x110000 / 32)
    {
        return None;
    }
    Some((String::from(name), ranges, height, ascent))
}

impl<'a> Face<'a> {
    // Caller has validated pinned trusted installed bytes. Never expose
    // this constructor as a remote webfont admission endpoint.
    pub fn installed(bytes: &'a [u8]) -> Option<Self> {
        let (name, ranges, _, _) = metadata(bytes, NonZeroU8::new(12)?)?;
        Some(Self { bytes, name, ranges })
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn ranges(&self) -> &[u32] {
        &self.ranges
    }
    pub fn descriptor(&self, points: NonZeroU8) -> Option<Vec<u8>> {
        let (name, ranges, height, ascent) = metadata(self.bytes, points)?;
        if name != self.name || ranges != self.ranges {
            return None;
        }
        descriptor(height, ascent, &ranges)
    }
    pub fn bitmap(&self, points: NonZeroU8, aa: bool, range: u32) -> Option<Vec<u8>> {
        if points.get() > MAX_POINTS || self.ranges.binary_search(&range).is_err() {
            return None;
        }
        let mut rgba = zeroed(MAX_WIDTH * MAX_HEIGHT, 0u32)?;
        let mut bitmap = zeroed(MAX_WIDTH * MAX_HEIGHT, 0u8)?;
        let mut chars = [CInfo::default(); 33];
        let mut metrics = Metrics::default();
        // SAFETY: actual backend receives only the installed immutable
        // source and bounded distinct writable outputs, no retained ptr.
        let ok = unsafe {
            r9_classic_subfont(
                self.bytes.as_ptr(),
                self.bytes.len(),
                range.checked_mul(32)?,
                points.get().into(),
                aa,
                rgba.as_mut_ptr(),
                rgba.len(),
                bitmap.as_mut_ptr(),
                bitmap.len(),
                chars.as_mut_ptr(),
                chars.len(),
                &raw mut metrics,
            )
        };
        if !ok
            || metrics.width == 0
            || metrics.width as usize > MAX_WIDTH
            || metrics.height == 0
            || metrics.height as usize > MAX_HEIGHT
            || metrics.ascent > metrics.height
        {
            return None;
        }
        let stride = if aa { metrics.width as usize } else { metrics.width as usize / 8 };
        let bits = bitmap.get(..stride.checked_mul(metrics.height as usize)?)?;
        let chars = chars.map(|c| Fontchar {
            x: c.x,
            top: c.top,
            bottom: c.bottom,
            left: c.left,
            width: c.width,
        });
        // Real backend output must obey the same classic descriptor and
        // subfont height/ascent, rather than inventing different metrics.
        let (name, ranges, height, ascent) = metadata(self.bytes, points)?;
        if name != self.name
            || ranges != self.ranges
            || height != metrics.height
            || ascent != metrics.ascent
        {
            return None;
        }
        subfont(metrics.width, metrics.height, metrics.ascent, aa, bits, &chars)
    }
}
