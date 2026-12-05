//! AutoFilter and freeze commands of the grid. The funnel on each header cell of a filtered range opens the column menu
//! (sort, clear, criteria, value list). The menu and the commands send one AutoFilter edit each through `invoke_ui`, so
//! the MCP and ribbon paths run the same code.

use super::*;
use crate::i18n::{language, Language};
use designllm_contracts::{FilterCondition, FilterCriteria, FilterOperator, OfficeEdit, Worksheet};
use eframe::egui::{Area, Frame, Order, Shape};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Column popup of one funnel. `column` is zero-based and absolute, as every `OfficeEdit` column index is.
#[derive(Clone, Debug, Default)]
pub(super) struct FilterMenu {
    sheet: usize,
    column: u32,
    anchor: Pos2,
    search: String,
    /// The popup is shown. Choosing a dialog row closes the popup and keeps the dialog.
    open: bool,
    /// The submenu the pointer is on, and whether the periods submenu under 해당 기간의 모든 날짜 is open.
    submenu: Option<Submenu>,
    periods: bool,
    /// The criteria dialog while it is open.
    dialog: Option<Dialog>,
    /// Ticked values; the empty string stands for blank cells. `None` until the popup first draws.
    checked: Option<BTreeSet<String>>,
    /// Expanded groups of the date tree: a year, or a year and month.
    expanded: BTreeSet<String>,
    /// Areas of the popup and its submenus as drawn this frame. A press outside them closes the popup.
    rects: Vec<Rect>,
}

/// The submenus of the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Submenu {
    Text,
    Number,
    Date,
    Periods,
}

/// The criteria dialog: 사용자 지정 자동 필터, or 상위 10 자동 필터 when `top10` is set.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dialog {
    kind: Kind,
    top10: bool,
    /// Operator index of the first condition, and of the second one (`None` is the empty row).
    first: usize,
    value: String,
    second: Option<usize>,
    second_value: String,
    /// 또는 instead of 그리고 between the two conditions.
    or: bool,
    /// Top 10 only: 상위 (`true`) or 하위, and 백분율 (`true`) or 항목.
    top: bool,
    percent: bool,
}

/// What a submenu row does. Dialog rows open the criteria dialog; apply rows set their criterion at once, as Excel does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Dialog(usize),
    Top10,
    Custom,
    Apply(Choice),
    Periods,
}

/// One submenu row; `None` is a separator.
type Row = Option<(&'static str, Pick)>;

/// The icon at the left of a popup row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    SortAsc,
    SortDesc,
    ClearFilter,
    Blank,
}

/// Criteria operators by index, with Excel's ko-KR labels. `operator_label` gives the date words for 2 and 4.
const OPERATORS: [&str; 14] = [
    "같음", "같지 않음", "보다 큼", "크거나 같음", "보다 작음", "작거나 같음", "시작 문자", "끝 문자", "포함", "포함하지 않음",
    "해당 범위", "상위 10", "평균 초과", "평균 미만",
];

fn operator_label(kind: Kind, index: usize) -> &'static str {
    match (kind, index) {
        (Kind::Date, 2) => "이후",
        (Kind::Date, 4) => "이전",
        _ => OPERATORS[index],
    }
}

/// The operators a criteria dialog offers for a kind of column, in Excel's order.
fn dialog_operators(kind: Kind) -> &'static [usize] {
    match kind {
        Kind::Text => &[0, 1, 6, 7, 8, 9],
        Kind::Number => &[0, 1, 2, 3, 4, 5],
        Kind::Date => &[0, 1, 4, 2],
    }
}

/// The comparison of an operator index from 0 to 9, or `None` for the indices that are not plain comparisons.
fn simple_operator(index: usize) -> Option<FilterOperator> {
    [
        FilterOperator::Equal,
        FilterOperator::NotEqual,
        FilterOperator::GreaterThan,
        FilterOperator::GreaterThanOrEqual,
        FilterOperator::LessThan,
        FilterOperator::LessThanOrEqual,
        FilterOperator::BeginsWith,
        FilterOperator::EndsWith,
        FilterOperator::Contains,
        FilterOperator::NotContains,
    ]
    .get(index)
    .copied()
}

/// Where the visible grid is on screen. The numbers are the ones the cell painter uses.
pub(super) struct Funnels<'a> {
    pub(super) origin: Pos2,
    pub(super) gutter: f32,
    pub(super) row_header: f32,
    pub(super) x_axis: &'a Axis,
    pub(super) y_axis: &'a Axis,
    pub(super) band: super::Band,
    pub(super) viewport: Rect,
    pub(super) zoom: f32,
}

/// ((top, left), (bottom, right)) of an A1 range, one-based.
fn bounds_of(range: &str) -> Option<((u32, u32), (u32, u32))> {
    let (start, end) = range.split_once(':')?;
    let (r1, c1) = parse_address(start)?;
    let (r2, c2) = parse_address(end)?;
    Some(((r1.min(r2), c1.min(c2)), (r1.max(r2), c1.max(c2))))
}

pub(super) fn area_text(top: u32, left: u32, bottom: u32, right: u32) -> String {
    format!("{}{}:{}{}", column_name(left), top, column_name(right), bottom)
}

fn inside(bounds: ((u32, u32), (u32, u32)), (row, col): (u32, u32)) -> bool {
    let ((top, left), (bottom, right)) = bounds;
    (top..=bottom).contains(&row) && (left..=right).contains(&col)
}

/// The block of filled cells around (`row`, `col`), the region Excel uses when a filter starts from one cell.
pub(super) fn current_region(ws: &Worksheet, row: u32, col: u32) -> ((u32, u32), (u32, u32)) {
    let filled = |r: u32, c: u32| ws.cells.get(&format!("{}{r}", column_name(c))).is_some_and(|cell| !cell.input.is_empty());
    let (mut top, mut left, mut bottom, mut right) = (row, col, row, col);
    loop {
        let before = (top, left, bottom, right);
        if top > 1 && (left..=right).any(|c| filled(top - 1, c)) { top -= 1; }
        if bottom < MAX_ROW && (left..=right).any(|c| filled(bottom + 1, c)) { bottom += 1; }
        if left > 1 && (top..=bottom).any(|r| filled(r, left - 1)) { left -= 1; }
        if right < MAX_COL && (top..=bottom).any(|r| filled(r, right + 1)) { right += 1; }
        if before == (top, left, bottom, right) { break; }
    }
    ((top, left), (bottom, right))
}

/// What the criteria choice of a funnel menu applies: a criteria operator (an index into `OPERATORS`), or one Excel
/// date period (a `dynamicFilter` type such as `M5` or `thisWeek`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Op(usize),
    Period(&'static str),
}

/// The kind of a data column, decided by its cells. It picks the text, number or date group of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Date,
}

