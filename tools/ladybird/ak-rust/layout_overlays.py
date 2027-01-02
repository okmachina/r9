"""Stage exact pinned native layout geometry and replaced-size algorithm.

Do not pretend the unrelated layout arena/formatting-context closure is
available. Extract complete independent upstream code ranges, retaining
the actual original geometry methods and natural-size FFI declarations.
The inherited-value decision ranges from the same pinned style_compute.rs
that already supplies the display range are staged the same way (#366):
the genuine longhand inherit/initial/unset decision, with only visibility
and the property-metadata path adapted to the restricted profile.
"""
from hashlib import sha256
from pathlib import Path
import re
import shutil
import tempfile

ROOT = Path("Libraries/LibWeb/Rust/src")
DIGESTS = {
    "layout/text_chunker.rs": "69e75e66c50a1eb5a47c93ea3415b96b12d40e52f28419c83127b5fed08e16f8",
    "layout/formatting_context.rs": "dd6e7c55c5775274f86691ad0b1e407d6db50f604c0ec470d9a3224c798359cd",
    "layout/inline_content.rs": "a7d0b02b05ff53e14cf6c90e5c75b1c78f5121de753ef8df5201917d4ebb480f",
    "painting/record/paint/text.rs": "66fe0e4e199282ba7ae097255b2e05ff82ce72dd4f85405e3fe178768cc1d9b0",
    "layout/line_box_fragment.rs": "2ad3b98f1f549aad9bbdb5365bb676478e4182b38674407bfbbe957ef09d1edd",
    "layout/line_box.rs": "144da2f47386f968546090d0b3e7c68634a2e021a4baf3276282c0120c5f2bb3",
    "layout/line_builder.rs": "724481a9954c661e13bc92fe975ad191df228494ab2ef69a09556cbe0b369cce",
    "painting/display_list/recorder.rs": "569408c57110773bd564f6167045939bef9332fbb01ce77f0a8d66895c3c558a",
    "layout/counters.rs": "ffdf6f08140ae700988a9779c7fa4f5b3ce02d21f25320f84b53ed746215490a",
    "layout/node_data.rs": "33a479029aee964aa21264e0a825508f92c623342f388b63a2a41dd18b8f613b",
    "layout/tree_builder.rs": "40ad0fb624943f9973f42b55d80f98e815e31e16e6a2c12a9f804beade945e44",
    "layout/tree_plan/mod.rs": "aecd8f6a507155c54d6dbd011b291d5caf0b8a0a55cdbfd7dfc28bf00e37b671",
    "layout/node_facts.rs": "b71ed536f54ba2c7dd09506db537bfb56c7faa9cd73fcc91f0966f2da321e93e",
    "css/style_compute.rs": "658bffbca8fa5ffff98f0bb49c03fae968e1171b62efbac54624f03f29d2c1df",
    "fork_vec.rs": "622218d78a8a7cc5ae5777914f59d249ca35f70d4a88ad7b94d52d2a7e7c543c",
    "layout/tree_shape.rs": "118f5cbec2511c064d9277a4a86580d65e61de111477ca563726d4303d50c639",
    "cow_column.rs": "d98cd64a947f83c283d5e05a8ebaad236ea4e892d2db790db25c3e4065b9c355",
    "css/computed_value_views.rs": "a0ba3b4150883c7cd79b96dac4156ccaee9563b329a92ab717c1702bdc193a8c",
    "layout/box_alignment.rs": "27d789f92709d344f1005cc03f79e26b05dd591a5cf074c087a6dbd9d2c05dd8",
    "layout/block_formatting_context.rs": "c0f5f4831f4a4c35dfda36133f7ccab38794f4a84e2eedaf910a194f6455ff86",
    "layout/abspos_engine.rs": "b2b4bdf0747c908cc4aabbe3141fdc82ded10f9368bfccf10a58694c0e1001dc",
    "layout/geometry.rs": "a3e6359bf373a38a9119937d174745c63fa9ed7054b5cff02d23f5e141db2d75",
    "layout/replaced_sizing.rs": "0ab1aa8ca0c680d7393c75fccfa958ad3df66bdbea605f2d90490294c62e6570",
    "layout/fragment_tree.rs": "52e4eaba7c24adf8ce21319d129ead4a2d94a749da6c386af86a38f22f2fff47",
    "layout/sizing_context.rs": "172a4ea712000a06b2565d69d0e6fcd93888ca32d4992abff27d0dec214ddcf2",
    "layout/used_values.rs": "85249938e252ed4952c0690eac48be38c01d3aa258e97c0edfddacd341adbecc",
    "painting/host/paint.rs": "31e58519059f5161098b062ad343c90a56e5336f0b6b1320a0458c2dc229e6de",
}

