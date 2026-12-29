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

## AK-shaped compile probe (#155)

Hand-written headers in `include/ak/`, namespace `AK`, in the shape
of Ladybird's AK layer — **not upstream Ladybird code, and none
copied**. They prove the AK programming model compiles and runs on
the std subset merged on main (`<vector>`, `<string_view>`,
`<string>`, `<optional>`, `<span>`, `<memory>`, `<algorithm>`,
`<array>`, `<type_traits>`, `<utility>`, `<new>`, `<cstddef>`,
`<cstdint>`, `<typeinfo>`; containers/chrono/atomic are still
unmerged #139), and they are exercised in `cxxhello` in the aarch64 guest smoke (exact marker
`cxxhello: ak probe ok (String+Vector+ErrorOr+RefPtr)`):

- `<ak/Error.h>`: `AK::Error` (code + borrowed message) and
  `AK::ErrorOr<T>` / `ErrorOr<void>` value-or-error returns;
  reading the wrong side traps (no exceptions to throw).
- `<ak/Try.h>`: `AK_TRY(expr)` propagates an error from the
  enclosing `ErrorOr`-returning function (upstream spelling `TRY`;
  prefixed so a probe header does not squat on a bare macro).
- `<ak/String.h>`: `AK::StringView` over `std::string_view` and
  owning `AK::String` (15-byte SSO, heap past that, always
  NUL-terminated, aliased append safe), validating
  `String::from_utf8()` returning `ErrorOr<String>`, `substring()`,
  FNV-1a `hash()` (not upstream's hash values).
- `<ak/Vector.h>`: `AK::Vector<T>` over the merged `std::vector`
  (`append`/`emplace`/`take_last`/`contains`/`find_index`).
- `<ak/RefPtr.h>`: intrusive `AK::RefCounted<T>`, `AK::RefPtr<T>`,
  `AK::NonnullRefPtr<T>`, `adopt_ref`, `make_ref_counted`,
  fallible `try_make_ref_counted` returning `ErrorOr<...>`.
  Assignment is aliasing-safe when the source wrapper lives inside
  the sole-owned current pointee (`p = p->child`,
  `p = std::move(p->child)`, and the `NonnullRefPtr` equivalents),
  and converting constructors are derived-to-base only, requiring
  a virtual destructor on the base so deletion through the base
  destroys the derived object.

Honest limits of the probe: it is a compile-shape scaffold and
gap-finder, not AK. No `FlyString`/`StringBuilder`/`Utf16String`,
no Unicode beyond UTF-8 validation (no case folding, graphemes or
normalisation), no `HashMap`/`HashSet`/`Optional`/`Span`/
`OwnPtr`/`WeakPtr`, no `try_append` (the merged `std::vector`
allocation path is abort-on-OOM, so a fallible append would be
faked), `find_index`/`bytes()` use the merged `std::optional`/
`std::span` as stand-ins for `AK::Optional`/`ReadonlyBytes`, the
refcount is a plain non-atomic unsigned
(single-threaded only; no `<atomic>`/threads on main yet), and
moving a `NonnullRefPtr` copies it (adds a reference) so the
moved-from object stays non-null. Real AK remains #131: pinned
upstream Lagom compiling against this runtime, with its exact
missing-header/symbol list — this probe does not substitute for
that, it de-risks the shapes it will need.

Honest limits: no exceptions (failed throwing `operator new` aborts
with a message, no `std::bad_alloc`; nothrow returns nullptr), no threads or thread-safe statics, no
`<set>`/`<shared_ptr>`/`<thread>` yet, no
iostreams, no locale, no filesystem. A C++ main's int return value
is not propagated yet (returning main exits success after
destructors; `exit`/`_Exit` composition is #140, and calling them
bypasses destructors). The audit of everything between this and Lagom is
`docs/ladybird-prerequisites.md`; vendoring real libc++/libc++abi
against this runtime surface is the next phase-2 step.

## LibCore-shaped event loop (#151)

`event_loop.h/.cpp` is the first LibCore groundwork: `r9::EventLoop`
with deferred calls (`post`, snapshot semantics per iteration),
one-shot/repeating/cancellable timers on the monotonic clock fired
in deadline order, and fd watchers — proven in the guest as
`/bin/cxxloop` (`event_loop_probe.cpp`, exact markers in the xtask
transcript). Timers wait on the native readiness primitive (#152):
the loop `r9_waitread`s its wake pipe with a timeout to the nearest
deadline, chunked and recomputed for far deadlines, so arming or
cancelling even a `LONG_MAX/2` timer forks nothing and leaks no
process or pipe reference (guest churn regression counts live
processes in `/proc`). Fd watchers still wait the Plan 9 way: a
helper proc per watched fd blocking-reads it and frames chunks to
the wake pipe, read only once waitread says a frame is queued. The
fd primitives it needs are the native `r9_pipe`/`r9_read`/
`r9_write`/`r9_close`/`r9_fork`/`r9_sleep`/`r9_waitread` surface
(`r9_sys.h`, implemented in `user/cabi` over r9-libc; `r9_fork` is
rfork with RFNOWAIT, so helpers need no reaping) — native names, not
POSIX impersonation.

Dispatch is bounded per iteration (deferred calls and due timers,
timers snapshotted by id) and a busy iteration services one queued
wake-pipe frame (zero-timeout waitread snapshot) before the next
batch, so
self-posting callbacks and zero-delay/overrunning timers cannot
starve fd delivery; unrepresentable timer deadlines (`LONG_MAX`)
are refused and inactive timer/watcher records are reclaimed at
callback-safe boundaries.

Limits: watchers deliver **data**, not readiness (the helper consumes
and forwards ≤256-byte chunks, backpressured by the wake pipe) — true
LibCore Notifier semantics need /net readiness, after which the fd
helpers go away and this API stays.
`unwatch_fd` stops delivery but cannot interrupt a helper blocked on
an fd that never EOFs. One fork per watcher, none per timer;
single-threaded, `post()` is same-process only, callbacks are
function pointer + context (no `<functional>` on main yet), no
note/signal integration. `exec()` also returns when no timers,
watchers or deferred calls remain.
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
