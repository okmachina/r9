//! The rest of the user library: the program's entry, system calls and a
//! heap, present only on r9.

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};
use core::fmt::{self, Write};
use core::ptr::{self, NonNull};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::heap::{ALIGN, Heap, align_up};

use sys::{
    AWAIT, BIND, BRK_, CHDIR, CLOSE, CREATE, DUP, ERRSTR, EXEC, EXITS, FDCTL, FDCTL_APPEND,
    FDCTL_CEXEC, FDCTL_NONBLOCK, FSTAT, FWSTAT, MOUNT, OPEN, PIPE, PIPEMODE, PREAD, PWRITE, REMOVE,
    RFORK,
    SEEK, SERVE, SLEEP, STAT, UNMOUNT, VMCOMMIT, VMDECOMMIT, VMRELEASE, VMRESERVE, WAITREAD,
    WORDWAIT, WORDWAKE, WSTAT,
};

use crate::wait::{Waitmsg, parse_waitmsg};

pub use sys::{
    DMDIR, ERRMAX, OAPPEND, OCEXEC, OEXEC, ONONBLOCK, OPATH, ORCLOSE, ORDWR, OREAD, OTRUNC, OWRITE,
};
pub use sys::{MAFTER, MBEFORE, MCACHE, MCREATE, MORDER, MREPL};
pub use sys::{
    RFCENVG, RFCFDG, RFCNAMEG, RFENVG, RFFDG, RFMEM, RFNAMEG, RFNOMNT, RFNOTEG, RFNOWAIT, RFPROC,
    RFREND,
};

/// Make system call `nr`: svc #0, with the number in x8, the arguments in x0
/// to x5 and the result in x0.  The kernel preserves every other register.
#[cfg(target_arch = "aarch64")]
fn syscall(nr: u64, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> u64 {
    let r;
    // SAFETY: the kernel only reads the arguments it's given, and only
    // changes x0.
    unsafe {
        core::arch::asm!(
            "svc #0",
            inlateout("x0") a0 => r,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            in("x4") a4,
            in("x5") a5,
            in("x8") nr,
            options(nostack),
        )
    };
    r
}

/// The x86-64 SYSCALL ABI uses rax for the number and result, and clobbers
/// rcx and r11 with the user return PC and flags.
#[cfg(target_arch = "x86_64")]
fn syscall(nr: u64, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> u64 {
    let r;
    // SAFETY: the registers match the r9 x86-64 entry stub; it restores
    // user rsp and the other argument registers on return.
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => r,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            in("r10") a3,
            in("r8") a4,
            in("r9") a5,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        )
    };
    r
}

unsafe extern "C" {
    #[cfg(target_os = "none")]
    fn main(argc: usize, argv: *const *const u8);
    #[cfg(target_os = "r9")]
    fn main(argc: i32, argv: *const *const u8) -> i32;

    /// C++ runtime composition (#146): present only when the program
    /// links cxx_runtime.cpp, which runs .preinit_array/.init_array
    /// global constructors before main and the __cxa_atexit
    /// destructors after it. Weak so Rust and C programs, which have
    /// neither, keep the plain Plan 9 entry below. This _start is the
    /// one startup for every user program, C++ included; there is no
    /// second C++ _start or heap.
    #[cfg(target_os = "none")]
    #[linkage = "extern_weak"]
    static r9_cxx_init: Option<unsafe extern "C" fn()>;
    #[cfg(target_os = "none")]
    #[linkage = "extern_weak"]
    static r9_cxx_fini: Option<unsafe extern "C" fn()>;
}

/// The program's entry. The kernel passes argc and argv using the target's
/// C calling convention, with the expected stack alignment and nothing to
/// return to. If main returns, exit with "main", as Plan 9's _main does —
/// except a C++ program, whose returning main is success: its fini hook
/// runs the destructors and the program exits "". (A C++ main's int
/// return value is not propagated yet. The C ABI exit runs the same
/// registry as the fini hook; exits/_Exit/abort bypass destructors,
/// as _Exit does everywhere.)
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: the weak hooks are either absent or the C++ runtime's
    // init/fini; the program defines main, and argv is what the kernel
    // pushed.
    unsafe {
        if let Some(init) = r9_cxx_init {
            init();
        }
        main(argc, argv);
        if let Some(fini) = r9_cxx_fini {
            fini();
            exits("");
        }
    }
    exits("main")
}

