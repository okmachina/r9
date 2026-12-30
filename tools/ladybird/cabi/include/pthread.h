/* SPDX-License-Identifier: MIT
 * pthread.h subset (#170 for AK/Format.cpp, #214 for LibThreading,
 * #309 for real threads): a thread is an RFMEM process sharing the
 * address space, with a preallocated stack/TCB (layout immutable
 * while shared), blocking on the kernel wordwait/wordwake pair.
 * Implemented in Rust in user/cabi/src/pthread.rs (r9 runtime glue,
 * not upstream code), replacing the single-thread C++ shim.
 *
 * Honest limits: at most 8 created threads at once (pool stacks of
 * 128 KiB; a larger attr stack size is heap-allocated before
 * sharing and can fail EAGAIN while other threads live and the
 * heap cannot grow), no cancellation (ENOSYS), no cleanup
 * handlers, no ELF TLS (pthread keys + per-thread errno are the
 * TLS surface; pthread_create from a thread with a foreign
 * nonzero TP — static ELF TLS — fails ENOSYS, and errno there
 * falls back to static storage, the TP never being dereferenced),
 * threads are RFNOWAIT so their exits never enter the creator's
 * AWAIT queue, and the default cond clock CLOCK_REALTIME still
 * cannot be read (no RTC), so a default cond's timedwait returns
 * ENOSYS with the mutex held rather than ETIMEDOUT; MONOTONIC is
 * not substituted. C stdio streams and the atexit registry are
 * not yet thread-safe, and exit/exec from a created thread exits
 * or detaches only that thread's process (siblings keep running;
 * its slot is not published, so joining it afterwards hangs) —
 * use pthread_exit. */
#ifndef R9_CABI_PTHREAD_H
#define R9_CABI_PTHREAD_H
#include <stddef.h>
#include <time.h>
typedef unsigned long pthread_t;
typedef unsigned long pthread_key_t;

#define PTHREAD_MUTEX_NORMAL 0
#define PTHREAD_MUTEX_RECURSIVE 1
#define PTHREAD_MUTEX_ERRORCHECK 2
#define PTHREAD_MUTEX_DEFAULT PTHREAD_MUTEX_NORMAL

typedef struct {
    unsigned __magic;
    int __type;
    unsigned long __owner;
    unsigned __count;
    unsigned __wait;
} pthread_mutex_t;
typedef struct {
    int __type;
} pthread_mutexattr_t;
/* 0x72396d78 is the mutex magic ("r9mx") pthread.rs checks. */
#define PTHREAD_MUTEX_INITIALIZER { 0x72396d78u, PTHREAD_MUTEX_NORMAL, 0, 0, 0 }
#define PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP { 0x72396d78u, PTHREAD_MUTEX_RECURSIVE, 0, 0, 0 }

typedef struct {
    unsigned __magic;
    clockid_t __clock;
    unsigned __seq;
    unsigned __pad;
} pthread_cond_t;
typedef struct {
    clockid_t __clock;
} pthread_condattr_t;
/* 0x72396376 is the cond magic ("r9cv"); default clock realtime. */
#define PTHREAD_COND_INITIALIZER { 0x72396376u, CLOCK_REALTIME, 0, 0 }

typedef struct {
    size_t __stack_size;
    int __detached;
} pthread_attr_t;
#define PTHREAD_CREATE_JOINABLE 0
#define PTHREAD_CREATE_DETACHED 1

typedef struct {
    unsigned __state;
} pthread_once_t;
#define PTHREAD_ONCE_INIT { 0 }

/* Read/write locks (#184, for AK::RWLock in the LibCore EventLoop
 * closure): reader preference — a new reader may barge ahead of a
 * waiting writer, so a writer can starve under a continuous
 * reader stream. Process-private only; a recursive write, or a
 * read by the writer, fails EDEADLK rather than deadlocking.
 * 0x72397277 is the rwlock magic ("r9rw") pthread.rs checks. */
#define PTHREAD_PROCESS_PRIVATE 0
#define PTHREAD_PROCESS_SHARED 1
typedef struct {
    unsigned __magic;
    unsigned __state;
    unsigned long __owner;
    unsigned __wait;
    unsigned __pad;
} pthread_rwlock_t;
typedef struct {
    int __pshared;
} pthread_rwlockattr_t;

#ifdef __cplusplus
extern "C" {
#endif
pthread_t pthread_self(void);
int pthread_equal(pthread_t, pthread_t);
int pthread_getname_np(pthread_t, char*, size_t);
int pthread_setname_np(pthread_t, const char*);

int pthread_create(pthread_t*, const pthread_attr_t*, void* (*)(void*), void*);
int pthread_join(pthread_t, void**);
int pthread_detach(pthread_t);
void pthread_exit(void*);
int pthread_cancel(pthread_t); /* ENOSYS: no cancellation */
int pthread_once(pthread_once_t*, void (*)(void));

int pthread_key_create(pthread_key_t*, void (*)(void*));
int pthread_key_delete(pthread_key_t);
int pthread_setspecific(pthread_key_t, const void*);
void* pthread_getspecific(pthread_key_t);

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

int pthread_rwlock_init(pthread_rwlock_t*, const pthread_rwlockattr_t*);
int pthread_rwlock_destroy(pthread_rwlock_t*);
int pthread_rwlock_rdlock(pthread_rwlock_t*);
int pthread_rwlock_tryrdlock(pthread_rwlock_t*);
int pthread_rwlock_wrlock(pthread_rwlock_t*);
int pthread_rwlock_trywrlock(pthread_rwlock_t*);
int pthread_rwlock_unlock(pthread_rwlock_t*);
int pthread_rwlockattr_init(pthread_rwlockattr_t*);
int pthread_rwlockattr_destroy(pthread_rwlockattr_t*);
int pthread_rwlockattr_setpshared(pthread_rwlockattr_t*, int);
int pthread_rwlockattr_getpshared(const pthread_rwlockattr_t*, int*);
#ifdef __cplusplus
}
#endif
#endif
