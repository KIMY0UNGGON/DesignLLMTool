//! Shared, versioned data and engine boundary. No host or format implementation lives here.
//!
//! v1.2 (docs/P0_CONTRACT_V1_2.md) only adds: every new field is `Option`/empty and skipped when
//! unset, so v1.1 JSON, receipt hashes, digests and snapshot bytes are unchanged.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use unicode_segmentation::UnicodeSegmentation;

mod svg_path;
pub use svg_path::{PATH_MAX_COMMANDS, PATH_MAX_COORDINATE};
mod pdf_diag;
pub use pdf_diag::{PDF_INTERNAL_PANIC, PDF_MEMORY_LIMIT, PDF_REQUEST_BUDGET, PDF_STACK_LIMIT, PDF_TOO_LARGE};
pub use pdf_diag::{PDF_EDIT_APPROXIMATE, PDF_EDIT_FAILED, PDF_EDIT_NO_TEXT, PDF_EDIT_WORD_REQUIRED};
pub mod pdf_coverage;
mod engine_rules;
mod math_font;
pub use math_font::MathFont;
pub use engine_rules::{CONTRAST_MIN, MAX_BREAKPOINTS, MAX_GRID_COLUMNS, TOUCH_MIN_PX};
pub mod layout_guides;
pub mod figure_rules;
pub mod figure_math;
pub mod design_policy;
pub mod design_themes;
// The design-quality rules are the `designllm-quality` crate: a rule change no longer rebuilds every crate.
pub mod shape_library;
pub mod base64;
pub mod color;
pub mod xml_escape;
pub mod native_envelope;
pub mod page_losses;
pub mod workbook_metrics;
pub mod workbook_x5g;
pub use workbook_x5g::*;
pub mod office_password;
pub mod text_to_columns;
pub mod workbook_x5d;
pub use workbook_x5d::*;
pub mod workbook_pivot;
pub use workbook_pivot::*;
pub mod media_header;
pub mod interaction_url;
pub mod local_path;
pub mod repeat_groups;
pub mod diag_codes;
mod ui;
pub use ui::*;
mod constructors;
mod operation_name;

pub const SCHEMA_VERSION: u32 = 1;
pub const PROTOCOL_VERSION: u32 = 1;
pub const PROJECT_STORE_DIR: &str = ".designllm";
pub const PROJECT_ARTIFACTS_DIR: &str = "artifacts";
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub const EMU_PER_INCH: i64 = 914_400;
pub const EMU_PER_MM: i64 = 36_000;
pub const EMU_PER_PT: i64 = 12_700;
pub const EMU_PER_TWIP: i64 = 635;
pub const EMU_PER_HWPUNIT: i64 = 127;
/// One CSS pixel (1/96 in), the unit of screen frame presets.
pub const EMU_PER_CSS_PX: i64 = 9_525;
pub type Id = String;
pub type Revision = u64;
pub type DltResult<T> = Result<T, DltError>;