/// Exit with `status`: empty means success, as Plan 9's exits(nil).  A status
/// longer than ERRMAX - 1 bytes is truncated.
pub fn exits(status: &str) -> ! {
    let mut buf = [0u8; ERRMAX];
    let p = if status.is_empty() {
        0
    } else {
        let n = status.len().min(ERRMAX - 1);
        buf[..n].copy_from_slice(&status.as_bytes()[..n]);
        buf.as_ptr().addr() as u64
    };
    syscall(EXITS, p, 0, 0, 0, 0, 0);
    // exits doesn't return.
    loop {
        core::hint::spin_loop();
    }
}

/// Open `file` for `mode`, an access from OREAD to OEXEC with any of OTRUNC,
/// OCEXEC, ORCLOSE, ONONBLOCK, OAPPEND and OPATH or'ed in, as Plan 9's open
/// with r9's channel flags.  Return the lowest free fd, or -1.
pub fn open(file: &CStr, mode: u32) -> i32 {
    syscall(OPEN, file.as_ptr().addr() as u64, mode.into(), 0, 0, 0, 0) as i32
}

/// Close `fd`, as Plan 9's close.  Return 0, or -1.
pub fn close(fd: i32) -> i32 {
    syscall(CLOSE, fd as u64, 0, 0, 0, 0, 0) as i32
}

/// Change the current directory to `name`, as Plan 9's chdir: a
/// relative name is resolved from where the process stands, and the
/// new directory is where its relative names resolve from then on,
/// across a fork and an exec.  Return 0, or -1.  There is no fchdir:
/// Plan 9 has no such syscall, and its libc fchdir goes through
/// fd2path, which r9's nameless channels can't answer.
pub fn chdir(name: &CStr) -> i32 {
    syscall(CHDIR, name.as_ptr().addr() as u64, 0, 0, 0, 0, 0) as i32
}

/// Create `name` in `mode` with `perm`, and open it, as Plan 9's
/// create.  Return the lowest free fd, or -1.
pub fn create(name: &CStr, mode: u32, perm: u32) -> i32 {
    syscall(CREATE, name.as_ptr().addr() as u64, mode.into(), perm.into(), 0, 0, 0) as i32
}

/// Remove `name`, as Plan 9's remove.  Return 0, or -1.
pub fn remove(name: &CStr) -> i32 {
    syscall(REMOVE, name.as_ptr().addr() as u64, 0, 0, 0, 0, 0) as i32
}

/// Stat `name` into `edir`, as Plan 9's stat.  Return the record's
/// length, or -1.
pub fn stat(name: &CStr, edir: &mut [u8]) -> i32 {
    syscall(
        STAT,
        name.as_ptr().addr() as u64,
        edir.as_mut_ptr().addr() as u64,
        edir.len() as u64,
        0,
        0,
        0,
    ) as i32
}

/// Stat the file on `fd` into `edir`, as Plan 9's fstat.  Return the
/// record's length, or -1.
pub fn fstat(fd: i32, edir: &mut [u8]) -> i32 {
    syscall(FSTAT, fd as u64, edir.as_mut_ptr().addr() as u64, edir.len() as u64, 0, 0, 0) as i32
}

/// Change the properties of the file `name` names to the stat
/// record in `edir`'s, as Plan 9's wstat: a field of all ones, or
/// an empty string, leaves that property as it is.  Return the
/// record's length, or -1.
pub fn wstat(name: &CStr, edir: &[u8]) -> i32 {
    syscall(
        WSTAT,
        name.as_ptr().addr() as u64,
        edir.as_ptr().addr() as u64,
        edir.len() as u64,
        0,
        0,
        0,
    ) as i32
}

/// Change the properties of the file on `fd` to the stat record in
/// `edir`'s, as Plan 9's fwstat.  Return the record's length, or -1.
pub fn fwstat(fd: i32, edir: &[u8]) -> i32 {
    syscall(FWSTAT, fd as u64, edir.as_ptr().addr() as u64, edir.len() as u64, 0, 0, 0) as i32
}

