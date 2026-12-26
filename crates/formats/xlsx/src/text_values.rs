//! The value Excel's Text to Columns stores for one part under a column data format (Excel 16, Korean locale), and the number
//! format of its cell. The rules are read from Excel's own output (target/agile/x5/g/text_columns_truth*.json).
//! Two-digit years: below 30 is 20xx, from 30 is 19xx. A slash or dash with a two-digit year falls back to year-month-day
//! when the order does not fit, under YDM and DYM (the only orders where the fallback was seen).

/// The order of a date column: month-day-year (MDY), day-month-year (DMY), year-month-day (YMD), year-day-month (YDM),
/// month-year-day (MYD) or day-year-month (DYM), as the Text Import Wizard lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    Mdy,
    Dmy,
    Ymd,
    Ydm,
    Myd,
    Dym,
}

/// What one part stores in its cell.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Stored {
    Text(String),
    Bool(bool),
    /// A number. `format` is None for the General format.
    Number { value: f64, format: Option<&'static str> },
    /// A date or time as an Excel serial, with the number format Excel gives the cell.
    Date { serial: f64, format: &'static str },
}

pub(super) const DATE: &str = "yyyy-mm-dd";
pub(super) const DATE_TIME: &str = "yyyy-mm-dd h:mm";
pub(super) const DAY_MONTH: &str = r#"mm"월"\ dd"일""#;
pub(super) const MONTH_YEAR: &str = "mmm-yy";
pub(super) const TIME: &str = "h:mm";
pub(super) const THOUSANDS: &str = "#,##0";
pub(super) const SCIENTIFIC: &str = "0.00E+00";

/// The stored value of one part under `order` (None is the General format). `year` is the year of dates that have none.
pub(super) fn stored(text: &str, order: Option<Order>, year: i32) -> Stored {
    if let Some(date) = dated(text, order, year) {
        return date;
    }
    if let Some(number) = number(text) {
        return number;
    }
    if text.eq_ignore_ascii_case("true") {
        return Stored::Bool(true);
    }
    if text.eq_ignore_ascii_case("false") {
        return Stored::Bool(false);
    }
    Stored::Text(text.to_owned())
}

/// The current year, as the year of dates that have none.
pub(super) fn current_year() -> i32 {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64 / 86_400).unwrap_or(0);
    civil_year(days)
}

