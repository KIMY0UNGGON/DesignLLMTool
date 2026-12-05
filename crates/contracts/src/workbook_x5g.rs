//! Workbook types of the X5-G story (Excel 홈 and 보기 features): the window split, cell styles, table (표) totals and
//! styles, and the find options. Plain data: the xlsx engine writes them and the desktop reads and sends them.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The window split of a worksheet as the file stores it (`sheetView/pane` without `state="frozen"`): `xSplit` and `ySplit` in
/// twips from the window's top-left corner, the first cell of the bottom-right pane, and the pane that holds the active cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookSplitPanes {
    pub x_split: f64,
    pub y_split: f64,
    /// `pane/@topLeftCell`: the first visible cell of the bottom-right pane.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub top_left_cell: Option<String>,
    /// `pane/@activePane` (`topRight`, `bottomLeft` or `bottomRight`). None = the top-left pane.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub active_pane: Option<String>,
    /// `sheetView/@topLeftCell`: the first visible cell of the window.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub view_top_left_cell: Option<String>,
}

/// A cell style of the workbook as the 스타일 gallery shows it (X5-G). `builtin_id` is Excel's built-in number (`builtinId`);
/// it is absent for a style the user made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookCellStyle {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub builtin_id: Option<u32>,
    pub font_name: String,
    pub font_size: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub italic: bool,
    /// `#RRGGBB`. None = automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_color: Option<String>,
    /// `#RRGGBB` of a solid fill. None = no fill.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub fill: Option<String>,
    /// `#RRGGBB` of a thin box border around the cell. None = no border.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub border_color: Option<String>,
    /// Excel number format code (`General` for the general format).
    pub number_format: String,
    /// `general`, `left`, `center`, `right` (the horizontal alignment the style sets).
    pub halign: String,
    /// The 스타일 포함 checkboxes: which property groups the style sets. All on by default.
    #[serde(default)] pub includes: WorkbookStyleIncludes,
    /// 보호 잠금: the cells of the style are locked (the default).
    #[serde(default = "default_true")] pub locked: bool,
    /// 보호 숨기기: the formulas of the cells of the style are hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub hidden: bool,
}

/// Changes to a cell style (스타일 수정). An absent field keeps the style's value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookStylePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub bold: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub italic: Option<bool>,
    /// `#RRGGBB`, or `automatic`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_color: Option<String>,
    /// `#RRGGBB` of the solid fill, or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub number_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub halign: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub wrap: Option<bool>,
    /// `#RRGGBB` of the thin box border, or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub border_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub hidden: Option<bool>,
    /// Replaces the six 스타일 포함 flags when present.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub includes: Option<WorkbookStyleIncludes>,
}

/// The 스타일 포함 checkboxes of a cell style (Excel's applyNumberFormat, applyFont, applyAlignment, applyBorder,
/// applyFill and applyProtection). A property group that is off is not part of the style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookStyleIncludes {
    #[serde(default = "default_true")] pub number: bool,
    #[serde(default = "default_true")] pub font: bool,
    #[serde(default = "default_true")] pub alignment: bool,
    #[serde(default = "default_true")] pub border: bool,
    #[serde(default = "default_true")] pub fill: bool,
    #[serde(default = "default_true")] pub protection: bool,
}

impl Default for WorkbookStyleIncludes {
    fn default() -> Self {
        Self { number: true, font: true, alignment: true, border: true, fill: true, protection: true }
    }
}

/// Serde default of the flags that are on unless the file turns them off.
pub fn default_true() -> bool {
    true
}

/// The total of a table column (표 디자인 > 요약 행). `None` removes the total; the others are the SUBTOTAL functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TableTotal { None, Average, Count, CountNumbers, Max, Min, StdDev, Sum, Var }

/// Where a find looks (찾는 위치): the formula text, the displayed value, or the cell notes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindLookIn { #[default] Formulas, Values, Notes }

/// The order a find walks the cells (검색): row by row (`by_rows`, Excel's default) or column by column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindSearch { #[default] ByRows, ByColumns }

/// The options of 찾기 and 바꾸기 (X5-G). `match_case` = 대/소문자 구분, `entire_cell` = 전체 셀 내용 일치.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FindOptions {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub match_case: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub entire_cell: bool,
    #[serde(default)] pub look_in: FindLookIn,
    #[serde(default)] pub search: FindSearch,
}
