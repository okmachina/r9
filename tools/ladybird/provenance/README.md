# Ladybird provenance: okmachina/ladybird submodule (#166, #329)

Real upstream code, not hand-written AK-shaped scaffolding. This is
the first slice of epic #88 / #131 that compiles and runs actual
Ladybird sources on r9.

## Pin

- Fork: https://github.com/okmachina/ladybird (branch `r9`),
  consumed as the git submodule `tools/ladybird/ladybird`; the
  gitlink is the pin. Check out with
  `git submodule update --init tools/ladybird/ladybird`.
- Upstream: https://github.com/LadybirdBrowser/ladybird
- Commit: `0c23a87c218d70221dbcd3380a990470c8609e74`
- Commit date: 2026-12-28T23:55:04+01:00
  ("LibWeb: Interpolate 2D transform matrices in 2D")
- Originally vendored in-tree 2026-12-29 by Muse (ok machina),
  issue #166; moved to the submodule 2026-12-30, issue #329
  (Sevki direction). Audit at migration: all 244 in-tree Ladybird
  files byte-identical to the pin (git blob SHAs), so no r9 patches
  were needed on the fork. r9-specific Ladybird patches, when they
  come, land as commits on the fork's `r9` branch and the gitlink
  bump is the reviewed change. Glue, shims, generated headers and
  probes stay in r9; third-party friends not yet forked (simdutf,
  zmij, fast_float, harfbuzz licences) live in
  `tools/ladybird/third-party/` until their own forks (#311).

## Build-time source verification (#334)

All native C++/Rust source consumers share
`tools/ladybird/ak-rust/source_pin.py`. The committed superproject
gitlink is authoritative: the index must agree, the submodule must
be a real checkout at that exact commit, and tracked, untracked or
ignored source changes are rejected. Replacement objects are disabled for all reads and archive creation.
Every committed blob is hashed against its Git object ID rather than
trusting index stat metadata.
Native Rust scratch sources are extracted from a Git-object archive,
checked again before overlays, and the selected source checks remain
mandatory on cached builds. Update the fork and commit its reviewed
gitlink before building a different pin; do not edit the consumed
checkout in place. The isolated positive and negative fixture runs
in CI without any network requirement.

## Licence

BSD-2-Clause. `LICENSE` in the submodule root is upstream's licence
file; every source file keeps its own copyright header
(`AK/Checked.h` additionally carries its Apple BSD header).
Redistribution conditions are in that `LICENSE`.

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

## LibGC cell/pointer header closure (#209)

11 files under `LibGC/`, byte-identical to the pinned commit
(verified by `cmp` against the checksum-verified pinned tarball,
same SHA-256 as `../ak-rust/build.sh`): `Forward.h`,
`HoldsNoCellEdges.h`, `Internals.h`, `HeapRegion.h`,
`CompressedPointer.h`, `Ptr.h`, `Member.h`, `NanBoxedValue.h`,
`Cell.h`, `CAPI.h` and `CMakeLists.txt` (provenance: it shows
upstream's `generate_export_header(LibGC EXPORT_MACRO_NAME GC_API
EXPORT_FILE_NAME "Export.h")` and the LibCore/LibThreading/
`libgc_rust` link surface). BSD-2-Clause, same `LICENSE` as AK;
every file keeps its copyright header. This is the closure the
LibJS probe hit first (`LibGC/Export.h` missing, #197).

r9-side surface, hand-written and labelled in `../libgc_shim/`:
`LibGC/Export.h` (CMake generated-header stand-in, `GC_API`
empty for a static LibGC, mirroring `libcore_shim/` in #191) and
`libgc_shim.cpp` (the pre-region state upstream itself defines
in `BlockAllocator.cpp`: `js_heap_region_base = 0`,
`HeapRegionBaseCopyRegistration` list, single-threaded;
`gc_card_table` null, so Member assignment (the write barrier)
is unsupported and must never be called — it is undefined
behaviour until the actual card table exists (#210), not a
guaranteed trap; the shim is isolated to the akhello guest
fixture with no production collector linkage;
`gc_cell_identity_hash` aborts, reachable only for a moved cell
and no collector exists). `akhello` guest proof covers a derived
`GC::Cell` through upstream `Ptr`/`Ref`/null `Member` and
compressed-pointer/`NanBoxedValue` encoding arithmetic at a
synthetic in-region offset (a real Member round-trip truncates
pre-region; see GAPS.md), asserted in aarch64 smoke with the
pre-region state (base 0, null card table) asserted explicitly. No heap region,
allocation or collection yet — see `GAPS.md`.

## First LibWeb TU + generated Export.h (#222)

Two more files, byte-identical to the pinned commit (verified by
`cmp` against the pin), BSD-2-Clause with their upstream copyright
headers intact:

    LibWeb/DOM/MutationType.cpp
    LibWeb/DOM/MutationType.h

These are upstream `Libraries/LibWeb/DOM/MutationType.{cpp,h}` —
the smallest LibWeb translation unit, defining the three
mutation-type fly strings. It includes `<LibWeb/Export.h>`, which
does not exist in the upstream tree: it is a CMake
`GenerateExportHeader` product. The akhello build now runs that
same recorded generation step (`EXPORT_MACRO_NAME WEB_API`, as
upstream `ladybird_generate_export_header` does) into the build
tree; the generated header is never checked in or hand-edited.
`akhello` asserts the three names and the interned identity of
`characterData` in the aarch64 guest smoke. No DOM runs — see
GAPS.md (#222) for why `libweb_css_syntax` is blocked on
`libwebcommon_rust` → `libipc_rust`/`libc` and what remains
ungenerated.

## First LibWebCommon TU + generated Export.h (#228)

Two more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`), BSD-2-Clause with their upstream copyright headers
intact:

    LibWebCommon/CSS/PreferredColorScheme.cpp
    LibWebCommon/CSS/PreferredColorScheme.h

