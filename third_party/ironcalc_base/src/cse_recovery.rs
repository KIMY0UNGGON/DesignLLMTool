//! Conservative recovery of numeric, elementwise fixed-array formulas that meet a circular reference.
use std::collections::HashSet;

use crate::cell::CellValue;
use crate::constants::{LAST_COLUMN, LAST_ROW};
use crate::evaluation::CellKey;
use crate::expressions::parser::Node;
use crate::expressions::token::{OpProduct, OpSum, OpUnary};
use crate::functions::Function;
use crate::model::Model;
use crate::types::{ArrayKind, Cell, FormulaValue, SpillValue, Workbook};

// shortcut: at most 100,000 cells and one fixed array, use dependency-directed recovery for larger books or multiple arrays.
const MAX_CELLS: usize = 100_000;
const MAX_ARRAY_CELLS: i32 = 4096;

impl Model<'_> {
    /// Evaluate and recover the supported fixed-array cycle cases without changing the stored formulas.
    pub fn evaluate_with_cse_recovery(&mut self) {
        let mut has_fixed_array = false;
        let mut count = 0usize;
        'sheets: for sheet in &self.workbook.worksheets {
            for (_, _, cell) in sheet.sheet_data.cells() {
                count += 1;
                if count > MAX_CELLS { break 'sheets; }
                has_fixed_array |= matches!(*cell, Cell::ArrayFormula { kind: ArrayKind::Cse, .. });
            }
        }
        if !has_fixed_array || count > MAX_CELLS {
            self.evaluate();
            return;
        }
        let original = self.workbook.clone();
        self.evaluate();
        if self.recover_cse(&original).is_some() {
            self.evaluate();
        }
    }

    fn recover_cse(&mut self, original: &Workbook) -> Option<()> {
        let anchors: Vec<_> = self.evaluation.circular.iter().copied().filter(|&(sheet, row, col)| {
            original.worksheet(sheet).ok().and_then(|s| s.cell(row, col)).is_some_and(|c| matches!(*c, Cell::ArrayFormula { kind: ArrayKind::Cse, .. }))
        }).collect();
        let [anchor] = anchors.as_slice() else { return None };
        let &(sheet, row, col) = anchor;
        let original_sheet = original.worksheet(sheet).ok()?;
        let anchor_cell = original_sheet.cell(row, col)?.into_owned();
        let Cell::ArrayFormula { f, r: (width, height), .. } = &anchor_cell else { return None };
        let (width, height) = (*width, *height);
        if row < 1 || col < 1 || width <= 0 || height <= 0 || width.checked_mul(height)? > MAX_ARRAY_CELLS
            || row.checked_add(height - 1)? > LAST_ROW || col.checked_add(width - 1)? > LAST_COLUMN { return None; }
        let expression = self.parsed_formulas.get(sheet as usize)?.get(*f as usize)?.0.clone();
        let unsafe_cells: HashSet<CellKey> = self.evaluation.circular.iter().chain(self.evaluation.frozen.iter()).copied().collect();
        let mut output = Vec::new();
        for dr in 0..height {
            for dc in 0..width {
                let r = row.checked_add(dr)?;
                let c = col.checked_add(dc)?;
                let mut cell = original_sheet.cell(r, c)?.into_owned();
                let (number, depends_on_cycle) = numeric(&expression, self, &unsafe_cells, (sheet, row, col), (height, width), (dr, dc))?;
                let number = if depends_on_cycle {
                    match cell.value(&original.shared_strings, self.language) { CellValue::Number(n) if n.is_finite() => n, _ => return None }
                } else { number };
                match &mut cell {
                    Cell::ArrayFormula { v, .. } if dr == 0 && dc == 0 => *v = FormulaValue::Number(number),
                    Cell::SpillCell { v, .. } => *v = SpillValue::Number(number),
                    Cell::NumberCell { v, .. } => *v = number,
                    _ => return None,
                }
                output.push((sheet, r, c, cell));
            }
        }
        let mut preserved = Vec::new();
        for &(s, r, c) in &unsafe_cells {
            if (s, r, c) == *anchor { continue; }
            let cell = original.worksheet(s).ok()?.cell(r, c)?.into_owned();
            match &cell {
                Cell::CellFormula { v: FormulaValue::Number(n), .. } if n.is_finite() => preserved.push((s, r, c, cell)),
                _ => return None,
            }
        }
        for (s, r, c, cell) in preserved {
            self.workbook.worksheet_mut(s).ok()?.sheet_data.set_cell(r, c, cell);
            self.evaluation.recovered_cse.insert((s, r, c));
        }
        for (s, r, c, cell) in output {
            self.workbook.worksheet_mut(s).ok()?.sheet_data.set_cell(r, c, cell);
            self.evaluation.recovered_cse_cells.insert((s, r, c));
        }
        self.evaluation.recovered_cse.insert(*anchor);
        Some(())
    }
}

