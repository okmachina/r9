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
//! layer work. The `zero`/`width` addressing arithmetic is
//! upstream's, unchanged.
//!
//! One deliberate, documented divergence: upstream sizes scanlines
//! in `ulong` words, whose width follows the host C ABI. r9 fixes
//! the image word at 32 bits — the draw protocol's word — matching
//! the frozen 9space surface format (RGBA8888, stride `width*4`,
//! `docs/9space/SURFACE-CONTRACT.md`). All sizing below is in
//! 32-bit words.

use alloc::vec;
use alloc::vec::Vec;

use crate::chan::{self, CALPHA, CGREY, CMAP, NCHAN};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// `chantodepth` rejected the channel descriptor
    /// ("bad channel descriptor").
    BadChannel,
    /// The rectangle has no positive area ("bad rectangle").
    BadRectangle,
    /// The rectangle is not contained in the image, or the caller's
    /// buffer is too small; upstream returns -1.
    OutOfBounds,
}

/// `unitsperline(r, d, bitsperunit)` from bytesperline.c. Upstream
/// aborts on a non-positive or over-32 depth ("being called
/// wrong"); depths here always come from `chantodepth`, which only
/// yields 1..=32, and the debug assertion records that contract.
fn unitsperline(r: Rectangle, d: i32, bitsperunit: i32) -> i32 {
    debug_assert!((1..=32).contains(&d));
    let (l, t);
    if r.min.x >= 0 {
        l = (r.max.x * d + bitsperunit - 1) / bitsperunit - (r.min.x * d) / bitsperunit;
    } else {
        // Make positive before dividing, as upstream.
        t = (-r.min.x * d + bitsperunit - 1) / bitsperunit;
        l = t + (r.max.x * d + bitsperunit - 1) / bitsperunit;
    }
    l
}

/// `wordsperline(r, d)`: 32-bit words per scanline. See the module
/// comment for the word-size decision.
pub fn wordsperline(r: Rectangle, d: i32) -> i32 {
    unitsperline(r, d, 8 * WORDBYTES)
}

/// `bytesperline(r, d)`: bytes per scanline.
pub fn bytesperline(r: Rectangle, d: i32) -> i32 {
    unitsperline(r, d, 8)
}

/// A memory image (`struct Memimage` in memdraw.h). The colour map
/// (`Memcmap`) is not yet modelled: upstream `allocmemimaged` sets
/// `cmap` to the default map before `memsetchan` runs, so the
/// `Fcmap` branch of `memsetchan` never fires on the allocation
/// path; the map itself arrives with the `cmap.c` slice.
#[derive(Debug)]
pub struct Memimage {
    /// Rectangle in the data area, local coordinates.
    pub r: Rectangle,
    /// Clipping region.
    pub clipr: Rectangle,
    /// Bits of storage per pixel.
    pub depth: i32,
    /// Number of channels.
    pub nchan: i32,
    /// Channel descriptor.
    pub chan: u32,
    /// Byte offset such that `data[zero + ...]` addresses (0,0);
    /// negative in general. Upstream stores this in an `int`.
    zero: i32,
    /// Width of one scanline, in 32-bit words.
    pub width: u32,
    /// `F*` flags.
    pub flags: u32,
    /// Per-channel-type bit shift, indexed by channel type.
    pub shift: [i32; NCHAN as usize],
    /// Per-channel-type mask, indexed by channel type.
    pub mask: [i32; NCHAN as usize],
    /// Per-channel-type bit width, indexed by channel type.
    pub nbits: [i32; NCHAN as usize],
    /// Pixel data: `width * Dy(r)` words, zeroed at allocation.
    data: Vec<u8>,
}

impl Memimage {
    /// `allocmemimage(r, chan)`: allocate a zeroed image, or fail
    /// where upstream returns `nil` (bad descriptor, bad rectangle,
    /// or allocation failure — the last is an abort in Rust `alloc`,
    /// as with the rest of r9 userspace).
    pub fn alloc(r: Rectangle, chan_desc: u32) -> Result<Memimage, Error> {
        let d = chan::chantodepth(chan_desc);
        if d == 0 {
            return Err(Error::BadChannel);
        }
        if r.dx() <= 0 || r.dy() <= 0 {
            return Err(Error::BadRectangle);
        }
        let l = wordsperline(r, d as i32);
        let nw = (l * r.dy()) as usize;
        let mut i = Memimage {
            r,
            clipr: r,
            depth: 0,
            nchan: 0,
            chan: 0,
            zero: 0,
            width: l as u32,
            flags: 0,
            shift: [0; NCHAN as usize],
            mask: [0; NCHAN as usize],
            nbits: [0; NCHAN as usize],
            data: vec![0; nw * WORDBYTES as usize],
        };
        // Upstream: zero = wordsize*l*r.min.y, adjusted by the
        // min.x bit offset, then negated.
        let mut zero = WORDBYTES * l * r.min.y;
        if r.min.x >= 0 {
            zero += (r.min.x * d as i32) / 8;
        } else {
            zero -= (-r.min.x * d as i32 + 7) / 8;
        }
        i.zero = -zero;
        i.set_chan(chan_desc)?;
        Ok(i)
    }

