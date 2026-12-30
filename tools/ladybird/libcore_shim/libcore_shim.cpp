// SPDX-License-Identifier: MIT
// r9 shim (#179): the Core::System subset pinned upstream
// LibCore/File.cpp + FilePosix.cpp + Handle.cpp link against,
// implemented over r9-cabi's Plan 9 fd surface (user/cabi/src/fd.rs).
// Upstream implements these in LibCore/System.cpp as thin POSIX
// wrappers; that TU also wraps sockets, spawn, mmap, poll and
// signals, none of which r9 has in POSIX shape (networking is /net
// files, DNS is ndb/dns, readiness is waitread — epic #88), so it
// is not vendored. The rest of System.h's declarations are not
// linkable yet; see provenance/GAPS.md. Nothing here is upstream code.
#include <AK/ByteString.h>
#include <AK/Random.h>
#include <AK/StringView.h>
#include <LibCore/System.h>

#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

namespace {

// openat/fstatat have no Plan 9 syscall (no fd-relative open, and
// r9 channels are nameless, so no fd2path). The shim remembers the
// path each System::open/openat returned, single-threaded like the
// rest of the C ABI, and joins relative paths onto it. Fds adopted
// from outside (adopt_fd, standard streams) have no remembered
// path; openat on one fails ENOSYS rather than guessing.
struct KnownPath {
    int fd { -1 };
    AK::ByteString path;
};
KnownPath known_paths[64];

void remember_path(int fd, AK::StringView path)
{
    for (auto& slot : known_paths) {
        if (slot.fd == fd || slot.fd < 0) {
            slot.fd = fd;
            slot.path = AK::ByteString { path };
            return;
        }
    }
    // Table full: the fd still works, openat on it will not.
}

void forget_path(int fd)
{
    for (auto& slot : known_paths) {
        if (slot.fd == fd)
            slot.fd = -1;
    }
}

AK::ByteString join_path(int dir_fd, AK::StringView path)
{
    if (path.starts_with('/'))
        return AK::ByteString { path };
    for (auto const& slot : known_paths) {
        if (slot.fd == dir_fd) {
            if (slot.path == "/")
                return AK::ByteString::formatted("/{}", path);
            return AK::ByteString::formatted("{}/{}", slot.path, path);
        }
    }
    return {};
}

} // namespace

