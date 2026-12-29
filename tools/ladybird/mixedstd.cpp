#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern "C" int r9_mixed_probe(int stage);
extern "C" unsigned char* r9_mixed_alloc();
extern "C" void r9_mixed_release(unsigned char*);
// Native Rust (r9-libc) descriptor operations, bypassing the C
// ABI adapter exactly as native std/libc callers in this mixed
// process do (#254). The mode is a Plan 9 open mode: ORDWR is
// 2, ORCLOSE is 64, ONONBLOCK is 256, OPATH is 1024.
extern "C" int r9_mixed_native_open(char const* path, unsigned mode);
extern "C" int r9_mixed_native_close(int fd);
extern "C" int r9_mixed_native_dup(int fd);
extern "C" int r9_mixed_native_dup2(int old_fd, int new_fd);
// Native fdctl, bypassing the C F_SETFL gate: the kernel
// itself must refuse flag mutation on a path-only channel.
extern "C" int r9_mixed_native_fdctl_append(int fd, int append);
extern "C" int r9_mixed_native_fdctl_nonblock(int fd, int nonblock);
namespace {
void expect(bool ok) {
    if (!ok) {
        fputs("mixedstd: FAIL\n", stderr);
        abort();
    }
}

// Mixed native/C descriptor lifecycle (#254): a descriptor's
// tracked C flags (O_PATH, O_NONBLOCK, access, dup group) must
// describe the open description currently on its number, not a
// previous occupant closed and replaced through the native
// Rust boundary, and a native dup alias must share them.
void mixed_fd_reuse() {
    char const* path = "/env/r9-mixed-fd-254";
    unlink(path);
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    expect(fd >= 3);
    expect(write(fd, "0123456789", 10) == 10);
    expect(close(fd) == 0);

    // C O_PATH, native close, native open reusing the number:
    // the new descriptor is an ordinary readable/writable file,
    // so C read/write/lseek and F_GETFL must say so, not EBADF
    // or O_PATH from the stale tracked flag.
    fd = open(path, O_RDWR | O_PATH);
    expect(fd >= 3);
    char bytes[16] = {};
    errno = 0;
    expect(read(fd, bytes, 1) == -1 && errno == EBADF);
    errno = 0;
    expect(write(fd, "x", 1) == -1 && errno == EBADF);
    errno = 0;
    expect(lseek(fd, 0, SEEK_SET) == -1 && errno == EBADF);
    expect((fcntl(fd, F_GETFL) & (O_ACCMODE | O_PATH)) == (O_RDWR | O_PATH));
    expect(r9_mixed_native_close(fd) == 0);
    int reused = r9_mixed_native_open(path, 2); // ORDWR
    expect(reused == fd);
    expect((fcntl(fd, F_GETFL) & (O_ACCMODE | O_PATH | O_NONBLOCK)) == O_RDWR);
    expect(lseek(fd, 2, SEEK_SET) == 2);
    expect(read(fd, bytes, 2) == 2 && memcmp(bytes, "23", 2) == 0);
    expect(write(fd, "XY", 2) == 2);
    expect(lseek(fd, 0, SEEK_SET) == 0);
    expect(read(fd, bytes, 10) == 10 && memcmp(bytes, "0123XY6789", 10) == 0);
    expect(close(fd) == 0);
    // The closed number is EBADF for every C operation, and a
    // second close through C after the native lifecycle agrees.
    errno = 0;
    expect(read(fd, bytes, 1) == -1 && errno == EBADF);
    errno = 0;
    expect(write(fd, "x", 1) == -1 && errno == EBADF);
    errno = 0;
    expect(lseek(fd, 0, SEEK_SET) == -1 && errno == EBADF);
    errno = 0;
    expect(fcntl(fd, F_GETFL) == -1 && errno == EBADF);
    errno = 0;
    expect(close(fd) == -1 && errno == EBADF);

    // The same reuse with O_NONBLOCK tracked instead: the
    // native reopen must not inherit it in F_GETFL.
    fd = open(path, O_RDWR | O_NONBLOCK);
    expect(fd >= 3);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) != 0);
    expect(r9_mixed_native_close(fd) == 0);
    expect(r9_mixed_native_open(path, 2) == fd);
    expect((fcntl(fd, F_GETFL) & (O_PATH | O_NONBLOCK)) == 0);
    expect(close(fd) == 0);

    // And the reverse direction: a native ONONBLOCK open is
    // reported by C F_GETFL and cleared by C F_SETFL.
    fd = r9_mixed_native_open(path, 2 | 256); // ORDWR|ONONBLOCK
    expect(fd >= 3);
    expect((fcntl(fd, F_GETFL) & (O_ACCMODE | O_NONBLOCK)) == (O_RDWR | O_NONBLOCK));
    expect(fcntl(fd, F_SETFL, 0) == 0);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) == 0);
    expect(close(fd) == 0);

    // A native dup of a C O_PATH descriptor is path-only too:
    // read/write/lseek refuse EBADF and F_GETFL reports O_PATH.
    fd = open(path, O_RDWR | O_PATH);
    expect(fd >= 3);
    int alias = r9_mixed_native_dup(fd);
    expect(alias >= 3 && alias != fd);
    errno = 0;
    expect(read(alias, bytes, 1) == -1 && errno == EBADF);
    errno = 0;
    expect(write(alias, "x", 1) == -1 && errno == EBADF);
    errno = 0;
    expect(lseek(alias, 0, SEEK_SET) == -1 && errno == EBADF);
    expect((fcntl(alias, F_GETFL) & O_PATH) != 0);
    expect(close(alias) == 0);
    expect(close(fd) == 0);

    // A native dup alias shares the mutable status flags:
    // F_SETFL through either name is F_GETFL through the other.
    fd = open(path, O_RDWR | O_NONBLOCK);
    expect(fd >= 3);
    alias = r9_mixed_native_dup(fd);
    expect(alias >= 3 && alias != fd);
    expect((fcntl(alias, F_GETFL) & O_NONBLOCK) != 0);
    expect(fcntl(fd, F_SETFL, 0) == 0);
    expect((fcntl(alias, F_GETFL) & O_NONBLOCK) == 0);
    expect(fcntl(alias, F_SETFL, O_NONBLOCK) == 0);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) != 0);
    expect(close(alias) == 0);
    expect(close(fd) == 0);

    // A C dup of a native descriptor likewise shares F_SETFL.
    fd = r9_mixed_native_open(path, 2); // ORDWR
    expect(fd >= 3);
    alias = dup(fd);
    expect(alias >= 3 && alias != fd);
    expect(fcntl(alias, F_SETFL, O_NONBLOCK) == 0);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) != 0);
    expect(close(alias) == 0);
    expect(close(fd) == 0);

    // A native dup2 over a tracked O_PATH number replaces its
    // description whole: the number then reads as the plain
    // file dup'd onto it, with no O_PATH left behind.
    fd = open(path, O_RDWR | O_PATH);
    expect(fd >= 3);
    int plain = r9_mixed_native_open(path, 2); // ORDWR
    expect(plain >= 3 && plain != fd);
    expect(r9_mixed_native_dup2(plain, fd) == fd);
    expect((fcntl(fd, F_GETFL) & (O_ACCMODE | O_PATH)) == O_RDWR);
    expect(lseek(fd, 0, SEEK_SET) == 0);
    expect(read(fd, bytes, 4) == 4 && memcmp(bytes, "0123", 4) == 0);
    expect(close(fd) == 0);
    expect(close(plain) == 0);

    // A path-only descriptor's status flags are immutable:
    // F_SETFL setting append or nonblock (or clearing
    // anything) refuses EBADF, and F_GETFL — read from the
    // kernel's #d metadata for the channel on the number —
    // reports exactly the flags the open chose afterwards.
    // O_PATH|O_APPEND was refused at open; F_SETFL must not
    // reopen that hole.
    fd = open(path, O_RDWR | O_PATH);
    expect(fd >= 3);
    int const path_flags = fcntl(fd, F_GETFL);
    expect(path_flags == (O_RDWR | O_PATH));
    errno = 0;
    expect(fcntl(fd, F_SETFL, O_APPEND) == -1 && errno == EBADF);
    expect(fcntl(fd, F_GETFL) == path_flags);
    errno = 0;
    expect(fcntl(fd, F_SETFL, O_NONBLOCK) == -1 && errno == EBADF);
    expect(fcntl(fd, F_GETFL) == path_flags);
    errno = 0;
    expect(fcntl(fd, F_SETFL, O_APPEND | O_NONBLOCK) == -1 && errno == EBADF);
    expect(fcntl(fd, F_GETFL) == path_flags);
    errno = 0;
    expect(fcntl(fd, F_SETFL, 0) == -1 && errno == EBADF);
    expect(fcntl(fd, F_GETFL) == path_flags);
    // The native boundary agrees: fdctl set and clear, for
    // append and nonblock alike, refuse on the path-only
    // channel itself, bypassing the C gate, and the flags
    // stay exactly as the open left them.
    expect(r9_mixed_native_fdctl_append(fd, 1) == -1);
    expect(fcntl(fd, F_GETFL) == path_flags);
    expect(r9_mixed_native_fdctl_append(fd, 0) == -1);
    expect(fcntl(fd, F_GETFL) == path_flags);
    expect(r9_mixed_native_fdctl_nonblock(fd, 1) == -1);
    expect(fcntl(fd, F_GETFL) == path_flags);
    expect(r9_mixed_native_fdctl_nonblock(fd, 0) == -1);
    expect(fcntl(fd, F_GETFL) == path_flags);
    expect(close(fd) == 0);
    // Native fdctl still toggles a plain descriptor both
    // ways, seen through C F_GETFL: the refusal above is
    // the path-only channel's, not fdctl's.
    fd = r9_mixed_native_open(path, 2); // ORDWR
    expect(fd >= 3);
    expect(r9_mixed_native_fdctl_nonblock(fd, 1) == 0);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) != 0);
    expect(r9_mixed_native_fdctl_nonblock(fd, 0) == 0);
    expect((fcntl(fd, F_GETFL) & O_NONBLOCK) == 0);
    expect(r9_mixed_native_fdctl_append(fd, 1) == 0);
    expect((fcntl(fd, F_GETFL) & O_APPEND) != 0);
    expect(r9_mixed_native_fdctl_append(fd, 0) == 0);
    expect((fcntl(fd, F_GETFL) & O_APPEND) == 0);
    expect(close(fd) == 0);

    // OPATH|ORCLOSE refuses at open, before resolution, and
    // the existing env file survives whole: devenv removes
    // a variable when its rclose channel closes, so a
    // path-only descriptor must never carry remove-on-close.
    expect(r9_mixed_native_open(path, 2 | 64 | 1024) == -1); // ORDWR|ORCLOSE|OPATH
    fd = open(path, O_RDWR);
    expect(fd >= 3);
    expect(read(fd, bytes, 10) == 10 && memcmp(bytes, "0123XY6789", 10) == 0);
    expect(close(fd) == 0);

    expect(unlink(path) == 0);
    puts("mixedstd: mixed fd reuse ok");
}

struct Lifecycle {
    Lifecycle() { expect(r9_mixed_probe(1) == 42); puts("mixedstd: ctor"); }
    ~Lifecycle() { expect(r9_mixed_probe(3) == 42); puts("mixedstd: dtor"); }
};
Lifecycle lifecycle;
}
extern "C" int r9_mixed_main(int argc, char const* const* argv) {
    expect(argc == 2 && strcmp(argv[0], "stdmixed") == 0);
    expect(r9_mixed_probe(2) == 42);
    auto* rust = r9_mixed_alloc();
    expect(rust != nullptr);
    rust[63] = 91;
    expect(rust[63] == 91);
    auto rust_address = reinterpret_cast<unsigned long>(rust);
    free(rust);
    auto* c = static_cast<unsigned char*>(malloc(64));
    expect(c != nullptr && reinterpret_cast<unsigned long>(c) == rust_address);
    r9_mixed_release(c);
    puts("mixedstd: shared heap cross-reuse ok");
    mixed_fd_reuse();
    puts("mixedstd: main");
    return strcmp(argv[1], "failure") == 0 ? 7 : 0;
}