/// Excel's date periods with their labels: months and quarters of any year, then the relative periods.
const PERIODS: [(&str, &str); 32] = [
    ("1월", "M1"), ("2월", "M2"), ("3월", "M3"), ("4월", "M4"), ("5월", "M5"), ("6월", "M6"),
    ("7월", "M7"), ("8월", "M8"), ("9월", "M9"), ("10월", "M10"), ("11월", "M11"), ("12월", "M12"),
    ("1분기", "Q1"), ("2분기", "Q2"), ("3분기", "Q3"), ("4분기", "Q4"),
    ("오늘", "today"), ("어제", "yesterday"), ("내일", "tomorrow"),
    ("이번 주", "thisWeek"), ("지난 주", "lastWeek"), ("다음 주", "nextWeek"),
    ("이번 달", "thisMonth"), ("지난 달", "lastMonth"), ("다음 달", "nextMonth"),
    ("이번 분기", "thisQuarter"), ("지난 분기", "lastQuarter"), ("다음 분기", "nextQuarter"),
    ("올해", "thisYear"), ("작년", "lastYear"), ("내년", "nextYear"), ("연초 이후 경과", "yearToDate"),
];

/// The sort labels of a kind of column: Excel names the type in front of the order.
fn sort_labels(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Text => ("텍스트 오름차순 정렬", "텍스트 내림차순 정렬"),
        Kind::Number => ("숫자 오름차순 정렬", "숫자 내림차순 정렬"),
        Kind::Date => ("날짜/시간 오름차순 정렬", "날짜/시간 내림차순 정렬"),
    }
}

fn filter_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "텍스트 필터",
        Kind::Number => "숫자 필터",
        Kind::Date => "날짜 필터",
    }
}

/// The rows of the text, number or date filter submenu, in Excel's order.
fn filter_rows(kind: Kind) -> Vec<Row> {
    let dialog = |label: &'static str, op: usize| -> Row { Some((label, Pick::Dialog(op))) };
    let apply = |label: &'static str, period: &'static str| -> Row { Some((label, Pick::Apply(Choice::Period(period)))) };
    let custom: Row = Some(("사용자 지정 필터", Pick::Custom));
    let sep: Row = None;
    match kind {
        Kind::Text => vec![
            dialog("같음", 0),
            dialog("같지 않음", 1),
            sep,
            dialog("시작 문자", 6),
            dialog("끝 문자", 7),
            sep,
            dialog("포함", 8),
            dialog("포함하지 않음", 9),
            sep,
            custom,
        ],
        Kind::Number => vec![
            dialog("같음", 0),
            dialog("같지 않음", 1),
            sep,
            dialog("보다 큼", 2),
            dialog("크거나 같음", 3),
            dialog("보다 작음", 4),
            dialog("작거나 같음", 5),
            dialog("해당 범위", 10),
            sep,
            Some(("상위 10", Pick::Top10)),
            Some(("평균 초과", Pick::Apply(Choice::Op(12)))),
            Some(("평균 미만", Pick::Apply(Choice::Op(13)))),
            sep,
            custom,
        ],
        Kind::Date => vec![
            dialog("같음", 0),
            dialog("이전", 4),
            dialog("이후", 2),
            dialog("해당 범위", 10),
            sep,
            apply("내일", "tomorrow"),
            apply("오늘", "today"),
            apply("어제", "yesterday"),
            sep,
            apply("다음 주", "nextWeek"),
            apply("이번 주", "thisWeek"),
            apply("지난 주", "lastWeek"),
            sep,
            apply("다음 달", "nextMonth"),
            apply("이번 달", "thisMonth"),
            apply("지난 달", "lastMonth"),
            sep,
            apply("다음 분기", "nextQuarter"),
            apply("이번 분기", "thisQuarter"),
            apply("지난 분기", "lastQuarter"),
            sep,
            apply("내년", "nextYear"),
            apply("올해", "thisYear"),
            apply("작년", "lastYear"),
            sep,
            apply("연간 누계", "yearToDate"),
            sep,
            Some(("해당 기간의 모든 날짜", Pick::Periods)),
            sep,
            custom,
        ],
    }
}

/// The rows of 해당 기간의 모든 날짜: the quarters, a separator, then the months.
fn period_rows() -> Vec<Row> {
    let quarters = PERIODS[12..16].iter().map(|&(label, period)| Some((label, Pick::Apply(Choice::Period(period)))));
    let months = PERIODS[..12].iter().map(|&(label, period)| Some((label, Pick::Apply(Choice::Period(period)))));
    quarters.chain(std::iter::once(None)).chain(months).collect()
}

/// The kind of a data column: date when most of its typed cells are dates, number when some are numbers, else text.
fn column_kind(ws: &Worksheet, rows: (u32, u32), column: u32) -> Kind {
    let (mut dates, mut numbers) = (0u32, 0u32);
    for row in rows.0..=rows.1 {
        match ws.cells.get(&format!("{}{row}", column_name(column + 1))).and_then(|cell| cell.value_kind.as_deref()) {
            Some("date") => dates += 1,
            Some("number") => numbers += 1,
            _ => {}
        }
    }
    if dates > 0 && dates >= numbers {
        Kind::Date
    } else if numbers > 0 {
        Kind::Number
    } else {
        Kind::Text
    }
}

/// Excel serial of a date typed as `YYYY-MM-DD`, `YYYY.MM.DD` or `YYYY/MM/DD`.
fn date_serial(text: &str) -> Option<f64> {
    let parts: Vec<i64> = text.trim().split(['-', '.', '/']).map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
    let &[year, month, day] = parts.as_slice() else { return None };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) { return None; }
    // Days since 1970-01-01 (the civil-calendar algorithm), then the Excel serial of that day.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some((days + 25_569) as f64)
}

