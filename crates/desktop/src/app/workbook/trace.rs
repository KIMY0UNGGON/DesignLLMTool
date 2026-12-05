//! Trace arrows of a worksheet (X5-D): 참조되는 셀 추적, 참조하는 셀 추적 and the arrow removals. Each click adds one level, as
//! Excel draws it: the precedents of the active cell, then the precedents of those, and so on (the dependents the same way).
//! The references come from the formula text. A reference to another worksheet is not drawn, since an arrow cannot cross sheets.

use super::*;
use designllm_contracts::{WorkbookCell, Worksheet, WORKBOOK_NAMES_KEY};
use std::collections::BTreeSet;

/// A cell as (row, column), both one-based.
pub(in crate::app) type Cell = (u32, u32);

/// One arrow on a worksheet, from the referenced cell `from` to the formula cell `to` (precedent arrows), or from a referenced
/// cell `from` to a dependent formula cell `to` (dependent arrows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Arrow {
    pub(in crate::app) sheet: usize,
    pub(in crate::app) from: Cell,
    pub(in crate::app) to: Cell,
}

/// A defined name, as far as the references of a formula need it. `scope` is the sheet index, `None` for the workbook.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct NameRef {
    pub(in crate::app) name: String,
    pub(in crate::app) scope: Option<usize>,
    pub(in crate::app) refers_to: String,
}

/// The arrows of the open workbook, and for each direction the origin cell and the cells whose next level is still to trace.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct TraceState {
    precedents: Vec<Arrow>,
    dependents: Vec<Arrow>,
    precedent_origin: Option<(usize, Cell)>,
    precedent_level: BTreeSet<(usize, Cell)>,
    dependent_origin: Option<(usize, Cell)>,
    dependent_level: BTreeSet<(usize, Cell)>,
}

/// Most cells one trace adds for the references of one formula. A larger range draws only its first cells.
const MAX_REFERENCED: usize = 2000;

impl TraceState {
    /// The arrows on a worksheet, precedent arrows first.
    pub(in crate::app) fn arrows_on(&self, sheet: usize) -> impl Iterator<Item = &Arrow> {
        self.precedents.iter().chain(self.dependents.iter()).filter(move |a| a.sheet == sheet)
    }

    /// Adds the next level of precedents. A new origin (another active cell than the last trace) starts again from `active`.
    pub(in crate::app) fn trace_precedents(&mut self, active: (usize, Cell), sheets: &[Worksheet], names: &[NameRef]) {
        if self.precedent_origin != Some(active) {
            self.precedent_origin = Some(active);
            self.precedent_level = BTreeSet::from([active]);
        }
        let mut next = BTreeSet::new();
        for (sheet, cell) in std::mem::take(&mut self.precedent_level) {
            let Some(formula) = formula_at(sheets, sheet, cell) else { continue };
            for (target_sheet, target) in referenced_cells(&formula, sheet, sheets, names) {
                if target_sheet != sheet {
                    continue;
                }
                let arrow = Arrow { sheet, from: target, to: cell };
                if !self.precedents.contains(&arrow) {
                    self.precedents.push(arrow);
                }
                next.insert((sheet, target));
            }
        }
        self.precedent_level = next;
    }

    /// Adds the next level of dependents. A new origin (another active cell than the last trace) starts again from `active`.
    pub(in crate::app) fn trace_dependents(&mut self, active: (usize, Cell), sheets: &[Worksheet], names: &[NameRef]) {
        if self.dependent_origin != Some(active) {
            self.dependent_origin = Some(active);
            self.dependent_level = BTreeSet::from([active]);
        }
        let mut next = BTreeSet::new();
        for (sheet, cell) in std::mem::take(&mut self.dependent_level) {
            for (dependent_sheet, dependent) in dependents_of(sheet, cell, sheets, names) {
                if dependent_sheet != sheet {
                    continue;
                }
                let arrow = Arrow { sheet, from: cell, to: dependent };
                if !self.dependents.contains(&arrow) {
                    self.dependents.push(arrow);
                }
                next.insert((sheet, dependent));
            }
        }
        self.dependent_level = next;
    }

