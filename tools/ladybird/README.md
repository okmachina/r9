# Ladybird toolchain seed (epic #88, issues #119, #124, #125, #146)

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
  `<typeinfo>`.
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
with a message, no `std::bad_alloc`; nothrow returns nullptr), no threads or thread-safe statics, no `<string>`, no
iostreams, no locale, no filesystem. A C++ main's int return value
is not propagated yet (returning main exits success after
destructors; `exit`/`_Exit` composition is #140, and calling them
bypasses destructors). The audit of everything between this and Lagom is
`docs/ladybird-prerequisites.md`; vendoring real libc++/libc++abi
against this runtime surface is the next phase-2 step.
