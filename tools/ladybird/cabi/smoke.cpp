// Actual C++23 link test, using only the r9 C ABI headers and static library,
// plus the production C++ runtime (#146): operator new/delete from
// ../cxx_runtime.cpp on the same shared heap, one _start in the archive.
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <new>

extern "C" void* r9_heap_test_rust_alloc(size_t);
extern "C" void r9_heap_test_rust_free(void*, size_t);
extern "C" int r9_tls_test_fork();
extern "C" bool r9_tls_test_wait(int);
extern "C" bool r9_tls_test_wait_none();
extern "C" int r9_tls_test_exec(bool);
extern "C" [[noreturn]] void r9_tls_test_exit();
extern "C" int r9_fd_test_fork();
extern "C" bool r9_fd_test_wait(int);
extern "C" int r9_fd_test_exec_cloexec(int, int);
extern "C" int r9_fd_test_exec_pipe_cloexec(int, int, int, int);
extern "C" int r9_pipe_mode(int*, int*, int);
extern "C" [[noreturn]] void r9_fd_test_exit();
extern "C" int r9_secure_random(void*, size_t);
// cabi's fchmod/stat (fd.rs); no sys/stat.h in the cabi
// headers, and struct stat is r9's own layout (mode, size,
// atime, mtime, ino — keep in sync with fd.rs).
extern "C" int fchmod(int, unsigned);
extern "C" int stat(const char*, void*);
struct r9_stat {
    unsigned st_mode;
    long st_size;
    long st_atime;
    long st_mtime;
    unsigned long st_ino;
};
extern "C" int r9_fd_test_pipe(int*, int*);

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

void heap_test() {
    // Force the C and Rust APIs to exchange ownership of blocks.
    // Repeated cross-free should reuse the same address without
    // growing a second break.
    void* c = malloc(128);
    check(c && (reinterpret_cast<__UINTPTR_TYPE__>(c) % 16 == 0), "malloc alignment");
    r9_heap_test_rust_free(c, 128);
    void* r = r9_heap_test_rust_alloc(128);
    check(r == c && static_cast<unsigned char*>(r)[127] == 0x79, "Rust reuses C block");
    free(r);
    void* cpp = ::operator new(128);
    check(cpp == c, "C++ reuses Rust block");
    ::operator delete(cpp, 128); // sized delete, production runtime
    void* arr = ::operator new[](128);
    check(arr == c, "C++ array new reuses block");
    free(arr); // C free of an operator new[] block
    void* aligned_cpp = ::operator new(100, std::align_val_t{256}, std::nothrow);
    check(aligned_cpp && reinterpret_cast<__UINTPTR_TYPE__>(aligned_cpp) % 256 == 0,
          "aligned nothrow new");
    ::operator delete(aligned_cpp, 100, std::align_val_t{256});
    check(::operator new(static_cast<size_t>(-1), std::nothrow) == nullptr,
          "nothrow new SIZE_MAX null");

    auto* p = static_cast<unsigned char*>(calloc(31, 7));
    check(p != nullptr, "calloc");
    for (size_t i = 0; i < 217; ++i) {
        check(p[i] == 0, "calloc zero");
        p[i] = static_cast<unsigned char>(i);
    }
    auto* grown = static_cast<unsigned char*>(realloc(p, 8000));
    check(grown != nullptr, "realloc grow");
    for (size_t i = 0; i < 217; ++i)
        check(grown[i] == static_cast<unsigned char>(i), "realloc preserve");
    volatile size_t huge = static_cast<size_t>(-1);
    errno = 0;
    check(realloc(grown, huge) == nullptr && errno == ENOMEM, "realloc overflow");
    check(grown[216] == 216, "failed realloc preserves old data");
    // A valid layout that cannot fit in the guest's brk segment:
    // the kernel rejects this before allocating physical pages.
    volatile size_t unavailable = static_cast<size_t>(1) << 40;
    errno = 0;
    check(realloc(grown, unavailable) == nullptr && errno == ENOMEM, "native brk OOM");
    check(grown[216] == 216, "native OOM preserves old data");
    auto* shrunk = static_cast<unsigned char*>(realloc(grown, 128));
    check(shrunk != nullptr, "realloc shrink");
    for (size_t i = 0; i < 128; ++i)
        check(shrunk[i] == static_cast<unsigned char>(i), "shrink preserves prefix");
    check(realloc(shrunk, 0) == nullptr, "realloc zero releases");
    void* initial = realloc(nullptr, 128);
    check(initial != nullptr, "realloc null allocates");
    free(initial);
    errno = 0;
    check(calloc(huge, 2) == nullptr && errno == ENOMEM, "calloc overflow");
    check(aligned_alloc(3, 96) == nullptr && errno == EINVAL, "bad alignment");
    check(aligned_alloc(64, 63) == nullptr && errno == EINVAL, "bad aligned size");
    void* aligned = aligned_alloc(4096, 4096);
    check(aligned && reinterpret_cast<__UINTPTR_TYPE__>(aligned) % 4096 == 0, "page alignment");
    free(aligned);
    void* z = malloc(0);
    check(z != nullptr, "zero malloc");
    free(z);
    free(nullptr);

    // Repeated reuse plus adjacent coalescing should not require a break
    // request proportional to iteration count.
    for (int i = 0; i < 128; ++i) {
        auto* a = static_cast<unsigned char*>(malloc(1600));
        auto* b = static_cast<unsigned char*>(malloc(1600));
        check(a && b && a != b, "heap split");
        a[1599] = 0x35;
        b[1599] = 0x59;
        check(a[1599] == 0x35 && b[1599] == 0x59, "live blocks disjoint");
        free(a);
        free(b);
        auto* merged = static_cast<unsigned char*>(malloc(3200));
        check(merged != nullptr, "heap coalesce");
        memset(merged, 0x42, 3200);
        check(merged[3199] == 0x42, "coalesced payload");
        free(merged);
    }
    check(puts("cabi: shared Rust/C/C++ heap ok") >= 0, "heap smoke marker");
}

void file_stdio_test() {
    // An existing read-only boot file must never be replaced on a
    // failed update open. Host decision tests assert no create call.
    const char readonly_path[] = "/bin/echo";
    unsigned char before[4], after[4];
    FILE* ro = fopen(readonly_path, "r");
    check(ro && fread(before, 1, sizeof before, ro) == sizeof before && fclose(ro) == 0,
          "read boot file before refused append");
    // The root device intentionally permits opening boot files for
    // write but refuses the actual write (and never truncates them).
    // Directories instead refuse the update open itself. Append is
    // refused at the open: the boot tree cannot append atomically,
    // so fopen "a+" fails honestly rather than seek-and-write.
    check(fopen("/bin", "a+") == nullptr && fopen("/bin", "w+") == nullptr,
          "refuse update open on existing boot directory");
    // The refusal is ENOSYS (append cannot be atomic here),
    // reported as it happened, not a generic EIO; and it is
    // decided from the failed open's own error, with no stat
    // probe re-entering the refused tree.
    errno = 0;
    check(fopen(readonly_path, "a+") == nullptr && errno == ENOSYS,
          "refuse append open on boot file");
    errno = 0;
    check(fopen(readonly_path, "a") == nullptr && errno == ENOSYS,
          "refuse append-only open on boot file");
    ro = fopen(readonly_path, "w+");
    check(ro && fputc('X', ro) == EOF && ferror(ro) && fclose(ro) == 0,
          "refuse write on existing boot file");
    ro = fopen(readonly_path, "r");
    check(ro && fread(after, 1, sizeof after, ro) == sizeof after &&
          memcmp(before, after, sizeof before) == 0 && fclose(ro) == 0,
          "failed update leaves original boot bytes");
    const char path[] = "#e/r9-cabi-file-test";
    remove(path);
    errno = 0;
    check(fopen(path, "r") == nullptr && errno == ENOENT, "fopen missing file");
    // Append of a missing name in a tree that can append
    // creates it: the failed open's ENOENT is what authorizes
    // the create fallback.
    FILE* f = fopen(path, "a");
    check(f && fputc('A', f) == 'A' && fclose(f) == 0, "fopen append creates missing");
    check(remove(path) == 0, "remove append-created file");
    check(fopen(path, "nonsense") == nullptr && errno == EINVAL, "invalid fopen mode");
    f = fopen(path, "wb+");
    check(f && fileno(f) >= 3, "fopen create update");
    const unsigned char data[] = {0x41, 0, 0x42, 0x80, 0xff};
    check(fwrite(data, 1, sizeof data, f) == sizeof data && fflush(f) == 0,
          "file write including NUL");
    check(ftell(f) == 5 && fseek(f, -2, SEEK_END) == 0 && ftell(f) == 3,
          "seek live file length");
    check(fgetc(f) == 0x80 && fgetc(f) == 0xff && !feof(f),
          "file read unsigned bytes");
    check(fgetc(f) == EOF && feof(f) && !ferror(f), "file EOF indicator");
    check(fseek(f, 0, SEEK_SET) == 0 && !feof(f), "seek clears EOF");
    unsigned char actual[8];
    check(fread(actual, 2, 4, f) == 2 && feof(f) && !ferror(f) &&
          memcmp(actual, data, sizeof data) == 0, "partial item and native binary read");
    clearerr(f);
    check(!feof(f) && !ferror(f), "clearerr clears both flags");
    check(fclose(f) == 0, "fclose update");
    f = fopen(path, "a+");
    check(f && fseek(f, 0, SEEK_SET) == 0 && fputc('X', f) == 'X' &&
          fputc('Y', f) == 'Y' && ftell(f) == 7, "append after seek twice");
    check(fclose(f) == 0, "fclose append");
    f = fopen(path, "rb");
    check(f && fread(actual, 1, sizeof actual, f) == 7 && feof(f) &&
          memcmp(actual, data, sizeof data) == 0 && actual[5] == 'X' &&
          actual[6] == 'Y', "reopen and read append bytes");
    check(fwrite(data, 1, 1, f) == 0 && ferror(f) && errno == EBADF,
          "read-only write refused");
    clearerr(f);
    check(!ferror(f) && !feof(f), "clear file indicators");
    check(fread(actual, static_cast<size_t>(-1), 2, f) == 0 &&
          ferror(f) && errno == EOVERFLOW, "fread overflow");
    check(fclose(f) == 0, "fclose read");
    f = fopen(path, "w");
    check(f && fread(actual, 1, 1, f) == 0 && ferror(f) && errno == EBADF,
          "write-only read refused");
    check(fwrite(data, 1, 0, f) == 0 && fclose(f) == 0, "fclose truncated file");
    f = fopen(path, "r");
    check(f && fgetc(f) == EOF && feof(f) && fclose(f) == 0, "w truncated file");
    // Repeated open/close must release both descriptor and FILE slot.
    for (int i = 0; i < 100; ++i) {
        f = fopen(path, "r");
        check(f && fclose(f) == 0, "stdio slot reuse");
    }
    check(remove(path) == 0 && fopen(path, "r") == nullptr, "remove file");
    check(puts("cabi: native file stdio ok") >= 0, "file stdio smoke marker");
}


