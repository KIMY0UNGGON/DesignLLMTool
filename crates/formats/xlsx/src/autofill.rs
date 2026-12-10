//! AutoFill (Excel's fill handle and Range.AutoFill). The destination includes the source, and the fill runs along the one
//! axis that the destination extends. Each source line (a column for a vertical fill, a row for a horizontal one) is a series
//! of its own. The rules follow Excel's results for the X5B cases: one number copies, two numbers step by their difference,
//! dates step by days (or weekdays, months, years), a list item or a text ending in a number steps, a formula copies with
//! its references moved, and a selection of mixed types is one series per type.
use super::*;
use designllm_package::xml;
use ironcalc::base::cell::CellValue;
use std::sync::OnceLock;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
type Pos = (i32, i32);
type Bounds = (Pos, Pos);

/// One cell of the sheet, as read from its XML.
struct Entry {
    raw: Vec<u8>,
    style: String,
    formula: Option<String>,
}

/// A source cell as the series sees it.
#[derive(Clone)]
enum Source {
    Empty,
    Number { value: f64, date: bool },
    Text(String),
    Bool(bool),
    Error(String),
    Formula(String),
}

/// The content of one destination cell.
enum Out {
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(String),
    Formula(String),
}

fn address((row, col): Pos) -> String {
    format!("{}{row}", number_to_column(col).unwrap())
}

fn blank(pos: Pos) -> Vec<u8> {
    format!("<c xmlns=\"{NS}\" r=\"{}\"/>", address(pos)).into_bytes()
}

fn with_style(raw: &[u8], style: &str) -> DltResult<Vec<u8>> {
    xml::apply(raw, vec![xml::set_attribute(raw, &(0..raw.len()), "s", style)?])
}

/// The XML of one destination cell. Formats keep the content, values keep the style, the rest take both from the source.
fn fill_cell(kind: AutoFillKind, entries: &BTreeMap<Pos, Entry>, pos: Pos, origin: &str, out: &Out) -> DltResult<Vec<u8>> {
    match kind {
        AutoFillKind::Formats => {
            let raw = entries.get(&pos).map_or_else(|| blank(pos), |entry| entry.raw.clone());
            with_style(&raw, origin)
        }
        AutoFillKind::Values => {
            let style = entries.get(&pos).map_or_else(|| "0".to_owned(), |entry| entry.style.clone());
            cell_xml(pos, &style, out)
        }
        _ => cell_xml(pos, origin, out),
    }
}

fn cell_xml(pos: Pos, style: &str, out: &Out) -> DltResult<Vec<u8>> {
    let r = address(pos);
    let text = match out {
        Out::Empty => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}"/>"#),
        Out::Number(value) => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}"><v>{value}</v></c>"#),
        Out::Bool(flag) => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}" t="b"><v>{}</v></c>"#, u8::from(*flag)),
        Out::Text(value) => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, xml::escape_text(value)?),
        Out::Formula(formula) => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}"><f>{}</f></c>"#, xml::escape_text(formula)?),
        Out::Error(value) => format!(r#"<c xmlns="{NS}" r="{r}" s="{style}" t="e"><v>{}</v></c>"#, xml::escape_text(value)?),
    };
    Ok(text.into_bytes())
}

/// 1 for a number, 2 for a text, 3 for a formula; 0 for a blank, a boolean or an error. A selection with more than one
/// class is one series per class.
fn class(source: &Source) -> u8 {
    match source {
        Source::Number { .. } => 1,
        Source::Text(_) => 2,
        Source::Formula(_) => 3,
        Source::Empty | Source::Bool(_) | Source::Error(_) => 0,
    }
}

