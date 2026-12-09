//! One built-in ring-3 task, until x86-64 can load a normal user program.

use crate::boot_mapping::with_frame;
use crate::dat::{Gdt, KStack, Mach, PTable, Stack};
use crate::proc::{Label, swtch};
use crate::user_tables::{self, NX, P, RW, U, UserPage};
use core::arch::{asm, global_asm};
use core::ptr;
use port::dat::Perm;
use port::elf::{self, Elf, Machine};
use port::mcslock::{Lock, LockNode};
use port::mem::{PAGE_SIZE_4K as PAGE_SIZE, PhysAddr};
use port::pagealloc::{allocate_physpage, free_physpage, usage_bytes};

const TEXT: usize = 0x10000;
const STACK: usize = 0x20000;

pub(crate) const USER_CS: u16 = Gdt::utextsel() | 3;
pub(crate) const USER_SS: u16 = Gdt::udatasel() | 3;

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
    sysr1 = const sys::SYSR1,
    exits = const sys::EXITS,
    options(att_syntax)
);

unsafe extern "C" {
    static r9_user_probe_start: u8;
    static r9_user_probe_end: u8;
}

fn image() -> Elf<'static> {
    let start = &raw const r9_user_probe_start;
    let end = &raw const r9_user_probe_end;
    // SAFETY: the assembly labels delimit one static read-only byte array.
    let bytes = unsafe { core::slice::from_raw_parts(start, end.addr() - start.addr()) };
    elf::parse_for(bytes, Machine::X86_64).expect("invalid built-in x86-64 ELF probe")
}

const USER_TABLE: u64 = P | RW | U;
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
    frames: [PhysAddr; 6],
    usage_before: usize,
}

impl ProbeSpace {
    fn root(&self) -> PhysAddr {
        self.frames[0]
    }
}

struct ActiveProbe {
    space: ProbeSpace,
    kernel_cr3: u64,
    resume: *const Label,
}

// The one-shot BSP probe is published in run and consumed by EXITS.
static ACTIVE: Lock<Option<ActiveProbe>> = Lock::new("boot probe", None);
// Entry code and SYSCALL share this stack, never the suspended kernel stack.
static mut PROBE_STACK: KStack = KStack::empty();

fn read_cr3() -> u64 {
    let value: u64;
    // SAFETY: the probe runs in the kernel with paging enabled.
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nostack, preserves_flags)) };
    value
}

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
    let elf = image();
    let mut segments = elf.segments();
    let segment = segments.next().expect("ELF probe has no load segment");
    assert!(segments.next().is_none(), "ELF probe needs exactly one load segment");
    assert_eq!(segment.vaddr, TEXT);
    assert_eq!(segment.perm, Perm::Text);
    assert!(segment.memsz <= PAGE_SIZE);
    let shared = mach.boot_shared_entries();

    let usage_before = usage_bytes().0;
    let frames = core::array::from_fn(|_| allocate_physpage().expect("allocate probe frame"));
    let [root, l3, l2, l1, text, stack] = frames;

    // SAFETY: all frames are owned by this boot probe and none is published.
    // Populate from the leaves up; the kernel half is never modified.
    unsafe {
        init_frame(mach, text, |dst| {
            ptr::copy_nonoverlapping(segment.file.as_ptr(), dst, segment.file.len());
        });
        init_frame(mach, stack, |_| {});
        init_frame(mach, l1, |dst| {
            let table = &mut *dst.cast::<PTable>();
            table.array_mut()[segment.vaddr / PAGE_SIZE] = text.addr() | P | U;
            table.array_mut()[STACK / PAGE_SIZE] = stack.addr() | NX | P | RW | U;
        });
        init_frame(mach, l2, |dst| {
            (&mut *dst.cast::<PTable>()).array_mut()[0] = l1.addr() | USER_TABLE;
        });
        init_frame(mach, l3, |dst| {
            (&mut *dst.cast::<PTable>()).array_mut()[0] = l2.addr() | USER_TABLE;
        });

        init_frame(mach, root, |dst| {
            let table = (&mut *dst.cast::<PTable>()).array_mut();
            table[0] = l3.addr() | USER_TABLE;
            table[509..].copy_from_slice(&shared);
        });
        // Revisit the inactive root after the initialization mapping was
        // removed. Looking up a frame must not zero it or see a prior slot.
        with_frame(mach, root, |src| {
            let table = (&mut *src.cast::<PTable>()).array_mut();
            assert_eq!(table[0], l3.addr() | USER_TABLE);
            assert_eq!(table[508], 0);
            assert_eq!(&table[509..], &shared);
        });
        // Resolve the same VA in two different roots without switching
        // CR3. The active kernel root has no lower-half mappings.
        let kernel_root = PhysAddr::new(read_cr3());
        assert_eq!(user_tables::lookup(mach, kernel_root, TEXT), None);
        assert_eq!(
            user_tables::lookup(mach, root, TEXT + 1),
            Some(UserPage { frame: text, writable: false, executable: true })
        );
        assert_eq!(
            user_tables::lookup(mach, root, STACK),
            Some(UserPage { frame: stack, writable: true, executable: false })
        );
        assert_eq!(user_tables::lookup(mach, root, STACK + PAGE_SIZE), None);
        assert_eq!(user_tables::lookup(mach, root, (1 << 48) | TEXT), None);
        assert_eq!(user_tables::lookup(mach, root, 0xffff_ffff_8000_0000), None);
        assert_eq!(read_cr3(), kernel_root.addr());
        assert_eq!(ptr::read_volatile(mach.boot_mapping_leaf()), 0);
    }
    crate::println!("x86-64 userspace: installed allocated ELF mappings");
    ProbeSpace { frames, usage_before }
}

