//! Checks one typed entry against the data validation of its cell (X5-C), with Excel's meaning of a valid entry.
//! Formulas and list ranges are evaluated by IronCalc on a copy of the workbook, so a check never changes the file.
//! A cell with no alert (ShowError off) accepts any entry, as Excel does. Entries that Excel would convert from text
//! (dates such as `2026-06-01`, times such as `12:00`) are checked as the numbers they become.
use super::*;
use crate::data_validation;
use crate::sqref::{self, Rect};
use ironcalc::base::{cell::CellValue, Model};

/// Scratch cell of the check copy that holds the formula being evaluated. The entry itself is written into the validated cell.
const FORMULA_CELL: (i32, i32) = (1_048_575, 16_384);

/// The alert that an entry breaking its cell's validation raises.
pub(crate) struct Refusal {
    pub style: WorkbookAlertStyle,
    /// The alert's own title (its `errorTitle`), empty for Excel's default title.
    pub title: String,
    pub message: String,
}

/// Returns the alert for `typed` in the cell at (`row`, `column`) (one-based), or None when the entry passes or no alert applies.
/// `model` builds the workbook copy on demand, so a cell without a rule costs nothing.
pub(crate) fn check_entry(
    sheet_bytes: &[u8],
    sheet: u32,
    row: i32,
    column: i32,
    typed: &str,
    model: &dyn Fn() -> DltResult<Model<'static>>,
) -> DltResult<Option<Refusal>> {
    // A sheet without a validation block (the common case) is left alone without parsing it.
    if !std::str::from_utf8(sheet_bytes).map_err(invalid)?.contains("dataValidations") {
        return Ok(None);
    }
    let validations = data_validation::view(sheet_bytes)?;
    let covers = |r: &str| sqref::parse_rect(r).map(|rect| rect.r1 <= row && row <= rect.r2 && rect.c1 <= column && column <= rect.c2).unwrap_or(false);
    let Some(found) = validations.iter().find(|v| v.ranges.iter().any(|r| covers(r))) else { return Ok(None) };
    let rule = &found.rule;
    let Some(alert) = rule.alert.as_ref() else { return Ok(None) };
    if matches!(rule.kind, WorkbookValidationKind::Any) || (typed.is_empty() && rule.ignore_blank) {
        return Ok(None);
    }
    // Relative references of a rule are written against the top-left cell of its first range; each cell reads them shifted by its offset.
    let anchor = sqref::parse_rect(&found.ranges[0])?;
    let kind = shifted(&rule.kind, row - anchor.r1, column - anchor.c1)?;
    if is_valid(&kind, typed, sheet, row, column, model)? {
        return Ok(None);
    }
    let message = if alert.text.is_empty() { DEFAULT_MESSAGE.to_owned() } else { alert.text.clone() };
    Ok(Some(Refusal { style: alert.style, title: alert.title.clone(), message }))
}

const DEFAULT_MESSAGE: &str = "The value does not match the data validation of this cell.";

/// The rule's kind with every relative reference moved by `(dr, dc)`. Operands and list ranges are written in the same way.
fn shifted(kind: &WorkbookValidationKind, dr: i32, dc: i32) -> DltResult<WorkbookValidationKind> {
    let all = |formulas: &[String]| formulas.iter().map(|f| shift_refs(f, dr, dc)).collect::<DltResult<Vec<_>>>();
    Ok(match kind {
        WorkbookValidationKind::Any => WorkbookValidationKind::Any,
        WorkbookValidationKind::Whole { operator, formulas } => WorkbookValidationKind::Whole { operator: operator.clone(), formulas: all(formulas)? },
        WorkbookValidationKind::Decimal { operator, formulas } => WorkbookValidationKind::Decimal { operator: operator.clone(), formulas: all(formulas)? },
        WorkbookValidationKind::Date { operator, formulas } => WorkbookValidationKind::Date { operator: operator.clone(), formulas: all(formulas)? },
        WorkbookValidationKind::Time { operator, formulas } => WorkbookValidationKind::Time { operator: operator.clone(), formulas: all(formulas)? },
        WorkbookValidationKind::TextLength { operator, formulas } => WorkbookValidationKind::TextLength { operator: operator.clone(), formulas: all(formulas)? },
        WorkbookValidationKind::List { source } => WorkbookValidationKind::List {
            source: match source {
                WorkbookListSource::Items { values } => WorkbookListSource::Items { values: values.clone() },
                WorkbookListSource::Range { range } => WorkbookListSource::Range { range: shift_refs(range, dr, dc)? },
            },
        },
        WorkbookValidationKind::Custom { formula } => WorkbookValidationKind::Custom { formula: shift_refs(formula, dr, dc)? },
    })
}

