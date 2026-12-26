//! The Word, HWP or HWPX table a caret or a selection is in, and the cells it covers on the table's grid, and the 표 레이아웃 commands that act
//! on them (record 487, the GUI part).
//!
//! The engine addresses a table by its id, its rows by their index and its columns by grid column (`OfficeEdit::InsertRows`,
//! `DeleteColumns`, `Merge`, `Split`; docs/office/word-table-edit-model.md). The model keeps only the cells that start in a row, so a
//! cell covered from above by a vertical merge has no place in its row. The grid is laid out here from the model's `row_span` and
//! `column_span`, the way Word places cells.
//!
//! A selection across paragraphs (`story_range`) covers the cells its two ends are in, widened to whole merged cells, as Word
//! widens it. Without a selection the caret's cell is the one covered, and it counts one row and one column.

use std::collections::HashSet;

use designllm_contracts::{ArtifactBody, ArtifactKind, BorderMode, BorderSide, FlowBlock, FlowDocument, OfficeEdit, Operation, SplitInto, StylePatch, Table, VerticalAlign};
use serde_json::Value;

use super::kind_commands::intents_of;
use super::state::PendingAction;
use super::DesktopApp;

/// A cell of a table on its grid: its row, its index among the cells of that row in the model, its first grid column and its spans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GridCell {
    pub(super) row: u32,
    pub(super) index: usize,
    pub(super) column: u32,
    pub(super) row_span: u32,
    pub(super) column_span: u32,
}

/// The cells a caret or a selection covers in one table: the grid rectangle `top..=bottom` by `left..=right` and the cells whose
/// top-left corner lies in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Covered {
    pub(super) table_id: String,
    pub(super) top: u32,
    pub(super) bottom: u32,
    pub(super) left: u32,
    pub(super) right: u32,
    pub(super) cells: Vec<GridCell>,
}

impl Covered {
    /// The rows the selection covers: the count that Word's insert and delete commands act on.
    pub(super) fn rows(&self) -> u32 {
        self.bottom - self.top + 1
    }

    /// The grid columns the selection covers.
    pub(super) fn columns(&self) -> u32 {
        self.right - self.left + 1
    }

    /// The one covered cell when it is a merged one.
    pub(super) fn merged_cell(&self) -> Option<&GridCell> {
        match self.cells.as_slice() {
            [cell] if cell.row_span > 1 || cell.column_span > 1 => Some(cell),
            _ => None,
        }
    }
}

/// The cell that holds a paragraph: its table (the innermost one when tables nest), its row and its index in the row.
#[derive(Clone, Copy, Debug)]
pub(super) struct CellAt<'a> {
    pub(super) table: &'a Table,
    pub(super) row: u32,
    pub(super) index: usize,
}

/// The cell of the innermost table that holds the paragraph `paragraph`, if the paragraph is in a table.
pub(super) fn cell_of<'a>(document: &'a FlowDocument, paragraph: &str) -> Option<CellAt<'a>> {
    document.sections.iter().find_map(|section| find(&section.blocks, paragraph))
}

fn find<'a>(blocks: &'a [FlowBlock], paragraph: &str) -> Option<CellAt<'a>> {
    blocks.iter().find_map(|block| {
        let FlowBlock::Table(table) = block else { return None };
        table.rows.iter().enumerate().find_map(|(row, cells)| {
            cells.iter().enumerate().find_map(|(index, cell)| {
                if let Some(inner) = find(&cell.blocks, paragraph) {
                    return Some(inner);
                }
                let direct = cell.blocks.iter().any(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == paragraph));
                direct.then_some(CellAt { table, row: row as u32, index })
            })
        })
    })
}

/// The cells of `table` on its grid, in row order. A vertical merge from an upper row takes the grid columns it covers.
pub(super) fn grid(table: &Table) -> Vec<GridCell> {
    let mut taken: HashSet<(u32, u32)> = HashSet::new();
    let mut cells = Vec::new();
    for (row, row_cells) in table.rows.iter().enumerate() {
        let row = row as u32;
        let mut column = 0;
        for (index, cell) in row_cells.iter().enumerate() {
            while taken.contains(&(row, column)) {
                column += 1;
            }
            let (row_span, column_span) = (cell.row_span.max(1), cell.column_span.max(1));
            for r in row..row + row_span {
                for c in column..column + column_span {
                    taken.insert((r, c));
                }
            }
            cells.push(GridCell { row, index, column, row_span, column_span });
            column += column_span;
        }
    }
    cells
}

