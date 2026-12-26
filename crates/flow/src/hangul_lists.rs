//! What HWPX and HWP lists share: the text of a number from its level's format, the character of a bullet, and which lists of
//! the contract the two formats take.

use designllm_contracts::{DltError, DltResult, ParagraphFormat, ParagraphList, TextListKind};

/// The text of the level format `format` for a paragraph at level `current` (0-based) of `levels`, where `number` gives the
/// number of a level. `^1`..`^9` and `^:` stand for the number of that level, `^n` for the level path and `^N` for the level
/// path and a period.
pub fn expand(format: &str, levels: usize, current: usize, number: impl Fn(usize) -> String) -> String {
    let mut result = String::new();
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek().copied()) {
            ('^', Some(d @ '0'..=':')) => {
                chars.next();
                let level = (d as u8 - b'0') as usize;
                if (1..=levels).contains(&level) {
                    result.push_str(&number(level - 1));
                }
            }
            ('^', Some(code @ ('n' | 'N'))) => {
                chars.next();
                let path: Vec<String> = (0..=current.min(levels - 1)).map(&number).collect();
                result.push_str(&path.join("."));
                if code == 'N' {
                    result.push('.');
                }
            }
            _ => result.push(ch),
        }
    }
    result
}

/// The bullet of Hangul's 글머리표 button, which it shows as ●.
pub const DEFAULT_BULLET: char = '\u{F06C}';
/// The deepest level (0-based) the engines set: `①`. HWPX needs a compatibility switch for the levels below it.
pub const MAX_LEVEL: u8 = 6;

/// Whether `wanted` asks for the list a paragraph has now. A list without a marker takes the marker there is.
pub fn same_list(wanted: &Option<ParagraphList>, now: &Option<ParagraphList>) -> bool {
    match (wanted, now) {
        (None, None) => true,
        (Some(a), Some(b)) => a.kind == b.kind && a.level == b.level && (a.marker.is_none() || a.marker == b.marker),
        _ => false,
    }
}

/// Refuses an item that `who` does not write, for a paragraph with the list `now`. A level or marker the paragraph has already
/// stays. Returns the bullet to use, or nothing for a number and for a bullet that stays.
pub fn checked_bullet(who: &str, wanted: &ParagraphList, now: &Option<ParagraphList>) -> DltResult<Option<char>> {
    let now = now.as_ref().filter(|now| now.kind == wanted.kind);
    if now.is_none_or(|now| now.level != wanted.level) {
        if wanted.level > MAX_LEVEL {
            return Err(DltError::unsupported(format!("list level {} is not supported for {who}: levels 0 to {MAX_LEVEL} are", wanted.level)));
        }
        if wanted.kind == TextListKind::Bullet && wanted.level != 0 {
            return Err(DltError::unsupported("a bullet has one level in Hangul: level must be 0"));
        }
    }
    match (wanted.kind, wanted.marker.as_deref()) {
        (TextListKind::Numbered, None) => Ok(None),
        (TextListKind::Numbered, Some(_)) => Err(DltError::unsupported(format!("a number format is not supported for {who} lists: leave marker out"))),
        (TextListKind::Bullet, None) if now.is_some() => Ok(None),
        (TextListKind::Bullet, None | Some("\u{25CF}")) => Ok(Some(DEFAULT_BULLET)),
        (TextListKind::Bullet, Some(marker)) => {
            let mut chars = marker.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if !ch.is_control() && !ch.is_whitespace() && u32::from(ch) < 0xFFFE => Ok(Some(ch)),
                (Some(_), None) => Err(DltError::unsupported(format!("this character cannot be a {who} bullet"))),
                _ => Err(DltError::unsupported(format!("a {who} bullet is one character"))),
            }
        }
    }
}

/// `format` with the values of `own` that differ from `from`: the values a caller changed, over those of a new style.
pub fn inherit_format(format: &mut ParagraphFormat, own: &ParagraphFormat, from: &ParagraphFormat) {
    if own.align != from.align { format.align = own.align.clone(); }
    if own.space_before != from.space_before { format.space_before = own.space_before; }
    if own.space_after != from.space_after { format.space_after = own.space_after; }
    if own.indent != from.indent { format.indent = own.indent; }
    if own.page_break_before != from.page_break_before { format.page_break_before = own.page_break_before; }
}

/// The character a bullet is drawn with. Hangul stores its bullets as Wingdings codes in the private use area (its default is
/// U+F06C, which it shows as ●).
pub fn bullet_text(ch: char) -> char {
    match ch {
        '\u{F06C}' => '\u{25CF}',
        '\u{F06E}' => '\u{25A0}',
        '\u{F0A7}' => '\u{25AA}',
        '\u{F075}' => '\u{25C6}',
        '\u{F0A8}' => '\u{25FB}',
        '\u{F0D8}' => '\u{27A2}',
        '\u{F0FC}' => '\u{2713}',
        '\u{F000}'..='\u{F0FF}' => '\u{2022}',
        '\u{00AD}' => '-',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_or_bullet_that_stays_is_not_refused() {
        let list = |kind, level, marker: Option<&str>| ParagraphList { kind, level, marker: marker.map(String::from) };
        let (number, bullet) = (TextListKind::Numbered, TextListKind::Bullet);
        assert_eq!(checked_bullet("HWP", &list(number, 8, None), &Some(list(number, 8, None))).unwrap(), None);
        assert!(checked_bullet("HWP", &list(number, 8, None), &Some(list(number, 7, None))).is_err());
        assert!(checked_bullet("HWP", &list(bullet, 1, None), &Some(list(number, 1, None))).is_err());
        assert_eq!(checked_bullet("HWP", &list(bullet, 1, Some("■")), &Some(list(bullet, 1, None))).unwrap(), Some('■'));
        assert_eq!(checked_bullet("HWP", &list(bullet, 0, None), &None).unwrap(), Some(DEFAULT_BULLET));
        for marker in ["", "->", " ", "\u{FFFF}", "\u{1F600}"] {
            assert!(checked_bullet("HWP", &list(bullet, 0, Some(marker)), &None).is_err(), "{marker:?}");
        }
    }

    #[test]
    fn a_number_follows_its_level_format() {
        let number = |level: usize| ["3", "나", "2"][level].to_string();
        assert_eq!(expand("^1.", 3, 0, number), "3.");
        assert_eq!(expand("(^2)", 3, 1, number), "(나)");
        assert_eq!(expand("^N", 3, 2, number), "3.나.2.");
        assert_eq!(expand("제^1장^", 3, 0, number), "제3장^");
        assert_eq!(expand("^9", 3, 0, number), "");
    }
}
