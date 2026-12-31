"""Pinned LibGfx font closure; native data is owned within the font service.

No libcore anonymous buffer, host font discovery or alternative IPC. The
WOFF/SFNT/face/metrics/cascade algorithms are the original upstream ones.
"""
from pathlib import Path

ROOT = Path("Libraries/LibGfx/Rust/src")
MODULES = (
    "face", "face_font", "font", "font_capitals", "font_database",
    "font_data", "font_metrics", "glyph_ink", "harfbuzz", "math_table",
    "text_layout", "text_shaping", "typeface",
)


def transform(relative, original):
    def replace(old, new):
        nonlocal original
        if original.count(old) != 1:
            raise ValueError(f"unexpected pinned font source in {relative}: {old!r}")
        original = original.replace(old, new)

    if relative == str(ROOT / "font_data.rs"):
        replace(
            b"use libcore_rust::anonymous_buffer::{AnonymousBuffer, SharedMemoryMapping, WritableSharedMemoryMapping};\n",
            b"",
        )
        start = b"/// What keeps font data in memory."
        end = b"/// An SFNT font,"
        replace(
            original[original.index(start):original.index(end)],
            b"/// An immutable, process-local font owned by the native font service.\n"
            b"/// No shared-memory or host font transport is enabled by this profile.\n"
            b"pub(crate) struct FontDataBacking(Box<[u8]>);\n\n",
        )
        start = b"impl From<FontDataInSharedMemory>"
        end = b"impl FontData {"
        replace(original[original.index(start):original.index(end)], b"")
        start = b"        let mut unpacked = None;"
        end = b"    /// The `FontDataBacking`"
        replace(original[original.index(start):original.index(end)], b"""        // Same trusted, bounded output profile as the native fontsrv.
        // WOFF2 may allocate decoder temporaries; this is not webfont admission.
        let mut unpacked: Option<Vec<u8>> = None;
        let memory = &mut unpacked;
        woff::unpack(file, move |size| {
            if size > 10 * 1024 * 1024 {
                return None;
            }
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(size).ok()?;
            bytes.resize(size, 0);
            Some(memory.insert(bytes).as_mut_slice())
        })?;
        unpacked
            .map(|bytes| FontDataBacking(bytes.into_boxed_slice()).into())
            .ok_or("Failed to allocate the font data")
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0.0
    }

""")
    elif relative == str(ROOT / "typeface.rs"):
        # The platform virtual methods remain genuine; their callers are
        # outside the native installed-font profile, not simulated here.
        for old, reason in (
            (b"    fn identity(&self) -> &PlatformFontIdentity;", b"native profile excludes platform font discovery and transport"),
            (b"    fn visit_glyph_outlines(", b"native profile excludes platform glyph outline callbacks"),
            (b"    pub(crate) fn source(&self)", b"native profile excludes upstream typeface source transport"),
            (b"    pub(crate) fn platform_font(&self)", b"native profile excludes host-installed platform fonts"),
        ):
            replace(old, b'    #[allow(dead_code, reason = "' + reason + b'")]\n' + old)
    elif relative == str(ROOT / "harfbuzz.rs"):
        # Only the two contour callbacks have no callers until text-on-path
        # joins the native Path profile; retain the exact ABI declarations.
        for declaration in (
            b"pub type HbDrawMoveToFunc",
            b"pub type HbDrawClosePathFunc",
            b"        pub fn hb_draw_funcs_set_move_to_func(",
            b"        pub fn hb_draw_funcs_set_close_path_func(",
        ):
            indent = b"        " if declaration.startswith(b"        ") else b""
            replace(declaration, indent + b'#[allow(dead_code, reason = "native text-on-path is not yet enabled")]\n' + declaration)
    elif relative == str(ROOT / "font.rs"):
        replace(b"base, second, &mut glyph)", b"base, second, &raw mut glyph)")
    elif relative == str(ROOT / "glyph_ink.rs"):
        old = b"                (&raw mut ink_extent).cast(),\n            )"
        replace(old, old + b";")
    return original


def stage(source):
    for module in MODULES:
        relative = str(ROOT / (module + ".rs"))
        path = source / relative
        path.write_bytes(transform(relative, path.read_bytes()))
