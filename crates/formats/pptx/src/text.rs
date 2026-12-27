//! Rich text model for slide text bodies.
//!
//! A text body is a list of paragraphs. Each paragraph is a list of units. A unit is one character with
//! its style, a line break (`a:br`, logical U+000B), or a protected inline element (`a:fld` or any other
//! paragraph child, logical U+FFFC). Plain text joins paragraphs with `\n`. A protected unit cannot be
//! removed or restyled by a text edit, because its source bytes are copied rather than rebuilt.

use designllm_contracts::{grapheme_to_scalar, DltError, DltResult, ErrorCode, Style, StylePatch};

use crate::model::{ParagraphMap, SegmentMap};

pub const BREAK_CHAR: char = '\u{000B}';
pub const ATOM_CHAR: char = '\u{FFFC}';

/// One logical character of a paragraph.
#[derive(Clone, Debug, PartialEq)]
pub enum Unit {
    Char { ch: char, style: Style, link: Option<Box<crate::model::LinkStyle>> },
    Break,
    Atom { element: String, display: String, style: Style },
}

impl Unit {
    /// The logical character this unit contributes to the plain text.
    pub fn plain(&self) -> char {
        match self {
            Unit::Char { ch, .. } => *ch,
            Unit::Break => BREAK_CHAR,
            Unit::Atom { .. } => ATOM_CHAR,
        }
    }

    pub fn style(&self) -> Option<&Style> {
        match self {
            Unit::Char { style, .. } | Unit::Atom { style, .. } => Some(style),
            Unit::Break => None,
        }
    }
}

/// Paragraph-level formatting that the model edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParaProps {
    pub align: String,
    /// `spcBef` in EMU. Zero when the spacing is a percentage (`space_before_pct`).
    pub space_before: i64,
    pub space_after: i64,
    /// `spcBef` / `spcAft` as whole percent of the line (`spcPct`). Zero when the spacing is in points.
    pub space_before_pct: u32,
    pub space_after_pct: u32,
    /// `lnSpc/spcPct` in whole percent (100 = single).
    pub line_spacing_pct: u32,
    /// `lnSpc/spcPts` in EMU. Zero when the line spacing is a percentage (`line_spacing_pct`).
    pub line_spacing_pts: i64,
    /// `marL`, `indent`, and `marR` in EMU, resolved through the list styles.
    pub left_indent: i64,
    pub indent: i64,
    pub right_indent: i64,
    /// The bullet or number, resolved through the list styles. `None` = no bullet.
    pub list: Option<designllm_contracts::ParagraphList>,
    /// `buClr` as `#RRGGBB`, resolved with the theme. `None` = the text colour.
    pub bullet_color: Option<String>,
    /// `buFont/@typeface`. `None` = the font of the first run.
    pub bullet_font: Option<String>,
    /// `buSzPct` in whole percent of the text size. `None` = 100%.
    pub bullet_size_pct: Option<u32>,
    /// `buAutoNum/@startAt`. `None` = 1.
    pub start_at: Option<u32>,
}

impl Default for ParaProps {
    fn default() -> Self {
        Self {
            align: "left".into(),
            space_before: 0,
            space_after: 0,
            space_before_pct: 0,
            space_after_pct: 0,
            line_spacing_pct: 100,
            line_spacing_pts: 0,
            left_indent: 0,
            indent: 0,
            right_indent: 0,
            list: None,
            bullet_color: None,
            bullet_font: None,
            bullet_size_pct: None,
            start_at: None,
        }
    }
}

/// The numbering schemes of `a:buAutoNum/@type` that a numbered list uses.
pub const NUMBERING_SCHEMES: [&str; 16] = [
    "arabicPeriod", "arabicParenR", "arabicParenBoth", "arabicPlain", "alphaLcPeriod", "alphaUcPeriod", "alphaLcParenR",
    "alphaUcParenR", "alphaLcParenBoth", "alphaUcParenBoth", "romanLcPeriod", "romanUcPeriod", "romanLcParenR",
    "romanUcParenR", "romanLcParenBoth", "romanUcParenBoth",
];

/// Wingdings codes that PowerPoint's bullet gallery uses, and the Unicode characters they show.
const WINGDINGS_GLYPHS: [(u32, char); 7] = [
    (0x6C, '\u{25CF}'), (0x6E, '\u{25A0}'), (0x71, '\u{2751}'), (0x76, '\u{2756}'), (0xA7, '\u{25AA}'), (0xD8, '\u{27A2}'), (0xFC, '\u{2713}'),
];