fn is_valid(kind: &WorkbookValidationKind, typed: &str, sheet: u32, row: i32, column: i32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let blank = typed.is_empty();
    // A blank entry is 0 for a number and "" for text, as Excel tests it when IgnoreBlank is off.
    let number = if blank { Some(0.0) } else { entry_number(typed) };
    match kind {
        WorkbookValidationKind::Any => Ok(true),
        WorkbookValidationKind::Whole { operator, formulas } => match number {
            Some(n) => Ok(n.fract() == 0.0 && compare(n, operator, formulas, sheet, model)?),
            None => Ok(false),
        },
        WorkbookValidationKind::Decimal { operator, formulas } | WorkbookValidationKind::Date { operator, formulas } | WorkbookValidationKind::Time { operator, formulas } => match number {
            Some(n) => compare(n, operator, formulas, sheet, model),
            None => Ok(false),
        },
        WorkbookValidationKind::TextLength { operator, formulas } => compare(typed.encode_utf16().count() as f64, operator, formulas, sheet, model),
        WorkbookValidationKind::List { source } => list_contains(source, typed, sheet, model),
        WorkbookValidationKind::Custom { formula } => custom_holds(formula, typed, sheet, row, column, model),
    }
}

/// The number an entry stands for: a number as typed, a date (`2026-06-01`, `2026/6/1`) as its serial, or a time (`12:00`) as its fraction of a day.
fn entry_number(typed: &str) -> Option<f64> {
    let text = typed.trim();
    if let Ok(n) = text.parse::<f64>() {
        return n.is_finite().then_some(n);
    }
    date_serial(text).or_else(|| time_fraction(text))
}

pub(crate) fn date_serial(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(['-', '/']).collect();
    if parts.len() != 3 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    let month: i64 = parts[1].parse().ok()?;
    let day: i64 = parts[2].parse().ok()?;
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day) - days_from_civil(1899, 12, 30);
    (days >= 1).then_some(days as f64)
}

/// The days of a month in the Gregorian calendar; February has 29 days in leap years.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `HH:MM` or `HH:MM:SS` as the fraction of a day.
fn time_fraction(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(':').collect();
    let units: &[f64] = match parts.len() {
        2 => &[3600.0, 60.0],
        3 => &[3600.0, 60.0, 1.0],
        _ => return None,
    };
    let mut seconds = 0.0;
    for (part, unit) in parts.iter().zip(units) {
        let value: f64 = part.parse().ok()?;
        if value < 0.0 {
            return None;
        }
        seconds += value * unit;
    }
    (seconds < 86_400.0).then_some(seconds / 86_400.0)
}

/// `value` against the operator and its operands. Operands that are not numbers are formulas, evaluated on the copy.
fn compare(value: f64, operator: &str, formulas: &[String], sheet: u32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let mut operands = Vec::new();
    for text in formulas {
        operands.push(operand(text, sheet, model)?);
    }
    let first = operands.first().copied().unwrap_or(0.0);
    let second = operands.get(1).copied().unwrap_or(0.0);
    Ok(match operator {
        "between" => first <= value && value <= second,
        "notBetween" => !(first <= value && value <= second),
        "equal" => value == first,
        "notEqual" => value != first,
        "greaterThan" => value > first,
        "lessThan" => value < first,
        "greaterThanOrEqual" => value >= first,
        "lessThanOrEqual" => value <= first,
        _ => return Err(invalid("unknown validation operator")),
    })
}

