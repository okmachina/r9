#!/bin/sh
# Build the C++23 hello for r9 aarch64 and verify the ELF shape the
# r9 loader expects: static ET_EXEC, entry _start, PT_LOAD segments.
# Issue #119, #146 (one startup/heap via the native C ABI archive).
# Usage: tools/ladybird/build-hello.sh [output-dir] [libr9_cabi.a]
# R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=1 additionally builds the
# unaudited hand-written EVP shim experiment (#198, vectors
# only). R9_EXPERIMENTAL_HTTP_SHIM=1 likewise builds the
# hand-written http_is_token stand-in + LibHTTP client (#193,
# pending real libhttp_rust #204). Defaults are OFF/fail-closed
# and this script asserts the resulting akhello contains no
# EVP symbols and no http_is_token.
# Without an archive argument the production archive (no guest-test
# feature) is built with cargo first; xtask passes its own copy.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
out=${1:-"$here/build"}
archive=${2:-}
mkdir -p "$out"

if [ -z "$archive" ]; then
    (cd "$root" && cargo build --locked -p r9-cabi --target aarch64-unknown-none)
    archive="$root/target/aarch64-unknown-none/debug/libr9_cabi.a"
fi
# CMake wants an absolute path for the archive.
case "$archive" in
    /*) ;;
    *) archive=$(CDPATH= cd -- "$(dirname -- "$archive")" && pwd)/$(basename -- "$archive") ;;
esac

gen=Ninja
command -v ninja >/dev/null 2>&1 || gen="Unix Makefiles"
experimental_crypto=${R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO:-0}
case "$experimental_crypto" in
    1|ON|on|true) experimental_crypto=ON ;;
    *) experimental_crypto=OFF ;;
esac
experimental_http=${R9_EXPERIMENTAL_HTTP_SHIM:-0}
case "$experimental_http" in
    1|ON|on|true) experimental_http=ON ;;
    *) experimental_http=OFF ;;
esac
cmake -S "$here" -B "$out" -G "$gen" \
    -DCMAKE_TOOLCHAIN_FILE="$here/toolchain-r9-aarch64.cmake" \
    -DCMAKE_BUILD_TYPE=Release \
    -DR9_EXPERIMENTAL_HANDWRITTEN_CRYPTO="$experimental_crypto" \
    -DR9_EXPERIMENTAL_HTTP_SHIM="$experimental_http" \
    -DR9_CABI_ARCHIVE="$archive" >/dev/null
cmake --build "$out" >/dev/null

for bin in hello akhello; do
    readelf -h -l "$out/$bin" > "$out/$bin.readelf"
    grep -q "Type:.*EXEC" "$out/$bin.readelf"
    grep -q "Machine:.*AArch64" "$out/$bin.readelf"
    grep -q "LOAD" "$out/$bin.readelf"
    echo "$bin: ET_EXEC aarch64, PT_LOAD present -> $out/$bin"
    grep -E "Entry point|LOAD" "$out/$bin.readelf"
done

# Fail-closed assertion (#198): the default akhello must contain
# no production EVP symbols (no hand-written crypto linked); the
# explicit experiment must actually contain them, so a silently
# ignored flag cannot masquerade as a vectors run.
if readelf -sW "$out/akhello" | grep -qE ' EVP_(Q_digest|Q_mac|MD_fetch|DigestInit_ex)'; then
    if [ "$experimental_crypto" != ON ]; then
        echo "akhello: EVP symbols present in DEFAULT build -- hand-written crypto leaked" >&2
        exit 1
    fi
    echo "akhello: WARNING experimental hand-written EVP shim linked (unaudited, vectors only)"
else
    if [ "$experimental_crypto" = ON ]; then
        echo "akhello: experiment flag ON but no EVP symbols linked" >&2
        exit 1
    fi
    echo "akhello: no EVP symbols (fail closed, hashes unavailable)"
fi

# Same gate for http_is_token (#193/#204): absent by default,
# present only under the explicit experiment.
if readelf -sW "$out/akhello" | grep -qE ' http_is_token$'; then
    if [ "$experimental_http" != ON ]; then
        echo "akhello: http_is_token present in DEFAULT build -- hand-written FFI leaked" >&2
        exit 1
    fi
    echo "akhello: WARNING experimental http_shim linked (hand-written http_is_token)"
else
    if [ "$experimental_http" = ON ]; then
        echo "akhello: http experiment flag ON but no http_is_token linked" >&2
        exit 1
    fi
    echo "akhello: no http_is_token (LibHTTP unavailable, real provider pending #204)"
fi
