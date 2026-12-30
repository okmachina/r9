// r9 single-thread pthread surface for vendored upstream
// LibThreading + AK Mutex/ConditionVariable (#214, epic #88).
// Hand-written for r9, NOT upstream Ladybird code.
//
// r9 has no user threads yet (Dot #143 kernel threads/TLS, #156),
// so exactly one thread exists. This shim implements the POSIX
// semantics that are meaningful for that one thread, honestly:
//  - mutexes: NORMAL/ERRORCHECK/RECURSIVE types, owner + recursion
//    count, EBUSY on trylock of a held mutex, EDEADLK on relocking
//    a non-recursive mutex, EPERM on unlocking one not held,
//    EBUSY on destroying a locked mutex;
//  - condition variables: signal/broadcast with no waiters are
//    no-ops (correct POSIX), timedwait releases the mutex, honours
//    its absolute deadline on the cond's clock, reacquires the
//    mutex and returns ETIMEDOUT (no other thread can signal, so
//    timeout is the only possible outcome on a readable clock).
//    A clock_gettime failure is propagated as its errno after
//    reacquiring the mutex, never reported as ETIMEDOUT: the
//    default cond clock is CLOCK_REALTIME, which r9 cannot read
//    yet (clock_gettime ENOSYS, no RTC), so a default cond's
//    timedwait fails closed ENOSYS instead of pretending its
//    deadline elapsed, and MONOTONIC is never substituted for it.
//    There is no sleep primitive in the C ABI yet, so the wait
//    polls clock_gettime; recorded in provenance/GAPS.md.
//  - pthread_cond_wait with no deadline can never be signalled
//    single-threaded: that is a certain deadlock, so it fails
//    closed (message + abort) instead of hanging the guest.
//  - pthread_create/join/detach/setname_np fail closed ENOSYS.
//    Upstream Thread::try_start() turns that into a real AK::Error
//    and leaves the thread Startable; nothing pretends a thread ran.
// When #143 lands, this file is replaced by the real thing; the
// guest proof in akhello asserts the ENOSYS behaviour so the
// transition cannot happen silently.
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

namespace {
constexpr unsigned mutex_magic = 0x72396d78; // "r9mx"
constexpr unsigned cond_magic = 0x72396376;  // "r9cv"

bool valid_mutex(pthread_mutex_t const* mutex)
{
    return mutex && mutex->__magic == mutex_magic;
}
bool valid_cond(pthread_cond_t const* cond)
{
    return cond && cond->__magic == cond_magic;
}
} // namespace

extern "C" pthread_t pthread_self(void) { return 1; }
extern "C" int pthread_equal(pthread_t a, pthread_t b) { return a == b; }
extern "C" int pthread_getname_np(pthread_t, char*, size_t) { return ENOSYS; }
extern "C" int pthread_setname_np(pthread_t, const char*) { return ENOSYS; }

extern "C" int pthread_create(pthread_t*, const pthread_attr_t*, void* (*)(void*), void*)
{
    return ENOSYS;
}
extern "C" int pthread_join(pthread_t, void**) { return ENOSYS; }
extern "C" int pthread_detach(pthread_t) { return ENOSYS; }

extern "C" int pthread_attr_init(pthread_attr_t* attr)
{
    if (!attr)
        return EINVAL;
    attr->__stack_size = 0;
    attr->__detached = PTHREAD_CREATE_JOINABLE;
    return 0;
}
extern "C" int pthread_attr_destroy(pthread_attr_t* attr)
{
    return attr ? 0 : EINVAL;
}
extern "C" int pthread_attr_setstacksize(pthread_attr_t* attr, size_t size)
{
    if (!attr)
        return EINVAL;
    attr->__stack_size = size;
    return 0;
}
extern "C" int pthread_attr_getstacksize(const pthread_attr_t* attr, size_t* size)
{
    if (!attr || !size)
        return EINVAL;
    *size = attr->__stack_size;
    return 0;
}
extern "C" int pthread_attr_setdetachstate(pthread_attr_t* attr, int state)
{
    if (!attr || (state != PTHREAD_CREATE_JOINABLE && state != PTHREAD_CREATE_DETACHED))
        return EINVAL;
    attr->__detached = state;
    return 0;
}
extern "C" int pthread_attr_getdetachstate(const pthread_attr_t* attr, int* state)
{
    if (!attr || !state)
        return EINVAL;
    *state = attr->__detached;
    return 0;
}

