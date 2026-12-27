use super::*;
use inspect::{RecNode, Record};
use rhwp::model::{control::Control, table::Table};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Write},
};
use table_grid::Source;
use unicode_segmentation::UnicodeSegmentation;

fn bad(msg: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::UnsafeRoundtrip, msg.into())
}
pub(super) fn table(core: &Core, s: usize, p: usize, c: usize) -> DltResult<&Table> {
    match core.document().sections.get(s).and_then(|s| s.paragraphs.get(p)).and_then(|p| p.controls.get(c)) {
        Some(Control::Table(t)) => Ok(t),
        _ => Err(bad("HWP table mapping is no longer current")),
    }
}
pub(super) fn list(engine: &HwpEngine, a: &Artifact, ctx: &EngineContext<'_>) -> DltResult<Vec<OfficeObject>> {
    let session = engine.session(a, ctx)?;
    let mut objects = vec![];
    let mut ordered: Vec<_> = session.ids.by_id.iter().filter(|(_, loc)| loc.kind == project::LocKind::Table).collect();
    ordered.sort_by_key(|(_, loc)| &loc.path);
    for (id, loc) in ordered {
        if loc.kind != project::LocKind::Table {
            continue;
        }
        let [s, p, c] = *loc.path.as_slice() else { continue };
        let t = table(&session.core, s, p, c)?;
        objects.push(OfficeObject {
            id: id.clone(),
            name: format!("표 {} · {} × {}", objects.len() + 1, t.row_count, t.col_count),
            page: None,
            body: OfficeObjectBody::Table {
                rows: t.row_count.into(),
                columns: t.col_count.into(),
                merge: session.state.read_only.is_none(),
                cells: t
                    .cells
                    .iter()
                    .map(|cell| OfficeCell {
                        row: cell.row.into(),
                        column: cell.col.into(),
                        row_span: cell.row_span.into(),
                        column_span: cell.col_span.into(),
                        text: cell.paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n"),
                    })
                    .collect(),
            },
        });
    }
    for object in &mut objects {
        if let OfficeObjectBody::Table { cells, .. } = &mut object.body {
            cells.sort_by_key(|c| (c.row, c.column));
        }
    }
    Ok(objects)
}

/// End (exclusive) of a record and its children.
pub(super) fn end(node: &RecNode) -> usize {
    node.children.last().map_or(node.index + 1, end)
}

/// The records of section stream `path` of `file`.
pub(super) fn section<'a>(file: &'a inspect::Hwp5, path: &str) -> DltResult<&'a [Record]> {
    if path.starts_with("/BodyText/") && file.records.contains_key(&path.replacen("/BodyText/", "/ViewText/", 1)) {
        return Err(bad("A direct record edit cannot address the flattened copy of a tracked section"));
    }
    file.records.get(path).map(Vec::as_slice).ok_or_else(|| bad(format!("missing section {path}")))
}
pub(super) struct CellRecords<'a> {
    pub(super) header: &'a RecNode,
    pub(super) paras: Vec<&'a RecNode>,
}
type CellsByPosition<'a> = BTreeMap<(u16, u16), CellRecords<'a>>;

pub(super) fn groups<'a>(rs: &[Record], ctrl: &'a RecNode) -> DltResult<(usize, CellsByPosition<'a>)> {
    let at = ctrl
        .children
        .iter()
        .position(|n| rs[n.index].tag == inspect::TAG_TABLE)
        .ok_or_else(|| bad("missing table record"))?;
    let mut cells = BTreeMap::new();
    let mut coord = None;
    for n in &ctrl.children[at + 1..] {
        match rs[n.index].tag {
            inspect::TAG_LIST_HEADER => {
                let h = inspect::parse_cell(&rs[n.index].payload).ok_or_else(|| bad("short cell header"))?;
                coord = Some((h.row, h.col));
                if cells.insert((h.row, h.col), CellRecords { header: n, paras: vec![] }).is_some() {
                    return Err(bad("duplicate cell address"));
                }
            }
            inspect::TAG_PARA_HEADER => cells
                .get_mut(&coord.ok_or_else(|| bad("unowned paragraph"))?)
                .ok_or_else(|| bad("missing cell"))?
                .paras
                .push(n),
            _ => return Err(DltError::unsupported("table has additional cell-level controls")),
        }
    }
    Ok((ctrl.children[at].index, cells))
}
pub(super) fn control<'a>(rs: &[Record], tree: &'a [RecNode], p: usize, c: usize) -> DltResult<&'a RecNode> {
    tree.get(p)
        .and_then(|p| p.children.iter().filter(|n| rs[n.index].tag == inspect::TAG_CTRL_HEADER).nth(c))
        .filter(|n| rs[n.index].payload.starts_with(b" lbt"))
        .ok_or_else(|| bad("cannot locate table control"))
}
pub(super) fn encode(records: &[Record], compressed: bool) -> DltResult<Vec<u8>> {
    let mut out = vec![];
    for rec in records {
        let len = u32::try_from(rec.payload.len()).map_err(|_| bad("record too long"))?;
        let header = u32::from(rec.tag) | (u32::from(rec.level) << 10) | (len.min(4095) << 20);
        out.extend(header.to_le_bytes());
        if len >= 4095 {
            out.extend(len.to_le_bytes());
        }
        out.extend(&rec.payload);
    }
    if !compressed {
        return Ok(out);
    }
    Ok(super::compressed::compress(&out)?)
}

