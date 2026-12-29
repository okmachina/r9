#!/bin/sh
# LibWeb build probe (epic #88, issue #218). Documentation-grade:
# not a guest proof, vendors nothing. Same shape as libjs-probe.sh
# (#197), one layer up.
#
# What it does:
#   1. Fetches Ladybird at the pinned commit and verifies the tarball
#      against the same SHA-256 tools/ladybird/ak-rust/build.sh pins.
#   2. Syntax-only compiles the smallest real LibWeb DOM C++ TU,
#      Libraries/LibWeb/DOM/MutationType.cpp (366 bytes at the pin),
#      for aarch64 freestanding C++23 against the extracted upstream
#      headers plus r9's freestanding subset and C ABI headers.
#   3. Categorises the compiler errors (generated headers, missing
#      upstream headers, missing std headers, other) instead of
#      stubbing anything to make the compile pass.
#   4. Prints the Rust dependency closure from the pinned manifests:
#      libweb_html_tokenizer (ak + liballocator) and
#      libweb_css_syntax (ak + libwebcommon_rust + smallvec) are the
#      smallest real LibWeb closures and the next build targets;
#      libweb_rust / libweb_bindings_rust are the full DOM/bindings
#      graph and are not small.
#
# Actual result: recorded in docs/ladybird-libweb-audit.md from
# running this script against the checksum-verified pin.
#
# Usage: tools/ladybird/libweb-probe.sh [--categorize-only <log> | --self-test]
# --self-test runs the categoriser on the committed fixture log and
# asserts its counts; that is the deterministic part wired into CI.
# The full download/compile probe stays an optional expected-failure
# diagnostic, not a CI gate.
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
    # LibWeb/Export.h + the 179 cbindgen FFI headers + CSS/HTML
    # generator output + IDL bindings are all build-dir products.
    gen=$(grep -Ec "fatal error: '((LibWeb|LibJS|LibGC|LibCore|LibURL|LibGfx|LibIPC|LibCrypto|LibTextCodec|LibUnicode|LibRegex|LibThreading|LibCompositing|LibFetch|LibWebCommon)/Export|AK/(Debug|Backtrace)|LibJS/Embedding/(ABI|Layout)|LibWeb/(Bindings/[A-Za-z0-9_/]*|CSS/(PropertyID|Keyword|DescriptorID|Enums|PseudoClass|PseudoElement|TransformFunctions|Units)|HTML/MediaControlsDOM)|([A-Za-z0-9_/]*RustFFI|HTMLTokenizerRustFFI))\.h' file not found" "$log" || true)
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

if [ "${1:-}" = --self-test ]; then
    out=$(categorize "$here/libweb-probe-fixture.log")
    echo "$out"
    # Fixture: 3 generated, 5 missing total, 1 std, 6 error lines, and
    # the recorded actual first error must stay first.
    for want in "generated-header errors: 3" \
                "missing-header errors (total): 5" \
                "of which std headers beyond r9 subset: 1" \
                "error lines (total): 6"; do
        case "$out" in
            *"$want"*) ;;
            *) echo "libweb-probe self-test: missing '$want'" >&2; exit 1 ;;
        esac
    done
    # Assert the exact line immediately following "-- first error:".
    # A substring check would also match the sorted missing-headers
    # list above it, so swapping the fixture's generated-header lines
    # would still pass.
    first_error=$(printf '%s\n' "$out" | awk '
        /^-- first error:$/ { getline; print; exit }')
    want_first="AK/Utf8View.h:12:10: fatal error: 'AK/Debug.h' file not found"
    if [ "$first_error" != "$want_first" ]; then
        echo "libweb-probe self-test: first error is '$first_error', want '$want_first'" >&2
        exit 1
    fi
    echo "libweb-probe self-test: ok"
    exit 0
fi

cache="$root/target/ladybird-libweb-probe"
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
for manifest in Libraries/LibWeb/HTML/Parser/Rust/Cargo.toml \
                Libraries/LibWeb/CSS/Syntax/Rust/Cargo.toml \
                Libraries/LibWeb/Rust/Cargo.toml \
                Libraries/LibWeb/Bindings/Rust/Cargo.toml; do
    echo "-- $manifest"
    sed -n '/^\[dependencies\]/,/^\[/p' "$source/$manifest" | head -40
done

cxx=
for candidate in clang++-23 clang++-19 clang++-18 clang++-17 clang++; do
    if command -v "$candidate" >/dev/null 2>&1; then cxx=$candidate; break; fi
done
[ -n "$cxx" ] || { echo "clang++ required" >&2; exit 1; }
log="$cache/mutationtype-syntax.log"
echo "== syntax-only compile: Libraries/LibWeb/DOM/MutationType.cpp ($cxx, aarch64 freestanding)"
set +e
"$cxx" --target=aarch64-unknown-none -ffreestanding -fno-exceptions -frtti \
    -fno-stack-protector -std=c++23 -nostdinc -nostdinc++ \
    -isystem "$("$cxx" -print-resource-dir)/include" \
    -I"$source" -I"$source/Libraries" \
    -I"$here/include" -I"$here/cabi/include" \
    -Wno-user-defined-literals -fsyntax-only \
    "$source/Libraries/LibWeb/DOM/MutationType.cpp" >"$log" 2>&1
status=$?
set -e
categorize "$log"
if [ "$status" -eq 0 ]; then
    echo "probe: MutationType.cpp syntax-checks (link closure still unproven)"
else
    echo "probe: MutationType.cpp does not compile yet (exit $status); full log: $log"
fi
exit "$status"