/// The civil date (year, month, day) of an Excel serial in the 1900 system (the serial of 1970-01-01 is 25569).
fn civil_from_serial(serial: f64) -> (i64, u32, u32) {
    // Howard Hinnant's civil_from_days, with the epoch moved to 0000-03-01.
    let z = serial.floor() as i64 - 25_569 + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = (if month_index < 10 { month_index + 3 } else { month_index - 9 }) as u32;
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// The ISO date (`YYYY-MM-DD`) of each date cell of a column, keyed by the text the cell displays. The date tree groups by
/// these dates, because the displayed text can hide the year (`01-01-26` is 2026-01-01).
fn date_isos(ws: &Worksheet, rows: (u32, u32), column: u32) -> BTreeMap<String, String> {
    let mut isos = BTreeMap::new();
    for row in rows.0..=rows.1 {
        let Some(cell) = ws.cells.get(&format!("{}{row}", column_name(column + 1))) else { continue };
        if cell.value_kind.as_deref() != Some("date") {
            continue;
        }
        let Some(serial) = cell.numeric_value else { continue };
        let (year, month, day) = civil_from_serial(serial);
        isos.entry(cell.display.clone()).or_insert_with(|| format!("{year:04}-{month:02}-{day:02}"));
    }
    isos
}

/// A value of a condition as the engine reads it: a date as its serial number, anything else as typed.
fn typed_value(kind: Kind, value: &str) -> Option<String> {
    if kind == Kind::Date { date_serial(value).map(|serial| serial.to_string()) } else { Some(value.trim().to_owned()) }
}

/// The criterion a popup row applies at once (a date period, or the average), or `None` while incomplete.
fn criteria_for(choice: Choice, kind: Kind, value: &str, second: &str) -> Option<FilterCriteria> {
    let text = |operator: FilterOperator, value: &str| FilterCondition { operator, value: value.to_owned() };
    Some(match choice {
        Choice::Period(filter_type) => FilterCriteria::Dynamic { filter_type: filter_type.to_owned() },
        Choice::Op(12) => FilterCriteria::Average { above: true },
        Choice::Op(13) => FilterCriteria::Average { above: false },
        Choice::Op(11) => FilterCriteria::Top10 { top: true, percent: false, value: value.trim().parse().ok()? },
        Choice::Op(10) => FilterCriteria::Custom {
            first: text(FilterOperator::GreaterThanOrEqual, &typed_value(kind, value)?),
            second: Some(text(FilterOperator::LessThanOrEqual, &typed_value(kind, second)?)),
            and: true,
        },
        Choice::Op(index) => FilterCriteria::Custom { first: text(simple_operator(index)?, &typed_value(kind, value)?), second: None, and: false },
    })
}

/// The criteria dialog for an operator. 해당 범위 opens the two bounds joined by 그리고, as Excel's dialog does.
fn new_dialog(kind: Kind, op: usize) -> Dialog {
    let mut dialog = Dialog {
        kind,
        top10: false,
        first: op,
        value: String::new(),
        second: None,
        second_value: String::new(),
        or: false,
        top: true,
        percent: false,
    };
    if op == 10 {
        dialog.first = if kind == Kind::Date { 2 } else { 3 };
        dialog.second = Some(if kind == Kind::Date { 4 } else { 5 });
    }
    dialog
}

/// The 상위 10 자동 필터 dialog, with Excel's default of 10 items.
fn top10_dialog(kind: Kind) -> Dialog {
    Dialog { top10: true, value: "10".to_owned(), ..new_dialog(kind, 0) }
}

/// The criterion a dialog describes, or `None` while a value is missing.
fn dialog_criteria(dialog: &Dialog) -> Option<FilterCriteria> {
    if dialog.top10 {
        return Some(FilterCriteria::Top10 { top: dialog.top, percent: dialog.percent, value: dialog.value.trim().parse().ok()? });
    }
    if dialog.value.trim().is_empty() {
        return None;
    }
    let first = FilterCondition { operator: simple_operator(dialog.first)?, value: typed_value(dialog.kind, &dialog.value)? };
    let second = match dialog.second {
        None => None,
        Some(index) => {
            if dialog.second_value.trim().is_empty() {
                return None;
            }
            Some(FilterCondition { operator: simple_operator(index)?, value: typed_value(dialog.kind, &dialog.second_value)? })
        }
    };
    let and = second.is_some() && !dialog.or;
    Some(FilterCriteria::Custom { first, second, and })
}

/// The year and the year-month (`YYYY` and `YYYY-MM`) of a date value typed as `YYYY-MM-DD`, or `None` for other values.
fn year_month(value: &str) -> Option<(String, String)> {
    let mut parts = value.trim().split(['-', '.', '/']);
    let (year, month) = (parts.next()?, parts.next()?);
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month: u32 = month.trim().parse().ok()?;
    Some((year.to_owned(), format!("{year}-{month:02}")))
}

/// Excel's date tree: the years in order, each with its months in order, each with its values. Values that are not dates
/// come after the tree.
type DateTree = Vec<(String, Vec<(String, Vec<String>)>)>;

fn date_tree(values: &[String], dates: &BTreeMap<String, String>) -> (DateTree, Vec<String>) {
    let mut years: DateTree = Vec::new();
    let mut others = Vec::new();
    for value in values {
        let key = dates.get(value).map_or(value.as_str(), String::as_str);
        let Some((year, year_month)) = year_month(key) else {
            others.push(value.clone());
            continue;
        };
        let index = match years.iter().position(|(y, _)| *y == year) {
            Some(index) => index,
            None => {
                years.push((year, Vec::new()));
                years.len() - 1
            }
        };
        let months = &mut years[index].1;
        match months.iter().position(|(m, _)| *m == year_month) {
            Some(position) => months[position].1.push(value.clone()),
            None => months.push((year_month, vec![value.clone()])),
        }
    }
    years.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, months) in &mut years {
        months.sort_by(|a, b| a.0.cmp(&b.0));
    }
    (years, others)
}

/// Distinct displayed values of a data column, numbers first in numeric order, then text. Blank cells are reported apart.
fn column_values(ws: &Worksheet, rows: (u32, u32), column: u32) -> (Vec<String>, bool) {
    let mut values = Vec::new();
    let mut blanks = false;
    for row in rows.0..=rows.1 {
        let text = ws.cells.get(&format!("{}{row}", column_name(column + 1))).map_or("", |cell| cell.display.as_str());
        if text.is_empty() { blanks = true; } else { values.push(text.to_owned()); }
    }
    values.sort_by(|a, b| match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => x.total_cmp(&y).then_with(|| a.cmp(b)),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    });
    values.dedup();
    (values, blanks)
}

fn sort_command(column: u32, descending: bool) -> (&'static str, Value) {
    ("workbook.filter_sort", json!({ "column": column, "descending": descending }))
}

/// The command for the value list: every value ticked clears the column's criterion (Excel does the same).
fn values_command(column: u32, checked: &BTreeSet<String>, all: &BTreeSet<String>) -> (&'static str, Value) {
    if checked == all { return ("workbook.filter_clear", json!({ "column": column })); }
    let blanks = checked.contains("");
    let values: Vec<String> = checked.iter().filter(|value| !value.is_empty()).cloned().collect();
    ("workbook.filter_apply", json!({ "column": column, "criteria": FilterCriteria::Values { values, blanks } }))
}

/// The status text of a filtered range: records shown out of all records. Excel shows it only while a criterion is applied,
/// so an AutoFilter without criteria shows nothing, and a criterion that keeps every row still shows the count.
pub(super) fn status_text(ws: &Worksheet) -> Option<String> {
    let filter = ws.auto_filter.as_ref()?;
    if filter.columns.iter().all(|f| f.criteria.is_none()) {
        return None;
    }
    let ((top, _), (bottom, _)) = bounds_of(&filter.range)?;
    let total = bottom.saturating_sub(top);
    let shown = (top + 1..=bottom).filter(|row| !ws.hidden_rows.contains(row)).count();
    Some(if language() == Language::Korean {
        format!("{total}개 중 {shown}개의 레코드가 있습니다.")
    } else {
        format!("{shown} of {total} records found")
    })
}

