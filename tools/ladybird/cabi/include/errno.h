/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_ERRNO_H
#define R9_CABI_ERRNO_H
#define EIO 5
#define EBADF 9
#define ENOMEM 12
#define EINVAL 22
#define EMFILE 24
#define ENOSYS 38
#define EOVERFLOW 75
#ifdef __cplusplus
extern "C" {
#endif
int* __errno_location(void);
#ifdef __cplusplus
}
#endif
#define errno (*__errno_location())
#endif
