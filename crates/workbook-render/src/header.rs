//! Header and footer codes: `&P` page, `&N` pages, `&D` date, `&T` time, `&F` file, `&A` sheet, `&&` ampersand.
//! Font, size and style codes are dropped; the section codes `&L`, `&C` and `&R` are not used here, because the
//! three sections are stored as separate strings.

/// Values that the codes stand for on one page.
pub struct Fields<'a> {
    pub page: u32,
    pub pages: u32,
    pub date: &'a str,
    pub time: &'a str,
    pub file: &'a str,
    pub sheet: &'a str,
}

/// Replaces the codes in one header or footer section.
pub fn substitute(raw: &str, fields: &Fields<'_>) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('P') => out.push_str(&fields.page.to_string()),
            Some('N') => out.push_str(&fields.pages.to_string()),
            Some('D') => out.push_str(fields.date),
            Some('T') => out.push_str(fields.time),
            Some('F') => out.push_str(fields.file),
            Some('A') => out.push_str(fields.sheet),
            Some('&') => out.push('&'),
            Some('"') => {
                // A font name runs to the closing quote.
                for skipped in chars.by_ref() {
                    if skipped == '"' {
                        break;
                    }
                }
            }
            Some('K') => {
                // A colour is six hex digits.
                for _ in 0..6 {
                    chars.next();
                }
            }
            Some(d) if d.is_ascii_digit() => {
                // A font size: the remaining digits.
                while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    out
}

/// `&D` as Excel prints it under ko-KR: the short date `yyyy-MM-dd`.
pub fn print_date(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// `&T` as Excel prints it: a 12-hour time with an unpadded hour and English `AM` or `PM`, also under ko-KR.
pub fn print_time(hour: u32, minute: u32) -> String {
    let marker = if hour < 12 { "AM" } else { "PM" };
    let hour12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour12}:{minute:02} {marker}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Fields<'static> {
        Fields { page: 3, pages: 7, date: "2026-12-04", time: "09:30", file: "book.xlsx", sheet: "Sales" }
    }

    #[test]
    fn print_date_and_time_match_excel_output() {
        assert_eq!(print_date(2026, 12, 4), "2026-12-04");
        assert_eq!(print_time(13, 41), "1:41 PM");
        assert_eq!(print_time(0, 5), "12:05 AM");
        assert_eq!(print_time(12, 0), "12:00 PM");
        assert_eq!(print_time(11, 59), "11:59 AM");
    }

    #[test]
    fn page_and_sheet_codes_are_replaced() {
        assert_eq!(substitute("&P / &N", &fields()), "3 / 7");
        assert_eq!(substitute("&A in &F", &fields()), "Sales in book.xlsx");
    }

    #[test]
    fn ampersand_escape_and_font_codes() {
        assert_eq!(substitute("R&&D", &fields()), "R&D");
        assert_eq!(substitute("&\"Malgun Gothic,Bold\"&14Title", &fields()), "Title");
    }
}
