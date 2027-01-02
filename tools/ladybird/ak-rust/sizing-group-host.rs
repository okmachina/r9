// Narrow fixture adapter over upstream group ownership, not a parallel style
// engine. All allocation, reference counts, publication/sharing and sizing
// construction use the original functions above.
fn verify_sizing_metadata() {
    use libweb_css_parser::css::property_metadata::{
        FIRST_LONGHAND_PROPERTY_ID, LAST_LONGHAND_PROPERTY_ID, property_style_group_index,
    };
    let physical: Vec<_> = (FIRST_LONGHAND_PROPERTY_ID..=LAST_LONGHAND_PROPERTY_ID)
        .filter(|&property| !maps_in_every_flow(property) && home(property) == group_index::SIZING)
        .collect();
    assert_eq!(physical.len(), 6);
    for (property, group, offset, index) in PAYLOAD_TYPED_LONGHANDS
        .into_iter()
        .filter(|entry| entry.1 == group_index::SIZING)
    {
        assert!(physical.contains(&property));
        assert_eq!(property_style_group_index(property), Some(group_index::SIZING as u8));
        assert_eq!(group, group_index::SIZING);
        assert_eq!(offset, usize::from(index) * size_of::<ComputedSize>());
    }
}

fn sizing_ref(group: &HeldGroup) -> GroupPayloadRef<'_> {
    assert_eq!(group.group, group_index::SIZING);
    // SAFETY: the owned group outlives the borrowed reference.
    unsafe { GroupPayloadRef::new(group.group, group.as_ptr()) }.unwrap()
}

fn default_sizing() -> HeldGroup {
    let pointer = publish_group_payload(group_index::SIZING, SizingValues::initial());
    // SAFETY: publish_group_payload hands over one live reference.
    unsafe { HeldGroup::adopt(group_index::SIZING, pointer) }
}

fn native_sizing(values: [&RetainedStyleValueData; 6], parent: GroupShares<'_>) -> HeldGroup {
    for value in values {
        assert!(super::sizing_profile::admitted(value.data()));
    }
    let [width, min_width, max_width, height, min_height, max_height] = values;
    let pointer = build_sizing_group(
        group_index::SIZING,
        width,
        min_width,
        max_width,
        height,
        min_height,
        max_height,
        parent,
    );
    // SAFETY: genuine builder gives the caller one reference.
    unsafe { HeldGroup::adopt(group_index::SIZING, pointer) }
}

pub(crate) fn verify_group_publication(values: [&RetainedStyleValueData; 6]) {
    use libweb_css_parser::css::{css_enums::keyword, css_pixels::CssPixels};
    verify_sizing_metadata();
    let default = default_sizing();
    let shares = GroupShares { parent: None, default: sizing_ref(&default) };
    let count = |group: &HeldGroup| {
        refcount_of(group.as_ptr(), payload_align(group.group)).load(Ordering::Acquire)
    };
    assert_eq!(count(&default), 1);
    let auto = RetainedStyleValueData::shared_keyword(keyword::AUTO);
    let none = RetainedStyleValueData::shared_keyword(keyword::NONE);
    let initial = [auto, auto, none, auto, auto, none];
    let equal = native_sizing(initial, shares);
    assert_eq!(equal.as_ptr(), default.as_ptr());
    assert_eq!(count(&default), 2);
    drop(equal);
    assert_eq!(count(&default), 1);
    let owned = native_sizing(values, shares);
    assert_ne!(owned.as_ptr(), default.as_ptr());
    assert_eq!(count(&owned), 1);
    assert_eq!(sizing_ref(&owned).group_values().len(), 1);
    assert!(sizing_ref(&owned).group_values()[0].optional_data().is_none());
    let clone = native_sizing(
        values,
        GroupShares { parent: Some(sizing_ref(&owned)), default: sizing_ref(&default) },
    );
    assert_eq!(clone.as_ptr(), owned.as_ptr());
    assert_eq!(count(&owned), 2);
    drop(owned);
    assert_eq!(count(&clone), 1);
    let held = sizing_ref(&clone).held();
    assert_eq!(count(&clone), 2);
    drop(held);
    let copy_pointer = unsafe { clone_group_payload(group_index::SIZING, clone.as_ptr()) };
    // SAFETY: clone_group_payload returns one newly allocated reference.
    let copy = unsafe { HeldGroup::adopt(group_index::SIZING, copy_pointer.cast_const()) };
    assert_ne!(copy.as_ptr(), clone.as_ptr());
    assert!(sizing_ref(&copy).equals(sizing_ref(&clone)));
    assert_eq!(count(&copy), 1);
    drop(clone);
    // Six typed values are read after the source group is released.
    let px = CssPixels::from_integer;
    let view = sizing_ref(&copy).values::<SizingValues>();
    assert_eq!(view.width.to_px(px(600)), px(31));
    assert_eq!(view.min_width.to_px(px(200)), px(50));
    assert_eq!(view.max_width.to_px(px(200)), px(60));
    assert!(view.height.is_auto());
    assert_eq!(view.min_height.to_px(px(200)), px(30));
    assert!(view.max_height.is_none());
    // Read the actual retained typed values through the original complete
    // computed longhand place table rather than only through field access.
    use libweb_css_parser::css::property_metadata::property_id as p;
    for (property, expected) in [p::WIDTH, p::MIN_WIDTH, p::MAX_WIDTH, p::HEIGHT, p::MIN_HEIGHT, p::MAX_HEIGHT].into_iter().zip(values) {
        let place = GroupValueLayout::get().place(LonghandID::new(property));
        assert_eq!(place.group(), group_index::SIZING);
        let actual = value_at(sizing_ref(&copy), place);
        // The upstream typed fit-content payload retains its argument;
        // GroupValuesWriter publishes the original computed function into
        // TYPED_VALUES_SLOT on full style assembly. This individual
        // group lacks the slot's list; the writer fixture below verifies it.
        if property == p::MIN_HEIGHT {
            let StyleValueData::Function(function) = expected.data() else {
                panic!("expected the authored fit-content function");
            };
            assert!(actual.data() == function.value.data());
        } else {
            assert!(actual.data() == expected.data(), "typed longhand {property}");
        }
    }
    verify_native_style_writer(values);
    let patched_pointer = unsafe {
        patch_group_payload::<SizingValues>(
            group_index::SIZING,
            copy.as_ptr(),
            |value| *value = SizingValues::initial(),
            GroupShares { parent: Some(sizing_ref(&copy)), default: sizing_ref(&default) },
        )
    };
    // SAFETY: patch_group_payload returns one retained reference.
    let patched = unsafe { HeldGroup::adopt(group_index::SIZING, patched_pointer) };
    assert_eq!(patched.as_ptr(), default.as_ptr());
    assert_eq!(count(&default), 2);
    assert_eq!(sizing_ref(&copy).values::<SizingValues>().width.to_px(px(600)), px(31));
    drop(patched);
    assert_eq!(count(&default), 1);
    drop(copy);
    // Independent witness for the real allocation's last-release path.
    // The width data itself came from the actual computed cascade.
    let witness = StyleValueArc::new(values[0].data().clone());
    assert!(StyleValueArc::is_unique(&witness));
    let source = RetainedStyleValueData::from_arc(witness.clone());
    let [_, min_width, max_width, height, min_height, max_height] = values;
    let group = native_sizing(
        [&source, min_width, max_width, height, min_height, max_height],
        GroupShares { parent: None, default: sizing_ref(&default) },
    );
    drop(source);
    assert!(!StyleValueArc::is_unique(&witness));
    drop(group);
    assert!(StyleValueArc::is_unique(&witness), "final group release must retire its width handle");
    drop(default);
}

pub(crate) fn group_layout_width(
    width: RetainedStyleValueData,
    height: RetainedStyleValueData,
    basis: super::css_pixels::CssPixels,
) -> super::css_pixels::CssPixels {
    use libweb_css_parser::css::css_enums::keyword;
    verify_sizing_metadata();
    let default = default_sizing();
    let auto = RetainedStyleValueData::shared_keyword(keyword::AUTO);
    let none = RetainedStyleValueData::shared_keyword(keyword::NONE);
    let group = native_sizing(
        [&width, auto, none, &height, auto, none],
        GroupShares { parent: None, default: sizing_ref(&default) },
    );
    drop(width);
    drop(height);
    let view = sizing_ref(&group).values::<SizingValues>();
    assert!(view.width.is_length());
    assert!(view.height.is_auto());
    view.width.to_px(basis)
}

// Same actual ownership path as sizing, now retaining the upstream surround
// payload. Only resolved length/percentage/calc and auto where admitted;
// no anchor or named-position input is supplied by this fixture.
pub(crate) fn verify_surround_publication(values: [RetainedStyleValueData; 12]) {
    use libweb_css_parser::css::{css_enums::keyword, css_pixels::CssPixels};
    let group = group_index::SURROUND;
    use libweb_css_parser::css::property_metadata::property_style_group_index;
    let mut seen = [false; 12];
    for (property, _, offset, i) in PAYLOAD_TYPED_LONGHANDS
        .into_iter()
        .filter(|entry| entry.1 == group)
    {
        assert_eq!(property_style_group_index(property), Some(group as u8));
        let i = usize::from(i);
        assert!(!seen[i]);
        seen[i] = true;
        let box_offset = [
            std::mem::offset_of!(SurroundValues, inset),
            std::mem::offset_of!(SurroundValues, margin),
            std::mem::offset_of!(SurroundValues, padding),
        ][i / 4];
        assert_eq!(
            offset,
            box_offset + (i % 4) * size_of::<ComputedLengthPercentageOrAuto>()
        );
    }
    assert!(seen.into_iter().all(|bit| bit));
    for (i, value) in values.iter().enumerate() {
        let auto = matches!(value.data(), StyleValueData::Keyword { keyword } if *keyword == keyword::AUTO);
        assert!(if auto {
            i < 8
        } else {
            super::sizing_profile::length_percentage(value.data())
        });
    }
    let group_ref = |owned: &HeldGroup| {
        assert_eq!(owned.group, group_index::SURROUND);
        // SAFETY: the borrow is bounded by the owning group.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()) }.unwrap()
    };
    let adopt = |pointer| {
        // SAFETY: every pointer is a returned owning reference from the actual group builder.
        unsafe { HeldGroup::adopt(group, pointer) }
    };
    let initial = adopt(publish_group_payload(group, SurroundValues::initial()));
    let build = |v: [&RetainedStyleValueData; 12], parent: GroupShares<'_>| {
        let [t, r, b, l, mt, mr, mb, ml, pt, pr, pb, pl] = v;
        adopt(rust_build_surround_group(
            group, t, r, b, l, mt, mr, mb, ml, pt, pr, pb, pl, None, parent,
        ))
    };
    let shares = GroupShares {
        parent: None,
        default: group_ref(&initial),
    };
    let auto = RetainedStyleValueData::shared_keyword(keyword::AUTO);
    let zero = RetainedStyleValueData::from_owned(StyleValueData::Length {
        value: 0.0,
        unit: super::style_compute::px_length_unit(),
    });
    let same = build(
        [
            auto, auto, auto, auto, &zero, &zero, &zero, &zero, &zero, &zero, &zero, &zero,
        ],
        shares,
    );
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let references = std::array::from_fn(|i| &values[i]);
    let owned = build(references, shares);
    use libweb_css_parser::css::property_metadata::property_id as p;
    let mut entries: Vec<_> = [
        p::TOP, p::RIGHT, p::BOTTOM, p::LEFT,
        p::MARGIN_TOP, p::MARGIN_RIGHT, p::MARGIN_BOTTOM, p::MARGIN_LEFT,
        p::PADDING_TOP, p::PADDING_RIGHT, p::PADDING_BOTTOM, p::PADDING_LEFT,
    ].into_iter().zip(values.iter().cloned()).collect();
    // The specialized surround builder also reads the canonical anchor slot.
    entries.push((p::POSITION_ANCHOR, super::style_compute::initial_value_handle(p::POSITION_ANCHOR).clone()));
    let make_native = |source: &crate::css::table_group_builder::LonghandSource<'_>, _: &ColorResolutionInput, _: u8, parent| build_surround_group(source, parent);
    let from_table = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, shares, make_native);
    assert!(group_ref(&from_table).equals(group_ref(&owned)));
    let table_shared = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT,
        GroupShares { parent: Some(group_ref(&from_table)), ..shares }, make_native);
    assert_eq!(table_shared.as_ptr(), from_table.as_ptr());
    drop(table_shared);
    drop(owned);
    let owned = from_table;
    drop(entries);
    println!("r9 actual surround table builder: canonical inset, margin and padding ok");
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    let shared = build(
        references,
        GroupShares {
            parent: Some(group_ref(&owned)),
            default: group_ref(&initial),
        },
    );
    assert_eq!(owned.as_ptr(), shared.as_ptr());
    assert_eq!(group_ref(&owned).group_values().len(), 1);
    assert!(
        group_ref(&owned).group_values()[0]
            .optional_data()
            .is_none()
    );
    let ptr = unsafe { clone_group_payload(group, owned.as_ptr()) };
    let copied = adopt(ptr.cast_const());
    assert_ne!(copied.as_ptr(), owned.as_ptr());
    assert!(group_ref(&copied).equals(group_ref(&owned)));
    let original = values[7].pointer();
    let witness = StyleValueArc::new(values[7].data().clone());
    let source = RetainedStyleValueData::from_arc(witness.clone());
    let witness_references = std::array::from_fn(|i| if i == 7 { &source } else { &values[i] });
    let witness_group = build(witness_references, shares);
    drop(source);
    assert!(!StyleValueArc::is_unique(&witness));
    drop(witness_group);
    assert!(StyleValueArc::is_unique(&witness));

    drop(shared);
    drop(owned);
    drop(values);
    // Values now survive solely in the independently owned copied group.
    let v = group_ref(&copied).values::<SurroundValues>();
    let px = CssPixels::from_integer;
    assert!(v.inset.top.is_auto());
    assert!(v.margin.right.is_auto());
    assert_eq!(v.margin.left.value.pointer, original.cast());
    assert_eq!(v.inset.right.to_px(px(200)), px(20));
    assert_eq!(v.inset.bottom.to_px(px(200)), px(60));
    assert_eq!(v.inset.bottom.to_px(px(400)), px(160));
    assert!(v.inset.bottom.contains_percentage());
    assert_eq!(v.inset.left.to_px(px(200)), px(5));
    assert_eq!(v.margin.top.to_px(px(200)), px(-3));
    assert_eq!(v.margin.bottom.to_px(px(200)), px(16));
    assert_eq!(v.margin.left.to_px(px(200)), px(9));
    assert_eq!(v.padding.top.to_px(px(200)), px(4));
    assert_eq!(v.padding.right.to_px(px(200)), px(10));
    assert_eq!(v.padding.bottom.to_px(px(200)), px(38));
    assert_eq!(v.padding.left.to_px(px(200)), px(8));
    assert!(v.position_anchor.pointer.is_null());
    assert!(v.top_anchor_inset.pointer.is_null());
    // Feed real retained cascade values to the original positioning equation.
    use crate::layout::axis_equation::{
        AutoMarginOverflow, AxisEquation, AxisSolution, resolve_margin_or_auto,
    };
    use crate::layout::collapsed_margins::CollapsedMargins;
    let basis = px(200);
    let resolve = |value| resolve_margin_or_auto(value, basis);
    let horizontal = AxisEquation {
        containing_block_size: basis,
        start: resolve(&v.inset.left),
        end: resolve(&v.inset.right),
        margin_start: resolve(&v.margin.left),
        margin_end: resolve(&v.margin.right),
        borders_and_paddings: v.padding.left.to_px(basis) + v.padding.right.to_px(basis),
    };
    assert!(horizontal.has_both_insets());
    assert_eq!(horizontal.stretch_fit_size(), px(148));
    assert_eq!(horizontal.unresolved().margin_end, px(0));
    let no_static = || panic!("specified inset must not read static position");
    let no_overflow = || panic!("single auto margin must not consult overflow direction");
    assert_eq!(
        horizontal.solve(px(40), no_static, no_overflow),
        AxisSolution {
            start: px(5),
            end: px(20),
            margin_start: px(9),
            margin_end: px(108),
        }
    );
    let vertical = AxisEquation {
        containing_block_size: basis,
        start: resolve(&v.inset.top),
        end: resolve(&v.inset.bottom),
        margin_start: resolve(&v.margin.top),
        margin_end: resolve(&v.margin.bottom),
        borders_and_paddings: v.padding.top.to_px(basis) + v.padding.bottom.to_px(basis),
    };
    assert!(!vertical.has_both_insets());
    assert_eq!(
        vertical.solve(px(40), no_static, no_overflow),
        AxisSolution {
            start: px(45),
            end: px(60),
            margin_start: px(-3),
            margin_end: px(16),
        }
    );
    let both_auto = AxisEquation {
        margin_start: None,
        margin_end: None,
        ..horizontal
    };
    for (overflow, expected) in [
        (AutoMarginOverflow::HighSide, (px(0), px(-43))),
        (AutoMarginOverflow::LowSide, (px(-43), px(0))),
        (
            AutoMarginOverflow::Split,
            (
                CssPixels::from_raw(px(-43).raw_value() / 2),
                CssPixels::from_raw(px(-43).raw_value() / 2),
            ),
        ),
    ] {
        let solved = both_auto.solve(px(200), no_static, || overflow);
        assert_eq!((solved.margin_start, solved.margin_end), expected);
    }
    let static_case = AxisEquation {
        start: None,
        end: None,
        ..both_auto
    };
    assert_eq!(
        static_case.solve(px(40), || px(15), no_overflow),
        AxisSolution {
            start: px(15),
            end: px(127),
            margin_start: px(0),
            margin_end: px(0),
        }
    );
    let overconstrained = AxisEquation {
        margin_end: Some(px(2)),
        ..horizontal
    };
    assert_eq!(
        overconstrained.solve(px(200), no_static, no_overflow),
        AxisSolution {
            start: px(5),
            end: px(20),
            margin_start: px(9),
            margin_end: px(2),
        }
    );
    let margins = CollapsedMargins::default()
        .with_margin(v.margin.top.to_px(basis))
        .with_margin(v.margin.bottom.to_px(basis));
    assert_eq!(margins.collapsed_margin(), px(13));
    let quirky = margins.with_margin_of_box(px(30), true);
    assert_eq!(quirky.collapsed_margin(), px(27));
    assert_eq!(quirky.collapsed_margin_without_quirky_margins(), px(13));
    let other = CollapsedMargins::default()
        .with_margin(px(-12))
        .with_margin(px(20));
    assert_eq!(quirky.collapsed_with(other).collapsed_margin(), px(18));
    assert_eq!(other.collapsed_with(quirky).collapsed_margin(), px(18));
    assert_eq!(quirky.rise_of_reads_above_box(other), px(19));
    println!(
        "r9 actual layout axis equation and collapsed margins: parsed auto, percent, overflow and quirks ok"
    );
    drop(copied);
    drop(initial);
}

// Project the original GroupValueLayout::compute slot-assignment loop onto
// BOX only. The original home/mapping/bit-field logic and both original
// property tables supply all exclusions. No offsets for unadmitted types
// are fabricated. BOX has no typed sentinel.
const fn trailing_slot(group: usize, property: u16) -> bool {
    if maps_in_every_flow(property)
        || StyleBitField::of(property).is_some()
        || home(property) != group
    {
        return false;
    }
    let mut i = 0;
    while i < PAYLOAD_HANDLE_IDS.len() {
        if PAYLOAD_HANDLE_IDS[i] == property {
            return false;
        }
        i += 1;
    }
    i = 0;
    while i < PAYLOAD_TYPED_LONGHANDS.len() {
        if PAYLOAD_TYPED_LONGHANDS[i].0 == property {
            return false;
        }
        i += 1;
    }
    true
}

const fn count_group_slots(group: usize) -> usize {
    use libweb_css_parser::css::property_metadata::{FIRST_LONGHAND_PROPERTY_ID, LAST_LONGHAND_PROPERTY_ID};
    let mut property = FIRST_LONGHAND_PROPERTY_ID;
    let mut count = 0;
    while property <= LAST_LONGHAND_PROPERTY_ID {
        if trailing_slot(group, property) {
            count += 1;
        }
        property += 1;
    }
    assert!(count <= 63);
    count
}

const BOX_VALUE_COUNT: usize = count_group_slots(group_index::BOX);
const ALIGNMENT_VALUE_COUNT: usize = count_group_slots(group_index::ALIGNMENT);
const BORDER_VALUE_COUNT: usize = count_group_slots(group_index::BORDER);
const BACKGROUND_VALUE_COUNT: usize = count_group_slots(group_index::BACKGROUND);
const MISC_LAYOUT_VALUE_COUNT: usize = count_group_slots(group_index::MISC_LAYOUT);
const fn box_trailing_slot(property: u16) -> bool {
    trailing_slot(group_index::BOX, property)
}
const fn box_value_count() -> usize {
    BOX_VALUE_COUNT
}

// The C++ materializer normally builds the whole BoxValues payload. This
// trusted native fixture supplies only actual cascaded display and column-width,
// with other values from the genuine upstream initial constructor.
pub(crate) fn verify_box_publication(
    display: libweb_css_parser::css::display::FfiDisplay,
    column_width: RetainedStyleValueData,
) {
    use libweb_css_parser::css::{css_pixels::CssPixels, display::FfiDisplay, property_metadata::property_id};
    let group = group_index::BOX;
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        assert_eq!(owned.group, group_index::BOX);
        // SAFETY: owned outlives the borrowed reference.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let count = |owned: &HeldGroup| refcount_of(owned.as_ptr(), payload_align(group)).load(Ordering::Acquire);
    assert!(super::sizing_profile::admitted(column_width.data()));
    assert_eq!(BOX_VALUE_COUNT, 21, "pinned BOX retained value count");
    assert!(display.is_inline_outside() && display.is_grid_inside());
    assert!(box_trailing_slot(property_id::DISPLAY));
    assert!(box_trailing_slot(property_id::COLUMN_WIDTH));
    let initial = unsafe { HeldGroup::adopt(group, publish_group_payload(group, BoxValues::initial())) };
    let defaults = GroupShares { parent: None, default: borrow(&initial) };
    let same = unsafe { HeldGroup::adopt(group, rust_build_box_group(group, BoxValues::initial(), defaults)) };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    assert_eq!(count(&initial), 2);
    drop(same);
    assert_eq!(count(&initial), 1);
    let make = |width: &RetainedStyleValueData| {
        let mut built = BoxValues::initial();
        built.display = display;
        built.display_before_box_type_transformation = display;
        built.column_width = ComputedSize::from_data(width);
        built
    };
    let witness = StyleValueArc::new(column_width.data().clone());
    let source = RetainedStyleValueData::from_arc(witness.clone());
    let owned = unsafe { HeldGroup::adopt(group, rust_build_box_group(group, make(&source), defaults)) };
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    // The original table builder reads the actual computed display and the
    // rest of its canonical longhands, including cross-group content-visibility.
    let entries: Vec<_> = [
        property_id::DISPLAY, property_id::GRID_AUTO_FLOW, property_id::COLUMN_COUNT,
        property_id::Z_INDEX, property_id::VERTICAL_ALIGN, property_id::CONTAIN_INTRINSIC_WIDTH,
        property_id::CONTAIN_INTRINSIC_HEIGHT, property_id::CONTENT_VISIBILITY, property_id::ASPECT_RATIO,
        property_id::CONTAIN, property_id::CONTAINER_TYPE, property_id::CONTAINER_NAME,
        property_id::FIELD_SIZING, property_id::BASELINE_SOURCE, property_id::TEXT_BOX_TRIM,
        property_id::RESIZE, property_id::TEXT_OVERFLOW, property_id::COLUMN_WIDTH,
        property_id::CONTINUE, property_id::MAX_LINES,
    ].into_iter().map(|id| (id, match id {
        property_id::DISPLAY => RetainedStyleValueData::from_owned(StyleValueData::Display { raw: display.encoded() }),
        property_id::COLUMN_WIDTH => source.clone(),
        _ => super::style_compute::initial_value_handle(id).clone(),
    })).collect();
    let build = |values: &crate::css::table_group_builder::LonghandSource<'_>, _: &ColorResolutionInput, _: u8, shares|
        build_box_group(values, display.encoded(), shares);
    let table = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, defaults, build);
    assert!(borrow(&owned).equals(borrow(&table)), "original box table must match the typed payload");
    let table_shared = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT,
        GroupShares { parent: Some(borrow(&table)), ..defaults }, build);
    assert_eq!(table.as_ptr(), table_shared.as_ptr());
    drop(table_shared);
    // Pre-transformation display is an independent input, not inferred from
    // the canonical final display. Hidden visibility turns on containment.
    let mut hidden = entries.clone();
    hidden.iter_mut().find(|entry| entry.0 == property_id::CONTENT_VISIBILITY).unwrap().1 =
        RetainedStyleValueData::shared_keyword(libweb_css_parser::css::css_enums::keyword::HIDDEN).clone();
    let different = native_retained_group(group, &hidden, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, defaults,
        |values, _, _, shares| build_box_group(values, FfiDisplay::inline().encoded(), shares));
    let payload = borrow(&different).values::<BoxValues>();
    assert_eq!(payload.display, display);
    assert_eq!(payload.display_before_box_type_transformation, FfiDisplay::inline());
    assert!(payload.size_containment && payload.layout_containment && payload.style_containment && payload.paint_containment);
    drop(different);
    drop(hidden);
    drop(entries);
    drop(owned);
    let owned = table;
    println!("r9 actual box table builder: canonical display, column and containment ok");
    let borrowed = borrow(&owned);
    assert_eq!(borrowed.group_values().len(), BOX_VALUE_COUNT);
    assert!(borrowed.group_values().iter().all(|value| value.optional_data().is_none()));
    assert_eq!(borrow(&initial).values::<BoxValues>().display, FfiDisplay::inline());
    let shared = unsafe { HeldGroup::adopt(group, rust_build_box_group(
        group, make(&source), GroupShares { parent: Some(borrowed), default: borrow(&initial) },
    )) };
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    assert_eq!(count(&owned), 2);
    drop(owned);
    drop(source);
    assert_eq!(count(&shared), 1);
    let copied = unsafe { HeldGroup::adopt(group, clone_group_payload(group, shared.as_ptr()).cast_const()) };
    assert_ne!(copied.as_ptr(), shared.as_ptr());
    assert!(borrow(&copied).equals(borrow(&shared)));
    drop(shared);
    let payload = borrow(&copied).values::<BoxValues>();
    assert_eq!(payload.display, display);
    assert_eq!(payload.display_before_box_type_transformation, display);
    assert_eq!(payload.column_width.to_px(CssPixels::from_integer(200)), CssPixels::from_integer(42));
    assert_eq!(payload.column_width.to_px(CssPixels::from_integer(400)), CssPixels::from_integer(42));
    assert!(!payload.has_z_index);
    assert!(payload.vertical_align.is_keyword);
    assert!(!payload.aspect_ratio.has_preferred_ratio);
    assert!(!payload.contain_intrinsic_width.has_length);
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copied);
    assert!(StyleValueArc::is_unique(&witness), "last box group release must retire column-width");
    // Full trailing-slot allocation and clone/drop, independently of sharing
    // which compares typed payloads. Fill one slot while it is uniquely owned.
    let mut slot = 0;
    use libweb_css_parser::css::property_metadata::FIRST_LONGHAND_PROPERTY_ID;
    for property in FIRST_LONGHAND_PROPERTY_ID..property_id::COLUMN_WIDTH {
        if box_trailing_slot(property) {
            slot += 1;
        }
    }
    assert!(slot < BOX_VALUE_COUNT);
    let holder = unsafe { HeldGroup::adopt(group, publish_group_payload(group, BoxValues::initial())) };
    let witness = StyleValueArc::new(column_width.data().clone());
    unsafe { values_of_mut(group, holder.as_ptr().cast_mut())[slot] = RetainedStyleValueData::from_arc(witness.clone()) };
    let copy = unsafe { HeldGroup::adopt(group, clone_group_payload(group, holder.as_ptr()).cast_const()) };
    drop(holder);
    assert_eq!(borrow(&copy).group_values().len(), BOX_VALUE_COUNT);
    assert!(borrow(&copy).group_values()[slot].data() == column_width.data());
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!("r9 box group native trailing slots: {BOX_VALUE_COUNT}");
}

