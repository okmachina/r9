"""Stage the exact pinned upstream inheritance decision and font-size computation.

The full style computation drive (cascade store, highlight pseudo-elements,
logical-alias pairing, zoom, absolutization) is not separable and is not
pretended to be here. What is separable, and staged unchanged below, is the
genuine decision the drive itself calls for every longhand --
`longhand_decision` (inherit / initial / unset / currentColor-on-color, over
the pinned inherited-property range) plus `value_is_initial_or_unset` -- and
the genuine `compute_font_size` with its absolute/relative-size helpers.
Property metadata (the inherited range) and the parsed initial values come
from the already-linked pinned parser crate (`property_is_inherited`,
`initial_value_handle`); they are not reimplemented or copied here.

Only visibility (`pub(crate)`) and the crate path of three references are
adapted, exactly as the layout overlay adapts `display_of` from this same
pinned file. The restricted host in inherited-host.rs supplies the parent
computed value the drive would read from its snapshot; it decides nothing
itself.
"""
from hashlib import sha256
from pathlib import Path
import shutil
import tempfile

ROOT = Path("Libraries/LibWeb/Rust/src")
DIGESTS = {
    # Same pinned file (and digest) the layout overlay already stages
    # `display_of` from.
    "css/style_compute.rs": "658bffbca8fa5ffff98f0bb49c03fae968e1171b62efbac54624f03f29d2c1df",
}


def select(source):
    originals = {}
    for name, digest in DIGESTS.items():
        path = source / ROOT / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing pinned inherited file: {path}")
        data = path.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"pinned inherited file differs: {path}")
        originals[name] = data.decode()

    def between(name, start, end):
        text = originals[name]
        if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
            raise ValueError(f"unexpected pinned inherited range: {name}")
        return text[text.index(start):text.index(end)]

    name = "css/style_compute.rs"
    header = originals[name].split("//!", 1)[0]
    decision = between(name, "/// The inherit-or-initial decision for one longhand",
                       "fn highlight_longhand_inherits(")
    # The highlight comment block belongs to the following function, which
    # is not staged; the decision range above ends at its signature, so
    # drop that trailing comment rather than orphaning it.
    marker = "\n// https://drafts.csswg.org/css-pseudo-4/#highlight-cascade\n"
    if decision.count(marker) != 1:
        raise ValueError("unexpected pinned inherited highlight boundary")
    decision = decision[:decision.index(marker)] + "\n"
    body = (
        between(name, "/// What computing a property that resolves to a number came to.",
                "/// What computing line-height came to")
        + between(name, "/// https://drafts.csswg.org/css-fonts-4/#absolute-size-mapping",
                  "/// A <relative-size> keyword is interpreted")
        + between(name, "/// A <relative-size> keyword is interpreted",
                  "/// Computes the font-size property from its absolutized value.")
        + decision
        + between(name, "fn value_is_initial_or_unset(", "fn set_longhand_bit(")
    )
    # Visibility only: the restricted host calls the same functions the
    # upstream drive calls.
    for old, new in (
        ("fn compute_font_size(", "pub(crate) fn compute_font_size("),
        ("fn longhand_decision(", "pub(crate) fn longhand_decision("),
        ("fn value_is_initial_or_unset(", "pub(crate) fn value_is_initial_or_unset("),
    ):
        if body.count(old) != 1:
            raise ValueError(f"unexpected pinned inherited visibility: {old}")
        body = body.replace(old, new)
    # Crate-path only: in the full crate these resolve through its own
    # `crate::css` re-exports of the pinned parser crate.
    for old, new, count in (
        ("crate::css::property_metadata::property_id::COLOR",
         "libweb_css_parser::css::property_metadata::property_id::COLOR", 1),
        ("crate::css::calc::resolve_calculated_length_without_context",
         "libweb_css_parser::css::calc::resolve_calculated_length_without_context", 1),
    ):
        if body.count(old) != count:
            raise ValueError(f"unexpected pinned inherited path: {old}")
        body = body.replace(old, new)
    if "crate::" in body:
        raise ValueError("unstaged crate path remains in inherited closure")
    text = (
        header
        + "use ak::math;\n"
        + "use libweb_css_parser::css::css_enums::keyword;\n"
        + "use libweb_css_parser::css::css_pixels::CssPixels;\n"
        + "use libweb_css_parser::css::property_metadata::property_is_inherited;\n"
        + "use libweb_css_parser::css::style_value::StyleValueData;\n\n"
        + body
    )
    return {
        Path("inherited.rs"): text.encode(),
        Path("inherited_host.rs"): Path(__file__).with_name("inherited-host.rs").read_bytes(),
    }


def stage(source, destination):
    for rel, content in select(source).items():
        path = destination / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)


def verify(source, destination):
    expected = select(source)
    for rel, content in expected.items():
        path = destination / rel
        if path.is_symlink() or not path.is_file() or path.read_bytes() != content:
            raise ValueError(f"native inherited closure differs: {rel}")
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
        generated = out / "inherited.rs"
        generated.write_bytes(generated.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated inherited closure accepted")
        stage(root, out)
        host = out / "inherited_host.rs"
        host.write_bytes(b"tamper")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated inherited host accepted")
        pin = root / ROOT / "css/style_compute.rs"
        pin.write_bytes(pin.read_bytes() + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified original inherited source accepted")
