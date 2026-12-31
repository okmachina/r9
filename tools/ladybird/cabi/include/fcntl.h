/* SPDX-License-Identifier: MIT
 * r9 C ABI fcntl.h subset (#179): the POSIX-shaped open/fcntl
 * surface r9-cabi (user/cabi/src/fd.rs) implements over Plan 9
 * open/create. O_* values are the usual Linux numbers, matching
 * libcore_shim/fcntl.h. Semantics Plan 9 cannot honour fail
 * honestly: O_CREAT|O_EXCL is ENOSYS (no atomic create-exclusive
 * primitive yet), and O_NONBLOCK is accepted only on the
 * kernel's seekable regular trees (boot, /env — verified by
 * kernel device letter, not stat metadata) and on pipes
 * (EAGAIN instead of waiting, #184), ENOSYS for other devices
 * whose I/O may block and for mounted trees. O_PATH and
 * O_NONBLOCK are kernel channel flags (OPATH/ONONBLOCK),
 * shared by dup aliases and read back from #d metadata, so
 * mixed native/C descriptor reuse cannot stale them (#254);
 * an O_PATH open of #d/<fd> is ENOSYS. F_GETFD reports the
 * kernel close-on-exec bit; F_SETFD toggles the channel's
 * OCEXEC through fdctl (#364), shared by dup aliases.
 * O_NOFOLLOW is a no-op (Plan 9 namespaces
 * have no symlinks). */
#ifndef R9_CABI_FCNTL_H
#define R9_CABI_FCNTL_H
#include <sys/types.h>
#define O_RDONLY 0
#define O_WRONLY 1
#define O_RDWR 2
#define O_ACCMODE 3
#define O_CREAT 0100
#define O_EXCL 0200
#define O_TRUNC 01000
#define O_APPEND 02000
#define O_NONBLOCK 04000
#define O_DIRECTORY 0200000
#define O_NOFOLLOW 0400000
#define O_CLOEXEC 02000000
#define O_PATH 010000000
#define AT_FDCWD (-100)
#define AT_SYMLINK_NOFOLLOW 0x100
#define F_GETFD 1
#define F_SETFD 2
#define F_GETFL 3
#define F_SETFL 4
#define FD_CLOEXEC 1
#ifdef __cplusplus
extern "C" {
#endif
/* Implemented in r9-cabi (fd.rs). The mode argument is read only
 * with O_CREAT, as POSIX requires. */
int open(const char*, int, ...);
int fcntl(int, int, ...);
#ifdef __cplusplus
}
#endif
#endif