// The POSIX fd surface (#179/#191) in the guest: exclusive
// create refused without touching an existing file, O_NONBLOCK
// honoured only where I/O cannot block, and a descriptor
// created O_CLOEXEC closed across exec while a control
// descriptor survives.
void fd_flags_test() {
    const char path[] = "/env/r9-cabi-fd-flags";
    remove(path);
    int fd = open(path, O_RDWR | O_CREAT, 0600);
    check(fd >= 3, "fd open create");
    check(write(fd, "sentinel", 8) == 8 && close(fd) == 0, "fd sentinel write");
    // The destructive combination: O_CREAT|O_EXCL|O_TRUNC on an
    // existing file must refuse (ENOSYS, no atomic
    // create-exclusive yet) and leave the contents intact.
    errno = 0;
    check(open(path, O_WRONLY | O_CREAT | O_EXCL | O_TRUNC, 0600) == -1 && errno == ENOSYS,
          "exclusive truncating open refused");
    fd = open(path, O_RDONLY);
    char bytes[16] = {};
    check(fd >= 3 && read(fd, bytes, sizeof bytes) == 8 &&
              memcmp(bytes, "sentinel", 8) == 0 && close(fd) == 0,
          "sentinel survives exclusive refusal");
    // Exclusive create of a missing name refuses too, and
    // creates nothing.
    const char missing[] = "/env/r9-cabi-fd-missing";
    remove(missing);
    errno = 0;
    check(open(missing, O_RDWR | O_CREAT | O_EXCL, 0600) == -1 && errno == ENOSYS,
          "exclusive create refused");
    errno = 0;
    check(open(missing, O_RDONLY) == -1 && errno == ENOENT,
          "exclusive refusal created nothing");
    // O_NONBLOCK on a regular file is honoured (it cannot
    // block) and reported by F_GETFL; on the console it is
    // refused before opening, and F_SETFL cannot set it there.
    fd = open(path, O_RDONLY | O_NONBLOCK);
    check(fd >= 3 && (fcntl(fd, F_GETFL) & O_NONBLOCK) != 0, "nonblock regular file");
    check(read(fd, bytes, sizeof bytes) == 8 && close(fd) == 0, "nonblock read");
    errno = 0;
    check(open("/dev/cons", O_RDONLY | O_NONBLOCK) == -1 && errno == ENOSYS,
          "nonblock console refused");
    fd = open("/dev/cons", O_RDONLY);
    check(fd >= 3, "console open");
    errno = 0;
    check(fcntl(fd, F_SETFL, O_NONBLOCK) == -1 && errno == ENOSYS,
          "fcntl nonblock console refused");
    // The console has no stat; fcntl must still tell a valid
    // descriptor from a bad one (kernel fd listing, not fstat).
    // F_GETFD/F_SETFD report and toggle the channel OCEXEC
    // (#364), so the roundtrip works even on the console.
    check(fcntl(fd, F_GETFL) == 0, "fcntl getfl console");
    check(fcntl(fd, F_GETFD) == 0, "fcntl getfd console clear");
    check(fcntl(fd, F_SETFD, FD_CLOEXEC) == 0
              && fcntl(fd, F_GETFD) == FD_CLOEXEC,
          "fcntl setfd console set");
    check(fcntl(fd, F_SETFD, 0) == 0 && fcntl(fd, F_GETFD) == 0,
          "fcntl setfd console clear");
    errno = 0;
    check(fcntl(200, F_GETFL) == -1 && errno == EBADF, "fcntl bad fd");
    check(close(fd) == 0, "console close");
    // F_SETFL status flags are shared by dup aliases of one
    // open description: enabling O_APPEND through the original
    // makes a write through the duplicate append, not overwrite
    // at the shared offset.
    fd = open(path, O_RDWR);
    int alias = dup(fd);
    check(fd >= 3 && alias >= 3, "append alias dup");
    check(fcntl(fd, F_SETFL, O_APPEND) == 0, "append alias setfl");
    check((fcntl(alias, F_GETFL) & O_APPEND) != 0, "append alias getfl shared");
    check(lseek(alias, 0, SEEK_SET) == 0 && write(alias, "!", 1) == 1,
          "append alias write");
    check(lseek(fd, 0, SEEK_SET) == 0 && read(fd, bytes, sizeof bytes) == 9 &&
              memcmp(bytes, "sentinel!", 9) == 0,
          "append alias appended");
    check(close(alias) == 0 && close(fd) == 0, "append alias close");
    // A closed low descriptor is EBADF to fcntl immediately:
    // the lookup must not mistake its own descriptor, reusing
    // the freed number, for the closed one. And dup2 to
    // itself succeeds on the console (which has no stat) and
    // refuses a closed descriptor.
    fd = open(path, O_RDONLY);
    check(fd >= 3 && close(fd) == 0, "closed-fd setup");
    errno = 0;
    check(fcntl(fd, F_GETFL) == -1 && errno == EBADF, "fcntl closed low fd");
    errno = 0;
    check(dup2(fd, fd) == -1 && errno == EBADF, "dup2 closed to itself");
    fd = open("/dev/cons", O_RDONLY);
    check(fd >= 3 && dup2(fd, fd) == fd, "dup2 console to itself");
    check((fcntl(fd, F_GETFL) & O_ACCMODE) == O_RDONLY, "getfl console access");
    check(close(fd) == 0, "console self-dup close");
    // dup2 to a negative target refuses without allocating:
    // native dup reads -1 as "lowest free", so the wrapper
    // must reject it before the native call, or a descriptor
    // slot leaks. The next open reusing the freed number
    // proves no slot was consumed.
    fd = open(path, O_RDONLY);
    check(fd >= 3 && close(fd) == 0, "dup2 negative setup");
    errno = 0;
    check(dup(fd) == -1 && errno == EBADF, "dup closed fd refused");
    errno = 0;
    check(dup2(fd, 1) == -1 && errno == EBADF, "dup2 closed source refused");
    errno = 0;
    check(dup2(1, -1) == -1 && errno == EBADF, "dup2 negative target refused");
    errno = 0;
    check(dup2(-1, 1) == -1 && errno == EBADF, "dup2 negative source refused");
    int reopened = open(path, O_RDONLY);
    check(reopened == fd && close(reopened) == 0, "dup2 negative leaked no slot");
    // F_GETFL reports the access mode, not only status flags.
    fd = open(path, O_RDWR);
    check(fd >= 3 && (fcntl(fd, F_GETFL) & O_ACCMODE) == O_RDWR, "getfl rdwr access");
    check(close(fd) == 0, "getfl rdwr close");
    fd = open(path, O_WRONLY);
    check(fd >= 3 && (fcntl(fd, F_GETFL) & O_ACCMODE) == O_WRONLY, "getfl wronly access");
    check(close(fd) == 0, "getfl wronly close");
    // O_DIRECTORY|O_TRUNC on a regular file refuses before
    // truncating it; O_DIRECTORY on a directory succeeds, and
    // on a regular file is ENOTDIR.
    errno = 0;
    check(open(path, O_WRONLY | O_TRUNC | O_DIRECTORY) == -1 && errno == EISDIR,
          "directory truncating open refused");
    fd = open(path, O_RDONLY);
    check(fd >= 3 && read(fd, bytes, sizeof bytes) == 9 &&
              memcmp(bytes, "sentinel!", 9) == 0 && close(fd) == 0,
          "sentinel survives directory refusal");
    fd = open("/env", O_RDONLY | O_DIRECTORY);
    check(fd >= 3 && close(fd) == 0, "directory open");
    errno = 0;
    check(open(path, O_RDONLY | O_DIRECTORY) == -1 && errno == ENOTDIR,
          "directory open of file refused");
    // Destructive O_PATH combinations and O_CREAT|O_DIRECTORY
    // refuse before touching anything: the existing sentinel
    // survives, and a missing name stays missing.
    errno = 0;
    check(open(path, O_WRONLY | O_TRUNC | O_DIRECTORY | O_PATH) == -1 && errno == EISDIR,
          "path directory truncating open refused");
    errno = 0;
    check(open(path, O_RDONLY | O_CREAT | O_DIRECTORY, 0600) == -1 && errno == EINVAL,
          "create directory open refused");
    const char missing_dir[] = "/env/r9-cabi-fd-missing-dir";
    remove(missing_dir);
    errno = 0;
    check(open(missing_dir, O_RDONLY | O_CREAT | O_DIRECTORY, 0600) == -1 && errno == EINVAL,
          "create missing directory refused");
    errno = 0;
    check(open(missing_dir, O_RDONLY) == -1 && errno == ENOENT,
          "create directory refusal created nothing");
    fd = open(path, O_RDONLY);
    check(fd >= 3 && read(fd, bytes, sizeof bytes) == 9 &&
              memcmp(bytes, "sentinel!", 9) == 0 && close(fd) == 0,
          "sentinel survives path/create refusals");
    // ftruncate proves writable, non-path-only access from
    // kernel #d metadata before its destructive fwstat: a
    // read-only descriptor, a path-only descriptor (even
    // opened O_WRONLY behind the flag), and a closed
    // descriptor all refuse EBADF and touch nothing, while
    // a writable descriptor passes the gate and reaches
    // the tree — #e has no wstat, so its answer is ENOSYS,
    // and the sentinel survives that too.
    fd = open(path, O_RDONLY);
    check(fd >= 3, "ftruncate readonly open");
    errno = 0;
    check(ftruncate(fd, 0) == -1 && errno == EBADF, "ftruncate readonly refused");
    check(close(fd) == 0, "ftruncate readonly close");
    fd = open(path, O_WRONLY | O_PATH);
    check(fd >= 3, "ftruncate path-only open");
    errno = 0;
    check(ftruncate(fd, 0) == -1 && errno == EBADF, "ftruncate path-only refused");
    check(close(fd) == 0, "ftruncate path-only close");
    // An O_PATH open of a descriptor's own file is ENOSYS,
    // not a path-only alias: /fd/1's open returns fd 1's
    // channel itself, and marking it would take I/O away
    // from stdout under it (#254). The refusal leaves fd 1
    // exactly as it was, with no O_PATH in its F_GETFL.
    errno = 0;
    check(open("/fd/1", O_WRONLY | O_PATH) == -1 && errno == ENOSYS,
          "path-only descriptor-file open refused");
    check((fcntl(1, F_GETFL) & O_PATH) == 0, "stdout unmarked by refused path open");
    fd = open(path, O_RDONLY);
    check(fd >= 3 && close(fd) == 0, "ftruncate closed setup");
    errno = 0;
    check(ftruncate(fd, 0) == -1 && errno == EBADF, "ftruncate closed refused");
    fd = open(path, O_RDWR);
    check(fd >= 3, "ftruncate writable open");
    errno = 0;
    check(ftruncate(fd, 0) == -1 && errno == ENOSYS, "ftruncate writable reaches tree");
    errno = 0;
    check(ftruncate(fd, -1) == -1 && errno == EINVAL, "ftruncate negative refused");
    check(close(fd) == 0, "ftruncate writable close");
    fd = open(path, O_RDONLY);
    check(fd >= 3 && read(fd, bytes, sizeof bytes) == 9 &&
              memcmp(bytes, "sentinel!", 9) == 0 && close(fd) == 0,
          "sentinel survives ftruncate refusals");
    // fchmod gates differently from ftruncate: a path-only
    // or closed descriptor refuses EBADF before fwstat (an
    // O_PATH fwstat on a proc file would reach devproc's
    // procmode change), while an ordinary read-only
    // descriptor may change the mode where the tree
    // permits. #p/<pid>/ctl's stat mode is the procmode,
    // so the change — and its absence — are observable.
    {
        // No getpid/snprintf in the cabi archive: read the
        // pid from #c/pid and build "#p/<pid>/ctl" by hand.
        char ctl_path[64] = "#p/";
        fd = open("#c/pid", O_RDONLY);
        check(fd >= 3, "fchmod pid open");
        char pid_text[32] = {};
        int pid_len = read(fd, pid_text, sizeof pid_text - 1);
        check(pid_len > 0 && close(fd) == 0, "fchmod pid read");
        int at = 3;
        // #c/pid is right-aligned in NUMSIZE with a trailing
        // space (devcons): copy the digits, skip the padding.
        for (int i = 0; i < pid_len; ++i)
            if (pid_text[i] >= '0' && pid_text[i] <= '9')
                ctl_path[at++] = pid_text[i];
        check(at > 3, "fchmod pid digits");
        for (const char* suffix = "/ctl"; *suffix; ++suffix)
            ctl_path[at++] = *suffix;
        ctl_path[at] = '\0';
        r9_stat before {};
        check(stat(ctl_path, &before) == 0, "fchmod ctl stat before");
        unsigned procmode = before.st_mode & 0777;
        fd = open(ctl_path, O_RDONLY | O_PATH);
        check(fd >= 3, "fchmod path-only open");
        errno = 0;
        check(fchmod(fd, 0600) == -1 && errno == EBADF, "fchmod path-only refused");
        check(close(fd) == 0, "fchmod path-only close");
        r9_stat after {};
        check(stat(ctl_path, &after) == 0 && (after.st_mode & 0777) == procmode,
              "fchmod path-only changed procmode");
        fd = open(ctl_path, O_RDONLY);
        check(fd >= 3 && close(fd) == 0, "fchmod closed setup");
        errno = 0;
        check(fchmod(fd, 0600) == -1 && errno == EBADF, "fchmod closed refused");
        fd = open(ctl_path, O_RDONLY);
        check(fd >= 3, "fchmod readonly open");
        check(fchmod(fd, 0640) == 0, "fchmod readonly allowed");
        check(stat(ctl_path, &after) == 0 && (after.st_mode & 0777) == 0640,
              "fchmod readonly procmode applied");
        check(fchmod(fd, procmode) == 0 && close(fd) == 0, "fchmod restore procmode");
        check(stat(ctl_path, &after) == 0 && (after.st_mode & 0777) == procmode,
              "fchmod procmode restored");
    }
    // r9_secure_random(NULL, 0) is a no-op, not UB.
    check(r9_secure_random(nullptr, 0) == 0, "secure random null zero");
    errno = 0;
    check(r9_secure_random(nullptr, 1) == -1 && errno == EINVAL,
          "secure random null nonzero");
    // Stdio descriptor reuse: O_APPEND set through
    // fcntl(fileno(stream)) dies with fclose, so the next
    // fopen reusing the number writes at its offset.
    {
        FILE* stream = fopen(path, "r+");
        check(stream != nullptr, "stdio reuse fopen");
        int stream_fd = fileno(stream);
        check(fcntl(stream_fd, F_SETFL, O_APPEND) == 0, "stdio reuse set append");
        check(fclose(stream) == 0, "stdio reuse fclose");
        stream = fopen(path, "r+");
        check(stream != nullptr && fileno(stream) == stream_fd, "stdio reuse same fd");
        check((fcntl(stream_fd, F_GETFL) & O_APPEND) == 0, "stdio reuse append forgotten");
        check(lseek(stream_fd, 0, SEEK_SET) == 0 && write(stream_fd, "S", 1) == 1,
              "stdio reuse write at offset");
        check(fclose(stream) == 0, "stdio reuse second fclose");
        // F_SETFL append governs fwrite, not only write():
        // seek to the start, set append through fcntl, and a
        // fwrite lands at the end.
        stream = fopen(path, "r+");
        check(stream != nullptr && fseek(stream, 0, SEEK_SET) == 0, "stdio append fopen");
        check(fcntl(fileno(stream), F_SETFL, O_APPEND) == 0, "stdio append setfl");
        check(fwrite("Z", 1, 1, stream) == 1, "stdio append fwrite");
        check(fcntl(fileno(stream), F_SETFL, 0) == 0, "stdio append clear");
        check(fclose(stream) == 0, "stdio append fclose");
        fd = open(path, O_RDONLY);
        check(fd >= 3 && read(fd, bytes, sizeof bytes) == 10 &&
                  memcmp(bytes, "Sentinel!Z", 10) == 0 && close(fd) == 0,
              "stdio fwrite appended under F_SETFL");
        // Restore the nine-byte sentinel for the tests below
        // (devenv refuses ftruncate, so recreate it).
        check(remove(path) == 0, "stdio append remove");
        fd = open(path, O_RDWR | O_CREAT, 0600);
        check(fd >= 3 && write(fd, "Sentinel!", 9) == 9 && close(fd) == 0,
              "stdio append restore");
        fd = open(path, O_RDONLY);
        check(fd >= 3 && read(fd, bytes, sizeof bytes) == 9 &&
                  memcmp(bytes, "Sentinel!", 9) == 0 && close(fd) == 0,
              "stdio reuse overwrote, not appended");
    }
    // A path-only descriptor dup2'd under a live FILE is
    // not open for I/O, whatever the stream's open-time
    // mode says: fread/fwrite/fseek/ftell and lseek all
    // refuse EBADF before any native transfer, the
    // destination bytes and the file
    // are untouched, and restoring the saved descriptor
    // makes the stream usable again. The sentinel here
    // is the nine-byte "Sentinel!" restored above.
    {
        FILE* stream = fopen(path, "r");
        check(stream != nullptr, "stdio path-only read fopen");
        int stream_fd = fileno(stream);
        int saved = dup(stream_fd);
        check(saved >= 3, "stdio path-only read save");
        int path_fd = open(path, O_RDONLY | O_PATH);
        check(path_fd >= 3, "stdio path-only read open");
        check(dup2(path_fd, stream_fd) == stream_fd, "stdio path-only read dup2");
        check(close(path_fd) == 0, "stdio path-only read close source");
        char buf[9];
        memset(buf, '?', sizeof buf);
        errno = 0;
        check(fread(buf, 1, sizeof buf, stream) == 0 && ferror(stream) && errno == EBADF,
              "stdio fread path-only refused");
        check(memcmp(buf, "?????????", 9) == 0, "stdio fread path-only touched buffer");
        errno = 0;
        check(fgetc(stream) == EOF && errno == EBADF, "stdio fgetc path-only refused");
        errno = 0;
        check(fseek(stream, 0, SEEK_SET) == -1 && errno == EBADF,
              "stdio fseek path-only refused");
        errno = 0;
        check(ftell(stream) == -1 && errno == EBADF, "stdio ftell path-only refused");
        errno = 0;
        check(lseek(stream_fd, 0, SEEK_SET) == -1 && errno == EBADF,
              "lseek path-only refused");
        errno = 0;
        check(lseek(stream_fd, 0, SEEK_END) == -1 && errno == EBADF,
              "lseek end path-only refused");
        check(dup2(saved, stream_fd) == stream_fd, "stdio path-only read restore");
        check(close(saved) == 0, "stdio path-only read close saved");
        clearerr(stream);
        check(fseek(stream, 0, SEEK_SET) == 0 &&
                  fread(buf, 1, sizeof buf, stream) == sizeof buf &&
                  memcmp(buf, "Sentinel!", 9) == 0,
              "stdio path-only read restored stream reads");
        check(fclose(stream) == 0, "stdio path-only read fclose");
    }
    {
        FILE* stream = fopen(path, "r+");
        check(stream != nullptr, "stdio path-only write fopen");
        int stream_fd = fileno(stream);
        int saved = dup(stream_fd);
        check(saved >= 3, "stdio path-only write save");
        // O_RDWR behind the flag: the access mode alone
        // would permit the write; only O_PATH refuses it.
        int path_fd = open(path, O_RDWR | O_PATH);
        check(path_fd >= 3, "stdio path-only write open");
        check(dup2(path_fd, stream_fd) == stream_fd, "stdio path-only write dup2");
        check(close(path_fd) == 0, "stdio path-only write close source");
        // Append cannot even be set on the path-only
        // descriptor: its status flags are immutable after
        // open (O_PATH|O_APPEND was refused there), so
        // F_SETFL refuses EBADF and the #d-derived flags
        // F_GETFL reports are unchanged.
        errno = 0;
        check(fcntl(stream_fd, F_SETFL, O_APPEND) == -1 && errno == EBADF,
              "stdio path-only write set append refused");
        check(fcntl(stream_fd, F_GETFL) == (O_RDWR | O_PATH),
              "stdio path-only flags unchanged");
        errno = 0;
        check(fwrite("X", 1, 1, stream) == 0 && ferror(stream) && errno == EBADF,
              "stdio fwrite path-only refused");
        errno = 0;
        check(fputc('X', stream) == EOF && errno == EBADF, "stdio fputc path-only refused");
        errno = 0;
        check(fseek(stream, 0, SEEK_SET) == -1 && errno == EBADF,
              "stdio fseek writable path-only refused");
        errno = 0;
        check(ftell(stream) == -1 && errno == EBADF, "stdio ftell writable path-only refused");
        check(dup2(saved, stream_fd) == stream_fd, "stdio path-only write restore");
        check(close(saved) == 0, "stdio path-only write close saved");
        clearerr(stream);
        check(fclose(stream) == 0, "stdio path-only write fclose");
        fd = open(path, O_RDONLY);
        check(fd >= 3 && read(fd, bytes, sizeof bytes) == 9 &&
                  memcmp(bytes, "Sentinel!", 9) == 0 && close(fd) == 0,
              "sentinel survives stdio path-only refusals");
    }
    // Full descriptor table: fcntl still answers for a valid
    // descriptor (no spare descriptor needed), F_SETFL
    // append and proven-nonblock both work, and an
    // O_NONBLOCK open taking the final slot succeeds.
    {
        int fillers[32];
        int filled = 0;
        for (;;) {
            int filler = open(path, O_RDONLY);
            if (filler < 0)
                break;
            check(filled < 32, "filler table bound");
            fillers[filled++] = filler;
        }
        check(filled > 0, "filled descriptor table");
        int valid = fillers[0];
        check((fcntl(valid, F_GETFL) & O_ACCMODE) == O_RDONLY, "getfl full table");
        check(fcntl(valid, F_SETFL, O_APPEND) == 0, "setfl append full table");
        check((fcntl(valid, F_GETFL) & O_APPEND) != 0, "getfl append full table");
        check(fcntl(valid, F_SETFL, O_NONBLOCK) == 0, "setfl nonblock full table");
        check((fcntl(valid, F_GETFL) & O_NONBLOCK) != 0, "getfl nonblock full table");
        check(fcntl(valid, F_SETFL, 0) == 0, "setfl clear full table");
        // Free one slot; the nonblocking open takes it, as
        // the final descriptor, and still succeeds.
        check(close(fillers[--filled]) == 0, "free final slot");
        fd = open(path, O_RDONLY | O_NONBLOCK);
        check(fd >= 3, "nonblock open final slot");
        check((fcntl(fd, F_GETFL) & (O_ACCMODE | O_NONBLOCK)) == O_NONBLOCK,
              "getfl nonblock final slot");
        check(close(fd) == 0, "nonblock final slot close");
        while (filled > 0)
            check(close(fillers[--filled]) == 0, "filler close");
    }
    // Append on a nonseekable descriptor: opening the
    // console O_APPEND and enabling append with F_SETFL both
    // succeed, and writes land without an EOF seek (the
    // console has no stat to seek by).
    fd = open("/dev/cons", O_WRONLY | O_APPEND);
    check(fd >= 3, "append console open");
    check(write(fd, "cabi: append console write ok\n", 30) == 30, "append console write");
    check(close(fd) == 0, "append console close");
    fd = open("/dev/cons", O_WRONLY);
    check(fd >= 3 && fcntl(fd, F_SETFL, O_APPEND) == 0, "append console setfl");
    check(write(fd, "cabi: append console setfl write ok\n", 36) == 36,
          "append console setfl write");
    check(close(fd) == 0, "append console setfl close");
    // Append on a pipe likewise: F_SETFL succeeds and the
    // write lands without a seek, read back whole.
    {
        int pipe_read = -1;
        int pipe_write = -1;
        check(r9_fd_test_pipe(&pipe_read, &pipe_write) == 0 && pipe_read >= 3 &&
                  pipe_write >= 3,
              "append pipe create");
        check(fcntl(pipe_write, F_SETFL, O_APPEND) == 0, "append pipe setfl");
        check(write(pipe_write, "pipe-append", 11) == 11, "append pipe write");
        char pipe_bytes[16] = {};
        check(read(pipe_read, pipe_bytes, sizeof pipe_bytes) == 11 &&
                  memcmp(pipe_bytes, "pipe-append", 11) == 0,
              "append pipe read back");
        check(close(pipe_read) == 0 && close(pipe_write) == 0, "append pipe close");
    }
    // Append where it cannot be atomic refuses before
    // touching anything: the boot tree at open (even with
    // O_CREAT over the existing file, and O_TRUNC), at
    // create of a missing name, and at F_SETFL. The boot
    // file's bytes survive every refusal.
    errno = 0;
    check(open("/bin/echo", O_WRONLY | O_APPEND | O_TRUNC) == -1 && errno == ENOSYS,
          "append truncating boot open refused");
    errno = 0;
    check(open("/bin/echo", O_WRONLY | O_CREAT | O_APPEND, 0600) == -1 && errno == ENOSYS,
          "append create over boot file refused");
    errno = 0;
    check(open("/bin/r9-append-created", O_WRONLY | O_CREAT | O_APPEND, 0600) == -1 &&
              errno == ENOSYS,
          "append create in boot tree refused");
    errno = 0;
    check(open("/bin/r9-append-created", O_RDONLY) == -1 && errno == ENOENT,
          "append refusal created nothing");
    fd = open("/bin/echo", O_RDWR);
    check(fd >= 3, "boot fd for append setfl");
    errno = 0;
    check(fcntl(fd, F_SETFL, O_APPEND) == -1 && errno == ENOSYS,
          "append setfl boot refused");
    check((fcntl(fd, F_GETFL) & O_APPEND) == 0, "append setfl refusal left flag clear");
    check(close(fd) == 0, "boot append fd close");
    // Concurrent appenders across processes: parent and
    // child each open the same /env file independently with
    // O_APPEND (fork shares the environment group, so it is
    // one file to both) and write fifty 16-byte records
    // each without synchronising. Kernel OAPPEND selects
    // the live end and writes under the device lock, so
    // every record lands whole exactly once; the old
    // user-space seek-to-end-then-write could select the
    // same end in both processes and lose records while
    // both writes reported success.
    {
        const char race_path[] = "/env/r9-cabi-append-race";
        remove(race_path);
        fd = open(race_path, O_RDWR | O_CREAT, 0600);
        check(fd >= 3 && write(fd, "base\n", 5) == 5 && close(fd) == 0,
              "append race base write");
        int parent_fd = open(race_path, O_WRONLY | O_APPEND);
        check(parent_fd >= 3 && (fcntl(parent_fd, F_GETFL) & O_APPEND) != 0,
              "append race parent open");
        auto write_records = [](int out, char who) {
            for (int i = 0; i < 50; ++i) {
                char record[16];
                memset(record, who, sizeof record);
                record[1] = static_cast<char>('0' + i / 10);
                record[2] = static_cast<char>('0' + i % 10);
                record[15] = '\n';
                check(write(out, record, sizeof record) == 16, "append race record write");
            }
        };
        int race_pid = r9_fd_test_fork();
        check(race_pid >= 0, "append race fork");
        if (race_pid == 0) {
            int child_fd = open(race_path, O_WRONLY | O_APPEND);
            check(child_fd >= 3, "append race child open");
            write_records(child_fd, 'c');
            check(close(child_fd) == 0, "append race child close");
            r9_fd_test_exit();
        }
        write_records(parent_fd, 'p');
        check(close(parent_fd) == 0, "append race parent close");
        check(r9_fd_test_wait(race_pid), "append race child did not complete");
        fd = open(race_path, O_RDONLY);
        static char whole[2048];
        int total = 0;
        for (;;) {
            int n = read(fd, whole + total, sizeof whole - total);
            check(n >= 0, "append race read back");
            if (n == 0)
                break;
            total += n;
        }
        check(close(fd) == 0, "append race read close");
        check(total == 5 + 100 * 16 && memcmp(whole, "base\n", 5) == 0,
              "append race total length");
        bool seen_child[50] = {};
        bool seen_parent[50] = {};
        for (int at = 5; at + 16 <= total; at += 16) {
            char who = whole[at];
            check((who == 'c' || who == 'p') && whole[at + 15] == '\n',
                  "append race record shape");
            int index = (whole[at + 1] - '0') * 10 + (whole[at + 2] - '0');
            check(index >= 0 && index < 50, "append race record index");
            for (int i = 3; i < 15; ++i)
                check(whole[at + i] == who, "append race record torn");
            bool* seen = who == 'c' ? seen_child : seen_parent;
            check(!seen[index], "append race record duplicated");
            seen[index] = true;
        }
        for (int i = 0; i < 50; ++i)
            check(seen_child[i] && seen_parent[i], "append race record lost");
        check(remove(race_path) == 0, "append race cleanup");
        check(puts("cabi: append atomic across processes ok") >= 0, "append race marker");
    }
    // Bounded indivisible append: a valid append past the
    // 256-byte chunk lands whole in one device call, and an
    // append past the environment bound (16300) is refused
    // whole (EFBIG) before the kernel reserves or copies a
    // buffer of the caller's chosen length, leaving bytes
    // and offset exactly as they were.
    {
        const char big_path[] = "/env/r9-cabi-append-big";
        remove(big_path);
        fd = open(big_path, O_RDWR | O_CREAT, 0600);
        check(fd >= 3 && write(fd, "base", 4) == 4 && close(fd) == 0,
              "append big base write");
        fd = open(big_path, O_WRONLY | O_APPEND);
        check(fd >= 3, "append big open");
        static char chunk[300];
        memset(chunk, 'z', sizeof chunk);
        check(write(fd, chunk, sizeof chunk) == 300, "append past chunk whole");
        check(lseek(fd, 0, SEEK_CUR) == 304, "append big offset at new end");
        static char oversized[16301];
        memset(oversized, 'y', sizeof oversized);
        errno = 0;
        check(write(fd, oversized, sizeof oversized) == -1 && errno == EFBIG,
              "oversized append refused");
        check(lseek(fd, 0, SEEK_CUR) == 304, "oversized append left offset intact");
        check(close(fd) == 0, "append big close");
        fd = open(big_path, O_RDONLY);
        static char whole[512];
        check(fd >= 3 && read(fd, whole, sizeof whole) == 304 &&
                  memcmp(whole, "base", 4) == 0,
              "oversized append left bytes intact");
        for (int i = 4; i < 304; ++i)
            check(whole[i] == 'z', "append big bytes whole");
        check(close(fd) == 0 && remove(big_path) == 0, "append big cleanup");
    }
    // Create-with-CLOEXEC then exec: the child creates a new
    // file O_CLOEXEC (the creation path that used to drop
    // OCEXEC), opens the sentinel without it as a control, and
    // execs cabismoke in cloexec-check mode, which proves the
    // created descriptor is closed and the control survived.
    const char created[] = "/env/r9-cabi-fd-cloexec";
    remove(created);
    int pid = r9_fd_test_fork();
    check(pid >= 0, "fd fork");
    if (pid == 0) {
        int cloexec_fd = open(created, O_RDWR | O_CREAT | O_CLOEXEC, 0600);
        int control_fd = open(path, O_RDONLY);
        check(cloexec_fd >= 3 && control_fd >= 3 && cloexec_fd != control_fd,
              "child create cloexec and control");
        // F_GETFD reports the kernel close-on-exec state, and
        // dup/dup2 of the cloexec descriptor refuse ENOSYS
        // rather than create a duplicate that would also
        // close on exec; the dup2 target is untouched. The
        // exec below then proves the original still closes
        // and the control still survives.
        check(fcntl(cloexec_fd, F_GETFD) == FD_CLOEXEC, "getfd cloexec set");
        check(fcntl(control_fd, F_GETFD) == 0, "getfd control clear");
        errno = 0;
        check(dup(cloexec_fd) == -1 && errno == ENOSYS, "dup cloexec refused");
        errno = 0;
        check(dup2(cloexec_fd, control_fd) == -1 && errno == ENOSYS,
              "dup2 cloexec refused");
        check(lseek(control_fd, 0, SEEK_CUR) >= 0, "dup2 refusal left target intact");
        r9_fd_test_exec_cloexec(cloexec_fd, control_fd);
        fail("cloexec child exec returned");
    }
    check(r9_fd_test_wait(pid), "cloexec child did not complete exec");
    // pipe2(O_CLOEXEC|O_NONBLOCK) then exec (#364): the child
    // creates a marked pipe and a plain control pipe through
    // r9_pipe_mode — the primitive Core::System::pipe2 is
    // built on, whose flags the kernel applies to both
    // channels before publishing either descriptor — and
    // execs cabismoke in pipe-cloexec-check mode, which proves
    // both marked ends closed at the exec boundary and both
    // plain ends survived and still carry data. Flag state
    // alone (F_GETFD below) would not prove close-on-exec.
    pid = r9_fd_test_fork();
    check(pid >= 0, "pipe cloexec fork");
    if (pid == 0) {
        int cloexec_read = -1, cloexec_write = -1;
        int plain_read = -1, plain_write = -1;
        check(r9_pipe_mode(&cloexec_read, &cloexec_write, O_CLOEXEC | O_NONBLOCK) == 0,
              "child pipe2 cloexec create");
        check(r9_pipe_mode(&plain_read, &plain_write, 0) == 0,
              "child plain pipe create");
        check(cloexec_read >= 3 && cloexec_write >= 3 && plain_read >= 3
                  && plain_write >= 3,
              "child pipe descriptors");
        check(fcntl(cloexec_read, F_GETFD) == FD_CLOEXEC
                  && fcntl(cloexec_write, F_GETFD) == FD_CLOEXEC,
              "pipe2 cloexec on both ends");
        check((fcntl(cloexec_read, F_GETFL) & O_NONBLOCK) != 0
                  && (fcntl(cloexec_write, F_GETFL) & O_NONBLOCK) != 0,
              "pipe2 nonblock on both ends");
        check(fcntl(plain_read, F_GETFD) == 0 && fcntl(plain_write, F_GETFD) == 0
                  && (fcntl(plain_read, F_GETFL) & O_NONBLOCK) == 0
                  && (fcntl(plain_write, F_GETFL) & O_NONBLOCK) == 0,
              "plain pipe unflagged");
        r9_fd_test_exec_pipe_cloexec(cloexec_read, cloexec_write, plain_read, plain_write);
        fail("pipe cloexec child exec returned");
    }
    check(r9_fd_test_wait(pid), "pipe cloexec child did not complete exec");
    check(remove(created) == 0 && remove(path) == 0, "fd flags cleanup");
    check(puts("cabi: fd open flags ok") >= 0, "fd flags marker");
}

