// Actual C++23 link test, using only the r9 C ABI headers and static library.
// No C++ startup or allocator from the separate #127 experiment.
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

namespace {
[[noreturn]] void fail(const char* detail) {
    fputs("cabi: ", stderr);
    fputs(detail, stderr);
    fputc('\n', stderr);
    abort();
}

void check(bool ok, const char* detail) {
    if (!ok)
        fail(detail);
}

bool valid(timespec t) {
    return t.tv_sec >= 0 && t.tv_nsec >= 0 && t.tv_nsec < 1000000000;
}

bool not_before(timespec a, timespec b) {
    return a.tv_sec > b.tv_sec || (a.tv_sec == b.tv_sec && a.tv_nsec >= b.tv_nsec);
}
}

// r9-libc's _start invokes the C ABI main then expects an explicit exit.
extern "C" void main(int argc, const char* const* argv) {
    check(argc > 0 && argv && argv[0], "missing native argv");
    const char source[] = "abcabc";
    char buffer[12];
    check(memset(buffer, 0xA5, sizeof buffer) == buffer, "memset result");
    check(memcpy(buffer, source, sizeof source) == buffer, "memcpy result");
    check(memcmp(buffer, source, sizeof source) == 0, "memcmp");
    check(strlen(buffer) == 6 && strnlen(buffer, 3) == 3 && strnlen(buffer, 0) == 0,
          "length bounds");
    check(strcmp(buffer, "abcabc") == 0 && strcmp("\xff", "z") > 0, "strcmp unsigned");
    check(strncmp(buffer, "abcxyz", 3) == 0 && strncmp(buffer, "abcxyz", 4) < 0,
          "strncmp");
    check(memchr(buffer, 'b', 6) == buffer + 1 && memchr(buffer, 'b', 1) == nullptr,
          "memchr bound");
    check(strchr(buffer, 'b') == buffer + 1 && strrchr(buffer, 'b') == buffer + 4 &&
          strrchr(buffer, 0) == buffer + 6 && strchr(buffer, 'z') == nullptr,
          "string search");
    check(memmove(buffer + 1, buffer, 6) == buffer + 1 && memcmp(buffer, "aabcabc", 7) == 0,
          "memmove overlap");
    check(memmove(buffer, buffer + 1, 6) == buffer && memcmp(buffer, "abcabc", 6) == 0,
          "memmove reverse overlap");
    check(sqrt(81.0) == 9.0 && isnan(sqrt(-1.0)), "sqrt");
    double integral = 0.0;
    check(modf(-3.25, &integral) == -0.25 && integral == -3.0, "modf");
    check(signbit(modf(-INFINITY, &integral)) && isinf(integral) && signbit(integral),
          "modf infinity");
    check(signbit(modf(-0.0, &integral)) && signbit(integral), "modf signed zero");
    check(isnan(modf(NAN, &integral)) && isnan(integral), "modf NaN");
    check(sysconf(_SC_PAGESIZE) == 4096 && sysconf(-1) == -1 && errno == EINVAL,
          "native page size");
    timespec first{}, second{};
    check(clock_gettime(CLOCK_MONOTONIC, &first) == 0 && valid(first), "monotonic clock");
    check(clock_gettime(CLOCK_MONOTONIC, &second) == 0 && valid(second) &&
          not_before(second, first), "monotonic clock order");
    errno = 0;
    const auto saved = second;
    check(clock_gettime(CLOCK_REALTIME, &second) == -1 && errno == ENOSYS &&
          second.tv_sec == saved.tv_sec && second.tv_nsec == saved.tv_nsec,
          "UTC not implemented");
    check(clock_gettime(-1, &second) == -1 && errno == EINVAL &&
          clock_gettime(CLOCK_MONOTONIC, nullptr) == -1 && errno == EINVAL,
          "invalid clock arguments");
    check(fileno(stdout) == 1 && fileno(stderr) == 2 && fflush(nullptr) == 0,
          "stdio descriptors");
    check(fwrite(buffer, 1, 0, stdout) == 0 && !ferror(stdout), "zero fwrite");
    check(fwrite(buffer, 1, 1, stdin) == 0 && ferror(stdin) && errno == EBADF,
          "write invalid stream");
    clearerr(stdin);
    check(!ferror(stdin), "clearerr");
    check(fwrite(buffer, static_cast<size_t>(-1), 2, stdout) == 0 &&
          ferror(stdout) && errno == EOVERFLOW, "fwrite overflow");
    clearerr(stdout);
    check(strcmp(strerror(errno), "Value too large") == 0, "strerror");
    check(fputs("", stdin) == EOF && errno == EBADF && ferror(stdin),
          "fputs invalid stream");
    clearerr(stdin);
    check(puts("cabi: puts works") >= 0, "puts");
    check(fputs("cabi: stderr works\n", stderr) >= 0 && !ferror(stderr), "stderr");
    const char message[] = "C++ string, stdio, math and native monotonic clock ok";
    check(fputs("cabi: ", stdout) >= 0 &&
          fwrite(message, 1, sizeof message - 1, stdout) == sizeof message - 1,
          "fputs and fwrite success");
    check(putchar('\n') == '\n' && fflush(stdout) == 0 && !ferror(stdout), "flush");
    _Exit(EXIT_SUCCESS);
}
