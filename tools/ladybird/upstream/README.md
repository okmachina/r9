# Vendored upstream Ladybird AK subset (#166)

Real upstream code, not hand-written AK-shaped scaffolding. This is
the first slice of epic #88 / #131 that compiles and runs actual
Ladybird sources on r9.

## Pin

- Upstream: https://github.com/LadybirdBrowser/ladybird
- Commit: `0c23a87c218d70221dbcd3380a990470c8609e74`
- Commit date: 2026-12-28T23:55:04+01:00
  ("LibWeb: Interpolate 2D transform matrices in 2D")
- Vendored: 2026-12-29 by Muse (ok machina), issue #166.

## Licence

BSD-2-Clause. `LICENSE` in this directory is upstream's licence
file, copied verbatim; every vendored file keeps its own copyright
header (`AK/Checked.h` additionally carries its Apple BSD header).
Redistribution conditions are in `LICENSE`.

## What is vendored, and modifications

38 files under `AK/`, **byte-identical to the pinned commit — no
local modifications**. The set is the exact include closure of
`AK/Vector.h`, `AK/Error.h`, `AK/Optional.h` and `AK/StringView.h`
plus the two upstream translation units that link against r9 today,
`AK/Error.cpp` and `AK/kmalloc.cpp` (the latter without
`ENABLE_LADYBIRD_ALLOCATOR`/allocation tracing, so it allocates
through the C malloc family — on r9, the one shared native heap):

    AK/AllocationTrace.h    AK/Forward.h            AK/Span.h
    AK/Array.h              AK/HashFunctions.h      AK/StdLibExtraDetails.h
    AK/Assertions.h         AK/IterationDecision.h  AK/StdLibExtras.h
    AK/Badge.h              AK/Iterator.h           AK/StringConversions.h
    AK/BitCast.h            AK/Noncopyable.h        AK/StringHash.h
    AK/Checked.h            AK/NumericLimits.h      AK/StringUtils.h
    AK/Concepts.h           AK/Optional.h           AK/StringView.h
    AK/Diagnostics.h        AK/Platform.h           AK/Traits.h
    AK/EnumBits.h           AK/ReverseIterator.h    AK/Try.h
    AK/Error.cpp            AK/Error.h              AK/TypeList.h
    AK/FFIHelpers.h         AK/Find.h               AK/TypedTransfer.h
    AK/Types.h              AK/Variant.h            AK/Vector.h
    AK/kmalloc.cpp          AK/kmalloc.h

Updating the pin means re-copying these paths from the new commit,
re-running the guest smoke, and updating the commit/date above —
never editing vendored files in place. If an upstream file ever
needs a local change, record it here as a patch with its reason.

## What runs

`/bin/akhello` (`tools/ladybird/akhello.cpp`, built by the same
CMake project as cxxhello) exercises upstream `AK::Vector` (heap
growth through upstream `ak_kmalloc`, inline capacity),
`AK::ErrorOr`/`TRY`, `AK::Error`, `AK::Optional`, `AK::StringView`,
`AK::Checked` and `AK::Variant`; exact output is asserted in the
aarch64 guest smoke.

The r9-side surface AK needs is hand-written and labelled as such:
`tools/ladybird/ak_shim.cpp` (the `ak_*` assertion hooks upstream
implements in `AK/Assertions.cpp`, plus `posix_memalign`), the
freestanding C++ subset headers in `tools/ladybird/include/`
(`<compare>`, `<initializer_list>`, `<iterator>` and
`std::construct_at`/`destroy_at` were added for this slice), and
the C ABI headers/archive. None of that is upstream code.

## What does not work yet

See `GAPS.md` in this directory: the exact, categorized list from
actual build attempts against this pin.

## AK::String closure (#170)

102 files under `AK/` now, still byte-identical to the pinned
commit (verified by `cmp` against the pin): the String closure —
`String`, `StringBase`, `StringBuilder`, `ByteString`,
`ByteStringImpl`, `StringView`, `StringUtils`, `Utf8View`,
`Utf16String`, `Utf16StringData`, `Utf16View`, `Utf16StringBuilder`,
`Utf16FlyString`, plus `Format`, `LexicalPath`, `ThreadID`, `Time`
and `StringConversions` translation units and their header closure.

