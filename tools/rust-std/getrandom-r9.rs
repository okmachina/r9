//! Backend for the pinned getrandom 0.4 crate. Include this once in the
//! final native executable/archive, with getrandom_backend="custom".
//! Never provide an alternate namespace-based entropy source.
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    p: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    unsafe extern "C" {
        fn r9_std_secure_random(p: *mut u8, len: usize) -> bool;
    }
    // The crate guarantees a writable (possibly uninitialized) output
    // range. The native syscall path writes all bytes before success.
    if unsafe { r9_std_secure_random(p, len) } {
        Ok(())
    } else {
        Err(getrandom::Error::UNSUPPORTED)
    }
}