These are upstream
`Libraries/LibWebCommon/CSS/PreferredColorScheme.{cpp,h}` â the
smallest LibWebCommon translation unit whose closure is already
native (AK `Utf16View`/`Utf16FlyString` only). It includes
`<LibWebCommon/Export.h>`, which does not exist in the upstream
tree: upstream `ladybird_lib(LibWebCommon webcommon
EXPLICIT_SYMBOL_EXPORT)` generates it via
`ladybird_generate_export_header` (CMake `GenerateExportHeader`,
`EXPORT_MACRO_NAME WEBCOMMON_API`). The akhello build now runs
that same recorded generation step into the build tree; the
generated header is never checked in or hand-edited. `akhello`
asserts the light/dark/auto name mapping (ASCII
case-insensitive, unknown/empty -> Auto) and fly-string
round-trip in the aarch64 guest smoke. No CSSOM or preference
plumbing runs â see GAPS.md (#228).

## LibWebCommon PixelUnits + SystemColor (#266)

Five more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`; git blob SHAs
verified against the pin), BSD-2-Clause with their upstream
copyright headers intact:

    LibWebCommon/PixelUnits.h    (fc9423ff088bcf92cdc534e77feffddb766542f6)
    LibWebCommon/PixelUnits.cpp  (81e829f829931248720d9375eb4b6ab397008bf3)
    LibWebCommon/PixelUnits.ipc  (99f9711707f80c969e4ec4b1f0feeadee75993cb)
    LibWebCommon/CSS/SystemColor.h   (7c150f5dae769e6cd83297006af752d2e9c8b2fc)
    LibWebCommon/CSS/SystemColor.cpp (06b87b3455a506f92920110e1345ec7089f545de)

These are upstream `Libraries/LibWebCommon/PixelUnits.{h,cpp,ipc}`
and `Libraries/LibWebCommon/CSS/SystemColor.{h,cpp}` — the
CSSPixels (1/64 fixed-point) / DevicePixels types every layout
and painting file is written against, plus the CSS system
colours (canvas/canvas_text/inactive_highlight/selection) over
vendored LibGfx Color and PreferredColorScheme (#228).
`PixelUnits.h` includes `<LibWebCommon/PixelUnitsCodecs.h>`,
which does not exist in the upstream tree: upstream
`compile_ipc(PixelUnits.ipc PixelUnitsCodecs.h)` generates it
with `Meta/Generators/generate_ipc_definitions.py`. The akhello
build runs that same recorded generation step (pinned generator,
`--library LibWebCommon --export-macro=WEBCOMMON_API`, as
upstream's `LADYBIRD_EXPORT_MACRO` target property supplies)
into the build tree; the generated header is never checked in
or hand-edited. `akhello` asserts CSSPixels rounding/saturation/
fraction arithmetic, CSSPixelRect rounding, DevicePixels
geometry, AK::Format, and the SystemColor light/dark values and
selection blend in the aarch64 guest smoke. `PixelUnits.cpp`
and the generated DevicePixel* codec implementations are
vendored/generated but not linked in akhello — see GAPS.md
(#266). No layout, style computation, painting or rendering
runs.

## LibThreading closure (#214)

Byte-identical at the same pin (verified by `cmp` against
`0c23a87c218d70221dbcd3380a990470c8609e74`), BSD-2-Clause as above:

- `LibThreading/{Forward,Thread,ThreadPool}.h`, `Thread.cpp`,
  `ThreadPOSIX.cpp`, `ThreadPool.cpp`, `CMakeLists.txt` (provenance:
  links LibCore). At this pin LibThreading is Thread + ThreadPool
  only; Mutex/ConditionVariable live in AK.
- The exact LibCore surface `Thread.h`/`ThreadPOSIX.cpp` name:
  `LibCore/{Forward,EventReceiver}.h` (header-only here; no
  EventLoop yet, #191/#184) and `LibCore/Platform/ThreadQoS.{h,cpp}`.
- AK closure they pull: `AK/{Mutex,ConditionVariable,Queue,
  DistinctNumeric,IntrusiveList,IntrusiveDetails,OwnPtr,
  NonnullOwnPtr,RefCounted,Weakable,MutexProtected}.h` plus
  `AK/MutexPOSIX.cpp` and `AK/ConditionVariablePOSIX.cpp`.

Linked into `akhello`: upstream `Thread.cpp`, `ThreadPOSIX.cpp`,
`ThreadQoS.cpp`, `AK/MutexPOSIX.cpp`, `AK/ConditionVariablePOSIX.cpp`.
`ThreadPool.cpp` is **not linked** yet: its worker proof is a
follow-up now that real threads exist (#309).

r9-side surface, hand-written and labelled
(`cabi/include/pthread.h` + `user/cabi/src/pthread.rs` in the
native archive, #309): real pthread create/join/detach/exit on
RFMEM with preallocated pool stacks/TCBs (8 threads, 128 KiB;
larger attr stacks heap-allocated before sharing), mutex/cond
contention and monotonic timedwait on the kernel
wordwait/wordwake pair (a default CLOCK_REALTIME cond's timedwait
returns ENOSYS, mutex held, since r9 cannot read that clock yet),
pthread keys, `pthread_once`, thread-safe `__cxa_guard_*`,
per-thread errno, `LibCore/Export.h` standing in for CMake
`generate_export_header` output, and `core_set_current_thread_qos`
returning ENOSYS (no QoS classes on r9). Guest proof in `akhello`
covers Mutex/RecursiveMutex/MutexLocker/MutexProtected,
ConditionVariable signal/broadcast/`wait_for` timeout, Queue,
Thread construct/name/state/formatter + `try_start` really
starting and joining (8 MiB stack), and two raw pthreads (mutex
counter, cond ping-pong, distinct TLS/errno, raced guard static,
detached thread) — asserted in aarch64 smoke. Limits in `GAPS.md`.

## LibGfx groundwork (#233)

23 more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`; git blob SHA of each
vendored file verified against the pin), BSD-2-Clause with their
upstream copyright headers intact:

    AK/Math.h                 (blob f612b24ad8b94d730b8ad8a5958baf0aebb7e2aa)
    AK/FloatingPoint.h        (blob 09ebe95754b5f3f4dc40d0cf1861f623f3ccc026)
    AK/MathFunctions.h        (blob bb728ca6f7a23c11d80bb1f8dbf32122e016c8da)
    AK/Once.h                 (blob 0c035950bda4349ad4f05b603f1fdc43d8d51173)
    LibIPC/Forward.h          (blob 4acad2576dbb7f6dc5f58e6cfd1968b236dae29e)
    LibGfx/Forward.h          (blob de8ec74f0e3a459c81a947df3860b47d17653033)
    LibGfx/Color.h            (blob 961854fbbc9780d5e5e9e1ac7fbafbeb7158e95d)
    LibGfx/RasterizerData.h   (blob 38d9e7a2838ba64691bcf80fbbdb65ef4c1438f3)
    LibGfx/RasterizerData.cpp (blob 7c636fa8ca0b111a0d57fadb8074680ef0f44c30)
    LibGfx/AffineTransform.h  (blob aa949abfb4710e0a6039056a566e713525c6c37c)
    LibGfx/Matrix4x4.h        (blob 35c5fb9cdcaeee6c1fcd6dcc53eb7f8cd9e564ab)
    LibGfx/Vector3.h          (blob 5529f5ec8f264f73ba8627cfc29f3ff2f67ee19e)
    LibGfx/FourCC.h           (blob 23aa0097736ca2c8b12ec4ce6694b0077c92a401)
    LibGfx/PixelRange.h       (blob 9a4b409a8077c9afc6b950e22258f7a6eacea646)
    LibGfx/ScalingMode.h      (blob d315ba9e978dcb320ef1d611ae4d747c545a9fe0)
    LibGfx/WindingRule.h      (blob ebf398190af12c1251badb943da2353a4f00439f)
    LibGfx/StrokeStyle.h      (blob 7778ab880ada80befc616e75ca5cd1c651cbc1df)
    LibGfx/GradientInterpolation.h
                              (blob bd084819ab9b067ce9c00c86f18410c141c208fc)
    LibGfx/InterpolationColorSpace.h
                              (blob 8e7c00bcd188d15d194e0aadccac62d69ce4cf22)
    LibGfx/CompositingAndBlendingOperator.h
                              (blob 667b2d085e067461f05eeba51fb34402ff7dd4f5)
    LibGfx/ColorFilterType.h  (blob ae5e2914ee637f077422439276c8c64dc7304077)
    LibGfx/ExportFormat.h     (blob 6a8c6a3e337b47b26ba981a5606003e56c72ebe3)
    LibGfx/CMakeLists.txt     (blob 9fabe52c24928ea2ba4fd90b40e49e5faac63a66)

