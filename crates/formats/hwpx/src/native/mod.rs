//! Edits that write XML the flow model does not hold: notes, headers and footers, links, bookmarks, text columns, drawing objects, and
//! the split, row height, alignment and borders of table cells.
//!
//! Such an edit is a package operation. The artifact is written and verified, the parts of the written package are patched, and the
//! document is read back; the patched package becomes the source of the artifact ([`apply`]). Only the bytes an edit names change.
//! After the patch every protected region and every block the edit does not name must read as before, or the edit is refused.
//!
//! A block id comes from the place of its element in the file, and a new source moves those places. The ids the artifact had are
//! kept in `aliases` (file id to artifact id) and given back to the blocks after every read ([`load`]).
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use designllm_contracts::{
    new_id, Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, ErrorCode, FlowBlock, FlowDocument, Id, OfficeEdit, Operation, PageSetup, StylePatch,
};
use designllm_package::Package;
use serde_json::json;

use crate::doc::{self, Loaded};
use crate::export::utf8_part;
use crate::ops::NativeLines;
use crate::package::{self, HEADER, PREVIEW_IMAGE, PREVIEW_TEXT};
use crate::section::{cache_keys, PBlock, PCell, PPara, PStory, PTable};
use crate::xmlx::Xml;
use crate::{body, diag, native, native_lines, native_source, verify, writer};

mod cells;
mod edits;
mod inline;
mod notes;
pub(crate) mod refs;
mod shapes;
mod sections;
#[cfg(test)]
mod tests;

use edits::{Edits, HeaderShapes};

/// The preserved key of the ids that blocks keep over a new source: file id to artifact id.
const ALIASES: &str = "block_aliases";

/// Whether `op` is written by this module for `document`; every other operation is a change of the flow model (`crate::ops`).
pub(crate) fn handles(document: &FlowDocument, op: &Operation) -> bool {
    match op {
        Operation::InsertSectionBreak { .. }
        | Operation::InsertFootnote { .. }
        | Operation::InsertEndnote { .. }
        | Operation::SetStoryText { .. }
        | Operation::InsertHyperlink { .. }
        | Operation::InsertBookmark { .. }
        | Operation::InsertShape { .. }
        | Operation::InsertTextBox { .. }
        | Operation::SetBordersShading { .. }
        | Operation::EditOfficeObject { edit: OfficeEdit::RowHeight { .. } | OfficeEdit::Split { into: Some(_), .. }, .. } => true,
        Operation::ReplaceText { range, .. } => notes::is_story(&range.paragraph_id),
        Operation::SetStyle { patch, .. } => patch.vertical_align.is_some(),
        Operation::SetPageSetup { section_id, setup } => {
            document.sections.iter().find(|s| s.id == *section_id).is_some_and(|s| {
                !refs::same_columns(&s.setup.columns, &setup.columns) || s.setup.hide_first_header != setup.hide_first_header
                    || s.setup.hide_first_footer != setup.hide_first_footer
            })
        }
        _ => false,
    }
}

/// The part of `op` that the flow model holds, which is applied before [`apply`]: the page of a page setup, and the look of a link.
pub(crate) fn flow_part(document: &FlowDocument, op: &Operation) -> DltResult<Vec<Operation>> {
    Ok(match op {
        Operation::SetPageSetup { section_id, setup } => {
            let current = &document.sections.iter().find(|s| s.id == *section_id).ok_or_else(|| not_found("section", section_id))?.setup;
            let page = PageSetup {
                columns: current.columns.clone(), hide_first_header: current.hide_first_header, hide_first_footer: current.hide_first_footer,
                ..setup.clone()
            };
            if json!(page) == json!(current) { Vec::new() } else { vec![Operation::SetPageSetup { section_id: section_id.clone(), setup: page }] }
        }
        Operation::InsertHyperlink { range, url, .. } if range.start < range.end => {
            refs::link_target(url)?;
            let patch = StylePatch { color: Some("#0000FF".into()), underline: Some(true), ..StylePatch::default() };
            vec![Operation::SetTextStyleRange { range: range.clone(), patch }]
        }
        _ => Vec::new(),
    })
}

