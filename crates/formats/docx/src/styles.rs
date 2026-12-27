//! Named styles from `word/styles.xml` and effective formatting.
//!
//! Effective run formatting is `direct > character style chain > paragraph style chain > defaults`
//! (ECMA-376 17.7.2). Named-style edits are stored as overrides on top of the original part, so the
//! original styles.xml stays the immutable source and the overrides are small JSON.

use std::collections::BTreeMap;

use designllm_contracts::{Diagnostic, DltResult, FlowStyleInfo, FlowStyleKind, LineRule, ParagraphFormat, Style, EMU_PER_PT};
use designllm_package::xml as bx;
use roxmltree::Node;
use serde::{Deserialize, Serialize};

use crate::diag;
use crate::model::LevelIndents;
use crate::props::{self, on_off, ParaProps, RunProps};
use crate::theme::Theme;
use crate::tree::{self, is_w, w_attr, StartTag, Tree};
use crate::units;

/// Font used when no part of the style chain names one (Calibri, the Office minor Latin font).
pub const FALLBACK_FONT: &str = "Calibri";
/// Word's face for the hAnsi slot when no level of the style hierarchy names one and the document has defaults (record 311).
const HANSI_DEFAULT: &str = "Times New Roman";
/// Font size used when no part of the style chain sets one (10 pt, the OOXML default).
pub const FALLBACK_FONT_SIZE: i64 = 10 * EMU_PER_PT;
/// Maximum depth of a `basedOn` chain before the chain is treated as cyclic.
const MAX_CHAIN: usize = 32;

/// The styles Word 16 applies to a package without a styles part: its Normal template's document defaults and Normal style (Korean
/// UI, as Word writes them when it saves such a document; tests/word-oracle/no_styles_defaults.py, bugs/docx-missing-styles-defaults.md).
/// ECMA-376 leaves these defaults to the application (Part 1 §17.7.5.3, §17.7.5.5). The template's theme fonts (minor Latin and East Asian,
/// both 맑은 고딕 in Korean Office) are written by name, as the package has no theme of them; no `w:sz` is Word's 10 pt.
pub(crate) const WORD_TEMPLATE_STYLES: &str = concat!(
    r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr>"#,
    r#"<w:rFonts w:ascii="맑은 고딕" w:eastAsia="맑은 고딕" w:hAnsi="맑은 고딕" w:cs="Times New Roman"/><w:kern w:val="2"/><w:szCs w:val="22"/>"#,
    r#"<w:lang w:val="en-US" w:eastAsia="ko-KR" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>"#,
    r#"<w:spacing w:after="160" w:line="259" w:lineRule="auto"/><w:jc w:val="both"/></w:pPr></w:pPrDefault></w:docDefaults>"#,
    r#"<w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/><w:qFormat/><w:pPr><w:widowControl w:val="0"/>"#,
    r#"<w:wordWrap w:val="0"/><w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/></w:pPr></w:style></w:styles>"#
);

#[derive(Clone, Debug, Default)]
pub struct StyleDef {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub based_on: Option<String>,
    /// The style of the paragraph Enter makes at the end of a paragraph of this style (`w:next`), when it names one.
    pub next: Option<String>,
    pub rpr: RunProps,
    pub ppr: ParaProps,
    /// Conditional formats of a table style (`w:tblStylePr`), by their `w:type`.
    pub conditional: BTreeMap<String, ConditionalFormat>,
    /// Rows per horizontal band (`w:tblStyleRowBandSize`), when the table style gives one.
    pub row_band: Option<usize>,
    /// Columns per vertical band (`w:tblStyleColBandSize`), when the table style gives one.
    pub col_band: Option<usize>,
    /// The table border edges the table style gives (`w:tblPr/w:tblBorders`).
    pub borders: TableBorderEdges,
    /// The row properties the table style gives (`w:trPr`).
    pub row: RowProps,
    /// The table indent the table style gives (`w:tblPr/w:tblInd`, EMU, see [`table_indent`]).
    pub indent: Option<i64>,
    /// The cell shading the table style gives every cell (`w:tcPr/w:shd`, see [`StyleTable::cell_shading`]).
    pub shading: Option<Shading>,
    /// The cell margins the table style gives (`w:tblPr/w:tblCellMar`, EMU): top, left, bottom, right, None for a side it does not
    /// give (see [`StyleTable::table_cell_margins`]).
    pub cell_margins: [Option<i64>; 4],
}

/// Word's cell margins of the style named "Normal Table", whatever the style itself gives: top, left, bottom, right in EMU (0, 108,
/// 0 and 108 twips; docs/office/word-layout-model.md §4.2, MAR2).
pub(crate) const NORMAL_TABLE_CELL_MARGINS: [i64; 4] = [0, 108 * 635, 0, 108 * 635];

/// The sides of a cell margin element (`w:tblCellMar`, `w:tcMar`) in EMU: top, left (or `start`), bottom, right (or `end`). A side
/// it does not give, or gives in a unit other than twips (`dxa`, or no `w:type`), is None.
pub(crate) fn cell_margin_sides(node: Option<roxmltree::Node<'_, '_>>) -> [Option<i64>; 4] {
    let Some(node) = node else { return [None; 4] };
    let side = |names: &[&str]| {
        tree::elements(node)
            .into_iter()
            .find(|n| names.iter().any(|name| is_w(*n, name)) && matches!(w_attr(*n, "type"), None | Some("dxa")))
            .and_then(|n| w_attr(n, "w").and_then(crate::units::parse_int))
            .and_then(|twips| crate::units::twips_to_emu(twips).ok())
    };
    [side(&["top"]), side(&["left", "start"]), side(&["bottom"]), side(&["right", "end"])]
}

/// The row properties of a table style (`w:style/w:trPr`) that apply to every row without its own value: `w:cantSplit` and
/// `w:tblHeader` (word-layout-model.md §4.2, TSTY). Word does not take the style's `w:trHeight`, so it is not read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowProps {
    pub cant_split: Option<bool>,
    pub header: Option<bool>,
}

impl RowProps {
    fn parse(tr_pr: Option<Node<'_, '_>>) -> Self {
        let Some(pr) = tr_pr else { return Self::default() };
        let flag = |name: &str| tree::elements(pr).into_iter().find(|n| is_w(*n, name)).map(|n| on_off(w_attr(n, "val")));
        Self { cant_split: flag("cantSplit"), header: flag("tblHeader") }
    }
}

/// The paragraph and run formatting of one conditional table-style format (`w:tblStylePr`), its row height
/// (`w:trPr/w:trHeight`), and its cell shading (`w:tcPr/w:shd`).
#[derive(Clone, Debug, Default)]
pub struct ConditionalFormat {
    pub ppr: ParaProps,
    pub rpr: RunProps,
    pub row_height: Option<designllm_flow::RowHeight>,
    pub shading: Option<Shading>,
}

/// A cell shading (`w:shd`) as written: its pattern (`w:val`), pattern colour (`w:color`) and background (`w:fill`), and their
/// theme colours (`w:themeColor` with `w:themeShade` / `w:themeTint`, `w:themeFill` with `w:themeFillShade` / `w:themeFillTint`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shading {
    pub val: Option<String>,
    pub color: Option<String>,
    pub fill: Option<String>,
    pub theme_color: Option<String>,
    pub theme_shade: Option<String>,
    pub theme_tint: Option<String>,
    pub theme_fill: Option<String>,
    pub theme_fill_shade: Option<String>,
    pub theme_fill_tint: Option<String>,
}

/// What one shading layer does to the cell colour of the layers below it (word-layout-model.md §4.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShadingPaint {
    /// `w:val="nil"`: no layer; the layers below show.
    Skip,
    /// An automatic or missing colour: no colour, and the layers below are cleared.
    Clear,
    /// A colour, `#RRGGBB`.
    Color(String),
}

impl Shading {
    pub fn parse(shd: Node<'_, '_>) -> Self {
        let attr = |name: &str| w_attr(shd, name).map(str::to_string);
        Self {
            val: attr("val"),
            color: attr("color"),
            fill: attr("fill"),
            theme_color: attr("themeColor"),
            theme_shade: attr("themeShade"),
            theme_tint: attr("themeTint"),
            theme_fill: attr("themeFill"),
            theme_fill_shade: attr("themeFillShade"),
            theme_fill_tint: attr("themeFillTint"),
        }
    }

    /// The `w:shd` of the `w:tcPr` child of `parent` (a `w:style` or `w:tblStylePr`).
    fn of_tc_pr(parent: Node<'_, '_>) -> Option<Self> {
        let tc_pr = tree::elements(parent).into_iter().find(|n| is_w(*n, "tcPr"))?;
        tree::elements(tc_pr).into_iter().find(|n| is_w(*n, "shd")).map(Self::parse)
    }

    /// The colour the shading paints. Word 16 (TSHD, TS8): `solid` is `w:color`; `clear` is `w:fill` and does not use `w:color`;
    /// a pattern is one colour between `w:fill` and `w:color` ([`pattern_share`]), each channel
    /// `fill + round((color − fill) · share)` with a half rounded away from zero (pct10 of 000000 on FFFFFF is E5E5E5). A pattern
    /// without a pattern colour, or an unknown `w:val`, takes `w:fill`. `auto`, a missing colour, or one that is not six hexadecimal
    /// digits is no colour. `nil` is no layer here (a cell's own shading); a table-style layer reads it with [`Shading::style_paint`].
    /// A theme colour (`w:themeFill`, `w:themeColor`, with its shade or tint, through `theme`) wins over `w:fill` / `w:color`, `auto`
    /// too; a shade or tint without a theme colour is ignored, and a pattern mixes the themed colours (Word 16, 9th round
    /// `thm/precedence`, word-layout-model.md §4.10).
    pub fn paint(&self, theme: &Theme) -> ShadingPaint {
        fn hex(value: Option<&str>) -> Option<u32> {
            let value = value?;
            (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(value, 16).ok())?
        }
        let themed = |name: &Option<String>, shade: &Option<String>, tint: &Option<String>| {
            name.as_deref().and_then(|name| theme.color_with(name, shade.as_deref(), tint.as_deref()))
        };
        let fill = themed(&self.theme_fill, &self.theme_fill_shade, &self.theme_fill_tint).or_else(|| self.fill.clone());
        let color = themed(&self.theme_color, &self.theme_shade, &self.theme_tint).or_else(|| self.color.clone());
        let rgb = |value: u32| ShadingPaint::Color(format!("#{value:06X}"));
        let (fill, color) = (hex(fill.as_deref()), hex(color.as_deref()));
        match self.val.as_deref() {
            Some("nil") => ShadingPaint::Skip,
            Some("solid") => color.map_or(ShadingPaint::Clear, rgb),
            Some(val) => match (pattern_share(val), fill, color) {
                (Some((num, den)), Some(fill), Some(color)) => {
                    let channel = |shift: u32| {
                        let (below, over) = (i64::from((fill >> shift) & 0xFF), i64::from((color >> shift) & 0xFF));
                        let part = (over - below) * num;
                        let rounded = (2 * part.abs() + den) / (2 * den);
                        u32::try_from(below + part.signum() * rounded).unwrap_or(0).min(0xFF)
                    };
                    rgb((channel(16) << 16) | (channel(8) << 8) | channel(0))
                }
                _ => fill.map_or(ShadingPaint::Clear, rgb),
            },
            None => fill.map_or(ShadingPaint::Clear, rgb),
        }
    }

    /// The colour a table-style layer (the style's own `w:tcPr/w:shd` or a conditional format's) paints. As [`Shading::paint`],
    /// except that `nil` clears the cell, the layers below included (word-layout-model.md §4.14 TS8, U39).
    pub fn style_paint(&self, theme: &Theme) -> ShadingPaint {
        if self.val.as_deref() == Some("nil") {
            ShadingPaint::Clear
        } else {
            self.paint(theme)
        }
    }
}

/// The share of the pattern colour in the one colour Word 16 paints for the pattern `val`, as (numerator, denominator); None for
/// a value that is not a pattern (`clear`, `solid`, `nil`, unknown). `pctN` is N % (`pct12`, `pct37`, `pct62` and `pct87` are
/// 12.5, 37.5, 62.5 and 87.5 %), measured (TS8). Word draws a stripe or cross as a 0.96 pt tile; the product paints its measured
/// mean at 72 dpi (owner decision, word-layout-model.md §4.14): the dark share of 255 of 000000 on FFFFFF, the same for red on blue.
fn pattern_share(val: &str) -> Option<(i64, i64)> {
    const STRIPES: [(&str, i64); 12] = [
        ("horzStripe", 150),
        ("vertStripe", 150),
        ("reverseDiagStripe", 132),
        ("diagStripe", 137),
        ("horzCross", 132),
        ("diagCross", 192),
        ("thinHorzStripe", 44),
        ("thinVertStripe", 44),
        ("thinReverseDiagStripe", 71),
        ("thinDiagStripe", 68),
        ("thinHorzCross", 80),
        ("thinDiagCross", 112),
    ];
    if let Some(percent) = val.strip_prefix("pct").and_then(|n| n.parse::<i64>().ok()).filter(|n| (1..100).contains(n)) {
        let half = if matches!(percent, 12 | 37 | 62 | 87) { 5 } else { 0 };
        return Some((percent * 10 + half, 1000));
    }
    STRIPES.iter().find(|(name, _)| *name == val).map(|&(_, dark)| (dark, 255))
}

/// The row height of a `w:trPr` (`w:trHeight`, twips). A missing `w:hRule` is `atLeast` (ECMA-376); `auto`, a zero value, or a
/// value that is not a whole number of twips is no height.
pub fn tr_height(tr_pr: Node<'_, '_>) -> Option<designllm_flow::RowHeight> {
    let height = tree::elements(tr_pr).into_iter().find(|n| is_w(*n, "trHeight"))?;
    let value = w_attr(height, "val").and_then(units::parse_int).filter(|v| *v > 0)?;
    let rule = match w_attr(height, "hRule") {
        Some("exact") => designllm_flow::RowHeightRule::Exact,
        Some("auto") => return None,
        _ => designllm_flow::RowHeightRule::AtLeast,
    };
    Some(designllm_flow::RowHeight { rule, value: units::twips_to_emu(value).ok()? })
}

/// One line of a border edge (`w:tblBorders`, `w:tcBorders`): its colour (`#RRGGBB`), the width in EMU of one drawn line
/// (`w:sz` / 8 pt), and the width the line takes in the row layout (`layout`, word-layout-model.md §4.2 BW, STYLE).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BorderLine {
    pub color: String,
    pub width: i64,
    pub layout: i64,
}

/// The layout width of a line of `w:val` `val` whose drawn line is `width` EMU wide: `double` is three widths (line, gap, line),
/// `thinThickSmallGap` the width and 1.5 pt (Word 16, STYLE); single, thick, dotted, dashed, and the line types not measured, the
/// width.
fn border_layout_width(val: Option<&str>, width: i64) -> i64 {
    match val {
        Some("double") => width.saturating_mul(3),
        Some("thinThickSmallGap") => width.saturating_add(19_050),
        _ => width,
    }
}

/// The edges of a table border (`w:tblBorders`) by element name (`top`, `left`, `bottom`, `right`, `insideH`, `insideV`). An edge
/// drawn with no line (`nil` or `none`) is None: it overrides the line the table style gives that edge.
pub type TableBorderEdges = BTreeMap<String, Option<BorderLine>>;

/// The edges of the `w:tblBorders` of a `w:tblPr`. `start` and `end` are read as `left` and `right`. Word uses automatic
/// colour when it is absent, so the line still counts towards row height (word-nts-composite-model.md).
pub fn table_border_edges(tbl_pr: Option<Node<'_, '_>>) -> TableBorderEdges {
    border_edges(tbl_pr, "tblBorders")
}

/// The table indent of a `w:tblPr` (`w:tblInd`) in EMU, None when it gives none. Only twips (`w:type="dxa"` or no type) are read;
/// an indent in another unit is 0 (not measured, word-layout-model.md §6 U28).
pub fn table_indent(tbl_pr: Option<Node<'_, '_>>) -> Option<i64> {
    let ind = tbl_pr.and_then(|pr| tree::elements(pr).into_iter().find(|n| is_w(*n, "tblInd")))?;
    if !matches!(w_attr(ind, "type"), None | Some("dxa")) {
        return Some(0);
    }
    Some(w_attr(ind, "w").and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok()).unwrap_or(0))
}

/// The edges of the border element `tag` (`tblBorders` of a `w:tblPr` or `w:tblPrEx`, `tcBorders` of a `w:tcPr`) of `parent`,
/// read as [`table_border_edges`] reads them.
pub fn border_edges(parent: Option<Node<'_, '_>>, tag: &str) -> TableBorderEdges {
    let mut edges = TableBorderEdges::new();
    let Some(borders) = parent.and_then(|pr| tree::elements(pr).into_iter().find(|n| is_w(*n, tag))) else { return edges };
    for edge in tree::elements(borders) {
        let name = match edge.tag_name().name() {
            "start" => "left",
            "end" => "right",
            other => other,
        };
        let val = w_attr(edge, "val");
        if matches!(val, Some("nil" | "none")) {
            edges.insert(name.to_string(), None);
            continue;
        }
        let color = units::color_model(w_attr(edge, "color").unwrap_or("auto"));
        let size = w_attr(edge, "sz").and_then(units::parse_int);
        if let (Some(color), Some(size)) = (color, size) {
            // `w:sz` is in eighths of a point.
            let width = ((size * 12_700) + 4) / 8;
            edges.insert(name.to_string(), Some(BorderLine { color, width, layout: border_layout_width(val, width) }));
        }
    }
    edges
}

/// Word's East Asian face for text no level names one in, in a theme that names no minor East Asian face (§4.42 `theme_noea`).
const UNNAMED_EAST_ASIA: &str = "바탕";

#[derive(Clone, Debug, Default)]
pub struct StyleTable {
    pub defaults_rpr: RunProps,
    pub defaults_ppr: ParaProps,
    pub styles: BTreeMap<String, StyleDef>,
    /// `styleId` of the default paragraph style (`w:default="1"`), if declared.
    pub default_paragraph: Option<String>,
    /// `styleId` of the default table style (`w:type="table"` with `w:default="1"`), used by a table without `w:tblStyle`.
    pub default_table: Option<String>,
    /// Font scheme of the document theme, for theme font references.
    pub theme: Theme,
    /// The kinsoku lists of the document's settings (`engine::load_original`), for [`StyleTable::para_word_breaks`].
    pub kinsoku: Option<std::sync::Arc<designllm_flow::KinsokuLists>>,
    /// The settings turn on `w:balanceSingleByteDoubleByteWidth` (`engine::load_original`): every run's
    /// `TextShaping::balanced_spaces`.
    pub balanced_spaces: bool,
    /// The styles part has a `w:rPrDefault`. Without one Word takes the Normal template's (theme minor fonts; record 311,
    /// bugs/docx-missing-styles-defaults.md).
    pub has_rpr_default: bool,
    /// The face Word draws East Asian text in when no level of the run names one (`w:eastAsia`): the theme's minor East Asian face
    /// (`a:ea`, else the Hangul face), 바탕 when the theme names neither, 맑은 고딕 without a theme part (Word 16 on Korean Windows,
    /// the default `w:lang w:eastAsia` notwithstanding; docs/office/word-layout-model.md §4.42, bugs/docx-east-asian-fallback.md).
    /// Set by [`StyleTable::parse_as_word`] only.
    pub unnamed_east_asia: Option<String>,
}

/// The table style a table names (`w:tblStyle`) and its conditional-format switches (`w:tblLook`). A switch the
/// `w:tblLook` does not give is off; banding is on unless `noHBand` or `noVBand` is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableLook {
    /// `styleId` named by `w:tblStyle`; None takes the default table style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default)]
    pub first_row: bool,
    #[serde(default)]
    pub last_row: bool,
    #[serde(default)]
    pub first_col: bool,
    #[serde(default)]
    pub last_col: bool,
    #[serde(default)]
    pub no_h_band: bool,
    #[serde(default)]
    pub no_v_band: bool,
}

impl TableLook {
    /// Reads `w:tblStyle` and `w:tblLook` of a `w:tblPr`. An attribute of `w:tblLook` wins over its hexadecimal
    /// `w:val`, whose bits are 0x0020 first row, 0x0040 last row, 0x0080 first column, 0x0100 last column,
    /// 0x0200 no horizontal banding and 0x0400 no vertical banding.
    pub fn parse(tbl_pr: Option<Node<'_, '_>>) -> Self {
        let Some(pr) = tbl_pr else { return Self::default() };
        let children = tree::elements(pr);
        let style = children.iter().copied().find(|n| is_w(*n, "tblStyle")).and_then(|n| w_attr(n, "val")).map(str::to_string);
        let look = children.iter().copied().find(|n| is_w(*n, "tblLook"));
        let bits = look.and_then(|n| w_attr(n, "val")).and_then(|v| u32::from_str_radix(v.trim(), 16).ok()).unwrap_or(0);
        let flag = |attr: &str, bit: u32| match look.and_then(|n| w_attr(n, attr)) {
            Some(value) => on_off(Some(value)),
            None => bits & bit != 0,
        };
        Self {
            style,
            first_row: flag("firstRow", 0x0020),
            last_row: flag("lastRow", 0x0040),
            first_col: flag("firstColumn", 0x0080),
            last_col: flag("lastColumn", 0x0100),
            no_h_band: flag("noHBand", 0x0200),
            no_v_band: flag("noVBand", 0x0400),
        }
    }

    /// The switches Word 16 uses for the table style of a table: its cell shading (word-layout-model.md §4.9, TSHD) and its run and
    /// paragraph formatting (§4.14, TS8, U35). No `w:tblLook` is 04A0 (first row, first column, horizontal bands). When any of the
    /// six attributes is present, `w:val` is ignored and a missing attribute is on. Otherwise the bits of `w:val` give the switches,
    /// as in [`TableLook::parse`], which the style's first-row height keeps (`table_rows`, TSTY).
    pub fn word_shading(tbl_pr: Option<Node<'_, '_>>) -> Self {
        const ATTRIBUTES: [&str; 6] = ["firstRow", "lastRow", "firstColumn", "lastColumn", "noHBand", "noVBand"];
        let look = tbl_pr.and_then(|pr| tree::elements(pr).into_iter().find(|n| is_w(*n, "tblLook")));
        let style = Self::parse(tbl_pr).style;
        let Some(look) = look else {
            return Self { style, first_row: true, first_col: true, no_v_band: true, ..Self::default() };
        };
        if !ATTRIBUTES.iter().any(|name| w_attr(look, name).is_some()) {
            return Self::parse(tbl_pr);
        }
        let flag = |name: &str| w_attr(look, name).is_none_or(|value| on_off(Some(value)));
        Self {
            style,
            first_row: flag("firstRow"),
            last_row: flag("lastRow"),
            first_col: flag("firstColumn"),
            last_col: flag("lastColumn"),
            no_h_band: flag("noHBand"),
            no_v_band: flag("noVBand"),
        }
    }
}

/// The table style formatting that reaches the paragraphs of one table: the layers of its table style, lowest
/// precedence first. A paragraph style or direct formatting overrides a layer, and document defaults sit below all.
#[derive(Clone, Debug, Default)]
pub struct CellStyle<'a> {
    ppr: Vec<&'a ParaProps>,
    rpr: Vec<&'a RunProps>,
}

/// The first table style layer, highest precedence first, that gives a paragraph value.
fn table_para<T>(table: Option<&CellStyle<'_>>, get: impl Fn(&ParaProps) -> Option<T>) -> Option<T> {
    table?.ppr.iter().rev().find_map(|p| get(p))
}

fn table_run<T>(table: Option<&CellStyle<'_>>, get: impl Fn(&RunProps) -> Option<T>) -> Option<T> {
    table?.rpr.iter().rev().find_map(|r| get(r))
}

