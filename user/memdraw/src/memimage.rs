//! `Memimage` allocation, addressing and raw pixel transfer,
//! translated from `sys/src/libmemdraw/alloc.c`, `load.c` and
//! `unload.c`, with scanline sizing from
//! `sys/src/libdraw/bytesperline.c`.
//!
//! Ownership differs from C by design: upstream `Memdata` is a
//! refcounted allocation shared between images, freed by
//! `freememimage` when the count reaches zero. Here each `Memimage`
//! owns its pixel buffer (`allocmemimage` semantics: a fresh,
//! zeroed buffer with refcount 1); shared-data images
//! (`allocmemimaged` over caller data) are a later slice, with the
//! layer work.
//!
//! One deliberate, documented divergence: upstream sizes scanlines
//! in `ulong` words, whose width follows the host C ABI. r9 fixes
//! the image word at 32 bits — the draw protocol's word — matching
//! the frozen 9space surface format (RGBA8888, stride `width*4`,
//! `docs/9space/SURFACE-CONTRACT.md`). All sizing below is in
//! 32-bit words.
//!
//! ## Sizing semantics (hardened, review #483)
//!
//! Upstream's `unitsperline` makes negative coordinates positive
//! and divides with C truncation, which mis-sizes spans whose
//! endpoints are both negative (it ceils the wrong endpoint). The
//! sizing here is the formula's mathematical intent, computed in
//! widened (`i64`) Euclidean arithmetic: the number of units a
//! span touches is `ceil(max*d/unit) - floor(min*d/unit)`, for
//! endpoints of any sign. Independently tested below, including
//! fully negative aligned spans.
//!
//! ## Fail-closed bounds
//!
//! This core will consume draw input arriving over 9P, so no
//! public operation may panic or wrap on adversarial geometry:
//! all sizing and offset arithmetic is checked and widened,
//! allocation is fallible and capped at [`MAX_IMAGE_BYTES`], a
//! `Memimage`'s layout (rectangle, depth, channel tables, scanline
//! width, origin offset) is fixed at allocation — there is no
//! public re-description — and the layout fields are private, so
//! no caller can desynchronise them from the owned storage.
//! Inverted rectangles are rejected; empty rectangles are
//! contained no-ops (see `load`/`unload`).
//!
//! ## Word order is not byte order
//!
//! The per-channel `shift`/`mask`/`nbits` tables index bits from
//! the least significant end of a 32-bit pixel word. Upstream
//! stores that word in host order; r9 stores it little-endian, so
//! for RGBA32 the memory byte order is A, B, G, R (alpha at byte
//! 0, red at byte 3) — **not** the frozen surface contract's
//! R, G, B, A byte stream. Fixing the word at 32 bits says nothing
//! about byte order. A presenter (#422) must convert explicitly
//! between `Memimage` words and presentation bytes; nothing here
//! performs that conversion implicitly.

use alloc::vec::Vec;

use crate::chan::{self, Channel, NCHAN};
use crate::geom::{Point, Rectangle, rect_in_rect};

/// `Frepl`: the image is replicated (tiled).
pub const FREPL: u32 = 1 << 0;
/// `Fsimple`: the image is 1x1.
pub const FSIMPLE: u32 = 1 << 1;
/// `Fgrey`: the image has a grey channel.
pub const FGREY: u32 = 1 << 2;
/// `Falpha`: the image has an explicit alpha channel.
pub const FALPHA: u32 = 1 << 3;
/// `Fcmap`: the image has a colour-map channel.
pub const FCMAP: u32 = 1 << 4;
/// `Fbytes`: every channel is 8 bits wide.
pub const FBYTES: u32 = 1 << 5;

/// Bytes in an image word. See the module comment.
pub const WORDBYTES: i32 = 4;

/// Largest pixel buffer a single `Memimage` may own. A generous
/// bound for any guest image (a 16K×16K RGBA32 frame is 1 GiB of
/// pixels at four times this cap's quarter), small enough that a
/// hostile rectangle cannot force an unbounded allocation before
/// any other validation runs.
pub const MAX_IMAGE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// `chantodepth` rejected the channel descriptor
    /// ("bad channel descriptor").
    BadChannel,
    /// The rectangle is inverted, or has no positive area where
    /// area is required ("bad rectangle").
    BadRectangle,
    /// The rectangle is not contained in the image, or the caller's
    /// buffer is too small; upstream returns -1.
    OutOfBounds,
    /// The geometry is well-formed but its storage would exceed
    /// [`MAX_IMAGE_BYTES`], overflow the addressing arithmetic, or
    /// the allocation itself failed. Upstream would return `nil`
    /// (or, for the overflow cases, silently wrap its `int`
    /// arithmetic — the hardening divergence documented above).
    TooBig,
}

