// Actual pinned visual context tree, world transforms and bounded wire.
// No compositor replay/transport or arbitrary external peer publication.
use libcompositing_rust::{
    display_list::commands::{
        ClipNodeIndex, ContextRef, EffectNodeIndex, SpatialNodeIndex, VISUAL_VIEWPORT_NODE_INDEX,
    },
    visual_context::{
        ClipNodeData, ClipPathData, EffectNodeData, EffectsData, IncludeVisualViewportTransform,
        SpatialData, TransformData, VisualContextTree, WorldTransforms,
        queries::TreeCullingScratch,
    },
};
use libgfx_rust::{
    Color, CompositingAndBlendingOperator, FloatPoint, FloatRect, IntPoint, IntRect, WindingRule,
    filter::Filter, path::Path, translation_matrix,
};
use libipc_rust::wire::{Decoder, Encoder};

fn encode<T: libipc_rust::wire::Encode>(value: &T) -> Vec<u8> {
    let mut encoder = Encoder::new();
    encoder.encode(value).unwrap();
    let (bytes, attachments) = encoder.finish();
    assert!(attachments.is_empty());
    bytes
}

fn decode_tree(bytes: &[u8]) -> Option<VisualContextTree> {
    let mut decoder = Decoder::new(bytes, []);
    let tree = decoder.decode::<VisualContextTree>().ok()?;
    decoder.is_at_end().then_some(tree)
}