/// Where a cell lies in its table: its first and last grid row and column (both inclusive, so a merged cell spans
/// more than one), the table's row and column counts, and the cell's number among the `w:tc` of its row (`index`, from 0) and
/// their count (`count`). A `w:tc` that continues a vertical merge from above counts there, as one cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPlace {
    pub row: usize,
    pub row_end: usize,
    pub col: usize,
    pub col_end: usize,
    pub rows: usize,
    pub cols: usize,
    pub index: usize,
    pub count: usize,
}

/// Moves `col` past the grid columns of row `r` that cells of the rows above cover (`covered` gives the first row and the number
/// of the covering cell), up to `last`, and counts each such cell once in `index`: the file writes one continuing `w:tc` for it.
fn skip_merged_from_above(covered: &[Option<(usize, usize)>], r: usize, col: &mut usize, index: &mut usize, last: usize) {
    let mut cell = None;
    while *col < last {
        match covered[*col] {
            Some(origin) if origin.0 < r => {
                if cell != Some(origin) {
                    cell = Some(origin);
                    *index += 1;
                }
                *col += 1;
            }
            _ => break,
        }
    }
}

/// The place of each cell of a table, row by row, from each cell's column span and row span. `cells[r]` lists the
/// cells of row `r` that the XML gives a model cell (a vertically merged cell below its origin is not one of them). A
/// column that the row above covers by a vertical merge is skipped, as in the file, and counts as one cell of the row.
pub fn table_places(cells: &[Vec<(usize, usize)>], cols: usize) -> Vec<Vec<CellPlace>> {
    let rows = cells.len();
    let cols_len = cols.max(1);
    let mut covered: Vec<Vec<Option<(usize, usize)>>> = vec![vec![None; cols_len]; rows];
    let mut out = Vec::with_capacity(rows);
    for (r, row) in cells.iter().enumerate() {
        let mut col = 0;
        let mut index = 0;
        let mut placed = Vec::with_capacity(row.len());
        for (number, &(span, row_span)) in row.iter().enumerate() {
            skip_merged_from_above(&covered[r], r, &mut col, &mut index, cols_len - 1);
            let col_end = (col + span.max(1) - 1).min(cols_len - 1);
            let row_end = (r + row_span.max(1) - 1).min(rows - 1);
            placed.push(CellPlace { row: r, row_end, col, col_end, rows, cols: cols_len, index, count: 0 });
            index += 1;
            for covered_row in covered.iter_mut().take(row_end + 1).skip(r) {
                for cell in covered_row.iter_mut().take(col_end + 1).skip(col) {
                    *cell = Some((r, number));
                }
            }
            col = col_end + 1;
        }
        // The cells the rows above continue after the last model cell of this row.
        skip_merged_from_above(&covered[r], r, &mut col, &mut index, cols_len);
        for place in &mut placed {
            place.count = index;
        }
        out.push(placed);
    }
    out
}

/// What the table style chain gives the band numbering: its band sizes (the most derived that gives one), and whether it defines
/// a `firstRow`, `lastRow`, `firstCol` and `lastCol` conditional format (`w:tblStylePr`, whatever it sets).
#[derive(Clone, Copy, Debug, Default)]
struct Banding {
    row_band: Option<usize>,
    col_band: Option<usize>,
    first_row: bool,
    last_row: bool,
    first_col: bool,
    last_col: bool,
}

impl Banding {
    fn of(chain: &[&StyleDef]) -> Self {
        let defines = |name: &str| chain.iter().any(|def| def.conditional.contains_key(name));
        Self {
            row_band: chain.iter().find_map(|def| def.row_band),
            col_band: chain.iter().find_map(|def| def.col_band),
            first_row: defines("firstRow"),
            last_row: defines("lastRow"),
            first_col: defines("firstCol"),
            last_col: defines("lastCol"),
        }
    }
}

/// The conditional formats that reach a cell, lowest precedence first, for its shading and its run and paragraph formatting alike
/// (word-layout-model.md §4.9 TSHD, §4.14 TS8): horizontal band, vertical band, column, row, corner. `wholeTable` is not among them
/// (U45). A band needs the band size of the style chain; without one there is no band. Band numbers skip a first or last row or
/// column only when its switch is on and the chain defines its conditional format (U36). Rows are numbered by the cell's first row
/// (a vertical merge takes the conditions of its first cell, U40), columns by the cell's number among the `w:tc` of its row.
fn shading_conditions(look: &TableLook, place: CellPlace, banding: Banding) -> Vec<&'static str> {
    let CellPlace { row, rows, index, count, .. } = place;
    let mut names = Vec::new();
    let band = |at: usize, first_out: bool, last_out: bool, count: usize, size: usize| {
        let (first_out, last_out) = (usize::from(first_out), usize::from(last_out));
        (at >= first_out && at + last_out < count).then(|| ((at - first_out) / size).is_multiple_of(2))
    };
    let (first_row, last_row) = (look.first_row && banding.first_row, look.last_row && banding.last_row);
    if let Some(first) = banding.row_band.filter(|_| !look.no_h_band).and_then(|size| band(row, first_row, last_row, rows, size)) {
        names.push(if first { "band1Horz" } else { "band2Horz" });
    }
    let (first_col, last_col) = (look.first_col && banding.first_col, look.last_col && banding.last_col);
    if let Some(first) = banding.col_band.filter(|_| !look.no_v_band).and_then(|size| band(index, first_col, last_col, count, size)) {
        names.push(if first { "band1Vert" } else { "band2Vert" });
    }
    edge_conditions(look, place, &mut names);
    names
}

/// The column, row and corner formats of a cell, lowest precedence first: lastCol, firstCol, lastRow, firstRow, then the corners.
/// The first and last column are the first and last `w:tc` of the row; the row is the cell's first row. A first row (column) is not
/// also the last one: in a one-row table with `firstRow` on, `lastRow` does not apply (TS8, U34). A corner needs both its row and
/// its column.
fn edge_conditions(look: &TableLook, place: CellPlace, names: &mut Vec<&'static str>) {
    let CellPlace { row, rows, index, count, .. } = place;
    let first_row = look.first_row && row == 0;
    let last_row = look.last_row && row + 1 == rows && !first_row;
    let first_col = look.first_col && index == 0;
    let last_col = look.last_col && index + 1 == count && !first_col;
    for (on, name) in [
        (last_col, "lastCol"),
        (first_col, "firstCol"),
        (last_row, "lastRow"),
        (first_row, "firstRow"),
        (last_row && last_col, "seCell"),
        (last_row && first_col, "swCell"),
        (first_row && last_col, "neCell"),
        (first_row && first_col, "nwCell"),
    ] {
        if on {
            names.push(name);
        }
    }
}

/// Named-style edits recorded against the original styles.xml.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StyleOverride {
    pub rpr: RunProps,
    pub ppr: ParaProps,
}

pub type Overrides = BTreeMap<String, StyleOverride>;

fn is_paragraph_style(kind: &str) -> bool {
    kind.is_empty() || kind == "paragraph"
}

impl StyleTable {
    /// Parses styles.xml without a theme part: theme font references then take their literal names.
    pub fn parse(bytes: Option<&[u8]>) -> DltResult<Self> {
        Self::parse_with_theme(bytes, None)
    }

    /// Parses styles.xml with the document theme (`theme1.xml`), which resolves theme font references. A missing
    /// styles part yields an empty table (all defaults).
    pub fn parse_with_theme(bytes: Option<&[u8]>, theme_bytes: Option<&[u8]>) -> DltResult<Self> {
        Self::parse_with(bytes, Theme::parse(theme_bytes)?)
    }

    /// [`StyleTable::parse_with_theme`] as Word opens a document: without a theme part its theme references resolve through Word's
    /// own theme ([`Theme::word_default`], word-font-model.md §4.5).
    pub fn parse_as_word(bytes: Option<&[u8]>, theme_bytes: Option<&[u8]>) -> DltResult<Self> {
        let mut table = Self::parse_with(bytes, match theme_bytes {
            Some(theme) => Theme::parse(Some(theme))?,
            None => Theme::word_default(),
        })?;
        table.unnamed_east_asia = Some(table.theme.resolve("minorEastAsia").unwrap_or(UNNAMED_EAST_ASIA).to_string());
        Ok(table)
    }

