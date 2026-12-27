//! DOCX numbering (`word/numbering.xml`): the list definitions that a paragraph's `w:numPr` refers to, and the markers
//! that Word draws for them. A level counts from its start value, restarts after a higher level (or as `w:lvlRestart`
//! says), and a `w:num` may override the start of a level.

use crate::tree::{self, elements, is_w, w_attr};
use crate::units;
use designllm_contracts::{DltError, DltResult, TextListKind};
use designllm_flow::{ListLayout, MarkerAlign, MarkerSuffix};
use std::collections::{BTreeMap, BTreeSet};

/// Number format of a level (`w:numFmt`). Formats that are not listed count in decimal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fmt {
    Decimal,
    DecimalZero,
    LowerLetter,
    UpperLetter,
    LowerRoman,
    UpperRoman,
    /// `ganada`: 가 나 다 … 하, then the cycle starts again.
    Ganada,
    /// `chosung`: ㄱ ㄴ ㄷ … ㅎ, then the cycle starts again.
    Chosung,
    /// `decimalEnclosedCircle`: ① to ⑮; from 16 Word writes decimal digits.
    DecimalEnclosedCircle,
    /// `koreanDigital`: each decimal digit as a Korean digit (13 is 일삼).
    KoreanDigital,
    /// `koreanCounting`: Korean counting with 십, 백, 천 (13 is 십삼).
    KoreanCounting,
    Bullet,
    NoNumber,
    Other(String),
}

impl Fmt {
    fn parse(value: &str) -> Fmt {
        match value {
            "decimal" => Fmt::Decimal,
            "decimalZero" => Fmt::DecimalZero,
            "lowerLetter" => Fmt::LowerLetter,
            "upperLetter" => Fmt::UpperLetter,
            "lowerRoman" => Fmt::LowerRoman,
            "upperRoman" => Fmt::UpperRoman,
            "ganada" => Fmt::Ganada,
            "chosung" => Fmt::Chosung,
            "decimalEnclosedCircle" => Fmt::DecimalEnclosedCircle,
            "koreanDigital" => Fmt::KoreanDigital,
            "koreanCounting" => Fmt::KoreanCounting,
            "bullet" => Fmt::Bullet,
            "none" => Fmt::NoNumber,
            other => Fmt::Other(other.to_string()),
        }
    }

    pub(crate) fn kind(&self) -> TextListKind {
        if *self == Fmt::Bullet { TextListKind::Bullet } else { TextListKind::Numbered }
    }
}

/// One level of a list definition. Indents are in EMU: `indent` is the first-line indent (negative = hanging), as in
/// the model's `ParagraphFormat::indent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Level {
    pub fmt: Fmt,
    pub text: String,
    pub start: u32,
    /// `w:lvlRestart`: `None` = restart after any higher level, `Some(0)` = never, `Some(n)` = after level n (1-based).
    pub restart: Option<u8>,
    /// `w:isLgl`: the numbers of this level are shown in decimal.
    pub legal: bool,
    pub font: Option<String>,
    pub left: Option<i64>,
    pub right: Option<i64>,
    pub indent: Option<i64>,
    /// `w:suff`: what follows the marker (a tab when missing).
    pub suffix: MarkerSuffix,
    /// `w:lvlJc`: how the marker sits on its number position (`left` when missing; `start` and `end` as `left` and `right`).
    pub align: MarkerAlign,
    /// The tab stops of the level's `w:pPr/w:tabs` ([`tab_stops`]).
    pub tabs: Vec<TabStop>,
    /// The run properties of the level's `w:rPr` that the marker takes ([`marker_style`]).
    pub run: LevelRun,
}

/// The properties of a level's `w:rPr` that its marker is drawn in ([`marker_style`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LevelRun {
    pub font: Option<String>,
    pub east_asia_font: Option<String>,
    pub size: Option<i64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub color: Option<String>,
}

/// The style of the marker of a list paragraph at `level`: `base` (the style of the paragraph's first run) with the level's `w:rPr`
/// over it: its font, size, bold, italic and colour (Word 16, docs/office/word-layout-model.md §4.11, SUFF: a TNR 24, Calibri or
/// Courier New number before TNR 12 text, a TNR 12 number before Calibri 11 or TNR 24 text). A bullet keeps the base font: its
/// character is mapped from the level's symbol font to Unicode ([`bullet_char`]).
/// The font of a bullet level's own `w:rFonts` (Symbol, Wingdings), which the marker style leaves for the text's: Word 16 sizes the
/// first line by it (record 357). `None` for a number.
pub(crate) fn marker_line_font(level: &Level) -> Option<String> {
    if level.fmt == Fmt::Bullet { level.run.font.clone() } else { None }
}

pub(crate) fn marker_style(level: &Level, base: designllm_contracts::Style) -> designllm_contracts::Style {
    let run = &level.run;
    let mut style = base;
    if level.fmt != Fmt::Bullet {
        if let Some(font) = &run.font {
            style.font_family.clone_from(font);
        }
        if let Some(font) = &run.east_asia_font {
            style.east_asia_family = Some(font.clone());
        }
    }
    if let Some(size) = run.size {
        style.font_size = size;
    }
    if let Some(bold) = run.bold {
        style.bold = bold;
    }
    if let Some(italic) = run.italic {
        style.italic = italic;
    }
    if let Some(color) = &run.color {
        style.color.clone_from(color);
    }
    style
}

/// A tab stop of a `w:tabs` element: its position in EMU from the left of the text area (`w:pos`) and whether it clears a stop
/// set below it (`w:val="clear"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TabStop {
    pub pos: i64,
    pub clear: bool,
}

/// The tab stops of the `w:tabs` child of `ppr` (a `w:pPr`). A bar tab (`w:val="bar"`) is a line, not a stop, and is left out.
pub(crate) fn tab_stops(ppr: Option<roxmltree::Node<'_, '_>>) -> Vec<TabStop> {
    let Some(tabs) = ppr.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "tabs"))) else { return Vec::new() };
    elements(tabs)
        .into_iter()
        .filter(|tab| is_w(*tab, "tab") && w_attr(*tab, "val") != Some("bar"))
        .filter_map(|tab| Some(TabStop { pos: attr_int(tab, "pos").and_then(|v| units::twips_to_emu(v).ok())?, clear: w_attr(tab, "val") == Some("clear") }))
        .collect()
}

