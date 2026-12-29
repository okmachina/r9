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

## LibCore file-IO closure (#179)

11 files under `LibCore/`, byte-identical to the pinned commit
(verified by `cmp` against the pin): `File.h/.cpp`,
`FilePosix.cpp`, `Handle.h/.cpp`, `ElapsedTimer.h/.cpp`,
`System.h`, `AddressInfoVector.h`, `Forward.h`, and upstream
`CMakeLists.txt` for provenance. Plus 8 more AK files the closure
needs, also byte-identical: `BufferedStream.h`, `CircularBuffer.h`,
`NonnullOwnPtr.h`, `OwnPtr.h`, `Random.h`, `RefCounted.h`,
`Stream.cpp`, `CircularBuffer.cpp`. Same BSD-2-Clause licence as above.

What runs: pinned upstream `Core::File` (open/read/write/seek/
tell/stat/append/read_until_eof, `InputBufferedFile` line
reads, `open_regular_file_or_directory`) and
`Core::ElapsedTimer`, in the `akhello` aarch64 guest proof,
asserted in xtask, with MustBeNew and truncate-on-#e asserted
there as honest ENOSYS refusals that touch nothing.
`create_temporary` does not run: entropy is available
(#c/random, #174/#201) but atomic create-exclusive is not. There is
no `Core::IODevice` at this pin; the stream abstraction is
`AK::Stream`/`SeekableStream`, which `File` implements.

The substrate is real Plan 9 fds, not a FILE* table: r9-cabi
gained a POSIX-shaped fd surface (`user/cabi/src/fd.rs`:
open/create/read/write/close/lseek/dup/stat/fstat/ftruncate/
unlink/usleep/fcntl over the Plan 9 syscalls, Dir records parsed
for struct stat, fwstat length for truncate). `write(2)` moved
there from ak_shim.cpp's stdout/stderr-only version.

Hand-written and labelled in `tools/ladybird/libcore_shim/`:
`libcore_shim.cpp` implements the `Core::System` subset
File/Handle link against (upstream `LibCore/System.cpp` is not
vendored: it wraps sockets/spawn/mmap/poll/signals in POSIX
shape, and r9's are /net files, rfork/exec, waitread), `flock`
failing ENOSYS, and `AK::fill_with_random` over the native
secure random device #c/random (upstream `AK/Random.cpp`
static_asserts on an unknown OS; the shim aborts if entropy is
unavailable rather than supply predictable bytes).
Its headers are the POSIX-shaped declarations `LibCore/System.h`
includes (fcntl/signal/poll/netdb/spawn/termios/…), each stating
what is and is not implemented; `LibCore/Export.h` there stands
in for CMake's `generate_export_header` on a static target.
Exact gaps: `GAPS.md`, #179 update.

## LibCrypto hash closure (#186, gated by #198): hashes unavailable

7 files under `LibCrypto/`, byte-identical to the pinned commit
(verified by git blob hash against the pin): `Hash/Hash.h/.cpp`,
`Authentication/HMAC.h/.cpp`, `OpenSSL.h`, `OpenSSLForward.h`, and
upstream `CMakeLists.txt` for provenance. Same BSD-2-Clause
licence as above; every file keeps its copyright header.

At this pin LibCrypto has no hash implementation of its own and
no MD5: `HashKind` is SHA1, SHA256, SHA384, SHA512, SHA3-256,
SHA3-384, SHA3-512, and `Hash.cpp`/`HMAC.cpp` delegate to OpenSSL
EVP (`EVP_Q_digest`, `EVP_MD_CTX_*`, `EVP_Q_mac`); upstream
CMakeLists links `OpenSSL::Crypto` (Ladybird `vcpkg.json`
override `openssl 3.6.5#1`). r9 has no vetted crypto, and
OpenSSL 3.x EVP is a provider architecture (generated headers,
perlasm, threads/RAND/config) that cannot be subset-vendored
byte-identical in a slice — see `GAPS.md`, #186/#198 update.

So the default build **fails closed**: `Hash.cpp`, `HMAC.cpp`
and the hand-written `tools/ladybird/crypto_shim/` are not
compiled, `crypto_shim/` is not on the include path, `akhello`
contains no EVP symbols (`build-hello.sh` asserts this), and
the guest proof prints that hashes are unavailable (asserted
in xtask). The shim — `openssl/evp.h` plus 708 lines of
unaudited digest/HMAC code behind production EVP names — is
reachable only via the explicit experiment flag
`R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=ON`, for FIPS/RFC 4231
known-answer vectors only; including it without the flag is a
compile-time `#error`. It is not production crypto, must not
be used for TLS or real secrets, and is deleted wholesale when
real OpenSSL lands on Plan 9 files. Not vendored:
`OpenSSLRandom.cpp` (needs the secure random device, #174) and
the `LibCrypto/Rust` crate (RSA, EC, Ed25519/X25519, ML-KEM/
ML-DSA, hybrid KEM, DER/X509, ciphers — all over OpenSSL FFI).
Exact gaps: `GAPS.md`, #186/#198 update.

## LibHTTP core closure + /net client (#193, gated pending #204)

7 files under `LibHTTP/`, byte-identical to the pinned commit
(verified by git blob hash against the pin): `Method.h/.cpp`,
`HTTP.h/.cpp`, `Status.h`, `Forward.h`, and upstream
`CMakeLists.txt` for provenance. Same BSD-2-Clause licence as
above; every file keeps its copyright header. This is the LibHTTP
closure whose dependencies are AK-only: method validation/
normalization (Fetch spec), token and quoted-string handling, and
status-code validity/reason phrases.

The rest of LibHTTP at this pin is not vendored: `Header`,
`HeaderList`, `HttpRequest`, `Cookie`, `Proxy`, `Authentication`,
`HSTS`, `StructuredFields`, `Cache` and `Port` link the
`libhttp_rust` crate (`Rust/`, std Rust over `AK/Rust`, cbindgen
`RustFFI.h`) and/or LibURL, LibIPC codecs, LibUnicode and
LibRegex — see `GAPS.md`. `HTTP.cpp`'s one Rust call,
`FFI::http_is_token`, is implemented by the labelled
`tools/ladybird/http_shim/` (its `LibHTTP/RustFFI.h` stands in for
the cbindgen header; same symbol, so the real crate is a link
change later). Dot's #204 proves the real pinned crate; until it
merges and links here the shim is experiment-only
(`R9_EXPERIMENTAL_HTTP_SHIM`, off by default, no `http_is_token`
in default akhello) and LibHTTP is unavailable by default.

LibHTTP has no client fetch at this pin — that is LibRequests,
over LibCore sockets and TLS. Per epic #88's design (networking
is Plan 9 `/net` files, DNS is the ndb/dns file server), the r9
client lives in `http_shim/http_client.h`: resolve through
`/net/dns`, dial through `/net/tcp/clone` + `ctl` + `data`, no
sockets, request serialized with upstream `normalize_method`,
response status checked with upstream `is_valid_status_code`.
Under the experiment flag the `akhello` guest proof fetches the
in-guest fixture (`http://fixture.r9.test/` and `/chunked`, plus
a 404) through those files and runs strict-framing regressions;
the default guest proof prints LibHTTP unavailable, asserted in
xtask. Plain HTTP only; exact limits in `GAPS.md`, #193 update.
