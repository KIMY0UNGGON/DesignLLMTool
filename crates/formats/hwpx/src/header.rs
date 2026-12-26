//! Header model (`Contents/header.xml`): fonts, character and paragraph properties, named styles.
//!
//! Existing `hh:charPr` and `hh:paraPr` elements are never edited. A changed format is written as a
//! clone with a new id, and identical clones are reused. `hh:style` entries may be repointed to a
//! clone. Derived model values use the native grid: 1 HWPUNIT = 127 EMU (1/100 pt for font height).
use std::collections::BTreeMap;

use designllm_contracts::{ParagraphFormat, Style, TextBaseline, TextRun, TextShaping, EMU_PER_HWPUNIT, EMU_PER_PT};
pub use designllm_flow::line_spacing::hu_to_emu;
use designllm_flow::character_spacing::{CharShape, Spacings};
use designllm_flow::line_spacing::{model_percent, percent_line_pitch};
use roxmltree::Node;

use crate::lists::{branch_value, Head, Lists, PBullet, PLevel, PNumbering};
use crate::xmlx::{render_key, Overrides, Xml, NS_HC, NS_HH};

/// Language slots of the font table, in the order `hh:charPr/hh:fontRef` attributes use.
pub const LANGS: [&str; 7] = ["HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"];
/// `hh:fontRef` attribute names, parallel to [`LANGS`].
pub const FONT_REF_ATTRS: [&str; 7] = ["hangul", "latin", "hanja", "japanese", "other", "symbol", "user"];
/// `hh:spacing` attribute names (자간), parallel to [`LANGS`].
const SPACING_ATTRS: [&str; 7] = ["hangul", "latin", "hanja", "japanese", "other", "symbol", "user"];
/// Type information written on newly added `<hh:font>` entries.
pub(crate) const DEFAULT_TYPE_INFO: &str = r##"<hh:typeInfo familyType="FCAT_GOTHIC" weight="6" proportion="4" contrast="0" strokeVariation="1" armStyle="1" letterform="1" midline="1" xHeight="1"/>"##;

/// Converts EMU to HWPUNIT, rounding to nearest with ties away from zero (shared with the HWP engine).
pub use designllm_hwp::project::emu_to_hu;

pub fn is_el(node: Node<'_, '_>, ns: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().name() == local && node.tag_name().namespace() == Some(ns)
}

pub fn child_el<'a, 'i>(node: Node<'a, 'i>, ns: &str, local: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| is_el(*c, ns, local))
}

pub fn child_els<'a, 'i>(node: Node<'a, 'i>, ns: &str, local: &str) -> Vec<Node<'a, 'i>> {
    node.children().filter(|c| is_el(*c, ns, local)).collect()
}

pub fn descendant_els<'a, 'i>(node: Node<'a, 'i>, ns: &str, local: &str) -> Vec<Node<'a, 'i>> {
    node.descendants().filter(|c| is_el(*c, ns, local)).collect()
}

#[derive(Debug, Clone)]
pub struct FontList {
    pub lang: String,
    pub key: String,
    /// (id, face name) in document order.
    pub fonts: Vec<(u32, String)>,
}

/// An element of a character or paragraph shape (the shape itself first), with its attributes but the shape's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PElement {
    pub key: String,
    /// `case` or `default` inside an `hp:switch`, else empty.
    pub branch: &'static str,
    pub name: String,
    pub attrs: BTreeMap<String, String>,
}

fn elements_of(xml: &Xml<'_>, shape: Node<'_, '_>) -> Vec<PElement> {
    shape
        .descendants()
        .filter(|n| n.is_element())
        .map(|n| PElement {
            key: xml.key(n).unwrap_or_default().to_string(),
            branch: n
                .ancestors()
                .take_while(|a| *a != shape)
                .find_map(|a| match a.tag_name().name() {
                    "case" => Some("case"),
                    "default" => Some("default"),
                    _ => None,
                })
                .unwrap_or(""),
            name: n.tag_name().name().to_string(),
            attrs: n.attributes().filter(|a| a.namespace().is_none() && (n != shape || a.name() != "id")).map(|a| (a.name().to_string(), a.value().to_string())).collect(),
        })
        .collect()
}

/// The element of `list` in the place of `like`: the same name in the same branch, else the first of that name.
fn same_place<'a>(list: &'a [PElement], like: &PElement) -> Option<&'a PElement> {
    list.iter().find(|e| e.name == like.name && e.branch == like.branch).or_else(|| list.iter().find(|e| e.name == like.name))
}

/// Hangul's rule for a new style (docs/office/hangul-shape-model.md), attribute by attribute: a value of `own` that equals
/// the one of the old style's shape `from` becomes the new style's (`to`), any other is direct formatting and stays.
/// Returns the attributes in which the result differs from `to`, as `(element of to, attribute, value)`.
pub fn restyled_attributes<'t>(own: &[PElement], from: &[PElement], to: &'t [PElement]) -> Vec<(&'t PElement, String, String)> {
    let mut out = Vec::new();
    for e in to {
        let (Some(o), Some(f)) = (same_place(own, e), same_place(from, e)) else { continue };
        // The kind, value and unit of a line spacing are one value: a pitch of one kind says nothing in another.
        if e.name == "lineSpacing" && o.attrs != f.attrs {
            out.extend(o.attrs.iter().filter(|(name, value)| e.attrs.get(*name) != Some(*value)).map(|(name, value)| (e, name.clone(), value.clone())));
            continue;
        }
        for (name, value) in &o.attrs {
            if f.attrs.get(name) != Some(value) && e.attrs.get(name) != Some(value) {
                out.push((e, name.clone(), value.clone()));
            }
        }
    }
    out
}

