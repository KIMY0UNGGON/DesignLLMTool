use super::*;
use inspect::{RecNode, Record};
use rhwp::model::{control::Control, table::Table};
use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
};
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

fn end(node: &RecNode) -> usize {
    node.children.last().map_or(node.index + 1, end)
}
pub(super) struct CellRecords<'a> {
    pub(super) header: &'a RecNode,
    pub(super) paras: Vec<&'a RecNode>,
}
pub(super) fn groups<'a>(rs: &[Record], ctrl: &'a RecNode) -> DltResult<(usize, BTreeMap<(u16, u16), CellRecords<'a>>)> {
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
    let mut ids = session.ids;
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
        let ci = t
            .cells
            .iter()
            .position(|v| u32::from(v.row) == *row && u32::from(v.col) == *column)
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
        OfficeEdit::Split { row, column } => (*row, *column, None),
        _ => return Err(DltError::unsupported("expected HWP table edit")),
    };
    let cv = |n: u32| u16::try_from(n).map_err(|_| bad("table coordinate out of bounds"));
    let (r, k) = (cv(row)?, cv(col)?);
    let source = engine.encode_native(a, ctx)?.bytes;
    let original = inspect::open(&source).map_err(bad)?;
    let mut core = edit::open_core(&source)?;
    let old = table(&core, s, p, c)?.clone();
    let anchor =
        old.cells.iter().position(|v| (v.row, v.col) == (r, k)).ok_or_else(|| bad("select the top-left cell"))?;
    let (h, w) = if let Some((h, w)) = merge {
        (cv(h)?, cv(w)?)
    } else {
        (old.cells[anchor].row_span, old.cells[anchor].col_span)
    };
    let er = r.checked_add(h).filter(|&end| h > 0 && end <= old.row_count).ok_or_else(|| bad("invalid merge rows"))?;
    let ec =
        k.checked_add(w).filter(|&end| w > 0 && end <= old.col_count).ok_or_else(|| bad("invalid merge columns"))?;
    if u32::from(h) * u32::from(w) > 65_536 {
        return Err(DltError::unsupported("table edit exceeds 65,536 cells"));
    }
    if h == 1 && w == 1 {
        return Err(bad("select a merged cell or a rectangle of at least two cells"));
    }
    if merge.is_some() {
        core.merge_table_cells_native(s, p, c, r, k, er - 1, ec - 1)
    } else {
        core.split_table_cell_native(s, p, c, r, k)
    }
    .map_err(|e| bad(e.to_string()))?;
    let new = table(&core, s, p, c)?;
    let serialized = rhwp::serializer::serialize_hwp_with_report(core.document()).map_err(|e| bad(e.to_string()))?;
    let generated = inspect::open(&serialized.into_bytes()).map_err(bad)?;
    let path = format!("/BodyText/Section{s}");
    let sr = &original.records[&path];
    let dst = &generated.records[&path];
    let ot = inspect::build_tree(sr).map_err(bad)?;
    let nt = inspect::build_tree(dst).map_err(bad)?;
    let oc = control(sr, &ot, p, c)?;
    let nc = control(dst, &nt, p, c)?;
    let (otab, olds) = groups(sr, oc)?;
    let (ntab, news) = groups(dst, nc)?;
    let mut result = sr[..otab + 1].to_vec();
    // Keep unknown table properties and zone descriptions. Only the per-row physical cell counts change.
    let lengths = 18..18 + 2 * usize::from(old.row_count);
    let counts = dst[ntab].payload.get(lengths.clone()).ok_or_else(|| bad("invalid table row counts"))?;
    result[otab].payload.get_mut(lengths).ok_or_else(|| bad("short original table record"))?.copy_from_slice(counts);
    let old_index: BTreeMap<_, _> = old.cells.iter().enumerate().map(|(i, v)| ((v.row, v.col), i)).collect();
    let mut cell_ids = BTreeMap::new();
    let mut para_ids = BTreeMap::new();
    for (ni, cell) in new.cells.iter().enumerate() {
        let pos = (cell.row, cell.col);
        let generated = news.get(&pos).ok_or_else(|| bad("missing generated cell"))?;
        let previous = olds.get(&pos);
        let mut header = previous.map_or_else(|| dst[generated.header.index].clone(), |v| sr[v.header.index].clone());
        let g = &dst[generated.header.index].payload;
        if header.payload.len() < 24
            || g.len() < 24
            || !generated.header.children.is_empty()
            || previous.is_some_and(|v| !v.header.children.is_empty())
        {
            return Err(bad("unsupported cell header"));
        }
        header.payload[0..2].copy_from_slice(&g[0..2]);
        header.payload[8..24].copy_from_slice(&g[8..24]);
        // The first four bytes of the optional cell extension may mirror the cell width.
        if header.payload.len() >= 38
            && g.len() >= 38
            && previous.is_some_and(|v| sr[v.header.index].payload[16..20] == sr[v.header.index].payload[34..38])
        {
            header.payload[34..38].copy_from_slice(&g[16..20]);
        }
        result.push(header);
        let mut owners = vec![];
        if let Some(i) = old_index.get(&pos) {
            cell_ids.insert(*i, ni);
            owners.push(*i);
        }
        if merge.is_some() && pos == (r, k) {
            for (i, v) in old.cells.iter().enumerate() {
                if i != anchor
                    && (r..er).contains(&v.row)
                    && (k..ec).contains(&v.col)
                    && !matches!(v.paragraphs.as_slice(),[p] if p.text.is_empty()&&p.controls.is_empty())
                {
                    owners.push(i);
                }
            }
        }
        let mut source_paras = Vec::new();
        for oi in owners {
            let v = &old.cells[oi];
            for (j, para) in olds[&(v.row, v.col)].paras.iter().enumerate() {
                para_ids.insert((oi, j), (ni, source_paras.len()));
                source_paras.push(*para);
            }
        }
        if previous.is_some() && source_paras.len() != generated.paras.len() {
            return Err(bad("merge would lose a cell paragraph"));
        }
        for (i, gp) in generated.paras.iter().enumerate() {
            if let Some(sp) = source_paras.get(i) {
                let mut h = sr[sp.index].clone();
                let gh = &dst[gp.index].payload;
                if h.payload.len() < 18 || gh.len() < 18 {
                    return Err(bad("short paragraph header"));
                }
                h.payload[3] = (h.payload[3] & 127) | (gh[3] & 128);
                h.payload[16..18].copy_from_slice(&gh[16..18]);
                result.push(h);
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
            } else {
                result.extend_from_slice(&dst[gp.index..end(gp)]);
            }
        }
    }
    result.extend_from_slice(&sr[end(oc)..]);
    let mut cfb = cfb::CompoundFile::open(Cursor::new(source))?;
    let section = encode(&result, original.header.compressed())?;
    cfb.create_stream(&path)?.write_all(&section)?;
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
    let parsed = inspect::open(&bytes).map_err(bad)?;
    let existing_problems = inspect::section_consistency(sr);
    if let Some(problem) =
        inspect::section_consistency(&parsed.records[&path]).into_iter().find(|p| !existing_problems.contains(p))
    {
        return Err(bad(problem));
    }
    let actual = view::inspect_view(&parsed).map_err(bad)?;
    if let Some(diff) = view::first_difference(&view::rhwp_view(core.document()), &actual) {
        return Err(bad(diff));
    }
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
