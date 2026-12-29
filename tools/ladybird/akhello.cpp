// Real upstream Ladybird AK on r9 (#166, epic #88, follow-up to
// #131): AK::Vector, AK::ErrorOr/TRY, AK::Optional, AK::StringView,
// AK::Checked and AK::Variant from the pinned vendored subset in
// upstream/ (BSD-2-Clause, unmodified), allocating through upstream
// AK/kmalloc.cpp onto r9's one shared native heap. Exact output is
// asserted in the aarch64 guest smoke (xtask) as /bin/akhello.
// The r9-side hook surface is ak_shim.cpp; what does not work yet
// is listed in upstream/GAPS.md.
// — Muse (ok machina)
#include <AK/Checked.h>
#include <AK/Error.h>
#include <AK/Optional.h>
#include <AK/Format.h>
#include <AK/String.h>
#include <AK/StringBuilder.h>
#include <AK/StringView.h>
#include <AK/Utf16FlyString.h>
#include <AK/Utf16StringBuilder.h>
#include <AK/Utf8View.h>
#include <AK/Variant.h>
#include <AK/Vector.h>
#include <LibTextCodec/Decoder.h>
#include <LibTextCodec/Encoder.h>

#include <compare>
#include <errno.h>
#include <limits>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

namespace {

[[noreturn]] void fail(char const* message)
{
    fputs("akhello: FAIL: ", stderr);
    fputs(message, stderr);
    fputc('\n', stderr);
    abort();
}

void expect(bool condition, char const* message)
{
    if (!condition)
        fail(message);
}

void print_line(char const* line)
{
    fputs(line, stdout);
    fputc('\n', stdout);
}

// Sum 1..=100 through a heap-grown AK::Vector, propagating
// allocation failure as AK::ErrorOr exactly as upstream code does.
AK::ErrorOr<int> vector_sum()
{
    AK::Vector<int> values;
    for (int i = 1; i <= 100; ++i)
        TRY(values.try_append(i));
    if (values.size() != 100 || values.capacity() < 100)
        return AK::Error::from_errno(EINVAL);
    int sum = 0;
    for (int value : values.span())
        sum += value;
    return sum;
}

AK::ErrorOr<int> always_fails()
{
    return AK::Error::from_errno(ENOMEM);
}

} // namespace