/// Excel's custom lists in a Korean installation, in Excel's order. The sexagenary cycle is the fourteenth list.
fn lists() -> &'static [Vec<String>] {
    static LISTS: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    LISTS.get_or_init(|| {
        const FIXED: [&str; 13] = [
            "Sun,Mon,Tue,Wed,Thu,Fri,Sat",
            "Sunday,Monday,Tuesday,Wednesday,Thursday,Friday,Saturday",
            "Jan,Feb,Mar,Apr,May,Jun,Jul,Aug,Sep,Oct,Nov,Dec",
            "January,February,March,April,May,June,July,August,September,October,November,December",
            "일,월,화,수,목,금,토",
            "일요일,월요일,화요일,수요일,목요일,금요일,토요일",
            "1월,2월,3월,4월,5월,6월,7월,8월,9월,10월,11월,12월",
            "1사분기,2사분기,3사분기,4사분기",
            "일월,이월,삼월,사월,오월,유월,칠월,팔월,구월,시월,십일월,십이월",
            "자,축,인,묘,진,사,오,미,신,유,술,해",
            "갑,을,병,정,무,기,경,신,임,계",
            "1月,2月,3月,4月,5月,6月,7月,8月,9月,10月,11月,12月",
            "1四分期,2四分期,3四分期,4四分期",
        ];
        const STEMS: [&str; 10] = ["갑", "을", "병", "정", "무", "기", "경", "신", "임", "계"];
        const BRANCHES: [&str; 12] = ["자", "축", "인", "묘", "진", "사", "오", "미", "신", "유", "술", "해"];
        let mut lists: Vec<Vec<String>> = FIXED.iter().map(|list| list.split(',').map(str::to_owned).collect()).collect();
        lists.push((0..60).map(|i| format!("{}{}", STEMS[i % 10], BRANCHES[i % 12])).collect());
        lists
    })
}

