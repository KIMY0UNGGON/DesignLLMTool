//! Change preparation: support checks for operations, application through the shared flow model,
//! native-grid rounding with diagnostics, and checks of the candidate model.
//!
//! Operations are the shared `Operation` enum. HWPX supports a subset; every other operation is
//! refused with UNSUPPORTED_OPERATION rather than silently ignored.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use designllm_contracts::{
    new_id, AssetStore, Diagnostic, DltError, DltResult, ErrorCode, FigureLink, FlowBlock, FlowDocument, Operation,
    Paragraph, ParagraphFormat, Size, Style, StylePatch, Table, TextRun, EMU_PER_HWPUNIT, quantize,
};

use crate::diag;
use crate::doc::Loaded;
use crate::figure;
use crate::guard;
use crate::header::{align_is_supported, inherit, inherit_format, paragraph_font_size, NativeLine, PHeader, PStyle, DEFAULT_FONT_SIZE};
use crate::section::{project_metrics, PBlock, PPara};
use crate::table_edit;
use crate::text;
use crate::writer::normalized_runs;
use designllm_flow::character_spacing::RangeMetrics;
use designllm_flow::line_spacing::same_line_spacing;

/// Result of preparing a change: the candidate model, its figure links, and what changed.
pub struct Prepared {
    pub body: FlowDocument,
    pub changed_ids: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub figure_links: Vec<FigureLink>,
}

/// What a change reads besides the model and its operations.
pub struct ChangeInputs<'a> {
    pub assets: &'a dyn AssetStore,
    /// Figure links of the artifact before the change.
    pub figure_links: &'a [FigureLink],
    /// Paragraphs whose runs a rewrite would drop (see `section::locked_paragraph_ids`).
    pub locked_paragraphs: &'a HashSet<String>,
    /// Every block id of the source file, nested ones included (see `section::block_ids_of`). Blocks
    /// added in the session are not in it and may be removed by the operations that remove them.
    pub source_blocks: &'a HashSet<String>,
    /// Pictures and tables of the source that a change may remove (see `lib::removable_objects`).
    pub removable_objects: &'a HashSet<String>,
    pub loaded: &'a Loaded,
}

/// An explicit reset must override even a mixed-language shape whose projected scale was already None.
/// A fragment split from an existing run keeps its native source, including unmodelled attributes.
#[derive(Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct CharEdit {
    pub source: Option<u32>,
    #[serde(flatten)]
    pub metrics: RangeMetrics,
}

/// Only distinctions lost when projecting native shapes into the model are kept between prepare and save.
#[derive(Debug, Clone, Default)]
pub struct NativeLines {
    lines: BTreeMap<String, NativeLine>,
    pub(crate) chars: BTreeMap<String, CharEdit>,
    /// Paragraphs given the style they already had: their direct formatting is gone, also what the model does not hold.
    pub resets: BTreeSet<String>,
    /// Numbers and bullets that differ from the file's.
    pub lists: crate::lists::Lists,
    /// Where the hidden items of edited paragraphs stand in their text.
    pub hidden: crate::hidden::Places,
    /// The ids of the document that differ from those of its file (`crate::native::rename`).
    pub aliases: HashMap<String, String>,
}

impl NativeLines {
    pub fn new() -> Self {
        Self::default()
    }

    /// Restore uniform metrics missing from older snapshots, except explicit range resets.
    pub fn with_source_metrics<'a>(&self, doc: &'a FlowDocument, source: &Loaded) -> std::borrow::Cow<'a, FlowDocument> {
        use designllm_flow::tree::{for_each_paragraph, for_each_paragraph_mut};
        let mut target = std::borrow::Cow::Borrowed(doc);
        // A visibility change always replaces the native source. Older snapshots omit both flags.
        for (index, (current, original)) in doc.sections.iter().zip(&source.flow.sections).enumerate() {
            let (old, new) = (&current.setup, &original.setup);
            if (!old.hide_first_header && new.hide_first_header) || (!old.hide_first_footer && new.hide_first_footer) {
                let setup = &mut target.to_mut().sections[index].setup;
                setup.hide_first_header |= new.hide_first_header;
                setup.hide_first_footer |= new.hide_first_footer;
            }
        }
        if source.header.char_prs.iter().all(|cp| cp.shape == Default::default()) { return target; }
        let mut originals = HashMap::new();
        for_each_paragraph(&source.flow, |p| {
            if self.resets.contains(&p.id) { return; }
            for run in &p.runs {
                let s = &run.style;
                if s.char_scale_x_milli.is_some() || s.char_rel_size_percent.is_some() || s.char_offset_percent.is_some() {
                    originals.insert(run.id.as_str(), s);
                }
            }
        });
        let missing = |run: &TextRun| {
            let original = originals.get(run.id.as_str())?;
            let edit = self.chars.get(&run.id).map(|e| e.metrics).unwrap_or_default();
            let scale = original.char_scale_x_milli.filter(|_| run.style.char_scale_x_milli.is_none() && edit.ratio.is_none());
            let size = original.char_rel_size_percent.filter(|_| run.style.char_rel_size_percent.is_none() && edit.rel_size.is_none());
            let offset = original.char_offset_percent.filter(|_| run.style.char_offset_percent.is_none() && edit.offset.is_none());
            (scale.is_some() || size.is_some() || offset.is_some()).then_some((scale, size, offset))
        };
        let mut restore = false;
        for_each_paragraph(doc, |p| restore |= p.runs.iter().any(|run| missing(run).is_some()));
        if restore {
            for_each_paragraph_mut(target.to_mut(), |p| {
                for run in &mut p.runs {
                    if let Some((scale, size, offset)) = missing(run) {
                        run.style.char_scale_x_milli = scale.or(run.style.char_scale_x_milli);
                        run.style.char_rel_size_percent = size.or(run.style.char_rel_size_percent);
                        run.style.char_offset_percent = offset.or(run.style.char_offset_percent);
                    }
                }
            });
        }
        target
    }

    pub fn with(lines: BTreeMap<String, NativeLine>, resets: BTreeSet<String>, lists: crate::lists::Lists, hidden: crate::hidden::Places) -> Self {
        Self { lines, resets, lists, hidden, ..Self::default() }
    }
}

impl std::ops::Deref for NativeLines {
    type Target = BTreeMap<String, NativeLine>;
    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

impl std::ops::DerefMut for NativeLines {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.lines
    }
}

pub fn paragraph_line(p: &Paragraph, source: Option<(&ParagraphFormat, &NativeLine)>, lines: &NativeLines) -> Result<NativeLine, String> {
    if let Some(line) = lines.get(&p.id) {
        if line.approximated() && p.format.line_spacing_percent.is_none() {
            return Ok(line.clone());
        }
    } else if let Some((format, line)) = source {
        if same_line_spacing(&p.format, format) {
            return Ok(line.clone());
        }
    }
    NativeLine::from_format(&p.format)
}

/// A new object's insertion-time line is stored only when it differs from the document default.
pub(crate) fn new_host_line(id: &str, carrier: Option<&Paragraph>, header: &PHeader, lines: &NativeLines) -> DltResult<NativeLine> {
    if let Some(p) = carrier {
        return paragraph_line(p, None, lines).map_err(diag::unsupported);
    }
    lines.get(id).or_else(|| header.default_para().map(|p| &p.line))
        .map(NativeLine::inherited).ok_or_else(|| diag::malformed("header has no paragraph shape"))
}

struct LineContext<'a> {
    header: &'a PHeader,
    paragraphs: HashMap<&'a str, &'a PPara>,
    hosts: HashMap<&'a str, &'a NativeLine>,
    /// The floating tables and pictures: they stand in a paragraph, and have no line of their own.
    floats: HashSet<&'a str>,
    new_base_size: i64,
}

impl<'a> LineContext<'a> {
    fn new(loaded: &'a Loaded) -> Self {
        let header = &loaded.header;
        let mut context = Self {
            header,
            paragraphs: HashMap::new(),
            hosts: HashMap::new(),
            floats: crate::floats::ids(&loaded.sections),
            new_base_size: paragraph_font_size(&[], header.char_prs.first().map(|c| c.style.font_size)),
        };
        for section in &loaded.sections {
            context.collect(&section.blocks);
        }
        context
    }