/// The source of `artifact`, read with the ids the artifact has.
pub(crate) fn load(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<(Package, Loaded)> {
    let original = context.assets.read(&native(artifact)?.asset)?;
    let (package, mut loaded) = doc::load_bytes(&original, context.assets)?;
    rename(&mut loaded, &aliases(artifact)?);
    Ok((package, loaded))
}

/// The ids of `artifact` that differ from those of its source (see [`ALIASES`]).
pub(crate) fn aliases(artifact: &Artifact) -> DltResult<HashMap<String, String>> {
    match native(artifact)?.preserved.get(ALIASES) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| DltError::invalid(format!("invalid HWPX {ALIASES}: {e}"))),
        None => Ok(HashMap::new()),
    }
}

/// Gives the blocks and cells of `loaded` their ids in `aliases`.
pub(crate) fn rename(loaded: &mut Loaded, aliases: &HashMap<String, String>) {
    if aliases.is_empty() {
        return;
    }
    for section in &mut loaded.sections {
        if let Some(id) = aliases.get(&section.id) { section.id.clone_from(id); }
        rename_blocks(&mut section.blocks, aliases);
    }
    loaded.flow.sections = loaded.sections.iter().map(crate::section::flow_section).collect();
    loaded.aliases.clone_from(aliases);
}

/// Gives the paragraphs of a header, footer or note their ids in `aliases`, and its fields the ids of their runs.
pub(crate) fn rename_story(story: &mut PStory, aliases: &HashMap<String, String>) {
    if aliases.is_empty() {
        return;
    }
    rename_blocks(&mut story.blocks, aliases);
    let renamed = |id: String| match id.rsplit_once("#r").and_then(|(paragraph, run)| Some((aliases.get(paragraph)?, run))) {
        Some((paragraph, run)) => format!("{paragraph}#r{run}"),
        None => id,
    };
    story.fields = std::mem::take(&mut story.fields).into_iter().map(|(id, field)| (renamed(id), field)).collect();
}

fn rename_blocks(blocks: &mut [PBlock], aliases: &HashMap<String, String>) {
    fn set(id: &mut String, aliases: &HashMap<String, String>) {
        if let Some(alias) = aliases.get(id) {
            id.clone_from(alias);
        }
    }
    fn walk(blocks: &mut [PBlock], aliases: &HashMap<String, String>) {
        for block in blocks {
            let float = match block {
                PBlock::Para(p) => {
                    set(&mut p.id, aliases);
                    None
                }
                PBlock::Table(t) => {
                    set(&mut t.id, aliases);
                    for cell in t.rows.iter_mut().flatten() {
                        set(&mut cell.id, aliases);
                        walk(&mut cell.blocks, aliases);
                    }
                    t.float.as_mut()
                }
                PBlock::Image(i) => {
                    set(&mut i.id, aliases);
                    i.float.as_mut()
                }
                PBlock::Opaque(o) => {
                    set(&mut o.id, aliases);
                    None
                }
            };
            if let Some(float) = float {
                set(&mut float.host, aliases);
            }
        }
    }
    walk(blocks, aliases);
}

/// The cells a split makes: `rows` x `columns` in place of the cell at (`row`, `column`) of the table `table`.
struct SplitCells {
    table: Id,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

impl SplitCells {
    /// Where the cell at (`row`, `column`) of the new table was; None for a cell the split made.
    fn before(&self, (row, column): (usize, usize)) -> Option<(usize, usize)> {
        let inside = (self.row..self.row + self.rows).contains(&row) && (self.column..self.column + self.columns).contains(&column);
        if inside && (row, column) != (self.row, self.column) {
            return None;
        }
        let back = |at: usize, from: usize, lines: usize| if at >= from + lines { at + 1 - lines } else { at };
        Some((back(row, self.row, self.rows), back(column, self.column, self.columns)))
    }
}

/// File ids with document ids.
type Floats = Vec<(String, String)>;

/// Pairs the blocks of a file with those of the document they show, by position: file id to document id.
struct Pairs<'a> {
    split: Option<&'a SplitCells>,
    ids: HashMap<String, String>,
    /// The floating objects, which keep the id of the file: `crate::hidden` finds them by it.
    floats: Floats,
}