/// The layout of the marker of a list paragraph at `level` whose own `w:pPr` is `ppr` (`flow::LayoutOptions::list_layouts`): the
/// level's suffix and alignment, and the custom tab stops of the level with the paragraph's own over them (a paragraph's `clear`
/// removes the level's stop at its position). The paragraph style's tab stops are not read.
pub(crate) fn list_layout(level: &Level, ppr: Option<roxmltree::Node<'_, '_>>) -> ListLayout {
    let own = tab_stops(ppr);
    let cleared = |pos: i64| own.iter().any(|t| t.clear && t.pos == pos);
    let mut tabs: Vec<i64> = level.tabs.iter().filter(|t| !t.clear && !cleared(t.pos)).map(|t| t.pos).chain(own.iter().filter(|t| !t.clear).map(|t| t.pos)).collect();
    tabs.sort_unstable();
    tabs.dedup();
    ListLayout { suffix: level.suffix, align: level.align, tabs }
}

#[derive(Clone, Debug, Default)]
struct AbstractNum {
    levels: BTreeMap<u8, Level>,
}

#[derive(Clone, Debug, Default)]
struct NumDef {
    abstract_id: u32,
    starts: BTreeMap<u8, u32>,
    levels: BTreeMap<u8, Level>,
}

/// The list definitions of a document.
#[derive(Clone, Debug, Default)]
pub(crate) struct Numbering {
    abstracts: BTreeMap<u32, AbstractNum>,
    nums: BTreeMap<u32, NumDef>,
}

fn attr_int(node: roxmltree::Node<'_, '_>, name: &str) -> Option<i64> {
    w_attr(node, name).and_then(units::parse_int)
}

fn on_off(node: roxmltree::Node<'_, '_>) -> bool {
    !matches!(w_attr(node, "val"), Some("0") | Some("false") | Some("off"))
}

fn parse_level(lvl: roxmltree::Node<'_, '_>) -> Option<(u8, Level)> {
    let ilvl = u8::try_from(attr_int(lvl, "ilvl")?).ok().filter(|v| *v < 9)?;
    let mut level = Level {
        fmt: Fmt::Decimal,
        text: String::new(),
        start: 1,
        restart: None,
        legal: false,
        font: None,
        left: None,
        right: None,
        indent: None,
        suffix: MarkerSuffix::Tab,
        align: MarkerAlign::Left,
        tabs: Vec::new(),
        run: LevelRun::default(),
    };
    for child in elements(lvl) {
        if is_w(child, "start") {
            level.start = attr_int(child, "val").and_then(|v| u32::try_from(v).ok()).unwrap_or(1);
        } else if is_w(child, "numFmt") {
            level.fmt = Fmt::parse(w_attr(child, "val").unwrap_or("decimal"));
        } else if is_w(child, "lvlRestart") {
            level.restart = attr_int(child, "val").and_then(|v| u8::try_from(v).ok());
        } else if is_w(child, "isLgl") {
            level.legal = on_off(child);
        } else if is_w(child, "lvlText") {
            level.text = w_attr(child, "val").unwrap_or("").to_string();
        } else if is_w(child, "suff") {
            level.suffix = match w_attr(child, "val") {
                Some("space") => MarkerSuffix::Space,
                Some("nothing") => MarkerSuffix::Nothing,
                _ => MarkerSuffix::Tab,
            };
        } else if is_w(child, "lvlJc") {
            level.align = match w_attr(child, "val") {
                Some("center") => MarkerAlign::Center,
                Some("right" | "end") => MarkerAlign::Right,
                _ => MarkerAlign::Left,
            };
        } else if is_w(child, "rPr") {
            level.font = elements(child).into_iter().find(|n| is_w(*n, "rFonts")).and_then(|f| w_attr(f, "ascii").map(str::to_string));
            let props = crate::props::RunProps::parse(Some(child), &crate::theme::Theme::default());
            level.run = LevelRun { font: props.font_family, east_asia_font: props.east_asia_font, size: props.font_size, bold: props.bold, italic: props.italic, color: props.color };
        } else if is_w(child, "pPr") {
            level.tabs = tab_stops(Some(child));
            for ind in elements(child).into_iter().filter(|n| is_w(*n, "ind")) {
                level.left = attr_int(ind, "left").or_else(|| attr_int(ind, "start")).and_then(|v| units::twips_to_emu(v).ok());
                level.right = attr_int(ind, "right").or_else(|| attr_int(ind, "end")).and_then(|v| units::twips_to_emu(v).ok());
                level.indent = match (attr_int(ind, "hanging"), attr_int(ind, "firstLine")) {
                    (Some(h), _) => units::twips_to_emu(-h).ok(),
                    (None, Some(f)) => units::twips_to_emu(f).ok(),
                    (None, None) => None,
                };
            }
        }
    }
    Some((ilvl, level))
}

impl Numbering {
    /// The definitions of a `word/numbering.xml` part. A missing part has no lists.
    pub(crate) fn parse(bytes: Option<&[u8]>) -> DltResult<Numbering> {
        let Some(bytes) = bytes else { return Ok(Numbering::default()) };
        let tree = tree::Tree::parse(bytes)?;
        let mut out = Numbering::default();
        for node in elements(tree.root()) {
            if is_w(node, "abstractNum") {
                let Some(id) = attr_int(node, "abstractNumId") else { continue };
                let mut abstract_num = AbstractNum::default();
                for lvl in elements(node).into_iter().filter(|n| is_w(*n, "lvl")) {
                    if let Some((ilvl, level)) = parse_level(lvl) {
                        abstract_num.levels.insert(ilvl, level);
                    }
                }
                out.abstracts.insert(id as u32, abstract_num);
            } else if is_w(node, "num") {
                let Some(id) = attr_int(node, "numId") else { continue };
                let mut def = NumDef::default();
                for child in elements(node) {
                    if is_w(child, "abstractNumId") {
                        def.abstract_id = attr_int(child, "val").unwrap_or(0) as u32;
                    } else if is_w(child, "lvlOverride") {
                        let Some(ilvl) = attr_int(child, "ilvl").and_then(|v| u8::try_from(v).ok()).filter(|v| *v < 9) else { continue };
                        for over in elements(child) {
                            if is_w(over, "startOverride") {
                                if let Some(start) = attr_int(over, "val").and_then(|v| u32::try_from(v).ok()) {
                                    def.starts.insert(ilvl, start);
                                }
                            } else if is_w(over, "lvl") {
                                if let Some((_, level)) = parse_level(over) {
                                    def.levels.insert(ilvl, level);
                                }
                            }
                        }
                    }
                }
                out.nums.insert(id as u32, def);
            }
        }
        Ok(out)
    }

