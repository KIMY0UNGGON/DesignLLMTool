//! Cell edits of an HWPX table: the text of a cell, and merging and splitting cells.
//!
//! A merge keeps the top-left cell, appends the paragraphs of the cells it covers to it, and drops those cells. As in HWP,
//! a covered cell that holds only one empty paragraph is dropped without moving anything. A covered cell with a table, a
//! picture or an inline object is refused. A split turns the top-left cell into a single cell and adds empty cells for
//! the grid positions it covered.

use std::collections::HashSet;

use designllm_contracts::{
    new_id, DltError, DltResult, ErrorCode, FlowBlock, FlowDocument, Id, OfficeEdit, Operation, Paragraph, ParagraphFormat, Table,
    TableCell, TextRange,
};
use designllm_flow::{apply_flow_operations, tree::find_table_mut, LogicalParagraph};
use unicode_segmentation::UnicodeSegmentation;

use crate::diag;

/// Where each cell lies in the grid: for each row, for each cell of that row, `(column, column span, row span)`.
/// Refuses a cell that leaves the table or overlaps another, and a grid position that no cell covers.
pub(crate) fn place(rows: &[Vec<(u32, u32)>], columns: usize) -> DltResult<Vec<Vec<(usize, usize, usize)>>> {
    let mut covered = vec![vec![false; columns]; rows.len()];
    let mut placed = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let mut cells = Vec::with_capacity(row.len());
        let mut c = 0usize;
        for &(column_span, row_span) in row {
            let (cs, rs) = ((column_span as usize).max(1), (row_span as usize).max(1));
            while c < columns && covered[r][c] {
                c += 1;
            }
            if c + cs > columns || r + rs > rows.len() {
                return Err(diag::unsupported("a table cell extends beyond the table"));
            }
            for line in &mut covered[r..r + rs] {
                for flag in &mut line[c..c + cs] {
                    if *flag {
                        return Err(diag::unsupported("table cells overlap"));
                    }
                    *flag = true;
                }
            }
            cells.push((c, cs, rs));
            c += cs;
        }
        placed.push(cells);
    }
    if covered.iter().flatten().any(|flag| !flag) {
        return Err(diag::unsupported("a table grid position has no cell"));
    }
    Ok(placed)
}

/// Refusal of an edit that cannot apply to the table, found on a copy of the document.
pub(crate) fn check(body: &FlowDocument, object_id: &str, edit: &OfficeEdit) -> DltResult<()> {
    apply(&mut body.clone(), object_id, edit, &mut Vec::new(), &mut HashSet::new())
}

