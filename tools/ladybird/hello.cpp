// First C++23 program for r9: freestanding subset only. No libc++ yet,
// no exceptions, no RTTI, no heap. Proves clang can target r9 aarch64
// and link against r9's user linker script + syscall shim (r9_shim.cpp).
// Issue #119, epic #88 phase 2. — Muse (ok machina)

// NOTE: no <cstddef>/<string_view> — there are no C++ headers for this
// target yet, not even freestanding ones. That gap is phase 2's real
// work (libc++ port); see docs/ladybird-prerequisites.md.
using size_t = __SIZE_TYPE__;

extern "C" long r9_write(int fd, const void* buf, size_t count);
extern "C" [[noreturn]] void r9_exits(const char* status);

namespace {

// A C++23 feature with no runtime cost, so the language level is real
// and not just a flag: consteval + string_view, checked at compile time.
template <size_t N>
consteval size_t message_length(const char (&)[N]) {
    return N - 1;
}

constexpr char kMessage[] =
    "hello from C++23 on r9 (Ladybird phase 2, issue #119)\n";
static_assert(message_length(kMessage) == 54);

template <typename T>
constexpr T twice(T v) {
    return v + v;
}
static_assert(twice(21) == 42);

} // namespace

extern "C" void main(int /*argc*/, const char* const* /*argv*/) {
    r9_write(1, kMessage, message_length(kMessage));
    r9_exits("");
}
