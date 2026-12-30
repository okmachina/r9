// SPDX-License-Identifier: MIT
// r9 shim (#179, #184): the Core::System subset pinned upstream
// LibCore/File.cpp + FilePosix.cpp + Handle.cpp and the EventLoop
// closure link against, implemented over r9-cabi's Plan 9 fd
// surface (user/cabi/src/fd.rs). Upstream implements these in
// LibCore/System.cpp as thin POSIX wrappers; that TU also wraps
// sockets, spawn, mmap and signals, none of which r9 has in POSIX
// shape (networking is /net files, DNS is ndb/dns, readiness is
// waitread — epic #88), so it is not vendored. poll() below is
// the one place POSIX readiness shape meets the native waitread
// syscall, and it refuses what waitread cannot honour instead of
// faking it. The rest of System.h's declarations are not linkable
// yet; see provenance/GAPS.md. Nothing here is upstream code.
#include <AK/ByteString.h>
#include <AK/Random.h>
#include <AK/StringView.h>
#include <AK/Time.h>
#include <LibCore/System.h>

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

// Native primitives from r9-cabi (user/cabi/src/fd.rs), as
// r9_secure_random is for AK::fill_with_random below.
extern "C" long long r9_waitread(unsigned long long mask, long long timeout_ms);
extern "C" int r9_pipe(int* read_fd, int* write_fd);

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
    // Socket-shaped fds (/net files) are blocking; there is no
    // nonblocking mode to switch them to (waitread/helper procs
    // are the readiness story, #151; pipes do have one, #184,
    // but they are not sockets). Enabling blocking is already
    // true; disabling it is refused.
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

