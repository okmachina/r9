/* SPDX-License-Identifier: MIT
 * pthread.h subset (#170 for AK/Format.cpp, #214 for LibThreading):
 * r9 has no user threads yet (Dot #143/#156), so there is exactly
 * one thread. The mutex/condition-variable surface below is the
 * single-thread subset of POSIX that is meaningful here
 * (implemented in libthreading_shim.cpp): errorcheck/recursive
 * mutex types, EBUSY/EDEADLK/EPERM, cond signal/broadcast with
 * no waiters, and timedwait honouring its monotonic deadline.
 * The default cond clock is CLOCK_REALTIME, which r9 cannot read
 * yet, so a default cond's timedwait returns ENOSYS (mutex
 * reacquired) rather than ETIMEDOUT; MONOTONIC is not
 * substituted. Thread creation is
 * NOT theatre: pthread_create/join/detach/setname_np fail closed
 * with ENOSYS, which upstream Thread::try_start() already turns
 * into a real AK::Error. pthread_getname_np likewise ENOSYS, which
 * AK::Format handles. */
#ifndef R9_CABI_PTHREAD_H
#define R9_CABI_PTHREAD_H
#include <stddef.h>
#include <time.h>
typedef unsigned long pthread_t;

#define PTHREAD_MUTEX_NORMAL 0
#define PTHREAD_MUTEX_RECURSIVE 1
#define PTHREAD_MUTEX_ERRORCHECK 2
#define PTHREAD_MUTEX_DEFAULT PTHREAD_MUTEX_NORMAL

typedef struct {
    unsigned __magic;
    int __type;
    unsigned long __owner;
    unsigned __count;
} pthread_mutex_t;
typedef struct {
    int __type;
} pthread_mutexattr_t;

typedef struct {
    unsigned __magic;
    clockid_t __clock;
} pthread_cond_t;
typedef struct {
    clockid_t __clock;
} pthread_condattr_t;

typedef struct {
    size_t __stack_size;
    int __detached;
} pthread_attr_t;
#define PTHREAD_CREATE_JOINABLE 0
#define PTHREAD_CREATE_DETACHED 1

#ifdef __cplusplus
extern "C" {
#endif
pthread_t pthread_self(void);
int pthread_equal(pthread_t, pthread_t);
int pthread_getname_np(pthread_t, char*, size_t);
int pthread_setname_np(pthread_t, const char*);

/* Fails closed ENOSYS until kernel threads/TLS land (#143/#156). */
int pthread_create(pthread_t*, const pthread_attr_t*, void* (*)(void*), void*);
int pthread_join(pthread_t, void**);
int pthread_detach(pthread_t);

int pthread_attr_init(pthread_attr_t*);
int pthread_attr_destroy(pthread_attr_t*);
int pthread_attr_setstacksize(pthread_attr_t*, size_t);
int pthread_attr_getstacksize(const pthread_attr_t*, size_t*);
int pthread_attr_setdetachstate(pthread_attr_t*, int);
int pthread_attr_getdetachstate(const pthread_attr_t*, int*);

int pthread_mutex_init(pthread_mutex_t*, const pthread_mutexattr_t*);
int pthread_mutex_destroy(pthread_mutex_t*);
int pthread_mutex_lock(pthread_mutex_t*);
int pthread_mutex_trylock(pthread_mutex_t*);
int pthread_mutex_unlock(pthread_mutex_t*);
int pthread_mutexattr_init(pthread_mutexattr_t*);
int pthread_mutexattr_destroy(pthread_mutexattr_t*);
int pthread_mutexattr_settype(pthread_mutexattr_t*, int);
int pthread_mutexattr_gettype(const pthread_mutexattr_t*, int*);

int pthread_cond_init(pthread_cond_t*, const pthread_condattr_t*);
int pthread_cond_destroy(pthread_cond_t*);
int pthread_cond_wait(pthread_cond_t*, pthread_mutex_t*);
int pthread_cond_timedwait(pthread_cond_t*, pthread_mutex_t*, const struct timespec*);
int pthread_cond_signal(pthread_cond_t*);
int pthread_cond_broadcast(pthread_cond_t*);
int pthread_condattr_init(pthread_condattr_t*);
int pthread_condattr_destroy(pthread_condattr_t*);
int pthread_condattr_setclock(pthread_condattr_t*, clockid_t);
int pthread_condattr_getclock(const pthread_condattr_t*, clockid_t*);
#ifdef __cplusplus
}
#endif
#endif
