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
#include <AK/Random.h>
#include <AK/Format.h>
#include <AK/String.h>
#include <AK/StringBuilder.h>
#include <AK/StringView.h>
#include <AK/Utf16FlyString.h>
#include <AK/Utf16StringBuilder.h>
#include <AK/Utf8View.h>
#include <AK/Variant.h>
#include <AK/Vector.h>
#include <LibCore/ElapsedTimer.h>
#include <LibCore/File.h>
#include <LibCore/System.h>
#ifdef R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
#include <LibCrypto/Authentication/HMAC.h>
#include <LibCrypto/Hash/Hash.h>
#endif
#ifdef R9_EXPERIMENTAL_HTTP_SHIM
#include <AK/GenericLexer.h>
#include <LibHTTP/HTTP.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Status.h>
#include "http_client.h"
#endif

#include <compare>
#include <errno.h>
#include <limits>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <string.h>
#include <sys/stat.h>

// cabi secure-random entry (user/cabi/src/fd.rs, #c/random).
extern "C" int r9_secure_random(void*, size_t);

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

#ifdef R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
// Known-answer check for LibCrypto digests (#186): compare a
// Digest against its expected lowercase hex.
bool digest_is_hex(Crypto::Hash::Digest const& digest, char const* expected_hex)
{
    auto bytes = digest.bytes();
    size_t expected_len = 0;
    while (expected_hex[expected_len])
        ++expected_len;
    if (bytes.size() * 2 != expected_len)
        return false;
    auto nibble = [](char c) -> int {
        if (c >= '0' && c <= '9')
            return c - '0';
        if (c >= 'a' && c <= 'f')
            return c - 'a' + 10;
        return -1;
    };
    for (size_t i = 0; i < bytes.size(); ++i) {
        int hi = nibble(expected_hex[2 * i]);
        int lo = nibble(expected_hex[2 * i + 1]);
        if (hi < 0 || lo < 0 || bytes[i] != static_cast<u8>((hi << 4) | lo))
            return false;
    }
    return true;
}
#endif // R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO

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

    // AK::fill_with_random over #c/random (#174/#201). The
    // ordinary smoke boot is unseeded by design and entropy
    // fails closed there; the entropy-smoke lane boots seeded.
    // Probe availability through cabi first (calling
    // fill_with_random unseeded would abort, as it should):
    // unseeded, assert the refusal; seeded, two fills are
    // neither all-zero nor equal (equality of two honest
    // 32-byte fills is a 2^-256 event, not a flake). xtask
    // expects the line matching the lane.
    {
        u8 probe[32] = {};
        if (r9_secure_random(probe, sizeof(probe)) != 0) {
            print_line("akhello: AK::fill_with_random unavailable unseeded (fail closed) ok");
        } else {
            u8 first[32] = {};
            u8 second[32] = {};
            AK::fill_with_random({ first, sizeof(first) });
            AK::fill_with_random({ second, sizeof(second) });
            bool any_nonzero = false;
            bool differ = false;
            for (size_t i = 0; i < sizeof(first); ++i) {
                any_nonzero |= first[i] != 0;
                differ |= first[i] != second[i];
            }
            expect(any_nonzero && differ, "fill_with_random predictable or empty");
            print_line("akhello: AK::fill_with_random #c/random ok");
        }
    }

    // LibCore closure (#179): pinned upstream Core::File/Handle/
    // ElapsedTimer over r9-cabi's Plan 9 fd surface. The writable
    // regular tree in the guest is /env (#e): /bin is the
    // read-only boot tree, where create is refused. A fixed name
    // is used, removed first: File::create_temporary is honestly
    // unsupported until r9 has an entropy device (#174, its
    // get_random aborts fail-closed) and an atomic
    // create-exclusive primitive (MustBeNew is ENOSYS, asserted
    // below), so no predictable name generator stands in for it.
    {
        auto timer = Core::ElapsedTimer::start_new();
        expect(timer.is_valid(), "ElapsedTimer not valid");
        expect(!Core::System::sleep_ms(20).is_error(), "System::sleep_ms errored");
        expect(timer.elapsed_milliseconds() >= 1, "ElapsedTimer did not advance");
        print_line("akhello: LibCore ElapsedTimer + sleep_ms ok");

        constexpr auto path = "/env/akhello-libcore"sv;
        (void)remove("/env/akhello-libcore");
        auto opened = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!opened.is_error(), "File::open create errored");
        auto& file = *opened.value();
        expect(file.is_open(), "created File not open");
        constexpr auto payload = "ladybird on r9\nsecond line\n"sv;
        expect(!file.write_until_depleted(payload).is_error(),
            "File write_until_depleted errored");
        auto tell = file.tell();
        expect(!tell.is_error() && tell.value() == payload.length(),
            "File tell after write");
        auto stat = file.stat();
        expect(!stat.is_error()
                && stat.value().st_size == static_cast<off_t>(payload.length())
                && S_ISREG(stat.value().st_mode),
            "File stat size/mode");
        auto seeked = file.seek(0, AK::SeekMode::SetPosition);
        expect(!seeked.is_error() && seeked.value() == 0, "File seek to start");
        u8 buffer[64] = {};
        auto read = file.read_some({ buffer, sizeof(buffer) });
        expect(!read.is_error() && AK::StringView { read.value() } == payload,
            "File read_some contents");
        // Upstream sets is_eof only on a zero-byte read: reading
        // the last bytes does not itself report EOF.
        expect(!file.is_eof(), "File is_eof before empty read");
        auto eof_read = file.read_some({ buffer, sizeof(buffer) });
        expect(!eof_read.is_error() && eof_read.value().is_empty(),
            "File read_some at EOF not empty");
        expect(file.is_eof(), "File is_eof after empty read");
        print_line("akhello: LibCore File write/read/seek/stat ok");

        // Append through a reopened File (O_APPEND tracked in
        // r9-cabi; Plan 9 has no append mode), then buffered line
        // reads. Truncate goes through fwstat's length field,
        // which #e does not implement: it must fail honestly
        // (ENOSYS) and leave the contents alone, asserted below
        // with the other unsupported semantics.
        file.close();
        auto appended = Core::File::open(path,
            Core::File::OpenMode::Write | Core::File::OpenMode::Append);
        expect(!appended.is_error(), "File open append errored");
        expect(!appended.value()->write_until_depleted("third\n"sv).is_error(),
            "File append write errored");
        appended.value()->close();
        auto reopened = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!reopened.is_error(), "File reopen errored");
        auto contents = reopened.value()->read_until_eof();
        expect(!contents.is_error()
                && AK::StringView { contents.value().bytes() }
                    == "ladybird on r9\nsecond line\nthird\n"sv,
            "File read_until_eof after append");
        expect(!reopened.value()->seek(0, AK::SeekMode::SetPosition).is_error(),
            "File seek after append");
        auto buffered = Core::InputBufferedFile::create(move(reopened.value()));
        expect(!buffered.is_error(), "InputBufferedFile::create errored");
        u8 line_buffer[64] = {};
        auto line = buffered.value()->read_line({ line_buffer, sizeof(line_buffer) });
        expect(!line.is_error() && line.value() == "ladybird on r9"sv,
            "InputBufferedFile read_line");
        buffered.value()->close();
        print_line("akhello: LibCore File append/buffered ok");

        // Unsupported semantics fail honestly and touch nothing:
        // MustBeNew (with Truncate, the combination that used to
        // truncate an existing file before reporting EEXIST) is
        // ENOSYS and the sentinel contents survive; MustBeNew on
        // a missing name creates nothing; truncate on #e is
        // ENOSYS. No atomic create-exclusive primitive exists
        // yet, and a stat-then-create race is not a substitute.
        auto must_be_new = Core::File::open(path,
            Core::File::OpenMode::Write | Core::File::OpenMode::MustBeNew
                | Core::File::OpenMode::Truncate);
        expect(must_be_new.is_error() && must_be_new.error().code() == ENOSYS,
            "File MustBeNew|Truncate not ENOSYS");
        auto sentinel = Core::File::open(path, Core::File::OpenMode::Read);
        expect(!sentinel.is_error(), "File reopen after MustBeNew errored");
        auto sentinel_contents = sentinel.value()->read_until_eof();
        expect(!sentinel_contents.is_error()
                && AK::StringView { sentinel_contents.value().bytes() }
                    == "ladybird on r9\nsecond line\nthird\n"sv,
            "MustBeNew refusal damaged existing file");
        sentinel.value()->close();
        constexpr auto missing_path = "/env/akhello-libcore-missing"sv;
        (void)remove("/env/akhello-libcore-missing");
        auto must_be_new_missing = Core::File::open(missing_path,
            Core::File::OpenMode::ReadWrite | Core::File::OpenMode::MustBeNew);
        expect(must_be_new_missing.is_error()
                && must_be_new_missing.error().code() == ENOSYS,
            "File MustBeNew on missing not ENOSYS");
        auto still_missing = Core::File::open(missing_path,
            Core::File::OpenMode::Read);
        expect(still_missing.is_error()
                && still_missing.error().code() == ENOENT,
            "MustBeNew refusal created the file");
        auto truncating = Core::File::open(path, Core::File::OpenMode::ReadWrite);
        expect(!truncating.is_error(), "File reopen for truncate errored");
        auto truncate_result = truncating.value()->truncate(15);
        expect(truncate_result.is_error()
                && truncate_result.error().code() == ENOSYS,
            "File truncate on #e not ENOSYS");
        truncating.value()->close();
        expect(remove("/env/akhello-libcore") == 0, "remove LibCore file");
        print_line("akhello: LibCore MustBeNew + truncate honestly unsupported ok");

        // open_regular_file_or_directory walks components through
        // System::openat/fstatat (path-joining shim; Plan 9 has no
        // fd-relative open), and its final open carries
        // O_NONBLOCK, honoured for the regular boot tree.
        // /bin/akhello is this very binary.
        auto self = Core::File::open_regular_file_or_directory("/bin/akhello"sv);
        expect(!self.is_error(), "open_regular_file_or_directory errored");
        u8 magic[4] = {};
        auto magic_read = self.value()->read_some({ magic, sizeof(magic) });
        expect(!magic_read.is_error() && magic_read.value().size() == 4
                && magic[0] == 0x7f && magic[1] == 'E' && magic[2] == 'L'
                && magic[3] == 'F',
            "open_regular_file_or_directory ELF magic");
        auto missing = Core::File::open("/bin/akhello-no-such-file"sv,
            Core::File::OpenMode::Read);
        expect(missing.is_error() && missing.error().code() == ENOENT,
            "File open missing is ENOENT");
        print_line("akhello: LibCore open_regular_file_or_directory ok");
    }


    // LibCrypto hashes/HMAC (#186, gated by #198): upstream
    // delegates to OpenSSL EVP; r9 has no vetted crypto, so the
    // default build fails closed -- LibCrypto Hash/HMAC and the
    // hand-written crypto_shim are not compiled at all and no
    // EVP symbols exist in this binary. The known-answer vectors
    // below run only under the explicit
    // R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO experiment flag.
