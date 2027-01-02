#![allow(clippy::upper_case_acronyms)]
#![allow(clippy::too_long_first_doc_paragraph)]
#![cfg_attr(not(any(test)), no_std)]
#![feature(step_trait)]
#![forbid(unsafe_op_in_unsafe_fn)]

extern crate alloc;

pub mod allocator;
pub mod bitmapalloc;
pub mod chan;
pub mod clock;
pub mod console;
pub mod dat;
pub mod dev;
pub mod devcons;
pub mod devdup;
pub mod devenv;
pub mod devip;
pub mod devmnt;
pub mod devmouse;
pub mod devpipe;
pub mod devproc;
pub mod devroot;
pub mod devsrv;
pub mod elf;
pub mod entropy;
pub mod error;
pub mod exec;
#[cfg(test)]
mod fake;
#[cfg(test)]
mod fake9p;
pub mod fcall;
pub mod fdt;
pub mod irq;
pub mod maths;
pub mod mcslock;
pub mod mem;
pub mod multiboot;
pub mod netctl;
pub mod netwire;
pub mod pagealloc;
pub mod pgrp;
pub mod proc;
pub mod proctab;
pub mod qio;
mod readiness;
pub mod segment;
pub mod serve;
pub mod str;
pub mod syscall;
mod tcpflow;
pub mod timer;
pub mod uaccess;
mod vmregion;
pub mod wordwait;

pub type Result<T> = core::result::Result<T, &'static str>;
