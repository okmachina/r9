#!/usr/bin/env python3
"""Apply a small checked r9 overlay to a scratch copy of pinned upstream."""
import pathlib
import os
import sys
from replay_overlays import apply_replay_overlays
from css_overlays import apply_css_overlays, prepare_foldhash
from selector_overlays import stage as stage_selector
from layout_overlays import stage as stage_layout
from font_overlays import MODULES as FONT_MODULES, stage as stage_fonts

source = pathlib.Path(sys.argv[1])
native = pathlib.Path(sys.argv[2]).resolve()
here = pathlib.Path(__file__).resolve().parent
ak = source / "AK/Rust"

def replace(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise RuntimeError(f"upstream context changed in {path}: {old!r}")
    path.write_text(text.replace(old, new))

replace(ak / "Cargo.toml", '[dependencies]\nlibc = "0.2"', f'''[target.'cfg(not(target_os = "r9"))'.dependencies]
libc = "0.2"
[target.'cfg(target_os = "r9")'.dependencies]
r9_native = {{ package = "r9-libc", path = "{native.as_posix()}" }}''')
replace(ak / "src/lib.rs", '//! Rust views of shared AK data structures.', '//! Rust views of shared AK data structures.\n\n#![cfg_attr(target_os = "r9", feature(restricted_std))]')
replace(ak / "src/lib.rs", 'any(target_os = "linux", target_os = "macos"),', 'any(target_os = "linux", target_os = "macos", target_os = "r9"),')
replace(ak / "src/region.rs", '/// What the system does for a region. Addresses and sizes are multiples of the page size.\n#[cfg(all(unix, not(miri)))]', '#[cfg(target_os = "r9")]\n#[path = "region-r9.rs"]\npub(crate) mod system;\n\n/// What the system does for a region. Addresses and sizes are multiples of the page size.\n#[cfg(all(unix, not(miri)))]')
replace(ak / "src/region.rs", '#[cfg(not(all(target_os = "linux", not(miri))))]\n    usize::MAX', '#[cfg(target_os = "r9")]\n    { 1usize << 47 } // r9 AArch64 USTKTOP\n    #[cfg(not(any(target_os = "r9", all(target_os = "linux", not(miri)))))]\n    usize::MAX')
replace(ak / "src/time.rs", '#[cfg(unix)]\nmod clock {', '#[cfg(target_os = "r9")]\n#[path = "clock-r9.rs"]\nmod clock;\n\n#[cfg(unix)]\nmod clock {')
replace(ak / "src/error.rs", 'Self::from_errno(error.raw_os_error().unwrap_or(libc::EIO))', '''#[cfg(target_os = "r9")]
        let fallback = 5; // EIO in r9 C ABI
        #[cfg(not(target_os = "r9"))]
        let fallback = libc::EIO;
        Self::from_errno(error.raw_os_error().unwrap_or(fallback))''')
replace(ak / "build.rs", '    case_tables::generate(&PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")));', """    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("r9") {
        println!("cargo:rerun-if-env-changed=R9_AK_CASE_TABLES");
        let path = PathBuf::from(env::var_os("R9_AK_CASE_TABLES").expect("pinned upstream case tables"));
        println!("cargo:rerun-if-changed={}", path.display());
        std::fs::copy(path, PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("utf16_case_tables.rs")).expect("copy upstream tables");
    } else {
        case_tables::generate(&PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")));
    }""")
replace(ak / "build.rs", '    if env::var_os("LADYBIRD_LINKS_AK").is_some()', '    // r9 standalone Rust substrate does not link C++ AK yet.\n    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("r9") { return; }\n    if env::var_os("LADYBIRD_LINKS_AK").is_some()')
replace(ak / "src/row_block.rs", ".fetch_update(", ".try_update(")
for name in ["region-r9.rs", "clock-r9.rs"]:
    (ak / "src" / name).write_bytes((here / name).read_bytes())
# libjs_abi (Libraries/LibJS/ABI) is added as a workspace member only;
# its sources and manifest are not modified (byte-identical at the pin).
# Keep upstream workspace lints and pinned Cargo.lock, not its unrelated
# members. Cargo will retain only the dependency closure when locking.
manifest = source / "Cargo.toml"
original = manifest.read_text()
lints = original[original.index("[workspace.lints.rust]"):]
lints = lints.replace('check-cfg = [', 'check-cfg = ["cfg(target_os, values(\\\"r9\\\"))", ', 1)
manifest.write_text('[workspace]\nmembers = ["AK/Rust", "Meta/RustBuildSupport", "r9-probe", "Libraries/LibTextCodec/Rust", "Libraries/LibJS/ABI", "Libraries/LibJS/Parser/Rust", "Libraries/LibGC/Rust", "Libraries/LibGfx/Rust", "Libraries/LibIPC/Rust", "Libraries/LibIPC/Rust/macros", "Libraries/LibCompositing/Rust", "Libraries/LibCompress/Rust", "Libraries/LibWeb/HTML/Parser/Rust", "Libraries/LibWebCommon/Rust", "Libraries/LibWeb/CSS/Syntax/Rust", "Libraries/LibWeb/CSS/Parser/Rust", "r9-unicode-id-parity", "r9-mixed", "Libraries/LibHTTP/Rust", "Libraries/LibCrypto/Rust", "Libraries/LibUnicode/Rust", "Libraries/LibURL/Rust", "Libraries/LibRegex/Compiler/Rust", "Libraries/LibRegex/Rust"]\nresolver = "2"\n\n[profile.dev]\npanic = "abort"\nopt-level = 1\ndebug = false\n\n' + lints)
with manifest.open("a") as file:
    file.write('\n[patch.crates-io]\nfoldhash = { path = "r9-deps/foldhash-0.2.0" }\n')
prepare_foldhash(source, pathlib.Path(os.environ["R9_FOLDHASH_ARCHIVE"]))
probe = source / "r9-probe"
(probe / "src").mkdir(parents=True, exist_ok=True)
(probe / "src/main.rs").write_bytes((here / "probe.rs").read_bytes())
(probe / "src/getrandom-r9.rs").write_bytes((here.parent.parent / "rust-std/getrandom-r9.rs").read_bytes())
for name in ["unicode-identifier-r9.rs", "parser-probe.rs", "gc-probe.rs", "compress-probe.rs", "html-probe.rs", "html-tree-probe.rs", "css-probe.rs", "png-probe.rs", "gfx-geometry-probe.rs", "gfx-filter-probe.rs", "gfx-path-probe.rs", "gfx-process-state.rs", "display-list-probe.rs", "animation-probe.rs", "visual-context-probe.rs"]:
    (probe / "src" / name).write_bytes((here / name).read_bytes())
parity = source / "r9-unicode-id-parity"
(parity / "src").mkdir(parents=True, exist_ok=True)
(parity / "src/main.rs").write_bytes((here / "parity-reference.rs").read_bytes())
(parity / "src/unicode-identifier-r9.rs").write_bytes((here / "unicode-identifier-r9.rs").read_bytes())
(parity / "Cargo.toml").write_text(
    '[package]\nname = "r9_icu_id_parity"\nversion = "0.1.0"\nedition = "2024"\n'
    '[dependencies]\nicu_properties = { version = "=2.2.0", default-features = false, features = ["compiled_data"] }\n'
    '[lints]\nworkspace = true\n'
)

(probe / "Cargo.toml").write_text(f'''[package]
name = "r9_ak_probe"
version = "0.1.0"
edition = "2024"
[features]
font-cascade-probe = []
[dependencies]
ak = {{ path = "../AK/Rust" }}
libhttp_rust = {{ path = "../Libraries/LibHTTP/Rust", default-features = false, features = ["cpp"] }}
libunicode_rust = {{ path = "../Libraries/LibUnicode/Rust", default-features = false }}
libjs_abi = {{ path = "../Libraries/LibJS/ABI" }}
libjs_parser = {{ path = "../Libraries/LibJS/Parser/Rust" }}
libgc_rust = {{ path = "../Libraries/LibGC/Rust", default-features = false }}
libcompress_rust = {{ path = "../Libraries/LibCompress/Rust" }}
libweb_html_tokenizer = {{ path = "../Libraries/LibWeb/HTML/Parser/Rust", features = ["r9-standalone-names"] }}
libweb_css_syntax = {{ path = "../Libraries/LibWeb/CSS/Syntax/Rust" }}
# Upstream LibGfx numeric/filter/PNG native closure and separate decode path.
libgfx_rust = {{ path = "../Libraries/LibGfx/Rust" }}
libcompositing_rust = {{ path = "../Libraries/LibCompositing/Rust" }}
libipc_rust = {{ path = "../Libraries/LibIPC/Rust", default-features = false, features = ["r9-data-only"] }}
png = "=0.18.1"
icu_properties = {{ version = "=2.2.0", default-features = false, features = ["compiled_data"] }}
liburl_rust = {{ path = "../Libraries/LibURL/Rust", default-features = false }}
getrandom = "=0.4.2"
# ICU provider's debug fallback pulls std::eprintln on non-none targets.
# Select its real no_std log facade instead, retaining debug assertions.
icu_provider = {{ version = "=2.4.0", default-features = false, features = ["logging"] }}
r9_native = {{ package = "r9-libc", path = "{native.as_posix()}" }}
[lints]
workspace = true
''')

# The real LibTextCodec Rust crate uses an optional allocator feature.
# Do not enable it: r9's native std and C ABI already share one heap.
# Real LibHTTP's cpp feature generates its FFI and pulls the upstream
# LibCrypto crate for disk-cache keys. The header-only guest never calls
# those functions; no OpenSSL symbols are implemented or linked by r9.
replace(source / "Libraries/LibHTTP/Rust/src/lib.rs", '// The unit tests link through it', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n// The unit tests link through it')
# Optional LibURL is resolved (not built) by Cargo; inherit workspace lints
# as the other pinned members do instead of leaving a manifest warning.
replace(source / "Libraries/LibURL/Rust/Cargo.toml", 'ladybird_build_support = { path = "../../../Meta/RustBuildSupport" }', 'ladybird_build_support = { path = "../../../Meta/RustBuildSupport" }\n\n[lints]\nworkspace = true')
# The actual target crates use only the no_std APIs of these dependencies.
# Retain alloc for memchr's owned searchers, not host OS detection.
for name, version in [("arrayvec", "0.7"), ("simdutf8", "0.1.5"), ("wide", "1.8")]:
    replace(source / "Libraries/LibURL/Rust/Cargo.toml", f'{name} = "{version}"',
            f'{name} = {{ version = "{version}", default-features = false }}')
for member in ["LibURL", "LibRegex"]:
    replace(source / f"Libraries/{member}/Rust/Cargo.toml", 'memchr = "2"',
            'memchr = { version = "2", default-features = false, features = ["alloc"] }')
# Mechanical compatibility with r9's newer Clippy; preserve algorithms.
url_src = source / "Libraries/LibURL/Rust/src"
replace(url_src / "ffi/origin.rs", "        });\n    })\n}", "        });\n    });\n}")
for statement in [
    'modify_url(url, ctx, on_complete, |url| url.set_username(username.borrow()));',
    'modify_url(url, ctx, on_complete, |url| url.set_password(password.borrow()));',
    'modify_url(url, ctx, on_complete, |url| url.set_port(has_port.then_some(port)));',
    'modify_url(url, ctx, on_complete, |url| url.set_query(query.borrow()));',
    'modify_url(url, ctx, on_complete, |url| url.set_fragment(fragment.borrow()));',
]:
    replace(url_src / "ffi/url.rs", statement + "\n    })", statement + "\n    });")
for statement in [
    'url.set_scheme(scheme.borrow().unwrap_or(""))',
    'url.set_host(kind, host.borrow().unwrap_or(""))',
    'url.set_path(segments.iter().map(|segment| segment.borrow().unwrap_or("")))',
    'url.set_opaque_path(path.borrow().unwrap_or(""))',
]:
    replace(url_src / "ffi/url.rs", statement + "\n        });\n    })", statement + ";\n        });\n    });")
replace(url_src / "url/parser/network.rs", "std::ptr::eq(host, &authority[..host_len])", "std::ptr::eq(host, &raw const authority[..host_len])")
replace(url_src / "url/parser/path.rs", "segments & segments.wrapping_neg()", "segments.isolate_lowest_one()")
replace(source / "Libraries/LibURL/Rust/src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
replace(source / "Libraries/LibRegex/Rust/src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
replace(source / "Libraries/LibCrypto/Rust/src/lib.rs", 'use core::ffi::{CStr, c_int, c_uint};', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\nuse core::ffi::{CStr, c_int, c_uint};')
# The pinned parser's newer-Clippy needless_range_loop warning: preserve
# capture order and bounds checking with the indexed slice.
replace(source / "Libraries/LibJS/Parser/Rust/src/base.rs",
        "        for i in captures..captures + capture_count {\n            let capture = index.capture_names[i];",
        "        for &capture in &index.capture_names[captures..captures + capture_count] {")
# Preserve the actual collector algorithms; implement only the native OS
# memory operations in the scratch overlay.
gc = source / "Libraries/LibGC/Rust"
replace(gc / "Cargo.toml", "[target.'cfg(unix)'.dependencies]",
        f"[target.'cfg(target_os = \"r9\")'.dependencies]\nr9_native = {{ package = \"r9-libc\", path = \"{native.as_posix()}\" }}\n\n[target.'cfg(unix)'.dependencies]")
replace(gc / "src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
replace(gc / "src/os.rs", "#[cfg(unix)]\nmod platform {", '#[cfg(target_os = "r9")]\n#[path = "gc-os-r9.rs"]\nmod platform;\n\n#[cfg(unix)]\nmod platform {')
replace(gc / "src/os.rs", "#[cfg(unix)]\npub(crate) use platform::discard_granularity;", '#[cfg(any(unix, target_os = "r9"))]\npub(crate) use platform::discard_granularity;')
(gc / "src/gc-os-r9.rs").write_bytes((here / "gc-os-r9.rs").read_bytes())
# The pinned compiler renamed this atomic method; preserve operation/order.
replace(gc / "src/marker.rs", ".fetch_update(", ".try_update(")
replace(source / "Libraries/LibAllocator/Cargo.toml", 'allocator-api2 = { version = "0.2.21", optional = true }',
        'allocator-api2 = { version = "0.2.21", optional = true, default-features = false, features = ["alloc"] }')
replace(source / "Libraries/LibAllocator/src/lib.rs", "#![no_std]", '#![no_std]\n#![cfg_attr(target_os = "r9", feature(restricted_std))]')
replace(source / "Libraries/LibCompress/Rust/src/lib.rs", "mod compressor;",
        '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\nmod compressor;')
# Native tokenizer algorithm proof: reuse upstream's standalone name
# representation (not the C++ fly-string ABI) without enabling cfg(test)
# globally. The original build.rs still generates the named references and
# name tables. Do not expose the fragment FFI tape with test-only identities.
html = source / "Libraries/LibWeb/HTML/Parser/Rust"
replace(html / "Cargo.toml", '[dependencies]', '[features]\nr9-standalone-names = []\n\n[dependencies]')
replace(html / "Cargo.toml", 'liballocator = { path = "../../../../LibAllocator" }', 'liballocator = { path = "../../../../LibAllocator" }\n\n[lints]\nworkspace = true')
replace(html / "src/lib.rs", 'pub mod fragment;', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(not(feature = "r9-standalone-names"))]\npub mod fragment;')
# Crate-level attribute must precede all module declarations.
replace(html / "src/lib.rs", 'pub mod code_units;\npub mod entities;\n#![cfg_attr(target_os = "r9", feature(restricted_std))]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\npub mod code_units;\npub mod entities;')
token = html / "src/token.rs"
body, tests = token.read_text().split('#[cfg(test)]\nmod spare_buffer_tests')
assert body.count('#[cfg(test)]') == 14 and body.count('#[cfg(not(test))]') == 17
body = body.replace('#[cfg(test)]', '#[cfg(any(test, feature = "r9-standalone-names"))]').replace(
    '#[cfg(not(test))]', '#[cfg(not(any(test, feature = "r9-standalone-names")))]')
token.write_text(body + '#[cfg(test)]\nmod spare_buffer_tests' + tests)
generator = html / "build.rs"
body = generator.read_text()
assert body.count('#[cfg(test)]') == 2 and body.count('#[cfg(not(test))]') == 4
# These are Rust source string literals emitted by the host generator.
body = body.replace('#[cfg(test)]', r'#[cfg(any(test, feature = \"r9-standalone-names\"))]').replace(
    '#[cfg(not(test))]', r'#[cfg(not(any(test, feature = \"r9-standalone-names\")))]')
generator.write_text(body)
# These three functions are only used by the excluded fragment FFI.
# Keep their algorithms and tests intact; limit the annotation to this feature.
replace(generator, r'out.push_str("\npub(crate) fn known_attribute_name', r'out.push_str("\n#[cfg_attr(feature = \"r9-standalone-names\", allow(dead_code))]\npub(crate) fn known_attribute_name')
for name in ["space_run", "quoted_attribute_value_run"]:
    replace(html / "src/scan.rs", f"pub fn {name}<T: CodeUnit>",
            f'#[cfg_attr(feature = "r9-standalone-names", allow(dead_code))]\npub fn {name}<T: CodeUnit>')
# Mechanical Clippy updates for the pinned source on the newer r9 toolchain.
replace(html / "src/preload_scanner.rs", "Some(ScriptType::ImportMap) | Some(ScriptType::SpeculationRules) | None",
        "Some(ScriptType::ImportMap | ScriptType::SpeculationRules) | None")
tokenizer = html / "src/tokenizer.rs"
body = tokenizer.read_text()
assert body.count("Some(0x2F) | Some(0x3E) | None") == 2
tokenizer.write_text(body.replace("Some(0x2F) | Some(0x3E) | None", "Some(0x2F | 0x3E) | None"))
replace(tokenizer, "Some(0x78) | Some(0x58)", "Some(0x78 | 0x58)")
replace(html / "src/token_dump.rs", "for attribute in attributes.iter() {", "for attribute in attributes {")
# Tree construction (#317) is now driven in the guest. Its insertion
# target redirection map keys only internal TreeNode identities, never
# peer strings; std HashMap's RandomState correctly fails closed on an
# unseeded r9 boot, so use the deterministic BTreeMap, as the visual
# context overlay does with FastMap. Algorithms are unchanged.
parser_rs = html / "src/parser.rs"
replace(parser_rs, "use std::collections::HashMap;", "use std::collections::BTreeMap;")
replace(parser_rs, "insertion_target_redirection_map: HashMap<TreeNode, RedirectedInsertionLocation>,",
        "insertion_target_redirection_map: BTreeMap<TreeNode, RedirectedInsertionLocation>,")
replace(parser_rs, "insertion_target_redirection_map: HashMap::new(),",
        "insertion_target_redirection_map: BTreeMap::new(),")
replace(parser_rs, "#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\n#[repr(transparent)]\npub struct TreeNode",
        "#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]\n#[repr(transparent)]\npub struct TreeNode")
# CSS Syntax needs only the real WebCommon infra character helpers.
# Keep the original default full module graph for other consumers while
# CSS opts into the actual infra-only feature boundary. No IPC stubs,
# C++ fly-string substitutes, or new tokenizer implementation.
common = source / "Libraries/LibWebCommon/Rust"
for crate, old in [
    ("libhttp_rust", 'libhttp_rust = { path = "../../LibHTTP/Rust" }'),
    ("libipc_rust", 'libipc_rust = { path = "../../LibIPC/Rust" }'),
    ("liburl_rust", 'liburl_rust = { path = "../../LibURL/Rust", default-features = false }'),
]:
    replace(common / "Cargo.toml", old, old[:-2] + ", optional = true }")
replace(common / "Cargo.toml", 'rustc-demangle = "0.1"', 'rustc-demangle = { version = "0.1", optional = true }')
replace(common / "Cargo.toml", 'default = []\nallocator = ["dep:ladybird_allocator"]',
        'default = ["full"]\nfull = ["dep:libhttp_rust", "dep:libipc_rust", "dep:liburl_rust", "dep:rustc-demangle"]\nallocator = ["full", "dep:ladybird_allocator"]')
replace(common / "src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
for module in ["fetch", "high_resolution_time", "html", "indexed_db", "loader", "mime_sniff", "referrer_policy", "web_extensions"]:
    replace(common / "src/lib.rs", f"pub mod {module};", f'#[cfg(feature = "full")]\npub mod {module};')
for path in ["RustDemangle.rs", "RustPanic.rs"]:
    replace(common / "src/lib.rs", f'#[path = "../../../{path}"]',
            f'#[cfg(feature = "full")]\n#[path = "../../../{path}"]')
replace(common / "src/lib.rs", "#[cfg(test)]\nmod ffi_test_stubs;", '#[cfg(all(test, feature = "full"))]\nmod ffi_test_stubs;')
replace(common / "build.rs", '    ladybird_build_support::generate_crate_ffi_header("RustFFI.h");',
        '    if std::env::var_os("CARGO_FEATURE_FULL").is_some() {\n        ladybird_build_support::generate_crate_ffi_header("RustFFI.h");\n    }')
css = source / "Libraries/LibWeb/CSS/Syntax/Rust"
replace(css / "Cargo.toml", 'libwebcommon_rust = { path = "../../../../LibWebCommon/Rust" }',
        'libwebcommon_rust = { path = "../../../../LibWebCommon/Rust", default-features = false }')
replace(css / "src/lib.rs", "pub mod block;", '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\npub mod block;')
# Native calendar closure uses the actual upstream Rust/ICU4X crate.
# Non-ASCII character property functions still call upstream C++ ICU
# and remain unlinked in this isolated Rust executable.
replace(source / "Libraries/LibUnicode/Rust/src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
replace(source / "Libraries/LibTextCodec/Rust/src/lib.rs", '#[cfg(feature = "allocator")]', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\n#[cfg(feature = "allocator")]')
# The native target is panic=abort. Its actual std runtime aborts, so
# there is no unwind to mark in the unlinked C++ panic hook.
panic = source / "Libraries/RustPanic.rs"
replace(panic, '    fn ladybird_rust_panic_will_abort();', '    #[cfg(not(all(target_os = "r9", panic = "abort")))]\n    fn ladybird_rust_panic_will_abort();')
replace(panic, '#[allow(dead_code)]\npub fn abort_on_panic', '''#[cfg(all(target_os = "r9", panic = "abort"))]
#[allow(dead_code)]
pub fn abort_on_panic<F: FnOnce() -> R, R>(f: F) -> R { f() }

#[cfg(not(all(target_os = "r9", panic = "abort")))]
#[allow(dead_code)]
pub fn abort_on_panic''')
# AK's Rust math facade normally calls C++ MathFunctions. On r9 the
# exact same pinned native libm provider as the C ABI (#237) is already
# public in r9-libc. Route the pure Rust lane directly to it, rather than
# duplicate C ABI exports or link a second startup/heap.
math = ak / 'src/math.rs'
text = math.read_text()
start = text.index('// SAFETY: These are pure functions defined by AK/MathFunctions.cpp.')
end = text.index('// SAFETY: These write the sine and cosine', start)
block = text[start:end]
import re
names = re.findall(r'    safe fn ladybird_math_(\w+)\(', block)
assert len(names) == 40 and len(set(names)) == 40
aliases = '#[cfg(target_os = "r9")]\nuse r9_native::{\n' + ''.join(
    f'    {name} as ladybird_math_{name},\n' for name in names) + '};\n\n'
replace(math, block, aliases + '#[cfg(not(target_os = "r9"))]\n' + block)
replace(math, '// SAFETY: These write the sine and cosine through the two pointers, and have no other effects.',
        '#[cfg(not(target_os = "r9"))]\n// SAFETY: These write the sine and cosine through the two pointers, and have no other effects.')
for ty, native_name in [('f32', 'sincosf'), ('f64', 'sincos')]:
    old = f'''fn sincos(x: {ty}) -> ({ty}, {ty}) {{
                let (mut sin_value, mut cos_value) = (0.0, 0.0);
                // SAFETY: Both pointers are to locals that outlive the call.
                unsafe {{ ladybird_math_{native_name}(x, &raw mut sin_value, &raw mut cos_value) }};
                (sin_value, cos_value)
            }}'''
    new = f'''fn sincos(x: {ty}) -> ({ty}, {ty}) {{
                #[cfg(target_os = "r9")]
                {{ r9_native::{native_name}(x) }}
                #[cfg(not(target_os = "r9"))]
                {{
                    let (mut sin_value, mut cos_value) = (0.0, 0.0);
                    // SAFETY: Both pointers are to locals that outlive the call.
                    unsafe {{ ladybird_math_{native_name}(x, &raw mut sin_value, &raw mut cos_value) }};
                    (sin_value, cos_value)
                }}
            }}'''
    replace(math, old, new)
# Real LibGfx native math and PNG closure. Keep upstream numeric bodies,
# actual zerocopy/allocator and pure-data wire derives. The scratch overlay
# enables the genuine scalar/string/vector codec and derive macros but excludes
# all transport, connection, endpoint, File, and real attachment code.
ipc = source / "Libraries/LibIPC/Rust"
replace(ipc / "Cargo.toml", 'libc = "0.2"', 'libc = { version = "0.2", optional = true }')
replace(ipc / "Cargo.toml", 'libcore_rust = { path = "../../LibCore/Rust" }',
        'libcore_rust = { path = "../../LibCore/Rust", optional = true }')
replace(ipc / "Cargo.toml", 'default = []', 'default = ["r9-data-only"]\nr9-data-only = []')
ipc_root = ipc / "src/lib.rs"
original_ipc_root = ipc_root.read_text()
assert original_ipc_root.count('pub mod wire;') == 1
assert original_ipc_root.count('mod anonymous_buffer;') == 1
ipc_root.write_text(original_ipc_root.split('//! LibIPC')[0] + """//! Checked r9 scratch boundary: pinned LibIPC data codec only, never a transport.
#![deny(unsafe_code)]
#![cfg_attr(target_os = "r9", feature(restricted_std))]
extern crate self as libipc_rust;
#[cfg(any(not(feature = "r9-data-only"), feature = "cpp_transport", feature = "local_handle_broker", feature = "allocator", feature = "libc", feature = "libcore_rust"))]
compile_error!("r9 uses only the incompatible-with-transport data codec feature");
pub mod wire;
""")
wire_path = ipc / "src/wire.rs"
replace(wire_path, """#[cfg(windows)]
use crate::transport_windows::OwnedDescriptor;
use std::collections::VecDeque;
#[cfg(unix)]
use std::os::fd::OwnedFd as OwnedDescriptor;

use crate::attachment::Attachment;
use crate::reply::ReplyTo;
use crate::transport::ReceivedMessage;
use crate::transport_handle::TransportHandle;
""", """use std::collections::VecDeque;
// The genuine byte codec keeps the tuple/slice shape used by upstream
// Filter. No attachment can be constructed: the second collection is
// necessarily empty. This is not a descriptor type or a transport.
type Attachment = core::convert::Infallible;
""")
# No method can add or extract an attachment on the data-only feature.
replace(wire_path, """    pub fn append_attachment(&mut self, attachment: Attachment) {
        self.attachments.push(attachment);
    }

""", '')
replace(wire_path, """    pub fn take_attachment(&mut self) -> Result<Attachment, DecodeError> {
        self.attachments.pop_front().ok_or(DecodeError::MissingAttachment)
    }

""", '')
wire = wire_path.read_text()
file_boundary = '/// `IPC::File`: a file descriptor, which goes as an attachment.'
tests_boundary = '#[cfg(all(test, unix))]\nmod tests {'
assert wire.count(file_boundary) == 1 and wire.count(tests_boundary) == 1
assert wire.index(file_boundary) < wire.index(tests_boundary)
# Retain the entire exact upstream data codec and its tests, excluding the
# transport/file/endpoint section and only the attachment-specific test tail.
wire_path.write_text(wire[:wire.index(file_boundary)] + wire[wire.index(tests_boundary):])
replace(wire_path, tests_boundary, '#[cfg(test)]\nmod tests {')
replace(wire_path, '    use std::os::fd::OwnedFd;\n', '')
replace(wire_path, """        let (reader, writer) = std::io::pipe().unwrap();
        let bytes = 1u32.to_ne_bytes();
        let attachments = [Attachment::from_fd(OwnedFd::from(writer)).unwrap()];
        let files = Decoder::new(&bytes, attachments).decode::<Vec<File>>().unwrap();
        assert_eq!(files.len(), 1);
        drop(files);
        drop(reader);
        assert!(matches!(
            Decoder::new(&bytes, []).decode::<Vec<File>>(),
            Err(DecodeError::UnexpectedEnd)
        ));
""", '')

# Two additional test groups exercise moving actual File attachments, which
# are not part of this data-only feature. Keep the shared/boxed and prior
# scalar/derived codec tests, excluding just those unavailable groups.
wire = wire_path.read_text()
attach_tests = "    #[derive(Encode, Decode)]\n    struct CarriedFile {"
shared_test = "    #[test]\n    fn shared_and_boxed_slices_go_as_vectors()"
file_tests = "    #[test]\n    fn files_go_as_attachments()"
for boundary in (attach_tests, shared_test, file_tests):
    assert wire.count(boundary) == 1, boundary
assert wire.index(attach_tests) < wire.index(shared_test) < wire.index(file_tests)
assert wire.rstrip().endswith("}")
wire_path.write_text(wire[:wire.index(attach_tests)] +
                     wire[wire.index(shared_test):wire.index(file_tests)] + "}\n")

gfx = source / "Libraries/LibGfx/Rust"
original_manifest = (gfx / "Cargo.toml").read_text()
assert 'name = "libgfx_rust"' in original_manifest and 'png = "0.18"' in original_manifest
(gfx / "Cargo.toml").write_text(original_manifest.split('[features]')[0] + '''[features]
default = []
# Retain the original cfg name; the native build never enables CoreText.
core-text = []
[dependencies]
ak = { path = "../../../AK/Rust" }
liballocator = { path = "../../LibAllocator" }
foldhash = "0.2"
hashbrown = { version = "0.17.1", default-features = false }
libcompress_rust = { path = "../../LibCompress/Rust" }
libipc_rust = { path = "../../LibIPC/Rust", default-features = false, features = ["r9-data-only"] }
png = "0.18"
zerocopy = { version = "0.8", features = ["derive"] }
[build-dependencies]
ladybird_build_support = { path = "../../../Meta/RustBuildSupport" }
[lints]
workspace = true
''')
original_lib = (gfx / "src/lib.rs").read_text()
assert original_lib.count("pub mod png_encoder;") == 1
(gfx / "src/lib.rs").write_text(original_lib.split("// The unit tests")[0] +
    '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n'
    + ''.join(f'pub mod {name};\n' for name in ('bsp_tree', 'color', 'corner_radii', 'filter', 'geometry', 'image_frame', 'matrix', 'paint_enums', 'path', 'png_encoder', 'trigonometry', 'sfnt', 'woff', 'woff2'))
    + ''.join((f'pub mod {name};\n' if f'pub mod {name};' in original_lib else f'mod {name};\n') for name in FONT_MODULES)
    + 'mod ipc;\n'
    + '#[allow(dead_code, reason = "SIMD operations used by not-yet-enabled paths and text modules")]\nmod simd;\n'
    + ''.join(f'pub use {name}::*;\n' for name in ('color', 'corner_radii', 'geometry', 'matrix', 'paint_enums')))
stage_fonts(source)
# Original OpenType container decoders: visibility and a mechanical loop
# lint update only, no changed decoding or platform font service.
replace(gfx / "src/woff.rs", "pub(crate) fn unpack<", "pub fn unpack<")
# x_mins was resized to exactly num_glyphs just before this original loop.
replace(gfx / "src/woff2.rs", "for glyph_index in 0..usize::from(num_glyphs) {",
        "for (glyph_index, x_min) in info.x_mins.iter_mut().enumerate() {")
replace(gfx / "src/woff2.rs", "info.x_mins[glyph_index] = i16::from_be_bytes([high, low]);",
        "*x_min = i16::from_be_bytes([high, low]);")
# Restore the upstream derives unchanged now that the genuine data-only codec
# is present. Native r9 has a 64 KiB stack, unlike upstream's thread stacks.
# Limit external graph bytes/nodes/depth before any bounds traversal.
filter_path = gfx / "src/filter.rs"
replace(filter_path, 'pub const MAXIMUM_FILTER_DEPTH: usize = 1024;', """// This scratch crate is the r9-only bounded configuration, including
// the cbindgen output. A single constant keeps the generated C++
// depth limit consistent with the Rust caller.
pub const MAXIMUM_FILTER_DEPTH: usize = 32;
pub const R9_FILTER_MAX_BYTES: usize = 16 * 1024;
pub const R9_FILTER_MAX_NODES: usize = 1024;""")
replace(filter_path, '    pub fn serialized_may_affect_output_bounds(bytes: &[u8]) -> bool {',
        '''    pub fn serialized_may_affect_output_bounds(bytes: &[u8]) -> bool {
        // This upstream helper walks raw bytes recursively. Do not walk an
        // unvalidated peer graph on r9; malformed/deep inputs conservatively
        // affect bounds. The actual traversal below remains upstream.
        #[cfg(target_os = "r9")]
        if Self::deserialize(bytes).is_none() {
            return true;
        }''')
replace(filter_path, """        self.nests_no_deeper_than(MAXIMUM_FILTER_DEPTH)
            .then(|| self.serialize())""", """        if !self.nests_no_deeper_than(MAXIMUM_FILTER_DEPTH) {
            return None;
        }
        #[cfg(target_os = "r9")]
        if self.node_count_up_to(R9_FILTER_MAX_NODES) > R9_FILTER_MAX_NODES {
            return None;
        }
        let bytes = self.serialize();
        #[cfg(target_os = "r9")]
        if bytes.len() > R9_FILTER_MAX_BYTES {
            return None;
        }
        Some(bytes)""")
replace(filter_path, """    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Self::decode_node(decoder, 0)
    }""", """    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        #[cfg(target_os = "r9")]
        if decoder.remaining_bytes() > R9_FILTER_MAX_BYTES {
            return Err(DecodeError::SizeTooLarge(decoder.remaining_bytes()));
        }
        let graph = Self::decode_node(decoder, 0)?;
        #[cfg(target_os = "r9")]
        if graph.node_count_up_to(R9_FILTER_MAX_NODES) > R9_FILTER_MAX_NODES {
            return Err(DecodeError::InvalidValue("filter node budget"));
        }
        Ok(graph)
    }""")
# Genuine upstream non-text Path closure. The scratch graph omits the
# glyph/font cache and only its two public text-on-path methods, not the
# geometry, curves, arcs, measure, hit test, stroke, encoding or FFI bodies.
path_src = gfx / "src/path.rs"
for line in ("use std::cell::RefCell;", "use foldhash::fast::RandomState;",
             "use hashbrown::HashMap;", "use liballocator::BoxedSlice;", "mod glyph_outlines;"):
    replace(path_src, line + "\n", "")
path_text = path_src.read_text()
glyph_start = "/// A shaped run of glyphs in one font, as the path operations below take one."
stroke_start = "/// How a path is stroked, as `Path::stroke_to_fill()` takes it."
method_start = "    /// The outlines of the given glyphs, as one path."
method_end = "    /// The verbs of the contours of the path, each of which takes as many of the points as it stores."
test_start = "    #[test]\n    fn cached_glyph_owns_its_outline()"
test_end = "    #[test]\n    fn point_at_length_along_a_line()"
for first, last in ((glyph_start, stroke_start), (method_start, method_end), (test_start, test_end)):
    assert path_text.count(first) == 1 and path_text.count(last) == 1
    assert path_text.index(first) < path_text.index(last)
    path_text = path_text[:path_text.index(first)] + path_text[path_text.index(last):]
path_src.write_text(path_text)
replace(path_src, "pub use measure::PathVertex;", "pub use measure::{ContourMeasure, ContourMeasures, PathVertex};")
replace(path_src, "    /// The point at the given distance along the path, followed by the path's tangent there.",
        """    /// Native non-text clients can measure the original contour iterator directly.
    pub fn contour_measures(&self) -> ContourMeasures<'_> {
        ContourMeasure::contours_of(&self.geometry)
    }

    /// The point at the given distance along the path, followed by the path's tangent there.""")
replace(path_src, "    /// The path that the bytes describe. Bytes that describe no path give an empty path.",
        """    /// Native admission uses the strict decoder, not the legacy empty-path fallback.
    pub fn try_from_serialized_bytes(bytes: &[u8]) -> Option<Path> {
        encoding::decode(bytes).map(Self::from_geometry)
    }

    /// Native data export checks the exact count/byte budget before allocating.
    pub fn try_serialize_to_bytes(&self) -> Option<Vec<u8>> {
        encoding::fits_native_budget(self.verbs().len(), self.points().len(), self.conic_weights().len())
            .then(|| self.serialize_to_bytes())
    }

    /// The path that the bytes describe. Bytes that describe no path give an empty path.""")
encoding = gfx / "src/path/encoding.rs"
replace(encoding, "const HEADER_SIZE: usize = 16;", """const HEADER_SIZE: usize = 16;
// Native data admission limits, not a claim of a complete raster budget.
const R9_MAX_PATH_BYTES: usize = 64 * 1024;
const R9_MAX_PATH_VERBS: usize = 4096;
const R9_MAX_PATH_POINTS: usize = 8192;
const R9_MAX_PATH_WEIGHTS: usize = 4096;

pub(super) fn fits_native_budget(verbs: usize, points: usize, weights: usize) -> bool {
    if verbs > R9_MAX_PATH_VERBS || points > R9_MAX_PATH_POINTS || weights > R9_MAX_PATH_WEIGHTS {
        return false;
    }
    HEADER_SIZE + padded_to_four(verbs) + points * 8 + weights * 4 <= R9_MAX_PATH_BYTES
}""")
replace(encoding, "    let verbs_end = HEADER_SIZE.checked_add(padded_to_four(verb_count))?;",
        """    if bytes.len() > R9_MAX_PATH_BYTES
        || !fits_native_budget(verb_count, point_count, conic_weight_count)
    {
        return None;
    }
    let verbs_end = HEADER_SIZE.checked_add(padded_to_four(verb_count))?;""")
original_build = (gfx / "build.rs").read_text()
assert original_build.count('ladybird_build_support::generate_crate_ffi_header("RustFFI.h");') == 1
(gfx / "build.rs").write_text(original_build.split("use std::env;")[0] +
    'fn main() {\n    ladybird_build_support::generate_crate_ffi_header("RustFFI.h");\n}\n')

# Genuine LibCompositing tape/data-only slice. Keep the actual builder,
# command records, chunks and validation algorithms; omit the compositor
# runtime, media, host IPC, WebGL, and generated C++ API until those
# prerequisites are real. Keep the original data-only FontDescription
# codec and native realization, not the upstream descriptor transport. The root manifest explicitly disables build.rs:
# its WebGL/FFI generators are not needed by the pure Rust data proof.
compositing = source / "Libraries/LibCompositing/Rust"
compositing_manifest = (compositing / "Cargo.toml").read_text()
assert 'name = "libcompositing_rust"' in compositing_manifest and 'foldhash = "0.2"' in compositing_manifest
(compositing / "Cargo.toml").write_text(compositing_manifest.split("[lib]")[0] + """build = false

[lib]
crate-type = ["rlib"]

[dependencies]
ak = { path = "../../../AK/Rust" }
foldhash = { version = "0.2", default-features = false }
smallvec = { version = "1", features = ["union"] }
libgfx_rust = { path = "../../LibGfx/Rust", default-features = false }
libipc_rust = { path = "../../LibIPC/Rust", default-features = false, features = ["r9-data-only"] }
zerocopy = { version = "0.8", features = ["derive"] }

[lints]
workspace = true
""")
comp_root = compositing / "src/lib.rs"
comp_original = comp_root.read_text()
assert comp_original.count("pub mod display_list;") == 1
comp_root.write_text(comp_original.split("// The unit tests")[0] +
    '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n'
    + "pub mod animation_timing;\npub mod css_pixels;\npub mod display_list;\npub mod easing;\npub mod fast_hash;\npub mod filter_bytes;\npub mod font_description;\npub mod force_dark;\npub mod host;\npub mod node_slot_id;\npub mod visual_animation;\npub mod visual_context;\n")
# Use original upstream host/replay.rs and its real callback structs.
# No transport implementation or generated service IPC is enabled.
# The upstream scale helper is re-exported for the still-unused
# placement module; keep the implementation unchanged, exposing it to
# the native math fixture to prove the actual calculation.
replace(compositing / "src/visual_context/transforms_in_motion.rs",
        "pub(crate) fn largest_axis_scale(", "pub fn largest_axis_scale(")
replace(compositing / "src/visual_context/mod.rs",
        "pub(crate) use transforms_in_motion::largest_axis_scale;",
        "pub use transforms_in_motion::largest_axis_scale;")
# Existing placement/replay helper visibility only, so the native
# fixture can exercise these actual queries before replay is compiled.
queries = compositing / "src/visual_context/queries.rs"
for symbol in ("struct BackdropReader", "effect_with_backdrop_filter:", "fn backdrop_reader_by_reading_effect_index(",
               "struct NestingOfLiveEffects", "fn of(tree: &'a VisualContextTree)", "fn is_or_is_inside("):
    replace(queries, "pub(crate) " + symbol, "pub " + symbol)
replace(compositing / "src/visual_context/world_transforms.rs",
        "pub(crate) fn raster_inputs(", "pub fn raster_inputs(")
# These two visual-context maps key only bounded internal node/effect
# indices, never origins, security credentials or free-form peer strings.
# Use upstream LibCompositing's deterministic FastMap (already native)
# rather than std RandomState, which correctly fails closed without
# secure entropy on r9. Do not change the native CSPRNG policy.
tree_module = compositing / "src/visual_context/mod.rs"
replace(tree_module, "use std::collections::HashMap;", "use crate::fast_hash::FastMap;")
tree_source = tree_module.read_text()
assert tree_source.count("HashMap<u32,") == 2
assert tree_source.count("HashMap::new()") == 3
tree_module.write_text(tree_source.replace("HashMap<u32,", "FastMap<u32,")
    .replace("HashMap::new()", "FastMap::default()"))
# The actual complete visual context module now supplies its original
# transform-operation codec, instead of the previous extracted impls.
serialize = compositing / "src/visual_context/serialize.rs"
replace(serialize, "    if node_count > decoder.remaining_bytes() / T::MIN_ENCODED_SIZE {",
        """    if node_count > 1024 {
        return Err(DecodeError::SizeTooLarge(node_count));
    }
    if node_count > decoder.remaining_bytes() / T::MIN_ENCODED_SIZE {""")
replace(serialize, "let path = Path::from_serialized_bytes(decoder.read_bytes(serialized_path_size)?);",
        """let path = Path::try_from_serialized_bytes(decoder.read_bytes(serialized_path_size)?)
            .ok_or(DecodeError::InvalidValue("VisualContextTree clip path"))?;""")
replace(serialize, "        let structural_epoch = decoder.decode()?;",
        """        if decoder.remaining_bytes() > 256 * 1024 {
            return Err(DecodeError::SizeTooLarge(decoder.remaining_bytes()));
        }
        let structural_epoch = decoder.decode()?;""")
# Keep original full animated_transform_spaces and placement with replay.
# This upstream helper is used by the unported host descriptor FFI.
# Expose the existing implementation to the native probe, rather than
# suppressing unused-code warnings or inventing a replacement.
replace(compositing / "src/visual_animation.rs",
        "pub(crate) fn values_padded_with_zeros(",
        "pub fn values_padded_with_zeros(")
display_root = compositing / "src/display_list/mod.rs"
display_original = display_root.read_text()
assert display_original.count("pub mod validate;") == 1
display_root.write_text(display_original.split("pub mod animated_transform_spaces;")[0] +
    ''.join(f"pub mod {module};\n" for module in ("animated_transform_spaces", "builder", "chunks", "commands", "depth_sorted_plan",
        "effect_geometry", "layers", "nested_records", "placement", "plane_spaces",
        "raster_caches", "reach", "record_fields", "replay", "storage", "summary",
        "tape", "tile_keys", "tiles", "validate", "window_server_placement")) +
    "pub use zerocopy::{Immutable, IntoBytes};\n")
# Actual original placement, depth sorting, storage and replay. For
# native r9 only, exclude the unported image transfer (not local ownership)
# and adapt the internal raster cache's time/hasher to real AK primitives.
apply_replay_overlays(source)
# The record's glyph wire layout remains genuine; exclude only the
# conversion from the unported shaped-text runtime, which is not needed
# to build/validate a non-text tape.
commands = compositing / "src/display_list/commands.rs"
commands_text = commands.read_text()
glyph_conversion = """impl From<text_layout::PlacedGlyph> for DisplayListGlyph {
    fn from(placed: text_layout::PlacedGlyph) -> Self {
        Self {
            position: FloatPoint {
                x: placed.x,
                y: placed.y,
            },
            glyph_id: u32::from(placed.glyph.glyph_id),
        }
    }
}

"""
replace(commands, glyph_conversion, "")
# The pinned source predates this native nightly's
# clippy::unnecessary_as_slice lint. Retain upstream clone semantics
# (no algorithm change) with the direct Vec to_vec spelling.
replace(compositing / "src/display_list/builder.rs",
        "Chunk::named(self.bytes.as_slice().to_vec(), self.runs.as_slice().to_vec())",
        "Chunk::named(self.bytes.to_vec(), self.runs.to_vec())")
validator = compositing / "src/display_list/validate.rs"
replace(validator, "use libgfx_rust::filter::Filter;", "use libgfx_rust::filter::Filter;\nuse libgfx_rust::path::Path;")
replace(validator, "const RUN_SIZE: usize = size_of::<DisplayListCommandRun>();", """const RUN_SIZE: usize = size_of::<DisplayListCommandRun>();
// Native admission limits before allocation, not a raster work budget.
const R9_TAPE_BYTES: usize = 256 * 1024;
const R9_RUN_BYTES: usize = 64 * 1024;
const R9_COMMANDS: usize = 4096;
const R9_PENDING_STREAMS: usize = 1024;""")
replace(validator, "    // A span that is empty or holds a serialized filter graph", """    // Native path spans use the strict decoder, not the legacy
    // malformed-to-empty path fallback in the renderer.
    fn path(self, span: DisplayListDataSpan) -> Result<(), ValidationError> {
        let bytes = self.span(span)?;
        if !bytes.is_empty() && Path::try_from_serialized_bytes(bytes).is_none() {
            return Err("Display list command has a malformed path");
        }
        Ok(())
    }

    // A span that is empty or holds a serialized filter graph""")
# The real validator previously checked only that serialized path
# spans lay within the payload; explicitly validate data before use.
validator_text = validator.read_text()
for field, count in (("path_data", 6), ("shape_path_data", 1), ("spread_shadow_shape_path_data", 1)):
    old_call = f"p.span(command.{field})?"
    assert validator_text.count(old_call) == count, (field, validator_text.count(old_call))
    validator_text = validator_text.replace(old_call, f"p.path(command.{field})?")
validator.write_text(validator_text)
replace(validator, "p.span(read_command::<Canvas2DClipPath>(p.bytes).path_data)?;",
        "p.path(read_command::<Canvas2DClipPath>(p.bytes).path_data)?;")
replace(validator, "payload.span(clip.path_data)?;", "payload.path(clip.path_data)?;")
replace(validator, "    mut summary: Option<&mut RunSummary>,", "    mut summary: Option<&mut RunSummary>,\n    commands_left: &mut usize,")
replace(validator, "    while offset < records.len() {", """    while offset < records.len() {
        if *commands_left == 0 {
            return Err("Display list native command budget exceeded");
        }
        *commands_left -= 1;""")
replace(validator, "            pending.push(&payload.bytes[start..start + size]);", """            if pending.len() >= R9_PENDING_STREAMS {
                return Err("Display list native nested stream budget exceeded");
            }
            pending.push(&payload.bytes[start..start + size]);""")
validator_text = validator.read_text()
old_tape = "    if !tape.len().is_multiple_of(COMMAND_ALIGNMENT) || u32::try_from(tape.len()).is_err() {"
assert validator_text.count(old_tape) == 2
validator.write_text(validator_text.replace(old_tape, "    if tape.len() > R9_TAPE_BYTES || !tape.len().is_multiple_of(COMMAND_ALIGNMENT) || u32::try_from(tape.len()).is_err() {"))
replace(validator, "    if !run_bytes.len().is_multiple_of(RUN_SIZE) {",
        "    if run_bytes.len() > R9_RUN_BYTES || !run_bytes.len().is_multiple_of(RUN_SIZE) {")
replace(validator, "    let mut next_offset = 0;", "    let mut next_offset = 0;\n    let mut commands_left = R9_COMMANDS;")
replace(validator, "            Some(&mut summary),", "            Some(&mut summary),\n            &mut commands_left,")
replace(validator, "validate_records(records, TapeKind::RecordsNestedInDisplayListRecord, &mut pending, None)?;",
        "validate_records(records, TapeKind::RecordsNestedInDisplayListRecord, &mut pending, None, &mut commands_left)?;")
replace(validator, "    validate_records(tape, TapeKind::Canvas2D, &mut pending, None)?;",
        "    let mut commands_left = R9_COMMANDS;\n    validate_records(tape, TapeKind::Canvas2D, &mut pending, None, &mut commands_left)?;")

mixed = source / "r9-mixed"
(mixed / "src").mkdir(parents=True, exist_ok=True)
(mixed / "src/lib.rs").write_bytes((here / "textcodec-probe.rs").read_bytes() + b"\nmod replay_probe;\nmod font_unpack_probe;\nmod css_parse_probe;\nmod fontsrv_codec;\nmod fontsrv_native_face;\nmod fontsrv_classic_server;\nmod fontsrv_runner;\nmod fontsrv_client;\nmod fontsrv_service;\nmod font_cascade_probe;\nmod compositor_probe;\n")
(mixed / "src/gfx-process-state.rs").write_bytes((here / "gfx-process-state.rs").read_bytes())
(mixed / "src/replay_probe.rs").write_bytes((here / "replay-probe.rs").read_bytes())
(mixed / "src/font_unpack_probe.rs").write_bytes((here / "font-unpack-probe.rs").read_bytes())
(mixed / "src/css_parse_probe.rs").write_bytes((here / "css-parse-probe.rs").read_bytes())
# Retain the whole generic evaluator; only the ordinary-selector fixture
# uses it. Unused broader upstream APIs are deliberately out of profile.
with (mixed / "src/lib.rs").open("ab") as out:
    out.write(b"\n#[allow(dead_code)]\nmod css;\n#[allow(dead_code)]\nmod html_tree_probe;\nmod selector_entry;\n#[allow(dead_code)]\nmod layout;\n#[allow(dead_code)]\nmod painting;\n#[allow(dead_code)]\n#[path = \"layout/cow_column.rs\"]\nmod cow_column;\n#[allow(dead_code)]\n#[path = \"layout/fork_vec.rs\"]\nmod fork_vec;\n#[allow(dead_code)]\n#[path = \"layout/shape_writes.rs\"]\nmod shape_writes;\npub(crate) use libweb_css_parser::heap_size;\n")
stage_selector(source, mixed / "src/css")
stage_layout(source, mixed / "src")
# Use the already-reviewed HTML host fixture unchanged, adding the new
# subject module only to the mixed crate. The original stdak fixture and
# its complete tests remain independent.
(mixed / "src/html_tree_probe.rs").write_bytes(
    (here / "html-tree-probe.rs").read_bytes()
    + b"\n#[path = \"selector_subject.rs\"]\nmod selector_subject;\npub(crate) use selector_subject::{run_selector_fixture, run_cascade_fixture, run_inheritance_fixture, run_fetched_document_fixture};\n"
)
(mixed / "src/selector_subject.rs").write_bytes((here / "selector-subject.rs").read_bytes())
(mixed / "src/selector_entry.rs").write_bytes((here / "selector-entry.rs").read_bytes())
for file in ("fontsrv-codec", "fontsrv-native-face", "fontsrv-classic-server",
             "fontsrv-runner", "fontsrv-client", "fontsrv-service", "font-cascade-probe", "compositor-probe"):
    (mixed / "src" / (file.replace("-", "_") + ".rs")).write_bytes((here / (file + ".rs")).read_bytes())
jetstream = native.parent.parent / "vendor/jetstream/components"

(mixed / "Cargo.toml").write_text(f'''[package]
name = "r9_ak_textcodec"
version = "0.1.0"
edition = "2024"
[features]
default = ["font-cascade-probe"]
font-cascade-probe = []
[lib]
crate-type = ["staticlib"]
[dependencies]
smallvec = "=1.16.5"
icu_properties = {{ version = "=2.2.0", default-features = false, features = ["compiled_data"] }}
libweb_html_tokenizer = {{ path = "../Libraries/LibWeb/HTML/Parser/Rust", features = ["r9-standalone-names"] }}
libweb_css_parser = {{ path = "../Libraries/LibWeb/CSS/Parser/Rust", features = ["r9-parse-only"] }}
libweb_css_syntax = {{ path = "../Libraries/LibWeb/CSS/Syntax/Rust" }}
r9-cabi = {{ path = "{(native.parent / "cabi").as_posix()}" }}
libtextcodec_rust = {{ path = "../Libraries/LibTextCodec/Rust" }}
libgc_rust = {{ path = "../Libraries/LibGC/Rust", default-features = false }}
libgfx_rust = {{ path = "../Libraries/LibGfx/Rust" }}
libcompositing_rust = {{ path = "../Libraries/LibCompositing/Rust" }}
libipc_rust = {{ path = "../Libraries/LibIPC/Rust", default-features = false, features = ["r9-data-only"] }}
png = "=0.18.1"
libhttp_rust = {{ path = "../Libraries/LibHTTP/Rust", default-features = false, features = ["cpp"] }}
r9_native = {{ package = "r9-libc", path = "{native.as_posix()}" }}
r9-surface = {{ path = "{(native.parent / "surface").as_posix()}" }}
jetstream_9p = {{ path = "{(jetstream / 'jetstream_9p').as_posix()}", default-features = false, features = ["alloc"] }}
jetstream_wireformat = {{ path = "{(jetstream / 'jetstream_wireformat').as_posix()}", default-features = false, features = ["alloc"] }}
ak = {{ path = "../AK/Rust" }}
[lints]
workspace = true
''')

# Checked platform-only CSS parser adaptations, after the older lexer/URL overlays.
apply_css_overlays(source)