// Read readiness over the native waitread syscall (#184), the
// substrate pinned upstream EventLoopImplementationUnix polls
// through. This is not poll(2) theatre: waitread is the kernel's
// nonconsuming readiness primitive (docs/read-readiness.md), and
// what it cannot honour is refused, never approximated:
//
// - POLLIN on a pipe or /net data/listen descriptor waits in
//   waitread. Ready includes EOF and read error, reported as
//   POLLIN: waitread cannot tell data from EOF without consuming
//   (and must not), so POLLHUP/POLLERR are never reported
//   distinctly; the owner tells them apart by reading, which is
//   what a Notifier activation is for. A Read notifier on an
//   unsupported device (regular file, console, mounted 9P tree)
//   or a write-only descriptor fails the whole poll ENOSYS/EBADF
//   — upstream treats a poll error as fatal, so such a notifier
//   must not be registered until those devices grow readiness.
// - POLLOUT is ENOSYS before anything waits: r9 has no write
//   readiness primitive, and a helper proc cannot probe
//   writability without writing bytes into the owner's stream.
//   Write/HangUp/Error notifiers therefore do not work yet.
// - A closed descriptor (or one past the 16-entry table, which
//   cannot be open) is POLLNVAL and excluded, as POSIX requires;
//   the rest still report in the same snapshot. Every entry is
//   classified, duplicates and events=0 entries included:
//   POLLNVAL is an error condition, reported whether or not it
//   was asked for, and each duplicate entry is its own result.
//   Classification probes fcntl F_GETFL before waiting and again
//   after a waitread error (a descriptor closed mid-wait), so a
//   descriptor closed and reopened by another thread in either
//   window can be misclassified — the wait itself captured the
//   original channels in the kernel.
// - The timeout is a monotonic deadline recomputed after every
//   chunk, and each waitread is capped at one day: upstream caps
//   its poll timeout at INT32_MAX milliseconds (~24.8 days, a
//   huge timer interval saturates there), and a single waitread
//   that far out could overflow the kernel's deadline and fail
//   a wait that should simply still be waiting. Chunking keeps
//   the total honest at every representable timeout, as
//   sleep_ms above does for usleep. A negative timeout waits
//   indefinitely in one waitread. EINTR propagates; upstream
//   retries it.
ErrorOr<int> poll(Span<struct pollfd> poll_fds, int timeout)
{
    constexpr long long chunk_ms = 86'400'000; // one day
    unsigned long long mask = 0;
    int invalid_count = 0;
    for (auto& poll_fd : poll_fds) {
        poll_fd.revents = 0;
        if (poll_fd.fd < 0)
            continue; // POSIX: ignored, revents stays 0.
        if (poll_fd.events & ~(POLLIN | POLLOUT))
            return Error::from_syscall("poll"sv, EINVAL);
        if (poll_fd.fd >= 16) {
            // The descriptor table has 16 entries; no such
            // descriptor can be open.
            poll_fd.revents = POLLNVAL;
            ++invalid_count;
            continue;
        }
        // Classify closed descriptors up front, whatever events
        // they carry (including none): waitread's mask cannot
        // name an events=0 entry, so classifying only after a
        // waitread error would leave it unreported, and each
        // duplicate of a closed descriptor is POLLNVAL in its
        // own right.
        if (::fcntl(poll_fd.fd, F_GETFL) < 0 && errno == EBADF) {
            poll_fd.revents = POLLNVAL;
            ++invalid_count;
            continue;
        }
        if (poll_fd.events & POLLOUT)
            return Error::from_syscall("poll"sv, ENOSYS);
        if (poll_fd.events & POLLIN)
            mask |= 1ULL << poll_fd.fd;
    }
    if (invalid_count > 0 && mask == 0)
        return invalid_count;
    // A POLLNVAL entry is itself an event: report it promptly,
    // with a snapshot of the rest, rather than waiting out the
    // timeout (or forever) beside it.
    bool snapshot_only = invalid_count > 0;

    bool const indefinite = timeout < 0 && !snapshot_only;
    auto const deadline = MonotonicTime::now() + AK::Duration::from_milliseconds(timeout < 0 ? 0 : timeout);
    while (true) {
        long long wait_ms;
        if (snapshot_only) {
            wait_ms = 0;
        } else if (indefinite) {
            wait_ms = -1;
        } else {
            auto remaining = (deadline - MonotonicTime::now()).to_ceiled_milliseconds();
            if (remaining < 0)
                remaining = 0;
            wait_ms = remaining > chunk_ms ? chunk_ms : remaining;
        }
        if (mask == 0) {
            // Nothing to wait on but the timeout itself (every
            // descriptor ignored): sleep it out in chunks.
            if (!indefinite && wait_ms == 0)
                return invalid_count;
            auto slept = sleep_ms(static_cast<u32>(indefinite ? chunk_ms : wait_ms));
            if (slept.is_error())
                return slept.release_error();
            continue;
        }
        long long ready = r9_waitread(mask, wait_ms);
        if (ready > 0) {
            int count = invalid_count;
            for (auto& poll_fd : poll_fds) {
                if (poll_fd.fd >= 0 && poll_fd.fd < 16 && (poll_fd.events & POLLIN)
                    && (ready & (1ULL << poll_fd.fd))) {
                    poll_fd.revents = POLLIN;
                    ++count;
                }
            }
            return count;
        }
        if (ready == 0) {
            if (snapshot_only)
                return invalid_count;
            if (indefinite)
                continue; // Cannot happen; waitread -1 has no timeout.
            if (MonotonicTime::now() >= deadline)
                return invalid_count;
            continue; // A chunk elapsed; recompute the remainder.
        }
        int error = errno;
        if (error == EINTR)
            return Error::from_syscall("poll"sv, EINTR);
        // waitread refuses the whole mask if any descriptor is
        // closed or unsupported. One closed since the up-front
        // classification is POLLNVAL, not a failed poll: mark
        // every entry naming it — duplicates and events=0
        // entries included, none gated on the mask bit the
        // first duplicate clears — exclude it, and snapshot
        // the rest. Anything else (unsupported device ENOSYS,
        // write-only EBADF) fails the poll with waitread's
        // errno; an entry already POLLNVAL is not progress, so
        // that failure still surfaces on the next pass.
        bool excluded_any = false;
        for (auto& poll_fd : poll_fds) {
            if (poll_fd.fd < 0 || poll_fd.fd >= 16 || poll_fd.revents == POLLNVAL)
                continue;
            if (::fcntl(poll_fd.fd, F_GETFL) < 0 && errno == EBADF) {
                poll_fd.revents = POLLNVAL;
                ++invalid_count;
                mask &= ~(1ULL << poll_fd.fd);
                excluded_any = true;
            }
        }
        if (!excluded_any)
            return Error::from_syscall("poll"sv, error);
        if (mask == 0)
            return invalid_count;
        snapshot_only = true; // As above: report POLLNVAL promptly.
    }
}

