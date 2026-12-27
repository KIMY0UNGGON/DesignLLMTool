//! DOLLAR with the ko-KR currency.
//!
//! Excel formats DOLLAR with the system locale's currency. The workbook runs with ko-KR, so the symbol is `₩` and the
//! default number of decimals is the currency's minor unit, which is 0 for KRW. Negative values put the sign before
//! the symbol, as in `-₩1,235`.

use super::decimal;
use super::expr::{self, Sheets, Value};

const SYMBOL: &str = "₩";
/// Decimals when the argument is omitted: KRW has no minor unit.
const DEFAULT_PLACES: i64 = 0;
/// Decimals outside this range are not evaluated here.
const PLACES_LIMIT: f64 = 1000.0;

/// The result of `DOLLAR(args…)`, or `None` when the arguments cannot be evaluated here.
pub(super) fn compute(sheets: &dyn Sheets, sheet: u32, args: &[String]) -> Option<Value> {
    if args.is_empty() || args.len() > 2 {
        return None;
    }
    let value = match expr::number(sheets, sheet, &args[0])? {
        Ok(value) => value,
        Err(error) => return Some(error),
    };
    let places = match args.get(1).filter(|text| !text.trim().is_empty()) {
        None => DEFAULT_PLACES,
        Some(text) => match expr::number(sheets, sheet, text)? {
            Ok(places) => {
                let places = places.trunc();
                if !(-PLACES_LIMIT..=PLACES_LIMIT).contains(&places) {
                    return None;
                }
                places as i64
            }
            Err(error) => return Some(error),
        },
    };
    if !value.is_finite() {
        return Some(Value::Error("#NUM!".to_owned()));
    }
    Some(Value::Text(format(value, places)?))
}

/// `value` as currency text with `places` decimals.
pub(super) fn format(value: f64, places: i64) -> Option<String> {
    let rounded = decimal::round(value, places)?;
    // Excel keeps the sign of the input when there are decimals, but takes it from the rounded value when rounding
    // to tens or more, so `-1234.5` with -4 is `₩0`.
    let negative = if places < 0 { rounded.negative && !rounded.zero } else { rounded.negative };
    let (integer, fraction) = decimal::split(&rounded.digits, places);
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    text.push_str(SYMBOL);
    text.push_str(&group(&integer));
    if places > 0 {
        text.push('.');
        text.push_str(&fraction);
    }
    Some(text)
}

/// Thousands separators.
fn group(digits: &str) -> String {
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_excel_for_korean_won() {
        assert_eq!(format(1234.5, 0).unwrap(), "₩1,235");
        assert_eq!(format(1234.5, 2).unwrap(), "₩1,234.50");
        assert_eq!(format(-1234.5, 0).unwrap(), "-₩1,235");
        assert_eq!(format(-1234.5, -4).unwrap(), "₩0");
        assert_eq!(format(-0.4, 0).unwrap(), "-₩0");
        assert_eq!(format(-0.0001, 2).unwrap(), "-₩0.00");
        assert_eq!(format(0.005, 2).unwrap(), "₩0.01");
        assert_eq!(format(999.995, 2).unwrap(), "₩1,000.00");
        assert_eq!(format(-123456789.125, 2).unwrap(), "-₩123,456,789.13");
        assert_eq!(format(1000000000.0, 0).unwrap(), "₩1,000,000,000");
        assert_eq!(format(1234.5, -2).unwrap(), "₩1,200");
    }

    #[test]
    fn groups_digits_in_threes() {
        assert_eq!(group("1"), "1");
        assert_eq!(group("123"), "123");
        assert_eq!(group("1234"), "1,234");
        assert_eq!(group("1234567"), "1,234,567");
    }
}
