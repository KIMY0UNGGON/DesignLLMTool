use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Axis { Row, Column }
#[derive(Clone, Copy, Debug)]
pub(super) struct Change<'a> { pub sheet: &'a str, pub axis: Axis, pub at: u32, pub count: u32, pub insert: bool, pub table_data: &'a [(u32, u32, u32)] }

impl Change<'_> {
    pub fn limit(self) -> u32 { match self.axis { Axis::Row => 1_048_576, Axis::Column => 16_384 } }
    pub fn validate(self) -> DltResult<()> {
        if self.count == 0 || self.at >= self.limit() || self.count > self.limit() - self.at {
            return Err(invalid("row or column band is outside the worksheet"));
        }
        Ok(())
    }
    // Zero-based inclusive interval. None means the entire interval was deleted.
    pub fn interval(self, lo: u32, hi: u32) -> DltResult<Option<(u32, u32)>> {
        if lo > hi || hi >= self.limit() { return Err(invalid("invalid worksheet interval")); }
        let (a, b) = if self.insert {
            let a = if lo >= self.at { lo + self.count } else { lo };
            let b = if hi >= self.at { hi + self.count } else { hi };
            (a, b)
        } else {
            let end = self.at + self.count;
            if lo >= self.at && hi < end { return Ok(None); }
            let a = if lo >= end { lo - self.count } else if lo >= self.at { self.at } else { lo };
            let b = if hi >= end { hi - self.count } else if hi >= self.at { self.at - 1 } else { hi };
            (a, b)
        };
        if b >= self.limit() { return Err(DltError::unsupported("insertion would move a reference outside the worksheet")); }
        Ok(Some((a, b)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Cell, Row, Column }
#[derive(Clone, Debug)]
struct Ref { kind: Kind, row: u32, col: u32, row_abs: bool, col_abs: bool }

fn reference(s: &str, start: usize) -> Option<(usize, Ref)> {
    let bytes = s.as_bytes(); let mut i = start;
    let col_abs = bytes.get(i) == Some(&b'$'); if col_abs { i += 1; }
    let letters = i;
    while bytes.get(i).is_some_and(u8::is_ascii_alphabetic) { i += 1; }
    let end_letters = i;
    let row_abs = if end_letters > letters && bytes.get(i) == Some(&b'$') { i += 1; true } else { false };
    let digits = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
    let has_col = end_letters > letters;
    let has_row = i > digits;
    if !has_col && !has_row { return None; }
    if !has_col && col_abs { // $3: whole-row absolute reference
        return reference_row(s, start);
    }
    if row_abs && !has_row { return None; }
    let col = if has_col {
        if end_letters - letters > 3 { return None; }
        let mut n = 0u32;
        for b in bytes[letters..end_letters].iter() { n = n * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32; }
        if n > 16_384 { return None; } n - 1
    } else { 0 };
    let row = if has_row {
        let text = &s[digits..i];
        if text.starts_with('0') { return None; }
        let n: u32 = text.parse().ok()?; if n == 0 || n > 1_048_576 { return None; } n - 1
    } else { 0 };
    Some((i, Ref { kind: if has_col && has_row { Kind::Cell } else if has_col { Kind::Column } else { Kind::Row }, row, col, row_abs, col_abs }))
}
pub(super) fn single_cell(s: &str) -> Option<(i32, i32)> {
    let (end, r) = reference(s, 0)?;
    (end == s.len() && r.kind == Kind::Cell).then_some((r.row as i32 + 1, r.col as i32 + 1))
}

fn reference_row(s: &str, start: usize) -> Option<(usize, Ref)> {
    let (end, mut r) = reference(s, start + 1)?;
    if r.kind != Kind::Row { return None; }
    r.row_abs = true; Some((end, r))
}
fn render(r: &Ref) -> String {
    let mut out = String::new();
    if r.kind != Kind::Row {
        if r.col_abs { out.push('$'); }
        out.push_str(&number_to_column((r.col + 1) as i32).unwrap());
    }
    if r.kind != Kind::Column {
        if r.row_abs { out.push('$'); }
        out.push_str(&(r.row + 1).to_string());
    }
    out
}
pub(super) fn qualifier(s: &str, start: usize) -> Option<(usize, Vec<String>)> {
    fn part(s: &str, start: usize) -> Option<(usize, String)> {
        let mut i = start; let mut result = String::new();
        if s[i..].starts_with('\'') {
            i += 1;
            while i < s.len() {
                let c = s[i..].chars().next()?; i += c.len_utf8();
                if c == '\'' {
                    if s[i..].starts_with('\'') { result.push('\''); i += 1; }
                    else { return Some((i, result)); }
                } else { result.push(c); }
            }
            None
        } else {
            while i < s.len() {
                let c = s[i..].chars().next()?;
                if !(c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')) { break; }
                result.push(c); i += c.len_utf8();
            }
            (!result.is_empty()).then_some((i, result))
        }
    }
    let (mut i, name) = part(s, start)?;
    let mut names: Vec<String> = name.split(':').map(str::to_owned).collect();
    if s[i..].starts_with(':') {
        let (end, name) = part(s, i + 1)?; names.push(name); i = end;
    }
    if names.len() > 2 || names.iter().any(|n| n.contains(['[', ']'])) || !s[i..].starts_with('!') { return None; }
    Some((i + 1, names))
}
/// Arguments of a single call whose inputs are literals or references.
pub(super) fn simple_args(text: &str) -> Option<(&str, Vec<&str>)> {
    let (name, rest) = text.split_once('(')?;
    let rest = rest.strip_suffix(')')?;
    let mut args = Vec::new();
    let mut start = 0;
    let mut quote = None;
    for (i, ch) in rest.char_indices() {
        if let Some(q) = quote {
            if q == ch { quote = None; }
        } else if matches!(ch, '"' | '\'') {
            quote = Some(ch);
        } else if ch == ',' {
            args.push(rest[start..i].trim());
            start = i + 1;
        } else if matches!(ch, '(' | ')' | '{' | '}') {
            return None;
        }
    }
    if quote.is_some() { return None; }
    args.push(rest[start..].trim());
    Some((name, args))
}

pub(super) fn literal(arg: &str) -> Option<String> {
    let inner = arg.strip_prefix('"')?.strip_suffix('"')?;
    if inner.replace("\"\"", "").contains('"') { return None; }
    Some(inner.replace("\"\"", "\""))
}

/// A simple VLOOKUP with a cell key, a table reference and no nested arguments.
pub(super) fn lookup_args(text: &str) -> Option<(&str, &str, &str)> {
    if !text.get(..8)?.eq_ignore_ascii_case("VLOOKUP(") { return None; }
    let (key, rest) = text[8..].strip_suffix(')')?.split_once(',')?;
    super::sheet::coordinate(&key.trim().replace('$', "").to_ascii_uppercase()).ok()?;
    let (table, options) = rest.split_once(',')?;
    if table.contains(['"', '(', ')']) || options.contains(['(', ')']) { return None; }
    Some((key, table.trim(), options))
}

/// Expand a single 3-D argument in the calculation copy. Relative names depend on the caller's position.
pub(super) fn span_aggregate(formula: &str, sheets: &[String], defined: &[super::names::DefinedName]) -> Option<String> {
    let (function, arg) = formula.split_once('(')?;
    if !["SUM", "COUNT", "COUNTA", "AVERAGE", "MIN", "MAX", "PRODUCT", "STDEV", "STDEVP", "VAR", "VARP"]
        .iter().any(|f| function.eq_ignore_ascii_case(f)) { return None; }
    let arg = arg.strip_suffix(')')?;
    let named = !arg.contains('!');
    let arg = if named {
        let mut matches = defined.iter().filter(|n| n.name.eq_ignore_ascii_case(arg));
        let name = matches.next()?;
        if name.scope.is_some() || matches.next().is_some() { return None; }
        &name.refers_to
    } else { arg };
    let (end, names) = qualifier(arg, 0)?;
    let [first, last] = names.as_slice() else { return None };
    let range = &arg[end..];
    let (stop, start_cell) = reference(range, 0)?;
    let end_cell = if stop == range.len() {
        start_cell.clone()
    } else {
        let tail = range[stop..].strip_prefix(':')?;
        let (stop, cell) = reference(tail, 0)?;
        if stop != tail.len() { return None; }
        cell
    };
    if start_cell.kind != Kind::Cell || end_cell.kind != Kind::Cell { return None; }
    if named && !(start_cell.row_abs && start_cell.col_abs && end_cell.row_abs && end_cell.col_abs) { return None; }
    let rows = i64::from(start_cell.row.abs_diff(end_cell.row) + 1);
    let cols = i64::from(start_cell.col.abs_diff(end_cell.col) + 1);
    let index = |name: &str| sheets.iter().position(|s| s.to_lowercase() == name.to_lowercase());
    let (a, b) = (index(first)?, index(last)?);
    let span = &sheets[a.min(b)..=a.max(b)];
    if span.len() > 255 || rows * cols * span.len() as i64 > 1_000_000 {
        return None;
    }
    if arg[..end].contains("':'") { return Some("#NAME?".into()); }
    let args = span.iter().map(|name| format!("{}!{range}", super::tabs::quoted(name))).collect::<Vec<_>>();
    Some(format!("{function}({})", args.join(",")))
}

fn ident(c: char) -> bool { c.is_alphanumeric() || matches!(c, '_' | '.' | '\\') }

/// Rewrite references without changing quoted strings, names, table references or external links.
pub(super) fn rewrite(formula: &str, formula_sheet: Option<&str>, sheets: &[String], change: Change<'_>) -> DltResult<String> {
    transform(formula, formula_sheet, sheets, change, None, None, None)
}

/// Rewrites the references of `formula` for a cell insert or delete block on sheet `target`.
pub(super) fn rewrite_band(formula: &str, formula_sheet: Option<&str>, sheets: &[String], target: &str, band: &super::cellband::Band) -> DltResult<String> {
    let dummy = Change { sheet: target, axis: Axis::Row, at: 0, count: 1, insert: true, table_data: &[] };
    transform(formula, formula_sheet, sheets, dummy, None, None, Some(band))
}

pub(super) fn translate(formula: &str, row: i64, col: i64) -> DltResult<String> {
    let dummy = Change { sheet: "", axis: Axis::Row, at: 0, count: 1, insert: true, table_data: &[] };
    transform(formula, None, &[], dummy, Some((row, col)), None, None)
}

type Bounds = ((u32, u32), (u32, u32));

pub(super) fn move_references(formula: &str, formula_sheet: Option<&str>, sheets: &[String], sheet: &str, bounds: Bounds, offset: (i64, i64)) -> DltResult<String> {
    let dummy = Change { sheet, axis: Axis::Row, at: 0, count: 1, insert: true, table_data: &[] };
    transform(formula, formula_sheet, sheets, dummy, None, Some((bounds, offset)), None)
}

fn translated(r: &mut Ref, row: i64, col: i64) -> bool {
    let apply = |value: &mut u32, delta: i64, limit: i64| {
        let next = i64::from(*value) + delta;
        if !(0..limit).contains(&next) { return false; }
        *value = next as u32; true
    };
    (r.kind == Kind::Column || r.row_abs || apply(&mut r.row, row, 1_048_576))
        && (r.kind == Kind::Row || r.col_abs || apply(&mut r.col, col, 16_384))
}

// Normalize a cut along a single axis to a forward move, then mirror the result for an upward or leftward cut.
fn moved_interval(lo: u32, hi: u32, start: u32, end: u32, delta: i64) -> (u32, u32) {
    let (lo, hi, start, end, d) = if delta < 0 {
        (-(hi as i64), -(lo as i64), -(end as i64), -(start as i64), -delta)
    } else { (lo as i64, hi as i64, start as i64, end as i64, delta) };
    let (dest, last) = (start + d, end + d);
    let (a, b) = if lo < start && (start..=end).contains(&hi) {
        (lo, hi + d)
    } else if (start..=end).contains(&lo) && hi >= dest {
        ((lo + d).min(end + 1), hi.max(last))
    } else if lo < dest && (dest..last).contains(&hi) {
        (lo, dest - 1)
    } else if dest <= end && lo > end && lo <= last && hi > last {
        (last + 1, hi)
    } else { (lo, hi) };
    if delta < 0 { ((-b) as u32, (-a) as u32) } else { (a as u32, b as u32) }
}

fn transform(formula: &str, formula_sheet: Option<&str>, sheets: &[String], change: Change<'_>, translation: Option<(i64, i64)>, moved: Option<(Bounds, (i64, i64))>, band: Option<&super::cellband::Band>) -> DltResult<String> {
    change.validate()?;
    let mut out = String::new(); let mut i = 0;
    while i < formula.len() {
        let c = formula[i..].chars().next().unwrap();
        if c == '"' {
            let start = i; i += 1;
            while i < formula.len() {
                let ch = formula[i..].chars().next().unwrap(); i += ch.len_utf8();
                if ch == '"' { if formula[i..].starts_with('"') { i += 1; } else { break; } }
            }
            out.push_str(&formula[start..i]); continue;
        }
        if c == '\'' {
            let mut end = i + 1;
            while end < formula.len() {
                let ch = formula[end..].chars().next().unwrap(); end += ch.len_utf8();
                if ch == '\'' {
                    if formula[end..].starts_with('\'') { end += 1; } else { break; }
                }
            }
            if formula[i..end].contains('[') && formula[end..].starts_with('!') {
                end += 1;
                let ref_start = end;
                if let Some((next, _)) = reference(formula, end) {
                    end = next;
                    if formula[end..].starts_with(':') { if let Some((next, _)) = reference(formula, end + 1) { end = next; } }
                }
                if let Some((row, col)) = translation {
                    out.push_str(&formula[i..ref_start]);
                    out.push_str(&translate(&formula[ref_start..end], row, col)?);
                } else { out.push_str(&formula[i..end]); }
                i = end; continue;
            }
        }
        if c == '[' {
            let start = i; let mut depth = 0;
            while i < formula.len() {
                let ch = formula[i..].chars().next().unwrap(); i += ch.len_utf8();
                if ch == '[' { depth += 1; } else if ch == ']' { depth -= 1; if depth == 0 { break; } }
            }
            // An external workbook qualifier includes the following sheet name and !.
            if let Some((end, _)) = qualifier(formula, i) { i = end; }
            out.push_str(&formula[start..i]);
            // External references must not be treated as unqualified references.
            if formula[start..i].contains('!') {
                if let Some((end, _)) = reference(formula, i) {
                    let ref_start = i;
                    i = end;
                    if formula[i..].starts_with(':') { if let Some((end, _)) = reference(formula, i + 1) { i = end; } }
                    if let Some((row, col)) = translation { out.push_str(&translate(&formula[ref_start..i], row, col)?); }
                    else { out.push_str(&formula[out_external_start(formula, start, i)..i]); }
                }
            }
            continue;
        }
        let previous = formula[..i].chars().next_back();
        if previous.is_some_and(ident) { out.push(c); i += c.len_utf8(); continue; }
        let (ref_start, targets, prefix_names) = if let Some((end, names)) = qualifier(formula, i) {
            let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
            let target = if names.len() == 1 { same(&names[0], change.sheet) } else {
                let pos = |n: &str| sheets.iter().position(|s| same(s, n));
                match (pos(&names[0]), pos(&names[1]), pos(change.sheet)) {
                    (Some(a), Some(b), Some(x)) => (a.min(b)..=a.max(b)).contains(&x), _ => false,
                }
            };
            (end, target, Some(names))
        } else { (i, formula_sheet.is_some_and(|s| s.to_lowercase() == change.sheet.to_lowercase()), None) };
        if let Some((mut end, mut first)) = reference(formula, ref_start) {
            let mut second = None;
            let mut second_prefix = "";
            if formula[end..].starts_with(':') {
                let start = end + 1;
                let second_start = if let Some((next, names)) = qualifier(formula, start) {
                    let same = match &prefix_names {
                        Some(first_names) => first_names.len() == names.len() && first_names.iter().zip(&names).all(|(a,b)| a.to_lowercase() == b.to_lowercase()),
                        None => names.len() == 1 && formula_sheet.is_some_and(|s| s.to_lowercase() == names[0].to_lowercase()),
                    };
                    if !same { return Err(DltError::unsupported("range endpoints on different sheets are not supported")); }
                    second_prefix = &formula[start..next]; next
                } else { start };
                if let Some((e, r)) = reference(formula, second_start) { if r.kind == first.kind { end = e; second = Some(r); } }
            }
            let next = formula[end..].chars().next();
            let valid = (first.kind == Kind::Cell || second.is_some()) && !next.is_some_and(|ch| ident(ch) || ch == '[' || ch == '!') && !formula[end..].trim_start().starts_with('(');
            if valid {
                if let Some((row, col)) = translation {
                    out.push_str(&formula[i..ref_start]);
                    if translated(&mut first, row, col) { out.push_str(&render(&first)); } else { out.push_str("#REF!"); }
                    if let Some(mut r) = second {
                        out.push(':'); out.push_str(second_prefix);
                        if translated(&mut r, row, col) { out.push_str(&render(&r)); } else { out.push_str("#REF!"); }
                    }
                } else if let Some((bounds, (row, col))) = moved {
                    if targets && first.kind == Kind::Cell {
                        let last = second.as_ref().unwrap_or(&first);
                        let (top, bottom) = (first.row.min(last.row), first.row.max(last.row));
                        let (left, right) = (first.col.min(last.col), first.col.max(last.col));
                        let contained = top >= bounds.0.0 && bottom <= bounds.1.0 && left >= bounds.0.1 && right <= bounds.1.1;
                        let overwritten = i64::from(top) >= i64::from(bounds.0.0) + row && i64::from(bottom) <= i64::from(bounds.1.0) + row
                            && i64::from(left) >= i64::from(bounds.0.1) + col && i64::from(right) <= i64::from(bounds.1.1) + col;
                        let intersects = top <= bounds.1.0 && bottom >= bounds.0.0 && left <= bounds.1.1 && right >= bounds.0.1;
                        if prefix_names.as_ref().is_some_and(|v| v.len() > 1) {
                            if contained || overwritten { return Err(DltError::unsupported("moving a 3-D reference is not supported")); }
                            out.push_str(&formula[i..end]);
                            i = end;
                            continue;
                        }
                        if contained {
                            let shift = |r: &mut Ref| {
                                let (ra, ca) = (r.row_abs, r.col_abs);
                                r.row_abs = false; r.col_abs = false;
                                let valid = translated(r, row, col);
                                r.row_abs = ra; r.col_abs = ca;
                                valid
                            };
                            if !shift(&mut first) || second.as_mut().is_some_and(|r| !shift(r)) {
                                return Err(DltError::unsupported("move would place a reference outside the worksheet"));
                            }
                            out.push_str(&formula[i..ref_start]); out.push_str(&render(&first));
                            if let Some(r) = second { out.push(':'); out.push_str(second_prefix); out.push_str(&render(&r)); }
                        } else if overwritten && !intersects {
                            out.push_str(&formula[i..ref_start]);
                            out.push_str("#REF!");
                        } else if let Some(mut last) = second {
                            let set = |a: &mut u32, b: &mut u32, (lo, hi)| {
                                (*a, *b) = if *a <= *b { (lo, hi) } else { (hi, lo) };
                            };
                            if col == 0 && left >= bounds.0.1 && right <= bounds.1.1 {
                                set(&mut first.row, &mut last.row, moved_interval(top, bottom, bounds.0.0, bounds.1.0, row));
                            } else if row == 0 && top >= bounds.0.0 && bottom <= bounds.1.0 {
                                set(&mut first.col, &mut last.col, moved_interval(left, right, bounds.0.1, bounds.1.1, col));
                            }
                            out.push_str(&formula[i..ref_start]); out.push_str(&render(&first));
                            out.push(':'); out.push_str(second_prefix); out.push_str(&render(&last));
                        } else { out.push_str(&formula[i..end]); }
                    } else { out.push_str(&formula[i..end]); }
                } else if let Some(band) = band {
                    if targets && first.kind == Kind::Cell && second.as_ref().is_none_or(|r| r.kind == Kind::Cell) {
                        let mapped = match &second {
                            None => band.point(first.row, first.col).map(|p| (p, None)),
                            Some(last) => band.rect((first.row.min(last.row), first.col.min(last.col), first.row.max(last.row), first.col.max(last.col)))?
                                .map(|(t, l, b, r)| ((t, l), Some((b, r)))),
                        };
                        out.push_str(&formula[i..ref_start]);
                        match mapped {
                            Some(((row, col), far)) => {
                                first.row = row; first.col = col;
                                out.push_str(&render(&first));
                                if let (Some(mut last), Some((row, col))) = (second.clone(), far) {
                                    last.row = row; last.col = col;
                                    out.push(':'); out.push_str(second_prefix); out.push_str(&render(&last));
                                }
                            }
                            None => out.push_str("#REF!"),
                        }
                    } else { out.push_str(&formula[i..end]); }
                } else if targets && prefix_names.as_ref().is_none_or(|names| names.len() == 1) {
                    // A single-sheet edit cannot move the common address of a 3-D reference.
                    let axis_present = first.kind == Kind::Cell || matches!((first.kind, change.axis), (Kind::Row, Axis::Row) | (Kind::Column, Axis::Column));
                    if axis_present {
                        let value = |r: &Ref| if change.axis == Axis::Row { r.row } else { r.col };
                        let a = value(&first); let b = second.as_ref().map(&value).unwrap_or(a);
                        let reverse = a > b;
                        if let Some((mut lo, hi)) = change.interval(a.min(b), a.max(b))? {
                            // Only a range covering all data rows within the table grows at its leading edge.
                            if a.min(b) == change.at && first.kind == Kind::Cell && second.as_ref().is_some_and(|last| {
                                change.table_data.iter().any(|&(bottom, left, right)| {
                                    bottom == a.max(b) && first.col.min(last.col) >= left && first.col.max(last.col) <= right
                                })
                            }) {
                                lo = change.at;
                            }
                            let (a, b) = if reverse { (hi, lo) } else { (lo, hi) };
                            let set = |r: &mut Ref, v| if change.axis == Axis::Row { r.row = v } else { r.col = v };
                            set(&mut first, a); if let Some(r) = &mut second { set(r, b); }
                            out.push_str(&formula[i..ref_start]); out.push_str(&render(&first));
                            if let Some(r) = second { out.push(':'); out.push_str(second_prefix); out.push_str(&render(&r)); }
                        } else { out.push_str(&formula[i..ref_start]); out.push_str("#REF!"); }
                    } else { out.push_str(&formula[i..end]); }
                } else { out.push_str(&formula[i..end]); }
                i = end; continue;
            }
        }
        // Preserve a qualifier even when the following token is not a supported reference.
        if ref_start != i { out.push_str(&formula[i..ref_start]); i = ref_start; continue; }
        out.push(c); i += c.len_utf8();
    }
    Ok(out)
}
fn out_external_start(formula: &str, start: usize, end: usize) -> usize {
    formula[start..end].find('!').map(|n| start + n + 1).unwrap_or(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_formulas_shift_only_relative_references() {
        assert_eq!(crate::translate_formula("=A1+$B2+C$3+$D$4+\"A1\"", 2, 3).unwrap(), "=D3+$B4+F$3+$D$4+\"A1\"");
        assert_eq!(crate::translate_formula("=A1+$B$2", -1, -1).unwrap(), "=#REF!+$B$2");
    }
    #[test]
    fn moved_references_follow_cells_including_absolute_references() {
        let sheets = ["Sheet1".to_string(), "Other".to_string()];
        let bounds = ((0, 0), (1, 1));
        let run = |formula, sheet| move_references(formula, Some(sheet), &sheets, "Sheet1", bounds, (2, 3));
        assert_eq!(run("$A$1+B2+\"A1\"+Other!A1", "Sheet1").unwrap(), "$D$3+E4+\"A1\"+Other!A1");
        assert_eq!(run("Sheet1!A1+A1", "Other").unwrap(), "Sheet1!D3+A1");
        assert_eq!(run("SUM(A1:B2)", "Sheet1").unwrap(), "SUM(D3:E4)");
        assert_eq!(run("SUM(A1:C3)", "Sheet1").unwrap(), "SUM(A1:C3)");
    }
    #[test]
    fn insertion_at_table_start_expands_only_full_data_ranges() {
        let change = Change { sheet: "Main", axis: Axis::Row, at: 1, count: 1, insert: true, table_data: &[(4, 0, 2)] };
        let sheets = ["Main".to_owned()];
        for (before, after) in [
            ("B2:B5", "B2:B6"), ("$B$2:$B$5", "$B$2:$B$6"), ("B2:C5", "B2:C6"),
            ("B2:B4", "B3:B5"), ("B2:B6", "B3:B7"), ("B2:D5", "B3:D6"), ("B2", "B3"),
        ] {
            assert_eq!(rewrite(before, Some("Main"), &sheets, change).unwrap(), after);
        }
    }

    #[test]
    fn rewrites_formula_tokens_and_ranges() {
        let sheets = ["Sheet1", "데이터", "Sheet3", "Other"].map(str::to_string);
        let rows = Change { sheet: "데이터", axis: Axis::Row, at: 2, count: 2, insert: true, table_data: &[] };
        let cases = [
            ("A1", "A1"), ("A3", "A5"), ("$A3", "$A5"), ("A$3", "A$5"), ("$A$3", "$A$5"),
            ("A2:A4", "A2:A6"), ("A3:A4", "A5:A6"), ("A1:A2", "A1:A2"),
            ("3:5", "5:7"), ("$2:$5", "$2:$7"), ("B:D", "B:D"),
            ("SUM(A1,A3)", "SUM(A1,A5)"), ("\"A3\"&A3", "\"A3\"&A5"),
            ("\"A3\"\"A3\"&A3", "\"A3\"\"A3\"&A5"),
            ("'데이터'!A3", "'데이터'!A5"), ("Sheet1!A3", "Sheet1!A3"),
            ("Sheet1:Sheet3!A3", "Sheet1:Sheet3!A3"), ("'Sheet1:Sheet3'!A3", "'Sheet1:Sheet3'!A3"),
            ("Sheet3:Other!A3", "Sheet3:Other!A3"),
            ("LOG10(A3)", "LOG10(A5)"), ("A3_name+A3", "A3_name+A5"),
            ("Table1[A3]+A3", "Table1[A3]+A5"), ("Table1[[#Headers],[A3]]+A3", "Table1[[#Headers],[A3]]+A5"),
            ("[Book.xlsx]Sheet1!A3+A3", "[Book.xlsx]Sheet1!A3+A5"),
            ("'[Book.xlsx]Sheet1'!A3+A3", "'[Book.xlsx]Sheet1'!A3+A5"),
            ("'데이터'!A2:'데이터'!A4", "'데이터'!A2:'데이터'!A6"),
            ("A5:A2", "A7:A2"), ("SUM(1,2,3)", "SUM(1,2,3)"),
        ];
        for (input, expected) in cases { assert_eq!(rewrite(input, Some("데이터"), &sheets, rows).unwrap(), expected, "{input}"); }
        assert_eq!(rewrite("A3+'데이터'!A3", Some("Other"), &sheets, rows).unwrap(), "A3+'데이터'!A5");
        let cols = Change { axis: Axis::Column, at: 1, count: 2, ..rows };
        for (input, expected) in [("A1", "A1"), ("B2", "D2"), ("$B$2", "$D$2"), ("A:C", "A:E"), ("B:D", "D:F"), ("1:4", "1:4"), ("A1:C3", "A1:E3")] {
            assert_eq!(rewrite(input,Some("데이터"),&sheets,cols).unwrap(),expected,"{input}");
        }
        let delete = Change { at: 1, count: 5, insert: false, ..rows };
        for (input,expected) in [("SUM(B2:B6)","SUM(#REF!)"),("B2","#REF!"),("A1:A3","A1:A1"),("A4:A8","A2:A3"),("A1:A9","A1:A4"),("A7","A2"),("2:6","#REF!"),("'데이터'!B2","'데이터'!#REF!"),("'데이터'!B2:'데이터'!B6","'데이터'!#REF!")] {
            assert_eq!(rewrite(input,Some("데이터"),&sheets,delete).unwrap(),expected,"{input}");
        }
        assert!(rewrite("A1048576",Some("데이터"),&sheets,rows).is_err());
        assert!(rewrite("XFD1",Some("데이터"),&sheets,cols).is_err());
    }
}
