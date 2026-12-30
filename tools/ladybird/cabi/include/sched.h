/* SPDX-License-Identifier: MIT
 * sched.h subset (#184, for AK/Singleton.h in the LibCore
 * EventLoop closure): sched_yield only, implemented in r9-cabi
 * (user/cabi/src/fd.rs) as the native sleep(0) yield. No
 * scheduling-policy surface is offered. */
#ifndef R9_CABI_SCHED_H
#define R9_CABI_SCHED_H
#ifdef __cplusplus
extern "C" {
#endif
int sched_yield(void);
#ifdef __cplusplus
}
#endif
#endif