// Genuine full alignment-group builder, receiving the upstream parsed
// computed-keyword/length forms and admitted scalar values.
pub(crate) fn verify_alignment_publication(
    source_values: [RetainedStyleValueData; 14],
    scalar_values: [RetainedStyleValueData; 5],
) {
    use libweb_css_parser::css::{
        css_enums::{align_content, align_items, align_self, flex_direction, flex_wrap, justify_content, justify_items, justify_self, keyword, webkit_box_align, webkit_box_orient, webkit_box_pack},
        css_pixels::CssPixels,
    };
    use super::computed_value_types::{OVERFLOW_ALIGNMENT_SAFE, OVERFLOW_ALIGNMENT_UNSAFE};
    let group = group_index::ALIGNMENT;
    let px = CssPixels::from_integer;
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        assert_eq!(owned.group, group_index::ALIGNMENT);
        // SAFETY: owned keeps the payload live and immutable.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let count = |owned: &HeldGroup| refcount_of(owned.as_ptr(), payload_align(group)).load(Ordering::Acquire);
    let initial = unsafe { HeldGroup::adopt(group, publish_group_payload(group, AlignmentValues::initial())) };
    assert!(borrow(&initial).values::<AlignmentValues>().column_gap.is_normal());
    assert_eq!(borrow(&initial).values::<AlignmentValues>().flex_direction, flex_direction::ROW);
    let factors = std::array::from_fn::<_, 3, _>(|i| required_number(scalar_values[i].data()));
    let ordering = std::array::from_fn::<_, 2, _>(|i| required_integer(scalar_values[3+i].data()));
    let make = |input: [&RetainedStyleValueData; 14], parent: GroupShares<'_>| {
        let [orient, webkit_align, pack, direction, wrap, basis, ac, ai, aself, jc, ji, js, col, row] = input;
        let [grow, shrink, webkit_flex] = factors;
        let [order, ordinal] = ordering;
        rust_build_alignment_group(group, orient, webkit_align, pack, direction, wrap, basis,
            grow, shrink, webkit_flex, order, ordinal, ac, ai, aself, jc, ji, js, col, row, parent)
    };
    let values = source_values.each_ref();
    assert_eq!(ALIGNMENT_VALUE_COUNT, 19);
    let defaults = GroupShares { parent: None, default: borrow(&initial) };
    let mut rejected = values;
    rejected[3] = RetainedStyleValueData::shared_keyword(keyword::HIDDEN);
    assert!(make(rejected, defaults).is_null(), "original builder must reject invalid direction");
    let owned = unsafe { HeldGroup::adopt(group, make(values, defaults)) };
    use libweb_css_parser::css::property_metadata::property_id as p;
    let entries: Vec<_> = [
        p::_WEBKIT_BOX_ORIENT, p::_WEBKIT_BOX_ALIGN, p::_WEBKIT_BOX_PACK,
        p::FLEX_DIRECTION, p::FLEX_WRAP, p::FLEX_BASIS, p::ALIGN_CONTENT,
        p::ALIGN_ITEMS, p::ALIGN_SELF, p::JUSTIFY_CONTENT, p::JUSTIFY_ITEMS,
        p::JUSTIFY_SELF, p::COLUMN_GAP, p::ROW_GAP, p::FLEX_GROW,
        p::FLEX_SHRINK, p::_WEBKIT_BOX_FLEX, p::ORDER, p::_WEBKIT_BOX_ORDINAL_GROUP,
    ].into_iter().zip(source_values.iter().chain(scalar_values.iter()).cloned()).collect();
    let make_native = |source: &crate::css::table_group_builder::LonghandSource<'_>, _: &ColorResolutionInput, _: u8, parent| build_alignment_group(source, parent);
    let from_table = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, defaults, make_native);
    assert!(borrow(&from_table).equals(borrow(&owned)));
    let table_shared = native_retained_group(group, &entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT,
        GroupShares { parent: Some(borrow(&from_table)), ..defaults }, make_native);
    assert_eq!(table_shared.as_ptr(), from_table.as_ptr());
    drop(table_shared);
    drop(owned);
    let owned = from_table;
    drop(entries);
    println!("r9 actual alignment table builder: canonical flex scalars and alignment ok");
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), ALIGNMENT_VALUE_COUNT);
    assert!(borrow(&owned).group_values().iter().all(|value| value.optional_data().is_none()));
    let shared = unsafe { HeldGroup::adopt(group, make(values, GroupShares { parent: Some(borrow(&owned)), default: borrow(&initial) })) };
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    assert_eq!(count(&owned), 2);
    drop(owned);
    let copied = unsafe { HeldGroup::adopt(group, clone_group_payload(group, shared.as_ptr()).cast_const()) };
    assert_ne!(copied.as_ptr(), shared.as_ptr());
    assert!(borrow(&copied).equals(borrow(&shared)));
    drop(shared);
    // Another genuine builder test for content and exact last-release of a retained gap.
    let witness = StyleValueArc::new(values[12].data().clone());
    let gap = RetainedStyleValueData::from_arc(witness.clone());
    let mut content_inputs = values;
    content_inputs[5] = RetainedStyleValueData::shared_keyword(keyword::CONTENT);
    content_inputs[12] = &gap;
    let retained = unsafe { HeldGroup::adopt(group, make(content_inputs, defaults)) };
    drop(gap);
    assert!(borrow(&retained).values::<AlignmentValues>().flex_basis.is_content);
    assert!(!StyleValueArc::is_unique(&witness));
    assert_eq!(borrow(&retained).values::<AlignmentValues>().column_gap.to_px(px(400)), px(44));
    drop(retained);
    assert!(StyleValueArc::is_unique(&witness));
    drop(source_values);
    let actual = borrow(&copied).values::<AlignmentValues>();
    assert_eq!(actual.webkit_box_orient, webkit_box_orient::VERTICAL);
    assert_eq!(actual.webkit_box_align, webkit_box_align::START);
    assert_eq!(actual.webkit_box_pack, webkit_box_pack::END);
    assert_eq!(actual.flex_direction, flex_direction::COLUMN_REVERSE);
    assert_eq!(actual.flex_wrap, flex_wrap::WRAP_REVERSE);
    assert_eq!([actual.flex_grow, actual.flex_shrink, actual.webkit_box_flex], [2.5, 0.5, 1.5]);
    assert_eq!([actual.order, actual.webkit_box_ordinal_group], [-2, 3]);
    assert!(!actual.flex_basis.is_content);
    assert_eq!(actual.flex_basis.size.to_px(px(200)), px(50));
    assert_eq!(actual.flex_basis.size.to_px(px(400)), px(100));
    assert_eq!(actual.align_content, align_content::BASELINE);
    assert!(actual.align_content_is_last_baseline);
    assert_eq!(actual.align_content_overflow, OVERFLOW_ALIGNMENT_SAFE);
    assert_eq!(actual.align_items, align_items::CENTER);
    assert_eq!(actual.align_items_overflow, OVERFLOW_ALIGNMENT_SAFE);
    assert_eq!(actual.align_self, align_self::SELF_END);
    assert!(actual.align_self_is_last_baseline);
    assert_eq!(actual.align_self_overflow, OVERFLOW_ALIGNMENT_SAFE);
    assert_eq!(actual.justify_content, justify_content::END);
    assert_eq!(actual.justify_content_overflow, OVERFLOW_ALIGNMENT_UNSAFE);
    assert_eq!(actual.justify_items, justify_items::CENTER);
    assert_eq!(actual.justify_items_overflow, OVERFLOW_ALIGNMENT_SAFE);
    assert_eq!(actual.justify_self, justify_self::END);
    assert_eq!(actual.justify_self_overflow, OVERFLOW_ALIGNMENT_UNSAFE);
    assert_eq!(actual.column_gap.to_px(px(200)), px(24));
    assert_eq!(actual.column_gap.to_px(px(400)), px(44));
    assert!(actual.row_gap.is_normal());
    assert_eq!(actual.row_gap.to_px(px(200)), px(0));

    use crate::layout::box_alignment::{
        self, AxisDirections, AxisEdge, ContentKeyword, OverflowSafety, SelfKeyword, SelfPosition,
    };
    box_alignment::run_original_tests();
    let directions = AxisDirections {
        flex_start_is_low: true,
        self_start_is_low: true,
        ..AxisDirections::of(false, Some(true))
    };
    let (keyword, safety) = SelfKeyword::align_items_of(actual);
    let align = keyword.resolve(safety, directions);
    assert_eq!(
        align.position_for(px(16), OverflowSafety::Unsafe),
        SelfPosition::Edge(AxisEdge::Center)
    );
    assert_eq!(
        align.position_for(px(-16), OverflowSafety::Unsafe),
        SelfPosition::Edge(AxisEdge::End)
    );
    let (keyword, safety) = SelfKeyword::justify_self_of(actual, None);
    assert_eq!(
        keyword
            .resolve(safety, directions)
            .position_for(px(-16), OverflowSafety::Safe),
        SelfPosition::Edge(AxisEdge::Start)
    );
    assert!(SelfKeyword::align_self_is_last_baseline(actual, None));
    let initial_values = borrow(&initial).values::<AlignmentValues>();
    assert_eq!(
        SelfKeyword::align_self_of(initial_values, None),
        (SelfKeyword::Normal, OverflowSafety::Default)
    );
    assert_eq!(
        SelfKeyword::justify_self_of(initial_values, None),
        (SelfKeyword::Normal, OverflowSafety::Default)
    );
    assert_eq!(
        SelfKeyword::align_self_of(initial_values, Some(actual)),
        (SelfKeyword::Center, OverflowSafety::Safe)
    );
    assert_eq!(
        SelfKeyword::justify_self_of(initial_values, Some(actual)),
        (SelfKeyword::Center, OverflowSafety::Safe)
    );
    let (keyword, safety) = SelfKeyword::align_self_of(actual, None);
    assert_eq!(
        keyword.resolve(safety, directions).position,
        SelfPosition::Edge(AxisEdge::End)
    );
    let (keyword, safety) = ContentKeyword::justify_content_of(actual);
    assert_eq!(
        keyword
            .resolve(safety, directions)
            .offset(px(20), OverflowSafety::Safe),
        px(0)
    );
    assert_eq!(
        box_alignment::block_container_content_alignment(actual)
            .offset(px(20), OverflowSafety::Unsafe),
        px(20)
    );
    let space = CssPixels::from_raw(101);
    let distribution = ContentKeyword::SpaceBetween
        .resolve(OverflowSafety::Default, directions)
        .distributed_space(space, 4);
    assert_eq!(distribution.space_before(0), px(0));
    assert_eq!(distribution.space_before(3), space);
    assert_eq!(
        (0..3)
            .map(|i| distribution.space_after(i).raw_value())
            .sum::<i32>(),
        101
    );
    let around = ContentKeyword::SpaceAround.resolve(OverflowSafety::Default, directions);
    assert_eq!(
        around
            .for_free_space(px(-12), OverflowSafety::Unsafe)
            .offset(px(-12), OverflowSafety::Unsafe),
        px(-12)
    );
    assert_eq!(around.distributed_space(px(-12), 3).space_before(2), px(0));
    println!(
        "r9 actual layout box alignment: upstream cases, real payload, safe overflow and fixed-point shares ok"
    );
    drop(copied);
    println!("r9 alignment group native trailing slots: {ALIGNMENT_VALUE_COUNT}");
}

// Materialized scalar facts intentionally come only from the admitted
// fixture. Original payload construction, retention and layout-vs-paint
// equality run below; the general C++ border/background materializer does not.
pub(crate) fn verify_visual_group_publication(
    values: [RetainedStyleValueData; 12],
) {
    use libweb_css_parser::css::{
        color_resolution::{EMPTY_INPUT, Rgba, to_color},
        css_enums::{keyword, keyword_to_line_style, line_style},
        css_pixels::CssPixels,
        style_compute::px_length_unit,
        style_value::{value_depends_on_color_scheme, value_depends_on_current_color},
    };
    use super::computed_value_types::{BorderLayoutFacts, ComputedBorderSide, StyleColor};
    let [left_color, left_style, left_width, top_color, top_style, top_width,
        radius, changed_color, changed_width, background_color, repeat, background_size] = values;
    let color = |value: &RetainedStyleValueData| {
        if matches!(value.data(), StyleValueData::Keyword { keyword } if *keyword == keyword::CURRENTCOLOR) {
            return StyleColor::CURRENT_COLOR;
        }
        assert!(!value_depends_on_color_scheme(value.data()));
        assert!(!value_depends_on_current_color(value.data()));
        let Rgba { r, g, b, a } = to_color(value.data(), &EMPTY_INPUT).expect("absolute fixture color");
        // Exact C++ Color::value() byte order, inverse of pinned Rgba::from_packed.
        StyleColor::rgba(u32::from_le_bytes([b, g, r, a]))
    };
    let side = |color_value: &RetainedStyleValueData, style: &RetainedStyleValueData, width: &RetainedStyleValueData| {
        let StyleValueData::Keyword { keyword } = style.data() else { panic!("border line keyword"); };
        let line_style = keyword_to_line_style(*keyword).expect("border line style");
        assert!(matches!(line_style, line_style::SOLID | line_style::DASHED));
        let StyleValueData::Length { value, unit } = width.data() else { panic!("border px length"); };
        assert_eq!(*unit, px_length_unit());
        assert!(*value >= 0.0 && value.fract() == 0.0);
        ComputedBorderSide { color: color(color_value), line_style, width: CssPixels::from_integer(*value as i64) }
    };
    assert_eq!(std::mem::offset_of!(BorderValues, border_left), std::mem::offset_of!(BorderLayoutFacts, border_left));
    assert_eq!(std::mem::offset_of!(BorderValues, border_top), std::mem::offset_of!(BorderLayoutFacts, border_top));
    assert_eq!(std::mem::offset_of!(BorderValues, border_right), std::mem::offset_of!(BorderLayoutFacts, border_right));
    assert_eq!(std::mem::offset_of!(BorderValues, border_bottom), std::mem::offset_of!(BorderLayoutFacts, border_bottom));
    assert!(std::mem::size_of::<BorderLayoutFacts>() <= std::mem::offset_of!(BorderValues, border_left_color_style_value));
    assert_eq!(BORDER_VALUE_COUNT, 26);
    assert_eq!(BACKGROUND_VALUE_COUNT, 1);
    let border_group = group_index::BORDER;
    let background_group = group_index::BACKGROUND;
    fn borrowed(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: owned retains a live payload of its registered type.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let count = |owned: &HeldGroup| refcount_of(owned.as_ptr(), payload_align(owned.group)).load(Ordering::Acquire);
    let initial = unsafe { HeldGroup::adopt(border_group, publish_group_payload(border_group, BorderValues::initial())) };
    let default_share = unsafe { HeldGroup::adopt(border_group, share_or_publish_group_payload(border_group, BorderValues::initial(), GroupShares { parent: None, default: borrowed(&initial) })) };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    let mut built = BorderValues::initial();
    built.border_left = side(&left_color, &left_style, &left_width);
    built.border_left_computed_width = built.border_left.width;
    built.border_left_color_style_value = ComputedStyleValueHandle::from_retained(&left_color);
    built.border_top = side(&top_color, &top_style, &top_width);
    built.border_top_computed_width = built.border_top.width;
    built.border_top_color_style_value = ComputedStyleValueHandle::from_retained(&top_color);
    let radius_witness = StyleValueArc::new(radius.data().clone());
    let radius_source = RetainedStyleValueData::from_arc(radius_witness.clone());
    built.border_top_left_radius = ComputedStyleValueHandle::from_retained(&radius_source);
    built.has_noninitial_border_radii = true;
    let mut paint_changed = built.clone();
    paint_changed.border_left.color = color(&changed_color);
    paint_changed.border_left_color_style_value = ComputedStyleValueHandle::from_retained(&changed_color);
    assert!(built != paint_changed);
    assert!(built.layout_inputs_equal(&paint_changed));
    let mut width_changed = built.clone();
    width_changed.border_left = side(&left_color, &left_style, &changed_width);
    width_changed.border_left_computed_width = width_changed.border_left.width;
    assert!(!built.layout_inputs_equal(&width_changed));
    drop(width_changed);
    let mut style_changed = built.clone();
    style_changed.border_left = side(&left_color, &top_style, &left_width);
    assert!(!built.layout_inputs_equal(&style_changed));
    drop(style_changed);
    let defaults = GroupShares { parent: None, default: borrowed(&initial) };
    let owned = unsafe { HeldGroup::adopt(border_group, share_or_publish_group_payload(border_group, built.clone(), defaults)) };
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrowed(&owned).group_values().len(), BORDER_VALUE_COUNT);
    let shared = unsafe { HeldGroup::adopt(border_group, share_or_publish_group_payload(
        border_group, built, GroupShares { parent: Some(borrowed(&owned)), default: borrowed(&initial) },
    )) };
    assert_eq!(owned.as_ptr(), shared.as_ptr());
    assert_eq!(count(&owned), 2);
    let paint = unsafe { HeldGroup::adopt(border_group, share_or_publish_group_payload(border_group, paint_changed, defaults)) };
    assert_ne!(paint.as_ptr(), owned.as_ptr());
    drop(paint);
    drop(owned);
    assert_eq!(count(&shared), 1);
    let copy = unsafe { HeldGroup::adopt(border_group, clone_group_payload(border_group, shared.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&shared)));
    drop(shared);
    drop(radius_source);
    drop(radius);
    drop(left_color);
    drop(left_style);
    drop(left_width);
    drop(top_color);
    drop(top_style);
    drop(top_width);
    let actual = borrowed(&copy).values::<BorderValues>();
    // SAFETY: the four repr(C) side fields have the exact asserted prefix,
    // and the owned BorderValues is live for this borrow.
    let prefix = unsafe { &*std::ptr::from_ref(actual).cast::<BorderLayoutFacts>() };
    assert_eq!(prefix.border_left.line_style, line_style::DASHED);
    assert_eq!(prefix.border_left.width, CssPixels::from_integer(7));
    assert_eq!(prefix.border_left.color.resolve(0xff00_0000), 0xff12_3456);
    assert_eq!(prefix.border_top.line_style, line_style::SOLID);
    assert_eq!(prefix.border_top.width, CssPixels::from_integer(3));
    assert_eq!(prefix.border_top.color, StyleColor::CURRENT_COLOR);
    assert_eq!(prefix.border_top.color.resolve(0xffab_cdef), 0xffab_cdef);
    assert_eq!(prefix.border_top.color.resolve(0xff11_2233), 0xff11_2233);
    assert!(actual.has_noninitial_border_radii);
    assert!(!StyleValueArc::is_unique(&radius_witness));
    assert!(actual.border_top_left_radius.data() == Some(&radius_witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&radius_witness));

    let initial = unsafe { HeldGroup::adopt(background_group, publish_group_payload(background_group, BackgroundValues::initial())) };
    let default_share = unsafe { HeldGroup::adopt(background_group, share_or_publish_group_payload(background_group, BackgroundValues::initial(), GroupShares { parent: None, default: borrowed(&initial) })) };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    let mut built = BackgroundValues::initial();
    built.background_color = color(&background_color);
    built.background_color_style_value = ComputedStyleValueHandle::from_retained(&background_color);
    built.background_repeat = ComputedStyleValueHandle::from_retained(&repeat);
    let size_witness = StyleValueArc::new(background_size.data().clone());
    let size_source = RetainedStyleValueData::from_arc(size_witness.clone());
    built.background_size = ComputedStyleValueHandle::from_retained(&size_source);
    let defaults = GroupShares { parent: None, default: borrowed(&initial) };
    let owned = unsafe { HeldGroup::adopt(background_group, share_or_publish_group_payload(background_group, built.clone(), defaults)) };
    assert_eq!(borrowed(&owned).group_values().len(), BACKGROUND_VALUE_COUNT);
    let shared = unsafe { HeldGroup::adopt(background_group, share_or_publish_group_payload(
        background_group, built, GroupShares { parent: Some(borrowed(&owned)), default: borrowed(&initial) },
    )) };
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    assert_eq!(count(&owned), 2);
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(background_group, clone_group_payload(background_group, shared.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&shared)));
    drop(shared);
    drop(size_source);
    drop(background_size);
    drop(background_color);
    let actual = borrowed(&copy).values::<BackgroundValues>();
    assert_eq!(actual.background_color.resolve(0xff00_0000), 0xff34_5678);
    assert!(actual.background_repeat.data() == Some(repeat.data()));
    assert!(actual.background_size.data() == Some(&size_witness));
    use libweb_css_parser::css::property_metadata::{property_id, property_style_group_index};
    for (property, group, offset) in BACKGROUND_HANDLE_OFFSETS {
        assert_eq!(group, background_group);
        assert_eq!(property_style_group_index(property), Some(group as u8));
        assert!(!trailing_slot(group, property));
        // SAFETY: the original offset table is taken verbatim from the
        // digest-pinned source, offsets measured over the actual live struct.
        let handle = unsafe { &*std::ptr::from_ref(actual).cast::<u8>().add(offset).cast::<ComputedStyleValueHandle>() };
        assert!(handle.data().is_some());
        if property == property_id::BACKGROUND_REPEAT {
            assert!(handle.data() == Some(repeat.data()));
        }
        if property == property_id::BACKGROUND_SIZE {
            assert!(handle.data() == Some(&size_witness));
        }
    }
    drop(repeat);
    assert!(!StyleValueArc::is_unique(&size_witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&size_witness));
    println!("r9 visual group native trailing slots: border={BORDER_VALUE_COUNT} background={BACKGROUND_VALUE_COUNT}");
}

const LIST_TABLE_VALUE_COUNT: usize = count_group_slots(group_index::INHERITED_LIST_TABLE);
const UI_VALUE_COUNT: usize = count_group_slots(group_index::INHERITED_UI);

// A deliberately bounded typed materialization fixture. Symbolic counter
// styles and image values stay retained; no image load or presentation object.
pub(crate) fn verify_inherited_group_publication(
    values: [RetainedStyleValueData; 12],
    alternate_spacing: RetainedStyleValueData,
) {
    use super::computed_value_types::StyleColor;
    use libweb_css_parser::css::{
        color_resolution::{EMPTY_INPUT, Rgba, to_color},
        css_enums::{self as enums, keyword},
        css_pixels::CssPixels,
        property_metadata::{property_id, property_is_inherited, property_style_group_index},
        style_compute::px_length_unit,
        style_value::{value_depends_on_color_scheme, value_depends_on_current_color},
    };
    let [
        list_type,
        image,
        quotes,
        spacing,
        ruby_align,
        ruby_position,
        caret,
        accent,
        cursor,
        forced,
        interpolate,
        rendering,
    ] = values;
    fn word(value: &RetainedStyleValueData) -> u16 {
        let StyleValueData::Keyword { keyword } = value.data() else {
            panic!("expected admitted keyword");
        };
        *keyword
    }
    fn borrowed(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: owned retains the registered payload for the whole borrow.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let count = |owned: &HeldGroup| {
        refcount_of(owned.as_ptr(), payload_align(owned.group)).load(Ordering::Acquire)
    };
    let g = group_index::INHERITED_LIST_TABLE;
    assert_eq!(LIST_TABLE_VALUE_COUNT, 6);
    assert_eq!(UI_VALUE_COUNT, 8);
    let handle_size = std::mem::size_of::<ComputedStyleValueHandle>();
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, list_style_type),
        0
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, list_style_image),
        handle_size
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, quotes),
        2 * handle_size
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, border_spacing_horizontal),
        3 * handle_size
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, border_spacing_vertical),
        3 * handle_size + 4
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, ruby_align),
        3 * handle_size + 8
    );
    assert_eq!(
        std::mem::offset_of!(InheritedListTableValues, ruby_position),
        3 * handle_size + 9
    );
    assert!(
        matches!(list_type.data(), StyleValueData::CounterStyle(payload) if !payload.is_symbols && payload.name.units().iter().copied().eq("square".encode_utf16()))
    );
    assert_eq!(word(&image), keyword::NONE);
    assert_eq!(word(&quotes), keyword::NONE);
    let StyleValueData::ValueList { values, .. } = spacing.data() else {
        panic!("border-spacing pair");
    };
    let px = |value: &RetainedStyleValueData| {
        let StyleValueData::Length { value, unit } = value.data() else {
            panic!("absolute border-spacing");
        };
        assert_eq!(*unit, px_length_unit());
        assert!(*value >= 0.0 && value.fract() == 0.0);
        CssPixels::from_integer(*value as i64).raw_value()
    };
    assert_eq!(values.as_slice().len(), 2);
    let horizontal = px(&values.as_slice()[0]);
    let vertical = px(&values.as_slice()[1]);
    assert_eq!(horizontal, CssPixels::from_integer(3).raw_value());
    assert_eq!(vertical, CssPixels::from_integer(5).raw_value());
    let initial = unsafe {
        HeldGroup::adopt(
            g,
            publish_group_payload(g, InheritedListTableValues::initial()),
        )
    };
    let defaults = GroupShares {
        parent: None,
        default: borrowed(&initial),
    };
    let default_share = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, InheritedListTableValues::initial(), defaults),
        )
    };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    let mut built = InheritedListTableValues::initial();
    let witness = StyleValueArc::new(list_type.data().clone());
    let source = RetainedStyleValueData::from_arc(witness.clone());
    built.list_style_type = ComputedStyleValueHandle::from_retained(&source);
    built.list_style_image = ComputedStyleValueHandle::from_retained(&image);
    built.quotes = ComputedStyleValueHandle::from_retained(&quotes);
    built.border_spacing_horizontal = horizontal;
    built.border_spacing_vertical = vertical;
    built.ruby_align = enums::keyword_to_ruby_align(word(&ruby_align)).unwrap();
    built.ruby_position = enums::keyword_to_ruby_position(word(&ruby_position)).unwrap();
    for property in [
        property_id::LIST_STYLE_TYPE,
        property_id::LIST_STYLE_IMAGE,
        property_id::QUOTES,
        property_id::BORDER_SPACING,
        property_id::RUBY_ALIGN,
        property_id::RUBY_POSITION,
    ] {
        assert!(property_is_inherited(property));
        assert_eq!(property_style_group_index(property), Some(g as u8));
        assert!(trailing_slot(g, property));
    }
    assert!(!property_is_inherited(property_id::WIDTH));
    let mut entries = [
        (property_id::LIST_STYLE_TYPE, source.clone()),
        (property_id::LIST_STYLE_IMAGE, image.clone()),
        (property_id::QUOTES, quotes.clone()),
        (property_id::BORDER_SPACING, spacing.clone()),
        (property_id::RUBY_ALIGN, ruby_align),
        (property_id::RUBY_POSITION, ruby_position),
    ];
    let parent = native_retained_group(
        g,
        &entries,
        &EMPTY_INPUT,
        defaults,
        build_inherited_list_table_group,
    );
    assert!(borrowed(&parent).values::<InheritedListTableValues>() == &built);
    assert_ne!(parent.as_ptr(), initial.as_ptr());
    assert_eq!(
        borrowed(&parent).group_values().len(),
        LIST_TABLE_VALUE_COUNT
    );
    // A child with identical inherited values shares the original parent payload.
    let shares = GroupShares { parent: Some(borrowed(&parent)), ..defaults };
    let child = native_retained_group(
        g,
        &entries,
        &EMPTY_INPUT,
        shares,
        build_inherited_list_table_group,
    );
    assert_eq!(parent.as_ptr(), child.as_ptr());
    assert_eq!(count(&parent), 2);
    let mut changed = built;
    changed.border_spacing_vertical = CssPixels::from_integer(6).raw_value();
    assert!(borrowed(&child).values::<InheritedListTableValues>() != &changed);
    entries[3].1 = alternate_spacing;
    let changed_child = native_retained_group(
        g,
        &entries,
        &EMPTY_INPUT,
        shares,
        build_inherited_list_table_group,
    );
    assert!(borrowed(&changed_child).values::<InheritedListTableValues>() == &changed);
    drop(changed);
    drop(entries);
    assert_ne!(parent.as_ptr(), changed_child.as_ptr());
    drop(changed_child);
    drop(parent);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, child.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&child)));
    drop(child);
    drop(source);
    drop(list_type);
    let actual = borrowed(&copy).values::<InheritedListTableValues>();
    assert!(actual.list_style_type.data() == Some(&witness));
    assert!(actual.list_style_image.data() == Some(image.data()));
    assert!(actual.quotes.data() == Some(quotes.data()));
    assert_eq!(actual.border_spacing_horizontal, horizontal);
    assert_eq!(actual.border_spacing_vertical, vertical);
    assert_eq!(actual.ruby_align, enums::ruby_align::CENTER);
    assert_eq!(actual.ruby_position, enums::ruby_position::UNDER);
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));

    let g = group_index::INHERITED_UI;
    for property in [
        property_id::CARET_COLOR,
        property_id::ACCENT_COLOR,
        property_id::CURSOR,
        property_id::FORCED_COLOR_ADJUST,
        property_id::INTERPOLATE_SIZE,
        property_id::SCROLLBAR_COLOR,
        property_id::COLOR_SCHEME,
        property_id::IMAGE_RENDERING,
    ] {
        assert!(property_is_inherited(property));
        assert_eq!(property_style_group_index(property), Some(g as u8));
        assert!(trailing_slot(g, property));
    }
    assert_eq!(std::mem::offset_of!(RetainedComputedCursorList, pointer), 0);
    assert_eq!(
        std::mem::offset_of!(RetainedComputedCursorList, length),
        std::mem::size_of::<*mut ComputedCursor>()
    );
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, InheritedUIValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrowed(&initial),
    };
    let default_share = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, InheritedUIValues::initial(), defaults),
        )
    };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    let mut built = InheritedUIValues::initial();
    assert_eq!(word(&caret), keyword::CURRENTCOLOR);
    assert!(!value_depends_on_current_color(accent.data()));
    assert!(!value_depends_on_color_scheme(accent.data()));
    let Rgba { r, g: green, b, a } =
        to_color(accent.data(), &EMPTY_INPUT).expect("absolute accent color");
    built.caret_color = ComputedColorOrAuto {
        is_auto: false,
        color: StyleColor::CURRENT_COLOR,
    };
    built.accent_color = ComputedColorOrAuto {
        is_auto: false,
        color: StyleColor::rgba(u32::from_le_bytes([b, green, r, a])),
    };
    built.cursor = RetainedComputedCursorList::from_vec(vec![ComputedCursor {
        is_cursor_value: false,
        cursor: ComputedStyleValueHandle::empty(),
        predefined: enums::keyword_to_cursor_predefined(word(&cursor)).unwrap(),
    }]);
    built.forced_color_adjust = enums::keyword_to_forced_color_adjust(word(&forced)).unwrap();
    built.interpolate_size = enums::keyword_to_interpolate_size(word(&interpolate)).unwrap();
    built.image_rendering = enums::keyword_to_image_rendering(word(&rendering)).unwrap();
    assert_eq!(built.cursor.as_slice().len(), 1);
    let mut paint = built.clone();
    paint.accent_color.color = StyleColor::rgba(0xff00_2211);
    assert!(built != paint);
    assert!(built.layout_inputs_equal(&paint));
    let mut layout = built.clone();
    layout.image_rendering = enums::image_rendering::AUTO;
    assert!(!built.layout_inputs_equal(&layout));
    drop(layout);
    let parent = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, built.clone(), defaults),
        )
    };
    assert_eq!(borrowed(&parent).group_values().len(), UI_VALUE_COUNT);
    let child = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                built,
                GroupShares {
                    parent: Some(borrowed(&parent)),
                    default: borrowed(&initial),
                },
            ),
        )
    };
    assert_eq!(child.as_ptr(), parent.as_ptr());
    assert_eq!(count(&parent), 2);
    let paint_group = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                paint,
                GroupShares {
                    parent: Some(borrowed(&parent)),
                    default: borrowed(&initial),
                },
            ),
        )
    };
    assert_ne!(paint_group.as_ptr(), parent.as_ptr());
    assert!(
        borrowed(&parent)
            .values::<InheritedUIValues>()
            .layout_inputs_equal(borrowed(&paint_group).values::<InheritedUIValues>())
    );
    drop(paint_group);
    drop(parent);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, child.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&child)));
    assert_ne!(
        borrowed(&copy).values::<InheritedUIValues>().cursor.pointer,
        borrowed(&child)
            .values::<InheritedUIValues>()
            .cursor
            .pointer
    );
    drop(child);
    drop(caret);
    drop(accent);
    drop(cursor);
    let actual = borrowed(&copy).values::<InheritedUIValues>();
    assert!(!actual.caret_color.is_auto);
    assert_eq!(actual.caret_color.color.resolve(0xff12_3456), 0xff12_3456);
    assert_eq!(actual.caret_color.color.resolve(0xffab_cdef), 0xffab_cdef);
    assert!(!actual.accent_color.is_auto);
    assert_eq!(actual.accent_color.color.resolve(0), 0xff12_3456);
    assert_eq!(
        actual.cursor.as_slice()[0].predefined,
        enums::cursor_predefined::POINTER
    );
    assert!(!actual.cursor.as_slice()[0].is_cursor_value);
    assert!(actual.cursor.as_slice()[0].cursor.data().is_none());
    assert_eq!(actual.forced_color_adjust, enums::forced_color_adjust::NONE);
    assert_eq!(
        actual.interpolate_size,
        enums::interpolate_size::ALLOW_KEYWORDS
    );
    assert_eq!(actual.image_rendering, enums::image_rendering::PIXELATED);
    assert!(actual.scrollbar_color.is_auto);
    assert!(actual.color_schemes.as_slice().is_empty());
    drop(copy);
    println!(
        "r9 inherited group native trailing slots: list-table={LIST_TABLE_VALUE_COUNT} ui={UI_VALUE_COUNT}"
    );
}

const CONTENT_VALUE_COUNT: usize = count_group_slots(group_index::CONTENT);
const ANCHOR_VALUE_COUNT: usize = count_group_slots(group_index::ANCHOR);

// Restricted lookup for the exact materialization ranges of the pinned
// table_group_builder. No missing property fallback or fake StyleGroups.
struct FixtureLonghands<'a>(&'a [(u16, RetainedStyleValueData)]);
impl FixtureLonghands<'_> {
    fn handle(&self, property: u16) -> &RetainedStyleValueData {
        &self
            .0
            .iter()
            .find(|(id, _)| *id == property)
            .expect("complete admitted fixture")
            .1
    }
    fn value(&self, property: u16) -> Option<&StyleValueData> {
        self.handle(property).optional_data()
    }
}

// The original lowerers are shared by fixture and real GroupValues reads.
trait NativeLonghandRead {
    fn handle(&self, property: u16) -> &RetainedStyleValueData;
    fn value(&self, property: u16) -> Option<&StyleValueData> {
        self.handle(property).optional_data()
    }
}
impl NativeLonghandRead for FixtureLonghands<'_> {
    fn handle(&self, property: u16) -> &RetainedStyleValueData {
        FixtureLonghands::handle(self, property)
    }
}
impl NativeLonghandRead for crate::css::table_group_builder::LonghandSource<'_> {
    fn handle(&self, property: u16) -> &RetainedStyleValueData {
        crate::css::table_group_builder::LonghandSource::handle(self, property)
    }
}

