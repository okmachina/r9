/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/ioctl.h subset so pinned LibCore/System.h
 * parses. Plan 9 devices take ctl-file writes, not ioctl;
 * Core::System::ioctl is not linkable yet (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SYS_IOCTL_H
#define R9_LIBCORE_SHIM_SYS_IOCTL_H
#define TIOCGWINSZ 0x5413
#define FIONBIO 0x5421
struct winsize {
    unsigned short ws_row;
    unsigned short ws_col;
    unsigned short ws_xpixel;
    unsigned short ws_ypixel;
};
#ifdef __cplusplus
extern "C" {
#endif
int ioctl(int, unsigned long, ...);
#ifdef __cplusplus
}
#endif
#endif
