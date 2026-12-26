//! 자간 (character spacing), 장평 (width ratio), 상대 크기 (relative size) and 글자 위치 (vertical position) of a text run, the
//! rules the HWP and HWPX readers share (docs/office/hangul-character-shape-model.md).
//!
//! A character shape keeps seven percentages, one per language class in this order: Hangul, Latin and other,
//! Hanja, Japanese, other, symbol, user. The reader takes the class of the run's text and adds that percent of the
//! font size to every character of the run.

use std::collections::BTreeMap;

use designllm_contracts::{DltError, DltResult, FlowBlock, FlowDocument, Id, Paragraph, ShapedText, Style, StyleField, StylePatch, TextRun, TextShaping};
use designllm_render::{hwp_character_class, mul_div_round};
use unicode_segmentation::UnicodeSegmentation;

/// The percentages a character shape keeps, in the order of the language classes of [`language_class`] and the
/// classes of the file format: Hangul, Latin, Hanja, Japanese, other, symbol, user.
pub type Spacings = [i64; 7];

/// Project Hangul's font slots into display runs, keeping each fragment's source id for hit testing.
pub fn push_hangul_run(out: &mut Vec<TextRun>, mut run: TextRun, faces: &[String; 7]) {
    if run.protected || run.text.is_empty() {
        out.push(run);
        return;
    }
    // Keep one run as long as the renderer's two font slots can represent all its graphemes.
    let set_faces = |style: &mut Style, [other, east]: [Option<&String>; 2]| {
        let primary = other.or(east).expect("nonempty text");
        style.font_family.clone_from(primary);
        style.east_asia_family = east.filter(|f| *f != primary).cloned();
    };
    let mut start = 0;
    let mut pair = [None; 2];
    for (at, g) in run.text.grapheme_indices(true) {
        let slot = usize::from(designllm_render::balance_neighbor(g));
        let face = &faces[hwp_character_class(g)];
        let face = if face.is_empty() { &faces[0] } else { face };
        if pair[slot].is_some_and(|current| current != face) {
            let mut style = run.style.clone();
            set_faces(&mut style, pair);
            out.push(TextRun { id: run.id.clone(), text: run.text[start..at].into(), style, protected: false });
            start = at;
            pair = [None; 2];
        }
        pair[slot] = Some(face);
    }
    run.text.drain(..start);
    set_faces(&mut run.style, pair);
    out.push(run);
}

/// The language class (0 Hangul, 1 Latin and other, 2 Hanja) of a run's text: the first of Hangul, Hanja and Latin that
/// the text holds.
pub fn language_class(text: &str) -> usize {
    if text.chars().any(|c| matches!(c, '가'..='힣' | 'ᄀ'..='ᇿ' | 'ㄱ'..='ㆎ')) {
        0
    } else if text.chars().any(|c| matches!(c, '一'..='鿿')) {
        2
    } else {
        1
    }
}

