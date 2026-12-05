//! Row and column insert and delete for native HWP tables (`OfficeEdit::InsertRows`, `DeleteRows`, `InsertColumns`,
//! `DeleteColumns`).
//!
//! rhwp applies the structural change to its table model. Two rules are added on top of it:
//! - A new cell takes the format of the reference cell next to it: a new row copies the row above it (the old first row
//!   for a new first row), and a new column copies the column on its left (the old first column for a new first column).
//!   This is Hangul's "아래에 줄 추가" and "오른쪽에 칸 추가".
//! - Cells that already existed keep their records. The table control is written back into the original section. Only
//!   the table control, the host paragraph's header and line segments, and the new cells are replaced.
//!
//! Widths follow rhwp, which matches Hangul (checked with Hangul COM): a new column takes the width of the column it is
//! inserted next to, and the table grows by that width; deleting a column shrinks the table by the deleted width; rows
//! keep the table width.
use super::*;
use super::table_edit::{control, encode, groups, table, CellRecords};
use inspect::{RecNode, Record};
use rhwp::model::{control::Control, table::{Cell, Table}};
use std::collections::BTreeMap;
use std::io::{Cursor, Write};

/// One structural edit. Indices are zero-based; `count` is the number of rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    InsertRows { at: u16, count: u16 },
    DeleteRows { at: u16, count: u16 },
    InsertColumns { at: u16, count: u16 },
    DeleteColumns { at: u16, count: u16 },
}

impl Edit {
    /// The structural edit that an `OfficeEdit` asks for, or `None` for the other table edits.
    pub(super) fn from_office(edit: &OfficeEdit) -> DltResult<Option<Self>> {
        let small = |v: u32| u16::try_from(v).map_err(|_| DltError::invalid("the table row or column number is too large"));
        Ok(Some(match edit {
            OfficeEdit::InsertRows { row, count } => Self::InsertRows { at: small(*row)?, count: small(*count)? },
            OfficeEdit::DeleteRows { row, count } => Self::DeleteRows { at: small(*row)?, count: small(*count)? },
            OfficeEdit::InsertColumns { column, count } => Self::InsertColumns { at: small(*column)?, count: small(*count)? },
            OfficeEdit::DeleteColumns { column, count } => Self::DeleteColumns { at: small(*column)?, count: small(*count)? },
            _ => return Ok(None),
        }))
    }
}

fn bad(msg: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::UnsafeRoundtrip, msg.into())
}

/// Checks an edit against the table size before rhwp changes the table.
fn check(edit: Edit, rows: u16, cols: u16) -> DltResult<()> {
    let (rows, cols) = (usize::from(rows), usize::from(cols));
    let (new_rows, new_cols) = match edit {
        Edit::InsertRows { at, count } | Edit::DeleteRows { at, count } => {
            let (at, count) = (usize::from(at), usize::from(count));
            if count == 0 {
                return Err(DltError::invalid("at least one row must be inserted or deleted"));
            }
            match edit {
                Edit::InsertRows { .. } if at > rows => return Err(DltError::invalid("the row is past the end of the table")),
                Edit::DeleteRows { .. } if at + count > rows => return Err(DltError::invalid("the rows to delete are past the end of the table")),
                Edit::DeleteRows { .. } if count >= rows => return Err(DltError::invalid("the table must keep at least one row")),
                _ => {}
            }
            if matches!(edit, Edit::InsertRows { .. }) { (rows + count, cols) } else { (rows - count, cols) }
        }
        Edit::InsertColumns { at, count } | Edit::DeleteColumns { at, count } => {
            let (at, count) = (usize::from(at), usize::from(count));
            if count == 0 {
                return Err(DltError::invalid("at least one column must be inserted or deleted"));
            }
            match edit {
                Edit::InsertColumns { .. } if at > cols => return Err(DltError::invalid("the column is past the end of the table")),
                Edit::DeleteColumns { .. } if at + count > cols => return Err(DltError::invalid("the columns to delete are past the end of the table")),
                Edit::DeleteColumns { .. } if count >= cols => return Err(DltError::invalid("the table must keep at least one column")),
                _ => {}
            }
            if matches!(edit, Edit::InsertColumns { .. }) { (rows, cols + count) } else { (rows, cols - count) }
        }
    };
    if new_rows > usize::from(u16::MAX) || new_cols > usize::from(u16::MAX) {
        return Err(DltError::invalid("the table would have too many rows or columns"));
    }
    if new_rows * new_cols > 65_536 {
        return Err(DltError::unsupported("table edit exceeds 65,536 cells"));
    }
    Ok(())
}

/// A cell in rhwp's coordinates, with the index of the original cell it came from (`None` for a new cell).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Shadow {
    row: usize,
    col: usize,
    rs: usize,
    cs: usize,
    old: Option<usize>,
}

/// rhwp's structure rules, applied to a list of cells so that every original cell can be followed to its new place.
/// The result is checked against the model rhwp produces (`verify_model`).
struct Mirror {
    rows: usize,
    cols: usize,
    cells: Vec<Shadow>,
}