/// Bind the tree `name0` names on the directory `name1` names, as Plan 9's
/// bind.  `flag` is the order, MREPL, MBEFORE or MAFTER, or'ed with MCREATE.
/// Return the new binding's mount id, or -1.
pub fn bind(name0: &CStr, name1: &CStr, flag: u32) -> i64 {
    syscall(BIND, name0.as_ptr().addr() as u64, name1.as_ptr().addr() as u64, flag.into(), 0, 0, 0)
        as i64
}

/// Mount the file tree the channel on `fd` names on the directory `name`
/// names, as Plan 9's mount.  `afd` is the authentication descriptor, or -1.
/// `flag` is the order, MREPL, MBEFORE or MAFTER, or'ed with MCREATE, and
/// `spec` is the attach specifier, or none.  Return the new binding's mount
/// id, or -1.
pub fn mount(fd: i32, afd: i32, name: &CStr, flag: u32, spec: Option<&CStr>) -> i64 {
    let spec = spec.map(|s| s.as_ptr().addr() as u64).unwrap_or(0);
    syscall(MOUNT, fd as u64, afd as u64, name.as_ptr().addr() as u64, flag.into(), spec, 0) as i64
}

/// Unmount the binding for the tree `name0` names at the directory `name1`
/// names, or all of them if `name0` is none, as Plan 9's unmount.  Return 0,
/// or -1.
pub fn unmount(name0: Option<&CStr>, name1: &CStr) -> i32 {
    let name0 = name0.map(|s| s.as_ptr().addr() as u64).unwrap_or(0);
    syscall(UNMOUNT, name0, name1.as_ptr().addr() as u64, 0, 0, 0, 0) as i32
}

/// Make `new` refer to what `old` does, closing what `new` did, or if `new`
/// is -1, the lowest free fd, as Plan 9's dup.  Return the new fd, or -1.
pub fn dup(old: i32, new: i32) -> i32 {
    syscall(DUP, old as u64, new as u64, 0, 0, 0, 0) as i32
}

/// Set `fd`'s offset to `n` from the start, for `kind` 0, from the current
/// offset, for 1, or from the end, for 2, as Plan 9's seek.  Return the new
/// offset, or -1.
pub fn seek(fd: i32, n: i64, kind: i32) -> i64 {
    syscall(SEEK, fd as u64, n as u64, kind as u64, 0, 0, 0) as i64
}

/// Read into `buf` from `fd` at offset `off`, or at the current offset if
/// it's -1.  Return the count read, 0 at the end of the file, or -1.
pub fn pread(fd: i32, buf: &mut [u8], off: i64) -> isize {
    // SAFETY: buf describes writable memory for its length.
    unsafe { pread_raw(fd, buf.as_mut_ptr(), buf.len(), off) }
}

/// Read into C object storage that need not have been initialized. No
/// Rust reference to uninitialized bytes is formed.
/// # Safety
/// `buf` must describe `len` writable bytes of userspace memory for the
/// duration of this syscall.
pub unsafe fn pread_raw(fd: i32, buf: *mut u8, len: usize, off: i64) -> isize {
    syscall(PREAD, fd as u64, buf.addr() as u64, len as u64, off as u64, 0, 0) as isize
}

/// Read into `buf` from `fd`, as Plan 9's read: pread at the current offset.
pub fn read(fd: i32, buf: &mut [u8]) -> isize {
    pread(fd, buf, -1)
}

/// Write `buf` to `fd` at offset `off`, or at the current offset if it's -1.
/// Return the count written, or -1.
pub fn pwrite(fd: i32, buf: &[u8], off: i64) -> isize {
    // SAFETY: buf describes readable memory for its length.
    unsafe { pwrite_raw(fd, buf.as_ptr(), buf.len(), off) }
}

/// C object representations can contain uninitialized padding. Pass the
/// address to the kernel without constructing a Rust byte slice.
///
/// # Safety
/// `buf` must describe `len` readable bytes of userspace memory for the
/// duration of this syscall.
pub unsafe fn pwrite_raw(fd: i32, buf: *const u8, len: usize, off: i64) -> isize {
    syscall(PWRITE, fd as u64, buf.addr() as u64, len as u64, off as u64, 0, 0) as isize
}

/// Write `buf` to `fd`, as Plan 9's write: pwrite at the current offset.
pub fn write(fd: i32, buf: &[u8]) -> isize {
    pwrite(fd, buf, -1)
}

