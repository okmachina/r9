//! Narrow C ABI for Lagom's native r9 platform, implemented on top of
//! the Rust Plan 9 user library. This is not a POSIX libc.
#![cfg_attr(target_os = "none", no_std)]

#[cfg(any(test, target_os = "none"))]
mod clock;
#[cfg(any(test, target_os = "none"))]
mod env;
#[cfg(any(test, target_os = "none"))]
mod exit;
#[cfg(target_os = "none")]
mod native;
#[cfg(any(test, target_os = "none"))]
mod stdio;

// Linked only into the guest fixture archive, not the normal C ABI.
#[cfg(all(target_os = "none", feature = "guest-test"))]
mod guest_test;
