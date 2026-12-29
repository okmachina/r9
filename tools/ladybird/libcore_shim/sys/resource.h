/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/resource.h subset so pinned LibCore/System.h
 * parses. No rlimits on r9; get/set_resource_limits are not
 * linkable yet (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SYS_RESOURCE_H
#define R9_LIBCORE_SHIM_SYS_RESOURCE_H
typedef unsigned long rlim_t;
#define RLIM_INFINITY (~(rlim_t)0)
#define RLIMIT_CPU 0
#define RLIMIT_FSIZE 1
#define RLIMIT_DATA 2
#define RLIMIT_STACK 3
#define RLIMIT_CORE 4
#define RLIMIT_NOFILE 7
#define RLIMIT_AS 9
struct rlimit {
    rlim_t rlim_cur;
    rlim_t rlim_max;
};
#ifdef __cplusplus
extern "C" {
#endif
int getrlimit(int, struct rlimit*);
int setrlimit(int, const struct rlimit*);
#ifdef __cplusplus
}
#endif
#endif