pub(crate) fn verify_content_anchor_publication(
    content: [(u16, RetainedStyleValueData); 4],
    content_alt: RetainedStyleValueData,
    content_plain: RetainedStyleValueData,
    nonlist_counter: RetainedStyleValueData,
    anchor: [(u16, RetainedStyleValueData); 7],
    anchor_auto: [(u16, RetainedStyleValueData); 7],
) {
    use libweb_css_parser::css::{
        css_enums as enums,
        property_metadata::{property_is_inherited, property_style_group_index},
    };
    fn borrowed(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: the owner retains a registered payload for the entire borrow.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    assert_eq!(CONTENT_VALUE_COUNT, 4);
    assert_eq!(ANCHOR_VALUE_COUNT, 7);
    let g = group_index::CONTENT;
    for (property, _) in &content {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, ContentValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrowed(&initial),
    };
    let default_share = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, ContentValues::initial(), defaults),
        )
    };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    assert_eq!(
        rust_content_group_generated_content_facts(borrowed(&initial).values::<ContentValues>()),
        0
    );
    let mut built = ContentValues::initial();
    fill_content_fixture(&FixtureLonghands(&content), &mut built);
    // The genuine content facts reader sees list-item definitions and references.
    let defines = GENERATED_CONTENT_DEFINES_LIST_ITEM_COUNTER;
    let shows = GENERATED_CONTENT_SHOWS_LIST_ITEM_COUNTER;
    assert_eq!(
        rust_content_group_generated_content_facts(&built),
        defines | shows
    );
    let mut alternate = ContentValues::initial();
    alternate.content = ComputedStyleValueHandle::from_retained(&content_alt);
    assert_eq!(
        rust_content_group_generated_content_facts(&alternate),
        shows
    );
    alternate.content = ComputedStyleValueHandle::from_retained(&content_plain);
    assert_eq!(rust_content_group_generated_content_facts(&alternate), 0);
    alternate.counter_reset = ComputedStyleValueHandle::from_retained(&nonlist_counter);
    assert_eq!(rust_content_group_generated_content_facts(&alternate), 0);
    for (property, value) in &content[1..] {
        let mut one = ContentValues::initial();
        let value = ComputedStyleValueHandle::from_retained(value);
        match *property {
            property_id::COUNTER_INCREMENT => one.counter_increment = value,
            property_id::COUNTER_RESET => one.counter_reset = value,
            property_id::COUNTER_SET => one.counter_set = value,
            _ => unreachable!(),
        }
        assert_eq!(rust_content_group_generated_content_facts(&one), defines);
    }
    // A separate witness lets us assert the last payload reference really retires.
    let witness = StyleValueArc::new(content[0].1.data().clone());
    let source = RetainedStyleValueData::from_arc(witness.clone());
    built.content = ComputedStyleValueHandle::from_retained(&source);
    let mut content = content;
    content[0].1 = source.clone();
    let first = native_retained_group(g, &content, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, defaults, build_content_group);
    assert!(borrowed(&first).values::<ContentValues>() == &built);
    // Original constraint-only descriptor path must share the default
    // without allocating a scratch payload when all four values are initial.
    let empty = content.each_ref().map(|(id, _)| (*id, libweb_css_parser::css::style_compute::initial_value_handle(*id).clone()));
    let default_again = native_retained_group(g, &empty, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, defaults, build_content_group);
    assert_eq!(default_again.as_ptr(), initial.as_ptr());
    drop(default_again);

    assert_ne!(first.as_ptr(), initial.as_ptr());
    assert_eq!(borrowed(&first).group_values().len(), CONTENT_VALUE_COUNT);
    let shared = native_retained_group(g, &content, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, GroupShares { parent: Some(borrowed(&first)), default: borrowed(&initial) }, build_content_group);
    drop(built);
    assert_eq!(shared.as_ptr(), first.as_ptr());
    let changed = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                alternate,
                GroupShares {
                    parent: Some(borrowed(&first)),
                    default: borrowed(&initial),
                },
            ),
        )
    };
    assert_ne!(changed.as_ptr(), first.as_ptr());
    drop(changed);
    drop(first);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&shared)));
    drop(shared);
    drop(source);
    drop(content);
    let actual = borrowed(&copy).values::<ContentValues>();
    assert!(actual.content.data() == Some(&witness));
    assert_eq!(
        rust_content_group_generated_content_facts(actual),
        defines | shows
    );
    assert!(!StyleValueArc::is_unique(&witness));
    let word = std::mem::size_of::<ComputedStyleValueHandle>();
    assert_eq!(std::mem::offset_of!(ContentValues, content), 0);
    assert_eq!(std::mem::offset_of!(ContentValues, counter_increment), word);
    assert_eq!(std::mem::offset_of!(ContentValues, counter_reset), 2 * word);
    assert_eq!(std::mem::offset_of!(ContentValues, counter_set), 3 * word);
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));

    let g = group_index::ANCHOR;
    for (property, _) in &anchor {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    let initial = unsafe { HeldGroup::adopt(g, publish_group_payload(g, AnchorValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrowed(&initial),
    };
    let default_share = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, AnchorValues::initial(), defaults),
        )
    };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    // Original table_group_builder body, not handwritten mappings of anchor enums.
    let auto = build_anchor_fixture(&FixtureLonghands(&anchor_auto));
    assert!(auto.anchor_names.as_slice().is_empty());
    assert!(auto.anchor_scope_all);
    assert!(auto.anchor_scope_names.as_slice().is_empty());
    assert_eq!(auto.position_anchor_type, 2);
    assert_eq!(auto.position_anchor_name.raw(), 0);
    assert!(auto.position_area.as_slice().is_empty());
    assert!(auto.position_try_fallbacks.as_slice().is_empty());
    assert!(!auto.has_position_try_order);
    assert!(auto.position_visibility_always);
    assert!(!auto.position_visibility_anchors_visible);
    assert!(!auto.position_visibility_no_overflow);
    let auto_published = native_retained_group(
        g,
        &anchor_auto,
        &libweb_css_parser::css::color_resolution::EMPTY_INPUT,
        defaults,
        build_anchor_group,
    );
    assert!(borrowed(&auto_published).values::<AnchorValues>() == &auto);
    drop(auto_published);
    drop(auto);
    drop(anchor_auto);
    let built = build_anchor_fixture(&FixtureLonghands(&anchor));
    let input = &libweb_css_parser::css::color_resolution::EMPTY_INPUT;
    let first = native_retained_group(g, &anchor, input, defaults, build_anchor_group);
    assert!(borrowed(&first).values::<AnchorValues>() == &built);
    assert_ne!(first.as_ptr(), initial.as_ptr());
    assert_eq!(borrowed(&first).group_values().len(), ANCHOR_VALUE_COUNT);
    let shared = native_retained_group(
        g,
        &anchor,
        input,
        GroupShares { parent: Some(borrowed(&first)), ..defaults },
        build_anchor_group,
    );
    assert_eq!(shared.as_ptr(), first.as_ptr());
    let mut changed = built;
    changed.position_visibility_no_overflow = false;
    assert!(borrowed(&first).values::<AnchorValues>() != &changed);
    let changed = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                changed,
                GroupShares {
                    parent: Some(borrowed(&first)),
                    default: borrowed(&initial),
                },
            ),
        )
    };
    assert_ne!(changed.as_ptr(), first.as_ptr());
    drop(changed);
    drop(first);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrowed(&copy).equals(borrowed(&shared)));
    assert_ne!(
        borrowed(&copy)
            .values::<AnchorValues>()
            .position_try_fallbacks
            .pointer,
        borrowed(&shared)
            .values::<AnchorValues>()
            .position_try_fallbacks
            .pointer
    );
    drop(shared);
    drop(anchor);
    let actual = borrowed(&copy).values::<AnchorValues>();
    let name = |value: &RetainedUtf16FlyString| String::from_utf16_lossy(&value.to_utf16());
    let names = actual.anchor_names.as_slice();
    assert_eq!(names.len(), 2);
    assert_eq!(name(&names[0]), "--first");
    assert_eq!(name(&names[1]), "--second");
    assert!(!actual.anchor_scope_all);
    assert_eq!(actual.anchor_scope_names.as_slice().len(), 1);
    assert_eq!(name(&actual.anchor_scope_names.as_slice()[0]), "--first");
    assert_eq!(actual.position_anchor_type, 3);
    assert_eq!(name(&actual.position_anchor_name), "--second");
    assert_eq!(
        actual.position_area.as_slice(),
        &[enums::position_area::LEFT, enums::position_area::TOP]
    );
    let fallbacks = actual.position_try_fallbacks.as_slice();
    assert_eq!(fallbacks.len(), 2);
    assert_eq!(name(&fallbacks[0].name), "--fallback");
    assert_eq!(fallbacks[0].tactic_count, 1);
    assert_eq!(fallbacks[0].tactics[0], enums::try_tactic::FLIP_BLOCK);
    assert!(!fallbacks[0].has_position_area);
    assert!(fallbacks[1].has_position_area);
    assert_eq!(
        fallbacks[1].position_area.as_slice(),
        &[enums::position_area::RIGHT, enums::position_area::BOTTOM]
    );
    assert!(actual.has_position_try_order);
    assert_eq!(actual.position_try_order, enums::try_order::MOST_WIDTH);
    assert!(!actual.position_visibility_always);
    assert!(!actual.position_visibility_anchors_valid);
    assert!(actual.position_visibility_anchors_visible);
    assert!(actual.position_visibility_no_overflow);
    drop(copy);
    println!(
        "r9 content/anchor group native trailing slots: content={CONTENT_VALUE_COUNT} anchor={ANCHOR_VALUE_COUNT}"
    );
}

pub(crate) fn verify_native_ui_table(
    primary: [(u16, RetainedStyleValueData); 8],
    alternate: [(u16, RetainedStyleValueData); 8],
) {
    use libweb_css_parser::css::{color_resolution::{EMPTY_INPUT, PREFERRED_COLOR_SCHEME_DARK, accent_color}, css_enums as enums};
    fn borrow(group: &HeldGroup) -> GroupPayloadRef<'_> {
        unsafe { GroupPayloadRef::new(group.group, group.as_ptr()).unwrap() }
    }
    let g = group_index::INHERITED_UI;
    let initial = unsafe { HeldGroup::adopt(g, publish_group_payload(g, InheritedUIValues::initial())) };
    let defaults = GroupShares { parent: None, default: borrow(&initial) };
    let dark = PREFERRED_COLOR_SCHEME_DARK;
    let input = ColorResolutionInput { scheme: Some(dark), ..EMPTY_INPUT };
    let owned = native_retained_group_with_facts(g, &primary, &input, defaults, Some((false, 0, dark)), build_inherited_ui_group).unwrap();
    let actual = borrow(&owned).values::<InheritedUIValues>();
    assert_eq!(actual.color_scheme, dark);
    assert!(actual.color_scheme_only);
    let names: Vec<_> = actual.color_schemes.as_slice().iter().map(|name| String::from_utf16_lossy(&name.to_utf16())).collect();
    assert_eq!(names, ["light", "dark"]);
    assert!(!actual.scrollbar_color.is_auto);
    assert_eq!(actual.scrollbar_color.thumb_color, 0xff11_2233);
    assert_eq!(actual.scrollbar_color.track_color, 0xff44_5566);
    assert!(!actual.caret_color.is_auto && !actual.accent_color.is_auto);
    assert_eq!(actual.caret_color.color, StyleColor::CURRENT_COLOR);
    assert_eq!(actual.accent_color.color.resolve(0), 0xff12_3456);
    assert_eq!(actual.cursor.as_slice()[0].predefined, enums::cursor_predefined::POINTER);
    assert_eq!(actual.forced_color_adjust, enums::forced_color_adjust::NONE);
    assert_eq!(actual.interpolate_size, enums::interpolate_size::ALLOW_KEYWORDS);
    assert_eq!(actual.image_rendering, enums::image_rendering::PIXELATED);
    let shared = native_retained_group_with_facts(g, &primary, &input, GroupShares { parent: Some(borrow(&owned)), ..defaults }, Some((false, 0, dark)), build_inherited_ui_group).unwrap();
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    let other = native_retained_group_with_facts(g, &alternate, &input, defaults, Some((false, 0, dark)), build_inherited_ui_group).unwrap();
    assert_ne!(other.as_ptr(), owned.as_ptr());
    let alt = borrow(&other).values::<InheritedUIValues>();
    assert!(alt.scrollbar_color.is_auto && alt.accent_color.is_auto && alt.caret_color.is_auto);
    assert_eq!(alt.accent_color.color.resolve(0), packed_color(accent_color(true)));
    assert!(alt.color_schemes.as_slice().is_empty() && !alt.color_scheme_only);
    drop(other);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(borrow(&copy).values::<InheritedUIValues>().cursor.pointer, actual.cursor.pointer);
    assert_ne!(borrow(&copy).values::<InheritedUIValues>().color_schemes.raws().as_ptr(), actual.color_schemes.raws().as_ptr());
    drop(shared);
    drop(owned);
    drop(primary);
    drop(alternate);
    assert_eq!(borrow(&copy).values::<InheritedUIValues>().color_schemes.as_slice().len(), 2);
    drop(copy);
    println!("r9 actual inherited UI table builder: resolved colors, scheme and ownership ok");
}

const TEXT_RESET_VALUE_COUNT: usize = count_group_slots(group_index::TEXT_RESET);
const MASK_VALUE_COUNT: usize = count_group_slots(group_index::MASK);

pub(crate) fn verify_text_mask_publication(
    text: [(u16, RetainedStyleValueData); 5],
    text_font: [(u16, RetainedStyleValueData); 5],
    text_auto: [(u16, RetainedStyleValueData); 5],
    mask: [(u16, RetainedStyleValueData); 16],
) {
    use libweb_css_parser::css::{
        color_resolution::EMPTY_INPUT,
        css_enums::{text_decoration_line, text_decoration_style},
        property_metadata::{property_is_inherited, property_style_group_index},
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: the original owner keeps a registered payload live.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::TEXT_RESET;
    for (property, _) in &text {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    assert_eq!(TEXT_RESET_VALUE_COUNT, 5);
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, TextResetValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let auto = native_retained_group(g, &text_auto, &EMPTY_INPUT, defaults, |source, input, _, shares| build_text_reset_group(source, input, shares));
    assert_eq!(auto.as_ptr(), initial.as_ptr());
    let auto_values = borrow(&auto).values::<TextResetValues>();
    assert_eq!(
        auto_values.text_decoration_thickness_kind,
        text_decoration_thickness_kind::AUTO
    );
    assert!(auto_values.text_decoration_thickness.data().is_none());
    assert!(auto_values.text_decoration_lines.as_slice().is_empty());
    drop(auto);
    let font = native_retained_group(g, &text_font, &EMPTY_INPUT, defaults, |source, input, _, shares| build_text_reset_group(source, input, shares));
    let fixture = unsafe { HeldGroup::adopt(g, build_text_reset_group(&FixtureLonghands(&text_font), &EMPTY_INPUT, defaults)) };
    assert!(borrow(&font).equals(borrow(&fixture)));
    drop(fixture);
    let font_values = borrow(&font).values::<TextResetValues>();
    assert_eq!(
        font_values.text_decoration_thickness_kind,
        text_decoration_thickness_kind::FROM_FONT
    );
    assert!(font_values.text_decoration_thickness.data().is_none());
    assert_eq!(
        font_values.text_decoration_lines.as_slice(),
        &[text_decoration_line::OVERLINE]
    );
    assert_eq!(
        font_values.text_decoration_color.resolve(0xff00_0000),
        0xff12_3456
    );
    assert!(font_values.white_space_trim_discard_inner);
    assert!(!font_values.white_space_trim_discard_before);
    assert!(!font_values.white_space_trim_discard_after);

    let mut text = text;
    let thickness = StyleValueArc::new(text[1].1.data().clone());
    text[1].1 = RetainedStyleValueData::from_arc(thickness.clone());
    let owned = native_retained_group(g, &text, &EMPTY_INPUT, defaults, |source, input, _, shares| build_text_reset_group(source, input, shares));
    let fixture = unsafe { HeldGroup::adopt(g, build_text_reset_group(&FixtureLonghands(&text), &EMPTY_INPUT, defaults)) };
    assert!(borrow(&owned).equals(borrow(&fixture)));
    drop(fixture);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), TEXT_RESET_VALUE_COUNT);
    assert!(borrow(&owned).values::<TextResetValues>() != font_values);
    assert!(
        borrow(&owned)
            .values::<TextResetValues>()
            .layout_inputs_equal(font_values)
    );
    drop(font);
    let shared = native_retained_group(
        g, &text, &EMPTY_INPUT, GroupShares { parent: Some(borrow(&owned)), ..defaults },
        |source, input, _, shares| build_text_reset_group(source, input, shares),
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(
        borrow(&copy)
            .values::<TextResetValues>()
            .text_decoration_lines
            .pointer,
        borrow(&shared)
            .values::<TextResetValues>()
            .text_decoration_lines
            .pointer
    );
    drop(shared);
    drop(text);
    let actual = borrow(&copy).values::<TextResetValues>();
    assert_eq!(
        actual.text_decoration_lines.as_slice(),
        &[
            text_decoration_line::UNDERLINE,
            text_decoration_line::LINE_THROUGH
        ]
    );
    assert_eq!(
        actual.text_decoration_thickness_kind,
        text_decoration_thickness_kind::LENGTH_PERCENTAGE
    );
    assert!(actual.text_decoration_thickness.data() == Some(&thickness));
    assert!(
        matches!(actual.text_decoration_thickness.data(), Some(StyleValueData::Length { value, .. }) if *value == 3.0)
    );
    assert_eq!(actual.text_decoration_style, text_decoration_style::WAVY);
    assert_eq!(actual.text_decoration_color, StyleColor::CURRENT_COLOR);
    assert_eq!(
        actual.text_decoration_color.resolve(0xffab_cdef),
        0xffab_cdef
    );
    assert!(actual.white_space_trim_discard_before && actual.white_space_trim_discard_after);
    assert!(!actual.white_space_trim_discard_inner);
    assert!(!StyleValueArc::is_unique(&thickness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&thickness));

    let g = group_index::MASK;
    assert_eq!(MASK_VALUE_COUNT, 0);
    let mut mask = mask;
    for (property, _) in &mask {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(
            !trailing_slot(g, *property),
            "mask property is a canonical handle"
        );
        assert!(
            MASK_HANDLE_OFFSETS
                .iter()
                .any(|(id, group, _)| id == property && *group == g)
        );
    }
    let initial = unsafe { HeldGroup::adopt(g, publish_group_payload(g, MaskValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let equal = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, MaskValues::initial(), defaults),
        )
    };
    assert_eq!(equal.as_ptr(), initial.as_ptr());
    drop(equal);
    let witness = StyleValueArc::new(mask[0].1.data().clone());
    mask[0].1 = RetainedStyleValueData::from_arc(witness.clone());
    let mut built = MaskValues::initial();
    fill_mask_fixture(&FixtureLonghands(&mask), &mut built);
    assert!(built != *borrow(&initial).values::<MaskValues>());
    assert!(built.layout_inputs_equal(borrow(&initial).values::<MaskValues>()));
    let owned = native_retained_group(g, &mask, &EMPTY_INPUT, defaults, build_mask_group);
    assert!(borrow(&owned).values::<MaskValues>() == &built);

    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), MASK_VALUE_COUNT);
    let shared = native_retained_group(g, &mask, &EMPTY_INPUT, GroupShares { parent: Some(borrow(&owned)), default: borrow(&initial) }, build_mask_group);
    drop(built);
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    drop(shared);
    // Both the original offset table and original materializer agree on every handle.
    let actual = borrow(&copy).values::<MaskValues>();
    let fields = [
        &actual.mask_image,
        &actual.mask_type,
        &actual.clip_path,
        &actual.mask_mode,
        &actual.mask_repeat,
        &actual.mask_position,
        &actual.mask_clip,
        &actual.mask_origin,
        &actual.mask_size,
        &actual.mask_composite,
        &actual.mask_border_source,
        &actual.mask_border_slice,
        &actual.mask_border_width,
        &actual.mask_border_outset,
        &actual.mask_border_repeat,
        &actual.mask_border_mode,
    ];
    let base = std::ptr::from_ref(actual) as usize;
    for ((property, source), field) in mask.iter().zip(fields) {
        assert!(field.data() == Some(source.data()));
        let (_, _, offset) = MASK_HANDLE_OFFSETS
            .iter()
            .find(|(id, _, _)| id == property)
            .unwrap();
        assert_eq!(std::ptr::from_ref(field) as usize - base, *offset);
    }
    drop(mask);
    assert!(borrow(&copy).values::<MaskValues>().mask_image.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!(
        "r9 text reset and mask native trailing slots: text={TEXT_RESET_VALUE_COUNT} mask={MASK_VALUE_COUNT}"
    );
    println!("r9 actual descriptor retained groups: content, mask and repeating background clip ok");
}

// Materialized scalar facts intentionally come only from the admitted
// fixture. Original MiscLayoutValues construction, appearance compat
// normalization, retention and layout-vs-paint equality run below; the
// general C++ misc-layout materializer does not.
pub(crate) fn verify_misc_layout_publication(values: [RetainedStyleValueData; 30]) {
    use super::computed_value_types::StyleColor;
    use libweb_css_parser::css::{
        color_resolution::{EMPTY_INPUT, Rgba, to_color},
        css_enums::{
            appearance, background_box, box_decoration_break, break_between, break_inside,
            column_fill, column_span, content_visibility, keyword, keyword_to_appearance,
            keyword_to_box_decoration_break, keyword_to_break_between, keyword_to_break_inside,
            keyword_to_column_fill, keyword_to_column_span, keyword_to_content_visibility,
            keyword_to_line_style, keyword_to_object_fit, keyword_to_outline_style,
            keyword_to_rule_break, keyword_to_rule_overlap, line_style, object_fit, outline_style,
            rule_break, rule_overlap,
        },
        css_pixels::CssPixels,
        style_compute::px_length_unit,
        style_value::{value_depends_on_color_scheme, value_depends_on_current_color},
    };
    let [
        column_span_value,
        break_before_value,
        break_after_value,
        break_inside_value,
        column_rule_style_value,
        box_decoration_break_value,
        column_fill_value,
        appearance_value,
        outline_style_value,
        object_fit_value,
        column_height_value,
        outline_color_value,
        outline_width_value,
        column_rule_color_value,
        column_rule_width_value,
        outline_offset_value,
        object_position_value,
        shape_threshold_value,
        shape_margin_value,
        shape_outside_value,
        content_visibility_value,
        overflow_clip_margin_top_value,
        column_rule_break_value,
        row_rule_break_value,
        rule_overlap_value,
        row_rule_color_value,
        row_rule_style_value,
        row_rule_width_value,
        changed_outline_color_value,
        changed_outline_width_value,
    ] = values;
    let enum_of = |value: &RetainedStyleValueData, convert: fn(u16) -> Option<u8>| {
        let StyleValueData::Keyword { keyword } = value.data() else {
            panic!("misc-layout keyword winner");
        };
        convert(*keyword).expect("misc-layout keyword maps to its enum")
    };
    let color = |value: &RetainedStyleValueData| {
        if matches!(value.data(), StyleValueData::Keyword { keyword } if *keyword == keyword::CURRENTCOLOR)
        {
            return StyleColor::CURRENT_COLOR;
        }
        assert!(!value_depends_on_color_scheme(value.data()));
        assert!(!value_depends_on_current_color(value.data()));
        let Rgba { r, g, b, a } =
            to_color(value.data(), &EMPTY_INPUT).expect("absolute fixture color");
        // Exact C++ Color::value() byte order, inverse of pinned Rgba::from_packed.
        StyleColor::rgba(u32::from_le_bytes([b, g, r, a]))
    };
    let px = |value: &RetainedStyleValueData| {
        let StyleValueData::Length { value, unit } = value.data() else {
            panic!("misc-layout px length winner");
        };
        assert_eq!(*unit, px_length_unit());
        assert!(*value >= 0.0 && value.fract() == 0.0);
        CssPixels::from_integer(*value as i64)
    };
    let group = group_index::MISC_LAYOUT;
    fn borrowed(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        assert_eq!(owned.group, group_index::MISC_LAYOUT);
        // SAFETY: owned retains a live payload of its registered type.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let count = |owned: &HeldGroup| {
        refcount_of(owned.as_ptr(), payload_align(group)).load(Ordering::Acquire)
    };
    let initial = unsafe {
        HeldGroup::adopt(group, publish_group_payload(group, MiscLayoutValues::initial()))
    };
    let defaults = GroupShares { parent: None, default: borrowed(&initial) };
    let default_share = unsafe {
        HeldGroup::adopt(
            group,
            share_or_publish_group_payload(group, MiscLayoutValues::initial(), defaults),
        )
    };
    assert_eq!(default_share.as_ptr(), initial.as_ptr());
    drop(default_share);
    assert_eq!(count(&initial), 1);
    let initial_values = borrowed(&initial).values::<MiscLayoutValues>();
    assert_eq!(initial_values.column_span, column_span::NONE);
    assert_eq!(initial_values.break_before, break_between::AUTO);
    assert_eq!(initial_values.outline_color, StyleColor::CURRENT_COLOR);
    assert_eq!(initial_values.outline_width, CssPixels::from_integer(3));
    assert_eq!(initial_values.content_visibility, content_visibility::VISIBLE);
    assert!(!initial_values.overflow_clip_margin.top.has_visual_box);

    let shape_witness = StyleValueArc::new(shape_outside_value.data().clone());
    let shape_source = RetainedStyleValueData::from_arc(shape_witness.clone());
    let mut built = MiscLayoutValues::initial();
    built.column_span = enum_of(&column_span_value, keyword_to_column_span);
    built.break_before = enum_of(&break_before_value, keyword_to_break_between);
    built.break_after = enum_of(&break_after_value, keyword_to_break_between);
    built.break_inside = enum_of(&break_inside_value, keyword_to_break_inside);
    built.column_rule_style = enum_of(&column_rule_style_value, keyword_to_line_style);
    built.box_decoration_break =
        enum_of(&box_decoration_break_value, keyword_to_box_decoration_break);
    built.column_fill = enum_of(&column_fill_value, keyword_to_column_fill);
    // The original builder's compat normalization: computed_appearance stays
    // raw, appearance normalizes compat keywords to auto.
    built.computed_appearance = enum_of(&appearance_value, keyword_to_appearance);
    built.appearance = match built.computed_appearance {
        appearance::SEARCHFIELD
        | appearance::TEXTAREA
        | appearance::PUSH_BUTTON
        | appearance::SLIDER_HORIZONTAL
        | appearance::CHECKBOX
        | appearance::RADIO
        | appearance::SQUARE_BUTTON
        | appearance::MENULIST
        | appearance::LISTBOX
        | appearance::METER
        | appearance::PROGRESS_BAR
        | appearance::BUTTON => appearance::AUTO,
        other => other,
    };
    built.outline_style = enum_of(&outline_style_value, keyword_to_outline_style);
    built.object_fit = enum_of(&object_fit_value, keyword_to_object_fit);
    built.column_height = ComputedSize::from_data(&column_height_value);
    built.outline_color = color(&outline_color_value);
    built.outline_width = px(&outline_width_value);
    built.column_rule_color = color(&column_rule_color_value);
    built.column_rule_width = px(&column_rule_width_value);
    built.outline_offset = px(&outline_offset_value);
    built.outline_offset_style_value =
        ComputedStyleValueHandle::from_retained(&outline_offset_value);
    let StyleValueData::Position(position) = object_position_value.data() else {
        panic!("object-position winner is a position value");
    };
    let position_offset = |edge: &RetainedStyleValueData| {
        let StyleValueData::Edge { offset, .. } = edge.data() else {
            panic!("object-position component is an edge value");
        };
        ComputedStyleValueHandle::from_retained(offset)
    };
    built.object_position_x = position_offset(&position.edge_x);
    built.object_position_y = position_offset(&position.edge_y);
    let StyleValueData::OpacityValue { value: threshold } = shape_threshold_value.data() else {
        panic!("shape-image-threshold alpha winner");
    };
    let StyleValueData::Number { value: threshold } = threshold.data() else {
        panic!("shape-image-threshold number winner");
    };
    built.shape_image_threshold = *threshold;
    built.shape_margin = ComputedStyleValueHandle::from_retained(&shape_margin_value);
    built.shape_outside = ComputedStyleValueHandle::from_retained(&shape_source);
    built.content_visibility = enum_of(&content_visibility_value, keyword_to_content_visibility);
    let StyleValueData::OverflowClipMargin { has_visual_box, visual_box, offset } =
        overflow_clip_margin_top_value.data()
    else {
        panic!("overflow-clip-margin-top winner");
    };
    built.overflow_clip_margin.top = ComputedOverflowClipMarginSide {
        has_visual_box: *has_visual_box,
        visual_box: *visual_box,
        offset: px(offset),
    };
    built.column_rules.color = ComputedStyleValueHandle::from_retained(&column_rule_color_value);
    built.column_rules.style = ComputedStyleValueHandle::from_retained(&column_rule_style_value);
    built.column_rules.width = ComputedStyleValueHandle::from_retained(&column_rule_width_value);
    built.column_rules.rule_break = enum_of(&column_rule_break_value, keyword_to_rule_break);
    built.row_rules.color = ComputedStyleValueHandle::from_retained(&row_rule_color_value);
    built.row_rules.style = ComputedStyleValueHandle::from_retained(&row_rule_style_value);
    built.row_rules.width = ComputedStyleValueHandle::from_retained(&row_rule_width_value);
    built.row_rules.rule_break = enum_of(&row_rule_break_value, keyword_to_rule_break);
    built.rule_overlap = enum_of(&rule_overlap_value, keyword_to_rule_overlap);

    // Paint-only fields (outline/column-rule color, gap rules, rule overlap)
    // keep layout-input equality; a layout field change breaks it.
    let mut paint_changed = built.clone();
    paint_changed.outline_color = color(&changed_outline_color_value);
    paint_changed.rule_overlap = rule_overlap::ROW_OVER_COLUMN;
    // Independently vary a gap-rule handle (column width 2px -> row width 3px).
    paint_changed.column_rules.width =
        ComputedStyleValueHandle::from_retained(&row_rule_width_value);
    assert!(built != paint_changed);
    assert!(built.layout_inputs_equal(&paint_changed));
    drop(paint_changed);
    let mut width_changed = built.clone();
    width_changed.outline_width = px(&changed_outline_width_value);
    assert!(!built.layout_inputs_equal(&width_changed));
    drop(width_changed);

    let mut entries = vec![
        (property_id::COLUMN_SPAN, column_span_value),
        (property_id::BREAK_BEFORE, break_before_value),
        (property_id::BREAK_AFTER, break_after_value),
        (property_id::BREAK_INSIDE, break_inside_value),
        (property_id::COLUMN_RULE_STYLE, column_rule_style_value.clone()),
        (property_id::BOX_DECORATION_BREAK, box_decoration_break_value),
        (property_id::COLUMN_FILL, column_fill_value),
        (property_id::APPEARANCE, appearance_value),
        (property_id::OUTLINE_STYLE, outline_style_value),
        (property_id::OBJECT_FIT, object_fit_value),
        (property_id::COLUMN_HEIGHT, column_height_value),
        (property_id::OUTLINE_COLOR, outline_color_value),
        (property_id::OUTLINE_WIDTH, outline_width_value),
        (property_id::COLUMN_RULE_COLOR, column_rule_color_value.clone()),
        (property_id::COLUMN_RULE_WIDTH, column_rule_width_value.clone()),
        (property_id::OUTLINE_OFFSET, outline_offset_value.clone()),
        (property_id::OBJECT_POSITION, object_position_value.clone()),
        (property_id::SHAPE_IMAGE_THRESHOLD, shape_threshold_value.clone()),
        (property_id::SHAPE_MARGIN, shape_margin_value.clone()),
        (property_id::SHAPE_OUTSIDE, shape_source.clone()),
        (property_id::CONTENT_VISIBILITY, content_visibility_value),
        (property_id::OVERFLOW_CLIP_MARGIN_TOP, overflow_clip_margin_top_value.clone()),
        (property_id::COLUMN_RULE_BREAK, column_rule_break_value),
        (property_id::ROW_RULE_BREAK, row_rule_break_value),
        (property_id::RULE_OVERLAP, rule_overlap_value),
        (property_id::ROW_RULE_COLOR, row_rule_color_value.clone()),
        (property_id::ROW_RULE_STYLE, row_rule_style_value.clone()),
        (property_id::ROW_RULE_WIDTH, row_rule_width_value.clone()),
    ];
    // The native default group seed has empty trailing longhand slots until
    // table computation. Materialize the actual upstream initial values for
    // every remaining descriptor, not a fabricated payload/default.
    for field in group_field_descriptors(group) {
        if !entries.iter().any(|(property, _)| *property == field.property_id) {
            let initial = super::style_compute::initial_value_handle(field.property_id);
            assert!(initial.optional_data().is_some());
            entries.push((field.property_id, initial.clone()));
        }
    }
    let owned = native_retained_group(group, &entries, &EMPTY_INPUT, defaults, build_misc_layout_group);
    assert!(borrowed(&owned).values::<MiscLayoutValues>() == &built);
    let flagged = native_retained_group_with_facts(
        group, &entries, &EMPTY_INPUT, defaults, Some((true, 0b0101, 0)), build_misc_layout_group
    ).unwrap();
    let facts = borrowed(&flagged).values::<MiscLayoutValues>();
    assert!(facts.native_appearance_disabled);
    assert_eq!(facts.user_agent_margin_sides, 0b0101);
    assert!(!facts.layout_inputs_equal(&built));
    assert_ne!(flagged.as_ptr(), owned.as_ptr());
    drop(flagged);
    drop(built);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrowed(&owned).group_values().len(), MISC_LAYOUT_VALUE_COUNT);
    assert!(borrowed(&owned).group_values().iter().all(|value| value.optional_data().is_none()));
    let shared = native_retained_group(
        group, &entries, &EMPTY_INPUT, GroupShares { parent: Some(borrowed(&owned)), ..defaults },
        build_misc_layout_group
    );
    drop(entries);
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    assert_eq!(count(&owned), 2);
    drop(owned);
    assert_eq!(count(&shared), 1);
    let copy = unsafe {
        HeldGroup::adopt(group, clone_group_payload(group, shared.as_ptr()).cast_const())
    };
    assert_ne!(copy.as_ptr(), shared.as_ptr());
    assert!(borrowed(&copy).equals(borrowed(&shared)));
    drop(shared);
    drop(shape_source);
    drop(shape_outside_value);
    drop(object_position_value);
    drop(outline_offset_value);
    let actual = borrowed(&copy).values::<MiscLayoutValues>();
    assert_eq!(actual.column_span, column_span::ALL);
    assert_eq!(actual.break_before, break_between::PAGE);
    assert_eq!(actual.break_after, break_between::AVOID);
    assert_eq!(actual.break_inside, break_inside::AVOID);
    assert_eq!(actual.column_rule_style, line_style::DASHED);
    assert_eq!(actual.box_decoration_break, box_decoration_break::CLONE);
    assert_eq!(actual.column_fill, column_fill::AUTO);
    assert_eq!(actual.computed_appearance, appearance::CHECKBOX);
    assert_eq!(actual.appearance, appearance::AUTO);
    assert!(!actual.native_appearance_disabled);
    assert_eq!(actual.user_agent_margin_sides, 0);
    assert_eq!(actual.outline_style, outline_style::DOTTED);
    assert_eq!(actual.object_fit, object_fit::COVER);
    assert_eq!(
        actual.column_height.to_px(CssPixels::from_integer(200)),
        CssPixels::from_integer(120)
    );
    assert_eq!(actual.outline_color.resolve(0xff00_0000), 0xff12_3456);
    assert_eq!(actual.outline_width, CssPixels::from_integer(5));
    assert_eq!(actual.column_rule_color, StyleColor::CURRENT_COLOR);
    assert_eq!(actual.column_rule_color.resolve(0xffab_cdef), 0xffab_cdef);
    assert_eq!(actual.column_rule_width, CssPixels::from_integer(2));
    assert_eq!(actual.outline_offset, CssPixels::from_integer(4));
    assert!(actual.outline_offset_style_value.data().is_some());
    assert!(matches!(
        actual.object_position_x.data(),
        Some(StyleValueData::Percentage { value: 25.0 })
    ));
    assert!(matches!(
        actual.object_position_y.data(),
        Some(StyleValueData::Percentage { value: 75.0 })
    ));
    assert_eq!(actual.shape_image_threshold, 0.25);
    assert!(actual.shape_margin.data() == Some(shape_margin_value.data()));
    assert_eq!(actual.content_visibility, content_visibility::AUTO);
    assert!(actual.overflow_clip_margin.top.has_visual_box);
    assert_eq!(actual.overflow_clip_margin.top.visual_box, background_box::CONTENT_BOX);
    assert_eq!(actual.overflow_clip_margin.top.offset, CssPixels::from_integer(8));
    assert!(!actual.overflow_clip_margin.left.has_visual_box);
    assert_eq!(actual.column_rules.rule_break, rule_break::INTERSECTION);
    assert_eq!(actual.row_rules.rule_break, rule_break::NONE);
    assert_eq!(actual.rule_overlap, rule_overlap::COLUMN_OVER_ROW);
    assert!(actual.column_rules.color.data() == Some(column_rule_color_value.data()));
    assert!(actual.column_rules.style.data() == Some(column_rule_style_value.data()));
    assert!(actual.column_rules.width.data() == Some(column_rule_width_value.data()));
    assert!(actual.row_rules.color.data() == Some(row_rule_color_value.data()));
    assert!(actual.row_rules.style.data() == Some(row_rule_style_value.data()));
    assert!(actual.row_rules.width.data() == Some(row_rule_width_value.data()));
    assert!(actual.column_rules.inset_cap_start.data().is_some());
    assert!(!StyleValueArc::is_unique(&shape_witness));
    assert!(actual.shape_outside.data() == Some(&shape_witness));
    drop(copy);
    assert!(
        StyleValueArc::is_unique(&shape_witness),
        "last misc-layout group release must retire shape-outside"
    );
    println!("r9 misc-layout group native trailing slots: {MISC_LAYOUT_VALUE_COUNT}");
    println!("r9 actual misc layout table builder: canonical values and origin facts ok");
}

