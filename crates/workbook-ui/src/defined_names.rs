//! Defined names of a workbook (X5-D): 이름 관리자, 이름 정의 and 선택 영역에서 이름 만들기. The names come from the file
//! (`native.preserved` under `WORKBOOK_NAMES_KEY`); each change sends one `EditOfficeObject`, and the engine keeps the formulas
//! that use a renamed name. The labels are Excel's Korean texts.


pub use super::conditional::{area_text, range_bounds};
use super::*;
pub use designllm_contracts::{Artifact, OfficeEdit, Worksheet, WORKBOOK_NAMES_KEY};
pub use serde_json::{json, Value};

/// Labels of the 이름 관리자, 새 이름, 이름 편집 and 선택 영역에서 이름 만들기 dialogs, as Korean keys (`tr` gives the English).
pub mod labels {
    pub const MANAGER_TITLE: &str = "이름 관리자";
    pub const HEADERS: [&str; 5] = ["이름", "값", "참조 대상", "범위", "설명"];
    pub const NEW_BUTTON: &str = "새로 만들기...";
    pub const EDIT_BUTTON: &str = "편집...";
    pub const DELETE_BUTTON: &str = "삭제";
    pub const CLOSE_BUTTON: &str = "닫기";
    pub const NEW_NAME_TITLE: &str = "새 이름";
    pub const EDIT_NAME_TITLE: &str = "이름 편집";
    pub const NAME_LABEL: &str = "이름:";
    pub const SCOPE_LABEL: &str = "범위:";
    pub const WORKBOOK_SCOPE: &str = "통합 문서";
    pub const COMMENT_LABEL: &str = "설명:";
    pub const REFERS_TO_LABEL: &str = "참조 대상:";
    pub const OK_LABEL: &str = "확인";
    pub const CANCEL_LABEL: &str = "취소";
    pub const FROM_SELECTION_TITLE: &str = "선택 영역에서 이름 만들기";
    pub const FROM_SELECTION_FLAGS: [&str; 4] = ["첫 행", "왼쪽 열", "끝 행", "오른쪽 열"];
}

/// A name as the file lists it: `scope` is the zero-based sheet index, `None` for the workbook. `value` is the 값 the
/// engine computed for a formula name, when the file's list carries one (see `name_value`).
#[derive(Clone, Debug, PartialEq)]
pub struct NameRow {
    pub name: String,
    pub scope: Option<u32>,
    pub refers_to: String,
    pub hidden: bool,
    pub comment: String,
    pub value: Option<String>,
}

/// The fields of a name as the 새 이름 and 이름 편집 windows hold them. `refers_to` has no leading `=`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameDraft {
    pub name: String,
    pub scope: Option<u32>,
    pub refers_to: String,
    pub comment: String,
    pub hidden: bool,
}

/// The name windows open on the active workbook.
#[derive(Clone, Debug, PartialEq)]
pub enum NameDialog {
    /// 이름 관리자: `selected` is the row chosen for 편집 or 삭제.
    Manager { selected: Option<usize> },
    /// 새 이름 (`original` None) or 이름 편집 of the name `original` (its name and scope). `from_manager` returns to the manager.
    Edit { original: Option<(String, Option<u32>)>, draft: NameDraft, from_manager: bool },
    /// 선택 영역에서 이름 만들기 for the A1 `range`; `flags` are the top row, the left column, the bottom row and the right column.
    FromSelection { range: String, flags: [bool; 4] },
}

