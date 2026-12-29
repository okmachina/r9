/* SPDX-License-Identifier: MIT
 * Native shared C/Rust allocation. No atexit support yet. */
#ifndef R9_CABI_STDLIB_H
#define R9_CABI_STDLIB_H
#include <stddef.h>
#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1
#ifdef __cplusplus
extern "C" {
#endif
void* malloc(size_t);
void* calloc(size_t, size_t);
void* realloc(void*, size_t);
void* aligned_alloc(size_t, size_t);
void free(void*);
__attribute__((noreturn)) void abort(void);
__attribute__((noreturn)) void _Exit(int);
#ifdef __cplusplus
}
#endif
#endif