const SVG_RESET_VALUE_COUNT: usize = count_group_slots(group_index::SVG_RESET);
const MISC_INTERACTION_VALUE_COUNT: usize = count_group_slots(group_index::MISC_INTERACTION);

// Native admission boundary: the upstream specialized payload does not
// represent these two properties. The full table can retain them when its
// consumers arrive; the current restricted renderer must not silently ignore them.
fn build_static_misc_interaction_group(
    source: &crate::css::table_group_builder::LonghandSource<'_>,
    input: &ColorResolutionInput,
    used_color_scheme: u8,
    shares: GroupShares<'_>,
) -> *const c_void {
    if source.value(property_id::VIEW_TRANSITION_CLASS).and_then(keyword_of) != Some(keyword::NONE)
        || source.value(property_id::TOUCH_ACTION)
            != super::style_compute::initial_value_handle(property_id::TOUCH_ACTION).optional_data()
    {
        return std::ptr::null();
    }
    build_misc_interaction_group(source, input, used_color_scheme, shares)
}

pub(crate) fn verify_svg_interaction_publication(
    svg: [(u16, RetainedStyleValueData); 14],
    interaction: [(u16, RetainedStyleValueData); 21],
    interaction_simple: [(u16, RetainedStyleValueData); 21],
    unsupported_touch: RetainedStyleValueData,
) {
    use libweb_css_parser::css::{
        color_resolution::EMPTY_INPUT,
        css_enums as enums,
        property_metadata::{property_is_inherited, property_style_group_index},
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: the owner keeps its registered typed payload alive.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::SVG_RESET;
    assert_eq!(SVG_RESET_VALUE_COUNT, 8);
    for (property, _) in &svg {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert_eq!(
            trailing_slot(g, *property),
            !SVG_RESET_HANDLE_OFFSETS
                .iter()
                .any(|(id, _, _)| id == property)
        );
    }
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, SVGResetValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, SVGResetValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    assert!(borrow(&initial).values::<SVGResetValues>().rx.is_auto);
    assert!(
        !borrow(&initial)
            .values::<SVGResetValues>()
            .has_alignment_baseline
    );
    let mut svg = svg;
    let witness = StyleValueArc::new(svg[2].1.data().clone());
    svg[2].1 = RetainedStyleValueData::from_arc(witness.clone());
    let built = lower_svg_reset_values(&FixtureLonghands(&svg), &EMPTY_INPUT);
    let owned = native_retained_group(
        g, &svg, &EMPTY_INPUT, defaults,
        |source, input, _, shares| build_svg_reset_group_payload(group_index::SVG_RESET, lower_svg_reset_values(source, input), shares),
    );
    assert!(borrow(&owned).values::<SVGResetValues>() == &built);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), SVG_RESET_VALUE_COUNT);
    assert!(!built.layout_inputs_equal(borrow(&initial).values::<SVGResetValues>()));
    drop(built);
    let shared = native_retained_group(
        g, &svg, &EMPTY_INPUT, GroupShares { parent: Some(borrow(&owned)), ..defaults },
        |source, input, _, shares| build_svg_reset_group_payload(group_index::SVG_RESET, lower_svg_reset_values(source, input), shares),
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    drop(shared);
    let actual = borrow(&copy).values::<SVGResetValues>();
    let base = std::ptr::from_ref(actual) as usize;
    for (idx, field) in [
        (0, &actual.cx),
        (1, &actual.cy),
        (2, &actual.d),
        (3, &actual.r),
        (6, &actual.x),
        (7, &actual.y),
    ] {
        let (_, group, offset) = SVG_RESET_HANDLE_OFFSETS
            .iter()
            .find(|(id, _, _)| *id == svg[idx].0)
            .unwrap();
        assert_eq!(*group, g);
        assert_eq!(std::ptr::from_ref(field) as usize - base, *offset);
    }
    let data = [
        actual.cx.data(),
        actual.cy.data(),
        actual.d.data(),
        actual.r.data(),
        actual.rx.value.data(),
        actual.ry.value.data(),
        actual.x.data(),
        actual.y.data(),
    ];
    for (idx, value) in data.into_iter().enumerate() {
        if idx == 5 {
            assert!(actual.ry.is_auto && value.is_none());
        } else {
            assert!(value == Some(svg[idx].1.data()));
        }
    }
    assert!(matches!(
        actual.cx.data(),
        Some(StyleValueData::Length { value: 12.0, .. })
    ));
    assert!(matches!(
        actual.cy.data(),
        Some(StyleValueData::Percentage { value: 25.0 })
    ));
    assert!(!actual.rx.is_auto);
    assert!(matches!(
        actual.rx.value.data(),
        Some(StyleValueData::Percentage { value: 15.0 })
    ));
    assert_eq!(actual.stop_color, StyleColor::CURRENT_COLOR);
    assert_eq!(actual.stop_color.resolve(0xffab_cdef), 0xffab_cdef);
    assert_eq!(actual.stop_opacity, 0.25);
    assert_eq!(actual.flood_color.resolve(0xff00_0000), 0xff12_3456);
    assert_eq!(actual.flood_opacity, 0.75);
    assert_eq!(
        actual.vector_effect,
        enums::vector_effect::NON_SCALING_STROKE
    );
    assert!(actual.has_alignment_baseline);
    assert_eq!(
        actual.alignment_baseline,
        enums::keyword_to_baseline_metric(keyword::MIDDLE).unwrap()
    );
    drop(svg);
    assert!(actual.d.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));

    let g = group_index::MISC_INTERACTION;
    assert_eq!(MISC_INTERACTION_VALUE_COUNT, 21);
    for (property, _) in &interaction {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    // The original descriptors use these two properties as fast-path constraints.
    // Until the full interaction consumers exist, r9 rejects noninitial
    // touch-action and named classes at its restricted static admission boundary.
    let admits = |values: &FixtureLonghands<'_>| {
        values
            .value(property_id::VIEW_TRANSITION_CLASS)
            .and_then(keyword_of)
            == Some(keyword::NONE)
            && values.value(property_id::TOUCH_ACTION)
                == super::style_compute::initial_value_handle(property_id::TOUCH_ACTION)
                    .optional_data()
    };
    assert!(admits(&FixtureLonghands(&interaction)));
    assert!(admits(&FixtureLonghands(&interaction_simple)));
    let mut rejected = interaction_simple.clone();
    rejected[20].1 = unsupported_touch;
    assert!(!admits(&FixtureLonghands(&rejected)));
    let initial = unsafe {
        HeldGroup::adopt(
            g,
            publish_group_payload(g, MiscInteractionValues::initial()),
        )
    };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, MiscInteractionValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let mut interaction = interaction;
    let name_idx = interaction
        .iter()
        .position(|(id, _)| *id == property_id::VIEW_TRANSITION_NAME)
        .unwrap();
    let witness = StyleValueArc::new(interaction[name_idx].1.data().clone());
    interaction[name_idx].1 = RetainedStyleValueData::from_arc(witness.clone());
    // Unlike the existing trusted-hint fixture, the real static table has
    // no animation overlay. The original generic builder sets needs_fill
    // on failed constraints, not rejection. Enforce the native admission
    // boundary explicitly so unsupported touch-action is not dropped.
    assert!(try_native_retained_group(g, &rejected, &EMPTY_INPUT, defaults, build_static_misc_interaction_group).is_none());
    drop(rejected);
    let mut static_expected = MiscInteractionValues::initial();
    fill_misc_interaction_fixture(&FixtureLonghands(&interaction), &[], &mut static_expected);
    let static_owned = native_retained_group(g, &interaction, &EMPTY_INPUT, defaults, build_static_misc_interaction_group);
    assert!(borrow(&static_owned).values::<MiscInteractionValues>() == &static_expected);
    drop(static_expected);
    let static_shared = native_retained_group(g, &interaction, &EMPTY_INPUT, GroupShares { parent: Some(borrow(&static_owned)), ..defaults }, build_static_misc_interaction_group);
    assert_eq!(static_shared.as_ptr(), static_owned.as_ptr());
    drop(static_owned);
    let static_copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, static_shared.as_ptr()).cast_const()) };
    assert!(borrow(&static_copy).equals(borrow(&static_shared)));
    drop(static_shared);
    let static_simple = native_retained_group(g, &interaction_simple, &EMPTY_INPUT, defaults, build_static_misc_interaction_group);
    assert_ne!(static_copy.as_ptr(), static_simple.as_ptr());
    assert!(borrow(&static_copy).values::<MiscInteractionValues>().implicit_will_change.as_slice().is_empty());
    assert!(borrow(&static_copy).values::<MiscInteractionValues>().view_transition_name.data() == Some(&witness));
    drop(static_copy);

    let mut built = MiscInteractionValues::initial();
    // Implicit hints are trusted test input from the animation boundary, not CSS declarations.
    let hints = [property_id::OPACITY, property_id::COLOR];
    fill_misc_interaction_fixture(&FixtureLonghands(&interaction), &hints, &mut built);
    let mut simple = MiscInteractionValues::initial();
    fill_misc_interaction_fixture(&FixtureLonghands(&interaction_simple), &[], &mut simple);
    assert_eq!(
        simple.scroll_snap_align_block,
        enums::scroll_snap_align::CENTER
    );
    assert_eq!(
        simple.scroll_snap_align_inline,
        enums::scroll_snap_align::CENTER
    );
    assert_eq!(simple.scroll_snap_axis, enums::scroll_snap_axis::X);
    assert_eq!(
        simple.scroll_snap_strictness,
        enums::scroll_snap_strictness::PROXIMITY
    );
    assert!(simple.implicit_will_change.as_slice().is_empty());
    assert!(borrow(&static_simple).values::<MiscInteractionValues>() == &simple);
    drop(static_simple);
    // The upstream layout comparison ignores only paint-only implicit hints.
    let mut paint_hint = built.clone();
    paint_hint.implicit_will_change =
        RetainedWillChangePropertyList::from_vec(vec![property_id::OPACITY]);
    assert!(built != paint_hint);
    assert!(built.layout_inputs_equal(&paint_hint));
    paint_hint.implicit_will_change =
        RetainedWillChangePropertyList::from_vec(vec![property_id::TRANSFORM]);
    assert!(!built.layout_inputs_equal(&paint_hint));
    drop(paint_hint);
    assert!(!built.layout_inputs_equal(&simple));
    drop(simple);
    let owned = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, built.clone(), defaults),
        )
    };
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(
        borrow(&owned).group_values().len(),
        MISC_INTERACTION_VALUE_COUNT
    );
    let shared = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                built,
                GroupShares {
                    parent: Some(borrow(&owned)),
                    default: borrow(&initial),
                },
            ),
        )
    };
    assert_eq!(owned.as_ptr(), shared.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(
        borrow(&copy)
            .values::<MiscInteractionValues>()
            .implicit_will_change
            .pointer,
        borrow(&shared)
            .values::<MiscInteractionValues>()
            .implicit_will_change
            .pointer
    );
    drop(shared);
    let actual = borrow(&copy).values::<MiscInteractionValues>();
    let margin = &actual.scroll_margin;
    let padding = &actual.scroll_padding;
    let values = [
        &margin.top,
        &margin.right,
        &margin.bottom,
        &margin.left,
        &padding.top,
        &padding.right,
        &padding.bottom,
        &padding.left,
    ];
    for (idx, value) in values.into_iter().enumerate() {
        if idx == 5 {
            assert!(value.is_auto && value.value.data().is_none());
        } else {
            assert!(!value.is_auto);
            assert!(value.value.data() == Some(interaction[idx].1.data()));
        }
    }
    assert_eq!(
        actual.scroll_snap_align_block,
        enums::scroll_snap_align::START
    );
    assert_eq!(
        actual.scroll_snap_align_inline,
        enums::scroll_snap_align::END
    );
    assert_eq!(actual.scroll_snap_axis, enums::scroll_snap_axis::Y);
    assert_eq!(
        actual.scroll_snap_strictness,
        enums::scroll_snap_strictness::MANDATORY
    );
    assert_eq!(actual.scroll_snap_stop, enums::scroll_snap_stop::ALWAYS);
    assert_eq!(actual.user_select, enums::user_select::NONE);
    assert_eq!(actual.scroll_behavior, enums::scroll_behavior::SMOOTH);
    assert_eq!(actual.scrollbar_width, enums::scrollbar_width::THIN);
    assert_eq!(
        actual.overscroll_behavior_x,
        enums::overscroll_behavior::CONTAIN
    );
    assert_eq!(
        actual.overscroll_behavior_y,
        enums::overscroll_behavior::NONE
    );
    let source = FixtureLonghands(&interaction);
    let gutter = source.value(property_id::SCROLLBAR_GUTTER).unwrap();
    assert!(
        matches!(gutter, StyleValueData::ScrollbarGutter { value } if *value == actual.scrollbar_gutter && *value != 0)
    );
    assert_eq!(actual.implicit_will_change.as_slice(), &hints);
    let will_change = source.value(property_id::WILL_CHANGE).unwrap();
    assert!(actual.will_change.data() == Some(will_change));
    drop(interaction);
    assert!(actual.view_transition_name.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!("r9 actual text/SVG reset and static interaction table builders: lowering, constraints and ownership ok");
    println!(
        "r9 SVG reset and interaction native trailing slots: svg={SVG_RESET_VALUE_COUNT} interaction={MISC_INTERACTION_VALUE_COUNT}"
    );
}

const INHERITED_SVG_VALUE_COUNT: usize = count_group_slots(group_index::INHERITED_SVG);
const INHERITED_TEXT_VALUE_COUNT: usize = count_group_slots(group_index::INHERITED_TEXT);

pub(crate) fn verify_inherited_svg_text_publication(
    svg: [(u16, RetainedStyleValueData); 21],
    svg_alt: [(u16, RetainedStyleValueData); 21],
    text: [(u16, RetainedStyleValueData); 27],
    text_alt: [(u16, RetainedStyleValueData); 27],
    unsupported_spacing: RetainedStyleValueData,
) {
    use libweb_css_parser::css::{
        color_resolution::EMPTY_INPUT,
        css_enums as enums,
        property_metadata::{property_is_inherited, property_style_group_index},
        style_compute::{FfiFontMetrics, FfiLengthResolutionContext},
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: the owner keeps its registered typed payload alive.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::INHERITED_SVG;
    assert_eq!(INHERITED_SVG_VALUE_COUNT, 18);
    for (property, _) in &svg {
        assert!(property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert_eq!(
            trailing_slot(g, *property),
            !INHERITED_SVG_HANDLE_OFFSETS
                .iter()
                .any(|(id, _, _)| id == property)
        );
    }
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, InheritedSVGValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, InheritedSVGValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let mut svg = svg;
    let witness = StyleValueArc::new(svg[2].1.data().clone());
    svg[2].1 = RetainedStyleValueData::from_arc(witness.clone());
    let mut built = InheritedSVGValues::initial();
    fill_inherited_svg_fixture(&FixtureLonghands(&svg), &EMPTY_INPUT, &mut built);
    let mut alt = InheritedSVGValues::initial();
    fill_inherited_svg_fixture(&FixtureLonghands(&svg_alt), &EMPTY_INPUT, &mut alt);
    assert_eq!(alt.fill.kind, SVG_PAINT_NONE);
    assert_eq!(
        alt.paint_order,
        [
            enums::paint_order::STROKE,
            enums::paint_order::FILL,
            enums::paint_order::MARKERS
        ]
    );
    assert_eq!(alt.paint_order_serialization_length, 1);
    assert!(alt.stroke_dasharray.as_slice().is_empty());
    assert!(!alt.has_dominant_baseline);
    assert!(!built.layout_inputs_equal(&alt));
    // Publish through the real GroupValuesWriter and upstream descriptor
    // builder; keep independent fixture field mapping as a parity oracle.
    let owned = native_retained_group(g, &svg, &EMPTY_INPUT, defaults, build_inherited_svg_group);
    assert!(borrow(&owned).values::<InheritedSVGValues>() == &built);
    let other = native_retained_group(
        g,
        &svg_alt,
        &EMPTY_INPUT,
        defaults,
        build_inherited_svg_group,
    );
    assert!(borrow(&other).values::<InheritedSVGValues>() == &alt);
    assert_ne!(other.as_ptr(), owned.as_ptr());
    drop(other);
    drop(built);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(
        borrow(&owned).group_values().len(),
        INHERITED_SVG_VALUE_COUNT
    );
    let shared = native_retained_group(
        g,
        &svg,
        &EMPTY_INPUT,
        GroupShares {
            parent: Some(borrow(&owned)),
            ..defaults
        },
        build_inherited_svg_group,
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(
        borrow(&copy)
            .values::<InheritedSVGValues>()
            .stroke_dasharray
            .pointer,
        borrow(&shared)
            .values::<InheritedSVGValues>()
            .stroke_dasharray
            .pointer
    );
    drop(shared);
    let actual = borrow(&copy).values::<InheritedSVGValues>();
    let base = std::ptr::from_ref(actual) as usize;
    for (idx, field) in [
        (2, &actual.marker_start),
        (3, &actual.marker_mid),
        (4, &actual.marker_end),
    ] {
        let (_, group, offset) = INHERITED_SVG_HANDLE_OFFSETS
            .iter()
            .find(|(id, _, _)| *id == svg[idx].0)
            .unwrap();
        assert_eq!(*group, g);
        assert_eq!(std::ptr::from_ref(field) as usize - base, *offset);
        assert!(field.data() == Some(svg[idx].1.data()));
    }
    assert_eq!(actual.fill.kind, SVG_PAINT_URL);
    assert!(
        actual.fill.has_color
            && actual.fill.color == StyleColor::CURRENT_COLOR
            && actual.fill.url.data().is_some()
    );
    assert_eq!(actual.stroke.kind, SVG_PAINT_COLOR);
    assert_eq!(actual.stroke.color.resolve(0), 0xff12_3456);
    assert_eq!(actual.fill_opacity, 0.25);
    assert_eq!(actual.stroke_opacity, 0.75);
    assert_eq!(actual.stroke_miterlimit, 5.0);
    assert_eq!(
        actual.paint_order,
        [
            enums::paint_order::MARKERS,
            enums::paint_order::STROKE,
            enums::paint_order::FILL
        ]
    );
    assert_eq!(actual.paint_order_serialization_length, 2);
    assert!(!actual.paint_order_is_normal);
    assert!(actual.has_dominant_baseline);
    let dashes = actual.stroke_dasharray.as_slice();
    assert_eq!(dashes.len(), 3);
    assert!(dashes[0].is_number && dashes[0].number == 2.0);
    assert!(matches!(
        dashes[1].value.data(),
        Some(StyleValueData::Length { value: 3.0, .. })
    ));
    assert!(matches!(
        dashes[2].value.data(),
        Some(StyleValueData::Percentage { value: 25.0 })
    ));
    assert!(matches!(
        actual.stroke_dashoffset.data(),
        Some(StyleValueData::Length { value: 4.0, .. })
    ));
    assert!(matches!(
        actual.stroke_width.data(),
        Some(StyleValueData::Percentage { value: 15.0 })
    ));
    drop(svg);
    drop(svg_alt);
    drop(alt);
    assert!(actual.marker_start.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));

    let g = group_index::INHERITED_TEXT;
    assert_eq!(INHERITED_TEXT_VALUE_COUNT, 22);
    for (property, _) in &text {
        assert!(property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert_eq!(
            trailing_slot(g, *property),
            !INHERITED_TEXT_HANDLE_OFFSETS
                .iter()
                .any(|(id, _, _)| id == property)
        );
    }
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, InheritedTextValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, InheritedTextValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    // Trusted font-size input only. No ascent/glyph metrics used by these properties.
    let metrics = FfiFontMetrics::new(20.0, [0.0; 3], 0.0);
    let length =
        FfiLengthResolutionContext::new((800.0, 600.0), (metrics, false), (metrics, true), true);
    let mut text = text;
    let text_witness = StyleValueArc::new(text[13].1.data().clone());
    text[13].1 = RetainedStyleValueData::from_arc(text_witness.clone());
    let color = to_color(text[1].1.data(), &EMPTY_INPUT).unwrap();
    let input = ColorResolutionInput {
        current_color: Some(color),
        current_color_value: Some(text[1].1.data()),
        length: Some(&length),
        ..EMPTY_INPUT
    };
    // This restricted fixture admits only spacing/underline units that
    // need no real font metrics beyond font size. Reject unresolved ch,
    // ex, etc. rather than inventing glyph data. The production builder
    // above is unchanged; this is the fixture caller's admitted profile.
    let admits = |values: &FixtureLonghands<'_>, input: &ColorResolutionInput| {
        input.length.is_some()
            && [
                property_id::WORD_SPACING,
                property_id::LETTER_SPACING,
                property_id::TEXT_UNDERLINE_OFFSET,
            ]
            .into_iter()
            .all(|p| match values.value(p) {
                Some(StyleValueData::Keyword { keyword: k }) => {
                    *k == keyword::NORMAL || *k == keyword::AUTO
                }
                Some(StyleValueData::Length { unit, .. }) => {
                    *unit == super::style_compute::px_length_unit()
                        || *unit == super::style_compute::em_length_unit()
                }
                Some(StyleValueData::Percentage { .. }) => true,
                _ => false,
            })
    };
    assert!(admits(&FixtureLonghands(&text), &input));
    assert!(admits(&FixtureLonghands(&text_alt), &input));
    assert!(!admits(&FixtureLonghands(&text), &EMPTY_INPUT));
    let mut rejected = text.clone();
    rejected[24].1 = unsupported_spacing;
    assert!(!admits(&FixtureLonghands(&rejected), &input));
    drop(rejected);
    let mut built = InheritedTextValues::initial();
    fill_inherited_text_fixture(&FixtureLonghands(&text), &input, &mut built);
    let mut alt = InheritedTextValues::initial();
    fill_inherited_text_fixture(&FixtureLonghands(&text_alt), &input, &mut alt);
    let px = CssPixels::from_integer;
    assert_eq!(alt.tab_size_length, px(6));
    assert!(!alt.tab_size_is_number);
    assert!(alt.text_underline_offset.is_auto);
    assert_eq!(alt.text_underline_offset.used_value, px(2));
    assert!(alt.text_shadow.as_slice().is_empty());
    assert_eq!(alt.word_spacing, px(0));
    assert_eq!(alt.letter_spacing, px(0));
    assert_eq!(alt.text_autospace, 0);
    assert!(!built.layout_inputs_equal(&alt));
    let mut paint_only = built.clone();
    paint_only.color = 0xff00_0000;
    assert!(built != paint_only && built.layout_inputs_equal(&paint_only));
    drop(paint_only);
    // Publish through the real GroupValuesWriter and upstream descriptor
    // builder; keep independent fixture field mapping as a parity oracle.
    let owned = native_retained_group(g, &text, &input, defaults, build_inherited_text_group);
    assert!(borrow(&owned).values::<InheritedTextValues>() == &built);
    let other = native_retained_group(g, &text_alt, &input, defaults, build_inherited_text_group);
    assert!(borrow(&other).values::<InheritedTextValues>() == &alt);
    assert_ne!(other.as_ptr(), owned.as_ptr());
    drop(other);
    drop(built);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(
        borrow(&owned).group_values().len(),
        INHERITED_TEXT_VALUE_COUNT
    );
    let shared = native_retained_group(
        g,
        &text,
        &input,
        GroupShares {
            parent: Some(borrow(&owned)),
            ..defaults
        },
        build_inherited_text_group,
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(
        borrow(&copy)
            .values::<InheritedTextValues>()
            .text_shadow
            .pointer,
        borrow(&shared)
            .values::<InheritedTextValues>()
            .text_shadow
            .pointer
    );
    drop(shared);
    let actual = borrow(&copy).values::<InheritedTextValues>();
    let base = std::ptr::from_ref(actual) as usize;
    for (idx, field) in [
        (13, &actual.text_emphasis_style),
        (14, &actual.text_emphasis_position),
        (22, &actual.block_ellipsis),
        (23, &actual.word_spacing_style_value),
        (24, &actual.letter_spacing_style_value),
    ] {
        let (_, group, offset) = INHERITED_TEXT_HANDLE_OFFSETS
            .iter()
            .find(|(id, _, _)| *id == text[idx].0)
            .unwrap();
        assert_eq!(*group, g);
        assert_eq!(std::ptr::from_ref(field) as usize - base, *offset);
        assert!(field.data() == Some(text[idx].1.data()));
    }
    assert_eq!(actual.color, 0xffab_cdef);
    assert_eq!(actual.webkit_text_fill_color, actual.color);
    assert!(actual.webkit_text_fill_color_is_current_color);
    assert_eq!(actual.webkit_text_stroke_width, 2.0);
    assert_eq!(
        actual.webkit_text_stroke_color.resolve(actual.color),
        0xff12_3456
    );
    assert_eq!(
        actual.text_emphasis_color.resolve(actual.color),
        0xff45_6789
    );
    let shadows = actual.text_shadow.as_slice();
    assert_eq!(shadows.len(), 2);
    assert_eq!(shadows[0].offset_x, px(1).raw_value());
    assert_eq!(shadows[0].offset_y, px(2).raw_value());
    assert_eq!(shadows[0].blur_radius, px(3).raw_value());
    assert_eq!(shadows[0].color, StyleColor::CURRENT_COLOR);
    assert_eq!(shadows[1].offset_x, px(-2).raw_value());
    assert_eq!(shadows[1].color.resolve(actual.color), 0xff34_5678);
    assert_eq!(actual.word_spacing, px(2));
    assert_eq!(actual.letter_spacing, px(4));
    assert_eq!(actual.text_underline_offset.used_value, px(2));
    assert!(!actual.text_underline_offset.is_auto);
    assert!(actual.text_indent.each_line && actual.text_indent.hanging);
    assert!(matches!(
        actual.text_indent.length_percentage.data(),
        Some(StyleValueData::Percentage { value: 12.0 })
    ));
    assert!(actual.tab_size_is_number);
    assert_eq!(actual.tab_size_number, 4.0);
    assert_eq!(
        actual.text_transform,
        enums::keyword_to_text_transform(keyword::UPPERCASE).unwrap()
    );
    assert_eq!(
        actual.line_break,
        enums::keyword_to_line_break(keyword::STRICT).unwrap()
    );
    assert_eq!(
        actual.overflow_wrap,
        enums::keyword_to_overflow_wrap(keyword::ANYWHERE).unwrap()
    );
    assert_eq!(
        actual.text_box_edge.over,
        enums::keyword_to_text_box_edge_over(keyword::CAP).unwrap()
    );
    assert_eq!(
        actual.text_box_edge.under,
        enums::keyword_to_text_box_edge_under(keyword::ALPHABETIC).unwrap()
    );
    assert_ne!(actual.text_underline_position.horizontal, 0);
    assert_ne!(actual.text_underline_position.vertical, 0);
    assert_eq!(actual.orphans, 3);
    assert_eq!(actual.widows, 4);
    assert_eq!(
        actual.text_autospace,
        super::computed_value_types::text_autospace::IDEOGRAPH_ALPHA
            | super::computed_value_types::text_autospace::PUNCTUATION
    );
    drop(text);
    drop(text_alt);
    drop(alt);
    assert!(actual.text_emphasis_style.data() == Some(&text_witness));
    assert!(!StyleValueArc::is_unique(&text_witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&text_witness));
    println!("r9 actual descriptor inherited SVG and text: canonical values and ownership ok");
    println!(
        "r9 inherited SVG and text native trailing slots: svg={INHERITED_SVG_VALUE_COUNT} text={INHERITED_TEXT_VALUE_COUNT}"
    );
}

const EFFECTS_VALUE_COUNT: usize = count_group_slots(group_index::EFFECTS);
const ANIMATION_VALUE_COUNT: usize = count_group_slots(group_index::ANIMATION);

pub(crate) fn verify_effects_animation_publication(
    effects: [(u16, RetainedStyleValueData); 7],
    effects_alt: [(u16, RetainedStyleValueData); 7],
    unsupported_filter: RetainedStyleValueData,
    animation: [(u16, RetainedStyleValueData); 23],
    animation_zero: [(u16, RetainedStyleValueData); 23],
    animation_multi_zero: [(u16, RetainedStyleValueData); 23],
) {
    use libweb_css_parser::css::{
        color_resolution::EMPTY_INPUT,
        css_enums as enums,
        property_metadata::{property_is_inherited, property_style_group_index},
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: the owner keeps its registered typed payload alive.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::EFFECTS;
    assert_eq!(EFFECTS_VALUE_COUNT, 0);
    for (property, _) in &effects {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(!trailing_slot(g, *property));
    }
    // The original lowering expects already computed absolute filter lengths.
    // This narrow fixture rejects an unresolved blur before that boundary.
    let admits = |filter: &StyleValueData| match filter {
        StyleValueData::Keyword { keyword: k } => *k == keyword::NONE,
        StyleValueData::ValueList { values, .. } => {
            values.as_slice().iter().all(|item| match item.data() {
                StyleValueData::Filter { kind: 0, value, .. } => {
                    length_px_unrounded(value.data(), None).is_some()
                }
                StyleValueData::Filter { .. } | StyleValueData::Url { .. } => true,
                _ => false,
            })
        }
        _ => false,
    };
    assert!(admits(effects[1].1.data()));
    assert!(admits(effects_alt[1].1.data()));
    assert!(!admits(unsupported_filter.data()));
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, EffectsValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, EffectsValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let mut effects = effects;
    let witness = StyleValueArc::new(effects[1].1.data().clone());
    effects[1].1 = RetainedStyleValueData::from_arc(witness.clone());
    let input = ColorResolutionInput {
        current_color: Some(Rgba {
            r: 0xab,
            g: 0xcd,
            b: 0xef,
            a: 255,
        }),
        ..EMPTY_INPUT
    };
    let mut built = EffectsValues::initial();
    fill_effects_fixture(&FixtureLonghands(&effects), &input, &mut built);
    let mut alt = EffectsValues::initial();
    fill_effects_fixture(&FixtureLonghands(&effects_alt), &input, &mut alt);
    let owned = verify_native_descriptor_effects(&effects, &effects_alt, &input, &built, &alt);
    assert!(
        alt.filter.operations.as_slice().is_empty()
            && alt.backdrop_filter.operations.as_slice().is_empty()
    );
    assert!(alt.box_shadows.as_slice().is_empty() && !alt.clip_is_rect);
    assert!(alt.clip_edges.iter().all(|edge| edge.is_auto));
    assert!(!built.layout_inputs_equal(&alt));
    let mut paint = built.clone();
    paint.opacity = alt.opacity;
    paint.opacity_style_value = alt.opacity_style_value.clone();
    assert!(built != paint && built.layout_inputs_equal(&paint));
    drop(paint);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), EFFECTS_VALUE_COUNT);
    let shared = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(
                g,
                built,
                GroupShares {
                    parent: Some(borrow(&owned)),
                    default: borrow(&initial),
                },
            ),
        )
    };
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    let current = borrow(&copy).values::<EffectsValues>();
    let previous = borrow(&shared).values::<EffectsValues>();
    assert_ne!(
        current.filter.operations.pointer,
        previous.filter.operations.pointer
    );
    assert_ne!(
        current.backdrop_filter.operations.pointer,
        previous.backdrop_filter.operations.pointer
    );
    assert_ne!(current.box_shadows.pointer, previous.box_shadows.pointer);
    drop(shared);
    let actual = borrow(&copy).values::<EffectsValues>();
    let base = std::ptr::from_ref(actual) as usize;
    for (idx, field) in [
        &actual.opacity_style_value,
        &actual.filter_style_value,
        &actual.backdrop_filter_style_value,
        &actual.mix_blend_mode_style_value,
        &actual.isolation_style_value,
        &actual.box_shadow_style_value,
        &actual.clip_style_value,
    ]
    .into_iter()
    .enumerate()
    {
        let (_, group, offset) = EFFECTS_HANDLE_OFFSETS
            .iter()
            .find(|(id, _, _)| *id == effects[idx].0)
            .unwrap();
        assert_eq!(*group, g);
        assert_eq!(std::ptr::from_ref(field) as usize - base, *offset);
        assert!(field.data() == Some(effects[idx].1.data()));
    }
    let px = CssPixels::from_integer;
    assert_eq!(actual.opacity, 0.4);
    assert_eq!(
        actual.mix_blend_mode,
        enums::keyword_to_mix_blend_mode(keyword::MULTIPLY).unwrap()
    );
    assert_eq!(
        actual.isolation,
        enums::keyword_to_isolation(keyword::ISOLATE).unwrap()
    );
    let ops = actual.filter.operations.as_slice();
    assert_eq!(ops.len(), 5);
    assert_eq!(ops[0].kind, 0);
    assert_eq!(ops[0].amount, 3.0);
    assert_eq!(ops[1].kind, 1);
    assert_eq!(ops[1].shadow_offset_x, px(1).raw_value());
    assert_eq!(ops[1].shadow_offset_y, px(-2).raw_value());
    assert_eq!(ops[1].shadow_radius, px(4).raw_value());
    assert_eq!(ops[1].shadow_color, 0xffab_cdef);
    assert_eq!(ops[2].kind, 2);
    assert_eq!(ops[2].amount, 90.0);
    assert_eq!(ops[3].kind, 3);
    assert_eq!(ops[3].amount, 1.25);
    assert_eq!(ops[4].kind, 4);
    assert!(ops[4].url_value.data().is_some());
    let backdrop = actual.backdrop_filter.operations.as_slice();
    assert_eq!(backdrop.len(), 1);
    assert_eq!(backdrop[0].kind, 3);
    assert_eq!(backdrop[0].amount, 0.5);
    let shadows = actual.box_shadows.as_slice();
    assert_eq!(shadows.len(), 2);
    assert!(shadows[0].is_inner());
    assert_eq!(shadows[0].offset_x, px(2).raw_value());
    assert_eq!(shadows[0].offset_y, px(3).raw_value());
    assert_eq!(shadows[0].blur_radius, px(4).raw_value());
    assert_eq!(shadows[0].spread_distance, px(5).raw_value());
    assert_eq!(shadows[0].color.resolve(0), 0xff12_3456);
    assert!(!shadows[1].is_inner());
    assert_eq!(shadows[1].color, StyleColor::CURRENT_COLOR);
    assert!(actual.clip_is_rect);
    assert_eq!(actual.clip_edges[0].value, 1.0);
    assert!(actual.clip_edges[1].is_auto);
    assert_eq!(actual.clip_edges[2].value, 5.0);
    assert_eq!(actual.clip_edges[3].value, 0.0);
    drop(effects);
    assert!(actual.filter.filter_list.data() == Some(&witness));
    assert!(actual.filter_style_value.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));

    let g = group_index::ANIMATION;
    assert_eq!(ANIMATION_VALUE_COUNT, 23);
    for (property, _) in &animation {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, AnimationValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, AnimationValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    assert!(
        borrow(&initial)
            .values::<AnimationValues>()
            .transition_delay_and_duration_are_single_zero
    );
    let mut animation = animation;
    let witness = StyleValueArc::new(animation[0].1.data().clone());
    animation[0].1 = RetainedStyleValueData::from_arc(witness.clone());
    let mut built = AnimationValues::initial();
    fill_animation_fixture(&FixtureLonghands(&animation), &mut built);
    let mut zero = AnimationValues::initial();
    fill_animation_fixture(&FixtureLonghands(&animation_zero), &mut zero);
    let mut multi = AnimationValues::initial();
    fill_animation_fixture(&FixtureLonghands(&animation_multi_zero), &mut multi);
    assert!(!built.transition_delay_and_duration_are_single_zero);
    assert!(zero.transition_delay_and_duration_are_single_zero);
    assert!(!multi.transition_delay_and_duration_are_single_zero);
    assert!(!built.layout_inputs_equal(&zero));
    assert!(!zero.layout_inputs_equal(&multi));
    let owned = native_retained_group(g, &animation, &EMPTY_INPUT, defaults, build_animation_group);
    assert!(borrow(&owned).values::<AnimationValues>() == &built);
    let zero_owned = native_retained_group(
        g,
        &animation_zero,
        &EMPTY_INPUT,
        defaults,
        build_animation_group,
    );
    let multi_owned = native_retained_group(
        g,
        &animation_multi_zero,
        &EMPTY_INPUT,
        defaults,
        build_animation_group,
    );
    assert!(borrow(&zero_owned).values::<AnimationValues>() == &zero);
    assert!(borrow(&multi_owned).values::<AnimationValues>() == &multi);
    assert_ne!(zero_owned.as_ptr(), multi_owned.as_ptr());
    drop(zero_owned);
    drop(multi_owned);
    drop(built);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), ANIMATION_VALUE_COUNT);
    let shared = native_retained_group(
        g,
        &animation,
        &EMPTY_INPUT,
        GroupShares { parent: Some(borrow(&owned)), ..defaults },
        build_animation_group,
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    drop(shared);
    let actual = borrow(&copy).values::<AnimationValues>();
    let fields = [
        &actual.animation_name,
        &actual.animation_composition,
        &actual.animation_delay,
        &actual.animation_direction,
        &actual.animation_duration,
        &actual.animation_fill_mode,
        &actual.animation_iteration_count,
        &actual.animation_play_state,
        &actual.animation_timeline,
        &actual.animation_range_start,
        &actual.animation_range_end,
        &actual.animation_timing_function,
        &actual.scroll_timeline_name,
        &actual.scroll_timeline_axis,
        &actual.timeline_scope,
        &actual.view_timeline_name,
        &actual.view_timeline_axis,
        &actual.view_timeline_inset,
        &actual.transition_property,
        &actual.transition_duration,
        &actual.transition_timing_function,
        &actual.transition_delay,
        &actual.transition_behavior,
    ];
    for (field, (_, supplied)) in fields.into_iter().zip(&animation) {
        assert!(field.data() == Some(supplied.data()));
    }
    assert!(
        matches!(actual.animation_name.data(),Some(StyleValueData::ValueList{values,..}) if values.as_slice().len()==2)
    );
    assert!(
        matches!(actual.transition_duration.data(),Some(StyleValueData::ValueList{values,..}) if values.as_slice().len()==2)
    );
    drop(animation);
    drop(animation_zero);
    drop(animation_multi_zero);
    drop(zero);
    drop(multi);
    assert!(actual.animation_name.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!(
        "r9 actual descriptor list, anchor and animation groups: canonical values and ownership ok"
    );
    println!(
        "r9 effects and animation native trailing slots: effects={EFFECTS_VALUE_COUNT} animation={ANIMATION_VALUE_COUNT}"
    );
}

const TRANSFORM_VALUE_COUNT: usize = count_group_slots(group_index::TRANSFORM);

pub(crate) fn verify_transform_publication(
    values: [(u16, RetainedStyleValueData); 15],
    alt: [(u16, RetainedStyleValueData); 15],
    unsupported: RetainedStyleValueData,
) {
    use libweb_css_parser::css::{
        css_enums as enums,
        property_metadata::{property_is_inherited, property_style_group_index},
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: The owner keeps its registered typed payload live.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::TRANSFORM;
    assert_eq!(TRANSFORM_VALUE_COUNT, 15);
    for (property, _) in &values {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    // Use the exact upstream context-independent resolution predicate.
    // Direct percentage translations are admitted but retained, not baked.
    let admits_function = |data: &StyleValueData| {
        let StyleValueData::Transformation(transformation) = data else {
            return false;
        };
        let TransformationPayload {
            transform_function,
            values,
            matrix_values,
            ..
        } = &**transformation;
        let values = if matrix_values.as_slice().is_empty() {
            values.as_slice()
        } else {
            matrix_values.as_slice()
        };
        let parameters =
            super::serialize::TRANSFORM_FUNCTION_PARAMETER_TYPES[*transform_function as usize];
        values.iter().enumerate().all(|(index, value)| {
            let param = parameters[index];
            let data = value.data();
            (param == TRANSFORM_PARAMETER_LENGTH_PERCENTAGE
                && matches!(data, StyleValueData::Percentage { .. }))
                || resolves_without_a_box(param, data)
        })
    };
    let admits = |data: &StyleValueData| match data {
        StyleValueData::Keyword { keyword: k } => *k == keyword::NONE,
        StyleValueData::ValueList { values, .. } => values
            .as_slice()
            .iter()
            .all(|value| admits_function(value.data())),
        StyleValueData::Transformation(..) => admits_function(data),
        _ => false,
    };
    for idx in [0, 5, 6, 7] {
        assert!(admits(values[idx].1.data()));
        assert!(admits(alt[idx].1.data()));
    }
    assert!(!admits(unsupported.data()));
    let initial =
        unsafe { HeldGroup::adopt(g, publish_group_payload(g, TransformValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    let same = unsafe {
        HeldGroup::adopt(
            g,
            share_or_publish_group_payload(g, TransformValues::initial(), defaults),
        )
    };
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let mut values = values;
    let witness = StyleValueArc::new(values[0].1.data().clone());
    values[0].1 = RetainedStyleValueData::from_arc(witness.clone());
    let mut built = TransformValues::initial();
    fill_transform_fixture(&FixtureLonghands(&values), &mut built);
    let mut none = TransformValues::initial();
    fill_transform_fixture(&FixtureLonghands(&alt), &mut none);
    assert!(none.resolved_transforms.as_slice().is_empty());
    assert!(none.transformations.data().is_none());
    assert!(
        none.rotate.data().is_none()
            && none.translate.data().is_none()
            && none.scale.data().is_none()
    );
    assert!(!none.has_perspective && !none.has_offset_path);
    assert!(!built.layout_inputs_equal(&none));
    let input = &libweb_css_parser::css::color_resolution::EMPTY_INPUT;
    let owned = native_retained_group(g, &values, input, defaults, build_transform_group);
    assert!(borrow(&owned).values::<TransformValues>() == &built);
    let alternate = native_retained_group(g, &alt, input, defaults, build_transform_group);
    assert!(borrow(&alternate).values::<TransformValues>() == &none);
    assert_ne!(owned.as_ptr(), alternate.as_ptr());
    drop(alternate);
    drop(built);
    drop(none);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), TRANSFORM_VALUE_COUNT);
    let shared = native_retained_group(
        g, &values, input, GroupShares { parent: Some(borrow(&owned)), ..defaults }, build_transform_group,
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    assert_ne!(
        borrow(&copy)
            .values::<TransformValues>()
            .resolved_transforms
            .pointer,
        borrow(&shared)
            .values::<TransformValues>()
            .resolved_transforms
            .pointer
    );
    drop(shared);
    let actual = borrow(&copy).values::<TransformValues>();
    let transforms = actual.resolved_transforms.as_slice();
    assert_eq!(transforms.len(), 10);
    // Individual translate/rotate/scale precede the transform list.
    assert!(transforms[0].is_translate);
    assert!(matches!(
        transforms[0].x_percentage.data(),
        Some(StyleValueData::Percentage { value: 10.0 })
    ));
    assert_eq!(transforms[0].y_px, 5.0);
    assert_eq!(transforms[0].z_px, 2.0);
    assert!(transforms[0].y_percentage.data().is_none());
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.0001, "matrix value {a} != {b}");
    assert!(!transforms[1].is_translate);
    near(transforms[1].matrix[0], 0.0);
    near(transforms[1].matrix[1], -1.0);
    near(transforms[1].matrix[4], 1.0);
    near(transforms[1].matrix[5], 0.0);
    assert_eq!(transforms[2].matrix[0], 2.0);
    assert_eq!(transforms[2].matrix[5], 3.0);
    assert!(transforms[3].is_translate);
    assert!(matches!(
        transforms[3].x_percentage.data(),
        Some(StyleValueData::Percentage { value: 20.0 })
    ));
    assert!(!transforms[4].is_translate);
    assert_eq!(transforms[4].matrix[3], 4.0);
    assert_eq!(transforms[4].matrix[7], 5.0);
    assert_eq!(transforms[4].matrix[11], 6.0);
    assert_eq!(
        transforms[5].matrix,
        [
            1.0, 3.0, 0.0, 5.0, 2.0, 4.0, 0.0, 6.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0
        ]
    );
    near(transforms[6].matrix[1], -1.0);
    near(transforms[7].matrix[1], 1.0);
    // Perspective's CSS rendering clamp uses 1px for depths below 1px.
    assert_eq!(transforms[8].matrix[14], -1.0);
    assert_eq!(transforms[9].matrix[0], 2.0);
    assert_eq!(transforms[9].matrix[5], 2.0);
    assert_eq!(
        actual.transform_box,
        enums::keyword_to_transform_box(keyword::CONTENT_BOX).unwrap()
    );
    assert_eq!(
        actual.transform_style,
        enums::keyword_to_transform_style(keyword::PRESERVE_3D).unwrap()
    );
    assert_eq!(
        actual.backface_visibility,
        enums::keyword_to_backface_visibility(keyword::HIDDEN).unwrap()
    );
    assert!(matches!(
        actual.transform_origin_x.data(),
        Some(StyleValueData::Percentage { value: 25.0 })
    ));
    assert!(matches!(
        actual.transform_origin_y.data(),
        Some(StyleValueData::Percentage { value: 75.0 })
    ));
    assert!(matches!(
        actual.transform_origin_z.data(),
        Some(StyleValueData::Length { value: 4.0, .. })
    ));
    assert!(actual.has_perspective);
    assert_eq!(
        actual.perspective_px,
        CssPixels::from_integer(200).raw_value()
    );
    assert!(matches!(
        actual.perspective_origin_x.data(),
        Some(StyleValueData::Percentage { value: 20.0 })
    ));
    assert!(matches!(
        actual.perspective_origin_y.data(),
        Some(StyleValueData::Percentage { value: 80.0 })
    ));
    assert!(actual.has_offset_path);
    for (idx, field) in [
        (0, &actual.transformations),
        (5, &actual.translate),
        (6, &actual.rotate),
        (7, &actual.scale),
        (10, &actual.offset_path),
        (11, &actual.offset_distance),
        (12, &actual.offset_position),
        (13, &actual.offset_anchor),
        (14, &actual.offset_rotate),
    ] {
        assert!(field.data() == Some(values[idx].1.data()));
    }
    drop(values);
    assert!(actual.transformations.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!("r9 transform group native trailing slots: {TRANSFORM_VALUE_COUNT}");
}

const GRID_VALUE_COUNT: usize = count_group_slots(group_index::GRID);

pub(crate) fn verify_grid_publication(
    grid: [(u16, RetainedStyleValueData); 10],
    subgrid: [(u16, RetainedStyleValueData); 10],
    fit_only: RetainedStyleValueData,
) {
    use libweb_css_parser::css::property_metadata::{
        property_is_inherited, property_style_group_index,
    };
    fn borrow(owned: &HeldGroup) -> GroupPayloadRef<'_> {
        // SAFETY: The owner keeps its registered typed payload live.
        unsafe { GroupPayloadRef::new(owned.group, owned.as_ptr()).unwrap() }
    }
    let g = group_index::GRID;
    assert_eq!(GRID_VALUE_COUNT, 10);
    for (property, _) in &grid {
        assert!(!property_is_inherited(*property));
        assert_eq!(property_style_group_index(*property), Some(g as u8));
        assert!(trailing_slot(g, *property));
    }
    let initial = unsafe { HeldGroup::adopt(g, publish_group_payload(g, GridValues::initial())) };
    let defaults = GroupShares {
        parent: None,
        default: borrow(&initial),
    };
    // Same pinned, fit-tolerance-corrected arena builder, now reading the
    // actual computed table through its declared group mask.
    fn build(entries: &[(u16, RetainedStyleValueData)], shares: GroupShares<'_>) -> HeldGroup {
        native_retained_group(
            group_index::GRID, entries, &libweb_css_parser::css::color_resolution::EMPTY_INPUT, shares,
            |source, _, _, shares| build_grid_group(source, shares),
        )
    }
    let initial_values = std::array::from_fn::<_, 10, _>(|idx| {
        let property = grid[idx].0;
        (
            property,
            super::style_compute::initial_value_handle(property).clone(),
        )
    });
    // #394: a noninitial fit-tolerance must not share the default even
    // when every other grid property is initial.
    let mut fit = initial_values.clone();
    fit[9].1 = fit_only;
    let fit_group = build(&fit, defaults);
    let fit_ptr = fit_group.as_ptr();
    assert!(!fit_ptr.is_null());
    assert_ne!(
        fit_ptr,
        initial.as_ptr(),
        "fit-tolerance-only retains its authored value"
    );
    assert!(
        borrow(&fit_group)
            .values::<GridValues>()
            .fit_tolerance_style_value
            .data()
            == Some(fit[9].1.data())
    );
    assert!(
        borrow(&fit_group)
            .values::<GridValues>()
            .fit_tolerance_style_value
            .data()
            .and_then(keyword_of)
            == Some(keyword::INFINITE)
    );
    drop(fit_group);
    let same = build(&initial_values, defaults);
    assert_eq!(same.as_ptr(), initial.as_ptr());
    drop(same);
    let mut grid = grid;
    let witness = StyleValueArc::new(grid[0].1.data().clone());
    grid[0].1 = RetainedStyleValueData::from_arc(witness.clone());
    let owned = build(&grid, defaults);
    // Compare the real table-backed lowering against the fixture reader.
    let fixture = unsafe { HeldGroup::adopt(g, build_grid_group(&FixtureLonghands(&grid), defaults)) };
    assert!(borrow(&owned).equals(borrow(&fixture)));
    drop(fixture);
    assert_ne!(owned.as_ptr(), initial.as_ptr());
    assert_eq!(borrow(&owned).group_values().len(), GRID_VALUE_COUNT);
    let shared = build(
        &grid,
        GroupShares {
            parent: Some(borrow(&owned)),
            default: borrow(&initial),
        },
    );
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    let copy = unsafe { HeldGroup::adopt(g, clone_group_payload(g, shared.as_ptr()).cast_const()) };
    assert!(borrow(&copy).equals(borrow(&shared)));
    let actual = borrow(&copy).values::<GridValues>();
    let previous = borrow(&shared).values::<GridValues>();
    assert_ne!(actual.entries.pointer, previous.entries.pointer);
    assert_ne!(actual.name_indices.pointer, previous.name_indices.pointer);
    assert_ne!(actual.areas.pointer, previous.areas.pointer);
    assert_ne!(actual.names.raws().as_ptr(), previous.names.raws().as_ptr());
    drop(shared);
    let actual = borrow(&copy).values::<GridValues>();
    let name =
        |index: u32| String::from_utf16_lossy(&actual.names.as_slice()[index as usize].to_utf16());
    let raws = actual.names.raws();
    for (idx, raw) in raws.iter().enumerate() {
        assert!(!raws[..idx].contains(raw));
    }
    fn chain(grid: &GridValues, list: ComputedGridTrackList) -> Vec<&ComputedGridTrackEntry> {
        let mut result = Vec::new();
        let mut index = list.first_entry;
        while index != GRID_NO_INDEX {
            assert!(
                result.len() < grid.entries.as_slice().len(),
                "grid track sibling cycle"
            );
            let entry = &grid.entries.as_slice()[index as usize];
            result.push(entry);
            index = entry.next_sibling;
        }
        result
    }
    let columns = chain(actual, actual.template_columns);
    let sizes: Vec<_> = columns
        .iter()
        .copied()
        .filter(|entry| entry.kind != ComputedGridTrackEntryKind::LineNames as u8)
        .collect();
    assert_eq!(sizes.len(), 3);
    assert_eq!(sizes[0].kind, ComputedGridTrackEntryKind::TrackSize as u8);
    assert!(!sizes[0].size.is_flex);
    assert!(matches!(
        sizes[0].size.size.value.data(),
        Some(StyleValueData::Length { value: 10.0, .. })
    ));
    assert_eq!(sizes[1].kind, ComputedGridTrackEntryKind::MinMax as u8);
    assert!(matches!(
        sizes[1].min_size.size.value.data(),
        Some(StyleValueData::Length { value: 20.0, .. })
    ));
    assert!(sizes[1].max_size.is_flex);
    assert_eq!(sizes[1].max_size.flex_factor, 1.0);
    assert_eq!(sizes[2].kind, ComputedGridTrackEntryKind::Repeat as u8);
    assert_eq!(sizes[2].repeat_type, 2);
    assert_eq!(sizes[2].repeat_count, 2);
    let repeated = chain(actual, sizes[2].repeat_list);
    assert!(repeated.iter().any(
        |entry| entry.kind == ComputedGridTrackEntryKind::TrackSize as u8
            && entry.size.is_flex
            && entry.size.flex_factor == 2.0
    ));
    let line_names = |entry: &ComputedGridTrackEntry| {
        actual.name_indices.as_slice()
            [entry.name_index_start..entry.name_index_start + entry.name_index_count]
            .iter()
            .map(|i| name(*i))
            .collect::<Vec<_>>()
    };
    assert!(repeated.iter().any(
        |entry| entry.kind == ComputedGridTrackEntryKind::LineNames as u8
            && line_names(entry) == ["r"]
    ));
    let a_indices: Vec<_> = columns
        .iter()
        .filter(|entry| entry.kind == ComputedGridTrackEntryKind::LineNames as u8)
        .flat_map(|entry| {
            actual.name_indices.as_slice()
                [entry.name_index_start..entry.name_index_start + entry.name_index_count]
                .iter()
                .copied()
        })
        .filter(|idx| name(*idx) == "a")
        .collect();
    assert_eq!(a_indices.len(), 2);
    assert_eq!(a_indices[0], a_indices[1]);
    let rows = chain(actual, actual.template_rows);
    let auto = rows
        .iter()
        .find(|entry| entry.kind == ComputedGridTrackEntryKind::Repeat as u8)
        .unwrap();
    assert_eq!(auto.repeat_type, 1);
    assert_eq!(auto.repeat_count, 0);
    let auto_cols = chain(actual, actual.auto_columns);
    let minmax = auto_cols
        .iter()
        .find(|entry| entry.kind == ComputedGridTrackEntryKind::MinMax as u8)
        .unwrap();
    assert_eq!(minmax.max_size.flex_factor, 2.0);
    assert!(chain(actual, actual.auto_rows).iter().any(|entry| matches!(
        entry.size.size.value.data(),
        Some(StyleValueData::Length { value: 12.0, .. })
    )));
    let area = actual
        .areas
        .as_slice()
        .iter()
        .find(|area| name(area.name_index) == "header")
        .unwrap();
    assert_eq!(
        [
            area.row_start,
            area.row_end,
            area.column_start,
            area.column_end
        ],
        [0, 1, 0, 2]
    );
    assert_eq!(name(area.implicit_start_name_index), "header-start");
    assert_eq!(name(area.implicit_end_name_index), "header-end");
    assert_eq!(actual.areas.as_slice().len(), 3);
    assert_eq!(
        actual.column_start.kind,
        ComputedGridPlacementKind::Line as u8
    );
    assert!(actual.column_start.has_line_number && actual.column_start.has_name);
    assert_eq!(actual.column_start.line_number, 2);
    assert_eq!(name(actual.column_start.name_index), "a");
    assert_eq!(
        actual.column_end.kind,
        ComputedGridPlacementKind::Span as u8
    );
    assert_eq!(actual.column_end.line_number, 2);
    assert_eq!(name(actual.column_end.name_index), "b");
    assert_eq!(name(actual.row_start.name_index), "header");
    assert_eq!(actual.row_start.name_index, area.name_index);
    assert_eq!(actual.row_end.line_number, -1);
    let fields = [
        &actual.grid_template_columns_style_value,
        &actual.grid_template_rows_style_value,
        &actual.grid_auto_columns_style_value,
        &actual.grid_auto_rows_style_value,
        &actual.grid_template_areas_style_value,
        &actual.grid_column_start_style_value,
        &actual.grid_column_end_style_value,
        &actual.grid_row_start_style_value,
        &actual.grid_row_end_style_value,
        &actual.fit_tolerance_style_value,
    ];
    for (field, (_, supplied)) in fields.into_iter().zip(&grid) {
        assert!(field.data() == Some(supplied.data()));
    }
    let sub = build(&subgrid, defaults);
    let sub = borrow(&sub).values::<GridValues>();
    assert!(sub.template_columns.is_subgrid && sub.template_columns.preserves_line_name_sets);
    assert!(!actual.layout_inputs_equal(sub));
    // Original placement-copy helper re-interns names into a differently
    // ordered arena, rather than copying naked indices.
    let mut remapped = sub.clone();
    copy_grid_placements(actual, &mut remapped);
    let remapped_name = |index: u32| {
        String::from_utf16_lossy(&remapped.names.as_slice()[index as usize].to_utf16())
    };
    assert_eq!(remapped_name(remapped.column_start.name_index), "a");
    assert_eq!(remapped_name(remapped.column_end.name_index), "b");
    assert_eq!(remapped_name(remapped.row_start.name_index), "header");
    drop(remapped);
    drop(grid);
    assert!(actual.grid_template_columns_style_value.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(copy);
    assert!(StyleValueArc::is_unique(&witness));
    println!("r9 grid group native trailing slots: {GRID_VALUE_COUNT}");
    println!("r9 actual transform and grid table builders: native lowering, sharing and ownership ok");
}

// No renderer may use the unbound default font as a real font. This is the
// original seed allocation before the font computer has published a cascade.
pub(crate) fn verify_complete_default_group_allocation() {
    let count = |group: &HeldGroup| {
        refcount_of(group.as_ptr(), payload_align(group.group)).load(Ordering::Acquire)
    };
    for group in 0..group_index::COUNT {
        // SAFETY: The allocator and original default constructor use the same
        // canonical group layout, and the new allocation owns one reference.
        let original = unsafe {
            let payload = allocate_payload(group, 1);
            default_construct(group, payload);
            HeldGroup::adopt(group, payload.cast_const())
        };
        // SAFETY: original owns a live payload of exactly this group.
        let view = unsafe { GroupPayloadRef::new(group, original.as_ptr()) }.unwrap();
        assert_eq!(view.group_values().len(), usize::from(GroupValueLayout::get().counts[group]));
        assert!(view.group_values().iter().all(|value| value.optional_data().is_none()));
        assert_eq!(count(&original), 1);
        // SAFETY: The original is alive and is a payload of this group.
        let copy = unsafe { HeldGroup::adopt(group, clone_group_payload(group, original.as_ptr()).cast_const()) };
        // SAFETY: copy owns the freshly cloned payload until it is dropped.
        let copied_view = unsafe { GroupPayloadRef::new(group, copy.as_ptr()) }.unwrap();
        assert_ne!(copy.as_ptr(), original.as_ptr());
        assert!(view.equals(copied_view));
        let shared = view.held();
        assert_eq!(count(&original), 2);
        drop(original);
        assert_eq!(count(&shared), 1);
        if group == group_index::FONT {
            let font = copied_view.values::<FontValues>();
            assert_eq!(font.font_size_for_lengths(), 16.0);
            assert!(font.first_available_font().is_none());
            assert!(font.frozen_font_list.is_null());
            assert_eq!(font.line_height_used(), crate::css::css_pixels::CssPixels::from_raw(0));
        }
        drop(copy);
        drop(shared);
    }
    println!("r9 actual complete native default group allocation: all 22 payloads clone and release");
}

pub(crate) fn verify_native_group_value_facts() {
    use libweb_css_parser::css::{css_enums::keyword, property_metadata::property_id as p};
    let current = RetainedStyleValueData::shared_keyword(keyword::CURRENTCOLOR);
    let initial = GroupValueFacts::empty();
    assert_eq!(initial.effective_zoom(), 1.0);
    assert_eq!(initial.effective_color_scheme(), -1);
    assert!(initial.inheritance_dependent_values().next().is_none());
    let values = [
        InheritanceDependentValue {
            property: p::BORDER_TOP_COLOR,
            value: current.clone(),
            read_by_groups: true,
        },
        InheritanceDependentValue {
            property: p::BACKGROUND_COLOR,
            value: current.clone(),
            read_by_groups: false,
        },
    ];
    let held = GroupValueFacts {
        inheritance_dependent_values: Some(std::sync::Arc::from(values.clone())),
        read_in_place_bits: read_in_place_bit(p::BORDER_TOP_COLOR),
        current_color_groups: 1 << group_index::BORDER,
        ..initial
    };
    let copy = held.clone();
    assert!(held.has_identical_inheritance_sources(&copy));
    assert!(held.publication_equals(&copy));
    assert_eq!(held.difference(&copy), None);
    assert_eq!(held.current_color_groups(), 1 << group_index::BORDER);
    assert_eq!(held.value_read_in_place(p::BORDER_TOP_COLOR).unwrap().pointer(), current.pointer());
    assert!(held.value_read_in_place(p::BACKGROUND_COLOR).is_none());
    let read = held
        .values_read_in_place(
            GroupValueLayout::get().reads_of(group_index::BORDER),
            GroupValueLayout::get().read_groups_of(group_index::BORDER),
        )
        .map(|(property, _)| property)
        .collect::<Vec<_>>();
    assert_eq!(read, vec![p::BORDER_TOP_COLOR]);
    assert!(
        held.values_read_in_place(
            GroupValueLayout::get().reads_of(group_index::BACKGROUND),
            GroupValueLayout::get().read_groups_of(group_index::BACKGROUND),
        )
        .next()
        .is_none()
    );
    let reversed = GroupValueFacts {
        inheritance_dependent_values: Some(std::sync::Arc::from([
            values[1].clone(),
            values[0].clone(),
        ])),
        ..held
    };
    assert!(held.publication_equals(&reversed));
    assert!(!held.has_identical_inheritance_sources(&reversed));
    let changed = GroupValueFacts { effective_zoom: 1.25, ..held.clone() };
    assert!(!held.publication_equals(&changed));
    assert!(held.difference(&changed).is_some());
    println!(
        "r9 actual group value facts: retained currentcolor sources, exact dependency reads and equality ok"
    );
}

// The actual shared StyleGroups sets are independent of a rendered page.
// Verify ownership, real custom/rare facts, and copy-on-write boundaries.
pub(crate) fn verify_native_shared_style_sets() {
    let defaults = DefaultGroups::default();
    let base = defaults.groups();
    assert_eq!(size_of::<StyleGroups>(), 56);
    let all = (1 << group_index::COUNT) - 1;
    let clone = base.clone();
    assert_eq!(base.shared_group_mask(&clone), all);
    assert!(base.shares_inherited_groups_with(&clone));
    assert!(base.shares_reset_groups_with(&clone));
    let pointers = base.pointers();
    // SAFETY: every original pointer is kept live by defaults.
    let fresh =
        unsafe { StyleGroups::retained_sharing(&pointers, StyleBits::INITIAL, &[Some(base)]) };
    assert!(fresh.shares_inherited_groups_with(base));
    assert!(fresh.shares_reset_groups_with(base));
    assert!(fresh.holds_the_same_groups_as(base));

    let store = crate::css::custom_properties::native_style_custom_store();
    let with_custom = clone.with_custom_properties(Some(&store));
    assert!(!with_custom.shares_inherited_groups_with(base));
    assert!(with_custom.shares_reset_groups_with(base));
    assert!(std::sync::Arc::ptr_eq(with_custom.custom_properties().unwrap(), &store));
    assert!(base.custom_properties().is_none());

    let (facts, declarations) = crate::css::style::pipeline::records::native_style_rare_fixture();
    let with_facts =
        with_custom.clone().with_rare_facts(facts.clone(), Some(declarations.clone()), &[]);
    assert!(std::sync::Arc::ptr_eq(with_facts.rare_facts().unwrap(), &facts));
    assert!(std::sync::Arc::ptr_eq(with_facts.custom_declarations().unwrap(), &declarations));
    assert!(!with_facts.shares_reset_groups_with(&with_custom));
    assert!(with_facts.shares_inherited_groups_with(&with_custom));
    let shared =
        with_custom.with_rare_facts(facts, Some(declarations), &[Some(with_facts.rare_set())]);
    assert!(shared.shares_reset_groups_with(&with_facts));
    assert!(shared.shares_inherited_groups_with(&with_facts));
    assert!(base.rare_facts().is_none());
    assert_eq!(shared.shared_group_mask(base), all);

    // A write to one group in the inherited set must not mutate either shared
    // sibling, and may hold the other group payloads without cloning them.
    let mut changed = shared.clone();
    let group = group_index::INHERITED_LIST_TABLE;
    // SAFETY: this is the canonical list/table payload at that index.
    unsafe {
        changed.write_group::<InheritedListTableValues>(group, |payload| {
            payload.border_spacing_horizontal = 17;
        });
    };
    assert_eq!(
        changed
            .group(StyleGroupIndex::new(group))
            .values::<InheritedListTableValues>()
            .border_spacing_horizontal,
        17
    );
    assert_ne!(
        base.group(StyleGroupIndex::new(group))
            .values::<InheritedListTableValues>()
            .border_spacing_horizontal,
        17
    );
    assert_eq!(changed.shared_group_mask(base), all & !(1 << group));
    assert!(changed.shares_reset_groups_with(&shared));
    assert!(!changed.shares_inherited_groups_with(&shared));
    assert!(shared.holds_equal_payloads_as(&with_facts));
    drop(changed);
    let weak = std::sync::Arc::downgrade(&store);
    drop(store);
    assert!(weak.upgrade().is_some());
    drop(shared);
    drop(with_facts);
    assert!(weak.upgrade().is_none());
    println!(
        "r9 actual StyleGroups: shared sets, rare facts, custom environment and copy-on-write ok"
    );
}

// Admit the absolute scalar subset of the real style-compute rules before
// the table writer. Layout-dependent lengths and computed rule lists require
// the full element context and are deliberately outside this fixture.
fn normalize_native_scalar(
    property: u16,
    value: &RetainedStyleValueData,
    dpr: f64,
) -> RetainedStyleValueData {
    use libweb_css_parser::css::{
        property_metadata::property_id as p, style_compute::px_length_unit,
    };
    match property {
        p::BORDER_TOP_WIDTH
        | p::BORDER_RIGHT_WIDTH
        | p::BORDER_BOTTOM_WIDTH
        | p::BORDER_LEFT_WIDTH
        | p::OUTLINE_WIDTH
        | p::COLUMN_RULE_WIDTH
        | p::ROW_RULE_WIDTH => {
            assert!(
                matches!(
                    value.data(),
                    StyleValueData::Keyword {
                        keyword: keyword::THIN | keyword::MEDIUM | keyword::THICK
                    }
                ) || matches!(value.data(), StyleValueData::Length { unit, value } if value.is_finite() && *value >= 0.0
                    && matches!(length_unit_kinds().get(usize::from(*unit)), Some(LengthUnitKind::Px | LengthUnitKind::Absolute { .. })))
            );
            RetainedStyleValueData::from_owned(StyleValueData::Length {
                value: compute_border_or_outline_width(value.data(), dpr, 1.0, None),
                unit: px_length_unit(),
            })
        }
        p::CORNER_TOP_LEFT_SHAPE
        | p::CORNER_TOP_RIGHT_SHAPE
        | p::CORNER_BOTTOM_LEFT_SHAPE
        | p::CORNER_BOTTOM_RIGHT_SHAPE => match compute_corner_shape_parameter(value.data()) {
            Some(value) => RetainedStyleValueData::from_owned(StyleValueData::Superellipse {
                parameter: RetainedStyleValueData::from_owned(StyleValueData::Number { value }),
            }),
            None => value.clone(),
        },
        _ => value.clone(),
    }
}

// Preserve the unbound non-font fixture: no renderer may use it.
pub(crate) fn verify_native_nonfont_assembly(entries: Vec<(u16, RetainedStyleValueData)>) {
    // SAFETY: no borrowed font resources are supplied.
    let _ = unsafe { assemble_native_fixture(&entries, None) };
    println!(
        "r9 actual unified nonfont style assembly: original dispatch, table readback and sharing ok"
    );
}

// One canonical table, optionally binding the real same-process font.
// SAFETY: when supplied, the two borrowed font pointers must identify live
// local objects owned by the caller until the builder retains the list.
unsafe fn assemble_native_fixture(
    entries: &[(u16, RetainedStyleValueData)],
    font: Option<&FfiFontGroupBuildInputs>,
) -> StyleGroups {
    // SAFETY: forwards the same local font lifetime contract.
    unsafe { assemble_native_style(entries, font, None, true) }
}

// Restricted style materialization for an actual parsed element. With a
// parent, the original writer seeds inherited groups from that parent and
// reset groups from the initial style; input entries are computed winners.
unsafe fn assemble_native_style(
    entries: &[(u16, RetainedStyleValueData)],
    font: Option<&FfiFontGroupBuildInputs>,
    parent: Option<&StyleGroups>,
    fixture_assertions: bool,
) -> StyleGroups {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use crate::css::table_group_builder::{LonghandSource, assembly_color_inputs_from_source};
    use libweb_css_parser::css::{
        color_resolution::PREFERRED_COLOR_SCHEME_LIGHT,
        css_pixels::CssPixels,
        display::FfiDisplay,
        property_metadata::{
            FIRST_LONGHAND_PROPERTY_ID, LAST_LONGHAND_PROPERTY_ID, property_id as p,
            property_is_inherited,
        },
        style_compute::{FfiFontMetrics, FfiLengthResolutionContext},
    };
    let defaults = DefaultGroups::default();
    with_default_seed(&defaults, |seed| {
        let facts = GroupValueFacts::empty();
        let inherited = parent
            .map(|style| GroupSeed::new(style, &facts))
            .unwrap_or(seed);
        let mut writer = GroupValuesWriter::seeded_for_child(
            inherited,
            seed,
            std::iter::empty(),
            LonghandTableFlags::empty(),
            0,
        );
        for property in FIRST_LONGHAND_PROPERTY_ID..=LAST_LONGHAND_PROPERTY_ID {
            if !GroupValueLayout::get().holds_value(LonghandID::new(property)) {
                continue;
            }
            if let Some((_, value)) = entries.iter().find(|(id, _)| *id == property) {
                writer.set(property, normalize_native_scalar(property, value, 1.0));
            } else if parent.is_none() || !property_is_inherited(property) {
                let initial = super::style_compute::initial_value_handle(property);
                if initial.optional_data().is_some() {
                    writer.set(property, normalize_native_scalar(property, initial, 1.0));
                }
            }
        }
        let display_before = if fixture_assertions {
            FfiDisplay::inline().encoded()
        } else {
            let StyleValueData::Display { raw } = writer.value(p::DISPLAY).data() else {
                panic!("expected computed display");
            };
            *raw
        };
        writer.set_display_before_box_type_transformation(display_before);
        writer.set_effective_color_scheme(i16::from(PREFERRED_COLOR_SCHEME_LIGHT));
        let (values, ..) = writer.finish(&[inherited, seed]);
        let source = LonghandSource::Values {
            values: &values,
            reads: None,
        };
        let mut length = FfiLengthResolutionContext::default();
        if let Some(font) = font {
            length.font_metrics = FfiFontMetrics::new(
                font.font_size,
                [
                    font.font_x_height,
                    font.font_cap_height,
                    font.font_zero_advance,
                ],
                CssPixels::from_raw(font.line_height_used_raw).to_double(),
            )
            .with_ideographic_advance(
                font.font_has_ideographic_advance
                    .then_some(font.font_ideographic_advance),
            );
        }
        let (scheme, color) = assembly_color_inputs_from_source(&source, &length);
        if fixture_assertions {
            assert_eq!(color, 0xff123456);
            for (property, expected) in [
                (p::BORDER_TOP_WIDTH, 1.0),
                (p::BORDER_RIGHT_WIDTH, 5.0),
                (p::BORDER_BOTTOM_WIDTH, 3.0),
                (p::BORDER_LEFT_WIDTH, 3.0),
                (p::OUTLINE_WIDTH, 1.0),
                (p::COLUMN_RULE_WIDTH, 5.0),
                (p::ROW_RULE_WIDTH, 3.0),
            ] {
                assert!(
                    matches!(values.value(property).data(), StyleValueData::Length { value, unit }
                if *value == expected && *unit == super::style_compute::px_length_unit())
                );
            }
            for (property, expected) in [
                (p::CORNER_TOP_LEFT_SHAPE, 2.0),
                (p::CORNER_TOP_RIGHT_SHAPE, 1.0),
                (p::CORNER_BOTTOM_LEFT_SHAPE, -1.0),
                (p::CORNER_BOTTOM_RIGHT_SHAPE, f64::NEG_INFINITY),
            ] {
                let StyleValueData::Superellipse { parameter } = values.value(property).data()
                else {
                    panic!("corner shape was not normalized");
                };
                assert!(
                    matches!(parameter.data(), StyleValueData::Number { value } if *value == expected)
                );
            }
            // At two device pixels per CSS pixel, .25px snaps to .5px;
            // the same specified width computes to 1px at DPR 1.
            let input = entries
                .iter()
                .find(|(property, _)| *property == p::BORDER_TOP_WIDTH)
                .unwrap();
            assert!(
                matches!(normalize_native_scalar(input.0, &input.1, 2.0).data(), StyleValueData::Length { value, .. } if *value == 0.5)
            );
            println!(
                "r9 actual scalar style computation: snapped widths and normalized corners ok"
            );
        }
        let held: Vec<_> = (0..group_index::COUNT)
            .map(|group| {
                if group == group_index::FONT && font.is_none() {
                    return defaults.groups().group(StyleGroupIndex::new(group)).held();
                }
                let shares = GroupShares {
                    parent: parent.map(|style| style.group(StyleGroupIndex::new(group))),
                    default: defaults.groups().group(StyleGroupIndex::new(group)),
                };
                let build = |source: &LonghandSource<'_>| {
                    if group == group_index::FONT {
                        // SAFETY: the caller keeps the real local font and list
                        // live; shares borrows the matching live default.
                        unsafe { build_font_group(source, font.unwrap(), shares) }
                    } else {
                        rebuild_group_from_source(
                            source,
                            group,
                            shares,
                            color,
                            scheme,
                            Some(&length),
                        )
                        .unwrap_or_else(|| panic!("canonical native group {group} declined"))
                    }
                };
                let pointer = build(&source);
                assert!(!pointer.is_null());
                // SAFETY: original dispatcher returned one live group reference.
                let held = unsafe { HeldGroup::adopt(group, pointer) };
                // Rebuild the same values through the upstream group's actual
                // read mask, just as the full style engine verifies its keys.
                let masked = LonghandSource::Values {
                    values: &values,
                    reads: Some(GroupValueLayout::get().reads_of(group)),
                };
                let rebuilt = build(&masked);
                assert!(!rebuilt.is_null());
                // SAFETY: both group references are live and match their registered group.
                let rebuilt = unsafe { HeldGroup::adopt(group, rebuilt) };
                assert!(
                    unsafe { style_group_payloads_equal(group, held.as_ptr(), rebuilt.as_ptr()) },
                    "group {group} masked rebuild differs"
                );
                held
            })
            .collect();
        let mut payloads = std::array::from_fn(|group| held[group].as_ptr());
        // Transfer one retained reference per group, plus its real canonical trailing values.
        for held in held {
            let _ = held.into_retained();
        }
        // SAFETY: each payload owns exactly one reference and the seeds remain live.
        let holding = if font.is_none() {
            1 << group_index::FONT
        } else {
            0
        };
        unsafe { values.put_into(&mut payloads, holding) };
        // SAFETY: all pointers retain one live group, transferred into the style.
        let assembled = unsafe { StyleGroups::adopt(payloads, values.style_bits()) }
            .with_current_color(color);
        let payload = assembled
            .group(StyleGroupIndex::new(group_index::FONT))
            .values::<FontValues>();
        if let Some(font) = font {
            assert_eq!(
                payload.first_available_font().unwrap().as_raw(),
                font.first_available_font
            );
            assert_eq!(payload.frozen_font_list.as_raw(), font.font_cascade_list);
            assert_eq!(payload.font_size_for_lengths(), font.font_size);
            assert_eq!(
                payload.line_height_used().raw_value(),
                font.line_height_used_raw
            );
            let measured = payload.first_available_font_metrics();
            assert_eq!(measured.zero_advance, font.font_zero_advance);
            assert_eq!(measured.x_height, font.font_x_height);
        } else {
            assert!(payload.first_available_font().is_none());
        }
        if fixture_assertions {
            assert_eq!(
                assembled
                    .group(StyleGroupIndex::new(group_index::BOX))
                    .values::<BoxValues>()
                    .column_width
                    .to_px(CssPixels::from_integer(100)),
                CssPixels::from_integer(42)
            );
            assert_eq!(
                assembled
                    .group(StyleGroupIndex::new(group_index::SIZING))
                    .values::<SizingValues>()
                    .width
                    .to_px(CssPixels::from_integer(100)),
                CssPixels::from_integer(80)
            );
            assert_eq!(
                assembled
                    .group(StyleGroupIndex::new(group_index::BACKGROUND))
                    .values::<BackgroundValues>()
                    .background_color
                    .resolve(color),
                0xffabcdef
            );
            assert_eq!(
                assembled
                    .group(StyleGroupIndex::new(group_index::BORDER))
                    .values::<BorderValues>()
                    .border_top
                    .color
                    .resolve(color),
                color
            );
        }
        assert!(assembled.value(p::COLOR).data() == values.value(p::COLOR).data());
        for property in FIRST_LONGHAND_PROPERTY_ID..=LAST_LONGHAND_PROPERTY_ID {
            let layout = GroupValueLayout::get();
            let id = LonghandID::new(property);
            if !layout.holds_value(id)
                || (font.is_none() && usize::from(layout.place(id).group) == group_index::FONT)
            {
                continue;
            }
            let expected = values.value(property);
            assert!(
                expected.optional_data().is_some(),
                "uncomputed assembled longhand {property}"
            );
            assert!(
                assembled.value(property) == expected,
                "assembled longhand {property} readback"
            );
        }
        let clone = assembled.clone();
        assert!(assembled.holds_the_same_groups_as(&clone));
        drop(assembled);
        assert!(clone.value(p::WIDTH).data() == values.value(p::WIDTH).data());
        clone
    })
}

// Preorder extracted from the real DOM; parent indices always name an
// earlier element. Text nodes remain in the DOM rather than acquiring
// their own artificial computed style.
pub(crate) struct NativeDocumentElement {
    pub node: usize,
    pub parent: Option<usize>,
    pub winners: Vec<(u16, RetainedStyleValueData)>,
    pub text: Vec<(usize, Vec<u16>)>,
}

fn verify_native_document_styles(
    document: &[NativeDocumentElement],
    inputs: &FfiFontGroupBuildInputs,
    alternate: Option<&FfiFontGroupBuildInputs>,
    scene: crate::replay_probe::DocumentScene,
) {
    use crate::layout::inherited_values::{ParentValue, resolve_computed_value};
    use libweb_css_parser::css::{
        css_enums::keyword, css_pixels::CssPixels, property_metadata::property_id as p,
    };
    let mut styles: Vec<StyleGroups> = Vec::new();
    let mut expected_lists = Vec::new();
    for entry in document {
        let parent = entry.parent.map(|index| &styles[index]);
        let mut computed = Vec::new();
        for (property, value) in &entry.winners {
            let value = if matches!(
                *property,
                p::COLOR | p::WIDTH | p::MARGIN_LEFT | p::VISIBILITY
            ) {
                resolve_computed_value(
                    *property,
                    Some(value.clone()),
                    parent.map_or(ParentValue::Root, |style| {
                        ParentValue::Computed(style.value(*property))
                    }),
                )
                .expect("admitted document property")
            } else {
                value.clone()
            };
            computed.push((*property, value));
        }
        let line_height = computed
            .iter()
            .find(|(id, _)| *id == p::LINE_HEIGHT)
            .map(|(_, value)| value.clone())
            .or_else(|| parent.map(|style| style.value(p::LINE_HEIGHT).clone()))
            .expect("document line height");
        let StyleValueData::Length { value, unit } = line_height.data() else {
            panic!("restricted absolute line height");
        };
        assert_eq!(*unit, super::style_compute::px_length_unit());
        let size = computed
            .iter()
            .find(|(id, _)| *id == p::FONT_SIZE)
            .map(|(_, value)| value.clone())
            .or_else(|| parent.map(|style| style.value(p::FONT_SIZE).clone()))
            .expect("document font size");
        let StyleValueData::Length { value: size, unit } = size.data() else {
            panic!("restricted absolute font size");
        };
        assert_eq!(*unit, super::style_compute::px_length_unit());
        let chosen = if *size == inputs.font_size {
            inputs
        } else {
            alternate
                .filter(|other| other.font_size == *size)
                .expect("admitted second native font size")
        };
        expected_lists.push(chosen.font_cascade_list);
        let local_inputs = FfiFontGroupBuildInputs {
            line_height_used_raw: CssPixels::nearest_value_for(*value).raw_value(),
            ..*chosen
        };
        // SAFETY: the caller owns the font/lists for this entire subtree.
        let style = unsafe { assemble_native_style(&computed, Some(&local_inputs), parent, false) };
        styles.push(style);
    }
    assert_eq!(styles.len(), 4);
    assert_eq!(
        document.iter().map(|item| item.parent).collect::<Vec<_>>(),
        [None, Some(0), Some(1), Some(0)]
    );
    assert!(document.windows(2).all(|pair| pair[0].node != pair[1].node));
    assert_eq!(
        styles
            .iter()
            .map(StyleGroups::current_color)
            .collect::<Vec<_>>(),
        [0xff123456, 0xff123456, 0xff123456, 0xffaabbcc]
    );
    let width = |index: usize| {
        styles[index]
            .group(StyleGroupIndex::new(group_index::SIZING))
            .values::<SizingValues>()
            .width
            .to_px(CssPixels::from_integer(100))
    };
    assert_eq!(width(0), CssPixels::from_integer(80));
    assert_eq!(width(1), CssPixels::from_integer(60));
    assert_eq!(width(2), CssPixels::from_integer(60));
    assert!(
        matches!(styles[3].value(p::WIDTH).data(), StyleValueData::Keyword { keyword: word } if *word == keyword::AUTO)
    );
    let box_group = StyleGroupIndex::new(group_index::BOX);
    assert!(styles.iter().all(|style| {
        let box_values = style.group(box_group).values::<BoxValues>();
        box_values.display.is_block_outside()
            && box_values
                .display_before_box_type_transformation
                .is_block_outside()
    }));
    let font_group = StyleGroupIndex::new(group_index::FONT);
    if let Some(alternate) = alternate {
        assert_ne!(inputs.font_cascade_list, alternate.font_cascade_list);
        assert_eq!(
            expected_lists,
            [
                inputs.font_cascade_list,
                alternate.font_cascade_list,
                alternate.font_cascade_list,
                inputs.font_cascade_list
            ]
        );
    }
    assert!(styles.iter().zip(&expected_lists).all(|(style, expected)| {
        style
            .group(font_group)
            .values::<FontValues>()
            .frozen_font_list
            .as_raw()
            == *expected
    }));
    // Parent values remain intact after assembling descendants. A retained
    // child owns its inherited values even after dropping all other styles.
    verify_native_document_flow(document, &styles, scene);
    let leaf = styles[2].clone();
    drop(styles);
    assert_eq!(leaf.current_color(), 0xff123456);
    assert_eq!(
        leaf.group(font_group)
            .values::<FontValues>()
            .frozen_font_list
            .as_raw(),
        expected_lists[2]
    );
    println!(
        "r9 actual document style tree: preorder, inherited winners, reset and retained font ok"
    );
}

// Recursively place a bounded, horizontal normal-flow DOM tree. This
// adapter uses actual retained style cells and native shaping/line records;
// it admits no mixed inline/block children, floats, positioned boxes,
// parent/child margin collapse, or text outside the collapsed ASCII profile.
fn layout_native_document(
    index: usize,
    document: &[NativeDocumentElement],
    styles: &[StyleGroups],
    origin: libweb_css_parser::css::css_pixels::FfiCssPixelPoint,
    basis: libweb_css_parser::css::css_pixels::CssPixels,
    boxes: &mut Vec<crate::replay_probe::DocumentBox>,
) -> libweb_css_parser::css::css_pixels::CssPixels {
    layout_document_box(index, document, styles, origin, (basis, None), boxes, None)
}

fn layout_document_box(
    index: usize,
    document: &[NativeDocumentElement],
    styles: &[StyleGroups],
    origin: libweb_css_parser::css::css_pixels::FfiCssPixelPoint,
    basis: (
        libweb_css_parser::css::css_pixels::CssPixels,
        Option<libweb_css_parser::css::css_pixels::CssPixels>,
    ),
    boxes: &mut Vec<crate::replay_probe::DocumentBox>,
    mut parent_flow: Option<(
        &mut crate::layout::collapsed_margins::BlockMarginState,
        bool,
    )>,
) -> libweb_css_parser::css::css_pixels::CssPixels {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::collapsed_margins::BlockMarginState;
    use crate::layout::used_values::{BoxMetricCells, native_cells_before_sizing};
    use crate::replay_probe::DocumentBox;
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint};
    let (inline_basis, block_basis) = basis;
    let px = CssPixels::nearest_value_for;
    let style = &styles[index];
    let view = ComputedValuesView::of(style);
    use libweb_css_parser::css::{computed_values::StyleBitField as Field, css_enums::keyword};
    for (field, value) in [
        (Field::WritingMode, keyword::HORIZONTAL_TB),
        (Field::Direction, keyword::LTR),
        (Field::Position, keyword::STATIC),
        (Field::Float, keyword::NONE),
        (Field::Clear, keyword::NONE),
        (Field::Visibility, keyword::VISIBLE),
    ] {
        assert_eq!(style.style_bits().get(field), field.code_of(value).unwrap());
    }
    // Restricted square solid borders with one opaque color. Use the
    // actual computed side facts and used widths; no diagonal joins or
    // patterned/translucent borders are admitted yet.
    use libweb_css_parser::css::css_enums::line_style;
    let border = style
        .group(StyleGroupIndex::new(group_index::BORDER))
        .values::<BorderValues>();
    let mut border_widths = [0; 4];
    let mut border_color = None;
    for (index, (side, width)) in [
        (&border.border_top, view.border_top_width()),
        (&border.border_right, view.border_right_width()),
        (&border.border_bottom, view.border_bottom_width()),
        (&border.border_left, view.border_left_width()),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(width >= px(0.0) && width == px(f64::from(width.to_int())));
        border_widths[index] = width.to_int();
        if width != px(0.0) {
            assert_eq!(side.line_style, line_style::SOLID);
            let color = side.color.resolve(view.current_color());
            assert_eq!(color >> 24, 255, "opaque solid square border");
            if let Some(previous) = border_color {
                assert_eq!(color, previous, "uniform painted border color");
            }
            border_color = Some(color);
        }
    }
    // The pinned used-values branch clamps definite preferred sizes.
    // Refuse auto/intrinsic sizing with nontrivial limits and unresolved
    // percentage limits rather than silently treating them as absent.
    for (preferred, minimum, maximum, basis) in [
        (
            view.width(),
            view.min_width(),
            view.max_width(),
            Some(inline_basis),
        ),
        (
            view.height(),
            view.min_height(),
            view.max_height(),
            block_basis,
        ),
    ] {
        if minimum.is_auto() && maximum.is_none() {
            continue;
        }
        assert!(preferred.is_length_percentage());
        assert!(!preferred.contains_percentage() || basis.is_some());
        assert!(minimum.is_auto() || minimum.is_length_percentage());
        assert!(maximum.is_none() || maximum.is_length_percentage());
        assert!(!minimum.contains_percentage() || basis.is_some());
        assert!(!maximum.contains_percentage() || basis.is_some());
    }
    use libweb_css_parser::css::css_enums::box_sizing;
    assert!(matches!(
        view.box_sizing(),
        box_sizing::CONTENT_BOX | box_sizing::BORDER_BOX
    ));
    let mut cells = native_cells_before_sizing(view, Some(inline_basis), block_basis);
    cells.resolve_box_model(&view, inline_basis);
    // Horizontal margins do not collapse. For vertical nonzero margins
    // on descendants, admit only definite nonempty leaf boxes, inside
    // a parent with block-start and block-end border/padding barriers.
    // No parent/child or through-empty-box collapsing in this profile.
    assert!(cells.margin_left() >= px(0.0) && cells.margin_right() >= px(0.0));
    if view.margin_left().is_auto() || view.margin_right().is_auto() {
        let display = style
            .group(StyleGroupIndex::new(group_index::BOX))
            .values::<BoxValues>()
            .display;
        assert!(display.is_block_outside() && display.is_flow_inside());
        crate::layout::block_inline::resolve_native_auto_inline_margins(
            &mut cells,
            view,
            inline_basis,
        );
    }
    let before = if let Some((state, edges)) = parent_flow.as_mut() {
        assert!(!state.has_open_top_margin_group());
        state.add_margin_of_box(cells.margin_top(), false);
        let before = state.pending_margin_for_next_box();
        if before != px(0.0) || cells.margin_top() != px(0.0) || cells.margin_bottom() != px(0.0) {
            assert!(
                *edges,
                "nonzero sibling margins require enclosing border/padding barriers"
            );
            assert!(cells.has_definite_block_size && cells.content_block_size() > px(0.0));
            assert!(document.iter().all(|entry| entry.parent != Some(index)));
        }
        before
    } else {
        assert!(cells.margin_top() >= px(0.0) && cells.margin_bottom() >= px(0.0));
        cells.margin_top()
    };
    // Original block_formatting_context.rs CSS 2.2 10.3.3
    // underflow rule, specialized to LTR, definite margins and
    // no floats or min/max overrides.
    if view.width().is_auto() && !cells.has_definite_inline_size {
        let underflow = inline_basis
            - cells.margin_left()
            - cells.margin_right()
            - cells.border_box_left(false)
            - cells.border_box_right(false);
        cells.set_content_inline_size(underflow.max(CssPixels::default()));
    }
    assert!(cells.has_definite_inline_size);
    let origin = FfiCssPixelPoint {
        x: origin.x + cells.margin_left(),
        y: origin.y + before,
    };
    let content = FfiCssPixelPoint {
        x: origin.x + cells.border_box_left(false),
        y: origin.y + cells.border_box_top(false),
    };
    let children: Vec<_> = document
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (e.parent == Some(index)).then_some(i))
        .collect();
    let slot = boxes.len();
    boxes.push(DocumentBox {
        rect: libgfx_rust::IntRect::new(origin.x.to_int(), origin.y.to_int(), 0, 0),
        background: view.background_color(),
        foreground: view.current_color(),
        border_widths,
        border_color,
        content,
        text: Vec::new(),
    });
    let mut height = px(0.0);
    if let [(text_node, text)] = document[index].text.as_slice() {
        assert!(children.is_empty() && *text_node != document[index].node);
        let (lines, fragments) = native_text_layout(
            style,
            text,
            document[index].node,
            *text_node,
            cells.content_inline_size(),
        );
        let text_height = lines.last().expect("nonempty leaf").physical_vertical_end();
        height = if cells.has_definite_block_size {
            // Retain the actual specified content height even when the text
            // occupies less space. Overflow painting is outside this profile.
            assert!(
                text_height <= cells.content_block_size(),
                "text overflows definite block"
            );
            cells.content_block_size()
        } else {
            assert!(view.height().is_auto());
            text_height
        };
        boxes[slot].text = fragments;
    } else if children.is_empty() {
        assert!(cells.has_definite_block_size && document[index].text.is_empty());
        height = cells.content_block_size();
    } else {
        assert!(document[index].text.is_empty());
        // Only an explicitly definite parent content size supplies the
        // block percentage basis. An auto-height parent must not give its
        // children an invented percentage basis or use its eventual height.
        let child_block_basis = cells
            .has_definite_block_size
            .then_some(cells.content_block_size());
        assert!(child_block_basis.is_some() || view.height().is_auto());
        // The original closed top-group branch of BlockMarginState
        // handles adjacent siblings (including mixtures of positive
        // and negative margins). The final pending margin stays inside
        // this bounded parent if nonzero because its end edge stops it.
        let mut state = BlockMarginState::of_flow_root(document[index].node);
        let edges =
            cells.border_box_top(false) > px(0.0) && cells.border_box_bottom(false) > px(0.0);
        for child in children {
            height += layout_document_box(
                child,
                document,
                styles,
                FfiCssPixelPoint {
                    x: content.x,
                    y: content.y + height,
                },
                (cells.content_inline_size(), child_block_basis),
                boxes,
                Some((&mut state, edges)),
            );
        }
        height += state.pending_margin_for_next_box();
        assert!(height >= px(0.0));
        if let Some(definite_height) = child_block_basis {
            assert!(
                height <= definite_height,
                "children overflow definite block"
            );
            height = definite_height;
        }
    }
    if !cells.has_definite_block_size {
        cells.set_content_block_size(height);
    } else {
        assert_eq!(cells.content_block_size(), height);
    }
    boxes[slot].rect = libgfx_rust::IntRect::new(
        origin.x.to_int(),
        origin.y.to_int(),
        cells.border_box_inline_size(false).to_int(),
        cells.border_box_block_size(false).to_int(),
    );
    let extent = cells.border_box_block_size(false);
    if let Some((state, _)) = parent_flow {
        state.collapse_margins_after_block_level_box(
            None,
            false,
            false,
            cells.margin_bottom(),
            false,
        );
        before + extent
    } else {
        before + extent + cells.margin_bottom()
    }
}

fn verify_native_document_flow(
    document: &[NativeDocumentElement],
    styles: &[StyleGroups],
    scene: crate::replay_probe::DocumentScene,
) {
    let wrapped = scene.wrapped();
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint};
    let px = CssPixels::nearest_value_for;
    let mut boxes = Vec::new();
    let height = layout_native_document(
        0,
        document,
        styles,
        FfiCssPixelPoint {
            x: px(0.0),
            y: px(0.0),
        },
        px(127.0),
        &mut boxes,
    );
    let multi = scene.multi();
    assert_eq!(
        height,
        px(if scene.fixed() {
            56.0
        } else if multi {
            52.0
        } else {
            60.0
        })
    );
    let expected = if scene.fixed() {
        [
            libgfx_rust::IntRect::new(0, 0, 84, 56),
            libgfx_rust::IntRect::new(2, 2, 64, 32),
            libgfx_rust::IntRect::new(4, 4, 60, 28),
            libgfx_rust::IntRect::new(2, 34, 80, 20),
        ]
    } else if multi {
        [
            libgfx_rust::IntRect::new(0, 0, 84, 52),
            libgfx_rust::IntRect::new(2, 2, 64, 28),
            libgfx_rust::IntRect::new(4, 4, 60, 24),
            libgfx_rust::IntRect::new(2, 30, 80, 20),
        ]
    } else if wrapped {
        [
            libgfx_rust::IntRect::new(0, 0, 84, 60),
            libgfx_rust::IntRect::new(2, 2, 64, 36),
            libgfx_rust::IntRect::new(4, 4, 60, 32),
            libgfx_rust::IntRect::new(2, 38, 80, 20),
        ]
    } else {
        [
            libgfx_rust::IntRect::new(0, 0, 84, 60),
            libgfx_rust::IntRect::new(2, 2, 64, 28),
            libgfx_rust::IntRect::new(4, 4, 60, 24),
            libgfx_rust::IntRect::new(2, 30, 80, 28),
        ]
    };
    assert_eq!(boxes.iter().map(|b| b.rect).collect::<Vec<_>>(), expected);
    assert_eq!(boxes[2].text.len(), if wrapped { 2 } else { 1 });
    assert_eq!(boxes[3].text.len(), 1);
    if wrapped {
        assert_eq!(
            boxes[2]
                .text
                .iter()
                .map(|f| (
                    f.start(),
                    f.start() + f.length_in_code_units(),
                    f.dom_end_offset_with_trailing_whitespace()
                ))
                .collect::<Vec<_>>(),
            [(0, 5, 6), (6, 11, 11)]
        );
        if scene.aligned() {
            // Independent arithmetic oracle: center the first of two
            // lines, override the last line to right, and end-align the
            // sibling. Actual HarfBuzz advances determine the free space.
            let first = &boxes[2].text[0];
            let last = &boxes[2].text[1];
            let outside = &boxes[3].text[0];
            assert_eq!(first.offset(), ((px(60.0) - first.size().0) / 2, px(0.0)));
            assert_eq!(last.offset(), (px(60.0) - last.size().0, px(12.0)));
            assert_eq!(outside.offset(), (px(76.0) - outside.size().0, px(0.0)));
            assert!(first.offset().0 > px(0.0));
            assert!(last.offset().0 > first.offset().0);
            assert!(outside.offset().0 > px(0.0));
        } else {
            assert_eq!(
                boxes[2].text[1].offset(),
                (px(0.0), px(if multi { 12.0 } else { 16.0 }))
            );
        }
        if multi {
            let font = |i: usize| &boxes[i].text[0].glyph_run.as_ref().unwrap().font;
            assert_eq!(
                (font(2).facts().pixel_size, font(3).facts().pixel_size),
                (12.0, 16.0)
            );
            assert_ne!(font(2).id(), font(3).id());
        }
    }
    crate::replay_probe::paint_document_flow(&boxes, scene);
    drop(boxes);
    libgfx_rust::text_layout::clear_shaping_cache();
}

// Textless document geometry is independent of font realization. This
// uses the same native retained computed groups and recursive layout as
// the fetched text path, with an explicit viewport rather than fixture
// dimensions embedded in the adapter.
pub(crate) fn verify_fetched_boxes(
    document: &[NativeDocumentElement],
    scene: crate::replay_probe::BoxesScene,
) {
    use crate::replay_probe::BoxesScene;
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint};
    assert_eq!(
        document.len(),
        match scene {
            BoxesScene::Margins => 5,
            BoxesScene::AutoMargins => 6,
            _ => 4,
        }
    );
    assert_eq!(document[0].parent, None);
    assert!(document[1..].iter().all(|e| e.parent == Some(0)));
    assert!(document.iter().all(|e| e.text.is_empty()));
    let mut styles = Vec::new();
    for entry in document {
        let parent = entry.parent.map(|index| &styles[index]);
        // SAFETY: no font resources are borrowed for these textless boxes.
        let style = unsafe { assemble_native_style(&entry.winners, None, parent, false) };
        assert!(
            style
                .group(StyleGroupIndex::new(group_index::BOX))
                .values::<BoxValues>()
                .display
                .is_block_outside()
        );
        styles.push(style);
    }
    let px = CssPixels::nearest_value_for;
    let mut boxes = Vec::new();
    let height = layout_native_document(
        0,
        document,
        &styles,
        FfiCssPixelPoint {
            x: px(0.0),
            y: px(0.0),
        },
        px(207.0),
        &mut boxes,
    );
    assert_eq!(
        height,
        px(match scene {
            BoxesScene::Ua => 81.0,
            BoxesScene::Plain => 73.0,
            BoxesScene::Borders => 93.0,
            BoxesScene::Margins => 105.0,
            BoxesScene::Sizing | BoxesScene::MinMax | BoxesScene::AutoMargins => 132.0,
        })
    );
    assert_eq!(
        boxes.iter().map(|b| b.rect).collect::<Vec<_>>(),
        match scene {
            BoxesScene::Ua => vec![
                libgfx_rust::IntRect::new(12, 8, 187, 65),
                libgfx_rust::IntRect::new(12, 8, 100, 20),
                libgfx_rust::IntRect::new(12, 28, 187, 25),
                libgfx_rust::IntRect::new(12, 53, 160, 20),
            ],
            BoxesScene::Plain => vec![
                libgfx_rust::IntRect::new(0, 0, 207, 73),
                libgfx_rust::IntRect::new(4, 4, 100, 20),
                libgfx_rust::IntRect::new(4, 24, 199, 25),
                libgfx_rust::IntRect::new(4, 49, 160, 20),
            ],
            BoxesScene::Borders => vec![
                libgfx_rust::IntRect::new(0, 0, 207, 93),
                libgfx_rust::IntRect::new(9, 6, 110, 28),
                libgfx_rust::IntRect::new(9, 34, 191, 31),
                libgfx_rust::IntRect::new(9, 65, 160, 20),
            ],
            BoxesScene::Margins => vec![
                libgfx_rust::IntRect::new(0, 0, 207, 105),
                libgfx_rust::IntRect::new(10, 7, 100, 20),
                libgfx_rust::IntRect::new(24, 39, 172, 20),
                libgfx_rust::IntRect::new(8, 64, 160, 20),
                libgfx_rust::IntRect::new(4, 78, 120, 18),
            ],
            // Parent's definite 200x132 border box has a 188x120
            // content box. Descendant percentages resolve against that.
            BoxesScene::Sizing => vec![
                libgfx_rust::IntRect::new(0, 0, 200, 132),
                libgfx_rust::IntRect::new(6, 6, 94, 30),
                libgfx_rust::IntRect::new(6, 36, 106, 42),
                libgfx_rust::IntRect::new(6, 78, 188, 30),
            ],
            // Maximum first, minimum wins in a conflict; clamped root
            // content size supplies the children's percentage bases.
            BoxesScene::MinMax => vec![
                libgfx_rust::IntRect::new(0, 0, 200, 132),
                libgfx_rust::IntRect::new(6, 6, 94, 30),
                libgfx_rust::IntRect::new(6, 36, 106, 42),
                libgfx_rust::IntRect::new(6, 78, 90, 42),
            ],
            BoxesScene::AutoMargins => vec![
                libgfx_rust::IntRect::new(0, 0, 200, 132),
                libgfx_rust::IntRect::new(53, 6, 94, 20),
                libgfx_rust::IntRect::new(104, 26, 80, 22),
                libgfx_rust::IntRect::new(16, 48, 80, 24),
                libgfx_rust::IntRect::new(6, 72, 188, 22),
                libgfx_rust::IntRect::new(6, 94, 100, 20),
            ],
        }
    );
    if scene == BoxesScene::Borders {
        assert_eq!(boxes[0].border_widths, [2, 3, 4, 5]);
        assert_eq!(boxes[1].border_widths, [1, 2, 3, 4]);
        assert_eq!(boxes[2].border_widths, [2; 4]);
        assert_eq!(boxes[3].border_widths, [0; 4]);
        assert_eq!(boxes[1].border_color, Some(0xff902020)); // currentColor
        assert_eq!(boxes[2].background >> 24, 0);
        assert_eq!(
            (boxes[1].content.x, boxes[1].content.y),
            (px(15.0), px(9.0))
        );
        assert_eq!(
            (boxes[2].content.x, boxes[2].content.y),
            (px(12.0), px(37.0))
        );
    }
    if matches!(scene, BoxesScene::Sizing | BoxesScene::MinMax) {
        use crate::css::computed_value_views::ComputedValuesView;
        use libweb_css_parser::css::css_enums::box_sizing;
        assert_eq!(
            styles
                .iter()
                .map(|s| ComputedValuesView::of(s).box_sizing())
                .collect::<Vec<_>>(),
            [
                box_sizing::BORDER_BOX,
                box_sizing::BORDER_BOX,
                box_sizing::CONTENT_BOX,
                box_sizing::BORDER_BOX
            ]
        );
        assert_eq!(
            boxes
                .iter()
                .map(|b| (b.content.x.to_int(), b.content.y.to_int()))
                .collect::<Vec<_>>(),
            [(6, 6), (12, 12), (12, 42), (8, 80)]
        );
    }
    crate::replay_probe::paint_fetched_boxes(&boxes, scene);
}

