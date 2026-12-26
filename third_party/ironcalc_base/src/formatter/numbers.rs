use crate::locale::Locale;

use super::{
    format::Formatted,
    parser::{Digit, Fraction, NumberPart, NumberState, TextToken},
};

// Keep Excel's 15 significant digits in decimal through scaling and rounding.
// Rounding the binary fraction separately loses ties (1.005) and carries (9.999).
struct Decimal {
    digits: u64,
    exponent: i32,
}

impl Decimal {
    fn new(value: f64) -> Self {
        let scientific = format!("{:.14e}", value.abs());
        let (mantissa, exponent) = scientific.split_once('e').unwrap_or(("0", "0"));
        Self {
            digits: mantissa.replace('.', "").parse().unwrap_or_default(),
            exponent: exponent.parse().unwrap_or_default(),
        }
    }

    fn round(&mut self, places: i32) {
        let drop = 14 - self.exponent - places;
        if drop > 15 {
            self.digits = 0;
        } else if drop > 0 {
            let unit = 10_u64.pow(drop as u32);
            self.digits = (self.digits + unit / 2) / unit * unit;
            if self.digits == 1_000_000_000_000_000 {
                self.digits /= 10;
                self.exponent += 1;
            }
        }
    }

    // Zero has no digits. The format decides which positions are mandatory.
    fn split(&self) -> (String, String) {
        if self.digits == 0 {
            return (String::new(), String::new());
        }
        let digits = self.digits.to_string();
        let digits = digits.trim_end_matches('0');
        let point = self.exponent + 1;
        if point <= 0 {
            (String::new(), "0".repeat((-point) as usize) + digits)
        } else if point as usize >= digits.len() {
            (
                digits.to_owned() + &"0".repeat(point as usize - digits.len()),
                String::new(),
            )
        } else {
            let (whole, decimal) = digits.split_at(point as usize);
            (whole.to_owned(), decimal.to_owned())
        }
    }
}

pub(super) fn general(value: f64, locale: &Locale) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.fract() == 0.0 && value.abs() < 1e11 {
        return value.to_string();
    }
    let mut n = Decimal::new(value);
    // General allows eleven characters excluding the sign. Keep small values
    // in fixed notation if their significant digits still fit after the point.
    let small = n.exponent < -4
        && (n.exponent < -9 || !n.digits.is_multiple_of(10_u64.pow((5 - n.exponent) as u32)));
    let places = if small || n.exponent >= 11 {
        5 - n.exponent
    } else {
        (9 - n.exponent).clamp(0, 9)
    };
    n.round(places);
    let mut suffix = String::new();
    if small || n.exponent >= 11 {
        suffix = format!("E{:+03}", n.exponent);
        n.exponent = 0;
    }
    let (mut text, decimal) = n.split();
    if text.is_empty() {
        text.push('0');
    }
    if value < 0.0 {
        text.insert(0, '-');
    }
    if !decimal.is_empty() {
        text.push_str(&locale.numbers.symbols.decimal);
        text.push_str(&decimal);
    }
    text + &suffix
}

fn padding(kind: char) -> &'static str {
    match kind {
        '?' => " ",
        '0' => "0",
        _ => "",
    }
}

fn write_digit(
    text: &mut String,
    digit: &Digit,
    count: i32,
    digits: &str,
    grouping: bool,
    locale: &Locale,
) {
    let pos = digits.len() as i32 - count + digit.index;
    if pos < 0 {
        text.push_str(padding(digit.kind));
        return;
    }
    let start = if digit.index == 0 { 0 } else { pos };
    for i in start..=pos {
        let remaining = digits.len() - i as usize;
        text.push(digits.as_bytes()[i as usize] as char);
        if grouping
            && match locale.numbers.decimal_formats.standard.as_str() {
                "#,##0.###" => remaining > 1 && remaining % 3 == 1,
                "#,##,##0.###" => remaining >= 4 && remaining.is_multiple_of(2),
                _ => false,
            }
        {
            text.push_str(&locale.numbers.symbols.group);
        }
    }
}

// The last continued-fraction convergent whose denominator fits the mask.
// Work on the remainder so a large whole part cannot overflow the recurrence.
fn approximate(mut value: f64, limit: u64) -> (u64, u64) {
    let (mut a, mut b) = (0, 1);
    let (mut c, mut d) = (1, 0);
    loop {
        let term = value.floor() as u64;
        if d != 0 && term > (limit - b) / d {
            break;
        }
        (a, c) = (c, a + term * c);
        (b, d) = (d, b + term * d);
        let remainder = value.fract();
        if remainder == 0.0 {
            break;
        }
        value = 1.0 / remainder;
    }
    (c, d)
}

