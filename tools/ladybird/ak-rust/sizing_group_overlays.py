"""Extract original admitted style-group publication and reference ownership.

The selected types are SizingValues, SurroundValues, BoxValues, AlignmentValues,
BorderValues, BackgroundValues, InheritedListTableValues, InheritedUIValues, ContentValues, AnchorValues, TextResetValues, MaskValues, SVGResetValues, MiscInteractionValues and MiscLayoutValues, InheritedSVGValues, InheritedTextValues, EffectsValues, AnimationValues, TransformValues and GridValues.
Keep the genuine allocation,
share/clone/release and builder code, and adapt type dispatch only. The
upstream typed sentinel slot count is selected from the pinned source;
the fixture checks original generated property metadata and aliases.
"""
from pathlib import Path
import re

def select(original):
    def between(start, end):
        a = original.index(start)
        b = original.index(end, a + len(start))
        return original[a:b]
    # Restrict the exact dispatch macro to the one admitted group.
    dispatch = between("macro_rules! with_style_group_type {", "fn payload_size(")
    a = dispatch.index("            INHERITED_LIST_TABLE:")
    b = dispatch.index("        )", a)
    dispatch = dispatch[:a] + "            SIZING: SizingValues,\n            SURROUND: SurroundValues,\n            BOX: BoxValues,\n            ALIGNMENT: AlignmentValues,\n            BORDER: BorderValues,\n            BACKGROUND: BackgroundValues,\n            INHERITED_LIST_TABLE: InheritedListTableValues,\n            INHERITED_UI: InheritedUIValues,\n            CONTENT: ContentValues,\n            ANCHOR: AnchorValues,\n            TEXT_RESET: TextResetValues,\n            MASK: MaskValues,\n            SVG_RESET: SVGResetValues,\n            MISC_INTERACTION: MiscInteractionValues,\n            MISC_LAYOUT: MiscLayoutValues,\n            INHERITED_SVG: InheritedSVGValues,\n            INHERITED_TEXT: InheritedTextValues,\n            EFFECTS: EffectsValues,\n            ANIMATION: AnimationValues,\n            TRANSFORM: TransformValues,\n            GRID: GridValues,\n" + dispatch[b:]
    type_ops = between("fn payload_size(", "/// The values of a style group's payload that layout reads.")
    # The original lint exemption only matters when dispatching Copy groups.
    type_ops = type_ops.replace(
        '#[allow(\n    clippy::clone_on_copy,\n    reason = "some style groups are Copy, and the macro expands for every group"\n)]\n',
        "",
    )
    alloc = between("/// The bytes of the allocation of `payload`", "/// A style group's payload type,")
    old = "    usize::from(GROUP_VALUE_LAYOUT.counts[group])"
    assert alloc.count(old) == 1
    count = re.findall(r"counts\[group_index::SIZING\] = (\d+);", original)
    assert count == ["1"], "unexpected typed sizing slot count"
    surround_count = re.findall(r"counts\[group_index::SURROUND\] = (\d+);", original)
    assert surround_count == ["1"], "unexpected typed surround slot count"
    # Construct AtomicUsize in uninitialised storage rather than creating
    # an atomic reference to uninitialised bytes. Identical header ABI.
    assert alloc.count("(*header).store(initial_refcount, Ordering::Relaxed);") == 1
    alloc = alloc.replace("(*header).store(initial_refcount, Ordering::Relaxed);",
                          "header.write(AtomicUsize::new(initial_refcount));")
    trait = between("/// A style group's payload type,", "impl_style_group_payload!(")
    trait += "impl_style_group_payload!(SizingValues => SIZING, SurroundValues => SURROUND, BoxValues => BOX, AlignmentValues => ALIGNMENT, BorderValues => BORDER, BackgroundValues => BACKGROUND, InheritedListTableValues => INHERITED_LIST_TABLE, InheritedUIValues => INHERITED_UI, ContentValues => CONTENT, AnchorValues => ANCHOR, TextResetValues => TEXT_RESET, MaskValues => MASK, SVGResetValues => SVG_RESET, MiscInteractionValues => MISC_INTERACTION, MiscLayoutValues => MISC_LAYOUT, InheritedSVGValues => INHERITED_SVG, InheritedTextValues => INHERITED_TEXT, EffectsValues => EFFECTS, AnimationValues => ANIMATION, TransformValues => TRANSFORM, GridValues => GRID,);\n\n"
    trait += between("/// Verifies that `T` is the payload type", "/// The index of a computed-value style group")
    ref = between("/// A live payload of the style group", "/// A freshly allocated payload of one group")
    a = ref.index("    /// Whether the payload holds the group's initial values")
    b = ref.index("    /// Whether `other`,", a)
    ref = ref[:a] + ref[b:]
    share = between("/// The payload a build of the group at", "impl<'a> GroupShares<'a>")
    share += between("/// The payload `built` can share", "/// Destroys and deallocates a payload whose reference count")
    share += between("pub(crate) fn release_group_payload(", "/// The computed values the group of `payload`")
    share += between("/// Shares one group's default payload", "impl ComputedSize {")
    held = between("/// A group, with a reference to it.", "    /// A new group holding a copy of the payload")
    held += "}\n\n" + between("impl Drop for HeldGroup {", "impl<'a> SeedGroups<'a>")
    builder = between("// Layout only needs the position keyword,", "/// Interns a complete non-inherited SVG geometry") + between("/// Builds the complete surround group", "/// Builds the box group") + between("/// Builds the box group", "/// Builds the complete sizing group") + between("/// Builds the complete sizing group", "#[cfg(test)]\nmod tests")
    typed = between("const PAYLOAD_TYPED_LONGHANDS:", "/// The longhands whose computed value a handle")
    typed = typed.replace("use crate::css::property_metadata::property_id as p;",
                          "use libweb_css_parser::css::property_metadata::property_id as p;")
    # The original handle table has offsets for many non-admitted payload types.
    # Retain its exact property-ID membership, which is all the projected slot
    # count needs; do not synthesize offsets or payloads for those types.
    handles = between("const PAYLOAD_HANDLE_LONGHANDS:", "const _: () = assert!(")
    handle_ids = re.findall(r"p::([A-Z0-9_]+),", handles)
    assert len(handle_ids) == 68 and len(set(handle_ids)) == 68
    membership = "const PAYLOAD_HANDLE_IDS: [u16; 68] = [\n" + "".join(
        f"    libweb_css_parser::css::property_metadata::property_id::{name},\n"
        for name in handle_ids
    ) + "];\n"
    # BACKGROUND's nine original offset entries are now type-checkable.
    # Extract just those pinned entries; the other groups remain excluded.
    background_entries = re.findall(
        r"\(\s*p::[A-Z0-9_]+,\s*background,\s*offset_of!\(BackgroundValues, [a-z_]+\),?\s*\),",
        handles,
    )
    assert len(background_entries) == 9
    membership += (
        "const BACKGROUND_HANDLE_OFFSETS: [(u16, usize, usize); 9] = {\n"
        "    use libweb_css_parser::css::property_metadata::property_id as p;\n"
        "    use std::mem::offset_of;\n"
        "    let background = group_index::BACKGROUND;\n    [\n"
        + "".join(f"        {entry}\n" for entry in background_entries)
        + "    ]\n};\n"
    )
    mask_entries = re.findall(
        r"\(\s*p::[A-Z0-9_]+,\s*mask,\s*offset_of!\(MaskValues, [a-z_]+\),?\s*\),",
        handles,
    )
    assert len(mask_entries) == 16
    membership += (
        "const MASK_HANDLE_OFFSETS: [(u16, usize, usize); 16] = {\n"
        "    use libweb_css_parser::css::property_metadata::property_id as p;\n"
        "    use std::mem::offset_of;\n"
        "    let mask = group_index::MASK;\n    [\n"
        + "".join(f"        {entry}\n" for entry in mask_entries)
        + "    ]\n};\n"
    )
    svg_entries = re.findall(
        r"\(\s*p::[A-Z0-9_]+,\s*svg_reset,\s*offset_of!\(SVGResetValues, [a-z_]+\),?\s*\),",
        handles,
    )
    assert len(svg_entries) == 6
    membership += (
        "const SVG_RESET_HANDLE_OFFSETS: [(u16, usize, usize); 6] = {\n"
        "    use libweb_css_parser::css::property_metadata::property_id as p;\n"
        "    use std::mem::offset_of;\n"
        "    let svg_reset = group_index::SVG_RESET;\n    [\n"
        + "".join(f"        {entry}\n" for entry in svg_entries)
        + "    ]\n};\n"
    )
    for group, typ, n_offsets, group_expr in [
        ("INHERITED_SVG", "InheritedSVGValues", 3, "inherited_svg"),
        ("INHERITED_TEXT", "InheritedTextValues", 5, "group_index::INHERITED_TEXT"),
        ("EFFECTS", "EffectsValues", 7, "effects"),
    ]:
        entries = re.findall(
            rf"\(\s*p::[A-Z0-9_]+,\s*{re.escape(group_expr)},\s*offset_of!\({typ}, [a-z_]+\),?\s*\),",
            handles,
        )
        assert len(entries) == n_offsets
        membership += (
            f"const {group}_HANDLE_OFFSETS: [(u16, usize, usize); {n_offsets}] = {{\n"
            "    use libweb_css_parser::css::property_metadata::property_id as p;\n"
            "    use std::mem::offset_of;\n"
            + (f"    let {group_expr} = group_index::{group};\n" if group_expr.isidentifier() else "")
            + "    [\n" + "".join(f"        {entry}\n" for entry in entries) + "    ]\n};\n"
        )
    # The original full longhand place and group-read layout can now
    # be compiled, including font offsets (type representation only).
    longhand_ids = between("/// The most computed values one group holds", "/// The codes of one word of bits")
    places = between("/// Where one longhand's computed value lives:", "/// The longhands of those groups")
    layout = between("/// Where each longhand's computed value lives", "pub(crate) type LonghandMask")
    layout += "impl GroupValueLayout {\n"
    layout += between("    pub(crate) fn get() -> &'static Self {", "    /// The longhands that may read a value")
    layout_impl = between("impl GroupValueLayout {", "/// The recorded specified value of a longhand")
    layout += layout_impl[layout_impl.index("    const fn compute() -> Self {"):layout_impl.index("    /// A logical alias that holds no value of its own reads")]
    layout += between("    fn place_of(&self, property: u16)", "/// The recorded specified value of a longhand")
    value_reader = between("/// The computed value at `place` of `group`", "/// Whether the groups `first` and `second`, payloads")
    full_layout_test = between("    fn every_longhand_has_one_place_among_the_group_values()", "    #[test]\n    fn changing_a_record_preserves_other_records")
    full_layout_test = full_layout_test.replace("    fn every_longhand_has_one_place_among_the_group_values()", "pub(crate) fn run_full_group_layout_fixture()")
    full_layout_test = full_layout_test.replace("        use crate::css::computed_longhand_table::LONGHAND_COUNT;\n", "")
    full_layout_test = full_layout_test.replace("crate::css::property_metadata", "libweb_css_parser::css::property_metadata")
    full_layout_test = full_layout_test.rstrip()[:-1] + '    println!("r9 actual complete GroupValueLayout: all longhands, 68 retained handles and 22 groups ok");\n}\n'

    flow = between("/// Whether `property` is a logical alias that maps to a physical longhand in every flow", "/// The physical longhands `transition-property: all` names")
    home = between("        const fn home(property: u16)", "        let mut places =")
    home = ("use libweb_css_parser::css::property_metadata::{FIRST_INHERITED_PROPERTY_ID,LAST_INHERITED_PROPERTY_ID};\n"
            + "\n".join(line[8:] if line.startswith("        ") else line for line in home.splitlines()) + "\n")
    return ("\nuse std::alloc::{Layout, alloc, dealloc};\nuse std::ffi::c_void;\n"
            "use std::sync::atomic::{AtomicUsize, Ordering};\n"
            "use libweb_css_parser::css::table_group_builder::group_index;\n"
            "use libweb_css_parser::css::computed_values::{STYLE_GROUP_MASKS,longhand_index_of,is_logical_alias,physical_longhand,StyleBitField,BitWord};\n"
            f"const SIZING_TYPED_SLOTS: usize = {count[0]};\n"
            f"const SURROUND_TYPED_SLOTS: usize = {surround_count[0]};\n"
            + typed + handles + membership + flow + home + longhand_ids + places + layout + value_reader + full_layout_test + dispatch + type_ops + alloc + trait + ref + share + held + builder
            + Path(__file__).with_name("sizing-group-host.rs").read_text())
