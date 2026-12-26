use std::fmt;

use crate::{
    calc_result::CalcResult,
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    model::Model,
};

/// This implements all functions with complex arguments in the standard
/// NOTE: If performance is ever needed we should have a new entry in CalcResult,
/// So this functions will return CalcResult::Complex(x,y, Suffix)
/// and not having to parse it over and over again.

#[derive(PartialEq, Debug, Copy, Clone)]
enum Suffix {
    Real,
    I,
    J,
}

impl fmt::Display for Suffix {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Suffix::Real | Suffix::I => write!(f, "i"),
            Suffix::J => write!(f, "j"),
        }
    }
}

struct Complex {
    x: f64,
    y: f64,
    suffix: Suffix,
}

impl Suffix {
    fn combine(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Real, s) | (s, Self::Real) => Some(s),
            (a, b) if a == b => Some(a),
            _ => None,
        }
    }
}

// Excel uses a 21-character General field per component, excluding its sign.
fn component(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let digits = format!("{v:.14E}");
    let (mantissa, exponent) = digits.split_once('E').unwrap_or((&digits, "0"));
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    let plain = digits.parse::<f64>().unwrap_or(v).to_string();
    if plain.trim_start_matches('-').len() <= 21 {
        plain
    } else {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        format!("{mantissa}E{exponent:+03}")
    }
}

impl Complex {
    fn result(self, cell: CellReferenceIndex) -> CalcResult {
        let Self { x, y, suffix } = self;
        if !x.is_finite() || !y.is_finite() {
            return CalcResult::new_error(Error::NUM, cell, "Non-finite complex number".into());
        }
        if y == 0.0 {
            return CalcResult::String(component(x));
        }
        let mut text = String::new();
        if x != 0.0 {
            text.push_str(&component(x));
        }
        if y < 0.0 {
            text.push('-');
        } else if x != 0.0 {
            text.push('+');
        }
        let coefficient = component(y.abs());
        if coefficient != "1" {
            text.push_str(&coefficient);
        }
        text.push_str(&suffix.to_string());
        CalcResult::String(text)
    }
}

fn parse_complex_number(s: &str) -> Result<(f64, f64, Suffix), String> {
    let invalid = || format!("Not a complex number: {s}");
    let number = |v: &str| {
        v.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(invalid)
    };
    let text = s.replace(' ', "");
    let (body, suffix) = if let Some(v) = text.strip_suffix('i') {
        (v, Suffix::I)
    } else if let Some(v) = text.strip_suffix('j') {
        (v, Suffix::J)
    } else {
        return Ok((number(&text)?, 0.0, Suffix::Real));
    };
    let split = body
        .char_indices()
        .skip(1)
        .find(|(i, ch)| matches!(ch, '+' | '-') && !body[..*i].ends_with(['E', 'e']));
    let (x, y) = match split {
        Some((i, _)) => (number(&body[..i])?, &body[i..]),
        None => (0.0, body),
    };
    let y = match y {
        "" | "+" => 1.0,
        "-" => -1.0,
        _ => number(y)?,
    };
    Ok((x, y, suffix))
}

fn parse_value(
    value: ArrayNode,
    cell: CellReferenceIndex,
) -> Result<(f64, f64, Suffix), CalcResult> {
    match value {
        ArrayNode::Number(n) => Ok((n, 0.0, Suffix::Real)),
        ArrayNode::Empty => Ok((0.0, 0.0, Suffix::Real)),
        ArrayNode::String(s) => {
            parse_complex_number(&s).map_err(|m| CalcResult::new_error(Error::NUM, cell, m))
        }
        ArrayNode::Error(e) => Err(CalcResult::new_error(e, cell, "Invalid argument".into())),
        _ => Err(CalcResult::new_error(
            Error::VALUE,
            cell,
            "Expected a complex number".into(),
        )),
    }
}