fn fraction_parts(value: f64, mask: &Fraction, mixed: bool) -> Option<(String, String, bool)> {
    let den = &mask.denominator;
    let num = &mask.numerator;
    let fixed = matches!(den.as_bytes().first(), Some(b'1'..=b'9'));
    let mut whole = value.trunc();
    let (mut numerator, denominator) = if fixed {
        let denominator = den.parse::<u32>().ok()?;
        let part = if mixed { value.fract() } else { value };
        let scaled = crate::number_format::to_excel_precision(part * f64::from(denominator), 15);
        (scaled.round() as u64, u64::from(denominator))
    } else {
        let limit = 10_u64.pow(den.len().min(9) as u32) - 1;
        approximate(value.fract(), limit)
    };
    if !mixed {
        if !fixed {
            numerator = (whole as u64)
                .checked_mul(denominator)?
                .checked_add(numerator)?;
        }
        if (fixed && numerator > i16::MAX as u64) || numerator >= i32::MAX as u64 {
            return None;
        }
        whole = 0.0;
    } else if numerator == denominator {
        whole += 1.0;
        numerator = 0;
    }
    let aligned = num.contains('?') || den.contains('?');
    if mixed && numerator == 0 && !num.contains('0') {
        let width = if aligned {
            num.len() + den.len() + 1
        } else {
            0
        };
        return Some((format!("{whole:.0}"), " ".repeat(width), true));
    }
    let whole = if whole == 0.0 {
        String::new()
    } else {
        format!("{whole:.0}")
    };
    let left = numerator.to_string();
    let right = denominator.to_string();
    let mut fraction = String::new();
    for kind in num.chars().take(num.len().saturating_sub(left.len())) {
        fraction.push_str(padding(kind));
    }
    fraction.push_str(&left);
    fraction.push('/');
    let missing = &den[..den.len().saturating_sub(right.len())];
    fraction.extend(missing.chars().filter(|c| *c == '0'));
    fraction.push_str(&right);
    fraction.push_str(&" ".repeat(missing.matches('?').count()));
    Some((whole, fraction, mixed || numerator != 0))
}

pub(super) fn render_number(p: &NumberPart, value: f64, locale: &Locale) -> Formatted {
    use TextToken::*;
    let mut exponent = 0;
    let mut fraction = String::new();
    let mut negative = value < 0.0;
    let (integer, decimal) = if let Some(mask) = &p.fraction {
        let Some((integer, part, keep_sign)) = fraction_parts(value.abs(), mask, p.digit_count > 0)
        else {
            return Formatted {
                text: "####".to_owned(),
                color: p.color,
                error: Some("Fraction out of range".to_owned()),
            };
        };
        fraction = part;
        negative &= keep_sign;
        (integer, String::new())
    } else {
        let mut n = Decimal::new(value);
        n.exponent += 2 * p.percent - 3 * p.comma;
        if p.is_scientific {
            let width = p.digit_count.max(1);
            exponent = n.exponent.div_euclid(width) * width;
            n.exponent -= exponent;
            n.round(p.precision);
            if n.exponent == width {
                n.exponent = 0;
                exponent += width;
            }
        } else {
            n.round(p.precision);
        }
        if n.digits == 0 && p.digit_count != 0 {
            negative = false;
        }
        let (mut integer, decimal) = n.split();
        if p.is_scientific && n.digits == 0 {
            integer = "0".repeat(p.digit_count as usize);
        }
        (integer, decimal)
    };
    let mut text = String::new();
    let exponent_digits = if p.is_scientific {
        exponent.unsigned_abs().to_string()
    } else {
        String::new()
    };
    for token in &p.tokens {
        match token {
            Literal(' ')
                if p.fraction.as_ref().is_some_and(|m| {
                    !m.numerator.contains('?') && !m.denominator.contains('?')
                }) && (integer.is_empty() || fraction.is_empty()) => {}
            Literal(c) => text.push(*c),
            Text(s) => text.push_str(s),
            Ghost(_) | Spacer(_) => text.push(' '),
            General => text.push_str(&general(value.abs(), locale)),
            Fraction => text.push_str(&fraction),
            Period => text.push_str(&locale.numbers.symbols.decimal),
            Digit(digit) => match digit.number {
                NumberState::Integer => write_digit(
                    &mut text,
                    digit,
                    p.digit_count,
                    &integer,
                    p.use_thousands,
                    locale,
                ),
                NumberState::Decimal => {
                    if let Some(&c) = decimal.as_bytes().get(digit.index as usize) {
                        text.push(c as char);
                    } else {
                        text.push_str(padding(digit.kind));
                    }
                }
                NumberState::Exponent => {
                    if digit.index == 0 {
                        text.push('E');
                        if exponent < 0 {
                            text.push('-');
                        } else if !p.scientific_minus {
                            text.push('+');
                        }
                    }
                    write_digit(
                        &mut text,
                        digit,
                        p.exponent_digit_count,
                        &exponent_digits,
                        false,
                        locale,
                    );
                }
            },
            _ => {}
        }
    }
    if negative && !text.is_empty() {
        text.insert(0, '-');
    }
    Formatted {
        text,
        color: p.color,
        error: None,
    }
}