    /// The definition of level `ilvl` of list `num_id`: the level of its abstract list, or the override of the `w:num`.
    pub(crate) fn level(&self, num_id: u32, ilvl: u8) -> Option<Level> {
        let def = self.nums.get(&num_id)?;
        let mut level = match def.levels.get(&ilvl) {
            Some(level) => level.clone(),
            None => self.abstracts.get(&def.abstract_id)?.levels.get(&ilvl)?.clone(),
        };
        if let Some(start) = def.starts.get(&ilvl) {
            level.start = *start;
        }
        Some(level)
    }

    /// Whether `num_id` names a list of this document.
    pub(crate) fn has_list(&self, num_id: u32) -> bool {
        self.nums.contains_key(&num_id)
    }

    /// The abstract list that `num_id` refers to.
    fn abstract_of(&self, num_id: u32) -> Option<u32> {
        self.nums.get(&num_id).map(|def| def.abstract_id)
    }

    /// The levels whose start `num_id` overrides with `w:startOverride`, from the lowest.
    fn overridden_levels(&self, num_id: u32) -> Vec<u8> {
        self.nums.get(&num_id).map(|def| def.starts.keys().copied().collect()).unwrap_or_default()
    }
}

/// The counters of the lists of a document, advanced paragraph by paragraph in document order.
///
/// Word counts the `w:num` lists that share one `w:abstractNum` as one sequence (measured, bug 139), so the counters
/// belong to the abstract list. The first paragraph of a `w:num` with a `w:startOverride` starts the overridden level
/// again at the override. A later paragraph of that `w:num` does not (measured: the second paragraph of `numId` 2 leaves
/// level 0 alone, so the `numId` 3 paragraph after it shows 2.).
#[derive(Default)]
pub(crate) struct Counters {
    values: BTreeMap<u32, [Option<u32>; 9]>,
    /// The `w:num` lists that have shown a paragraph.
    used: BTreeSet<u32>,
}

impl Counters {
    /// The marker of the next paragraph of list `num_id` at level `ilvl`, or `None` when the list or the level is unknown.
    pub(crate) fn next(&mut self, numbering: &Numbering, num_id: u32, ilvl: u8) -> Option<(String, Level)> {
        let level = numbering.level(num_id, ilvl)?;
        let abstract_id = numbering.abstract_of(num_id)?;
        let counters = self.values.entry(abstract_id).or_insert([None; 9]);
        if self.used.insert(num_id) {
            for overridden in numbering.overridden_levels(num_id) {
                counters[usize::from(overridden)] = None;
            }
        }
        // Word starts an unset ancestor at its start value when a deeper item is numbered (measured, bug 141: a level-1
        // first item, then a level-0 item shows 2.). A level with a `w:startOverride` stays unset: its next item shows the
        // override (measured: 5., then 6.).
        let overridden = numbering.overridden_levels(num_id);
        for (ancestor, slot) in counters.iter_mut().enumerate().take(ilvl as usize) {
            if slot.is_none() && !overridden.contains(&(ancestor as u8)) {
                *slot = numbering.level(num_id, ancestor as u8).map(|l| l.start);
            }
        }
        let value = match counters[ilvl as usize] {
            Some(value) => value.saturating_add(1),
            None => level.start,
        };
        counters[ilvl as usize] = Some(value);
        for (deeper, counter) in counters.iter_mut().enumerate().skip(ilvl as usize + 1) {
            let restarts = match numbering.level(num_id, deeper as u8).and_then(|l| l.restart) {
                Some(0) => false,
                Some(after) => (ilvl as u32) < u32::from(after),
                None => true,
            };
            if restarts {
                *counter = None;
            }
        }
        let text = marker_text(numbering, num_id, &counters.clone(), &level);
        Some((text, level))
    }
}

fn marker_text(numbering: &Numbering, num_id: u32, counters: &[Option<u32>; 9], level: &Level) -> String {
    match level.fmt {
        Fmt::Bullet => level.text.chars().map(|c| bullet_char(c, level.font.as_deref())).collect(),
        Fmt::NoNumber => String::new(),
        _ => {
            let chars: Vec<char> = level.text.chars().collect();
            let mut out = String::new();
            let mut i = 0;
            while i < chars.len() {
                if out.len() >= MAX_MARKER_BYTES {
                    break;
                }
                let placeholder = chars[i] == '%' && chars.get(i + 1).is_some_and(|c| ('1'..='9').contains(c));
                if !placeholder {
                    out.push(chars[i]);
                    i += 1;
                    continue;
                }
                let index = chars[i + 1] as usize - '1' as usize;
                let referenced = numbering.level(num_id, index as u8);
                let value = counters[index].or_else(|| referenced.as_ref().map(|l| l.start)).unwrap_or(1);
                let fmt = match &referenced {
                    Some(l) if l.legal => Fmt::Decimal,
                    Some(l) => l.fmt.clone(),
                    None => Fmt::Decimal,
                };
                out.push_str(&format_number(value, &fmt));
                i += 2;
            }
            out
        }
    }
}

/// Largest number written as letters or roman numerals; a larger one (a file can start a level anywhere up to
/// `u32::MAX`) is written in decimal, so one marker stays a few kilobytes at most.
const MAX_FORMATTED_NUMBER: u32 = 100_000;

/// Longest marker text, in bytes. A level text that repeats its placeholders stops expanding here.
const MAX_MARKER_BYTES: usize = 1024;