    fn parse_with(bytes: Option<&[u8]>, theme: Theme) -> DltResult<Self> {
        let Some(bytes) = bytes else { return Ok(Self { theme, ..Self::default() }) };
        let tree = Tree::parse(bytes)?;
        let root = tree.root();
        let mut table = Self { theme, ..Self::default() };
        for child in tree::elements(root) {
            if is_w(child, "docDefaults") {
                for part in tree::elements(child) {
                    if is_w(part, "rPrDefault") {
                        table.has_rpr_default = true;
                        let rpr = tree::elements(part).into_iter().find(|n| is_w(*n, "rPr"));
                        table.defaults_rpr = RunProps::parse(rpr, &table.theme);
                    } else if is_w(part, "pPrDefault") {
                        let ppr = tree::elements(part).into_iter().find(|n| is_w(*n, "pPr"));
                        table.defaults_ppr = ParaProps::parse(ppr);
                    }
                }
            } else if is_w(child, "style") {
                let id = w_attr(child, "styleId").unwrap_or_default().to_string();
                if id.is_empty() {
                    continue;
                }
                let kind = w_attr(child, "type").unwrap_or_default().to_string();
                let is_default = w_attr(child, "default") == Some("1") || w_attr(child, "default") == Some("true");
                if is_paragraph_style(&kind) && is_default && table.default_paragraph.is_none() {
                    table.default_paragraph = Some(id.clone());
                }
                if kind == "table" && is_default && table.default_table.is_none() {
                    table.default_table = Some(id.clone());
                }
                let name = tree::elements(child)
                    .into_iter()
                    .find(|n| is_w(*n, "name"))
                    .and_then(|n| w_attr(n, "val"))
                    .unwrap_or(&id)
                    .to_string();
                let based_on = tree::elements(child)
                    .into_iter()
                    .find(|n| is_w(*n, "basedOn"))
                    .and_then(|n| w_attr(n, "val"))
                    .map(str::to_string);
                let next = tree::elements(child)
                    .into_iter()
                    .find(|n| is_w(*n, "next"))
                    .and_then(|n| w_attr(n, "val"))
                    .map(str::to_string);
                let rpr = RunProps::parse(tree::elements(child).into_iter().find(|n| is_w(*n, "rPr")), &table.theme);
                let ppr = ParaProps::parse(tree::elements(child).into_iter().find(|n| is_w(*n, "pPr")));
                let mut def = StyleDef { id: id.clone(), name, kind, based_on, next, rpr, ppr, ..StyleDef::default() };
                if def.kind == "table" {
                    def.shading = Shading::of_tc_pr(child);
                    for part in tree::elements(child) {
                        if is_w(part, "tblStylePr") {
                            let Some(format) = w_attr(part, "type") else { continue };
                            let rpr = RunProps::parse(tree::elements(part).into_iter().find(|n| is_w(*n, "rPr")), &table.theme);
                            let ppr = ParaProps::parse(tree::elements(part).into_iter().find(|n| is_w(*n, "pPr")));
                            let row_height = tree::elements(part).into_iter().find(|n| is_w(*n, "trPr")).and_then(tr_height);
                            let shading = Shading::of_tc_pr(part);
                            def.conditional.insert(format.to_string(), ConditionalFormat { ppr, rpr, row_height, shading });
                        } else if is_w(part, "trPr") {
                            def.row = RowProps::parse(Some(part));
                        } else if is_w(part, "tblPr") {
                            def.borders = table_border_edges(Some(part));
                            def.indent = table_indent(Some(part));
                            def.cell_margins = cell_margin_sides(tree::elements(part).into_iter().find(|n| is_w(*n, "tblCellMar")));
                            // A band size is a positive count of rows or columns; any other value leaves the default of 1.
                            let band = |name: &str| {
                                tree::elements(part)
                                    .into_iter()
                                    .find(|n| is_w(*n, name))
                                    .and_then(|n| w_attr(n, "val"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .filter(|v| *v >= 1)
                            };
                            def.row_band = band("tblStyleRowBandSize");
                            def.col_band = band("tblStyleColBandSize");
                        }
                    }
                }
                table.styles.insert(id.clone(), def);
            }
        }
        Ok(table)
    }

    /// Applies recorded overrides. Only set fields are merged.
    pub fn apply_overrides(&mut self, overrides: &Overrides) {
        for (id, over) in overrides {
            if let Some(def) = self.styles.get_mut(id) {
                merge_run(&mut def.rpr, &over.rpr);
                merge_para(&mut def.ppr, &over.ppr);
            }
        }
    }

    /// The table style layers of one cell of a table with the switches `look` ([`TableLook::word_shading`]), lowest precedence
    /// first. The whole-table formatting of the table style and the styles it is based on comes first, base-most first. Then the
    /// conditional formats that reach the cell, in the order of [`shading_conditions`], each from every style of the chain, base-most
    /// first, so a property comes from the most derived style that gives it (word-layout-model.md §4.14, TS8). A table without
    /// `w:tblStyle` takes the default table style. "Normal Table" gives nothing ([`StyleTable::word_table_chain`]).
    pub fn table_style_at(&self, look: &TableLook, place: CellPlace) -> CellStyle<'_> {
        let derived_first = self.word_table_chain(look.style.as_deref().or(self.default_table.as_deref()));
        let banding = Banding::of(&derived_first);
        let chain: Vec<&StyleDef> = derived_first.into_iter().rev().collect();
        let mut style = CellStyle::default();
        for def in chain.iter().copied() {
            style.ppr.push(&def.ppr);
            style.rpr.push(&def.rpr);
        }
        for name in shading_conditions(look, place, banding) {
            for def in chain.iter().copied() {
                if let Some(format) = def.conditional.get(name) {
                    style.ppr.push(&format.ppr);
                    style.rpr.push(&format.rpr);
                }
            }
        }
        style
    }

    /// The colour (`#RRGGBB`) of a cell whose own shading is `own` (`w:tcPr/w:shd`), in a table with the shading switches `look`
    /// ([`TableLook::word_shading`]); None for no colour. The cell's own shading wins over every table-style layer, and an automatic
    /// colour there clears the style's; `nil` is no shading of its own, so the style's shows (word-layout-model.md §4.9, TSHD).
    pub fn cell_fill(&self, own: Option<&Shading>, look: &TableLook, place: CellPlace) -> Option<String> {
        match own.map(|shading| shading.paint(&self.theme)) {
            Some(ShadingPaint::Color(color)) => Some(color),
            Some(ShadingPaint::Clear) => None,
            Some(ShadingPaint::Skip) | None => self.cell_shading(look, place),
        }
    }

    /// The colour (`#RRGGBB`) the table style paints a cell with, for a table with the shading switches `look`
    /// ([`TableLook::word_shading`]); None when no layer paints one. Word 16 (word-layout-model.md §4.9, TSHD) lays the layers
    /// from lowest: the style's own `w:tcPr/w:shd`, then the conditional formats of [`shading_conditions`]. Each layer comes from
    /// the most derived style of the chain that gives it a shading; a layer whose colour is automatic, or whose shading is `nil`,
    /// clears the layers below (TS8, U39). `wholeTable` is not painted. "Normal Table" paints nothing
    /// ([`StyleTable::word_table_chain`]).
    pub fn cell_shading(&self, look: &TableLook, place: CellPlace) -> Option<String> {
        let chain = self.word_table_chain(look.style.as_deref().or(self.default_table.as_deref()));
        let banding = Banding::of(&chain);
        // The first shading of a layer, derived style first.
        let layer = |shadings: Vec<Option<&Shading>>| shadings.into_iter().flatten().map(|shading| shading.style_paint(&self.theme)).find(|paint| *paint != ShadingPaint::Skip);
        let mut layers = vec![layer(chain.iter().map(|def| def.shading.as_ref()).collect())];
        for name in shading_conditions(look, place, banding) {
            layers.push(layer(chain.iter().map(|def| def.conditional.get(name).and_then(|format| format.shading.as_ref())).collect()));
        }
        layers.into_iter().flatten().fold(None, |below, paint| match paint {
            ShadingPaint::Color(color) => Some(color),
            ShadingPaint::Clear => None,
            ShadingPaint::Skip => below,
        })
    }

    /// The line a table draws for its borders. Each edge takes the table's own `w:tblBorders` (`own`) over the table style
    /// chain: the derived style over the styles it is based on, and the default table style when the table names none. The
    /// first edge with a line in top, left, bottom, right, insideH, insideV order gives the line. None when no edge has one.
    pub fn table_border_line(&self, style: Option<&str>, own: &TableBorderEdges) -> Option<BorderLine> {
        let edges = self.resolved_table_borders(style, own);
        ["top", "left", "bottom", "right", "insideH", "insideV"].into_iter().find_map(|name| edges.get(name).cloned().flatten())
    }

    /// The border edges of a table: its own `w:tblBorders` (`own`) over the table style chain without "Normal Table"
    /// ([`StyleTable::word_table_chain`]), edge by edge (see `table_border_line`).
    pub fn resolved_table_borders(&self, style: Option<&str>, own: &TableBorderEdges) -> TableBorderEdges {
        let mut edges = TableBorderEdges::new();
        for def in self.word_table_chain(style.or(self.default_table.as_deref())).into_iter().rev() {
            edges.extend(def.borders.clone());
        }
        edges.extend(own.clone());
        edges
    }

    /// The row properties of a table's style chain (the default table style when the table names none, "Normal Table" left out):
    /// each property from the most derived style that gives it.
    pub fn table_row_props(&self, style: Option<&str>) -> RowProps {
        let chain = self.word_table_chain(style.or(self.default_table.as_deref()));
        RowProps {
            cant_split: chain.iter().find_map(|def| def.row.cant_split),
            header: chain.iter().find_map(|def| def.row.header),
        }
    }

    /// The table indent of a table's style chain (the default table style when the table names none), from the most derived style
    /// that gives one. "Normal Table" stays in this chain: Word's use of its indent is not measured (TS8 wrote the built-in 0).
    pub fn table_indent(&self, style: Option<&str>) -> Option<i64> {
        self.table_chain(style.or(self.default_table.as_deref())).iter().find_map(|def| def.indent)
    }

    /// Whether a table has a table style: the style it names, else the default table style, is a table style of the styles part.
    pub fn has_table_style(&self, style: Option<&str>) -> bool {
        !self.table_chain(style.or(self.default_table.as_deref())).is_empty()
    }

    /// The cell margins of a table without its own (`w:tblCellMar`) and of a cell without its own (`w:tcMar`): top, left, bottom,
    /// right in EMU, each from the most derived style of the table's chain (the default table style when the table names none) that
    /// gives it. A style named "Normal Table" gives Word's own 0, 108, 0 and 108 twips whatever it holds; a side that no style gives
    /// is 0, so a table with no table style at all has none (word-layout-model.md §4.2, MAR2).
    pub fn table_cell_margins(&self, style: Option<&str>) -> [i64; 4] {
        let chain = self.table_chain(style.or(self.default_table.as_deref()));
        std::array::from_fn(|side| {
            chain
                .iter()
                .find_map(|def| if def.name == "Normal Table" { Some(NORMAL_TABLE_CELL_MARGINS[side]) } else { def.cell_margins[side] })
                .unwrap_or(0)
        })
    }

    /// The row height of the `firstRow` conditional format of a table's style chain (`w:tblStylePr/w:trPr/w:trHeight`), from the
    /// most derived style that gives one, "Normal Table" left out.
    pub fn first_row_height(&self, style: Option<&str>) -> Option<designllm_flow::RowHeight> {
        self.word_table_chain(style.or(self.default_table.as_deref())).iter().find_map(|def| def.conditional.get("firstRow")?.row_height)
    }

    /// [`StyleTable::table_chain`] without the styles named "Normal Table" (`w:name`, whatever the id, whether the table names it,
    /// takes it as the default table style or a style is based on it). Word 16 uses none of their shading, borders, run and
    /// paragraph properties (word-layout-model.md §4.14 TS8, U37); a style with the id `TableNormal` and another name is used.
    fn word_table_chain(&self, start: Option<&str>) -> Vec<&StyleDef> {
        self.table_chain(start).into_iter().filter(|def| def.name != "Normal Table").collect()
    }

    /// A table style and the table styles it is based on, derived style first. A chain that is cyclic or not a table
    /// style ends there.
    fn table_chain(&self, start: Option<&str>) -> Vec<&StyleDef> {
        let mut chain = Vec::new();
        let mut id = start.map(str::to_string);
        while let Some(current) = id.take() {
            if chain.len() >= MAX_CHAIN {
                break;
            }
            let Some(def) = self.styles.get(&current).filter(|d| d.kind == "table") else { break };
            chain.push(def);
            id = def.based_on.clone();
        }
        chain
    }

    /// Resolves a style id by `styleId` first, then by display name.
    pub fn resolve_name(&self, name: &str) -> Option<String> {
        if self.styles.contains_key(name) {
            return Some(name.to_string());
        }
        let matches: Vec<&StyleDef> = self.styles.values().filter(|d| d.name == name).collect();
        match matches.as_slice() {
            [one] => Some(one.id.clone()),
            _ => None,
        }
    }

    /// Maps each paragraph `styleId` that represents a heading (via `<w:outlineLvl>` in its style chain
    /// or its canonical `<w:name>` display name) to its 1-based heading level `1..=6`.
    pub fn heading_levels(&self) -> BTreeMap<String, u32> {
        let mut out = BTreeMap::new();
        for (id, def) in &self.styles {
            if !is_paragraph_style(&def.kind) {
                continue;
            }
            let level = self
                .chain_para(Some(id.as_str()), |p| p.outline_lvl)
                .and_then(|lvl| (lvl <= 5).then_some(u32::from(lvl) + 1))
                .or_else(|| designllm_quality::heading_level(Some(def.name.as_str())))
                .or_else(|| designllm_quality::heading_level(Some(id.as_str())));
            if let Some(level) = level {
                out.insert(id.clone(), level);
            }
        }
        out
    }

    fn chain_run<T>(&self, start: Option<&str>, get: impl Fn(&RunProps) -> Option<T>) -> Option<T> {
        let mut id = start.map(str::to_string);
        for _ in 0..MAX_CHAIN {
            let current = id?;
            let def = self.styles.get(&current)?;
            if let Some(v) = get(&def.rpr) {
                return Some(v);
            }
            id = def.based_on.clone();
        }
        None
    }

    fn chain_para<T>(&self, start: Option<&str>, get: impl Fn(&ParaProps) -> Option<T>) -> Option<T> {
        let mut id = start.map(str::to_string);
        for _ in 0..MAX_CHAIN {
            let current = id?;
            let def = self.styles.get(&current)?;
            if let Some(v) = get(&def.ppr) {
                return Some(v);
            }
            id = def.based_on.clone();
        }
        None
    }

    /// A missing or non-paragraph pStyle takes the default paragraph style, as does a missing pStyle.
    /// The list a paragraph with style `pstyle` takes from its style chain (`w:numPr` in a paragraph style, ECMA-376 Part 1
    /// §17.3.1.19 and §17.9.22): the most derived style with a `w:numId` names it (0: no list), at the most derived `w:ilvl` on
    /// the way there (0 when none). Returned as (`w:numId`, `w:ilvl`).
    pub fn para_list(&self, pstyle: Option<&str>) -> Option<(u32, u8)> {
        let mut id = self.paragraph_chain_start(pstyle).map(str::to_string);
        let mut level = None;
        for _ in 0..MAX_CHAIN {
            let def = self.styles.get(id.as_deref()?)?;
            if let Some((num_id, ilvl)) = def.ppr.num_ref {
                level = level.or(ilvl);
                if let Some(num_id) = num_id {
                    return (num_id > 0).then(|| (num_id, level.unwrap_or(0)));
                }
            }
            id = def.based_on.clone();
        }
        None
    }

    fn paragraph_chain_start<'a>(&'a self, pstyle: Option<&'a str>) -> Option<&'a str> {
        pstyle.filter(|id| self.styles.get(*id).is_some_and(|style| is_paragraph_style(&style.kind)))
            .or(self.default_paragraph.as_deref())
    }

    /// Effective run style of a run with paragraph style `pstyle`, character style `rstyle` and direct props.
    pub fn run_style(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps) -> Style {
        self.run_style_in(pstyle, rstyle, direct, None)
    }

    /// [`run_style`](Self::run_style) for a run in a table cell: the table style sits below the paragraph style.
    pub fn run_style_in(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps, table: Option<&CellStyle<'_>>) -> Style {
        self.run_style_from_chain(self.paragraph_chain_start(pstyle), rstyle, direct, table, false)
    }

    /// [`run_style_in`](Self::run_style_in) for a run of `text`: a run whose Latin text (outside the East Asian ranges the renderer
    /// draws in `Style::east_asia_family`) is all outside ASCII, such as U+00A0, takes the hAnsi face for `font_family`
    /// (OI 2.1.88; record 311). A run with any ASCII text keeps the ascii face.
    pub fn run_style_for_text(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps, table: Option<&CellStyle<'_>>, text: &str) -> Style {
        let mut latin = text.chars().filter(|c| !c.is_control() && !east_asian_char(*c));
        let hansi = latin.clone().next().is_some() && latin.all(|c| !c.is_ascii());
        self.run_style_from_chain(self.paragraph_chain_start(pstyle), rstyle, direct, table, hansi)
    }

    fn run_style_from_chain(&self, para: Option<&str>, rstyle: Option<&str>, direct: &RunProps, table: Option<&CellStyle<'_>>, hansi: bool) -> Style {
        // The nearest ascii face (record 311: Word fills each `w:rFonts` slot from the nearest level that names it), or the nearest
        // hAnsi face for a run of non-ASCII Latin text; the nearest face of any slot when no level names that one.
        let nearest = |get: &dyn Fn(&RunProps) -> Option<String>| {
            get(direct)
                .or_else(|| self.chain_run(rstyle, get))
                .or_else(|| self.chain_run(para, get))
                .or_else(|| table_run(table, get))
                .or_else(|| get(&self.defaults_rpr))
        };
        let ascii = |r: &RunProps| r.font_family.clone().filter(|_| !r.font_family_not_ascii);
        // No level names hAnsi: Word's own face, Times New Roman, under document defaults; the Normal template's (theme minor
        // Latin) without them (record 311, `mark_slot_cases.py` round 7).
        let hansi_default = || match self.has_rpr_default {
            true => Some(HANSI_DEFAULT.to_string()),
            false => self.theme.resolve("minorHAnsi").map(str::to_string),
        };
        let font_family = (if hansi { nearest(&|r: &RunProps| r.hansi_font.clone()).or_else(hansi_default) } else { None })
            .or_else(|| nearest(&ascii))
            .or_else(|| nearest(&|r: &RunProps| r.font_family.clone()))
            .unwrap_or_else(|| FALLBACK_FONT.to_string());
        let east_asia_family = direct
            .east_asia_font
            .clone()
            .or_else(|| self.chain_run(rstyle, |r| r.east_asia_font.clone()))
            .or_else(|| self.chain_run(para, |r| r.east_asia_font.clone()))
            .or_else(|| table_run(table, |r| r.east_asia_font.clone()))
            .or_else(|| self.defaults_rpr.east_asia_font.clone())
            .or_else(|| self.unnamed_east_asia.clone());
        let font_size = direct
            .font_size
            .or_else(|| self.chain_run(rstyle, |r| r.font_size))
            .or_else(|| self.chain_run(para, |r| r.font_size))
            .or_else(|| table_run(table, |r| r.font_size))
            .or(self.defaults_rpr.font_size)
            .unwrap_or(FALLBACK_FONT_SIZE);
        let color = direct
            .color
            .clone()
            .or_else(|| self.chain_run(rstyle, |r| r.color.clone()))
            .or_else(|| self.chain_run(para, |r| r.color.clone()))
            .or_else(|| table_run(table, |r| r.color.clone()))
            .or_else(|| self.defaults_rpr.color.clone())
            .unwrap_or_else(|| "#000000".to_string());
        let bold = direct
            .bold
            .or_else(|| self.chain_run(rstyle, |r| r.bold))
            .or_else(|| self.chain_run(para, |r| r.bold))
            .or_else(|| table_run(table, |r| r.bold))
            .or(self.defaults_rpr.bold)
            .unwrap_or(false);
        let italic = direct
            .italic
            .or_else(|| self.chain_run(rstyle, |r| r.italic))
            .or_else(|| self.chain_run(para, |r| r.italic))
            .or_else(|| table_run(table, |r| r.italic))
            .or(self.defaults_rpr.italic)
            .unwrap_or(false);
        // The nearest `w:vertAlign`, `baseline` too: a direct `baseline` puts a run of a superscript style back on the baseline.
        let level = |r: &RunProps| if r.baseline_off { Some(None) } else { r.baseline.map(Some) };
        let baseline = level(direct)
            .or_else(|| self.chain_run(rstyle, level))
            .or_else(|| self.chain_run(para, level))
            .or_else(|| table_run(table, level))
            .flatten();
        let position = direct
            .position
            .or_else(|| self.chain_run(rstyle, |r| r.position))
            .or_else(|| self.chain_run(para, |r| r.position))
            .or_else(|| table_run(table, |r| r.position))
            .unwrap_or(0);
        let underline = direct
            .underline
            .or_else(|| self.chain_run(rstyle, |r| r.underline))
            .or_else(|| self.chain_run(para, |r| r.underline))
            .or_else(|| table_run(table, |r| r.underline))
            .or(self.defaults_rpr.underline);
        let strikethrough = direct
            .strikethrough
            .or_else(|| self.chain_run(rstyle, |r| r.strikethrough))
            .or_else(|| self.chain_run(para, |r| r.strikethrough))
            .or_else(|| table_run(table, |r| r.strikethrough))
            .or(self.defaults_rpr.strikethrough);
        // The text highlight is the run's `fill`; only direct formatting sets it (a style's highlight is not read).
        let fill = direct.highlight.clone().unwrap_or_else(|| Style::default().fill);
        let kern = direct
            .kern
            .or_else(|| self.chain_run(rstyle, |r| r.kern))
            .or_else(|| self.chain_run(para, |r| r.kern))
            .or_else(|| table_run(table, |r| r.kern))
            .or(self.defaults_rpr.kern);
        let ligatures = direct
            .ligatures
            .or_else(|| self.chain_run(rstyle, |r| r.ligatures))
            .or_else(|| self.chain_run(para, |r| r.ligatures))
            .or_else(|| table_run(table, |r| r.ligatures))
            .or(self.defaults_rpr.ligatures);
        let spacing = direct
            .spacing
            .or_else(|| self.chain_run(rstyle, |r| r.spacing))
            .or_else(|| self.chain_run(para, |r| r.spacing))
            .or_else(|| table_run(table, |r| r.spacing))
            .or(self.defaults_rpr.spacing);
        let shaping = Some(designllm_contracts::TextShaping { balanced_spaces: self.balanced_spaces, ..crate::props::text_shaping(kern, ligatures, spacing) });
        Style { font_family, east_asia_family, font_size, color, bold, italic, baseline, position, underline, strikethrough, fill, shaping, ..Style::default() }
    }

    /// Layout-only properties. Changing the stored ASCII slot would also change the XML on edit.
    pub(crate) fn apply_run_metrics(&self, run: &mut designllm_contracts::TextRun, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps, table: Option<&CellStyle<'_>>) {
        let para = self.paragraph_chain_start(pstyle);
        run.style.char_scale_x_milli = direct.scale_x
            .or_else(|| self.chain_run(rstyle, |r| r.scale_x))
            .or_else(|| self.chain_run(para, |r| r.scale_x))
            .or_else(|| table_run(table, |r| r.scale_x))
            .or(self.defaults_rpr.scale_x)
            .filter(|&scale| scale != 1000);
        // Spaces and ASCII punctuation around Korean quotes do not select the ASCII face.
        if run.text.contains(['“', '”', '‘', '’']) && run.text.chars().any(east_asian_char)
            && !run.text.chars().any(|c| c.is_ascii_alphanumeric())
        {
            run.style.font_family = self.run_style_from_chain(para, rstyle, direct, table, true).font_family;
        }
    }

    /// Whether a run with paragraph style `pstyle`, character style `rstyle` and direct props `direct` is hidden (`w:vanish`), in a
    /// table cell of the table style `table`: the first of its own value, the character style chain, the paragraph style chain, the
    /// table style and the document defaults that sets it, as the run's other properties are resolved.
    pub fn run_hidden_in(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps, table: Option<&CellStyle<'_>>) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct
            .vanish
            .or_else(|| self.chain_run(rstyle, |r| r.vanish))
            .or_else(|| self.chain_run(para, |r| r.vanish))
            .or_else(|| table_run(table, |r| r.vanish))
            .or(self.defaults_rpr.vanish)
            .unwrap_or(false)
    }

    /// Keep the source multiple in 240ths until layout. The editable percentage alone loses precision.
    pub(crate) fn para_line_spacing(&self, pstyle: Option<&str>, direct: &ParaProps, table: Option<&CellStyle<'_>>) -> (i64, bool) {
        let para = self.paragraph_chain_start(pstyle);
        // The rule belongs to the value: the first source that sets `line_spacing` also sets `line_at_least`.
        direct
            .line_spacing
            .map(|v| (v, direct.line_at_least))
            .or_else(|| self.chain_para(para, |p| p.line_spacing.map(|v| (v, p.line_at_least))))
            .or_else(|| table_para(table, |p| p.line_spacing.map(|v| (v, p.line_at_least))))
            .or(self.defaults_ppr.line_spacing.map(|v| (v, self.defaults_ppr.line_at_least)))
            .unwrap_or((0, false))
    }

    /// Effective paragraph format of a paragraph with style `pstyle` and direct props.
    pub fn para_format(&self, pstyle: Option<&str>, direct: &ParaProps) -> ParagraphFormat {
        self.para_format_in(pstyle, direct, None)
    }

    /// [`para_format`](Self::para_format) for a paragraph in a table cell: the table style sits below the paragraph style
    /// and above the document defaults.
    pub fn para_format_in(&self, pstyle: Option<&str>, direct: &ParaProps, table: Option<&CellStyle<'_>>) -> ParagraphFormat {
        // The document defaults (pPrDefault) apply only below the chain that `paragraph_chain_start` names.
        let para = self.paragraph_chain_start(pstyle);
        let align = direct
            .align
            .clone()
            .or_else(|| self.chain_para(para, |p| p.align.clone()))
            .or_else(|| table_para(table, |p| p.align.clone()))
            .or_else(|| self.defaults_ppr.align.clone())
            .unwrap_or_else(|| "left".to_string());
        let space_before = direct
            .space_before
            .or_else(|| self.chain_para(para, |p| p.space_before))
            .or_else(|| table_para(table, |p| p.space_before))
            .or(self.defaults_ppr.space_before)
            .unwrap_or(0);
        let space_after = direct
            .space_after
            .or_else(|| self.chain_para(para, |p| p.space_after))
            .or_else(|| table_para(table, |p| p.space_after))
            .or(self.defaults_ppr.space_after)
            .unwrap_or(0);
        let (line_spacing, at_least) = self.para_line_spacing(pstyle, direct, table);
        let indent = direct
            .indent
            .or_else(|| self.chain_para(para, |p| p.indent))
            .or_else(|| table_para(table, |p| p.indent))
            .or(self.defaults_ppr.indent)
            .unwrap_or(0);
        let page_break_before = direct
            .page_break_before
            .or_else(|| self.chain_para(para, |p| p.page_break_before))
            .or_else(|| table_para(table, |p| p.page_break_before))
            .or(self.defaults_ppr.page_break_before)
            .unwrap_or(false);
        // A negative value is an automatic multiple: its percentage is kept, and the stored pitch is derived from the font.
        let (line_spacing, line_spacing_percent) = if line_spacing < 0 {
            (0, Some(crate::props::percent_of_auto(-line_spacing)))
        } else {
            (line_spacing, None)
        };
        // Only a pitch has a rule: `atLeast` is kept, `exact` is the model's default (`None`).
        let line_rule = (line_spacing > 0 && at_least).then_some(LineRule::AtLeast);
        ParagraphFormat { align, space_before, space_after, line_spacing, line_spacing_percent, line_rule, indent, page_break_before, ..ParagraphFormat::default() }
    }

    /// The tab stops of a paragraph with style `pstyle` and direct props (`flow::LayoutOptions::tab_sets`): the document defaults',
    /// then the style chain's from its root, then the paragraph's own `w:tabs`, each `clear` removing the stop or bar at its
    /// position and each stop replacing one at its position (docs/office/word-tab-model.md §4.6).
    pub fn para_tabs(&self, pstyle: Option<&str>, direct: &ParaProps) -> designllm_flow::TabSet {
        let mut chain = Vec::new();
        let mut id = self.paragraph_chain_start(pstyle).map(str::to_string);
        for _ in 0..MAX_CHAIN {
            let Some(def) = id.as_ref().and_then(|current| self.styles.get(current)) else { break };
            chain.push(&def.ppr.tabs);
            id = def.based_on.clone();
        }
        let mut merged: BTreeMap<i64, Option<designllm_flow::TabStop>> = BTreeMap::new();
        for specs in std::iter::once(&self.defaults_ppr.tabs).chain(chain.into_iter().rev()).chain(std::iter::once(&direct.tabs)) {
            for spec in specs {
                match *spec {
                    crate::props::TabSpec::Clear(pos) => {
                        merged.remove(&pos);
                    }
                    crate::props::TabSpec::Bar(pos) => {
                        merged.insert(pos, None);
                    }
                    crate::props::TabSpec::Stop(stop) => {
                        merged.insert(stop.pos, Some(stop));
                    }
                }
            }
        }
        designllm_flow::TabSet {
            stops: merged.values().filter_map(|stop| *stop).collect(),
            bars: merged.iter().filter(|(_, stop)| stop.is_none()).map(|(pos, _)| *pos).collect(),
        }
    }

    /// Whether a paragraph with style `pstyle` and direct props keeps widow and orphan control (`w:widowControl`): its own
    /// value, else the style chain's, else the document defaults'. When none sets it, the paragraph keeps it (Word's default).
    pub fn para_widow_control(&self, pstyle: Option<&str>, direct: &ParaProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct
            .widow_control
            .or_else(|| self.chain_para(para, |p| p.widow_control))
            .or(self.defaults_ppr.widow_control)
            .unwrap_or(true)
    }

    /// Whether a paragraph with style `pstyle` and direct props spaces East Asian text from Latin letters and from digits
    /// (`w:autoSpaceDE`, `w:autoSpaceDN`): its own values, else the style chain's, else the document defaults'. Word spaces both when
    /// none sets them (docs/office/word-autospace-model.md §4.3).
    pub fn para_east_asian_spacing(&self, pstyle: Option<&str>, direct: &ParaProps) -> (bool, bool) {
        let para = self.paragraph_chain_start(pstyle);
        let de = direct.auto_space_de.or_else(|| self.chain_para(para, |p| p.auto_space_de)).or(self.defaults_ppr.auto_space_de).unwrap_or(true);
        let dn = direct.auto_space_dn.or_else(|| self.chain_para(para, |p| p.auto_space_dn)).or(self.defaults_ppr.auto_space_dn).unwrap_or(true);
        (de, dn)
    }

    /// Whether a run with direct props `direct`, character style `rstyle`, in a paragraph of style `pstyle` takes the section's character
    /// grid (`w:snapToGrid`): its own value, else its character style chain's, else the paragraph style chain's, else the document
    /// defaults'. On when none sets it (docs/office/word-docgrid-model.md §3.6).
    pub fn run_snap_to_grid(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct
            .snap_to_grid
            .or_else(|| self.chain_run(rstyle, |r| r.snap_to_grid))
            .or_else(|| self.chain_run(para, |r| r.snap_to_grid))
            .or(self.defaults_rpr.snap_to_grid)
            .unwrap_or(true)
    }

    /// The space before and after a paragraph with style `pstyle` and direct props in hundredths of a line (`w:beforeLines`,
    /// `w:afterLines`), each its own value, else the style chain's, else the document defaults'.
    pub fn para_spacing_lines(&self, pstyle: Option<&str>, direct: &ParaProps) -> (Option<i64>, Option<i64>) {
        let para = self.paragraph_chain_start(pstyle);
        let before = direct.before_lines.or_else(|| self.chain_para(para, |p| p.before_lines)).or(self.defaults_ppr.before_lines);
        let after = direct.after_lines.or_else(|| self.chain_para(para, |p| p.after_lines)).or(self.defaults_ppr.after_lines);
        (before, after)
    }

    /// Whether a paragraph with style `pstyle` and direct props has `w:contextualSpacing`: its own value, else the style chain's,
    /// else the document defaults'. Off when none sets it (docs/office/word-layout-model.md §4.27).
    pub fn para_contextual_spacing(&self, pstyle: Option<&str>, direct: &ParaProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct.contextual_spacing.or_else(|| self.chain_para(para, |p| p.contextual_spacing)).or(self.defaults_ppr.contextual_spacing).unwrap_or(false)
    }

    /// The paragraph style of a paragraph of style `pstyle`: `pstyle` when the styles part has it as a paragraph style, else the
    /// default paragraph style. Two paragraphs are of the same style for `w:contextualSpacing` when these are equal.
    pub fn para_style_id<'a>(&'a self, pstyle: Option<&'a str>) -> Option<&'a str> {
        self.paragraph_chain_start(pstyle)
    }

    /// Whether a paragraph with style `pstyle` and direct props takes the section's line grid (`w:snapToGrid`): its own value, else the
    /// style chain's, else the document defaults'. On when none sets it (docs/office/word-docgrid-model.md §3.1).
    pub fn para_snap_to_grid(&self, pstyle: Option<&str>, direct: &ParaProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct.snap_to_grid.or_else(|| self.chain_para(para, |p| p.snap_to_grid)).or(self.defaults_ppr.snap_to_grid).unwrap_or(true)
    }

    /// How a paragraph with style `pstyle` and direct props breaks its lines (docs/office/word-kinsoku-model.md): `w:wordWrap` and
    /// `w:kinsoku`, each its own, else the style chain's, else the document defaults', else on.
    pub fn para_word_breaks(&self, pstyle: Option<&str>, direct: &ParaProps) -> designllm_flow::WordBreaks {
        let para = self.paragraph_chain_start(pstyle);
        let word_wrap = direct.word_wrap.or_else(|| self.chain_para(para, |p| p.word_wrap)).or(self.defaults_ppr.word_wrap).unwrap_or(true);
        let kinsoku = direct.kinsoku.or_else(|| self.chain_para(para, |p| p.kinsoku)).or(self.defaults_ppr.kinsoku).unwrap_or(true);
        let overflow = direct.overflow_punct.or_else(|| self.chain_para(para, |p| p.overflow_punct)).or(self.defaults_ppr.overflow_punct).unwrap_or(true);
        designllm_flow::WordBreaks { chars: !word_wrap, kinsoku, lists: self.kinsoku.clone(), no_overflow_punct: !overflow }
    }

    /// The East Asian language of a run with direct props `direct`, character style `rstyle`, in a paragraph of style `pstyle`
    /// (`w:lang w:eastAsia`: its own, else its character style chain's, else the paragraph style chain's, else the document
    /// defaults') as Word's line breaking knows it (word-kinsoku-model.md §4.5, §4.7): Japanese, Chinese, else Korean, as Word with a
    /// Korean user interface reads a document that sets none.
    pub fn run_east_asian_lang(&self, pstyle: Option<&str>, rstyle: Option<&str>, direct: &RunProps) -> designllm_flow::EastAsianLang {
        let para = self.paragraph_chain_start(pstyle);
        let lang = direct
            .east_asia_lang
            .clone()
            .or_else(|| self.chain_run(rstyle, |r| r.east_asia_lang.clone()))
            .or_else(|| self.chain_run(para, |r| r.east_asia_lang.clone()))
            .or_else(|| self.defaults_rpr.east_asia_lang.clone());
        designllm_flow::EastAsianLang::from_tag(lang.as_deref().unwrap_or_default())
    }

    /// Whether a paragraph with style `pstyle` and direct props is distributed (`w:jc="distribute"`): its own `w:jc`, else the style
    /// chain's, else the document defaults'.
    pub fn para_distribute(&self, pstyle: Option<&str>, direct: &ParaProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct.distribute.or_else(|| self.chain_para(para, |p| p.distribute)).or(self.defaults_ppr.distribute).unwrap_or(false)
    }

    pub(crate) fn para_has_borders(&self, pstyle: Option<&str>) -> bool {
        self.defaults_ppr.has_borders || self.chain_para(self.paragraph_chain_start(pstyle), |p| p.has_borders.then_some(())).is_some()
    }

    /// Whether a paragraph with style `pstyle` and direct props keeps with the next paragraph (`w:keepNext`): its own value, else the style
    /// chain's, else the document defaults'. When none sets it, the paragraph does not keep.
    pub fn para_keep_next(&self, pstyle: Option<&str>, direct: &ParaProps) -> bool {
        let para = self.paragraph_chain_start(pstyle);
        direct.keep_next.or_else(|| self.chain_para(para, |p| p.keep_next)).or(self.defaults_ppr.keep_next).unwrap_or(false)
    }

    /// Left indent (EMU, `ParaProps::left`) of a paragraph with style `pstyle` and direct props: its own, else the style
    /// chain's. Document defaults are not searched.
    pub fn para_left(&self, pstyle: Option<&str>, direct: &ParaProps) -> Option<i64> {
        self.para_left_in(pstyle, direct, None)
    }

    /// [`para_left`](Self::para_left) for a paragraph in a table cell.
    pub fn para_left_in(&self, pstyle: Option<&str>, direct: &ParaProps, table: Option<&CellStyle<'_>>) -> Option<i64> {
        let para = self.paragraph_chain_start(pstyle);
        direct.left.or_else(|| self.chain_para(para, |p| p.left)).or_else(|| table_para(table, |p| p.left))
    }

    /// Left, right and first-line indent (EMU) of a paragraph with style `pstyle`, its direct props and, when it is in
    /// a list, the indents of that list level: Word's order is the paragraph's own, then its list level, then its
    /// style chain. The first-line indent falls back to the document defaults, as `para_format` does.
    pub fn para_indents(&self, pstyle: Option<&str>, direct: &ParaProps, level: Option<&LevelIndents>) -> ParaIndents {
        self.para_indents_in(pstyle, direct, level, None)
    }

    /// [`para_indents`](Self::para_indents) for a paragraph in a table cell: the table style sits below the paragraph style.
    pub fn para_indents_in(
        &self,
        pstyle: Option<&str>,
        direct: &ParaProps,
        level: Option<&LevelIndents>,
        table: Option<&CellStyle<'_>>,
    ) -> ParaIndents {
        let para = self.paragraph_chain_start(pstyle);
        let level = level.cloned().unwrap_or_default();
        ParaIndents {
            left: direct
                .left
                .or(level.left)
                .or_else(|| self.chain_para(para, |p| p.left))
                .or_else(|| table_para(table, |p| p.left))
                .unwrap_or(0),
            right: direct
                .right
                .or(level.right)
                .or_else(|| self.chain_para(para, |p| p.right))
                .or_else(|| table_para(table, |p| p.right))
                .unwrap_or(0),
            indent: direct
                .indent
                .or(level.indent)
                .or_else(|| self.chain_para(para, |p| p.indent))
                .or_else(|| table_para(table, |p| p.indent))
                .or(self.defaults_ppr.indent)
                .unwrap_or(0),
        }
    }

    /// Model entry for a named style: the style's own chain with defaults applied.
    pub fn model_style(&self, id: &str) -> Style {
        let start = if self.styles.contains_key(id) { Some(id) } else { self.default_paragraph.as_deref() };
        let mut style = self.run_style_from_chain(start, None, &RunProps::default(), None, false);
        if let Some(align) = self.chain_para(Some(id), |p| p.align.clone()) {
            style.align = align;
        }
        style
    }

    pub fn default_paragraph_style(&self) -> Option<&str> {
        self.default_paragraph.as_deref()
    }
}

fn merge_run(target: &mut RunProps, over: &RunProps) {
    // A style edit's font is Word's Modify Style font: it names the ascii and hAnsi slots (and cs), not the East Asian one
    // (`props::set_style_latin_faces`, record 327).
    if over.font_family.is_some() {
        target.font_family.clone_from(&over.font_family);
        target.hansi_font.clone_from(&over.font_family);
        target.font_family_not_ascii = false;
    }
    if over.font_size.is_some() {
        target.font_size = over.font_size;
    }
    if over.baseline.is_some() || over.baseline_off {
        target.baseline = over.baseline;
        target.baseline_off = over.baseline_off;
    }
    if over.color.is_some() {
        target.color.clone_from(&over.color);
    }
    if over.bold.is_some() {
        target.bold = over.bold;
    }
    if over.italic.is_some() {
        target.italic = over.italic;
    }
}

/// The indents of a paragraph (EMU): left, right and first line (negative is hanging).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParaIndents {
    pub left: i64,
    pub right: i64,
    pub indent: i64,
}

