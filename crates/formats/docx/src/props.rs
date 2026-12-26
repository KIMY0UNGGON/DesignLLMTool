//! Direct run and paragraph properties: parse from `w:rPr`/`w:pPr`, and rewrite the modelled
//! children while keeping every other child verbatim and in OOXML schema order.

use std::collections::BTreeSet;

use designllm_contracts::{DltResult, LineRule, ParagraphFormat, Style};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

use crate::theme::Theme;
use crate::tree::{self, is_w, w_attr, Part};
use crate::units;

/// Modelled run properties. `None` means "not specified directly by this element".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunProps {
    /// The first named slot of `w:rFonts` (ascii, hAnsi, eastAsia, cs): the ascii face when it is named.
    pub font_family: Option<String>,
    /// `font_family` comes from a slot other than ascii (a `w:rFonts` without an ascii face). Word fills each slot from the
    /// nearest level that names it, so such a level leaves the Latin face of ASCII text and of an empty paragraph's mark to the
    /// levels below; its face is used only when no level names ascii (record 311, `mark_slot_cases.py` 3/3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub font_family_not_ascii: bool,
    /// The `w:hAnsi` slot alone (theme reference resolved): Word's face for Latin characters outside ASCII such as U+00A0
    /// (OI 2.1.88; record 311, `mark_slot_cases.py` round 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hansi_font: Option<String>,
    /// The `w:eastAsia` slot (theme reference resolved): the face of Hangul and CJK glyphs (`Style.east_asia_family`).
    #[serde(default)]
    pub east_asia_font: Option<String>,
    pub font_size: Option<i64>,
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    /// `w:vertAlign`: a superscript or subscript run (`Style.baseline`). `None` is on the baseline.
    pub baseline: Option<designllm_contracts::TextBaseline>,
    /// `w:vertAlign w:val="baseline"`: the run is on the baseline whatever its styles say (Word 16, word-vertalign-model.md, `mix/style`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub baseline_off: bool,
    /// `w:position` in EMU (half-points times 6350): the raise above the baseline; negative lowers (`Style.position`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    /// `w:u`: underline. `Some(false)` is an explicit `w:val="none"`. Another style of underline (double, dotted) reads as
    /// `Some(true)`; its element is kept while the value stays on.
    pub underline: Option<bool>,
    /// `w:strike`: strikethrough. `w:dstrike` (double) is not modelled, so its element is kept as written.
    pub strikethrough: Option<bool>,
    /// `w:highlight`: the text highlight as `#RRGGBB` (`Style.fill`). Only Word's sixteen colours are kept; `none` is `None`.
    #[serde(default)]
    pub highlight: Option<String>,
    /// `w:vanish`: hidden text, which Word does not print (docs/office/word-layout-model.md §4.12). Read for the layout only: the
    /// element is kept as written. `w:webHidden` and `w:specVanish` do not hide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vanish: Option<bool>,
    /// `w:kern`: the smallest font size Word kerns, in EMU (half-points times 6350); `Some(0)` turns kerning off
    /// (docs/office/word-kern-model.md §4.1). Read for the layout only: the element is kept as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kern: Option<i64>,
    /// `w14:ligatures` as [`LIGATURES_STANDARD`] … bits; `Some(0)` is `none` (word-kern-model.md §4.7). Read for the layout only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ligatures: Option<u8>,
    /// `w:spacing`: the space Word adds after each character, in EMU (twips times 635, negative narrows; word-kern-model.md §4.5),
    /// as `TextShaping::spacing`. Read for the layout only: the element is kept as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<i64>,
    /// Word character width (w:w), as thousandths for the renderer. Preserve the original XML on save.
    #[serde(skip)]
    pub scale_x: Option<u32>,
    /// `w:snapToGrid` (`Some(false)` for `w:val="0"`): the run takes the section's character grid (docs/office/word-docgrid-model.md
    /// §3.6). Read by the layout only (`StyleTable::run_snap_to_grid`); not written back.
    #[serde(skip)]
    pub snap_to_grid: Option<bool>,
    /// `w:lang w:eastAsia`: the East Asian language, which picks Word's line breaking (docs/office/word-kinsoku-model.md). Read by
    /// the layout only (`StyleTable::east_asian_lang`); not written back.
    #[serde(skip)]
    pub east_asia_lang: Option<String>,
}

/// `w14:ligatures` bits: `standard` (`liga`, `clig`), `contextual` (`calt`), `historical` (`hlig`), `discretional` (`dlig`).
pub const LIGATURES_STANDARD: u8 = 1;
pub const LIGATURES_CONTEXTUAL: u8 = 2;
pub const LIGATURES_HISTORICAL: u8 = 4;
pub const LIGATURES_DISCRETIONAL: u8 = 8;

/// The bits of a `w14:ligatures` value (ST_Ligatures): `all`, or the parts its name joins (`standardContextual` …); `none` and
/// unknown names are 0.
fn ligature_bits(value: &str) -> u8 {
    if value == "all" {
        return LIGATURES_STANDARD | LIGATURES_CONTEXTUAL | LIGATURES_HISTORICAL | LIGATURES_DISCRETIONAL;
    }
    let value = value.to_ascii_lowercase();
    [("standard", LIGATURES_STANDARD), ("contextual", LIGATURES_CONTEXTUAL), ("historical", LIGATURES_HISTORICAL), ("discretional", LIGATURES_DISCRETIONAL)]
        .into_iter()
        .filter(|(name, _)| value.contains(name))
        .fold(0, |bits, (_, bit)| bits | bit)
}

/// The shaping of a DOCX run (`Style::shaping`) from its resolved `w:kern` (EMU), `w14:ligatures` bits and `w:spacing` (EMU): Word
/// kerns with the font's `kern` table from that size on, uses only the ligatures named and adds the spacing after every character
/// (word-kern-model.md §1).
pub fn text_shaping(kern: Option<i64>, ligatures: Option<u8>, spacing: Option<i64>) -> designllm_contracts::TextShaping {
    let bits = ligatures.unwrap_or(0);
    designllm_contracts::TextShaping {
        kern_from: kern.filter(|from| *from > 0),
        standard_ligatures: bits & LIGATURES_STANDARD != 0,
        contextual_alternates: bits & LIGATURES_CONTEXTUAL != 0,
        historical_ligatures: bits & LIGATURES_HISTORICAL != 0,
        discretional_ligatures: bits & LIGATURES_DISCRETIONAL != 0,
        spacing: spacing.unwrap_or(0),
        // The East Asian-Latin space (`w:autoSpaceDE`, `w:autoSpaceDN`) is a paragraph property that Word turns on when nothing sets
        // it: on here, and off in the runs of a paragraph that turns it off (`engine::east_asian_spacing`; word-autospace-model.md §4.3).
        east_asian_letter_spacing: true,
        east_asian_digit_spacing: true,
        word_fonts: true,
        // A document setting (`StyleTable::balanced_spaces`), not a run property.
        balanced_spaces: false,
        char_spacing_percent: None,
    }
}

/// Word's highlight colours (ST_HighlightColor) with their `#RRGGBB` values: the values of ECMA-376 Part 1 §17.18.40, which Word 16
/// prints (10th HIL measurement, docs/office/word-layout-model.md §4.15).
const HIGHLIGHTS: [(&str, &str); 16] = [
    ("black", "#000000"),
    ("blue", "#0000FF"),
    ("cyan", "#00FFFF"),
    ("green", "#00FF00"),
    ("magenta", "#FF00FF"),
    ("red", "#FF0000"),
    ("yellow", "#FFFF00"),
    ("white", "#FFFFFF"),
    ("darkBlue", "#00008B"),
    ("darkCyan", "#008B8B"),
    ("darkGreen", "#006400"),
    ("darkMagenta", "#800080"),
    ("darkRed", "#8B0000"),
    ("darkYellow", "#808000"),
    ("darkGray", "#A9A9A9"),
    ("lightGray", "#D3D3D3"),
];

/// The colours this product gave the dark highlights and the greys before it read Word's values: a fill written with one of them
/// still names its highlight.
const LEGACY_HIGHLIGHTS: [(&str, &str); 6] =
    [("darkBlue", "#000080"), ("darkCyan", "#008080"), ("darkGreen", "#008000"), ("darkRed", "#800000"), ("darkGray", "#808080"), ("lightGray", "#C0C0C0")];

/// The `#RRGGBB` colour of a `w:highlight` value; `None` for `none` and for a name Word does not have.
pub fn highlight_model(name: &str) -> Option<String> {
    HIGHLIGHTS.iter().find(|(n, _)| *n == name).map(|(_, color)| color.to_string())
}

