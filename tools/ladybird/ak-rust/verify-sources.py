#!/usr/bin/env python3
"""Verify actual selected source bytes in a single pass over the pinned tarball.

The caller generates the archive from the verified gitlink commit before extraction and comparison. Only explicit, checked visibility, mechanical lint and native replay adaptations are normalized.
"""
import argparse
import io
import tempfile
from pathlib import Path
import tarfile
from replay_overlays import OVERLAYS
from source_pin import checked_source
from css_overlays import transform as css_transform, verify_foldhash
from selector_overlays import DIGESTS, ROOT, verify as verify_selector, self_test as selector_self_test
from cascade_overlays import DIGESTS as CASCADE_DIGESTS, ROOT as CASCADE_ROOT
from sizing_overlays import DIGESTS as SIZING_DIGESTS, ROOT as SIZING_ROOT
from layout_overlays import DIGESTS as LAYOUT_DIGESTS, ROOT as LAYOUT_ROOT, verify as verify_layout, self_test as layout_self_test
from font_overlays import MODULES as FONT_MODULES, ROOT as FONT_ROOT, transform as font_transform


def expected_files():
    gfx = "Libraries/LibGfx/Rust/"
    comp = "Libraries/LibCompositing/Rust/src/"
    paths = {gfx + "cbindgen.toml": ()}
    for path in (
        "png_encoder.rs", "ipc.rs", "matrix.rs", "matrix/columns.rs", "simd.rs",
        "trigonometry.rs", "geometry.rs", "color.rs", "corner_radii.rs", "paint_enums.rs",
        "path/arcs.rs", "path/curves.rs", "path/geometry.rs", "path/hit_test.rs",
        "path/measure.rs", "path/stroke.rs", "path/ffi.rs", "path/svg_text.rs",
        "bsp_tree.rs", "image_frame.rs", "sfnt.rs", "woff2.rs",
    ):
        paths[gfx + "src/" + path] = ()
    paths[gfx + "src/woff.rs"] = (b"fn unpack<",)
    for module in FONT_MODULES:
        paths[str(FONT_ROOT / (module + ".rs"))] = ()
    paths["Libraries/LibGfx/RustProcessState.cpp"] = ()
    paths["Libraries/LibGfx/TextLayout.cpp"] = ()
    paths["Libraries/LibGfx/RasterizerData.cpp"] = ()
    paths["Libraries/LibGfx/RasterizerData.h"] = ()
    for fixture in (
        "LibGfx/test-inputs/woff/valid.woff",
        "LibGfx/test-inputs/woff/decompressed_table_too_long.woff",
        "LibGfx/test-inputs/woff/invalid_sfnt_size.woff",
        "LibGfx/test-inputs/woff2/incorrect_compressed_size.woff2",
        "LibGfx/test-inputs/woff2/incorrect_sfnt_size.woff2",
        "LibGfx/test-inputs/woff2/invalid_numtables.woff2",
        "LibWeb/Assets/FiraCode-Latin.woff2", "LibWeb/Assets/FiraCode-LICENSE.txt",
    ):
        paths["Tests/" + fixture] = ()
    for path in (
        "node_slot_id.rs", "visual_context/scroll_state.rs", "visual_context/scroll_table.rs",
        "visual_context/visual_animations.rs", "easing.rs", "filter_bytes.rs",
        "visual_context/ffi_types.rs", "animation_timing/mod.rs",
        "animation_timing/calculations.rs", "animation_timing/effect_timing.rs",
        "animation_timing/playback.rs", "animation_timing/time_value.rs", "css_pixels.rs",
        "fast_hash.rs", "display_list/chunks.rs", "display_list/nested_records.rs",
        "display_list/record_fields.rs", "display_list/tape.rs",
        "display_list/animated_transform_spaces.rs", "display_list/depth_sorted_plan.rs",
        "display_list/effect_geometry.rs", "display_list/layers.rs", "display_list/placement.rs",
        "display_list/plane_spaces.rs", "display_list/raster_caches.rs", "display_list/reach.rs",
        "display_list/replay.rs", "display_list/storage.rs", "display_list/summary.rs",
        "display_list/tile_keys.rs", "display_list/tiles.rs", "display_list/window_server_placement.rs",
        "host/mod.rs", "host/replay.rs", "force_dark.rs", "font_description.rs",
    ):
        paths[comp + path] = ()
    paths[comp + "visual_animation.rs"] = (b"fn values_padded_with_zeros(",)
    paths[comp + "visual_context/queries.rs"] = (
        b"struct BackdropReader", b"effect_with_backdrop_filter:",
        b"fn backdrop_reader_by_reading_effect_index(", b"struct NestingOfLiveEffects",
        b"fn of(tree: &'a VisualContextTree)", b"fn is_or_is_inside(",
    )
    paths[comp + "visual_context/world_transforms.rs"] = (b"fn raster_inputs(",)
    paths[comp + "visual_context/transforms_in_motion.rs"] = (b"fn largest_axis_scale(",)
    # Every original parser source and manifest is verified by the complete
    # prefix below. These original JSON/TXT/C++ inputs drive its generator.
    for name in (
        "Descriptors.json", "Enums.json", "EnvironmentVariables.json",
        "Keywords.json", "LogicalPropertyGroups.json", "MathFunctions.json",
        "MediaFeatures.json", "Properties.json", "PseudoElementPropertyGroups.txt",
        "PseudoElements.json", "TransformFunctions.json", "Units.json",
    ):
        paths["Libraries/LibWeb/CSS/" + name] = ()
    paths["Libraries/LibWeb/CSS/Default.css"] = ()
    paths["Tests/LibWeb/Ref/input/color-rgb.html"] = ()
    paths["Tests/LibWeb/Ref/expected/color-rgb-ref.html"] = ()
    paths["Tests/LibWeb/Ref/input/color-hwb.html"] = ()
    paths["Tests/LibWeb/Ref/expected/color-hwb-ref.html"] = ()
    paths["Tests/LibWeb/Ref/input/color-oklch.html"] = ()
    paths["Tests/LibWeb/Ref/expected/color-oklch-ref.html"] = ()
    paths["LICENSE"] = ()
    paths["Libraries/LibGfx/Color.cpp"] = ()
    paths["Libraries/LibWebCommon/Rust/src/mime_sniff/mod.rs"] = ()
    paths["Libraries/LibURL/Rust/src/url/blob_url_entry.rs"] = ()
    for name in DIGESTS:
        paths[str(ROOT / name)] = ()
    for name in CASCADE_DIGESTS:
        paths[str(CASCADE_ROOT / name)] = ()
    for name in LAYOUT_DIGESTS:
        paths[str(LAYOUT_ROOT / name)] = ()
    for name in SIZING_DIGESTS:
        paths[str(SIZING_ROOT / name)] = ()
    return paths


