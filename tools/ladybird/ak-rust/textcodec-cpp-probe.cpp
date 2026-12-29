// r9 guest fixture for the pinned upstream LibTextCodec C++ wrappers
// (#176). This file is hand-written r9 test code, not upstream.
// Everything it asserts runs in vendored upstream
// LibTextCodec/Decoder.cpp and Encoder.cpp
// (tools/ladybird/upstream/LibTextCodec, byte-identical at the
// Ladybird pin) linked against the genuine libtextcodec_rust crate
// (#194) through the real cbindgen RustFFI.h from that exact Cargo
// build. No codec, label table or FFI declaration is reimplemented
// here; expected values are the WHATWG Encoding Standard results.
#include <AK/ByteString.h>
#include <AK/String.h>
#include <AK/Utf16String.h>
#include <LibTextCodec/Decoder.h>
#include <LibTextCodec/Encoder.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

namespace {
void expect(bool ok, char const* message)
{
    if (!ok) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}

bool bytes_equal(ReadonlyBytes actual, ReadonlyBytes expected)
{
    return actual.size() == expected.size()
        && (actual.is_empty() || memcmp(actual.data(), expected.data(), actual.size()) == 0);
}

template<size_t N>
bool string_is(ErrorOr<String> const& actual, char const (&expected)[N])
{
    return !actual.is_error() && actual.value().bytes_as_string_view() == StringView { expected, N - 1 };
}

// Collect the code points of a decoded Utf16String for exact checks.
size_t code_points(Utf16String const& string, u32* out, size_t capacity)
{
    size_t count = 0;
    for (auto code_point : string.utf16_view()) {
        expect(count < capacity, "code point overflow");
        out[count++] = code_point;
    }
    return count;
}
}