pub fn new_id() -> Id { uuid::Uuid::new_v4().to_string() }
pub fn sha256(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
/// Whether `text` is a SHA-256 digest as [`sha256`] writes it and the asset and blob stores name content: 64 lowercase
/// hex digits. Upper case is refused, so every crate accepts exactly the names the stores accept.
pub fn is_sha256_hex(text: &str) -> bool { text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
/// Plain text only. Format adapters must additionally map protected inline atoms.
pub fn grapheme_to_byte(text: &str, index: u32) -> DltResult<usize> {
    text.grapheme_indices(true).map(|(offset, _)| offset).chain(std::iter::once(text.len()))
        .nth(index as usize).ok_or_else(|| DltError::invalid("Grapheme offset is out of range"))
}
pub fn grapheme_to_scalar(text: &str, index: u32) -> DltResult<usize> { Ok(text[..grapheme_to_byte(text, index)?].chars().count()) }
pub fn json_hash<T: Serialize>(value: &T) -> DltResult<String> {
    let value = serde_json::to_value(value).map_err(|e| DltError::invalid(e.to_string()))?;
    Ok(sha256(canonical_json(&value)?.as_bytes()))
}
/// v1 canonical JSON: object keys sorted by UTF-8 bytes; array order preserved; no whitespace.
pub fn canonical_json(value: &Value) -> DltResult<String> {
    fn write(out: &mut Vec<u8>, value: &Value) -> serde_json::Result<()> {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_unstable_by_key(|(key, _)| *key);
                out.push(b'{');
                for (i, (key, item)) in entries.into_iter().enumerate() {
                    if i > 0 { out.push(b','); }
                    serde_json::to_writer(&mut *out, key)?;
                    out.push(b':');
                    write(out, item)?;
                }
                out.push(b'}');
            }
            Value::Array(items) => {
                out.push(b'[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 { out.push(b','); }
                    write(out, item)?;
                }
                out.push(b']');
            }
            _ => serde_json::to_writer(out, value)?,
        }
        Ok(())
    }
    let mut out = Vec::new();
    write(&mut out, value).map_err(|e| DltError::invalid(e.to_string()))?;
    String::from_utf8(out).map_err(|e| DltError::invalid(e.to_string()))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Point { pub x: i64, pub y: i64 }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Size { pub width: i64, pub height: i64 }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rect { pub x: i64, pub y: i64, pub width: i64, pub height: i64 }
/// Integer source-image pixels, with a top-left origin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PixelRect { pub x: u32, pub y: u32, pub width: u32, pub height: u32 }
impl Size {
    pub fn a4() -> Self { Self { width: 210 * EMU_PER_MM, height: 297 * EMU_PER_MM } }
    pub fn slide() -> Self { Self { width: 12_192_000, height: 6_858_000 } }
    pub fn valid(self) -> bool { self.width > 0 && self.height > 0 && self.width <= 10_000 * EMU_PER_MM && self.height <= 10_000 * EMU_PER_MM }
}
impl Rect {
    pub fn size(self) -> Size { Size { width: self.width, height: self.height } }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x <= self.x.saturating_add(self.width) && p.y <= self.y.saturating_add(self.height)
    }
}
pub fn pixels(emu: i64, dpi: u32) -> DltResult<u32> {
    if emu <= 0 || dpi == 0 || dpi > 9_600 { return Err(DltError::invalid("Positive length and DPI (at most 9600) required")); }
    let n = (i128::from(emu) * i128::from(dpi) + i128::from(EMU_PER_INCH / 2)) / i128::from(EMU_PER_INCH);
    u32::try_from(n.max(1)).map_err(|_| DltError::invalid("Raster dimension exceeds u32"))
}
/// Nearest representable native-format value, ties away from zero (e.g. DOCX twips).
pub fn quantize(emu: i64, step: i64) -> DltResult<i64> {
    if step <= 0 { return Err(DltError::invalid("Native unit step must be positive")); }
    let n = i128::from(emu);
    let unit = i128::from(step);
    let rounded = ((n.abs() + unit / 2) / unit) * unit * n.signum();
    i64::try_from(rounded).map_err(|_| DltError::invalid("Native unit rounding overflow"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidArgument, NotFound, AlreadyExists, RequestIdMismatch, TargetBusy,
    WorkspaceLocked, HostNotRunning, ProtocolMismatch, RenderPending, StaleRender,
    RevisionConflict, UnsupportedOperation, ContentLocked, DataAmbiguous,
    SourceChanged, UnsafeRoundtrip, ExportLossRequired, Canceled, Io, Internal,
    StorageFailure, JobNotActive, SchemaUnsupported, IntegrityError,
    /// P1: the counterpart is not there now (no live GUI view for a ui.* call, or its queue is full).
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{code:?}: {message}")]
pub struct DltError {
    pub code: ErrorCode, pub message: String,
    #[serde(default)] pub current_revision: Option<Revision>,
    #[serde(default)] pub affected_ids: Vec<Id>,
    #[serde(default)] pub retryable: bool,
    #[serde(default)] pub diagnostics: Vec<Diagnostic>,
}
impl DltError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self { Self { code, message: message.into(), current_revision: None, affected_ids: vec![], retryable: false, diagnostics: vec![] } }
    pub fn invalid(message: impl Into<String>) -> Self { Self::new(ErrorCode::InvalidArgument, message) }
    pub fn unsupported(message: impl Into<String>) -> Self { Self::new(ErrorCode::UnsupportedOperation, message) }
}
impl From<std::io::Error> for DltError {
    fn from(e: std::io::Error) -> Self { Self::new(ErrorCode::Io, e.to_string()) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind { Canvas, WebCode, Slides, Docx, Hwpx, Hwp, Figure, Xlsx, Xlsm }

impl ArtifactKind {
    pub fn is_workbook(self) -> bool { matches!(self, Self::Xlsx | Self::Xlsm) }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct OfficeCell {
    pub row: u32, pub column: u32, pub row_span: u32, pub column_span: u32, pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChartField { pub series: u32, pub field: String, pub index: u32, pub value: String }
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct OfficeObject { pub id: Id, pub name: String, pub page: Option<usize>, #[serde(flatten)] pub body: OfficeObjectBody }
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag="type", rename_all="snake_case")]
pub enum OfficeObjectBody {
    Table { rows: u32, columns: u32, cells: Vec<OfficeCell>, merge: bool },
    Chart { fields: Vec<ChartField> },
    MacroModule { procedures: Vec<String> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum ClearCellsWhat { All, Formats, Contents }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum CopyMode { #[default] All, Values, Formats }

/// How an AutoFill (the fill handle, Range.AutoFill) continues its source. `Default` takes the series from the source cells.
/// The other names are Excel's XlAutoFillType values (copy, series, formats, values, days, weekdays, months, years).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum AutoFillKind { #[default] Default, Copy, Series, Formats, Values, Days, Weekdays, Months, Years }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum BorderPreset { All, Outside, None, Bottom, Top, Left, Right, ThickOutside }

/// Direction in which the cells of a range move when blank cells are inserted over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum InsertShift { Right, Down }

/// Direction in which the cells after a deleted range move to fill it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum DeleteShift { Left, Up }

/// One key of a multi-key sort: `column` is an absolute one-based sheet column. `custom_order` lists the values in the order
/// they sort (matched without case); values that are not in the list sort after it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SortKeySpec {
    pub column: u32,
    #[serde(default, skip_serializing_if = "bool_is_false")]
    pub descending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_order: Option<Vec<String>>,
    /// What the key compares: the values (default), or the fill or font colour of the cells.
    #[serde(default)]
    pub on: SortOn,
    /// For a colour key: the colour that sorts first (`ascending`) or last (`descending`), as `rgb:FFRRGGBB`, `theme:N:TINT` or
    /// `indexed:N`. Without a colour, cells with no fill (or no font colour) sort first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<String>,
}

/// What a sort key compares (Excel's Sort On).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum SortOn {
    #[default]
    Values,
    CellColor,
    FontColor,
}

/// Summary function of Data > Subtotals. `code` is the SUBTOTAL function number that Excel writes into the formulas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum SubtotalFunction { Average, Count, CountNumbers, Max, Min, Product, StdDev, StdDevP, Sum, Var, VarP }

impl SubtotalFunction {
    /// The SUBTOTAL function number (Excel 16: AVERAGE 1, COUNT 2, COUNTA 3, MAX 4, MIN 5, PRODUCT 6, STDEV 7, STDEVP 8, SUM 9,
    /// VAR 10, VARP 11).
    pub fn code(self) -> u8 {
        match self {
            Self::Average => 1,
            Self::CountNumbers => 2,
            Self::Count => 3,
            Self::Max => 4,
            Self::Min => 5,
            Self::Product => 6,
            Self::StdDev => 7,
            Self::StdDevP => 8,
            Self::Sum => 9,
            Self::Var => 10,
            Self::VarP => 11,
        }
    }
}

/// The rows or the columns of an outline (Data > Group).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum OutlineAxis { Rows, Columns }

/// What a protected sheet still lets the user do (Review > Protect Sheet). `true` allows the action. The defaults are Excel's:
/// both kinds of cell selection allowed, every other action locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SheetAllowances {
    pub select_locked_cells: bool,
    pub select_unlocked_cells: bool,
    pub format_cells: bool,
    pub format_columns: bool,
    pub format_rows: bool,
    pub insert_columns: bool,
    pub insert_rows: bool,
    pub insert_hyperlinks: bool,
    pub delete_columns: bool,
    pub delete_rows: bool,
    pub sort: bool,
    pub autofilter: bool,
    pub pivot_tables: bool,
    /// 개체 편집: drawing objects (shapes, charts, pictures) can be edited.
    pub edit_objects: bool,
    /// 시나리오 편집: scenarios can be edited.
    pub edit_scenarios: bool,
}

impl Default for SheetAllowances {
    fn default() -> Self {
        Self {
            select_locked_cells: true, select_unlocked_cells: true, format_cells: false, format_columns: false, format_rows: false,
            insert_columns: false, insert_rows: false, insert_hyperlinks: false, delete_columns: false, delete_rows: false,
            sort: false, autofilter: false, pivot_tables: false, edit_objects: false, edit_scenarios: false,
        }
    }
}

/// How Data > Text to Columns splits the text of one column (the wizard's steps 1 and 2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag="kind", rename_all="snake_case", deny_unknown_fields)]
pub enum TextSplit {
    /// Delimiters end a part. `consecutive` treats a run of delimiters as one. `qualifier` (`"` or `'`) wraps text that holds a
    /// delimiter; the qualifier characters are removed.
    Delimited {
        #[serde(default)] tab: bool,
        #[serde(default)] semicolon: bool,
        #[serde(default)] comma: bool,
        #[serde(default)] space: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] other: Option<String>,
        #[serde(default)] consecutive: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] qualifier: Option<String>,
    },
    /// Fixed widths: each number ends a part after that many characters (1-based), as the break lines of Excel's wizard do.
    Fixed { breaks: Vec<u32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum UnderlineKind { None, Single, Double }

/// Operator of one AutoFilter condition. Text operators compare the cell text with the wildcards `*` and `?`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all="snake_case")]
pub enum FilterOperator { Equal, NotEqual, GreaterThan, GreaterThanOrEqual, LessThan, LessThanOrEqual, BeginsWith, NotBeginsWith, EndsWith, NotEndsWith, Contains, NotContains }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilterCondition { pub operator: FilterOperator, pub value: String }

/// Criteria of one AutoFilter column. `Values` keeps the cells whose displayed text is listed (and blank cells when `blanks`).
/// `Custom` applies one or two conditions (`and`: both must hold, otherwise either). `Top10` keeps the top (or bottom) items
/// or percent. `Average` keeps the cells above (or below) the average of the numeric cells.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag="kind", rename_all="snake_case", deny_unknown_fields)]
pub enum FilterCriteria {
    Values { values: Vec<String>, #[serde(default)] blanks: bool },
    Custom { first: FilterCondition, #[serde(default)] second: Option<FilterCondition>, #[serde(default)] and: bool },
    Top10 { #[serde(default = "filter_top")] top: bool, #[serde(default)] percent: bool, value: f64 },
    Average { above: bool },
    /// A date filter Excel writes as `dynamicFilter`: `M1`..`M12` (month of any year), `Q1`..`Q4` (quarter of any year),
    /// or a relative period such as `today`, `thisWeek` or `thisYear`.
    Dynamic { #[serde(rename = "type")] filter_type: String },
}

fn filter_top() -> bool { true }

/// The active cell of each pane of a window split (`SetWindowSplit`), as A1 addresses. A pane without one keeps the selection it
/// already has in the sheet view. A pane that the split does not have is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkbookPaneSelections {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_right: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_left: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_right: Option<String>,
}

/// The rows and columns one table cell is split into (`OfficeEdit::Split`), 1 to 63 each and not both 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SplitInto { pub rows: u32, pub columns: u32 }

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag="action", rename_all="snake_case", deny_unknown_fields)]
pub enum OfficeEdit {
    /// Creates or replaces the plain text of a legacy cell note.
    SetCellNote { cell: String, author: String, text: String },
    /// Deletes a legacy cell note.
    DeleteCellNote { cell: String },
    /// Edits a cell's conversation without changing its value.
    ThreadedComment { cell: String, change: WorkbookThreadChange },
    SetSheetVisibility { visible: bool },
    /// Inserts a chart (X5-F) of `chart_type` from the sheet range `data`: its first row names the series and its first column
    /// holds the categories when those cells are text (Excel's insert from selection). It is placed over the A1 range `place`.
    InsertChart { data: String, place: String, chart_type: WorkbookChartType },
    /// Replaces the spec of the chart that is drawing `index` (its position in the sheet's drawings) and rewrites its chart part.
    EditChart { index: u32, spec: WorkbookChartSpec },
    /// Points the chart that is drawing `index` at the sheet range `data`, read as an insert from selection reads it. The chart's
    /// type, titles, legend and series colours are kept (a series keeps the colour of the series at its position).
    SetChartData { index: u32, data: String },
    /// Moves or resizes drawing `index` to the two-cell anchor from `from` to `to`.
    SetDrawingAnchor { index: u32, from: WorkbookAnchor, to: WorkbookAnchor },
    /// Deletes drawing `index` (a picture, shape, line or chart) from the sheet.
    DeleteDrawing { index: u32 },
    /// Inserts a chart sheet (X10, Excel's F11 or Move Chart > New sheet) holding a chart of `chart_type` from the range `data` of
    /// this worksheet, read as `InsertChart` reads it. The sheet is added after the last sheet and named `name`, or `Chart<n>`
    /// when `name` is empty.
    InsertChartSheet { data: String, chart_type: WorkbookChartType, #[serde(default, skip_serializing_if = "String::is_empty")] name: String },
    ClearCells { range: String, what: ClearCellsWhat },
    /// Sort rows in an A1 range by the worksheet's one-based column number.
    SortRange { range: String, key_column: u32, descending: bool, #[serde(default, skip_serializing_if = "bool_is_false")] header: bool },
    /// Sort rows in an A1 range by several keys in turn (Excel's Sort dialog); `header` keeps the first row in place.
    SortRangeKeys { range: String, keys: Vec<SortKeySpec>, #[serde(default, skip_serializing_if = "bool_is_false")] header: bool, #[serde(default, skip_serializing_if = "bool_is_false")] match_case: bool },
    /// Data > Remove Duplicates: keeps the first row of each group of rows that are equal on `columns` (one-based sheet columns).
    RemoveDuplicates { range: String, columns: Vec<u32>, #[serde(default, skip_serializing_if = "bool_is_false")] header: bool },
    /// Data > Subtotals: a summary row after each run of equal values in `group_column` (one-based), and a grand total row below.
    /// `columns` are the one-based sheet columns summarised with `function`; `header` keeps the first row of `range` as a heading.
    Subtotal { range: String, group_column: u32, function: SubtotalFunction, columns: Vec<u32>, #[serde(default, skip_serializing_if = "bool_is_false")] header: bool },
    /// Data > Group (`ungroup` false) and Data > Ungroup (`ungroup` true) for the rows or columns of `range`: one level in or out.
    OutlineGroup { range: String, axis: OutlineAxis, #[serde(default, skip_serializing_if = "bool_is_false")] ungroup: bool },
    /// Data > Outline > Show levels: the rows or columns deeper than `level` (1 to 8) are hidden and their summary is collapsed.
    OutlineShowLevels { axis: OutlineAxis, level: u8 },
    /// Data > Text to Columns on the first column of `range`: each text cell splits into the cells to its right, in place.
    /// `columns` is the data format of each part by its position (the wizard's 열 데이터 서식); a part without one is General.
    TextToColumns { range: String, split: TextSplit, #[serde(default, skip_serializing_if = "Vec::is_empty")] columns: Vec<text_to_columns::TextColumnFormat> },
    /// Review > Protect Sheet. `password` is optional; `allow` lists the actions that stay allowed. Data is not changed.
    ProtectSheet { #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<String>, #[serde(default)] allow: SheetAllowances },
    /// Review > Unprotect Sheet: removes the protection when `password` matches (a sheet without a password needs none).
    UnprotectSheet { #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<String> },
    /// Review > Protect Workbook. `structure` keeps sheets from being added, deleted, renamed, moved or hidden; `windows` keeps the
    /// window layout.
    ProtectWorkbook { #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<String>, #[serde(default)] structure: bool, #[serde(default)] windows: bool },
    /// Review > Unprotect Workbook: removes the protection when `password` matches.
    UnprotectWorkbook { #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<String> },
    CopyRange { from: String, to: String, #[serde(default)] mode: CopyMode },
    /// Fills `destination` from `source` like the fill handle. The destination includes the source and extends it one way.
    AutoFill { source: String, destination: String, #[serde(default)] kind: AutoFillKind },
    MoveRange { from: String, to: String },
    SetBorders { range: String, preset: BorderPreset, color: Option<String> },
    TableText { row: u32, column: u32, text: String },
    Merge { row: u32, column: u32, row_span: u32, column_span: u32 },
    /// Splits a merged cell back into the cells it covers. `into` (DOCX, HWPX and HWP tables) cuts an unmerged cell into rows and
    /// columns.
    Split { row: u32, column: u32, #[serde(default, skip_serializing_if = "Option::is_none")] into: Option<SplitInto> },
    ColumnWidth { column: u32, width: f64 },
    RowHeight { row: u32, height: f64 },
    /// Hides (`hidden`) or shows `count` rows from `row` (zero-based: row 0 is sheet row 1).
    SetRowsHidden { row: u32, count: u32, hidden: bool },
    /// Hides or shows `count` columns from `column` (zero-based: A is 0).
    SetColumnsHidden { column: u32, count: u32, hidden: bool },
    /// Inserts `count` rows before row `row` (0-based; the row count appends) in the format of the row above. `above` (DOCX tables)
    /// takes that of row `row`, as Word's Insert Above does.
    InsertRows { row: u32, count: u32, #[serde(default, skip_serializing_if = "std::ops::Not::not")] above: bool },
    DeleteRows { row: u32, count: u32 },
    InsertColumns { column: u32, count: u32 },
    DeleteColumns { column: u32, count: u32 },
    /// `row` and `column` are the first unfrozen row and column (zero-based sheet indices). `view_row` and `view_column` are
    /// the first visible cell of the window (default 0, 0); a freeze made while scrolled splits from that origin.
    /// `pane_row` and `pane_column` are the first visible cell of the scrolling pane (default: the first unfrozen cell).
    FreezePanes { row: u32, column: u32, #[serde(default, skip_serializing_if = "Option::is_none")] view_row: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] view_column: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] pane_row: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] pane_column: Option<u32> },
    CellFormat { range: String, number_format: Option<String>, wrap_text: Option<bool> },
    /// Adds `delta` indent levels to each cell of the range. The result is clamped to 0..=250 (Excel's maximum).
    CellIndent { range: String, delta: i32 },
    CellUnderline { range: String, kind: UnderlineKind },
    /// Inserts blank cells over the range, moving the cells to its right (`right`) or below it (`down`).
    InsertCells { range: String, shift: InsertShift },
    /// Deletes the cells of the range; the cells to its right (`left`) or below it (`up`) move into the gap.
    DeleteCells { range: String, shift: DeleteShift },
    /// Turns the AutoFilter on or off for the A1 range whose first row is the header row.
    SetAutoFilter { range: String, enabled: bool },
    /// Sets the criteria of one column (zero-based worksheet column: A is 0) of the AutoFilter at `range`, then hides the rows that do not match.
    ApplyFilter { range: String, column: u32, criteria: FilterCriteria },
    /// Removes the criteria of one column (zero-based: A is 0), or of every column when `column` is absent, and shows the rows again.
    ClearFilter { range: String, #[serde(default, skip_serializing_if = "Option::is_none")] column: Option<u32> },
    /// Recomputes the rows hidden by the AutoFilter at `range` from its criteria and the current cell values.
    ReapplyFilter { range: String },
    ChartValue { series: u32, field: String, index: u32, value: String },
    RunMacro { procedure: String, sheet: u32 },
    /// Replaces the print settings of the worksheet (object_id is its one-based number): paper, orientation, margins, scale or
    /// fit-to-page, centering, printed gridlines and headings, header and footer, first page number, manual breaks, and the
    /// print area and print titles carried in `setup`.
    SetPageSetup { setup: WorkbookPageSetup },
    /// Adds a manual page break so that a new page starts at one-based `row` or `column` (exactly one of the two).
    InsertPageBreak { #[serde(default, skip_serializing_if = "Option::is_none")] row: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] column: Option<u32> },
    /// Removes the manual page break that starts a new page at one-based `row` or `column` (exactly one of the two).
    RemovePageBreak { #[serde(default, skip_serializing_if = "Option::is_none")] row: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] column: Option<u32> },
    /// Sets the print area to an A1 range such as `A1:F20`, or clears it when `range` is absent.
    SetPrintArea { #[serde(default, skip_serializing_if = "Option::is_none")] range: Option<String> },
    /// Sets the rows repeated at the top of each printed page (`rows`, such as `1:2`) and the columns repeated at the left (`columns`,
    /// such as `A:A`). An absent value clears that setting.
    SetPrintTitles { #[serde(default, skip_serializing_if = "Option::is_none")] rows: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] columns: Option<String> },
    /// Adds a conditional-format rule over the A1 `range`. The rule joins the rules that already apply to exactly `range`,
    /// and takes the last priority (`rule.priority` is ignored).
    AddConditionalFormat { range: String, rule: WorkbookCfRule },
    /// Replaces the rule with the sheet priority `priority` (1 is the first). `range`, when present, moves the rule to that A1 range.
    EditConditionalFormat { priority: u32, #[serde(default, skip_serializing_if = "Option::is_none")] range: Option<String>, rule: WorkbookCfRule },
    /// Removes the rule with the sheet priority `priority`; the remaining rules are renumbered 1..n in their order.
    DeleteConditionalFormat { priority: u32 },
    /// Moves the rule with the sheet priority `priority` to position `to` (1 is the first); the rules in between shift by one.
    MoveConditionalFormat { priority: u32, to: u32 },
    /// Removes the cells of the A1 `range` from every rule that applies to them. A rule left with no cells is removed.
    ClearConditionalFormats { range: String },
    /// Sets the Excel 2010 options of the data bar with the sheet priority `priority`: gradient or solid fill, border, negative
    /// bars and axis. They are written in the worksheet's x14 extension, so the bar's colour and thresholds stay as they are.
    SetDataBarOptions { priority: u32, options: WorkbookDataBarOptions },
    /// Sets the data validation of the cells of the A1 `range`. Those cells lose any validation they had before.
    SetDataValidation { range: String, rule: WorkbookValidation },
    /// Removes the data validation of the cells of the A1 `range`.
    ClearDataValidation { range: String },
    /// Enters `text` into the cell `cell` (A1, such as `B2`) of the worksheet `object_id`, checked against the cell's data validation
    /// as the grid checks a typed entry. A Stop alert always refuses it. A Warning or Information alert refuses it until `confirmed`
    /// is set, which the grid does after the user answered 예 or 확인. A refusal carries a `DATA_VALIDATION` diagnostic with the
    /// alert's `style`, `title` and `needs_confirmation`.
    SetCellText { cell: String, text: String, #[serde(default, skip_serializing_if = "bool_is_false")] confirmed: bool },
    /// Sets the calculation mode of the workbook (`calcPr calcMode`). The object is any worksheet.
    SetCalcMode { mode: WorkbookCalcMode },
    /// Recalculates the formulas now (F9): every sheet, or only the worksheet with the zero-based index `sheet` (Shift+F9).
    Recalculate { sheet: Option<u32> },
    /// Adds a defined name. `scope` is the zero-based sheet index, or `None` for the workbook. `refers_to` is the formula text without `=`.
    AddDefinedName { name: String, scope: Option<u32>, refers_to: String, #[serde(default)] hidden: bool, #[serde(default, skip_serializing_if = "Option::is_none")] comment: Option<String> },
    /// Changes a defined name. Formulas and other names that use the old name follow a rename.
    EditDefinedName { name: String, scope: Option<u32>, new_name: String, new_scope: Option<u32>, refers_to: String, #[serde(default)] hidden: bool, #[serde(default, skip_serializing_if = "Option::is_none")] comment: Option<String> },
    /// Deletes a defined name.
    DeleteDefinedName { name: String, scope: Option<u32> },
    /// Creates names from the labels of the A1 `range` (선택 영역에서 만들기): the flags pick the labels of the top row, the left column, the bottom row and the right column.
    CreateNamesFromSelection { range: String, top: bool, left: bool, bottom: bool, right: bool },
    /// Creates a pivot table (삽입 > 피벗 테이블) on the worksheet `object_id` (one-based), its body's top-left cell at `cell` (A1).
    /// `name` must be unique in the workbook; absent gives `PivotTable1`, `PivotTable2`, ... The table is computed at once.
    /// `new_sheet` (새 워크시트) puts it on a worksheet appended at the end, named `Sheet{n}`; `cell` is then its place on that sheet.
    PivotCreate { source: WorkbookPivotSource, cell: String, #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String>, #[serde(default)] spec: WorkbookPivotSpec, #[serde(default)] new_sheet: bool },
    /// Replaces the layout of the pivot table `name` (fields, value functions, filters, sorts, report layout, totals, style), then refreshes it.
    PivotSetSpec { name: String, spec: WorkbookPivotSpec },
    /// Points the pivot table `name` at another source range (its header row names the fields), then refreshes it.
    PivotSetSource { name: String, source: WorkbookPivotSource },
    /// Recomputes the pivot table `name` from its source (새로 고침), or every pivot table of the workbook when `name` is absent (모두 새로 고침).
    PivotRefresh { #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String> },
    /// Deletes the pivot table `name` and the cells it shows. The source range is not changed.
    PivotDelete { name: String },
    /// Sets the sheet view of the worksheet (object_id is its one-based number; 보기 > 표시 and 확대/축소): gridlines, row and column
    /// headings and the zoom in percent (10..=400). An absent field keeps its value. A zoom of 100 is stored as `zoomScaleNormal` only.
    SetSheetView { #[serde(default, skip_serializing_if = "Option::is_none")] show_grid_lines: Option<bool>, #[serde(default, skip_serializing_if = "Option::is_none")] show_headers: Option<bool>, #[serde(default, skip_serializing_if = "Option::is_none")] zoom_scale: Option<u32> },
    /// Splits the window of the worksheet (보기 > 나누기; object_id is its one-based number). `row` is the zero-based first row of the
    /// bottom panes and `column` the zero-based first column of the right panes (0 = no split in that direction). `x` and `y` are the
    /// split positions in twips from the window's top-left corner. `view_row` and `view_column` are the zero-based first visible cell
    /// (default A1). `active` is the active cell (default A1) and picks the active pane. A split replaces frozen panes; 0, 0 removes it.
    SetWindowSplit { row: u32, column: u32, #[serde(default)] x: u32, #[serde(default)] y: u32, #[serde(default)] view_row: u32, #[serde(default)] view_column: u32, #[serde(default, skip_serializing_if = "Option::is_none")] active: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] selections: Option<WorkbookPaneSelections> },
    /// Copies the formats of the A1 range `from` of the worksheet with the one-based sheet number `source` onto `to` of the worksheet of
    /// object_id (서식 복사): the number format, font, fill, border, alignment, protection and the conditional formats that apply.
    PaintFormats { source: u32, from: String, to: String },
    /// Applies the cell style `name` to every cell of the A1 `range` (셀 스타일 gallery).
    ApplyCellStyle { range: String, name: String },
    /// Creates the cell style `name` from the Normal style with `patch` applied (새 셀 스타일).
    AddCellStyle { name: String, #[serde(default)] patch: WorkbookStylePatch },
    /// Changes the cell style `name` (스타일 수정). The cells that use the style follow the change.
    EditCellStyle { name: String, patch: WorkbookStylePatch },
    /// Deletes the user cell style `name`. The cells that used it take the Normal style.
    DeleteCellStyle { name: String },
    /// Renames the user cell style `name` to `new_name`.
    RenameCellStyle { name: String, new_name: String },
    /// Turns the A1 `range` into an Excel table (표 만들기). `header` says whether the first row is the header row; blank header cells
    /// get the default column names. `name` is the table name (absent = the next default `표N`); `style` the table style (absent =
    /// `TableStyleMedium2`).
    CreateTable { range: String, #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String>, #[serde(default)] header: bool, #[serde(default, skip_serializing_if = "Option::is_none")] style: Option<String> },
    /// Moves the edge of the table `name` to the A1 `range` (표 크기 조정). Cells that leave the table keep their values.
    ResizeTable { name: String, range: String },
    /// Sets the table style of the table `name` (`TableStyleMedium2`, or empty for none) and its style options.
    SetTableStyle { name: String, style: String, #[serde(default)] show_first_column: bool, #[serde(default)] show_last_column: bool, #[serde(default)] show_row_stripes: bool, #[serde(default)] show_column_stripes: bool },
    /// Shows (`visible`) or hides the totals row of the table `name` (표 디자인 > 요약 행).
    SetTableTotalsRow { name: String, visible: bool },
    /// Sets the total of the column at zero-based `column` (counted within the table) of the table `name` (SUBTOTAL in the totals row).
    SetTableTotal { name: String, column: u32, function: TableTotal },
    /// Converts the table `name` to a plain range (범위로 변환): values and formats stay, structured references become A1 references.
    ConvertTableToRange { name: String },
    /// Renames the table `name` to `new_name`. Formulas that use it follow.
    RenameTable { name: String, new_name: String },
    /// Replaces `find` with `replace` in the cells of the A1 `range` (the whole worksheet when absent), as 바꾸기 does with `options`.
    ReplaceText { #[serde(default, skip_serializing_if = "Option::is_none")] range: Option<String>, find: String, replace: String, #[serde(default)] options: FindOptions },
    /// Shows or hides the header row of the table `name` (표 디자인 > 머리글 행). The column names stay.
    SetTableHeaderRow { name: String, visible: bool },
    /// Shows (`visible`) or hides the filter buttons of the table `name` (표 디자인 > 필터 단추). Showing them turns the header row
    /// on when it is off; hiding them removes the filter criteria and shows the rows they hid.
    SetTableFilterButton { name: String, visible: bool },
    /// Ignores the errors of the cells `sqref` (space-separated A1 references or ranges) for the rules `rules` (names from
    /// `IGNORABLE_ERROR_ATTRIBUTES`), adding them to the sheet's `ignoredErrors` (오류 무시).
    IgnoreErrors { sqref: String, rules: Vec<String> },
    /// Removes every ignored error of the sheet (무시한 오류를 원래대로).
    ResetIgnoredErrors,
    /// Sets the calculated column `column` (zero-based within the table) of the table `name` (표 디자인 > 계산 열): every data cell of
    /// the column gets `formula`, and the table column keeps it as its calculated column formula, so a resize fills the rows it gains.
    /// `formula` is the formula as the file stores it, with structured references such as `Table1[[#This Row],[Sales]]*2`; a leading
    /// equals sign is dropped. All three fields are required: a default column would silently pick column A.
    SetTableCalculatedColumn { name: String, column: u32, formula: String },
}

/// The calculation mode of a workbook (`calcPr calcMode`). `AutomaticExceptTables` is Excel's "automatic except data tables".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookCalcMode { Automatic, AutomaticExceptTables, Manual }

/// Key under `NativeSource::preserved` that carries calculation mode, pending status and special/array completion flags.
pub const WORKBOOK_CALC_KEY: &str = "workbook_calc";
/// Key under `NativeSource::preserved` that carries the user-visible defined names: `[{name, scope, refers_to, hidden, comment}]`.
pub const WORKBOOK_NAMES_KEY: &str = "workbook_names";
/// Key under `NativeSource::preserved` that is `true` while a DOCX document tracks changes (`w:trackRevisions`); left out while
/// it does not (`Operation::SetTrackChanges`).
pub const DOCX_TRACK_REVISIONS_KEY: &str = "docx.track_revisions";
/// Key under `NativeSource::preserved` that lists the comments of a DOCX document in the order of their range starts:
/// `[{id, author, initials, date, text, anchor}]`, `anchor` being the text the comment covers. A reply also has `parent`, the id
/// of the comment it answers, and a comment marked 완료 `done` true. Left out while there are none.
pub const DOCX_COMMENTS_KEY: &str = "docx.comments";
/// Key under `NativeSource::preserved` that is the number of tracked changes of a DOCX document (insertions, deletions,
/// moves and formatting changes, each element once); left out while there are none.
pub const DOCX_REVISION_COUNT_KEY: &str = "docx.revision_count";
/// Key under `NativeSource::preserved` that lists the tracked changes of a DOCX document as Word counts them (neighbouring text
/// of one author and one kind is one change), in document order: the body, then the headers, footers, footnotes, endnotes and
/// comments. Each is `{id, kind, author, date, story, text}`: `id` is what `Operation::ResolveRevision` takes, `kind` is
/// `insertion`, `deletion`, `format`, `paragraph_format`, `section_format`, `cell_insertion`, `cell_deletion`, `moved_from`,
/// `moved_to`, `table_format`, `numbering` or `other`, `story` is `body`, `text_box`, `header`, `footer`, `footnote`, `endnote`
/// or `comment`, and `text` is what the change covers, cut after 200 characters. A change that operation does not resolve has
/// `refused`, the reason. A change of the body's own paragraphs has `start` and `end`, `[paragraph id, grapheme]` each (equal for
/// a deletion, whose text the paragraph does not show). Left out while there are none.
pub const DOCX_REVISIONS_KEY: &str = "docx.revisions";
/// Key under `NativeSource::preserved` that maps each DOCX paragraph holding Word's own fields (`w:fldChar`) to the grapheme
/// ranges `[[start, end], ...]` of their results, for the keys of the paragraph's edit (410b); left out while there are none.
pub const DOCX_FIELDS_KEY: &str = "docx.fields";
/// Key under `NativeSource::preserved` that lists the bookmarks of a DOCX document's body that Word's Bookmark dialog lists (names
/// not starting with `_`), in the order of their starts: `[{name, text}]`, `text` being the text the bookmark covers. Left out
/// while there are none.
pub const DOCX_BOOKMARKS_KEY: &str = "docx.bookmarks";
/// Key under `NativeSource::preserved` that lists the text boxes of a DOCX document's body whose text can be edited, in document
/// order: `[{run, paragraph, paragraphs}]`, `run` being the box's run, `paragraph` the body paragraph holding it and `paragraphs`
/// the box's own paragraphs (`Paragraph`), named `{run}#text#p{n}` by their place. `replace_text` edits such a paragraph,
/// `split_paragraph` names its new paragraph by the next place and `merge_paragraphs` joins it with the next one; the page's
/// source map has their lines. Left out while there are none.
pub const DOCX_TEXT_BOXES_KEY: &str = "docx.text_boxes";

/// Key under `NativeSource::preserved` that is `true` while a DOCX document puts its endnotes at the end of each section (the
/// settings' `w:endnotePr/w:pos w:val="sectEnd"`, 참조 > 각주 > 미주 위치, record 440). Left out at the end of the document.
pub const DOCX_ENDNOTES_SECTION_END_KEY: &str = "docx.endnotes_section_end";

/// Key under `NativeSource::preserved` that maps each floating table and picture of an HWPX document (글자처럼 취급 off) to where it
/// stands, `[paragraph id, grapheme]`: the paragraph that holds it and the graphemes of its text before it. The object is a block
/// after that paragraph, and joining the paragraph with the one after the object leaves it there. Left out while there are none.
pub const HWPX_FLOATS_KEY: &str = "hwpx.floats";

pub fn artifact_native_extension(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Canvas | ArtifactKind::WebCode | ArtifactKind::Figure => "designllm",
        ArtifactKind::Slides => "pptx",
        ArtifactKind::Xlsx => "xlsx",
        ArtifactKind::Xlsm => "xlsm",
        ArtifactKind::Docx => "docx",
        ArtifactKind::Hwpx => "hwpx",
        ArtifactKind::Hwp => "hwp",
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Intent { Design, Content, Data }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Support { Supported, Approximate, PreserveOnly, Unsupported }
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Text, TextStyle, NamedStyles, Geometry, PageSetup, ParagraphFormat, Tables, Images,
    Pages, Notes, Diagram, Plot, Dataset, Evidence, FigurePanels, FigureLinks,
    CanvasLayout, Interactions, WebSource, NativeRoundtrip, RenderSvg, RenderPdf,
    RenderPng, HitTest, TextSelection,
    /// v1.2: corner radius, opacity, shadows, gradients, text and stroke extras.
    Effects,
    /// v1.2: NodeKind::Path and icons.
    VectorPaths,
    /// v1.2: LayoutSpec mode "grid" and the new LayoutSpec fields.
    GridLayout,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeatureSupport { pub read: Support, pub render: Support, pub edit: Support, pub preserve: Support, pub write: Support, pub reason: String }
pub type CapabilityReport = BTreeMap<Feature, FeatureSupport>;
/// String-keyed capabilities that can be added without extending the persisted [`Feature`] map.
pub type CapabilityExtensions = BTreeMap<String, FeatureSupport>;
/// Stable key in [`CapabilityExtensions`] for Canvas text lists.
pub const CAPABILITY_EXTENSION_LISTS: &str = "lists";
/// Stable key in [`CapabilityExtensions`] for local Canvas design tokens.
pub const CAPABILITY_EXTENSION_DESIGN_TOKENS: &str = "design_tokens";
/// Stable key in [`CapabilityExtensions`] for local Canvas component instances.
pub const CAPABILITY_EXTENSION_COMPONENTS: &str = "components";
/// Stable key in [`CapabilityExtensions`] for page-local Canvas board titles.
pub const CAPABILITY_EXTENSION_BOARD_TITLES: &str = "board_titles";
/// Stable key in [`CapabilityExtensions`] for Canvas page sections.
pub const CAPABILITY_EXTENSION_PAGE_SECTIONS: &str = "page_sections";
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Diagnostic {
    pub code: String, pub message: String, pub node_id: Option<Id>, pub blocking: bool,
    /// P1: the measured values behind the message (e.g. TOUCH_TARGET `{w, h, min}`, CONTRAST
    /// `{ratio, min}`, CLIPPED `{text, box}` in EMU, CHILD_OUTSIDE_PARENT `{node, parent}`), so a
    /// refusal can be explained with numbers. Empty and absent for every existing diagnostic.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub params: BTreeMap<String, Value>,
}
impl Diagnostic {
    /// Adds one measured value: `blocking(..).with_param("w", 40).with_param("min", 44)`.
    pub fn with_param(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AssetRef { pub sha256: String, pub mime: String, pub bytes: u64 }
pub trait AssetStore: Send + Sync {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef>;
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>>;
    fn lookup(&self, hash: &str) -> DltResult<AssetRef>;
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NativeSource {
    pub asset: AssetRef,
    #[serde(default)] pub mappings: BTreeMap<Id, Value>,
    #[serde(default)] pub preserved: BTreeMap<String, Value>,
    #[serde(default)] pub preservation: PreservationManifest,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct PreservationManifest {
    /// ZIP part / OLE stream names; hashes are of decoded payloads, not archive bytes.
    pub parts: BTreeMap<String, PartFingerprint>,
    pub opaque_regions: Vec<OpaqueRegion>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PartFingerprint { pub sha256: String, pub content_type: Option<String>, pub immutable: bool }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OpaqueRegion { pub part: String, pub anchor: String, pub sha256: String }
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct PreservationVerification { pub checked_parts: u32, pub checked_regions: u32, pub diagnostics: Vec<Diagnostic> }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesignSystemRef { pub artifact_id: Id, pub revision: Revision }

fn bool_is_false(value: &bool) -> bool { !*value }

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    pub schema_version: u32, pub id: Id, pub kind: ArtifactKind, pub revision: Revision,
    pub title: String, pub engine_id: String, pub origin: String,
    pub body: ArtifactBody,
    #[serde(default)] pub native: Option<NativeSource>,
    #[serde(default)] pub capabilities: CapabilityReport,
    #[serde(default)] pub figure_links: Vec<FigureLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub design_system: Option<DesignSystemRef>,
    #[serde(default, skip_serializing_if = "bool_is_false")] pub publishes_design_system: bool,
    #[serde(default)] pub diagnostics: Vec<Diagnostic>,
}
/// The `NativeSource::preserved` keys that [`Artifact::public_view`] keeps. The desktop window refreshes its artifact only from
/// `artifact.inspect`, so a key the window reads has to survive that answer. The rest of `native` stays hidden: raw package
/// parts, mappings and password-bearing state can be large, and the window does not read them. Each key has a reader in the window:
/// - `WORKBOOK_CALC_KEY`: calculation mode, manual-recalculation flag, and calculation completion flags.
/// - `WORKBOOK_NAMES_KEY`: the defined names (이름 관리자, 이름 편집 and the reference trace); one small object per name.
/// - `DOCX_TRACK_REVISIONS_KEY`: whether the Word document tracks changes (검토 > 변경 내용 추적).
/// - `DOCX_COMMENTS_KEY`: the Word document's comments (검토 > 메모); one small object per comment.
/// - `DOCX_REVISION_COUNT_KEY`: how many tracked changes the Word document holds (검토 > 변경 내용 > 모두 적용/모두 거절).
/// - `DOCX_REVISIONS_KEY`: the Word document's tracked changes (검토 > 변경 내용 > 적용/적용 안 함/이전/다음); one small object per change.
/// - `DOCX_FIELDS_KEY`: where the results of Word's own fields are in each paragraph (Backspace and Delete at a field's edge).
/// - `DOCX_BOOKMARKS_KEY`: the Word document's bookmarks (참조 > 상호 참조); one small object per bookmark.
/// - `DOCX_TEXT_BOXES_KEY`: the text boxes whose text the window edits; one small object per box.
/// - `DOCX_ENDNOTES_SECTION_END_KEY`: whether the endnotes go at the end of each section (참조 > 각주 > 미주 위치).
/// - `HWPX_FLOATS_KEY`: where the floating tables and pictures of the HWPX document stand (keys and selections around them); one small
///   entry per object.
pub const PUBLIC_NATIVE_KEYS: [&str; 11] = [
    WORKBOOK_CALC_KEY,
    WORKBOOK_NAMES_KEY,
    DOCX_TRACK_REVISIONS_KEY,
    DOCX_COMMENTS_KEY,
    DOCX_REVISION_COUNT_KEY,
    DOCX_REVISIONS_KEY,
    DOCX_FIELDS_KEY,
    DOCX_BOOKMARKS_KEY,
    DOCX_TEXT_BOXES_KEY,
    DOCX_ENDNOTES_SECTION_END_KEY,
    HWPX_FLOATS_KEY,
];

impl NativeSource {
    /// The part of `native` that `public_view` keeps: the asset reference (the window parses the artifact back into this struct,
    /// and `asset` is required), the [`PUBLIC_NATIVE_KEYS`] entries with password text redacted, and no mappings or preservation
    /// manifest. None when no listed key is present.
    fn public_part(&self) -> Option<Self> {
        let preserved: BTreeMap<String, Value> = PUBLIC_NATIVE_KEYS
            .iter()
            .filter_map(|key| {
                let mut value = self.preserved.get(*key)?.clone();
                office_password::redact_passwords(&mut value);
                Some(((*key).to_owned(), value))
            })
            .collect();
        (!preserved.is_empty()).then(|| Self { asset: self.asset.clone(), mappings: BTreeMap::new(), preserved, preservation: PreservationManifest::default() })
    }
}

impl Artifact {
    pub fn new(kind: ArtifactKind, title: impl Into<String>, engine_id: impl Into<String>, body: ArtifactBody) -> Self {
        Self { schema_version: SCHEMA_VERSION, id: new_id(), kind, revision: 0, title: title.into(), engine_id: engine_id.into(), origin: "created".into(), body, native: None, capabilities: BTreeMap::new(), figure_links: vec![], design_system: None, publishes_design_system: false, diagnostics: vec![] }
    }
    /// Keep the document's identity and metadata without copying the content being replaced.
    pub fn with_content(&self, body: ArtifactBody, native: Option<NativeSource>, figure_links: Vec<FigureLink>) -> Self {
        Self {
            schema_version: self.schema_version, id: self.id.clone(), kind: self.kind, revision: self.revision,
            title: self.title.clone(), engine_id: self.engine_id.clone(), origin: self.origin.clone(),
            body, native, figure_links, capabilities: self.capabilities.clone(), design_system: self.design_system.clone(),
            publishes_design_system: self.publishes_design_system, diagnostics: self.diagnostics.clone(),
        }
    }

    /// The artifact as `artifact.inspect` answers it: `native` keeps only what `NativeSource::public_part` keeps, see [`PUBLIC_NATIVE_KEYS`].
    pub fn public_view(&self) -> Self {
        self.with_content(self.body.clone(), self.native.as_ref().and_then(NativeSource::public_part), self.figure_links.clone())
    }

    /// Same public fields as [`Self::public_view`] when the caller owns the loaded revision.
    pub fn into_public_view(mut self) -> Self {
        self.native = self.native.as_ref().and_then(NativeSource::public_part);
        self
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSummary {
    pub id: Id, pub kind: ArtifactKind, pub title: String, pub revision: Revision, pub engine_id: String, pub dirty: bool,
    /// P1 (home list): when the current revision was committed, Unix milliseconds. Filled by
    /// `workspace.list`; None in create/open results and for revisions committed before P1.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub modified_at_ms: Option<u64>,
    /// P1 (home avatars): the artifact's queued, running or validating jobs, oldest first. Filled
    /// by `workspace.list`; empty in create/open results.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub active_jobs: Vec<ActiveJob>,
}
/// One active job of an artifact (`ArtifactSummary.active_jobs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActiveJob {
    pub job_id: Id,
    pub runtime: String,
    /// MCP client of the current attempt, once its connection reported it (job.set_client).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub client_name: Option<String>,
    /// queued, running or validating.
    pub state: JobStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "document", rename_all = "snake_case")]
pub enum ArtifactBody { Canvas(CanvasDocument), WebCode(WebDocument), Slides(SlideDocument), Flow(FlowDocument), Figure(FigureDocument), Workbook(Vec<Worksheet>) }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Worksheet {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub sheet_kind: Option<String>,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub very_hidden: bool,
    pub rows: u32,
    pub columns: u32,
    pub cells: BTreeMap<String, WorkbookCell>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub notes: BTreeMap<String, WorkbookNote>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub threads: BTreeMap<String, WorkbookThread>,
    #[serde(default)] pub merges: Vec<String>,
    #[serde(default)] pub column_widths: Vec<WorkbookColumnWidth>,
    #[serde(default)] pub row_heights: BTreeMap<String, f64>,
    #[serde(default)] pub frozen_panes: Option<WorkbookFrozenPanes>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub default_column_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub default_row_height: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")] pub hidden_rows: BTreeSet<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub auto_filter: Option<WorkbookAutoFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub normal_font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub normal_font_size: Option<f64>,
    /// Print settings (X5-E). `None` = the file has no print settings; the sheet prints with [`PageSetup::default`].
    #[serde(default, skip_serializing_if = "Option::is_none")] pub page_setup: Option<WorkbookPageSetup>,
    /// Conditional formats of the sheet (X5-E), in file order. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub conditional_formats: Vec<WorkbookConditionalFormat>,
    /// Data validation of the sheet (X5-C), in file order. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub data_validations: Vec<WorkbookDataValidation>,
    /// Excel tables (ListObjects) of the sheet (X5-E), in file order. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub tables: Vec<WorkbookTable>,
    /// Drawings of the sheet (X5-E): pictures, shapes, lines and chart frames anchored to cells, in file order. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub drawings: Vec<WorkbookDrawing>,
    /// Pivot tables whose body sits on this sheet (X5-F), in file order. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub pivot_tables: Vec<WorkbookPivotTable>,
    /// Sheet view (X5-G): gridlines and row and column headings (`showGridLines`, `showRowColHeaders`; absent = shown), the zoom
    /// in percent (`zoomScale`; absent = 100), and the window split (`pane` with state split; absent = none).
    #[serde(default = "sheet_view_shown", skip_serializing_if = "sheet_view_on")] pub show_grid_lines: bool,
    #[serde(default = "sheet_view_shown", skip_serializing_if = "sheet_view_on")] pub show_headers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub zoom_scale: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub split_panes: Option<WorkbookSplitPanes>,
    /// Cell styles of the workbook (X5-G), the built-in ones first, in the order of the 스타일 gallery. The same list on every sheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub cell_styles: Vec<WorkbookCellStyle>,
    /// The ignored errors of the sheet (오류 무시, Excel's `ignoredErrors`). Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub ignored_errors: Vec<WorkbookIgnoredError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookNote { pub author: String, pub text: String, pub visible: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookThread { pub resolved: bool, pub messages: Vec<WorkbookThreadMessage> }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookThreadMessage { pub id: String, pub author: String, pub text: String, pub timestamp: Option<String> }

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkbookThreadChange {
    Create { author: String, text: String },
    Reply { author: String, text: String },
    Edit { id: String, text: String },
    Delete { id: String },
    Resolve { resolved: bool },
}

/// Default of the sheet view flags: gridlines and headings are shown unless the file hides them.
pub fn sheet_view_shown() -> bool { true }

/// Skips a sheet view flag while it is on (the default), so a worksheet that does not hide them keeps its JSON shape.
pub fn sheet_view_on(value: &bool) -> bool { *value }

/// A position in a worksheet (X5-E drawings): a zero-based column and row, with offsets into that cell in EMU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookAnchor {
    pub col: u32,
    #[serde(default)] pub col_off: i64,
    pub row: u32,
    #[serde(default)] pub row_off: i64,
}

/// A drawing of a worksheet (X5-E): what it shows and where it is anchored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookDrawing {
    /// The object's name in the file (`cNvPr/@name`). Empty when it has none.
    #[serde(default, skip_serializing_if = "String::is_empty")] pub name: String,
    pub from: WorkbookAnchor,
    /// The far corner of a two-cell anchor. None for a one-cell anchor, which has `size_emu` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub to: Option<WorkbookAnchor>,
    /// Width and height in EMU of a one-cell anchor. Zero for a two-cell anchor.
    #[serde(default)] pub size_emu: (i64, i64),
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub flip_h: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub flip_v: bool,
    pub kind: WorkbookDrawingKind,
}

/// What a drawing shows (X5-E). Pictures, preset shapes, lines and chart frames are drawn; the other kinds are gaps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkbookDrawingKind {
    /// A picture. `media` is its package part (`xl/media/image1.png`). `crop` is the cut from the left, top, right and bottom
    /// as fractions of the source picture.
    Picture { media: String, #[serde(default)] crop: [f64; 4] },
    /// A preset shape (`rect`, `roundRect`, `ellipse`, `line`, ...). Colours are `#RRGGBB`; `None` is no fill or no outline.
    Shape {
        preset: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] fill: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] line: Option<String>,
        #[serde(default)] line_width_emu: i64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] arrow_end: bool,
        /// One entry per paragraph.
        #[serde(default, skip_serializing_if = "Vec::is_empty")] text: Vec<String>,
        #[serde(default)] text_size_pt: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")] text_color: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] bold: bool,
        /// `l`, `ctr` or `r`.
        #[serde(default)] align: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] anchor_middle: bool,
    },
    /// A chart frame: its title, the cached picture (`media`) when the file carries one, its chart part (`part`), and its spec
    /// (`spec`) when the workbook reads the chart (X5-F); None when it does not.
    Chart {
        #[serde(default)] title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] media: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")] part: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] spec: Option<WorkbookChartSpec>,
    },
    /// An object the renderer does not draw (group, SmartArt, OLE object, table frame, ...). `what` names it.
    Unsupported { what: String },
}

/// A chart type the workbook inserts and edits (X5-F). `ColumnStacked` and `BarStacked` put the series of a category on one
/// another; `AreaStacked` stacks the areas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookChartType { ColumnClustered, ColumnStacked, BarClustered, BarStacked, Line, Area, AreaStacked, Pie, Doughnut, Scatter }

/// One series of a chart (X5-F): its values, its x values (scatter), its name and its colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookChartSeries {
    /// The name from a cell (`Sheet1!$B$1`) when the series takes it from the sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub name_ref: Option<String>,
    /// The name typed in the chart; used when there is no `name_ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub name: Option<String>,
    /// The values as a sheet range, e.g. `Sheet1!$B$2:$B$7`.
    pub values: String,
    /// The x values of a scatter series, as a sheet range. None: the x values are the positions 1, 2, 3, ...
    #[serde(default, skip_serializing_if = "Option::is_none")] pub x_values: Option<String>,
    /// The fill of columns, areas and the line colour of lines and scatter points, as `#RRGGBB`. None: the theme colour for the
    /// series' position.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub color: Option<String>,
    /// The type of this series in a combination chart (X10): `column_clustered`, `line` or `area` on the chart's one pair of
    /// axes. None: the chart's `chart_type`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub chart_type: Option<WorkbookChartType>,
}

/// A chart of a worksheet (X5-F): its type, data, titles, legend and data labels. Editing a chart rewrites its chart part from
/// this spec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookChartSpec {
    pub chart_type: WorkbookChartType,
    pub series: Vec<WorkbookChartSeries>,
    /// The category labels as a sheet range. None: the categories are 1, 2, 3, ...
    #[serde(default, skip_serializing_if = "Option::is_none")] pub categories: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub title: Option<String>,
    /// The title of the horizontal axis (the category axis of a column chart).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub x_axis_title: Option<String>,
    /// The title of the vertical axis.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub y_axis_title: Option<String>,
    /// Legend position: `b`, `t`, `l`, `r` or `tr`. None: no legend.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub legend: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub data_labels: bool,
}

/// An Excel table of a sheet (X5-E): its range, header and totals rows, and its table style.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookTable {
    pub name: String,
    /// A1 range including the header and totals rows, e.g. `A1:C4`.
    pub range: String,
    /// The first row of the range is the header row.
    #[serde(default)] pub header_row: bool,
    /// The last row of the range is the totals row.
    #[serde(default)] pub totals_row: bool,
    /// Built-in table style name, e.g. `TableStyleMedium2`. Empty = no style.
    #[serde(default)] pub style: String,
    #[serde(default)] pub show_first_column: bool,
    #[serde(default)] pub show_last_column: bool,
    #[serde(default)] pub show_row_stripes: bool,
    #[serde(default)] pub show_column_stripes: bool,
    /// Column names in order (X5-G). Empty when the file has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub columns: Vec<String>,
    /// Totals of the columns in order, as SUBTOTAL functions (X5-G). Empty when the totals row is hidden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub totals: Vec<TableTotal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookColumnWidth { pub min: u32, pub max: u32, pub width: f64, #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub hidden: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookFrozenPanes { pub x_split: f64, pub y_split: f64, pub top_left_cell: Option<String>, pub active_pane: Option<String>, /// `sheetView/@topLeftCell`: the first visible cell the frozen rows and columns start from.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub view_top_left_cell: Option<String> }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookAutoFilter { pub range: String, #[serde(default)] pub columns: Vec<WorkbookFilterColumn> }

/// `criteria` is absent when the file's filter cannot be expressed as a [`FilterCriteria`] (for example a colour filter).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookFilterColumn { pub column: u32, #[serde(default, skip_serializing_if = "Option::is_none")] pub criteria: Option<FilterCriteria> }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookCell {
    pub input: String,
    pub display: String,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<String>,
    pub fill: Option<String>,
    #[serde(default)] pub number_format: String,
    #[serde(default)] pub font_family: String,
    #[serde(default)] pub font_size: f64,
    #[serde(default)] pub underline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub underline_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub value_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub numeric_value: Option<f64>,
    #[serde(default)] pub strikethrough: bool,
    #[serde(default)] pub align: String,
    #[serde(default)] pub vertical_align: String,
    #[serde(default)] pub wrap: bool,
    /// Indent level of the cell alignment (X5-E); 0 = none, each level moves the text right. Left out of JSON when 0.
    #[serde(default, skip_serializing_if = "is_zero_u32")] pub indent: u32,
    /// Excel's `textRotation` (X5-E): 0 = horizontal, 1 to 90 turns the text up, 91 to 180 turns it down (degrees + 90),
    /// 255 = stacked. Left out of JSON when 0.
    #[serde(default, skip_serializing_if = "is_zero_u16")] pub text_rotation: u16,
    #[serde(default)] pub border: serde_json::Value,
    /// The cell is unlocked (Excel's Locked = False: `protection locked="0"` of its style). Left out of JSON when locked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub unlocked: bool,
}

/// A missing field takes its `Style::default()` value (v1.2: partial styles are accepted). The
/// v1.2 fields are unset by default and then not serialized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Style {
    pub font_family: String, pub font_size: i64, pub color: String, pub fill: String,
    /// The East Asian face (DOCX `w:eastAsia`). Hangul and CJK glyphs use it first when it is installed. None = the renderer's own chain.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub east_asia_family: Option<String>,
    pub stroke: String, pub stroke_width: i64, pub bold: bool, pub italic: bool,
    pub align: String,
    /// EMU, all four corners. None = engine default (rounded shapes: 10% of min(w, h)).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub corner_radius: Option<i64>,
    /// 0..=1000, multiplies every paint (fill, stroke, text, image, shadow color).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub opacity_milli: Option<u32>,
    /// v1.2: at most one, outer shadows only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub shadows: Vec<Shadow>,
    /// Painted instead of `fill`. Not for Text, Line or Image.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub gradient: Option<Gradient>,
    /// Multiple of the font size × 1000. None = font metrics.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub line_height_milli: Option<u32>,
    /// EMU added after every grapheme (as in CSS).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub letter_spacing: Option<i64>,
    /// Horizontal glyph scale × 1000 (500..=2000).
    #[serde(default, skip_serializing_if = "normal_char_scale")] pub char_scale_x_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "normal_rel_size")] pub char_rel_size_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "normal_offset")] pub char_offset_percent: Option<i8>,
    /// Inside the text box.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub vertical_align: Option<VerticalAlign>,
    /// 100..=900; when set it wins over `bold`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_dash: Option<StrokeDash>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_cap: Option<StrokeCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_join: Option<StrokeJoin>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub underline: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub strikethrough: Option<bool>,
    /// Superscript or subscript. Unset = on the baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub baseline: Option<TextBaseline>,
    /// DOCX `w:position`: the run's raise above the baseline in EMU (negative lowers). Word grows the line by it. Zero is left out of JSON.
    #[serde(default, skip_serializing_if = "is_zero_i64")] pub position: i64,
    /// Line marker at `from`. Unset = no start marker.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_start: Option<LineEnd>,
    /// Line marker at `to`. Unset = legacy `Primitive::Line.arrow` behavior, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_end: Option<LineEnd>,
    /// The kerning and ligatures a format sets for its text (DOCX `w:kern` and `w14:ligatures`). None = the renderer's default
    /// shaping (OpenType kerning, standard ligatures and contextual alternates).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub shaping: Option<TextShaping>,
}

/// The kerning and ligatures of a text run as Word sets them (docs/office/word-kern-model.md): pair kerning from the font's legacy
/// `kern` table from a font size on (OpenType GPOS kerning is not used) and the OpenType ligature features `w14:ligatures` turns on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TextShaping {
    /// The smallest font size, in EMU, kerned with the font's `kern` table pairs. None = no kerning.
    #[serde(skip_serializing_if = "Option::is_none")] pub kern_from: Option<i64>,
    /// `liga` and `clig`.
    #[serde(skip_serializing_if = "bool_is_false")] pub standard_ligatures: bool,
    /// `calt`.
    #[serde(skip_serializing_if = "bool_is_false")] pub contextual_alternates: bool,
    /// `hlig`.
    #[serde(skip_serializing_if = "bool_is_false")] pub historical_ligatures: bool,
    /// `dlig`.
    #[serde(skip_serializing_if = "bool_is_false")] pub discretional_ligatures: bool,
    /// EMU added after every character (DOCX `w:spacing`; negative narrows), as `Style::letter_spacing` adds it, which it stands in for
    /// when that is unset.
    #[serde(skip_serializing_if = "is_zero_i64")] pub spacing: i64,
    /// HWP/HWPX 자간 by language class (Hangul, Latin, Hanja, Japanese, other, symbol, user; percent). Each grapheme gets its
    /// class's percent of its own advance, after the advance is measured (docs/office/hangul-character-shape-model.md §자간).
    /// It takes the place of `letter_spacing` for the graphemes of the run; `letter_spacing` stays the run's stored value.
    #[serde(skip_serializing_if = "Option::is_none")] pub char_spacing_percent: Option<[i64; 7]>,
    /// Space between East Asian text (Hangul, Han, kana) and Latin letters next to it, either way (DOCX `w:autoSpaceDE`): after the
    /// left character, half the average character width of its font (docs/office/word-autospace-model.md §1).
    #[serde(skip_serializing_if = "bool_is_false")] pub east_asian_letter_spacing: bool,
    /// The same space between East Asian text and ASCII digits (DOCX `w:autoSpaceDN`).
    #[serde(skip_serializing_if = "bool_is_false")] pub east_asian_digit_spacing: bool,
    /// Word's font substitutes (DOCX): a font that is not installed, and the characters a font lacks, are drawn in Batang (Hangul,
    /// Han, kana), Cambria (Latin, Greek, Cyrillic), Leelawadee UI (Thai), Nirmala UI (Devanagari) or Segoe UI Symbol and Emoji
    /// (symbols) before the renderer's own fallbacks (docs/office/word-font-model.md §4.2, §4.3).
    #[serde(skip_serializing_if = "bool_is_false")] pub word_fonts: bool,
    /// Word's balanced single-byte width (DOCX `w:compat/w:balanceSingleByteDoubleByteWidth`, docs/office/word-balance-model.md): a
    /// run of spaces (U+0020) next to East Asian text is half the font size wide per space, and the space between a Latin letter
    /// and the East Asian text after it is a quarter of the font size.
    #[serde(default, skip_serializing_if = "bool_is_false")] pub balanced_spaces: bool,
}
impl TextShaping {
    /// Whether text of `font_size` EMU is kerned.
    pub fn kerns(&self, font_size: i64) -> bool { self.kern_from.is_some_and(|from| font_size >= from) }
}
impl Default for Style {
    fn default() -> Self {
        Self {
            font_family: "Pretendard".into(), east_asia_family: None, font_size: 12 * EMU_PER_PT, color: "#20252D".into(), fill: "#FFFFFF".into(), stroke: "#566479".into(), stroke_width: EMU_PER_PT, bold: false, italic: false, align: "left".into(),
            corner_radius: None, opacity_milli: None, shadows: Vec::new(), gradient: None, line_height_milli: None, letter_spacing: None, vertical_align: None,
            font_weight: None, stroke_dash: None, stroke_cap: None, stroke_join: None, underline: None, strikethrough: None, baseline: None, position: 0,
            stroke_start: None, stroke_end: None, shaping: None, char_scale_x_milli: None, char_rel_size_percent: None, char_offset_percent: None,
        }
    }
}
fn normal_rel_size(size: &Option<u8>) -> bool { matches!(size, None | Some(100)) }
fn normal_offset(offset: &Option<i8>) -> bool { matches!(offset, None | Some(0)) }
fn normal_char_scale(scale: &Option<u32>) -> bool { matches!(scale, None | Some(1000)) }

impl Style {
    /// The v1.2 fields that carry a value. LetterSpacing covers Hangul metrics, as in StylePatch::set_fields.
    pub fn non_default_v12_fields(&self) -> BTreeSet<StyleField> {
        use StyleField as F;
        [
            (F::CornerRadius, self.corner_radius.is_some()), (F::Opacity, self.opacity_milli.is_some()), (F::Shadows, !self.shadows.is_empty()),
            (F::Gradient, self.gradient.is_some()), (F::LineHeight, self.line_height_milli.is_some()), (F::LetterSpacing, self.letter_spacing.is_some() || !normal_char_scale(&self.char_scale_x_milli)
                || !normal_rel_size(&self.char_rel_size_percent) || !normal_offset(&self.char_offset_percent)),
            (F::VerticalAlign, self.vertical_align.is_some()), (F::FontWeight, self.font_weight.is_some()), (F::StrokeDash, self.stroke_dash.is_some()),
            (F::StrokeCap, self.stroke_cap.is_some()), (F::StrokeJoin, self.stroke_join.is_some()), (F::Underline, self.underline.is_some()),
            (F::Strikethrough, self.strikethrough.is_some()), (F::StrokeStart, self.stroke_start.is_some()), (F::StrokeEnd, self.stroke_end.is_some()),
            (F::Baseline, self.baseline.is_some()),
        ]
        .into_iter().filter(|(_, set)| *set).map(|(f, _)| f).collect()
    }
    /// Back to the `Style::default()` value (v1.2 fields: unset).
    fn clear_field(&mut self, field: StyleField) {
        let base = Style::default();
        match field {
            StyleField::FontFamily => self.font_family = base.font_family,
            StyleField::FontSize => self.font_size = base.font_size,
            StyleField::Color => self.color = base.color,
            StyleField::Fill => self.fill = base.fill,
            StyleField::Stroke => self.stroke = base.stroke,
            StyleField::StrokeWidth => self.stroke_width = base.stroke_width,
            StyleField::Bold => self.bold = base.bold,
            StyleField::Italic => self.italic = base.italic,
            StyleField::Align => self.align = base.align,
            StyleField::CornerRadius => self.corner_radius = None,
            StyleField::Opacity => self.opacity_milli = None,
            StyleField::Shadows => self.shadows.clear(),
            StyleField::Gradient => self.gradient = None,
            StyleField::LineHeight => self.line_height_milli = None,
            StyleField::LetterSpacing => self.letter_spacing = None,
            StyleField::VerticalAlign => self.vertical_align = None,
            StyleField::FontWeight => self.font_weight = None,
            StyleField::StrokeDash => self.stroke_dash = None,
            StyleField::StrokeCap => self.stroke_cap = None,
            StyleField::StrokeJoin => self.stroke_join = None,
            StyleField::Underline => self.underline = None,
            StyleField::Strikethrough => self.strikethrough = None,
            StyleField::StrokeStart => self.stroke_start = None,
            StyleField::StrokeEnd => self.stroke_end = None,
            StyleField::Baseline => self.baseline = None,
            StyleField::EastAsiaFamily => self.east_asia_family = None,
        }
    }
}
/// A null (or missing) field means "no change"; `clear` resets fields (applied before the sets).
// In a DOCX run `font_family` is the Latin face (`w:ascii`, `w:hAnsi`, and `w:cs` when the patch sets no East Asian face)
// and `east_asia_family` the face of Hangul and CJK text (`w:eastAsia`): Word's 글꼴 box sets both for a Korean font and
// only the Latin face for a Latin font, so Korean text keeps its face (bugs/docx-font-slots.md).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StylePatch {
    pub font_family: Option<String>, pub font_size: Option<i64>, pub color: Option<String>,
    pub fill: Option<String>, pub stroke: Option<String>, pub stroke_width: Option<i64>,
    pub bold: Option<bool>, pub italic: Option<bool>, pub align: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub corner_radius: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub opacity_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub shadows: Option<Vec<Shadow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub gradient: Option<Gradient>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub line_height_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub letter_spacing: Option<i64>,
    /// Hangul text ranges only. 500..=2000, 1000 resets horizontal scale.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub char_scale_x_milli: Option<u32>,
    /// Hangul 10..=250%, reset 100.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub char_rel_size_percent: Option<u8>,
    /// Hangul -100..=100%, positive down.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub char_offset_percent: Option<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub vertical_align: Option<VerticalAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub font_weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_dash: Option<StrokeDash>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_cap: Option<StrokeCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_join: Option<StrokeJoin>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub underline: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub strikethrough: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub baseline: Option<TextBaseline>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_start: Option<LineEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stroke_end: Option<LineEnd>,
    /// DOCX: Hangul/CJK face; font_family is then Latin only.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub east_asia_family: Option<String>,
    /// Fields reset to their default before the sets. A field may not be set and cleared at once.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")] pub clear: BTreeSet<StyleField>,
}
impl StylePatch {
    /// Clears `clear`, then sets every non-null field. Refuse a patch with [`StylePatch::check`] first.
    pub fn apply(&self, style: &mut Style) {
        for field in &self.clear { style.clear_field(*field); }
        if let Some(v) = &self.font_family { style.font_family.clone_from(v); }
        if let Some(v) = self.font_size { style.font_size = v; }
        if let Some(v) = &self.color { style.color.clone_from(v); }
        if let Some(v) = &self.fill { style.fill.clone_from(v); }
        if let Some(v) = &self.stroke { style.stroke.clone_from(v); }
        if let Some(v) = self.stroke_width { style.stroke_width = v; }
        if let Some(v) = self.bold { style.bold = v; }
        if let Some(v) = self.italic { style.italic = v; }
        if let Some(v) = &self.align { style.align.clone_from(v); }
        if let Some(v) = self.corner_radius { style.corner_radius = Some(v); }
        if let Some(v) = self.opacity_milli { style.opacity_milli = Some(v); }
        if let Some(v) = &self.shadows { style.shadows.clone_from(v); }
        if let Some(v) = &self.gradient { style.gradient = Some(v.clone()); }
        if let Some(v) = self.line_height_milli { style.line_height_milli = Some(v); }
        if let Some(v) = self.letter_spacing { style.letter_spacing = Some(v); }
        if let Some(v) = self.char_scale_x_milli { style.char_scale_x_milli = (v != 1000).then_some(v); }
        if let Some(v) = self.char_rel_size_percent { style.char_rel_size_percent = (v != 100).then_some(v); }
        if let Some(v) = self.char_offset_percent { style.char_offset_percent = (v != 0).then_some(v); }
        if let Some(v) = self.vertical_align { style.vertical_align = Some(v); }
        if let Some(v) = self.font_weight { style.font_weight = Some(v); }
        if let Some(v) = self.stroke_dash { style.stroke_dash = Some(v); }
        if let Some(v) = self.stroke_cap { style.stroke_cap = Some(v); }
        if let Some(v) = self.stroke_join { style.stroke_join = Some(v); }
        if let Some(v) = self.underline { style.underline = Some(v); }
        if let Some(v) = self.strikethrough { style.strikethrough = Some(v); }
        if let Some(v) = self.stroke_start { style.stroke_start = Some(v); }
        if let Some(v) = self.stroke_end { style.stroke_end = Some(v); }
        if let Some(v) = self.baseline { style.baseline = Some(v); }
        if let Some(v) = &self.east_asia_family { style.east_asia_family = Some(v.clone()); }
    }
    fn sets_hangul_metrics(&self) -> bool {
        self.char_scale_x_milli.is_some() || self.char_rel_size_percent.is_some() || self.char_offset_percent.is_some()
    }
    pub fn changes_character_metrics(&self) -> bool {
        self.sets_hangul_metrics() || self.letter_spacing.is_some() || self.clear.contains(&StyleField::LetterSpacing)
    }
    /// The closed v1.2 field set groups Hangul metrics under LetterSpacing.
    /// Word and Slides refuse this group. Only Hangul range edits may set these values.
    pub fn set_fields(&self) -> BTreeSet<StyleField> {
        let mut fields = self.explicit_fields();
        if self.sets_hangul_metrics() { fields.insert(StyleField::LetterSpacing); }
        fields
    }
    fn explicit_fields(&self) -> BTreeSet<StyleField> {
        use StyleField as F;
        [
            (F::FontFamily, self.font_family.is_some()), (F::FontSize, self.font_size.is_some()), (F::Color, self.color.is_some()), (F::Fill, self.fill.is_some()),
            (F::Stroke, self.stroke.is_some()), (F::StrokeWidth, self.stroke_width.is_some()), (F::Bold, self.bold.is_some()), (F::Italic, self.italic.is_some()),
            (F::Align, self.align.is_some()), (F::CornerRadius, self.corner_radius.is_some()), (F::Opacity, self.opacity_milli.is_some()), (F::Shadows, self.shadows.is_some()),
            (F::Gradient, self.gradient.is_some()), (F::LineHeight, self.line_height_milli.is_some()), (F::LetterSpacing, self.letter_spacing.is_some()),
            (F::VerticalAlign, self.vertical_align.is_some()), (F::FontWeight, self.font_weight.is_some()), (F::StrokeDash, self.stroke_dash.is_some()),
            (F::StrokeCap, self.stroke_cap.is_some()), (F::StrokeJoin, self.stroke_join.is_some()), (F::Underline, self.underline.is_some()),
            (F::Strikethrough, self.strikethrough.is_some()), (F::StrokeStart, self.stroke_start.is_some()), (F::StrokeEnd, self.stroke_end.is_some()),
            (F::Baseline, self.baseline.is_some()), (F::EastAsiaFamily, self.east_asia_family.is_some()),
        ]
        .into_iter().filter(|(_, set)| *set).map(|(f, _)| f).collect()
    }
    /// Every field the patch touches: the ones it sets and the ones it clears.
    pub fn fields(&self) -> BTreeSet<StyleField> { self.set_fields().union(&self.clear).copied().collect() }
    /// INVALID_ARGUMENT when a field is both set and cleared. The message names fields by their
    /// JSON key (`fill`, `opacity_milli`), the name a client sends back.
    pub fn check(&self) -> DltResult<()> {
        let both: Vec<&str> = self.explicit_fields().intersection(&self.clear).map(|f| f.name()).collect();
        if both.is_empty() { Ok(()) } else { Err(DltError::invalid(format!("these style fields are both set and cleared: {}", both.join(", ")))) }
    }
}
// Only SetTextStyleRange can carry Hangul metrics. Reject it before node engines can
// silently discard it, including inside a pasted node or component override.
fn non_range_patch<'de, D: serde::Deserializer<'de>>(d: D) -> Result<StylePatch, D::Error> {
    let patch = StylePatch::deserialize(d)?;
    if patch.sets_hangul_metrics() {
        return Err(serde::de::Error::custom("char_scale_x_milli, char_rel_size_percent and char_offset_percent require a Hangul text range"));
    }
    Ok(patch)
}

#[derive(Deserialize)]
#[serde(transparent)]
struct NodePatch(#[serde(deserialize_with = "non_range_patch")] StylePatch);

fn variant_patches<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, StylePatch>, D::Error> {
    Ok(BTreeMap::<String, NodePatch>::deserialize(d)?.into_iter().map(|(key, patch)| (key, patch.0)).collect())
}

fn override_patch<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<StylePatch>, D::Error> {
    Ok(Option::<NodePatch>::deserialize(d)?.map(|p| p.0))
}

/// The fields of [`Style`] by name (`StylePatch::clear`, guards and diagnostics). Each wire name
/// is exactly the Style/StylePatch key it stands for (`opacity_milli`, not `opacity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StyleField {
    FontFamily, FontSize, Color, Fill, Stroke, StrokeWidth, Bold, Italic, Align,
    CornerRadius,
    #[serde(rename = "opacity_milli")] Opacity,
    Shadows, Gradient,
    #[serde(rename = "line_height_milli")] LineHeight,
    LetterSpacing, VerticalAlign,
    FontWeight, StrokeDash, StrokeCap, StrokeJoin, Underline, Strikethrough, StrokeStart, StrokeEnd,
    Baseline, EastAsiaFamily,
}
impl StyleField {
    /// Added in v1.2 (everything after `Align`).
    pub fn is_v12(self) -> bool { !matches!(self, Self::FontFamily | Self::FontSize | Self::Color | Self::Fill | Self::Stroke | Self::StrokeWidth | Self::Bold | Self::Italic | Self::Align) }
    /// The JSON name, equal to the Style/StylePatch key (`fill`, `opacity_milli`). Use this (or
    /// `Display`), not `Debug`, in messages: clients resend the name they read.
    pub fn name(self) -> &'static str {
        match self {
            Self::FontFamily => "font_family", Self::FontSize => "font_size", Self::Color => "color", Self::Fill => "fill", Self::Stroke => "stroke",
            Self::StrokeWidth => "stroke_width", Self::Bold => "bold", Self::Italic => "italic", Self::Align => "align", Self::CornerRadius => "corner_radius",
            Self::Opacity => "opacity_milli", Self::Shadows => "shadows", Self::Gradient => "gradient", Self::LineHeight => "line_height_milli",
            Self::LetterSpacing => "letter_spacing", Self::VerticalAlign => "vertical_align", Self::FontWeight => "font_weight", Self::StrokeDash => "stroke_dash",
            Self::StrokeCap => "stroke_cap", Self::StrokeJoin => "stroke_join", Self::Underline => "underline", Self::Strikethrough => "strikethrough",
            Self::StrokeStart => "stroke_start", Self::StrokeEnd => "stroke_end", Self::Baseline => "baseline",
            Self::EastAsiaFamily => "east_asia_family",
        }
    }
}
impl std::fmt::Display for StyleField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.name()) }
}
/// CSS outer box shadow. `blur` >= 0; `color` is #RRGGBB or #RRGGBBAA. `x` and `y` are the offset in EMU.
/// A shadow read from a file in a direction other than the four axes also carries that direction and distance, so the
/// writer gives them back exactly: `direction_60000ths` in [0, 21600000) (clockwise from the x axis, OOXML `dir`) and
/// `distance_emu` >= 0 (OOXML `dist`). Both are absent on older documents and on axis offsets, which need no angle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Shadow {
    pub x: i64,
    pub y: i64,
    pub blur: i64,
    pub spread: i64,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction_60000ths: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_emu: Option<i64>,
}
/// Linear gradient. `angle_millideg` follows CSS (0 = bottom to top, clockwise), in [0, 360000).
/// v1.2: exactly two opaque stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Gradient { pub angle_millideg: i32, pub stops: Vec<GradientStop> }
/// `pos_milli` in 0..=1000.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GradientStop { pub pos_milli: u32, pub color: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlign { Top, Middle, Bottom }
/// Superscript or subscript placement of a run (`Style.baseline`, `StylePatch.baseline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextBaseline { Superscript, Subscript }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeDash { Solid, Dashed, Dotted }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeCap { Butt, Round, Square }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeJoin { Miter, Round, Bevel }
/// Marker drawn at a line endpoint. `Open` draws two unfilled arms; `Filled` draws a filled triangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineEnd { Open, Filled }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Text, Rectangle, Ellipse, Line, Image, Group,
    /// Canvas video; the source is in `Node.asset` and its first-frame PNG is in `ext.video_poster_asset`.
    Video,
    /// v1.2: vector path in `ext.path`.
    Path,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Node {
    pub id: Id, pub kind: NodeKind, pub bounds: Rect,
    #[serde(default)] pub text: String,
    #[serde(default)] pub style: Style,
    #[serde(default)] pub asset: Option<AssetRef>,
    #[serde(default)] pub children: Vec<Node>,
    #[serde(default)] pub layout: Option<LayoutSpec>,
    #[serde(default)] pub interactions: Vec<Interaction>,
    #[serde(default, deserialize_with = "variant_patches")] pub variants: BTreeMap<String, StylePatch>,
    /// v1.2 fields, flattened into the node object and omitted while unset (last, so v1.1 bytes stay).
    #[serde(flatten, default)] pub ext: NodeExt,
}
/// Instance-specific values retained when a component page is refreshed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub text: Option<String>,
    #[serde(default, deserialize_with = "override_patch", skip_serializing_if = "Option::is_none")] pub style: Option<StylePatch>,
    /// `Some(true)` when a repeat row's condition hides this node (D21). The copy is hidden when the source or this is.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub hidden: Option<bool>,
}

/// Canvas component source and instance-specific overrides for one Group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceRef {
    pub component_page_id: Id,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub overrides: BTreeMap<Id, NodeOverride>,
}

/// Canvas node extension fields. Each is omitted from JSON while unset; engines refuse values they do not support.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NodeExt {
    /// NodeKind::Path only.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub path: Option<PathSpec>,
    /// Where an icon Path came from.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub icon: Option<IconRef>,
    /// NodeKind::Image.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub image_fit: Option<ImageFit>,
    /// Non-destructive crop in source-image pixels; `None` shows the full image.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub image_crop_pixel_rect: Option<PixelRect>,
    /// NodeKind::Video only. Automatically extracted first-frame poster as a PNG asset.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub video_poster_asset: Option<AssetRef>,
    /// Alternative text.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub alt: Option<String>,
    /// Layer name.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub locked: Option<bool>,
    /// Canvas NodeKind::Text only. Each hard paragraph is one list item.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub list: Option<TextListKind>,
    /// Canvas Group instance metadata; derived child nodes remain ordinary materialized nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub instance: Option<InstanceRef>,
    /// Canvas table metadata on a Group. Its rows reference ordinary Rectangle cell children.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub table: Option<CanvasTable>,
    /// Canvas repeat group (D21): an empty Group expanded into one component instance per data row of a table.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub repeat: Option<RepeatSpec>,
    /// Canvas show condition (D21) on a Group inside a repeat component source, decided per data row.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub condition: Option<ShowCondition>,
    /// Figure Diagram NodeKind::Text only: `Node.text` is a math source in this syntax (`figure_math::parse`).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub math: Option<MathSyntax>,
    /// Clockwise rotation in millidegrees (degrees × 1000) about the node centre. Unset = no rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub rotation_millidegrees: Option<i32>,
    /// Mirrored left to right about the node centre. `false` is left out of JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub flip_h: bool,
    /// Mirrored top to bottom about the node centre. `false` is left out of JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub flip_v: bool,
}
/// Syntax of a math node's source text. `tex_subset`: the TeX subset that `figure_math::parse` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MathSyntax { TexSubset }
impl NodeExt {
    /// Names of the fields that carry a value (engines that do not support them refuse these).
    pub fn set_fields(&self) -> Vec<&'static str> {
        [
            ("path", self.path.is_some()), ("icon", self.icon.is_some()), ("image_fit", self.image_fit.is_some()),
            ("image_crop_pixel_rect", self.image_crop_pixel_rect.is_some()), ("video_poster_asset", self.video_poster_asset.is_some()),
            ("alt", self.alt.is_some()),
            ("name", self.name.is_some()), ("hidden", self.hidden.is_some()), ("locked", self.locked.is_some()), ("list", self.list.is_some()),
            ("instance", self.instance.is_some()),
            ("table", self.table.is_some()),
            ("repeat", self.repeat.is_some()),
            ("condition", self.condition.is_some()),
            ("math", self.math.is_some()),
            ("rotation_millidegrees", self.rotation_millidegrees.is_some()), ("flip_h", self.flip_h), ("flip_v", self.flip_v),
        ]
        .into_iter().filter(|(_, set)| *set).map(|(name, _)| name).collect()
    }
}
/// The data table, the component page, and the text bindings of a repeat group (D21, limits in `repeat_groups`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepeatSpec {
    /// The Canvas table (`NodeExt.table`) whose data rows are repeated; its header row is not a data row.
    pub table_id: Id,
    /// The component page instantiated once per data row.
    pub component_page_id: Id,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub bindings: Vec<RepeatBinding>,
}
/// A text node of the component that shows one column of the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepeatBinding {
    pub source_node_id: Id,
    /// Column index, counted from 0.
    pub column: u32,
}
/// Shows a Group only for the rows whose column value passes `op`. Values are compared as plain strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowCondition {
    /// Column index, counted from 0.
    pub column: u32,
    pub op: ConditionOp,
    /// The value `equals` and `not_equals` compare with.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub value: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOp { Equals, NotEquals, IsEmpty, IsNotEmpty }
/// Vector geometry. `view_box` and every command coordinate are SVG user units × 1000 (integers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PathSpec { pub view_box: Rect, pub fill_rule: FillRule, pub commands: Vec<PathCommand> }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PathCommand {
    MoveTo { x: i64, y: i64 },
    LineTo { x: i64, y: i64 },
    CubicTo { x1: i64, y1: i64, x2: i64, y2: i64, x: i64, y: i64 },
    Close,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillRule { #[default] Nonzero, Evenodd }
/// Source of an icon placed as a Path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IconRef { pub set: String, pub name: String, pub version: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit { Fill, Contain, Cover }
/// List marker style for a Canvas text node. Each hard paragraph in the node becomes an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextListKind { Bullet, Numbered }
/// Semantic Canvas table metadata. Cells remain ordinary rectangle nodes so text, borders, selection, and layout
/// continue to use the standard node operations. Missing column weights mean equal-width tracks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasTable {
    pub rows: Vec<CanvasTableRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub header_row_id: Option<Id>,
    /// Positive relative EMU weights, one per column; omitted weights preserve legacy equal-width bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(inner(range(min = 1))) ]
    pub column_widths: Option<Vec<u32>>,
    /// Merged cell extents keyed by anchor cell ID; an omitted map means no merged cells.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_spans: BTreeMap<Id, CanvasTableSpan>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasTableSpan {
    #[schemars(range(min = 1))] pub row_span: u32,
    #[schemars(range(min = 1))] pub column_span: u32,
}
/// A row's ordered cell node IDs. Every row in a CanvasTable has the same number of cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasTableRow { pub id: Id, pub cell_ids: Vec<Id> }

/// A page used as a Canvas component source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageRole { Component }
/// Which header or footer of a DOCX section (`w:headerReference` or `w:footerReference` type): the default, the first-page
/// (`w:titlePg`) or the even-page (`w:evenAndOddHeaders`) one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StoryKind { Default, First, Even }
/// Whether a DOCX story is a header or a footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StoryPart { Header, Footer }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Page {
    pub id: Id, pub size: Size, pub nodes: Vec<Node>, #[serde(default)] pub notes: String,
    /// v1.2: artboard title / page list name.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub name: Option<String>,
    /// P3: component pages are sources and are omitted from default exports.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub role: Option<PageRole>,
}
/// The active local Canvas token mode. Missing `CanvasDocument.token_mode` means `Light`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TokenMode { Light, Dark }

/// A local token's two concrete values. Tokens apply concrete values to the ordinary style or layout fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TokenValues {
    Color { light: String, dark: String },
    FontFamily { light: String, dark: String },
    FontSize { light: i64, dark: i64 },
    Spacing { light: i64, dark: i64 },
    Radius { light: i64, dark: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenDef { pub name: String, pub values: TokenValues }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource { Local, Shared }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenRef { pub source: TokenSource, pub token_id: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaddingSide { Top, Right, Bottom, Left }

/// Typed paths prevent a binding from being attached to an unrelated style or layout field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BindTarget {
    StyleColor,
    StyleFill,
    StyleStroke,
    StyleFontFamily,
    StyleFontSize,
    StyleCornerRadius,
    LayoutGap,
    LayoutRowGap,
    LayoutPadding,
    LayoutPaddingSide { side: PaddingSide },
    BreakpointGap { min_width_css_px: u32 },
    BreakpointPadding { min_width_css_px: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenBinding { pub node_id: Id, pub target: BindTarget, pub token: TokenRef }

/// The kind of a board-only annotation anchored to one Canvas page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBoardMemoKind {
    #[default]
    Memo,
    Title,
}

impl CanvasBoardMemoKind {
    fn is_memo(&self) -> bool { *self == Self::Memo }
}

/// A board-only memo or title anchored to one Canvas page. It is not rendered document content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasBoardMemo {
    /// The default memo kind is omitted so existing memo JSON and content digests stay unchanged.
    #[serde(default, skip_serializing_if = "CanvasBoardMemoKind::is_memo")]
    pub kind: CanvasBoardMemoKind,
    pub id: Id,
    pub page_id: Id,
    /// Page-local EMU coordinates; x and y may be negative outside the artboard.
    pub bounds: Rect,
    pub text: String,
    /// Memo background color, or title text color when `kind` is Title.
    pub color: String,
}

/// A section marker on a normal Canvas page. Membership is derived from page order through the
/// page immediately before the next section marker. CanvasDocument stores sections in ID order;
/// their visible order follows their start pages in `pages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasPageSection {
    pub id: Id,
    pub name: String,
    pub start_page_id: Id,
}

/// Saved page-local layout guides. The page ID is the key in `CanvasDocument.layout_guides`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasPageGuides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<CanvasAxisGuides>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<CanvasAxisGuides>,
}

/// One page-local axis layout; every length is stored in EMU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasAxisGuides {
    #[schemars(range(min = 1, max = 24))]
    pub count: u32,
    pub spacing_emu: i64,
    pub leading_margin_emu: i64,
    pub trailing_margin_emu: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct CanvasDocument {
    pub pages: Vec<Page>,
    /// Canvas board annotations are excluded from RenderScene and document exports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub board_memos: Vec<CanvasBoardMemo>,
    /// Page grouping markers; membership and display order follow `pages`, while this stored list is ID-sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub page_sections: Vec<CanvasPageSection>,
    /// Page-local editor guides. Empty documents omit the field to preserve existing snapshot bytes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub layout_guides: BTreeMap<Id, CanvasPageGuides>,
    #[serde(default)] pub styles: BTreeMap<String, Style>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub tokens: BTreeMap<String, TokenDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub bindings: Vec<TokenBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub token_mode: Option<TokenMode>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SlideDocument {
    pub pages: Vec<Page>, #[serde(default)] pub styles: BTreeMap<String, Style>,
    /// Theme values set by `SetTheme`, over the theme of the deck's package. A deck without theme edits omits the field.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub theme: Option<ThemePatch>,
    /// The deck theme's font faces as the package has them. Read-only: the import sets it and no operation does. `theme`
    /// holds the `SetTheme` edits over it.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub base_fonts: Option<ThemeFonts>,
    /// The slide layouts the deck's slide masters list, read-only: the import sets them and no operation does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub base_layouts: Vec<SlideLayoutInfo>,
    /// The layout part each page uses, keyed by page id. A page without an entry keeps the layout its slide has.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub page_layouts: BTreeMap<Id, String>,
}
/// A slide layout of the deck: the part that holds it and the name its slide master gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlideLayoutInfo {
    pub part: String,
    pub name: String,
}
/// Font faces of a slide theme: the Latin and East Asian faces of the major (headings) and minor (body) fonts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThemeFonts {
    #[serde(default)] pub major_latin: String,
    #[serde(default)] pub minor_latin: String,
    #[serde(default)] pub major_ea: String,
    #[serde(default)] pub minor_ea: String,
}
/// Colour slots of a slide theme (`a:clrScheme`), in schema order.
pub const THEME_COLOR_SLOTS: [&str; 12] =
    ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];
/// Theme values to set. A missing value is unchanged. `colors` maps a slot of `THEME_COLOR_SLOTS` to `#RRGGBB`; the fonts
/// are the Latin (`a:latin`) and East Asian (`a:ea`) faces of the major (headings) and minor (body) fonts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThemePatch {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub colors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub major_latin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub minor_latin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub major_ea: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub minor_ea: Option<String>,
}
impl ThemePatch {
    /// True when the patch sets nothing.
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.major_latin.is_none() && self.minor_latin.is_none() && self.major_ea.is_none() && self.minor_ea.is_none()
    }
    /// `self` with the values of `later` written over it.
    pub fn merged(&self, later: &ThemePatch) -> ThemePatch {
        let mut out = self.clone();
        out.colors.extend(later.colors.iter().map(|(slot, value)| (slot.clone(), value.clone())));
        for (target, value) in [
            (&mut out.major_latin, &later.major_latin), (&mut out.minor_latin, &later.minor_latin),
            (&mut out.major_ea, &later.major_ea), (&mut out.minor_ea, &later.minor_ea),
        ] {
            if value.is_some() { target.clone_from(value); }
        }
        out
    }
}
/// A missing field takes its `LayoutSpec::default()` value (v1.2). `mode` "grid" is a v1.2 value
/// (engines validate it). The v1.2 fields are omitted while unset.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LayoutSpec {
    pub mode: String, pub width_mode: String, pub height_mode: String,
    pub gap: i64, pub padding: i64, pub align: String,
    #[serde(default)] pub min_width: Option<i64>, #[serde(default)] pub max_width: Option<i64>,
    #[serde(default)] pub min_height: Option<i64>, #[serde(default)] pub max_height: Option<i64>,
    #[serde(default)] pub breakpoints: Vec<Breakpoint>,
    /// Main-axis distribution.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub justify: Option<Justify>,
    /// top, right, bottom, left (EMU). Used instead of `padding` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub padding_sides: Option<[i64; 4]>,
    /// mode "grid": number of equal columns.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub grid_columns: Option<u32>,
    /// None = `gap`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub row_gap: Option<i64>,
    /// On a child: its own cross-axis alignment.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub align_self: Option<AlignSelf>,
    /// On a child of a grid: columns it spans.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub grid_span: Option<u32>,
}
impl Default for LayoutSpec {
    fn default() -> Self {
        Self {
            mode: "absolute".into(), width_mode: "fixed".into(), height_mode: "fixed".into(), gap: 0, padding: 0, align: "start".into(), min_width: None, max_width: None, min_height: None, max_height: None, breakpoints: vec![],
            justify: None, padding_sides: None, grid_columns: None, row_gap: None, align_self: None, grid_span: None,
        }
    }
}
impl LayoutSpec {
    /// Names of the v1.2 fields that carry a value, plus "mode=grid" (engines that do not support them refuse these).
    pub fn v12_fields(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = [
            ("justify", self.justify.is_some()), ("padding_sides", self.padding_sides.is_some()), ("grid_columns", self.grid_columns.is_some()),
            ("row_gap", self.row_gap.is_some()), ("align_self", self.align_self.is_some()), ("grid_span", self.grid_span.is_some()),
        ]
        .into_iter().filter(|(_, set)| *set).map(|(name, _)| name).collect();
        if self.mode == "grid" { out.push("mode=grid"); }
        for b in &self.breakpoints {
            if b.grid_columns.is_some() && !out.contains(&"breakpoints.grid_columns") { out.push("breakpoints.grid_columns"); }
            if b.justify.is_some() && !out.contains(&"breakpoints.justify") { out.push("breakpoints.justify"); }
            if b.mode.as_deref() == Some("grid") && !out.contains(&"breakpoints.mode=grid") { out.push("breakpoints.mode=grid"); }
        }
        out
    }
}
/// A missing field takes its default (v1.2). The v1.2 fields are omitted while unset.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Breakpoint {
    pub min_width_css_px: u32, pub mode: Option<String>, pub gap: Option<i64>, pub padding: Option<i64>, pub align: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub grid_columns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub justify: Option<Justify>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Justify { Start, Center, End, SpaceBetween, SpaceAround, SpaceEvenly }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignSelf { Auto, Start, Center, End, Stretch }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Interaction {
    NavigatePage { page_id: Id }, ToggleVisibility { node_id: Id }, SetVariant { node_id: Id, variant: String },
    /// v1.2. Only https:, mailto: and tel: (checked when the value is read, see [`check_interaction_url`]).
    OpenUrl {
        #[serde(deserialize_with = "deserialize_interaction_url")]
        #[schemars(with = "String")]
        url: String,
    },
    /// v1.2: back to the previously shown page.
    Back,
}
/// Largest accepted interaction URL, in bytes.
pub const MAX_INTERACTION_URL_BYTES: usize = 2048;
/// An `Interaction::OpenUrl` target: `https://host…`, `mailto:…` or `tel:…` (scheme in any case),
/// with no whitespace or control characters. INVALID_ARGUMENT otherwise.
pub fn check_interaction_url(url: &str) -> DltResult<()> {
    let bad = |why: &str| Err(DltError::invalid(format!("interaction url {url:?} {why}")));
    if url.is_empty() || url.len() > MAX_INTERACTION_URL_BYTES { return bad(&format!("must be 1..={MAX_INTERACTION_URL_BYTES} bytes")); }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) { return bad("must not contain whitespace or control characters"); }
    let Some((scheme, rest)) = url.split_once(':') else { return bad("has no scheme; use https:, mailto: or tel:") };
    match scheme.to_ascii_lowercase().as_str() {
        "https" => match rest.strip_prefix("//") {
            Some(host) if !host.is_empty() && !host.starts_with(['/', '?', '#']) => Ok(()),
            _ => bad("must be https://host/..."),
        },
        "mailto" | "tel" if !rest.is_empty() => Ok(()),
        "mailto" | "tel" => bad("has nothing after the scheme"),
        _ => bad("must use https:, mailto: or tel:"),
    }
}
fn deserialize_interaction_url<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let url = String::deserialize(deserializer)?;
    check_interaction_url(&url).map_err(|e| serde::de::Error::custom(e.message))?;
    Ok(url)
}
/// A required key whose value may be null: null clears the value, and a missing key is refused. serde's derive reads a
/// missing `Option` field as None; a field with `deserialize_with` reports the missing key instead. Pair it with
/// `#[schemars(schema_with = "nullable_schema::<T>")]` so the schema lists the key in `required`.
fn required_nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}
/// The schema of `Option<T>` (the value or null) for a field that `required_nullable` reads.
fn nullable_schema<T: JsonSchema>(generator: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
    generator.subschema_for::<Option<T>>()
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WebFile { pub content: String, pub sha256: String }
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebDocument { pub entry: String, pub files: BTreeMap<String, WebFile> }

/// How a section starts relative to the previous one (DOCX `w:sectPr/w:type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SectionBreak {
    /// On a new page (the default).
    #[default]
    NextPage,
    /// On the same page as the end of the previous section.
    Continuous,
    /// On a new page, the next even-numbered page.
    EvenPage,
    /// On a new page, the next odd-numbered page.
    OddPage,
}
impl SectionBreak {
    pub fn is_next_page(&self) -> bool { *self == Self::NextPage }
}

/// Text columns of a section (DOCX `w:cols`). A `count` of 1 is a single column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Columns {
    pub count: u32,
    /// Space between the columns (EMU) when the columns have equal width.
    #[serde(default)]
    pub spacing: i64,
    /// Equal-width columns. When false, `widths` and `spacings` give each column.
    #[serde(default = "columns_equal_width")]
    pub equal_width: bool,
    /// Explicit column widths (EMU), one per column, when the columns do not have equal width.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widths: Vec<i64>,
    /// Explicit space after each column but the last (EMU), when the columns do not have equal width.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spacings: Vec<i64>,
    /// A vertical line between the columns.
    #[serde(default)]
    pub separator: bool,
}
fn columns_equal_width() -> bool { true }
impl Default for Columns {
    fn default() -> Self { Self { count: 1, spacing: 0, equal_width: true, widths: Vec::new(), spacings: Vec::new(), separator: false } }
}
impl Columns {
    pub fn is_default(&self) -> bool { *self == Self::default() }
}

/// Space inside a table cell, per side (EMU). A side left `None` keeps the engine default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CellPadding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
}
impl CellPadding {
    pub fn is_empty(&self) -> bool { *self == Self::default() }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PageSetup {
    pub size: Size,
    pub margin_left: i64,
    pub margin_top: i64,
    pub margin_right: i64,
    pub margin_bottom: i64,
    /// How the section starts relative to the previous one; a new page when absent.
    #[serde(default, skip_serializing_if = "SectionBreak::is_next_page")]
    pub section_break: SectionBreak,
    /// The text columns of the section; one column when absent.
    #[serde(default, skip_serializing_if = "Columns::is_default")]
    pub columns: Columns,
    #[serde(default, skip_serializing_if = "bool_is_false")] pub hide_first_header: bool,
    #[serde(default, skip_serializing_if = "bool_is_false")] pub hide_first_footer: bool,
}
impl Default for PageSetup {
    fn default() -> Self { Self { size: Size::a4(), margin_left: 20 * EMU_PER_MM, margin_top: 20 * EMU_PER_MM, margin_right: 20 * EMU_PER_MM, margin_bottom: 20 * EMU_PER_MM, section_break: SectionBreak::default(), columns: Columns::default(), hide_first_header: false, hide_first_footer: false } }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextRun { pub id: Id, pub text: String, #[serde(default)] pub style: Style, #[serde(default)] pub protected: bool }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParagraphFormat {
    pub align: String, pub space_before: i64, pub space_after: i64, pub line_spacing: i64, pub indent: i64,
    /// The paragraph starts a new page. `false` is left out of JSON, so existing documents keep their bytes and digests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page_break_before: bool,
    /// Proportional line spacing in percent of the largest font size (HWP and HWPX PERCENT). DOCX automatic multiples
    /// (`w:lineRule="auto"`) take percent of the natural single-line height of the largest font instead (its ascent,
    /// descent and line gap, as Word sets a multiple). When set it decides the spacing and `line_spacing` holds the
    /// pitch derived from it. `None`
    /// is left out of JSON, so existing documents keep their bytes and digests: no proportional spacing, or 100 percent
    /// (single); a new paragraph or table cell without it takes the document's base proportional spacing. Edit requests
    /// take 1..=1000; Slides refuses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_spacing_percent: Option<u32>,
    /// How `line_spacing` (an exact or at-least pitch in EMU) is read: DOCX `w:lineRule="exact"` or `"atLeast"`. `None`
    /// is left out of JSON and means an exact pitch, as before (HWP, HWPX and the other formats; DOCX `auto` takes
    /// `line_spacing_percent`). `AtLeast` gives at least the natural single-line height of the line (Word's model).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_rule: Option<LineRule>,
    /// Left indent in EMU, from the left margin to the text. `0` is left out of JSON.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub left_indent: i64,
    /// Right indent in EMU, from the text to the right margin. `0` is left out of JSON.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub right_indent: i64,
    /// List membership (bullet or number). `None` is left out of JSON. An outline paragraph of HWPX or HWP has none: its number
    /// comes from its style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<ParagraphList>,
}
impl Default for ParagraphFormat {
    fn default() -> Self { Self { align: "left".into(), space_before: 0, space_after: 6 * EMU_PER_PT, line_spacing: 0, indent: 0, page_break_before: false, line_spacing_percent: None, line_rule: None, left_indent: 0, right_indent: 0, list: None } }
}
/// The meaning of `ParagraphFormat.line_spacing` when it is a pitch (`ParagraphFormat.line_rule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LineRule { Exact, AtLeast }
/// Serde skip test for the zero indents (`ParagraphFormat.left_indent`, `right_indent`).
fn is_zero_i64(value: &i64) -> bool { *value == 0 }
fn is_zero_u32(value: &u32) -> bool { *value == 0 }
fn is_zero_u16(value: &u16) -> bool { *value == 0 }
/// A paragraph's list membership: the marker kind, its nesting level, and an optional marker text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParagraphList {
    pub kind: TextListKind,
    /// Nesting depth, counted from 0.
    pub level: u8,
    /// Marker text (a bullet glyph or a number format). `None` = engine default. HWPX and HWP take one character for a
    /// bullet and refuse a number format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Paragraph { pub id: Id, pub runs: Vec<TextRun>, #[serde(default)] pub style_ref: Option<String>, #[serde(default)] pub format: ParagraphFormat }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TableCell {
    pub id: Id,
    pub blocks: Vec<FlowBlock>,
    pub column_span: u32,
    pub row_span: u32,
    /// Background colour as `#RRGGBB`; absent when the cell has no fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// `top`, `center` or `bottom`; absent when the content sits at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_align: Option<String>,
    /// Space inside the cell; a side left unset keeps the engine default.
    #[serde(default, skip_serializing_if = "CellPadding::is_empty")]
    pub padding: CellPadding,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Table { pub id: Id, pub column_widths: Vec<i64>, pub rows: Vec<Vec<TableCell>>, #[serde(default)] pub style: Style }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
#[expect(clippy::large_enum_variant, reason = "Boxing Image would change the public FlowBlock::Image(Node) constructor and patterns")]
pub enum FlowBlock { Paragraph(Paragraph), Table(Table), Image(Node), Opaque { id: Id, label: String } }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Section { pub id: Id, pub setup: PageSetup, pub blocks: Vec<FlowBlock> }
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct FlowDocument { pub sections: Vec<Section>, pub styles: BTreeMap<String, Style> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Evidence { pub id: Id, pub source_hash: String, pub origin: String, pub physical_page_index: Option<u32>, pub region: Option<Rect>, pub pdf_geometry: Option<PdfPageGeometry>, pub text: String, pub review_state: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PdfPageGeometry { pub media_box: PdfBox, pub crop_box: PdfBox, pub user_unit: String, pub rotation_degrees: u16, pub printed_page_label: Option<String> }
/// PDF default user-space, x-right/y-up, with UserUnit applied and converted to EMU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PdfBox { pub x_min: i64, pub y_min: i64, pub x_max: i64, pub y_max: i64 }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceCoverage { pub source_hash: String, pub physical_page_indices: Vec<u32> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DataColumn { pub id: Id, pub name: String, pub data_type: String, pub unit: Option<String> }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CellState { Valid, Missing, Ambiguous, Malformed }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DataCell { pub original: String, pub parsed_decimal: Option<String>, pub state: CellState }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DataRow { pub id: Id, pub cells: BTreeMap<String, DataCell> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Dataset { pub id: Id, pub version_hash: String, pub original_asset_hash: String, pub origin: String, pub columns: Vec<DataColumn>, pub rows: Vec<DataRow>, #[serde(default)] pub derived_from: Option<DatasetRef>, #[serde(default)] pub transforms: Vec<DataTransform> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DataTransform {
    SelectRows { row_ids: Vec<Id> }, Sort { column_id: Id, descending: bool },
    UnitScale { column_id: Id, numerator: String, denominator: String, output_unit: String },
    EditCell { row_id: Id, column_id: Id, previous: String, replacement: String },
    /// P1 (data sheet): a new column after the last one; every existing row gets `fill` (None = a
    /// missing cell). The figures engine generates its id (`col{seq:04}`).
    AddColumn { name: String, data_type: String, #[serde(default)] unit: Option<String>, #[serde(default)] fill: Option<String> },
    /// P1: new rows after `after_row_id` (None = after the last row). Each row maps column id to
    /// its text; a column it leaves out is a missing cell. The figures engine generates the row ids
    /// (`row{seq:04}-{k:03}`).
    AddRows { #[serde(default)] after_row_id: Option<Id>, rows: Vec<BTreeMap<Id, String>> },
    /// P1: removes a row. `previous` must equal its current cell texts (column id -> original).
    RemoveRow { row_id: Id, previous: BTreeMap<Id, String> },
    /// P1: removes a column. `previous_name` must equal its current name; a plot that still uses
    /// the column makes the edit fail when the plots are rebound.
    RemoveColumn { column_id: Id, previous_name: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DatasetRef { pub dataset_id: Id, pub version_hash: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlotErrorKind { Sd, Sem, Ci, Range }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ErrorValues { Symmetric { column: Id }, Asymmetric { minus_column: Id, plus_column: Id }, Bounds { lower_column: Id, upper_column: Id } }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ErrorSpec { pub kind: PlotErrorKind, pub values: ErrorValues, pub sample_count_column: Option<String>, pub confidence_level: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AxisSpec { pub label: String, pub unit: Option<String>, pub scale: String, pub minimum: Option<String>, pub maximum: Option<String>, #[serde(default)] pub tick_step: Option<String> }
/// Optional display mode of a plot. `None` (absent from every plot written before this field) draws no error key.
/// `ErrorKey` states the statistic the error bars show (SD, SEM, CI with its level, or an explicit range) under the axis
/// caption. A figure that uses a mode is saved with the persisted feature key `figure.plot_error_key.v1`. Only
/// `Operation::SetPlotDisplay` changes a mode; `Operation::SetPlot` must carry the mode the plot has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlotDisplayMode { ErrorKey }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlotSpec { pub kind: String, pub dataset_ref: DatasetRef, pub x_column: String, pub y_columns: Vec<String>, pub x_axis: AxisSpec, pub y_axis: AxisSpec, pub error: Option<ErrorSpec>, #[serde(default, skip_serializing_if = "Option::is_none")] pub display: Option<PlotDisplayMode> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Edge { pub id: Id, pub from: Id, pub to: Id, pub label: String, pub evidence_ids: Vec<Id>, pub origin: String, #[serde(default)] pub style: Style }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Diagram { pub nodes: Vec<Node>, pub edges: Vec<Edge>, pub evidence_ids: BTreeMap<Id, Vec<Id>>, #[serde(default)] pub node_origins: BTreeMap<Id, String> }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Calibration { pub length: String, pub unit: String, pub pixel_span: String, pub evidence_id: Option<Id> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FigureImage { pub asset: AssetRef, pub origin: String, pub source_ref: Option<Id>, pub pixel_width: u32, pub pixel_height: u32, pub crop_pixel_rect: Option<PixelRect>, pub rotation_millidegrees: i32, pub calibration: Option<Calibration> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
#[expect(clippy::large_enum_variant, reason = "PanelBody::Plot(PlotSpec) is part of the public editor API")]
pub enum PanelBody { Diagram(Diagram), Plot(PlotSpec), Image(FigureImage) }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FigurePanel { pub id: Id, pub bounds: Rect, pub label: String, pub body: PanelBody, #[serde(default)] pub style: Style }
/// Where the common legend sits, outside every panel. `Bottom` is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommonLegendPlacement { #[default] Bottom, Top, Right }
/// One entry of a common legend: its label and swatch colour (`#RRGGBB` or `#RRGGBBAA`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommonLegendItem { pub label: String, pub color: String }
/// A legend shared by the panels of a composite figure (R07.6). Labels, colours, title and placement are content
/// (`Intent::Content`) and count in the content digest. A figure without a legend keeps its old JSON and digests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommonLegend {
    pub items: Vec<CommonLegendItem>,
    #[serde(default)] pub placement: CommonLegendPlacement,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub title: Option<String>,
}
/// Visual review state of a figure (R07.8). It is not `Evidence.review_state`: it never sets or clears an evidence review.
/// `Pending` is a review that was requested and not yet decided.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VisualReviewState { #[default] Pending, Approved, NeedsRevision }
/// The figure's visual review (R07.8). It is outside the content and data digests, and it stays as set until
/// `Operation::SetFigureVisualReview` changes it. An approval is given for the figure as it is at approval time: the engine
/// records that figure's digest in `approved_digest`. A content, data, or design change afterwards makes the approval stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisualReview {
    pub state: VisualReviewState,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub note: Option<String>,
    /// Digest of the figure's content, data, and design when it was approved. Set by the engine for `approved` only; a value sent by a
    /// caller is replaced. Absent for every other state, and for an approval written before this field existed (then stale).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub approved_digest: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FigureDocument {
    pub size: Size, pub panels: Vec<FigurePanel>, pub caption: String, pub datasets: Vec<Dataset>, pub evidence: Vec<Evidence>,
    #[serde(default)] pub source_scopes: Vec<SourceCoverage>,
    /// Shared legend of the panels (R07.6). Absent = no legend: the field is then left out of the JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub common_legend: Option<CommonLegend>,
    /// Visual review (R07.8). Absent = never requested: the field is then left out of the JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub visual_review: Option<VisualReview>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FigureLink { pub figure_id: Id, pub figure_revision: Revision, pub target_node_id: Id, pub representation: String, pub render_hash: String }

/// A page border box as Word's 페이지 테두리 dialog writes it (record 437): the same line on the four sides of every page.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageBorder {
    /// `single` or `double`.
    pub style: String,
    /// The width of a line in eighths of a point, 2 to 96 (Word's ½ pt is 4).
    pub size: u32,
    /// `RRGGBB`; automatic (black) when absent.
    #[serde(default)]
    pub color: Option<String>,
    /// The distance in points (0 to 31) of each line from the page edge, or from the text margins when `from_text`; Word's
    /// dialog starts at 24.
    #[serde(default = "PageBorder::word_space")]
    pub space: u32,
    /// Measured from the text margins rather than the page edge.
    #[serde(default)]
    pub from_text: bool,
}
impl PageBorder {
    fn word_space() -> u32 { 24 }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextRange { pub paragraph_id: Id, pub start: u32, pub end: u32 }
/// A side of a paragraph border (`Operation::SetBordersShading`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BorderSide { Top, Bottom, Left, Right }
/// How `Operation::SetBordersShading` treats the borders already there: `add` the sides, `toggle` them (Word's Home > Borders
/// buttons: the sides go when every paragraph already has them, else they are added), or `replace` the borders with exactly
/// the sides (none: 테두리 없음).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BorderMode { #[default] Add, Toggle, Replace }
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Selection { pub node_ids: Vec<Id>, pub text_range: Option<TextRange> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DependencyRef { pub id: Id, pub revision: Option<Revision>, pub hash: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobRef { pub job_id: Id, pub attempt_id: Id }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeSet {
    pub request_id: Id, pub actor: String, pub workspace_id: Id, pub artifact_id: Id,
    pub base_revision: Revision, pub allowed_intents: BTreeSet<Intent>,
    #[serde(default)] pub job_ref: Option<JobRef>,
    #[serde(default)] pub read_dependencies: Vec<DependencyRef>,
    pub operations: Vec<Operation>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    EditOfficeObject { object_id: Id, edit: OfficeEdit },
    /// Replaces the characters of the range. In HWPX and HWP the new text is shaped as Hangul's find and replace does: each new
    /// character has the shape of the one it replaces, and any further ones that of the last. To type over a selection as Hangul
    /// does, send two: an empty text for the range, then the new text at its start. Elsewhere all of it has the first one's shape.
    ReplaceText { range: TextRange, text: String },
    SetText { node_id: Id, text: String },
    SetStyle { node_ids: Vec<Id>, #[serde(deserialize_with = "non_range_patch")] patch: StylePatch },
    SetTextStyleRange { range: TextRange, patch: StylePatch },
    SetNamedStyle { name: String, #[serde(deserialize_with = "non_range_patch")] patch: StylePatch, clear_overrides: bool },
    SetGeometry { node_id: Id, bounds: Rect },
    AddNode { page_id: Id, parent_id: Option<Id>, node: Node },
    RemoveNode { node_id: Id },
    SetParagraphFormat { paragraph_id: Id, format: ParagraphFormat },
    SetPageSetup { section_id: Id, setup: PageSetup },
    SetTableDimensions { table_id: Id, column_widths: Vec<i64> },
    InsertFlowBlock { section_id: Id, index: u32, block: FlowBlock },
    InsertPage { index: u32, page: Page },
    RemovePage { page_id: Id },
    /// Copies the page `page_id` to position `index`. The copy's id and node ids are derived from the originals
    /// (`<id>-copy`, numbered when taken), so the same operation always gives the same ids. Slides only.
    DuplicatePage { page_id: Id, index: u32 },
    ReorderPages { page_ids: Vec<Id> },
    SetPageNotes { page_id: Id, notes: String },
    /// Replaces one page's complete board-memo list from an expected snapshot.
    SetCanvasBoardMemos { page_id: Id, expected: Vec<CanvasBoardMemo>, memos: Vec<CanvasBoardMemo> },
    /// Replaces the full Canvas page-section snapshot. Membership is derived from each start page.
    SetCanvasPageSections { expected: Vec<CanvasPageSection>, sections: Vec<CanvasPageSection> },
    /// Replaces or removes one page's complete guide settings from an expected snapshot.
    SetCanvasPageGuides { page_id: Id, expected: Option<CanvasPageGuides>, guides: Option<CanvasPageGuides> },
    ConnectDiagram { panel_id: Id, edge: Edge },
    AddDiagramNode { panel_id: Id, node: Node, evidence_ids: Vec<Id>, origin: String },
    AddPanel { index: u32, panel: FigurePanel },
    RemovePanel { panel_id: Id },
    ReorderPanels { panel_ids: Vec<Id> },
    SetCaption { caption: String },
    PutEvidence { evidence: Evidence },
    /// Replaces a plot's definition (data binding, columns, axes, error). `plot.display` must equal the plot's current
    /// mode; a different mode is refused (ContentLocked). Change the mode with `SetPlotDisplay`.
    SetPlot { panel_id: Id, plot: PlotSpec },
    /// Changes only a plot's display mode (PlotSpec.display). `expected_display` must equal the mode the plot has now;
    /// a stale value is refused (RevisionConflict) and nothing changes. Design intent: the mode is outside the content
    /// and data digests.
    SetPlotDisplay {
        panel_id: Id,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<PlotDisplayMode>")]
        expected_display: Option<PlotDisplayMode>,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<PlotDisplayMode>")]
        display: Option<PlotDisplayMode>,
    },
    /// Sets the provenance of one diagram element (a node or a connector `element_id` of diagram panel `panel_id`): its
    /// origin and evidence references. `expected_origin` and `expected_evidence_ids` must equal the current values, or the
    /// change is refused with RevisionConflict. A node may have no origin (`origin: None` clears it); a connector always
    /// has one. An empty `evidence_ids` clears the references. Intent: content.
    SetDiagramProvenance {
        panel_id: Id, element_id: Id,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<String>")]
        expected_origin: Option<String>,
        expected_evidence_ids: Vec<Id>,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<String>")]
        origin: Option<String>,
        evidence_ids: Vec<Id>,
    },
    /// Replaces or removes (`legend: None`) the common legend of a figure. `expected` must equal the current legend
    /// (RevisionConflict otherwise). Intent: content, for all of the legend (labels, colours, placement and title).
    SetCommonLegend {
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<CommonLegend>")]
        expected: Option<CommonLegend>,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<CommonLegend>")]
        legend: Option<CommonLegend>,
    },
    /// Replaces or removes (`review: None`) the visual review of a figure. `expected` must equal the current review.
    /// Intent: content. The review is outside both digests, so the change alters neither the content nor the data.
    SetFigureVisualReview {
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<VisualReview>")]
        expected: Option<VisualReview>,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<VisualReview>")]
        review: Option<VisualReview>,
    },
    /// Sets the crop window and the rotation of an image panel. The asset hash, the current crop and the current rotation
    /// must match, or the change is refused (RevisionConflict). Intent: design (outside both digests).
    SetFigureImageTransform {
        panel_id: Id, expected_asset_sha256: String,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<PixelRect>")]
        expected_crop_pixel_rect: Option<PixelRect>,
        expected_rotation_millidegrees: i32,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<PixelRect>")]
        crop_pixel_rect: Option<PixelRect>,
        rotation_millidegrees: i32,
    },
    /// Sets or removes (`calibration: None`) the measurement calibration of an image panel. The asset hash and the current
    /// calibration must match. Intent: data (the calibration is in the data digest).
    SetFigureImageCalibration {
        panel_id: Id, expected_asset_sha256: String,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<Calibration>")]
        expected_calibration: Option<Calibration>,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<Calibration>")]
        calibration: Option<Calibration>,
    },
    SetAxisLabel { panel_id: Id, axis: String, label: String },
    SetAxisTicks {
        panel_id: Id, axis: String,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<String>")]
        tick_step: Option<String>,
    },
    PutDataset { dataset: Dataset },
    ArrangePanels { bounds: BTreeMap<Id, Rect> },
    SetPanelLabel { panel_id: Id, label: String },
    UpdateFigureLink { link: FigureLink },
    SetLayout { node_id: Id, layout: LayoutSpec },
    SetInteraction { node_id: Id, interaction: Interaction },
    /// Replaces a node's complete ordered interaction list; an empty list clears all interactions.
    SetInteractions { node_id: Id, interactions: Vec<Interaction> },
    SetVariantStyle { node_id: Id, variant: String, #[serde(deserialize_with = "non_range_patch")] patch: StylePatch },
    ReplaceWebSource { path: String, expected_hash: String, content: String },
    MappedWebEdit { path: String, expected_hash: String, mapping_id: String, property: String, value: String },
    /// v1.2: page (artboard) size.
    SetPageSize { page_id: Id, size: Size },
    /// v1.2: moves a node to `index` among the children of `parent_id` (None = the page's top level).
    MoveNode { node_id: Id, page_id: Id, parent_id: Option<Id>, index: u32 },
    /// v1.2: order among the node's current siblings. Intent content (P1 decision): sibling order is
    /// part of the content digest and the reading order of stacks.
    SetZOrder { node_id: Id, index: u32 },
    /// v1.2: NodeExt appearance fields; None = unchanged.
    SetNodeAppearance { node_ids: Vec<Id>, image_fit: Option<ImageFit>, locked: Option<bool> },
    /// Sets one node's complete rotation and mirroring. `rotation_millidegrees` is clockwise about the node centre;
    /// None = no rotation. Slides only in this release; the other engines refuse it. Intent: design.
    SetNodeTransform {
        node_id: Id,
        #[serde(deserialize_with = "required_nullable")] #[schemars(schema_with = "nullable_schema::<i32>")]
        rotation_millidegrees: Option<i32>,
        #[serde(default)] flip_h: bool,
        #[serde(default)] flip_v: bool,
    },
    /// Non-destructively sets or clears a Canvas image crop in source pixels; asset hash guards stale crop edits.
    SetCanvasImageCrop { node_id: Id, expected_asset_sha256: String, crop_pixel_rect: Option<PixelRect> },
    /// Replaces a Canvas Path node's path (commands and view box). The current path must equal `expected`, or the change is
    /// refused (RevisionConflict). Intent: content.
    SetNodePath { node_id: Id, expected: PathSpec, path: PathSpec },
    /// v1.2: NodeExt information fields; None = unchanged.
    SetNodeInfo { node_ids: Vec<Id>, alt: Option<String>, name: Option<String>, hidden: Option<bool> },
    /// Replace a Canvas image's asset only if its current content hash still matches.
    ReplaceImageAsset { node_id: Id, expected_asset_sha256: String, asset_sha256: String },
    /// Canvas text list marker; `None` clears the list formatting from this text node.
    SetNodeList { node_id: Id, list: Option<TextListKind> },
    /// Replaces Canvas table row/cell structure from an exact expected snapshot. Cell AddNode/RemoveNode
    /// operations in the same ChangeSet must make the ordinary Rectangle children match the new structure.
    SetCanvasTableStructure { table_id: Id, expected: CanvasTable, table: CanvasTable },
    /// Changes a table's relative column weights; None restores equal-width tracks.
    SetCanvasTableColumnWidths {
        table_id: Id,
        #[schemars(inner(range(min = 1))) ] expected: Option<Vec<u32>>,
        #[schemars(inner(range(min = 1))) ] column_widths: Option<Vec<u32>>,
    },
    /// v1.2: `name` None clears the page name.
    RenamePage { page_id: Id, name: Option<String> },
    /// Points a slide at one of `SlideDocument.base_layouts`, by the layout's part name.
    SetPageLayout { page_id: Id, layout: String },
    /// Marks a Canvas page as a component source, or unmarks it when role is None.
    SetPageRole { page_id: Id, role: Option<PageRole> },
    /// Creates a materialized Group instance of a component page.
    InstantiateComponent { page_id: Id, parent_id: Option<Id>, instance_id: Id, component_page_id: Id, bounds: Rect },
    /// Detaches an instance while keeping its current materialized child nodes.
    DetachInstance { instance_id: Id },
    /// Adds or replaces a local Canvas token and updates every binding to that token.
    PutToken { token_id: String, name: String, values: TokenValues },
    /// Removes an unused local Canvas token.
    RemoveToken { token_id: String },
    /// Switches the document's active local token mode; absent mode means light.
    SetTokenMode { mode: TokenMode },
    /// Binds the listed nodes to one local token target and applies its active concrete value.
    BindToken { node_ids: Vec<Id>, target: BindTarget, token: TokenRef },
    /// Removes a binding while leaving its current concrete value in place.
    UnbindToken { node_ids: Vec<Id>, target: BindTarget },
    /// Sets or removes (`repeat: None`) the repeat spec of an empty Canvas Group (D21). `expected` must equal the
    /// current spec, or the change is refused (RevisionConflict). Intent: content.
    SetGroupRepeat { node_id: Id, expected: Option<RepeatSpec>, repeat: Option<RepeatSpec> },
    /// Sets or removes (`condition: None`) the show condition of a Group in a repeat component source (D21). `expected`
    /// must equal the current condition, or the change is refused (RevisionConflict). Intent: content.
    SetGroupCondition { node_id: Id, expected: Option<ShowCondition>, condition: Option<ShowCondition> },
    /// Sets theme colours and fonts of a slides deck (the theme of its slide master). Values not in `patch` keep their
    /// current value; an empty patch is refused. Slides only; other engines refuse it. Intent: design.
    SetTheme { patch: ThemePatch },
    /// Re-computes the results of the body fields of a DOCX document, as Word's Update Fields does on the whole document:
    /// the table of contents, SEQ, REF, PAGEREF and PAGE. Runs after the other operations of the change set. Only the result
    /// text changes; the field characters and instructions stay. DOCX only; other engines refuse it. Intent: content.
    UpdateFields,
    /// Replaces the text of one paragraph of a DOCX header or footer. `section` is the 0-based section index, `kind` the
    /// default, first-page or even-page part, and `paragraph` the 0-based index of the paragraph among the part's top-level
    /// paragraphs. A section that links to the previous one edits the part it inherits, which every section that shows it
    /// shares; the result reports them. `unlink: true` first gives the section its own copy of the inherited part (Word's
    /// "Link to Previous" off). A section with no such part and none to inherit gets a new one, as Word's Insert > Header
    /// does (paragraph 0). `fields: true` writes each `{PAGE}` and `{NUMPAGES}` of `text` as Word's PAGE and NUMPAGES field
    /// (page number, page count); without it braces are plain text. With track changes on, the text is written as a tracked
    /// change (fields are then refused). Refused when the section does not show the kind (first-page needs `w:titlePg`,
    /// even-page needs `w:evenAndOddHeaders`). DOCX only. Intent: content.
    SetStoryText {
        section: u32,
        kind: StoryKind,
        part: StoryPart,
        paragraph: u32,
        text: String,
        #[serde(default)] unlink: bool,
        #[serde(default)] fields: bool,
    },
    /// Splits a DOCX section before its block `index` (0-based, at least 1 and below the block count), as Word's Insert >
    /// Breaks > Next Page: `section_id` keeps the blocks before `index`, and the blocks from `index` go to a new section with
    /// the same page setup, which shows the headers and footers of the section before it (Word's "Link to Previous"). The new
    /// section's id is the first changed id; change its size, orientation, margins, columns or start with set_page_setup.
    /// When the block before `index` is a table, an empty paragraph after it carries the break, as in Word. Header and
    /// footer edits (set_story_text) see the new section after the document is saved and reopened. DOCX only. Intent: content.
    InsertSectionBreak { section_id: Id, index: u32 },
    /// Inserts a footnote at character `offset` (0-based, in the paragraph's text as replace_text counts it) of a DOCX body
    /// paragraph, as Word's References > Insert Footnote: the reference mark goes there (style "footnote reference") and the
    /// note, one paragraph of `text` (style "footnote text"), goes to the footnotes part, which is made when the document has
    /// none. Footnotes are numbered in document order, so the notes after it take the next numbers. While the
    /// document tracks changes the reference and the note's text are tracked insertions, as Word writes them. DOCX only. Intent:
    /// content.
    InsertFootnote { paragraph_id: Id, offset: u32, text: String },
    /// Inserts an endnote at character `offset` (0-based, in the paragraph's text as replace_text counts it) of a DOCX body
    /// paragraph, as Word's References > Insert Endnote: the reference mark goes there (style "endnote reference") and the
    /// note, one paragraph of `text` (style "endnote text"), goes to the endnotes part, which is made when the document has
    /// none. Endnotes are numbered i, ii, iii, ... in document order, apart from the footnotes, and are shown at the end of the
    /// document. While the document tracks changes the reference and the note's text are tracked insertions. DOCX only.
    /// Intent: content.
    InsertEndnote { paragraph_id: Id, offset: u32, text: String },
    /// Adds a bookmark named `name` on characters `range.start`..`range.end` of a DOCX paragraph (a point when they are equal),
    /// as Word's Insert > Bookmark > Add: a `w:bookmarkStart` before the range and a `w:bookmarkEnd` after it, with the id after
    /// the highest annotation id. A name starts with a letter and holds letters, digits and `_`; Word keeps its first 40
    /// characters. A bookmark of the same name moves here, as in Word. The document's bookmarks are listed in the artifact's
    /// native state under `docx.bookmarks`. Track Changes does not record it (as in Word). Alone in its change set. DOCX only.
    /// Intent: content.
    InsertBookmark { range: TextRange, name: String },
    /// Inserts a cross-reference to the text of the DOCX bookmark `bookmark` at character `offset` of a paragraph, as Word's
    /// References > Cross-reference (reference type Bookmark, insert reference to Bookmark text): a `REF bookmark \h` field
    /// whose result is the bookmark's text in the formatting of its first run; without `hyperlink` (default true, Word's "Insert
    /// as hyperlink") a `w:fldSimple` of `REF bookmark`. The bookmark lies in one paragraph of the body. While the
    /// document tracks changes the field is a tracked insertion, as Word writes it (a field of the code, with or without `\h`).
    /// Alone in its change set. DOCX only. Intent: content.
    InsertCrossReference {
        paragraph_id: Id,
        offset: u32,
        bookmark: String,
        #[serde(default = "cross_reference_hyperlink")]
        hyperlink: bool,
    },
    /// Word's References > Insert Caption (record 432): the caption `label n` (then `title`) in a new paragraph of the caption
    /// style below the table or picture `target_id` (above it with `above`), or, for a paragraph `target_id`, at `offset` of
    /// that paragraph, which then takes the caption style (Word's caption at a caret, no object selected). `n` is the field
    /// `SEQ label \* ARABIC`; the captions of the label are numbered again in document order. `exclude_label` leaves the label
    /// out. The label is one word (Word's 그림, 표, 수식). A table or picture caption is for a block of the body. While the
    /// document tracks changes the caption is a tracked insertion, as Word writes it (record 425). A package operation: it
    /// goes alone in its change set.
    InsertCaption {
        target_id: Id,
        #[serde(default)]
        offset: u32,
        label: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        above: bool,
        #[serde(default)]
        exclude_label: bool,
        /// Word's caption numbering format, the `\*` switch of the label's `SEQ` fields (record 441): `ARABIC`, `ROMAN`, `roman`,
        /// `ALPHABETIC`, `alphabetic`, `CIRCLENUM`, `GANADA` or `CHOSUNG`. Given, the label's captions already in the document
        /// take it too, as in Word; absent, the new caption takes the format of the label's first caption, else `ARABIC`.
        #[serde(default)]
        number_format: Option<String>,
    },
    /// Word's Insert > Text Box (records 433, 438): a text box of `width` x `height` EMU (default 144 x 36 pt) holding `text`,
    /// one paragraph per line, anchored at `offset` of the paragraph `paragraph_id`, as Word 16 writes it: a `wps:wsp` text
    /// box with a 0.5 pt black line and Word's insets, and its VML for older readers. Without `wrap` the box sits in the
    /// line (`wp:inline`); with `wrap` it floats (`wp:anchor`) `left` EMU right of the column and `top` EMU below the top of
    /// the paragraph, and text wraps around it as `wrap` says. While the document tracks changes the box and its text are
    /// tracked insertions, as Word writes them (record 425). A package operation: it goes alone in its change set.
    InsertTextBox {
        paragraph_id: Id,
        offset: u32,
        text: String,
        #[serde(default = "text_box_width")]
        width: i64,
        #[serde(default = "text_box_height")]
        height: i64,
        #[serde(default)]
        wrap: Option<TextBoxWrap>,
        #[serde(default)]
        left: i64,
        #[serde(default)]
        top: i64,
    },
    /// Applies the paragraph style `style` (a `styleId` or a display name such as "heading 1") to a paragraph. DOCX, as Word's
    /// Home > Styles gallery: the paragraph takes the style's formatting, its direct paragraph formatting (alignment,
    /// spacing, indents, page break before, list) goes, and the direct formatting of its characters stays. Refused for a
    /// character, table or numbering style. HWPX and HWP, as Hangul's style list (`style` is the style's name, such as "개요 1", or its
    /// English name): each paragraph and character value that equals the old style's becomes the new style's and any other stays; the
    /// style the paragraph already has removes its direct formatting. Refused for a character style. Intent: design.
    SetParagraphStyle { paragraph_id: Id, style: String },
    /// Turns Word's Track Changes on or off for the DOCX document (`w:trackRevisions` in the settings part, made when the
    /// document has none), as Word's Review > Track Changes. While it is on, later text edits are written as tracked changes;
    /// the changes already in the document stay. DOCX only. Intent: content.
    SetTrackChanges { on: bool },
    /// Word's 디자인 > 워터마크 (record 435): `text` is one of the strings of Word's watermark gallery (기밀, 복사 금지, 초안,
    /// 예제, 급함, 긴급), diagonal unless `horizontal`, put in every header part a page shows as Word's gallery entry writes it
    /// (a `Watermarks` content control holding a VML WordArt `v:shape`, silver, 50 % opaque, centred on the margins); a
    /// watermark already there is replaced. Without `text`, Word's 워터마크 제거: the watermarks go from every header. A package
    /// operation: it goes alone in its change set and is refused while Track Changes is on.
    SetWatermark {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        horizontal: bool,
    },
    /// Word's Insert > Shapes (record 470; HWPX takes rectangle, ellipse, line and arrow only): a shape `width` x `height` EMU
    /// anchored at `offset` of the paragraph `paragraph_id`, in front of the text, `left` EMU right of the column and `top` EMU
    /// below the top of the paragraph, as Word 16 writes it: a `wps:wsp` with Word's `wps:style` (theme accent 1) and its VML
    /// for older readers. A line runs from the top left to the bottom right of its box; an arrow is a line with an arrowhead at
    /// its end. A package operation: it goes alone in its change set and is refused while Track Changes is on.
    InsertShape {
        paragraph_id: Id,
        offset: u32,
        shape: ShapeKind,
        width: i64,
        height: i64,
        #[serde(default)]
        left: i64,
        #[serde(default)]
        top: i64,
    },
    /// Word's 각주 및 미주 > 미주 위치 (record 440): with `section_end` the settings' `w:endnotePr` takes Word's
    /// `<w:pos w:val="sectEnd"/>` and the endnotes go at the end of each section; without it the `w:pos` goes and the endnotes are
    /// at the end of the document. A package operation: it goes alone in its change set and is refused while Track Changes is on.
    SetEndnotePosition {
        #[serde(default)]
        section_end: bool,
    },
    /// Word's 디자인 > 페이지 테두리 상자 (record 437): every section's `w:pgBorders` becomes `border` on all four sides, as
    /// Word's dialog writes it; without `border`, Word's 없음 takes the element out of every section. A package operation:
    /// it goes alone in its change set and is refused while Track Changes is on.
    SetPageBorders {
        #[serde(default)]
        border: Option<PageBorder>,
    },
    /// Word's 디자인 > 페이지 색 (record 436): `color` (`RRGGBB`) becomes the document's `w:background w:color`, the first
    /// child of `w:document`; without `color`, Word's 색 없음 takes the element out. The settings part is left as it is. A
    /// package operation: it goes alone in its change set and is refused while Track Changes is on.
    SetPageColor {
        #[serde(default)]
        color: Option<String>,
    },
    /// Adds a comment on characters `range.start`..`range.end` of a DOCX paragraph, as Word's Review > New Comment: a
    /// `w:commentRangeStart` before the range, a `w:commentRangeEnd` and a reference run (style "annotation reference") after
    /// it, and a `w:comment` of `text` (a paragraph per line, style "annotation text") by `author` (default "DesignLLMTool")
    /// with `initials` (default: the first letter of each word of the author) and the time of the edit. The comments part, its
    /// relationship, its content type and the two styles are made when the document has none; the comments already there
    /// keep their bytes and the new one takes the id after the highest. Alone in its change set. DOCX only. Intent: content.
    InsertComment {
        range: TextRange,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initials: Option<String>,
    },
    /// Deletes the DOCX comment whose `w:id` is `comment_id`, as Word's Review > Delete: its range marks, its reference and its
    /// entry leave, with the entries of the comment parts beside it. The replies to it leave too. The document's comments are
    /// listed in the artifact's native state under `docx.comments`. Alone in its change set. DOCX only. Intent: content.
    RemoveComment { comment_id: String },
    /// Adds a reply of `text` to the DOCX comment `comment_id`, last in its thread, with `author` and `initials` as
    /// `insert_comment` takes them. Alone in its change set. DOCX only. Intent: content.
    ReplyComment {
        comment_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initials: Option<String>,
    },
    /// Marks the DOCX comment `comment_id` done (Word's 완료) or open again; its replies keep their own state. Alone in its
    /// change set. DOCX only. Intent: content.
    SetCommentDone { comment_id: String, done: bool },
    /// Inserts Word's References > Table of Contents > Automatic Table 1 before top-level block `index` (0-based) of section
    /// `section_id`: a "목차" heading (style "TOC Heading") and the field `TOC \o "1-3" \h \z \u` in a table-of-contents
    /// content control, whose entries are filled at once from the headings of levels 1 to 3 with their pages (styles "toc 1"
    /// to "toc 3"), as update_fields fills them. Missing styles are added. Refused with track changes on. Alone in its change
    /// set. DOCX only. Intent: content.
    InsertTableOfContents { section_id: Id, index: u32 },
    /// Accepts (`accept` true) or rejects every tracked change of the DOCX document, as Word's Review > Accept All Changes /
    /// Reject All Changes: insertions, deletions, moves, paragraph marks, table rows and formatting changes of runs,
    /// paragraphs, sections and tables, in the body, headers, footers, notes and comments. A kind whose result is not
    /// measured against Word (cell insertions, deletions and merges, custom XML ranges, numbering changes, changes inside
    /// equations, a removed paragraph mark before a table or a section break) refuses the whole operation. Alone in its
    /// change set. DOCX only. Intent: content.
    ResolveAllRevisions { accept: bool },
    /// Accepts (`accept` true) or rejects one tracked change of the DOCX document, as Word's Review > Accept / Reject. Give either
    /// `revision_id`, an `id` of the list `docx.revisions` in the artifact's native state at the base revision, or `ranges`, selected
    /// text of the body: the selected characters of an insertion or a formatting change; a deletion, a paragraph's formatting or
    /// a table row whole. `ranges` select a paragraph mark by its paragraph's end and the next one's start; one empty range is a
    /// caret and takes the change of the character after it. A move is resolved in both places. All else keeps its bytes. A
    /// change with `refused` in the list is refused, or stays with a diagnostic when `ranges` touch others too. Alone in its
    /// change set. DOCX only. Intent: content.
    ResolveRevision {
        accept: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision_id: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ranges: Vec<TextRange>,
    },
    /// Word's Home > Borders and Home > Shading (테두리 및 음영) on DOCX paragraphs or on characters of one paragraph, written
    /// as Word 16 writes them (measured 2026-12-19). `paragraph_ids` also takes table cell ids (all cells or all paragraphs): the
    /// borders and the fill then go on those cells, in DOCX and HWPX. On whole paragraphs (`paragraph_ids`): `borders` gives sides of `w:pBdr`
    /// (single, 1/2 pt, automatic colour; 1 pt from the text above and below, 4 pt beside it) changed by `border_mode`, and
    /// `shading` a `w:shd` fill. On characters (`range`, not empty): any side gives the characters Word's box border
    /// (`w:bdr`), an empty `borders` takes it away, and `shading` fills the characters (`w:shd` in the run properties).
    /// `shading` is `#RRGGBB`, or `none` to take the fill away. Give `paragraph_ids` or `range`, and `borders` or `shading`.
    /// Refused with track changes on. Alone in its change set. DOCX only. Intent: design.
    SetBordersShading {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paragraph_ids: Vec<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<TextRange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        borders: Option<Vec<BorderSide>>,
        #[serde(default)]
        border_mode: BorderMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shading: Option<String>,
    },
    /// Word's Insert > Link on characters `range.start`..`range.end` of a DOCX paragraph: the runs go into a `w:hyperlink` to
    /// `url` (an external relationship; `w:history` on, `tooltip` as Word's ScreenTip) and take the character style
    /// "Hyperlink", which is added as Word defines it when the document lacks it. Refused with track changes on, for an empty
    /// range, and for a range that is not in plain runs of the paragraph (inside a link, field or content control). Alone in
    /// its change set. DOCX only. Intent: content.
    InsertHyperlink {
        range: TextRange,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
    },
    /// Paste of a copy from the same DOCX: `source`'s characters go in at grapheme `at` of `paragraph_id` with their formatting,
    /// links and pictures (docx `copy_text.rs`). Intent: content.
    CopyText { source: TextRange, paragraph_id: Id, at: u32 },
    /// Word's format painter carrying a list item: paragraph `paragraph_id` becomes an item of the list of paragraph
    /// `list_of`, at its level, so it numbers on from it (the same `w:numId` and `w:ilvl`). Refused when `list_of` is not a
    /// list item. DOCX, from the desktop's painter, and HWPX and HWP. Intent: design.
    JoinList { paragraph_id: Id, list_of: Id },
    /// Home > 다단계 목록 on a DOCX paragraph. With `template` (Word's Korean gallery entries 1 to 4: "1 / 1.1", "1. / 1.1.",
    /// "１ / １-１", "１ / 가)"), the paragraph becomes the item at `level` (0 to 8) of a new list of that definition, or of the
    /// list just above when that list is the same entry; without it, a list item moves to `level` of its own list (목록 수준
    /// 변경), keeping its `w:numId`. The level's number pattern and indents then apply. DOCX only. Intent: design.
    ApplyListTemplate {
        paragraph_id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        template: Option<u8>,
        #[serde(default)]
        level: u8,
    },
    /// Word's Home > 들여쓰기 늘림 (`step` 1) / 줄임 (-1), as Tab / Shift+Tab at the start of a list item: an item after the first
    /// of its list moves a level down or up, nothing past level 1 or 9; any other paragraph's left indent moves by 0.5 inch,
    /// stopping at the margin. `selection` holds the other paragraphs of a selection that starts at `paragraph_id`, in document
    /// order; Word's button then acts on the selection as a whole (record 384, measured): a selection that starts at a list's
    /// first item moves that list only, any other selection moves each of its list items a level (first items too) and leaves
    /// its other paragraphs, and a selection without list items moves each paragraph's left indent. DOCX.
    /// In HWPX and HWP it is Hangul's 한 수준 감소 (1) and 한 수준 증가 (-1) on each paragraph (record 484, measured): a number moves a
    /// level between 0 and 6, an outline paragraph takes the next or previous outline style (above `개요 1` the default style),
    /// a plain paragraph moved down becomes `개요 1`, and a bullet stays. Intent: design.
    ListIndent {
        paragraph_id: Id,
        step: i8,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        selection: Vec<Id>,
    },
    /// Word's Enter (record 386): the paragraph keeps its text before grapheme `offset`, and a new paragraph `new_paragraph_id`
    /// after it takes the rest. Both keep the paragraph's style, properties and list, except at the end of a paragraph whose
    /// style names another style to follow (`w:next`): the new paragraph then has that style and no direct properties.
    /// `new_paragraph_id` must not be in use. DOCX, and HWPX for a paragraph of a section's body or of a table cell, whose tabs,
    /// line breaks and inline objects after `offset` move to the new paragraph (Hangul's Enter: the new paragraph takes no page
    /// break, record 412), and HWP for a section's body paragraph with no control but the section and column definitions,
    /// no range tag or inline mark, whose tabs and line breaks do not all lie after `offset` (record 412). Intent: content.
    SplitParagraph { paragraph_id: Id, offset: u32, new_paragraph_id: Id },
    /// Word's Backspace at the start of `next_id` / Delete at the end of `paragraph_id` (record 386): the two paragraphs, next
    /// to each other in one body or cell, become one with the text of both. It keeps the properties of `paragraph_id`, or of
    /// `next_id` when `paragraph_id` has no text (measured); the paragraph that does not keep them is removed. DOCX, and HWPX
    /// for next paragraphs of a section's body, where Hangul's rule is the same (record 412); HWPX refuses a join that would
    /// move a tab, line break or inline object, or drop a paragraph holding a control or markup. HWP joins two body
    /// paragraphs of one section that hold no control (the first may hold the section and column definitions when it has
    /// text), range tag or inline mark, and refuses a join that would add a kind of tab or line break to the first one
    /// (record 412). Intent: content.
    MergeParagraphs { paragraph_id: Id, next_id: Id },
}
impl Operation {
    /// Every variant is listed (no wildcard): a new operation must choose its intent.
    pub fn intent(&self) -> Intent {
        match self {
            Self::SetStyle { .. } | Self::SetTextStyleRange { .. } | Self::SetNamedStyle { .. } | Self::SetGeometry { .. }
            | Self::SetParagraphFormat { .. } | Self::SetPageSetup { .. } | Self::SetTableDimensions { .. }
            | Self::ArrangePanels { .. } | Self::SetLayout { .. } | Self::SetAxisTicks { .. } | Self::SetVariantStyle { .. }
            | Self::SetPageSize { .. } | Self::SetNodeAppearance { .. } | Self::SetNodeTransform { .. } | Self::SetCanvasImageCrop { .. }
            | Self::SetCanvasTableColumnWidths { .. } | Self::SetPlotDisplay { .. } | Self::SetCanvasPageGuides { .. }
            | Self::SetFigureImageTransform { .. } | Self::SetTheme { .. } | Self::SetParagraphStyle { .. } | Self::SetBordersShading { .. }
            | Self::JoinList { .. } | Self::ApplyListTemplate { .. } | Self::ListIndent { .. } => Intent::Design,
            Self::PutToken { .. } | Self::RemoveToken { .. } | Self::SetTokenMode { .. }
            | Self::BindToken { .. } | Self::UnbindToken { .. } => Intent::Design,
            Self::SetPlot { .. } | Self::PutDataset { .. } | Self::SetFigureImageCalibration { .. } => Intent::Data,
            Self::EditOfficeObject { edit: OfficeEdit::ColumnWidth{..} | OfficeEdit::RowHeight{..} | OfficeEdit::CellFormat{..} | OfficeEdit::FreezePanes{..}
                | OfficeEdit::SetRowsHidden{..} | OfficeEdit::SetColumnsHidden{..}
                | OfficeEdit::CellIndent{..} | OfficeEdit::CellUnderline{..}, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::ClearCells { what: ClearCellsWhat::Formats, .. } | OfficeEdit::SetBorders { .. }, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::SetAutoFilter{..} | OfficeEdit::ApplyFilter{..} | OfficeEdit::ClearFilter{..} | OfficeEdit::ReapplyFilter{..}, .. } => Intent::Data,
            Self::EditOfficeObject { edit: OfficeEdit::ChartValue{..} | OfficeEdit::SetCalcMode{..} | OfficeEdit::Recalculate{..} | OfficeEdit::AddDefinedName{..} | OfficeEdit::EditDefinedName{..} | OfficeEdit::DeleteDefinedName{..} | OfficeEdit::CreateNamesFromSelection{..}, .. } => Intent::Data,
            Self::EditOfficeObject { edit: OfficeEdit::AddConditionalFormat { .. } | OfficeEdit::EditConditionalFormat { .. } | OfficeEdit::DeleteConditionalFormat { .. }
                | OfficeEdit::MoveConditionalFormat { .. } | OfficeEdit::ClearConditionalFormats { .. } | OfficeEdit::SetDataBarOptions { .. }, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::SetDataValidation { .. } | OfficeEdit::ClearDataValidation { .. }, .. } => Intent::Data,
            Self::EditOfficeObject { edit: OfficeEdit::PivotCreate { .. } | OfficeEdit::PivotSetSpec { .. } | OfficeEdit::PivotSetSource { .. } | OfficeEdit::PivotRefresh { .. } | OfficeEdit::PivotDelete { .. }, .. } => Intent::Data,
            // Content: the edits that write, move, insert or remove cell contents. A sort (SortRange) and a clear of everything
            // (ClearCells All) also move or clear cell formats: `intents` adds Design for them (`OfficeEdit::further_intents`).
            Self::EditOfficeObject { edit: OfficeEdit::CopyRange { .. } | OfficeEdit::MoveRange { .. } | OfficeEdit::AutoFill { .. } | OfficeEdit::SetSheetVisibility { .. } | OfficeEdit::SetCellText { .. }
                | OfficeEdit::ClearCells { what: ClearCellsWhat::All | ClearCellsWhat::Contents, .. } | OfficeEdit::SortRange { .. }
                | OfficeEdit::TableText { .. } | OfficeEdit::Merge { .. } | OfficeEdit::Split { .. } | OfficeEdit::InsertRows { .. }
                | OfficeEdit::DeleteRows { .. } | OfficeEdit::InsertColumns { .. } | OfficeEdit::DeleteColumns { .. }
                | OfficeEdit::InsertCells { .. } | OfficeEdit::DeleteCells { .. } | OfficeEdit::RunMacro { .. }, .. } => Intent::Content,
            Self::EditOfficeObject { edit: OfficeEdit::InsertChart { .. } | OfficeEdit::EditChart { .. } | OfficeEdit::SetChartData { .. } | OfficeEdit::SetDrawingAnchor { .. } | OfficeEdit::DeleteDrawing { .. } | OfficeEdit::InsertChartSheet { .. }, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::SetPageSetup { .. } | OfficeEdit::InsertPageBreak { .. } | OfficeEdit::RemovePageBreak { .. }
                | OfficeEdit::SetPrintArea { .. } | OfficeEdit::SetPrintTitles { .. }, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::SetSheetView { .. } | OfficeEdit::SetWindowSplit { .. } | OfficeEdit::PaintFormats { .. }
                | OfficeEdit::ApplyCellStyle { .. } | OfficeEdit::AddCellStyle { .. } | OfficeEdit::EditCellStyle { .. } | OfficeEdit::DeleteCellStyle { .. }
                | OfficeEdit::RenameCellStyle { .. } | OfficeEdit::SetTableStyle { .. } | OfficeEdit::SetTableTotalsRow { .. } | OfficeEdit::SetTableHeaderRow { .. } | OfficeEdit::SetTableFilterButton { .. }
                | OfficeEdit::IgnoreErrors { .. } | OfficeEdit::ResetIgnoredErrors, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::CreateTable { .. } | OfficeEdit::ResizeTable { .. } | OfficeEdit::SetTableTotal { .. }
                | OfficeEdit::ConvertTableToRange { .. } | OfficeEdit::RenameTable { .. }, .. } => Intent::Data,
            Self::EditOfficeObject { edit: OfficeEdit::SetTableCalculatedColumn { .. }, .. } => Intent::Data,
            // Data > Sort, Remove Duplicates, Subtotals and Text to Columns: Data edits. They also write or move cell contents or
            // formats; `intents` adds what they need (`OfficeEdit::further_intents`).
            Self::EditOfficeObject { edit: OfficeEdit::SortRangeKeys { .. } | OfficeEdit::RemoveDuplicates { .. } | OfficeEdit::Subtotal { .. }
                | OfficeEdit::TextToColumns { .. }, .. } => Intent::Data,
            // Data > Group and Ungroup, Outline > Show levels: they change which rows or columns are visible and their outline levels, as
            // hiding rows does (SetRowsHidden), and write no cell contents: Design.
            // Review > Protect and Unprotect Sheet or Workbook: they set or remove the lock settings of the file (sheetProtection,
            // workbookProtection). Cells and data stay as they are (see ProtectSheet): Design, like the other sheet settings.
            Self::EditOfficeObject { edit: OfficeEdit::OutlineGroup { .. } | OfficeEdit::OutlineShowLevels { .. } | OfficeEdit::ProtectSheet { .. }
                | OfficeEdit::UnprotectSheet { .. } | OfficeEdit::ProtectWorkbook { .. } | OfficeEdit::UnprotectWorkbook { .. }, .. } => Intent::Design,
            Self::EditOfficeObject { edit: OfficeEdit::ReplaceText { .. } | OfficeEdit::SetCellNote { .. } | OfficeEdit::DeleteCellNote { .. } | OfficeEdit::ThreadedComment { .. }, .. } => Intent::Content,
            Self::ReplaceText { .. } | Self::UpdateFields | Self::SetText { .. } | Self::AddNode { .. } | Self::RemoveNode { .. } | Self::InsertFlowBlock { .. }
            | Self::SplitParagraph { .. } | Self::MergeParagraphs { .. }
            | Self::InsertPage { .. } | Self::RemovePage { .. } | Self::DuplicatePage { .. } | Self::ReorderPages { .. } | Self::SetPageNotes { .. }
            | Self::SetCanvasBoardMemos { .. }
            | Self::SetCanvasPageSections { .. }
            | Self::ConnectDiagram { .. } | Self::AddDiagramNode { .. } | Self::AddPanel { .. } | Self::RemovePanel { .. }
            | Self::ReorderPanels { .. } | Self::SetCaption { .. } | Self::PutEvidence { .. } | Self::SetAxisLabel { .. }
            | Self::SetPanelLabel { .. } | Self::UpdateFigureLink { .. } | Self::SetInteraction { .. } | Self::SetInteractions { .. } | Self::ReplaceWebSource { .. }
            | Self::MappedWebEdit { .. } | Self::MoveNode { .. } | Self::SetZOrder { .. } | Self::SetNodeInfo { .. } | Self::ReplaceImageAsset { .. } | Self::SetNodeList { .. }
            | Self::SetCanvasTableStructure { .. } | Self::RenamePage { .. } | Self::SetPageRole { .. } | Self::SetPageLayout { .. }
            | Self::InstantiateComponent { .. } | Self::DetachInstance { .. }
            | Self::SetDiagramProvenance { .. } | Self::SetCommonLegend { .. } | Self::SetFigureVisualReview { .. }
            | Self::SetNodePath { .. } | Self::SetGroupRepeat { .. } | Self::SetGroupCondition { .. } | Self::SetStoryText { .. }
            | Self::InsertSectionBreak { .. } | Self::InsertFootnote { .. } | Self::InsertEndnote { .. } | Self::InsertBookmark { .. } | Self::InsertCrossReference { .. } | Self::InsertCaption { .. } | Self::InsertTextBox { .. } | Self::SetWatermark { .. } | Self::InsertShape { .. } | Self::SetEndnotePosition { .. } | Self::SetPageBorders { .. } | Self::SetPageColor { .. } | Self::SetTrackChanges { .. } | Self::InsertComment { .. }
            | Self::RemoveComment { .. } | Self::ReplyComment { .. } | Self::SetCommentDone { .. } | Self::InsertTableOfContents { .. } | Self::ResolveAllRevisions { .. } | Self::ResolveRevision { .. } | Self::InsertHyperlink { .. }
            | Self::CopyText { .. } => Intent::Content,
        }
    }
    /// Every intent a change set must allow for this operation: `intent()`, plus the further intents of the edit (see
    /// `OfficeEdit::further_intents`): Content for the table edits and data tools that write cell contents, and Design for the
    /// edits that write, move or clear cell formats. This is the only statement of what an operation needs.
    pub fn intents(&self) -> BTreeSet<Intent> {
        let mut intents = BTreeSet::from([self.intent()]);
        if let Self::EditOfficeObject { edit, .. } = self {
            intents.extend(edit.further_intents().iter().copied());
        }
        intents
    }
}

impl OfficeEdit {
    /// Refuses the table option that only DOCX tables have (`InsertRows::above`); the engines of the other formats call it before
    /// they read the edit.
    pub fn refuse_docx_options(&self) -> DltResult<()> {
        match self {
            OfficeEdit::InsertRows { above: true, .. } => Err(DltError::unsupported("insert_rows with above is for DOCX tables")),
            _ => Ok(()),
        }
    }

    /// Refuses the table options that only the tables of text documents have: `InsertRows::above` (DOCX) and `Split::into` (DOCX,
    /// HWPX and HWP). The slide and workbook engines call it before they read the edit.
    pub fn refuse_document_options(&self) -> DltResult<()> {
        match self {
            OfficeEdit::Split { into: Some(_), .. } => Err(DltError::unsupported("split with into (cutting an unmerged cell) is for DOCX, HWPX and HWP tables")),
            _ => self.refuse_docx_options(),
        }
    }

    /// The intents an edit needs besides its `Operation::intent`. Content: the edit writes cell contents (a table's header or totals
    /// row, its cells or name, a table created or filtered with a header row, and the data tools that write or remove cells). Design:
    /// the edit writes or clears cell formats in place, or moves rows in place (a sort, a move, a copy of formats, clearing everything,
    /// a fill, a removal of duplicate rows, a text split that sets number formats, and a subtotal's outline levels). An insert or a
    /// delete of rows, columns or cells only shifts cells: Content. Every variant is listed (no wildcard): a new edit must choose.
    fn further_intents(&self) -> &'static [Intent] {
        match self {
            OfficeEdit::SortRange { .. } | OfficeEdit::MoveRange { .. } | OfficeEdit::AutoFill { .. } | OfficeEdit::ClearCells { what: ClearCellsWhat::All, .. }
            | OfficeEdit::CopyRange { mode: CopyMode::All | CopyMode::Formats, .. } => &[Intent::Design],
            OfficeEdit::SortRangeKeys { .. } | OfficeEdit::Subtotal { .. } | OfficeEdit::RemoveDuplicates { .. } | OfficeEdit::TextToColumns { .. } => &[Intent::Content, Intent::Design],
            OfficeEdit::SetTableHeaderRow { .. } | OfficeEdit::SetTableTotalsRow { .. } | OfficeEdit::SetTableTotal { .. }
            | OfficeEdit::ResizeTable { .. } | OfficeEdit::ConvertTableToRange { .. } | OfficeEdit::RenameTable { .. }
            | OfficeEdit::SetTableCalculatedColumn { .. } | OfficeEdit::InsertChartSheet { .. }
            | OfficeEdit::PivotCreate { .. } | OfficeEdit::PivotSetSpec { .. } | OfficeEdit::PivotSetSource { .. }
            | OfficeEdit::PivotRefresh { .. } | OfficeEdit::PivotDelete { .. }
            | OfficeEdit::SetTableFilterButton { visible: true, .. } | OfficeEdit::CreateTable { header: true, .. } => &[Intent::Content],
            OfficeEdit::SetSheetVisibility { .. } | OfficeEdit::InsertChart { .. } | OfficeEdit::EditChart { .. }
            | OfficeEdit::SetChartData { .. } | OfficeEdit::SetDrawingAnchor { .. } | OfficeEdit::DeleteDrawing { .. }
            | OfficeEdit::ClearCells { what: ClearCellsWhat::Contents | ClearCellsWhat::Formats, .. }
            | OfficeEdit::OutlineGroup { .. } | OfficeEdit::OutlineShowLevels { .. } | OfficeEdit::ProtectSheet { .. }
            | OfficeEdit::UnprotectSheet { .. } | OfficeEdit::ProtectWorkbook { .. } | OfficeEdit::UnprotectWorkbook { .. }
            | OfficeEdit::CopyRange { mode: CopyMode::Values, .. } | OfficeEdit::SetBorders { .. }
            | OfficeEdit::TableText { .. } | OfficeEdit::Merge { .. } | OfficeEdit::Split { .. }
            | OfficeEdit::ColumnWidth { .. } | OfficeEdit::RowHeight { .. } | OfficeEdit::SetRowsHidden { .. } | OfficeEdit::SetColumnsHidden { .. }
            | OfficeEdit::InsertRows { .. } | OfficeEdit::DeleteRows { .. } | OfficeEdit::InsertColumns { .. } | OfficeEdit::DeleteColumns { .. }
            | OfficeEdit::FreezePanes { .. } | OfficeEdit::CellFormat { .. } | OfficeEdit::CellIndent { .. } | OfficeEdit::CellUnderline { .. }
            | OfficeEdit::InsertCells { .. } | OfficeEdit::DeleteCells { .. }
            | OfficeEdit::SetAutoFilter { .. } | OfficeEdit::ApplyFilter { .. } | OfficeEdit::ClearFilter { .. } | OfficeEdit::ReapplyFilter { .. }
            | OfficeEdit::ChartValue { .. } | OfficeEdit::RunMacro { .. }
            | OfficeEdit::SetPageSetup { .. } | OfficeEdit::InsertPageBreak { .. } | OfficeEdit::RemovePageBreak { .. }
            | OfficeEdit::SetPrintArea { .. } | OfficeEdit::SetPrintTitles { .. }
            | OfficeEdit::AddConditionalFormat { .. } | OfficeEdit::EditConditionalFormat { .. } | OfficeEdit::DeleteConditionalFormat { .. }
            | OfficeEdit::MoveConditionalFormat { .. } | OfficeEdit::ClearConditionalFormats { .. } | OfficeEdit::SetDataBarOptions { .. }
            | OfficeEdit::SetDataValidation { .. } | OfficeEdit::ClearDataValidation { .. } | OfficeEdit::SetCellText { .. }
            | OfficeEdit::SetCalcMode { .. } | OfficeEdit::Recalculate { .. } | OfficeEdit::AddDefinedName { .. }
            | OfficeEdit::EditDefinedName { .. } | OfficeEdit::DeleteDefinedName { .. } | OfficeEdit::CreateNamesFromSelection { .. }
            | OfficeEdit::SetSheetView { .. } | OfficeEdit::SetWindowSplit { .. } | OfficeEdit::PaintFormats { .. }
            | OfficeEdit::ApplyCellStyle { .. } | OfficeEdit::AddCellStyle { .. } | OfficeEdit::EditCellStyle { .. }
            | OfficeEdit::DeleteCellStyle { .. } | OfficeEdit::RenameCellStyle { .. } | OfficeEdit::SetTableStyle { .. }
            | OfficeEdit::ReplaceText { .. } | OfficeEdit::SetCellNote { .. } | OfficeEdit::DeleteCellNote { .. } | OfficeEdit::ThreadedComment { .. } | OfficeEdit::IgnoreErrors { .. } | OfficeEdit::ResetIgnoredErrors
            | OfficeEdit::SetTableFilterButton { visible: false, .. } | OfficeEdit::CreateTable { header: false, .. } => &[],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChangeGroupMember { pub artifact_id: Id, pub revision: Revision, pub changed_ids: Vec<Id> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChangeGroup { pub group_id: Id, pub members: Vec<ChangeGroupMember> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChangeResult {
    pub request_id: Id, pub artifact_id: Id, pub revision: Revision, pub changed_ids: Vec<Id>, pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub group: Option<ChangeGroup>,
}
/// Publishes or unpublishes the Canvas artifact as a workspace-shared design system.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DesignSystemPublishRequest {
    pub request_id: Id, pub actor: String, pub workspace_id: Id, pub artifact_id: Id,
    pub expected_revision: Revision, pub publish: bool, pub allowed_intents: BTreeSet<Intent>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DesignSystemSummary { pub artifact_id: Id, pub title: String, pub revision: Revision }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DesignSystemListResult { pub systems: Vec<DesignSystemSummary> }
/// Links or detaches a consumer from a published design system. `design_system: null` detaches.
/// `direct_formatting` says what a link does with the consumer's direct formatting; a consumer other
/// than Canvas or WebCode is refused without it, and a detach takes none.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DesignSystemSetRequest {
    pub request_id: Id, pub actor: String, pub workspace_id: Id, pub artifact_id: Id,
    pub expected_revision: Revision, #[serde(default)] pub design_system: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub expected_system_revision: Option<Revision>,
    pub allowed_intents: BTreeSet<Intent>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub direct_formatting: Option<design_policy::DirectFormattingPolicy>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HistoryRequest { pub request_id: Id, pub actor: String, pub workspace_id: Id, pub artifact_id: Id, pub expected_revision: Revision, pub allowed_intents: BTreeSet<Intent>, pub job_ref: Option<JobRef> }
/// P1 `history.undo_change`: takes back one committed change batch. `change_id` is that change's
/// `request_id` (ChangeResult.request_id, or `request_id` of its `artifact.changed` event). Refused
/// when a later change that is still in effect changed the same ids.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UndoChangeRequest { pub request_id: Id, pub actor: String, pub workspace_id: Id, pub artifact_id: Id, pub expected_revision: Revision, pub change_id: Id, pub allowed_intents: BTreeSet<Intent>, #[serde(default)] pub job_ref: Option<JobRef> }
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContentDigest { pub content: String, pub data: String }
#[derive(Debug, Clone)]
pub struct PreparedChange { pub artifact: Artifact, pub changed_ids: Vec<Id>, pub diagnostics: Vec<Diagnostic> }

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateRequest { pub kind: ArtifactKind, pub title: String, pub size: Option<Size>, pub template: Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateArtifactRequest { pub request_id: Id, pub actor: String, #[serde(flatten)] pub options: CreateRequest }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OpenInput { pub kind: ArtifactKind, pub title: String, pub asset: AssetRef }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OpenRequest { pub request_id: Id, pub actor: String, pub path: String, pub kind: Option<ArtifactKind> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SaveRequest {
    pub request_id: Id, pub artifact_id: Id, pub expected_revision: Revision,
    /// Absolute destination. Omit in a project to save in its artifacts folder.
    #[serde(default)] pub target_path: String,
    #[serde(default)] pub overwrite: bool, pub expected_target_hash: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SaveState { pub artifact_id: Id, pub workspace_revision: Revision, pub saved_revision: Option<Revision>, pub target_path: Option<String>, pub target_hash: Option<String>, pub dirty: bool, pub externally_modified: bool }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Editability { None, Vector, Objects, NativeData }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderProfile { pub dpi: u32, pub transparent: bool }
impl Default for RenderProfile { fn default() -> Self { Self { dpi: 144, transparent: false } } }
/// `render.chart` (the desktop's grid and chart sheet): one chart drawing of a workbook as a PNG of the chart's own size. `sheet`
/// and `drawing` are zero-based indices into the workbook at `expected_revision`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChartImageRequest {
    pub artifact_id: Id, pub expected_revision: Revision, pub sheet: u32, pub drawing: u32, #[serde(default)] pub profile: RenderProfile,
}
/// The answer of `render.chart`: the PNG in `asset`, drawn from the workbook at `revision`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChartImage { pub revision: Revision, pub asset: AssetRef }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportRequest {
    pub artifact_id: Id, pub expected_revision: Revision, pub format: String, pub required_editability: Editability, #[serde(default)] pub allowed_losses: Vec<String>, #[serde(default)] pub profile: RenderProfile, #[serde(default)] pub page_indices: Option<Vec<u32>>,
    /// P1 (export selection): only these nodes, the page cropped to their union bounds and every
    /// other node left out. The core passes it only to an engine whose `exports_nodes(format)` is
    /// true and refuses it (UNSUPPORTED_OPERATION, naming the format) otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub node_ids: Option<Vec<Id>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportFileRequest {
    pub request_id: Id, pub options: ExportRequest, pub target_path: String, #[serde(default)] pub overwrite: bool, pub expected_target_hash: Option<String>,
    /// P1: `Some(true)` encodes and reports editability and losses without writing a file, storing
    /// a receipt or an event (result: ExportDryRun). `target_path` may be empty; when given it is
    /// checked like a real export. None / Some(false): the normal export.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub dry_run: Option<bool>,
}
/// P1 result of `artifact.export` with `dry_run: true`. `losses` are the blocking diagnostics not
/// in `allowed_losses` plus `editability_below_required`; a real export with the same options
/// writes the file exactly when `losses` is empty.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportDryRun {
    pub dry_run: bool, pub artifact_id: Id, pub revision: Revision, pub format: String, pub mime: String, pub bytes: u64,
    pub editability: Editability, pub losses: Vec<Diagnostic>, pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub target_path: Option<String>,
}
#[derive(Debug, Clone)]
pub struct EncodedOutput { pub bytes: Vec<u8>, pub mime: String, pub editability: Editability, pub diagnostics: Vec<Diagnostic> }
/// [`RenderProvider::raster_region`]: `width` by `height` pixels, row by row, 4 bytes each (RGBA, alpha premultiplied).
#[derive(Debug, Clone)]
pub struct RasterPixels { pub width: u32, pub height: u32, pub rgba_premultiplied: Vec<u8>, pub diagnostics: Vec<Diagnostic> }
/// `pixels.format` of a `render.pixels` answer: the bytes of [`RasterPixels::rgba_premultiplied`].
pub const RASTER_PIXEL_FORMAT: &str = "rgba8_premultiplied";
/// The most bytes of one `render.pixels` answer: the core refuses a larger render, and a client closes a connection that sends more.
pub const MAX_RASTER_PIXEL_BYTES: usize = 1 << 30;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceRegion { pub node_id: Id, pub bounds: Rect, pub logical_range: Option<TextRange>, #[serde(default)] pub grapheme_rects: Vec<Rect> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextPosition { pub paragraph_id: Id, pub grapheme_index: u32, pub trailing: bool }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HitTestResult { pub node_id: Id, pub position: Option<TextPosition> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[expect(clippy::large_enum_variant, reason = "Text holds a public ShapedText and boxing it adds a heap allocation per rendered line")]
pub enum Primitive {
    /// One visual line; origin is the aligned baseline in page EMU, shaped glyphs are relative.
    Text { node_id: Id, bounds: Rect, origin: Point, text: String, style: Style, shaped: ShapedText },
    Shape { node_id: Id, bounds: Rect, shape: String, style: Style },
    Line { node_id: Id, from: Point, to: Point, style: Style, arrow: bool },
    Image {
        node_id: Id, bounds: Rect, asset: AssetRef,
        /// P1: how the picture fills `bounds` (None = stretched to bounds, the v1.1 drawing).
        #[serde(default, skip_serializing_if = "Option::is_none")] fit: Option<ImageFit>,
        /// Source-pixel window to draw before applying `fit`; None uses the complete source image.
        #[serde(default, skip_serializing_if = "Option::is_none")] image_crop_pixel_rect: Option<PixelRect>,
        /// P1: opacity, corner radius (as clip) and shadows of the picture; None = none.
        #[serde(default, skip_serializing_if = "Option::is_none")] style: Option<Style>,
    },
    /// v1.2: `path.view_box` is mapped onto `bounds`.
    Path { node_id: Id, bounds: Rect, path: PathSpec, style: Style },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderPage {
    pub id: Id, pub page_index: u32, pub size: Size, pub primitives: Vec<Primitive>, pub source_map: Vec<SourceRegion>,
    /// Nodes rotated or mirrored about the centre of their bounds. Empty (left out of JSON) on a page without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_transforms: Vec<NodeTransform>,
    /// Nodes whose primitives are drawn only inside a rectangle. Empty (left out of JSON) on a page without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_clips: Vec<NodeClip>,
}
/// What a node's primitives draw outside `rect` is not shown. `rect` is page EMU in the node's layout frame (before its
/// `node_transforms` turn). Several entries for one node intersect; an empty rect hides the node's primitives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NodeClip {
    pub node_id: Id,
    pub rect: Rect,
}
/// Rotation and mirroring of one node's primitives. The renderer applies the mirror first, then the clockwise rotation, both
/// about the centre of `bounds` (page EMU). A node with neither has no entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NodeTransform {
    pub node_id: Id,
    pub bounds: Rect,
    /// Clockwise, in millidegrees (degrees × 1000).
    pub rotation_millidegrees: i32,
    pub flip_h: bool,
    pub flip_v: bool,
}
/// A clickable node region for formats that write link annotations; bounds use absolute page EMU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SceneLink {
    pub page_id: Id,
    pub node_id: Id,
    pub bounds: Rect,
    #[serde(deserialize_with = "deserialize_interaction_url")]
    #[schemars(with = "String")]
    pub url: String,
}
impl SceneLink {
    /// Checks an in-memory link, including links built without deserializing JSON.
    pub fn check(&self) -> DltResult<()> {
        if self.node_id.is_empty() { return Err(DltError::invalid("scene link node_id must not be empty")); }
        check_interaction_url(&self.url)?;
        if self.bounds.width < 0 || self.bounds.height < 0 {
            return Err(DltError::invalid(format!("scene link node {} has a negative bounds size", self.node_id)));
        }
        self.bounds.x.checked_add(self.bounds.width).ok_or_else(|| DltError::invalid(format!("scene link node {} bounds x + width overflows", self.node_id)))?;
        self.bounds.y.checked_add(self.bounds.height).ok_or_else(|| DltError::invalid(format!("scene link node {} bounds y + height overflows", self.node_id)))?;
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderScene {
    pub pages: Vec<RenderPage>,
    pub font_fingerprint: String,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<SceneLink>,
}
impl RenderScene {
    /// Checks links against the complete scene. An empty list does not add requirements to old scenes.
    pub fn check_links(&self) -> DltResult<()> {
        if self.links.is_empty() { return Ok(()); }
        let mut page_ids = BTreeSet::new();
        for page in &self.pages {
            if !page_ids.insert(page.id.as_str()) {
                return Err(DltError::invalid(format!("render scene has duplicate page id {}", page.id)));
            }
        }
        for link in &self.links {
            link.check()?;
            if !page_ids.contains(link.page_id.as_str()) {
                return Err(DltError::invalid(format!("render link node {} refers to missing page {}", link.node_id, link.page_id)));
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GlyphMetric { pub glyph_id: u32, pub font_key: String, pub position: Point, pub advance_x: i64, pub grapheme_start: u32, pub grapheme_end: u32 }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FontFaceRef { pub key: String, pub file_sha256: String, pub face_index: u32, pub postscript_name: String, pub family: String, pub variations: BTreeMap<String, String> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShapedText { pub size: Size, pub baseline: i64, pub ascent: i64, pub descent: i64, pub line_gap: i64, pub cap_height: i64, pub glyphs: Vec<GlyphMetric>, pub caret_x: Vec<i64>, pub grapheme_rects: Vec<Rect>, pub fonts_used: Vec<FontFaceRef>, pub missing_glyphs: Vec<String>,
    /// OS/2 `usWinDescent` (the largest of the faces used): the descent Word puts under the baseline of a DOCX line. 0 when
    /// unknown, which keeps the layout's own rule.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub win_descent: i64,
    /// Word's line height for the faces used when one of them is East Asian (claims a Japanese, Chinese or Korean code page): 1.3
    /// times its OS/2 Windows height, or the other faces' own line height when larger; and for a Word run (`TextShaping::word_fonts`)
    /// drawn in several faces, the largest of their own lines, or in a Latin face whose Word line is not its own (the larger of its
    /// Windows height and its own line; its typo line with USE_TYPO_METRICS). 0 otherwise. Only DOCX layout takes it
    /// (docs/office/word-ealine-model.md §4.1, §6.1, word-font-model.md §4.3).
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub east_asian_line: i64,
    /// The depth under the baseline of that line: the font's `usWinDescent` and half the added space (the typo descender of a Latin
    /// face with USE_TYPO_METRICS). 0 with `east_asian_line`.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub east_asian_depth: i64,
    /// The superscript and subscript values of the text's first face (OS/2), at the shaped size: what Word draws a
    /// `w:vertAlign` run with (docs/office/word-vertalign-model.md). None when the face has no OS/2 table or is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scripts: Option<ScriptMetrics>,
    /// The space Word puts between East Asian and Latin text after each grapheme (`TextShaping::east_asian_letter_spacing`,
    /// `east_asian_digit_spacing`), already in `caret_x`; empty when the text has none. A squeezed DOCX line gives part of it up
    /// (docs/office/word-justify-model.md §3.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub east_asian_spacing: Vec<i64> }
/// A face's OS/2 superscript and subscript values scaled to a font size (EMU): the vertical size and the offset from the
/// baseline (up for the superscript, down for the subscript), and `usWinAscent`. `device`: the face's Windows GDI ascent,
/// descent and external leading at 600 dpi for the font size (pixels per em the size in 1/600 in, half up), in EMU of 1/600 in;
/// Word 16 raises and lowers a script run by them (docs/office/word-vertalign-model.md §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScriptMetrics { pub superscript_size: i64, pub superscript_offset: i64, pub subscript_size: i64, pub subscript_offset: i64, pub win_ascent: i64,
    #[serde(default)]
    pub device: [i64; 3] }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderSnapshot { pub id: Id, pub artifact_id: Id, pub revision: Revision, pub profile: RenderProfile, pub scene: RenderScene, pub preview: Option<AssetRef>, pub preview_transform: Option<ViewTransform> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderRequest {
    pub artifact_id: Id, pub expected_revision: Revision, #[serde(default)] pub page_index: u32, #[serde(default)] pub profile: RenderProfile,
    /// P1: only this page-EMU rectangle, at `profile.dpi` (sharp board tiles, thumbnails). It must
    /// lie inside the page. The snapshot's `preview_transform.crop` is this rectangle, so hit tests
    /// on the region image map to page EMU. None = the whole page.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub region: Option<Rect>,
    /// P1 (GUI selection outlines): the snapshot's `scene.metadata["node_frames"]` holds the
    /// laid-out frame of every node (`{node_id: Rect}`, absolute page EMU) from an engine that
    /// knows them (`EngineAdapter::layout_with_node_frames`). false = the scene of `layout`.
    #[serde(default, skip_serializing_if = "is_false")] pub include_node_frames: bool,
}
fn is_false(value: &bool) -> bool { !*value }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextSnapshot {
    pub workspace_id: Id, pub artifact_id: Id, pub revision: Revision, pub view_id: Id, pub selection: Selection, pub visible_page: u32,
    pub selected_properties: Value, pub capabilities: CapabilityReport,
    /// Forward-compatible, string-keyed capabilities that old ContextSnapshot readers may ignore.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub capability_extensions: CapabilityExtensions,
    pub render_snapshot: Option<RenderSnapshot>, pub view_transform: Option<ViewTransform>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub struct ScreenPoint { pub x_micropx: i64, pub y_micropx: i64 }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ViewTransform { pub id: Id, pub dpi: u32, pub zoom_milli: u32, pub offset_x_micropx: i64, pub offset_y_micropx: i64, pub crop: Option<Rect> }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderQuery { pub artifact_id: Id, pub snapshot_id: Id, pub view_id: Option<Id>, pub transform_id: Id, pub page_index: u32, pub query: RenderQueryKind }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderQueryKind { HitTest { point: ScreenPoint }, Caret { position: TextPosition }, Selection { range: TextRange } }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SelectionRequest { pub artifact_id: Id, pub expected_revision: Revision, pub view_id: Id, pub selection: Selection, pub visible_page: u32 }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReservationRequest { pub artifact_id: Id, pub expected_revision: Revision, pub view_id: Id, pub owner: String, pub node_ids: Vec<Id> }
pub trait RenderProvider: Send + Sync {
    /// Shape a single visual line. Wrapping/pagination belong to canvas/flow/figure layout.
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText>;
    fn measure_text(&self, text: &str, style: &Style) -> DltResult<Size> { Ok(self.shape_text(text, style)?.size) }
    /// `RenderScene.links` are page-EMU click regions. PDF output uses URI-only link annotations for
    /// links on pages it emits; links for other pages are ignored. PNG/SVG may ignore links. A PDF
    /// region carrying links must be refused until the annotations can be clipped to that region.
    fn encode(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, assets: &dyn AssetStore) -> DltResult<EncodedOutput>;
    /// P1 (`RenderRequest.region`): `None` is exactly `encode`. `Some(region)`: like `encode` for the
    /// single page of `scene`, but the output covers only `region` (page EMU, inside the page,
    /// checked by the core): `pixels(region.width, dpi)` by `pixels(region.height, dpi)` pixels,
    /// output pixel (px, py) showing page point (region.x + px * EMU_PER_INCH / dpi,
    /// region.y + py * EMU_PER_INCH / dpi), the whole-page mapping moved by the region origin. The
    /// default refuses a region, so a renderer without region support answers render.get with a
    /// region with UNSUPPORTED_OPERATION.
    fn encode_region(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        match region {
            None => self.encode(scene, format, profile, assets),
            Some(_) => Err(DltError::unsupported("this renderer does not render page regions")),
        }
    }
    /// The pixels `encode_region` would write to a PNG, before PNG encoding: for the desktop's previews, which go to a texture
    /// on the same machine (68i). The default refuses; the core then answers only PNG previews.
    fn raster_region(&self, scene: &RenderScene, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<RasterPixels> {
        let _ = (scene, profile, region, assets);
        Err(DltError::unsupported("this renderer does not return raw pixels"))
    }
    /// Fingerprint of available font configuration, not a claim about fonts used in a scene.
    fn font_catalog_fingerprint(&self) -> String;
    fn available_fonts(&self) -> Vec<String>;
    fn hit_test(&self, page: &RenderPage, point: Point) -> DltResult<Option<HitTestResult>>;
    fn caret_rect(&self, page: &RenderPage, position: &TextPosition) -> DltResult<Rect>;
    fn selection_rects(&self, page: &RenderPage, range: &TextRange) -> DltResult<Vec<Rect>>;
    /// DOCX equations: the OpenType MATH data of the face `style` names. None when the face has none (the default).
    fn math_font(&self, _style: &Style) -> Option<MathFont> { None }
    /// The ink of the glyphs of `shaped` (shaped in `style`): how far it reaches above and below the baseline, EMU. None when not known.
    fn ink_extent(&self, _shaped: &ShapedText, _style: &Style) -> Option<(i64, i64)> { None }
    /// DOCX equations: the single glyph `text` in the face of `style`, as the first OpenType MATH vertical variant whose height reaches
    /// `min_height` (EMU), or the largest one. None when the face has no variants for it (the default).
    fn math_variant(&self, _text: &str, _style: &Style, _min_height: i64) -> Option<ShapedText> { None }
    /// The outlines of the glyphs of `shaped` (shaped in `style`) at `style.font_size`, for text a format draws as a shape (DOCX VML
    /// WordArt): EMU from the pen's start on the baseline, y down. None when not known (the default).
    fn glyph_outlines(&self, _shaped: &ShapedText, _style: &Style) -> Option<Vec<PathCommand>> { None }
}
pub struct EngineContext<'a> { pub assets: &'a dyn AssetStore, pub renderer: &'a dyn RenderProvider }
pub trait EngineAdapter: Send + Sync {
    fn office_objects(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<Vec<OfficeObject>> {
        Err(DltError::unsupported("this artifact has no native Office objects"))
    }
    /// One query of 수식 계산 (`artifact.inspect` with `evaluate_step`). Read only.
    fn evaluate_step(&self, _artifact: &Artifact, _context: &EngineContext<'_>, _request: &WorkbookEvaluateStep) -> DltResult<WorkbookEvaluateStepResult> {
        Err(DltError::unsupported("this artifact has no formula steps"))
    }
    fn id(&self) -> &'static str;
    fn kinds(&self) -> Vec<ArtifactKind>;
    fn create(&self, request: &CreateRequest, context: &EngineContext<'_>) -> DltResult<Artifact>;
    fn open(&self, input: &OpenInput, context: &EngineContext<'_>) -> DltResult<Artifact>;
    fn capabilities(&self, artifact: &Artifact) -> CapabilityReport;
    /// Snapshot features this engine understands. Required rather than default-empty so an engine
    /// cannot accidentally advertise newer persisted fields as safe to an older core.
    fn supported_persisted_features(&self) -> BTreeSet<String>;
    /// Snapshot features used by this Artifact, including references stored at Artifact level.
    /// Return an error if this engine cannot classify a value; do not silently omit it.
    fn persisted_features(&self, artifact: &Artifact) -> DltResult<BTreeSet<String>>;
    /// Token definitions exposed by a published design system. Default: unsupported.
    fn design_tokens(&self, artifact: &Artifact) -> DltResult<BTreeMap<String, TokenDef>> {
        let _ = artifact;
        Err(DltError::unsupported("this engine does not publish design-system tokens"))
    }
    /// Read-only validation that a consumer snapshot's resolved values match its pinned shared tokens.
    /// Core uses this before creating a new synchronized candidate; default engines refuse.
    fn validate_shared_design_system_snapshot(
        &self,
        artifact: &Artifact,
        tokens: &BTreeMap<String, TokenDef>,
    ) -> DltResult<()> {
        let _ = (artifact, tokens);
        Err(DltError::unsupported("this engine does not validate shared design-system snapshots"))
    }
    /// Synchronizes shared token references in a Canvas artifact. The optional reference selects
    /// the exact publisher revision; None detaches shared bindings while retaining resolved values.
    /// Implementations return an independent candidate and must not mutate `artifact`. Default: unsupported.
    fn sync_design_system(
        &self,
        artifact: &Artifact,
        tokens: &BTreeMap<String, TokenDef>,
        design_system: Option<&DesignSystemRef>,
    ) -> DltResult<PreparedChange> {
        let _ = (artifact, tokens, design_system);
        Err(DltError::unsupported("this engine does not synchronize shared design-system tokens"))
    }
    /// `sync_design_system` with the direct-formatting policy stated; the same contract applies.
    /// `Keep` calls `sync_design_system`, so an engine without it stays unsupported. `Clear` is
    /// unsupported unless the engine overrides this method to remove direct formatting.
    fn sync_design_system_with_policy(
        &self,
        artifact: &Artifact,
        tokens: &BTreeMap<String, TokenDef>,
        design_system: Option<&DesignSystemRef>,
        direct_formatting: design_policy::DirectFormattingPolicy,
    ) -> DltResult<PreparedChange> {
        match direct_formatting {
            design_policy::DirectFormattingPolicy::Keep => self.sync_design_system(artifact, tokens, design_system),
            design_policy::DirectFormattingPolicy::Clear => {
                Err(DltError::unsupported("this engine does not clear direct formatting when synchronizing design-system tokens"))
            }
        }
    }
    /// `sync_design_system_with_policy` with the engine context, for engines whose sync reads the
    /// native source (DOCX, HWPX). Core calls this one; the default delegates without the context.
    fn sync_design_system_in_context(
        &self,
        artifact: &Artifact,
        tokens: &BTreeMap<String, TokenDef>,
        design_system: Option<&DesignSystemRef>,
        direct_formatting: design_policy::DirectFormattingPolicy,
        context: &EngineContext<'_>,
    ) -> DltResult<PreparedChange> {
        let _ = context;
        self.sync_design_system_with_policy(artifact, tokens, design_system, direct_formatting)
    }
    /// String-keyed runtime capabilities kept outside the persisted Feature map for forward-compatible discovery.
    /// Canvas-only extensions explicitly report Unsupported on other engines.
    fn capability_extensions(&self, _artifact: &Artifact) -> CapabilityExtensions {
        BTreeMap::from([(
            CAPABILITY_EXTENSION_LISTS.to_string(),
            FeatureSupport {
                read: Support::Unsupported,
                render: Support::Unsupported,
                edit: Support::Unsupported,
                preserve: Support::Unsupported,
                write: Support::Unsupported,
                reason: "Canvas text lists are not supported by this engine".into(),
            },
        ), (
            CAPABILITY_EXTENSION_DESIGN_TOKENS.to_string(),
            FeatureSupport {
                read: Support::Unsupported,
                render: Support::Unsupported,
                edit: Support::Unsupported,
                preserve: Support::Unsupported,
                write: Support::Unsupported,
                reason: "local Canvas design tokens are not supported by this engine".into(),
            },
        )])
    }
    fn inspect(&self, artifact: &Artifact, node_ids: &[Id]) -> DltResult<Value>;
    /// Refuse reads whose original native source is protected or otherwise unsafe to expose.
    /// Core calls this before returning a public snapshot or asking the engine to inspect nodes.
    fn validate_read_source(&self, _artifact: &Artifact, _context: &EngineContext<'_>) -> DltResult<()> { Ok(()) }
    fn prepare_change(&self, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> DltResult<PreparedChange>;
    fn validate(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic>;
    /// Blocking-only validation used when checking whether a change introduces new blocking errors
    /// relative to the base revision. Engines override this to skip non-blocking design-quality
    /// warnings and unnecessary full passes.
    fn validate_blocking(&self, artifact: &Artifact, context: &EngineContext<'_>) -> Vec<Diagnostic> {
        self.validate(artifact, context)
    }
    fn content_digest(&self, artifact: &Artifact) -> DltResult<ContentDigest>;
    fn layout(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene>;
    /// P1 (GUI selection outlines, `RenderRequest.include_node_frames`): `layout` plus
    /// `metadata["node_frames"]` = `{node_id: Rect}` (absolute page EMU) of every laid-out node.
    /// Default: `layout`, without frames.
    fn layout_with_node_frames(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<RenderScene> { self.layout(artifact, context) }
    fn encode_native(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<EncodedOutput>;
    /// Reparse output and compare immutable parts, protected regions, and semantic content.
    fn verify_saved(&self, artifact: &Artifact, bytes: &[u8], context: &EngineContext<'_>) -> DltResult<PreservationVerification>;
    fn export(&self, artifact: &Artifact, request: &ExportRequest, context: &EngineContext<'_>) -> DltResult<EncodedOutput>;
    fn snapshot(&self, artifact: &Artifact) -> DltResult<Vec<u8>> { serde_json::to_vec(artifact).map_err(|e| DltError::invalid(e.to_string())) }
    fn restore(&self, bytes: &[u8]) -> DltResult<Artifact> { serde_json::from_slice(bytes).map_err(|e| DltError::invalid(e.to_string())) }
    /// P1: the templates `create` accepts in `CreateRequest.template` (home tiles,
    /// `templates.list`, `templates.preview`). `create` with one of them must be deterministic in
    /// everything that is drawn. Default: none.
    fn templates(&self) -> Vec<TemplateInfo> { Vec::new() }
    /// P1: true when `export` honors `ExportRequest.node_ids` for `format` (lower-case): only those
    /// nodes (and what they contain) are drawn, the page cropped to their union bounds. Default:
    /// false, so the core refuses node exports for the engine instead of exporting everything.
    fn exports_nodes(&self, format: &str) -> bool { let _ = format; false }
    /// P1 `flow.styles`: the named styles of a flow document (DOCX styles.xml, HWPX/HWP style
    /// tables), in document order. Read-only and not part of the artifact JSON, so `inspect` and
    /// snapshots stay as they are. Default: UNSUPPORTED_OPERATION.
    fn flow_styles(&self, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<FlowStyleInfo>> {
        let _ = (artifact, context);
        Err(DltError::unsupported("this engine does not list flow styles"))
    }
}

/// P1 `flow.styles`: one named style of a flow document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FlowStyleInfo {
    /// The style id the document uses (DOCX `w:styleId`).
    pub id: String,
    pub kind: FlowStyleKind,
    /// The name people see (DOCX `w:name`), when the document has one.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub display_name: Option<String>,
    /// In the quick style gallery (DOCX `w:qFormat`).
    pub quick: bool,
    /// Hidden from style lists (DOCX `w:semiHidden` or `w:hidden`).
    pub hidden: bool,
    /// One of the application's built-in styles, not defined by the user (DOCX: no `w:customStyle="1"`).
    pub builtin: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlowStyleKind { Paragraph, Character, Table, Numbering }

/// P1: one template an engine creates artifacts from (`EngineAdapter::templates`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TemplateInfo {
    /// The `CreateRequest.template` value.
    pub id: String,
    pub kind: ArtifactKind,
    pub title: String,
    /// `FramePreset.id` of its first page, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub preset: Option<String>,
    /// `CreateRequest.size` to create it with; None = the engine's default.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub size: Option<Size>,
}

/// P1 `templates.preview` params. `kind` only when two kinds share the template id; `preset` (one
/// the template lists) or `size` picks the size it is created at, neither = the engine's default.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemplatePreviewRequest {
    #[serde(default)] pub kind: Option<ArtifactKind>,
    pub template: String,
    /// 1..=9600.
    pub dpi: u32,
    #[serde(default)] pub preset: Option<String>,
    #[serde(default)] pub size: Option<Size>,
}
/// P1 `templates.preview` result: page 0 as a stored PNG asset.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemplatePreview {
    pub kind: ArtifactKind, pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub preset: Option<String>,
    pub dpi: u32, pub asset: AssetRef, pub page_size: Size,
}

/// P1 `clients.list`: one connection to the workspace host. A job connection sees only names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub connection_id: Option<String>,
    /// gui, bridge or cli.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub role: Option<String>,
    /// MCP `clientInfo.name` (or the name the host knows for the connection).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub client_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub client_version: Option<String>,
    /// A job-bound connection: its job and the job's runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub job_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub runtime: Option<String>,
    /// When the host reported the connection, Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub connected_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus { Queued, Running, Validating, Completed, Canceled, Failed, Conflict }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Job {
    pub id: Id, pub attempt_id: Id, pub artifact_id: Id, pub base_revision: Revision, pub status: JobStatus, pub allowed_intents: BTreeSet<Intent>, pub model: String, pub effort: String, pub error: Option<DltError>,
    /// P1: the runtime that runs the job (JobStartRequest.runtime, e.g. "claude", "codex").
    #[serde(default, skip_serializing_if = "String::is_empty")] pub runtime: String,
    /// P1: the nodes the job works on (JobStartRequest.target_ids); empty = the whole artifact.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub target_ids: Vec<Id>,
    /// P1: MCP `clientInfo.name` of the current attempt's connection (`job.set_client`), once it connected.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub client_name: Option<String>,
    /// The number of the current attempt (`attempt_id`): 1 for the job's first, one more for each `job.resume`. A client
    /// tells a late answer of an attempt a resume replaced by it, since attempt ids carry no order. Absent from a host that
    /// does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub attempt_seq: Option<u64>,
}
/// Exact Figure revision a user explicitly approved as a source for an AI job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FigureRevisionRef { pub figure_id: Id, pub figure_revision: Revision }
pub const MAX_JOB_FIGURE_REFS: usize = 128;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobStartRequest {
    pub request_id: Id,
    /// With `create`: empty (the new artifact's id is in the resulting Job), base_revision 0.
    #[serde(default)] pub artifact_id: Id,
    #[serde(default)] pub base_revision: Revision,
    pub allowed_intents: BTreeSet<Intent>, pub runtime: String, pub model: String, pub effort: String, pub prompt: String, #[serde(default)] pub source_refs: Vec<AssetRef>,
    /// Exact Figure revisions approved by the job starter. Asset `source_refs` alone never grants Figure identity access.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 128))]
    pub figure_refs: Vec<FigureRevisionRef>,
    /// P1: nodes of the artifact the job works on (the request's target chips). Each must exist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub target_ids: Vec<Id>,
    /// P1: create the artifact and start the job in one commit (home "create + request"): both
    /// exist afterwards or neither does. `artifact_id` must be empty and `base_revision` 0.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub create: Option<JobCreate>,
}
/// The artifact `job.start` creates (the `artifact.create` params without `request_id`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobCreate { pub actor: String, #[serde(flatten)] pub options: CreateRequest }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RpcRequest { pub protocol_version: u32, pub id: String, pub method: String, #[serde(default)] pub params: Value }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RpcResponse { pub protocol_version: u32, pub id: String, pub result: Option<Value>, pub error: Option<DltError> }
impl RpcResponse {
    pub fn success(id: String, result: Value) -> Self { Self { protocol_version: PROTOCOL_VERSION, id, result: Some(result), error: None } }
    pub fn failure(id: String, error: DltError) -> Self { Self { protocol_version: PROTOCOL_VERSION, id, result: None, error: Some(error) } }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CoreEvent { pub protocol_version: u32, pub event_seq: u64, pub artifact_id: Option<Id>, pub revision: Option<Revision>, pub event: String, pub detail: Value }
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcMessage { Request(RpcRequest), Response(RpcResponse), Event(CoreEvent) }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PresetFamily { Screen, Print, Social, Ad, Slide }
/// The unit a preset is naturally measured in (display only; sizes are EMU).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NaturalUnit { Px, Mm, In, Pt }
/// A frame (page) size preset. Display names belong to the GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FramePreset { pub id: &'static str, pub family: PresetFamily, pub size: Size, pub natural_unit: NaturalUnit }
const fn css_px(width: i64, height: i64) -> Size { Size { width: width * EMU_PER_CSS_PX, height: height * EMU_PER_CSS_PX } }
const fn preset(id: &'static str, family: PresetFamily, size: Size, natural_unit: NaturalUnit) -> FramePreset { FramePreset { id, family, size, natural_unit } }
/// The one list of frame sizes (canvas/slides creation, page add).
pub const FRAME_PRESETS: &[FramePreset] = &[
    preset("phone", PresetFamily::Screen, css_px(390, 844), NaturalUnit::Px),
    preset("phone_large", PresetFamily::Screen, css_px(430, 932), NaturalUnit::Px),
    preset("tablet", PresetFamily::Screen, css_px(820, 1180), NaturalUnit::Px),
    preset("desktop", PresetFamily::Screen, css_px(1440, 900), NaturalUnit::Px),
    preset("social_square", PresetFamily::Social, css_px(1080, 1080), NaturalUnit::Px),
    preset("social_portrait", PresetFamily::Social, css_px(1080, 1350), NaturalUnit::Px),
    preset("story", PresetFamily::Social, css_px(1080, 1920), NaturalUnit::Px),
    preset("a4", PresetFamily::Print, Size { width: 210 * EMU_PER_MM, height: 297 * EMU_PER_MM }, NaturalUnit::Mm),
    preset("letter", PresetFamily::Print, Size { width: 17 * EMU_PER_INCH / 2, height: 11 * EMU_PER_INCH }, NaturalUnit::In),
    preset("a3", PresetFamily::Print, Size { width: 297 * EMU_PER_MM, height: 420 * EMU_PER_MM }, NaturalUnit::Mm),
    preset("invitation", PresetFamily::Print, Size { width: 5 * EMU_PER_INCH, height: 7 * EMU_PER_INCH }, NaturalUnit::In),
    preset("banner_medium", PresetFamily::Ad, css_px(300, 250), NaturalUnit::Px),
    preset("leaderboard", PresetFamily::Ad, css_px(728, 90), NaturalUnit::Px),
    preset("slide_16_9", PresetFamily::Slide, Size { width: 12_192_000, height: 6_858_000 }, NaturalUnit::Pt),
];
pub fn frame_preset(id: &str) -> Option<&'static FramePreset> { FRAME_PRESETS.iter().find(|p| p.id == id) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paragraph_format_rejects_unknown_fields() {
        let value = serde_json::json!({"align": "center", "space_before": 1, "space_after": 2, "line_spacing": 3, "indent": 4, "page_break_before": true, "line_spacing_percent": 120});
        let format: ParagraphFormat = serde_json::from_value(value.clone()).unwrap();
        assert_eq!((format.align.as_str(), format.space_before, format.space_after, format.line_spacing, format.indent, format.page_break_before, format.line_spacing_percent), ("center", 1, 2, 3, 4, true, Some(120)));
        let mut invalid = value;
        invalid["unexpected"] = serde_json::json!(1);
        assert!(serde_json::from_value::<ParagraphFormat>(invalid).is_err());
    }
    #[test]
    fn node_clips_are_left_out_of_json_while_empty_and_round_trip() {
        let plain = RenderPage { id: "p".into(), page_index: 0, size: Size { width: 100, height: 100 }, primitives: vec![], source_map: vec![], node_transforms: vec![], node_clips: vec![] };
        let json = serde_json::to_value(&plain).unwrap();
        assert_eq!(json.get("node_clips"), None, "a page without clips adds no JSON");
        assert_eq!(json, serde_json::json!({"id": "p", "page_index": 0, "size": {"width": 100, "height": 100}, "primitives": [], "source_map": []}));
        // JSON written before the field existed reads as a page without clips.
        let old: RenderPage = serde_json::from_value(json.clone()).unwrap();
        assert!(old.node_clips.is_empty());
        assert_eq!(serde_json::to_value(&old).unwrap(), json);
        let clipped = RenderPage { node_clips: vec![NodeClip { node_id: "n".into(), rect: Rect { x: 1, y: 2, width: 3, height: 4 } }], ..plain };
        let json = serde_json::to_value(&clipped).unwrap();
        assert_eq!(json["node_clips"], serde_json::json!([{"node_id": "n", "rect": {"x": 1, "y": 2, "width": 3, "height": 4}}]));
        let back: RenderPage = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.node_clips, clipped.node_clips);
        assert_eq!(serde_json::to_value(&back).unwrap(), json);
    }
    #[test] fn unit_conversions_and_half_up_are_exact() {
        assert_eq!(pixels(EMU_PER_INCH, 300).unwrap(), 300);
        assert_eq!(pixels(EMU_PER_INCH / 2, 1).unwrap(), 1);
        assert_eq!(pixels(210 * EMU_PER_MM, 300).unwrap(), 2480);
        assert!(pixels(-1, 300).is_err());
        assert!(pixels(1, 0).is_err());
    }
    #[test] fn changes_use_typed_intent_and_unknown_operations_fail() {
        let op: Operation = serde_json::from_value(serde_json::json!({"op":"set_geometry","node_id":"n","bounds":{"x":0,"y":0,"width":36000,"height":36000}})).unwrap();
        assert_eq!(op.intent(), Intent::Design);
        assert!(serde_json::from_value::<Operation>(serde_json::json!({"op":"execute_code","source":"anything"})).is_err());
        assert!(serde_json::from_value::<Operation>(serde_json::json!({"op":"set_text","node_id":"n","text":"x","unexpected":true})).is_err());
        assert_eq!(Operation::PutDataset { dataset: Dataset { id: "d".into(), version_hash: "h".into(), original_asset_hash: "s".into(), origin: "user".into(), columns: vec![], rows: vec![], derived_from: None, transforms: vec![] } }.intent(), Intent::Data);
    }
    #[test] fn v13_fields_are_left_out_of_json_while_unset_and_round_trip() {
        assert_eq!(serde_json::to_value(Style::default()).unwrap().get("baseline"), None, "an unset baseline adds no style JSON");
        let plain = serde_json::to_value(ParagraphFormat::default()).unwrap();
        assert!(["left_indent", "right_indent", "list"].iter().all(|key| plain.get(*key).is_none()), "unset paragraph fields add no JSON");
        assert_eq!(serde_json::to_value(NodeExt::default()).unwrap(), serde_json::json!({}), "unset rotation and flips add no node JSON");

        let format = ParagraphFormat { left_indent: 457_200, list: Some(ParagraphList { kind: TextListKind::Numbered, level: 1, marker: None }), ..ParagraphFormat::default() };
        let value = serde_json::to_value(&format).unwrap();
        assert_eq!(value["left_indent"], 457_200);
        assert!(value.get("right_indent").is_none(), "a zero right indent is left out");
        assert_eq!(value["list"], serde_json::json!({"kind": "numbered", "level": 1}));
        let back: ParagraphFormat = serde_json::from_value(value).unwrap();
        assert_eq!((back.left_indent, back.right_indent), (457_200, 0));
        assert_eq!(back.list.map(|list| (list.kind, list.level, list.marker)), Some((TextListKind::Numbered, 1, None)));

        let mut ext = NodeExt { rotation_millidegrees: Some(-90_000), flip_v: true, ..NodeExt::default() };
        assert_eq!(serde_json::to_value(&ext).unwrap(), serde_json::json!({"rotation_millidegrees": -90_000, "flip_v": true}));
        ext.flip_h = true;
        assert_eq!(ext.set_fields(), ["rotation_millidegrees", "flip_h", "flip_v"]);
    }
    #[test] fn horizontal_scale_is_optional_and_omits_normal_width() {
        let plain = serde_json::to_value(Style::default()).unwrap();
        assert!(plain.get("char_scale_x_milli").is_none());
        let mut style: Style = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(style.char_scale_x_milli, None);
        style.char_scale_x_milli = Some(1000);
        assert_eq!(serde_json::to_value(&style).unwrap(), plain);
        style.char_scale_x_milli = Some(750);
        assert_eq!(serde_json::from_value::<Style>(serde_json::to_value(&style).unwrap()).unwrap(), style);
    }

    #[test] fn hangul_horizontal_scale_roundtrips_and_resets_independently_of_spacing() {
        let mut style = Style::default();
        let mut patch = StylePatch { char_scale_x_milli: Some(800), clear: [StyleField::LetterSpacing].into(), ..Default::default() };
        patch.check().unwrap();
        for operation in [
            Operation::SetStyle { node_ids: vec!["node".into()], patch: patch.clone() },
            Operation::SetNamedStyle { name: "body".into(), patch: patch.clone(), clear_overrides: false },
            Operation::SetVariantStyle { node_id: "node".into(), variant: "hover".into(), patch: patch.clone() },
        ] {
            let error = serde_json::from_value::<Operation>(serde_json::to_value(operation).unwrap()).unwrap_err();
            assert!(error.to_string().contains("char_scale_x_milli"));
        }
        assert_eq!(serde_json::from_value::<StylePatch>(serde_json::to_value(&patch).unwrap()).unwrap(), patch);
        patch.apply(&mut style);
        assert_eq!(style.char_scale_x_milli, Some(800));
        assert!(style.non_default_v12_fields().contains(&StyleField::LetterSpacing));
        patch.char_scale_x_milli = Some(1000);
        patch.apply(&mut style);
        assert_eq!(style.char_scale_x_milli, None);
        assert!(serde_json::to_value(StylePatch::default()).unwrap().get("char_scale_x_milli").is_none());
    }

    #[test] fn hangul_relative_size_offset_and_visibility_omit_defaults() {
        let mut style = Style { char_rel_size_percent: Some(100), char_offset_percent: Some(0), ..Default::default() };
        assert_eq!(serde_json::to_value(&style).unwrap(), serde_json::to_value(Style::default()).unwrap());
        let page = serde_json::to_value(PageSetup::default()).unwrap();
        assert!(page.get("hide_first_header").is_none() && page.get("hide_first_footer").is_none());
        let mut patch = StylePatch { char_rel_size_percent: Some(70), char_offset_percent: Some(25), ..Default::default() };
        patch.apply(&mut style);
        assert_eq!((style.char_rel_size_percent, style.char_offset_percent), (Some(70), Some(25)));
        assert!(style.non_default_v12_fields().contains(&StyleField::LetterSpacing));
        patch.char_rel_size_percent = Some(100);
        patch.char_offset_percent = Some(0);
        patch.apply(&mut style);
        assert_eq!(style, Style::default());
    }

    #[test] fn baseline_is_a_v12_style_field_that_a_patch_sets_and_clears_but_not_both() {
        let patch = StylePatch { baseline: Some(TextBaseline::Superscript), ..StylePatch::default() };
        assert!(patch.set_fields().contains(&StyleField::Baseline));
        assert_eq!((StyleField::Baseline.name(), StyleField::Baseline.is_v12()), ("baseline", true));
        let mut style = Style::default();
        patch.apply(&mut style);
        assert_eq!(style.baseline, Some(TextBaseline::Superscript));
        assert!(style.non_default_v12_fields().contains(&StyleField::Baseline));
        StylePatch { clear: [StyleField::Baseline].into_iter().collect(), ..StylePatch::default() }.apply(&mut style);
        assert_eq!(style.baseline, None);
        let both = StylePatch { baseline: Some(TextBaseline::Subscript), clear: [StyleField::Baseline].into_iter().collect(), ..StylePatch::default() };
        assert!(both.check().unwrap_err().message.contains("baseline"));
    }
    #[test] fn canvas_image_crop_is_a_design_operation_with_an_explicit_reset() {
        let crop = PixelRect { x: 4, y: 6, width: 20, height: 30 };
        let set = Operation::SetCanvasImageCrop {
            node_id: "image".into(), expected_asset_sha256: "asset-sha".into(), crop_pixel_rect: Some(crop),
        };
        let reset = Operation::SetCanvasImageCrop {
            node_id: "image".into(), expected_asset_sha256: "asset-sha".into(), crop_pixel_rect: None,
        };
        assert_eq!(set.intent(), Intent::Design);
        assert_eq!(reset.intent(), Intent::Design);
        assert_eq!(serde_json::to_value(&set).unwrap()["crop_pixel_rect"], serde_json::json!({"x":4,"y":6,"width":20,"height":30}));
        assert!(serde_json::to_value(&reset).unwrap()["crop_pixel_rect"].is_null(), "null resets to the full source image");

        let ext = NodeExt { image_crop_pixel_rect: Some(crop), ..NodeExt::default() };
        assert!(ext.set_fields().contains(&"image_crop_pixel_rect"));
        assert_eq!(serde_json::to_value(NodeExt::default()).unwrap(), serde_json::json!({}), "unset crop adds no legacy node JSON");
        assert_eq!(serde_json::to_value(ext).unwrap()["image_crop_pixel_rect"], serde_json::to_value(crop).unwrap());
    }
    #[test] fn canvas_video_uses_a_distinct_kind_and_an_optional_png_poster_asset() {
        let poster = AssetRef { sha256: "b".repeat(64), mime: "image/png".into(), bytes: 32 };
        let node = Node {
            id: "video".into(), kind: NodeKind::Video, bounds: Rect { x: 0, y: 0, width: 640, height: 360 },
            text: String::new(), style: Style::default(),
            asset: Some(AssetRef { sha256: "a".repeat(64), mime: "video/mp4".into(), bytes: 64 }),
            children: Vec::new(), layout: None, interactions: Vec::new(), variants: BTreeMap::new(),
            ext: NodeExt { video_poster_asset: Some(poster.clone()), ..Default::default() },
        };
        let value = serde_json::to_value(&node).unwrap();
        assert_eq!(value["kind"], "video");
        assert_eq!(value["asset"]["mime"], "video/mp4");
        assert_eq!(value["video_poster_asset"], serde_json::to_value(poster).unwrap());
        let no_poster = NodeExt::default();
        assert!(serde_json::to_value(no_poster).unwrap().get("video_poster_asset").is_none(), "ordinary nodes keep their prior JSON shape");
    }
    #[test] fn numeric_source_text_roundtrips_without_float_conversion() {
        let cell = DataCell { original: "0.10".into(), parsed_decimal: Some("0.1".into()), state: CellState::Valid };
        let encoded = serde_json::to_string(&cell).unwrap();
        assert_eq!(serde_json::from_str::<DataCell>(&encoded).unwrap(), cell);
    }
    #[test] fn request_schema_is_materializable() {
        let schema = schemars::schema_for!(ChangeSet);
        let value = serde_json::to_value(schema).unwrap();
        assert!(value.to_string().contains("allowed_intents"));
        assert!(value.to_string().contains("base_revision"));
    }
    #[test] fn native_rounding_is_not_truncation_and_wire_kind_is_explicit() {
        assert_eq!(quantize(20 * EMU_PER_MM, EMU_PER_TWIP).unwrap(), 1134 * EMU_PER_TWIP);
        assert_eq!(quantize(-20 * EMU_PER_MM, EMU_PER_TWIP).unwrap(), -1134 * EMU_PER_TWIP);
        let msg = IpcMessage::Request(RpcRequest { protocol_version: PROTOCOL_VERSION, id: "r".into(), method: "context.read".into(), params: Value::Null });
        let value = serde_json::to_value(&msg).unwrap();
        assert_eq!(value["kind"], "request");
        assert_eq!(value["method"], "context.read");
        assert!(serde_json::from_value::<IpcMessage>(value).is_ok());
    }
    #[test] fn canonical_hash_does_not_depend_on_struct_declaration_order() {
        #[derive(Serialize)] struct A { z: u32, a: String }
        #[derive(Serialize)] struct B { a: String, z: u32 }
        assert_eq!(json_hash(&A { z: 7, a: "0.10".into() }).unwrap(), json_hash(&B { a: "0.10".into(), z: 7 }).unwrap());
        assert_eq!(canonical_json(&serde_json::json!({"z":1,"a":{"y":2,"b":3}})).unwrap(), "{\"a\":{\"b\":3,\"y\":2},\"z\":1}");
    }
    #[test] fn scale_audit_canonical_json_preserves_escaping_and_array_order() {
        let item = serde_json::json!({"한": [true, null, -1.25, {"z":0,"a":1}], "a\"": "\n\\"});
        let input = Value::Array(vec![item; 2]);
        let encoded = canonical_json(&input).unwrap();
        let expected = r#"{"a\"":"\n\\","한":[true,null,-1.25,{"a":1,"z":0}]}"#;
        assert_eq!(encoded, format!("[{expected},{expected}]"));
    }
    #[test] fn unicode_version_and_grapheme_scalar_mapping_are_fixed() {
        assert_eq!(unicode_segmentation::UNICODE_VERSION, (16, 0, 0));
        let text = "A한e\u{0301}B";
        assert_eq!(grapheme_to_byte("", 0).unwrap(), 0);
        assert_eq!(grapheme_to_byte(text, 0).unwrap(), 0);
        assert_eq!(grapheme_to_byte(text, 2).unwrap(), 4);
        assert_eq!(grapheme_to_scalar(text, 3).unwrap(), 4);
        assert_eq!(grapheme_to_byte(text, 4).unwrap(), text.len());
        assert!(grapheme_to_byte(text, 5).is_err());
    }
}

/// Print settings of one worksheet (X5-E): the `pageSetup`, `pageMargins`, `headerFooter`, `printOptions`, `rowBreaks` and
/// `colBreaks` parts of the sheet, and its print area and print titles (workbook defined names). Units follow OOXML: margins
/// and header/footer offsets in inches, scale in percent. `Default` is Excel's default for a new sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkbookPageSetup {
    /// OOXML `paperSize` code: 1 Letter, 3 Tabloid, 5 Legal, 8 A3, 9 A4, 11 A5, 12 B4 (JIS), 13 B5 (JIS).
    pub paper_size: u32,
    /// `portrait` or `landscape`.
    pub orientation: String,
    /// Scale in percent, 10..=400. Used when `fit_to_page` is false.
    pub scale: u32,
    /// Fit to `fit_to_width` by `fit_to_height` pages. 0 in one direction = no limit in that direction.
    pub fit_to_page: bool,
    pub fit_to_width: u32,
    pub fit_to_height: u32,
    pub margins: WorkbookPageMargins,
    pub center_horizontally: bool,
    pub center_vertically: bool,
    pub print_gridlines: bool,
    pub print_headings: bool,
    /// `first_page_number` applies only when `use_first_page_number` is true; otherwise numbering starts at 1.
    pub use_first_page_number: bool,
    pub first_page_number: u32,
    /// A1 reference(s) separated by commas, for example `A1:F20`. `None` = the used range.
    pub print_area: Option<String>,
    /// Rows repeated at the top of every page, for example `1:2`. `None` = none.
    pub print_title_rows: Option<String>,
    /// Columns repeated at the left of every page, for example `A:B`. `None` = none.
    pub print_title_columns: Option<String>,
    pub header: WorkbookHeaderFooter,
    pub footer: WorkbookHeaderFooter,
    /// Manual row breaks: each value is the 1-based row that starts a new page.
    pub row_breaks: Vec<u32>,
    /// Manual column breaks: each value is the 1-based column that starts a new page.
    pub column_breaks: Vec<u32>,
}

impl Default for WorkbookPageSetup {
    fn default() -> Self {
        Self {
            paper_size: 9,
            orientation: "portrait".into(),
            scale: 100,
            fit_to_page: false,
            fit_to_width: 1,
            fit_to_height: 1,
            margins: WorkbookPageMargins::default(),
            center_horizontally: false,
            center_vertically: false,
            print_gridlines: false,
            print_headings: false,
            use_first_page_number: false,
            first_page_number: 1,
            print_area: None,
            print_title_rows: None,
            print_title_columns: None,
            header: WorkbookHeaderFooter::default(),
            footer: WorkbookHeaderFooter::default(),
            row_breaks: Vec::new(),
            column_breaks: Vec::new(),
        }
    }
}

/// Page margins in inches (OOXML `pageMargins`). `Default` is Excel's "Normal" preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkbookPageMargins {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub header: f64,
    pub footer: f64,
}

impl Default for WorkbookPageMargins {
    fn default() -> Self {
        Self { left: 0.7, right: 0.7, top: 0.75, bottom: 0.75, header: 0.3, footer: 0.3 }
    }
}

/// One header or footer as three sections (`&L`, `&C`, `&R`), each with OOXML header codes such as `&P`, `&N`, `&D`, `&F`, `&A`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkbookHeaderFooter {
    pub left: String,
    pub center: String,
    pub right: String,
}

/// One `conditionalFormatting` block of a worksheet (X5-E): its rules apply to the cells of `ranges` (A1 references).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookConditionalFormat {
    pub ranges: Vec<String>,
    pub rules: Vec<WorkbookCfRule>,
}

/// One conditional-format rule. A lower `priority` is evaluated first (Excel's order). `stop_if_true` ends evaluation for
/// the cell after this rule matches. `format` is the differential format applied on a match; a colour scale, data bar or
/// icon set rule has no `format`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookCfRule {
    pub priority: u32,
    pub stop_if_true: bool,
    pub kind: WorkbookCfKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<WorkbookDxf>,
}

/// A differential format (`dxf`): only the properties it sets change the cell. Colours are `#RRGGBB`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WorkbookDxf {
    #[serde(skip_serializing_if = "Option::is_none")] pub fill: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub font_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")] pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")] pub strikethrough: Option<bool>,
}

/// What a rule tests (`cfRule/@type`). Operators keep their OOXML spelling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkbookCfKind {
    /// `cellIs`. `operator` is one of `lessThan`, `lessThanOrEqual`, `equal`, `notEqual`, `greaterThanOrEqual`,
    /// `greaterThan`, `between`, `notBetween`. `formulas` holds one or two operands: numbers, quoted text, or references.
    CellIs { operator: String, formulas: Vec<String> },
    /// `containsText`, `notContainsText`, `beginsWith` or `endsWith` with the search `text` (case-insensitive).
    Text { operator: String, text: String },
    /// `expression`: a formula that is true for the cell, such as `$B2>10`. Relative references are relative to the top-left
    /// cell of the first range.
    Expression { formula: String },
    /// `top10`: the `rank` highest values, or the lowest when `bottom`. `percent` reads `rank` as a percentage of the cells.
    TopBottom { bottom: bool, percent: bool, rank: u32 },
    /// `aboveAverage`: values above the average (below when `above` is false). `equal_average` includes values equal to it.
    /// `std_dev` is the deviation count, 0 when unset.
    AboveAverage { above: bool, equal_average: bool, std_dev: u32 },
    /// `duplicateValues` (`unique` false) or `uniqueValues` (`unique` true).
    Duplicate { unique: bool },
    /// `colorScale`: 2 or 3 threshold `points` with their `colors` (`#RRGGBB`), in the same order.
    ColorScale { points: Vec<WorkbookCfPoint>, colors: Vec<String> },
    /// `dataBar`: a bar from `min` to `max` in `color`. `show_value` false hides the number.
    DataBar { min: WorkbookCfPoint, max: WorkbookCfPoint, color: String, show_value: bool, #[serde(default, skip_serializing_if = "Option::is_none")] options: Option<WorkbookDataBarOptions> },
    /// `iconSet`: the icon set name (such as `3TrafficLights1`), one threshold per icon (lowest first), `reverse` flips
    /// the icon order, `show_value` false hides the number. `3Stars`, `3Triangles` and `5Boxes` are Excel 2010 sets, written in
    /// the x14 part of the worksheet.
    IconSet { set: String, points: Vec<WorkbookCfPoint>, reverse: bool, show_value: bool },
    /// `timePeriod`: dates relative to today. `period` is one of `today`, `yesterday`, `tomorrow`, `last7Days`, `thisWeek`,
    /// `lastWeek`, `nextWeek`, `thisMonth`, `lastMonth`, `nextMonth` (Excel's spelling).
    TimePeriod { period: String },
}

/// A threshold (`cfvo`). `kind` is `min`, `max`, `num`, `percent`, `percentile` or `formula`. `value` is the number or the
/// formula text, and is empty for `min` and `max`. `gte` true reaches the threshold at equality (`cfvo/@gte`, Excel's
/// "greater than or equal"); false needs a value strictly above it (Excel's "greater than"), as in icon sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookCfPoint {
    pub kind: String,
    pub value: String,
    #[serde(default = "gte_default", skip_serializing_if = "is_gte_default")]
    pub gte: bool,
}

fn gte_default() -> bool {
    true
}

fn is_gte_default(gte: &bool) -> bool {
    *gte
}

/// The Excel 2010 options of a data bar (X5-C), written in the `x14:dataBar` entry. The defaults are Excel's: a gradient fill,
/// no border, the positive colour for negative bars and no axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct WorkbookDataBarOptions {
    /// `true` for a gradient fill, `false` for a solid fill.
    pub gradient: bool,
    /// The border colour (`#RRGGBB`). `None` draws no border.
    pub border_color: Option<String>,
    /// Where the axis is drawn.
    pub axis: WorkbookDataBarAxis,
    /// The axis colour (`#RRGGBB`), used when the axis is drawn. Excel draws black when unset.
    pub axis_color: Option<String>,
    /// The fill of negative bars (`#RRGGBB`). `None` uses the positive colour.
    pub negative_fill_color: Option<String>,
    /// The border of negative bars (`#RRGGBB`). `None` uses the positive border colour.
    pub negative_border_color: Option<String>,
}

impl Default for WorkbookDataBarOptions {
    fn default() -> Self {
        Self { gradient: true, border_color: None, axis: WorkbookDataBarAxis::NoAxis, axis_color: None, negative_fill_color: None, negative_border_color: None }
    }
}

/// The axis of a data bar: `auto` (Excel places it where negative values need it), `middle` (the middle of the cell) or `none`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum WorkbookDataBarAxis {
    #[serde(rename = "auto")]
    Automatic,
    #[serde(rename = "middle")]
    Midpoint,
    #[default]
    #[serde(rename = "none")]
    NoAxis,
}

/// One `dataValidation` element of a worksheet (X5-C): the rule applies to the cells of `ranges` (A1 references).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookDataValidation {
    pub ranges: Vec<String>,
    pub rule: WorkbookValidation,
}

/// A data validation rule, as in Excel's Data Validation dialog. `ignore_blank` lets a blank cell pass (IgnoreBlank).
/// `in_cell_dropdown` shows the arrow of a list rule. `input` is the message shown while the cell is selected; `alert` is the
/// error alert for an invalid entry, and `None` means no alert (ShowError off).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookValidation {
    pub kind: WorkbookValidationKind,
    #[serde(default = "workbook_default_true")]
    pub ignore_blank: bool,
    #[serde(default = "workbook_default_true")]
    pub in_cell_dropdown: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<WorkbookValidationMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert: Option<WorkbookValidationAlert>,
}

fn workbook_default_true() -> bool { true }

/// Word's Cross-reference dialog inserts the reference as a hyperlink unless that box is cleared.
fn cross_reference_hyperlink() -> bool { true }
/// A shape of Word's Insert > Shapes gallery (record 470).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    /// 사각형 (`prst="rect"`).
    Rectangle,
    /// 타원 (`prst="ellipse"`).
    Ellipse,
    /// 선 (`prst="line"`).
    Line,
    /// 화살표: a line with an arrowhead at its end (`a:tailEnd type="triangle"`).
    Arrow,
    /// 둥근 사각형 (`roundRect`). This and the shapes after it are DOCX only.
    RoundedRectangle,
    /// 이등변 삼각형 (`triangle`).
    Triangle,
    /// 다이아몬드 (`diamond`).
    Diamond,
    /// 오른쪽 화살표, a block arrow (`rightArrow`).
    RightArrow,
    /// 왼쪽 화살표, a block arrow (`leftArrow`).
    LeftArrow,
    /// 사각형 말풍선 (`wedgeRectCallout`).
    RectangleCallout,
    /// 꼭짓점 5개 별 (`star5`).
    Star5,
}

/// How text wraps around a floating text box (Word's Layout Options, record 438).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextBoxWrap {
    /// 정사각형: text on both sides of the box's rectangle.
    Square,
    /// 위/아래: text above and below the box only.
    TopAndBottom,
    /// 텍스트 앞: the box over the text, which does not wrap.
    InFront,
    /// 텍스트 뒤: the box under the text, which does not wrap.
    Behind,
}

/// 144 pt, the width of the text box Insert > Text Box makes here.
fn text_box_width() -> i64 { 1_828_800 }
/// 36 pt.
fn text_box_height() -> i64 { 457_200 }

/// The rule type (`dataValidation/@type`). `Any` has no type and only carries an input message. Operators keep their OOXML
/// spelling (`between`, `notBetween`, `equal`, `notEqual`, `greaterThan`, `lessThan`, `greaterThanOrEqual`, `lessThanOrEqual`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkbookValidationKind {
    Any,
    Whole { operator: String, formulas: Vec<String> },
    Decimal { operator: String, formulas: Vec<String> },
    List { source: WorkbookListSource },
    Date { operator: String, formulas: Vec<String> },
    Time { operator: String, formulas: Vec<String> },
    /// `textLength`: the number of characters of the entry.
    TextLength { operator: String, formulas: Vec<String> },
    /// `custom`: a formula that must be TRUE for the entry (written without the leading `=`).
    Custom { formula: String },
}

/// The allowed values of a list rule: typed values, or the values of a cell range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum WorkbookListSource {
    Items { values: Vec<String> },
    Range { range: String },
}

/// The input message (title and text). Empty strings are not written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookValidationMessage {
    #[serde(default)]
    pub title: String,
    pub text: String,
}

/// The error alert: `style` decides whether an invalid entry is refused (`stop`), asked about (`warning`) or reported (`information`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookValidationAlert {
    #[serde(default)]
    pub style: WorkbookAlertStyle,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookAlertStyle {
    #[default]
    Stop,
    Warning,
    Information,
}

#[cfg(test)]
mod set_table_calculated_column_tests {
    use super::*;

    #[test]
    fn the_calculated_column_is_a_data_edit_and_every_field_is_required() {
        let ok = serde_json::json!({"op": "edit_office_object", "object_id": "1", "edit": {"action": "set_table_calculated_column", "name": "Table1", "column": 3, "formula": "Table1[[#This Row],[Sales]]*2"}});
        let op: Operation = serde_json::from_value(ok).unwrap();
        assert_eq!(op.intent(), Intent::Data);
        let no_column = serde_json::json!({"op": "edit_office_object", "object_id": "1", "edit": {"action": "set_table_calculated_column", "name": "Table1", "formula": "=1"}});
        assert!(serde_json::from_value::<Operation>(no_column).is_err(), "a missing column is refused, not defaulted to column A");
        let extra = serde_json::json!({"op": "edit_office_object", "object_id": "1", "edit": {"action": "set_table_calculated_column", "name": "Table1", "column": 0, "formula": "=1", "unexpected": true}});
        assert!(serde_json::from_value::<Operation>(extra).is_err(), "unknown fields are refused");
    }
}


#[cfg(test)]
mod table_intent_tests {
    use super::*;

    fn intents_of(edit: serde_json::Value) -> BTreeSet<Intent> {
        let op: Operation = serde_json::from_value(serde_json::json!({"op": "edit_office_object", "object_id": "1", "edit": edit})).unwrap();
        assert!(op.intents().contains(&op.intent()), "the operation's own intent is always allowed");
        op.intents()
    }

    #[test]
    fn the_table_edits_that_write_cell_contents_also_need_content() {
        let design_content = BTreeSet::from([Intent::Design, Intent::Content]);
        let data_content = BTreeSet::from([Intent::Data, Intent::Content]);
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_header_row", "name": "Sales", "visible": false})), design_content);
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_totals_row", "name": "Sales", "visible": true})), design_content);
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_filter_button", "name": "Sales", "visible": true})), design_content);
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_total", "name": "Sales", "column": 1, "function": "sum"})), data_content);
        assert_eq!(intents_of(serde_json::json!({"action": "resize_table", "name": "Sales", "range": "A2:D5"})), data_content);
        assert_eq!(intents_of(serde_json::json!({"action": "convert_table_to_range", "name": "Sales"})), data_content);
        assert_eq!(intents_of(serde_json::json!({"action": "rename_table", "name": "Sales", "new_name": "판매"})), data_content);
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_calculated_column", "name": "Sales", "column": 0, "formula": "=1"})), data_content);
        assert_eq!(intents_of(serde_json::json!({"action": "create_table", "range": "E10:F12", "header": true})), data_content);
    }

    #[test]
    fn the_table_edits_that_only_format_or_hide_need_no_content() {
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_filter_button", "name": "Sales", "visible": false})), BTreeSet::from([Intent::Design]));
        assert_eq!(intents_of(serde_json::json!({"action": "set_table_style", "name": "Sales", "style": "TableStyleDark2"})), BTreeSet::from([Intent::Design]));
        assert_eq!(intents_of(serde_json::json!({"action": "create_table", "range": "E10:F12", "header": false})), BTreeSet::from([Intent::Data]));
    }
}

#[cfg(test)]
mod data_tool_intent_tests {
    use super::*;

    /// The operation's `(intent, intents)` for the edit JSON, with the operation's own intent checked to be allowed.
    fn intents_of(edit: serde_json::Value) -> (Intent, BTreeSet<Intent>) {
        let op: Operation = serde_json::from_value(serde_json::json!({"op": "edit_office_object", "object_id": "1", "edit": edit})).unwrap();
        assert!(op.intents().contains(&op.intent()), "the operation's own intent is always allowed");
        (op.intent(), op.intents())
    }

    #[test]
    fn the_data_tools_that_write_cells_or_move_rows_need_content_and_design() {
        let data_content_design = BTreeSet::from([Intent::Data, Intent::Content, Intent::Design]);
        for edit in [
            // A sort and a subtotal move rows (formats too) or write outline levels; a removal of duplicates moves rows in place.
            serde_json::json!({"action": "sort_range_keys", "range": "A1:B4", "keys": [{"column": 2, "descending": true, "on": "values"}], "header": true}),
            serde_json::json!({"action": "subtotal", "range": "A1:B5", "group_column": 1, "function": "sum", "columns": [2], "header": true}),
            serde_json::json!({"action": "remove_duplicates", "range": "A1:B5", "columns": [1, 2], "header": true}),
            // A text split sets the number format of each cell it fills.
            serde_json::json!({"action": "text_to_columns", "range": "A2:A3", "split": {"kind": "fixed", "breaks": [3]}}),
        ] {
            assert_eq!(intents_of(edit.clone()), (Intent::Data, data_content_design.clone()), "{edit}");
        }
    }

    #[test]
    fn the_edits_that_move_or_clear_formats_need_design_as_well() {
        let content = BTreeSet::from([Intent::Content]);
        let content_design = BTreeSet::from([Intent::Content, Intent::Design]);
        let design = BTreeSet::from([Intent::Design]);
        assert_eq!(intents_of(serde_json::json!({"action": "sort_range", "range": "A1:B4", "key_column": 2, "descending": true})), (Intent::Content, content_design.clone()));
        assert_eq!(intents_of(serde_json::json!({"action": "move_range", "from": "A1", "to": "C1"})), (Intent::Content, content_design.clone()));
        assert_eq!(intents_of(serde_json::json!({"action": "auto_fill", "source": "A1:A2", "destination": "A1:A6"})), (Intent::Content, content_design.clone()), "a fill copies the formats of its source");
        assert_eq!(intents_of(serde_json::json!({"action": "copy_range", "from": "A1", "to": "C1"})), (Intent::Content, content_design.clone()), "the default mode copies formats too");
        assert_eq!(intents_of(serde_json::json!({"action": "copy_range", "from": "A1", "to": "C1", "mode": "formats"})), (Intent::Content, content_design.clone()));
        assert_eq!(intents_of(serde_json::json!({"action": "copy_range", "from": "A1", "to": "C1", "mode": "values"})), (Intent::Content, content.clone()));
        assert_eq!(intents_of(serde_json::json!({"action": "clear_cells", "range": "A1:B2", "what": "all"})), (Intent::Content, content_design));
        assert_eq!(intents_of(serde_json::json!({"action": "clear_cells", "range": "A1:B2", "what": "contents"})), (Intent::Content, content));
        assert_eq!(intents_of(serde_json::json!({"action": "clear_cells", "range": "A1:B2", "what": "formats"})), (Intent::Design, design));
    }

    #[test]
    fn the_outline_and_protection_edits_change_structure_or_locks_and_need_design_only() {
        let design = BTreeSet::from([Intent::Design]);
        for edit in [
            serde_json::json!({"action": "outline_group", "range": "B2:B4", "axis": "rows"}),
            serde_json::json!({"action": "outline_group", "range": "B2:B4", "axis": "rows", "ungroup": true}),
            serde_json::json!({"action": "outline_show_levels", "axis": "columns", "level": 2}),
            serde_json::json!({"action": "protect_sheet"}),
            serde_json::json!({"action": "protect_sheet", "password": "pw", "allow": {"sort": true}}),
            serde_json::json!({"action": "unprotect_sheet"}),
            serde_json::json!({"action": "protect_workbook", "structure": true}),
            serde_json::json!({"action": "unprotect_workbook"}),
        ] {
            assert_eq!(intents_of(edit.clone()), (Intent::Design, design.clone()), "{edit}");
        }
    }
}

#[cfg(test)]
mod office_edit_intent_table_tests {
    use super::*;
    use serde_json::{json, Value};

    fn name(intent: Intent) -> &'static str {
        match intent {
            Intent::Content => "content",
            Intent::Data => "data",
            Intent::Design => "design",
        }
    }

    /// One edit of every `OfficeEdit` variant, in the order of the enum. Each sample is the JSON a change sends.
    fn samples() -> Vec<Value> {
        vec![
            json!({"action": "set_sheet_visibility", "visible": true}),
            json!({"action": "set_cell_note", "cell": "B2", "text": "Check", "author": "Tester"}),
            json!({"action": "delete_cell_note", "cell": "B2"}),
            json!({"action": "threaded_comment", "cell": "B2", "change": {"kind":"resolve", "resolved":true}}),
            json!({"action": "insert_chart", "data": "A1:B4", "place": "D2:J12", "chart_type": "column_clustered"}),
            json!({"action": "edit_chart", "index": 0, "spec": {"chart_type": "column_clustered", "series": [{"values": "Sheet1!$B$2:$B$4"}]}}),
            json!({"action": "set_chart_data", "index": 0, "data": "A1:B4"}),
            json!({"action": "set_drawing_anchor", "index": 0, "from": {"col": 0, "row": 0}, "to": {"col": 4, "row": 8}}),
            json!({"action": "delete_drawing", "index": 0}),
            json!({"action": "insert_chart_sheet", "data": "A1:B4", "chart_type": "column_clustered"}),
            json!({"action": "clear_cells", "range": "A1:B4", "what": "all"}),
            json!({"action": "sort_range", "range": "A1:B4", "key_column": 2, "descending": true}),
            json!({"action": "sort_range_keys", "range": "A1:B4", "keys": [{"column": 2, "descending": true}], "header": true}),
            json!({"action": "remove_duplicates", "range": "A1:B5", "columns": [1, 2], "header": true}),
            json!({"action": "subtotal", "range": "A1:B5", "group_column": 1, "function": "sum", "columns": [2], "header": true}),
            json!({"action": "outline_group", "range": "B2:B4", "axis": "rows"}),
            json!({"action": "outline_show_levels", "axis": "columns", "level": 2}),
            json!({"action": "text_to_columns", "range": "A2:A3", "split": {"kind": "fixed", "breaks": [3]}}),
            json!({"action": "protect_sheet"}),
            json!({"action": "unprotect_sheet"}),
            json!({"action": "protect_workbook", "structure": true}),
            json!({"action": "unprotect_workbook"}),
            json!({"action": "copy_range", "from": "A1", "to": "C1"}),
            json!({"action": "auto_fill", "source": "A1:A2", "destination": "A1:A6"}),
            json!({"action": "move_range", "from": "A1", "to": "C1"}),
            json!({"action": "set_borders", "range": "A1:B2", "preset": "all"}),
            json!({"action": "table_text", "row": 1, "column": 0, "text": "x"}),
            json!({"action": "merge", "row": 1, "column": 0, "row_span": 1, "column_span": 2}),
            json!({"action": "split", "row": 1, "column": 0}),
            json!({"action": "column_width", "column": 1, "width": 12.0}),
            json!({"action": "row_height", "row": 1, "height": 20.0}),
            json!({"action": "set_rows_hidden", "row": 1, "count": 2, "hidden": true}),
            json!({"action": "set_columns_hidden", "column": 1, "count": 1, "hidden": true}),
            json!({"action": "insert_rows", "row": 1, "count": 1}),
            json!({"action": "delete_rows", "row": 1, "count": 1}),
            json!({"action": "insert_columns", "column": 1, "count": 1}),
            json!({"action": "delete_columns", "column": 1, "count": 1}),
            json!({"action": "freeze_panes", "row": 1, "column": 0}),
            json!({"action": "cell_format", "range": "A1:B2", "number_format": "0.00", "wrap_text": true}),
            json!({"action": "cell_indent", "range": "A1:B2", "delta": 1}),
            json!({"action": "cell_underline", "range": "A1:B2", "kind": "single"}),
            json!({"action": "insert_cells", "range": "A1:B2", "shift": "right"}),
            json!({"action": "delete_cells", "range": "A1:B2", "shift": "left"}),
            json!({"action": "set_auto_filter", "range": "A1:B4", "enabled": true}),
            json!({"action": "apply_filter", "range": "A1:B4", "column": 0, "criteria": {"kind": "values", "values": ["a"]}}),
            json!({"action": "clear_filter", "range": "A1:B4"}),
            json!({"action": "reapply_filter", "range": "A1:B4"}),
            json!({"action": "chart_value", "series": 0, "field": "value", "index": 0, "value": "1"}),
            json!({"action": "run_macro", "procedure": "Main", "sheet": 0}),
            json!({"action": "set_page_setup", "setup": {}}),
            json!({"action": "insert_page_break", "row": 5}),
            json!({"action": "remove_page_break", "row": 5}),
            json!({"action": "set_print_area", "range": "A1:F20"}),
            json!({"action": "set_print_titles", "rows": "1:1"}),
            json!({"action": "add_conditional_format", "range": "A1:A3", "rule": {"priority": 1, "stop_if_true": false, "kind": {"type": "cell_is", "operator": "greaterThan", "formulas": ["10"]}}}),
            json!({"action": "edit_conditional_format", "priority": 1, "rule": {"priority": 1, "stop_if_true": false, "kind": {"type": "expression", "formula": "A1>0"}}}),
            json!({"action": "delete_conditional_format", "priority": 1}),
            json!({"action": "move_conditional_format", "priority": 1, "to": 2}),
            json!({"action": "clear_conditional_formats", "range": "A1:A3"}),
            json!({"action": "set_data_bar_options", "priority": 1, "options": {}}),
            json!({"action": "set_data_validation", "range": "A1:A3", "rule": {"kind": {"type": "any"}}}),
            json!({"action": "clear_data_validation", "range": "A1:A3"}),
            json!({"action": "set_cell_text", "cell": "A1", "text": "x"}),
            json!({"action": "set_calc_mode", "mode": "manual"}),
            json!({"action": "recalculate"}),
            json!({"action": "add_defined_name", "name": "Rate", "scope": null, "refers_to": "Sheet1!$A$1"}),
            json!({"action": "edit_defined_name", "name": "Rate", "scope": null, "new_name": "Rate2", "new_scope": null, "refers_to": "Sheet1!$A$1"}),
            json!({"action": "delete_defined_name", "name": "Rate", "scope": null}),
            json!({"action": "create_names_from_selection", "range": "A1:B4", "top": true, "left": false, "bottom": false, "right": false}),
            json!({"action": "pivot_create", "source": {"sheet": 1, "range": "A1:B4"}, "cell": "F1"}),
            json!({"action": "pivot_set_spec", "name": "PivotTable1", "spec": {}}),
            json!({"action": "pivot_set_source", "name": "PivotTable1", "source": {"sheet": 1, "range": "A1:B4"}}),
            json!({"action": "pivot_refresh"}),
            json!({"action": "pivot_delete", "name": "PivotTable1"}),
            json!({"action": "set_sheet_view"}),
            json!({"action": "set_window_split", "row": 0, "column": 0}),
            json!({"action": "paint_formats", "source": 1, "from": "A1", "to": "C1"}),
            json!({"action": "apply_cell_style", "range": "A1", "name": "Normal"}),
            json!({"action": "add_cell_style", "name": "Style1"}),
            json!({"action": "edit_cell_style", "name": "Style1", "patch": {}}),
            json!({"action": "delete_cell_style", "name": "Style1"}),
            json!({"action": "rename_cell_style", "name": "Style1", "new_name": "Style2"}),
            json!({"action": "create_table", "range": "A1:B3", "header": true}),
            json!({"action": "resize_table", "name": "Sales", "range": "A1:B3"}),
            json!({"action": "set_table_style", "name": "Sales", "style": "TableStyleMedium2"}),
            json!({"action": "set_table_totals_row", "name": "Sales", "visible": true}),
            json!({"action": "set_table_total", "name": "Sales", "column": 1, "function": "sum"}),
            json!({"action": "convert_table_to_range", "name": "Sales"}),
            json!({"action": "rename_table", "name": "Sales", "new_name": "Orders"}),
            json!({"action": "replace_text", "find": "a", "replace": "b"}),
            json!({"action": "set_table_header_row", "name": "Sales", "visible": false}),
            json!({"action": "set_table_filter_button", "name": "Sales", "visible": true}),
            json!({"action": "ignore_errors", "sqref": "A1", "rules": ["formula"]}),
            json!({"action": "reset_ignored_errors"}),
            json!({"action": "set_table_calculated_column", "name": "Sales", "column": 0, "formula": "=1"}),
        ]
    }

    /// The `action` tag of every `OfficeEdit` option of the contract's JSON schema (one `oneOf` option per variant).
    fn contract_actions() -> BTreeSet<String> {
        let schema = serde_json::to_value(schemars::schema_for!(OfficeEdit)).expect("the OfficeEdit schema");
        schema["oneOf"]
            .as_array()
            .expect("the OfficeEdit options")
            .iter()
            .flat_map(|option| option["properties"]["action"]["enum"].as_array().cloned().unwrap_or_default())
            .filter_map(|tag| tag.as_str().map(str::to_owned))
            .collect()
    }

    /// The table: `action: intent | every intent the operation needs`, one row per variant, the intents in alphabetical order.
    const EXPECTED: &str = "\
set_sheet_visibility: content | content
set_cell_note: content | content
delete_cell_note: content | content
threaded_comment: content | content
insert_chart: design | design
edit_chart: design | design
set_chart_data: design | design
set_drawing_anchor: design | design
delete_drawing: design | design
insert_chart_sheet: design | content design
clear_cells: content | content design
sort_range: content | content design
sort_range_keys: data | content data design
remove_duplicates: data | content data design
subtotal: data | content data design
outline_group: design | design
outline_show_levels: design | design
text_to_columns: data | content data design
protect_sheet: design | design
unprotect_sheet: design | design
protect_workbook: design | design
unprotect_workbook: design | design
copy_range: content | content design
auto_fill: content | content design
move_range: content | content design
set_borders: design | design
table_text: content | content
merge: content | content
split: content | content
column_width: design | design
row_height: design | design
set_rows_hidden: design | design
set_columns_hidden: design | design
insert_rows: content | content
delete_rows: content | content
insert_columns: content | content
delete_columns: content | content
freeze_panes: design | design
cell_format: design | design
cell_indent: design | design
cell_underline: design | design
insert_cells: content | content
delete_cells: content | content
set_auto_filter: data | data
apply_filter: data | data
clear_filter: data | data
reapply_filter: data | data
chart_value: data | data
run_macro: content | content
set_page_setup: design | design
insert_page_break: design | design
remove_page_break: design | design
set_print_area: design | design
set_print_titles: design | design
add_conditional_format: design | design
edit_conditional_format: design | design
delete_conditional_format: design | design
move_conditional_format: design | design
clear_conditional_formats: design | design
set_data_bar_options: design | design
set_data_validation: data | data
clear_data_validation: data | data
set_cell_text: content | content
set_calc_mode: data | data
recalculate: data | data
add_defined_name: data | data
edit_defined_name: data | data
delete_defined_name: data | data
create_names_from_selection: data | data
pivot_create: data | content data
pivot_set_spec: data | content data
pivot_set_source: data | content data
pivot_refresh: data | content data
pivot_delete: data | content data
set_sheet_view: design | design
set_window_split: design | design
paint_formats: design | design
apply_cell_style: design | design
add_cell_style: design | design
edit_cell_style: design | design
delete_cell_style: design | design
rename_cell_style: design | design
create_table: data | content data
resize_table: data | content data
set_table_style: design | design
set_table_totals_row: design | content design
set_table_total: data | content data
convert_table_to_range: data | content data
rename_table: data | content data
replace_text: content | content
set_table_header_row: design | content design
set_table_filter_button: design | content design
ignore_errors: design | design
reset_ignored_errors: design | design
set_table_calculated_column: data | content data";

    #[test]
    fn every_office_edit_states_its_intents_in_one_table() {
        let mut actions = BTreeSet::new();
        let rows: Vec<String> = samples()
            .into_iter()
            .map(|sample| {
                let action = sample["action"].as_str().expect("an action").to_owned();
                assert!(actions.insert(action.clone()), "{action} is sampled once");
                let edit: OfficeEdit = serde_json::from_value(sample).unwrap_or_else(|error| panic!("{action}: {error}"));
                let op = Operation::EditOfficeObject { object_id: "1".into(), edit };
                let mut needs: Vec<&str> = op.intents().into_iter().map(name).collect();
                needs.sort();
                format!("{action}: {} | {}", name(op.intent()), needs.join(" "))
            })
            .collect();
        assert_eq!(actions, contract_actions(), "every OfficeEdit variant of the contract has a sample");
        assert_eq!(rows.join("\n"), EXPECTED, "the intents of each OfficeEdit variant");
    }
}

#[cfg(test)]
mod docx_table_option_tests {
    use super::*;

    /// The options of document tables are left out of the JSON when they are not used, so the edits of the other formats read and
    /// write as before, and the engines without them refuse them by name: `above` is DOCX's, `into` is DOCX's, HWPX's and HWP's.
    #[test]
    fn the_document_table_options_are_optional_and_refused_elsewhere() {
        for (json, hangul, others) in [
            (r#"{"action":"insert_rows","row":1,"count":2}"#, None, None),
            (r#"{"action":"insert_rows","row":1,"count":2,"above":true}"#, Some("above"), Some("above")),
            (r#"{"action":"split","row":1,"column":0}"#, None, None),
            (r#"{"action":"split","row":1,"column":0,"into":{"rows":1,"columns":2}}"#, None, Some("DOCX, HWPX and HWP")),
        ] {
            let edit: OfficeEdit = serde_json::from_str(json).expect(json);
            assert_eq!(serde_json::to_string(&edit).unwrap(), json);
            for (result, refused) in [(edit.refuse_docx_options(), hangul), (edit.refuse_document_options(), others)] {
                match (result, refused) {
                    (Ok(()), None) => {}
                    (Err(error), Some(words)) => assert!(error.code == ErrorCode::UnsupportedOperation && error.message.contains(words), "{}", error.message),
                    (result, _) => panic!("{json}: {result:?}"),
                }
            }
        }
    }

    /// The names the DOCX engine's shape table is keyed by (`docx::shape` `PRESETS`).
    #[test]
    fn shape_kinds_have_their_wire_names() {
        use ShapeKind::*;
        let kinds = [Rectangle, Ellipse, Line, Arrow, RoundedRectangle, Triangle, Diamond, RightArrow, LeftArrow, RectangleCallout, Star5];
        let names = kinds.map(|kind| serde_json::to_value(kind).unwrap().as_str().unwrap().to_owned());
        assert_eq!(names, ["rectangle", "ellipse", "line", "arrow", "rounded_rectangle", "triangle", "diamond", "right_arrow", "left_arrow", "rectangle_callout", "star5"]);
        for (name, kind) in names.iter().zip(kinds) {
            assert_eq!(serde_json::from_value::<ShapeKind>(serde_json::json!(name)).unwrap(), kind);
        }
    }
}
#[cfg(test)]
mod public_view_tests {
    use super::*;

    const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

    fn workbook_with_native(preserved: BTreeMap<String, Value>) -> Artifact {
        let mut artifact = Artifact::new(ArtifactKind::Xlsx, "book", "xlsx", ArtifactBody::Workbook(Vec::new()));
        artifact.native = Some(NativeSource {
            asset: AssetRef { sha256: "a".repeat(64), mime: XLSX_MIME.into(), bytes: 4096 },
            mappings: BTreeMap::from([("1".to_owned(), serde_json::json!({"body": "mapping text"}))]),
            preserved,
            preservation: PreservationManifest {
                parts: BTreeMap::from([("xl/workbook.xml".to_owned(), PartFingerprint { sha256: "b".repeat(64), content_type: None, immutable: false })]),
                opaque_regions: vec![OpaqueRegion { part: "xl/drawings/drawing1.xml".into(), anchor: "A1".into(), sha256: "c".repeat(64) }],
            },
        });
        artifact
    }

    #[test]
    fn public_view_keeps_the_listed_native_keys_and_nothing_else() {
        let names = serde_json::json!([{"name": "세율", "scope": null, "refers_to": "Sheet1!$B$2", "hidden": false, "comment": null}]);
        let calc = serde_json::json!({"mode": "manual", "pending": true});
        let artifact = workbook_with_native(BTreeMap::from([
            (WORKBOOK_NAMES_KEY.to_owned(), names.clone()),
            (WORKBOOK_CALC_KEY.to_owned(), calc.clone()),
            ("workbook_raw_part".to_owned(), serde_json::json!("<workbook>raw package XML</workbook>")),
            ("sheet_protection".to_owned(), serde_json::json!({"password": "pw123"})),
        ]));
        let view = artifact.public_view();
        let native = view.native.as_ref().expect("the listed keys reach the window");
        assert_eq!(native.preserved.len(), 2, "only the two listed keys");
        assert_eq!(native.preserved[WORKBOOK_NAMES_KEY], names);
        assert_eq!(native.preserved[WORKBOOK_CALC_KEY], calc);
        assert!(native.mappings.is_empty());
        assert!(native.preservation.parts.is_empty() && native.preservation.opaque_regions.is_empty());
        assert_eq!(native.asset.bytes, 4096, "the asset reference stays: the window parses the artifact back into NativeSource");
        let text = serde_json::to_string(&view).unwrap();
        assert!(!text.contains("raw package XML") && !text.contains("pw123") && !text.contains("mapping text"));
        assert_eq!(artifact.native.as_ref().map(|native| native.preserved.len()), Some(4), "the stored artifact keeps every key");
        let title = artifact.title.as_ptr();
        let moved = artifact.into_public_view();
        assert_eq!(moved.title.as_ptr(), title);
        assert_eq!(serde_json::to_string(&moved).unwrap(), text);
    }

    #[test]
    fn public_view_has_no_native_when_no_listed_key_is_present() {
        let styles = serde_json::json!({"Heading 1": "C00000"});
        let other = workbook_with_native(BTreeMap::from([("design_system_styles".to_owned(), styles)]));
        assert!(other.public_view().native.is_none());
        assert!(workbook_with_native(BTreeMap::new()).public_view().native.is_none());
        assert!(other.native.is_some(), "the stored artifact is unchanged");
    }

    #[test]
    fn a_password_inside_a_listed_value_is_redacted() {
        let calc = serde_json::json!({"mode": "manual", "pending": false, "password": "pw123"});
        let view = workbook_with_native(BTreeMap::from([(WORKBOOK_CALC_KEY.to_owned(), calc)])).public_view();
        assert!(!serde_json::to_string(&view).unwrap().contains("pw123"));
        let kept = view.native.expect("the calculation state is listed");
        assert_eq!(kept.preserved[WORKBOOK_CALC_KEY]["password"], office_password::REDACTED_PASSWORD);
    }

    #[test]
    fn the_public_view_reads_back_as_an_artifact() {
        let calc = serde_json::json!({"mode": "automatic", "pending": false});
        let view = workbook_with_native(BTreeMap::from([(WORKBOOK_CALC_KEY.to_owned(), calc)])).public_view();
        let back: Artifact = serde_json::from_value(serde_json::to_value(&view).unwrap()).expect("the window parses the answer");
        assert_eq!(back.native.expect("native").preserved.len(), 1);
    }
}