impl Pairs<'_> {
    fn blocks(&mut self, file: &[PBlock], document: &[FlowBlock]) -> Result<(), String> {
        if file.len() != document.len() {
            return Err(format!("{} blocks were read where {} are expected", file.len(), document.len()));
        }
        for (a, b) in file.iter().zip(document) {
            let to = designllm_flow::tree::block_id(b).to_string();
            match (a, b) {
                (PBlock::Table(t), FlowBlock::Table(d)) => self.table(t, d)?,
                (PBlock::Para(_), FlowBlock::Paragraph(_)) | (PBlock::Image(_), FlowBlock::Image(_)) | (PBlock::Opaque(_), FlowBlock::Opaque { .. }) => {}
                _ => return Err(format!("block {to} was read as another kind")),
            }
            if a.float().is_some() {
                self.floats.push((a.id().to_string(), to));
            } else {
                self.ids.insert(a.id().to_string(), to);
            }
        }
        Ok(())
    }

    fn table(&mut self, file: &PTable, document: &designllm_contracts::Table) -> Result<(), String> {
        let split = self.split.filter(|split| split.table == document.id);
        let spans: Vec<Vec<(u32, u32)>> = document.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
        let placed = crate::table_edit::place(&spans, document.column_widths.len()).map_err(|e| e.message)?;
        let mut cells: HashMap<(usize, usize), &designllm_contracts::TableCell> = HashMap::new();
        for (r, row) in document.rows.iter().enumerate() {
            cells.extend(row.iter().zip(&placed[r]).map(|(cell, at)| ((r, at.0), cell)));
        }
        for (r, row) in file.rows.iter().enumerate() {
            for cell in row {
                let at = (r, cell.col as usize);
                match split.map_or(Some(at), |split| split.before(at)) {
                    Some(before) => {
                        let old = cells.remove(&before).ok_or_else(|| format!("no cell was expected at row {}, column {}", at.0, at.1))?;
                        self.ids.insert(cell.id.clone(), old.id.clone());
                        self.blocks(&cell.blocks, &old.blocks)?;
                    }
                    None => {
                        self.ids.insert(cell.id.clone(), new_id());
                        self.ids.extend(cell.blocks.iter().map(|block| (block.id().to_string(), new_id())));
                    }
                }
            }
        }
        if cells.is_empty() { Ok(()) } else { Err(format!("{} cells of table {} are missing", cells.len(), document.id)) }
    }

    /// Reads the pairs of a whole document.
    fn of(loaded: &Loaded, document: &FlowDocument, split: Option<&SplitCells>) -> DltResult<(HashMap<String, String>, Floats)> {
        let mut pairs = Pairs { split, ids: HashMap::new(), floats: Vec::new() };
        if loaded.sections.len() != document.sections.len() {
            return Err(diag::unsupported("the sections of the document changed"));
        }
        for (section, wanted) in loaded.sections.iter().zip(&document.sections) {
            pairs.ids.insert(section.id.clone(), wanted.id.clone());
            pairs.blocks(&section.blocks, &wanted.blocks).map_err(|e| diag::unsupported(format!("the edited package does not read back as the document: {e}")))?;
        }
        // A floating object keeps the id of the file, so nothing else may have it.
        let taken: HashSet<String> = pairs.floats.iter().map(|(file, _)| file.clone()).collect();
        pairs.ids.values_mut().filter(|id| taken.contains(*id)).for_each(|id| *id = new_id());
        pairs.ids.retain(|file, id| file != id);
        Ok((pairs.ids, pairs.floats))
    }
}

