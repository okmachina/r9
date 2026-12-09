//! Temporary physical frame access through the BSP boot mapping region.

use crate::dat::Mach;
use core::{arch::asm, ptr};
use port::mem::{PAGE_SIZE_4K, PhysAddr};

const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const NO_EXECUTE: u64 = 1 << 63;
// node0 wires the mapping region through entries [509, 511, 511].
// Use only leaf zero, and leave the rest of the region untouched.
const SLOT: usize = 0xffff_0000_0000_0000 | 509 << 39 | 511 << 30 | 511 << 21;

/// Map a frame for the duration of a callback without changing its contents.
///
/// # Safety
/// Only the BSP may use the active node0 mapping region, with interrupts
/// masked and no other code using the slot. The frame must be ordinary RAM
/// the caller may access for the entire callback. Any mutable access must
/// be exclusive, including with respect to other virtual mappings.
/// The callback must not retain the pointer, reuse the slot, or switch roots.
pub(crate) unsafe fn with_frame<T>(
    mach: &mut Mach,
    frame: PhysAddr,
    access: impl FnOnce(*mut u8) -> T,
) -> T {
    assert!(frame.is_multiple_of(PAGE_SIZE_4K as u64));
    let entry = mach.boot_mapping_leaf() as *mut u64;
    let addr = ptr::with_exposed_provenance_mut::<u8>(SLOT);
    // SAFETY: the caller has exclusive use of this supervisor slot.
    unsafe {
        assert_eq!(entry.read_volatile(), 0);
        entry.write_volatile(frame.addr() | PRESENT | WRITABLE | NO_EXECUTE);
        asm!("invlpg [{0}]", in(reg) addr, options(nostack, preserves_flags));
    }
    let value = access(addr);
    // SAFETY: the callback has ended and will not use this address again.
    unsafe {
        entry.write_volatile(0);
        asm!("invlpg [{0}]", in(reg) addr, options(nostack, preserves_flags));
    }
    value
}
