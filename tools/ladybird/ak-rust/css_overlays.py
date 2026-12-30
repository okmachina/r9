"""Checked source adapters for the real restricted native CSS syntax parser.

Only platform integration and mechanical lint changes; no generated tables,
fake font metrics, BlobURL handles or deterministic entropy fallbacks.
"""
from pathlib import Path
import hashlib
import tarfile

FOLDHASH_SHA256 = "77ce24cb58228fbb8aa041425bb1050850ac19177686ea6e0f41a70416f56fdb"
FOLDHASH_DIR = "r9-deps/foldhash-0.2.0"

# Explicit source context is checked both at preparation and provenance
# verification. Non-r9 upstream paths are retained where possible.
TRANSFORMS = {
    'Libraries/LibWebCommon/Rust/Cargo.toml': (
        ('\n[features]\ndefault = ["full"]\nfull = ["dep:libhttp_rust", "dep:libipc_rust", "dep:liburl_rust", "dep:rustc-demangle"]\nallocator = ["full", "dep:ladybird_allocator"]\n\n',
         '\n[features]\ndefault = ["full"]\nr9-mime-type = ["dep:libhttp_rust"]\nfull = ["dep:libhttp_rust", "dep:libipc_rust", "dep:liburl_rust", "dep:rustc-demangle"]\nallocator = ["full", "dep:ladybird_allocator"]\n\n'),
    ),
    'Libraries/LibWebCommon/Rust/src/lib.rs': (
        ('pub mod infra;\n#[cfg(feature = "full")]\npub mod loader;\n#[cfg(feature = "full")]\npub mod mime_sniff;\n#[cfg(feature = "full")]\npub mod referrer_policy;\n',
         'pub mod infra;\n#[cfg(feature = "full")]\npub mod loader;\n#[cfg(any(feature = "full", feature = "r9-mime-type"))]\npub mod mime_sniff;\n#[cfg(feature = "full")]\npub mod referrer_policy;\n'),
    ),
    'Libraries/LibWebCommon/Rust/src/mime_sniff/mod.rs': (
        ('\n//! MIME Sniffing, https://mimesniff.spec.whatwg.org/\n\npub mod ffi;\npub mod mime_type;\npub mod resource;\n',
         '\n//! MIME Sniffing, https://mimesniff.spec.whatwg.org/\n\n#[cfg(feature = "full")]\npub mod ffi;\npub mod mime_type;\n#[cfg(feature = "full")]\npub mod resource;\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/Cargo.toml': (
        ('[features]\nallocator = []\ntest-support = []\n\n[dependencies]\nak = { path = "../../../../../AK/Rust" }\n',
         '[features]\nallocator = []\ntest-support = []\nr9-parse-only = ["liburl_rust/r9-no-blob-entry"]\n\n[dependencies]\nak = { path = "../../../../../AK/Rust" }\n'),
        ('libgfx_rust = { path = "../../../../LibGfx/Rust", default-features = false }\nliburl_rust = { path = "../../../../LibURL/Rust", default-features = false }\nlibweb_css_syntax = { path = "../../Syntax/Rust" }\nlibwebcommon_rust = { path = "../../../../LibWebCommon/Rust" }\nsmallvec = { version = "1.16.5", features = ["const_generics", "union"] }\n\n[build-dependencies]\n',
         'libgfx_rust = { path = "../../../../LibGfx/Rust", default-features = false }\nliburl_rust = { path = "../../../../LibURL/Rust", default-features = false }\nlibweb_css_syntax = { path = "../../Syntax/Rust" }\nlibwebcommon_rust = { path = "../../../../LibWebCommon/Rust", default-features = false, features = ["r9-mime-type"] }\nsmallvec = { version = "1.16.5", features = ["const_generics", "union"] }\n\n[build-dependencies]\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/src/lib.rs': (
        (' *\n * SPDX-License-Identifier: BSD-2-Clause\n */\n\n// The unit tests link through it what the libraries that link the crate link it with.\n#[cfg(test)]\n',
         ' *\n * SPDX-License-Identifier: BSD-2-Clause\n */\n\n#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n// The unit tests link through it what the libraries that link the crate link it with.\n#[cfg(test)]\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/src/platform/mod.rs': (
        (' * SPDX-License-Identifier: BSD-2-Clause\n */\n\npub mod font_plugin;\n',
         ' * SPDX-License-Identifier: BSD-2-Clause\n */\n\n#[cfg(not(feature = "r9-parse-only"))]\npub mod font_plugin;\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/src/css/style_compute.rs': (
        ('        if cfg!(any(test, feature = "test-support")) {\n            return Self::new(16.0, [8.0, 12.0, 8.0], 18.0);\n        }\n        crate::platform::font_plugin::FontPlugin::the().initial_font_metrics()\n    }\n}\n\n',
         '        if cfg!(any(test, feature = "test-support")) {\n            return Self::new(16.0, [8.0, 12.0, 8.0], 18.0);\n        }\n        #[cfg(not(feature = "r9-parse-only"))]\n        { crate::platform::font_plugin::FontPlugin::the().initial_font_metrics() }\n        #[cfg(feature = "r9-parse-only")]\n        { panic!("native parse-only profile has no installed font metrics") }\n    }\n}\n\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/src/css/font_palette_values.rs': (
        ('\n//! The @font-palette-values rule, https://drafts.csswg.org/css-fonts-4/#font-palette-values\n\nuse crate::css::css_enums::keyword;\nuse crate::css::css_string::CssString;\nuse crate::css::descriptor_block::{DescriptorBlockData, FfiDescriptorBlock};\nuse crate::css::parser::descriptor_parser::resolve_descriptor_integer;\nuse crate::css::rule::read::RuleRef;\nuse crate::css::style_value::StyleValueData;\nuse libgfx_rust::face_font::{BasePalette, RequestedPalette};\nuse libgfx_rust::font::FfiFontPaletteOverride;\nuse std::collections::HashMap;\nuse std::collections::hash_map::Entry;\nuse std::sync::Arc;\n\n',
         '\n//! The @font-palette-values rule, https://drafts.csswg.org/css-fonts-4/#font-palette-values\n\n#[cfg(not(feature = "r9-parse-only"))]\nuse crate::css::css_enums::keyword;\nuse crate::css::css_string::CssString;\nuse crate::css::descriptor_block::{DescriptorBlockData, FfiDescriptorBlock};\n#[cfg(not(feature = "r9-parse-only"))]\nuse crate::css::parser::descriptor_parser::resolve_descriptor_integer;\n#[cfg(not(feature = "r9-parse-only"))]\nuse crate::css::rule::read::RuleRef;\nuse crate::css::style_value::StyleValueData;\n#[cfg(not(feature = "r9-parse-only"))]\nuse libgfx_rust::face_font::{BasePalette, RequestedPalette};\n#[cfg(not(feature = "r9-parse-only"))]\nuse libgfx_rust::font::FfiFontPaletteOverride;\n#[cfg(not(feature = "r9-parse-only"))]\nuse std::collections::HashMap;\n#[cfg(not(feature = "r9-parse-only"))]\nuse std::collections::hash_map::Entry;\nuse std::sync::Arc;\n\n'),
        ('}\n\n/// What an @font-palette-values rule declares, and the families it declares it for.\npub struct DeclaredFontPaletteValues {\n    pub name: CssString,\n    pub families: Vec<CssString>,\n',
         '}\n\n/// What an @font-palette-values rule declares, and the families it declares it for.\n#[cfg(not(feature = "r9-parse-only"))]\npub struct DeclaredFontPaletteValues {\n    pub name: CssString,\n    pub families: Vec<CssString>,\n'),
        ('    }\n}\n\nfn palette_index(value: &StyleValueData) -> Option<u16> {\n    // NB: A palette index past the last that a font can have selects no palette of it, as 65535 does.\n    let index = resolve_descriptor_integer(value, None)?;\n',
         '    }\n}\n\n#[cfg(not(feature = "r9-parse-only"))]\nfn palette_index(value: &StyleValueData) -> Option<u16> {\n    // NB: A palette index past the last that a font can have selects no palette of it, as 65535 does.\n    let index = resolve_descriptor_integer(value, None)?;\n'),
        ('        .collect()\n}\n\nimpl DeclaredFontPaletteValues {\n    pub fn of(rule: RuleRef<\'_>) -> Self {\n        let descriptors = rule.descriptors().expect("a @font-palette-values rule has descriptors");\n',
         '        .collect()\n}\n\n#[cfg(not(feature = "r9-parse-only"))]\nimpl DeclaredFontPaletteValues {\n    pub fn of(rule: RuleRef<\'_>) -> Self {\n        let descriptors = rule.descriptors().expect("a @font-palette-values rule has descriptors");\n'),
    ),
    'Libraries/LibWeb/CSS/Parser/Rust/src/css/rule.rs': (
        ('\nfn reserve_rule_identities(count: u64) -> u64 {\n    NEXT_RULE_IDENTITY\n        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(count))\n        .expect("rule identity overflow")\n}\n\n',
         '\nfn reserve_rule_identities(count: u64) -> u64 {\n    NEXT_RULE_IDENTITY\n        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(count))\n        .expect("rule identity overflow")\n}\n\n'),
    ),
    'Libraries/LibURL/Rust/Cargo.toml': (
        ('wide = { version = "1.8", default-features = false }\n\n[features]\ndefault = []\nallocator = ["dep:ladybird_allocator"]\ndebug-validation-errors = []\n',
         'wide = { version = "1.8", default-features = false }\n\n[features]\nr9-no-blob-entry = []\ndefault = []\nallocator = ["dep:ladybird_allocator"]\ndebug-validation-errors = []\n'),
    ),
    'Libraries/LibURL/Rust/src/url/blob_url_entry.rs': (
        (' */\n\nuse std::ffi::c_void;\nuse std::fmt;\nuse std::ptr::NonNull;\n\nuse crate::ffi::origin::FfiOrigin;\nuse crate::origin::Origin;\n\nunsafe extern "C" {\n    fn url_rust_blob_url_entry_ref(entry: *const c_void);\n    fn url_rust_blob_url_entry_unref(entry: *const c_void);\n',
         ' */\n\nuse std::ffi::c_void;\n#[cfg(not(feature = "r9-no-blob-entry"))]\nuse std::fmt;\n#[cfg(not(feature = "r9-no-blob-entry"))]\nuse std::ptr::NonNull;\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nuse crate::ffi::origin::FfiOrigin;\nuse crate::origin::Origin;\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nunsafe extern "C" {\n    fn url_rust_blob_url_entry_ref(entry: *const c_void);\n    fn url_rust_blob_url_entry_unref(entry: *const c_void);\n'),
        ('    );\n}\n\nunsafe extern "C" fn on_origin(origin: *mut c_void, lent: *const FfiOrigin) {\n    // SAFETY: origin is the origin of the caller, and LibURL lends the origin for the call.\n    unsafe { *origin.cast::<Option<Origin>>() = Some((*lent).to_origin()) };\n}\n\n// https://w3c.github.io/FileAPI/#blob-url-entry\n#[repr(transparent)]\npub struct BlobUrlEntry(NonNull<c_void>);\n\nimpl BlobUrlEntry {\n    /// # Safety\n    /// `entry` must be null or the blob URL entry of a URL of LibURL\'s C++ code, borrowed for the duration of the call.\n',
         '    );\n}\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nunsafe extern "C" fn on_origin(origin: *mut c_void, lent: *const FfiOrigin) {\n    // SAFETY: origin is the origin of the caller, and LibURL lends the origin for the call.\n    unsafe { *origin.cast::<Option<Origin>>() = Some((*lent).to_origin()) };\n}\n\n// https://w3c.github.io/FileAPI/#blob-url-entry\n#[cfg(not(feature = "r9-no-blob-entry"))]\n#[repr(transparent)]\npub struct BlobUrlEntry(NonNull<c_void>);\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nimpl BlobUrlEntry {\n    /// # Safety\n    /// `entry` must be null or the blob URL entry of a URL of LibURL\'s C++ code, borrowed for the duration of the call.\n'),
        ('    }\n}\n\nimpl Clone for BlobUrlEntry {\n    fn clone(&self) -> Self {\n        // SAFETY: This keeps a reference to the entry.\n',
         '    }\n}\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nimpl Clone for BlobUrlEntry {\n    fn clone(&self) -> Self {\n        // SAFETY: This keeps a reference to the entry.\n'),
        ('    }\n}\n\nimpl Drop for BlobUrlEntry {\n    fn drop(&mut self) {\n        // SAFETY: This keeps a reference to the entry, which it lets go of.\n',
         '    }\n}\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nimpl Drop for BlobUrlEntry {\n    fn drop(&mut self) {\n        // SAFETY: This keeps a reference to the entry, which it lets go of.\n'),
        ('    }\n}\n\nimpl fmt::Debug for BlobUrlEntry {\n    fn fmt(&self, formatter: &mut fmt::Formatter<\'_>) -> fmt::Result {\n        formatter.debug_tuple("BlobUrlEntry").field(&self.0).finish()\n    }\n}\n',
         '    }\n}\n\n#[cfg(not(feature = "r9-no-blob-entry"))]\nimpl fmt::Debug for BlobUrlEntry {\n    fn fmt(&self, formatter: &mut fmt::Formatter<\'_>) -> fmt::Result {\n        formatter.debug_tuple("BlobUrlEntry").field(&self.0).finish()\n    }\n}\n\n// Native parse-only clients own no C++ BlobURL authority. The type is\n// uninhabited rather than retaining or silently leaking a fake handle.\n#[cfg(feature = "r9-no-blob-entry")]\n#[derive(Clone, Debug)]\npub enum BlobUrlEntry {}\n#[cfg(feature = "r9-no-blob-entry")]\nimpl BlobUrlEntry {\n    /// # Safety\n    /// This profile permits only a null (absent) native entry.\n    pub unsafe fn from_borrowed(entry: *const c_void) -> Option<Self> {\n        assert!(entry.is_null(), "native parse-only profile has no BlobURL authority");\n        None\n    }\n    pub fn as_ptr(&self) -> *const c_void { match *self {} }\n    pub fn environment_origin(&self) -> Origin { match *self {} }\n}\n'),
    ),
    'r9-deps/foldhash-0.2.0/src/seed.rs': (
        ('    use core::cell::UnsafeCell;\n    use core::sync::atomic::{AtomicU8, Ordering};\n\n    fn generate_global_seed() -> SharedSeed {\n        let mix = |seed: u64, x: u64| folded_multiply(seed ^ x, ARBITRARY5);\n\n',
         '    use core::cell::UnsafeCell;\n    use core::sync::atomic::{AtomicU8, Ordering};\n\n    // r9 intentionally has no trusted wall clock and its address layout\n    // need not be randomized. This is still the same Foldhash mixing\n    // algorithm, but the seed is taken from the native secure source.\n    #[cfg(target_os = "r9")]\n    fn generate_global_seed() -> SharedSeed {\n        unsafe extern "C" {\n            fn r9_std_secure_random(p: *mut u8, len: usize) -> bool;\n        }\n        let mut bytes = [0u8; 8];\n        assert!(\n            unsafe { r9_std_secure_random(bytes.as_mut_ptr(), bytes.len()) },\n            "native foldhash seed requires secure entropy"\n        );\n        SharedSeed::from_u64(u64::from_le_bytes(bytes))\n    }\n\n    #[cfg(not(target_os = "r9"))]\n    fn generate_global_seed() -> SharedSeed {\n        let mix = |seed: u64, x: u64| folded_multiply(seed ^ x, ARBITRARY5);\n\n'),
        ('func_ptr as usize as u64',
         'func_ptr as *const () as usize as u64'),
    ),
}
# Mechanical adaptations required by the newer pinned r9 Rust/Clippy.
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/calc.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/calc.rs', ()) + (
    ('for i in 0..BASE_TYPE_COUNT {\n            match self.exponents[i] {', 'for (i, exponent) in self.exponents.iter().copied().enumerate() {\n            match exponent {'),
    ('for i in 0..BASE_TYPE_COUNT {\n            if self.exponents[i].is_some() && self.exponents[i] != Some(0) {', 'for exponent in self.exponents {\n            if exponent.is_some() && exponent != Some(0) {'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/ffi_support.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/ffi_support.rs', ()) + (
    ('fn take(&mut self) -> Option<std::rc::Rc<T>> {\n        let pointer = std::mem::replace(&mut self.pointer, std::ptr::null());', 'fn take(&mut self) -> Option<std::rc::Rc<T>> {\n        let pointer = std::mem::take(&mut self.pointer);'),
    ('fn take(&mut self) -> Option<std::sync::Arc<T>> {\n        let pointer = std::mem::replace(&mut self.pointer, std::ptr::null());', 'fn take(&mut self) -> Option<std::sync::Arc<T>> {\n        let pointer = std::mem::take(&mut self.pointer);'),
    ('std::mem::replace(&mut self.pointer, std::ptr::null_mut())', 'std::mem::take(&mut self.pointer)'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/descriptor_parser.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/descriptor_parser.rs', ()) + (
    ('.unwrap_or(std::ptr::null())', '.unwrap_or_default()'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/grid_parser.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/grid_parser.rs', ()) + (
    ('.collect::<Vec<_>>()\n        .as_slice()\n        .first()', '.collect::<Vec<_>>()\n        .first()'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/syntax_parser.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/parser/syntax_parser.rs', ()) + (
    ('let Some(name) = values.as_slice().first().and_then(|value| value.ident()) else {', 'let Some(name) = values.first().and_then(|value| value.ident()) else {'),
    ('let Some(value) = selector.as_slice().first() else {', 'let Some(value) = selector.first() else {'),
    ('let Some(value) = values.as_slice().first().and_then(|value| value.string()) else {', 'let Some(value) = values.first().and_then(|value| value.string()) else {'),
    ('syntax_source = values\n                .as_slice()\n                .first()', 'syntax_source = values\n                .first()'),
    ('inherits = values\n                .as_slice()\n                .first()', 'inherits = values\n                .first()'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/serialize.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/serialize.rs', ()) + (
    ('.and_then(|&longhand_id| longhand(longhand_id))\n            .map(&sub_sink)', '.and_then(|&longhand_id| longhand(longhand_id))\n            .map(sub_sink)'),
    ('longhand(property_id::COLUMN_WIDTH).map(&sub_sink)', 'longhand(property_id::COLUMN_WIDTH).map(sub_sink)'),
    ('longhand(property_id::COLUMN_COUNT).map(&sub_sink)', 'longhand(property_id::COLUMN_COUNT).map(sub_sink)'),
    ('longhand(property_id::COLUMN_HEIGHT).map(&sub_sink)', 'longhand(property_id::COLUMN_HEIGHT).map(sub_sink)'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/static_data.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/static_data.rs', ()) + (
    ('// SAFETY: Box::into_raw is always non-null.\n            inner: unsafe { NonNull::new_unchecked(Box::into_raw(inner)) },', 'inner: Box::into_non_null(inner),'),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/style_value.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/style_value.rs', ()) + (
    ('/// The commands of a shape().\n#[repr(C)]\npub struct ShapeCommands', '/// The commands of a shape().\n#[repr(C)]\n#[derive(Default)]\npub struct ShapeCommands'),
    ('impl Default for ShapeCommands {\n    fn default() -> Self {\n        Self {\n            pointer: std::ptr::null_mut(),\n            length: 0,\n        }\n    }\n}\n\n', ''),
)
TRANSFORMS['Libraries/LibWeb/CSS/Parser/Rust/src/css/style_value_arc.rs'] = TRANSFORMS.get('Libraries/LibWeb/CSS/Parser/Rust/src/css/style_value_arc.rs', ()) + (
    ('std::mem::replace(&mut self.pointer, std::ptr::null())', 'std::mem::take(&mut self.pointer)'),
)


def transform(relative, original):
    for old, new in TRANSFORMS.get(relative, ()):
        old, new = old.encode(), new.encode()
        if original.count(old) != 1:
            raise ValueError(f"unexpected CSS upstream context: {relative}")
        original = original.replace(old, new)
    return original

def apply_css_overlays(source):
    for relative in TRANSFORMS:
        if relative.startswith("Libraries/"):
            path = source / relative
            path.write_bytes(transform(relative, path.read_bytes()))

def foldhash_members(archive):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != FOLDHASH_SHA256:
        raise ValueError("foldhash 0.2.0 archive differs from pinned Cargo checksum")
    members = {}
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar:
            path = Path(member.name)
            if (not member.isfile() or path.is_absolute() or ".." in path.parts
                    or path.parts[0] != "foldhash-0.2.0"):
                raise ValueError(f"unexpected foldhash archive member {member.name}")
            relative = str(Path("r9-deps") / path)
            if relative in members:
                raise ValueError(f"duplicate foldhash archive member {relative}")
            with tar.extractfile(member) as file:
                data = file.read()
            if relative == FOLDHASH_DIR + "/Cargo.toml":
                # Register the new target explicitly, rather than allowing
                # arbitrary unexpected cfg values in the crate.
                data += b'\n[lints.rust]\nunexpected_cfgs = { level = "warn", check-cfg = [\'cfg(target_os, values("r9"))\'] }\n'
            members[relative] = transform(relative, data)
    if FOLDHASH_DIR + "/LICENSE" not in members:
        raise ValueError("missing upstream foldhash license")
    return members

def prepare_foldhash(source, archive):
    for relative, data in foldhash_members(archive).items():
        path = source / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

def verify_foldhash(source, archive):
    members = foldhash_members(archive)
    actual = {str(p.relative_to(source)) for p in (source / FOLDHASH_DIR).rglob("*") if p.is_file()}
    if actual != members.keys():
        raise ValueError("foldhash file list differs from pinned crate")
    for relative, data in members.items():
        if (source / relative).read_bytes() != data:
            raise ValueError(f"foldhash pinned source differs: {relative}")
