/* SPDX-License-Identifier: MIT
 * r9 shim (#179): utime.h subset so pinned LibCore/System.h
 * parses. Timestamps go through Plan 9 wstat; utimensat is not
 * implemented yet (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_UTIME_H
#define R9_LIBCORE_SHIM_UTIME_H
#include <time.h>
struct utimbuf {
    time_t actime;
    time_t modtime;
};
#ifdef __cplusplus
extern "C" {
#endif
int utime(const char*, const struct utimbuf*);
int utimensat(int, const char*, const struct timespec[2], int);
#ifdef __cplusplus
}
#endif
#endif
