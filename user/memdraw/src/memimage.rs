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
use core::fmt;

use crate::chan::{ChannelDescriptor, ChannelKind, NCHAN};
use crate::geom::{Point, Rectangle, rect_in_rect};

/// The `F*` flags of a `Memimage` (memdraw.h): independent bits
/// describing the image's channel layout, so a typed flag set
/// rather than an enum or a raw `u32` callers could put arbitrary
/// bits into. The bit values are upstream's, preserved exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImageFlags(u32);

impl ImageFlags {
    /// `Frepl`: the image is replicated (tiled).
    pub const REPL: ImageFlags = ImageFlags(1 << 0);
    /// `Fsimple`: the image is 1x1.
    pub const SIMPLE: ImageFlags = ImageFlags(1 << 1);
    /// `Fgrey`: the image has a grey channel.
    pub const GREY: ImageFlags = ImageFlags(1 << 2);
    /// `Falpha`: the image has an explicit alpha channel.
    pub const ALPHA: ImageFlags = ImageFlags(1 << 3);
    /// `Fcmap`: the image has a colour-map channel.
    pub const CMAP: ImageFlags = ImageFlags(1 << 4);
    /// `Fbytes`: every channel is 8 bits wide.
    pub const BYTES: ImageFlags = ImageFlags(1 << 5);

    /// The empty flag set.
    pub const fn empty() -> ImageFlags {
        ImageFlags(0)
    }

    /// Whether every flag in `other` is set in `self`.
    pub const fn contains(self, other: ImageFlags) -> bool {
        self.0 & other.0 == other.0
    }

