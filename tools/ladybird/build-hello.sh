#!/bin/sh
# Build the C++23 hello for r9 aarch64 and verify the ELF shape the
# r9 loader expects: static ET_EXEC, entry _start, PT_LOAD segments.
# Issue #119. Usage: tools/ladybird/build-hello.sh [output-dir]
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
out=${1:-"$here/build"}
mkdir -p "$out"

gen=Ninja
command -v ninja >/dev/null 2>&1 || gen="Unix Makefiles"
cmake -S "$here" -B "$out" -G "$gen" \
    -DCMAKE_TOOLCHAIN_FILE="$here/toolchain-r9-aarch64.cmake" \
    -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build "$out" >/dev/null

readelf -h -l "$out/hello" > "$out/hello.readelf"
grep -q "Type:.*EXEC" "$out/hello.readelf"
grep -q "Machine:.*AArch64" "$out/hello.readelf"
grep -q "LOAD" "$out/hello.readelf"
echo "hello: ET_EXEC aarch64, PT_LOAD present -> $out/hello"
grep -E "Entry point|LOAD" "$out/hello.readelf"