/// Make a pipe, as Plan 9's pipe: the two descriptors are written to
/// `fds`, the read end first and the write end second, as syspipe writes
/// data and data1.  Return 0, or -1.
pub fn pipe(fds: &mut [i32; 2]) -> i32 {
    syscall(PIPE, fds.as_mut_ptr().addr() as u64, 0, 0, 0, 0, 0) as i32
}

/// Make a pipe with a creation `mode` (r9 extension, #364):
/// OCEXEC and ONONBLOCK, alone or together, are applied to both
/// ends' channels in the kernel before either descriptor is
/// published, so no sibling sharing the fd group can observe or
/// exec with an unflagged end — the atomicity pipe2(O_CLOEXEC)
/// exists for, which pipe-then-fcntl cannot give. A separate
/// PIPEMODE syscall, so legacy pipe()'s ABI is unchanged. Any
/// other mode bit fails with -1 and publishes nothing.
/// Return 0, or -1.
pub fn pipe_mode(fds: &mut [i32; 2], mode: u32) -> i32 {
    syscall(PIPEMODE, fds.as_mut_ptr().addr() as u64, u64::from(mode), 0, 0, 0, 0) as i32
}

/// Wait for read readiness, without consuming data. The mask uses one
/// bit per fd; include a cancellation pipe for immediate cancellation.
/// Zero timeout takes a snapshot; -1 waits indefinitely. Returns the
/// ready mask, zero on timeout, or -1 on error. Pipe data and native
/// /net TCP/UDP data and TCP listen files support readiness;
/// unsupported devices return an error.
pub fn waitread(mask: u64, timeout_ms: i64) -> i64 {
    syscall(WAITREAD, mask, timeout_ms as u64, 0, 0, 0, 0) as i64
}

/// Set or clear OAPPEND on `fd`'s channel, as fcntl F_SETFL
/// toggles O_APPEND: the flag is the channel's, shared by
/// every descriptor naming it. Setting it on a device that
/// cannot append atomically (a mounted tree, the boot tree,
/// proc, net) fails with -1 and touches nothing; clearing it
/// always succeeds — except on a path-only (OPATH)
/// descriptor, whose status flags are immutable after open
/// and which refuses either toggle. Return 0, or -1.
pub fn fdctl_append(fd: i32, append: bool) -> i32 {
    syscall(FDCTL, fd as u64, FDCTL_APPEND, u64::from(append), 0, 0, 0) as i32
}

/// Set or clear ONONBLOCK on `fd`'s channel, as fcntl F_SETFL
/// toggles O_NONBLOCK: the flag is the channel's, shared by
/// every descriptor naming it. Setting it on a device whose
/// I/O may block (a mounted tree, the console, a pipe) fails
/// with -1 and touches nothing; clearing it always succeeds
/// — except on a path-only (OPATH) descriptor, as
/// fdctl_append. Return 0, or -1.
pub fn fdctl_nonblock(fd: i32, nonblock: bool) -> i32 {
    syscall(FDCTL, fd as u64, FDCTL_NONBLOCK, u64::from(nonblock), 0, 0, 0) as i32
}

/// Set or clear OCEXEC on `fd`'s channel, as fcntl F_SETFD
/// toggles FD_CLOEXEC: the flag is the channel's, shared by
/// every descriptor naming it, so dup aliases share it as
/// they share OAPPEND/ONONBLOCK. A path-only (OPATH)
/// descriptor refuses, as fdctl_append. Return 0, or -1.
pub fn fdctl_cexec(fd: i32, cexec: bool) -> i32 {
    syscall(FDCTL, fd as u64, FDCTL_CEXEC, u64::from(cexec), 0, 0, 0) as i32
}

/// Serve the file tree the directory on `rootfd` names on the
/// connection on `connfd`, as exportfs does: read 9P T-messages,
/// dispatch them on the tree, and write the R-messages back, until
/// the connection closes, when it returns 0, or -1.
pub fn serve(connfd: i32, rootfd: i32) -> i64 {
    syscall(SERVE, connfd as u64, rootfd as u64, 0, 0, 0, 0) as i64
}

