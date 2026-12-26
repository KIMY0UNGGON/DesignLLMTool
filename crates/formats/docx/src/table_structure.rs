//! Rows and columns put into and taken out of a DOCX table, and a cell cut into several, with the XML Word 16 writes (record 487). The rules, their measurements and the
//! numbers of the sections named here are in docs/office/word-table-edit-model.md §8.
//!
//! The edit rewrites the package (`review::package_operation`): the artifact is written, the `w:tbl` of the table is rewritten
//! from its own pieces, and the document is read back (`DocxEngine::rebuild`). A row, a cell or a property that the edit does not
//! touch is copied as it is, and nothing outside the `w:tbl` changes but the notes and comments whose reference goes with a row.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    new_id, Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, ErrorCode, FlowBlock, Id, OfficeEdit, Paragraph, ParagraphFormat, StylePatch, Table, TableCell, VerticalAlign,
};
use designllm_flow as flow;
use designllm_package::xml as bx;
use roxmltree::Node;

use crate::engine::{self, document_of, DocxEngine, Original};
use crate::parse::{grid_skip, is_table_marker};
use crate::tree::{elements, has_part, is_w, node_at, parts_of, remove_part, set_part, w_attr, Part, Tree};
use crate::{diag, footnote, guard, model, props, review, write};

pub(crate) mod cell_format;
mod columns;
mod review_grid;
mod split;

pub(crate) use review_grid::review_grid;

/// The most rows one edit inserts (Word's Insert Table takes 32,767 rows; its ribbon commands insert as many as are selected).
const MOST_NEW: u32 = 1_000;

/// The greatest `w:trHeight` in twips (22 inches, [MS-OI29500] 2.1.180).
const MOST_HEIGHT: f64 = 31_680.0;

/// The `w:cnfStyle` of a row or paragraph in no conditional area of its table style.
const PLAIN_STRIPE: &str = r#"<w:cnfStyle w:val="000000000000" w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:oddVBand="0" w:evenVBand="0" w:oddHBand="0" w:evenHBand="0" w:firstRowFirstColumn="0" w:firstRowLastColumn="0" w:lastRowFirstColumn="0" w:lastRowLastColumn="0"/>"#;