/// `style` with every field that equals the old named style taken from the new one, field by field over the serialized
/// style. The other fields are the run's direct formatting and stay.
pub fn inherit(style: &Style, old: &Style, new: &Style) -> Option<Style> {
    use serde_json::{to_value, Map, Value};
    let (Value::Object(own), Value::Object(old), Value::Object(new)) = (to_value(style).ok()?, to_value(old).ok()?, to_value(new).ok()?) else {
        return None;
    };
    let mut out = Map::new();
    for key in own.keys().chain(old.keys()).chain(new.keys()) {
        let value = if own.get(key) == old.get(key) { new.get(key) } else { own.get(key) };
        if let Some(value) = value {
            out.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(Value::Object(out)).ok()
}

/// A paragraph's change from one paragraph style to another: the shapes of both.
#[derive(Clone, Copy)]
pub struct Restyle<'h> {
    pub header: &'h PHeader,
    pub from: &'h PStyle,
    pub to: &'h PStyle,
    /// The paragraph was given the style it already had, which drops its direct formatting (measured, `style/again-*`):
    /// its shapes are the style's.
    pub reset: bool,
}

impl<'h> Restyle<'h> {
    /// The character shape `own` takes: the new style's shape as the base, with what stays direct as overrides, and the
    /// style the run then has.
    pub fn char(&self, own: &PCharPr) -> Result<(PCharPr, Overrides, Style), String> {
        let shape = |id: u32| self.header.char_pr(id).ok_or_else(|| format!("missing charPr {id}"));
        let (from, to) = (shape(self.from.char_pr)?, shape(self.to.char_pr)?);
        if self.reset {
            return Ok((to.clone(), Overrides::default(), to.style.clone()));
        }
        let mut ov = Overrides::default();
        for (e, name, value) in restyled_attributes(&own.elements, &from.elements, &to.elements) {
            ov.set_attr(&e.key, &name, value);
        }
        let style = inherit(&own.style, &from.style, &to.style).ok_or("a run style cannot be compared")?;
        // Bold, italic and the scripts are elements of their own: `HeaderPlan::char_pr_for` adds or drops them.
        let mut base = to.clone();
        base.style = Style { bold: to.style.bold, italic: to.style.italic, baseline: to.style.baseline, ..style.clone() };
        if to.underline_key.is_none() { base.style.underline = to.style.underline; }
        if to.strike_key.is_none() { base.style.strikethrough = to.style.strikethrough; }
        Ok((base, ov, style))
    }

    /// The paragraph shape `own` takes: the new style's shape as the base, with what stays direct as overrides. The base
    /// carries the resulting format and line spacing.
    pub fn para(&self, own: &PParaPr) -> Result<(PParaPr, Overrides), String> {
        let shape = |id: u32| self.header.para_pr(id).ok_or_else(|| format!("missing paraPr {id}"));
        let (from, to) = (shape(self.from.para_pr)?, shape(self.to.para_pr)?);
        if self.reset {
            return Ok((to.clone(), Overrides::default()));
        }
        let mut ov = Overrides::default();
        let mut base = to.clone();
        for (e, name, value) in restyled_attributes(&own.elements, &from.elements, &to.elements) {
            if let Some(border) = base.border.as_mut().filter(|_| e.name == "border") {
                border.set(&name, &value);
            }
            ov.set_attr(&e.key, &name, value);
        }
        inherit_format(&mut base.format, &own.format, &from.format);
        if own.line != from.line {
            (base.line, base.uniform_line) = (own.line.clone(), own.uniform_line);
            base.format.line_spacing_percent = own.format.line_spacing_percent;
        }
        Ok((base, ov))
    }
}

pub fn inherit_format(format: &mut ParagraphFormat, own: &ParagraphFormat, from: &ParagraphFormat) {
    designllm_flow::hangul_lists::inherit_format(format, own, from);
    if own.left_indent != from.left_indent { format.left_indent = own.left_indent; }
    if own.right_indent != from.right_indent { format.right_indent = own.right_indent; }
}

#[derive(Debug, Clone)]
pub struct PCharPr {
    pub id: u32,
    pub key: String,
    pub bold_key: Option<String>,
    pub italic_key: Option<String>,
    pub underline_key: Option<String>,
    pub strike_key: Option<String>,
    pub super_key: Option<String>,
    pub sub_key: Option<String>,
    pub font_ref_key: Option<String>,
    pub elements: Vec<PElement>,
    /// Derived run style. Fields HWPX cannot store keep the model defaults. The letter spacing (자간) depends on the
    /// text of a run, so it is not here: a run gets it from `spacings` (`section.rs`).
    pub style: Style,
    /// Per-script faces for layout only. The editable font remains the Hangul face.
    pub faces: Option<Box<[String; 7]>>,
    pub use_kerning: bool,
    /// `hh:spacing` in percent of the font size, per language class (Hangul, Latin, Hanja, Japanese, other, symbol, user).
    pub spacings: Spacings,
    /// `hh:ratio`, `hh:relSz` and `hh:offset`.
    pub shape: CharShape,
}

/// Whether two run styles are the same character shape. The letter spacing is left out: it follows the text of a run
/// (see [`PCharPr::spacings`]), and a save keeps the spacing of the shape the run has.
pub fn same_shape(a: &Style, b: &Style) -> bool {
    let shaping = |style: &Style| style.shaping.map(|s| TextShaping { char_spacing_percent: None, ..s }).filter(|s| *s != TextShaping::default());
    let unspaced = |style: &Style| Style { letter_spacing: None, char_scale_x_milli: None, char_rel_size_percent: None, char_offset_percent: None, shaping: shaping(style), ..style.clone() };
    unspaced(a) == unspaced(b)
}

#[derive(Debug, Clone)]
pub struct PParaPr {
    pub id: u32,
    pub key: String,
    pub align_key: Option<String>,
    pub prev_keys: Vec<String>,
    pub next_keys: Vec<String>,
    pub intent_keys: Vec<String>,
    pub left_keys: Vec<String>,
    pub right_keys: Vec<String>,
    pub line_keys: Vec<String>,
    pub line: NativeLine,
    /// The compatibility branches agree on the native type and value.
    pub uniform_line: bool,
    /// Anchor of `hh:breakSetting`, which holds `pageBreakBefore` (None when the shape has no such element).
    pub break_key: Option<String>,
    pub elements: Vec<PElement>,
    /// Everything but the line pitch. `line_spacing` is 0 here: the pitch depends on the font size of
    /// each paragraph and is resolved by [`NativeLine::pitch`] when the paragraph is read.
    /// `line_spacing_percent` is the PERCENT value, except 100 (single spacing).
    /// `page_break_before` is the shape's own break (`hh:breakSetting/@pageBreakBefore`).
    pub format: ParagraphFormat,
    /// `breakNonLatinWord="BREAK_WORD"`: Korean text breaks at spaces only (the names are the wrong way round,
    /// docs/office/published/hangul-rules.md §9).
    pub keep_words: bool,
    /// None when the shape has no `hh:border`.
    pub border: Option<ParaBorder>,
}

/// Font height used when a paragraph has no run to take a size from: 10 pt.
pub(crate) const DEFAULT_FONT_SIZE: i64 = 10 * EMU_PER_PT;

/// Empty text runs produce no glyphs on reopen. With no glyphs the paragraph uses its base character shape.
pub(crate) fn paragraph_font_size(runs: &[TextRun], base: Option<i64>) -> i64 {
    runs.iter().filter(|r| !r.text.is_empty()).map(|r| r.style.font_size).max().or(base).unwrap_or(DEFAULT_FONT_SIZE)
}

/// The native kind and unscaled value. Different kinds can give exactly the same model pitch.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeLine {
    pub kind: String,
    pub value: i64,
}

impl NativeLine {
    pub fn from_format(format: &ParagraphFormat) -> Result<Self, String> {
        if let Some(percent) = format.line_spacing_percent {
            return Ok(Self { kind: "PERCENT".into(), value: i64::from(percent) });
        }
        let emu = format.line_spacing;
        if emu == 0 {
            return Ok(Self { kind: "PERCENT".into(), value: 100 });
        }
        if emu < 0 || emu % EMU_PER_HWPUNIT != 0 {
            return Err(format!("line spacing {emu} must be nonnegative and on the native grid"));
        }
        Ok(Self { kind: "FIXED".into(), value: emu / EMU_PER_HWPUNIT })
    }

    /// A new paragraph inherits the native rule. A zero fixed pitch projects to single spacing.
    pub fn inherited(&self) -> Self {
        if self.approximated() || (self.kind == "FIXED" && self.value > 0) {
            return self.clone();
        }
        Self { kind: "PERCENT".into(), value: self.percent().map(i64::from).unwrap_or(100) }
    }

