# Ladybird toolchain seed (epic #88, issues #119, #124, #125, #131, #138, #146)

C++23 on r9 aarch64, growing toward real Ladybird:

```sh
tools/ladybird/build-hello.sh          # builds + verifies the ELF
```

`hello.cpp` runs in the aarch64 guest smoke as `/bin/cxxhello`
(xtask builds it with clang/CMake and the kernel embeds it); exact
output is asserted there.

## Freestanding C++ subset (#125)

Hand-written for r9 in `include/` + `cxx_runtime.cpp` — **not libc++**,
and only this works:

- Headers: `<cstddef>`, `<cstdint>`, `<utility>` (move/forward/swap),
  `<new>`, `<string_view>` (basic_string_view<char>), `<vector>`
  (contiguous, geometric growth, move semantics; no allocator param),
  and since #131: `<type_traits>` (integral_constant, is_same,
  is_integral, enable_if, conditional, remove_cv), `<array>`,
  `<span>` (checked subspan), `<optional>` (value_or is the checked
  access; no bad_optional_access), `<memory>` (unique_ptr/make_unique,
  no shared_ptr), `<algorithm>` (min/max/clamp/find/find_if/count/
  fill/copy/reverse, insertion sort — honest O(n^2)), `<string>`
  (basic_string<char> only: heap buffer once non-empty, embedded
  empty terminator so `s[s.size()]` is valid when empty, checked sizes,
  aliased append safe), and since #138: `<functional>`
  (std::function 32-byte SBO + heap path, hash/less/equal_to),
  `<map>` (sorted-vector, O(log n) find, O(n) insert; comparator
  state travels on copy/assignment), `<unordered_map>` (open
  addressing, tombstones, rehash at 70% live load; tombstone churn
  rehashes at the existing capacity), `<chrono>` (steady_clock
  over the native C ABI `clock_gettime(CLOCK_MONOTONIC)`, duration/
  time_point with common-precision mixed-period arithmetic and
  comparisons; no system_clock — no verified UTC to fake), `<atomic>`
  (real builtin atomics, lock-free integral/bool/pointer; signed
  prefix ++/-- wrap at the limits), `<mutex>` (single-thread
  honest: relocking aborts, no threads in the C ABI yet), `<ratio>`
  (periods only, no reduction arithmetic). Map/unordered_map
  iterators are invalidated by insert/erase, `<typeinfo>`.
- Runtime: `.init_array` global constructors and `__cxa_atexit`
  destructors use the native 128-entry shared C/C++ exit registry,
  composed into r9-libc's one `_start` via weak
  `r9_cxx_init`/`r9_cxx_fini` hooks — no second C++ startup or
  exit registry. Guest checks interleave real global destructors and
  C atexit callbacks on returning main and explicit exit.
  `__cxa_pure_virtual`, single-threaded `__cxa_guard_*`;
  memcpy/memmove/memset/memcmp from the archive's compiler builtins.