    /// 참조되는 셀 연결선 제거.
    pub(in crate::app) fn remove_precedents(&mut self) {
        self.precedents.clear();
        self.precedent_origin = None;
        self.precedent_level.clear();
    }

    /// 참조하는 셀 연결선 제거.
    pub(in crate::app) fn remove_dependents(&mut self) {
        self.dependents.clear();
        self.dependent_origin = None;
        self.dependent_level.clear();
    }

    /// 모든 연결선 제거.
    pub(in crate::app) fn remove_all(&mut self) {
        self.remove_precedents();
        self.remove_dependents();
    }
}

/// The formula of a cell (its input, when it starts with `=`).
fn formula_at(sheets: &[Worksheet], sheet: usize, (row, col): Cell) -> Option<String> {
    let cell: &WorkbookCell = sheets.get(sheet)?.cells.get(&a1(row, col))?;
    cell.input.starts_with('=').then(|| cell.input.clone())
}

/// The formula cells of every sheet that refer to the cell `(sheet, cell)`, as (sheet, cell).
fn dependents_of(sheet: usize, cell: Cell, sheets: &[Worksheet], names: &[NameRef]) -> Vec<(usize, Cell)> {
    let mut found = Vec::new();
    for (index, ws) in sheets.iter().enumerate() {
        for (key, entry) in &ws.cells {
            if !entry.input.starts_with('=') {
                continue;
            }
            let Some(at) = parse_a1(key) else { continue };
            if referenced_cells(&entry.input, index, sheets, names).contains(&(sheet, cell)) {
                found.push((index, at));
            }
        }
    }
    found
}

/// The A1 address of a one-based cell.
pub(super) fn a1(row: u32, col: u32) -> String {
    format!("{}{row}", column_name(col))
}

/// Reads an A1 address (with optional `$`) as a one-based cell.
pub(super) fn parse_a1(text: &str) -> Option<Cell> {
    let text = text.replace('$', "");
    let split = text.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = text.split_at(split);
    if letters.is_empty() || letters.len() > 3 || !letters.chars().all(|c| c.is_ascii_alphabetic()) || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = letters.to_ascii_uppercase().bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1));
    let row: u32 = digits.parse().ok()?;
    if !(1..=16_384).contains(&col) || !(1..=1_048_576).contains(&row) {
        return None;
    }
    Some((row, col))
}

/// One token of a formula. Operators and punctuation other than `!`, `:` and `(` are `Other`.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Quoted(String),
    Number,
    Bang,
    Colon,
    Open,
    Other,
}

fn tokenize(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '"' {
            // A string literal; a doubled quote stays inside it.
            i += 1;
            while i < chars.len() {
                if chars[i] == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            out.push(Token::Other);
        } else if c == '\'' {
            // A quoted sheet name; a doubled quote is one quote.
            let mut name = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        name.push('\'');
                        i += 2;
                        continue;
                    }
                    break;
                }
                name.push(chars[i]);
                i += 1;
            }
            i += 1;
            out.push(Token::Quoted(name));
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            out.push(Token::Number);
        } else if c.is_alphabetic() || matches!(c, '_' | '\\' | '$') {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.' | '\\' | '$')) {
                i += 1;
            }
            out.push(Token::Word(chars[start..i].iter().collect()));
        } else {
            out.push(match c {
                '!' => Token::Bang,
                ':' => Token::Colon,
                '(' => Token::Open,
                _ => Token::Other,
            });
            i += 1;
        }
    }
    out
}

/// The sheet index of a sheet name (case-insensitive for ASCII).
fn sheet_index(name: &str, sheets: &[Worksheet]) -> Option<usize> {
    sheets.iter().position(|ws| ws.name.eq_ignore_ascii_case(name))
}

/// The cells a formula refers to, as (sheet index, cell). `sheet` is the sheet the formula is on. A range counts each of its
/// cells (up to `MAX_REFERENCED`), and a defined name counts the cells it refers to.
fn referenced_cells(formula: &str, sheet: usize, sheets: &[Worksheet], names: &[NameRef]) -> Vec<(usize, Cell)> {
    let mut out = Vec::new();
    collect(formula.strip_prefix('=').unwrap_or(formula), sheet, sheets, names, 0, &mut out);
    out
}

