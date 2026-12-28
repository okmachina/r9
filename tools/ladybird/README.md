# Ladybird toolchain seed (epic #88, issue #119)

First C++23 step toward real Ladybird on r9:

```sh
tools/ladybird/build-hello.sh          # builds + verifies the ELF
```

Produces a static ET_EXEC aarch64 binary from `hello.cpp` +
`r9_shim.cpp`, linked with `user/lib/user.ld`, entry `_start`,
writing via r9's pwrite syscall. CMake toolchain skeleton:
`toolchain-r9-aarch64.cmake` (clang 17+, lld, freestanding,
no exceptions/RTTI).

Honest limits: no C++ headers at all yet (not even `<cstddef>`),
no libc++, no constructors, no heap. The audit of everything
between this hello and Lagom is `docs/ladybird-prerequisites.md`.
