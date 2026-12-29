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
#include <LibGC/Cell.h>
#include <LibGC/Member.h>
#include <LibGC/NanBoxedValue.h>
#include <LibGC/Ptr.h>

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

// Pinned upstream LibGC cell/pointer closure (#209): a derived
// GC::Cell with a GC::Member edge, exercised through upstream
// Ptr/Ref/Member/compress/identity_hash/NanBoxedValue. This is a
// stack probe object, NOT a heap cell: no LibGC heap, region or
// collector exists on r9 yet (libgc_shim/, upstream/GAPS.md).
class ProbeCell final : public GC::Cell {
public:
    ProbeCell(int value, ProbeCell* child_cell = nullptr)
        : child(child_cell)
        , m_value(value)
    {
    }

    virtual AK::StringView class_name() const override { return "ProbeCell"sv; }

    int value() const { return m_value; }
    GC::Member<ProbeCell> child;

private:
    int m_value;
};

struct ProbeValue : GC::NanBoxedValue {
    static ProbeValue cell(GC::Cell* cell)
    {
        ProbeValue value;
        value.m_value.encoded = GC::SHIFTED_IS_CELL_PATTERN
            | GC::NanBoxedValue::encode_pointer_bits(cell);
        return value;
    }

    static ProbeValue nan()
    {
        ProbeValue value;
        value.m_value.encoded = GC::CANON_NAN_BITS;
        return value;
    }
};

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

    // Pinned upstream LibGC (#209): Cell/Ptr/Ref/Member,
    // compressed pointers, identity hash and NanBoxedValue cell
    // tagging, all upstream header code. Pre-region state is
    // asserted, not assumed: base 0 and a null card table mean
    // no heap region has been reserved and Member assignment
    // (write barrier) must not be used yet — construction only.
    // With base 0 the upstream arithmetic is exact at r9's low
    // user addresses; when Dot's #210 reserves the real 32 GiB
    // region these base/card-table expectations must change.
    {
        expect(GC::heap_region_base() == 0 && js_heap_region_base == 0,
            "LibGC heap region base not pre-region 0");
        expect(gc_card_table == nullptr, "LibGC card table not null pre-region");
        expect(GC::HEAP_REGION_SIZE == 32ull * 1024 * 1024 * 1024,
            "LibGC heap region size");
        expect(GC::compress(nullptr) == 0 && GC::decompress(0) == 0,
            "LibGC compressed null round-trip");

        ProbeCell child { 2 };
        ProbeCell parent { 40, &child };
        expect(parent.class_name() == "ProbeCell"sv, "LibGC Cell class_name");
        expect(parent.cell_kind() == GC::CellKind::Other, "LibGC Cell kind");
        expect(parent.state() == GC::Cell::State::Live, "LibGC Cell state");

        GC::Ptr<ProbeCell> null_ptr;
        expect(!null_ptr && null_ptr == nullptr, "LibGC Ptr null");
        GC::Ptr<ProbeCell> parent_ptr { parent };
        GC::Ref<ProbeCell> child_ref { child };
        expect(parent_ptr && parent_ptr->value() == 40, "LibGC Ptr deref");
        expect(child_ref->value() == 2, "LibGC Ref deref");
        GC::Ptr<GC::Cell> parent_as_cell { parent_ptr };
        expect(parent_as_cell.ptr() == static_cast<GC::Cell*>(&parent),
            "LibGC Ptr derived-to-Cell conversion");
        expect(parent_ptr != child_ref, "LibGC Ptr inequality");

        // Member construction compresses; ptr() decompresses.
        // No assignment: that is the write barrier, which needs
        // the real card table (#210).
        GC::Member<ProbeCell> member { child };
        GC::Member<ProbeCell> empty_member;
        GC::NonnullMember<ProbeCell> nonnull_member { child_ref };
        expect(!empty_member && empty_member == nullptr, "LibGC Member null");
        expect(member && member.ptr() == &child && member->value() == 2,
            "LibGC Member compressed round-trip");
        expect(member == child_ref && nonnull_member == member,
            "LibGC Member equality");
        expect(member.compressed() == GC::compress(&child),
            "LibGC Member compressed bits");
        expect(GC::decompress(member.compressed())
                == reinterpret_cast<FlatPtr>(&child),
            "LibGC decompress round-trip");
        expect(parent.child.ptr() == &child && parent.child->value() == 2,
            "LibGC Member edge in cell");

        // Identity hash: fast path sets the hashed bit and
        // returns the compressed address, stably.
        u32 hash = GC::identity_hash(&child);
        expect(hash == member.compressed(), "LibGC identity_hash value");
        expect(GC::identity_hash(&child) == hash, "LibGC identity_hash stable");

        // NanBoxedValue: cell tagging + pointer encode/extract
        // through upstream constants and helpers.
        auto boxed = ProbeValue::cell(&child);
        expect(boxed.is_cell() && !boxed.is_nan(), "LibGC NanBoxedValue is_cell");
        expect(&boxed.as_cell() == static_cast<GC::Cell*>(&child),
            "LibGC NanBoxedValue as_cell round-trip");
        expect(boxed.extract_pointer<ProbeCell>() == &child,
            "LibGC NanBoxedValue extract_pointer");
        auto nan = ProbeValue::nan();
        expect(nan.is_nan() && !nan.is_cell(), "LibGC NanBoxedValue NaN");
    }
    print_line("akhello: LibGC Cell/Ptr/Member/NanBoxedValue ok (pre-region, no heap/collector yet)");

    print_line("hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant+string ok");
}
