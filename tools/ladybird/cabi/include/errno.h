/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_ERRNO_H
#define R9_CABI_ERRNO_H
/* Values follow Linux, as the existing set does. EPERM/EBUSY/
 * EDEADLK/ETIMEDOUT added for the pthread surface (#214). */
#define EPERM 1
#define ENOENT 2
#define ESRCH 3
#define EBUSY 16
#define EDEADLK 35
#define ETIMEDOUT 110
#define EINTR 4
#define EIO 5
#define EAGAIN 11
#define EBADF 9
#define ENOMEM 12
#define EINVAL 22
#define EMFILE 24
#define ENOSYS 38
#define EDOM 33
#define ERANGE 34
#define EOVERFLOW 75
/* #179, for LibCore: values are the usual Linux numbers; r9-cabi
 * maps Plan 9 error strings onto ENOENT/EACCES/EEXIST/EIO only
 * (fd.rs), the rest name errors LibCore code checks for. */
#define EACCES 13
#define EFAULT 14
#define EEXIST 17
#define ENOTDIR 20
#define EISDIR 21
#define EFBIG 27
#define ENOSPC 28
#define EPIPE 32
#define ENAMETOOLONG 36
#define ENOTEMPTY 39
#define ELOOP 40
#define EWOULDBLOCK EAGAIN
#define EMSGSIZE 90
#define ENOTCONN 107
#ifdef __cplusplus
extern "C" {
#endif
int* __errno_location(void);
#ifdef __cplusplus
}
#endif
#define errno (*__errno_location())
#endif