/// Applies a cell edit to the flow model. `changed` receives the ids the edit changed, and `removed` the ids of the
/// paragraphs of the cells it removed.
pub(crate) fn apply(
    doc: &mut FlowDocument,
    object_id: &str,
    edit: &OfficeEdit,
    changed: &mut Vec<Id>,
    removed: &mut HashSet<String>,
) -> DltResult<()> {
    match edit {
        OfficeEdit::SetCellNote { .. } | OfficeEdit::DeleteCellNote { .. } | OfficeEdit::ThreadedComment { .. } => Err(diag::unsupported("cell notes and comments are not supported in HWPX tables")),
        OfficeEdit::TableText { row, column, text } => {
            let ops = text_operations(table_of(doc, object_id)?, *row, *column, text)?;
            changed.push(object_id.to_string());
            if !ops.is_empty() {
                changed.extend(apply_flow_operations(doc, &ops)?);
            }
            Ok(())
        }
        OfficeEdit::Merge { row, column, row_span, column_span } => {
            merge(doc, object_id, (*row as usize, *column as usize, *row_span as usize, *column_span as usize), changed, removed)
        }
        OfficeEdit::Split { row, column } => split(doc, object_id, (*row as usize, *column as usize), changed),
        OfficeEdit::InsertRows { .. } | OfficeEdit::DeleteRows { .. } | OfficeEdit::InsertColumns { .. } | OfficeEdit::DeleteColumns { .. } => {
            structure(doc, object_id, edit, changed, removed)
        }
        OfficeEdit::CellIndent { .. } | OfficeEdit::CellUnderline { .. } | OfficeEdit::InsertCells { .. } | OfficeEdit::DeleteCells { .. } => {
            Err(diag::unsupported("cell indent, underline, and cell insert or delete are not supported in HWPX tables"))
        }
        OfficeEdit::SetSheetVisibility { .. } | OfficeEdit::ColumnWidth { .. } | OfficeEdit::RowHeight { .. } | OfficeEdit::CellFormat { .. } | OfficeEdit::ClearCells { .. } | OfficeEdit::SortRange { .. } | OfficeEdit::SortRangeKeys { .. } | OfficeEdit::RemoveDuplicates { .. } | OfficeEdit::Subtotal { .. } | OfficeEdit::OutlineGroup { .. } | OfficeEdit::OutlineShowLevels { .. } | OfficeEdit::TextToColumns { .. } | OfficeEdit::ProtectSheet { .. } | OfficeEdit::UnprotectSheet { .. } | OfficeEdit::ProtectWorkbook { .. } | OfficeEdit::UnprotectWorkbook { .. } | OfficeEdit::CopyRange { .. } | OfficeEdit::MoveRange { .. } | OfficeEdit::AutoFill { .. } | OfficeEdit::SetBorders { .. } | OfficeEdit::FreezePanes { .. } | OfficeEdit::SetRowsHidden { .. } | OfficeEdit::SetColumnsHidden { .. } | OfficeEdit::SetAutoFilter { .. } | OfficeEdit::ApplyFilter { .. } | OfficeEdit::ClearFilter { .. } | OfficeEdit::ReapplyFilter { .. } | OfficeEdit::ChartValue { .. } | OfficeEdit::RunMacro { .. } => {
            Err(diag::unsupported("this table edit is not supported in HWPX; cell text, merge, split, and row or column insert and delete are"))
        }
        OfficeEdit::InsertChart { .. } | OfficeEdit::EditChart { .. } | OfficeEdit::SetChartData { .. } | OfficeEdit::SetDrawingAnchor { .. } | OfficeEdit::DeleteDrawing { .. } | OfficeEdit::InsertChartSheet { .. } => {
            Err(diag::unsupported("charts and drawings are XLSX worksheet objects and are not supported in HWPX tables"))
        }
        OfficeEdit::SetPageSetup { .. } | OfficeEdit::InsertPageBreak { .. } | OfficeEdit::RemovePageBreak { .. } | OfficeEdit::SetPrintArea { .. } | OfficeEdit::SetPrintTitles { .. } => {
            Err(diag::unsupported("page setup, page breaks, and print areas are XLSX worksheet properties and are not supported in HWPX tables"))
        }
        OfficeEdit::AddConditionalFormat { .. } | OfficeEdit::EditConditionalFormat { .. } | OfficeEdit::DeleteConditionalFormat { .. }
        | OfficeEdit::MoveConditionalFormat { .. } | OfficeEdit::ClearConditionalFormats { .. } | OfficeEdit::SetDataBarOptions { .. } | OfficeEdit::SetDataValidation { .. } | OfficeEdit::ClearDataValidation { .. }
        | OfficeEdit::SetCellText { .. } => {
            Err(diag::unsupported("conditional formats and data validation are XLSX worksheet properties and are not supported in HWPX tables"))
        }
        OfficeEdit::SetCalcMode { .. } | OfficeEdit::Recalculate { .. } => {
            Err(diag::unsupported("calculation settings are XLSX workbook properties and are not supported in HWPX tables"))
        }
        OfficeEdit::AddDefinedName { .. } | OfficeEdit::EditDefinedName { .. } | OfficeEdit::DeleteDefinedName { .. } | OfficeEdit::CreateNamesFromSelection { .. } => {
            Err(diag::unsupported("defined names are XLSX workbook properties and are not supported in HWPX tables"))
        }
        OfficeEdit::SetSheetView { .. } | OfficeEdit::SetWindowSplit { .. } | OfficeEdit::PaintFormats { .. } | OfficeEdit::ApplyCellStyle { .. }
        | OfficeEdit::AddCellStyle { .. } | OfficeEdit::EditCellStyle { .. } | OfficeEdit::DeleteCellStyle { .. } | OfficeEdit::RenameCellStyle { .. }
        | OfficeEdit::CreateTable { .. } | OfficeEdit::ResizeTable { .. } | OfficeEdit::SetTableStyle { .. } | OfficeEdit::SetTableTotalsRow { .. }
        | OfficeEdit::SetTableTotal { .. } | OfficeEdit::ConvertTableToRange { .. } | OfficeEdit::SetTableHeaderRow { .. } | OfficeEdit::SetTableFilterButton { .. } | OfficeEdit::RenameTable { .. } | OfficeEdit::ReplaceText { .. }
        | OfficeEdit::SetTableCalculatedColumn { .. } => {
            Err(diag::unsupported("sheet views, cell styles, Excel tables, and find and replace are XLSX worksheet features and are not supported in HWPX tables"))
        }
        OfficeEdit::PivotCreate { .. } | OfficeEdit::PivotSetSpec { .. } | OfficeEdit::PivotSetSource { .. } | OfficeEdit::PivotRefresh { .. } | OfficeEdit::PivotDelete { .. } => {
            Err(diag::unsupported("pivot tables are XLSX worksheet features and are not supported in HWPX tables"))
        }
        OfficeEdit::IgnoreErrors { .. } | OfficeEdit::ResetIgnoredErrors => {
            Err(diag::unsupported("ignored errors are XLSX worksheet features and are not supported in HWPX tables"))
        }
    }
}

fn table_in<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<&'a Table> {
    blocks.iter().find_map(|block| match block {
        FlowBlock::Table(t) if t.id == id => Some(t),
        FlowBlock::Table(t) => t.rows.iter().flatten().find_map(|cell| table_in(&cell.blocks, id)),
        _ => None,
    })
}

fn table_of<'a>(doc: &'a FlowDocument, id: &str) -> DltResult<&'a Table> {
    doc.sections
        .iter()
        .find_map(|section| table_in(&section.blocks, id))
        .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {id} not found")))
}

fn spans(table: &Table) -> Vec<Vec<(u32, u32)>> {
    table.rows.iter().map(|row| row.iter().map(|cell| (cell.column_span, cell.row_span)).collect()).collect()
}

/// Row and index in the row of the cell that starts at grid position `(row, column)`.
fn origin_cell(placed: &[Vec<(usize, usize, usize)>], row: usize, column: usize) -> Option<(usize, usize)> {
    let index = placed.get(row)?.iter().position(|&(c, _, _)| c == column)?;
    Some((row, index))
}

fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(n) => &n.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// A cell with exactly one paragraph and no text or inline object. HWP drops such a covered cell without moving it.
fn is_empty_cell(cell: &TableCell) -> bool {
    matches!(cell.blocks.as_slice(), [FlowBlock::Paragraph(p)] if p.runs.iter().all(|r| r.text.is_empty() && !r.protected))
}

/// Refusal of a cell whose content a merge would move: a table, a picture or an inline object.
fn check_movable(cell: &TableCell) -> DltResult<()> {
    for block in &cell.blocks {
        match block {
            FlowBlock::Paragraph(p) if p.runs.iter().any(|r| r.protected) => {
                return Err(diag::unsupported("merging a cell with an inline object is not supported in HWPX"));
            }
            FlowBlock::Paragraph(_) => {}
            _ => return Err(diag::unsupported("merging a cell with a table or picture is not supported in HWPX")),
        }
    }
    Ok(())
}

