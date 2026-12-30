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
    assert_eq!(physical.len(), SIZING_TYPED_LONGHANDS.len());
    for (property, group, offset, index) in SIZING_TYPED_LONGHANDS {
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
