/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/stat.h subset for pinned upstream LibCore.
 * struct stat is r9's own layout (not Linux's): the fields LibCore
 * reads, filled by r9-cabi from the Plan 9 Dir record (mode, length,
 * atime, mtime, qid path). Keep in sync with user/cabi/src/fd.rs. */
#ifndef R9_LIBCORE_SHIM_SYS_STAT_H
#define R9_LIBCORE_SHIM_SYS_STAT_H
#include <sys/types.h>
#include <time.h>
#define S_IFMT 0170000
#define S_IFREG 0100000
#define S_IFDIR 0040000
#define S_IFCHR 0020000
#define S_ISDIR(mode) (((mode) & S_IFMT) == S_IFDIR)
#define S_ISREG(mode) (((mode) & S_IFMT) == S_IFREG)
#define S_ISCHR(mode) (((mode) & S_IFMT) == S_IFCHR)
struct stat {
    mode_t st_mode;
    off_t st_size;
    time_t st_atime;
    time_t st_mtime;
    unsigned long st_ino;
};
#ifdef __cplusplus
extern "C" {
#endif
/* Implemented in r9-cabi (fd.rs) over Plan 9 stat/fstat. */
int stat(const char*, struct stat*);
int lstat(const char*, struct stat*);
int fstat(int, struct stat*);
int fchmod(int, mode_t);
#ifdef __cplusplus
}
#endif
#endif
