//! Workbook functions computed here and written into the calculation copy.
//!
//! IronCalc has no AGGREGATE, and it formats DOLLAR with `$`. For every cell that uses one of them, the arguments are
//! evaluated from the model, each call is replaced by its result in the calculation copy, and the model is evaluated
//! again. Results depend on each other (a SUM can read an AGGREGATE cell), so this repeats until nothing changes.
//! A call whose arguments cannot be evaluated makes its cell `#NAME?`. `refresh_calculation` in `sheet.rs` skips a cell
//! whose result is `#NAME?`, so the file's cached value is kept instead of a guessed one.

mod aggregate;
mod decimal;
mod dollar;
mod expr;
pub(crate) mod filterxml;
mod scan;
#[cfg(test)]
mod tests;

use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}};

use expr::{Sheets, Value};
use ironcalc::base::{cell::CellValue, types::CellType, Model};
use scan::{Call, Name};

/// shortcut: chains beyond 256 passes stay incomplete, replace with dependency-directed evaluation for deeper chains.
const MAX_PASSES: usize = 256;
const UNKNOWN: &str = "#NAME?";
// shortcut: stop tracking after 100,000 reads, use a compact dependency graph for larger workbooks.
const MAX_TRACKED_READS: usize = 100_000;

/// Whether this module computes `name` (a function name, with or without the `_xlfn.` prefix).
pub(crate) fn handles(name: &str) -> bool {
    matches!(crate::xlfn::bare(name).to_ascii_uppercase().as_str(), "AGGREGATE" | "DOLLAR" | "FILTERXML" | "BAHTTEXT" | "DBCS" | "PHONETIC"
        | "CUBEKPIMEMBER" | "CUBEMEMBER" | "CUBEMEMBERPROPERTY" | "CUBERANKEDMEMBER" | "CUBESET" | "CUBESETCOUNT" | "CUBEVALUE" | "RTD" | "WEBSERVICE")
}

pub(crate) fn has_calls(formula: &str) -> bool {
    !scan::find(formula).is_empty()
}

/// Recomputes the special cells and reports whether every call was resolved at a fixed point.
pub(crate) fn apply(model: &mut Model<'_>) -> bool {
    apply_in(model, None, None)
}

pub(crate) fn apply_with_names(model: &mut Model<'_>, names: Option<&crate::names::SpecialNames>) -> bool {
    apply_in(model, None, names)
}

pub(crate) fn apply_sheet(model: &mut Model<'_>, sheet: u32) -> bool {
    apply_in(model, Some(sheet), None)
}

fn apply_in(model: &mut Model<'_>, sheet: Option<u32>, names: Option<&crate::names::SpecialNames>) -> bool {
    let (targets, unresolved) = targets(model, sheet, names);
    if targets.is_empty() {
        return !unresolved;
    }
    let extents = extents(model);
    let mut previous: Option<Vec<Vec<Option<Value>>>> = None;
    let mut applied: Vec<Option<String>> = vec![None; targets.len()];
    // A chain can need one pass per special cell; cap the cost of cycles.
    for _ in 0..targets.len().saturating_add(32).min(MAX_PASSES) {
        let values: Vec<Vec<Option<Value>>> = {
            let book = Book::new(&*model, &targets, &extents);
            targets.iter().map(|target| target.evaluate(&book)).collect()
        };
        if previous.as_ref() == Some(&values) {
            let complete = !unresolved && values.iter().flatten().all(|value| value.as_ref().is_some_and(|value| !matches!(value, Value::Error(error) if error == UNKNOWN)));
            if !complete { record_dependencies(model, &targets, &extents); }
            return complete;
        }
        for (index, target) in targets.iter().enumerate() {
            let text = target.rewrite(&values[index]);
            if applied[index].as_deref() != Some(text.as_str()) {
                target.set(model, &text);
                applied[index] = Some(text);
            }
        }
        model.evaluate();
        previous = Some(values);
    }
    let values: Vec<_> = {
        let book = Book::new(&*model, &targets, &extents);
        targets.iter().map(|target| target.evaluate(&book)).collect()
    };
    if previous.as_ref() == Some(&values) {
        let complete = !unresolved && values.iter().flatten().all(|value| value.as_ref().is_some_and(|value| !matches!(value, Value::Error(error) if error == UNKNOWN)));
        if !complete { record_dependencies(model, &targets, &extents); }
        return complete;
    }
    // Keep stable cells visible; none of the computed caches are saved without a fixed point.
    for (index, target) in targets.iter().enumerate() {
        if previous.as_ref().is_some_and(|previous| previous[index] != values[index]) {
            target.set(model, UNKNOWN);
        }
    }
    model.evaluate();
    record_dependencies(model, &targets, &extents);
    false
}

