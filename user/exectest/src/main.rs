//! The kernel's EXEC test.  Run with no arguments, it checks that exec of a
//! missing file, a directory, a file without execute permission, a bad
//! image, and too many arguments each fail with Plan 9's error, and return.
//! Then it forks a child, which opens the console twice, once OCEXEC, sets
//! some of its FP/SIMD registers, and execs this program as "x", with the
//! argument "child", and it waits for the child, whose exit must name the
//! file.
//! It also checks pipe I/O and namespace isolation across the syscall
//! boundary. Last, it execs /bin/echo, so it exits as echo does. Run as the
//! child, it checks its FP/SIMD registers are zero, and that the OCEXEC descriptor is
//! closed and the other open, and exits with "child".  Anything else exits
//! with what failed.

#![no_std]
#![no_main]

extern crate alloc;

use core::ffi::{CStr, c_char};
use core::mem::MaybeUninit;
use core::ptr;
use libc::{
    OCEXEC, OWRITE, RFFDG, RFMEM, RFPROC, close, exec, exits, fork, open, rerrstr, rfork, sleep,
    wait,
};
use sys::EXEC;

mod clock_sleep;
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

/// The RFMEM smoke's shared counter: one address, both processes.
static SHARED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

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

/// The RFMEM thread, entered on THREAD_STACK: it must see the parent's
/// memory (the counter the parent set), run on its own stack with its
/// own thread pointer, and leave both behind when it exits.
extern "C" fn rfmem_thread() -> ! {
    use core::sync::atomic::Ordering;
    let base = (&raw const THREAD_STACK).addr();
    if !(base..base + 64 * 1024).contains(&get_sp()) {
        exits("exectest: RFMEM thread not on its own stack");
    }
    if get_tp() != PARENT_TP {
        exits("exectest: RFMEM thread lost the inherited thread pointer");
    }
    set_tp(CHILD_TP);
    if SHARED.load(Ordering::SeqCst) != 41 {
        exits("exectest: RFMEM thread cannot see the parent's memory");
    }
    SHARED.store(42, Ordering::SeqCst);
    for _ in 0..4 {
        sleep(0);
        if get_tp() != CHILD_TP {
            exits("exectest: RFMEM thread pointer changed across yield");
        }
    }
    exits("");
}

/// rfork(RFPROC|RFMEM): the child shares this address space, so its
/// write to SHARED is ours once it exits; it runs on a stack and
/// thread pointer of its own, and ours are untouched.
fn rfmem_smoke() {
    use core::sync::atomic::Ordering;
    SHARED.store(41, Ordering::SeqCst);
    set_tp(PARENT_TP);
    let pid = rfork(RFPROC | RFFDG | RFMEM);
    if pid < 0 {
        exits("exectest: rfork RFMEM");
    }
    if pid == 0 {
        // Switch to the thread's own stack before touching anything
        // the parent's stack holds: until here the child has only
        // returned from the syscall, writing nothing of its own.
        let top = (&raw const THREAD_STACK).addr() + 64 * 1024;
        // SAFETY: top is the 16-byte-aligned top of a 64 KiB stack in
        // the shared address space, and rfmem_thread never returns.
        unsafe {
            core::arch::asm!(
                "mov sp, {top}",
                "b {entry}",
                top = in(reg) top,
                entry = sym rfmem_thread,
                options(noreturn),
            );
        }
    }
    let Some(w) = wait() else {
        exits("exectest: RFMEM wait");
    };
    if w.pid != pid || !w.msg().is_empty() {
        exits("exectest: RFMEM thread failed");
    }
    if SHARED.load(Ordering::SeqCst) != 42 {
        exits("exectest: RFMEM write not shared with the parent");
    }
    if get_tp() != PARENT_TP {
        exits("exectest: parent thread pointer changed by RFMEM thread");
    }
    set_tp(0);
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
        if close(3) != -1 || close(4) != 0 {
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
    namespace::smoke();
    exec(c"/bin/echo", &[c"echo", c"exec", c"ok"]);
    exits("exectest: exec of echo");
}