/// The names of the file, in file order.
pub fn parse_rows(value: Option<&Value>) -> Vec<NameRow> {
    let Some(items) = value.and_then(Value::as_array) else { return Vec::new() };
    items
        .iter()
        .filter_map(|item| {
            Some(NameRow {
                name: item.get("name")?.as_str()?.to_owned(),
                scope: item.get("scope").and_then(Value::as_u64).map(|s| s as u32),
                refers_to: item.get("refers_to").and_then(Value::as_str).unwrap_or("").to_owned(),
                hidden: item.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                comment: item.get("comment").and_then(Value::as_str).unwrap_or("").to_owned(),
                value: item.get("value").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect()
}

/// The defined names of the open workbook's file, as the engine listed them into `native.preserved` when it read the file.
pub fn file_names(artifact: Option<&Artifact>) -> Vec<NameRow> {
    parse_rows(artifact.and_then(|a| a.native.as_ref()).and_then(|n| n.preserved.get(WORKBOOK_NAMES_KEY)))
}

/// The defined names of the file, as the reference trace reads them (`trace.rs`).
pub fn name_refs(value: Option<&Value>) -> Vec<super::trace::NameRef> {
    parse_rows(value)
        .into_iter()
        .map(|row| super::trace::NameRef { name: row.name, scope: row.scope.map(|sheet| sheet as usize), refers_to: row.refers_to })
        .collect()
}

/// The scope as the name windows show it: 통합 문서 for the workbook, else the sheet's name.
pub fn scope_label(scope: Option<u32>, sheet_names: &[String]) -> String {
    match scope {
        None => designllm_desktop_ui::i18n::tr(labels::WORKBOOK_SCOPE).into_owned(),
        Some(index) => sheet_names.get(index as usize).cloned().unwrap_or_default(),
    }
}

/// The largest range that 이름 관리자 lists element by element, measured (`arrays` in `defined_names_truth.json`). A larger range
/// shows `{...}` here so that the dialog stays quick; Excel above this size is not measured.
const LIST_CELL_LIMIT: u64 = 100_000;

/// A name's 값 as Excel 16 ko-KR draws it (measured, `defined_names_truth.json`). `engine` is the value the engine computed for
/// a formula name, if it did; the text decides everything else:
/// - a text constant (`"hello"`) shows its text, a number constant shows `constant_number`;
/// - a formula with a function call, a parenthesis or a percent sign (`SUM(...)`, `(1+2)`, `50%`) shows `{...}`;
/// - a reference to one cell shows the cell's display text; a range shows an array text: `;` between rows, `,` between
///   columns, every element in quotes, an empty cell as `""` (`{"10";"20";"30"}`, `{"15","17";"0.25",""}`);
/// - a 3-D reference (`Sheet1:Sheet2!$B$2`) shows `{...}`;
/// - any other formula (`TaxRate*100`, `1/0`, `"a"&"b"`) shows the engine's value, blank when there is none.
pub fn name_value(refers_to: &str, sheets: &[Worksheet], engine: Option<&str>) -> String {
    let text = refers_to.trim();
    if let Some(literal) = text_constant(text) {
        return literal;
    }
    if is_number_literal(text) {
        return constant_number(text).unwrap_or_default();
    }
    if is_array_formula(text) || reads_through_sheet(text) {
        return "{...}".into();
    }
    let from_engine = || engine.unwrap_or_default().to_owned();
    let Some((sheet_part, address)) = text.rsplit_once('!') else { return from_engine() };
    if sheet_part.contains(':') {
        return "{...}".into();
    }
    let sheet = sheet_part.trim_matches('\'').replace("''", "'");
    let Some(((top, left), (bottom, right))) = range_bounds(&address.replace('$', "")) else { return from_engine() };
    let Some(ws) = sheets.iter().find(|ws| ws.name == sheet) else { return from_engine() };
    let display = |row: u32, col: u32| ws.cells.get(&format!("{}{row}", column_name(col))).map_or_else(String::new, |cell| cell.display.clone());
    if top == bottom && left == right {
        return display(top, left);
    }
    let cells = u64::from(bottom - top + 1) * u64::from(right - left + 1);
    if cells > LIST_CELL_LIMIT {
        return "{...}".into();
    }
    let rows: Vec<String> = (top..=bottom).map(|row| (left..=right).map(|col| array_element(&display(row, col))).collect::<Vec<_>>().join(",")).collect();
    format!("{{{}}}", rows.join(";"))
}

/// Whether a refers-to text is a plain number (`6.28318`, `-2`, `1E+3`).
fn is_number_literal(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')) && text.parse::<f64>().is_ok()
}

/// A number constant as 이름 관리자 shows it (measured, `constants` in the truth file): its first 15 significant digits, cut
/// rather than rounded, in plain digits with no exponent and no trailing zeros (`0.1234567890123449` shows
/// `0.123456789012344`, `1E+20` shows `100000000000000000000`, `1.5E-10` shows `0.00000000015`).
pub fn constant_number(text: &str) -> Option<String> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], unsigned[at + 1..].parse::<i64>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (whole.is_empty() && fraction.is_empty()) || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The digits, and how many of them come before the decimal point.
    let mut digits = format!("{whole}{fraction}");
    let mut point = whole.len() as i64 + exponent;
    let leading = digits.len() - digits.trim_start_matches('0').len();
    digits.drain(..leading);
    point -= leading as i64;
    if digits.is_empty() {
        return Some("0".into());
    }
    let significant: String = digits.trim_end_matches('0').chars().take(15).collect();
    let plain = if point <= 0 {
        format!("0.{}{significant}", "0".repeat(point.unsigned_abs() as usize))
    } else if point as usize >= significant.len() {
        format!("{significant}{}", "0".repeat(point as usize - significant.len()))
    } else {
        let (whole, fraction) = significant.split_at(point as usize);
        format!("{whole}.{fraction}")
    };
    Some(if negative { format!("-{plain}") } else { plain })
}

/// The text of a text constant, without its quotes; two quotes inside it are one quote. None for any other text.
pub fn text_constant(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '"' && chars.next() != Some('"') {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// Whether the formula reads a name through a sheet (`Sheet1!L1_Q*3`, `Sheet2!Local_Total*2`). Excel shows {...} for such a formula,
/// where a formula that reads cells through a sheet shows its value (measured: `testdata` 06 truth, `Sheet1!$XFD$10*2` is 200).
fn reads_through_sheet(text: &str) -> bool {
    text.match_indices('!').any(|(at, _)| {
        let run: String = text[at + 1..].chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '$')).collect();
        !run.is_empty() && range_bounds(&run.replace('$', "")).is_none()
    })
}

/// Whether a formula has a function call, a parenthesis or a percent sign outside its quoted texts and sheet names. Excel
/// draws such a formula's 값 as `{...}` whatever it computes (measured: `=ABS(-2)+1`, `=(1+2)`, `=-(2*3)`, `=50%`,
/// `=SUM(...)+1`, `=NA()`). A quoted text or a quoted sheet name is one token here; that is not measured in Excel.
pub fn is_array_formula(text: &str) -> bool {
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '%' => return true,
                _ => {}
            },
        }
    }
    false
}

