// Actual upstream non-text Path data and geometry, not a rasterizer.
use libgfx_rust::path::{Path, PathVerb};
use libgfx_rust::{FloatPoint, FloatSize, WindingRule};

fn point(x: f32, y: f32) -> FloatPoint {
    FloatPoint { x, y }
}

pub fn path_fixture() {
    let mut path = Path::new();
    path.move_to(point(1.0, 2.0));
    path.line_to(point(11.0, 2.0));
    path.line_to(point(11.0, 7.0));
    path.line_to(point(1.0, 7.0));
    path.close();
    assert_eq!(
        path.verbs(),
        [
            PathVerb::Move,
            PathVerb::Line,
            PathVerb::Line,
            PathVerb::Line,
            PathVerb::Close,
            PathVerb::Move
        ]
    );
    assert_eq!(path.bounding_box(), [1.0, 2.0, 10.0, 5.0]);
    assert!((path.length() - 30.0).abs() < 0.01);
    assert!(path.contains(4.0, 4.0, WindingRule::Nonzero));
    assert!(!path.contains(0.0, 0.0, WindingRule::EvenOdd));
    assert_eq!(path.point_at_length(3.0).unwrap(), [4.0, 2.0, 1.0, 0.0]);
    let contour = path.contour_measures().next().unwrap();
    assert!((contour.length() - 30.0).abs() < 0.01);
    let id = path.identity();
    assert_eq!(path.identity(), id);
    let mut copied = path.clone();
    assert_ne!(copied.identity(), id);
    let copied_id = copied.identity();
    copied.line_to(point(13.0, 4.0));
    assert_ne!(copied.identity(), copied_id);

    let bytes = path.try_serialize_to_bytes().unwrap();
    let mut golden = vec![1, 0, 0, 0, 6, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 5, 0, 0, 0];
    for number in [1.0f32, 2.0, 11.0, 2.0, 11.0, 7.0, 1.0, 7.0, 1.0, 2.0] {
        golden.extend_from_slice(&number.to_le_bytes());
    }
    assert_eq!(bytes, golden);
    assert_eq!(Path::try_from_serialized_bytes(&bytes).unwrap(), path);
    for n in 0..bytes.len() {
        assert!(Path::try_from_serialized_bytes(&bytes[..n]).is_none());
    }
    let mut malformed = bytes.clone();
    malformed[0] = 2;
    assert!(Path::try_from_serialized_bytes(&malformed).is_none());
    malformed = bytes.clone();
    malformed[22] = 1; // verb alignment padding
    assert!(Path::try_from_serialized_bytes(&malformed).is_none());
    malformed = bytes.clone();
    malformed[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Path::try_from_serialized_bytes(&malformed).is_none());
    malformed = bytes.clone();
    malformed[24..28].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(Path::try_from_serialized_bytes(&malformed).is_none());
    malformed = bytes;
    malformed.push(0);
    assert!(Path::try_from_serialized_bytes(&malformed).is_none());

    // Well-framed input exceeding the native verb limit, still below the byte cap.
    let mut wide = vec![1, 0, 0, 0];
    for count in [4097u32, 4097, 0] {
        wide.extend_from_slice(&count.to_le_bytes());
    }
    wide.push(PathVerb::Move as u8);
    wide.extend(core::iter::repeat_n(PathVerb::Line as u8, 4096));
    wide.extend_from_slice(&[0; 3]);
    wide.extend(core::iter::repeat_n(0, 4097 * 8));
    assert!(wide.len() < 64 * 1024);
    assert!(Path::try_from_serialized_bytes(&wide).is_none());
    let mut wide_path = Path::new();
    wide_path.move_to(point(0.0, 0.0));
    for i in 1..=4096 {
        wide_path.line_to(point(i as f32, 0.0));
    }
    assert!(wide_path.try_serialize_to_bytes().is_none());
    assert!(Path::try_from_serialized_bytes(&vec![0; 64 * 1024 + 1]).is_none());

    let ellipse = Path::ellipse(point(0.0, 0.0), FloatSize { width: 4.0, height: 4.0 });
    assert!(ellipse.contains(0.0, 0.0, WindingRule::Nonzero));
    assert!((ellipse.length() - 8.0 * core::f32::consts::PI).abs() < 0.1);
    assert_eq!(Path::try_from_serialized_bytes(&ellipse.serialize_to_bytes()).unwrap(), ellipse);
    println!("r9 actual LibGfx Path: strict wire, shape bounds, hit test and measure ok");
}
