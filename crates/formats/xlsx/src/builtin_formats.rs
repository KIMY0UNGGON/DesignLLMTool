//! Built-in number formats and the default paper of the user's locale (X5-E). A cell whose `numFmtId` is below 164 names a
//! built-in format, and the file does not carry its code: Excel picks the code by locale. The Korean table is Excel 16's
//! (ko-KR, the `NumberFormat` of each id in the probe). Ids a table does not list keep the code the model gives them.

use std::sync::OnceLock;

/// ko-KR, Excel 16: `NumberFormat` of the built-in ids. Shown in the probe as 2026-01-04 12:00 for 14 and 22.
const KOREAN: &[(u32, &str)] = &[
    // Currency and accounting ids 5-8 and 41-44 (record 124): Excel 16 saves them as these codes under ko-KR.
    (5, "\"₩\"#,##0;\\-\"₩\"#,##0"),
    (6, "\"₩\"#,##0;[Red]\\-\"₩\"#,##0"),
    (7, "\"₩\"#,##0.00;\\-\"₩\"#,##0.00"),
    (8, "\"₩\"#,##0.00;[Red]\\-\"₩\"#,##0.00"),
    (37, "#,##0;\\-#,##0"),
    (38, "#,##0;[Red]\\-#,##0"),
    (39, "#,##0.00;\\-#,##0.00"),
    (40, "#,##0.00;[Red]\\-#,##0.00"),
    (41, "_-* #,##0_-;\\-* #,##0_-;_-* \"-\"_-;_-@_-"),
    (42, "_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-"),
    (43, "_-* #,##0.00_-;\\-* #,##0.00_-;_-* \"-\"??_-;_-@_-"),
    (44, "_-\"₩\"* #,##0.00_-;\\-\"₩\"* #,##0.00_-;_-\"₩\"* \"-\"??_-;_-@_-"),
    (14, "yyyy-mm-dd"),
    (15, "dd-mmm-yy"),
    (16, "dd-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "yyyy-mm-dd h:mm"),
    (27, "yyyy\"年\" mm\"月\" dd\"日\""),
    (28, "mm-dd"),
    (29, "mm-dd"),
    (30, "mm-dd-yy"),
    (31, "yyyy\"년\" mm\"월\" dd\"일\""),
    (32, "h\"시\" mm\"분\""),
    (33, "h\"시\" mm\"분\" ss\"초\""),
    (34, "yyyy/mm/dd"),
    (35, "yyyy-mm-dd"),
    (36, "yyyy\"年\" mm\"月\" dd\"日\""),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mm:ss.0"),
    (50, "yyyy\"年\" mm\"月\" dd\"日\""),
    (51, "mm-dd"),
    (52, "yyyy/mm/dd"),
    (53, "yyyy-mm-dd"),
    (54, "mm-dd"),
    (55, "yyyy/mm/dd"),
    (56, "yyyy-mm-dd"),
    (57, "yyyy\"年\" mm\"月\" dd\"日\""),
    (58, "mm-dd"),
];

/// en-US: the date and time ids that differ from the ECMA-376 defaults (14 is `m/d/yyyy` in en-US Excel).
const ENGLISH: &[(u32, &str)] = &[
    (14, "m/d/yyyy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yyyy h:mm"),
];

/// The code of built-in format `id` in the user's locale, when the table lists it. Ids from 164 up are custom formats.
pub(crate) fn builtin_code(id: u32) -> Option<&'static str> {
    match id {
        // Excel's General has a display width limit. The standalone model keeps nine decimals.
        0 => Some("general"),
        // A quoted separator preserves Excel's alignment spaces via the common formatter.
        12 => Some("#\" \"?/?"),
        _ => builtin_code_in(locale_name(), id),
    }
}

/// `builtin_code` for a locale name such as `ko-KR`: the Korean table for Korean, the English table otherwise.
fn builtin_code_in(locale: &str, id: u32) -> Option<&'static str> {
    if id >= 164 {
        return None;
    }
    let table = if language(locale).eq_ignore_ascii_case("ko") { KOREAN } else { ENGLISH };
    table.iter().find(|(known, _)| *known == id).map(|(_, code)| *code)
}

