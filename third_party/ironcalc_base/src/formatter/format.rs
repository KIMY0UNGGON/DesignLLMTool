use std::fmt::Write;

use crate::{
    locale::Locale,
    number_format::parse_finite_number,
};

use super::{
    dates::{date_to_serial_number, excel_serial_to_ymd},
    lexer::Compare,
    numbers::{general, render_number},
    parser::{GeneralPart, ParsePart, Parser, TextToken},
};

pub struct Formatted {
    pub color: Option<i32>,
    pub text: String,
    pub error: Option<String>,
}

const GENERAL: ParsePart = ParsePart::General(GeneralPart {});

fn matches_condition(value: f64, (cmp, limit): &(Compare, f64)) -> bool {
    match cmp {
        Compare::Equal => value == *limit,
        Compare::NotEqual => value != *limit,
        Compare::LessThan => value < *limit,
        Compare::LessOrEqualThan => value <= *limit,
        Compare::GreaterThan => value > *limit,
        Compare::GreaterOrEqualThan => value >= *limit,
    }
}

// A section reserved for negative numbers supplies its own sign.
fn negative_only((cmp, limit): &(Compare, f64)) -> bool {
    match cmp {
        Compare::LessThan => *limit <= 0.0,
        Compare::LessOrEqualThan | Compare::Equal => *limit < 0.0,
        _ => false,
    }
}

fn numeric_section(parts: &[ParsePart], value: f64) -> Option<(&ParsePart, f64)> {
    let numeric = match parts.split_last() {
        Some((last, rest)) if parts.len() == 4 || last.is_text() => rest,
        _ => parts,
    };
    let Some(first) = numeric.first() else {
        return Some((&GENERAL, value));
    };
    let second = numeric.get(1);
    if let Some(test) = first.condition() {
        if matches_condition(value, test) {
            let unsigned = negative_only(test) && !(parts.len() == 2 && second.is_none());
            return Some((first, if unsigned { value.abs() } else { value }));
        }
        if parts.len() == 2 && second.is_none() {
            return None;
        }
        if second.and_then(ParsePart::condition).is_none() && numeric.len() < 3 {
            let unsigned = match test {
                (Compare::GreaterThan | Compare::GreaterOrEqualThan, n) => *n <= 0.0,
                (Compare::NotEqual, n) => *n < 0.0,
                _ => negative_only(test) && test.0 != Compare::Equal,
            };
            return Some((second.unwrap_or(&GENERAL), if unsigned { value.abs() } else { value }));
        }
    } else if value > 0.0 || second.is_none()
        || (value == 0.0 && numeric.len() == 2 && second.and_then(ParsePart::condition).is_none()) {
        return Some((first, value));
    }
    if let Some(second) = second {
        if let Some(test) = second.condition() {
            if matches_condition(value, test) {
                return Some((second, if negative_only(test) { value.abs() } else { value }));
            }
        } else if value < 0.0 {
            return Some((second, value.abs()));
        }
    }
    numeric.get(2).map(|part| (part, value))
}

pub fn format_number(value_original: f64, format: &str, locale: &Locale) -> Formatted {
    format_for_display(value_original, format, locale, 0)
}

/// The standalone model exposes General with nine decimal places, independent of cell width.
pub fn format_number_with_date_offset(value_original: f64, format: &str, locale: &Locale, date_offset: i64) -> Formatted {
    if format.eq_ignore_ascii_case("general") && (1.0e-8..1.0e11).contains(&value_original.abs()) {
        let raw = format!("{value_original:.9}");
        let text = raw.trim_end_matches('0').trim_end_matches('.').replace('.', &locale.numbers.symbols.decimal);
        return Formatted { text, color: None, error: None };
    }
    format_for_display(value_original, format, locale, date_offset)
}

