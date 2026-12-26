//! Where a selection across paragraphs lies among a Word document's blocks (record 396): the blocks from its first paragraph
//! to its last in one body or cell, and the edits of a selection that crosses table cells or a table's edge.
//!
//! Word widens such a selection to whole cells or rows (measured, `tests/word-oracle/paragraph_range_objects.py`):
//! - cells of one row (cells_*, grid_row_part_*): typing replaces the first cell's content only, Delete empties every selected
//!   cell, Enter leaves the first cell two empty paragraphs. Backspace over the whole row of a one-row table removes the table;
//!   over part of a row, or a row of a longer table, Word did not finish (the hidden instance hung): refused here;
//! - from a paragraph into a cell of a table's last row (before_into_cell): the selection runs to the table's end, the table
//!   goes and the two paragraphs around it join, for typing and Delete alike;
//! - from a cell of a table's first row to a paragraph after it (cell_into_after, first_row_into_after): the whole table goes
//!   and the selected text of that paragraph is replaced; the paragraph before the table stays;
//! - into a row that is not the last one (before_into_first_row): typing does nothing and Delete removes rows: refused here.

use std::collections::HashMap;

use designllm_contracts::{Artifact, FlowBlock, FlowDocument, Operation, Table, TextRange, HWPX_FLOATS_KEY};

use super::story_range::{run_change, RangeEdit, StoryPoint};

/// The floating tables and pictures of an HWPX document by id: the paragraph each stands in, and the graphemes of its text before it.
pub(super) type Floats = HashMap<String, (String, u32)>;

pub(super) fn floats_of(artifact: &Artifact) -> Floats {
    let floats = artifact.native.as_ref().and_then(|native| native.preserved.get(HWPX_FLOATS_KEY));
    floats.and_then(|floats| serde_json::from_value(floats.clone()).ok()).unwrap_or_default()
}

/// A block of a run.
#[derive(Clone, Debug)]
pub(super) struct BlockRef {
    pub(super) id: String,
    pub(super) paragraph: bool,
    /// A table or a picture (not a paragraph, not an opaque block).
    pub(super) object: bool,
}

/// The blocks from a selection's first paragraph to its last, both included, in one body or cell.
#[derive(Clone, Debug)]
pub(super) struct BlockRun {
    pub(super) blocks: Vec<BlockRef>,
    /// The run goes past a section break (a body run only).
    pub(super) crosses_sections: bool,
    /// The first paragraph's length in graphemes.
    pub(super) first_length: u32,
}

pub(super) fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(node) => &node.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// A cell on the way to a paragraph: its table, row and index in the row.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CellStep {
    table: String,
    row: usize,
    column: usize,
}

/// Where a paragraph is: the cells on the way to it (none for the body) and its index among the blocks of its container (the
/// body's blocks are those of every section in turn).
#[derive(Clone, Debug)]
struct Place {
    cells: Vec<CellStep>,
    index: usize,
}

fn place(document: &FlowDocument, id: &str) -> Option<Place> {
    fn find(blocks: &[&FlowBlock], id: &str, cells: &mut Vec<CellStep>) -> Option<usize> {
        for (index, block) in blocks.iter().enumerate() {
            match block {
                FlowBlock::Paragraph(p) if p.id == id => return Some(index),
                FlowBlock::Table(table) => {
                    for (row, cells_of_row) in table.rows.iter().enumerate() {
                        for (column, cell) in cells_of_row.iter().enumerate() {
                            cells.push(CellStep { table: table.id.clone(), row, column });
                            let inner: Vec<&FlowBlock> = cell.blocks.iter().collect();
                            if let Some(found) = find(&inner, id, cells) {
                                return Some(found);
                            }
                            cells.pop();
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }
    let body = body_blocks(document);
    let mut cells = Vec::new();
    let index = find(&body, id, &mut cells)?;
    Some(Place { cells, index })
}

fn body_blocks(document: &FlowDocument) -> Vec<&FlowBlock> {
    document.sections.iter().flat_map(|section| &section.blocks).collect()
}

/// The section of body block `index`.
fn section_of(document: &FlowDocument, index: usize) -> usize {
    let mut left = index;
    for (number, section) in document.sections.iter().enumerate() {
        if left < section.blocks.len() {
            return number;
        }
        left -= section.blocks.len();
    }
    document.sections.len()
}

/// The blocks of the container that `cells` lead to: the body's, or a cell's.
fn container<'a>(document: &'a FlowDocument, cells: &[CellStep]) -> Option<Vec<&'a FlowBlock>> {
    let mut blocks = body_blocks(document);
    for step in cells {
        let table = table_in(&blocks, &step.table)?;
        blocks = table.rows.get(step.row)?.get(step.column)?.blocks.iter().collect();
    }
    Some(blocks)
}

fn table_in<'a>(blocks: &[&'a FlowBlock], id: &str) -> Option<&'a Table> {
    blocks.iter().find_map(|block| match block {
        FlowBlock::Table(table) if table.id == id => Some(table),
        _ => None,
    })
}