fn merge_para(target: &mut ParaProps, over: &ParaProps) {
    if over.align.is_some() {
        target.align.clone_from(&over.align);
    }
}

/// Rewrites the `w:style` elements named in `overridden` so that their own `w:rPr` and `w:pPr`
/// match the merged style table. Every other byte of styles.xml is copied unchanged.
pub fn write_style_overrides(bytes: &[u8], table: &StyleTable, overrides: &Overrides) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(bytes)?;
    let mut splices = Vec::new();
    for style in tree::elements(tree.root()) {
        if !is_w(style, "style") {
            continue;
        }
        let Some(id) = w_attr(style, "styleId") else { continue };
        let Some(over) = overrides.get(id) else { continue };
        let Some(def) = table.styles.get(id) else { continue };
        let span = tree.span(style);
        let start_tag = tree.raw(&tree.start_tag(&span)?).to_vec();
        let end_name = StartTag::parse(&start_tag)?.name;
        let mut parts = tree::parts_of(&tree, style, style_rank);

        // Run props: own rPr children, rewritten from the merged values.
        let rpr_node = tree::elements(style).into_iter().find(|n| is_w(*n, "rPr"));
        let mut rpr_parts = match rpr_node {
            Some(node) => tree::parts_of(&tree, node, props::rpr_rank),
            None => Vec::new(),
        };
        // The fonts are rewritten only when the edit names one, and then as Word writes them; the other slots of the
        // style's `w:rFonts` stay as the original has them.
        let mut direct = def.rpr.direct();
        direct.remove("font_family");
        direct.remove("east_asia_family");
        let values = Style {
            font_family: def.rpr.font_family.clone().unwrap_or_default(),
            font_size: def.rpr.font_size.unwrap_or(0),
            color: def.rpr.color.clone().unwrap_or_default(),
            bold: def.rpr.bold.unwrap_or(false),
            italic: def.rpr.italic.unwrap_or(false),
            baseline: def.rpr.baseline,
            fill: def.rpr.highlight.clone().unwrap_or_default(),
            ..Style::default()
        };
        props::apply_run_props(&mut rpr_parts, &direct, &values, &RunProps::default())?;
        if let Some(family) = &over.rpr.font_family {
            props::set_style_latin_faces(&mut rpr_parts, family)?;
        }
        if rpr_node.is_some() || !rpr_parts.is_empty() {
            let head = match rpr_node {
                Some(node) => tree.raw(&tree.start_tag(&tree.span(node))?).to_vec(),
                None => b"<w:rPr>".to_vec(),
            };
            tree::set_part(&mut parts, "w:rPr", 18, tree::assemble(&head, &rpr_parts, "w:rPr"));
        }

        // Paragraph alignment of a paragraph style.
        if let Some(align) = &def.ppr.align {
            let ppr_node = tree::elements(style).into_iter().find(|n| is_w(*n, "pPr"));
            let mut ppr_parts = match ppr_node {
                Some(node) => tree::parts_of(&tree, node, props::ppr_rank),
                None => Vec::new(),
            };
            let jc = format!("<w:jc w:val=\"{}\"/>", props::align_value(align));
            tree::set_part(&mut ppr_parts, "w:jc", 27, jc.into_bytes());
            let head = match ppr_node {
                Some(node) => tree.raw(&tree.start_tag(&tree.span(node))?).to_vec(),
                None => b"<w:pPr>".to_vec(),
            };
            tree::set_part(&mut parts, "w:pPr", 17, tree::assemble(&head, &ppr_parts, "w:pPr"));
        }
        let rebuilt = tree::assemble(&start_tag, &parts, &end_name);
        splices.push(bx::Splice { range: span, replacement: rebuilt });
    }
    if splices.is_empty() {
        return Ok(bytes.to_vec());
    }
    bx::apply_checked(bytes, splices)
}

/// Schema order of `w:style` children (ECMA-376 CT_Style).
pub fn style_rank(key: &str) -> Option<u32> {
    const ORDER: &[&str] = &[
        "w:name", "w:aliases", "w:basedOn", "w:next", "w:link", "w:autoRedefine", "w:hidden", "w:uiPriority",
        "w:semiHidden", "w:unhideWhenUsed", "w:qFormat", "w:locked", "w:personal", "w:personalCompose",
        "w:personalReply", "w:rsid", "w:pPr", "w:rPr", "w:tblPr", "w:trPr", "w:tcPr", "w:tblStylePr",
    ];
    ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
}

/// What `flow.styles` lists for one styles part: the styles in document order, and a diagnostic for each style that
/// was left out.
#[derive(Debug, Clone, Default)]
pub struct FlowStyleList {
    pub styles: Vec<FlowStyleInfo>,
    pub diagnostics: Vec<Diagnostic>,
}

/// The `flow.styles` list of a styles.xml part: every `w:style` element, in document order.
///
/// `id` is `w:styleId`. A style without one is skipped, because no paragraph or run can name it. A missing `w:type`
/// is a paragraph style (ECMA-376). A style whose `w:type` is not one of the four ST_StyleType values is skipped and
/// reported with a non-blocking diagnostic that names the id and the value. The flags are ST_OnOff values (see
/// `props::on_off`). `builtin` is the opposite of `w:customStyle`.
pub fn list_flow_styles(styles_xml: &[u8]) -> DltResult<FlowStyleList> {
    let tree = Tree::parse(styles_xml)?;
    let mut list = FlowStyleList::default();
    for style in tree::elements(tree.root()).into_iter().filter(|n| is_w(*n, "style")) {
        let Some(id) = w_attr(style, "styleId").filter(|id| !id.is_empty()) else { continue };
        let kind = match w_attr(style, "type") {
            None | Some("") | Some("paragraph") => FlowStyleKind::Paragraph,
            Some("character") => FlowStyleKind::Character,
            Some("table") => FlowStyleKind::Table,
            Some("numbering") => FlowStyleKind::Numbering,
            Some(other) => {
                list.diagnostics.push(diag::info(
                    diag::UNKNOWN_STYLE_TYPE,
                    format!("style {id} has an unknown w:type {other}, so it is not listed"),
                    None,
                ));
                continue;
            }
        };
        let children = tree::elements(style);
        let child = |local: &str| children.iter().copied().find(|n| is_w(*n, local));
        let on = |local: &str| child(local).is_some_and(|n| props::on_off(w_attr(n, "val")));
        list.styles.push(FlowStyleInfo {
            id: id.to_string(),
            kind,
            display_name: child("name").and_then(|n| w_attr(n, "val")).map(str::to_string),
            quick: on("qFormat"),
            hidden: on("semiHidden") || on("hidden"),
            builtin: !w_attr(style, "customStyle").is_some_and(|v| props::on_off(Some(v))),
        });
    }
    Ok(list)
}

/// Relationship type of the font table part (ECMA-376 §17.8.3).
const REL_FONT_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";

/// The faces Word 16 draws each font of the font table in when it is not installed, by lower-case font name, as a family list
/// (docs/office/word-font-model.md §4.7; `altname_cases.py` and `fontsub_cases.py`, a new Word per case, records 350 and 351):
///
/// - `w:altName`, when that face is installed (not for `w:charset` 80: Word takes MS Mincho, an Office cloud font; left out);
/// - else by `w:charset`: 81 → Batang for `w:family` roman, else Malgun Gothic; 80 → Yu Gothic; 86 → Microsoft YaHei;
/// - else Calibri, but Cambria (Word's substitute without an entry, left to the renderer) for `w:family` roman without
///   `w:altName`.
///
/// Hangul and other text the face lacks still falls back as in §4.3 (Batang).
pub fn font_alt_names(font_table_xml: &[u8]) -> DltResult<BTreeMap<String, String>> {
    let tree = Tree::parse(font_table_xml)?;
    let mut out = BTreeMap::new();
    for font in tree::elements(tree.root()).into_iter().filter(|n| is_w(*n, "font")) {
        let children = tree::elements(font);
        let child = |local: &str| children.iter().copied().find(|n| is_w(*n, local)).and_then(|n| w_attr(n, "val"));
        let Some(name) = w_attr(font, "name").map(str::trim).filter(|name| !name.is_empty()) else { continue };
        let charset = child("charset").map(|c| c.trim().to_uppercase());
        let roman = child("family") == Some("roman");
        let alt = child("altName").map(str::trim).filter(|alt| !alt.is_empty());
        if charset.as_deref() == Some("80") && alt.is_some() {
            continue;
        }
        let substitute = match charset.as_deref() {
            Some("81") if roman => Some("Batang"),
            Some("81") => Some("Malgun Gothic"),
            Some("80") => Some("Yu Gothic"),
            Some("86") => Some("Microsoft YaHei"),
            _ if roman && alt.is_none() => None,
            _ => Some("Calibri"),
        };
        let list: Vec<&str> = alt.into_iter().chain(substitute).collect();
        if !list.is_empty() {
            out.insert(name.to_lowercase(), list.join(", "));
        }
    }
    Ok(out)
}

/// The family list a style's face is drawn from: `"name, substitutes"` when the font table gives `name` substitutes
/// ([`font_alt_names`]), so the renderer takes the first installed one (`FontBook::resolve`).
fn with_alt_name(family: &str, alts: &BTreeMap<String, String>) -> Option<String> {
    let alt = alts.get(&family.trim().to_lowercase())?;
    (!family.contains(',')).then(|| format!("{family}, {alt}"))
}

/// Gives the runs and paragraph marks of a layout copy of the document the font table's alternate names ([`font_alt_names`]).
/// Only the layout copy: the model keeps the name the document gives, which a save writes back.
pub fn apply_alt_names(document: &mut designllm_contracts::FlowDocument, mark_styles: &mut BTreeMap<String, Style>, alts: &BTreeMap<String, String>) {
    if alts.is_empty() {
        return;
    }
    designllm_flow::tree::for_each_paragraph_mut(document, |p| {
        for run in &mut p.runs {
            alt_named(&mut run.style, alts);
        }
    });
    for style in mark_styles.values_mut() {
        alt_named(style, alts);
    }
}

/// The font and East Asian font of `style` with their alternate names ([`with_alt_name`]).
fn alt_named(style: &mut Style, alts: &BTreeMap<String, String>) {
    if let Some(family) = with_alt_name(&style.font_family, alts) {
        style.font_family = family;
    }
    if let Some(family) = style.east_asia_family.as_deref().and_then(|east| with_alt_name(east, alts)) {
        style.east_asia_family = Some(family);
    }
}

/// [`apply_alt_names`] with the font table of the artifact's original package (none: nothing changes).
pub(crate) fn alt_names_for_layout(
    artifact: &designllm_contracts::Artifact,
    context: &designllm_contracts::EngineContext<'_>,
    document: &mut designllm_contracts::FlowDocument,
    mark_styles: &mut BTreeMap<String, Style>,
) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let original = crate::engine::load_original(context.assets, &native.asset)?;
    let package = crate::guard::open_input_package(&original.bytes)?;
    let rels = crate::write::read_rels(&package, &original.doc_part)?;
    let Some(part) = crate::write::related_part(&rels, &original.doc_part, REL_FONT_TABLE) else { return Ok(()) };
    let Ok(bytes) = package.part(&part) else { return Ok(()) };
    // A font table Word cannot read changes nothing either. An installed font keeps its name: only the missing ones take the list,
    // so rules that read a family name see the document's.
    let installed: std::collections::BTreeSet<String> = context.renderer.available_fonts().iter().map(|f| f.trim().to_lowercase()).collect();
    let mut alts = font_alt_names(bytes).unwrap_or_default();
    alts.retain(|name, _| !installed.contains(name));
    apply_alt_names(document, mark_styles, &alts);
    Ok(())
}

/// Whether Word 16 leaves the columns before a continuous section break unbalanced (`flow::LayoutOptions::no_column_balance`):
/// the settings part turns on `w:compat/w:noColumnBalance` and Word opens the document in compatibility mode (`compatibilityMode`
/// below 15, or none). In mode 15 Word balances the columns anyway (word-layout-model.md §4.17).
pub(crate) fn no_column_balance(artifact: &designllm_contracts::Artifact, context: &designllm_contracts::EngineContext<'_>) -> DltResult<bool> {
    let Some(native) = artifact.native.as_ref() else { return Ok(false) };
    let original = crate::engine::load_original(context.assets, &native.asset)?;
    if !original.legacy_tables {
        return Ok(false);
    }
    let package = crate::guard::open_input_package(&original.bytes)?;
    let rels = crate::write::read_rels(&package, &original.doc_part)?;
    let part = crate::write::related_part(&rels, &original.doc_part, crate::engine::REL_SETTINGS).unwrap_or_else(|| crate::engine::SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&part) else { return Ok(false) };
    no_column_balance_in(bytes)
}