/// Apply Excel's display precision and the workbook epoch, leaving elapsed times unshifted.
pub(crate) fn format_for_display(value_original: f64, format: &str, locale: &Locale, date_offset: i64) -> Formatted {
    if format.eq_ignore_ascii_case("general") && value_original.is_finite() {
        return Formatted { text: general(value_original, locale), color: None, error: None };
    }
    let mut parser = Parser::new(format);
    parser.parse();
    if parser.parts.is_empty() || parser.parts.len() > 4 || !value_original.is_finite() {
        return Formatted {
            text: "#VALUE!".to_owned(),
            color: None,
            error: Some("Invalid number or section count".to_owned()),
        };
    }
    let Some((part, value)) = numeric_section(&parser.parts, value_original) else {
        return Formatted {
            text: "####".to_owned(),
            color: None,
            error: Some("No matching format condition".to_owned()),
        };
    };
    match part {
        ParsePart::Error(..) => Formatted {
            text: "#VALUE!".to_owned(),
            color: None,
            error: Some("Problem parsing format string".to_owned()),
        },
        ParsePart::General(_) => Formatted {
            text: general(value, locale),
            color: None,
            error: None,
        },
        ParsePart::Date(p) => {
            use TextToken::*;
            // A lone elapsed unit is a numeric duration, even outside the calendar.
            if let [token] = p.tokens.as_slice() {
                let factor = match token {
                    ElapsedHour | ElapsedHourPadded => 24.0,
                    ElapsedMinute | ElapsedMinutePadded => 1440.0,
                    ElapsedSecond | ElapsedSecondPadded => 86400.0,
                    _ => 0.0,
                };
                if factor != 0.0 {
                    let width = if matches!(token, ElapsedHourPadded | ElapsedMinutePadded | ElapsedSecondPadded) { 2 } else { 1 };
                    return Formatted { text: format!("{:0width$.0}", (value * factor).round()), color: p.color, error: None };
                }
            }
            let invalid = || Formatted {
                text: "####".to_owned(),
                color: p.color,
                error: Some(format!("Invalid date value: '{value_original}'")),
            };
            if (value_original < 0.0 && date_offset == 0) || !value.is_finite()
                || value.abs() >= f64::from(crate::constants::MAXIMUM_DATE_SERIAL_NUMBER) + 1.0 {
                return invalid();
            }

            let precision = p.fractional_seconds as usize;
            let scale = 10_i64.pow(p.fractional_seconds);
            let ticks = (value.abs() * (86400 * scale) as f64).round() as i64;
            let total = ticks / scale;
            let serial = total / 86400 + date_offset;
            let Some((year, month, day)) = excel_serial_to_ymd(serial) else { return invalid() };
            let weekday = ((serial + 6) % 7) as usize;
            let month_index = month as usize - 1;
            let hours = total / 3600 % 24;
            let hour = if p.use_ampm { (hours + 11) % 12 + 1 } else { hours };
            let minute = total / 60 % 60;
            let second = total % 60;
            let mut text = if value < 0.0 { "-".to_string() } else { String::new() };
            for token in &p.tokens {
                let _ = match token {
                    Literal(c) => write!(text, "{c}"),
                    Text(t) => write!(text, "{t}"),
                    Ghost(_) | Spacer(_) => write!(text, " "),
                    Raw => write!(text, "{value}"),
                    Digit(_) | General | Fraction => continue,
                    Period => write!(text, ".{:0precision$}", ticks % scale),
                    Day => write!(text, "{day}"),
                    DayPadded => write!(text, "{day:02}"),
                    DayNameShort | DayName if p.korean => {
                        let name = ["일", "월", "화", "수", "목", "금", "토"][weekday];
                        let suffix = if matches!(token, DayName) { "요일" } else { "" };
                        write!(text, "{name}{suffix}")
                    }
                    DayNameShort => write!(text, "{}", locale.dates.day_names_short[weekday]),
                    DayName => write!(text, "{}", locale.dates.day_names[weekday]),
                    Month => write!(text, "{month}"),
                    MonthPadded => write!(text, "{month:02}"),
                    MonthNameShort => write!(text, "{}", locale.dates.months_short[month_index]),
                    MonthName => write!(text, "{}", locale.dates.months[month_index]),
                    MonthLetter => write!(text, "{}", locale.dates.months_letter[month_index]),
                    YearShort => write!(text, "{:02}", year % 100),
                    Year => write!(text, "{year}"),
                    Hour => write!(text, "{hour}"),
                    HourPadded => write!(text, "{hour:02}"),
                    Minute => write!(text, "{minute}"),
                    MinutePadded => write!(text, "{minute:02}"),
                    Second => write!(text, "{second}"),
                    SecondPadded => write!(text, "{second:02}"),
                    AMPM => {
                        let names = if p.short_ampm { ["A", "P"] } else if p.korean { ["오전", "오후"] } else { ["AM", "PM"] };
                        write!(text, "{}", names[usize::from(hours >= 12)])
                    }
                    ElapsedHour => write!(text, "{}", total / 3600),
                    ElapsedHourPadded => write!(text, "{:02}", total / 3600),
                    ElapsedMinute => write!(text, "{}", total / 60),
                    ElapsedMinutePadded => write!(text, "{:02}", total / 60),
                    ElapsedSecond => write!(text, "{total}"),
                    ElapsedSecondPadded => write!(text, "{total:02}"),
                };
            }
            Formatted { text, color: p.color, error: None }
        }
        ParsePart::Number(p) => render_number(p, value, locale),
    }
}

