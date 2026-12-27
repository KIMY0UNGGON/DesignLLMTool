//! Line break opportunities between graphemes: a documented subset of UAX #14 with Korean
//! word-based (keep-all) breaking.
//!
//! - Never break before a space; break after spaces.
//! - No break before closing punctuation / CJK "no start" characters, none after opening
//!   punctuation.
//! - Break around ideographs, kana, fullwidth letters, emoji and inline atoms (U+FFFC).
//! - Hangul syllables/jamo and Latin letters/digits keep together (CSS `word-break: keep-all`);
//!   Korean lines break at spaces between word units (어절).
//! - Break after a hyphen that is followed by a letter.
//!
//! Forced breaks (LF, CR, LS, PS, VT, FF, NEL) are handled by the caller.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakClass { Space, Open, Close, Ideographic, Hangul, Hyphen, Other }

const NO_START: &str = ")]}>,.;:!?%\u{00BB}\u{2019}\u{201D}\u{2026}\u{2025}\u{3001}\u{3002}\u{FF0C}\u{FF0E}\u{30FB}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF01}\u{30FC}\u{3005}\u{301C}\u{FF5E}\u{FF09}\u{3015}\u{FF3D}\u{FF5D}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3019}\u{3017}\u{301F}\u{FF60}\u{3041}\u{3043}\u{3045}\u{3047}\u{3049}\u{3063}\u{3083}\u{3085}\u{3087}\u{308E}\u{30A1}\u{30A3}\u{30A5}\u{30A7}\u{30A9}\u{30C3}\u{30E3}\u{30E5}\u{30E7}\u{30EE}\u{30F5}\u{30F6}";
const NO_END: &str = "([{<\u{00AB}\u{2018}\u{201C}\u{FF08}\u{3014}\u{FF3B}\u{FF5B}\u{3008}\u{300A}\u{300C}\u{300E}\u{3010}\u{3018}\u{3016}\u{301D}\u{FF5F}";

pub fn classify(c: char) -> BreakClass {
    if NO_START.contains(c) { return BreakClass::Close; }
    if NO_END.contains(c) { return BreakClass::Open; }
    if c == '-' || c == '\u{2010}' { return BreakClass::Hyphen; }
    if is_space(c) { return BreakClass::Space; }
    let u = c as u32;
    if (0xAC00..=0xD7A3).contains(&u) || (0x1100..=0x11FF).contains(&u) || (0x3130..=0x318F).contains(&u) || (0xA960..=0xA97F).contains(&u) || (0xD7B0..=0xD7FF).contains(&u) {
        return BreakClass::Hangul;
    }
    let ideographic = (0x2E80..=0x2FFF).contains(&u) || (0x3000..=0x303F).contains(&u) || (0x3040..=0x30FF).contains(&u)
        || (0x31F0..=0x31FF).contains(&u) || (0x3400..=0x4DBF).contains(&u) || (0x4E00..=0x9FFF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u) || (0xFF01..=0xFF60).contains(&u) || (0x20000..=0x3FFFF).contains(&u)
        || (0x1F300..=0x1FAFF).contains(&u) || (0x2600..=0x27BF).contains(&u) || u == 0xFFFC;
    if ideographic { BreakClass::Ideographic } else { BreakClass::Other }
}

/// Breaking white space (not NBSP, narrow NBSP or figure space).
pub fn is_space(c: char) -> bool {
    c == ' ' || c == '\u{3000}' || (c.is_whitespace() && !matches!(c, '\u{00A0}' | '\u{202F}' | '\u{2007}' | '\t' | '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'))
}

/// Break opportunity between grapheme `prev` and grapheme `next`.
pub fn break_between(prev: &str, next: &str) -> bool {
    let (Some(a), Some(b)) = (prev.chars().next(), next.chars().next()) else { return false };
    let (ca, cb) = (classify(a), classify(b));
    if cb == BreakClass::Space || cb == BreakClass::Close || ca == BreakClass::Open { return false; }
    if ca == BreakClass::Space { return true; }
    if ca == BreakClass::Hyphen { return b.is_alphabetic(); }
    ca == BreakClass::Ideographic || cb == BreakClass::Ideographic
}

