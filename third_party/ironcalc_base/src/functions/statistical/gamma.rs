use statrs::distribution::{Continuous, ContinuousCDF, Gamma};
use statrs::function::gamma::{gamma, ln_gamma};

use crate::expressions::types::CellReferenceIndex;
use crate::{
    calc_result::CalcResult, expressions::parser::Node, expressions::token::Error, model::Model,
};

/// The `x` whose `cdf` is `p`, for GAMMA.INV: Newton steps kept in a bracket, as in statrs' `Gamma::inverse_cdf`, but ending
/// only on an exact hit, a Newton step of a few units in the last place, or a bracket that narrow.
///
/// statrs ends once two iterates lie within 1e-9 of each other, and bisects when a Newton step lands on an end of the bracket.
/// A last-place difference in the platform's `exp`, `ln` or `pow` then picks between a Newton step onto the root and bisection
/// steps that stop up to 1e-9 short of it: GAMMA.INV(0.5,2,2) gave Excel's 3.3566939800333215 on Windows 11 and
/// 3.356693979317911 on Linux, macOS and Windows Server 2022 (bugs/release-ci-tests.md).
fn gamma_quantile(dist: &Gamma, p: f64) -> f64 {
    quantile(p, |x| dist.cdf(x), |x| dist.pdf(x))
}

/// The `x` in (0, inf) whose `cdf` is `p`, `pdf` being the derivative of `cdf` (`gamma_quantile`).
pub(crate) fn quantile(p: f64, cdf: impl Fn(f64) -> f64, pdf: impl Fn(f64) -> f64) -> f64 {
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    // cdf(low) <= p <= cdf(high), found as statrs finds it.
    let (mut low, mut high) = (1.0_f64, 2.0_f64);
    for _ in 0..1075 {
        if low == 0.0 || cdf(low) <= p {
            break;
        }
        low /= 2.0;
    }
    for _ in 0..1024 {
        if !high.is_finite() || cdf(high) >= p {
            break;
        }
        high *= 2.0;
    }
    let close = |a: f64, b: f64| (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs());
    let mut x = (low + high) / 2.0;
    // Bisection alone narrows [2^-1074, 2] to the last place in about 2100 steps.
    for _ in 0..2200 {
        let value = cdf(x);
        if value == p {
            return x;
        }
        if value < p {
            low = x;
        } else {
            high = x;
        }
        let newton = x - (value - p) / pdf(x);
        if newton.is_finite() && newton > low && newton < high {
            if close(newton, x) {
                return newton;
            }
            x = newton;
        } else {
            x = low + (high - low) / 2.0;
            if close(low, high) {
                return x;
            }
        }
    }
    x
}

impl<'a> Model<'a> {
    pub(crate) fn fn_gamma(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        if x < 0.0 && x.floor() == x {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Gamma function".to_string(),
            };
        }
        let result = gamma(x);
        if result.is_nan() || result.is_infinite() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Gamma function".to_string(),
            };
        }
        CalcResult::Number(result)
    }

    pub(crate) fn fn_gamma_dist(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        // GAMMA.DIST(x, alpha, beta, cumulative)
        if args.len() != 4 {
            return CalcResult::new_args_number_error(cell);
        }

        let x = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let alpha = match self.get_number(&args[1], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let beta_scale = match self.get_number(&args[2], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };

        let cumulative = match self.get_boolean(&args[3], cell) {
            Ok(b) => b,
            Err(e) => return e,
        };

        if x < 0.0 {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "x must be >= 0 in GAMMA.DIST".to_string(),
            );
        }
        if alpha <= 0.0 || beta_scale <= 0.0 {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "alpha and beta must be > 0 in GAMMA.DIST".to_string(),
            );
        }

        let rate = 1.0 / beta_scale;

        let dist = match Gamma::new(alpha, rate) {
            Ok(d) => d,
            Err(_) => {
                return CalcResult::new_error(
                    Error::NUM,
                    cell,
                    "Invalid parameters for Gamma distribution".to_string(),
                )
            }
        };

        let result = if alpha >= 100000.0 {
            let (p, _, pdf) = super::quantile::large_gamma(x / beta_scale, alpha);
            if cumulative {
                p
            } else {
                pdf / beta_scale
            }
        } else if cumulative {
            dist.cdf(x)
        } else {
            dist.pdf(x)
        };

        if result.is_nan() || result.is_infinite() {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "Invalid result for GAMMA.DIST".to_string(),
            );
        }

        CalcResult::Number(result)
    }

    pub(crate) fn fn_gamma_inv(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        // GAMMA.INV(probability, alpha, beta)
        if args.len() != 3 {
            return CalcResult::new_args_number_error(cell);
        }

        let p = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let alpha = match self.get_number(&args[1], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let beta_scale = match self.get_number(&args[2], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };

        if !(0.0..=1.0).contains(&p) {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "probability must be in [0,1] in GAMMA.INV".to_string(),
            );
        }

        if alpha <= 0.0 || beta_scale <= 0.0 {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "alpha and beta must be > 0 in GAMMA.INV".to_string(),
            );
        }

        let rate = 1.0 / beta_scale;

        let dist = match Gamma::new(alpha, rate) {
            Ok(d) => d,
            Err(_) => {
                return CalcResult::new_error(
                    Error::NUM,
                    cell,
                    "Invalid parameters for Gamma distribution".to_string(),
                )
            }
        };

        let x = if alpha >= 100000.0 && p > 0.0 && p < 1.0 {
            super::quantile::large_gamma_point(p, alpha) * beta_scale
        } else {
            gamma_quantile(&dist, p)
        };
        if x.is_nan() || x.is_infinite() || x < 0.0 {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "Invalid result for GAMMA.INV".to_string(),
            );
        }

        CalcResult::Number(x)
    }

    pub(crate) fn fn_gamma_ln(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        if x < 0.0 {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Gamma function".to_string(),
            };
        }
        let result = ln_gamma(x);
        if result.is_nan() || result.is_infinite() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Gamma Ln function".to_string(),
            };
        }
        CalcResult::Number(result)
    }

    pub(crate) fn fn_gamma_ln_precise(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> CalcResult {
        self.fn_gamma_ln(args, cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GAMMA.INV(0.5,2,2), Excel 3.3566939800333215, stays within a few units in the last place however the platform rounds
    /// the last place of `cdf` and `pdf` (statrs' solver moved it by 7e-10 for one such difference).
    #[test]
    fn the_quantile_does_not_follow_last_place_differences() {
        let dist = Gamma::new(2.0, 0.5).unwrap();
        let excel = 3.3566939800333215_f64;
        let nudge = |v: f64, k: i64| f64::from_bits((v.to_bits() as i64 + k) as u64);
        for (a, b) in [
            (0, 0),
            (1, 0),
            (-1, 0),
            (0, 1),
            (2, -1),
            (-2, 1),
            (3, 2),
            (-3, -2),
        ] {
            // A nudge that changes from point to point, as another libm's rounding would.
            let cdf = |x: f64| nudge(dist.cdf(x), a * ((x.to_bits() % 3) as i64 - 1));
            let x = quantile(0.5, cdf, |x| nudge(dist.pdf(x), b));
            assert!(
                (x - excel).abs() <= 8.0 * f64::EPSILON * excel,
                "nudge ({a}, {b}): {x:?}"
            );
        }
        assert_eq!(gamma_quantile(&dist, 0.0), 0.0);
        assert_eq!(gamma_quantile(&dist, 1.0), f64::INFINITY);
    }
}