    /// `memsetchan(i, chan)`: (re)describe the image's channels,
    /// recomputing depth, flags and the per-type shift/mask/nbits
    /// tables. Upstream's loop walks the descriptor from its least
    /// significant byte, so the last-named channel gets shift 0.
    pub fn set_chan(&mut self, chan_desc: u32) -> Result<(), Error> {
        let d = chan::chantodepth(chan_desc);
        if d == 0 {
            return Err(Error::BadChannel);
        }
        self.depth = d as i32;
        self.chan = chan_desc;
        self.flags &= !(FGREY | FALPHA | FCMAP | FBYTES);
        let mut bytes = true;
        let mut cc = chan_desc;
        let mut j = 0i32;
        let mut k = 0i32;
        while cc != 0 {
            let t = chan::ctype(cc);
            if t >= NCHAN {
                return Err(Error::BadChannel);
            }
            if t == CGREY {
                self.flags |= FGREY;
            }
            if t == CALPHA {
                self.flags |= FALPHA;
            }
            if t == CMAP {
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

    /// The raw pixel buffer, row-major, `width` words per scanline.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Byte offset of the byte containing point `p`, relative to
    /// the start of the pixel buffer. This is upstream's `byteaddr`
    /// arithmetic (including its round-toward-negative-infinity
    /// handling for sub-byte depths and negative x); the result is
    /// an offset rather than a pointer, and may be negative for
    /// points left of the image origin — callers indexing the
    /// buffer must use points inside `r`, as upstream's callers do.
    pub fn byte_offset(&self, p: Point) -> i32 {
        let mut a = self.zero + WORDBYTES * p.y * self.width as i32;
        if self.depth < 8 {
            // We need to always round down, but Rust (like C) rounds
            // toward zero.
            let np = 8 / self.depth;
            if p.x < 0 {
                a += (p.x - np + 1) / np;
            } else {
                a += p.x / np;
            }
        } else {
            a += p.x * (self.depth / 8);
        }
        a
    }

    /// Index into `data()` of the byte containing point `p`.
    /// Only meaningful for points inside `r`.
    fn byte_index(&self, p: Point) -> usize {
        self.byte_offset(p) as usize
    }

    /// `loadmemimage(i, r, data, ndata)`: copy raw pixels into the
    /// sub-rectangle `r`, preserving bits outside `r` on partially
    /// covered edge bytes for sub-byte depths. Returns the number of
    /// bytes consumed, or `Err` where upstream returns -1.
    pub fn load(&mut self, r: Rectangle, data: &[u8]) -> Result<usize, Error> {
        if !rect_in_rect(r, self.r) {
            return Err(Error::OutOfBounds);
        }
        let l = bytesperline(r, self.depth);
        let ndata = (l * r.dy()) as usize;
        if data.len() < ndata {
            return Err(Error::OutOfBounds);
        }
        let stride = self.width as usize * WORDBYTES as usize;
        let mut q = self.byte_index(r.min);
        let mut src = 0usize;
        let l = l as usize;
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
    /// or `Err` where upstream returns -1.
    pub fn unload(&self, r: Rectangle, out: &mut [u8]) -> Result<usize, Error> {
        if !rect_in_rect(r, self.r) {
            return Err(Error::OutOfBounds);
        }
        let l = bytesperline(r, self.depth) as usize;
        let ndata = l * r.dy() as usize;
        if out.len() < ndata {
            return Err(Error::OutOfBounds);
        }
        let stride = self.width as usize * WORDBYTES as usize;
        let mut q = self.byte_index(r.min);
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
        assert_eq!(wordsperline(rect(0, 0, 10, 1), 32), 10);
        assert_eq!(wordsperline(rect(0, 0, 10, 1), 8), 3);
        assert_eq!(bytesperline(rect(0, 0, 10, 1), 8), 10);
        assert_eq!(bytesperline(rect(0, 0, 10, 1), 1), 2);
        // Negative origins size by span, not by max coordinate.
        assert_eq!(wordsperline(rect(-4, 0, 4, 1), 32), 8);
        // A span crossing x=0 touches two unit-aligned bytes:
        // pixel -1 lives in byte -1, pixel 0 in byte 0.
        assert_eq!(bytesperline(rect(-1, 0, 1, 1), 4), 2);
    }

    #[test]
    fn alloc_rgba32_tables() {
        let i = Memimage::alloc(rect(0, 0, 4, 3), RGBA32).unwrap();
        assert_eq!(i.depth, 32);
        assert_eq!(i.nchan, 4);
        assert_eq!(i.width, 4);
        assert_eq!(i.data().len(), 4 * 4 * 3);
        assert!(i.flags & FBYTES != 0);
        assert!(i.flags & FALPHA != 0);
        // Descriptor order r,g,b,a; the loop walks from the low
        // byte, so alpha (last named) sits at shift 0.
        assert_eq!(i.shift[chan::CALPHA as usize], 0);
        assert_eq!(i.shift[chan::CBLUE as usize], 8);
        assert_eq!(i.shift[chan::CGREEN as usize], 16);
        assert_eq!(i.shift[chan::CRED as usize], 24);
        assert_eq!(i.mask[chan::CRED as usize], 0xFF);
        assert_eq!(i.clipr, i.r);
    }

    #[test]
    fn alloc_rgb16_tables() {
        let i = Memimage::alloc(rect(0, 0, 3, 1), RGB16).unwrap();
        assert_eq!(i.depth, 16);
        assert_eq!(i.width, 2); // 3 px * 16 b = 48 b = 1.5 words
        assert!(i.flags & FBYTES == 0);
        assert_eq!(i.nbits[chan::CGREEN as usize], 6);
        assert_eq!(i.mask[chan::CGREEN as usize], 0x3F);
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
        assert_eq!(i.depth, 8);
        assert_eq!(i.nchan, 1);
    }

    #[test]
    fn argb32_zero_origin() {
        let i = Memimage::alloc(rect(0, 0, 1, 1), ARGB32).unwrap();
        assert_eq!(i.byte_offset(pt(0, 0)), 0);
    }
}
