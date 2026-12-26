//! Like table edits, these edits replace specific records in the verified native file.
//! Offsets belong to PARA_TEXT (UTF-16 words, including eight words per control).
use super::*;
use inspect::{Hwp5, RecNode, Record, TAG_CTRL_HEADER, TAG_PARA_HEADER};
use std::io::{Cursor, Write};

mod borders;
mod inline;
mod section;
mod shapes;
mod stories;

fn bad(reason: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::UnsafeRoundtrip, reason.into())
}

pub(super) fn handles(op: &Operation, body: &FlowDocument) -> bool {
    match op {
        Operation::ReplaceText { range, .. } => range.paragraph_id.starts_with("hwp-note:"),
        Operation::SetGeometry { .. }
        | Operation::InsertSectionBreak { .. }
        | Operation::InsertShape { .. }
        | Operation::InsertTextBox { .. }
        | Operation::InsertBookmark { .. }
        | Operation::InsertHyperlink { .. }
        | Operation::SetBordersShading { .. }
        | Operation::SetStoryText { .. }
        | Operation::InsertFootnote { .. }
        | Operation::InsertEndnote { .. } => true,
        Operation::SetPageSetup { section_id, setup } => {
            body.sections.iter().any(|s| s.id == *section_id && s.setup.columns != setup.columns)
        }
        _ => false,
    }
}

pub(super) fn apply(engine: &HwpEngine, a: &Artifact, op: &Operation, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
    let base;
    let mut input = a;
    if let Operation::SetPageSetup { section_id, setup } = op {
        let current = &flow(a)?.sections.iter().find(|s| s.id == *section_id).ok_or_else(|| bad("section missing"))?.setup;
        let page = PageSetup { columns: current.columns.clone(), ..setup.clone() };
        if json!(page) != json!(current) {
            base = engine.prepare_change(a, &[Operation::SetPageSetup { section_id: section_id.clone(), setup: page }], ctx)?;
            input = &base.artifact;
        }
    }
    let source = engine.encode_native(input, ctx)?;
    if source.diagnostics.iter().any(|d| d.blocking) {
        return Err(unsafe_roundtrip(source.diagnostics));
    }
    let mut file = inspect::open(&source.bytes).map_err(bad)?;
    if file.section_paths().iter().any(|p| p.starts_with("/ViewText/")) {
        return Err(bad("Direct record edits cannot update tracked HWP sections"));
    }
    let body = flow(input)?;
    let native = input.native.as_ref().ok_or_else(|| bad("missing HWP source"))?;
    let mut ids = IdMap::from_mappings(&native.mappings)?;
    let state = state_of(input)?;
    engine.check_editable(&state, &ids, op, None)?;
    let mut work = Work { file: &mut file, ids: &mut ids, state: &state, changed: BTreeSet::new(), body };
    let targets = match op {
        Operation::InsertSectionBreak { section_id, index } => {
            work.split_section(section_id, *index as usize, &source.bytes)?;
            vec![section_id.clone()]
        }
        Operation::ReplaceText { range, text } => {
            work.replace_note(range, text)?;
            vec![range.paragraph_id.clone()]
        }
        Operation::SetGeometry { node_id, bounds } => {
            let loc = work.ids.loc(node_id).filter(|l| l.kind == LocKind::Image)
                .ok_or_else(|| DltError::unsupported("HWP geometry edits require a picture"))?;
            let &[s, p, c] = loc.path.as_slice() else {
                return Err(DltError::unsupported("only body pictures can be resized"));
            };
            let bin_id = edit::resize_picture(work.section(s, p)?, p, c, bounds)?;
            work.file.bin_data_payload(bin_id).map_err(DltError::unsupported)?;
            vec![node_id.clone()]
        }
        Operation::InsertShape { .. } | Operation::InsertTextBox { .. } => vec![work.drawing(op)?],
        Operation::InsertHyperlink { range, .. } | Operation::InsertBookmark { range, .. } => {
            work.field(range, op)?;
            vec![range.paragraph_id.clone()]
        }
        Operation::InsertFootnote { paragraph_id, offset, text } | Operation::InsertEndnote { paragraph_id, offset, text } => {
            work.note(paragraph_id, *offset, text, matches!(op, Operation::InsertFootnote { .. }))?;
            vec![paragraph_id.clone()]
        }
        Operation::SetStoryText { .. } => vec![work.story(op, || engine.layout(input, ctx))?],
        Operation::SetBordersShading { paragraph_ids, range, borders, border_mode, shading } => {
            if range.is_some() {
                return Err(DltError::unsupported("HWP borders apply to paragraphs or cells"));
            }
            borders::apply(&mut work, paragraph_ids, borders.as_deref(), *border_mode, shading.as_deref())?;
            paragraph_ids.clone()
        }
        Operation::SetPageSetup { section_id, setup } => {
            let s = body.sections.iter().position(|s| s.id == *section_id).ok_or_else(|| bad("missing section"))?;
            work.columns(s, &setup.columns)?;
            vec![section_id.clone()]
        }
        _ => return Err(DltError::unsupported("unknown HWP record edit")),
    };
    let mut cfb = cfb::CompoundFile::open(Cursor::new(source.bytes))?;
    for path in &work.changed {
        let records = &work.file.records[path];
        let errors = if path == "/DocInfo" { work.file.doc_info_consistency() } else { inspect::section_consistency(records) };
        if let Some(problem) = errors.first() {
            return Err(bad(problem));
        }
        cfb.create_stream(path)?.write_all(&table_edit::encode(records, work.file.header.compressed())?)?;
    }
    cfb.flush()?;
    let bytes = cfb.into_inner().into_inner();
    let out = inspect::open(&bytes).map_err(bad)?;
    out.strict_cfb.as_ref().map_err(bad)?;
    guard::check_record_edit(work.file, &out)?;
    let core = edit::open_core(&bytes)?;
    let independent = view::inspect_view(&out).map_err(bad)?;
    let edited = view::rhwp_view(core.document());
    if let Some(diff) = view::difference_where(&edited, &independent, |s, p| !state.protected_paragraphs.contains(&format!("{s}.{p}"))) {
        return Err(bad(diff));
    }
    table_edit::finish_records(engine, input, targets, ids, (bytes, &core, &out), ctx)
}