fn cell_on_grid(cells: &[GridCell], at: &CellAt) -> Option<GridCell> {
    cells.iter().find(|cell| cell.row == at.row && cell.index == at.index).copied()
}

/// The cells the caret's cell covers: that cell's top-left grid position and one row and one column.
pub(super) fn caret_cells(document: &FlowDocument, paragraph: &str) -> Option<Covered> {
    let at = cell_of(document, paragraph)?;
    let cell = cell_on_grid(&grid(at.table), &at)?;
    Some(Covered {
        table_id: at.table.id.clone(),
        top: cell.row,
        bottom: cell.row,
        left: cell.column,
        right: cell.column,
        cells: vec![cell],
    })
}

/// The cells a selection from `anchor` to `focus` covers, when both ends are in cells of one table. The rectangle takes in every
/// merged cell it touches until none crosses its edge.
pub(super) fn selected_cells(document: &FlowDocument, anchor: &str, focus: &str) -> Option<Covered> {
    let (from, to) = (cell_of(document, anchor)?, cell_of(document, focus)?);
    if from.table.id != to.table.id {
        return None;
    }
    let cells = grid(from.table);
    let (a, b) = (cell_on_grid(&cells, &from)?, cell_on_grid(&cells, &to)?);
    let mut rect = [
        a.row.min(b.row),
        (a.row + a.row_span - 1).max(b.row + b.row_span - 1),
        a.column.min(b.column),
        (a.column + a.column_span - 1).max(b.column + b.column_span - 1),
    ];
    loop {
        let before = rect;
        for cell in &cells {
            let (bottom, right) = (cell.row + cell.row_span - 1, cell.column + cell.column_span - 1);
            let touches = cell.row <= rect[1] && bottom >= rect[0] && cell.column <= rect[3] && right >= rect[2];
            if touches {
                rect = [rect[0].min(cell.row), rect[1].max(bottom), rect[2].min(cell.column), rect[3].max(right)];
            }
        }
        if rect == before {
            break;
        }
    }
    let [top, bottom, left, right] = rect;
    let inside = cells.into_iter().filter(|cell| (top..=bottom).contains(&cell.row) && (left..=right).contains(&cell.column)).collect();
    Some(Covered { table_id: from.table.id.clone(), top, bottom, left, right, cells: inside })
}

/// The table with `id`, at any depth.
pub(super) fn table_by_id<'a>(document: &'a FlowDocument, id: &str) -> Option<&'a Table> {
    fn within<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<&'a Table> {
        blocks.iter().find_map(|block| match block {
            FlowBlock::Table(table) if table.id == id => Some(table),
            FlowBlock::Table(table) => table.rows.iter().flatten().find_map(|cell| within(&cell.blocks, id)),
            _ => None,
        })
    }
    document.sections.iter().find_map(|section| within(&section.blocks, id))
}

/// The first paragraph of the cell that covers grid position (`row`, `column`), when that cell starts with a paragraph.
fn paragraph_covering(table: &Table, row: u32, column: u32) -> Option<String> {
    let cells = grid(table);
    let cell = cells.iter().find(|c| (c.row..c.row + c.row_span).contains(&row) && (c.column..c.column + c.column_span).contains(&column))?;
    match table.rows.get(cell.row as usize)?.get(cell.index)?.blocks.first()? {
        FlowBlock::Paragraph(paragraph) => Some(paragraph.id.clone()),
        _ => None,
    }
}

