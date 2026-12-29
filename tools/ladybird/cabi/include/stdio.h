/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_STDIO_H
#define R9_CABI_STDIO_H
#include <stddef.h>
#define EOF (-1)
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#define FOPEN_MAX 90
#ifdef __cplusplus
extern "C" {
#endif
typedef struct r9_cabi_stream FILE;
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
#ifdef __cplusplus
}
#endif
#endif