    pub fn approximated(&self) -> bool {
        matches!(self.kind.as_str(), "AT_LEAST" | "BETWEEN_LINES")
    }

    pub fn percent(&self) -> Option<u32> {
        if self.kind == "PERCENT" { model_percent(self.value) } else { None }
    }

    /// Line pitch in EMU for a paragraph whose largest font is `max_size` EMU, in the flow model's
    /// convention (0 = single, more than 0 = exact pitch). PERCENT scales the font size with the rule
    /// the HWP adapter shares (`designllm_flow::line_spacing`): 100 percent is single spacing, the
    /// model's 0, so that a single paragraph written as 0 reads back as 0. FIXED is exact.
    /// BETWEEN_LINES (font height plus a gap) and AT_LEAST (a minimum over the font height) need the
    /// font's natural line height, which the model does not carry, so the font size stands in for it.
    /// The second element is true for those approximated types.
    pub fn pitch(&self, max_size: i64) -> (i64, bool) {
        let value = self.value.max(0);
        match self.kind.as_str() {
            "PERCENT" => (percent_line_pitch(max_size, value), false),
            "FIXED" => (value.saturating_mul(EMU_PER_HWPUNIT), false),
            "BETWEEN_LINES" => (max_size.saturating_add(value.saturating_mul(EMU_PER_HWPUNIT)), true),
            "AT_LEAST" => (value.saturating_mul(EMU_PER_HWPUNIT).max(max_size), true),
            _ => (0, true),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PStyle {
    pub id: u32,
    pub key: String,
    pub name: String,
    pub eng_name: String,
    /// A character style (`type="CHAR"`), which no paragraph can take.
    pub character: bool,
    pub para_pr: u32,
    pub char_pr: u32,
}

/// A line of an `hh:borderFill`: its type (`SOLID`, `DASH`, ...), width (EMU) and colour (`#RRGGBB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorderLine {
    pub kind: String,
    pub width: i64,
    pub color: String,
}

/// What an `hh:borderFill` draws around a paragraph or a cell. The gradients, pictures and hatches of its brush are not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BorderFill {
    /// Left, right, top and bottom. None for a side of the type `NONE`.
    pub sides: [Option<BorderLine>; 4],
    /// The `faceColor` (`#RRGGBB`) of a solid brush.
    pub face: Option<String>,
}

impl BorderFill {
    fn parse(node: Node<'_, '_>) -> Self {
        let side = |name: &str| {
            let line = child_el(node, NS_HH, name)?;
            let kind = line.attribute("type").filter(|kind| *kind != "NONE")?.to_string();
            let color = line.attribute("color").filter(|c| c.starts_with('#')).unwrap_or("#000000").to_string();
            Some(BorderLine { kind, width: crate::stories::line_width(line), color }).filter(|line| line.width > 0)
        };
        let brush = child_el(node, NS_HC, "fillBrush").and_then(|brush| child_el(brush, NS_HC, "winBrush"));
        let face = brush.and_then(|brush| brush.attribute("faceColor")).filter(|f| f.starts_with('#')).map(str::to_string);
        BorderFill { sides: ["leftBorder", "rightBorder", "topBorder", "bottomBorder"].map(side), face }
    }

    /// Whether it draws a line or a background.
    pub fn paints(&self) -> bool {
        self.face.is_some() || self.sides.iter().any(Option::is_some)
    }
}

/// The `hh:border` of a paragraph shape: the border fill around the paragraph and how it lies there (`crate::frames`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParaBorder {
    pub fill: u32,
    /// How far outside the paragraph the left, right, top and bottom sides lie (EMU).
    pub offsets: [i64; 4],
    /// The frame is one with that of a neighbour that connects too.
    pub connect: bool,
    /// The frame leaves out the paragraph's margins and the space around it.
    pub ignore_margin: bool,
}

impl ParaBorder {
    fn parse(node: Node<'_, '_>) -> Self {
        let mut border = ParaBorder::default();
        node.attributes().for_each(|a| border.set(a.name(), a.value()));
        border
    }