/// Draws the funnel on each visible header cell of the AutoFilter range, and the open column popup and dialog. Returns the
/// command the menu chose; the caller sends it after the grid is drawn, because sending needs the whole app.
pub(super) fn draw_funnels(ui: &mut Ui, p: &theme::Palette, ws: &Worksheet, grid: &mut GridState, id: &str, geometry: &Funnels<'_>) -> Option<(&'static str, Value)> {
    let Some(filter) = ws.auto_filter.as_ref() else {
        grid.filter_menu = None;
        return None;
    };
    let Some(((top, left), (bottom, right))) = bounds_of(&filter.range) else { return None };
    let mut command = None;
    if let Some(mut menu) = grid.filter_menu.take().filter(|menu| menu.sheet == grid.sheet) {
        let (items, blanks) = column_values(ws, (top + 1, bottom), menu.column);
        let kind = column_kind(ws, (top + 1, bottom), menu.column);
        let dates = date_isos(ws, (top + 1, bottom), menu.column);
        let header = header_name(ws, top, menu.column);
        let existing = filter.columns.iter().find(|f| f.column == menu.column).and_then(|f| f.criteria.clone());
        // Escape closes the popup first; with no popup open, it closes the dialog.
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let escape_dialog = escape && !menu.open;
        if escape {
            menu.open = false;
        }
        menu.rects.clear();
        if menu.open {
            let mut close = false;
            popup(ui, id, &mut menu, &items, blanks, kind, &header, existing.as_ref(), &mut command, &mut close, &dates);
            if close {
                menu.open = false;
            }
        }
        if menu.dialog.is_some() && command.is_none() {
            dialog(ui, id, &mut menu, &mut command, escape_dialog);
        }
        // A press outside the popup and its submenus closes the popup. A dialog stays until its own buttons close it.
        let pressed_outside = ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| !menu.rects.iter().any(|rect| rect.contains(pos)));
        if pressed_outside {
            menu.open = false;
        }
        if command.is_some() {
            menu.open = false;
            menu.dialog = None;
        }
        if menu.open || menu.dialog.is_some() {
            grid.filter_menu = Some(menu);
        }
    }
    let clip = ui.clip_rect();
    let size = (14.0 * geometry.zoom).max(10.0);
    for c in left..=right {
        let x = geometry.origin.x + geometry.gutter + geometry.band.x(geometry.x_axis, c) + if geometry.band.pins_col(c) { geometry.viewport.left() } else { 0.0 };
        let y = geometry.origin.y + geometry.row_header + geometry.band.y(geometry.y_axis, top) + if geometry.band.pins_row(top) { geometry.viewport.top() } else { 0.0 };
        let cell = Rect::from_min_size(Pos2::new(x, y), egui::vec2(geometry.x_axis.size(c), geometry.y_axis.size(top)));
        if !cell.intersects(clip) { continue; }
        let funnel = Rect::from_min_size(Pos2::new(cell.right() - size - 2.0, cell.bottom() - size - 2.0), egui::vec2(size, size));
        let active = filter.columns.iter().any(|f| f.column == c - 1);
        let painter = ui.painter().with_clip_rect(clip);
        painter.rect_filled(funnel, 1.0, p.surface);
        painter.rect_stroke(funnel, 1.0, Stroke::new(1.0, p.line), StrokeKind::Inside);
        let center = funnel.center();
        let (w, h) = (size * 0.28, size * 0.18);
        let color = if active { p.accent } else { p.ink_2 };
        painter.add(Shape::convex_polygon(
            vec![Pos2::new(center.x - w, center.y - h), Pos2::new(center.x + w, center.y - h), Pos2::new(center.x, center.y + h)],
            color,
            Stroke::NONE,
        ));
        let response = ui.interact(funnel.intersect(clip), ui.make_persistent_id((id, grid.sheet, "funnel", c)), Sense::click());
        if response.clicked() {
            grid.filter_menu = Some(FilterMenu { sheet: grid.sheet, column: c - 1, anchor: cell.left_bottom(), open: true, ..Default::default() });
        }
    }
    command
}

/// Freezes at (`row`, `column`), counted from the visible top-left cell (`view_row`, `view_column`). All zero-based.
fn freeze(row: u32, column: u32, view_row: u32, view_column: u32) -> OfficeEdit {
    OfficeEdit::FreezePanes { row, column, view_row: Some(view_row), view_column: Some(view_column), pane_row: None, pane_column: None }
}

/// Popup width, submenu width, popup row height, value row height and the height of the value list, in points.
const MENU_WIDTH: f32 = 262.0;
const SUBMENU_WIDTH: f32 = 176.0;
const ROW_HEIGHT: f32 = 24.0;
const VALUE_ROW: f32 = 19.0;
const LIST_HEIGHT: f32 = 248.0;

/// The header text of a filter column: the cell in the first row of the AutoFilter range.
fn header_name(ws: &Worksheet, top: u32, column: u32) -> String {
    ws.cells.get(&format!("{}{top}", column_name(column + 1))).map_or_else(String::new, |cell| cell.display.clone())
}

/// Excel's clear row names the column: `"제품"에서 필터 해제`.
fn clear_label(header: &str) -> String {
    if language() == Language::Korean { format!("\"{header}\"에서 필터 해제") } else { format!("Clear filter from \"{header}\"") }
}

/// The ticked values a popup starts with: those of the column's criterion, or every value.
fn initial_checked(existing: Option<&FilterCriteria>, all: &BTreeSet<String>) -> BTreeSet<String> {
    match existing {
        Some(FilterCriteria::Values { values, blanks }) => {
            let mut set: BTreeSet<String> = values.iter().cloned().collect();
            if *blanks {
                set.insert(String::new());
            }
            set
        }
        _ => all.clone(),
    }
}

/// The month label of a `YYYY-MM` key, as Excel's date tree shows it: 1월 in Korean, January in English.
fn month_label(year_month: &str) -> String {
    let month = year_month.rsplit('-').next().and_then(|month| month.parse::<usize>().ok()).unwrap_or(0);
    if language() == Language::Korean {
        return format!("{month}월");
    }
    const NAMES: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    NAMES.get(month.wrapping_sub(1)).map_or_else(|| month.to_string(), |name| name.to_string())
}

/// The year label of the date tree: 2024년 in Korean, 2024 in English.
fn year_label(year: &str) -> String {
    if language() == Language::Korean { format!("{year}년") } else { year.to_owned() }
}

fn set_checked(checked: &mut BTreeSet<String>, key: &str, on: bool) {
    if on {
        checked.insert(key.to_owned());
    } else {
        checked.remove(key);
    }
}

fn toggle_key(set: &mut BTreeSet<String>, key: &str) {
    if !set.remove(key) {
        set.insert(key.to_owned());
    }
}