/// The `w:highlight` value of a `#RRGGBB` colour; `None` when Word has no highlight of that colour.
pub fn highlight_file(model: &str) -> Option<&'static str> {
    HIGHLIGHTS.iter().chain(&LEGACY_HIGHLIGHTS).find(|(_, color)| *color == model).map(|(name, _)| *name)
}

/// Direct-formatting names used in the native mapping of a run.
pub const RUN_NAMES: [&str; 8] = ["font_family", "font_size", "color", "bold", "italic", "baseline", "underline", "strikethrough"];
/// Font slots of `w:rFonts` in Word's order: (literal attribute, theme reference attribute).
const FONT_SLOTS: [(&str, &str); 4] = [("ascii", "asciiTheme"), ("hAnsi", "hAnsiTheme"), ("eastAsia", "eastAsiaTheme"), ("cs", "cstheme")];
/// Direct-formatting names used in the native mapping of a paragraph.
pub const PARA_NAMES: [&str; 8] = ["align", "space_before", "space_after", "line_spacing", "indent", "left_indent", "right_indent", "list"];

/// The DOCX spacing value of a paragraph format, in the form of `ParaProps::line_spacing`: 0 is single, a positive value
/// an exact pitch in EMU, and a negative value an automatic multiple in 240ths of a line (`w:line` with
/// `w:lineRule="auto"`). A percentage (`ParagraphFormat::line_spacing_percent`) is an automatic multiple.
pub fn internal_line(format: &ParagraphFormat) -> i64 {
    match format.line_spacing_percent {
        Some(percent) => -auto_units(percent),
        None => format.line_spacing,
    }
}

/// `w:line` in 240ths of a line for an automatic multiple of `percent` percent, rounded half up.
pub fn auto_units(percent: u32) -> i64 {
    (i64::from(percent) * 240 + 50) / 100
}

/// The percentage of the automatic multiple `units` (`w:line` in 240ths of a line), rounded half up.
pub fn percent_of_auto(units: i64) -> u32 {
    u32::try_from((i128::from(units) * 100 + 120) / 240).unwrap_or(u32::MAX)
}

/// Preserve the source multiple across layout and save until its editable percentage changes.
pub(crate) fn native_multiple(line: i64, percent: Option<u32>) -> Option<i64> {
    let units = line.checked_neg()?;
    (units > 0 && Some(percent_of_auto(units)) == percent).then_some(units)
}

/// ST_OnOff: an element with no `w:val` is on; `0`, `false` or `off` is off.
pub fn on_off(val: Option<&str>) -> bool {
    !matches!(val.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0") | Some("false") | Some("off"))
}

impl RunProps {
    /// Parses the modelled properties of a `w:rPr` (or none). A font slot takes its theme reference (resolved through
    /// `theme`) before its literal name, as Word does; the first slot with a name gives the family.
    pub fn parse(rpr: Option<Node<'_, '_>>, theme: &Theme) -> Self {
        let mut out = Self::default();
        let Some(rpr) = rpr else { return out };
        for child in tree::elements(rpr) {
            if is_w(child, "rFonts") {
                let family = FONT_SLOTS.iter().find_map(|(literal, reference)| {
                    w_attr(child, reference)
                        .and_then(|r| theme.resolve(r))
                        .or_else(|| w_attr(child, literal).filter(|v| !v.is_empty()))
                });
                out.font_family = family.map(str::to_string);
                let slot = |literal: &str, reference: &str| {
                    w_attr(child, reference).and_then(|r| theme.resolve(r)).or_else(|| w_attr(child, literal).filter(|v| !v.is_empty())).map(str::to_string)
                };
                out.font_family_not_ascii = out.font_family.is_some() && slot("ascii", "asciiTheme").is_none();
                out.hansi_font = slot("hAnsi", "hAnsiTheme");
                out.east_asia_font = w_attr(child, "eastAsiaTheme")
                    .and_then(|r| theme.resolve(r))
                    .or_else(|| w_attr(child, "eastAsia").filter(|v| !v.is_empty()))
                    .map(str::to_string);
            } else if is_w(child, "b") {
                out.bold = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "i") {
                out.italic = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "sz") {
                out.font_size = w_attr(child, "val")
                    .and_then(units::parse_int)
                    .and_then(|hp| units::half_points_to_emu(hp).ok());
            } else if is_w(child, "color") {
                // A theme colour (with its shade or tint) wins over `w:val`, `auto` too; a shade or tint without one is ignored
                // (Word 16, 9th round `thm/precedence` P01 to P06, word-layout-model.md §4.10). The element is saved as written
                // while the colour is not edited (`apply_run_props`).
                let themed = w_attr(child, "themeColor").and_then(|name| theme.color_with(name, w_attr(child, "themeShade"), w_attr(child, "themeTint")));
                out.color = themed.as_deref().and_then(units::color_model).or_else(|| w_attr(child, "val").and_then(units::color_model));
            } else if is_w(child, "vertAlign") {
                out.baseline = match w_attr(child, "val") {
                    Some("superscript") => Some(designllm_contracts::TextBaseline::Superscript),
                    Some("subscript") => Some(designllm_contracts::TextBaseline::Subscript),
                    _ => None,
                };
                out.baseline_off = w_attr(child, "val") == Some("baseline");
            } else if is_w(child, "position") {
                out.position = w_attr(child, "val").and_then(units::parse_int).and_then(|hp| units::half_points_to_emu(hp).ok());
            } else if is_w(child, "u") {
                out.underline = Some(w_attr(child, "val") != Some("none"));
            } else if is_w(child, "strike") {
                out.strikethrough = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "highlight") {
                out.highlight = w_attr(child, "val").and_then(highlight_model);
            } else if is_w(child, "vanish") {
                out.vanish = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "snapToGrid") {
                out.snap_to_grid = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "lang") {
                out.east_asia_lang = w_attr(child, "eastAsia").map(str::to_owned);
            } else if is_w(child, "spacing") {
                out.spacing = w_attr(child, "val").and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok());
            } else if is_w(child, "w") {
                out.scale_x = w_attr(child, "val").and_then(|v| v.parse::<u32>().ok()).filter(|v| (50..=200).contains(v)).map(|v| v * 10);
            } else if is_w(child, "kern") {
                out.kern = w_attr(child, "val").and_then(units::parse_int).and_then(|hp| units::half_points_to_emu(hp).ok());
            } else if child.tag_name().namespace() == Some(tree::NS_W14) && child.tag_name().name() == "ligatures" {
                out.ligatures = child.attribute((tree::NS_W14, "val")).map(ligature_bits);
            }
        }
        out
    }

    /// Names of the properties that this element sets directly.
    pub fn direct(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        if self.font_family.is_some() {
            names.insert("font_family".to_string());
        }
        if self.east_asia_font.is_some() {
            names.insert("east_asia_family".to_string());
        }
        if self.font_size.is_some() {
            names.insert("font_size".to_string());
        }
        if self.baseline.is_some() {
            names.insert("baseline".to_string());
        }
        if self.color.is_some() {
            names.insert("color".to_string());
        }
        if self.bold.is_some() {
            names.insert("bold".to_string());
        }
        if self.italic.is_some() {
            names.insert("italic".to_string());
        }
        if self.underline.is_some() {
            names.insert("underline".to_string());
        }
        if self.strikethrough.is_some() {
            names.insert("strikethrough".to_string());
        }
        if self.highlight.is_some() {
            names.insert("highlight".to_string());
        }
        names
    }
}

