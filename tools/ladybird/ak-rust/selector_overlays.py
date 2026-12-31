"""Stage the original generic selector evaluator in the restricted native profile.

No selector algorithm is rewritten. The two complete matching modules and
compiler enum/mapping are original bytes. Three small exact declarations or
helper ranges from the larger engine modules are extracted to avoid compiling
unrelated projection, cache, layout, and transport dependencies. The source
digests bind every extraction to the reviewed upstream pin. The caller must
also verify the actual fork gitlink and source provenance.
"""
from hashlib import sha256
import shutil
import tempfile
from cascade_overlays import DIGESTS as CASCADE_DIGESTS, ROOT as CASCADE_ROOT, select as select_cascade
from pathlib import Path
from sizing_overlays import DIGESTS as SIZING_DIGESTS, ROOT as SIZING_ROOT, select as select_sizing

ROOT = Path("Libraries/LibWeb/Rust/src/css/style")
DIGESTS = {
    "selector_evaluation.rs": "007dcb2e36558512df6ab2570759a5d90ed9e3a37104c2e47d717ccd83c570f8",
    "component_matching.rs": "82bc082896b0f4da09d2f62f76a5225266a57255c939204b9e1e3c634b2d6d64",
    "compiler.rs": "c17354022b133316636f29af4898fcabcaf7cf3d07c4b32e526fc0dc1dbc5407",
    "bridge.rs": "0a7f0ade172eeeada03dd4f90ebcf1d80c9ebeca7e03168d823b24013bdaec50",
    "selector.rs": "1f932a8ec4b25b73b6372e425fc7e1cd5de3a5e6c503f2232806eef13aa62c83",
    "tree.rs": "715e4cdf53f7246b77c5d2dedd5c6a359f5852c54b2e64f46b28da96a72544fb",
}

def select(source):
    originals = {}
    for name, digest in DIGESTS.items():
        path = source / ROOT / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing or nonregular pinned selector file: {path}")
        data = path.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"pinned selector file differs: {path}")
        originals[name] = data.decode()

    def between(name, start, end):
        text = originals[name]
        if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
            raise ValueError(f"unexpected pinned selector declaration range: {name}")
        return text[text.index(start):text.index(end)]

    header = originals["selector.rs"].split("//!", 1)[0]
    files = {name: originals[name] for name in ("selector_evaluation.rs", "component_matching.rs", "compiler.rs")}
    files["selector.rs"] = (
        header
        + "pub use crate::css::selector::Specificity;\n"
        + between("selector.rs", "/// An `an+b` positional test", "/// Why a match evaluation")
        + between("selector.rs", "/// `index` is a 1-based position", "#[cfg(test)]\nmod tests")
    )
    files["tree.rs"] = (
        header + "use std::num::NonZeroU32;\n\n"
        + between("tree.rs", "/// Document-local identity of an element or a text node.", "define_id! {\n    /// Identity of a tree scope")
    )
    files["bridge.rs"] = (
        header + "use super::compiler::ImplicitScopeRoot;\n\n"
        + between("bridge.rs", "pub const FIRST_ELEMENT_REFERENCE_PSEUDO_ELEMENT_KIND", "/// The element facts the style computation")
        + between("bridge.rs", "/// What a layout row records about the element", "/// The unit of an entry in the parsed")
        + between("bridge.rs", "#[derive(Clone, Default)]\npub(crate) struct BoundScopeChain", "// NB: The arenas of the levels")
    )
    files["mod.rs"] = """pub(crate) use libweb_css_parser::css::style::{index,atoms::process_atoms,index::StyleAtomID};
pub(crate) use libcompositing_rust::fast_hash;
pub(crate) mod input_types {
    pub use libweb_css_parser::css::style::input_types::*;
    pub use super::element_kind::ElementDeclarationKind;
}
pub(crate) mod cascade;
pub(crate) mod element_kind;
pub(crate) mod pipeline;
pub(crate) mod selector;
pub(crate) mod tree;
pub(crate) mod compiler;
pub(crate) mod bridge;
pub(crate) mod selector_evaluation;
pub(crate) mod component_matching;
"""
    result = {Path("style") / k: v.encode() for k, v in files.items()}
    result[Path("mod.rs")] = b"pub(crate) use libweb_css_parser::css::{css_tokenizer,selector,selector_arena,css_pixels};\npub(crate) mod style;\npub(crate) mod cascaded_properties;\n"
    result.update(select_cascade(source))
    result.update(select_sizing(source))
    result[Path("style/mod.rs")] += b"pub(crate) mod native_environment;\npub(crate) mod animations;\n"
    result[Path("style/mod.rs")] = result[Path("style/mod.rs")].replace(b"pub use super::element_kind::ElementDeclarationKind;", b"pub use super::element_kind::ElementDeclarationKind;\n    pub use super::native_environment::StyleEnvironment;")
    result[Path("style/tree.rs")] += result.pop(Path("style/tree-scope.rs"))
    # Reuse the already-pinned upstream ID macro in the tree module.
    result[Path("style/tree.rs")] = b"use super::pipeline::rule_store::define_id;\n" + result[Path("style/tree.rs")]
    result[Path("style/pipeline/rule_store.rs")] += result.pop(Path("style/pipeline/custom-declaration.rs"))
    result[Path("style/pipeline/rule_store.rs")] += b"\npub(crate) use define_id;\n"
    result[Path("style/pipeline/mod.rs")] += b"pub(crate) mod records;\npub(crate) use records::{RareSetFacts,RareStyleFacts,CustomDeclarations};\n"
    result[Path("mod.rs")] += b"pub(crate) mod computed_longhand_table;\npub(crate) mod table_group_builder;\npub(crate) use libweb_css_parser::css::declaration_block;\n"

    result[Path("style/mod.rs")] += b"pub(crate) mod custom_property_cascade;\n"
    result[Path("mod.rs")] += b"pub(crate) mod custom_properties;\n"
    result[Path("mod.rs")] += b"pub(crate) use libweb_css_parser::css::{css_enums,style_value,style_compute,calc,calc_size,serialize,display,retained_fly_string,property_metadata,color_resolution};\npub(crate) mod computed_value_types;\npub(crate) mod computed_values;\npub(crate) mod computed_value_views;\npub(crate) mod sizing_profile;\n"
    return result