/// The parts of a package under edit, and what the edit is allowed to change.
pub(crate) struct Work<'a> {
    loaded: &'a Loaded,
    sections: Vec<Xml<'a>>,
    header: Xml<'a>,
    section_edits: Vec<Edits>,
    shapes: HeaderShapes,
    /// The first changed top-level block of each changed section: the line caches from it on are dropped.
    first: BTreeMap<usize, usize>,
    /// Protected regions that the edit rewrites: section part and anchor.
    rewritten: HashSet<(String, String)>,
    /// Blocks whose model changes.
    loose: HashSet<Id>,
    split: Option<SplitCells>,
    changed: Vec<Id>,
    diagnostics: Vec<Diagnostic>,
    ids: HashSet<u64>,
    next: u64,
}

/// A paragraph under edit: its section, its top-level block and its element.
#[derive(Clone, Copy)]
struct Host<'a> {
    section: usize,
    block: usize,
    para: &'a PPara,
}

/// A table under edit.
#[derive(Clone, Copy)]
struct TableHost<'a> {
    section: usize,
    block: usize,
    table: &'a PTable,
}

impl<'a> Work<'a> {
    fn new(package: &'a Package, loaded: &'a Loaded) -> DltResult<Self> {
        let parse = |part: &str| -> DltResult<Xml<'a>> { Xml::parse(utf8_part(package, part)?).map_err(|e| diag::malformed(format!("{part}: {e}"))) };
        let sections = loaded.sections.iter().map(|s| parse(&s.part)).collect::<DltResult<Vec<_>>>()?;
        let header = parse(HEADER)?;
        let ids = sections
            .iter()
            .flat_map(|xml| xml.doc.descendants())
            .flat_map(|node| ["id", "instid", "instId", "fieldid"].map(|name| node.attribute(name)))
            .flatten()
            .filter_map(|value| value.parse().ok())
            .collect();
        Ok(Work {
            loaded,
            section_edits: sections.iter().map(|_| Edits::default()).collect(),
            shapes: HeaderShapes::new(&header),
            sections,
            header,
            first: BTreeMap::new(),
            rewritten: HashSet::new(),
            loose: HashSet::new(),
            split: None,
            changed: Vec::new(),
            diagnostics: Vec::new(),
            ids,
            next: 1_000_000_001,
        })
    }

    /// An `id` that no element of the sections has.
    fn fresh_id(&mut self) -> u64 {
        while !self.ids.insert(self.next) {
            self.next += 1;
        }
        self.next
    }

    /// An `id` that neither an element nor one of `taken` has, which it joins.
    fn next_id(&self, taken: &mut BTreeSet<u64>) -> u64 {
        let id = (self.next..).find(|id| !self.ids.contains(id) && !taken.contains(id)).unwrap_or(self.next);
        taken.insert(id);
        id
    }

    /// The element `node` of the section `section` changes, and with it the protected region that it is or lies in.
    fn rewrite(&mut self, section: usize, node: roxmltree::NodeId) {
        let xml = &self.sections[section];
        let part = &self.loaded.sections[section].part;
        let keys = xml.doc.get_node(node).into_iter().flat_map(|node| node.ancestors()).filter_map(|node| xml.key(node));
        self.rewritten.extend(keys.map(|key| (part.clone(), key.to_string())));
    }

    /// The block `block` of the section `section` changes, and with it the lines from it on.
    fn touch(&mut self, section: usize, block: usize) {
        let block = self.loaded.sections[section].changed_from(block);
        self.first.entry(section).and_modify(|first| *first = (*first).min(block)).or_insert(block);
    }

    fn change(&mut self, id: &str) {
        if !self.changed.iter().any(|changed| changed == id) {
            self.changed.push(id.to_string());
        }
    }