/// A direct, valid cell or range reference. Other reference-producing expressions remain unsupported.
fn reference_bounds(node: &Node, anchor: CellKey) -> Option<(u32, i32, i32, i32, i32)> {
    let bounds = match node {
        Node::ReferenceKind { sheet_index, row, column, absolute_row, absolute_column, .. } => {
            let r = if *absolute_row { *row } else { row.checked_add(anchor.1)? };
            let c = if *absolute_column { *column } else { column.checked_add(anchor.2)? };
            (*sheet_index, r, c, r, c)
        }
        Node::RangeKind { sheet_index, row1, row2, column1, column2, absolute_row1, absolute_row2, absolute_column1, absolute_column2, .. } => {
            let r1 = if *absolute_row1 { *row1 } else { row1.checked_add(anchor.1)? };
            let r2 = if *absolute_row2 { *row2 } else { row2.checked_add(anchor.1)? };
            let c1 = if *absolute_column1 { *column1 } else { column1.checked_add(anchor.2)? };
            let c2 = if *absolute_column2 { *column2 } else { column2.checked_add(anchor.2)? };
            (*sheet_index, r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2))
        }
        _ => return None,
    };
    (bounds.1 >= 1 && bounds.2 >= 1 && bounds.3 <= LAST_ROW && bounds.4 <= LAST_COLUMN).then_some(bounds)
}