pub fn tree_fixture() {
    // Actual pinned Gfx manual 4x4 codec, independent row-major bytes.
    let matrix = libgfx_rust::FloatMatrix4x4 {
        elements: [
            [1.0, 2.0, 3.0, 4.0],
            [5.0, 6.0, 7.0, 8.0],
            [9.0, 10.0, 11.0, 12.0],
            [13.0, 14.0, 15.0, 16.0],
        ],
    };
    let matrix_bytes = encode(&matrix);
    let golden: Vec<u8> = (1..=16).flat_map(|n| (n as f32).to_le_bytes()).collect();
    assert_eq!(matrix_bytes, golden);
    assert_eq!(Decoder::new(&golden, []).decode::<libgfx_rust::FloatMatrix4x4>().unwrap(), matrix);
    for count in 0..golden.len() {
        assert!(
            Decoder::new(&golden[..count], []).decode::<libgfx_rust::FloatMatrix4x4>().is_err()
        );
    }
    assert_eq!(
        libcompositing_rust::visual_context::largest_axis_scale(libgfx_rust::scale_matrix(
            2.0, 3.0, 1.0
        )),
        3.0
    );
    let mut tree = VisualContextTree::create_identity();
    assert!(VisualContextTree::create_identity().structural_epoch > tree.structural_epoch);
    let a = tree.append_spatial(
        SpatialData::Transform(TransformData {
            position: IntPoint { x: 3, y: 5 },
            matrix: translation_matrix(7.0, 11.0, 0.0),
            ..TransformData::default()
        }),
        VISUAL_VIEWPORT_NODE_INDEX,
    );
    let b = tree.append_spatial(
        SpatialData::Transform(TransformData {
            matrix: translation_matrix(-2.0, 4.0, 0.0),
            ..TransformData::default()
        }),
        a,
    );
    let clip = tree.append_clip(
        ClipNodeData::rect_clip(FloatRect::new(0.0, 0.0, 20.0, 20.0)),
        ClipNodeIndex::NONE,
        a,
    );
    let effect = tree.append_effect(
        EffectNodeData::Effects(EffectsData {
            opacity: 0.5,
            blend_mode: CompositingAndBlendingOperator::Normal,
            filter: Some(std::sync::Arc::new(
                Filter::Flood { color: Color::from_rgb(1, 2, 3), opacity: 0.5 }.serialize(),
            )),
            backdrop_filter: None,
            isolation: false,
        }),
        EffectNodeIndex::NONE,
        a,
        clip,
    );
    let blend = tree.append_effect(
        EffectNodeData::layer_blending_with(CompositingAndBlendingOperator::Multiply),
        effect,
        a,
        clip,
    );
    let nesting = libcompositing_rust::visual_context::queries::NestingOfLiveEffects::of(&tree);
    assert!(nesting.is_or_is_inside(blend, effect));
    assert!(!nesting.is_or_is_inside(effect, blend));
    let readers =
        libcompositing_rust::visual_context::queries::backdrop_reader_by_reading_effect_index(
            &tree,
        );
    assert!(readers[effect.0 as usize].is_none());
    assert!(readers[blend.0 as usize].unwrap().effect_with_backdrop_filter.is_none());
    let empty =
        tree.append_clip(ClipNodeData::rect_clip(FloatRect::new(0.0, 0.0, 0.0, 10.0)), clip, b);
    assert!(tree.node_references_are_consistent());
    assert_eq!(tree.spatial_dependency_order(), vec![0, a.0, b.0]);
    let lazy = libcompositing_rust::visual_context::WorldTransformsWorkedOutAsRead::new(
        &tree,
        &[] as &[FloatPoint],
        None,
        None,
        libcompositing_rust::visual_context::EntriesWorkedOutAsRead::default(),
    );
    assert!(lazy.raster_inputs().0.is_none() && lazy.raster_inputs().1.is_none());
    drop(lazy);
    let world = WorldTransforms::new(&tree, &[], None);
    assert_eq!(
        world.transform_rect_to_viewport(
            b,
            FloatRect::new(1.0, 2.0, 3.0, 4.0),
            IncludeVisualViewportTransform::No
        ),
        FloatRect::new(9.0, 22.0, 3.0, 4.0),
    );
    let mut scratch = TreeCullingScratch::default();
    tree.fill_culling_scratch(&mut scratch);
    assert_eq!(scratch.clip_depth(empty), 2);
    assert!(scratch.context_culls_everything(ContextRef { spatial: b, clip: empty, effect }));
    assert!(!scratch.context_culls_everything(ContextRef { spatial: a, clip, effect }));
    assert_eq!(tree.effects_opacity(effect), Some(0.5));

    let bytes = encode(&tree);
    let decoded = decode_tree(&bytes).unwrap();
    assert!(decoded.has_same_content_as(&tree));
    assert!(decoded.node_references_are_consistent());
    for count in 0..bytes.len() {
        assert!(decode_tree(&bytes[..count]).is_none());
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(decode_tree(&trailing).is_none());
    let mut cycle = tree.clone();
    cycle.spatial_nodes[a.0 as usize].parent = b;
    assert!(decode_tree(&encode(&cycle)).is_none());
    let mut dangling = tree.clone();
    dangling.spatial_nodes[b.0 as usize].parent = SpatialNodeIndex(1000);
    assert!(decode_tree(&encode(&dangling)).is_none());
    let mut bad_filter = tree.clone();
    let EffectNodeData::Effects(ref mut effects) = bad_filter.effect_nodes[effect.0 as usize].data
    else {
        panic!("expected effect")
    };
    effects.filter = Some(std::sync::Arc::new(vec![255]));
    assert!(decode_tree(&encode(&bad_filter)).is_none());
    assert!(decode_tree(&vec![0; 256 * 1024 + 1]).is_none());

    // A real scroll node and sticky reference have different semantics from
    // an ordinary transform, and use actual per-node device offsets.
    use libcompositing_rust::{
        node_slot_id::NodeSlotId,
        visual_context::{ScrollData, StickyData, scroll_state::NO_SCROLL_STATE_SLOT},
    };
    let mut scrolling = VisualContextTree::create_identity();
    let scroll = scrolling.append_spatial(
        SpatialData::Scroll(ScrollData {
            state_slot: NO_SCROLL_STATE_SLOT,
            owner_paintable: NodeSlotId::INVALID,
        }),
        VISUAL_VIEWPORT_NODE_INDEX,
    );
    let sticky = scrolling.append_spatial(
        SpatialData::Sticky(StickyData::unconstrained(
            scroll,
            None,
            NO_SCROLL_STATE_SLOT,
            NodeSlotId::INVALID,
        )),
        scroll,
    );
    assert!(decode_tree(&encode(&scrolling)).is_some());
    let mut offsets = vec![FloatPoint::default(); 3];
    offsets[scroll.0 as usize] = FloatPoint { x: -5.0, y: -10.0 };
    offsets[sticky.0 as usize] = FloatPoint { x: 0.0, y: 4.0 };
    assert_eq!(
        WorldTransforms::new(&scrolling, &offsets, None).transform_rect_to_viewport(
            sticky,
            FloatRect::new(1.0, 2.0, 3.0, 4.0),
            IncludeVisualViewportTransform::No
        ),
        FloatRect::new(-4.0, -4.0, 3.0, 4.0),
    );
    let wrong_kind = scrolling.append_spatial(
        SpatialData::Transform(TransformData::default()),
        VISUAL_VIEWPORT_NODE_INDEX,
    );
    let SpatialData::Sticky(ref mut data) = scrolling.spatial_nodes[sticky.0 as usize].data else {
        panic!("expected sticky")
    };
    data.scroller = wrong_kind;
    assert!(decode_tree(&encode(&scrolling)).is_none());

    // Per-vector native node cap is tested independently of the raw byte
    // limit, and before the decoder reserves the over-cap vector.
    let mut many = VisualContextTree::create_identity();
    for _ in 1..1024 {
        many.append_spatial(
            SpatialData::Transform(TransformData::default()),
            VISUAL_VIEWPORT_NODE_INDEX,
        );
    }
    let boundary = encode(&many);
    assert!(boundary.len() < 256 * 1024);
    assert_eq!(decode_tree(&boundary).unwrap().spatial_nodes.len(), 1024);
    many.append_spatial(
        SpatialData::Transform(TransformData::default()),
        VISUAL_VIEWPORT_NODE_INDEX,
    );
    let over = encode(&many);
    assert!(over.len() < 256 * 1024);
    assert!(matches!(
        Decoder::new(&over, []).decode::<VisualContextTree>(),
        Err(libipc_rust::wire::DecodeError::SizeTooLarge(1025))
    ));
    let mut path = Path::new();
    path.move_to(FloatPoint { x: 0.0, y: 0.0 });
    path.line_to(FloatPoint { x: 10.0, y: 0.0 });
    path.line_to(FloatPoint { x: 10.0, y: 10.0 });
    path.close();
    let path_bytes = path.try_serialize_to_bytes().unwrap();
    let clip_path = ClipPathData {
        path: std::sync::Arc::new(path),
        bounding_rect: IntRect::new(0, 0, 10, 10),
        fill_rule: WindingRule::Nonzero,
    };
    let mut clip_bytes = encode(&clip_path);
    let offset = clip_bytes.len() - path_bytes.len();
    assert_eq!(&clip_bytes[offset..], &path_bytes);
    assert!(Decoder::new(&clip_bytes, []).decode::<ClipPathData>().is_ok());
    clip_bytes[offset] = 255;
    assert!(Decoder::new(&clip_bytes, []).decode::<ClipPathData>().is_err());

    println!(
        "r9 actual LibCompositing visual context: world transforms, clip/effect tree and strict wire ok"
    );
}