    /// The body paragraph `id`, at the top level or in a table cell.
    fn paragraph(&self, id: &str) -> DltResult<Host<'a>> {
        let mut found = None;
        self.visit(&mut |section, block, inner| {
            if inner.id() == id {
                found = Some((section, block, inner));
            }
        });
        match found {
            Some((section, block, PBlock::Para(para))) if !para.page_break_carrier => Ok(Host { section, block, para }),
            Some(_) => Err(diag::unsupported(format!("{id} is not a paragraph of text"))),
            None => Err(not_found("paragraph", id)),
        }
    }

    fn table(&self, id: &str) -> DltResult<TableHost<'a>> {
        self.tables().into_iter().find(|host| host.table.id == id).ok_or_else(|| not_found("table", id))
    }

    /// The table that has the cell `id`, with the row and the cell.
    fn cell(&self, id: &str) -> Option<(TableHost<'a>, usize, &'a PCell)> {
        self.tables().into_iter().find_map(|host| {
            let (row, cell) = host.table.rows.iter().enumerate().find_map(|(r, row)| Some((r, row.iter().find(|c| c.id == id)?)))?;
            Some((host, row, cell))
        })
    }

    fn tables(&self) -> Vec<TableHost<'a>> {
        let mut out = Vec::new();
        self.visit(&mut |section, block, inner| {
            if let PBlock::Table(table) = inner {
                out.push(TableHost { section, block, table });
            }
        });
        out
    }

    /// Visits every block with its section and its top-level block.
    fn visit(&self, visit: &mut impl FnMut(usize, usize, &'a PBlock)) {
        let loaded = self.loaded;
        for (s, section) in loaded.sections.iter().enumerate() {
            for (b, block) in section.blocks.iter().enumerate() {
                crate::export::walk_blocks(std::slice::from_ref(block), &mut |inner| visit(s, b, inner));
            }
        }
    }

    /// The parts that the edit changed. The caches of the lines after a change go, in the later sections too, as pages move.
    fn finish(mut self) -> DltResult<Outcome> {
        let reshaped = self.shapes.changed();
        let mut downstream = false;
        for (index, section) in self.loaded.sections.iter().enumerate() {
            let from = if downstream { Some(0) } else { self.first.get(&index).copied() };
            let Some(from) = from else { continue };
            downstream = true;
            for block in section.blocks.iter().skip(from) {
                crate::export::walk_blocks(std::slice::from_ref(block), &mut |inner| {
                    if let PBlock::Opaque(o) = inner {
                        self.rewritten.insert((section.part.clone(), o.key.clone()));
                    }
                });
                for key in cache_keys(block) {
                    let Some(node) = self.sections[index].node(&key) else { continue };
                    self.section_edits[index].drop_unless_covered(self.sections[index].span(node));
                }
            }
        }
        let mut parts = Vec::new();
        if reshaped {
            parts.push((HEADER.to_string(), self.shapes.finish(&self.header)?));
        }
        for ((section, xml), edits) in self.loaded.sections.iter().zip(&self.sections).zip(self.section_edits) {
            if !edits.is_empty() {
                parts.push((section.part.clone(), edits.apply(xml)?));
            }
        }
        Ok(Outcome { parts, rewritten: self.rewritten, loose: self.loose, split: self.split, changed: self.changed, diagnostics: self.diagnostics })
    }
}

#[derive(Default)]
struct Outcome {
    parts: Vec<(String, Vec<u8>)>,
    rewritten: HashSet<(String, String)>,
    loose: HashSet<Id>,
    split: Option<SplitCells>,
    changed: Vec<Id>,
    diagnostics: Vec<Diagnostic>,
}

fn not_found(kind: &str, id: &str) -> DltError {
    let mut error = DltError::new(ErrorCode::NotFound, format!("{kind} {id} was not found in the document"));
    error.affected_ids = vec![id.to_string()];
    error
}

/// What an edit made: the artifact, the ids it changed and its notes for the user.
pub(crate) type Applied = (Artifact, Vec<Id>, Vec<Diagnostic>);