/// `unitsperline(r, d, bitsperunit)` from bytesperline.c, in
/// widened Euclidean arithmetic: `ceil(max*d/unit) -
/// floor(min*d/unit)`. Upstream aborts on a non-positive or
/// over-32 depth ("being called wrong"); depths here always come
/// from `chantodepth`, which only yields 1..=32, and the debug
/// assertion records that contract. Returns `None` for an inverted
/// span or a count that cannot be represented.
fn unitsperline(r: Rectangle, d: i32, bitsperunit: i32) -> Option<i64> {
    debug_assert!((1..=32).contains(&d));
    let d = i64::from(d);
    let unit = i64::from(bitsperunit);
    // ceil(a/unit) = -floor(-a/unit); div_euclid is floor for a
    // positive divisor, for numerators of either sign.
    let hi = -((-(i64::from(r.max.x) * d)).div_euclid(unit));
    let lo = (i64::from(r.min.x) * d).div_euclid(unit);
    let n = hi - lo;
    if n < 0 { None } else { Some(n) }
}

/// `wordsperline(r, d)`: 32-bit words per scanline. See the module
/// comment for the word-size decision. `None` where the count
/// overflows `i32` or the span is inverted.
pub fn wordsperline(r: Rectangle, d: i32) -> Option<i32> {
    i32::try_from(unitsperline(r, d, 8 * WORDBYTES)?).ok()
}

/// `bytesperline(r, d)`: bytes per scanline. `None` where the
/// count overflows `i32` or the span is inverted.
pub fn bytesperline(r: Rectangle, d: i32) -> Option<i32> {
    i32::try_from(unitsperline(r, d, 8)?).ok()
}

/// A memory image (`struct Memimage` in memdraw.h). The colour map
/// (`Memcmap`) is not yet modelled: upstream `allocmemimaged` sets
/// `cmap` to the default map before `memsetchan` runs, so the
/// `Fcmap` branch of `memsetchan` never fires on the allocation
/// path; the map itself arrives with the `cmap.c` slice.
///
/// All layout fields are private and fixed at allocation: the
/// invariant that `depth`, `width`, `zero` and the channel tables
/// describe exactly the owned `data` buffer is maintained by
/// construction, and read access is through the accessors below.
#[derive(Debug)]
pub struct Memimage {
    /// Rectangle in the data area, local coordinates.
    r: Rectangle,
    /// Clipping region.
    clipr: Rectangle,
    /// Bits of storage per pixel.
    depth: i32,
    /// Number of channels.
    nchan: i32,
    /// Channel descriptor.
    chan: u32,
    /// Byte offset such that `data[zero + ...]` addresses (0,0);
    /// negative in general. Widened to `i64` (upstream stores an
    /// `int`); see the fail-closed note in the module comment.
    zero: i64,
    /// Width of one scanline, in 32-bit words.
    width: u32,
    /// `F*` flags.
    flags: u32,
    /// Per-channel-type bit shift, indexed by channel type.
    shift: [i32; NCHAN as usize],
    /// Per-channel-type mask, indexed by channel type.
    mask: [i32; NCHAN as usize],
    /// Per-channel-type bit width, indexed by channel type.
    nbits: [i32; NCHAN as usize],
    /// Pixel data: `width * Dy(r)` words, zeroed at allocation.
    data: Vec<u8>,
}

