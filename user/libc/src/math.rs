//! Floating point for the commands and for Ladybird (#236).
//!
//! The numerical provider is the Rust `libm` crate, pinned exactly
//! (`=0.2.16` in this crate's Cargo.toml, checksum recorded in the
//! workspace Cargo.lock): a `no_std`, MIT-licensed port of musl's
//! libm (with FreeBSD heritage), the same implementation family
//! Rust's own `core`/`compiler-rt` ecosystem relies on where no
//! host libm exists. This module is only the thin r9-shaped
//! surface over it — no hand-written kernels, reductions or
//! polynomials live here (the 1300-line hand-rolled provider this
//! replaced was rejected in review of PR #237: unprovenanced
//! numerics with concrete edge-case bugs). A c2rust translation
//! of Plan 9's libm remains possible future work; it would have
//! to cover the AK surface below, which Plan 9's libm does not
//! provide whole.
//!
//! The surface is exactly what AK declares in `AK/MathFunctions.h`
//! at the Ladybird pin (the `ladybird_math_*` transcendentals,
//! exported by the C ABI archive) plus the plain C99 `math.h`
//! functions around them. Float variants are the provider's
//! native f32 functions, not double-computed-and-cast, so
//! `nextafterf` steps one float ulp and there is no double
//! rounding. Domain errors return NaN, overflow returns
//! infinity, underflow returns zero or a subnormal; errno and
//! fenv flags are not set (the C ABI has neither yet).
//!
//! Accuracy is the provider's (musl-grade, typically within
//! 1 ulp, not correctly rounded); the host tests below assert
//! bounds against `std` over deterministic sweeps including
//! large arguments, plus the exact edge cases review raised,
//! and `tools/ladybird/provenance/GAPS.md` records the limits.

macro_rules! unary {
    ($($name:ident),* $(,)?) => {$(
        pub fn $name(x: f64) -> f64 {
            libm::$name(x)
        }
    )*};
}

macro_rules! unary_f {
    ($($name:ident),* $(,)?) => {$(
        pub fn $name(x: f32) -> f32 {
            libm::$name(x)
        }
    )*};
}

macro_rules! binary {
    ($($name:ident),* $(,)?) => {$(
        pub fn $name(x: f64, y: f64) -> f64 {
            libm::$name(x, y)
        }
    )*};
}

macro_rules! binary_f {
    ($($name:ident),* $(,)?) => {$(
        pub fn $name(x: f32, y: f32) -> f32 {
            libm::$name(x, y)
        }
    )*};
}

unary!(
    acos, acosh, asin, asinh, atan, atanh, cbrt, ceil, cos, cosh, exp, exp10, exp2, expm1, fabs,
    floor, log, log10, log1p, log2, rint, round, sin, sinh, sqrt, tan, tanh, trunc
);
unary_f!(
    acosf, acoshf, asinf, asinhf, atanf, atanhf, cbrtf, ceilf, cosf, coshf, expf, exp10f, exp2f,
    expm1f, fabsf, floorf, logf, log10f, log1pf, log2f, rintf, roundf, sinf, sinhf, sqrtf, tanf,
    tanhf, truncf
);
binary!(atan2, copysign, fdim, fmax, fmin, fmod, hypot, nextafter, pow, remainder);
binary_f!(atan2f, copysignf, fdimf, fmaxf, fminf, fmodf, hypotf, nextafterf, powf, remainderf);

/// One fused rounding via the pinned libm provider (Skia raster).
pub fn fma(x: f64, y: f64, z: f64) -> f64 {
    libm::fma(x, y, z)
}

pub fn fmaf(x: f32, y: f32, z: f32) -> f32 {
    libm::fmaf(x, y, z)
}

pub fn scalbn(x: f64, n: i32) -> f64 {
    libm::scalbn(x, n)
}

pub fn scalbnf(x: f32, n: i32) -> f32 {
    libm::scalbnf(x, n)
}

pub fn ldexp(x: f64, n: i32) -> f64 {
    libm::ldexp(x, n)
}

pub fn ldexpf(x: f32, n: i32) -> f32 {
    libm::ldexpf(x, n)
}

/// Split `x` into a fraction in [0.5, 1) (or zero) and a power of
/// two exponent, as C `frexp`.
pub fn frexp(x: f64) -> (f64, i32) {
    libm::frexp(x)
}