// The event loop's wake pipe (#184), over Plan 9's native pipe.
// Both ends are bidirectional channels (Plan 9 pipe ends are),
// so writing the read end succeeds where POSIX would EBADF.
// O_NONBLOCK is honoured, on both ends, through the kernel
// channel flag (fcntl F_SETFL): an empty read and a full write
// are EAGAIN instead of a wait. That is load-bearing, not
// decoration — upstream EventLoopImplementationUnix::wake()
// assumes it and drops EAGAIN when a wake is already pending,
// so a blocking wake pipe deadlocks the loop against itself
// once 32 KiB of wakes (8192 of them) sit undrained, whether
// the producer is the loop thread before exec() or a
// cross-thread deferred_invoke holding the weak reference's
// read lock against loop destruction's write lock. There is
// no second coalescing mechanism: the pipe itself refuses the
// redundant wake, exactly as upstream's does. O_CLOEXEC is
// honoured on both ends through fcntl F_SETFD, which toggles
// the kernel channel's OCEXEC (#364); dup aliases share that
// flag, as they share O_NONBLOCK. Any other flag is EINVAL,
// touching nothing.
ErrorOr<Array<Handle, 2>> pipe2(int flags, PipeReadEnd)
{
    if (flags & ~(O_CLOEXEC | O_NONBLOCK))
        return Error::from_syscall("pipe2"sv, EINVAL);
    int read_fd = -1;
    int write_fd = -1;
    if (r9_pipe(&read_fd, &write_fd) < 0)
        return Error::from_syscall("pipe2"sv, errno);
    if (flags & O_NONBLOCK) {
        if (::fcntl(read_fd, F_SETFL, O_NONBLOCK) < 0 || ::fcntl(write_fd, F_SETFL, O_NONBLOCK) < 0) {
            int error = errno;
            ::close(read_fd);
            ::close(write_fd);
            return Error::from_syscall("pipe2"sv, error);
        }
    }
    if (flags & O_CLOEXEC) {
        if (::fcntl(read_fd, F_SETFD, FD_CLOEXEC) < 0 || ::fcntl(write_fd, F_SETFD, FD_CLOEXEC) < 0) {
            int error = errno;
            ::close(read_fd);
            ::close(write_fd);
            return Error::from_syscall("pipe2"sv, error);
        }
    }
    return Array<Handle, 2> { Handle::adopt(read_fd), Handle::adopt(write_fd) };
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

// No POSIX signals on r9 (#184): Plan 9 notes are the mechanism
// and are not delivered to a user handler, so there is no signal
// source for Core::EventLoop::register_signal to dispatch.
// Upstream's SignalHandlers constructor ignores signal()'s
// return, so returning SIG_ERR/ENOSYS would register a handler
// that silently never fires — a false claim. Fail closed
// loudly instead, as AK::fill_with_random does below when
// entropy is unavailable: the first caller that needs signals
// learns it here, with the reason, not from a handler that
// never runs.
extern "C" sighandler_t signal(int, sighandler_t)
{
    static constexpr char message[] =
        "r9: signal(): POSIX signals are not implemented "
        "(Plan 9 notes are not delivered to a handler, #184)\n";
    (void)::write(2, message, sizeof(message) - 1);
    abort();
}

// Upstream EventLoopImplementationUnix reports a failed wake
// pipe read with perror (#184); the C ABI has strerror but no
// perror yet. The message and the errno string, nothing more.
extern "C" void perror(char const* message)
{
    int error = errno;
    if (message && *message)
        fprintf(stderr, "%s: %s\n", message, strerror(error));
    else
        fprintf(stderr, "%s\n", strerror(error));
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
