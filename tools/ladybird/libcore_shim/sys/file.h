/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/file.h subset. flock is declared for
 * LibCore/FilePosix.cpp; r9 has no file locking, so the shim
 * implementation fails with ENOSYS (see libcore_shim.cpp). */
#ifndef R9_LIBCORE_SHIM_SYS_FILE_H
#define R9_LIBCORE_SHIM_SYS_FILE_H
#define LOCK_SH 1
#define LOCK_EX 2
#define LOCK_NB 4
#define LOCK_UN 8
#ifdef __cplusplus
extern "C" {
#endif
int flock(int, int);
#ifdef __cplusplus
}
#endif
#endif
