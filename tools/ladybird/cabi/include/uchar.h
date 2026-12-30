/* SPDX-License-Identifier: MIT
 * uchar.h subset (#170): in C++ char16_t/char32_t are builtin types;
 * this header exists so vendored simdutf's C API does not macro-define
 * them to uint16_t/uint32_t. No C11 conversion functions yet. */
#ifndef R9_CABI_UCHAR_H
#define R9_CABI_UCHAR_H
#include <stdint.h>
/* UTF-8 conversion state type required by real libc++'s char_traits/fpos.
 * Zero initializes the initial state; conversion routines remain absent. */
typedef struct {
    uint32_t codepoint;
    uint8_t remaining;
    uint8_t total;
} mbstate_t;
#endif
