#![feature(restricted_std)]
use libgc_rust as _;
use libgfx_rust as _;
use libhttp_rust as _;
use libtextcodec_rust as _;
use r9_cabi as _;

#[path = "gfx-process-state.rs"]
mod gfx_process_state;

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

// Fixture-only decoder for the C++ PNGWriter output. The actual writer is
// the upstream C++ Bitmap wrapper and upstream Rust PNG encoder.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_png_check_readback(bytes: *const u8, length: usize) -> bool {
    use std::io::Cursor;
    if bytes.is_null() || length > 1 << 20 {
        return false;
    }
    // SAFETY: C++ lends its live ByteBuffer for this synchronous call.
    let bytes = unsafe { ak::slice_from_raw_parts(bytes, length) };
    let Ok(mut reader) = png::Decoder::new(Cursor::new(bytes)).read_info() else {
        return false;
    };
    let info = reader.info();
    if (info.width, info.height) != (2, 2)
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
    {
        return false;
    }
    let Some(cicp) = info.coding_independent_code_points else {
        return false;
    };
    if (
        cicp.color_primaries,
        cicp.transfer_function,
        cicp.matrix_coefficients,
        cicp.is_video_full_range_image,
    ) != (1, 13, 0, true)
    {
        return false;
    }
    let expected = [12, 34, 56, 255, 1, 2, 3, 255, 199, 100, 50, 128, 0, 0, 0, 0];
    let mut decoded = [0; 16];
    let Ok(frame) = reader.next_frame(&mut decoded) else {
        return false;
    };
    frame.buffer_size() == expected.len() && decoded == expected && reader.finish().is_ok()
}

// Independent decode of the actual native pinned Skia output, without
// comparing against a second call to the rasterizer.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_skia_png_check_readback(bytes: *const u8, length: usize) -> bool {
    use std::io::Cursor;
    if bytes.is_null() || length > 4096 {
        return false;
    }
    // SAFETY: C++ lends its live ByteBuffer synchronously.
    let bytes = unsafe { ak::slice_from_raw_parts(bytes, length) };
    let Ok(mut reader) = png::Decoder::new(Cursor::new(bytes)).read_info() else {
        return false;
    };
    let info = reader.info();
    if (info.width, info.height, info.color_type, info.bit_depth)
        != (127, 61, png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return false;
    }
    let mut decoded = vec![0; 127 * 61 * 4];
    let Ok(frame) = reader.next_frame(&mut decoded) else {
        return false;
    };
    if frame.buffer_size() != decoded.len() || reader.finish().is_err() {
        return false;
    }
    decoded.as_chunks::<4>().0.iter().enumerate().all(|(index, pixel)| {
        let (x, y) = (index % 127, index / 127);
        let red = (7..86).contains(&x) && (8..45).contains(&y);
        let green = (53..114).contains(&x) && (23..54).contains(&y);
        *pixel
            == match (red, green) {
                (false, false) => [0, 0, 255, 255],
                (true, false) => [255, 0, 0, 255],
                (true, true) => [127, 128, 0, 255],
                (false, true) => [0, 128, 127, 255],
            }
    })
}

// Native descriptor for testing the mixed C ABI close adapter. Opening
// through Rust and closing through C must use the same kernel fd table.
#[unsafe(no_mangle)]
extern "C" fn r9_gfx_probe_open_fd() -> i32 {
    r9_native::open(c"#c/pid", r9_native::OREAD)
}

// The fixture requires an actual child exit with the native C abort status,
// not a fake successful thread/wait or merely a returned error. Each
// deliberately aborting callback runs in its own disposable address space.
#[unsafe(no_mangle)]
extern "C" fn r9_gfx_expect_c_abort(mode: u32, callback: extern "C" fn(u32)) -> bool {
    let pid = r9_native::fork();
    if pid < 0 {
        return false;
    }
    if pid == 0 {
        callback(mode);
        r9_native::exits("unsupported Skia operation returned");
    }
    r9_native::wait().is_some_and(|wait| {
        wait.pid == pid && wait.msg() == format!("stdgfx {pid}: C abort").as_bytes()
    })
}