impl Mirror {
    fn insert_row(&mut self, idx: usize, below: bool) {
        let target = if below { idx + 1 } else { idx };
        let mut covered = vec![false; self.cols];
        for cell in &mut self.cells {
            if cell.row < target && cell.row + cell.rs > target {
                cell.rs += 1;
                for c in cell.col..(cell.col + cell.cs).min(self.cols) {
                    covered[c] = true;
                }
            }
            if cell.row >= target {
                cell.row += 1;
            }
        }
        for (col, is_covered) in covered.iter().enumerate() {
            if !is_covered {
                self.cells.push(Shadow { row: target, col, rs: 1, cs: 1, old: None });
            }
        }
        self.rows += 1;
        self.cells.sort();
    }

    fn insert_column(&mut self, idx: usize, right: bool) {
        let target = if right { idx + 1 } else { idx };
        let mut covered = vec![false; self.rows];
        for cell in &mut self.cells {
            if cell.col < target && cell.col + cell.cs > target {
                cell.cs += 1;
                for r in cell.row..(cell.row + cell.rs).min(self.rows) {
                    covered[r] = true;
                }
            }
            if cell.col >= target {
                cell.col += 1;
            }
        }
        for (row, is_covered) in covered.iter().enumerate() {
            if !is_covered {
                self.cells.push(Shadow { row, col: target, rs: 1, cs: 1, old: None });
            }
        }
        self.cols += 1;
        self.cells.sort();
    }

    fn delete_row(&mut self, idx: usize) {
        for cell in &mut self.cells {
            if cell.row < idx && cell.row + cell.rs > idx {
                cell.rs -= 1;
            }
        }
        self.cells.retain(|cell| !(cell.row == idx && cell.rs == 1));
        for cell in &mut self.cells {
            if cell.row == idx && cell.rs > 1 {
                cell.rs -= 1;
            }
        }
        for cell in &mut self.cells {
            if cell.row > idx {
                cell.row -= 1;
            }
        }
        self.rows -= 1;
        self.cells.sort();
    }

    fn delete_column(&mut self, idx: usize) {
        for cell in &mut self.cells {
            if cell.col < idx && cell.col + cell.cs > idx {
                cell.cs -= 1;
            }
        }
        self.cells.retain(|cell| !(cell.col == idx && cell.cs == 1));
        for cell in &mut self.cells {
            if cell.col == idx && cell.cs > 1 {
                cell.cs -= 1;
            }
        }
        for cell in &mut self.cells {
            if cell.col > idx {
                cell.col -= 1;
            }
        }
        self.cols -= 1;
        self.cells.sort();
    }
}

fn table_mut(core: &mut Core, s: usize, p: usize, c: usize) -> DltResult<&mut Table> {
    match core.document_mut().sections.get_mut(s).and_then(|sec| sec.paragraphs.get_mut(p)).and_then(|para| para.controls.get_mut(c)) {
        Some(Control::Table(t)) => Ok(&mut **t),
        _ => Err(bad("HWP table mapping is no longer current")),
    }
}

/// Addresses (row, column) of the merged cells that cover row `at`, taken before that row is deleted.
fn cells_covering_row(core: &Core, (s, p, c): (usize, usize, usize), at: u16) -> DltResult<Vec<(u16, u16)>> {
    let t = table(core, s, p, c)?;
    let at = u32::from(at);
    Ok(t.cells
        .iter()
        .filter(|v| v.row_span > 1 && u32::from(v.row) <= at && at < u32::from(v.row) + u32::from(v.row_span))
        .map(|v| (v.row, v.col))
        .collect())
}

/// Height of row `at`, read from a cell that spans only that row.
fn row_height(core: &Core, (s, p, c): (usize, usize, usize), at: u16) -> DltResult<rhwp::model::HwpUnit> {
    let t = table(core, s, p, c)?;
    t.cells
        .iter()
        .find(|v| v.row == at && v.row_span == 1)
        .map(|v| v.height)
        .ok_or_else(|| bad("the row to delete has no cell of its own height"))
}

/// A merged cell gives up the height of each row removed from it, as its width shrinks when a column is removed from it.
/// rhwp's row delete leaves these heights unchanged (checked against Hangul in the Story 1 proof).
fn shrink_covering_cells(core: &mut Core, (s, p, c): (usize, usize, usize), covering: &[(u16, u16)], height: rhwp::model::HwpUnit) -> DltResult<()> {
    let t = table_mut(core, s, p, c)?;
    for &(row, col) in covering {
        let cell = t
            .cells
            .iter_mut()
            .find(|v| v.row == row && v.col == col)
            .ok_or_else(|| bad("a merged cell is missing after the row delete"))?;
        cell.height = cell.height.saturating_sub(height);
    }
    Ok(())
}

