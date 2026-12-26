use statrs::function::erf::{erf, erfc};

use crate::{
    calc_result::CalcResult,
    expressions::{parser::Node, token::Error, types::CellReferenceIndex},
    model::Model,
};

use super::transcendental::{bessel_i, bessel_k};

// The worksheet uses rational approximations below 8 and amplitude/phase
// polynomials above it. A correctly rounded libm J or Y differs from Excel.
fn polynomial(x: f64, coefficients: &[f64]) -> f64 {
    coefficients.iter().rev().fold(0.0, |acc, c| acc * x + c)
}

#[allow(clippy::approx_constant)]
fn bessel_seed(x: f64, first: bool, second_kind: bool) -> f64 {
    if x >= 8.0 {
        let z = 8.0 / x;
        let y = z * z;
        let (angle, p, q) = if first {
            // The repeated J1 coefficient distinguishes Excel from Y1.
            let tail = 0.000002457520174 - y * 0.000000240337019;
            let c = -0.00003516396496;
            (
                x - 2.356194491,
                1.0 + y
                    * (0.00183105 + y * (c + y * if second_kind { tail } else { c + y * tail })),
                polynomial(
                    y,
                    &[
                        0.04687499995,
                        -0.0002002690873,
                        0.000008449199096,
                        -0.00000088228987,
                        0.000000105787412,
                    ],
                ),
            )
        } else {
            (
                x - 0.785398164,
                polynomial(
                    y,
                    &[
                        1.0,
                        if second_kind {
                            -0.001098628627
                        } else {
                            -0.001098628267
                        },
                        0.00002734510407,
                        -0.000002073370639,
                        0.0000002093887211,
                    ],
                ),
                polynomial(
                    y,
                    &[
                        -0.01562499995,
                        0.0001430488765,
                        -0.000006911147651,
                        0.0000007621095161,
                        if second_kind {
                            -0.0000000934945152
                        } else {
                            -0.0000000934935152
                        },
                    ],
                ),
            )
        };
        let (sin, cos) = (libm::sin(angle), libm::cos(angle));
        return (0.636619772 / x).sqrt()
            * if second_kind {
                sin * p + z * cos * q
            } else {
                cos * p - z * sin * q
            };
    }
    let y = x * x;
    let j = if first {
        x * polynomial(
            y,
            &[
                72362614232.0,
                -7895059235.0,
                242396853.1,
                -2972611.439,
                15704.48260,
                -30.16036606,
            ],
        ) / polynomial(
            y,
            &[
                144725228442.0,
                2300535178.0,
                18583304.74,
                99447.43394,
                376.9991397,
                1.0,
            ],
        )
    } else {
        polynomial(
            y,
            &[
                57568490574.0,
                -13362590354.0,
                651619640.7,
                -11214424.18,
                77392.33017,
                -184.9052456,
            ],
        ) / polynomial(
            y,
            &[
                57568490411.0,
                1029532985.0,
                9494680.718,
                59272.64853,
                267.8532712,
                1.0,
            ],
        )
    };
    if !second_kind {
        return j;
    }
    if first {
        x * polynomial(
            y,
            &[
                -0.4900604943e13,
                0.1275274390e13,
                -0.5153438139e11,
                0.7349264551e9,
                -0.4237922726e7,
                0.8511937935e4,
            ],
        ) / polynomial(
            y,
            &[
                0.2499580570e14,
                0.4244419664e12,
                0.3733650367e10,
                0.2245904002e8,
                0.1020426050e6,
                0.3549632885e3,
                1.0,
            ],
        ) + 0.636619772 * (j * libm::log(x) - 1.0 / x)
    } else {
        polynomial(
            y,
            &[
                -2957821389.0,
                7062834065.0,
                -512359803.6,
                10879881.29,
                -86327.92757,
                228.4622733,
            ],
        ) / polynomial(
            y,
            &[
                40076544269.0,
                745249964.8,
                7189466.438,
                47447.26470,
                226.1030244,
                1.0,
            ],
        ) + 0.636619772 * j * libm::log(x)
    }
}

