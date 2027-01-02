//! The rasteriser: `memimagedraw` and its clipping, translated
//! from `sys/src/libmemdraw/draw.c` at the pin recorded in
//! `PROVENANCE.md`, with `drawrepl`/`drawreplxy` from
//! `sys/src/libdraw/drawrepl.c` (in [`crate::geom`]).
//!
//! ## What is ported, and how
//!
//! Upstream `memimagedraw` clips with `drawclip`, then tries a
//! chain of specialised sub-drawers (`hwdraw`, `memoptdraw`,
//! `chardraw`) before falling back to the general `alphadraw`,
//! which streams scanlines through per-format reader/writer
//! function pointers and one of twelve `alphacalc*` combiners
//! chosen by operator. This port keeps `drawclip` line-faithful
//! and implements the general case directly, per pixel:
//!
//! - a pixel is read as a raw value and expanded to RGBA bytes
//!   by the same conversion the readers perform
//!   ([`Memimage::img_to_rgba`], bit replication per channel,
//!   alpha 0xFF where the image has no alpha channel);
//! - the mask contributes one byte: its alpha channel if it has
//!   one (`readalphafn`), otherwise its grey value — its grey
//!   channel, or the `RGB2K` luma of its colour (`greymaskread`);
//! - the combiner is the `alphacalc*` function upstream's table
//!   selects for the operator, with upstream's `MUL` rounding;
//! - the result is packed back through
//!   [`Memimage::rgba_to_img`] and stored, which is what the
//!   writers do (truncate each channel to its width).
//!
//! The specialised sub-drawers are optimisations, not
//! semantics: `memoptdraw` handles cases the general path
//! computes identically (a simple opaque source over an opaque
//! mask is `alphacalc11` with unit factors), `chardraw` is the
//! boolean-mask text fast path, and the `boolcalc`/`boolcopy`
//! variants differ from `alphacalc` only in that a 1-bit mask's
//! expanded alpha is always 0 or 255, which the general path
//! also sees. `hwdraw` is a hook for hardware drivers and is
//! always false in libmemdraw itself. The early returns in
//! `memimagedraw` for simple transparent sources and zero masks
//! are likewise no-op shortcuts the general path reproduces
//! (`MUL(255, x) == x`, `MUL(0, x) == 0`). None of them are
//! ported; the per-pixel path is the semantics.
//!
//! Plan 9's draw model is premultiplied: a pixel's colour
//! channels are understood to be already scaled by its alpha,
//! and the combiners are written in that form (in `SoverD` the
//! source colour is scaled by the mask alone, its alpha already
//! being in it). Callers composing non-premultiplied data must
//! premultiply first, exactly as upstream's callers do.
//!
//! Two upstream behaviours are deliberately not reproduced:
//! the combiners' two-term sums are assigned to `uchar` in C
//! and wrap; that wrap is preserved (see [`calc`]). But
//! `drawclip`'s coordinate shuffling is *not* widened the way
//! the core's sizing is: it uses the same wrapping `int`
//! arithmetic as upstream, because every value it produces is
//! immediately clipped against a real image rectangle, and an
//! out-of-range intermediate can only clip to empty. The
//! decisions — the clip results — go through [`rectclip`],
//! which is exact.
//!
//! Colour-map images fail closed: if the destination, source
//! or mask descriptor contains a Map component, a draw that
//! survives clipping returns
//! [`Error::UnsupportedChannel`] before any pixel is written,
//! because conversion needs the colour map (deferred with
//! `cmap.c`). A draw that clips to nothing is still a no-op
//! success, map or not.
//!
//! Aliasing: upstream permits `src == dst` (a self-copy scroll)
//! and buffers scanlines to make it safe. Safe Rust cannot pass
//! one image as both `&Memimage` and `&mut Memimage`, so the
//! entry point takes distinct images and [`Memimage::draw_self`]
//! covers the aliased case by snapshotting the image first —
//! the same guarantee upstream's buffering gives, at copy cost.

use core::fmt;

use crate::geom::{Point, Rectangle, drawrepl, pt, rectclip};
use crate::memimage::{Error, ImageFlags, Memimage, rgb2k};

