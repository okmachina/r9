/* SPDX-License-Identifier: MIT
 * Only the page-size query used by AK/Platform.h. */
#ifndef R9_CABI_UNISTD_H
#define R9_CABI_UNISTD_H
#define _SC_PAGESIZE 1
#include <stddef.h>
typedef long ssize_t;
#define _SC_PAGE_SIZE _SC_PAGESIZE
#ifdef __cplusplus
extern "C" {
#endif
long sysconf(int);
/* #170, for AK/Format.cpp: pid from #c/pid (Plan 9 way,
 * implemented in ak_shim.cpp); standard fd numbers. */
#define STDIN_FILENO 0
#define STDOUT_FILENO 1
#define STDERR_FILENO 2
int getpid(void);
ssize_t write(int, const void*, size_t);
/* #179, for LibCore: real Plan 9 fds, implemented in r9-cabi
 * (fd.rs) over the Plan 9 syscalls. write (above) moved there too,
 * replacing ak_shim.cpp's stdout/stderr-only version. */
ssize_t read(int, void*, size_t);
/* #239, declared for LibCore/AnonymousBuffer.cpp snapshot().
 * NOT implemented in r9-cabi: r9's native syspread/syspwrite move
 * the channel offset even at an explicit offset (port syscall.rs),
 * so they are not POSIX pread/pwrite and must not be dressed as
 * such. libcore_shim provides ENOSYS definitions for akhello;
 * snapshot fails closed until a real positional primitive or a
 * native 9P file interface (#242) exists. */
typedef long off_t;
ssize_t pread(int, void*, size_t, off_t);
ssize_t pwrite(int, const void*, size_t, off_t);
int close(int);
long lseek(int, long, int);
int dup(int);
int dup2(int, int);
int ftruncate(int, long);
int unlink(const char*);
int usleep(unsigned int);
#ifdef __cplusplus
}
#endif
#endif