fn numeric(node: &Node, model: &Model<'_>, unsafe_cells: &HashSet<CellKey>, anchor: CellKey, size: (i32, i32), at: (i32, i32)) -> Option<(f64, bool)> {
    let read = |sheet: u32, row: i32, col: i32| {
        let inside_output = sheet == anchor.0 && (anchor.1..anchor.1 + size.0).contains(&row) && (anchor.2..anchor.2 + size.1).contains(&col);
        if inside_output || unsafe_cells.contains(&(sheet, row, col)) { return Some((0.0, true)); }
        match model.get_cell_value_by_index(sheet, row, col).ok()? {
            CellValue::Number(n) if n.is_finite() => Some((n, false)),
            CellValue::Boolean(b) => Some((if b { 1.0 } else { 0.0 }, false)),
            CellValue::None => Some((0.0, false)),
            _ => None,
        }
    };
    let pair = |left: &Node, right: &Node| {
        let (a, ta) = numeric(left, model, unsafe_cells, anchor, size, at)?;
        let (b, tb) = numeric(right, model, unsafe_cells, anchor, size, at)?;
        Some((a, b, ta || tb))
    };
    let result = match node {
        Node::NumberKind(n) => (*n, false),
        Node::BooleanKind(b) => (if *b { 1.0 } else { 0.0 }, false),
        Node::ReferenceKind { .. } | Node::RangeKind { .. } => {
            let (sheet, r1, c1, r2, c2) = reference_bounds(node, anchor)?;
            let (h, w) = (r2 - r1 + 1, c2 - c1 + 1);
            if (h, w) != size && (h, w) != (1, 1) { return None; }
            read(sheet, r1 + if h == 1 { 0 } else { at.0 }, c1 + if w == 1 { 0 } else { at.1 })?
        }
        Node::FunctionKind { kind: Function::Abs, args } if args.len() == 1 => {
            let (value, tainted) = numeric(&args[0], model, unsafe_cells, anchor, size, at)?;
            (value.abs(), tainted)
        }
        Node::FunctionKind { kind: Function::Row | Function::Column, args } if args.len() == 1 => {
            let (sheet, r1, c1, r2, c2) = reference_bounds(&args[0], anchor)?;
            model.workbook.worksheet(sheet).ok()?;
            match node {
                Node::FunctionKind { kind: Function::Row, .. } if r1 == r2 => (f64::from(r1), false),
                Node::FunctionKind { kind: Function::Row, .. } if size == (r2 - r1 + 1, 1) => (f64::from(r1 + at.0), false),
                Node::FunctionKind { kind: Function::Column, .. } if c1 == c2 => (f64::from(c1), false),
                Node::FunctionKind { kind: Function::Column, .. } if size == (1, c2 - c1 + 1) => (f64::from(c1 + at.1), false),
                _ => return None,
            }
        }
        Node::UnaryKind { kind, right } => {
            let (value, tainted) = numeric(right, model, unsafe_cells, anchor, size, at)?;
            (match kind { OpUnary::Minus => -value, OpUnary::Percentage => value / 100.0 }, tainted)
        }
        Node::OpSumKind { kind, left, right } => {
            let (a, b, tainted) = pair(left, right)?;
            (match kind { OpSum::Add => a + b, OpSum::Minus => a - b }, tainted)
        }
        Node::OpProductKind { kind, left, right } => {
            let (a, b, tainted) = pair(left, right)?;
            (if tainted { 0.0 } else { match kind { OpProduct::Times => a * b, OpProduct::Divide => a / b } }, tainted)
        }
        Node::OpPowerKind { left, right } => {
            let (a, b, tainted) = pair(left, right)?;
            (if tainted { 0.0 } else { a.powf(b) }, tainted)
        }
        _ => return None,
    };
    (result.0.is_finite() || result.1).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_reject_overflow_and_sheet_bounds() {
        let reference = |row, column, absolute_row, absolute_column| Node::ReferenceKind {
            sheet_name: None, sheet_index: 0, row, column, absolute_row, absolute_column,
        };
        assert!(reference_bounds(&reference(i32::MAX, 1, false, true), (0, 1, 1)).is_none());
        assert!(reference_bounds(&reference(0, 1, true, true), (0, 1, 1)).is_none());
        assert!(reference_bounds(&reference(LAST_ROW, LAST_COLUMN + 1, true, true), (0, 1, 1)).is_none());
        assert_eq!(reference_bounds(&reference(LAST_ROW, LAST_COLUMN, true, true), (0, 1, 1)), Some((0, LAST_ROW, LAST_COLUMN, LAST_ROW, LAST_COLUMN)));
    }

    #[test]
    fn reference_functions_only_accept_supported_shapes() {
        let model = Model::new_empty("Functions", "en", "UTC", "en").unwrap();
        let range = Node::RangeKind {
            sheet_name: None, sheet_index: 0, row1: 1, column1: 1, row2: 2, column2: 1,
            absolute_row1: true, absolute_column1: true, absolute_row2: true, absolute_column2: true,
        };
        let row = Node::FunctionKind { kind: Function::Row, args: vec![range.clone()] };
        let column = Node::FunctionKind { kind: Function::Column, args: vec![range] };
        let abs = Node::FunctionKind { kind: Function::Abs, args: vec![Node::NumberKind(-3.0)] };
        let sum = Node::FunctionKind { kind: Function::Sum, args: vec![Node::NumberKind(1.0)] };
        let unsafe_cells = HashSet::new();
        let query = |node, size, at| numeric(node, &model, &unsafe_cells, (0, 1, 2), size, at);
        assert_eq!(query(&row, (2, 1), (1, 0)), Some((2.0, false)));
        assert_eq!(query(&column, (2, 1), (1, 0)), Some((1.0, false)));
        assert_eq!(query(&abs, (2, 1), (1, 0)), Some((3.0, false)));
        assert_eq!(query(&row, (1, 2), (0, 0)), None);
        assert_eq!(query(&sum, (2, 1), (0, 0)), None);
    }
}