/// A Porter–Duff compositing operator (`enum Drawop` in
/// draw.h). The variant values are upstream's bit combinations,
/// preserved exactly: each is a set of the four primitive
/// factors `SinD` (8), `DinS` (4), `SoutD` (2) and `DoutS` (1),
/// and the twelve representable combinations are exactly the
/// twelve variants. The wire form crosses the boundary only
/// through [`DrawOp::to_wire`] and the checked
/// `TryFrom<u32>`; there is no raw-integer operator anywhere in
/// the API (the #485 typed-interface rule).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum DrawOp {
    /// `Clear`: the result is transparent black, whatever the
    /// source and mask.
    Clear = 0,
    /// `DoutS`: destination where the source is absent.
    DoutS = 1,
    /// `SoutD`: source where the destination is absent.
    SoutD = 2,
    /// `SxorD`: source and destination in the parts the other
    /// does not cover.
    SxorD = 3,
    /// `DinS`: destination where the source is present.
    DinS = 4,
    /// `D`: the destination, unchanged.
    D = 5,
    /// `DatopS`: destination atop source.
    DatopS = 6,
    /// `DoverS`: destination over source.
    DoverS = 7,
    /// `SinD`: source where the destination is present.
    SinD = 8,
    /// `SatopD`: source atop destination.
    SatopD = 9,
    /// `S`: the source, replacing the destination.
    S = 10,
    /// `SoverD`: source over destination — the usual draw.
    SoverD = 11,
}

impl DrawOp {
    /// The upstream `Drawop` value of this operator.
    pub const fn to_wire(self) -> u32 {
        self as u32
    }
}

/// The error returned when a raw integer is not one of the
/// twelve `Drawop` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InvalidDrawOp;

impl fmt::Display for InvalidDrawOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid draw operator")
    }
}

impl core::error::Error for InvalidDrawOp {}

impl TryFrom<u32> for DrawOp {
    type Error = InvalidDrawOp;

    fn try_from(op: u32) -> Result<DrawOp, InvalidDrawOp> {
        Ok(match op {
            0 => DrawOp::Clear,
            1 => DrawOp::DoutS,
            2 => DrawOp::SoutD,
            3 => DrawOp::SxorD,
            4 => DrawOp::DinS,
            5 => DrawOp::D,
            6 => DrawOp::DatopS,
            7 => DrawOp::DoverS,
            8 => DrawOp::SinD,
            9 => DrawOp::SatopD,
            10 => DrawOp::S,
            11 => DrawOp::SoverD,
            _ => return Err(InvalidDrawOp),
        })
    }
}

/// Upstream's `MUL(x, y, t)`: `(x*y + 128)` rounded by the
/// `(t + (t>>8)) >> 8` correction — the draw code's multiply of
/// two bytes, giving 0..=255, with `MUL(255, x) == x` and
/// `MUL(0, x) == 0` exactly.
fn mul(x: u32, y: u32) -> u32 {
    let t = x * y + 128;
    (t + (t >> 8)) >> 8
}

/// One pixel expanded to RGBA bytes, the draw code's `Buffer`
/// quantum: colour channels as stored (premultiplied, in the
/// draw model), alpha 0xFF where the image has none.
#[derive(Clone, Copy, Default)]
struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Rgba {
    fn unpack(word: u32) -> Rgba {
        Rgba { r: (word >> 24) as u8, g: (word >> 16) as u8, b: (word >> 8) as u8, a: word as u8 }
    }

    fn pack(self) -> u32 {
        (u32::from(self.r) << 24)
            | (u32::from(self.g) << 16)
            | (u32::from(self.b) << 8)
            | u32::from(self.a)
    }
}

/// Read the pixel at `p` in `img` expanded to RGBA bytes — the
/// readers' conversion, via [`Memimage::img_to_rgba`].
fn read_rgba(img: &Memimage, p: Point) -> Result<Rgba, Error> {
    img.img_to_rgba(img.read_pixel(p)).map(Rgba::unpack).ok_or(Error::UnsupportedChannel)
}

/// The grey value of an expanded pixel of `img`: its grey
/// channel if it has one, else the `RGB2K` luma of its colour.
/// This is the value the mask reader and the grey conversion
/// produce for the pixel.
fn grey_of(img: &Memimage, px: Rgba) -> u8 {
    if img.flags().contains(ImageFlags::GREY) {
        px.r
    } else {
        rgb2k(u32::from(px.r), u32::from(px.g), u32::from(px.b)) as u8
    }
}

/// The mask byte for the pixel at `p`: the mask's alpha channel
/// if it has one, else its grey value (upstream's
/// `readalphafn`/`greymaskread` split).
fn mask_alpha(mask: &Memimage, p: Point) -> Result<u8, Error> {
    let px = read_rgba(mask, p)?;
    if mask.flags().contains(ImageFlags::ALPHA) { Ok(px.a) } else { Ok(grey_of(mask, px)) }
}