// Excel 16 reduces multiples of pi/2 using the extended-precision value of
// pi (0xc90fdaa22168c235 * 2^-62). Keep its residual on the axes.
fn polar(r: f64, angle: f64, suffix: Suffix) -> Complex {
    let quarter = std::f64::consts::FRAC_PI_2;
    let n = (angle / quarter).round();
    let (sin, cos) = if n.abs() < 1e6 && angle == n * quarter {
        let tail = (0xc90fdaa22168c235_u64 - 0xc90fdaa22168c000_u64) as f64 * 2.0_f64.powi(-63);
        let small = n.mul_add(-quarter, angle) - n * tail;
        match (n as i32).rem_euclid(4) {
            0 => (small, 1.0),
            1 => (1.0, -small),
            2 => (-small, -1.0),
            _ => (-1.0, small),
        }
    } else {
        (libm::sin(angle), libm::cos(angle))
    };
    Complex {
        x: r * cos,
        y: r * sin,
        suffix,
    }
}

impl<'a> Model<'a> {
    fn get_complex_number(
        &mut self,
        node: &Node,
        cell: CellReferenceIndex,
    ) -> Result<(f64, f64, Suffix), CalcResult> {
        let value = self.evaluate_node_in_context(node, cell);
        let value = if matches!(value, CalcResult::Range { .. }) {
            self.implicit_intersection_to_value(value, cell)
        } else {
            value
        };
        parse_value(crate::cast::calc_result_to_array_node(value), cell)
    }
    // COMPLEX(real_num, i_num, [suffix])
    pub(crate) fn fn_complex(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if !(2..=3).contains(&args.len()) {
            return CalcResult::new_args_number_error(cell);
        }
        let x = match self.get_number_no_bools(&args[0], cell) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let y = match self.get_number_no_bools(&args[1], cell) {
            Ok(s) => s,
            Err(s) => return s,
        };
        let suffix = if args.len() == 3 {
            match self.get_string(&args[2], cell) {
                Ok(s) => {
                    if s == "i" || s.is_empty() {
                        Suffix::I
                    } else if s == "j" {
                        Suffix::J
                    } else {
                        return CalcResult::new_error(
                            Error::VALUE,
                            cell,
                            "Invalid suffix".to_string(),
                        );
                    }
                }
                Err(s) => return s,
            }
        } else {
            Suffix::I
        };

        let complex = Complex { x, y, suffix };
        complex.result(cell)
    }