fn graphemes(text: &str) -> u32 {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).count() as u32
}

fn length(document: &FlowDocument, id: &str) -> u32 {
    designllm_flow::tree::find_paragraph(document, id).map_or(0, |p| designllm_flow::LogicalParagraph::new(p).len())
}

fn run_of(document: &FlowDocument, blocks: &[&FlowBlock], from: usize, to: usize, crosses_sections: bool) -> Option<BlockRun> {
    let FlowBlock::Paragraph(first) = blocks.get(from)? else { return None };
    Some(BlockRun {
        blocks: blocks[from..=to]
            .iter()
            .map(|block| BlockRef {
                id: block_id(block).to_owned(),
                paragraph: matches!(block, FlowBlock::Paragraph(_)),
                object: matches!(block, FlowBlock::Table(_) | FlowBlock::Image(_)),
            })
            .collect(),
        crosses_sections,
        first_length: length(document, &first.id),
    })
}

/// The blocks from paragraph `first` to paragraph `last` when both are in one body or cell, `first` before `last`.
pub(super) fn block_run(document: &FlowDocument, first: &str, last: &str) -> Option<BlockRun> {
    let (from, to) = (place(document, first)?, place(document, last)?);
    if from.cells != to.cells || from.index > to.index {
        return None;
    }
    let blocks = container(document, &from.cells)?;
    let crosses = from.cells.is_empty() && section_of(document, from.index) != section_of(document, to.index);
    run_of(document, &blocks, from.index, to.index, crosses)
}

const LOST: &str = "선택한 곳을 문서에서 찾을 수 없습니다";
const PART_OF_TABLE: &str = "표의 일부 행에 걸친 선택은 아직 지우거나 덮어쓸 수 없습니다";
const ENTER_AT_TABLE: &str = "표의 가장자리를 넘는 선택 위의 Enter는 아직 할 수 없습니다";

/// The change over a selection that crosses table cells or a table's edge (see the module's rules), as `range_change`.
pub(super) fn across_tables(document: &FlowDocument, start: &StoryPoint, end: &StoryPoint, edit: &RangeEdit, tracking: bool) -> Result<(Vec<Operation>, StoryPoint), String> {
    let other = || Err("여러 행의 칸이나 다른 표로 이어진 선택은 아직 지우거나 덮어쓸 수 없습니다".to_owned());
    let (Some(from), Some(to)) = (place(document, &start.paragraph_id), place(document, &end.paragraph_id)) else { return other() };
    let (n, m) = (from.cells.len(), to.cells.len());
    // Cells of one row of one table.
    if n == m && n > 0 && from.cells[..n - 1] == to.cells[..n - 1] {
        let (a, b) = (&from.cells[n - 1], &to.cells[n - 1]);
        if a.table == b.table && a.row == b.row && a.column < b.column {
            return cells_change(document, &from.cells[..n - 1], a, b.column, edit, tracking);
        }
        return other();
    }
    if tracking {
        return Err("변경 추적 중에는 표의 가장자리를 넘는 선택을 아직 지우거나 덮어쓸 수 없습니다".into());
    }
    // From a paragraph into a cell of a table that follows it in the same body or cell.
    if m == n + 1 && to.cells[..n] == from.cells[..] {
        let step = &to.cells[n];
        let blocks = container(document, &from.cells).ok_or(LOST)?;
        let Some(table_index) = blocks.iter().position(|block| block_id(block) == step.table) else { return other() };
        let FlowBlock::Table(table) = blocks[table_index] else { return other() };
        if table_index < from.index {
            return other();
        }
        if step.row + 1 != table.rows.len() {
            return Err(PART_OF_TABLE.into());
        }
        if *edit == RangeEdit::Enter {
            return Err(ENTER_AT_TABLE.into());
        }
        // Word's selection runs to the table's end: to the start of the paragraph after it, which joins the first.
        let Some(FlowBlock::Paragraph(after)) = blocks.get(table_index + 1) else {
            return Err("표 뒤에 문단이 없어 선택을 지우거나 덮어쓸 수 없습니다".into());
        };
        let crosses = from.cells.is_empty() && section_of(document, from.index) != section_of(document, table_index + 1);
        let run = run_of(document, &blocks, from.index, table_index + 1, crosses).ok_or(LOST)?;
        let end = StoryPoint { paragraph_id: after.id.clone(), at: 0 };
        return run_change(start, &end, &run, edit, false, true);
    }
    // From a cell of a table to a paragraph after it in the body or cell that holds the table.
    if n == m + 1 && from.cells[..m] == to.cells[..] {
        let step = &from.cells[m];
        let blocks = container(document, &to.cells).ok_or(LOST)?;
        let Some(table_index) = blocks.iter().position(|block| block_id(block) == step.table) else { return other() };
        if table_index > to.index {
            return other();
        }
        if step.row != 0 {
            return Err(PART_OF_TABLE.into());
        }
        if *edit == RangeEdit::Enter {
            return Err(ENTER_AT_TABLE.into());
        }
        let typed = match edit {
            RangeEdit::Type(text) => text.clone(),
            _ => String::new(),
        };
        let mut operations: Vec<Operation> =
            blocks[table_index..to.index].iter().rev().map(|block| Operation::RemoveNode { node_id: block_id(block).to_owned() }).collect();
        if end.at > 0 || !typed.is_empty() {
            operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: end.paragraph_id.clone(), start: 0, end: end.at }, text: typed.clone() });
        }
        return Ok((operations, StoryPoint { paragraph_id: end.paragraph_id.clone(), at: graphemes(&typed) }));
    }
    other()
}