/// The `alphacalc*` combiner upstream's table selects for
/// `op`, applied to one pixel. `s`/`d` are the expanded source
/// and destination, `sg`/`dg` their grey values, `m` the mask
/// byte; the result is the new destination pixel (RGBA and
/// grey). When the destination is grey, upstream's combiners
/// compute only the grey (and alpha) lanes; the colour lanes
/// here are computed anyway and discarded by the caller, which
/// is value-identical. Two-term sums wrap in `u8`, as the C
/// assignment to `uchar` wraps.
fn calc(op: DrawOp, s: Rgba, sg: u8, m: u8, d: Rgba, dg: u8) -> (Rgba, u8) {
    let (sa, ma, da) = (u32::from(s.a), u32::from(m), u32::from(d.a));
    let combine = |fs: u32, fd: u32, sc: u8, dc: u8| -> u8 {
        (mul(fs, u32::from(sc)) as u8).wrapping_add(mul(fd, u32::from(dc)) as u8)
    };
    let scale = |f: u32, c: u8| -> u8 { mul(f, u32::from(c)) as u8 };
    match op {
        DrawOp::Clear => (Rgba::default(), 0),
        DrawOp::D => (d, dg),
        // alphacalc14: scale the destination by a factor from
        // the source and mask alphas.
        DrawOp::DoutS | DrawOp::DinS => {
            let mut fd = mul(sa, ma);
            if op == DrawOp::DoutS {
                fd = 255 - fd;
            }
            (
                Rgba { r: scale(fd, d.r), g: scale(fd, d.g), b: scale(fd, d.b), a: scale(fd, d.a) },
                scale(fd, dg),
            )
        }
        // alphacalc2810: the source, scaled by the mask and
        // (except for plain S) by the destination alpha or its
        // complement.
        DrawOp::SoutD | DrawOp::SinD | DrawOp::S => {
            let fs = match op {
                DrawOp::S => ma,
                DrawOp::SinD => mul(ma, da),
                _ => mul(ma, 255 - da),
            };
            (
                Rgba { r: scale(fs, s.r), g: scale(fs, s.g), b: scale(fs, s.b), a: scale(fs, s.a) },
                scale(fs, sg),
            )
        }
        // alphacalc3679: both terms present, with per-operator
        // factors.
        DrawOp::SxorD | DrawOp::DatopS | DrawOp::DoverS | DrawOp::SatopD => {
            let fs = if op == DrawOp::SatopD { mul(ma, da) } else { mul(ma, 255 - da) };
            let fd = if op == DrawOp::DoverS {
                255
            } else {
                let t = mul(sa, ma);
                if op == DrawOp::DatopS { t } else { 255 - t }
            };
            (
                Rgba {
                    r: combine(fs, fd, s.r, d.r),
                    g: combine(fs, fd, s.g, d.g),
                    b: combine(fs, fd, s.b, d.b),
                    a: combine(fs, fd, s.a, d.a),
                },
                combine(fs, fd, sg, dg),
            )
        }
        // alphacalc11: source over destination.
        DrawOp::SoverD => {
            let fd = 255 - mul(sa, ma);
            (
                Rgba {
                    r: combine(ma, fd, s.r, d.r),
                    g: combine(ma, fd, s.g, d.g),
                    b: combine(ma, fd, s.b, d.b),
                    a: combine(ma, fd, s.a, d.a),
                },
                combine(ma, fd, sg, dg),
            )
        }
    }
}