impl Memimage {
    /// `allocmemimage(r, chan)`: allocate a zeroed image, or fail
    /// where upstream returns `nil` (bad descriptor, bad
    /// rectangle, or allocation failure).
    pub fn alloc(r: Rectangle, chan_desc: u32) -> Result<Memimage, Error> {
        let d = chan::chantodepth(chan_desc);
        if d == 0 {
            return Err(Error::BadChannel);
        }
        // Widened extents: dx()/dy() on the raw i32 coordinates
        // would overflow for spans like (i32::MIN, i32::MAX).
        let dx = i64::from(r.max.x) - i64::from(r.min.x);
        let dy = i64::from(r.max.y) - i64::from(r.min.y);
        if dx <= 0 || dy <= 0 {
            return Err(Error::BadRectangle);
        }
        let l = unitsperline(r, d as i32, 8 * WORDBYTES).ok_or(Error::TooBig)?;
        let nbytes = l
            .checked_mul(dy)
            .and_then(|w| w.checked_mul(i64::from(WORDBYTES)))
            .ok_or(Error::TooBig)?;
        if nbytes < 0 || nbytes > MAX_IMAGE_BYTES as i64 {
            return Err(Error::TooBig);
        }
        let width = u32::try_from(l).map_err(|_| Error::TooBig)?;
        let nbytes = nbytes as usize;
        // Fallible allocation: a hostile rectangle must produce an
        // error, not an abort.
        let mut data = Vec::new();
        data.try_reserve_exact(nbytes).map_err(|_| Error::TooBig)?;
        data.resize(nbytes, 0);
        let mut i = Memimage {
            r,
            clipr: r,
            depth: 0,
            nchan: 0,
            chan: 0,
            zero: 0,
            width,
            flags: 0,
            shift: [0; NCHAN as usize],
            mask: [0; NCHAN as usize],
            nbits: [0; NCHAN as usize],
            data,
        };
        // Upstream: zero = wordsize*l*r.min.y, adjusted by the
        // min.x bit offset, then negated. Widened throughout; the
        // products are bounded by the allocation size and the
        // coordinate range, and i64 holds all of them.
        let mut zero = i64::from(WORDBYTES) * l * i64::from(r.min.y);
        if r.min.x >= 0 {
            zero += (i64::from(r.min.x) * i64::from(d)) / 8;
        } else {
            zero -= (-i64::from(r.min.x) * i64::from(d) + 7) / 8;
        }
        i.zero = -zero;
        i.set_chan(chan_desc)?;
        Ok(i)
    }

    /// `memsetchan(i, chan)`: (re)describe the image's channels,
    /// recomputing depth, flags and the per-type shift/mask/nbits
    /// tables. Upstream's loop walks the descriptor from its least
    /// significant byte, so the last-named channel gets shift 0.
    ///
    /// Private: re-describing an allocated image would invalidate
    /// its storage layout (upstream's `memsetchan` is only ever
    /// called on a fresh image by `allocmemimaged`), so the only
    /// caller is `alloc`. The tables are reset first, so no stale
    /// per-type entry can survive a re-description.
    fn set_chan(&mut self, chan_desc: u32) -> Result<(), Error> {
        let d = chan::chantodepth(chan_desc);
        if d == 0 {
            return Err(Error::BadChannel);
        }
        self.depth = d as i32;
        self.chan = chan_desc;
        self.flags &= !(FGREY | FALPHA | FCMAP | FBYTES);
        self.shift = [0; NCHAN as usize];
        self.mask = [0; NCHAN as usize];
        self.nbits = [0; NCHAN as usize];
        let mut bytes = true;
        let mut cc = chan_desc;
        let mut j = 0i32;
        let mut k = 0i32;
        while cc != 0 {
            let t = chan::ctype(cc);
            let Some(kind) = Channel::from_type(t) else {
                return Err(Error::BadChannel);
            };
            if kind == Channel::Grey {
                self.flags |= FGREY;
            }
            if kind == Channel::Alpha {
                self.flags |= FALPHA;
            }
            if kind == Channel::Map {
                // Upstream sets Fcmap only when the image has no
                // map yet; allocation always installs the default
                // map first (see the struct comment), so the flag
                // is not set on this path.
            }
            let nb = chan::nbits(cc) as i32;
            self.shift[t as usize] = j;
            self.mask[t as usize] = (1 << nb) - 1;
            self.nbits[t as usize] = nb;
            if nb != 8 {
                bytes = false;
            }
            j += nb;
            cc >>= 8;
            k += 1;
        }
        self.nchan = k;
        if bytes {
            self.flags |= FBYTES;
        }
        Ok(())
    }

    /// The image's rectangle in the data area.
    pub fn r(&self) -> Rectangle {
        self.r
    }

    /// The clipping region.
    pub fn clipr(&self) -> Rectangle {
        self.clipr
    }