// r9's entry convention (user/libc runtime): extern "C" void main,
// not upstream LibMain's int main — see upstream/GAPS.md.
extern "C" void main(int, char const* const*)
{
    auto sum = vector_sum();
    expect(!sum.is_error(), "vector_sum errored");
    expect(sum.value() == 5050, "AK::Vector sum != 5050");
    print_line("akhello: AK::Vector heap growth + ErrorOr/TRY ok");

    auto failed = always_fails();
    expect(failed.is_error(), "ErrorOr error path not taken");
    expect(failed.error().is_errno() && failed.error().code() == ENOMEM,
        "AK::Error errno round-trip");
    print_line("akhello: AK::Error errno ok");

    AK::Optional<int> maybe;
    expect(!maybe.has_value(), "empty Optional has value");
    maybe = 42;
    expect(maybe.has_value() && maybe.value() == 42, "Optional value");
    print_line("akhello: AK::Optional ok");

    AK::StringView view = "ladybird on r9"sv;
    expect(view.length() == 14, "StringView length");
    expect(view.substring_view(0, 8) == "ladybird"sv, "StringView substring");
    expect(view.substring_view(9) == "on r9"sv, "StringView tail");
    print_line("akhello: AK::StringView ok");

    AK::Checked<size_t> checked = static_cast<size_t>(-1);
    checked += 1;
    expect(checked.has_overflow(), "Checked overflow not detected");
    AK::Checked<int> fine = 40;
    fine += 2;
    expect(!fine.has_overflow() && fine.value() == 42, "Checked value");
    print_line("akhello: AK::Checked ok");

    AK::Variant<int, AK::StringView> variant = "ak"sv;
    expect(variant.has<AK::StringView>(), "Variant has<StringView>");
    expect(variant.get<AK::StringView>() == "ak"sv, "Variant get");
    variant = 7;
    expect(variant.has<int>() && variant.get<int>() == 7, "Variant reassign");
    print_line("akhello: AK::Variant ok");

    // Inline-capacity Vector: no heap allocation until it outgrows 4.
    AK::Vector<int, 4> small;
    for (int i = 0; i < 4; ++i)
        expect(!small.try_append(i).is_error(), "inline Vector append");
    expect(small.size() == 4 && small[3] == 3, "inline Vector contents");
    print_line("akhello: AK::Vector inline capacity ok");

    // AK::String closure (#170): real upstream String/StringBuilder/
    // ByteString/Utf8View over simdutf, generated AK/Debug.h.
    auto greeting = AK::String::from_utf8("ladybird"sv);
    expect(!greeting.is_error(), "String::from_utf8 errored");
    AK::StringBuilder builder;
    expect(!builder.try_append(greeting.value()).is_error(), "StringBuilder append String");
    expect(!builder.try_append(" on r9 (Plan 9)"sv).is_error(), "StringBuilder append view");
    auto built = builder.to_string();
    expect(!built.is_error(), "StringBuilder::to_string errored");
    expect(built.value() == "ladybird on r9 (Plan 9)"sv, "StringBuilder contents");
    expect(built.value().bytes_as_string_view().starts_with("ladybird"sv), "String starts_with");
    auto invalid = AK::String::from_utf8("\xff\xfe"sv);
    expect(invalid.is_error(), "String::from_utf8 accepted invalid UTF-8");
    AK::Utf8View utf8 = built.value().code_points();
    size_t code_points = 0;
    for (auto it = utf8.begin(); it != utf8.end(); ++it)
        ++code_points;
    expect(code_points == built.value().bytes_as_string_view().length(), "Utf8View code point count");
    print_line("akhello: AK::String + StringBuilder + Utf8View ok");

    // AK::Format closure (#170): formatted String through upstream
    // Format.cpp + zmij float formatting.
    auto formatted = AK::String::formatted("{} {} {:.2f}", "ladybird"sv, 42, 3.14159);
    expect(!formatted.is_error(), "String::formatted errored");
    expect(formatted.value() == "ladybird 42 3.14"sv, "String::formatted contents");
    print_line("akhello: AK::Format ok");

    // Dot's #169 review regressions: posix_memalign rejects
    // alignment 0 / below pointer size / overflow without touching
    // *memptr or errno, and a valid request returns aligned, usable
    // storage; partial_ordering::unordered compares false every way
    // against 0 (both directions) and equal to itself as a category,
    // while ordinary orderings keep their relations.
    void* sentinel = reinterpret_cast<void*>(static_cast<size_t>(0x1234));
    void* out_ptr = sentinel;
    errno = 0;
    expect(posix_memalign(&out_ptr, 0, 64) == EINVAL, "posix_memalign alignment 0");
    expect(out_ptr == sentinel && errno == 0, "posix_memalign failure side effects");
    expect(posix_memalign(&out_ptr, sizeof(void*) / 2, 64) == EINVAL, "posix_memalign small alignment");
    expect(posix_memalign(&out_ptr, 24, 64) == EINVAL, "posix_memalign non-power-of-two");
    expect(posix_memalign(&out_ptr, 64, static_cast<size_t>(-1)) == ENOMEM, "posix_memalign overflow");
    expect(out_ptr == sentinel && errno == 0, "posix_memalign overflow side effects");
    // Valid alignment, non-overflowing but impossible size: this
    // reaches aligned_alloc, which sets errno=ENOMEM on failure, so
    // it exercises posix_memalign's errno save/restore (the overflow
    // case above returns before the call). The nonzero sentinel
    // errno must survive and *memptr must stay untouched.
    errno = EINVAL;
    expect(posix_memalign(&out_ptr, 64, static_cast<size_t>(1) << 40) == ENOMEM, "posix_memalign impossible allocation");
    expect(out_ptr == sentinel && errno == EINVAL, "posix_memalign impossible allocation side effects");
    errno = 0;
    expect(posix_memalign(&out_ptr, 64, 100) == 0 && out_ptr != sentinel, "posix_memalign valid");
    expect(reinterpret_cast<size_t>(out_ptr) % 64 == 0, "posix_memalign alignment honoured");
    static_cast<char*>(out_ptr)[99] = 'x';
    expect(static_cast<char*>(out_ptr)[99] == 'x', "posix_memalign storage usable");
    free(out_ptr);
    auto unordered = std::partial_ordering::unordered;
    expect(!(unordered < 0) && !(unordered <= 0) && !(unordered > 0) && !(unordered >= 0)
            && !(unordered == 0) && (unordered != 0),
        "partial_ordering unordered vs 0");
    expect(!(0 < unordered) && !(0 <= unordered) && !(0 > unordered) && !(0 >= unordered)
            && !(0 == unordered) && (0 != unordered),
        "0 vs partial_ordering unordered");
    expect(unordered == std::partial_ordering::unordered, "partial_ordering category equality");
    expect(std::partial_ordering::less < 0 && std::partial_ordering::greater > 0
            && std::partial_ordering::equivalent == 0
            && std::partial_ordering::less != std::partial_ordering::greater,
        "partial_ordering ordinary relations");
    print_line("akhello: posix_memalign + partial_ordering regressions ok");

    // Dot/Codex #175 regressions: fly strings intern to one
    // identity across Latin-1/UTF-8/UTF-16 entry points (long
    // content, so heap storage), non-ASCII Latin-1 keeps its
    // metadata, the weak table drops back to baseline when the
    // last owner dies; getpid reads the native #c/pid; signed
    // numeric_limits are real bounds.
    {
        size_t baseline = AK::Utf16FlyString::number_of_utf16_fly_strings();
        {
            auto from_ascii = AK::Utf16FlyString::from_ascii_without_validation("abcdefghijk"sv);
            char16_t const units[] = u"abcdefghijk";
            auto from_utf16 = AK::Utf16FlyString::from_utf16(AK::Utf16View { units, 11 });
            auto from_utf8 = AK::Utf16FlyString::from_utf8("abcdefghijk"sv);
            expect(from_ascii == from_utf16 && from_ascii == from_utf8,
                "fly-string identity across encodings");
            expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline + 1,
                "fly-string table holds one entry");
            // Long Latin-1 with U+00E9: same identity via UTF-8
            // (c3 a9) and UTF-16, and the view must not claim ASCII.
            auto latin1 = AK::Utf16FlyString::from_utf16(
                AK::Utf16View::from_latin1({ reinterpret_cast<unsigned char const*>("caf\xe9-abcdefgh"), 13 }, false));
            auto latin1_utf8 = AK::Utf16FlyString::from_utf8("caf\xc3\xa9-abcdefgh"sv);
            expect(latin1 == latin1_utf8, "fly-string Latin-1 identity");
            expect(!latin1.view().is_ascii(), "fly-string Latin-1 marked ASCII");
            auto round_trip = latin1.view().to_utf8();
            expect(!round_trip.is_error()
                    && round_trip.value() == "caf\xc3\xa9-abcdefgh"sv,
                "fly-string Latin-1 to_utf8");
        }
        expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline,
            "fly-string table not weak (leaks entries)");
        // Short ASCII content in heap storage (builder trimmed
        // from "a" + U+0100 down to "a") must normalize to the
        // inline identity, not intern its heap pointer.
        AK::Utf16StringBuilder builder;
        builder.append_ascii('a');
        builder.append_code_unit(u'\u0100');
        builder.trim(1);
        auto trimmed = builder.to_string();
        expect(trimmed.has_long_storage(), "trimmed string lost heap storage (regression setup)");
        AK::Utf16FlyString from_trimmed { trimmed };
        expect(from_trimmed == AK::Utf16FlyString::from_ascii_without_validation("a"sv),
            "fly-string short ASCII identity split");
        expect(AK::Utf16FlyString::number_of_utf16_fly_strings() == baseline,
            "fly-string short ASCII entered table");
    }
    {
        // mktime normalization (AK %j ordinal dates): January
        // tm_mday = ordinal day must come back as the real
        // month/day, crossing months and the leap day.
        struct tm tm {};
        tm.tm_year = 2024 - 1900;
        tm.tm_mon = 0;
        tm.tm_mday = 366; // leap year: 31 Dec 2024, a Tuesday
        expect(mktime(&tm) != -1, "mktime ordinal 366 failed");
        expect(tm.tm_year == 2024 - 1900 && tm.tm_mon == 11 && tm.tm_mday == 31
                && tm.tm_yday == 365 && tm.tm_wday == 2,
            "mktime ordinal 366 not normalized");
        tm = {};
        tm.tm_year = 2024 - 1900;
        tm.tm_mday = 60; // leap year: 29 Feb
        expect(mktime(&tm) != -1 && tm.tm_mon == 1 && tm.tm_mday == 29,
            "mktime ordinal 60 leap not normalized");
        tm = {};
        tm.tm_year = 2023 - 1900;
        tm.tm_mday = 60; // non-leap: 1 Mar
        expect(mktime(&tm) != -1 && tm.tm_mon == 2 && tm.tm_mday == 1,
            "mktime ordinal 60 non-leap not normalized");
    }
    {
        int pid = getpid();
        expect(pid > 0, "getpid not positive");
        FILE* f = fopen("#c/pid", "r");
        expect(f != nullptr, "open #c/pid");
        char buf[32] = {};
        size_t n = fread(buf, 1, sizeof(buf) - 1, f);
        fclose(f);
        long parsed = 0;
        bool any = false;
        for (size_t i = 0; i < n; ++i) {
            if (buf[i] >= '0' && buf[i] <= '9') {
                parsed = parsed * 10 + (buf[i] - '0');
                any = true;
            }
        }
        expect(any && parsed == pid, "getpid disagrees with #c/pid");
    }
    expect(std::numeric_limits<int>::max() == 2147483647
            && std::numeric_limits<int>::min() == -2147483647 - 1
            && std::numeric_limits<long long>::max() > 0
            && std::numeric_limits<short>::max() == 32767
            && std::numeric_limits<signed char>::min() == -128,
        "signed numeric_limits bounds");
    {
        // printf subset fails closed (Dot #175): unsupported
        // conversions/lengths/precision return -1/EINVAL and
        // NUL-terminate, instead of emitting literally and
        // desynchronizing the va_list ("%n %s" would read the
        // int* as the char*). Supported forms keep working,
        // including the %.*s precision bound.
        char buf[64];
        int n_written = -1;
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "%n %s", &n_written, "x") == -1 && errno == EINVAL
                && buf[0] == '\0' && n_written == -1,
            "printf %n not fail-closed");
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "%ls %s", L"x", "y") == -1 && errno == EINVAL && buf[0] == '\0',
            "printf %ls not fail-closed");
        errno = 0;
        expect(snprintf(buf, sizeof(buf), "ab%f", 1.5) == -1 && errno == EINVAL
                && buf[0] == 'a' && buf[1] == 'b' && buf[2] == '\0',
            "printf %f not fail-closed");
        expect(snprintf(buf, sizeof(buf), "%.3d", 7) == -1 && errno == EINVAL,
            "printf integer precision not fail-closed");
        expect(snprintf(buf, sizeof(buf), "%hd", 7) == -1 && errno == EINVAL,
            "printf %hd not fail-closed");
        expect(snprintf(buf, sizeof(buf), "trailing %") == -1 && errno == EINVAL,
            "printf trailing % not fail-closed");
        char three[3] = { 'a', 'b', 'c' };
        expect(snprintf(buf, sizeof(buf), "%*d", 1000001, 7) == -1 && errno == EINVAL,
            "printf * width cap not enforced");
        expect(snprintf(buf, sizeof(buf), "%.*s", 1000001, "x") == -1 && errno == EINVAL,
            "printf * precision cap not enforced");
        // Failed stream: fprintf to a read-only stream must
        // return negative, not claim success (fputc EOF).
        FILE* read_only = fopen("#c/pid", "r");
        expect(read_only != nullptr, "open #c/pid for printf failure regression");
        errno = 0;
        expect(fprintf(read_only, "x%d", 7) < 0 && errno != 0,
            "printf failed stream claimed success");
        fclose(read_only);
        expect(snprintf(buf, sizeof(buf), "%.3s %+d % d %02x", three, 5, 5, 0xab) == 12
                && buf[0] == 'a' && buf[2] == 'c' && buf[4] == '+' && buf[7] == ' ' && buf[11] == 'b',
            "printf supported forms broken");
    }
    print_line("akhello: fly-string + getpid + limits + mktime + printf regressions ok");

    // LibTextCodec closure (#176): pinned upstream Decoder/Encoder
    // C++ over the labelled r9 FFI shim (core encodings only; the
    // upstream Rust/encoding_rs core needs a Rust std target).
    {
        auto standardized = TextCodec::get_standardized_encoding(" UTF8 "sv);
        expect(standardized.has_value() && *standardized == "UTF-8"sv, "TextCodec standardized utf8 label");
        standardized = TextCodec::get_standardized_encoding("utf-16"sv);
        expect(standardized.has_value() && *standardized == "UTF-16LE"sv, "TextCodec standardized utf-16 label");
        standardized = TextCodec::get_standardized_encoding("latin1"sv);
        expect(standardized.has_value() && *standardized == "windows-1252"sv, "TextCodec standardized latin1 label");
        expect(!TextCodec::decoder_for("nonsense"sv).has_value(), "TextCodec unknown label accepted");

        auto utf8_decoder = TextCodec::decoder_for("utf-8"sv);
        expect(utf8_decoder.has_value(), "TextCodec utf-8 decoder missing");
        // Ill-formed UTF-8: 0xFF is one U+FFFD; a truncated
        // three-byte sequence (E2 82 at end) is one U+FFFD for the
        // maximal subpart, not two.
        u8 const ill_formed[] = { 'a', 0xFF, 'b', 0xE2, 0x82 };
        auto replaced = utf8_decoder->to_utf8({ ill_formed, sizeof(ill_formed) });
        expect(!replaced.is_error(), "TextCodec utf-8 replacement decode errored");
        expect(replaced.value() == "a\xEF\xBF\xBD" "b\xEF\xBF\xBD"sv, "TextCodec utf-8 replacement contents");
        auto fatal = utf8_decoder->to_utf8({ ill_formed, sizeof(ill_formed) }, TextCodec::ErrorMode::Fatal);
        expect(fatal.is_error(), "TextCodec utf-8 fatal decode accepted ill-formed input");
        // Surrogate encoded in UTF-8 (ED A0 80): three U+FFFD.
        u8 const surrogate[] = { 0xED, 0xA0, 0x80 };
        auto surrogate_decoded = utf8_decoder->to_utf8({ surrogate, sizeof(surrogate) });
        expect(!surrogate_decoded.is_error()
                && surrogate_decoded.value() == "\xEF\xBF\xBD\xEF\xBF\xBD\xEF\xBF\xBD"sv,
            "TextCodec utf-8 surrogate replacement");
        print_line("akhello: LibTextCodec UTF-8 decode ok");

        // UTF-16LE -> UTF-8: 'a', U+1F600 surrogate pair, then a
        // lone high surrogate plus a trailing odd byte at EOF:
        // WHATWG treats that as ONE error (single U+FFFD).
        auto utf16le_decoder = TextCodec::decoder_for("utf-16le"sv);
        expect(utf16le_decoder.has_value(), "TextCodec utf-16le decoder missing");
        u8 const utf16le[] = { 0x61, 0x00, 0x3D, 0xD8, 0x00, 0xDE, 0x00, 0xD8, 0x62 };
        auto from_utf16le = utf16le_decoder->to_utf8({ utf16le, sizeof(utf16le) });
        expect(!from_utf16le.is_error(), "TextCodec utf-16le decode errored");
        expect(from_utf16le.value() == "a\xF0\x9F\x98\x80\xEF\xBF\xBD"sv,
            "TextCodec utf-16le decode contents");
        // UTF-16BE -> UTF-16: 'a', U+00E9.
        auto utf16be_decoder = TextCodec::decoder_for("utf-16be"sv);
        expect(utf16be_decoder.has_value(), "TextCodec utf-16be decoder missing");
        u8 const utf16be[] = { 0x00, 0x61, 0x00, 0xE9 };
        auto from_utf16be = utf16be_decoder->to_utf16({ utf16be, sizeof(utf16be) });
        expect(!from_utf16be.is_error(), "TextCodec utf-16be decode errored");
        expect(from_utf16be.value().length_in_code_units() == 2
                && from_utf16be.value().code_unit_at(0) == u'a'
                && from_utf16be.value().code_unit_at(1) == 0xE9,
            "TextCodec utf-16be decode contents");
        // UTF-8 -> UTF-16 through the upstream simdutf fast path:
        // U+1F600 becomes a surrogate pair.
        u8 const emoji[] = { 0xF0, 0x9F, 0x98, 0x80 };
        auto emoji_utf16 = utf8_decoder->to_utf16({ emoji, sizeof(emoji) });
        expect(!emoji_utf16.is_error()
                && emoji_utf16.value().length_in_code_units() == 2
                && emoji_utf16.value().code_unit_at(0) == 0xD83D
                && emoji_utf16.value().code_unit_at(1) == 0xDE00,
            "TextCodec utf-8 to utf-16 surrogate pair");
        // BOM sniffing in the upstream C++ decode_to_utf8: a
        // UTF-16LE BOM overrides the UTF-8 fallback and is removed.
        u8 const bom_input[] = { 0xFF, 0xFE, 0x61, 0x00 };
        auto bom_decoded = TextCodec::decode_to_utf8({ bom_input, sizeof(bom_input) }, *utf8_decoder);
        expect(!bom_decoded.is_error() && bom_decoded.value() == "a"sv, "TextCodec BOM sniff decode");
        print_line("akhello: LibTextCodec UTF-16 decode ok");

        // windows-1252 decode: 0x93/0x94 are curly quotes, 0xE9 is
        // U+00E9; encode reverses it, and U+1F600 is unmappable.
        auto windows_decoder = TextCodec::decoder_for("windows-1252"sv);
        expect(windows_decoder.has_value(), "TextCodec windows-1252 decoder missing");
        u8 const windows_bytes[] = { 0x93, 'a', 0x94, 0xE9 };
        auto windows_decoded = windows_decoder->to_utf8({ windows_bytes, sizeof(windows_bytes) });
        expect(!windows_decoded.is_error()
                && windows_decoded.value() == "\xE2\x80\x9C" "a\xE2\x80\x9D\xC3\xA9"sv,
            "TextCodec windows-1252 decode contents");
        auto windows_encoder = TextCodec::encoder_for("latin1"sv);
        expect(windows_encoder.has_value(), "TextCodec windows-1252 encoder missing");
        AK::Vector<u8> encoded_bytes;
        u32 unmappable = 0;
        auto encode_result = windows_encoder->process(
            AK::Utf8View { "\xE2\x80\x9C" "a\xF0\x9F\x98\x80\xC3\xA9"sv },
            [&](AK::ReadonlyBytes bytes) -> AK::ErrorOr<void> {
                // Chunks arrive per run (flush before the
                // unmappable code point, then the tail): append,
                // never replace.
                for (auto byte : bytes)
                    TRY(encoded_bytes.try_append(byte));
                return {};
            },
            [&](u32 code_point) -> AK::ErrorOr<void> {
                unmappable = code_point;
                return {};
            });
        expect(!encode_result.is_error(), "TextCodec windows-1252 encode errored");
        AK::ByteString encoded { encoded_bytes.span() };
        expect(encoded.length() == 3
                && static_cast<u8>(encoded[0]) == 0x93
                && encoded[1] == 'a'
                && static_cast<u8>(encoded[2]) == 0xE9,
            "TextCodec windows-1252 encode contents");
        expect(unmappable == 0x1F600, "TextCodec windows-1252 unmappable code point");
        // UTF-16's output encoding is UTF-8 (upstream
        // get_output_encoding), so its encoder passes UTF-8 through.
        auto utf16_encoder = TextCodec::encoder_for("utf-16le"sv);
        expect(utf16_encoder.has_value(), "TextCodec utf-16 encoder missing");
        AK::ByteString passthrough;
        auto passthrough_result = utf16_encoder->process(
            AK::Utf8View { "caf\xC3\xA9"sv },
            [&](AK::ReadonlyBytes bytes) -> AK::ErrorOr<void> {
                passthrough = AK::ByteString { bytes };
                return {};
            },
            [&](u32) -> AK::ErrorOr<void> { return AK::Error::from_errno(EINVAL); });
        expect(!passthrough_result.is_error() && passthrough == "caf\xC3\xA9"sv,
            "TextCodec utf-16 output-encoding passthrough");
        // Isomorphic decode/encode round-trip (upstream C++).
        auto isomorphic = TextCodec::isomorphic_decode("\xE9"sv);
        expect(isomorphic == "\xC3\xA9"sv, "TextCodec isomorphic decode");
        expect(TextCodec::isomorphic_encode(isomorphic.bytes_as_string_view()) == "\xE9"sv,
            "TextCodec isomorphic encode");
        print_line("akhello: LibTextCodec encode ok");
    }

    print_line("hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant+string ok");
}