fn collect(text: &str, sheet: usize, sheets: &[Worksheet], names: &[NameRef], depth: usize, out: &mut Vec<(usize, Cell)>) {
    if depth > 8 {
        return;
    }
    let tokens = tokenize(text);
    let mut i = 0;
    while i < tokens.len() && out.len() < MAX_REFERENCED {
        // A sheet qualifier applies to the reference after it: `Sheet1!A1` or `'My sheet'!A1`. A qualifier that names no
        // sheet (an external workbook, a deleted sheet) leaves its reference unreadable here, so that reference is skipped.
        let (target, start) = match (tokens.get(i), tokens.get(i + 1)) {
            (Some(Token::Word(name) | Token::Quoted(name)), Some(Token::Bang)) => (sheet_index(name, sheets), i + 2),
            _ => (Some(sheet), i),
        };
        i = start;
        let Some(Token::Word(word)) = tokens.get(i) else {
            i += 1;
            continue;
        };
        if matches!(tokens.get(i + 1), Some(Token::Open)) {
            // A function name; its arguments follow as ordinary tokens.
            i += 1;
            continue;
        }
        if let Some(first) = parse_a1(word) {
            let second = match (tokens.get(i + 1), tokens.get(i + 2)) {
                (Some(Token::Colon), Some(Token::Word(other))) => parse_a1(other),
                _ => None,
            };
            let used = if second.is_some() { 3 } else { 1 };
            if let Some(target) = target {
                push_block(out, target, first, second.unwrap_or(first));
            }
            i += used;
            continue;
        }
        if let Some(target) = target {
            // A sheet-scoped name of the sheet hides a workbook-scoped name of the same name.
            let found = names
                .iter()
                .find(|n| n.scope == Some(target) && n.name.eq_ignore_ascii_case(word))
                .or_else(|| names.iter().find(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(word)));
            if let Some(name) = found {
                collect(&name.refers_to, name.scope.unwrap_or(target), sheets, names, depth + 1, out);
            }
        }
        i += 1;
    }
}

/// Adds every cell of the block with corners `a` and `b` on `sheet`, up to `MAX_REFERENCED` cells in all.
fn push_block(out: &mut Vec<(usize, Cell)>, sheet: usize, a: Cell, b: Cell) {
    for row in a.0.min(b.0)..=a.0.max(b.0) {
        for col in a.1.min(b.1)..=a.1.max(b.1) {
            if out.len() >= MAX_REFERENCED {
                return;
            }
            out.push((sheet, (row, col)));
        }
    }
}