void env_test() {
    const char name[] = "r9-cabi-env";
    const char path[] = "/env/r9-cabi-env";
    remove(path);
    check(getenv(name) == nullptr, "getenv missing");
    check(setenv(name, "value", 0) == 0 && strcmp(getenv(name), "value") == 0,
          "setenv create and native read");
    FILE* f = fopen(path, "r");
    char bytes[8];
    check(f && fread(bytes, 1, sizeof bytes, f) == 5 &&
          memcmp(bytes, "value", 5) == 0 && fclose(f) == 0,
          "setenv backed by /env file");
    check(setenv(name, "ignored", 0) == 0 && strcmp(getenv(name), "value") == 0,
          "setenv no overwrite");
    check(setenv(name, "x", 1) == 0 && strcmp(getenv(name), "x") == 0,
          "setenv overwrite truncates");
    check(setenv(name, getenv(name), 1) == 0 && strcmp(getenv(name), "x") == 0,
          "setenv value from getenv");
    check(setenv(name, "", 1) == 0 && getenv(name) && getenv(name)[0] == 0,
          "empty value differs from unset");
    f = fopen(path, "w");
    const char list[] = {'a', 0, 'b', 0};
    check(f && fwrite(list, 1, sizeof list, f) == sizeof list && fclose(f) == 0 &&
          strcmp(getenv(name), "a b") == 0, "Plan 9 NUL-separated environment list");
    const char* invalid_names[] = {"", ".", "..", "a/b", "a=b"};
    for (const char* invalid : invalid_names) {
        check(setenv(invalid, "x", 1) == -1 && errno == EINVAL &&
              getenv(invalid) == nullptr, "reject invalid environment name");
    }
    check(remove(path) == 0 && getenv(name) == nullptr, "getenv reflects removal");
    check(puts("cabi: native environment ok") >= 0, "environment smoke marker");
}

