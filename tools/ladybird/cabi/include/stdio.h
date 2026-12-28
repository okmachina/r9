/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_STDIO_H
#define R9_CABI_STDIO_H
#include <stddef.h>
#define EOF (-1)
#ifdef __cplusplus
extern "C" {
#endif
typedef struct r9_cabi_stream FILE;
extern FILE* stdin;
extern FILE* stdout;
extern FILE* stderr;
size_t fwrite(const void*, size_t, size_t, FILE*);
int fputs(const char*, FILE*);
int fputc(int, FILE*);
int puts(const char*);
int putchar(int);
int ferror(FILE*);
void clearerr(FILE*);
int fileno(FILE*);
int fflush(FILE*);
#ifdef __cplusplus
}
#endif
#endif
