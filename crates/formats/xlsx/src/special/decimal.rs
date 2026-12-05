//! Decimal rounding with Excel's rules, used by DOLLAR and ROUND.
//!
//! Excel keeps 15 significant digits of the stored value, cutting the rest, and then rounds half away from zero.
//! Both steps work on the exact decimal expansion of the binary value, so `999.995` rounded to 2 places is
//! `1000.00`, and `1234.567` rounded to 15 places is `1234.567000000000000`.

/// `|value|` rounded to `places` decimal places. The result is `digits × 10^-places`.
#[derive(Debug, PartialEq)]
pub(super) struct Rounded {
    /// The input was below zero (before rounding).
    pub(super) negative: bool,
    /// The rounded magnitude is zero.
    pub(super) zero: bool,
    /// The rounded magnitude as an integer, without leading zeros (`"0"` for zero).
    pub(super) digits: String,
}

/// Rounds `value` to `places` decimal places; negative `places` round to tens, hundreds, and so on.
/// `None` when `value` is not finite.
pub(super) fn round(value: f64, places: i64) -> Option<Rounded> {
    if !value.is_finite() {
        return None;
    }
    // Exact decimal expansion of |value|, e.g. `1.2345000…e3`. 800 digits cover every f64.
    let expansion = format!("{:.800e}", value.abs());
    let (mantissa, exponent) = expansion.split_once('e')?;
    let exponent: i64 = exponent.parse().ok()?;
    let all: Vec<u64> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| u64::from(b - b'0')).collect();
    let significant = all[..15].iter().fold(0u64, |acc, digit| acc * 10 + digit);
    // The 15th kept digit has the power of ten `exponent - 14`. Rounding to `places` drops `drop` digits from it.
    let drop = -(exponent - 14 + places);
    let digits = if drop <= 0 {
        format!("{significant}{}", "0".repeat(usize::try_from(-drop).ok()?))
    } else {
        let first_dropped = divide_pow10(significant, drop - 1) % 10;
        (divide_pow10(significant, drop) + u64::from(first_dropped >= 5)).to_string()
    };
    let digits = match digits.trim_start_matches('0') {
        "" => "0".to_owned(),
        trimmed => trimmed.to_owned(),
    };
    Some(Rounded { negative: value < 0.0, zero: digits == "0", digits })
}

fn divide_pow10(number: u64, power: i64) -> u64 {
    if power >= 20 { 0 } else { number / 10u64.pow(power as u32) }
}

/// Integer and fraction text of a rounded magnitude: `split("12345", 2)` is `("123", "45")`.
pub(super) fn split(digits: &str, places: i64) -> (String, String) {
    if places > 0 {
        let places = places as usize;
        let padded = format!("{digits:0>width$}", width = places + 1);
        let (integer, fraction) = padded.split_at(padded.len() - places);
        (integer.to_owned(), fraction.to_owned())
    } else if digits == "0" {
        ("0".to_owned(), String::new())
    } else {
        (format!("{digits}{}", "0".repeat((-places) as usize)), String::new())
    }
}

/// `value` rounded to `places` decimal places, as a number (ROUND).
pub(super) fn round_number(value: f64, places: i64) -> Option<f64> {
    let rounded = round(value, places)?;
    let (integer, fraction) = split(&rounded.digits, places);
    let text = if fraction.is_empty() { integer } else { format!("{integer}.{fraction}") };
    let magnitude: f64 = text.parse().ok()?;
    Some(if rounded.negative && !rounded.zero { -magnitude } else { magnitude })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digits(value: f64, places: i64) -> String {
        round(value, places).unwrap().digits
    }

    #[test]
    fn cuts_to_fifteen_digits_before_rounding() {
        // 999.995 is stored just above the tie, but 15 digits give exactly ...995 and half-up gives 1000.00.
        assert_eq!(digits(999.995, 2), "100000");
        assert_eq!(digits(0.005, 2), "1");
        assert_eq!(digits(1234.5, 2), "123450");
        assert_eq!(digits(1234.5, -2), "12");
        assert_eq!(digits(1234.5, -4), "0");
        assert_eq!(digits(0.0, 3), "0");
    }

    #[test]
    fn splits_integer_and_fraction() {
        assert_eq!(split("123450", 2), ("1234".to_owned(), "50".to_owned()));
        assert_eq!(split("1", 2), ("0".to_owned(), "01".to_owned()));
        assert_eq!(split("12", -2), ("1200".to_owned(), String::new()));
        assert_eq!(split("0", -4), ("0".to_owned(), String::new()));
    }

    #[test]
    fn round_number_follows_excel() {
        assert_eq!(round_number(1234.567, 1), Some(1234.6));
        assert_eq!(round_number(-2.5, 0), Some(-3.0));
        assert_eq!(round_number(-0.0001, 2), Some(0.0));
        assert_eq!(round_number(f64::INFINITY, 0), None);
    }
}