    // A run moved by Enter or Backspace can no longer find its original charPr through its paragraph id.
    fn keep_shapes(&self, id: &str, lines: &mut NativeLines) {
        let Some(p) = self.paragraphs.get(id) else { return };
        for (index, &cp) in p.run_cps.iter().enumerate() {
            if self.header.char_pr(cp).is_some_and(|shape| shape.shape != Default::default() || shape.spacings != [0; 7] || shape.faces.is_some() || shape.use_kerning) {
                lines.chars.entry(crate::section::flow_run_id(id, index)).or_insert(CharEdit { source: Some(cp), ..Default::default() });
            }
        }
    }

    fn collect(&mut self, blocks: &'a [PBlock]) {
        let mut carrier_line = None;
        for block in blocks {
            if block.float().is_some() {
                if let PBlock::Table(t) = block {
                    t.rows.iter().flatten().for_each(|cell| self.collect(&cell.blocks));
                }
                continue;
            }
            let host = match block {
                PBlock::Para(p) => {
                    self.paragraphs.insert(&p.id, p);
                    carrier_line = self.header.para_pr(p.para_pr).map(|shape| &shape.line);
                    continue;
                }
                PBlock::Table(t) => {
                    for cell in t.rows.iter().flatten() {
                        self.collect(&cell.blocks);
                    }
                    t.host_shape.as_ref().map(|s| &s.line).or(carrier_line)
                }
                PBlock::Image(i) => i.host_shape.as_ref().map(|s| &s.line).or(carrier_line),
                PBlock::Opaque(o) => o.para_pr.and_then(|id| self.header.para_pr(id)).map(|s| &s.line),
            };
            if let Some(line) = host {
                self.hosts.insert(block.id(), line);
            }
            carrier_line = None;
        }
    }

    fn settle_paragraph(&self, p: &mut Paragraph, preceding: &NativeLine, new: bool, requested: bool,
                        lines: &mut NativeLines, diagnostics: &mut Vec<Diagnostic>) -> DltResult<NativeLine> {
        let source = self.paragraphs.get(p.id.as_str()).copied();
        let shape = source.and_then(|op| self.header.para_pr(op.para_pr).map(|s| (&op.format, s)));
        let inherit = new && !requested && p.format.line_spacing_percent.is_none() && p.format.line_spacing == 0;
        if new || requested {
            lines.remove(&p.id);
        }
        let line = if inherit {
            preceding.inherited()
        } else if requested {
            NativeLine::from_format(&p.format).map_err(diag::unsupported)?
        } else {
            paragraph_line(p, shape.map(|(f, s)| (f, &s.line)), lines).map_err(diag::unsupported)?
        };
        if inherit || line.kind == "PERCENT" || line.approximated() {
            let base = match source {
                Some(op) if self.header.restyle(op.style_ref.as_deref(), p.style_ref.as_deref(), lines.resets.contains(&p.id)).is_some() => {
                    let restyle = self.header.restyle(op.style_ref.as_deref(), p.style_ref.as_deref(), lines.resets.contains(&p.id)).expect("just checked");
                    crate::writer::restyled_base_size(op, restyle)?.unwrap_or(DEFAULT_FONT_SIZE)
                }
                Some(op) => op.orig_cps.first().and_then(|id| self.header.char_pr(*id)).map_or(DEFAULT_FONT_SIZE, |c| c.style.font_size),
                // A new empty paragraph's one run is its base shape, as the reader takes it (Enter at the end, record 412).
                None => match p.runs.as_slice() {
                    [run] if run.text.is_empty() => run.style.font_size,
                    _ => self.new_base_size,
                },
            };
            let size = paragraph_font_size(&p.runs, Some(base));
            p.format.line_spacing_percent = line.percent();
            p.format.line_spacing = line.pitch(size).0;
        }
        if inherit && line.approximated() {
            diagnostics.push(diag::info(diag::LINE_SPACING_APPROXIMATED, "Inherited line spacing has an approximate model pitch", Some(p.id.clone())));
        }
        if line.approximated() || requested {
            // Keep the native choice only when comparing model formats would lose it on the next save.
            let remember = if line.approximated() {
                source.is_none_or(|op| p.format.line_spacing != op.format.line_spacing)
            } else {
                shape.is_some_and(|(old, s)| same_line_spacing(old, &p.format) && (s.line != line || !s.uniform_line))
            };
            if remember {
                lines.insert(p.id.clone(), line.clone());
            } else {
                lines.remove(&p.id);
            }
        }
        Ok(line)
    }

    fn settle(&self, blocks: &mut [FlowBlock], mut preceding: NativeLine, top_level: bool, original: &HashSet<String>,
              explicit: &HashSet<&str>, lines: &mut NativeLines, diagnostics: &mut Vec<Diagnostic>) -> DltResult<()> {
        let mut carrier = false;
        for block in blocks {
            let id = block_id(block);
            let new = !original.contains(id);
            if let FlowBlock::Paragraph(p) = block {
                let requested = explicit.contains(p.id.as_str());
                preceding = self.settle_paragraph(p, &preceding, new, requested, lines, diagnostics)?;
                carrier = top_level && !self.paragraphs.contains_key(p.id.as_str()) && p.format.page_break_before && p.runs.is_empty();
                continue;
            }
            if let FlowBlock::Table(t) = block {
                for cell in t.rows.iter_mut().flatten() {
                    self.settle(&mut cell.blocks, preceding.clone(), false, original, explicit, lines, diagnostics)?;
                }
            }
            let id = block_id(block);
            if self.floats.contains(id) {
                continue;
            }
            if let Some(host) = self.hosts.get(id) {
                preceding = (*host).clone();
            } else if matches!(block, FlowBlock::Table(_) | FlowBlock::Image(_)) {
                let default = &self.header.default_para().ok_or_else(|| diag::malformed("header has no paragraph shape"))?.line;
                if !new && !carrier {
                    preceding = lines.get(id).unwrap_or(default).clone();
                }
                preceding = preceding.inherited();
                if &preceding == default {
                    lines.remove(id);
                } else {
                    lines.insert(id.to_string(), preceding.clone());
                }
            }
            carrier = false;
        }
        Ok(())
    }
}

fn settle_line_spacing(doc: &mut FlowDocument, original: &HashSet<String>, context: &LineContext<'_>, operations: &[Operation],
                       lines: &mut NativeLines, diagnostics: &mut Vec<Diagnostic>) -> DltResult<()> {
    let explicit = operations.iter().filter_map(|op| match op {
        Operation::SetParagraphFormat { paragraph_id, .. } => Some(paragraph_id.as_str()),
        _ => None,
    }).collect();
    let default = context.header.default_para().ok_or_else(|| diag::malformed("header has no paragraph shape"))?;
    for section in &mut doc.sections {
        context.settle(&mut section.blocks, default.line.clone(), true, original, &explicit, lines, diagnostics)?;
    }
    Ok(())
}

const SUPPORTED_IMAGE_MIMES: &[&str] = &["image/png", "image/bmp", "image/jpeg", "image/jpg", "image/gif"];

fn unsupported_op(op: &Operation) -> DltError {
    let name = op.name();
    let node_id = match op {
        Operation::ReplaceImageAsset { node_id, .. } | Operation::SetCanvasImageCrop { node_id, .. } => Some(node_id),
        Operation::SetCanvasBoardMemos { page_id, .. } => Some(page_id),
        Operation::SetCanvasPageGuides { page_id, .. } => Some(page_id),
        Operation::SetCanvasPageSections { sections, expected } => sections.first().or(expected.first()).map(|section| &section.start_page_id),
        _ => None,
    };
    let mut error = diag::unsupported(format!("operation {name} is not supported for HWPX documents"));
    if let Some(node_id) = node_id {
        error.affected_ids.push(node_id.clone());
    }
    error
}