/// Runs the edit on rhwp and mirrors each step. The reference indices of `Edit::InsertRows` and `InsertColumns` are
/// the rows and columns that the new cells copy; they are used by `fill_new_cells`.
fn run(core: &mut Core, (s, p, c): (usize, usize, usize), edit: Edit, mirror: &mut Mirror) -> DltResult<()> {
    match edit {
        Edit::InsertRows { at, count } => {
            for i in 0..count {
                let (idx, below) = if at > 0 { (at - 1 + i, true) } else { (0, false) };
                core.insert_table_row_native(s, p, c, idx, below).map_err(|e| bad(e.to_string()))?;
                mirror.insert_row(usize::from(idx), below);
            }
        }
        Edit::InsertColumns { at, count } => {
            for i in 0..count {
                let (idx, right) = if at > 0 { (at - 1 + i, true) } else { (0, false) };
                core.insert_table_column_native(s, p, c, idx, right).map_err(|e| bad(e.to_string()))?;
                mirror.insert_column(usize::from(idx), right);
            }
        }
        Edit::DeleteRows { at, count } => {
            for _ in 0..count {
                let covering = cells_covering_row(core, (s, p, c), at)?;
                let height = row_height(core, (s, p, c), at)?;
                core.delete_table_row_native(s, p, c, at).map_err(|e| bad(e.to_string()))?;
                mirror.delete_row(usize::from(at));
                shrink_covering_cells(core, (s, p, c), &covering, height)?;
            }
        }
        Edit::DeleteColumns { at, count } => {
            for _ in 0..count {
                core.delete_table_column_native(s, p, c, at).map_err(|e| bad(e.to_string()))?;
                mirror.delete_column(usize::from(at));
            }
        }
    }
    Ok(())
}

/// The model rhwp produced must have the cells and size that the mirror predicts.
fn verify_model(t: &Table, mirror: &Mirror) -> DltResult<()> {
    let mut want: Vec<(usize, usize, usize, usize)> = mirror.cells.iter().map(|c| (c.row, c.col, c.rs, c.cs)).collect();
    let mut have: Vec<(usize, usize, usize, usize)> = t
        .cells
        .iter()
        .map(|c| (usize::from(c.row), usize::from(c.col), usize::from(c.row_span), usize::from(c.col_span)))
        .collect();
    want.sort_unstable();
    have.sort_unstable();
    if want != have || usize::from(t.row_count) != mirror.rows || usize::from(t.col_count) != mirror.cols {
        return Err(bad("the table structure after the edit does not match the expected cell layout"));
    }
    Ok(())
}

/// Each new cell takes the format of its reference cell: the cell at the same column in the reference row (rows), or
/// the cell at the same row in the reference column (columns). The reference is always a cell that existed before.
fn fill_new_cells(core: &mut Core, (s, p, c): (usize, usize, usize), edit: Edit, mirror: &Mirror) -> DltResult<()> {
    let new_cells: Vec<(usize, usize)> = mirror.cells.iter().filter(|cell| cell.old.is_none()).map(|cell| (cell.row, cell.col)).collect();
    if new_cells.is_empty() {
        return Ok(());
    }
    let t = table_mut(core, s, p, c)?;
    let cols = usize::from(t.col_count);
    let mut replacements = Vec::with_capacity(new_cells.len());
    for (row, col) in new_cells {
        let (ref_row, ref_col) = match edit {
            Edit::InsertRows { at, count } => (if at > 0 { usize::from(at) - 1 } else { usize::from(count) }, col),
            Edit::InsertColumns { at, count } => (row, if at > 0 { usize::from(at) - 1 } else { usize::from(count) }),
            _ => return Err(bad("a delete edit cannot create cells")),
        };
        let anchor = t.cell_grid.get(ref_row * cols + ref_col).copied().flatten().ok_or_else(|| bad("reference cell is missing"))?;
        let template = t.cells[anchor].clone();
        let slot = t
            .cells
            .iter()
            .position(|v| usize::from(v.row) == row && usize::from(v.col) == col)
            .ok_or_else(|| bad("new cell is missing"))?;
        let placed = &t.cells[slot];
        let cell = Cell::new_from_template(placed.col, placed.row, placed.width, placed.height, &template);
        replacements.push((slot, cell));
    }
    for (slot, cell) in replacements {
        t.cells[slot] = cell;
    }
    Ok(())
}

/// End (exclusive) of a record and its children.
fn end(node: &RecNode) -> usize {
    node.children.last().map_or(node.index + 1, end)
}

