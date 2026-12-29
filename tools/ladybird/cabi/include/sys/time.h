/* SPDX-License-Identifier: MIT
 * sys/time.h subset (#170, for AK/Time.h): timeval over the same
 * clock_gettime the C ABI already provides; gettimeofday is
 * implemented in ak_shim.cpp from CLOCK_REALTIME. */
#ifndef R9_CABI_SYS_TIME_H
#define R9_CABI_SYS_TIME_H
#include <time.h>
struct timeval {
    time_t tv_sec;
    long tv_usec;
};
#ifdef __cplusplus
extern "C" {
#endif
int gettimeofday(struct timeval*, void*);
#ifdef __cplusplus
}
#endif
#endif