/// Modelled paragraph properties parsed from `w:pPr`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ParaProps {
    pub align: Option<String>,
    #[serde(skip)]
    pub has_borders: bool,
    pub space_before: Option<i64>,
    pub space_after: Option<i64>,
    /// 0 = single (240 auto); >0 = exact pitch in EMU; <0 = auto line of |value|/240 lines.
    pub line_spacing: Option<i64>,
    /// `w:lineRule="atLeast"` on the pitch in `line_spacing` (false for `exact` and for absent). Resolved with the value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub line_at_least: bool,
    pub indent: Option<i64>,
    /// `w:ind w:left` (or `w:start`) in EMU. Not in the contract and not written back: the layout reads it so that a
    /// hanging first line starts at `left - hanging` and the following lines at `left`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
    /// `w:pageBreakBefore`: `Some(true)` when on, `Some(false)` when set off (`w:val="0"`), `None` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_break_before: Option<bool>,
    /// `w:widowControl`: `Some(true)` when on, `Some(false)` when set off (`w:val="0"`), `None` when absent. Read by the
    /// layout only (`engine::widow_control_paragraphs`); it is not in `direct()`, so it is not written back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widow_control: Option<bool>,
    /// `w:jc`: `Some(true)` when `distribute`, `Some(false)` for any other value, `None` when absent. The model's `align` is
    /// `distribute` then (record 471); the layout spreads a distributed paragraph's every line (`engine::distributed_paragraphs`).
    /// Not in `direct()`: `align` writes it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribute: Option<bool>,
    /// `w:keepNext`: `Some(true)` when on, `Some(false)` when set off (`w:val="0"`), `None` when absent. Read by the layout only
    /// (`engine::keep_next_paragraphs`); it is not in `direct()`, so it is not written back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_next: Option<bool>,
    /// `w:ind w:right` (or `w:end`) in EMU, read for the model's `right_indent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<i64>,
    /// `w:numPr`: the list (`w:numId`; 0 is no list) and the level (`w:ilvl`, 0 when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num: Option<(u32, u8)>,
    /// `w:numPr` as written: its `w:numId` (0 included) and its `w:ilvl`, each when present. A style's list is read from it
    /// (`StyleTable::para_list`). Read by the layout only; not written back.
    #[serde(skip)]
    pub num_ref: Option<(Option<u32>, Option<u8>)>,
    /// `w:outlineLvl`: 0-based outline level (0 = Heading 1 .. 5 = Heading 6, 9 = body). Read-only metadata.
    #[serde(skip)]
    pub outline_lvl: Option<u8>,
    /// `w:tabs`, in file order. Read by the layout only (`StyleTable::para_tabs`); not written back.
    #[serde(skip)]
    pub tabs: Vec<TabSpec>,
    /// `w:autoSpaceDE` and `w:autoSpaceDN` (`Some(false)` for `w:val="0"`): the space between East Asian text and Latin letters and
    /// digits. Read by the layout only (`StyleTable::para_east_asian_spacing`); not written back.
    #[serde(skip)]
    pub auto_space_de: Option<bool>,
    /// `w:snapToGrid` (`Some(false)` for `w:val="0"`): the paragraph's lines take the section's line grid. Read by the layout only
    /// (`StyleTable::para_snap_to_grid`); not written back.
    #[serde(skip)]
    pub snap_to_grid: Option<bool>,
    #[serde(skip)]
    pub auto_space_dn: Option<bool>,
    /// `w:wordWrap` and `w:kinsoku` (`Some(false)` for `w:val="0"`): East Asian text breaks between words, and the kinsoku lists
    /// hold (docs/office/word-kinsoku-model.md). Read by the layout only (`StyleTable::para_word_breaks`); not written back.
    #[serde(skip)]
    pub word_wrap: Option<bool>,
    #[serde(skip)]
    pub kinsoku: Option<bool>,
    /// `w:overflowPunct` (`Some(false)` for `w:val="0"`): a closing mark may hang past the line end before compatibility mode 15
    /// (docs/office/word-linebreak-model.md §2). Read by the layout only (`StyleTable::para_word_breaks`); not written back.
    #[serde(skip)]
    pub overflow_punct: Option<bool>,
    /// `w:contextualSpacing` (`Some(false)` for `w:val="0"`): the paragraph's space before and after are not laid next to a paragraph
    /// of its style (docs/office/word-layout-model.md §4.27). Read by the layout only (`StyleTable::para_contextual_spacing`); not
    /// written back.
    #[serde(skip)]
    pub contextual_spacing: Option<bool>,
    /// `w:spacing w:beforeLines` and `w:afterLines` in hundredths of a line, when above 0: they take the place of `w:before` and
    /// `w:after` (ECMA-376 §17.3.1.33). Read by the layout only (`StyleTable::para_spacing_lines`); not written back.
    #[serde(skip)]
    pub before_lines: Option<i64>,
    #[serde(skip)]
    pub after_lines: Option<i64>,
}

/// One `w:tab` of a `w:tabs` (ECMA-376 §17.3.1.37), positions in EMU from the left of the text area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabSpec {
    /// `clear`: removes the inherited stop at the position.
    Clear(i64),
    /// `bar`: a vertical line, not a stop.
    Bar(i64),
    Stop(designllm_flow::TabStop),
}

impl TabSpec {
    /// The tab `w:tab` describes; `None` without a readable `w:pos`.
    fn parse(tab: Node<'_, '_>) -> Option<Self> {
        let pos = w_attr(tab, "pos").and_then(units::parse_int).and_then(|t| units::twips_to_emu(t).ok())?;
        let align = match w_attr(tab, "val") {
            Some("clear") => return Some(Self::Clear(pos)),
            Some("bar") => return Some(Self::Bar(pos)),
            Some("center") => designllm_flow::TabAlign::Center,
            Some("right" | "end") => designllm_flow::TabAlign::Right,
            Some("decimal") => designllm_flow::TabAlign::Decimal,
            _ => designllm_flow::TabAlign::Left,
        };
        let leader = match w_attr(tab, "leader") {
            Some("dot") => designllm_flow::TabLeader::Dot,
            Some("hyphen") => designllm_flow::TabLeader::Hyphen,
            Some("underscore" | "heavy") => designllm_flow::TabLeader::Underscore,
            Some("middleDot") => designllm_flow::TabLeader::MiddleDot,
            _ => designllm_flow::TabLeader::None,
        };
        Some(Self::Stop(designllm_flow::TabStop { pos, align, leader }))
    }
}

fn align_model(val: &str) -> Option<&'static str> {
    Some(match val {
        "left" | "start" => "left",
        "center" => "center",
        "right" | "end" => "right",
        "both" | "justify" => "justify",
        // 홈 > 균등 분할 (record 471): its own model value, so that an edited paragraph writes it back and the ribbon shows it.
        "distribute" => "distribute",
        _ => return None,
    })
}

fn align_file(model: &str) -> &'static str {
    match model {
        "center" => "center",
        "right" => "right",
        "justify" => "both",
        "distribute" => "distribute",
        _ => "left",
    }
}

impl ParaProps {
    pub fn parse(ppr: Option<Node<'_, '_>>) -> Self {
        let mut out = Self::default();
        let Some(ppr) = ppr else { return out };
        for child in tree::elements(ppr) {
            if is_w(child, "jc") {
                out.align = w_attr(child, "val").and_then(align_model).map(str::to_string);
                out.distribute = w_attr(child, "val").map(|val| val == "distribute");
            } else if is_w(child, "pBdr") {
                out.has_borders = true;
            } else if is_w(child, "spacing") {
                out.space_before = w_attr(child, "before")
                    .and_then(units::parse_int)
                    .and_then(|t| units::twips_to_emu(t).ok());
                out.space_after = w_attr(child, "after")
                    .and_then(units::parse_int)
                    .and_then(|t| units::twips_to_emu(t).ok());
                let line = w_attr(child, "line").and_then(units::parse_int);
                out.line_at_least = line.is_some() && w_attr(child, "lineRule") == Some("atLeast");
                out.before_lines = w_attr(child, "beforeLines").and_then(units::parse_int).filter(|&lines| lines > 0);
                out.after_lines = w_attr(child, "afterLines").and_then(units::parse_int).filter(|&lines| lines > 0);
                out.line_spacing = match (line, w_attr(child, "lineRule")) {
                    (Some(l), Some("exact")) | (Some(l), Some("atLeast")) => units::twips_to_emu(l).ok(),
                    (Some(240), _) => Some(0),
                    (Some(l), _) => Some(-l),
                    (None, _) => None,
                };
            } else if is_w(child, "ind") {
                // Model indent is the first-line indent: positive for firstLine, negative for hanging.
                let first = w_attr(child, "firstLine").and_then(units::parse_int);
                let hanging = w_attr(child, "hanging").and_then(units::parse_int);
                out.indent = match (first, hanging) {
                    (Some(f), _) => units::twips_to_emu(f).ok(),
                    (None, Some(h)) => units::twips_to_emu(-h).ok(),
                    (None, None) => None,
                };
                // The block indent is not in the model's contract; the layout reads it from here (`left`).
                out.left = w_attr(child, "left")
                    .or_else(|| w_attr(child, "start"))
                    .and_then(units::parse_int)
                    .and_then(|l| units::twips_to_emu(l).ok());
                out.right = w_attr(child, "right")
                    .or_else(|| w_attr(child, "end"))
                    .and_then(units::parse_int)
                    .and_then(|r| units::twips_to_emu(r).ok());
            } else if is_w(child, "numPr") {
                // `w:numId` 0 is no list; `w:ilvl` is 0 when absent.
                let value = |name: &str| {
                    tree::elements(child).into_iter().find(|n| is_w(*n, name)).and_then(|n| w_attr(n, "val")).and_then(units::parse_int)
                };
                out.num = match value("numId") {
                    Some(id) if id > 0 => Some((id as u32, value("ilvl").unwrap_or(0).clamp(0, 8) as u8)),
                    _ => None,
                };
                out.num_ref = Some((value("numId").map(|id| id.max(0) as u32), value("ilvl").map(|level| level.clamp(0, 8) as u8)));
            } else if is_w(child, "pageBreakBefore") {
                out.page_break_before = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "keepNext") {
                out.keep_next = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "widowControl") {
                out.widow_control = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "autoSpaceDE") {
                out.auto_space_de = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "autoSpaceDN") {
                out.auto_space_dn = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "snapToGrid") {
                out.snap_to_grid = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "wordWrap") {
                out.word_wrap = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "kinsoku") {
                out.kinsoku = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "overflowPunct") {
                out.overflow_punct = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "contextualSpacing") {
                out.contextual_spacing = Some(on_off(w_attr(child, "val")));
            } else if is_w(child, "tabs") {
                out.tabs = tree::elements(child).into_iter().filter(|tab| is_w(*tab, "tab")).filter_map(TabSpec::parse).collect();
            } else if is_w(child, "outlineLvl") {
                if let Some(lvl) = w_attr(child, "val").and_then(units::parse_int) {
                    if (0..=9).contains(&lvl) {
                        out.outline_lvl = Some(lvl as u8);
                    }
                }
            }
        }
        out
    }

