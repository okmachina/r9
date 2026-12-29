// Proof of the actual upstream Rust GC block pool and its real card table.
// No C++ heap publication or garbage collection is claimed here.
use libgc_rust::{
    rust_gc_block_descriptor_table, rust_gc_block_pool_allocate_block, rust_gc_block_pool_create,
    rust_gc_block_pool_destroy, rust_gc_card_table, rust_gc_heap_region_committed_end,
    rust_gc_heap_region_init,
};

const REGION: usize = 32 << 30;
const LOW_GUARD: usize = 4 << 30;
const HIGH_GUARD: usize = 2 << 20;
const CHUNK: usize = 2 << 20;
const BLOCK: usize = 16 << 10;
const CARD_SHIFT: usize = 9;

fn expect_guard_fault(address: usize) {
    let pid = r9_native::fork();
    assert!(pid >= 0);
    if pid == 0 {
        // Deliberately trigger a guest read fault; no invalid Rust reference.
        unsafe {
            core::arch::asm!("ldrb w8, [{address}]", address = in(reg) address, out("w8") _, options(nostack, readonly, preserves_flags));
        }
        r9_native::exits("GC guard was readable");
    }
    let waited = r9_native::wait().expect("GC guard child wait");
    assert_eq!(waited.pid, pid);
    assert_eq!(
        waited.msg(),
        format!("stdak {pid}: sys: trap: fault read va={address:#x}").as_bytes()
    );
}

pub fn gc_region_probe() {
    // Match the upstream 2x reservation and alignment. r9 currently only
    // releases whole reservations, so the unused padding stays inaccessible.
    let reservation = usize::try_from(r9_native::vmreserve(2 * REGION)).unwrap();
    assert_ne!(reservation, 0);
    let base = reservation.next_multiple_of(REGION);
    assert!(base >= reservation && base + REGION <= reservation + 2 * REGION);
    assert_eq!(base % REGION, 0);
    let descriptors = rust_gc_block_descriptor_table(REGION);
    let cards = rust_gc_card_table();
    assert!(!descriptors.is_null() && !cards.is_null());
    rust_gc_heap_region_init(
        core::ptr::with_exposed_provenance_mut(base),
        LOW_GUARD,
        REGION - HIGH_GUARD - CHUNK,
    );
    let pool = rust_gc_block_pool_create();
    assert!(!pool.is_null());
    let mut first = 0;
    // Cross a real 2 MiB chunk boundary; the actual GC commits sparse
    // descriptor/card metadata for each chunk as it hands out blocks.
    for i in 0..=CHUNK / BLOCK {
        // SAFETY: actual upstream pool is live.
        let block = unsafe { rust_gc_block_pool_allocate_block(pool) };
        assert!(!block.is_null());
        let address = block.expose_provenance();
        assert_eq!(address, base + LOW_GUARD + i * BLOCK);
        let card = (address - base) >> CARD_SHIFT;
        assert!(card < REGION >> CARD_SHIFT);
        // SAFETY: this block and its card were committed by the actual pool.
        unsafe {
            assert_eq!(block.read_volatile(), 0);
            block.write_volatile(0x5a);
            assert_eq!(block.read_volatile(), 0x5a);
            assert_eq!(cards.add(card).read_volatile(), 0);
            cards.add(card).write_volatile(1);
            assert_eq!(cards.add(card).read_volatile(), 1);
            if i == 0 {
                first = card;
            }
            assert_eq!(cards.add(first).read_volatile(), 1);
        }
    }
    assert_eq!(rust_gc_heap_region_committed_end(), base + LOW_GUARD + 2 * CHUNK);
    // Neither the low nor the high guard becomes committed as chunks grow.
    expect_guard_fault(base + LOW_GUARD - 1);
    expect_guard_fault(base + REGION - HIGH_GUARD);

    // SAFETY: no further use of the pool. This short-lived fixture leaves
    // the process-wide region reserved until process teardown, like upstream.
    unsafe { rust_gc_block_pool_destroy(pool) };
    println!(
        "r9 actual LibGC Rust: aligned 32 GiB sparse region, protected guards, block pool and real card table ok"
    );
}
