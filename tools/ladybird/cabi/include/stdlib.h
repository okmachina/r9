/* SPDX-License-Identifier: MIT
 * No allocation or atexit support yet. Do not silently declare either. */
#ifndef R9_CABI_STDLIB_H
#define R9_CABI_STDLIB_H
#include <stddef.h>
#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1
#ifdef __cplusplus
extern "C" {
#endif
__attribute__((noreturn)) void abort(void);
__attribute__((noreturn)) void _Exit(int);
#ifdef __cplusplus
}
#endif
#endif
