#!/usr/bin/env python3
"""Verify actual selected source bytes in a single pass over the pinned tarball.

The caller verifies the exact committed gitlink and Git-object archive
before extraction and before this comparison. Only explicit, checked visibility, mechanical lint and native replay adaptations are normalized.
"""
import argparse
import io
import tempfile
from pathlib import Path
import tarfile
from replay_overlays import OVERLAYS
from source_pin import checked_source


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
        "host/mod.rs", "host/replay.rs", "force_dark.rs",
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
    return paths


def verify_sources(archive, prefix, source, expected):
    wanted = {prefix + "/" + relative: (relative, rules) for relative, rules in expected.items()}
    seen = set()
    with tarfile.open(archive, mode="r|gz") as members:
        for member in members:
            if member.name not in wanted:
                continue
            if member.name in seen or not member.isfile():
                raise ValueError(f"duplicate or nonregular pinned archive member: {member.name}")
            seen.add(member.name)
            relative, rules = wanted[member.name]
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
            if (source / relative).read_bytes() != original:
                raise ValueError(f"pinned source differs: {relative}")
    missing = sorted(wanted.keys() - seen)
    if missing:
        raise ValueError(f"missing pinned source members: {missing}")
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
    args = parser.parse_args()
    pin, _ = checked_source()
    if args.pin != pin:
        parser.error("archive pin differs from verified committed gitlink")
    self_test()
    count = verify_sources(args.archive, "ladybird-" + args.pin, args.source, expected_files())
    print(f"Verified {count} pinned upstream sources in one archive pass")


if __name__ == "__main__":
    main()