/// The letter spacing (`Style::letter_spacing`, the same unit as `font_size`) of a run with `text` whose character shape
/// has `spacings`: the percent of its language class times the font size. `None` when the percent is 0 or the size is
/// not positive.
pub fn letter_spacing(font_size: i64, spacings: &Spacings, text: &str) -> Option<i64> {
    let percent = spacings[language_class(text)];
    (percent != 0 && font_size > 0).then(|| font_size * percent / 100)
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RangeMetrics {
    pub spacing: Option<i64>,
    pub ratio: Option<i64>,
    pub rel_size: Option<i64>,
    pub offset: Option<i64>,
}

/// Hangul stores whole percentages. Round once at the native boundary, with ties away from zero.
pub fn range_metrics(patch: &StylePatch, size: i64) -> DltResult<RangeMetrics> {
    patch.check()?;
    let spacing = patch.letter_spacing.or(patch.clear.contains(&StyleField::LetterSpacing).then_some(0));
    if spacing.is_some_and(|v| size <= 0 || v.unsigned_abs() > (size / 2) as u64) {
        return Err(DltError::invalid("letter_spacing must be within -50% to 50% of the font size"));
    }
    if patch.char_scale_x_milli.is_some_and(|v| !(500..=2000).contains(&v)) {
        return Err(DltError::invalid("char_scale_x_milli must be between 500 and 2000"));
    }
    if patch.char_rel_size_percent.is_some_and(|v| !(10..=250).contains(&v)) {
        return Err(DltError::invalid("char_rel_size_percent must be between 10 and 250"));
    }
    if patch.char_offset_percent.is_some_and(|v| !(-100..=100).contains(&v)) {
        return Err(DltError::invalid("char_offset_percent must be between -100 and 100"));
    }
    Ok(RangeMetrics {
        spacing: spacing.map(|v| mul_div_round(v, 100, size)),
        ratio: patch.char_scale_x_milli.map(|v| i64::from(v + 5) / 10),
        rel_size: patch.char_rel_size_percent.map(i64::from),
        offset: patch.char_offset_percent.map(i64::from),
    })
}

/// Only a uniform ratio can be represented by the single editable run scale.
pub fn uniform_scale(ratios: [i64; 7]) -> Option<u32> {
    let percent = ratios[0];
    (percent != 100 && (50..=200).contains(&percent) && ratios == [percent; 7]).then(|| percent as u32 * 10)
}

pub fn uniform_rel_size(values: [i64; 7]) -> Option<u8> {
    let percent = values[0];
    (percent != 100 && (10..=250).contains(&percent) && values == [percent; 7]).then_some(percent as u8)
}

pub fn uniform_offset(values: [i64; 7]) -> Option<i8> {
    let percent = values[0];
    (percent != 0 && (-100..=100).contains(&percent) && values == [percent; 7]).then_some(percent as i8)
}

/// The shaping that draws a run's 자간 by the class of each grapheme (`TextShaping::char_spacing_percent`, percent of the
/// grapheme's own advance), `None` when all seven percents are 0.
pub fn drawn_shaping(spacings: &Spacings) -> Option<TextShaping> {
    spacings.iter().any(|p| *p != 0).then(|| TextShaping { char_spacing_percent: Some(*spacings), ..TextShaping::default() })
}

/// 장평, 상대 크기 and 글자 위치 of a character shape, in percent by language class as [`Spacings`]. The layout uses these slots
/// for non-uniform values that cannot be expressed by a single run property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharShape {
    /// Of a character's advance with its 자간. The height stays (§장평, §자간과 장평의 순서).
    pub ratio: [i64; 7],
    /// Of the font size the characters are drawn with. The line keeps the height of the font size itself (§상대 크기, §줄 높이).
    pub size: [i64; 7],
    /// Of the font size, down from the base line (§글자 위치).
    pub offset: [i64; 7],
}

impl Default for CharShape {
    fn default() -> Self {
        CharShape { ratio: [100; 7], size: [100; 7], offset: [0; 7] }
    }
}

impl CharShape {
    /// The font size a run with `text` is drawn with. The classes of one run take one size, that of [`language_class`]: Hangul was
    /// measured with one size for all classes only.
    pub(crate) fn drawn_size(&self, font_size: i64, text: &str) -> i64 {
        match self.size[language_class(text)] {
            100 => font_size,
            percent => mul_div_round(font_size, percent, 100).max(1),
        }
    }

    /// How far below the base line a run with `text` is drawn; one value for the run as the size.
    pub(crate) fn lower(&self, font_size: i64, text: &str) -> i64 {
        mul_div_round(font_size, self.offset[language_class(text)], 100)
    }

    /// Horizontal scale for the advance and outline of the same grapheme.
    pub(crate) fn scale_x(&self, text: &str) -> u32 {
        let class = if text == " " { 0 } else { hwp_character_class(text) };
        self.ratio[class].clamp(50, 200) as u32 * 10
    }

    /// The width of a space in a run of `style`: half the font size, with the 자간 of the Latin class and the 장평 of the Hangul class
    /// (§자간, §장평). The classes had one 상대 크기 in every measurement; the space takes that of the Latin class.
    pub(crate) fn space_width(&self, style: &Style) -> i64 {
        let spacing = percents(style)[1];
        let size = mul_div_round(style.font_size, self.size[1], 100);
        if spacing == 0 && self.ratio[0] == 100 {
            return size / 2;
        }
        mul_div_round(size / 2, (100 + spacing) * i64::from(self.scale_x(" ")), 100_000).max(0)
    }

    /// Multiplies the advances of the shaped `graphemes`, which have their 자간, by the 장평 of the class of each.
    pub(crate) fn scale(&self, shaped: &mut ShapedText, graphemes: &[&str]) {
        if self.ratio != [100; 7] && shaped.caret_x.len() == graphemes.len() + 1 {
            designllm_render::scale_advances(shaped, |k| self.scale_x(graphemes[k]));
        }
    }
}

/// The 자간 percents a run is drawn with.
fn percents(style: &Style) -> Spacings {
    style.shaping.and_then(|shaping| shaping.char_spacing_percent).unwrap_or_default()
}