pub(super) fn apply(
    engine: &HwpEngine,
    a: &Artifact,
    id: &str,
    edit: &OfficeEdit,
    ctx: &EngineContext<'_>,
) -> DltResult<PreparedChange> {
    let session = engine.session(a, ctx)?;
    let ids = session.ids;
    let loc = ids.loc(id).filter(|l| l.kind == project::LocKind::Table).ok_or_else(|| bad("unknown table"))?;
    let [s, p, c] = *loc.path.as_slice() else {
        return Err(DltError::unsupported("select a top-level HWP table"));
    };
    if session.state.read_only.is_some() || session.state.protected_paragraphs.contains(&format!("{s}.{p}")) {
        return Err(DltError::unsupported("protected HWP table"));
    }
    if let Some(structure) = table_structure::Edit::from_office(edit)? {
        return table_structure::apply(engine, a, ids, id, (s, p, c), structure, ctx);
    }
    if let OfficeEdit::TableText { row, column, text } = edit {
        let t = table(&session.core, s, p, c)?;
        let ci = table_structure::grid_of(t)?
            .original_at(*row as usize, *column as usize)
            .ok_or_else(|| bad("unknown cell"))?;
        let cell = &t.cells[ci];
        let lines: Vec<_> = text.split('\n').collect();
        if lines.len() != cell.paragraphs.len() {
            return Err(DltError::unsupported("use the page editor to change the number of HWP cell paragraphs"));
        }
        let mut ops = vec![];
        for (k, (para, line)) in cell.paragraphs.iter().zip(lines).enumerate() {
            if para.text == line {
                continue;
            }
            let pid = ids
                .id_at(project::LocKind::Paragraph, &[s, p, c, ci, k])
                .ok_or_else(|| bad("missing cell paragraph ID"))?;
            let paragraph =
                designllm_flow::find_paragraph(flow(a)?, pid).ok_or_else(|| bad("cell paragraph is missing"))?;
            let logical = designllm_flow::LogicalParagraph::new(paragraph);
            if logical.graphemes.iter().any(|g| g.protected) {
                return Err(DltError::unsupported("cell contains a protected inline object"));
            }
            let old = logical.text.graphemes(true).collect::<Vec<_>>();
            let new = line.graphemes(true).collect::<Vec<_>>();
            let start = old.iter().zip(&new).take_while(|(x, y)| x == y).count();
            let suffix = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(x, y)| x == y).count();
            ops.push(Operation::ReplaceText {
                range: TextRange { paragraph_id: pid.clone(), start: start as u32, end: (old.len() - suffix) as u32 },
                text: new[start..new.len() - suffix].concat(),
            });
        }
        return engine.prepare_change(a, &ops, ctx);
    }
    let (row, col, merge) = match edit {
        OfficeEdit::Merge { row, column, row_span, column_span } => (*row, *column, Some((*row_span, *column_span))),
        OfficeEdit::Split { row, column, .. } => (*row, *column, None),
        _ => return Err(DltError::unsupported("expected HWP table edit")),
    };
    let cv = |n: u32| u16::try_from(n).map_err(|_| bad("table coordinate out of bounds"));
    let merge = match merge {
        Some((h, w)) => Some((cv(h)?, cv(w)?)),
        None => None,
    };
    let source = engine.encode_native(a, ctx)?.bytes;
    finish(engine, a, id, ids, (s, p, c), merge_cells(source, (s, p, c), (cv(row)?, cv(col)?), merge)?, ctx)
}