/// The column popup: the sort, clear and filter rows, the search box, the value list and 확인/취소.
#[allow(clippy::too_many_arguments)]
fn popup(ui: &mut Ui, id: &str, menu: &mut FilterMenu, items: &[String], blanks: bool, kind: Kind, header: &str, existing: Option<&FilterCriteria>, command: &mut Option<(&'static str, Value)>, close: &mut bool, dates: &BTreeMap<String, String>) {
    let column = menu.column;
    let all: BTreeSet<String> = items.iter().cloned().chain(blanks.then(String::new)).collect();
    let first_draw = menu.checked.is_none();
    let mut checked = menu.checked.take().unwrap_or_else(|| initial_checked(existing, &all));
    let mut expanded = std::mem::take(&mut menu.expanded);
    if first_draw && kind == Kind::Date {
        // Excel opens with every year expanded and the months collapsed.
        for (year, _) in date_tree(items, dates).0 {
            expanded.insert(year);
        }
    }
    let blank_label = crate::i18n::tr("(필드 값 없음)").into_owned();
    let area = Area::new(ui.make_persistent_id(("filter-menu", id, menu.sheet, column)))
        .order(Order::Foreground)
        .fixed_pos(menu.anchor)
        .constrain(true)
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(MENU_WIDTH);
                let mut rows: Vec<(Submenu, Rect)> = Vec::new();
                let (ascending, descending) = sort_labels(kind);
                if popup_row(ui, menu, crate::i18n::tr(ascending).as_ref(), Icon::SortAsc, true, false, None).clicked() {
                    *command = Some(sort_command(column, false));
                }
                if popup_row(ui, menu, crate::i18n::tr(descending).as_ref(), Icon::SortDesc, true, false, None).clicked() {
                    *command = Some(sort_command(column, true));
                }
                // The engine keeps no cell colours, so the colour rows are shown disabled.
                popup_row(ui, menu, crate::i18n::tr("색 기준 정렬").as_ref(), Icon::Blank, false, true, None);
                ui.separator();
                let clear = clear_label(header);
                if popup_row(ui, menu, &clear, Icon::ClearFilter, existing.is_some(), false, None).clicked() {
                    *command = Some(("workbook.filter_clear", json!({ "column": column })));
                }
                popup_row(ui, menu, crate::i18n::tr("색 기준 필터").as_ref(), Icon::Blank, false, true, None);
                let sub = match kind {
                    Kind::Text => Submenu::Text,
                    Kind::Number => Submenu::Number,
                    Kind::Date => Submenu::Date,
                };
                let response = popup_row(ui, menu, crate::i18n::tr(filter_title(kind)).as_ref(), Icon::Blank, true, true, Some(sub));
                rows.push((sub, response.rect));
                ui.separator();
                let search_hint = if kind == Kind::Date { "(모두)에서 검색" } else { "검색" };
                let field = ui.add(egui::TextEdit::singleline(&mut menu.search).hint_text(crate::i18n::tr(search_hint).as_ref()).desired_width(f32::INFINITY));
                let glass = Rect::from_center_size(egui::pos2(field.rect.right() - 10.0, field.rect.center().y), egui::vec2(12.0, 12.0));
                magnifier(ui.painter(), glass, ui.visuals().widgets.inactive.fg_stroke.color);
                let needle = menu.search.to_lowercase();
                let shown: Vec<String> = items
                    .iter()
                    .cloned()
                    .chain(blanks.then(String::new))
                    .filter(|value| {
                        let label = if value.is_empty() { blank_label.as_str() } else { value.as_str() };
                        needle.is_empty() || label.to_lowercase().contains(&needle)
                    })
                    .collect();
                ui.scope(|ui| {
                    compact(ui);
                    let mut everything = !shown.is_empty() && shown.iter().all(|key| checked.contains(key));
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if ui.checkbox(&mut everything, crate::i18n::tr("(모두 선택)").as_ref()).changed() {
                            for key in &shown {
                                set_checked(&mut checked, key, everything);
                            }
                        }
                    });
                });
                value_list(ui, kind, &shown, &blank_label, needle.is_empty(), &mut checked, &mut expanded, dates);
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_sized([74.0, 26.0], egui::Button::new(crate::i18n::tr("취소").as_ref())).clicked() {
                        *close = true;
                    }
                    if ui.add_sized([74.0, 26.0], egui::Button::new(crate::i18n::tr("확인").as_ref())).clicked() {
                        *command = Some(values_command(column, &checked, &all));
                    }
                });
                rows
            }).inner
        });
    let popup_rect = area.response.rect;
    menu.rects.push(popup_rect);
    if let Some(sub) = menu.submenu {
        if let Some(&(_, row)) = area.inner.iter().find(|(shown, _)| *shown == sub) {
            submenu_area(ui, id, menu, kind, sub, Pos2::new(popup_rect.right() - 2.0, row.top() - 4.0), command, close);
        }
    }
    menu.checked = Some(checked);
    menu.expanded = expanded;
}

/// One popup row. `arrow` draws the submenu arrow and `sub` is the submenu the row opens. Hovering a row without a submenu
/// closes the open submenu, as Excel does.
fn popup_row(ui: &mut Ui, menu: &mut FilterMenu, label: &str, icon: Icon, enabled: bool, arrow: bool, sub: Option<Submenu>) -> egui::Response {
    let open = sub.is_some_and(|sub| menu.submenu == Some(sub));
    let response = menu_row(ui, label, icon, enabled, arrow, open);
    if response.hovered() {
        match sub {
            Some(sub) if menu.submenu != Some(sub) => {
                menu.submenu = Some(sub);
                menu.periods = false;
            }
            Some(_) => {}
            None => {
                menu.submenu = None;
                menu.periods = false;
            }
        }
    }
    response
}

/// A submenu beside its row. The periods panel of 해당 기간의 모든 날짜 opens beside the date submenu.
#[allow(clippy::too_many_arguments)]
fn submenu_area(ui: &mut Ui, id: &str, menu: &mut FilterMenu, kind: Kind, sub: Submenu, at: Pos2, command: &mut Option<(&'static str, Value)>, close: &mut bool) {
    let rows = if sub == Submenu::Periods { period_rows() } else { filter_rows(kind) };
    let area = Area::new(ui.make_persistent_id(("filter-submenu", id, menu.sheet, menu.column, sub as u8)))
        .order(Order::Foreground)
        .fixed_pos(at)
        .constrain(true)
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(SUBMENU_WIDTH);
                let mut picks: Vec<(Pick, Rect)> = Vec::new();
                for row in rows {
                    let Some((label, pick)) = row else {
                        ui.separator();
                        continue;
                    };
                    let periods = pick == Pick::Periods;
                    let dialog = matches!(pick, Pick::Dialog(_) | Pick::Top10 | Pick::Custom);
                    let text = if dialog { format!("{}…", crate::i18n::tr(label)) } else { crate::i18n::tr(label).into_owned() };
                    let response = menu_row(ui, &text, Icon::Blank, true, periods, periods && menu.periods);
                    if response.hovered() {
                        if periods {
                            menu.periods = true;
                        } else if sub == Submenu::Date {
                            menu.periods = false;
                        }
                    }
                    if response.clicked() {
                        handle_pick(menu, kind, pick, command, close);
                    }
                    picks.push((pick, response.rect));
                }
                picks
            }).inner
        });
    let panel = area.response.rect;
    menu.rects.push(panel);
    if sub == Submenu::Date && menu.periods {
        if let Some(&(_, row)) = area.inner.iter().find(|(pick, _)| *pick == Pick::Periods) {
            submenu_area(ui, id, menu, kind, Submenu::Periods, Pos2::new(panel.right() - 2.0, row.top() - 4.0), command, close);
        }
    }
}