`LibIPC/Forward.h` is declarations only (Encoder/Decoder/Message
forward declarations and the encode/decode templates) — no LibIPC
implementation; that is Dot's #216. `LibGfx/CMakeLists.txt` is
vendored for provenance: it shows the `compile_ipc(Point/Rect/
Size.ipc …)` generation and the LibIPC/HarfBuzz/`libgfx_rust`
link surface this slice does not provide.

`RasterizerData.cpp` is linked into `akhello` — the first LibGfx
translation unit in the guest. `akhello` asserts, in the aarch64
smoke: Color value/channels, named colours, from_rgba/from_bgra,
blend (including transparent short-circuits), interpolate,
mixed_with (premultiplied differing-alpha path), with_alpha
(unpremultiplied and premultiplied), lightened, and
distance_squared_to; AffineTransform and FloatMatrix4x4 identity;
FloatVector3; FourCC round-trip/ordering; the small enum headers;
and RasterizerData ensure-into-slot (made once, same object),
destroy through the real TU's
`ladybird_gfx_rasterizer_data_destroy`, and
`RasterizerDataSlot<T>` via `AK::call_once` with destruction at
scope exit (derived-destructor counts asserted). No Bitmap,
Font, image decoding or rendering runs — see GAPS.md (#233).

## LibGfx Bitmap closure (#239)

11 more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`; verified by `cmp`
against the pin, git blob SHAs below), BSD-2-Clause with their
upstream copyright headers intact:

    LibGfx/Bitmap.h            (blob 5899332e28fd6aacf843fe7aa08e80f152e5ab53)
    LibGfx/Bitmap.cpp          (blob 06d2d5ec2df54fb68526acaa7ea8f49d24da4c20)
    LibGfx/Point.h             (blob c57ae0819e74e49324065377dfcbfcc5c4c9a547)
    LibGfx/Point.cpp           (blob 71352ece1fd151420c16ce97b9cff106d845dca8)
    LibGfx/Rect.h              (blob d47ff9d00a6b66b687b2f8dae62b1addd1af9d7d)
    LibGfx/Rect.cpp            (blob 1a767731c2920af6f02c98e5cccec13a85562cac)
    LibGfx/Size.h              (blob 0843ab3933f098ea0970906f576aa834ed92af85)
    LibGfx/Size.cpp            (blob d7e7313a897c4be7fed8ec14edcd01e014a97df0)
    LibGfx/ShareableBitmap.h   (blob e71a5f381dace95de2882b5478c2186b991a7ac9)
    LibCore/AnonymousBuffer.h  (blob 4b9febf7bf37bb36718a376e2d941538eee3957d)
    LibCore/AnonymousBuffer.cpp (blob cefd12410bab9b2b15e70438f681543fee5d8a92)

`Bitmap.cpp`, `Point.cpp`, `Rect.cpp`, `Size.cpp` and
`AnonymousBuffer.cpp` are linked into `akhello`. The guest proof
creates a BGRA8888 bitmap, fills it via `set_pixel` and a raw
scanline write, reads back via `get_pixel`, clones and crops it
(the blit-shaped upstream ops; Bitmap has no fill/blit API — that
is Painter), checks `diff`, `create_with_raw_data` (RGBA order),
size-overflow guards, and Point/Rect/Size arithmetic and
`to_byte_string`.

The old #239 labelled absence headers have been removed by #235;
the CMake build now emits real Point/Rect/Size codec declarations
and the native stdipc fixture links the implementation.
`ShareableBitmap.cpp` is not vendored (it
needs LibIPC Encoder/Decoder/File), so
`Bitmap::to_shareable_bitmap` is not linkable; and
`Core::System::anon_create`/`mmap`/`munmap` are ENOSYS shims in
`libcore_shim`, so `Bitmap::create_shareable` fails closed
(asserted in the guest) instead of heap-faking shared memory.
`pread`/`pwrite` are ENOSYS shims (r9's native syspread moves
the channel offset, so it is not POSIX positional I/O and is not
dressed as such), so AnonymousBuffer snapshot fails closed. See
GAPS.md (#239).


## LibGfx Color and generated geometry codecs (#235)

Verbatim upstream sources from pin `0c23a87c218d70221dbcd3380a990470c8609e74`,
with their original license/copyright notices:

    LibGfx/Color.cpp            (blob 21c6bc65d3c88bd2884dd2c87d1dd24dc965e54b)
    LibGfx/Point.ipc            (blob 903de78232f86dc48169af913e1eb970db3e2acc)
    LibGfx/Rect.ipc             (blob fd68abb1f32ce5cff9077c38fdeafc214cd10dd4)
    LibGfx/Size.ipc             (blob 95f040d97676da45fd64d5d782553c019b1e1805)
    Meta/Generators/generate_ipc_definitions.py
                                (blob 07c0dfc9533bd350c0aaadee9c0be49c620ac3ff)
    Meta/Utils/lexer.py          (blob 15725458c15887c9aeeb297bbdebbe8b22a2fdfd)
    Meta/Utils/utils.py          (blob 7ee567d3f016a95d5f447fa5dfe80d9cc808e9dc)

CMake runs the real generator as upstream compile_ipc does in
Meta/CMake/code_generators.cmake, with `--library LibGfx
--export-macro=` and paired header/implementation outputs.
Upstream `ladybird_lib(LibGfx gfx)` has no EXPLICIT_SYMBOL_EXPORT
at this pin, so the export macro is intentionally empty, not
a fabricated GFX_API. Generated files are build artifacts, not
committed or hand-edited. All six generated files were also
compared byte-for-byte against an independent invocation of the
same generator from the full pinned archive.

The stdipc build verifies these inputs byte-for-byte against the
checksum-verified upstream archive and compiles the generated native
C++ codec TUs and Color.cpp with the actual Encoder/Decoder. It
tests CSS/name/hex, serialization/formatter and luminance/contrast,
plus real int/float Point/Rect/Size and Color wire round-trips,
independent known bytes and truncated decoding. Ordinary akhello
consumes generated declarations; the codecs and Color.cpp are
linked in stdipc only. No extra IPC transport, shared bitmap,
Painter, rendering, or substitute upstream algorithms.

## LibHTTP core + Header/HeaderList over genuine libhttp_rust (#193, #250)

Verbatim upstream sources from pin `0c23a87c218d70221dbcd3380a990470c8609e74`
(checksum-verified tarball, `cmp`-verified, BSD-2-Clause, original
copyright headers intact):

    LibHTTP/Forward.h           (blob 00b4b7d7e978f60e016d19112eadf098bc2da9ed)
    LibHTTP/HTTP.h              (blob c413df041b44a4ab1943f0cc2a92f670c2814000)
    LibHTTP/HTTP.cpp            (blob a99dcdad01400ee1f33255450a847f9229df1ae5)
    LibHTTP/Method.h            (blob 7f70f0a539bfe39119f06c6e730e02944418e2cc)
    LibHTTP/Method.cpp          (blob 5a3ad932f8138a93a90da10fc8c10c13d8ebb4f6)
    LibHTTP/Status.h            (blob a4a6696b4b9e0049b0f65949b5d783d9e8e2e704)
    LibHTTP/StructuredFields.h  (blob ec73a9efd194c6f37dbe166a04ca252ceae389a2)
    LibHTTP/StructuredFields.cpp (blob bd556d8a34b21122eb7dc841cdc435ee76ca2a10)
    LibHTTP/Header.h            (blob d5e9e7fff1f2864c2265a7a01e21a4ad26e264e6)
    LibHTTP/Header.cpp          (blob d4061ef5c1dc8ce63059a6332d99d3ffc1743601)
    LibHTTP/HeaderList.h        (blob 650a431cf072536e8a4582d9095529bccab98245)
    LibHTTP/HeaderList.cpp      (blob 1a227971aa812ea7b3ce9ff5d9599448dda48603)
    LibHTTP/RustInterop.h       (blob 730f65c843ea25a765c36cc98316a12adbf3222d)
    LibHTTP/CMakeLists.txt      (blob 92ed58e907b20f7368318d242e6f4083fa56d6eb, provenance)
    AK/Base64.h                 (blob bbe6aebc467c6f6f406c97db740d70f7e04ff46e)
    AK/Base64.cpp               (blob ff74076202dc646ea17298961339cfd7ae1d8b48)
    LibHTTP/Cookie/Cookie.h     (blob b9f9fc9cd81412fd1370fdd98e6f29f6a2802ad5, header only)
    LibHTTP/Cookie/Cookie.ipc   (blob 113e06014154fdc423bd99b0864abcb2ea6c0e21, generator input)
    LibCore/SharedVersion.h     (blob 03ea0ae9248416432764431b6f8241b5f22a7fd9, header only)
    LibURL/Forward.h            (blob 7ae880f3bab531b204e3cc7c5d1dc20243f25772, header only)

The genuine cbindgen `LibHTTP/RustFFI.h` includes
`LibHTTP/Cookie/Cookie.h`, which includes the generated
`CookieCodecs.h`; CMake runs the pinned compile_ipc generator on
the vendored `Cookie.ipc` (empty export macro, as upstream) into
`generated/LibHTTP/Cookie/`. No Cookie TU or codec implementation
is linked.

`HTTP::is_token` and every Header/HeaderList rule delegate to
`FFI::http_*` from the genuine `libhttp_rust` crate (#204, `cpp`
feature, no allocator/disk-cache/link-header): `LibHTTP/RustFFI.h`
is the real cbindgen header from the exact mixed-archive Cargo
build, never hand-written, and there is no `http_*` stand-in
anywhere. `Header::isomorphic_encode` calls the pinned LibTextCodec
C++ wrappers (#257) over genuine `libtextcodec_rust`. Header.cpp's
IPC encode/decode specializations link the genuine LibIPC
Encoder/Decoder data wire compiled from the checksum-verified
pinned archive exactly as in the stdipc guest (`build-ipc.py`,
#216): codec compatibility only, no transport, connection or
descriptor passing — r9 IPC is 9P. The `stdhttp` guest
(`ak-rust/http-probe.cpp`, labelled r9 fixture; `ak-rust/build-http.py`)
links these TUs against that archive and asserts, in the aarch64
std-smoke: token validation, quoted-string collection, method
normalization/forbidden/CORS rules, status reason phrases,
StructuredFields parsing including malformed input, header
name/value validation and normalization, decode-and-split,
forbidden request/response headers, single-range parsing,
HeaderList append/get/set/combine/delete/sort_and_combine (each
Set-Cookie kept separate), extract_header_list_values,
extract_length (duplicate same-value accepted, differing values
fail, malformed lengths null upstream), extract_content_range_values,
isomorphic_encode identity, and an IPC Header encode/decode
round-trip with truncated input rejected. The build filecmp-verifies
every vendored LibHTTP/LibTextCodec file against the verified
archive, requires each `http_*` provider symbol defined exactly
once, and forbids LibIPC Transport/Connection and
EVP/OpenSSL/SQLite symbols: the `cpp` feature's `libcrypto_rust`
declarations stay uncalled and gc-sections-dropped.

Not vendored: `HttpRequest`/`Cookie`/`Proxy`/`Authentication`/`HSTS`/
`ContentDisposition`/`NetworkIsolationKey`/`Port`/cache, and any
client fetch: LibHTTP at this pin has no client (that is
LibRequests over sockets/TLS upstream); r9 transport over Plan 9
`/net` files is #251, which must reject malformed Content-Length
as a framing error even though extract_length returns null for it.
No TLS (real OpenSSL, #186/#198). See GAPS.md.

## LibGfx actual PNGWriter C++ boundary (#240)

Verbatim inputs from Ladybird `0c23a87c218d70221dbcd3380a990470c8609e74`:

    LibGfx/ImageFormats/PNGWriter.cpp                    (blob 3afec7e03f5f32e2fc24427e780c058dfd374911)
    LibGfx/ImageFormats/PNGWriter.h                      (blob 1576f57d3d9ccdc74ec2d31c8f2f71b432a0b944)
    LibMediaCodecs/Color/CodingIndependentCodePoints.cpp (blob 7caff5db1424cb8b7dbc55b4d441639091eb6942; provenance only)
    LibMediaCodecs/Color/CodingIndependentCodePoints.h   (blob 9fd175c615167f17c81c28903412506504b6675c)

The build verifies all four files against the verified archive. It
runs CMake GenerateExportHeader for the MediaCodecs export declaration
as in upstream; the color metadata IPC TU is not linked. The mixed
native std fixture uses the genuine generated `LibGfx/RustFFI.h` from
the PNG-only upstream crate overlay; original cbindgen config and PNG
encoder are unmodified, checked against the pinned archive. The
existing Bitmap, geometry, AnonymousBuffer declarations/destructor and
AK closure are used without altering the pinned implementation.
No shared bitmap, no transport and no Skia compositor yet.

## LibTextCodec C++ wrappers over genuine libtextcodec_rust (#176)

Verbatim upstream sources from pin `0c23a87c218d70221dbcd3380a990470c8609e74`
(checksum-verified tarball, `cmp`-verified, BSD-2-Clause, original
copyright headers intact):

    LibTextCodec/Forward.h      (blob 68841c04b9e43478d47d5c15f2c11191cc57b46e)
    LibTextCodec/Decoder.h      (blob 1b3fb6dd7825ad2b150bfe2ffa7666a5bbe00698)
    LibTextCodec/Decoder.cpp    (blob bef410636e463a52cf0705aa580ae6720b8cb724)
    LibTextCodec/Encoder.h      (blob d8c32b344c56a58bd8f0e73a97d9bc69cc267e71)
    LibTextCodec/Encoder.cpp    (blob 28788bc4914e8f08c0ef9a32fe9637c4e7173619)
    LibTextCodec/CMakeLists.txt (blob 865a16f8c642d083d2135310dc81067bc69c321d, provenance)

That is the whole C++ side of LibTextCodec at this pin: upstream
`CMakeLists.txt` lists exactly `Decoder.cpp`/`Encoder.cpp`, links
`libtextcodec_rust` privately, and declares
`ladybird_lib(LibTextCodec textcodec EXPLICIT_SYMBOL_EXPORT)`.
`LibTextCodec/Export.h` therefore does not exist in the upstream
tree: the akhello CMake build runs the same recorded
GenerateExportHeader step (`EXPORT_MACRO_NAME TEXTCODEC_API`) into
the build tree; the generated header is never checked in or
hand-edited. The Rust crate sources are not vendored here: they are
built from the checksum-verified pinned archive by
`ak-rust/build.sh` (#194), which also extracts the genuine cbindgen
`RustFFI.h` the wrappers include.

The `stdtextcodec` guest (`ak-rust/textcodec-cpp-probe.cpp`,
labelled r9 fixture; `ak-rust/build-textcodec.py` mirroring
`build-http.py`) links these TUs against that mixed native-std
archive and asserts, in the aarch64 std-smoke: standardized labels
(incl. Utf16View labels, unknown rejected), UTF-8 multibyte
decode to UTF-8/UTF-16, invalid sequences to U+FFFD and fatal-mode
errors, Shift_JIS decode/encode with unmappable-code-point
reporting, WHATWG BOM-sniffing `decode_to_utf8`/`decode_to_utf16`,
output-encoding rules (UTF-16/replacement encode as UTF-8),
`on_bytes` error propagation, and isomorphic encode/decode
identity including bytes/code points >= 0x80 — the
`isomorphic_encode` LibHTTP Header needs (#250). The build
requires each `textcodec_rust_*` provider symbol defined exactly
once and the genuine `TextCodec::` wrapper symbols present; no
handwritten codec or FFI stand-in exists anywhere.

Not claimed: the wrappers run only in this aarch64 mixed-std
guest (not akhello, whose lane has no Rust std/`RustFFI.h`, and
not other architectures); upstream's `allocator` feature for
`libtextcodec_rust` is still not enabled (#194 boundary). Header/
HeaderList now link over these wrappers in stdhttp (#250). See GAPS.md.

## LibWeb CSS Units generation (#270)

Three more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, verified by `cmp`
against the pin; blob hashes `2003f7ca` Units.json, `80b9d6a1`
generator, `f3d07e87` css_dimensions.py), BSD-2-Clause with their
upstream copyright headers intact:

    LibWeb/CSS/Units.json
    Meta/Generators/generate_libweb_css_units.py
    Meta/Utils/css_dimensions.py

(`Meta/Utils/utils.py`, the generator's other helper, was already
vendored byte-identical by #235.) These are the recorded generation
inputs for `LibWeb/CSS/Units.h`/`Units.cpp`, which do not exist in
the upstream tree: upstream `generate_css_implementation()`
(`Meta/CMake/libweb_generators.cmake`) runs
`invoke_py_generator("Units.cpp", "generate_libweb_css_units.py",
CSS/Units.json, "CSS/Units.h", "CSS/Units.cpp", arguments -j
CSS/Units.json)`. The akhello build now runs that same step into
`generated/LibWeb/CSS/`; the generated header/TU are never checked
in or hand-edited. The generated TU links into akhello (closure:
AK `Utf16FlyString` + generated `LibWeb/Export.h`, both already
native) and the guest proof asserts `LengthUnit` names,
`ratio_between_units` absolute conversions and the
absolute/font/container/viewport classification switches, in the
aarch64 smoke. No `Length` TU, CSS parser, CSSOM, style
computation or layout runs — see GAPS.md (#270).

## LibWeb CSS Keyword generation (#276)

Two more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, blob hashes verified
against the pin: `bd863a72` Keywords.json, `b31c03a0` generator),
BSD-2-Clause with their upstream copyright headers intact:

    LibWeb/CSS/Keywords.json
    Meta/Generators/generate_libweb_css_keyword.py

(`Meta/Utils/utils.py`, the generator's only helper, was already
vendored byte-identical by #235, blob `7ee567d3`.) These are the
recorded generation inputs for `LibWeb/CSS/Keyword.h`/`Keyword.cpp`,
which do not exist in the upstream tree: upstream
`generate_css_implementation()` (`Meta/CMake/libweb_generators.cmake`)
runs `invoke_py_generator("Keyword.cpp",
"generate_libweb_css_keyword.py", CSS/Keywords.json, "CSS/Keyword.h",
"CSS/Keyword.cpp", arguments -j CSS/Keywords.json, dependencies
Meta/Utils/utils.py)`. The akhello build now runs that same step
into `generated/LibWeb/CSS/`; the generated header/TU are never
checked in or hand-edited. The generated TU links into akhello
(closure: AK `Traits`/`StringView`/`Utf16FlyString`/`Utf16View`/
`Assertions`/`CharacterTypes` + generated `LibWeb/Export.h`, all
already native) and the guest proof asserts `keyword_from_string`
(StringView + Utf16View, ASCII case-insensitive, unknown/empty
rejected), `string_from_keyword`, `utf16_fly_string_from_keyword`
and the `is_css_wide_keyword` overloads over the 780-keyword table,
in the aarch64 smoke. No CSS parser, CSSOM, style computation or
layout runs — see GAPS.md (#276).

## LibWeb CSS PseudoElement generation (#281)

Two more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, blob hashes verified
against the pin: `332e9d35` PseudoElements.json, `79e7e0de`
generator), BSD-2-Clause with their upstream copyright headers
intact:

    LibWeb/CSS/PseudoElements.json
    Meta/Generators/generate_libweb_css_pseudo_element.py

(`Meta/Utils/utils.py`, the generator's only helper, was already
vendored byte-identical by #235, blob `7ee567d3`.) These are the
recorded generation inputs for the pseudo-element tables, which do
not exist in the upstream tree: upstream runs the generator twice —
LibWebCommon's CMakeLists.txt runs
`invoke_py_header_generator("PseudoElement.h",
"generate_libweb_css_pseudo_element.py", LibWeb/CSS/PseudoElements.json,
"CSS/PseudoElement.h", arguments --enum-only -j
LibWeb/CSS/PseudoElements.json, dependencies Meta/Utils/utils.py)`
for the LibWebCommon enum header, and `generate_css_implementation()`
(`Meta/CMake/libweb_generators.cmake`) runs
`invoke_py_generator("PseudoElement.cpp",
"generate_libweb_css_pseudo_element.py", CSS/PseudoElements.json,
"CSS/PseudoElement.h", "CSS/PseudoElement.cpp", arguments -j
CSS/PseudoElements.json)`. The akhello build now runs both steps
into `generated/LibWebCommon/CSS/` and `generated/LibWeb/CSS/`; the
generated headers/TU are never checked in or hand-edited. The
generated TU links into akhello (closure: AK `Types`/`StringView` +
generated `LibWeb/Export.h`, all already native) and the guest proof
asserts the 27 known pseudo-elements (35 JSON entries minus 8
aliases), `pseudo_element_name` across the synthetic/
element-reference/functional categories, the category range helpers
and `is_highlight_pseudo_element`, in the aarch64 smoke. No CSS
parser, CSSOM, style computation or layout runs — see GAPS.md
(#281).

## LibWeb CSS TransformFunctions generation (#288)

Two more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, verified by `cmp`
against the checksum-verified pin tarball; blob hashes `48595d62`
TransformFunctions.json, `f528626d` generator), BSD-2-Clause with
their upstream copyright headers intact:

    LibWeb/CSS/TransformFunctions.json
    Meta/Generators/generate_libweb_css_transform_functions.py

The generator is self-contained (no `Meta/Utils` helper). These are
the recorded generation inputs for `LibWeb/CSS/TransformFunctions.h`,
which does not exist in the upstream tree: upstream
`generate_css_implementation()` (`Meta/CMake/libweb_generators.cmake`)
runs `invoke_py_header_generator("TransformFunctions.h",
"generate_libweb_css_transform_functions.py",
CSS/TransformFunctions.json, "CSS/TransformFunctions.h", arguments -j
CSS/TransformFunctions.json)`. The akhello build now runs that same
step into `generated/LibWeb/CSS/`; the generated header is never
checked in or hand-edited. It is header-only upstream — the 21-entry
`TransformFunction` enum, no includes, no TU — and the guest proof
asserts every enumerator at its ordinal in JSON order (including the
camelCase title-casing `Matrix3d`/`TranslateX`/`Rotate3d`), in the
aarch64 smoke. The JSON parameter metadata is not generated into C++
upstream. No CSS parser, CSSOM, style computation, layout or
transform application runs — see GAPS.md (#288).

## LibWeb CSS PseudoClass generation (#290)

Two more files, byte-identical to the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, verified by `cmp`
against the checksum-verified pin tarball; blob hashes `c67b379f`
PseudoClasses.json, `399569aa` generator), BSD-2-Clause with their
upstream copyright headers intact:

    LibWeb/CSS/PseudoClasses.json
    Meta/Generators/generate_libweb_css_pseudo_class.py

The generator imports `Meta/Utils/utils.py` (`title_casify`), already
vendored byte-identical at the pin by #235 (blob `7ee567d3`). These
are the recorded generation inputs for `LibWeb/CSS/PseudoClass.h`,
which does not exist in the upstream tree: upstream
`generate_css_implementation()` (`Meta/CMake/libweb_generators.cmake`)
runs `invoke_py_header_generator("PseudoClass.h",
"generate_libweb_css_pseudo_class.py", CSS/PseudoClasses.json,
"CSS/PseudoClass.h", arguments -j CSS/PseudoClasses.json)`. The
akhello build now runs that same step into `generated/LibWeb/CSS/`;
the generated header is never checked in or hand-edited. It is
header-only upstream — the 72-entry `PseudoClass` enum (75 JSON
entries minus the 3 legacy aliases the generator skips, plus
trailing `__Count`), no includes, no TU — and the guest proof
asserts every enumerator at its ordinal in JSON order (including
the alias skip and the `title_casify` of
`-libweb-html-document`/`picture-in-picture`), in the aarch64
smoke. The JSON `argument`/`style-engine-state` metadata is not
generated into C++ upstream. No CSS parser, CSSOM, selector
matching, style computation or layout runs — see GAPS.md (#290).

## LibWeb Forward-closure subset (#293)

Four more files from the okmachina/ladybird submodule at the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, verified by `cmp`
against the checksum-verified pin tarball; blob hashes `e3e85dab`
LibWebCommon/Forward.h, `b6616118` LibCompositing/Forward.h,
`93e0a982` StyleEngineIdentifiers.h, `b20d23ad` StyleRecordID.h),
BSD-2-Clause with their upstream copyright headers intact:

    Libraries/LibCompositing/Forward.h
    Libraries/LibWeb/CSS/StyleEngineIdentifiers.h
    Libraries/LibWeb/CSS/StyleRecordID.h
    Libraries/LibWebCommon/Forward.h

These are the compilable remainder of `LibWeb/Forward.h`'s include
closure, which the generated `LibWeb/CSS/DescriptorID.h` includes
(upstream `generate_css_implementation()` runs
`invoke_py_generator("DescriptorID.cpp",
"generate_libweb_css_descriptors.py", CSS/Descriptors.json,
"CSS/DescriptorID.h", "CSS/DescriptorID.cpp", arguments -j
CSS/Descriptors.json)`). DescriptorID itself is not generated and
`LibWeb/Forward.h`/`Descriptors.json`/its generator are not
used: `LibWeb/Forward.h` includes `LibWeb/Bindings/Forward.h`,
which is generated IDL-bindings output absent from the pinned tree
(see GAPS.md, #293). The four headers are header-only in akhello
(closure: AK DistinctNumeric/Types, LibIPC/Forward.h and the
generated LibWebCommon/Export.h, all already native) and the guest
proof asserts the distinct-numeric style-ID behaviour
(`style_node_is_text`, TreeScopeID/UniqueNodeID increment,
comparison and casts) and forward-declared enum underlying types,
in the aarch64 smoke. No CSS parser, CSSOM, style computation or
layout runs — see GAPS.md (#293).

## LibWebCommon HTML AutoplayPolicy TU (#296)

Two more files from the okmachina/ladybird submodule at the pinned commit
(`0c23a87c218d70221dbcd3380a990470c8609e74`, verified by `cmp`
against the pin tarball and by git blob hash against the pin:
`01ea14f0` AutoplayPolicy.h, `54f1c6df` AutoplayPolicy.cpp),
BSD-2-Clause with their upstream copyright headers intact:

    Libraries/LibWebCommon/HTML/AutoplayPolicy.cpp
    Libraries/LibWebCommon/HTML/AutoplayPolicy.h

The TU joins the existing LibWebCommon OBJECT library in
`tools/ladybird/CMakeLists.txt` (generated `LibWebCommon/Export.h`
as in #228; closure AK Optional/Types/Utf16View, already native)
and links into akhello. The guest proof round-trips all three
policy names (`allow-audio-and-video`/`block-audio`/
`block-audio-and-video`) through
`autoplay_policy_from_string`/`autoplay_policy_to_string`, asserts
the `u8` ordinals, and asserts unknown/empty/case-mismatched names
yield no policy, in the aarch64 smoke. No media element, autoplay
decision, HTML parser or rendering runs — see GAPS.md (#296).

## LibCore EventLoop closure (#184)

Eight more translation units from the okmachina/ladybird submodule
at the pinned commit (`0c23a87c218d70221dbcd3380a990470c8609e74`),
byte-identical, BSD-2-Clause with their upstream copyright headers
intact, linked into akhello by `tools/ladybird/CMakeLists.txt`
(no overlays; the submodule checkout is consumed as-is and
verified by `source_pin.py` at build time):

    AK/RWLockPOSIX.cpp                              (blob 788a01f0)
    Libraries/LibCore/EventLoop.cpp                 (blob 95556ec6)
    Libraries/LibCore/EventLoopImplementation.cpp   (blob 52cfde56)
    Libraries/LibCore/EventLoopImplementationUnix.cpp (blob ef23431e)
    Libraries/LibCore/ThreadEventQueue.cpp          (blob e4f55884)
    Libraries/LibCore/EventReceiver.cpp             (blob f671007c)
    Libraries/LibCore/Timer.cpp                     (blob b78b32ce)
    Libraries/LibCore/Notifier.cpp                  (blob 694efe8a)

Their header closure (EventLoop.h, EventLoopTimer.h, TimeoutSet.h,
Notifier.h, Timer.h, Event.h, Promise.h, Platform/
ScopedAutoreleasePool.h, AK HashMap/RWLock/Singleton/…) comes from
the same submodule. What runs in the aarch64 guest proof, asserted
in xtask in both seeded and unseeded lanes: single-shot and
repeating `Core::Timer`s on the monotonic clock, a cancelled timer
that never fires, a `Duration::max()` timer that saturates instead
of overflowing, a 50-deep deferred-invocation chain serviced in
bounded batches without starving a ready notifier, a Read
`Core::Notifier` on a pipe telling data from EOF by reading, a
worker thread posting through `WeakEventLoopReference` (waking the
loop through its wake pipe) and producing the second pipe byte,
and timer/notifier churn that reclaims its registrations.

The substrate is the native waitread syscall, not POSIX poll
theatre: `Core::System::poll` in `libcore_shim/libcore_shim.cpp`
maps POLLIN onto waitread (pipes and /net data/listen files) with
day-chunked monotonic deadlines, and `Core::System::pipe2` over
the native pipe for the wake pipe, both over new r9-cabi
primitives (`r9_waitread`, `r9_pipe_mode`, `sched_yield` in
`user/cabi/src/fd.rs`). `AK::RWLock` runs over a new
`pthread_rwlock_*` C ABI in `user/cabi/src/pthread.rs` (state
machine in `pthread_state.rs`, host-tested there). Hand-written
and labelled shims: `libcore_shim/sys/select.h` (declarations
only; upstream includes it but calls no select), `NSIG` in
`libcore_shim/signal.h`, `cabi/include/sched.h`, and `perror` in
the shim. Exact limits — POLLOUT, signals, process-exit handlers,
pipe2 flag narrowing, did_fork — are in GAPS.md (#184).

Translate-vs-vendor assessment (#311): vendored, because these
are the pinned upstream TUs themselves and the slice's point is
that genuine upstream EventLoop semantics run; translating them
to Rust would fork the semantics the port must match. The r9-side
substrate under them (poll mapping, rwlock, waitread/pipe
primitives) is Rust where it is ours to write.