/// Break opportunity of a Hangul paragraph (docs/office/hangul-page-stories-model.md). By letters (글자) a Hangul syllable or letter
/// breaks from the characters beside it as an ideograph does. With `keep_words` (어절) only a space breaks: a word longer than its line
/// is cut anywhere.
pub fn hangul_break_between(prev: &str, next: &str, keep_words: bool) -> bool {
    if keep_words {
        let object = |s: &str| s.starts_with('\u{FFFC}');
        let spaced = prev.chars().next().is_some_and(|c| classify(c) == BreakClass::Space);
        return (spaced || object(prev) || object(next)) && break_between(prev, next);
    }
    let syllable = |s: &str| s.chars().next().is_some_and(|c| matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}' | '\u{AC00}'..='\u{D7FF}'));
    let as_ideograph = |s| if syllable(s) { "\u{4E00}" } else { s };
    break_between(as_ideograph(prev), as_ideograph(next))
}

/// The East Asian language of a character in a Word document (its run's `w:lang w:eastAsia`), which picks the kinsoku lists and
/// whether Han and kana break between characters (docs/office/word-kinsoku-model.md §4). Korean when the document sets none, as
/// Word with a Korean user interface reads it (§4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EastAsianLang {
    #[default]
    Korean,
    Japanese,
    Chinese,
    /// `zh-TW`, `zh-HK`, `zh-MO`: Han breaks as in Chinese, with the Traditional Chinese lists.
    TraditionalChinese,
}

impl EastAsianLang {
    /// The language of a BCP 47 tag (`w:lang w:eastAsia`, `w:noLineBreaksBefore w:lang`): `ja`, `zh-TW`, `zh-HK`, `zh-MO` and
    /// `zh-Hant`, other `zh`, else Korean.
    pub fn from_tag(tag: &str) -> Self {
        let tag = tag.to_ascii_lowercase();
        if tag.starts_with("ja") {
            EastAsianLang::Japanese
        } else if tag.starts_with("zh") {
            let traditional = ["-tw", "-hk", "-mo", "-hant"].iter().any(|region| tag[2..].starts_with(region));
            if traditional { EastAsianLang::TraditionalChinese } else { EastAsianLang::Chinese }
        } else {
            EastAsianLang::Korean
        }
    }
}

/// Word's line breaking of a paragraph (docs/office/word-kinsoku-model.md): whether East Asian text breaks between any two
/// characters (`w:wordWrap w:val="0"`), whether the kinsoku lists hold (`w:kinsoku`), and the document's own lists, when its
/// settings give any (`lists`; none: Word's standard lists).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordBreaks {
    pub chars: bool,
    pub kinsoku: bool,
    pub lists: Option<std::sync::Arc<KinsokuLists>>,
    /// `w:overflowPunct w:val="0"`: a closing mark at the end of a line does not hang past it before compatibility mode 15
    /// (docs/office/word-linebreak-model.md §2).
    pub no_overflow_punct: bool,
}

/// The kinsoku lists of a Word document's settings (word-kinsoku-model.md §4.6): a custom list of a language
/// (`w:noLineBreaksBefore`, `w:noLineBreaksAfter` with its `w:lang`) replaces that language's standard list, and
/// `w:strictFirstAndLastChars` takes the strict Japanese no-line-start list. By [`EastAsianLang`]: Korean, Japanese, Simplified and
/// Traditional Chinese.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KinsokuLists {
    pub no_start: [Option<String>; 4],
    pub no_end: [Option<String>; 4],
    pub strict_japanese: bool,
}

impl KinsokuLists {
    /// The no-line-start and no-line-end lists of `lang`.
    fn lists(&self, lang: EastAsianLang) -> (&str, &str) {
        let (start, end) = kinsoku_lists(lang);
        let start = if self.strict_japanese && lang == EastAsianLang::Japanese { JA_STRICT_NO_START } else { start };
        let k = lang as usize;
        (self.no_start[k].as_deref().unwrap_or(start), self.no_end[k].as_deref().unwrap_or(end))
    }
}

