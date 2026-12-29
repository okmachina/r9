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
export CARGO_ENCODED_RUSTFLAGS="$(printf '%s\037%s\037%s\037%s\037%s\037%s' -C "link-arg=-T$root/user/lib/user.ld" -C link-arg=-zmax-page-size=4096 -C link-arg=--strip-debug)"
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
