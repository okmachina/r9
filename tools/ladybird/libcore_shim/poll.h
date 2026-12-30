/* SPDX-License-Identifier: MIT
 * r9 shim (#179, #184): poll.h subset for pinned LibCore/System.h
 * and the EventLoop closure. Readiness on r9 is the waitread
 * syscall (#151, #167), not poll(2): Core::System::poll in
 * libcore_shim.cpp maps POLLIN onto waitread (pipes and /net
 * data/listen files, day-chunked deadlines) and refuses POLLOUT
 * and unsupported devices ENOSYS rather than faking readiness.
 * The C poll() below is declared for the header's completeness
 * and is not implemented; callers use Core::System::poll. */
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
