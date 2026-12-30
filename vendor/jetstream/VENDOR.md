# JetStream wireformat and 9P core in r9

This is a source snapshot from [JetStream][jetstream], pinned to the
`jetstream-9p-no-std` branch at
[`b37220f68e18047756c5e3bce09e1e4b1fd006da`][rev] — the no-std 9P2000
protocol core (r9 #32 slice 1), an unmerged draft. It carries the
allocation-free wireformat changes from [JetStream PR #763][pr] plus
slice 1's `alloc` layer and `jetstream_9p` core; the published
JetStream version is not used. See [LICENSE](LICENSE) for the
upstream BSD-3-Clause license and copyright notices.

We import `components/jetstream_wireformat`, `components/jetstream_9p`
and their host-side derive dependencies, `components/jetstream_macros`
and `components/jetstream_codegen`. All Rust source and tests are
unmodified. The local changes to the manifests are to build only the
rlib, and, for `jetstream_9p`, to drop the `std` feature and its
optional dependencies (`jetstream_rpc`, `jetstream_libc`,
`trait-variant`): the `std` half — the 9P2000.L message set, the async
trait and the RPC server — is not vendored for building, and only the
`alloc` core is built. The four component manifests are also made
self-contained: their `edition`, `description`, `license`,
`repository`, `readme` and `documentation` are written out literally
instead of inherited from the workspace, because r9's own workspace
loads them as path dependencies and has no `workspace.package` for
them to inherit from (the values are the vendor workspace's). This directory has a minimal Cargo workspace,
with a lockfile reduced from upstream to the retained crates. r9's
mount client (`port::devmnt`) links the `jetstream_9p` core with
`default-features = false, features = ["alloc"]`; the transports and
RPC runtime aren't vendored. The two target-side manifests explicitly use an
empty `[lints]` table so the standalone native Ladybird workspace does not
imply inheritance of that unrelated workspace's lint policy. No Rust source
or protocol behaviour changes.

A future bare-metal consumer must use `default-features = false` and
must not enable `std` elsewhere in the same target build. The carried
draft changes I/O trait identity when `std` is enabled, so feature
unification with a std consumer is not supported for that use.

## Check the import

From this directory:

```sh
cargo test --locked -p jetstream-r9-check --test core_no_alloc
cargo test --locked -p jetstream-r9-check --test ninep_no_alloc
cargo test --locked -p jetstream_wireformat --test core_no_alloc
for target in aarch64-unknown-none riscv64gc-unknown-none-elf x86_64-unknown-none; do
    cargo build --locked -p jetstream-r9-check --target "$target"
done
```

The check crate consumes the codec and the 9P core with default
features disabled. We omit the upstream static/shared library outputs
because Cargo otherwise tries to build them without a panic handler.
The check compiles a derive in target code and runs the upstream slice
tests on the host. Proc macros and code generation build on the host.
To refresh, copy the components, license, README and lockfile from
the new revision, reapply the rlib-only manifest change (and, for
`jetstream_9p`, the removal of the `std` feature and its optional
dependencies), prune the lockfile and rerun these checks.

[jetstream]: https://github.com/sevki/jetstream
[pr]: https://github.com/sevki/jetstream/pull/763
[rev]: https://github.com/sevki/jetstream/commit/b37220f68e18047756c5e3bce09e1e4b1fd006da
