//! The kernel's EXEC test.  Run with no arguments, it checks that exec of a
//! missing file, a directory, a file without execute permission, a bad
//! image, and too many arguments each fail with Plan 9's error, and return.
//! Then it forks a child, which opens the console twice, once OCEXEC,
//! creates a pipe with the atomic OCEXEC|ONONBLOCK creation mode, a
//! plain control pipe, and a pipe marked afterwards through fdctl
//! (F_SETFD's channel semantics), sets some of its FP/SIMD registers,
//! and execs this program as "x", with the argument "child", and it
//! waits for the child, whose exit must name the file.
//! It also checks pipe I/O and namespace isolation across the syscall
//! boundary. Last, it execs /bin/echo, so it exits as echo does. Run as the
//! child, it checks its FP/SIMD registers are zero, that every marked
//! descriptor (OCEXEC console, both creation-mode pipe ends, both
//! fdctl-marked pipe ends) is closed and the unmarked controls are
//! open, and exits with "child".  Anything else exits
//! with what failed.

#![no_std]
#![no_main]

extern crate alloc;

use core::ffi::{CStr, c_char};
use core::mem::MaybeUninit;
use core::ptr;
use libc::{
    OCEXEC, ONONBLOCK, OWRITE, RFFDG, RFMEM, RFPROC, brk_, close, exec, exits, fdctl_cexec, fork,
    open, pipe, pipe_mode, read, rerrstr, rfork, sbrk, sleep, vmcommit, vmdecommit, vmrelease,
    vmreserve, wait, write,
};
use sys::{EXEC, RFORK};

mod clock_sleep;
mod mouse;
mod namespace;
mod pipe;

/// exec(name, argv), having first set d1, d31 and FPCR's rounding mode, so
/// the program it starts would see them if exec kept them, as libc's exec
/// can't: the compiler may use the registers between setting them and the
/// call.  `argv` ends with a null pointer.  It returns only if exec fails.
fn exec_dirty(name: &CStr, argv: &[*const c_char]) -> i64 {
    let r: u64;
    // SAFETY: the kernel reads only the arguments it's given, and changes
    // only x0, and the FP/SIMD registers set here are declared.
    unsafe {
        core::arch::asm!(
            "fmov d1, #1.0",
            "fmov d31, #-2.0",
            "mov {t}, #0x400000",
            "msr fpcr, {t}",
            "svc #0",
            "msr fpcr, xzr",
            t = out(reg) _,
            inlateout("x0") name.as_ptr().addr() as u64 => r,
            in("x1") argv.as_ptr().addr() as u64,
            in("x8") EXEC,
            out("v1") _,
            out("v31") _,
        )
    };
    r as i64
}

/// Whether every FP/SIMD register, FPCR and FPSR are zero.  It's the first
/// thing main does, before the compiler can use any of them.
fn fp_zero() -> bool {
    let mut q = MaybeUninit::<[u128; 32]>::uninit();
    let (fpcr, fpsr): (u64, u64);
    // SAFETY: q is 512 bytes, 16-byte aligned, and writable, and storing the
    // registers changes none of them.
    unsafe {
        core::arch::asm!(
            "stp q0, q1, [{q}, #0]",
            "stp q2, q3, [{q}, #32]",
            "stp q4, q5, [{q}, #64]",
            "stp q6, q7, [{q}, #96]",
            "stp q8, q9, [{q}, #128]",
            "stp q10, q11, [{q}, #160]",
            "stp q12, q13, [{q}, #192]",
            "stp q14, q15, [{q}, #224]",
            "stp q16, q17, [{q}, #256]",
            "stp q18, q19, [{q}, #288]",
            "stp q20, q21, [{q}, #320]",
            "stp q22, q23, [{q}, #352]",
            "stp q24, q25, [{q}, #384]",
            "stp q26, q27, [{q}, #416]",
            "stp q28, q29, [{q}, #448]",
            "stp q30, q31, [{q}, #480]",
            "mrs {fpcr}, fpcr",
            "mrs {fpsr}, fpsr",
            q = in(reg) q.as_mut_ptr(),
            fpcr = out(reg) fpcr,
            fpsr = out(reg) fpsr,
            options(nostack),
        )
    };
    // SAFETY: the asm wrote all of q.
    let q = unsafe { q.assume_init() };
    q.iter().all(|&r| r == 0) && fpcr == 0 && fpsr == 0
}

