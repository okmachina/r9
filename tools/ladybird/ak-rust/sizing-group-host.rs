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
    factors: [f64; 3],
    ordering: [i32; 2],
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

    drop(copied);
    println!("r9 alignment group native trailing slots: {ALIGNMENT_VALUE_COUNT}");
}
