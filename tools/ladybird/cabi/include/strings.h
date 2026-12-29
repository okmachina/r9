/* SPDX-License-Identifier: MIT
 * POSIX strings.h subset (#170, for vendored simdutf): implemented in
 * tools/ladybird/ak_shim.cpp, ASCII case folding only. */
#ifndef R9_CABI_STRINGS_H
#define R9_CABI_STRINGS_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
int strcasecmp(const char*, const char*);
int strncasecmp(const char*, const char*, size_t);
#ifdef __cplusplus
}
#endif
#endif