/// `drawclip` from draw.c, line-faithful (see the module
/// comment on its arithmetic). Clips `r` against the
/// destination, then against the source and mask, adjusting
/// the points and the source/mask rectangles to match; on
/// return true, `sr` and `mr` are the source and mask
/// rectangles corresponding to the clipped `r`, with `sr.min`
/// moved inside the source (tiling it there if it replicates).
/// `mask == None` is upstream's `memopaque`: a 1x1 replicated
/// all-ones image with the effectively unbounded clipr
/// `memimageinit` gives it.
#[allow(clippy::too_many_arguments)]
fn drawclip(
    dst: &Memimage,
    r: &mut Rectangle,
    src: &Memimage,
    p0: &mut Point,
    mask: Option<&Memimage>,
    p1: &mut Point,
    sr: &mut Rectangle,
    mr: &mut Rectangle,
) -> bool {
    // memopaque's geometry, from memimageinit.
    let (mask_r, mask_clipr, mask_repl) = match mask {
        Some(m) => (m.r(), m.clipr(), m.replicated()),
        None => (
            Rectangle::new(pt(0, 0), pt(1, 1)),
            Rectangle::new(pt(-0x3FF_FFFF, -0x3FF_FFFF), pt(0x3FF_FFFF, 0x3FF_FFFF)),
            true,
        ),
    };
    if r.min.x >= r.max.x || r.min.y >= r.max.y {
        return false;
    }
    let splitcoords = p0.x != p1.x || p0.y != p1.y;
    /* clip to destination */
    let rmin = r.min;
    if !rectclip(r, dst.r()) || !rectclip(r, dst.clipr()) {
        return false;
    }
    /* move mask point */
    p1.x = p1.x.wrapping_add(r.min.x.wrapping_sub(rmin.x));
    p1.y = p1.y.wrapping_add(r.min.y.wrapping_sub(rmin.y));
    /* move source point */
    p0.x = p0.x.wrapping_add(r.min.x.wrapping_sub(rmin.x));
    p0.y = p0.y.wrapping_add(r.min.y.wrapping_sub(rmin.y));
    /* map destination rectangle into source */
    sr.min = *p0;
    sr.max.x = p0.x.wrapping_add(r.dx() as i32);
    sr.max.y = p0.y.wrapping_add(r.dy() as i32);
    /* sr is r in source coordinates; clip to source */
    if !src.replicated() && !rectclip(sr, src.r()) {
        return false;
    }
    if !rectclip(sr, src.clipr()) {
        return false;
    }
    /* compute and clip rectangle in mask */
    if splitcoords {
        /* move mask point with source */
        p1.x = p1.x.wrapping_add(sr.min.x.wrapping_sub(p0.x));
        p1.y = p1.y.wrapping_add(sr.min.y.wrapping_sub(p0.y));
        mr.min = *p1;
        mr.max.x = p1.x.wrapping_add(sr.dx() as i32);
        mr.max.y = p1.y.wrapping_add(sr.dy() as i32);
        let omr = *mr;
        /* mr is now rectangle in mask; clip it */
        if !mask_repl && !rectclip(mr, mask_r) {
            return false;
        }
        if !rectclip(mr, mask_clipr) {
            return false;
        }
        /* reflect any clips back to source */
        sr.min.x = sr.min.x.wrapping_add(mr.min.x.wrapping_sub(omr.min.x));
        sr.min.y = sr.min.y.wrapping_add(mr.min.y.wrapping_sub(omr.min.y));
        sr.max.x = sr.max.x.wrapping_add(mr.max.x.wrapping_sub(omr.max.x));
        sr.max.y = sr.max.y.wrapping_add(mr.max.y.wrapping_sub(omr.max.y));
        *p1 = mr.min;
    } else {
        if !mask_repl && !rectclip(sr, mask_r) {
            return false;
        }
        if !rectclip(sr, mask_clipr) {
            return false;
        }
        *p1 = sr.min;
    }

    /* move source clipping back to destination */
    let delta = pt(r.min.x.wrapping_sub(p0.x), r.min.y.wrapping_sub(p0.y));
    r.min.x = sr.min.x.wrapping_add(delta.x);
    r.min.y = sr.min.y.wrapping_add(delta.y);
    r.max.x = sr.max.x.wrapping_add(delta.x);
    r.max.y = sr.max.y.wrapping_add(delta.y);

    /* move source rectangle so sr->min is in src->r */
    if src.replicated() {
        // Widened before translating: near the i32 limits the
        // tiling delta itself does not fit in i32 (a source at
        // i32::MAX and an sr near i32::MIN differ by ~2^32), so
        // compute the delta in i64 from the tiled min, which
        // drawreplxy returns exact and in range. The far edge
        // narrows with the same wrap as the rest of drawclip:
        // a tiled window may legitimately extend past the
        // limit, and every consumer works from sr.min plus a
        // count, re-tiling per pixel — sr.dx() truncated back
        // to i32 below recovers the true width.
        let tx = crate::geom::drawreplxy(src.r().min.x, src.r().max.x, sr.min.x);
        let ty = crate::geom::drawreplxy(src.r().min.y, src.r().max.y, sr.min.y);
        let dx = i64::from(tx) - i64::from(sr.min.x);
        let dy = i64::from(ty) - i64::from(sr.min.y);
        sr.max.x = (i64::from(sr.max.x) + dx) as i32;
        sr.max.y = (i64::from(sr.max.y) + dy) as i32;
        sr.min.x = tx;
        sr.min.y = ty;
    }
    *p0 = sr.min;

    /* move mask point so it is in mask->r */
    *p1 = drawrepl(mask_r, *p1);
    mr.min = *p1;
    mr.max.x = p1.x.wrapping_add(sr.dx() as i32);
    mr.max.y = p1.y.wrapping_add(sr.dy() as i32);

    true
}

