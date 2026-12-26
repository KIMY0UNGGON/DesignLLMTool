//! AutoFilter: the worksheet's `autoFilter` element, its `filterColumn` criteria, the `_xlnm._FilterDatabase` name, the
//! `filterMode` flag of `sheetPr`, and the rows the criteria hide. Criteria are read from the XML and written back to it,
//! so a filter this module cannot express (a colour filter, a date group) stays in the file unchanged.

use super::*;
use designllm_contracts::{FilterCondition, FilterCriteria, FilterOperator, WorkbookAutoFilter, WorkbookFilterColumn};
use designllm_package::xml::{self, Splice};
use ironcalc::base::{cell::CellValue, types::{Table, TableStyleInfo, Workbook}, Model};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const BOOK: &str = "xl/workbook.xml";
const DATABASE: &str = "_xlnm._FilterDatabase";
/// Worksheet children that follow `autoFilter` in CT_Worksheet order.
const AFTER: &[&str] = &[
    "sortState", "dataConsolidate", "customSheetViews", "mergeCells", "phoneticPr", "conditionalFormatting",
    "dataValidations", "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks",
    "colBreaks", "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing",
    "legacyDrawingHF", "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];

/// (row, column) of the top-left and bottom-right cell, both one-based.
type Bounds = ((i32, i32), (i32, i32));

/// One criterion of the AutoFilter. `Raw` keeps a `filterColumn` this module cannot express, byte for byte.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Criterion {
    Known(FilterCriteria),
    Raw(String),
}

/// The AutoFilter of one worksheet as stored in its XML.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Filter {
    /// A1 reference of the range, header row included.
    range: String,
    /// (colId, criterion) pairs. colId counts columns from the first column of `range`.
    columns: Vec<(u32, Criterion)>,
    /// Child elements other than `filterColumn` (for example `sortState`), kept as raw XML.
    extra: Vec<String>,
}

impl Filter {
    fn set(&mut self, offset: u32, criterion: Option<Criterion>) {
        self.columns.retain(|(column, _)| *column != offset);
        if let Some(criterion) = criterion {
            self.columns.push((offset, criterion));
            self.columns.sort_by_key(|(column, _)| *column);
        }
    }
}

fn source_text(source: &[u8], node: Node<'_, '_>) -> String {
    String::from_utf8_lossy(&source[node.range()]).into_owned()
}

fn flag(node: Node<'_, '_>, name: &str) -> bool {
    matches!(node.attribute(name), Some("1" | "true"))
}

/// Excel stores a text condition as `equal` or `notEqual` with `*` wildcards around the text. Anything else with a
/// wildcard cannot be expressed and is kept raw.
fn decode(operator: &str, value: &str) -> Option<FilterCondition> {
    let condition = |operator: FilterOperator, text: &str| Some(FilterCondition { operator, value: text.to_owned() });
    match operator {
        "greaterThan" => condition(FilterOperator::GreaterThan, value),
        "greaterThanOrEqual" => condition(FilterOperator::GreaterThanOrEqual, value),
        "lessThan" => condition(FilterOperator::LessThan, value),
        "lessThanOrEqual" => condition(FilterOperator::LessThanOrEqual, value),
        "equal" | "notEqual" => {
            let negated = operator == "notEqual";
            let pick = |positive: FilterOperator, negative: FilterOperator| if negated { negative } else { positive };
            if value.contains('?') { return None; }
            let (starts, ends) = (value.starts_with('*'), value.ends_with('*') && value.len() > 1);
            match (starts, ends) {
                (true, true) => {
                    let inner = &value[1..value.len() - 1];
                    if inner.contains('*') { return None; }
                    condition(pick(FilterOperator::Contains, FilterOperator::NotContains), inner)
                }
                (false, true) => {
                    let inner = &value[..value.len() - 1];
                    if inner.contains('*') { return None; }
                    condition(pick(FilterOperator::BeginsWith, FilterOperator::NotBeginsWith), inner)
                }
                (true, false) => {
                    let inner = &value[1..];
                    if inner.contains('*') { return None; }
                    condition(pick(FilterOperator::EndsWith, FilterOperator::NotEndsWith), inner)
                }
                (false, false) if !value.contains('*') => condition(pick(FilterOperator::Equal, FilterOperator::NotEqual), value),
                _ => None,
            }
        }
        _ => None,
    }
}