/// Word's Korean kinsoku lists, measured on 69 candidates (word-kinsoku-model.md §4.3): no line start, no line end.
const KO_NO_START: &str = "!%),.:;?]}\u{00A2}\u{00B0}\u{2019}\u{201D}\u{2032}\u{2033}\u{2103}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3015}\u{FF01}\u{FF05}\u{FF09}\u{FF0C}\u{FF0E}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF3D}\u{FF5D}";
const KO_NO_END: &str = "$([\\{\u{00A3}\u{00A5}\u{2018}\u{201C}\u{3008}\u{300A}\u{300C}\u{300E}\u{3010}\u{3014}\u{FF04}\u{FF08}\u{FF3B}\u{FF5B}\u{FFE1}\u{FFE5}\u{FFE6}";
/// The default lists of Word's Asian typography options for Japanese (standard level) and Simplified Chinese, checked on 10
/// characters each (word-kinsoku-model.md §4.3, U2).
const JA_NO_START: &str = "!%),.:;?]}\u{00A2}\u{00B0}\u{2019}\u{201D}\u{2030}\u{2032}\u{2033}\u{2103}\u{3001}\u{3002}\u{3005}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3015}\u{309B}\u{309C}\u{309D}\u{309E}\u{30FB}\u{30FD}\u{30FE}\u{FF01}\u{FF05}\u{FF09}\u{FF0C}\u{FF0E}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF3D}\u{FF5D}\u{FF61}\u{FF63}\u{FF64}\u{FF65}\u{FF9E}\u{FF9F}\u{FFE0}";
/// The strict level (`w:strictFirstAndLastChars`): the standard list, the small kana but ゕ and ゖ, and ー, half-width ones included
/// (word-kinsoku-model.md §4.7).
const JA_STRICT_NO_START: &str = "!%),.:;?]}\u{00A2}\u{00B0}\u{2019}\u{201D}\u{2030}\u{2032}\u{2033}\u{2103}\u{3001}\u{3002}\u{3005}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3015}\u{3041}\u{3043}\u{3045}\u{3047}\u{3049}\u{3063}\u{3083}\u{3085}\u{3087}\u{308E}\u{309B}\u{309C}\u{309D}\u{309E}\u{30A1}\u{30A3}\u{30A5}\u{30A7}\u{30A9}\u{30C3}\u{30E3}\u{30E5}\u{30E7}\u{30EE}\u{30F5}\u{30F6}\u{30FB}\u{30FC}\u{30FD}\u{30FE}\u{FF01}\u{FF05}\u{FF09}\u{FF0C}\u{FF0E}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF3D}\u{FF5D}\u{FF61}\u{FF63}\u{FF64}\u{FF65}\u{FF67}\u{FF68}\u{FF69}\u{FF6A}\u{FF6B}\u{FF6C}\u{FF6D}\u{FF6E}\u{FF6F}\u{FF70}\u{FF9E}\u{FF9F}\u{FFE0}";
const JA_NO_END: &str = "$([\\{\u{00A3}\u{00A5}\u{2018}\u{201C}\u{3008}\u{300A}\u{300C}\u{300E}\u{3010}\u{3014}\u{FF04}\u{FF08}\u{FF3B}\u{FF5B}\u{FF62}\u{FFE1}\u{FFE5}";
const ZH_NO_START: &str = "!%),.:;?]}\u{00A2}\u{00B0}\u{00B7}\u{02C7}\u{02C9}\u{2015}\u{2016}\u{2019}\u{201D}\u{2026}\u{2030}\u{2032}\u{2033}\u{203A}\u{2103}\u{2236}\u{3001}\u{3002}\u{3003}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3015}\u{3017}\u{301E}\u{FE36}\u{FE3A}\u{FE3E}\u{FE40}\u{FE44}\u{FE5A}\u{FE5C}\u{FE5E}\u{FF01}\u{FF02}\u{FF05}\u{FF07}\u{FF09}\u{FF0C}\u{FF0E}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF3D}\u{FF40}\u{FF5C}\u{FF5D}\u{FF5E}\u{FFE0}";
/// Traditional Chinese (`zh-TW`, word-kinsoku-model.md §4.7): a list of its own, with the small and vertical forms and no currency signs.
const TW_NO_START: &str = "!),.:;?]}\u{00A2}\u{00B7}\u{2019}\u{201D}\u{2022}\u{2025}\u{2026}\u{2027}\u{2032}\u{3001}\u{3002}\u{3009}\u{300B}\u{300D}\u{300F}\u{3011}\u{3015}\u{301E}\u{FE30}\u{FE31}\u{FE33}\u{FE34}\u{FE36}\u{FE38}\u{FE3A}\u{FE3C}\u{FE3E}\u{FE40}\u{FE42}\u{FE44}\u{FE50}\u{FE51}\u{FE52}\u{FE54}\u{FE55}\u{FE56}\u{FE57}\u{FE5A}\u{FE5C}\u{FE5E}\u{FF01}\u{FF09}\u{FF0C}\u{FF0E}\u{FF1A}\u{FF1B}\u{FF1F}\u{FF3D}\u{FF5C}\u{FF5D}\u{FF64}";
const TW_NO_END: &str = "([{\u{00A3}\u{00A5}\u{2018}\u{201C}\u{3008}\u{300A}\u{300C}\u{300E}\u{3010}\u{3014}\u{301D}\u{FE35}\u{FE37}\u{FE39}\u{FE3B}\u{FE3D}\u{FE3F}\u{FE41}\u{FE43}\u{FE59}\u{FE5B}\u{FE5D}\u{FF08}\u{FF5B}";
const ZH_NO_END: &str = "$([{\u{00A3}\u{00A5}\u{00B7}\u{2018}\u{201C}\u{3008}\u{300A}\u{300C}\u{300E}\u{3010}\u{3014}\u{3016}\u{301D}\u{FE59}\u{FE5B}\u{FE5D}\u{FF04}\u{FF08}\u{FF0E}\u{FF3B}\u{FF5B}\u{FFE1}\u{FFE5}";

