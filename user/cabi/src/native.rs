//! C ABI adapter, not a second implementation of the Plan 9 I/O or math
//! subsystem. All I/O and exit go through r9-libc. Four memory primitives
//! (memcpy, memmove, memset, memcmp) come from Rust compiler-builtins.

use core::alloc::Layout;
use core::ffi::{c_char, c_int, c_long, c_void};
use core::ptr;
use core::ptr::NonNull;
use core::slice;

pub(super) const EIO: c_int = 5;
pub(super) const EBADF: c_int = 9;
pub(super) const ENOMEM: c_int = 12;
pub(super) const EINVAL: c_int = 22;
pub(super) const EMFILE: c_int = 24;
const ENOSYS: c_int = 38;
pub(super) const EOVERFLOW: c_int = 75;

// r9 has processes, but no supported C thread/TLS ABI. This storage and
// the unbuffered stream state are for the one-thread-per-process subset.
static mut ERRNO: c_int = 0;

pub(super) fn set_errno(error: c_int) {
    // SAFETY: no concurrent C threads in this ABI.
    unsafe { ERRNO = error };
}

#[unsafe(no_mangle)]
extern "C" fn __errno_location() -> *mut c_int {
    &raw mut ERRNO
}

/// Caller provides a valid, NUL-terminated C string.
#[unsafe(no_mangle)]
unsafe extern "C" fn strlen(s: *const c_char) -> usize {
    let mut len = 0;
    // SAFETY: the caller guarantees readable memory up to the first NUL.
    // Volatile loads prevent LLVM replacing the implementation with a
    // recursive call to strlen.
    while unsafe { s.add(len).read_volatile() } != 0 {
        len += 1;
    }
    len
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strnlen(s: *const c_char, count: usize) -> usize {
    let mut len = 0;
    // SAFETY: read no more than count bytes or the first NUL.
    while len < count && unsafe { s.add(len).read() } != 0 {
        len += 1;
    }
    len
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memchr(s: *const c_void, c: c_int, count: usize) -> *mut c_void {
    if count == 0 {
        return ptr::null_mut();
    }
    // SAFETY: caller provides count readable bytes.
    let bytes = unsafe { slice::from_raw_parts(s.cast::<u8>(), count) };
    bytes.iter().position(|&b| b == c as u8).map_or(ptr::null_mut(), |i| {
        // SAFETY: position was found inside the slice.
        unsafe { s.cast::<u8>().add(i).cast_mut().cast() }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strncmp(a: *const c_char, b: *const c_char, count: usize) -> c_int {
    for i in 0..count {
        // SAFETY: each string has count readable bytes or an earlier NUL.
        let (a, b) = unsafe { (a.cast::<u8>().add(i).read(), b.cast::<u8>().add(i).read()) };
        if a != b || a == 0 {
            return c_int::from(a) - c_int::from(b);
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strcmp(a: *const c_char, b: *const c_char) -> c_int {
    // SAFETY: both inputs are NUL-terminated.
    unsafe { strncmp(a, b, usize::MAX) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strchr(s: *const c_char, c: c_int) -> *mut c_char {
    // SAFETY: caller supplies a NUL-terminated string.
    let len = unsafe { strlen(s) };
    // SAFETY: include the terminator, which is also a valid match.
    unsafe { memchr(s.cast(), c, len + 1).cast() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strrchr(s: *const c_char, c: c_int) -> *mut c_char {
    // SAFETY: caller supplies a NUL-terminated string.
    let len = unsafe { strlen(s) };
    let bytes = unsafe { slice::from_raw_parts(s.cast::<u8>(), len + 1) };
    bytes.iter().rposition(|&b| b == c as u8).map_or(ptr::null_mut(), |i| {
        // SAFETY: i is inside bytes, including the terminator.
        unsafe { s.add(i).cast_mut() }
    })
}

#[unsafe(no_mangle)]
extern "C" fn strerror(error: c_int) -> *mut c_char {
    let s = match error {
        0 => c"Success",
        EIO => c"I/O error",
        EBADF => c"Bad file descriptor",
        ENOMEM => c"Out of memory",
        EINVAL => c"Invalid argument",
        EMFILE => c"Too many open files",
        ENOSYS => c"Function not implemented",
        EOVERFLOW => c"Value too large",
        _ => c"Unknown error",
    };
    s.as_ptr().cast_mut()
}

// The 64-bit r9 C ABI guarantees 16-byte fundamental alignment.
// The Rust GlobalAlloc and every C allocation use the same native heap.
const MALLOC_ALIGN: usize = 16;

fn allocate(size: usize, align: usize) -> *mut c_void {
    let Ok(layout) = Layout::from_size_align(size, align) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    match libc::heap_allocate(layout) {
        Some(p) => p.as_ptr().cast(),
        None => {
            set_errno(ENOMEM);
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn malloc(size: usize) -> *mut c_void {
    allocate(size, MALLOC_ALIGN)
}

#[unsafe(no_mangle)]
extern "C" fn calloc(count: usize, size: usize) -> *mut c_void {
    let Some(total) = count.checked_mul(size) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    let data = malloc(total);
    if !data.is_null() {
        // SAFETY: malloc allocated at least total writable bytes.
        unsafe { data.cast::<u8>().write_bytes(0, total) };
    }
    data
}

#[unsafe(no_mangle)]
extern "C" fn aligned_alloc(alignment: usize, size: usize) -> *mut c_void {
    if !alignment.is_power_of_two() || !size.is_multiple_of(alignment) {
        set_errno(EINVAL);
        return ptr::null_mut();
    }
    allocate(size, alignment.max(MALLOC_ALIGN))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn free(data: *mut c_void) {
    if let Some(data) = NonNull::new(data.cast::<u8>()) {
        // SAFETY: C caller supplies a live block from the shared heap.
        unsafe { libc::heap_release(data) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn realloc(data: *mut c_void, size: usize) -> *mut c_void {
    let Some(data) = NonNull::new(data.cast::<u8>()) else {
        return malloc(size);
    };
    // Explicit r9 behavior (as Plan 9 realloc): free on zero.
    if size == 0 {
        unsafe { libc::heap_release(data) };
        return ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(size, MALLOC_ALIGN) else {
        set_errno(ENOMEM);
        return ptr::null_mut();
    };
    // SAFETY: C guarantees a live, exclusively owned block from this heap.
    match unsafe { libc::heap_reallocate(data, layout) } {
        Some(p) => p.as_ptr().cast(),
        None => {
            set_errno(ENOMEM);
            ptr::null_mut()
        }
    }
}

/// An immediate exit, not ISO C exit (which would run atexit handlers).
#[unsafe(no_mangle)]
pub(super) extern "C" fn _Exit(status: c_int) -> ! {
    libc::exits(if status == 0 { "" } else { "C exit failure" })
}

#[unsafe(no_mangle)]
extern "C" fn abort() -> ! {
    libc::exits("C abort")
}

/// The native r9 user linker/ELF page size is 4 KiB. The only sysconf
/// selector supported by our own header is _SC_PAGESIZE.
#[unsafe(no_mangle)]
extern "C" fn sysconf(name: c_int) -> c_long {
    if name == 1 {
        4096
    } else {
        set_errno(EINVAL);
        -1
    }
}

#[unsafe(no_mangle)]
extern "C" fn sqrt(x: f64) -> f64 {
    libc::sqrt(x)
}

/// The existing Plan 9 math function handles finite values; adapt the
/// C ABI's signed-zero, infinity and NaN cases explicitly.
#[unsafe(no_mangle)]
unsafe extern "C" fn modf(x: f64, integer: *mut f64) -> f64 {
    let mut i = x;
    let fraction = if x.is_nan() {
        x
    } else if x.is_infinite() {
        0.0_f64.copysign(x)
    } else {
        let f = libc::modf(x, &mut i);
        if f == 0.0 { f.copysign(x) } else { f }
    };
    // SAFETY: caller supplies room for one double.
    unsafe { integer.write(i) };
    fraction
}

#[repr(C)]
struct Timespec {
    tv_sec: c_long,
    tv_nsec: c_long,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn clock_gettime(clock: c_int, out: *mut Timespec) -> c_int {
    // CLOCK_MONOTONIC = 1. Do not misrepresent boot-relative time as UTC.
    if clock != 1 {
        set_errno(if clock == 0 { ENOSYS } else { EINVAL });
        return -1;
    }
    if out.is_null() {
        set_errno(EINVAL);
        return -1;
    }
    let fd = libc::open(c"#c/time", libc::OREAD);
    if fd < 0 {
        set_errno(EIO);
        return -1;
    }
    // The native file returns a fixed-width 78-byte text record.
    // Read a complete single snapshot; a short read is an error rather
    // than joining fields from different clock samples.
    let mut buf = [0_u8; 128];
    let n = libc::read(fd, &mut buf);
    let close = libc::close(fd);
    if n != 78 || close < 0 {
        set_errno(EIO);
        return -1;
    }
    let Some((sec, nsec)) = crate::clock::monotonic_time(&buf[..78]) else {
        set_errno(EOVERFLOW);
        return -1;
    };
    // SAFETY: caller supplied a writable timespec.
    unsafe { out.write(Timespec { tv_sec: sec, tv_nsec: nsec }) };
    0
}

// --- Native Plan 9 fd surface for the LibCore event loop (#151) --------
// Deliberately r9_-named, not POSIX: pipe ends are bidirectional Plan 9
// ends, fork is rfork, and readiness is the native waitread (#152), not
// poll. The event loop in tools/ladybird/event_loop.cpp is the consumer;
// errors are coarse (EIO, or EBADF/EINVAL for arguments this layer can
// check itself).

/// Make a pipe, as Plan 9's pipe: two bidirectional ends in `fds`.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_pipe(fds: *mut c_int) -> c_int {
    if fds.is_null() {
        set_errno(EINVAL);
        return -1;
    }
    let mut pair = [0_i32; 2];
    if libc::pipe(&mut pair) < 0 {
        set_errno(EIO);
        return -1;
    }
    // SAFETY: caller supplies room for two ints.
    unsafe {
        fds.write(pair[0]);
        fds.add(1).write(pair[1]);
    }
    0
}

/// Read up to `len` bytes from `fd` at its current offset, blocking as
/// Plan 9's read does. Return the count, 0 at end of file, or -1.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_read(fd: c_int, buf: *mut c_void, len: usize) -> c_long {
    if fd < 0 {
        set_errno(EBADF);
        return -1;
    }
    if buf.is_null() && len > 0 {
        set_errno(EINVAL);
        return -1;
    }
    // SAFETY: caller supplies `len` writable bytes; pread_raw forms no
    // Rust reference to the possibly uninitialized C storage.
    let n = unsafe { libc::pread_raw(fd, buf.cast::<u8>(), len, -1) };
    if n < 0 {
        set_errno(EIO);
    }
    n as c_long
}

/// Write `len` bytes to `fd` at its current offset, blocking as Plan
/// 9's write does. Return the count written, or -1.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_write(fd: c_int, buf: *const c_void, len: usize) -> c_long {
    if fd < 0 {
        set_errno(EBADF);
        return -1;
    }
    if buf.is_null() && len > 0 {
        set_errno(EINVAL);
        return -1;
    }
    // SAFETY: caller supplies `len` readable bytes; pwrite_raw forms no
    // Rust reference to C object storage that may hold padding.
    let n = unsafe { libc::pwrite_raw(fd, buf.cast::<u8>(), len, -1) };
    if n < 0 {
        set_errno(EIO);
    }
    n as c_long
}

/// Close `fd`, as Plan 9's close. Return 0, or -1.
#[unsafe(no_mangle)]
extern "C" fn r9_close(fd: c_int) -> c_int {
    if fd < 0 {
        set_errno(EBADF);
        return -1;
    }
    if libc::close(fd) < 0 {
        set_errno(EIO);
        return -1;
    }
    0
}

/// Fork a helper process: rfork(RFPROC|RFFDG|RFREND|RFNOWAIT), Plan
/// 9's fork plus RFNOWAIT so event-loop helpers are reaped by the
/// kernel and the parent never waits for them. Return the child's pid
/// in the parent, 0 in the child, or -1. The child shares no memory
/// with the parent (no RFMEM; there are no threads yet, #143) and must
/// leave via _Exit, never return into C++ destructors.
#[unsafe(no_mangle)]
extern "C" fn r9_fork() -> c_int {
    let pid = libc::rfork(libc::RFPROC | libc::RFFDG | libc::RFREND | libc::RFNOWAIT);
    if pid < 0 {
        set_errno(EIO);
    }
    pid
}

/// Sleep at least `ms` milliseconds, as Plan 9's sleep: zero or
/// negative yields. Return 0.
#[unsafe(no_mangle)]
extern "C" fn r9_sleep(ms: c_long) -> c_long {
    libc::sleep(ms) as c_long
}

/// Wait for read readiness without consuming data, over the native
/// waitread (#152): bit n of `mask` names descriptor n. A zero
/// `timeout_ms` takes a snapshot, -1 waits indefinitely, and a
/// positive timeout is bounded by the kernel (at most u32::MAX ms;
/// callers chunk longer waits and recompute the remainder). Return
/// the ready subset of `mask`, 0 on timeout, or -1 on error (empty
/// or out-of-range mask, bad timeout, a descriptor not open for
/// reading, or a device with no readiness yet — pipe data files are
/// the supported case). Readiness is advisory: it reserves no bytes
/// against another reader.
#[unsafe(no_mangle)]
extern "C" fn r9_waitread(mask: u64, timeout_ms: c_long) -> c_long {
    let ready = libc::waitread(mask, timeout_ms);
    if ready < 0 {
        set_errno(EINVAL);
    }
    ready as c_long
}
