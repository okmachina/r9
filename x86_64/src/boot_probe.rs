//! One built-in ring-3 task, until x86-64 can load a normal user program.

use crate::boot_mapping::with_frame;
use crate::dat::{KStack, Mach, PTable, Stack};
use crate::proc::{self, Label, swtch};
use crate::user_tables::{self, MapError, UserPage, UserRoot, read_cr3};
use core::arch::{asm, global_asm};
use core::ptr;
use port::dat::{Perm, UserRegs};
use port::elf::{self, Elf, Machine};
use port::mcslock::{Lock, LockNode};
use port::mem::{PAGE_SIZE_4K as PAGE_SIZE, PhysAddr};
use port::pagealloc::{allocate_physpage, free_physpage, usage_bytes};

const TEXT: usize = 0x10000;
// Force the stack to use a different level-1 table from the ELF text.
const STACK: usize = 0x20_0000;

const ARG0: &[u8; 8] = b"r9probe\0";
const ARG0_VA: usize = STACK + PAGE_SIZE - ARG0.len();
const ARGV: usize = ARG0_VA - 16;
const INITIAL_SP: usize = ARGV & !15;

global_asm!(
    r#"
    .pushsection .rodata
    .global r9_user_probe_start, r9_user_probe_end
r9_user_probe_start:
    // ELF64 ET_EXEC headers for one read-only executable load segment.
    .byte 0x7f, 0x45, 0x4c, 0x46, 2, 1, 1
    .zero 9
    .short 2, {machine}
    .long 1
    .quad {text} + (.Lentry - r9_user_probe_start)
    .quad .Lphdr - r9_user_probe_start
    .quad 0
    .long 0
    .short .Lphdr - r9_user_probe_start, .Lphdr_end - .Lphdr, 1, 0, 0, 0
.Lphdr:
    .long 1, 5
    .quad 0, {text}, {text}
    .quad r9_user_probe_end - r9_user_probe_start, r9_user_probe_end - r9_user_probe_start
    .quad {page_size}
.Lphdr_end:
.Lentry:
    // This code has only local branches and needs no relocations.
    // Before touching scratch registers, verify the portable entry contract.
    orq %rbx, %rax
    orq %rcx, %rax
    orq %rdx, %rax
    orq %rbp, %rax
    orq %r8, %rax
    orq %r9, %rax
    orq %r10, %rax
    orq %r11, %rax
    orq %r12, %rax
    orq %r13, %rax
    orq %r14, %rax
    orq %r15, %rax
    jne 1f
    cmpq ${initial_rsp}, %rsp
    jne 1f
    cmpq $0, (%rsp)
    jne 1f
    cmpq $1, %rdi
    jne 1f
    cmpq ${argv}, %rsi
    jne 1f
    cmpq $0, 8(%rsi)
    jne 1f
    movq (%rsi), %rax
    cmpq ${arg0_va}, %rax
    jne 1f
    movabsq ${arg0_bytes}, %rdx
    cmpq %rdx, (%rax)
    jne 1f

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
    machine = const Machine::X86_64 as u16,
    text = const TEXT,
    page_size = const PAGE_SIZE,
    initial_rsp = const INITIAL_SP - 8,
    argv = const ARGV,
    arg0_va = const ARG0_VA,
    arg0_bytes = const u64::from_le_bytes(*ARG0),
    sysr1 = const sys::SYSR1,
    exits = const sys::EXITS,
    options(att_syntax)
);

unsafe extern "C" {
    static r9_user_probe_start: u8;
    static r9_user_probe_end: u8;
}

fn image() -> (&'static [u8], Elf<'static>) {
    let start = &raw const r9_user_probe_start;
    let end = &raw const r9_user_probe_end;
    // SAFETY: the assembly labels delimit one static read-only byte array.
    let bytes = unsafe { core::slice::from_raw_parts(start, end.addr() - start.addr()) };
    let elf = elf::parse_for(bytes, Machine::X86_64).expect("invalid built-in x86-64 ELF probe");
    assert!(elf.tls().is_none(), "x86-64 probe does not support ELF TLS yet");
    (bytes, elf)
}

