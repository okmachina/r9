//! Narrow C ABI for Lagom's native r9 platform, implemented on top of
//! the Rust Plan 9 user library. This is not a POSIX libc.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "r9", feature(restricted_std, rt))]
#[cfg(target_os = "r9")]
mod mixed;

#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod env;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod exit;
// The POSIX fd surface is for the none-target C++ guests
// (akhello/cabismoke); the r9 std lane has std's own file I/O
// and must not carry it as dead code.
#[cfg(any(test, target_os = "none"))]
mod fd;
#[cfg(any(target_os = "none", target_os = "r9"))]
mod native;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod stdio;

// Linked only into the guest fixture archive, not the normal C ABI.
#[cfg(all(target_os = "none", feature = "guest-test"))]
mod guest_test;