/// Sets the vertical alignment of the text of table cells: of a cell, or of every cell of a table. Bits 21 and 22 of the attributes in
/// the list header of a cell hold it; nothing else of the file changes.
pub(super) fn align(engine: &HwpEngine, a: &Artifact, node_ids: &[Id], align: VerticalAlign, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let code: u32 = match align {
        VerticalAlign::Top => 0,
        VerticalAlign::Middle => 1,
        VerticalAlign::Bottom => 2,
    };
    let (mut next, mut changed, mut diagnostics) = (a.clone(), BTreeSet::new(), Vec::new());
    for id in node_ids {
        let session = engine.session(&next, ctx)?;
        let place = session.ids.loc(id).map(|loc| (loc.kind, loc.path.clone()));
        let (loc, only) = match place {
            Some((project::LocKind::Table, path)) if path.len() == 3 => ((path[0], path[1], path[2]), None),
            Some((project::LocKind::Cell, path)) if path.len() == 4 => ((path[0], path[1], path[2]), Some(path[3])),
            _ => return Err(DltError::unsupported(format!("vertical_align is for the cells of a top-level table in HWP, and {id} is none"))),
        };
        let (s, p, c) = loc;
        if session.state.read_only.is_some() || session.state.protected_paragraphs.contains(&format!("{s}.{p}")) {
            return Err(DltError::unsupported("protected HWP table"));
        }
        let table_id = session.ids.id_at(project::LocKind::Table, &[s, p, c]).cloned().ok_or_else(|| bad("missing table ID"))?;
        let source = engine.encode_native(&next, ctx)?.bytes;
        let original = inspect::open(&source).map_err(bad)?;
        let core = edit::open_core(&source)?;
        let cells = &table(&core, s, p, c)?.cells;
        let path = format!("/BodyText/Section{s}");
        let records = section(&original, &path)?;
        let tree = inspect::build_tree(records).map_err(bad)?;
        let (_, headers) = groups(records, control(records, &tree, p, c)?)?;
        let mut result = records.to_vec();
        for (_, cell) in cells.iter().enumerate().filter(|(i, _)| only.is_none_or(|only| only == *i)) {
            let header = headers.get(&(cell.row, cell.col)).ok_or_else(|| bad("missing original cell"))?;
            let bytes = &mut result[header.header.index].payload[2..6];
            let attributes = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            bytes.copy_from_slice(&(attributes & !(3 << 21) | code << 21).to_le_bytes());
        }
        let cell_ids = (0..cells.len()).map(|i| (i, i)).collect();
        let para_ids = cells.iter().enumerate().flat_map(|(i, cell)| (0..cell.paragraphs.len()).map(move |j| ((i, j), (i, j)))).collect();
        let bytes = commit_section(source, &path, records, &result, original.header.compressed(), &core)?;
        let core = edit::open_core(&bytes)?;
        let done = finish(engine, &next, &table_id, session.ids, loc, Rewrite { bytes, core, original, cell_ids, para_ids }, ctx)?;
        next = done.artifact;
        changed.extend(done.changed_ids);
        changed.insert(id.clone());
        diagnostics.extend(done.diagnostics);
    }
    Ok(PreparedChange { artifact: next, changed_ids: changed.into_iter().collect(), diagnostics })
}

/// A table edit written into the file: the bytes with the rewritten section stream, the edited model, the original
/// file, and the ID remapping of the table's cells (old cell index to new cell index, and old (cell, paragraph) to new
/// (cell, paragraph)).
pub(super) struct Rewrite {
    pub(super) bytes: Vec<u8>,
    pub(super) core: Core,
    pub(super) original: inspect::Hwp5,
    pub(super) cell_ids: BTreeMap<usize, usize>,
    pub(super) para_ids: BTreeMap<(usize, usize), (usize, usize)>,
}