/// Style fields that a run cannot store in HWPX (fill, stroke, and paragraph-only alignment).
fn check_patch(patch: &StylePatch) -> DltResult<()> {
    if patch.fill.is_some() || patch.stroke.is_some() || patch.stroke_width.is_some() {
        return Err(diag::unsupported("fill and stroke styles cannot be stored in HWPX text"));
    }
    if patch.align.is_some() {
        return Err(diag::unsupported("text alignment is a paragraph format in HWPX; use set_paragraph_format"));
    }
    Ok(())
}

pub(crate) fn visit_blocks<'a>(blocks: &'a [FlowBlock], f: &mut dyn FnMut(&'a FlowBlock)) {
    for block in blocks {
        f(block);
        if let FlowBlock::Table(t) = block {
            for cell in t.rows.iter().flatten() {
                visit_blocks(&cell.blocks, f);
            }
        }
    }
}

pub(crate) fn all_blocks(doc: &FlowDocument) -> Vec<&FlowBlock> {
    let mut out = Vec::new();
    for section in &doc.sections {
        visit_blocks(&section.blocks, &mut |b| out.push(b));
    }
    out
}

fn find_paragraph<'a>(doc: &'a FlowDocument, id: &str) -> Option<&'a Paragraph> {
    all_blocks(doc).into_iter().find_map(|b| match b {
        FlowBlock::Paragraph(p) if p.id == id => Some(p),
        _ => None,
    })
}

fn find_table<'a>(doc: &'a FlowDocument, id: &str) -> Option<&'a Table> {
    all_blocks(doc).into_iter().find_map(|b| match b {
        FlowBlock::Table(t) if t.id == id => Some(t),
        _ => None,
    })
}

fn block_ids(doc: &FlowDocument) -> HashSet<String> {
    let mut ids = HashSet::new();
    for section in &doc.sections {
        ids.insert(section.id.clone());
        for block in all_blocks_of(&section.blocks) {
            ids.insert(block_id(block).to_string());
        }
    }
    ids
}

fn all_blocks_of(blocks: &[FlowBlock]) -> Vec<&FlowBlock> {
    let mut out = Vec::new();
    visit_blocks(blocks, &mut |b| out.push(b));
    out
}

fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(n) => &n.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// Table grid of a new table: a cell must start on every row and every column. Hangul does not open an HWPX with a row
/// that has no cell of its own (docs/office/hangul-table-model.md).
fn check_grid(table: &Table) -> DltResult<()> {
    let cols = table.column_widths.len();
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut starts = vec![false; cols];
    for (r, row) in table.rows.iter().enumerate() {
        while occupied.len() <= r {
            occupied.push(vec![false; cols]);
        }
        let mut c = 0usize;
        for cell in row {
            while c < cols && occupied[r][c] {
                c += 1;
            }
            let cs = cell.column_span.max(1) as usize;
            let rs = cell.row_span.max(1) as usize;
            if c + cs > cols {
                return Err(diag::unsupported("a table cell spans beyond the table columns"));
            }
            for rr in r..r + rs {
                while occupied.len() <= rr {
                    occupied.push(vec![false; cols]);
                }
                for cc in c..c + cs {
                    occupied[rr][cc] = true;
                }
            }
            starts[c] = true;
            c += cs;
        }
    }
    if cols == 0 || starts.contains(&false) || table.rows.iter().any(Vec::is_empty) {
        return Err(diag::unsupported("each table row and column needs a cell that starts on it"));
    }
    Ok(())
}

/// Paragraph that contains a run or paragraph id.
fn paragraph_of_node<'a>(doc: &'a FlowDocument, id: &str) -> Option<&'a Paragraph> {
    all_blocks(doc).into_iter().find_map(|b| match b {
        FlowBlock::Paragraph(p) if p.id == id || p.runs.iter().any(|r| r.id == id) => Some(p),
        _ => None,
    })
}

/// Pre-checks against the current model and the assets, before the flow model is changed.
fn precheck(body: &FlowDocument, operations: &[Operation], floats: &HashSet<&str>, assets: &dyn AssetStore) -> DltResult<()> {
    for op in operations {
        match op {
            Operation::ReplaceText { range, text } => {
                let para = find_paragraph(body, &range.paragraph_id)
                    .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {} not found", range.paragraph_id)))?;
                if text.contains('\t') || text.contains('\n') {
                    return Err(diag::unsupported("tab and line-break characters cannot be inserted as text in HWPX"));
                }
                if text::overlaps_atom(&para.runs, range.start, range.end) {
                    return Err(diag::error(ErrorCode::UnsupportedOperation, diag::PROTECTED_ATOM, "the range covers a protected inline object"));
                }
                if range.end > text::total_graphemes(&para.runs) || range.start > range.end {
                    return Err(DltError::invalid("text range is outside the paragraph"));
                }
            }
            Operation::SetText { node_id, text } => {
                let para = paragraph_of_node(body, node_id)
                    .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph or run {node_id} not found")))?;
                if para.runs.iter().any(|r| r.protected) {
                    return Err(diag::error(ErrorCode::UnsupportedOperation, diag::PROTECTED_ATOM, "set_text would remove protected inline objects"));
                }
                if text.contains('\t') || text.contains('\n') {
                    return Err(diag::unsupported("tab and line-break characters cannot be inserted as text in HWPX"));
                }
            }
            Operation::SetStyle { patch, .. } | Operation::SetTextStyleRange { patch, .. } => check_patch(patch)?,
            Operation::SetNamedStyle { patch, clear_overrides, .. } => {
                if *clear_overrides {
                    return Err(diag::unsupported("clear_overrides is not supported for HWPX named styles"));
                }
                check_patch(patch)?;
            }
            Operation::SetParagraphFormat { paragraph_id, format } => {
                find_paragraph(body, paragraph_id)
                    .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {paragraph_id} not found")))?;
                if !align_is_supported(&format.align) {
                    return Err(diag::unsupported(format!("alignment {} is not supported by HWPX", format.align)));
                }
            }
            // The rest is checked against the file by `apply_style`.
            Operation::SetParagraphStyle { paragraph_id, .. } => {
                find_paragraph(body, paragraph_id)
                    .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {paragraph_id} not found")))?;
            }
            // Checked and applied by `lists::Editor`.
            Operation::JoinList { .. } => {}
            Operation::ListIndent { step, .. } => {
                if !matches!(step, 1 | -1) {
                    return Err(DltError::invalid("list_indent step must be 1 or -1"));
                }
            }
            Operation::SetGeometry { node_id, bounds } => {
                let is_picture = all_blocks(body).into_iter().any(|b| matches!(b, FlowBlock::Image(n) if n.id == *node_id));
                if !is_picture {
                    return Err(diag::unsupported("set_geometry is supported for pictures only in HWPX"));
                }
                if bounds.x != 0 || bounds.y != 0 {
                    return Err(diag::unsupported("picture position is not stored for inline pictures in HWPX"));
                }
            }
            Operation::SetPageSetup { section_id, .. } => {
                if !body.sections.iter().any(|s| &s.id == section_id) {
                    return Err(DltError::new(ErrorCode::NotFound, format!("section {section_id} not found")));
                }
            }
            Operation::SetTableDimensions { table_id, column_widths } => {
                let table = find_table(body, table_id)
                    .ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("table {table_id} not found")))?;
                if column_widths.len() != table.column_widths.len() {
                    return Err(diag::unsupported("changing the number of table columns is not supported in HWPX"));
                }
                if column_widths.iter().any(|w| *w <= 0) {
                    return Err(DltError::invalid("table column widths must be positive"));
                }
            }
            Operation::InsertFlowBlock { section_id, index, block } => {
                if !body.sections.iter().any(|s| &s.id == section_id) {
                    return Err(DltError::new(ErrorCode::NotFound, format!("section {section_id} not found")));
                }
                // BreakPage at the document start creates a preceding empty paragraph.
                if *index == 0 && body.sections.first().is_some_and(|s| &s.id == section_id)
                    && matches!(block, FlowBlock::Paragraph(p) if p.format.page_break_before)
                {
                    return Err(diag::unsupported("cannot insert a page break before the first paragraph"));
                }
                check_insert_block(block, assets)?;
            }
            // Applied in order by `prepare`, against the candidate state.
            Operation::UpdateFigureLink { .. } => {}
            Operation::EditOfficeObject { object_id, edit } => table_edit::check(body, object_id, edit)?,
            Operation::SplitParagraph { paragraph_id, offset, .. } => crate::paragraph_split::check(body, paragraph_id, *offset)?,
            Operation::MergeParagraphs { paragraph_id, next_id } => {
                crate::paragraph_split::check_merge(body, paragraph_id, next_id, floats)?;
            }
            Operation::RemoveNode { node_id } => {
                let object = |b: &FlowBlock| !matches!(b, FlowBlock::Opaque { .. }) && block_id(b) == node_id;
                let present = all_blocks(body).into_iter().any(object);
                let inserted_here = operations.iter().any(|o| matches!(o, Operation::InsertFlowBlock { block, .. } if object(block)));
                if !present && !inserted_here {
                    return Err(diag::unsupported("remove_node is supported for paragraphs, pictures and tables only in HWPX"));
                }
            }
            other => return Err(unsupported_op(other)),
        }
    }
    Ok(())
}

