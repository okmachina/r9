//! Native Rust std / C++ startup and cross-language integration probe.
use core::ffi::{c_char, c_int};

unsafe extern "C" {
    fn r9_cxx_init();
    fn r9_cxx_fini();
    fn r9_mixed_main(argc: c_int, argv: *const *const c_char) -> c_int;
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: c_int, argv: *const *const u8) -> c_int {
    // This is the only call into std's runtime initialization. The C++
    // constructors may call Rust std, so run them inside the initialized
    // runtime, and finish C++ destruction before std flushes its streams.
    let address = argv.expose_provenance();
    unsafe {
        std::rt::r9_lang_start(
            &move || {
                r9_cxx_init();
                let status = r9_mixed_main(argc, core::ptr::with_exposed_provenance(address));
                r9_cxx_fini();
                status
            },
            argc as isize,
            argv,
        ) as c_int
    }
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_probe(stage: c_int) -> c_int {
    let args: Vec<_> = std::env::args().collect();
    let s = format!("mixed {stage}: {}", args.join(" "));
    println!("{s}");
    if args.len() == 2 && args[0] == "stdmixed" && matches!(args[1].as_str(), "native" | "failure")
    {
        42
    } else {
        -1
    }
}

// Native descriptor boundary (#254): the mixed guest drives
// r9-libc open/close/dup directly, bypassing the C ABI fd
// adapter, exactly as native Rust callers in the same process
// do, and then checks the C surface against the result.
#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_mixed_native_open(path: *const c_char, mode: u32) -> c_int {
    // SAFETY: the guest passes a NUL-terminated path.
    libc::open(unsafe { core::ffi::CStr::from_ptr(path) }, mode)
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_native_close(fd: c_int) -> c_int {
    libc::close(fd)
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_native_dup(fd: c_int) -> c_int {
    libc::dup(fd, -1)
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_native_dup2(old: c_int, new: c_int) -> c_int {
    libc::dup(old, new)
}

// Native fdctl boundary (#254): the guest toggles append and
// nonblock through r9-libc fdctl directly, bypassing the C
// F_SETFL gate, so the kernel's own refusal on a path-only
// channel is proven, not just the adapter's.
#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_native_fdctl_append(fd: c_int, append: c_int) -> c_int {
    libc::fdctl_append(fd, append != 0)
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_native_fdctl_nonblock(fd: c_int, nonblock: c_int) -> c_int {
    libc::fdctl_nonblock(fd, nonblock != 0)
}

// Heap boundary: both languages use the identical underlying allocator.
#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
extern "C" fn r9_mixed_alloc() -> *mut u8 {
    unsafe { std::alloc::alloc(std::alloc::Layout::from_size_align(64, 16).unwrap()) }
}

#[cfg(feature = "guest-std-probe")]
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_mixed_release(p: *mut u8) {
    unsafe { std::alloc::dealloc(p, std::alloc::Layout::from_size_align(64, 16).unwrap()) };
}
