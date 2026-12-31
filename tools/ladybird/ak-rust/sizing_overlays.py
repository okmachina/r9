"""Exact pinned layout-side computed size representation and reader closure.

This is not the group arena/publication engine. The restricted caller never
admits unresolved anchor, container, or font input.
"""
from hashlib import sha256
from pathlib import Path
from sizing_group_overlays import select as select_group

ROOT = Path("Libraries/LibWeb/Rust/src/css")
DIGESTS = {
    "computed_value_types.rs": "26a183cd40eed88af2c13e08a302b44cb5556ca5f467ecf1c2d9733db69bbf4a",
    "table_group_builder.rs": "f6d3acc37954e08bcd8af49c0cdd9e82252a72f4a822e26f8acebfb0af9d3702",
    "computed_values.rs": "33d62145b6adf8631da43191ef86c79cec2989d913ea3f2323a716f23da76935",
    "computed_value_views.rs": "a0ba3b4150883c7cd79b96dac4156ccaee9563b329a92ab717c1702bdc193a8c",
}

def select(source):
    originals = {}
    for name, digest in DIGESTS.items():
        path = source / ROOT / name
        if not path.is_file() or path.is_symlink():
            raise ValueError(f"missing/nonregular computed sizing source: {path}")
        data = path.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"modified pinned computed sizing source: {path}")
        originals[name] = data.decode()
    def between(name, start, end):
        text = originals[name]
        a = text.index(start)
        b = text.index(end, a + len(start))
        return text[a:b]
    types = originals["computed_value_types.rs"]
    header = types.split("/// The computed forms", 1)[0]
    ownership = "computed_values.rs"
    values = (
        header + "use super::computed_value_types::{ComputedSize, ComputedSizeKind, ComputedStyleValueHandle, SizingValues, ComputedLengthPercentageOrAuto, ComputedLengthBox, SurroundValues, BoxValues, ComputedAspectRatio, ComputedVerticalAlign, ComputedContainIntrinsicSize, InheritedSetValues, AlignmentValues, ComputedFlexBasis, ComputedGap, BorderValues, BackgroundValues, InheritedListTableValues, InheritedUIValues, ComputedColorOrAuto, ComputedCursor, RetainedComputedCursorList, ContentValues, AnchorValues, ComputedPositionTryFallback, RetainedPositionAreaList, RetainedPositionTryFallbackList, TextResetValues, RetainedTextDecorationLineList, MaskValues, StyleColor, text_decoration_thickness_kind, SVGResetValues, MiscInteractionValues, RetainedWillChangePropertyList, MiscLayoutValues, ComputedOverflowClipMargin, ComputedOverflowClipMarginSide, ComputedGapRules};\n"
        "use super::computed_value_views::InlineLengthPercentage;\n"
        "use libweb_css_parser::css::retained_fly_string::{RetainedUtf16FlyString, RetainedUtf16FlyStringList};\n"
        "use super::style_value::{FunctionPayload, RetainedStyleValueData, StyleValueData, retained_list, ContentPayload, CounterDefinitionsPayload};\n"
        "use libweb_css_parser::css::style_value_arc::StyleValueArc;\n\n"
        + between(ownership, "impl ComputedStyleValueHandle {", "impl Clone for ComputedLengthPercentageOrAuto {")
        + between(ownership, "impl ComputedSize {\n    /// The computed value this size holds", "impl ComputedFlexBasis {")
        + between(ownership, "impl ComputedFlexBasis {", "/// A handle to the calculated style value wrapping")
        + between(ownership, "/// A handle to the calculated style value wrapping", "impl ComputedAspectRatio {")
        + between(ownership, "impl Clone for ComputedLengthPercentageOrAuto {", "macro_rules! impl_computed_payload_clone_and_eq")
        + between(ownership, "impl Clone for SurroundValues {", "retained_list!(RetainedTextDecorationLineList")
        + between(ownership, "retained_list!(RetainedTextDecorationLineList", "retained_list!(RetainedComputedFilterOperationList")
        + between(ownership, "retained_list!(RetainedWillChangePropertyList", "retained_list!(\n    RetainedComputedShadowList")
        + between(ownership, "impl ComputedAspectRatio {", "impl SVGResetValues {")
        + between(ownership, "macro_rules! impl_computed_payload_clone_and_eq {", "impl Clone for SurroundValues {")
        + between(ownership, "impl_computed_payload_clone_and_eq!(BorderValues {", "impl_computed_payload_clone_and_eq!(MiscInteractionValues {")
        + between(ownership, "/// The values of a style group's payload that layout reads.", "fn implicit_will_change_layout_inputs_equal(")
        + between(ownership, "impl MaskValues {", "impl ContentValues {")
        + between(ownership, "impl SVGResetValues {", "impl TransformValues {")
        + between(ownership, "impl MiscInteractionValues {", "impl FontValues {")
        + between(ownership, "impl_computed_payload_clone_and_eq!(MiscInteractionValues {", "impl Clone for FontValues {")
        + between(ownership, "fn implicit_will_change_layout_inputs_equal(", "macro_rules! impl_style_group_read_whole_by_layout")
        + between(ownership, "macro_rules! impl_style_group_read_whole_by_layout", "impl_style_group_read_whole_by_layout!(")
        + "impl_style_group_read_whole_by_layout!(SVGResetValues);\n"
        + between(ownership, "/// Builds the complete text-decoration reset group", "/// Builds the complete surround group")
        + between(ownership, "macro_rules! impl_style_group_unread_by_layout", "/// Both payloads must be live payloads of the group's type.")
        + between(ownership, "impl ContentValues {", "/// https://drafts.csswg.org/css-fonts/#first-available-font")
        + between(ownership, "impl AnchorValues {", "impl InheritedUIValues {")
        + between(ownership, "retained_list!(RetainedPositionAreaList, u8);", "impl_computed_payload_clone_and_eq!(EffectsValues {")
        + between(ownership, "impl InheritedUIValues {", "impl InheritedSVGValues {")
        + between(ownership, "impl InheritedListTableValues {", "impl ComputedOverflowClipMarginSide {")
        + between(ownership, "impl ComputedOverflowClipMarginSide {", "impl MiscInteractionValues {")
        + between(ownership, "retained_list!(RetainedComputedCursorList, ComputedCursor);", "retained_list!(RetainedComputedSvgDashList")
        + between(ownership, "impl_computed_payload_clone_and_eq!(InheritedUIValues {", "retained_list!(RetainedComputedResolvedTransformList")
        + between(ownership, "/// The codes of one word of bits a style holds beside its groups, by field.", "/// Where one longhand's computed value lives:")
    )
    builder = "table_group_builder.rs"
    anchor = between(builder, "    let custom_idents = |property| {", "    builder.finish_with(|payload: &mut AnchorValues| *payload = built, parent)")
    assert anchor.count("    let built = AnchorValues {") == 1 and anchor.endswith("    };\n")
    anchor = anchor.replace("    let built = AnchorValues {", "    AnchorValues {").removesuffix("    };\n") + "    }\n"
    content = between(builder, "            let retained = |property| ComputedStyleValueHandle::from_retained(values.handle(property));\n            payload.content", "        },\n        parent,")
    mask = between(builder, "            payload.mask_image = retained(property_id::MASK_IMAGE);", "        },\n        parent,")
    text_reset = between(builder, "    let mut text_decoration_lines: Vec<u8> = Vec::new();", "/// The C++ PositionArea codes")
    svg = between(builder, "    let color = |property: u16| {\n        style_color(", "/// The name table, name-index spans")
    assert svg.count("    let built = SVGResetValues {") == 1
    svg = svg.replace("    let built = SVGResetValues {", "    SVGResetValues {").replace("    };\n    build_svg_reset_group_payload(group_index::SVG_RESET, built, parent)", "    }")
    misc = between(builder, "    let Some(StyleValueData::ScrollbarGutter {", "    builder.finish_with(\n        |payload: &mut MiscInteractionValues|")
    misc_fields = between(builder, "            let retained = |property| ComputedStyleValueHandle::from_retained(values.handle(property));\n            payload.scroll_margin", "        },\n        parent,")
    # The generic descriptor path is not staged. Project its exact enum field
    # mappings to the restricted fixture, rather than transcribing the mappings.
    import re
    desc = between(ownership, "group_index::MISC_INTERACTION => fields! { MiscInteractionValues:", "group_index::INHERITED_TEXT => fields!")
    enum_fields = re.findall(r"([A-Z_]+) @ ([a-z_]+) => EnumKeyword\(enums::([a-z_]+)\)", desc)
    assert len(enum_fields) == 6
    misc_enums = "".join(
        f"    payload.{field} = required_keyword_code(values, property_id::{prop}, crate::css::css_enums::{convert});\n"
        for prop, field, convert in enum_fields
    )
    # Only the fixture's longhand lookup and publication wrapper differ.
    # Preserve the upstream field mappings, keyword dispatch and nested fallback extraction.
    values += (
        "\nuse libweb_css_parser::css::{css_enums::keyword, property_metadata::property_id};\n"
        + between(builder, "fn keyword_of(data: &StyleValueData)", "fn border_radius_is_initial")
        + between(builder, "/// The C++ StyleValueList::Separator::Comma discriminant", "/// Builds the complete text reset group")
        + between(builder, "/// The C++ PositionArea codes", "/// Builds the complete anchor-positioning payload in Rust.")
        + "fn build_anchor_fixture(values: &FixtureLonghands<'_>) -> AnchorValues {\n"
        + anchor + "}\n"
        + "fn fill_content_fixture(values: &FixtureLonghands<'_>, payload: &mut ContentValues) {\n"
        + content + "}\n"
        + "\nuse libweb_css_parser::css::color_resolution::{ColorResolutionInput, Rgba, to_color};\n"
        + between(builder, "/// The C++ Color::value() bit layout.", "/// The groups that hold plain")
        + between(builder, "/// The computed color `data` is, as a group holds it:", "/// Resolve a computed color")
        + "fn fill_mask_fixture(values: &FixtureLonghands<'_>, payload: &mut MaskValues) {\n    let retained = |property| ComputedStyleValueHandle::from_retained(values.handle(property));\n"
        + mask + "}\n"
        + "fn build_text_reset_fixture(values: &FixtureLonghands<'_>, input: &ColorResolutionInput, parent: GroupShares<'_>) -> *const c_void {\n"
        + text_reset
        + between(builder, "/// The keyword code of a slot that must hold an enum keyword.", "/// The resolved integer of an integer-or-calc slot").replace("&LonghandSource", "&FixtureLonghands<'_>")
        + between(builder, "/// The number inside a normalized opacity or a superellipse corner shape.", "/// Build a group whose descriptors account for all its fields.")
        + "fn build_svg_reset_fixture(values: &FixtureLonghands<'_>, input: &ColorResolutionInput) -> SVGResetValues {\n"
        + svg
        + "fn fill_misc_interaction_fixture(values: &FixtureLonghands<'_>, implicit_will_change: &[u16], payload: &mut MiscInteractionValues) {\n"
        + misc + misc_enums + misc_fields + "}\n"
    )
    views = (
        header + "use super::computed_value_types::{ComputedSize, ComputedSizeKind, ComputedStyleValueHandle, ComputedLengthPercentageOrAuto, ComputedGap};\n"
        "use super::css_pixels::CssPixels;\n"
        "use super::style_value::{CalculatedPayload, StyleValueData};\n"
        "use std::ffi::c_void;\n\n"
        + between("computed_value_views.rs", "pub(crate) fn resolve_calc_to_px_without_rounding", "struct SyncComputedSize(")
    )
    return {
        Path("sizing_profile.rs"): Path(__file__).with_name("sizing-profile.rs").read_bytes(),
        Path("computed_value_types.rs"): (types[:types.index("/// Canonical generated-content and counter values.")] + between("computed_value_types.rs", "/// The mask computed values.", "/// Canonical inherited font values") + between("computed_value_types.rs", "/// Layout of the non-inherited SVG geometry and painting properties.", "/// One transform function lowered for paint.") + between("computed_value_types.rs", "/// One physical overflow-clip-margin side.", "/// The non-inherited values of how a box scrolls") + between("computed_value_types.rs", "/// The non-inherited values of how a box scrolls", "/// A computed text-indent value") + between("computed_value_types.rs", "/// Canonical generated-content and counter values.", "/// Canonical inherited list and table values.") + between("computed_value_types.rs", "#[repr(C)]\npub struct RetainedPositionAreaList", "/// A computed caret-color or accent-color") + between("computed_value_types.rs", "/// Canonical inherited list and table values.", "/// One physical overflow-clip-margin side.") + between("computed_value_types.rs", "/// A computed caret-color or accent-color", "pub const SVG_PAINT_NONE")).encode(),
        Path("computed_values.rs"): (values + select_group(originals[ownership])).encode(),
        Path("computed_value_views.rs"): views.encode(),
    }

def stage(source, out):
    for path, data in select(source).items():
        (out / path).write_bytes(data)
