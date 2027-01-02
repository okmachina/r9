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
    "style_compute.rs": "658bffbca8fa5ffff98f0bb49c03fae968e1171b62efbac54624f03f29d2c1df",
    "computed_values.rs": "33d62145b6adf8631da43191ef86c79cec2989d913ea3f2323a716f23da76935",
    "computed_value_views.rs": "a0ba3b4150883c7cd79b96dac4156ccaee9563b329a92ab717c1702bdc193a8c",
    "computed_longhand_table.rs": "0ecc7f26b202ba6bed96d045024288bef1c861ac7bf318c0e4045b788f2ac2c6",
    "custom_properties.rs": "b1ee9e93da7dc9751af3b09f61e62149d60bb04e48049db4e3155531ac6bdc44",
    "style/custom_property_cascade.rs": "a7cad29bbf95ec6dd0f33ab81f86d5ca64e6aa7c15e6a28f856f7b21ce13129d",
    "style/pipeline/records.rs": "5824e51fd0bce71a288c27c8f513cd2a8d075dc5b3ddcc0b47f2173fb47714de",
    "style/animations.rs": "fe93be75d07bb192b4fbaacb6184ca7de380d5045b1023313eba7f269f28dee0",
    "style/input_types.rs": "5e9248b54550632a7297ccef6065f2c0ae76432ee094db66f191706b3b902263",
    "style/tree.rs": "715e4cdf53f7246b77c5d2dedd5c6a359f5852c54b2e64f46b28da96a72544fb",
    "style/pipeline/rule_store/identities.rs": "9873f93bf85e0351d5c53740d0ad9608090d014d88aa780a6a216b3ab245b030",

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
        header + "use super::computed_value_types::{ComputedSize, ComputedSizeKind, ComputedStyleValueHandle, SizingValues, ComputedLengthPercentageOrAuto, ComputedLengthBox, SurroundValues, BoxValues, ComputedAspectRatio, ComputedVerticalAlign, ComputedContainIntrinsicSize, InheritedSetValues, AlignmentValues, ComputedFlexBasis, ComputedGap, BorderValues, BackgroundValues, InheritedListTableValues, InheritedUIValues, ComputedColorOrAuto, ComputedCursor, ComputedScrollbarColor, RetainedComputedCursorList, ContentValues, AnchorValues, ComputedPositionTryFallback, RetainedPositionAreaList, RetainedPositionTryFallbackList, TextResetValues, RetainedTextDecorationLineList, MaskValues, StyleColor, text_decoration_thickness_kind, SVGResetValues, MiscInteractionValues, RetainedWillChangePropertyList, MiscLayoutValues, ComputedOverflowClipMargin, ComputedOverflowClipMarginSide, ComputedGapRules, InheritedSVGValues, InheritedTextValues, ComputedSvgPaint, ComputedSvgDash, RetainedComputedSvgDashList, ComputedShadow, RetainedComputedShadowList, ComputedTextIndent, ComputedTextBoxEdge, ComputedTextUnderlinePosition, ComputedTextUnderlineOffset, SVG_PAINT_NONE, SVG_PAINT_COLOR, SVG_PAINT_URL, EffectsValues, AnimationValues, ComputedFilterOperation, RetainedComputedFilterOperationList, ComputedFilter, ComputedClipEdge, ComputedResolvedTransform, RetainedComputedResolvedTransformList, TransformValues, GridValues, ComputedGridTrackBreadth, ComputedGridTrackEntry, ComputedGridTrackEntryKind, ComputedGridTrackList, ComputedGridPlacement, ComputedGridPlacementKind, ComputedGridArea, RetainedGridTrackEntryList, RetainedGridNameIndexList, RetainedGridAreaList, GRID_NO_INDEX, FontValues, InheritedBits, ResetBits, StyleBits};\n"
        "use super::computed_value_views::InlineLengthPercentage;\n"
        "use libweb_css_parser::css::retained_fly_string::{RetainedUtf16FlyString, RetainedUtf16FlyStringList};\n"
        "use super::style_value::{FunctionPayload, RetainedStyleValueData, StyleValueData, retained_list, ContentPayload, CounterDefinitionsPayload, ShadowPayload, RectPayload, CalculatedPayload, TransformationPayload, PositionPayload, GridTrackEntryKind, RetainedGridTrackEntry, GridTrackPlacementPayload, GridTrackSizeListPayload, GridTemplateAreaPayload, ScrollbarColorPayload, ColorSchemePayload, RatioPayload, BorderRadiusPayload};\n"
        "use libweb_css_parser::css::style_value_arc::StyleValueArc;\n\n"
        + between(ownership, "impl ComputedStyleValueHandle {", "impl Clone for ComputedLengthPercentageOrAuto {")
        + between(ownership, "impl ComputedSize {\n    /// The computed value this size holds", "impl ComputedFlexBasis {")
        + between(ownership, "impl ComputedFlexBasis {", "/// A handle to the calculated style value wrapping")
        + between(ownership, "/// A handle to the calculated style value wrapping", "impl ComputedAspectRatio {")
        + between(ownership, "impl Clone for ComputedLengthPercentageOrAuto {", "macro_rules! impl_computed_payload_clone_and_eq")
        + between(ownership, "impl Clone for SurroundValues {", "retained_list!(RetainedTextDecorationLineList")
        + between(ownership, "retained_list!(RetainedTextDecorationLineList", "retained_list!(RetainedWillChangePropertyList")
        + between(ownership, "retained_list!(RetainedWillChangePropertyList", "retained_list!(\n    RetainedComputedShadowList")
        + between(ownership, "impl ComputedAspectRatio {", "impl SVGResetValues {")
        + between(ownership, "macro_rules! impl_computed_payload_clone_and_eq {", "impl Clone for SurroundValues {")
        + between(ownership, "impl_computed_payload_clone_and_eq!(BorderValues {", "impl_computed_payload_clone_and_eq!(MiscInteractionValues {")
        + between(ownership, "/// The values of a style group's payload that layout reads.", "fn implicit_will_change_layout_inputs_equal(")
        + between(ownership, "impl MaskValues {", "impl ContentValues {")
        + between(ownership, "impl SVGResetValues {", "impl TransformValues {")
        + between(ownership, "impl MiscInteractionValues {", "impl FontValues {")
        + between(ownership, "impl FontValues {", "// Layout only needs the position keyword,")
        + between(ownership, "impl Clone for FontValues {", "retained_list!(RetainedPositionAreaList, u8);")
        + between(ownership, "impl_computed_payload_clone_and_eq!(MiscInteractionValues {", "impl Clone for FontValues {")
        + between(ownership, "fn implicit_will_change_layout_inputs_equal(", "macro_rules! impl_style_group_read_whole_by_layout")
        + between(ownership, "macro_rules! impl_style_group_read_whole_by_layout", "impl_style_group_read_whole_by_layout!(")
        + "impl_style_group_read_whole_by_layout!(SVGResetValues, InheritedSVGValues, AnimationValues, TransformValues, GridValues);\n"
        + between(ownership, "/// Builds the complete text-decoration reset group", "/// Builds the complete surround group")
        + between(ownership, "macro_rules! impl_style_group_unread_by_layout", "/// Both payloads must be live payloads of the group's type.")
        + between(ownership, "impl ContentValues {", "/// https://drafts.csswg.org/css-fonts/#first-available-font")
        + between(ownership, "impl AnchorValues {", "impl InheritedUIValues {")
        + between(ownership, "retained_list!(RetainedPositionAreaList, u8);", "impl_computed_payload_clone_and_eq!(InheritedUIValues {")
        + between(ownership, "impl InheritedUIValues {", "impl MaskValues {")
        + between(ownership, "impl TransformValues {", "impl AnchorValues {")
        + between(ownership, "impl InheritedListTableValues {", "impl ComputedOverflowClipMarginSide {")
        + between(ownership, "impl ComputedOverflowClipMarginSide {", "impl MiscInteractionValues {")
        + between(ownership, "retained_list!(\n    RetainedComputedShadowList", "impl_computed_payload_clone_and_eq!(BorderValues {")
        + between(ownership, "impl_computed_payload_clone_and_eq!(InheritedUIValues {", "/// Expands `$body` once per style group")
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
    inherited_svg = between(builder, "    // stroke-dasharray: none", "/// Builds the inherited list group")
    inherited_text = between(builder, "    let text_shadows = lower_shadow_layers", "/// Builds the misc layout group")
    def split_fill(body, typ):
        prefix, fields = body.split(f"    builder.finish_with(\n        |payload: &mut {typ}| {{", 1)
        fields, suffix = fields.split("        },\n        parent,\n    )\n}", 1)
        assert not suffix.strip()
        return prefix, fields
    svg_prefix, svg_fields = split_fill(inherited_svg, "InheritedSVGValues")
    text_prefix, text_fields = split_fill(inherited_text, "InheritedTextValues")
    # Project the exact descriptor field mappings onto the typed fixture.
    # Compound values use the original specialized group builder below.
    def projected_fields(group, typ, following):
        descriptors = between(ownership, f"group_index::{group} => fields! {{ {typ}:", f"group_index::{following} => fields!")
        matches = re.findall(r"([A-Z_]+) @ ([a-z_]+) => ([^,]+),", descriptors)
        code = []
        for prop, field, kind in matches:
            p = f"property_id::{prop}"
            data = f"values.value({p}).unwrap()"
            if kind.startswith("EnumKeyword(enums::"):
                converter = kind.removeprefix("EnumKeyword(enums::").removesuffix(")")
                expr = f"required_keyword_code(values, {p}, crate::css::css_enums::{converter})"
            elif kind == "ResolvedF32":
                expr = f"resolved_wrapped_number({data}).unwrap() as f32"
            elif kind == "F32":
                expr = f"{{ let StyleValueData::Number {{ value }} = {data} else {{ unreachable!() }}; *value as f32 }}"
            elif kind == "RetainedData":
                expr = f"ComputedStyleValueHandle::from_retained(values.handle({p}))"
            elif kind == "KeywordEqualsBool(k::CURRENTCOLOR)":
                expr = f"keyword_of({data}) == Some(keyword::CURRENTCOLOR)"
            elif kind == "PixelLengthF64":
                expr = f"{{ let data = {data}; let length = match data {{ StyleValueData::Length {{ value, unit }} if *unit == crate::css::style_compute::px_length_unit() => Some(*value), StyleValueData::Calculated {{ .. }} => crate::css::calc::resolve_calculated_length_without_context(data, 0.0), _ => None }}; length.unwrap().max(0.0) }}"
            elif kind == "U64":
                expr = f"{{ let data = {data}; let number = match data {{ StyleValueData::Integer {{ value }} => Some(*value), StyleValueData::Calculated {{ .. }} => crate::css::calc::resolve_calculated_integer_without_context(data), _ => None }}; u64::try_from(number.unwrap()).unwrap() }}"
            elif kind in ("Color", "HeldColor", "CssPixels"):
                # Exact original specialized text color/spacing helpers do these.
                continue
            else:
                raise ValueError(f"unadmitted descriptor {kind}")
            code.append(f"    payload.{field} = {expr};\n")
        return "".join(code)
    svg_generic = projected_fields("INHERITED_SVG", "InheritedSVGValues", "INHERITED_LIST_TABLE")
    text_generic = projected_fields("INHERITED_TEXT", "InheritedTextValues", "INHERITED_UI")
    effects = between(builder, "    let (filter_operations, filter_list) = lower_filter_operations", "// --- Border lowering")
    effects_prefix, effects_fields = split_fill(effects, "EffectsValues")
    effects_generic = projected_fields("EFFECTS", "EffectsValues", "MISC_LAYOUT")
    animation = between(builder, "    let retained = |property| ComputedStyleValueHandle::from_retained(values.handle(property));\n    let is_single_zero_time", "/// The element's own resolved color")
    animation_prefix, animation_fields = split_fill(animation, "AnimationValues")
    transform = between(builder, "    let retained = |property: u16| -> ComputedStyleValueHandle {", "/// The shared prefix of every color style value variant.")
    transform_prefix, transform_fields = split_fill(transform, "TransformValues")
    transform_generic = projected_fields("TRANSFORM", "TransformValues", "MASK")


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
        + "fn build_text_reset_group(values: &impl NativeLonghandRead, input: &ColorResolutionInput, parent: GroupShares<'_>) -> *const c_void {\n"
        + text_reset
        + between(builder, "/// The keyword code of a slot that must hold an enum keyword.", "/// The resolved integer of an integer-or-calc slot").replace("&LonghandSource", "&impl NativeLonghandRead")
        + between(builder, "/// The number inside a normalized opacity or a superellipse corner shape.", "/// Build a group whose descriptors account for all its fields.")
        + "fn lower_svg_reset_values(values: &impl NativeLonghandRead, input: &ColorResolutionInput) -> SVGResetValues {\n"
        + svg
        + "fn fill_misc_interaction_fixture(values: &FixtureLonghands<'_>, implicit_will_change: &[u16], payload: &mut MiscInteractionValues) {\n"
        + misc + misc_enums + misc_fields + "}\n"
    )
    values += (
        "\nuse libweb_css_parser::css::{css_pixels::CssPixels,color_resolution::{accent_color,PREFERRED_COLOR_SCHEME_DARK}, value_codes::{COLOR_SYNTAX_LEGACY,COLOR_SYNTAX_MODERN,COLOR_TYPE_RGB,COLOR_TYPE_HSL,COLOR_TYPE_HWB}};\n"
        + between(builder, "/// Resolve a computed color", "/// The number inside a normalized opacity")
        + between(builder, "pub(crate) fn length_px_unrounded(", "/// The C++ number_from_style_value")
        + between(builder, "/// The shared prefix of every color style value variant.", "/// Lowers one filter property")
        + between(builder, "fn lower_shadow_layers(", "fn lower_clip_edge(").replace("&LonghandSource", "&FixtureLonghands<'_>")
        + between(builder, "fn lower_svg_paint(", "/// Builds the complete inherited SVG payload").replace("&LonghandSource", "&FixtureLonghands<'_>")
        + between(builder, "fn font_relative_length_to_css_pixels(", "/// Builds the complete inherited text payload").replace("&LonghandSource", "&FixtureLonghands<'_>").replace("pub(super) fn fill_inherited_text_colors", "fn fill_inherited_text_colors").replace("crate::css::parser::value_parser::text_edges_from_keywords", "libweb_css_parser::css::parser::value_parser::text_edges_from_keywords")
        + "fn fill_inherited_svg_fixture(values: &FixtureLonghands<'_>, input: &ColorResolutionInput, payload: &mut InheritedSVGValues) {\n"
        + svg_prefix + svg_generic + svg_fields + "}\n"
        + "fn fill_inherited_text_fixture(values: &FixtureLonghands<'_>, input: &ColorResolutionInput, payload: &mut InheritedTextValues) {\n"
        + text_prefix + text_generic + text_fields + "    fill_inherited_text_colors(values, input, payload);\n}\n"
    )
    values += (
        "\nuse libweb_css_parser::css::table_group_builder::angle_degrees;\n"
        + between(builder, "/// The C++ number_from_style_value", "fn value_contains_percentage(")
        + between(builder, "/// Lowers one filter property", "fn lower_shadow_layers(").replace("&LonghandSource", "&FixtureLonghands<'_>")
        + between(builder, "fn lower_clip_edge(", "/// Builds the complete effects payload")
        + "fn fill_effects_fixture(values: &FixtureLonghands<'_>, input: &ColorResolutionInput, payload: &mut EffectsValues) {\n"
        + effects_prefix + effects_generic + effects_fields + "}\n"
        + "fn fill_animation_fixture(values: &FixtureLonghands<'_>, payload: &mut AnimationValues) {\n"
        + animation_prefix + animation_fields + "}\n"
    )
    values += (
        "\nuse libgfx_rust::trigonometry;\n"
        "use libweb_css_parser::css::table_group_builder::{transform_angle_radians,TRANSFORM_PARAMETER_ANGLE,TRANSFORM_PARAMETER_LENGTH,TRANSFORM_PARAMETER_LENGTH_NONE,TRANSFORM_PARAMETER_LENGTH_PERCENTAGE,TRANSFORM_PARAMETER_NUMBER,TRANSFORM_PARAMETER_NUMBER_PERCENTAGE};\n"
        + between(builder, "fn value_contains_percentage(", "/// The matrix of a <transform-function> value")
        + between(builder, "fn resolves_without_a_box(", "/// Builds the complete transform payload in Rust").replace("&LonghandSource", "&FixtureLonghands<'_>").replace("pub(super) fn fill_transform_functions", "fn fill_transform_functions")
        + "fn fill_transform_fixture(values: &FixtureLonghands<'_>, payload: &mut TransformValues) {\n"
        + transform_prefix + transform_generic + transform_fields + "}\n"
    )
    grid = between(builder, "/// The name table, name-index spans", "// --- Transform and effects lowering")
    # The pinned upstream all-initial shortcut omits the tenth property,
    # fit-tolerance (#394). Native reproduction proved fit-only shares the
    # default and loses its value. Add that one missing check explicitly.
    old_grid_properties = "const GRID_PROPERTIES: [u16; 9] = ["
    old_grid_tail = "        property_id::GRID_ROW_END,\n    ];"
    assert grid.count(old_grid_properties) == 1 and grid.count(old_grid_tail) == 1
    grid = grid.replace(old_grid_properties, "const GRID_PROPERTIES: [u16; 10] = [")
    grid = grid.replace(old_grid_tail, "        property_id::GRID_ROW_END,\n        property_id::FIT_TOLERANCE,\n    ];")
    values += (
        between("computed_longhand_table.rs", "use crate::css::property_metadata::{FIRST_LONGHAND_PROPERTY_ID", "pub(crate) fn is_current_color_keyword").replace("use crate::css::property_metadata::{FIRST_LONGHAND_PROPERTY_ID, LAST_LONGHAND_PROPERTY_ID, property_is_inherited};\nuse crate::css::style_value::{RetainedStyleValueData, StyleValueData};\n", "use libweb_css_parser::css::property_metadata::{FIRST_LONGHAND_PROPERTY_ID,LAST_LONGHAND_PROPERTY_ID};\n")
        + "\nuse std::collections::HashMap;\n"
        "use libweb_css_parser::css::calc::{resolve_calculated_flex_without_context,resolve_calculated_integer_without_context};\n"
        + grid.replace("&LonghandSource", "&FixtureLonghands<'_>").replace("crate::css::css_string::CssString", "libweb_css_parser::css::css_string::CssString")
    )
    views = (
        header + "use super::computed_value_types::{ComputedSize, ComputedSizeKind, ComputedStyleValueHandle, ComputedLengthPercentageOrAuto, ComputedGap};\n"
        "use super::css_pixels::CssPixels;\n"
        "use super::style_value::{CalculatedPayload, StyleValueData};\n"
        "use std::ffi::c_void;\n\n"
        + between("computed_value_views.rs", "pub(crate) fn resolve_calc_to_px_without_rounding", "struct SyncComputedSize(")
    )
    # Borrow the original StyleGroups record directly. Keep the pinned
    # accessor macros and pointer lookup, rather than decoding longhands
    # into another layout-side style representation.
    view_file = "computed_value_views.rs"
    views += (
        "\nuse super::computed_value_types::{SizingValues, SurroundValues, AlignmentValues, BoxValues, BorderValues, BorderLayoutFacts, FontValues, InheritedTextValues, BackgroundValues, MiscLayoutValues};\n"
        "use libweb_css_parser::css::{display::FfiDisplay, table_group_builder::group_index};\n"
        "use libweb_css_parser::css::computed_values::StyleBitField;\n"
        + between(view_file, "#[repr(transparent)]\npub(crate) struct StyleRecordGroups", "impl<'a> ComputedValuesView<'a> {\n    pub(crate) fn text_emphasis_style")
        + "impl<'a> ComputedValuesView<'a> {\n"
        + between(view_file, "    #[inline]\n    pub(crate) fn of(groups: &'a", "    pub(crate) fn text_decoration_color(")
        + between(view_file, "    pub(crate) fn background_color(", "    #[inline]\n    fn content(")
        + between(view_file, "    #[inline]\n    pub(crate) fn sizing(", "    #[inline]\n    pub(crate) fn svg_reset(")
        + between(view_file, "    #[inline]\n    pub(crate) fn box_values(", "    #[inline]\n    pub(crate) fn grid_values(")
        + between(view_file, "    #[inline]\n    fn border_facts(", "    #[inline]\n    pub(crate) fn content_visibility(")
        + between(view_file, "    #[inline]\n    fn bit(", "    #[inline]\n    pub(crate) fn position(")
        + between(view_file, "    #[inline]\n    pub(crate) fn box_sizing(", "    #[inline]\n    pub(crate) fn overflow_x(")
        + between(view_file, "    #[inline]\n    pub(crate) fn text_align(", "    #[inline]\n    pub(crate) fn white_space_collapse(")
        + between(view_file, "    #[inline]\n    pub(crate) fn text_align_last(", "    #[inline]\n    pub(crate) fn hyphens(")
        + between(view_file, "    #[inline]\n    pub(crate) fn border(", "    #[inline]\n    pub(crate) fn inherited_list(")
        + between(view_file, "    #[inline]\n    pub(crate) fn inherited_text(", "    #[inline]\n    pub(crate) fn effects(")
        + between(view_file, "    #[inline]\n    pub(crate) fn background(", "    #[inline]\n    pub(crate) fn misc_interaction(")
        + between(view_file, "    pub(crate) fn first_available_font(", "    pub(crate) fn box_sizing_for_aspect_ratio(")
        + "}\n"
    )
    # Native store ownership, lookup, inheritance-chain compression and
    # overlay algorithms are the actual upstream code. Registry-aware CSS
    # registration and substitution are outside this closure.
    custom = (
        header + "use ak::Utf16FlyString;\nuse std::cell::RefCell;\nuse std::ffi::c_void;\nuse std::sync::{Arc, Weak};\nuse smallvec::SmallVec;\nuse libweb_css_parser::css::thin_slice::ThinSlice;\nuse crate::css::style_value::{RetainedStyleValueData, StyleValueData};\n"
        + between("custom_properties.rs", "const MAX_ANCESTOR_COUNT:", "pub(crate) trait Utf16SliceExt")
        + between("custom_properties.rs", "#[derive(Clone)]\npub(crate) struct CustomPropertyEntry", "pub struct CustomPropertyRegistry")
        + between("custom_properties.rs", "impl CustomPropertyStore {", "    /// What a child inherits of the store, over")
        + between("custom_properties.rs", "    /// The entries the store declares itself", "    /// What a child inherits of this store:")
        + between("custom_properties.rs", "    /// Whether `other` declares the custom properties the store does", "    /// Whether a child inherits every entry of this store.")
        + between("custom_properties.rs", "    pub(crate) fn value_matches(", "const MAX_SUBSTITUTED_TOKEN_COUNT:")
        + Path(__file__).with_name("custom-property-host.rs").read_text()
    )
    custom_reads = (
        header + "use std::sync::Arc;\n"
        + between("style/custom_property_cascade.rs", "/// Custom property names, sorted and without duplicates.", "/// Add the custom properties a written value reads")
        + between("style/custom_property_cascade.rs", "pub(super) fn sorted_custom_property_names(", "/// Whether a written value substitutes `inherit()`")
        + """
pub(crate) fn verify_native_custom_property_reads() {
    fn name(value: &str) -> Arc<[u16]> {
        value.encode_utf16().collect::<Vec<_>>().into()
    }
    let first = name("--a");
    let second = name("--b");
    let other = name("--c");
    let named = LonghandCustomPropertyReads::new(vec![second.clone(), first.clone(), second.clone()], false);
    assert!(named.read_any_of(|name| name == first.as_ref()));
    assert!(!named.read_any_of(|name| name == other.as_ref()));
    let LonghandCustomPropertyReads::Named(names) = named else { panic!("expected named reads") };
    assert_eq!(names.as_ref(), &[first, second]);
    assert!(LonghandCustomPropertyReads::new(Vec::new(), true).read_any_of(|_| false));
    assert!(!LonghandCustomPropertyReads::new(Vec::new(), false).read_any_of(|_| true));
}
"""

    )
    # Real style facts and default/share assembly. This restricted native
    # profile never samples derived animations; keep the actual source group
    # representation and leave unsupported animation samples out of it.
    records = "style/pipeline/records.rs"
    rare = (
        header + "use std::{borrow::Cow,sync::Arc};\nuse crate::css::computed_values::GroupValueFacts;\nuse crate::css::style_value::RetainedStyleValueData;\nuse crate::css::style::input_types::StyleEnvironment;\nuse crate::css::style_compute::RootFontReads;\nuse crate::css::style::tree::TreeScopeID;\nuse crate::css::style::animations::DeclarationScope;\nuse super::rule_store::CustomDeclaration;\n"
        + between(records, "/// The pseudo-elements of an element that generate a box", "    /// The pseudo-elements `records` style, by kind.")
        + between(records, "    /// The bits of the kinds, `1 << kind` each", "/// The custom properties the children of an element inherit.")
        + between(records, "/// The custom properties the children of an element inherit.", "// NB: Every element with a style of its own holds one of these")
        + between(records, "/// The scopes an element's winning `animation-name` and `position-try-fallbacks`", "/// What a record of a sample of the animations")
        + "const _: () = assert!(size_of::<RareStyleFacts>() == 120);\nconst _: () = assert!(size_of::<GroupValueFacts>() == 32);\n"
        + Path(__file__).with_name("style-record-host.rs").read_text()
    )
    old = """    /// What the animations of the element sampled over the source, where the derived record is a
    /// sample of them.
    pub(in super::super) sample: Option<Box<Sample>>,
"""
    assert rare.count(old) == 1
    rare = rare.replace(old, "").replace("Box::new(Self { groups, sample: None })", "Box::new(Self { groups })")
    flags = between("computed_longhand_table.rs", "use crate::css::property_metadata::{FIRST_LONGHAND_PROPERTY_ID", "/// The recorded specified value of `property` among `values`").replace(", property_is_inherited};", "};")
    flags += between("computed_longhand_table.rs", "pub(crate) const DEPENDS_ON_VIEWPORT_METRICS:", "#[cfg(test)]")
    environment = between("style/input_types.rs", "/// Parts of the document's environment an element's style", "/// The inputs the host published since the last transaction")
    declaration_scope = between("style/animations.rs", "/// The tree scope an `animation-name` declaration", "/// One style scope's `@keyframes`")
    tree_scope = between("style/tree.rs", "define_id! {\n    /// Identity of a tree scope", "/// A pseudo-element kind")
    declaration = between("style/pipeline/rule_store/identities.rs", "/// One custom property a declaration block declares.", "/// Immutable identity of a declaration block")
    # Use the original table-backed source for GroupValues. The host
    # ViewLonghands/AnimatedOverlay variant is not admitted on r9 yet.
    static_source = between(builder, "/// Where a group build reads", "/// Whether `property` is a margin longhand")
    a = static_source.index("    /// An element's longhands,")
    b = static_source.index("    /// The element's computed values by group", a)
    static_source = static_source[:a] + static_source[b:]
    a = static_source.index("            Self::Longhands {")
    b = static_source.index("            Self::Values { values, reads }", a)
    static_source = static_source[:a] + static_source[b:]
    # Retain the actual property read/column-rule mapping and masked
    # read assertion; host animation and view-derived facts are excluded.
    a = static_source.index("    fn animated_overlay(")
    static_source = static_source[:a] + """
    // Original Values-source facts (there is no animated overlay here).
    pub(super) fn display_before_box_type_transformation(&self) -> u32 {
        match self { Self::Values { values, .. } => values.facts().display_before_box_type_transformation() }
    }
    pub(super) fn native_appearance_disabled(&self) -> bool {
        match self { Self::Values { values, .. } => values.facts().native_appearance_disabled() }
    }
    pub(super) fn user_agent_margin_sides(&self) -> u8 {
        match self { Self::Values { values, .. } => values.facts().user_agent_margin_sides() }
    }
    pub(super) fn effective_color_scheme(&self) -> i16 {
        match self { Self::Values { values, .. } => values.facts().effective_color_scheme() }
    }
}
"""

    static_source = static_source.replace("    fn value(", "    pub(super) fn value(")
    native_colors = between(builder, "/// The C++ Color::value() bit layout.", "/// The groups that hold plain `currentcolor`") + between(builder, "/// Resolve a computed color for a field", "/// Build a group whose descriptors account for all its fields.")
    effects_builder = between(builder, "/// Builds the complete effects payload in Rust.", "// --- Border lowering")
    effects_builder = effects_builder.replace("fn build_effects_group(", "fn build_native_effects_group(")
    # Use the same original lowering functions, with the real static source
    # in place of the prior fixture-only adapter. Avoid duplicating lowering.
    effects_builder = effects_builder.replace("values: &LonghandSource", "values: &crate::css::table_group_builder::LonghandSource")
    # Both callers use precisely the same source read operations.
    values = values.replace("fn lower_filter_operations(\n    values: &FixtureLonghands<'_>,", "fn lower_filter_operations(\n    values: &impl NativeLonghandRead,")
    values = values.replace("fn lower_shadow_layers(values: &FixtureLonghands<'_>,", "fn lower_shadow_layers(values: &impl NativeLonghandRead,")
    values += effects_builder
    native_builders = (
        between(builder, "/// The comma-separated computed items of a repeatable-list property", "fn keyword_of(data:")
        + between(builder, "/// Builds the background group from retained canonical computed values.", "/// Builds the border group from layout-facing side facts")
        + between(builder, "/// Builds the content group from its canonical values without leaving Rust.", "// --- Inherited UI, inherited text")
        + between(builder, "/// Builds the complete inherited SVG payload in Rust.", "/// Builds the inherited list group")
        + between(builder, "/// Builds the complete inherited text payload in Rust.", "/// Builds the misc layout group")
        + between(builder, "/// Builds the inherited list group", "/// Builds the content group from its canonical values")
        + between(builder, "/// Builds the complete anchor-positioning payload in Rust.", "/// The keyword code of a slot")
        + between(builder, "/// Builds the animation group from the canonical Rust longhand values.", "/// The element's own resolved color")
        + between(builder, "/// Builds the complete transform payload in Rust", "/// The shared prefix of every color style value variant.")
    )
    interaction_builder = between(builder, "/// Builds the misc interaction group entirely from Rust-owned canonical values.", "/// The C++ StyleValueList::Separator::Comma discriminant")
    original_overlay = """    let implicit_will_change = values
        .animated_overlay()
        .map_or(&[][..], |overlay| overlay.implicit_will_change.as_slice());"""
    assert interaction_builder.count(original_overlay) == 1
    # Values has no animated overlay in the original source. Do not fabricate
    # animation-derived hints for the static native path.
    interaction_builder = interaction_builder.replace(original_overlay, "    let implicit_will_change: &[u16] = &[];")
    native_builders += interaction_builder
    native_builders += between(builder, "fn build_surround_group(", "fn build_svg_reset_group(")
    native_builders += between(builder, "/// The resolved integer of an integer-or-calc slot", "/// Builds the box group's payload from the table slots.")
    native_builders += between(builder, "/// Builds the box group's payload from the table slots.", "/// Builds the inherited font group")
    native_builders += between(builder, "/// Platform font resources and derived facts supplied", "/// Where a group build reads")
    native_builders += between(builder, "/// Builds the inherited font group", "/// Builds the animation group")

    native_builders += between(builder, "fn border_radius_is_initial(", "/// Builds the background group")
    native_builders += between(builder, "/// Builds the border group from layout-facing side facts", "// --- SVG, list and content lowering")
    native_builders += between(builder, "/// Builds the misc layout group entirely from Rust-owned canonical values.", "/// Builds the misc interaction group entirely from Rust-owned canonical values.")
    native_builders += between(builder, "/// Builds the complete inherited UI payload in Rust.", "/// Resolves a computed length-percentage against the element")

    dispatch = between(builder, "/// Rebuilds one of the groups whose payload is a function", "/// Builds every applied group's payload")
    dispatch = dispatch.replace("build_effects_group(values,", "build_native_effects_group(values,")
    dispatch = dispatch.replace("build_svg_reset_group(values, &input, parent)", "build_svg_reset_group_payload(group_index::SVG_RESET, lower_svg_reset_values(values, &input), parent)")
    dispatch = dispatch.replace("build_misc_interaction_group(values,", "build_static_misc_interaction_group(values,")
    native_builders += dispatch
    native_builders = native_builders.replace("LonghandSource", "crate::css::table_group_builder::LonghandSource")
    # The SVG payload builders use the same pinned lowerers for fixture and
    # actual computed values; the text spacing helpers take the font-size input.
    for name in ("lower_svg_paint", "lower_svg_length_percentage_or_number"):
        values = values.replace(f"fn {name}(values: &FixtureLonghands<'_>,", f"fn {name}(values: &impl NativeLonghandRead,")
    values = values.replace("fn fill_transform_functions(values: &FixtureLonghands<'_>,", "fn fill_transform_functions(values: &impl NativeLonghandRead,")
    values = values.replace("fn build_grid_group(values: &FixtureLonghands<'_>,", "fn build_grid_group(values: &impl NativeLonghandRead,")
    # The native panic-abort profile uses the same direct publication as the
    # text-reset ABI adapter; there is no unwind boundary here.
    svg_publish = between(ownership, "/// Interns a complete non-inherited SVG geometry", "/// Builds the complete text-decoration reset group")
    svg_publish = svg_publish.replace("abort_on_panic(|| share_or_publish_group_payload::<SVGResetValues>(group_index, built, parent))", "share_or_publish_group_payload::<SVGResetValues>(group_index, built, parent)")
    values += native_builders + svg_publish
    # Original scalar line-width computation and snap rule, plus corner
    # keyword normalization. The restricted fixture supplies a unit-zoom
    # absolute input; relative lengths and list computation are not admitted.
    values += (
        "\nuse libweb_css_parser::css::style_compute::{FfiLengthResolutionContext,LengthUnitKind,length_unit_kinds};\n"
        + between("style_compute.rs", "// https://drafts.csswg.org/css-backgrounds/#border-width", "// https://drafts.csswg.org/css-gaps-1/#propdef-column-rule-width")
        + between("style_compute.rs", "// https://drafts.csswg.org/css-backgrounds/#compute-a-border-width", "/// Whether a calc() font size is a percentage alone")
    )

    currentcolor = (
        header + "use libweb_css_parser::css::{css_enums::keyword,property_metadata::property_id,style_value::StyleValueData};\npub(crate) use libweb_css_parser::css::table_group_builder::*;\n"
        + "use crate::css::computed_values::{GroupValues,GroupReads,GroupValueLayout,LonghandID};\nuse crate::css::style_value::RetainedStyleValueData;\nuse libweb_css_parser::css::color_resolution::{ColorResolutionInput,Rgba,to_color,accent_color,PREFERRED_COLOR_SCHEME_DARK};\n"
        + static_source + native_colors
        + between(builder, "/// The element's own resolved color as the group builders consume it", "/// One group's payload for a record assembled")
        + between(builder, "/// The groups that hold plain `currentcolor`", "/// The computed color `data` is, as a group holds it")
    )
    return {
        Path("style/pipeline/records.rs"): rare.encode(),
        Path("computed_longhand_table.rs"): flags.encode(),
        Path("style/native_environment.rs"): environment.encode(),
        Path("style/animations.rs"): (header + "use super::tree::TreeScopeID;\n" + declaration_scope).encode(),
        Path("style/tree-scope.rs"): tree_scope.encode(),
        Path("style/pipeline/custom-declaration.rs"): (header + "use crate::css::style::StyleAtomID;\nuse libweb_css_parser::css::{declaration_block::DeclarationEntry,style::cascade::CascadeOperator};\n"+declaration).encode(),
        Path("table_group_builder.rs"): currentcolor.encode(),
        Path("custom_properties.rs"): custom.encode(),
        Path("style/custom_property_cascade.rs"): custom_reads.encode(),
        Path("sizing_profile.rs"): Path(__file__).with_name("sizing-profile.rs").read_bytes(),
        Path("computed_value_types.rs"): (types[:types.index("/// Canonical generated-content and counter values.")] + between("computed_value_types.rs", "/// The mask computed values.", "/// Canonical inherited font values") + between("computed_value_types.rs", "pub const GRID_NO_INDEX", "/// One transform function lowered for paint.") + between("computed_value_types.rs", "/// One physical overflow-clip-margin side.", "/// The non-inherited values of how a box scrolls") + between("computed_value_types.rs", "/// The non-inherited values of how a box scrolls", "/// A computed text-indent value") + between("computed_value_types.rs", "/// Canonical generated-content and counter values.", "/// Canonical inherited list and table values.") + between("computed_value_types.rs", "#[repr(C)]\npub struct RetainedPositionAreaList", "/// A computed caret-color or accent-color") + between("computed_value_types.rs", "/// Canonical inherited list and table values.", "/// One physical overflow-clip-margin side.") + between("computed_value_types.rs", "/// A computed caret-color or accent-color", "pub const SVG_PAINT_NONE") + between("computed_value_types.rs", "/// A computed text-indent value", "/// The mask computed values.") + between("computed_value_types.rs", "/// One transform function lowered for paint.", "#[repr(C)]\npub struct RetainedPositionAreaList") + between("computed_value_types.rs", "/// Canonical inherited font values", "pub const GRID_NO_INDEX").replace(".style_value()", ".data()") + types[types.index("pub const SVG_PAINT_NONE"):]).encode(),
        Path("computed_values.rs"): (values + select_group(originals[ownership])).encode(),
        Path("computed_value_views.rs"): views.encode(),
    }

def stage(source, out):
    for path, data in select(source).items():
        (out / path).write_bytes(data)