def verify_sources(archive, prefix, source, expected, whole_prefixes=()):
    wanted = {prefix + "/" + relative: (relative, rules) for relative, rules in expected.items()}
    seen = set()
    whole_seen = set()
    with tarfile.open(archive, mode="r|gz") as members:
        for member in members:
            relative = member.name.removeprefix(prefix + "/")
            whole = relative != member.name and any(
                relative.startswith(directory + "/") for directory in whole_prefixes
            )
            if member.name not in wanted and not whole:
                continue
            if whole and member.isdir():
                continue
            if member.name in seen or not member.isfile():
                raise ValueError(f"duplicate or nonregular pinned archive member: {member.name}")
            seen.add(member.name)
            if whole:
                whole_seen.add(relative)
            relative, rules = wanted.get(member.name, (relative, ()))
            with members.extractfile(member) as stream:
                original = stream.read()
            for declaration in rules:
                old = b"pub(crate) " + declaration
                new = b"pub " + declaration
                if original.count(old) != 1:
                    raise ValueError(f"unexpected pinned declaration in {relative}: {old!r}")
                original = original.replace(old, new)
            if relative == "Libraries/LibGfx/Rust/src/woff2.rs":
                for old, new in (
                    (b"for glyph_index in 0..usize::from(num_glyphs) {",
                     b"for (glyph_index, x_min) in info.x_mins.iter_mut().enumerate() {"),
                    (b"info.x_mins[glyph_index] = i16::from_be_bytes([high, low]);",
                     b"*x_min = i16::from_be_bytes([high, low]);"),
                ):
                    if original.count(old) != 1:
                        raise ValueError(f"unexpected pinned WOFF2 loop in {relative}: {old!r}")
                    original = original.replace(old, new)
            if relative in OVERLAYS:
                original = OVERLAYS[relative](original)
            original = css_transform(relative, original)
            original = font_transform(relative, original)
            if (source / relative).read_bytes() != original:
                raise ValueError(f"pinned source differs: {relative}")
    missing = sorted(wanted.keys() - seen)
    if missing:
        raise ValueError(f"missing pinned source members: {missing}")
    actual_whole = {
        str(p.relative_to(source))
        for directory in whole_prefixes
        for p in (source / directory).rglob("*")
        if p.is_file()
    }
    if actual_whole != whole_seen:
        raise ValueError("actual parser source file list differs from pinned archive")
    return len(seen)