namespace Core::System {

ErrorOr<int> open(StringView path, int options, mode_t mode)
{
    ByteString path_string = path;
    int fd = ::open(path_string.characters(), options, mode);
    if (fd < 0)
        return Error::from_syscall("open"sv, errno);
    remember_path(fd, path);
    return fd;
}

ErrorOr<int> openat(int dir_fd, StringView path, int options, mode_t mode)
{
    auto joined = join_path(dir_fd, path);
    if (joined.is_empty())
        return Error::from_syscall("openat"sv, ENOSYS);
    return open(joined, options, mode);
}

ErrorOr<void> close(int fd)
{
    forget_path(fd);
    if (::close(fd) < 0)
        return Error::from_syscall("close"sv, errno);
    return {};
}

ErrorOr<size_t> read(int fd, Bytes buffer)
{
    auto nread = ::read(fd, buffer.data(), buffer.size());
    if (nread < 0)
        return Error::from_syscall("read"sv, errno);
    return static_cast<size_t>(nread);
}

ErrorOr<size_t> write(int fd, ReadonlyBytes buffer)
{
    auto nwritten = ::write(fd, buffer.data(), buffer.size());
    if (nwritten < 0)
        return Error::from_syscall("write"sv, errno);
    return static_cast<size_t>(nwritten);
}

ErrorOr<off_t> lseek(int fd, off_t offset, int whence)
{
    auto result = ::lseek(fd, offset, whence);
    if (result < 0)
        return Error::from_syscall("lseek"sv, errno);
    return result;
}

ErrorOr<void> ftruncate(int fd, off_t length)
{
    if (::ftruncate(fd, length) < 0)
        return Error::from_syscall("ftruncate"sv, errno);
    return {};
}

ErrorOr<struct stat> stat(StringView path)
{
    ByteString path_string = path;
    struct stat st = {};
    if (::stat(path_string.characters(), &st) < 0)
        return Error::from_syscall("stat"sv, errno);
    return st;
}

ErrorOr<struct stat> lstat(StringView path)
{
    // No symlinks in a Plan 9 namespace; lstat is stat (fd.rs).
    return stat(path);
}

ErrorOr<struct stat> fstat(int fd)
{
    struct stat st = {};
    if (::fstat(fd, &st) < 0)
        return Error::from_syscall("fstat"sv, errno);
    return st;
}

ErrorOr<struct stat> fstatat(int dir_fd, StringView path, int)
{
    auto joined = join_path(dir_fd, path);
    if (joined.is_empty())
        return Error::from_syscall("fstatat"sv, ENOSYS);
    return stat(joined);
}

ErrorOr<int> dup(int source_fd)
{
    int fd = ::dup(source_fd);
    if (fd < 0)
        return Error::from_syscall("dup"sv, errno);
    for (auto const& slot : known_paths) {
        if (slot.fd == source_fd)
            remember_path(fd, slot.path);
    }
    return fd;
}

ErrorOr<void> set_socket_blocking(int, bool enabled)
{
    // r9 fds are blocking; there is no nonblocking mode to switch
    // to (waitread/helper procs are the readiness story, #151).
    // Enabling blocking is already true; disabling it is refused.
    if (!enabled)
        return Error::from_syscall("set_socket_blocking"sv, ENOSYS);
    return {};
}

int getpid()
{
    return ::getpid();
}

ErrorOr<void> sleep_ms(u32 milliseconds)
{
    // usleep takes 32-bit microseconds, so a single
    // milliseconds * 1000 overflows above ~71.6 minutes and
    // would sleep a fraction of the request while reporting
    // success. Sleep in bounded chunks whose microsecond
    // count fits, propagating any error; the total slept is
    // the requested duration at every representable input.
    constexpr u32 chunk_ms = 4'000'000;
    static_assert(chunk_ms * 1000ULL <= 0xffff'ffffULL, "chunk fits usleep");
    static_assert((0xffff'ffffULL + chunk_ms - 1) / chunk_ms == 1074, "max duration chunks");
    u64 remaining = milliseconds;
    while (remaining > 0) {
        u32 chunk = remaining > chunk_ms ? chunk_ms : static_cast<u32>(remaining);
        if (::usleep(chunk * 1000) < 0)
            return Error::from_syscall("sleep_ms"sv, errno);
        remaining -= chunk;
    }
    return {};
}

ErrorOr<int> anon_create(size_t, int, AllowSealing)
{
    // No anonymous shared-memory object on r9 yet (no memfd/segment
    // device): AnonymousBuffer::create_with_size, and with it
    // Bitmap::create_shareable, fails closed ENOSYS rather than
    // returning a heap buffer dressed as shareable memory (#239).
    return Error::from_syscall("anon_create"sv, ENOSYS);
}

} // namespace Core::System

// No mmap on r9 yet (#239): AnonymousBufferImpl::create surfaces
// this as an Error; a heap allocation here would silently break
// the sharing contract the mapping exists for.
extern "C" void* mmap(void*, size_t, int, int, int, off_t)
{
    errno = ENOSYS;
    return MAP_FAILED;
}

extern "C" int munmap(void*, size_t)
{
    errno = ENOSYS;
    return -1;
}

// No POSIX pread/pwrite (#239 review): r9's native syspread moves
// the channel offset even at an explicit offset, and syspwrite
// ignores the offset on OAPPEND channels, so wrapping them would
// impersonate positional I/O while silently moving a shared/duped
// fd's sequential position. AnonymousBuffer::snapshot fails
// closed ENOSYS until a real positional primitive (or the native
// 9P file interface #242 requires for shared resources) exists.
extern "C" ssize_t pread(int, void*, size_t, off_t)
{
    errno = ENOSYS;
    return -1;
}

extern "C" ssize_t pwrite(int, const void*, size_t, off_t)
{
    errno = ENOSYS;
    return -1;
}

// No file locking on r9: File::try_lock_until_closed surfaces this
// as an error, honestly, instead of a lock that locks nothing.
extern "C" int flock(int, int)
{
    errno = ENOSYS;
    return -1;
}

namespace AK {

// Upstream AK/Random.cpp static_asserts on an unknown OS, so
// the shim supplies the symbol over r9's native secure random
// device: r9_secure_random (user/cabi/src/fd.rs) reads
// #c/random through libc::secure_random (#174/#201, boot-seed
// bootstrapped, direct # name so a replaced /dev cannot
// substitute bytes). Fail closed: if entropy is unavailable
// the process aborts with the reason rather than supply
// predictable bytes from a clock/PID-seeded generator, however
// narrow the first caller (create_temporary names) looks.
// create_temporary still cannot complete: it needs MustBeNew,
// which is ENOSYS (no atomic create-exclusive yet).
extern "C" int r9_secure_random(void*, size_t);
void fill_with_random(Bytes bytes)
{
    if (r9_secure_random(bytes.data(), bytes.size()) != 0) {
        static constexpr char message[] =
            "r9: AK::fill_with_random: secure entropy unavailable "
            "(#c/random read failed, #174)\n";
        (void)::write(2, message, sizeof(message) - 1);
        abort();
    }
}

} // namespace AK
