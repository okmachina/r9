// Trusted fixtures from the pinned Ladybird archive; not untrusted web-font
// admission. WOFF2 allocates decoder temporaries before the output callback.
use libgfx_rust::{sfnt, woff};

const LATO: &[u8] = include_bytes!("../../Tests/LibGfx/test-inputs/woff/valid.woff");
pub(crate) const FIRA: &[u8] = include_bytes!("../../Tests/LibWeb/Assets/FiraCode-Latin.woff2");
const INFORMATIONAL_SIZE: &[u8] =
    include_bytes!("../../Tests/LibGfx/test-inputs/woff2/incorrect_sfnt_size.woff2");
const MALFORMED: &[&[u8]] = &[
    include_bytes!("../../Tests/LibGfx/test-inputs/woff/decompressed_table_too_long.woff"),
    include_bytes!("../../Tests/LibGfx/test-inputs/woff/invalid_sfnt_size.woff"),
    include_bytes!("../../Tests/LibGfx/test-inputs/woff2/incorrect_compressed_size.woff2"),
    include_bytes!("../../Tests/LibGfx/test-inputs/woff2/invalid_numtables.woff2"),
];
pub(crate) const OUTPUT_CAP: usize = 10 * 1024 * 1024;

pub(crate) fn own_sfnt(input: &[u8], limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    woff::unpack(input, |size| {
        if size > limit {
            return None;
        }
        bytes.try_reserve_exact(size).ok()?;
        bytes.resize(size, 0);
        Some(bytes.as_mut_slice())
    })?;
    sfnt::validate_face(&bytes, 0)?;
    Ok(bytes)
}

fn field(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(offset..offset.checked_add(2)?)?.try_into().ok()?))
}

fn table_field(data: &[u8], tag: &[u8; 4], offset: usize) -> Option<u16> {
    let range = sfnt::find_table(data, 0, u32::from_be_bytes(*tag))?;
    field(data.get(range)?, offset)
}

fn signature(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn verify(input: &[u8], size: usize, units: u16, glyphs: u16, tables: u16, hash: u64) -> bool {
    let Ok(bytes) = own_sfnt(input, OUTPUT_CAP) else {
        return false;
    };
    bytes.len() == size
        && table_field(&bytes, b"head", 18) == Some(units)
        && table_field(&bytes, b"maxp", 4) == Some(glyphs)
        && field(&bytes, 4) == Some(tables)
        && signature(&bytes) == hash
        && own_sfnt(input, size - 1).is_err()
        // The original raw SFNT dispatch path owns a separate immutable copy.
        && own_sfnt(&bytes, size).is_ok_and(|copy| copy == bytes)
        && own_sfnt(&bytes, size - 1).is_err()
}

#[unsafe(no_mangle)]
extern "C" fn r9_actual_font_unpack() -> bool {
    verify(LATO, 5_492, 2_000, 7, 16, 0x20263c519d39635a)
        && verify(FIRA, 57_160, 2_000, 456, 15, 0xc05180324849b6a4)
        // WOFF2 totalSfntSize is informational in the original decoder.
        && verify(INFORMATIONAL_SIZE, 1_520, 1_000, 4, 14, 0xe144c4ef80a0469b)
        && MALFORMED.iter().all(|input| own_sfnt(input, OUTPUT_CAP).is_err())
        && own_sfnt(b"not a font", OUTPUT_CAP).is_err()
}

unsafe extern "C" {
    fn r9_font_raster_fixture(
        font_bytes: *const u8,
        bytes_len: usize,
        pixels: *mut u32,
        pixel_count: usize,
    ) -> bool;
}

// Only the trusted installed fixture is passed into the process-local
// engine. The SFNT remains owned here, and the native engine destroys
// its readonly blob and all dependent objects before returning.
#[unsafe(no_mangle)]
unsafe extern "C" fn r9_actual_font_raster(pixels: *mut u32, count: usize) -> bool {
    if pixels.is_null() || count != 96 * 44 {
        return false;
    }
    let Ok(bytes) = own_sfnt(FIRA, OUTPUT_CAP) else {
        return false;
    };
    // SAFETY: Caller lends exactly count writable u32s for this call;
    // the C++ fixture never retains either the output or the font buffer.
    unsafe { r9_font_raster_fixture(bytes.as_ptr(), bytes.len(), pixels, count) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_font_raster_png_check(
    png_bytes: *const u8,
    length: usize,
    pixels: *const u32,
    count: usize,
) -> bool {
    if png_bytes.is_null() || length == 0 || length > 4096 || pixels.is_null() || count != 96 * 44 {
        return false;
    }
    // SAFETY: The synchronous C++ fixture lends valid, immutable slices.
    let encoded = unsafe { ak::slice_from_raw_parts(png_bytes, length) };
    let pixels = unsafe { ak::slice_from_raw_parts(pixels, count) };
    let Ok(mut reader) = png::Decoder::new(std::io::Cursor::new(encoded)).read_info() else {
        return false;
    };
    if (reader.info().width, reader.info().height) != (96, 44)
        || reader.info().color_type != png::ColorType::Rgba
        || reader.info().bit_depth != png::BitDepth::Eight
    {
        return false;
    }
    let Some(size) = reader.output_buffer_size() else {
        return false;
    };
    if size != count * 4 {
        return false;
    }
    let mut decoded = vec![0; size];
    let Ok(frame) = reader.next_frame(&mut decoded) else {
        return false;
    };
    frame.buffer_size() == size
        // Captured and inspected from the actual pinned native guest in
        // both seeded and unseeded lanes. Retain a deterministic regression
        // oracle as well as the independent decoded/source pixel comparison.
        && signature(&decoded) == 0x1ef0d65d5fa31bca
        && decoded.as_chunks::<4>().0.iter().zip(pixels).all(|(bytes, pixel)| *bytes == pixel.to_le_bytes())
        && reader.finish().is_ok()
}
