// r9 shim (#209, epic #88/#131): the pre-region LibGC state, and
// nothing more. NOT upstream code — upstream defines these in
// Libraries/LibGC/BlockAllocator.cpp and HeapBlock.cpp at the pin
// (0c23a87c218d70221dbcd3380a990470c8609e74), which are not
// vendored yet because they link LibCore::System
// reserve_address_space, AK::Mutex and libgc_rust (RustFFI).
// See provenance/GAPS.md for the full list.
//
// What is implemented here is exactly the state upstream itself
// has before the heap region is reserved:
//   - js_heap_region_base starts at 0 (BlockAllocator.cpp:21).
//   - HeapRegionBaseCopyRegistration links itself into the
//     process-wide list and fills its copy if a base already
//     exists (HeapRegion::register_base_copy). Upstream guards
//     the list with AK::Mutex; AK::Mutex is not vendored and r9
//     user threads do not exist yet (#143), so this list is
//     single-threaded, like the rest of akhello. The publish
//     step (HeapRegion::publish_base, walking this list when a
//     real 32 GiB region is reserved) is Dot's #210; until then
//     no base is ever published and every copy stays 0.
//   - gc_card_table is null. Upstream it is
//     FFI::rust_gc_card_table() (HeapBlock.cpp), a table of
//     HEAP_REGION_SIZE >> CARD_SHIFT bytes owned by libgc_rust.
//     A smaller fake table would let Member's write barrier
//     write out of bounds, so there is no table at all:
//     Member assignment (the write barrier) is unsupported
//     and must never be called before the real region/card
//     table exist (#210). Calling it is undefined behaviour,
//     not a guaranteed trap — gc_card_table + offset could
//     write anywhere — so nothing may rely on it failing.
//
// Consequence, stated plainly: compressed pointers are 32-bit
// offsets into a 32 GiB region that does not exist yet, and r9
// guest stack addresses are outside any such region, so a
// Member round-trip over a real object truncates (proved by
// this slice's first CI run). akhello therefore proves the
// Ptr/Ref/Cell surface and upstream encoding arithmetic at a
// synthetic in-region offset, never dereferenced. That is not
// a heap region, not allocation and not collection.
//
// This shim is isolated to the akhello guest fixture: it is
// linked into no production binary and no collector, and
// nothing outside that fixture may link it until #210
// supplies the real region and card table.
//
// gc_cell_identity_hash is the one CAPI symbol the vendored
// headers reference inline (GC::identity_hash slow path, only
// for a cell whose "moved" bit is set). No collector exists to
// move a cell, so reaching it is a bug; it aborts rather than
// fabricating a hash. Upstream defines it in CAPI.cpp.
// — Muse (ok machina)
#include <AK/Types.h>
#include <LibGC/CAPI.h>
#include <LibGC/HeapRegion.h>
#include <stdio.h>
#include <stdlib.h>

extern "C" {
GC_API FlatPtr js_heap_region_base = 0;
GC_API u8* const gc_card_table = nullptr;

GC_API uint32_t gc_cell_identity_hash(GCCell const*)
{
    fputs("libgc_shim: gc_cell_identity_hash reached with no collector "
          "(moved cell impossible pre-region, #209/#210)\n",
        stderr);
    abort();
}
}

namespace GC {
namespace {

// Constant-initialized like upstream's s_base_copies: static
// initialization registers copies before this TU's dynamic
// initialization could run.
constinit HeapRegionBaseCopyRegistration* s_base_copies { nullptr };

} // namespace

HeapRegionBaseCopyRegistration::HeapRegionBaseCopyRegistration(FlatPtr& copy)
    : m_copy(&copy)
{
    m_next = s_base_copies;
    s_base_copies = this;
    if (js_heap_region_base)
        *m_copy = js_heap_region_base;
}

} // namespace GC
