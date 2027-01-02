#!/bin/sh
# Run inside the isolated native std toolchain selected by build-probe.sh.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../../.." && pwd)
# The committed gitlink and exact source bytes are checked by the shared helper.
export PYTHONDONTWRITEBYTECODE=1
pin=$(python3 "$here/source_pin.py")
cache="$root/target/r9-std-probe"
mkdir -p "$cache"
archive="$cache/ladybird-$pin-object.tar.gz"
archive_tmp=$(mktemp -d "$cache/.ladybird-archive.XXXXXX")
trap 'rm -rf "$archive_tmp"' EXIT HUP INT TERM
python3 "$here/source_pin.py" --archive "$archive_tmp/source.tar.gz" \
    --archive-format tar.gz --archive-prefix="ladybird-$pin/" >/dev/null
mv "$archive_tmp/source.tar.gz" "$archive"
rm -rf "$archive_tmp"
trap - EXIT HUP INT TERM
# Exact Cargo registry source used by the native parse-only seed adapter.
foldhash_archive="$cache/foldhash-0.2.0.crate"
foldhash_sha=77ce24cb58228fbb8aa041425bb1050850ac19177686ea6e0f41a70416f56fdb
if [ ! -f "$foldhash_archive" ]; then
    found=
    for candidate in "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/foldhash-0.2.0.crate; do
        if [ -f "$candidate" ]; then
            cp "$candidate" "$foldhash_archive.tmp"
            found=1
            break
        fi
    done
    if [ -z "$found" ]; then
        curl --fail --location --retry 3 https://static.crates.io/crates/foldhash/foldhash-0.2.0.crate -o "$foldhash_archive.tmp"
    fi
    printf '%s  %s\n' "$foldhash_sha" "$foldhash_archive.tmp" | sha256sum -c -
    mv "$foldhash_archive.tmp" "$foldhash_archive"