    fn set(&mut self, name: &str, value: &str) {
        let on = matches!(value, "1" | "true");
        let offset = || value.parse().map_or(0, hu_to_emu);
        match name {
            "borderFillIDRef" => self.fill = value.parse().unwrap_or(0),
            "offsetLeft" => self.offsets[0] = offset(),
            "offsetRight" => self.offsets[1] = offset(),
            "offsetTop" => self.offsets[2] = offset(),
            "offsetBottom" => self.offsets[3] = offset(),
            "connect" => self.connect = on,
            "ignoreMargin" => self.ignore_margin = on,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PHeader {
    pub fonts: Vec<FontList>,
    pub char_list_key: Option<String>,
    pub para_list_key: Option<String>,
    pub style_list_key: Option<String>,
    pub border_fill_ids: Vec<u32>,
    pub border_fills: BTreeMap<u32, BorderFill>,
    pub char_prs: Vec<PCharPr>,
    pub para_prs: Vec<PParaPr>,
    pub styles: Vec<PStyle>,
    pub numberings: Vec<PNumbering>,
    pub bullets: Vec<PBullet>,
    /// `hh:numberings` and `hh:bullets`.
    pub numbering_list_key: Option<String>,
    pub bullet_list_key: Option<String>,
    /// (list key, declared itemCnt, actual children) for every counted list.
    pub item_counts: Vec<(String, Option<usize>, usize)>,
}

impl PHeader {
    pub fn char_pr(&self, id: u32) -> Option<&PCharPr> {
        self.char_prs.iter().find(|c| c.id == id)
    }

    pub fn para_pr(&self, id: u32) -> Option<&PParaPr> {
        self.para_prs.iter().find(|p| p.id == id)
    }

    pub fn default_para(&self) -> Option<&PParaPr> {
        self.default_style().and_then(|s| self.para_pr(s.para_pr)).or(self.para_prs.first())
    }

    pub fn style_by_id(&self, id: u32) -> Option<&PStyle> {
        self.styles.iter().find(|s| s.id == id)
    }

    pub fn style_by_name(&self, name: &str) -> Option<&PStyle> {
        self.styles.iter().find(|s| s.name == name)
    }

    /// The style a paragraph without `styleIDRef` has.
    pub fn default_style(&self) -> Option<&PStyle> {
        self.style_by_id(0).or(self.styles.first())
    }

    /// The paragraph style that `name` names: a style name, else an English style name.
    pub fn paragraph_style(&self, name: &str) -> Option<&PStyle> {
        let styles = || self.styles.iter().filter(|s| !s.character);
        styles().find(|s| s.name == name).or_else(|| styles().find(|s| !s.eng_name.is_empty() && s.eng_name.eq_ignore_ascii_case(name)))
    }

    /// The change from style `old` (None = the default style) to `new`; None when it is the same style and the paragraph
    /// was not `reset` to it.
    pub fn restyle<'h>(&'h self, old: Option<&str>, new: Option<&str>, reset: bool) -> Option<Restyle<'h>> {
        let from = old.map_or_else(|| self.default_style(), |name| self.style_by_name(name))?;
        let to = new.map_or_else(|| self.default_style(), |name| self.style_by_name(name))?;
        (reset || from.id != to.id).then_some(Restyle { header: self, from, to, reset })
    }

    pub fn font_list(&self, lang: &str) -> Option<&FontList> {
        self.fonts.iter().find(|f| f.lang == lang)
    }

    /// Named style map for the flow model: style name -> style derived from its character shape.
    pub fn named_styles(&self) -> BTreeMap<String, Style> {
        let mut map = BTreeMap::new();
        for s in &self.styles {
            if let Some(cp) = self.char_pr(s.char_pr) {
                map.insert(s.name.clone(), cp.style.clone());
            }
        }
        map
    }

    /// The paragraph shape of a style is not checked: a character style (쪽 번호) has none, and files hold an arbitrary
    /// number there.
    pub fn validate_refs(&self) -> Result<(), String> {
        for s in &self.styles {
            if self.char_pr(s.char_pr).is_none() {
                return Err(format!("style {} refers to missing charPr {}", s.name, s.char_pr));
            }
        }
        Ok(())
    }
}

fn font_face_for(fonts: &[FontList], lang_index: usize, id: u32) -> String {
    fonts
        .iter()
        .find(|f| f.lang == LANGS[lang_index])
        .and_then(|f| f.fonts.iter().find(|(i, _)| *i == id))
        .map(|(_, face)| face.clone())
        .unwrap_or_default()
}

/// Parses the header model. Reference checks happen in [`PHeader::validate_refs`].
pub fn parse(xml: &Xml<'_>) -> Result<PHeader, String> {
    let root = xml.doc.root_element();
    if !is_el(root, NS_HH, "head") {
        return Err("header root is not hh:head".into());
    }
    let ref_list = child_el(root, NS_HH, "refList").ok_or("header has no hh:refList")?;
    let mut header = PHeader::default();

    if let Some(faces) = child_el(ref_list, NS_HH, "fontfaces") {
        header.item_counts.push((xml.key(faces).unwrap_or_default().to_string(), attr_count(faces, "itemCnt"), child_els(faces, NS_HH, "fontface").len()));
        for face in child_els(faces, NS_HH, "fontface") {
            let lang = face.attribute("lang").unwrap_or("").to_string();
            let mut fonts = Vec::new();
            for font in child_els(face, NS_HH, "font") {
                let id = xml.attr_u32(font, "id").ok_or("hh:font without id")?;
                fonts.push((id, font.attribute("face").unwrap_or("").to_string()));
            }
            header.fonts.push(FontList { lang, key: xml.key(face).unwrap_or_default().to_string(), fonts });
        }
    }
    let fonts_snapshot = header.fonts.clone();

    if let Some(list) = child_el(ref_list, NS_HH, "borderFills") {
        header.item_counts.push((xml.key(list).unwrap_or_default().to_string(), attr_count(list, "itemCnt"), child_els(list, NS_HH, "borderFill").len()));
        header.border_fill_ids = child_els(list, NS_HH, "borderFill").iter().filter_map(|n| xml.attr_u32(*n, "id")).collect();
        for node in child_els(list, NS_HH, "borderFill") {
            if let Some(id) = xml.attr_u32(node, "id") {
                header.border_fills.insert(id, BorderFill::parse(node));
            }
        }
    }

    if let Some(list) = child_el(ref_list, NS_HH, "charProperties") {
        let key = xml.key(list).unwrap_or_default().to_string();
        let items = child_els(list, NS_HH, "charPr");
        header.item_counts.push((key.clone(), attr_count(list, "itemCnt"), items.len()));
        header.char_list_key = Some(key);
        for node in items {
            header.char_prs.push(parse_char_pr(xml, node, &fonts_snapshot)?);
        }
    }

    if let Some(list) = child_el(ref_list, NS_HH, "paraProperties") {
        let key = xml.key(list).unwrap_or_default().to_string();
        let items = child_els(list, NS_HH, "paraPr");
        header.item_counts.push((key.clone(), attr_count(list, "itemCnt"), items.len()));
        header.para_list_key = Some(key);
        for node in items {
            header.para_prs.push(parse_para_pr(xml, node)?);
        }
    }

    if let Some(list) = child_el(ref_list, NS_HH, "styles") {
        let key = xml.key(list).unwrap_or_default().to_string();
        let items = child_els(list, NS_HH, "style");
        header.item_counts.push((key.clone(), attr_count(list, "itemCnt"), items.len()));
        header.style_list_key = Some(key);
        for node in items {
            header.styles.push(PStyle {
                id: xml.attr_u32(node, "id").ok_or("hh:style without id")?,
                key: xml.key(node).unwrap_or_default().to_string(),
                name: node.attribute("name").unwrap_or("").to_string(),
                eng_name: node.attribute("engName").unwrap_or("").to_string(),
                character: node.attribute("type") == Some("CHAR"),
                para_pr: xml.attr_u32(node, "paraPrIDRef").unwrap_or(0),
                char_pr: xml.attr_u32(node, "charPrIDRef").unwrap_or(0),
            });
        }
    }
    if let Some(list) = child_el(ref_list, NS_HH, "numberings") {
        header.numbering_list_key = xml.key(list).map(str::to_string);
        for node in child_els(list, NS_HH, "numbering") {
            let levels = child_els(node, NS_HH, "paraHead").into_iter().map(|n| PLevel {
                start: xml.attr_u32(n, "start").unwrap_or(1),
                shape: n.attribute("numFormat").unwrap_or("DIGIT").to_string(),
                text: n.text().unwrap_or("").to_string(),
                char_pr: xml.attr_u32(n, "charPrIDRef").unwrap_or(u32::MAX),
            });
            header.numberings.push(PNumbering { id: xml.attr_u32(node, "id").unwrap_or(0), levels: levels.collect() });
        }
    }
    if let Some(list) = child_el(ref_list, NS_HH, "bullets") {
        header.bullet_list_key = xml.key(list).map(str::to_string);
        for node in child_els(list, NS_HH, "bullet") {
            header.bullets.push(PBullet {
                id: xml.attr_u32(node, "id").unwrap_or(0),
                ch: node.attribute("char").and_then(|c| c.chars().next()),
                image: matches!(node.attribute("useImage"), Some("1" | "true")),
                char_pr: child_el(node, NS_HH, "paraHead").and_then(|n| xml.attr_u32(n, "charPrIDRef")).unwrap_or(u32::MAX),
            });
        }
    }
    let lists: Vec<_> = header.para_prs.iter().map(|shape| Lists::default().model(&header, &Head::of(shape))).collect();
    for (shape, list) in header.para_prs.iter_mut().zip(lists) {
        shape.format.list = list;
    }
    for (name, child) in [("tabProperties", "tabPr"), ("numberings", "numbering"), ("bullets", "bullet")] {
        if let Some(list) = child_el(ref_list, NS_HH, name) {
            header.item_counts.push((xml.key(list).unwrap_or_default().to_string(), attr_count(list, "itemCnt"), child_els(list, NS_HH, child).len()));
        }
    }
    header.validate_refs()?;
    Ok(header)
}

fn attr_count(node: Node<'_, '_>, name: &str) -> Option<usize> {
    node.attribute(name)?.trim().parse().ok()
}

fn parse_char_pr(xml: &Xml<'_>, node: Node<'_, '_>, fonts: &[FontList]) -> Result<PCharPr, String> {
    let id = xml.attr_u32(node, "id").ok_or("hh:charPr without id")?;
    let height = xml.attr_i64(node, "height").unwrap_or(1000);
    let text_color = node.attribute("textColor").unwrap_or("#000000").to_string();
    let mut font_ids = [0u32; 7];
    let font_ref = child_el(node, NS_HH, "fontRef");
    if let Some(f) = font_ref {
        for (i, attr) in FONT_REF_ATTRS.iter().enumerate() {
            font_ids[i] = xml.attr_u32(f, attr).unwrap_or(0);
        }
    }
    let bold = child_el(node, NS_HH, "bold").and_then(|n| xml.key(n).map(str::to_string));
    let italic = child_el(node, NS_HH, "italic").and_then(|n| xml.key(n).map(str::to_string));
    // An underline is on when its type is not NONE, a strikethrough when its shape is a line: not NONE and not 3D, which
    // Hangul writes for a shape without a strikethrough.
    let underline_node = child_el(node, NS_HH, "underline");
    let underline = underline_node.and_then(|n| xml.key(n).map(str::to_string));
    let underlined = underline_node.and_then(|n| n.attribute("type")).is_some_and(|kind| kind != "NONE");
    let strike_node = child_el(node, NS_HH, "strikeout");
    let strike = strike_node.and_then(|n| xml.key(n).map(str::to_string));
    let struck = strike_node.and_then(|n| n.attribute("shape")).is_some_and(|shape| !matches!(shape, "NONE" | "3D"));
    let keyed = |name: &str| child_el(node, NS_HH, name).and_then(|n| xml.key(n).map(str::to_string));
    let (superscript, subscript) = (keyed("supscript"), keyed("subscript"));
    let faces: [String; 7] = std::array::from_fn(|i| font_face_for(fonts, i, font_ids[i]));
    let face = faces[0].clone();
    let faces = faces.iter().any(|f| !f.is_empty() && *f != face).then(|| Box::new(faces));
    // `hh:spacing` holds the letter spacing of each language class in percent; an attribute that is missing is 0.
    let by_class = |name: &str, default: i64| {
        let element = child_el(node, NS_HH, name);
        SPACING_ATTRS.map(|attr| element.and_then(|element| xml.attr_i64(element, attr)).unwrap_or(default))
    };
    let spacings: Spacings = by_class("spacing", 0);
    // Hangul takes a ratio of 50 to 200, a size of 10 to 250 and an offset of -100 to 100 percent.
    let positive = |values: [i64; 7]| values.map(|value| if value <= 0 { 100 } else { value });
    let shape = CharShape { ratio: positive(by_class("ratio", 100)), size: positive(by_class("relSz", 100)), offset: by_class("offset", 0) };
    let style = Style {
        font_family: face,
        font_size: hu_to_emu(height),
        color: text_color,
        bold: bold.is_some(),
        italic: italic.is_some(),
        underline: underlined.then_some(true),
        strikethrough: struck.then_some(true),
        baseline: match (&superscript, &subscript) {
            (Some(_), _) => Some(TextBaseline::Superscript),
            (None, Some(_)) => Some(TextBaseline::Subscript),
            (None, None) => None,
        },
        ..Style::default()
    };
    Ok(PCharPr {
        id,
        key: xml.key(node).unwrap_or_default().to_string(),
        bold_key: bold,
        italic_key: italic,
        underline_key: underline,
        strike_key: strike,
        super_key: superscript,
        sub_key: subscript,
        font_ref_key: font_ref.and_then(|n| xml.key(n).map(str::to_string)),
        elements: elements_of(xml, node),
        style,
        faces,
        use_kerning: crate::section::flag_on(node.attribute("useKerning")),
        spacings,
        shape,
    })
}

fn parse_para_pr(xml: &Xml<'_>, node: Node<'_, '_>) -> Result<PParaPr, String> {
    let id = xml.attr_u32(node, "id").ok_or("hh:paraPr without id")?;
    let align_node = child_el(node, NS_HH, "align");
    let align_raw = align_node.and_then(|a| a.attribute("horizontal")).unwrap_or("JUSTIFY");
    let align = align_raw.to_ascii_lowercase();
    let prev_nodes = descendant_els(node, NS_HC, "prev");
    let next_nodes = descendant_els(node, NS_HC, "next");
    let intent_nodes = descendant_els(node, NS_HC, "intent");
    let left_nodes = descendant_els(node, NS_HC, "left");
    let right_nodes = descendant_els(node, NS_HC, "right");
    let line_nodes = descendant_els(node, NS_HH, "lineSpacing");
    let value_of = |n: &Node<'_, '_>| xml.attr_i64(*n, "value").unwrap_or(0);
    let line_type = line_nodes.first().and_then(|n| n.attribute("type")).unwrap_or("PERCENT").to_string();
    let line_value = line_nodes.first().and_then(|n| xml.attr_i64(*n, "value")).unwrap_or(if line_type == "PERCENT" { 160 } else { 0 });
    let line = NativeLine { kind: line_type, value: line_value };
    let break_node = child_el(node, NS_HH, "breakSetting");
    let format = ParagraphFormat {
        align,
        space_before: prev_nodes.first().map(|n| hu_to_emu(value_of(n))).unwrap_or(0),
        space_after: next_nodes.first().map(|n| hu_to_emu(value_of(n))).unwrap_or(0),
        left_indent: left_nodes.first().map(|n| hu_to_emu(value_of(n))).unwrap_or(0),
        right_indent: right_nodes.first().map(|n| hu_to_emu(value_of(n))).unwrap_or(0),
        indent: intent_nodes.first().map(|n| hu_to_emu(value_of(n))).unwrap_or(0),
        page_break_before: matches!(break_node.and_then(|n| n.attribute("pageBreakBefore")), Some("1" | "true")),
        line_spacing_percent: line.percent(),
        ..ParagraphFormat::default()
    };
    let key_of = |v: &[Node<'_, '_>]| -> Vec<String> { v.iter().filter_map(|n| xml.key(*n).map(str::to_string)).collect() };
    Ok(PParaPr {
        id,
        key: xml.key(node).unwrap_or_default().to_string(),
        align_key: align_node.and_then(|a| xml.key(a).map(str::to_string)),
        prev_keys: key_of(&prev_nodes),
        next_keys: key_of(&next_nodes),
        intent_keys: key_of(&intent_nodes),
        left_keys: key_of(&left_nodes),
        right_keys: key_of(&right_nodes),
        line_keys: key_of(&line_nodes),
        uniform_line: line_nodes.iter().all(|n| n.attribute("type") == Some(line.kind.as_str()) && xml.attr_i64(*n, "value") == Some(line.value)),
        line,
        break_key: break_node.and_then(|n| xml.key(n).map(str::to_string)),
        elements: elements_of(xml, node),
        format,
        keep_words: break_node.and_then(|n| n.attribute("breakNonLatinWord")) == Some("BREAK_WORD"),
        border: child_el(node, NS_HH, "border").map(ParaBorder::parse),
    })
}

/// Allowed paragraph alignment names in the model and their HWPX spellings.
pub fn align_is_supported(align: &str) -> bool {
    matches!(align, "left" | "right" | "center" | "justify" | "distribute" | "distribute_space")
}

/// Plans header additions and checks each addition against existing properties.
pub struct HeaderPlan {
    pub ov: Overrides,
    char_norm: Vec<(String, u32)>,
    para_norm: Vec<(String, u32)>,
    char_added: Vec<(u32, Vec<u8>)>,
    para_added: Vec<(u32, Vec<u8>)>,
    font_added: [Vec<(u32, String)>; 7],
    char_next: u32,
    para_next: u32,
    font_next: [u32; 7],
    style_refs: BTreeMap<String, u32>,
    /// New `hh:numbering` and `hh:bullet` elements (`Lists::definitions`).
    pub lists: (Vec<String>, Vec<String>),
}

impl HeaderPlan {
    pub fn new(xml: &Xml<'_>, h: &PHeader) -> Result<Self, String> {
        let mut char_norm = Vec::new();
        for cp in &h.char_prs {
            char_norm.push((normal_form(xml, &cp.key, &Overrides::default())?, cp.id));
        }
        let mut para_norm = Vec::new();
        for pp in &h.para_prs {
            para_norm.push((normal_form(xml, &pp.key, &Overrides::default())?, pp.id));
        }
        let mut font_next = [0u32; 7];
        for (i, lang) in LANGS.iter().enumerate() {
            let max = h.font_list(lang).and_then(|f| f.fonts.iter().map(|(id, _)| *id).max());
            font_next[i] = max.map(|m| m + 1).unwrap_or(0);
        }
        Ok(HeaderPlan {
            ov: Overrides::default(),
            char_norm,
            para_norm,
            char_added: Vec::new(),
            para_added: Vec::new(),
            font_added: Default::default(),
            char_next: h.char_prs.iter().map(|c| c.id).max().map(|m| m + 1).unwrap_or(0),
            para_next: h.para_prs.iter().map(|p| p.id).max().map(|m| m + 1).unwrap_or(0),
            font_next,
            style_refs: BTreeMap::new(),
            lists: Default::default(),
        })
    }