/// `memimagedraw(dst, r, src, p0, mask, p1, op)` from draw.c:
/// draw `src` through `mask` onto `dst` in rectangle `r`, with
/// `p0` the source point corresponding to `r.min` and the mask
/// given as an image with its corresponding point (or `None`
/// for upstream's opaque mask). The operator is the typed
/// [`DrawOp`]. Everything is clipped as upstream clips it; a
/// draw that clips to nothing succeeds and changes nothing.
///
/// The destination is a separate image from the source and
/// mask; for a draw within one image use
/// [`Memimage::draw_self`].
pub fn memimagedraw(
    dst: &mut Memimage,
    r: Rectangle,
    src: &Memimage,
    p0: Point,
    mask: Option<(&Memimage, Point)>,
    op: DrawOp,
) -> Result<(), Error> {
    let (mask_img, p1) = match mask {
        Some((m, p)) => (Some(m), p),
        None => (None, p0),
    };
    let (mut r, mut p0, mut p1) = (r, p0, p1);
    let (mut sr, mut mr) = (Rectangle::default(), Rectangle::default());
    if !drawclip(dst, &mut r, src, &mut p0, mask_img, &mut p1, &mut sr, &mut mr) {
        return Ok(());
    }
    // Fail closed on colour-map images before writing anything
    // (see the module comment).
    if dst.img_to_rgba(0).is_none()
        || src.img_to_rgba(0).is_none()
        || mask_img.is_some_and(|m| m.img_to_rgba(0).is_none())
    {
        return Err(Error::UnsupportedChannel);
    }
    let grey_dst = dst.flags().contains(ImageFlags::GREY);
    let dx = r.dx();
    let dy = r.dy();
    for oy in 0..dy {
        for ox in 0..dx {
            let dp = pt(r.min.x + ox as i32, r.min.y + oy as i32);
            let mut sp = pt(sr.min.x + ox as i32, sr.min.y + oy as i32);
            if src.replicated() {
                sp = drawrepl(src.r(), sp);
            }
            let m = match mask_img {
                None => 255,
                Some(mimg) => {
                    let mut mp = pt(mr.min.x + ox as i32, mr.min.y + oy as i32);
                    if mimg.replicated() {
                        mp = drawrepl(mimg.r(), mp);
                    }
                    mask_alpha(mimg, mp)?
                }
            };
            let s = read_rgba(src, sp)?;
            let d = read_rgba(dst, dp)?;
            let (out, og) = calc(op, s, grey_of(src, s), m, d, grey_of(dst, d));
            let out = if grey_dst { Rgba { r: og, g: og, b: og, a: out.a } } else { out };
            let val = dst.rgba_to_img(out.pack()).ok_or(Error::UnsupportedChannel)?;
            dst.write_pixel(dp, val);
        }
    }
    Ok(())
}

