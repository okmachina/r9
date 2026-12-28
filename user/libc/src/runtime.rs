//! The rest of the user library: the program's entry, system calls and a
//! heap, present only on r9.

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{CStr, c_char};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicUsize, Ordering};

use sys::{
    AWAIT, BIND, BRK_, CHDIR, CLOSE, CREATE, DUP, ERRSTR, EXEC, EXITS, FSTAT, FWSTAT, MOUNT, OPEN,
    PIPE, PREAD, PWRITE, REMOVE, RFORK, SEEK, SERVE, SLEEP, STAT, UNMOUNT, WSTAT,
};

use crate::wait::{Waitmsg, parse_waitmsg};

pub use sys::{ERRMAX, OCEXEC, OEXEC, ORCLOSE, ORDWR, OREAD, OTRUNC, OWRITE};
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
    fn main(argc: usize, argv: *const *const u8);
}

/// The program's entry. The kernel passes argc and argv using the target's
/// C calling convention, with the expected stack alignment and nothing to
/// return to. If main returns, exit with "main", as Plan 9's _main does.
#[unsafe(no_mangle)]
extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: the program defines main, and argv is what the kernel pushed.
    unsafe { main(argc, argv) };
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
/// OCEXEC and ORCLOSE or'ed in, as Plan 9's open.  Return the lowest free
/// fd, or -1.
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
    syscall(PREAD, fd as u64, buf.as_mut_ptr().addr() as u64, buf.len() as u64, off as u64, 0, 0)
        as isize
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
/// Plan 9's exec.  It returns only on failure, with -1.  The array of
/// pointers it passes is on the heap, which never frees, so a failed exec
/// leaves it there: a caller execs in a child that exits when it fails.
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
/// sleeping.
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

/// Set the break to `p`, rounded up to 8 bytes, as Plan 9's brk.  Return 0, or
/// -1 if it couldn't be set.
pub fn brk(p: usize) -> i32 {
    let bl = p.next_multiple_of(8);
    if brk_(bl) < 0 {
        return -1;
    }
    BLOC.store(bl, Ordering::Relaxed);
    0
}

/// Grow the break by `n` bytes, from the current break rounded up to 8 bytes,
/// as Plan 9's sbrk.  Return the start of the new memory, or None.
pub fn sbrk(n: usize) -> Option<*mut u8> {
    let bl = bloc().next_multiple_of(8);
    if brk_(bl.checked_add(n)?) < 0 {
        return None;
    }
    BLOC.store(bl + n, Ordering::Relaxed);
    Some(bl as *mut u8)
}

/// The heap: memory from sbrk, which is never freed.
struct Brk;

// SAFETY: alloc returns new memory from sbrk, aligned as asked, which no
// other allocation overlaps.
unsafe impl GlobalAlloc for Brk {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let start = bloc().next_multiple_of(8);
        let pad = start.next_multiple_of(layout.align()) - start;
        match sbrk(pad + layout.size()) {
            // SAFETY: the pad bytes are within what sbrk returned.
            Some(p) => unsafe { p.add(pad) },
            None => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static HEAP: Brk = Brk;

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

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    fprint(2, format_args!("panic: {}\n", info.message()));
    exits("panic")
}
