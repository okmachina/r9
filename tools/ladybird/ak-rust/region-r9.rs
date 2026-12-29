// r9 platform backend for pinned Ladybird AK/Rust region.rs.
// This implements the platform contract, not a replacement for Region/Zone.
use core::{ffi::CStr, ptr::NonNull};

pub fn page_size() -> usize {
    4096
}

pub fn try_reserve(size: usize, _name: &CStr) -> Option<NonNull<u8>> {
    let address = usize::try_from(r9_native::vmreserve(size)).ok()?;
    NonNull::new(core::ptr::with_exposed_provenance_mut(address))
}

pub unsafe fn commit(address: NonNull<u8>, size: usize) {
    // SAFETY: the caller keeps the reservation contract.
    assert!(unsafe { try_commit(address, size) }, "the system has no memory for a region");
}

pub unsafe fn try_commit(address: NonNull<u8>, size: usize) -> bool {
    r9_native::vmcommit(address.as_ptr().expose_provenance(), size) == 0
}

pub unsafe fn decommit(address: NonNull<u8>, size: usize, _name: &CStr) {
    // SAFETY: the caller ensures nothing refers into these pages.
    assert_eq!(
        unsafe { r9_native::vmdecommit(address.addr().get(), size) },
        0,
        "giving the memory of a region back failed"
    );
}

pub unsafe fn release(base: NonNull<u8>, size: usize) {
    // SAFETY: the caller owns the reservation and nothing refers into it.
    assert_eq!(
        unsafe { r9_native::vmrelease(base.addr().get(), size) },
        0,
        "releasing the address space of a region failed"
    );
}