/// Applies one operation of [`handles`] to the written package of `artifact`.
pub(crate) fn apply(artifact: &Artifact, op: &Operation, context: &EngineContext<'_>) -> DltResult<Applied> {
    let (package, mut loaded) = written(artifact, context)?;
    if let Operation::InsertSectionBreak { section_id, index } = op {
        let outcome = sections::split(&package, &mut loaded, section_id, *index as usize)?;
        return rebase(artifact, package, &loaded, outcome, context);
    }
    let mut work = Work::new(&package, &loaded)?;
    let mut visibility = None;
    match op {
        Operation::ReplaceText { range, text } => notes::replace(&mut work, range, text)?,
        Operation::InsertFootnote { paragraph_id, offset, text } => refs::note(&mut work, paragraph_id, *offset, text, true)?,
        Operation::InsertEndnote { paragraph_id, offset, text } => refs::note(&mut work, paragraph_id, *offset, text, false)?,
        Operation::SetStoryText { section, kind, part, paragraph, text, .. } => {
            use designllm_contracts::{EngineAdapter, StoryKind, StoryPart};
            let hide = *paragraph == 0 && text.is_empty();
            if *kind == StoryKind::First {
                let section = loaded.sections.get(*section as usize).ok_or_else(|| not_found("section", &section.to_string()))?;
                let mut setup = section.setup.clone();
                match part {
                    StoryPart::Header => setup.hide_first_header = hide,
                    StoryPart::Footer => setup.hide_first_footer = hide,
                }
                refs::page_setup(&mut work, &section.id, &setup)?;
                visibility = Some((&section.id, setup.hide_first_header, setup.hide_first_footer));
            }
            if *kind != StoryKind::First || !hide {
                refs::story(&mut work, op, || crate::HwpxEngine.layout(artifact, context))?;
            }
        }
        Operation::InsertHyperlink { range, url, tooltip } => refs::link(&mut work, range, url, tooltip.as_deref())?,
        Operation::InsertBookmark { range, name } => refs::bookmark(&mut work, range, name)?,
        Operation::SetPageSetup { section_id, setup } => {
            refs::page_setup(&mut work, section_id, setup)?;
            visibility = Some((section_id, setup.hide_first_header, setup.hide_first_footer));
        }
        Operation::InsertShape { .. } | Operation::InsertTextBox { .. } => shapes::insert(&mut work, op)?,
        Operation::SetStyle { node_ids, patch } => cells::align(&mut work, node_ids, patch)?,
        Operation::EditOfficeObject { object_id, edit } => match edit {
            OfficeEdit::RowHeight { row, height } => cells::row_height(&mut work, object_id, *row as usize, *height)?,
            OfficeEdit::Split { row, column, into: Some(into) } => cells::split(&mut work, object_id, (*row as usize, *column as usize), *into)?,
            _ => return Err(diag::unsupported("this table edit is not a package operation")),
        },
        Operation::SetBordersShading { paragraph_ids, range, borders, border_mode, shading } => {
            if range.is_some() {
                return Err(diag::unsupported("borders and shading go on whole paragraphs and table cells in HWPX: give paragraph_ids"));
            }
            cells::borders(&mut work, paragraph_ids, borders.as_deref(), *border_mode, shading.as_deref())?
        }
        other => return Err(DltError::invalid(format!("{} is not a package operation", other.name()))),
    }
    let outcome = work.finish()?;
    // Compare the reparsed section with the requested visibility as part of check_kept.
    if let Some((section_id, header, footer)) = visibility {
        let expected = &mut loaded.flow.sections.iter_mut().find(|s| s.id == *section_id).ok_or_else(|| not_found("section", section_id))?.setup;
        expected.hide_first_header = header;
        expected.hide_first_footer = footer;
    }
    rebase(artifact, package, &loaded, outcome, context)
}

