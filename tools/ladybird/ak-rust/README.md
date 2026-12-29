# Actual upstream AK/Rust native substrate (part of #178)

This is a **standalone guest probe**, not the finished AK/C++ FFI or
browser. It builds the entire pinned upstream Rust `ak` crate at
Ladybird commit `0c23a87c218d70221dbcd3380a990470c8609e74` (BSD-2-Clause)
from a checksum-verified archive, in the scratch target directory.
The original sources, manifests and generator input are not modified
in the upstream tree. `prepare.py` checks exact source context before
adding the r9 target backend and adapting the scratch workspace; the
committed lockfile holds the actual dependency closure. No fake Unix
target or rewritten AK algorithms are involved.

Run `cargo xtask smoke --arch aarch64 --semihosting --std-smoke` (and
the corresponding Clippy command). The existing std-smoke CI job builds
and embeds the distinct native `stdak` ELF, then asserts the actual
guest output and successful exit. The guest exercises upstream Zone
allocation/reset/trim/recommit including zeroed pages, ZeroedMemory,
the actual secondary stack switching assembly with a real protection
fault on the guard page, real UTF-8/WTF-8/UTF-16 decoding and validation,
and monotonic clock progression. Neither the kernel nor the fixture
uses a mock host-side VM or clock.

## Recorded portability limits

- Native VM operations are the existing private regions from #182.
  The address-space limit is the AArch64 r9 user-space top, 128 TiB;
  other architectures do not yet run this native user probe. Commit
  is eager and decommit can fail when region metadata is exhausted
  (the upstream infallible decommit contract asserts rather than
  continuing after failure). No executable or shared mapping provided.
- The existing native `#c/time` parser moves from C ABI to r9-libc,
  so both consumers read one complete native snapshot. Real UTC is
  unavailable; upstream's infallible realtime API therefore panics
  rather than fabricating a date. Coarse is just monotonic.
- The original static fly-string generator runs on the full pinned
  source and manifest, using its normal Rust-only backing table.
  This does not yet link that same table with C++ AK, or intern
  through the actual `ak_ffi` and allocator crate.
- Upstream's original Unicode case generator runs with **Rust 1.98.0**,
  its pinned host compiler. Running the generator with r9's 1.101
  nightly fails on supplementary-character expansion introduced
  in the newer Unicode data. Do not treat wide case operations as
  validated (some fallback mappings are compiled with the native
  Rust version). Before integrating string/FFI consumers, reconcile
  the Unicode versions and test full case mappings, including new
  supplementary expansions, across the C++ and Rust boundary.
  The isolated probe does not invoke those paths.
- Upstream built-in platform-neutral stack walk fallback remains
  unlinked, and thread/QoS, filesystem, JIT, wall clock, allocator FFI,
  randomness and C++ string operations are unproven. Do not use this
  probe as proof of those capabilities. #178 remains open until actual
  upstream AK/FFI plus LibTextCodec and its encoding_rs dependency
  share the native runtime and guest tests.