/// Make a new process, or change this one's resources, as `flags` say, as
/// Plan 9's rfork.  With RFPROC, return the child's pid in the parent and 0
/// in the child; without it, 0.  Return -1 on failure.
pub fn rfork(flags: u32) -> i32 {
    syscall(RFORK, flags.into(), 0, 0, 0, 0, 0) as i32
}

/// Start a child with a copy of this process's memory and descriptors, as
/// Plan 9's fork: rfork(RFFDG|RFREND|RFPROC).
pub fn fork() -> i32 {
    rfork(RFFDG | RFREND | RFPROC)
}

/// Replace this process's program with the file `name`, run with `argv`, as
/// Plan 9's exec. It returns only on failure, with -1. The temporary
/// argv pointer array is released by Vec on failure; on success the
/// whole previous address space is replaced.
pub fn exec(name: &CStr, argv: &[&CStr]) -> i32 {
    let mut ptrs: Vec<*const c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(core::ptr::null());
    syscall(EXEC, name.as_ptr().addr() as u64, ptrs.as_ptr().addr() as u64, 0, 0, 0, 0) as i32
}

/// Wait for a child's exit, and write it into `buf` as Plan 9's await
/// does: "pid utime stime rtime msg", the message quoted, NUL-terminated
/// and truncated to fit.  Return its length, or -1.  It keeps Plan 9's
/// name, which is a keyword in Rust, so it's a raw identifier.
pub fn r#await(buf: &mut [u8]) -> i32 {
    syscall(AWAIT, buf.as_mut_ptr().addr() as u64, buf.len() as u64, 0, 0, 0, 0) as i32
}

/// Wait for a child's exit, as Plan 9's wait: await's text parsed into a
/// Waitmsg.  None if there's no child to wait for, or the text doesn't
/// parse, which sets the error string.
pub fn wait() -> Option<Waitmsg> {
    let mut buf = [0; 512];
    let n = usize::try_from(r#await(&mut buf[..511])).ok()?;
    let w = parse_waitmsg(&mut buf[..n]);
    if w.is_none() {
        werrstr("couldn't parse wait message");
    }
    w
}

/// Sleep while the aligned u32 at `addr` equals `expected`, as the
/// WORDWAIT syscall (#309): the kernel re-checks the word under its
/// wait-queue lock, so a word_wake between the caller's check and
/// this call cannot be lost. `timeout_ms` -1 waits indefinitely, 0
/// only checks. Return 0 when woken or the value already differs,
/// 1 on timeout, -1 on error (see errstr).
///
/// # Safety
/// `addr` must point at a readable, 4-byte-aligned u32 in this
/// address space for the duration of the call.
pub unsafe fn word_wait(addr: *const u32, expected: u32, timeout_ms: i64) -> i64 {
    syscall(WORDWAIT, addr.addr() as u64, expected.into(), timeout_ms as u64, 0, 0, 0) as i64
}

/// Wake at most `n` word_wait sleepers on `addr` in this address
/// space, oldest first (WORDWAKE, #309); n of u32::MAX wakes all.
/// Return how many woke, or -1 on error.
///
/// # Safety
/// As word_wait.
pub unsafe fn word_wake(addr: *const u32, n: u32) -> i64 {
    syscall(WORDWAKE, addr.addr() as u64, n.into(), 0, 0, 0, 0) as i64
}

/// Set the process's error string to `msg`, truncated to ERRMAX - 1 bytes, as
/// Plan 9's werrstr.
pub fn werrstr(msg: &str) {
    let mut buf = [0; ERRMAX];
    let n = msg.len().min(ERRMAX - 1);
    buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
    errstr(&mut buf);
}

/// Put the process to sleep for at least `ms` milliseconds, as Plan 9's
/// sleep: the SLEEP syscall.  Zero or negative yields the CPU instead of
/// sleeping. Returns 0 on success or -1 if a positive delay cannot be
/// represented as a monotonic timer deadline (see errstr).
pub fn sleep(ms: i64) -> i64 {
    syscall(SLEEP, ms as u64, 0, 0, 0, 0, 0) as i64
}

/// Swap the process's error string with the NUL-terminated string in `buf`,
/// as Plan 9's errstr.  Both are truncated to fit `buf`.  Return 0, or -1.
pub fn errstr(buf: &mut [u8]) -> i32 {
    syscall(ERRSTR, buf.as_mut_ptr().addr() as u64, buf.len() as u64, 0, 0, 0, 0) as i32
}

/// Copy the process's error string into `buf`, NUL-terminated and truncated
/// to fit, leaving it unchanged, as Plan 9's rerrstr: errstr twice.
pub fn rerrstr(buf: &mut [u8]) {
    let mut tmp = [0; ERRMAX];
    errstr(&mut tmp);
    let n = tmp.iter().position(|&b| b == 0).unwrap_or(0).min(buf.len().saturating_sub(1));
    if let Some(dst) = buf.get_mut(..=n) {
        dst[..n].copy_from_slice(&tmp[..n]);
        dst[n] = 0;
    }
    errstr(&mut tmp);
}

/// The process's error string, formatted as Plan 9's %r: it's read with
/// rerrstr, so it's unchanged.
pub struct Errstr;

impl fmt::Display for Errstr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut buf = [0; ERRMAX];
        rerrstr(&mut buf);
        let n = buf.iter().position(|&b| b == 0).unwrap_or(0);
        for chunk in buf[..n].utf8_chunks() {
            f.write_str(chunk.valid())?;
            if !chunk.invalid().is_empty() {
                f.write_str("\u{fffd}")?;
            }
        }
        Ok(())
    }
}

