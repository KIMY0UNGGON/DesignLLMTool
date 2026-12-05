//! Pivot tables of a worksheet (X5-F): the layout that the desktop and MCP read and send. The engine computes the table from its
//! source range, writes the pivot cache and the pivot table part, and the grid shows the result as ordinary cells.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The summary function of a value field (`dataField/@subtotal`). Sum is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotFunction {
    #[default]
    Sum,
    Count,
    Average,
    Max,
    Min,
    Product,
    CountNums,
    StdDev,
    StdDevP,
    Var,
    VarP,
}

/// `Show values as` of a value field: the value itself, or a share of the grand total, of its row or of its column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotShowAs {
    #[default]
    None,
    PercentOfTotal,
    PercentOfRow,
    PercentOfColumn,
}

/// The report layout (보고서 레이아웃): 압축 (compact), 개요 (outline) or 테이블 (tabular).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotLayout {
    #[default]
    Compact,
    Outline,
    Tabular,
}

/// A value field (값 영역): `field` summarised by `function`, shown under `name` (default `함수 : 필드`) with an optional number format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotValue {
    pub field: String,
    #[serde(default)]
    pub function: WorkbookPivotFunction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_format: Option<String>,
    #[serde(default)]
    pub show_as: WorkbookPivotShowAs,
}

/// A report filter (필터 영역) field. `item` is the one selected item (its label); absent means (모두).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotPage {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// The items of a row or column field that are hidden (the check boxes cleared in the item list). `hidden` holds item labels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotFilter {
    pub field: String,
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// Sorts the items of a row or column field by their label (오름차순 or 내림차순).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSort {
    pub field: String,
    #[serde(default)]
    pub descending: bool,
}

/// The configuration of a pivot table. Field names are the source's header texts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSpec {
    #[serde(default)]
    pub rows: Vec<String>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub pages: Vec<WorkbookPivotPage>,
    #[serde(default)]
    pub values: Vec<WorkbookPivotValue>,
    #[serde(default)]
    pub layout: WorkbookPivotLayout,
    /// 행 총합계: the total column at the right. Excel's `rowGrandTotals`.
    #[serde(default = "pivot_true")]
    pub row_grand_totals: bool,
    /// 열 총합계: the total row at the bottom. Excel's `colGrandTotals`.
    #[serde(default = "pivot_true")]
    pub column_grand_totals: bool,
    /// Row and column fields whose subtotals are off (부분합 없음).
    #[serde(default)]
    pub subtotals_off: Vec<String>,
    #[serde(default)]
    pub filters: Vec<WorkbookPivotFilter>,
    #[serde(default)]
    pub sorts: Vec<WorkbookPivotSort>,
    /// Built-in pivot style name, e.g. `PivotStyleLight16`. Absent means the default style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

fn pivot_true() -> bool {
    true
}

impl Default for WorkbookPivotSpec {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            columns: Vec::new(),
            pages: Vec::new(),
            values: Vec::new(),
            layout: WorkbookPivotLayout::Compact,
            row_grand_totals: true,
            column_grand_totals: true,
            subtotals_off: Vec::new(),
            filters: Vec::new(),
            sorts: Vec::new(),
            style: None,
        }
    }
}

/// The source of a pivot table: a worksheet (zero-based index) and an A1 range whose first row holds the field names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSource {
    pub sheet: u32,
    pub range: String,
}

/// The items of one axis field, in display order, with the hidden ones listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotItems {
    pub field: String,
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

/// A pivot table of a worksheet as the file holds it. `range` is the body (the page fields sit above it); `source_sheet` and
/// `source_range` name its data; `fields` lists the source's field names in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotTable {
    pub name: String,
    pub source_sheet: String,
    pub source_range: String,
    pub range: String,
    pub fields: Vec<String>,
    pub spec: WorkbookPivotSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<WorkbookPivotItems>,
}