impl Memimage {
    /// Draw this image onto itself: `memimagedraw` with the
    /// image as its own source (and, if `mask_p1` is given, its
    /// own mask), for the self-copies (scrolls) upstream's
    /// scanline buffering makes safe. The image is snapshotted
    /// first, so the result is exactly as if the source and
    /// mask were read before any pixel was written.
    pub fn draw_self(
        &mut self,
        r: Rectangle,
        p0: Point,
        mask_p1: Option<Point>,
        op: DrawOp,
    ) -> Result<(), Error> {
        let snap = self.clone();
        let mask = mask_p1.map(|p1| (&snap, p1));
        memimagedraw(self, r, &snap, p0, mask, op)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::ChannelDescriptor;
    use crate::geom::rect;

    const GREY1: ChannelDescriptor = ChannelDescriptor::GREY1;
    const GREY8: ChannelDescriptor = ChannelDescriptor::GREY8;
    const CMAP8: ChannelDescriptor = ChannelDescriptor::CMAP8;
    const RGB24: ChannelDescriptor = ChannelDescriptor::RGB24;
    const RGBA32: ChannelDescriptor = ChannelDescriptor::RGBA32;

    fn img(r: Rectangle, chan: ChannelDescriptor) -> Memimage {
        Memimage::alloc(r, chan).unwrap()
    }

    /// Load a packed RGBA word into a 1x1 RGBA32 image.
    fn solid(word: u32) -> Memimage {
        let mut i = img(rect(0, 0, 1, 1), RGBA32);
        i.load(rect(0, 0, 1, 1), &word.to_le_bytes()).unwrap();
        i
    }

    #[test]
    fn draw_op_wire_round_trip() {
        for v in 0..=11u32 {
            assert_eq!(DrawOp::try_from(v).unwrap().to_wire(), v);
        }
        assert_eq!(DrawOp::try_from(12), Err(InvalidDrawOp));
        assert_eq!(DrawOp::try_from(u32::MAX), Err(InvalidDrawOp));
        assert_eq!(DrawOp::SoverD.to_wire(), 11);
        assert_eq!(DrawOp::Clear.to_wire(), 0);
    }

    #[test]
    fn mul_byte_multiply() {
        assert_eq!(mul(255, 255), 255);
        assert_eq!(mul(255, 0), 0);
        assert_eq!(mul(0, 255), 0);
        assert_eq!(mul(128, 128), 64);
        assert_eq!(mul(127, 255), 127);
        for x in 0..=255u32 {
            assert_eq!(mul(255, x), x);
            assert_eq!(mul(x, 255), x);
        }
    }

    #[test]
    fn fill_color_rgba32() {
        let mut i = img(rect(0, 0, 2, 2), RGBA32);
        i.fill_color(0x1122_3344).unwrap();
        // Pixel word 0x11223344 stored little-endian.
        assert_eq!(
            i.data(),
            [
                0x44, 0x33, 0x22, 0x11, 0x44, 0x33, 0x22, 0x11, 0x44, 0x33, 0x22, 0x11, 0x44, 0x33,
                0x22, 0x11
            ]
        );
    }

    #[test]
    fn fill_color_grey_and_nofill() {
        let mut i = img(rect(0, 0, 4, 1), GREY8);
        i.fill_color(0x8080_80FF).unwrap();
        assert_eq!(i.data(), [128, 128, 128, 128]);
        // Pure red through RGB2K.
        i.fill_color(0xFF00_00FF).unwrap();
        assert_eq!(i.data(), [76, 76, 76, 76]);
        // DNofill changes nothing.
        i.fill_color(crate::memimage::NOFILL).unwrap();
        assert_eq!(i.data(), [76, 76, 76, 76]);
        // GREY1 fills whole words with the replicated bit:
        // upstream's memsetl covers width*Dy words, padding
        // bits included.
        let mut b = img(rect(0, 0, 8, 1), GREY1);
        b.fill_color(0xFFFF_FFFF).unwrap();
        assert_eq!(b.data(), [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn fill_color_rgb24_rows() {
        // 2x1 at depth 24: 6 bytes of pixels in an 8-byte
        // (2-word) scanline; the padding stays zero.
        let mut i = img(rect(0, 0, 2, 1), RGB24);
        i.fill_color(0x1122_33FF).unwrap();
        assert_eq!(i.data(), [0x33, 0x22, 0x11, 0x33, 0x22, 0x11, 0, 0]);
    }

    #[test]
    fn fill_color_cmap_is_unsupported() {
        let mut i = img(rect(0, 0, 2, 1), CMAP8);
        assert_eq!(i.fill_color(0xFFFF_FFFF), Err(Error::UnsupportedChannel));
        assert!(i.data().iter().all(|&b| b == 0));
    }

    #[test]
    fn pixel_bits_replicates() {
        let mut i = img(rect(0, 0, 8, 1), GREY1);
        i.load(rect(0, 0, 8, 1), &[0b1010_0000]).unwrap();
        assert_eq!(i.pixel_bits(pt(0, 0)), 0xFFFF_FFFF);
        assert_eq!(i.pixel_bits(pt(1, 0)), 0);
        let s = solid(0x1122_3344);
        assert_eq!(s.pixel_bits(pt(0, 0)), 0x1122_3344);
    }

    #[test]
    fn conversion_expansion_and_truncation() {
        let i = img(rect(0, 0, 1, 1), ChannelDescriptor::RGB16);
        // All bits set expands to full bytes; alpha defaults.
        assert_eq!(i.img_to_rgba(0xFFFF), Some(0xFFFF_FFFF));
        // Red field 16/31 replicates to 132.
        assert_eq!(i.img_to_rgba(16 << 11), Some(0x8400_00FF));
        // Packing truncates to the top bits of each channel.
        assert_eq!(i.rgba_to_img(0xFF00_00FF), Some(0xF800));
        assert_eq!(i.rgba_to_img(0xFFFF_FFFF), Some(0xFFFF));
        // RGBA32 is the identity both ways.
        let j = img(rect(0, 0, 1, 1), RGBA32);
        assert_eq!(j.img_to_rgba(0x1122_3344), Some(0x1122_3344));
        assert_eq!(j.rgba_to_img(0x1122_3344), Some(0x1122_3344));
        // CMAP8 cannot convert without the map.
        let c = img(rect(0, 0, 1, 1), CMAP8);
        assert_eq!(c.img_to_rgba(0), None);
        assert_eq!(c.rgba_to_img(0), None);
    }

    #[test]
    fn draw_s_copies_and_clips() {
        let mut dst = img(rect(0, 0, 4, 4), RGBA32);
        let mut src = img(rect(0, 0, 2, 2), RGBA32);
        src.fill_color(0xFF00_00FF).unwrap();
        memimagedraw(&mut dst, rect(1, 1, 3, 3), &src, pt(0, 0), None, DrawOp::S).unwrap();
        assert_eq!(dst.read_pixel(pt(1, 1)), 0xFF00_00FF);
        assert_eq!(dst.read_pixel(pt(2, 2)), 0xFF00_00FF);
        assert_eq!(dst.read_pixel(pt(0, 0)), 0);
        assert_eq!(dst.read_pixel(pt(3, 3)), 0);
        // A rectangle hanging off the destination's corner is
        // clipped to the intersection, source point adjusted.
        memimagedraw(&mut dst, rect(-1, -1, 1, 1), &src, pt(0, 0), None, DrawOp::S).unwrap();
        assert_eq!(dst.read_pixel(pt(0, 0)), 0xFF00_00FF);
        // A draw wholly outside is a no-op success.
        memimagedraw(&mut dst, rect(10, 10, 12, 12), &src, pt(0, 0), None, DrawOp::S).unwrap();
    }

    #[test]
    fn draw_sover_premultiplied() {
        // Premultiplied half-alpha red over opaque blue:
        // out = s + (1 - sa) * d per channel.
        let mut dst = solid(0x0000_FFFF); // blue, opaque
        let src = solid(0x8000_0080); // red 128, alpha 128
        memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::SoverD).unwrap();
        // r = 128, b = MUL(127, 255) = 127, a = 128 + 127 = 255.
        assert_eq!(dst.read_pixel(pt(0, 0)), 0x8000_7FFF);
    }

    #[test]
    fn draw_douts_scales_destination() {
        let mut dst = solid(0xC800_00FF); // red 200, opaque
        let src = solid(0x0000_0080); // alpha 128
        memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::DoutS).unwrap();
        // fd = 255 - MUL(128, 255) = 127; r = MUL(127, 200) = 100,
        // a = MUL(127, 255) = 127.
        assert_eq!(dst.read_pixel(pt(0, 0)), 0x6400_007F);
    }

    #[test]
    fn draw_clear_and_d() {
        let mut dst = solid(0x1122_3344);
        let src = solid(0xFFFF_FFFF);
        memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::D).unwrap();
        assert_eq!(dst.read_pixel(pt(0, 0)), 0x1122_3344);
        memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::Clear).unwrap();
        assert_eq!(dst.read_pixel(pt(0, 0)), 0);
    }