// The original color-rgb reference pair uses the same deterministic,
// explicitly admitted test font environment for both independent runs.
pub(crate) fn verify_fetched_color_reftest(
    document: &[NativeDocumentElement],
    canvas_background: Option<RetainedStyleValueData>,
    profile: crate::replay_probe::ColorReftest,
    reference: bool,
) {
    use crate::css::computed_value_views::ComputedValuesView;
    use libgfx_rust::font::{FfiFontRequest, FontCascadeListBuilder, FrozenFontListRef};
    use libgfx_rust::font_data::FontData;
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint};
    let rows = profile.rows();
    assert_eq!(document.len(), rows + 1);
    assert_eq!(document[0].parent, None);
    assert!(document[1..].iter().all(|entry| entry.parent == Some(0)));
    assert!(document[0].text.is_empty());
    for (index, entry) in document[1..].iter().enumerate() {
        assert_eq!(entry.text.len(), 1);
        assert_eq!(entry.text[0].1, [u16::from(b'1') + index as u16]);
    }
    let data = FontData::unpack(crate::font_unpack_probe::FIRA).expect("pinned test face");
    let face = data.typeface(0, None).expect("native HarfBuzz face");
    let font = face.font_for(&FfiFontRequest::at_size(12.0));
    let mut builder = FontCascadeListBuilder::default();
    builder.add(font.clone(), &[]);
    builder.set_last_resort_font(font.clone());
    let frozen = FrozenFontListRef::new(builder.build());
    let inputs = native_fixture_font_inputs(&document[0].winners, &font, &frozen);
    // A root background is painted over the viewport rather than confined
    // to the body margin box. Only opaque root colors (or no root
    // declaration, with a transparent body) are admitted in this profile.
    let canvas = match canvas_background {
        Some(value) => {
            use libweb_css_parser::css::property_metadata::property_id as p;
            // SAFETY: this style resolves only an absolute background color;
            // it does not request a font or glyph metrics.
            let root = unsafe {
                assemble_native_style(&[(p::BACKGROUND_COLOR, value)], None, None, false)
            };
            let color = ComputedValuesView::of(&root).background_color();
            assert_eq!(color >> 24, 255, "opaque document canvas");
            assert!(matches!(
                profile,
                crate::replay_probe::ColorReftest::Hwb | crate::replay_probe::ColorReftest::Oklch
            ));
            assert_eq!(color, 0xffffffff, "authored HTML background");
            color
        }
        None => {
            assert_eq!(profile, crate::replay_probe::ColorReftest::Rgb);
            0xffffffff
        }
    };
    let mut styles = Vec::new();
    for entry in document {
        let parent = entry.parent.map(|index| &styles[index]);
        // SAFETY: the actual face and frozen cascade remain alive throughout
        // layout, paint and detached resource descriptor construction.
        let style = unsafe { assemble_native_style(&entry.winners, Some(&inputs), parent, false) };
        assert!(
            style
                .group(StyleGroupIndex::new(group_index::BOX))
                .values::<BoxValues>()
                .display
                .is_block_outside()
        );
        styles.push(style);
    }
    let px = CssPixels::nearest_value_for;
    let mut boxes = Vec::new();
    let outer = layout_native_document(
        0,
        document,
        &styles,
        FfiCssPixelPoint {
            x: px(0.0),
            y: px(0.0),
        },
        px(240.0),
        &mut boxes,
    );
    let body_height = rows as i32 * 20;
    assert_eq!(outer, px(f64::from(body_height + 16)));
    assert_eq!(boxes[0].background >> 24, 0, "transparent body");
    assert_eq!(
        boxes[0].rect,
        libgfx_rust::IntRect::new(8, 8, 224, body_height)
    );
    assert_eq!(boxes.len(), rows + 1);
    for (index, b) in boxes[1..].iter().enumerate() {
        assert_eq!(
            b.rect,
            libgfx_rust::IntRect::new(8, 8 + index as i32 * 20, 200, 20)
        );
    }
    for b in &boxes[1..] {
        assert_eq!(b.text.len(), 1);
        assert_eq!(b.text[0].glyph_run.as_ref().unwrap().font.id(), font.id());
    }
    if profile == crate::replay_probe::ColorReftest::Rgb {
        assert_eq!(boxes[1].background, 0xffff1e28);
        assert_eq!(boxes[3].background, 0xff00ff99);
        for b in [&boxes[2], &boxes[4]] {
            if reference {
                assert_eq!(b.background, 0xffffffff);
            } else {
                assert_eq!(b.background >> 24, 0, "none alpha is transparent");
            }
        }
    } else if !reference {
        // Partial and missing alpha must survive CSS computation and be
        // composited by Skia, not pre-flattened into expected hex values.
        use crate::replay_probe::ColorReftest;
        match profile {
            ColorReftest::Hwb => {
                assert_eq!(boxes[2].background >> 24, 128);
                assert_eq!(boxes[4].background >> 24, 0);
                assert_eq!(boxes[6].background >> 24, 153);
                assert_eq!(boxes[8].background >> 24, 0);
            }
            ColorReftest::Oklch => {
                assert_eq!(boxes[4].background >> 24, 0);
                assert_eq!(boxes[5].background >> 24, 153);
                assert_eq!(boxes[6].background >> 24, 128);
                assert_eq!(boxes[7].background >> 24, 0);
            }
            ColorReftest::Rgb => unreachable!(),
        }
    }
    crate::replay_probe::paint_fetched_color_reftest(&boxes, canvas, profile, reference);
    drop(boxes);
    libgfx_rust::text_layout::clear_shaping_cache();
}

