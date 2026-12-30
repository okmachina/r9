# Native restricted Rust std for r9

This is the first **cross-compiled userspace** Rust std slice, not a complete
Rust target or self-hosting toolchain. `aarch64-unknown-r9.json` is a static
ELF target for a single OS thread per process; it intentionally advertises no
native Rust TLS or shared-address-space threading. The existing freestanding
kernel and userspace build paths are unchanged. The probe must opt in to
`#![feature(restricted_std)]` until r9 implements the remaining platform API.

The patch overlays the pinned Rust nightly source (1.101.0-nightly,
`16d1ffac1`, toolchain `nightly-2026-10-27`). It borrows the general PAL
approach from the MIT-licensed [Alino/agent9 rust9](https://github.com/Alino/agent9/tree/main/rust9)
9front port, but implements r9's own native syscall and existing reclaiming
heap ABI rather than importing that port's older cc9/a.out runtime or copying
its version-specific dispatcher files. The small patch is against upstream
Rust, licensed MIT/Apache-2.0; the r9-specific additions are part of r9.

`build-probe.sh` verifies the exact compiler pin, copies its sysroot into a
patch-hash-specific build directory, and applies the source patch there. It
never modifies rustup's installed toolchain. The Cargo build uses the pinned
rust-src and an isolated artifact directory, enabling compiler-builtins memory
primitives and static linking through r9's existing user linker script.

Supported in this slice:

- Compiler-provided entry to `main`, kernel argv, `std::env::args`, and native
  process exit (nonzero integer status becomes a nonempty Plan 9 error string).
- Native `System`/default Rust allocation using r9-libc's existing reclaiming
  heap, including alignment, zero fill, realloc and free. No second heap.
- `stdin`, `stdout`, `stderr` and failure propagation through the native
  read/write syscall ABI, with a small coarse error translation (not POSIX
  errno compatibility). Writes to closed native fds must not silently succeed.
- Private process-local standard-library synchronization/TLS helpers for a
  single OS thread. Shared-memory threads, Rust TLS destructor semantics and
  native thread creation are not provided.

Monotonic `std::time::Instant` uses the native `#c/time` counter and checked
duration arithmetic. Wall-clock `SystemTime::now` remains unsupported; boot-relative
time must not be interpreted as UTC.

Missing: filesystem, networking, wall clock, environment variables beyond
argv, process spawning, full error mapping, unwinding/backtraces, shared-memory
threads and complete `libc`/platform bindings. Native secure entropy now works
when the bootloader provides a trusted seed (#174).
Unsupported upstream PAL fallbacks must not be interpreted as real r9 support.
Randomness uses the native `#c/random` device (direct # path bypasses
namespace mounts); unseeded boot or exhaustion terminates std without a
predictable HashMap seed. The getrandom 0.4 custom backend is verified in
the probe; downstream crates must explicitly select it and link the adapter.
See entropy.md for the trust boundary and remaining limitations. #75 tracks
the full target.

## Actual guest test

```sh
cargo xtask clippy --arch aarch64 --semihosting --std-smoke
cargo xtask smoke --arch aarch64 --semihosting --std-smoke
cargo xtask smoke --arch aarch64 --semihosting --std-smoke --entropy-smoke
```

This builds a real Rust executable using `std`, boots the regular kernel and
starts it via native ELF exec. The fixture verifies argv, formatting and
output, vector allocation, over-aligned `alloc_zeroed`/realloc/release, and an
error on writing to a closed native descriptor. A separate guest process
requests a randomized `HashMap`; its exact diagnostic/nonempty exit is required
on an unseeded boot. The seeded lane checks real std and getrandom output,
including read splitting, against the native bootloader-seeded device. The ordinary kernel,
network, TLS and shell regression tests are retained. The dedicated CI job
runs this opt-in guest path on pull requests alongside all ordinary checks.

## C++ with native Rust std (mixed archive)

The native std probe build also constructs `libr9_cabi.a` for the real
`aarch64-unknown-r9` target, in a single Cargo dependency graph with std
and r9-libc. The freestanding C++ program links only that archive, not
the no_std C ABI archive in addition. The C++ launcher exports
`r9_mixed_main(int, const char *const *)`; our Rust archive supplies the
`main` called by native r9-libc's one `_start`. A target-scoped overlay
wrapper calls real Rust `lang_start_internal` (initialization and
cleanup); C++ constructors, the entry and C++ finalizers run inside its
body. Normal return propagates zero/nonzero status using r9's native
exit strings, and finalizers run before std flushes output. As before,
immediate C or Rust exits and aborts do not promise Rust cleanup and the
underlying restricted std still does not imply threads or an entropy source on every platform.

The std-smoke guest runs both successful and nonzero-return cases. The
mixed fixture calls Rust std from a C++ constructor, entry and destructor,
checks native argv, allocates with Rust std, frees with C, verifies C
reuse and releases via Rust std, and checks exact lifecycle markers and
the failure status. The native C ABI's `strlen` is supplied by r9-libc
on the r9 target (one definition), so no duplicated implementation,
startup, allocator or compiler runtime is linked.
