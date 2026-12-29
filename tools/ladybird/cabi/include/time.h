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
#define CLOCK_MONOTONIC_COARSE CLOCK_MONOTONIC
#ifdef __cplusplus
extern "C" {
#endif
int clock_gettime(clockid_t, struct timespec*);
/* Broken-down UTC time (#170, for AK/Time.h): gmtime_r implemented
 * in ak_shim.cpp with real civil-date conversion. No timezone
 * database on r9 yet, so localtime is not offered. */
struct tm {
    int tm_sec;
    int tm_min;
    int tm_hour;
    int tm_mday;
    int tm_mon;
    int tm_year;
    int tm_wday;
    int tm_yday;
    int tm_isdst;
};
struct tm* gmtime_r(const time_t*, struct tm*);
/* No timezone database on r9 yet (#170): local time is UTC.
 * localtime_r is gmtime_r, tzname is UTC, mktime is timegm. */
struct tm* localtime_r(const time_t*, struct tm*);
time_t mktime(struct tm*);
time_t timegm(struct tm*);
extern char* tzname[2];
#ifdef __cplusplus
}
#endif
#endif
