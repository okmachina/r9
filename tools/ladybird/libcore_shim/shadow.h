/* SPDX-License-Identifier: MIT
 * r9 shim (#179): shadow.h subset so pinned LibCore/System.h
 * parses on a non-BSD, non-Android, non-Windows target. No shadow
 * database on r9; nothing implemented (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SHADOW_H
#define R9_LIBCORE_SHIM_SHADOW_H
struct spwd {
    char* sp_namp;
    char* sp_pwdp;
    long sp_lstchg;
    long sp_min;
    long sp_max;
    long sp_warn;
    long sp_inact;
    long sp_expire;
    unsigned long sp_flag;
};
#endif