def stage(source, destination):
    for rel, content in select(source).items():
        path = destination / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

def verify(source, destination):
    expected = select(source)
    actual = {p.relative_to(destination) for p in destination.rglob("*") if p.is_file()}
    if actual != set(expected):
        raise ValueError("native selector closure file list differs")
    for rel, content in expected.items():
        path = destination / rel
        if path.is_symlink() or path.read_bytes() != content:
            raise ValueError(f"native selector closure differs: {rel}")
    return len(expected)

def self_test(source):
    # Exercise the checked generator and the verifier's two independent
    # tampering boundaries without ever altering the actual source tree.
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / ROOT).mkdir(parents=True)
        for name in DIGESTS:
            shutil.copyfile(source / ROOT / name, root / ROOT / name)
        for name in CASCADE_DIGESTS:
            path = root / CASCADE_ROOT / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source / CASCADE_ROOT / name, path)
        for name in SIZING_DIGESTS:
            path = root / SIZING_ROOT / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source / SIZING_ROOT / name, path)
        out = root / "closure"
        stage(root, out)
        verify(root, out)
        generated = out / "style/component_matching.rs"
        generated.write_bytes(generated.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated selector closure accepted")
        stage(root, out)
        (out / "style/pipeline/longhand.rs").write_bytes(b"tamper")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated cascade closure accepted")
        stage(root, out)
        generated = out / "computed_value_views.rs"
        generated.write_bytes(generated.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated sizing closure accepted")
        stage(root, out)
        published_group = out / "computed_values.rs"
        published_group.write_bytes(published_group.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated sizing group closure accepted")
        stage(root, out)
        generated_store = out / "custom_properties.rs"
        generated_store.write_bytes(generated_store.read_bytes() + b"\n")
        try:
            verify(root, out)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified generated custom property store accepted")
        stage(root, out)
        custom_original = root / SIZING_ROOT / "custom_properties.rs"
        custom_data = custom_original.read_bytes()
        custom_original.write_bytes(custom_data + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified upstream custom property store accepted")
        custom_original.write_bytes(custom_data)
        sizing_original = root / SIZING_ROOT / "computed_values.rs"
        original_data = sizing_original.read_bytes()
        sizing_original.write_bytes(original_data + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified upstream sizing accepted")
        sizing_original.write_bytes(original_data)
        cascade_original = root / CASCADE_ROOT / "style/pipeline/cascade.rs"
        original_data = cascade_original.read_bytes()
        cascade_original.write_bytes(original_data + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified upstream cascade accepted")
        cascade_original.write_bytes(original_data)
        original = root / ROOT / "selector_evaluation.rs"
        original.write_bytes(original.read_bytes() + b"\n")
        try:
            select(root)
        except ValueError:
            pass
        else:
            raise RuntimeError("modified upstream selector source accepted")
