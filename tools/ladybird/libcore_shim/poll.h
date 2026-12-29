/* SPDX-License-Identifier: MIT
 * r9 shim (#179): poll.h subset so pinned LibCore/System.h parses.
 * Readiness on r9 is the waitread syscall / helper procs (#151,
 * #167), not poll(2); Core::System::poll is not linkable yet
 * (GAPS.md). The event-loop slice maps it onto waitread. */
#ifndef R9_LIBCORE_SHIM_POLL_H
#define R9_LIBCORE_SHIM_POLL_H
struct pollfd {
    int fd;
    short events;
    short revents;
};
#define POLLIN 0x001
#define POLLPRI 0x002
#define POLLOUT 0x004
#define POLLERR 0x008
#define POLLHUP 0x010
#define POLLNVAL 0x020
#ifdef __cplusplus
extern "C" {
#endif
int poll(struct pollfd*, unsigned long, int);
#ifdef __cplusplus
}
#endif
#endif