    #[test]
    fn draw_through_grey1_mask() {
        // Boolean mask: left pixel masked in, right masked out.
        let mut mask = img(rect(0, 0, 2, 1), GREY1);
        mask.load(rect(0, 0, 2, 1), &[0b1000_0000]).unwrap();
        let mut src = img(rect(0, 0, 1, 1), GREY8);
        src.fill_color(0xC8C8_C8FF).unwrap(); // grey 200
        src.set_replicated(true);
        // A replicated image's clipr spans the plane, as
        // libdraw sets it; drawclip clips the source rectangle
        // against it even for replicated sources.
        src.set_clipr(rect(-100, -100, 100, 100));
        let mut dst = img(rect(0, 0, 2, 1), GREY8);
        dst.fill_color(0x3232_32FF).unwrap(); // grey 50
        memimagedraw(
            &mut dst,
            rect(0, 0, 2, 1),
            &src,
            pt(0, 0),
            Some((&mask, pt(0, 0))),
            DrawOp::SoverD,
        )
        .unwrap();
        let mut out = [0u8; 2];
        dst.unload(rect(0, 0, 2, 1), &mut out).unwrap();
        assert_eq!(out, [200, 50]);
    }

    #[test]
    fn draw_replicated_source_tiles() {
        let mut src = img(rect(0, 0, 1, 1), RGBA32);
        src.fill_color(0xFF00_00FF).unwrap();
        src.set_replicated(true);
        src.set_clipr(rect(-100, -100, 100, 100));
        let mut dst = img(rect(0, 0, 3, 2), RGBA32);
        // Source point starts outside the tile; drawclip moves
        // it inside and the reader wraps per pixel.
        memimagedraw(&mut dst, rect(0, 0, 3, 2), &src, pt(5, -3), None, DrawOp::S).unwrap();
        assert!(dst.data().as_chunks::<4>().0.iter().all(|px| px == &[0xFF, 0, 0, 0xFF]));
    }