/// Move the end of the bss to `addr`, or return its start if `addr` is 0.
/// Return 0, or -1 if it couldn't be moved.
pub fn brk_(addr: usize) -> isize {
    syscall(BRK_, addr as u64, 0, 0, 0, 0, 0) as isize
}

/// Reserve `len` page-aligned bytes of private address space without
/// allocating data pages. Returns its address, or -1 on failure.
pub fn vmreserve(len: usize) -> isize {
    syscall(VMRESERVE, len as u64, 0, 0, 0, 0, 0) as isize
}

/// Commit a page-aligned uncommitted range within a reservation, zeroed.
/// Returns 0, or -1 without changes on failure.
pub fn vmcommit(base: usize, len: usize) -> i32 {
    syscall(VMCOMMIT, base as u64, len as u64, 0, 0, 0, 0) as i32
}

/// Decommit a page-aligned range, keeping its address reserved. Do not use
/// references to those pages after this succeeds.
/// # Safety
/// No live Rust references may refer into the range.
pub unsafe fn vmdecommit(base: usize, len: usize) -> i32 {
    syscall(VMDECOMMIT, base as u64, len as u64, 0, 0, 0, 0) as i32
}

/// Release an entire reservation and every committed page. The caller must
/// ensure there are no live references into the range.
/// # Safety
/// No live Rust references may refer into the range.
pub unsafe fn vmrelease(base: usize, len: usize) -> i32 {
    syscall(VMRELEASE, base as u64, len as u64, 0, 0, 0, 0) as i32
}

unsafe extern "C" {
    /// The end of the bss, from the linker script.
    static end: u8;
}

/// The current break, or 0 before brk or sbrk has moved it from end.
static BLOC: AtomicUsize = AtomicUsize::new(0);

fn bloc() -> usize {
    match BLOC.load(Ordering::Relaxed) {
        0 => (&raw const end).addr(),
        b => b,
    }
}

/// Set the break to `p`, rounded up to 8 bytes, as Plan 9's brk.
/// Refuse to shrink through the heap's owned arenas.
pub fn brk(p: usize) -> i32 {
    HEAP.with(|state| {
        let Some(bl) = align_up(p, 8) else { return -1 };
        if bl < state.managed_end || brk_(bl) < 0 {
            return -1;
        }
        BLOC.store(bl, Ordering::Relaxed);
        0
    })
}

/// The serialized low-level break operation. Call only while holding the
/// allocator lock; on failure the old break is unchanged.
fn sbrk_locked(n: usize) -> Option<*mut u8> {
    let bl = align_up(bloc(), 8)?;
    let next = bl.checked_add(n)?;
    if brk_(next) < 0 {
        return None;
    }
    BLOC.store(next, Ordering::Relaxed);
    Some(ptr::with_exposed_provenance_mut(bl))
}

/// Grow the break by `n` bytes. Explicit sbrk regions remain outside the
/// managed heap; the same lock serializes them with heap arena growth.
pub fn sbrk(n: usize) -> Option<*mut u8> {
    HEAP.with(|_| sbrk_locked(n))
}

