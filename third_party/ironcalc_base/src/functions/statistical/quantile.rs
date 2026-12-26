//! Bounded quantiles and large-parameter tails for worksheet distributions.
//!
//! statrs computes these with `inv_beta_reg` (Algorithm AS 64). Its Newton loop divides the step by 3 without limit
//! when the derivative overflows, which happens for shape parameters near 1E10 (`exp((1 - a) ln p)` is infinite). The
//! loop then never ends, and F.INV(0.25,1E10,5), T.INV(0.25,1E10) and CONFIDENCE.T with a large size froze the
//! application (bugs/workbook-fn-inverse-distribution-hang.md, 168). The search here always ends: at most `MAX_STEPS`
//! halvings of an interval whose ends bracket the quantile.

use statrs::distribution::{ContinuousCDF, Normal};

fn normal_point(p: f64) -> f64 {
    Normal::standard().inverse_cdf(p)
}

// Cornish-Fisher expansion for Gamma(shape, 1), through order 1/shape.
pub(super) fn large_gamma_point(p: f64, shape: f64) -> f64 {
    gamma_from_normal(normal_point(p), shape)
}

fn gamma_from_normal(z: f64, shape: f64) -> f64 {
    let r = shape.sqrt();
    shape + r * z + (z * z - 1.0) / 3.0 + z * (z * z - 7.0) / (36.0 * r)
        - (3.0 * z.powi(4) + 7.0 * z * z - 16.0) / (810.0 * shape)
}

// Invert the same expansion on the central interval. Outside the interval
// the smaller tail is already below double precision's normal range.
pub(super) fn large_gamma(x: f64, shape: f64) -> (f64, f64, f64) {
    let r = shape.sqrt();
    let mut z = (x - shape) / r;
    if z.abs() > 42.0 {
        return if z < 0.0 {
            (0.0, 1.0, 0.0)
        } else {
            (1.0, 0.0, 0.0)
        };
    }
    let derivative = |z: f64| {
        r + 2.0 * z / 3.0 + (3.0 * z * z - 7.0) / (36.0 * r)
            - (12.0 * z.powi(3) + 14.0 * z) / (810.0 * shape)
    };
    for _ in 0..5 {
        z -= (gamma_from_normal(z, shape) - x) / derivative(z);
    }
    let t = z * std::f64::consts::FRAC_1_SQRT_2;
    (
        0.5 * libm::erfc(-t),
        0.5 * libm::erfc(t),
        (-0.5 * z * z).exp() / (std::f64::consts::TAU.sqrt() * derivative(z)),
    )
}

/// Upper bound on bisection steps. Halving a bracket of width 2^1024 down to one unit in the last place needs about 2100.
const MAX_STEPS: usize = 2200;

