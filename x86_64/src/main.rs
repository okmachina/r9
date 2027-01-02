#![cfg_attr(not(test), feature(alloc_error_handler))]
#![feature(fn_align)]
#![cfg_attr(not(any(test)), no_std)]
#![cfg_attr(not(test), no_main)]
#![allow(clippy::upper_case_acronyms)]
#![forbid(unsafe_op_in_unsafe_fn)]

mod allocator;
mod boot_mapping;
mod boot_memory;
mod boot_probe;
mod console;
mod cpu;
mod dat;
#[cfg(any(test, feature = "input-smoke"))]
mod i8042;
mod node0;
mod pio;
mod proc;
mod syscall;
mod trap;
mod uart16550;
mod user_tables;
mod vsvm;

use proc::{Label, swtch};

#[cfg(not(test))]
core::arch::global_asm!(include_str!("l.S"), options(att_syntax));

use port::println;

static mut THRSTACK: [u64; 1024] = [0; 1024];
static mut CTX: u64 = 0;
static mut THR: u64 = 0;

fn jumpback() {
    println!("in a thread");
    unsafe {
        let thr = THR as *mut Label;
        let ctx = CTX as *const Label;
        swtch(thr, ctx);
    }
}

#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn main(mach: &mut dat::Mach) {
    unsafe {
        vsvm::init(mach);
    }
    syscall::init();
    let x = trap::splhi();
    console::init();
    println!();
    println!("r9 from the Internet");
    // SAFETY: vsvm::init installed kernel GS on this CPU.
    let current_mach = unsafe { dat::Mach::current_address() };
    assert_eq!(current_mach, core::ptr::from_mut(mach).addr());
    println!("x86-64 boot: CPU-local Mach verified");
    port::allocator::check_unlink();
    println!("quickfit misc unlink regression: ok");
    boot_memory::check_allocator();
    #[cfg(all(feature = "input-smoke", not(test)))]
    i8042::smoke();
    // SAFETY: this is the bootstrap CPU on the node0 tables, with IRQs masked.
    let probe_space = unsafe { boot_probe::install(mach) };
    println!("looping now");
    let mut ctx = Label::new();
    let mut thr = Label::new();
    thr.pc = jumpback as *const () as usize as u64;
    unsafe {
        thr.sp = &mut THRSTACK[1023] as *mut _ as u64;
        CTX = (&raw mut ctx).expose_provenance() as u64;
        THR = (&raw mut thr).expose_provenance() as u64;
        swtch(&raw mut ctx, &raw const thr);
    }
    println!("came out the other side of a context switch");
    trap::splx(x);
    unsafe { core::arch::asm!("int3") };
    println!("returned from breakpoint trap");
    // SAFETY: install prepared this root, and we initialised
    // the Mach state and SYSCALL entry before running the boot checks.
    unsafe { boot_probe::run(mach, probe_space) };
    println!("x86-64 userspace: resumed original kernel context");
    loop {
        // SAFETY: the BSP has completed its boot checks and can idle.
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

mod runtime;