pub fn frexpf(x: f32) -> (f32, i32) {
    libm::frexpf(x)
}

/// Split `x` into fractional and integral parts, both carrying
/// `x`'s sign, as C `modf` (Plan 9's `modf` shape: the integral
/// part through the out parameter).
pub fn modf(x: f64, intpart: &mut f64) -> f64 {
    let (fraction, integral) = libm::modf(x);
    *intpart = integral;
    fraction
}

pub fn modff(x: f32, intpart: &mut f32) -> f32 {
    let (fraction, integral) = libm::modff(x);
    *intpart = integral;
    fraction
}

/// AK's sincos pair.
pub fn sincos(x: f64) -> (f64, f64) {
    libm::sincos(x)
}

pub fn sincosf(x: f32) -> (f32, f32) {
    libm::sincosf(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fused_multiply_add_rounds_once() {
        let delta = 2f64.powi(-27);
        assert_eq!(fma(1.0 + delta, 1.0 - delta, -1.0), -delta * delta);
        let delta_f = 2f32.powi(-13);
        assert_eq!(fmaf(1.0 + delta_f, 1.0 - delta_f, -1.0), -delta_f * delta_f);
        assert!(fma(f64::INFINITY, 0.0, 1.0).is_nan());
        assert!(fmaf(f32::INFINITY, 0.0, 1.0).is_nan());
    }

    fn ulp_diff(a: f64, b: f64) -> i64 {
        if a.is_nan() && b.is_nan() {
            return 0;
        }
        let key = |x: f64| {
            let bits = x.to_bits() as i64;
            if bits < 0 { i64::MIN - bits } else { bits }
        };
        (key(a) - key(b)).abs()
    }

    /// Deterministic pseudo-random values in [lo, hi).
    fn sweep(seed: u64, n: usize, lo: f64, hi: f64) -> impl Iterator<Item = f64> {
        let mut state = seed;
        (0..n).map(move |_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
            lo + unit * (hi - lo)
        })
    }

    fn assert_ulp(name: &str, got: f64, want: f64, bound: i64, x: f64) {
        let d = ulp_diff(got, want);
        assert!(d <= bound, "{name}({x:e}) = {got:e}, std = {want:e}, {d} ulp > {bound}");
    }

    #[test]
    fn sqrt_matches_std() {
        for x in [0.0, 1.0, 2.0, 3.25, 1e30, 1e-30, f64::MAX, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(sqrt(x).to_bits(), f64::sqrt(x).to_bits(), "{x}");
        }
        assert!(sqrt(f64::NAN).is_nan());
        assert!(sqrt(-4.0).is_nan());
        assert_eq!(sqrt(-0.0).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn trunc_rounds_toward_zero() {
        assert_eq!(trunc(0.0), 0.0);
        assert_eq!(trunc(-0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(trunc(1.5), 1.0);
        assert_eq!(trunc(-1.5), -1.0);
        assert_eq!(trunc(0.5), 0.0);
        assert_eq!(trunc(-0.5).to_bits(), (-0.0f64).to_bits());
        assert_eq!(trunc(3.0), 3.0);
        assert_eq!(trunc(-3.0), -3.0);
        assert_eq!(trunc(1e20), 1e20);
        assert_eq!(trunc(f64::INFINITY), f64::INFINITY);
        assert!(trunc(f64::NAN).is_nan());
        assert_eq!(trunc(4503599627370496.5), 4503599627370496.0);
        assert_eq!(trunc(-4503599627370496.5), -4503599627370496.0);
        assert_eq!(trunc(9007199254740992.0), 9007199254740992.0);
    }

    #[test]
    fn modf_splits() {
        let mut i = 0.0;
        assert_eq!(modf(1.5, &mut i), 0.5);
        assert_eq!(i, 1.0);
        assert_eq!(modf(-1.5, &mut i), -0.5);
        assert_eq!(i, -1.0);
        assert_eq!(modf(0.5, &mut i), 0.5);
        assert_eq!(i, 0.0);
        assert_eq!(modf(3.0, &mut i), 0.0);
        assert_eq!(i, 3.0);
        assert_eq!(modf(1e20 + 5.0, &mut i), 0.0);
        assert_eq!(i, 1e20);
        // C ABI special cases: signed zero fraction, infinity and
        // NaN propagate through both parts.
        assert_eq!(modf(-0.5, &mut i).to_bits(), (-0.5f64).to_bits());
        assert_eq!(i.to_bits(), (-0.0f64).to_bits());
        assert_eq!(modf(f64::INFINITY, &mut i), 0.0);
        assert_eq!(i, f64::INFINITY);
        assert_eq!(modf(f64::NEG_INFINITY, &mut i).to_bits(), (-0.0f64).to_bits());
        assert_eq!(i, f64::NEG_INFINITY);
        assert!(modf(f64::NAN, &mut i).is_nan());
        assert!(i.is_nan());
        let mut fi = 0.0f32;
        assert_eq!(modff(-1.5, &mut fi), -0.5);
        assert_eq!(fi, -1.0);
    }

    #[test]
    fn rounding_functions() {
        for x in sweep(7, 2000, -100.0, 100.0) {
            assert_eq!(floor(x), x.floor(), "floor {x}");
            assert_eq!(ceil(x), x.ceil(), "ceil {x}");
            assert_eq!(round(x), x.round(), "round {x}");
            assert_eq!(rint(x), x.round_ties_even(), "rint {x}");
            assert_eq!(trunc(x), x.trunc(), "trunc {x}");
        }
        assert_eq!(round(2.5), 3.0);
        assert_eq!(round(-2.5), -3.0);
        assert_eq!(rint(2.5), 2.0);
        assert_eq!(rint(3.5), 4.0);
        assert_eq!(rint(-0.5).to_bits(), (-0.0f64).to_bits());
        assert_eq!(floor(-0.5), -1.0);
        assert_eq!(ceil(-0.5).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn scalbn_frexp_nextafter() {
        for x in sweep(11, 1000, -1e100, 1e100) {
            let (f, e) = frexp(x);
            assert!((0.5..1.0).contains(&fabs(f)), "frexp {x}");
            assert_eq!(scalbn(f, e), x);
        }
        assert_eq!(scalbn(1.0, 1023), f64::from_bits(0x7fe0_0000_0000_0000));
        assert_eq!(scalbn(1.0, 1024), f64::INFINITY);
        assert_eq!(scalbn(1.0, -1074), f64::from_bits(1));
        assert_eq!(scalbn(1.0, -1075), 0.0);
        assert_eq!(scalbn(3.0, -1075), f64::from_bits(2));
        assert_eq!(scalbn(-1.5, 10), -1536.0);
        assert_eq!(nextafter(1.0, 2.0), 1.0 + f64::EPSILON);
        assert_eq!(nextafter(1.0, 0.0), 1.0 - f64::EPSILON / 2.0);
        assert_eq!(nextafter(0.0, -1.0), -f64::from_bits(1));
        assert_eq!(nextafter(f64::MAX, f64::INFINITY), f64::INFINITY);
    }

    /// Regression cases from review of PR #237 (Dot and @codex):
    /// every one of these was wrong or non-terminating in the
    /// hand-written provider this module replaced.
    #[test]
    fn review_regressions() {
        // fmod/remainder with a quotient that overflows f64 used
        // to loop forever; the result is exact.
        assert_eq!(fmod(1e300, 1e-300).to_bits(), (1e300f64 % 1e-300).to_bits());
        assert_eq!(fmod(-1e300, 1e-300).to_bits(), (-1e300f64 % 1e-300).to_bits());
        assert_eq!(fmod(f64::MAX, f64::from_bits(1)).to_bits(), 0.0f64.to_bits());
        assert_eq!(remainder(1e300, 1e-300).to_bits(), (1e300f64 % 1e-300).to_bits());
        // Remainder tie detection with a subnormal divisor: an
        // exact zero remainder is zero, not a halfway case.
        let min_sub = f64::from_bits(1);
        assert_eq!(remainder(min_sub, min_sub), 0.0);
        assert_eq!(remainder(3.0 * min_sub, 2.0 * min_sub), -min_sub);
        assert_eq!(remainder(5.0 * min_sub, 2.0 * min_sub), min_sub);
        // scalbn/ldexp at the full C int exponent range: no i32
        // overflow, correct signed overflow/underflow.
        assert_eq!(scalbn(f64::MAX, i32::MAX), f64::INFINITY);
        assert_eq!(scalbn(-f64::MAX, i32::MAX), f64::NEG_INFINITY);
        assert_eq!(scalbn(1.0, i32::MAX), f64::INFINITY);
        assert_eq!(scalbn(1.0, i32::MIN), 0.0);
        assert_eq!(scalbn(-1.0, i32::MIN).to_bits(), (-0.0f64).to_bits());
        assert_eq!(scalbn(min_sub, i32::MAX), f64::INFINITY);
        assert_eq!(scalbn(min_sub, i32::MIN), 0.0);
        assert_eq!(ldexp(1.5, i32::MAX), f64::INFINITY);
        assert_eq!(ldexp(1.5, i32::MIN), 0.0);
        assert_eq!(scalbnf(1.0, i32::MAX), f32::INFINITY);
        assert_eq!(scalbnf(-1.0, i32::MIN).to_bits(), (-0.0f32).to_bits());
        // pow: negative integer exponent whose positive-power
        // intermediate overflows but whose reciprocal is a
        // representable subnormal.
        let p = pow(1e155, -2.0);
        assert!(p > 0.0 && p < f64::MIN_POSITIVE, "pow(1e155,-2) = {p:e}");
        assert_ulp("pow neg int", p, 1e155f64.powf(-2.0), 2, 1e155);
        // pow: infinite base with a fractional exponent is not a
        // domain error.
        assert_eq!(pow(f64::NEG_INFINITY, 0.5), f64::INFINITY);
        assert_eq!(pow(f64::NEG_INFINITY, -0.5), 0.0);
        assert_eq!(pow(f64::NEG_INFINITY, 3.0), f64::NEG_INFINITY);
        assert_eq!(pow(f64::NEG_INFINITY, -3.0).to_bits(), (-0.0f64).to_bits());
        // atanh near -1 keeps odd symmetry and full precision.
        // Asserted against the known value, not std: glibc's
        // atanh (the host oracle) is itself inaccurate here,
        // returning -18.36840028483855 for this input.
        let x = -0.9999999999999999;
        assert_ulp("atanh near -1", atanh(x), -18.714973875118524, 2, x);
        assert_eq!(atanh(x), -atanh(-x));
        // Signed zero survives the odd functions.
        for (name, got) in [
            ("atan", atan(-0.0)),
            ("asin", asin(-0.0)),
            ("log1p", log1p(-0.0)),
            ("atanh", atanh(-0.0)),
            ("sinh", sinh(-0.0)),
            ("tanh", tanh(-0.0)),
            ("cbrt", cbrt(-0.0)),
            ("expm1", expm1(-0.0)),
            ("sin", sin(-0.0)),
            ("tan", tan(-0.0)),
        ] {
            assert_eq!(got.to_bits(), (-0.0f64).to_bits(), "{name}(-0.0)");
        }
        assert_eq!(atanf(-0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(log1pf(-0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(atanhf(-0.0).to_bits(), (-0.0f32).to_bits());
    }

    /// nextafterf steps one float ulp (it used to route through
    /// f64 and return its input unchanged).
    #[test]
    fn nextafterf_adjacency() {
        assert_eq!(nextafterf(1.0, 2.0).to_bits(), 0x3f80_0001);
        assert_eq!(nextafterf(1.0, 0.0).to_bits(), 0x3f7f_ffff);
        assert_eq!(nextafterf(0.0, 1.0).to_bits(), 1);
        assert_eq!(nextafterf(0.0, -1.0).to_bits(), 0x8000_0001);
        assert_eq!(nextafterf(-0.0, 1.0).to_bits(), 1);
        assert_eq!(nextafterf(f32::MAX, f32::INFINITY), f32::INFINITY);
        assert_eq!(nextafterf(f32::INFINITY, 0.0), f32::MAX);
        assert_eq!(nextafterf(1.0, 1.0), 1.0);
        assert!(nextafterf(f32::NAN, 1.0).is_nan());
    }

    #[test]
    fn fmod_and_remainder_exact() {
        for x in sweep(13, 500, -1e6, 1e6) {
            for y in [3.0, -7.25, 0.1, 12345.678] {
                assert_eq!(fmod(x, y).to_bits(), (x % y).to_bits(), "fmod {x} {y}");
            }
        }
        assert_eq!(fmod(5.0, 3.0), 2.0);
        assert_eq!(fmod(-5.0, 3.0), -2.0);
        assert_eq!(fmod(1e300, 7.0), 1e300 % 7.0);
        assert!(fmod(f64::INFINITY, 2.0).is_nan());
        assert!(fmod(2.0, 0.0).is_nan());
        assert_eq!(remainder(5.0, 3.0), -1.0);
        assert_eq!(remainder(4.5, 3.0), -1.5);
        assert_eq!(remainder(7.5, 3.0), 1.5);
        assert_eq!(remainder(-5.0, 3.0), 1.0);
    }

    #[test]
    fn exp_family_accuracy() {
        for x in sweep(17, 4000, -700.0, 700.0) {
            assert_ulp("exp", exp(x), x.exp(), 2, x);
        }
        for x in sweep(19, 4000, -1000.0, 1000.0) {
            assert_ulp("exp2", exp2(x), x.exp2(), 2, x);
        }
        for x in sweep(23, 2000, -300.0, 300.0) {
            assert_ulp("exp10", exp10(x), 10f64.powf(x), 4, x);
        }
        for x in sweep(29, 4000, -50.0, 50.0) {
            assert_ulp("expm1", expm1(x), x.exp_m1(), 2, x);
        }
        for x in sweep(31, 2000, -1e-8, 1e-8) {
            assert_ulp("expm1 tiny", expm1(x), x.exp_m1(), 1, x);
        }
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(1000.0), f64::INFINITY);
        assert_eq!(exp(-1000.0), 0.0);
        assert_eq!(exp2(10.0), 1024.0);
        assert_eq!(exp2(-1074.0), f64::from_bits(1));
        assert_eq!(expm1(0.0), 0.0);
        assert_eq!(expm1(-0.0).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn log_family_accuracy() {
        for x in sweep(37, 4000, 1e-300, 1e300) {
            assert_ulp("log", log(x), x.ln(), 2, x);
            assert_ulp("log2", log2(x), x.log2(), 2, x);
            assert_ulp("log10", log10(x), x.log10(), 2, x);
        }
        for x in sweep(41, 4000, -0.999999, 100.0) {
            assert_ulp("log1p", log1p(x), x.ln_1p(), 2, x);
        }
        for x in sweep(43, 2000, -1e-8, 1e-8) {
            assert_ulp("log1p tiny", log1p(x), x.ln_1p(), 1, x);
        }
        assert_eq!(log(1.0), 0.0);
        assert_eq!(log(0.0), f64::NEG_INFINITY);
        assert!(log(-1.0).is_nan());
        assert_eq!(log2(8.0), 3.0);
        assert_eq!(log10(1000.0), 3.0);
        assert_eq!(log1p(0.0), 0.0);
        assert_eq!(log1p(-1.0), f64::NEG_INFINITY);
    }

    #[test]
    fn trig_accuracy() {
        for x in sweep(47, 6000, -100.0, 100.0) {
            assert_ulp("sin", sin(x), x.sin(), 2, x);
            assert_ulp("cos", cos(x), x.cos(), 2, x);
            assert_ulp("tan", tan(x), x.tan(), 4, x);
            let (s, c) = sincos(x);
            assert_ulp("sincos sin", s, x.sin(), 2, x);
            assert_ulp("sincos cos", c, x.cos(), 2, x);
        }
        // Large arguments, well past where a naive pi/2
        // reduction loses all precision.
        for scale in [1e6, 1e12, 1e15, 1e16, 1e50, 1e100, 1e300] {
            for x in sweep(53, 500, -scale, scale) {
                assert_ulp("sin large", sin(x), x.sin(), 2, x);
                assert_ulp("cos large", cos(x), x.cos(), 2, x);
            }
        }
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(sin(-0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(cos(0.0), 1.0);
        assert!(sin(f64::INFINITY).is_nan());
        assert!(cos(f64::NEG_INFINITY).is_nan());
        assert!(tan(f64::INFINITY).is_nan());
    }

    #[test]
    fn inverse_trig_accuracy() {
        for x in sweep(59, 4000, -1000.0, 1000.0) {
            assert_ulp("atan", atan(x), x.atan(), 4, x);
        }
        for x in sweep(61, 4000, -1.0, 1.0) {
            assert_ulp("asin", asin(x), x.asin(), 4, x);
            assert_ulp("acos", acos(x), x.acos(), 4, x);
        }
        for y in sweep(67, 1000, -100.0, 100.0) {
            for x in [-10.0, -1.0, -0.001, 0.001, 1.0, 10.0] {
                assert_ulp("atan2", atan2(y, x), y.atan2(x), 4, y);
            }
        }
        assert_ulp("asin(1)", asin(1.0), 1.0f64.asin(), 1, 1.0);
        assert_eq!(acos(1.0), 0.0);
        assert_ulp("acos(-1)", acos(-1.0), core::f64::consts::PI, 1, -1.0);
        assert!(asin(2.0).is_nan());
        assert_ulp("atan2(0,-1)", atan2(0.0, -1.0), core::f64::consts::PI, 1, 0.0);
        assert_ulp("atan2(-0,-1)", atan2(-0.0, -1.0), -core::f64::consts::PI, 1, -0.0);
        assert_ulp("atan2(1,0)", atan2(1.0, 0.0), core::f64::consts::FRAC_PI_2, 1, 1.0);
        assert_eq!(atan2(0.0, 0.0), 0.0);
        assert_ulp(
            "atan2(inf,-inf)",
            atan2(f64::INFINITY, f64::NEG_INFINITY),
            3.0 * core::f64::consts::FRAC_PI_4,
            2,
            f64::INFINITY,
        );
    }

    #[test]
    fn hyperbolic_accuracy() {
        for x in sweep(71, 4000, -700.0, 700.0) {
            assert_ulp("sinh", sinh(x), x.sinh(), 4, x);
            assert_ulp("cosh", cosh(x), x.cosh(), 4, x);
        }
        for x in sweep(73, 4000, -20.0, 20.0) {
            assert_ulp("tanh", tanh(x), x.tanh(), 4, x);
            assert_ulp("asinh", asinh(x), x.asinh(), 4, x);
        }
        for x in sweep(79, 2000, 1.0, 1000.0) {
            assert_ulp("acosh", acosh(x), x.acosh(), 4, x);
        }
        for x in sweep(83, 2000, -0.999999, 0.999999) {
            // Against the ln1p identity, not std atanh: near
            // -1 the host oracle (glibc) is the inaccurate
            // side; see review_regressions.
            let want = 0.5 * (x.ln_1p() - (-x).ln_1p());
            assert_ulp("atanh", atanh(x), want, 4, x);
        }
        assert_eq!(sinh(0.0), 0.0);
        assert_eq!(cosh(0.0), 1.0);
        assert_eq!(tanh(100.0), 1.0);
        assert_eq!(sinh(1000.0), f64::INFINITY);
        assert!(acosh(0.5).is_nan());
        assert_eq!(atanh(1.0), f64::INFINITY);
    }

    #[test]
    fn pow_hypot_cbrt_accuracy() {
        for x in sweep(89, 2000, 0.001, 1000.0) {
            for y in [-7.5, -1.0, -0.5, 0.5, 2.0, 3.0, 10.25, 64.0, 100.5] {
                assert_ulp("pow", pow(x, y), x.powf(y), 8, x);
            }
        }
        for x in sweep(97, 2000, -1e150, 1e150) {
            assert_ulp("cbrt", cbrt(x), x.cbrt(), 2, x);
            assert_ulp("hypot", hypot(x, x / 3.0), x.hypot(x / 3.0), 2, x);
        }
        assert_eq!(pow(2.0, 10.0), 1024.0);
        assert_eq!(pow(9.0, 0.5), 3.0);
        assert_eq!(pow(-2.0, 3.0), -8.0);
        assert_eq!(pow(-2.0, 2.0), 4.0);
        assert!(pow(-2.0, 0.5).is_nan());
        assert_eq!(pow(0.0, 0.0), 1.0);
        assert_eq!(pow(f64::NAN, 0.0), 1.0);
        assert_eq!(pow(1.0, f64::NAN), 1.0);
        assert_eq!(pow(0.0, -1.0), f64::INFINITY);
        assert_eq!(pow(-0.0, -3.0), f64::NEG_INFINITY);
        assert_eq!(pow(-0.0, 3.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(cbrt(27.0), 3.0);
        assert_eq!(cbrt(-8.0), -2.0);
        assert_eq!(hypot(3.0, 4.0), 5.0);
        assert_eq!(hypot(f64::INFINITY, f64::NAN), f64::INFINITY);
    }
}
