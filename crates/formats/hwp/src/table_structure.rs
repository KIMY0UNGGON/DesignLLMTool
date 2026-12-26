//! Row and column insert and delete for native HWP tables (`OfficeEdit::InsertRows`, `DeleteRows`, `InsertColumns`,
//! `DeleteColumns`), the split of a cell that no merge made (`Split` with `into`), the height of a row (`RowHeight`), and
//! the table model of every structure edit.
//!
//! Which cells the table has after the edit is Hangul's rule, shared with HWPX (`table_grid`,
//! docs/office/hangul-table-model.md). rhwp lays the changed cells out again. Cells that already existed keep their
//! records: the table control is written back into the original section, and only the table control, the host paragraph's
//! header and line segments, and the new cells are replaced.
use super::*;
use super::table_edit::{cell_header, commit_section, control, end, finish, groups, section, table, write_paragraph, CellRecords, Rewrite};
use inspect::{RecNode, Record};
use rhwp::model::{control::Control, paragraph::Paragraph as CoreParagraph, table::{Cell, Table}};
use std::collections::BTreeMap;
use table_grid::{Axis, Grid, Source, Span};

/// One structural edit. Indices are zero-based; `count` is the number of rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    InsertRows { at: u16, count: u16 },
    DeleteRows { at: u16, count: u16 },
    InsertColumns { at: u16, count: u16 },
    DeleteColumns { at: u16, count: u16 },
    Split { row: u16, column: u16, rows: u16, columns: u16 },
    /// `height` in HWPUNIT.
    RowHeight { row: u16, height: i64 },
}

impl Edit {
    /// The structural edit that an `OfficeEdit` asks for, or `None` for the other table edits.
    pub(super) fn from_office(edit: &OfficeEdit) -> DltResult<Option<Self>> {
        let small = |v: u32| u16::try_from(v).map_err(|_| DltError::invalid("the table row or column number is too large"));
        Ok(Some(match edit {
            OfficeEdit::InsertRows { row, count, .. } => Self::InsertRows { at: small(*row)?, count: small(*count)? },
            OfficeEdit::DeleteRows { row, count } => Self::DeleteRows { at: small(*row)?, count: small(*count)? },
            OfficeEdit::InsertColumns { column, count } => Self::InsertColumns { at: small(*column)?, count: small(*count)? },
            OfficeEdit::DeleteColumns { column, count } => Self::DeleteColumns { at: small(*column)?, count: small(*count)? },
            OfficeEdit::Split { row, column, into: Some(into) } => {
                if !(1..=63).contains(&into.rows) || !(1..=63).contains(&into.columns) {
                    return Err(DltError::invalid("a cell splits into 1 to 63 rows and columns"));
                }
                Self::Split { row: small(*row)?, column: small(*column)?, rows: small(into.rows)?, columns: small(into.columns)? }
            }
            OfficeEdit::RowHeight { row, height } => {
                if !(*height > 0.0 && *height <= 1584.0) {
                    return Err(DltError::invalid("a row is more than 0 and at most 1584 pt high"));
                }
                Self::RowHeight { row: small(*row)?, height: ((height * 100.0).round() as i64).max(1) }
            }
            _ => return Ok(None),
        }))
    }
}

fn bad(msg: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::UnsafeRoundtrip, msg.into())
}

/// The grid of `t` for the rules shared with HWPX. A cell's number is its index in `t.cells`.
pub(super) fn grid_of(t: &Table) -> DltResult<Grid> {
    let span = |at: u16, lines: u16, size: u32| Span { at: usize::from(at), lines: usize::from(lines), size: i64::from(size) };
    let cells: Vec<(Span, Span)> = t.cells.iter().map(|cell| (span(cell.row, cell.row_span, cell.height), span(cell.col, cell.col_span, cell.width))).collect();
    Grid::new(usize::from(t.row_count), usize::from(t.col_count), &cells).map_err(DltError::unsupported)
}