    #[test]
    fn draw_replicated_source_at_i32_limit_tiles() {
        // Review witness on PR #502: a replicated source near
        // the i32 coordinate limit, drawn from a source point
        // near the opposite limit. The tiling delta is ~2^32
        // and does not fit in i32; widening before translating
        // keeps the draw exact instead of overflowing.
        let mut src = img(rect(i32::MAX - 3, 0, i32::MAX, 1), GREY8);
        src.load(rect(i32::MAX - 3, 0, i32::MAX, 1), &[10, 20, 30]).unwrap();
        src.set_replicated(true);
        src.set_clipr(rect(i32::MIN + 1, -1, i32::MAX, 2));
        // An explicit opaque replicated mask with a plane-wide
        // clipr: with no mask, drawclip clips the mask rectangle
        // (which starts at p0) against memopaque's bounded
        // clipr and the draw is empty before tiling, exactly as
        // upstream would clip it.
        let mut mask = img(rect(0, 0, 1, 1), GREY8);
        mask.fill_color(0xFFFF_FFFF).unwrap();
        mask.set_replicated(true);
        mask.set_clipr(rect(i32::MIN + 1, -1, i32::MAX, 2));
        let mut dst = img(rect(0, 0, 3, 1), GREY8);
        memimagedraw(
            &mut dst,
            rect(0, 0, 3, 1),
            &src,
            pt(i32::MIN + 1, 0),
            Some((&mask, pt(0, 0))),
            DrawOp::S,
        )
        .unwrap();
        let mut out = [0u8; 3];
        dst.unload(rect(0, 0, 3, 1), &mut out).unwrap();
        // The source point tiles to i32::MAX-2, so the window
        // reads 20, 30 and wraps to 10.
        assert_eq!(out, [20, 30, 10]);
    }

    #[test]
    fn draw_colour_onto_grey_converts() {
        let mut dst = img(rect(0, 0, 1, 1), GREY8);
        let src = solid(0xFF00_00FF); // opaque red
        memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::S).unwrap();
        assert_eq!(dst.read_pixel(pt(0, 0)), 76); // RGB2K(255,0,0)
    }

    #[test]
    fn draw_self_uses_snapshot() {
        let mut i = img(rect(0, 0, 4, 1), GREY8);
        i.load(rect(0, 0, 4, 1), &[10, 20, 30, 40]).unwrap();
        // Copy the left half one step right: without a snapshot
        // the second pixel would read the overwritten first.
        i.draw_self(rect(1, 0, 3, 1), pt(0, 0), None, DrawOp::S).unwrap();
        let mut out = [0u8; 4];
        i.unload(rect(0, 0, 4, 1), &mut out).unwrap();
        assert_eq!(out, [10, 10, 20, 40]);
    }

    #[test]
    fn draw_cmap_fails_closed() {
        let mut dst = img(rect(0, 0, 1, 1), RGBA32);
        let src = img(rect(0, 0, 1, 1), CMAP8);
        assert_eq!(
            memimagedraw(&mut dst, rect(0, 0, 1, 1), &src, pt(0, 0), None, DrawOp::S),
            Err(Error::UnsupportedChannel)
        );
        assert_eq!(dst.read_pixel(pt(0, 0)), 0);
    }
}