extern "C" int pthread_mutexattr_init(pthread_mutexattr_t* attr)
{
    if (!attr)
        return EINVAL;
    attr->__type = PTHREAD_MUTEX_DEFAULT;
    return 0;
}
extern "C" int pthread_mutexattr_destroy(pthread_mutexattr_t* attr)
{
    return attr ? 0 : EINVAL;
}
extern "C" int pthread_mutexattr_settype(pthread_mutexattr_t* attr, int type)
{
    if (!attr || (type != PTHREAD_MUTEX_NORMAL && type != PTHREAD_MUTEX_RECURSIVE
            && type != PTHREAD_MUTEX_ERRORCHECK))
        return EINVAL;
    attr->__type = type;
    return 0;
}
extern "C" int pthread_mutexattr_gettype(const pthread_mutexattr_t* attr, int* type)
{
    if (!attr || !type)
        return EINVAL;
    *type = attr->__type;
    return 0;
}

extern "C" int pthread_mutex_init(pthread_mutex_t* mutex, const pthread_mutexattr_t* attr)
{
    if (!mutex)
        return EINVAL;
    int type = attr ? attr->__type : PTHREAD_MUTEX_DEFAULT;
    if (type != PTHREAD_MUTEX_NORMAL && type != PTHREAD_MUTEX_RECURSIVE
        && type != PTHREAD_MUTEX_ERRORCHECK)
        return EINVAL;
    mutex->__magic = mutex_magic;
    mutex->__type = type;
    mutex->__owner = 0;
    mutex->__count = 0;
    return 0;
}
extern "C" int pthread_mutex_destroy(pthread_mutex_t* mutex)
{
    if (!valid_mutex(mutex))
        return EINVAL;
    if (mutex->__owner != 0)
        return EBUSY;
    mutex->__magic = 0;
    return 0;
}
extern "C" int pthread_mutex_lock(pthread_mutex_t* mutex)
{
    if (!valid_mutex(mutex))
        return EINVAL;
    if (mutex->__owner == 0) {
        mutex->__owner = pthread_self();
        mutex->__count = 1;
        return 0;
    }
    // The only thread that can hold it is this one.
    if (mutex->__type == PTHREAD_MUTEX_RECURSIVE) {
        ++mutex->__count;
        return 0;
    }
    // ERRORCHECK reports EDEADLK; NORMAL relock is undefined in
    // POSIX, and EDEADLK is the honest fail-closed answer.
    return EDEADLK;
}
extern "C" int pthread_mutex_trylock(pthread_mutex_t* mutex)
{
    if (!valid_mutex(mutex))
        return EINVAL;
    if (mutex->__owner == 0) {
        mutex->__owner = pthread_self();
        mutex->__count = 1;
        return 0;
    }
    if (mutex->__type == PTHREAD_MUTEX_RECURSIVE) {
        ++mutex->__count;
        return 0;
    }
    return EBUSY;
}
extern "C" int pthread_mutex_unlock(pthread_mutex_t* mutex)
{
    if (!valid_mutex(mutex))
        return EINVAL;
    if (mutex->__owner != pthread_self() || mutex->__count == 0)
        return EPERM;
    if (--mutex->__count == 0)
        mutex->__owner = 0;
    return 0;
}

