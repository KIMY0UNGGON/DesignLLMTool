//! Checks one typed entry against the data validation of its cell (X5-C), with Excel's meaning of a valid entry.
//! Formulas and list ranges are evaluated by IronCalc on a copy of the workbook, so a check never changes the file.
//! A cell with no alert (ShowError off) accepts any entry, as Excel does. Entries that Excel would convert from text
//! (dates such as `2026-06-01`, times such as `12:00`) are checked as the numbers they become.
use super::*;
use crate::data_validation;
use crate::sqref::{self, Rect};
use ironcalc::base::{cell::CellValue, Model};

/// Scratch cells of the check copy: the last cell of the sheet holds the entry, the one above it holds the formula being evaluated.
const ENTRY_CELL: (i32, i32) = (1_048_576, 16_384);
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
    if !sheet_bytes.windows(b"dataValidations".len()).any(|w| w == b"dataValidations") {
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
    if is_valid(rule, typed, sheet, row, column, model)? {
        return Ok(None);
    }
    let message = if alert.text.is_empty() { DEFAULT_MESSAGE.to_owned() } else { alert.text.clone() };
    Ok(Some(Refusal { style: alert.style, title: alert.title.clone(), message }))
}

const DEFAULT_MESSAGE: &str = "The value does not match the data validation of this cell.";

fn is_valid(rule: &WorkbookValidation, typed: &str, sheet: u32, row: i32, column: i32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let blank = typed.is_empty();
    // A blank entry is 0 for a number and "" for text, as Excel tests it when IgnoreBlank is off.
    let number = if blank { Some(0.0) } else { entry_number(typed) };
    match &rule.kind {
        WorkbookValidationKind::Any => Ok(true),
        WorkbookValidationKind::Whole { operator, formulas } => match number {
            Some(n) => Ok(n.fract() == 0.0 && compare(n, operator, formulas, sheet, model)?),
            None => Ok(false),
        },
        WorkbookValidationKind::Decimal { operator, formulas } | WorkbookValidationKind::Date { operator, formulas } | WorkbookValidationKind::Time { operator, formulas } => match number {
            Some(n) => compare(n, operator, formulas, sheet, model),
            None => Ok(false),
        },
        WorkbookValidationKind::TextLength { operator, formulas } => compare(typed.chars().count() as f64, operator, formulas, sheet, model),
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

fn date_serial(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(['-', '/']).collect();
    if parts.len() != 3 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    let month: i64 = parts[1].parse().ok()?;
    let day: i64 = parts[2].parse().ok()?;
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day) - days_from_civil(1899, 12, 30);
    (days >= 1).then_some(days as f64)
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
            // A range on another sheet is not read here; such a list accepts any entry.
            if range.contains('!') {
                return Ok(true);
            }
            let rect: Rect = sqref::parse_rect(range)?;
            let copy = model()?;
            let mut out = Vec::new();
            for r in rect.r1..=rect.r2 {
                for c in rect.c1..=rect.c2 {
                    match copy.get_cell_value_by_index(sheet, r, c).map_err(invalid)? {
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

/// Whether the custom formula is TRUE for the entry. A reference to the validated cell is replaced by the scratch cell that holds the
/// entry; other references are read as written (on the copy).
fn custom_holds(formula: &str, typed: &str, sheet: u32, row: i32, column: i32, model: &dyn Fn() -> DltResult<Model<'static>>) -> DltResult<bool> {
    let mut copy = model()?;
    let entry = if typed.is_empty() { String::new() } else { typed.to_owned() };
    copy.set_user_input(sheet, ENTRY_CELL.0, ENTRY_CELL.1, entry).map_err(invalid)?;
    let anchor = format!("{}{row}", sqref::column_letters(column));
    let replacement = format!("{}{}", sqref::column_letters(ENTRY_CELL.1), ENTRY_CELL.0);
    let body = substitute_reference(formula.strip_prefix('=').unwrap_or(formula), &anchor, &replacement);
    copy.set_user_input(sheet, FORMULA_CELL.0, FORMULA_CELL.1, format!("={body}")).map_err(invalid)?;
    copy.evaluate();
    Ok(match copy.get_cell_value_by_index(sheet, FORMULA_CELL.0, FORMULA_CELL.1).map_err(invalid)? {
        CellValue::Boolean(b) => b,
        CellValue::Number(n) => n != 0.0,
        _ => false,
    })
}

/// Replaces `anchor` where it stands as a whole cell reference (not part of a longer name, number, or sheet-qualified address).
fn substitute_reference(formula: &str, anchor: &str, replacement: &str) -> String {
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '!' | '.' | ':');
    let mut out = String::new();
    let mut rest = formula;
    while let Some(at) = rest.find(anchor) {
        let before = rest[..at].chars().last();
        let after = rest[at + anchor.len()..].chars().next();
        let whole = !before.is_some_and(is_name) && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(');
        out.push_str(&rest[..at]);
        out.push_str(if whole { replacement } else { anchor });
        rest = &rest[at + anchor.len()..];
    }
    out.push_str(rest);
    out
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

    #[test]
    fn anchor_substitution_skips_longer_names() {
        assert_eq!(substitute_reference("ISNUMBER(I2)", "I2", "XFD1048576"), "ISNUMBER(XFD1048576)");
        assert_eq!(substitute_reference("I20+I2", "I2", "X"), "I20+X");
        assert_eq!(substitute_reference("AI2", "I2", "X"), "AI2");
        assert_eq!(substitute_reference("Sheet2!I2", "I2", "X"), "Sheet2!I2");
    }
}