/// Merges the area `merge` = (rows, columns) from (`r`, `k`) by Hangul's rule (`table_grid`), or splits the merged cell at (`r`, `k`) when `merge` is
/// `None`, in the table at `loc` of the HWP file `source`. Only the table control is written back: cells keep their
/// original records, with the new addresses, spans and sizes.
pub(super) fn merge_cells(source: Vec<u8>, (s, p, c): (usize, usize, usize), (r, k): (u16, u16), merge: Option<(u16, u16)>) -> DltResult<Rewrite> {
    let original = inspect::open(&source).map_err(bad)?;
    let mut core = edit::open_core(&source)?;
    let old = table(&core, s, p, c)?.clone();
    let old_index: BTreeMap<_, _> = old.cells.iter().enumerate().map(|(i, v)| ((v.row, v.col), i)).collect();
    // The merge, and for each cell of the new table the cell it was.
    let (merged, sources) = match merge {
        Some((h, w)) => {
            let mut grid = table_structure::grid_of(&old)?;
            let merged = grid.merge((r.into(), k.into()), (h.into(), w.into())).map_err(DltError::unsupported)?;
            if !old.zones.is_empty() && (grid.row_heights.len(), grid.column_widths.len()) != (old.row_count.into(), old.col_count.into()) {
                return Err(DltError::unsupported("the merge removes a line of a table with cell zones"));
            }
            // rhwp moves the paragraphs into the merged cell; the grid gives the cells.
            let at = |v: usize| u16::try_from(v).map_err(|_| bad("table coordinate out of bounds"));
            let ((r0, c0), (rows, columns)) = (merged.at, merged.lines);
            let first = (at(r0)?, at(c0)?);
            core.merge_table_cells_native(s, p, c, first.0, first.1, at(r0 + rows - 1)?, at(c0 + columns - 1)?).map_err(|e| bad(e.to_string()))?;
            let cell = table(&core, s, p, c)?.cells.iter().find(|v| (v.row, v.col) == first).ok_or_else(|| bad("the merged cell is missing"))?;
            let paragraphs = cell.paragraphs.clone();
            table_structure::lay_out(&mut core, (s, p, c), &old, &grid, Some((merged.anchor, paragraphs)))?;
            let sources = grid.cells.iter().map(|cell| match cell.source { Source::Kept(i) => Some(i), Source::Copied(_) => None }).collect();
            (Some(merged), sources)
        }
        None => {
            let anchor = old_index.get(&(r, k)).ok_or_else(|| bad("select the top-left cell"))?;
            if old.cells[*anchor].row_span == 1 && old.cells[*anchor].col_span == 1 {
                return Err(bad("select a merged cell or a rectangle of at least two cells"));
            }
            core.split_table_cell_native(s, p, c, r, k).map_err(|e| bad(e.to_string()))?;
            let sources: Vec<Option<usize>> = table(&core, s, p, c)?.cells.iter().map(|v| old_index.get(&(v.row, v.col)).copied()).collect();
            (None, sources)
        }
    };
    let new = table(&core, s, p, c)?;
    let serialized = rhwp::serializer::serialize_hwp_with_report(core.document()).map_err(|e| bad(e.to_string()))?;
    let generated = inspect::open(&serialized.into_bytes()).map_err(bad)?;
    let path = format!("/BodyText/Section{s}");
    let sr = section(&original, &path)?;
    let dst = section(&generated, &path)?;
    let ot = inspect::build_tree(sr).map_err(bad)?;
    let nt = inspect::build_tree(dst).map_err(bad)?;
    let oc = control(sr, &ot, p, c)?;
    let nc = control(dst, &nt, p, c)?;
    let (otab, olds) = groups(sr, oc)?;
    let (ntab, news) = groups(dst, nc)?;
    let mut result = sr[..otab + 1].to_vec();
    // Keep unknown table properties and zone descriptions. Only the numbers of rows and columns and the per-row physical
    // cell counts change.
    let counts = dst[ntab].payload.get(18..18 + 2 * usize::from(new.row_count)).ok_or_else(|| bad("invalid table row counts"))?;
    let record = &mut result[otab].payload;
    if record.len() < 18 + 2 * usize::from(old.row_count) {
        return Err(bad("short original table record"));
    }
    record[4..8].copy_from_slice(&dst[ntab].payload[4..8]);
    record.splice(18..18 + 2 * usize::from(old.row_count), counts.iter().copied());
    let mut cell_ids = BTreeMap::new();
    let mut para_ids = BTreeMap::new();
    for (ni, cell) in new.cells.iter().enumerate() {
        let pos = (cell.row, cell.col);
        let generated = news.get(&pos).ok_or_else(|| bad("missing generated cell"))?;
        let source = sources.get(ni).copied().flatten();
        let previous = source.and_then(|i| olds.get(&(old.cells[i].row, old.cells[i].col)));
        result.push(cell_header(sr, dst, previous, generated)?);
        let mut owners: Vec<usize> = source.into_iter().collect();
        if let Some(i) = source {
            cell_ids.insert(i, ni);
        }
        if let Some(merged) = merged.as_ref().filter(|merged| source == Some(merged.anchor)) {
            let filled = |i: &usize| !matches!(old.cells[*i].paragraphs.as_slice(), [p] if p.text.is_empty() && p.controls.is_empty());
            owners.extend(merged.covered.iter().copied().filter(filled));
        }
        let mut source_paras = Vec::new();
        for oi in owners {
            let v = &old.cells[oi];
            let records = olds.get(&(v.row, v.col)).ok_or_else(|| bad("missing original cell"))?;
            for (j, para) in records.paras.iter().enumerate() {
                para_ids.insert((oi, j), (ni, source_paras.len()));
                source_paras.push(*para);
            }
        }
        if previous.is_some() && source_paras.len() != generated.paras.len() {
            return Err(bad("merge would lose a cell paragraph"));
        }
        for (i, gp) in generated.paras.iter().enumerate() {
            match source_paras.get(i) {
                Some(sp) => write_paragraph(&mut result, sr, dst, sp, gp)?,
                None => result.extend_from_slice(&dst[gp.index..end(gp)]),
            }
        }
    }
    result.extend_from_slice(&sr[end(oc)..]);
    let bytes = commit_section(source, &path, sr, &result, original.header.compressed(), &core)?;
    Ok(Rewrite { bytes, core, original, cell_ids, para_ids })
}