/// The paragraph the caret goes to when the rows or columns of `covered` are deleted: the cell that moves into their place, or the
/// one before them when none follows (Word's caret after a delete).
pub(super) fn caret_after_delete(table: &Table, covered: &Covered, rows: bool) -> Option<String> {
    if rows {
        let below = covered.bottom + 1;
        if (below as usize) < table.rows.len() {
            return paragraph_covering(table, below, covered.left);
        }
        return covered.top.checked_sub(1).and_then(|above| paragraph_covering(table, above, covered.left));
    }
    let columns = grid(table).iter().map(|c| c.column + c.column_span).max().unwrap_or(0);
    if covered.right + 1 < columns {
        return paragraph_covering(table, covered.top, covered.right + 1);
    }
    covered.left.checked_sub(1).and_then(|before| paragraph_covering(table, covered.top, before))
}

/// The operation a 표 레이아웃 command sends for `covered`. `split` is the `rows` and `columns` of the Split Cells popover.
pub(super) fn table_operation(id: &str, covered: &Covered, split: (u32, u32)) -> Result<Operation, String> {
    let object_id = covered.table_id.clone();
    let edit = match id {
        "doc.table.insert_rows_above" => OfficeEdit::InsertRows { row: covered.top, count: covered.rows(), above: true },
        // Word's Insert Below copies the selected row, so the new rows go in before the row under the selection's bottom.
        "doc.table.insert_rows_below" => OfficeEdit::InsertRows { row: covered.bottom + 1, count: covered.rows(), above: false },
        "doc.table.insert_columns_left" => OfficeEdit::InsertColumns { column: covered.left, count: covered.columns() },
        "doc.table.insert_columns_right" => OfficeEdit::InsertColumns { column: covered.right + 1, count: covered.columns() },
        "doc.table.delete_rows" => OfficeEdit::DeleteRows { row: covered.top, count: covered.rows() },
        "doc.table.delete_columns" => OfficeEdit::DeleteColumns { column: covered.left, count: covered.columns() },
        "doc.table.delete_table" => return Ok(Operation::RemoveNode { node_id: object_id }),
        "doc.table.merge_cells" => {
            if covered.cells.len() < 2 {
                return Err("병합할 칸을 두 개 이상 고르세요".into());
            }
            OfficeEdit::Merge { row: covered.top, column: covered.left, row_span: covered.rows(), column_span: covered.columns() }
        }
        "doc.table.split_cell" => {
            let [cell] = covered.cells.as_slice() else {
                return Err("나눌 칸을 하나만 고르세요".into());
            };
            let (rows, columns) = split;
            OfficeEdit::Split { row: cell.row, column: cell.column, into: Some(SplitInto { rows, columns }) }
        }
        other => return Err(format!("{other} is not a 표 레이아웃 command")),
    };
    Ok(Operation::EditOfficeObject { object_id, edit })
}

/// The operation a 표 레이아웃 command sends to the HWP and HWPX engines. Hangul adds one line next to the caret's cell, past the
/// whole of a merged cell, and its delete takes every line the cell covers (docs/office/hangul-table-model.md), so `covered` is
/// the whole cell. The engines refuse Word's own option `above`. `split` cuts one cell that is not merged; a merged one goes back to
/// the cells it was made of (병합 해제).
pub(super) fn hangul_table_operation(id: &str, covered: &Covered, split: (u32, u32)) -> Result<Operation, String> {
    let edit = match id {
        "doc.table.insert_rows_above" => OfficeEdit::InsertRows { row: covered.top, count: 1, above: false },
        "doc.table.insert_rows_below" => OfficeEdit::InsertRows { row: covered.bottom + 1, count: 1, above: false },
        "doc.table.insert_columns_left" => OfficeEdit::InsertColumns { column: covered.left, count: 1 },
        "doc.table.insert_columns_right" => OfficeEdit::InsertColumns { column: covered.right + 1, count: 1 },
        "doc.table.unmerge_cell" => match covered.merged_cell() {
            Some(cell) => OfficeEdit::Split { row: cell.row, column: cell.column, into: None },
            None => return Err("병합된 셀에 커서를 놓으세요".into()),
        },
        "doc.table.split_cell" => {
            if covered.merged_cell().is_some() {
                return Err("병합된 셀은 병합 해제로 나누세요".into());
            }
            if split == (1, 1) {
                return Err("두 칸 이상으로 나누세요".into());
            }
            return table_operation(id, covered, split);
        }
        "doc.table.delete_rows" | "doc.table.delete_columns" | "doc.table.delete_table" | "doc.table.merge_cells" => {
            return table_operation(id, covered, (1, 1));
        }
        other => return Err(format!("{other} is not a Hangul table command")),
    };
    Ok(Operation::EditOfficeObject { object_id: covered.table_id.clone(), edit })
}