impl crate::HwpxEngine {
    /// HWPX break settings absent from ParagraphFormat. None preserves the current setting.
    pub fn set_paragraph_pagination(
        &self, artifact: &Artifact, ids: &[Id], keep_with_next: Option<bool>, widow_control: Option<bool>, context: &EngineContext<'_>,
    ) -> DltResult<designllm_contracts::PreparedChange> {
        use edits::Shape;
        use crate::{header::child_el, xmlx::NS_HH};

        if ids.is_empty() || (keep_with_next.is_none() && widow_control.is_none()) {
            return Err(DltError::invalid("choose paragraphs and at least one pagination setting"));
        }
        crate::guard::check_body(body(artifact)?)?;
        let (package, loaded) = written(artifact, context)?;
        let mut work = Work::new(&package, &loaded)?;
        for id in ids.iter().collect::<BTreeSet<_>>() {
            let host = work.paragraph(id)?;
            let raw = work.shapes.raw(Shape::Para, host.para.para_pr).ok_or_else(|| diag::malformed("missing paragraph shape"))?;
            let raw = work.shapes.reshape(raw, |xml, node, edits| {
                let brk = child_el(node, NS_HH, "breakSetting").ok_or_else(|| diag::unsupported("no hh:breakSetting in paragraph shape"))?;
                for (key, value) in [("keepWithNext", keep_with_next), ("widowOrphan", widow_control)] {
                    if let Some(on) = value { edits.attr(xml, brk, key, u8::from(on))?; }
                }
                Ok(())
            })?;
            let shape = work.shapes.intern(Shape::Para, &raw);
            let xml = &work.sections[host.section];
            let p = xml.node(&host.para.key).ok_or_else(|| diag::malformed("missing paragraph"))?;
            work.section_edits[host.section].attr(xml, p, "paraPrIDRef", shape)?;
            work.touch(host.section, host.block);
            work.change(id);
        }
        let outcome = work.finish()?;
        let (artifact, changed_ids, diagnostics) = rebase(artifact, package, &loaded, outcome, context)?;
        Ok(designllm_contracts::PreparedChange { artifact, changed_ids, diagnostics })
    }
}