- Heap (#146): operator new/delete incl. array, sized, aligned and
  nothrow forms route into the one shared native heap
  (`docs/user-heap.md`) through the C ABI archive's
  malloc/aligned_alloc/free — the same heap as Rust's GlobalAlloc
  and the C malloc family, so blocks cross-release exactly
  (guest-proven in cxxhello and cabismoke at exact addresses).
  Invalid alignment and impossible sizes return nullptr (nothrow)
  or abort (throwing) with the heap untouched. `vector` storage uses
  the aligned new/delete pair (over-aligned `T` works), its
  size/growth arithmetic is checked against `max_size()`, and
  aliased `push_back(v[0])`/`emplace_back` across growth is
  preserved.

- RTTI (#141): exceptions OFF, RTTI ON — see `EXCEPTIONS-RTTI.md`.
  `typeid`/`type_info` and `dynamic_cast` (source-relative
  down/cross-cast, repeated destinations, ambiguous or non-public
  source/target returns nullptr) work; AK's `is<>`/`as<>` fallback
  needs exactly this. Casts that must traverse a virtual base
  abort loudly.

Honest limits: no exceptions (failed throwing `operator new` aborts
with a message, no `std::bad_alloc`; nothrow returns nullptr), no threads or thread-safe statics, no
`<set>`/`<shared_ptr>`/`<thread>` yet, no
iostreams, no locale, no filesystem. A C++ main's int return value
is not propagated yet (returning main exits success after
destructors; `exit`/`_Exit` composition is #140, and calling them
bypasses destructors). The audit of everything between this and Lagom is
`docs/ladybird-prerequisites.md`; vendoring real libc++/libc++abi
against this runtime surface is the next phase-2 step.

## Gap list toward real AK/Lagom (#131)

Vendoring upstream Ladybird AK or real libc++/libc++abi was assessed
for this slice and not done: importing a large external codebase
needs a provenance/licence review pass first, and libc++ additionally
needs a C library surface (stdio/stdlib/string/math/pthread headers
and symbols) r9 does not have yet. So this slice grew the hand-written
surface in the shapes AK code uses, and the remaining gaps, in the
order AK will hit them, are:

1. C headers + shim symbols AK/LibCore call (string.h, stdlib.h,
   stdio.h subset, math.h, time) over Plan 9 calls.
2. `<set>`, `<shared_ptr>`, `<thread>`/`<condition_variable>` — or
   the real libc++ once (1) exists.
3. Exceptions/RTTI decision: Lagom builds with neither much, but
   libc++abi internals and `std::bad_alloc` paths care.
4. Threads: shared-memory procs + rendezvous vs pthread shim
   (prerequisites audit); TLS model.
5. mmap/segment API for JS GC arenas; monotonic clock; entropy
   device; poll over many /net fds for the LibCore event loop.

## LibURL-shaped URL parser (#158)

`include/url/URL.h` — hand-written WHATWG-URL-ish subset, namespace
`URL`, **no upstream Ladybird code copied**. Based on main's merged
std-subset headers (`std::string`/`string_view`/`optional`/`vector`);
the AK-shaped headers are only on unmerged PR #157, so this does not
stack on it — swapping `std::string` for `AK::String` once #157
lands is mechanical.

Works: scheme/authority (userinfo/host/port)/path/query/fragment,
special schemes (http/https/ws/wss/ftp/file) with default-port
elision, backslash-as-slash and WHATWG ignore-slashes
(`http:///path` → host `path`, as in browsers; `file:///path` is
empty host + `/path`), opaque paths (`mailto:`, `data:`, `about:`),
relative resolution against a base (empty, `?query`, `#fragment`,
`//authority`, `/absolute`, merged relative path, same-scheme
`https:rel.html`), dot-segment removal incl. `%2e` spellings,
percent-encode sets per component, strict percent-decode (`+`
stays literal), decimal IPv4 in 1–4 part forms (`127.1` →
`127.0.0.1`; hex/octal forms rejected explicitly), bracketed IPv6
with canonical serialization (incl. strict embedded IPv4 quad),
serialization, serialized origin, typed `ParseError` values.
Scaffold only: not an origin/security implementation — real LibURL
is #131.
Guest-proven in `cxxhello` (exact marker
`cxxhello: url parser ok (LibURL-shaped subset)`, asserted in the
xtask aarch64 smoke transcript).

Honest limits: no IDNA/punycode (non-ASCII host is `InvalidHost`,
not a conversion), hex/octal IPv4 forms are rejected rather than
parsed, no Windows
drive-letter handling, no WHATWG validation-error taxonomy (a
stray `%` in a path stays literal, as in browsers; the strict
decoder reports it), no setters (`set_host` etc.) yet, input is
assumed UTF-8 bytes (non-ASCII path/query/fragment bytes are
percent-encoded byte-wise, no UTF-8 validation), allocation
failure aborts via the std-subset string. Real LibURL remains part
of the pinned-upstream work (#131).