// The architectural thread pointer: zero on fresh/exec entry, the
// actual register inherited by fork and by an RFMEM thread, isolated
// across scheduler switches.  There is no ELF TLS allocator yet, so a
// thread installs its own pointer, as the RFMEM smoke below does.
const PARENT_TP: u64 = 0x1234_5678_9abc_def0;
const CHILD_TP: u64 = 0xfedc_ba98_7654_3210;

fn get_tp() -> u64 {
    let value;
    // SAFETY: EL0 may read its own thread pointer register.
    unsafe {
        core::arch::asm!("mrs {value}, tpidr_el0", value = out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

fn set_tp(value: u64) {
    // SAFETY: this program has no TLS and owns its writable EL0 register.
    unsafe {
        core::arch::asm!("msr tpidr_el0, {value}", value = in(reg) value, options(nomem, nostack, preserves_flags));
    }
}

/// Check that exec of `name` with `argv` fails with `want`.
fn fails(name: &CStr, argv: &[&CStr], want: &str) {
    if exec(name, argv) != -1 {
        exits("exectest: an exec that should fail returned");
    }
    let mut err = [0u8; 128];
    rerrstr(&mut err);
    let n = err.iter().position(|&b| b == 0).unwrap_or(0);
    if &err[..n] != want.as_bytes() {
        exits("exectest: the wrong error");
    }
}

/// Arguments that, with their pointers, are more than a quarter of the
/// 64 KiB stack: a string of 20000 bytes.
static mut BIG: [u8; 20001] = [0; 20001];

fn the_failures() {
    let x = [c"x"];
    fails(c"/bin/nosuch", &x, "'/bin/nosuch' file does not exist");
    fails(c"/bin", &x, "'/bin' cannot exec directory");
    fails(c"#c/cons", &x, "'#c/cons' permission denied");
    fails(c"/bin/bad", &x, "exec header invalid");
    fails(c"/bin/bad-interp", &x, "exec header invalid");
    fails(c"/bin/bad-empty-load", &x, "exec header invalid");
    let big = (&raw mut BIG).cast::<u8>();
    // SAFETY: BIG is 20001 bytes, the last a NUL, and nothing else refers
    // to it.
    let big = unsafe {
        ptr::write_bytes(big, b'a', 20000);
        CStr::from_ptr(big.cast())
    };
    fails(c"/bin/echo", &[big], "virtual memory allocation failed");
}

/// Fork a child that execs this program with OCEXEC, FP state and a thread pointer to lose,
/// and check its exit names the file.
fn the_child() {
    set_tp(PARENT_TP);
    let pid = fork();
    if pid < 0 {
        exits("exectest: fork");
    }
    if pid == 0 {
        if get_tp() != PARENT_TP {
            exits("exectest: fork lost live thread pointer");
        }
        set_tp(CHILD_TP);
        for _ in 0..4 {
            sleep(0);
            if get_tp() != CHILD_TP {
                exits("exectest: child thread pointer changed across yield");
            }
        }
        if open(c"#c/cons", OWRITE | OCEXEC) != 3 || open(c"#c/cons", OWRITE) != 4 {
            exits("exectest: open");
        }
        // Atomic pipe creation (#364): an unknown mode bit fails
        // publishing nothing (the marked pipe still lands on
        // 5,6), and OCEXEC|ONONBLOCK is on both ends from
        // creation — the empty nonblocking read says so at once
        // instead of waiting. The plain pipe is the unmarked
        // control; the third pipe is marked after creation
        // through fdctl, F_SETFD's channel semantics.
        let mut marked = [-1; 2];
        let mut control = [-1; 2];
        let mut setfd = [-1; 2];
        if pipe_mode(&mut marked, 64) != -1
            || pipe_mode(&mut marked, OCEXEC | ONONBLOCK) != 0
            || marked != [5, 6]
            || pipe(&mut control) != 0
            || control != [7, 8]
            || pipe(&mut setfd) != 0
            || setfd != [9, 10]
            || fdctl_cexec(setfd[0], true) != 0
            || fdctl_cexec(setfd[1], true) != 0
        {
            exits("exectest: pipe creation mode");
        }
        let mut byte = [0; 1];
        if read(marked[0], &mut byte) != -1 {
            exits("exectest: creation-mode pipe not nonblocking");
        }
        exec_dirty(c"/bin/exectest", &[c"x".as_ptr(), c"child".as_ptr(), ptr::null()]);
        exits("exectest: exec");
    }
    for _ in 0..4 {
        sleep(0);
        if get_tp() != PARENT_TP {
            exits("exectest: parent thread pointer changed across yield");
        }
    }
    let Some(w) = wait() else {
        exits("exectest: wait");
    };
    // "exectest pid: child", from the file's name rather than argv[0].
    if w.pid != pid || w.msg() != alloc::format!("exectest {pid}: child").as_bytes() {
        exits("exectest: the child's exit");
    }
    if get_tp() != PARENT_TP {
        exits("exectest: parent thread pointer changed across wait");
    }
    set_tp(0);
}

/// The RFMEM smoke's shared state: one address each, both processes.
static SHARED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Set by the thread once it is running; the parent attempts its
/// layout changes only while the thread is alive, then sets GO.
static READY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static GO: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// The reservation and break the parent made before rfork, for the
/// layout changes both sides must see refused while shared.
static REGION: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static BREAK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// The pipe the parent-exit-first thread reports through.
static REPORT_FD: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);
/// The read end of the release pipe the grandparent writes only
/// after wait() has reaped the orphan's parent.
static RELEASE_FD: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);

/// The RFMEM thread's own stack, distinct from the parent's.
#[repr(align(16))]
#[expect(dead_code, reason = "the bytes are the thread's stack, written through SP")]
struct ThreadStack([u8; 64 * 1024]);
static mut THREAD_STACK: ThreadStack = ThreadStack([0; 64 * 1024]);

fn get_sp() -> usize {
    let sp: usize;
    // SAFETY: reading the stack pointer changes nothing.
    unsafe {
        core::arch::asm!("mov {sp}, sp", sp = out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    sp
}

/// rfork(flags) for an RFMEM thread, in assembly: the child must not
/// run compiled code on the parent's stack, or with the parent's
/// thread pointer, for even one instruction — the compiler owes no
/// such guarantee across a Rust rfork wrapper's return.  So the
/// syscall is made here; in the child (x0 0) SP and TPIDR_EL0 are
/// switched before anything else, and `entry` is branched to with
/// the inherited TP in x0 and no return address.  The parent (or an
/// error, x0 -1) returns the pid as rfork does.  The kernel
/// preserves every register but x0 across the syscall, which is
/// what carries the child's stack, TP and entry over it.
///
/// # Safety
/// `child_sp` must be the 16-byte-aligned top of a stack in the
/// shared address space that nothing else uses, `entry` must never
/// return, and flags must include RFPROC|RFMEM.
#[unsafe(naked)]
unsafe extern "C" fn rfmem_rfork(
    flags: u64,
    child_sp: usize,
    child_tp: u64,
    entry: extern "C" fn(u64) -> !,
) -> i64 {
    core::arch::naked_asm!(
        "stp x19, x20, [sp, #-32]!",
        "str x21, [sp, #16]",
        "mov x19, x1",
        "mov x20, x2",
        "mov x21, x3",
        "mov x8, {rfork}",
        "svc #0",
        "cbnz x0, 1f",
        // The child: switch stack and thread pointer before any
        // compiled code runs, keeping the inherited TP as the
        // entry's argument.
        "mrs x0, tpidr_el0",
        "mov sp, x19",
        "msr tpidr_el0, x20",
        "mov x30, xzr",
        "br x21",
        "1:",
        "ldr x21, [sp, #16]",
        "ldp x19, x20, [sp], #32",
        "ret",
        rfork = const RFORK,
    );
}

/// Every layout change must fail while the address space is shared:
/// brk grow and shrink, vm-region reserve/commit/decommit/release
/// over the parent's live reservation, and an ordinary copy-fork.
/// `who` names the caller in the failure exit.  Raw syscalls only:
/// allocating would grow the heap through brk, which is the very
/// thing being refused.
fn layout_changes_refused(who: &'static str) {
    use core::sync::atomic::Ordering;
    let region = REGION.load(Ordering::SeqCst);
    let brk = BREAK.load(Ordering::SeqCst);
    // Each call must fail with EINUSE exactly, not merely fail:
    // a wrong error would mean the refusal came from somewhere
    // else.  rerrstr reads the error without disturbing it, and
    // allocates nothing.
    fn einuse(result: impl Into<i64>) -> bool {
        let mut err = [0; 64];
        rerrstr(&mut err);
        let n = err.iter().position(|&b| b == 0).unwrap_or(0);
        result.into() < 0 && &err[..n] == b"device or object already in use"
    }
    // SAFETY: each call is expected to fail and change nothing; the
    // ranges are the parent's reservation and break, and no live
    // reference points into them.
    let refused = einuse(brk_(brk + 4096) as i64)
        && einuse(brk_(brk - 4096) as i64)
        && einuse(vmreserve(4096) as i64)
        && einuse(vmcommit(region + 4096, 4096))
        && einuse(unsafe { vmdecommit(region, 4096) })
        && einuse(unsafe { vmrelease(region, 8192) })
        && einuse(rfork(RFPROC | RFFDG));
    if !refused {
        exits(who);
    }
}

/// The RFMEM thread, entered by rfmem_rfork on THREAD_STACK with its
/// own TP installed and the inherited TP as its argument: it must
/// see the parent's memory, find the layout immutable, then exec —
/// detaching into a space of its own and leaving the parent's
/// image, counter and stack exactly as they were.
extern "C" fn rfmem_thread(inherited_tp: u64) -> ! {
    use core::sync::atomic::Ordering;
    let base = (&raw const THREAD_STACK).addr();
    if !(base..base + 64 * 1024).contains(&get_sp()) {
        exits("exectest: RFMEM thread not on its own stack");
    }
    if inherited_tp != PARENT_TP {
        exits("exectest: RFMEM thread lost the inherited thread pointer");
    }
    if get_tp() != CHILD_TP {
        exits("exectest: RFMEM trampoline did not install the thread pointer");
    }
    if SHARED.load(Ordering::SeqCst) != 41 {
        exits("exectest: RFMEM thread cannot see the parent's memory");
    }
    SHARED.store(42, Ordering::SeqCst);
    READY.store(1, Ordering::SeqCst);
    while GO.load(Ordering::SeqCst) == 0 {
        sleep(0);
        if get_tp() != CHILD_TP {
            exits("exectest: RFMEM thread pointer changed across yield");
        }
    }
    layout_changes_refused("exectest: RFMEM thread changed the shared layout");
    // Exec detaches: echo exits with success and a bare newline.
    // The raw syscall, not libc's exec: that allocates its argv
    // array, and heap growth is a brk the shared layout refuses.
    let argv: [*const c_char; 2] = [c"echo".as_ptr(), ptr::null()];
    let r: u64;
    // SAFETY: the kernel reads the name and the null-terminated
    // argv array on this thread's stack, and changes only x0.
    unsafe {
        core::arch::asm!(
            "svc #0",
            inlateout("x0") c"/bin/echo".as_ptr().addr() as u64 => r,
            in("x1") argv.as_ptr().addr() as u64,
            in("x8") EXEC,
            options(nostack),
        );
    }
    let _ = r;
    exits("exectest: RFMEM thread exec");
}

/// The parent-exit-first thread: it waits on the release pipe,
/// which the grandparent writes only after wait() has reaped its
/// parent, so by construction the parent is gone and reaped —
/// not merely outrun — before it touches the shared space.  As
/// the space's last owner its layout must be mutable again, and
/// it reports through the pipe its parent inherited.
extern "C" fn orphan_thread(_inherited_tp: u64) -> ! {
    use core::sync::atomic::Ordering;
    let mut release = [0; 1];
    if read(RELEASE_FD.load(Ordering::SeqCst), &mut release) != 1 || &release != b"g" {
        exits("exectest: orphan thread release");
    }
    // Sole owner now: a valid layout operation succeeds, where
    // every one was refused EINUSE while the parent shared it.
    let region = vmreserve(4096);
    // SAFETY: the reservation was just made by this thread and
    // nothing refers into it.
    let mutable = region >= 0 && unsafe { vmrelease(region as usize, 4096) } == 0;
    let ok = mutable && SHARED.load(Ordering::SeqCst) == 7 && get_tp() == CHILD_TP;
    if write(REPORT_FD.load(Ordering::SeqCst), if ok { b"y" } else { b"n" }) != 1 {
        exits("exectest: orphan thread report");
    }
    exits("");
}

/// rfork(RFPROC|RFMEM): the child shares this address space, so its
/// write to SHARED is ours; it runs on a stack and thread pointer
/// of its own, the layout is immutable from both sides while
/// shared, and its exec detaches it, after which our layout is
/// mutable again.  Then the parent-exit-first ordering: a forked
/// parent RFMEM-threads and exits at once, and the thread must
/// outlive it in the shared space.
fn rfmem_smoke() {
    use core::sync::atomic::Ordering;
    // A live reservation with a committed page, and the current
    // break, made before sharing so both sides can try to move
    // them.  sbrk(0) settles the break the heap reports.
    let region = vmreserve(8192);
    if region < 0 || vmcommit(region as usize, 4096) != 0 {
        exits("exectest: vmreserve before RFMEM");
    }
    REGION.store(region as usize, Ordering::SeqCst);
    let Some(brk) = sbrk(0) else {
        exits("exectest: sbrk before RFMEM");
    };
    BREAK.store(brk.addr(), Ordering::SeqCst);
    SHARED.store(41, Ordering::SeqCst);
    READY.store(0, Ordering::SeqCst);
    GO.store(0, Ordering::SeqCst);
    set_tp(PARENT_TP);
    let top = (&raw const THREAD_STACK).addr() + 64 * 1024;
    // SAFETY: top is the 16-byte-aligned top of the thread's own
    // 64 KiB stack in the shared space, and rfmem_thread never
    // returns.
    let pid = unsafe { rfmem_rfork((RFPROC | RFFDG | RFMEM).into(), top, CHILD_TP, rfmem_thread) };
    if pid < 0 {
        exits("exectest: rfork RFMEM");
    }
    while READY.load(Ordering::SeqCst) == 0 {
        sleep(0);
    }
    layout_changes_refused("exectest: parent changed the shared layout");
    GO.store(1, Ordering::SeqCst);
    let Some(w) = wait() else {
        exits("exectest: RFMEM wait");
    };
    if w.pid != pid as i32 || !w.msg().is_empty() {
        exits("exectest: RFMEM thread failed");
    }
    if SHARED.load(Ordering::SeqCst) != 42 {
        exits("exectest: RFMEM write not shared with the parent");
    }
    if get_tp() != PARENT_TP {
        exits("exectest: parent thread pointer changed by RFMEM thread");
    }
    set_tp(0);
    // Detached and reaped: the layout is ours again.
    // SAFETY: the reservation is ours alone now, and nothing refers
    // into it.
    if unsafe { vmdecommit(region as usize, 4096) } != 0
        || unsafe { vmrelease(region as usize, 8192) } != 0
    {
        exits("exectest: layout still immutable after RFMEM thread exec");
    }

    // Parent exits first.  Both pipes are made before the fork:
    // the report pipe so the thread, which no one here can wait
    // for, can report back, and the release pipe so it cannot
    // touch the shared space until we have reaped its parent.
    let mut fds = [0; 2];
    let mut release = [0; 2];
    if pipe(&mut fds) != 0 || pipe(&mut release) != 0 {
        exits("exectest: pipe before orphan RFMEM");
    }
    REPORT_FD.store(fds[1], Ordering::SeqCst);
    RELEASE_FD.store(release[0], Ordering::SeqCst);
    SHARED.store(7, Ordering::SeqCst);
    set_tp(PARENT_TP);
    let parent = fork();
    if parent < 0 {
        exits("exectest: fork before orphan RFMEM");
    }
    if parent == 0 {
        // SAFETY: as for rfmem_thread; orphan_thread never returns.
        let pid =
            unsafe { rfmem_rfork((RFPROC | RFFDG | RFMEM).into(), top, CHILD_TP, orphan_thread) };
        if pid < 0 {
            exits("exectest: orphan rfork RFMEM");
        }
        exits("");
    }
    set_tp(0);
    if close(fds[1]) != 0 || close(release[0]) != 0 {
        exits("exectest: close report pipe");
    }
    let Some(w) = wait() else {
        exits("exectest: orphan parent wait");
    };
    if w.pid != parent || !w.msg().is_empty() {
        exits("exectest: orphan parent failed");
    }
    // The parent is reaped; only now may the orphan proceed.
    if write(release[1], b"g") != 1 || close(release[1]) != 0 {
        exits("exectest: orphan release");
    }
    let mut report = [0; 1];
    if read(fds[0], &mut report) != 1 || &report != b"y" {
        exits("exectest: RFMEM thread did not outlive its parent");
    }
    if close(fds[0]) != 0 {
        exits("exectest: close report pipe read end");
    }
    libc::fprint(1, format_args!("rfmem thread smoke: ok\n"));
}

/// Whether this is the child: its one argument is "child".
fn is_child(argc: usize, argv: *const *const u8) -> bool {
    // SAFETY: the kernel pushed argc pointers to NUL-terminated strings.
    argc == 2 && unsafe { CStr::from_ptr(*argv.add(1) as *const c_char) } == c"child"
}

#[unsafe(no_mangle)]
pub extern "C" fn main(argc: usize, argv: *const *const u8) {
    let fp_zero = fp_zero();
    if get_tp() != 0 {
        exits("exectest: thread pointer survived fresh process/exec");
    }
    if is_child(argc, argv) {
        if !fp_zero {
            exits("exectest: FP state survived exec");
        }
        // Marked ends are unavailable after exec (3 the OCEXEC
        // console, 5/6 the creation-mode pipe, 9/10 the
        // fdctl-marked pipe); unmarked controls (4, 7, 8) are
        // available and close cleanly.
        if close(3) != -1
            || close(5) != -1
            || close(6) != -1
            || close(9) != -1
            || close(10) != -1
            || close(4) != 0
            || close(7) != 0
            || close(8) != 0
        {
            exits("exectest: OCEXEC");
        }
        exits("child");
    }
    set_tp(PARENT_TP);
    the_failures();
    if get_tp() != PARENT_TP {
        exits("exectest: failed exec cleared thread pointer");
    }
    the_child();
    rfmem_smoke();
    clock_sleep::smoke();
    pipe::smoke();
    mouse::smoke();
    namespace::smoke();
    exec(c"/bin/echo", &[c"echo", c"exec", c"ok"]);
    exits("exectest: exec of echo");
}