fn hangul(u: u32) -> bool {
    (0xAC00..=0xD7A3).contains(&u) || (0x1100..=0x11FF).contains(&u) || (0x3130..=0x318F).contains(&u) || (0xA960..=0xA97F).contains(&u) || (0xD7B0..=0xD7FF).contains(&u)
}

/// Whether `c` is East Asian text for Word's line breaking: Hangul, Han, kana, CJK symbols and punctuation, full-width and
/// half-width forms (not emoji, nor the object replacement character of an inline object).
pub(crate) fn east_asian(c: char) -> bool {
    let u = c as u32;
    hangul(u) || (0x2E80..=0x2FFF).contains(&u) || (0x3000..=0x303F).contains(&u) || (0x3040..=0x30FF).contains(&u) || (0x31F0..=0x31FF).contains(&u)
        || (0x3400..=0x4DBF).contains(&u) || (0x4E00..=0x9FFF).contains(&u) || (0xF900..=0xFAFF).contains(&u) || (0xFE30..=0xFE6F).contains(&u)
        || (0xFF01..=0xFFEF).contains(&u) || (0x20000..=0x3FFFF).contains(&u)
}

/// A dash Word breaks a line after (word-linebreak-model.md §1): `-`, U+2010 hyphen, U+2013 en dash and U+2014 em dash.
fn word_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}')
}

/// The kinsoku lists of `lang`: no line start, no line end.
fn kinsoku_lists(lang: EastAsianLang) -> (&'static str, &'static str) {
    match lang {
        EastAsianLang::Korean => (KO_NO_START, KO_NO_END),
        EastAsianLang::Japanese => (JA_NO_START, JA_NO_END),
        EastAsianLang::Chinese => (ZH_NO_START, ZH_NO_END),
        EastAsianLang::TraditionalChinese => (TW_NO_START, TW_NO_END),
    }
}

