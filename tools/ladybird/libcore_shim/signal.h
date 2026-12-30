/* SPDX-License-Identifier: MIT
 * r9 shim (#179, #184): signal.h subset so pinned LibCore/System.h
 * and EventLoopImplementationUnix.cpp parse. r9 has no POSIX
 * signals (Plan 9 notes are the mechanism, and they are not
 * delivered to a user handler); signal() in libcore_shim.cpp
 * fails closed by aborting with the reason, because upstream's
 * register_signal ignores its return and a handler that silently
 * never fires would be a false claim. Core::System::signal/
 * sigaction remain declared upstream but not linkable (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SIGNAL_H
#define R9_LIBCORE_SHIM_SIGNAL_H
#include <sys/types.h>
typedef void (*sighandler_t)(int);
#define SIG_ERR ((sighandler_t)-1)
#define SIG_DFL ((sighandler_t)0)
#define SIG_IGN ((sighandler_t)1)
#define SIGHUP 1
#define SIGINT 2
#define SIGQUIT 3
#define SIGILL 4
#define SIGTRAP 5
#define SIGABRT 6
#define SIGBUS 7
#define SIGFPE 8
#define SIGKILL 9
#define SIGUSR1 10
#define SIGSEGV 11
#define SIGUSR2 12
#define SIGPIPE 13
#define SIGALRM 14
#define SIGTERM 15
#define SIGCHLD 17
#define SIGCONT 18
#define SIGSTOP 19
/* One past the highest signal number above; upstream sizes its
 * pending-signal table with it (#184). */
#define NSIG 20
typedef struct {
    unsigned long __bits[16];
} sigset_t;
struct sigaction {
    sighandler_t sa_handler;
    sigset_t sa_mask;
    int sa_flags;
    void (*sa_restorer)(void);
};
#ifdef __cplusplus
extern "C" {
#endif
sighandler_t signal(int, sighandler_t);
int sigaction(int, const struct sigaction*, struct sigaction*);
int kill(pid_t, int);
#ifdef __cplusplus
}
#endif
#endif