/// The package that a save of `artifact` writes, read back with the ids of the artifact.
fn written(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<(Package, Loaded)> {
    let document = body(artifact)?;
    let lines = native_lines(artifact)?;
    let original = context.assets.read(&native(artifact)?.asset)?;
    let output = writer::encode(original.clone(), document, &lines, context.assets, &crate::figure::figure_targets(&artifact.figure_links))?;
    if output.bytes == original {
        return load(artifact, context);
    }
    let report = verify::verify(document, &lines, &original, &output.bytes, context.assets, &artifact.figure_links);
    if let Some(problem) = report.diagnostics.iter().find(|d| d.blocking) {
        let mut error = DltError::new(ErrorCode::IntegrityError, format!("the document cannot be written before the edit: {}", problem.message));
        error.diagnostics = report.diagnostics.clone();
        return Err(error);
    }
    let (source_package, source) = load(artifact, context)?;
    let settled = crate::floats::settled(&source.sections, document, &lines.hidden);
    let (package, mut loaded) = doc::load_bytes(&output.bytes, context.assets)?;
    let (mut names, _) = Pairs::of(&loaded, &settled, None)?;
    names.extend(renamed_notes(&notes::known(&source_package, &source)?, &package, &loaded)?);
    rename(&mut loaded, &names);
    Ok((package, loaded))
}

/// The ids that the notes of the file `loaded` have in the document whose notes are `before`, where they differ from the file's.
fn renamed_notes(before: &[Vec<notes::Known>], package: &Package, loaded: &Loaded) -> DltResult<Vec<(String, String)>> {
    Ok(notes::pairs(before, &notes::known(package, loaded)?).into_iter().filter(|(file, id)| file != id).collect())
}

/// Puts the parts of `outcome` into `package`, reads it back, and makes it the source of the artifact.
fn rebase(artifact: &Artifact, mut package: Package, before: &Loaded, outcome: Outcome, context: &EngineContext<'_>) -> DltResult<Applied> {
    let mut notes = notes::known(&package, before)?;
    for (name, bytes) in &outcome.parts {
        package.set_part(name, bytes.clone())?;
    }
    let mut after = doc::load_package(&package, context.assets)?;
    let (mut names, floats) = Pairs::of(&after, &before.flow, outcome.split.as_ref())?;
    if let Some(i) = before.sections.iter().zip(&before.flow.sections).position(|(old, new)| old.blocks.len() != new.blocks.len())
        .filter(|_| after.sections.len() == before.sections.len() + 1) {
        // A section break partitions the original stories in document order.
        let count = notes::known(&package, &after)?[i].len();
        if count > notes[i].len() { return Err(diag::unsupported("a section break would duplicate a story")); }
        let moved = notes[i].split_off(count);
        notes.insert(i + 1, moved);
    }
    names.extend(renamed_notes(&notes, &package, &after)?);
    rename(&mut after, &names);
    check_kept(before, &after, &outcome)?;

    if package.has_part(PREVIEW_TEXT) {
        let carriers = writer::folded_carriers(&after.sections, &after.flow, &NativeLines::new());
        package.set_part(PREVIEW_TEXT, writer::preview_text(&after.flow, &carriers).into_bytes())?;
    }
    if package.has_part(PREVIEW_IMAGE) {
        let named = after.manifest.items.iter().any(|item| item.href == PREVIEW_IMAGE) || utf8_part(&package, package::CONTAINER)?.contains(PREVIEW_IMAGE);
        if named {
            return Err(diag::unsupported("PrvImage.png is referenced by the package and cannot be removed safely"));
        }
        package.remove_part(PREVIEW_IMAGE)?;
    }
    let bytes = package.encode()?;
    let (_, mut after) = doc::load_bytes(&bytes, context.assets)?;
    rename(&mut after, &names);

    let mut source = native_source(context.assets.put(&bytes, package::MIMETYPE)?, &after);
    if !names.is_empty() {
        source.preserved.insert(ALIASES.into(), json!(names.into_iter().collect::<BTreeMap<_, _>>()));
    }
    // A floating picture can have a new id: the figure it shows stays linked.
    let mut next = artifact.with_content(ArtifactBody::Flow(after.flow), Some(source), artifact.figure_links.clone());
    for link in &mut next.figure_links {
        if let Some((now, _)) = floats.iter().find(|(_, was)| *was == link.target_node_id) {
            link.target_node_id.clone_from(now);
        }
    }
    Ok((next, outcome.changed, outcome.diagnostics))
}

/// Refuses a result that lost or changed something the edit does not name.
fn check_kept(before: &Loaded, after: &Loaded, outcome: &Outcome) -> DltResult<()> {
    let refuse = |what: String| Err(DltError::new(ErrorCode::IntegrityError, format!("the edit would change other content: {what}")));
    let mut kept: HashMap<(&str, &str), usize> = HashMap::new();
    for region in &after.regions {
        *kept.entry((&region.part, &region.sha256)).or_default() += 1;
    }
    for region in &before.regions {
        if outcome.rewritten.contains(&(region.part.clone(), region.anchor.clone())) {
            continue;
        }
        match kept.get_mut(&(region.part.as_str(), region.sha256.as_str())) {
            Some(count) if *count > 0 => *count -= 1,
            _ => return refuse(format!("{} {}", region.part, region.anchor)),
        }
    }
    let plain = |document: &FlowDocument| {
        let mut document = document.clone();
        let mut text = String::new();
        for section in &mut document.sections {
            section.setup.columns = Default::default();
            hide(&mut section.blocks, &outcome.loose, &mut text);
        }
        (document, text)
    };
    let ((a, text_a), (b, text_b)) = (plain(&before.flow), plain(&after.flow));
    if let Some(path) = verify::flow_difference(&a, &b) {
        return refuse(path);
    }
    if text_a != text_b {
        return refuse("the text of the edited blocks".into());
    }
    Ok(())
}

/// Replaces the blocks `loose` with a mark, and collects their text without inline objects.
fn hide(blocks: &mut [FlowBlock], loose: &HashSet<Id>, text: &mut String) {
    fn collect(block: &FlowBlock, text: &mut String) {
        match block {
            FlowBlock::Paragraph(p) => p.runs.iter().filter(|run| !run.protected).for_each(|run| text.push_str(&run.text)),
            FlowBlock::Table(t) => t.rows.iter().flatten().flat_map(|cell| &cell.blocks).for_each(|block| collect(block, text)),
            _ => {}
        }
    }
    for block in blocks {
        if loose.contains(designllm_flow::tree::block_id(block)) {
            collect(block, text);
            *block = FlowBlock::Opaque { id: String::new(), label: "edited".into() };
        } else if let FlowBlock::Table(table) = block {
            table.rows.iter_mut().flatten().for_each(|cell| hide(&mut cell.blocks, loose, text));
        }
    }
}