/// `value` in the number format `fmt`. Letters repeat after z (27 is "aa"), roman numerals are the usual ones. Above
/// `MAX_FORMATTED_NUMBER` every format counts in decimal.
pub(crate) fn format_number(value: u32, fmt: &Fmt) -> String {
    if value > MAX_FORMATTED_NUMBER {
        return value.to_string();
    }
    match fmt {
        Fmt::DecimalZero => format!("{value:02}"),
        Fmt::LowerLetter => letters(value, b'a'),
        Fmt::UpperLetter => letters(value, b'A'),
        Fmt::LowerRoman => roman(value).to_lowercase(),
        Fmt::UpperRoman => roman(value),
        Fmt::Ganada => fourteen_cycle(value, &GANADA).unwrap_or_else(|| value.to_string()),
        Fmt::Chosung => fourteen_cycle(value, &CHOSUNG).unwrap_or_else(|| value.to_string()),
        Fmt::DecimalEnclosedCircle => enclosed_circle(value).unwrap_or_else(|| value.to_string()),
        Fmt::KoreanDigital => korean_digital(value).unwrap_or_else(|| value.to_string()),
        Fmt::KoreanCounting => korean_counting(value).unwrap_or_else(|| value.to_string()),
        Fmt::Bullet | Fmt::NoNumber => String::new(),
        Fmt::Decimal | Fmt::Other(_) => value.to_string(),
    }
}