// Force real loads/stores, including an over-aligned .tbss object.
thread_local volatile unsigned tls_data = 0x12345678;
alignas(128) thread_local volatile unsigned tls_zero;
__thread volatile unsigned tls_second_data = 0x87654321;

void check_tls_initial() {
    check(tls_data == 0x12345678 && tls_zero == 0 && tls_second_data == 0x87654321,
          "static TLS template or zero fill");
    check(reinterpret_cast<__UINTPTR_TYPE__>(&tls_zero) % 128 == 0, "static TLS alignment");
}

void tls_test() {
    check_tls_initial();
    tls_data = 31;
    tls_zero = 41;
    tls_second_data = 51;
    check(r9_tls_test_exec(false) == -1 && tls_data == 31 && tls_zero == 41 && tls_second_data == 51,
          "failed exec preserves static TLS");
    int pid = r9_tls_test_fork();
    check(pid >= 0, "TLS fork");
    if (pid == 0) {
        check(tls_data == 31 && tls_zero == 41 && tls_second_data == 51, "fork TLS inheritance");
        tls_data = 61;
        tls_zero = 71;
        tls_second_data = 81;
        check(tls_data == 61 && tls_zero == 71 && tls_second_data == 81, "child TLS writes");
        r9_tls_test_exec(true);
        fail("TLS child exec returned");
    }
    check(r9_tls_test_wait(pid), "TLS child did not complete exec");
    check(tls_data == 31 && tls_zero == 41 && tls_second_data == 51, "fork private TLS");
    check(puts("cabi: static TLS fork and exec ok") >= 0, "static TLS marker");
}

