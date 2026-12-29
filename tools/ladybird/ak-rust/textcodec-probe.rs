#![feature(restricted_std)]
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
