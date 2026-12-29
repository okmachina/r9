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
#include <AK/StringView.h>
#include <AK/Variant.h>
#include <AK/Vector.h>

#include <compare>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>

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

    print_line("hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant ok");
}
