//! Workbook types of the X5-D story (수식 탭 formula tools): the 수식 계산 (Evaluate Formula) step query. Read only: the
//! workbook does not change. The xlsx engine answers it through `artifact.inspect` with `evaluate_step`, and the desktop
//! shows the steps.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One query of 수식 계산 on the formula of `cell`: the formula after `step` steps have been made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookEvaluateStep {
    /// One-based sheet index of the formula cell.
    pub sheet: u32,
    /// A1 address of the formula cell.
    pub cell: String,
    /// Steps already made on this formula; 0 is the formula as written.
    #[serde(default)] pub step: u32,
    /// When present, calculate this unsaved formula on a temporary workbook copy and return its display value.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub formula: Option<String>,
}

/// The answer to [`WorkbookEvaluateStep`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookEvaluateStepResult {
    /// The formula as it now reads, with a leading `=`: each step made is replaced by its value.
    pub formula: String,
    /// The next sub-expression to evaluate, as byte offsets into `formula`. None once the formula is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub underline: Option<WorkbookTextSpan>,
    /// Steps of this formula in all; the query is complete at `step == steps`.
    pub steps: u32,
    /// The underlined sub-expression is a reference to a formula cell: 들어가기 can evaluate that cell.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub enter: Option<WorkbookEvaluateTarget>,
    /// The result the engine computes, as literal text (a number, `"text"`, `TRUE`/`FALSE` or an error). Set when complete.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub value: Option<String>,
}

/// A byte range of the formula text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookTextSpan {
    pub start: usize,
    pub end: usize,
}

/// A formula cell that 들어가기 evaluates: a one-based sheet index and an A1 address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookEvaluateTarget {
    pub sheet: u32,
    pub cell: String,
}

/// The `ignoredError` attribute of each rule of 오류 검사 옵션, in the dialog's order (rule `i` is bit `i` of the rule mask).
/// Excel writes these to the sheet's `ignoredErrors` element when an error is ignored (오류 무시). Checked against Excel's
/// `Range.Errors(n).Ignore` for n = 1 to 9.
pub const IGNORABLE_ERROR_ATTRIBUTES: [&str; 9] = [
    "evalError",
    "twoDigitTextYear",
    "numberStoredAsText",
    "formula",
    "formulaRange",
    "unlockedFormula",
    "emptyCellReference",
    "listDataValidation",
    "calculatedColumn",
];

/// One `ignoredError` of a sheet: the cells whose errors are ignored (`sqref`, space-separated A1 references or ranges) and
/// the attributes of `IGNORABLE_ERROR_ATTRIBUTES` that are set on them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookIgnoredError {
    pub sqref: String,
    pub rules: Vec<String>,
}