    /// Bits of storage per pixel.
    pub fn depth(&self) -> i32 {
        self.depth
    }

    /// Number of channels.
    pub fn nchan(&self) -> i32 {
        self.nchan
    }

    /// The channel descriptor.
    pub fn chan(&self) -> u32 {
        self.chan
    }

    /// Width of one scanline, in 32-bit words.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The `F*` flags.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// Per-channel-type bit shift, indexed by channel type.
    pub fn shift(&self) -> &[i32; NCHAN as usize] {
        &self.shift
    }

    /// Per-channel-type mask, indexed by channel type.
    pub fn mask(&self) -> &[i32; NCHAN as usize] {
        &self.mask
    }

    /// Per-channel-type bit width, indexed by channel type.
    pub fn nbits(&self) -> &[i32; NCHAN as usize] {
        &self.nbits
    }

    /// The raw pixel buffer, row-major, `width` words per scanline.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Byte offset of the byte containing point `p`, relative to
    /// the start of the pixel buffer. This is upstream's `byteaddr`
    /// arithmetic (including its round-toward-negative-infinity
    /// handling for sub-byte depths and negative x), widened to
    /// `i64`; the result is an offset rather than a pointer, and
    /// may be negative for points left of the image origin —
    /// callers indexing the buffer must use points inside `r`, as
    /// upstream's callers do.
    pub fn byte_offset(&self, p: Point) -> i64 {
        let mut a = self.zero + i64::from(WORDBYTES) * i64::from(p.y) * i64::from(self.width);
        if self.depth < 8 {
            // We need to always round down, but Rust (like C) rounds
            // toward zero.
            let np = i64::from(8 / self.depth);
            if p.x < 0 {
                a += (i64::from(p.x) - np + 1) / np;
            } else {
                a += i64::from(p.x) / np;
            }
        } else {
            a += i64::from(p.x) * i64::from(self.depth / 8);
        }
        a
    }

    /// Index into `data()` of the byte containing point `p`, if it
    /// falls inside the owned buffer. Only meaningful for points
    /// inside `r`, for which it always succeeds by construction.
    fn byte_index(&self, p: Point) -> Option<usize> {
        usize::try_from(self.byte_offset(p)).ok().filter(|&ix| ix <= self.data.len())
    }

    /// Validate a `load`/`unload` sub-rectangle and compute its
    /// packed row length (bytes) and total byte count: inverted
    /// rectangles are rejected, empty rectangles are contained
    /// no-ops with a zero count, and any other rectangle must be
    /// contained in the image. Extents are computed widened —
    /// `dx()`/`dy()` on the raw coordinates could overflow for a
    /// rectangle contained in an extreme-span image.
    fn subrect_parts(&self, r: Rectangle) -> Result<(usize, usize), Error> {
        if r.min.x > r.max.x || r.min.y > r.max.y {
            return Err(Error::BadRectangle);
        }
        if !rect_in_rect(r, self.r) {
            return Err(Error::OutOfBounds);
        }
        if r.min.x == r.max.x || r.min.y == r.max.y {
            return Ok((0, 0));
        }
        let l = bytesperline(r, self.depth).ok_or(Error::TooBig)?;
        let dy = i64::from(r.max.y) - i64::from(r.min.y);
        let n = i64::from(l).checked_mul(dy).ok_or(Error::TooBig)?;
        let n = usize::try_from(n).map_err(|_| Error::TooBig)?;
        Ok((l as usize, n))
    }

    /// Check that the rows of a validated sub-rectangle, starting
    /// at byte index `q` with packed row length `l`, lie inside
    /// the owned buffer. Provable from the allocation invariants;
    /// checked anyway so no path can index out of bounds.
    fn check_span(&self, q: usize, l: usize, r: Rectangle) -> Result<(), Error> {
        let rows = i64::from(r.max.y) - i64::from(r.min.y);
        if rows <= 0 || l == 0 {
            return Ok(());
        }
        let stride = self.width as usize * WORDBYTES as usize;
        let span = stride
            .checked_mul((rows - 1) as usize)
            .and_then(|s| s.checked_add(l))
            .ok_or(Error::OutOfBounds)?;
        if q.checked_add(span).ok_or(Error::OutOfBounds)? > self.data.len() {
            return Err(Error::OutOfBounds);
        }
        Ok(())
    }