fn check_insert_block(block: &FlowBlock, assets: &dyn AssetStore) -> DltResult<()> {
    match block {
        FlowBlock::Paragraph(p) => {
            if p.runs.iter().any(|r| r.protected) {
                return Err(diag::unsupported("inline objects can only be inserted as separate blocks in HWPX"));
            }
            if p.runs.iter().any(|r| r.text.contains('\t') || r.text.contains('\n')) {
                return Err(diag::unsupported("tab and line-break characters cannot be inserted as text in HWPX"));
            }
            Ok(())
        }
        FlowBlock::Image(node) => {
            let asset = node.asset.as_ref().ok_or_else(|| diag::unsupported("image block without an asset"))?;
            if !SUPPORTED_IMAGE_MIMES.contains(&asset.mime.as_str()) {
                return Err(diag::unsupported(format!("image type {} cannot be embedded in HWPX", asset.mime)));
            }
            let bytes = assets.read(asset).map_err(|_| diag::invalid(diag::UNSUPPORTED_OPERATION, "the image asset is not available"))?;
            if designllm_contracts::sha256(&bytes) != asset.sha256 {
                return Err(diag::invalid(diag::UNSUPPORTED_OPERATION, "the image bytes do not match their asset hash"));
            }
            Ok(())
        }
        FlowBlock::Table(t) => {
            check_grid(t)?;
            for cell in t.rows.iter().flatten() {
                for inner in &cell.blocks {
                    match inner {
                        FlowBlock::Opaque { .. } => {
                            return Err(diag::unsupported("opaque blocks cannot be inserted into a table cell"))
                        }
                        other => check_insert_block(other, assets)?,
                    }
                }
            }
            Ok(())
        }
        FlowBlock::Opaque { .. } => Err(diag::unsupported("inserting opaque blocks is not supported in HWPX")),
    }
}

/// Rounds a native-grid value and records the change when it moved.
fn round_grid(value: i64, node: &str, what: &str, diags: &mut Vec<Diagnostic>) -> DltResult<i64> {
    let applied = quantize(value, EMU_PER_HWPUNIT)?;
    if applied != value {
        diags.push(diag::info(
            diag::UNIT_ROUNDING,
            format!("{what}: requested {value} EMU, applied {applied} EMU (native grid {EMU_PER_HWPUNIT} EMU)"),
            Some(node.to_string()),
        ));
    }
    Ok(applied)
}

fn round_style(style: &mut Style, node: &str, diags: &mut Vec<Diagnostic>) -> DltResult<()> {
    style.font_size = round_grid(style.font_size, node, "font size", diags)?;
    Ok(())
}

fn round_format(format: &mut ParagraphFormat, node: &str, diags: &mut Vec<Diagnostic>) -> DltResult<()> {
    format.space_before = round_grid(format.space_before, node, "space before", diags)?;
    format.space_after = round_grid(format.space_after, node, "space after", diags)?;
    format.indent = round_grid(format.indent, node, "indent", diags)?;
    format.left_indent = round_grid(format.left_indent, node, "left indent", diags)?;
    format.right_indent = round_grid(format.right_indent, node, "right indent", diags)?;
    Ok(())
}

fn round_blocks(blocks: &mut [FlowBlock], diags: &mut Vec<Diagnostic>) -> DltResult<()> {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                let id = p.id.clone();
                for run in &mut p.runs {
                    round_style(&mut run.style, &id, diags)?;
                    if let Some(values) = run.style.shaping.and_then(|s| s.char_spacing_percent).filter(|v| *v == [v[0]; 7]) {
                        run.style.letter_spacing = designllm_flow::character_spacing::letter_spacing(run.style.font_size, &values, &run.text);
                    }
                }
                round_format(&mut p.format, &id, diags)?;
            }
            FlowBlock::Table(t) => {
                let id = t.id.clone();
                for w in &mut t.column_widths {
                    *w = round_grid(*w, &id, "column width", diags)?;
                }
                for cell in t.rows.iter_mut().flatten() {
                    round_blocks(&mut cell.blocks, diags)?;
                }
            }
            FlowBlock::Image(node) => {
                let id = node.id.clone();
                node.bounds.width = round_grid(node.bounds.width, &id, "picture width", diags)?;
                node.bounds.height = round_grid(node.bounds.height, &id, "picture height", diags)?;
                if node.bounds.x != 0 || node.bounds.y != 0 {
                    // HWPX stores a picture as an inline block; its position is not an attribute.
                    diags.push(diag::info(
                        diag::UNMODELED_PRESERVED,
                        "picture position is not stored for inline pictures in HWPX; placed in the paragraph flow",
                        Some(id.clone()),
                    ));
                    node.bounds.x = 0;
                    node.bounds.y = 0;
                }
            }
            FlowBlock::Opaque { .. } => {}
        }
    }
    Ok(())
}

/// Native-grid rounding of every value the HWPX writer stores.
fn round_document(doc: &mut FlowDocument, diags: &mut Vec<Diagnostic>) -> DltResult<()> {
    for section in &mut doc.sections {
        let id = section.id.clone();
        let setup = &mut section.setup;
        setup.size = Size {
            width: round_grid(setup.size.width, &id, "page width", diags)?,
            height: round_grid(setup.size.height, &id, "page height", diags)?,
        };
        setup.margin_left = round_grid(setup.margin_left, &id, "left margin", diags)?;
        setup.margin_right = round_grid(setup.margin_right, &id, "right margin", diags)?;
        setup.margin_top = round_grid(setup.margin_top, &id, "top margin", diags)?;
        setup.margin_bottom = round_grid(setup.margin_bottom, &id, "bottom margin", diags)?;
        round_blocks(&mut section.blocks, diags)?;
    }
    for (name, style) in doc.styles.iter_mut() {
        round_style(style, name, diags)?;
    }
    Ok(())
}

/// Style values that HWPX cannot store must keep the model defaults. Picture and table styles are
/// never stored, so any change to them is refused rather than dropped.
fn check_representable(doc: &FlowDocument) -> DltResult<()> {
    let default = Style::default();
    let check = |style: &Style| -> DltResult<()> {
        if style.fill != default.fill || style.stroke != default.stroke || style.stroke_width != default.stroke_width || style.align != default.align {
            return Err(diag::unsupported("fill, stroke, and alignment styles cannot be stored in HWPX text"));
        }
        Ok(())
    };
    for style in doc.styles.values() {
        check(style)?;
    }
    for block in all_blocks(doc) {
        match block {
            FlowBlock::Paragraph(p) => {
                for run in &p.runs {
                    check(&run.style)?;
                }
                if !align_is_supported(&p.format.align) {
                    return Err(diag::unsupported(format!("alignment {} is not supported by HWPX", p.format.align)));
                }
            }
            FlowBlock::Image(node) => {
                if node.style != default {
                    return Err(diag::unsupported("picture styles cannot be stored in HWPX"));
                }
            }
            FlowBlock::Table(t) => {
                if t.style != default {
                    return Err(diag::unsupported("table styles cannot be stored in HWPX"));
                }
            }
            FlowBlock::Opaque { .. } => {}
        }
    }
    Ok(())
}