extern "C" int r9_mixed_main(int, char const* const*)
{
    using namespace TextCodec;

    // Standardized encoding labels (WHATWG Encoding Standard), via
    // upstream get_standardized_encoding -> libtextcodec_rust.
    expect(get_standardized_encoding("utf-8"sv) == Optional<StringView> { "UTF-8"sv }, "label utf-8");
    expect(get_standardized_encoding("  Shift-JIS\t"sv) == Optional<StringView> { "Shift_JIS"sv }, "label shift-jis trimmed");
    expect(get_standardized_encoding("latin1"sv) == Optional<StringView> { "windows-1252"sv }, "label latin1 is windows-1252");
    expect(!get_standardized_encoding("not-an-encoding"sv).has_value(), "label unknown rejected");
    expect(!decoder_for("not-an-encoding"sv).has_value(), "decoder_for unknown rejected");
    expect(!encoder_for("not-an-encoding"sv).has_value(), "encoder_for unknown rejected");
    {
        char16_t const label[] = { u's', u'j', u'i', u's' };
        expect(get_standardized_encoding(Utf16View { label, 4 }) == Optional<StringView> { "Shift_JIS"sv }, "utf16 label sjis");
        expect(decoder_for(Utf16View { label, 4 }).has_value(), "decoder_for utf16 label");
    }

    // UTF-8 multibyte decode through the C++ Decoder.
    auto utf8 = decoder_for("utf-8"sv);
    expect(utf8.has_value(), "decoder_for utf-8");
    constexpr u8 hello[] = "h\xc3\xa9llo \xf0\x9f\x8c\x8d"; // héllo 🌍
    expect(string_is(utf8->to_utf8({ hello, sizeof(hello) - 1 }), "h\xc3\xa9llo \xf0\x9f\x8c\x8d"), "utf-8 multibyte to_utf8");
    {
        auto decoded = utf8->to_utf16({ hello, sizeof(hello) - 1 });
        expect(!decoded.is_error(), "utf-8 to_utf16 ok");
        u32 points[16];
        auto count = code_points(decoded.value(), points, 16);
        u32 const expected[] = { 'h', 0xe9, 'l', 'l', 'o', ' ', 0x1f30d };
        expect(count == 7 && memcmp(points, expected, sizeof(expected)) == 0, "utf-8 to_utf16 code points incl. surrogate pair");
    }

    // Invalid UTF-8: replacement mode yields U+FFFD per maximal
    // subpart; fatal mode errors. 0xFF is never valid; a truncated
    // 3-byte sequence at EOF is one replacement.
    constexpr u8 invalid[] = { 'a', 0xff, 'b', 0xe2, 0x82 };
    expect(string_is(utf8->to_utf8({ invalid, sizeof(invalid) }), "a\xef\xbf\xbd" "b\xef\xbf\xbd"), "invalid utf-8 replacement");
    expect(utf8->to_utf8({ invalid, sizeof(invalid) }, ErrorMode::Fatal).is_error(), "invalid utf-8 fatal");
    {
        auto decoded = utf8->to_utf16({ invalid, sizeof(invalid) });
        expect(!decoded.is_error(), "invalid utf-8 to_utf16 ok");
        u32 points[8];
        auto count = code_points(decoded.value(), points, 8);
        u32 const expected[] = { 'a', 0xfffd, 'b', 0xfffd };
        expect(count == 4 && memcmp(points, expected, sizeof(expected)) == 0, "invalid utf-8 to_utf16 replacement");
    }

    // Legacy encoding: Shift_JIS 0x82A0 is U+3042, both directions.
    auto shift_jis = decoder_for("shift_jis"sv);
    expect(shift_jis.has_value(), "decoder_for shift_jis");
    constexpr u8 kana[] = { 0x82, 0xa0 };
    expect(string_is(shift_jis->to_utf8({ kana, sizeof(kana) }), "\xe3\x81\x82"), "shift_jis to_utf8");
    {
        auto decoded = shift_jis->to_utf16({ kana, sizeof(kana) });
        expect(!decoded.is_error(), "shift_jis to_utf16 ok");
        u32 points[4];
        expect(code_points(decoded.value(), points, 4) == 1 && points[0] == 0x3042, "shift_jis to_utf16 code point");
    }
    expect(shift_jis->to_utf8({ kana, 1 }, ErrorMode::Fatal).is_error(), "truncated shift_jis fatal");

    // WHATWG decode: BOM sniffing overrides the fallback decoder and
    // strips the BOM.
    auto fallback = decoder_for("windows-1252"sv);
    expect(fallback.has_value(), "decoder_for windows-1252");
    constexpr u8 utf8_bom[] = { 0xef, 0xbb, 0xbf, 'a' };
    expect(string_is(decode_to_utf8({ utf8_bom, sizeof(utf8_bom) }, *fallback), "a"), "decode_to_utf8 utf-8 BOM");
    constexpr u8 utf16le_bom[] = { 0xff, 0xfe, 'a', 0x00, 0xe9, 0x00 };
    expect(string_is(decode_to_utf8({ utf16le_bom, sizeof(utf16le_bom) }, *fallback), "a\xc3\xa9"), "decode_to_utf8 utf-16le BOM");
    {
        auto decoded = decode_to_utf16({ utf8_bom, sizeof(utf8_bom) }, *fallback);
        expect(!decoded.is_error(), "decode_to_utf16 BOM ok");
        u32 points[4];
        expect(code_points(decoded.value(), points, 4) == 1 && points[0] == 'a', "decode_to_utf16 BOM stripped");
    }

    // Encoder: Shift_JIS encodes U+3042, reports U+1F30D unmappable
    // through on_error, and UTF-16 labels encode as UTF-8 (output
    // encoding rule).
    expect(get_output_encoding("UTF-16LE"sv) == "UTF-8"sv, "output encoding utf-16le");
    expect(get_output_encoding("replacement"sv) == "UTF-8"sv, "output encoding replacement");
    expect(get_output_encoding("Shift_JIS"sv) == "Shift_JIS"sv, "output encoding shift_jis unchanged");
    {
        auto encoder = encoder_for("shift_jis"sv);
        expect(encoder.has_value(), "encoder_for shift_jis");
        u8 collected_bytes[64];
        size_t collected_length = 0;
        u32 unmappable = 0;
        auto result = encoder->process(
            Utf8View { "\xe3\x81\x82" "a\xf0\x9f\x8c\x8d" "b"sv },
            [&](ReadonlyBytes bytes) -> ErrorOr<void> {
                if (bytes.size() > sizeof(collected_bytes) - collected_length)
                    return Error::from_string_literal("fixture overflow");
                memcpy(collected_bytes + collected_length, bytes.data(), bytes.size());
                collected_length += bytes.size();
                return {};
            },
            [&](u32 code_point) -> ErrorOr<void> {
                unmappable = code_point;
                return {};
            });
        expect(!result.is_error(), "shift_jis encode ok");
        constexpr u8 expected[] = { 0x82, 0xa0, 'a', 'b' };
        expect(bytes_equal({ collected_bytes, collected_length }, { expected, sizeof(expected) }), "shift_jis encode bytes");
        expect(unmappable == 0x1f30d, "shift_jis unmappable reported");
    }
    {
        auto encoder = encoder_for("utf-16le"sv);
        expect(encoder.has_value(), "encoder_for utf-16le");
        ByteString collected;
        auto result = encoder->process(
            Utf8View { "a\xc3\xa9"sv },
            [&](ReadonlyBytes bytes) -> ErrorOr<void> {
                collected = ByteString { bytes };
                return {};
            },
            [](u32) -> ErrorOr<void> { return Error::from_string_literal("unexpected unmappable"); });
        expect(!result.is_error(), "utf-16le label encodes ok");
        constexpr u8 expected[] = { 'a', 0xc3, 0xa9 };
        expect(bytes_equal(collected.bytes(), { expected, sizeof(expected) }), "utf-16le label encodes as utf-8");
        // Error propagation from on_bytes.
        auto failing = encoder->process(
            Utf8View { "a"sv },
            [](ReadonlyBytes) -> ErrorOr<void> { return Error::from_string_literal("fixture failure"); },
            [](u32) -> ErrorOr<void> { return {}; });
        expect(failing.is_error(), "encoder propagates on_bytes error");
    }

    // Isomorphic encode/decode (Infra): byte <-> code point identity,
    // including >= 0x80. This is what LibHTTP Header needs (#250).
    {
        // Code points A, U+00E9, U+0080, U+00FF as UTF-8.
        auto encoded = isomorphic_encode("A\xc3\xa9\xc2\x80\xc3\xbf"sv);
        constexpr u8 expected[] = { 0x41, 0xe9, 0x80, 0xff };
        expect(bytes_equal(encoded.bytes(), { expected, sizeof(expected) }), "isomorphic_encode utf-8 identity incl. >=0x80");
        char16_t const units[] = { 0x41, 0xe9, 0x80, 0xff };
        auto encoded16 = isomorphic_encode(Utf16View { units, 4 });
        expect(bytes_equal(encoded16.bytes(), { expected, sizeof(expected) }), "isomorphic_encode utf-16 identity incl. >=0x80");
        auto decoded = isomorphic_decode(StringView { expected, sizeof(expected) });
        expect(decoded.bytes_as_string_view() == "A\xc3\xa9\xc2\x80\xc3\xbf"sv, "isomorphic_decode identity");
        auto round_trip = isomorphic_encode(decoded.bytes_as_string_view());
        expect(bytes_equal(round_trip.bytes(), { expected, sizeof(expected) }), "isomorphic round trip");
        auto decoded16 = isomorphic_decode_to_utf16(StringView { expected, sizeof(expected) });
        u32 points[8];
        auto count = code_points(decoded16, points, 8);
        u32 const expected_points[] = { 0x41, 0xe9, 0x80, 0xff };
        expect(count == 4 && memcmp(points, expected_points, sizeof(expected_points)) == 0, "isomorphic_decode_to_utf16 identity");
    }

    puts("r9 actual LibTextCodec C++ wrappers: Decoder/Encoder over libtextcodec_rust, BOM sniff, Shift_JIS, isomorphic encode/decode ok");
    return 0;
}