/// Runs a submenu row. Dialog rows open the criteria dialog and close the popup; apply rows send their criterion; the
/// periods row opens its panel.
fn handle_pick(menu: &mut FilterMenu, kind: Kind, pick: Pick, command: &mut Option<(&'static str, Value)>, close: &mut bool) {
    let column = menu.column;
    match pick {
        Pick::Dialog(op) => {
            menu.dialog = Some(new_dialog(kind, op));
            *close = true;
        }
        Pick::Custom => {
            menu.dialog = Some(new_dialog(kind, 0));
            *close = true;
        }
        Pick::Top10 => {
            menu.dialog = Some(top10_dialog(kind));
            *close = true;
        }
        Pick::Apply(choice) => {
            if let Some(criteria) = criteria_for(choice, kind, "", "") {
                *command = Some(("workbook.filter_apply", json!({ "column": column, "criteria": criteria })));
            }
            *close = true;
        }
        Pick::Periods => menu.periods = true,
    }
}

/// The criteria dialog: 사용자 지정 자동 필터, or 상위 10 자동 필터. 확인 sends the criterion; 취소, the close button or Escape
/// closes it without a change.
fn dialog(ui: &mut Ui, id: &str, menu: &mut FilterMenu, command: &mut Option<(&'static str, Value)>, escape: bool) {
    let Some(mut dialog) = menu.dialog.take() else { return };
    let column = menu.column;
    let kind = dialog.kind;
    let mut keep = !escape;
    let mut open = true;
    let title = if dialog.top10 { "상위 10 자동 필터" } else { "사용자 지정 자동 필터" };
    let anchor = menu.anchor + egui::vec2(0.0, 24.0);
    egui::Window::new(crate::i18n::tr(title).as_ref())
        .id(ui.make_persistent_id(("filter-dialog", id, menu.sheet, column)))
        .order(Order::Foreground)
        .fixed_pos(anchor)
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            if dialog.top10 {
                top10_body(ui, id, column, &mut dialog);
            } else {
                custom_body(ui, id, column, kind, &mut dialog);
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_sized([74.0, 26.0], egui::Button::new(crate::i18n::tr("취소").as_ref())).clicked() {
                    keep = false;
                }
                if ui.add_sized([74.0, 26.0], egui::Button::new(crate::i18n::tr("확인").as_ref())).clicked() {
                    if let Some(criteria) = dialog_criteria(&dialog) {
                        *command = Some(("workbook.filter_apply", json!({ "column": column, "criteria": criteria })));
                        keep = false;
                    }
                }
            });
        });
    if !open {
        keep = false;
    }
    if keep {
        menu.dialog = Some(dialog);
    }
}

/// The body of 사용자 지정 자동 필터: a condition, 그리고 or 또는, and an optional second condition.
fn custom_body(ui: &mut Ui, id: &str, column: u32, kind: Kind, dialog: &mut Dialog) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(("dialog-first", id, column))
            .selected_text(crate::i18n::tr(operator_label(kind, dialog.first)).into_owned())
            .width(150.0)
            .show_ui(ui, |ui| {
                for &op in dialog_operators(kind) {
                    ui.selectable_value(&mut dialog.first, op, crate::i18n::tr(operator_label(kind, op)).as_ref());
                }
            });
        ui.add(egui::TextEdit::singleline(&mut dialog.value).desired_width(f32::INFINITY));
    });
    ui.horizontal(|ui| {
        ui.radio_value(&mut dialog.or, false, crate::i18n::tr("그리고").as_ref());
        ui.radio_value(&mut dialog.or, true, crate::i18n::tr("또는").as_ref());
    });
    ui.horizontal(|ui| {
        let selected = dialog.second.map_or(String::new(), |op| crate::i18n::tr(operator_label(kind, op)).into_owned());
        egui::ComboBox::from_id_salt(("dialog-second", id, column)).selected_text(selected).width(150.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut dialog.second, None, "");
            for &op in dialog_operators(kind) {
                ui.selectable_value(&mut dialog.second, Some(op), crate::i18n::tr(operator_label(kind, op)).as_ref());
            }
        });
        ui.add_enabled(dialog.second.is_some(), egui::TextEdit::singleline(&mut dialog.second_value).desired_width(f32::INFINITY));
    });
}

/// The body of 상위 10 자동 필터: 상위 or 하위, the count, and 항목 or 백분율.
fn top10_body(ui: &mut Ui, id: &str, column: u32, dialog: &mut Dialog) {
    ui.horizontal(|ui| {
        let side = if dialog.top { "상위" } else { "하위" };
        egui::ComboBox::from_id_salt(("dialog-side", id, column)).selected_text(crate::i18n::tr(side).into_owned()).width(70.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut dialog.top, true, crate::i18n::tr("상위").as_ref());
            ui.selectable_value(&mut dialog.top, false, crate::i18n::tr("하위").as_ref());
        });
        ui.add(egui::TextEdit::singleline(&mut dialog.value).desired_width(60.0));
        let unit = if dialog.percent { "백분율" } else { "항목" };
        egui::ComboBox::from_id_salt(("dialog-unit", id, column)).selected_text(crate::i18n::tr(unit).into_owned()).width(90.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut dialog.percent, false, crate::i18n::tr("항목").as_ref());
            ui.selectable_value(&mut dialog.percent, true, crate::i18n::tr("백분율").as_ref());
        });
    });
}

/// The checklist under the search box: the date tree for dates while nothing is searched, else a flat list. Blank cells
/// come last, labelled (필드 값 없음).
fn value_list(ui: &mut Ui, kind: Kind, shown: &[String], blank_label: &str, tree: bool, checked: &mut BTreeSet<String>, expanded: &mut BTreeSet<String>, dates: &BTreeMap<String, String>) {
    let has_blank = shown.iter().any(|value| value.is_empty());
    egui::ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([false, false]).show(ui, |ui| {
        compact(ui);
        if tree && kind == Kind::Date {
            let values: Vec<String> = shown.iter().filter(|value| !value.is_empty()).cloned().collect();
            let (years, others) = date_tree(&values, dates);
            for (year, months) in &years {
                let days: Vec<String> = months.iter().flat_map(|(_, day_values)| day_values.iter().cloned()).collect();
                let open = expanded.contains(year);
                if tree_row(ui, 0.0, open, &year_label(year), &days, checked) {
                    toggle_key(expanded, year);
                }
                if open {
                    for (year_month, day_values) in months {
                        let open_month = expanded.contains(year_month);
                        if tree_row(ui, 16.0, open_month, &month_label(year_month), day_values, checked) {
                            toggle_key(expanded, year_month);
                        }
                        if open_month {
                            for day in day_values {
                                leaf(ui, 40.0, day, day, checked);
                            }
                        }
                    }
                }
            }
            for value in &others {
                leaf(ui, 14.0, value, value, checked);
            }
        } else {
            for key in shown.iter().filter(|key| !key.is_empty()) {
                leaf(ui, 14.0, key, key, checked);
            }
        }
        if has_blank {
            leaf(ui, 14.0, "", blank_label, checked);
        }
    });
}