    /// The raw bit pattern, for the wire/ABI boundary only.
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl core::ops::BitOr for ImageFlags {
    type Output = ImageFlags;

    fn bitor(self, rhs: ImageFlags) -> ImageFlags {
        ImageFlags(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for ImageFlags {
    fn bitor_assign(&mut self, rhs: ImageFlags) {
        self.0 |= rhs.0;
    }
}

impl core::ops::BitAnd for ImageFlags {
    type Output = ImageFlags;

    fn bitand(self, rhs: ImageFlags) -> ImageFlags {
        ImageFlags(self.0 & rhs.0)
    }
}

impl core::ops::BitAndAssign for ImageFlags {
    fn bitand_assign(&mut self, rhs: ImageFlags) {
        self.0 &= rhs.0;
    }
}

impl core::ops::Not for ImageFlags {
    type Output = ImageFlags;

    fn not(self) -> ImageFlags {
        ImageFlags(!self.0)
    }
}

/// A validated pixel depth: bits of storage per pixel, in
/// 1..=32. Line layout (`wordsperline`/`bytesperline`) takes
/// this type rather than a raw integer whose range was only a
/// `debug_assert`, so an out-of-range depth is unrepresentable
/// in release builds too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Depth(u32);

/// The error returned when a raw integer is not a depth in
/// 1..=32.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InvalidDepth;

impl fmt::Display for InvalidDepth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid pixel depth")
    }
}

impl core::error::Error for InvalidDepth {}

impl Depth {
    /// A depth of `depth` bits per pixel, or `None` unless it is
    /// in 1..=32.
    pub const fn new(depth: u32) -> Option<Depth> {
        if depth == 0 || depth > 32 {
            return None;
        }
        Some(Depth(depth))
    }

    /// The depth in bits per pixel, in 1..=32.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<ChannelDescriptor> for Depth {
    /// The depth of a validated descriptor is always in 1..=32,
    /// by the descriptor's own construction.
    fn from(desc: ChannelDescriptor) -> Depth {
        Depth(desc.depth())
    }
}

impl TryFrom<u32> for Depth {
    type Error = InvalidDepth;

    fn try_from(depth: u32) -> Result<Depth, InvalidDepth> {
        Depth::new(depth).ok_or(InvalidDepth)
    }
}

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
    /// The rectangle is inverted, or has no positive area where
    /// area is required ("bad rectangle").
    BadRectangle,
    /// The rectangle is not contained in the image, or the caller's
    /// buffer is too small; upstream returns -1.
    OutOfBounds,
    /// The image's channel descriptor contains a colour-map
    /// component, whose conversion needs the colour map
    /// (`cmap.c`), which is a later slice. Upstream always has a
    /// map installed; here the operation fails closed instead of
    /// inventing one.
    UnsupportedChannel,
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
/// over-32 depth ("being called wrong"); here the depth arrives
/// as a validated [`Depth`] and the span is validated explicitly:
/// an inverted span (`min.x > max.x`) returns `None` rather than
/// falling out of the rounded count, which for an inversion
/// within one unit could otherwise read as a plausible zero. An
/// empty span (`min.x == max.x`) is exactly zero units: the
/// rounded formula would charge one unit for an unaligned empty
/// span such as x in [1, 1), which has no pixels to store (#492).
/// (The y extent is the callers' concern: `alloc` and the
/// load/unload validation reject inverted and empty y spans
/// before sizing.) Returns `None` for an inverted span or a
/// count that cannot be represented.
fn unitsperline(r: Rectangle, d: Depth, bitsperunit: i32) -> Option<i64> {
    if r.min.x > r.max.x {
        return None;
    }
    if r.min.x == r.max.x {
        return Some(0);
    }
    let d = i64::from(d.get());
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
pub fn wordsperline(r: Rectangle, d: Depth) -> Option<i32> {
    i32::try_from(unitsperline(r, d, 8 * WORDBYTES)?).ok()
}

/// `bytesperline(r, d)`: bytes per scanline. `None` where the
/// count overflows `i32` or the span is inverted.
pub fn bytesperline(r: Rectangle, d: Depth) -> Option<i32> {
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
/// The two exceptions are `clipr` and the `Frepl` flag, which
/// upstream mutates directly on the struct (the draw protocol's
/// `c` and repl operations); they are not layout, and they have
/// the checked setters below.
#[derive(Clone, Debug)]
pub struct Memimage {
    /// Rectangle in the data area, local coordinates.
    r: Rectangle,
    /// Clipping region.
    clipr: Rectangle,
    /// Bits of storage per pixel.
    depth: Depth,
    /// Number of channels.
    nchan: i32,
    /// Channel descriptor.
    chan: ChannelDescriptor,
    /// Byte offset such that `data[zero + ...]` addresses (0,0);
    /// negative in general. Widened to `i64` (upstream stores an
    /// `int`); see the fail-closed note in the module comment.
    zero: i64,
    /// Width of one scanline, in 32-bit words.
    width: u32,
    /// `F*` flags.
    flags: ImageFlags,
    /// Per-channel-kind bit shift, indexed by channel kind.
    shift: [i32; NCHAN],
    /// Per-channel-kind mask, indexed by channel kind.
    mask: [i32; NCHAN],
    /// Per-channel-kind bit width, indexed by channel kind.
    nbits: [i32; NCHAN],
    /// Pixel data: `width * Dy(r)` words, zeroed at allocation.
    data: Vec<u8>,
}

impl Memimage {
    /// `allocmemimage(r, chan)`: allocate a zeroed image, or fail
    /// where upstream returns `nil` (bad rectangle, or allocation
    /// failure). The descriptor arrives already validated as a
    /// [`ChannelDescriptor`] — upstream's "bad channel descriptor"
    /// failure is unrepresentable here, rejected at the checked
    /// conversion that produced the descriptor.
    pub fn alloc(r: Rectangle, chan_desc: ChannelDescriptor) -> Result<Memimage, Error> {
        let d = Depth::from(chan_desc);
        // Widened extents: dx()/dy() on the raw i32 coordinates
        // would overflow for spans like (i32::MIN, i32::MAX).
        let dx = i64::from(r.max.x) - i64::from(r.min.x);
        let dy = i64::from(r.max.y) - i64::from(r.min.y);
        if dx <= 0 || dy <= 0 {
            return Err(Error::BadRectangle);
        }
        let l = unitsperline(r, d, 8 * WORDBYTES).ok_or(Error::TooBig)?;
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
            depth: d,
            nchan: 0,
            chan: chan_desc,
            zero: 0,
            width,
            flags: ImageFlags::empty(),
            shift: [0; NCHAN],
            mask: [0; NCHAN],
            nbits: [0; NCHAN],
            data,
        };
        // Upstream: zero = wordsize*l*r.min.y, adjusted by the
        // min.x bit offset, then negated. Widened throughout; the
        // products are bounded by the allocation size and the
        // coordinate range, and i64 holds all of them.
        let d = i64::from(d.get());
        let mut zero = i64::from(WORDBYTES) * l * i64::from(r.min.y);
        if r.min.x >= 0 {
            zero += (i64::from(r.min.x) * d) / 8;
        } else {
            zero -= (-i64::from(r.min.x) * d + 7) / 8;
        }
        i.zero = -zero;
        i.set_chan(chan_desc);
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
    fn set_chan(&mut self, chan_desc: ChannelDescriptor) {
        self.depth = Depth::from(chan_desc);
        self.chan = chan_desc;
        self.flags &=
            !(ImageFlags::GREY | ImageFlags::ALPHA | ImageFlags::CMAP | ImageFlags::BYTES);
        self.shift = [0; NCHAN];
        self.mask = [0; NCHAN];
        self.nbits = [0; NCHAN];
        let mut bytes = true;
        let mut j = 0i32;
        // Upstream's loop walks the descriptor from its least
        // significant byte, i.e. from the last-named component
        // backwards, so the last-named channel gets shift 0.
        for index in (0..chan_desc.len()).rev() {
            let part = chan_desc.component(index).expect("component within len");
            let kind = part.kind();
            match kind {
                ChannelKind::Grey => self.flags |= ImageFlags::GREY,
                ChannelKind::Alpha => self.flags |= ImageFlags::ALPHA,
                ChannelKind::Map => {
                    // Upstream sets Fcmap only when the image has
                    // no map yet; allocation always installs the
                    // default map first (see the struct comment),
                    // so the flag is not set on this path.
                }
                _ => {}
            }
            let nb = part.nbits() as i32;
            let slot = kind.to_wire() as usize;
            self.shift[slot] = j;
            self.mask[slot] = (1 << nb) - 1;
            self.nbits[slot] = nb;
            if nb != 8 {
                bytes = false;
            }
            j += nb;
        }
        self.nchan = chan_desc.len() as i32;
        if bytes {
            self.flags |= ImageFlags::BYTES;
        }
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
    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// Number of channels.
    pub fn nchan(&self) -> i32 {
        self.nchan
    }

    /// The channel descriptor.
    pub fn chan(&self) -> ChannelDescriptor {
        self.chan
    }

    /// Width of one scanline, in 32-bit words.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The `F*` flags.
    pub fn flags(&self) -> ImageFlags {
        self.flags
    }

    /// Bit shift of the `kind` channel within a pixel word.
    pub fn shift_for(&self, kind: ChannelKind) -> i32 {
        self.shift[kind.to_wire() as usize]
    }

    /// Bit mask of the `kind` channel within a pixel word.
    pub fn mask_for(&self, kind: ChannelKind) -> i32 {
        self.mask[kind.to_wire() as usize]
    }

    /// Bit width of the `kind` channel within a pixel word.
    pub fn nbits_for(&self, kind: ChannelKind) -> i32 {
        self.nbits[kind.to_wire() as usize]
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
        let depth = self.depth.get() as i32;
        let mut a = self.zero + i64::from(WORDBYTES) * i64::from(p.y) * i64::from(self.width);
        if depth < 8 {
            // We need to always round down, but Rust (like C) rounds
            // toward zero.
            let np = i64::from(8 / depth);
            if p.x < 0 {
                a += (i64::from(p.x) - np + 1) / np;
            } else {
                a += i64::from(p.x) / np;
            }
        } else {
            a += i64::from(p.x) * i64::from(depth / 8);
        }
        a
    }

    /// Index into `data()` of the byte containing point `p`, if it
    /// falls inside the owned buffer. Only meaningful for points
    /// inside `r`, for which it always succeeds by construction.
    fn byte_index(&self, p: Point) -> Option<usize> {
        let ix = usize::try_from(self.byte_offset(p)).ok()?;
        // The complete pixel must fall inside the buffer, not
        // just its first byte: the pixel readers and writer
        // touch depth/8 bytes from the index (one byte at
        // sub-byte depths), so an index at or near the end
        // whose pixel straddles the end is out of bounds.
        let pixel_bytes = ((self.depth.get() / 8) as usize).max(1);
        ix.checked_add(pixel_bytes).filter(|&end| end <= self.data.len()).map(|_| ix)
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
        let depth = self.depth.get() as i32;
        if depth >= 8 {
            for _y in r.min.y..r.max.y {
                self.data[q..q + l].copy_from_slice(&data[src..src + l]);
                q += stride;
                src += l;
            }
            return Ok(ndata);
        }
        let mx = 7 / depth;
        let lpart = (r.min.x & mx) * depth;
        let rpart = (r.max.x & mx) * depth;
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

    /// Set the clipping region. Upstream assigns `clipr`
    /// directly (the draw protocol's `c` operation); it is not
    /// part of the storage layout, so re-describing it cannot
    /// desynchronise the buffer. No containment is imposed:
    /// upstream does not impose any, and the clipping code
    /// treats a clipr that does not overlap the image as
    /// "draws nothing".
    pub fn set_clipr(&mut self, clipr: Rectangle) {
        self.clipr = clipr;
    }

    /// Set or clear the `Frepl` flag: the image tiles
    /// (replicates) across the plane. Upstream sets the flag
    /// directly on the struct (as `memimageinit` does for the
    /// constant images); replication is a property of how the
    /// image is read, not of its storage layout.
    pub fn set_replicated(&mut self, replicated: bool) {
        if replicated {
            self.flags |= ImageFlags::REPL;
        } else {
            self.flags &= !ImageFlags::REPL;
        }
    }

    /// Whether the image replicates (`Frepl`).
    pub fn replicated(&self) -> bool {
        self.flags.contains(ImageFlags::REPL)
    }

    /// The raw pixel value at point `p` — the pixel's own bits,
    /// in the image's channel packing, *without* the replication
    /// to 32 bits that [`Memimage::pixel_bits`] performs. `p`
    /// must be inside `r`; a point outside the owned buffer
    /// reads as zero rather than reading out of bounds (upstream
    /// dereferences the computed address unconditionally).
    pub(crate) fn read_pixel(&self, p: Point) -> u32 {
        let Some(ix) = self.byte_index(p) else {
            return 0;
        };
        let depth = self.depth.get();
        if depth < 8 {
            let npack = 8 / depth;
            let off = p.x.rem_euclid(npack as i32) as u32;
            let shift = depth * (npack - 1 - off);
            u32::from(self.data[ix] >> shift) & ((1 << depth) - 1)
        } else {
            let mut v = 0u32;
            for k in 0..(depth / 8) as usize {
                v |= u32::from(self.data[ix + k]) << (8 * k);
            }
            v
        }
    }

    /// Store the raw pixel value `val` at point `p`, preserving
    /// the neighbouring pixels packed into the same byte at
    /// sub-byte depths. `val` is masked to the image depth, as
    /// upstream's writers mask to the channel widths they store.
    /// `p` must be inside `r`; a point outside the owned buffer
    /// is not written.
    pub(crate) fn write_pixel(&mut self, p: Point, val: u32) {
        let Some(ix) = self.byte_index(p) else {
            return;
        };
        let depth = self.depth.get();
        if depth < 8 {
            let npack = 8 / depth;
            let off = p.x.rem_euclid(npack as i32) as u32;
            let shift = depth * (npack - 1 - off);
            let mask = (((1 << depth) - 1) << shift) as u8;
            self.data[ix] = (self.data[ix] & !mask) | (((val << shift) as u8) & mask);
        } else {
            let val = val & ((1u64 << depth) - 1) as u32;
            for k in 0..(depth / 8) as usize {
                self.data[ix + k] = (val >> (8 * k)) as u8;
            }
        }
    }

    /// `pixelbits(i, pt)` from draw.c: the pixel at `pt`, with
    /// its value replicated (bit-doubled) until it fills 32
    /// bits. This is the form the draw code compares against
    /// `~0` and feeds to [`Memimage::img_to_rgba`] for simple
    /// (1x1 replicated) sources and masks: replication preserves
    /// each channel's own bits in the low end of the word, so
    /// the conversion reads the same value either way.
    pub fn pixel_bits(&self, p: Point) -> u32 {
        let mut val = self.read_pixel(p);
        let mut bpp = self.depth.get();
        while bpp < 32 {
            val |= val << bpp;
            bpp *= 2;
        }
        val
    }

    /// `imgtorgba(img, val)` from draw.c: expand a raw pixel
    /// value to a 32-bit RGBA word (red in the top byte, alpha
    /// in the low byte). Each channel's bits are replicated up
    /// to 8 bits and the top 8 taken, exactly as upstream's
    /// `replbit` expansion. A channel the descriptor does not
    /// name keeps upstream's initial value: 0xFF for alpha,
    /// 0xAA ("garbage", in upstream's comment) for a colour
    /// channel — no descriptor in the named set leaves a colour
    /// channel unnamed except through an explicit `Ignore`
    /// component, whose bits are skipped. Returns `None` if the
    /// descriptor has a colour-map component: conversion needs
    /// the map, which is deferred with `cmap.c`.
    pub fn img_to_rgba(&self, val: u32) -> Option<u32> {
        let desc = self.chan;
        let (mut r, mut g, mut b, mut a) = (0xAAu32, 0xAAu32, 0xAAu32, 0xFFu32);
        let mut val = val;
        // Upstream walks the packed descriptor from its low
        // byte — the last-named component — taking the pixel's
        // low bits first.
        for index in (0..desc.len()).rev() {
            let part = desc.component(index).expect("component within len");
            let nb = part.nbits();
            let ov = val & ((1 << nb) - 1);
            val >>= nb;
            let mut v = ov;
            let mut n = nb;
            while n < 8 {
                v |= v << n;
                n *= 2;
            }
            v >>= n - 8;
            match part.kind() {
                ChannelKind::Red => r = v,
                ChannelKind::Green => g = v,
                ChannelKind::Blue => b = v,
                ChannelKind::Alpha => a = v,
                ChannelKind::Grey => {
                    r = v;
                    g = v;
                    b = v;
                }
                ChannelKind::Map => return None,
                ChannelKind::Ignore => {}
            }
        }
        Some((r << 24) | (g << 16) | (b << 8) | a)
    }

    /// `rgbatoimg(img, rgba)` from draw.c: pack a 32-bit RGBA
    /// word down to a raw pixel value for this image, truncating
    /// each 8-bit channel to the component's width (the top bits
    /// are kept). A grey component takes the `RGB2K` luma of the
    /// colour, as upstream. Returns `None` for a colour-map
    /// component, as in [`Memimage::img_to_rgba`].
    pub fn rgba_to_img(&self, rgba: u32) -> Option<u32> {
        let desc = self.chan;
        let (r, g, b, a) = (rgba >> 24, (rgba >> 16) & 0xFF, (rgba >> 8) & 0xFF, rgba & 0xFF);
        let mut v = 0u32;
        let mut d = 0u32;
        for index in (0..desc.len()).rev() {
            let part = desc.component(index).expect("component within len");
            let nb = part.nbits();
            let m = match part.kind() {
                ChannelKind::Red => r >> (8 - nb),
                ChannelKind::Green => g >> (8 - nb),
                ChannelKind::Blue => b >> (8 - nb),
                ChannelKind::Alpha => a >> (8 - nb),
                ChannelKind::Grey => rgb2k(r, g, b) >> (8 - nb),
                ChannelKind::Map => return None,
                ChannelKind::Ignore => 0,
            };
            v |= m << d;
            d += nb;
        }
        Some(v)
    }

    /// `memfillcolor(i, val)` from draw.c: fill the image's
    /// whole data area with the colour `val`, a 32-bit RGBA word
    /// converted to the image's own format by
    /// [`Memimage::rgba_to_img`] and replicated across each
    /// 32-bit word. `val == DNofill` is a silent no-op, as
    /// upstream. The depth-24 path writes three bytes per pixel
    /// per row (upstream's `memset24`), leaving scanline padding
    /// untouched; every other depth fills whole words from the
    /// start of the data area, which is exactly the buffer this
    /// type owns. Fails only where the conversion does
    /// (colour-map images, deferred with `cmap.c`).
    pub fn fill_color(&mut self, val: u32) -> Result<(), Error> {
        if val == NOFILL {
            return Ok(());
        }
        let bits = self.rgba_to_img(val).ok_or(Error::UnsupportedChannel)?;
        let depth = self.depth.get();
        if depth == 24 {
            let dx = usize::try_from(self.r.dx()).map_err(|_| Error::TooBig)?;
            for y in self.r.min.y..self.r.max.y {
                let mut ix =
                    self.byte_index(crate::geom::pt(self.r.min.x, y)).ok_or(Error::OutOfBounds)?;
                for _ in 0..dx {
                    self.data[ix] = bits as u8;
                    self.data[ix + 1] = (bits >> 8) as u8;
                    self.data[ix + 2] = (bits >> 16) as u8;
                    ix += 3;
                }
            }
            return Ok(());
        }
        let mut bits = bits;
        let mut d = depth;
        while d < 32 {
            bits = (bits << d) | bits;
            d *= 2;
        }
        for chunk in self.data.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&bits.to_le_bytes());
        }
        Ok(())
    }
}

/// `DNofill` (draw.h: `DNotacolor`): the "not a colour" value;
/// `memfillcolor` with it is a no-op.
pub const NOFILL: u32 = 0xFFFF_FF00;

/// `RGB2K(r, g, b)` from draw.c: the luma approximation the draw
/// code uses to convert a colour to a grey value. The
/// coefficients sum to 2^19 + 2, so `RGB2K(v, v, v) == v` for
/// every byte value — a grey passed through it is unchanged.
pub(crate) fn rgb2k(r: u32, g: u32, b: u32) -> u32 {
    (156_763 * r + 307_758 * g + 59_769 * b) >> 19
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::InvalidChannelDescriptor;
    use crate::geom::{pt, rect};

    const GREY1: ChannelDescriptor = ChannelDescriptor::GREY1;
    const GREY4: ChannelDescriptor = ChannelDescriptor::GREY4;
    const GREY8: ChannelDescriptor = ChannelDescriptor::GREY8;
    const CMAP8: ChannelDescriptor = ChannelDescriptor::CMAP8;
    const RGB16: ChannelDescriptor = ChannelDescriptor::RGB16;
    const RGBA32: ChannelDescriptor = ChannelDescriptor::RGBA32;
    const ARGB32: ChannelDescriptor = ChannelDescriptor::ARGB32;

    fn d(n: u32) -> Depth {
        Depth::new(n).unwrap()
    }

    #[test]
    fn scanline_sizing() {
        // 32-bit words: ceil(min-adjusted span).
        assert_eq!(wordsperline(rect(0, 0, 10, 1), d(32)), Some(10));
        assert_eq!(wordsperline(rect(0, 0, 10, 1), d(8)), Some(3));
        assert_eq!(bytesperline(rect(0, 0, 10, 1), d(8)), Some(10));
        assert_eq!(bytesperline(rect(0, 0, 10, 1), d(1)), Some(2));
        // Negative origins size by span, not by max coordinate.
        assert_eq!(wordsperline(rect(-4, 0, 4, 1), d(32)), Some(8));
        // A span crossing x=0 touches two unit-aligned bytes:
        // pixel -1 lives in byte -1, pixel 0 in byte 0.
        assert_eq!(bytesperline(rect(-1, 0, 1, 1), d(4)), Some(2));
    }

    #[test]
    fn scanline_sizing_fully_negative_spans() {
        // Review witnesses (#483): upstream's make-positive
        // division ceils the wrong endpoint for spans wholly left
        // of zero. Euclidean floor(min)/ceil(max) is exact.
        assert_eq!(bytesperline(rect(-4, 0, -2, 1), d(8)), Some(2));
        assert_eq!(wordsperline(rect(-32, 0, -16, 1), d(8)), Some(4));
        assert_eq!(bytesperline(rect(-8, 0, 0, 1), d(8)), Some(8));
        assert_eq!(bytesperline(rect(-7, 0, -1, 1), d(1)), Some(1));
        // Inverted spans have no size.
        assert_eq!(bytesperline(rect(3, 0, 1, 1), d(8)), None);
    }

    #[test]
    fn scanline_sizing_validates_inputs() {
        // An inversion within one unit (both endpoints in byte 0
        // at depth 8) used to read as a plausible Some(0) because
        // only the rounded count was tested; it is rejected
        // explicitly now.
        assert_eq!(bytesperline(rect(1, 0, 0, 1), d(8)), None);
        assert_eq!(wordsperline(rect(1, 0, 0, 1), d(8)), None);
        // An empty span is a legitimate zero.
        assert_eq!(bytesperline(rect(2, 0, 2, 1), d(8)), Some(0));
        // #492 witness: an unaligned empty span ([1, 1) at depth 8)
        // was charged one word by the rounded formula; an empty
        // span stores no pixels and is exactly zero of any unit.
        assert_eq!(wordsperline(rect(1, 0, 1, 1), d(8)), Some(0));
        assert_eq!(wordsperline(rect(2, 0, 2, 1), d(8)), Some(0));
        assert_eq!(bytesperline(rect(1, 0, 1, 1), d(1)), Some(0));
        // Depths outside 1..=32 are unrepresentable, in release
        // builds too — there is no debug_assert left to rely on.
        assert_eq!(Depth::new(0), None);
        assert_eq!(Depth::new(33), None);
        assert_eq!(Depth::try_from(0), Err(InvalidDepth));
        assert_eq!(Depth::try_from(32), Ok(d(32)));
        // A descriptor's depth converts infallibly.
        assert_eq!(Depth::from(RGBA32), d(32));
        assert_eq!(Depth::from(GREY1), d(1));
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
        assert_eq!(i.depth(), d(32));
        assert_eq!(i.chan(), RGBA32);
        assert_eq!(i.nchan(), 4);
        assert_eq!(i.width(), 4);
        assert_eq!(i.data().len(), 4 * 4 * 3);
        assert!(i.flags().contains(ImageFlags::BYTES));
        assert!(i.flags().contains(ImageFlags::ALPHA));
        assert!(!i.flags().contains(ImageFlags::GREY));
        // The flag bits are upstream's F* values, preserved.
        assert_eq!(i.flags().bits(), ImageFlags::BYTES.bits() | ImageFlags::ALPHA.bits());
        // Descriptor order r,g,b,a; the loop walks from the low
        // byte, so alpha (last named) sits at shift 0.
        assert_eq!(i.shift_for(ChannelKind::Alpha), 0);
        assert_eq!(i.shift_for(ChannelKind::Blue), 8);
        assert_eq!(i.shift_for(ChannelKind::Green), 16);
        assert_eq!(i.shift_for(ChannelKind::Red), 24);
        assert_eq!(i.mask_for(ChannelKind::Red), 0xFF);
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
        let extract = |kind: ChannelKind| (word >> i.shift_for(kind)) & i.mask_for(kind) as u32;
        assert_eq!(extract(ChannelKind::Alpha), 0x10);
        assert_eq!(extract(ChannelKind::Blue), 0x20);
        assert_eq!(extract(ChannelKind::Green), 0x30);
        assert_eq!(extract(ChannelKind::Red), 0x40);
        // So the R byte of the contract stream is data()[3], and
        // data()[0] is A.
        assert_eq!(i.data()[3], 0x40);
        assert_eq!(i.data()[0], 0x10);
    }

    #[test]
    fn alloc_rgb16_tables() {
        let i = Memimage::alloc(rect(0, 0, 3, 1), RGB16).unwrap();
        assert_eq!(i.depth(), d(16));
        assert_eq!(i.width(), 2); // 3 px * 16 b = 48 b = 1.5 words
        assert!(!i.flags().contains(ImageFlags::BYTES));
        assert_eq!(i.nbits_for(ChannelKind::Green), 6);
        assert_eq!(i.mask_for(ChannelKind::Green), 0x3F);
    }

    #[test]
    fn alloc_rejects_bad_inputs() {
        assert_eq!(Memimage::alloc(rect(0, 0, 0, 4), RGBA32).err(), Some(Error::BadRectangle));
        // A bad channel descriptor is no longer an alloc error
        // case: it cannot be constructed. The checked boundary
        // conversions reject it instead (see chan::tests).
        assert_eq!(ChannelDescriptor::try_from(0), Err(InvalidChannelDescriptor));
    }

    #[test]
    fn pixel_bits_outside_buffer_reads_zero() {
        // Review witness on PR #502: for a 1x1 RGBA32 image the
        // point one row down computes a byte offset exactly at
        // data.len(); the complete-pixel check must reject it
        // (and the point one column right, whose pixel straddles
        // the end of the final word) instead of indexing storage.
        let i = Memimage::alloc(rect(0, 0, 1, 1), RGBA32).unwrap();
        assert_eq!(i.pixel_bits(pt(0, 1)), 0);
        assert_eq!(i.pixel_bits(pt(0, -1)), 0);
        let mut i = i;
        i.write_pixel(pt(0, 1), 0xFFFF_FFFF);
        assert!(i.data().iter().all(|&b| b == 0));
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
        assert_eq!(i.depth(), d(8));
        assert_eq!(i.nchan(), 1);
        // The per-type tables describe exactly this descriptor:
        // the map channel is populated and no stale grey entry
        // (mask 255) survives from any other description.
        assert_eq!(i.mask_for(ChannelKind::Map), 0xFF);
        assert_eq!(i.nbits_for(ChannelKind::Map), 8);
        assert_eq!(i.mask_for(ChannelKind::Grey), 0);
        assert_eq!(i.nbits_for(ChannelKind::Grey), 0);
    }

    #[test]
    fn argb32_zero_origin() {
        let i = Memimage::alloc(rect(0, 0, 1, 1), ARGB32).unwrap();
        assert_eq!(i.byte_offset(pt(0, 0)), 0);
    }
}