struct Work<'a> {
    file: &'a mut Hwp5,
    ids: &'a mut IdMap,
    state: &'a HwpState,
    changed: BTreeSet<String>,
    body: &'a FlowDocument,
}

fn records(control: &Control, level: u16) -> Vec<Record> {
    let mut out = vec![];
    rhwp::serializer::control::serialize_control(control, level, None, &mut out);
    out.into_iter().map(|r| Record { tag: r.tag_id, level: r.level, payload: r.data }).collect()
}

impl Work<'_> {
    fn section(&mut self, s: usize, p: usize) -> DltResult<&mut Vec<Record>> {
        if self.state.protected_paragraphs.contains(&format!("{s}.{p}")) {
            return Err(DltError::unsupported("HWP parsers disagree on this paragraph"));
        }
        let path = format!("/BodyText/Section{s}");
        self.changed.insert(path.clone());
        self.file.records.get_mut(&path).ok_or_else(|| bad("missing HWP section"))
    }

    fn info(&mut self) -> DltResult<&mut Vec<Record>> {
        self.changed.insert("/DocInfo".into());
        self.file.records.get_mut("/DocInfo").ok_or_else(|| bad("missing DocInfo"))
    }

    fn columns(&mut self, s: usize, columns: &Columns) -> DltResult<()> {
        let page = &self.body.sections[s].setup;
        let width = page.size.width - page.margin_left - page.margin_right;
        let ctrl = Control::ColumnDef(columns::definition(columns, width)?);
        let rs = self.section(s, 0)?;
        let tree = inspect::build_tree(rs).map_err(bad)?;
        let first = tree.first().ok_or_else(|| bad("empty section"))?;
        let mut new = records(&ctrl, 1);
        if let Some(node) =
            first.children.iter().rev().find(|n| rs[n.index].tag == TAG_CTRL_HEADER && rs[n.index].payload.starts_with(b"dloc"))
        {
            let old = &rs[node.index].payload;
            let data = &mut new[0].payload;
            if old.len() < 6 {
                return Err(bad("short column definition"));
            }
            // Keep the zone type, direction and reserved bits.
            data[4] |= old[4] & 3;
            data[5] |= old[5] & 0xec;
            rs[node.index] = new.remove(0);
        } else {
            self.insert(&[s, 0], 0, 2, new, None)?;
        }
        Ok(())
    }
}