/// Direct entry uses month/day order for short dates. Text to Columns has its own order rules.
pub(super) fn entry_date(text: &str, year: i32) -> Option<Stored> {
    let (parts, sep) = tokens(text.trim())?;
    let sep = sep.filter(|c| matches!(c, '/' | '-'))?;
    let date = match parts.as_slice() {
        [a, b] if a.len() <= 2 => {
            let (m, n) = (a.parse().ok()?, b.parse().ok()?);
            if b.len() == 4 {
                valid(n, m, 1, MONTH_YEAR)
            } else {
                valid(i64::from(year), m, n, r#"m"월" d"일""#)
                    .or_else(|| (b.len() == 2 && n > 31).then(|| valid(year_of(n), m, 1, MONTH_YEAR)).flatten())
            }
        }
        [_, _] => None,
        [a, b, c] => three(a, b, c, sep, Some(Order::Mdy), false),
        _ => return None,
    };
    Some(match date {
        Some((y, m, d, format)) => Stored::Date { serial: serial(y, m, d), format },
        None => Stored::Text(text.to_owned()),
    })
}

fn number(text: &str) -> Option<Stored> {
    let trimmed = text.trim();
    if is_thousands(trimmed) {
        let value = trimmed.replace(',', "").parse::<f64>().ok()?;
        return Some(Stored::Number { value, format: Some(THOUSANDS) });
    }
    let plain = !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    if !plain {
        return None;
    }
    let value: f64 = trimmed.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    let format = trimmed.contains(['e', 'E']).then_some(SCIENTIFIC);
    Some(Stored::Number { value, format })
}

/// `1,234` and `-1,234,567`: thousands groups of three digits after a first group of one to three digits.
fn is_thousands(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let groups: Vec<&str> = digits.split(',').collect();
    groups.len() > 1
        && (1..=3).contains(&groups[0].len())
        && groups[0].bytes().all(|b| b.is_ascii_digit())
        && groups[1..].iter().all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
}

fn dated(text: &str, order: Option<Order>, year: i32) -> Option<Stored> {
    let trimmed = text.trim();
    if let Some((date, time)) = trimmed.split_once(' ') {
        // A date and a time: Excel reads the date part as year-month-day whatever the order.
        let (y, m, d, _) = date_only(date, Some(Order::Ymd), year)?;
        let fraction = clock(time)?;
        return Some(Stored::Date { serial: serial(y, m, d) + fraction, format: DATE_TIME });
    }
    if let Some(fraction) = clock(trimmed) {
        // Under a date order, a clock-like `10:30` that is a month and a day reads as that date (October 30), as Excel does.
        if order.is_some() {
            if let Some((m, d)) = month_and_day(trimmed) {
                if let Some((y, m, d, format)) = valid(i64::from(year), m, d, DAY_MONTH) {
                    return Some(Stored::Date { serial: serial(y, m, d), format });
                }
            }
        }
        return Some(Stored::Number { value: fraction, format: Some(TIME) });
    }
    let (y, m, d, format) = date_only(trimmed, order, year)?;
    Some(Stored::Date { serial: serial(y, m, d), format })
}

/// A date without a time: (year, month, day) and the number format.
fn date_only(text: &str, order: Option<Order>, year: i32) -> Option<(i64, i64, i64, &'static str)> {
    let (parts, sep) = tokens(text)?;
    match parts.as_slice() {
        [a, b, c] => three(a, b, c, sep?, order, true),
        [a, b] => two(a, b, sep?, order, year),
        [digits] => four(digits, order, year),
        _ => None,
    }
}

/// Digit groups and their one separator. Empty groups, letters and mixed separators are not a date or number here.
fn tokens(text: &str) -> Option<(Vec<&str>, Option<char>)> {
    let sep = text.chars().find(|c| matches!(c, '-' | '/' | '.' | ','));
    if let Some(s) = sep {
        if text.chars().any(|c| matches!(c, '-' | '/' | '.' | ',') && c != s) {
            return None;
        }
    }
    let parts: Vec<&str> = match sep {
        Some(s) => text.split(s).collect(),
        None => vec![text],
    };
    if parts.iter().any(|p| p.is_empty() || p.len() > 4 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some((parts, sep))
}

/// Three date parts. `fallback` is the Text to Columns reading: a date the order does not fit reads as year-month-day. A typed
/// entry does not fall back (`26/1/2` under MDY is text in Excel's entry).
fn three(a: &str, b: &str, c: &str, sep: char, order: Option<Order>, fallback: bool) -> Option<(i64, i64, i64, &'static str)> {
    let (a_n, b_n, c_n) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?, c.parse::<i64>().ok()?);
    if a.len() == 4 {
        // Year first. A dot is a separator only under YMD and YDM; a comma never is.
        let dot_ok = matches!(order, Some(Order::Ymd | Order::Ydm));
        if sep == ',' || (sep == '.' && !dot_ok) {
            return None;
        }
        // Under YDM the second part is the day: 2026-12-04 is 2026-04-12. When that reading is no date (2026/5/13 under YDM has
        // month 13), Excel reads year-month-day.
        let (m, d) = if order == Some(Order::Ydm) { (c_n, b_n) } else { (b_n, c_n) };
        return valid(a_n, m, d, DATE).or_else(|| if fallback { valid(a_n, b_n, c_n, DATE) } else { None });
    }
    if c.len() == 4 {
        // Year last: month-day-year and day-month-year only, with any of the four separators.
        let (m, d) = match order {
            Some(Order::Mdy) => (a_n, b_n),
            Some(Order::Dmy) => (b_n, a_n),
            _ => return None,
        };
        return valid(c_n, m, d, DATE);
    }
    // Two-digit year. A dot or comma is a separator only under MDY, DMY, YMD and MYD.
    let plain_sep = matches!(sep, '-' | '/');
    if !plain_sep && !matches!(order, Some(Order::Mdy | Order::Dmy | Order::Ymd | Order::Myd)) {
        return None;
    }
    let reading = |o: Order| -> (i64, i64, i64) {
        match o {
            Order::Mdy => (year_of(c_n), a_n, b_n),
            Order::Dmy => (year_of(c_n), b_n, a_n),
            Order::Ymd => (year_of(a_n), b_n, c_n),
            Order::Ydm => (year_of(a_n), c_n, b_n),
            Order::Myd => (year_of(b_n), a_n, c_n),
            Order::Dym => (year_of(b_n), c_n, a_n),
        }
    };
    let (y, m, d) = reading(order.unwrap_or(Order::Ymd));
    if let Some(found) = valid(y, m, d, DATE) {
        return Some(found);
    }
    // A slash or dash date that the order does not fit reads as year-month-day (26/5/13 under MDY and MYD, 2026/5/13 under YDM).
    if plain_sep && fallback {
        let (y, m, d) = reading(Order::Ymd);
        return valid(y, m, d, DATE);
    }
    None
}

/// Day and month without a year (`3/5`, `3-5`, `3.5` under a date order): the current year.
fn two(a: &str, b: &str, sep: char, order: Option<Order>, year: i32) -> Option<(i64, i64, i64, &'static str)> {
    let (a_n, b_n) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
    // DYM can split 2026/5 into day 20, year 26, month 5.
    if a.len() == 4 && sep == '/' {
        if order == Some(Order::Dym) {
            if let Some(date) = valid(year_of(a_n % 100), b_n, a_n / 100, DATE) { return Some(date); }
        }
        return valid(a_n, b_n, 1, MONTH_YEAR);
    }
    // A month and a four-digit year, as 5/2026: under MDY the digits are a day and a two-digit year (2026-05-20); under MYD and
    // DYM a month and a year (May 2026). Other orders keep it as text.
    if b.len() == 4 && sep == '/' {
        return match order {
            Some(Order::Mdy) => valid(year_of(b_n % 100), a_n, b_n / 100, DATE),
            Some(Order::Myd | Order::Dym) => valid(b_n, a_n, 1, MONTH_YEAR),
            _ => None,
        };
    }
    // A comma and three digits, as 1,234: under MDY a month, a day and a one-digit year (2004-01-23); under YDM a year, a day
    // and a month (2001-04-23). Other orders read the number 1,234.
    if b.len() == 3 && sep == ',' {
        return match order {
            Some(Order::Mdy) => valid(year_of(b_n % 10), a_n, b_n / 10, DATE),
            Some(Order::Ydm) => valid(year_of(a_n), b_n % 10, b_n / 10, DATE),
            _ => None,
        };
    }
    if sep == ',' || (sep == '.' && order.is_none()) {
        return None;
    }
    let (m, d) = match order {
        Some(Order::Dmy | Order::Myd | Order::Dym) => (b_n, a_n),
        _ => (a_n, b_n),
    };
    // When the day-first reading is no date (5/13 under DMY has month 13), a slash or dash reads as month and day.
    valid(i64::from(year), m, d, DAY_MONTH).or_else(|| if matches!(sep, '/' | '-') { valid(i64::from(year), a_n, b_n, DAY_MONTH) } else { None })
}

/// Four digits with no separator, under a date order only: a month and day pair, or under the day-first orders a day and
/// month pair and then a month and two-digit year (`1234` is December 1934).
fn four(digits: &str, order: Option<Order>, year: i32) -> Option<(i64, i64, i64, &'static str)> {
    let order = order?;
    if digits.len() != 4 {
        return None;
    }
    let first: i64 = digits[..2].parse().ok()?;
    let last: i64 = digits[2..].parse().ok()?;
    let year = i64::from(year);
    match order {
        Order::Mdy | Order::Ymd | Order::Ydm => valid(year, first, last, DAY_MONTH).or_else(|| valid(year, last, first, DAY_MONTH)),
        Order::Dmy | Order::Myd | Order::Dym => {
            valid(year, last, first, DAY_MONTH).or_else(|| valid(year_of(last), first, 1, MONTH_YEAR))
        }
    }
}

/// The seconds fraction of `h:mm` or `h:mm:ss`.
fn clock(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let s: u32 = if parts.len() == 3 { parts[2].parse().ok()? } else { 0 };
    if h > 23 || m > 59 || s > 59 {
        return None;
    }
    Some(f64::from(h * 3600 + m * 60 + s) / 86_400.0)
}

/// `10:30` as a month and a day: one or two digits on each side of the colon.
fn month_and_day(text: &str) -> Option<(i64, i64)> {
    let (a, b) = text.split_once(':')?;
    let digits = |p: &str| !p.is_empty() && p.len() <= 2 && p.bytes().all(|c| c.is_ascii_digit());
    if !(digits(a) && digits(b)) {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// Excel's year for a one- or two-digit year.
fn year_of(two_digits: i64) -> i64 {
    if two_digits < 30 {
        2000 + two_digits
    } else {
        1900 + two_digits
    }
}

fn valid(year: i64, month: i64, day: i64, format: &'static str) -> Option<(i64, i64, i64, &'static str)> {
    let fits = (1900..=9999).contains(&year) && (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day);
    fits.then_some((year, month, day, format))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// The Excel serial of a date (1900 date system: serial 1 is 1900-01-01, 25569 is 1970-01-01).
fn serial(year: i64, month: i64, day: i64) -> f64 {
    // The 1900 system reserves serial 60 for its fictitious leap day.
    (days_from_civil(year, month, day) + 25_569 - i64::from(year == 1900 && month < 3)) as f64
}

/// Days from 1970-01-01 to the date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year of a day count from 1970-01-01.
fn civil_year(days: i64) -> i32 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const YEAR: i32 = 2026;

    /// The serial of a date, from the same formula the module uses (checked against Excel's values below).
    fn on(year: i64, month: i64, day: i64) -> f64 {
        serial(year, month, day)
    }

    fn general(text: &str) -> Stored {
        stored(text, None, YEAR)
    }

    fn under(order: Order, text: &str) -> Stored {
        stored(text, Some(order), YEAR)
    }

    fn date(serial: f64, format: &'static str) -> Stored {
        Stored::Date { serial, format }
    }

    fn text(value: &str) -> Stored {
        Stored::Text(value.to_owned())
    }

    #[test]
    fn the_serials_are_excels() {
        assert_eq!(on(2026, 12, 4), 46_360.0);
        assert_eq!(on(2026, 4, 12), 46_124.0);
        assert_eq!(on(2012, 4, 26), 41_025.0);
        assert_eq!(on(2004, 12, 26), 38_347.0);
        assert_eq!(on(2026, 3, 5), 46_086.0);
        assert_eq!(on(2026, 5, 3), 46_145.0);
        assert_eq!(on(1934, 12, 1), 12_754.0);
        assert_eq!(on(2000, 1, 1), 36_526.0);
        assert_eq!(civil_year(20_791), 2026);
    }

    #[test]
    fn general_reads_iso_and_slash_dates_and_keeps_numbers_and_text_as_they_are() {
        assert_eq!(general("2026-12-04"), date(on(2026, 12, 4), DATE));
        assert_eq!(general("2026/12/04"), date(on(2026, 12, 4), DATE));
        assert_eq!(general("12/4/26"), date(on(2012, 4, 26), DATE));
        assert_eq!(general("4/12/26"), date(on(2004, 12, 26), DATE));
        assert_eq!(general("1-2-3"), date(on(2001, 2, 3), DATE));
        assert_eq!(general("2026-12-04 10:30"), date(on(2026, 12, 4) + 0.4375, DATE_TIME));
        assert_eq!(general("3/5"), date(on(2026, 3, 5), DAY_MONTH));
        assert_eq!(general("10:30"), Stored::Number { value: 0.4375, format: Some(TIME) });
        assert_eq!(general("2026.12.04"), text("2026.12.04"));
        assert_eq!(general("12/04/2026"), text("12/04/2026"));
        assert_eq!(general("12-04-2026"), text("12-04-2026"));
        assert_eq!(general("2026-02-30"), text("2026-02-30"));
        assert_eq!(general("1,234"), Stored::Number { value: 1234.0, format: Some(THOUSANDS) });
        assert_eq!(general("1234"), Stored::Number { value: 1234.0, format: None });
        assert_eq!(general(" 12 "), Stored::Number { value: 12.0, format: None });
        assert_eq!(general("3.5"), Stored::Number { value: 3.5, format: None });
        assert_eq!(general("1E3"), Stored::Number { value: 1000.0, format: Some(SCIENTIFIC) });
        assert_eq!(general("-3"), Stored::Number { value: -3.0, format: None });
        assert_eq!(general("45000.5"), Stored::Number { value: 45_000.5, format: None });
        assert_eq!(general("TRUE"), Stored::Bool(true));
        assert_eq!(general("abc"), text("abc"));
    }

    #[test]
    fn the_order_decides_slash_dates_with_two_digit_years() {
        assert_eq!(under(Order::Mdy, "12/4/26"), date(on(2026, 12, 4), DATE));
        assert_eq!(under(Order::Dmy, "12/4/26"), date(on(2026, 4, 12), DATE));
        assert_eq!(under(Order::Myd, "12/4/26"), date(on(2004, 12, 26), DATE));
        assert_eq!(under(Order::Dym, "12/4/26"), date(on(2012, 4, 26), DATE));
        assert_eq!(under(Order::Ydm, "12/4/26"), date(on(2012, 4, 26), DATE));
        assert_eq!(under(Order::Ymd, "4/12/26"), date(on(2004, 12, 26), DATE));
        assert_eq!(under(Order::Myd, "4/12/26"), date(on(2012, 4, 26), DATE));
        assert_eq!(under(Order::Dym, "4/12/26"), date(on(2004, 12, 26), DATE));
    }

    /// Excel 16 (COM, ko-KR): a date that the chosen order does not fit reads as year-month-day (`2026/5/13` under YDM, `26/5/13`
    /// under MDY and MYD), and a two-part `5/13` under the day-first orders reads as May 13 of the year (the measured year is 2026).
    #[test]
    fn a_date_the_order_does_not_fit_reads_as_year_month_day_or_month_and_day() {
        assert_eq!(under(Order::Ydm, "2026/5/13"), date(on(2026, 5, 13), DATE));
        assert_eq!(under(Order::Ydm, "2026-05-13"), date(on(2026, 5, 13), DATE));
        assert_eq!(under(Order::Ydm, "2024/2/29"), date(on(2024, 2, 29), DATE));
        assert_eq!(under(Order::Mdy, "26/5/13"), date(on(2026, 5, 13), DATE));
        assert_eq!(under(Order::Myd, "26/5/13"), date(on(2026, 5, 13), DATE));
        assert_eq!(under(Order::Dmy, "5/13"), date(on(2026, 5, 13), DAY_MONTH));
        assert_eq!(under(Order::Dym, "5/13"), date(on(2026, 5, 13), DAY_MONTH));
        assert_eq!(under(Order::Myd, "5/13"), date(on(2026, 5, 13), DAY_MONTH));
        assert_eq!(under(Order::Mdy, "2026/5/13"), date(on(2026, 5, 13), DATE));
    }

    #[test]
    fn four_digit_years_are_read_under_month_day_year_and_day_month_year_only() {
        assert_eq!(under(Order::Mdy, "12/04/2026"), date(on(2026, 12, 4), DATE));
        assert_eq!(under(Order::Dmy, "12/04/2026"), date(on(2026, 4, 12), DATE));
        assert_eq!(under(Order::Dmy, "12.04.2026"), date(on(2026, 4, 12), DATE));
        assert_eq!(under(Order::Ymd, "12/04/2026"), text("12/04/2026"));
        assert_eq!(under(Order::Myd, "12/04/2026"), text("12/04/2026"));
    }

    #[test]
    fn iso_dates_read_day_then_month_only_under_ydm() {
        assert_eq!(under(Order::Ydm, "2026-12-04"), date(on(2026, 4, 12), DATE));
        assert_eq!(under(Order::Ydm, "2026.12.04"), date(on(2026, 4, 12), DATE));
        assert_eq!(under(Order::Ydm, "2026-13-01"), date(on(2026, 1, 13), DATE));
        assert_eq!(under(Order::Mdy, "2026-13-01"), text("2026-13-01"));
        assert_eq!(under(Order::Ymd, "2026.12.04"), date(on(2026, 12, 4), DATE));
        assert_eq!(under(Order::Mdy, "2026.12.04"), text("2026.12.04"));
    }

    #[test]
    fn dot_and_comma_separate_two_digit_year_dates_under_mdy_dmy_ymd_and_myd_only() {
        assert_eq!(under(Order::Mdy, "1.2.26"), date(on(2026, 1, 2), DATE));
        assert_eq!(under(Order::Ymd, "1.2.26"), date(on(2001, 2, 26), DATE));
        assert_eq!(under(Order::Myd, "1.2.26"), date(on(2002, 1, 26), DATE));
        assert_eq!(under(Order::Dym, "1.2.26"), text("1.2.26"));
        assert_eq!(under(Order::Mdy, "1,2,26"), date(on(2026, 1, 2), DATE));
        assert_eq!(under(Order::Ydm, "1,2,26"), text("1,2,26"));
        assert_eq!(general("1,2,26"), text("1,2,26"));
    }

    #[test]
    fn two_part_dates_are_month_day_except_under_the_day_first_orders() {
        assert_eq!(under(Order::Mdy, "3.5"), date(on(2026, 3, 5), DAY_MONTH));
        assert_eq!(under(Order::Ymd, "3/5"), date(on(2026, 3, 5), DAY_MONTH));
        assert_eq!(under(Order::Dmy, "3/5"), date(on(2026, 5, 3), DAY_MONTH));
        assert_eq!(under(Order::Myd, "3.5"), date(on(2026, 5, 3), DAY_MONTH));
        assert_eq!(under(Order::Dym, "3-5"), date(on(2026, 5, 3), DAY_MONTH));
    }

    #[test]
    fn four_digits_are_a_month_and_day_pair_or_a_day_and_month_pair() {
        assert_eq!(under(Order::Mdy, "1204"), date(on(2026, 12, 4), DAY_MONTH));
        assert_eq!(under(Order::Dmy, "1204"), date(on(2026, 4, 12), DAY_MONTH));
        assert_eq!(under(Order::Dmy, "0112"), date(on(2026, 12, 1), DAY_MONTH));
        assert_eq!(under(Order::Mdy, "3112"), date(on(2026, 12, 31), DAY_MONTH));
        assert_eq!(under(Order::Dmy, "1234"), date(on(1934, 12, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dmy, "1299"), date(on(1999, 12, 1), MONTH_YEAR));
        assert_eq!(under(Order::Mdy, "1234"), Stored::Number { value: 1234.0, format: None });
        assert_eq!(under(Order::Ymd, "2034"), Stored::Number { value: 2034.0, format: None });
        assert_eq!(under(Order::Ymd, "1299"), Stored::Number { value: 1299.0, format: None });
    }

    #[test]
    fn a_date_with_a_time_reads_year_month_day_whatever_the_order() {
        let fraction = (9.0 * 3600.0 + 5.0 * 60.0) / 86_400.0;
        assert_eq!(under(Order::Ydm, "2026-1-5 9:05"), date(on(2026, 1, 5) + fraction, DATE_TIME));
        assert_eq!(under(Order::Mdy, "12/4/26 10:30"), date(on(2012, 4, 26) + 0.4375, DATE_TIME));
    }

    #[test]
    fn a_part_that_is_no_date_or_number_stays_text_under_every_order() {
        for order in [Order::Mdy, Order::Dmy, Order::Ymd, Order::Ydm, Order::Myd, Order::Dym] {
            assert_eq!(under(order, "abc"), text("abc"));
            assert_eq!(under(order, "45000"), Stored::Number { value: 45_000.0, format: None });
            assert_eq!(under(order, "TRUE"), Stored::Bool(true));
        }
    }

    #[test]
    fn the_year_of_two_digit_years_is_20xx_below_30() {
        assert_eq!(year_of(29), 2029);
        assert_eq!(year_of(30), 1930);
        assert_eq!(year_of(99), 1999);
    }

    const SET_2: [&str; 26] = [
        "12-04-2026", "12-4-26", "4-12-26", "2026-1-5", "2026-1-5 9:05", "12/4/26 10:30", "1204", "0112", "2034", "1299", "3112",
        "1,2,26", "1.2.26", "12.04.2026", "3/5", "3-5", "2026/5", "5/2026", "1-2-3", "2026-02-30", "2026-13-01", "45000.5", "-3",
        "1E3", "10:30", "2026/12/04 10:30:15",
    ];
    const SET_1: [&str; 16] = [
        "2026-12-04", "2026/12/04", "2026.12.04", "12/04/2026", "04/12/2026", "12/4/26", "4/12/26", "2026-12-04 10:30", "1,234",
        "1234", " 12 ", "3.5", "TRUE", "abc", "0", "45000",
    ];

    /// What Excel reports for a stored part, in the shape of the Excel truth files (type, value, number format). The text
    /// column reports every text as "@", and General as "G/표준".
    #[test]
    fn excel_16_reads_year_month_and_clock_pairs_like_the_truth() {
        // DYM interprets the four digits as day and year; the other sampled orders use year and month.
        assert_eq!(general("2026/5"), date(on(2026, 5, 1), MONTH_YEAR));
        assert_eq!(under(Order::Ydm, "2026/5"), date(on(2026, 5, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "2026/5"), date(on(2026, 5, 20), DATE));
        assert_eq!(under(Order::Dym, "2025/5"), date(on(2025, 5, 20), DATE));
        assert_eq!(under(Order::Dym, "2031/7"), date(on(1931, 7, 20), DATE));
        assert_eq!(under(Order::Dym, "1901/3"), date(on(2001, 3, 19), DATE));
        assert_eq!(under(Order::Dym, "2005/10"), date(on(2005, 10, 20), DATE));
        assert_eq!(under(Order::Dym, "3226/5"), date(on(3226, 5, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "3126/2"), date(on(3126, 2, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "3026/2"), date(on(3026, 2, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "2924/2"), date(on(2024, 2, 29), DATE));
        assert_eq!(under(Order::Dym, "2925/2"), date(on(2925, 2, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "2000/1"), date(on(2000, 1, 20), DATE));
        assert_eq!(under(Order::Dym, "2026/13"), text("2026/13"));
        assert_eq!(under(Order::Dym, "0026/5"), text("0026/5"));
        // 5/2026 is May 2026 under MYD and DYM, and under MDY the digits 20 and 26 are the day and year.
        assert_eq!(under(Order::Myd, "5/2026"), date(on(2026, 5, 1), MONTH_YEAR));
        assert_eq!(under(Order::Dym, "5/2026"), date(on(2026, 5, 1), MONTH_YEAR));
        assert_eq!(under(Order::Mdy, "5/2026"), date(on(2026, 5, 20), DATE));
        assert_eq!(under(Order::Dmy, "5/2026"), text("5/2026"));
        assert_eq!(general("5/2026"), text("5/2026"));
        // 1,234 is a date under MDY (2004-01-23) and YDM (2001-04-23), and the number 1234 under the other orders.
        assert_eq!(under(Order::Mdy, "1,234"), date(on(2004, 1, 23), DATE));
        assert_eq!(under(Order::Ydm, "1,234"), date(on(2001, 4, 23), DATE));
        assert_eq!(under(Order::Dmy, "1,234"), Stored::Number { value: 1234.0, format: Some(THOUSANDS) });
        assert_eq!(general("1,234"), Stored::Number { value: 1234.0, format: Some(THOUSANDS) });
        // 10:30 is October 30 under every date order, and a time under General.
        for order in [Order::Mdy, Order::Dmy, Order::Ymd, Order::Myd, Order::Dym, Order::Ydm] {
            assert_eq!(under(order, "10:30"), date(on(2026, 10, 30), DAY_MONTH));
        }
        assert_eq!(general("10:30"), Stored::Number { value: 0.4375, format: Some(TIME) });
    }

    fn as_excel_reports(stored: &Stored, text_column: bool) -> serde_json::Value {
        match stored {
            Stored::Text(text) => serde_json::json!({"type": "str", "value": text, "number_format": if text_column { "@" } else { "G/표준" }}),
            Stored::Bool(value) => serde_json::json!({"type": "bool", "value": value, "number_format": "G/표준"}),
            Stored::Number { value, format } => serde_json::json!({"type": "float", "value": value, "number_format": format.unwrap_or("G/표준")}),
            Stored::Date { serial, format } => serde_json::json!({"type": "float", "value": serial, "number_format": format}),
        }
    }

    /// Writes what the module stores for each truth sample under each column format (year 2026, as the captures ran), for the
    /// Python check against Excel (target/agile/x5/g/compare_text_columns.py). Runs only with DLT_TEXT_TRUTH_OUT set to the file.
    #[test]
    #[ignore = "writes the module's values for the Excel truth check"]
    fn writes_the_values_for_the_excel_truth_check() {
        let Ok(path) = std::env::var("DLT_TEXT_TRUTH_OUT") else { return };
        let formats: [(&str, Option<Order>, bool); 8] = [
            ("general", None, false),
            ("text", None, true),
            ("mdy", Some(Order::Mdy), false),
            ("dmy", Some(Order::Dmy), false),
            ("ymd", Some(Order::Ymd), false),
            ("myd", Some(Order::Myd), false),
            ("dym", Some(Order::Dym), false),
            ("ydm", Some(Order::Ydm), false),
        ];
        let column = |samples: &[&str]| -> serde_json::Value {
            let mut out = serde_json::Map::new();
            for (name, order, text_column) in formats {
                let rows: Vec<serde_json::Value> = samples
                    .iter()
                    .map(|sample| {
                        let value = if text_column { Stored::Text((*sample).to_owned()) } else { stored(sample, order, 2026) };
                        as_excel_reports(&value, text_column)
                    })
                    .collect();
                out.insert(name.to_owned(), serde_json::Value::Array(rows));
            }
            serde_json::Value::Object(out)
        };
        let dump = serde_json::json!({"set_2": column(&SET_2), "set_1": column(&SET_1)});
        std::fs::write(&path, serde_json::to_string_pretty(&dump).unwrap()).unwrap();
    }
}