struct HeapState {
    pool: Heap,
    /// Manual brk cannot unmap any previously donated heap arena.
    managed_end: usize,
}

impl HeapState {
    fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        if let Some(data) = self.pool.allocate(layout) {
            return Some(data);
        }
        let size = align_up(Heap::arena_size(layout)?, 4096)?;
        let start = align_up(bloc(), 8)?;
        let base = align_up(start, ALIGN)?;
        let pad = base.checked_sub(start)?;
        let region_end = base.checked_add(size)?;
        sbrk_locked(size.checked_add(pad)?)?;
        self.managed_end = region_end;
        // SAFETY: successful sbrk maps the aligned new region exclusively
        // for this pool. Neither metadata nor growth calls the Rust heap.
        unsafe { self.pool.add_region(ptr::with_exposed_provenance_mut(base), size) };
        self.pool.allocate(layout)
    }
}

struct UserHeap {
    locked: AtomicBool,
    state: UnsafeCell<HeapState>,
}

// SAFETY: all state access (and native break changes) is serialized by
// the non-allocating lock. The r9 syscall returns before the lock releases.
unsafe impl Sync for UserHeap {}

struct Unlock<'a>(&'a AtomicBool);

impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl UserHeap {
    fn with<T>(&self, f: impl FnOnce(&mut HeapState) -> T) -> T {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let _unlock = Unlock(&self.locked);
        // SAFETY: this guard holds the sole mutable access to the state.
        f(unsafe { &mut *self.state.get() })
    }
}

/// Allocate through the same native user heap used by Rust's GlobalAlloc.
/// The caller owns the returned block and can release it with heap_release.
pub fn heap_allocate(layout: Layout) -> Option<NonNull<u8>> {
    HEAP.with(|state| state.allocate(layout))
}

/// # Safety
/// data is a live allocation from this heap, with no outstanding references
/// after release.
pub unsafe fn heap_release(data: NonNull<u8>) {
    HEAP.with(|state| {
        // SAFETY: ownership supplied by caller, access serialized.
        unsafe { state.pool.release(data) }
    });
}

/// Allocate a replacement, copy the common requested byte range, and free
/// the old block only after success. Failure preserves the original block.
///
/// # Safety
/// data is a live allocation from this heap, exclusively owned by caller.
/// On success it must no longer be used.
pub unsafe fn heap_reallocate(data: NonNull<u8>, layout: Layout) -> Option<NonNull<u8>> {
    HEAP.with(|state| {
        // SAFETY: data is still a live allocation, with its original size.
        let old_size = unsafe { Heap::requested(data) };
        let replacement = state.allocate(layout)?;
        // SAFETY: two distinct live allocations; both are at least this
        // long. Raw copy preserves any uninitialized object padding.
        unsafe {
            ptr::copy_nonoverlapping(
                data.as_ptr(),
                replacement.as_ptr(),
                old_size.min(layout.size()),
            );
            state.pool.release(data);
        }
        Some(replacement)
    })
}

// SAFETY: heap_allocate returns disjoint aligned live blocks; release and
// reallocate use the allocation's own size metadata under the same lock.
unsafe impl GlobalAlloc for UserHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        heap_allocate(layout).map_or(ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, data: *mut u8, _layout: Layout) {
        if let Some(data) = NonNull::new(data) {
            unsafe { heap_release(data) };
        }
    }

    unsafe fn realloc(&self, data: *mut u8, old: Layout, size: usize) -> *mut u8 {
        let (Some(data), Ok(layout)) =
            (NonNull::new(data), Layout::from_size_align(size, old.align()))
        else {
            return ptr::null_mut();
        };
        unsafe { heap_reallocate(data, layout) }.map_or(ptr::null_mut(), NonNull::as_ptr)
    }
}

#[cfg_attr(target_os = "none", global_allocator)]
static HEAP: UserHeap = UserHeap {
    locked: AtomicBool::new(false),
    state: UnsafeCell::new(HeapState { pool: Heap::new(), managed_end: 0 }),
};

/// Formatted output to a file descriptor, through a buffer.
struct Out {
    fd: i32,
    buf: [u8; 256],
    n: usize,
}

impl Out {
    fn flush(&mut self) {
        write(self.fd, &self.buf[..self.n]);
        self.n = 0;
    }
}