/// Writes one cell paragraph: its original header and records, with the line segments that rhwp produced.
fn write_paragraph(result: &mut Vec<Record>, sr: &[Record], dst: &[Record], sp: &RecNode, gp: &RecNode) -> DltResult<()> {
    let mut header = sr[sp.index].clone();
    let gh = &dst[gp.index].payload;
    if header.payload.len() < 18 || gh.len() < 18 {
        return Err(bad("short paragraph header"));
    }
    header.payload[3] = (header.payload[3] & 127) | (gh[3] & 128);
    header.payload[16..18].copy_from_slice(&gh[16..18]);
    result.push(header);
    let seg = gp.children.iter().find(|n| dst[n.index].tag == inspect::TAG_PARA_LINE_SEG);
    let mut written = false;
    for n in &sp.children {
        if sr[n.index].tag == inspect::TAG_PARA_LINE_SEG {
            if let Some(seg) = seg {
                result.extend_from_slice(&dst[seg.index..end(seg)]);
                written = true;
            }
        } else {
            result.extend_from_slice(&sr[n.index..end(n)]);
        }
    }
    if !written {
        if let Some(seg) = seg {
            result.extend_from_slice(&dst[seg.index..end(seg)]);
        }
    }
    Ok(())
}

/// The result of a structural edit: the section stream written into the file, the edited model, and the ID remapping of
/// the table's cells (old cell index to new cell index, and old (cell, paragraph) to new (cell, paragraph)).
pub(super) struct Structure {
    pub(super) bytes: Vec<u8>,
    pub(super) core: Core,
    pub(super) cell_ids: BTreeMap<usize, usize>,
    pub(super) para_ids: BTreeMap<(usize, usize), (usize, usize)>,
}

/// Applies a structural edit to the table at `loc` (section, paragraph, control) of the HWP file `source`.
pub(super) fn edit_structure(source: Vec<u8>, loc: (usize, usize, usize), edit: Edit) -> DltResult<Structure> {
    let (s, p, c) = loc;
    let original = inspect::open(&source).map_err(bad)?;
    let mut core = edit::open_core(&source)?;
    let old = table(&core, s, p, c)?.clone();
    check(edit, old.row_count, old.col_count)?;
    let mut mirror = Mirror {
        rows: usize::from(old.row_count),
        cols: usize::from(old.col_count),
        cells: old
            .cells
            .iter()
            .enumerate()
            .map(|(i, v)| Shadow { row: usize::from(v.row), col: usize::from(v.col), rs: usize::from(v.row_span), cs: usize::from(v.col_span), old: Some(i) })
            .collect(),
    };
    mirror.cells.sort();
    run(&mut core, loc, edit, &mut mirror)?;
    verify_model(table(&core, s, p, c)?, &mirror)?;
    fill_new_cells(&mut core, loc, edit, &mirror)?;

    let serialized = rhwp::serializer::serialize_hwp_with_report(core.document()).map_err(|e| bad(e.to_string()))?;
    let generated = inspect::open(&serialized.into_bytes()).map_err(bad)?;
    let path = format!("/BodyText/Section{s}");
    let sr = original.records.get(&path).ok_or_else(|| bad("missing section"))?;
    let dst = generated.records.get(&path).ok_or_else(|| bad("missing generated section"))?;
    let ot = inspect::build_tree(sr).map_err(bad)?;
    let nt = inspect::build_tree(dst).map_err(bad)?;
    let host = ot.get(p).ok_or_else(|| bad("missing host paragraph"))?;
    let nhost = nt.get(p).ok_or_else(|| bad("missing generated host paragraph"))?;
    let oc = control(sr, &ot, p, c)?;
    let nc = control(dst, &nt, p, c)?;
    let (ntab, news) = groups(dst, nc)?;
    let (_, olds) = groups(sr, oc)?;

    let mut result: Vec<Record> = Vec::with_capacity(sr.len() + dst.len());
    result.extend_from_slice(&sr[..host.index]);
    let mut header = sr[host.index].clone();
    let hp = &dst[nhost.index].payload;
    if header.payload.len() < 18 || hp.len() < 18 {
        return Err(bad("short paragraph header"));
    }
    header.payload[16..18].copy_from_slice(&hp[16..18]);
    result.push(header);
    let mut segments_written = false;
    for child in &host.children {
        if sr[child.index].tag == inspect::TAG_PARA_LINE_SEG {
            if !segments_written {
                write_line_segments(&mut result, dst, nhost);
                segments_written = true;
            }
            continue;
        }
        if child.index == oc.index {
            write_table(&mut result, sr, dst, &mirror, &old, &olds, &news, nc, ntab)?;
            continue;
        }
        result.extend_from_slice(&sr[child.index..end(child)]);
    }
    if !segments_written {
        write_line_segments(&mut result, dst, nhost);
    }
    result.extend_from_slice(&sr[end(host)..]);

    let mut cfb = cfb::CompoundFile::open(Cursor::new(source))?;
    let section = encode(&result, original.header.compressed())?;
    cfb.create_stream(&path)?.write_all(&section)?;
    cfb.flush()?;
    let bytes = cfb.into_inner().into_inner();

    let parsed = inspect::open(&bytes).map_err(bad)?;
    let existing_problems = inspect::section_consistency(sr);
    if let Some(problem) = inspect::section_consistency(&parsed.records[&path]).into_iter().find(|p| !existing_problems.contains(p)) {
        return Err(bad(problem));
    }
    let actual = view::inspect_view(&parsed).map_err(bad)?;
    if let Some(diff) = view::first_difference(&view::rhwp_view(core.document()), &actual) {
        return Err(bad(diff));
    }

    let mut cell_ids = BTreeMap::new();
    let mut para_ids = BTreeMap::new();
    for (ni, cell) in mirror.cells.iter().enumerate() {
        if let Some(i) = cell.old {
            cell_ids.insert(i, ni);
            for j in 0..old.cells[i].paragraphs.len() {
                para_ids.insert((i, j), (ni, j));
            }
        }
    }
    Ok(Structure { bytes, core, cell_ids, para_ids })
}

