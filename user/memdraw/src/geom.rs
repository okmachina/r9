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

    /// `Dx(r)`: width of the rectangle.
    pub const fn dx(&self) -> i32 {
        self.max.x - self.min.x
    }

    /// `Dy(r)`: height of the rectangle.
    pub const fn dy(&self) -> i32 {
        self.max.y - self.min.y
    }
}

/// `rectXrect(r, s)`: do the rectangles overlap?
pub const fn rect_x_rect(r: Rectangle, s: Rectangle) -> bool {
    r.min.x < s.max.x && s.min.x < r.max.x && r.min.y < s.max.y && s.min.y < r.max.y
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
/// the semantics are identical.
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
}