/// The grid of `old` after `edit`.
fn edited_grid(old: &Table, edit: Edit) -> DltResult<Grid> {
    let mut grid = grid_of(old)?;
    let (axis, at, count, insert) = match edit {
        Edit::InsertRows { at, count } => (Axis::Rows, at, count, true),
        Edit::DeleteRows { at, count } => (Axis::Rows, at, count, false),
        Edit::InsertColumns { at, count } => (Axis::Columns, at, count, true),
        Edit::DeleteColumns { at, count } => (Axis::Columns, at, count, false),
        Edit::Split { row, column, rows, columns } => {
            let (row, column, rows, columns) = (usize::from(row), usize::from(column), usize::from(rows), usize::from(columns));
            if (grid.row_heights.len() + rows - 1) * (grid.column_widths.len() + columns - 1) > 65_536 {
                return Err(DltError::unsupported("table edit exceeds 65,536 cells"));
            }
            if !old.zones.is_empty() {
                return Err(DltError::unsupported("the table has cell zones, which a split cannot move"));
            }
            grid.split((row, column), (rows, columns)).map_err(DltError::unsupported)?;
            let padding = i64::from(old.padding.left) + i64::from(old.padding.right);
            if grid.cells.iter().any(|cell| (cell.row.at, cell.column.at) == (row, column) && columns > 1 && cell.column.size <= padding) {
                return Err(DltError::unsupported("the cell is too narrow for so many columns"));
            }
            return Ok(grid);
        }
        Edit::RowHeight { row, height } => {
            grid.set_row_height(row.into(), height).map_err(DltError::invalid)?;
            return Ok(grid);
        }
    };
    let (at, count) = (usize::from(at), usize::from(count));
    if insert {
        let (lines, across) = match axis {
            Axis::Rows => (grid.row_heights.len(), grid.column_widths.len()),
            Axis::Columns => (grid.column_widths.len(), grid.row_heights.len()),
        };
        if lines + count > usize::from(u16::MAX) || (lines + count) * across > 65_536 {
            return Err(DltError::unsupported("table edit exceeds 65,536 cells"));
        }
        grid.insert(axis, at, count).map_err(DltError::invalid)?;
    } else {
        grid.delete(axis, at, count).map_err(DltError::invalid)?;
    }
    Ok(grid)
}

fn table_mut(core: &mut Core, s: usize, p: usize, c: usize) -> DltResult<&mut Table> {
    match core.document_mut().sections.get_mut(s).and_then(|sec| sec.paragraphs.get_mut(p)).and_then(|para| para.controls.get_mut(c)) {
        Some(Control::Table(t)) => Ok(&mut **t),
        _ => Err(bad("HWP table mapping is no longer current")),
    }
}