    pub fn direct(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        if self.align.is_some() {
            names.insert("align".to_string());
        }
        if self.space_before.is_some() {
            names.insert("space_before".to_string());
        }
        if self.space_after.is_some() {
            names.insert("space_after".to_string());
        }
        if self.line_spacing.is_some() {
            names.insert("line_spacing".to_string());
        }
        if self.indent.is_some() {
            names.insert("indent".to_string());
        }
        if self.page_break_before.is_some() {
            names.insert("page_break_before".to_string());
        }
        if self.left.is_some() {
            names.insert("left_indent".to_string());
        }
        if self.right.is_some() {
            names.insert("right_indent".to_string());
        }
        if self.num.is_some() {
            names.insert("list".to_string());
        }
        names
    }
}

/// Schema order of `w:rPr` children (ECMA-376 CT_RPr).
pub fn rpr_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:rStyle", "w:rFonts", "w:b", "w:bCs", "w:i", "w:iCs", "w:caps", "w:smallCaps", "w:strike", "w:dstrike",
        "w:outline", "w:shadow", "w:emboss", "w:imprint", "w:noProof", "w:snapToGrid", "w:vanish", "w:webHidden",
        "w:color", "w:spacing", "w:w", "w:kern", "w:position", "w:sz", "w:szCs", "w:highlight", "w:u", "w:effect",
        "w:bdr", "w:shd", "w:fitText", "w:vertAlign", "w:rtl", "w:cs", "w:em", "w:lang", "w:eastAsianLayout",
        "w:specVanish", "w:oMath", "w:rPrChange",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// Schema order of `w:pPr` children (ECMA-376 CT_PPr).
pub fn ppr_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:pStyle", "w:keepNext", "w:keepLines", "w:pageBreakBefore", "w:framePr", "w:widowControl", "w:numPr",
        "w:suppressLineNumbers", "w:pBdr", "w:shd", "w:tabs", "w:suppressAutoHyphens", "w:kinsoku", "w:wordWrap",
        "w:overflowPunct", "w:topLinePunct", "w:autoSpaceDE", "w:autoSpaceDN", "w:bidi", "w:adjustRightInd",
        "w:snapToGrid", "w:spacing", "w:ind", "w:contextualSpacing", "w:mirrorIndents", "w:suppressOverlap", "w:jc",
        "w:textDirection", "w:textAlignment", "w:textboxTightWrap", "w:outlineLvl", "w:divId", "w:cnfStyle",
        "w:rPr", "w:sectPr", "w:pPrChange",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// Schema order of `w:sectPr` children (ECMA-376 CT_SectPr).
pub fn sect_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:headerReference", "w:footerReference", "w:footnotePr", "w:endnotePr", "w:type", "w:pgSz", "w:pgMar",
        "w:paperSrc", "w:pgBorders", "w:lnNumType", "w:pgNumType", "w:cols", "w:formProt", "w:vAlign",
        "w:noEndnote", "w:titlePg", "w:textDirection", "w:bidi", "w:rtlGutter", "w:docGrid", "w:printerSettings",
        "w:sectPrChange",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// Schema order of `w:tcPr` children (ECMA-376 CT_TcPr).
pub fn tcpr_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:cnfStyle", "w:tcW", "w:gridSpan", "w:hMerge", "w:vMerge", "w:tcBorders", "w:shd", "w:noWrap", "w:tcMar",
        "w:textDirection", "w:tcFitText", "w:vAlign", "w:hideMark", "w:headers", "w:cellIns", "w:cellDel",
        "w:cellMerge", "w:tcPrChange",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// Schema order of `w:tblPr` children (ECMA-376 CT_TblPr).
pub fn tblpr_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:tblStyle", "w:tblpPr", "w:tblOverlap", "w:bidiVisual", "w:tblStyleRowBandSize", "w:tblStyleColBandSize",
        "w:tblW", "w:jc", "w:tblCellSpacing", "w:tblInd", "w:tblBorders", "w:shd", "w:tblLayout", "w:tblCellMar",
        "w:tblLook", "w:tblCaption", "w:tblDescription", "w:tblPrChange",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// Rewrites the modelled run properties of an `w:rPr` child list.
///
/// A property that the model marks direct is written from `style`. A property that is no longer
/// direct is removed only when the original element set it directly, so properties that the model
/// does not represent (for example a theme-only color) are left alone.
pub fn apply_run_props(
    parts: &mut Vec<Part>,
    direct: &BTreeSet<String>,
    style: &Style,
    original: &RunProps,
) -> DltResult<()> {
    // The `w:rFonts` slots as Word's 글꼴 box writes them (bugs/docx-font-slots.md): the Latin face goes to `w:ascii`
    // and `w:hAnsi`, and to `w:cs` when the edit chose a Latin font (`font_cs`); the East Asian face to `w:eastAsia`. A slot
    // that is written loses its theme reference, which would win over it; the other slots stay as the file has them.
    let mut slots: Vec<(&str, Option<String>)> = Vec::new();
    if direct.contains("font_family") {
        let family = style.font_family.clone();
        slots.extend([("w:ascii", Some(family.clone())), ("w:hAnsi", Some(family)), ("w:asciiTheme", None), ("w:hAnsiTheme", None)]);
        if direct.contains("font_cs") {
            slots.extend([("w:cs", Some(style.font_family.clone())), ("w:cstheme", None)]);
        }
    } else if original.font_family.is_some() {
        slots.extend([("w:ascii", None), ("w:hAnsi", None), ("w:cs", None), ("w:asciiTheme", None), ("w:hAnsiTheme", None), ("w:cstheme", None)]);
    }
    match (direct.contains("east_asia_family"), &style.east_asia_family) {
        // A face the file already gives (by name or theme) is left as written.
        (true, Some(face)) if original.east_asia_font.as_deref() != Some(face.as_str()) => {
            slots.extend([("w:eastAsia", Some(face.clone())), ("w:eastAsiaTheme", None)]);
        }
        (true, _) => {}
        (false, _) if original.east_asia_font.is_some() => slots.extend([("w:eastAsia", None), ("w:eastAsiaTheme", None)]),
        (false, _) => {}
    }
    if !slots.is_empty() {
        set_font_slots(parts, &slots)?;
    }

    if direct.contains("font_size") {
        let (half_points, _) = units::to_half_points(style.font_size)?;
        let markup_sz = format!("<w:sz w:val=\"{half_points}\"/>");
        let markup_cs = format!("<w:szCs w:val=\"{half_points}\"/>");
        tree::set_part(parts, "w:sz", 24, markup_sz.into_bytes());
        tree::set_part(parts, "w:szCs", 25, markup_cs.into_bytes());
    } else if original.font_size.is_some() {
        tree::remove_part(parts, "w:sz");
        tree::remove_part(parts, "w:szCs");
    }

    if direct.contains("baseline") && style.baseline.is_some() {
        let value = match style.baseline {
            Some(designllm_contracts::TextBaseline::Subscript) => "subscript",
            _ => "superscript",
        };
        let rank = rpr_rank("w:vertAlign").unwrap_or(0);
        tree::set_part(parts, "w:vertAlign", rank, format!("<w:vertAlign w:val=\"{value}\"/>").into_bytes());
    } else if original.baseline.is_some() {
        tree::remove_part(parts, "w:vertAlign");
    }

    // A colour that is unchanged keeps its element as written, so its theme colour, shade and tint stay.
    if direct.contains("color") {
        let unchanged = original.color.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&style.color)) && tree::has_part(parts, "w:color");
        if !unchanged {
            let color = units::color_file(&style.color)?;
            tree::set_part(parts, "w:color", 19, format!("<w:color w:val=\"{color}\"/>").into_bytes());
        }
    } else if original.color.is_some() {
        tree::remove_part(parts, "w:color");
    }

    if direct.contains("bold") {
        let markup = if style.bold { "<w:b/>" } else { "<w:b w:val=\"0\"/>" };
        tree::set_part(parts, "w:b", 3, markup.as_bytes().to_vec());
    } else if original.bold.is_some() {
        tree::remove_part(parts, "w:b");
    }

    if direct.contains("italic") {
        let markup = if style.italic { "<w:i/>" } else { "<w:i w:val=\"0\"/>" };
        tree::set_part(parts, "w:i", 5, markup.as_bytes().to_vec());
    } else if original.italic.is_some() {
        tree::remove_part(parts, "w:i");
    }

    // A value that is unchanged keeps its element as written, so a double underline stays double on save.
    if direct.contains("underline") {
        if style.underline != original.underline {
            let value = if style.underline == Some(true) { "single" } else { "none" };
            let rank = rpr_rank("w:u").unwrap_or(0);
            tree::set_part(parts, "w:u", rank, format!("<w:u w:val=\"{value}\"/>").into_bytes());
        }
    } else if original.underline.is_some() {
        tree::remove_part(parts, "w:u");
    }

    if direct.contains("strikethrough") {
        if style.strikethrough != original.strikethrough {
            let markup = if style.strikethrough == Some(true) { "<w:strike/>" } else { "<w:strike w:val=\"0\"/>" };
            let rank = rpr_rank("w:strike").unwrap_or(0);
            tree::set_part(parts, "w:strike", rank, markup.as_bytes().to_vec());
        }
    } else if original.strikethrough.is_some() {
        tree::remove_part(parts, "w:strike");
    }

    if direct.contains("highlight") {
        let name = highlight_file(&style.fill).ok_or_else(|| {
            designllm_contracts::DltError::unsupported(format!("text fill {} has no Word highlight colour", style.fill))
        })?;
        let rank = rpr_rank("w:highlight").unwrap_or(0);
        tree::set_part(parts, "w:highlight", rank, format!("<w:highlight w:val=\"{name}\"/>").into_bytes());
    } else if original.highlight.is_some() {
        tree::remove_part(parts, "w:highlight");
    }
    Ok(())
}

