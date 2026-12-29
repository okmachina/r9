// Actual pinned upstream streaming compression and independent wire fixtures.
use libcompress_rust::{Compressor, Decompressor, Format};

const FORMATS: [Format; 4] = [Format::Brotli, Format::Zlib, Format::Deflate, Format::Gzip];
// Independently generated with libbrotlienc (quality 5, window 22),
// Python zlib (default and wbits=-15), and gzip (mtime=0).
const BROTLI: &[u8] = &[
    27, 119, 0, 0, 68, 55, 215, 45, 105, 165, 154, 173, 150, 226, 193, 195, 194, 127, 16, 127, 94,
    11, 225, 86, 86, 198, 82, 236, 104, 190, 132, 115, 216, 89, 203, 20, 147, 191, 111, 165, 8,
];
const ZLIB: &[u8] = &[
    120, 156, 43, 178, 84, 200, 75, 44, 201, 44, 75, 85, 240, 201, 76, 114, 206, 207, 45, 40, 74,
    45, 46, 86, 72, 203, 172, 40, 41, 45, 74, 229, 42, 162, 153, 44, 0, 99, 150, 44, 25,
];
const DEFLATE: &[u8] = &[
    43, 178, 84, 200, 75, 44, 201, 44, 75, 85, 240, 201, 76, 114, 206, 207, 45, 40, 74, 45, 46, 86,
    72, 203, 172, 40, 41, 45, 74, 229, 42, 162, 153, 44, 0,
];
const GZIP: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 43, 178, 84, 200, 75, 44, 201, 44, 75, 85, 240, 201, 76, 114,
    206, 207, 45, 40, 74, 45, 46, 86, 72, 203, 172, 40, 41, 45, 74, 229, 42, 162, 153, 44, 0, 2,
    41, 176, 161, 120, 0, 0, 0,
];

pub fn compress_fixture() {
    let expected = b"r9 native LibCompress fixture\n".repeat(4);
    for (format, wire) in FORMATS.into_iter().zip([BROTLI, ZLIB, DEFLATE, GZIP]) {
        let mut decoder = Decompressor::new(format);
        let mut output = Vec::new();
        for chunk in std::hint::black_box(wire).chunks(3) {
            let decoded = decoder.decompress(chunk).unwrap();
            assert_eq!(decoded.unconsumed_input, 0, "{format:?}");
            output.extend(decoded.output);
        }
        assert_eq!(output, expected, "{format:?}");
        assert!(decoder.has_reached_end(), "{format:?}");

        // The bounded decoder must neither overrun the supplied buffer nor
        // lose input when a deliberately tiny output buffer fills.
        let mut decoder = Decompressor::new(format);
        let mut cursor = 0;
        let mut bounded = Vec::new();
        for _ in 0..128 {
            let mut buffer = [0u8; 7];
            let part = decoder.decompress_into(&wire[cursor..], &mut buffer).unwrap();
            assert!(part.consumed_input <= wire.len() - cursor);
            assert!(part.output_length <= buffer.len());
            cursor += part.consumed_input;
            bounded.extend_from_slice(&buffer[..part.output_length]);
            if decoder.has_reached_end() {
                break;
            }
            assert!(part.consumed_input != 0 || part.output_length != 0);
        }
        assert!(decoder.has_reached_end(), "bounded {format:?}");
        assert_eq!(cursor, wire.len());
        assert_eq!(bounded, expected, "bounded {format:?}");

        let mut encoder = Compressor::new(format);
        let mut encoded = Vec::new();
        for chunk in std::hint::black_box(&expected).chunks(11) {
            encoded.extend(encoder.compress(chunk).unwrap());
        }
        encoded.extend(encoder.finish().unwrap());
        encoded.extend([0xde, 0xad]);
        let mut decoder = Decompressor::new(format);
        let got = decoder.decompress(&encoded).unwrap();
        assert_eq!(got.output, expected, "{format:?}");
        assert_eq!(got.unconsumed_input, 2, "{format:?}");
        assert!(decoder.has_reached_end(), "{format:?}");

        let mut decoder = Decompressor::new(format);
        let _ = decoder.decompress(&wire[..wire.len() - 1]).unwrap();
        assert!(!decoder.has_reached_end(), "truncated {format:?}");
    }
    // Invalid framing, reserved raw-DEFLATE block type, and the explicitly
    // unsupported large-window Brotli extension.
    for (format, wire) in [
        (Format::Zlib, &[0, 0][..]),
        (Format::Deflate, &[7][..]),
        (Format::Gzip, &[0; 10][..]),
        (
            Format::Brotli,
            &[17, 25, 20, 0, 2, 72, 101, 108, 108, 111, 32, 87, 111, 114, 108, 100, 3][..],
        ),
    ] {
        assert!(Decompressor::new(format).decompress(wire).is_err(), "invalid {format:?}");
    }
    println!(
        "r9 actual LibCompress Rust: Brotli, zlib, deflate and gzip streaming, bounded output, independent fixtures and malformed input ok"
    );
}
