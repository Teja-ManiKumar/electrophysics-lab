//! Pure-Rust IEEE-754 deterministic transcendentals (`det_ln`, `det_exp`, `det_powf`, `det_tanh`).
//!
//! Eliminates cross-target 1-ULP divergence between platform `libm` implementations
//! (MSVC `ucrtbase`, Linux `glibc`, macOS `libSystem`, and `wasm32-unknown-unknown`)
//! using only IEEE-754 basic arithmetic (`+`, `-`, `*`, `/`, `sqrt`) and bit operations.

#![forbid(unsafe_code)]

const LN2_HI: f64 = f64::from_bits(0x3fe6_2e42_fee0_0000);
const LN2_LO: f64 = f64::from_bits(0x3dea_39ef_3579_3c76);
const INV_LN2: f64 = std::f64::consts::LOG2_E;
const SQRT_2: f64 = std::f64::consts::SQRT_2;

/// Scale `x` by `2^k` using exact IEEE-754 exponent construction.
#[inline]
fn ldexp_det(x: f64, k: i32) -> f64 {
    if (-1022..=1023).contains(&k) {
        let scale = f64::from_bits(((k + 1023) as u64) << 52);
        x * scale
    } else if k > 1023 {
        let s1 = f64::from_bits(((512 + 1023) as u64) << 52);
        let k2 = (k - 512).min(1023);
        let s2 = f64::from_bits(((k2 + 1023) as u64) << 52);
        (x * s1) * s2
    } else {
        let s1 = f64::from_bits(((-512 + 1023) as u64) << 52);
        let k2 = (k + 512).max(-1022);
        let s2 = f64::from_bits(((k2 + 1023) as u64) << 52);
        (x * s1) * s2
    }
}

/// Cross-platform bit-exact natural logarithm (`ln(x)`).
pub fn det_ln(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f64::INFINITY;
    }
    if x == 1.0 {
        return 0.0;
    }

    let mut bits = x.to_bits();
    let mut e: i32 = 0;
    if bits < (1u64 << 52) {
        let scaled = x * 18_014_398_509_481_984.0; // 2^54
        bits = scaled.to_bits();
        e -= 54;
    }
    e += ((bits >> 52) & 0x7FF) as i32 - 1023;
    let mut m = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | 0x3FF0_0000_0000_0000);
    if m > SQRT_2 {
        m *= 0.5;
        e += 1;
    }

    let t = (m - 1.0) / (m + 1.0);
    let s = t * t;
    let mut poly = 1.0 / 23.0;
    poly = 1.0 / 21.0 + s * poly;
    poly = 1.0 / 19.0 + s * poly;
    poly = 1.0 / 17.0 + s * poly;
    poly = 1.0 / 15.0 + s * poly;
    poly = 1.0 / 13.0 + s * poly;
    poly = 1.0 / 11.0 + s * poly;
    poly = 1.0 / 9.0 + s * poly;
    poly = 1.0 / 7.0 + s * poly;
    poly = 1.0 / 5.0 + s * poly;
    poly = 1.0 / 3.0 + s * poly;
    poly = 1.0 + s * poly;
    let ln_m = 2.0 * t * poly;

    let ef = e as f64;
    (ef * LN2_HI) + (ef * LN2_LO + ln_m)
}

