# Exceptions and RTTI decision for Ladybird on r9 (issue #141, epic #88)

Decision: **exceptions off, RTTI on.**

- Compile all C++ for r9 with `-fno-exceptions -frtti`.
- No unwinder, no personality routine in the hot path, no
  `.eh_frame` requirement. Throwing paths that remain (failed
  `operator new`, `__cxa_bad_cast`, a stray `__cxa_throw` from an
  object built with exceptions) abort loudly with a message instead
  of unwinding.
- RTTI is real: `typeid`, `type_info` equality/name/hash, and
  `dynamic_cast` (up/down/cross-cast, failed cast returns nullptr)
  work in the guest, via the minimal Itanium runtime in
  `cxx_runtime.cpp`. This is a subset, not libc++abi; limits below.

## What upstream actually needs

Checked against LadybirdBrowser/ladybird master `13704de`
(2026-12-29):

- `Meta/CMake/compile_options.cmake` adds `-fno-exceptions` for
  every non-MSVC build (MSVC: `/EHs-`). It does **not** add
  `-fno-rtti` anywhere. RTTI is on in upstream Ladybird builds.
- Error handling is value-based: `AK::ErrorOr<T>` + `TRY`,
  `Web::WebIDL::ExceptionOr<T>`, `JS::ThrowCompletionOr<T>`
  (`Documentation/Browser/Patterns.md`). AK code does not throw;
  OOM propagates as `ErrorOr` or aborts via `VERIFY`/OOM handling.
  Code search: no `bad_alloc` use in the tree.
- RTTI is load-bearing in AK: `AK/TypeCasts.h` implements
  `is<T>()`/`as<T>()` with a `fast_is<>` hook when a type provides
  one, and otherwise falls back to `dynamic_cast`. Compiling real
  AK with `-fno-rtti` fails on that header, and silently replacing
  the fallback would change cast semantics for every type without
  `fast_is`. So `-fno-rtti` (the old toolchain default here) is
  wrong for the real port, however convenient for a hello.
- The one `-fno-rtti` upstream is `AK/Rust/build.rs`, for the C++
  shim compiled into the Rust AK crate — a leaf shim, not AK/Lagom
  itself. It does not generalise.
- No virtual inheritance found upstream (`public virtual` /
  `virtual public`: 0 hits), which bounds the `__dynamic_cast`
  subset below.

## Consequences for the r9 runtime

Enforced in `toolchain-r9-aarch64.cmake` (`-fno-exceptions -frtti`
in the common flags, so C and C++ agree) and repeated in
`CMakeLists.txt` so a build that bypasses the toolchain still gets
the decision, not the compiler defaults.

Provided in `cxx_runtime.cpp` / `include/typeinfo`:

- `std::type_info` (`name`, `before`, `hash_code`, `==`/`!=` with
  Itanium `*`-name pointer-equality rule), `std::bad_cast` /
  `std::bad_typeid` declarations.
- `__cxxabiv1::__class_type_info` / `__si_class_type_info` /
  `__vmi_class_type_info` vtables, so compiler-emitted typeinfo
  objects link.
- `__dynamic_cast`: most-derived type from the vtable
  (offset-to-top + typeinfo), then a source-relative search of
  the inheritance graph: the unique destination subobject that
  contains the actual source subobject as a public base wins
  (repeated destinations included), otherwise a cross-cast needs
  a public source and an unambiguous public destination in the
  most-derived object (one destination occurrence in total; a
  second, even private, occurrence is ambiguous). Ambiguous or non-public source or
  destination -> nullptr; there is no most-derived shortcut.
- Deliberate-abort stubs: `__cxa_bad_cast`, `__cxa_bad_typeid`
  (reference `dynamic_cast` failure / `typeid(*null)`),
  `__cxa_throw`, `__gxx_personality_v0`. With `-fno-exceptions`
  the compiler emits none of these; they exist so an object built
  the wrong way fails loudly at the throw, not silently.
- Throwing `operator new` keeps aborting on OOM (no `bad_alloc`),
  matching upstream's no-exceptions build where libc++ is
  configured `_LIBCPP_NO_EXCEPTIONS` and its throwing paths abort.

Limits, stated:

- `dynamic_cast` that would have to traverse a virtual base to
  decide (its subtree may contain the destination, or the
  source's publicness is otherwise unresolved) aborts with a
  message rather than returning a wrong pointer or a wrong
  nullptr. A virtual base whose subtree contains neither source
  nor destination type does not block the cast. No upstream use
  today; proper handling arrives with vendored libc++abi, which
  replaces this whole subset.
- Single-threaded, like the rest of the subset: typeinfo is
  read-only after load, so RTTI itself needs no locks, but
  `__cxa_guard_*` statics are still not thread-safe. Threads/TLS
  is the next runtime blocker after this, not a reason to defer
  the RTTI decision: AK does not compile at all under `-fno-rtti`,
  while it compiles (and mostly runs) single-threaded.
- Vendored third-party code that requires exceptions (some
  ICU/Skia configurations upstream) must be built in its
  no-exceptions configuration or patched, same as upstream
  Ladybird already does for its own tree. Revisit only if a
  vendored dependency proves impossible without EH; the cost then
  is a real unwinder + personality + `.eh_frame` in the loader,
  which is a kernel-visible change, not a flag flip.

Guest proof: `hello.cpp` exercises AK-shaped `is<>`/`as<>` over
`dynamic_cast`, downcast success/failure, cross-cast between
sibling bases, ambiguous-base nullptr, repeated-destination
source-relative downcasts, non-public source/destination paths,
an unrelated virtual base, and `typeid` equality/name; exact
output asserted in aarch64 guest smoke.