/// Initialize an unpublished frame before installing it in the probe root.
///
/// # Safety
/// The caller owns the frame and satisfies the BSP mapping contract.
unsafe fn init_frame(mach: &mut Mach, frame: PhysAddr, init: impl FnOnce(*mut u8)) {
    // SAFETY: the caller owns the unpublished frame and the slot is exclusive.
    unsafe {
        with_frame(mach, frame, |dst| {
            dst.write_bytes(0, PAGE_SIZE);
            init(dst);
        });
    }
}

pub(crate) struct ProbeSpace {
    root: UserRoot,
    leaves: [PhysAddr; 2],
    usage_before: usize,
}

struct ActiveProbe {
    space: ProbeSpace,
    kernel_cr3: u64,
    mach_address: usize,
    resume: *const Label,
}

// EXITS restores the kernel root; the resumed kernel consumes this probe.
static ACTIVE: Lock<Option<ActiveProbe>> = Lock::new("boot probe", None);
// Entry code and SYSCALL share this stack, never the suspended kernel stack.
static mut PROBE_STACK: KStack = KStack::empty();

/// # Safety
/// The root must map the currently executing kernel, data and stack.
unsafe fn write_cr3(value: u64) {
    // SAFETY: callers keep the relevant supervisor mappings in both roots.
    unsafe { asm!("mov cr3, {}", in(reg) value, options(nostack, preserves_flags)) };
}

/// Prepare an independent probe root after the boot identity map is gone.
/// # Safety
/// `mach` must describe the active BSP tables, with interrupts masked,
/// and the temporary mapping region and lower half must be unused.
pub(crate) unsafe fn install(mach: &mut Mach) -> ProbeSpace {
    let (bytes, elf) = image();
    let mut segments = elf.segments();
    let segment = segments.next().expect("ELF probe has no load segment");
    assert!(segments.next().is_none(), "ELF probe needs exactly one load segment");
    assert_eq!(segment.vaddr, TEXT);
    assert_eq!(segment.perm, Perm::Text);
    assert!(segment.memsz <= PAGE_SIZE);
    let shared = mach.boot_shared_entries();

    let usage_before = usage_bytes().0;
    // SAFETY: install runs on the BSP with IRQs masked and the slot unused.
    let mut root = unsafe { UserRoot::new(mach) }.expect("allocate user root");
    let leaves = core::array::from_fn(|_| allocate_physpage().expect("allocate probe leaf"));
    let [text, stack] = leaves;

    // SAFETY: these leaves and this inactive root belong to the boot probe.
    unsafe {
        with_frame(mach, root.frame(), |src| {
            let table = (&mut *src.cast::<PTable>()).array_mut();
            assert!(table[..509].iter().all(|&entry| entry == 0));
            assert_eq!(&table[509..], &shared);
        });
        init_frame(mach, text, |dst| {
            ptr::copy_nonoverlapping(bytes[segment.offset..].as_ptr(), dst, segment.filesz);
        });
        init_frame(mach, stack, |dst| {
            let arg0_va = (ARG0_VA as u64).to_le_bytes();
            ptr::copy_nonoverlapping(arg0_va.as_ptr(), dst.add(ARGV - STACK), arg0_va.len());
            ptr::copy_nonoverlapping(ARG0.as_ptr(), dst.add(ARG0_VA - STACK), ARG0.len());
        });
        root.map(mach, TEXT, text, Perm::Text).expect("map probe text");
        root.map(mach, STACK, stack, Perm::Data).expect("map probe stack");
        // Root + three tables for text + one more table for stack + two leaves.
        assert_eq!(usage_bytes().0, usage_before + 7 * PAGE_SIZE);
        assert_eq!(root.map(mach, TEXT, stack, Perm::Data), Err(MapError::AlreadyMapped));
        assert_eq!(root.map(mach, TEXT + 1, text, Perm::Text), Err(MapError::InvalidAddress));
        assert_eq!(root.map(mach, 1 << 47, text, Perm::Text), Err(MapError::InvalidAddress));
        assert_eq!(usage_bytes().0, usage_before + 7 * PAGE_SIZE);
        // Resolve the same VA in two different roots without switching
        // CR3. The active kernel root has no lower-half mappings.
        let kernel_root = PhysAddr::new(read_cr3());
        assert_eq!(user_tables::lookup(mach, kernel_root, TEXT), None);
        assert_eq!(
            user_tables::lookup(mach, root.frame(), TEXT + 1),
            Some(UserPage { frame: text, writable: false, executable: true })
        );
        assert_eq!(
            user_tables::lookup(mach, root.frame(), STACK),
            Some(UserPage { frame: stack, writable: true, executable: false })
        );
        assert_eq!(user_tables::lookup(mach, root.frame(), STACK + PAGE_SIZE), None);
        assert_eq!(user_tables::lookup(mach, root.frame(), (1 << 48) | TEXT), None);
        assert_eq!(user_tables::lookup(mach, root.frame(), 0xffff_ffff_8000_0000), None);
        assert_eq!(read_cr3(), kernel_root.addr());
        assert_eq!(ptr::read_volatile(mach.boot_mapping_leaf()), 0);
    }
    crate::println!("x86-64 userspace: installed allocated ELF mappings");
    ProbeSpace { root, leaves, usage_before }
}