/// # Safety
/// The per-CPU state and SYSCALL MSRs must be initialized on the BSP.
/// Only the BSP may use this one-shot probe stack.
pub(crate) unsafe fn run(mach: &mut Mach, space: ProbeSpace) {
    let saved_flags = crate::trap::splhi();
    let kernel_cr3 = read_cr3();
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
        *active = Some(ActiveProbe { space, kernel_cr3, resume: resume.cast_const() });
    }
    // SAFETY: resume and its original stack live until this call returns.
    // probe contains a fresh, aligned stack and a non-returning entry.
    unsafe { swtch(resume, &raw const probe) };
    assert_eq!(read_cr3(), kernel_cr3);
    mach.restore_boot_entry_stack();
    crate::trap::splx(saved_flags);
}

extern "C" fn enter() -> ! {
    let entry = image().entry();
    let (kernel_cr3, root) = {
        let node = LockNode::new();
        let active = ACTIVE.lock(&node);
        let probe = active.as_ref().expect("no active boot probe");
        (probe.kernel_cr3, probe.space.root().addr())
    };
    assert_ne!(kernel_cr3, root); // SAFETY: install kept the current supervisor code, data and stack
    // mapped; ACTIVE retains ownership until EXITS restores the old root.
    unsafe { write_cr3(root) };
    assert_eq!(read_cr3(), root);
    crate::println!("x86-64 userspace: selected independent page-table root");
    crate::println!("x86-64 userspace: entering ELF");
    // SAFETY: install mapped the two user pages above, and Mach::init
    // installed the selectors, TSS and per-CPU syscall stack. Keep
    // interrupts disabled until x86-64 has a userspace scheduler.
    unsafe {
        asm!(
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
            ip = in(reg) entry,
            options(noreturn)
        )
    }
}

pub(crate) fn finish() -> ! {
    crate::println!("x86-64 userspace: SYSR1 round trip passed");
    let active = {
        let node = LockNode::new();
        ACTIVE.lock(&node).take().expect("no active boot probe")
    };
    assert_eq!(read_cr3(), active.space.root().addr());
    // SAFETY: SYSCALL already switched onto the trusted supervisor
    // stack. The saved root maps it, the kernel code and the Mach.
    unsafe { write_cr3(active.kernel_cr3) };
    assert_eq!(read_cr3(), active.kernel_cr3);
    for frame in active.space.frames {
        free_physpage(frame).expect("free inactive probe frame");
    }
    // There are no other physical allocation users on this boot path.
    assert_eq!(usage_bytes().0, active.space.usage_before);
    crate::println!("x86-64 userspace: restored kernel root and reclaimed probe frames");
    let mut discarded = Label::new();
    // SAFETY: the original kernel stack and label are still live in run,
    // and the kernel CR3 has been restored. The probe stack is never resumed.
    unsafe { swtch(&raw mut discarded, active.resume) };
    unreachable!("exited boot probe resumed");
}