/// Whether the last character of grapheme `text` (East Asian language `lang`) is on that language's no-line-start list, the
/// document's own (`breaks.lists`) or Word's standard one: a closing mark that a squeezed justified line of Word 16 hangs past its end
/// (docs/office/word-justify-model.md §3.9).
pub(crate) fn closing_mark(text: &str, breaks: Option<&WordBreaks>, lang: EastAsianLang) -> bool {
    let Some(c) = text.chars().last() else { return false };
    let no_start = breaks.and_then(|b| b.lists.as_deref()).map_or_else(|| kinsoku_lists(lang).0, |lists| lists.lists(lang).0);
    no_start.contains(c)
}

/// Break opportunity between grapheme `prev` (East Asian language `langs.0`) and grapheme `next` (`langs.1`) in a Word paragraph
/// that breaks as `breaks` says (docs/office/word-kinsoku-model.md §4): never before a space and always after one; otherwise, next
/// to East Asian text, between any two characters when `chars` (`w:wordWrap` off), else next to Han or kana of a Japanese or Chinese
/// language (Hangul, and Han and kana of Korean, keep together as words); kinsoku, when it holds, takes a break away before a
/// character on its language's no-line-start list and after one on its language's no-line-end list. Text that is not East Asian
/// on either side breaks as [`break_between`] says.
pub fn word_break_between(prev: &str, next: &str, breaks: &WordBreaks, langs: (EastAsianLang, EastAsianLang)) -> bool {
    let (Some(a), Some(b)) = (prev.chars().last(), next.chars().next()) else { return false };
    if is_space(b) {
        return false;
    }
    if is_space(a) {
        return true;
    }
    let (ea_a, ea_b) = (east_asian(a), east_asian(b));
    if !ea_a && !ea_b {
        // Word breaks after a hyphen, U+2010, an en dash or an em dash whatever stands around it, before a digit too (`8-12`), and
        // not after U+2011 (docs/office/word-linebreak-model.md §1, record 354).
        if word_dash(a) && classify(b) != BreakClass::Close {
            return true;
        }
        return break_between(prev, next);
    }
    let lists = |lang: EastAsianLang| breaks.lists.as_deref().map_or_else(|| kinsoku_lists(lang), |lists| lists.lists(lang));
    if breaks.kinsoku && (lists(langs.1).0.contains(b) || lists(langs.0).1.contains(a)) {
        return false;
    }
    if breaks.chars {
        return true;
    }
    let apart = |c: char, lang: EastAsianLang| lang != EastAsianLang::Korean && !hangul(c as u32);
    (ea_a && apart(a, langs.0)) || (ea_b && apart(b, langs.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn korean_keeps_words_cjk_breaks_and_punctuation_holds() {
        assert!(!break_between("한", "글"));
        assert!(break_between(" ", "한"));
        assert!(!break_between("a", " "));
        assert!(break_between("中", "文"));
        assert!(!break_between("文", "\u{3002}"));
        assert!(!break_between("(", "a"));
        assert!(break_between("-", "b"));
        assert!(!break_between("-", "5"));
        assert!(break_between("a", "\u{FFFC}"));
        assert!(!break_between("a", "b"));
    }

    /// Hancom Hangul 2020, `wrap/letters` and `wrap/words` of docs/office/hangul-page-stories-model.jsonl.
    #[test]
    fn hangul_breaks_by_letters_or_words() {
        for (prev, next) in [("한", "글"), ("가", "a"), ("3", "마"), ("字", "너"), ("-", "차")] {
            assert!(hangul_break_between(prev, next, false), "{prev} {next}");
            assert!(!hangul_break_between(prev, next, true), "{prev} {next}");
        }
        for (prev, next) in [("(", "바"), ("바", ")"), ("사", ","), ("“", "하"), ("a", "b"), ("가", " ")] {
            assert!(!hangul_break_between(prev, next, false), "{prev} {next}");
        }
        assert!(hangul_break_between(" ", "가", true) && hangul_break_between("가", "\u{FFFC}", true));
    }

    /// Word 16 (linebreak_punct_cases.py `hy_*`, record 354): a line breaks after `-`, U+2010, U+2013 and U+2014 whatever stands
    /// around them, a digit after too, and not after U+2011 or before a closing mark.
    #[test]
    fn word_breaks_after_a_dash_before_a_digit() {
        let words = WordBreaks { chars: false, kinsoku: true, lists: None, no_overflow_punct: false };
        let k = (EastAsianLang::Korean, EastAsianLang::Korean);
        for (a, b, word) in [
            ("-", "1", true),
            ("-", "a", true),
            ("\u{2010}", "1", true),
            ("\u{2013}", "1", true),
            ("\u{2014}", "1", true),
            ("\u{2011}", "1", false),
            ("-", ",", false),
            ("8", "-", false),
        ] {
            assert_eq!(word_break_between(a, b, &words, k), word, "{a:?} {b:?}");
        }
    }

    #[test]
    fn word_breaks_follow_the_language_word_wrap_and_kinsoku() {
        let words = WordBreaks { chars: false, kinsoku: true, lists: None, no_overflow_punct: false };
        let chars = WordBreaks { chars: true, ..words.clone() };
        let (k, j) = (EastAsianLang::Korean, EastAsianLang::Japanese);
        let ko = |a: &str, b: &str, breaks: &WordBreaks| word_break_between(a, b, breaks, (k, k));
        let ja = |a: &str, b: &str| word_break_between(a, b, &words, (j, j));
        // Korean keeps Hangul, Han and kana together and breaks at spaces.
        assert!(!ko("가", "나", &words));
        assert!(!ko("漢", "字", &words));
        assert!(!ko("あ", "い", &words));
        assert!(ko(" ", "가", &words));
        // w:wordWrap off: next to East Asian text, kinsoku permitting; Latin words keep together.
        assert!(ko("가", "나", &chars));
        assert!(!ko("자", ".", &chars));
        assert!(ko("자", "\u{3002}", &chars));
        assert!(!ko("(", "나", &chars));
        assert!(ko("\u{20A9}", "나", &chars));
        assert!(ko("마", "1", &chars));
        assert!(!ko("1", "2", &chars));
        assert!(ko("자", ".", &WordBreaks { kinsoku: false, ..chars.clone() }));
        // Japanese breaks Han and kana by its own lists, not Hangul.
        assert!(ja("あ", "い"));
        assert!(!ja("ち", "\u{3002}"));
        assert!(ja("ち", "\u{2026}"));
        assert!(!ja("가", "나"));
        // Each character keeps its own language: kana of a Japanese run in Korean text.
        assert!(word_break_between("あ", "い", &words, (j, k)));
        assert!(!word_break_between("あ", "い", &words, (k, k)));
        // A custom list replaces its language's standard list; Japanese strict adds the small kana and ー.
        let custom = KinsokuLists { no_start: [Some(")\u{3002}나".into()), None, None, None], ..KinsokuLists::default() };
        let custom = WordBreaks { lists: Some(std::sync::Arc::new(custom)), ..chars.clone() };
        assert!(ko("자", "\u{300D}", &custom));
        assert!(!ko("자", "\u{3002}", &custom));
        assert!(!ko("자", "나", &custom));
        assert!(!ko("자", ")", &custom));
        let strict = WordBreaks { lists: Some(std::sync::Arc::new(KinsokuLists { strict_japanese: true, ..KinsokuLists::default() })), ..words.clone() };
        assert!(ja("ち", "\u{3041}"));
        assert!(!word_break_between("ち", "\u{3041}", &strict, (j, j)));
        assert!(!word_break_between("ち", "\u{30FC}", &strict, (j, j)));
        assert!(word_break_between("ち", "\u{3095}", &strict, (j, j)));
        // Traditional Chinese: its own lists.
        let (z, t) = (EastAsianLang::Chinese, EastAsianLang::TraditionalChinese);
        assert!(!word_break_between("漢", "%", &words, (z, z)));
        assert!(word_break_between("漢", "%", &words, (t, t)));
        assert!(!word_break_between("漢", "\u{FE50}", &words, (t, t)));
        assert!(!word_break_between("$", "漢", &words, (z, z)));
        assert!(word_break_between("$", "漢", &words, (t, t)));
    }
}
