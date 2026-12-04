# Translating Plan 9 C to Rust with c2rust

r9 ports Plan 9's C to Rust. For a subsystem that already exists in
Plan 9's C, start from a c2rust translation of the original, then clean
it up into r9's Rust. This is the workflow, and what the cleanup is.

## Setup

- `clang` 18 (`/usr/bin/clang`) and `libclang-dev`, installed with
  `apt-get install -y clang libclang-dev`. c2rust parses C through
  libclang, so it needs both.
- `c2rust` 0.22.1 (`$HOME/.cargo/bin/c2rust`), installed with
  `cargo install c2rust --locked` and `LLVM_CONFIG_PATH` pointed at
  the LLVM 18 config. Verify with `c2rust --version`.
- The Plan 9 original is `plan9foundation/plan9` on GitHub. Read a
  file with the GitHub connector's `get_file_contents` on
  `sys/src/9/port/<file>` (the port directory is the portable kernel;
  the arch-specific files live under `sys/src/9/<arch>/`).

## Translating a file

Put the C file and the headers it needs in a scratch directory
outside the repo (e.g. `/tmp/p9-<name>/`), then run:

```text
c2rust transpile <file>.c
```

That writes `<file>.rs` next to it. It takes a compile-commands
file or a list of sources; a bare list is enough for one file.
Run it from the scratch directory so the output lands there, not
in the repo.

### The headers

A Plan 9 kernel file includes `u.h`, `lib.h`, `mem.h`, `dat.h`,
`fns.h` and `error.h`. Those are not all in `sys/src/9/port/`:
`mem.h` and `dat.h` are per-architecture (under
`sys/src/9/<arch>/`), and `u.h` is elsewhere in the tree. c2rust
needs them to parse the file, because the types (`Proc`, `Ref`,
`ulong`, …) and the functions the file calls are declared there.

**Fetch the real headers.** Pull each header the file includes
from the same repo and lay them out so the include paths
resolve. Follow the chain: a header that includes another
header gets fetched too, until the whole include graph is
present. This is the faithful route — the translation is
parsed against the types Plan 9 actually declares, not a
reconstruction of them. It can turn into a hunt, because the
headers include each other and are arch-specific, but that is
the work. Do not write stub headers that declare only what
the file uses; a stub is a guess about the types, and the
translation would be parsed against the guess.

Either way, the translation is a starting point, not a result.
The next section is the real work.

### Anonymous members (`Ref;`, `Lock;`, ...)

Plan 9 embeds a struct as an anonymous member by writing just
the typedef name, e.g. `Ref;` inside `struct Chan`. That is a
Plan 9 compiler extension: clang rejects it ("declaration does
not declare anything") and c2rust fails on it ("Type conversion
not implemented for TagTypeUnknown"). Whole files fail to
translate because of it (`pgrp.c` failed this way; only
`pgrpinsert` alone transpiled).

Fix it before running c2rust, with the libclang tool in
`tools/libclang-fix/fix-anon-refs.py` (the approach Sevki
pointed to: libclang, as in bldy/fix's `clang.go`, which uses
the compiler to locate the problem). The tool parses the .c
file with libclang, takes the "declaration does not declare
anything" diagnostics as the list of anonymous members, and
rewrites each one into the standard C11 form — an inline
anonymous struct definition holding that type's fields,
expanding nested anonymous members recursively. The result
is valid C11, clang accepts it, and c2rust translates it
(into a `C2RustUnnamed` struct plus a `c2rust_unnamed` field,
with accesses rewritten). `x->ref` and `lock(x)` keep working
in the C source, because the fields are still promoted.

Two wrinkles the tool handles:

- Array fields: libclang spells the type as `uchar[480]`, so
  the tool writes `uchar xregs[480];`, brackets after the name.
- Collisions: if the promoted field names would collide with
  the enclosing struct's own fields (C11 forbids it; Plan 9
  lets the enclosing field shadow the anonymous one), the tool
  names the member instead (`Lock lock_;`, `QLock qlock_;`) so
  its fields are not promoted. The enclosing struct's field
  keeps its meaning. This only fires where the fields actually
  collide (`Rendez`'s `Lock`, `Alarms`'s `QLock`); a `Ref;`
  member is inlined, so `p->ref` still works.

It needs the libclang Python bindings (`pip install libclang`,
matching the clang version c2rust uses) and the same include
paths as the translation. Run it on the .c file, not the
header alone — the header does not stand on its own. It writes
fixed copies of the affected headers to `--out-dir`; lay them
out in a scratch tree mirroring the original (so relative
includes like `../port/portdat.h` resolve to the fixed copy)
and run c2rust there. Verified on `pgrp.c`: the whole file
translates (1,346 lines, all of `newpgrp`, `closepgrp`,
`pgrpcpy`, `newmount`, ...), where before only `pgrpinsert`
survived.

