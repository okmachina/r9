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
cmake -S "$here" -B "$out" -G "$gen" \
    -DCMAKE_TOOLCHAIN_FILE="$here/toolchain-r9-aarch64.cmake" \
    -DCMAKE_BUILD_TYPE=Release \
    -DR9_CABI_ARCHIVE="$archive" >/dev/null
cmake --build "$out" >/dev/null

for prog in hello eventloop; do
    readelf -h -l "$out/$prog" > "$out/$prog.readelf"
    grep -q "Type:.*EXEC" "$out/$prog.readelf"
    grep -q "Machine:.*AArch64" "$out/$prog.readelf"
    grep -q "LOAD" "$out/$prog.readelf"
    echo "$prog: ET_EXEC aarch64, PT_LOAD present -> $out/$prog"
done
grep -E "Entry point|LOAD" "$out/hello.readelf"
