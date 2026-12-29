// Native runtime proof for actual pinned upstream LibGfx Rust numeric types.
// No display-list replay, renderer, IPC transport, or replacement algorithms.
use libgfx_rust::{
    AffineTransform, Color, CornerRadii, DoubleMatrix4x4, FloatPoint, FloatRect, IntPoint, IntRect,
    WindingRule,
};
use std::hint::black_box;

pub fn geometry_fixture() {
    let bounds = black_box(IntRect::new(2, 3, 10, 8));
    let clip = black_box(IntRect::new(7, 0, 10, 7));
    assert_eq!(bounds.intersected(clip), IntRect::new(7, 3, 5, 4));
    assert_eq!(bounds.united(clip), IntRect::new(2, 0, 15, 11));
    assert!(bounds.intersected(IntRect::new(12, 3, 1, 1)).is_empty());
    assert!(bounds.contains_point(IntPoint { x: 2, y: 3 }));
    assert!(!bounds.contains_point(IntPoint { x: 12, y: 11 }));

    let transform = black_box(AffineTransform::new(0.0, 2.0, -3.0, 0.0, 10.0, 20.0));
    let point = black_box(FloatPoint { x: 3.0, y: 2.0 });
    assert_eq!(transform.map_point(point), FloatPoint { x: 4.0, y: 26.0 });
    let reverse = transform.inverse().unwrap().map_point(transform.map_point(point));
    assert!((reverse.x - point.x).abs() < 0.00001);
    assert!((reverse.y - point.y).abs() < 0.00001);
    assert_eq!(
        transform.map_rect(FloatRect::new(0.0, 0.0, 4.0, 5.0)),
        FloatRect::new(-5.0, 20.0, 15.0, 8.0)
    );
    assert!(AffineTransform::new(1.0, 0.0, 0.0, 0.0, 0.0, 0.0).inverse().is_none());

    let matrix = DoubleMatrix4x4::translation(5.0, -3.0, 2.0)
        .multiplied(DoubleMatrix4x4::scale(2.0, 4.0, 0.5));
    let vector = black_box([1.0, 2.0, 8.0, 1.0]);
    assert_eq!(matrix.map_vector4(vector), [7.0, 5.0, 6.0, 1.0]);
    assert_eq!(matrix.determinant(), 4.0);
    assert_eq!(matrix.inverse().unwrap().map_vector4(matrix.map_vector4(vector)), vector);
    assert!(DoubleMatrix4x4::scale(1.0, 0.0, 1.0).inverse().is_none());

    let rotation = DoubleMatrix4x4::identity().rotated_z(black_box(core::f64::consts::FRAC_PI_2));
    let rotated = rotation.map_vector4([1.0, 0.0, 0.0, 1.0]);
    assert!(rotated[0].abs() < 1e-12 && (rotated[1] - 1.0).abs() < 1e-12);
    assert_eq!(rotated[2..], [0.0, 1.0]);

    let angle = black_box(1000.0f64);
    let (sin, cos) = libgfx_rust::trigonometry::sincos_f64(angle);
    assert_eq!((sin, cos), r9_native::sincos(angle));
    let angle32 = black_box(-1000.0f32);
    assert_eq!(libgfx_rust::trigonometry::sincos(angle32), r9_native::sincosf(angle32));

    let rounded = black_box(CornerRadii::uniform(4));
    let rect = IntRect::new(0, 0, 20, 10);
    assert!(!rounded.contains_int_point(IntPoint { x: 0, y: 0 }, rect));
    assert!(rounded.contains_int_point(IntPoint { x: 4, y: 0 }, rect));
    assert!(rounded.contains_float_point(FloatPoint { x: 10.0, y: 5.0 }, rect.to_float()));
    assert!(!rounded.contains_float_point(FloatPoint { x: 19.5, y: 9.5 }, rect.to_float()));

    let dst = black_box(Color::from_rgb(0, 0, 255));
    let src = black_box(Color::from_rgba(255, 0, 0, 128));
    assert_eq!(dst.blend(src), Color::from_rgb(128, 0, 127));
    assert_eq!(dst.blend(Color::TRANSPARENT), dst);
    assert_eq!(Color::TRANSPARENT.blend(src), src);
    assert_eq!(src.with_opacity(0.5).alpha(), 64);
    assert!(
        (Color::from_rgb(255, 255, 255).contrast_ratio(Color::from_rgb(0, 0, 0)) - 21.0).abs()
            < 1e-12
    );
    assert_eq!(WindingRule::from_raw(1), WindingRule::EvenOdd);
    assert_eq!(WindingRule::from_raw(99), WindingRule::Nonzero);
    println!(
        "r9 actual LibGfx Rust geometry: clipping, affine and 4x4 inverse, rounded corners and color ok"
    );
}
