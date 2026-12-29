/* SPDX-License-Identifier: MIT */
#ifndef R9_CABI_MATH_H
#define R9_CABI_MATH_H
#define NAN (__builtin_nanf(""))
#define INFINITY (__builtin_inff())
#define isnan(x) __builtin_isnan(x)
#define isinf(x) __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)
#define signbit(x) __builtin_signbit(x)
#ifdef __cplusplus
extern "C" {
#endif
double sqrt(double);
double modf(double, double*);
#ifdef __cplusplus
}
#endif
#endif