/// Excel serial number of 1970-01-01.
const UNIX_EPOCH: i64 = 25569;

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn ymd(serial: f64) -> (i64, i64, i64) {
    civil(serial.floor() as i64 - UNIX_EPOCH)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// The date `months` months after `serial`: the same day of the month, or the last day of a shorter month.
fn edate(serial: f64, months: i64) -> f64 {
    let (year, month, day) = ymd(serial);
    let total = year * 12 + (month - 1) + months;
    let (year, month) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let day = day.min(days_in_month(year, month));
    (days_from_civil(year, month, day) + UNIX_EPOCH) as f64 + (serial - serial.floor())
}

/// Weekdays count five per week (Monday 0 to Friday 4). A Saturday or Sunday counts as the Monday after it.
fn weekday_index(serial: f64) -> i64 {
    let day = serial.floor() as i64;
    let week = (day - 2).div_euclid(7);
    let weekday = (day - 2).rem_euclid(7);
    if weekday <= 4 { 5 * week + weekday } else { 5 * (week + 1) }
}

fn weekday_serial(index: i64) -> f64 {
    (2 + 7 * index.div_euclid(5) + index.rem_euclid(5)) as f64
}

fn months_between(a: f64, b: f64) -> i64 {
    let (ya, ma, _) = ymd(a);
    let (yb, mb, _) = ymd(b);
    (yb * 12 + mb) - (ya * 12 + ma)
}

fn years_between(a: f64, b: f64) -> i64 {
    ymd(b).0 - ymd(a).0
}

/// True when a number format shows a date (a year or a day in the format, outside quotes and brackets).
fn is_date_format(code: &str) -> bool {
    let mut text = String::new();
    let (mut quoted, mut bracketed) = (false, false);
    for c in code.chars() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => bracketed = true,
            ']' if !quoted => bracketed = false,
            _ if !quoted && !bracketed => text.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    text.contains('y') || text.contains('d')
}

fn copied(source: &Source, shift: i64, vertical: bool) -> DltResult<Out> {
    Ok(match source {
        Source::Empty => Out::Empty,
        Source::Number { value, .. } => Out::Number(*value),
        Source::Text(text) => Out::Text(text.clone()),
        Source::Bool(flag) => Out::Bool(*flag),
        Source::Error(text) => Out::Error(text.clone()),
        Source::Formula(text) => {
            let (rows, columns) = if vertical { (shift, 0) } else { (0, shift) };
            Out::Formula(refshift::translate(text, rows, columns)?)
        }
    })
}

/// The content `index` cells from the first source cell of a line (negative above or left of it). `series` makes a single
/// number step (a merged unit, or one class of a mixed selection); otherwise one number is copied. `epoch` is the
/// workbook's `sheet::date_system_offset`.
fn content(line: &[Source], kind: AutoFillKind, series: bool, index: i64, vertical: bool, epoch: f64) -> DltResult<Out> {
    let n = line.len() as i64;
    let p = index.rem_euclid(n);
    let shift = index - p;
    let classes: BTreeSet<u8> = line.iter().map(class).collect();
    if classes.len() > 1 {
        let own = class(&line[p as usize]);
        if own == 3 {
            return copied(&line[p as usize], shift, vertical);
        }
        let members: Vec<usize> = (0..line.len()).filter(|&q| class(&line[q]) == own).collect();
        let k = members.iter().position(|&q| q as i64 == p).unwrap_or(0) as i64;
        let group = index.div_euclid(n) * members.len() as i64 + k;
        let sub: Vec<Source> = members.iter().map(|&q| line[q].clone()).collect();
        return content(&sub, kind, true, group, vertical, epoch);
    }
    if kind == AutoFillKind::Copy || classes.contains(&0) || classes.contains(&3) {
        return copied(&line[p as usize], shift, vertical);
    }
    if classes.contains(&1) {
        return Ok(numeric(line, kind, series, index, epoch));
    }
    match text(line, index) {
        Some(out) => Ok(out),
        None => copied(&line[p as usize], shift, vertical),
    }
}

fn numeric(line: &[Source], kind: AutoFillKind, series: bool, index: i64, epoch: f64) -> Out {
    let values: Vec<f64> = line.iter().map(|source| match source {
        Source::Number { value, .. } => *value,
        _ => 0.0,
    }).collect();
    let n = values.len();
    let dates = line.iter().all(|source| matches!(source, Source::Number { date: true, .. }));
    let dated = matches!(kind, AutoFillKind::Default | AutoFillKind::Series | AutoFillKind::Days | AutoFillKind::Weekdays | AutoFillKind::Months | AutoFillKind::Years);
    if dates && dated {
        // The calendar arithmetic counts days in the 1900 date system.
        let days: Vec<f64> = values.iter().map(|value| value + epoch).collect();
        return Out::Number(date_series(&days, kind, index) - epoch);
    }
    if n == 1 && kind == AutoFillKind::Default && !series {
        return Out::Number(values[0]);
    }
    let steps = (n as f64 - 1.0).max(1.0);
    let step = if n >= 2 { (values[n - 1] - values[0]) / steps } else { 1.0 };
    Out::Number(values[0] + step * index as f64)
}

fn date_series(values: &[f64], kind: AutoFillKind, index: i64) -> f64 {
    let n = values.len();
    let (first, last) = (values[0], values[n - 1]);
    let steps = (n as i64 - 1).max(1);
    let fraction = first - first.floor();
    match kind {
        AutoFillKind::Weekdays => {
            let base = weekday_index(first);
            let step = if n >= 2 { (weekday_index(last) - base) / steps } else { 1 };
            weekday_serial(base + step * index) + fraction
        }
        AutoFillKind::Months => {
            let step = if n >= 2 { months_between(first, last) / steps } else { 1 };
            edate(first, step * index)
        }
        AutoFillKind::Years => {
            let step = if n >= 2 { years_between(first, last) / steps } else { 1 };
            edate(first, 12 * step * index)
        }
        _ => {
            let step = if n >= 2 { (last - first) / steps as f64 } else { 1.0 };
            first + step * index as f64
        }
    }
}

/// A list item steps through its list. A text whose prefix is shared and whose trailing number steps keeps the prefix.
/// Anything else gives None, and the caller copies the cell.
fn text(line: &[Source], index: i64) -> Option<Out> {
    let words: Vec<&str> = line.iter().map(|source| match source {
        Source::Text(word) => word.as_str(),
        _ => "",
    }).collect();
    let n = words.len();
    let steps = (n as i64 - 1).max(1);
    let lists = lists();
    let found: Option<Vec<(usize, usize)>> = words
        .iter()
        .map(|word| {
            lists.iter().enumerate().find_map(|(l, items)| items.iter().position(|item| item.eq_ignore_ascii_case(word)).map(|p| (l, p)))
        })
        .collect();
    if let Some(found) = found {
        if found.iter().all(|&(l, _)| l == found[0].0) {
            let list = &lists[found[0].0];
            let step = if n >= 2 { (found[n - 1].1 as i64 - found[0].1 as i64) / steps } else { 1 };
            let at = (found[0].1 as i64 + step * index).rem_euclid(list.len() as i64);
            return Some(Out::Text(list[at as usize].clone()));
        }
    }
    let split: Vec<(&str, &str)> = words
        .iter()
        .map(|word| {
            let digits = word.len() - word.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            word.split_at(word.len() - digits)
        })
        .collect();
    let prefix = split[0].0;
    if split.iter().all(|(p, d)| !d.is_empty() && d.len() <= 18 && *p == prefix) {
        let numbers: Vec<i64> = split.iter().map(|(_, d)| d.parse::<i64>().unwrap_or(0)).collect();
        let width = split[0].1.len();
        let padded = split[0].1.starts_with('0');
        let step = if n >= 2 { (numbers[n - 1] - numbers[0]) / steps } else { 1 };
        let value = numbers[0] + step * index;
        let digits = if padded { format!("{:0width$}", value, width = width) } else { value.to_string() };
        return Some(Out::Text(format!("{prefix}{digits}")));
    }
    None
}

/// Fills `destination` from `source`, like Excel's AutoFill. The destination includes the source.
pub(super) fn apply(pkg: &mut Package, sheet_index: usize, source: Bounds, destination: Bounds, kind: AutoFillKind) -> DltResult<BTreeSet<String>> {
    let ((sr1, sc1), (sr2, sc2)) = source;
    let ((dr1, dc1), (dr2, dc2)) = destination;
    if dr1 > sr1 || dc1 > sc1 || dr2 < sr2 || dc2 < sc2 {
        return Err(invalid("the destination must include the source"));
    }
    let (down, up, right, left) = (dr2 > sr2, dr1 < sr1, dc2 > sc2, dc1 < sc1);
    if (down && up) || (right && left) || ((down || up) && (right || left)) {
        return Err(invalid("a fill extends the source in one direction only"));
    }
    if !(down || up || right || left) {
        return Ok(BTreeSet::new());
    }
    if dr2 > 1_048_576 || dc2 > 16_384 || i64::from(dr2 - dr1 + 1) * i64::from(dc2 - dc1 + 1) > 100_000 {
        return Err(invalid("destination range outside worksheet or exceeds 100000 cells"));
    }
    let vertical = down || up;
    let effective = if kind == AutoFillKind::Values { AutoFillKind::Default } else { kind };
    let parts = sheet::parts(pkg)?;
    let part = parts.get(sheet_index).ok_or_else(|| invalid("unknown worksheet"))?.clone();
    let bytes = pkg.part(&part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some() {
        return Err(DltError::unsupported("worksheet is protected"));
    }
    let data = sheet::child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut entries: BTreeMap<Pos, Entry> = BTreeMap::new();
    let mut rows = BTreeMap::new();
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if rows.insert(index, row).is_some() {
            return Err(invalid("duplicate worksheet row"));
        }
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let pos = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?)?;
            if pos.0 != index {
                return Err(invalid("cell reference does not match its row"));
            }
            let formula = match sheet::child(cell, "f") {
                Some(f) if f.attributes().len() == 0 => Some(f.text().unwrap_or("").to_owned()),
                Some(_) => return Err(DltError::unsupported("filling shared or array formulas is not supported")),
                None => None,
            };
            let style = cell.attribute("s").unwrap_or("0").to_owned();
            entries.insert(pos, Entry { raw: bytes[cell.range()].to_vec(), style, formula });
        }
    }
    let overlap = |a: Bounds, b: Bounds| a.0 .0 <= b.1 .0 && a.1 .0 >= b.0 .0 && a.0 .1 <= b.1 .1 && a.1 .1 >= b.0 .1;
    let inside = |a: Bounds, b: Bounds| a.0 .0 >= b.0 .0 && a.1 .0 <= b.1 .0 && a.0 .1 >= b.0 .1 && a.1 .1 <= b.1 .1;
    let mut merges: Vec<(Bounds, std::ops::Range<usize>)> = Vec::new();
    for merge in root.descendants().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
        let bounds = sheet::bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?)?;
        merges.push((bounds, merge.range()));
    }
    if merges.iter().any(|(b, _)| overlap(*b, source) && !inside(*b, source)) {
        return Err(DltError::unsupported("filling from a range that partly covers a merged cell is not supported"));
    }
    let source_merges: Vec<Bounds> = merges.iter().filter(|(b, _)| overlap(*b, source)).map(|(b, _)| *b).collect();
    // Merged cells fill as units: one column of merges of one height that tile the source, filled downward or upward.
    let unit = match source_merges.first() {
        None => 1,
        Some(first) => {
            let height = first.1 .0 - first.0 .0 + 1;
            let tiled = source_merges.iter().all(|b| b.0 .1 == sc1 && b.1 .1 == sc2 && b.1 .0 - b.0 .0 + 1 == height && (b.0 .0 - sr1) % height == 0);
            if !vertical || sc1 != sc2 || !tiled || (sr2 - sr1 + 1) != height * source_merges.len() as i32 {
                return Err(DltError::unsupported("filling merged cells needs one column of merges of one height that tile the source"));
            }
            height
        }
    };
    let outside: Vec<(Bounds, std::ops::Range<usize>)> = merges.iter().filter(|(b, _)| overlap(*b, destination) && !inside(*b, source)).cloned().collect();
    if unit == 1 && !outside.is_empty() {
        return Err(DltError::unsupported("the destination holds merged cells of a different size"));
    }
    if unit > 1 {
        let tiles = (sr1 - dr1) % unit == 0 && (dr2 - sr2) % unit == 0;
        let same = outside.iter().all(|(b, _)| b.1 .0 - b.0 .0 + 1 == unit && b.0 .1 == sc1 && b.1 .1 == sc2 && (b.0 .0 - sr1) % unit == 0);
        if !tiles || !same {
            return Err(DltError::unsupported("the destination must hold whole merged units of the same size"));
        }
    }
    let model = read_model(&pkg.encode()?)?;
    let epoch = sheet::date_system_offset(pkg)?;
    let sheet_id = sheet_index as u32;
    let source_at = |pos: Pos| -> DltResult<Source> {
        if let Some(formula) = entries.get(&pos).and_then(|entry| entry.formula.clone()) {
            return Ok(Source::Formula(formula));
        }
        let (row, col) = pos;
        let value = model.get_cell_value_by_index(sheet_id, row, col).map_err(invalid)?;
        Ok(match value {
            CellValue::Number(value) => {
                let format = model.get_style_for_cell(sheet_id, row, col).map_err(invalid)?.num_fmt;
                Source::Number { value, date: is_date_format(&format) }
            }
            CellValue::String(text) => {
                if model.get_cell_type(sheet_id, row, col).map_err(invalid)? == ironcalc::base::types::CellType::ErrorValue {
                    Source::Error(text)
                } else {
                    Source::Text(text)
                }
            }
            CellValue::Boolean(flag) => Source::Bool(flag),
            CellValue::None => Source::Empty,
        })
    };
    let style_of = |pos: Pos| entries.get(&pos).map_or_else(|| "0".to_owned(), |entry| entry.style.clone());
    let (src_lo, src_hi, dst_lo, dst_hi) = if vertical { (sr1, sr2, dr1, dr2) } else { (sc1, sc2, dc1, dc2) };
    let lines = if vertical { sc1..=sc2 } else { sr1..=sr2 };
    let at_pos = |line: i32, at: i32| -> Pos {
        if vertical { (at, line) } else { (line, at) }
    };
    let mut updates: BTreeMap<Pos, Vec<u8>> = BTreeMap::new();
    let mut added: Vec<Bounds> = Vec::new();
    let removed: Vec<std::ops::Range<usize>> = outside.iter().map(|(_, range)| range.clone()).collect();
    let empty = Out::Empty;
    for line in lines {
        if unit > 1 {
            let units = (src_hi - src_lo + 1) / unit;
            let mut sources = Vec::new();
            for k in 0..units {
                sources.push(source_at(at_pos(line, src_lo + k * unit))?);
            }
            if sources.iter().any(|source| matches!(source, Source::Formula(_))) {
                return Err(DltError::unsupported("filling merged formulas is not supported"));
            }
            let count = i64::from(units);
            for top in (dst_lo..=dst_hi).step_by(unit as usize) {
                if (src_lo..=src_hi).contains(&top) {
                    continue;
                }
                let index = i64::from((top - src_lo) / unit);
                let origin_top = src_lo + (index.rem_euclid(count) as i32) * unit;
                let out = if kind == AutoFillKind::Formats { Out::Empty } else { content(&sources, effective, true, index, vertical, epoch)? };
                for t in 0..unit {
                    let pos = at_pos(line, top + t);
                    let origin = style_of(at_pos(line, origin_top + t));
                    let cell_out = if t == 0 { &out } else { &empty };
                    updates.insert(pos, fill_cell(kind, &entries, pos, &origin, cell_out)?);
                }
                added.push(((top, line), (top + unit - 1, line)));
            }
            continue;
        }
        let sources: Vec<Source> = (src_lo..=src_hi).map(|at| source_at(at_pos(line, at))).collect::<DltResult<_>>()?;
        let count = sources.len() as i64;
        for at in dst_lo..=dst_hi {
            if (src_lo..=src_hi).contains(&at) {
                continue;
            }
            let index = i64::from(at - src_lo);
            let pos = at_pos(line, at);
            let origin = style_of(at_pos(line, src_lo + index.rem_euclid(count) as i32));
            let out = if kind == AutoFillKind::Formats { Out::Empty } else { content(&sources, effective, false, index, vertical, epoch)? };
            updates.insert(pos, fill_cell(kind, &entries, pos, &origin, &out)?);
        }
    }
    if updates.is_empty() && added.is_empty() && removed.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut by_row: BTreeMap<i32, BTreeMap<i32, Vec<u8>>> = BTreeMap::new();
    let affected: BTreeSet<i32> = updates.keys().map(|pos| pos.0).collect();
    for (&(row, col), entry) in &entries {
        if affected.contains(&row) {
            by_row.entry(row).or_default().insert(col, entry.raw.clone());
        }
    }
    for (&(row, col), raw) in &updates {
        by_row.entry(row).or_default().insert(col, raw.clone());
    }
    let mut edits = Vec::new();
    let mut new_rows: BTreeMap<Option<usize>, String> = BTreeMap::new();
    for (index, cells) in by_row {
        let fragments = cells.values().map(|raw| std::str::from_utf8(raw).map_err(invalid)).collect::<DltResult<String>>()?;
        if let Some(row) = rows.get(&index) {
            let first = row.children().find(|n| n.is_element()).map(|n| n.range().start);
            for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
                edits.push(xml::remove_element(&cell.range()));
            }
            if !fragments.is_empty() {
                edits.push(xml::insert_child(&bytes, &row.range(), first, &fragments)?);
            }
        } else if !fragments.is_empty() {
            let before = rows.range(index..).next().map(|(_, row)| row.range().start);
            new_rows.entry(before).or_default().push_str(&format!("<row xmlns=\"{NS}\" r=\"{index}\">{fragments}</row>"));
        }
    }
    for (before, fragments) in new_rows {
        edits.push(xml::insert_child(&bytes, &data.range(), before, &fragments)?);
    }
    if !removed.is_empty() || !added.is_empty() {
        let merge_list = sheet::child(root, "mergeCells");
        let count = merge_list.map_or(0, |list| list.children().filter(|n| n.has_tag_name((NS, "mergeCell"))).count());
        let kept = count as i64 + added.len() as i64 - removed.len() as i64;
        let fragments: String = added.iter().map(|b| format!(r#"<mergeCell xmlns="{NS}" ref="{}:{}"/>"#, address(b.0), address(b.1))).collect();
        match merge_list {
            Some(parent) if kept == 0 => edits.push(xml::remove_element(&parent.range())),
            Some(parent) => {
                for range in &removed {
                    edits.push(xml::remove_element(range));
                }
                if !fragments.is_empty() {
                    edits.push(xml::insert_child(&bytes, &parent.range(), None, &fragments)?);
                }
                edits.push(xml::set_attribute(&bytes, &parent.range(), "count", &kept.to_string())?);
            }
            None => {
                let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
                edits.push(xml::insert_child(&bytes, &root.range(), before, &format!(r#"<mergeCells xmlns="{NS}" count="{kept}">{fragments}</mergeCells>"#))?);
            }
        }
    }
    if let Some(dim) = sheet::child(root, "dimension") {
        let old = dim.attribute("ref").ok_or_else(|| invalid("missing dimension"))?;
        let (a, b) = old.split_once(':').unwrap_or((old, old));
        let (a, b) = (sheet::coordinate(a)?, sheet::coordinate(b)?);
        let range = format!("{}:{}", address((a.0.min(dr1), a.1.min(dc1))), address((b.0.max(dr2), b.1.max(dc2))));
        edits.push(xml::set_attribute(&bytes, &dim.range(), "ref", &range)?);
    }
    pkg.set_part(&part, xml::apply_checked(&bytes, edits)?)?;
    Ok(BTreeSet::from([format!("{}!{}:{}", sheet_index + 1, address((dr1, dc1)), address((dr2, dc2)))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Month and weekday series count calendar days in the workbook's own date system. In a 1904 workbook 43860 is
    /// 2024-01-31 (45322 in the 1900 system), so a month series gives 2024-02-29 and 2024-03-31.
    #[test]
    fn date_series_follow_the_1904_date_system() {
        let fill = |date1904: bool, start: f64, kind: AutoFillKind| -> Vec<f64> {
            let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
            if date1904 {
                let book = String::from_utf8(pkg.part("xl/workbook.xml").unwrap().to_vec()).unwrap();
                let book = if book.contains("<workbookPr") { book.replacen("<workbookPr", r#"<workbookPr date1904="1""#, 1) } else { book.replacen("<sheets>", r#"<workbookPr date1904="1"/><sheets>"#, 1) };
                pkg.set_part("xl/workbook.xml", book.into_bytes()).unwrap();
                assert_eq!(sheet::date_system_offset(&pkg).unwrap(), 1462.0);
            }
            let part = sheet::parts(&pkg).unwrap().remove(0);
            let bytes = sheet::set_cell(&pkg, &part, "A1", 1, 1, &start.to_string()).unwrap();
            pkg.set_part(&part, bytes).unwrap();
            style::format(&mut pkg, &part, style::target("1!A1").unwrap().1, Some("yyyy-mm-dd"), None).unwrap();
            apply(&mut pkg, 0, ((1, 1), (1, 1)), ((1, 1), (3, 1)), kind).unwrap();
            let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
            let value = |r: &str| doc.descendants().find(|n| n.attribute("r") == Some(r)).and_then(|c| sheet::child(c, "v")).and_then(|v| v.text()).unwrap().parse().unwrap();
            vec![value("A2"), value("A3")]
        };
        assert_eq!(fill(false, 45322.0, AutoFillKind::Months), [45351.0, 45382.0]);
        assert_eq!(fill(true, 43860.0, AutoFillKind::Months), [43889.0, 43920.0]);
        // 2024-02-02 is a Friday: the next weekdays are Monday 5 and Tuesday 6 February.
        assert_eq!(fill(false, 45324.0, AutoFillKind::Weekdays), [45327.0, 45328.0]);
        assert_eq!(fill(true, 43862.0, AutoFillKind::Weekdays), [43865.0, 43866.0]);
    }
}