/// An element of an array value: its text in quotes, with a quote inside doubled.
fn array_element(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The names 이름 관리자 lists, in Excel's order: hidden names are left out (Excel does not list them), the rest sort by
/// name without case, and a sheet name comes before a workbook name of the same name (measured: `TaxRate` on Sheet2 is
/// listed before `TaxRate` of the workbook, whatever the file's order).
pub fn listed_names(rows: &[NameRow]) -> Vec<NameRow> {
    let mut listed: Vec<NameRow> = rows.iter().filter(|row| !row.hidden).cloned().collect();
    listed.sort_by(|a, b| {
        a.name.to_lowercase().cmp(&b.name.to_lowercase()).then((a.scope.is_none()).cmp(&b.scope.is_none())).then(a.scope.cmp(&b.scope))
    });
    listed
}

/// The absolute reference of a range on a sheet, written as the Refers To box shows it: `Sheet1!$A$1:$B$2`.
pub fn absolute_reference(sheet: &str, (top, left): (u32, u32), (bottom, right): (u32, u32)) -> String {
    let quoted = if !sheet.is_empty() && sheet.chars().all(|c| c.is_alphanumeric() || c == '_') {
        sheet.to_owned()
    } else {
        format!("'{}'", sheet.replace('\'', "''"))
    };
    let cell = |row: u32, col: u32| format!("${}${row}", column_name(col));
    if top == bottom && left == right {
        format!("{quoted}!{}", cell(top, left))
    } else {
        format!("{quoted}!{}:{}", cell(top, left), cell(bottom, right))
    }
}

pub fn text_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("{key}가 필요합니다"))
}

pub fn scope_arg(args: &Value, key: &str) -> Option<u32> {
    args.get(key).and_then(Value::as_u64).map(|s| s as u32)
}

