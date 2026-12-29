/* SPDX-License-Identifier: MIT
 * r9 shim (#179): netdb.h subset so pinned LibCore/System.h and
 * AddressInfoVector.h parse (struct addrinfo must be complete).
 * DNS on r9 is the ndb/dns file server (epic #88), not getaddrinfo;
 * nothing here is implemented (GAPS.md). */
#ifndef R9_LIBCORE_SHIM_NETDB_H
#define R9_LIBCORE_SHIM_NETDB_H
#include <sys/socket.h>
struct addrinfo {
    int ai_flags;
    int ai_family;
    int ai_socktype;
    int ai_protocol;
    socklen_t ai_addrlen;
    struct sockaddr* ai_addr;
    char* ai_canonname;
    struct addrinfo* ai_next;
};
#define AI_PASSIVE 1
#define AI_CANONNAME 2
#define AI_NUMERICHOST 4
#define AI_NUMERICSERV 0x400
#define NI_MAXHOST 1025
#define NI_MAXSERV 32
#ifdef __cplusplus
extern "C" {
#endif
int getaddrinfo(const char*, const char*, const struct addrinfo*, struct addrinfo**);
void freeaddrinfo(struct addrinfo*);
const char* gai_strerror(int);
#ifdef __cplusplus
}
#endif
#endif
