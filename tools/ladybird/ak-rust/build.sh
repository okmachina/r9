#!/bin/sh
# Run inside the isolated native std toolchain selected by build-probe.sh.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../../.." && pwd)
pin=0c23a87c218d70221dbcd3380a990470c8609e74
sha=2a8f7f380c3ab785a564b6e2a8f6d600f1cf6a2641186f6b1ab69967ac8d007e
cache="$root/target/r9-std-probe"
archive="$cache/ladybird-$pin.tar.gz"
verify() { printf '%s  %s\n' "$sha" "$archive" | sha256sum -c -; }
if [ ! -f "$archive" ]; then
    curl --fail --location --retry 3 "https://codeload.github.com/LadybirdBrowser/ladybird/tar.gz/$pin" -o "$archive.tmp"
    mv "$archive.tmp" "$archive"
fi
verify
key=$(cat "$here/prepare.py" "$here/region-r9.rs" "$here/clock-r9.rs" "$here/probe.rs" "$here/Cargo.lock" | sha256sum | cut -d ' ' -f 1)
source="$cache/ladybird-$pin-$key"
if [ ! -d "$source" ]; then
    tmp=$(mktemp -d "$cache/.ladybird.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM
    tar -xzf "$archive" -C "$tmp" --strip-components=1
    python3 "$here/prepare.py" "$tmp" "$root/user/libc"
    cp "$here/Cargo.lock" "$tmp/Cargo.lock"
    mv "$tmp" "$source"
    trap - EXIT HUP INT TERM
fi
# The original upstream build.rs runs the actual static string generator
# over the pinned manifest and complete sources. Do not substitute a table.
cd "$source"
# Upstream deliberately derives its case tables from Rust 1.98 Unicode 17.
# Nightly 1.101 contains newer mappings that violate upstream's generator
# assumptions. Use the exact original host toolchain here.
env -u LD_LIBRARY_PATH -u RUSTC rustup toolchain install 1.98.0 --profile minimal --no-self-update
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
cargo_bin="$(dirname "$RUSTC")/cargo"
unset LADYBIRD_STATIC_FLY_STRINGS LADYBIRD_LINKS_AK LADYBIRD_BUILDS_AK
"$cargo_bin" -Zjson-target-spec -Zbuild-std=std,panic_abort \
    -Zbuild-std-features=compiler-builtins-mem build --locked -p r9_ak_probe \
    --target "$root/tools/rust-std/aarch64-unknown-r9.json"
if [ "${1:-}" = --lint ]; then
    "$cargo_bin" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort \
        -Zbuild-std-features=compiler-builtins-mem --locked -p ak -p r9_ak_probe \
        --target "$root/tools/rust-std/aarch64-unknown-r9.json" -- -Dwarnings
fi
cp "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/r9_ak_probe" "$cache/stdak.tmp"
readelf -h -l "$cache/stdak.tmp" > "$cache/stdak.readelf"
grep -q "Type:.*EXEC" "$cache/stdak.readelf"
grep -q "Machine:.*AArch64" "$cache/stdak.readelf"
grep -q "LOAD" "$cache/stdak.readelf"
mv "$cache/stdak.tmp" "$cache/stdak"