/// Lays the table at `loc` out as `grid` says; `old` is the table before the edit. `merged` is the number of the cell that
/// took in others, and its paragraphs. rhwp breaks the lines of the cells whose width changed; the other cells keep the
/// lines of the file.
pub(super) fn lay_out(core: &mut Core, (s, p, c): (usize, usize, usize), old: &Table, grid: &Grid, merged: Option<(usize, Vec<CoreParagraph>)>) -> DltResult<()> {
    let small = |v: usize| u16::try_from(v).map_err(|_| bad("the table has too many rows or columns"));
    let size = |v: i64| u32::try_from(v).map_err(|_| bad("a table size is out of range"));
    let cells = grid
        .cells
        .iter()
        .map(|place| {
            let (width, height) = (size(place.column.size)?, size(place.row.size)?);
            let mut cell = match place.source {
                Source::Kept(i) => old.cells[i].clone(),
                Source::Copied(i) => {
                    let template = &old.cells[i];
                    let mut cell = Cell::new_from_template(0, 0, width, height, template);
                    // The first four bytes of the optional cell extension may mirror the cell width.
                    if cell.raw_list_extra.get(..4) == Some(&template.width.to_le_bytes()) {
                        cell.raw_list_extra[..4].copy_from_slice(&width.to_le_bytes());
                    }
                    cell
                }
            };
            if let (Source::Kept(i), Some((anchor, paragraphs))) = (place.source, &merged) {
                if i == *anchor {
                    cell.paragraphs.clone_from(paragraphs);
                }
            }
            (cell.row, cell.col) = (small(place.row.at)?, small(place.column.at)?);
            (cell.row_span, cell.col_span) = (small(place.row.lines)?, small(place.column.lines)?);
            (cell.width, cell.height) = (width, height);
            Ok(cell)
        })
        .collect::<DltResult<Vec<Cell>>>()?;
    let row_sizes = (0..grid.row_heights.len())
        .map(|r| i16::try_from(grid.cells.iter().filter(|cell| cell.row.at == r).count()).map_err(|_| bad("a table row has too many cells")))
        .collect::<DltResult<Vec<i16>>>()?;
    let widths = grid.column_widths.iter().map(|&w| size(w)).collect::<DltResult<Vec<u32>>>()?;
    // The table grows or shrinks by its lines. Its stored height can be larger than its rows' minimum heights.
    let before = grid_of(old)?;
    let total = |stored: u32, new: &[i64], old: &[i64]| size((i64::from(stored) + new.iter().sum::<i64>() - old.iter().sum::<i64>()).max(1));
    let table_width = total(old.common.width, &grid.column_widths, &before.column_widths)?;
    let table_height = total(old.common.height, &grid.row_heights, &before.row_heights)?;

    let t = table_mut(core, s, p, c)?;
    *t = old.clone();
    (t.row_count, t.col_count) = (small(grid.row_heights.len())?, small(grid.column_widths.len())?);
    t.row_sizes = row_sizes;
    t.cells = cells;
    t.rebuild_grid();
    // rhwp sums the table height, which the host paragraph's line needs, from the highest one-row cell of each row. One
    // cell carries the difference to the real height while rhwp lays the table out.
    let missing = i64::from(table_height) - t.get_row_heights().iter().map(|&h| i64::from(h)).sum::<i64>();
    if missing > 0 {
        let highest = t.cells.iter().map(|cell| if cell.row_span == 1 { cell.height } else { 0 }).max();
        if let Some(cell) = t.cells.iter_mut().find(|cell| cell.row_span == 1 && Some(cell.height) == highest) {
            cell.height += size(missing)?;
        }
    }
    core.set_table_column_widths_native(s, p, c, widths).map_err(|e| bad(e.to_string()))?;

    let t = table_mut(core, s, p, c)?;
    for (cell, place) in t.cells.iter_mut().zip(&grid.cells) {
        (cell.width, cell.height) = (size(place.column.size)?, size(place.row.size)?);
        let Source::Kept(i) = place.source else { continue };
        let own = &old.cells[i];
        match &merged {
            Some((anchor, paragraphs)) if i == *anchor => stack(paragraphs, &mut cell.paragraphs),
            _ if own.width == cell.width => cell.paragraphs.clone_from(&own.paragraphs),
            _ => stack(&own.paragraphs, &mut cell.paragraphs),
        }
    }
    (t.common.width, t.common.height) = (table_width, table_height);
    // The same sizes in the control's stored record (offsets 12 and 16 of the common object properties).
    if t.raw_ctrl_data.len() >= 20 {
        t.raw_ctrl_data[12..16].copy_from_slice(&table_width.to_le_bytes());
        t.raw_ctrl_data[16..20].copy_from_slice(&table_height.to_le_bytes());
    }
    Ok(())
}

/// Moves the lines of `paragraphs`, which rhwp broke again one paragraph at a time, below each other with the distances
/// that `before` has between its paragraphs.
fn stack(before: &[CoreParagraph], paragraphs: &mut [CoreParagraph]) {
    let start = |para: &CoreParagraph| para.line_segs.first().map(|line| line.vertical_pos);
    let end = |para: &CoreParagraph| para.line_segs.last().map(|line| line.vertical_pos + line.line_height + line.line_spacing);
    for k in 0..paragraphs.len().min(before.len()) {
        let target = if k == 0 {
            start(&before[0])
        } else {
            match (end(&before[k - 1]), start(&before[k]), end(&paragraphs[k - 1])) {
                // A paragraph above the end of the one before it starts on a new page.
                (Some(last), Some(first), Some(new_last)) if first >= last => Some(new_last + first - last),
                _ => start(&before[k]),
            }
        };
        if let (Some(target), Some(first)) = (target, start(&paragraphs[k])) {
            for line in &mut paragraphs[k].line_segs {
                line.vertical_pos += target - first;
            }
        }
    }
}