/// Inserted tables get an empty paragraph in every empty cell, so the reparsed cell has content.
fn normalize_new_tables(doc: &mut FlowDocument, original: &HashSet<String>) {
    fn walk(blocks: &mut [FlowBlock], original: &HashSet<String>) {
        for block in blocks {
            if let FlowBlock::Table(t) = block {
                let is_new = !original.contains(&t.id);
                for cell in t.rows.iter_mut().flatten() {
                    if is_new && cell.blocks.is_empty() {
                        cell.blocks.push(FlowBlock::Paragraph(Paragraph {
                            id: new_id(),
                            runs: Vec::new(),
                            style_ref: None,
                            format: ParagraphFormat::default(),
                        }));
                    }
                    walk(&mut cell.blocks, original);
                }
            }
        }
    }
    for section in &mut doc.sections {
        walk(&mut section.blocks, original);
    }
}

/// The paragraph `id` of a section's body as the file has it.
/// Paragraph `id` of the file, in a section's body or a table cell at any depth.
fn source_paragraph<'a>(loaded: &'a Loaded, id: &str) -> Option<&'a PPara> {
    fn find<'a>(blocks: &'a [PBlock], id: &str) -> Option<&'a PPara> {
        blocks.iter().find_map(|b| match b {
            PBlock::Para(p) if p.id == id => Some(p),
            PBlock::Table(t) => t.rows.iter().flatten().find_map(|cell| find(&cell.blocks, id)),
            _ => None,
        })
    }
    loaded.sections.iter().find_map(|s| find(&s.blocks, id))
}

/// Refusal for a block that the change would remove and HWPX cannot remove.
fn removal_refused(body: &FlowDocument, id: &str) -> DltError {
    if all_blocks(body).into_iter().any(|b| matches!(b, FlowBlock::Image(n) if n.id == id) || matches!(b, FlowBlock::Table(t) if t.id == id)) {
        diag::unsupported(format!(
            "removing {id} is not supported in HWPX: only a top-level picture or table that is the sole content of its paragraph, with no page break, can be removed"
        ))
    } else {
        diag::unsupported(format!("the change would remove {id}, which HWPX cannot remove"))
    }
}

/// Takes the block `id` out of `blocks` or of their table cells.
fn take_block(blocks: &mut Vec<FlowBlock>, id: &str) -> Option<FlowBlock> {
    if let Some(at) = blocks.iter().position(|block| block_id(block) == id) {
        return Some(blocks.remove(at));
    }
    blocks.iter_mut().find_map(|block| match block {
        FlowBlock::Table(t) => t.rows.iter_mut().flatten().find_map(|cell| take_block(&mut cell.blocks, id)),
        _ => None,
    })
}

/// Refuses to remove the paragraph `id` with its text when something that the model does not show would go with it: a note, a
/// field, a bookmark, an inline object. The floating objects it holds (`floats`) go with it, as in Hangul.
fn check_paragraph_removal(doc: &FlowDocument, id: &str, loaded: &Loaded, hidden: &crate::hidden::Tracker<'_>, floats: &HashSet<&str>) -> DltResult<()> {
    let kept = source_paragraph(loaded, id).is_some_and(|p| !p.joinable)
        || find_paragraph(doc, id).is_some_and(|p| p.runs.iter().any(|run| run.protected))
        || hidden.held(id).any(|item| !floats.contains(item));
    if kept {
        return Err(removal_refused(doc, id));
    }
    // A floating object stands in a paragraph: it is no content of its own.
    let alone = |blocks: &[FlowBlock]| blocks.iter().filter(|block| !floats.contains(block_id(block))).all(|block| block_id(block) == id) && !blocks.is_empty();
    let in_cell = all_blocks(doc).into_iter().any(|block| matches!(block, FlowBlock::Table(t) if t.rows.iter().flatten().any(|cell| alone(&cell.blocks))));
    if in_cell || doc.sections.iter().any(|section| alone(&section.blocks)) {
        return Err(diag::unsupported(format!("paragraph {id} is all that its section or table cell holds, which HWPX cannot leave without a paragraph")));
    }
    Ok(())
}

/// A paragraph whose runs a rewrite would drop keeps its runs: the candidate must not change them.
fn check_locked_runs(body: &FlowDocument, doc: &FlowDocument, locked: &HashSet<String>) -> DltResult<()> {
    if locked.is_empty() {
        return Ok(());
    }
    for block in all_blocks(doc) {
        let FlowBlock::Paragraph(p) = block else { continue };
        if !locked.contains(&p.id) {
            continue;
        }
        if let Some(original) = find_paragraph(body, &p.id) {
            if normalized_runs(&original.runs) != normalized_runs(&p.runs) {
                return Err(match restyled_by_named_style(body, doc, original, p) {
                    Some(name) => locked_runs_named_style(name, &p.id),
                    None => diag::locked_runs(&p.id),
                });
            }
        }
    }
    Ok(())
}

/// The named style whose change alone restyled a locked paragraph: the paragraph keeps its style, and its runs are the
/// original runs with only the fields they inherit from the style's old definition taken from the new one. Text or
/// direct character-style edits of the paragraph give `None`.
fn restyled_by_named_style<'d>(body: &FlowDocument, doc: &'d FlowDocument, original: &Paragraph, p: &'d Paragraph) -> Option<&'d str> {
    let name = p.style_ref.as_deref()?;
    if original.style_ref.as_deref() != Some(name) {
        return None;
    }
    let (old, new) = (body.styles.get(name)?, doc.styles.get(name)?);
    if old == new {
        return None;
    }
    let inherited = original
        .runs
        .iter()
        .map(|r| Some(TextRun { style: inherit(&r.style, old, new)?, ..r.clone() }))
        .collect::<Option<Vec<_>>>()?;
    (normalized_runs(&inherited) == normalized_runs(&p.runs)).then_some(name)
}

/// Refusal of a named style change that would restyle a paragraph whose runs carry unmodeled markup. HWPX keeps a run's
/// character shape on the run, so the change reaches the paragraph only through a rewrite of its runs.
fn locked_runs_named_style(name: &str, paragraph_id: &str) -> DltError {
    diag::error(
        ErrorCode::UnsafeRoundtrip,
        diag::UNSAFE_ROUNDTRIP,
        format!(
            "named style {name} cannot be changed: paragraph {paragraph_id} uses it, and HWPX keeps each run's character shape on the run (hp:run/@charPrIDRef), so the change would rewrite that paragraph's runs, which carry attributes or namespace declarations the model does not carry, and drop them"
        ),
    )
}

