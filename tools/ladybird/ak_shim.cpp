// r9 platform hooks for vendored upstream Ladybird AK (#166).
// This file is hand-written for r9 and is NOT upstream Ladybird code:
// it implements the extern "C" hook surface AK/Assertions.h declares
// (upstream implements these in AK/Assertions.cpp, which needs
// AK/Format, AK/Demangle and a generated AK/Backtrace.h — see
// upstream/GAPS.md) plus posix_memalign, which upstream AK/kmalloc.cpp
// calls on non-Windows. Everything else AK needs comes from the
// native C ABI archive (malloc family over the one shared heap).
#include <errno.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>

extern "C" int posix_memalign(void** memptr, size_t alignment, size_t size)
{
    // POSIX: alignment must be a power of two and a multiple of
    // sizeof(void*); on failure *memptr is left untouched and errno
    // is not set — the error number is the return value.
    if (alignment < sizeof(void*) || alignment % sizeof(void*) != 0
        || (alignment & (alignment - 1)) != 0)
        return EINVAL;
    // r9 aligned_alloc requires size to be a multiple of alignment
    // (ISO C); round up, checking overflow before adding.
    if (size > static_cast<size_t>(-1) - (alignment - 1))
        return ENOMEM;
    size_t rounded = size == 0 ? alignment : ((size + alignment - 1) / alignment) * alignment;
    int saved_errno = errno;
    void* pointer = aligned_alloc(alignment, rounded);
    errno = saved_errno;
    if (!pointer)
        return ENOMEM;
    *memptr = pointer;
    return 0;
}

namespace {
[[noreturn]] void ak_fail(char const* kind, char const* message)
{
    fputs(kind, stderr);
    fputs(": ", stderr);
    fputs(message ? message : "(null)", stderr);
    fputc('\n', stderr);
    abort();
}
} // namespace

extern "C" __attribute__((noreturn, noinline)) void ak_verification_failed(char const* message)
{
    ak_fail("AK VERIFY failed", message);
}

extern "C" __attribute__((noreturn, noinline)) void ak_assertion_failed(char const* message)
{
    ak_fail("AK ASSERT failed", message);
}

extern "C" __attribute__((noreturn, noinline)) void ak_unexpected_error(char const*, char const* message)
{
    ak_fail("AK unexpected error", message);
}

extern "C" __attribute__((noreturn, noinline)) void ak_trap(void)
{
    ak_fail("AK trap", "ak_trap() called");
}

extern "C" __attribute__((noinline)) void dump_backtrace(unsigned, unsigned)
{
    // Honest limit: r9 has no unwinder for user programs yet, so
    // there is no backtrace to dump. Say so instead of printing a
    // fabricated one (upstream AK/StackUnwinder.cpp is the gap).
    fputs("dump_backtrace: no user unwinder on r9 yet\n", stderr);
}

extern "C" bool ak_colorize_output(void)
{
    // Serial console: no colour.
    return false;
}
