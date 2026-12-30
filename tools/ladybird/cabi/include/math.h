/* SPDX-License-Identifier: MIT */
/* The r9 libm surface (#236): the pinned Rust libm crate
 * (musl-derived, no_std) behind r9-libc's math wrappers,
 * exported by the C ABI archive, including the
 * ladybird_math_* names AK/MathFunctions.h declares. Domain
 * errors return NaN, overflow infinity; errno and fenv flags
 * are not set. erf/tgamma/lgamma and the Bessel functions are
 * absent, not stubbed. */
#ifndef R9_CABI_MATH_H
#define R9_CABI_MATH_H
/* Match the native fpclassify macro below; libc++ requires these names. */
#define FP_NAN 0
#define FP_INFINITE 1
#define FP_NORMAL 2
#define FP_SUBNORMAL 3
#define FP_ZERO 4
#define NAN (__builtin_nanf(""))
#define INFINITY (__builtin_inff())
#define HUGE_VAL (__builtin_inf())
#define HUGE_VALF (__builtin_inff())
#define M_PI 3.14159265358979323846
#define M_E 2.71828182845904523536
#define isnan(x) __builtin_isnan(x)
#define isinf(x) __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)
#define isnormal(x) __builtin_isnormal(x)
#define signbit(x) __builtin_signbit(x)
#define fpclassify(x) __builtin_fpclassify(0, 1, 2, 3, 4, x)
#ifdef __cplusplus
extern "C" {
#endif
double acos(double);
float acosf(float);
double asin(double);
float asinf(float);
double atan(double);
float atanf(float);
double atan2(double, double);
float atan2f(float, float);
double cos(double);
float cosf(float);
double sin(double);
float sinf(float);
double tan(double);
float tanf(float);
void sincos(double, double*, double*);
void sincosf(float, float*, float*);
double cosh(double);
float coshf(float);
double sinh(double);
float sinhf(float);
double tanh(double);
float tanhf(float);
double acosh(double);
float acoshf(float);
double asinh(double);
float asinhf(float);
double atanh(double);
float atanhf(float);
double exp(double);
float expf(float);
double exp2(double);
float exp2f(float);
double exp10(double);
float exp10f(float);
double expm1(double);
float expm1f(float);
double log(double);
float logf(float);
double log10(double);
float log10f(float);
double log2(double);
float log2f(float);
double log1p(double);
float log1pf(float);
double pow(double, double);
float powf(float, float);
double sqrt(double);
float sqrtf(float);
double cbrt(double);
float cbrtf(float);
double hypot(double, double);
float hypotf(float, float);
double ceil(double);
float ceilf(float);
double floor(double);
float floorf(float);
double trunc(double);
float truncf(float);
double round(double);
float roundf(float);
double rint(double);
float rintf(float);
double nearbyint(double);
float nearbyintf(float);
double fabs(double);
float fabsf(float);
double fma(double, double, double);
float fmaf(float, float, float);
/* Default round-to-nearest/even; invalid result returns LONG_MIN, EDOM. */
long lrint(double);
long lrintf(float);
double fmod(double, double);
float fmodf(float, float);
double remainder(double, double);
float remainderf(float, float);
double copysign(double, double);
float copysignf(float, float);
double fmax(double, double);
float fmaxf(float, float);
double fmin(double, double);
float fminf(float, float);
double fdim(double, double);
float fdimf(float, float);
double nextafter(double, double);
float nextafterf(float, float);
double scalbn(double, int);
float scalbnf(float, int);
double ldexp(double, int);
float ldexpf(float, int);
double frexp(double, int*);
float frexpf(float, int*);
double modf(double, double*);
float modff(float, float*);
/* The AK/MathFunctions.h surface at the Ladybird pin. */
double ladybird_math_acos(double);
float ladybird_math_acosf(float);
double ladybird_math_asin(double);
float ladybird_math_asinf(float);
double ladybird_math_atan(double);
float ladybird_math_atanf(float);
double ladybird_math_cbrt(double);
float ladybird_math_cbrtf(float);
double ladybird_math_cos(double);
float ladybird_math_cosf(float);
double ladybird_math_cosh(double);
float ladybird_math_coshf(float);
double ladybird_math_exp(double);
float ladybird_math_expf(float);
double ladybird_math_exp2(double);
float ladybird_math_exp2f(float);
double ladybird_math_expm1(double);
float ladybird_math_expm1f(float);
double ladybird_math_log(double);
float ladybird_math_logf(float);
double ladybird_math_log10(double);
float ladybird_math_log10f(float);
double ladybird_math_log1p(double);
float ladybird_math_log1pf(float);
double ladybird_math_log2(double);
float ladybird_math_log2f(float);
double ladybird_math_sin(double);
float ladybird_math_sinf(float);
double ladybird_math_sinh(double);
float ladybird_math_sinhf(float);
double ladybird_math_tan(double);
float ladybird_math_tanf(float);
double ladybird_math_tanh(double);
float ladybird_math_tanhf(float);
double ladybird_math_atan2(double, double);
float ladybird_math_atan2f(float, float);
double ladybird_math_hypot(double, double);
float ladybird_math_hypotf(float, float);
double ladybird_math_pow(double, double);
float ladybird_math_powf(float, float);
void ladybird_math_sincos(double, double*, double*);
void ladybird_math_sincosf(float, float*, float*);
#ifdef __cplusplus
}
#endif
#endif
