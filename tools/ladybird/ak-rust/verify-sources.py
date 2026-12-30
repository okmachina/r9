#!/usr/bin/env python3
"""Verify actual selected source bytes against the pinned submodule checkout.

Only explicit, checked visibility and native replay adaptations are normalized.
"""
import argparse
import tempfile
from pathlib import Path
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
        "bsp_tree.rs", "image_frame.rs",
    ):
        paths[gfx + "src/" + path] = ()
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



def verify_sources(pristine, source, expected):
    """Scratch sources must equal the pristine submodule checkout,
    modulo explicitly checked visibility rules and recorded overlays."""
    for relative, rules in expected.items():
        original_path = pristine / relative
        if not original_path.is_file():
            raise ValueError(f"missing pinned source: {relative}")
        original = original_path.read_bytes()
        for declaration in rules:
            old = b"pub(crate) " + declaration
            new = b"pub " + declaration
            if original.count(old) != 1:
                raise ValueError(f"unexpected pinned declaration in {relative}: {old!r}")
            original = original.replace(old, new)
        if relative in OVERLAYS:
            original = OVERLAYS[relative](original)
        if (source / relative).read_bytes() != original:
            raise ValueError(f"pinned source differs: {relative}")
    return len(expected)


def self_test():
    """Check missing, changed-byte and overlay failures."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        pristine = root / "pristine"
        source = root / "src"
        pristine.mkdir()
        source.mkdir()
        (pristine / "one.rs").write_bytes(b"pub(crate) fn probe() {}\n")
        (source / "one.rs").write_bytes(b"pub fn probe() {}\n")
        wanted = {"one.rs": (b"fn probe(",)}
        if verify_sources(pristine, source, wanted) != 1:
            raise RuntimeError("positive source check failed")
        (source / "one.rs").write_bytes(b"pub fn probe() { 1 }\n")
        try:
            verify_sources(pristine, source, wanted)
        except ValueError:
            pass
        else:
            raise RuntimeError("changed-byte fixture accepted")
        (source / "one.rs").write_bytes(b"pub fn probe() {}\n")
        try:
            verify_sources(pristine, source, {"missing.rs": ()})
        except ValueError:
            pass
        else:
            raise RuntimeError("missing-source fixture accepted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pristine", type=Path, help="okmachina/ladybird submodule checkout")
    parser.add_argument("source", type=Path, help="scratch tree with recorded overlays")
    args = parser.parse_args()
    _, checkout = checked_source()
    if args.pristine.resolve() != checkout:
        parser.error("pristine input is not the verified Ladybird gitlink checkout")
    self_test()
    count = verify_sources(args.pristine, args.source, expected_files())
    print(f"Verified {count} pinned upstream sources against the submodule checkout")


if __name__ == "__main__":
    main()