impl DesktopApp {
    /// The five trace commands. They change only the grid's arrows; each level is read from the workbook as it is now.
    pub(in crate::app) fn workbook_audit_command(&mut self, id: &str) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let (artifact_id, revision) = (active.id.clone(), active.revision);
        let names = super::defined_names::name_refs(self.artifact.as_ref().and_then(|a| a.native.as_ref()).and_then(|n| n.preserved.get(WORKBOOK_NAMES_KEY)));
        let artifact = self.artifact.as_ref().filter(|a| a.id == artifact_id && a.revision == revision).ok_or("작업물을 아직 읽는 중입니다")?;
        let ArtifactBody::Workbook(sheets) = &artifact.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let grid = self.workbook_grids.get_mut(&artifact_id).ok_or("셀을 선택해 주세요")?;
        let origin = (grid.sheet, (grid.row, grid.col));
        match id {
            "workbook.audit_precedents" => grid.trace.trace_precedents(origin, sheets, &names),
            "workbook.audit_dependents" => grid.trace.trace_dependents(origin, sheets, &names),
            "workbook.audit_remove_precedents" => grid.trace.remove_precedents(),
            "workbook.audit_remove_dependents" => grid.trace.remove_dependents(),
            "workbook.audit_remove_all" => grid.trace.remove_all(),
            _ => return Err(format!("알 수 없는 연결선 명령입니다: {id}")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(name: &str) -> Worksheet {
        serde_json::from_value(serde_json::json!({
            "name": name, "visible": true, "rows": 100, "columns": 100, "cells": {}, "merges": [], "column_widths": [],
            "row_heights": {}, "hidden_rows": []
        }))
        .expect("a worksheet with the fields the test needs")
    }

    fn cell(input: &str) -> WorkbookCell {
        serde_json::from_value(serde_json::json!({
            "input": input, "display": "", "bold": false, "italic": false, "value_kind": "formula"
        }))
        .expect("a cell with the fields the test needs")
    }

    #[test]
    fn references_of_a_formula_are_its_cells_ranges_and_sheets() {
        let sheets = [sheet("Sheet1"), sheet("My Sheet")];
        let refs = referenced_cells("=SUM(A1:A3)+B2*'My Sheet'!C4", 0, &sheets, &[]);
        assert_eq!(refs, vec![(0, (1, 1)), (0, (2, 1)), (0, (3, 1)), (0, (2, 2)), (1, (4, 3))]);
    }

    #[test]
    fn strings_functions_and_absolute_references_are_read_correctly() {
        let sheets = [sheet("Sheet1")];
        assert_eq!(referenced_cells(r#"="A1"&C5"#, 0, &sheets, &[]), vec![(0, (5, 3))]);
        assert_eq!(referenced_cells("=LOG10(D1)+$E$2", 0, &sheets, &[]), vec![(0, (1, 4)), (0, (2, 5))]);
        assert_eq!(referenced_cells("=TRUE+2", 0, &sheets, &[]), Vec::new());
    }

    #[test]
    fn a_reference_on_an_unknown_sheet_is_skipped() {
        let sheets = [sheet("Sheet1")];
        assert_eq!(referenced_cells("=Gone!A1+B2", 0, &sheets, &[]), vec![(0, (2, 2))]);
    }

    #[test]
    fn a_defined_name_counts_what_it_refers_to() {
        let sheets = [sheet("Sheet1")];
        let names = [NameRef { name: "Rate".into(), scope: None, refers_to: "Sheet1!$F$1".into() }];
        assert_eq!(referenced_cells("=Rate*A1", 0, &sheets, &names), vec![(0, (1, 6)), (0, (1, 1))]);
    }

    #[test]
    fn a_sheet_scoped_name_hides_the_workbook_name() {
        let sheets = [sheet("Sheet1")];
        let names = [
            NameRef { name: "Rate".into(), scope: None, refers_to: "Sheet1!$F$1".into() },
            NameRef { name: "Rate".into(), scope: Some(0), refers_to: "Sheet1!$G$1".into() },
        ];
        assert_eq!(referenced_cells("=Rate", 0, &sheets, &names), vec![(0, (1, 7))]);
    }

    #[test]
    fn precedents_trace_one_level_per_call() {
        let mut sheets = [sheet("Sheet1")];
        sheets[0].cells.insert("C1".into(), cell("=A1+B1"));
        sheets[0].cells.insert("A1".into(), cell("=D1"));
        let mut trace = TraceState::default();
        trace.trace_precedents((0, (1, 3)), &sheets, &[]);
        assert_eq!(trace.arrows_on(0).count(), 2, "A1 and B1 point into C1");
        trace.trace_precedents((0, (1, 3)), &sheets, &[]);
        assert_eq!(trace.arrows_on(0).count(), 3, "the second level adds D1 into A1");
        trace.remove_precedents();
        assert_eq!(trace.arrows_on(0).count(), 0);
    }

    #[test]
    fn dependents_trace_the_formulas_that_use_the_cell() {
        let mut sheets = [sheet("Sheet1")];
        sheets[0].cells.insert("C1".into(), cell("=A1*2"));
        sheets[0].cells.insert("D1".into(), cell("=C1+1"));
        let mut trace = TraceState::default();
        trace.trace_dependents((0, (1, 1)), &sheets, &[]);
        assert_eq!(trace.arrows_on(0).copied().collect::<Vec<_>>(), vec![Arrow { sheet: 0, from: (1, 1), to: (1, 3) }]);
        trace.trace_dependents((0, (1, 1)), &sheets, &[]);
        assert_eq!(trace.arrows_on(0).count(), 2, "the next level follows C1 to D1");
        trace.remove_all();
        assert_eq!(trace.arrows_on(0).count(), 0);
    }
}
