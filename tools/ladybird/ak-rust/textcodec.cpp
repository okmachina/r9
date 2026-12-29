#include <RustFFI.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
using namespace TextCodec::FFI;
extern "C" bool r9_textcodec_streaming_probe();
void r9_gc_generated_ffi_probe();
namespace {
void expect(bool ok, const char* message) {
    if (!ok) { fputs(message, stderr); fputc('\n', stderr); abort(); }
}
struct Output {
    uint8_t bytes[10000];
    size_t length;
    size_t calls;
    size_t errors;
};
void append(void* context, const uint8_t* bytes, size_t len) {
    auto& out = *static_cast<Output*>(context);
    expect(len <= sizeof(out.bytes) - out.length, "callback overflow");
    if (len) memcpy(out.bytes + out.length, bytes, len);
    out.length += len; ++out.calls;
}
void append_error(void* context, uint32_t codepoint) {
    auto& out = *static_cast<Output*>(context);
    expect(codepoint == 0x1f30d, "unmappable codepoint");
    ++out.errors;
}
void append_utf16(void* context, const uint16_t* units, size_t len) {
    expect(len == 1 && units[0] == 0x3042, "UTF16 Shift_JIS");
    *static_cast<bool*>(context) = true;
}
}
extern "C" int r9_mixed_main(int, char const* const*) {
    constexpr uint8_t label[] = "Shift_JIS";
    const uint8_t* name = nullptr;
    size_t len = 0;
    expect(textcodec_rust_get_standardized_encoding(label, sizeof(label)-1, &name, &len)
           && len == sizeof(label)-1 && memcmp(name,label,len)==0, "standardized label");
    constexpr uint8_t input[] = {0x82, 0xa0};
    Output out {};
    expect(textcodec_rust_decode_to_utf8(label, sizeof(label)-1,input,sizeof(input),true,&out,append)
           && out.length == 3 && memcmp(out.bytes,"\xe3\x81\x82",3)==0 && out.calls == 1, "Shift_JIS UTF8");
    bool decoded = false;
    expect(textcodec_rust_decode_to_utf16(label,sizeof(label)-1,input,sizeof(input),&decoded,append_utf16) && decoded, "Shift_JIS UTF16");
    out = {};
    expect(!textcodec_rust_decode_to_utf8(label,sizeof(label)-1,input,1,true,&out,append) && out.calls == 0, "fatal incomplete Shift_JIS");
    static uint8_t long_input[8192];
    memset(long_input,'x',sizeof(long_input));
    out = {};
    expect(textcodec_rust_encode_from_utf8(label,sizeof(label)-1,long_input,sizeof(long_input),&out,append,append_error)
           && out.length == sizeof(long_input) && out.calls >= 2 && out.errors == 0 && memcmp(out.bytes,long_input,sizeof(long_input)) == 0, "multi-callback encoder");
    constexpr uint8_t unmappable[] = {'a',0xf0,0x9f,0x8c,0x8d,'b'};
    out = {};
    expect(textcodec_rust_encode_from_utf8(label,sizeof(label)-1,unmappable,sizeof(unmappable),&out,append,append_error)
           && out.length == 2 && memcmp(out.bytes,"ab",2)==0 && out.errors == 1, "unmappable callback");
    expect(r9_textcodec_streaming_probe(), "actual streaming reset/fatal");
    puts("r9 actual LibTextCodec Rust/C++ FFI: Shift_JIS callbacks and streaming ok");
    r9_gc_generated_ffi_probe();
    return 0;
}
