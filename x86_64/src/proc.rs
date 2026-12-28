use crate::dat::Gdt;
pub use crate::dat::Label;
use core::arch::naked_asm;
use port::dat::UserRegs;

pub(crate) const USER_CS: u16 = Gdt::utextsel() | 3;
pub(crate) const USER_SS: u16 = Gdt::udatasel() | 3;

/// Enter a new program with the portable exec arguments. The Rust C entry
/// point expects argc and argv in RDI/RSI and RSP equal to 8 modulo 16.
///
/// # Safety
/// Kernel GS and the trusted syscall/trap stack must be installed. The
/// current root must map the program and its user stack, including the
/// writable word below the 16-byte-aligned `regs.sp` and any argv data.
/// This discards the current kernel continuation; the caller must leave
/// no locks or other resources on that stack that need dropping.
pub(crate) unsafe fn enter_user(regs: UserRegs) -> ! {
    assert!(regs.sp.is_multiple_of(16));
    // SAFETY: the caller owns the active mappings and trusted entry state.
    unsafe { enter_frame(regs.pc, regs.sp, regs.argc, regs.argv) }
}

#[unsafe(naked)]
unsafe extern "C" fn enter_frame(_pc: usize, _sp: usize, _argc: usize, _argv: usize) -> ! {
    naked_asm!(
        r#"
            // Simulate a call to the non-returning user entry point.
            subq $8, %rsi
            movq $0, (%rsi)
            pushq ${ss}
            pushq %rsi
            // Keep IF clear until x86-64 has a userspace scheduler.
            pushq $2
            pushq ${cs}
            pushq %rdi

            movq %rdx, %rdi
            movq %rcx, %rsi
            xorl %eax, %eax
            xorl %ebx, %ebx
            xorl %ecx, %ecx
            xorl %edx, %edx
            xorl %ebp, %ebp
            xorl %r8d, %r8d
            xorl %r9d, %r9d
            xorl %r10d, %r10d
            xorl %r11d, %r11d
            xorl %r12d, %r12d
            xorl %r13d, %r13d
            xorl %r14d, %r14d
            xorl %r15d, %r15d
            swapgs
            iretq
        "#,
        ss = const USER_SS,
        cs = const USER_CS,
        options(att_syntax)
    );
}

/// Switch between trusted kernel stacks without borrowing the saved label
/// across the suspension.
///
/// # Safety
/// `save` must be writable and `next` readable. Both must remain alive while
/// used by their contexts. The next stack must have space for its return PC.
#[unsafe(naked)]
pub unsafe extern "C" fn swtch(save: *mut Label, next: *const Label) {
    naked_asm!(
        r#"
            movq (%rsp), %rax
            movq %rax, 0(%rdi)
            movq %rsp, 8(%rdi)
            movq %rbp, 16(%rdi)
            movq %rbx, 24(%rdi)
            movq %r12, 32(%rdi)
            movq %r13, 40(%rdi)
            movq %r14, 48(%rdi)
            movq %r15, 56(%rdi)

            movq 0(%rsi), %rax
            movq 8(%rsi), %rsp
            movq 16(%rsi), %rbp
            movq 24(%rsi), %rbx
            movq 32(%rsi), %r12
            movq 40(%rsi), %r13
            movq 48(%rsi), %r14
            movq 56(%rsi), %r15
            movq %rax, (%rsp)
            xorl %eax, %eax
            ret"#,
        options(att_syntax)
    );
}
