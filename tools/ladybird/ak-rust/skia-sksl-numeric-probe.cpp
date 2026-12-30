// Test actual pinned SkSL numeric routines; expected digest from the
// original unmodified SkSLString.cpp, genuine libc++ 22.1.8 host reference.
// The native implementation links only actual LLVM source objects.
#include "src/sksl/SkSLString.h"
#include "src/sksl/tracing/SkSLDebugTracePriv.h"
#include "src/utils/SkShaderUtils.h"
#include <bit>
#include <cstdint>
#include <cstdio>
#include <cerrno>
#include <cstdlib>

static uint64_t hash_value = 14695981039346656037ULL;
static void byte(uint8_t b) {
    hash_value ^= b;
    hash_value *= 1099511628211ULL;
}
static void text(std::string_view s) {
    for (char c : s)
        byte(static_cast<uint8_t>(c));
    byte(0xff);
}
static void number(uint32_t n) {
    for (int i=0;i<4;++i)
        byte(static_cast<uint8_t>(n >> (8*i)));
}
static void record_parse(std::string_view s) {
    float value = 42;
    errno = 5;
    bool ok = SkSL::stod(s, &value);
    byte(ok);
    number(std::bit_cast<uint32_t>(value));
    number(errno);
}
extern "C" bool r9_skia_sksl_numeric_check() {
    hash_value = 14695981039346656037ULL;
    uint64_t state = 0x1e1665c652f816a7ULL;
    auto next = [&] {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        return state;
    };
    constexpr uint64_t doubles[] = {0,1,2,0x8000000000000000ULL,0x0010000000000000ULL,
        0x000fffffffffffffULL,0x7fefffffffffffffULL,0x7ff0000000000000ULL,
        0xfff0000000000000ULL,0x7ff8000000000000ULL,0xfff8000000000000ULL};
    for (auto v : doubles)
        text(skstd::to_string(std::bit_cast<double>(v)));
    for (int i=0;i<512;++i) {
        text(skstd::to_string(std::bit_cast<double>(next())));
        text(skstd::to_string(std::bit_cast<float>(uint32_t(next()))));
    }
    constexpr const char* inputs[] = {""," ","0","-0","+0","1","1.","1e","1e+","1e-","1e+2",
        "1e+2foo","1e+2xyz","123abc","1.2.3","0x1p2","0x.8","0xg","0x","1p","1e-2","1e400",
        "1e-400","1e-40","1.17549435e-38","1.40129846e-45","3.40282347e+38","3.4028236e+38",
        "inf","nan","-inf","-nan","abc","0XFF","0x1p+2","  +1.25","\v\t-1.5Q","1,234.5","1_2",
        ".","+.","-.","1.0e+","-","x","2E3","2E3E4","1++2","-0x1.8p1","0x1p"};
    for (auto s : inputs)
        record_parse(s);
    constexpr std::string_view alphabet="0123456789abcdefABCDEFxX+-pP. Q_";
    for (int i=0;i<512;++i) {
        std::string s;
        for (uint64_t n=next()%18;n;--n)
            s+=alphabet[next()%alphabet.size()];
        record_parse(s);
    }
    // Original pinned SkSLString (native host libc++ 22.1.8 reference).
    if (hash_value != 0x957c20bff32b66faULL)
        return false;
    SKSL_INT integer = 0;
    if (!SkSL::stoi("0xffffffffU", &integer) || integer != 0xffffffffLL
        || !SkSL::stoi("077", &integer) || integer != 63
        || SkSL::stoi("0x100000000", &integer) || SkSL::stoi("12z", &integer))
        return false;
    // Exercise the two source-local stream adaptations with exact output,
    // including a row boundary, uppercase hex and trailing empty line.
    constexpr uint32_t spirv[] = {0,1,2,3,4,5,6,7,8,0xabcdef,0xffffffffU};
    const std::string preamble =
        "Paste the following SPIR-V binary in https://www.khronos.org/spir/visualizer/\n"
        "      or pass to `spirv-dis` (optionally with `--comment --nested-indent`)\n";
    if (SkShaderUtils::SpirvAsHexStream(spirv) != preamble +
        "0x00000000,0x00000001,0x00000002,0x00000003,0x00000004,"
        "0x00000005,0x00000006,0x00000007,0x00000008,0x00ABCDEF,\n0xFFFFFFFF,"
        || SkShaderUtils::SpirvAsHexStream({}) != preamble)
        return false;
    SkSL::DebugTracePriv debug;
    debug.setSource("one\n\ntwo\n");
    if (debug.fSource != std::vector<std::string>{"one", "", "two", ""})
        return false;
    debug.setSource("");
    if (debug.fSource != std::vector<std::string>{""})
        return false;
    // Actual upstream variadic routine exercises pinned LLVM printf.
    // Verify long and short output, floating point, precision, alternate form,
    // truncation, count-only and native stream return values.
    std::string long_text(300,'a');
    char truncated[5] = {};
    if (snprintf(truncated, sizeof(truncated), "%#08x", 0x1aU) != 8
        || std::string_view(truncated) != "0x00"
        || snprintf(nullptr, 0, "%.4f", 1.25) != 6)
        return false;
    int count = -1;
    if (snprintf(nullptr, 0, "r9%n!", &count) != 3 || count != 2)
        return false;
    errno = EINVAL;
    if (fprintf(stdout, "r9 native LLVM printf: %.4f %+.5d %#08X\n", 1.25, 7, 0x1aU) != 46
        || errno != EINVAL)
        return false;
    return SkSL::String::printf("%s:%u", "r9", 7U) == "r9:7"
        && SkSL::String::printf("%s", long_text.c_str()) == long_text
        && SkSL::String::printf("%.4f %+.5d %#08X", 1.25, 7, 0x1aU) == "1.2500 +00007 0X00001A";
}

extern "C" void r9_skia_unsupported_format(uint32_t) {
    // LLVM rejects null %n targets. The original SkSL wrapper must not
    // cast its -1 result to size_t and allocate/append it.
    (void)SkSL::String::printf("%n", static_cast<int*>(nullptr));
}