    /// `loadmemimage(i, r, data, ndata)`: copy raw pixels into the
    /// sub-rectangle `r`, preserving bits outside `r` on partially
    /// covered edge bytes for sub-byte depths. Returns the number
    /// of bytes consumed, or `Err` where upstream returns -1.
    /// An empty `r` consumes nothing and succeeds.
    pub fn load(&mut self, r: Rectangle, data: &[u8]) -> Result<usize, Error> {
        let (l, ndata) = self.subrect_parts(r)?;
        if ndata == 0 {
            return Ok(0);
        }
        if data.len() < ndata {
            return Err(Error::OutOfBounds);
        }
        let stride = self.width as usize * WORDBYTES as usize;
        let mut q = self.byte_index(r.min).ok_or(Error::OutOfBounds)?;
        self.check_span(q, l, r)?;
        let mut src = 0usize;
        if self.depth >= 8 {
            for _y in r.min.y..r.max.y {
                self.data[q..q + l].copy_from_slice(&data[src..src + l]);
                q += stride;
                src += l;
            }
            return Ok(ndata);
        }
        let mx = 7 / self.depth;
        let lpart = (r.min.x & mx) * self.depth;
        let rpart = (r.max.x & mx) * self.depth;
        let m: u8 = 0xFF >> lpart;
        if l == 1 {
            // All in one byte.
            let mut mm = m;
            if rpart != 0 {
                mm ^= 0xFF >> rpart;
            }
            for _y in r.min.y..r.max.y {
                self.data[q] ^= (data[src] ^ self.data[q]) & mm;
                q += stride;
                src += 1;
            }
            return Ok(ndata);
        }
        let mr: u8 = 0xFF ^ (0xFF >> rpart);
        for _y in r.min.y..r.max.y {
            if lpart == 0 && rpart == 0 {
                self.data[q..q + l].copy_from_slice(&data[src..src + l]);
            } else if lpart != 0 && rpart == 0 {
                self.data[q] ^= (data[src] ^ self.data[q]) & m;
                if l > 1 {
                    self.data[q + 1..q + l].copy_from_slice(&data[src + 1..src + l]);
                }
            } else if lpart == 0 && rpart != 0 {
                if l > 1 {
                    self.data[q..q + l - 1].copy_from_slice(&data[src..src + l - 1]);
                }
                self.data[q + l - 1] ^= (data[src + l - 1] ^ self.data[q + l - 1]) & mr;
            } else {
                self.data[q] ^= (data[src] ^ self.data[q]) & m;
                if l > 2 {
                    self.data[q + 1..q + l - 1].copy_from_slice(&data[src + 1..src + l - 1]);
                }
                self.data[q + l - 1] ^= (data[src + l - 1] ^ self.data[q + l - 1]) & mr;
            }
            q += stride;
            src += l;
        }
        Ok(ndata)
    }

