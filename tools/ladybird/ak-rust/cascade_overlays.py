"""Exact native cascade priority and longhand winner closure for a finite host.

The original retained cascade is not replaced: its actual priority and
longhand_below implementation are staged unchanged; the r9 fixture provides
only rule blocks from real parsed declarations and actual matched selectors.
"""
from hashlib import sha256
from pathlib import Path

ROOT = Path("Libraries/LibWeb/Rust/src/css")
DIGESTS = {
    'style/cascade.rs': '37d1bcd17e4643da736b34535fe772d000e5ffa0b27de0c31930e1e3514584f2',
    'style/pipeline/cascade.rs': 'caf681d30d56c09eca5205746601b4a39c80187b426dee08a7c65a8e534dd1d6',
    'style/pipeline/rule_store/identities.rs': '9873f93bf85e0351d5c53740d0ad9608090d014d88aa780a6a216b3ab245b030',
    'style/mod.rs': '426ad6343cbf9cdda9d4aeb0d7ab8f95f16e87dbaaa174819fcb3ed7fb5bb6e8',
    'style/input_types.rs': '5e9248b54550632a7297ccef6065f2c0ae76432ee094db66f191706b3b902263',
    'cascaded_properties.rs': '8b2a277b5e56769f9a758aef059fb044c3c8dccbdb67fa130cbced4f36d29570',
}

def select(source):
    originals = {}
    for name, digest in DIGESTS.items():
        path = source / ROOT / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing pinned cascade file: {path}")
        data = path.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"pinned cascade file differs: {path}")
        originals[name] = data.decode()

    def between(name, start, end):
        text = originals[name]
        if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
            raise ValueError(f"unexpected pinned cascade range: {name}")
        return text[text.index(start):text.index(end)]

    header = originals["style/cascade.rs"].split("//!", 1)[0]
    files = {
        Path("style/cascade.rs"): originals["style/cascade.rs"].split("#[cfg(test)]\nmod tests", 1)[0],
        Path("cascaded_properties.rs"): header + between("cascaded_properties.rs",
            "/// Mirrors the C++ `enum class CascadeOrigin : u8`.", "/// A layer name is an interned fly string"),
        Path("style/pipeline/rule_store.rs"): header + between("style/mod.rs",
            "macro_rules! define_id {", "pub(crate) mod animations;") + between("style/pipeline/rule_store/identities.rs",
            "define_id! {\n    /// Semantic identity of a rule", "impl RuleID {"),
        Path("style/element_kind.rs"): header + between("style/input_types.rs",
            "/// Declarations sourced from one style node", "/// The tree relations of one style node"),
        Path("style/pipeline/longhand.rs"): header + between("style/pipeline/cascade.rs",
            "/// The declaration that won one longhand.", "/// What the cascades of a pass decided.")
            + between("style/pipeline/cascade.rs", "/// A declaration of `revert` or `revert-layer`",
            "/// The best declaration of one custom property so far") + "impl Cascade {\n"
            + between("style/pipeline/cascade.rs", "    /// The declaration of `property` or its counterpart",
            "    /// What [`Self::longhand_below`] says") + "}\n",
        Path("style/pipeline/mod.rs"): "pub(crate) mod rule_store;\npub(crate) mod restricted_longhand;\n",
        Path("style/pipeline/restricted_longhand.rs"): (Path(__file__).with_name("cascade-host.rs")).read_text(),
    }
    return {key: value.encode() for key, value in files.items()}
