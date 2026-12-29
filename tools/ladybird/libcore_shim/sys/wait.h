/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/wait.h subset so pinned LibCore/System.h
 * parses. Waiting on r9 is Plan 9 await; Core::System::waitpid is
 * not linkable yet (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SYS_WAIT_H
#define R9_LIBCORE_SHIM_SYS_WAIT_H
#include <sys/types.h>
#define WNOHANG 1
#define WUNTRACED 2
#define WIFEXITED(status) (((status) & 0x7f) == 0)
#define WEXITSTATUS(status) (((status) >> 8) & 0xff)
#define WIFSIGNALED(status) (((status) & 0x7f) != 0 && ((status) & 0x7f) != 0x7f)
#define WTERMSIG(status) ((status) & 0x7f)
#ifdef __cplusplus
extern "C" {
#endif
pid_t waitpid(pid_t, int*, int);
#ifdef __cplusplus
}
#endif
#endif