/// The symbols of `ganada` and `chosung` in order. Value 1 is the first symbol, and the cycle restarts after the
/// fourteenth: 15 is 가, not 가가 (measured).
const GANADA: [char; 14] = ['가', '나', '다', '라', '마', '바', '사', '아', '자', '차', '카', '타', '파', '하'];
const CHOSUNG: [char; 14] = ['ㄱ', 'ㄴ', 'ㄷ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅅ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];

/// The symbol of `value` in a cycle of fourteen; `None` for 0, which stays decimal.
fn fourteen_cycle(value: u32, symbols: &[char; 14]) -> Option<String> {
    (value > 0).then(|| symbols[((value - 1) % 14) as usize].to_string())
}

/// `decimalEnclosedCircle`: ① (U+2460) to ⑮ (U+246E). Word writes 16 and above as decimal digits ("16.", measured for
/// 16 to 18), so `None` there.
fn enclosed_circle(value: u32) -> Option<String> {
    if !(1..=15).contains(&value) {
        return None;
    }
    char::from_u32(0x2460 + value - 1).map(String::from)
}

const KOREAN_DIGITS: [&str; 10] = ["영", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];

/// `koreanDigital`: every decimal digit becomes its Korean digit, so 13 is 일삼 and 10 is 일영. `None` for 0.
fn korean_digital(value: u32) -> Option<String> {
    (value > 0).then(|| value.to_string().bytes().map(|b| KOREAN_DIGITS[usize::from(b - b'0')]).collect())
}

/// `koreanCounting`: Korean counting with 십, 백 and 천, where a 1 before them is not written (13 is 십삼, 100 is 백,
/// 101 is 백일). Up to 9,999 only; a larger value or 0 stays decimal.
fn korean_counting(value: u32) -> Option<String> {
    if !(1..=9999).contains(&value) {
        return None;
    }
    let mut out = String::new();
    for (place, word) in [(1000, "천"), (100, "백"), (10, "십")] {
        let digit = (value / place) % 10;
        if digit == 0 {
            continue;
        }
        if digit > 1 {
            out.push_str(KOREAN_DIGITS[digit as usize]);
        }
        out.push_str(word);
    }
    let units = (value % 10) as usize;
    if units > 0 {
        out.push_str(KOREAN_DIGITS[units]);
    }
    Some(out)
}

fn letters(value: u32, base: u8) -> String {
    let index = value.saturating_sub(1);
    let letter = char::from(base + (index % 26) as u8);
    std::iter::repeat_n(letter, (index / 26 + 1) as usize).collect()
}

fn roman(mut value: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut out = String::new();
    for (unit, text) in TABLE {
        while value >= unit {
            out.push_str(text);
            value -= unit;
        }
    }
    out
}

/// The character that a bullet level shows. Symbol and Wingdings bullets are the private-use codes of their fonts, so
/// they become the Unicode characters that Word draws for them (a Wingdings `l` is a filled circle, and so on).
pub(crate) fn bullet_char(c: char, font: Option<&str>) -> char {
    let code = c as u32;
    if (0xF000..=0xF0FF).contains(&code) {
        return match code - 0xF000 {
            0xB7 => '•',
            0x6C => '●',
            0xA7 => '▪',
            0xFC => '✓',
            0xD8 => '➢',
            0x76 => '❖',
            _ => c,
        };
    }
    match (font, c) {
        (Some(f), 'l') if f.starts_with("Wingdings") => '●',
        (Some(f), '§') if f.starts_with("Wingdings") => '▪',
        (Some(f), 'ü') if f.starts_with("Wingdings") => '✓',
        (Some("Courier New"), 'o') => '◦',
        _ => c,
    }
}

/// Symbol's bullet, which Word writes for a bullet list (the engine default of a bullet marker).
pub(crate) const DEFAULT_BULLET: &str = "\u{F0B7}";

/// The marker a list level keeps in the model (`ParagraphList::marker`): `None` for the engine default, else the glyph
/// of a bullet, or the number pattern with `%1` for the number of the first level. `raw` is the level text of the file at
/// level `ilvl`, so the number of that level reads back as `%1`.
pub(crate) fn marker_of(kind: &TextListKind, ilvl: u8, raw: &str) -> Option<String> {
    match kind {
        TextListKind::Bullet => (raw != DEFAULT_BULLET).then(|| raw.to_string()),
        TextListKind::Numbered => {
            let pattern = raw.replace(&format!("%{}", u32::from(ilvl) + 1), "%1");
            (pattern != "%1.").then_some(pattern)
        }
    }
}

/// The level text (`w:lvlText`) of a marker at level `ilvl`.
pub(crate) fn level_text(kind: &TextListKind, marker: Option<&str>, ilvl: u32) -> String {
    match (kind, marker) {
        (TextListKind::Bullet, None) => DEFAULT_BULLET.to_string(),
        (TextListKind::Bullet, Some(glyph)) => glyph.to_string(),
        (TextListKind::Numbered, None) => format!("%{}.", ilvl + 1),
        (TextListKind::Numbered, Some(pattern)) => pattern.replace("%1", &format!("%{}", ilvl + 1)),
    }
}

/// The marker the model keeps for a requested marker of `kind` (`None` for the engine default). Refused: a bullet that
/// is not one character, and a number pattern without `%1` or with another placeholder.
pub(crate) fn checked_marker(kind: &TextListKind, marker: &str) -> DltResult<Option<String>> {
    match kind {
        TextListKind::Bullet => {
            if marker.chars().count() != 1 || marker.chars().any(char::is_control) {
                return Err(DltError::unsupported("a bullet marker is one character"));
            }
            Ok((marker != DEFAULT_BULLET).then(|| marker.to_string()))
        }
        TextListKind::Numbered => {
            if !marker.contains("%1") || marker.replace("%1", "").contains('%') || marker.chars().count() > 32 {
                return Err(DltError::unsupported(
                    "a number marker contains %1 and no other % placeholder, and is up to 32 characters",
                ));
            }
            Ok((marker != "%1.").then(|| marker.to_string()))
        }
    }
}

/// XML of a list definition that DesignLLMTool creates: nine levels, each indented by 0.5 inch and hung by 0.25 inch. A
/// bullet is Symbol's unless the marker gives the glyph; numbers take `decimal`, `lowerLetter` and `lowerRoman` in turn.
/// A marker with a character XML cannot hold is refused.
pub(crate) fn created_abstract_xml(abstract_id: u32, kind: &TextListKind, marker: Option<&str>, template: Option<u8>) -> DltResult<String> {
    if let Some(template) = template {
        let levels = crate::list_templates::GALLERY_LEVELS
            .get(usize::from(template).wrapping_sub(1))
            .ok_or_else(|| DltError::invalid(format!("list gallery entry {template} is not 1 to 4")))?;
        return Ok(format!("<w:abstractNum w:abstractNumId=\"{abstract_id}\"><w:multiLevelType w:val=\"multilevel\"/>{levels}</w:abstractNum>"));
    }
    let mut levels = String::new();
    for ilvl in 0..9u32 {
        let left = 720 * (ilvl + 1);
        let fmt = match kind {
            TextListKind::Bullet => "bullet",
            TextListKind::Numbered => match ilvl % 3 {
                1 => "lowerLetter",
                2 => "lowerRoman",
                _ => "decimal",
            },
        };
        let font = if *kind == TextListKind::Bullet && marker.is_none() {
            "<w:rPr><w:rFonts w:ascii=\"Symbol\" w:hAnsi=\"Symbol\" w:hint=\"default\"/></w:rPr>"
        } else {
            ""
        };
        let text = designllm_package::xml::escape_attr(&level_text(kind, marker, ilvl))?;
        levels.push_str(&format!(
            "<w:lvl w:ilvl=\"{ilvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr>{font}</w:lvl>"
        ));
    }
    Ok(format!("<w:abstractNum w:abstractNumId=\"{abstract_id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{levels}</w:abstractNum>"))
}

/// XML of the `w:num` that points at a list definition created by DesignLLMTool.
pub(crate) fn created_num_xml(num_id: u32, abstract_id: u32) -> String {
    format!("<w:num w:numId=\"{num_id}\"><w:abstractNumId w:val=\"{abstract_id}\"/></w:num>")
}

/// `bytes` of a `numbering.xml` part with the definitions added: abstract lists go before the first `w:num`, and the
/// `w:num` elements go at the end. A part without the `w:` prefix is refused.
pub(crate) fn with_definitions(bytes: &[u8], abstracts: &[String], nums: &[String]) -> DltResult<Vec<u8>> {
    let text = std::str::from_utf8(bytes).map_err(|_| DltError::invalid("numbering.xml is not UTF-8"))?;
    let end = text.rfind("</w:numbering>").ok_or_else(|| DltError::unsupported("numbering.xml has no w:numbering root with the w: prefix"))?;
    let first_num = ["<w:num ", "<w:num>"].iter().filter_map(|tag| text.find(tag)).min().unwrap_or(end);
    let mut out = String::with_capacity(text.len() + 512);
    out.push_str(&text[..first_num]);
    out.push_str(&abstracts.concat());
    out.push_str(&text[first_num..end]);
    out.push_str(&nums.concat());
    out.push_str(&text[end..]);
    Ok(out.into_bytes())
}

/// The lists of a document: the definitions of its `numbering.xml` (none when the file has no such part) and the
/// lists that DesignLLMTool created (`created`: the `w:num` id and its abstract list).
pub(crate) fn effective(original: Option<&[u8]>, created: &[(u32, crate::model::CreatedList)]) -> DltResult<Numbering> {
    if created.is_empty() {
        return Numbering::parse(original);
    }
    let abstracts: Vec<String> =
        created.iter().map(|(_, c)| created_abstract_xml(c.abstract_id, &c.kind, c.marker.as_deref(), c.template)).collect::<DltResult<_>>()?;
    let nums: Vec<String> = created.iter().map(|(num_id, c)| created_num_xml(*num_id, c.abstract_id)).collect();
    let base = original.map_or_else(|| EMPTY_NUMBERING.as_bytes().to_vec(), |bytes| bytes.to_vec());
    let bytes = with_definitions(&base, &abstracts, &nums)?;
    Numbering::parse(Some(&bytes))
}

/// A numbering part with no lists, for a file that has none.
pub(crate) const EMPTY_NUMBERING: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"></w:numbering>";

#[cfg(test)]
mod tests {
    use super::*;

    const NUMBERING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="multilevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="720" w:hanging="720"/></w:pPr></w:lvl>
<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/><w:pPr><w:ind w:left="1080" w:hanging="720"/></w:pPr></w:lvl>
<w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="lowerRoman"/><w:lvlText w:val="%3."/><w:lvlRestart w:val="0"/><w:pPr><w:ind w:left="1440" w:hanging="720"/></w:pPr></w:lvl>
</w:abstractNum>
<w:abstractNum w:abstractNumId="3"><w:multiLevelType w:val="singleLevel"/>
<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF06C;"/><w:rPr><w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings"/></w:rPr><w:pPr><w:ind w:left="800" w:hanging="400"/></w:pPr></w:lvl>
</w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="3"/></w:num>
<w:num w:numId="4"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
<w:num w:numId="5"><w:abstractNumId w:val="0"/></w:num>
</w:numbering>"#;

    fn markers(numbering: &Numbering, sequence: &[(u32, u8)]) -> Vec<String> {
        let mut counters = Counters::default();
        sequence.iter().map(|(num, ilvl)| counters.next(numbering, *num, *ilvl).map(|(text, _)| text).unwrap_or_default()).collect()
    }

    #[test]
    fn levels_count_and_restart_after_a_higher_level() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        let got = markers(&numbering, &[(4, 0), (4, 1), (4, 1), (4, 0), (4, 1)]);
        // The start override of num 4 is 5 at level 0; level 1 restarts after each level-0 item.
        assert_eq!(got, vec!["5.", "a)", "b)", "6.", "a)"]);
    }

    /// Word 16 (measured 2026-12-15, bug 141 수정 기록): the level-2 first item, then a level-0 item shows `5.`, not `6.`.
    /// The override level 0 stays unset until its own item; the level-2 items with `lvlRestart` 0 keep counting.
    #[test]
    fn a_zero_lvl_restart_never_restarts_the_level() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        let got = markers(&numbering, &[(4, 2), (4, 0), (4, 2)]);
        assert_eq!(got, vec!["i.", "5.", "ii."]);
    }

    /// Word 16 (measured 2026-12-15, bug 141 수정 기록): a level-1 first item, then level-0 items. The unset level 0 counts
    /// from its start, so the first level-0 item is `2.`, and the later items continue from it.
    #[test]
    fn a_first_item_at_level_one_counts_the_unset_parent_as_word_does() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        let got = markers(&numbering, &[(5, 1), (5, 0), (5, 0), (5, 1), (5, 0)]);
        assert_eq!(got, vec!["a)", "2.", "3.", "a)", "4."]);
    }

    #[test]
    fn a_bullet_level_shows_the_unicode_glyph_of_its_wingdings_code() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        let (text, level) = Counters::default().next(&numbering, 1, 0).unwrap();
        assert_eq!(text, "●");
        assert_eq!(level.fmt.kind(), TextListKind::Bullet);
        assert_eq!(level.indent, Some(-400 * 635), "the hanging indent of 400 twips");
        assert_eq!(level.left, Some(800 * 635));
    }

    #[test]
    fn an_unknown_list_or_level_has_no_marker() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        assert!(Counters::default().next(&numbering, 9, 0).is_none());
        assert!(Counters::default().next(&numbering, 1, 1).is_none());
        assert!(!numbering.has_list(9));
    }

    #[test]
    fn number_formats() {
        assert_eq!(format_number(1, &Fmt::LowerLetter), "a");
        assert_eq!(format_number(27, &Fmt::LowerLetter), "aa");
        assert_eq!(format_number(4, &Fmt::UpperRoman), "IV");
        assert_eq!(format_number(14, &Fmt::LowerRoman), "xiv");
        assert_eq!(format_number(7, &Fmt::DecimalZero), "07");
        assert_eq!(format_number(3, &Fmt::Other("unknownFormat".into())), "3");
        assert_eq!(format_number(100_001, &Fmt::UpperRoman), "100001", "a huge number falls back to decimal");
        assert_eq!(format_number(u32::MAX, &Fmt::LowerLetter), u32::MAX.to_string());
    }

    /// A level that starts at `u32::MAX` and repeats its placeholder does not build a huge marker, and counting past
    /// the start saturates instead of overflowing.
    #[test]
    fn a_huge_start_value_gives_a_short_marker() {
        let text = "%1".repeat(10_000);
        let xml = format!(
            r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="4294967295"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="{text}"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        let numbering = Numbering::parse(Some(xml.as_bytes())).unwrap();
        let got = markers(&numbering, &[(1, 0), (1, 0)]);
        for marker in &got {
            assert!(marker.len() <= MAX_MARKER_BYTES + 16, "marker of {} bytes", marker.len());
            assert!(marker.starts_with("4294967295"));
        }
    }

    #[test]
    fn bullet_glyphs() {
        assert_eq!(bullet_char('\u{F0B7}', Some("Symbol")), '•');
        assert_eq!(bullet_char('\u{F0A7}', Some("Wingdings")), '▪');
        assert_eq!(bullet_char('o', Some("Courier New")), '◦');
        assert_eq!(bullet_char('x', None), 'x');
    }

    #[test]
    fn created_definitions_are_inserted_before_the_num_elements() {
        let abstracts = vec![created_abstract_xml(9, &TextListKind::Numbered, None, None).unwrap()];
        assert!(created_abstract_xml(9, &TextListKind::Bullet, Some("\u{1}"), None).is_err(), "a marker XML cannot hold is refused");
        let nums = vec![created_num_xml(7, 9)];
        let out = String::from_utf8(with_definitions(NUMBERING.as_bytes(), &abstracts, &nums).unwrap()).unwrap();
        let abstract_at = out.find("<w:abstractNum w:abstractNumId=\"9\"").unwrap();
        let first_num_at = out.find("<w:num w:numId=\"1\"").unwrap();
        let added_num_at = out.find("<w:num w:numId=\"7\"").unwrap();
        assert!(abstract_at < first_num_at && first_num_at < added_num_at);
        let numbering = Numbering::parse(Some(out.as_bytes())).unwrap();
        assert!(numbering.has_list(7));
        assert_eq!(numbering.level(7, 1).unwrap().fmt, Fmt::LowerLetter);
    }

    /// A list with one level in `format` that starts at `start` and is written `%1.`.
    fn one_level(format: &str, start: u32) -> Numbering {
        let xml = format!(
            r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="{start}"/><w:numFmt w:val="{format}"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        Numbering::parse(Some(xml.as_bytes())).unwrap()
    }

    /// The labels Word shows for six items from start 1 and from start 13 (word_axes2, `ListString`). From start 13 the
    /// ganada cycle passes 하 and restarts at 가, and decimalEnclosedCircle changes to decimal at 16.
    #[test]
    fn korean_lists_show_the_labels_word_measured() {
        let cases: [(&str, u32, [&str; 6]); 10] = [
            ("ganada", 1, ["가.", "나.", "다.", "라.", "마.", "바."]),
            ("ganada", 13, ["파.", "하.", "가.", "나.", "다.", "라."]),
            ("chosung", 1, ["ㄱ.", "ㄴ.", "ㄷ.", "ㄹ.", "ㅁ.", "ㅂ."]),
            ("chosung", 13, ["ㅍ.", "ㅎ.", "ㄱ.", "ㄴ.", "ㄷ.", "ㄹ."]),
            ("decimalEnclosedCircle", 1, ["①.", "②.", "③.", "④.", "⑤.", "⑥."]),
            ("decimalEnclosedCircle", 13, ["⑬.", "⑭.", "⑮.", "16.", "17.", "18."]),
            ("koreanDigital", 1, ["일.", "이.", "삼.", "사.", "오.", "육."]),
            ("koreanDigital", 13, ["일삼.", "일사.", "일오.", "일육.", "일칠.", "일팔."]),
            ("koreanCounting", 1, ["일.", "이.", "삼.", "사.", "오.", "육."]),
            ("koreanCounting", 13, ["십삼.", "십사.", "십오.", "십육.", "십칠.", "십팔."]),
        ];
        for (format, start, want) in cases {
            let numbering = one_level(format, start);
            let sequence = [(1, 0); 6];
            assert_eq!(markers(&numbering, &sequence), want.map(str::to_string).to_vec(), "{format} from {start}");
        }
    }

    /// Values past the measured ones (not measured by Word) follow the rule of each format; see the bug record.
    #[test]
    fn korean_values_past_the_measured_range_follow_the_rule() {
        assert_eq!(format_number(0, &Fmt::Ganada), "0", "0 has no symbol");
        assert_eq!(format_number(28, &Fmt::Ganada), "하", "the second cycle ends with 하 too");
        assert_eq!(format_number(19, &Fmt::DecimalEnclosedCircle), "19");
        assert_eq!(format_number(10, &Fmt::KoreanDigital), "일영");
        assert_eq!(format_number(100, &Fmt::KoreanDigital), "일영영");
        assert_eq!(format_number(0, &Fmt::KoreanDigital), "0");
        assert_eq!(format_number(10, &Fmt::KoreanCounting), "십");
        assert_eq!(format_number(20, &Fmt::KoreanCounting), "이십");
        assert_eq!(format_number(21, &Fmt::KoreanCounting), "이십일");
        assert_eq!(format_number(100, &Fmt::KoreanCounting), "백");
        assert_eq!(format_number(101, &Fmt::KoreanCounting), "백일");
        assert_eq!(format_number(9999, &Fmt::KoreanCounting), "구천구백구십구");
        assert_eq!(format_number(10_000, &Fmt::KoreanCounting), "10000", "from 10,000 on, decimal");
    }

    /// The lists of the sequence word_axes2 measured in Word (bug 139): `numId` 1 and 3 have no override, `numId` 2 has a
    /// level-0 `startOverride` of `start`, and all three use one abstract list. Level texts are `%1.`, `%2)` and
    /// `%1.%2.%3`; `never` sets `w:lvlRestart` 0 on level 1.
    fn shared_abstract_lists(format: &str, start: u32, never: bool) -> Numbering {
        let restart = if never { r#"<w:lvlRestart w:val="0"/>"# } else { "" };
        let xml = format!(
            r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="{start}"/><w:numFmt w:val="{format}"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="{start}"/><w:numFmt w:val="{format}"/>{restart}<w:lvlText w:val="%2)"/></w:lvl><w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="%1.%2.%3"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="{start}"/></w:lvlOverride></w:num><w:num w:numId="3"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        Numbering::parse(Some(xml.as_bytes())).unwrap()
    }

    /// The list paragraphs of the measured sequence in document order: (name, `numId`, level). P008 and the second cell of
    /// the table have no list.
    const MEASURED: [(&str, u32, u8); 15] = [
        ("P001", 1, 0), ("P002", 1, 0), ("P003", 1, 1), ("P004", 1, 1), ("P005", 1, 2), ("P006", 1, 0), ("P007", 1, 1),
        ("P009", 1, 0), ("R01C1", 1, 0), ("P010", 1, 0), ("P011", 2, 0), ("P012", 2, 1), ("P013", 3, 0), ("P014", 1, 0),
        ("P015", 1, 2),
    ];

    /// Word's labels for the measured sequence (word_axes2 `list/label/*`, `ListFormat.ListString`). The three lists are one
    /// sequence: P013 continues at 2 after P011 and P012, and `never` keeps the level-1 count (P012 is 4).
    #[test]
    fn lists_that_share_an_abstract_list_count_as_one_sequence_as_word_does() {
        let cases: [(&str, u32, bool, [&str; 15]); 6] = [
            ("decimal", 1, false, ["1.", "2.", "1)", "2)", "2.2.1", "3.", "1)", "4.", "5.", "6.", "1.", "1)", "2.", "3.", "3.1.1"]),
            ("decimal", 13, false, ["13.", "14.", "13)", "14)", "14.14.1", "15.", "13)", "16.", "17.", "18.", "13.", "13)", "14.", "15.", "15.13.1"]),
            ("decimal", 1, true, ["1.", "2.", "1)", "2)", "2.2.1", "3.", "3)", "4.", "5.", "6.", "1.", "4)", "2.", "3.", "3.4.1"]),
            ("ganada", 1, false, ["가.", "나.", "가)", "나)", "나.나.가", "다.", "가)", "라.", "마.", "바.", "가.", "가)", "나.", "다.", "다.가.가"]),
            ("ganada", 13, false, ["파.", "하.", "파)", "하)", "하.하.가", "가.", "파)", "나.", "다.", "라.", "파.", "파)", "하.", "가.", "가.파.가"]),
            ("ganada", 1, true, ["가.", "나.", "가)", "나)", "나.나.가", "다.", "다)", "라.", "마.", "바.", "가.", "라)", "나.", "다.", "다.라.가"]),
        ];
        for (format, start, never, want) in cases {
            let numbering = shared_abstract_lists(format, start, never);
            let sequence: Vec<(u32, u8)> = MEASURED.iter().map(|&(_, num, ilvl)| (num, ilvl)).collect();
            assert_eq!(markers(&numbering, &sequence), want.map(str::to_string).to_vec(), "{format} from {start}, never: {never}");
        }
    }

    /// Lists on different abstract lists keep their own counts, even when their paragraphs alternate.
    #[test]
    fn lists_on_different_abstract_lists_count_apart() {
        let xml = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
        let numbering = Numbering::parse(Some(xml.as_bytes())).unwrap();
        assert_eq!(markers(&numbering, &[(1, 0), (2, 0), (1, 0), (2, 0)]), vec!["1.", "a.", "2.", "b."]);
    }

    /// The levels of `lvls` (one `w:lvl` each, ilvl 0.., numId k + 1 on abstract list k).
    fn levels(lvls: &[&str]) -> Vec<Level> {
        let abstracts: String = lvls.iter().enumerate().map(|(k, lvl)| format!(r#"<w:abstractNum w:abstractNumId="{k}">{lvl}</w:abstractNum>"#)).collect();
        let nums: String = (0..lvls.len()).map(|k| format!(r#"<w:num w:numId="{}"><w:abstractNumId w:val="{k}"/></w:num>"#, k + 1)).collect();
        let xml = format!(r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{abstracts}{nums}</w:numbering>"#);
        let numbering = Numbering::parse(Some(xml.as_bytes())).unwrap();
        (0..lvls.len()).map(|k| numbering.level(k as u32 + 1, 0).unwrap()).collect()
    }

    /// `w:suff` (tab, space, nothing; a tab when missing or unknown) and `w:lvlJc` (left, center, right; `start` and `end` as left and
    /// right), as Word 16 lays them out (docs/office/word-layout-model.md §4.11, `suffSpace`, `suffNothing`, `jcRight`, `jcCenter`).
    #[test]
    fn a_level_reads_its_suffix_and_marker_alignment() {
        let lvl = |extra: &str| format!(r#"<w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/>{extra}<w:lvlText w:val="%1."/></w:lvl>"#);
        let got = levels(&[
            &lvl(""),
            &lvl(r#"<w:suff w:val="space"/>"#),
            &lvl(r#"<w:suff w:val="nothing"/><w:lvlJc w:val="right"/>"#),
            &lvl(r#"<w:suff w:val="tab"/><w:lvlJc w:val="center"/>"#),
            &lvl(r#"<w:suff w:val="other"/><w:lvlJc w:val="end"/>"#),
            &lvl(r#"<w:lvlJc w:val="start"/>"#),
        ]);
        let read: Vec<(MarkerSuffix, MarkerAlign)> = got.iter().map(|l| (l.suffix, l.align)).collect();
        assert_eq!(
            read,
            [
                (MarkerSuffix::Tab, MarkerAlign::Left),
                (MarkerSuffix::Space, MarkerAlign::Left),
                (MarkerSuffix::Nothing, MarkerAlign::Right),
                (MarkerSuffix::Tab, MarkerAlign::Center),
                (MarkerSuffix::Tab, MarkerAlign::Right),
                (MarkerSuffix::Tab, MarkerAlign::Left),
            ]
        );
    }

    /// The tab stops of a marker's layout: the level's `w:pPr/w:tabs` with the paragraph's own over them, sorted. A paragraph's
    /// `clear` removes the level's stop at its position; bar tabs are no stops. Negative positions stay (Word's `tab-810`, −40.5 pt).
    #[test]
    fn a_marker_takes_the_tab_stops_of_its_level_and_paragraph() {
        let level = &levels(&[r#"<w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:suff w:val="space"/><w:lvlText w:val="%1."/><w:lvlJc w:val="center"/><w:pPr><w:tabs><w:tab w:val="num" w:pos="720"/><w:tab w:val="left" w:pos="1440"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#])[0];
        assert_eq!(level.tabs, vec![TabStop { pos: 720 * 635, clear: false }, TabStop { pos: 1440 * 635, clear: false }]);
        let ppr_of = |xml: &str| -> ListLayout {
            let doc = format!(r#"<w:p xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:pPr>{xml}</w:pPr></w:p>"#);
            let tree = tree::Tree::parse(doc.as_bytes()).unwrap();
            let ppr = elements(tree.root()).into_iter().find(|n| is_w(*n, "pPr"));
            list_layout(level, ppr)
        };
        let own = ppr_of(r#"<w:tabs><w:tab w:val="clear" w:pos="1440"/><w:tab w:val="left" w:pos="-810"/><w:tab w:val="bar" w:pos="300"/></w:tabs>"#);
        assert_eq!(own, ListLayout { suffix: MarkerSuffix::Space, align: MarkerAlign::Center, tabs: vec![-810 * 635, 720 * 635] });
        assert_eq!(list_layout(level, None).tabs, vec![720 * 635, 1440 * 635], "no paragraph: the level's stops");
    }

    /// A marker takes its level's `w:rPr` over the first run's style; a bullet keeps the first run's font (its symbol character is
    /// mapped to Unicode).
    #[test]
    fn a_marker_takes_the_run_properties_of_its_level() {
        let rpr = r#"<w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:eastAsia="Malgun Gothic"/><w:b/><w:i w:val="0"/><w:color w:val="C00000"/><w:sz w:val="48"/></w:rPr>"#;
        let base = designllm_contracts::Style { font_family: "Times New Roman".into(), italic: true, ..designllm_contracts::Style::default() };
        let number = &levels(&[&format!(r#"<w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/>{rpr}</w:lvl>"#)])[0];
        let style = marker_style(number, base.clone());
        assert_eq!((style.font_family.as_str(), style.east_asia_family.as_deref()), ("Courier New", Some("Malgun Gothic")));
        assert_eq!((style.font_size, style.bold, style.italic, style.color.as_str()), (24 * 12_700, true, false, "#C00000"));
        let bullet = &levels(&[&format!(r#"<w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#61623;"/>{}</w:lvl>"#, rpr.replace("Courier New", "Symbol"))])[0];
        let style = marker_style(bullet, base.clone());
        assert_eq!((style.font_family.as_str(), style.font_size, style.bold), ("Times New Roman", 24 * 12_700, true));
        let plain = &levels(&[r#"<w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>"#])[0];
        assert_eq!(marker_style(plain, base.clone()), base, "no w:rPr: the first run's style");
    }
}