/// What `apply` does to a table: an office edit, or the vertical alignment (`Operation::SetStyle`) or the borders and shading
/// (`Operation::SetBordersShading`) of some of its cells.
#[derive(Clone, Copy)]
pub(crate) enum TableEdit<'a> {
    Office(&'a OfficeEdit),
    AlignCells(&'a [Id], VerticalAlign),
    FormatCells(&'a cell_format::CellFormat<'a>),
}

/// Whether `edit` changes the rows or columns of a table, which this module writes. `ops::merge_table_cells` merges cells.
pub(crate) fn is_structure_edit(edit: &OfficeEdit) -> bool {
    matches!(
        edit,
        OfficeEdit::InsertRows { .. } | OfficeEdit::DeleteRows { .. } | OfficeEdit::InsertColumns { .. } | OfficeEdit::DeleteColumns { .. } | OfficeEdit::Split { .. }
            | OfficeEdit::RowHeight { .. }
    )
}

/// `Operation::SetStyle` with a vertical alignment: the cells `node_ids`, all of one table.
pub(crate) fn align_cells(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    node_ids: &[Id],
    patch: &StylePatch,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Some(align) = patch.vertical_align else { return Err(DltError::invalid("set_style has no vertical_align")) };
    if patch.set_fields().len() > 1 || !patch.clear.is_empty() {
        return Err(DltError::unsupported("vertical_align goes alone in its set_style: it is a property of table cells, and the other fields are of text"));
    }
    let table = cells_table(artifact, node_ids)?.ok_or_else(|| DltError::unsupported("vertical_align is set on table cells in DOCX; give the ids of cells"))?;
    let (next, _, diagnostics) = apply(engine, artifact, original, &table, TableEdit::AlignCells(node_ids, align), context)?;
    Ok((next, node_ids.to_vec(), diagnostics))
}

/// The one table that has the cells `ids`; `None` when the first is not a cell.
fn cells_table(artifact: &Artifact, ids: &[Id]) -> DltResult<Option<Id>> {
    let Some(table) = document_of(artifact)?.sections.iter().find_map(|s| table_of_cell(&s.blocks, ids.first()?)) else { return Ok(None) };
    if let Some(other) = ids.iter().find(|id| !table.rows.iter().flatten().any(|c| c.id == **id)) {
        return Err(DltError::invalid(format!("{other} is not a cell of the table {}; change the cells of one table at a time", table.id)));
    }
    Ok(Some(table.id.clone()))
}

/// The table that has the cell `id`, the innermost one.
fn table_of_cell<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<&'a Table> {
    blocks.iter().find_map(|block| match block {
        FlowBlock::Table(table) if table.rows.iter().flatten().any(|c| c.id == id) => Some(table),
        FlowBlock::Table(table) => table.rows.iter().flatten().find_map(|c| table_of_cell(&c.blocks, id)),
        _ => None,
    })
}

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    table_id: &str,
    edit: TableEdit<'_>,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let tracking = engine::native_of(artifact)?.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true);
    let bytes = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let before = package.part(&doc_part)?.to_vec();
    // The records name places of the part they were read from: with unsaved edits the written package is read back first.
    let base = if guard::open_input_package(&original.bytes)?.part(&original.doc_part)? == before.as_slice() {
        artifact.clone()
    } else {
        engine.rebuild(artifact, &bytes, "table edit", context)?
    };
    let records = model::records_from_mappings(&engine::native_of(&base)?.mappings)?;
    let Some(model::Rec::Table { path: Some(path), .. }) = records.get(table_id) else {
        return Err(DltError::new(ErrorCode::NotFound, format!("table {table_id} was not found in the document")));
    };
    let mut marks = if tracking {
        let next = review::highest_w_id(&package, &review::story_parts(&package, &doc_part)?)? + 1;
        Some(Marks::new(model::REVISION_AUTHOR, &model::now_utc(), next)?)
    } else {
        None
    };

    let tree = Tree::parse(&before)?;
    if tree.root().lookup_namespace_uri(Some("w")) != Some(crate::tree::NS_W) {
        return Err(DltError::unsupported("the document part does not use the w prefix for WordprocessingML"));
    }
    let node = node_at(tree.root(), path)
        .filter(|n| is_w(*n, "tbl"))
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("table {table_id} is not at its recorded place")))?;
    let mut table = TableXml::read(&tree, node)?;
    let cells = table.model_cells();
    let mut diagnostics = Vec::new();
    let removed = match edit {
        TableEdit::AlignCells(..) | TableEdit::FormatCells(_) => {
            let ids = match edit {
                TableEdit::FormatCells(format) => format.ids,
                TableEdit::AlignCells(ids, _) => ids,
                TableEdit::Office(_) => &[],
            };
            let mut document = document_of(&base)?.clone();
            let rows = &flow::tree::find_table_mut(&mut document, table_id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {table_id} was not found in the document")))?.rows;
            let chosen = |r: usize, c: usize| cells.get(&(r, c)).and_then(|place| rows.get(r)?.get(*place)).is_some_and(|cell| ids.contains(&cell.id));
            match edit {
                TableEdit::FormatCells(format) => table.format_cells(&chosen, format, &original.styles)?,
                TableEdit::AlignCells(_, align) => table.align_cells(&chosen, align, &mut marks),
                TableEdit::Office(_) => {}
            }
            Vec::new()
        }
        TableEdit::Office(OfficeEdit::RowHeight { row, height }) => {
            table.set_row_height(*row, *height, &mut marks)?;
            Vec::new()
        }
        TableEdit::Office(OfficeEdit::InsertRows { row, count, above }) => {
            table.insert_rows(*row, *count, *above, &mut marks)?;
            Vec::new()
        }
        TableEdit::Office(OfficeEdit::DeleteRows { row, count }) => {
            let (removed, untracked) = table.delete_rows(*row, *count, &mut marks)?;
            if untracked {
                diagnostics.push(diag::info(
                    diag::TABLE_DELETED_UNTRACKED,
                    "the row holds a cell merged over rows: it was deleted without a tracked change, as Word does with Track Changes on",
                    Some(&table_id.to_string()),
                ));
            }
            removed
        }
        TableEdit::Office(OfficeEdit::InsertColumns { column, count }) => {
            table.insert_columns(*column, *count, &mut marks)?;
            Vec::new()
        }
        TableEdit::Office(OfficeEdit::DeleteColumns { column, count }) => {
            let removed = table.delete_columns(*column, *count, &mut marks)?;
            if tracking {
                diagnostics.push(diag::info(
                    diag::TABLE_DELETED_UNTRACKED,
                    "the cells of the columns were deleted without a tracked change, as Word does with Track Changes on; only the change of the table's properties is tracked",
                    Some(&table_id.to_string()),
                ));
            }
            removed
        }
        TableEdit::Office(OfficeEdit::Split { row, column, into: Some(into) }) => {
            let place = table.cell_at(*row, *column).and_then(|(r, c)| cells.get(&(r, c)).copied()).unwrap_or(0);
            let lines = split::row_lines(node, &original.styles, *row as usize);
            table.split_cell(*row, *column, *into, &original.styles, &|| split::laid_out_height(engine, &base, table_id, (*row as usize, place), lines, context))?;
            Vec::new()
        }
        TableEdit::Office(OfficeEdit::Split { into: None, .. }) => {
            return Err(DltError::unsupported(
                "split without into undoes a merge, which DOCX tables do not support; give into {rows, columns} to cut a cell that is not merged",
            ))
        }
        TableEdit::Office(other) => return Err(DltError::invalid(format!("{other:?} is not a table structure edit"))),
    };

    let span = tree.span(node);
    let mut written = before[..span.start].to_vec();
    written.extend_from_slice(table.xml().as_bytes());
    written.extend_from_slice(&before[span.end..]);
    package.set_part(&doc_part, written)?;
    // Word deletes a comment, a footnote or an endnote with its reference.
    let comments: BTreeSet<String> = removed
        .iter()
        .flat_map(|n| n.descendants())
        .filter(|n| is_w(*n, "commentReference"))
        .filter_map(|n| w_attr(n, "id").map(str::to_string))
        .collect();
    review::drop_comments(&mut package, &doc_part, &comments)?;
    footnote::drop_dereferenced(&mut package, &doc_part, &before)?;
    let rewritten = package.encode()?;

    // The document as it is after the edit, so that the cells that stay keep their ids when it is read back.
    let mut expected = base;
    let ArtifactBody::Flow(document) = &mut expected.body else {
        return Err(DltError::new(ErrorCode::IntegrityError, "the DOCX artifact body is not a flow document"));
    };
    let model_table =
        flow::tree::find_table_mut(document, table_id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {table_id} was not found in the document")))?;
    model_table.rows = table.model_rows(model_table, &cells)?;
    let shape: Vec<usize> = model_table.rows.iter().map(Vec::len).collect();
    let mut next = engine.rebuild(&expected, &rewritten, "table edit", context)?;
    let ArtifactBody::Flow(document) = &mut next.body else {
        return Err(DltError::new(ErrorCode::IntegrityError, "the DOCX artifact body is not a flow document"));
    };
    let read: Option<Vec<usize>> = flow::tree::find_table_mut(document, table_id).map(|t| t.rows.iter().map(Vec::len).collect());
    if read.as_ref() != Some(&shape) {
        return Err(DltError::new(ErrorCode::UnsafeRoundtrip, format!("the edited table would be read back with other rows and cells ({read:?}, expected {shape:?})")));
    }
    Ok((next, vec![table_id.to_string()], diagnostics))
}

/// The author, date and next id of the tracked changes this edit writes.
pub(crate) struct Marks {
    author: String,
    date: String,
    next: i64,
}

impl Marks {
    pub(crate) fn new(author: &str, date: &str, next: i64) -> DltResult<Self> {
        Ok(Marks { author: bx::escape_attr(author)?, date: bx::escape_attr(date)?, next })
    }

    /// The id the next change takes.
    pub(crate) fn next(&self) -> i64 {
        self.next
    }

    /// The attributes of the next change.
    fn attributes(&mut self) -> String {
        let id = self.next;
        self.next += 1;
        format!(r#"w:id="{id}" w:author="{}" w:date="{}""#, self.author, self.date)
    }
}

/// A property element (`w:tcPr`, `w:trPr`, `w:tblPrEx`, `w:tblPr`): its own bytes until a child changes.
#[derive(Clone)]
struct Props {
    tag: &'static str,
    raw: String,
    parts: Vec<Part>,
    edited: bool,
}

impl Props {
    fn read(tree: &Tree<'_>, node: Option<Node<'_, '_>>, tag: &'static str) -> Self {
        let (raw, parts) = match node {
            Some(node) => (text(tree, node), parts_of(tree, node, rank_of(tag))),
            None => (String::new(), Vec::new()),
        };
        Props { tag, raw, parts, edited: false }
    }

    fn get(&self, key: &str) -> Option<&[u8]> {
        self.parts.iter().find(|p| p.key == key).map(|p| p.bytes.as_slice())
    }

    fn set(&mut self, key: &str, markup: impl Into<Vec<u8>>) {
        set_part(&mut self.parts, key, rank_of(self.tag)(key).unwrap_or(u32::MAX), markup.into());
        self.edited = true;
    }

    fn remove(&mut self, keys: &[&str]) {
        for key in keys.iter().filter(|key| has_part(&self.parts, key)).copied().collect::<Vec<_>>() {
            remove_part(&mut self.parts, key);
            self.edited = true;
        }
    }

    /// The children as they are, without the change `w:…Change`.
    fn current(&self) -> String {
        let change = format!("{}Change", self.tag);
        self.parts.iter().filter(|p| p.key != change).map(|p| String::from_utf8_lossy(&p.bytes)).collect()
    }

    /// Writes the tracked change of these properties, whose children were `old`; an earlier change keeps its older state.
    fn track(&mut self, old: &str, marks: &mut Marks) {
        let (tag, change) = (self.tag, format!("{}Change", self.tag));
        if !has_part(&self.parts, &change) {
            let markup = format!("<{change} {}><{tag}>{old}</{tag}></{change}>", marks.attributes());
            self.set(&change, markup);
        }
    }

    fn xml(&self) -> String {
        if !self.edited {
            return self.raw.clone();
        }
        if self.parts.is_empty() {
            return String::new();
        }
        let children: String = self.parts.iter().map(|p| String::from_utf8_lossy(&p.bytes)).collect();
        format!("<{0}>{children}</{0}>", self.tag)
    }
}

fn rank_of(tag: &str) -> fn(&str) -> Option<u32> {
    fn row(key: &str) -> Option<u32> {
        const ORDER: [&str; 15] = [
            "w:cnfStyle", "w:divId", "w:gridBefore", "w:gridAfter", "w:wBefore", "w:wAfter", "w:cantSplit", "w:trHeight", "w:tblHeader",
            "w:tblCellSpacing", "w:jc", "w:hidden", "w:ins", "w:del", "w:trPrChange",
        ];
        ORDER.iter().position(|k| *k == key).map(|p| p as u32 + 1)
    }
    fn exception(key: &str) -> Option<u32> {
        if key == "w:tblPrExChange" || key == "w:tblPrChange" { Some(100) } else { props::tblpr_rank(key) }
    }
    match tag {
        "w:tcPr" => props::tcpr_rank,
        "w:trPr" => row,
        _ => exception,
    }
}

/// How a cell takes part in a merge over rows (`w:vMerge`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Merge {
    None,
    Head,
    Continued,
}

/// A part of a cell's content: one of its own paragraphs, or what stands between two of them.
#[derive(Clone)]
struct Piece {
    paragraph: bool,
    markup: String,
}

#[derive(Clone)]
struct CellXml<'t> {
    /// What stands before the cell in its row: white space and range marks.
    lead: String,
    /// The cell as it is in the file, until it changes.
    raw: Option<String>,
    open: String,
    pr: Props,
    /// What stands after `w:tcPr`.
    body: Vec<Piece>,
    node: Option<Node<'t, 't>>,
    /// The first grid column of the cell.
    start: usize,
    /// The row and cell of the file this cell is.
    origin: Option<(usize, usize)>,
}

