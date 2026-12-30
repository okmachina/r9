//! Thread-safe __cxa_guard_* for function-local statics (#309),
//! sleeping on the kernel wordwait/wordwake pair. Compiled for
//! both guest targets: the ordinary guest gets real threads from
//! pthread.rs, the mixed native-std guests are still
//! single-threaded there but link cxx_runtime.cpp, which no
//! longer carries a single-thread guard of its own.

use core::ffi::c_int;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

fn wait_word(word: &AtomicU32, expected: u32) {
    // SAFETY: word is a live, aligned u32 in this address space.
    unsafe { libc::word_wait(word.as_ptr(), expected, -1) };
}

fn wake_word(word: &AtomicU32) {
    // SAFETY: as wait_word.
    unsafe { libc::word_wake(word.as_ptr(), u32::MAX) };
}

// Itanium guard layout within the 8-byte guard: byte 0 is the
// "initialized" flag the compiler checks before calling acquire
// (so it must stay 0 while initialization is in progress), byte 1
// is our in-progress flag, and the u32 at offset 4 is the wait
// word. Moved here from cxx_runtime.cpp's single-thread flag.

/// # Safety
/// `guard` points at a zeroed, 8-byte-aligned guard object.
#[unsafe(no_mangle)]
unsafe extern "C" fn __cxa_guard_acquire(guard: *mut u64) -> c_int {
    let base = guard.cast::<u8>();
    // SAFETY: guard layout as above; the atomics are the guard's
    // own bytes, accessed only through these operations.
    let done = unsafe { &*base.cast::<AtomicU8>() };
    let busy = unsafe { &*base.add(1).cast::<AtomicU8>() };
    let wait = unsafe { &*base.add(4).cast::<AtomicU32>() };
    loop {
        if done.load(Ordering::SeqCst) != 0 {
            return 0;
        }
        let seq = wait.load(Ordering::SeqCst);
        if busy.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            // Re-check done under the busy flag: a release between
            // the load above and this CAS must not re-initialize.
            if done.load(Ordering::SeqCst) != 0 {
                busy.store(0, Ordering::SeqCst);
                wait.fetch_add(1, Ordering::SeqCst);
                wake_word(wait);
                return 0;
            }
            return 1;
        }
        wait_word(wait, seq);
    }
}

/// # Safety
/// As __cxa_guard_acquire; called by the initializing thread.
#[unsafe(no_mangle)]
unsafe extern "C" fn __cxa_guard_release(guard: *mut u64) {
    let base = guard.cast::<u8>();
    // SAFETY: as __cxa_guard_acquire.
    let done = unsafe { &*base.cast::<AtomicU8>() };
    let busy = unsafe { &*base.add(1).cast::<AtomicU8>() };
    let wait = unsafe { &*base.add(4).cast::<AtomicU32>() };
    done.store(1, Ordering::SeqCst);
    busy.store(0, Ordering::SeqCst);
    wait.fetch_add(1, Ordering::SeqCst);
    wake_word(wait);
}

/// # Safety
/// As __cxa_guard_acquire; initialization failed, another thread
/// may retry.
#[unsafe(no_mangle)]
unsafe extern "C" fn __cxa_guard_abort(guard: *mut u64) {
    let base = guard.cast::<u8>();
    // SAFETY: as __cxa_guard_acquire.
    let busy = unsafe { &*base.add(1).cast::<AtomicU8>() };
    let wait = unsafe { &*base.add(4).cast::<AtomicU32>() };
    busy.store(0, Ordering::SeqCst);
    wait.fetch_add(1, Ordering::SeqCst);
    wake_word(wait);
}