## What c2rust produces

For a function like `int add(int a, int b) { return a + b; }`,
c2rust writes:

```rust
#![allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unused_assignments,
    unused_mut
)]
#[no_mangle]
pub unsafe extern "C" fn add(
    mut a: ::core::ffi::c_int,
    mut b: ::core::ffi::c_int,
) -> ::core::ffi::c_int {
    return a + b;
}
```

That is the shape of all of it: `unsafe extern "C"`, C types
(`c_int`, `c_char`, `c_ulong`), raw pointers, `mut` locals, and a
blanket `#![allow(...)]` that silences the lints the C shape
trips. It is faithful to the C, and it is not r9's Rust. It will
not compile in the kernel as-is: the kernel is `no_std`, and
c2rust's output leans on `std` and on C library calls.

## The cleanup

Work through the translation in this order. Do not keep a step
that the next one undoes.

1. **Drop the C ABI and the blanket allow.** Remove
   `#[no_mangle]` and `extern "C"` unless the function really is
   a boundary the kernel calls through a C pointer. Remove the
   `#![allow(...)]` and let the lints fire; they are the list of
   what still needs cleaning. The project must be free of
   warnings, including clippy, on all three archs, so a blanket
   allow is never the end state.

2. **Replace C types with r9's.** `c_int` becomes `i32` or `u32`
   as the value means; `c_char` becomes `u8`; `c_ulong` becomes
   `u64`. A `*mut T` that is really a borrowed reference becomes
   `&mut T`; a `*const T` that is borrowed becomes `&T`. A
   pointer that is really an owned allocation becomes an owned
   type (`Box`, `Arc`, `Vec`) or is replaced by the structure
   r9 already has for it. Plan 9's `Ref` becomes r9's refcount
   where one exists.

3. **Replace C idioms with Rust ones.** A C `for` loop over an
   array becomes an iterator. A `goto` for cleanup becomes a
   `Drop` or an early return. A null check becomes an `Option`.
   An error return through a global (`errstr`) becomes a
   `Result<_, Error>`, as r9's syscalls do. A C string
   (`*mut c_char`) becomes `&str` or `&[u8]` where the caller
   owns it.

4. **Wire it into r9's structures.** The translated function
   almost always operates on a Plan 9 type (`Proc`, `Chan`,
   `Queue`, `Pgrp`) that r9 already has, in `port/src/`. Use
   r9's type, not a translated copy of the C struct. If the
   translation brings its own copy of a struct r9 already has,
   delete the copy and use r9's. If r9's type is missing a field
   the translated code needs, add the field to r9's type, not to
   a shadow copy.

5. **Replace C library calls.** c2rust maps C calls to `libc`
   where it can. The kernel has no libc. Replace each one with
   r9's equivalent: `malloc`/`free` with the allocator r9 uses,
   `memcpy`/`memset` with slice copies and fills, `print` with
   r9's console output. If there is no equivalent, that is a
   piece of r9 to build, not a call to keep.

6. **Make it safe where it can be safe.** The function should
   end up safe (`fn`, not `unsafe fn`) wherever its inputs are
   checked by the caller. Keep `unsafe` only for the operations
   that genuinely need it (raw pointer arithmetic on a mapped
   structure, a volatile access), and confine it to the smallest
   block that needs it, with a `SAFETY` comment saying why it is
   sound. A function that stays `unsafe extern "C"` end to end
   has not been cleaned up.

7. **Add tests as you go.** The translation is not done until
   there is a test that exercises it. Prefer a host test in the
   same file (as the pipes port did for `qio` and `devpipe`),
   and a kernel `Fake` test where the code touches a syscall.
   A test that only checks the happy path is not enough: cover
   the error the C code returns, and the boundary the C code
   checks.

8. **Verify.** `cargo xtask test`, `cargo xtask dist`, and
   `cargo xtask clippy --arch x86-64`, `--arch aarch64`,
   `--arch riscv64` must all be clean. The changed lines must
   be `cargo fmt`-clean; the pre-existing `fmt --check` drift
   across untouched files is not yours to fix.

## What not to do

- Do not commit c2rust's output verbatim. It is a draft.
- Do not keep the `#![allow(...)]`. It hides exactly the
  lints that say what is still C-shaped.
- Do not translate a file that has no Plan 9 C behind it. New
  logic (the shell's pipeline wiring, a test) is hand-written.
- Do not translate the whole tree at once. One subsystem per
  branch, one file at a time, each verified before the next.
- Do not let the translation invent a second copy of a type
  r9 already has. That is the most common way a c2rust pass
  quietly forks the codebase.

## When c2rust is the wrong tool

If the headers won't resolve and stubs would have to declare
more than the file uses, or if the file is mostly Plan 9
plumbing that r9 already has in another form, hand-write it.
Say so in the commit or the report, with the reason, rather
  than forcing a translation that is more stub than source.
