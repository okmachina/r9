#!/bin/sh
# Build an actual C++23 caller against the Rust r9 C ABI (not host libc).
# xtask has already built the Rust archive for the guest.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../../.." && pwd)
archive=$1
out=$2
clang=${R9_CLANG:-clang++}
"$clang" --target=aarch64-unknown-none -ffreestanding -std=c++23 \
    -ftls-model=initial-exec -fno-exceptions -frtti -fno-stack-protector -fno-builtin -O2 \
    -Wall -Wextra -Werror -nostdinc -isystem "$("$clang" -print-resource-dir)/include" \
    -I "$here/include" -I "$here/../include" -nostdlib \
    -static -fuse-ld=lld -Wl,-m,aarch64elf -Wl,-zmax-page-size=4096 \
    -Wl,--gc-sections -Wl,--strip-debug -T "$root/user/lib/user.ld" \
    "$here/smoke.cpp" "$here/../cxx_runtime.cpp" "$archive" -o "$out"
readelf -h -l "$out" > "$out.readelf"
grep -q 'Type:.*EXEC' "$out.readelf"
grep -q 'Machine:.*AArch64' "$out.readelf"
grep -q 'LOAD' "$out.readelf"