fn read_criterion(node: Node<'_, '_>, source: &[u8]) -> Criterion {
    let raw = || Criterion::Raw(source_text(source, node));
    let children: Vec<Node<'_, '_>> = node.children().filter(Node::is_element).collect();
    let [child] = children.as_slice() else { return raw() };
    let known = if child.has_tag_name((NS, "filters")) {
        let mut values = Vec::new();
        for item in child.children().filter(Node::is_element) {
            if !item.has_tag_name((NS, "filter")) { return raw(); }
            values.push(item.attribute("val").unwrap_or("").to_owned());
        }
        Some(FilterCriteria::Values { values, blanks: flag(*child, "blank") })
    } else if child.has_tag_name((NS, "customFilters")) {
        let mut conditions = Vec::new();
        for item in child.children().filter(Node::is_element) {
            if !item.has_tag_name((NS, "customFilter")) { return raw(); }
            // A customFilter without operator is an equal test (Excel writes `val="사과*"` alone for begins-with).
            let (operator, Some(value)) = (item.attribute("operator").unwrap_or("equal"), item.attribute("val")) else { return raw() };
            let Some(condition) = decode(operator, value) else { return raw() };
            conditions.push(condition);
        }
        match conditions.as_slice() {
            [first] => Some(FilterCriteria::Custom { first: first.clone(), second: None, and: false }),
            [first, second] => Some(FilterCriteria::Custom { first: first.clone(), second: Some(second.clone()), and: flag(*child, "and") }),
            _ => None,
        }
    } else if child.has_tag_name((NS, "top10")) {
        child.attribute("val").and_then(|v| v.parse::<f64>().ok()).map(|value| FilterCriteria::Top10 {
            top: !matches!(child.attribute("top"), Some("0" | "false")),
            percent: flag(*child, "percent"),
            value,
        })
    } else if child.has_tag_name((NS, "dynamicFilter")) {
        match child.attribute("type") {
            Some("aboveAverage") => Some(FilterCriteria::Average { above: true }),
            Some("belowAverage") => Some(FilterCriteria::Average { above: false }),
            Some(kind) if is_dynamic(kind) => Some(FilterCriteria::Dynamic { filter_type: kind.to_owned() }),
            _ => None,
        }
    } else {
        None
    };
    known.map_or_else(raw, Criterion::Known)
}

/// Reads the AutoFilter of a worksheet, or `None` when the sheet has none.
pub(super) fn read(root: Node<'_, '_>, source: &[u8]) -> DltResult<Option<Filter>> {
    let Some(node) = root.children().find(|n| n.is_element() && n.has_tag_name((NS, "autoFilter"))) else { return Ok(None) };
    let range = node.attribute("ref").ok_or_else(|| invalid("autoFilter without ref"))?.to_owned();
    let mut columns = Vec::new();
    let mut extra = Vec::new();
    for child in node.children().filter(Node::is_element) {
        if child.has_tag_name((NS, "filterColumn")) {
            let column = child.attribute("colId").and_then(|v| v.parse::<u32>().ok()).ok_or_else(|| invalid("filterColumn without a valid colId"))?;
            columns.push((column, read_criterion(child, source)));
        } else {
            extra.push(source_text(source, child));
        }
    }
    columns.sort_by_key(|(column, _)| *column);
    Ok(Some(Filter { range, columns, extra }))
}

/// What the AutoFilter reports to the workbook view: zero-based absolute columns (A is 0), and no criterion for a raw one.
pub(super) fn view(root: Node<'_, '_>, source: &[u8]) -> DltResult<Option<WorkbookAutoFilter>> {
    let Some(filter) = read(root, source)? else { return Ok(None) };
    let bounds = sheet::bounds(&filter.range)?;
    let columns = filter.columns.iter().map(|(offset, criterion)| WorkbookFilterColumn {
        column: (bounds.0.1 - 1) as u32 + offset,
        criteria: match criterion {
            Criterion::Known(criteria) => Some(criteria.clone()),
            Criterion::Raw(_) => None,
        },
    }).collect();
    Ok(Some(WorkbookAutoFilter { range: filter.range, columns }))
}

/// Excel's operator and value for one condition (text operators use wildcards).
fn encode(condition: &FilterCondition) -> (&'static str, String) {
    let v = condition.value.as_str();
    match condition.operator {
        FilterOperator::Equal => ("equal", v.to_owned()),
        FilterOperator::NotEqual => ("notEqual", v.to_owned()),
        FilterOperator::GreaterThan => ("greaterThan", v.to_owned()),
        FilterOperator::GreaterThanOrEqual => ("greaterThanOrEqual", v.to_owned()),
        FilterOperator::LessThan => ("lessThan", v.to_owned()),
        FilterOperator::LessThanOrEqual => ("lessThanOrEqual", v.to_owned()),
        FilterOperator::BeginsWith => ("equal", format!("{v}*")),
        FilterOperator::NotBeginsWith => ("notEqual", format!("{v}*")),
        FilterOperator::EndsWith => ("equal", format!("*{v}")),
        FilterOperator::NotEndsWith => ("notEqual", format!("*{v}")),
        FilterOperator::Contains => ("equal", format!("*{v}*")),
        FilterOperator::NotContains => ("notEqual", format!("*{v}*")),
    }
}

fn number(value: f64) -> String {
    format!("{value}")
}