def self_test():
    """Check missing, duplicate, nonregular, changed-byte and overlay failures."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        source = root / "src"
        source.mkdir()
        local = source / "one.rs"
        local.write_bytes(b"pub fn probe() {}\n")
        archive = root / "pin.tar.gz"

        def make(entries):
            with tarfile.open(archive, "w:gz") as tar:
                for name, data, kind in entries:
                    member = tarfile.TarInfo(name)
                    member.type = kind
                    if member.isfile():
                        member.size = len(data)
                        tar.addfile(member, io.BytesIO(data))
                    else:
                        tar.addfile(member)

        entry = ("pin/one.rs", b"pub(crate) fn probe() {}\n", tarfile.REGTYPE)
        wanted = {"one.rs": (b"fn probe(",)}
        make([entry])
        if verify_sources(archive, "pin", source, wanted) != 1:
            raise RuntimeError("positive source check failed")
        for entries in (
            [],
            [entry, entry],
            [("pin/one.rs", b"pub(crate) fn probe() { 1 }\n", tarfile.REGTYPE)],
            [("pin/one.rs", b"pub fn probe() {}\n", tarfile.REGTYPE)],
            [("pin/one.rs", b"", tarfile.DIRTYPE)],
        ):
            make(entries)
            try:
                verify_sources(archive, "pin", source, wanted)
            except ValueError:
                pass
            else:
                raise RuntimeError(f"invalid provenance fixture accepted: {entries!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("pin")
    parser.add_argument("source", type=Path)
    parser.add_argument("--foldhash", required=True, type=Path)
    args = parser.parse_args()
    pin, _ = checked_source()
    if args.pin != pin:
        parser.error("archive pin differs from verified committed gitlink")
    self_test()
    count = verify_sources(
        args.archive, "ladybird-" + args.pin, args.source, expected_files(),
        ("Libraries/LibWeb/CSS/Parser/Rust",),
    )
    verify_foldhash(args.source, args.foldhash)
    selector_self_test(args.source)
    verified_selector = verify_selector(args.source, args.source / "r9-mixed/src/css")
    print(f"Verified {verified_selector} exact generated selector/cascade closure files")
    layout_self_test(args.source)
    verified_layout = verify_layout(args.source, args.source / "r9-mixed/src")
    print(f"Verified {verified_layout} exact generated layout closure files")
    print(f"Verified {count} pinned upstream sources in one archive pass")


if __name__ == "__main__":
    main()
