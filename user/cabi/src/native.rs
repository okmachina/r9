//! C ABI adapter, not a second implementation of the Plan 9 I/O or math
//! subsystem. All I/O and exit go through r9-libc. Four memory primitives
//! (memcpy, memmove, memset, memcmp) come from Rust compiler-builtins.

use core::alloc::Layout;
use core::ffi::{c_char, c_int, c_long, c_void};
use core::ptr;
use core::ptr::NonNull;
use core::slice;

const EIO: c_int = 5;
const EBADF: c_int = 9;
const ENOMEM: c_int = 12;
const EINVAL: c_int = 22;
const ENOSYS: c_int = 38;
const EOVERFLOW: c_int = 75;
const EOF: c_int = -1;

// r9 has processes, but no supported C thread/TLS ABI. This storage and
// the unbuffered stream state are for the one-thread-per-process subset.
static mut ERRNO: c_int = 0;

fn set_errno(error: c_int) {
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
extern "C" fn _Exit(status: c_int) -> ! {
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

/// FILE remains opaque to C callers. No buffering or dynamically allocated
/// files: the first slice covers the three inherited descriptors.
struct Stream {
    fd: c_int,
    failed: bool,
}
static mut IN: Stream = Stream { fd: 0, failed: false };
static mut OUT: Stream = Stream { fd: 1, failed: false };
static mut ERR: Stream = Stream { fd: 2, failed: false };

#[unsafe(no_mangle)]
static mut stdin: *mut Stream = &raw mut IN;
#[unsafe(no_mangle)]
static mut stdout: *mut Stream = &raw mut OUT;
#[unsafe(no_mangle)]
static mut stderr: *mut Stream = &raw mut ERR;

/// Validate an opaque pointer without dereferencing arbitrary memory.
fn stream(file: *mut Stream) -> Option<&'static mut Stream> {
    if file == &raw mut IN || file == &raw mut OUT || file == &raw mut ERR {
        // SAFETY: pointers are to the static stream objects; calls are
        // not reentrant and the platform has no C thread support.
        Some(unsafe { &mut *file })
    } else {
        set_errno(EBADF);
        None
    }
}

fn transfer_size(size: usize, count: usize, stream: &mut Stream) -> Option<usize> {
    let bytes = size.checked_mul(count).filter(|&n| n <= isize::MAX as usize);
    if bytes.is_none() {
        stream.failed = true;
        set_errno(EOVERFLOW);
    }
    bytes
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fwrite(
    input: *const c_void,
    size: usize,
    count: usize,
    file: *mut Stream,
) -> usize {
    if size == 0 || count == 0 {
        return 0;
    }
    let Some(s) = stream(file) else { return 0 };
    let Some(total) = transfer_size(size, count, s) else { return 0 };
    if s.fd == 0 {
        s.failed = true;
        set_errno(EBADF);
        return 0;
    }
    let mut done = 0;
    while done < total {
        // SAFETY: C promises total readable bytes of object representation.
        // No Rust slice is formed from potentially uninitialized padding.
        let n = unsafe { libc::pwrite_raw(s.fd, input.cast::<u8>().add(done), total - done, -1) };
        if n <= 0 || n as usize > total - done {
            s.failed = true;
            set_errno(EIO);
            break;
        }
        done += n as usize;
    }
    done / size
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fputs(text: *const c_char, file: *mut Stream) -> c_int {
    // SAFETY: caller supplies a valid C string.
    let n = unsafe { strlen(text) };
    let Some(s) = stream(file) else { return EOF };
    if s.fd == 0 {
        s.failed = true;
        set_errno(EBADF);
        return EOF;
    }
    if unsafe { fwrite(text.cast(), 1, n, file) } == n { 0 } else { EOF }
}

#[unsafe(no_mangle)]
extern "C" fn fputc(c: c_int, file: *mut Stream) -> c_int {
    let byte = c as u8;
    // SAFETY: one initialized byte lives until fwrite returns.
    if unsafe { fwrite((&raw const byte).cast(), 1, 1, file) } == 1 {
        c_int::from(byte)
    } else {
        EOF
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn puts(text: *const c_char) -> c_int {
    // SAFETY: caller supplies a C string; stdout is initialized.
    if unsafe { fputs(text, stdout) } == EOF || fputc(b'\n'.into(), unsafe { stdout }) == EOF {
        EOF
    } else {
        0
    }
}

#[unsafe(no_mangle)]
extern "C" fn putchar(c: c_int) -> c_int {
    // SAFETY: static stream pointer is initialized and single-threaded.
    fputc(c, unsafe { stdout })
}

#[unsafe(no_mangle)]
extern "C" fn ferror(file: *mut Stream) -> c_int {
    stream(file).map_or(1, |s| c_int::from(s.failed))
}

#[unsafe(no_mangle)]
extern "C" fn clearerr(file: *mut Stream) {
    if let Some(s) = stream(file) {
        s.failed = false;
    }
}

#[unsafe(no_mangle)]
extern "C" fn fileno(file: *mut Stream) -> c_int {
    stream(file).map_or(-1, |s| s.fd)
}

#[unsafe(no_mangle)]
extern "C" fn fflush(file: *mut Stream) -> c_int {
    // There is no pending buffered data. NULL means flush all output
    // streams, and succeeds; input flushing is explicitly unsupported.
    if file.is_null() {
        return 0;
    }
    match stream(file) {
        Some(s) if s.fd != 0 => 0,
        Some(_) => {
            set_errno(EINVAL);
            EOF
        }
        None => EOF,
    }
}