def between_inline_normal_flow(source):
    """Drop only unreachable branches for definite LTR ordinary block flow."""
    def replace_exact(old, new):
        nonlocal source
        if source.count(old) != 1:
            raise ValueError("unexpected pinned block inline sizing range")
        source = source.replace(old, new)

    # The fixture calls only for block-outside/flow-inside elements with
    # an explicit containing inline size, never tables, floats or legends.
    start = source.index("            // NB: The table box of an inline-level table")
    end = source.index("                // 10.3.3 Block-level", start)
    source = source[:start] + source[end:]
    replace_exact("                    debug_assert!(matches!(available_space.inline_size, AvailableSize::Definite(_)));\n", "")
    start = source.index("                    // NB: A width that cannot shrink past zero")
    end = source.index("                } else if !*margin_left_is_auto && !*margin_right_is_auto {", start)
    source = source[:start] + source[end:]
    start = source.index("                    if containing_block_direction == direction::RTL")
    end = source.index("                } else if !*margin_left_is_auto && *margin_right_is_auto {", start)
    source = source[:start] + "                    *margin_right += underflow;\n" + source[end:]
    replace_exact("            }\n            inline_size\n        };", "            inline_size\n        };")
    return source


def select(source):
    originals = {}
    for name, digest in DIGESTS.items():
        p = source / ROOT / name
        if not p.is_file() or p.is_symlink():
            raise ValueError(f"missing or nonregular layout source: {p}")
        data = p.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"pinned layout source differs: {p}")
        originals[name] = data.decode()
    def between(name, start, end):
        text = originals[name]
        if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
            raise ValueError(f"unexpected pinned layout range: {name}")
        return text[text.index(start):text.index(end)]
    geometry = originals["layout/geometry.rs"]
    end = "/// What the caller needs when it measures"
    if geometry.count(end) != 1:
        raise ValueError("unexpected pinned geometry boundary")
    used = between("layout/used_values.rs", "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\n#[repr(C)]\npub struct OptionalCssPixels", "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\n#[repr(C)]\npub struct OptionalCssPixelRect")
    # The real used-size cells and fragment geometry, without the unavailable
    # arena/fragment links. Only the style-reader type is adapted.
    root = between("layout/used_values.rs", "/// The sizes, size constraints and box sides of a box.", "    /// The sizes and box sides `link` and its fragment show, read in `frame`, with both sizes definite.")
    root += between("layout/used_values.rs", "    /// The cells, with the sizes, size constraints and box sides they hold in frame", "    fn available_inner_space_or_constraints_from(") + "}\n"
    root += between("layout/used_values.rs", "impl BoxMetricCells for RootInputCells {", "impl BoxMetricCells for Cell<RootInputCells>")
    root += between("layout/used_values.rs", "/// The part of a collapsed border that lies after", "/// The input cells of `node` before anything sizes the box")
    root = root.replace("&StyleValues<'_>", "&ComputedValuesView<'_>")
    # Extract the actual definite length/percentage branch and min/max
    # clamping. Leave auto preferred sizes unresolved for the restricted
    # normal-block adapter; stretch-fit still needs arena/floats and is
    # explicitly refused rather than inventing NodeFacts.
    definite = between("layout/used_values.rs", "    // NOTE: In the code below, we decide if `node`", "        if size.is_auto() {")
    definite += """        if size.is_auto() { return None; }
        assert!(!size.is_stretch(), "native definite profile does not admit stretch sizing");
"""
    definite += "        if !size.is_length_percentage() {" + originals["layout/used_values.rs"].split("        if !size.is_length_percentage() {", 1)[1]
    # The preceding range ends at the next original item; retain the complete
    # function only, guarding against unexpected source layout.
    definite = definite[:definite.index("    cells\n}") + len("    cells\n}")]
    definite = definite.replace("crate::layout::sizing_context::is_plain_auto", "is_plain_auto")
    plain_auto = between("layout/sizing_context.rs", "/// Whether a size is `auto` itself", "/// The block axis margins that stretch-fit sizing subtracts")
    used += "\nuse crate::css::computed_value_views::ComputedValuesView;\nuse crate::css::computed_value_types::ComputedSize;\nuse libweb_css_parser::css::css_enums::box_sizing;\n" + root + plain_auto + """
pub(crate) fn definite_cells_before_sizing(
    style: ComputedValuesView<'_>,
    percentage_basis_inline_size: Option<CssPixels>,
    percentage_basis_block_size: Option<CssPixels>,
) -> RootInputCells {
    assert!(style.width().is_length_percentage() && style.height().is_length_percentage(),
        "native definite profile requires explicit length/percentage preferred sizes");
    native_cells_before_sizing(style, percentage_basis_inline_size, percentage_basis_block_size)
}

pub(crate) fn native_cells_before_sizing(
    style: ComputedValuesView<'_>,
    percentage_basis_inline_size: Option<CssPixels>,
    percentage_basis_block_size: Option<CssPixels>,
) -> RootInputCells {
    assert!((style.width().is_length_percentage() || style.width().is_auto()) && (style.height().is_length_percentage() || style.height().is_auto()),
        "native block profile admits only length/percentage or auto sizes");
""" + definite + "\n"
    fragment = between("layout/fragment_tree.rs", "/// Which border model a box follows", "/// Whether fragmentation broke the box")
    fragment += between("layout/fragment_tree.rs", "/// What the formatting context that placed a box holds of it:", "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\npub(crate) enum ItemSizing")
    paint = between("painting/host/paint.rs", "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\n#[repr(C)]\npub struct FfiNaturalSize", "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\n#[repr(u8)]\n#[expect(dead_code, reason = \"C++ constructs the variants\")]\npub enum FfiVideoRepresentation")
    header = geometry.split("use super::*;", 1)[0]
    shape = between("layout/tree_shape.rs", "/// A field of a node the paint side reads.", "/// Writes the shape of one node, marking it in its chunk")
    # The algorithms stay original. Only expose three existing private
    # methods to the restricted fixture, which has no full ShapeWriter.
    for method in ("note", "note_chunk_written", "take_written_chunks"):
        old = f"    fn {method}("
        if shape.count(old) != 1:
            raise ValueError(f"unexpected pinned shape method: {method}")
        shape = shape.replace(old, f"    pub(crate) fn {method}(")

    # Keep the entire original enum/mask declarations and independent
    # classifier functions. No fake NodeData or retained style mirror.
    node_data = between("layout/node_data.rs", "/// The kinds of nodes that are not boxes", "/// Facts about what element a row")
    builder = between("layout/tree_builder.rs", "/// The display the box of `kind`", "pub(crate) fn element_layout_kind(")
    facts = between("layout/node_facts.rs", "/// Whether an element with the published construction facts", "/// The [`ElementFact`]s of the principal box")
    facts += between("layout/node_facts.rs", "/// The flags a row of `kind` is built with", "/// The facts of a node the questions above")
    facts += between("layout/node_facts.rs", "pub(crate) fn kind_is_text(", "pub(crate) fn kind_and_style_make_scroll_container(")
    facts += between("layout/node_facts.rs", "pub(crate) fn kind_is_box(", "/// A pass-scoped lens over one node")
    plan = between("layout/tree_plan/mod.rs", "/// What the style of a planned box says", "/// A box the planner makes")
    plan += between("layout/tree_plan/mod.rs", "/// The facts `display` alone decides.", "/// The slots of a fresh row")
    display = between("css/style_compute.rs", "/// The display a computed `display` value holds.", "/// The document's own style, computed from `defaults`.")
    # The genuine inherit-or-initial decision for one longhand, plus the
    # initial/unset test the upstream drive applies to an inherited fetch.
    # Only visibility and the one crate-relative property-metadata path are
    # adapted; the decision logic itself is staged byte-for-byte.
    decision = between("css/style_compute.rs", "/// The inherit-or-initial decision for one longhand", "// https://drafts.csswg.org/css-pseudo-4/#highlight-cascade\n// When any supported property")
    decision += between("css/style_compute.rs", "fn value_is_initial_or_unset(", "fn set_longhand_bit(")
    for old, new in (
        ("fn longhand_decision(", "pub(crate) fn longhand_decision("),
        ("fn value_is_initial_or_unset(", "pub(crate) fn value_is_initial_or_unset("),
        ("crate::css::property_metadata::property_id::COLOR",
         "libweb_css_parser::css::property_metadata::property_id::COLOR"),
    ):
        if decision.count(old) != 1:
            raise ValueError(f"unexpected pinned inheritance range: {old}")
        decision = decision.replace(old, new)
    inherited = (
        header
        + "use libweb_css_parser::css::css_enums::keyword;\n"
        + "use libweb_css_parser::css::property_metadata::property_is_inherited;\n\n"
        + decision
        + (Path(__file__).with_name("inherited-host.rs")).read_text()
    )
    # Keep the original alignment keyword resolution and fixed-point share
    # arithmetic. The restricted profile borrows the actual published
    # AlignmentValues payload instead of an as-yet unavailable full style view.
    # The view getters here are field reads; no keyword mapping is rewritten.
    alignment = originals["layout/box_alignment.rs"]
    alignment = alignment[:alignment.index("/// How a table cell aligns")]
    alignment += between("layout/box_alignment.rs", "/// https://drafts.csswg.org/css-align-3/#distribution-values\n#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub(crate) enum ContentDistribution", "#[cfg(test)]")
    alignment = alignment.replace("use super::*;", "use super::*;\nuse crate::css::computed_value_types::{AlignmentValues, OVERFLOW_ALIGNMENT_SAFE, OVERFLOW_ALIGNMENT_UNSAFE};\nuse libweb_css_parser::css::css_enums::{align_content, align_items, align_self, justify_content, justify_items, justify_self, webkit_box_align, webkit_box_pack};")
    alignment = alignment.replace("ComputedValuesView<'_>", "&AlignmentValues")
    getters = between("css/computed_value_views.rs", "    alignment: {\n        webkit_box_orient:", "\n}\n\nmacro_rules! reference_accessors")
    def direct_alignment_field(match):
        subject, name = match.groups()
        if not re.search(rf"^        {name}: (?:u8|bool) => {name},$", getters, re.MULTILINE):
            raise ValueError(f"non-direct pinned alignment accessor: {name}")
        return f"{subject}.{name}"
    alignment = re.sub(r"\b(style|container_style)\.((?:align_|justify_|webkit_box_)[a-z_]+)\(\)", direct_alignment_field, alignment)
    # Run the original four independent unit tests inside the native guest.
    tests = originals["layout/box_alignment.rs"].split("#[cfg(test)]\nmod tests {", 1)[1].rsplit("}", 1)[0]
    names = re.findall(r"    #\[test\]\n    fn ([a-z_]+)\(", tests)
    if len(names) != 4:
        raise ValueError("unexpected pinned alignment unit tests")
    alignment += "\nmod upstream_native_tests {" + tests.replace("    #[test]\n", "") + "\n    pub(super) fn run() {\n" + "".join(f"        {name}();\n" for name in names) + "    }\n}\n"
    alignment += "\npub(crate) fn run_original_tests() { upstream_native_tests::run(); }\n"
    # The full retained style now feeds the genuine block-context offset.
    # The narrower earlier alignment closure accepts its borrowed payload,
    # so adapt only the argument, not overflow/offset behavior.
    block_offset = between("layout/block_formatting_context.rs", "pub(crate) fn content_alignment_offset(", "impl<'pass> formatting_context::FormattingContextAlgorithm")
    block_offset = block_offset.replace("block_container_content_alignment(style)", "block_container_content_alignment(style.alignment())")
    # Real CSS 2.2 10.3.3 closure, specialized to a definite containing
    # width, LTR, normal block flow, no floats/tables/legends or orthogonal
    # sizing. Retain the upstream total, overconstraint and auto-margin
    # resolution logic; adapt only the facts unavailable in the fixture.
    zero = between("layout/block_formatting_context.rs",
                   "        // An auto margin that is not honoured",
                   "        let remaining_inline_size =")
    inline = between("layout/block_formatting_context.rs",
                     "        let compute = |input: Option<CssPixels>,",
                     "        let input_inline_size = if sized_as_replaced")
    inline = between_inline_normal_flow(inline)
    block_inline = """
pub(crate) fn resolve_native_auto_inline_margins(
    cells: &mut RootInputCells,
    style: ComputedValuesView<'_>,
    available_inline_size: CssPixels,
) {
    let remaining_inline_size = available_inline_size;
    let computed_margin_left = style.margin_left();
    let computed_margin_right = style.margin_right();
    let border_left_width = cells.border_left;
    let border_right_width = cells.border_right;
    let padding_left = cells.padding_left;
    let padding_right = cells.padding_right;
""" + zero + inline + """
    let input = cells.has_definite_inline_size.then_some(cells.content_inline_size);
    let mut margin_left = cells.margin_left;
    let mut margin_right = cells.margin_right;
    let mut margin_left_is_auto = computed_margin_left.is_auto();
    let mut margin_right_is_auto = computed_margin_right.is_auto();
    let size = compute(input, &mut margin_left, &mut margin_right,
                       &mut margin_left_is_auto, &mut margin_right_is_auto);
    assert!(!margin_left_is_auto && !margin_right_is_auto);
    cells.margin_left = margin_left;
    cells.margin_right = margin_right;
    cells.set_content_inline_size(size.expect("definite normal-flow width"));
}
"""
    margins = between("layout/block_formatting_context.rs", "/// Margins that collapse together", "/// The margins that collapse into the block-start margin")
    for method in ("with_margin", "with_margin_of_box", "collapsed_with", "collapsed_margin", "collapsed_margin_without_quirky_margins"):
        old = f"    fn {method}("
        if margins.count(old) != 1:
            raise ValueError(f"unexpected pinned margin method {method}")
        margins = margins.replace(old, f"    pub(crate) fn {method}(")
    margins = margins.replace("pub(super) fn rise_of_reads_above_box", "pub(crate) fn rise_of_reads_above_box")
    # Keep the upstream margin state transition for adjacent definite boxes.
    # The restricted host names its container with the real DOM slot rather
    # than a layout arena NodeSlotId; no NodeFacts or arena are fabricated.
    margin_state = between("layout/block_formatting_context.rs", "/// The margins that collapse into the block-start margin", "/// A flow always has the margin state")
    margin_state += between("layout/block_formatting_context.rs", "impl BlockMarginState {", "    /// The collapsed margin that stays inside")
    margin_state += between("layout/block_formatting_context.rs", "    pub(crate) fn has_open_top_margin_group(", "    /// Collapses the margins of a box with clearance") + "}\n"
    margin_state = margin_state.replace("block_container: Node", "block_container: usize").replace("root: Node", "root: usize")
    for method in ("of_flow_root", "collapse_margins_after_block_level_box"):
        old = f"    fn {method}("
        if margin_state.count(old) != 1:
            raise ValueError(f"unexpected pinned block margin method {method}")
        margin_state = margin_state.replace(old, f"    pub(crate) fn {method}(")
    margins += margin_state
    # Original fragment coordinate conversion: no synthetic FragmentLink.
    physical_offset = between("layout/fragment_tree.rs", "/// The physical offset of a content box of physical size", "/// A link the builder holds")
    physical_offset = physical_offset.replace("fn physical_offset(", "pub(crate) fn physical_offset(")
    fragment += physical_offset
    # Original alignment/last-line decisions; read the retained computed
    # style rather than constructing an unavailable layout arena StyleValues.
    text_alignment = between("layout/line_builder.rs", "pub(super) fn text_alignment_offset(",
                             "/// Whether any line of a block with this style may be justified")
    text_alignment = text_alignment.replace("pub(super) fn text_alignment_offset(", "fn text_alignment_offset(")
    text_alignment = text_alignment.replace("pub(super) fn aligned_line_start(", "pub(crate) fn aligned_line_start(")
    text_alignment = text_alignment.replace("style: StyleValues, uses_last_line_alignment", "style: ComputedValuesView<'_>, uses_last_line_alignment")
    # Actual upstream glyph ownership and one-line metrics; no fabricated
    # LineBoxData/arena, fallback or wrapping.
    line_glyphs = between("layout/line_box_fragment.rs", "pub(crate) const GLYPH_TEXT_TYPE_COMMON", "// The advance of a run's trailing whitespace")
    line_glyphs += between("layout/line_box.rs", "// NB: Keep the addition order shared with intrinsic sizing", "#[derive(Default)]\npub(super) struct FragmentEdges")
    line_glyphs += between("layout/line_builder.rs", "// https://drafts.csswg.org/css-inline-3/#inline-height", "    fn for_style(style: StyleValues") + "}\n"
    line_glyphs += between("layout/line_builder.rs", "pub(crate) fn font_metric_in_whole_pixels(", "// https://drafts.csswg.org/css-inline-3/#text-box-edge")
    line_glyphs = line_glyphs.replace("fn with_leading(", "pub(crate) fn with_leading(")
    # Preserve the original retained line metrics and glyph emission,
    # including the original physical-coordinate conversion. The real NodeSlotId
    # from LibCompositing is available; no synthetic layout arena is used.
    line_records = between("layout/inline_content.rs", "/// The <br> that ends a line,", "pub struct GlyphRunRecord {")
    line_records = line_records.replace("used_values::FfiCssPixelRect", "FfiCssPixelRect")
    # Pinned original retained glyph-run/cluster and fragment representations,
    # including their read-side geometry. Only the arena-dependent DOM mapper
    # is not staged: the restricted ASCII fixture has identity DOM offsets.
    line_records += between("layout/inline_content.rs", "impl PartialEq for GlyphRunRecord {", "/// The <br> that ends a line,")
    line_records += between("layout/inline_content.rs", "pub struct GlyphRunRecord {", "#[derive(Clone, Debug, Default, PartialEq, Eq)]\npub struct InlineBoxPieceRecord")
    line_records += between("layout/inline_content.rs", "impl FragmentRecord {", "    fn finish_text_offsets(")
    line_records += between("layout/inline_content.rs", "    pub(crate) fn offset(&self) -> (CssPixels, CssPixels) {", "pub(crate) struct PhysicalPlane<'content>")
    line_records += between("layout/formatting_context.rs", "/// First and last baseline sets derived for one box", "/// The baselines of a block container whose lines")
    line_records = line_records.replace("super::line_box_fragment::", "super::line_glyphs.").replace("super::line_glyphs.", "super::line_glyphs::")
    line_records = line_records.replace("super::line_builder::font_metric_in_whole_pixels", "super::line_glyphs::font_metric_in_whole_pixels").replace("formatting_context::DerivedBaselines", "DerivedBaselines").replace("used_values::FfiCssPixelPoint", "FfiCssPixelPoint")
    line_records = line_records.replace("    fn of(\n        mut glyphs:", "    pub(crate) fn of(\n        mut glyphs:").replace("pub(super) content_baselines:", "pub(crate) content_baselines:")
    line_glyphs += between("layout/line_box_fragment.rs", "// The advance of a run's trailing whitespace", "#[derive(Clone, Default, PartialEq)]\npub(crate) struct BlockEllipsisText")
    ascii_breaks = between("layout/text_chunker.rs", "// INTEROP: Use browser-compatible line-breaking rules for printable ASCII.", "/// Whether the line breaks between two characters of ordinary Latin text")
    ascii_breaks += between("layout/text_chunker.rs", "/// Mirrors LibUnicode's compute_ascii_line_boundaries()", "// A chunk while it is still being accumulated:")
    ascii_breaks = ascii_breaks.replace("fn ascii_line_break_at(", "pub(crate) fn ascii_line_break_at(").replace("fn ascii_line_break_at_whitespace_or_text_edge(", "pub(crate) fn ascii_line_break_at_whitespace_or_text_edge(")

    glyph_emission = between("painting/record/paint/text.rs", "pub(crate) struct GlyphRunEmission {", "pub(crate) fn glyph_run_emission(")
    glyph_emission += between("painting/record/paint/text.rs", "/// How to draw the glyphs bounded by", "pub(crate) fn paint_fragments_foreground<O: Observer>(")
    glyph_emission = glyph_emission.replace("crate::css::css_enums::writing_mode", "libweb_css_parser::css::css_enums::writing_mode")
    payload_builder = between("painting/display_list/recorder.rs", "pub struct CommandPayloadBuilder {", "#[derive(Clone, Debug, Default, PartialEq)]\npub struct ColorStops")
    payload_builder = payload_builder.replace("super::builder::COMMAND_ALIGNMENT", "libcompositing_rust::display_list::builder::COMMAND_ALIGNMENT")
    abspos = "type AutoPx = Option<CssPixels>;\n\n" + between("layout/abspos_engine.rs", "fn resolve_margin_or_auto(", "impl AbsposEngine<'_> {\n    fn auto_margin_overflow")
    abspos = abspos.replace("fn resolve_margin_or_auto(", "pub(crate) fn resolve_margin_or_auto(")
    for method in ("has_both_insets", "stretch_fit_size", "unresolved", "solve"):
        old = f"    fn {method}("
        if abspos.count(old) != 1:
            raise ValueError(f"unexpected pinned abspos method {method}")
        abspos = abspos.replace(old, f"    pub(crate) fn {method}(")
    return {Path(name): text.encode() for name, text in {
        "layout/mod.rs": "pub(crate) use libweb_css_parser::css::css_pixels::*;\npub(crate) use libweb_css_parser::css::css_enums::{direction, writing_mode};\npub(crate) mod geometry;\npub(crate) mod replaced_sizing;\npub(crate) mod used_values;\npub(crate) mod fragment_tree;\npub(crate) mod style_values;\npub(crate) mod node_data;\npub(crate) mod node_facts;\npub(crate) mod tree_builder;\npub(crate) mod tree_plan;\npub(crate) mod inherited_values;\npub(crate) mod counters;\npub(crate) mod box_alignment;\npub(crate) mod block_offset;\npub(crate) mod collapsed_margins;\npub(crate) mod block_inline;\npub(crate) mod text_alignment;\npub(crate) mod axis_equation;\npub(crate) mod line_glyphs;\npub(crate) mod glyph_payload;\npub(crate) mod line_records;\npub(crate) mod glyph_emission;\npub(crate) mod ascii_breaks;\n",
        "layout/inherited_values.rs": inherited,
        "layout/line_glyphs.rs": header + "use super::*;\n" + line_glyphs,
        "layout/line_records.rs": header + "use super::*;\nuse libcompositing_rust::node_slot_id::NodeSlotId;\n" + line_records,
        "layout/ascii_breaks.rs": header + "use ak::character_types::is_ascii_space;\n" + ascii_breaks,
        "layout/glyph_emission.rs": header + "use super::*;\nuse libgfx_rust::{FloatPoint, IntRect, GlyphRunOrientation};\n" + glyph_emission,
        "layout/glyph_payload.rs": header + "use libcompositing_rust::display_list::{Immutable, IntoBytes, builder::{DisplayListBuilder, HEADER_SIZE}, commands::*};\n" + payload_builder,
        "layout/box_alignment.rs": alignment,
        "layout/block_offset.rs": header + "use super::{CssPixels, box_alignment};\nuse crate::css::computed_value_views::ComputedValuesView;\n" + block_offset,
        "layout/collapsed_margins.rs": header + "use super::*;\n" + margins,
        "layout/text_alignment.rs": header + "use super::*;\nuse super::geometry::AvailableSize;\nuse crate::css::computed_value_views::ComputedValuesView;\nuse libweb_css_parser::css::css_enums::{text_align, text_align_last};\n" + text_alignment,
        "layout/block_inline.rs": header + "use super::*;\nuse super::used_values::RootInputCells;\nuse crate::css::computed_value_views::ComputedValuesView;\n" + block_inline,
        "layout/axis_equation.rs": header + "use super::*;\nuse crate::css::computed_value_types::ComputedLengthPercentageOrAuto;\n" + abspos,
        "layout/counters.rs": header + between("layout/counters.rs", "pub(crate) const LIST_ITEM_COUNTER_NAME:", "pub(super) fn list_item_counter_name"),
        "layout/style_values.rs": """// Anchor-positioning is not available in this restricted native profile.
// The computed sizing fixture explicitly refuses unresolved anchor input.
pub(crate) fn resolve_calc_with_unresolvable_anchor_functions(
    _: *const std::ffi::c_void, _: super::CssPixels,
) -> f64 {
    panic!("native sizing profile does not admit anchor positioning")
}
""",
        "layout/node_data.rs": header + node_data,
        "layout/node_facts.rs": header + "use super::node_data::{NodeKind, NodeFlag};\n\n" + facts,
        "layout/tree_builder.rs": header + "use super::node_data::{NodeKind, NodeFlag};\nuse crate::css::style::bridge::ElementBoxKind;\nuse libweb_css_parser::css::display::FfiDisplay;\nuse libweb_css_parser::css::style_value::{RetainedStyleValueData, StyleValueData};\n\n" + display + builder,
        "layout/tree_plan.rs": header + "use libweb_css_parser::css::display::FfiDisplay;\n\n" + plan,
        "layout/geometry.rs": geometry[:geometry.index(end)],
        "layout/cow_column.rs": originals["cow_column.rs"],
        "layout/fork_vec.rs": originals["fork_vec.rs"],
        "layout/shape_writes.rs": header + "use crate::fork_vec::ForkVec;\n\n" + shape,
        "layout/replaced_sizing.rs": originals["layout/replaced_sizing.rs"],
        "layout/fragment_tree.rs": header + "use super::*;\n" + fragment,
        "layout/used_values.rs": header + "use super::*;\n\n" + used,
        "painting/mod.rs": header + "pub(crate) mod host {\nuse crate::layout::used_values;\n" + paint + "}\n",
    }.items()}