/// Cells `first.column..=last_column` of row `first.row` of table `first.table`, in the container `outer` leads to.
fn cells_change(
    document: &FlowDocument,
    outer: &[CellStep],
    first: &CellStep,
    last_column: usize,
    edit: &RangeEdit,
    tracking: bool,
) -> Result<(Vec<Operation>, StoryPoint), String> {
    let blocks = container(document, outer).ok_or(LOST)?;
    let table = table_in(&blocks, &first.table).ok_or(LOST)?;
    let row = table.rows.get(first.row).ok_or(LOST)?;
    if *edit == RangeEdit::Back {
        // Backspace over the whole row of a one-row table removes the table (measured cells_backspace).
        if table.rows.len() == 1 && first.column == 0 && last_column + 1 == row.len() && !tracking {
            let index = blocks.iter().position(|block| block_id(block) == table.id).ok_or(LOST)?;
            let caret = match (blocks.get(index + 1), index.checked_sub(1).and_then(|before| blocks.get(before))) {
                (Some(FlowBlock::Paragraph(after)), _) => StoryPoint { paragraph_id: after.id.clone(), at: 0 },
                (_, Some(FlowBlock::Paragraph(before))) => StoryPoint { paragraph_id: before.id.clone(), at: length(document, &before.id) },
                _ => return Err("표 앞뒤에 문단이 없어 표를 지울 수 없습니다".into()),
            };
            return Ok((vec![Operation::RemoveNode { node_id: table.id.clone() }], caret));
        }
        return Err("행 일부나 여러 행인 표의 칸 위에서는 Backspace를 아직 할 수 없습니다. Delete로 칸을 비울 수 있습니다".into());
    }
    let typed = match edit {
        RangeEdit::Type(text) => text.clone(),
        _ => String::new(),
    };
    // Typing and Enter act on the first cell, Delete on every one.
    let emptied = if *edit == RangeEdit::Delete { last_column } else { first.column };
    let mut operations = Vec::new();
    let mut caret = None;
    for column in first.column..=emptied {
        let cell = row.get(column).ok_or(LOST)?;
        let mut paragraphs = Vec::new();
        for block in &cell.blocks {
            match block {
                FlowBlock::Paragraph(p) => paragraphs.push(p),
                _ => return Err("표나 그림이 든 칸은 아직 비울 수 없습니다".into()),
            }
        }
        let Some(head) = paragraphs.first() else { return Err("빈 칸은 비울 수 없습니다".into()) };
        // A cell emptied keeps one paragraph (measured grid_two_paragraph_cell_type).
        for p in paragraphs[1..].iter().rev() {
            operations.push(Operation::RemoveNode { node_id: p.id.clone() });
        }
        let text = if column == first.column { typed.as_str() } else { "" };
        let head_length = designllm_flow::LogicalParagraph::new(head).len();
        if head_length > 0 || !text.is_empty() {
            operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: head.id.clone(), start: 0, end: head_length }, text: text.to_owned() });
        }
        if column == first.column {
            caret = Some(StoryPoint { paragraph_id: head.id.clone(), at: graphemes(text) });
        }
    }
    let caret = caret.ok_or(LOST)?;
    if *edit == RangeEdit::Enter {
        let new_paragraph_id = designllm_contracts::new_id();
        operations.push(Operation::SplitParagraph { paragraph_id: caret.paragraph_id.clone(), offset: 0, new_paragraph_id: new_paragraph_id.clone() });
        return Ok((operations, StoryPoint { paragraph_id: new_paragraph_id, at: 0 }));
    }
    Ok((operations, caret))
}
