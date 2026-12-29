#!/bin/sh
# Build an opt-in, restricted Rust std fixture against an isolated pinned
# rust-src overlay. The installed toolchain is never edited.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../.." && pwd)
expected='rustc 1.101.0-nightly (16d1ffac1 2026-10-26)'
actual=$(cd "$root" && rustc --version)
if [ "$actual" != "$expected" ]; then
    printf 'r9 std overlay requires %s (got %s)\n' "$expected" "$actual" >&2
    exit 1
fi
sysroot=$(cd "$root" && rustc --print sysroot)
cache="$root/target/r9-std-probe"
mkdir -p "$cache"
key=$(cat "$here/r9-std.patch" "$here/aarch64-unknown-r9.json" | sha256sum | cut -d ' ' -f 1)
isolated="$cache/sysroot-$key"
if [ ! -d "$isolated" ]; then
    tmp=$(mktemp -d "$cache/.sysroot.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM
    cp -a "$sysroot/." "$tmp/"
    (cd "$tmp/lib/rustlib/src/rust/library" && patch --batch --fuzz=0 -p1 < "$here/r9-std.patch")
    mv "$tmp" "$isolated"
    trap - EXIT HUP INT TERM
fi
# Keep the patched standard library's artifacts separate from normal builds.
export CARGO_TARGET_DIR="$cache/build-$key"
export RUSTC="$isolated/bin/rustc"
export PATH="$isolated/bin:$PATH"
# `cargo run xtask` prepends its original rustc dynamic libraries to
# LD_LIBRARY_PATH. Loading that compiler driver makes even the copied
# rustc report the original sysroot! Pin the isolated libraries first.
host=$(cd "$root" && "$RUSTC" -vV | sed -n 's/^host: //p')
export LD_LIBRARY_PATH="$isolated/lib:$isolated/lib/rustlib/$host/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
if [ "$("$RUSTC" --print sysroot)" != "$isolated" ]; then
    echo 'r9 std: compiler did not select the isolated sysroot' >&2
    exit 1
fi
unset RUSTFLAGS
export CARGO_ENCODED_RUSTFLAGS="$(printf '%s\037%s\037%s\037%s\037%s\037%s\037%s\037%s' --cfg 'getrandom_backend="custom"' -C "link-arg=-T$root/user/lib/user.ld" -C link-arg=-zmax-page-size=4096 -C link-arg=--strip-debug)"
cd "$here/probe"
# Cargo's json-target-spec opt-in and restricted_std feature are deliberate;
# this target does not claim a complete standard library port.
"$isolated/bin/cargo" -Zjson-target-spec -Zbuild-std=std,panic_abort \
    -Zbuild-std-features=compiler-builtins-mem build --locked \
    --target "$here/aarch64-unknown-r9.json"
if [ "${1:-}" = --lint ]; then
    "$isolated/bin/cargo" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort \
        -Zbuild-std-features=compiler-builtins-mem --locked \
        --target "$here/aarch64-unknown-r9.json" -- -Dwarnings
    "$isolated/bin/cargo" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort         -Zbuild-std-features=compiler-builtins-mem --locked         --manifest-path "$root/Cargo.toml" -p r9-libc         --target "$here/aarch64-unknown-r9.json" -- -Dwarnings
fi
cp "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/r9_std_probe" "$cache/stdprobe.tmp"
mv "$cache/stdprobe.tmp" "$cache/stdprobe"


# Build ONE target-native Rust static archive (std + r9-libc + C ABI),
# then link the freestanding C++ launcher against it. No no_std archive.
cd "$root"
"$isolated/bin/cargo" -Zjson-target-spec -Zbuild-std=std,panic_abort \
    -Zbuild-std-features=compiler-builtins-mem build --locked -p r9-cabi --features guest-std-probe \
    --target "$here/aarch64-unknown-r9.json"
if [ "${1:-}" = --lint ]; then
    "$isolated/bin/cargo" clippy -Zjson-target-spec -Zbuild-std=std,panic_abort \
        -Zbuild-std-features=compiler-builtins-mem --locked -p r9-cabi --features guest-std-probe \
        --target "$here/aarch64-unknown-r9.json" -- -Dwarnings
fi
cxx=
for candidate in clang++-23 clang++-19 clang++-18 clang++-17 clang++; do
    if command -v "$candidate" >/dev/null 2>&1; then cxx=$candidate; break; fi
done
[ -n "$cxx" ] || { echo "clang++ required for native mixed std smoke" >&2; exit 1; }
ladybird="$root/tools/ladybird"
"$cxx" --target=aarch64-unknown-none -ffreestanding -fno-exceptions -frtti \
    -fno-stack-protector -std=c++23 -nostdinc -nostdinc++ \
    -isystem "$("$cxx" -print-resource-dir)/include" \
    -I"$ladybird/include" -I"$ladybird/cabi/include" -Wall -Wextra -Werror -O2 \
    -nostdlib -static -fuse-ld=lld -Wl,-m,aarch64elf -Wl,-zmax-page-size=4096 \
    -Wl,--gc-sections -Wl,-u,_start -Wl,--strip-debug -T"$root/user/lib/user.ld" \
    "$ladybird/mixedstd.cpp" "$ladybird/cxx_runtime.cpp" \
    "$CARGO_TARGET_DIR/aarch64-unknown-r9/debug/libr9_cabi.a" -o "$cache/stdmixed.tmp"
readelf -h -l "$cache/stdmixed.tmp" > "$cache/stdmixed.readelf"
grep -q "Type:.*EXEC" "$cache/stdmixed.readelf"
grep -q "Machine:.*AArch64" "$cache/stdmixed.readelf"
grep -q "LOAD" "$cache/stdmixed.readelf"
readelf -sW "$cache/stdmixed.tmp" > "$cache/stdmixed.symbols"
for symbol in _start main strlen malloc free r9_std_allocate; do
    awk -v symbol="$symbol" '$8 == symbol && $7 != "UND" { n++ } END { exit n != 1 }' "$cache/stdmixed.symbols"
done
mv "$cache/stdmixed.tmp" "$cache/stdmixed"

sh "$root/tools/ladybird/ak-rust/build.sh" "${1:-}"