/// The character a `/` in a date format shows in the user's locale: `-` for ko-KR (Excel 16 measured, record 124), `/` otherwise.
pub(crate) fn date_separator() -> &'static str {
    date_separator_in(locale_name())
}

pub(crate) fn korean() -> bool {
    language(locale_name()).eq_ignore_ascii_case("ko")
}

fn date_separator_in(locale: &str) -> &'static str {
    if language(locale).eq_ignore_ascii_case("ko") { "-" } else { "/" }
}

/// Regions whose default paper is Letter (OOXML code 1): the `US-Letter` territories of CLDR `common/supplemental/
/// supplementalData.xml` (`<measurementData>`, `<paperSize type="US-Letter">`). CLDR gives every other territory A4
/// (`<paperSize type="A4" territories="001"/>`), so the other regions default to A4 (code 9).
const LETTER_REGIONS: &[&str] = &["BZ", "CA", "CL", "CO", "CR", "GT", "MX", "NI", "PA", "PH", "PR", "SV", "US", "VE"];

/// The default paper size of the user's locale as an OOXML `paperSize` code, for a `pageSetup` without the attribute.
pub(crate) fn default_paper_size() -> u32 {
    paper_for_locale(locale_name())
}

/// `default_paper_size` for a locale name. A name with no region, or no name at all, gives Letter.
fn paper_for_locale(locale: &str) -> u32 {
    match region(locale) {
        Some(code) if LETTER_REGIONS.iter().any(|letter| letter.eq_ignore_ascii_case(code)) => 1,
        Some(_) => 9,
        None => 1,
    }
}

/// The language subtag of a locale name (`ko` in `ko-KR`).
fn language(locale: &str) -> &str {
    locale.split(['-', '_']).next().unwrap_or("")
}

/// The region subtag of a locale name (`KR` in `ko-KR`): a two-letter or three-digit part after the language.
fn region(locale: &str) -> Option<&str> {
    locale.split(['-', '_']).skip(1).find(|part| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic())) || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The user's locale name, read once: `ko-KR` and so on, or empty when it cannot be read. In tests, the locale `with_locale`
/// pins on this thread.
fn locale_name() -> &'static str {
    #[cfg(test)]
    if let Some(pinned) = PINNED_LOCALE.with(std::cell::Cell::get) {
        return pinned;
    }
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| user_locale().unwrap_or_default())
}