/// Replacements that set the text of the cell at `(row, column)`: each paragraph of the cell takes its line, and only the
/// part that differs changes. The line count must equal the paragraph count, because the cell keeps its paragraphs.
fn text_operations(table: &Table, row: u32, column: u32, text: &str) -> DltResult<Vec<Operation>> {
    let placed = place(&spans(table), table.column_widths.len())?;
    let (r, i) = origin_cell(&placed, row as usize, column as usize)
        .ok_or_else(|| DltError::invalid(format!("no cell starts at row {row}, column {column}")))?;
    let cell = &table.rows[r][i];
    let paragraphs: Vec<&Paragraph> = cell.blocks.iter().filter_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    }).collect();
    let lines: Vec<&str> = text.split('\n').collect();
    if paragraphs.len() != cell.blocks.len() || paragraphs.len() != lines.len() {
        return Err(diag::unsupported(
            "the number of paragraphs in an HWPX table cell cannot change: give one line for each paragraph",
        ));
    }
    let mut ops = Vec::new();
    for (p, line) in paragraphs.into_iter().zip(lines) {
        let logical = LogicalParagraph::new(p);
        if logical.graphemes.iter().any(|g| g.protected) {
            return Err(diag::unsupported("the cell contains a protected inline object"));
        }
        let old: Vec<&str> = logical.graphemes.iter().map(|g| &logical.text[g.logical.clone()]).collect();
        let new: Vec<&str> = line.graphemes(true).collect();
        if old == new {
            continue;
        }
        let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let suffix = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
        ops.push(Operation::ReplaceText {
            range: TextRange { paragraph_id: p.id.clone(), start: start as u32, end: (old.len() - suffix) as u32 },
            text: new[start..new.len() - suffix].concat(),
        });
    }
    Ok(ops)
}

/// A cell during a row or column edit: its grid position and spans after the edit (`row`, `col`, `cs`, `rs`), where it
/// sits in the table now (`src`), and whether the edit keeps it.
#[derive(Clone, Copy)]
struct Entry {
    row: usize,
    col: usize,
    cs: usize,
    rs: usize,
    src: (usize, usize),
    keep: bool,
}

/// A position of a row after a structure edit: a kept cell, or a new cell with the given paragraph.
enum Slot {
    Kept(usize),
    New(Paragraph),
}

/// Moves the cells for an edit of `count` rows (`rows`) or columns at `at`. Inserted lines grow the cells that cross
/// them. Deleted lines shrink the cells that cross them; a cell that starts inside the deleted lines and continues past
/// them moves to `at`, and a cell that lies entirely inside them is removed.
fn shift(entries: &mut [Entry], rows: bool, at: usize, count: usize, insert: bool) {
    for e in entries.iter_mut() {
        let (pos, span) = if rows { (e.row, e.rs) } else { (e.col, e.cs) };
        let (pos, span) = if insert {
            if pos >= at {
                (pos + count, span)
            } else if pos + span > at {
                (pos, span + count)
            } else {
                (pos, span)
            }
        } else {
            let end = pos + span;
            if pos >= at && end <= at + count {
                e.keep = false;
                (pos, span)
            } else {
                let overlap = end.min(at + count).saturating_sub(pos.max(at));
                let moved = if pos < at {
                    pos
                } else if pos < at + count {
                    at
                } else {
                    pos - count
                };
                (moved, span - overlap)
            }
        };
        if rows {
            e.row = pos;
            e.rs = span;
        } else {
            e.col = pos;
            e.cs = span;
        }
    }
}

/// A new empty paragraph with the paragraph format and style of the first paragraph of `cell`.
fn copy_format(cell: &TableCell) -> Paragraph {
    let (style_ref, format) = match cell.blocks.iter().find_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    }) {
        Some(p) => (p.style_ref.clone(), p.format.clone()),
        None => (None, ParagraphFormat::default()),
    };
    Paragraph { id: new_id(), runs: Vec::new(), style_ref, format }
}

/// Adds the id of `block` and of every block inside it, so that a removed table's paragraphs count as removed.
fn collect_ids(block: &FlowBlock, ids: &mut HashSet<String>) {
    ids.insert(block_id(block).to_string());
    if let FlowBlock::Table(t) = block {
        for cell in t.rows.iter().flatten() {
            for inner in &cell.blocks {
                collect_ids(inner, ids);
            }
        }
    }
}