/// The host paragraph's line segments as rhwp produced them (the table height changes with the rows).
fn write_line_segments(result: &mut Vec<Record>, dst: &[Record], host: &RecNode) {
    for seg in host.children.iter().filter(|n| dst[n.index].tag == inspect::TAG_PARA_LINE_SEG) {
        result.extend_from_slice(&dst[seg.index..end(seg)]);
    }
}

/// The table control: rhwp's CTRL_HEADER, caption and TABLE records, then every cell in row-major order. A cell that
/// existed keeps its original list header and paragraphs (with rhwp's addresses, spans and sizes); a new cell is
/// rhwp's record.
#[allow(clippy::too_many_arguments)]
fn write_table(
    result: &mut Vec<Record>,
    sr: &[Record],
    dst: &[Record],
    mirror: &Mirror,
    old: &Table,
    olds: &BTreeMap<(u16, u16), CellRecords<'_>>,
    news: &BTreeMap<(u16, u16), CellRecords<'_>>,
    nc: &RecNode,
    ntab: usize,
) -> DltResult<()> {
    result.extend_from_slice(&dst[nc.index..=ntab]);
    for cell in &mirror.cells {
        let key = (cell.row as u16, cell.col as u16);
        let generated = news.get(&key).ok_or_else(|| bad("missing generated cell"))?;
        match cell.old {
            Some(i) => {
                let previous = olds.get(&(old.cells[i].row, old.cells[i].col)).ok_or_else(|| bad("missing original cell"))?;
                let original = sr[previous.header.index].clone();
                let g = &dst[generated.header.index].payload;
                if original.payload.len() < 24 || g.len() < 24 || !generated.header.children.is_empty() || !previous.header.children.is_empty() {
                    return Err(bad("unsupported cell header"));
                }
                let mut header = original.clone();
                header.payload[0..2].copy_from_slice(&g[0..2]);
                header.payload[8..24].copy_from_slice(&g[8..24]);
                // The optional extension of the cell header may mirror the cell width.
                if header.payload.len() >= 38 && g.len() >= 38 && original.payload[16..20] == original.payload[34..38] {
                    header.payload[34..38].copy_from_slice(&g[16..20]);
                }
                result.push(header);
                if previous.paras.len() != generated.paras.len() {
                    return Err(bad("cell paragraph count changed"));
                }
                for (sp, gp) in previous.paras.iter().zip(&generated.paras) {
                    write_paragraph(result, sr, dst, sp, gp)?;
                }
            }
            None => {
                result.push(dst[generated.header.index].clone());
                for gp in &generated.paras {
                    result.extend_from_slice(&dst[gp.index..end(gp)]);
                }
            }
        }
    }
    Ok(())
}

