#![feature(restricted_std)]
use libgc_rust as _;
use libhttp_rust as _;
use libtextcodec_rust as _;
use r9_cabi as _;

#[unsafe(no_mangle)]
extern "C" fn r9_textcodec_streaming_probe() -> bool {
    let encoding =
        libtextcodec_rust::encoding_for_label(ak::Utf16StringUnits::Ascii(b"Shift_JIS")).unwrap();
    let mut decoder = libtextcodec_rust::StreamingDecoder::new(encoding, true, true);
    decoder.decode(&[0x82], true).is_ok_and(|value| value.is_empty())
        && decoder.decode(&[0xa0], false).is_ok_and(|value| value == [0x3042])
        && decoder.decode(&[0x82], false).is_err()
        && decoder.decode(b"A", false).is_ok_and(|value| value == [65])
}

// Only the native VM reservation for the mixed C++ fixture. The collector
// API itself is called through the genuine generated GC::FFI header.
#[unsafe(no_mangle)]
extern "C" fn r9_gc_probe_reserve(size: usize) -> usize {
    usize::try_from(r9_native::vmreserve(size)).unwrap_or(0)
}

// Compare C++'s generated layout with the actual linked Rust type. This
// is fixture-only, not a replacement for any upstream collector API.
#[unsafe(no_mangle)]
extern "C" fn r9_gc_probe_descriptor_layout(
    size: usize,
    align: usize,
    heap: usize,
    marked: usize,
    allocated: usize,
    run_blocks: usize,
) -> bool {
    use core::mem::{align_of, offset_of, size_of};
    use libgc_rust::BlockDescriptor;
    size == size_of::<BlockDescriptor>()
        && align == align_of::<BlockDescriptor>()
        && heap == offset_of!(BlockDescriptor, heap)
        && marked == offset_of!(BlockDescriptor, marked)
        && allocated == offset_of!(BlockDescriptor, allocated)
        && run_blocks == offset_of!(BlockDescriptor, run_blocks_or_head_distance)
}
