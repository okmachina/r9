# Native C file stdio

Issue #140 (part one). The C ABI uses r9's native Plan 9 file
descriptors, not a POSIX syscall layer or host libc.

## Source and translation

The Plan 9 Foundation tree at commit
`ed1a9c21e3297d7497a48053d33683375c75fbb4`,
`sys/src/ape/lib/ap/stdio/` provides the APE ISO C stdio implementation.
For this port, the original `fopen.c`, `freopen.c`, `fread.c`,
`fwrite.c`, `fclose.c`, `fseek.c`, `ftell.c`, `feof.c`,
`ferror.c`, `clearerr.c` and `fflush.c` were copied to a scratch
directory with the real local `iolib.h` and headers from the same tree
(`sys/include/ape`, `386/include/ape`, including the original
stdio, stdarg, stddef, stdlib, sys/types, unistd, fcntl and string
headers). Clang 18.1.8 parsed all eleven sources using
`-target i386-unknown-linux-gnu -D_POSIX_SOURCE -nostdinc` and those
include directories; no stub headers or source modifications.
C2Rust 0.22.1 built with Rust 1.79.0 transpiled the corresponding
`compile_commands.json` successfully into 718 lines of Rust. Representative
raw translation SHA-256 checksums:

| Output | SHA-256 |
|---|---|
| fopen.rs | 4d54ad3fa1089b98dfe92fc99aa020a6e74555e4358894486bc6ee7a5df5948a |
| freopen.rs | 311846c81b4f2496f4f29ab5f2f9e21f3db1d51ec9fd6c89e2f7adb91e9eb78f |
| fread.rs | 50bc7a4f5d0d7b9547c0b7fa6e8f95ffed25c9f8e1876d337de1398d209fb3ba |
| fwrite.rs | 821aba0c8d4e2b9306f233f5fba695fae9e511cef2fef80ba4e9f0dcc063016f |

We do not commit the generated translation or a second libc. The
translated static stream search, mode dispatch, read/write progress and
complete-item count, close/reset, and seek/indicator behavior inform
`user/cabi/src/stdio.rs`. C ABI signatures remain at the actual C
boundary; internal state uses Rust flags, checked arithmetic and slices.
Native `open`, `create`, `pread_raw`, `pwrite_raw`, `fstat`,
`seek` and `close` replace the APE POSIX calls. `pread_raw` accepts
uninitialized C output storage without forming a Rust reference.
`stat_length` uses the existing native 9P stat parser; native SEEK_END
currently sees the channel's open-time length, so file stdio obtains the
live stat length and seeks absolutely. This keeps SEEK_END correct
after writes without caching another file length. Append is the
kernel's OAPPEND channel flag: the device selects the live end and
writes under its lock, atomically across processes, and refuses the
open where it cannot (a mounted or boot tree).

Differences from APE are intentional: no buffering, string streams,
flush allocation or unrestricted variadic functions, independent EOF and
error indicators, strict supported mode spelling, overflow-checked
transfer lengths, and validated opaque stream pointers. Standard streams
and 87 recyclable file slots are static and single-threaded; no
allocation or duplicate descriptor table. Only the usual
r/w/a, optional b and optional + mode spellings are supported; exclusive
open, fdopen/freopen and ISO buffering are not claimed. Read-only fflush
fails, output fflush is a no-op, and fclose always releases its slot.
After failed open, what permits the create fallback depends on the
mode, because native create may replace an existing file on some
mounted trees. Append (a/a+) rests on the failed open's own error
alone: the kernel refuses OAPPEND before crossing into a mounted
tree, so its ENOENT is kernel-proven absence and its ENOSYS is the
unsupported-append refusal, and no stat probe re-enters a mounted
tree the kernel refused to cross into. Ordinary w/w+ opens can reach
a 9P server, whose ENOENT-like error is not kernel-proven absence,
so there only a stat probe's positive "missing" permits create; a
present or unknown probe never creates over an existing file. The
fallback is not atomic against a concurrent creator.
fopen reports the refusal it met (ENOSYS, ENOENT, EACCES, ...), not a
blanket EIO. C thread/TLS, signal-handler
reentrancy remain follow-ups. See [native environment and exit](user-env-exit.md)
for getenv/setenv and common C/C++ atexit.
