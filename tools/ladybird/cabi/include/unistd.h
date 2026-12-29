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
#ifdef __cplusplus
}
#endif
#endif