fn worksheet_bessel(n: i32, x: f64, second_kind: bool) -> f64 {
    if second_kind && x <= 0.0 {
        return f64::NAN;
    }
    if x.abs() >= 134_217_728.0 {
        return f64::NAN;
    }
    // shortcut: avoid unbounded recurrence for extreme orders, use an
    // asymptotic expansion if orders near the argument become necessary.
    if n > 100_000 {
        if n as f64 > 2.0 * x.abs() {
            return if second_kind { f64::NAN } else { 0.0 };
        }
        return f64::NAN;
    }
    if x.abs() < 1e-100 && n >= 2 {
        return if second_kind {
            super::transcendental::bessel_y(n, x)
        } else {
            super::transcendental::bessel_j(n, x)
        };
    }
    let sign = if x < 0.0 && n % 2 != 0 { -1.0 } else { 1.0 };
    let x = x.abs();
    if n <= 1 {
        return sign * bessel_seed(x, n == 1, second_kind);
    }
    if x == 0.0 {
        return 0.0;
    }
    if second_kind || x > n as f64 {
        let mut prev = bessel_seed(x, false, second_kind);
        let mut current = bessel_seed(x, true, second_kind);
        for k in 1..n {
            (prev, current) = (current, 2.0 * k as f64 / x * current - prev);
            if !current.is_finite() {
                break;
            }
        }
        return sign * current;
    }
    // Miller backward recurrence, normalized by J0 + 2(J2 + J4 + ...) = 1.
    let top = (n + (40.0 * n as f64).sqrt() as i32) & !1;
    let (mut next, mut current, mut sum, mut result) = (0.0, 1.0, 0.0, 0.0);
    for k in (1..=top).rev() {
        (current, next) = (2.0 * k as f64 / x * current - next, current);
        if current.abs() > 1e10 {
            current *= 1e-10;
            next *= 1e-10;
            sum *= 1e-10;
            result *= 1e-10;
        }
        if k % 2 == 1 {
            sum += current;
        }
        if k == n {
            result = next;
        }
    }
    sign * result / (2.0 * sum - current)
}
// https://root.cern/doc/v610/TMath_8cxx_source.html

// Notice that the parameters for Bessel functions in Excel and here have inverted order
// EXCEL_BESSEL(x, n) => bessel(n, x)

impl<'a> Model<'a> {
    pub(crate) fn fn_besseli(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = match self.get_number_no_bools(&args[1], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = n.trunc() as i32;
        let result = if n > 100_000 {
            f64::NAN
        } else {
            bessel_i(n, x)
        };
        if result.is_infinite() || result.is_nan() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        CalcResult::Number(result)
    }
    pub(crate) fn fn_besselj(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = match self.get_number_no_bools(&args[1], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = n.trunc() as i32;
        if n < 0 {
            // In Excel this ins #NUM!
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        let result = worksheet_bessel(n, x, false);
        if result.is_infinite() || result.is_nan() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        CalcResult::Number(result)
    }

    pub(crate) fn fn_besselk(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = match self.get_number_no_bools(&args[1], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = n.trunc() as i32;
        let result = if n > 100_000 {
            f64::NAN
        } else {
            bessel_k(n, x)
        };
        if result.is_infinite() || result.is_nan() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        CalcResult::Number(result)
    }

    pub(crate) fn fn_bessely(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = match self.get_number_no_bools(&args[1], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        let n = n.trunc() as i32;
        if n < 0 {
            // In Excel this ins #NUM!
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        let result = worksheet_bessel(n, x, true);
        if result.is_infinite() || result.is_nan() {
            return CalcResult::Error {
                error: Error::NUM,
                origin: cell,
                message: "Invalid parameter for Bessel function".to_string(),
            };
        }
        CalcResult::Number(result)
    }

    pub(crate) fn fn_erf(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if !(1..=2).contains(&args.len()) {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        if args.len() == 2 {
            if matches!(args[1], Node::EmptyArgKind) {
                return CalcResult::new_error(Error::NA, cell, "Missing upper limit".to_string());
            }
            let y = match self.get_number_no_bools(&args[1], cell) {
                Ok(f) => f,
                Err(s) => return s,
            };
            CalcResult::Number(erf(y) - erf(x))
        } else {
            CalcResult::Number(erf(x))
        }
    }

    pub(crate) fn fn_erfprecise(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        };
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        CalcResult::Number(erf(x))
    }

    pub(crate) fn fn_erfc(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        };
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        CalcResult::Number(erfc(x))
    }

    pub(crate) fn fn_erfcprecise(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        };
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };
        CalcResult::Number(erfc(x))
    }
}