fn operand(text: &str, sheet: u32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<f64> {
    let text = text.trim();
    if let Some(n) = entry_number(text) {
        return Ok(n);
    }
    let mut copy = model()?;
    copy.set_user_input(sheet, FORMULA_CELL.0, FORMULA_CELL.1, format!("={text}")).map_err(invalid)?;
    copy.evaluate();
    match copy.get_cell_value_by_index(sheet, FORMULA_CELL.0, FORMULA_CELL.1).map_err(invalid)? {
        CellValue::Number(n) => Ok(n),
        _ => Err(invalid("a validation operand must be a number, a date, or a formula that gives one")),
    }
}

/// Whether the entry is one of the list's values (case-insensitive, as Excel compares list entries).
fn list_contains(source: &WorkbookListSource, typed: &str, sheet: u32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let values: Vec<String> = match source {
        WorkbookListSource::Items { values } => values.clone(),
        WorkbookListSource::Range { range } => {
            // A range on another sheet is read from that sheet ('Name'!A1:A2 or Name!A1:A2). A sheet that does not exist gives no values.
            let copy = model()?;
            let (target, reference) = match range.rsplit_once('!') {
                Some((name, reference)) => {
                    let name = name.trim_matches('\'').replace("''", "'");
                    match copy.workbook.get_worksheet_names().iter().position(|n| n.eq_ignore_ascii_case(&name)) {
                        Some(index) => (index as u32, reference),
                        None => return Ok(false),
                    }
                }
                None => (sheet, range.as_str()),
            };
            let rect: Rect = sqref::parse_rect(reference)?;
            let mut out = Vec::new();
            for r in rect.r1..=rect.r2 {
                for c in rect.c1..=rect.c2 {
                    match copy.get_cell_value_by_index(target, r, c).map_err(invalid)? {
                        CellValue::String(s) if !s.is_empty() => out.push(s),
                        CellValue::Number(n) => out.push(if n.fract() == 0.0 { format!("{}", n as i64) } else { n.to_string() }),
                        CellValue::Boolean(b) => out.push(if b { "TRUE".into() } else { "FALSE".into() }),
                        _ => {}
                    }
                }
            }
            out
        }
    };
    Ok(values.iter().any(|v| v.eq_ignore_ascii_case(typed)))
}

/// Whether the custom formula is TRUE for the entry. The entry is written into the validated cell of the copy, so every reference
/// to that cell (relative, absolute, or inside a range) reads the new value, as Excel evaluates it.
fn custom_holds(formula: &str, typed: &str, sheet: u32, row: i32, column: i32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let mut copy = model()?;
    copy.set_user_input(sheet, row, column, typed.to_owned()).map_err(invalid)?;
    let body = formula.strip_prefix('=').unwrap_or(formula);
    copy.set_user_input(sheet, FORMULA_CELL.0, FORMULA_CELL.1, format!("={body}")).map_err(invalid)?;
    copy.evaluate();
    Ok(match copy.get_cell_value_by_index(sheet, FORMULA_CELL.0, FORMULA_CELL.1).map_err(invalid)? {
        CellValue::Boolean(b) => b,
        CellValue::Number(n) => n != 0.0,
        _ => false,
    })
}

/// Moves every relative reference of `formula` by `dr` rows and `dc` columns, as copying the formula to that cell does.
fn shift_refs(formula: &str, dr: i32, dc: i32) -> DltResult<String> {
    crate::refshift::translate(formula, dr.into(), dc.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_numbers_match_excel() {
        assert_eq!(date_serial("2026-06-01"), Some(46174.0));
        assert_eq!(date_serial("2025/12/31"), Some(46022.0));
        assert_eq!(date_serial("2026-13-01"), None);
        assert_eq!(time_fraction("12:00"), Some(0.5));
        assert_eq!(entry_number("abc"), None);
    }

    /// Excel's calendar: a day beyond the month's length is not a date (2024 is a leap year, 2023 and 1900-based months are not).
    #[test]
    fn impossible_calendar_dates_are_not_dates() {
        assert_eq!(date_serial("2024-02-29"), Some(45351.0));
        assert_eq!(date_serial("2024-02-30"), None);
        assert_eq!(date_serial("2023-02-29"), None);
        assert_eq!(date_serial("2024-04-31"), None);
        assert_eq!(date_serial("2000-02-29"), Some(36585.0));
        assert_eq!(date_serial("1900-02-29"), None);
    }

    #[test]
    fn relative_references_move_and_absolute_parts_stay() {
        assert_eq!(shift_refs("H1", 0, 1).unwrap(), "I1");
        assert_eq!(shift_refs("H$1", 0, 1).unwrap(), "I$1");
        assert_eq!(shift_refs("$H1", 1, 0).unwrap(), "$H2");
        assert_eq!(shift_refs("$C$1<5", 1, 0).unwrap(), "$C$1<5");
        assert_eq!(shift_refs("COUNTIF($E$1:$E$3,E1)=1", 1, 0).unwrap(), "COUNTIF($E$1:$E$3,E2)=1");
        assert_eq!(shift_refs("ISNUMBER(D1)", 1, 0).unwrap(), "ISNUMBER(D2)");
        assert_eq!(shift_refs("LOG10(D1)", 1, 0).unwrap(), "LOG10(D2)");
        assert_eq!(shift_refs("\"A1\"&D1", 1, 0).unwrap(), "\"A1\"&D2");
        assert_eq!(shift_refs("Sheet2!$A$1:A2", 1, 0).unwrap(), "Sheet2!$A$1:A3");
        assert_eq!(shift_refs("H1", -1, 0).unwrap(), "#REF!");
        // A sheet name that looks like a cell keeps its name, and whole columns move.
        assert_eq!(shift_refs("'Q1 매출'!$A$1:$A$5", 1, 0).unwrap(), "'Q1 매출'!$A$1:$A$5");
        assert_eq!(shift_refs("'Q1 매출'!A1", 1, 1).unwrap(), "'Q1 매출'!B2");
        assert_eq!(shift_refs("COUNTIF(A:A,A1)=1", 0, 1).unwrap(), "COUNTIF(B:B,B1)=1");
    }

    /// A list on another sheet accepts its values from that sheet only (Lists!A1:A2 holds cat and dog), in the main block and in the extension.
    #[test]
    fn a_list_on_another_sheet_accepts_only_its_values() {
        let make = || -> DltResult<Model<'static>> {
            let mut model = Model::new_empty("Workbook", "en", "UTC", "en").map_err(invalid)?;
            model.new_sheet();
            model.rename_sheet("Sheet2", "Lists").map_err(invalid)?;
            model.set_user_input(1, 1, 1, "cat".into()).map_err(invalid)?;
            model.set_user_input(1, 2, 1, "dog".into()).map_err(invalid)?;
            Ok(model)
        };
        let main = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dataValidations count="1"><dataValidation type="list" sqref="G1" showErrorMessage="1"><formula1>Lists!$A$1:$A$2</formula1></dataValidation></dataValidations></worksheet>"#;
        let ext = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><sheetData/><extLst><ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="list" showErrorMessage="1"><x14:formula1><xm:f>Lists!$A$1:$A$2</xm:f></x14:formula1><xm:sqref>G1</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst></worksheet>"#;
        for sheet_xml in [main, ext] {
            let refused = |typed: &str| check_entry(sheet_xml.as_bytes(), 0, 1, 7, typed, &make).unwrap().is_some();
            assert!(!refused("cat"), "{sheet_xml}");
            assert!(!refused("DOG"));
            assert!(refused("fish"));
        }
    }

    /// A list on a sheet whose name holds a cell-like word is the same list for every row of the rule.
    #[test]
    fn a_list_on_a_sheet_named_like_a_cell_holds_below_the_first_row() {
        let make = || -> DltResult<Model<'static>> {
            let mut model = Model::new_empty("Workbook", "en", "UTC", "en").map_err(invalid)?;
            model.new_sheet();
            model.rename_sheet("Sheet2", "Q1 매출").map_err(invalid)?;
            model.set_user_input(1, 1, 1, "cat".into()).map_err(invalid)?;
            Ok(model)
        };
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dataValidations count="1"><dataValidation type="list" showErrorMessage="1" sqref="G1:G3"><formula1>'Q1 매출'!$A$1:$A$5</formula1></dataValidation></dataValidations></worksheet>"#;
        for row in 1..=3 {
            let refused = |typed: &str| check_entry(xml.as_bytes(), 0, row, 7, typed, &make).unwrap().is_some();
            assert!(!refused("cat"), "row {row}");
            assert!(refused("fish"), "row {row}");
        }
    }
}