/// Compact checklist rows: Excel's value pitch, without the gaps egui puts between widgets.
fn compact(ui: &mut Ui) {
    ui.spacing_mut().interact_size.y = VALUE_ROW;
    ui.spacing_mut().item_spacing.y = 0.0;
}

/// A group row of the date tree: an expander, then a checkbox that ticks every value under the group. Returns whether the
/// expander was clicked.
fn tree_row(ui: &mut Ui, indent: f32, open: bool, label: &str, keys: &[String], checked: &mut BTreeSet<String>) -> bool {
    let mut toggled = false;
    ui.horizontal(|ui| {
        ui.add_space(indent);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(11.0, 11.0), Sense::click());
        let ink = ui.visuals().text_color();
        draw_expander(ui.painter(), rect, open, ink);
        ui.add_space(3.0);
        toggled = response.clicked();
        let mut on = keys.iter().all(|key| checked.contains(key));
        if ui.checkbox(&mut on, label).changed() {
            for key in keys {
                set_checked(checked, key, on);
            }
        }
    });
    toggled
}

/// One value row of the checklist, indented under its groups.
fn leaf(ui: &mut Ui, indent: f32, key: &str, label: &str, checked: &mut BTreeSet<String>) {
    ui.horizontal(|ui| {
        ui.add_space(indent);
        let mut on = checked.contains(key);
        if ui.checkbox(&mut on, label).changed() {
            set_checked(checked, key, on);
        }
    });
}

/// One row of a popup or submenu: the icon, the label, and the submenu arrow. A disabled row is grey and takes no click.
fn menu_row(ui: &mut Ui, label: &str, icon: Icon, enabled: bool, arrow: bool, open: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), sense);
    let ink = if enabled { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    let lit = enabled && (response.hovered() || open);
    let painter = ui.painter();
    if lit {
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(214));
    }
    draw_icon(painter, Rect::from_center_size(Pos2::new(rect.left() + 12.0, rect.center().y), egui::vec2(14.0, 14.0)), icon, ink);
    painter.text(Pos2::new(rect.left() + 29.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.0), ink);
    if arrow {
        let tip = Pos2::new(rect.right() - 10.0, rect.center().y);
        painter.add(Shape::convex_polygon(
            vec![tip + egui::vec2(-2.5, -4.0), tip + egui::vec2(-2.5, 4.0), tip + egui::vec2(2.5, 0.0)],
            ink,
            Stroke::NONE,
        ));
    }
    response
}

/// The popup icons: sort bars that grow (ascending) or shrink (descending) beside an arrow, and a funnel with a cross for
/// clear filter.
/// The search glass at the right end of the search box (Excel draws one there too).
fn magnifier(painter: &egui::Painter, rect: Rect, ink: egui::Color32) {
    let stroke = Stroke::new(1.2, ink);
    let lens = egui::pos2(rect.left() + rect.width() * 0.42, rect.top() + rect.height() * 0.42);
    let radius = rect.width() * 0.32;
    let dir = egui::vec2(0.707, 0.707);
    painter.circle_stroke(lens, radius, stroke);
    painter.line_segment([lens + dir * radius, lens + dir * (rect.width() * 0.5)], stroke);
}

fn draw_icon(painter: &egui::Painter, rect: Rect, icon: Icon, ink: egui::Color32) {
    let stroke = Stroke::new(1.2, ink);
    match icon {
        Icon::SortAsc | Icon::SortDesc => {
            let ascending = icon == Icon::SortAsc;
            let widths = if ascending { [4.0_f32, 7.0, 10.0] } else { [10.0_f32, 7.0, 4.0] };
            for (i, width) in widths.iter().enumerate() {
                let y = rect.top() + 2.0 + i as f32 * 4.0;
                painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.left() + width * 0.5, y)], stroke);
            }
            let x = rect.right() - 3.0;
            let (from, to) = if ascending { (rect.top(), rect.bottom()) } else { (rect.bottom(), rect.top()) };
            let head = if ascending { -3.0 } else { 3.0 };
            painter.line_segment([Pos2::new(x, from), Pos2::new(x, to)], stroke);
            painter.line_segment([Pos2::new(x, to), Pos2::new(x - 2.5, to + head)], stroke);
            painter.line_segment([Pos2::new(x, to), Pos2::new(x + 2.5, to + head)], stroke);
        }
        Icon::ClearFilter => {
            let soft = ink.gamma_multiply(0.5);
            let top = rect.top() + 1.0;
            let mid = rect.center().x - 0.5;
            painter.add(Shape::convex_polygon(
                vec![Pos2::new(rect.left(), top), Pos2::new(rect.left() + 9.0, top), Pos2::new(mid, rect.center().y)],
                soft,
                Stroke::NONE,
            ));
            painter.line_segment([Pos2::new(mid, rect.center().y), Pos2::new(mid, rect.bottom() - 1.0)], Stroke::new(1.0, soft));
            let c = Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0);
            painter.line_segment([c + egui::vec2(-3.0, -3.0), c + egui::vec2(3.0, 3.0)], stroke);
            painter.line_segment([c + egui::vec2(3.0, -3.0), c + egui::vec2(-3.0, 3.0)], stroke);
        }
        Icon::Blank => {}
    }
}

/// The expander of a tree group: a box with a minus while open and a plus while closed.
fn draw_expander(painter: &egui::Painter, rect: Rect, open: bool, ink: egui::Color32) {
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, ink), StrokeKind::Inside);
    let c = rect.center();
    painter.line_segment([c - egui::vec2(3.0, 0.0), c + egui::vec2(3.0, 0.0)], Stroke::new(1.0, ink));
    if !open {
        painter.line_segment([c - egui::vec2(0.0, 3.0), c + egui::vec2(0.0, 3.0)], Stroke::new(1.0, ink));
    }
}

