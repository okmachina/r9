//! Points and rectangles, from `sys/include/draw.h`, plus
//! `rectclip` translated from `sys/src/libdraw/rectclip.c` and the
//! rectangle predicates from `sys/src/libdraw/arith.c`.

/// A point in image coordinates (`struct Point` in draw.h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// `Pt(x, y)`.
pub const fn pt(x: i32, y: i32) -> Point {
    Point { x, y }
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
}

/// A rectangle (`struct Rectangle` in draw.h): `min` is inclusive,
/// `max` is exclusive, as in Plan 9.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rectangle {
    pub min: Point,
    pub max: Point,
}

/// `Rect(x0, y0, x1, y1)`.
pub const fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Rectangle {
    Rectangle { min: pt(x0, y0), max: pt(x1, y1) }
}

impl Rectangle {
    pub const fn new(min: Point, max: Point) -> Rectangle {
        Rectangle { min, max }
    }

    /// `Dx(r)`: width of the rectangle, widened to `i64`.
    /// Upstream computes this in an `int`, where a span such as
    /// `(i32::MIN, i32::MAX)` wraps; here the extent is exact for
    /// every representable rectangle, and callers that need a
    /// narrower type validate the widened value explicitly rather
    /// than inheriting a wrapped or clamped one (#492).
    pub const fn dx(&self) -> i64 {
        self.max.x as i64 - self.min.x as i64
    }

    /// `Dy(r)`: height of the rectangle, widened to `i64`; see
    /// [`Rectangle::dx`].
    pub const fn dy(&self) -> i64 {
        self.max.y as i64 - self.min.y as i64
    }

    /// Whether the rectangle is inverted: `min` exceeds `max` on
    /// either axis. Inverted rectangles are invalid input to the
    /// clipping and overlap predicates, which reject them
    /// explicitly instead of letting the strict-inequality
    /// comparisons read them as overlapping (#492).
    pub const fn is_inverted(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y
    }

    /// Whether the rectangle has positive area: not inverted, with
    /// a positive extent on both axes (widened, so exact).
    pub const fn has_area(&self) -> bool {
        self.dx() > 0 && self.dy() > 0
    }
}

/// `rectXrect(r, s)`: do the rectangles overlap? Both rectangles
/// must have positive area: an empty rectangle overlaps nothing,
/// and an inverted rectangle is rejected rather than overlapping
/// by accident of the comparisons (#492). Upstream's macro does
/// not make these checks; this is a fail-closed divergence, safe
/// because every upstream caller clips or allocates only
/// positive-area rectangles.
pub const fn rect_x_rect(r: Rectangle, s: Rectangle) -> bool {
    r.has_area()
        && s.has_area()
        && r.min.x < s.max.x
        && s.min.x < r.max.x
        && r.min.y < s.max.y
        && s.min.y < r.max.y
}

/// `rectinrect(r, big)`: is `r` entirely inside `big`?
pub const fn rect_in_rect(r: Rectangle, big: Rectangle) -> bool {
    big.min.x <= r.min.x && r.max.x <= big.max.x && big.min.y <= r.min.y && r.max.y <= big.max.y
}

/// `ptinrect(p, r)`: is the point inside the rectangle?
pub const fn pt_in_rect(p: Point, r: Rectangle) -> bool {
    r.min.x <= p.x && p.x < r.max.x && r.min.y <= p.y && p.y < r.max.y
}

/// `rectclip(rp, b)`: clip `rp` to `b` in place; returns whether the
/// rectangles overlapped (and `rp` is now their intersection).
/// Translated from `rectclip.c`, which inlines `rectXrect` for speed;
/// the overlap test is [`rect_x_rect`], so empty or inverted input
/// on either side is a non-overlap and leaves `rp` unchanged (#492).
pub fn rectclip(rp: &mut Rectangle, b: Rectangle) -> bool {
    if !rect_x_rect(*rp, b) {
        return false;
    }
    if rp.min.x < b.min.x {
        rp.min.x = b.min.x;
    }
    if rp.min.y < b.min.y {
        rp.min.y = b.min.y;
    }
    if rp.max.x > b.max.x {
        rp.max.x = b.max.x;
    }
    if rp.max.y > b.max.y {
        rp.max.y = b.max.y;
    }
    true
}

