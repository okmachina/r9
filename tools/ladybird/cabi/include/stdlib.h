/* SPDX-License-Identifier: MIT
 * Native shared C/Rust allocation, environment and exit registration. */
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
/* POSIX (#166, for upstream AK kmalloc): implemented in
 * tools/ladybird/ak_shim.cpp over aligned_alloc, not in the archive. */
int posix_memalign(void**, size_t, size_t);
void free(void*);
/* ISO C division result objects, backed by the native C ABI. */
typedef struct { int quot, rem; } div_t;
typedef struct { long quot, rem; } ldiv_t;
typedef struct { long long quot, rem; } lldiv_t;
div_t div(int, int);
ldiv_t ldiv(long, long);
lldiv_t lldiv(long long, long long);
/* #239, for LibGfx/Bitmap.cpp diff(): C abs family. */
unsigned long long strtoull(const char*, char**, int);
unsigned long strtoul(const char*, char**, int);
long strtol(const char*, char**, int);
int atoi(const char*);
int abs(int);
long labs(long);
long long llabs(long long);
__attribute__((noreturn)) void abort(void);
char* getenv(const char*);
int setenv(const char*, const char*, int);
int atexit(void (*)(void));
int __cxa_atexit(void (*)(void*), void*, void*);
void __cxa_finalize(void*);
__attribute__((noreturn)) void exit(int);
__attribute__((noreturn)) void _Exit(int);
#ifdef __cplusplus
}
#endif
#endif