// Pthread/wait-queue regression (#309 review). This program's main
// TP is its static ELF TLS block — a foreign TP for the pthread
// ABI — so it can prove both halves: a foreign (here deliberately
// unmapped) TP is never dereferenced for errno and pthread_create
// from it fails ENOSYS, and once TP is cleared so the main TCB
// installs, joined/detached pthreads (RFNOWAIT) leave the ordinary
// fork/await queue to the real child: wait gets that child, and a
// further wait finds nothing instead of a pthread pid/status.
// Nothing in here may touch thread_local storage while TP is not
// the ELF TLS block.
volatile int thread_wait_detached_done = 0;
int key_exit_pipe_write = -1;

void key_exit_destructor(void*)
{
    // Report through the pipe: the parent proves the destructor
    // ran in the child before it exited.
    if (key_exit_pipe_write >= 0) {
        ssize_t written = write(key_exit_pipe_write, "K", 1);
        (void)written;
    }
}

void* thread_wait_worker(void*)
{
    return reinterpret_cast<void*>(static_cast<__UINTPTR_TYPE__>(7));
}

void* thread_wait_detached(void*)
{
    thread_wait_detached_done = 1;
    return nullptr;
}

void thread_wait_test()
{
    // Main-thread key destructors before any pthread_create
    // (Dot #309 re-review): with TP cleared, setspecific falls
    // back to the main TCB, so pthread_exit from that state must
    // still run the destructor. A forked child proves it without
    // exiting this program: the destructor writes to a pipe.
    {
        int pipe_read = -1;
        check(r9_fd_test_pipe(&pipe_read, &key_exit_pipe_write) == 0,
            "key-exit pipe failed");
        int child = r9_tls_test_fork();
        check(child >= 0, "key-exit fork failed");
        if (child == 0) {
            __asm__ volatile("msr tpidr_el0, %0" ::"r"(static_cast<__UINTPTR_TYPE__>(0)) : "memory");
            pthread_key_t key = 0;
            if (pthread_key_create(&key, key_exit_destructor) != 0
                || pthread_setspecific(key, reinterpret_cast<void*>(
                       static_cast<__UINTPTR_TYPE__>(1))) != 0)
                r9_tls_test_exit();
            pthread_exit(nullptr);
        }
        close(key_exit_pipe_write);
        key_exit_pipe_write = -1;
        check(r9_tls_test_wait(child), "key-exit child did not exit cleanly");
        char report = 0;
        check(read(pipe_read, &report, 1) == 1 && report == 'K',
            "main key destructor did not run on pthread_exit before first create");
        close(pipe_read);
    }
    __UINTPTR_TYPE__ elf_tp = 0;
    __asm__ volatile("mrs %0, tpidr_el0" : "=r"(elf_tp));
    check(elf_tp != 0, "ELF TLS TP not installed");
    // Foreign, unmapped TP: errno must fall back without probing
    // the pointer (a dereference would fault), and creating a
    // thread from here is unsupported, not main-thread identity.
    __asm__ volatile("msr tpidr_el0, %0" ::"r"(static_cast<__UINTPTR_TYPE__>(0xdead0000)) : "memory");
    errno = 1234;
    check(errno == 1234, "foreign TP errno fallback");
    pthread_t thread = 0;
    check(pthread_create(&thread, nullptr, thread_wait_worker, nullptr) == ENOSYS,
        "pthread_create from foreign TP not ENOSYS");
    // Clear TP so pthread_create installs the main TCB, preserving
    // the errno set through the static fallback.
    __asm__ volatile("msr tpidr_el0, %0" ::"r"(static_cast<__UINTPTR_TYPE__>(0)) : "memory");
    for (int i = 0; i < 4; ++i) {
        check(pthread_create(&thread, nullptr, thread_wait_worker, nullptr) == 0,
            "pthread_create for wait-queue test failed");
        void* result = nullptr;
        check(pthread_join(thread, &result) == 0
                && reinterpret_cast<__UINTPTR_TYPE__>(result) == 7,
            "pthread_join for wait-queue test failed");
    }
    check(errno == 1234, "main errno not preserved across TCB install");
    pthread_attr_t attr;
    check(pthread_attr_init(&attr) == 0, "wait-queue attr_init failed");
    check(pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED) == 0,
        "wait-queue setdetachstate failed");
    check(pthread_create(&thread, &attr, thread_wait_detached, nullptr) == 0,
        "detached pthread_create for wait-queue test failed");
    check(pthread_attr_destroy(&attr) == 0, "wait-queue attr_destroy failed");
    for (int attempt = 0; attempt < 200 && !thread_wait_detached_done; ++attempt)
        usleep(1000);
    check(thread_wait_detached_done, "detached thread did not run");
    // An ordinary fork/await after the joins/detach gets the real
    // child. Copy-fork may fail EINUSE while a thread sibling
    // still shares the address space; retry briefly.
    int pid = -1;
    for (int attempt = 0; attempt < 200 && pid < 0; ++attempt) {
        pid = r9_tls_test_fork();
        if (pid < 0)
            usleep(1000);
    }
    check(pid >= 0, "fork after pthread joins failed");
    if (pid == 0)
        r9_tls_test_exit();
    check(r9_tls_test_wait(pid), "wait after pthread joins did not get the real child");
    check(r9_tls_test_wait_none(), "pthread exit leaked into the wait queue");
    // Restore the ELF TLS TP for the rest of the smoke.
    __asm__ volatile("msr tpidr_el0, %0" ::"r"(elf_tp) : "memory");
    errno = 0;
    check(puts("cabi: foreign TP refused, pthread exits leave wait queue to real children ok") >= 0,
        "pthread wait-queue marker");
}