pub(crate) struct NativeFlowFixtures {
    pub integrated: [Vec<(u16, RetainedStyleValueData)>; 2],
    pub wrapped: Vec<(u16, RetainedStyleValueData)>,
    pub wrap_text: Vec<u16>,
    pub wrap_node: usize,
    pub wrap_text_node: usize,
    pub document: Vec<NativeDocumentElement>,
    pub wrapped_document: Vec<NativeDocumentElement>,
}

// Both the local and fetched fixtures bind the same real pinned face to
// original font-group inputs. This is not the private 9P font bridge.
fn native_fixture_font_inputs(
    entries: &[(u16, RetainedStyleValueData)],
    font: &libgfx_rust::font::FontHandle,
    frozen: &libgfx_rust::font::FrozenFontListRef,
) -> FfiFontGroupBuildInputs {
    use libweb_css_parser::css::{
        css_enums as enums, property_metadata::property_id as p, style_compute::px_length_unit,
    };
    let input = |property| {
        entries
            .iter()
            .find(|(id, _)| *id == property)
            .unwrap()
            .1
            .data()
    };
    let StyleValueData::Length { value: size, unit } = input(p::FONT_SIZE) else {
        panic!("expected computed font size");
    };
    assert_eq!(*unit, px_length_unit());
    assert_eq!(f64::from(font.facts().pixel_size), *size);
    let StyleValueData::Number { value: weight } = input(p::FONT_WEIGHT) else {
        panic!("expected computed font weight");
    };
    assert_eq!(f64::from(font.facts().style.weight), *weight);
    let StyleValueData::Percentage { value: width } = input(p::FONT_WIDTH) else {
        panic!("expected computed font width");
    };
    assert_eq!((font.facts().style.width, *width), (5, 100.0));
    let metrics = font.facts().metrics;
    let StyleValueData::Length {
        value: line_height,
        unit,
    } = input(p::LINE_HEIGHT)
    else {
        panic!("expected computed line height");
    };
    assert_eq!(*unit, px_length_unit());
    let code = |property, map: fn(u16) -> Option<u8>| {
        let StyleValueData::Keyword { keyword } = input(property) else {
            panic!("expected computed keyword");
        };
        map(*keyword).unwrap()
    };
    let StyleValueData::Integer { value: math_depth } = input(p::MATH_DEPTH) else {
        panic!("expected computed math depth");
    };
    let ideographic_advance = frozen.list().unwrap().ideographic_advance();
    FfiFontGroupBuildInputs {
        font_size_raw: CssPixels::nearest_value_for(*size).raw_value(),
        font_size: *size,
        line_height_used_raw: CssPixels::nearest_value_for(*line_height).raw_value(),
        font_variant_emoji: code(p::FONT_VARIANT_EMOJI, enums::keyword_to_font_variant_emoji),
        font_ascent: metrics.ascent,
        font_descent: metrics.descent,
        font_x_height: metrics.x_height,
        font_cap_height: metrics.cap_height,
        font_zero_advance: metrics.advance_of_ascii_zero,
        font_ideographic_advance: ideographic_advance.unwrap_or_default(),
        font_has_ideographic_advance: ideographic_advance.is_some(),
        first_available_font: font.as_raw(),
        font_cascade_list: frozen.as_raw(),
        font_weight: *weight,
        font_width: *width,
        math_shift: code(p::MATH_SHIFT, enums::keyword_to_math_shift),
        math_style: code(p::MATH_STYLE, enums::keyword_to_math_style),
        math_depth: *math_depth,
    }
}

