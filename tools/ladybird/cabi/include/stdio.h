/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_STDIO_H
#define R9_CABI_STDIO_H
#include <stddef.h>
#include <stdarg.h>
#define EOF (-1)
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#define FOPEN_MAX 90
#ifdef __cplusplus
extern "C" {
#endif
typedef struct r9_cabi_stream FILE;
/* Native file offsets; fgetpos/fsetpos are not implemented yet. */
typedef long fpos_t;
extern FILE* stdin;
extern FILE* stdout;
extern FILE* stderr;
FILE* fopen(const char*, const char*);
int fclose(FILE*);
size_t fread(void*, size_t, size_t, FILE*);
size_t fwrite(const void*, size_t, size_t, FILE*);
int fputs(const char*, FILE*);
int fputc(int, FILE*);
int fgetc(FILE*);
int getchar(void);
int feof(FILE*);
int fseek(FILE*, long, int);
long ftell(FILE*);
void rewind(FILE*);
int remove(const char*);
int puts(const char*);
int putchar(int);
int ferror(FILE*);
void clearerr(FILE*);
int fileno(FILE*);
int fflush(FILE*);
/* printf subset (#170): implemented in ak_shim.cpp; %s %c %d %i %u %x %X %p %% with width/zero-pad/length modifiers. */
int printf(const char*, ...);
int fprintf(FILE*, const char*, ...);
int vfprintf(FILE*, const char*, va_list);
int snprintf(char*, size_t, const char*, ...);
int vsnprintf(char*, size_t, const char*, va_list);
/* #184, for LibCore EventLoopImplementationUnix: implemented in
 * libcore_shim.cpp over fprintf/strerror. */
void perror(const char*);
#ifdef __cplusplus
}
#endif
#endif