/// The `rows` and `columns` of a Split Cells request: Word's defaults are two columns and one row.
pub(super) fn split_args(args: &Value) -> Result<(u32, u32), String> {
    let count = |key: &str, default: u64| -> Result<u32, String> {
        let value = args.get(key).and_then(Value::as_u64).unwrap_or(default);
        if (1..=63).contains(&value) { Ok(value as u32) } else { Err("나눌 행과 열은 1에서 63 사이로 고르세요".into()) }
    };
    Ok((count("rows", 1)?, count("columns", 2)?))
}

/// The operation of the 셀 크기 and 맞춤 commands for `covered` in `table`: the height of one row in points, or the vertical
/// alignment of every covered cell.
pub(super) fn cell_operation(id: &str, table: &Table, covered: &Covered, args: &Value) -> Result<Operation, String> {
    if id == "doc.table.row_height" {
        let height = args.get("height").and_then(Value::as_f64).ok_or("행 높이를 적으세요")?;
        if covered.rows() > 1 {
            return Err("높이를 바꿀 행을 하나만 고르세요".into());
        }
        return Ok(Operation::EditOfficeObject { object_id: covered.table_id.clone(), edit: OfficeEdit::RowHeight { row: covered.top, height } });
    }
    let align = match args.get("align").and_then(Value::as_str) {
        Some("top") => VerticalAlign::Top,
        Some("middle") => VerticalAlign::Middle,
        Some("bottom") => VerticalAlign::Bottom,
        _ => return Err("위쪽, 중간, 아래쪽 맞춤 중에서 고르세요".into()),
    };
    let cell = |at: &GridCell| table.rows.get(at.row as usize).and_then(|row| row.get(at.index)).map(|cell| cell.id.clone());
    let node_ids = covered.cells.iter().filter_map(cell).collect();
    Ok(Operation::SetStyle { node_ids, patch: StylePatch { vertical_align: Some(align), ..StylePatch::default() } })
}

/// The operations of the 테두리 and 음영 commands of 표 레이아웃 on the covered cells. A side is that edge of the covered area, toggled as
/// Word toggles it; `outside` is its four edges, `all` the four sides of each cell, and `none` takes every line away.
pub(super) fn frame_operations(id: &str, table: &Table, covered: &Covered, args: &Value) -> Result<Vec<Operation>, String> {
    let ids = |on: &dyn Fn(&GridCell) -> bool| -> Vec<String> {
        let cells = covered.cells.iter().filter(|cell| on(cell));
        cells.filter_map(|at| table.rows.get(at.row as usize)?.get(at.index).map(|cell| cell.id.clone())).collect()
    };
    let change = |paragraph_ids, borders, border_mode, shading| Operation::SetBordersShading { paragraph_ids, range: None, borders, border_mode, shading };
    if id == "doc.table.cell_shading" {
        let color = args.get("color").and_then(Value::as_str).map(str::trim).filter(|color| !color.is_empty()).ok_or("음영 색을 고르세요")?;
        return Ok(vec![change(ids(&|_| true), None, BorderMode::Add, Some(color.to_owned()))]);
    }
    let edge = |side: BorderSide, mode| {
        let on = |cell: &GridCell| match side {
            BorderSide::Top => cell.row == covered.top,
            BorderSide::Bottom => cell.row + cell.row_span > covered.bottom,
            BorderSide::Left => cell.column == covered.left,
            BorderSide::Right => cell.column + cell.column_span > covered.right,
        };
        change(ids(&on), Some(vec![side]), mode, None)
    };
    const SIDES: [BorderSide; 4] = [BorderSide::Top, BorderSide::Bottom, BorderSide::Left, BorderSide::Right];
    Ok(match args.get("borders").and_then(Value::as_str) {
        Some("top") => vec![edge(BorderSide::Top, BorderMode::Toggle)],
        Some("bottom") => vec![edge(BorderSide::Bottom, BorderMode::Toggle)],
        Some("left") => vec![edge(BorderSide::Left, BorderMode::Toggle)],
        Some("right") => vec![edge(BorderSide::Right, BorderMode::Toggle)],
        Some("outside") => SIDES.map(|side| edge(side, BorderMode::Add)).into(),
        Some("all") => vec![change(ids(&|_| true), Some(SIDES.into()), BorderMode::Add, None)],
        Some("none") => vec![change(ids(&|_| true), Some(Vec::new()), BorderMode::Replace, None)],
        _ => return Err("테두리 방향을 고르세요".into()),
    })
}