/// Inserts or deletes rows or columns. A cell keeps its id and its content. A new cell copies the paragraph format of
/// the reference cell beside it (the cell above it for a row, the cell to its left for a column; the first row or column
/// when the edit is at the start). An inserted column takes the width of its reference column. The rules match the HWP
/// side (crates/formats/hwp/src/table_structure.rs).
fn structure(doc: &mut FlowDocument, object_id: &str, edit: &OfficeEdit, changed: &mut Vec<Id>, removed: &mut HashSet<String>) -> DltResult<()> {
    let (rows_axis, at, count, insert) = match *edit {
        OfficeEdit::InsertRows { row, count } => (true, row as usize, count as usize, true),
        OfficeEdit::DeleteRows { row, count } => (true, row as usize, count as usize, false),
        OfficeEdit::InsertColumns { column, count } => (false, column as usize, count as usize, true),
        OfficeEdit::DeleteColumns { column, count } => (false, column as usize, count as usize, false),
        _ => return Err(diag::unsupported("not a row or column edit")),
    };
    let table = find_table_mut(doc, object_id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {object_id} not found")))?;
    let (rows, columns) = (table.rows.len(), table.column_widths.len());
    let placed = place(&spans(table), columns)?;
    let extent = if rows_axis { rows } else { columns };
    if count == 0 {
        return Err(DltError::invalid("the edit needs at least one row or column"));
    }
    if insert && at > extent {
        return Err(DltError::invalid("the insertion point is past the end of the table"));
    }
    if !insert && at + count > extent {
        return Err(DltError::invalid("the lines to delete are past the end of the table"));
    }
    if !insert && count >= extent {
        return Err(DltError::invalid(if rows_axis { "the table must keep at least one row" } else { "the table must keep at least one column" }));
    }
    let (new_rows, new_cols) = match (rows_axis, insert) {
        (true, true) => (rows + count, columns),
        (true, false) => (rows - count, columns),
        (false, true) => (rows, columns + count),
        (false, false) => (rows, columns - count),
    };
    if new_rows * new_cols > 1_000_000 {
        return Err(DltError::invalid("the table would be too large"));
    }

    let mut entries: Vec<Entry> = placed
        .iter()
        .enumerate()
        .flat_map(|(r, cells)| cells.iter().enumerate().map(move |(i, &(c, cs, rs))| Entry { row: r, col: c, cs, rs, src: (r, i), keep: true }))
        .collect();
    shift(&mut entries, rows_axis, at, count, insert);

    // The kept cell that covers each position of the new grid.
    let mut owner: Vec<Vec<Option<usize>>> = vec![vec![None; new_cols]; new_rows];
    for (k, e) in entries.iter().enumerate().filter(|(_, e)| e.keep) {
        for rr in e.row..e.row + e.rs {
            for cc in e.col..e.col + e.cs {
                if rr >= new_rows || cc >= new_cols || owner[rr][cc].is_some() {
                    return Err(diag::unsupported("table cells overlap after the edit"));
                }
                owner[rr][cc] = Some(k);
            }
        }
    }
    // The line each new cell copies from: the one before the insertion, or the first one after it at the start.
    let reference = if at > 0 { at - 1 } else { count };
    let mut layout: Vec<Vec<Slot>> = Vec::with_capacity(new_rows);
    for r in 0..new_rows {
        let mut slots = Vec::new();
        for c in 0..new_cols {
            match owner[r][c] {
                Some(k) if entries[k].row == r && entries[k].col == c => slots.push(Slot::Kept(k)),
                Some(_) => {}
                None => {
                    let (ref_r, ref_c) = if rows_axis { (reference, c) } else { (r, reference) };
                    let source = owner[ref_r][ref_c].ok_or_else(|| diag::unsupported("a new table cell has no reference cell"))?;
                    let (sr, si) = entries[source].src;
                    slots.push(Slot::New(copy_format(&table.rows[sr][si])));
                }
            }
        }
        layout.push(slots);
    }
    let spans_new: Vec<Vec<(u32, u32)>> = layout
        .iter()
        .map(|slots| {
            slots
                .iter()
                .map(|slot| match slot {
                    Slot::Kept(k) => (entries[*k].cs as u32, entries[*k].rs as u32),
                    Slot::New(_) => (1, 1),
                })
                .collect()
        })
        .collect();
    place(&spans_new, new_cols)?;

    let mut widths = table.column_widths.clone();
    if !rows_axis {
        if insert {
            let width = widths[if at > 0 { at - 1 } else { 0 }];
            widths.splice(at..at, std::iter::repeat(width).take(count)).for_each(drop);
        } else {
            widths.drain(at..at + count);
        }
    }
    for e in entries.iter().filter(|e| !e.keep) {
        let (r, i) = e.src;
        for block in &table.rows[r][i].blocks {
            collect_ids(block, removed);
        }
    }

    let mut old: Vec<Vec<Option<TableCell>>> = std::mem::take(&mut table.rows).into_iter().map(|row| row.into_iter().map(Some).collect()).collect();
    let mut rows_new: Vec<Vec<TableCell>> = Vec::with_capacity(new_rows);
    for slots in layout {
        let mut cells = Vec::with_capacity(slots.len());
        for slot in slots {
            match slot {
                Slot::Kept(k) => {
                    let e = entries[k];
                    let (r, i) = e.src;
                    let mut cell = old[r][i].take().ok_or_else(|| diag::unsupported("a table cell is used twice"))?;
                    cell.column_span = e.cs as u32;
                    cell.row_span = e.rs as u32;
                    cells.push(cell);
                }
                Slot::New(paragraph) => cells.push(TableCell { fill: None, vertical_align: Some("center".to_string()), padding: Default::default(),  id: new_id(), blocks: vec![FlowBlock::Paragraph(paragraph)], column_span: 1, row_span: 1 }),
            }
        }
        rows_new.push(cells);
    }
    table.rows = rows_new;
    table.column_widths = widths;
    changed.push(object_id.to_string());
    Ok(())
}

/// Merges the rectangle `(row, column, row span, column span)`, whose top-left cell is the cell that starts there.
fn merge(
    doc: &mut FlowDocument,
    object_id: &str,
    (row, column, h, w): (usize, usize, usize, usize),
    changed: &mut Vec<Id>,
    removed: &mut HashSet<String>,
) -> DltResult<()> {
    let table = table_of(doc, object_id)?;
    let columns = table.column_widths.len();
    let placed = place(&spans(table), columns)?;
    if h == 0 || w == 0 || (h == 1 && w == 1) {
        return Err(DltError::invalid("select a merged cell or a rectangle of at least two cells"));
    }
    if row + h > placed.len() || column + w > columns {
        return Err(DltError::invalid("the merge area is outside the table"));
    }
    let (ar, ai) = origin_cell(&placed, row, column).ok_or_else(|| DltError::invalid("select the top-left cell of the merge area"))?;
    let (_, acs, ars) = placed[ar][ai];
    if acs > w || ars > h {
        return Err(DltError::invalid("the merge area must contain the spans of the cell at its top left"));
    }
    let mut covered = Vec::new();
    let mut moved: Vec<FlowBlock> = Vec::new();
    for (r, cells) in placed.iter().enumerate() {
        for (i, &(c, cs, rs)) in cells.iter().enumerate() {
            let meets = r < row + h && r + rs > row && c < column + w && c + cs > column;
            if (r, i) == (ar, ai) || !meets {
                continue;
            }
            let inside = r >= row && r + rs <= row + h && c >= column && c + cs <= column + w;
            if !inside {
                return Err(diag::unsupported("the merge area cuts through a merged cell"));
            }
            let cell = &table.rows[r][i];
            check_movable(cell)?;
            if !is_empty_cell(cell) {
                moved.extend(cell.blocks.iter().cloned());
            }
            covered.push((r, i));
        }
    }
    let table = find_table_mut(doc, object_id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {object_id} not found")))?;
    let rows = std::mem::take(&mut table.rows);
    let mut merged = Vec::with_capacity(rows.len());
    for (r, row_cells) in rows.into_iter().enumerate() {
        let mut kept = Vec::new();
        for (i, mut cell) in row_cells.into_iter().enumerate() {
            if covered.contains(&(r, i)) {
                if is_empty_cell(&cell) {
                    removed.extend(cell.blocks.iter().map(|block| block_id(block).to_string()));
                }
                continue;
            }
            if (r, i) == (ar, ai) {
                cell.column_span = w as u32;
                cell.row_span = h as u32;
                cell.blocks.extend(moved.iter().cloned());
            }
            kept.push(cell);
        }
        merged.push(kept);
    }
    table.rows = merged;
    changed.push(object_id.to_string());
    Ok(())
}

/// Splits the merged cell that starts at `(row, column)` into single cells. The positions it covered get empty cells
/// with the paragraph format of the merged cell's first paragraph.
fn split(doc: &mut FlowDocument, object_id: &str, (row, column): (usize, usize), changed: &mut Vec<Id>) -> DltResult<()> {
    let table = table_of(doc, object_id)?;
    let placed = place(&spans(table), table.column_widths.len())?;
    let (ar, ai) = origin_cell(&placed, row, column).ok_or_else(|| DltError::invalid("select the top-left cell of a merged cell"))?;
    let (ac, acs, ars) = placed[ar][ai];
    if acs == 1 && ars == 1 {
        return Err(DltError::invalid("select a merged cell"));
    }
    let (style_ref, format) = match table.rows[ar][ai].blocks.iter().find_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    }) {
        Some(p) => (p.style_ref.clone(), p.format.clone()),
        None => (None, ParagraphFormat::default()),
    };
    let table = find_table_mut(doc, object_id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {object_id} not found")))?;
    let rows = std::mem::take(&mut table.rows);
    let mut buckets: Vec<Vec<(usize, TableCell)>> = (0..rows.len()).map(|_| Vec::new()).collect();
    for (r, row_cells) in rows.into_iter().enumerate() {
        for (i, mut cell) in row_cells.into_iter().enumerate() {
            if (r, i) == (ar, ai) {
                cell.column_span = 1;
                cell.row_span = 1;
            }
            buckets[r].push((placed[r][i].0, cell));
        }
    }
    for r in ar..ar + ars {
        for c in ac..ac + acs {
            if (r, c) == (ar, ac) {
                continue;
            }
            let paragraph = Paragraph { id: new_id(), runs: Vec::new(), style_ref: style_ref.clone(), format: format.clone() };
            buckets[r].push((c, TableCell { fill: None, vertical_align: Some("center".to_string()), padding: Default::default(),  id: new_id(), blocks: vec![FlowBlock::Paragraph(paragraph)], column_span: 1, row_span: 1 }));
        }
    }
    table.rows = buckets
        .into_iter()
        .map(|mut row_cells| {
            row_cells.sort_by_key(|(column, _)| *column);
            row_cells.into_iter().map(|(_, cell)| cell).collect()
        })
        .collect();
    changed.push(object_id.to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc;
    use crate::ops::{prepare, ChangeInputs, NativeLines};
    use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
    use crate::verify::verify;
    use designllm_contracts::{sha256, AssetRef, AssetStore, Style};
    use std::collections::BTreeMap;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
            Ok(AssetRef { sha256: sha256(bytes), mime: mime.to_string(), bytes: bytes.len() as u64 })
        }
        fn read(&self, _asset: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::new(ErrorCode::NotFound, "the table tests store no asset"))
        }
        fn lookup(&self, _hash: &str) -> DltResult<AssetRef> {
            Err(DltError::new(ErrorCode::NotFound, "the table tests store no asset"))
        }
    }

    /// Applies `operations` as a change does, saves the result and verifies it. A blocking verification is an error.
    fn save(source: &[u8], operations: &[Operation]) -> DltResult<Vec<u8>> {
        let (_, loaded) = doc::load_bytes(source, &NoAssets)?;
        let locked = HashSet::new();
        let removable = HashSet::new();
        let mut source_blocks = HashSet::new();
        designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
            source_blocks.insert(p.id.clone());
        });
        let inputs = ChangeInputs {
            assets: &NoAssets,
            figure_links: &[],
            locked_paragraphs: &locked,
            source_blocks: &source_blocks,
            removable_objects: &removable,
            loaded: &loaded,
        };
        let mut lines = NativeLines::new();
        let prepared = prepare(&loaded.flow, operations, &inputs, &mut lines)?;
        let written = crate::writer::encode(source.to_vec(), &prepared.body, &lines, &NoAssets, &BTreeMap::new())?;
        let report = verify(&prepared.body, &lines, source, &written.bytes, &NoAssets, &[]);
        let blocking: Vec<String> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).collect();
        if !blocking.is_empty() {
            return Err(DltError::invalid(blocking.join("; ")));
        }
        Ok(written.bytes)
    }

    /// A blank package with an empty table of `rows` x `columns` cells, saved.
    fn table_package(rows: usize, columns: usize) -> Vec<u8> {
        let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
        let (_, loaded) = doc::load_bytes(&blank, &NoAssets).expect("load");
        let section_id = loaded.flow.sections[0].id.clone();
        let cell = || TableCell { fill: None, vertical_align: Some("center".to_string()), padding: Default::default(), 
            id: new_id(),
            blocks: vec![FlowBlock::Paragraph(Paragraph { id: new_id(), runs: Vec::new(), style_ref: None, format: ParagraphFormat::default() })],
            column_span: 1,
            row_span: 1,
        };
        let table = Table {
            id: new_id(),
            column_widths: vec![1_500_000; columns],
            rows: (0..rows).map(|_| (0..columns).map(|_| cell()).collect()).collect(),
            style: Style::default(),
        };
        save(&blank, &[Operation::InsertFlowBlock { section_id, index: 1, block: FlowBlock::Table(table) }]).expect("insert table")
    }

    fn cell_text(cell: &TableCell) -> String {
        cell.blocks
            .iter()
            .map(|block| match block {
                FlowBlock::Paragraph(p) => crate::text::plain_text(&p.runs),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The id of the first table of the document, and its rows as `(column span, row span, text)`.
    fn first_table(bytes: &[u8]) -> (Id, Vec<Vec<(u32, u32, String)>>) {
        let (_, loaded) = doc::load_bytes(bytes, &NoAssets).expect("load");
        let table = loaded
            .flow
            .sections
            .iter()
            .flat_map(|s| s.blocks.iter())
            .find_map(|block| match block {
                FlowBlock::Table(t) => Some(t),
                _ => None,
            })
            .expect("a table");
        let rows = table.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span, cell_text(c))).collect()).collect();
        (table.id.clone(), rows)
    }

    fn edit(id: &str, edit: OfficeEdit) -> Operation {
        Operation::EditOfficeObject { object_id: id.to_string(), edit }
    }

    #[test]
    fn placement_reads_spans_and_refuses_overlaps_and_gaps() {
        assert_eq!(place(&[vec![(2, 1)], vec![(1, 1), (1, 1)]], 2).expect("placed"), vec![vec![(0, 2, 1)], vec![(0, 1, 1), (1, 1, 1)]]);
        assert!(place(&[vec![(1, 2), (1, 1)], vec![(2, 1)]], 2).is_err());
        assert!(place(&[vec![(1, 1)]], 2).is_err());
    }

    #[test]
    fn cell_text_is_saved_and_a_paragraph_count_change_is_refused() {
        let source = table_package(2, 2);
        let (id, _) = first_table(&source);
        let saved = save(&source, &[edit(&id, OfficeEdit::TableText { row: 0, column: 1, text: "가나".into() })]).expect("text");
        let (_, rows) = first_table(&saved);
        assert_eq!(rows[0][1].2, "가나");
        assert_eq!(rows[0][0].2, "");
        assert!(save(&source, &[edit(&id, OfficeEdit::TableText { row: 0, column: 1, text: "a\nb".into() })]).is_err());
    }

    #[test]
    fn merge_then_split_restores_the_grid() {
        let source = table_package(2, 2);
        let (id, _) = first_table(&source);
        let merged = save(&source, &[edit(&id, OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 })]).expect("merge");
        let (merged_id, rows) = first_table(&merged);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].len(), rows[0][0].0), (1, 2));
        assert_eq!(rows[1].len(), 2);
        let split = save(&merged, &[edit(&merged_id, OfficeEdit::Split { row: 0, column: 0 })]).expect("split");
        let (_, rows) = first_table(&split);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.len() == 2 && row.iter().all(|c| c.0 == 1 && c.1 == 1)));
    }

    #[test]
    fn vertical_merge_drops_the_covered_cell_and_split_brings_it_back() {
        let source = table_package(2, 2);
        let (id, _) = first_table(&source);
        let merged = save(&source, &[edit(&id, OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 1 })]).expect("merge");
        let (merged_id, rows) = first_table(&merged);
        assert_eq!((rows[0].len(), rows[0][0].1), (2, 2));
        assert_eq!(rows[1].len(), 1);
        let split = save(&merged, &[edit(&merged_id, OfficeEdit::Split { row: 0, column: 0 })]).expect("split");
        let (_, rows) = first_table(&split);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[1].len(), 2);
        assert_eq!(rows[1][0].0, 1);
    }

    #[test]
    fn merge_moves_the_content_of_a_covered_cell_into_the_top_left_cell() {
        let source = table_package(2, 2);
        let (id, _) = first_table(&source);
        // Vertical: the covered cell below the anchor. The anchor keeps its empty paragraph and takes the covered one after it.
        let filled = save(&source, &[edit(&id, OfficeEdit::TableText { row: 1, column: 0, text: "X".into() })]).expect("text");
        let (filled_id, _) = first_table(&filled);
        let merged = save(&filled, &[edit(&filled_id, OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 1 })]).expect("merge");
        let (_, rows) = first_table(&merged);
        assert_eq!(rows[0][0], (1, 2, "\nX".to_string()));
        assert_eq!(rows[1].len(), 1);
        // Horizontal: the covered cell right of the anchor.
        let side = save(&source, &[edit(&id, OfficeEdit::TableText { row: 0, column: 1, text: "Y".into() })]).expect("text");
        let (side_id, _) = first_table(&side);
        let joined = save(&side, &[edit(&side_id, OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 })]).expect("merge");
        let (_, rows) = first_table(&joined);
        assert_eq!(rows[0], vec![(2, 1, "\nY".to_string())]);
        assert_eq!(rows[1].len(), 2);
    }

    /// `rows` x `columns` table whose cells read "r{row}c{column}".
    fn labelled(rows: usize, columns: usize) -> Vec<u8> {
        let source = table_package(rows, columns);
        let (id, _) = first_table(&source);
        let mut ops = Vec::new();
        for r in 0..rows {
            for c in 0..columns {
                ops.push(edit(&id, OfficeEdit::TableText { row: r as u32, column: c as u32, text: format!("r{r}c{c}") }));
            }
        }
        save(&source, &ops).expect("labelled table")
    }

    /// Saves one edit of the first table of `source`.
    fn apply_saved(source: &[u8], change: OfficeEdit) -> DltResult<Vec<u8>> {
        let (id, _) = first_table(source);
        save(source, &[edit(&id, change)])
    }

    /// The flow model of `source` after one edit of its first table. Nothing is saved.
    fn model_after(source: &[u8], change: OfficeEdit) -> DltResult<FlowDocument> {
        let (_, loaded) = doc::load_bytes(source, &NoAssets)?;
        let mut flow = loaded.flow;
        let (id, _) = first_table(source);
        apply(&mut flow, &id, &change, &mut Vec::new(), &mut HashSet::new())?;
        Ok(flow)
    }

    fn model_table(flow: &FlowDocument) -> &Table {
        flow.sections
            .iter()
            .flat_map(|section| section.blocks.iter())
            .find_map(|block| match block {
                FlowBlock::Table(t) => Some(t),
                _ => None,
            })
            .expect("a table")
    }

    fn widths_of(bytes: &[u8]) -> Vec<i64> {
        let (_, loaded) = doc::load_bytes(bytes, &NoAssets).expect("load");
        model_table(&loaded.flow).column_widths.clone()
    }

    /// The rows of the first table of `bytes`, each as its cells' text joined with `;`. A row lists the cells that start in it.
    fn rows_of(bytes: &[u8]) -> Vec<String> {
        first_table(bytes).1.iter().map(|row| row.iter().map(|c| c.2.clone()).collect::<Vec<_>>().join(";")).collect()
    }

    /// The `(column span, row span)` of the cells of each row of the first table of `bytes`.
    fn spans_of(bytes: &[u8]) -> Vec<Vec<(u32, u32)>> {
        first_table(bytes).1.iter().map(|row| row.iter().map(|c| (c.0, c.1)).collect()).collect()
    }

    #[test]
    fn row_inserted_above_the_first_row_copies_the_first_row() {
        let saved = apply_saved(&labelled(3, 3), OfficeEdit::InsertRows { row: 0, count: 1 }).expect("insert");
        assert_eq!(rows_of(&saved), vec![";;", "r0c0;r0c1;r0c2", "r1c0;r1c1;r1c2", "r2c0;r2c1;r2c2"]);
    }

    #[test]
    fn rows_inserted_between_rows_and_at_the_end_copy_the_row_above() {
        let source = labelled(3, 3);
        let middle = apply_saved(&source, OfficeEdit::InsertRows { row: 2, count: 1 }).expect("insert");
        assert_eq!(rows_of(&middle), vec!["r0c0;r0c1;r0c2", "r1c0;r1c1;r1c2", ";;", "r2c0;r2c1;r2c2"]);
        assert_eq!(widths_of(&middle), widths_of(&source), "a row insert keeps the saved widths");
        let end = apply_saved(&source, OfficeEdit::InsertRows { row: 3, count: 2 }).expect("append");
        assert_eq!(rows_of(&end), vec!["r0c0;r0c1;r0c2", "r1c0;r1c1;r1c2", "r2c0;r2c1;r2c2", ";;", ";;"]);
    }

    #[test]
    fn row_deleted_takes_its_cells_and_the_rest_keep_their_order() {
        let source = labelled(3, 3);
        let middle = apply_saved(&source, OfficeEdit::DeleteRows { row: 1, count: 1 }).expect("delete");
        assert_eq!(rows_of(&middle), vec!["r0c0;r0c1;r0c2", "r2c0;r2c1;r2c2"]);
        let first = apply_saved(&source, OfficeEdit::DeleteRows { row: 0, count: 1 }).expect("delete first");
        assert_eq!(rows_of(&first), vec!["r1c0;r1c1;r1c2", "r2c0;r2c1;r2c2"]);
        let last = apply_saved(&source, OfficeEdit::DeleteRows { row: 2, count: 1 }).expect("delete last");
        assert_eq!(rows_of(&last), vec!["r0c0;r0c1;r0c2", "r1c0;r1c1;r1c2"]);
    }

    #[test]
    fn column_inserted_between_columns_copies_the_column_before_it() {
        let source = labelled(3, 3);
        let before = widths_of(&source);
        let saved = apply_saved(&source, OfficeEdit::InsertColumns { column: 1, count: 1 }).expect("insert");
        assert_eq!(rows_of(&saved), vec!["r0c0;;r0c1;r0c2", "r1c0;;r1c1;r1c2", "r2c0;;r2c1;r2c2"]);
        let widths = widths_of(&saved);
        assert_eq!(widths.len(), 4);
        assert_eq!(widths[1], before[0], "the saved new column has the width of its neighbour");
    }

    #[test]
    fn column_deleted_takes_its_cells() {
        let saved = apply_saved(&labelled(3, 3), OfficeEdit::DeleteColumns { column: 0, count: 1 }).expect("delete");
        assert_eq!(rows_of(&saved), vec!["r0c1;r0c2", "r1c1;r1c2", "r2c1;r2c2"]);
        assert_eq!(widths_of(&saved).len(), 2);
    }

    #[test]
    fn inserted_column_takes_the_width_of_its_neighbour_and_the_table_grows() {
        let source = labelled(3, 3);
        let before = widths_of(&source);
        let flow = model_after(&source, OfficeEdit::InsertColumns { column: 1, count: 1 }).expect("insert");
        let widths = &model_table(&flow).column_widths;
        assert_eq!(widths.len(), 4);
        assert_eq!(widths[1], before[0]);
        assert_eq!(widths.iter().sum::<i64>(), before.iter().sum::<i64>() + before[0]);
        let flow = model_after(&source, OfficeEdit::InsertColumns { column: 0, count: 2 }).expect("insert at the start");
        let widths = &model_table(&flow).column_widths;
        assert_eq!(widths.len(), 5);
        assert_eq!(widths.iter().sum::<i64>(), before.iter().sum::<i64>() + 2 * before[0]);
    }

    #[test]
    fn deleted_column_shrinks_the_table_and_row_edits_keep_its_width() {
        let source = labelled(3, 3);
        let before = widths_of(&source);
        let flow = model_after(&source, OfficeEdit::DeleteColumns { column: 0, count: 1 }).expect("delete");
        let widths = &model_table(&flow).column_widths;
        assert_eq!(widths.len(), 2);
        assert_eq!(widths.iter().sum::<i64>(), before.iter().sum::<i64>() - before[0]);
        let flow = model_after(&source, OfficeEdit::InsertRows { row: 1, count: 2 }).expect("insert rows");
        assert_eq!(model_table(&flow).column_widths, before);
        let flow = model_after(&source, OfficeEdit::DeleteRows { row: 0, count: 2 }).expect("delete rows");
        assert_eq!(model_table(&flow).column_widths, before);
    }

    #[test]
    fn cells_keep_their_ids_when_rows_are_inserted_and_deleted() {
        let source = labelled(3, 3);
        let (id, _) = first_table(&source);
        let (_, loaded) = doc::load_bytes(&source, &NoAssets).expect("load");
        let rows: Vec<Vec<Id>> = model_table(&loaded.flow).rows.iter().map(|row| row.iter().map(|c| c.id.clone()).collect()).collect();
        let mut flow = loaded.flow.clone();
        apply(&mut flow, &id, &OfficeEdit::InsertRows { row: 1, count: 1 }, &mut Vec::new(), &mut HashSet::new()).expect("insert");
        let after: Vec<Id> = model_table(&flow).rows.iter().flatten().map(|c| c.id.clone()).collect();
        assert_eq!(after.len(), 12);
        assert!(rows.iter().flatten().all(|id| after.contains(id)));
        let mut flow = loaded.flow.clone();
        apply(&mut flow, &id, &OfficeEdit::DeleteRows { row: 1, count: 1 }, &mut Vec::new(), &mut HashSet::new()).expect("delete");
        let after: Vec<Id> = model_table(&flow).rows.iter().flatten().map(|c| c.id.clone()).collect();
        let kept: Vec<Id> = rows.iter().enumerate().filter(|(r, _)| *r != 1).flat_map(|(_, row)| row.iter().cloned()).collect();
        assert_eq!(after, kept);
    }

    #[test]
    fn span_grows_when_a_row_is_inserted_inside_it_and_shrinks_when_that_row_is_deleted() {
        let merged = apply_saved(&table_package(3, 3), OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 1 }).expect("merge");
        assert_eq!(spans_of(&merged)[0][0], (1, 2));
        let grown = apply_saved(&merged, OfficeEdit::InsertRows { row: 1, count: 1 }).expect("insert");
        let spans = spans_of(&grown);
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0][0], (1, 3));
        assert_eq!(spans[1], vec![(1, 1), (1, 1)]);
        let back = apply_saved(&grown, OfficeEdit::DeleteRows { row: 1, count: 1 }).expect("delete");
        let spans = spans_of(&back);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0][0], (1, 2));
    }

    #[test]
    fn span_grows_when_a_column_is_inserted_inside_it_and_shrinks_when_that_column_is_deleted() {
        let merged = apply_saved(&table_package(3, 3), OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 }).expect("merge");
        assert_eq!(spans_of(&merged)[0], vec![(2, 1), (1, 1)]);
        let grown = apply_saved(&merged, OfficeEdit::InsertColumns { column: 1, count: 1 }).expect("insert");
        let spans = spans_of(&grown);
        assert_eq!(spans[0], vec![(3, 1), (1, 1)]);
        assert_eq!(spans[1].len(), 4);
        let back = apply_saved(&grown, OfficeEdit::DeleteColumns { column: 1, count: 1 }).expect("delete");
        let spans = spans_of(&back);
        assert_eq!(spans[0], vec![(2, 1), (1, 1)]);
        assert_eq!(spans[1].len(), 3);
    }

    #[test]
    fn deleting_the_first_row_of_a_vertical_merge_keeps_the_merged_cell_one_row_high() {
        let merged = apply_saved(&table_package(3, 3), OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 1 }).expect("merge");
        let saved = apply_saved(&merged, OfficeEdit::DeleteRows { row: 0, count: 1 }).expect("delete");
        assert_eq!(spans_of(&saved), vec![vec![(1, 1), (1, 1), (1, 1)], vec![(1, 1), (1, 1), (1, 1)]]);
        assert_eq!(rows_of(&saved), vec![";;", ";;"]);
    }

    #[test]
    fn structure_edits_that_empty_the_table_or_go_out_of_range_are_refused() {
        let source = labelled(3, 3);
        let refused = [
            OfficeEdit::DeleteRows { row: 0, count: 3 },
            OfficeEdit::DeleteRows { row: 2, count: 2 },
            OfficeEdit::InsertRows { row: 4, count: 1 },
            OfficeEdit::InsertRows { row: 0, count: 0 },
            OfficeEdit::DeleteColumns { column: 0, count: 3 },
            OfficeEdit::InsertColumns { column: 4, count: 1 },
        ];
        for (i, change) in refused.into_iter().enumerate() {
            assert!(model_after(&source, change).is_err(), "refusal {i} was applied");
        }
    }
}
