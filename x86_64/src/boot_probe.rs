//! One built-in ring-3 task, until x86-64 can load a normal user program.

use crate::dat::{Gdt, PTable, Page};
use core::arch::{asm, global_asm};

const PAGE_SIZE: usize = 4096;
const TEXT: usize = 0x10000;
const STACK: usize = 0x20000;

pub(crate) const USER_CS: u16 = Gdt::utextsel() | 3;
pub(crate) const USER_SS: u16 = Gdt::udatasel() | 3;

global_asm!(
    r#"
    .pushsection .rodata
    .global r9_user_probe_start, r9_user_probe_end
r9_user_probe_start:
    // This code has only local branches and needs no relocations.
    movw %cs, %ax
    andl $3, %eax
    cmpl $3, %eax
    jne 1f
    movl $0x7239, %ebx
    pushq %rbx
    movl ${sysr1}, %eax
    syscall
    testq %rax, %rax
    jne 1f
    popq %rdx
    cmpq $0x7239, %rbx
    jne 1f
    cmpq %rbx, %rdx
    jne 1f
    movw %cs, %ax
    andl $3, %eax
    cmpl $3, %eax
    jne 1f

    // Reaching this second syscall proves execution resumed in ring 3.
    xorl %edi, %edi
    movl ${exits}, %eax
    syscall
1:
    ud2
r9_user_probe_end:
    .popsection
    "#,
    sysr1 = const sys::SYSR1,
    exits = const sys::EXITS,
    options(att_syntax)
);

unsafe extern "C" {
    static r9_user_probe_start: u8;
    static r9_user_probe_end: u8;
}

/// Install two user leaves in a new low-half branch, before switching
/// away from the early identity mapping. The kernel half is unchanged.
///
/// # Safety
/// `frames` points to five consecutive zeroed pages reserved for this
/// probe. They and `pml4` are currently identity-mapped.
pub(crate) unsafe fn map(frames: *mut Page, pml4: &mut PTable) {
    const P: u64 = 1;
    const RW: u64 = 1 << 1;
    const U: u64 = 1 << 2;
    const NX: u64 = 1 << 63;
    const USER_TABLE: u64 = P | RW | U;

    let start = &raw const r9_user_probe_start;
    let end = &raw const r9_user_probe_end;
    let len = end.addr() - start.addr();
    assert!(len != 0 && len <= PAGE_SIZE);
    assert_eq!(pml4.array_mut()[0], 0);

    // SAFETY: the bootstrap reserved and zeroed these five identity-mapped
    // pages. Their pointer addresses are the physical frame addresses.
    unsafe {
        let l3 = &mut *frames.cast::<PTable>();
        let l2 = &mut *frames.add(1).cast::<PTable>();
        let l1 = &mut *frames.add(2).cast::<PTable>();
        let text = frames.add(3).cast::<u8>();
        let stack = frames.add(4);

        core::ptr::copy_nonoverlapping(start, text, len);
        l1.array_mut()[TEXT / PAGE_SIZE] = text.addr() as u64 | P | U;
        l1.array_mut()[STACK / PAGE_SIZE] = stack.addr() as u64 | NX | P | RW | U;
        l2.array_mut()[0] = l1 as *mut PTable as u64 | USER_TABLE;
        l3.array_mut()[0] = l2 as *mut PTable as u64 | USER_TABLE;
        pml4.array_mut()[0] = l3 as *mut PTable as u64 | USER_TABLE;
    }
}

/// # Safety
/// The boot probe pages, per-CPU state and SYSCALL MSRs must be installed.
/// This abandons the bootstrap stack and never returns to the caller.
pub(crate) unsafe fn run() -> ! {
    // SAFETY: node0 mapped the two user pages above, and Mach::init
    // installed the selectors, TSS and per-CPU syscall stack. Keep
    // interrupts disabled until x86-64 has a userspace scheduler.
    unsafe {
        asm!(
            "cli",
            "push {ss}",
            "push {sp}",
            "push 2",
            "push {cs}",
            "push {ip}",
            "swapgs",
            "iretq",
            ss = const USER_SS,
            sp = const STACK + PAGE_SIZE,
            cs = const USER_CS,
            ip = const TEXT,
            options(noreturn)
        )
    }
}

pub(crate) fn finish() -> ! {
    crate::println!("x86-64 userspace: SYSR1 round trip passed");
    loop {
        // SAFETY: SYSCALL masked interrupts. This one-shot boot task
        // has exited and there is no scheduler to return to yet.
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}