/// Cross-platform bit-exact exponential (`exp(x)`).
pub fn det_exp(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x > 709.782_712_893_384 {
        return f64::INFINITY;
    }
    if x < -745.133_219_101_941_2 {
        return 0.0;
    }
    if x == 0.0 {
        return 1.0;
    }

    let k = if x >= 0.0 {
        (x * INV_LN2 + 0.5) as i32
    } else {
        (x * INV_LN2 - 0.5) as i32
    };
    let kf = k as f64;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;

    let mut p = 1.0 / 1_307_674_368_000.0; // 1 / 15!
    p = 1.0 / 87_178_291_200.0 + r * p; // 1 / 14!
    p = 1.0 / 6_227_020_800.0 + r * p; // 1 / 13!
    p = 1.0 / 479_001_600.0 + r * p; // 1 / 12!
    p = 1.0 / 39_916_800.0 + r * p; // 1 / 11!
    p = 1.0 / 3_628_800.0 + r * p; // 1 / 10!
    p = 1.0 / 362_880.0 + r * p; // 1 / 9!
    p = 1.0 / 40_320.0 + r * p; // 1 / 8!
    p = 1.0 / 5_040.0 + r * p; // 1 / 7!
    p = 1.0 / 720.0 + r * p; // 1 / 6!
    p = 1.0 / 120.0 + r * p; // 1 / 5!
    p = 1.0 / 24.0 + r * p; // 1 / 4!
    p = 1.0 / 6.0 + r * p; // 1 / 3!
    p = 0.5 + r * p; // 1 / 2!
    p = 1.0 + r * p;
    p = 1.0 + r * p;

    ldexp_det(p, k)
}

/// Cross-platform bit-exact power (`base^exp`) for non-negative `base`.
pub fn det_powf(base: f64, exp: f64) -> f64 {
    if exp == 0.0 || base == 1.0 {
        return 1.0;
    }
    if base.is_nan() || exp.is_nan() {
        return f64::NAN;
    }
    if base == 0.0 {
        return if exp > 0.0 { 0.0 } else { f64::INFINITY };
    }
    if base < 0.0 {
        return f64::NAN;
    }
    if exp == 0.5 {
        return base.sqrt();
    }
    if exp == -0.5 {
        return 1.0 / base.sqrt();
    }
    if exp == -1.5 {
        return 1.0 / (base * base.sqrt());
    }
    det_exp(exp * det_ln(base))
}

/// Cross-platform bit-exact hyperbolic tangent (`tanh(x)`).
pub fn det_tanh(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x == 0.0 {
        return x;
    }
    let ax = x.abs();
    if ax >= 20.0 {
        return if x.is_sign_positive() { 1.0 } else { -1.0 };
    }
    let res = if ax < 1e-4 {
        let x2 = ax * ax;
        ax * (1.0 - x2 / 3.0 + (2.0 / 15.0) * x2 * x2 - (17.0 / 315.0) * x2 * x2 * x2)
    } else {
        let e2 = det_exp(-2.0 * ax);
        (1.0 - e2) / (1.0 + e2)
    };
    if x.is_sign_positive() {
        res
    } else {
        -res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn det_ln_exp_powf_tanh_match_std_to_machine_precision() {
        for &x in &[
            1e-12_f64,
            0.25,
            std::f64::consts::FRAC_1_SQRT_2,
            1.0,
            std::f64::consts::SQRT_2,
            3.344,
            12.5,
            1e6,
        ] {
            let err = (det_ln(x) - x.ln()).abs();
            assert!(err <= 1e-14 * x.ln().abs().max(1.0), "ln({x}) err={err}");
        }
        for &x in &[-20.0_f64, -1.5, -0.1, 0.0, 0.34, 1.0, 5.5, 25.0] {
            let ref_v = x.exp();
            let err = (det_exp(x) - ref_v).abs();
            assert!(err <= 1e-14 * ref_v.max(1.0), "exp({x}) err={err}");
        }
        let p = det_powf(42.5, 0.725);
        let p_ref = 42.5_f64.powf(0.725);
        assert!((p - p_ref).abs() <= 1e-13 * p_ref);

        for &x in &[
            -25.0_f64,
            -2.5,
            -0.5,
            -1e-5,
            0.0,
            1e-5,
            1.0 / 6.0,
            4.0 / 3.0,
            25.0,
        ] {
            let err = (det_tanh(x) - x.tanh()).abs();
            assert!(err <= 1e-14, "tanh({x}) err={err}");
        }
    }
}