fn criterion_xml(offset: u32, criterion: &Criterion, computed: &BTreeMap<u32, f64>) -> DltResult<String> {
    let body = match criterion {
        Criterion::Raw(raw) => return Ok(raw.clone()),
        Criterion::Known(FilterCriteria::Values { values, blanks }) => {
            let mut items = String::new();
            for value in values {
                items.push_str(&format!(r#"<filter val="{}"/>"#, xml::escape_attr(value)?));
            }
            format!(r#"<filters{}>{items}</filters>"#, if *blanks { r#" blank="1""# } else { "" })
        }
        Criterion::Known(FilterCriteria::Custom { first, second, and }) => {
            let mut items = String::new();
            for condition in std::iter::once(first).chain(second.iter()) {
                let (operator, value) = encode(condition);
                let attr = if operator == "equal" { String::new() } else { format!(r#" operator="{operator}""#) };
                items.push_str(&format!(r#"<customFilter{attr} val="{}"/>"#, xml::escape_attr(&value)?));
            }
            let and_attr = if *and && second.is_some() { r#" and="1""# } else { "" };
            format!(r#"<customFilters{and_attr}>{items}</customFilters>"#)
        }
        Criterion::Known(FilterCriteria::Top10 { top, percent, value }) => format!(
            r#"<top10{}{} val="{v}"{}/>"#,
            if *top { "" } else { r#" top="0""# },
            if *percent { r#" percent="1""# } else { "" },
            computed.get(&offset).map_or(String::new(), |t| format!(r#" filterVal="{}""#, number(*t))),
            v = number(*value),
        ),
        Criterion::Known(FilterCriteria::Average { above }) => format!(
            r#"<dynamicFilter type="{}" val="{}"/>"#,
            if *above { "aboveAverage" } else { "belowAverage" },
            number(computed.get(&offset).copied().unwrap_or(0.0)),
        ),
        // Month and quarter types have no period values (Excel writes `type="M5"` alone). A relative period carries the
        // dates it covers today, as `val` (start) and `maxVal` (end, exclusive).
        Criterion::Known(FilterCriteria::Dynamic { filter_type }) => match period(filter_type, today_serial()) {
            Some((start, end)) => format!(r#"<dynamicFilter type="{}" val="{}" maxVal="{}"/>"#, xml::escape_attr(filter_type)?, number(start), number(end)),
            None => format!(r#"<dynamicFilter type="{}"/>"#, xml::escape_attr(filter_type)?),
        },
    };
    Ok(format!(r#"<filterColumn colId="{offset}">{body}</filterColumn>"#))
}

/// The whole `autoFilter` element for `filter`.
fn filter_xml(filter: &Filter, computed: &BTreeMap<u32, f64>) -> DltResult<String> {
    let mut xml = format!(r#"<autoFilter xmlns="{NS}" ref="{}">"#, filter.range);
    for (offset, criterion) in &filter.columns {
        xml.push_str(&criterion_xml(*offset, criterion, computed)?);
    }
    for extra in &filter.extra {
        xml.push_str(extra);
    }
    xml.push_str("</autoFilter>");
    Ok(xml)
}

/// The date types of a dynamic filter that Excel writes (`dynamicFilter/@type`), except the average types.
const DYNAMIC: &[&str] = &[
    "M1", "M2", "M3", "M4", "M5", "M6", "M7", "M8", "M9", "M10", "M11", "M12", "Q1", "Q2", "Q3", "Q4",
    "today", "yesterday", "tomorrow", "thisWeek", "lastWeek", "nextWeek", "thisMonth", "lastMonth", "nextMonth",
    "thisQuarter", "lastQuarter", "nextQuarter", "thisYear", "lastYear", "nextYear", "yearToDate",
];

pub(super) fn is_dynamic(kind: &str) -> bool {
    DYNAMIC.contains(&kind)
}

/// Excel serial of 1970-01-01.
const EPOCH_SERIAL: f64 = 25_569.0;

/// Excel serial of the current day in UTC (the time of day is kept as a fraction).
fn today_serial() -> f64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    secs / 86_400.0 + EPOCH_SERIAL
}

/// (year, month, day) of a day count from 1970-01-01 (proleptic Gregorian calendar).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Day count from 1970-01-01 of a date.
fn days_from(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Serial of the first day of the month `months` after (`year`, `month`); months may run past the year.
fn month_start(year: i64, month: i64, months: i64) -> f64 {
    let total = year * 12 + (month - 1) + months;
    (days_from(total.div_euclid(12), total.rem_euclid(12) + 1, 1) as f64) + EPOCH_SERIAL
}

/// The period [start, end) of a relative date type as of `today` (a serial). Weeks start on Sunday.
/// `None` for the month and quarter numbers, which match by calendar part instead.
fn period(kind: &str, today: f64) -> Option<(f64, f64)> {
    let day = today.floor();
    let (year, month, _) = civil(day as i64 - EPOCH_SERIAL as i64);
    let week_start = day - (day - 1.0).rem_euclid(7.0);
    let quarter_month = (month - 1) / 3 * 3 + 1;
    Some(match kind {
        "today" => (day, day + 1.0),
        "yesterday" => (day - 1.0, day),
        "tomorrow" => (day + 1.0, day + 2.0),
        "thisWeek" => (week_start, week_start + 7.0),
        "lastWeek" => (week_start - 7.0, week_start),
        "nextWeek" => (week_start + 7.0, week_start + 14.0),
        "thisMonth" => (month_start(year, month, 0), month_start(year, month, 1)),
        "lastMonth" => (month_start(year, month, -1), month_start(year, month, 0)),
        "nextMonth" => (month_start(year, month, 1), month_start(year, month, 2)),
        "thisQuarter" => (month_start(year, quarter_month, 0), month_start(year, quarter_month, 3)),
        "lastQuarter" => (month_start(year, quarter_month, -3), month_start(year, quarter_month, 0)),
        "nextQuarter" => (month_start(year, quarter_month, 3), month_start(year, quarter_month, 6)),
        "thisYear" => (month_start(year, 1, 0), month_start(year, 1, 12)),
        "lastYear" => (month_start(year - 1, 1, 0), month_start(year, 1, 0)),
        "nextYear" => (month_start(year + 1, 1, 0), month_start(year + 1, 1, 12)),
        "yearToDate" => (month_start(year, 1, 0), day + 1.0),
        _ => return None,
    })
}

/// Whether the date `value` (a serial) is in the dynamic filter type `kind` as of `today`.
fn dynamic_matches(kind: &str, value: f64, today: f64) -> bool {
    let day = value.floor() as i64 - EPOCH_SERIAL as i64;
    let (_, month, _) = civil(day);
    if let Some(number) = kind.strip_prefix('M').and_then(|v| v.parse::<i64>().ok()) { return number == month; }
    if let Some(number) = kind.strip_prefix('Q').and_then(|v| v.parse::<i64>().ok()) { return number == (month - 1) / 3 + 1; }
    period(kind, today).is_some_and(|(start, end)| value >= start && value < end)
}

/// Case-insensitive match of `*` (any run) and `?` (any character).
fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// One cell of a filtered column: its number when it holds one, and its displayed text.
struct Value {
    number: Option<f64>,
    text: String,
}

fn value_at(model: &Model, sheet: u32, row: u32, column: i32) -> DltResult<Value> {
    let row = row as i32;
    let number = match model.get_cell_value_by_index(sheet, row, column).map_err(invalid)? {
        CellValue::Number(n) => Some(n),
        _ => None,
    };
    let text = model.get_formatted_cell_value(sheet, row, column).map_err(invalid)?;
    Ok(Value { number, text })
}

fn condition_matches(condition: &FilterCondition, value: &Value) -> bool {
    let text = condition.value.as_str();
    let lowered = value.text.to_lowercase();
    let needle = text.to_lowercase();
    let parsed = text.trim().parse::<f64>();
    match condition.operator {
        FilterOperator::Equal | FilterOperator::NotEqual => {
            let hit = match (value.number, &parsed) {
                (Some(n), Ok(m)) if !text.contains(['*', '?']) => n == *m,
                _ => wildcard(text, &value.text),
            };
            hit == (condition.operator == FilterOperator::Equal)
        }
        FilterOperator::GreaterThan | FilterOperator::GreaterThanOrEqual | FilterOperator::LessThan | FilterOperator::LessThanOrEqual => {
            let order = match (value.number, &parsed) {
                (Some(n), Ok(m)) => n.partial_cmp(m),
                (None, Err(_)) if !value.text.is_empty() => Some(lowered.cmp(&needle)),
                _ => None,
            };
            match (condition.operator, order) {
                (FilterOperator::GreaterThan, Some(o)) => o.is_gt(),
                (FilterOperator::GreaterThanOrEqual, Some(o)) => o.is_ge(),
                (FilterOperator::LessThan, Some(o)) => o.is_lt(),
                (FilterOperator::LessThanOrEqual, Some(o)) => o.is_le(),
                _ => false,
            }
        }
        FilterOperator::BeginsWith => lowered.starts_with(&needle),
        FilterOperator::NotBeginsWith => !lowered.starts_with(&needle),
        FilterOperator::EndsWith => lowered.ends_with(&needle),
        FilterOperator::NotEndsWith => !lowered.ends_with(&needle),
        FilterOperator::Contains => lowered.contains(&needle),
        FilterOperator::NotContains => !lowered.contains(&needle),
    }
}

/// Data rows of `bounds` (the header row excluded).
fn data_rows(bounds: Bounds) -> impl Iterator<Item = u32> {
    ((bounds.0.0 + 1)..=bounds.1.0).map(|r| r as u32)
}

/// Rows of the data area that every criterion keeps visible, applied column by column (as Excel does), and the
/// average of each `Average` column keyed by colId. A raw criterion keeps the rows that are visible now.
fn evaluate(model: &Model, sheet: u32, bounds: Bounds, filter: &Filter, hidden_now: &BTreeSet<u32>) -> DltResult<(BTreeSet<u32>, BTreeMap<u32, f64>)> {
    let (left, right) = (bounds.0.1, bounds.1.1);
    let mut visible: BTreeSet<u32> = data_rows(bounds).collect();
    let mut computed = BTreeMap::new();
    for (offset, criterion) in &filter.columns {
        let column = left + *offset as i32;
        if column > right { continue; }
        let criteria = match criterion {
            Criterion::Known(criteria) => criteria,
            Criterion::Raw(_) => {
                visible.retain(|row| !hidden_now.contains(row));
                continue;
            }
        };
        let cells: Vec<(u32, Value)> = visible.iter().map(|row| Ok((*row, value_at(model, sheet, *row, column)?))).collect::<DltResult<_>>()?;
        let numbers: Vec<f64> = cells.iter().filter_map(|(_, v)| v.number).collect();
        let keep: BTreeSet<u32> = match criteria {
            FilterCriteria::Values { values, blanks } => cells.iter()
                .filter(|(_, v)| (*blanks && v.text.is_empty()) || values.iter().any(|x| x.eq_ignore_ascii_case(&v.text)))
                .map(|(row, _)| *row).collect(),
            FilterCriteria::Custom { first, second, and } => cells.iter()
                .filter(|(_, v)| match second {
                    None => condition_matches(first, v),
                    Some(second) if *and => condition_matches(first, v) && condition_matches(second, v),
                    Some(second) => condition_matches(first, v) || condition_matches(second, v),
                })
                .map(|(row, _)| *row).collect(),
            FilterCriteria::Top10 { top, percent, value } => {
                let mut ranked = numbers.clone();
                ranked.sort_by(|a, b| b.total_cmp(a));
                if !*top { ranked.reverse(); }
                let requested = if *percent { (numbers.len() as f64 * value / 100.0).ceil() } else { value.round() };
                let count = requested.max(1.0) as usize;
                match ranked.get(count.min(ranked.len()).max(1) - 1) {
                    Some(threshold) => {
                        computed.insert(*offset, *threshold);
                        cells.iter()
                            .filter(|(_, v)| v.number.is_some_and(|n| if *top { n >= *threshold } else { n <= *threshold }))
                            .map(|(row, _)| *row).collect()
                    }
                    None => BTreeSet::new(),
                }
            }
            FilterCriteria::Dynamic { filter_type } => {
                let today = today_serial();
                cells.iter()
                    .filter(|(_, v)| v.number.is_some_and(|n| dynamic_matches(filter_type, n, today)))
                    .map(|(row, _)| *row).collect()
            }
            FilterCriteria::Average { above } => {
                if numbers.is_empty() {
                    BTreeSet::new()
                } else {
                    let average = numbers.iter().sum::<f64>() / numbers.len() as f64;
                    computed.insert(*offset, average);
                    cells.iter()
                        .filter(|(_, v)| v.number.is_some_and(|n| if *above { n > average } else { n < average }))
                        .map(|(row, _)| *row).collect()
                }
            }
        };
        visible = keep;
    }
    Ok((visible, computed))
}

/// Rows with a `hidden` attribute anywhere in the sheet.
fn hidden_rows(root: Node<'_, '_>) -> BTreeSet<u32> {
    let Some(data) = sheet::child(root, "sheetData") else { return BTreeSet::new() };
    data.children().filter(|n| n.has_tag_name((NS, "row")) && matches!(n.attribute("hidden"), Some("1" | "true")))
        .filter_map(|n| n.attribute("r").and_then(|r| r.parse().ok())).collect()
}

/// Removes the attribute `name` from the start tag of `element`, if present.
pub(super) fn remove_attribute(bytes: &[u8], element: &Range<usize>, name: &str) -> DltResult<Option<Splice>> {
    let end = xml::start_tag_end(bytes, element.start)?;
    let tag = &bytes[element.start..end];
    let needle = format!(" {name}=\"");
    let Some(at) = tag.windows(needle.len()).position(|w| w == needle.as_bytes()) else { return Ok(None) };
    let value = at + needle.len();
    let close = tag[value..].iter().position(|&b| b == b'"').ok_or_else(|| invalid("unterminated attribute"))?;
    Ok(Some(Splice { range: element.start + at..element.start + value + close + 1, replacement: Vec::new() }))
}

/// Sets `hidden` on the rows whose state differs from `desired`. Missing rows are created only when they must be hidden.
fn row_splices(bytes: &[u8], root: Node<'_, '_>, desired: &BTreeMap<u32, bool>) -> DltResult<Vec<Splice>> {
    if desired.is_empty() { return Ok(Vec::new()); }
    let data = sheet::child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut rows = BTreeMap::new();
    for node in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: u32 = node.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        rows.insert(index, node);
    }
    let mut splices = Vec::new();
    let mut inserts: BTreeMap<Option<usize>, String> = BTreeMap::new();
    for (&row, &want) in desired {
        match rows.get(&row) {
            Some(node) => {
                let hidden = matches!(node.attribute("hidden"), Some("1" | "true"));
                if want == hidden { continue; }
                if want {
                    splices.push(xml::set_attribute(bytes, &node.range(), "hidden", "1")?);
                } else if let Some(splice) = remove_attribute(bytes, &node.range(), "hidden")? {
                    splices.push(splice);
                }
            }
            None if want => {
                let before = rows.range(row + 1..).next().map(|(_, node)| node.range().start);
                inserts.entry(before).or_default().push_str(&format!(r#"<row xmlns="{NS}" r="{row}" hidden="1"/>"#));
            }
            None => {}
        }
    }
    for (before, fragment) in inserts {
        splices.push(xml::insert_child(bytes, &data.range(), before, &fragment)?);
    }
    Ok(splices)
}

/// Sets or removes `filterMode` on `sheetPr`, which Excel keeps while any filter is applied.
fn filter_mode_splices(bytes: &[u8], root: Node<'_, '_>, on: bool) -> DltResult<Vec<Splice>> {
    match sheet::child(root, "sheetPr") {
        Some(properties) if on => Ok(vec![xml::set_attribute(bytes, &properties.range(), "filterMode", "1")?]),
        Some(properties) => Ok(remove_attribute(bytes, &properties.range(), "filterMode")?.into_iter().collect()),
        None if on => {
            let before = root.children().find(Node::is_element).map(|n| n.range().start);
            Ok(vec![xml::insert_child(bytes, &root.range(), before, &format!(r#"<sheetPr xmlns="{NS}" filterMode="1"/>"#))?])
        }
        None => Ok(Vec::new()),
    }
}

fn absolute(bounds: Bounds) -> DltResult<String> {
    let column = |c: i32| number_to_column(c).ok_or_else(|| invalid("invalid column"));
    Ok(format!("${}${}:${}${}", column(bounds.0.1)?, bounds.0.0, column(bounds.1.1)?, bounds.1.0))
}

/// Sets (or, with `None`, removes) the hidden `_xlnm._FilterDatabase` name of the sheet.
fn set_database_name(pkg: &mut Package, sheet: usize, sheet_name: &str, bounds: Option<Bounds>) -> DltResult<()> {
    let bytes = pkg.part(BOOK)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    let names = sheet::child(root, "definedNames");
    let existing = names.and_then(|list| list.children().find(|d| {
        d.is_element() && d.has_tag_name((NS, "definedName")) && d.attribute("name") == Some(DATABASE)
            && d.attribute("localSheetId").and_then(|v| v.parse::<usize>().ok()) == Some(sheet)
    }));
    let mut splices = Vec::new();
    match (existing, bounds) {
        (None, None) => {}
        (Some(node), None) => {
            let only = names.is_some_and(|list| list.children().filter(Node::is_element).count() == 1);
            let target = match names {
                Some(list) if only => list.range(),
                _ => node.range(),
            };
            splices.push(xml::remove_element(&target));
        }
        (existing, Some(bounds)) => {
            let text = xml::escape_text(&format!("{}!{}", tabs::quoted(sheet_name), absolute(bounds)?))?;
            let fragment = format!(r#"<definedName xmlns="{NS}" name="{DATABASE}" localSheetId="{sheet}" hidden="1">{text}</definedName>"#);
            splices.push(match existing {
                Some(node) => xml::replace_element(&node.range(), &fragment),
                None => crate::names::insert_defined_name(&bytes, root, &fragment)?,
            });
        }
    }
    if splices.is_empty() { return Ok(()); }
    let updated = xml::apply_checked(&bytes, splices)?;
    pkg.set_part(BOOK, updated)
}

/// Offset inside the AutoFilter range of a zero-based absolute sheet column (the convention of every `OfficeEdit` index).
fn column_offset(column: u32, bounds: Bounds) -> DltResult<u32> {
    let one_based = column as i64 + 1;
    let offset = one_based - bounds.0.1 as i64;
    if offset < 0 || one_based > bounds.1.1 as i64 { return Err(invalid("filter column is outside the AutoFilter range")); }
    Ok(offset as u32)
}

fn matching(current: &Option<Filter>, bounds: Bounds) -> DltResult<Filter> {
    match current {
        Some(filter) if sheet::bounds(&filter.range)? == bounds => Ok(filter.clone()),
        _ => Err(invalid("the AutoFilter is not on this range")),
    }
}

/// A sort of an AutoFilter range is recorded as `sortState` inside `autoFilter`, after the filter columns (Excel does the same).
pub(super) fn note_sort(pkg: &mut Package, part: &str, range: Bounds, key: u32, descending: bool, header: bool) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    let node = root.children().find(|n| n.is_element() && n.has_tag_name((NS, "autoFilter")));
    let filter = match node { Some(_) => read(root, &bytes)?, None => None };
    let (Some(node), Some(mut filter)) = (node, filter) else { return note_plain_sort(pkg, part, range, key, descending, header) };
    if sheet::bounds(&filter.range)? != range { return note_plain_sort(pkg, part, range, key, descending, header); }
    let ((top, left), (bottom, right)) = range;
    let data_top = top + i32::from(header);
    let cell = |row: i32, column: i32| -> DltResult<String> {
        Ok(format!("{}{row}", number_to_column(column).ok_or_else(|| invalid("invalid column"))?))
    };
    let sorted = format!("{}:{}", cell(data_top, left)?, cell(bottom, right)?);
    let key_range = format!("{}:{}", cell(data_top, key as i32)?, cell(bottom, key as i32)?);
    let descending_attr = if descending { r#" descending="1""# } else { "" };
    filter.extra.retain(|extra| !extra.contains("sortState"));
    filter.extra.push(format!(r#"<sortState xmlns="{NS}" ref="{sorted}"><sortCondition{descending_attr} ref="{key_range}"/></sortState>"#));
    let fragment = filter_xml(&filter, &BTreeMap::new())?;
    pkg.set_part(part, xml::apply_checked(&bytes, vec![xml::replace_element(&node.range(), &fragment)])?)
}

/// A sort outside an AutoFilter range is recorded as a worksheet-level `sortState`, after the AutoFilter and before the merged
/// cells (Excel writes it so). Its condition names the key cell of the sort's first row, the header row when there is one.
fn note_plain_sort(pkg: &mut Package, part: &str, range: Bounds, key: u32, descending: bool, header: bool) -> DltResult<()> {
    let ((top, left), (bottom, right)) = range;
    let data_top = top + i32::from(header);
    if data_top > bottom { return Ok(()); }
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    let cell = |row: i32, column: i32| -> DltResult<String> {
        Ok(format!("{}{row}", number_to_column(column).ok_or_else(|| invalid("invalid column"))?))
    };
    let sorted = format!("{}:{}", cell(data_top, left)?, cell(bottom, right)?);
    let key_cell = cell(top, key as i32)?;
    let descending_attr = if descending { r#" descending="1""# } else { "" };
    let fragment = format!(r#"<sortState xmlns="{NS}" ref="{sorted}"><sortCondition{descending_attr} ref="{key_cell}"/></sortState>"#);
    let splice = match root.children().find(|n| n.is_element() && n.has_tag_name((NS, "sortState"))) {
        Some(old) => xml::replace_element(&old.range(), &fragment),
        None => {
            let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "dataConsolidate" | "customSheetViews" | "mergeCells" | "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
            xml::insert_child(&bytes, &root.range(), before, &fragment)?
        }
    };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}

/// Applies one AutoFilter edit to the worksheet part `part` (sheet index `sheet`). `values` holds the calculated
/// workbook before the rows change, which is what the criteria are evaluated against.
pub(super) fn apply(pkg: &mut Package, sheet: usize, part: &str, edit: &OfficeEdit, values: &Model) -> DltResult<()> {
    let range = match edit {
        OfficeEdit::SetAutoFilter { range, .. } | OfficeEdit::ApplyFilter { range, .. } | OfficeEdit::ClearFilter { range, .. } | OfficeEdit::ReapplyFilter { range } => range,
        _ => return Err(invalid("not an AutoFilter edit")),
    };
    let (_, bounds) = style::target(&format!("{}!{range}", sheet + 1))?;
    let sheet_name = structural::names(pkg)?.get(sheet).cloned().ok_or_else(|| invalid("unknown worksheet"))?;
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some()
        && (!crate::protect::allows(root, "autoFilter") || matches!(edit, OfficeEdit::SetAutoFilter { .. })) {
        return Err(DltError::unsupported("worksheet is protected"));
    }
    let current = read(root, &bytes)?;
    let hidden_now = hidden_rows(root);
    let existing = root.children().find(|n| n.is_element() && n.has_tag_name((NS, "autoFilter")));
    let next: Option<Filter> = match edit {
        OfficeEdit::SetAutoFilter { enabled: false, .. } => None,
        OfficeEdit::SetAutoFilter { enabled: true, .. } => Some(match &current {
            Some(filter) if sheet::bounds(&filter.range)? == bounds => filter.clone(),
            _ => Filter { range: range.to_owned(), columns: Vec::new(), extra: Vec::new() },
        }),
        OfficeEdit::ApplyFilter { column, criteria, .. } => {
            if let FilterCriteria::Dynamic { filter_type } = criteria {
                if !is_dynamic(filter_type) { return Err(invalid("unknown dynamic filter type")); }
            }
            let mut filter = matching(&current, bounds)?;
            filter.set(column_offset(*column, bounds)?, Some(Criterion::Known(criteria.clone())));
            Some(filter)
        }
        OfficeEdit::ClearFilter { column, .. } => {
            let mut filter = matching(&current, bounds)?;
            match column {
                Some(column) => filter.set(column_offset(*column, bounds)?, None),
                None => filter.columns.clear(),
            }
            Some(filter)
        }
        _ => Some(matching(&current, bounds)?),
    };
    // Rows of a previous range that the new state does not cover are shown again.
    let mut desired: BTreeMap<u32, bool> = BTreeMap::new();
    if let Some(old) = &current {
        let old_bounds = sheet::bounds(&old.range)?;
        if next.as_ref().map(|f| sheet::bounds(&f.range)).transpose()?.is_none_or(|b| b != old_bounds) {
            for row in data_rows(old_bounds) { desired.insert(row, false); }
        }
    }
    let mut splices = Vec::new();
    match &next {
        None => {
            if let Some(old) = &current {
                for row in data_rows(sheet::bounds(&old.range)?) { desired.insert(row, false); }
            }
            if let Some(node) = existing {
                splices.push(xml::remove_element(&node.range()));
            }
        }
        Some(filter) => {
            let (visible, computed) = evaluate(values, sheet as u32, bounds, filter, &hidden_now)?;
            for row in data_rows(bounds) { desired.insert(row, !visible.contains(&row)); }
            let fragment = filter_xml(filter, &computed)?;
            splices.push(match existing {
                Some(node) => xml::replace_element(&node.range(), &fragment),
                None => {
                    let before = root.children().find(|n| n.is_element() && AFTER.contains(&n.tag_name().name())).map(|n| n.range().start);
                    xml::insert_child(&bytes, &root.range(), before, &fragment)?
                }
            });
        }
    }
    splices.extend(row_splices(&bytes, root, &desired)?);
    splices.extend(filter_mode_splices(&bytes, root, next.as_ref().is_some_and(|f| !f.columns.is_empty()))?);
    if !splices.is_empty() {
        let updated = xml::apply_checked(&bytes, splices)?;
        pkg.set_part(part, updated)?;
    }
    // Excel keeps the hidden database name after the filter is turned off, so the name follows the last range.
    let name_bounds = match &next {
        Some(_) => Some(bounds),
        None => current.as_ref().and_then(|f| sheet::bounds(&f.range).ok()),
    };
    set_database_name(pkg, sheet, &sheet_name, name_bounds)
}

/// Whether an `autoFilter` element has a filter condition. Filter arrows alone (no `filterColumn`) hide nothing, so
/// rows hidden by hand stay ordinary hidden rows for SUBTOTAL and the other functions that skip filtered rows.
pub(crate) fn has_criteria(auto_filter: &Node<'_, '_>) -> bool {
    auto_filter.children().any(|n| n.is_element() && n.has_tag_name((NS, "filterColumn")))
}

/// Registers each sheet's AutoFilter range as a filtered table in the calculation model. IronCalc then skips the rows
/// hidden in such a range for every SUBTOTAL function number, which is how Excel treats filtered rows.
pub(super) fn register_tables(pkg: &Package, workbook: &mut Workbook) -> DltResult<()> {
    for (index, part) in sheet::parts(pkg)?.iter().enumerate() {
        if sheet::part_kind(pkg, part)? != "worksheet" { continue; }
        let bytes = pkg.part(part)?;
        // A sort-only AutoFilter hides no rows. Only filterColumn can change SUBTOTAL.
        if !std::str::from_utf8(bytes).map_err(invalid)?.contains("filterColumn") { continue; }
        let doc = sheet::document(bytes)?;
        let Some(node) = doc.root_element().children().find(|n| n.is_element() && n.has_tag_name((NS, "autoFilter"))) else { continue };
        let (Some(reference), Some(sheet)) = (node.attribute("ref"), workbook.worksheets.get(index)) else { continue };
        let name = format!("_dlt_autofilter_{index}");
        workbook.tables.insert(name.clone(), Table {
            name: name.clone(),
            display_name: name,
            sheet_name: sheet.name.clone(),
            reference: reference.to_owned(),
            totals_row_count: 0,
            header_row_count: 1,
            header_row_dxf_id: None,
            data_dxf_id: None,
            totals_row_dxf_id: None,
            columns: Vec::new(),
            style_info: TableStyleInfo::default(),
            has_filters: has_criteria(&node),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first filter of a workbook that links other workbooks adds `definedNames` after `externalReferences`, where
    /// CT_Workbook puts it (Excel refuses the file otherwise).
    #[test]
    fn a_new_filter_name_is_written_after_the_external_references() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let book = String::from_utf8(pkg.part(BOOK).unwrap().to_vec()).unwrap();
        let links = r#"</sheets><externalReferences><externalReference xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId99"/></externalReferences>"#;
        assert!(book.contains("</sheets>"));
        pkg.set_part(BOOK, book.replacen("</sheets>", links, 1).into_bytes()).unwrap();
        set_database_name(&mut pkg, 0, "Sheet1", Some(((1, 1), (3, 2)))).unwrap();
        let bytes = pkg.part(BOOK).unwrap();
        let doc = sheet::document(bytes).unwrap();
        let order: Vec<&str> = doc.root_element().children().filter(Node::is_element).map(|n| n.tag_name().name()).collect();
        let at = |name: &str| order.iter().position(|n| *n == name).unwrap_or_else(|| panic!("{name} in {order:?}"));
        assert!(at("sheets") < at("externalReferences") && at("externalReferences") < at("definedNames"), "{order:?}");
        let name = doc.descendants().find(|n| n.has_tag_name((NS, "definedName"))).unwrap();
        assert_eq!(name.text(), Some("Sheet1!$A$1:$B$3"));
    }
}