pub fn optional_text_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_references_follow_excel_quoting() {
        assert_eq!(absolute_reference("Sheet1", (1, 1), (1, 1)), "Sheet1!$A$1");
        assert_eq!(absolute_reference("Sheet1", (1, 1), (2, 2)), "Sheet1!$A$1:$B$2");
        assert_eq!(absolute_reference("My Sales", (3, 2), (3, 2)), "'My Sales'!$B$3");
        assert_eq!(absolute_reference("It's", (1, 1), (1, 1)), "'It''s'!$A$1");
    }

    #[test]
    fn names_are_read_from_the_file_list() {
        let list = serde_json::json!([
            {"name": "Sales", "scope": null, "refers_to": "Sheet1!$A$1", "hidden": false, "comment": null},
            {"name": "Tax", "scope": 1, "refers_to": "Other!$B$2:$B$5", "hidden": true, "comment": "rate"},
        ]);
        let rows = parse_rows(Some(&list));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].scope, None);
        assert_eq!(rows[1].scope, Some(1));
        assert!(rows[1].hidden);
        assert_eq!(rows[1].comment, "rate");
        assert!(parse_rows(None).is_empty());
    }

    /// The ranges Excel listed element by element (`arrays` in the truth file): up to 100000 cells, and text ranges too.
    #[test]
    fn ranges_are_listed_element_by_element_up_to_100000_cells() {
        let cell = |text: String| json!({ "input": text, "display": text, "bold": false, "italic": false });
        let mut cells = serde_json::Map::new();
        for row in 1..=100_000u32 {
            cells.insert(format!("A{row}"), cell(row.to_string()));
        }
        for row in 1..=500u32 {
            cells.insert(format!("E{row}"), cell(format!("{row:03}{}", "x".repeat(97))));
        }
        let sheet: Worksheet = serde_json::from_value(json!({ "name": "Sheet3", "visible": true, "rows": 100_000, "columns": 26, "cells": cells })).expect("a sheet");
        let sheets = std::slice::from_ref(&sheet);
        for size in [6_000usize, 10_000, 100_000] {
            let value = name_value(&format!("Sheet3!$A$1:$A${size}"), sheets, None);
            assert!(value.starts_with("{\"1\";\"2\";\"3\";\"4\";\"5\";\"6\";\"7\";\"8\";\"9\";"), "{size} cells: {}", &value[..40]);
            assert_eq!(value.matches(';').count(), size - 1, "one element per cell, {size} cells");
        }
        let texts = name_value("Sheet3!$E$1:$E$500", sheets, None);
        assert!(texts.starts_with("{\"001xxx"), "the 100-character texts are listed: {}", &texts[..20]);
        assert_eq!(texts.matches(';').count(), 499, "one element per row");
    }

    #[test]
    fn quoted_texts_and_sheet_names_are_not_parentheses() {
        assert!(is_array_formula("SUM(A1)"));
        assert!(is_array_formula("(1+2)"));
        assert!(is_array_formula("50%"));
        assert!(!is_array_formula("TaxRate*100"));
        assert!(!is_array_formula("\"a(b\"&\"c\""));
        assert!(!is_array_formula("'Sales (2025)'!$A$1"));
        assert_eq!(text_constant("\"a\"\"b\""), Some("a\"b".to_owned()));
        assert_eq!(text_constant("\"a\"&\"b\""), None);
        assert_eq!(constant_number("-0.5").as_deref(), Some("-0.5"));
    }
}

#[cfg(test)]
mod qualified_name_tests {
    use super::*;

    #[test]
    fn a_formula_that_reads_a_name_through_a_sheet_shows_braces() {
        // Measured (testdata 06 truth): Sheet1!L1_Q*3 and Sheet2!Local_Total*2 show {...}; an unqualified name shows its value.
        assert_eq!(name_value("Sheet1!L1_Q*3", &[], Some("0.6")), "{...}");
        assert_eq!(name_value("Sheet2!Local_Total*2", &[], Some("14")), "{...}");
        assert_eq!(name_value("TaxRate*100", &[], Some("10")), "10");
    }
}