fn record_dependencies(model: &mut Model<'_>, targets: &[Target], extents: &[(i32, i32)]) {
    let (edges, complete) = {
        let mut book = Book::new(model, targets, extents);
        book.reads = Some(RefCell::new(HashSet::new()));
        let mut edges = Vec::new();
        let mut total = 0;
        let mut complete = true;
        for target in targets {
            let reads = book.reads.as_ref().unwrap();
            reads.borrow_mut().clear();
            target.evaluate(&book);
            let values: Vec<_> = reads.borrow().iter().copied().collect();
            total += values.len();
            if book.overflow.get() || total > MAX_TRACKED_READS { complete = false; break; }
            edges.push(((target.sheet, target.row, target.column), values));
        }
        (edges, complete)
    };
    model.set_uncertain_dependencies(edges, complete);
}

/// A formula cell that contains at least one call.
struct Target {
    sheet: u32,
    row: i32,
    column: i32,
    style: i32,
    /// The formula as the file has it, without `=`.
    body: String,
    calls: Vec<Call>,
}

impl Target {
    /// The value of every call, inner calls before the calls that contain them.
    fn evaluate(&self, sheets: &dyn Sheets) -> Vec<Option<Value>> {
        let mut values: Vec<Option<Value>> = vec![None; self.calls.len()];
        let mut order: Vec<usize> = (0..self.calls.len()).collect();
        order.sort_by_key(|&index| self.calls[index].end);
        for index in order {
            let call = &self.calls[index];
            let args: Option<Vec<String>> = call.args.iter().map(|&(from, to)| self.argument(from, to, &values)).collect();
            values[index] = args.and_then(|args| match call.name {
                Name::Aggregate => aggregate::compute(sheets, self.sheet, &args),
                Name::Dollar => dollar::compute(sheets, self.sheet, &args),
            });
        }
        values
    }

    /// The text of an argument, with the inner calls it contains replaced by their results.
    fn argument(&self, from: usize, to: usize, values: &[Option<Value>]) -> Option<String> {
        let mut text = String::new();
        let mut at = from;
        while at < to {
            if let Some(index) = self.calls.iter().position(|call| call.start == at && call.end <= to) {
                text.push_str(&literal(values[index].as_ref()?));
                at = self.calls[index].end;
            } else {
                let ch = self.body[at..].chars().next()?;
                text.push(ch);
                at += ch.len_utf8();
            }
        }
        Some(text)
    }

    /// The formula with every outermost call replaced by its result.
    fn rewrite(&self, values: &[Option<Value>]) -> String {
        if values.iter().any(Option::is_none) {
            return UNKNOWN.to_owned();
        }
        // A cell that is only an AGGREGATE call is a subtotal cell for SUBTOTAL, which skips subtotal cells in its
        // ranges. The rewritten cell keeps that marker as SUBTOTAL(9,value), which evaluates to the same number.
        if let [call] = self.calls.as_slice() {
            let whole = self.body[..call.start].trim().is_empty() && self.body[call.end..].trim().is_empty();
            if whole && matches!(call.name, Name::Aggregate) {
                if let Some(value @ (Value::Number(_) | Value::Error(_))) = &values[0] {
                    return format!("SUBTOTAL(9,{})", literal(value));
                }
            }
        }
        let mut text = String::new();
        let mut at = 0;
        for (index, call) in self.calls.iter().enumerate() {
            let inside_another = self
                .calls
                .iter()
                .enumerate()
                .any(|(other, outer)| other != index && outer.start <= call.start && call.end <= outer.end);
            if inside_another {
                continue;
            }
            let Some(value) = &values[index] else { return UNKNOWN.to_owned() };
            text.push_str(&self.body[at..call.start]);
            text.push_str(&literal(value));
            at = call.end;
        }
        text.push_str(&self.body[at..]);
        text
    }

    fn set(&self, model: &mut Model<'_>, text: &str) {
        let _ = model.set_user_input(self.sheet, self.row, self.column, format!("={text}"));
        if let Ok(sheet) = model.workbook.worksheet_mut(self.sheet) {
            let _ = sheet.set_cell_style(self.row, self.column, self.style);
        }
    }
}

/// Formula text for a value, parsed back by IronCalc.
fn literal(value: &Value) -> String {
    match value {
        Value::Number(n) if n.is_finite() && *n < 0.0 => format!("({n})"),
        Value::Number(n) if n.is_finite() => format!("{n}"),
        Value::Number(_) => "#NUM!".to_owned(),
        Value::Text(text) => format!("\"{}\"", text.replace('"', "\"\"")),
        Value::Bool(true) => "TRUE".to_owned(),
        Value::Bool(false) => "FALSE".to_owned(),
        Value::Error(error) => error.clone(),
        Value::Blank => "0".to_owned(),
    }
}

