/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_TIME_H
#define R9_CABI_TIME_H
typedef long time_t;
typedef int clockid_t;
struct timespec {
    time_t tv_sec;
    long tv_nsec;
};
#define CLOCK_REALTIME 0
#define CLOCK_MONOTONIC 1
#ifdef __cplusplus
extern "C" {
#endif
int clock_gettime(clockid_t, struct timespec*);
#ifdef __cplusplus
}
#endif
#endif
