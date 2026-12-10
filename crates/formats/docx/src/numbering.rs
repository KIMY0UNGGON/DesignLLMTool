//! DOCX numbering (`word/numbering.xml`): the list definitions that a paragraph's `w:numPr` refers to, and the markers
//! that Word draws for them. A level counts from its start value, restarts after a higher level (or as `w:lvlRestart`
//! says), and a `w:num` may override the start of a level.

use crate::tree::{self, elements, is_w, w_attr};
use crate::units;
use designllm_contracts::{DltError, DltResult, TextListKind};
use std::collections::BTreeMap;

/// Number format of a level (`w:numFmt`). Formats that are not listed count in decimal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fmt {
    Decimal,
    DecimalZero,
    LowerLetter,
    UpperLetter,
    LowerRoman,
    UpperRoman,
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
    let mut level = Level { fmt: Fmt::Decimal, text: String::new(), start: 1, restart: None, legal: false, font: None, left: None, right: None, indent: None };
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
        } else if is_w(child, "rPr") {
            level.font = elements(child).into_iter().find(|n| is_w(*n, "rFonts")).and_then(|f| w_attr(f, "ascii").map(str::to_string));
        } else if is_w(child, "pPr") {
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
}

/// The counters of the lists of a document, advanced paragraph by paragraph in document order.
#[derive(Default)]
pub(crate) struct Counters {
    values: BTreeMap<u32, [Option<u32>; 9]>,
}

impl Counters {
    /// The marker of the next paragraph of list `num_id` at level `ilvl`, or `None` when the list or the level is unknown.
    pub(crate) fn next(&mut self, numbering: &Numbering, num_id: u32, ilvl: u8) -> Option<(String, Level)> {
        let level = numbering.level(num_id, ilvl)?;
        let counters = self.values.entry(num_id).or_insert([None; 9]);
        let value = match counters[ilvl as usize] {
            Some(value) => value.saturating_add(1),
            None => level.start,
        };
        counters[ilvl as usize] = Some(value);
        for deeper in (ilvl as usize + 1)..9 {
            let restarts = match numbering.level(num_id, deeper as u8).and_then(|l| l.restart) {
                Some(0) => false,
                Some(after) => (ilvl as u32) < u32::from(after),
                None => true,
            };
            if restarts {
                counters[deeper] = None;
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
        Fmt::Bullet | Fmt::NoNumber => String::new(),
        Fmt::Decimal | Fmt::Other(_) => value.to_string(),
    }
}

fn letters(value: u32, base: u8) -> String {
    let index = value.saturating_sub(1);
    let letter = char::from(base + (index % 26) as u8);
    std::iter::repeat(letter).take((index / 26 + 1) as usize).collect()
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
pub(crate) fn created_abstract_xml(abstract_id: u32, kind: &TextListKind, marker: Option<&str>) -> DltResult<String> {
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
        created.iter().map(|(_, c)| created_abstract_xml(c.abstract_id, &c.kind, c.marker.as_deref())).collect::<DltResult<_>>()?;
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

    #[test]
    fn a_zero_lvl_restart_never_restarts_the_level() {
        let numbering = Numbering::parse(Some(NUMBERING.as_bytes())).unwrap();
        let got = markers(&numbering, &[(4, 2), (4, 0), (4, 2)]);
        assert_eq!(got, vec!["i.", "5.", "ii."]);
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
        assert_eq!(format_number(3, &Fmt::Other("ganada".into())), "3");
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
        let abstracts = vec![created_abstract_xml(9, &TextListKind::Numbered, None).unwrap()];
        assert!(created_abstract_xml(9, &TextListKind::Bullet, Some("\u{1}")).is_err(), "a marker XML cannot hold is refused");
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
}
