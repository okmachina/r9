// Code in this module should only be called before the MMU is enabled.

mod util;
mod vminit;

/// Called once from l.S, at EL1 with the MMU off, after the BSS is cleared.
/// It sets up the early UART, then builds the initial page tables.
#[unsafe(no_mangle)]
pub extern "C" fn pre_mmu_init(dtb_pa: u64, seed: &mut [u8; 32]) {
    util::init_early_uart_rpi4();
    // Show we've got this far
    util::init_early_uart_putc(b'.');
    // The firmware DTB resides in writable RAM before the MMU is enabled.
    // End its immutable borrow before consuming the handoff in-place.
    let len = unsafe { port::fdt::DeviceTree::from_usize(dtb_pa as usize).unwrap().size() };
    let data = unsafe { core::slice::from_raw_parts_mut(dtb_pa as *mut u8, len) };
    port::fdt::DeviceTree::take_rng_seed(data, seed);
    vminit::init_vm(dtb_pa);
}
