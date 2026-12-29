/* SPDX-License-Identifier: MIT
 * inttypes.h subset (#170): format macros for the LP64 model. */
#ifndef R9_CABI_INTTYPES_H
#define R9_CABI_INTTYPES_H
#include <stdint.h>
#define PRId64 "ld"
#define PRIu64 "lu"
#define PRIx64 "lx"
#define PRIX64 "lX"
#define PRId32 "d"
#define PRIu32 "u"
#define PRIx32 "x"
#define PRIX32 "X"
#define SCNd64 "ld"
#define SCNu64 "lu"
#endif