pub(crate) fn verify_fetched_document(
    document: &[NativeDocumentElement],
    scene: crate::replay_probe::DocumentScene,
) {
    let multi = scene.multi();
    use libgfx_rust::font::{FfiFontRequest, FontCascadeListBuilder, FrozenFontListRef};
    use libgfx_rust::font_data::FontData;
    use libweb_css_parser::css::{
        property_metadata::property_id as p, style_compute::px_length_unit,
    };
    assert_eq!(document.len(), 4);
    // Distinct server-authored text; never substitute the local literal.
    let expected: Vec<u16> = "world hello".encode_utf16().collect();
    assert_eq!(document[2].text[0].1, expected);
    let expected: Vec<u16> = "hello".encode_utf16().collect();
    assert_eq!(document[3].text[0].1, expected);
    let entries = &document[0].winners;
    let size = entries.iter().find(|(id, _)| *id == p::FONT_SIZE).unwrap();
    let StyleValueData::Length { value: size, unit } = size.1.data() else {
        panic!("expected computed font size");
    };
    assert_eq!(*unit, px_length_unit());
    let data = FontData::unpack(crate::font_unpack_probe::FIRA).expect("pinned Fira font");
    let face = data.typeface(0, None).expect("native HarfBuzz face");
    let font = face.font_for(&FfiFontRequest::at_size((*size * 0.75) as f32));
    let mut builder = FontCascadeListBuilder::default();
    builder.add(font.clone(), &[]);
    builder.set_last_resort_font(font.clone());
    let frozen = FrozenFontListRef::new(builder.build());
    let inputs = native_fixture_font_inputs(entries, &font, &frozen);
    let alternate = multi.then(|| {
        // The parsed middle element overrides only size and line height.
        // Its leaf inherits those values; the sibling keeps the root font.
        let mut entries = entries.clone();
        for property in [p::FONT_SIZE, p::LINE_HEIGHT] {
            let (_, value) = document[1]
                .winners
                .iter()
                .find(|(id, _)| *id == property)
                .unwrap();
            entries
                .iter_mut()
                .find(|(id, _)| *id == property)
                .unwrap()
                .1 = value.clone();
        }
        let StyleValueData::Length { value, unit } = entries
            .iter()
            .find(|(id, _)| *id == p::FONT_SIZE)
            .unwrap()
            .1
            .data()
        else {
            panic!("expected second computed font size");
        };
        assert_eq!(*unit, px_length_unit());
        assert_eq!(*value, 12.0);
        let font = face.font_for(&FfiFontRequest::at_size((*value * 0.75) as f32));
        let mut builder = FontCascadeListBuilder::default();
        builder.add(font.clone(), &[]);
        builder.set_last_resort_font(font.clone());
        let frozen = FrozenFontListRef::new(builder.build());
        let inputs = native_fixture_font_inputs(&entries, &font, &frozen);
        (font, frozen, inputs)
    });
    verify_native_document_styles(
        document,
        &inputs,
        alternate.as_ref().map(|(_, _, inputs)| inputs),
        scene,
    );
}

// A restricted ownership witness using a trusted pinned font in this process.
// The future private 9P resource path is deliberately NOT implemented here.
pub(crate) fn verify_native_font_group(
    primary: Vec<(u16, RetainedStyleValueData)>,
    alternate: Vec<(u16, RetainedStyleValueData)>,
    full: Vec<(u16, RetainedStyleValueData)>,
    container: usize,
    siblings: [Vec<(u16, RetainedStyleValueData)>; 2],
    texts: [Vec<u16>; 2],
    flow: NativeFlowFixtures,
) {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use crate::css::table_group_builder::LonghandSource;
    use libgfx_rust::font::{FfiFontRequest, FontCascadeListBuilder, FrozenFontListRef};
    use libgfx_rust::font_data::FontData;
    use libweb_css_parser::css::{
        css_enums as enums, property_metadata::property_id as p, style_compute::px_length_unit,
    };
    use std::sync::Arc;

    let data = FontData::unpack(crate::font_unpack_probe::FIRA).expect("pinned Fira font");
    let face = data.typeface(0, None).expect("native HarfBuzz face");
    let weak_face = Arc::downgrade(&face);
    let specified = |property| {
        primary
            .iter()
            .find(|(id, _)| *id == property)
            .unwrap()
            .1
            .data()
    };
    let StyleValueData::Length { value: size, unit } = specified(p::FONT_SIZE) else {
        panic!("expected computed font size");
    };
    assert_eq!(*unit, px_length_unit());
    let font = face.font_for(&FfiFontRequest::at_size((*size * 0.75) as f32));
    assert_eq!(f64::from(font.facts().pixel_size), *size);
    let StyleValueData::Number { value: weight } = specified(p::FONT_WEIGHT) else {
        panic!("expected computed font weight");
    };
    assert_eq!(f64::from(font.facts().style.weight), *weight);
    let StyleValueData::Percentage { value: width } = specified(p::FONT_WIDTH) else {
        panic!("expected computed font width");
    };
    // This fixture uses the normal-width pinned face (OS/2 class 5).
    assert_eq!((font.facts().style.width, *width), (5, 100.0));
    let mut builder = FontCascadeListBuilder::default();
    builder.add(font.clone(), &[]);
    builder.set_last_resort_font(font.clone());
    let list = builder.build();
    assert_eq!(list.first_available_font().id(), font.id());
    let weak_list = Arc::downgrade(&list);
    let frozen = FrozenFontListRef::new(list);
    let id = font.id();
    let metrics = font.facts().metrics;
    let group = group_index::FONT;
    let defaults = DefaultGroups::default();
    let shares = GroupShares {
        parent: None,
        default: defaults.groups().group(StyleGroupIndex::new(group)),
    };

    let (published, shared, changed, full_style) = with_default_seed(&defaults, |seed| {
        let build = |entries: &[(u16, RetainedStyleValueData)], shares: GroupShares<'_>| {
            let mut writer = GroupValuesWriter::seeded_for_child(
                seed,
                seed,
                std::iter::empty(),
                LonghandTableFlags::empty(),
                0,
            );
            for (property, value) in entries {
                if GroupValueLayout::get().holds_value(LonghandID::new(*property)) {
                    writer.set(*property, value.clone());
                }
            }
            let (values, ..) = writer.finish(&[seed]);
            let source = LonghandSource::Values {
                values: &values,
                reads: Some(GroupValueLayout::get().reads_of(group)),
            };
            let inputs = native_fixture_font_inputs(entries, &font, &frozen);
            let ideographic_advance = frozen.list().unwrap().ideographic_advance();
            let full_style = shares.parent.is_none().then(|| {
                // SAFETY: the font and frozen list remain owned locally
                // through the full table's original font builder.
                let full_style = unsafe { assemble_native_fixture(&full, Some(&inputs)) };
                // SAFETY: both styles borrow the same live font resources
                // while their real upstream font builders retain them.
                let children = siblings
                    .each_ref()
                    .map(|entry| unsafe { assemble_native_fixture(entry, Some(&inputs)) });
                verify_native_sibling_flow(container, &children);
                verify_native_text_lines(&children, &texts);
                // SAFETY: the same live local font resources remain retained
                // through the native style builder.
                let auto_children = flow
                    .integrated
                    .each_ref()
                    .map(|entry| unsafe { assemble_native_fixture(entry, Some(&inputs)) });
                verify_native_integrated_flow(container, &auto_children, &texts);
                // SAFETY: the original group builder retains the actual
                // local face/list for the separate wrapped DOM element.
                let wrapped = unsafe { assemble_native_fixture(&flow.wrapped, Some(&inputs)) };
                verify_native_wrapped_flow(
                    &wrapped,
                    &flow.wrap_text,
                    flow.wrap_node,
                    flow.wrap_text_node,
                );
                verify_native_document_styles(
                    &flow.document,
                    &inputs,
                    None,
                    crate::replay_probe::DocumentScene::Plain,
                );
                verify_native_document_styles(
                    &flow.wrapped_document,
                    &inputs,
                    None,
                    crate::replay_probe::DocumentScene::Wrapped,
                );
                full_style
            });
            // SAFETY: both raw pointers borrow real live local resources,
            // and shares borrows matching live default and parent payloads.
            let pointer = unsafe { build_font_group(&source, &inputs, shares) };
            assert!(!pointer.is_null());
            // SAFETY: the builder transfers one live font payload reference.
            let held = unsafe { HeldGroup::adopt(group, pointer) };
            let mut payloads = std::array::from_fn(|i| {
                if i == group {
                    held.as_ptr()
                } else {
                    defaults
                        .groups()
                        .group(StyleGroupIndex::new(i))
                        .held()
                        .into_retained()
                }
            });
            let _ = held.into_retained();
            // SAFETY: the array owns one live reference per group; only the
            // font values are installed, and the seed is still live.
            unsafe {
                values.put_into(
                    &mut payloads,
                    ((1 << group_index::COUNT) - 1) & !(1 << group),
                );
            };
            // SAFETY: transfer the owned references into the style.
            let assembled = unsafe { StyleGroups::adopt(payloads, values.style_bits()) };
            let view = assembled.group(StyleGroupIndex::new(group));
            let payload = view.values::<FontValues>();
            assert_eq!(payload.first_available_font().unwrap().id(), id);
            assert_eq!(payload.frozen_font_list.as_raw(), frozen.as_raw());
            assert_eq!(payload.font_size_for_lengths(), *size);
            assert_eq!(
                payload.line_height_used().raw_value(),
                inputs.line_height_used_raw
            );
            assert_eq!(payload.font_weight, *weight);
            assert_eq!(payload.font_width, *width);
            assert_eq!(payload.math_depth, inputs.math_depth);
            assert_eq!(payload.font_variant_emoji, inputs.font_variant_emoji);
            assert_eq!(payload.math_shift, inputs.math_shift);
            assert_eq!(payload.math_style, inputs.math_style);
            assert_eq!(payload.resolved_first_available_font, font.as_raw());
            assert_eq!(payload.ideographic_advance(), ideographic_advance);
            let measured = payload.first_available_font_metrics();
            assert_eq!(measured.ascent, metrics.ascent);
            assert_eq!(measured.descent, metrics.descent);
            assert_eq!(measured.x_height, metrics.x_height);
            assert_eq!(measured.cap_height, metrics.cap_height);
            assert_eq!(measured.zero_advance, metrics.advance_of_ascii_zero);
            assert!(measured.zero_advance > 0.0);
            for (property, value) in entries {
                if GroupValueLayout::get().holds_value(LonghandID::new(*property))
                    && usize::from(
                        GroupValueLayout::get()
                            .place(LonghandID::new(*property))
                            .group,
                    ) == group
                {
                    assert!(
                        assembled.value(*property) == value,
                        "font longhand readback {property}"
                    );
                }
            }
            (assembled, full_style)
        };
        let (main, full_style) = build(&primary, shares);
        let full_style = full_style.unwrap();
        let parent_ref = main.group(StyleGroupIndex::new(group));
        let (shared, shared_full) = build(
            &primary,
            GroupShares {
                parent: Some(parent_ref),
                ..shares
            },
        );
        assert_eq!(
            shared.group(StyleGroupIndex::new(group)).as_ptr(),
            parent_ref.as_ptr()
        );
        let (changed, changed_full) = build(
            &alternate,
            GroupShares {
                parent: Some(parent_ref),
                ..shares
            },
        );
        assert_ne!(
            changed.group(StyleGroupIndex::new(group)).as_ptr(),
            parent_ref.as_ptr()
        );
        assert!(shared_full.is_none() && changed_full.is_none());
        (main, shared, changed, full_style)
    });
    let clone = published.clone();
    drop(published);
    drop(shared);
    drop(changed);
    drop(frozen);
    drop(font);
    drop(face);
    drop(data);
    assert!(weak_list.upgrade().is_some());
    assert!(weak_face.upgrade().is_some());
    assert_eq!(
        clone
            .group(StyleGroupIndex::new(group))
            .values::<FontValues>()
            .first_available_font()
            .unwrap()
            .id(),
        id
    );
    drop(clone);
    // The complete retained style independently keeps the same real local
    // font alive after the dedicated font fixture and caller have released it.
    assert!(weak_list.upgrade().is_some());
    assert_eq!(
        full_style
            .group(StyleGroupIndex::new(group))
            .values::<FontValues>()
            .first_available_font()
            .unwrap()
            .id(),
        id
    );
    assert!(
        matches!(full_style.value(p::WIDTH).data(), StyleValueData::Length { value, .. } if *value == 80.0)
    );
    // Read the complete live style through upstream's actual borrowed view.
    // Percentage margins/padding resolve against the caller's inline basis,
    // not a predecoded fixture; the block algorithm handles safe overflow.
    {
        use super::computed_value_views::ComputedValuesView;
        use crate::layout::block_offset::content_alignment_offset;
        let view = ComputedValuesView::of(&full_style);
        let px = CssPixels::nearest_value_for;
        assert_eq!(view.width().to_px(px(200.0)), px(80.0));
        assert_eq!(view.height().to_px(px(200.0)), px(48.0));
        assert_eq!(view.column_width().to_px(px(200.0)), px(42.0));
        assert!(view.margin_right().is_auto());
        assert_eq!(view.margin_left().to_px(px(200.0)), px(20.0));
        assert_eq!(view.margin_left().to_px(px(400.0)), px(40.0));
        assert_eq!(view.padding_top().to_px(px(200.0)), px(10.0));
        assert_eq!(view.padding_top().to_px(px(400.0)), px(20.0));
        assert_eq!(view.border_top_width(), px(1.0));
        assert_eq!(view.border_right_width(), px(5.0));
        assert_eq!(view.current_color(), 0xff123456);
        assert_eq!(view.border_top_color(), 0xff123456);
        assert_eq!(view.background_color(), 0xffabcdef);
        assert_eq!(view.font_size(), px(16.0));
        assert_eq!(view.line_height(), px(24.0));
        assert_eq!(view.first_available_font().id(), id);
        assert_eq!(view.frozen_font_list().first_available_font().id(), id);
        assert!(view.font_ascent() > 0.0 && view.font_zero_advance() > 0.0);
        assert_eq!(content_alignment_offset(view, px(40.0)), px(20.0));
        assert_eq!(content_alignment_offset(view, px(-40.0)), px(0.0));
        use crate::layout::fragment_tree::SizeHeld;
        use crate::layout::used_values::{BoxMetricCells, definite_cells_before_sizing};
        let mut cells = definite_cells_before_sizing(view, Some(px(100.0)), Some(px(100.0)));
        assert!(cells.has_definite_inline_size && cells.has_definite_block_size);
        // Width 80px is clamped to max 70px, then min 84px wins.
        assert_eq!(cells.content_inline_size(), px(84.0));
        assert_eq!(cells.content_block_size(), px(48.0));
        cells.resolve_box_model(&view, px(100.0));
        assert_eq!(cells.margin_left(), px(10.0));
        assert_eq!(cells.margin_top(), px(2.0));
        assert_eq!(cells.padding_top(), px(5.0));
        assert_eq!(cells.border_box_inline_size(false), px(99.0));
        assert_eq!(cells.border_box_block_size(false), px(57.0));
        assert_eq!(cells.margin_box_inline_size(false), px(109.0));
        let sides = cells.box_sides();
        assert_eq!(sides.content_size.width, px(84.0));
        assert_eq!(sides.border_box_edges().right, px(5.0));
        let vertical = cells.in_frame(
            crate::layout::geometry::Frame::PHYSICAL,
            crate::layout::geometry::Frame::of(
                libweb_css_parser::css::css_enums::writing_mode::VERTICAL_RL,
            ),
        );
        assert_eq!(vertical.content_inline_size(), px(48.0));
        assert_eq!(vertical.content_block_size(), px(84.0));
        let mut overwritten = cells;
        overwritten.note_size_follows_layout_input(SizeHeld::INLINE.with(SizeHeld::BLOCK), true);
        overwritten.set_content_inline_size(px(-5.0));
        assert_eq!(overwritten.content_inline_size(), px(0.0));
        assert_eq!(overwritten.sizes_following_layout_input(), SizeHeld::BLOCK);
        crate::replay_probe::paint_root_cells(&cells, view);
        // The same held groups with the real BoxSizing bit set read
        // border-box sizes through the unchanged upstream adjustment.
        use libweb_css_parser::css::computed_values::StyleBitField;
        let border_box = full_style.clone().with_style_bits(
            full_style
                .style_bits()
                .with(StyleBitField::BoxSizing, enums::box_sizing::BORDER_BOX),
        );
        let border_view = ComputedValuesView::of(&border_box);
        assert_eq!(border_view.box_sizing(), enums::box_sizing::BORDER_BOX);
        let mut border_cells =
            definite_cells_before_sizing(border_view, Some(px(100.0)), Some(px(100.0)));
        border_cells.resolve_box_model(&border_view, px(100.0));
        assert_eq!(border_cells.content_inline_size(), px(69.0));
        assert_eq!(border_cells.content_block_size(), px(39.0));
        assert_eq!(border_cells.border_box_inline_size(false), px(84.0));
        assert_eq!(border_cells.border_box_block_size(false), px(48.0));
        let copied = full_style.clone();
        assert!(view.shares_all_groups_with(ComputedValuesView::of(&copied)));
    }
    println!("r9 actual computed style view: borrowed layout inputs and block alignment ok");
    drop(full_style);
    assert!(weak_list.upgrade().is_none());
    crate::gfx_process_state::release_recent_fonts();
    assert!(weak_face.upgrade().is_none());
    println!(
        "r9 actual font table builder: measured local font, canonical values, sharing and release ok"
    );
    println!(
        "r9 actual unified full style assembly: 22 groups, real local font and canonical readback ok"
    );
}