fi
printf '%s  %s\n' "$foldhash_sha" "$foldhash_archive" | sha256sum -c -
export R9_FOLDHASH_ARCHIVE="$foldhash_archive"
key=$(cat "$here/source_pin.py" "$here/verify-sources.py" "$here/build.sh" "$here/prepare.py" "$here/region-r9.rs" "$here/clock-r9.rs" "$here/probe.rs" "$here/textcodec-probe.rs" "$here/textcodec.cpp" "$here/gc-ffi.cpp" "$here/Cargo.lock" "$root/tools/rust-std/getrandom-r9.rs" "$here/unicode-identifier-r9.rs" "$here/parser-probe.rs" "$here/parity-reference.rs" "$here/gc-os-r9.rs" "$here/gc-probe.rs" "$here/compress-probe.rs" "$here/html-probe.rs" "$here/html-tree-probe.rs" "$here/css-probe.rs" "$here/png-probe.rs" "$here/gfx-geometry-probe.rs" "$here/gfx-filter-probe.rs" "$here/gfx-path-probe.rs" "$here/gfx-process-state.rs" "$here/display-list-probe.rs" "$here/animation-probe.rs" "$here/visual-context-probe.rs" "$here/replay-probe.rs" "$here/font-unpack-probe.rs" "$here/font_overlays.py" "$here/font-cascade-probe.rs" "$here/fontsrv-codec.rs" "$here/fontsrv-native-face.rs" "$here/fontsrv-classic-server.rs" "$here/fontsrv-runner.rs" "$here/fontsrv-client.rs" "$here/fontsrv-service.rs" "$here/replay_overlays.py" "$here/css_overlays.py" "$here/css-parse-probe.rs" "$here/selector_overlays.py" "$here/layout_overlays.py" "$here/sizing_overlays.py" "$here/sizing_group_overlays.py" "$here/sizing-group-host.rs" "$here/custom-property-host.rs" "$here/style-record-host.rs" "$here/sizing-profile.rs" "$here/cascade_overlays.py" "$here/cascade-host.rs" "$here/inherited-host.rs" "$here/selector-subject.rs" "$here/selector-entry.rs" "$here/native-rustc-wrapper.sh" "$here/compositor-probe.rs" "$root/user/surface/Cargo.toml" "$root/user/surface/src/lib.rs" | sha256sum | cut -d ' ' -f 1)
source="$cache/ladybird-$pin-$key"
if [ ! -d "$source" ]; then
    tmp=$(mktemp -d "$cache/.ladybird.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM
    tar -xzf "$archive" -C "$tmp" --strip-components=1
    python3 "$here/source_pin.py" --extracted "$tmp" >/dev/null
    python3 "$here/prepare.py" "$tmp" "$root/user/libc"
    cp "$here/Cargo.lock" "$tmp/Cargo.lock"
    mv "$tmp" "$source"
    trap - EXIT HUP INT TERM
fi
# The original upstream build.rs runs the actual static string generator
# over the pinned manifest and complete sources. Do not substitute a table.
cd "$source"
# Reverify every selected source even when reusing extracted scratch
# state. Stream the pinned Git-object archive once, comparing exact
# bytes or explicitly checked
# visibility-only overlays, and run the verifier's negative fixtures.
python3 "$here/verify-sources.py" "$archive" "$pin" "$source" --foldhash "$foldhash_archive"
# Upstream deliberately derives its case tables from Rust 1.98 Unicode 17.
# Nightly 1.101 contains newer mappings that violate upstream's generator
# assumptions. Use the exact original host toolchain here.
# Reuse an already installed exact compiler without contacting rustup's
# distribution server on every native lint/smoke invocation. A missing
# toolchain is still installed using the upstream version pin.
if ! host_version=$(env -u LD_LIBRARY_PATH -u RUSTC rustup run 1.98.0 rustc --version 2>/dev/null); then
    env -u LD_LIBRARY_PATH -u RUSTC rustup toolchain install 1.98.0 --profile minimal --no-self-update
    host_version=$(env -u LD_LIBRARY_PATH -u RUSTC rustup run 1.98.0 rustc --version)
fi
[ "$host_version" = "rustc 1.98.0 (88d9e12ae 2026-08-18)" ] || {
    echo "unexpected case-table host compiler: $host_version" >&2
    exit 1
}
export R9_AK_CASE_TABLES="$source/r9-generated/utf16_case_tables.rs"
if [ ! -f "$R9_AK_CASE_TABLES" ]; then
    mkdir -p "$source/r9-generated"
    cat > "$source/r9-generated/generate.rs" <<'RUST'
#[path = "../AK/Rust/generate/utf16_case.rs"]
mod generator;
fn main() {
    generator::generate(std::path::Path::new(&std::env::args().nth(1).unwrap()));
}
RUST
    # RUSTC and LD_LIBRARY_PATH are isolated for the native target; invoke
    # the pinned host compiler with its own loader, not the nightly driver.
    env -u LD_LIBRARY_PATH -u RUSTC rustup run 1.98.0 rustc --edition 2024 -O \
        "$source/r9-generated/generate.rs" -o "$source/r9-generated/generate"
    "$source/r9-generated/generate" "$source/r9-generated"
fi
# Unicode 17 ID_Start/ID_Continue reference from the exact upstream ICU4C
# 78.3 pin. Compare every code point using the same implementation linked
# into the guest. This host test is run by the std-smoke CI builds.
reference="$cache/icu-78.3-DerivedCoreProperties.txt"
if [ ! -f "$reference" ]; then
    curl --fail --location --retry 3 \
        https://raw.githubusercontent.com/unicode-org/icu/release-78.3/icu4c/source/data/unidata/DerivedCoreProperties.txt \
        -o "$reference.tmp"
    mv "$reference.tmp" "$reference"
fi
printf '%s  %s\n' "1740a9d1b84b42c78f84b01d4248c0c91272f22e88cbb4ed21869921812455a7" "$reference" | sha256sum -c -
env -u RUSTC -u LD_LIBRARY_PATH -u CARGO_ENCODED_RUSTFLAGS -u RUSTFLAGS \
    CARGO_TARGET_DIR="$cache/icu-id-parity-host" rustup run nightly-2026-10-27 cargo run --locked \
    -p r9_icu_id_parity -- "$reference"
if [ "${1:-}" = --lint ]; then
    env -u RUSTC -u LD_LIBRARY_PATH -u CARGO_ENCODED_RUSTFLAGS -u RUSTFLAGS \
        CARGO_TARGET_DIR="$cache/icu-id-parity-host" rustup run nightly-2026-10-27 cargo clippy --locked \
        -p r9_icu_id_parity -- -Dwarnings
fi
cargo_bin="$(dirname "$RUSTC")/cargo"
export RUSTC_WRAPPER="$here/native-rustc-wrapper.sh"
unset LADYBIRD_STATIC_FLY_STRINGS LADYBIRD_LINKS_AK LADYBIRD_BUILDS_AK
"$cargo_bin" -Zjson-target-spec -Zbuild-std=std,panic_abort \
    -Zbuild-std-features=compiler-builtins-mem build --locked -p r9_ak_probe \
    --target "$root/tools/rust-std/aarch64-unknown-r9.json" \
    --message-format=json-render-diagnostics > "$cache/native-rust-build.json"
# Only actual cbindgen output from the exact build.
python3 - "$cache/native-rust-build.json" <<'PYTHON'
import json, sys
from pathlib import Path
items = {"libunicode_rust": [], "libhttp_rust": [], "liburl_rust": [], "libgc_rust": []}
# CSS lexing uses the genuine infra-only WebCommon dependency, not a
# transport port or standalone C++ fly-string test implementation.
css_features = {}
wire_features = None
for line in Path(sys.argv[1]).read_text().splitlines():
    entry = json.loads(line)
    if entry.get("reason") == "compiler-artifact":
        name = entry["target"]["name"]
        assert name != "libcore_rust", name
        if name == "libipc_rust":
            wire_features = entry["features"]
        if name in ("libwebcommon_rust", "libweb_css_syntax"):
            css_features[name] = entry["features"]
    if entry.get("reason") == "build-script-executed":
        for name in items:
            if name in entry.get("package_id", ""):
                items[name].append(Path(entry["out_dir"]) / "RustFFI.h")
assert css_features == {"libwebcommon_rust": [], "libweb_css_syntax": []}, css_features
assert wire_features == ["r9-data-only"], wire_features
print("Native CSS build: real WebCommon infra-only; LibIPC data-only for LibGfx, no LibCore/transport compiled")
for name, symbols in {
    "libunicode_rust": ("icu_iso_date_to_calendar_date", "icu_calendar_date_to_iso_date"),
    "libhttp_rust": ("http_is_token", "http_header_list_extract_length"),
    "liburl_rust": ("rust_url_parse_host", "rust_url_basic_parse"),
    "libgc_rust": ("rust_gc_block_descriptor_table", "rust_gc_block_pool_allocate_block", "rust_gc_card_table"),
}.items():
    headers = items[name]
    assert len(headers) == 1 and headers[0].is_file(), (name, headers)
    header = headers[0].read_text()
    assert all(symbol in header for symbol in symbols), name
PYTHON
if [ "${1:-}" = --lint ]; then
    "$cargo_bin" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort \
        -Zbuild-std-features=compiler-builtins-mem --locked -p ak -p libunicode_rust -p libcrypto_rust -p libhttp_rust -p liburl_rust -p libregex_compiler -p libregex_rust -p libjs_abi -p libjs_parser -p libgc_rust -p libgfx_rust -p libcompositing_rust -p libipc_rust -p libcompress_rust -p libweb_html_tokenizer -p libweb_css_syntax -p r9_ak_probe -p r9_ak_textcodec \
        --target "$root/tools/rust-std/aarch64-unknown-r9.json" -- -Dwarnings
fi
cp "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/r9_ak_probe" "$cache/stdak.tmp"
readelf -h -l "$cache/stdak.tmp" > "$cache/stdak.readelf"
grep -q "Type:.*EXEC" "$cache/stdak.readelf"
grep -q "Machine:.*AArch64" "$cache/stdak.readelf"
grep -q "LOAD" "$cache/stdak.readelf"
readelf -sW "$cache/stdak.tmp" > "$cache/stdak.symbols"
for symbol in _start main rust_gc_heap_region_init rust_gc_block_descriptor_table rust_gc_card_table rust_gc_block_pool_allocate_block unicode_code_point_has_identifier_start_property unicode_code_point_has_identifier_continue_property __getrandom_v03_custom icu_iso_date_to_calendar_date icu_calendar_date_to_iso_date http_is_token http_extract_header_values http_header_list_extract_length http_parse_single_range_header_value http_header_list_sort_and_combine png_rust_encode; do
    awk -v symbol="$symbol" '$8 == symbol && $7 != "UND" { n++ } END { exit n != 1 }' "$cache/stdak.symbols"
done
# A pure Rust host/origin probe must not invent the C++ URL policy/BlobURL hooks.
if grep -Eq ' (url_rust_file_scheme_urls_have_tuple_origins|url_rust_registrable_domain|url_rust_blob_url_entry_[a-z_]+)$' "$cache/stdak.symbols"; then
    echo "unexpected C++ URL policy or BlobURL hook symbols in native probe" >&2
    exit 1
fi
# This is deliberately the header closure, not a crypto or SQLite port.
if grep -Eq ' (EVP_|OPENSSL_|RAND_|CRYPTO_|sqlite3_)' "$cache/stdak.symbols"; then
    echo "unexpected crypto/SQLite symbols in HTTP header fixture" >&2
    exit 1
fi
mv "$cache/stdak.tmp" "$cache/stdak"

# A single native std/C ABI/AK/LibTextCodec static archive. The generated
# cbindgen header comes from this exact Cargo build, never a handwritten ABI.
"$cargo_bin" -Zjson-target-spec -Zbuild-std=std,panic_abort \
    -Zbuild-std-features=compiler-builtins-mem build --locked -p r9_ak_textcodec \
    --target "$root/tools/rust-std/aarch64-unknown-r9.json" \
    --message-format=json-render-diagnostics > "$cache/textcodec-build.json"
# Retrieve the headers from this exact mixed Cargo build, namespace the
# GC, LibHTTP and PNG-only LibGfx headers as upstream CMake does.
# Generate from the exact mixed archive; do not hand-write FFI.
header_dir="$cache/mixed-generated"
python3 - "$cache/textcodec-build.json" "$header_dir" <<'PYTHON'
import json, shutil, sys
from pathlib import Path
items = {"libtextcodec_rust": [], "libgc_rust": [], "libhttp_rust": [], "libgfx_rust": []}
features = {}
for line in Path(sys.argv[1]).read_text().splitlines():
    entry = json.loads(line)
    if entry.get("reason") == "compiler-artifact":
        name = entry["target"]["name"]
        assert name != "libcore_rust", name
        if name in ("libweb_css_parser", "libwebcommon_rust", "libweb_css_syntax", "liburl_rust", "libipc_rust", "libweb_html_tokenizer"):
            features[name] = entry["features"]
    if entry.get("reason") == "build-script-executed":
        for name in items:
            if name in entry.get("package_id", ""):
                items[name].append(Path(entry["out_dir"]) / "RustFFI.h")
assert features == {
    "libweb_css_parser": ["r9-parse-only"],
    "libweb_html_tokenizer": ["r9-standalone-names"],
    "libwebcommon_rust": ["r9-mime-type"],
    "libweb_css_syntax": [],
    "liburl_rust": ["r9-no-blob-entry"],
    "libipc_rust": ["r9-data-only"],
}, features
print("Native CSS parse-only: real parser, bounded authority profile, no alternate IPC")
for name, relative in {"libtextcodec_rust": "RustFFI.h", "libgc_rust": "LibGC/RustFFI.h", "libhttp_rust": "LibHTTP/RustFFI.h", "libgfx_rust": "LibGfx/RustFFI.h"}.items():
    headers = items[name]
    assert len(headers) == 1 and headers[0].is_file(), (name, headers)
    dest = Path(sys.argv[2]) / relative
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(headers[0], dest)
    assert dest.read_bytes() == headers[0].read_bytes()
    assert "cbindgen:0.29.2" in dest.read_text().replace(" ", ""), name
    if name == "libgfx_rust":
        assert "PNGEncodeOptions" in dest.read_text() and "png_rust_encode" in dest.read_text()
PYTHON
if [ "${1:-}" = --lint ]; then
    "$cargo_bin" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort \
        -Zbuild-std-features=compiler-builtins-mem --locked -p libtextcodec_rust -p libgc_rust -p libhttp_rust -p libgfx_rust -p libweb_css_parser -p r9_ak_textcodec \
        --target "$root/tools/rust-std/aarch64-unknown-r9.json" -- -Dwarnings
fi
cxx=
for candidate in clang++-23 clang++-19 clang++-18 clang++-17 clang++; do
    if command -v "$candidate" >/dev/null 2>&1; then cxx=$candidate; break; fi
done
[ -n "$cxx" ] || { echo "clang++ required for actual native TextCodec fixture" >&2; exit 1; }
ladybird="$root/tools/ladybird"
"$cxx" --target=aarch64-unknown-none -ffreestanding -fno-exceptions -frtti \
    -fno-stack-protector -std=c++23 -nostdinc -nostdinc++ \
    -isystem "$("$cxx" -print-resource-dir)/include" \
    -I"$ladybird/include" -I"$ladybird/cabi/include" -I"$header_dir" -Wall -Wextra -Werror -O2 \
    -nostdlib -static -fuse-ld=lld -Wl,-m,aarch64elf -Wl,-zmax-page-size=4096 \
    -Wl,--gc-sections -Wl,-u,_start -Wl,--strip-debug -T"$root/user/lib/user.ld" \
    "$here/textcodec.cpp" "$here/gc-ffi.cpp" "$ladybird/cxx_runtime.cpp" \
    "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/libr9_ak_textcodec.a" -o "$cache/stdcodec.tmp"
readelf -h -l "$cache/stdcodec.tmp" > "$cache/stdcodec.readelf"
grep -q "Type:.*EXEC" "$cache/stdcodec.readelf"
grep -q "Machine:.*AArch64" "$cache/stdcodec.readelf"
grep -q "LOAD" "$cache/stdcodec.readelf"
readelf -sW "$cache/stdcodec.tmp" > "$cache/stdcodec.symbols"
for symbol in _start main strlen malloc free r9_std_allocate textcodec_rust_get_standardized_encoding textcodec_rust_decode_to_utf8 textcodec_rust_decode_to_utf16 textcodec_rust_encode_from_utf8 rust_gc_address_space_size rust_gc_heap_region_init rust_gc_block_descriptor_table rust_gc_card_table rust_gc_block_pool_create rust_gc_block_pool_allocate_block rust_gc_block_pool_destroy rust_gc_heap_region_committed_end; do
    awk -v symbol="$symbol" '$8 == symbol && $7 != "UND" { n++ } END { exit n != 1 }' "$cache/stdcodec.symbols"
done
mv "$cache/stdcodec.tmp" "$cache/stdcodec"
# Publish the mixed archive beside stdcodec so xtask's build-http.py can
# link the vendored LibHTTP C++ core TUs against this exact archive
# (genuine libhttp_rust included) without guessing the Cargo target dir.
cp "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/libr9_ak_textcodec.a" "$cache/libr9_ak_textcodec.a.tmp"
mv "$cache/libr9_ak_textcodec.a.tmp" "$cache/libr9_ak_textcodec.a"

python3 "$here/build-gfx.py" --mixed-archive "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/libr9_ak_textcodec.a" \
    --mixed-generated "$header_dir" --source "$source" \
    --cxx-cache "$root/target/cxxhello/CMakeCache.txt" --ak-headers "$root/target/cxxhello/generated" \
    --output "$cache/stdgfx"
