//! Bootstrap the shared physical allocator while the boot identity map exists.

use port::mem::PAGE_SIZE_4K;
use port::{multiboot, pagealloc, println};

const MULTIBOOT_MAGIC: u32 = 0x2bad_b002;
const MEMORY_MAP: u32 = 1 << 6;
const MODULES: u32 = 1 << 3;
const MAPPED_END: u64 = 1 << 32;
// Leave the low-memory bootstrap and the entire initial kernel mapping alone.
const RESERVED_END: u64 = 8 << 20;

#[inline]
fn boot_bytes(addr: u32, len: u32) -> bool {
    let start = u64::from(addr);
    let end = start + u64::from(len);
    start != 0
        && end <= MAPPED_END
        // Exclude the bootstrap stack and the region zeroed in l.S.
        && !(start < 0x8000 && end > 0x7000)
        && !(start < 0x20_0000 && end > 0x10_0000)
}

/// # Safety
/// The initial identity map must still be installed. If the magic matches,
/// the pointers to the info and map must have been supplied by the bootloader.
pub unsafe fn seed(info_at: u32, magic: u32) {
    const INFO_PREFIX: u32 = 52;
    const MAX_MAP_BYTES: u32 = 64 * 1024;
    if magic != MULTIBOOT_MAGIC || !boot_bytes(info_at, INFO_PREFIX) {
        return;
    }
    // SAFETY: Multiboot places this prefix in readable boot memory. We
    // have checked it is inside the identity map and not in our scratch.
    let info = unsafe {
        core::slice::from_raw_parts(
            core::ptr::with_exposed_provenance(info_at as usize),
            INFO_PREFIX as usize,
        )
    };
    let word = |offset| u32::from_le_bytes(info[offset..offset + 4].try_into().unwrap());
    let flags = word(0);
    // Modules aren't yet supported; a module may occupy otherwise usable RAM.
    if flags & MEMORY_MAP == 0 || (flags & MODULES != 0 && word(20) != 0) {
        return;
    }
    let (bytes, map_at) = (word(44), word(48));
    if bytes == 0 || bytes > MAX_MAP_BYTES || !boot_bytes(map_at, bytes) {
        return;
    }
    // SAFETY: the bootloader reports a readable map of this length, and
    // its entire span is checked against our initial mappings and scratch.
    let map = unsafe {
        core::slice::from_raw_parts(
            core::ptr::with_exposed_provenance(map_at as usize),
            bytes as usize,
        )
    };
    if let Some(ram) = multiboot::ram_window(map, RESERVED_END, MAPPED_END) {
        pagealloc::init_page_allocator_from_range(ram, core::iter::empty())
            .expect("validated boot RAM fits the physical allocator");
    }
}

pub fn check_allocator() {
    let Ok(first) = pagealloc::allocate_physpage() else {
        println!("x86-64 boot memory: no usable Multiboot RAM");
        return;
    };
    let second = pagealloc::allocate_physpage().expect("second boot RAM frame");
    for pa in [first, second] {
        assert!((RESERVED_END..MAPPED_END).contains(&pa.addr()));
        assert!(pa.is_multiple_of(PAGE_SIZE_4K as u64));
    }
    assert_ne!(first, second);
    assert_eq!(pagealloc::free_physpage(first), Ok(()));
    assert_eq!(pagealloc::free_physpage(second), Ok(()));
    println!("x86-64 boot memory: allocation round trip passed");
}
