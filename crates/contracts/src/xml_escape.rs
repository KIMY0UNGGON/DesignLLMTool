//! XML 1.0 escaping shared by every writer of XML text (OOXML and HWPX parts, SVG, chart XML).
//!
//! Two policies, one character table:
//! - [`escape_text`] and [`escape_attr`] refuse a character XML 1.0 cannot hold (the `Char` production) and report it,
//!   for package parts where silently changing content would be data loss;
//! - [`escape_lossy`] drops such characters, for output that is derived from the model and rebuilt on every export
//!   (SVG, chart text), where an export must not fail on a stray control character.
//!
//! Each is one pass over the text.

/// Whether XML 1.0 can represent `ch` (the `Char` production). Surrogates are not `char`s, so the excluded characters are
/// the C0 controls other than tab, LF and CR, and U+FFFE and U+FFFF.
pub fn is_xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// The first character of `text` that XML 1.0 cannot represent.
pub fn first_invalid_char(text: &str) -> Option<char> {
    text.chars().find(|ch| !is_xml_char(*ch))
}

/// Escapes text content: `&`, `<` and `>`, and carriage returns as `&#13;` so they survive line-end normalization.
/// `Err` carries the first character XML cannot represent.
pub fn escape_text(text: &str) -> Result<String, char> {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            ch if !is_xml_char(ch) => return Err(ch),
            ch => out.push(ch),
        }
    }
    Ok(out)
}

/// Escapes an attribute value for double-quoted output. Tab, LF and CR are written as character references, so
/// attribute-value normalization cannot change them. `Err` carries the first character XML cannot represent.
pub fn escape_attr(value: &str) -> Result<String, char> {
    escape_attr_quoted(value, '"')
}

/// [`escape_attr`] for a value inside `quote` quotes (`"` or `'`): in single quotes `'` is escaped as well.
pub fn escape_attr_quoted(value: &str, quote: char) -> Result<String, char> {
    let mut out = String::with_capacity(value.len() + value.len() / 8);
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' if quote == '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            ch if !is_xml_char(ch) => return Err(ch),
            ch => out.push(ch),
        }
    }
    Ok(out)
}

/// Escapes `text` for XML text or a quoted attribute value (`&`, `<`, `>`, `"`, `'`), dropping characters XML cannot
/// represent. White space is kept as it is.
pub fn escape_lossy(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            ch if !is_xml_char(ch) => {}
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_character_table_is_the_xml_char_production() {
        for ok in ['\t', '\n', '\r', ' ', '\u{D7FF}', '\u{E000}', '\u{FFFD}', '\u{10000}', '\u{10FFFF}', '\u{85}', '한'] {
            assert!(is_xml_char(ok), "{:?}", ok);
        }
        for bad in ['\u{0}', '\u{1}', '\u{8}', '\u{B}', '\u{C}', '\u{1F}', '\u{FFFE}', '\u{FFFF}'] {
            assert!(!is_xml_char(bad), "{:?}", bad);
        }
    }

    #[test]
    fn strict_escaping_refuses_and_lossy_escaping_drops() {
        assert_eq!(escape_text("a<b & c>\r\n\"'").unwrap(), "a&lt;b &amp; c&gt;&#13;\n\"'");
        assert_eq!(escape_attr("a\"b'c\t\n\r<&>").unwrap(), "a&quot;b'c&#9;&#10;&#13;&lt;&amp;&gt;");
        assert_eq!(escape_attr_quoted("a\"b'c", '\'').unwrap(), "a&quot;b&apos;c");
        assert_eq!(escape_text("ok\u{1}"), Err('\u{1}'));
        assert_eq!(escape_attr("\u{FFFF}"), Err('\u{FFFF}'));
        assert_eq!(escape_lossy("x\u{1}<y>\u{FFFE}\"'&"), "x&lt;y&gt;&quot;&apos;&amp;");
        assert_eq!(first_invalid_char("abc\u{B}d"), Some('\u{B}'));
    }
}
