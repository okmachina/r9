#!/usr/bin/env python3
"""Apply a small checked r9 overlay to a scratch copy of pinned upstream."""
import pathlib
import sys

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
manifest.write_text('[workspace]\nmembers = ["AK/Rust", "Meta/RustBuildSupport", "r9-probe", "Libraries/LibTextCodec/Rust", "Libraries/LibJS/ABI", "r9-mixed", "Libraries/LibHTTP/Rust", "Libraries/LibCrypto/Rust", "Libraries/LibUnicode/Rust"]\nresolver = "2"\n\n[profile.dev]\npanic = "abort"\nopt-level = 1\ndebug = false\n\n' + lints)
probe = source / "r9-probe"
(probe / "src").mkdir(parents=True, exist_ok=True)
(probe / "src/main.rs").write_bytes((here / "probe.rs").read_bytes())
(probe / "Cargo.toml").write_text(f'''[package]
name = "r9_ak_probe"
version = "0.1.0"
edition = "2024"
[dependencies]
ak = {{ path = "../AK/Rust" }}
libhttp_rust = {{ path = "../Libraries/LibHTTP/Rust", default-features = false, features = ["cpp"] }}
libunicode_rust = {{ path = "../Libraries/LibUnicode/Rust", default-features = false }}
libjs_abi = {{ path = "../Libraries/LibJS/ABI" }}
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
replace(source / "Libraries/LibCrypto/Rust/src/lib.rs", 'use core::ffi::{CStr, c_int, c_uint};', '#![cfg_attr(target_os = "r9", feature(restricted_std))]\n\nuse core::ffi::{CStr, c_int, c_uint};')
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
pub fn abort_on_panic<F: FnOnce() -> R, R>(f: F) -> R { f() }

#[cfg(not(all(target_os = "r9", panic = "abort")))]
#[allow(dead_code)]
pub fn abort_on_panic''')
mixed = source / "r9-mixed"
(mixed / "src").mkdir(parents=True, exist_ok=True)
(mixed / "src/lib.rs").write_bytes((here / "textcodec-probe.rs").read_bytes())
(mixed / "Cargo.toml").write_text(f'''[package]
name = "r9_ak_textcodec"
version = "0.1.0"
edition = "2024"
[lib]
crate-type = ["staticlib"]
[dependencies]
r9-cabi = {{ path = "{(native.parent / "cabi").as_posix()}" }}
libtextcodec_rust = {{ path = "../Libraries/LibTextCodec/Rust" }}
ak = {{ path = "../AK/Rust" }}
[lints]
workspace = true
''')
