#!/bin/sh
# LibJS build probe (epic #88/#131, issue #197). Documentation-grade:
# not wired into CI, not a guest proof, vendors nothing.
#
# What it does:
#   1. Fetches Ladybird at the pinned commit and verifies the tarball
#      against the same SHA-256 tools/ladybird/ak-rust/build.sh pins.
#   2. Syntax-only compiles the smallest real LibJS C++ TU,
#      Libraries/LibJS/Heap/Cell.cpp (200 bytes at the pin), for
#      aarch64 freestanding C++23 against the extracted upstream
#      headers plus r9's freestanding subset and C ABI headers.
#   3. Categorises the compiler errors (generated headers, missing
#      upstream headers, missing std headers, other) instead of
#      stubbing anything to make the compile pass.
#   4. Prints the Rust dependency closure from the pinned manifests:
#      libjs_abi (no deps) and libjs_parser (ak + libunicode_rust)
#      are the smallest real closures and the next build targets.
#
# Expected result today: failure at a generated header
# (LibJS/Export.h does not exist in the pinned tree).
# closure does not compile. See docs/ladybird-libjs-audit.md.
#
# Usage: tools/ladybird/libjs-probe.sh [--categorize-only <log>]
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
pin=0c23a87c218d70221dbcd3380a990470c8609e74
# Same pin + checksum as tools/ladybird/ak-rust/build.sh (#190/#194).
sha=2a8f7f380c3ab785a564b6e2a8f6d600f1cf6a2641186f6b1ab69967ac8d007e

categorize() {
    log=$1
    echo "== categorised errors in $log"
    # Generated headers: named in the audit; absent from the tree.
    gen=$(grep -Ec "fatal error: '(LibJS/Export|LibGC/Export|AK/Debug|AK/Backtrace|LibJS/Embedding/(ABI|Layout))\.h' file not found" "$log" || true)
    missing=$(grep -Ec "fatal error: '[^']+' file not found" "$log" || true)
    std=$(grep -Ec "fatal error: '(concepts|ranges|coroutine|thread|shared_mutex|condition_variable|set|unordered_set|iostream|locale|filesystem)' file not found" "$log" || true)
    other=$(grep -Ec "error:" "$log" || true)
    echo "generated-header errors: $gen"
    echo "missing-header errors (total): $missing"
    echo "  of which std headers beyond r9 subset: $std"
    echo "error lines (total): $other"
    echo "-- first missing headers:"
    grep -Eo "fatal error: '[^']+' file not found" "$log" | sort -u | head -20 || true
    echo "-- first error:"
    grep -m1 -E "error:" "$log" || echo "(none)"
}

if [ "${1:-}" = --categorize-only ]; then
    categorize "$2"
    exit 0
fi

cache="$root/target/ladybird-libjs-probe"
mkdir -p "$cache"
archive="$cache/ladybird-$pin.tar.gz"
if [ ! -f "$archive" ]; then
    curl --fail --location --retry 3 \
        "https://codeload.github.com/LadybirdBrowser/ladybird/tar.gz/$pin" \
        -o "$archive.tmp"
    mv "$archive.tmp" "$archive"
fi
printf '%s  %s\n' "$sha" "$archive" | sha256sum -c -
source="$cache/ladybird-$pin"
if [ ! -d "$source" ]; then
    tmp=$(mktemp -d "$cache/.ladybird.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM
    tar -xzf "$archive" -C "$tmp" --strip-components=1
    mv "$tmp" "$source"
    trap - EXIT HUP INT TERM
fi

echo "== Rust closure at pin (from pinned manifests)"
for manifest in Libraries/LibJS/ABI/Cargo.toml \
                Libraries/LibJS/Parser/Rust/Cargo.toml \
                Libraries/LibJS/Rust/Cargo.toml; do
    echo "-- $manifest"
    sed -n '/^\[dependencies\]/,/^\[/p' "$source/$manifest" | head -30
done

cxx=
for candidate in clang++-23 clang++-19 clang++-18 clang++-17 clang++; do
    if command -v "$candidate" >/dev/null 2>&1; then cxx=$candidate; break; fi
done
[ -n "$cxx" ] || { echo "clang++ required" >&2; exit 1; }
log="$cache/cell-syntax.log"
echo "== syntax-only compile: Libraries/LibJS/Heap/Cell.cpp ($cxx, aarch64 freestanding)"
set +e
"$cxx" --target=aarch64-unknown-none -ffreestanding -fno-exceptions -frtti \
    -fno-stack-protector -std=c++23 -nostdinc -nostdinc++ \
    -isystem "$("$cxx" -print-resource-dir)/include" \
    -I"$source" -I"$source/Libraries" \
    -I"$here/include" -I"$here/cabi/include" \
    -Wno-user-defined-literals -fsyntax-only \
    "$source/Libraries/LibJS/Heap/Cell.cpp" >"$log" 2>&1
status=$?
set -e
categorize "$log"
if [ "$status" -eq 0 ]; then
    echo "probe: Cell.cpp syntax-checks (link closure still unproven)"
else
    echo "probe: Cell.cpp does not compile yet (exit $status); full log: $log"
fi
exit "$status"