fn parse_day(day_str: &str) -> Result<(u32, String), String> {
    let bytes = day_str.bytes();
    let bytes_len = bytes.len();
    if bytes_len <= 2 {
        match day_str.parse::<u32>() {
            Ok(y) => {
                if bytes_len == 2 {
                    return Ok((y, "dd".to_string()));
                } else {
                    return Ok((y, "d".to_string()));
                }
            }
            Err(_) => return Err("Not a valid day".to_string()),
        }
    }
    Err("Not a valid day".to_string())
}

fn parse_month(month_str: &str, locale: &Locale) -> Result<(u32, String), String> {
    let bytes = month_str.bytes();
    let bytes_len = bytes.len();
    if bytes_len <= 2 {
        match month_str.parse::<u32>() {
            Ok(y) => {
                if bytes_len == 2 {
                    return Ok((y, "mm".to_string()));
                } else {
                    return Ok((y, "m".to_string()));
                }
            }
            Err(_) => return Err("Not a valid month".to_string()),
        }
    }

    let month_names_short = &locale.dates.months_short;
    let month_names_long = &locale.dates.months;
    if let Some(m) = month_names_short.iter().position(|r| r == month_str) {
        return Ok((m as u32 + 1, "mmm".to_string()));
    }
    if let Some(m) = month_names_long.iter().position(|r| r == month_str) {
        return Ok((m as u32 + 1, "mmmm".to_string()));
    }
    Err("Not a valid month".to_string())
}

fn parse_year(year_str: &str) -> Result<(i32, String), String> {
    // year is either 2 digits or 4 digits
    // 23 -> 2023
    // 75 -> 1975
    // 30 is the split number (yeah, that's not going to be a problem any time soon)
    // 30 => 1930
    // 29 => 2029
    let bytes = year_str.bytes();
    let bytes_len = bytes.len();
    if bytes_len != 2 && bytes_len != 4 {
        return Err("Not a valid year".to_string());
    }
    match year_str.parse::<i32>() {
        Ok(y) => {
            if y < 30 {
                Ok((2000 + y, "yy".to_string()))
            } else if y < 100 {
                Ok((1900 + y, "yy".to_string()))
            } else {
                Ok((y, "yyyy".to_string()))
            }
        }
        Err(_) => Err("Not a valid year".to_string()),
    }
}