/// The Symbol code of the round bullet and the character it shows.
const SYMBOL_GLYPHS: [(u32, char); 1] = [(0xB7, '\u{2022}')];

/// The character a bullet draws. A bullet in the Symbol or Wingdings font stores a code of that font, either as the
/// character itself or in the private use area (U+F020 to U+F0FF). Codes in [`WINGDINGS_GLYPHS`] and [`SYMBOL_GLYPHS`]
/// map to the character PowerPoint shows; any other marker is drawn as written.
pub fn bullet_glyph(font: Option<&str>, marker: &str) -> String {
    let Some(font) = font.filter(|face| is_symbol_font(face)) else { return marker.to_string() };
    let mut chars = marker.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else { return marker.to_string() };
    let code = match ch as u32 {
        0xF020..=0xF0FF => ch as u32 - 0xF000,
        0x20..=0xFF => ch as u32,
        _ => return marker.to_string(),
    };
    let table: &[(u32, char)] = if font.to_ascii_lowercase().starts_with("wingdings") { &WINGDINGS_GLYPHS } else { &SYMBOL_GLYPHS };
    table.iter().find(|(from, _)| *from == code).map(|(_, glyph)| glyph.to_string()).unwrap_or_else(|| marker.to_string())
}

/// Whether a bullet font is a symbol font whose codes [`bullet_glyph`] maps: Wingdings and its variants, or Symbol.
pub fn is_symbol_font(font: &str) -> bool {
    let lower = font.to_ascii_lowercase();
    lower.starts_with("wingdings") || lower == "symbol"
}