impl CellXml<'_> {
    fn merge(&self) -> Merge {
        match self.pr.get("w:vMerge") {
            None => Merge::None,
            Some(bytes) if String::from_utf8_lossy(bytes).contains("restart") => Merge::Head,
            Some(_) => Merge::Continued,
        }
    }

    fn set_merge(&mut self, merge: Merge) {
        match merge {
            Merge::None => self.pr.remove(&["w:vMerge"]),
            Merge::Head => self.pr.set("w:vMerge", r#"<w:vMerge w:val="restart"/>"#),
            Merge::Continued => self.pr.set("w:vMerge", "<w:vMerge/>"),
        }
        self.raw = None;
    }

    /// The grid columns of the cell.
    fn span(&self) -> usize {
        self.pr.get("w:gridSpan").and_then(|b| attribute(&String::from_utf8_lossy(b), "w:val")?.trim().parse().ok()).unwrap_or(1).max(1)
    }

    fn set_span(&mut self, span: usize) {
        if span == 1 { self.pr.remove(&["w:gridSpan"]) } else { self.pr.set("w:gridSpan", format!(r#"<w:gridSpan w:val="{span}"/>"#)) }
        self.raw = None;
    }

    /// The kind of the cell's preferred width (`w:tcW`): `dxa`, `pct` or `auto`.
    fn width_kind(&self) -> String {
        self.pr.get("w:tcW").map_or_else(|| "auto".into(), |b| attribute(&String::from_utf8_lossy(b), "w:type").unwrap_or_else(|| "dxa".into()))
    }

    fn xml(&self) -> String {
        match &self.raw {
            Some(raw) => raw.clone(),
            None => format!("{}{}{}</w:tc>", self.open, self.pr.xml(), self.body.iter().map(|p| p.markup.as_str()).collect::<String>()),
        }
    }
}

#[derive(Clone)]
struct RowXml<'t> {
    /// What stands before the row in its table: white space and range marks.
    lead: String,
    raw: Option<String>,
    open: String,
    exceptions: Props,
    pr: Props,
    cells: Vec<CellXml<'t>>,
    /// What stands after the last cell, with the end tag.
    tail: String,
    /// The grid columns left empty before the first cell; the model holds them as one empty cell.
    before: usize,
    node: Option<Node<'t, 't>>,
    origin: Option<usize>,
}

impl RowXml<'_> {
    fn xml(&self) -> String {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let cells: String = self.cells.iter().map(|c| format!("{}{}", c.lead, c.xml())).collect();
        format!("{}{}{}{cells}{}", self.open, self.exceptions.xml(), self.pr.xml(), self.tail)
    }
}

struct TableXml<'t> {
    tree: &'t Tree<'t>,
    node: Node<'t, 't>,
    /// The start tag, `w:tblPr` and `w:tblGrid`.
    head: String,
    rows: Vec<RowXml<'t>>,
    /// What stands after the last row, with the end tag.
    tail: String,
}

impl<'t> TableXml<'t> {
    fn read(tree: &'t Tree<'t>, table: Node<'t, 't>) -> DltResult<Self> {
        let span = tree.span(table);
        let raw = |from: usize, to: usize| slice(tree, from, to);
        let mut head_end = tree.start_tag(&span)?.end;
        let mut cursor = head_end;
        let mut rows = Vec::new();
        for child in elements(table) {
            let at = tree.span(child);
            if is_w(child, "tblPr") || is_w(child, "tblGrid") {
                (head_end, cursor) = (at.end, at.end);
            } else if is_w(child, "tr") {
                let mut row = Self::read_row(tree, child, rows.len())?;
                row.lead = raw(cursor, at.start);
                rows.push(row);
                cursor = at.end;
            } else if !is_table_marker(child) {
                return Err(DltError::unsupported("the table has a content control or other markup around its rows; its rows and columns cannot be edited"));
            }
        }
        Ok(TableXml { tree, node: table, head: raw(span.start, head_end), rows, tail: raw(cursor, span.end) })
    }

