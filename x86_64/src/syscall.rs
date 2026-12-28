//! Syscall support code.

use crate::boot_probe;
use crate::cpu;
use crate::dat;
use crate::proc;
use crate::vsvm;

use core::arch::naked_asm;

const _: () = assert!(core::mem::size_of::<dat::Ureg>().is_multiple_of(16));

pub(crate) fn init() {
    const MSR_STAR: u32 = 0xc000_0081;
    const MSR_LSTAR: u32 = 0xc000_0082;
    const MSR_FMASK: u32 = 0xc000_0084;
    unsafe {
        cpu::wrmsr(MSR_LSTAR, entry as *const () as usize as u64);
        cpu::wrmsr(MSR_STAR, vsvm::Gdt::star());
        cpu::wrmsr(MSR_FMASK, cpu::fmask());
    }
}

extern "C" fn dispatch(sysno: u64, arg0: u64) -> i64 {
    // Only the two calls required by the built-in probe are wired up.
    match (sysno, arg0) {
        (sys::SYSR1, _) => 0,
        (sys::EXITS, 0) => boot_probe::finish(),
        _ => -1,
    }
}

/// This is the system call entry handler, that is invoked by
/// the execution of the `SYSCALL` instruction.
///
/// On entry:
///  - The user %rip is in %rcx (hardware)
///  - The user %rflags is in %r11 (hardware)
///  - System call number is in %rax (software convention)
///  - Up to 6 system call arguments are passed in %rdi, %rsi,
///    %rdx, %r10, %r8, and %r9, respectively.
///
/// None of the other general purpose registers are handled
/// specially.
#[unsafe(naked)]
unsafe extern "C" fn entry() {
    naked_asm!(
        r#"
        // Switch user and kernel GSBASE
        swapgs

        // Stash the user stack pointer in the Mach's
        // `scratch` field, and set the kernel stack
        // pointer, which was set by Mach::init.
        movq	%rsp, %gs:{scratch}
        movq	%gs:{stack}, %rsp

        // We construct a Ureg on the stack, but many of the
        // fields therein are not used by the system call machinery.
        // We push dummy values for them anyway.
        subq    ${frame_size}, %rsp

        movq    %rax, 0*8(%rsp)     // ureg.ax  (syscall number)
        movq    %rbx, 1*8(%rsp)     // ureg.bx
        movq    %rcx, 2*8(%rsp)     // ureg.cx  (user pc)
        movq    %rdx, 3*8(%rsp)     // ureg.dx
        movq    %rsi, 4*8(%rsp)     // ureg.si
        movq    %rdi, 5*8(%rsp)     // ureg.di
        movq    %rbp, 6*8(%rsp)     // ureg.bp
        movq    %r8, 7*8(%rsp)      // ureg.r8
        movq    %r9, 8*8(%rsp)      // ureg.r9
        movq    %r10, 9*8(%rsp)     // ureg.r10
        movq    %r11, 10*8(%rsp)    // ureg.r11 (user flags)
        movq    %r12, 11*8(%rsp)    // ureg.r12
        movq    %r13, 12*8(%rsp)    // ureg.r13
        movq    %r14, 13*8(%rsp)    // ureg.r14
        movq    %r15, 14*8(%rsp)    // ureg.r15
        // Save the x86 segmentation registers. Uses %rbx
        // as a scratch register, so we do this after we've
        // saved the GP registers.  Note that the 32-bit
        // `movl` zero-extends the segmentation register and
        // clears the upper bits of %rdi.  We use this
        // because the result has a denser encoding than
        // other instruction sequences.
        movl	%ds, %ebx
        movq	%rbx, 15*8(%rsp)    // ureg.ds
        movl	%es, %ebx
        movq	%rbx, 16*8(%rsp)    // ureg.es
        movl	%fs, %ebx
        movq	%rbx, 17*8(%rsp)    // ureg.fs
        // %gs is special due to SWAPGS
        movq	$0, 18*8(%rsp)      // ureg.gs

        movq    $0, 19*8(%rsp)      // ureg.trapno
        movq    $0, 20*8(%rsp)      // ureg.ecode
        movq    %rcx, 21*8(%rsp)    // ureg.pc

        // SYSCALL has already loaded the kernel selectors. Construct the
        // ring-3 IRET frame from known selectors and the saved user state.
        movq    ${user_cs}, 22*8(%rsp)
        movq    %r11, 23*8(%rsp)
        movq    %gs:{scratch}, %rbx
        movq    %rbx, 24*8(%rsp)
        movq    ${user_ss}, 25*8(%rsp)

        // The kernel stack top and Ureg size are both 16-byte aligned.
        movq    %rdi, %rsi          // first user argument
        movq    %rax, %rdi          // system call number
        callq   {syscall}
        jmp     {syscallret}
        "#,
        scratch = const dat::Mach::GS_SCRATCH,
        stack = const dat::Mach::GS_SYSCALL_STACK,
        frame_size = const core::mem::size_of::<dat::Ureg>(),
        user_cs = const proc::USER_CS,
        user_ss = const proc::USER_SS,
        syscall = sym dispatch,
        syscallret = sym ret,
        options(att_syntax)
    );
}

#[unsafe(naked)]
pub unsafe extern "C" fn ret() {
    naked_asm!(
        r#"
        // %rax is the return value from the system call.
        movq    1*8(%rsp), %rbx
        // %rcx is handled specially
        movq    3*8(%rsp), %rdx
        movq    4*8(%rsp), %rsi
        movq    5*8(%rsp), %rdi
        movq    6*8(%rsp), %rbp
        movq    7*8(%rsp), %r8
        movq    8*8(%rsp), %r9
        movq    9*8(%rsp), %r10
        movq    10*8(%rsp), %r11
        movq    11*8(%rsp), %r12
        movq    12*8(%rsp), %r13
        movq    13*8(%rsp), %r14
        movq    14*8(%rsp), %r15

        // IRET returns via the trusted frame, without moving RSP onto
        // the user stack at CPL0. As for SYSRET, RCX and R11 carry the
        // return PC and flags rather than their original user values.
        movq    21*8(%rsp), %rcx
        addq    $(21*8), %rsp
        swapgs
        iretq
        "#,
        options(att_syntax)
    );
}
