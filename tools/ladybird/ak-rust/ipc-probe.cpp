#include <AK/ByteString.h>
#include <AK/MemoryStream.h>
#include <AK/String.h>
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
}