    pub(crate) fn fn_imabs(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, _) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        CalcResult::Number(libm::hypot(x, y))
    }

    pub(crate) fn fn_imaginary(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (_, y, _) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        CalcResult::Number(y)
    }
    pub(crate) fn fn_imargument(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, _) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        if x == 0.0 && y == 0.0 {
            return CalcResult::new_error(Error::DIV, cell, "Division by zero".to_string());
        }
        let angle = libm::atan2(y, x);
        CalcResult::Number(angle)
    }
    pub(crate) fn fn_imconjugate(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let complex = Complex { x, y: -y, suffix };
        complex.result(cell)
    }
    pub(crate) fn fn_imcos(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(n) => n,
            Err(e) => return e,
        };

        let complex = Complex {
            x: libm::cos(x) * libm::cosh(y),
            y: -libm::sin(x) * libm::sinh(y),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imcosh(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(n) => n,
            Err(e) => return e,
        };

        let complex = Complex {
            x: libm::cosh(x) * libm::cos(y),
            y: libm::sinh(x) * libm::sin(y),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imcot(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(n) => n,
            Err(e) => return e,
        };

        if y == 0.0 {
            return Complex {
                x: 1.0 / libm::tan(x),
                y,
                suffix,
            }
            .result(cell);
        }
        let (sin, sinh) = (libm::sin(x), libm::sinh(y));
        let den = 2.0 * (sin * sin + sinh * sinh);
        Complex {
            x: libm::sin(2.0 * x) / den,
            y: -libm::sinh(2.0 * y) / (libm::cosh(2.0 * y) - libm::cos(2.0 * x)),
            suffix,
        }
        .result(cell)
    }

    pub(crate) fn fn_imcsc(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let x_cos = libm::cos(x);
        let x_sin = libm::sin(x);

        let y_cosh = libm::cosh(y);
        let y_sinh = libm::sinh(y);

        let t = x_sin * x_sin * y_cosh * y_cosh + x_cos * x_cos * y_sinh * y_sinh;

        let complex = Complex {
            x: x_sin * y_cosh / t,
            y: -x_cos * y_sinh / t,
            suffix,
        };
        complex.result(cell)
    }

    pub(crate) fn fn_imcsch(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let x_cosh = libm::cosh(x);
        let x_sinh = libm::sinh(x);

        let y_cos = libm::cos(y);
        let y_sin = libm::sin(y);

        let t = x_sinh * x_sinh * y_cos * y_cos + x_cosh * x_cosh * y_sin * y_sin;

        let complex = Complex {
            x: x_sinh * y_cos / t,
            y: -x_cosh * y_sin / t,
            suffix,
        };
        complex.result(cell)
    }

    pub(crate) fn fn_imdiv(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x1, y1, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let (x2, y2, suffix2) = match self.get_complex_number(&args[1], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let Some(suffix) = suffix.combine(suffix2) else {
            return CalcResult::new_error(Error::NUM, cell, "Different suffixes".to_string());
        };
        let t = x2 * x2 + y2 * y2;
        if t == 0.0 {
            return CalcResult::new_error(Error::NUM, cell, "Invalid".to_string());
        }
        let complex = Complex {
            x: (x1 * x2 + y1 * y2) / t,
            y: (-x1 * y2 + y1 * x2) / t,
            suffix,
        };
        complex.result(cell)
    }

    pub(crate) fn fn_imexp(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let complex = Complex {
            x: libm::exp(x) * libm::cos(y),
            y: libm::exp(x) * libm::sin(y),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imln(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let r = libm::hypot(x, y);
        let a = libm::atan2(y, x);

        let complex = Complex {
            x: libm::log(r),
            y: a,
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imlog10(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let r = libm::hypot(x, y);
        let a = libm::atan2(y, x);

        let complex = Complex {
            x: libm::log10(r),
            y: a * libm::log10(libm::exp(1.0)),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imlog2(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let r = libm::hypot(x, y);
        let a = libm::atan2(y, x);

        let complex = Complex {
            x: libm::log2(r),
            y: a * libm::log2(libm::exp(1.0)),
            suffix,
        };
        complex.result(cell)
    }

    // IMPOWER(imnumber, power)
    // If $(r, \theta)$ is the polar representation the formula is:
    //  $$ x = r^n*\cos(n\dot\theta), y = r^n*\csin(n\dot\theta) $
    pub(crate) fn fn_impower(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }

        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let n = match self.get_number_no_bools(&args[1], cell) {
            Ok(f) => f,
            Err(s) => return s,
        };

        if x == 0.0 && y == 0.0 && n <= 0.0 {
            return CalcResult::new_error(Error::NUM, cell, "Undefined power".into());
        }
        polar(
            libm::pow(libm::hypot(x, y), n),
            libm::atan2(y, x) * n,
            suffix,
        )
        .result(cell)
    }

    fn complex_fold(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        product: bool,
    ) -> CalcResult {
        if !(1..=255).contains(&args.len()) {
            return CalcResult::new_args_number_error(cell);
        }
        let (mut x, mut y, mut suffix) = (if product { 1.0 } else { 0.0 }, 0.0, Suffix::Real);
        let mut add = |value| -> Result<(), CalcResult> {
            let (a, b, s) = parse_value(value, cell)?;
            suffix = suffix.combine(s).ok_or_else(|| {
                CalcResult::new_error(Error::VALUE, cell, "Different suffixes".into())
            })?;
            (x, y) = if product {
                (x * a - y * b, x * b + y * a)
            } else {
                (x + a, y + b)
            };
            Ok(())
        };
        for arg in args {
            let arg = match arg {
                Node::ImplicitIntersection { child, .. } => child.as_ref(),
                other => other,
            };
            let result = match self.evaluate_node_in_context(arg, cell) {
                CalcResult::Range { left, right } => {
                    CalcResult::Array(self.evaluate_range(left, right))
                }
                value => value,
            };
            if let CalcResult::Array(rows) = result {
                for node in rows.into_iter().flatten() {
                    if let Err(e) = add(node) {
                        return e;
                    }
                }
            } else if let Err(e) = add(crate::cast::calc_result_to_array_node(result)) {
                return e;
            }
        }
        Complex { x, y, suffix }.result(cell)
    }

    pub(crate) fn fn_improduct(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.complex_fold(args, cell, true)
    }

    pub(crate) fn fn_imreal(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, _, _) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        CalcResult::Number(x)
    }
    pub(crate) fn fn_imsec(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let x_cos = libm::cos(x);
        let x_sin = libm::sin(x);

        let y_cosh = libm::cosh(y);
        let y_sinh = libm::sinh(y);

        let t = x_cos * x_cos * y_cosh * y_cosh + x_sin * x_sin * y_sinh * y_sinh;

        let complex = Complex {
            x: x_cos * y_cosh / t,
            y: x_sin * y_sinh / t,
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imsech(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let x_cosh = libm::cosh(x);
        let x_sinh = libm::sinh(x);

        let y_cos = libm::cos(y);
        let y_sin = libm::sin(y);

        let t = x_sinh * x_sinh + y_cos * y_cos;

        let complex = Complex {
            x: x_cosh * y_cos / t,
            y: -x_sinh * y_sin / t,
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imsin(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let complex = Complex {
            x: (2.0 * libm::sin(x / 2.0) * libm::cos(x / 2.0)) * libm::cosh(y),
            y: libm::cos(x) * libm::sinh(y),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imsinh(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        let complex = Complex {
            x: libm::sinh(x) * libm::cos(y),
            y: libm::cosh(x) * libm::sin(y),
            suffix,
        };
        complex.result(cell)
    }
    pub(crate) fn fn_imsqrt(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        polar(libm::hypot(x, y).sqrt(), libm::atan2(y, x) / 2.0, suffix).result(cell)
    }
    pub(crate) fn fn_imsub(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x1, y1, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let (x2, y2, suffix2) = match self.get_complex_number(&args[1], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let Some(suffix) = suffix.combine(suffix2) else {
            return CalcResult::new_error(Error::NUM, cell, "Different suffixes".to_string());
        };
        let complex = Complex {
            x: x1 - x2,
            y: y1 - y2,
            suffix,
        };
        complex.result(cell)
    }

    pub(crate) fn fn_imsum(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.complex_fold(args, cell, false)
    }

    pub(crate) fn fn_imtan(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let (x, y, suffix) = match self.get_complex_number(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };

        if y == 0.0 {
            return Complex {
                x: libm::tan(x),
                y,
                suffix,
            }
            .result(cell);
        }
        let den = libm::cosh(2.0 * y) + libm::cos(2.0 * x);
        Complex {
            x: libm::sin(2.0 * x) / den,
            y: libm::sinh(2.0 * y) / den,
            suffix,
        }
        .result(cell)
    }
}

#[cfg(test)]
mod tests {
    use crate::functions::engineering::complex::Suffix;

    use super::parse_complex_number as parse;

    #[test]
    fn test_parse_complex() {
        assert_eq!(parse("1+2i"), Ok((1.0, 2.0, Suffix::I)));
        assert_eq!(parse("2i"), Ok((0.0, 2.0, Suffix::I)));
        assert_eq!(parse("7.5"), Ok((7.5, 0.0, Suffix::Real)));
        assert_eq!(parse("-7.5"), Ok((-7.5, 0.0, Suffix::Real)));
        assert_eq!(parse("7-5i"), Ok((7.0, -5.0, Suffix::I)));
        assert_eq!(parse("i"), Ok((0.0, 1.0, Suffix::I)));
        assert_eq!(parse("7+i"), Ok((7.0, 1.0, Suffix::I)));
        assert_eq!(parse("7-i"), Ok((7.0, -1.0, Suffix::I)));
        assert_eq!(parse("-i"), Ok((0.0, -1.0, Suffix::I)));
        assert_eq!(parse("0"), Ok((0.0, 0.0, Suffix::Real)));
    }
}
