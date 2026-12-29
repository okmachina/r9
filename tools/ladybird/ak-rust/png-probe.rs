use core::ffi::c_void;
use libgfx_rust::png_encoder::{PNGEncodeOptions, png_rust_encode};
use std::io::Cursor;

unsafe extern "C" fn append(context: *mut c_void, bytes: *const u8, len: usize) -> bool {
    // SAFETY: The fixture owns the vector and the encoder lends the bytes
    // only for this synchronous callback.
    let output = unsafe { &mut *context.cast::<Vec<u8>>() };
    let bytes = unsafe { ak::slice_from_raw_parts(bytes, len) };
    output.extend_from_slice(bytes);
    true
}

unsafe extern "C" fn reject(_: *mut c_void, _: *const u8, _: usize) -> bool {
    false
}

fn options(fast: bool, premultiplied: bool) -> PNGEncodeOptions {
    PNGEncodeOptions {
        icc_profile: core::ptr::null(),
        icc_profile_len: 0,
        has_cicp: true,
        cicp_color_primaries: 1,
        cicp_transfer_function: 13,
        cicp_matrix_coefficients: 0,
        cicp_video_full_range_flag: 1,
        fast,
        premultiplied,
    }
}

fn round_trip(pixels: &[u8], bgra: bool, opts: &PNGEncodeOptions, expected: &[u8]) {
    let mut bytes = Vec::<u8>::new();
    // SAFETY: Two 8-byte rows at stride 12, the final row need not include
    // trailing padding. The context and options stay live for the call.
    assert_eq!(pixels.len(), 20);
    assert!(unsafe {
        png_rust_encode(pixels.as_ptr(), 2, 2, 12, bgra, opts, (&raw mut bytes).cast(), append)
    });
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    // The decoder is a separate code path: compare every decoded pixel,
    // dimensions and metadata, not an encoder self-reported result.
    let mut reader = png::Decoder::new(Cursor::new(&bytes)).read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (2, 2));
    assert_eq!(reader.info().color_type, png::ColorType::Rgba);
    assert_eq!(reader.info().bit_depth, png::BitDepth::Eight);
    let cicp = reader.info().coding_independent_code_points.unwrap();
    assert_eq!(
        (cicp.color_primaries, cicp.transfer_function, cicp.matrix_coefficients),
        (1, 13, 0)
    );
    assert!(cicp.is_video_full_range_image);
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(&decoded[..frame.buffer_size()], expected);
    reader.finish().unwrap();
}

pub fn png_fixture() {
    let rgba = [12, 34, 56, 255, 1, 2, 3, 255, 99, 99, 99, 99, 199, 100, 50, 128, 0, 0, 0, 0];
    let expected = [12, 34, 56, 255, 1, 2, 3, 255, 199, 100, 50, 128, 0, 0, 0, 0];
    round_trip(&rgba, false, &options(false, false), &expected);
    let premultiplied_bgra =
        [56, 34, 12, 255, 3, 2, 1, 255, 99, 99, 99, 99, 25, 50, 100, 128, 99, 99, 99, 0];
    round_trip(&premultiplied_bgra, true, &options(true, true), &expected);
    let opts = options(false, false);
    // SAFETY: Invalid dimensions/stride are rejected before reading pixels;
    // the valid layout has the backing bytes above and a rejecting callback.
    unsafe {
        assert!(!png_rust_encode(
            rgba.as_ptr(),
            0,
            2,
            12,
            false,
            &raw const opts,
            core::ptr::null_mut(),
            reject
        ));
        assert!(!png_rust_encode(
            rgba.as_ptr(),
            2,
            2,
            7,
            false,
            &raw const opts,
            core::ptr::null_mut(),
            reject
        ));
        assert!(!png_rust_encode(
            rgba.as_ptr(),
            2,
            2,
            12,
            false,
            &raw const opts,
            core::ptr::null_mut(),
            reject
        ));
    }
    println!(
        "r9 actual LibGfx PNG encoder: RGBA/BGRA stride, alpha, readback and rejected writes ok"
    );
}
