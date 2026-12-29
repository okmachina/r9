/* SPDX-License-Identifier: MIT
 * Minimal types for AK/Types.h and LibCore (#179), not a POSIX
 * filesystem ABI. LP64 model, matching the aarch64 guest. */
#ifndef R9_CABI_SYS_TYPES_H
#define R9_CABI_SYS_TYPES_H
#include <stddef.h>
typedef __PTRDIFF_TYPE__ ssize_t;
typedef unsigned int mode_t;
typedef int pid_t;
typedef unsigned int uid_t;
typedef unsigned int gid_t;
typedef long off_t;
#endif
