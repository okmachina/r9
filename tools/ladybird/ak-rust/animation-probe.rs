// Actual pinned compositor animation math; no visual context, painter or IPC.
use libcompositing_rust::{
    animation_timing::{AnimationEffectTiming, FillMode, PlaybackDirection, TimeValue},
    easing::{Easing, STEP_POSITION_JUMP_START},
    filter_bytes::{FfiFilterFunction, FfiFilterFunctionKind},
    host::{
        FfiVisualAnimationTargetKind as Target, FfiVisualAnimationTransformOperationKind as Op,
    },
    visual_animation::{
        VisualAnimation, VisualAnimationKeyframe, VisualAnimationSample,
        VisualAnimationTransformOperation, VisualAnimationValue,
    },
};
use libgfx_rust::{Color, ColorFilterType, filter::Filter};
use libipc_rust::wire::{Decoder, Encoder};

fn frame(offset: f64, value: VisualAnimationValue) -> VisualAnimationKeyframe {
    VisualAnimationKeyframe { offset, easing: Easing::default(), value }
}

fn animation(
    target_kind: Target,
    from: VisualAnimationValue,
    to: VisualAnimationValue,
) -> VisualAnimation {
    VisualAnimation {
        target_kind,
        node_indices: vec![7],
        monotonic_time_at_anchor_ns: 100_000_000,
        timing: AnimationEffectTiming {
            iteration_duration: TimeValue::milliseconds(1000.0),
            iteration_count: 2.0,
            ..AnimationEffectTiming::default()
        },
        keyframes: vec![frame(0.0, from), frame(1.0, to)],
        ..VisualAnimation::default()
    }
}

pub fn animation_fixture() {
    let linear = Easing::default();
    assert_eq!(linear.evaluate_at(0.25, false), 0.25);
    let cubic = Easing::CubicBezier { x1: 0.42, y1: 0.0, x2: 0.58, y2: 1.0 };
    assert!((cubic.evaluate_at(0.5, false) - 0.5).abs() < 1e-6);
    let steps = Easing::Steps { interval_count: 4, position: STEP_POSITION_JUMP_START };
    assert_eq!(steps.evaluate_at(0.25, true), 0.25);
    assert_eq!(steps.evaluate_at(0.25, false), 0.5);

    let mut a = animation(
        Target::Opacity,
        VisualAnimationValue::Opacity(0.0),
        VisualAnimationValue::Opacity(1.0),
    );
    a.timing.playback_direction = PlaybackDirection::Alternate;
    assert!(a.is_valid());
    assert_eq!(a.elapsed_since_anchor_ns(0), 0);
    assert_eq!(a.local_time_ms_at(350_000_000), 250.0);
    assert_eq!(a.sample(250_000_000), Some(VisualAnimationSample::Opacity(0.25)));
    assert_eq!(a.sample(1_250_000_000), Some(VisualAnimationSample::Opacity(0.75)));
    assert_eq!(a.sample(2_100_000_000), Some(VisualAnimationSample::Opacity(0.0)));
    assert!(a.has_finished_at(2_100_000_000));
    a.timing.start_delay = TimeValue::milliseconds(100.0);
    assert_eq!(a.sample(0), None);
    a.timing.fill_mode = FillMode::Backwards;
    assert_eq!(a.sample(0), Some(VisualAnimationSample::Opacity(0.0)));

    let transform = |x| {
        VisualAnimationValue::Transform(vec![
            VisualAnimationTransformOperation::new(Op::TranslateX, &[x]).unwrap(),
        ])
    };
    let t = animation(Target::Transform, transform(0.0), transform(100.0));
    assert!(t.is_valid());
    let Some(VisualAnimationSample::Transform(matrix)) = t.sample(500_000_000) else {
        panic!("transform sample")
    };
    assert_eq!(matrix.elements[0][3], 50.0);
    assert_eq!(matrix.elements[1][3], 0.0);
    assert_eq!(matrix.elements[0][0], 1.0);
    let color = animation(
        Target::BackgroundColor,
        VisualAnimationValue::BackgroundColor(Color::from_rgba(255, 0, 0, 0)),
        VisualAnimationValue::BackgroundColor(Color::from_rgb(0, 0, 255)),
    );
    assert_eq!(
        color.sample(500_000_000),
        Some(VisualAnimationSample::BackgroundColor(Color::from_rgba(0, 0, 255, 128)))
    );
    let blur = |amount| {
        VisualAnimationValue::Filter(vec![FfiFilterFunction {
            kind: FfiFilterFunctionKind::Blur,
            amount,
            offset_x: 0.0,
            offset_y: 0.0,
            color: Color::TRANSPARENT,
            color_operation: ColorFilterType::Brightness,
        }])
    };
    let f = animation(Target::Filter, blur(0.0), blur(10.0));
    assert!(f.is_valid());
    let Some(VisualAnimationSample::Filter(Some(bytes))) = f.sample(500_000_000) else {
        panic!("filter sample")
    };
    assert_eq!(Filter::deserialize(&bytes), Some(Filter::blur(5.0, 5.0, None)));

    // Actual upstream data codec for a locally constructed bounded value,
    // not a new IPC transport or an untrusted animation admission policy.
    let operation = VisualAnimationTransformOperation::new(Op::TranslateX, &[50.0]).unwrap();
    assert_eq!(operation.values_padded_with_zeros(), [50.0, 0.0, 0.0]);
    let mut encoder = Encoder::new();
    encoder.encode(&operation).unwrap();
    let (operation_bytes, attachments) = encoder.finish();
    assert!(attachments.is_empty());
    let mut golden = vec![2, 1];
    golden.extend_from_slice(&50.0f32.to_le_bytes());
    assert_eq!(operation_bytes, golden);
    for count in 0..golden.len() {
        assert!(
            Decoder::new(&golden[..count], [])
                .decode::<VisualAnimationTransformOperation>()
                .is_err()
        );
    }
    golden[1] = 4;
    assert!(Decoder::new(&golden, []).decode::<VisualAnimationTransformOperation>().is_err());
    let mut encoder = Encoder::new();
    encoder.encode(&t).unwrap();
    let (bytes, attachments) = encoder.finish();
    assert!(attachments.is_empty());
    let mut decoder = Decoder::new(&bytes, []);
    assert_eq!(decoder.decode::<VisualAnimation>().unwrap(), t);
    assert!(decoder.is_at_end());
    let mut bad = t.clone();
    bad.keyframes[1].offset = 0.0;
    assert!(!bad.is_valid());
    bad = t;
    bad.playback_rate = f64::NAN;
    assert!(!bad.is_valid());
    assert!(
        !VisualAnimationTransformOperation::new(Op::TranslateX, &[f32::INFINITY])
            .unwrap()
            .is_valid()
    );
    assert!(!animation(Target::Filter, blur(-1.0), blur(10.0)).is_valid());
    println!(
        "r9 actual LibCompositing animation: timing, easing, sampling, wire and invalid data ok"
    );
}
