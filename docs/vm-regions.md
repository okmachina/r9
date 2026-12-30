# Private user virtual memory regions

The first region operations are native r9 extensions for the real upstream
Ladybird `AK/Rust` guarded-region backend (#181), not POSIX mmap or shared
segments. They use the existing `ProcArch`/MMU and physical page allocator.

| Native operation | Contract |
| --- | --- |
| `vmreserve(len)` | Choose a page-aligned empty interval below the stack guard, above the current bss. Reserve metadata only, return address or -1. |
| `vmcommit(addr,len)` | Map a wholly uncommitted subrange of a single reservation as zeroed read/write non-executable memory. Fail without changing the mapping on overlap/allocation failure. |
| `vmdecommit(addr,len)` | Unmap/free committed intersections within a reservation (holes remain holes). Keep the address range reserved. Later commit yields new zeroed pages. |
| `vmrelease(addr,len)` | Release exactly a complete reservation, freeing only its committed pages without allocating metadata. Partial release is invalid. |

Inputs must be page-aligned, nonempty, non-overflowing. The kernel bounds
reservation and mapped-run metadata (64 reservations, 256 total user segment
runs); adjacent commits within one reservation coalesce. Reserved holes
remain inaccessible, not zero-backed demand pages. `brk_` cannot extend
into a reservation. Commit never creates writable-executable memory; this
slice does not add JIT permission transitions or shared mappings. Private
fork copies committed pages and reservation metadata, preserving independent
state; exec discards both and exit releases mapped pages through the existing
PMMU lifecycle. While an `RFMEM` sibling shares the address space (#143),
all four operations — like brk and ordinary copy-fork — fail with EINUSE:
the layout is immutable until the last sibling execs or exits, because
each sibling's reservation/segment metadata is a snapshot.

## From Plan 9 C

The implementation follows the original [Plan 9 segment.c](https://github.com/plan9foundation/plan9/blob/ed1a9c21e3297d7497a48053d33683375c75fbb4/sys/src/9/port/segment.c)
`segattach` top-down hole search, `isoverlap`, `ibrk`, `mfreeseg`, `newseg`,
`putseg`, and the original [sysproc.c](https://github.com/plan9foundation/plan9/blob/ed1a9c21e3297d7497a48053d33683375c75fbb4/sys/src/9/port/sysproc.c)
segment syscalls. These were actually translated with C2Rust 0.22.1 after
fetching the pinned real 386/pc/portable headers (including the original
function bodies), using the repository's `fix-anon-refs.py` to repair Plan 9
anonymous type-member extensions and clang 18 for parsing. The isolated
`newseg`, `putseg`, `ibrk`, `mfreeseg`, `isoverlap`, `segattach`, `syssegbrk`,
`syssegattach`, `syssegdetach`, `syssegfree`, and `sysbrk_` all transpiled;
`dupseg` alone hit a C2Rust translator assertion, and r9 retains its already
implemented private fork copying rather than replacing it. Raw translation
output is not committed, in accordance with C2RUST.md.

Plan 9's original hole search starts at the highest candidate beneath the
stack and descends past colliding segments. The Rust adaptation uses checked
arithmetic and full half-open interval overlap (including enclosing ranges),
separates reservations from actual mapped runs, uses existing zeroed-page
allocation and page-table rollback, handles physical allocation and metadata
failure without leaving an inconsistent mapping, and keeps sparse release
proportional to actual committed runs. Empty AArch64 intermediate page tables
are reclaimed on decommit/release and on incomplete mapping failure; a boot
regression checks sparse map/unmap returns the physical allocator to its
previous usage without touching sibling mappings. It is not an incompatible imitation
of the original named/global segment API: syscall numbers 54–57 explicitly
name the new private operations.

`cargo xtask test` exercises range arithmetic, metadata bounds, overlap and
split/coalesce logic. The existing AArch64 smoke runs a real guest
`fixture vm-regression`: reserve and actual access fault, checked overlap,
commit/decommit/recommit zeroing, sparse reservation and OOM rejection,
private fork independence, exec reset, full release and virtual address reuse.
