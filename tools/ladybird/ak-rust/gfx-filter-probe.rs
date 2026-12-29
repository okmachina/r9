// Native proof of actual pinned LibGfx filter and genuine LibIPC data codec.
// No image rasterizer, IPC endpoint, descriptor or transport.
use libgfx_rust::filter::{
    Filter, FilterOperationType, MAXIMUM_FILTER_DEPTH, R9_FILTER_MAX_BYTES, R9_FILTER_MAX_NODES,
};
use libgfx_rust::{Color, ColorFilterType, FloatRect, IntRect, ScalingMode};
use libipc_rust::wire::{Decoder, Encoder};
use std::hint::black_box;

pub fn filter_fixture() {
    // The old numeric derive overlay is gone: the actual pinned Color and
    // IntRect encode/decode again, via the actual native-endian data codec.
    let color = black_box(Color::from_rgba(0x12, 0x34, 0x56, 0x78));
    let rect = IntRect::new(-4, 9, 11, 13);
    let mut wire = Encoder::new();
    wire.encode(&color).unwrap();
    wire.encode(&rect).unwrap();
    let (bytes, impossible_attachments) = wire.finish();
    assert!(impossible_attachments.is_empty());
    let mut expected = vec![0x56, 0x34, 0x12, 0x78];
    for n in [-4i32, 9, 11, 13] {
        expected.extend_from_slice(&n.to_le_bytes());
    }
    assert_eq!(bytes, expected);
    let mut decoder = Decoder::new(&bytes, []);
    assert_eq!(decoder.decode::<Color>().unwrap(), color);
    assert_eq!(decoder.decode::<IntRect>().unwrap(), rect);
    assert!(decoder.is_at_end());

    // Independent wire goldens, not just symmetric encode/decode.
    let flood = Filter::Flood { color, opacity: 0.5 };
    assert_eq!(flood.serialize(), [3, 0x56, 0x34, 0x12, 0x78, 0, 0, 0, 0x3f]);
    let offset = Filter::Offset { dx: 2.0, dy: -3.0, input: None };
    assert_eq!(offset.serialize(), [14, 0, 0, 0, 0x40, 0, 0, 0x40, 0xc0, 0]);
    let source = FloatRect::new(4.0, 5.0, 8.0, 9.0);
    assert_eq!(offset.output_bounds(source), Some(FloatRect::new(6.0, 2.0, 8.0, 9.0)));

    let graph = Filter::compose(
        Filter::color(ColorFilterType::Invert, 0.5, Some(offset)),
        Filter::Image {
            frame_id: 7,
            src_rect: rect,
            dest_rect: source,
            scaling_mode: ScalingMode::Bilinear,
        },
    );
    let bytes = graph.serialize_within_maximum_depth().unwrap();
    assert_eq!(Filter::deserialize(&bytes), Some(graph));
    for count in 0..bytes.len() {
        assert!(Filter::deserialize(&bytes[..count]).is_none(), "truncated graph");
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(Filter::deserialize(&trailing).is_none());
    assert!(Filter::deserialize(&[255]).is_none());
    let mut bad_bool = Filter::Offset { dx: 1.0, dy: 0.0, input: None }.serialize();
    *bad_bool.last_mut().unwrap() = 2;
    assert!(Filter::deserialize(&bad_bool).is_none());

    let color_graph =
        Filter::hue_rotate(45.0, Some(Filter::color(ColorFilterType::Invert, 1.0, None)));
    let color_bytes = color_graph.serialize();
    assert!(!Filter::serialized_may_affect_output_bounds(&color_bytes));
    assert!(Filter::serialized_may_affect_output_bounds(&bad_bool));

    let table =
        Filter::ColorTable { a: Some(Box::new([17; 256])), r: None, g: None, b: None, input: None };
    let mut bad_table = table.serialize();
    bad_table[2..6].copy_from_slice(&255u32.to_ne_bytes());
    assert!(Filter::deserialize(&bad_table).is_none());
    let mut huge_count = vec![FilterOperationType::Merge as u8];
    huge_count.extend_from_slice(&u32::MAX.to_ne_bytes());
    assert!(Filter::deserialize(&huge_count).is_none());

    // The native stack is intentionally small. Actual validated walks must
    // handle the documented boundary, reject beyond it, and fail closed
    // in the serialized bounds query (which upstream walks recursively).
    let mut graph = Filter::hue_rotate(0.0, None);
    for _ in 1..MAXIMUM_FILTER_DEPTH {
        graph = Filter::hue_rotate(0.0, Some(graph));
    }
    let bytes = graph.serialize_within_maximum_depth().unwrap();
    assert_eq!(Filter::deserialize(&bytes), Some(graph));
    assert!(!Filter::serialized_may_affect_output_bounds(&bytes));
    let mut deep = Vec::new();
    for _ in 0..(MAXIMUM_FILTER_DEPTH * 10) {
        deep.push(FilterOperationType::HueRotate as u8);
        deep.extend_from_slice(&0f32.to_ne_bytes());
        deep.push(1);
    }
    deep.extend_from_slice(&Filter::hue_rotate(0.0, None).serialize());
    assert!(deep.len() < R9_FILTER_MAX_BYTES);
    assert!(Filter::deserialize(&deep).is_none());
    assert!(Filter::serialized_may_affect_output_bounds(&deep));

    let wide =
        Filter::Merge { inputs: vec![Some(Filter::Merge { inputs: vec![] }); R9_FILTER_MAX_NODES] };
    let raw = wide.serialize();
    assert!(raw.len() < R9_FILTER_MAX_BYTES);
    assert!(wide.serialize_within_maximum_depth().is_none());
    assert!(Filter::deserialize(&raw).is_none());
    assert!(Filter::deserialize(&vec![0; R9_FILTER_MAX_BYTES + 1]).is_none());
    println!(
        "r9 actual LibGfx Rust filter: genuine data codec, graph bounds, depth and malformed inputs ok"
    );
}
