#!/bin/sh
# Build the C++23 hello for r9 aarch64 and verify the ELF shape the
# r9 loader expects: static ET_EXEC, entry _start, PT_LOAD segments.
# Issue #119, #146 (one startup/heap via the native C ABI archive).
# Usage: tools/ladybird/build-hello.sh [output-dir] [libr9_cabi.a]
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
# Keep the build quiet on success but show the log on failure:
# a bare "build cxxhello failed" in CI hides the compiler error.
cmake -S "$here" -B "$out" -G "$gen" \
    -DCMAKE_TOOLCHAIN_FILE="$here/toolchain-r9-aarch64.cmake" \
    -DCMAKE_BUILD_TYPE=Release \
    -DR9_CABI_ARCHIVE="$archive" >"$out/configure.log" 2>&1 || {
        cat "$out/configure.log"; exit 1; }
cmake --build "$out" >"$out/build.log" 2>&1 || {
    cat "$out/build.log"; exit 1; }

for bin in hello akhello; do
    readelf -h -l "$out/$bin" > "$out/$bin.readelf"
    grep -q "Type:.*EXEC" "$out/$bin.readelf"
    grep -q "Machine:.*AArch64" "$out/$bin.readelf"
    grep -q "LOAD" "$out/$bin.readelf"
    echo "$bin: ET_EXEC aarch64, PT_LOAD present -> $out/$bin"
    grep -E "Entry point|LOAD" "$out/$bin.readelf"
done
