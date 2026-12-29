/* SPDX-License-Identifier: MIT
 * r9 shim (#179): pwd.h subset so pinned LibCore/System.h parses.
 * No passwd database on r9; nothing implemented (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_PWD_H
#define R9_LIBCORE_SHIM_PWD_H
#include <sys/types.h>
struct passwd {
    char* pw_name;
    char* pw_passwd;
    uid_t pw_uid;
    gid_t pw_gid;
    char* pw_gecos;
    char* pw_dir;
    char* pw_shell;
};
#ifdef __cplusplus
extern "C" {
#endif
struct passwd* getpwuid(uid_t);
struct passwd* getpwnam(const char*);
#ifdef __cplusplus
}
#endif
#endif
