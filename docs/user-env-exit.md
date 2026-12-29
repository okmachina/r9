# Native environment and common exit registry

Issue #140 (part two). This is a C ABI over the existing Plan 9
namespace and descriptor syscalls, not a POSIX kernel or a separate
environment database.

## Source translation

From Plan 9 Foundation `ed1a9c21e3297d7497a48053d33683375c75fbb4`:
`sys/src/libc/9sys/getenv.c`, `putenv.c`, and
`sys/src/ape/lib/ap/stdio/atexit.c`, `exit.c`. The original
`386/include/u.h`, `sys/include/libc.h` and their real headers
and original APE headers, including `unistd.h`, were used with
Clang 18.1.8, i386 target, `-D_POSIX_SOURCE -nostdinc`. C2Rust
0.22.1 (built with Rust 1.79.0) translated all four files from a
scratch compile-commands database into 218 lines, no stub headers.
The original Plan 9 snprint signature produces const-discard
diagnostics; no such diagnostics or blanket allow attributes are
retained in the native Rust cleanup.

| Raw translation | SHA-256 |
|---|---|
| getenv.rs | a208310a533f950460ebe8f49c37756e5d55be1f9cd6e3b80dad664f703e9150 |
| putenv.rs | 62fe0073cc5de44f40c9004907afcf25fb1fb6827df68addc43bb53a0ea02ac8 |
| atexit.rs | 96ecdff8107f6d4ecb408bfe4cacf96f5bca8074401cc79b908e38245b0cda5b |
| exit.rs | dde83f14647c76e2eb38820ecb8b91c1ab94477f421ce7f4602500abcb50e0cb |

The source-relative path construction, native file open/read/close,
interior NUL list rendering, create/write/close, registration list and
reverse removal-before-callback are adapted into bounded Rust
operations. POSIX C `setenv`'s overwrite flag is new glue over native
open/create; C++ `__cxa_atexit`/`__cxa_finalize` DSO selection is new
glue on the same callback registry, rather than a second C++ list.

## Scope

- `getenv` reads the current `/env/name` through the process namespace.
  Validates the native 127-byte UTF-8 single name component (rejects
  empty, slash, equals, dot and dot-dot). The native maximum 16300-byte
  value fits in a static 16301-byte buffer; interior NUL-separated
  words are rendered as spaces as in Plan 9, optional final NUL
  preserved. The returned string may be invalidated by the next
  getenv; caller must not free or modify it. Missing names return NULL.
- `setenv` creates or truncates a real environment file, writes all
  bytes, and closes the fd. With overwrite zero, an existing name is
  left alone. Empty values are distinct from unset names. A too-large
  value is rejected before truncating. No transactional/atomic
  guarantee across processes; create follows only a positively missing
  native stat, no fallback on permission or unknown failures. Native
  write failures report EIO.
- `atexit` and `__cxa_atexit` share 128 bounded slots.
  `__cxa_finalize(dso)` removes the newest matching registration
  before invoking it; NULL drains all. Callback registrations during
  finalization preserve LIFO ordering. `exit` runs this registry then
  `_Exit`; `_Exit` and abort do not run handlers. No concurrent
  thread/TLS or asynchronous signal reentrancy contract yet.
- The production C++ runtime now retains only the DSO handle, calls
  the same native `__cxa_finalize(nullptr)` from `r9_cxx_fini` after
  a returning main, and relies on the common C ABI for explicit
  `exit`. Guest cxxhello tests C callbacks registered during a constructor
  and in main surrounding the two real compiler-registered destructors;
  cabismoke tests DSO selection, callback registration during finalization
  and a real compiler-generated destructor on explicit exit. Returning an
  integer from C++ main is still outside the Plan 9 void-main convention.
  _Exit and abort deliberately skip all callbacks.