impl DesktopApp {
    /// The table the caret or the selection is in, in a Word, HWP or HWPX document. `None` outside a table, and in an HWP table
    /// inside another table's cell, which the HWP engine does not edit. In HWP and HWPX the caret covers its whole cell.
    pub(super) fn word_table_cells(&self) -> Option<Covered> {
        let active = self.active.as_ref()?;
        if !matches!(active.kind, ArtifactKind::Docx | ArtifactKind::Hwp | ArtifactKind::Hwpx) {
            return None;
        }
        let ArtifactBody::Flow(document) = &self.artifact.as_ref()?.body else { return None };
        let covered = match self.story_range() {
            Some(range) => selected_cells(document, &range.anchor.paragraph_id, &range.focus.paragraph_id),
            None if active.kind == ArtifactKind::Docx => caret_cells(document, &self.selection_anchor()?),
            None => self.selection_anchor().and_then(|caret| selected_cells(document, &caret, &caret)),
        }?;
        let in_body = |id: &str| document.sections.iter().flat_map(|section| &section.blocks).any(|block| matches!(block, FlowBlock::Table(table) if table.id == id));
        (active.kind != ArtifactKind::Hwp || in_body(&covered.table_id)).then_some(covered)
    }

    /// Runs one 표 레이아웃 command on the table the caret or the selection is in. The engine's refusal comes back as the error.
    /// After a row or column delete the caret goes to the cell that takes the deleted place.
    pub(super) fn word_table_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let covered = self.word_table_cells().ok_or("표 안에 커서를 놓으세요")?;
        if matches!(id, "doc.table.row_height" | "doc.table.align_cells" | "doc.table.cell_borders" | "doc.table.cell_shading") {
            let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else {
                return Err("표 안에 커서를 놓으세요".into());
            };
            let table = table_by_id(document, &covered.table_id).ok_or("표 안에 커서를 놓으세요")?;
            let operations = match id {
                "doc.table.cell_borders" | "doc.table.cell_shading" => frame_operations(id, table, &covered, args)?,
                _ => vec![cell_operation(id, table, &covered, args)?],
            };
            return self.kind_change(operations);
        }
        if id == "doc.table.delete_table" && self.active.as_ref().is_none_or(|a| a.kind != ArtifactKind::Hwpx) && self.floats().contains_key(&covered.table_id) {
            return Err("떠 있는 표는 아직 지울 수 없습니다".into());
        }
        let split = if id == "doc.table.split_cell" { split_args(args)? } else { (1, 1) };
        let operation = if self.active.as_ref().is_some_and(|active| active.kind == ArtifactKind::Docx) {
            table_operation(id, &covered, split)?
        } else {
            hangul_table_operation(id, &covered, split)?
        };
        let caret = match (id, &self.artifact.as_ref().map(|artifact| &artifact.body)) {
            ("doc.table.delete_rows" | "doc.table.delete_columns", Some(ArtifactBody::Flow(document))) => {
                table_by_id(document, &covered.table_id).and_then(|table| caret_after_delete(table, &covered, id == "doc.table.delete_rows"))
            }
            _ => None,
        };
        // The caret is set when the host accepts the change: a selection asked for now would name the revision before it.
        let Some(paragraph_id) = caret else { return self.kind_change(vec![operation]) };
        if self.context.is_none() {
            return Err("작업물을 아직 읽는 중입니다".into());
        }
        let intents = intents_of(std::slice::from_ref(&operation));
        self.apply_operations_for(vec![operation], intents, PendingAction::ApplyWithCaret { paragraph_id });
        Ok(())
    }
}
