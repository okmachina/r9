// Actual pinned display-list recorder and native admission validator.
// No compositor replay, transport, or rasterizer.
use libcompositing_rust::display_list::{
    IntoBytes, builder::DisplayListBuilder, commands::*, validate::validate_tape,
};
use libgfx_rust::path::Path;
use libgfx_rust::{
    Color, CompositingAndBlendingOperator, FloatPoint, FloatRect, IntRect, ShouldAntiAlias,
    WindingRule,
};

pub fn tape_fixture() {
    let rect = IntRect::new(2, 3, 4, 5);
    let color = Color::from_rgba(0x12, 0x34, 0x56, 0x78);
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &FillRect {
            rect,
            color,
            compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
            background_color_animation_effect: EffectNodeIndex::NONE,
        },
        &[],
        ContextRef::default(),
    );
    let recorded = builder.finish();
    let mut golden = vec![1, 0, 0, 0, 32, 0, 0, 0];
    for n in [2i32, 3, 4, 5] {
        golden.extend_from_slice(&n.to_le_bytes());
    }
    golden.extend_from_slice(&[
        0x56, 0x34, 0x12, 0x78, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0,
    ]);
    assert_eq!(recorded.bytes, golden);
    let runs = recorded.command_runs.as_slice().as_bytes();
    let mut golden_run = Vec::new();
    for n in [0u32, 40, 0, u32::MAX, u32::MAX, 2, 3, 4, 5] {
        golden_run.extend_from_slice(&n.to_le_bytes());
    }
    golden_run.extend_from_slice(&[0; 4]);
    assert_eq!(runs, golden_run);
    assert_eq!(validate_tape(&recorded.bytes, runs).unwrap(), recorded.command_runs);
    let mut bad_run = runs.to_vec();
    bad_run[28..32].copy_from_slice(&100i32.to_le_bytes());
    assert!(validate_tape(&recorded.bytes, &bad_run).is_err());
    for n in 0..recorded.bytes.len() {
        assert!(validate_tape(&recorded.bytes[..n], runs).is_err());
    }
    for n in 0..runs.len() {
        assert!(validate_tape(&recorded.bytes, &runs[..n]).is_err());
    }
    let mut bad = recorded.bytes.clone();
    bad[0] = 255;
    assert!(validate_tape(&bad, runs).is_err());
    bad = recorded.bytes.clone();
    bad[2] = 2;
    assert!(validate_tape(&bad, runs).is_err());
    bad = recorded.bytes.clone();
    bad[4] = 0xff;
    assert!(validate_tape(&bad, runs).is_err());

    let mut path = Path::new();
    path.move_to(FloatPoint { x: 2.0, y: 3.0 });
    path.line_to(FloatPoint { x: 6.0, y: 3.0 });
    path.line_to(FloatPoint { x: 6.0, y: 8.0 });
    path.close();
    let bytes = path.try_serialize_to_bytes().unwrap();
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &FillPath {
            path_bounding_rect: FloatRect::new(2.0, 3.0, 4.0, 5.0),
            path_data: DisplayListDataSpan {
                offset: core::mem::size_of::<FillPath>() as u32,
                size: bytes.len() as u32,
            },
            opacity: 1.0,
            paint: PathPaint::with_color(color),
            winding_rule: WindingRule::Nonzero,
            should_anti_alias: ShouldAntiAlias::Yes,
        },
        &bytes,
        ContextRef::default(),
    );
    let recorded = builder.finish();
    let runs = recorded.command_runs.as_slice().as_bytes();
    assert_eq!(validate_tape(&recorded.bytes, runs).unwrap(), recorded.command_runs);
    let mut malformed_path = recorded.bytes;
    malformed_path[8 + core::mem::size_of::<FillPath>()] = 255;
    assert!(validate_tape(&malformed_path, runs).is_err());
    assert!(validate_tape(&vec![0; 256 * 1024 + 8], &[]).is_err());
    assert!(validate_tape(&[], &vec![0; 64 * 1024 + 8]).is_err());

    // Actual isolated nested group and strict filter sub-slice.
    let group = |filter: &[u8], overlap: bool| {
        let mut builder = DisplayListBuilder::new();
        let mut group = builder.begin_group::<DrawIsolatedGroup>(Vec::new());
        builder.append(
            &FillRect {
                rect,
                color,
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            },
            &[],
            ContextRef::default(),
        );
        let filter = builder.append_group_inline_data(&mut group, filter);
        let content = builder.group_content_span(&group);
        builder.finish_group(
            group,
            &DrawIsolatedGroup {
                clip_rect: rect.to_float(),
                content,
                mask: if overlap { content } else { DisplayListDataSpan::default() },
                filter,
                opacity: 1.0,
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                mask_kind: libgfx_rust::MaskKind::Alpha,
            },
            ContextRef::default(),
        );
        builder.finish()
    };
    let mut filter = libgfx_rust::filter::Filter::Flood { color, opacity: 0.5 }.serialize();
    let nested = group(&filter, false);
    assert_eq!(
        validate_tape(&nested.bytes, nested.command_runs.as_slice().as_bytes()).unwrap(),
        nested.command_runs
    );
    let overlap = group(&filter, true);
    assert!(validate_tape(&overlap.bytes, overlap.command_runs.as_slice().as_bytes()).is_err());
    filter[0] = 255;
    let malformed = group(&filter, false);
    assert!(validate_tape(&malformed.bytes, malformed.command_runs.as_slice().as_bytes()).is_err());

    // Each isolated group places two independent, nonoverlapping record
    // streams on the validator's pending stack. Use one top-level run so
    // pending is not drained between groups. 512 groups exactly fill the
    // dedicated pending-stream budget, 513 exceed it while still below the
    // tape bytes, run bytes and aggregate command caps.
    let many_groups = |count: usize| {
        let mut builder = DisplayListBuilder::new();
        for _ in 0..count {
            let mut group = builder.begin_group::<DrawIsolatedGroup>(Vec::new());
            let fill = FillRect {
                rect,
                color,
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            };
            builder.append(&fill, &[], ContextRef::default());
            builder.begin_group_mask(&mut group);
            builder.append(&fill, &[], ContextRef::default());
            let content = builder.group_content_span(&group);
            let mask = builder.group_mask_span(&group);
            assert_ne!(content.offset, mask.offset);
            assert_eq!(content.size, 40);
            assert_eq!(mask.size, 40);
            builder.finish_group(
                group,
                &DrawIsolatedGroup {
                    clip_rect: rect.to_float(),
                    content,
                    mask,
                    filter: DisplayListDataSpan::default(),
                    opacity: 1.0,
                    compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                    mask_kind: libgfx_rust::MaskKind::Alpha,
                },
                ContextRef::default(),
            );
        }
        let recorded = builder.finish();
        assert_eq!(recorded.command_runs.len(), 1);
        assert!(recorded.bytes.len() < 256 * 1024);
        assert!(recorded.command_runs.as_slice().as_bytes().len() < 64 * 1024);
        assert!(count * 3 < 4096);
        recorded
    };
    for count in [511, 512] {
        let accepted = many_groups(count);
        assert_eq!(
            validate_tape(&accepted.bytes, accepted.command_runs.as_slice().as_bytes()).unwrap(),
            accepted.command_runs
        );
    }
    let rejected = many_groups(513);
    assert_eq!(
        validate_tape(&rejected.bytes, rejected.command_runs.as_slice().as_bytes()),
        Err("Display list native nested stream budget exceeded")
    );

    // Actual well-framed stream below byte cap but over record work cap.
    let mut builder = DisplayListBuilder::new();
    for _ in 0..4097 {
        builder.append(
            &FillRect {
                rect,
                color,
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            },
            &[],
            ContextRef::default(),
        );
    }
    let wide = builder.finish();
    assert!(wide.bytes.len() < 256 * 1024);
    assert!(validate_tape(&wide.bytes, wide.command_runs.as_slice().as_bytes()).is_err());
    println!(
        "r9 actual LibCompositing tape: builder, independent record, strict path and malformed input ok"
    );
}