/// The marker a numbering scheme shows for number `n` (from 1), such as `2.`, `b)`, or `(iv)`. A scheme outside
/// [`NUMBERING_SCHEMES`] numbers as `arabicPeriod`.
pub fn number_marker(scheme: &str, n: u32) -> String {
    let n = n.max(1);
    let alpha = |upper: bool| {
        let base = if upper { b'A' } else { b'a' };
        let letter = char::from(base + ((n - 1) % 26) as u8);
        letter.to_string().repeat(((n - 1) / 26 + 1) as usize)
    };
    let roman = |upper: bool| {
        const TABLE: [(u32, &str); 13] = [
            (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"),
            (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
        ];
        let (mut rest, mut out) = (n, String::new());
        for (value, digits) in TABLE {
            while rest >= value {
                out.push_str(digits);
                rest -= value;
            }
        }
        if upper { out.to_uppercase() } else { out }
    };
    let (body, wrap) = match scheme {
        "arabicParenR" => (n.to_string(), (String::new(), ")")),
        "arabicParenBoth" => (n.to_string(), ("(".into(), ")")),
        "arabicPlain" => (n.to_string(), (String::new(), "")),
        "alphaLcPeriod" => (alpha(false), (String::new(), ".")),
        "alphaUcPeriod" => (alpha(true), (String::new(), ".")),
        "alphaLcParenR" => (alpha(false), (String::new(), ")")),
        "alphaUcParenR" => (alpha(true), (String::new(), ")")),
        "alphaLcParenBoth" => (alpha(false), ("(".into(), ")")),
        "alphaUcParenBoth" => (alpha(true), ("(".into(), ")")),
        "romanLcPeriod" => (roman(false), (String::new(), ".")),
        "romanUcPeriod" => (roman(true), (String::new(), ".")),
        "romanLcParenR" => (roman(false), (String::new(), ")")),
        "romanUcParenR" => (roman(true), (String::new(), ")")),
        "romanLcParenBoth" => (roman(false), ("(".into(), ")")),
        "romanUcParenBoth" => (roman(true), ("(".into(), ")")),
        _ => (n.to_string(), (String::new(), ".")),
    };
    format!("{}{body}{}", wrap.0, wrap.1)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Para {
    pub props: ParaProps,
    pub units: Vec<Unit>,
}

impl Para {
    pub fn plain(&self) -> String {
        self.units.iter().map(Unit::plain).collect()
    }
}

/// Paragraphs of a text body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichText {
    pub paragraphs: Vec<Para>,
}

/// Flat editing unit: a character position, or a paragraph separator that carries the properties of the
/// paragraph that starts after it.
#[derive(Clone, Debug)]
#[expect(clippy::large_enum_variant, reason = "Most entries are characters. Boxing Unit would allocate for every character on every edit.")]
enum Flat {
    Unit(Unit),
    Sep(ParaProps),
}

fn malformed(message: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::IntegrityError, message)
}

impl RichText {
    /// Rich text from plain text: one paragraph per newline, every character in `style`, and `props` on every
    /// paragraph. Inline-element characters are refused, because they can only come from source structure.
    pub fn from_plain(text: &str, style: &Style, props: &ParaProps) -> DltResult<Self> {
        // Refused before anything is built: the run style keeps only the font fields, so a v1.2 value would be lost.
        crate::guard::check_style(style, "in text", None)?;
        if text.contains(ATOM_CHAR) {
            return Err(DltError::unsupported("inline fields cannot be created from plain text"));
        }
        let paragraphs = text
            .split('\n')
            .map(|line| Para {
                props: props.clone(),
                units: line
                    .chars()
                    .map(|ch| if ch == BREAK_CHAR { Unit::Break } else { Unit::Char { ch, style: canonical_run_style(style.clone()), link: None } })
                    .collect(),
            })
            .collect();
        Ok(Self { paragraphs })
    }

    /// Builds the rich text from plain text and segment maps. The two must agree exactly.
    pub fn from_parts(text: &str, maps: &[ParagraphMap]) -> DltResult<Self> {
        if maps.is_empty() {
            if text.is_empty() {
                return Ok(Self::default());
            }
            return Err(malformed("text without paragraph structure"));
        }
        let texts: Vec<&str> = text.split('\n').collect();
        if texts.len() != maps.len() {
            return Err(malformed(format!(
                "paragraph count mismatch: {} text paragraphs for {} mapped paragraphs",
                texts.len(),
                maps.len()
            )));
        }
        let mut paragraphs = Vec::with_capacity(maps.len());
        for (para_text, map) in texts.iter().zip(maps) {
            let mut chars = para_text.chars();
            let mut units = Vec::new();
            for segment in &map.segments {
                match segment {
                    SegmentMap::Run { chars: count, style, link } => {
                        for _ in 0..*count {
                            let ch = chars.next().ok_or_else(|| malformed("run longer than its paragraph text"))?;
                            if ch == BREAK_CHAR || ch == ATOM_CHAR {
                                return Err(malformed("run contains a protected character"));
                            }
                            units.push(Unit::Char { ch, style: style.clone(), link: link.clone() });
                        }
                    }
                    SegmentMap::Break => {
                        if chars.next() != Some(BREAK_CHAR) {
                            return Err(malformed("line break missing from paragraph text"));
                        }
                        units.push(Unit::Break);
                    }
                    SegmentMap::Atom { element, display, style } => {
                        if chars.next() != Some(ATOM_CHAR) {
                            return Err(malformed("inline element missing from paragraph text"));
                        }
                        units.push(Unit::Atom { element: element.clone(), display: display.clone(), style: style.clone() });
                    }
                }
            }
            if chars.next().is_some() {
                return Err(malformed("paragraph text longer than its segments"));
            }
            paragraphs.push(Para { props: props_of(map), units });
        }
        Ok(Self { paragraphs })
    }

    /// Plain text (paragraphs joined by `\n`) and the segment maps that rebuild this rich text.
    pub fn to_parts(&self) -> (String, Vec<ParagraphMap>) {
        let text = self.plain();
        let maps = self.paragraphs.iter().map(map_of).collect();
        (text, maps)
    }

    pub fn plain(&self) -> String {
        self.paragraphs.iter().map(Para::plain).collect::<Vec<_>>().join("\n")
    }

    /// Number of flat positions: units plus one separator between paragraphs.
    pub fn flat_len(&self) -> usize {
        let units: usize = self.paragraphs.iter().map(|p| p.units.len()).sum();
        units + self.paragraphs.len().saturating_sub(1)
    }

    /// Converts a grapheme range of one paragraph to flat positions. Graphemes follow Unicode 16.0.
    pub fn flat_range(&self, paragraph: usize, grapheme_start: u32, grapheme_end: u32) -> DltResult<(usize, usize)> {
        let para = self
            .paragraphs
            .get(paragraph)
            .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {paragraph} does not exist")))?;
        let text = para.plain();
        let start = grapheme_to_scalar(&text, grapheme_start)?;
        let end = grapheme_to_scalar(&text, grapheme_end)?;
        if start > end {
            return Err(DltError::invalid("text range start is after its end"));
        }
        let offset: usize = self.paragraphs[..paragraph].iter().map(|p| p.units.len() + 1).sum();
        Ok((offset + start, offset + end))
    }

    /// Replaces flat positions `start..end` with `insert`. Text edits never remove or restyle a
    /// protected unit. Inserted characters take `insert_style`, or else the style of the character before
    /// the insertion point, or else the character after it.
    pub fn replace(&mut self, start: usize, end: usize, insert: &str, insert_style: Option<Style>) -> DltResult<()> {
        let mut flat = self.flatten();
        if start > end || end > flat.len() {
            return Err(DltError::invalid("text range is outside the paragraph"));
        }
        if flat[start..end].iter().any(|f| matches!(f, Flat::Unit(Unit::Atom { .. }))) {
            return Err(DltError::unsupported(
                "text edit would remove or replace an inline field; the protected element is kept as-is",
            ));
        }
        let head_props = self.paragraphs.first().map(|p| p.props.clone()).unwrap_or_default();
        let current_props = props_before(&flat, start, &head_props);
        // A replacement takes the style of the first replaced character. An insertion takes the style of the
        // character before it, or of the character after it at the start of a paragraph.
        let char_style = |item: Option<&Flat>| match item {
            Some(Flat::Unit(Unit::Char { style, link, .. })) => Some((style.clone(), link.clone())),
            _ => None,
        };
        let (style, mut link) = if start < end {
            char_style(flat.get(start))
        } else {
            char_style(start.checked_sub(1).and_then(|i| flat.get(i))).or_else(|| char_style(flat.get(end)))
        }
        .unwrap_or_else(|| (insert_style.unwrap_or_default(), None));
        let mut style = canonical_run_style(style);
        // The end of a link is a typing boundary, including replacement of the whole last link.
        if let Some(source) = &link {
            let continues = matches!(flat.get(end), Some(Flat::Unit(Unit::Char { link: Some(next), .. })) if next.id == source.id);
            if !continues && start > 0 && matches!(flat[start - 1], Flat::Unit(_)) {
                source.restore(&mut style);
                link = None;
            }
        }

        let normalized = insert.replace("\r\n", "\n").replace('\r', "\n");
        let mut items = Vec::with_capacity(normalized.len());
        for ch in normalized.chars() {
            match ch {
                '\n' => items.push(Flat::Sep(current_props.clone())),
                BREAK_CHAR => items.push(Flat::Unit(Unit::Break)),
                ATOM_CHAR => {
                    return Err(DltError::unsupported("inline fields cannot be inserted as text"));
                }
                c if (c as u32) < 0x20 && c != '\t' => {
                    return Err(DltError::invalid(format!("control character U+{:04X} cannot be stored in text", c as u32)));
                }
                c => items.push(Flat::Unit(Unit::Char { ch: c, style: style.clone(), link: link.clone() })),
            }
        }
        flat.splice(start..end, items);
        self.rebuild(flat, head_props);
        Ok(())
    }

    /// Applies a font patch to characters in flat positions `start..end`. Protected units in the range
    /// are refused, so a reported style never differs from the saved one.
    /// Replaces the whole text, as `set_text` does. Paragraphs pair by position, as the writer pairs them: paragraph `i`
    /// takes the props of old paragraph `i`, and an extra paragraph takes those of the last old paragraph. A new character
    /// that matches an old character of the same paragraph takes that character's full style. An unmatched one takes the
    /// nearest matched one before it, or after it. A paragraph with no match takes the style of the first character of its
    /// source paragraph, so the saved run and paragraph properties match this model.
    pub fn set_text(&mut self, text: &str) -> DltResult<()> {
        self.set_text_with_fallback(text, &Style::default())
    }

    /// `set_text`, where text with no character to take a style from (an empty placeholder, for one) takes `fallback`,
    /// the style the node already shows. The default style of the model would write a different size, colour and face.
    pub fn set_text_with_fallback(&mut self, text: &str, fallback: &Style) -> DltResult<()> {
        let source: Vec<Para> = self.paragraphs.clone();
        let end = self.flat_len();
        self.replace(0, end, text, Some(fallback.clone()))?;
        let Some(last) = source.len().checked_sub(1) else {
            return Ok(());
        };
        for (index, para) in self.paragraphs.iter_mut().enumerate() {
            let src = &source[index.min(last)];
            para.props = src.props.clone();
            let old = &src.units;
            let mapping = crate::writer::match_units(old, &para.units);
            let mut sources: Vec<_> = mapping.iter().map(|j| j.and_then(|j| old.get(j)).filter(|u| matches!(u, Unit::Char { .. }))).collect();
            let mut nearest = None;
            for slot in &mut sources {
                nearest = slot.or(nearest);
                *slot = nearest;
            }
            let mut nearest = old.iter().find(|u| matches!(u, Unit::Char { .. }));
            for slot in sources.iter_mut().rev() {
                nearest = slot.or(nearest);
                *slot = nearest;
            }
            let last_match = mapping.iter().rposition(Option::is_some);
            for (i, (unit, chosen)) in para.units.iter_mut().zip(sources).enumerate() {
                if let (Unit::Char { style, link, .. }, Some(Unit::Char { style: original, link: old_link, .. })) = (unit, chosen) {
                    style.clone_from(original);
                    link.clone_from(old_link);
                    if let Some(before) = &link {
                        if last_match.is_some_and(|last| i > last) {
                            before.restore(style);
                            *link = None;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn restyle(&mut self, start: usize, end: usize, patch: &StylePatch) -> DltResult<()> {
        // Refused before the runs change: `apply` would store a v1.2 value that the saved runs cannot hold.
        crate::guard::check_patch(patch, "in text formatting", None)?;
        let mut flat = self.flatten();
        if start > end || end > flat.len() {
            return Err(DltError::invalid("style range is outside the paragraph"));
        }
        if flat[start..end].iter().any(|f| matches!(f, Flat::Unit(Unit::Atom { .. }))) {
            return Err(DltError::unsupported("style of an inline field cannot be changed"));
        }
        for item in &mut flat[start..end] {
            if let Flat::Unit(Unit::Char { style, link, .. }) = item {
                let underline = style.underline;
                patch.apply(style);
                *style = canonical_run_style(style.clone());
                if let Some(link) = link {
                    if style.underline != underline {
                        link.underline = style.underline;
                    }
                }
            }
        }
        let head_props = self.paragraphs.first().map(|p| p.props.clone()).unwrap_or_default();
        self.rebuild(flat, head_props);
        Ok(())
    }

    /// Sets paragraph properties on one paragraph.
    pub fn set_props(&mut self, paragraph: usize, props: ParaProps) -> DltResult<()> {
        let para = self
            .paragraphs
            .get_mut(paragraph)
            .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {paragraph} does not exist")))?;
        para.props = props;
        Ok(())
    }

    fn flatten(&self) -> Vec<Flat> {
        let mut out = Vec::with_capacity(self.flat_len());
        for (index, para) in self.paragraphs.iter().enumerate() {
            if index > 0 {
                out.push(Flat::Sep(para.props.clone()));
            }
            out.extend(para.units.iter().cloned().map(Flat::Unit));
        }
        out
    }

    fn rebuild(&mut self, flat: Vec<Flat>, head_props: ParaProps) {
        let mut paragraphs = vec![Para { props: head_props, units: Vec::new() }];
        for item in flat {
            match item {
                Flat::Sep(props) => paragraphs.push(Para { props, units: Vec::new() }),
                Flat::Unit(unit) => paragraphs.last_mut().expect("at least one paragraph").units.push(unit),
            }
        }
        self.paragraphs = paragraphs;
    }
}

/// Properties of the paragraph that contains flat position `position`.
fn props_before(flat: &[Flat], position: usize, head: &ParaProps) -> ParaProps {
    let mut current = head.clone();
    for item in &flat[..position.min(flat.len())] {
        if let Flat::Sep(props) = item {
            current = props.clone();
        }
    }
    current
}

fn props_of(map: &ParagraphMap) -> ParaProps {
    ParaProps {
        align: map.align.clone(),
        space_before: map.space_before,
        space_after: map.space_after,
        space_before_pct: map.space_before_pct,
        space_after_pct: map.space_after_pct,
        line_spacing_pct: map.line_spacing_pct,
        line_spacing_pts: map.line_spacing_pts,
        left_indent: map.left_indent,
        indent: map.indent,
        right_indent: map.right_indent,
        list: map.list.clone(),
        bullet_color: map.bullet_color.clone(),
        bullet_font: map.bullet_font.clone(),
        bullet_size_pct: map.bullet_size_pct,
        start_at: map.start_at,
    }
}

fn map_of(para: &Para) -> ParagraphMap {
    let mut segments: Vec<SegmentMap> = Vec::new();
    for unit in &para.units {
        match unit {
            Unit::Char { style, link, .. } => {
                if let Some(SegmentMap::Run { chars, style: last, link: last_link }) = segments.last_mut() {
                    if last == style && last_link == link {
                        *chars += 1;
                        continue;
                    }
                }
                segments.push(SegmentMap::Run { chars: 1, style: style.clone(), link: link.clone() });
            }
            Unit::Break => segments.push(SegmentMap::Break),
            Unit::Atom { element, display, style } => segments.push(SegmentMap::Atom {
                element: element.clone(),
                display: display.clone(),
                style: style.clone(),
            }),
        }
    }
    ParagraphMap {
        align: para.props.align.clone(),
        space_before: para.props.space_before,
        space_after: para.props.space_after,
        space_before_pct: para.props.space_before_pct,
        space_after_pct: para.props.space_after_pct,
        line_spacing_pct: para.props.line_spacing_pct,
        line_spacing_pts: para.props.line_spacing_pts,
        left_indent: para.props.left_indent,
        indent: para.props.indent,
        right_indent: para.props.right_indent,
        list: para.props.list.clone(),
        bullet_color: para.props.bullet_color.clone(),
        bullet_font: para.props.bullet_font.clone(),
        bullet_size_pct: para.props.bullet_size_pct,
        start_at: para.props.start_at,
        segments,
    }
}

/// Run styles carry font fields only. Shape-level fields (fill, stroke, stroke width) and the paragraph alignment
/// have fixed neutral values on runs, so every run style in the model has the same shape. The reader produces the same.
pub fn canonical_run_style(mut style: Style) -> Style {
    style.fill = "none".into();
    style.stroke = "none".into();
    style.stroke_width = 0;
    style.align = "left".into();
    style
}

/// Font-related equality. Shape-level fields (fill, stroke, stroke width) are not part of run formatting.
pub fn font_eq(a: &Style, b: &Style) -> bool {
    a.font_family == b.font_family
        && a.font_size == b.font_size
        && a.color == b.color
        && a.bold == b.bold
        && a.italic == b.italic
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::run_style;

    #[test]
    fn bullet_glyph_maps_symbol_and_wingdings_codes_to_the_characters_powerpoint_shows() {
        assert_eq!(bullet_glyph(Some("Wingdings"), "\u{F06C}"), "\u{25CF}");
        assert_eq!(bullet_glyph(Some("Wingdings"), "l"), "\u{25CF}");
        assert_eq!(bullet_glyph(Some("Wingdings"), "\u{F0FC}"), "\u{2713}");
        assert_eq!(bullet_glyph(Some("Symbol"), "\u{F0B7}"), "\u{2022}");
        assert_eq!(bullet_glyph(Some("Symbol"), "\u{B7}"), "\u{2022}");
        // A font without a mapping, a code without a mapping, and no font all draw the marker as written.
        assert_eq!(bullet_glyph(Some("Arial"), "\u{F0B7}"), "\u{F0B7}");
        assert_eq!(bullet_glyph(Some("Wingdings"), "\u{F0AB}"), "\u{F0AB}");
        assert_eq!(bullet_glyph(None, "\u{F0B7}"), "\u{F0B7}");
    }

    fn plain_style() -> Style {
        run_style("Arial".into(), 1800 * 127, "#000000".into(), false, false, "left")
    }

    fn bold_style() -> Style {
        run_style("Arial".into(), 1800 * 127, "#000000".into(), true, false, "left")
    }

    #[test]
    fn from_parts_and_to_parts_roundtrip_with_breaks_and_atoms() {
        let maps = vec![ParagraphMap {
            align: "center".into(),
            space_before: 0,
            space_after: 0,
            line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
            segments: vec![
                SegmentMap::Run { chars: 2, style: plain_style(), link: None },
                SegmentMap::Break,
                SegmentMap::Atom { element: "fld".into(), display: "3".into(), style: plain_style() },
                SegmentMap::Run { chars: 1, style: bold_style(), link: None },
            ],
        }];
        let text = format!("ab{BREAK_CHAR}{ATOM_CHAR}c");
        let rich = RichText::from_parts(&text, &maps).unwrap();
        assert_eq!(rich.paragraphs[0].units.len(), 5);
        let (rebuilt_text, rebuilt_maps) = rich.to_parts();
        assert_eq!(rebuilt_text, text);
        assert_eq!(rebuilt_maps, maps);
    }

    #[test]
    fn inconsistent_structure_is_an_integrity_error() {
        let maps = vec![ParagraphMap {
            align: "left".into(),
            space_before: 0,
            space_after: 0,
            line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
            segments: vec![SegmentMap::Run { chars: 5, style: plain_style(), link: None }],
        }];
        assert_eq!(RichText::from_parts("abc", &maps).unwrap_err().code, ErrorCode::IntegrityError);
        assert!(RichText::from_parts("a\nb", &maps).is_err());
    }

    #[test]
    fn insertion_takes_the_style_of_the_preceding_character() {
        let mut rich = RichText::from_parts(
            "AB",
            &[ParagraphMap {
                align: "left".into(),
                space_before: 0,
                space_after: 0,
                line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
                segments: vec![SegmentMap::Run { chars: 1, style: plain_style(), link: None }, SegmentMap::Run { chars: 1, style: bold_style(), link: None }],
            }],
        )
        .unwrap();
        rich.replace(1, 1, "x", None).unwrap();
        assert_eq!(rich.plain(), "AxB");
        let styles: Vec<bool> = rich.paragraphs[0].units.iter().map(|u| u.style().unwrap().bold).collect();
        assert_eq!(styles, vec![false, false, true]);
    }

    #[test]
    fn replacing_text_never_removes_a_protected_atom() {
        let mut rich = RichText::from_parts(
            &format!("a{ATOM_CHAR}b"),
            &[ParagraphMap {
                align: "left".into(),
                space_before: 0,
                space_after: 0,
                line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
                segments: vec![
                    SegmentMap::Run { chars: 1, style: plain_style(), link: None },
                    SegmentMap::Atom { element: "fld".into(), display: "1".into(), style: plain_style() },
                    SegmentMap::Run { chars: 1, style: plain_style(), link: None },
                ],
            }],
        )
        .unwrap();
        let error = rich.replace(0, 2, "z", None).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert!(rich.replace(2, 3, "", None).is_ok(), "text after the field is editable");
        assert_eq!(rich.plain(), format!("a{ATOM_CHAR}"));
    }

    #[test]
    fn newline_splits_and_merges_paragraphs_keeping_the_first_paragraph_props() {
        let mut rich = RichText::from_parts(
            "ab",
            &[ParagraphMap {
                align: "right".into(),
                space_before: 0,
                space_after: 0,
                line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
                segments: vec![SegmentMap::Run { chars: 2, style: plain_style(), link: None }],
            }],
        )
        .unwrap();
        rich.replace(1, 1, "\n", None).unwrap();
        assert_eq!(rich.plain(), "a\nb");
        assert_eq!(rich.paragraphs.len(), 2);
        assert_eq!(rich.paragraphs[1].props.align, "right", "the split paragraph keeps the alignment");
        rich.replace(1, 2, "", None).unwrap();
        assert_eq!(rich.paragraphs.len(), 1, "removing the separator merges paragraphs");
        assert_eq!(rich.plain(), "ab");
    }

    #[test]
    fn restyle_applies_only_to_the_covered_units_and_refuses_atoms() {
        let mut rich = RichText::from_parts(
            "abcd",
            &[ParagraphMap {
                align: "left".into(),
                space_before: 0,
                space_after: 0,
                line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None,
                segments: vec![SegmentMap::Run { chars: 4, style: plain_style(), link: None }],
            }],
        )
        .unwrap();
        let patch = StylePatch { bold: Some(true), ..StylePatch::default() };
        rich.restyle(1, 3, &patch).unwrap();
        let bold: Vec<bool> = rich.paragraphs[0].units.iter().map(|u| u.style().unwrap().bold).collect();
        assert_eq!(bold, vec![false, true, true, false]);
        assert_eq!(rich.to_parts().1[0].segments.len(), 3, "runs split at the style boundary");
    }

    #[test]
    fn grapheme_ranges_map_to_flat_positions_across_paragraphs() {
        let rich = RichText::from_parts(
            "x\ne\u{0301}yz",
            &[
                ParagraphMap { align: "left".into(), space_before: 0, space_after: 0, line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None, segments: vec![SegmentMap::Run { chars: 1, style: plain_style(), link: None }] },
                ParagraphMap { align: "left".into(), space_before: 0, space_after: 0, line_spacing_pct: 100, line_spacing_pts: 0, space_before_pct: 0, space_after_pct: 0, left_indent: 0, indent: 0, right_indent: 0, list: None, bullet_color: None, bullet_font: None, bullet_size_pct: None, start_at: None, segments: vec![SegmentMap::Run { chars: 4, style: plain_style(), link: None }] },
            ],
        )
        .unwrap();
        // Paragraph 1 is "e\u{0301}yz": graphemes e+acute, y, z. Grapheme 1..2 is "y".
        let (start, end) = rich.flat_range(1, 1, 2).unwrap();
        assert_eq!((start, end), (4, 5), "units: x=0, separator=1, e=2, combining=3, y=4");
        assert!(rich.flat_range(1, 2, 1).is_err());
    }

    #[test]
    fn set_text_keeps_the_underline_of_the_paragraph_whose_text_it_replaces() {
        let plain = Style::default();
        let underlined = Style { underline: Some(true), ..Style::default() };
        let run = |text: &str, style: &Style| text.chars().map(|ch| Unit::Char { ch, style: style.clone(), link: None }).collect::<Vec<Unit>>();
        let mut rich = RichText {
            paragraphs: vec![
                Para { props: ParaProps::default(), units: run("Area", &plain) },
                Para { props: ParaProps::default(), units: run("Underlined and struck", &underlined) },
            ],
        };
        rich.set_text("Area changed\nUnderlined changed").unwrap();
        assert_eq!(rich.paragraphs.len(), 2);
        let underline_of = |para: &Para| {
            para.units
                .iter()
                .filter_map(|unit| match unit {
                    Unit::Char { style, .. } => Some(style.underline),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(underline_of(&rich.paragraphs[0]).iter().all(|u| u.is_none()), "{:?}", rich.paragraphs[0]);
        assert!(underline_of(&rich.paragraphs[1]).iter().all(|u| *u == Some(true)), "{:?}", rich.paragraphs[1]);
    }

    #[test]
    fn set_text_gives_each_paragraph_the_props_and_style_of_the_paragraph_it_aligns_with() {
        let black = Style { color: "#000000".into(), ..Style::default() };
        let red = Style { color: "#C00000".into(), ..Style::default() };
        let run = |text: &str, style: &Style| text.chars().map(|ch| Unit::Char { ch, style: style.clone(), link: None }).collect::<Vec<Unit>>();
        let centred = ParaProps { align: "center".into(), ..ParaProps::default() };
        let mut rich = RichText {
            paragraphs: vec![
                Para { props: centred.clone(), units: run("Title", &red) },
                Para { props: ParaProps::default(), units: run("Body", &black) },
            ],
        };
        rich.set_text("New title\nNew body text\nThird line").unwrap();
        assert_eq!(rich.paragraphs.len(), 3);
        let colours = |para: &Para| {
            para.units
                .iter()
                .filter_map(|unit| match unit {
                    Unit::Char { style, .. } => Some(style.color.clone()),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<String>>()
                .into_iter()
                .collect::<Vec<String>>()
        };
        assert_eq!(rich.paragraphs[0].props, centred);
        assert_eq!(colours(&rich.paragraphs[0]), vec!["#C00000".to_string()]);
        assert_eq!(rich.paragraphs[1].props, ParaProps::default());
        assert_eq!(colours(&rich.paragraphs[1]), vec!["#000000".to_string()]);
        assert_eq!(rich.paragraphs[2].props, ParaProps::default());
        assert_eq!(colours(&rich.paragraphs[2]), vec!["#000000".to_string()]);
    }

    #[test]
    fn set_text_on_an_empty_paragraph_takes_the_fallback_style() {
        let fallback = Style { font_size: 28, color: "#000000".into(), ..Style::default() };
        let mut rich = RichText { paragraphs: vec![Para { props: ParaProps::default(), units: vec![] }] };
        rich.set_text_with_fallback("Typed", &fallback).unwrap();
        let styles: Vec<Style> = rich.paragraphs[0]
            .units
            .iter()
            .filter_map(|unit| match unit {
                Unit::Char { style, .. } => Some(style.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(styles.len(), 5);
        assert!(styles.iter().all(|style| style.font_size == 28 && style.color == "#000000"));
    }
}

#[cfg(test)]
mod number_marker_tests {
    use super::number_marker;

    #[test]
    fn schemes_format_their_numbers() {
        assert_eq!(number_marker("arabicPeriod", 12), "12.");
        assert_eq!(number_marker("arabicParenBoth", 3), "(3)");
        assert_eq!(number_marker("alphaLcPeriod", 1), "a.");
        assert_eq!(number_marker("alphaUcParenR", 27), "AA)");
        assert_eq!(number_marker("romanLcPeriod", 4), "iv.");
        assert_eq!(number_marker("romanUcParenR", 1994), "MCMXCIV)");
        assert_eq!(number_marker("notAScheme", 2), "2.");
    }
}
