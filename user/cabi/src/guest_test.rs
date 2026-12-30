//! Fixture-only cross-language proof. The Rust alloc/dealloc entry points
//! must share precisely the C ABI's allocator and release metadata.
extern crate alloc;

use alloc::alloc::{Layout, alloc, dealloc};
use core::ffi::c_void;

#[unsafe(no_mangle)]
extern "C" fn r9_heap_test_rust_alloc(size: usize) -> *mut c_void {
    if size == 0 {
        return core::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(size, 16) else {
        return core::ptr::null_mut();
    };
    // SAFETY: layout is valid and nonzero in the caller.
    let p = unsafe { alloc(layout) };
    if !p.is_null() {
        unsafe { p.write_bytes(0x79, size) };
    }
    p.cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_heap_test_rust_free(data: *mut c_void, size: usize) {
    let layout = Layout::from_size_align(size, 16).unwrap();
    // SAFETY: the fixture supplies a still-live block of the matching
    // C ABI layout from the shared user allocator.
    unsafe { dealloc(data.cast::<u8>(), layout) };
}

// Exercise the actual native process ABI without exporting an incomplete
// POSIX fork/exec/wait interface from the production C library.
#[unsafe(no_mangle)]
extern "C" fn r9_tls_test_fork() -> i32 {
    libc::fork()
}

#[unsafe(no_mangle)]
extern "C" fn r9_tls_test_wait(pid: i32) -> bool {
    libc::wait().is_some_and(|w| w.pid == pid && w.msg().is_empty())
}

/// Whether no child exit is queued or awaited: after joining
/// pthreads (RFNOWAIT, so their exits never enter this queue) and
/// waiting the one real child, a further wait must find nothing
/// rather than a pthread's pid/status (#309).
#[unsafe(no_mangle)]
extern "C" fn r9_tls_test_wait_none() -> bool {
    libc::wait().is_none()
}

#[unsafe(no_mangle)]
extern "C" fn r9_tls_test_exec(valid: bool) -> i32 {
    let name = if valid { c"/bin/cabismoke" } else { c"/bin/tls-no-such-program" };
    libc::exec(name, &[c"cabismoke", c"tls-reset"])
}

#[unsafe(no_mangle)]
extern "C" fn r9_tls_test_exit() -> ! {
    libc::exits("")
}

// The fd-flag guest regression (#191): fork, then exec cabismoke
// in its cloexec-check mode naming the descriptor that was
// created O_CLOEXEC and a control descriptor opened without it,
// so the exec'd program can prove the first is closed and the
// second survived. Same reason as the TLS hooks above: no
// incomplete POSIX fork/exec/wait in the production C library.
#[unsafe(no_mangle)]
extern "C" fn r9_fd_test_fork() -> i32 {
    libc::fork()
}

#[unsafe(no_mangle)]
extern "C" fn r9_fd_test_wait(pid: i32) -> bool {
    libc::wait().is_some_and(|w| w.pid == pid && w.msg().is_empty())
}

#[unsafe(no_mangle)]
extern "C" fn r9_fd_test_exec_cloexec(cloexec_fd: i32, control_fd: i32) -> i32 {
    use alloc::ffi::CString;
    use alloc::format;
    let (Ok(cloexec), Ok(control)) =
        (CString::new(format!("{cloexec_fd}")), CString::new(format!("{control_fd}")))
    else {
        return -1;
    };
    libc::exec(c"/bin/cabismoke", &[c"cabismoke", c"cloexec-check", &cloexec, &control])
}

#[unsafe(no_mangle)]
extern "C" fn r9_fd_test_exit() -> ! {
    libc::exits("")
}

/// A native pipe for the append regression: no incomplete
/// POSIX pipe() in the production C library, same reason as
/// the fork/exec hooks above. Writes the read and write
/// descriptors through the out pointers, 0 on success.
///
/// # Safety
/// Both pointers are writable ints.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_fd_test_pipe(read_fd: *mut i32, write_fd: *mut i32) -> i32 {
    let mut fds = [-1; 2];
    if libc::pipe(&mut fds) < 0 {
        return -1;
    }
    // SAFETY: caller contract above.
    unsafe {
        read_fd.write(fds[0]);
        write_fd.write(fds[1]);
    }
    0
}
