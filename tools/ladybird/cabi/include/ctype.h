/* SPDX-License-Identifier: MIT
 * ctype.h subset (#170): ASCII classification, implemented in
 * ak_shim.cpp. Locale is C/POSIX only on r9. */
#ifndef R9_CABI_CTYPE_H
#define R9_CABI_CTYPE_H
#ifdef __cplusplus
extern "C" {
#endif
int isalpha(int);
int isdigit(int);
int isalnum(int);
int isspace(int);
int isupper(int);
int islower(int);
int isxdigit(int);
int isprint(int);
int ispunct(int);
int iscntrl(int);
int tolower(int);
int toupper(int);
#ifdef __cplusplus
}
#endif
#endif
