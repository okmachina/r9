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