/// `w:compat/w:noColumnBalance` in a settings part: present without `w:val` or with a true value.
fn no_column_balance_in(settings: &[u8]) -> DltResult<bool> {
    let tree = tree::Tree::parse(settings)?;
    let compat = tree.root().children().filter(|n| n.is_element()).find(|n| tree::is_w(*n, "compat"));
    let flag = compat.and_then(|compat| compat.children().find(|n| tree::is_w(*n, "noColumnBalance")));
    Ok(flag.is_some_and(|node| crate::props::on_off(tree::w_attr(node, "val"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units;

    /// `w:compat/w:noColumnBalance` (column_balance_cases.py, record 356).
    #[test]
    fn no_column_balance_is_read_from_the_compat_settings() {
        let settings = |compat: &str| format!(r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:compat>{compat}</w:compat></w:settings>"#);
        assert!(no_column_balance_in(settings("<w:noColumnBalance/>").as_bytes()).unwrap());
        assert!(no_column_balance_in(settings(r#"<w:noColumnBalance w:val="1"/>"#).as_bytes()).unwrap());
        assert!(!no_column_balance_in(settings(r#"<w:noColumnBalance w:val="0"/>"#).as_bytes()).unwrap());
        assert!(!no_column_balance_in(settings("<w:doNotExpandShiftReturn/>").as_bytes()).unwrap());
    }

    /// The faces Word 16 draws a missing font of the font table in (altname_cases.py, fontsub_cases.py, a new Word per case).
    #[test]
    fn font_alt_names_follow_the_alternate_name_then_the_character_set() {
        let font = |name: &str, inner: &str| format!(r#"<w:font w:name="{name}">{inner}</w:font>"#);
        let xml = [
            font("Bremen Bd BT", r#"<w:altName w:val="Courier New"/><w:charset w:val="00"/>"#),
            font("Liberation Serif", r#"<w:altName w:val="Times New Roman"/><w:charset w:val="80"/>"#),
            font("Liberation Sans", r#"<w:altName w:val="Arial"/>"#),
            font("Mangal", r#"<w:charset w:val="00"/>"#),
            font("Zq Roman", r#"<w:panose1 w:val="02020603050405020304"/><w:charset w:val="00"/><w:family w:val="roman"/>"#),
            font("Zq Ko Roman", r#"<w:charset w:val="81"/><w:family w:val="roman"/>"#),
            font("Zq Ko", r#"<w:charset w:val="81"/><w:family w:val="swiss"/>"#),
            font("Zq Ja", r#"<w:charset w:val="80"/><w:family w:val="roman"/>"#),
            font("Zq Zh", r#"<w:charset w:val="86"/>"#),
        ]
        .concat();
        let xml = format!(r#"<w:fonts xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{xml}</w:fonts>"#);
        let alts = font_alt_names(xml.as_bytes()).unwrap();
        let expected = [
            ("bremen bd bt", "Courier New, Calibri"),
            ("liberation sans", "Arial, Calibri"),
            ("mangal", "Calibri"),
            ("zq ko roman", "Batang"),
            ("zq ko", "Malgun Gothic"),
            ("zq ja", "Yu Gothic"),
            ("zq zh", "Microsoft YaHei"),
        ];
        assert_eq!(alts, expected.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>());
        assert_eq!(with_alt_name("Bremen Bd BT", &alts).as_deref(), Some("Bremen Bd BT, Courier New, Calibri"));
        assert_eq!(with_alt_name("Arial", &alts), None);
    }

    const STYLES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="Malgun Gothic"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="LunaTitle"><w:name w:val="Luna Fixture Title"/><w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="120"/></w:pPr><w:rPr><w:b/><w:color w:val="17365D"/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="character" w:styleId="LunaAccent"><w:name w:val="Luna Accent"/><w:rPr><w:color w:val="0066CC"/><w:i/></w:rPr></w:style></w:styles>"#;

    #[test]
    fn effective_run_style_follows_direct_then_character_then_paragraph_then_defaults() {
        let table = StyleTable::parse(Some(STYLES)).unwrap();
        // Title paragraph, plain run: bold + 16pt + 17365D from the paragraph style.
        let plain = table.run_style(Some("LunaTitle"), None, &RunProps::default());
        assert!(plain.bold);
        assert_eq!(plain.font_size, 16 * EMU_PER_PT);
        assert_eq!(plain.color, "#17365D");
        assert_eq!(plain.font_family, "Arial");
        // Character style overrides color and italic over the paragraph style, bold stays inherited.
        let accent = table.run_style(Some("LunaTitle"), Some("LunaAccent"), &RunProps::default());
        assert_eq!(accent.color, "#0066CC");
        assert!(accent.italic);
        assert!(accent.bold);
        // Direct props win over everything.
        let direct = RunProps { color: Some("#FF0000".into()), bold: Some(false), ..RunProps::default() };
        let styled = table.run_style(Some("LunaTitle"), Some("LunaAccent"), &direct);
        assert_eq!(styled.color, "#FF0000");
        assert!(!styled.bold);
    }

    #[test]
    fn paragraph_format_uses_style_chain_and_doc_defaults() {
        let table = StyleTable::parse(Some(STYLES)).unwrap();
        let title = table.para_format(Some("LunaTitle"), &ParaProps::default());
        assert_eq!(title.space_after, 120 * 635);
        let plain = table.para_format(None, &ParaProps::default());
        assert_eq!(plain.space_after, 160 * 635);
        assert_eq!(plain.align, "left");
        assert!(!plain.page_break_before);
    }

    #[test]
    fn page_break_before_follows_direct_then_style_chain_then_defaults() {
        let xml: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault><w:pPr><w:pageBreakBefore/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:pageBreakBefore w:val="0"/><w:spacing w:before="120" w:line="360" w:lineRule="auto"/><w:ind w:firstLine="200"/><w:jc w:val="center"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:pageBreakBefore/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Heading1"/></w:style></w:styles>"#;
        let table = StyleTable::parse(Some(xml)).unwrap();
        let on = ParaProps { page_break_before: Some(true), ..ParaProps::default() };
        let off = ParaProps { page_break_before: Some(false), ..ParaProps::default() };
        // Style chain: Heading2 -> Heading1 (on, inherited through basedOn).
        assert!(table.para_format(Some("Heading2"), &ParaProps::default()).page_break_before);
        // Direct value wins over the style: a direct off overrides the style's on, and the reverse.
        assert!(!table.para_format(Some("Heading1"), &off).page_break_before);
        assert!(table.para_format(Some("Normal"), &on).page_break_before);
        // Normal sets off, so a paragraph in it without a direct value is off, not the document default on.
        assert!(!table.para_format(Some("Normal"), &ParaProps::default()).page_break_before);
        // No paragraph style: the default paragraph style (Normal) applies.
        assert!(!table.para_format(None, &ParaProps::default()).page_break_before);
        // A style missing from the table takes the default paragraph style (Normal, off), not the document default (pPrDefault, on).
        assert!(!table.para_format(Some("Missing"), &ParaProps::default()).page_break_before);
    }

    /// The style family of docs/office/word-tab-model.md §4.6 (`tab_cases.py fam_style`): the stops Word placed `L001`, `C001` and
    /// `R001` at in each case.
    #[test]
    fn tab_stops_merge_defaults_style_chain_and_own_with_clear() {
        use designllm_flow::{TabAlign, TabLeader, TabSet, TabStop};
        let xml = |defaults: &str| format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault><w:pPr>{defaults}</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="TabA"><w:name w:val="TabA"/><w:basedOn w:val="Normal"/><w:pPr><w:tabs><w:tab w:val="center" w:pos="4513"/><w:tab w:val="right" w:pos="9026"/></w:tabs></w:pPr></w:style><w:style w:type="paragraph" w:styleId="TabB"><w:name w:val="TabB"/><w:basedOn w:val="TabA"/><w:pPr><w:tabs><w:tab w:val="clear" w:pos="9026"/><w:tab w:val="left" w:pos="6000"/></w:tabs></w:pPr></w:style></w:styles>"#);
        let table = StyleTable::parse(Some(xml("").as_bytes())).unwrap();
        let own = |tabs: &str| {
            let doc = format!(r#"<w:pPr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:tabs>{tabs}</w:tabs></w:pPr>"#);
            let tree = roxmltree::Document::parse(&doc).unwrap();
            ParaProps::parse(Some(tree.root_element()))
        };
        let stop = |twips: i64, align: TabAlign| TabStop { pos: units::twips_to_emu(twips).unwrap(), align, leader: TabLeader::None };
        let center = stop(4513, TabAlign::Center);
        let right = stop(9026, TabAlign::Right);
        let set = |stops: Vec<TabStop>| TabSet { stops, bars: Vec::new() };
        // basic: the style's stops.
        assert_eq!(table.para_tabs(Some("TabA"), &ParaProps::default()), set(vec![center, right]));
        // clear: the paragraph removes the style's centre stop.
        assert_eq!(table.para_tabs(Some("TabA"), &own(r#"<w:tab w:val="clear" w:pos="4513"/>"#)), set(vec![right]));
        // add: the paragraph's stop joins the style's, in position order.
        assert_eq!(table.para_tabs(Some("TabA"), &own(r#"<w:tab w:val="left" w:pos="2000"/>"#)), set(vec![stop(2000, TabAlign::Left), center, right]));
        // based: TabB clears TabA's right stop and adds a left one.
        assert_eq!(table.para_tabs(Some("TabB"), &ParaProps::default()), set(vec![center, stop(6000, TabAlign::Left)]));
        // move: clear and a new right stop.
        assert_eq!(
            table.para_tabs(Some("TabA"), &own(r#"<w:tab w:val="clear" w:pos="9026"/><w:tab w:val="right" w:pos="8000"/>"#)),
            set(vec![center, stop(8000, TabAlign::Right)])
        );
        // docdefault: pPrDefault's stop, under the default paragraph style.
        let defaults = StyleTable::parse(Some(xml(r#"<w:tabs><w:tab w:val="left" w:pos="3000"/></w:tabs>"#).as_bytes())).unwrap();
        assert_eq!(defaults.para_tabs(None, &ParaProps::default()), set(vec![stop(3000, TabAlign::Left)]));
        // Bars are lines, kept apart from the stops; `end`, `num` and the leaders read as Word draws them.
        let mixed = own(r#"<w:tab w:val="bar" w:pos="2880"/><w:tab w:val="end" w:pos="8640" w:leader="heavy"/><w:tab w:val="num" w:pos="1440" w:leader="middleDot"/><w:tab w:val="decimal" w:pos="4320" w:leader="hyphen"/>"#);
        let got = table.para_tabs(Some("Normal"), &mixed);
        assert_eq!(got.bars, vec![units::twips_to_emu(2880).unwrap()]);
        let read: Vec<(i64, TabAlign, TabLeader)> = got.stops.iter().map(|s| (s.pos / 635, s.align, s.leader)).collect();
        assert_eq!(read, vec![(1440, TabAlign::Left, TabLeader::MiddleDot), (4320, TabAlign::Decimal, TabLeader::Hyphen), (8640, TabAlign::Right, TabLeader::Underscore)]);
        // No tabs anywhere: an empty set.
        assert_eq!(table.para_tabs(None, &ParaProps::default()), TabSet::default());
    }

    #[test]
    fn widow_control_follows_direct_then_style_chain_then_defaults_and_is_on_when_unset() {
        let xml: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault><w:pPr><w:widowControl w:val="0"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Keep"><w:name w:val="Keep"/><w:basedOn w:val="Normal"/><w:pPr><w:widowControl/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Plain"><w:name w:val="Plain"/><w:basedOn w:val="Keep"/></w:style><w:style w:type="paragraph" w:styleId="Loose"><w:name w:val="Loose"/><w:basedOn w:val="Keep"/><w:pPr><w:widowControl w:val="0"/></w:pPr></w:style></w:styles>"#;
        let table = StyleTable::parse(Some(xml)).unwrap();
        let on = ParaProps { widow_control: Some(true), ..ParaProps::default() };
        let off = ParaProps { widow_control: Some(false), ..ParaProps::default() };
        // Style chain: Plain -> Keep (on, inherited through basedOn); Loose sets off itself.
        assert!(table.para_widow_control(Some("Plain"), &ParaProps::default()));
        assert!(!table.para_widow_control(Some("Loose"), &ParaProps::default()));
        // A direct value wins over the style.
        assert!(table.para_widow_control(Some("Loose"), &on));
        assert!(!table.para_widow_control(Some("Plain"), &off));
        // Normal sets nothing, so the document default (pPrDefault, off) applies, also to a missing style.
        assert!(!table.para_widow_control(Some("Normal"), &ParaProps::default()));
        assert!(!table.para_widow_control(Some("Missing"), &ParaProps::default()));
        // With no styles at all, the paragraph keeps widow control.
        assert!(StyleTable::parse(None).unwrap().para_widow_control(None, &ParaProps::default()));
    }

    #[test]
    fn keep_next_follows_direct_then_style_chain_then_defaults_and_is_off_when_unset() {
        let styles = |defaults: &str| format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault><w:pPr>{defaults}</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading"><w:name w:val="Heading"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Plain"><w:name w:val="Plain"/><w:basedOn w:val="Heading"/></w:style><w:style w:type="paragraph" w:styleId="Loose"><w:name w:val="Loose"/><w:basedOn w:val="Heading"/><w:pPr><w:keepNext w:val="0"/></w:pPr></w:style></w:styles>"#);
        let table = StyleTable::parse(Some(styles("").as_bytes())).unwrap();
        let on = ParaProps { keep_next: Some(true), ..ParaProps::default() };
        let off = ParaProps { keep_next: Some(false), ..ParaProps::default() };
        // Style chain: Plain -> Heading (on, inherited through basedOn); Loose sets off itself.
        assert!(table.para_keep_next(Some("Heading"), &ParaProps::default()));
        assert!(table.para_keep_next(Some("Plain"), &ParaProps::default()));
        assert!(!table.para_keep_next(Some("Loose"), &ParaProps::default()));
        // A direct value wins over the style.
        assert!(table.para_keep_next(Some("Loose"), &on));
        assert!(!table.para_keep_next(Some("Plain"), &off));
        // Normal sets nothing and there is no document default, so the paragraph does not keep; also a missing style.
        assert!(!table.para_keep_next(Some("Normal"), &ParaProps::default()));
        assert!(!table.para_keep_next(Some("Missing"), &ParaProps::default()));
        assert!(!StyleTable::parse(None).unwrap().para_keep_next(None, &ParaProps::default()));
        // A document default of keepNext reaches a paragraph whose style sets nothing.
        let defaulted = StyleTable::parse(Some(styles("<w:keepNext/>").as_bytes())).unwrap();
        assert!(defaulted.para_keep_next(Some("Normal"), &ParaProps::default()));
        assert!(!defaulted.para_keep_next(Some("Loose"), &ParaProps::default()));
    }

    #[test]
    fn a_missing_style_takes_the_default_paragraph_chain_for_every_paragraph_field() {
        let xml: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:after="160"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:pageBreakBefore/><w:spacing w:before="120" w:line="360" w:lineRule="auto"/><w:ind w:firstLine="200"/><w:jc w:val="center"/></w:pPr></w:style></w:styles>"#;
        let table = StyleTable::parse(Some(xml)).unwrap();
        let normal = table.para_format(Some("Normal"), &ParaProps::default());
        let missing = table.para_format(Some("Missing"), &ParaProps::default());
        // Sanity: Normal sets each field, so a missing style that falls back to pPrDefault would differ.
        assert_eq!(normal.align, "center");
        assert_eq!(normal.space_before, 120 * 635);
        assert!(normal.line_spacing != 0 || normal.line_spacing_percent.is_some());
        assert_ne!(normal.indent, 0);
        assert!(normal.page_break_before);
        assert_eq!(normal.space_after, 160 * 635);
        assert_eq!(missing.align, normal.align);
        assert_eq!(missing.space_before, normal.space_before);
        assert_eq!(missing.line_spacing, normal.line_spacing);
        assert_eq!(missing.line_spacing_percent, normal.line_spacing_percent);
        assert_eq!(missing.indent, normal.indent);
        assert_eq!(missing.page_break_before, normal.page_break_before);
        // space_after is not set by Normal, so both fall through to pPrDefault.
        assert_eq!(missing.space_after, normal.space_after);
    }

    #[test]
    fn a_missing_style_takes_the_default_paragraph_chain_for_run_format() {
        let xml: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="Batang"/><w:b/><w:i/><w:color w:val="112233"/><w:sz w:val="28"/></w:rPr></w:style></w:styles>"#;
        let table = StyleTable::parse(Some(xml)).unwrap();
        let normal = table.run_style(Some("Normal"), None, &RunProps::default());
        let missing = table.run_style(Some("NoSuchStyle"), None, &RunProps::default());
        // Sanity: Normal sets every run field, so a fallback to the document defaults (10 pt, Calibri) would differ.
        assert_eq!(normal.font_family, "Batang");
        assert_eq!(normal.font_size, 14 * EMU_PER_PT);
        assert_eq!(normal.color, "#112233");
        assert!(normal.bold && normal.italic);
        assert_eq!(missing.font_family, normal.font_family);
        assert_eq!(missing.font_size, normal.font_size);
        assert_eq!(missing.color, normal.color);
        assert_eq!(missing.bold, normal.bold);
        assert_eq!(missing.italic, normal.italic);
        // No pStyle reads the same default paragraph chain.
        let none = table.run_style(None, None, &RunProps::default());
        assert_eq!(none.font_family, normal.font_family);
        assert_eq!(none.font_size, normal.font_size);
    }

    #[test]
    fn paragraph_style_type_controls_the_chain_and_default() {
        let xml = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:default="1" w:styleId="Normal"><w:pPr><w:jc w:val="center"/></w:pPr><w:rPr><w:sz w:val="28"/></w:rPr></w:style><w:style w:styleId="Implicit"><w:pPr><w:jc w:val="right"/></w:pPr><w:rPr><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="character" w:styleId="Char"><w:pPr><w:jc w:val="left"/></w:pPr><w:rPr><w:sz w:val="40"/></w:rPr></w:style><w:style w:type="table" w:styleId="Table"><w:pPr><w:jc w:val="left"/></w:pPr><w:rPr><w:sz w:val="42"/></w:rPr></w:style><w:style w:type="numbering" w:styleId="Number"><w:rPr><w:sz w:val="44"/></w:rPr></w:style></w:styles>"#;
        let table = StyleTable::parse(Some(xml)).unwrap();
        assert_eq!(table.default_paragraph_style(), Some("Normal"));
        for id in ["Char", "Table", "Number", "Missing"] {
            assert_eq!(table.para_format(Some(id), &ParaProps::default()).align, "center");
            assert_eq!(table.run_style(Some(id), None, &RunProps::default()).font_size, 14 * EMU_PER_PT);
        }
        assert_eq!(table.para_format(Some("Implicit"), &ParaProps::default()).align, "right");
        assert_eq!(table.run_style(Some("Implicit"), None, &RunProps::default()).font_size, 16 * EMU_PER_PT);
        assert_eq!(table.model_style("Char").font_size, 20 * EMU_PER_PT);
        let listed = list_flow_styles(xml).unwrap();
        assert!(listed.styles.iter().any(|s| s.id == "Implicit" && s.kind == FlowStyleKind::Paragraph));
    }

    #[test]
    fn overrides_change_the_style_and_the_rewritten_styles_xml_is_consistent() {
        let mut table = StyleTable::parse(Some(STYLES)).unwrap();
        let mut overrides = Overrides::new();
        overrides.insert("LunaTitle".into(), StyleOverride { rpr: RunProps { font_size: Some(20 * EMU_PER_PT), ..RunProps::default() }, ppr: ParaProps::default() });
        table.apply_overrides(&overrides);
        assert_eq!(table.run_style(Some("LunaTitle"), None, &RunProps::default()).font_size, 20 * EMU_PER_PT);

        let rewritten = write_style_overrides(STYLES, &table, &overrides).unwrap();
        let reparsed = StyleTable::parse(Some(&rewritten)).unwrap();
        assert_eq!(reparsed.run_style(Some("LunaTitle"), None, &RunProps::default()).font_size, 20 * EMU_PER_PT);
        // Unrelated styles are byte-identical.
        let accent_before = &STYLES[find(STYLES, b"<w:style w:type=\"character\"")..];
        assert!(rewritten.windows(accent_before.len()).any(|w| w == accent_before));
    }

    fn find(hay: &[u8], needle: &[u8]) -> usize {
        hay.windows(needle.len()).position(|w| w == needle).expect("needle present")
    }

    #[test]
    fn units_for_font_size_match_half_points() {
        let (hp, applied) = units::to_half_points(16 * EMU_PER_PT).unwrap();
        assert_eq!((hp, applied), (32, 32 * 6_350));
    }

    #[test]
    fn theme_font_references_resolve_through_the_theme_part() {
        let styles: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:hAnsiTheme="minorHAnsi" w:cstheme="minorBidi"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/></w:rPr></w:style></w:styles>"#;
        let theme: &[u8] = br#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
        let table = StyleTable::parse_with_theme(Some(styles), Some(theme)).unwrap();
        assert_eq!(table.run_style(None, None, &RunProps::default()).font_family, "Calibri");
        assert_eq!(table.run_style(Some("Heading1"), None, &RunProps::default()).font_family, "Calibri Light");
        // Without the theme part the references name no face, so the fallback applies.
        let without_theme = StyleTable::parse(Some(styles)).unwrap();
        assert_eq!(without_theme.run_style(None, None, &RunProps::default()).font_family, FALLBACK_FONT);
    }

    #[test]
    fn a_chain_without_any_font_takes_the_office_minor_font() {
        let table = StyleTable::parse(None).unwrap();
        assert_eq!(table.run_style(None, None, &RunProps::default()).font_family, "Calibri");
        assert_eq!(FALLBACK_FONT, "Calibri");
    }

    /// Table styles for the table-layer tests. The document defaults give 160 twips after and 11 pt. TableNormal is the
    /// default table style (40 twips after), TableGrid is based on it (0 after, 9 pt), and Banded is based on TableGrid.
    const TABLE_STYLES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Body"><w:name w:val="Body"/><w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="120"/></w:pPr></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:pPr><w:spacing w:after="40"/></w:pPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="18"/></w:rPr></w:style><w:style w:type="table" w:styleId="Banded"><w:name w:val="Banded"/><w:basedOn w:val="TableGrid"/></w:style></w:styles>"#;

    /// The place of the only cell of a one-cell table.
    const ONE_CELL: CellPlace = CellPlace { row: 0, row_end: 0, col: 0, col_end: 0, rows: 1, cols: 1, index: 0, count: 1 };

    #[test]
    fn a_table_style_sits_between_the_document_defaults_and_the_paragraph_style() {
        let styles = StyleTable::parse(Some(TABLE_STYLES)).unwrap();
        let grid = styles.table_style_at(&TableLook { style: Some("TableGrid".into()), ..TableLook::default() }, ONE_CELL);
        // The document default gives 160 twips after; the table style's 0 replaces it.
        assert_eq!(styles.para_format(None, &ParaProps::default()).space_after, 160 * 635);
        assert_eq!(styles.para_format_in(None, &ParaProps::default(), Some(&grid)).space_after, 0);
        // A paragraph style sits above the table style.
        assert_eq!(styles.para_format_in(Some("Body"), &ParaProps::default(), Some(&grid)).space_after, 120 * 635);
        // Direct formatting sits above both.
        let direct = ParaProps { space_after: Some(60 * 635), ..ParaProps::default() };
        assert_eq!(styles.para_format_in(Some("Body"), &direct, Some(&grid)).space_after, 60 * 635);
        // Run formatting follows the same order: the table style's 9 pt replaces the 11 pt document default.
        assert_eq!(styles.run_style(None, None, &RunProps::default()).font_size, 11 * EMU_PER_PT);
        assert_eq!(styles.run_style_in(None, None, &RunProps::default(), Some(&grid)).font_size, 9 * EMU_PER_PT);
        let run_direct = RunProps { font_size: Some(10 * EMU_PER_PT), ..RunProps::default() };
        assert_eq!(styles.run_style_in(None, None, &run_direct, Some(&grid)).font_size, 10 * EMU_PER_PT);
    }

    #[test]
    fn a_table_without_a_table_style_takes_the_default_table_style_and_a_based_on_chain_adds_its_layers() {
        let styles = StyleTable::parse(Some(TABLE_STYLES)).unwrap();
        // No `w:tblStyle`: the default table style applies, not TableGrid. It is "Normal Table", which Word does not use (TS8,
        // U37): no layer, so the document default 160 twips after, not its 40.
        let default = styles.table_style_at(&TableLook::default(), ONE_CELL);
        assert_eq!(default.ppr.len(), 0);
        assert_eq!(styles.para_format_in(None, &ParaProps::default(), Some(&default)).space_after, 160 * 635);
        // Banded is based on TableGrid, which is based on TableNormal: two layers, base-most first. TableGrid's 0 wins.
        let banded = styles.table_style_at(&TableLook { style: Some("Banded".into()), ..TableLook::default() }, ONE_CELL);
        assert_eq!(banded.ppr.len(), 2);
        assert_eq!(styles.para_format_in(None, &ParaProps::default(), Some(&banded)).space_after, 0);
        assert_eq!(styles.run_style_in(None, None, &RunProps::default(), Some(&banded)).font_size, 9 * EMU_PER_PT);
    }

    /// Word 16's cell margins of a table without `w:tblCellMar` (record 265, word-layout-model.md §4.2 MAR2,
    /// tests/word-oracle/table_cell_widow_cases.py `M_*`): text-to-border 0 with no table style at all, 5.4 pt from a "Normal
    /// Table" whatever it holds (300 twips written), 15 pt from another default or named style's 300 twips, 10 pt top and bottom
    /// from a named style's 200 twips with its left and right 0 (the default "Normal Table" is not in its chain).
    #[test]
    fn table_cell_margins_follow_the_table_style_chain_as_word_16() {
        let mar = |l: i64| format!(r#"<w:tblPr><w:tblCellMar><w:left w:w="{l}" w:type="dxa"/><w:right w:w="{l}" w:type="dxa"/></w:tblCellMar></w:tblPr>"#);
        let normal = |l: i64| format!(r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>{}</w:style>"#, mar(l));
        let grid300 = format!(r#"<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Grid 300"/>{}</w:style>"#, mar(300));
        let plain_default = format!(r#"<w:style w:type="table" w:default="1" w:styleId="PlainDef"><w:name w:val="Plain Def"/>{}</w:style>"#, mar(300));
        let tb200 = r#"<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Grid TB"/><w:tblPr><w:tblCellMar><w:top w:w="200" w:type="dxa"/><w:bottom w:w="200" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#;
        let bare = r#"<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Bare"/><w:tblPr/></w:style>"#;
        let xml = |styles: &str| format!(r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{styles}</w:styles>"#);
        let tw = |t: i64| t * 635;
        let cases: [(&str, String, Option<&str>, [i64; 4]); 8] = [
            ("M_none", xml(""), None, [0; 4]),
            ("M_normal108", xml(&normal(108)), None, [0, tw(108), 0, tw(108)]),
            ("M_normal300", xml(&normal(300)), None, [0, tw(108), 0, tw(108)]),
            ("M_otherdefault300", xml(&plain_default), None, [0, tw(300), 0, tw(300)]),
            ("M_explicit300_normal108", xml(&(normal(108) + &grid300)), Some("Grid300"), [0, tw(300), 0, tw(300)]),
            ("M_explicit300_nodefault", xml(&grid300), Some("Grid300"), [0, tw(300), 0, tw(300)]),
            ("M_explicit_tb200", xml(&(normal(108) + tb200)), Some("Grid300"), [tw(200), 0, tw(200), 0]),
            ("M_explicit_bare_otherdefault300", xml(&(plain_default.clone() + bare)), Some("Grid300"), [0; 4]),
        ];
        for (name, styles_xml, style, want) in cases {
            let styles = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
            assert_eq!(styles.table_cell_margins(style), want, "{name}");
        }
        // No styles part at all (`M_nostylespart`).
        assert_eq!(StyleTable::parse(None).unwrap().table_cell_margins(None), [0; 4]);
    }

    #[test]
    fn a_table_border_takes_its_width_from_the_table_style_chain() {
        // TableGrid gives every edge a 0.5 pt line (`sz="4"`, automatic colour, which is black). Derived is based on it.
        // TableNormal, the default table style, gives no border.
        const BORDERS: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style><w:style w:type="table" w:styleId="Derived"><w:name w:val="Derived"/><w:basedOn w:val="TableGrid"/></w:style></w:styles>"#;
        const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let edges = |tbl_pr: &str| {
            let doc = roxmltree::Document::parse(tbl_pr).unwrap();
            table_border_edges(Some(doc.root_element()))
        };
        let styles = StyleTable::parse(Some(BORDERS)).unwrap();
        let grid = BorderLine { color: "#000000".into(), width: 6_350, layout: 6_350 };
        let none = TableBorderEdges::new();
        assert_eq!(styles.table_border_line(Some("TableGrid"), &none), Some(grid.clone()));
        assert_eq!(styles.table_border_line(Some("Derived"), &none), Some(grid.clone()));
        // No `w:tblStyle`: the default table style, which has no border.
        assert_eq!(styles.table_border_line(None, &none), None);
        // The table's own edges win over the style edge by edge. Here every edge but insideH is nil, and insideH is 1.5 pt red.
        let own = edges(&format!(r#"<w:tblPr {NS}><w:tblBorders><w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/><w:right w:val="nil"/><w:insideH w:val="single" w:sz="12" w:color="FF0000"/></w:tblBorders></w:tblPr>"#));
        assert_eq!(styles.table_border_line(Some("TableGrid"), &own), Some(BorderLine { color: "#FF0000".into(), width: 19_050, layout: 19_050 }));
        // All edges nil: no line, though the style has one.
        let all_nil = edges(&format!(r#"<w:tblPr {NS}><w:tblBorders><w:top w:val="nil"/><w:left w:val="none"/><w:bottom w:val="nil"/><w:right w:val="nil"/><w:insideH w:val="nil"/><w:insideV w:val="nil"/></w:tblBorders></w:tblPr>"#));
        assert_eq!(styles.table_border_line(Some("TableGrid"), &all_nil), None);
        // `start` and `end` name the left and right edges.
        let strict = edges(&format!(r#"<w:tblPr {NS}><w:tblBorders><w:start w:val="single" w:sz="8" w:color="00FF00"/></w:tblBorders></w:tblPr>"#));
        assert_eq!(strict.get("left"), Some(&Some(BorderLine { color: "#00FF00".into(), width: 12_700, layout: 12_700 })));
    }

    #[test]
    fn a_border_line_takes_its_layout_width_from_its_line_type() {
        // Word 16 (word-layout-model.md §4.2, STYLE): double is three widths, thinThickSmallGap the width and 1.5 pt; the drawn
        // line stays sz / 8 pt.
        const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let edge = |val: &str| {
            let xml = format!(r#"<w:tcPr {NS}><w:tcBorders><w:bottom w:val="{val}" w:sz="12" w:color="auto"/></w:tcBorders></w:tcPr>"#);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let line = border_edges(Some(doc.root_element()), "tcBorders").remove("bottom").flatten().unwrap();
            (line.width, line.layout)
        };
        for val in ["single", "thick", "dotted", "dashed", "wave"] {
            assert_eq!(edge(val), (19_050, 19_050), "{val}");
        }
        assert_eq!(edge("double"), (19_050, 57_150));
        assert_eq!(edge("thinThickSmallGap"), (19_050, 38_100));
    }

    #[test]
    fn a_table_style_gives_its_row_properties_and_its_first_row_height() {
        // T3 sets cantSplit and tblHeader for its rows and a 30 pt exact height for its first row; its own row height is not
        // read. Derived is based on it and turns tblHeader off.
        const STYLES: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style><w:style w:type="table" w:styleId="T3"><w:name w:val="T3"/><w:basedOn w:val="TableNormal"/><w:trPr><w:cantSplit/><w:trHeight w:val="600" w:hRule="exact"/><w:tblHeader/></w:trPr><w:tblStylePr w:type="firstRow"><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr></w:tblStylePr></w:style><w:style w:type="table" w:styleId="Derived"><w:name w:val="Derived"/><w:basedOn w:val="T3"/><w:trPr><w:tblHeader w:val="0"/></w:trPr></w:style></w:styles>"#;
        let styles = StyleTable::parse(Some(STYLES)).unwrap();
        assert_eq!(styles.table_row_props(Some("T3")), RowProps { cant_split: Some(true), header: Some(true) });
        assert_eq!(styles.table_row_props(Some("Derived")), RowProps { cant_split: Some(true), header: Some(false) });
        assert_eq!(styles.table_row_props(None), RowProps::default());
        let exact = designllm_flow::RowHeight { rule: designllm_flow::RowHeightRule::Exact, value: 30 * EMU_PER_PT };
        assert_eq!(styles.first_row_height(Some("Derived")), Some(exact));
        assert_eq!(styles.first_row_height(None), None);
    }

    #[test]
    fn a_table_look_reads_its_attributes_before_the_hex_value() {
        fn look(tbl_pr: &str) -> TableLook {
            let doc = roxmltree::Document::parse(tbl_pr).unwrap();
            TableLook::parse(Some(doc.root_element()))
        }
        const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        // 0x0420 is first row (0x0020) and no vertical banding (0x0400).
        let bits = look(&format!(r#"<w:tblPr {NS}><w:tblStyle w:val="Banded"/><w:tblLook w:val="0420"/></w:tblPr>"#));
        assert_eq!(bits, TableLook { style: Some("Banded".into()), first_row: true, no_v_band: true, ..TableLook::default() });
        // An attribute wins over its bit: firstRow="0" clears the bit, and lastRow="1" sets a switch the value does not give.
        let attributes = look(&format!(r#"<w:tblPr {NS}><w:tblLook w:val="0420" w:firstRow="0" w:lastRow="1"/></w:tblPr>"#));
        assert_eq!(attributes, TableLook { last_row: true, no_v_band: true, ..TableLook::default() });
        // With no `w:tblLook`, every switch is off, and the style is still read.
        let none = look(&format!(r#"<w:tblPr {NS}><w:tblStyle w:val="Banded"/></w:tblPr>"#));
        assert_eq!(none, TableLook { style: Some("Banded".into()), ..TableLook::default() });
        assert_eq!(TableLook::parse(None), TableLook::default());
    }

    /// Conditional formats. `Banded`: first row bold, 14 pt, 1F4E79; band 1 rows italic; band 2 rows 0070C0. `Banded2`:
    /// the same bands with two-row bands and a bold first row (a first row leaves the band numbers only when the style defines
    /// its format, TS8). `Corners`: first and last row, first and last column, and nwCell. `Derived`:
    /// based on `Banded`, and changes only its first-row colour.
    const TABLE_CONDITIONS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style><w:style w:type="table" w:styleId="Banded"><w:name w:val="Banded"/><w:tblPr><w:tblStyleRowBandSize w:val="1"/></w:tblPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="1F4E79"/><w:sz w:val="28"/></w:rPr></w:tblStylePr><w:tblStylePr w:type="band1Horz"><w:rPr><w:i/></w:rPr></w:tblStylePr><w:tblStylePr w:type="band2Horz"><w:rPr><w:color w:val="0070C0"/></w:rPr></w:tblStylePr></w:style><w:style w:type="table" w:styleId="Banded2"><w:name w:val="Banded2"/><w:tblPr><w:tblStyleRowBandSize w:val="2"/></w:tblPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr></w:tblStylePr><w:tblStylePr w:type="band1Horz"><w:rPr><w:i/></w:rPr></w:tblStylePr><w:tblStylePr w:type="band2Horz"><w:rPr><w:color w:val="0070C0"/></w:rPr></w:tblStylePr></w:style><w:style w:type="table" w:styleId="Corners"><w:name w:val="Corners"/><w:tblStylePr w:type="firstRow"><w:rPr><w:sz w:val="28"/></w:rPr></w:tblStylePr><w:tblStylePr w:type="lastRow"><w:rPr><w:b/></w:rPr></w:tblStylePr><w:tblStylePr w:type="firstCol"><w:rPr><w:color w:val="FF0000"/></w:rPr></w:tblStylePr><w:tblStylePr w:type="lastCol"><w:rPr><w:i/></w:rPr></w:tblStylePr><w:tblStylePr w:type="nwCell"><w:rPr><w:sz w:val="32"/></w:rPr></w:tblStylePr></w:style><w:style w:type="table" w:styleId="Derived"><w:name w:val="Derived"/><w:basedOn w:val="Banded"/><w:tblStylePr w:type="firstRow"><w:rPr><w:color w:val="00FF00"/></w:rPr></w:tblStylePr></w:style></w:styles>"#;

    #[test]
    fn a_conditional_format_reaches_only_the_cells_its_position_and_the_look_select() {
        let styles = StyleTable::parse(Some(TABLE_CONDITIONS)).unwrap();
        let run = |look: &TableLook, row: usize| {
            let place = CellPlace { row, row_end: row, col: 0, col_end: 0, rows: 4, cols: 2, index: 0, count: 2 };
            styles.run_style_in(None, None, &RunProps::default(), Some(&styles.table_style_at(look, place)))
        };
        let look = TableLook { style: Some("Banded".into()), first_row: true, no_v_band: true, ..TableLook::default() };
        // The first row takes firstRow: bold, 14 pt, dark blue, and not italic.
        let header = run(&look, 0);
        assert!(header.bold && !header.italic);
        assert_eq!((header.font_size, header.color.as_str()), (14 * EMU_PER_PT, "#1F4E79"));
        // Band 1 is row 1 and row 3: italic. Band 2 is row 2: blue.
        assert!(run(&look, 1).italic && !run(&look, 1).bold);
        assert_eq!(run(&look, 2).color, "#0070C0");
        assert!(run(&look, 3).italic);
        // Without firstRow, row 0 is band 1 and takes no bold.
        let no_header = TableLook { first_row: false, ..look.clone() };
        assert!(!run(&no_header, 0).bold && run(&no_header, 0).italic);
        // With noHBand, no band format applies, and firstRow still does.
        let flat = TableLook { no_h_band: true, ..look.clone() };
        assert!(!run(&flat, 1).italic);
        assert!(run(&flat, 0).bold);
    }

    #[test]
    fn corner_formats_need_both_of_their_switches_and_win_over_the_row_and_column_formats() {
        let styles = StyleTable::parse(Some(TABLE_CONDITIONS)).unwrap();
        let run = |look: &TableLook, row: usize, col: usize| {
            let place = CellPlace { row, row_end: row, col, col_end: col, rows: 3, cols: 3, index: col, count: 3 };
            styles.run_style_in(None, None, &RunProps::default(), Some(&styles.table_style_at(look, place)))
        };
        let all = TableLook {
            style: Some("Corners".into()),
            first_row: true,
            last_row: true,
            first_col: true,
            last_col: true,
            no_h_band: true,
            no_v_band: true,
        };
        // Top left: nwCell's 16 pt beats firstRow's 14 pt, and firstCol's red still applies.
        let top_left = run(&all, 0, 0);
        assert_eq!((top_left.font_size, top_left.color.as_str()), (16 * EMU_PER_PT, "#FF0000"));
        // Top right has no neCell: firstRow's size and lastCol's italic.
        let top_right = run(&all, 0, 2);
        assert_eq!(top_right.font_size, 14 * EMU_PER_PT);
        assert!(top_right.italic);
        // Bottom left: lastRow's bold and firstCol's red. Bottom right: lastRow's bold and lastCol's italic.
        let bottom_left = run(&all, 2, 0);
        assert!(bottom_left.bold && bottom_left.color == "#FF0000");
        let bottom_right = run(&all, 2, 2);
        assert!(bottom_right.bold && bottom_right.italic);
        // The middle cell takes no conditional format.
        let middle = run(&all, 1, 1);
        assert!(!middle.bold && !middle.italic && middle.color != "#FF0000" && middle.font_size != 14 * EMU_PER_PT);
        // nwCell needs firstCol too: without it the top left is firstRow only.
        let no_first_col = TableLook { first_col: false, ..all.clone() };
        let row_only = run(&no_first_col, 0, 0);
        assert_eq!(row_only.font_size, 14 * EMU_PER_PT);
        assert_ne!(row_only.color, "#FF0000");
    }

    #[test]
    fn a_band_spans_the_row_band_size_rows_and_starts_under_the_first_row() {
        let styles = StyleTable::parse(Some(TABLE_CONDITIONS)).unwrap();
        let look = TableLook { style: Some("Banded2".into()), first_row: true, no_v_band: true, ..TableLook::default() };
        let run = |row: usize| {
            let place = CellPlace { row, row_end: row, col: 0, col_end: 0, rows: 6, cols: 1, index: 0, count: 1 };
            styles.run_style_in(None, None, &RunProps::default(), Some(&styles.table_style_at(&look, place)))
        };
        // Two-row bands under the header: rows 1 and 2 band 1, rows 3 and 4 band 2, row 5 band 1 again.
        assert!(run(1).italic && run(2).italic);
        assert_eq!(run(3).color, "#0070C0");
        assert_eq!(run(4).color, "#0070C0");
        assert!(run(5).italic);
    }

    #[test]
    fn a_derived_table_style_overrides_only_its_own_conditional_format() {
        let styles = StyleTable::parse(Some(TABLE_CONDITIONS)).unwrap();
        let look = TableLook { style: Some("Derived".into()), first_row: true, no_v_band: true, ..TableLook::default() };
        let run = |row: usize| {
            let place = CellPlace { row, row_end: row, col: 0, col_end: 0, rows: 4, cols: 2, index: 0, count: 2 };
            styles.run_style_in(None, None, &RunProps::default(), Some(&styles.table_style_at(&look, place)))
        };
        // The header keeps the base style's bold and 14 pt, and takes the derived colour.
        let header = run(0);
        assert!(header.bold);
        assert_eq!((header.font_size, header.color.as_str()), (14 * EMU_PER_PT, "#00FF00"));
        // The band format is the base style's.
        assert!(run(1).italic);
    }

    #[test]
    fn table_places_skip_the_columns_a_merge_from_above_covers_and_extend_spans() {
        // Row 0: A spans two rows in column 0, B is column 1. Row 1 has one model cell, which lands in column 1.
        let places = table_places(&[vec![(1, 2), (1, 1)], vec![(1, 1)]], 2);
        assert_eq!(places[0][0], CellPlace { row: 0, row_end: 1, col: 0, col_end: 0, rows: 2, cols: 2, index: 0, count: 2 });
        assert_eq!(places[0][1], CellPlace { row: 0, row_end: 0, col: 1, col_end: 1, rows: 2, cols: 2, index: 1, count: 2 });
        assert_eq!(places[1][0], CellPlace { row: 1, row_end: 1, col: 1, col_end: 1, rows: 2, cols: 2, index: 1, count: 2 });
        // A two-column span covers both columns of its row.
        let wide = table_places(&[vec![(2, 1)], vec![(1, 1), (1, 1)]], 2);
        assert_eq!((wide[0][0].col, wide[0][0].col_end), (0, 1));
        assert_eq!((wide[1][1].col, wide[1][1].col_end), (1, 1));
    }

    /// The colours of the cells of a TSHD table (`tshd::table`) under the styles `styles_xml`, as the parser gives them to
    /// `TableCell.fill`: row by row, `RRGGBB` or `-` for no colour, rows joined by ` / `.
    fn tshd_grid(styles_xml: &str, table_xml: &str) -> String {
        let styles = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
        let doc = roxmltree::Document::parse(table_xml).unwrap();
        let tbl = doc.root_element();
        let tbl_pr = tree::elements(tbl).into_iter().find(|n| is_w(*n, "tblPr"));
        let look = TableLook::word_shading(tbl_pr);
        let rows: Vec<Node<'_, '_>> = tree::elements(tbl).into_iter().filter(|n| is_w(*n, "tr")).collect();
        let mut out = Vec::new();
        for (r, tr) in rows.iter().enumerate() {
            let cells: Vec<Node<'_, '_>> = tree::elements(*tr).into_iter().filter(|n| is_w(*n, "tc")).collect();
            let mut colours = Vec::new();
            for (c, tc) in cells.iter().enumerate() {
                let own = tree::elements(*tc)
                    .into_iter()
                    .find(|n| is_w(*n, "tcPr"))
                    .and_then(|pr| tree::elements(pr).into_iter().find(|n| is_w(*n, "shd")))
                    .map(Shading::parse);
                let place = CellPlace { row: r, row_end: r, col: c, col_end: c, rows: rows.len(), cols: cells.len(), index: c, count: cells.len() };
                colours.push(styles.cell_fill(own.as_ref(), &look, place).map_or("-".to_string(), |hex| hex.trim_start_matches('#').to_string()));
            }
            out.push(colours.join(" "));
        }
        out.join(" / ")
    }

    /// Word 16, 7th measurement TSHD (word-layout-model.md §4.9, word-layout-model-7.jsonl): the colour of every cell of the
    /// 33 cases, from the last PDF fill rectangle over the cell's centre (`-`: none). The layer colours are `tshd::COLORS`.
    #[test]
    fn word_16_table_style_shading_paints_the_measured_cells() {
        use super::tshd::{self, Styles};
        const CASES: [(&str, Styles, Option<&str>, &str, &str); 33] = [
            ("all/all", Styles::Tshd, Some("AllCond"), "all", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("all/v04A0", Styles::Tshd, Some("AllCond"), "v04A0", "000080 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9"),
            ("all/a04A0", Styles::Tshd, Some("AllCond"), "a04A0", "000080 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9"),
            ("all/absent", Styles::Tshd, Some("AllCond"), "absent", "000080 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9"),
            ("all/v0000", Styles::Tshd, Some("AllCond"), "v0000", "D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9"),
            ("all/off", Styles::Tshd, Some("AllCond"), "off", "D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9"),
            ("all/lastonly", Styles::Tshd, Some("AllCond"), "lastonly", "D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / 00FF00 00FF00 00FF00 808000"),
            ("all/conflict", Styles::Tshd, Some("AllCond"), "conflict", "0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("all/v01E0", Styles::Tshd, Some("AllCond"), "v01E0", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("nocorner/all", Styles::Tshd, Some("NoCorner"), "all", "FF0000 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 00FF00 00FF00 00FF00 00FF00"),
            ("band2/v0000", Styles::Tshd, Some("Band2"), "v0000", "C0C0FF C0C0FF FFFFC0 FFFFC0 / C0C0FF C0C0FF FFFFC0 FFFFC0 / C0C0FF C0C0FF FFFFC0 FFFFC0 / C0C0FF C0C0FF FFFFC0 FFFFC0 / C0C0FF C0C0FF FFFFC0 FFFFC0 / C0C0FF C0C0FF FFFFC0 FFFFC0"),
            ("band2/frfc_bands", Styles::Tshd, Some("Band2"), "frfc_bands", "FF0000 FF0000 FF0000 FF0000 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0"),
            ("wholevsbase/all", Styles::Tshd, Some("WholeVsBase"), "all", "D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9"),
            ("derived/all", Styles::Tshd, Some("Derived"), "all", "000080 00FFFF 00FFFF 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("condauto/fr_bands", Styles::Tshd, Some("CondAuto"), "fr_bands", "- - - - / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9"),
            ("pattern/fr_bands", Styles::Tshd, Some("Pattern"), "fr_bands", "00FFFF 00FFFF 00FFFF 00FFFF / 7F7F7F 7F7F7F 7F7F7F 7F7F7F / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / 7F7F7F 7F7F7F 7F7F7F 7F7F7F / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / 7F7F7F 7F7F7F 7F7F7F 7F7F7F"),
            ("direct/all", Styles::Tshd, Some("AllCond"), "all", "404040 FF0000 FF0000 008000 / 0000FF - - FF00FF / 0000FF D9D9D9 00FFFF FF00FF / 0000FF FFFFFF D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("tblshd/all", Styles::Tshd, Some("AllCond"), "all", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
            ("default/v04A0", Styles::NormalShaded, None, "v04A0", "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -"),
            ("normalexplicit/v04A0", Styles::NormalShaded, Some("TableNormal"), "v04A0", "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -"),
            ("otherdefault/v04A0", Styles::OtherDefault, None, "v04A0", "FF0000 FF0000 FF0000 FF0000 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9"),
            ("nobaseh/hb_only", Styles::Tshd, Some("NoBaseH"), "hb_only", "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -"),
            ("nobaseh/v0000", Styles::Tshd, Some("NoBaseH"), "v0000", "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -"),
            ("nobasehv/absent", Styles::Tshd, Some("NoBaseHV"), "absent", "000080 FF0000 FF0000 FF0000 / 0000FF FFC0C0 FFC0C0 FFC0C0 / 0000FF C0FFC0 C0FFC0 C0FFC0 / 0000FF FFC0C0 FFC0C0 FFC0C0 / 0000FF C0FFC0 C0FFC0 C0FFC0 / 0000FF FFC0C0 FFC0C0 FFC0C0"),
            ("nobasehv/attr_fr1", Styles::Tshd, Some("NoBaseHV"), "attr_fr1", "000080 FF0000 FF0000 008000 / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 800000 00FF00 00FF00 808000"),
            ("nobasehv/attr_fr0", Styles::Tshd, Some("NoBaseHV"), "attr_fr0", "0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 800000 00FF00 00FF00 808000"),
            ("nobasehv/conflict", Styles::Tshd, Some("NoBaseHV"), "conflict", "0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 0000FF - - FF00FF / 800000 00FF00 00FF00 808000"),
            ("nobasehv/v04A0", Styles::Tshd, Some("NoBaseHV"), "v04A0", "000080 FF0000 FF0000 FF0000 / 0000FF FFC0C0 FFC0C0 FFC0C0 / 0000FF C0FFC0 C0FFC0 C0FFC0 / 0000FF FFC0C0 FFC0C0 FFC0C0 / 0000FF C0FFC0 C0FFC0 C0FFC0 / 0000FF FFC0C0 FFC0C0 FFC0C0"),
            ("wholeband1/hb_only", Styles::Tshd, Some("WholeBand1"), "hb_only", "FFC0C0 FFC0C0 FFC0C0 FFC0C0 / - - - - / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / - - - - / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / - - - -"),
            ("nobaseh1/hb_only", Styles::Tshd, Some("NoBaseH1"), "hb_only", "FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0"),
            ("baseband1/v0000", Styles::Tshd, Some("BaseBand1"), "v0000", "C0C0FF FFC0C0 C0C0FF FFC0C0 / C0C0FF D9D9D9 C0C0FF D9D9D9 / C0C0FF FFC0C0 C0C0FF FFC0C0 / C0C0FF D9D9D9 C0C0FF D9D9D9 / C0C0FF FFC0C0 C0C0FF FFC0C0 / C0C0FF D9D9D9 C0C0FF D9D9D9"),
            ("nobaseh2/fr_hb", Styles::Tshd, Some("NoBaseH2"), "fr_hb", "FF0000 FF0000 FF0000 FF0000 / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / FFC0C0 FFC0C0 FFC0C0 FFC0C0"),
            ("pattern/hb_only", Styles::Tshd, Some("Pattern"), "hb_only", "7F7F7F 7F7F7F 7F7F7F 7F7F7F / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / 7F7F7F 7F7F7F 7F7F7F 7F7F7F / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / 7F7F7F 7F7F7F 7F7F7F 7F7F7F / C0FFC0 C0FFC0 C0FFC0 C0FFC0"),
        ];
        let mut failures = Vec::new();
        for (id, styles, style, look, word) in CASES {
            let direct = if id == "direct/all" { tshd::direct_all() } else { Vec::new() };
            let tbl_shd = (id == "tblshd/all").then_some("A0A0A0");
            let styles_xml = format!("<w:styles {}>{}</w:styles>", tshd::NS, tshd::styles_extra(styles, true));
            let product = tshd_grid(&styles_xml, &tshd::table(style, look, &direct, tbl_shd));
            if product != word {
                failures.push(format!("tshd/{id}\n  Word    {word}\n  product {product}"));
            }
        }
        assert!(failures.is_empty(), "{} of 33 cases differ:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn a_shading_paints_its_pattern_colour_its_fill_or_a_mix() {
        let paint = |val: Option<&str>, color: Option<&str>, fill: Option<&str>| {
            Shading { val: val.map(str::to_string), color: color.map(str::to_string), fill: fill.map(str::to_string), ..Shading::default() }.paint(&Theme::default())
        };
        let rgb = |hex: &str| ShadingPaint::Color(hex.to_string());
        assert_eq!(paint(Some("nil"), None, None), ShadingPaint::Skip);
        assert_eq!(paint(Some("clear"), Some("FF0000"), Some("c0ffc0")), rgb("#C0FFC0"), "clear takes the fill, not the pattern colour");
        assert_eq!(paint(Some("clear"), Some("auto"), Some("auto")), ShadingPaint::Clear);
        assert_eq!(paint(Some("clear"), Some("auto"), None), ShadingPaint::Clear);
        assert_eq!(paint(Some("solid"), Some("00FFFF"), Some("auto")), rgb("#00FFFF"));
        assert_eq!(paint(Some("solid"), Some("auto"), Some("FF0000")), ShadingPaint::Clear);
        assert_eq!(paint(Some("pct50"), Some("000000"), Some("FFFFFF")), rgb("#7F7F7F"));
        assert_eq!(paint(Some("pct50"), Some("auto"), Some("FFFFFF")), rgb("#FFFFFF"), "no pattern colour: the fill");
        assert_eq!(paint(Some("pct25"), Some("000000"), Some("FFFFFF")), rgb("#BFBFBF"));
        assert_eq!(paint(Some("pct50"), Some("FF0000"), Some("0000FF")), rgb("#80007F"), "a half rounds away from zero");
        assert_eq!(paint(Some("horzStripe"), Some("000000"), Some("FFFFFF")), rgb("#696969"), "a stripe paints its measured mean");
        assert_eq!(paint(Some("horzStripe"), None, Some("FFFFFF")), rgb("#FFFFFF"), "no pattern colour: the fill");
        assert_eq!(paint(Some("pct25"), Some("000000"), None), ShadingPaint::Clear, "no fill");
        assert_eq!(paint(Some("dotGrid"), Some("000000"), Some("FFFFFF")), rgb("#FFFFFF"), "an unknown value takes the fill");
        assert_eq!(paint(None, None, Some("D9D9D9")), rgb("#D9D9D9"));
        assert_eq!(paint(Some("clear"), None, Some("D9D9D")), ShadingPaint::Clear, "not six hex digits");
        // A table-style layer's `nil` clears; its other values paint as a cell's.
        let style = |val: &str| {
            Shading { val: Some(val.to_string()), color: Some("000000".into()), fill: Some("FFFFFF".into()), ..Shading::default() }.style_paint(&Theme::default())
        };
        assert_eq!(style("nil"), ShadingPaint::Clear);
        assert_eq!(style("pct10"), rgb("#E5E5E5"));
    }

    /// Word 16, 9th round `thm/precedence` cells (word-layout-model-9.jsonl, §4.10): `w:themeFill` wins over `w:fill`, with its
    /// shade; a shade or tint without `w:themeFill` is ignored; a tint wins over a shade and a tint of FF is none; a `pct50`
    /// pattern mixes its themed pattern colour (1F3864) with the fill. No theme part: the Office theme.
    #[test]
    fn word_16_theme_fills_win_over_the_fill() {
        let cells = [
            (r#"w:val="clear" w:color="auto" w:fill="FF00FF" w:themeFill="accent1""#, "4472C4"),
            (r#"w:val="clear" w:color="auto" w:fill="FF00FF" w:themeFill="accent1" w:themeFillShade="80""#, "1F3864"),
            (r#"w:val="clear" w:color="auto" w:fill="FF00FF" w:themeFillShade="80""#, "FF00FF"),
            (r#"w:val="clear" w:color="auto" w:fill="4472C4" w:themeFillShade="80""#, "4472C4"),
            (r#"w:val="clear" w:color="auto" w:fill="4472C4" w:themeFillTint="66""#, "4472C4"),
            (r#"w:val="clear" w:color="auto" w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="66""#, "B4C6E7"),
            (r#"w:val="pct50" w:color="000000" w:themeColor="accent1" w:themeShade="80" w:fill="FFFFFF""#, "8F9BB1"),
            (r#"w:val="clear" w:color="auto" w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="FF""#, "1F3864"),
        ];
        let theme = Theme::default();
        for (attrs, word) in cells {
            let xml = format!(r#"<w:shd {} {attrs}/>"#, tshd::NS);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            assert_eq!(Shading::parse(doc.root_element()).paint(&theme), ShadingPaint::Color(format!("#{word}")), "{attrs}");
        }
        // `solid` with a theme pattern colour over `w:color="auto"`, and a theme fill name the theme does not know (the fill).
        let parse = |attrs: &str| {
            let xml = format!(r#"<w:shd {} {attrs}/>"#, tshd::NS);
            Shading::parse(roxmltree::Document::parse(&xml).unwrap().root_element()).paint(&theme)
        };
        assert_eq!(parse(r#"w:val="solid" w:color="auto" w:themeColor="accent2" w:fill="FFFFFF""#), ShadingPaint::Color("#ED7D31".into()));
        assert_eq!(parse(r#"w:val="clear" w:fill="D9D9D9" w:themeFill="accent9""#), ShadingPaint::Color("#D9D9D9".into()));
    }

    /// A table-style layer's `w:themeFill` paints through the document's theme part (the THM custom theme's accent2 123456 with
    /// tint 66: Word 78ADE2), and a theme colour of the cell's own `w:shd` wins over the layer.
    #[test]
    fn table_style_theme_fills_follow_the_theme_part() {
        let styles_xml = format!(
            r#"<w:styles {}><w:style w:type="table" w:styleId="Themed"><w:name w:val="Themed"/><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="FF00FF" w:themeFill="accent2" w:themeFillTint="66"/></w:tcPr></w:style></w:styles>"#,
            tshd::NS
        );
        let theme_xml = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T9"><a:themeElements><a:clrScheme name="T9"><a:accent1><a:srgbClr val="7F7F7F"/></a:accent1><a:accent2><a:srgbClr val="123456"/></a:accent2></a:clrScheme></a:themeElements></a:theme>"#;
        let styles = StyleTable::parse_with_theme(Some(styles_xml.as_bytes()), Some(theme_xml.as_bytes())).unwrap();
        let look = TableLook { style: Some("Themed".into()), ..TableLook::default() };
        let place = CellPlace { row: 0, row_end: 0, col: 0, col_end: 0, rows: 1, cols: 1, index: 0, count: 1 };
        assert_eq!(styles.cell_fill(None, &look, place).as_deref(), Some("#78ADE2"));
        let own = Shading { val: Some("clear".into()), theme_fill: Some("accent1".into()), theme_fill_shade: Some("80".into()), ..Shading::default() };
        assert_eq!(styles.cell_fill(Some(&own), &look, place).as_deref(), Some("#3F3F3F"), "accent1 7F7F7F shade 80 (Word 3F3F3F)");
        // Without the theme part the layer takes the Office theme's accent2 ED7D31 with tint 66: the formula F7CBAC, Word F7CAAC (U46).
        let office = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
        assert_eq!(office.cell_fill(None, &look, place).as_deref(), Some("#F7CBAC"));
    }

    #[test]
    fn the_shading_look_is_04a0_without_a_tbl_look_and_takes_missing_attributes_as_on() {
        fn look(tbl_pr: &str) -> TableLook {
            let doc = roxmltree::Document::parse(tbl_pr).unwrap();
            TableLook::word_shading(Some(doc.root_element()))
        }
        const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let x04a0 = TableLook { first_row: true, first_col: true, no_v_band: true, ..TableLook::default() };
        let absent = look(&format!(r#"<w:tblPr {NS}><w:tblStyle w:val="S"/></w:tblPr>"#));
        assert_eq!(absent, TableLook { style: Some("S".into()), ..x04a0.clone() });
        assert_eq!(TableLook::word_shading(None), x04a0);
        assert_eq!(look(&format!(r#"<w:tblPr {NS}><w:tblLook w:val="01E0"/></w:tblPr>"#)), TableLook { first_row: true, last_row: true, first_col: true, last_col: true, ..TableLook::default() });
        let all_on = TableLook { first_row: true, last_row: true, first_col: true, last_col: true, no_h_band: true, no_v_band: true, style: None };
        assert_eq!(look(&format!(r#"<w:tblPr {NS}><w:tblLook w:firstRow="1"/></w:tblPr>"#)), all_on);
        let conflict = look(&format!(r#"<w:tblPr {NS}><w:tblLook w:val="04A0" w:firstRow="0"/></w:tblPr>"#));
        assert_eq!(conflict, TableLook { first_row: false, ..all_on.clone() });
        // `TableLook::parse`, which the style's first-row height keeps (TSTY), reads the missing attributes from `w:val`.
        let text = TableLook::parse(Some(roxmltree::Document::parse(&format!(r#"<w:tblPr {NS}><w:tblLook w:val="04A0" w:firstRow="0"/></w:tblPr>"#)).unwrap().root_element()));
        assert_eq!(text, TableLook { first_col: true, no_v_band: true, ..TableLook::default() });
    }

    /// The cells of a TS8 table (`ts8::table`) under the styles part `styles_xml`, as the parser gives them: for each model cell
    /// (a `w:tc` that does not continue a vertical merge), its `TableCell.fill` (`RRGGBB`, `-` for none) and the table-style text of
    /// its paragraph: the run colour, `b` bold, `i` italic, `/r` right or `/c` centred. Cells joined by spaces, rows by ` / `.
    fn ts8_grid(styles_xml: &str, table_xml: &str) -> (String, String) {
        let styles = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
        let doc = roxmltree::Document::parse(table_xml).unwrap();
        let tbl = doc.root_element();
        fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
            tree::elements(node).into_iter().find(|n| is_w(*n, name))
        }
        let look = TableLook::word_shading(child(tbl, "tblPr"));
        let cols = child(tbl, "tblGrid").map_or(0, |grid| tree::elements(grid).len());
        // Per row, per `w:tc`: (node, first grid column, span, continues a vertical merge).
        let rows: Vec<Vec<(Node<'_, '_>, usize, usize, bool)>> = tree::elements(tbl)
            .into_iter()
            .filter(|n| is_w(*n, "tr"))
            .map(|tr| {
                let mut col = 0;
                tree::elements(tr)
                    .into_iter()
                    .filter(|n| is_w(*n, "tc"))
                    .map(|tc| {
                        let pr = child(tc, "tcPr");
                        let span = pr.and_then(|pr| child(pr, "gridSpan")).and_then(|n| w_attr(n, "val")).map_or(1, |v| v.parse().unwrap());
                        let cont = pr.and_then(|pr| child(pr, "vMerge")).is_some_and(|n| w_attr(n, "val") != Some("restart"));
                        col += span;
                        (tc, col - span, span, cont)
                    })
                    .collect()
            })
            .collect();
        let spans: Vec<Vec<(usize, usize)>> = rows
            .iter()
            .enumerate()
            .map(|(r, cells)| {
                cells
                    .iter()
                    .filter(|cell| !cell.3)
                    .map(|&(_, start, span, _)| {
                        let below = rows[r + 1..].iter().take_while(|row| row.iter().any(|c| c.1 == start && c.3)).count();
                        (span, 1 + below)
                    })
                    .collect()
            })
            .collect();
        let places = table_places(&spans, cols);
        let (mut fills, mut texts) = (Vec::new(), Vec::new());
        for (r, cells) in rows.iter().enumerate() {
            let (mut fill_row, mut text_row) = (Vec::new(), Vec::new());
            for (place, (tc, ..)) in places[r].iter().zip(cells.iter().filter(|cell| !cell.3)) {
                let own = child(*tc, "tcPr").and_then(|pr| child(pr, "shd")).map(Shading::parse);
                fill_row.push(styles.cell_fill(own.as_ref(), &look, *place).map_or("-".to_string(), |hex| hex.trim_start_matches('#').to_string()));
                let cell = styles.table_style_at(&look, *place);
                let run = styles.run_style_in(None, None, &RunProps::default(), Some(&cell));
                let align = match styles.para_format_in(None, &ParaProps::default(), Some(&cell)).align.as_str() {
                    "right" => "/r",
                    "center" => "/c",
                    _ => "",
                };
                let (bold, italic) = (if run.bold { "b" } else { "" }, if run.italic { "i" } else { "" });
                text_row.push(format!("{}{bold}{italic}{align}", run.color.trim_start_matches('#')));
            }
            fills.push(fill_row.join(" "));
            texts.push(text_row.join(" "));
        }
        (fills.join(" / "), texts.join(" / "))
    }

    /// The styles part of the TS8 cases that use the script's `TS8_STYLES`: a default paragraph style, a plain "Normal Table" and
    /// the TS8 styles.
    fn ts8_styles() -> String {
        format!(
            r#"<w:styles {}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{}{}</w:styles>"#,
            tshd::NS,
            tshd::styles_extra(tshd::Styles::Tshd, true).split("<w:style w:type=\"table\" w:styleId=\"AllCond\">").next().unwrap(),
            ts8::styles()
        )
    }

    type Ts8Case<'a> = (&'a str, &'a str, &'a str, (usize, usize), &'a str, &'a str, &'a str);

    /// Compares the TS8 cases `cases` (id, table style, look, grid, `ts8::layout` name, Word's fills, Word's text) with the product.
    fn check_ts8(cases: &[Ts8Case<'_>]) {
        let styles_xml = ts8_styles();
        let mut failures = Vec::new();
        for &(id, style, look, grid, layout, word_fills, word_text) in cases {
            let (fills, text) = ts8_grid(&styles_xml, &ts8::table(Some(style), look, grid, &ts8::layout(layout), &[], true, true));
            if fills != word_fills || text != word_text {
                failures.push(format!("ts8/{id}\n  Word    {word_fills}\n  product {fills}\n  Word    {word_text}\n  product {text}"));
            }
        }
        assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
    }

    /// Word 16, 8th measurement TS8 (word-layout-model.md §4.14, word-layout-model-8.jsonl): the fill and the text of every model
    /// cell of the cases on the switches, the band numbers, the one-row and one-column tables and the merged cells. A fill is the
    /// last PDF fill rectangle over the cell's first grid column; the text is the PDF colour and flags of the word `R{row}C{column}`
    /// and its place in the cell (5.4 pt from the left, its end 5.4 pt from the right, or between).
    #[test]
    fn word_16_table_style_switches_and_cell_positions_give_the_measured_cells() {
        check_ts8(&[
            ("allc/all", "AllC", "all", (6, 4), "", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("allc/v04A0", "AllC", "v04A0", (6, 4), "", "000080 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9", "990000b/r 660000b 660000b 660000b / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111"),
            ("allc/absent", "AllC", "absent", (6, 4), "", "000080 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9 / 0000FF D9D9D9 D9D9D9 D9D9D9", "990000b/r 660000b 660000b 660000b / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111 / 000066/r 111111 111111 111111"),
            ("allc/attr_fr1", "AllC", "attr_fr1", (6, 4), "", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("allc/attr_fr0", "AllC", "attr_fr0", (6, 4), "", "0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("allc/conflict", "AllC", "conflict", (6, 4), "", "0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("allc/lastonly", "AllC", "lastonly", (6, 4), "", "D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 D9D9D9 FF00FF / 00FF00 00FF00 00FF00 808000", "111111 111111 111111 660066/c / 111111 111111 111111 660066/c / 111111 111111 111111 660066/c / 111111 111111 111111 660066/c / 111111 111111 111111 660066/c / 006600i 006600i 006600i 999900i/c"),
            ("allc/v0000", "AllC", "v0000", (6, 4), "", "D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9", "111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111"),
            ("nocorner/all", "NoCornerC", "all", (6, 4), "", "FF0000 FF0000 FF0000 FF0000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 00FF00 00FF00 00FF00 00FF00", "660000b/r 660000b 660000b 660000b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 006600i/r 006600i 006600i 006600i/c"),
            ("bands1/v0000", "Bands1C", "v0000", (6, 4), "", "C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0", "000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300"),
            ("nobandsize/v0000", "NoBandSizeC", "v0000", (6, 4), "", "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -", "000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000"),
            ("whole/all", "WholeC", "all", (6, 4), "", "D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9", "111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111"),
            ("band2/frfc_bands", "Band2C", "frfc_bands", (6, 4), "", "FF0000 FF0000 FF0000 FF0000 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0 / 0000FF C0C0FF C0C0FF FFFFC0", "660000b/r 660000b 660000b 660000b / 000066/r 000033 000033 333300 / 000066/r 000033 000033 333300 / 000066/r 000033 000033 333300 / 000066/r 000033 000033 333300 / 000066/r 000033 000033 333300"),
            ("derived/all", "DerivedC", "all", (6, 4), "", "000080 00FFFF 00FFFF 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 00AAAAb 00AAAAb 009900b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("bands1/lastonly", "Bands1C", "lastonly", (6, 4), "", "C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0", "000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300"),
            ("bandslast/lastonly", "BandsLastC", "lastonly", (6, 4), "", "C0C0FF FFFFC0 C0C0FF FFC0C0 / C0C0FF FFFFC0 C0C0FF C0FFC0 / C0C0FF FFFFC0 C0C0FF FFC0C0 / C0C0FF FFFFC0 C0C0FF C0FFC0 / C0C0FF FFFFC0 C0C0FF FFC0C0 / C0C0FF FFFFC0 C0C0FF -", "000033 333300 000033 660066/c / 000033 333300 000033 660066/c / 000033 333300 000033 660066/c / 000033 333300 000033 660066/c / 000033 333300 000033 660066/c / 006600i 006600i 006600i 006600i/c"),
            ("bands1/all", "Bands1C", "all", (6, 4), "", "C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0 / C0C0FF FFFFC0 C0C0FF FFFFC0", "000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300 / 000033 333300 000033 333300"),
            ("one_row/all", "AllC", "all", (1, 4), "", "000080 FF0000 FF0000 008000", "990000b/r 660000b 660000b 009900b/c"),
            ("one_col/all", "AllC", "all", (6, 1), "", "000080 / 0000FF / 0000FF / 0000FF / 0000FF / 800000", "990000b/r / 000066/r / 000066/r / 000066/r / 000066/r / 000099i/r"),
            ("one_row/lastonly", "AllC", "lastonly", (1, 4), "", "00FF00 00FF00 00FF00 808000", "006600i 006600i 006600i 999900i/c"),
            ("one_col/lastonly", "AllC", "lastonly", (6, 1), "", "FF00FF / FF00FF / FF00FF / FF00FF / FF00FF / 808000", "660066/c / 660066/c / 660066/c / 660066/c / 660066/c / 999900i/c"),
            ("one_cell/all", "AllC", "all", (1, 1), "", "000080", "990000b/r"),
            ("merge/span/all", "AllC", "all", (6, 4), "span", "000080 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 FF00FF / 0000FF D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000", "990000b/r 660000b 009900b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 660066/c / 000066/r 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r"),
            ("merge/span/bands", "AllC1", "all", (6, 4), "span", "000080 FF0000 008000 / 0000FF C0C0FF FFFFC0 FF00FF / 0000FF C0C0FF FF00FF / 0000FF C0C0FF FF00FF / 0000FF C0C0FF FFFFC0 FF00FF / 800000", "990000b/r 660000b 009900b/c / 000066/r 000033 333300 660066/c / 000066/r 000033 660066/c / 000066/r 000033 660066/c / 000066/r 000033 333300 660066/c / 000099i/r"),
            ("merge/vmerge/all", "AllC", "all", (6, 4), "vm", "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 / D9D9D9 D9D9D9 / D9D9D9 D9D9D9 FF00FF / D9D9D9 D9D9D9 FF00FF / 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 111111 111111 / 111111 111111 / 111111 111111 660066/c / 111111 111111 660066/c / 006600i 006600i 999900i/c"),
            ("merge/vmerge/bands", "AllC1", "all", (6, 4), "vm2", "000080 FF0000 FF0000 008000 / 0000FF C0C0FF FFFFC0 FF00FF / 0000FF FFFFC0 FF00FF / 0000FF FFFFC0 FF00FF / 0000FF C0C0FF FFFFC0 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 000033 333300 660066/c / 000066/r 333300 660066/c / 000066/r 333300 660066/c / 000066/r 000033 333300 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("merge/span/bands_grid", "AllC1", "all", (6, 4), "span2", "000080 FF0000 FF0000 008000 / 0000FF C0C0FF FF00FF / 0000FF C0C0FF FFFFC0 FF00FF / 0000FF C0C0FF FF00FF / 0000FF C0C0FF FFFFC0 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 000033 660066/c / 000066/r 000033 333300 660066/c / 000066/r 000033 660066/c / 000066/r 000033 333300 660066/c / 000099i/r 006600i 006600i 999900i/c"),
            ("merge/vmerge/hbands", "HBands1C", "hb_only", (6, 4), "vm2", "FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 / FFC0C0 FFC0C0 FFC0C0 FFC0C0 / C0FFC0 C0FFC0 C0FFC0 C0FFC0", "330000 330000 330000 330000 / 003300 003300 003300 003300 / 330000 330000 330000 / 003300 003300 003300 / 330000 330000 330000 330000 / 003300 003300 003300 003300"),
        ]);
    }

    /// Word 16, 8th measurement TS8 (word-layout-model.md §4.14): a table-style `nil` shading clears the cell, the layers below and
    /// the base style's included (U39); a style named "Normal Table" gives nothing, by its name and whatever its id, as the default
    /// table style, named by the table or as a base (U37); and the colour of each pattern of a cell's own shading (U34; the
    /// stripes and crosses are the measured mean of Word's tile, owner decision). Fills and text as in the test above.
    #[test]
    fn word_16_table_style_nil_normal_table_and_patterns_give_the_measured_cells() {
        check_ts8(&[
            ("nil/band", "NilBandC", "hb_only", (6, 4), "", "- - - - / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / - - - - / C0FFC0 C0FFC0 C0FFC0 C0FFC0 / - - - - / C0FFC0 C0FFC0 C0FFC0 C0FFC0", "111111 111111 111111 111111 / 003300 003300 003300 003300 / 111111 111111 111111 111111 / 003300 003300 003300 003300 / 111111 111111 111111 111111 / 003300 003300 003300 003300"),
            ("nil/firstrow", "NilFirstC", "fr_bands", (6, 4), "", "- - - - / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9", "111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111 / 111111 111111 111111 111111"),
            ("nil/derived", "DerivedNilC", "all", (6, 4), "", "000080 - - 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000", "990000b/r 660000b 660000b 009900b/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000066/r 111111 111111 660066/c / 000099i/r 006600i 006600i 999900i/c"),
        ]);

        const NONE: &str = "- - - - / - - - - / - - - - / - - - - / - - - - / - - - -";
        const AUTO: &str = "000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000";
        let mut failures = Vec::new();
        let mut compare = |id: &str, (fills, text): (String, String), word_fills: &str, word_text: Option<&str>| {
            if fills != word_fills || word_text.is_some_and(|word| text != word) {
                failures.push(format!("ts8/{id}\n  Word    {word_fills}\n  product {fills}\n  Word    {}\n  product {text}", word_text.unwrap_or("-")));
            }
        };
        let nt = [
            ("nt/a1", "a1", None, true, NONE, AUTO),
            ("nt/renamed", "renamed", None, true, "FF0000 FF0000 FF0000 FF0000 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9 / D9D9D9 D9D9D9 D9D9D9 D9D9D9", "660000b 660000b 660000b 660000b / 006600 006600 006600 006600 / 006600 006600 006600 006600 / 006600 006600 006600 006600 / 006600 006600 006600 006600 / 006600 006600 006600 006600"),
            ("nt/othername", "othername", Some("Shady"), true, NONE, AUTO),
            ("nt/borders", "borders", None, false, NONE, AUTO),
            ("nt/borders_explicit", "borders", Some("TableNormal"), false, NONE, AUTO),
            ("nt/child", "child", Some("Child"), true, "00FFFF 00FFFF 00FFFF 00FFFF / - - - - / - - - - / - - - - / - - - - / - - - -", "00AAAAb 00AAAAb 00AAAAb 00AAAAb / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000 / 000000 000000 000000 000000"),
        ];
        for (id, case, style, borders, word_fills, word_text) in nt {
            let styles_xml = ts8::nt_styles(case);
            compare(id, ts8_grid(&styles_xml, &ts8::table(style, "v04A0", (6, 4), &[], &[], true, borders)), word_fills, Some(word_text));
        }
        // `nt/borders`, `nt/borders_explicit`: the table gives no `w:tblBorders`; Word draws no line, not the blue sz 8 of "Normal Table".
        let borders = StyleTable::parse(Some(ts8::nt_styles("borders").as_bytes())).unwrap();
        for style in [None, Some("TableNormal")] {
            assert_eq!(borders.table_border_line(style, &TableBorderEdges::new()), None, "nt/borders, table style {style:?}");
        }

        let patterns = [
            ("patterns/black_white", false, "000000", "FFFFFF", "F2F2F2 E5E5E5 DFDFDF D9D9D9 / CCCCCC BFBFBF B2B2B2 A6A6A6 / 9F9F9F 999999 8C8C8C 737373 / 666666 606060 595959 4C4C4C / 404040 333333 262626 202020 / 191919 0D0D0D 696969 3F3F3F"),
            ("patterns/red_blue", false, "FF0000", "0000FF", "0D00F2 1A00E5 2000DF 2600D9 / 3300CC 4000BF 4D00B2 5900A6 / 60009F 660099 73008C 8C0073 / 990066 9F0060 A60059 B3004C / BF0040 CC0033 D90026 DF0020 / E60019 F2000D 960069 C0003F"),
            ("patterns/more", true, "000000", "FFFFFF", "696969 7B7B7B 7B7B7B 767676 / D3D3D3 D3D3D3 BBBBBB B8B8B8 / AFAFAF 8F8F8F 000000 FFFFFF / 7F7F7F BFBFBF 404040 -"),
        ];
        let styles_xml = ts8_styles();
        for (id, more, color, fill, word_fills) in patterns {
            let grid = (if more { 4 } else { 6 }, 4);
            compare(id, ts8_grid(&styles_xml, &ts8::table(None, "v04A0", grid, &[], &ts8::patterns(more, color, fill), false, true)), word_fills, None);
        }
        assert!(failures.is_empty(), "{} cases differ:\n{}", failures.len(), failures.join("\n"));
    }
}

/// The table styles and tables of the 7th measurement's TSHD family (`fam_tshd7` of tests/word-oracle/layout_model_cases.py,
/// word-layout-model.md §4.9), for the style tests and the layout tests.
#[cfg(test)]
pub(crate) mod tshd {
    pub const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    /// The colour of each layer (the script's `TSHD_COLORS`): `base` is the style's own `w:tcPr/w:shd`.
    pub const COLORS: [(&str, &str); 14] = [
        ("base", "D9D9D9"),
        ("wholeTable", "EEEEEE"),
        ("band1Horz", "FFC0C0"),
        ("band2Horz", "C0FFC0"),
        ("band1Vert", "C0C0FF"),
        ("band2Vert", "FFFFC0"),
        ("firstRow", "FF0000"),
        ("lastRow", "00FF00"),
        ("firstCol", "0000FF"),
        ("lastCol", "FF00FF"),
        ("nwCell", "000080"),
        ("neCell", "008000"),
        ("swCell", "800000"),
        ("seCell", "808000"),
    ];

    /// Which styles part a case uses: the script's `TSHD_STYLES` after a plain "Normal Table", a "Normal Table" with shading
    /// (`default_styles`), or a non-default "Normal Table" and the default style `DefShade` (`other_default`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Styles {
        Tshd,
        NormalShaded,
        OtherDefault,
    }

    /// The script's `shd7`.
    pub fn shd(fill: Option<&str>, val: &str, color: &str) -> String {
        let fill = fill.map(|f| format!(r#" w:fill="{f}""#)).unwrap_or_default();
        format!(r#"<w:shd w:val="{val}" w:color="{color}"{fill}/>"#)
    }

    fn colour(layer: &str) -> &'static str {
        COLORS.iter().find(|(name, _)| *name == layer).map(|(_, hex)| *hex).expect("a TSHD layer")
    }

    /// The `clear` shading of a layer in its `COLORS` colour.
    pub fn clear(layer: &str) -> String {
        shd(Some(colour(layer)), "clear", "auto")
    }

    /// The script's `tstyle7`: a table style with its own shading `base` and the conditional shadings `conds`.
    fn tstyle(id: &str, base: Option<String>, conds: &[(&str, String)], row_band: Option<u32>, col_band: Option<u32>, based_on: &str) -> String {
        let bands = row_band.map(|v| format!(r#"<w:tblStyleRowBandSize w:val="{v}"/>"#)).unwrap_or_default()
            + &col_band.map(|v| format!(r#"<w:tblStyleColBandSize w:val="{v}"/>"#)).unwrap_or_default();
        let base = base.map(|b| format!("<w:tcPr>{b}</w:tcPr>")).unwrap_or_default();
        let conds: String = conds.iter().map(|(name, shd)| format!(r#"<w:tblStylePr w:type="{name}"><w:tcPr>{shd}</w:tcPr></w:tblStylePr>"#)).collect();
        format!(r#"<w:style w:type="table" w:styleId="{id}"><w:name w:val="{id}"/><w:basedOn w:val="{based_on}"/><w:tblPr>{bands}</w:tblPr>{base}{conds}</w:style>"#)
    }

    /// Every conditional shading in its `TSHD_COLORS` colour but those `skip` names.
    fn conds(skip: &[&str]) -> Vec<(&'static str, String)> {
        COLORS.iter().filter(|(name, _)| *name != "base" && !skip.contains(name)).map(|(name, _)| (*name, clear(name))).collect()
    }

    fn only(names: &[&'static str]) -> Vec<(&'static str, String)> {
        names.iter().map(|name| (*name, clear(name))).collect()
    }

    /// The script's `TSHD_STYLES`.
    pub fn styles() -> String {
        let base = || Some(clear("base"));
        let corners = ["nwCell", "neCell", "swCell", "seCell", "wholeTable"];
        let pattern = [
            ("firstRow", shd(Some("auto"), "solid", "00FFFF")),
            ("band1Horz", shd(Some("FFFFFF"), "pct50", "000000")),
            ("band2Horz", shd(Some("C0FFC0"), "clear", "FF0000")),
        ];
        let cond_auto = [("firstRow", shd(Some("auto"), "clear", "auto")), ("band1Horz", r#"<w:shd w:val="nil"/>"#.to_string()), ("band2Horz", clear("band2Horz"))];
        [
            tstyle("AllCond", base(), &conds(&[]), None, None, "TableNormal"),
            tstyle("NoCorner", base(), &conds(&corners), None, None, "TableNormal"),
            tstyle("Band2", None, &only(&["band1Horz", "band2Horz", "band1Vert", "band2Vert", "firstRow", "firstCol"]), Some(2), Some(2), "TableNormal"),
            tstyle("WholeVsBase", base(), &only(&["wholeTable"]), None, None, "TableNormal"),
            tstyle("Derived", None, &[("firstRow", shd(Some("00FFFF"), "clear", "auto"))], None, None, "AllCond"),
            tstyle("CondAuto", base(), &cond_auto, None, None, "TableNormal"),
            tstyle("Pattern", None, &pattern, Some(1), Some(1), "TableNormal"),
            tstyle("NoBaseH", None, &conds(&["wholeTable", "band1Vert", "band2Vert"]), None, None, "TableNormal"),
            tstyle("NoBaseH1", None, &conds(&["wholeTable", "band1Vert", "band2Vert"]), Some(1), Some(1), "TableNormal"),
            tstyle("NoBaseHV", None, &conds(&["wholeTable"]), Some(1), Some(1), "TableNormal"),
            tstyle("WholeBand1", None, &only(&["wholeTable", "band1Horz"]), Some(1), Some(1), "TableNormal"),
            tstyle("BaseBand1", base(), &only(&["band1Horz", "band1Vert"]), Some(1), Some(1), "TableNormal"),
            tstyle("NoBaseH2", None, &only(&["band1Horz", "band2Horz", "firstRow"]), Some(2), None, "TableNormal"),
        ]
        .concat()
    }

    /// The table styles of a styles part: "Normal Table" (`TableNormal`, as the script writes it) when `with_normal`, then the
    /// styles of `which`.
    pub fn styles_extra(which: Styles, with_normal: bool) -> String {
        let normal = |default: bool, inner: &str| {
            let default = if default { r#" w:default="1""# } else { "" };
            format!(
                r#"<w:style w:type="table"{default} w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>{inner}</w:style>"#
            )
        };
        let first_row = format!(r#"<w:tblStylePr w:type="firstRow"><w:tcPr>{}</w:tcPr></w:tblStylePr>"#, clear("firstRow"));
        match which {
            Styles::Tshd => (if with_normal { normal(true, "") } else { String::new() }) + &styles(),
            Styles::NormalShaded => normal(true, &format!("<w:tcPr>{}</w:tcPr>{first_row}", clear("base"))),
            Styles::OtherDefault => {
                let def_shade = tstyle("DefShade", Some(clear("base")), &only(&["firstRow"]), None, None, "TableNormal")
                    .replacen(r#"<w:style w:type="table" w:styleId="DefShade">"#, r#"<w:style w:type="table" w:default="1" w:styleId="DefShade">"#, 1);
                normal(false, "") + &def_shade
            }
        }
    }

    /// The script's `TSHD_LOOKS`.
    pub fn look(name: &str) -> &'static str {
        match name {
            "all" => r#"<w:tblLook w:firstRow="1" w:lastRow="1" w:firstColumn="1" w:lastColumn="1" w:noHBand="0" w:noVBand="0"/>"#,
            "v04A0" => r#"<w:tblLook w:val="04A0"/>"#,
            "a04A0" => r#"<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>"#,
            "absent" => "",
            "v0000" => r#"<w:tblLook w:val="0000"/>"#,
            "off" => r#"<w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>"#,
            "lastonly" => r#"<w:tblLook w:firstRow="0" w:lastRow="1" w:firstColumn="0" w:lastColumn="1" w:noHBand="0" w:noVBand="0"/>"#,
            "conflict" => r#"<w:tblLook w:val="04A0" w:firstRow="0"/>"#,
            "v01E0" => r#"<w:tblLook w:val="01E0"/>"#,
            "frfc_bands" => r#"<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="0"/>"#,
            "fr_bands" => r#"<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="0"/>"#,
            "hb_only" => r#"<w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>"#,
            "fr_hb" => r#"<w:tblLook w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>"#,
            "attr_fr1" => r#"<w:tblLook w:firstRow="1"/>"#,
            "attr_fr0" => r#"<w:tblLook w:firstRow="0"/>"#,
            other => panic!("no TSHD look {other}"),
        }
    }

    /// The direct cell shadings of `tshd/direct/all`, by (row, column) from 1.
    pub fn direct_all() -> Vec<((usize, usize), String)> {
        vec![
            ((1, 1), shd(Some("404040"), "clear", "auto")),
            ((2, 2), shd(Some("auto"), "clear", "auto")),
            ((3, 2), r#"<w:shd w:val="nil"/>"#.to_string()),
            ((4, 2), shd(Some("FFFFFF"), "clear", "auto")),
            ((2, 3), shd(None, "clear", "auto")),
            ((3, 3), shd(Some("auto"), "solid", "00FFFF")),
        ]
    }

    /// The script's `tshd_table`: 6 x 4 empty cells of 2250 twips in exact 30 pt rows, no borders, the table style `style`, the
    /// look `look`, the direct cell shadings `direct` and the table's own shading `tbl_shd`. The `w:tbl` element declares the
    /// namespace, so it parses alone.
    pub fn table(style: Option<&str>, look_name: &str, direct: &[((usize, usize), String)], tbl_shd: Option<&str>) -> String {
        let style = style.map(|s| format!(r#"<w:tblStyle w:val="{s}"/>"#)).unwrap_or_default();
        let nil: String = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="nil"/>"#)).concat();
        let tbl_shd = tbl_shd.map(|fill| shd(Some(fill), "clear", "auto")).unwrap_or_default();
        let look = look(look_name);
        let pr = format!(
            r#"<w:tblPr>{style}<w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/><w:tblBorders>{nil}</w:tblBorders>{tbl_shd}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>{look}</w:tblPr>"#
        );
        let grid = r#"<w:gridCol w:w="2250"/>"#.repeat(4);
        let rows: String = (1..=6)
            .map(|r| {
                let cells: String = (1..=4)
                    .map(|c| {
                        let own = direct.iter().find(|(at, _)| *at == (r, c)).map(|(_, xml)| xml.as_str()).unwrap_or("");
                        format!(r#"<w:tc><w:tcPr><w:tcW w:w="2250" w:type="dxa"/>{own}</w:tcPr><w:p/></w:tc>"#)
                    })
                    .collect();
                format!(r#"<w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>{cells}</w:tr>"#)
            })
            .collect();
        format!(r#"<w:tbl {NS}>{pr}<w:tblGrid>{grid}</w:tblGrid>{rows}</w:tbl>"#)
    }
}

/// The table styles and tables of the 8th measurement's TS8 family (`fam_ts8` of tests/word-oracle/layout_model_cases.py,
/// word-layout-model.md §4.14), for the style tests and the layout tests.
#[cfg(test)]
pub(crate) mod ts8 {
    use super::tshd;

    /// The text colour of each layer (the script's `TS8_TEXT`): `base` is the style's own `w:rPr`.
    pub const TEXT: [(&str, &str); 14] = [
        ("base", "111111"),
        ("wholeTable", "222222"),
        ("band1Horz", "330000"),
        ("band2Horz", "003300"),
        ("band1Vert", "000033"),
        ("band2Vert", "333300"),
        ("firstRow", "660000"),
        ("lastRow", "006600"),
        ("firstCol", "000066"),
        ("lastCol", "660066"),
        ("nwCell", "990000"),
        ("neCell", "009900"),
        ("swCell", "000099"),
        ("seCell", "999900"),
    ];
    const BANDS: [&str; 4] = ["band1Horz", "band2Horz", "band1Vert", "band2Vert"];
    const EDGES: [&str; 4] = ["firstRow", "lastRow", "firstCol", "lastCol"];
    const CORNERS: [&str; 4] = ["nwCell", "neCell", "swCell", "seCell"];
    pub const NIL: &str = r#"<w:shd w:val="nil"/>"#;

    /// One layer of a table style: its `w:shd` and the content of its `w:rPr` and `w:pPr`.
    #[derive(Clone, Debug, Default)]
    pub struct Layer {
        pub shd: String,
        pub rpr: String,
        pub ppr: String,
    }

    /// The script's `layer8`: the layer's TSHD shading (`shd`), its `TEXT` colour with bold (firstRow) or italic (lastRow), and
    /// right (firstCol) or centred (lastCol) paragraphs (`text`).
    pub fn layer(name: &str, shd: bool, text: bool) -> Layer {
        let colour = TEXT.iter().find(|(layer, _)| *layer == name).map(|(_, hex)| *hex).expect("a TS8 layer");
        let style = match name {
            "firstRow" => "<w:b/>",
            "lastRow" => "<w:i/>",
            _ => "",
        };
        let jc = match name {
            "firstCol" => r#"<w:jc w:val="right"/>"#,
            "lastCol" => r#"<w:jc w:val="center"/>"#,
            _ => "",
        };
        Layer {
            shd: if shd { tshd::clear(name) } else { String::new() },
            rpr: if text { format!(r#"{style}<w:color w:val="{colour}"/>"#) } else { String::new() },
            ppr: if text { jc.to_string() } else { String::new() },
        }
    }

    fn layers(names: &[&str]) -> Vec<(String, Layer)> {
        names.iter().map(|name| (name.to_string(), layer(name, true, true))).collect()
    }

    fn all() -> Vec<(String, Layer)> {
        layers(&TEXT.map(|(name, _)| name))
    }

    /// The script's `tstyle8`: a table style with the layers `layers` ("base" and `w:tblStylePr` types).
    pub fn tstyle(id: &str, layers: &[(String, Layer)], row_band: Option<u32>, col_band: Option<u32>, based_on: Option<&str>, name: Option<&str>) -> String {
        let bands = row_band.map(|v| format!(r#"<w:tblStyleRowBandSize w:val="{v}"/>"#)).unwrap_or_default()
            + &col_band.map(|v| format!(r#"<w:tblStyleColBandSize w:val="{v}"/>"#)).unwrap_or_default();
        let based_on = based_on.map(|b| format!(r#"<w:basedOn w:val="{b}"/>"#)).unwrap_or_default();
        let wrap = |tag: &str, inner: &str| if inner.is_empty() { String::new() } else { format!("<w:{tag}>{inner}</w:{tag}>") };
        let base = layers.iter().find(|(kind, _)| kind == "base").map(|(_, layer)| layer.clone()).unwrap_or_default();
        let mut out = format!(r#"<w:style w:type="table" w:styleId="{id}"><w:name w:val="{}"/>{based_on}"#, name.unwrap_or(id));
        out += &(wrap("pPr", &base.ppr) + &wrap("rPr", &base.rpr) + &format!("<w:tblPr>{bands}</w:tblPr>") + &wrap("tcPr", &base.shd));
        for (kind, layer) in layers.iter().filter(|(kind, _)| kind != "base") {
            out += &format!(r#"<w:tblStylePr w:type="{kind}">{}{}{}</w:tblStylePr>"#, wrap("pPr", &layer.ppr), wrap("rPr", &layer.rpr), wrap("tcPr", &layer.shd));
        }
        out + "</w:style>"
    }

    /// The script's `TS8_STYLES`.
    pub fn styles() -> String {
        let keep = |skip: &dyn Fn(&str) -> bool| all().into_iter().filter(|(name, _)| !skip(name)).collect::<Vec<_>>();
        let normal = Some("TableNormal");
        let mut bands_last = layers(&BANDS);
        bands_last.extend(EDGES.iter().map(|name| (name.to_string(), layer(name, false, true))));
        let nil = |name: &str| (name.to_string(), Layer { shd: NIL.to_string(), ..Layer::default() });
        let derived_first = Layer { shd: tshd::shd(Some("00FFFF"), "clear", "auto"), rpr: r#"<w:b/><w:color w:val="00AAAA"/>"#.into(), ppr: String::new() };
        let mut band2 = layers(&BANDS);
        band2.extend(layers(&["firstRow", "firstCol"]));
        [
            tstyle("AllC", &all(), None, None, normal, None),
            tstyle("AllC1", &all(), Some(1), Some(1), normal, None),
            tstyle("NoCornerC", &keep(&|name| CORNERS.contains(&name) || name == "wholeTable"), None, None, normal, None),
            tstyle("Bands1C", &layers(&BANDS), Some(1), Some(1), normal, None),
            tstyle("HBands1C", &layers(&["band1Horz", "band2Horz"]), Some(1), Some(1), normal, None),
            tstyle("NoBandSizeC", &layers(&BANDS), None, None, normal, None),
            tstyle("WholeC", &layers(&["base", "wholeTable"]), None, None, normal, None),
            tstyle("Band2C", &band2, Some(2), Some(2), normal, None),
            tstyle("DerivedC", &[("firstRow".to_string(), derived_first)], None, None, Some("AllC"), None),
            tstyle("BandsLastC", &bands_last, Some(1), Some(1), normal, None),
            tstyle("NilBandC", &[layers(&["base"]), vec![nil("band1Horz")], layers(&["band2Horz"])].concat(), Some(1), Some(1), normal, None),
            tstyle("NilFirstC", &[layers(&["base"]), vec![nil("firstRow")]].concat(), None, None, normal, None),
            tstyle("DerivedNilC", &[nil("firstRow")], None, None, Some("AllC"), None),
        ]
        .concat()
    }

    /// The run properties (`rpr`) and the content after `w:tblPr` (`inner`) of the script's `nt_inner`: text 006600 and shading
    /// D9D9D9, and a first row FF0000 with bold 660000 text.
    pub fn nt_inner() -> (String, String) {
        let inner = format!(
            r#"<w:tcPr>{}</w:tcPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="660000"/></w:rPr><w:tcPr>{}</w:tcPr></w:tblStylePr>"#,
            tshd::clear("base"),
            tshd::clear("firstRow")
        );
        (r#"<w:color w:val="006600"/>"#.to_string(), inner)
    }

    /// The script's blue table borders: every edge single, sz 8, 0000FF.
    pub fn blue_borders() -> String {
        let edges: String = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="single" w:sz="8" w:space="0" w:color="0000FF"/>"#)).concat();
        format!("<w:tblBorders>{edges}</w:tblBorders>")
    }

    /// The script's `normal_styles8`: a styles part with a default paragraph style, a default table style of the id `id` and the
    /// name `name` with the run properties `rpr`, the table borders `borders` and `inner` after its `w:tblPr`, then `extra`.
    pub fn normal_styles(id: &str, name: &str, rpr: &str, borders: &str, inner: &str, extra: &str) -> String {
        let rpr = if rpr.is_empty() { String::new() } else { format!("<w:rPr>{rpr}</w:rPr>") };
        format!(
            r#"<w:styles {}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="{id}"><w:name w:val="{name}"/>{rpr}<w:tblPr><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>{inner}</w:style>{extra}</w:styles>"#,
            tshd::NS
        )
    }

    /// The styles parts of the script's `nt/*` cases by name.
    pub fn nt_styles(case: &str) -> String {
        let (rpr, inner) = nt_inner();
        let first = |colour: &str, text: &str| Layer { shd: tshd::shd(Some(colour), "clear", "auto"), rpr: format!(r#"<w:b/><w:color w:val="{text}"/>"#), ppr: String::new() };
        match case {
            "a1" => normal_styles("a1", "Normal Table", &rpr, "", &inner, ""),
            "renamed" => normal_styles("TableNormal", "Plain Base", &rpr, "", &inner, ""),
            "othername" => {
                let base = Layer { shd: tshd::clear("base"), rpr: r#"<w:color w:val="006600"/>"#.into(), ppr: String::new() };
                let layers = [("base".to_string(), base), ("firstRow".to_string(), first("FF0000", "660000"))];
                normal_styles("TableNormal", "Plain Base", "", "", "", &tstyle("Shady", &layers, None, None, Some("TableNormal"), Some("Normal Table")))
            }
            "borders" => normal_styles("TableNormal", "Normal Table", &rpr, &blue_borders(), &inner, ""),
            "child" => {
                let child = tstyle("Child", &[("firstRow".to_string(), first("00FFFF", "00AAAA"))], None, None, Some("TableNormal"), None);
                normal_styles("TableNormal", "Normal Table", &rpr, "", &inner, &child)
            }
            other => panic!("no nt case {other}"),
        }
    }

    /// The script's `PATTERNS8` (`more` false) or `PATTERNS8B` (`more` true) as cell shadings of `color` on `fill` by (row, column).
    pub fn patterns(more: bool, color: &str, fill: &str) -> Vec<((usize, usize), String)> {
        const PATTERNS: [[&str; 4]; 6] = [
            ["pct5", "pct10", "pct12", "pct15"],
            ["pct20", "pct25", "pct30", "pct35"],
            ["pct37", "pct40", "pct45", "pct55"],
            ["pct60", "pct62", "pct65", "pct70"],
            ["pct75", "pct80", "pct85", "pct87"],
            ["pct90", "pct95", "horzStripe", "diagCross"],
        ];
        const MORE: [[&str; 4]; 4] = [
            ["vertStripe", "reverseDiagStripe", "horzCross", "diagStripe"],
            ["thinHorzStripe", "thinVertStripe", "thinDiagStripe", "thinReverseDiagStripe"],
            ["thinHorzCross", "thinDiagCross", "solid", "clear"],
            ["pct50", "pct25", "pct75", "nil"],
        ];
        let rows: &[[&str; 4]] = if more { &MORE } else { &PATTERNS };
        let mut out = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, val) in row.iter().enumerate() {
                let xml = if *val == "nil" { NIL.to_string() } else { format!(r#"<w:shd w:val="{val}" w:color="{color}" w:fill="{fill}"/>"#) };
                out.push(((r + 1, c + 1), xml));
            }
        }
        out
    }

    /// The merged cells of the script's `fam_ts8` by name: for a row (from 1), its cells as (`w:gridSpan`, `w:vMerge`: "",
    /// "restart" or "cont"). A row it does not list has one plain cell per grid column.
    pub fn layout(name: &str) -> Vec<(usize, Vec<(usize, &'static str)>)> {
        let plain = |n: usize| vec![(1, ""); n];
        match name {
            "" => Vec::new(),
            "span" => vec![(1, vec![(2, ""), (1, ""), (1, "")]), (3, vec![(1, ""), (1, ""), (2, "")]), (4, vec![(1, ""), (2, ""), (1, "")]), (6, vec![(4, "")])],
            "vm" => {
                let lower = [vec![(1, "cont")], plain(3)].concat();
                vec![
                    (1, [plain(3), vec![(1, "restart")]].concat()),
                    (2, vec![(1, "restart"), (1, ""), (1, ""), (1, "cont")]),
                    (3, vec![(1, "cont"), (1, ""), (1, ""), (1, "cont")]),
                    (4, lower.clone()),
                    (5, lower.clone()),
                    (6, lower),
                ]
            }
            "vm2" => {
                let cont = vec![(1, ""), (1, "cont"), (1, ""), (1, "")];
                vec![(2, vec![(1, ""), (1, "restart"), (1, ""), (1, "")]), (3, cont.clone()), (4, cont)]
            }
            "span2" => vec![(2, vec![(2, ""), (1, ""), (1, "")]), (4, vec![(1, ""), (1, ""), (2, "")])],
            other => panic!("no TS8 layout {other}"),
        }
    }

    /// The script's `ts_table8`: `rows` x `cols` cells of 2250 twips in exact 30 pt rows, the table style `style` and the look
    /// `look` (`tshd::look`), the merged cells `layout`, the cell shadings `direct` by (row, first grid column) from 1, the word
    /// `R{row}C{column}` (TNR 12) in each cell that does not continue a vertical merge when `text`, and nil table borders when
    /// `borders` (otherwise the style's). The `w:tbl` element declares the namespace, so it parses alone.
    pub fn table(
        style: Option<&str>,
        look: &str,
        (rows, cols): (usize, usize),
        layout: &[(usize, Vec<(usize, &str)>)],
        direct: &[((usize, usize), String)],
        text: bool,
        borders: bool,
    ) -> String {
        let style = style.map(|s| format!(r#"<w:tblStyle w:val="{s}"/>"#)).unwrap_or_default();
        let nil: String = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="nil"/>"#)).concat();
        let borders = if borders { format!("<w:tblBorders>{nil}</w:tblBorders>") } else { String::new() };
        let pr = format!(
            r#"<w:tblPr>{style}<w:tblW w:w="{}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>{}</w:tblPr>"#,
            2250 * cols,
            tshd::look(look)
        );
        let grid = r#"<w:gridCol w:w="2250"/>"#.repeat(cols);
        let font = "Times New Roman";
        let mut body = String::new();
        for r in 1..=rows {
            let cells = layout.iter().find(|(row, _)| *row == r).map_or_else(|| vec![(1, ""); cols], |(_, cells)| cells.clone());
            let mut c = 1;
            body += r#"<w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>"#;
            for (span, merge) in cells {
                let span_xml = if span > 1 { format!(r#"<w:gridSpan w:val="{span}"/>"#) } else { String::new() };
                let merge_xml = match merge {
                    "restart" => r#"<w:vMerge w:val="restart"/>"#,
                    "cont" => "<w:vMerge/>",
                    _ => "",
                };
                let own = direct.iter().find(|(at, _)| *at == (r, c)).map_or("", |(_, xml)| xml.as_str());
                let content = if text && merge != "cont" {
                    format!(
                        r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">R{r:02}C{c}</w:t></w:r></w:p>"#
                    )
                } else {
                    "<w:p/>".to_string()
                };
                body += &format!(r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>{span_xml}{merge_xml}{own}</w:tcPr>{content}</w:tc>"#, 2250 * span);
                c += span;
            }
            body += "</w:tr>";
        }
        format!(r#"<w:tbl {}>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"#, tshd::NS)
    }
}

/// Hangul, kana, CJK ideographs and CJK or fullwidth punctuation: the characters Word draws from the East Asian font (the
/// ranges of `designllm_render`'s `balance_neighbor`, which this crate does not depend on outside tests).
pub(crate) fn east_asian_char(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x3000..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}