// Restricted horizontal, definite, leaf-box flow. The parent is a
// flow root (its margins cannot collapse out); there are no floats,
// clearance, fragmentation, or inline/text layout in this witness.
fn verify_native_sibling_flow(container: usize, children: &[StyleGroups; 2]) {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::{
        collapsed_margins::BlockMarginState,
        fragment_tree::physical_offset,
        geometry::Frame,
        used_values::{BoxMetricCells, definite_cells_before_sizing},
    };
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint, FfiCssPixelSize};
    let px = CssPixels::nearest_value_for;
    let mut state = BlockMarginState::of_flow_root(container);
    let mut flow_position = CssPixels::default();
    let parent_size = FfiCssPixelSize {
        width: px(120.0),
        height: px(61.0),
    };
    let mut rects = Vec::new();
    for child in children {
        let view = ComputedValuesView::of(child);
        let mut cells =
            definite_cells_before_sizing(view, Some(parent_size.width), Some(parent_size.height));
        cells.resolve_box_model(&view, parent_size.width);
        assert!(cells.has_definite_block_size && cells.has_definite_inline_size);
        assert!(cells.border_box_block_size(false) > CssPixels::default());
        assert!(!state.has_open_top_margin_group());
        state.add_margin_of_box(cells.margin_top(), false);
        // Same closed-top-group, no-clearance branch as the pinned block
        // context: the next border edge follows the pending collapsed margins.
        let border_start = flow_position + state.pending_margin_for_next_box();
        let content = FfiCssPixelPoint {
            x: cells.margin_left() + cells.border_box_left(false),
            y: border_start + cells.border_box_top(false),
        };
        let physical = physical_offset(
            content,
            Frame::PHYSICAL,
            cells.box_sides().content_size,
            parent_size,
        );
        // The actual fragment offset is a content offset; derive paint
        // bounds using the upstream resolved border-box metrics.
        let x = physical.x - cells.border_box_left(false);
        let y = physical.y - cells.border_box_top(false);
        let w = cells.border_box_inline_size(false);
        let h = cells.border_box_block_size(false);
        assert_eq!(cells.border_box_top(false), px(1.0));
        assert_eq!(cells.border_box_bottom(false), px(0.0));
        assert_eq!(cells.border_box_left(false), px(0.0));
        assert_eq!(cells.border_box_right(false), px(0.0));
        rects.push((
            x.to_int(),
            y.to_int(),
            w.to_int(),
            h.to_int(),
            view.border_top_color(),
            view.background_color(),
        ));
        flow_position = physical.y + cells.content_block_size() + cells.border_box_bottom(false);
        assert_eq!(
            state.collapse_margins_after_block_level_box(
                None,
                false,
                false,
                cells.margin_bottom(),
                false
            ),
            cells.margin_bottom()
        );
    }
    assert_eq!(
        rects,
        [
            (6, 3, 80, 13, 0xff123456, 0xffabcdef),
            (20, 22, 80, 16, 0xff123456, 0xffabcdef)
        ]
    );
    assert_eq!(flow_position, px(38.0));
    assert_eq!(state.pending_margin_for_next_box(), px(8.0));
    crate::replay_probe::paint_sibling_flow(&rects);
}

// The original single-run shaping and line bounds operate on text from
// the parsed DOM and the actual retained font. Independent lines only:
// wrapping, bidi, fallback and the full fragment tree remain separate.
fn verify_native_text_lines(children: &[StyleGroups; 2], texts: &[Vec<u16>; 2]) {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::line_glyphs::{ItemGlyphRun, TextLayoutBounds, inline_advance};
    use libgfx_rust::text_layout::{
        ShapingLanguage, TextType, glyph_run_ink_bounding_box, shape_text,
    };
    use libweb_css_parser::css::css_pixels::CssPixels;
    let px = CssPixels::nearest_value_for;
    use crate::gfx_process_state::{
        ladybird_gfx_code_point_has_cursive_script_extension as cursive,
        ladybird_gfx_code_point_is_default_ignorable as ignorable,
    };
    assert!(cursive(0x0640) && !cursive(u32::from('A')));
    assert!(ignorable(0x200d) && !ignorable(u32::from('A')));
    let mut y = px(2.0);
    let mut runs = Vec::new();
    for (index, (child, text)) in children.iter().zip(texts).enumerate() {
        let view = ComputedValuesView::of(child);
        let font = view.first_available_font();
        let language = ShapingLanguage::default();
        let expected = ["text", "other"][index];
        assert!(text.iter().copied().eq(expected.encode_utf16()));
        let shaped = shape_text(&font, text, TextType::Ltr, 0.0, 0.0, 0.0, language);
        assert_eq!(shaped.glyphs().len(), expected.len());
        for (offset, (glyph, ch)) in shaped.glyphs().placed().zip(expected.chars()).enumerate() {
            assert_eq!(glyph.cluster_start as usize, offset);
            assert_eq!(
                u32::from(glyph.glyph.glyph_id),
                font.glyph_id_for_code_point(u32::from(ch))
            );
            assert!(glyph.glyph.should_paint());
            assert!((glyph.glyph.advance - 9.6).abs() < 0.03);
        }
        let width = shaped.width();
        let glyphs = ItemGlyphRun {
            glyphs: std::borrow::Cow::Owned(shaped.into_glyphs()),
            font: &font,
            language,
            text_type: TextType::Ltr as u8,
            width,
            is_upright: false,
        }
        .into_glyph_data();
        let bounds = TextLayoutBounds::with_leading(
            view.font_ascent(),
            view.font_descent(),
            view.line_height(),
        );
        assert_eq!(bounds.ascent, px(17.5));
        assert_eq!(bounds.descent, px(6.5));
        let advance = inline_advance(px(0.0), px(0.0), px(f64::from(width)), px(0.0), px(0.0));
        assert!((advance.to_double() - expected.len() as f64 * 9.6).abs() < 0.1);
        let ink = glyph_run_ink_bounding_box(&glyphs.font, &glyphs.glyphs, 1.0);
        assert!(ink[2] > 0.0 && ink[3] > 0.0);
        let x = view.margin_left().to_px(px(120.0));
        runs.push((
            glyphs,
            x.to_float(),
            (y + bounds.ascent).to_float(),
            view.current_color(),
        ));
        y += bounds.ascent + bounds.descent;
    }
    assert_eq!(y, px(50.0));
    crate::replay_probe::paint_dom_text(&runs);
    drop(runs);
    // The shaping cache retains glyph buffers but must not keep a font
    // alive after the last owning retained style.
    libgfx_rust::text_layout::clear_shaping_cache();
}

// A restricted actual DOM subtree: two adjacent horizontal auto-height
// blocks, each containing a single unbroken text run. Build original
// retained LineRecords, size each block from its last line edge, advance
// block margin state, then emit actual glyphs at the content-box offset.
fn verify_native_integrated_flow(
    container: usize,
    children: &[StyleGroups; 2],
    texts: &[Vec<u16>; 2],
) {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::{
        collapsed_margins::BlockMarginState,
        fragment_tree::physical_offset,
        geometry::Frame,
        line_glyphs::{ItemGlyphRun, TextLayoutBounds, inline_advance},
        line_records::LineRecord,
        used_values::{BoxMetricCells, native_cells_before_sizing},
    };
    use libgfx_rust::text_layout::{ShapingLanguage, TextType, shape_text};
    use libweb_css_parser::css::css_pixels::{
        CssPixelRect, CssPixels, FfiCssPixelPoint, FfiCssPixelSize,
    };
    let px = CssPixels::nearest_value_for;
    let parent = FfiCssPixelSize {
        width: px(120.0),
        height: px(61.0),
    };
    let mut state = BlockMarginState::of_flow_root(container);
    let mut flow_position = px(0.0);
    let mut placed = Vec::new();
    for (index, (child, text)) in children.iter().zip(texts).enumerate() {
        let view = ComputedValuesView::of(child);
        assert!(view.height().is_auto());
        assert!(view.min_height().is_auto());
        assert!(view.max_height().is_none());
        let mut cells = native_cells_before_sizing(view, Some(parent.width), Some(parent.height));
        cells.resolve_box_model(&view, parent.width);
        assert!(cells.has_definite_inline_size && !cells.has_definite_block_size);
        let font = view.first_available_font();
        let language = ShapingLanguage::default();
        assert!(text.iter().all(|&c| c <= 0x7f));
        let shaped = shape_text(&font, text, TextType::Ltr, 0.0, 0.0, 0.0, language);
        let width = shaped.width();
        let glyphs = ItemGlyphRun {
            glyphs: std::borrow::Cow::Owned(shaped.into_glyphs()),
            font: &font,
            language,
            text_type: TextType::Ltr as u8,
            width,
            is_upright: false,
        }
        .into_glyph_data();
        let bounds = TextLayoutBounds::with_leading(
            view.font_ascent(),
            view.font_descent(),
            view.line_height(),
        );
        let inline_length =
            inline_advance(px(0.0), px(0.0), px(f64::from(width)), px(0.0), px(0.0));
        assert!(inline_length <= cells.content_inline_size());
        let block_length = bounds.ascent + bounds.descent;
        let line = LineRecord {
            rect: CssPixelRect::new(px(0.0), px(0.0), inline_length, block_length).into(),
            first_fragment: 0,
            fragment_count: 1,
            is_empty: false,
            inline_length,
            horizontal_extent: inline_length,
            block_length,
            block_start: px(0.0),
            block_end: block_length,
            baseline: bounds.ascent,
            writing_mode: libweb_css_parser::css::css_enums::writing_mode::HORIZONTAL_TB,
            direction: libweb_css_parser::css::css_enums::direction::LTR,
            ..Default::default()
        };
        // The original CSS2 normal-block automatic-height branch returns
        // last_line.physical_vertical_end() for inline children without a
        // block interruption. There are no min/max overrides in this profile.
        assert!(!line.has_block_level_box && !line.is_empty);
        cells.set_content_block_size(line.physical_vertical_end());
        assert_eq!(cells.content_block_size(), px(24.0));
        assert_eq!(line.physical_horizontal_extent(), inline_length);
        assert!(!state.has_open_top_margin_group());
        state.add_margin_of_box(cells.margin_top(), false);
        let border_start = flow_position + state.pending_margin_for_next_box();
        let content = FfiCssPixelPoint {
            x: cells.margin_left() + cells.border_box_left(false),
            y: border_start + cells.border_box_top(false),
        };
        let physical = physical_offset(
            content,
            Frame::PHYSICAL,
            cells.box_sides().content_size,
            parent,
        );
        let x = physical.x - cells.border_box_left(false);
        let y = physical.y - cells.border_box_top(false);
        let w = cells.border_box_inline_size(false);
        let h = cells.border_box_block_size(false);
        assert_eq!(
            (x, y, w, h),
            if index == 0 {
                (px(6.0), px(1.0), px(83.0), px(27.0))
            } else {
                (px(20.0), px(29.0), px(83.0), px(27.0))
            }
        );
        assert_eq!(cells.border_box_top(false), px(2.0));
        // BoxMetricCells includes padding in border_box_*; the actual top
        // border width comes from the independently retained border style.
        assert_eq!(view.border_top_width(), px(1.0));
        placed.push(crate::replay_probe::IntegratedTextBox {
            border: libgfx_rust::IntRect::new(x.to_int(), y.to_int(), w.to_int(), h.to_int()),
            top_border: view.border_top_width().to_int(),
            border_color: view.border_top_color(),
            background: view.background_color(),
            foreground: view.current_color(),
            glyphs,
            line,
            content: physical,
        });
        flow_position = physical.y + cells.content_block_size() + cells.border_box_bottom(false);
        state.collapse_margins_after_block_level_box(
            None,
            false,
            false,
            cells.margin_bottom(),
            false,
        );
    }
    assert_eq!(flow_position, px(56.0));
    crate::replay_probe::paint_integrated_text_flow(&placed);
    drop(placed);
    libgfx_rust::text_layout::clear_shaping_cache();
}

// Narrow printable-ASCII, single-font, normal-wrap profile. Visible text
// offsets map 1:1 to the DOM except the actual trimmed break space. Break
// opportunities are the original ASCII chunker predicates; the nonempty
// line fit test is the original AvailableSize::pixels_greater_than.
fn native_text_layout(
    style: &StyleGroups,
    text: &[u16],
    node: usize,
    text_node: usize,
    inline_size: libweb_css_parser::css::css_pixels::CssPixels,
) -> (
    Vec<crate::layout::line_records::LineRecord>,
    Vec<crate::layout::line_records::FragmentRecord>,
) {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::{
        ascii_breaks::{ascii_line_break_at, ascii_line_break_at_whitespace_or_text_edge},
        geometry::AvailableSize,
        line_glyphs::{ItemGlyphRun, TextLayoutBounds, TrailingWhitespace, inline_advance},
        line_records::{FragmentRecord, GlyphRunRecord, LineRecord},
    };
    use libcompositing_rust::node_slot_id::NodeSlotId;
    use libgfx_rust::text_layout::{ShapingLanguage, TextType, shape_text};
    use libweb_css_parser::css::css_pixels::{CssPixelRect, CssPixels};
    let px = CssPixels::nearest_value_for;
    assert!(!text.is_empty() && text.iter().all(|&c| (0x20..=0x7e).contains(&c)));
    // This profile accepts already-collapsed ASCII text only.
    assert!(text[0] != 32 && text[text.len() - 1] != 32);
    assert!(!text.windows(2).any(|pair| pair == [32, 32]));
    let view = ComputedValuesView::of(style);
    use libweb_css_parser::css::{computed_values::StyleBitField as Field, css_enums::keyword};
    for (field, value) in [
        (Field::TextWrapMode, keyword::WRAP),
        (Field::WordBreak, keyword::NORMAL),
        (Field::WhiteSpaceCollapse, keyword::COLLAPSE),
    ] {
        assert_eq!(style.style_bits().get(field), field.code_of(value).unwrap());
    }

    let font = view.first_available_font();
    let language = ShapingLanguage::default();
    let available = AvailableSize::definite(inline_size);
    let shape = |range: std::ops::Range<usize>| {
        shape_text(&font, &text[range], TextType::Ltr, 0.0, 0.0, 0.0, language)
    };
    let boundaries: Vec<_> = (1..=text.len())
        .filter(|&i| {
            ascii_line_break_at(text, i)
                .or_else(|| ascii_line_break_at_whitespace_or_text_edge(text, i))
                .expect("printable ASCII line-break profile")
        })
        .collect();
    assert_eq!(boundaries.last(), Some(&text.len()));
    // Greedy restricted normal-flow line adapter, independent of the full
    // arena: no floats, hyphenation, bidi, or break-inside-word support.
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut last_fit = None;
        for &end in boundaries.iter().filter(|&&end| end > start) {
            let mut visible = end;
            while visible > start && text[visible - 1] == u16::from(b' ') {
                visible -= 1;
            }
            let candidate = shape(start..visible);
            let advance = inline_advance(
                px(0.0),
                px(0.0),
                px(f64::from(candidate.width())),
                px(0.0),
                px(0.0),
            );
            if available.pixels_greater_than(advance) {
                // The upstream nonempty-line decision breaks before the
                // following item. Unbreakable overflow is not admitted.
                assert!(last_fit.is_some(), "word wider than restricted line");
                break;
            }
            last_fit = Some((visible, end));
        }
        let (visible, end) = last_fit.expect("normal wrap requires a fitting item");
        ranges.push((start, visible, end));
        start = end;
    }

    let bounds =
        TextLayoutBounds::with_leading(view.font_ascent(), view.font_descent(), view.line_height());
    let block_length = bounds.ascent + bounds.descent;
    let mut lines = Vec::new();
    let mut fragments = Vec::new();
    // DOM identity offsets in this isolated fixture correspond to the
    // actual parsed slots; no fake layout arena or process-local IPC IDs.
    let node = NodeSlotId::new(u32::try_from(node).unwrap(), 1);
    let text_node = NodeSlotId::new(u32::try_from(text_node).unwrap(), 1);
    let line_count = ranges.len();
    for (i, (start, visible, end)) in ranges.into_iter().enumerate() {
        let shaped = shape(start..visible);
        let width = shaped.width();
        let trailing = shape(start..end);
        let trailing_width = trailing.trailing_whitespace_advance();
        assert_eq!(
            trailing.trailing_whitespace_length_in_code_units(),
            end - visible
        );
        let glyphs = ItemGlyphRun {
            glyphs: std::borrow::Cow::Owned(shaped.into_glyphs()),
            font: &font,
            language,
            text_type: TextType::Ltr as u8,
            width,
            is_upright: false,
        }
        .into_glyph_data();
        let run = GlyphRunRecord::of(glyphs.glyphs.clone(), &glyphs);
        // Real upstream cluster/caret geometry survives the shaping input.
        let geometry = run.cluster_geometry();
        assert_eq!(geometry.x_for_offset(0, true), Some(0.0));
        assert!((geometry.end_x(visible - start) - width).abs() < 0.03);
        assert_eq!(
            geometry.offset_for_x(1.0, visible - start, |j| Some(j + 1)),
            0
        );
        let inline = px(f64::from(width));
        let block = block_length * i;
        let writing_mode = libweb_css_parser::css::css_enums::writing_mode::HORIZONTAL_TB;
        let direction = libweb_css_parser::css::css_enums::direction::LTR;
        use crate::layout::text_alignment::{aligned_line_start, line_text_align};
        use libweb_css_parser::css::css_enums::text_align;
        let align = line_text_align(view, i + 1 == line_count);
        assert!(
            matches!(
                align,
                text_align::START
                    | text_align::END
                    | text_align::LEFT
                    | text_align::RIGHT
                    | text_align::CENTER
            ),
            "restricted no-justification text profile"
        );
        let inline_start = aligned_line_start(available, inline, px(0.0), direction, align);
        let line = LineRecord {
            rect: CssPixelRect::new(inline_start, block, inline, block_length).into(),
            first_fragment: i as u32,
            fragment_count: 1,
            is_empty: false,
            horizontal_extent: inline,
            inline_length: inline,
            block_length,
            block_start: block,
            block_end: block + block_length,
            baseline: bounds.ascent,
            direction,
            writing_mode,
            ..Default::default()
        };
        let fragment = FragmentRecord {
            layout_node: text_node,
            style_source: node,
            start: start as u32,
            length_in_code_units: (visible - start) as u32,
            inline_offset: inline_start,
            block_offset: block,
            relpos_delta: Default::default(),
            inline_length: inline,
            block_length,
            border_box_block_start: block,
            baseline: bounds.ascent,
            accumulated_vertical_shift: px(0.0),
            direction,
            writing_mode,
            is_block_ellipsis: false,
            is_text_overflow_ellipsis: false,
            is_atomic_inline: false,
            white_space_collapse: libweb_css_parser::css::css_enums::white_space_collapse::COLLAPSE,
            content_baselines: None,
            line_index: i as u32,
            dom_start_offset_in_node: start as u32,
            dom_end_offset_in_node: visible as u32,
            dom_end_offset_with_trailing_whitespace: end as u32,
            trimmed_trailing_whitespace: TrailingWhitespace {
                length_in_code_units: (end - visible) as u32,
                inline_size: px(f64::from(trailing_width)),
                ascii_inline_size: px(f64::from(trailing.trailing_ascii_whitespace_advance())),
            },
            glyph_run: Some(run),
        };
        assert_eq!(fragment.start(), start);
        assert_eq!(fragment.length_in_code_units(), visible - start);
        assert_eq!(fragment.dom_end_offset_with_trailing_whitespace(), end);
        assert_eq!(fragment.offset(), (inline_start, block));
        assert_eq!(fragment.physical_vertical_extent(), block_length);
        lines.push(line);
        fragments.push(fragment);
    }
    (lines, fragments)
}

fn verify_native_wrapped_flow(style: &StyleGroups, text: &[u16], node: usize, text_node: usize) {
    use crate::css::computed_value_views::ComputedValuesView;
    use crate::layout::used_values::{BoxMetricCells, native_cells_before_sizing};
    use libweb_css_parser::css::css_pixels::{CssPixels, FfiCssPixelPoint};
    let px = CssPixels::nearest_value_for;
    let view = ComputedValuesView::of(style);
    assert!(view.height().is_auto() && view.min_height().is_auto() && view.max_height().is_none());
    let mut cells = native_cells_before_sizing(view, Some(px(120.0)), Some(px(61.0)));
    cells.resolve_box_model(&view, px(120.0));
    assert!(cells.has_definite_inline_size && !cells.has_definite_block_size);
    let (lines, fragments) =
        native_text_layout(style, text, node, text_node, cells.content_inline_size());
    assert_eq!(
        fragments
            .iter()
            .map(|f| (
                f.start(),
                f.start() + f.length_in_code_units(),
                f.dom_end_offset_with_trailing_whitespace()
            ))
            .collect::<Vec<_>>(),
        [(0, 5, 6), (6, 11, 11)]
    );
    cells.set_content_block_size(lines.last().unwrap().physical_vertical_end());
    assert_eq!(cells.content_block_size(), px(48.0));
    let border = libgfx_rust::IntRect::new(
        cells.margin_left().to_int(),
        cells.margin_top().to_int(),
        cells.border_box_inline_size(false).to_int(),
        cells.border_box_block_size(false).to_int(),
    );
    assert_eq!(border, libgfx_rust::IntRect::new(8, 4, 84, 51));
    let content = FfiCssPixelPoint {
        x: cells.margin_left() + cells.border_box_left(false),
        y: cells.margin_top() + cells.border_box_top(false),
    };
    crate::replay_probe::paint_wrapped_text_flow(
        border,
        content,
        &fragments,
        view.border_top_color(),
        view.background_color(),
        view.current_color(),
    );
    drop(fragments);
    libgfx_rust::text_layout::clear_shaping_cache();
}

fn verify_native_style_writer(values: [&RetainedStyleValueData; 6]) {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use libweb_css_parser::css::property_metadata::property_id as p;
    let defaults = DefaultGroups::default();
    with_default_seed(&defaults, |seed| {
        let properties =
            [p::WIDTH, p::MIN_WIDTH, p::MAX_WIDTH, p::HEIGHT, p::MIN_HEIGHT, p::MAX_HEIGHT];
        let mut writer = GroupValuesWriter::seeded_for_child(
            seed,
            seed,
            std::iter::empty(),
            LonghandTableFlags::empty(),
            0,
        );
        for (property, value) in properties.into_iter().zip(values) {
            writer.set(property, value.clone());
        }
        let (written, ..) = writer.finish(&[seed]);
        let assembled = written.into_groups();
        for (property, expected) in properties.into_iter().zip(values) {
            assert!(assembled.value(property).data() == expected.data());
        }
        // Crucially, the actual typed writer retains the fit-content()
        // wrapper rather than reading back the inner typed size argument.
        assert!(matches!(assembled.value(p::MIN_HEIGHT).data(), StyleValueData::Function(_)));
        let group = assembled.group(StyleGroupIndex::new(group_index::SIZING));
        assert!(group.group_values()[TYPED_VALUES_SLOT].optional_data().is_some());
        assert_eq!(
            assembled.shared_group_mask(defaults.groups()),
            ((1 << group_index::COUNT) - 1) & !(1 << group_index::SIZING)
        );
        let inherited = GroupValueFacts::empty();
        let parent = GroupSeed::new(&assembled, &inherited);
        let mut restored = GroupValuesWriter::seeded_for_child(
            parent,
            parent,
            std::iter::empty(),
            LonghandTableFlags::empty(),
            0,
        );
        restored.set(
            p::MIN_HEIGHT,
            RetainedStyleValueData::shared_keyword(crate::css::css_enums::keyword::AUTO).clone(),
        );
        restored.set(p::MIN_HEIGHT, values[4].clone());
        let (restored, ..) = restored.finish(&[parent]);
        assert!(restored.hold_the_seed(group_index::SIZING, group.as_ptr()));
    });
    println!(
        "r9 actual GroupValuesWriter: parsed typed values, fit-content sentinel and restored seed ok"
    );
}

// Construct real computed longhands and run the upstream descriptor gather
// and specialized effect builder, not the fixture's direct field mapping.
fn verify_native_descriptor_effects(
    primary: &[(u16, RetainedStyleValueData); 7],
    alternate: &[(u16, RetainedStyleValueData); 7],
    input: &ColorResolutionInput,
    expected: &EffectsValues,
    expected_alt: &EffectsValues,
) -> HeldGroup {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use crate::css::table_group_builder::LonghandSource;
    let defaults = DefaultGroups::default();
    let group = group_index::EFFECTS;
    let shares =
        GroupShares { parent: None, default: defaults.groups().group(StyleGroupIndex::new(group)) };
    let published = with_default_seed(&defaults, |seed| {
        let build = |entries: &[(u16, RetainedStyleValueData); 7], shares| {
            let mut writer = GroupValuesWriter::seeded_for_child(
                seed,
                seed,
                std::iter::empty(),
                LonghandTableFlags::empty(),
                0,
            );
            for (property, value) in entries {
                writer.set(*property, value.clone());
            }
            let (written, ..) = writer.finish(&[seed]);
            let source = LonghandSource::Values {
                values: &written,
                reads: Some(GroupValueLayout::get().reads_of(group)),
            };
            for (property, value) in entries {
                assert!(source.handle(*property).data() == value.data());
            }
            let pointer = build_native_effects_group(&source, input, 0, shares);
            assert!(!pointer.is_null());
            // SAFETY: upstream group builder gives the caller one live reference.
            unsafe { HeldGroup::adopt(group, pointer) }
        };
        let original = build(primary, shares);
        let original_ref = unsafe { GroupPayloadRef::new(group, original.as_ptr()).unwrap() };
        assert!(original_ref.values::<EffectsValues>() == expected);
        let shared = build(primary, GroupShares { parent: Some(original_ref), ..shares });
        assert_eq!(shared.as_ptr(), original.as_ptr());
        let other = build(alternate, shares);
        let other_ref = unsafe { GroupPayloadRef::new(group, other.as_ptr()).unwrap() };
        assert!(other_ref.values::<EffectsValues>() == expected_alt);
        assert_ne!(original.as_ptr(), other.as_ptr());
        original
    });
    println!(
        "r9 actual descriptor GroupBuilder: real computed effects, masks and parent sharing ok"
    );
    published
}

// All admitted longhands enter the genuine computed group writer, and the
// existing descriptor paths may only read values named by their upstream mask.
fn native_retained_group<'a>(
    group: usize,
    entries: &[(u16, RetainedStyleValueData)],
    input: &ColorResolutionInput,
    shares: GroupShares<'a>,
    builder: impl FnOnce(
        &crate::css::table_group_builder::LonghandSource<'_>,
        &ColorResolutionInput,
        u8,
        GroupShares<'a>,
    ) -> *const c_void,
) -> HeldGroup {
    try_native_retained_group(group, entries, input, shares, builder).expect("native computed group accepted")
}

fn try_native_retained_group<'a>(
    group: usize,
    entries: &[(u16, RetainedStyleValueData)],
    input: &ColorResolutionInput,
    shares: GroupShares<'a>,
    builder: impl FnOnce(
        &crate::css::table_group_builder::LonghandSource<'_>,
        &ColorResolutionInput,
        u8,
        GroupShares<'a>,
    ) -> *const c_void,
) -> Option<HeldGroup> {
    native_retained_group_with_facts(group, entries, input, shares, None, builder)
}

fn native_retained_group_with_facts<'a>(
    group: usize,
    entries: &[(u16, RetainedStyleValueData)],
    input: &ColorResolutionInput,
    shares: GroupShares<'a>,
    facts: Option<(bool, u8, u8)>,
    builder: impl FnOnce(
        &crate::css::table_group_builder::LonghandSource<'_>,
        &ColorResolutionInput,
        u8,
        GroupShares<'a>,
    ) -> *const c_void,
) -> Option<HeldGroup> {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use crate::css::table_group_builder::LonghandSource;
    let defaults = DefaultGroups::default();
    with_default_seed(&defaults, |seed| {
        let mut writer = GroupValuesWriter::seeded_for_child(
            seed,
            seed,
            std::iter::empty(),
            LonghandTableFlags::empty(),
            0,
        );
        for (property, value) in entries {
            writer.set(*property, value.clone());
        }
        if let Some((disabled, sides, scheme)) = facts {
            writer.set_native_appearance_disabled(disabled);
            writer.set_user_agent_margin_sides(sides);
            writer.set_effective_color_scheme(i16::from(scheme));
        }
        let (written, ..) = writer.finish(&[seed]);
        let source = LonghandSource::Values {
            values: &written,
            reads: Some(GroupValueLayout::get().reads_of(group)),
        };
        for (property, value) in entries {
            assert!(source.unmapped_handle(*property).data() == value.data());
        }
        let scheme = if facts.is_some() {
            u8::try_from(source.effective_color_scheme()).unwrap()
        } else { 0 };
        let pointer = builder(&source, input, scheme, shares);
        if pointer.is_null() { return None; }
        // SAFETY: the genuine builder returns one live owned group reference.
        Some(unsafe { HeldGroup::adopt(group, pointer) })
    })
}

pub(crate) fn verify_native_border_descriptor(mut entries: Vec<(u16, RetainedStyleValueData)>) {
    use libweb_css_parser::css::{color_resolution::EMPTY_INPUT, css_enums::line_style, css_pixels::CssPixels, property_metadata::property_id as p};
    let group = group_index::BORDER;
    let defaults = DefaultGroups::default();
    let shares = GroupShares { parent: None, default: defaults.groups().group(StyleGroupIndex::new(group)) };
    for field in group_field_descriptors(group) {
        if !entries.iter().any(|(id, _)| *id == field.property_id) {
            let initial = super::style_compute::initial_value_handle(field.property_id);
            assert!(initial.optional_data().is_some());
            entries.push((field.property_id, initial.clone()));
        }
    }
    let radius = entries.iter_mut().find(|(id, _)| *id == p::BORDER_TOP_LEFT_RADIUS).unwrap();
    let witness = StyleValueArc::new(radius.1.data().clone());
    radius.1 = RetainedStyleValueData::from_arc(witness.clone());
    let owned = native_retained_group(group, &entries, &EMPTY_INPUT, shares, build_border_group);
    let borrow = |owned: &HeldGroup| {
        // SAFETY: owned retains the registered border payload.
        unsafe { GroupPayloadRef::new(group, owned.as_ptr()).unwrap() }
    };
    let view = borrow(&owned);
    let payload = view.values::<BorderValues>();
    assert_eq!(payload.border_left.line_style, line_style::DASHED);
    assert_eq!(payload.border_left.width, CssPixels::from_integer(7));
    assert_eq!(payload.border_left.color.resolve(0xff000000), 0xff123456);
    assert_eq!(payload.border_top.line_style, line_style::SOLID);
    assert_eq!(payload.border_top.width, CssPixels::from_integer(3));
    assert_eq!(payload.border_top.color.resolve(0xff112233), 0xff112233);
    assert_eq!(payload.border_right.line_style, line_style::NONE);
    assert_eq!(payload.border_bottom.line_style, line_style::HIDDEN);
    assert_eq!(payload.border_right.width, CssPixels::default());
    assert_eq!(payload.border_bottom.width, CssPixels::default());
    assert_eq!(payload.border_right_computed_width, CssPixels::from_integer(9));
    assert_eq!(payload.border_bottom_computed_width, CssPixels::from_integer(11));
    assert!(payload.has_noninitial_border_radii);
    assert_eq!(payload.corner_top_left_shape, 2.0);
    assert_eq!(payload.corner_bottom_right_shape, 1.0);
    assert!(payload.border_top_left_radius.data() == Some(&witness));
    let shared = native_retained_group(group, &entries, &EMPTY_INPUT,
        GroupShares { parent: Some(view), ..shares }, build_border_group);
    assert_eq!(shared.as_ptr(), owned.as_ptr());
    drop(owned);
    drop(entries);
    assert!(!StyleValueArc::is_unique(&witness));
    drop(shared);
    assert!(StyleValueArc::is_unique(&witness));
    println!("r9 actual border table builder: computed and used widths, radii and sharing ok");
}

pub(crate) fn verify_native_background_descriptor(values: [(u16, RetainedStyleValueData); 10]) {
    use libweb_css_parser::css::{
        color_resolution::EMPTY_INPUT, css_enums::background_box,
        property_metadata::property_id as p,
    };
    let group = group_index::BACKGROUND;
    let defaults = DefaultGroups::default();
    let shares =
        GroupShares { parent: None, default: defaults.groups().group(StyleGroupIndex::new(group)) };
    let mut values = values;
    let witness = StyleValueArc::new(values[1].1.data().clone());
    values[1].1 = RetainedStyleValueData::from_arc(witness.clone());
    let first = native_retained_group(group, &values, &EMPTY_INPUT, shares, build_background_group);
    // SAFETY: first owns the group allocation for the whole borrow.
    let view = unsafe { GroupPayloadRef::new(group, first.as_ptr()).unwrap() };
    let actual = view.values::<BackgroundValues>();
    assert_eq!(actual.background_color.resolve(0xff00_0000), 0xff34_5678);
    // Three image layers repeat the two clip values; the final layer uses
    // the first clip (not the last specified clip).
    assert_eq!(actual.background_color_clip, background_box::CONTENT_BOX);
    let handles = [
        (p::BACKGROUND_COLOR, &actual.background_color_style_value),
        (p::BACKGROUND_IMAGE, &actual.background_image),
        (p::BACKGROUND_ATTACHMENT, &actual.background_attachment),
        (p::BACKGROUND_BLEND_MODE, &actual.background_blend_mode),
        (p::BACKGROUND_CLIP, &actual.background_clip),
        (p::BACKGROUND_ORIGIN, &actual.background_origin),
        (p::BACKGROUND_POSITION_X, &actual.background_position_x),
        (p::BACKGROUND_POSITION_Y, &actual.background_position_y),
        (p::BACKGROUND_REPEAT, &actual.background_repeat),
        (p::BACKGROUND_SIZE, &actual.background_size),
    ];
    for (id, handle) in handles {
        let expected = &values.iter().find(|(property, _)| *property == id).unwrap().1;
        assert!(handle.data() == Some(expected.data()));
    }
    let shared = native_retained_group(
        group,
        &values,
        &EMPTY_INPUT,
        GroupShares { parent: Some(view), ..shares },
        build_background_group,
    );
    assert_eq!(shared.as_ptr(), first.as_ptr());
    drop(first);
    drop(values);
    // SAFETY: shared owns the group allocation.
    let view = unsafe { GroupPayloadRef::new(group, shared.as_ptr()).unwrap() };
    assert!(view.values::<BackgroundValues>().background_image.data() == Some(&witness));
    assert!(!StyleValueArc::is_unique(&witness));
    drop(shared);
    assert!(StyleValueArc::is_unique(&witness));
}
