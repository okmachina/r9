/* SPDX-License-Identifier: MIT
 * pthread.h subset (#170, for AK/Format.cpp): r9 has no user threads
 * yet (Dot #143/#156), so there is exactly one thread. pthread_self
 * returns its id; pthread_getname_np honestly returns ENOSYS, which
 * AK::Format already handles. No create/join/mutex theatre. */
#ifndef R9_CABI_PTHREAD_H
#define R9_CABI_PTHREAD_H
#include <stddef.h>
typedef unsigned long pthread_t;
#ifdef __cplusplus
extern "C" {
#endif
pthread_t pthread_self(void);
int pthread_getname_np(pthread_t, char*, size_t);
#ifdef __cplusplus
}
#endif
#endif