/// Gives `p` the paragraph style `to` by Hangul's rule (docs/office/hangul-shape-model.md): each value of the paragraph and
/// of its runs that equals the old style's becomes the new style's, and the others stay as direct formatting.
fn restyle_paragraph(p: &mut Paragraph, styles: &BTreeMap<String, Style>, header: &PHeader, source: Option<(&ParagraphFormat, &NativeLine)>, to: &PStyle, lines: &mut NativeLines) -> DltResult<()> {
    let missing = || diag::malformed("a style refers to a missing shape");
    let from = p.style_ref.as_deref().map_or_else(|| header.default_style(), |name| header.style_by_name(name)).ok_or_else(missing)?;
    let (from_shape, to_shape) = (header.para_pr(from.para_pr).ok_or_else(missing)?, header.para_pr(to.para_pr).ok_or_else(missing)?);
    let again = from.id == to.id;
    let own_line = paragraph_line(p, source, lines).map_err(diag::unsupported)?;
    let mut format = ParagraphFormat { line_spacing: p.format.line_spacing, line_spacing_percent: p.format.line_spacing_percent, ..to_shape.format.clone() };
    if again {
        format.page_break_before = p.format.page_break_before;
    } else {
        inherit_format(&mut format, &p.format, &from_shape.format);
    }
    p.format = format;
    if again || own_line == from_shape.line {
        set_line(p, &to_shape.line, lines);
    }
    for run in &mut p.runs {
        if let (Some(old), Some(new)) = (styles.get(&from.name), styles.get(&to.name)) {
            // A newly inserted paragraph can also take the default style. Its requested spacing still needs validation.
            if again && (lines.resets.contains(&p.id) || lines.chars.contains_key(&run.id)) {
                let shape = header.char_pr(to.char_pr).ok_or_else(missing)?;
                run.style = new.clone();
                project_metrics(run, shape);
                lines.chars.remove(&run.id);
                if !run.protected && (lines.resets.contains(&p.id) || shape.shape != Default::default()) {
                    lines.chars.insert(run.id.clone(), CharEdit { source: Some(to.char_pr), ..Default::default() });
                }
                continue;
            }
            // Named styles do not project the native run metrics.
            let (scale, size, offset) = (run.style.char_scale_x_milli, run.style.char_rel_size_percent, run.style.char_offset_percent);
            let (letter_spacing, percents) = (run.style.letter_spacing, run.style.shaping.and_then(|s| s.char_spacing_percent));
            run.style = if again { new.clone() } else { inherit(&run.style, old, new).ok_or_else(missing)? };
            run.style.letter_spacing = letter_spacing;
            run.style.char_scale_x_milli = scale;
            run.style.char_rel_size_percent = size;
            run.style.char_offset_percent = offset;
            if percents.is_some() {
                run.style.shaping = Some(designllm_contracts::TextShaping { char_spacing_percent: percents, ..run.style.shaping.unwrap_or_default() });
            }
        }
    }
    p.style_ref = Some(to.name.clone());
    Ok(())
}

/// Gives `p` the native line spacing `line`; `settle_line_spacing` derives the pitch.
fn set_line(p: &mut Paragraph, line: &NativeLine, lines: &mut NativeLines) {
    p.format.line_spacing_percent = if line.kind == "PERCENT" { u32::try_from(line.value).ok() } else { None };
    p.format.line_spacing = line.pitch(paragraph_font_size(&p.runs, None)).0;
    if line.approximated() { lines.insert(p.id.clone(), line.clone()); } else { lines.remove(&p.id); }
}

/// Refuses a style whose shapes the file does not have: files hold an arbitrary number for the paragraph shape of a style that
/// has none (record 486), and the rule of [`crate::header::Restyle`] needs the values of both styles.
fn has_shapes(header: &PHeader, style: &crate::header::PStyle) -> DltResult<()> {
    if header.para_pr(style.para_pr).is_some() && header.char_pr(style.char_pr).is_some() { return Ok(()); }
    Err(diag::unsupported(format!("style {} has no paragraph or character shape in this document (paraPr {}, charPr {}), so it cannot be applied or replaced", style.name, style.para_pr, style.char_pr)))
}

/// `SetParagraphStyle`: Hangul's style list on a paragraph.
fn apply_style(doc: &mut FlowDocument, id: &str, style: &str, inputs: &ChangeInputs<'_>, lines: &mut NativeLines) -> DltResult<()> {
    let header = &inputs.loaded.header;
    let to = header.paragraph_style(style).ok_or_else(|| match header.style_by_name(style) {
        Some(_) => diag::unsupported(format!("{style} is a character style; a paragraph needs a paragraph style")),
        None => DltError::new(ErrorCode::NotFound, format!("paragraph style {style} not found")),
    })?;
    has_shapes(header, to)?;
    let current = designllm_flow::find_paragraph(doc, id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {id} not found")))?;
    if let Some(from) = current.style_ref.as_deref().map_or_else(|| header.default_style(), |name| header.style_by_name(name)) {
        has_shapes(header, from)?;
    }
    let source = source_paragraph(inputs.loaded, id);
    // Read before `resets` changes what the file gives the paragraph.
    let head = crate::lists::head_of(header, source, current, lines);
    if source.is_some_and(|p| p.page_break_carrier) {
        return Err(diag::unsupported("the style of a paragraph that carries a picture's or table's page break cannot be changed in HWPX: its shape is shared with that picture or table"));
    }
    if let Some(p) = source.filter(|p| p.regen_locked) {
        // The runs of such a paragraph stay as they are, so the new style must not change their shapes.
        let restyle = header.restyle(p.style_ref.as_deref(), Some(&to.name), true).map(|r| crate::header::Restyle { reset: r.from.id == r.to.id, ..r });
        let changes = |cp: &u32| {
            let own = header.char_pr(*cp)?;
            let (base, ov, inherited) = restyle?.char(own).ok()?;
            Some(!ov.is_empty() || !crate::header::same_shape(&base.style, &inherited) || base.id != own.id)
        };
        if p.orig_cps.iter().any(|cp| changes(cp).unwrap_or(false)) {
            return Err(diag::locked_runs(id));
        }
    }
    let shape = source.and_then(|p| header.para_pr(p.para_pr).map(|shape| (&p.format, &shape.line)));
    // The same style again drops the direct formatting of the source paragraph; one on its style's own shapes has none.
    let styled = |p: &PPara| {
        let own = p.style_ref.as_deref().map_or_else(|| header.default_style(), |name| header.style_by_name(name));
        own.is_some_and(|own| p.para_pr == own.para_pr && std::iter::once(&p.base_char_pr).chain(&p.orig_cps).all(|cp| *cp == own.char_pr))
    };
    let current = designllm_flow::find_paragraph(doc, id).and_then(|p| header.restyle(p.style_ref.as_deref(), Some(&to.name), true));
    if current.is_some_and(|r| r.from.id == r.to.id) && source.is_some_and(|p| !styled(p)) {
        lines.resets.insert(id.to_string());
    }
    let styles = doc.styles.clone();
    let p = designllm_flow::tree::find_paragraph_mut(doc, id).ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("paragraph {id} not found")))?;
    // Both shapes are there (`has_shapes`).
    let shapes = |r: crate::header::Restyle<'_>| Some((header.para_pr(r.from.para_pr)?.clone(), header.para_pr(r.to.para_pr)?.clone(), r.from.id == r.to.id));
    let change = header.restyle(p.style_ref.as_deref(), Some(&to.name), true).and_then(shapes);
    restyle_paragraph(p, &styles, header, shape, to, lines)?;
    if let Some((from, to, again)) = change {
        crate::lists::restyle_head(header, source, p, &head, &from, &to, again, lines);
    }
    Ok(())
}

/// New paragraphs with a style get the style's shapes (record 155) by the same rule, as a paragraph of the default style
/// that then takes the style. A format or a run style left at the contract's defaults says nothing, so it is the style's.
fn style_new_paragraphs(block: &mut FlowBlock, styles: &BTreeMap<String, Style>, header: &PHeader) -> DltResult<()> {
    match block {
        FlowBlock::Paragraph(p) => {
            let Some(name) = p.style_ref.as_deref() else { return Ok(()) };
            let to = header.paragraph_style(name).ok_or_else(|| diag::unsupported(format!("unknown style {name}")))?;
            has_shapes(header, to)?;
            let missing = || diag::malformed("a style refers to a missing shape");
            let default = header.default_style().ok_or_else(missing)?;
            let shape = header.para_pr(default.para_pr).ok_or_else(missing)?;
            let mut lines = NativeLines::new();
            p.style_ref = None;
            let list = p.format.list.take();
            if crate::writer::format_eq(&p.format, &ParagraphFormat::default()) {
                p.format = shape.format.clone();
            }
            if p.format.line_spacing_percent.is_none() && p.format.line_spacing == 0 {
                set_line(p, &shape.line, &mut lines);
            }
            for run in &mut p.runs {
                if let Some(plain) = styles.get(&default.name).filter(|_| run.style == Style::default()) { run.style = plain.clone(); }
            }
            restyle_paragraph(p, styles, header, Some((&shape.format, &shape.line)), to, &mut lines)?;
            if list.is_some() { p.format.list = list; }
            Ok(())
        }
        FlowBlock::Table(t) => t.rows.iter_mut().flatten().flat_map(|cell| &mut cell.blocks).try_for_each(|block| style_new_paragraphs(block, styles, header)),
        _ => Ok(()),
    }
}