    fn read_row(tree: &'t Tree<'t>, row: Node<'t, 't>, index: usize) -> DltResult<RowXml<'t>> {
        let span = tree.span(row);
        let open = tree.start_tag(&span)?;
        let find = |name: &str| elements(row).into_iter().find(|n| is_w(*n, name));
        let (exceptions, pr) = (Props::read(tree, find("tblPrEx"), "w:tblPrEx"), Props::read(tree, find("trPr"), "w:trPr"));
        let before = grid_skip(row, "gridBefore");
        let (mut cells, mut gap, mut cursor, mut start) = (Vec::new(), String::new(), open.end, before);
        for child in elements(row) {
            let at = tree.span(child);
            if is_table_marker(child) {
                continue;
            }
            gap.push_str(&slice(tree, cursor, at.start));
            cursor = at.end;
            if is_w(child, "tblPrEx") || is_w(child, "trPr") {
                continue;
            }
            if !is_w(child, "tc") {
                return Err(DltError::unsupported("the table has a content control or other markup around its cells; its rows and columns cannot be edited"));
            }
            let mut cell = Self::read_cell(tree, child, start)?;
            start += child_value(child, "gridSpan").unwrap_or(1).max(1) as usize;
            cell.origin = Some((index, cells.len()));
            cell.lead = std::mem::take(&mut gap);
            cells.push(cell);
        }
        let tail = format!("{gap}{}", slice(tree, cursor, span.end));
        Ok(RowXml {
            lead: String::new(),
            raw: Some(text(tree, row)),
            open: slice(tree, open.start, open.end),
            exceptions,
            pr,
            cells,
            tail,
            before,
            node: Some(row),
            origin: Some(index),
        })
    }

    fn read_cell(tree: &'t Tree<'t>, cell: Node<'t, 't>, start: usize) -> DltResult<CellXml<'t>> {
        let span = tree.span(cell);
        let open = tree.start_tag(&span)?;
        let properties = elements(cell).into_iter().find(|n| is_w(*n, "tcPr"));
        let pr = Props::read(tree, properties, "w:tcPr");
        if pr.get("w:hMerge").is_some() {
            return Err(DltError::unsupported("the table merges cells with w:hMerge (Word 97 markup); its rows and columns cannot be edited"));
        }
        let mut body = Vec::new();
        let mut cursor = properties.map_or(open.end, |n| tree.span(n).end);
        let mut push = |paragraph: bool, markup: String| if !markup.is_empty() { body.push(Piece { paragraph, markup }) };
        for paragraph in elements(cell).into_iter().filter(|n| is_w(*n, "p")) {
            let at = tree.span(paragraph);
            push(false, slice(tree, cursor, at.start));
            push(true, slice(tree, at.start, at.end));
            cursor = at.end;
        }
        let rest = slice(tree, cursor, span.end);
        push(false, rest[..rest.rfind("</").unwrap_or(rest.len())].to_string());
        Ok(CellXml {
            lead: String::new(),
            raw: Some(text(tree, cell)),
            open: slice(tree, open.start, open.end),
            pr,
            body,
            node: Some(cell),
            start,
            origin: None,
        })
    }

    /// The place of the cell that starts at grid column `column` of row `row`.
    fn cell_at(&self, row: u32, column: u32) -> Option<(usize, usize)> {
        let row = row as usize;
        Some((row, self.rows.get(row)?.cells.iter().position(|c| c.start == column as usize)?))
    }

    fn xml(&self) -> String {
        let rows: String = self.rows.iter().map(|r| format!("{}{}", r.lead, r.xml())).collect();
        format!("{}{rows}{}", self.head, self.tail)
    }

    /// The place in the model's row of each cell of the file that the model holds: a cell that goes on from the row above is part
    /// of the cell there.
    fn model_cells(&self) -> BTreeMap<(usize, usize), usize> {
        let mut out = BTreeMap::new();
        for (r, row) in self.rows.iter().enumerate() {
            let mut next = usize::from(row.before > 0);
            for (c, cell) in row.cells.iter().enumerate() {
                if cell.merge() != Merge::Continued {
                    out.insert((r, c), next);
                    next += 1;
                }
            }
        }
        out
    }

    /// The model's rows after the edit: the cells of `old` that stay, and an empty cell with a new id for each new one.
    fn model_rows(&self, old: &Table, places: &BTreeMap<(usize, usize), usize>) -> DltResult<Vec<Vec<TableCell>>> {
        let known = |r: usize, i: usize| {
            old.rows.get(r).and_then(|row| row.get(i)).cloned().ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "the table's cells are not those of the file"))
        };
        self.rows
            .iter()
            .map(|row| {
                let mut cells = Vec::new();
                if row.before > 0 {
                    cells.push(row.origin.map_or_else(|| Ok(new_cell()), |r| known(r, 0))?);
                }
                for cell in row.cells.iter().filter(|c| c.merge() != Merge::Continued) {
                    cells.push(match cell.origin.and_then(|(r, c)| Some((r, *places.get(&(r, c))?))) {
                        Some((r, i)) => known(r, i)?,
                        None => new_cell(),
                    });
                }
                Ok(cells)
            })
            .collect()
    }

    /// Word's Insert Rows Above (`above`: row `at` is the one with the caret) and Below (the row before `at` is). §8.1.
    fn insert_rows(&mut self, at: u32, count: u32, above: bool, marks: &mut Option<Marks>) -> DltResult<()> {
        let (at, rows) = (at as usize, self.rows.len());
        if count == 0 || count > MOST_NEW {
            return Err(DltError::invalid(format!("the number of new rows must be 1 to {MOST_NEW}")));
        }
        if at > rows || (above && at == rows) {
            return Err(DltError::invalid(format!("row {at} is outside the table of {rows} rows")));
        }
        let stripes = self.stripes();
        let below = at > 0 && !above;
        let source = if below { at - 1 } else { at };
        let caret = self.rows[source].clone();
        let continued: BTreeSet<usize> = self.rows.get(at).into_iter().flat_map(|r| &r.cells).filter(|c| c.merge() == Merge::Continued).map(|c| c.start).collect();
        // At the end of the table the line of the last row stays at the new last row, and every row above it closes with its own.
        let closed = if below && at == rows { self.closing_borders(source)? } else { Vec::new() };
        let mut new = Vec::new();
        for index in 0..count {
            let mut row = caret.clone();
            row.lead = String::new();
            row.open = "<w:tr>".into();
            row.tail = "</w:tr>".into();
            (row.raw, row.node, row.origin) = (None, None, None);
            row.exceptions.remove(&["w:tblPrExChange"]);
            row.pr.remove(&["w:ins", "w:del", "w:trPrChange"]);
            if let Some(marks) = marks {
                row.pr.set("w:ins", format!("<w:ins {}/>", marks.attributes()));
            }
            for cell in &mut row.cells {
                let inside = if below { cell.merge() != Merge::None && continued.contains(&cell.start) } else { cell.merge() == Merge::Continued };
                empty_cell(self.tree, cell, marks.as_mut())?;
                cell.set_merge(if inside { Merge::Continued } else { Merge::None });
            }
            if index + 1 < count {
                for (cell, borders) in row.cells.iter_mut().zip(&closed) {
                    if let Some(borders) = borders {
                        cell.pr.set("w:tcBorders", borders.as_str());
                    }
                }
            }
            new.push(row);
        }
        self.close_row(source, &closed, marks);
        self.rows.splice(at..at, new);
        self.restripe(&stripes);
        Ok(())
    }

    /// The borders of the cells of row `index` with the line of each cell's top at its bottom too; `None` for a cell without a
    /// top line of its own.
    fn closing_borders(&self, index: usize) -> DltResult<Vec<Option<String>>> {
        self.rows[index].cells.iter().map(|cell| line_copied(self.tree, cell, "top", "bottom")).collect()
    }

    /// Insert Rows Below at the last row `index`: its cells take the borders `closed`.
    fn close_row(&mut self, index: usize, closed: &[Option<String>], marks: &mut Option<Marks>) {
        if closed.iter().all(Option::is_none) {
            return;
        }
        self.change_row(index, marks, |row| {
            for (cell, borders) in row.cells.iter_mut().zip(closed) {
                if let Some(borders) = borders {
                    cell.pr.set("w:tcBorders", borders.as_str());
                    cell.raw = None;
                }
            }
        });
    }

    /// Word's Table Layout > Height on row `index`: at least `height` points, or exactly that in a row whose height is exact (§3).
    fn set_row_height(&mut self, index: u32, height: f64, marks: &mut Option<Marks>) -> DltResult<()> {
        let index = index as usize;
        if index >= self.rows.len() {
            return Err(DltError::invalid(format!("row {index} is outside the table of {} rows", self.rows.len())));
        }
        let twips = (height * 20.0).round();
        if !(1.0..=MOST_HEIGHT).contains(&twips) {
            return Err(DltError::invalid(format!("the row height must be above 0 and at most {} points", MOST_HEIGHT / 20.0)));
        }
        self.change_row(index, marks, |row| {
            let exact = row.pr.get("w:trHeight").and_then(|b| attribute(&String::from_utf8_lossy(b), "w:hRule")).as_deref() == Some("exact");
            let rule = if exact { r#" w:hRule="exact""# } else { "" };
            row.pr.set("w:trHeight", format!(r#"<w:trHeight w:val="{twips}"{rule}/>"#));
        });
        Ok(())
    }

    /// Word's Table Layout > Alignment on the cells `chosen` (row, place in the row).
    fn align_cells(&mut self, chosen: &dyn Fn(usize, usize) -> bool, align: VerticalAlign, marks: &mut Option<Marks>) {
        let value = match align {
            VerticalAlign::Top => "top",
            VerticalAlign::Middle => "center",
            VerticalAlign::Bottom => "bottom",
        };
        for index in 0..self.rows.len() {
            if !(0..self.rows[index].cells.len()).any(|c| chosen(index, c)) {
                continue;
            }
            self.change_row(index, marks, |row| {
                for (_, cell) in row.cells.iter_mut().enumerate().filter(|(c, _)| chosen(index, *c)) {
                    cell.pr.set("w:vAlign", format!(r#"<w:vAlign w:val="{value}"/>"#));
                    cell.raw = None;
                }
            });
        }
    }

    /// Changes properties of row `index` or its cells. Word tracks that as a change of the whole row: the grid, the row's
    /// exceptions, its properties if it had some, and those of every cell.
    fn change_row(&mut self, index: usize, marks: &mut Option<Marks>, change: impl FnOnce(&mut RowXml<'t>)) {
        let tree = self.tree;
        if let Some(marks) = marks {
            self.track_grid(marks);
        }
        let exceptions = child_of(self.node, "tblPr").map(|pr| table_exceptions(tree, pr)).unwrap_or_default();
        let row = &mut self.rows[index];
        row.raw = None;
        let former: Vec<String> = row.cells.iter().map(|c| c.pr.current()).collect();
        let properties = (!row.pr.parts.is_empty()).then(|| row.pr.current());
        change(row);
        if let Some(marks) = marks {
            if row.exceptions.parts.is_empty() || only_zero_margins(&row.exceptions) {
                row.exceptions.parts = exceptions;
            }
            if !row.exceptions.parts.is_empty() {
                let old = row.exceptions.current();
                row.exceptions.track(&old, marks);
            }
            if let Some(old) = properties {
                row.pr.track(&old, marks);
            }
            for (cell, old) in row.cells.iter_mut().zip(&former) {
                cell.pr.track(old, marks);
                cell.raw = None;
            }
        }
    }

    /// The grid's own tracked change, which Word writes beside changes of the cells' properties.
    fn track_grid(&mut self, marks: &mut Marks) {
        let Some(grid) = child_of(self.node, "tblGrid").filter(|g| child_of(*g, "tblGridChange").is_none()) else { return };
        let columns: String = elements(grid).into_iter().map(|n| text(self.tree, n)).collect();
        if let Some(end) = self.head.rfind("</w:tblGrid>") {
            let id = marks.next;
            marks.next += 1;
            self.head.insert_str(end, &format!(r#"<w:tblGridChange w:id="{id}"><w:tblGrid>{columns}</w:tblGrid></w:tblGridChange>"#));
        }
    }

    /// Word's Delete Rows on rows `at..at + count` (§8.2). Returns the rows taken out of the file, and whether that happened with
    /// Track Changes on: Word deletes a row that has a cell merged over rows for good then.
    fn delete_rows(&mut self, at: u32, count: u32, marks: &mut Option<Marks>) -> DltResult<(Vec<Node<'t, 't>>, bool)> {
        let (at, count, rows) = (at as usize, count as usize, self.rows.len());
        if count == 0 || at + count > rows {
            return Err(DltError::invalid(format!("rows {at} to {} are outside the table of {rows} rows", at + count)));
        }
        if count == rows {
            return Err(DltError::unsupported("these are all the rows of the table; delete the table instead"));
        }
        let merged = self.rows[at..at + count].iter().any(|r| r.cells.iter().any(|c| c.merge() != Merge::None));
        if let Some(marks) = marks {
            if !merged {
                for index in at..at + count {
                    self.mark_row_deleted(index, marks)?;
                }
                return Ok((Vec::new(), false));
            }
            if count > 1 {
                return Err(DltError::unsupported(
                    "with Track Changes on, rows with a cell merged over rows can only be deleted one at a time (Word deletes such a row without a tracked change)",
                ));
            }
        }
        let stripes = self.stripes();
        // The head of the merge each cell of the row after the deleted ones goes on from.
        let heads: Vec<(usize, Option<usize>)> = self.rows.get(at + count).map_or_else(Vec::new, |row| {
            row.cells.iter().filter(|c| c.merge() == Merge::Continued).map(|c| (c.start, self.merge_head(at + count, c.start))).collect()
        });
        let nodes: Vec<Node<'t, 't>> = self.rows[at..at + count].iter().filter_map(|r| r.node).collect();
        let mut kept: String = self.rows[at..at + count].iter().map(|r| r.lead.as_str()).filter(|lead| !lead.trim().is_empty()).collect();
        kept.push_str(&open_marks(self.tree, &nodes)?.concat());
        self.rows.drain(at..at + count);
        match self.rows.get_mut(at) {
            Some(row) => row.lead.insert_str(0, &kept),
            None => self.tail.insert_str(0, &kept),
        }
        // A merge that lost its first cell starts at the row after; a merge of one row is none.
        let goes_on = |rows: &[RowXml<'_>], index: usize, start: usize| {
            rows.get(index + 1).is_some_and(|r| r.cells.iter().any(|c| c.start == start && c.merge() == Merge::Continued))
        };
        for (start, _) in heads.iter().filter(|(_, head)| head.is_some_and(|h| h >= at)) {
            let merge = if goes_on(&self.rows, at, *start) { Merge::Head } else { Merge::None };
            self.set_merge(at, *start, merge);
        }
        if at > 0 {
            let alone: Vec<usize> = self.rows[at - 1].cells.iter().filter(|c| c.merge() == Merge::Head && !goes_on(&self.rows, at - 1, c.start)).map(|c| c.start).collect();
            for start in alone {
                self.set_merge(at - 1, start, Merge::None);
            }
        }
        self.restripe(&stripes);
        Ok((nodes, marks.is_some()))
    }

    /// The row where the merge over rows that covers the cell at grid column `start` of row `index` begins.
    fn merge_head(&self, index: usize, start: usize) -> Option<usize> {
        (0..=index).rev().find_map(|r| match self.rows[r].cells.iter().find(|c| c.start == start).map(CellXml::merge) {
            Some(Merge::Continued) => None,
            Some(Merge::Head) => Some(Some(r)),
            _ => Some(None),
        })?
    }

    fn set_merge(&mut self, row: usize, start: usize, merge: Merge) {
        self.rows[row].raw = None;
        for cell in self.rows[row].cells.iter_mut().filter(|c| c.start == start) {
            cell.set_merge(merge);
        }
    }

    /// Marks a row as a tracked deletion: `w:del` in its properties, in every paragraph mark and around the runs.
    fn mark_row_deleted(&mut self, index: usize, marks: &mut Marks) -> DltResult<()> {
        let tree = self.tree;
        let row = &mut self.rows[index];
        if row.pr.get("w:del").is_some() {
            return Ok(());
        }
        if row.pr.get("w:ins").is_some() {
            return Err(DltError::unsupported(format!("row {index} is itself a tracked insertion; accept or reject it before deleting it")));
        }
        row.pr.set("w:del", format!("<w:del {}/>", marks.attributes()));
        row.raw = None;
        for cell in &mut row.cells {
            let Some(node) = cell.node else { continue };
            let mut body = Vec::new();
            for block in elements(node) {
                if is_w(block, "tcPr") {
                    continue;
                }
                if is_table_marker(block) {
                    body.push(Piece { paragraph: false, markup: text(tree, block) });
                } else if is_w(block, "p") {
                    body.push(Piece { paragraph: true, markup: deleted_paragraph(tree, block, &format!("row {index}"), marks)? });
                } else {
                    return Err(not_tracked(&format!("row {index}"), "a nested table or content control"));
                }
            }
            cell.body = body;
            cell.raw = None;
        }
        Ok(())
    }

    /// The `w:cnfStyle` of each row, when the file has them.
    fn stripes(&self) -> Vec<Option<String>> {
        let found: Vec<Option<String>> = self.rows.iter().map(|r| r.pr.get("w:cnfStyle").map(|b| String::from_utf8_lossy(b).into_owned())).collect();
        if found.iter().all(Option::is_none) { Vec::new() } else { found }
    }

    /// Gives the rows the `w:cnfStyle` of their new places (§8.6): the first row's and the last row's stay with the first and the
    /// last row when the table style shows those, and the bands alternate over the others.
    fn restripe(&mut self, old: &[Option<String>]) {
        if old.is_empty() {
            return;
        }
        let look = child_of(self.node, "tblPr").and_then(|pr| child_of(pr, "tblLook"));
        let shows = |name: &str, bit: i64| {
            look.is_some_and(|n| match w_attr(n, name) {
                Some(value) => matches!(value, "1" | "true" | "on"),
                None => w_attr(n, "val").and_then(|v| i64::from_str_radix(v, 16).ok()).is_some_and(|v| v & bit != 0),
            })
        };
        let (first, last) = (usize::from(shows("firstRow", 0x20)), usize::from(shows("lastRow", 0x40)));
        let (bands, count) = (old.len().saturating_sub(first + last), self.rows.len());
        for index in 0..count {
            let source = if index < first {
                0
            } else if last == 1 && index + 1 == count {
                old.len() - 1
            } else if index - first < bands {
                index
            } else if bands >= 2 {
                first + bands - 2 + (index - first - bands) % 2
            } else {
                continue;
            };
            let value = &old[source];
            let row = &mut self.rows[index];
            if row.pr.get("w:cnfStyle").map(String::from_utf8_lossy).as_deref() == value.as_deref() {
                continue;
            }
            row.raw = None;
            match value {
                Some(value) => row.pr.set("w:cnfStyle", value.as_str()),
                None => row.pr.remove(&["w:cnfStyle"]),
            }
            let paragraph = value.as_deref().unwrap_or(PLAIN_STRIPE);
            for cell in &mut row.cells {
                for piece in cell.body.iter_mut().filter(|p| p.paragraph && stripe_of(&p.markup).is_some_and(|at| !at.is_empty())) {
                    piece.markup = striped(&piece.markup, Some(paragraph));
                    cell.raw = None;
                }
            }
        }
    }
}

/// Where the `w:cnfStyle` of a paragraph's own properties stands in its markup; empty at the place for one when it has none, and
/// `None` without properties.
fn stripe_of(paragraph: &str) -> Option<std::ops::Range<usize>> {
    let open = paragraph.find('>')? + 1;
    let inner = open + paragraph[open..].strip_prefix("<w:pPr>").map(|_| "<w:pPr>".len())?;
    // Only `w:rPr`, `w:sectPr` and `w:pPrChange` follow it (CT_PPr).
    let end = ["<w:rPr", "<w:sectPr", "<w:pPrChange", "</w:pPr>"].iter().filter_map(|t| paragraph[inner..].find(t)).min()? + inner;
    Some(match paragraph[inner..end].find("<w:cnfStyle") {
        Some(at) => inner + at..inner + at + paragraph[inner + at..].find('>')? + 1,
        None => end..end,
    })
}

/// The paragraph with `stripe` as its `w:cnfStyle`, or without one.
fn striped(paragraph: &str, stripe: Option<&str>) -> String {
    let mut out = paragraph.to_string();
    match (stripe_of(paragraph), stripe) {
        (Some(at), _) => out.replace_range(at, stripe.unwrap_or_default()),
        (None, None) => {}
        (None, Some(stripe)) => {
            let open = paragraph.find('>').map_or(0, |at| at + 1);
            let properties = format!("<w:pPr>{stripe}</w:pPr>");
            match paragraph[..open].strip_suffix("/>") {
                Some(tag) => out = format!("{tag}>{properties}</w:p>"),
                None => out.insert_str(open, &properties),
            }
        }
    }
    out.replacen("<w:pPr></w:pPr>", "", 1)
}

/// Makes `cell`, a copy of a cell of the file, a new one: its properties but the end-of-cell mark's, and one empty paragraph.
fn empty_cell(tree: &Tree<'_>, cell: &mut CellXml<'_>, marks: Option<&mut Marks>) -> DltResult<()> {
    let source = cell.node.ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "a new cell has no source"))?;
    let fitted = cell.pr.get("w:tcFitText").is_some() || child_of(source, "tcPr").and_then(|pr| child_of(pr, "tcFitText")).is_none();
    cell.pr.remove(&["w:hideMark", "w:tcPrChange", "w:cellIns", "w:cellDel", "w:cellMerge"]);
    cell.body = vec![Piece { paragraph: true, markup: empty_paragraph(tree, child_of(source, "p"), false, fitted, marks) }];
    cell.lead = String::new();
    cell.open = "<w:tc>".into();
    (cell.raw, cell.node, cell.origin) = (None, None, None);
    Ok(())
}

/// The cell's own borders (`w:tcBorders`) with its line `from` at `to` too; `None` without such a line.
fn line_copied(tree: &Tree<'_>, cell: &CellXml<'_>, from: &str, to: &str) -> DltResult<Option<String>> {
    let Some(borders) = cell.node.and_then(|n| child_of(child_of(n, "tcPr")?, "tcBorders")) else { return Ok(None) };
    let Some(line) = child_of(borders, from) else { return Ok(None) };
    let mut parts = parts_of(tree, borders, border_rank);
    let tag = tree.start_tag(&tree.span(line))?;
    let attributes = slice(tree, tag.start + "<w:".len() + from.len(), tag.end);
    let attributes = attributes.trim_end_matches('>').trim_end_matches('/');
    let key = format!("w:{to}");
    set_part(&mut parts, &key, border_rank(&key).unwrap_or(u32::MAX), format!("<{key}{attributes}/>").into_bytes());
    Ok(Some(joined("w:tcBorders", &parts)))
}

fn new_cell() -> TableCell {
    let paragraph = Paragraph { id: new_id(), runs: Vec::new(), style_ref: None, format: ParagraphFormat::default() };
    TableCell { id: new_id(), blocks: vec![FlowBlock::Paragraph(paragraph)], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() }
}

/// `value` / `of`, rounded.
fn share(value: i64, of: i64) -> i64 {
    if of == 0 { value } else { (value as f64 / of as f64).round() as i64 }
}

/// The value of an attribute in the start tag that `markup` begins with.
fn attribute(markup: &str, name: &str) -> Option<String> {
    let tag = &markup[..markup.find('>')?];
    let rest = &tag[tag.find(&format!(" {name}="))? + name.len() + 2..];
    let quote = rest.chars().next()?;
    rest[1..].split(quote).next().map(str::to_string)
}

fn slice(tree: &Tree<'_>, from: usize, to: usize) -> String {
    String::from_utf8_lossy(&tree.bytes[from..to]).into_owned()
}

fn text(tree: &Tree<'_>, node: Node<'_, '_>) -> String {
    let span = tree.span(node);
    slice(tree, span.start, span.end)
}

fn child_of<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| is_w(*n, name))
}

/// The number a `w:tcPr` child of a cell holds.
fn child_value(cell: Node<'_, '_>, name: &str) -> Option<i64> {
    w_attr(child_of(child_of(cell, "tcPr")?, name)?, "val")?.trim().parse().ok()
}

fn joined(tag: &str, parts: &[Part]) -> String {
    let children: String = parts.iter().map(|p| String::from_utf8_lossy(&p.bytes)).collect();
    format!("<{tag}>{children}</{tag}>")
}

/// Schema order of `w:tcBorders` children (CT_TcBorders).
fn border_rank(key: &str) -> Option<u32> {
    let place = match key {
        "w:top" => 1,
        "w:left" | "w:start" => 2,
        "w:bottom" => 3,
        "w:right" | "w:end" => 4,
        "w:insideH" => 5,
        "w:insideV" => 6,
        "w:tl2br" => 7,
        "w:tr2bl" => 8,
        _ => return None,
    };
    Some(place)
}

/// The table's properties that a row's exceptions (`w:tblPrEx`) can hold.
fn table_exceptions(tree: &Tree<'_>, properties: Node<'_, '_>) -> Vec<Part> {
    const HELD: [&str; 8] = ["w:tblW", "w:jc", "w:tblCellSpacing", "w:tblInd", "w:tblBorders", "w:shd", "w:tblLayout", "w:tblCellMar"];
    parts_of(tree, properties, props::tblpr_rank).into_iter().filter(|p| HELD.contains(&p.key.as_str())).collect()
}

/// Whether a row's exceptions are only the zero top and bottom cell margins that Word writes in every row of a table with cell
/// margins of its own.
fn only_zero_margins(exceptions: &Props) -> bool {
    matches!(exceptions.parts.as_slice(), [only] if only.key == "w:tblCellMar" && {
        let margins = String::from_utf8_lossy(&only.bytes);
        !margins.contains("<w:left") && !margins.contains("<w:right") && !margins.contains("<w:start") && !margins.contains("<w:end ")
            && margins.matches("w:w=").count() == margins.matches("w:w=\"0\"").count()
    })
}

/// The one paragraph of a new cell: the properties of the paragraph `source`, with the character properties of its first run on the
/// mark (of its own mark when it has no run, or with `own_mark`). `fitted`: the new cell also fits its text to its width;
/// otherwise the run spacing Word computed for that stays behind.
fn empty_paragraph(tree: &Tree<'_>, source: Option<Node<'_, '_>>, own_mark: bool, fitted: bool, marks: Option<&mut Marks>) -> String {
    let properties = source.and_then(|p| child_of(p, "pPr"));
    let mut out: String = properties
        .into_iter()
        .flat_map(elements)
        .filter(|n| !["rPr", "sectPr", "pPrChange"].iter().any(|name| is_w(*n, name)))
        .map(|n| text(tree, n))
        .collect();
    let run = source.filter(|_| !own_mark).and_then(|p| {
        p.descendants().find(|n| {
            is_w(*n, "r") && n.ancestors().find(|a| is_w(*a, "p")) == Some(p) && !n.ancestors().take_while(|a| *a != p).any(|a| is_w(a, "del") || is_w(a, "moveFrom"))
        })
    });
    let character = match run {
        Some(run) => child_of(run, "rPr"),
        None => properties.and_then(|p| child_of(p, "rPr")),
    };
    let mut mark: String = marks.map(|m| format!("<w:ins {}/>", m.attributes())).unwrap_or_default();
    let dropped: &[&str] = if fitted { &["ins", "del", "moveFrom", "moveTo", "rPrChange", "fitText"] } else { &["ins", "del", "moveFrom", "moveTo", "rPrChange", "fitText", "spacing"] };
    mark.extend(character.into_iter().flat_map(elements).filter(|n| !dropped.iter().any(|name| is_w(*n, name))).map(|n| text(tree, n)));
    if !mark.is_empty() {
        out.push_str(&format!("<w:rPr>{mark}</w:rPr>"));
    }
    if out.is_empty() { "<w:p/>".into() } else { format!("<w:p><w:pPr>{out}</w:pPr></w:p>") }
}

fn not_tracked(place: &str, what: &str) -> DltError {
    DltError::unsupported(format!("{place} holds {what}; it cannot be deleted with Track Changes on"))
}

/// A paragraph as Word writes it in a row, or in a note, deleted with Track Changes on. `place` names it in a refusal.
pub(crate) fn deleted_paragraph(tree: &Tree<'_>, paragraph: Node<'_, '_>, place: &str, marks: &mut Marks) -> DltResult<String> {
    let span = tree.span(paragraph);
    let open = tree.start_tag(&span)?;
    let mut out = slice(tree, open.start, open.end);
    if tree.is_self_closing(&span)? {
        out.truncate(out.trim_end_matches('>').trim_end_matches('/').len());
        out.push('>');
    }
    let properties = child_of(paragraph, "pPr");
    let mark = properties.and_then(|p| child_of(p, "rPr"));
    if mark.is_some_and(|m| child_of(m, "ins").is_some() || child_of(m, "moveTo").is_some()) {
        return Err(not_tracked(place, "a tracked insertion"));
    }
    if mark.is_some_and(|m| child_of(m, "del").is_some()) {
        out.extend(properties.map(|p| text(tree, p)));
    } else {
        let kept: String = mark.into_iter().flat_map(elements).map(|n| text(tree, n)).collect();
        let mark = format!("<w:rPr><w:del {}/>{kept}</w:rPr>", marks.attributes());
        // `w:rPr` is followed by `w:sectPr` and `w:pPrChange` only (CT_PPr).
        let (last, first): (Vec<_>, Vec<_>) =
            properties.into_iter().flat_map(elements).filter(|n| !is_w(*n, "rPr")).partition(|n| is_w(*n, "sectPr") || is_w(*n, "pPrChange"));
        let all = |nodes: Vec<Node<'_, '_>>| nodes.into_iter().map(|n| text(tree, n)).collect::<String>();
        out.push_str(&format!("<w:pPr>{}{mark}{}</w:pPr>", all(first), all(last)));
    }
    let mut deleting = false;
    for child in elements(paragraph) {
        if is_w(child, "pPr") {
            continue;
        }
        if is_w(child, "r") {
            if !deleting {
                out.push_str(&format!("<w:del {}>", marks.attributes()));
                deleting = true;
            }
            out.push_str(&deleted_run(tree, child, place)?);
            continue;
        }
        if deleting {
            out.push_str("</w:del>");
            deleting = false;
        }
        if is_table_marker(child) || is_w(child, "del") {
            out.push_str(&text(tree, child));
        } else {
            return Err(not_tracked(place, if is_w(child, "ins") { "a tracked insertion" } else { "a link, equation, content control or other markup around its text" }));
        }
    }
    if deleting {
        out.push_str("</w:del>");
    }
    out.push_str("</w:p>");
    Ok(out)
}

/// A run inside a `w:del`: its text is `w:delText` and its field code `w:delInstrText`.
fn deleted_run(tree: &Tree<'_>, run: Node<'_, '_>, place: &str) -> DltResult<String> {
    const HELD: [&str; 16] = [
        "rPr", "tab", "br", "cr", "noBreakHyphen", "softHyphen", "sym", "ptab", "lastRenderedPageBreak", "drawing", "fldChar", "footnoteReference", "endnoteReference",
        "footnoteRef", "endnoteRef",
        "commentReference",
    ];
    let span = tree.span(run);
    let open = tree.start_tag(&span)?;
    if tree.is_self_closing(&span)? {
        return Ok(text(tree, run));
    }
    let mut out = slice(tree, open.start, open.end);
    for child in elements(run) {
        let raw = text(tree, child);
        let renamed = |from: &str, to: &str| {
            let inner = raw[from.len() + 1..].trim_end_matches(&format!("</{from}>"));
            if raw.ends_with("/>") { format!("<{to}{inner}") } else { format!("<{to}{inner}</{to}>") }
        };
        if is_w(child, "t") {
            out.push_str(&renamed("w:t", "w:delText"));
        } else if is_w(child, "instrText") {
            out.push_str(&renamed("w:instrText", "w:delInstrText"));
        } else if HELD.iter().any(|name| is_w(child, name)) {
            out.push_str(&raw);
        } else {
            return Err(not_tracked(place, "an object this edit does not mark"));
        }
    }
    out.push_str("</w:r>");
    Ok(out)
}

/// The range marks inside each of `removed` whose other end stays in the document: they go between the rows or cells, where Word
/// reads them.
/// A field that starts in these rows and ends outside them is refused.
fn open_marks(tree: &Tree<'_>, removed: &[Node<'_, '_>]) -> DltResult<Vec<String>> {
    let ends = |kind: &str| removed.iter().flat_map(|n| n.descendants()).filter(|n| is_w(*n, "fldChar") && w_attr(*n, "fldCharType") == Some(kind)).count();
    if ends("begin") != ends("end") {
        return Err(DltError::unsupported("a field starts or ends in the deleted part and goes on outside it"));
    }
    // The place in `removed`, (kind, id) of the range, whether the mark is its start, and the mark.
    let mut marks: Vec<(usize, (String, String), bool, String)> = Vec::new();
    for (index, node) in removed.iter().enumerate().flat_map(|(i, n)| n.descendants().map(move |d| (i, d))).filter(|(_, n)| n.is_element() && is_table_marker(*n)) {
        let name = node.tag_name().name();
        let (kind, start) = match (name.strip_suffix("Start"), name.strip_suffix("End")) {
            (Some(kind), _) => (kind, true),
            (_, Some(kind)) => (kind, false),
            _ => continue,
        };
        marks.push((index, (kind.to_string(), w_attr(node, "id").unwrap_or_default().to_string()), start, text(tree, node)));
    }
    let paired = |key: &(String, String), start: bool| marks.iter().any(|(_, other, s, _)| other == key && *s != start);
    let mut out = vec![String::new(); removed.len()];
    for (index, _, _, raw) in marks.iter().filter(|(_, key, start, _)| !paired(key, *start)) {
        out[*index].push_str(raw);
    }
    Ok(out)
}
