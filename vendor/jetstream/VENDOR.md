# JetStream wireformat in r9

This is a source snapshot from [JetStream PR #763][pr], pinned to
[`487fa1bbb605e9293588efb7a602212294ea13ed`][rev]. The draft PR's
allocation-free wireformat changes are carried in the snapshot; the
published JetStream version is not used. See [LICENSE](LICENSE) for the
upstream BSD-3-Clause license and copyright notices.

We import `components/jetstream_wireformat` and its host-side derive
dependencies, `components/jetstream_macros` and `components/jetstream_codegen`.
All Rust source and tests are unmodified. The local change to the
wireformat manifest is to build only the rlib. This directory has a minimal
Cargo workspace, with a lockfile reduced from upstream to the retained crates.
r9 does not link it yet: no changes to `devmnt`, its 9P codec, or the
x86-64 boot path. The transports and RPC runtime aren't vendored.

A future bare-metal consumer must use `default-features = false` and
must not enable `std` elsewhere in the same target build. The carried
draft changes I/O trait identity when `std` is enabled, so feature
unification with a std consumer is not supported for that use.

## Check the import

From this directory:

```sh
cargo test --locked -p jetstream-r9-check --test core_no_alloc
cargo test --locked -p jetstream_wireformat --test core_no_alloc
for target in aarch64-unknown-none riscv64gc-unknown-none-elf x86_64-unknown-none; do
    cargo build --locked -p jetstream-r9-check --target "$target"
done
```

The check crate consumes the codec with default features disabled. We
omit the upstream static/shared library outputs because Cargo otherwise
tries to build them without a panic handler. The check compiles a derive
in target code and runs the upstream slice tests on the host. Proc macros
and code generation build on the host. To refresh, copy the three
components, license, README and lockfile from the new revision, reapply
the rlib-only manifest change, prune the lockfile and rerun these checks.

[pr]: https://github.com/sevki/jetstream/pull/763
[rev]: https://github.com/sevki/jetstream/commit/487fa1bbb605e9293588efb7a602212294ea13ed