// ID_MAPPINGS counts records of each type. Border fills are one-based, shape IDs zero-based.
fn intern(info: &mut Vec<Record>, tag: u16, payload: Vec<u8>) -> DltResult<u16> {
    let (slot, base) = match tag {
        inspect::TAG_BORDER_FILL => (8, 1),
        inspect::TAG_CHAR_SHAPE => (9, 0),
        inspect::TAG_PARA_SHAPE => (13, 0),
        _ => return Err(bad("invalid shape kind")),
    };
    let mut count = 0;
    let mut after = None;
    for (i, r) in info.iter().enumerate().filter(|(_, r)| r.tag == tag) {
        if r.payload == payload {
            return u16::try_from(count + base).map_err(|_| bad("shape ID overflow"));
        }
        after = Some(i + 1);
        count += 1;
    }
    let id = u16::try_from(count + base).map_err(|_| bad("shape ID overflow"))?;
    let map = info
        .iter_mut()
        .find(|r| r.tag == inspect::TAG_ID_MAPPINGS)
        .and_then(|r| r.payload.get_mut(slot * 4..slot * 4 + 4))
        .ok_or_else(|| bad("short ID_MAPPINGS"))?;
    map.copy_from_slice(&(count + 1u32).to_le_bytes());
    let index = after.or_else(|| info.iter().position(|r| r.tag > tag)).ok_or_else(|| bad("missing DocInfo shape table"))?;
    info.insert(index, Record { tag, level: 1, payload });
    Ok(id)
}

fn paragraph(rs: &[Record], path: &[usize]) -> DltResult<RecNode> {
    let tree = inspect::build_tree(rs).map_err(bad)?;
    let host = tree.get(path[1]).filter(|n| rs[n.index].tag == TAG_PARA_HEADER).ok_or_else(|| bad("missing HWP paragraph"))?;
    match path {
        [_, _] => Ok(host.clone()),
        [_, _, c, cell, cp] => {
            let ctrl = table_edit::control(rs, &tree, path[1], *c)?;
            let mut cells = table_edit::groups(rs, ctrl)?.1.into_values().collect::<Vec<_>>();
            cells.sort_by_key(|cell| cell.header.index);
            cells.get(*cell).and_then(|g| g.paras.get(*cp)).map(|p| (*p).clone()).ok_or_else(|| bad("missing cell paragraph"))
        }
        _ => Err(DltError::unsupported("select a body paragraph or a top-level cell paragraph")),
    }
}

fn next_id(file: &Hwp5) -> DltResult<u32> {
    let mut used = BTreeSet::new();
    for r in file.records.values().flatten().filter(|r| r.tag == TAG_CTRL_HEADER && r.payload.len() >= 4) {
        let data = &r.payload;
        let offset = match &data[..4] {
            b"  nf" | b"  ne" => 16,
            b" osg" | b" lbt" => 36,
            id if id[3] == b'%' && data.len() >= 11 => 11 + 2 * usize::from(u16::from_le_bytes([data[9], data[10]])),
            _ => continue,
        };
        if let Some(bytes) = data.get(offset..offset + 4) {
            used.insert(u32::from_le_bytes(bytes.try_into().unwrap()));
        }
    }
    (0x4000_0001..=u32::MAX).find(|id| !used.contains(id)).ok_or_else(|| bad("no HWP control IDs left"))
}