#ifndef R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
    print_line("akhello: LibCrypto hashes unavailable (fail closed, no vetted crypto)");
#else
    print_line("akhello: WARNING experimental hand-written crypto enabled (unaudited, vectors only)");
    {
        // Known-answer vectors: FIPS 180-4 / FIPS 202 examples
        // for "abc", RFC 4231 for HMAC-SHA-256.
        using Crypto::Hash::digest;
        using Crypto::Hash::HashKind;
        expect(digest_is_hex(digest(HashKind::SHA1, "abc"sv.bytes()),
                   "a9993e364706816aba3e25717850c26c9cd0d89d"),
            "LibCrypto SHA1(abc)");
        expect(digest_is_hex(digest(HashKind::SHA256, "abc"sv.bytes()),
                   "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            "LibCrypto SHA256(abc)");
        expect(digest_is_hex(digest(HashKind::SHA256, ""sv.bytes()),
                   "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            "LibCrypto SHA256(empty)");
        expect(digest_is_hex(digest(HashKind::SHA384, "abc"sv.bytes()),
                   "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"),
            "LibCrypto SHA384(abc)");
        expect(digest_is_hex(digest(HashKind::SHA512, "abc"sv.bytes()),
                   "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"),
            "LibCrypto SHA512(abc)");
        expect(Crypto::Hash::digest_size(HashKind::SHA256) == 32
                && Crypto::Hash::digest_size(HashKind::SHA512) == 64,
            "LibCrypto digest_size");
        auto name = Crypto::Hash::openssl_digest_name(HashKind::SHA3_256);
        expect(!name.is_error() && strcmp(name.value(), "SHA3-256") == 0,
            "LibCrypto openssl_digest_name");
        expect(Crypto::Hash::openssl_digest_name(HashKind::Unknown).is_error(),
            "LibCrypto openssl_digest_name(Unknown) errors");
        print_line("akhello: LibCrypto SHA-1/SHA-2 digests ok");

        expect(digest_is_hex(digest(HashKind::SHA3_256, "abc"sv.bytes()),
                   "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532"),
            "LibCrypto SHA3-256(abc)");
        expect(digest_is_hex(digest(HashKind::SHA3_384, "abc"sv.bytes()),
                   "ec01498288516fc926459f58e2c6ad8df9b473cb0fc08c2596da7cf0e49be4b298d88cea927ac7f539f1edf228376d25"),
            "LibCrypto SHA3-384(abc)");
        expect(digest_is_hex(digest(HashKind::SHA3_512, "abc"sv.bytes()),
                   "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0"),
            "LibCrypto SHA3-512(abc)");
        // Streaming Hasher across block boundaries: 200 bytes fed
        // in uneven pieces must match the one-shot digest.
        u8 pattern[200];
        for (size_t i = 0; i < sizeof(pattern); ++i)
            pattern[i] = static_cast<u8>(i * 31 + 7);
        Crypto::Hash::Hasher hasher { HashKind::SHA256 };
        hasher.update(AK::ReadonlyBytes { pattern, 1 });
        hasher.update(AK::ReadonlyBytes { pattern + 1, 63 });
        hasher.update(AK::ReadonlyBytes { pattern + 64, 64 });
        hasher.update(AK::ReadonlyBytes { pattern + 128, 72 });
        auto streamed = hasher.finish();
        auto oneshot = digest(HashKind::SHA256, AK::ReadonlyBytes { pattern, sizeof(pattern) });
        expect(streamed.bytes() == oneshot.bytes(), "LibCrypto streaming Hasher matches one-shot");
        print_line("akhello: LibCrypto SHA3 + streaming Hasher ok");

        // RFC 4231 HMAC-SHA-256 cases 1, 2 and 6 (case 6's key is
        // longer than the block size and is hashed first).
        u8 case1_key[20];
        for (auto& byte : case1_key)
            byte = 0x0b;
        auto case1 = Crypto::Authentication::hmac(
            HashKind::SHA256, AK::ReadonlyBytes { case1_key, sizeof(case1_key) }, "Hi There"sv.bytes());
        expect(!case1.is_error()
                && digest_is_hex(case1.value(),
                    "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"),
            "LibCrypto HMAC-SHA256 RFC4231 case 1");
        auto case2 = Crypto::Authentication::hmac(
            HashKind::SHA256, "Jefe"sv.bytes(), "what do ya want for nothing?"sv.bytes());
        expect(!case2.is_error()
                && digest_is_hex(case2.value(),
                    "5bdcc146bf60754e6a042426089575c75a003f0896d2739839dec58b964ec3843"),
            "LibCrypto HMAC-SHA256 RFC4231 case 2");
        u8 case6_key[131];
        for (auto& byte : case6_key)
            byte = 0xaa;
        auto case6 = Crypto::Authentication::hmac(HashKind::SHA256,
            AK::ReadonlyBytes { case6_key, sizeof(case6_key) },
            "Test Using Larger Than Block-Size Key - Hash Key First"sv.bytes());
        expect(!case6.is_error()
                && digest_is_hex(case6.value(),
                    "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"),
            "LibCrypto HMAC-SHA256 RFC4231 case 6");
        expect(Crypto::Authentication::hmac(HashKind::Unknown, "k"sv.bytes(), "m"sv.bytes()).is_error(),
            "LibCrypto HMAC Unknown kind errors");
        print_line("akhello: LibCrypto HMAC ok");
    }
#endif // R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO

    // LibHTTP core + /net client (#193, gated pending #204):
    // HTTP.cpp links FFI::http_is_token from libhttp_rust. Dot's
    // #204 proves the real pinned crate; until it merges and is
    // linkable here, the hand-written http_shim stand-in must
    // not ship by default (no handwritten standard FFI symbol),
    // so the closure is vendored but unavailable by default,
    // like LibCrypto hashes (#192). Under the explicit
    // R9_EXPERIMENTAL_HTTP_SHIM experiment the proof below runs:
    // Method/Status/HTTP byte-identical at the pin and the r9
    // /net-files client fetching the in-guest fixture.
#ifndef R9_EXPERIMENTAL_HTTP_SHIM
    print_line("akhello: LibHTTP unavailable (real libhttp_rust provider pending, #204)");
#else
    print_line("akhello: WARNING experimental http_shim enabled (hand-written http_is_token)");
    {
        expect(HTTP::is_method("GET"sv) && HTTP::is_method("PROPFIND"sv) && !HTTP::is_method(""sv)
                && !HTTP::is_method("GE T"sv),
            "LibHTTP is_method");
        expect(HTTP::is_cors_safelisted_method("POST"sv) && !HTTP::is_cors_safelisted_method("PUT"sv),
            "LibHTTP is_cors_safelisted_method");
        expect(HTTP::is_forbidden_method("trace"sv) && !HTTP::is_forbidden_method("GET"sv),
            "LibHTTP is_forbidden_method");
        expect(HTTP::normalize_method("get"sv) == "GET" && HTTP::normalize_method("PropFind"sv) == "PropFind",
            "LibHTTP normalize_method");
        expect(HTTP::is_token("Content-Type"sv) && !HTTP::is_token("Content Type"sv) && !HTTP::is_token(""sv),
            "LibHTTP is_token");
        expect(HTTP::is_valid_status_code(200) && !HTTP::is_valid_status_code(99)
                && HTTP::reason_phrase_for_code(404) == "Not Found"sv,
            "LibHTTP status codes");
        AK::GenericLexer lexer("\"a\\\"b\" rest"sv);
        expect(HTTP::collect_an_http_quoted_string(lexer, HTTP::HttpQuotedStringExtractValue::Yes) == "a\"b"sv,
            "LibHTTP collect_an_http_quoted_string");
        print_line("akhello: LibHTTP method/status/token ok");

        // Strict framing regressions (Dot/Codex, #196): malformed
        // or ambiguous framing refuses deterministically.
        {
            using namespace r9::http::detail;
            auto head = [](StringView method, StringView text) { return parse_head(method, text); };
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nContent-Length: 5"sv).value().framing == Framing::Length,
                "http framing content-length");
            expect(head("HEAD"sv, "HTTP/1.1 200 OK\r\nContent-Length: 5"sv).value().framing == Framing::None,
                "http framing HEAD has no body");
            expect(head("GET"sv, "HTTP/1.1 204 No Content\r\nContent-Length: 5"sv).value().framing == Framing::None,
                "http framing 204 has no body");
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 5"sv).is_error(),
                "http duplicate Content-Length accepted");
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nContent-Length: 5x"sv).is_error(),
                "http malformed Content-Length accepted");
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nTransfer-Encoding: notchunked"sv).is_error(),
                "http notchunked accepted");
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked"sv).is_error(),
                "http unsupported transfer coding accepted");
            expect(head("GET"sv, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 5"sv).is_error(),
                "http TE+CL ambiguity accepted");
            expect(head("GET"sv, "HTTP/1.1 100 Continue"sv).is_error(),
                "http 1xx accepted");
            expect(head("GET"sv, "HTTP/1.1 200 OK\nContent-Length: 5"sv).is_error(),
                "http bare LF head accepted");
            size_t consumed = 0;
            bool incomplete = false;
            auto decoded = decode_chunked("5\r\nhello\r\n0\r\nX-T: 1\r\n\r\n"sv, consumed, incomplete);
            expect(!decoded.is_error() && StringView(decoded.value()) == "hello"sv && consumed == 23,
                "http chunked strict decode");
            expect(decode_chunked("5\r\nhello\r\n0\r\n"sv, consumed, incomplete).is_error() && incomplete,
                "http chunked missing trailer terminator accepted");
            expect(decode_chunked("5\nhello\n0\n\n"sv, consumed, incomplete).is_error() && !incomplete,
                "http chunked LF-only accepted");
            expect(is_ipv4_literal("127.0.0.1"sv) && !is_ipv4_literal("999.0.0.1"sv)
                    && !is_ipv4_literal("010.0.0.1"sv),
                "http ipv4 literal bounds");
            expect(parse_dns_record("alias.example ip 10.0.0.1"sv).value() == "10.0.0.1",
                "http dns record parse");
            expect(parse_dns_record("x ip 999.0.0.1"sv).is_error()
                    && parse_dns_record("junk 10.0.0.1"sv).is_error(),
                "http dns bad record accepted");
            print_line("akhello: LibHTTP strict framing regressions ok");
        }

        auto page = r9::http::fetch("get"sv, "fixture.r9.test"sv, 80, "/"sv);
        expect(!page.is_error(), "LibHTTP fetch fixture /");
        expect(page.value().status_code == 200 && page.value().reason_phrase == "OK",
            "LibHTTP fetch status");
        expect(page.value().header("content-type"sv) == "text/html"sv, "LibHTTP fetch header");
        expect(StringView(page.value().body).contains("<title>Fixture</title>"sv)
                && StringView(page.value().body).contains("Fetched through /net."sv),
            "LibHTTP fetch body");
        print_line("akhello: LibHTTP fetch over /net/dns + /net/tcp ok");

        auto chunked = r9::http::fetch("GET"sv, "fixture.r9.test"sv, 80, "/chunked"sv);
        expect(!chunked.is_error() && chunked.value().status_code == 200, "LibHTTP fetch chunked status");
        expect(StringView(chunked.value().body).contains("Decoded from chunks."sv)
                && !StringView(chunked.value().body).contains("X-Fixture"sv),
            "LibHTTP chunked body decoded, trailer dropped");
        auto missing = r9::http::fetch("GET"sv, "fixture.r9.test"sv, 80, "/nope"sv);
        expect(!missing.is_error() && missing.value().status_code == 404
                && missing.value().reason_phrase == "Not Found",
            "LibHTTP fetch 404");
        expect(r9::http::fetch("GET"sv, "fixture.r9.test"sv, 80, "/a b"sv).is_error(),
            "LibHTTP fetch refuses bad path");
        print_line("akhello: LibHTTP chunked + 404 ok");
    }
#endif // R9_EXPERIMENTAL_HTTP_SHIM

    print_line("hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant+string ok");
}