Generated headers: `AK/Debug.h.in` and `AK/Backtrace.h.in` are
vendored byte-identical; `tools/ladybird/CMakeLists.txt` runs the
same `configure_file(... @ONLY)` step upstream's `AK/CMakeLists.txt`
does, all `*_DEBUG` flags unset and no Backtrace library found,
into the build tree. Generated files are never hand-edited.

Third-party dependencies, pinned to upstream's `vcpkg.json`
versions, byte-identical to their releases:

- `simdutf/` 9.5.0 amalgamation (Apache-2.0/MIT, licence in the
  files), built `SIMDUTF_NO_THREADS` — r9 has no user threads yet.
  Decision: vendor the real library rather than shim its API;
  AK's UTF-8/16 validation and conversion is then upstream's own
  code path, NEON dispatch included.
- `zmij/` v1.2 (`zmij.h`, `zmij-to-chars.h`, `zmij.cc`, LICENSE) —
  AK::Format float formatting.
- `fast_float/` 8.3.3 headers + licences — StringConversions
  float parsing.

r9-side surface added for this closure, all hand-written and
labelled: fly-string interning table (`ak_fly_shim.cpp`, upstream
does this in Rust; empty static-string table until the generator
runs), printf subset, `gmtime_r`/`localtime_r` (UTC only, no
timezone database), `getpid` via `/proc/self/status`, `write`,
`gettimeofday`, ASCII ctype, pthread single-thread surface
(`pthread_getname_np` returns ENOSYS, which AK::Format handles),
emulated TLS for `thread_local` until real TLS (Dot #156), and the
freestanding C++ headers `<concepts>`, `<limits>`, `<bit>`,
`<charconv>`, `<tuple>`, `<version>`, `<system_error>` plus C/C++
wrapper headers. `akhello` guest proof now covers AK::String,
StringBuilder, Utf8View and AK::Format (`String::formatted` with
zmij float output), asserted in aarch64 smoke.

## LibTextCodec closure (#176)

11 files under `LibTextCodec/`, byte-identical to the pinned commit
(verified by git blob hash against the pin): the C++ layer
(`Decoder.h/.cpp`, `Encoder.h/.cpp`, `Forward.h`, upstream
`CMakeLists.txt` for provenance) and the Rust crate
(`Rust/Cargo.toml`, `Rust/build.rs`, `Rust/cbindgen.toml`,
`Rust/src/lib.rs`, `Rust/src/streaming_decoder.rs`). Same
BSD-2-Clause licence as above; every file keeps its copyright
header.

Upstream's core is that Rust crate over `encoding_rs` 0.8.44 (the
WHATWG Encoding Standard; no ICU). It uses std — `catch_unwind`,
`Vec`, `sync::Once`, `thread::panicking`, `process::abort` — plus
path dependencies on `AK/Rust`, `Libraries/RustAllocator`,
`Meta/RustBuildSupport` and `Libraries/RustPanic.rs` /
`RustDemangle.rs`, none of which are vendored here. r9 has no Rust
std target yet, so the crate is vendored for provenance and its FFI
contract but **not compiled**.

What runs instead, hand-written and labelled in
`tools/ladybird/textcodec_shim/`: `RustFFI.h` (declarations matching
the Rust `#[no_mangle]` signatures and symbol names, standing in
for upstream's cbindgen output), `LibTextCodec/Export.h` (empty
`TEXTCODEC_API`, as CMake's `generate_export_header` emits for a
static target), and `textcodec_shim.cpp` implementing the four FFI
functions for UTF-8, UTF-16LE, UTF-16BE and windows-1252 with
WHATWG label matching and replacement/fatal error handling. Every
other WHATWG encoding fails cleanly (no decoder / `false`) rather
than returning wrong bytes; see `GAPS.md`. The upstream C++
`Decoder`/`Encoder` — BOM sniffing, output-encoding mapping,
isomorphic decode/encode — is the real code and runs in the
`akhello` aarch64 guest proof (UTF-8 replacement and fatal mode,
UTF-16LE/BE decode, BOM sniff, windows-1252 decode/encode with
unmappable reporting, isomorphic round-trip).
