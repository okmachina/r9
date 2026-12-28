/* SPDX-License-Identifier: MIT
 * Only the page-size query used by AK/Platform.h. */
#ifndef R9_CABI_UNISTD_H
#define R9_CABI_UNISTD_H
#define _SC_PAGESIZE 1
#define _SC_PAGE_SIZE _SC_PAGESIZE
#ifdef __cplusplus
extern "C" {
#endif
long sysconf(int);
#ifdef __cplusplus
}
#endif
#endif