/// The flow model's operations, with the fields HWPX stores ([`guard::SUPPORT`]).
fn apply_flow(doc: &mut FlowDocument, operations: &[Operation]) -> DltResult<Vec<String>> {
    designllm_flow::apply_flow_operations_with(doc, operations, guard::SUPPORT)
}

/// Text typed into a paragraph without text takes the shape the file gives that paragraph. The model holds no run for it, so
/// the paragraph gets an empty one with that shape; without it the text would have the contract's default style.
fn seat_text(doc: &mut FlowDocument, batch: &[Operation], loaded: &Loaded, lines: &NativeLines) -> DltResult<()> {
    for op in batch {
        let Operation::ReplaceText { range, text } = op else { continue };
        let Some(p) = designllm_flow::tree::find_paragraph_mut(doc, &range.paragraph_id).filter(|p| p.runs.is_empty() && !text.is_empty()) else { continue };
        let Some(source) = source_paragraph(loaded, &p.id) else { continue };
        let header = &loaded.header;
        let own = header.char_pr(source.base_char_pr).ok_or_else(|| diag::malformed("missing charPr"))?;
        let style = match header.restyle(source.style_ref.as_deref(), p.style_ref.as_deref(), lines.resets.contains(&p.id)) {
            Some(restyle) => restyle.char(own).map_err(diag::malformed)?.2,
            None => own.style.clone(),
        };
        p.runs.push(TextRun { style, ..TextRun::new(designllm_contracts::new_id(), String::new()) });
    }
    Ok(())
}