/// The x in `[lo, hi]` with `cdf(x)` equal to `p`, given `cdf(lo) <= p <= cdf(hi)`.
fn bisect(p: f64, cdf: impl Fn(f64) -> f64, mut lo: f64, mut hi: f64) -> f64 {
    for _ in 0..MAX_STEPS {
        let mid = lo + (hi - lo) / 2.0;
        if mid <= lo || mid >= hi {
            break;
        }
        if cdf(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo + (hi - lo) / 2.0
}

/// Quantile of a distribution on the whole line, symmetric about 0, whose cdf is `cdf`. Returns an infinity when no finite
/// bracket is found. The cdf resolves small probabilities better than those near 1, so callers with a small upper tail pass
/// that tail and negate the result.
pub(crate) fn quantile_on_line(p: f64, cdf: impl Fn(f64) -> f64 + Copy) -> f64 {
    if p == 0.5 {
        return 0.0;
    }
    let mut lo = -1.0_f64;
    for _ in 0..1024 {
        if cdf(lo) <= p {
            break;
        }
        lo *= 2.0;
        if !lo.is_finite() {
            return f64::NEG_INFINITY;
        }
    }
    let mut hi = 1.0_f64;
    for _ in 0..1024 {
        if cdf(hi) >= p {
            break;
        }
        hi *= 2.0;
        if !hi.is_finite() {
            return f64::INFINITY;
        }
    }
    bisect(p, cdf, lo, hi)
}

// For strongly unequal shapes the usual beta continued fraction loses digits
// in ln Gamma(a+b)-ln Gamma(b). Transform t = -b ln(1-x) and integrate
// the expansion of ((1-exp(-t/b))/(t/b))^(a-1) against Gamma(a,1).
fn gamma_limit(x: f64, a: f64, b: f64) -> (f64, f64, f64) {
    use statrs::function::gamma::{gamma_lr, gamma_ur, ln_gamma};
    if x <= 0.0 {
        return (0.0, 1.0, 0.0);
    }
    if x >= 1.0 {
        return (1.0, 0.0, 0.0);
    }
    let t = -b * (-x).ln_1p();
    if t > 2048.0 {
        return (1.0, 0.0, 0.0);
    }
    let k = a - 1.0;
    let density = (k * t.ln() - t - ln_gamma(a)).exp();
    let correction = t
        * density
        * (k / (2.0 * b) + k * (6.0 * a * k - (3.0 * a - 2.0) * (a + 1.0 + t)) / (24.0 * b * b));
    let pdf = density * (b + k * (a - t) / 2.0) / (1.0 - x);
    (
        (gamma_lr(a, t) + correction).clamp(0.0, 1.0),
        (gamma_ur(a, t) - correction).clamp(0.0, 1.0),
        pdf,
    )
}

// Keep both x and its complement. Forming 1-x after rounding a large
// F ratio would throw away the significant bits of the smaller tail.
pub(super) fn large_beta(x: f64, y: f64, a: f64, b: f64) -> (f64, f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0, 0.0);
    }
    if y <= 0.0 {
        return (1.0, 0.0, 0.0);
    }
    if a <= 128.0 {
        return gamma_limit(x, a, b);
    }
    if b <= 128.0 {
        let (q, p, pdf) = gamma_limit(y, b, a);
        return (p, q, pdf);
    }
    // Stirling ratios about the mean avoid subtracting large log-gammas.
    let correction = |v: f64| (1.0 / 12.0 - 1.0 / (360.0 * v * v)) / v;
    let sum = a + b;
    let delta = x.mul_add(b, -y * a);
    let log_factor = a * (delta / a).ln_1p()
        + b * (-delta / b).ln_1p()
        + 0.5 * (a * b / (sum * std::f64::consts::TAU)).ln()
        + correction(sum)
        - correction(a)
        - correction(b);
    let factor = log_factor.exp();
    let density = factor / (x * y);
    if a == b && x == y {
        return (0.5, 0.5, density);
    }
    let reflect = x * (b + 1.0) > y * (a + 1.0);
    let (x, a, b) = if reflect { (y, b, a) } else { (x, a, b) };
    // Modified Lentz evaluation of the incomplete beta continued fraction.
    let nonzero = |v: f64| if v.abs() < 1e-290 { 1e-290 } else { v };
    let mut c = 1.0;
    let mut d = 1.0 / nonzero(1.0 - sum * x / (a + 1.0));
    let mut fraction = d;
    for k in 1..=16384 {
        let k = k as f64;
        let j = a + 2.0 * k;
        let prior = fraction;
        for term in [
            k * (b - k) * x / ((j - 1.0) * j),
            -(a + k) * (sum + k) * x / (j * (j + 1.0)),
        ] {
            d = 1.0 / nonzero(1.0 + term * d);
            c = nonzero(1.0 + term / c);
            fraction *= c * d;
        }
        if (fraction - prior).abs() <= 4.0 * f64::EPSILON * fraction.abs() {
            break;
        }
    }
    let tail = (factor * fraction / a).clamp(0.0, 1.0);
    if reflect {
        (1.0 - tail, tail, density)
    } else {
        (tail, 1.0 - tail, density)
    }
}

pub(super) fn large_f_cdf(x: f64, d1: f64, d2: f64) -> Option<(f64, f64, f64)> {
    let (a, b) = (d1 / 2.0, d2 / 2.0);
    if a.max(b) < 100000.0 || x <= 0.0 {
        return None;
    }
    let z = 1.0 / (1.0 + b / a / x);
    let y = 1.0 / (1.0 + a / b * x);
    let (p, q, pdf) = large_beta(z, y, a, b);
    Some((p, q, pdf * z * y / x))
}