/// `drawreplxy(min, max, x)` from `sys/src/libdraw/drawrepl.c`:
/// the representative of `x` in `[min, max)` under tiling with
/// period `max - min`. Upstream computes `(x - min) % (max -
/// min)` in an `int`, adding the period when the C remainder is
/// negative; here the arithmetic is widened and the remainder is
/// Euclidean, which is the same result without the overflow.
/// A non-positive period cannot tile; upstream divides by zero,
/// here the result is `min`.
pub fn drawreplxy(min: i32, max: i32, x: i32) -> i32 {
    let span = i64::from(max) - i64::from(min);
    if span <= 0 {
        return min;
    }
    (i64::from(min) + (i64::from(x) - i64::from(min)).rem_euclid(span)) as i32
}

/// `drawrepl(r, p)` from drawrepl.c: move `p` into `r` by
/// tiling on both axes.
pub fn drawrepl(r: Rectangle, p: Point) -> Point {
    pt(drawreplxy(r.min.x, r.max.x, p.x), drawreplxy(r.min.y, r.max.y, p.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_intersection() {
        let mut r = rect(-5, -5, 10, 10);
        assert!(rectclip(&mut r, rect(0, 0, 8, 20)));
        assert_eq!(r, rect(0, 0, 8, 10));
    }

    #[test]
    fn clip_no_overlap_leaves_rect() {
        let mut r = rect(0, 0, 4, 4);
        assert!(!rectclip(&mut r, rect(4, 0, 9, 9)));
        assert_eq!(r, rect(0, 0, 4, 4));
    }

    #[test]
    fn predicates() {
        let big = rect(0, 0, 100, 100);
        assert!(rect_in_rect(rect(10, 10, 20, 20), big));
        assert!(!rect_in_rect(rect(-1, 10, 20, 20), big));
        assert!(pt_in_rect(pt(99, 99), big));
        assert!(!pt_in_rect(pt(100, 99), big));
        assert_eq!(big.dx(), 100);
        assert_eq!(big.dy(), 100);
    }

    #[test]
    fn clip_inverted_is_not_overlap() {
        // #492 witness: an inverted subject read as overlapping
        // under the raw comparisons and came back "clipped" to
        // itself. Inverted input is rejected, rect unchanged.
        let mut r = rect(3, 0, 1, 2);
        assert!(r.is_inverted());
        assert!(!rectclip(&mut r, rect(0, 0, 4, 4)));
        assert_eq!(r, rect(3, 0, 1, 2));
        // An inverted clip bound is likewise a non-overlap.
        let mut r = rect(0, 0, 2, 2);
        assert!(!rectclip(&mut r, rect(4, 4, 0, 0)));
        assert_eq!(r, rect(0, 0, 2, 2));
        assert!(!rect_x_rect(rect(3, 0, 1, 2), rect(0, 0, 4, 4)));
    }

    #[test]
    fn clip_empty_is_not_overlap() {
        // #492: nonpositive overlap is defined explicitly — an
        // empty rectangle overlaps nothing, even strictly inside
        // the bound, and is left unchanged.
        let mut r = rect(1, 0, 1, 1);
        assert!(!r.is_inverted());
        assert!(!r.has_area());
        assert!(!rectclip(&mut r, rect(0, 0, 4, 4)));
        assert_eq!(r, rect(1, 0, 1, 1));
        assert!(!rect_x_rect(rect(1, 0, 1, 1), rect(0, 0, 4, 4)));
    }

    #[test]
    fn repl_wraps_into_range() {
        assert_eq!(drawreplxy(0, 4, 0), 0);
        assert_eq!(drawreplxy(0, 4, 5), 1);
        assert_eq!(drawreplxy(0, 4, -1), 3);
        assert_eq!(drawreplxy(2, 6, 2), 2);
        assert_eq!(drawreplxy(2, 6, 1), 5);
        assert_eq!(drawreplxy(2, 6, 10), 2);
        assert_eq!(drawrepl(rect(2, 3, 6, 7), pt(7, -1)), pt(3, 3));
        // A degenerate period cannot tile; it yields min rather
        // than dividing by zero as upstream would.
        assert_eq!(drawreplxy(4, 4, 9), 4);
    }

    #[test]
    fn extreme_extents_are_widened_not_wrapped() {
        // #492 witness: dx() on this span panicked on signed
        // overflow in debug builds and wrapped in release. The
        // widened extent is exact.
        let wide = rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert_eq!(wide.dx(), i64::from(i32::MAX) - i64::from(i32::MIN));
        assert_eq!(wide.dy(), i64::from(i32::MAX) - i64::from(i32::MIN));
        assert!(wide.has_area());
        let inverted = rect(i32::MAX, 0, i32::MIN, 1);
        assert_eq!(inverted.dx(), i64::from(i32::MIN) - i64::from(i32::MAX));
        assert!(inverted.is_inverted());
        assert!(!inverted.has_area());
    }
}
