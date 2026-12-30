/* SPDX-License-Identifier: MIT
 * r9 shim (#179): fcntl.h subset for pinned upstream LibCore,
 * mirroring cabi/include/fcntl.h (this copy wins on akhello's
 * include path). O_* values are the usual Linux numbers; r9-cabi
 * (fd.rs) translates them to Plan 9 open modes. O_CREAT|O_EXCL
 * is ENOSYS (no atomic create-exclusive primitive yet) and
 * O_NONBLOCK is accepted only where I/O cannot block or on
 * pipes (EAGAIN, #184), ENOSYS for other devices; O_NOFOLLOW
 * is a no-op (Plan 9 namespaces have no
 * symlinks to follow). See provenance/GAPS.md. */
#ifndef R9_LIBCORE_SHIM_FCNTL_H
#define R9_LIBCORE_SHIM_FCNTL_H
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
#define F_GETFL 3
#define F_SETFL 4
#define F_GETFD 1
#define F_SETFD 2
#define FD_CLOEXEC 1
#ifdef __cplusplus
extern "C" {
#endif
/* Implemented in r9-cabi (fd.rs) over Plan 9 open/create. The mode
 * argument is read only with O_CREAT, as POSIX requires. */
int open(const char*, int, ...);
int fcntl(int, int, ...);
#ifdef __cplusplus
}
#endif
#endif