def stage(source, destination):
    for rel, content in select(source).items():
        path = destination / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

def verify(source, destination):
    expected = select(source)
    actual = {p.relative_to(destination) for parent in ("layout", "painting") for p in (destination / parent).rglob("*") if p.is_file()}
    if actual != set(expected):
        raise ValueError("native layout closure file list differs")
    for rel, content in expected.items():
        p = destination / rel
        if p.is_symlink() or p.read_bytes() != content:
            raise ValueError(f"native layout closure differs: {rel}")
    return len(expected)

def self_test(source):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        for name in DIGESTS:
            path = root / ROOT / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source / ROOT / name, path)
        out = root / "closure"
        stage(root, out)
        verify(root, out)
        gen = out / "layout/geometry.rs"
        gen.write_bytes(gen.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated geometry accepted")
        stage(root, out)
        column = out / "layout/cow_column.rs"
        column.write_bytes(column.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated column accepted")
        stage(root, out)
        for relative in ("layout/ascii_breaks.rs", "layout/line_records.rs", "layout/glyph_emission.rs", "layout/fragment_tree.rs", "layout/used_values.rs", "layout/block_offset.rs", "layout/block_inline.rs", "layout/text_alignment.rs", "layout/fork_vec.rs", "layout/shape_writes.rs", "layout/node_data.rs", "layout/node_facts.rs", "layout/tree_builder.rs", "layout/tree_plan.rs", "layout/inherited_values.rs"):
            generated = out / relative
            generated.write_bytes(generated.read_bytes() + b"\n")
            try:
                verify(root, out)
            except ValueError:
                pass
            else:
                raise RuntimeError("modified generated layout shape source accepted")
            stage(root, out)
        for relative in ("layout/text_chunker.rs", "layout/formatting_context.rs", "layout/inline_content.rs", "painting/record/paint/text.rs", "layout/fragment_tree.rs", "layout/sizing_context.rs", "layout/counters.rs", "fork_vec.rs", "layout/tree_shape.rs", "layout/node_data.rs", "layout/node_facts.rs", "layout/tree_builder.rs", "layout/tree_plan/mod.rs", "css/style_compute.rs"):
            pin = root / ROOT / relative
            original_data = pin.read_bytes()
            pin.write_bytes(original_data + b"\n")
            try:
                select(root)
            except ValueError:
                pass
            else:
                raise RuntimeError("modified original layout shape source accepted")
            pin.write_bytes(original_data)
        source_column = root / ROOT / "cow_column.rs"
        original_column = source_column.read_bytes()
        source_column.write_bytes(original_column + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified original column accepted")
        source_column.write_bytes(original_column)
        pin = root / ROOT / "layout/replaced_sizing.rs"
        pin.write_bytes(pin.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified original layout source accepted")