/// The list header of a rewritten cell: the original record of a cell that existed (`previous`) with rhwp's address,
/// spans and sizes, or rhwp's record of a new cell.
pub(super) fn cell_header(sr: &[Record], dst: &[Record], previous: Option<&CellRecords<'_>>, generated: &CellRecords<'_>) -> DltResult<Record> {
    if !generated.header.children.is_empty() || previous.is_some_and(|v| !v.header.children.is_empty()) {
        return Err(bad("unsupported cell header"));
    }
    let g = &dst[generated.header.index].payload;
    let Some(previous) = previous else { return Ok(dst[generated.header.index].clone()) };
    let original = &sr[previous.header.index];
    if original.payload.len() < 24 || g.len() < 24 {
        return Err(bad("unsupported cell header"));
    }
    let mut header = original.clone();
    header.payload[0..2].copy_from_slice(&g[0..2]);
    header.payload[8..24].copy_from_slice(&g[8..24]);
    // The first four bytes of the optional cell extension may mirror the cell width.
    if header.payload.len() >= 38 && g.len() >= 38 && original.payload[16..20] == original.payload[34..38] {
        header.payload[34..38].copy_from_slice(&g[16..20]);
    }
    Ok(header)
}

/// Writes one cell paragraph: its original header and records, with the line segments that rhwp produced.
pub(super) fn write_paragraph(result: &mut Vec<Record>, sr: &[Record], dst: &[Record], sp: &RecNode, gp: &RecNode) -> DltResult<()> {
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

/// Writes `records` as section stream `path` of `source` and checks the result: the section has no record problem that
/// the original section `sr` did not have, and the file reads back as `core`'s model.
pub(super) fn commit_section(source: Vec<u8>, path: &str, sr: &[Record], records: &[Record], compressed: bool, core: &Core) -> DltResult<Vec<u8>> {
    let mut cfb = cfb::CompoundFile::open(Cursor::new(source))?;
    let stream = encode(records, compressed)?;
    cfb.create_stream(path)?.write_all(&stream)?;
    cfb.flush()?;
    let bytes = cfb.into_inner().into_inner();
    let parsed = inspect::open(&bytes).map_err(bad)?;
    let existing_problems = inspect::section_consistency(sr);
    if let Some(problem) = inspect::section_consistency(section(&parsed, path)?).into_iter().find(|p| !existing_problems.contains(p)) {
        return Err(bad(problem));
    }
    let actual = view::inspect_view(&parsed).map_err(bad)?;
    if let Some(diff) = view::first_difference(&view::rhwp_view(core.document()), &actual) {
        return Err(bad(diff));
    }
    Ok(bytes)
}

/// Ends a table edit as an engine change: the IDs of the table at `loc` follow the rewrite's remapping, the preview
/// streams are refreshed, and the artifact is rebuilt from the new bytes.
pub(super) fn finish(engine: &HwpEngine, a: &Artifact, id: &str, mut ids: IdMap, (s, p, c): (usize, usize, usize), rewrite: Rewrite, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let Rewrite { bytes, core, original, cell_ids, para_ids } = rewrite;
    ids.by_id.retain(|_, loc| {
        if !loc.path.starts_with(&[s, p, c]) || loc.path.len() < 4 {
            return true;
        }
        let oi = loc.path[3];
        if loc.path.len() == 4 {
            if let Some(&ni) = cell_ids.get(&oi) {
                loc.path[3] = ni;
                return true;
            }
        } else if let Some(&(ni, np)) = para_ids.get(&(oi, loc.path[4])) {
            loc.path[3] = ni;
            loc.path[4] = np;
            return true;
        }
        false
    });
    ids.rebuild();
    finish_records(engine, a, vec![id.into()], ids, (bytes, &core, &original), ctx)
}

pub(super) fn finish_records(engine: &HwpEngine, a: &Artifact, mut targets: Vec<Id>, ids: IdMap, (bytes, core, original): (Vec<u8>, &Core, &inspect::Hwp5), ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes))?;
    let projection = project::project(core.document(), Some(&ids), false, Assets::Store(ctx.assets))?;
    if cfb.is_stream("/PrvText") {
        let text: Vec<u8> = preview_text(&projection.document).encode_utf16().flat_map(u16::to_le_bytes).collect();
        cfb.create_stream("/PrvText")?.write_all(&text)?;
    }
    let mut diagnostics = Vec::new();
    if cfb.is_stream("/PrvImage") {
        if let Some(image) = engine.preview_image(&projection.document, original, ctx, &mut diagnostics)? {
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
    next.native.as_mut().ok_or_else(|| bad("the rebuilt HWP artifact has no native source"))?.mappings = projection.ids.to_mappings();
    let mut changed = changed_between(flow(a)?, flow(&next)?);
    changed.append(&mut targets);
    changed.sort();
    changed.dedup();
    Ok(PreparedChange { artifact: next, changed_ids: changed, diagnostics })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table_structure::tests::fixture;

    /// The text of each cell of the table at `loc`, by address.
    fn texts(bytes: &[u8], (s, p, c): (usize, usize, usize)) -> Vec<((u16, u16, u16, u16), String)> {
        let core = edit::open_core(bytes).unwrap();
        let mut out: Vec<_> = table(&core, s, p, c).unwrap().cells.iter()
            .map(|v| ((v.row, v.col, v.row_span, v.col_span), v.paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn merge_keeps_the_texts_of_merged_cells_and_split_restores_the_grid() {
        let (src, at) = fixture(2, 2, None);
        let merged = merge_cells(src, at, (0, 0), Some((1, 2))).unwrap();
        assert_eq!(texts(&merged.bytes, at), [((0, 0, 1, 2), "r0c0\nr0c1".to_string()), ((1, 0, 1, 1), "r1c0".into()), ((1, 1, 1, 1), "r1c1".into())]);
        assert_eq!((merged.cell_ids[&0], merged.para_ids[&(1, 0)]), (0, (0, 1)), "cell (0, 1) became the second paragraph of the merged cell");
        let split = merge_cells(merged.bytes, at, (0, 0), None).unwrap();
        let grid: Vec<_> = texts(&split.bytes, at).into_iter().map(|(at, _)| at).collect();
        assert_eq!(grid, [(0, 0, 1, 1), (0, 1, 1, 1), (1, 0, 1, 1), (1, 1, 1, 1)]);
    }

    #[test]
    fn a_missing_section_is_an_error() {
        let (src, _) = fixture(2, 2, None);
        let file = inspect::open(&src).unwrap();
        assert!(section(&file, "/BodyText/Section9").is_err());
        assert!(merge_cells(src, (9, 0, 0), (0, 0), Some((1, 2))).is_err());
    }
}