/// Applies a structural edit to the table at `loc` (section, paragraph, control) of the HWP file `source`.
pub(super) fn edit_structure(source: Vec<u8>, loc: (usize, usize, usize), edit: Edit) -> DltResult<Rewrite> {
    let (s, p, c) = loc;
    let original = inspect::open(&source).map_err(bad)?;
    let mut core = edit::open_core(&source)?;
    let old = table(&core, s, p, c)?.clone();
    let grid = edited_grid(&old, edit)?;
    lay_out(&mut core, loc, &old, &grid, None)?;

    let serialized = rhwp::serializer::serialize_hwp_with_report(core.document()).map_err(|e| bad(e.to_string()))?;
    let generated = inspect::open(&serialized.into_bytes()).map_err(bad)?;
    let path = format!("/BodyText/Section{s}");
    let sr = section(&original, &path)?;
    let dst = section(&generated, &path)?;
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
            write_table(&mut result, sr, dst, &grid, &old, &olds, &news, nc, ntab)?;
            continue;
        }
        result.extend_from_slice(&sr[child.index..end(child)]);
    }
    if !segments_written {
        write_line_segments(&mut result, dst, nhost);
    }
    result.extend_from_slice(&sr[end(host)..]);
    let bytes = commit_section(source, &path, sr, &result, original.header.compressed(), &core)?;

    let mut cell_ids = BTreeMap::new();
    let mut para_ids = BTreeMap::new();
    for (ni, cell) in grid.cells.iter().enumerate() {
        if let Source::Kept(i) = cell.source {
            cell_ids.insert(i, ni);
            for j in 0..old.cells[i].paragraphs.len() {
                para_ids.insert((i, j), (ni, j));
            }
        }
    }
    Ok(Rewrite { bytes, core, original, cell_ids, para_ids })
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
    grid: &Grid,
    old: &Table,
    olds: &BTreeMap<(u16, u16), CellRecords<'_>>,
    news: &BTreeMap<(u16, u16), CellRecords<'_>>,
    nc: &RecNode,
    ntab: usize,
) -> DltResult<()> {
    result.extend_from_slice(&dst[nc.index..=ntab]);
    for cell in &grid.cells {
        let key = (cell.row.at as u16, cell.column.at as u16);
        let generated = news.get(&key).ok_or_else(|| bad("missing generated cell"))?;
        match cell.source {
            Source::Kept(i) => {
                let previous = olds.get(&(old.cells[i].row, old.cells[i].col)).ok_or_else(|| bad("missing original cell"))?;
                result.push(cell_header(sr, dst, Some(previous), generated)?);
                if previous.paras.len() != generated.paras.len() {
                    return Err(bad("cell paragraph count changed"));
                }
                for (sp, gp) in previous.paras.iter().zip(&generated.paras) {
                    write_paragraph(result, sr, dst, sp, gp)?;
                }
            }
            Source::Copied(_) => {
                result.push(cell_header(sr, dst, None, generated)?);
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
pub(super) fn apply(engine: &HwpEngine, a: &Artifact, ids: IdMap, id: &str, loc: (usize, usize, usize), edit: Edit, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let source = engine.encode_native(a, ctx)?.bytes;
    finish(engine, a, id, ids, loc, edit_structure(source, loc, edit)?, ctx)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{json, Value};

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
    fn inserted_row_copies_the_row_it_is_inserted_before() {
        let (src, at) = fixture(3, 3, None);
        let (_, _, w0, before) = read(&src, at);
        let (rows, cols, wt, cells) = read(&run(&src, at, Edit::InsertRows { at: 1, count: 1 }).unwrap(), at);
        assert_eq!((rows, cols, cells.len()), (4, 3, 12));
        assert_eq!(wt, w0, "a row insert keeps the table width");
        let new = cell(&cells, 1, 1);
        assert_eq!((new.text.as_str(), new.bf), ("", 2), "empty text, border fill of row 1");
        assert_eq!(new.height, cell(&before, 1, 1).height, "height of row 1");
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
    fn two_rows_inserted_together_copy_the_row_after_the_insertion() {
        let (src, at) = fixture(3, 3, None);
        let (rows, _, _, cells) = read(&run(&src, at, Edit::InsertRows { at: 1, count: 2 }).unwrap(), at);
        assert_eq!(rows, 5);
        for r in [1, 2] {
            assert_eq!((cell(&cells, r, 0).text.as_str(), cell(&cells, r, 0).bf), ("", 2));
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

    /// A file with `table` as measured (docs/office/hangul-table-model.jsonl): `[row, column, row span, column span, width,
    /// height, source, text]` cells. Border fill 3 + k marks the k-th cell.
    fn measured(table: &Value) -> (Vec<u8>, Loc) {
        let n = |v: &Value| v.as_u64().unwrap() as u32;
        let cells = table["cells"].as_array().unwrap();
        let mut core = crate::edit::open_core(&fixture(1, 1, None).0).unwrap();
        let loc = find(&core);
        let doc = core.document_mut();
        let fill = doc.doc_info.border_fills[0].clone();
        doc.doc_info.border_fills.resize(2 + cells.len(), fill);
        doc.doc_info.raw_stream = None;
        doc.sections[0].raw_stream = None;
        let t = table_mut(&mut core, loc.0, loc.1, loc.2).unwrap();
        let first = t.cells[0].clone();
        (t.row_count, t.col_count) = (n(&table["rows"]) as u16, n(&table["cols"]) as u16);
        t.cells = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut cell = Cell::new_from_template(n(&c[1]) as u16, n(&c[0]) as u16, n(&c[4]), n(&c[5]), &first);
                (cell.row_span, cell.col_span, cell.border_fill_id) = (n(&c[2]) as u16, n(&c[3]) as u16, 3 + i as u16);
                let lines = c[7].as_str().unwrap().split('\n').count();
                cell.paragraphs = vec![cell.paragraphs[0].clone(); lines];
                cell
            })
            .collect();
        t.row_sizes = (0..t.row_count).map(|r| t.cells.iter().filter(|c| c.row == r).count() as i16).collect();
        t.rebuild_grid();
        let sum = |t: &Table, column: bool| t.cells.iter().filter(|c| if column { c.row == 0 } else { c.col == 0 }).map(|c| if column { c.width } else { c.height }).sum::<u32>();
        let (width, height) = (sum(t, true), sum(t, false));
        (t.common.width, t.common.height) = (width, height);
        t.raw_ctrl_data[12..16].copy_from_slice(&width.to_le_bytes());
        t.raw_ctrl_data[16..20].copy_from_slice(&height.to_le_bytes());
        for (i, c) in cells.iter().enumerate() {
            for (k, line) in c[7].as_str().unwrap().split('\n').enumerate().filter(|(_, line)| !line.is_empty()) {
                ok(core.insert_text_in_cell_native(loc.0, loc.1, loc.2, i, k, 0, line));
            }
        }
        (ok(rhwp::serializer::serialize_hwp_with_report(core.document())).into_bytes(), loc)
    }

    fn find(core: &Core) -> Loc {
        let paragraphs = core.document().sections[0].paragraphs.iter().enumerate();
        let mut tables = paragraphs.flat_map(|(p, para)| para.controls.iter().enumerate().filter(|(_, ctrl)| matches!(ctrl, Control::Table(_))).map(move |(c, _)| (0, p, c)));
        tables.next().expect("a table")
    }

    /// Runs `check(name, inserted, the product's file or its refusal, table location, input, Hangul's step)` for every
    /// measured edit that the product has (`hangul_table_model.rs` of HWPX lists the others).
    fn each_measured_edit(mut check: impl FnMut(&str, bool, DltResult<Vec<u8>>, Loc, &Value, &Value)) {
        let cases = include_str!("../../../../docs/office/hangul-table-model.jsonl").lines().filter(|l| !l.trim().is_empty());
        for case in cases.map(|l| serde_json::from_str::<Value>(l).unwrap()).filter(|v| v.get("id").is_some()) {
            let mut table = case["setup"].clone();
            for (k, (edit, step)) in case["edits"].as_array().unwrap().iter().zip(case["steps"].as_array().unwrap()).enumerate() {
                if edit[0] == "reopen" {
                    continue;
                }
                let n = |v: &Value| v.as_u64().unwrap() as u16;
                let (r, c) = (n(&edit[1]), n(&edit[2]));
                let caret = table["cells"].as_array().unwrap().iter().find(|v| (n(&v[0])..n(&v[0]) + n(&v[2])).contains(&r) && (n(&v[1])..n(&v[1]) + n(&v[3])).contains(&c)).unwrap();
                let (row, col, rows, cols) = (n(&caret[0]), n(&caret[1]), n(&caret[2]), n(&caret[3]));
                let structure = match edit[0].as_str().unwrap() {
                    "upper" => Some(Edit::InsertRows { at: row, count: 1 }),
                    "left" => Some(Edit::InsertColumns { at: col, count: 1 }),
                    "lower" if row + rows == n(&table["rows"]) => Some(Edit::InsertRows { at: row + rows, count: 1 }),
                    "right" if col + cols == n(&table["cols"]) => Some(Edit::InsertColumns { at: col + cols, count: 1 }),
                    "delrow" => Some(Edit::DeleteRows { at: row, count: rows }),
                    "delcol" => Some(Edit::DeleteColumns { at: col, count: cols }),
                    _ => None,
                };
                if structure.is_some() || edit[0] == "merge" {
                    let (source, loc) = measured(&table);
                    let saved = match structure {
                        Some(structure) => run(&source, loc, structure),
                        None => crate::table_edit::merge_cells(source, loc, (r, c), Some((n(&edit[3]), n(&edit[4])))).map(|out| out.bytes),
                    };
                    let inserted = matches!(structure, Some(Edit::InsertRows { .. } | Edit::InsertColumns { .. }));
                    check(&format!("{}/{k}", case["id"].as_str().unwrap()), inserted, saved, loc, &table, step);
                }
                table = step["table"].clone();
            }
        }
    }

    #[test]
    fn saved_tables_are_hanguls() {
        let mut compared = 0;
        each_measured_edit(|name, inserted, saved, loc, input, step| {
            let saved = match saved {
                Ok(saved) => saved,
                Err(e) => {
                    assert_eq!(step["ok"], false, "{name}: refused ({e})");
                    return;
                }
            };
            assert_eq!(step["ok"], true, "{name}: Hangul refuses");
            let (rows, cols, width, cells) = read(&saved, loc);
            let theirs = &step["table"];
            assert_eq!((rows, cols), (theirs["rows"].as_u64().unwrap() as usize, theirs["cols"].as_u64().unwrap() as usize), "{name}");
            // Hangul leaves the size of a cell that an insertion grew as it was (table_grid.rs compares the other sizes).
            let ours: Vec<Value> = cells
                .iter()
                .map(|c| {
                    let source = &input["cells"][c.bf - 3][6];
                    if inserted { json!([c.row, c.col, c.rs, c.cs, source, c.text]) } else { json!([c.row, c.col, c.rs, c.cs, c.width, c.height, source, c.text]) }
                })
                .collect();
            let theirs: Vec<Value> = theirs["cells"].as_array().unwrap().iter().map(|c| if inserted { json!([c[0], c[1], c[2], c[3], c[6], c[7]]) } else { c.clone() }).collect();
            assert_eq!(ours, theirs, "{name}");
            assert_eq!(width, cells.iter().filter(|c| c.row == 0).map(|c| c.width).sum::<i64>(), "{name}: table width");
            let core = crate::edit::open_core(&saved).unwrap();
            let t = crate::table_edit::table(&core, loc.0, loc.1, loc.2).unwrap();
            assert_eq!(i64::from(t.common.height), cells.iter().filter(|c| c.col == 0).map(|c| c.height).sum::<i64>(), "{name}: table height");
            for cell in &t.cells {
                let lines: Vec<_> = cell.paragraphs.iter().flat_map(|p| &p.line_segs).collect();
                assert!(lines.windows(2).all(|two| two[1].vertical_pos >= two[0].vertical_pos + two[0].line_height), "{name}: lines overlap");
            }
            compared += 1;
        });
        assert_eq!(compared, 128, "edits compared");
    }

    /// Writes what the product saves into `$DLT_HANGUL_WORK/model-hwp`, for `hangul_table_model.py open`.
    #[test]
    #[ignore = "oracle step: DLT_HANGUL_WORK=<dir>"]
    fn hangul_table_model_write_files() {
        let dir = std::path::PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK")).join("model-hwp");
        std::fs::create_dir_all(&dir).unwrap();
        each_measured_edit(|name, _, saved, _, _, _| {
            if let Ok(saved) = saved {
                std::fs::write(dir.join(format!("{}.hwp", name.replace('/', "_"))), saved).unwrap();
            }
        });
    }
}