impl DesktopApp {
    /// Whether the active sheet has an AutoFilter. The ribbon's filter button shows it pressed.
    pub(in crate::app) fn workbook_filter_on(&self) -> bool {
        let Some(active) = self.active.as_ref() else { return false };
        let Some(grid) = self.workbook_grids.get(&active.id) else { return false };
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == active.id) else { return false };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return false };
        sheets.get(grid.sheet).is_some_and(|ws| ws.auto_filter.is_some())
    }

    /// The freeze and AutoFilter commands. Each sends its `OfficeEdit` on the active sheet; a filter sort also re-applies
    /// the filter, so the rows that remain hidden follow the new order.
    pub(in crate::app) fn workbook_filter_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else { return Err("통합 문서가 아닙니다".into()) };
        let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        let sheet = (grid.sheet + 1).to_string();
        let (row, col) = (grid.row, grid.col);
        let (view_row, view_col) = (grid.view_origin.0.max(1) - 1, grid.view_origin.1.max(1) - 1);
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        let filter_range = || ws.auto_filter.as_ref().map(|f| f.range.clone()).ok_or_else(|| "필터가 켜져 있지 않습니다".to_owned());
        let column_arg = || args.get("column").and_then(Value::as_u64).map(|c| c as u32).ok_or_else(|| "column이 필요합니다".to_owned());
        let edits = match id {
            "workbook.freeze_panes" => {
                let (split_row, split_col) = (row.saturating_sub(1), col.saturating_sub(1));
                vec![freeze(split_row, split_col, view_row.min(split_row), view_col.min(split_col))]
            }
            "workbook.freeze_top_row" => vec![freeze(view_row + 1, view_col, view_row, view_col)],
            "workbook.freeze_first_column" => vec![freeze(view_row, view_col + 1, view_row, view_col)],
            "workbook.unfreeze" => vec![OfficeEdit::FreezePanes { row: 0, column: 0, view_row: None, view_column: None, pane_row: None, pane_column: None }],
            "workbook.filter_toggle" => match ws.auto_filter.as_ref().filter(|f| bounds_of(&f.range).is_some_and(|b| inside(b, (row, col)))) {
                Some(filter) => vec![OfficeEdit::SetAutoFilter { range: filter.range.clone(), enabled: false }],
                None => {
                    let ((top, left), (bottom, right)) = if r1 == r2 && c1 == c2 { current_region(ws, row, col) } else { ((r1, c1), (r2, c2)) };
                    if bottom <= top { return Err("필터할 데이터가 없습니다".into()); }
                    vec![OfficeEdit::SetAutoFilter { range: area_text(top, left, bottom, right), enabled: true }]
                }
            },
            "workbook.filter_apply" => {
                let range = filter_range()?;
                let criteria: FilterCriteria = serde_json::from_value(args.get("criteria").cloned().unwrap_or(Value::Null)).map_err(|e| format!("criteria: {e}"))?;
                vec![OfficeEdit::ApplyFilter { range, column: column_arg()?, criteria }]
            }
            "workbook.filter_clear" => {
                let range = filter_range()?;
                let column = args.get("column").and_then(Value::as_u64).map(|c| c as u32);
                vec![OfficeEdit::ClearFilter { range, column }]
            }
            "workbook.filter_reapply" => vec![OfficeEdit::ReapplyFilter { range: filter_range()? }],
            "workbook.filter_sort" => {
                let range = filter_range()?;
                let column = column_arg()?;
                let descending = args.get("descending").and_then(Value::as_bool).unwrap_or(false);
                vec![
                    OfficeEdit::SortRange { range: range.clone(), key_column: column + 1, descending, header: true },
                    OfficeEdit::ReapplyFilter { range },
                ]
            }
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        let ops = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: sheet.clone(), edit }).collect();
        self.change_needed(ops)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(list: &[&str]) -> Vec<String> {
        list.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn date_tree_groups_years_and_months_in_order() {
        let (years, others) = date_tree(&strs(&["2024-03-05", "2023-12-31", "2024-01-02", "2024-03-01", "n/a", ""]), &BTreeMap::new());
        let names: Vec<&str> = years.iter().map(|(year, _)| year.as_str()).collect();
        assert_eq!(names, ["2023", "2024"]);
        let months: Vec<&str> = years[1].1.iter().map(|(ym, _)| ym.as_str()).collect();
        assert_eq!(months, ["2024-01", "2024-03"]);
        assert_eq!(years[1].1[1].1, strs(&["2024-03-05", "2024-03-01"]));
        assert_eq!(others, strs(&["n/a", ""]));
    }

    #[test]
    fn serials_convert_to_civil_dates() {
        assert_eq!(civil_from_serial(25_569.0), (1970, 1, 1));
        assert_eq!(civil_from_serial(46_023.0), (2026, 1, 1));
        assert_eq!(civil_from_serial(46_022.0), (2025, 12, 31));
        assert_eq!(civil_from_serial(45_322.0), (2024, 1, 31));
        assert_eq!(civil_from_serial(45_351.0), (2024, 2, 29));
    }

    #[test]
    fn date_tree_groups_displayed_dates_by_their_real_year() {
        let dates = BTreeMap::from([("01-01-26".to_owned(), "2026-01-01".to_owned())]);
        let (years, _) = date_tree(&strs(&["01-01-26"]), &dates);
        assert_eq!(years[0].0, "2026");
        assert_eq!(years[0].1[0].0, "2026-01");
    }

    #[test]
    fn year_month_reads_dates_and_rejects_text() {
        assert_eq!(year_month("2024-3-5"), Some(("2024".to_owned(), "2024-03".to_owned())));
        assert_eq!(year_month("2024/12/01"), Some(("2024".to_owned(), "2024-12".to_owned())));
        assert_eq!(year_month("hello"), None);
        assert_eq!(year_month("24-03-05"), None);
    }

    #[test]
    fn range_dialog_joins_two_conditions_with_and_or_or() {
        let mut dialog = new_dialog(Kind::Number, 10);
        dialog.value = "5".into();
        dialog.second_value = "9".into();
        assert_eq!(
            dialog_criteria(&dialog),
            Some(FilterCriteria::Custom {
                first: FilterCondition { operator: FilterOperator::GreaterThanOrEqual, value: "5".into() },
                second: Some(FilterCondition { operator: FilterOperator::LessThanOrEqual, value: "9".into() }),
                and: true,
            })
        );
        dialog.or = true;
        assert!(matches!(dialog_criteria(&dialog), Some(FilterCriteria::Custom { and: false, .. })));
    }

    #[test]
    fn dialogs_need_their_values() {
        let mut dialog = new_dialog(Kind::Number, 10);
        dialog.value = "5".into();
        assert_eq!(dialog_criteria(&dialog), None);
        let top = top10_dialog(Kind::Number);
        assert_eq!(dialog_criteria(&top), Some(FilterCriteria::Top10 { top: true, percent: false, value: 10.0 }));
    }

    #[test]
    fn initial_checklist_ticks_existing_values_and_blanks() {
        let all: BTreeSet<String> = strs(&["a", "b", ""]).into_iter().collect();
        assert_eq!(initial_checked(None, &all), all);
        let criteria = FilterCriteria::Values { values: strs(&["a"]), blanks: true };
        assert_eq!(initial_checked(Some(&criteria), &all), BTreeSet::from(["a".to_owned(), String::new()]));
    }

    #[test]
    fn a_freeze_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.freeze_panes", json!({})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
