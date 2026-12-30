# Native C ABI for Lagom (#132, epic #88)

This is the **Rust-backed** C ABI foundation, not a Linux libc or a
complete Ladybird runtime. The archive is built from `user/cabi` and
r9's existing `user/libc`; it uses the native Plan 9 syscall ABI,
`#c/time` and inherited file descriptors. It does not translate a second
copy of Plan 9's C subsystems. Following C2RUST.md, the C ABI boundary
is hand-written glue over the Rust libc/math and compiler builtins,
including the reclaiming Plan 9-inspired shared heap (#137), not a
second C subsystem or raw C2Rust output.

## Build and guest acceptance

```sh
# clang (C++23), lld and pinned r9 Rust toolchain required.
cargo build --locked -p r9-cabi --features guest-test --target aarch64-unknown-none
tools/ladybird/cabi/build-smoke.sh \
  target/aarch64-unknown-none/debug/libr9_cabi.a /tmp/cabismoke
cargo xtask smoke --arch aarch64 --semihosting --verbose
```

xtask builds the same ELF and embeds it independently of the shell's boot
directory, then runs it in the actual guest before the ordinary shell
round-trip. The CI runner requires the exact success marker and successful
process exit before the shell prompt; a compiled ELF or a failed program
cannot satisfy acceptance. Architecture-neutral boot requirements remain
unchanged; this C++ caller currently targets AArch64, and the other
architecture lanes still run their existing boot tests.

The compiler uses only these C headers and clang's freestanding resource
headers (`-nostdinc`); the link uses the r9 static library, r9's linker
script and lld, never the host's libc or C++ runtime.

## Exact supported surface

| Header | Implemented |
|---|---|
| `string.h` | `memcpy`, `memmove`, `memset`, `memcmp` (Rust compiler-builtins); `memchr`, `strlen`, `strnlen`, `strcmp`, `strncmp`, `strchr`, `strrchr`, `strcpy`, `strncpy`, `strstr`, `strspn`, `strcspn`, `strerror` |
| `stdio.h` | Opaque inherited streams plus `fopen`/`fclose`, `fread`/`fwrite`, `fgetc`/`getchar`, `fputs`, `fputc`, `puts`, `putchar`, `feof`/`ferror`/`clearerr`, `fileno`, `fflush`, `fseek`/`ftell`/`rewind`, `remove`. Unbuffered native I/O, complete items, separate EOF/error and checked counts; see [native file stdio](../../../docs/user-stdio.md). |
| `errno.h` | Single-process-thread errno (`EIO`, `EBADF`, `ENOMEM`, `EINVAL`, `EMFILE`, `ENOSYS`, `EDOM`, `ERANGE`, `EOVERFLOW`), with coarse native syscall error translation. `strerror` returns read-only static text. |
| `stdlib.h` | `strtoull`, `strtoul`, `strtol`, `atoi` (C locale, base 0 or 2–36, signed subject sequence, exact end pointer and overflow signaling; C17 hexadecimal/octal prefixes, no C23 binary extension; valid int range for atoi); immediate `_Exit` (zero maps to successful Plan 9 exit, nonzero to failure string), `abort` (failure status); `malloc`, `calloc`, `realloc`, `aligned_alloc` and `free` share Rust’s reclaiming heap (#137); `getenv`/`setenv` over native `/env`, shared `atexit`/`__cxa_atexit`/`__cxa_finalize` and `exit` (see [native environment and exit](../../../docs/user-env-exit.md)). |
| `math.h` | The libm surface (#236): transcendentals (sin/cos/tan/asin/acos/atan/atan2/sinh/cosh/tanh/exp/exp2/exp10/expm1/log/log2/log10/log1p/pow/cbrt/hypot, float variants, `sincos`), rounding (floor/ceil/trunc/round/rint/nearbyint), fmod/remainder/fmax/fmin/fdim/copysign/nextafter/scalbn/ldexp/frexp/modf/sqrt, and the 42 `ladybird_math_*` names AK/MathFunctions.h declares, all over r9-libc math; compiler classification macros. Accuracy bounds and absent functions (erf/tgamma/lgamma/Bessel) are in provenance/GAPS.md. No errno/fenv math signaling. |
| `time.h` | `clock_gettime(CLOCK_MONOTONIC)` reads one native clock snapshot and computes normalized seconds/nanoseconds from count/frequency, not adjustable wall-time fields. `CLOCK_REALTIME` explicitly returns ENOSYS until UTC is trustworthy; unknown IDs EINVAL. |
| `unistd.h`, `sys/types.h` | `sysconf(_SC_PAGESIZE)` is r9's 4096-byte user ELF page size; all other selectors fail EINVAL. `ssize_t` only. |

The C headers use C signatures (no C++ standard-library overload layer).
File streams support r/w/a, optional b and +, with live-end append and
seek, EOF/error indicators and native descriptors. Flush is a successful
no-op for unbuffered output, while input-only flush fails explicitly.
Other functions are **absent**, not fake success stubs.

## Upstream audit

Source inspected: [Ladybird, `cf1e9a083145d4c06b4b7c47ac85683a09104ec3`](https://github.com/LadybirdBrowser/ladybird/tree/cf1e9a083145d4c06b4b7c47ac85683a09104ec3).
`AK/Memory.h` uses the memory ABI; `AK/Types.h` and `AK/Platform.h` use
`sys/types.h` and `sysconf(_SC_PAGESIZE)`. The actual upstream
`AK/Memory.h` compiled and linked in a scratch AArch64 ELF caller of
`AK::secure_zero`, `PAGE_SIZE`, `puts` and `_Exit` against this archive
with clang 18.1.8, without host headers or libc. This was a **compile/link**
audit, not guest execution of upstream AK; the committed C++ guest
regression intentionally does not fetch upstream during CI. Muse owns the
pinned AK/Lagom port and upstream licensing in #131.

Remaining gaps from actual upstream source: `AK/Format.cpp` needs broader
stdio, formatting and platform process-name access; `AK/Time.h` and
`AK/Time.cpp` need `sys/time.h`, clocks/timezone conversion; LibCore
files, event loops and platform functions need native file/resource
APIs, env, shared-memory threads and time. #137 now exposes C allocation from
the same reclaiming native Rust heap (see [user heap](../../../docs/user-heap.md)).
The fixture-only `guest-test` feature links a Rust allocation/deallocation
probe to the C/C++ caller, verifying cross-language reuse. Normal archive
builds omit those test symbols. It includes Rust libc's `_start` and
allocator. Since #146 that `_start` is the one runtime entry for C++
too: it calls the production C++ runtime's weak init/fini hooks
(`../cxx_runtime.cpp`, linked into both `cxxhello` and this smoke)
around `main`, and operator new/delete forward to this archive's
malloc family on the shared heap — no second startup or C++ heap.
The native exit registry is shared with the C++ runtime; actual compiler
constructors/destructors and C callbacks are checked together.
Static AArch64 ELF TLS now supports a single initial/local-exec template,
initialized before C++ constructors, inherited through private fork and reset
by exec (including `.tbss` and alignment). The smoke proves these with actual
compiler-generated TLS accesses. This initial ABI reserves up to a quarter
of the existing 64 KiB user stack above its initial argument stack; larger
or excessively aligned templates fail before exec replaces the old image.
The x86-64 probe remains non-TLS; no general cross-architecture TLS ABI is
claimed. Dynamic TLS, shared-memory threads,
thread-safe C++ statics and thread-local destructors remain unsupported.
Exceptions, POSIX sockets, general libc++, full Lagom,
LibWeb and rendering are not claimed by this slice. Networking remains
native `/net` and mounted DNS.

HarfBuzz's bounded copy and substring prerequisites use native `strncpy`
(NUL padding, not a guaranteed terminator on truncation) and `strstr`.
Signed and unsigned LP64 conversion share the same checked subject parser.
