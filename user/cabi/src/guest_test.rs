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
