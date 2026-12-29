// The C++ consumer uses the genuine LibGC cbindgen header produced by
// the pinned Rust crate's original build.rs. No collector declarations
// are re-created in the r9 fixture.
#include <LibGC/RustFFI.h>
#include <stdio.h>
#include <stdlib.h>

extern "C" size_t r9_gc_probe_reserve(size_t size);
extern "C" bool r9_gc_probe_descriptor_layout(size_t size, size_t align, size_t heap,
    size_t marked, size_t allocated, size_t run_blocks);

namespace {
void expect(bool ok, char const* message)
{
    if (!ok) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}
}

void r9_gc_generated_ffi_probe()
{
    using namespace GC::FFI;
    // Reservation policy from upstream HeapRegion.h / BlockAllocator.cpp.
    // The real C++ publisher and its registered base copies are not yet
    // linked. This tests the generated ABI against the native Rust pool.
    constexpr size_t region = 32ull << 30;
    constexpr size_t low_guard = 4ull << 30;
    constexpr size_t high_guard = 2ull << 20;
    constexpr size_t chunk = CHUNK_SIZE;
    static_assert(BLOCK_SIZE == 16 * 1024);
    static_assert(CARD_SHIFT == 9);

    expect(r9_gc_probe_descriptor_layout(sizeof(BlockDescriptor), alignof(BlockDescriptor),
               offsetof(BlockDescriptor, heap), offsetof(BlockDescriptor, marked),
               offsetof(BlockDescriptor, allocated), offsetof(BlockDescriptor, run_blocks_or_head_distance)),
        "GC FFI descriptor layout");

    auto reservation = r9_gc_probe_reserve(2 * region);
    expect(reservation != 0, "GC FFI reservation");
    auto base = (reservation + region - 1) & ~(region - 1);
    expect(base >= reservation && base + region <= reservation + 2 * region,
        "GC FFI aligned region");
    expect(rust_gc_address_space_size() >= base + region, "GC FFI address space");
    auto* descriptors = rust_gc_block_descriptor_table(region);
    volatile auto* cards = rust_gc_card_table();
    expect(descriptors && cards, "GC FFI metadata tables");
    rust_gc_heap_region_init(reinterpret_cast<uint8_t*>(base), low_guard,
        region - high_guard - chunk);

    auto* pool = rust_gc_block_pool_create();
    expect(pool != nullptr, "GC FFI create pool");
    auto* block = rust_gc_block_pool_allocate_block(pool);
    expect(reinterpret_cast<size_t>(block) == base + low_guard, "GC FFI first block");
    auto* next = rust_gc_block_pool_allocate_block(pool);
    expect(reinterpret_cast<size_t>(next) == reinterpret_cast<size_t>(block) + BLOCK_SIZE,
        "GC FFI next block");
    expect(rust_gc_heap_region_committed_end() == base + low_guard + chunk,
        "GC FFI commit end");

    auto index = low_guard / BLOCK_SIZE;
    expect(descriptors[index].heap == nullptr && descriptors[index + 1].heap == nullptr,
        "GC FFI fresh descriptors");
    auto card = low_guard >> CARD_SHIFT;
    auto next_card = (low_guard + BLOCK_SIZE) >> CARD_SHIFT;
    expect(cards[card] == 0 && cards[next_card] == 0, "GC FFI fresh cards");
    cards[card] = 1;
    expect(cards[card] == 1 && cards[next_card] == 0, "GC FFI card isolation");
    volatile auto* first_bytes = block;
    volatile auto* next_bytes = next;
    first_bytes[0] = 0x51;
    next_bytes[0] = 0x62;
    expect(first_bytes[0] == 0x51 && next_bytes[0] == 0x62, "GC FFI separate blocks");

    rust_gc_block_pool_destroy(pool);
    // Region remains reserved for the process lifetime as in upstream.
    puts("r9 actual LibGC Rust/C++ generated FFI: descriptor, pool and card table ok");
}