/// Exercise local leaf updates on an active root before entering ring 3.
///
/// # Safety
/// The BSP has IRQs masked and owns the private root, stack and mapping slot.
unsafe fn check_active_leaves(mach: &mut Mach, root: &mut UserRoot, stack: PhysAddr) {
    // A fresh L1 child, sharing the higher tables with the stack and text.
    const VA: usize = 2 * STACK;
    let before = usage_bytes().0;
    let first = allocate_physpage().expect("allocate first active-mapping test frame");
    let second = allocate_physpage().expect("allocate second active-mapping test frame");
    let old_cr3 = read_cr3();
    let active_cr3 = root.frame().addr();
    let user_byte = ptr::with_exposed_provenance::<u8>(VA);
    // SAFETY: the probe alone uses the temporary frames and selected VA.
    // Both roots map the same live kernel and stack. Read the byte only
    // while an initialized frame is mapped, with no retained references.
    unsafe {
        init_frame(mach, first, |dst| dst.write(0x35));
        init_frame(mach, second, |dst| dst.write(0x6a));
        write_cr3(active_cr3);
        assert_eq!(root.unmap(mach, VA), None);
        root.map(mach, VA, first, Perm::Rodata).expect("map first active leaf");
        assert_eq!(user_byte.read_volatile(), 0x35);
        assert_eq!(root.map(mach, VA, second, Perm::Rodata), Err(MapError::AlreadyMapped));
        assert_eq!(root.unmap(mach, VA + 1), None);
        assert_eq!(root.unmap(mach, 1 << 47), None);
        assert_eq!(root.unmap(mach, VA), Some(first));
        assert_eq!(root.unmap(mach, VA), None);
        assert_eq!(user_tables::lookup(mach, root.frame(), VA), None);
        root.map(mach, VA, second, Perm::Rodata).expect("remap active leaf");
        assert_eq!(user_byte.read_volatile(), 0x6a);
        assert_eq!(
            user_tables::lookup(mach, root.frame(), VA),
            Some(UserPage { frame: second, writable: false, executable: false })
        );
        assert_eq!(root.unmap(mach, VA), Some(second));
        assert_eq!(
            user_tables::lookup(mach, root.frame(), STACK),
            Some(UserPage { frame: stack, writable: true, executable: false })
        );
        assert_eq!(read_cr3(), active_cr3);
        write_cr3(old_cr3);
    }
    free_physpage(first).expect("free first detached leaf");
    free_physpage(second).expect("free second detached leaf");
    // Root release later reclaims the empty L1 as well as the other tables.
    assert_eq!(usage_bytes().0, before + PAGE_SIZE);
    assert_eq!(*mach.boot_mapping_leaf(), 0);
    crate::println!("x86-64 userspace: active leaf remap passed");
}