/// The part of the advance `width` of the grapheme `g` in a run of `style` that is its 자간. Hangul leaves it out at the end of a line
/// (§오른쪽 맞춤과 줄 끝).
pub(crate) fn spacing_part(style: &Style, g: &str, width: i64) -> i64 {
    let percent = percents(style)[hwp_character_class(g)];
    if percent == 0 || percent <= -100 { 0 } else { width - mul_div_round(width, 100, 100 + percent) }
}

/// Gives the runs of `document` that `shapes` does not know the shape of the run before them, else of the one after them in the
/// paragraph: an edit makes runs with new ids from the text next to them, and the file has their shapes only after a save.
pub fn fill_char_shapes(document: &FlowDocument, shapes: &mut BTreeMap<Id, CharShape>) {
    fn paragraph(p: &Paragraph, last: &mut Option<CharShape>, shapes: &mut BTreeMap<Id, CharShape>) {
        let first = p.runs.iter().find_map(|run| shapes.get(&run.id)).copied();
        *last = first.or(*last);
        for run in &p.runs {
            match (shapes.get(&run.id), *last) {
                (Some(shape), _) => *last = Some(*shape),
                (None, Some(shape)) => drop(shapes.insert(run.id.clone(), shape)),
                (None, None) => {}
            }
        }
    }
    fn walk(blocks: &[FlowBlock], shapes: &mut BTreeMap<Id, CharShape>) {
        let mut last = None;
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => paragraph(p, &mut last, shapes),
                FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, shapes)),
                FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
            }
        }
    }
    document.sections.iter().for_each(|section| walk(&section.blocks, shapes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangul_script_faces_keep_symbols_and_combining_marks_with_their_source() {
        let faces = ["Korean", "Latin", "Han", "Kana", "Other", "Symbols", "User"].map(String::from);
        let mut runs = Vec::new();
        push_hangul_run(&mut runs, TextRun::new("source", "가A\u{301}1漢あ※"), &faces);
        let drawn: Vec<_> = runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str(), r.style.east_asia_family.as_deref())).collect();
        assert_eq!(drawn, [("가A\u{301}1", "Latin", Some("Korean")), ("漢", "Han", None), ("あ※", "Symbols", Some("Kana"))]);
        assert!(runs.iter().all(|r| r.id == "source"));
        runs.clear();
        push_hangul_run(&mut runs, TextRun::new("source", "가A가A※가A"), &faces);
        assert_eq!(runs.len(), 3);
    }

    #[test]
    fn native_metrics_round_whole_percents_only_inside_the_limits() {
        let patch = |spacing, scale| StylePatch { letter_spacing: Some(spacing), char_scale_x_milli: Some(scale), ..Default::default() };
        for (emu, scale, spacing, ratio) in [(-500, 500, -50, 50), (500, 2000, 50, 200), (-55, 805, -6, 81), (0, 1000, 0, 100)] {
            let metrics = range_metrics(&patch(emu, scale), 1000).unwrap();
            assert_eq!((metrics.spacing, metrics.ratio), (Some(spacing), Some(ratio)));
        }
        for (emu, scale) in [(501, 1000), (-501, 1000), (0, 499), (0, 2001), (i64::MIN, 800)] {
            assert!(range_metrics(&patch(emu, scale), 1000).is_err());
        }
    }

    #[test]
    fn each_language_class_takes_its_own_percent() {
        let spacings: Spacings = [-10, 5, 50, 0, 0, 0, 0];
        let size = 1000;
        assert_eq!(letter_spacing(size, &spacings, "가"), Some(-100));
        assert_eq!(letter_spacing(size, &spacings, "i"), Some(50));
        assert_eq!(letter_spacing(size, &spacings, "漢"), Some(500));
        assert_eq!(letter_spacing(size, &spacings, "あ"), Some(50), "Japanese text is in the class of other");
        assert_eq!(letter_spacing(0, &spacings, "가"), None);
    }

    /// The classes of the measured characters (docs/office/hangul-character-shape-model.md §자간, class table).
    #[test]
    fn each_grapheme_takes_the_class_the_measurement_gives_it() {
        use designllm_render::hwp_character_class as class;
        for g in ["가", "ㆍ"] { assert_eq!(class(g), 0, "{g}"); }
        for g in ["i", "W", "1", ".", ",", "(", "!", "\"", "“", " "] { assert_eq!(class(g), 1, "{g}"); }
        assert_eq!(class("漢"), 2);
        for g in ["あ", "ア"] { assert_eq!(class(g), 3, "{g}"); }
        for g in ["。", "※", "—", "Ａ", "α", "Ж"] { assert_eq!(class(g), 5, "{g}"); }
    }

    #[test]
    fn the_drawn_shaping_carries_the_percents_only_when_one_is_set() {
        assert!(drawn_shaping(&[0; 7]).is_none());
        let shaping = drawn_shaping(&[-50, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(shaping.char_spacing_percent, Some([-50, 0, 0, 0, 0, 0, 0]));
        assert_eq!(shaping.spacing, 0);
    }

    fn spaced(percents: Spacings) -> Style {
        Style { font_size: 10_000, shaping: drawn_shaping(&percents), ..Style::default() }
    }

    /// Hangul drew the space of `가 ` 5.0 pt wide (10 pt text), 10.0 with a Hangul 장평 of 200 and as before with a Latin one.
    #[test]
    fn a_space_takes_the_latin_spacing_and_the_hangul_ratio() {
        let ratio = |ratio: [i64; 7]| CharShape { ratio, ..CharShape::default() };
        let (plain, half) = (spaced([0; 7]), spaced([20, -50, 0, 0, 0, 0, 0]));
        assert_eq!(CharShape::default().space_width(&plain), 5_000);
        assert_eq!(CharShape::default().space_width(&half), 2_500);
        assert_eq!(ratio([200, 50, 100, 100, 100, 100, 100]).space_width(&plain), 10_000);
        assert_eq!(ratio([100, 50, 100, 100, 100, 100, 100]).space_width(&plain), 5_000);
        assert_eq!(ratio([200; 7]).space_width(&half), 5_000);
        assert_eq!(CharShape { size: [250; 7], ..CharShape::default() }.space_width(&plain), 12_500);
    }

    #[test]
    fn the_size_and_the_offset_are_percents_of_the_font_size() {
        let shape = CharShape { size: [250, 10, 100, 100, 100, 100, 100], offset: [50, -100, 0, 0, 0, 0, 0], ..CharShape::default() };
        assert_eq!((shape.drawn_size(10_000, "가"), shape.lower(10_000, "가")), (25_000, 5_000));
        assert_eq!((shape.drawn_size(10_000, "i"), shape.lower(10_000, "i")), (1_000, -10_000));
        assert_eq!(shape.scale_x("가"), 1000);
        assert_eq!(CharShape { ratio: [100, 50, 100, 100, 100, 100, 100], ..shape }.scale_x("i"), 500);
    }

    /// `i` of 2.88 pt is 4.32 pt wide with a 자간 of 50: 1.44 of it is left out at the end of a line.
    #[test]
    fn the_spacing_of_a_character_is_a_part_of_its_advance() {
        let style = spaced([-50, 50, 0, 0, 0, 0, 0]);
        assert_eq!(spacing_part(&style, "i", 4_320), 1_440);
        assert_eq!(spacing_part(&style, "가", 4_860), -4_860);
        assert_eq!(spacing_part(&style, "漢", 10_000), 0);
        assert_eq!(spacing_part(&spaced([-100; 7]), "가", 0), 0);
    }

    #[test]
    fn a_run_without_a_shape_takes_that_of_the_text_next_to_it() {
        use designllm_contracts::{PageSetup, ParagraphFormat, Section, TextRun};
        let paragraph = |id: &str, runs: &[&str]| FlowBlock::Paragraph(Paragraph {
            id: id.into(), runs: runs.iter().map(|run| TextRun::new(*run, "가")).collect(), style_ref: None, format: ParagraphFormat::default(),
        });
        let blocks = vec![paragraph("p", &["new0", "a", "new1", "b", "new2"]), paragraph("q", &["new3"])];
        let document = FlowDocument { sections: vec![Section { id: "s".into(), setup: PageSetup::default(), blocks }], styles: Default::default() };
        let [a, b] = [50, 200].map(|ratio| CharShape { ratio: [ratio; 7], ..CharShape::default() });
        let mut shapes = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
        fill_char_shapes(&document, &mut shapes);
        assert_eq!(["new0", "new1", "new2", "new3"].map(|run| shapes[run]), [a, a, b, b]);
    }

    #[test]
    fn a_run_takes_the_class_of_the_first_of_hangul_hanja_and_latin_it_holds() {
        assert_eq!(language_class("A가"), 0);
        assert_eq!(language_class("漢A"), 2);
        assert_eq!(language_class("   "), 1);
    }
}