    pub fn has_changes(&self) -> bool {
        !self.char_added.is_empty()
            || !self.para_added.is_empty()
            || self.font_added.iter().any(|f| !f.is_empty())
            || !self.style_refs.is_empty()
            || !self.lists.0.is_empty()
            || !self.lists.1.is_empty()
    }

    /// Font ids for a face name in all seven language slots, adding the face where missing.
    pub fn font_ids_for(&mut self, h: &PHeader, face: &str) -> Result<[u32; 7], String> {
        let mut ids = [0u32; 7];
        for (i, lang) in LANGS.iter().enumerate() {
            let list = h.font_list(lang).ok_or_else(|| format!("header has no {lang} font list"))?;
            if let Some((id, _)) = list.fonts.iter().find(|(_, f)| f.as_str() == face) {
                ids[i] = *id;
            } else if let Some((id, _)) = self.font_added[i].iter().find(|(_, f)| f.as_str() == face) {
                ids[i] = *id;
            } else {
                let id = self.font_next[i];
                self.font_next[i] += 1;
                self.font_added[i].push((id, face.to_string()));
                ids[i] = id;
            }
        }
        Ok(ids)
    }

    /// Set all seven slots, preserving the native child and any unrelated attributes.
    pub fn set_metrics(xml: &Xml<'_>, base: &PCharPr, ov: &mut Overrides, edit: designllm_flow::character_spacing::RangeMetrics) -> Result<(), String> {
        let parent = xml.node(&base.key).ok_or("missing charPr")?;
        let axes = [("ratio", edit.ratio, 50..=200), ("spacing", edit.spacing, -50..=50),
            ("relSz", edit.rel_size, 10..=250), ("offset", edit.offset, -100..=100)];
        for (index, (name, percent, limits)) in axes.iter().cloned().enumerate() {
            let Some(percent) = percent else { continue };
            if !limits.contains(&percent) { return Err(format!("invalid charPr {name} {percent}")); }
            if let Some(key) = child_el(parent, NS_HH, name).and_then(|n| xml.key(n)) {
                for attr in SPACING_ATTRS { ov.set_attr(key, attr, percent.to_string()); }
            } else {
                let attrs: String = SPACING_ATTRS.iter().map(|attr| format!(r#" {attr}="{percent}""#)).collect();
                let next = parent.children().filter(|n| n.is_element()).find(|n| {
                    !is_el(*n, NS_HH, "fontRef") && !axes[..index].iter().any(|(prior, ..)| is_el(*n, NS_HH, prior))
                });
                insert_child(ov, next.and_then(|n| xml.key(n)), &base.key, &format!("<hh:{name}{attrs}/>"));
            }
        }
        Ok(())
    }

    /// Id of a character shape for `style`, reusing the base when it already matches.
    pub fn char_pr_for(&mut self, xml: &Xml<'_>, h: &PHeader, base: &PCharPr, style: &Style) -> Result<u32, String> {
        self.char_pr_from(xml, h, base, Overrides::default(), style)
    }

    /// [`Self::char_pr_for`] for a base with the changes `ov`, which `base.style` includes (`Restyle::char`).
    pub fn char_pr_from(&mut self, xml: &Xml<'_>, h: &PHeader, base: &PCharPr, mut ov: Overrides, style: &Style) -> Result<u32, String> {
        if same_shape(&base.style, style) {
            return if ov.is_empty() { Ok(base.id) } else { self.intern(xml, &base.key, ov, 'c') };
        }
        if style.font_family != base.style.font_family {
            let ids = self.font_ids_for(h, &style.font_family)?;
            let fr = base.font_ref_key.clone().ok_or("charPr without fontRef cannot change font")?;
            for (i, attr) in FONT_REF_ATTRS.iter().enumerate() {
                ov.set_attr(&fr, attr, ids[i].to_string());
            }
        }
        if style.font_size % EMU_PER_HWPUNIT != 0 {
            return Err(format!("font size {} is not on the native grid", style.font_size));
        }
        ov.set_attr(&base.key, "height", emu_to_hu(style.font_size).to_string());
        ov.set_attr(&base.key, "textColor", style.color.clone());
        let next = base.underline_key.as_deref().or(base.strike_key.as_deref());
        toggle_child(&mut ov, base.bold_key.as_deref(), style.bold, next, "bold", base.key.as_str());
        toggle_child(&mut ov, base.italic_key.as_deref(), style.italic, next, "italic", base.key.as_str());
        if (style.underline == Some(true)) != (base.style.underline == Some(true)) {
            // Hangul draws and writes 밑줄 as a solid line below the text; the color and the shape stay as they are.
            match &base.underline_key {
                Some(key) => ov.set_attr(key, "type", if style.underline == Some(true) { "BOTTOM" } else { "NONE" }),
                None => insert_child(&mut ov, base.strike_key.as_deref(), &base.key, r##"<hh:underline type="BOTTOM" shape="SOLID" color="#000000"/>"##),
            }
        }
        if (style.strikethrough == Some(true)) != (base.style.strikethrough == Some(true)) {
            match &base.strike_key {
                Some(key) => ov.set_attr(key, "shape", if style.strikethrough == Some(true) { "SOLID" } else { "NONE" }),
                None => insert_child(&mut ov, None, &base.key, r##"<hh:strikeout shape="SOLID" color="#000000"/>"##),
            }
        }
        // `supscript` and `subscript` are the last children of a character shape, and at most one of them is on.
        toggle_child(&mut ov, base.super_key.as_deref(), style.baseline == Some(TextBaseline::Superscript), None, "supscript", base.key.as_str());
        toggle_child(&mut ov, base.sub_key.as_deref(), style.baseline == Some(TextBaseline::Subscript), None, "subscript", base.key.as_str());
        self.intern(xml, &base.key, ov, 'c')
    }

    /// Reuse a shape only when its native line spacing also matches.
    pub fn para_pr_for(&mut self, xml: &Xml<'_>, base: &PParaPr, format: &ParagraphFormat, line: Option<&NativeLine>) -> Result<u32, String> {
        self.para_pr_from(xml, base, Overrides::default(), format, line)
    }

    /// [`Self::para_pr_for`] for a base with the changes `ov`, which `base.format` and `base.line` include (`Restyle::para`).
    pub fn para_pr_from(&mut self, xml: &Xml<'_>, base: &PParaPr, mut ov: Overrides, format: &ParagraphFormat, line: Option<&NativeLine>) -> Result<u32, String> {
        let b = &base.format;
        let line_edit = line.filter(|l| base.line != **l || !base.uniform_line);
        // The shape's own break stays on for every paragraph that uses it, so a paragraph that must not start
        // a page gets a clone without it. A break the paragraph sets itself (`pageBreak`) needs no clone.
        let break_cleared = b.page_break_before && !format.page_break_before;
        if !break_cleared && b.align == format.align && b.space_before == format.space_before && b.space_after == format.space_after && b.indent == format.indent
            && b.left_indent == format.left_indent && b.right_indent == format.right_indent && line_edit.is_none() {
            return if ov.is_empty() { Ok(base.id) } else { self.intern(xml, &base.key, ov, 'p') };
        }
        if !align_is_supported(&format.align) {
            return Err(format!("alignment {} is not supported by HWPX", format.align));
        }
        if b.align != format.align {
            let key = base.align_key.clone().ok_or("paraPr without hh:align")?;
            ov.set_attr(&key, "horizontal", format.align.to_ascii_uppercase());
        }
        for (what, element, old, new, keys) in [
            ("space before", "hc:prev", b.space_before, format.space_before, &base.prev_keys),
            ("space after", "hc:next", b.space_after, format.space_after, &base.next_keys),
            ("left margin", "hc:left", b.left_indent, format.left_indent, &base.left_keys),
            ("right margin", "hc:right", b.right_indent, format.right_indent, &base.right_keys),
            ("indent", "hc:intent", b.indent, format.indent, &base.intent_keys),
        ] {
            if old != new {
                // A shape without the element cannot take the value, so the edit is refused, not dropped.
                if keys.is_empty() {
                    return Err(format!("paraPr without {element} cannot change its {what}"));
                }
                if new % EMU_PER_HWPUNIT != 0 {
                    return Err(format!("paragraph spacing {new} is not on the native grid"));
                }
                for key in keys {
                    let branch = base.elements.iter().find(|e| e.key == *key).map_or("", |e| e.branch);
                    ov.set_attr(key, "value", branch_value(base, branch, emu_to_hu(new)).to_string());
                }
            }
        }
        if let Some(line) = line_edit {
            if base.line_keys.is_empty() {
                return Err("paraPr without hh:lineSpacing cannot change its line spacing".into());
            }
            for key in &base.line_keys {
                ov.set_attr(key, "type", &line.kind);
                ov.set_attr(key, "value", line.value.to_string());
            }
        }
        if break_cleared {
            let key = base.break_key.clone().ok_or("paraPr with a page break and no hh:breakSetting cannot clear it")?;
            ov.set_attr(&key, "pageBreakBefore", "0");
        }
        self.intern(xml, &base.key, ov, 'p')
    }

    pub fn set_style_char_pr(&mut self, style: &PStyle, char_pr: u32) {
        if style.char_pr != char_pr {
            self.style_refs.insert(style.key.clone(), char_pr);
        }
    }

    /// Renders the candidate, reuses an identical existing or planned clone, or plans a new one.
    fn intern(&mut self, xml: &Xml<'_>, key: &str, ov: Overrides, kind: char) -> Result<u32, String> {
        let norm = normal_form(xml, key, &ov)?;
        let (norm_list, next, added) = match kind {
            'c' => (&mut self.char_norm, &mut self.char_next, &mut self.char_added),
            _ => (&mut self.para_norm, &mut self.para_next, &mut self.para_added),
        };
        if let Some((_, id)) = norm_list.iter().find(|(n, _)| *n == norm) {
            return Ok(*id);
        }
        let id = *next;
        *next += 1;
        let mut with_id = ov;
        with_id.set_attr(key, "id", id.to_string());
        let bytes = render_key(xml, key, &with_id)?;
        added.push((id, bytes));
        norm_list.push((norm, id));
        Ok(id)
    }

    /// Final overrides for the header part. Takes the planned overrides out of the plan.
    pub fn finish(&mut self, xml: &Xml<'_>, h: &PHeader) -> Result<Overrides, String> {
        let mut ov = std::mem::take(&mut self.ov);
        if !self.char_added.is_empty() {
            let list = h.char_list_key.clone().ok_or("header has no charProperties list")?;
            let count = h.char_prs.len() + self.char_added.len();
            ov.append.insert(list.clone(), self.char_added.iter().map(|(_, b)| b.clone()).collect());
            ov.set_attr(&list, "itemCnt", count.to_string());
        }
        if !self.para_added.is_empty() {
            let list = h.para_list_key.clone().ok_or("header has no paraProperties list")?;
            let count = h.para_prs.len() + self.para_added.len();
            ov.append.insert(list.clone(), self.para_added.iter().map(|(_, b)| b.clone()).collect());
            ov.set_attr(&list, "itemCnt", count.to_string());
        }
        for (i, lang) in LANGS.iter().enumerate() {
            if self.font_added[i].is_empty() {
                continue;
            }
            let list = h.font_list(lang).ok_or_else(|| format!("header has no {lang} font list"))?;
            let existing = list.fonts.len();
            let bytes: Vec<Vec<u8>> = self.font_added[i]
                .iter()
                .map(|(id, face)| {
                    Ok(format!(
                        "<hh:font id=\"{id}\" face=\"{}\" type=\"TTF\" isEmbedded=\"0\">{DEFAULT_TYPE_INFO}</hh:font>",
                        crate::xmlx::esc_attr(face)?
                    )
                    .into_bytes())
                })
                .collect::<Result<_, String>>()?;
            ov.append.insert(list.key.clone(), bytes);
            ov.set_attr(&list.key, "fontCnt", (existing + self.font_added[i].len()).to_string());
        }
        // The lists stand in this order before the paragraph shapes.
        for (name, key, count, items) in [
            ("numberings", &h.numbering_list_key, h.numberings.len(), &self.lists.0),
            ("bullets", &h.bullet_list_key, h.bullets.len(), &self.lists.1),
        ] {
            if items.is_empty() {
                continue;
            }
            let total = count + items.len();
            match key {
                Some(key) => {
                    ov.append.insert(key.clone(), items.iter().map(|item| item.clone().into_bytes()).collect());
                    ov.set_attr(key, "itemCnt", total.to_string());
                }
                None => {
                    let next = h.bullet_list_key.as_ref().filter(|_| name == "numberings").or(h.para_list_key.as_ref()).ok_or("header has no paraProperties list")?;
                    ov.before.entry(next.clone()).or_default().push(format!("<hh:{name} itemCnt=\"{total}\">{}</hh:{name}>", items.concat()).into_bytes());
                }
            }
        }
        for (style_key, char_pr) in &self.style_refs {
            ov.set_attr(style_key, "charPrIDRef", char_pr.to_string());
        }
        let _ = xml;
        Ok(ov)
    }

}

/// Clone-comparison form: the element rendered with its `id` attribute fixed to a placeholder.
fn normal_form(xml: &Xml<'_>, key: &str, ov: &Overrides) -> Result<String, String> {
    let mut with_id = ov.clone();
    with_id.set_attr(key, "id", "@");
    let bytes = render_key(xml, key, &with_id)?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Adds a child element before the child `next`, or as the last child of `parent`.
fn insert_child(ov: &mut Overrides, next: Option<&str>, parent: &str, element: &str) {
    let element = element.as_bytes().to_vec();
    match next {
        Some(next) => ov.before.entry(next.to_string()).or_default().push(element),
        None => ov.append.entry(parent.to_string()).or_default().push(element),
    }
}

fn toggle_child(ov: &mut Overrides, child: Option<&str>, want: bool, underline: Option<&str>, name: &str, parent: &str) {
    match (child, want) {
        (Some(key), false) => {
            ov.drop.insert(key.to_string());
        }
        (None, true) => {
            insert_child(ov, underline, parent, &format!("<hh:{name}/>"));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
    use crate::xmlx::render_part;

    /// The header of a blank package. With `decorated`, its only character shape is underlined and struck through.
    fn header_text(decorated: bool) -> String {
        let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
        let pkg = crate::package::open(&blank).expect("package");
        let text = String::from_utf8(pkg.part(crate::package::HEADER).expect("header").to_vec()).expect("utf-8");
        if !decorated {
            return text;
        }
        text.replacen("<hh:underline type=\"NONE\"", "<hh:underline type=\"BOTTOM\"", 1)
            .replacen("<hh:strikeout shape=\"NONE\"", "<hh:strikeout shape=\"SOLID\"", 1)
    }

    /// Derives a character shape from charPr 0 of `text` with `style`, saves the header and reads it back.
    fn derived_shape(text: &str, style: Style) -> (PHeader, u32) {
        let xml = Xml::parse(text).expect("xml");
        let h = parse(&xml).expect("header");
        let base = h.char_pr(0).expect("charPr 0").clone();
        let mut plan = HeaderPlan::new(&xml, &h).expect("plan");
        let id = plan.char_pr_for(&xml, &h, &base, &style).expect("char pr");
        let ov = plan.finish(&xml, &h).expect("finish");
        let saved = String::from_utf8(render_part(&xml, &ov).expect("render")).expect("utf-8");
        let saved_xml = Xml::parse(&saved).expect("saved xml");
        (parse(&saved_xml).expect("saved header"), id)
    }

    #[test]
    fn underline_and_strikethrough_are_read_from_the_character_shape() {
        let text = header_text(true);
        let xml = Xml::parse(&text).expect("xml");
        let h = parse(&xml).expect("header");
        let shape = &h.char_pr(0).expect("charPr 0").style;
        assert_eq!((shape.underline, shape.strikethrough), (Some(true), Some(true)));
        let text = header_text(false);
        let xml = Xml::parse(&text).expect("xml");
        let h = parse(&xml).expect("header");
        let shape = &h.char_pr(0).expect("charPr 0").style;
        assert_eq!((shape.underline, shape.strikethrough), (None, None));
    }

    #[test]
    fn a_derived_shape_writes_underline_and_strikethrough() {
        let text = header_text(false);
        let xml = Xml::parse(&text).expect("xml");
        let base_style = parse(&xml).expect("header").char_pr(0).expect("charPr 0").style.clone();
        let style = Style { underline: Some(true), strikethrough: Some(true), ..base_style };
        let (saved, id) = derived_shape(&text, style);
        let shape = &saved.char_pr(id).expect("new shape").style;
        assert_eq!((shape.underline, shape.strikethrough), (Some(true), Some(true)));
        assert_eq!(saved.char_pr(0).expect("charPr 0").style.underline, None);
    }

    #[test]
    fn a_derived_shape_without_them_clears_the_base_underline_and_strikethrough() {
        let text = header_text(true);
        let xml = Xml::parse(&text).expect("xml");
        let base_style = parse(&xml).expect("header").char_pr(0).expect("charPr 0").style.clone();
        let style = Style { underline: None, strikethrough: None, ..base_style };
        let (saved, id) = derived_shape(&text, style);
        let shape = &saved.char_pr(id).expect("new shape").style;
        assert_eq!((shape.underline, shape.strikethrough), (None, None));
        assert_eq!(saved.char_pr(0).expect("charPr 0").style.underline, Some(true));
    }

    /// Superscript and subscript exclude each other, and a shape without any decoration element takes all of them in
    /// the order Hangul writes (underline, strikeout, ..., supscript).
    #[test]
    fn a_derived_shape_writes_and_clears_superscript_and_subscript() {
        let text = header_text(false);
        let style_of = |text: &str, id: u32| parse(&Xml::parse(text).expect("xml")).expect("header").char_pr(id).expect("charPr").style.clone();
        let raised = Style { baseline: Some(TextBaseline::Superscript), ..style_of(&text, 0) };
        let (saved, id) = derived_shape(&text, raised);
        assert_eq!(saved.char_pr(id).expect("new shape").style.baseline, Some(TextBaseline::Superscript));
        let raised_text = text.replacen("</hh:charPr>", "<hh:supscript/></hh:charPr>", 1);
        for want in [Some(TextBaseline::Subscript), None] {
            let (saved, id) = derived_shape(&raised_text, Style { baseline: want, ..style_of(&raised_text, 0) });
            let shape = saved.char_pr(id).expect("new shape");
            assert_eq!((shape.style.baseline, shape.super_key.is_some()), (want, false));
        }
    }

    #[test]
    fn a_shape_without_decoration_elements_takes_them() {
        let text = header_text(false);
        let start = text.find("<hh:underline ").expect("underline");
        let strike = text.find("<hh:strikeout ").expect("strikeout");
        let end = strike + text[strike..].find("/>").expect("end") + 2;
        let bare = format!("{}{}", &text[..start], &text[end..]);
        let base = parse(&Xml::parse(&bare).expect("xml")).expect("header").char_pr(0).expect("charPr 0").style.clone();
        let want = Style { bold: true, underline: Some(true), strikethrough: Some(true), baseline: Some(TextBaseline::Subscript), ..base };
        let (saved, id) = derived_shape(&bare, want.clone());
        assert_eq!(saved.char_pr(id).expect("new shape").style, want);
    }
}
