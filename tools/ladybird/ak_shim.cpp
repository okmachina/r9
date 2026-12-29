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

// strings.h subset (#170): ASCII-only case folding, real semantics
// for the vendored simdutf TU which includes <strings.h>.
namespace {
char ascii_lower(char c) { return (c >= 'A' && c <= 'Z') ? static_cast<char>(c - 'A' + 'a') : c; }
}
extern "C" int strncasecmp(char const* a, char const* b, size_t n)
{
    for (size_t i = 0; i < n; ++i) {
        char ca = ascii_lower(a[i]);
        char cb = ascii_lower(b[i]);
        if (ca != cb)
            return static_cast<unsigned char>(ca) - static_cast<unsigned char>(cb);
        if (ca == '\0')
            return 0;
    }
    return 0;
}
extern "C" int strcasecmp(char const* a, char const* b)
{
    return strncasecmp(a, b, static_cast<size_t>(-1));
}

// printf subset (#170): %s %c %d %i %u %x %X %o %p %% with optional
// '-'/'0'/'+'/' ' flags, decimal or '*' width, precision for %s,
// and l/ll/z/t length modifiers on integer conversions. Anything
// else FAILS CLOSED: -1 with errno=EINVAL, stopping at the bad
// conversion. Emitting it literally and continuing would leave
// the va_list desynchronized (e.g. "%n %s" reading the int* as
// the later char*), and float conversions are NOT supported yet
// (AK::Format/zmij is the honest path for those).
namespace {
struct Out {
    char* buf;
    size_t cap;
    size_t len;
    FILE* file;
    bool failed = false;
    void put(char c)
    {
        if (failed)
            return;
        if (file) {
            // A failed stream must not claim success: track
            // fputc EOF and report -1 from vformat_into.
            if (fputc(c, file) == EOF) {
                failed = true;
                return;
            }
        } else if (buf && len + 1 < cap)
            buf[len] = c;
        ++len;
    }
    void pad(char c, int n) { while (n-- > 0 && !failed) put(c); }
};
int emit_uint(Out& out, unsigned long long value, unsigned base, bool upper,
    bool negative, bool plus, int width, bool zero_pad, bool left, bool space = false)
{
    char digits[24];
    int n = 0;
    if (value == 0)
        digits[n++] = '0';
    while (value) {
        unsigned d = value % base;
        digits[n++] = static_cast<char>(d < 10 ? '0' + d : (upper ? 'A' : 'a') + d - 10);
        value /= base;
    }
    int sign = (negative || plus || space) ? 1 : 0;
    int total = n + sign;
    if (!left && !zero_pad)
        out.pad(' ', width - total);
    if (negative)
        out.put('-');
    else if (plus)
        out.put('+');
    else if (space)
        out.put(' ');
    if (!left && zero_pad)
        out.pad('0', width - total);
    for (int i = n - 1; i >= 0; --i)
        out.put(digits[i]);
    if (left)
        out.pad(' ', width - total);
    return total > width ? total : width;
}
int vformat_into(Out& out, char const* fmt, va_list ap)
{
    for (char const* p = fmt; *p; ++p) {
        if (*p != '%') {
            out.put(*p);
            continue;
        }
        ++p;
        if (*p == '%') {
            out.put('%');
            continue;
        }
        bool left = false, zero_pad = false, plus = false, space = false;
        for (;; ++p) {
            if (*p == '-')
                left = true;
            else if (*p == '0')
                zero_pad = true;
            else if (*p == '+')
                plus = true;
            else if (*p == ' ')
                space = true;
            else
                break;
        }
        int width = 0;
        if (*p == '*') {
            width = va_arg(ap, int);
            ++p;
            if (width < 0) {
                left = true;
                if (width == -2147483647 - 1) {
                    errno = EINVAL;
                    return -1;
                }
                width = -width;
            }
            if (width > 1000000) {
                errno = EINVAL;
                return -1;
            }
        } else {
            while (*p >= '0' && *p <= '9') {
                width = width * 10 + (*p++ - '0');
                if (width > 1000000) {
                    errno = EINVAL;
                    return -1;
                }
            }
        }
        int precision = -1;
        if (*p == '.') {
            ++p;
            precision = 0;
            if (*p == '*') {
                precision = va_arg(ap, int);
                ++p;
                if (precision > 1000000) {
                    errno = EINVAL;
                    return -1;
                }
            } else {
                while (*p >= '0' && *p <= '9') {
                    precision = precision * 10 + (*p++ - '0');
                    if (precision > 1000000) {
                        errno = EINVAL;
                        return -1;
                    }
                }
            }
        }
        // Exact length modifier: "", l, ll, z or t (integers
        // only). h/hh/j/q/L and friends are unsupported: consuming
        // the wrong vararg type would desynchronize the va_list.
        int length = 0; // 1=l/z/t, 2=ll
        bool bad_length = false;
        if (*p == 'l') {
            length = 1;
            ++p;
            if (*p == 'l') {
                length = 2;
                ++p;
            }
        } else if (*p == 'z' || *p == 't') {
            length = 1;
            ++p;
        }
        if (*p == 'l' || *p == 'z' || *p == 'h' || *p == 't' || *p == 'j' || *p == 'q' || *p == 'L')
            bad_length = true;
        char conv = *p;
        bool integer = conv == 'd' || conv == 'i' || conv == 'u' || conv == 'x' || conv == 'X' || conv == 'o';
        bool supported = integer || conv == 's' || conv == 'c' || conv == 'p';
        // Fail closed before consuming the value argument:
        // unsupported conversion/length, precision anywhere but
        // %s, sign flags on unsigned/string/char/pointer, and
        // zero-padding on string/char/pointer would all either
        // desynchronize the va_list or silently misformat.
        if (!supported || bad_length
            || (length != 0 && !integer)
            || (precision >= 0 && conv != 's')
            || ((plus || space) && conv != 'd' && conv != 'i')
            || (zero_pad && !integer)) {
            errno = EINVAL;
            return -1;
        }
        if (conv == 's') {
            char const* s = va_arg(ap, char const*);
            if (!s)
                s = "(null)";
            int n = 0;
            while ((precision < 0 || n < precision) && s[n])
                ++n;
            if (!left)
                out.pad(' ', width - n);
            for (int i = 0; i < n; ++i)
                out.put(s[i]);
            if (left)
                out.pad(' ', width - n);
        } else if (conv == 'c') {
            char c = static_cast<char>(va_arg(ap, int));
            if (!left)
                out.pad(' ', width - 1);
            out.put(c);
            if (left)
                out.pad(' ', width - 1);
        } else if (conv == 'd' || conv == 'i') {
            long long v = length >= 2 ? va_arg(ap, long long)
                : length == 1 ? va_arg(ap, long)
                              : va_arg(ap, int);
            bool neg = v < 0;
            emit_uint(out, neg ? static_cast<unsigned long long>(-(v + 1)) + 1
                               : static_cast<unsigned long long>(v),
                10, false, neg, plus, width, zero_pad && !left, left, space);
        } else if (conv == 'u' || conv == 'x' || conv == 'X' || conv == 'o') {
            unsigned long long v = length >= 2 ? va_arg(ap, unsigned long long)
                : length == 1 ? va_arg(ap, unsigned long)
                              : va_arg(ap, unsigned int);
            emit_uint(out, v, conv == 'u' ? 10 : conv == 'o' ? 8 : 16,
                conv == 'X', false, plus, width, zero_pad && !left, left);
        } else if (conv == 'p') {
            void* ptr = va_arg(ap, void*);
            out.put('0');
            out.put('x');
            emit_uint(out, reinterpret_cast<unsigned long long>(ptr), 16, false,
                false, false, 0, false, false);
        } else {
            errno = EINVAL;
            return -1;
        }
    }
    if (out.failed) {
        if (errno == 0)
            errno = EIO;
        return -1;
    }
    return static_cast<int>(out.len);
}
} // namespace
extern "C" int vsnprintf(char* buf, size_t cap, char const* fmt, va_list ap)
{
    Out out { buf, cap, 0, nullptr };
    int n = vformat_into(out, fmt, ap);
    if (buf && cap)
        buf[out.len < cap ? out.len : cap - 1] = '\0';
    return n;
}
extern "C" int snprintf(char* buf, size_t cap, char const* fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(buf, cap, fmt, ap);
    va_end(ap);
    return n;
}
extern "C" int vfprintf(FILE* file, char const* fmt, va_list ap)
{
    Out out { nullptr, 0, 0, file };
    return vformat_into(out, fmt, ap);
}
extern "C" int fprintf(FILE* file, char const* fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(file, fmt, ap);
    va_end(ap);
    return n;
}
extern "C" int printf(char const* fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(stdout, fmt, ap);
    va_end(ap);
    return n;
}
#include <sys/time.h>
extern "C" int gettimeofday(struct timeval* tv, void*)
{
    if (!tv) {
        errno = EINVAL;
        return -1;
    }
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0)
        return -1;
    tv->tv_sec = ts.tv_sec;
    tv->tv_usec = ts.tv_nsec / 1000;
    return 0;
}
extern "C" void __r9_assert_fail(char const* expr, char const* file, int line)
{
    fprintf(stderr, "assert failed: %s (%s:%d)\n", expr, file, line);
    abort();
}
// gmtime_r (#170): proleptic Gregorian civil-date conversion
// (Howard Hinnant's algorithm), UTC only.
extern "C" struct tm* gmtime_r(time_t const* timep, struct tm* result)
{
    if (!timep || !result) {
        errno = EINVAL;
        return nullptr;
    }
    long long t = *timep;
    long long days = t / 86400;
    long long secs = t % 86400;
    if (secs < 0) {
        secs += 86400;
        --days;
    }
    result->tm_hour = static_cast<int>(secs / 3600);
    result->tm_min = static_cast<int>((secs % 3600) / 60);
    result->tm_sec = static_cast<int>(secs % 60);
    long long wday = (days + 4) % 7; // 1970-01-01 was Thursday
    if (wday < 0)
        wday += 7;
    result->tm_wday = static_cast<int>(wday);
    long long z = days + 719468;
    long long era = (z >= 0 ? z : z - 146096) / 146097;
    unsigned doe = static_cast<unsigned>(z - era * 146097);
    unsigned yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    long long y = static_cast<long long>(yoe) + era * 400;
    unsigned doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    unsigned mp = (5 * doy + 2) / 153;
    unsigned d = doy - (153 * mp + 2) / 5 + 1;
    unsigned m = mp < 10 ? mp + 3 : mp - 9;
    y += (m <= 2);
    result->tm_year = static_cast<int>(y - 1900);
    result->tm_mon = static_cast<int>(m - 1);
    result->tm_mday = static_cast<int>(d);
    static int const cum[] = { 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334 };
    bool leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    result->tm_yday = cum[m - 1] + static_cast<int>(d) - 1 + (leap && m > 2 ? 1 : 0);
    result->tm_isdst = 0;
    return result;
}
#include <pthread.h>
extern "C" pthread_t pthread_self(void) { return 1; }
extern "C" int pthread_getname_np(pthread_t, char*, size_t) { return ENOSYS; }
#include <unistd.h>
extern "C" int getpid(void)
{
    // Native Plan 9 pid device (#c/pid, port/src/devcons.rs): the
    // current pid as a fixed-width, space-padded decimal. Parse it
    // checked: skip padding, require digits, reject overflow.
    // (/proc/self/status is not a pid source on r9: devproc status
    // starts with the program name and there is no self alias.)
    FILE* f = fopen("#c/pid", "r");
    if (!f)
        return -1;
    char buf[32];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    size_t i = 0;
    while (i < n && (buf[i] == ' ' || buf[i] == '\t'))
        ++i;
    long pid = 0;
    bool any = false;
    for (; i < n && buf[i] >= '0' && buf[i] <= '9'; ++i) {
        if (pid > (2147483647L - (buf[i] - '0')) / 10)
            return -1;
        pid = pid * 10 + (buf[i] - '0');
        any = true;
    }
    return any && pid > 0 ? static_cast<int>(pid) : -1;
}
extern "C" ssize_t write(int fd, void const* buf, size_t count)
{
    FILE* f = fd == STDOUT_FILENO ? stdout : fd == STDERR_FILENO ? stderr : nullptr;
    if (!f) {
        errno = EBADF;
        return -1;
    }
    size_t written = fwrite(buf, 1, count, f);
    if (written < count && ferror(f))
        return -1;
    return static_cast<ssize_t>(written);
}
extern "C" struct tm* localtime_r(time_t const* timep, struct tm* result)
{
    return gmtime_r(timep, result);
}
static char r9_tzname_utc[] = "UTC";
extern "C" char* tzname[2] = { r9_tzname_utc, r9_tzname_utc };
extern "C" time_t timegm(struct tm* tm)
{
    if (!tm) {
        errno = EINVAL;
        return -1;
    }
    // Normalize like mktime/timegm must: tm_mon and tm_mday (and
    // the time fields) may be out of range — AK::UnixDateTime::parse
    // relies on this for %j ordinal dates, setting January's
    // tm_mday to the ordinal day (up to 366) and expecting the
    // month/day fields back normalized. Compute the timestamp
    // with floor-division arithmetic, then write the normalized
    // broken-down time back through gmtime_r.
    long long year = static_cast<long long>(tm->tm_year) + 1900;
    long long mon = tm->tm_mon;
    long long year_carry = mon >= 0 ? mon / 12 : -((-mon + 11) / 12);
    year += year_carry;
    mon -= year_carry * 12; // 0..11
    if (year < -100000 || year > 100000) {
        errno = EOVERFLOW;
        return -1;
    }
    long long m = mon + 1; // 1..12
    long long y = year - (m <= 2);
    long long era = (y >= 0 ? y : y - 399) / 400;
    unsigned yoe = static_cast<unsigned>(y - era * 400);
    unsigned mp = static_cast<unsigned>(m > 2 ? m - 3 : m + 9);
    unsigned doy = (153 * mp + 2) / 5; // first of the month
    unsigned doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    long long days = era * 146097 + static_cast<long long>(doe) - 719468
        + (static_cast<long long>(tm->tm_mday) - 1);
    long long secs = days * 86400 + static_cast<long long>(tm->tm_hour) * 3600
        + static_cast<long long>(tm->tm_min) * 60 + tm->tm_sec;
    time_t result = static_cast<time_t>(secs);
    gmtime_r(&result, tm);
    return result;
}
// Local time is UTC on r9 (no timezone database yet), so mktime is
// timegm, including the field normalization above.
extern "C" time_t mktime(struct tm* tm) { return timegm(tm); }
#include <ctype.h>
extern "C" {
int isalpha(int c) { return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'); }
int isdigit(int c) { return c >= '0' && c <= '9'; }
int isalnum(int c) { return isalpha(c) || isdigit(c); }
int isspace(int c) { return c == ' ' || c == '\t' || c == '\n' || c == '\v' || c == '\f' || c == '\r'; }
int isupper(int c) { return c >= 'A' && c <= 'Z'; }
int islower(int c) { return c >= 'a' && c <= 'z'; }
int isxdigit(int c) { return isdigit(c) || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'); }
int isprint(int c) { return c >= 0x20 && c < 0x7f; }
int ispunct(int c) { return isprint(c) && !isalnum(c) && c != ' '; }
int iscntrl(int c) { return (c >= 0 && c < 0x20) || c == 0x7f; }
int tolower(int c) { return isupper(c) ? c - 'A' + 'a' : c; }
int toupper(int c) { return islower(c) ? c - 'a' + 'A' : c; }
}