int order[8] = {};
int order_n = 0;
int dso_a, dso_b;
bool compiler_ctor_ran = false;
bool manual_callbacks_done = false;

// An actual nontrivial global object compiled with the production
// C++ ABI. exit(), not just the returning-main fini hook, must invoke
// the compiler-registered destructor after the later C callbacks.
struct ExitGlobal {
    ExitGlobal() { check_tls_initial(); compiler_ctor_ran = true; }
    ~ExitGlobal() {
        check(compiler_ctor_ran && manual_callbacks_done && order_n == 4,
              "explicit exit did not compose with compiler destructor");
        check(puts("cabi: explicit exit compiler destructor ok") >= 0,
              "compiler destructor marker");
    }
};
ExitGlobal exit_global;
void record(int value) { check(order_n < 8, "exit callback overflow"); order[order_n++] = value; }
void last_exit() {
    check(order_n == 4 && order[0] == 11 && order[1] == 33 &&
          order[2] == 44 && order[3] == 22, "shared exit LIFO and DSO order");
    manual_callbacks_done = true;
    check(puts("cabi: shared C/C++ exit registry ok") >= 0, "exit registry smoke marker");
}
void c_exit() { record(22); }
void registered_during_exit() { record(44); }
void cxx_exit(void* arg) {
    record(*static_cast<int*>(arg));
    if (*static_cast<int*>(arg) == 33)
        check(atexit(registered_during_exit) == 0, "register while finalizing");
}
void exit_test() {
    static int first = 11, second = 33;
    check(atexit(last_exit) == 0 && __cxa_atexit(cxx_exit, &first, &dso_a) == 0 &&
          atexit(c_exit) == 0 && __cxa_atexit(cxx_exit, &second, &dso_b) == 0,
          "mixed exit registration");
    __cxa_finalize(&dso_a);
    __cxa_finalize(&dso_a);
    check(order_n == 1 && order[0] == 11, "selective DSO exactly once");
    exit(EXIT_SUCCESS);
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
    check(compiler_ctor_ran && !manual_callbacks_done, "production C++ constructor");
    if (argc == 2 && strcmp(argv[1], "nonblock-mount") == 0) {
        // Run after exportfs is mounted over /bin (xtask serve
        // smoke): the served stat claims the boot tree's '/',
        // but the channel is a mount, so O_NONBLOCK must refuse
        // on the kernel device letter, while a plain open of
        // the same file works.
        errno = 0;
        check(open("/bin/echo", O_RDONLY | O_NONBLOCK) == -1 && errno == ENOSYS,
              "nonblock mounted file accepted on server metadata");
        // The truncating combination refuses before touching
        // the mounted file, and a nonblocking create in the
        // mounted tree refuses before creating anything: the
        // kernel will not cross into the mount for ONONBLOCK,
        // whatever regular-file metadata the server claims.
        errno = 0;
        check(open("/bin/echo", O_WRONLY | O_TRUNC | O_NONBLOCK) == -1 && errno == ENOSYS,
              "nonblock truncating mounted open accepted");
        errno = 0;
        check(open("/bin/r9-nonblock-created", O_RDWR | O_CREAT | O_NONBLOCK, 0600) == -1 &&
                  errno == ENOSYS,
              "nonblock create in mounted tree accepted");
        errno = 0;
        check(open("/bin/r9-nonblock-created", O_RDONLY) == -1 && errno == ENOENT,
              "nonblock refusal created a file");
        // Append refuses the same way: a mounted tree's
        // server cannot select-and-write atomically, so
        // O_APPEND (truncating or creating) and F_SETFL
        // append on a mounted descriptor are ENOSYS before
        // anything is touched, whatever metadata is claimed.
        errno = 0;
        check(open("/bin/echo", O_WRONLY | O_TRUNC | O_APPEND) == -1 && errno == ENOSYS,
              "append truncating mounted open accepted");
        errno = 0;
        check(open("/bin/r9-append-created", O_RDWR | O_CREAT | O_APPEND, 0600) == -1 &&
                  errno == ENOSYS,
              "append create in mounted tree accepted");
        errno = 0;
        check(open("/bin/r9-append-created", O_RDONLY) == -1 && errno == ENOENT,
              "append refusal created a file");
        int fd = open("/bin/echo", O_RDONLY);
        check(fd >= 3, "mounted fd for append setfl");
        errno = 0;
        check(fcntl(fd, F_SETFL, O_APPEND) == -1 && errno == ENOSYS,
              "append setfl mounted accepted");
        check((fcntl(fd, F_GETFL) & O_APPEND) == 0, "append setfl refusal left flag clear");
        // fopen append refuses the same way, ENOSYS as it
        // happened: the decision rests on the failed open's
        // own error, with no stat probe re-entering the
        // mounted server the kernel refused to cross into
        // (a stat here would be an RPC that can rendezvous),
        // and a missing mounted name is not created either.
        errno = 0;
        check(fopen("/bin/echo", "a") == nullptr && errno == ENOSYS,
              "fopen append mounted accepted");
        errno = 0;
        check(fopen("/bin/echo", "a+") == nullptr && errno == ENOSYS,
              "fopen append-update mounted accepted");
        errno = 0;
        check(fopen("/bin/r9-append-created", "a") == nullptr && errno == ENOSYS,
              "fopen append create in mounted tree accepted");
        errno = 0;
        check(open("/bin/r9-append-created", O_RDONLY) == -1 && errno == ENOENT,
              "fopen append refusal created a file");
        char magic[4] = {};
        check(read(fd, magic, sizeof magic) == 4 &&
                  magic[0] == 0x7f && magic[1] == 'E' && close(fd) == 0,
              "mounted file intact after refusals");
        check(puts("cabi: nonblock mount refused ok") >= 0, "nonblock mount marker");
        _Exit(0);
    }
    if (argc == 4 && strcmp(argv[1], "cloexec-check") == 0) {
        auto parse_fd = [](const char* text) {
            int value = 0;
            for (; *text >= '0' && *text <= '9'; ++text)
                value = value * 10 + (*text - '0');
            return *text == '\0' ? value : -1;
        };
        int cloexec_fd = parse_fd(argv[2]);
        int control_fd = parse_fd(argv[3]);
        errno = 0;
        check(cloexec_fd >= 3 && lseek(cloexec_fd, 0, SEEK_CUR) == -1 && errno == EBADF,
              "created O_CLOEXEC descriptor survived exec");
        check(control_fd >= 3 && lseek(control_fd, 0, SEEK_CUR) >= 0,
              "control descriptor closed by exec");
        check(puts("cabi: create CLOEXEC closed on exec ok") >= 0, "cloexec marker");
        r9_fd_test_exit();
    }
    if (argc == 6 && strcmp(argv[1], "pipe-cloexec-check") == 0) {
        auto parse_fd = [](const char* text) {
            int value = 0;
            for (; *text >= '0' && *text <= '9'; ++text)
                value = value * 10 + (*text - '0');
            return *text == '\0' ? value : -1;
        };
        int cloexec_read = parse_fd(argv[2]);
        int cloexec_write = parse_fd(argv[3]);
        int plain_read = parse_fd(argv[4]);
        int plain_write = parse_fd(argv[5]);
        // Both ends created O_CLOEXEC are gone after exec...
        errno = 0;
        check(cloexec_read >= 3 && fcntl(cloexec_read, F_GETFD) == -1 && errno == EBADF,
              "pipe2 cloexec read end survived exec");
        errno = 0;
        check(cloexec_write >= 3 && fcntl(cloexec_write, F_GETFD) == -1 && errno == EBADF,
              "pipe2 cloexec write end survived exec");
        // ...and both plain control ends survived, still one
        // working pipe: a byte written to one is read from
        // the other.
        check(plain_read >= 3 && plain_write >= 3
                  && fcntl(plain_read, F_GETFD) == 0
                  && fcntl(plain_write, F_GETFD) == 0,
              "plain pipe end closed by exec");
        char byte = 0;
        check(write(plain_write, "x", 1) == 1 && read(plain_read, &byte, 1) == 1
                  && byte == 'x',
              "plain pipe does not carry data after exec");
        check(puts("cabi: pipe2 CLOEXEC closed on exec, plain pipe survived ok") >= 0,
              "pipe cloexec marker");
        r9_fd_test_exit();
    }
    if (argc == 2 && strcmp(argv[1], "tls-reset") == 0) {
        check_tls_initial();
        check(puts("cabi: static TLS exec reset ok") >= 0, "TLS reset marker");
        r9_tls_test_exit();
    }
    tls_test();
    thread_wait_test();
    heap_test();
    file_stdio_test();
    fd_flags_test();
    env_test();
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
    // Native C string and integer conversion prerequisite for Skia/SkSL.
    char copy[8];
    memset(copy, 0xA5, sizeof copy);
    check(strcpy(copy, "abc") == copy && strcmp(copy, "abc") == 0
              && static_cast<unsigned char>(copy[4]) == 0xA5,
          "strcpy terminator and untouched tail");
    check(strcpy(copy, "") == copy && copy[0] == 0 && copy[1] == 'b',
          "strcpy empty string");
    check(strspn("abcabc!", "abc") == 6 && strspn("abc", "") == 0
              && strspn("\xff\x80!", "\x80\xff") == 2 && strspn("", "abc") == 0,
          "strspn C byte membership");
    check(strcspn("abcabc!", "!") == 6 && strcspn("abc", "") == 3
              && strcspn("a\xff", "\xff") == 1 && strcspn("", "abc") == 0,
          "strcspn C byte membership");
    char* end = nullptr;
    const char prefixed[] = " \v\t-0XfF!";
    errno = EIO;
    check(strtoull(prefixed, &end, 0) == 0ULL - 255
              && end == prefixed + sizeof prefixed - 2 && *end == '!' && errno == EIO,
          "strtoull C whitespace sign and hex prefix");
    const char octal[] = "0778";
    check(strtoull(octal, &end, 0) == 63 && end == octal + 3 && *end == '8',
          "strtoull base zero octal");
    const char incomplete[] = "0x";
    check(strtoull(incomplete, &end, 16) == 0 && end == incomplete + 1,
          "strtoull incomplete prefix");
    const char no_digits[] = "  -z";
    check(strtoull(no_digits, &end, 10) == 0 && end == no_digits && errno == EIO,
          "strtoull no conversion keeps end and errno");
    check(strtoull("zZ", nullptr, 36) == 1295 && errno == EIO,
          "strtoull upper radix null end");
    const char max[] = "18446744073709551615";
    errno = 0;
    check(strtoull(max, &end, 10) == ~0ULL && *end == 0 && errno == 0,
          "strtoull exact maximum");
    const char overflow[] = "-18446744073709551616000!";
    check(strtoull(overflow, &end, 10) == ~0ULL && *end == '!' && errno == ERANGE
              && strcmp(strerror(errno), "Range error") == 0,
          "strtoull overflow consumes full subject and saturates");
    check(strtoull(max, &end, 1) == 0 && end == max && errno == EINVAL,
          "strtoull unsupported base");
    // HarfBuzz uses bounded string copies, substring search and signed
    // decimal/radix parsing. Check both truncation and NUL padding.
    memset(copy, 0xA5, sizeof copy);
    const char unclosed[] = {'a', 'b', 'c'};
    check(strncpy(copy, unclosed, sizeof unclosed) == copy
              && memcmp(copy, unclosed, sizeof unclosed) == 0
              && static_cast<unsigned char>(copy[3]) == 0xA5,
          "strncpy bounded source without terminator");
    check(strncpy(copy, "x", 5) == copy && copy[0] == 'x'
              && copy[1] == 0 && copy[2] == 0 && copy[3] == 0 && copy[4] == 0
              && static_cast<unsigned char>(copy[5]) == 0xA5,
          "strncpy NUL padding and untouched tail");
    check(strncpy(copy, "z", 0) == copy && copy[0] == 'x',
          "strncpy zero count");
    const char hay[] = "ababac";
    check(strstr(hay, "abac") == hay + 2 && strstr(hay, "") == hay
              && strstr(hay, "acab") == nullptr && strstr("", "x") == nullptr,
          "strstr overlap, empty and absent");
    const char signed_min[] = "-9223372036854775808!";
    const char signed_max[] = "9223372036854775807!";
    const char signed_underflow[] = "-922337203685477580900!";
    const char signed_overflow[] = "922337203685477580800!";
    errno = EIO;
    check(strtol(signed_min, &end, 10) == (-__LONG_MAX__ - 1) && *end == '!'
              && errno == EIO && strtol(signed_max, &end, 10) == __LONG_MAX__
              && *end == '!' && errno == EIO,
          "strtol exact signed bounds preserve errno");
    check(strtol(signed_underflow, &end, 10) == (-__LONG_MAX__ - 1)
              && *end == '!' && errno == ERANGE,
          "strtol underflow consumes complete subject");
    errno = 0;
    check(strtol(signed_overflow, &end, 10) == __LONG_MAX__
              && *end == '!' && errno == ERANGE,
          "strtol overflow consumes complete subject");
    errno = EIO;
    check(strtol(prefixed, &end, 0) == -255 && *end == '!' && errno == EIO
              && strtol(no_digits, &end, 10) == 0 && end == no_digits && errno == EIO,
          "strtol sign, radix, no conversion");
    check(strtoul(max, &end, 10) == ~0UL && *end == 0 && errno == EIO
              && strtoul("-1", nullptr, 10) == ~0UL && errno == EIO,
          "strtoul LP64 boundary and signed subject");
    check(strtol(max, &end, 1) == 0 && end == max && errno == EINVAL,
          "strtol invalid radix");
    errno = EIO;
    check(atoi(" \t-123x") == -123 && atoi("+42") == 42
              && atoi("-2147483648") == (-__INT_MAX__ - 1) && atoi("x") == 0
              && errno == EIO,
          "atoi decimal valid int range");
    // Genuine native C ABI calls; volatile inputs prevent constant folding.
    volatile double dx = 1.0 + 0x1p-27, dy = 1.0 - 0x1p-27;
    volatile float fx = 1.0f + 0x1p-13f, fy = 1.0f - 0x1p-13f;
    check(fma(dx, dy, -1.0) == -0x1p-54 && fmaf(fx, fy, -1.0f) == -0x1p-26f,
          "fma fused single rounding");
    volatile double round_half = 2.5;
    volatile float round_negative = -3.5f;
    check(lrint(round_half) == 2 && lrintf(round_negative) == -4,
          "lrint ties even");
    errno = 0;
    volatile double invalid_round = INFINITY;
    check(lrint(invalid_round) == (-__LONG_MAX__ - 1) && errno == EDOM &&
          strcmp(strerror(errno), "Domain error") == 0, "lrint invalid");
    errno = 0;
    volatile float invalid_float = NAN;
    check(lrintf(invalid_float) == (-__LONG_MAX__ - 1) && errno == EDOM, "lrintf invalid");
    volatile int dividend = -17, divisor = 5;
    const div_t quotient = div(dividend, divisor);
    const ldiv_t long_quotient = ldiv(dividend, -divisor);
    const lldiv_t wide_quotient = lldiv(17, -divisor);
    check(quotient.quot == -3 && quotient.rem == -2 &&
          long_quotient.quot == 3 && long_quotient.rem == -2 &&
          wide_quotient.quot == -3 && wide_quotient.rem == 2,
          "native div/ldiv/lldiv quotient and remainder");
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
    exit_test();
}