// Check if it is a date. Other spreadsheet engines support a wide variety of dates formats
// Here we support a small subset of them.
//
// The grammar is:
//
// date -> long_date | short_date | iso-date
// short_date -> month separator year
// long_date -> day separator month separator year
// iso_date -> long_year separator number_month separator number_day
// separator -> "/" | "-" | "."
// day -> number | padded number
// month -> number_month | name_month
// number_month -> number | padded number |
// name_month -> short name | full name
// year -> short_year | long year
//
// NOTE 1: The separator has to be the same
// NOTE 2: In some engines "2/3" is implemented ad "2/March of the present year"
// NOTE 3: I did not implement the "short date"
pub(crate) fn parse_date(value: &str, locale: &Locale) -> Result<(i32, String), String> {
    let separator = if value.contains('/') {
        '/'
    } else if value.contains('-') {
        '-'
    } else if value.contains('.') {
        '.'
    } else {
        return Err("Not a valid date".to_string());
    };

    let parts: Vec<&str> = value.split(separator).collect();
    let mut is_iso_date = false;
    let mut day_first = true;
    let (day_str, month_str, year_str) = if parts.len() == 3 {
        if parts[0].len() == 4 {
            // ISO date  yyyy-mm-dd
            if !parts[1].chars().all(char::is_numeric) {
                return Err("Not a valid date".to_string());
            }
            if !parts[2].chars().all(char::is_numeric) {
                return Err("Not a valid date".to_string());
            }
            is_iso_date = true;
            (parts[2], parts[1], parts[0])
        } else {
            //  localized date dd-mm-yyyy or mm-dd-yyyy
            // TODO: A bit hacky, but works for now
            if locale.dates.date_formats.short.starts_with('d') {
                (parts[0], parts[1], parts[2])
            } else {
                day_first = false;
                (parts[1], parts[0], parts[2])
            }
        }
    } else {
        return Err("Not a valid date".to_string());
    };
    let (day, day_format) = parse_day(day_str)?;
    let (month, month_format) = parse_month(month_str, locale)?;
    let (year, year_format) = parse_year(year_str)?;
    let serial_number = match date_to_serial_number(day, month, year) {
        Ok(n) => n,
        Err(_) => return Err("Not a valid date".to_string()),
    };
    if is_iso_date {
        Ok((
            serial_number,
            format!("yyyy{separator}{month_format}{separator}{day_format}"),
        ))
    } else if !day_first {
        Ok((
            serial_number,
            format!("{month_format}{separator}{day_format}{separator}{year_format}"),
        ))
    } else {
        Ok((
            serial_number,
            format!("{day_format}{separator}{month_format}{separator}{year_format}"),
        ))
    }
}

/// Parses a formatted number, returning the numeric value together with the format
/// Uses heuristics to guess the format string
/// "$ 123,345.678" => (123345.678, "$#,##0.00")
/// "30.34%" => (0.3034, "0.00%")
/// 100€ => (100, "100€")
pub(crate) fn parse_formatted_number(
    original: &str,
    currencies: &[&str],
    locale: &Locale,
) -> Result<(f64, Option<String>), String> {
    let value = original.trim();
    let scientific_format = "0.00E+00";

    let symbols = &locale.numbers.symbols;
    let decimal_separator = symbols.decimal.chars().next().unwrap_or('.');
    let group_separator = symbols.group.chars().next().unwrap_or(',');

    // Check if it is a percentage
    if let Some(p) = value.strip_suffix('%') {
        let (f, options) = parse_number(p.trim(), decimal_separator, group_separator)?;
        if options.is_scientific {
            return Ok((f / 100.0, Some(scientific_format.to_string())));
        }
        // We ignore the separator
        if options.decimal_digits > 0 {
            // Percentage format with decimals
            return Ok((f / 100.0, Some("#,##0.00%".to_string())));
        }
        // Percentage format standard
        return Ok((f / 100.0, Some("#,##0%".to_string())));
    }

    // check if it is a currency in currencies
    for currency in currencies {
        if let Some(p) = value.strip_prefix(&format!("-{currency}")) {
            let (f, options) = parse_number(p.trim(), decimal_separator, group_separator)?;
            if options.is_scientific {
                return Ok((f, Some(scientific_format.to_string())));
            }
            if options.decimal_digits > 0 {
                return Ok((-f, Some(format!("{currency}#,##0.00"))));
            }
            return Ok((-f, Some(format!("{currency}#,##0"))));
        } else if let Some(p) = value.strip_prefix(currency) {
            let (f, options) = parse_number(p.trim(), decimal_separator, group_separator)?;
            if options.is_scientific {
                return Ok((f, Some(scientific_format.to_string())));
            }
            if options.decimal_digits > 0 {
                return Ok((f, Some(format!("{currency}#,##0.00"))));
            }
            return Ok((f, Some(format!("{currency}#,##0"))));
        } else if let Some(p) = value.strip_suffix(currency) {
            let (f, options) = parse_number(p.trim(), decimal_separator, group_separator)?;
            if options.is_scientific {
                return Ok((f, Some(scientific_format.to_string())));
            }
            if options.decimal_digits > 0 {
                let currency_format = &format!("#,##0.00{currency}");
                return Ok((f, Some(currency_format.to_string())));
            }
            let currency_format = &format!("#,##0{currency}");
            return Ok((f, Some(currency_format.to_string())));
        }
    }

    // check if it is a date. NOTE: we don't trim the original here
    if let Ok((serial_number, format)) = parse_date(original, locale) {
        return Ok((serial_number as f64, Some(format)));
    }

    // Lastly we check if it is a number
    let (f, options) = parse_number(value, decimal_separator, group_separator)?;
    if options.is_scientific {
        return Ok((f, Some(scientific_format.to_string())));
    }
    if options.has_commas {
        if options.decimal_digits > 0 {
            // group separator and two decimal points
            return Ok((f, Some("#,##0.00".to_string())));
        }
        // Group separator and no decimal points
        return Ok((f, Some("#,##0".to_string())));
    }
    Ok((f, None))
}

