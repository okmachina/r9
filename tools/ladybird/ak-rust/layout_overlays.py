"""Stage exact pinned native layout geometry and replaced-size algorithm.

Do not pretend the unrelated layout arena/formatting-context closure is
available. Extract complete independent upstream code ranges, retaining
the actual original geometry methods and natural-size FFI declarations.
"""
from hashlib import sha256
from pathlib import Path
import shutil
import tempfile

ROOT = Path("Libraries/LibWeb/Rust/src")
DIGESTS = {
    "fork_vec.rs": "622218d78a8a7cc5ae5777914f59d249ca35f70d4a88ad7b94d52d2a7e7c543c",
    "layout/tree_shape.rs": "118f5cbec2511c064d9277a4a86580d65e61de111477ca563726d4303d50c639",
    "cow_column.rs": "d98cd64a947f83c283d5e05a8ebaad236ea4e892d2db790db25c3e4065b9c355",
    "layout/geometry.rs": "a3e6359bf373a38a9119937d174745c63fa9ed7054b5cff02d23f5e141db2d75",
    "layout/replaced_sizing.rs": "0ab1aa8ca0c680d7393c75fccfa958ad3df66bdbea605f2d90490294c62e6570",
    "layout/used_values.rs": "85249938e252ed4952c0690eac48be38c01d3aa258e97c0edfddacd341adbecc",
    "painting/host/paint.rs": "31e58519059f5161098b062ad343c90a56e5336f0b6b1320a0458c2dc229e6de",
}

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

    return {Path(name): text.encode() for name, text in {
        "layout/mod.rs": "pub(crate) use libweb_css_parser::css::css_pixels::*;\npub(crate) use libweb_css_parser::css::css_enums::{direction, writing_mode};\npub(crate) mod geometry;\npub(crate) mod replaced_sizing;\npub(crate) mod used_values;\npub(crate) mod style_values;\n",
        "layout/style_values.rs": """// Anchor-positioning is not available in this restricted native profile.
// The computed sizing fixture explicitly refuses unresolved anchor input.
pub(crate) fn resolve_calc_with_unresolvable_anchor_functions(
    _: *const std::ffi::c_void, _: super::CssPixels,
) -> f64 {
    panic!("native sizing profile does not admit anchor positioning")
}
""",
        "layout/geometry.rs": geometry[:geometry.index(end)],
        "layout/cow_column.rs": originals["cow_column.rs"],
        "layout/fork_vec.rs": originals["fork_vec.rs"],
        "layout/shape_writes.rs": header + "use crate::fork_vec::ForkVec;\n\n" + shape,
        "layout/replaced_sizing.rs": originals["layout/replaced_sizing.rs"],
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
        for relative in ("layout/fork_vec.rs", "layout/shape_writes.rs"):
            generated = out / relative
            generated.write_bytes(generated.read_bytes() + b"\n")
            try:
                verify(root, out)
            except ValueError:
                pass
            else:
                raise RuntimeError("modified generated layout shape source accepted")
            stage(root, out)
        for relative in ("fork_vec.rs", "layout/tree_shape.rs"):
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