fn targets(model: &Model<'_>, sheet: Option<u32>, names: Option<&crate::names::SpecialNames>) -> (Vec<Target>, bool) {
    let mut found = Vec::new();
    let mut unresolved = false;
    for pos in model.get_all_cells() {
        if sheet.is_some_and(|sheet| sheet != pos.index) { continue; }
        if model.is_cached_formula(pos.index, pos.row, pos.column) { continue; }
        let Ok(Some(formula)) = model.get_cell_formula(pos.index, pos.row, pos.column) else { continue };
        let body = formula.strip_prefix('=').unwrap_or(&formula);
        let expanded = match names.map(|names| names.expand_cell(body, pos.index, pos.row, pos.column)).transpose() {
            Ok(expanded) => expanded.flatten(),
            Err(_) => { unresolved = true; continue; }
        };
        let body = expanded.as_deref().unwrap_or(body);
        let calls = scan::find(body);
        if calls.is_empty() {
            continue;
        }
        let Ok(style) = model.get_cell_style_index(pos.index, pos.row, pos.column) else { continue };
        found.push(Target { sheet: pos.index, row: pos.row, column: pos.column, style, body: body.to_owned(), calls });
    }
    (found, unresolved)
}

/// Largest used row and column of each sheet.
fn extents(model: &Model<'_>) -> Vec<(i32, i32)> {
    let mut extents = vec![(0, 0); model.get_worksheets_properties().len()];
    for pos in model.get_all_cells() {
        let extent = &mut extents[pos.index as usize];
        extent.0 = extent.0.max(pos.row);
        extent.1 = extent.1.max(pos.column);
    }
    extents
}

/// The workbook as the evaluator reads it. Target cells report their file formula, not the substituted one.
struct Book<'m, 'a> {
    model: &'m Model<'a>,
    names: Vec<String>,
    extents: Vec<(i32, i32)>,
    bodies: HashMap<(u32, i32, i32), String>,
    reads: Option<RefCell<HashSet<(u32, i32, i32)>>>,
    overflow: Cell<bool>,
}

impl<'m, 'a> Book<'m, 'a> {
    fn new(model: &'m Model<'a>, targets: &[Target], extents: &[(i32, i32)]) -> Self {
        Book {
            model,
            names: model.get_worksheets_properties().into_iter().map(|properties| properties.name).collect(),
            extents: extents.to_vec(),
            bodies: targets.iter().map(|target| ((target.sheet, target.row, target.column), target.body.clone())).collect(),
            reads: None,
            overflow: Cell::new(false),
        }
    }

    fn record_read(&self, cell: (u32, i32, i32)) {
        if let Some(reads) = &self.reads {
            let mut reads = reads.borrow_mut();
            if reads.len() < MAX_TRACKED_READS { reads.insert(cell); }
            else if !reads.contains(&cell) { self.overflow.set(true); }
        }
    }
}

impl Sheets for Book<'_, '_> {
    fn sheet_index(&self, name: &str) -> Option<u32> {
        self.names.iter().position(|sheet| sheet.eq_ignore_ascii_case(name)).map(|index| index as u32)
    }

    fn extent(&self, sheet: u32) -> (i32, i32) {
        self.extents.get(sheet as usize).copied().unwrap_or((0, 0))
    }

    fn value(&self, sheet: u32, row: i32, column: i32) -> Option<Value> {
        self.record_read((sheet, row, column));
        Some(match self.model.get_cell_value_by_index(sheet, row, column).ok()? {
            CellValue::Number(n) => Value::Number(n),
            CellValue::Boolean(b) => Value::Bool(b),
            CellValue::String(text) => {
                if self.model.get_cell_type(sheet, row, column).ok()? == CellType::ErrorValue {
                    Value::Error(text)
                } else {
                    Value::Text(text)
                }
            }
            CellValue::None => Value::Blank,
        })
    }

    fn formula(&self, sheet: u32, row: i32, column: i32) -> Option<String> {
        self.record_read((sheet, row, column));
        if let Some(body) = self.bodies.get(&(sheet, row, column)) {
            return Some(body.clone());
        }
        let formula = self.model.get_cell_formula(sheet, row, column).ok()??;
        Some(formula.strip_prefix('=').unwrap_or(&formula).to_owned())
    }

    fn row_hidden(&self, sheet: u32, row: i32) -> bool {
        self.model.is_row_hidden(sheet, row).unwrap_or(false)
    }
}