/// Applies `operations` to a copy of `body` and returns the candidate with its figure links and
/// diagnostics. Flow operations run in order. An `UpdateFigureLink` runs against the candidate state
/// left by the operations before it, and a failure anywhere refuses the whole change. The contract v1.2
/// guards run first, before the flow model applies anything.
pub fn prepare(body: &FlowDocument, operations: &[Operation], inputs: &ChangeInputs<'_>, lines: &mut NativeLines) -> DltResult<Prepared> {
    guard::check_operations(operations)?;
    guard::check_body(body)?;
    let body = &*lines.with_source_metrics(body, inputs.loaded);
    let body = &*crate::floats::settled(&inputs.loaded.sections, body, &lines.hidden);
    let original_ids = block_ids(body);
    let mut doc = body.clone();
    let mut figure_links = inputs.figure_links.to_vec();
    let mut changed_ids: Vec<String> = Vec::new();
    // Paragraphs of the cells that a table edit removed: their loss is part of the change.
    let mut removed_ids: HashSet<String> = HashSet::new();
    let context = LineContext::new(inputs.loaded);
    let lists = crate::lists::Editor { loaded: inputs.loaded, sources: &context.paragraphs };
    let mut diagnostics = Vec::new();
    let mut settled_ids = None;
    let mut places = std::mem::take(&mut lines.hidden);
    let mut hidden = crate::hidden::Tracker::new(&inputs.loaded.sections, body, &mut places);
    // Resolve an insertion before a later operation can change its predecessor. Forward insertions
    // in the same section can be resolved together in document order. A split or a join is checked
    // against the state the operations before it leave, and the operations after it against the
    // state it leaves (a selection across paragraphs joins them one by one, record 439).
    let structural = |op: &Operation| matches!(op, Operation::SplitParagraph { .. } | Operation::MergeParagraphs { .. });
    let mut batches = operations.chunk_by(|previous, next| !structural(previous) && !structural(next) && match previous {
        Operation::InsertFlowBlock { section_id, index, .. } => matches!(next, Operation::InsertFlowBlock {
            section_id: next_section, index: next_index, ..
        } if section_id == next_section && index < next_index),
        _ => true,
    }).peekable();
    loop {
        let batch = batches.next().unwrap_or_default();
        precheck(&doc, batch, &context.floats, inputs.assets)?;
        let mut batch = std::borrow::Cow::Borrowed(batch);
        if batch.iter().any(|op| matches!(op, Operation::InsertFlowBlock { .. })) {
            for op in batch.to_mut() {
                if let Operation::InsertFlowBlock { block, .. } = op {
                    style_new_paragraphs(block, &doc.styles, &inputs.loaded.header)?;
                }
            }
        }
        let batch: &[Operation] = &batch;
        seat_text(&mut doc, batch, inputs.loaded, lines)?;
        let mut start = 0;
        for (index, op) in batch.iter().enumerate() {
            hidden.replaced(op);
            match op {
                Operation::SetText { node_id, .. } if paragraph_of_node(&doc, node_id).is_some_and(|p| hidden.holds(&p.id)) => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    let before = hidden.texts(&doc);
                    changed_ids.extend(apply_flow(&mut doc, &batch[index..=index])?);
                    hidden.changed(&before, &doc);
                }
                Operation::SetTextStyleRange { range, patch } => {
                    if start < index { changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?); }
                    start = index + 1;
                    let id = &range.paragraph_id;
                    let previous: HashSet<_> = find_paragraph(&doc, id).into_iter().flat_map(|p| &p.runs).map(|r| r.id.clone()).collect();
                    changed_ids.extend(apply_flow(&mut doc, &batch[index..=index])?);
                    let p = find_paragraph(&doc, id).expect("styled paragraph");
                    let spans = designllm_flow::LogicalParagraph::new(p).all_spans(range.start, range.end)?;
                    let mut selected = spans.iter().map(|span| span.run).peekable();
                    let mut source = CharEdit::default();
                    for (i, run) in p.runs.iter().enumerate() {
                        if previous.contains(&run.id) {
                            source = lines.chars.get(&run.id).copied().unwrap_or_else(|| {
                                let cp = context.paragraphs.get(id.as_str()).and_then(|orig| orig.run_shape(&run.id));
                                CharEdit { source: cp, ..Default::default() }
                            });
                        }
                        // A split keeps the left id. Both new pieces start with its pre-edit shape.
                        let mut edit = source;
                        if selected.next_if_eq(&i).is_some() && patch.changes_character_metrics() {
                            let metrics = designllm_flow::character_spacing::range_metrics(patch, run.style.font_size)?;
                            edit.metrics.spacing = metrics.spacing.or(edit.metrics.spacing);
                            edit.metrics.ratio = metrics.ratio.or(edit.metrics.ratio);
                            edit.metrics.rel_size = metrics.rel_size.or(edit.metrics.rel_size);
                            edit.metrics.offset = metrics.offset.or(edit.metrics.offset);
                        }
                        if edit.metrics != RangeMetrics::default() || (!previous.contains(&run.id) && edit.source.is_some()) {
                            lines.chars.insert(run.id.clone(), edit);
                        }
                    }
                }
                Operation::UpdateFigureLink { link } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    figure::apply_link(&mut doc, &mut figure_links, link, inputs.assets, &mut changed_ids)?;
                }
                Operation::EditOfficeObject { object_id, edit } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    let before = hidden.texts(&doc);
                    table_edit::apply(&mut doc, object_id, edit, &mut changed_ids, &mut removed_ids)?;
                    hidden.changed(&before, &doc);
                }
                Operation::SplitParagraph { paragraph_id, offset, new_paragraph_id } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    context.keep_shapes(paragraph_id, lines);
                    crate::paragraph_split::split(&mut doc, paragraph_id, *offset, new_paragraph_id, &mut changed_ids, lines)?;
                    hidden.split(paragraph_id, *offset, new_paragraph_id);
                    lists.copy(&mut doc, paragraph_id, new_paragraph_id, lines)?;
                }
                Operation::SetParagraphStyle { paragraph_id, style } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    apply_style(&mut doc, paragraph_id, style, inputs, lines)?;
                    changed_ids.push(paragraph_id.clone());
                }
                Operation::SetParagraphFormat { paragraph_id, format } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    let default = inputs.loaded.header.default_style().map(|s| s.name.clone());
                    let format = lists.set_format(&mut doc, paragraph_id, format, lines, |doc, lines| match &default {
                        Some(style) => apply_style(doc, paragraph_id, style, inputs, lines),
                        None => Ok(()),
                    })?;
                    changed_ids.extend(apply_flow(&mut doc, &[Operation::SetParagraphFormat { paragraph_id: paragraph_id.clone(), format }])?);
                }
                Operation::JoinList { paragraph_id, list_of } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    lists.join(&mut doc, paragraph_id, list_of, lines)?;
                    changed_ids.push(paragraph_id.clone());
                }
                Operation::ListIndent { paragraph_id, step, selection } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    for id in std::iter::once(paragraph_id).chain(selection) {
                        if let Some(style) = lists.step(&mut doc, id, *step, lines)? {
                            apply_style(&mut doc, id, &style, inputs, lines)?;
                        }
                        changed_ids.push(id.clone());
                    }
                }
                Operation::MergeParagraphs { paragraph_id, next_id } => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    let mut gone = HashSet::new();
                    let own = find_paragraph(&doc, paragraph_id).map_or(0, designllm_flow::grapheme_count);
                    context.keep_shapes(next_id, lines);
                    crate::paragraph_split::merge(&mut doc, paragraph_id, next_id, &context.floats, &mut changed_ids, &mut gone)?;
                    // A paragraph of the file goes only when the writer can leave it out (`PPara::removable`), or when its
                    // tabs, line breaks and inline objects move to the paragraph it joins (`PPara::joinable`).
                    for id in &gone {
                        if let Some(p) = source_paragraph(inputs.loaded, id) {
                            let moved = p.joinable && id == next_id;
                            if !p.removable && !moved {
                                return Err(diag::unsupported(format!(
                                    "paragraph {id} cannot be joined with the paragraph next to it in HWPX: it holds a control, an object, section properties or markup that would be lost"
                                )));
                            }
                        }
                    }
                    hidden.joined(paragraph_id, own, next_id, if gone.contains(next_id) { paragraph_id } else { next_id });
                    removed_ids.extend(gone);
                }
                Operation::RemoveNode { node_id } if context.floats.contains(node_id.as_str()) || find_paragraph(&doc, node_id).is_some() => {
                    changed_ids.extend(apply_flow(&mut doc, &batch[start..index])?);
                    start = index + 1;
                    let mut going = vec![node_id.clone()];
                    if !context.floats.contains(node_id.as_str()) {
                        check_paragraph_removal(&doc, node_id, inputs.loaded, &hidden, &context.floats)?;
                        going.extend(hidden.held(node_id).map(str::to_string));
                    }
                    for id in going {
                        let block = doc.sections.iter_mut().find_map(|section| take_block(&mut section.blocks, &id));
                        let block = block.ok_or_else(|| DltError::new(ErrorCode::NotFound, format!("{id} not found")))?;
                        let ids: Vec<String> = all_blocks_of(std::slice::from_ref(&block)).into_iter().map(|b| block_id(b).to_string()).collect();
                        if context.floats.contains(id.as_str()) {
                            hidden.removed(&id);
                        }
                        changed_ids.extend(ids.iter().cloned());
                        removed_ids.extend(ids);
                    }
                }
                _ => {}
            }
        }
        changed_ids.extend(apply_flow(&mut doc, &batch[start..])?);
        if let std::borrow::Cow::Owned(settled) = crate::floats::settled(&inputs.loaded.sections, &doc, hidden.places()) {
            doc = settled;
        }
        let known = settled_ids.as_ref().unwrap_or(&original_ids);
        normalize_new_tables(&mut doc, known);
        lists.settle_new(&mut doc, known, lines)?;
        if batches.peek().is_none() {
            round_document(&mut doc, &mut diagnostics)?;
        }
        settle_line_spacing(&mut doc, known, &context, batch, lines, &mut diagnostics)?;
        if batches.peek().is_none() {
            break;
        }
        settled_ids = Some(block_ids(&doc));
    }
    let mut seen = HashSet::new();
    changed_ids.retain(|id| seen.insert(id.clone()));

    // Every block of the source must survive the change, except a picture or a table the change removed on purpose
    // (the removable set admits only those that are the sole content of their paragraph).
    let after_ids = block_ids(&doc);
    // The blocks in the cells of a table that went go with it (record 451).
    let within_removed: HashSet<&str> = all_blocks(body)
        .into_iter()
        .filter_map(|b| match b {
            FlowBlock::Table(t) if inputs.removable_objects.contains(&t.id) && !after_ids.contains(&t.id) => Some(t),
            _ => None,
        })
        .flat_map(|t| t.rows.iter().flatten().flat_map(|cell| all_blocks_of(&cell.blocks)))
        .map(block_id)
        .collect();
    if let Some(lost) = original_ids
        .iter()
        .find(|id| {
            inputs.source_blocks.contains(*id)
                && !after_ids.contains(*id)
                && !inputs.removable_objects.contains(*id)
                && !removed_ids.contains(*id)
                && !within_removed.contains(id.as_str())
        })
    {
        return Err(removal_refused(body, lost));
    }
    for table in all_blocks(&doc).into_iter().filter_map(|b| match b {
        FlowBlock::Table(t) => Some(t),
        _ => None,
    }) {
        if !original_ids.contains(&table.id) {
            check_grid(table)?;
        }
    }
    check_locked_runs(body, &doc, inputs.locked_paragraphs)?;
    if !lines.chars.is_empty() {
        let live: HashSet<_> = all_blocks(&doc).into_iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p), _ => None })
            .flat_map(|p| p.runs.iter().map(|r| &r.id)).collect();
        lines.chars.retain(|id, _| live.contains(id));
    }
    lines.retain(|id, _| after_ids.contains(id));
    lines.lists.heads.retain(|id, _| after_ids.contains(id));
    places.retain(|_, (id, _)| id.is_empty() || after_ids.contains(id));
    lines.hidden = places;
    check_representable(&doc)?;
    // A figure link follows its picture: a link whose picture the change removed goes with it.
    let pictures: HashSet<String> = all_blocks(&doc)
        .into_iter()
        .filter_map(|b| match b {
            FlowBlock::Image(n) => Some(n.id.clone()),
            _ => None,
        })
        .collect();
    figure_links.retain(|link| pictures.contains(&link.target_node_id));
    Ok(Prepared { body: doc, changed_ids, diagnostics, figure_links })
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{TableCell, TextRun};

    #[test]
    fn canvas_page_sections_have_an_explicit_unsupported_operation_error() {
        let error = unsupported_op(&Operation::SetCanvasPageSections { expected: Vec::new(), sections: Vec::new() });
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert!(error.message.contains("set_canvas_page_sections"));
    }

    fn table(widths: Vec<i64>, rows: Vec<Vec<(u32, u32)>>) -> Table {
        Table {
            id: "t".into(),
            column_widths: widths,
            rows: rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|(cs, rs)| TableCell { fill: None, vertical_align: Some("center".to_string()), padding: Default::default(),  id: new_id(), blocks: vec![], column_span: cs, row_span: rs })
                        .collect()
                })
                .collect(),
            style: Style::default(),
        }
    }

    #[test]
    fn grid_requires_an_unspanned_cell_in_every_column() {
        assert!(check_grid(&table(vec![10, 10], vec![vec![(1, 1), (1, 1)]])).is_ok());
        assert!(check_grid(&table(vec![10, 10], vec![vec![(2, 1)]])).is_err());
    }

    #[test]
    fn protected_atoms_block_overlapping_replacements() {
        let runs = vec![
            TextRun::new("a", "가"),
            TextRun { protected: true, ..TextRun::new("b", text::OBJECT_CHAR) },
        ];
        assert!(text::overlaps_atom(&runs, 1, 2));
        assert!(!text::overlaps_atom(&runs, 0, 1));
    }

    #[test]
    fn rounding_records_the_applied_value() {
        let mut diags = Vec::new();
        let applied = round_grid(720_000, "n", "left margin", &mut diags).expect("round");
        assert_eq!(applied, 719_963);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, diag::UNIT_ROUNDING);
        assert!(diags[0].message.contains("requested 720000"));
    }
}