    /// `unloadmemimage(i, r, data, ndata)`: copy the raw pixels of
    /// sub-rectangle `r` out. Returns the number of bytes written,
    /// or `Err` where upstream returns -1. An empty `r` writes
    /// nothing and succeeds.
    pub fn unload(&self, r: Rectangle, out: &mut [u8]) -> Result<usize, Error> {
        let (l, ndata) = self.subrect_parts(r)?;
        if ndata == 0 {
            return Ok(0);
        }
        if out.len() < ndata {
            return Err(Error::OutOfBounds);
        }
        let stride = self.width as usize * WORDBYTES as usize;
        let mut q = self.byte_index(r.min).ok_or(Error::OutOfBounds)?;
        self.check_span(q, l, r)?;
        let mut dst = 0usize;
        for _y in r.min.y..r.max.y {
            out[dst..dst + l].copy_from_slice(&self.data[q..q + l]);
            q += stride;
            dst += l;
        }
        Ok(ndata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ARGB32, CMAP8, GREY1, GREY4, GREY8, RGB16, RGBA32};
    use crate::geom::{pt, rect};

    #[test]
    fn scanline_sizing() {
        // 32-bit words: ceil(min-adjusted span).
        assert_eq!(wordsperline(rect(0, 0, 10, 1), 32), Some(10));
        assert_eq!(wordsperline(rect(0, 0, 10, 1), 8), Some(3));
        assert_eq!(bytesperline(rect(0, 0, 10, 1), 8), Some(10));
        assert_eq!(bytesperline(rect(0, 0, 10, 1), 1), Some(2));
        // Negative origins size by span, not by max coordinate.
        assert_eq!(wordsperline(rect(-4, 0, 4, 1), 32), Some(8));
        // A span crossing x=0 touches two unit-aligned bytes:
        // pixel -1 lives in byte -1, pixel 0 in byte 0.
        assert_eq!(bytesperline(rect(-1, 0, 1, 1), 4), Some(2));
    }

    #[test]
    fn scanline_sizing_fully_negative_spans() {
        // Review witnesses (#483): upstream's make-positive
        // division ceils the wrong endpoint for spans wholly left
        // of zero. Euclidean floor(min)/ceil(max) is exact.
        assert_eq!(bytesperline(rect(-4, 0, -2, 1), 8), Some(2));
        assert_eq!(wordsperline(rect(-32, 0, -16, 1), 8), Some(4));
        assert_eq!(bytesperline(rect(-8, 0, 0, 1), 8), Some(8));
        assert_eq!(bytesperline(rect(-7, 0, -1, 1), 1), Some(1));
        // Inverted spans have no size.
        assert_eq!(bytesperline(rect(3, 0, 1, 1), 8), None);
    }

    #[test]
    fn load_fully_negative_subrect_exact_fit() {
        // The two-pixel sub-rectangle at x=-4..-2 of a GREY8 image
        // spanning -8..0 takes exactly two bytes; the pixel at
        // x=-2 is outside it and must not be touched (upstream's
        // sizing demanded three bytes and overwrote it).
        let mut i = Memimage::alloc(rect(-8, 0, 0, 1), GREY8).unwrap();
        assert_eq!(i.load(rect(-4, 0, -2, 1), &[0xAA, 0xBB]), Ok(2));
        let mut out = [0u8; 8];
        assert_eq!(i.unload(rect(-8, 0, 0, 1), &mut out), Ok(8));
        assert_eq!(out, [0, 0, 0, 0, 0xAA, 0xBB, 0, 0]);
    }

    #[test]
    fn alloc_extreme_geometry_fails_closed() {
        // dx() on these coordinates overflows i32; the widened
        // extent check must reject the storage, not panic.
        assert_eq!(
            Memimage::alloc(rect(i32::MIN, 0, i32::MAX, 1), RGBA32).err(),
            Some(Error::TooBig)
        );
        assert_eq!(
            Memimage::alloc(rect(0, 0, i32::MAX, i32::MAX), GREY1).err(),
            Some(Error::TooBig)
        );
        assert_eq!(
            Memimage::alloc(rect(0, i32::MIN, 1, i32::MAX), GREY8).err(),
            Some(Error::TooBig)
        );
        // A single pixel in the far corner is small: it allocates,
        // and its own origin addresses byte 0 (the widened `zero`
        // holds offsets i32 cannot).
        let far =
            Memimage::alloc(rect(i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX), RGBA32).unwrap();
        assert_eq!(far.data().len(), 4);
        assert_eq!(far.byte_offset(pt(i32::MAX - 1, i32::MAX - 1)), 0);
        // Inverted and empty allocations are bad rectangles.
        assert_eq!(Memimage::alloc(rect(3, 0, 1, 2), GREY8).err(), Some(Error::BadRectangle));
        assert_eq!(Memimage::alloc(rect(0, 0, 4, 0), GREY8).err(), Some(Error::BadRectangle));
    }

    #[test]
    fn alloc_rgba32_tables() {
        let i = Memimage::alloc(rect(0, 0, 4, 3), RGBA32).unwrap();
        assert_eq!(i.depth(), 32);
        assert_eq!(i.nchan(), 4);
        assert_eq!(i.width(), 4);
        assert_eq!(i.data().len(), 4 * 4 * 3);
        assert!(i.flags() & FBYTES != 0);
        assert!(i.flags() & FALPHA != 0);
        // Descriptor order r,g,b,a; the loop walks from the low
        // byte, so alpha (last named) sits at shift 0.
        assert_eq!(i.shift()[chan::CALPHA as usize], 0);
        assert_eq!(i.shift()[chan::CBLUE as usize], 8);
        assert_eq!(i.shift()[chan::CGREEN as usize], 16);
        assert_eq!(i.shift()[chan::CRED as usize], 24);
        assert_eq!(i.mask()[chan::CRED as usize], 0xFF);
        assert_eq!(i.clipr(), i.r());
    }

    #[test]
    fn rgba32_word_byte_order_is_a_b_g_r() {
        // The shift tables index a little-endian-stored word, so
        // the memory bytes of an RGBA32 pixel are A, B, G, R — not
        // the surface contract's R, G, B, A stream. This test pins
        // the distinction the presenter must convert across.
        let mut i = Memimage::alloc(rect(0, 0, 1, 1), RGBA32).unwrap();
        i.load(rect(0, 0, 1, 1), &[0x10, 0x20, 0x30, 0x40]).unwrap();
        let word = u32::from_le_bytes(i.data()[0..4].try_into().unwrap());
        let extract = |t: u32| (word >> i.shift()[t as usize]) & i.mask()[t as usize] as u32;
        assert_eq!(extract(chan::CALPHA), 0x10);
        assert_eq!(extract(chan::CBLUE), 0x20);
        assert_eq!(extract(chan::CGREEN), 0x30);
        assert_eq!(extract(chan::CRED), 0x40);
        // So the R byte of the contract stream is data()[3], and
        // data()[0] is A.
        assert_eq!(i.data()[3], 0x40);
        assert_eq!(i.data()[0], 0x10);
    }

    #[test]
    fn alloc_rgb16_tables() {
        let i = Memimage::alloc(rect(0, 0, 3, 1), RGB16).unwrap();
        assert_eq!(i.depth(), 16);
        assert_eq!(i.width(), 2); // 3 px * 16 b = 48 b = 1.5 words
        assert!(i.flags() & FBYTES == 0);
        assert_eq!(i.nbits()[chan::CGREEN as usize], 6);
        assert_eq!(i.mask()[chan::CGREEN as usize], 0x3F);
    }

    #[test]
    fn alloc_rejects_bad_inputs() {
        assert_eq!(Memimage::alloc(rect(0, 0, 0, 4), RGBA32).err(), Some(Error::BadRectangle));
        assert_eq!(Memimage::alloc(rect(0, 0, 4, 4), 0).err(), Some(Error::BadChannel));
        assert_eq!(
            Memimage::alloc(rect(0, 0, 4, 4), chan::chan1(chan::CGREY, 7)).err(),
            Some(Error::BadChannel)
        );
    }

    #[test]
    fn byte_offset_addressing() {
        let i = Memimage::alloc(rect(0, 0, 16, 16), GREY8).unwrap();
        assert_eq!(i.byte_offset(pt(0, 0)), 0);
        assert_eq!(i.byte_offset(pt(3, 0)), 3);
        // Scanlines are word-padded: width is 4 words = 16 bytes,
        // which for a 16px GREY8 image is exactly the row.
        assert_eq!(i.byte_offset(pt(0, 1)), 16);
        // Non-zero origin: (0,0) of the data area is at offset 0 by
        // construction of `zero`, points are image coordinates.
        let j = Memimage::alloc(rect(5, 7, 21, 23), GREY8).unwrap();
        assert_eq!(j.byte_offset(pt(5, 7)), 0);
        assert_eq!(j.byte_offset(pt(6, 7)), 1);
        // Sub-byte depth, negative x rounds down (upstream comment).
        let k = Memimage::alloc(rect(-8, 0, 8, 1), GREY1).unwrap();
        assert_eq!(k.byte_offset(pt(-8, 0)), 0);
        assert_eq!(k.byte_offset(pt(-1, 0)), 0);
        assert_eq!(k.byte_offset(pt(0, 0)), 1);
    }

    #[test]
    fn load_unload_roundtrip_32() {
        let mut i = Memimage::alloc(rect(0, 0, 4, 2), RGBA32).unwrap();
        let px: alloc::vec::Vec<u8> = (0..32).collect();
        assert_eq!(i.load(rect(0, 0, 4, 2), &px), Ok(32));
        let mut out = [0u8; 32];
        assert_eq!(i.unload(rect(0, 0, 4, 2), &mut out), Ok(32));
        assert_eq!(out, px[..]);
        // A sub-rectangle load lands at the right offset.
        let red = [0xFF, 0, 0, 0xFF];
        assert_eq!(i.load(rect(2, 1, 3, 2), &red), Ok(4));
        let mut one = [0u8; 4];
        assert_eq!(i.unload(rect(2, 1, 3, 2), &mut one), Ok(4));
        assert_eq!(one, red);
    }

    #[test]
    fn load_unload_rejects_out_of_bounds() {
        let mut i = Memimage::alloc(rect(0, 0, 4, 4), GREY8).unwrap();
        assert_eq!(i.load(rect(3, 0, 5, 1), &[0; 2]).err(), Some(Error::OutOfBounds));
        assert_eq!(i.load(rect(0, 0, 4, 4), &[0; 3]).err(), Some(Error::OutOfBounds));
        let mut out = [0u8; 4];
        assert_eq!(i.unload(rect(0, 0, 4, 4), &mut out).err(), Some(Error::OutOfBounds));
    }

    #[test]
    fn load_unload_inverted_and_empty() {
        let mut i = Memimage::alloc(rect(0, 0, 4, 4), GREY8).unwrap();
        // Inverted rectangles pass naive containment; they are
        // rejected explicitly (upstream's `l * dy` panicked here
        // in the previous revision).
        assert_eq!(i.load(rect(3, 0, 1, 2), &[0; 32]).err(), Some(Error::BadRectangle));
        let mut out = [0u8; 32];
        assert_eq!(i.unload(rect(3, 0, 1, 2), &mut out).err(), Some(Error::BadRectangle));
        assert_eq!(i.unload(rect(0, 3, 2, 1), &mut out).err(), Some(Error::BadRectangle));
        // Empty rectangles are contained no-ops.
        assert_eq!(i.load(rect(1, 1, 1, 3), &[]), Ok(0));
        assert_eq!(i.unload(rect(2, 2, 4, 2), &mut out), Ok(0));
        // Empty but outside the image is still out of bounds.
        assert_eq!(i.load(rect(9, 9, 9, 9), &[]).err(), Some(Error::OutOfBounds));
    }

    #[test]
    fn load_subbyte_edges_preserve_neighbours() {
        // GREY4, one byte holds two pixels. Loading the right-hand
        // pixel of a byte must not disturb the left-hand one.
        let mut i = Memimage::alloc(rect(0, 0, 4, 1), GREY4).unwrap();
        i.load(rect(0, 0, 4, 1), &[0xAB, 0xCD]).unwrap();
        // Load a single pixel (x=1) with value 0x5: the source byte
        // carries it in the low nibble (the mask position), and the
        // byte becomes 0xA5.
        i.load(rect(1, 0, 2, 1), &[0x05]).unwrap();
        let mut out = [0u8; 2];
        i.unload(rect(0, 0, 4, 1), &mut out).unwrap();
        assert_eq!(out, [0xA5, 0xCD]);
    }

    #[test]
    fn load_grey1_single_byte_column() {
        // GREY1 rect one byte wide but not byte-aligned on either
        // side exercises the l==1 masked path.
        let mut i = Memimage::alloc(rect(0, 0, 8, 2), GREY1).unwrap();
        i.load(rect(0, 0, 8, 2), &[0xFF, 0xFF]).unwrap();
        i.load(rect(2, 0, 6, 1), &[0x00]).unwrap();
        let mut out = [0u8; 2];
        i.unload(rect(0, 0, 8, 2), &mut out).unwrap();
        // The middle four bits (mask 0x3C) cleared on row 0.
        assert_eq!(out, [0b1100_0011, 0xFF]);
    }

    #[test]
    fn cmap8_alloc() {
        let i = Memimage::alloc(rect(0, 0, 2, 2), CMAP8).unwrap();
        assert_eq!(i.depth(), 8);
        assert_eq!(i.nchan(), 1);
        // The per-type tables describe exactly this descriptor:
        // the map channel is populated and no stale grey entry
        // (mask 255) survives from any other description.
        assert_eq!(i.mask()[chan::CMAP as usize], 0xFF);
        assert_eq!(i.nbits()[chan::CMAP as usize], 8);
        assert_eq!(i.mask()[chan::CGREY as usize], 0);
        assert_eq!(i.nbits()[chan::CGREY as usize], 0);
    }

    #[test]
    fn argb32_zero_origin() {
        let i = Memimage::alloc(rect(0, 0, 1, 1), ARGB32).unwrap();
        assert_eq!(i.byte_offset(pt(0, 0)), 0);
    }
}