#[cfg(test)]
thread_local! {
    static PINNED_LOCALE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` on this thread as if the user's locale were `locale`. A replay of Excel measurements pins the locale Excel was
/// measured in, so its expected displays do not depend on the locale of the machine that runs the test.
#[cfg(test)]
pub(crate) fn with_locale<T>(locale: &'static str, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static str>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PINNED_LOCALE.with(|pinned| pinned.set(self.0));
        }
    }
    let _restore = Restore(PINNED_LOCALE.with(|pinned| pinned.replace(Some(locale))));
    f()
}

/// The user's default locale name, such as `ko-KR`; `None` when it cannot be read. Windows asks the system; elsewhere the
/// `LC_ALL` or `LANG` variable is read, and the POSIX names `C` and `POSIX` select nothing.
fn user_locale() -> Option<String> {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetUserDefaultLocaleName(name: *mut u16, count: i32) -> i32;
        }
        // LOCALE_NAME_MAX_LENGTH is 85 UTF-16 units including the terminating zero.
        let mut buffer = [0u16; 85];
        // SAFETY: the buffer holds the 85 units the API may write.
        let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
        (written > 1).then(|| String::from_utf16_lossy(&buffer[..written as usize - 1]))
    }
    #[cfg(not(windows))]
    {
        let raw = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).ok()?;
        let name = raw.split('.').next()?.replace('_', "-");
        (!name.is_empty() && name != "C" && name != "POSIX").then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_ids_follow_the_locale_table() {
        assert_eq!(builtin_code_in("ko-KR", 22), Some("yyyy-mm-dd h:mm"));
        assert_eq!(builtin_code_in("en-US", 14), Some("m/d/yyyy"));
        assert_eq!(builtin_code_in("ko-KR", 0), None);
        assert_eq!(builtin_code_in("ko-KR", 164), None);
    }

    #[test]
    fn default_paper_follows_the_region() {
        assert_eq!(paper_for_locale("ko-KR"), 9);
        assert_eq!(paper_for_locale("en-US"), 1);
        assert_eq!(paper_for_locale("en_GB"), 9);
        assert_eq!(paper_for_locale("es-PR"), 1);
        assert_eq!(paper_for_locale("es-VE"), 1);
        assert_eq!(paper_for_locale("es-DO"), 9);
        assert_eq!(paper_for_locale("pt-BR"), 9);
        assert_eq!(paper_for_locale(""), 1);
    }

    #[test]
    fn a_pinned_locale_picks_the_table_on_its_thread_only() {
        let (korean, english) = (with_locale("ko-KR", || builtin_code(14)), with_locale("en-US", || builtin_code(14)));
        assert_eq!((korean, english), (Some("yyyy-mm-dd"), Some("m/d/yyyy")));
        assert_eq!(with_locale("ko-KR", || std::thread::spawn(locale_name).join().unwrap()), user_locale().unwrap_or_default());
        assert_eq!(locale_name(), user_locale().unwrap_or_default(), "the pin ends with the call");
    }

    /// Excel 16 ko-KR values (record 124, measured 2026-12-13): the displayed text, fill characters collapsed as the
    /// replay collapses them.
    fn ko_shown(id: u32, value: f64) -> String {
        with_locale("ko-KR", || crate::format_summary_number(value, builtin_code(id).unwrap(), 0, false)).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn korean_currency_and_accounting_ids_show_excel_text() {
        assert_eq!(ko_shown(5, -1234.5678), "-₩1,235");
        assert_eq!(ko_shown(6, -1234.5678), "-₩1,235");
        assert_eq!(ko_shown(7, 1234.5678), "₩1,234.57");
        assert_eq!(ko_shown(8, 1234.5678), "₩1,234.57");
        assert_eq!(ko_shown(37, -1234.5678), "-1,235");
        assert_eq!(ko_shown(37, 1234.5678), "1,235");
        assert_eq!(ko_shown(38, 1234.5678), "1,235");
        assert_eq!(ko_shown(39, -1234.5678), "-1,234.57");
        assert_eq!(ko_shown(40, 1234.5678), "1,234.57");
        assert_eq!(ko_shown(41, -1234.5678), "- 1,235");
        assert_eq!(ko_shown(42, 1234.5678), "₩ 1,235");
        assert_eq!(ko_shown(42, 0.0), "₩ -");
        assert_eq!(ko_shown(43, -1234.5678), "- 1,234.57");
        assert_eq!(ko_shown(44, 1234.5678), "₩ 1,234.57");
    }

    #[test]
    fn a_slash_in_a_date_format_shows_the_locale_date_separator() {
        assert_eq!(with_locale("ko-KR", || crate::format_summary_number(45293.520833, "yy/m/d", 0, true)), "24-1-2");
        assert_eq!(with_locale("ko-KR", || crate::format_summary_number(45293.520833, "m/d", 0, true)), "1-2");
        assert_eq!(with_locale("en-US", || crate::format_summary_number(45293.520833, "yy/m/d", 0, true)), "24/1/2");
        // A built-in id keeps its `/` (ko-KR id 34 shows 2024/01/02 in Excel), and `AM/PM` is not a date separator.
        assert_eq!(with_locale("ko-KR", || crate::format_summary_number(45293.0, "yyyy/mm/dd", 0, false)), "2024/01/02");
        assert_eq!(with_locale("ko-KR", || crate::format_summary_number(0.5, "h:mm AM/PM", 0, true)), "12:00 PM");
        assert_eq!(date_separator_in("ko-KR"), "-");
        assert_eq!(date_separator_in("en-US"), "/");
    }

    #[test]
    fn language_and_region_are_read_from_locale_names() {
        assert_eq!(region("zh-Hant-TW"), Some("TW"));
        assert_eq!(region("sr-Latn"), None);
        assert_eq!(language("ko_KR"), "ko");
    }
}