impl Write for Out {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.n == self.buf.len() {
                self.flush();
            }
            self.buf[self.n] = b;
            self.n += 1;
        }
        Ok(())
    }
}

/// Write `args` to `fd`, as Plan 9's fprint.
pub fn fprint(fd: i32, args: fmt::Arguments) {
    let mut out = Out { fd, buf: [0; 256], n: 0 };
    let _ = out.write_fmt(args);
    out.flush();
}

/// Print to fd 1, as Plan 9's print.
#[macro_export]
macro_rules! print {
    ($($args:tt)*) => {
        $crate::fprint(1, format_args!($($args)*))
    };
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    fprint(2, format_args!("panic: {}\n", info.message()));
    exits("panic")
}

// Experimental native r9 std PAL linkage; reuse existing heap and syscall ABI.
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    let Ok(argc) = i32::try_from(argc) else {
        exits("too many arguments");
    };
    let status = unsafe { main(argc, argv) };
    r9_std_exit(status)
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
extern "C" fn r9_std_exit(code: i32) -> ! {
    exits(if code == 0 { "" } else { "std program error" })
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
extern "C" fn r9_std_allocate(size: usize, align: usize) -> *mut u8 {
    Layout::from_size_align(size, align)
        .ok()
        .and_then(heap_allocate)
        .map_or(ptr::null_mut(), NonNull::as_ptr)
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_release(p: *mut u8) {
    if let Some(p) = NonNull::new(p) {
        unsafe {
            heap_release(p);
        }
    }
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_reallocate(p: *mut u8, size: usize, align: usize) -> *mut u8 {
    let (Some(p), Ok(layout)) = (NonNull::new(p), Layout::from_size_align(size, align)) else {
        return ptr::null_mut();
    };
    unsafe { heap_reallocate(p, layout) }.map_or(ptr::null_mut(), NonNull::as_ptr)
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_read(fd: i32, p: *mut u8, len: usize) -> isize {
    unsafe { pread_raw(fd, p, len, -1) }
}
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_write(fd: i32, p: *const u8, len: usize) -> isize {
    unsafe { pwrite_raw(fd, p, len, -1) }
}
/// Fill the entire output from the native console random device. Direct
/// # names don't cross mounts, so a replaced /dev can't substitute bytes.
pub fn secure_random(buf: &mut [u8]) -> bool {
    // SAFETY: buf is a valid writable slice.
    unsafe { secure_random_raw(buf.as_mut_ptr(), buf.len()) }
}

/// # Safety
/// The caller must supply a writable range of len bytes (possibly uninitialized).
unsafe fn secure_random_raw(p: *mut u8, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let fd = open(c"#c/random", OREAD | OCEXEC);
    if fd < 0 {
        return false;
    }
    let mut done = 0;
    while done < len {
        // SAFETY: the caller guarantees the entire buffer; done < len.
        let n = unsafe { pread_raw(fd, p.add(done), len - done, -1) };
        if n <= 0 || n as usize > len - done {
            break;
        }
        done += n as usize;
    }
    let _ = close(fd);
    if done != len {
        // Do not return partially filled output as entropy.
        unsafe { p.write_bytes(0, len) };
        return false;
    }
    true
}

#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_std_secure_random(p: *mut u8, len: usize) -> bool {
    unsafe { secure_random_raw(p, len) }
}

#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
extern "C" fn r9_std_errno() -> i32 {
    let mut buf = [0u8; ERRMAX];
    rerrstr(&mut buf);
    match &buf[..buf.iter().position(|&b| b == 0).unwrap_or(buf.len())] {
        b"" => 0,
        b"fd out of range or not open" | b"inappropriate use of fd" => 9,
        b"bad arg in system call" => 22,
        b if b.ends_with(b"file does not exist") => 2,
        b if b.ends_with(b"permission denied") => 13,
        _ => 5,
    }
}

// Compiler/libcore C string primitive on r9 std. Volatile load avoids
// recognizing the loop as a recursive call to libc strlen.
#[cfg(target_os = "r9")]
#[unsafe(no_mangle)]
unsafe extern "C" fn strlen(s: *const u8) -> usize {
    let mut len = 0;
    while unsafe { s.add(len).read_volatile() } != 0 {
        len += 1;
    }
    len
}