/// A named style's font as Word's Modify Style font box (`Style.Font.Name`) writes it: `w:ascii`, `w:hAnsi` and `w:cs` name
/// `family` and their theme references go; the East Asian slot (`w:eastAsia`, `w:eastAsiaTheme`) stays. Measured in Word 16
/// ko-KR: Normal with no `w:rFonts` becomes `<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>` (record 327).
pub fn set_style_latin_faces(parts: &mut Vec<Part>, family: &str) -> DltResult<()> {
    let latin = [
        ("w:ascii", Some(family.to_string())),
        ("w:hAnsi", Some(family.to_string())),
        ("w:cs", Some(family.to_string())),
        ("w:asciiTheme", None),
        ("w:hAnsiTheme", None),
        ("w:cstheme", None),
    ];
    match parts.iter().position(|p| p.key == "w:rFonts") {
        Some(index) => {
            let mut part = parts[index].clone();
            tree::patch_part_attrs(&mut part, &latin)?;
            tree::set_part(parts, "w:rFonts", 2, part.bytes);
        }
        None => {
            let f = designllm_package::xml::escape_attr(family)?;
            tree::set_part(parts, "w:rFonts", 2, format!("<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:cs=\"{f}\"/>").into_bytes());
        }
    }
    Ok(())
}

/// Sets (or with `None` removes) attributes of the run's `w:rFonts`, made when absent; an element left without attributes
/// goes.
fn set_font_slots(parts: &mut Vec<Part>, slots: &[(&str, Option<String>)]) -> DltResult<()> {
    let mut part = match parts.iter().find(|p| p.key == "w:rFonts") {
        Some(part) => part.clone(),
        None if slots.iter().any(|(_, value)| value.is_some()) => Part { key: "w:rFonts".into(), rank: 2, bytes: b"<w:rFonts/>".to_vec() },
        None => return Ok(()),
    };
    tree::patch_part_attrs(&mut part, slots)?;
    let tag = tree::StartTag::parse(&part.bytes[..tree::start_tag_len(&part.bytes)?])?;
    if tag.attrs.is_empty() {
        parts.retain(|p| p.key != "w:rFonts");
    } else {
        tree::set_part(parts, "w:rFonts", 2, part.bytes);
    }
    Ok(())
}

/// Rewrites the modelled paragraph properties of a `w:pPr` child list.
///
/// `format` holds the effective values (direct or inherited). A property is written only when the model
/// marks it direct; a property that the original element set directly and that is no longer direct is
/// removed.
/// The list reference a paragraph writes: the `w:numId` of its list (`None` when it has none), and whether its style
/// has a list (a paragraph without one then writes `w:numId` 0 to switch the style's list off).
#[derive(Clone, Debug, Default)]
pub struct ListWrite {
    pub num_id: Option<u32>,
    pub style_has_list: bool,
}

