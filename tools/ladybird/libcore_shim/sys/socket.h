/* SPDX-License-Identifier: MIT
 * r9 shim (#179): sys/socket.h subset so pinned LibCore/System.h
 * parses. Networking on r9 is Plan 9 /net files (epic #88), not
 * sockets; no socket function is implemented here and the
 * Core::System socket section is not linkable yet (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_SYS_SOCKET_H
#define R9_LIBCORE_SHIM_SYS_SOCKET_H
#include <stddef.h>
#include <sys/types.h>
typedef unsigned int socklen_t;
typedef unsigned short sa_family_t;
struct sockaddr {
    sa_family_t sa_family;
    char sa_data[14];
};
struct sockaddr_storage {
    sa_family_t ss_family;
    char __pad[126];
};
struct iovec {
    void* iov_base;
    size_t iov_len;
};
struct msghdr {
    void* msg_name;
    socklen_t msg_namelen;
    struct iovec* msg_iov;
    size_t msg_iovlen;
    void* msg_control;
    size_t msg_controllen;
    int msg_flags;
};
#define AF_UNSPEC 0
#define AF_UNIX 1
#define AF_INET 2
#define AF_INET6 10
#define SOCK_STREAM 1
#define SOCK_DGRAM 2
#define SOCK_NONBLOCK 04000
#define SOCK_CLOEXEC 02000000
#define SOL_SOCKET 1
#define SO_REUSEADDR 2
#define SO_ERROR 4
#define SHUT_RD 0
#define SHUT_WR 1
#define SHUT_RDWR 2
#define MSG_NOSIGNAL 0x4000
#endif
