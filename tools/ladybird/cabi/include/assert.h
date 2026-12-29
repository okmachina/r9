/* SPDX-License-Identifier: MIT
 * assert.h subset (#170, for vendored zmij): failure prints and
 * aborts via the C ABI; NDEBUG disables, as standard. */
#ifndef R9_CABI_ASSERT_H
#define R9_CABI_ASSERT_H
#ifdef NDEBUG
#define assert(expr) ((void)0)
#else
#ifdef __cplusplus
extern "C" {
#endif
void __r9_assert_fail(const char*, const char*, int);
#ifdef __cplusplus
}
#endif
#define assert(expr) ((expr) ? (void)0 : __r9_assert_fail(#expr, __FILE__, __LINE__))
#endif
#endif