// AS 109 starting point with a normal quantile. Excel stops when the
// correction in beta space falls below one unit near 1, before applying it.
fn asymmetric_beta_point(p: f64, a: f64, b: f64) -> f64 {
    let z = -normal_point(p);
    let r = (z * z - 3.0) / 6.0;
    let s = 1.0 / (2.0 * a - 1.0);
    let t = 1.0 / (2.0 * b - 1.0);
    let h = 2.0 / (s + t);
    let w = z * (h + r).sqrt() / h - (t - s) * (r + (5.0 - 4.0 / h) / 6.0);
    let mut x = a / (a + b * (2.0 * w).exp());
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..100 {
        let (value, _, pdf) = large_beta(x, 1.0 - x, a, b);
        let step = (value - p) / pdf;
        if value == p || step.abs() < 1e-16 {
            return x;
        }
        if value < p {
            lo = x;
        } else {
            hi = x;
        }
        let next = x - step;
        x = if next > lo && next < hi {
            next
        } else {
            lo + (hi - lo) * 0.5
        };
        if x == lo || x == hi {
            break;
        }
    }
    x
}

pub(super) fn beta_point(p: f64, a: f64, b: f64) -> f64 {
    if p > 0.5 {
        return 1.0 - beta_point(1.0 - p, b, a);
    }
    if a.min(b) >= 100000.0 {
        let total = a + b;
        let mean = a / total;
        let sd = (mean * (1.0 - mean) / (total + 1.0)).sqrt();
        let skew = 2.0 * (b - a) / ((total + 2.0) * total * sd);
        let kurtosis = 6.0 * ((a - b).powi(2) * (total + 1.0) / (a * b) - (total + 2.0))
            / ((total + 2.0) * (total + 3.0));
        let z = normal_point(p);
        return mean
            + sd * (z + skew * (z * z - 1.0) / 6.0 + kurtosis * z * (z * z - 3.0) / 24.0
                - skew * skew * z * (2.0 * z * z - 5.0) / 36.0);
    }
    if a.max(b) >= 100000.0 {
        if a.min(b) > 1.0 && p > 1e-12 {
            return asymmetric_beta_point(p, a, b);
        }
        if a.min(b) > 128.0 {
            return bisect(p, |x| large_beta(x, 1.0 - x, a, b).0, 0.0, 1.0);
        }
        if a < b {
            return bisect(p, |x| gamma_limit(x, a, b).0, 0.0, 1.0);
        }
        return 1.0 - bisect(-p, |x| -gamma_limit(x, b, a).1, 0.0, 1.0);
    }
    bisect(p, |x| statrs::function::beta::beta_reg(a, b, x), 0.0, 1.0)
}

pub(super) fn f_point(p: f64, d1: f64, d2: f64, right: bool) -> f64 {
    if p == 0.0 {
        return if right { f64::INFINITY } else { 0.0 };
    }
    if p > 0.5 {
        return f_point(1.0 - p, d1, d2, !right);
    }
    let (a, b) = if right { (d2, d1) } else { (d1, d2) };
    let t = beta_point(p, a / 2.0, b / 2.0);
    if right {
        a / b * (1.0 - t) / t
    } else {
        b / a * t / (1.0 - t)
    }
}

pub(super) fn student_cdf(x: f64, df: f64) -> f64 {
    // First two terms of the expansion of Student's t about a normal CDF.
    let z = x.abs();
    let tail = if z > 40.0 {
        0.0
    } else {
        let u = z * z;
        let density = (-u / 2.0).exp() / std::f64::consts::TAU.sqrt();
        0.5 * libm::erfc(z * std::f64::consts::FRAC_1_SQRT_2)
            + density
                * z
                * ((u + 1.0) / (4.0 * df)
                    + (3.0 * u * u * u - 7.0 * u * u - 5.0 * u - 3.0) / (96.0 * df * df))
    };
    if x < 0.0 {
        tail
    } else {
        1.0 - tail
    }
}

pub(super) fn student_point(p: f64, df: f64) -> f64 {
    if p == 0.5 {
        return 0.0;
    }
    let z = normal_point(p);
    let u = z * z;
    let x = z * (1.0 + (u + 1.0) / (4.0 * df) + (5.0 * u * u + 16.0 * u + 3.0) / (96.0 * df * df));
    // Excel converts the rounded beta quantile back through 1/q - 1.
    let q = 1.0 - x * x / (df + x * x);
    if q == 1.0 {
        return x;
    }
    ((1.0 / q - 1.0) * df).sqrt().copysign(z)
}
