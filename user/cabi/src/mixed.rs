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