/// The `w:left` and `w:right` edits of `w:ind`. A side the paragraph sets directly is written, and the `w:start` and
/// `w:end` forms are removed so that one name rules; a side it no longer sets is removed.
fn indent_side_edits(
    direct: &BTreeSet<String>,
    format: &ParagraphFormat,
    original: &ParaProps,
    rounding: &mut Vec<(String, i64, i64, &'static str)>,
) -> DltResult<Vec<(&'static str, Option<String>)>> {
    let mut edits: Vec<(&'static str, Option<String>)> = Vec::new();
    for (name, value, attr, alias, was_set) in [
        ("left_indent", format.left_indent, "w:left", "w:start", original.left.is_some()),
        ("right_indent", format.right_indent, "w:right", "w:end", original.right.is_some()),
    ] {
        if direct.contains(name) {
            let (twips, applied) = units::to_twips(value)?;
            if applied != value {
                rounding.push((name.to_string(), value, applied, "twip"));
            }
            edits.push((attr, Some(twips.to_string())));
            edits.push((alias, None));
        } else if was_set {
            edits.push((attr, None));
            edits.push((alias, None));
        }
    }
    Ok(edits)
}

pub fn apply_para_props(
    parts: &mut Vec<Part>,
    direct: &BTreeSet<String>,
    format: &ParagraphFormat,
    original: &ParaProps,
    list: &ListWrite,
    rounding: &mut Vec<(String, i64, i64, &'static str)>,
) -> DltResult<()> {
    if direct.contains("align") {
        let markup = format!("<w:jc w:val=\"{}\"/>", align_file(&format.align));
        tree::set_part(parts, "w:jc", 27, markup.into_bytes());
    } else if original.align.is_some() {
        tree::remove_part(parts, "w:jc");
    }

    // An explicit `w:val="0"` is written for a false value, so that a page break inherited from the paragraph style is
    // switched off as well.
    if direct.contains("page_break_before") {
        let markup = if format.page_break_before { "<w:pageBreakBefore/>" } else { "<w:pageBreakBefore w:val=\"0\"/>" };
        tree::set_part(parts, "w:pageBreakBefore", 4, markup.as_bytes().to_vec());
    } else if original.page_break_before.is_some() {
        tree::remove_part(parts, "w:pageBreakBefore");
    }

    // `w:numPr`: the paragraph's list. A list the paragraph sets directly is written; a paragraph without one writes
    // `w:numId` 0 when its style has a list, and otherwise drops its own reference.
    if direct.contains("list") {
        let markup = match (&format.list, list.num_id) {
            (Some(item), Some(num_id)) => Some(format!(
                "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>",
                item.level
            )),
            (Some(_), None) => return Err(designllm_contracts::DltError::invalid("a list paragraph has no list definition")),
            (None, _) if list.style_has_list => Some("<w:numPr><w:numId w:val=\"0\"/></w:numPr>".to_string()),
            (None, _) => None,
        };
        match markup {
            Some(markup) => tree::set_part(parts, "w:numPr", ppr_rank("w:numPr").unwrap_or(7), markup.into_bytes()),
            None => tree::remove_part(parts, "w:numPr"),
        }
    } else if original.num.is_some() {
        tree::remove_part(parts, "w:numPr");
    }

    let spacing_directed = direct.contains("space_before") || direct.contains("space_after") || direct.contains("line_spacing");
    let spacing_original = original.space_before.is_some() || original.space_after.is_some() || original.line_spacing.is_some();
    if spacing_directed || spacing_original {
        let mut attrs: Vec<(&str, Option<String>)> = Vec::new();
        if direct.contains("space_before") {
            let (twips, applied) = units::to_twips(format.space_before)?;
            if applied != format.space_before {
                rounding.push(("space_before".into(), format.space_before, applied, "twip"));
            }
            attrs.push(("w:before", Some(twips.to_string())));
        } else if original.space_before.is_some() {
            attrs.push(("w:before", None));
        }
        if direct.contains("space_after") {
            let (twips, applied) = units::to_twips(format.space_after)?;
            if applied != format.space_after {
                rounding.push(("space_after".into(), format.space_after, applied, "twip"));
            }
            attrs.push(("w:after", Some(twips.to_string())));
        } else if original.space_after.is_some() {
            attrs.push(("w:after", None));
        }
        if direct.contains("line_spacing") {
            let line = native_multiple(original.line_spacing.unwrap_or_default(), format.line_spacing_percent)
                .map_or_else(|| internal_line(format), |units| -units);
            if line == 0 {
                attrs.push(("w:line", Some("240".into())));
                attrs.push(("w:lineRule", Some("auto".into())));
            } else if line < 0 {
                attrs.push(("w:line", Some((-line).to_string())));
                attrs.push(("w:lineRule", Some("auto".into())));
            } else {
                let (twips, applied) = units::to_twips(line)?;
                if applied != line {
                    rounding.push(("line_spacing".into(), line, applied, "twip"));
                }
                attrs.push(("w:line", Some(twips.to_string())));
                let rule = if format.line_rule == Some(LineRule::AtLeast) { "atLeast" } else { "exact" };
                attrs.push(("w:lineRule", Some(rule.into())));
            }
        } else if original.line_spacing.is_some() {
            attrs.push(("w:line", None));
            attrs.push(("w:lineRule", None));
        }
        let existing = parts.iter().position(|p| p.key == "w:spacing");
        let mut part = match existing {
            Some(i) => parts[i].clone(),
            None => Part { key: "w:spacing".into(), rank: 22, bytes: b"<w:spacing/>".to_vec() },
        };
        let edits: Vec<(&str, Option<String>)> = attrs.iter().map(|(n, v)| (*n, v.clone())).collect();
        tree::patch_part_attrs(&mut part, &edits)?;
        let tag = tree::StartTag::parse(&part.bytes[..tree::start_tag_len(&part.bytes)?])?;
        match (tag.attrs.is_empty(), existing) {
            (true, Some(i)) => {
                parts.remove(i);
            }
            (true, None) => {}
            (false, Some(i)) => parts[i] = part,
            (false, None) => tree::set_part(parts, "w:spacing", 22, part.bytes),
        }
    }

    // First-line indent: positive -> w:firstLine, negative -> w:hanging. The block (left) indent is not
    // modelled and is left as it is.
    let side_edits = indent_side_edits(direct, format, original, rounding)?;
    if direct.contains("indent") || original.indent.is_some() || !side_edits.is_empty() {
        let (twips, applied) = if direct.contains("indent") {
            units::to_twips(format.indent)?
        } else {
            (0, 0)
        };
        if direct.contains("indent") && applied != format.indent {
            rounding.push(("indent".into(), format.indent, applied, "twip"));
        }
        let (first, hanging) = if !direct.contains("indent") {
            (None, None)
        } else if twips > 0 {
            (Some(twips.to_string()), None)
        } else if twips < 0 {
            (None, Some((-twips).to_string()))
        } else {
            (None, None)
        };
        let mut edits: Vec<(&str, Option<String>)> = vec![("w:firstLine", first), ("w:hanging", hanging)];
        edits.extend(side_edits);
        let existing = parts.iter().position(|p| p.key == "w:ind");
        match existing {
            Some(i) => {
                let mut part = parts[i].clone();
                tree::patch_part_attrs(&mut part, &edits)?;
                let tag = tree::StartTag::parse(&part.bytes[..tree::start_tag_len(&part.bytes)?])?;
                if tag.attrs.is_empty() {
                    parts.remove(i);
                } else {
                    parts[i] = part;
                }
            }
            None => {
                let mut part = Part { key: "w:ind".into(), rank: 23, bytes: b"<w:ind/>".to_vec() };
                tree::patch_part_attrs(&mut part, &edits)?;
                let tag = tree::StartTag::parse(&part.bytes[..tree::start_tag_len(&part.bytes)?])?;
                if !tag.attrs.is_empty() {
                    tree::set_part(parts, "w:ind", 23, part.bytes);
                }
            }
        }
    }
    Ok(())
}

/// `w:jc` value for an alignment model value.
pub fn align_value(model: &str) -> &'static str {
    align_file(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `w:kern` in EMU (half-points times 6350, 0 kept), `w14:ligatures` as bits (`all`, the parts of a joined name, `none` 0), and
    /// the run shaping they give: kerning from a positive size only.
    #[test]
    fn kern_and_ligatures_give_the_run_shaping() {
        let xml = r#"<w:rPr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:kern w:val="28"/><w14:ligatures w14:val="standardContextual"/></w:rPr>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let props = RunProps::parse(Some(doc.root_element()), &Theme::default());
        assert_eq!((props.kern, props.ligatures), (Some(28 * 6350), Some(LIGATURES_STANDARD | LIGATURES_CONTEXTUAL)));
        assert_eq!(ligature_bits("all"), 15);
        assert_eq!(ligature_bits("historicalDiscretional"), LIGATURES_HISTORICAL | LIGATURES_DISCRETIONAL);
        assert_eq!(ligature_bits("none"), 0);
        let shaping = text_shaping(props.kern, props.ligatures, props.spacing);
        assert_eq!((shaping.kern_from, shaping.standard_ligatures, shaping.contextual_alternates, shaping.historical_ligatures), (Some(28 * 6350), true, true, false));
        let plain = designllm_contracts::TextShaping { east_asian_letter_spacing: true, east_asian_digit_spacing: true, word_fonts: true, ..Default::default() };
        assert_eq!(text_shaping(Some(0), None, None), plain, "w:kern 0 and no w14:ligatures: neither; the East Asian-Latin space on");
    }

    #[test]
    fn run_fonts_take_the_theme_face_before_the_literal_name() {
        let theme = Theme { minor: crate::theme::ThemeFonts { latin: "Calibri".into(), ..Default::default() }, ..Theme::default() };
        let family = |rfonts: &str| {
            let xml = format!("<w:r xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:rPr>{rfonts}</w:rPr></w:r>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            RunProps::parse(doc.root_element().first_element_child(), &theme).font_family
        };
        // The theme reference wins over the literal name in the same slot.
        assert_eq!(family(r#"<w:rFonts w:asciiTheme="minorHAnsi" w:ascii="Arial"/>"#).as_deref(), Some("Calibri"));
        assert_eq!(family(r#"<w:rFonts w:ascii="Arial"/>"#).as_deref(), Some("Arial"));
        // A reference with no face in the theme falls back to the literal name, and alone it names no family.
        assert_eq!(family(r#"<w:rFonts w:asciiTheme="majorHAnsi" w:ascii="Arial"/>"#).as_deref(), Some("Arial"));
        assert_eq!(family(r#"<w:rFonts w:asciiTheme="majorHAnsi"/>"#), None);
    }

    #[test]
    fn a_written_font_drops_the_theme_reference_it_replaces() {
        let mut parts = vec![Part {
            key: "w:rFonts".into(),
            rank: 2,
            bytes: br#"<w:rFonts w:asciiTheme="minorHAnsi" w:cstheme="minorBidi" w:ascii="Calibri"/>"#.to_vec(),
        }];
        let original = parts.clone();
        // A Latin font choice (`font_cs`) writes ascii, hAnsi and cs; the East Asian slot is not named.
        let direct = BTreeSet::from(["font_family".to_string(), "font_cs".to_string()]);
        let style = Style { font_family: "Arial".into(), ..Style::default() };
        apply_run_props(&mut parts, &direct, &style, &RunProps::default()).unwrap();
        let written = String::from_utf8(parts[0].bytes.clone()).unwrap();
        assert!(!written.contains("Theme") && !written.contains("cstheme"), "theme reference left behind: {written}");
        assert!(written.contains(r#"w:ascii="Arial""#) && written.contains(r#"w:cs="Arial""#) && !written.contains("eastAsia"), "{written}");
        // Without it (a Korean font's Latin face) the complex-script slot stays as written.
        let mut parts = original;
        apply_run_props(&mut parts, &BTreeSet::from(["font_family".to_string()]), &style, &RunProps::default()).unwrap();
        let written = String::from_utf8(parts[0].bytes.clone()).unwrap();
        assert!(written.contains(r#"w:cstheme="minorBidi""#) && !written.contains("asciiTheme"), "{written}");
    }

    #[test]
    fn run_props_parse_modelled_children_and_ignore_the_rest() {
        let xml = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:rPr><w:rFonts w:ascii=\"Arial\" w:eastAsia=\"Malgun Gothic\"/><w:b/><w:i w:val=\"0\"/><w:sz w:val=\"32\"/><w:color w:val=\"17365D\"/><w:dstrike/></w:rPr></w:document>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let rpr = doc.root_element().first_element_child();
        let props = RunProps::parse(rpr, &Theme::default());
        assert_eq!(props.font_family.as_deref(), Some("Arial"));
        assert_eq!(props.bold, Some(true));
        assert_eq!(props.italic, Some(false));
        assert_eq!(props.font_size, Some(16 * 12_700));
        assert_eq!(props.color.as_deref(), Some("#17365D"));
        assert_eq!(props.direct().len(), 6);
        assert!(props.direct().contains("east_asia_family"), "the East Asian slot is direct too");
    }

    /// Word 16, 9th round `thm/precedence` text (word-layout-model-9.jsonl, §4.10): `w:themeColor` wins over `w:val` (P01), a shade
    /// or tint without it is ignored (P02 to P04), a tint wins over a shade (P05), and `auto` beside a theme colour is the theme
    /// colour (P06). No theme part: the Office theme.
    #[test]
    fn word_16_run_theme_colours_win_over_the_value() {
        let color = |attrs: &str| {
            let xml = format!(r#"<w:rPr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:color {attrs}/></w:rPr>"#);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            RunProps::parse(Some(doc.root_element()), &Theme::default()).color
        };
        for (attrs, word) in [
            (r#"w:val="FF00FF" w:themeColor="accent1""#, "#4472C4"),
            (r#"w:val="FF00FF" w:themeShade="80""#, "#FF00FF"),
            (r#"w:val="4472C4" w:themeShade="80""#, "#4472C4"),
            (r#"w:val="4472C4" w:themeTint="66""#, "#4472C4"),
            (r#"w:val="FF00FF" w:themeColor="accent1" w:themeShade="80" w:themeTint="66""#, "#B4C6E7"),
            (r#"w:val="auto" w:themeColor="accent1" w:themeShade="80""#, "#1F3864"),
        ] {
            assert_eq!(color(attrs).as_deref(), Some(word), "{attrs}");
        }
        assert_eq!(color(r#"w:val="FF0000" w:themeColor="accent9""#).as_deref(), Some("#FF0000"), "an unknown name leaves w:val");
        assert_eq!(color(r#"w:themeColor="text2" w:themeTint="99""#).as_deref(), Some("#8496B0"), "no w:val");
    }

    /// Saving a run whose colour is not edited keeps its `w:color` as written (the theme colour, its shade and tint, and `w:val`);
    /// an edited colour is written as `w:val` alone.
    #[test]
    fn an_unedited_theme_colour_is_saved_as_written() {
        let element = r#"<w:color w:val="FF00FF" w:themeColor="accent1" w:themeShade="80"/>"#;
        let xml = format!(r#"<w:rPr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{element}</w:rPr>"#);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let original = RunProps::parse(Some(doc.root_element()), &Theme::default());
        assert_eq!(original.color.as_deref(), Some("#1F3864"));
        let direct = BTreeSet::from(["color".to_string()]);
        let written = |color: &str| {
            let mut parts = vec![Part { key: "w:color".into(), rank: 19, bytes: element.as_bytes().to_vec() }];
            apply_run_props(&mut parts, &direct, &Style { color: color.into(), ..Style::default() }, &original).unwrap();
            String::from_utf8(parts[0].bytes.clone()).unwrap()
        };
        assert_eq!(written("#1F3864"), element);
        assert_eq!(written("#FF0000"), r#"<w:color w:val="FF0000"/>"#);
    }

    #[test]
    fn text_highlight_reads_as_a_word_colour_and_is_written_in_schema_order() {
        let xml = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:rPr><w:b/><w:highlight w:val=\"yellow\"/></w:rPr></w:document>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let original = RunProps::parse(doc.root_element().first_element_child(), &Theme::default());
        assert_eq!(original.highlight.as_deref(), Some("#FFFF00"));
        assert_eq!(original.direct(), BTreeSet::from(["bold".to_string(), "highlight".to_string()]));
        let none = roxmltree::Document::parse("<w:rPr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:highlight w:val=\"none\"/></w:rPr>").unwrap();
        assert_eq!(RunProps::parse(Some(none.root_element()), &Theme::default()).highlight, None);
        assert_eq!(highlight_model("none"), None);
        assert_eq!(highlight_file("#FFFF00"), Some("yellow"));
        assert_eq!(highlight_file("#FF8000"), None);
        // Word's dark highlights (ECMA-376), and the values this product used before, which still name them.
        assert_eq!(highlight_model("darkBlue").as_deref(), Some("#00008B"));
        assert_eq!(highlight_model("lightGray").as_deref(), Some("#D3D3D3"));
        assert_eq!(highlight_file("#00008B"), Some("darkBlue"));
        assert_eq!(highlight_file("#000080"), Some("darkBlue"));
        assert_eq!(highlight_file("#C0C0C0"), Some("lightGray"));
        // Written from the style, after the bold element and before the element of the next rank.
        let style = Style { fill: "#00FFFF".into(), ..Style::default() };
        let mut parts = vec![Part { key: "w:b".into(), rank: 3, bytes: b"<w:b/>".to_vec() }];
        apply_run_props(&mut parts, &BTreeSet::from(["highlight".to_string()]), &style, &RunProps::default()).unwrap();
        let written: Vec<&str> = parts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(written, ["w:b", "w:highlight"]);
        assert_eq!(String::from_utf8(parts[1].bytes.clone()).unwrap(), "<w:highlight w:val=\"cyan\"/>");
        // A run that lost its direct highlight drops the element it had.
        apply_run_props(&mut parts, &BTreeSet::new(), &Style::default(), &original).unwrap();
        assert!(!parts.iter().any(|p| p.key == "w:highlight"));
    }

    #[test]
    fn para_props_map_spacing_lines_and_alignment() {
        let xml = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:pPr><w:jc w:val=\"both\"/><w:spacing w:before=\"240\" w:after=\"120\" w:line=\"360\" w:lineRule=\"auto\"/><w:ind w:left=\"720\"/></w:pPr></w:document>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let props = ParaProps::parse(doc.root_element().first_element_child());
        assert_eq!(props.align.as_deref(), Some("justify"));
        assert_eq!(props.space_before, Some(240 * 635));
        assert_eq!(props.space_after, Some(120 * 635));
        assert_eq!(props.line_spacing, Some(-360));
        // w:left is a block indent, not the first-line indent the model stores; it is left in the XML.
        assert_eq!(props.indent, None);
        let hanging = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:pPr><w:ind w:firstLine=\"720\"/></w:pPr></w:document>";
        let doc = roxmltree::Document::parse(hanging).unwrap();
        assert_eq!(ParaProps::parse(doc.root_element().first_element_child()).indent, Some(720 * 635));
    }

    #[test]
    fn page_break_before_reads_on_off_values_and_is_direct_when_present() {
        let ns = crate::tree::NS_W;
        let parse = |ppr: &str| {
            let xml = format!("<w:document xmlns:w=\"{ns}\"><w:pPr>{ppr}</w:pPr></w:document>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            ParaProps::parse(doc.root_element().first_element_child())
        };
        assert_eq!(parse("<w:pageBreakBefore/>").page_break_before, Some(true));
        assert_eq!(parse("<w:pageBreakBefore w:val=\"1\"/>").page_break_before, Some(true));
        assert_eq!(parse("<w:pageBreakBefore w:val=\"0\"/>").page_break_before, Some(false));
        assert_eq!(parse("<w:pageBreakBefore w:val=\"false\"/>").page_break_before, Some(false));
        assert_eq!(parse("<w:pageBreakBefore w:val=\"off\"/>").page_break_before, Some(false));
        assert_eq!(parse("<w:jc w:val=\"left\"/>").page_break_before, None);
        let on = parse("<w:pageBreakBefore/>");
        assert!(on.direct().contains("page_break_before"));
        assert!(!parse("<w:jc w:val=\"left\"/>").direct().contains("page_break_before"));
    }

    #[test]
    fn widow_control_reads_on_off_values() {
        let ns = crate::tree::NS_W;
        let parse = |ppr: &str| {
            let xml = format!("<w:document xmlns:w=\"{ns}\"><w:pPr>{ppr}</w:pPr></w:document>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            ParaProps::parse(doc.root_element().first_element_child())
        };
        assert_eq!(parse("<w:widowControl/>").widow_control, Some(true));
        assert_eq!(parse("<w:widowControl w:val=\"1\"/>").widow_control, Some(true));
        assert_eq!(parse("<w:widowControl w:val=\"0\"/>").widow_control, Some(false));
        assert_eq!(parse("<w:widowControl w:val=\"false\"/>").widow_control, Some(false));
        assert_eq!(parse("<w:jc w:val=\"left\"/>").widow_control, None);
    }

    #[test]
    fn keep_next_reads_on_off_values() {
        let ns = crate::tree::NS_W;
        let parse = |ppr: &str| {
            let xml = format!("<w:document xmlns:w=\"{ns}\"><w:pPr>{ppr}</w:pPr></w:document>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            ParaProps::parse(doc.root_element().first_element_child())
        };
        assert_eq!(parse("<w:keepNext/>").keep_next, Some(true));
        assert_eq!(parse("<w:keepNext w:val=\"1\"/>").keep_next, Some(true));
        assert_eq!(parse("<w:keepNext w:val=\"0\"/>").keep_next, Some(false));
        assert_eq!(parse("<w:jc w:val=\"left\"/>").keep_next, None);
    }

    #[test]
    fn a_direct_multiple_survives_a_rewrite_until_its_percentage_changes() {
        let direct = BTreeSet::from(["line_spacing".to_string()]);
        let original = ParaProps { line_spacing: Some(-260), ..Default::default() };
        for (percent, expected) in [(108, "260"), (150, "360")] {
            let mut parts = Vec::new();
            let format = ParagraphFormat { line_spacing_percent: Some(percent), ..Default::default() };
            apply_para_props(&mut parts, &direct, &format, &original, &ListWrite::default(), &mut Vec::new()).unwrap();
            assert_eq!(tree::StartTag::parse(&parts[0].bytes).unwrap().get("w:line"), Some(expected));
        }
    }

    #[test]
    fn page_break_before_off_is_written_explicitly_and_on_is_written_in_schema_order() {
        let mut parts = vec![
            Part { key: "w:keepNext".into(), rank: 2, bytes: b"<w:keepNext/>".to_vec() },
            Part { key: "w:jc".into(), rank: 27, bytes: b"<w:jc w:val=\"left\"/>".to_vec() },
        ];
        let original = ParaProps::default();
        let mut format = ParagraphFormat { page_break_before: true, ..ParagraphFormat::default() };
        let direct: BTreeSet<String> = ["page_break_before".to_string()].into_iter().collect();
        let mut rounding = Vec::new();
        apply_para_props(&mut parts, &direct, &format, &original, &ListWrite::default(), &mut rounding).unwrap();
        let keys: Vec<&str> = parts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, vec!["w:keepNext", "w:pageBreakBefore", "w:jc"]);
        assert_eq!(parts[1].bytes, b"<w:pageBreakBefore/>".to_vec());

        format.page_break_before = false;
        apply_para_props(&mut parts, &direct, &format, &original, &ListWrite::default(), &mut rounding).unwrap();
        assert_eq!(parts[1].bytes, b"<w:pageBreakBefore w:val=\"0\"/>".to_vec());

        // A direct element that the model no longer marks direct is removed.
        let none = BTreeSet::new();
        let original_on = ParaProps { page_break_before: Some(true), ..ParaProps::default() };
        apply_para_props(&mut parts, &none, &format, &original_on, &ListWrite::default(), &mut rounding).unwrap();
        assert!(!parts.iter().any(|p| p.key == "w:pageBreakBefore"));
    }

    #[test]
    fn align_file_values_round_trip_model_names() {
        assert_eq!(align_value("justify"), "both");
        assert_eq!(align_value("center"), "center");
        assert_eq!(align_value("unknown"), "left");
    }
}

#[cfg(test)]
mod left_indent_tests {
    use super::*;
    use crate::styles::StyleTable;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    /// The `w:pPr` of a one-paragraph body with the given inner XML, parsed.
    fn ppr_of(inner: &str) -> ParaProps {
        let xml = format!(r#"<w:document xmlns:w="{W}"><w:body><w:p><w:pPr>{inner}</w:pPr></w:p></w:body></w:document>"#);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        ParaProps::parse(doc.descendants().find(|n| n.tag_name().name() == "pPr"))
    }

    #[test]
    fn at_least_and_exact_pitches_are_read_apart() {
        let at_least = ppr_of(r#"<w:spacing w:line="200" w:lineRule="atLeast"/>"#);
        assert!(at_least.line_at_least);
        assert_eq!(at_least.line_spacing, Some(10 * designllm_contracts::EMU_PER_PT));
        let exact = ppr_of(r#"<w:spacing w:line="200" w:lineRule="exact"/>"#);
        assert!(!exact.line_at_least);
        assert_eq!(exact.line_spacing, Some(10 * designllm_contracts::EMU_PER_PT));
        assert!(!ppr_of(r#"<w:spacing w:line="360" w:lineRule="auto"/>"#).line_at_least);
    }

    #[test]
    fn the_left_indent_is_kept_beside_the_model_indent() {
        let hanging = ppr_of(r#"<w:ind w:left="1440" w:hanging="720"/>"#);
        assert_eq!(hanging.left, Some(1440 * 635), "one twip is 635 EMU");
        assert_eq!(hanging.indent, Some(-720 * 635));
        let start = ppr_of(r#"<w:ind w:start="720" w:firstLine="360"/>"#);
        assert_eq!(start.left, Some(720 * 635));
        assert_eq!(start.indent, Some(360 * 635));
        assert_eq!(ppr_of(r#"<w:ind w:firstLine="360"/>"#).left, None);
    }

    #[test]
    fn a_style_supplies_the_left_indent_unless_the_paragraph_sets_its_own() {
        let xml = format!(
            r#"<w:styles xmlns:w="{W}">
                 <w:style w:type="paragraph" w:styleId="Indented"><w:name w:val="Indented"/>
                   <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:style>
                 <w:style w:type="paragraph" w:styleId="Child"><w:name w:val="Child"/><w:basedOn w:val="Indented"/></w:style>
               </w:styles>"#
        );
        let styles = StyleTable::parse(Some(xml.as_bytes())).unwrap();
        assert_eq!(styles.para_left(Some("Child"), &ParaProps::default()), Some(720 * 635));
        let own = ParaProps { left: Some(1440 * 635), ..ParaProps::default() };
        assert_eq!(styles.para_left(Some("Child"), &own), Some(1440 * 635));
        assert_eq!(styles.para_left(None, &ParaProps::default()), None);
    }

    /// `w:vertAlign` reads as a subscript run; a superscript written from the model is `w:vertAlign` again, and removed when
    /// the run is no longer set directly.
    #[test]
    fn vertical_alignment_reads_as_a_baseline_and_is_written_back() {
        let xml = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:rPr><w:vertAlign w:val=\"subscript\"/></w:rPr></w:document>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let original = RunProps::parse(doc.root_element().first_element_child(), &Theme::default());
        assert_eq!(original.baseline, Some(designllm_contracts::TextBaseline::Subscript));
        assert_eq!(original.direct(), BTreeSet::from(["baseline".to_string()]));
        let style = Style { baseline: Some(designllm_contracts::TextBaseline::Superscript), ..Style::default() };
        let mut parts = Vec::new();
        apply_run_props(&mut parts, &BTreeSet::from(["baseline".to_string()]), &style, &original).unwrap();
        let written = parts.iter().find(|p| p.key == "w:vertAlign").expect("written");
        assert!(String::from_utf8_lossy(&written.bytes).contains("superscript"));
        apply_run_props(&mut parts, &BTreeSet::new(), &Style::default(), &original).unwrap();
        assert!(parts.iter().all(|p| p.key != "w:vertAlign"), "removed when not set directly");
    }
}