/// # Safety
/// The per-CPU state and SYSCALL MSRs must be initialized on the BSP.
/// Only the BSP may use this one-shot probe stack.
pub(crate) unsafe fn run(mach: &mut Mach, mut space: ProbeSpace) {
    let saved_flags = crate::trap::splhi();
    let kernel_cr3 = read_cr3();
    // SAFETY: this one-shot root and its leaves are stably owned by the BSP.
    unsafe { check_active_leaves(mach, &mut space.root, space.leaves[1]) };
    let mut resume_label = Label::new();
    let resume = &raw mut resume_label;
    let mut probe = Label::new();
    // SAFETY: this stack is used by this BSP probe only. This reference
    // is released before execution switches onto the stack.
    let stack = &raw mut PROBE_STACK;
    let stack = unsafe { &mut *stack };
    mach.set_user_entry_stack(stack);
    probe.pc = enter as *const () as u64;
    // swtch writes a return PC at sp; RET leaves RSP at top-8 for SysV.
    probe.sp = stack.top().addr() as u64 - 16;
    {
        let node = LockNode::new();
        let mut active = ACTIVE.lock(&node);
        assert!(active.is_none());
        *active = Some(ActiveProbe {
            space,
            kernel_cr3,
            mach_address: ptr::from_mut(mach).addr(),
            resume: resume.cast_const(),
        });
    }
    // SAFETY: resume and its original stack live until this call returns.
    // probe contains a fresh, aligned stack and a non-returning entry.
    unsafe { swtch(resume, &raw const probe) };
    assert_eq!(read_cr3(), kernel_cr3);
    mach.restore_boot_entry_stack();
    let ProbeSpace { root, leaves, usage_before } = {
        let node = LockNode::new();
        ACTIVE.lock(&node).take().expect("no exited boot probe").space
    };
    let mut returned = [false; 2];
    // SAFETY: EXITS restored the original root before resuming this stack.
    // This is the only CPU and it can no longer visit the probe's mappings.
    unsafe {
        root.release(mach, |page| {
            let index = leaves.iter().position(|&leaf| leaf == page).expect("unknown probe leaf");
            assert!(!returned[index]);
            returned[index] = true;
            free_physpage(page).expect("free inactive probe leaf");
        });
    }
    assert!(returned.into_iter().all(|seen| seen));
    assert_eq!(usage_bytes().0, usage_before);
    assert_eq!(*mach.boot_mapping_leaf(), 0);
    crate::println!("x86-64 userspace: restored kernel root and reclaimed probe frames");
    crate::trap::splx(saved_flags);
}

extern "C" fn enter() -> ! {
    let entry = image().1.entry();
    let (kernel_cr3, root) = {
        let node = LockNode::new();
        let active = ACTIVE.lock(&node);
        let probe = active.as_ref().expect("no active boot probe");
        (probe.kernel_cr3, probe.space.root.frame().addr())
    };
    assert_ne!(kernel_cr3, root);
    // SAFETY: the root preserves the current supervisor mappings and is
    // still owned by ACTIVE until the original kernel context resumes.
    unsafe { write_cr3(root) };
    assert_eq!(read_cr3(), root);
    crate::println!("x86-64 userspace: selected independent page-table root");
    crate::println!("x86-64 userspace: entering ELF");
    // SAFETY: the active probe root maps its initialized text and stack,
    // and run installed the trusted entry stack on this CPU.
    unsafe { proc::enter_user(UserRegs { pc: entry, sp: INITIAL_SP, argc: 1, argv: ARGV }) }
}

pub(crate) fn finish() -> ! {
    let (kernel_cr3, root, resume, expected_mach) = {
        let node = LockNode::new();
        let active = ACTIVE.lock(&node);
        let probe = active.as_ref().expect("no active boot probe");
        (probe.kernel_cr3, probe.space.root.frame().addr(), probe.resume, probe.mach_address)
    };
    assert_eq!(read_cr3(), root);
    // SAFETY: reached via the EXITS syscall stub after it restored kernel GS.
    assert_eq!(unsafe { Mach::current_address() }, expected_mach);
    crate::println!("x86-64 userspace: CPU-local Mach verified in syscall");
    // The probe reaches EXITS only after checking the incoming registers,
    // stack and arguments, then returning from SYSR1.
    crate::println!("x86-64 userspace: program-entry ABI verified");
    crate::println!("x86-64 userspace: SYSR1 round trip passed");
    // SAFETY: the trusted stack and kernel are mapped in the saved root.
    // The original continuation takes ownership of the inactive space.
    unsafe { write_cr3(kernel_cr3) };
    let mut discarded = Label::new();
    // SAFETY: the original kernel stack and label are still live in run,
    // and the kernel CR3 has been restored. The probe stack is never resumed.
    unsafe { swtch(&raw mut discarded, resume) };
    unreachable!("exited boot probe resumed");
}
