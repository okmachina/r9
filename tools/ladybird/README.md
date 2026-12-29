# Ladybird toolchain seed (epic #88, issues #119, #124, #125)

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
  (contiguous, geometric growth, move semantics; no allocator param).
- Runtime: `.init_array` global constructors, `__cxa_atexit` (64
  entries), `__cxa_pure_virtual`, single-threaded `__cxa_guard_*`,
  memcpy/memmove/memset/memcmp.
- Heap: first-fit free list with splitting/coalescing over Plan 9
  `brk` growth; operator new/delete incl. array, sized, aligned and
  nothrow forms. Size/alignment arithmetic is overflow-checked before
  any `brk`: impossible requests return nullptr (nothrow) or abort
  (throwing) with the heap untouched. `vector` storage uses the
  aligned new/delete pair (over-aligned `T` works), its size/growth
  arithmetic is checked against `max_size()`, and aliased
  `push_back(v[0])`/`emplace_back` across growth is preserved.

Honest limits: no exceptions (failed throwing `operator new` aborts
with a message, no `std::bad_alloc`), no RTTI, no threads or
thread-safe statics, no `<string>`, no iostreams, no locale, no
filesystem. The audit of everything between this and Lagom is
`docs/ladybird-prerequisites.md`; vendoring real libc++/libc++abi
against this runtime surface is the next phase-2 step.
