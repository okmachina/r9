"""Checked native replay source-local adaptations, shared with provenance check."""

GFX_IMAGE = "Libraries/LibGfx/Rust/src/image_frame.rs"
RASTER_CACHES = "Libraries/LibCompositing/Rust/src/display_list/raster_caches.rs"


def replace(text, old, new, count=1):
    if text.count(old) != count:
        raise ValueError(f"unexpected pinned replay overlay anchor: {old!r}")
    return text.replace(old, new)


def image_overlay(data):
    text = data.decode()
    # Local retain/release, immutable pixels and image identity are actual
    # upstream code. Do not enable the C++ descriptor-transfer transport.
    for line in (
        "use libipc_rust::cpp_connection::{RawAttachment, encode_for_cpp};",
        "use libipc_rust::wire::{Decode, Decoder, Encode};",
    ):
        text = replace(text, line, '#[cfg(not(target_os = "r9"))]\n' + line)
    for name in ("ladybird_gfx_decoded_image_frame_receive", "ladybird_gfx_decoded_image_frame_send"):
        anchor = f"    fn {name}("
        text = replace(text, anchor, '    #[cfg(not(target_os = "r9"))]\n' + anchor)
    for anchor in ("    pub fn receive(", "    pub fn receive_with_id(", "    pub fn to_message<"):
        text = replace(text, anchor, '    #[cfg(not(target_os = "r9"))]\n' + anchor)
    return text.encode()


def cache_overlay(data):
    text = data.decode()
    # Upstream's own deterministic map for bounded internal numeric image
    # IDs/tile hashes only. Preserve native CSPRNG failure for security use.
    text = replace(text, "use std::collections::{HashMap, HashSet};",
                   '#[cfg(target_os = "r9")]\nuse crate::fast_hash::{FastMap as HashMap, FastSet as HashSet};\n'
                   '#[cfg(not(target_os = "r9"))]\nuse std::collections::{HashMap, HashSet};')
    text = replace(text, "HashMap::new()", "HashMap::default()", 3)
    # Same monotonic clock/idle duration through genuine AK's native clock
    # implementation. std::time::Instant is unavailable on restricted std.
    text = replace(text, "use std::time::{Duration, Instant};",
                   '#[cfg(target_os = "r9")]\nuse ak::time::{Duration, MonotonicTime as Instant};\n'
                   '#[cfg(not(target_os = "r9"))]\nuse std::time::{Duration, Instant};')
    text = replace(text, "const IDLE_DURATION: Duration = Duration::from_millis(250);",
                   '#[cfg(target_os = "r9")]\nconst IDLE_DURATION: Duration = Duration::from_milliseconds(250);\n'
                   '#[cfg(not(target_os = "r9"))]\nconst IDLE_DURATION: Duration = Duration::from_millis(250);')
    return text.encode()


OVERLAYS = {GFX_IMAGE: image_overlay, RASTER_CACHES: cache_overlay}


def apply_replay_overlays(source):
    for file, overlay in OVERLAYS.items():
        path = source / file
        path.write_bytes(overlay(path.read_bytes()))


def force_dark_overlay(data):
    # Upstream's trailing bool guard and fallthrough are equivalent to
    # this expression; the pinned nightly flags the former needless_bool.
    text = data.decode()
    return replace(text, """    if features.color_buckets_ratio < LOW_COLOR_COUNT[features.is_colorful as usize] {
        return true;
    }

    false""", "    features.color_buckets_ratio < LOW_COLOR_COUNT[features.is_colorful as usize]").encode()


OVERLAYS["Libraries/LibCompositing/Rust/src/force_dark.rs"] = force_dark_overlay