/// Applies a structural edit as an engine change: the section is rewritten, the preview streams are refreshed, and the
/// artifact is rebuilt from the new bytes, as the other table edits do.
pub(super) fn apply(engine: &HwpEngine, a: &Artifact, mut ids: IdMap, id: &str, loc: (usize, usize, usize), edit: Edit, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let (s, p, c) = loc;
    let source = engine.encode_native(a, ctx)?.bytes;
    let original = inspect::open(&source).map_err(bad)?;
    let Structure { bytes, core, cell_ids, para_ids } = edit_structure(source, loc, edit)?;
    ids.by_id.retain(|_, node| {
        if !node.path.starts_with(&[s, p, c]) || node.path.len() < 4 {
            return true;
        }
        let oi = node.path[3];
        if node.path.len() == 4 {
            if let Some(&ni) = cell_ids.get(&oi) {
                node.path[3] = ni;
                return true;
            }
        } else if let Some(&(ni, np)) = para_ids.get(&(oi, node.path[4])) {
            node.path[3] = ni;
            node.path[4] = np;
            return true;
        }
        false
    });
    ids.rebuild();
    let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes))?;
    let projection = project::project(core.document(), Some(&ids), false, Assets::Store(ctx.assets))?;
    if cfb.is_stream("/PrvText") {
        let text: Vec<u8> = preview_text(&projection.document).encode_utf16().flat_map(u16::to_le_bytes).collect();
        cfb.create_stream("/PrvText")?.write_all(&text)?;
    }
    let mut diagnostics = Vec::new();
    if cfb.is_stream("/PrvImage") {
        if let Some(image) = engine.preview_image(&projection.document, &original, ctx, &mut diagnostics)? {
            cfb.create_stream("/PrvImage")?.write_all(&image)?;
        } else {
            cfb.remove_stream("/PrvImage")?;
            diagnostics.push(diag("hwp_preview_image_removed", "The stale preview thumbnail was removed", false));
        }
    }
    cfb.flush()?;
    let bytes = cfb.into_inner().into_inner();
    let mut next = engine.build(&bytes, &a.title, &a.origin, ctx.assets.put(&bytes, MIME_HWP)?, ctx)?;
    next.id = a.id.clone();
    next.revision = a.revision;
    next.figure_links = a.figure_links.clone();
    next.body = ArtifactBody::Flow(projection.document);
    next.native.as_mut().unwrap().mappings = projection.ids.to_mappings();
    let mut changed = changed_between(flow(a)?, flow(&next)?);
    changed.push(id.into());
    changed.sort();
    changed.dedup();
    Ok(PreparedChange { artifact: next, changed_ids: changed, diagnostics })
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    type Loc = (usize, usize, usize);

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    /// A `rows` x `cols` table with text "r{row}c{col}" in each cell, built with the calls that DLT's InsertTable makes
    /// on the blank template. Row 0 has border fill 1 and the other rows border fill 2, so a copied format shows in the
    /// result. Returns the file and the table's location: rhwp puts the table after the section definition controls of
    /// the host paragraph, so the control index is not 0.
    pub(crate) fn fixture(rows: u16, cols: u16, merge: Option<(u16, u16, u16, u16)>) -> (Vec<u8>, Loc) {
        let mut core = crate::edit::open_core(include_bytes!("../assets/blank2010.hwp")).unwrap();
        ok(core.insert_paragraph_native(0, 0));
        ok(core.create_table_native(0, 0, 0, rows, cols));
        let mut found = None;
        for (p, para) in core.document().sections[0].paragraphs.iter().enumerate() {
            for (c, ctrl) in para.controls.iter().enumerate() {
                if matches!(ctrl, Control::Table(_)) {
                    found = Some((0, p, c));
                }
            }
        }
        let loc = found.expect("the fixture has a table");
        for r in 0..rows {
            for c in 0..cols {
                ok(core.insert_text_in_cell_native(loc.0, loc.1, loc.2, usize::from(r * cols + c), 0, 0, &format!("r{r}c{c}")));
            }
        }
        if let Some(Control::Table(t)) = core.document_mut().sections[loc.0].paragraphs[loc.1].controls.get_mut(loc.2) {
            for cell in t.cells.iter_mut() {
                cell.border_fill_id = if cell.row == 0 { 1 } else { 2 };
            }
        }
        if let Some((r0, c0, r1, c1)) = merge {
            ok(core.merge_table_cells_native(loc.0, loc.1, loc.2, r0, c0, r1, c1));
        }
        let bytes = ok(rhwp::serializer::serialize_hwp_with_report(core.document())).into_bytes();
        // The saved file keeps the section definition in the host paragraph, which moves the table to a later control
        // index, so the location is read back from the file.
        let back = crate::edit::open_core(&bytes).unwrap();
        let mut saved = None;
        for (p, para) in back.document().sections[0].paragraphs.iter().enumerate() {
            for (c, ctrl) in para.controls.iter().enumerate() {
                if matches!(ctrl, Control::Table(_)) {
                    saved = Some((0, p, c));
                }
            }
        }
        (bytes, saved.expect("the saved fixture has a table"))
    }

    #[derive(Debug)]
    struct Seen {
        row: usize,
        col: usize,
        rs: usize,
        cs: usize,
        text: String,
        bf: usize,
        width: i64,
        height: i64,
    }

    /// The table as rhwp reads it back: (row count, column count, table width, cells in model order).
    fn read(bytes: &[u8], loc: Loc) -> (usize, usize, i64, Vec<Seen>) {
        let core = crate::edit::open_core(bytes).unwrap();
        let t = crate::table_edit::table(&core, loc.0, loc.1, loc.2).unwrap();
        let cells = t
            .cells
            .iter()
            .map(|c| Seen {
                row: usize::from(c.row),
                col: usize::from(c.col),
                rs: usize::from(c.row_span),
                cs: usize::from(c.col_span),
                text: c.paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n"),
                bf: usize::from(c.border_fill_id),
                width: i64::from(c.width),
                height: i64::from(c.height),
            })
            .collect();
        (usize::from(t.row_count), usize::from(t.col_count), i64::from(t.common.width), cells)
    }

    fn cell(cells: &[Seen], row: usize, col: usize) -> &Seen {
        cells.iter().find(|c| c.row == row && c.col == col).expect("cell at this address")
    }

    fn run(bytes: &[u8], loc: Loc, edit: Edit) -> DltResult<Vec<u8>> {
        Ok(edit_structure(bytes.to_vec(), loc, edit)?.bytes)
    }

    #[test]
    fn inserted_row_copies_the_row_it_is_inserted_next_to() {
        let (src, at) = fixture(3, 3, None);
        let (_, _, w0, before) = read(&src, at);
        let (rows, cols, wt, cells) = read(&run(&src, at, Edit::InsertRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols, cells.len()), (4, 3, 12));
        assert_eq!(wt, w0, "a row insert keeps the table width");
        let new = cell(&cells, 1, 1);
        assert_eq!((new.text.as_str(), new.bf), ("", 1), "empty text, border fill of row 0");
        assert_eq!(new.height, cell(&before, 0, 1).height, "height of row 0");
        assert_eq!(cell(&cells, 0, 1).text, "r0c1");
        assert_eq!(cell(&cells, 2, 1).text, "r1c1");
        assert_eq!(cell(&cells, 2, 1).bf, 2);
        assert_eq!(cell(&cells, 3, 1).text, "r2c1");
    }

    #[test]
    fn row_inserted_above_the_first_row_copies_the_first_row() {
        let (src, at) = fixture(3, 3, None);
        let (rows, _, _, cells) = read(&run(&src, at, Edit::InsertRows { at: 0, count: 1 }).unwrap(), at);
        assert_eq!(rows, 4);
        assert_eq!((cell(&cells, 0, 0).text.as_str(), cell(&cells, 0, 0).bf), ("", 1));
        assert_eq!((cell(&cells, 1, 0).text.as_str(), cell(&cells, 1, 0).bf), ("r0c0", 1));
        assert_eq!(cell(&cells, 2, 0).text, "r1c0");
        assert_eq!(cell(&cells, 3, 2).text, "r2c2");
    }

    #[test]
    fn row_inserted_after_the_last_row_copies_the_last_row() {
        let (src, at) = fixture(3, 3, None);
        let (rows, _, _, cells) = read(&run(&src, at, Edit::InsertRows { at: 3, count: 1 }).unwrap(), at);
        assert_eq!(rows, 4);
        assert_eq!((cell(&cells, 3, 2).text.as_str(), cell(&cells, 3, 2).bf), ("", 2));
        assert_eq!(cell(&cells, 2, 2).text, "r2c2");
    }

    #[test]
    fn two_rows_inserted_together_copy_the_row_above_the_insertion() {
        let (src, at) = fixture(3, 3, None);
        let (rows, _, _, cells) = read(&run(&src, at, Edit::InsertRows { at: 1, count: 2 }).unwrap(), at);
        assert_eq!(rows, 5);
        for r in [1, 2] {
            assert_eq!((cell(&cells, r, 0).text.as_str(), cell(&cells, r, 0).bf), ("", 1));
        }
        assert_eq!(cell(&cells, 3, 0).text, "r1c0");
        assert_eq!(cell(&cells, 4, 0).text, "r2c0");
    }

    #[test]
    fn deleted_row_takes_its_cells_with_it() {
        let (src, at) = fixture(3, 3, None);
        let (rows, cols, _, cells) = read(&run(&src, at, Edit::DeleteRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols, cells.len()), (2, 3, 6));
        assert_eq!(cell(&cells, 0, 0).text, "r0c0");
        assert_eq!(cell(&cells, 1, 0).text, "r2c0");
        assert_eq!(cell(&cells, 1, 2).text, "r2c2");
    }

    #[test]
    fn two_rows_deleted_from_the_top_keep_the_rest_in_order() {
        let (src, at) = fixture(3, 3, None);
        let (rows, _, _, cells) = read(&run(&src, at, Edit::DeleteRows { at: 0, count: 2 }).unwrap(), at);
        assert_eq!(rows, 1);
        assert_eq!(cell(&cells, 0, 2).text, "r2c2");
        assert_eq!(cell(&cells, 0, 2).bf, 2);
    }

    #[test]
    fn structure_edits_that_empty_the_table_or_leave_it_out_of_range_are_refused() {
        let (src, at) = fixture(3, 3, None);
        let refused = [
            Edit::DeleteRows { at: 0, count: 3 },
            Edit::DeleteRows { at: 2, count: 2 },
            Edit::InsertRows { at: 4, count: 1 },
            Edit::InsertRows { at: 0, count: 0 },
            Edit::DeleteColumns { at: 0, count: 3 },
            Edit::InsertColumns { at: 4, count: 1 },
        ];
        for edit in refused {
            assert!(run(&src, at, edit).is_err(), "{edit:?} must be refused");
        }
    }

    #[test]
    fn inserted_column_takes_the_neighbour_width_and_the_table_grows() {
        let (src, at) = fixture(3, 3, None);
        let (_, _, w0, before) = read(&src, at);
        let colw = cell(&before, 0, 0).width;
        assert_eq!(w0, 3 * colw, "premise: equal columns");
        let (rows, cols, wt, cells) = read(&run(&src, at, Edit::InsertColumns { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols), (3, 4));
        assert_eq!(wt, w0 + colw);
        assert_eq!((cell(&cells, 0, 1).text.as_str(), cell(&cells, 0, 1).width), ("", colw));
        assert_eq!(cell(&cells, 0, 2).text, "r0c1");
        assert_eq!(cell(&cells, 2, 3).text, "r2c2");
    }

    #[test]
    fn deleted_column_shrinks_the_table() {
        let (src, at) = fixture(3, 3, None);
        let (_, _, w0, before) = read(&src, at);
        let colw = cell(&before, 0, 0).width;
        let (rows, cols, wt, cells) = read(&run(&src, at, Edit::DeleteColumns { at: 0, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols), (3, 2));
        assert_eq!(wt, w0 - colw);
        assert_eq!(cell(&cells, 0, 0).text, "r0c1");
        assert_eq!(cell(&cells, 2, 1).text, "r2c2");
    }

    #[test]
    fn merged_range_grows_when_a_row_is_inserted_inside_it() {
        let (src, at) = fixture(3, 3, Some((0, 0, 1, 1)));
        let (_, _, _, before) = read(&src, at);
        assert_eq!((cell(&before, 0, 0).rs, cell(&before, 0, 0).cs, before.len()), (2, 2, 6), "premise: 2x2 merge");
        let (rows, cols, _, cells) = read(&run(&src, at, Edit::InsertRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols, cells.len()), (4, 3, 7));
        assert_eq!((cell(&cells, 0, 0).rs, cell(&cells, 0, 0).cs), (3, 2));
        assert_eq!(cells.iter().filter(|c| c.row == 1).count(), 1, "only the column outside the merge gets a cell");
        assert_eq!(cell(&cells, 3, 0).text, "r2c0");
    }

    #[test]
    fn deleting_a_row_inside_a_merged_range_shrinks_it() {
        let (src, at) = fixture(3, 3, Some((0, 0, 1, 1)));
        let (rows, _, _, cells) = read(&run(&src, at, Edit::DeleteRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!(rows, 2);
        assert_eq!((cell(&cells, 0, 0).rs, cell(&cells, 0, 0).cs), (1, 2));
        assert_eq!(cells.len(), 5);
        assert_eq!(cell(&cells, 1, 0).text, "r2c0");
    }

    #[test]
    fn deleting_a_row_inside_a_merged_range_takes_its_height_from_the_merge() {
        let (src, at) = fixture(3, 3, Some((0, 0, 1, 1)));
        let (_, _, _, before) = read(&src, at);
        let row_h = cell(&before, 1, 2).height;
        let merged_h = cell(&before, 0, 0).height;
        let (_, _, _, cells) = read(&run(&src, at, Edit::DeleteRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!(cell(&cells, 0, 0).height, merged_h - row_h, "the merged cell gives up the height of the row removed from it");
        assert_eq!(cell(&cells, 0, 2).height, cell(&before, 0, 2).height, "a cell outside the merge keeps its height");
    }

    #[test]
    fn deleting_the_first_row_of_a_merged_range_takes_its_height_from_the_merge() {
        let (src, at) = fixture(3, 3, Some((0, 0, 1, 1)));
        let (_, _, _, before) = read(&src, at);
        let row_h = cell(&before, 0, 2).height;
        let merged_h = cell(&before, 0, 0).height;
        let (_, _, _, cells) = read(&run(&src, at, Edit::DeleteRows { at: 0, count: 1 }).unwrap(), at);
        assert_eq!((cell(&cells, 0, 0).rs, cell(&cells, 0, 0).cs), (1, 2));
        assert_eq!(cell(&cells, 0, 0).height, merged_h - row_h);
    }

    #[test]
    fn merged_range_grows_when_a_column_is_inserted_inside_it() {
        let (src, at) = fixture(3, 3, Some((0, 0, 1, 1)));
        let (rows, cols, _, cells) = read(&run(&src, at, Edit::InsertColumns { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols, cells.len()), (3, 4, 7));
        assert_eq!((cell(&cells, 0, 0).rs, cell(&cells, 0, 0).cs), (2, 3));
        assert_eq!(cell(&cells, 2, 1).text, "");
        assert_eq!(cell(&cells, 2, 2).text, "r2c1");
    }

    #[test]
    fn cell_index_map_follows_each_surviving_cell() {
        let (src, at) = fixture(3, 3, None);
        let out = edit_structure(src, at, Edit::InsertRows { at: 1, count: 1 }).unwrap();
        let (_, _, _, cells) = read(&out.bytes, at);
        for r in 0..3usize {
            for c in 0..3usize {
                let old = r * 3 + c;
                let new_row = if r >= 1 { r + 1 } else { r };
                let ni = out.cell_ids[&old];
                assert_eq!((cells[ni].row, cells[ni].col), (new_row, c));
                assert_eq!(cells[ni].text, format!("r{r}c{c}"));
                assert_eq!(out.para_ids[&(old, 0)], (ni, 0));
            }
        }
    }
}

