/* SPDX-License-Identifier: MIT
 * r9 shim (#179): spawn.h subset so pinned LibCore/System.h
 * parses. Process creation on r9 is rfork/exec; posix_spawn is not
 * implemented (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SPAWN_H
#define R9_LIBCORE_SHIM_SPAWN_H
#include <signal.h>
#include <sys/types.h>
typedef struct { char __opaque[64]; } posix_spawn_file_actions_t;
typedef struct { char __opaque[64]; } posix_spawnattr_t;
#ifdef __cplusplus
extern "C" {
#endif
int posix_spawn(pid_t*, const char*, const posix_spawn_file_actions_t*,
    const posix_spawnattr_t*, char* const[], char* const[]);
int posix_spawnp(pid_t*, const char*, const posix_spawn_file_actions_t*,
    const posix_spawnattr_t*, char* const[], char* const[]);
#ifdef __cplusplus
}
#endif
#endif