extern "C" int pthread_condattr_init(pthread_condattr_t* attr)
{
    if (!attr)
        return EINVAL;
    attr->__clock = CLOCK_REALTIME;
    return 0;
}
extern "C" int pthread_condattr_destroy(pthread_condattr_t* attr)
{
    return attr ? 0 : EINVAL;
}
extern "C" int pthread_condattr_setclock(pthread_condattr_t* attr, clockid_t clock)
{
    if (!attr || (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC))
        return EINVAL;
    attr->__clock = clock;
    return 0;
}
extern "C" int pthread_condattr_getclock(const pthread_condattr_t* attr, clockid_t* clock)
{
    if (!attr || !clock)
        return EINVAL;
    *clock = attr->__clock;
    return 0;
}

extern "C" int pthread_cond_init(pthread_cond_t* cond, const pthread_condattr_t* attr)
{
    if (!cond)
        return EINVAL;
    clockid_t clock = attr ? attr->__clock : CLOCK_REALTIME;
    if (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC)
        return EINVAL;
    cond->__magic = cond_magic;
    cond->__clock = clock;
    return 0;
}
extern "C" int pthread_cond_destroy(pthread_cond_t* cond)
{
    if (!valid_cond(cond))
        return EINVAL;
    cond->__magic = 0;
    return 0;
}
extern "C" int pthread_cond_signal(pthread_cond_t* cond)
{
    // No waiters can exist while this thread is running.
    return valid_cond(cond) ? 0 : EINVAL;
}
extern "C" int pthread_cond_broadcast(pthread_cond_t* cond)
{
    return valid_cond(cond) ? 0 : EINVAL;
}
extern "C" int pthread_cond_wait(pthread_cond_t* cond, pthread_mutex_t* mutex)
{
    if (!valid_cond(cond) || !valid_mutex(mutex))
        return EINVAL;
    if (mutex->__owner != pthread_self())
        return EPERM;
    fputs("pthread_cond_wait: certain deadlock, r9 has no other "
          "thread to signal (#143)\n",
        stderr);
    abort();
}
extern "C" int pthread_cond_timedwait(pthread_cond_t* cond, pthread_mutex_t* mutex,
    const struct timespec* deadline)
{
    if (!valid_cond(cond) || !valid_mutex(mutex) || !deadline)
        return EINVAL;
    if (deadline->tv_nsec < 0 || deadline->tv_nsec >= 1000000000L)
        return EINVAL;
    if (mutex->__owner != pthread_self())
        return EPERM;
    // Release fully (recursive count included), wait out the
    // deadline — nobody can signal — then reacquire with the same
    // count, as POSIX requires, on every return path. Polls
    // clock_gettime: the C ABI has no sleep primitive yet
    // (GAPS.md). A clock failure (e.g. ENOSYS for the default
    // CLOCK_REALTIME, which r9 cannot read yet) is returned as
    // that error, not ETIMEDOUT: the deadline was never shown to
    // have elapsed. pthread functions report errors by return
    // value, so the caller's errno is restored either way.
    int saved_errno = errno;
    unsigned count = mutex->__count;
    mutex->__owner = 0;
    mutex->__count = 0;
    int result = ETIMEDOUT;
    for (;;) {
        struct timespec now {};
        if (clock_gettime(cond->__clock, &now) != 0) {
            int clock_error = errno;
            result = clock_error > 0 ? clock_error : EIO;
            break;
        }
        if (now.tv_sec > deadline->tv_sec
            || (now.tv_sec == deadline->tv_sec && now.tv_nsec >= deadline->tv_nsec))
            break;
    }
    mutex->__owner = pthread_self();
    mutex->__count = count;
    errno = saved_errno;
    return result;
}

// LibCore QoS FFI (upstream LibCore/Platform/ThreadQoS.cpp calls
// this; upstream implements it in Rust). r9 has no QoS classes, so
// fail closed ENOSYS; ThreadPOSIX.cpp already ignores the result.
extern "C" int core_set_current_thread_qos(unsigned char, int)
{
    return ENOSYS;
}
