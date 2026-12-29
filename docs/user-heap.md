# One native user heap for Rust, C and C++ (#137, #146)

The previous user libc allocator grew brk for every allocation and never
reclaimed anything. A real browser cannot use that heap, nor can it link a
second allocator that separately manages brk.

## Provenance and cleanup (C2RUST.md)

Original Plan 9 source, `plan9foundation/plan9` commit
`ed1a9c21e3297d7497a48053d33683375c75fbb4`:
`sys/src/libc/port/pool.c` and `sys/src/libc/port/malloc.c`, with real
`386/include/u.h`, `sys/include/libc.h`, `pool.h`, `tos.h`.
C2Rust 0.22.1 / LLVM/Clang 18.1.8, Rust 1.79.0, i386 target, using the
real compilation database. In scratch, the repo libclang anonymous
member fixer was permitted to fix declarations in the C source itself
(three `Bhdr` embeds); whitespace was inserted between the two hex
tokens ending in E and their following +1, and the Plan 9 compiler
intrinsic `USED(...)` adapted to a C macro. Both actual source files
parsed with no Clang errors (original C warnings) and translated:

- pool.rs: 2,023 lines, SHA256
  `35372cd1d9643bcc03946d6dbc79b5a8d595c81a1f311da32de4e5637a03b7c8`.
- malloc.rs: 623 lines, SHA256
  `14a4804fa64da3961bc6476d5edb74984702961f72491dbd7ee913daa7129077`.

No raw translation is committed. Following the cleanup steps, native
`user/libc/src/heap.rs` adapts `dsize2bsize`, `poolnewarena`,
`poolallocl`, `trim`, `blockmerge`, `poolfreel`, `poolallocalignl`
and `poolreallocl`: aligned block sizing, growth, best-fit selection,
splitting, adjacent free-neighbour coalescing and realloc failure
preserving old storage. The source's tree of free-size lists, separate
arena list and boundary tags become one intrusive address-ordered
free list; searching it for best-fit and coalescing its consecutive
neighbours avoids separate allocations or tail metadata. The requested
size and pointer to the block header replace the original tracing
and size-tag machinery; no moving compaction or debugging mode is
implemented. Address calculations check size/alignment overflow before
growth, use native usize/NonNull, and confine raw metadata access to
the unsafe ownership boundaries.

## Native API and invariant

`UserHeap` mediates Rust GlobalAlloc, the C ABI `malloc`, `calloc`,
`free`, `realloc`, `aligned_alloc`, and (since #146) C++
`operator new`/`new[]`/`delete`/`delete[]` in all sized, aligned and
nothrow forms, which forward to `malloc`/`aligned_alloc`/`free` in
`tools/ladybird/cxx_runtime.cpp`. Exceptions are off: a failed
throwing `operator new` aborts with a message, the nothrow forms
return nullptr. There is one startup as well as one heap: r9-libc's
`_start` calls the C++ runtime's weak `r9_cxx_init`/`r9_cxx_fini`
hooks around `main` when that runtime is linked. All share one serialized brk and
intrusive reclaiming heap. Host tests run with a fixed fake arena, not
the host's allocation API. Region ownership is exclusive; free entries
are sorted and disjoint; all sizes and header addresses are aligned.
Free checks both adjacent neighbours and merges only contiguous
regions. Allocation never uses itself for metadata. C objects use
16-byte fundamental alignment; explicit aligned allocation checks
nonzero power-of-two alignment and size divisibility. Zero-sized
malloc/calloc returns a distinct minimum allocation on success.
`free(NULL)` does nothing; `realloc(NULL,n)` allocates, and r9 follows
Plan 9's explicit free-and-null behavior for `realloc(p,0)`. Failed
realloc preserves the old block, copying only the previous requested
size on success. Checked overflow/failure returns ENOMEM, bad aligned
allocation EINVAL. Arbitrary or double-free pointers are invalid
caller behavior, as in C and Rust; no hardened invalid-pointer detector
is claimed.

Explicit native sbrk regions are serialized but not donated to the
heap. Public brk cannot shrink through heap-owned memory. Raw
`brk_` is the low-level syscall (callers must not invalidate the heap).
The lock prevents competing allocator updates; this does not establish
a production pthread/TLS or multithreaded fork ABI. The heap returns
free space to its own pool, not to the kernel; no compaction, bins,
performance tuning or high-performance production allocator is claimed.

## Tests

Host unit tests exercise alignment up to page size, split/reuse,
adjacent arenas and both free neighbours, allocation failure preserving
a live block, zero size, and deterministic repeated fragmentation
and payload preservation. AArch64 actual C++ fixture links only the
native static archive, exercises C/C++ and Rust cross-release and
reuse, calloc/overflow, realloc preservation on failure, page alignment,
and repeated splits and coalesces. A fixture-only feature calls Rust's
GlobalAlloc across the C boundary. CI requires its exact success
marker before the existing C ABI guest exit, full shell transcript
and deterministic external networking. Since #146 the aarch64
`cxxhello` guest program also runs the production C++ runtime on
this heap under the same `_start`: a global constructor allocates
before `main`, and exact-address cross-reuse is asserted both ways
(`operator new` → C `free` → `malloc`, `malloc` → sized
`operator delete`, array and aligned forms) before the existing
vector/string_view transcript; `cabismoke` links the same production
operators instead of fixture ones.
