#include <AK/ByteString.h>
#include <AK/MemoryStream.h>
#include <AK/String.h>
#include <LibGfx/Color.h>
#include <LibGfx/Point.h>
#include <LibGfx/Rect.h>
#include <LibGfx/Size.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <stdio.h>
#include <stdlib.h>

namespace {
void check(bool ok, char const* description)
{
    if (!ok) {
        fputs(description, stderr);
        fputs("\n", stderr);
        abort();
    }
}
struct Packet {
    u32 number;
    AK::ByteString name;
};
}
namespace IPC {
template<>
ErrorOr<void> encode(Encoder& encoder, Packet const& packet)
{
    TRY(encoder.encode(packet.number));
    return encoder.encode(packet.name);
}
template<>
ErrorOr<Packet> decode(Decoder& decoder)
{
    auto number = TRY(decoder.decode<u32>());
    auto name = TRY(decoder.decode<AK::ByteString>());
    return Packet { number, move(name) };
}
}
extern "C" void main(int argc, char const* const*)
{
    IPC::MessageBuffer buffer;
    IPC::Encoder encoder(buffer);
    u32 number = static_cast<u32>(argc) + 0x1020303;
    // Genuine header encoding and request-id replacement: the wire is
    // native-endian, and this fixture runs on little-endian AArch64.
    IPC::MessageHeader header { 0xa1b2c3d4, 42, 1 };
    MUST(encoder.encode(header));
    buffer.set_request_id(0x1020304050607080ULL);
    auto string = MUST(AK::String::from_utf8("r9 IPC 🦀"sv));
    Vector<u16> numbers { 10, 20, 30 };
    Optional<u32> some { number };
    Variant<u32, ByteString> variant { ByteString("variant") };
    MUST(encoder.encode(number));
    MUST(encoder.encode(string));
    MUST(encoder.encode(numbers));
    MUST(encoder.encode(some));
    MUST(encoder.encode(variant));
    MUST(encoder.encode(Packet { number + 1, "native" }));
    check(!buffer.is_too_big_to_send(), "wire buffer unexpectedly too big");
    check(buffer.attachments().is_empty(), "unexpected attachment");
    auto bytes = buffer.data().span();
    auto decoded_header = IPC::MessageHeader::read(bytes);
    check(decoded_header.has_value() && decoded_header->endpoint_magic == 0xa1b2c3d4
            && decoded_header->message_id == 42 && decoded_header->request_id == 0x1020304050607080ULL,
        "header mismatch");
    Array<u8, 16> expected_header { 0xd4, 0xc3, 0xb2, 0xa1, 42, 0, 0, 0,
        0x80, 0x70, 0x60, 0x50, 0x40, 0x30, 0x20, 0x10 };
    check(bytes.slice(0, IPC::MessageHeader::SIZE) == expected_header.span(), "header bytes mismatch");
    check(!IPC::MessageHeader::read(bytes.slice(0, 15)).has_value(), "short header accepted");
    Queue<IPC::Attachment> attachments;
    FixedMemoryStream stream(bytes.slice(IPC::MessageHeader::SIZE));
    IPC::Decoder decoder(stream, attachments);
    check(MUST(decoder.decode<u32>()) == number, "number mismatch");
    check(MUST(decoder.decode<AK::String>()) == string, "string mismatch");
    check(MUST(decoder.decode<Vector<u16>>()) == numbers, "vector mismatch");
    check(MUST(decoder.decode<Optional<u32>>()) == some, "optional mismatch");
    check(MUST(decoder.decode<Variant<u32, ByteString>>()).get<ByteString>() == "variant", "variant mismatch");
    auto packet = MUST(decoder.decode<Packet>());
    check(packet.number == number + 1 && packet.name == "native", "struct mismatch");
    check(stream.is_eof(), "unexpected trailing data");
    FixedMemoryStream short_stream(bytes.slice(0, 2));
    IPC::Decoder invalid(short_stream, attachments);
    check(invalid.decode<u32>().is_error(), "truncated input accepted");
    Array<u8, 1> invalid_bool { 2 };
    FixedMemoryStream bad_bool(invalid_bool.span());
    IPC::Decoder malformed(bad_bool, attachments);
    check(malformed.decode<bool>().is_error(), "invalid bool accepted");
    // Reject oversized input before allocation using the original decoder's
    // bounded entry point, not a substitute validator.
    Array<u8, 4> oversized { 0xff, 0xff, 0xff, 0x7f };
    FixedMemoryStream oversized_stream(oversized.span());
    IPC::Decoder bounded(oversized_stream, attachments);
    check(bounded.decode_with_max_size<Vector<u16>>(64).is_error(), "oversized vector accepted");
    puts("r9 actual LibIPC C++: data wire round-trip and malformed input ok");

    // Actual Gfx::Color TU plus compile_ipc-generated Point/Rect/Size
    // codecs. No transport: just compatibility payloads for native 9P
    // services that require the upstream wire format.
    char hex[] = "#123456";
    hex[1] = static_cast<char>('0' + argc);
    auto opaque = Gfx::Color::from_string(StringView { hex, sizeof(hex) - 1 });
    check(opaque.has_value() && opaque->red() == static_cast<u8>((argc << 4) | 2)
            && opaque->green() == 0x34 && opaque->blue() == 0x56 && opaque->alpha() == 255,
        "Color hex parse wrong");
    auto serialized = opaque->serialize_a_srgb_value();
    auto parsed = Gfx::Color::from_string(serialized.bytes_as_string_view());
    check(parsed.has_value() && parsed.value() == opaque.value(), "Color opaque CSS round-trip wrong");
    check(Gfx::Color::from_string("ReBeccAPurple"sv).value() == Gfx::Color(0x66, 0x33, 0x99),
        "Color named parse wrong");
    check(!Gfx::Color::from_string("#nope"sv).has_value()
            && !Gfx::Color::from_string("rgb(1,2)"sv).has_value(),
        "Color malformed parse accepted");
    auto alpha = Gfx::Color::from_string("#12345680"sv);
    check(alpha.has_value() && alpha->alpha() == 128
            && alpha->serialize_a_srgb_value() == "rgba(18, 52, 86, 0.5)"sv,
        "Color alpha serialization wrong");
    check(AK::ByteString::formatted("{}", Gfx::Color(18, 52, 86)) == "rgb(18, 52, 86)"sv,
        "Color formatter wrong");
    auto near = [](double actual, double expected) {
        return AK::abs(actual - expected) < 1e-6;
    };
    check(near(Gfx::Color(Gfx::Color::Red).relative_luminance(), 0.2126)
            && near(Gfx::Color(128, 128, 128).relative_luminance(), 0.2158605)
            && near(Gfx::Color(Gfx::Color::White).contrast_ratio(Gfx::Color::Black), 21.0),
        "Color actual luminance/contrast wrong");

    IPC::MessageBuffer gfx_buffer;
    IPC::Encoder gfx_encoder(gfx_buffer);
    Gfx::IntPoint ip { -argc - 1, argc + 4 };
    Gfx::IntSize is { argc + 8, 7 };
    Gfx::IntRect ir { ip, is };
    Gfx::FloatPoint fp { static_cast<float>(argc) + 0.5f, -2.25f };
    Gfx::FloatSize fs { 3.5f, static_cast<float>(argc) + 1.25f };
    Gfx::FloatRect fr { fp, fs };
    MUST(gfx_encoder.encode(ip));
    MUST(gfx_encoder.encode(is));
    MUST(gfx_encoder.encode(ir));
    MUST(gfx_encoder.encode(fp));
    MUST(gfx_encoder.encode(fs));
    MUST(gfx_encoder.encode(fr));
    MUST(gfx_encoder.encode(alpha.value()));
    auto gfx_bytes = gfx_buffer.data().span();
    Array<u8, 8> point_bytes { 0xfe, 0xff, 0xff, 0xff, 5, 0, 0, 0 };
    check(argc == 1 && gfx_bytes.slice(0, 8) == point_bytes.span(), "geometry independent wire bytes wrong");
    Array<u8, 4> color_bytes { 0x56, 0x34, 0x12, 0x80 };
    check(gfx_bytes.slice(gfx_bytes.size() - 4) == color_bytes.span(), "Color independent wire bytes wrong");
    FixedMemoryStream gfx_stream(gfx_bytes);
    IPC::Decoder gfx_decoder(gfx_stream, attachments);
    check(MUST(gfx_decoder.decode<Gfx::IntPoint>()) == ip, "IntPoint generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::IntSize>()) == is, "IntSize generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::IntRect>()) == ir, "IntRect generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::FloatPoint>()) == fp, "FloatPoint generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::FloatSize>()) == fs, "FloatSize generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::FloatRect>()) == fr, "FloatRect generated codec wrong");
    check(MUST(gfx_decoder.decode<Gfx::Color>()) == alpha.value(), "Color codec wrong");
    check(gfx_stream.is_eof(), "unexpected trailing Gfx data");
    FixedMemoryStream truncated_gfx(gfx_bytes.slice(0, 3));
    IPC::Decoder truncated_gfx_decoder(truncated_gfx, attachments);
    check(truncated_gfx_decoder.decode<Gfx::IntRect>().is_error(), "truncated geometry accepted");
    FixedMemoryStream truncated_color(gfx_bytes.slice(gfx_bytes.size() - 2));
    IPC::Decoder truncated_color_decoder(truncated_color, attachments);
    check(truncated_color_decoder.decode<Gfx::Color>().is_error(), "truncated Color accepted");
    puts("r9 actual LibGfx Color and generated geometry codecs: CSS, luminance, wire and malformed input ok");
}