struct NumberOptions {
    has_commas: bool,
    is_scientific: bool,
    decimal_digits: usize,
}

// tries to parse 'value' as a number.
// If it is a number it either uses commas as thousands separator or it does not
fn parse_number(
    value: &str,
    decimal_separator: char,
    group_separator: char,
) -> Result<(f64, NumberOptions), String> {
    let mut position = 0;
    let characters: Vec<char> = value.chars().collect();
    let len = characters.len();
    if len == 0 {
        return Err("Cannot parse number".to_string());
    }
    let mut chars = String::from("");
    let mut group_separator_index = Vec::new();
    // get the sign
    let sign = if characters[0] == '-' {
        position += 1;
        -1.0
    } else if characters[0] == '+' {
        position += 1;
        1.0
    } else {
        1.0
    };

    if position >= len {
        return Err("Cannot parse number".to_string());
    }

    if characters[position] == group_separator {
        return Err("Cannot parse number".to_string());
    }

    // numbers before the decimal point
    while position < len {
        let x = characters[position];
        if x.is_ascii_digit() {
            chars.push(x);
        } else if x == group_separator {
            group_separator_index.push(chars.len());
        } else {
            break;
        }
        position += 1;
    }
    // Check the group separator is in multiples of three
    for index in &group_separator_index {
        if (chars.len() - index) % 3 != 0 {
            return Err("Cannot parse number".to_string());
        }
    }
    let mut decimal_digits = 0;
    if position < len && characters[position] == decimal_separator {
        // numbers after the decimal point
        chars.push('.');
        position += 1;
        let start_position = 0;
        while position < len {
            let x = characters[position];
            if x.is_ascii_digit() {
                chars.push(x);
            } else {
                break;
            }
            position += 1;
        }
        decimal_digits = position - start_position;
    }
    let mut is_scientific = false;
    if position + 1 < len && (characters[position] == 'e' || characters[position] == 'E') {
        // exponential side
        is_scientific = true;
        let x = characters[position + 1];
        if x == '-' || x == '+' || x.is_ascii_digit() {
            chars.push('e');
            chars.push(x);
            position += 2;
            while position < len {
                let x = characters[position];
                if x.is_ascii_digit() {
                    chars.push(x);
                } else {
                    break;
                }
                position += 1;
            }
        }
    }
    if position != len {
        return Err("Could not parse number".to_string());
    };
    match parse_finite_number(&chars) {
        None => Err("Failed to parse to double".to_string()),
        Some(v) => Ok((
            sign * v,
            NumberOptions {
                has_commas: !group_separator_index.is_empty(),
                is_scientific,
                decimal_digits,
            },
        )),
    }
}
