//! Change operations on the DOCX model (the prepare step).
//!
//! The steps run on a copy of the model. Native records (origin child index, direct formatting,
//! character style, markers) are updated with every model change, so the writer can always rebuild the
//! XML of an edited node from the original bytes. Values are quantized to the native grid before they
//! are stored, and the stored value is the one the file will contain.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    new_id, sha256, AssetRef, AssetStore, DltError, DltResult, ErrorCode, FigureLink, FlowBlock, FlowDocument, Id, OfficeEdit, Operation,
    PageSetup, Paragraph, ParagraphFormat, Rect, Section, Size, Style, StyleField, StylePatch, TextRange, TextRun, EMU_PER_PT,
};
use designllm_flow::tree::{
    find_cell_mut, find_image_mut, find_node, find_paragraph_mut, find_run_mut, find_table_mut, page_setup_problem, FlowNode,
};
use designllm_contracts::media_header::{self, FIGURE_REPRESENTATIONS};
use designllm_flow::{validate_edit_text, LogicalParagraph};

use crate::diag;
use crate::footnote::NoteKind;
use crate::model::{self, Rec, Records, Revision};
use crate::png;
use crate::props::{ParaProps, RunProps, PARA_NAMES};
use crate::styles::{table_places, CellStyle, Overrides, StyleTable, TableLook};
use crate::units;

/// Mutable native state of one artifact during a change.
#[derive(Clone)]
pub struct State {
    pub document: FlowDocument,
    pub records: Records,
    pub overrides: Overrides,
    /// Figure links of the document, sorted by target picture id.
    pub figure_links: Vec<FigureLink>,
    /// The original document has `w:trackRevisions` on: text edits and new paragraphs are written as tracked changes.
    pub track_revisions: bool,
}

/// Result of a change: changed ids in first-touch order and the native rounding diagnostics.
pub struct Outcome {
    pub changed: Vec<Id>,
    pub diagnostics: Vec<designllm_contracts::Diagnostic>,
}

/// Applies `operations` to `state` (all or nothing). `base_styles` is the original styles.xml table.
pub fn apply_operations(
    state: &mut State,
    operations: &[Operation],
    base_styles: &StyleTable,
    assets: &dyn AssetStore,
) -> DltResult<Outcome> {
    // P0 refusals run before the first copy or change (docs/P0_CONTRACT_V1_2.md §4). prepare_change calls the same
    // guard first; this call keeps the guarantee for any other caller of this function.
    crate::guard::check_operations(operations)?;
    let mut work = state.clone();
    let mut changed = Changed::default();
    let mut diagnostics = Vec::new();
    let mut styles = base_styles.clone();
    styles.apply_overrides(&work.overrides);
    let notes = note_runs(&work);
    for (index, op) in operations.iter().enumerate() {
        apply_one(&mut work, op, &mut styles, base_styles, assets, &mut changed, &mut diagnostics).map_err(|mut e| {
            e.message = format!("operation {index}: {}", e.message);
            e
        })?;
    }
    // A deleted or moved note reference renumbers the ones after it, as Word shows them and `parse` reads them back (record 417).
    if note_runs(&work) != notes {
        renumber_notes(&mut work, &mut changed);
    }
    // Effective values follow the (possibly edited) style table; applied direct values are kept.
    let refreshed = refresh(&mut work, &styles);
    for id in refreshed {
        changed.add(&id);
    }
    // Removals drop their links (see `remove_node`). This check only guards the invariant: a link names a picture.
    for link in &work.figure_links {
        if !matches!(find_node(&work.document, &link.target_node_id), Some(FlowNode::Image(_))) {
            return Err(DltError::new(
                ErrorCode::IntegrityError,
                format!("figure link target {} is not a picture of the document", link.target_node_id),
            ));
        }
    }
    // Provisional pitch of an automatic multiple (percent of the font size); `pitch` sets it from the natural line height
    // when the document is opened or laid out.
    designllm_flow::tree::for_each_paragraph_mut(&mut work.document, designllm_flow::line_spacing::refresh_pitch);
    *state = work;
    Ok(Outcome { changed: changed.ids, diagnostics })
}

#[derive(Default)]
pub(crate) struct Changed {
    ids: Vec<Id>,
    seen: BTreeSet<Id>,
}

impl Changed {
    pub(crate) fn add(&mut self, id: &str) {
        if self.seen.insert(id.to_string()) {
            self.ids.push(id.to_string());
        }
    }
}

pub(crate) fn not_found_paragraph(id: &str) -> DltError {
    not_found("Paragraph", id)
}

fn not_found(kind: &str, id: &str) -> DltError {
    let mut error = DltError::new(ErrorCode::NotFound, format!("{kind} {id} was not found in the document"));
    error.affected_ids = vec![id.to_string()];
    error
}

fn unsupported_with(code: &str, message: impl Into<String>, id: Option<&Id>) -> DltError {
    let mut error = DltError::unsupported(message);
    error.diagnostics.push(diag::blocking(code, error.message.clone(), id));
    if let Some(id) = id {
        error.affected_ids = vec![id.clone()];
    }
    error
}

/// A page break does not start a page inside a table cell, so DOCX refuses turning one on there (HWP refuses the same request).
fn cell_page_break_refusal(id: &str) -> DltError {
    unsupported_with(diag::UNSUPPORTED_FIELD, "A page break cannot be set on a paragraph inside a table cell in DOCX", Some(&id.to_string()))
}

fn apply_one(
    work: &mut State,
    op: &Operation,
    styles: &mut StyleTable,
    base_styles: &StyleTable,
    assets: &dyn AssetStore,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    match op {
        Operation::ReplaceText { range, text } => replace_text(work, range, text, changed),
        Operation::SetText { node_id, text } => set_text(work, node_id, text, changed),
        Operation::SetStyle { node_ids, patch } => {
            if node_ids.is_empty() {
                return Err(DltError::invalid("set_style needs at least one node id"));
            }
            for id in node_ids {
                set_style_node(work, id, patch, changed, diagnostics)?;
            }
            Ok(())
        }
        Operation::SetTextStyleRange { range, patch } => set_text_style_range(work, range, patch, changed, diagnostics),
        Operation::SetNamedStyle { name, patch, clear_overrides } => {
            set_named_style(work, base_styles, styles, name, patch, *clear_overrides, changed)
        }
        Operation::SetGeometry { node_id, bounds } => {
            let node = find_image_mut(&mut work.document, node_id).ok_or_else(|| not_found("Image", node_id))?;
            if bounds.x != 0 || bounds.y != 0 {
                return Err(DltError::unsupported("Inline DOCX pictures are positioned by the text flow; only width and height can change"));
            }
            if bounds.width <= 0 || bounds.height <= 0 || !(Size { width: bounds.width, height: bounds.height }).valid() {
                return Err(DltError::invalid("Picture size must be positive and within 10 m"));
            }
            node.bounds.width = bounds.width;
            node.bounds.height = bounds.height;
            changed.add(node_id);
            Ok(())
        }
        Operation::SetParagraphFormat { paragraph_id, format } => {
            set_paragraph_format(work, paragraph_id, format, changed, diagnostics)
        }
        Operation::JoinList { paragraph_id, list_of } => join_list(work, paragraph_id, list_of, changed),
        Operation::ApplyListTemplate { paragraph_id, template, level } => apply_list_template(work, paragraph_id, *template, *level, changed),
        Operation::ListIndent { paragraph_id, step, selection } => list_indent(work, paragraph_id, selection, *step, changed),
        Operation::SplitParagraph { paragraph_id, offset, new_paragraph_id } => {
            crate::paragraph_split::split_paragraph(work, styles, paragraph_id, *offset, new_paragraph_id, changed)
        }
        Operation::MergeParagraphs { paragraph_id, next_id } => crate::paragraph_split::merge_paragraphs(work, paragraph_id, next_id, changed),
        Operation::CopyText { source, paragraph_id, at } => crate::copy_text::copy_text(work, source, paragraph_id, *at, changed),
        Operation::SetPageSetup { section_id, setup } => set_page_setup(work, section_id, setup, changed, diagnostics),
        Operation::SetTableDimensions { table_id, column_widths } => {
            set_table_dimensions(work, table_id, column_widths, changed, diagnostics)
        }
        Operation::InsertFlowBlock { section_id, index, block } => {
            insert_block(work, (section_id, *index), block, styles, assets, changed, diagnostics)
        }
        Operation::RemoveNode { node_id } => remove_node(work, node_id, changed),
        Operation::InsertSectionBreak { section_id, index } => {
            insert_section_break(work, section_id, *index, styles, assets, changed, diagnostics)
        }
        Operation::InsertFootnote { paragraph_id, offset, text } => insert_note(work, paragraph_id, *offset, text, NoteKind::Footnote, styles, changed),
        Operation::InsertEndnote { paragraph_id, offset, text } => insert_note(work, paragraph_id, *offset, text, NoteKind::Endnote, styles, changed),
        Operation::SetParagraphStyle { paragraph_id, style } => set_paragraph_style(work, styles, paragraph_id, style, changed),
        // The settings part is rewritten by `DocxEngine::prepare_change`; the text edits after it in the change follow the new mode.
        Operation::SetTrackChanges { on } => {
            work.track_revisions = *on;
            Ok(())
        }
        Operation::EditOfficeObject { object_id, edit: OfficeEdit::Merge { row, column, row_span, column_span } } => {
            merge_table_cells(work, object_id, (*row, *column, *row_span, *column_span), changed)
        }
        Operation::UpdateFigureLink { link } => update_figure_link(work, link, assets, changed),
        // Applied by `fields::update_state` after the other operations of the change (see `DocxEngine::prepare_change`).
        Operation::UpdateFields => Ok(()),
        // Applied to the header and footer parts by `story::apply` in `DocxEngine::prepare_change`; the model holds no part text.
        Operation::SetStoryText { .. } => Ok(()),
        Operation::ReplaceImageAsset { node_id, .. } => Err(unsupported_with(
            diag::PROTECTED_INLINE,
            format!("replace_image_asset on {node_id} is a Canvas-only operation and is not supported for DOCX documents"),
            Some(node_id),
        )),
        other => {
            let name = other.name();
            Err(unsupported_with(
                diag::PROTECTED_INLINE,
                format!("operation {name} is not supported for DOCX documents"),
                None,
            ))
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Record helpers

fn run_direct_mut<'a>(records: &'a mut Records, id: &str) -> DltResult<&'a mut BTreeSet<String>> {
    match records.get_mut(id) {
        Some(Rec::Run { direct, .. }) => Ok(direct),
        _ => Err(DltError::new(ErrorCode::IntegrityError, format!("run {id} has no native record"))),
    }
}

fn para_rec_mut<'a>(records: &'a mut Records, id: &str) -> DltResult<(&'a mut BTreeSet<String>, &'a mut Vec<usize>)> {
    match records.get_mut(id) {
        Some(Rec::Paragraph { direct, tail, .. }) => Ok((direct, tail)),
        _ => Err(DltError::new(ErrorCode::IntegrityError, format!("paragraph {id} has no native record"))),
    }
}

type RunRecord = (BTreeSet<String>, Option<String>, Option<usize>, bool);

fn run_record(records: &Records, id: &str) -> Option<RunRecord> {
    match records.get(id) {
        Some(Rec::Run { direct, rstyle, origin, atom, .. }) => Some((direct.clone(), rstyle.clone(), *origin, *atom)),
        _ => None,
    }
}

/// The element a run copied from another paragraph points into (`Rec::Run::from`, 395).
fn run_from(records: &Records, id: &str) -> Option<Vec<usize>> {
    match records.get(id) {
        Some(Rec::Run { from, .. }) => from.clone(),
        _ => None,
    }
}

/// Removes run `index` from `p`. Its leading markers move to the next run, or to the paragraph tail.
fn drop_run(p: &mut Paragraph, records: &mut Records, index: usize) -> DltResult<()> {
    let removed = p.runs.remove(index);
    let (lead, range_starts, range_ends) = match records.remove(&removed.id) {
        Some(Rec::Run { lead, range_starts, range_ends, .. }) => (lead, range_starts, range_ends),
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };
    if lead.is_empty() {
        return Ok(());
    }
    if let Some(next) = p.runs.get(index) {
        let next_id = next.id.clone();
        if let Some(Rec::Run { lead: next_lead, range_starts: next_starts, range_ends: next_ends, .. }) = records.get_mut(&next_id) {
            let mut merged = lead;
            merged.append(next_lead);
            *next_lead = merged;
            next_starts.extend(range_starts);
            next_starts.sort_unstable();
            next_ends.extend(range_ends);
            next_ends.sort_unstable();
        }
    } else {
        let (_, tail) = para_rec_mut(records, &p.id)?;
        let mut merged = lead;
        merged.append(tail);
        *tail = merged;
    }
    Ok(())
}

/// Splits the run that begins at grapheme boundary `index` (strictly inside a run). The right part gets a
/// new id and the same origin, character style, and direct formatting.
pub(crate) fn split_at(p: &mut Paragraph, records: &mut Records, index: u32) -> DltResult<()> {
    let lp = LogicalParagraph::new(p);
    lp.check_range(index, index)?;
    if index == 0 || index == lp.len() {
        return Ok(());
    }
    let grapheme = &lp.graphemes[index as usize];
    if grapheme.protected {
        return Ok(());
    }
    let piece = match grapheme.pieces.first() {
        Some(piece) => piece.clone(),
        None => return Ok(()),
    };
    if piece.bytes.start == 0 {
        return Ok(());
    }
    drop(lp);
    let run = &mut p.runs[piece.run];
    let right_text = run.text[piece.bytes.start..].to_string();
    run.text.truncate(piece.bytes.start);
    let left_id = run.id.clone();
    let right_style = run.style.clone();
    let (direct, rstyle, origin, _) = run_record(records, &left_id)
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("run {left_id} has no native record")))?;
    let revision = run_revision(records, &left_id);
    let link = run_link(records, &left_id);
    let from = run_from(records, &left_id);
    let right_id = new_id();
    p.runs.insert(piece.run + 1, TextRun { style: right_style, ..TextRun::new(right_id.clone(), right_text) });
    records.insert(right_id, Rec::Run { origin, atom: false, direct, rstyle, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision, note: None, link, from });
    Ok(())
}

// ----------------------------------------------------------------------------------------------
// Footnotes and endnotes

/// Inserts a footnote or endnote reference at grapheme `offset` of a paragraph, as Word's References > Insert Footnote (Insert
/// Endnote): a protected run in the "footnote reference" ("endnote reference") style whose record keeps the note's text (the save
/// writes the note, `footnote.rs`). Without the style in the document the run is superscript directly until the save adds the
/// style. The notes of that kind are then numbered again.
#[allow(clippy::too_many_arguments)]
fn insert_note(work: &mut State, paragraph_id: &str, offset: u32, text: &str, kind: NoteKind, styles: &StyleTable, changed: &mut Changed) -> DltResult<()> {
    let element = kind.element();
    // With Track Changes on, Word writes the reference run inside a `w:ins`, and the note's mark and text inside one `w:ins` of the
    // note (tests/word-oracle/tracked_insert_cases.py foot, end; record 425): the reference is this engine's insertion, and the
    // save writes the note's runs as one (`footnote::note_xml`).
    let revision = work.track_revisions.then(|| own_insertion(&model::now_utc()));
    validate_edit_text(text)?;
    if text.trim().is_empty() {
        return Err(DltError::invalid(format!("insert_{element} needs the text of the note")));
    }
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    LogicalParagraph::new(p).check_range(offset, offset)?;
    split_at(p, &mut work.records, offset)?;
    let at = if offset == 0 {
        0
    } else {
        let lp = LogicalParagraph::new(p);
        lp.graphemes[offset as usize - 1].pieces.last().map(|piece| piece.run + 1).unwrap_or(p.runs.len())
    };
    let note_styles = crate::footnote::note_styles(styles, kind);
    let known = note_styles.reference_known;
    let mut direct = BTreeSet::new();
    let mut style = styles.run_style(p.style_ref.as_deref(), known.then_some(note_styles.reference.as_str()), &RunProps::default());
    if !known {
        direct.insert("baseline".to_string());
        style.baseline = Some(designllm_contracts::TextBaseline::Superscript);
    }
    let run_id = new_id();
    p.runs.insert(at, TextRun { style, protected: true, ..TextRun::new(run_id.clone(), String::new()) });
    let note = match kind {
        NoteKind::Footnote => model::Footnote::New { text: text.to_string() },
        NoteKind::Endnote => model::Footnote::EndnoteNew { text: text.to_string() },
    };
    work.records.insert(
        run_id.clone(),
        Rec::Run {
            origin: None,
            atom: true,
            direct,
            rstyle: Some(note_styles.reference),
            lead: Vec::new(),
            range_starts: Vec::new(),
            range_ends: Vec::new(),
            revision,
            note: Some(note),
            link: None,
            from: None,
        },
    );
    changed.add(&run_id);
    changed.add(paragraph_id);
    renumber_notes(work, changed);
    Ok(())
}

/// The note a reference run opens; none for a reference deleted as a tracked change, which shows no number.
fn shown_note<'a>(records: &'a Records, id: &str) -> Option<&'a model::Footnote> {
    match records.get(id) {
        Some(Rec::Run { revision: Some(Revision::Deleted { .. }), .. }) => None,
        Some(Rec::Run { note, .. }) => note.as_ref(),
        _ => None,
    }
}

/// The footnote and endnote reference runs of the document, in document order.
fn note_runs(work: &State) -> Vec<Id> {
    let mut out = Vec::new();
    designllm_flow::tree::for_each_paragraph(&work.document, |p| {
        out.extend(p.runs.iter().filter(|r| shown_note(&work.records, &r.id).is_some()).map(|r| r.id.clone()));
    });
    out
}

/// Numbers the footnote references 1, 2, ... and the endnote references i, ii, ... in document order, as Word shows them (and
/// as `parse` reads them back).
fn renumber_notes(work: &mut State, changed: &mut Changed) {
    let records = &work.records;
    let mut numbers: BTreeMap<NoteKind, u32> = BTreeMap::new();
    let mut renumbered = Vec::new();
    designllm_flow::tree::for_each_paragraph_mut(&mut work.document, |p| {
        for run in p.runs.iter_mut() {
            if let Some(note) = shown_note(records, &run.id) {
                let kind = note.kind();
                let number = numbers.entry(kind).or_default();
                *number += 1;
                let shown = kind.number(*number);
                if run.text != shown {
                    run.text = shown;
                    renumbered.push(run.id.clone());
                    renumbered.push(p.id.clone());
                }
            }
        }
    });
    for id in renumbered {
        changed.add(&id);
    }
}

// ----------------------------------------------------------------------------------------------
// Text

fn replace_text(work: &mut State, range: &TextRange, text: &str, changed: &mut Changed) -> DltResult<()> {
    if work.track_revisions {
        return replace_text_tracked(work, range, text, changed);
    }
    validate_edit_text(text)?;
    let p = find_paragraph_mut(&mut work.document, &range.paragraph_id)
        .ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
    // Runs of an insertion that the range touches are split at its edges, so each one is inside or outside the range (184).
    if touches_insertion(p, &work.records, range) {
        split_at(p, &mut work.records, range.start)?;
        split_at(p, &mut work.records, range.end)?;
    }
    // A picture, a field, a link or a note reference in the range goes whole, as Word deletes it with the text around it or
    // alone with Delete (record 410). Its leading markers stay, on the run after it.
    let range = &remove_atoms_in_range(p, &mut work.records, range, changed)?;
    // Word's own fields (410b): a deletion of a whole result deletes the field with it; text typed at a field's edge goes
    // outside the field.
    if range.start < range.end && crate::field_keys::delete_covered_fields(p, &mut work.records, range.start, range.end) {
        changed.add(&p.id.clone());
    }
    let field_point = if range.start == range.end && !text.is_empty() {
        crate::field_keys::field_insertion(p, &mut work.records, range.start, new_run_like)?
    } else {
        None
    };
    if let Some((run, _)) = field_point {
        changed.add(&p.runs[run].id.clone());
    }
    let (mut spans, mut target, new_run_at) = {
        let lp = LogicalParagraph::new(p);
        lp.check_range(range.start, range.end)?;
        if lp.range_has_protected(range.start, range.end) {
            return Err(unsupported_with(
                diag::PROTECTED_INLINE,
                "the range contains a protected inline object; text edits cannot change it",
                Some(&range.paragraph_id),
            ));
        }
        let spans = lp.text_spans(range.start, range.end)?;
        if spans.is_empty() && text.is_empty() {
            return Ok(());
        }
        match spans.first() {
            Some(first) => (spans.clone(), (first.run, first.bytes.start), None),
            None => match field_point.or_else(|| lp.insertion_point(range.start).and_then(|point| after_link_end(p, &work.records, &lp, range.start, point))) {
                Some(point) => (spans.clone(), point, None),
                None => {
                    // No adjacent plain run, or the paragraph ends with a link.
                    let at = if range.start == 0 {
                        0
                    } else if range.start == lp.len() {
                        // A link may still contain invisible runs after its last visible character.
                        p.runs.len()
                    } else {
                        lp.graphemes[range.start as usize - 1].pieces.last().map(|piece| piece.run + 1).unwrap_or(0)
                    };
                    (spans.clone(), (at, 0), Some(at))
                }
            },
        }
    };
    // Bookmark markers right after the text the caret follows (419): Word types after them, in that text's formatting (a
    // bookmark that ends there stays without the new text, one that starts there takes it). Text typed at a run's start
    // already goes after the run's leading markers.
    if spans.is_empty() && new_run_at.is_none() && field_point.is_none() && !text.is_empty() {
        let (run, byte) = target;
        if byte == p.runs[run].text.len() && run_link(&work.records, &p.runs[run].id).is_none() {
            let marks = take_leading_bookmarks(p, &mut work.records, run + 1);
            if !marks.is_empty() {
                changed.add(&p.runs.get(run + 1).map_or_else(|| p.id.clone(), |next| next.id.clone()));
                insert_edge_run(p, &mut work.records, run, run + 1, marks, Vec::new(), changed);
                target = (run + 1, 0);
            }
        }
    }
    // Comment range edges (cmt/notrack/start, end, whole; 183): the new text stays outside a range that the edit does not
    // cover. Without the rule the text goes inside the range, where the edit's first run is.
    if new_run_at.is_none() && !text.is_empty() {
        let (starts, ends) = range_edges(p, &work.records, &spans);
        if starts && ends {
            // The edit covers the whole comment range: its start and end leave the document with the removed text.
            let (first, last) = (spans[0].run, spans[spans.len() - 1].run);
            let after = p.runs[last + 1].id.clone();
            take_range_marks(&mut work.records, &p.runs[first].id, true);
            take_range_marks(&mut work.records, &after, false);
            changed.add(&p.runs[first].id);
            changed.add(&after);
        } else if starts {
            // The new run goes in front of the start marker, which stays with the run after it.
            let first = spans[0].run;
            insert_edge_run(p, &mut work.records, first, first, Vec::new(), Vec::new(), changed);
            for piece in spans.iter_mut() {
                piece.run += 1;
            }
            target = (first, 0);
        } else if ends {
            // The new run goes after the end markers of the run after the edit.
            let last = spans[spans.len() - 1].run;
            let next = last + 1;
            let (lead, range_ends) = take_range_end_marks(&mut work.records, &p.runs[next].id);
            insert_edge_run(p, &mut work.records, last, next, lead, range_ends, changed);
            target = (next, 0);
        }
    }
    // Untracked text is plain: it never joins another author's insertion (184, R6). The run it would join gets a plain
    // run beside it instead.
    let new_run_at = match new_run_at {
        None if !text.is_empty() && from_insertion(&work.records, &p.runs[target.0].id) => {
            let neighbour = target.0;
            let at = if spans.is_empty() && target.1 > 0 { neighbour + 1 } else { neighbour };
            insert_edge_run(p, &mut work.records, neighbour, at, Vec::new(), Vec::new(), changed);
            if !spans.is_empty() {
                for piece in spans.iter_mut() {
                    if piece.run >= at {
                        piece.run += 1;
                    }
                }
            }
            target = (at, 0);
            None
        }
        other => other,
    };
    let nonempty_before: BTreeSet<Id> = p.runs.iter().filter(|r| !r.protected && !r.text.is_empty()).map(|r| r.id.clone()).collect();
    if let Some(at) = new_run_at {
        let (style, direct, rstyle, _) = format_of(p, &work.records, Some(at.saturating_sub(1)));
        let lead = take_leading_bookmarks(p, &mut work.records, at);
        let run_id = new_id();
        p.runs.insert(at, TextRun { style, ..TextRun::new(run_id.clone(), String::new()) });
        work.records.insert(run_id.clone(), Rec::Run { origin: None, atom: false, direct, rstyle, lead, range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None });
        changed.add(&run_id);
    }
    for piece in spans.iter().rev() {
        let run = &mut p.runs[piece.run];
        run.text.replace_range(piece.bytes.clone(), "");
    }
    let (target_run, target_byte) = target;
    let target_id = {
        let run = &mut p.runs[target_run];
        run.text.insert_str(target_byte, text);
        run.id.clone()
    };
    changed.add(&target_id);
    for piece in &spans {
        let id = p.runs[piece.run].id.clone();
        changed.add(&id);
    }
    // Remove runs that this edit emptied (not the target, not protected, not already empty). An insertion of another author
    // emptied with no text to go in its place is removed too: an empty run would leave an empty insertion (184).
    // A link's run emptied with no text to go in its place goes too: an empty run would leave an empty `w:hyperlink` (411).
    let target_leaves = !text.is_empty()
        || (!from_insertion(&work.records, &p.runs[target_run].id) && run_link(&work.records, &p.runs[target_run].id).is_none());
    let emptied: Vec<usize> = p
        .runs
        .iter()
        .enumerate()
        .filter(|(i, r)| !r.protected && r.text.is_empty() && nonempty_before.contains(&r.id) && (*i != target_run || !target_leaves))
        .map(|(i, _)| i)
        .collect();
    let mut removed_ids = Vec::new();
    for index in emptied.into_iter().rev() {
        removed_ids.push(p.runs[index].id.clone());
        drop_run(p, &mut work.records, index)?;
    }
    let paragraph_id = p.id.clone();
    for id in removed_ids {
        changed.add(&id);
    }
    changed.add(&paragraph_id);
    Ok(())
}

/// Where text typed at grapheme boundary `at` goes when `point` (the end of the text before it) is the end of a link: at the
/// start of the text after it, outside the link, as Word puts it (`ALM|B` typed X gives `ALM` linked, `XB` not; measured,
/// `tests/word-oracle/inline_object_keys.py`, record 410). At paragraph end Word makes a new run in the last character's style.
fn after_link_end(p: &Paragraph, records: &Records, lp: &LogicalParagraph, at: u32, point: (usize, usize)) -> Option<(usize, usize)> {
    let (run, byte) = point;
    let link = run_link(records, &p.runs[run].id);
    if link.is_none() || byte != p.runs[run].text.len() {
        return Some(point);
    }
    match lp.graphemes.get(at as usize).filter(|next| !next.protected).and_then(|next| next.pieces.first()) {
        Some(piece) if run_link(records, &p.runs[piece.run].id).is_none() => Some((piece.run, piece.bytes.start)),
        None if at == lp.len() => None,
        _ => Some(point),
    }
}

/// An empty text run with the formatting of `source` (its direct formatting and character style when it is a text run), outside
/// any link, for text typed at a field's edge (410b).
fn new_run_like(records: &Records, source: &TextRun) -> (TextRun, Rec) {
    let (direct, rstyle) = match run_record(records, &source.id) {
        Some((direct, rstyle, _, false)) => (direct, rstyle),
        _ => (BTreeSet::new(), None),
    };
    let run = TextRun { style: source.style.clone(), ..TextRun::new(new_id(), String::new()) };
    let record = Rec::Run { origin: None, atom: false, direct, rstyle, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None };
    (run, record)
}

/// Removes the protected atoms in `range` (each one grapheme) and returns the range of what is left of it. The atoms' leading
/// markers (bookmarks, comment ranges, field characters) move to the run after them (`drop_run`).
fn remove_atoms_in_range(p: &mut Paragraph, records: &mut Records, range: &TextRange, changed: &mut Changed) -> DltResult<TextRange> {
    let atoms: Vec<usize> = {
        let lp = LogicalParagraph::new(p);
        lp.check_range(range.start, range.end)?;
        lp.graphemes[range.start as usize..range.end as usize]
            .iter()
            .filter(|grapheme| grapheme.protected)
            .filter_map(|grapheme| grapheme.pieces.first().map(|piece| piece.run))
            .collect()
    };
    for &index in atoms.iter().rev() {
        changed.add(&p.runs[index].id.clone());
        drop_run(p, records, index)?;
    }
    if !atoms.is_empty() {
        changed.add(&p.id.clone());
    }
    Ok(TextRange { paragraph_id: range.paragraph_id.clone(), start: range.start, end: range.end - atoms.len() as u32 })
}

/// Whether an untracked edit of `spans` starts at a comment range start (in front of its first run's text) and whether the
/// run after the edit has a comment range end in front of it.
fn range_edges(p: &Paragraph, records: &Records, spans: &[designllm_flow::RunPiece]) -> (bool, bool) {
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else { return (false, false) };
    let starts = first.bytes.start == 0 && range_marks(records, &p.runs[first.run].id).0;
    let ends = last.bytes.end == p.runs[last.run].text.len()
        && p.runs.get(last.run + 1).is_some_and(|next| range_marks(records, &next.id).1);
    (starts, ends)
}

/// Whether a run's leading markers include a comment range start, and whether they include a comment range end.
fn range_marks(records: &Records, id: &str) -> (bool, bool) {
    match records.get(id) {
        Some(Rec::Run { range_starts, range_ends, .. }) => (!range_starts.is_empty(), !range_ends.is_empty()),
        _ => (false, false),
    }
}

/// Takes the comment range starts (`starts`) or ends out of a run's leading markers. The markers leave the document.
fn take_range_marks(records: &mut Records, id: &str, starts: bool) {
    if let Some(Rec::Run { lead, range_starts, range_ends, .. }) = records.get_mut(id) {
        let taken = if starts { std::mem::take(range_starts) } else { std::mem::take(range_ends) };
        lead.retain(|index| !taken.contains(index));
    }
}

/// Takes the comment range ends out of a run's leading markers and returns them with their indices, in order, for the
/// run that the new text goes in front of.
fn take_range_end_marks(records: &mut Records, id: &str) -> (Vec<usize>, Vec<usize>) {
    match records.get_mut(id) {
        Some(Rec::Run { lead, range_ends, .. }) => {
            let ends = std::mem::take(range_ends);
            lead.retain(|index| !ends.contains(index));
            (ends.clone(), ends)
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// Takes the bookmark markers that stand first in front of run `at` (its leading markers, or the paragraph's tail when `at` is
/// past the last run), up to the first marker that is not a bookmark, for the run of text typed there: Word types after
/// bookmark markers (419, `tests/word-oracle/empty_bookmark_typing.py`).
fn take_leading_bookmarks(p: &Paragraph, records: &mut Records, at: usize) -> Vec<usize> {
    let bookmarks = match records.get(&p.id) {
        Some(Rec::Paragraph { bookmarks, .. }) if !bookmarks.is_empty() => bookmarks.clone(),
        _ => return Vec::new(),
    };
    let marks = match p.runs.get(at) {
        Some(run) => match records.get_mut(&run.id) {
            Some(Rec::Run { lead, .. }) => lead,
            _ => return Vec::new(),
        },
        None => match records.get_mut(&p.id) {
            Some(Rec::Paragraph { tail, .. }) => tail,
            _ => return Vec::new(),
        },
    };
    let taken = marks.iter().take_while(|index| bookmarks.contains(index)).count();
    marks.drain(..taken).collect()
}

/// Inserts an empty run in front of run `index`, in the formatting of run `neighbour`, carrying the given leading markers. The
/// new run takes the text of the edit.
fn insert_edge_run(p: &mut Paragraph, records: &mut Records, neighbour: usize, index: usize, lead: Vec<usize>, range_ends: Vec<usize>, changed: &mut Changed) {
    let id_of_neighbour = p.runs[neighbour].id.clone();
    let style = p.runs[neighbour].style.clone();
    let (direct, rstyle, origin) = match run_record(records, &id_of_neighbour) {
        Some((direct, rstyle, origin, false)) => (direct, rstyle, origin_outside_insertion(records, &id_of_neighbour, origin)),
        _ => (BTreeSet::new(), None, None),
    };
    let link = origin.and(run_link(records, &id_of_neighbour));
    let from = origin.and(run_from(records, &id_of_neighbour));
    let run_id = new_id();
    p.runs.insert(index, TextRun { style, ..TextRun::new(run_id.clone(), String::new()) });
    records.insert(
        run_id.clone(),
        Rec::Run { origin, atom: false, direct, rstyle, lead, range_starts: Vec::new(), range_ends, revision: None, note: None, link, from },
    );
    changed.add(&run_id);
}

/// Replaces text as a tracked change: the removed text is written as `w:del`, the new text as `w:ins`. A run that this
/// session inserted is removed outright, as Word does. Any other removed run becomes a deletion: it has no visible text
/// in the model, and its removed text stays in its record for the writer.
fn replace_text_tracked(work: &mut State, range: &TextRange, text: &str, changed: &mut Changed) -> DltResult<()> {
    validate_edit_text(text)?;
    let date = model::now_utc();
    let p = find_paragraph_mut(&mut work.document, &range.paragraph_id)
        .ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
    // Word deletes a field the range takes whole inside one `w:del` (its characters, its code as `w:delInstrText` and its
    // result), and a link it takes whole as a deleted `HYPERLINK` field (record 414b, `tracked_object_delete.py`,
    // `tracked_field_forms.py`): the field's characters are marked here, and the save writes the link as a field. What Word does
    // to a range that only crosses a field's edge and to a field or link that already holds a tracked change is not measured;
    // those are refused and nothing changes. Text typed over a range that takes a field or link whole is an insertion beside
    // that one deletion; typed over exactly a link it stays in the link (office tracked_note_and_replace_cases).
    let fields = crate::field_keys::covered_fields(p, &work.records, range.start, range.end);
    let links = links_taken(p, &work.records, range.start, range.end);
    let refused = if crate::field_keys::deletion_cuts_field(p, &work.records, range.start, range.end) {
        Some("part of a field cannot be deleted as a tracked change")
    } else if fields.iter().any(|field| !field_takes_tracked(p, &work.records, field)) || links.iter().any(|link| !link_takes_tracked(p, &work.records, link)) {
        Some("a field or link that holds a tracked change or shows its code cannot be deleted whole as a tracked change")
    } else {
        None
    };
    if let Some(what) = refused {
        return Err(unsupported_with(
            diag::PROTECTED_INLINE,
            format!("{what} yet; turn Track Changes off to do it"),
            Some(&range.paragraph_id),
        ));
    }
    let over_link = !text.is_empty() && fields.is_empty() && links.len() == 1 && range_is_in_link(p, &work.records, range, &links[0]);
    // The new text goes before the begin of a field it is typed over, and takes the formatting of the text around the range: a
    // field's begin and a link's have none of the result's (Word's `w:noProof`, the style Hyperlink).
    let field_begin = fields.first().and_then(|field| p.runs.get(field.begin_run)).map(|run| run.id.clone());
    let replace_object = !text.is_empty() && !over_link && (!fields.is_empty() || !links.is_empty());
    let around = if replace_object { text_beside(p, &work.records, range) } else { None };
    if !fields.is_empty() {
        crate::field_keys::delete_fields_tracked(p, &mut work.records, &fields, &date);
        changed.add(&p.id.clone());
    }
    let (taken, deleted_atoms) = delete_atoms_tracked(p, &mut work.records, range, &date, changed)?;
    let range = &TextRange { paragraph_id: range.paragraph_id.clone(), start: range.start, end: range.end - taken };
    // Run boundaries at both ends of the range, so that every removed piece is one whole run.
    split_at(p, &mut work.records, range.start)?;
    split_at(p, &mut work.records, range.end)?;
    let spans = LogicalParagraph::new(p).text_spans(range.start, range.end)?;
    if spans.is_empty() && text.is_empty() {
        return Ok(());
    }
    if let Some(piece) = spans.iter().find(|piece| piece.bytes != (0..p.runs[piece.run].text.len())) {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("removed text of run {} is not a whole run", p.runs[piece.run].id)));
    }
    // The insertion point: the run that starts at the range start (or the end of the paragraph).
    let point = LogicalParagraph::new(p)
        .graphemes
        .get(range.start as usize)
        .and_then(|g| g.pieces.first())
        .map(|piece| piece.run)
        .unwrap_or(p.runs.len());
    let first_removed = spans.first().map(|piece| piece.run);
    let source = first_removed.or(if point > 0 { Some(point - 1) } else if point < p.runs.len() { Some(point) } else { None });
    // Without surrounding text Word uses the paragraph defaults, not the field result's direct formatting.
    let source = if replace_object && first_removed.is_none_or(|index| starts_object(p, &work.records, index, field_begin.as_deref())) {
        around.and_then(|id| p.runs.iter().position(|run| run.id == id))
    } else {
        source
    };
    let source = formatting_source(p, &work.records, source);
    let (style, direct, rstyle, origin) = format_of(p, &work.records, source);
    // End, then typing, keeps the last character's formatting outside its hyperlink (410).
    let neighbour = source.map(|i| &p.runs[i].id);
    let linked = neighbour.and_then(|id| run_link(&work.records, id));
    let at_link_end = spans.is_empty() && point == p.runs.len() && linked.is_some();
    let origin = origin.filter(|_| !at_link_end);
    let link = origin.and(linked);
    let from = origin.and(neighbour.and_then(|id| run_from(&work.records, id)));
    // Removed runs, last to first, so earlier indices stay valid.
    let mut first_deleted: Option<Id> = None;
    for piece in spans.iter().rev() {
        let id = p.runs[piece.run].id.clone();
        // Text this engine's author inserted is removed outright, as Word does (R7). Another author's insertion is kept and its
        // removed text is a deletion inside it (R5).
        match run_revision(&work.records, &id) {
            Some(Revision::Inserted { ref author, .. }) if author == model::REVISION_AUTHOR => drop_run(p, &mut work.records, piece.run)?,
            other => {
                let within = other.as_ref().and_then(|revision| revision.source().cloned());
                let removed = std::mem::take(&mut p.runs[piece.run].text);
                let Some(Rec::Run { revision, .. }) = work.records.get_mut(&id) else {
                    return Err(DltError::new(ErrorCode::IntegrityError, format!("run {id} has no native record")));
                };
                *revision = Some(Revision::Deleted { date: date.clone(), text: removed, within, id: None });
                // Spans run last to first, so the last assignment is the first deletion in document order.
                first_deleted = Some(id.clone());
            }
        }
        changed.add(&id);
    }
    // New text goes before the first deletion: Word writes the insertion ahead of the deletion (w:ins, then w:del). A deleted
    // object counts (record 414).
    let first_deleted = first_deleted.into_iter().chain(deleted_atoms).chain(field_begin.filter(|_| !text.is_empty())).filter_map(|id| p.runs.iter().position(|r| r.id == id)).min();
    let insert_at = match first_deleted {
        Some(index) => index,
        None => first_removed.unwrap_or(point),
    };
    if !text.is_empty() {
        // Typed text goes after the bookmark markers where it is typed, as Word types it (419).
        let lead = if spans.is_empty() && first_deleted.is_none() && link.is_none() {
            take_leading_bookmarks(p, &mut work.records, insert_at)
        } else {
            Vec::new()
        };
        let run_id = new_id();
        p.runs.insert(insert_at, TextRun { style, ..TextRun::new(run_id.clone(), text.to_string()) });
        work.records.insert(
            run_id.clone(),
            Rec::Run {
                origin,
                atom: false,
                direct,
                rstyle,
                lead,
                range_starts: Vec::new(),
                range_ends: Vec::new(),
                revision: Some(Revision::Inserted { date, author: model::REVISION_AUTHOR.to_string(), source: None }), note: None,
                link,
                from,
            },
        );
        changed.add(&run_id);
    }
    changed.add(&range.paragraph_id);
    Ok(())
}

/// Whether the shown text of `link` is exactly the range.
fn range_is_in_link(p: &Paragraph, records: &Records, range: &TextRange, link: &LinkKey) -> bool {
    let lp = LogicalParagraph::new(p);
    p.runs.iter().enumerate().all(|(index, run)| {
        let (first, last) = lp.run_range(index);
        first >= last || last <= range.start || range.end <= first || link_of(records, &run.id).as_ref() == Some(link)
    })
}

/// The link of a run.
fn link_of(records: &Records, id: &str) -> Option<LinkKey> {
    match records.get(id) {
        Some(Rec::Run { origin: Some(origin), link: Some(_), from, .. }) => Some((*origin, from.clone())),
        _ => None,
    }
}

/// The text run nearest to the range, the one before it first, that is in no link and no field: the text typed over the range is
/// formatted as it is.
fn text_beside(p: &Paragraph, records: &Records, range: &TextRange) -> Option<Id> {
    let lp = LogicalParagraph::new(p);
    let results = crate::field_keys::field_results(p, records);
    let plain = |index: &usize| {
        let run = &p.runs[*index];
        let (first, last) = lp.run_range(*index);
        first < last && !run.protected && link_of(records, &run.id).is_none() && !results.iter().any(|field| field.graphemes.start <= first && last <= field.graphemes.end)
    };
    let before = (0..p.runs.len()).rev().filter(|index| lp.run_range(*index).0 < range.start).find(plain);
    let after = || (0..p.runs.len()).filter(|index| lp.run_range(*index).1 > range.end).find(plain);
    before.or_else(after).map(|index| p.runs[index].id.clone())
}

/// Whether the removed text that starts at run `index` starts with a link or with the field that begins at the run `begin`.
fn starts_object(p: &Paragraph, records: &Records, index: usize, begin: Option<&str>) -> bool {
    link_of(records, &p.runs[index].id).is_some() || begin.and_then(|id| p.runs.iter().position(|run| run.id == id)).is_some_and(|begin| begin <= index)
}

/// A `w:hyperlink` of a paragraph: its child index and the element it is a child of when that is not the paragraph (a copy, 395).
type LinkKey = (usize, Option<Vec<usize>>);

/// The links all of whose shown text lies in graphemes `[start, end)` (record 414): a deletion of that range takes them whole.
/// A deletion of part of a link leaves the link and goes on.
fn links_taken(p: &Paragraph, records: &Records, start: u32, end: u32) -> Vec<LinkKey> {
    if start >= end {
        return Vec::new();
    }
    let lp = LogicalParagraph::new(p);
    let mut links: BTreeMap<LinkKey, (u32, u32)> = BTreeMap::new();
    for (index, run) in p.runs.iter().enumerate() {
        let Some(Rec::Run { origin: Some(origin), link: Some(_), from, .. }) = records.get(&run.id) else { continue };
        let (first, last) = lp.run_range(index);
        if first < last {
            let span = links.entry((*origin, from.clone())).or_insert((first, last));
            *span = (span.0.min(first), span.1.max(last));
        }
    }
    links.into_iter().filter(|(_, (first, last))| start <= *first && *last <= end).map(|(key, _)| key).collect()
}

/// Whether a run can go in a tracked deletion of the whole field or link it belongs to (414b): it has no tracked change, or
/// it is text this engine's author inserted (removed outright). A run deleted before, or another author's insertion, would split
/// the one `w:del` Word writes around the field.
fn plain_or_own_insertion(records: &Records, id: &str) -> bool {
    match records.get(id) {
        Some(Rec::Run { revision: None, .. }) => true,
        Some(Rec::Run { revision: Some(Revision::Inserted { author, source: None, .. }), .. }) => author == model::REVISION_AUTHOR,
        _ => false,
    }
}

/// Whether a field the range takes whole can be deleted as one tracked change: its code shows no text, and every run from its
/// begin to its end is plain or this engine's insertion.
fn field_takes_tracked(p: &Paragraph, records: &Records, field: &crate::field_keys::FieldResult) -> bool {
    let lp = LogicalParagraph::new(p);
    lp.run_start_index(field.begin_run) == field.graphemes.start
        && p.runs[field.begin_run..field.end_run.min(p.runs.len())].iter().all(|run| plain_or_own_insertion(records, &run.id))
}

/// Whether a link the range takes whole can be deleted as one tracked change: every run of it is plain or this engine's
/// insertion, and it holds no deletion of another author (424, an atom).
fn link_takes_tracked(p: &Paragraph, records: &Records, link: &LinkKey) -> bool {
    p.runs.iter().all(|run| match records.get(&run.id) {
        Some(Rec::Run { origin: Some(origin), link: Some(_), from, atom, .. }) if (*origin, from.clone()) == *link => !*atom && plain_or_own_insertion(records, &run.id),
        _ => true,
    })
}

/// Deletes the protected atoms in `range` as a tracked change (record 414): each one becomes a deleted run that shows nothing
/// (not protected, no text) and keeps its record, which the writer writes inside `w:del` (Word, `tracked_object_delete.py`:
/// `<w:del><w:r><w:drawing/></w:r></w:del>`). An atom this engine's author inserted is removed outright, as its text is. A note
/// reference is one: the save marks its note as deleted too (`footnote::mark_deleted`). Returns how many graphemes the atoms were, and the ids of the atoms now deleted.
fn delete_atoms_tracked(p: &mut Paragraph, records: &mut Records, range: &TextRange, date: &str, changed: &mut Changed) -> DltResult<(u32, Vec<Id>)> {
    let atoms: Vec<usize> = {
        let lp = LogicalParagraph::new(p);
        lp.check_range(range.start, range.end)?;
        lp.graphemes[range.start as usize..range.end as usize]
            .iter()
            .filter(|grapheme| grapheme.protected)
            .filter_map(|grapheme| grapheme.pieces.first().map(|piece| piece.run))
            .collect()
    };
    let mut deleted = Vec::new();
    for &index in atoms.iter().rev() {
        let id = p.runs[index].id.clone();
        changed.add(&id);
        match records.get_mut(&id) {
            Some(Rec::Run { revision: Some(Revision::Inserted { author, .. }), .. }) if author == model::REVISION_AUTHOR => drop_run(p, records, index)?,
            Some(Rec::Run { atom: true, revision: revision @ None, .. }) => {
                let shown = std::mem::take(&mut p.runs[index].text);
                p.runs[index].protected = false;
                *revision = Some(Revision::Deleted { date: date.to_string(), text: shown, within: None, id: None });
                deleted.push(id);
            }
            _ => {
                return Err(unsupported_with(
                    diag::PROTECTED_INLINE,
                    "the range contains a protected inline object that cannot be deleted as a tracked change",
                    Some(&range.paragraph_id),
                ))
            }
        }
    }
    if !atoms.is_empty() {
        changed.add(&p.id.clone());
    }
    Ok((atoms.len() as u32, deleted))
}

/// The index of a run among the runs of its `w:hyperlink` (353), if it is a link's run.
fn run_link(records: &Records, id: &str) -> Option<usize> {
    match records.get(id) {
        Some(Rec::Run { link, .. }) => *link,
        _ => None,
    }
}

/// The tracked change of a run record, if any.
fn run_revision(records: &Records, id: &str) -> Option<Revision> {
    match records.get(id) {
        Some(Rec::Run { revision, .. }) => revision.clone(),
        _ => None,
    }
}

/// The revision of text this engine inserts: its own author, no source.
pub(crate) fn own_insertion(date: &str) -> Revision {
    Revision::Inserted { date: date.to_string(), author: model::REVISION_AUTHOR.to_string(), source: None }
}

/// Whether a run holds text of an insertion that was parsed from the file (its `Revision::source`). Its text is edited as
/// another author's text (184).
fn from_insertion(records: &Records, id: &str) -> bool {
    matches!(records.get(id), Some(Rec::Run { revision: Some(revision), .. }) if revision.source().is_some())
}

/// The original element a run takes its formatting from. A run of an insertion takes it from its own `w:r` inside the
/// `w:ins` (see `Source::child`), so a run outside any insertion that copies its formatting gets none. A link's run inside an
/// insertion (424) keeps its origin, the `w:hyperlink`: a run beside it stays in the link and takes its `w:r` by its link index.
fn origin_outside_insertion(records: &Records, id: &str, origin: Option<usize>) -> Option<usize> {
    if from_insertion(records, id) && run_link(records, id).is_none() {
        None
    } else {
        origin
    }
}

/// Whether `[start, end]` of paragraph `p` touches a run of an insertion parsed from the file.
fn touches_insertion(p: &Paragraph, records: &Records, range: &TextRange) -> bool {
    let lp = LogicalParagraph::new(p);
    p.runs.iter().enumerate().any(|(index, run)| {
        from_insertion(records, &run.id) && {
            let (start, end) = lp.run_range(index);
            start <= range.end && range.start <= end
        }
    })
}

/// The run a new run at run `index` takes its formatting and link from: that run, or, when it is another author's deletion
/// inside a link (424, an atom that shows nothing and has no `w:r` of its own), the link's run before it (at the link's start,
/// after it).
fn formatting_source(p: &Paragraph, records: &Records, index: Option<usize>) -> Option<usize> {
    let kept_deletion = |i: usize| p.runs[i].text.is_empty() && matches!(records.get(&p.runs[i].id), Some(Rec::Run { atom: true, link: Some(_), .. }));
    index.filter(|i| *i < p.runs.len()).map(|i| {
        if !kept_deletion(i) {
            return i;
        }
        let link = |j: usize| match records.get(&p.runs[j].id) {
            Some(Rec::Run { origin, link: Some(_), from, .. }) => Some((*origin, from.clone())),
            _ => None,
        };
        let key = link(i);
        let same = |j: &usize| link(*j) == key && !kept_deletion(*j);
        (0..i).rev().find(same).or_else(|| (i + 1..p.runs.len()).find(same)).unwrap_or(i)
    })
}

/// Formatting a new run takes from the run at `index`: its style and, for a plain run of the original document, its
/// direct formatting, character style and origin.
fn format_of(p: &Paragraph, records: &Records, index: Option<usize>) -> (Style, BTreeSet<String>, Option<String>, Option<usize>) {
    let Some(run) = formatting_source(p, records, index).and_then(|i| p.runs.get(i)) else {
        return (Style::default(), BTreeSet::new(), None, None);
    };
    match (run.protected, run_record(records, &run.id)) {
        (false, Some((direct, rstyle, origin, false))) => (run.style.clone(), direct, rstyle, origin_outside_insertion(records, &run.id, origin)),
        _ => (run.style.clone(), BTreeSet::new(), None, None),
    }
}

fn set_text(work: &mut State, node_id: &str, text: &str, changed: &mut Changed) -> DltResult<()> {
    validate_edit_text(text)?;
    let p = find_paragraph_mut(&mut work.document, node_id)
        .ok_or_else(|| unsupported_with(diag::PROTECTED_INLINE, format!("set_text targets a paragraph; {node_id} is not one"), Some(&node_id.to_string())))?;
    if p.runs.iter().any(|r| r.protected) {
        // Whole-paragraph replacement would delete the protected inline content (the G0 failure mode).
        return Err(unsupported_with(
            diag::PROTECTED_INLINE,
            format!("paragraph {node_id} contains protected inline content; replace a text range that leaves it in place"),
            Some(&node_id.to_string()),
        ));
    }
    let paragraph_id = p.id.clone();
    if work.track_revisions {
        let end = LogicalParagraph::new(p).len();
        return replace_text_tracked(work, &TextRange { paragraph_id, start: 0, end }, text, changed);
    }
    // The whole text is replaced, so the markers of the paragraph leave the model with it. The writer writes back those
    // that stay in the document, and a comment whose markers all leave is removed with its entry.
    let mut removed = Vec::new();
    for run in p.runs.iter().skip(1) {
        removed.push(run.id.clone());
    }
    for id in &removed {
        work.records.remove(id);
    }
    if p.runs.is_empty() {
        let run_id = new_id();
        p.runs.push(TextRun::new(run_id.clone(), String::new()));
        work.records.insert(run_id.clone(), Rec::Run { origin: None, atom: false, direct: BTreeSet::new(), rstyle: None, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None });
        changed.add(&run_id);
    }
    p.runs.truncate(1);
    let first_id = p.runs[0].id.clone();
    p.runs[0].text = text.to_string();
    // The new text is plain: the first run may have been another author's insertion, which the new text does not join (184).
    let inserted = from_insertion(&work.records, &first_id);
    if let Some(Rec::Run { lead, range_starts, range_ends, origin, revision, .. }) = work.records.get_mut(&first_id) {
        lead.clear();
        range_starts.clear();
        range_ends.clear();
        if inserted {
            *origin = None;
            *revision = None;
        }
    }
    if let Some(Rec::Paragraph { tail, .. }) = work.records.get_mut(&paragraph_id) {
        tail.clear();
    }
    for id in removed {
        changed.add(&id);
    }
    changed.add(&first_id);
    changed.add(&paragraph_id);
    Ok(())
}

// ----------------------------------------------------------------------------------------------
// Styles

/// Model color (#RRGGBB) from a request value; the file stores RRGGBB.
fn model_color(value: &str) -> DltResult<String> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(format!("#{}", hex.to_ascii_uppercase()))
    } else {
        Err(DltError::invalid(format!("color must be #RRGGBB, got {value:?}")))
    }
}

/// Rejects patch fields that have no DOCX meaning on text.
fn check_text_patch(patch: &StylePatch) -> DltResult<()> {
    if patch.stroke.is_some() || patch.stroke_width.is_some() {
        return Err(DltError::unsupported("stroke and stroke width do not apply to DOCX text"));
    }
    // The fill of text is its highlight, which Word limits to sixteen colours.
    if let Some(fill) = &patch.fill {
        let color = model_color(fill)?;
        if crate::props::highlight_file(&color).is_none() {
            return Err(DltError::unsupported(format!("text fill {fill} is not one of Word's highlight colours")));
        }
    }
    if let Some(size) = patch.font_size {
        if size <= 0 || size > 1_000 * EMU_PER_PT {
            return Err(DltError::invalid("Font size must be positive and at most 1000 pt"));
        }
    }
    for family in [&patch.font_family, &patch.east_asia_family].into_iter().flatten() {
        if family.trim().is_empty() || family.chars().any(|c| c.is_control()) {
            return Err(DltError::invalid("Font family must be a non-empty name without control characters"));
        }
    }
    if let Some(color) = &patch.color {
        model_color(color)?;
    }
    Ok(())
}

/// Stores the patch on a run and records the fields as direct formatting.
fn apply_run_patch(
    work: &mut State,
    run_index: usize,
    p_id: &str,
    patch: &StylePatch,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    let p = find_paragraph_mut(&mut work.document, p_id).ok_or_else(|| not_found("Paragraph", p_id))?;
    let run = &mut p.runs[run_index];
    let run_id = run.id.clone();
    let mut names: Vec<&str> = Vec::new();
    // Word's 글꼴 box: a Latin font is the Latin face and the complex-script one (`font_cs`); a Korean font sets the East
    // Asian face too and leaves `w:cs` (bugs/docx-font-slots.md).
    let mut dropped: Vec<&str> = Vec::new();
    if let Some(v) = &patch.font_family {
        run.style.font_family = v.clone();
        names.push("font_family");
        if patch.east_asia_family.is_none() {
            names.push("font_cs");
        } else {
            dropped.push("font_cs");
        }
    }
    if let Some(v) = &patch.east_asia_family {
        run.style.east_asia_family = Some(v.clone());
        names.push("east_asia_family");
    }
    if let Some(v) = patch.font_size {
        let (_, applied) = units::to_half_points(v)?;
        if applied != v {
            diagnostics.push(diag::rounding("font_size", v, applied, "half-point", Some(&run_id)));
        }
        run.style.font_size = applied;
        names.push("font_size");
    }
    if let Some(v) = &patch.color {
        run.style.color = model_color(v)?;
        names.push("color");
    }
    if let Some(v) = patch.bold {
        run.style.bold = v;
        names.push("bold");
    }
    if let Some(v) = patch.italic {
        run.style.italic = v;
        names.push("italic");
    }
    if let Some(v) = patch.baseline {
        run.style.baseline = Some(v);
        names.push("baseline");
    }
    if let Some(v) = &patch.fill {
        // Checked by `check_text_patch`: a Word highlight colour.
        run.style.fill = model_color(v)?;
        names.push("highlight");
    }
    if let Some(v) = patch.underline {
        run.style.underline = Some(v);
        names.push("underline");
    }
    if let Some(v) = patch.strikethrough {
        run.style.strikethrough = Some(v);
        names.push("strikethrough");
    }
    // A cleared field leaves the run's direct formatting. `refresh` then takes the value that the style chain gives. The
    // highlight is no style value: a cleared one is no highlight (Word's 텍스트 강조 색 > 색 없음 removes `w:highlight`).
    let mut cleared: Vec<&str> = patch.clear.iter().filter_map(|f| run_direct_name(*f)).filter(|name| !names.contains(name)).collect();
    if cleared.contains(&"font_family") {
        cleared.push("font_cs");
    }
    cleared.extend(dropped);
    if cleared.contains(&"highlight") {
        run.style.fill = designllm_contracts::Style::default().fill;
    }
    let direct = run_direct_mut(&mut work.records, &run_id)?;
    for name in cleared {
        direct.remove(name);
    }
    for name in names {
        direct.insert(name.to_string());
    }
    changed.add(&run_id);
    Ok(())
}

fn set_style_node(work: &mut State, id: &str, patch: &StylePatch, changed: &mut Changed, diagnostics: &mut Vec<designllm_contracts::Diagnostic>) -> DltResult<()> {
    check_text_patch(patch)?;
    if find_paragraph_mut(&mut work.document, id).is_some() {
        if let Some(align) = &patch.align {
            set_paragraph_align_for_node(work, id, align, changed)?;
        }
        let indexes: Vec<usize> = {
            let p = find_paragraph_mut(&mut work.document, id).ok_or_else(|| not_found("Paragraph", id))?;
            (0..p.runs.len()).filter(|&i| !p.runs[i].protected).collect()
        };
        let has_atoms = {
            let p = find_paragraph_mut(&mut work.document, id).ok_or_else(|| not_found("Paragraph", id))?;
            p.runs.iter().any(|r| r.protected)
        };
        if has_atoms {
            diagnostics.push(diag::info(diag::PROTECTED_INLINE, "style skipped for protected inline content", Some(&id.to_string())));
        }
        for index in indexes {
            apply_run_patch(work, index, id, patch, changed, diagnostics)?;
        }
        changed.add(id);
        return Ok(());
    }
    if find_image_mut(&mut work.document, id).is_some() || find_table_mut(&mut work.document, id).is_some() || find_cell_mut(&mut work.document, id).is_some() {
        return Err(unsupported_with(
            diag::PROTECTED_INLINE,
            format!("style of node {id} is not supported for DOCX; style paragraphs and text ranges"),
            Some(&id.to_string()),
        ));
    }
    Err(not_found("Node", id))
}

fn set_paragraph_align_for_node(work: &mut State, id: &str, align: &str, changed: &mut Changed) -> DltResult<()> {
    if !matches!(align, "left" | "center" | "right" | "justify" | "distribute") {
        return Err(DltError::invalid(format!("align must be left, center, right, justify or distribute, got {align}")));
    }
    let p = find_paragraph_mut(&mut work.document, id).ok_or_else(|| not_found("Paragraph", id))?;
    p.format.align = align.to_string();
    let (direct, _) = para_rec_mut(&mut work.records, id)?;
    direct.insert("align".to_string());
    changed.add(id);
    Ok(())
}

/// The direct-formatting name of a run field that a text-range patch can clear (`guard::RUN_CLEARABLE`).
fn run_direct_name(field: StyleField) -> Option<&'static str> {
    Some(match field {
        StyleField::FontFamily => "font_family",
        StyleField::FontSize => "font_size",
        StyleField::Color => "color",
        StyleField::Bold => "bold",
        StyleField::Italic => "italic",
        StyleField::Underline => "underline",
        StyleField::Strikethrough => "strikethrough",
        StyleField::Baseline => "baseline",
        StyleField::Fill => "highlight",
        StyleField::EastAsiaFamily => "east_asia_family",
        _ => return None,
    })
}

fn set_text_style_range(
    work: &mut State,
    range: &TextRange,
    patch: &StylePatch,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    check_text_patch(patch)?;
    if patch.align.is_some() {
        return Err(DltError::unsupported("alignment is a paragraph property; use set_paragraph_format"));
    }
    if range.start >= range.end {
        return Err(DltError::invalid("set_text_style_range needs a non-empty range"));
    }
    let p = find_paragraph_mut(&mut work.document, &range.paragraph_id)
        .ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
    LogicalParagraph::new(p).check_range(range.start, range.end)?;
    let skipped_atoms = LogicalParagraph::new(p).range_has_protected(range.start, range.end);
    split_at(p, &mut work.records, range.end)?;
    split_at(p, &mut work.records, range.start)?;
    let p = find_paragraph_mut(&mut work.document, &range.paragraph_id)
        .ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
    let spans = LogicalParagraph::new(p).all_spans(range.start, range.end)?;
    let mut indexes: Vec<usize> = spans.iter().map(|s| s.run).collect();
    indexes.sort_unstable();
    indexes.dedup();
    let paragraph_id = range.paragraph_id.clone();
    for index in indexes {
        let is_atom = work.document_run_is_protected(&paragraph_id, index);
        if is_atom {
            if skipped_atoms {
                diagnostics.push(diag::info(
                    diag::PROTECTED_INLINE,
                    "style skipped for protected inline content inside the range",
                    Some(&paragraph_id),
                ));
            }
            continue;
        }
        apply_run_patch(work, index, &paragraph_id, patch, changed, diagnostics)?;
    }
    changed.add(&paragraph_id);
    Ok(())
}

impl State {
    fn document_run_is_protected(&self, paragraph_id: &str, index: usize) -> bool {
        for section in &self.document.sections {
            if let Some(p) = find_para_in_blocks(&section.blocks, paragraph_id) {
                return p.runs.get(index).map(|r| r.protected).unwrap_or(false);
            }
        }
        false
    }
}

fn find_para_in_blocks<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<&'a Paragraph> {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) if p.id == id => return Some(p),
            FlowBlock::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        if let Some(p) = find_para_in_blocks(&cell.blocks, id) {
                            return Some(p);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn set_named_style(
    work: &mut State,
    base_styles: &StyleTable,
    styles: &mut StyleTable,
    name: &str,
    patch: &StylePatch,
    clear_overrides: bool,
    changed: &mut Changed,
) -> DltResult<()> {
    check_text_patch(patch)?;
    let id = base_styles
        .resolve_name(name)
        .ok_or_else(|| not_found("Named style", name))?;
    let kind = base_styles.styles.get(&id).map(|d| d.kind.clone()).unwrap_or_default();
    if patch.align.is_some() && !matches!(kind.as_str(), "paragraph" | "") {
        return Err(DltError::unsupported("align applies to paragraph styles only"));
    }
    // Effective bold and italic before this edit, from the table that the earlier operations of this change left.
    let before = styles.model_style(&id);
    let entry = work.overrides.entry(id.clone()).or_default();
    if let Some(v) = &patch.font_family {
        entry.rpr.font_family = Some(v.clone());
    }
    if let Some(v) = patch.font_size {
        entry.rpr.font_size = Some(units::to_half_points(v)?.1);
    }
    if let Some(v) = &patch.color {
        entry.rpr.color = Some(model_color(v)?);
    }
    if let Some(v) = patch.bold {
        entry.rpr.bold = Some(v);
    }
    if let Some(v) = patch.italic {
        entry.rpr.italic = Some(v);
    }
    if let Some(v) = patch.baseline {
        entry.rpr.baseline = Some(v);
    }
    if let Some(v) = &patch.align {
        entry.ppr.align = Some(v.clone());
    }
    if matches!(kind.as_str(), "paragraph" | "") {
        let mut merged = base_styles.clone();
        merged.apply_overrides(&work.overrides);
        let now = merged.model_style(&id);
        flip_derived_toggles(work, styles, &id, before.bold != now.bold, before.italic != now.italic, changed);
    }
    *styles = base_styles.clone();
    styles.apply_overrides(&work.overrides);

    // Clearing overrides removes the direct formatting of the affected runs and paragraphs.
    if clear_overrides {
        for section in &mut work.document.sections {
            clear_direct_for_style(&mut section.blocks, false, styles, &mut work.records, &id, &kind, changed)?;
        }
    }
    changed.add(&id);
    Ok(())
}

/// Word's Home > Styles gallery on one paragraph (`Range.Style`, measured in Word 16, record 324): the paragraph takes the
/// style, loses its direct paragraph formatting (alignment, spacing, indents, page break before, list) and keeps the direct
/// formatting of its characters. `refresh` then gives it the style's values.
fn set_paragraph_style(work: &mut State, styles: &StyleTable, paragraph_id: &str, style: &str, changed: &mut Changed) -> DltResult<()> {
    let id = styles.resolve_name(style).ok_or_else(|| not_found("Named style", style))?;
    let kind = styles.styles.get(&id).map(|d| d.kind.as_str()).unwrap_or_default();
    if !matches!(kind, "paragraph" | "") {
        return Err(DltError::unsupported(format!("{style} is a {kind} style; a paragraph takes a paragraph style")));
    }
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    p.style_ref = Some(id);
    p.format.list = None;
    match work.records.get_mut(paragraph_id) {
        Some(Rec::Paragraph { direct, list, .. }) => {
            direct.clear();
            *list = None;
        }
        _ => return Err(DltError::new(ErrorCode::IntegrityError, format!("paragraph {paragraph_id} has no native record"))),
    }
    changed.add(paragraph_id);
    Ok(())
}

/// Whether style `id` reaches `target` through its `basedOn` chain. A chain that repeats a style ends the walk.
fn is_based_on(styles: &StyleTable, id: &str, target: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut parent = styles.styles.get(id).and_then(|d| d.based_on.as_deref());
    while let Some(current) = parent {
        if current == target {
            return true;
        }
        if !seen.insert(current) {
            return false;
        }
        parent = styles.styles.get(current).and_then(|d| d.based_on.as_deref());
    }
    false
}

/// Word keeps a based-on paragraph style's bold and italic as a difference from its base. So when an edit changes the
/// effective value of the base, each based-on paragraph style that sets that property itself takes the opposite stored
/// value. A based-on style that does not set the property inherits the new value. `styles` is the table before the
/// edit, which is where the stored values are read.
fn flip_derived_toggles(work: &mut State, styles: &StyleTable, id: &str, bold_changed: bool, italic_changed: bool, changed: &mut Changed) {
    for (derived, def) in &styles.styles {
        if derived.as_str() == id || !matches!(def.kind.as_str(), "paragraph" | "") || !is_based_on(styles, derived, id) {
            continue;
        }
        let bold = if bold_changed { def.rpr.bold.map(|v| !v) } else { None };
        let italic = if italic_changed { def.rpr.italic.map(|v| !v) } else { None };
        if bold.is_none() && italic.is_none() {
            continue;
        }
        let over = work.overrides.entry(derived.clone()).or_default();
        if bold.is_some() {
            over.rpr.bold = bold;
        }
        if italic.is_some() {
            over.rpr.italic = italic;
        }
        changed.add(derived);
    }
}

#[cfg(test)]
mod named_style_tests {
    use super::*;

    #[test]
    fn alignment_accepts_a_style_without_a_type() {
        let xml = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:styleId="Untyped"><w:name w:val="Untyped"/></w:style></w:styles>"#;
        let base = StyleTable::parse(Some(xml)).unwrap();
        let mut styles = base.clone();
        let mut state = State { document: FlowDocument::default(), records: Records::default(), overrides: Overrides::default(), figure_links: Vec::new(), track_revisions: false };
        let patch = StylePatch { align: Some("center".into()), ..Default::default() };
        set_named_style(&mut state, &base, &mut styles, "Untyped", &patch, false, &mut Changed::default()).unwrap();
        assert_eq!(state.overrides["Untyped"].ppr.align.as_deref(), Some("center"));
    }
}

#[cfg(test)]
mod style_toggle_tests {
    use super::*;
    use crate::styles::write_style_overrides;

    /// Heading 1 is bold. Heading 2 inherits bold and sets 14 pt. Heading 3 sets italic itself. Callout is based on
    /// Heading 3 and sets bold off. Plain is based on Normal and sets bold off.
    const CHAIN: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Heading1"/><w:rPr><w:sz w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Heading2"/><w:rPr><w:i/><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:customStyle="1" w:styleId="Callout"><w:name w:val="Callout"/><w:basedOn w:val="Heading3"/><w:rPr><w:b w:val="0"/></w:rPr></w:style><w:style w:type="paragraph" w:customStyle="1" w:styleId="Plain"><w:name w:val="Plain"/><w:basedOn w:val="Normal"/><w:rPr><w:b w:val="0"/></w:rPr></w:style></w:styles>"#;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
    }

    fn chain() -> StyleTable {
        StyleTable::parse(Some(CHAIN.as_bytes())).unwrap()
    }

    fn empty_state() -> State {
        State { document: FlowDocument::default(), records: Records::default(), overrides: Overrides::default(), figure_links: Vec::new(), track_revisions: false }
    }

    #[test]
    fn a_bold_edit_flips_the_bold_of_a_based_on_style_that_sets_it() {
        let base = chain();
        let mut styles = base.clone();
        let mut state = empty_state();
        let patch = StylePatch { bold: Some(false), ..Default::default() };
        set_named_style(&mut state, &base, &mut styles, "Heading2", &patch, false, &mut Changed::default()).unwrap();
        assert_eq!(state.overrides["Heading2"].rpr.bold, Some(false));
        // Callout sets bold off itself, so it turns on. Heading 3 does not set bold and inherits the new value.
        assert_eq!(state.overrides["Callout"].rpr.bold, Some(true));
        assert!(!state.overrides.contains_key("Heading3"));
        assert!(!state.overrides.contains_key("Plain"));
        assert!(styles.model_style("Callout").bold);
        assert!(!styles.model_style("Heading3").bold);
        assert!(!styles.model_style("Plain").bold);
    }

    #[test]
    fn an_italic_edit_flips_the_italic_of_a_based_on_style_that_sets_it_only() {
        let base = chain();
        let mut styles = base.clone();
        let mut state = empty_state();
        let patch = StylePatch { italic: Some(true), ..Default::default() };
        set_named_style(&mut state, &base, &mut styles, "Heading1", &patch, false, &mut Changed::default()).unwrap();
        // Heading 3 sets italic itself, so it turns off. Heading 2 and Callout do not set italic: they inherit.
        assert_eq!(state.overrides["Heading3"].rpr.italic, Some(false));
        assert!(!state.overrides.contains_key("Heading2"));
        assert!(!state.overrides.contains_key("Callout"));
        assert!(styles.model_style("Heading2").italic);
        assert!(!styles.model_style("Heading3").italic);
        assert!(!styles.model_style("Callout").italic);
        // Callout's bold is a different property and keeps its stored value.
        assert!(!styles.model_style("Callout").bold);
    }

    #[test]
    fn an_edit_that_leaves_the_effective_value_flips_nothing() {
        // Heading 2 is bold by inheritance, so setting bold on explicitly changes no effective value.
        let base = chain();
        let mut styles = base.clone();
        let mut state = empty_state();
        let patch = StylePatch { bold: Some(true), ..Default::default() };
        set_named_style(&mut state, &base, &mut styles, "Heading2", &patch, false, &mut Changed::default()).unwrap();
        assert!(!state.overrides.contains_key("Callout"));
        assert!(!styles.model_style("Callout").bold);
    }

    #[test]
    fn a_second_edit_in_the_same_change_flips_the_stored_value_back() {
        let base = chain();
        let ops = vec![
            Operation::SetNamedStyle { name: "Heading2".into(), patch: StylePatch { bold: Some(false), ..Default::default() }, clear_overrides: false },
            Operation::SetNamedStyle { name: "Heading2".into(), patch: StylePatch { bold: Some(true), ..Default::default() }, clear_overrides: false },
        ];
        let mut state = empty_state();
        apply_operations(&mut state, &ops, &base, &NoAssets).unwrap();
        // The first edit turns Callout on and the second turns it off again: it reads as it did in the original.
        assert_eq!(state.overrides["Callout"].rpr.bold, Some(false));
        let mut styles = base.clone();
        styles.apply_overrides(&state.overrides);
        assert!(!styles.model_style("Callout").bold);
    }

    #[test]
    fn the_flipped_value_is_written_to_the_style_definition() {
        let base = chain();
        let mut styles = base.clone();
        let mut state = empty_state();
        let patch = StylePatch { bold: Some(false), ..Default::default() };
        set_named_style(&mut state, &base, &mut styles, "Heading2", &patch, false, &mut Changed::default()).unwrap();
        let mut merged = base.clone();
        merged.apply_overrides(&state.overrides);
        let written = write_style_overrides(CHAIN.as_bytes(), &merged, &state.overrides).unwrap();
        let saved = StyleTable::parse(Some(written.as_slice())).unwrap();
        assert_eq!(saved.styles["Callout"].rpr.bold, Some(true));
        assert_eq!(saved.styles["Heading2"].rpr.bold, Some(false));
        assert_eq!(saved.styles["Heading3"].rpr.bold, None);
        assert_eq!(saved.styles["Plain"].rpr.bold, Some(false));
    }
}

#[cfg(test)]
mod new_paragraph_tests {
    use super::*;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// Pretendard 12 pt defaults and Heading 1 (before 12 pt, after 6 pt, bold, 16 pt), as the blank template has them.
    fn heading_styles() -> StyleTable {
        let xml = format!(
            r#"<w:styles {NS}>
                 <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Pretendard" w:hAnsi="Pretendard" w:eastAsia="Pretendard" w:cs="Pretendard"/><w:color w:val="20252D"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults>
                 <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                 <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                   <w:pPr><w:keepNext/><w:spacing w:before="240" w:after="120" w:line="240" w:lineRule="auto"/><w:outlineLvl w:val="0"/></w:pPr>
                   <w:rPr><w:b/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr>
                 </w:style>
               </w:styles>"#
        );
        StyleTable::parse(Some(xml.as_bytes())).unwrap()
    }

    fn new_paragraph(style: Option<&str>, format: ParagraphFormat, run_style: Style) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph {
            id: "p1".into(),
            runs: vec![TextRun { id: "r1".into(), text: "Quarterly report".into(), style: run_style, protected: false }],
            style_ref: style.map(str::to_string),
            format,
        })
    }

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
    }

    /// Runs the insert preparation on `block` and returns its native records.
    fn prepare(block: &mut FlowBlock, styles: &StyleTable) -> Records {
        let mut records = Records::new();
        let mut changed = Vec::new();
        let mut diagnostics = Vec::new();
        let context = BlockContext { styles, assets: &NoAssets, existing: &BTreeSet::new(), lists: &DocumentLists::default() };
        prepare_new_block(block, &context, &mut records, &mut changed, &mut diagnostics, None, None).unwrap();
        records
    }

    fn direct_of(records: &Records, id: &str) -> BTreeSet<String> {
        match records.get(id) {
            Some(Rec::Paragraph { direct, .. }) | Some(Rec::Run { direct, .. }) => direct.clone(),
            other => panic!("no direct record for {id}: {other:?}"),
        }
    }

    #[test]
    fn omitted_format_on_a_heading_takes_the_style_and_writes_no_direct_formatting() {
        let styles = heading_styles();
        let mut block = new_paragraph(Some("Heading1"), ParagraphFormat::default(), Style::default());
        let records = prepare(&mut block, &styles);
        assert!(direct_of(&records, "p1").is_empty(), "paragraph: {:?}", direct_of(&records, "p1"));
        assert!(direct_of(&records, "r1").is_empty(), "run: {:?}", direct_of(&records, "r1"));
        let FlowBlock::Paragraph(p) = &block else { panic!("paragraph expected") };
        assert_eq!(p.format.space_before, 12 * EMU_PER_PT);
        assert_eq!(p.format.space_after, 6 * EMU_PER_PT);
        assert_eq!(p.runs[0].style.font_size, 16 * EMU_PER_PT);
        assert!(p.runs[0].style.bold);
    }

    #[test]
    fn explicit_values_that_differ_from_the_style_stay_direct() {
        let styles = heading_styles();
        let format = ParagraphFormat { space_before: 6 * EMU_PER_PT, ..ParagraphFormat::default() };
        let run_style = Style { font_size: 20 * EMU_PER_PT, ..Style::default() };
        let mut block = new_paragraph(Some("Heading1"), format, run_style);
        let records = prepare(&mut block, &styles);
        let para = direct_of(&records, "p1");
        assert!(para.contains("space_before"), "{para:?}");
        assert!(!para.contains("space_after"), "{para:?}");
        assert_eq!(direct_of(&records, "r1"), BTreeSet::from(["font_size".to_string()]));
        let FlowBlock::Paragraph(p) = &block else { panic!("paragraph expected") };
        assert_eq!(p.format.space_before, 6 * EMU_PER_PT);
        assert_eq!(p.runs[0].style.font_size, 20 * EMU_PER_PT);
        assert!(p.runs[0].style.bold, "bold still comes from the heading style");
    }

    #[test]
    fn omitted_font_follows_the_document_default_not_the_contract_default() {
        let xml = format!(
            r#"<w:styles {NS}>
                 <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Malgun Gothic" w:hAnsi="Malgun Gothic" w:eastAsia="Malgun Gothic" w:cs="Malgun Gothic"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:rPrDefault></w:docDefaults>
                 <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
               </w:styles>"#
        );
        let styles = StyleTable::parse(Some(xml.as_bytes())).unwrap();
        let mut block = new_paragraph(None, ParagraphFormat::default(), Style::default());
        let records = prepare(&mut block, &styles);
        let run = direct_of(&records, "r1");
        assert!(!run.contains("font_family"), "{run:?}");
        assert!(!run.contains("font_size"), "{run:?}");
        let FlowBlock::Paragraph(p) = &block else { panic!("paragraph expected") };
        assert_eq!(p.runs[0].style.font_family, "Malgun Gothic");
        assert_eq!(p.runs[0].style.font_size, 10 * EMU_PER_PT);
    }

    #[test]
    fn unstyled_paragraph_keeps_every_explicit_paragraph_field_direct() {
        let styles = heading_styles();
        let mut block = new_paragraph(None, ParagraphFormat::default(), Style::default());
        let records = prepare(&mut block, &styles);
        let para = direct_of(&records, "p1");
        for name in PARA_NAMES {
            assert!(para.contains(name), "{name} is not direct: {para:?}");
        }
        assert!(direct_of(&records, "r1").is_empty(), "the document default run style is not direct");
    }
}

/// `in_cell` marks blocks inside a table cell. There a direct page break off stays when the style chain would turn the
/// break on without it: the style's page break must not reach the cell, which `cell_page_break_refusal` refuses for every
/// other path. Any other direct page break is cleared like the rest of the direct formatting.
#[cfg(test)]
mod tracked_revision_tests {
    use super::*;
    use crate::parse::parse_document;
    use std::collections::BTreeMap;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::unsupported("no assets"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
    }

    /// A state parsed from `body` (paragraphs), with track changes on or off.
    fn state_with(body: &str, track: bool) -> (State, StyleTable) {
        let styles = StyleTable::parse(None).unwrap();
        let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr/></w:body></w:document>"#);
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        let state = State {
            document: parsed.document,
            records: parsed.records,
            overrides: Overrides::default(),
            figure_links: Vec::new(),
            track_revisions: track,
        };
        (state, styles)
    }

    fn paragraph_of(state: &State) -> &Paragraph {
        match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p,
            _ => panic!("paragraph expected"),
        }
    }

    /// The text a reader sees: run texts in order (a deletion has none).
    fn visible(p: &Paragraph) -> String {
        p.runs.iter().map(|r| r.text.as_str()).collect()
    }

    fn revisions(state: &State) -> Vec<Revision> {
        state
            .records
            .values()
            .filter_map(|rec| match rec {
                Rec::Run { revision: Some(revision), .. } => Some(revision.clone()),
                _ => None,
            })
            .collect()
    }

    fn deleted_texts(state: &State) -> Vec<String> {
        revisions(state)
            .into_iter()
            .filter_map(|r| match r {
                Revision::Deleted { text, .. } => Some(text),
                Revision::Inserted { .. } => None,
            })
            .collect()
    }

    fn replace(state: &mut State, styles: &StyleTable, start: u32, end: u32, text: &str) {
        let paragraph_id = paragraph_of(state).id.clone();
        let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start, end }, text: text.to_string() }];
        apply_operations(state, &ops, styles, &NoAssets).unwrap();
    }

    #[test]
    fn a_tracked_replace_keeps_the_removed_text_and_adds_the_new_text() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
        replace(&mut state, &styles, 6, 11, "there");
        let p = paragraph_of(&state);
        assert_eq!(visible(p), "Hello there");
        assert_eq!(LogicalParagraph::new(p).text, "Hello there");
        assert_eq!(deleted_texts(&state), ["world"]);
        assert_eq!(revisions(&state).iter().filter(|r| matches!(r, Revision::Inserted { .. })).count(), 1);
        assert!(designllm_flow::tree::validate_document(&state.document).iter().all(|d| !d.blocking));
    }

    #[test]
    fn a_tracked_replace_puts_the_insertion_before_the_deletion() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
        replace(&mut state, &styles, 6, 11, "there");
        let order: Vec<&str> = paragraph_of(&state)
            .runs
            .iter()
            .filter_map(|r| match run_revision(&state.records, &r.id) {
                Some(Revision::Inserted { .. }) => Some("ins"),
                Some(Revision::Deleted { .. }) => Some("del"),
                None => None,
            })
            .collect();
        assert_eq!(order, ["ins", "del"]);
    }

    #[test]
    fn a_tracked_edit_of_its_own_insertion_leaves_no_second_deletion() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
        replace(&mut state, &styles, 6, 11, "there");
        replace(&mut state, &styles, 6, 11, "again");
        assert_eq!(visible(paragraph_of(&state)), "Hello again");
        assert_eq!(deleted_texts(&state), ["world"]);
    }

    #[test]
    fn a_tracked_insertion_without_removed_text_adds_one_insertion() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
        replace(&mut state, &styles, 5, 5, ",");
        assert_eq!(visible(paragraph_of(&state)), "Hello, world");
        let all = revisions(&state);
        assert_eq!(all.len(), 1);
        assert!(matches!(all[0], Revision::Inserted { .. }));
    }

    #[test]
    fn a_tracked_paragraph_text_change_deletes_the_old_text_and_inserts_the_new() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
        let node_id = paragraph_of(&state).id.clone();
        let ops = [Operation::SetText { node_id, text: "Bye".to_string() }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_eq!(visible(paragraph_of(&state)), "Bye");
        assert_eq!(deleted_texts(&state), ["Hello world"]);
    }

    fn fresh_paragraph(id: &str, text: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph {
            id: id.into(),
            runs: vec![TextRun::new(format!("{id}-run"), text.to_string())],
            style_ref: None,
            format: ParagraphFormat::default(),
        })
    }

    fn paragraph_mark(state: &State, id: &str) -> Option<Revision> {
        match state.records.get(id) {
            Some(Rec::Paragraph { revision, .. }) => revision.clone(),
            _ => panic!("no paragraph record {id}"),
        }
    }

    #[test]
    fn a_paragraph_inserted_with_tracking_marks_the_mark_of_the_paragraph_before_it() {
        // rev/track/insert_para_after_P004: the inserted mark is the one of the paragraph before, the new text is an insertion.
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, true);
        let section_id = state.document.sections[0].id.clone();
        let ops = [Operation::InsertFlowBlock { section_id, index: 1, block: fresh_paragraph("fresh", "Added") }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let first_id = paragraph_of(&state).id.clone();
        assert!(matches!(paragraph_mark(&state, &first_id), Some(Revision::Inserted { .. })));
        assert_eq!(paragraph_mark(&state, "fresh"), None);
        assert!(matches!(state.records.get("fresh-run"), Some(Rec::Run { revision: Some(Revision::Inserted { .. }), .. })));
    }

    #[test]
    fn a_paragraph_inserted_first_keeps_its_own_inserted_mark() {
        // No paragraph before it: the mark of the new paragraph stays the inserted one.
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, true);
        let section_id = state.document.sections[0].id.clone();
        let ops = [Operation::InsertFlowBlock { section_id, index: 0, block: fresh_paragraph("fresh", "Added") }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert!(matches!(paragraph_mark(&state, "fresh"), Some(Revision::Inserted { .. })));
        let original = state.document.sections[0].blocks[1].clone();
        if let FlowBlock::Paragraph(p) = original {
            assert_eq!(paragraph_mark(&state, &p.id), None);
        }
    }

    #[test]
    fn removing_a_paragraph_inserted_after_a_paragraph_restores_that_paragraphs_mark() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, true);
        let section_id = state.document.sections[0].id.clone();
        let ops = [Operation::InsertFlowBlock { section_id, index: 1, block: fresh_paragraph("fresh", "Added") }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let first_id = paragraph_of(&state).id.clone();
        apply_operations(&mut state, &[Operation::RemoveNode { node_id: "fresh".into() }], &styles, &NoAssets).unwrap();
        assert_eq!(paragraph_mark(&state, &first_id), None);
        assert_eq!(state.document.sections[0].blocks.len(), 1);
        assert!(!state.records.contains_key("fresh"));
    }

    #[test]
    fn removing_an_original_paragraph_whose_mark_is_inserted_is_tracked_as_a_deletion() {
        // The inserted mark of the original paragraph does not make the original paragraph a new one.
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:t>Bye</w:t></w:r></w:p>"#, true);
        let section_id = state.document.sections[0].id.clone();
        let ops = [Operation::InsertFlowBlock { section_id, index: 1, block: fresh_paragraph("fresh", "Added") }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let first_id = paragraph_of(&state).id.clone();
        apply_operations(&mut state, &[Operation::RemoveNode { node_id: first_id.clone() }], &styles, &NoAssets).unwrap();
        assert!(state.records.contains_key(&first_id), "an original paragraph stays in the model as a deletion");
        assert!(matches!(paragraph_mark(&state, &first_id), Some(Revision::Deleted { .. })));
    }

    #[test]
    fn without_tracking_the_replace_is_plain_text() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, false);
        replace(&mut state, &styles, 6, 11, "there");
        assert!(revisions(&state).is_empty());
        assert_eq!(visible(paragraph_of(&state)), "Hello there");
    }
}

fn clear_direct_for_style(
    blocks: &mut [FlowBlock],
    in_cell: bool,
    styles: &StyleTable,
    records: &mut Records,
    style_id: &str,
    kind: &str,
    changed: &mut Changed,
) -> DltResult<()> {
    for block in blocks.iter_mut() {
        match block {
            FlowBlock::Paragraph(p) => {
                let para_style = p.style_ref.as_deref() == Some(style_id) && matches!(kind, "paragraph" | "");
                if para_style {
                    let (direct, _) = para_rec_mut(records, &p.id)?;
                    let keep_off = in_cell
                        && direct.contains("page_break_before")
                        && !p.format.page_break_before
                        && styles.para_format(p.style_ref.as_deref(), &ParaProps::default()).page_break_before;
                    direct.clear();
                    if keep_off {
                        direct.insert("page_break_before".to_string());
                    }
                    changed.add(&p.id);
                }
                for run in &p.runs {
                    if run.protected {
                        continue;
                    }
                    let matches = if para_style {
                        true
                    } else if kind == "character" {
                        matches!(records.get(&run.id), Some(Rec::Run { rstyle: Some(r), .. }) if r == style_id)
                    } else {
                        false
                    };
                    if matches {
                        let direct = run_direct_mut(records, &run.id)?;
                        direct.clear();
                        changed.add(&run.id);
                    }
                }
            }
            FlowBlock::Table(t) => {
                for row in t.rows.iter_mut() {
                    for cell in row.iter_mut() {
                        clear_direct_for_style(&mut cell.blocks, true, styles, records, style_id, kind, changed)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Field-wise equality of paragraph formats (the contracts type does not derive PartialEq).
fn same_format(a: &ParagraphFormat, b: &ParagraphFormat) -> bool {
    a.align == b.align
        && a.space_before == b.space_before
        && a.space_after == b.space_after
        && crate::props::internal_line(a) == crate::props::internal_line(b)
        && a.indent == b.indent
        && a.page_break_before == b.page_break_before
        && a.left_indent == b.left_indent
        && a.right_indent == b.right_indent
        && a.list == b.list
}

/// Recomputes effective values of every paragraph and run from the style table. Direct values stay.
/// Returns the ids whose modelled values changed.
pub fn refresh(work: &mut State, styles: &StyleTable) -> Vec<Id> {
    let mut changed = Vec::new();
    let snapshot = work.records.clone();
    for section in &mut work.document.sections {
        refresh_blocks(&mut section.blocks, &snapshot, styles, &mut changed, None);
    }
    work.document.styles = styles.styles.keys().map(|id| (id.clone(), styles.model_style(id))).collect();
    changed
}

/// `table` is the table style of the cell the blocks are in (None outside a table), as `parse` resolves it.
fn refresh_blocks(blocks: &mut [FlowBlock], snapshot: &Records, styles: &StyleTable, changed: &mut Vec<Id>, table: Option<&CellStyle<'_>>) {
    for block in blocks.iter_mut() {
        match block {
            FlowBlock::Paragraph(p) => {
                let direct: BTreeSet<String> = match snapshot.get(&p.id) {
                    Some(Rec::Paragraph { direct, .. }) => direct.clone(),
                    _ => BTreeSet::new(),
                };
                let mut direct_pp = ParaProps::default();
                if direct.contains("align") {
                    direct_pp.align = Some(p.format.align.clone());
                }
                if direct.contains("space_before") {
                    direct_pp.space_before = Some(p.format.space_before);
                }
                if direct.contains("space_after") {
                    direct_pp.space_after = Some(p.format.space_after);
                }
                if direct.contains("line_spacing") {
                    direct_pp.line_spacing = Some(crate::props::internal_line(&p.format));
                    // The rule goes with the pitch: without it an at-least pitch was read back as exact (record 369).
                    direct_pp.line_at_least = p.format.line_rule == Some(designllm_contracts::LineRule::AtLeast);
                }
                if direct.contains("indent") {
                    direct_pp.indent = Some(p.format.indent);
                }
                if direct.contains("page_break_before") {
                    direct_pp.page_break_before = Some(p.format.page_break_before);
                }
                if direct.contains("left_indent") {
                    direct_pp.left = Some(p.format.left_indent);
                }
                if direct.contains("right_indent") {
                    direct_pp.right = Some(p.format.right_indent);
                }
                // The list level's indents come from the record, so a style change resolves them as the file does.
                let level = match snapshot.get(&p.id) {
                    Some(Rec::Paragraph { list: Some(list), .. }) => Some(list.indents.clone()),
                    _ => None,
                };
                let mut format = styles.para_format_in(p.style_ref.as_deref(), &direct_pp, table);
                let ind = styles.para_indents_in(p.style_ref.as_deref(), &direct_pp, level.as_ref(), table);
                format.left_indent = ind.left;
                format.right_indent = ind.right;
                format.indent = ind.indent;
                // Membership in a list is not a style value, so a style change keeps it.
                format.list = p.format.list.clone();
                if !same_format(&format, &p.format) {
                    p.format = format;
                    changed.push(p.id.clone());
                }
                // A protected atom is refreshed too: its direct names and character style are recorded at parse, and
                // its XML is written back unchanged, so the style it reads back as is the one computed here.
                for run in p.runs.iter_mut() {
                    let (run_direct, rstyle) = match snapshot.get(&run.id) {
                        Some(Rec::Run { direct, rstyle, .. }) => (direct.clone(), rstyle.clone()),
                        _ => (BTreeSet::new(), None),
                    };
                    let mut direct_rp = RunProps::default();
                    if run_direct.contains("font_family") {
                        // A direct Latin face is written to `w:ascii` and `w:hAnsi` (`props::apply_run_props`).
                        direct_rp.font_family = Some(run.style.font_family.clone());
                        direct_rp.hansi_font = Some(run.style.font_family.clone());
                    }
                    if run_direct.contains("east_asia_family") {
                        direct_rp.east_asia_font = run.style.east_asia_family.clone();
                    }
                    if run_direct.contains("font_size") {
                        direct_rp.font_size = Some(run.style.font_size);
                    }
                    if run_direct.contains("color") {
                        direct_rp.color = Some(run.style.color.clone());
                    }
                    if run_direct.contains("baseline") {
                        direct_rp.baseline = run.style.baseline;
                    }
                    if run_direct.contains("bold") {
                        direct_rp.bold = Some(run.style.bold);
                    }
                    if run_direct.contains("italic") {
                        direct_rp.italic = Some(run.style.italic);
                    }
                    if run_direct.contains("underline") {
                        direct_rp.underline = run.style.underline;
                    }
                    if run_direct.contains("strikethrough") {
                        direct_rp.strikethrough = run.style.strikethrough;
                    }
                    let mut style = styles.run_style_for_text(p.style_ref.as_deref(), rstyle.as_deref(), &direct_rp, table, &run.text);
                    style.fill = run.style.fill.clone();
                    style.stroke = run.style.stroke.clone();
                    style.stroke_width = run.style.stroke_width;
                    style.align = run.style.align.clone();
                    if style != run.style {
                        run.style = style;
                        changed.push(run.id.clone());
                    }
                }
            }
            FlowBlock::Table(t) => {
                // A table made by an edit has no record look: it reads back with no `w:tblStyle` and no `w:tblLook` (04A0).
                let look = match snapshot.get(&t.id) {
                    Some(Rec::Table { look: Some(look), .. }) => look.clone(),
                    _ => TableLook::word_shading(None),
                };
                let spans: Vec<Vec<(usize, usize)>> =
                    t.rows.iter().map(|row| row.iter().map(|cell| (cell.column_span as usize, cell.row_span as usize)).collect()).collect();
                let places = table_places(&spans, t.column_widths.len());
                for (r, row) in t.rows.iter_mut().enumerate() {
                    for (c, cell) in row.iter_mut().enumerate() {
                        let table_style = styles.table_style_at(&look, places[r][c]);
                        refresh_blocks(&mut cell.blocks, snapshot, styles, changed, Some(&table_style));
                    }
                }
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Paragraph, page, table

/// The first `w:num` id of the lists DesignLLMTool creates; the ids below it belong to the file.
const CREATED_LIST_BASE: u32 = 1_000_000;

/// The next `w:num` id for a list DesignLLMTool creates: one above the ids in use, never below `CREATED_LIST_BASE`.
fn next_created_num_id(records: &Records) -> u32 {
    records
        .values()
        .filter_map(|rec| match rec {
            Rec::Paragraph { list: Some(list), .. } if list.num_id >= CREATED_LIST_BASE => Some(list.num_id),
            _ => None,
        })
        .max()
        .map_or(CREATED_LIST_BASE, |max| max + 1)
}

/// The lists of the paragraphs in the document, as the list choice of an inserted block sees them.
#[derive(Default)]
struct DocumentLists {
    /// The lists DesignLLMTool created, by `w:num` id, each with its definition.
    created: BTreeMap<u32, model::CreatedList>,
    /// The next `w:num` id after every id in the records of the document.
    next_id: u32,
}

impl DocumentLists {
    /// The lists of `work` before the new block is added. A list read back from a saved file has no `created` record, so its
    /// definition is the kind and marker that its paragraph reads.
    fn of(work: &State) -> Self {
        let mut created = BTreeMap::new();
        designllm_flow::tree::for_each_paragraph(&work.document, |p| {
            let (Some(list), Some(Rec::Paragraph { list: Some(reference), .. })) = (&p.format.list, work.records.get(&p.id)) else {
                return;
            };
            if reference.num_id >= CREATED_LIST_BASE {
                let definition = reference.created.clone().unwrap_or_else(|| model::CreatedList {
                    abstract_id: reference.num_id,
                    kind: list.kind,
                    marker: list.marker.clone(),
                    template: None,
                });
                created.entry(reference.num_id).or_insert(definition);
            }
        });
        DocumentLists { created, next_id: next_created_num_id(&work.records) }
    }

    /// The list of the document with the kind and marker of `requested`, with its `w:num` id.
    fn shared(&self, requested: &designllm_contracts::ParagraphList) -> Option<(u32, model::CreatedList)> {
        self.created
            .iter()
            .find(|(_, created)| created.kind == requested.kind && created.marker == requested.marker)
            .map(|(num_id, created)| (*num_id, created.clone()))
    }
}

/// The list reference of a paragraph whose list becomes `requested`: its own list when the kind and marker stay, else the
/// DesignLLMTool list of that kind and marker (created on first use, then shared by the paragraphs that ask for it). `lists`
/// adds the lists of the document for a new block; `None` chooses among `records` alone.
fn list_after_change(
    records: &Records,
    lists: Option<&DocumentLists>,
    prev: Option<(&model::ListRef, &designllm_contracts::ParagraphList)>,
    requested: &designllm_contracts::ParagraphList,
) -> model::ListRef {
    if let Some((prev_ref, prev_list)) = prev {
        if prev_list.kind == requested.kind && prev_list.marker == requested.marker {
            return prev_ref.clone();
        }
    }
    let in_records = records.values().find_map(|rec| match rec {
        Rec::Paragraph { list: Some(list), .. } => list
            .created
            .as_ref()
            .filter(|created| created.kind == requested.kind && created.marker == requested.marker)
            .map(|created| (list.num_id, created.clone())),
        _ => None,
    });
    match in_records.or_else(|| lists.and_then(|lists| lists.shared(requested))) {
        Some((num_id, created)) => model::ListRef { num_id, created: Some(created), indents: Default::default() },
        None => {
            let num_id = next_created_num_id(records).max(lists.map_or(0, |lists| lists.next_id));
            let created = model::CreatedList { abstract_id: num_id, kind: requested.kind, marker: requested.marker.clone(), template: None };
            model::ListRef { num_id, created: Some(created), indents: Default::default() }
        }
    }
}

/// A list of its own for `requested`: the next `w:num` id with a definition of that kind and marker.
fn new_list(records: &Records, requested: &designllm_contracts::ParagraphList) -> model::ListRef {
    let num_id = next_created_num_id(records);
    let created = model::CreatedList { abstract_id: num_id, kind: requested.kind, marker: requested.marker.clone(), template: None };
    model::ListRef { num_id, created: Some(created), indents: Default::default() }
}

/// The paragraph just before paragraph `id` in its own block list (a section's body or a cell's); `None` when `id` comes
/// first there or follows a table or a picture.
fn paragraph_before<'a>(document: &'a FlowDocument, id: &str) -> Option<&'a designllm_contracts::Paragraph> {
    fn search<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<Option<&'a designllm_contracts::Paragraph>> {
        for (i, block) in blocks.iter().enumerate() {
            match block {
                FlowBlock::Paragraph(p) if p.id == id => {
                    return Some(match i.checked_sub(1).and_then(|j| blocks.get(j)) {
                        Some(FlowBlock::Paragraph(q)) => Some(q),
                        _ => None,
                    });
                }
                FlowBlock::Table(t) => {
                    if let Some(found) = t.rows.iter().flatten().find_map(|cell| search(&cell.blocks, id)) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    document.sections.iter().find_map(|section| search(&section.blocks, id)).flatten()
}

/// The list of the paragraph just before an insertion at `index` of section `section_position`, when that paragraph is a
/// list item: its list reference and its list.
fn list_before_insert(work: &State, section_position: usize, index: usize) -> Option<(model::ListRef, designllm_contracts::ParagraphList)> {
    let FlowBlock::Paragraph(previous) = work.document.sections[section_position].blocks.get(index.checked_sub(1)?)? else {
        return None;
    };
    let list = previous.format.list.clone()?;
    match work.records.get(&previous.id) {
        Some(Rec::Paragraph { list: Some(reference), .. }) => Some((reference.clone(), list)),
        _ => None,
    }
}

/// Validates a requested list (the level is 0 to 8) and keeps its marker in the model's form.
fn checked_list(list: &mut Option<designllm_contracts::ParagraphList>) -> DltResult<()> {
    if let Some(item) = list.as_mut() {
        if item.level > 8 {
            return Err(DltError::unsupported("a list level is 0 to 8"));
        }
        item.marker = match item.marker.take() {
            Some(marker) => crate::numbering::checked_marker(&item.kind, &marker)?,
            None => None,
        };
    }
    Ok(())
}

/// A paragraph that becomes a list with no indent of its own takes the indent of its level: 0.5 inch per level, hung 0.25
/// inch (the indents of the definition DesignLLMTool writes).
fn list_default_indents(format: &mut ParagraphFormat, became_list: bool) {
    let level = match format.list.as_ref() {
        Some(item) if became_list && format.left_indent == 0 && format.indent == 0 => item.level,
        _ => return,
    };
    format.left_indent = (i64::from(level) + 1) * 720 * 635;
    format.indent = -(360 * 635);
}

fn set_paragraph_format(
    work: &mut State,
    paragraph_id: &str,
    format: &ParagraphFormat,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    if !matches!(format.align.as_str(), "left" | "center" | "right" | "justify" | "distribute") {
        return Err(DltError::invalid(format!("align must be left, center, right, justify or distribute, got {}", format.align)));
    }
    designllm_flow::line_spacing::validate_percent(format)?;
    if format.line_spacing_percent.is_some() && format.line_spacing != 0 {
        return Err(DltError::invalid("a paragraph takes either line_spacing or line_spacing_percent, not both"));
    }
    let current = find_paragraph_mut(&mut work.document, paragraph_id)
        .ok_or_else(|| not_found("Paragraph", paragraph_id))?
        .format
        .line_spacing;
    if format.line_spacing < 0 && format.line_spacing != current {
        return Err(DltError::unsupported(
            "automatic multiple line spacing is set with line_spacing_percent; line_spacing takes 0 for single or an exact pitch",
        ));
    }
    let limit = 1_000 * designllm_contracts::EMU_PER_MM;
    if [format.space_before, format.space_after, format.indent.abs(), format.line_spacing.abs(), format.left_indent.abs(), format.right_indent.abs()]
        .iter()
        .any(|v| *v > limit)
    {
        return Err(DltError::invalid("Paragraph spacing or indent exceeds 1 m"));
    }
    if format.space_before < 0 || format.space_after < 0 {
        return Err(DltError::invalid("Paragraph spacing before and after must not be negative"));
    }
    let mut applied = format.clone();
    let mut round = |field: &str, requested: i64| -> DltResult<i64> {
        if requested == 0 {
            return Ok(0);
        }
        let (_, value) = units::to_twips(requested)?;
        if value != requested {
            diagnostics.push(diag::rounding(field, requested, value, "twip", Some(&paragraph_id.to_string())));
        }
        Ok(value)
    };
    applied.space_before = round("space_before", format.space_before)?;
    applied.space_after = round("space_after", format.space_after)?;
    applied.indent = round("indent", format.indent)?;
    // Word takes negative left and right indents (`w:left`, `w:right` are ST_SignedTwipsMeasure): the line then starts
    // left of the margin or ends right of it (docs/office/word-layout-model.md §4.6).
    applied.left_indent = round("left_indent", format.left_indent)?;
    applied.right_indent = round("right_indent", format.right_indent)?;
    applied.line_spacing = if format.line_spacing > 0 { round("line_spacing", format.line_spacing)? } else { format.line_spacing };
    // Inside a table cell a page break does not start a page: turning one on is refused, as HWP refuses it.
    let top_level = work.document.sections.iter().any(|s| s.blocks.iter().any(|b| matches!(b, FlowBlock::Paragraph(q) if q.id == paragraph_id)));
    // Word's 번호 매기기 and 글머리 기호 (record 366): a paragraph that becomes a list item joins the list of the paragraph just
    // before it when that is an item of the same kind and marker, file list or not; otherwise it starts a list of its own.
    let before = paragraph_before(&work.document, paragraph_id).and_then(|q| {
        let list = q.format.list.clone()?;
        match work.records.get(&q.id) {
            Some(Rec::Paragraph { list: Some(reference), .. }) => Some((reference.clone(), list)),
            _ => None,
        }
    });
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    if format.page_break_before && !p.format.page_break_before && !top_level {
        return Err(cell_page_break_refusal(paragraph_id));
    }
    let page_break_changed = p.format.page_break_before != applied.page_break_before;
    let prev_list = p.format.list.clone();
    checked_list(&mut applied.list)?;
    let became_list = prev_list.is_none() && applied.list.is_some();
    list_default_indents(&mut applied, became_list);
    let prev_ref = match work.records.get(paragraph_id) {
        Some(Rec::Paragraph { list, .. }) => list.clone(),
        _ => None,
    };
    let list_ref = applied.list.as_ref().map(|requested| {
        let own = prev_ref.as_ref().zip(prev_list.as_ref()).filter(|(_, list)| list.kind == requested.kind && list.marker == requested.marker);
        match (own, &before) {
            (Some((reference, _)), _) => reference.clone(),
            (None, Some((reference, list))) if list.kind == requested.kind && list.marker == requested.marker => reference.clone(),
            (None, _) => new_list(&work.records, requested),
        }
    });
    p.format = applied;
    designllm_flow::line_spacing::refresh_pitch(p);
    if let Some(Rec::Paragraph { list, .. }) = work.records.get_mut(paragraph_id) {
        *list = list_ref;
    }
    let (direct, _) = para_rec_mut(&mut work.records, paragraph_id)?;
    for name in PARA_NAMES {
        direct.insert(name.to_string());
    }
    // The page break becomes direct formatting when this request changes it or the paragraph already has it directly.
    // Otherwise the inherited value stays as the file has it, and nothing is rewritten.
    if page_break_changed || direct.contains("page_break_before") {
        direct.insert("page_break_before".to_string());
    }
    changed.add(paragraph_id);
    Ok(())
}

/// Word's format painter on a list item (record 365): the paragraph takes the list and level of `list_of` and its `w:numId`,
/// so it numbers on from that list. `SetParagraphFormat` with the same list instead reuses only a list DesignLLMTool made
/// (`list_after_change`), as the ribbon's numbering buttons do.
fn join_list(work: &mut State, paragraph_id: &str, list_of: &str, changed: &mut Changed) -> DltResult<()> {
    let source = designllm_flow::tree::find_paragraph(&work.document, list_of).ok_or_else(|| not_found("Paragraph", list_of))?;
    let reference = match work.records.get(list_of) {
        Some(Rec::Paragraph { list: Some(reference), .. }) => reference.clone(),
        _ => return Err(DltError::invalid(format!("paragraph {list_of} is not a list item"))),
    };
    let list = source.format.list.clone().ok_or_else(|| DltError::invalid(format!("paragraph {list_of} is not a list item")))?;
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    p.format.list = Some(list);
    let (direct, list_ref) = match work.records.get_mut(paragraph_id) {
        Some(Rec::Paragraph { direct, list, .. }) => (direct, list),
        _ => return Err(not_found("Paragraph", paragraph_id)),
    };
    direct.insert("list".to_string());
    *list_ref = Some(reference);
    changed.add(paragraph_id);
    Ok(())
}

/// Home > 다단계 목록 (record 367): gallery entry `template` makes the paragraph an item at `level` of a new list of that
/// definition, or of the list just above when it is the same entry; without a template a list item moves to `level` of its
/// own list (목록 수준 변경), keeping its `w:numId`. The paragraph's direct indents go, so the level's apply. The model's marker,
/// kind and indents are taken from the written definition afterwards (`engine::sync_list_levels`).
fn apply_list_template(work: &mut State, paragraph_id: &str, template: Option<u8>, level: u8, changed: &mut Changed) -> DltResult<()> {
    if level > 8 {
        return Err(DltError::unsupported("a list level is 0 to 8"));
    }
    let own = match work.records.get(paragraph_id) {
        Some(Rec::Paragraph { list, .. }) => list.clone(),
        _ => return Err(not_found("Paragraph", paragraph_id)),
    };
    let reference = match template {
        Some(entry) if !(1..=4).contains(&entry) => {
            return Err(DltError::unsupported("a list gallery entry is 1 to 4 (Word's 다단계 목록 gallery)"));
        }
        Some(entry) => {
            let same = |reference: &model::ListRef| reference.created.as_ref().is_some_and(|created| created.template == Some(entry));
            let above = paragraph_before(&work.document, paragraph_id).and_then(|q| match work.records.get(&q.id) {
                Some(Rec::Paragraph { list: Some(reference), .. }) if same(reference) => Some(reference.clone()),
                _ => None,
            });
            above.or_else(|| own.clone().filter(|reference| same(reference))).unwrap_or_else(|| {
                let num_id = next_created_num_id(&work.records);
                let created = model::CreatedList { abstract_id: num_id, kind: designllm_contracts::TextListKind::Numbered, marker: None, template: Some(entry) };
                model::ListRef { num_id, created: Some(created), indents: Default::default() }
            })
        }
        None => own.ok_or_else(|| DltError::invalid(format!("paragraph {paragraph_id} is not a list item")))?,
    };
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    let kind = p.format.list.as_ref().map_or(designllm_contracts::TextListKind::Numbered, |list| list.kind);
    let marker = p.format.list.as_ref().and_then(|list| list.marker.clone());
    p.format.list = Some(designllm_contracts::ParagraphList { kind, level, marker });
    if let Some(Rec::Paragraph { direct, list, .. }) = work.records.get_mut(paragraph_id) {
        direct.insert("list".to_string());
        for name in ["left_indent", "indent", "right_indent"] {
            direct.remove(name);
        }
        *list = Some(reference);
    }
    changed.add(paragraph_id);
    Ok(())
}

/// Whether paragraph `paragraph_id` is the first item of its list (`w:numId`) in document order; `None` when it is in no list.
pub(crate) fn first_list_item(document: &FlowDocument, records: &Records, paragraph_id: &str) -> Option<bool> {
    let num_of = |id: &str| match records.get(id) {
        Some(Rec::Paragraph { list: Some(reference), .. }) => Some(reference.num_id),
        _ => None,
    };
    let num_id = num_of(paragraph_id)?;
    designllm_flow::tree::find_paragraph(document, paragraph_id)?.format.list.as_ref()?;
    let mut first = None;
    designllm_flow::tree::for_each_paragraph(document, |p| {
        if first.is_none() && p.format.list.is_some() && num_of(&p.id) == Some(num_id) {
            first = Some(p.id.clone());
        }
    });
    Some(first.as_deref() == Some(paragraph_id))
}

/// Word's 들여쓰기 늘림/줄임 and Tab / Shift+Tab at the start of a list item (record 368, measured): a list item after the first
/// of its list moves one level, nothing past level 1 or 9 (`apply_list_template`); the list's first item moves the whole list,
/// which needs the list's definition and is done by the engine after the operations (`engine::shift_lists`); any other
/// paragraph's left indent moves by 0.5 inch, stopping at the margin. A selection (`selection`, the paragraphs after
/// `paragraph_id`) acts as a whole, as Word's button on a selection does (record 384, measured in Word 16): when it starts at
/// a list's first item, that list moves (`engine::shift_lists`) and nothing else; otherwise each of its list items moves a
/// level, a list's first item too, and its other paragraphs stay; a selection without list items moves each paragraph's left
/// indent (not measured: Word refuses the button on plain paragraphs when it has no window).
fn list_indent(work: &mut State, paragraph_id: &str, selection: &[String], step: i8, changed: &mut Changed) -> DltResult<()> {
    if !matches!(step, 1 | -1) {
        return Err(DltError::invalid("a list indent step is 1 or -1"));
    }
    if !selection.is_empty() {
        let all: Vec<&str> = std::iter::once(paragraph_id).chain(selection.iter().map(String::as_str)).collect();
        let items: Vec<&str> =
            all.iter().copied().filter(|id| first_list_item(&work.document, &work.records, id).is_some()).collect();
        if items.is_empty() {
            for id in all {
                indent_by_a_tab(work, id, step, changed)?;
            }
            return Ok(());
        }
        if first_list_item(&work.document, &work.records, paragraph_id) == Some(true) {
            changed.add(paragraph_id);
            return Ok(());
        }
        for id in items {
            let level = designllm_flow::tree::find_paragraph(&work.document, id)
                .and_then(|p| p.format.list.as_ref())
                .map_or(0, |list| i16::from(list.level))
                + i16::from(step);
            if (0..=8).contains(&level) {
                apply_list_template(work, id, None, level as u8, changed)?;
            }
        }
        return Ok(());
    }
    match first_list_item(&work.document, &work.records, paragraph_id) {
        Some(true) => {
            changed.add(paragraph_id);
            return Ok(());
        }
        Some(false) => {
            let level = designllm_flow::tree::find_paragraph(&work.document, paragraph_id)
                .and_then(|p| p.format.list.as_ref())
                .map_or(0, |list| i16::from(list.level))
                + i16::from(step);
            if !(0..=8).contains(&level) {
                return Ok(());
            }
            return apply_list_template(work, paragraph_id, None, level as u8, changed);
        }
        None => {}
    }
    indent_by_a_tab(work, paragraph_id, step, changed)
}

/// A paragraph outside lists: its left indent moves by 0.5 inch, stopping at the margin.
fn indent_by_a_tab(work: &mut State, paragraph_id: &str, step: i8, changed: &mut Changed) -> DltResult<()> {
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| not_found("Paragraph", paragraph_id))?;
    p.format.left_indent = (p.format.left_indent + i64::from(step) * 36 * designllm_contracts::EMU_PER_PT).max(0);
    let (direct, _) = para_rec_mut(&mut work.records, paragraph_id)?;
    direct.insert("left_indent".to_string());
    changed.add(paragraph_id);
    Ok(())
}

fn set_page_setup(
    work: &mut State,
    section_id: &str,
    setup: &PageSetup,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    if setup.hide_first_header || setup.hide_first_footer {
        return Err(DltError::unsupported("hide_first_header and hide_first_footer are Hangul settings. In DOCX use w:titlePg and StoryKind::First."));
    }
    if let Some(problem) = page_setup_problem(setup) {
        return Err(DltError::invalid(problem));
    }
    let section = work
        .document
        .sections
        .iter_mut()
        .find(|s| s.id == section_id)
        .ok_or_else(|| not_found("Section", section_id))?;
    let mut round = |field: &str, requested: i64| -> DltResult<i64> {
        let (_, value) = units::to_twips(requested)?;
        if value != requested {
            diagnostics.push(diag::rounding(field, requested, value, "twip", Some(&section_id.to_string())));
        }
        Ok(value)
    };
    // The request is the whole setup: its columns and section start are written too (bugs/docx-created-section-columns.md).
    let columns = &setup.columns;
    if !(1..=13).contains(&columns.count) || columns.spacing < 0 {
        return Err(DltError::invalid("columns.count must be 1 to 13 and columns.spacing cannot be negative"));
    }
    let explicit = !columns.equal_width && columns.count > 1;
    if explicit && (columns.widths.len() != columns.count as usize || columns.spacings.len() + 1 != columns.count as usize) {
        return Err(DltError::invalid("columns of unequal width need one width per column and one spacing between each two"));
    }
    if columns.widths.iter().any(|w| *w <= 0) || columns.spacings.iter().any(|s| *s < 0) {
        return Err(DltError::invalid("column widths must be positive and spacings cannot be negative"));
    }
    let columns = designllm_contracts::Columns {
        count: columns.count,
        spacing: if columns.count > 1 { round("column_spacing", columns.spacing)? } else { 0 },
        equal_width: !explicit,
        widths: if explicit { columns.widths.iter().map(|w| round("column_width", *w)).collect::<DltResult<_>>()? } else { Vec::new() },
        spacings: if explicit { columns.spacings.iter().map(|s| round("column_spacing", *s)).collect::<DltResult<_>>()? } else { Vec::new() },
        separator: columns.separator && columns.count > 1,
    };
    let applied = PageSetup { section_break: setup.section_break, columns,
        size: Size { width: round("page_width", setup.size.width)?, height: round("page_height", setup.size.height)? },
        margin_left: round("margin_left", setup.margin_left)?,
        margin_top: round("margin_top", setup.margin_top)?,
        margin_right: round("margin_right", setup.margin_right)?,
        margin_bottom: round("margin_bottom", setup.margin_bottom)?,
        ..Default::default()
    };
    if let Some(problem) = page_setup_problem(&applied) {
        return Err(DltError::invalid(problem));
    }
    section.setup = applied;
    changed.add(section_id);
    Ok(())
}

fn set_table_dimensions(
    work: &mut State,
    table_id: &str,
    column_widths: &[i64],
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    let table = find_table_mut(&mut work.document, table_id).ok_or_else(|| not_found("Table", table_id))?;
    if column_widths.len() != table.column_widths.len() {
        return Err(DltError::invalid(format!(
            "table {table_id} has {} grid columns, {} widths were given",
            table.column_widths.len(),
            column_widths.len()
        )));
    }
    let mut applied = Vec::with_capacity(column_widths.len());
    for (index, width) in column_widths.iter().enumerate() {
        if *width <= 0 {
            return Err(DltError::invalid("column widths must be positive"));
        }
        let (_, value) = units::to_twips(*width)?;
        if value <= 0 {
            return Err(DltError::invalid("column width rounds to zero twips"));
        }
        if value != *width {
            diagnostics.push(diag::rounding(&format!("column_{index}"), *width, value, "twip", Some(&table_id.to_string())));
        }
        applied.push(value);
    }
    table.column_widths = applied;
    changed.add(table_id);
    Ok(())
}

/// Word's Merge Cells on a table of the file or a new one: the grid rectangle `(row, column, row_span, column_span)`, zero-based,
/// becomes one cell. Its paragraphs are those of the cells with text, in reading order; when no cell has text, the
/// top-left cell's paragraphs stay. The covered cells leave the model, and the writer marks them in the XML.
fn merge_table_cells(work: &mut State, table_id: &str, area: (u32, u32, u32, u32), changed: &mut Changed) -> DltResult<()> {
    let (row, column, row_span, column_span) = area;
    // A table of the file or one inserted by an earlier operation: the writer writes `w:gridSpan` and `w:vMerge` for both
    // (`write.rs` `table`, `new_table`).
    if !matches!(work.records.get(table_id), Some(Rec::Table { .. })) {
        return Err(not_found("Table", table_id));
    }
    let table = find_table_mut(&mut work.document, table_id).ok_or_else(|| not_found("Table", table_id))?;
    if row_span == 0 || column_span == 0 || (row_span == 1 && column_span == 1) {
        return Err(DltError::invalid("a merge needs a rectangle of at least two cells"));
    }
    let cols = table.column_widths.len();
    let (r0, c0) = (row as usize, column as usize);
    let (r1, c1) = (r0 + row_span as usize - 1, c0 + column_span as usize - 1);
    if r1 >= table.rows.len() || c1 >= cols {
        return Err(DltError::invalid(format!("merge area is outside table {table_id}")));
    }
    let spans: Vec<Vec<(usize, usize)>> =
        table.rows.iter().map(|r| r.iter().map(|c| (c.column_span as usize, c.row_span as usize)).collect()).collect();
    let mut inside: Vec<(usize, usize)> = Vec::new();
    let mut starts_at_corner = false;
    for (r, row_places) in table_places(&spans, cols).iter().enumerate() {
        for (i, p) in row_places.iter().enumerate() {
            if p.row >= r0 && p.row_end <= r1 && p.col >= c0 && p.col_end <= c1 {
                inside.push((r, i));
                starts_at_corner |= (p.row, p.col) == (r0, c0);
            } else if p.row <= r1 && p.row_end >= r0 && p.col <= c1 && p.col_end >= c0 {
                return Err(DltError::unsupported("the merge area cuts through a merged cell"));
            }
        }
    }
    if !starts_at_corner {
        return Err(DltError::unsupported("the merge area must start at a cell's top-left corner"));
    }
    // Reading order: the top-left cell comes first.
    let mut parts: Vec<Vec<FlowBlock>> = inside.iter().map(|&(r, i)| std::mem::take(&mut table.rows[r][i].blocks)).collect();
    let has_text = |blocks: &[FlowBlock]| {
        blocks.iter().any(|b| match b {
            FlowBlock::Paragraph(p) => !designllm_flow::logical_text(p).is_empty(),
            _ => true,
        })
    };
    let merged: Vec<FlowBlock> = if parts.iter().any(|b| has_text(b)) {
        parts.into_iter().filter(|b| has_text(b)).flatten().collect()
    } else {
        std::mem::take(&mut parts[0])
    };
    for (r, row_cells) in table.rows.iter_mut().enumerate().filter(|(r, _)| (r0..=r1).contains(r)) {
        let mut index = 0;
        row_cells.retain(|_| {
            let covered = inside.contains(&(r, index)) && (r, index) != inside[0];
            index += 1;
            !covered
        });
    }
    let (top_r, top_i) = inside[0];
    let top = &mut table.rows[top_r][top_i];
    top.column_span = column_span;
    top.row_span = row_span;
    top.blocks = merged;
    changed.add(table_id);
    Ok(())
}

// ----------------------------------------------------------------------------------------------
// Figure links

/// Gives a picture the bytes of a figure render and records the link (docs/FIGURE_LINKS.md).
///
/// The picture keeps its place and width. Its height becomes `width x pixel height / pixel width`, rounded half-up
/// to EMU, so the render keeps its proportions. The target must be a picture of the candidate state, so a picture
/// inserted earlier in the same change set can be linked. A later operation in the same change may still resize the
/// picture; the link is not re-checked against the new size.
fn update_figure_link(work: &mut State, link: &FigureLink, assets: &dyn AssetStore, changed: &mut Changed) -> DltResult<()> {
    match find_node(&work.document, &link.target_node_id) {
        Some(FlowNode::Image(_)) => {}
        Some(_) => return Err(invalid_with_id(format!("node {} is not a picture", link.target_node_id), &link.target_node_id)),
        None => return Err(not_found("Picture", &link.target_node_id)),
    }
    if !FIGURE_REPRESENTATIONS.contains(&link.representation.as_str()) {
        return Err(DltError::unsupported(format!(
            "figure representation {:?} is not supported for DOCX pictures; supported: {}",
            link.representation,
            FIGURE_REPRESENTATIONS.join(", ")
        )));
    }
    let stored = assets.lookup(&link.render_hash)?;
    if stored.mime != "image/png" {
        return Err(DltError::invalid(format!(
            "render {} is {}, but representation png needs image/png",
            link.render_hash, stored.mime
        )));
    }
    let bytes = assets.read(&stored)?;
    if sha256(&bytes) != link.render_hash {
        return Err(DltError::new(ErrorCode::IntegrityError, "the render bytes do not match their hash"));
    }
    let (pixel_width, pixel_height) =
        png::pixel_size(&bytes).ok_or_else(|| DltError::invalid("the render is not a readable PNG"))?;
    let node = find_image_mut(&mut work.document, &link.target_node_id)
        .ok_or_else(|| not_found("Picture", &link.target_node_id))?;
    let height = ratio_height(node.bounds.width, pixel_width, pixel_height)?;
    if height <= 0 || !(Size { width: node.bounds.width, height }).valid() {
        return Err(invalid_with_id(
            format!("picture {} would be {height} EMU high; it must be positive and within 10 m", link.target_node_id),
            &link.target_node_id,
        ));
    }
    node.bounds.height = height;
    node.asset = Some(AssetRef { sha256: link.render_hash.clone(), mime: "image/png".to_string(), bytes: bytes.len() as u64 });
    changed.add(&link.target_node_id);
    work.figure_links.retain(|existing| existing.target_node_id != link.target_node_id);
    work.figure_links.push(link.clone());
    work.figure_links.sort_by(|a, b| a.target_node_id.cmp(&b.target_node_id));
    Ok(())
}

/// `width x pixel_height / pixel_width` in EMU, rounded half-up (`media_header::aspect_height`). The caller refuses
/// a height that is not positive.
fn ratio_height(width: i64, pixel_width: u32, pixel_height: u32) -> DltResult<i64> {
    match media_header::aspect_height(width, pixel_width, pixel_height) {
        Ok(height) => Ok(height),
        Err(media_header::AspectError::NonPositive) => Ok(0),
        Err(media_header::AspectError::OutOfRange) => Err(DltError::invalid("picture height is out of range")),
    }
}

fn invalid_with_id(message: impl Into<String>, id: &Id) -> DltError {
    let mut error = DltError::invalid(message);
    error.affected_ids = vec![id.clone()];
    error
}

// ----------------------------------------------------------------------------------------------
// Insert and remove

const IMAGE_MIMES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/bmp"];

/// `block` made ready to go into the document as `InsertFlowBlock` makes a new block, for a place outside the body's blocks (a
/// table cell): its ids, and the records of its paragraphs and runs, which the caller adds once it has placed the block (record 441).
pub(crate) fn prepare_block(work: &State, block: &FlowBlock, styles: &StyleTable, assets: &dyn AssetStore) -> DltResult<(FlowBlock, Records)> {
    let existing = model::collect_ids(&work.document)?;
    let lists = DocumentLists::of(work);
    let mut records = Records::new();
    let mut prepared = block.clone();
    let context = BlockContext { styles, assets, existing: &existing, lists: &lists };
    prepare_new_block(&mut prepared, &context, &mut records, &mut Vec::new(), &mut Vec::new(), None, None)?;
    Ok((prepared, records))
}

fn insert_block(
    work: &mut State,
    (section_id, index): (&str, u32),
    block: &FlowBlock,
    styles: &StyleTable,
    assets: &dyn AssetStore,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    let section_count = work.document.sections.len();
    let section_position = work.document.sections.iter().position(|s| s.id == section_id).ok_or_else(|| not_found("Section", section_id))?;
    let existing = model::collect_ids(&work.document)?;
    let before = list_before_insert(work, section_position, index as usize);
    let lists = DocumentLists::of(work);
    let mut new_records = Records::new();
    let mut new_changed = Vec::new();
    let mut prepared = block.clone();
    let before_ref = before.as_ref().map(|(reference, list)| (reference, list));
    let context = BlockContext { styles, assets, existing: &existing, lists: &lists };
    prepare_new_block(&mut prepared, &context, &mut new_records, &mut new_changed, diagnostics, before_ref, None)?;
    if work.track_revisions {
        let date = mark_inserted(&mut new_records);
        // Word inserts a paragraph by ending the paragraph before it with a new mark: the inserted mark is the one of the
        // previous paragraph, and the new paragraph keeps the original mark (182 E, rev/track/insert_para_after_P004).
        // Without a plain paragraph before it, the new paragraph's own mark stays the inserted one.
        if let FlowBlock::Paragraph(new_p) = &prepared {
            if let Some(previous) = previous_paragraph_id(work, section_position, index as usize) {
                if matches!(work.records.get(&previous), Some(Rec::Paragraph { revision: None, .. })) {
                    if let Some(Rec::Paragraph { revision, .. }) = new_records.get_mut(&new_p.id) {
                        *revision = None;
                    }
                    if let Some(Rec::Paragraph { revision, .. }) = work.records.get_mut(&previous) {
                        *revision = Some(Revision::Inserted { date, author: model::REVISION_AUTHOR.to_string(), source: None });
                    }
                    changed.add(&previous);
                }
            }
        }
    }
    let section = &mut work.document.sections[section_position];
    if index as usize > section.blocks.len() {
        return Err(DltError::invalid(format!("insert index {index} is past the {} blocks of section {section_id}", section.blocks.len())));
    }
    // A paragraph after the last paragraph of a section that is not the last ends that section: it carries the section break, as
    // in Word after Enter at the end of that paragraph (the writer moves the `w:sectPr`, bugs/docx-section-end-insert-refused.md).
    // Any other block would leave the section without a paragraph to carry its break.
    if section_position + 1 < section_count && index as usize == section.blocks.len() && !matches!(prepared, FlowBlock::Paragraph(_)) {
        return Err(DltError::invalid(
            "a section ends with the paragraph that carries its break: insert a table or picture before the section's last paragraph",
        ));
    }
    section.blocks.insert(index as usize, prepared);
    work.records.extend(new_records);
    for id in new_changed {
        changed.add(&id);
    }
    changed.add(section_id);
    Ok(())
}

/// Marks the new paragraphs and text runs of a block inserted with track changes on as tracked insertions. Protected
/// inline content cannot appear in a new paragraph (see `prepare_new_block`), so every new run is plain text.
fn mark_inserted(records: &mut Records) -> String {
    let date = model::now_utc();
    for rec in records.values_mut() {
        match rec {
            Rec::Paragraph { path: None, revision, .. } => *revision = Some(own_insertion(&date)),
            Rec::Run { atom: false, revision, .. } => *revision = Some(own_insertion(&date)),
            _ => {}
        }
    }
    date
}

/// The id of the paragraph that ends just before `index` in section `section_position`, when the block there is a paragraph.
fn previous_paragraph_id(work: &State, section_position: usize, index: usize) -> Option<Id> {
    let section = work.document.sections.get(section_position)?;
    match section.blocks.get(index.checked_sub(1)?)? {
        FlowBlock::Paragraph(p) => Some(p.id.clone()),
        _ => None,
    }
}

/// Whether a new run's field is direct formatting. A value equal to the document default, or to the default of an
/// omitted field (what a missing field becomes), is not set, so the style chain supplies it. Any other value is direct
/// when the style chain gives a different one.
fn run_field_is_direct<T: PartialEq>(value: &T, inherited: &T, document: &T, omitted: &T) -> bool {
    value != document && value != omitted && value != inherited
}

/// Text of a run in a new block: as `validate_edit_text`, but a form feed is allowed, since the writer saves it as a page break run.
pub(crate) fn validate_new_run_text(text: &str) -> DltResult<()> {
    validate_edit_text(&text.replace('\u{000C}', ""))
}

/// Validates a new block, quantizes its native values, and creates native records for its nodes. `before` is the list of
/// the paragraph before the insertion point; a list paragraph of the same kind, marker and level continues it. A new list
/// of the block shares a list of `lists` (the document's lists) of the same kind and marker.
#[allow(clippy::too_many_arguments)]
/// Word's Insert > Breaks > Next Page before block `index` of a section. The blocks from `index` go to a new section after it
/// with the same setup. The new section has no `w:sectPr` of its own: the writer writes a copy of the section's, without its
/// header and footer references, at the end of the new section, and the section keeps its own `w:sectPr` at its new last
/// paragraph (`write.rs` `new_sect_bytes`). A section that ends with a table gets an empty paragraph to carry the break, as
/// Word's break after a table does.
fn insert_section_break(
    work: &mut State,
    section_id: &str,
    index: u32,
    styles: &StyleTable,
    assets: &dyn AssetStore,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    let position = work.document.sections.iter().position(|s| s.id == section_id).ok_or_else(|| not_found("Section", section_id))?;
    let count = work.document.sections[position].blocks.len();
    let index = index as usize;
    if index == 0 || index >= count {
        return Err(DltError::invalid(format!(
            "a section break of section {section_id} goes before one of its blocks 1 to {}: each section keeps at least one block",
            count.saturating_sub(1)
        )));
    }
    if work.track_revisions {
        return Err(DltError::unsupported("a section break cannot be written as a tracked change"));
    }
    let like = match work.records.get(section_id) {
        Some(Rec::Section { sect: Some(path), .. }) => Some(path.clone()),
        Some(Rec::Section { sect: None, like }) => like.clone(),
        _ => return Err(DltError::new(ErrorCode::IntegrityError, format!("section {section_id} has no native record"))),
    };
    let existing = model::collect_ids(&work.document)?;
    let lists = DocumentLists::of(work);
    let mut new_changed = Vec::new();
    let section = &mut work.document.sections[position];
    let moved = section.blocks.split_off(index);
    if !matches!(section.blocks.last(), Some(FlowBlock::Paragraph(_))) {
        let format = styles.para_format_in(None, &ParaProps::default(), None);
        let mut mark = FlowBlock::Paragraph(Paragraph { id: String::new(), runs: Vec::new(), style_ref: None, format });
        let context = BlockContext { styles, assets, existing: &existing, lists: &lists };
        prepare_new_block(&mut mark, &context, &mut work.records, &mut new_changed, diagnostics, None, None)?;
        section.blocks.push(mark);
    }
    let setup = section.setup.clone();
    let id = new_id();
    work.document.sections.insert(position + 1, Section { id: id.clone(), setup, blocks: moved });
    work.records.insert(id.clone(), Rec::Section { sect: None, like });
    changed.add(&id);
    changed.add(section_id);
    for id in &new_changed {
        changed.add(id);
    }
    Ok(())
}

struct BlockContext<'a> {
    styles: &'a StyleTable,
    assets: &'a dyn AssetStore,
    existing: &'a BTreeSet<Id>,
    lists: &'a DocumentLists,
}

fn prepare_new_block(
    block: &mut FlowBlock,
    context: &BlockContext<'_>,
    records: &mut Records,
    changed: &mut Vec<Id>,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
    before: Option<(&model::ListRef, &designllm_contracts::ParagraphList)>,
    table: Option<&CellStyle<'_>>,
) -> DltResult<()> {
    let BlockContext { styles, assets, existing, lists } = *context;
    let mut fresh = BTreeSet::new();
    let mut check_id = |id: &mut Id| -> DltResult<()> {
        if id.is_empty() {
            *id = new_id();
        }
        if existing.contains(id) || !fresh.insert(id.clone()) {
            let mut error = DltError::new(ErrorCode::AlreadyExists, format!("id {id} already exists"));
            error.affected_ids = vec![id.clone()];
            return Err(error);
        }
        Ok(())
    };
    match block {
        FlowBlock::Paragraph(p) => {
            check_id(&mut p.id)?;
            designllm_flow::line_spacing::validate_percent(&p.format)?;
            if p.format.line_spacing_percent.is_some() && p.format.line_spacing != 0 {
                return Err(DltError::invalid("a paragraph takes either line_spacing or line_spacing_percent, not both"));
            }
            if let Some(style) = &p.style_ref {
                // A style without `w:type` is a paragraph style (ECMA-376, as `styles::list_flow_styles` lists it).
                match styles.styles.get(style).map(|def| def.kind.as_str()) {
                    None => return Err(DltError::invalid(format!("paragraph style {style} is not defined in this document"))),
                    Some("paragraph" | "") => {}
                    Some(kind) => return Err(DltError::invalid(format!("style {style} is a {kind} style, not a paragraph style"))),
                }
            }
            let mut quantized = p.format.clone();
            if !matches!(quantized.align.as_str(), "left" | "center" | "right" | "justify" | "distribute") {
                return Err(DltError::invalid(format!("align must be left, center, right, justify or distribute, got {}", quantized.align)));
            }
            quantize_format(&mut quantized, &p.id, diagnostics)?;
            checked_list(&mut quantized.list)?;
            let became_list = quantized.list.is_some();
            list_default_indents(&mut quantized, became_list);
            let inherited = styles.para_format_in(p.style_ref.as_deref(), &ParaProps::default(), table);
            let mut names = BTreeSet::new();
            if quantized.align != inherited.align {
                names.insert("align".to_string());
            }
            if quantized.space_before != inherited.space_before {
                names.insert("space_before".to_string());
            }
            if quantized.space_after != inherited.space_after {
                names.insert("space_after".to_string());
            }
            if crate::props::internal_line(&quantized) != crate::props::internal_line(&inherited) {
                names.insert("line_spacing".to_string());
            }
            if quantized.indent != inherited.indent {
                names.insert("indent".to_string());
            }
            let inherited_ind = styles.para_indents_in(p.style_ref.as_deref(), &ParaProps::default(), None, table);
            if quantized.left_indent != inherited_ind.left {
                names.insert("left_indent".to_string());
            }
            if quantized.right_indent != inherited_ind.right {
                names.insert("right_indent".to_string());
            }
            if quantized.list.is_some() {
                names.insert("list".to_string());
            }
            if quantized.page_break_before != inherited.page_break_before {
                names.insert("page_break_before".to_string());
            }
            if p.style_ref.is_some() {
                // With a style, a field equal to the default of an omitted field is left to the style, so a new
                // Heading 1 keeps its own spacing instead of taking the default (BUG-01).
                let omitted = ParagraphFormat::default();
                if quantized.align == omitted.align {
                    names.remove("align");
                }
                if quantized.space_before == omitted.space_before {
                    names.remove("space_before");
                }
                if quantized.space_after == omitted.space_after {
                    names.remove("space_after");
                }
                if crate::props::internal_line(&quantized) == crate::props::internal_line(&omitted) {
                    names.remove("line_spacing");
                }
                if quantized.indent == omitted.indent {
                    names.remove("indent");
                }
                if quantized.left_indent == omitted.left_indent {
                    names.remove("left_indent");
                }
                if quantized.right_indent == omitted.right_indent {
                    names.remove("right_indent");
                }
                if quantized.list.is_none() {
                    names.remove("list");
                }
            } else {
                // Without a style, the explicit format is direct formatting even when it equals the default.
                for name in PARA_NAMES {
                    names.insert(name.to_string());
                }
            }
            // The stored format is the effective one (direct or inherited), as `refresh_blocks` computes it.
            let mut direct_pp = ParaProps::default();
            if names.contains("align") {
                direct_pp.align = Some(quantized.align.clone());
            }
            if names.contains("space_before") {
                direct_pp.space_before = Some(quantized.space_before);
            }
            if names.contains("space_after") {
                direct_pp.space_after = Some(quantized.space_after);
            }
            if names.contains("line_spacing") {
                direct_pp.line_spacing = Some(crate::props::internal_line(&quantized));
                direct_pp.line_at_least = quantized.line_rule == Some(designllm_contracts::LineRule::AtLeast);
            }
            if names.contains("indent") {
                direct_pp.indent = Some(quantized.indent);
            }
            if names.contains("left_indent") {
                direct_pp.left = Some(quantized.left_indent);
            }
            if names.contains("right_indent") {
                direct_pp.right = Some(quantized.right_indent);
            }
            if names.contains("page_break_before") {
                direct_pp.page_break_before = Some(quantized.page_break_before);
            }
            // The indents and the list are the request's, which the direct names keep; the style gives what they omit.
            let requested_list = quantized.list.clone();
            let ind = styles.para_indents_in(p.style_ref.as_deref(), &direct_pp, None, table);
            quantized = styles.para_format_in(p.style_ref.as_deref(), &direct_pp, table);
            quantized.left_indent = ind.left;
            quantized.right_indent = ind.right;
            quantized.indent = ind.indent;
            quantized.list = requested_list;
            let list = quantized.list.as_ref().map(|requested| {
                // The list before the block is continued at the same level only; another level starts the list it asks for.
                let continued = before.filter(|(_, previous)| previous.level == requested.level);
                list_after_change(records, Some(lists), continued, requested)
            });
            p.format = quantized;
            changed.push(p.id.clone());
            records.insert(p.id.clone(), Rec::Paragraph { path: None, direct: names, tail: Vec::new(), revision: None, list, split_from: None, fresh_mark: false, format_change: None, fields: Vec::new(), deleted: Vec::new(), tracked_deleted: Vec::new(), bookmarks: Vec::new() });
            let mut run_ids = BTreeSet::new();
            for run in p.runs.iter_mut() {
                if run.id.is_empty() {
                    run.id = new_id();
                }
                check_id(&mut run.id)?;
                run_ids.insert(run.id.clone());
                if run.protected {
                    return Err(DltError::unsupported("a new paragraph cannot contain protected inline content"));
                }
                validate_new_run_text(&run.text)?;
                let inherited_run = styles.run_style_in(p.style_ref.as_deref(), None, &RunProps::default(), table);
                let document_run = styles.run_style(None, None, &RunProps::default());
                let omitted_run = Style::default();
                let mut direct = BTreeSet::new();
                if run_field_is_direct(&run.style.font_family, &inherited_run.font_family, &document_run.font_family, &omitted_run.font_family) {
                    direct.insert("font_family".to_string());
                }
                // An East Asian face of its own is written to `w:eastAsia`; a Latin face without one is a Latin font choice,
                // which Word writes to `w:cs` too.
                if run.style.east_asia_family.is_some() && run.style.east_asia_family != inherited_run.east_asia_family {
                    direct.insert("east_asia_family".to_string());
                } else if direct.contains("font_family") {
                    direct.insert("font_cs".to_string());
                }
                if run_field_is_direct(&run.style.font_size, &inherited_run.font_size, &document_run.font_size, &omitted_run.font_size) {
                    let (_, applied) = units::to_half_points(run.style.font_size)?;
                    run.style.font_size = applied;
                    direct.insert("font_size".to_string());
                }
                if run_field_is_direct(&run.style.color, &inherited_run.color, &document_run.color, &omitted_run.color) {
                    direct.insert("color".to_string());
                }
                if run_field_is_direct(&run.style.bold, &inherited_run.bold, &document_run.bold, &omitted_run.bold) {
                    direct.insert("bold".to_string());
                }
                if run_field_is_direct(&run.style.italic, &inherited_run.italic, &document_run.italic, &omitted_run.italic) {
                    direct.insert("italic".to_string());
                }
                if run_field_is_direct(&run.style.baseline, &inherited_run.baseline, &document_run.baseline, &omitted_run.baseline) {
                    direct.insert("baseline".to_string());
                }
                let on = |value: Option<bool>| value.unwrap_or(false);
                if run_field_is_direct(&on(run.style.underline), &on(inherited_run.underline), &on(document_run.underline), &false) {
                    direct.insert("underline".to_string());
                }
                if run_field_is_direct(&on(run.style.strikethrough), &on(inherited_run.strikethrough), &on(document_run.strikethrough), &false) {
                    direct.insert("strikethrough".to_string());
                }
                run.style = styles.run_style_in(p.style_ref.as_deref(), None, &RunProps {
                    font_family: direct.contains("font_family").then(|| run.style.font_family.clone()),
                    hansi_font: direct.contains("font_family").then(|| run.style.font_family.clone()),
                    east_asia_font: direct.contains("east_asia_family").then(|| run.style.east_asia_family.clone()).flatten(),
                    font_size: direct.contains("font_size").then_some(run.style.font_size),
                    color: direct.contains("color").then(|| run.style.color.clone()),
                    bold: direct.contains("bold").then_some(run.style.bold),
                    italic: direct.contains("italic").then_some(run.style.italic),
                    baseline: direct.contains("baseline").then_some(run.style.baseline).flatten(),
                    underline: direct.contains("underline").then_some(true),
                    strikethrough: direct.contains("strikethrough").then_some(true),
                    ..RunProps::default()
                }, table);
                records.insert(run.id.clone(), Rec::Run { origin: None, atom: false, direct, rstyle: None, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None });
                changed.push(run.id.clone());
            }
        }
        FlowBlock::Table(t) => {
            check_id(&mut t.id)?;
            // A new table is written with no `w:tblStyle` and no `w:tblLook` (`write.rs` `new_table`), so its cells take the
            // default table style, as they do on reopen. Its record is made with no look below.
            let cols = t.column_widths.len();
            let spans: Vec<Vec<(usize, usize)>> =
                t.rows.iter().map(|row| row.iter().map(|cell| (cell.column_span as usize, cell.row_span as usize)).collect()).collect();
            let places = table_places(&spans, cols);
            if t.rows.is_empty() || cols == 0 {
                return Err(DltError::invalid("a new table needs at least one row and one column width"));
            }
            let mut applied = Vec::with_capacity(cols);
            for (i, width) in t.column_widths.iter().enumerate() {
                if *width <= 0 {
                    return Err(DltError::invalid("column widths must be positive"));
                }
                let (_, value) = units::to_twips(*width)?;
                if value != *width {
                    diagnostics.push(diag::rounding(&format!("column_{i}"), *width, value, "twip", Some(&t.id)));
                }
                applied.push(value.max(1));
            }
            t.column_widths = applied;
            for (r, row) in t.rows.iter_mut().enumerate() {
                let spans: u32 = row.iter().map(|c| c.column_span).sum();
                if spans as usize != cols {
                    return Err(DltError::invalid(format!("table row covers {spans} columns, the table has {cols}")));
                }
                for (c, cell) in row.iter_mut().enumerate() {
                    if cell.row_span != 1 || cell.column_span == 0 {
                        return Err(DltError::unsupported("vertical merges cannot be created with insert_flow_block; insert unmerged cells"));
                    }
                    let table_style = styles.table_style_at(&TableLook::word_shading(None), places[r][c]);
                    check_id(&mut cell.id)?;
                    for child in cell.blocks.iter_mut() {
                        if let FlowBlock::Paragraph(cp) = child {
                            // The refusal names the paragraph, so it gets the id `prepare_new_block` would give it.
                            if cp.id.is_empty() {
                                cp.id = new_id();
                            }
                            if cp.format.page_break_before {
                                return Err(cell_page_break_refusal(&cp.id));
                            }
                        }
                        prepare_new_block(child, context, records, changed, diagnostics, None, Some(&table_style))?;
                    }
                    if cell.blocks.is_empty() {
                        return Err(DltError::invalid("a table cell needs at least one block"));
                    }
                    // A Word cell ends with a paragraph: a cell whose last block is a table is a damaged file to Word
                    // ("파일이 손상되었습니다"). Word's own nested table always has the cell's mark paragraph after it, with the
                    // formatting of the paragraph it was inserted from; the product adds that paragraph to the model, so the
                    // layout shows the line Word shows.
                    if matches!(cell.blocks.last(), Some(FlowBlock::Table(_))) {
                        let like = cell.blocks.iter().rev().find_map(|b| match b {
                            FlowBlock::Paragraph(p) => Some((p.style_ref.clone(), p.format.clone())),
                            _ => None,
                        });
                        let (style_ref, mut format) = like.unwrap_or_else(|| (None, ParagraphFormat { space_after: 0, ..ParagraphFormat::default() }));
                        format.list = None;
                        format.page_break_before = false;
                        let mut mark = FlowBlock::Paragraph(Paragraph { id: String::new(), runs: Vec::new(), style_ref, format });
                        prepare_new_block(&mut mark, context, records, changed, diagnostics, None, Some(&table_style))?;
                        cell.blocks.push(mark);
                    }
                    check_cell_format(cell)?;
                }
            }
            records.insert(t.id.clone(), Rec::Table { path: None, hidden: false, look: None });
            changed.push(t.id.clone());
        }
        FlowBlock::Image(node) => {
            check_id(&mut node.id)?;
            let asset = node.asset.clone().ok_or_else(|| DltError::invalid("a new picture needs an asset"))?;
            if !IMAGE_MIMES.contains(&asset.mime.as_str()) {
                return Err(DltError::unsupported(format!("picture type {} cannot be inserted into DOCX", asset.mime)));
            }
            if node.bounds.width <= 0 || node.bounds.height <= 0 || !(Size { width: node.bounds.width, height: node.bounds.height }).valid() {
                return Err(DltError::invalid("a new picture needs a positive size within 10 m"));
            }
            let bytes = assets.read(&asset)?;
            if designllm_contracts::sha256(&bytes) != asset.sha256 {
                return Err(DltError::new(ErrorCode::IntegrityError, "picture bytes do not match the asset hash"));
            }
            if node.bounds.x != 0 || node.bounds.y != 0 {
                diagnostics.push(diag::info(
                    diag::INLINE_PICTURE_POSITION_IGNORED,
                    format!("DOCX inline pictures follow text flow; requested position ({}, {}) EMU is ignored", node.bounds.x, node.bounds.y),
                    Some(&node.id),
                ));
            }
            node.bounds = Rect { x: 0, y: 0, width: node.bounds.width, height: node.bounds.height };
            records.insert(node.id.clone(), Rec::Image { path: None });
            changed.push(node.id.clone());
        }
        FlowBlock::Opaque { .. } => {
            return Err(DltError::unsupported("opaque blocks preserve imported content and cannot be inserted"));
        }
    }
    Ok(())
}

/// The cell formatting a new table writes (`write.rs` `new_table`): a `#RRGGBB` fill, a vertical alignment Word knows, and
/// padding that is not negative, rounded to whole twips as the file stores it.
fn check_cell_format(cell: &mut designllm_contracts::TableCell) -> DltResult<()> {
    if let Some(fill) = &cell.fill {
        units::color_file(fill).map_err(|_| DltError::invalid(format!("cell fill must be #RRGGBB, got {fill}")))?;
    }
    if let Some(align) = &cell.vertical_align {
        if !matches!(align.as_str(), "top" | "center" | "bottom") {
            return Err(DltError::invalid(format!("cell vertical_align must be top, center or bottom, got {align}")));
        }
    }
    let p = &mut cell.padding;
    for side in [&mut p.top, &mut p.right, &mut p.bottom, &mut p.left] {
        if let Some(value) = side.as_mut() {
            if *value < 0 {
                return Err(DltError::invalid("cell padding cannot be negative"));
            }
            *value = units::to_twips(*value)?.1;
        }
    }
    Ok(())
}

fn quantize_format(format: &mut ParagraphFormat, id: &Id, diagnostics: &mut Vec<designllm_contracts::Diagnostic>) -> DltResult<()> {
    let mut round = |field: &str, requested: i64| -> DltResult<i64> {
        if requested == 0 {
            return Ok(0);
        }
        let (_, value) = units::to_twips(requested)?;
        if value != requested {
            diagnostics.push(diag::rounding(field, requested, value, "twip", Some(id)));
        }
        Ok(value)
    };
    format.space_before = round("space_before", format.space_before)?;
    format.space_after = round("space_after", format.space_after)?;
    // Negative left and right indents are kept, as Word keeps them (`set_paragraph_format`).
    format.indent = round("indent", format.indent)?;
    format.left_indent = round("left_indent", format.left_indent)?;
    format.right_indent = round("right_indent", format.right_indent)?;
    if format.line_spacing > 0 {
        format.line_spacing = round("line_spacing", format.line_spacing)?;
    }
    Ok(())
}

/// Removes a block or a run. Protected content and cells are refused, because removing them would drop
/// XML that the model does not represent.
fn remove_node(work: &mut State, node_id: &str, changed: &mut Changed) -> DltResult<()> {
    // Run?
    if let Some((p, index)) = find_run_mut(&mut work.document, node_id) {
        if p.runs[index].protected {
            return Err(unsupported_with(diag::PROTECTED_INLINE, "protected inline content cannot be removed", Some(&node_id.to_string())));
        }
        let paragraph_id = p.id.clone();
        drop_run(p, &mut work.records, index)?;
        changed.add(node_id);
        changed.add(&paragraph_id);
        return Ok(());
    }
    // Section? cell? opaque?
    for section in &work.document.sections {
        if section.id == node_id {
            return Err(DltError::unsupported("removing a whole section is not supported"));
        }
    }
    // With track changes on, a paragraph is deleted as a tracked change and stays in the document.
    let tracked = work.track_revisions.then(model::now_utc);
    let mut removed_ids = Vec::new();
    for section_index in 0..work.document.sections.len() {
        let is_last = section_index + 1 == work.document.sections.len();
        let section = &mut work.document.sections[section_index];
        if let Some(index) = section.blocks.iter().position(|b| model::block_id(b).map(|id| id == node_id).unwrap_or(false)) {
            if matches!(section.blocks[index], FlowBlock::Opaque { .. }) {
                return Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(&node_id.to_string())));
            }
            if !is_last && index + 1 == section.blocks.len() {
                if tracked.is_some() {
                    return Err(DltError::unsupported("removing the section break paragraph would merge two sections"));
                }
                // Word deletes the break with its paragraph: the section's blocks join the next section and take its page
                // setup (measured, tests/word-oracle/paragraph_range_objects.py sections_all / sections_across, 396).
                guard_removable(&section.blocks[index], &work.records)?;
                merge_section_into_next(work, section_index, changed);
                return remove_node(work, node_id, changed);
            }
            guard_removable(&section.blocks[index], &work.records)?;
            // A paragraph whose mark is the inserted mark of the paragraph before it (the S1 layout) is removed outright,
            // and that inserted mark goes with it.
            let mark_owner = inserted_mark_before(&work.records, &section.blocks, index);
            if let (Some(date), FlowBlock::Paragraph(p)) = (&tracked, &mut section.blocks[index]) {
                if mark_owner.is_none() && !is_inserted_paragraph(&work.records, &p.id) {
                    mark_paragraph_deleted(p, &mut work.records, date, changed)?;
                    return Ok(());
                }
            }
            // Word cannot delete the paragraph mark in front of a table (the mark would join the table), so the paragraph
            // stays as an empty paragraph with its formatting. Only its text goes.
            if tracked.is_none() && matches!(section.blocks.get(index + 1), Some(FlowBlock::Table(_))) {
                if let FlowBlock::Paragraph(p) = &mut section.blocks[index] {
                    while !p.runs.is_empty() {
                        let run_id = p.runs[0].id.clone();
                        drop_run(p, &mut work.records, 0)?;
                        changed.add(&run_id);
                    }
                    changed.add(&p.id.clone());
                    return Ok(());
                }
            }
            if let Some(owner) = mark_owner {
                if let Some(Rec::Paragraph { revision, .. }) = work.records.get_mut(&owner) {
                    *revision = None;
                }
                changed.add(&owner);
            }
            let block = section.blocks.remove(index);
            collect_block_ids(&block, &mut removed_ids);
            // A removed picture takes its figure link with it.
            work.figure_links.retain(|link| !removed_ids.contains(&link.target_node_id));
            for id in &removed_ids {
                work.records.remove(id);
            }
            for id in removed_ids {
                changed.add(&id);
            }
            changed.add(&section.id.clone());
            return Ok(());
        }
        if remove_from_cells(&mut section.blocks, node_id, &mut removed_ids, &mut work.records, tracked.as_deref(), changed)?.is_some() {
            work.figure_links.retain(|link| !removed_ids.contains(&link.target_node_id));
            for id in &removed_ids {
                work.records.remove(id);
            }
            for id in removed_ids {
                changed.add(&id);
            }
            return Ok(());
        }
    }
    Err(not_found("Node", node_id))
}

/// Deletes the break between section `index` and the one after it, as Word does when the paragraph that carries it goes or
/// is joined to the next one (396): the section's blocks go before the next section's, and the joined section keeps the next
/// one's page setup, headers and footers. The paragraph that carried the break no longer writes its `w:sectPr`.
pub(crate) fn merge_section_into_next(work: &mut State, index: usize, changed: &mut Changed) {
    if index + 1 >= work.document.sections.len() {
        return;
    }
    let gone = work.document.sections.remove(index);
    let next = &mut work.document.sections[index];
    let mut blocks = gone.blocks;
    blocks.append(&mut next.blocks);
    next.blocks = blocks;
    changed.add(&gone.id);
    changed.add(&next.id.clone());
    work.records.remove(&gone.id);
}

/// Refuses a block that cannot leave the document: opaque content, a table whose merged cells the model does not hold,
/// or a paragraph with protected inline content. The markers of a paragraph (bookmarks, comment ranges, field codes) do
/// not refuse: they leave with the paragraph, and the writer refuses a removal that would leave one of their ranges open.
fn guard_removable(block: &FlowBlock, records: &Records) -> DltResult<()> {
    match block {
        FlowBlock::Opaque { id, .. } => Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(id))),
        FlowBlock::Paragraph(p) => {
            if p.runs.iter().any(|r| r.protected) {
                return Err(unsupported_with(diag::PROTECTED_INLINE, "a paragraph with protected inline content cannot be removed", Some(&p.id)));
            }
            Ok(())
        }
        FlowBlock::Table(t) => {
            if matches!(records.get(&t.id), Some(Rec::Table { hidden: true, .. })) {
                return Err(unsupported_with(diag::IRREGULAR_TABLE, "a table with merged cells cannot be removed", Some(&t.id)));
            }
            for row in &t.rows {
                for cell in row {
                    for child in &cell.blocks {
                        guard_removable(child, records)?;
                    }
                }
            }
            Ok(())
        }
        FlowBlock::Image(_) => Ok(()),
    }
}

fn collect_block_ids(block: &FlowBlock, out: &mut Vec<Id>) {
    match block {
        FlowBlock::Paragraph(p) => {
            out.push(p.id.clone());
            out.extend(p.runs.iter().map(|r| r.id.clone()));
        }
        FlowBlock::Table(t) => {
            out.push(t.id.clone());
            for row in &t.rows {
                for cell in row {
                    out.push(cell.id.clone());
                    for child in &cell.blocks {
                        collect_block_ids(child, out);
                    }
                }
            }
        }
        FlowBlock::Image(n) => out.push(n.id.clone()),
        FlowBlock::Opaque { id, .. } => out.push(id.clone()),
    }
}

/// Removes a block nested in table cells, or deletes its paragraph as a tracked change when `tracked` is set.
/// Returns `Some(())` when the block was found.
fn remove_from_cells(
    blocks: &mut [FlowBlock],
    node_id: &str,
    removed: &mut Vec<Id>,
    records: &mut Records,
    tracked: Option<&str>,
    changed: &mut Changed,
) -> DltResult<Option<()>> {
    for block in blocks.iter_mut() {
        if let FlowBlock::Table(t) = block {
            for row in t.rows.iter_mut() {
                for cell in row.iter_mut() {
                    if let Some(index) = cell.blocks.iter().position(|b| model::block_id(b).map(|id| id == node_id).unwrap_or(false)) {
                        if matches!(cell.blocks[index], FlowBlock::Opaque { .. }) {
                            let id = model::block_id(&cell.blocks[index]).cloned().unwrap_or_default();
                            return Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(&id)));
                        }
                        guard_removable(&cell.blocks[index], records)?;
                        if let (Some(date), FlowBlock::Paragraph(p)) = (tracked, &mut cell.blocks[index]) {
                            if !is_inserted_paragraph(records, &p.id) {
                                mark_paragraph_deleted(p, records, date, changed)?;
                                return Ok(Some(()));
                            }
                        }
                        if cell.blocks.len() == 1 {
                            return Err(DltError::invalid("a table cell must keep at least one block"));
                        }
                        let block = cell.blocks.remove(index);
                        collect_block_ids(&block, removed);
                        return Ok(Some(()));
                    }
                    if let Some(found) = remove_from_cells(&mut cell.blocks, node_id, removed, records, tracked, changed)? {
                        return Ok(Some(found));
                    }
                }
            }
        }
    }
    Ok(None)
}

/// True for a paragraph that this session inserted with its own mark as the tracked insertion. Removing it removes it outright.
fn is_inserted_paragraph(records: &Records, id: &str) -> bool {
    matches!(records.get(id), Some(Rec::Paragraph { path: None, split_from: None, revision: Some(Revision::Inserted { .. }), .. }))
}

/// The paragraph before block `index` when that block is a paragraph this session inserted whose mark is the inserted mark
/// of the paragraph before it (the layout of `insert_block` with track changes on). Removing the block also clears that
/// mark, so the paragraph before goes back to its original mark.
fn inserted_mark_before(records: &Records, blocks: &[FlowBlock], index: usize) -> Option<Id> {
    let FlowBlock::Paragraph(p) = blocks.get(index)? else { return None };
    if !matches!(records.get(&p.id), Some(Rec::Paragraph { path: None, split_from: None, revision: None, .. })) {
        return None;
    }
    let FlowBlock::Paragraph(before) = blocks.get(index.checked_sub(1)?)? else { return None };
    match records.get(&before.id) {
        Some(Rec::Paragraph { revision: Some(Revision::Inserted { .. }), .. }) => Some(before.id.clone()),
        _ => None,
    }
}

/// The first run that keeps its text when a paragraph is deleted: its style, direct properties, character style, original
/// element and id.
type KeptRun = (Style, BTreeSet<String>, Option<String>, Option<usize>, Id);

/// Deletes a paragraph as a tracked change, as Word does with track changes on. The paragraph stays in place with its
/// markers (bookmarks, comment ranges and references, field codes). Its text becomes one deletion run, and its paragraph
/// mark is a deleted mark. A run that this session inserted is removed outright. The markers of the runs keep their
/// order: those before the deletion stay in front of it, the others follow it.
fn mark_paragraph_deleted(p: &mut Paragraph, records: &mut Records, date: &str, changed: &mut Changed) -> DltResult<()> {
    if !matches!(records.get(&p.id), Some(Rec::Paragraph { .. })) {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("paragraph {} has no native record", p.id)));
    }
    let mut deleted = String::new();
    let mut before: Vec<usize> = Vec::new();
    let mut after: Vec<usize> = Vec::new();
    // The comment range marks among `before` and `after`.
    let (mut before_starts, mut before_ends, mut after_starts, mut after_ends): (Vec<usize>, Vec<usize>, Vec<usize>, Vec<usize>) = Default::default();
    let mut kept: Option<KeptRun> = None;
    for run in std::mem::take(&mut p.runs) {
        let (lead, range_starts, range_ends, origin, direct, rstyle, revision) = match records.remove(&run.id) {
            Some(Rec::Run { lead, range_starts, range_ends, origin, direct, rstyle, revision, .. }) => {
                (lead, range_starts, range_ends, origin, direct, rstyle, revision)
            }
            _ => (Vec::new(), Vec::new(), Vec::new(), None, BTreeSet::new(), None, None),
        };
        changed.add(&run.id);
        // This engine's own insertions leave with the paragraph. Another author's insertion keeps its text in the deletion
        // (its own insertion element is not kept here; 184 leaves that case open).
        let text = match revision {
            Some(Revision::Inserted { author, .. }) if author == model::REVISION_AUTHOR => None,
            Some(Revision::Inserted { .. }) | None => Some(run.text.clone()),
            Some(Revision::Deleted { text, .. }) => Some(text),
        };
        match text {
            Some(text) => {
                deleted.push_str(&text);
                if kept.is_none() {
                    before.extend(lead);
                    before_starts.extend(range_starts);
                    before_ends.extend(range_ends);
                    kept = Some((run.style.clone(), direct, rstyle, origin, run.id.clone()));
                } else {
                    after.extend(lead);
                    after_starts.extend(range_starts);
                    after_ends.extend(range_ends);
                }
            }
            None if kept.is_none() => {
                before.extend(lead);
                before_starts.extend(range_starts);
                before_ends.extend(range_ends);
            }
            None => {
                after.extend(lead);
                after_starts.extend(range_starts);
                after_ends.extend(range_ends);
            }
        }
    }
    let mut tail = Vec::new();
    match kept {
        Some((style, direct, rstyle, origin, id)) if !deleted.is_empty() => {
            p.runs.push(TextRun { style, ..TextRun::new(id.clone(), String::new()) });
            let revision = Some(Revision::Deleted { date: date.to_string(), text: deleted, within: None, id: None });
            let from = origin.and(run_from(records, &id));
            records.insert(
                id.clone(),
                Rec::Run { origin, atom: false, direct, rstyle, lead: before, range_starts: before_starts, range_ends: before_ends, revision, note: None, link: None, from },
            );
            changed.add(&id);
        }
        _ => tail.extend(before),
    }
    tail.extend(after);
    if let Some(Rec::Paragraph { tail: stored, revision, .. }) = records.get_mut(&p.id) {
        tail.extend(std::mem::take(stored));
        *revision = Some(Revision::Deleted { date: date.to_string(), text: String::new(), within: None, id: None });
        *stored = tail;
    }
    changed.add(&p.id);
    Ok(())
}

#[cfg(test)]
mod line_spacing_tests {
    use super::*;
    use crate::parse::parse_document;
    use std::collections::BTreeMap;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::invalid("no assets in this test"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::invalid("no assets in this test"))
        }
    }

    /// One paragraph whose only run has the run properties `run_props`.
    fn one_paragraph(run_props: &str) -> (State, StyleTable) {
        let styles = StyleTable::parse(None).unwrap();
        let xml = format!(
            r#"<w:document {NS}><w:body><w:p><w:r><w:rPr>{run_props}</w:rPr><w:t>Line sample</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        let state = State {
            document: parsed.document,
            records: parsed.records,
            overrides: Overrides::default(),
            figure_links: Vec::new(),
            track_revisions: false,
        };
        (state, styles)
    }

    fn paragraph_id(state: &State) -> String {
        match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("paragraph expected"),
        }
    }

    fn format_of(state: &State) -> ParagraphFormat {
        match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.format.clone(),
            _ => panic!("paragraph expected"),
        }
    }

    fn set_format(state: &mut State, styles: &StyleTable, format: ParagraphFormat) -> DltResult<()> {
        let paragraph_id = paragraph_id(state);
        apply_operations(state, &[Operation::SetParagraphFormat { paragraph_id, format }], styles, &NoAssets).map(|_| ())
    }

    /// An automatic multiple is `line_spacing_percent`: the percentage is kept, and the stored pitch is derived from the
    /// largest font size of the paragraph (`flow::line_spacing`), so 12 pt at 150 percent stores 18 pt.
    #[test]
    fn a_percentage_is_kept_and_the_pitch_follows_the_font() {
        let (mut state, styles) = one_paragraph(r#"<w:sz w:val="24"/>"#);
        for percent in [100, 115, 150, 200] {
            let format = ParagraphFormat { line_spacing_percent: Some(percent), ..ParagraphFormat::default() };
            set_format(&mut state, &styles, format).unwrap();
            let stored = format_of(&state);
            assert_eq!(stored.line_spacing_percent, Some(percent));
            assert_eq!(stored.line_spacing, designllm_flow::line_spacing::percent_line_pitch(12 * EMU_PER_PT, i64::from(percent)));
        }
        let at_150 = ParagraphFormat { line_spacing_percent: Some(150), ..ParagraphFormat::default() };
        set_format(&mut state, &styles, at_150).unwrap();
        assert_eq!(format_of(&state).line_spacing, 18 * EMU_PER_PT);
    }

    #[test]
    fn a_percentage_and_a_pitch_cannot_both_be_set_and_the_range_is_checked() {
        let (mut state, styles) = one_paragraph(r#"<w:sz w:val="24"/>"#);
        let both = ParagraphFormat { line_spacing: 18 * EMU_PER_PT, line_spacing_percent: Some(150), ..ParagraphFormat::default() };
        assert!(set_format(&mut state, &styles, both).is_err());
        let zero = ParagraphFormat { line_spacing_percent: Some(0), ..ParagraphFormat::default() };
        assert!(set_format(&mut state, &styles, zero).is_err());
    }

    /// The DOCX value of a percentage is `w:line` in 240ths of a line with `w:lineRule="auto"`, and back.
    #[test]
    fn a_percentage_and_w_line_convert_both_ways() {
        for (percent, line) in [(100, 240), (115, 276), (150, 360), (200, 480)] {
            assert_eq!(crate::props::auto_units(percent), line, "{percent} percent");
            assert_eq!(crate::props::percent_of_auto(line), percent, "w:line {line}");
        }
    }

    /// A file with `w:line="360"` and the automatic rule reads as 150 percent, and its stored pitch follows the font.
    #[test]
    fn an_automatic_w_line_is_read_as_a_percentage() {
        let styles = StyleTable::parse(None).unwrap();
        let xml = format!(
            r#"<w:document {NS}><w:body><w:p><w:pPr><w:spacing w:line="360" w:lineRule="auto"/></w:pPr><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>Line sample</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(p) = &parsed.document.sections[0].blocks[0] else { panic!("paragraph expected") };
        assert_eq!(p.format.line_spacing_percent, Some(150));
        assert_eq!(p.format.line_spacing, 18 * EMU_PER_PT);
    }
}

#[cfg(test)]
mod design_link_readback_tests {
    use super::*;
    use std::collections::BTreeMap;
    use crate::write::{encode_package, main_document_part, read_rels, STYLES_PART};
    use crate::styles::StyleTable;
    use designllm_contracts::{AssetRef, AssetStore, DltError, DltResult, Operation, StylePatch};
    use designllm_package::Package;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::unsupported("no assets"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
    }

    /// The model of a package, read the way the engine reads it: styles, then the document with its relationships.
    fn read_model(bytes: &[u8]) -> (State, StyleTable) {
        let package = Package::open(bytes).unwrap();
        let styles = StyleTable::parse_with_theme(package.part(STYLES_PART).ok(), None).unwrap();
        let doc_part = main_document_part(&package).unwrap();
        let rels = read_rels(&package, &doc_part).unwrap();
        let rels_map: BTreeMap<String, String> = rels
            .iter()
            .map(|r| (r.id.clone(), designllm_package::opc::resolve_target(&doc_part, &r.target).unwrap_or_default()))
            .collect();
        let document = package.part(&doc_part).unwrap().to_vec();
        let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
        let parsed = crate::parse::parse_document(&document, &styles, &rels_map, &read).unwrap();
        let state = State {
            document: parsed.document,
            records: parsed.records,
            overrides: Default::default(),
            figure_links: Vec::new(),
            track_revisions: false,
        };
        (state, styles)
    }

    /// A named-style colour change on the design-system fixture, with and without clearing the direct formatting of
    /// the style's paragraphs (desktop tests `design_system_policy_gui_and_mcp_same_result` and
    /// `docx_consumer_follows_publisher_update_and_undo`). The model must equal the written document as it reads back,
    /// block by block.
    #[test]
    fn a_named_style_change_on_the_design_fixture_reads_back_as_the_model() {
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        for clear in [false, true] {
            let (mut state, base) = read_model(original);
            let ops = vec![Operation::SetNamedStyle {
                name: "LunaTitle".into(),
                patch: StylePatch { color: Some("#C00000".into()), ..StylePatch::default() },
                clear_overrides: clear,
            }];
            apply_operations(&mut state, &ops, &base, &NoAssets).unwrap();
            let written = encode_package(original, &state, &base, &NoAssets).unwrap();
            let (read_back, _) = read_model(&written);
            let expected = crate::model::flatten(&state.document);
            let actual = crate::model::flatten(&read_back.document);
            assert_eq!(expected.len(), actual.len(), "clear={clear}: block count");
            for (index, (e, a)) in expected.iter().zip(actual.iter()).enumerate() {
                assert!(
                    e.canon == a.canon,
                    "clear={clear}: block {index} differs\nmodel:   {}\nwritten: {}",
                    e.canon,
                    a.canon
                );
            }
        }
    }

    /// Indents and list membership under a style change: a paragraph takes its left indent from its style, and a numbered
    /// paragraph takes it from its list level (the level wins over the style). Both must read back as the model.
    #[test]
    fn a_style_change_keeps_the_indents_and_the_list_of_each_paragraph() {
        let styles_xml = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:pPrDefault/><w:rPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="1440"/></w:pPr></w:style></w:styles>"#;
        let numbering_xml = br#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;
        let body = r#"<w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>Quoted</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Quote"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Listed</w:t></w:r></w:p><w:p><w:r><w:t>Plain</w:t></w:r></w:p>"#;
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part(STYLES_PART, styles_xml.to_vec()).unwrap();
        package.set_part("word/numbering.xml", numbering_xml.to_vec()).unwrap();
        let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        let doc_part = main_document_part(&package).unwrap();
        package.set_part(&doc_part, xml.into_bytes()).unwrap();
        let original = package.encode().unwrap();

        let (mut state, base) = read_model(&original);
        let indents: Vec<i64> = state.document.sections[0].blocks.iter().filter_map(|b| match b {
            FlowBlock::Paragraph(p) => Some(p.format.left_indent),
            _ => None,
        }).collect();
        assert_eq!(indents, vec![1440 * 635, 720 * 635, 0], "the model reads the style, the list level and the default");
        let ops = vec![Operation::SetNamedStyle {
            name: "Quote".into(),
            patch: StylePatch { align: Some("center".into()), ..StylePatch::default() },
            clear_overrides: false,
        }];
        apply_operations(&mut state, &ops, &base, &NoAssets).unwrap();
        let written = encode_package(&original, &state, &base, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        let expected = crate::model::flatten(&state.document);
        let actual = crate::model::flatten(&read_back.document);
        assert_eq!(expected.len(), actual.len(), "block count");
        for (index, (e, a)) in expected.iter().zip(actual.iter()).enumerate() {
            assert!(e.canon == a.canon, "block {index} differs\nmodel:   {}\nwritten: {}", e.canon, a.canon);
        }
    }

    /// The officeDocument relationship may name any main document part (here `word/document2.xml`). An edit writes that
    /// part and its own relationships part, a new list goes into a numbering part it relates, and the parts an edit may
    /// change (the ones the preservation manifest leaves mutable) are named from it.
    #[test]
    fn a_main_document_part_with_another_name_is_edited_in_place() {
        use crate::write::{mutable_parts, DOCUMENT_RELS_PART, MAIN_DOCUMENT_PART};
        use designllm_contracts::{ParagraphFormat, ParagraphList, TextListKind};
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let body = r#"<w:p><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#;
        let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        let rels = package.part(DOCUMENT_RELS_PART).unwrap().to_vec();
        package.remove_part(MAIN_DOCUMENT_PART).unwrap();
        package.remove_part(DOCUMENT_RELS_PART).unwrap();
        package.set_part("word/document2.xml", xml.into_bytes()).unwrap();
        package.set_part("word/_rels/document2.xml.rels", rels).unwrap();
        for part in ["_rels/.rels", "[Content_Types].xml"] {
            let text = String::from_utf8(package.part(part).unwrap().to_vec()).unwrap();
            package.set_part(part, text.replace("word/document.xml", "word/document2.xml").into_bytes()).unwrap();
        }
        let original = package.encode().unwrap();
        let package = Package::open(&original).unwrap();
        assert_eq!(
            mutable_parts(&package, &main_document_part(&package).unwrap()).unwrap(),
            ["word/document2.xml", "word/_rels/document2.xml.rels", "word/styles.xml", "word/numbering.xml", "[Content_Types].xml"]
        );

        let (mut state, styles) = read_model(&original);
        let mut ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| ids.push(p.id.clone()));
        let bullet = ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }), ..ParagraphFormat::default() };
        apply_operations(&mut state, &[Operation::SetParagraphFormat { paragraph_id: ids[0].clone(), format: bullet }], &styles, &NoAssets).unwrap();
        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let saved = Package::open(&written).unwrap();
        assert!(!saved.has_part(MAIN_DOCUMENT_PART) && !saved.has_part(DOCUMENT_RELS_PART), "no part is written under the default names");
        let saved_rels = read_rels(&saved, "word/document2.xml").unwrap();
        assert!(saved_rels.iter().any(|r| r.rel_type == crate::write::REL_NUMBERING && r.target == "numbering.xml"));
        assert!(saved.has_part("word/numbering.xml"));
        let (read_back, _) = read_model(&written);
        let mut lists = Vec::new();
        designllm_flow::tree::for_each_paragraph(&read_back.document, |p| lists.push(p.format.list.clone()));
        assert_eq!(lists, [Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }), None]);
    }

    /// Lists and indents set by `SetParagraphFormat` read back as the model: a bullet with a right indent (its default
    /// left and hanging indents apply), a numbered list at level 1 with its own marker, then the list removed. The lists
    /// DesignLLMTool creates are defined in `word/numbering.xml`, which the package relates and types.
    #[test]
    fn a_list_and_indents_set_on_paragraphs_read_back_as_the_model() {
        use designllm_contracts::{ParagraphFormat, ParagraphList, TextListKind};
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        let (mut state, styles) = read_model(original);
        let mut ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| ids.push(p.id.clone()));
        assert!(ids.len() >= 2, "the fixture has two paragraphs");
        let bullet = ParagraphFormat {
            list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }),
            right_indent: 127_000,
            ..ParagraphFormat::default()
        };
        let numbered = ParagraphFormat {
            list: Some(ParagraphList { kind: TextListKind::Numbered, level: 1, marker: Some("(%1)".into()) }),
            left_indent: 1_270_000,
            indent: -254_000,
            ..ParagraphFormat::default()
        };
        let ops = vec![
            Operation::SetParagraphFormat { paragraph_id: ids[0].clone(), format: bullet },
            Operation::SetParagraphFormat { paragraph_id: ids[1].clone(), format: numbered },
        ];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let written = encode_package(original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        let mut formats = Vec::new();
        designllm_flow::tree::for_each_paragraph(&read_back.document, |p| formats.push(p.format.clone()));
        assert_eq!(formats[0].list, Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }));
        assert_eq!((formats[0].left_indent, formats[0].indent, formats[0].right_indent), (457_200, -228_600, 127_000));
        assert_eq!(
            formats[1].list,
            Some(ParagraphList { kind: TextListKind::Numbered, level: 1, marker: Some("(%1)".into()) })
        );
        assert_eq!((formats[1].left_indent, formats[1].indent), (1_270_000, -254_000));

        let package = Package::open(&written).unwrap();
        let numbering = String::from_utf8(package.part("word/numbering.xml").unwrap().to_vec()).unwrap();
        assert!(numbering.contains(r#"w:lvlText w:val="(%2)""#), "level 1 of the numbered list");
        assert!(numbering.contains(r#"<w:num w:numId="1000001">"#), "one w:num per created list");
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        assert!(types.contains("/word/numbering.xml"), "the new numbering part is typed");

        let removed = ParagraphFormat { left_indent: 457_200, indent: -228_600, right_indent: 127_000, ..ParagraphFormat::default() };
        let ops = vec![Operation::SetParagraphFormat { paragraph_id: ids[0].clone(), format: removed }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let written = encode_package(original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        let mut formats = Vec::new();
        designllm_flow::tree::for_each_paragraph(&read_back.document, |p| formats.push(p.format.clone()));
        assert_eq!(formats[0].list, None, "the list is removed");
        assert_eq!((formats[0].left_indent, formats[0].indent, formats[0].right_indent), (457_200, -228_600, 127_000));
    }

    /// A request the file cannot hold is refused and the document is not changed: an indent beyond 1 m, a list level
    /// above 8, a bullet marker of more than one character, and a number marker without `%1`. A negative indent is
    /// held (`w:left` and `w:right` are signed), so it is not among them.
    #[test]
    fn a_list_or_indent_the_file_cannot_hold_is_refused() {
        use designllm_contracts::{ParagraphFormat, ParagraphList, TextListKind};
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        let beyond = 1_000 * designllm_contracts::EMU_PER_MM + 635;
        let refused = [
            ParagraphFormat { left_indent: -beyond, ..ParagraphFormat::default() },
            ParagraphFormat { right_indent: -beyond, ..ParagraphFormat::default() },
            ParagraphFormat {
                list: Some(ParagraphList { kind: TextListKind::Bullet, level: 9, marker: None }),
                ..ParagraphFormat::default()
            },
            ParagraphFormat {
                list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: Some("ab".into()) }),
                ..ParagraphFormat::default()
            },
            ParagraphFormat {
                list: Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: Some("(%2)".into()) }),
                ..ParagraphFormat::default()
            },
        ];
        for (index, format) in refused.into_iter().enumerate() {
            let (mut state, styles) = read_model(original);
            let mut first = None;
            designllm_flow::tree::for_each_paragraph(&state.document, |p| {
                first.get_or_insert_with(|| p.id.clone());
            });
            let paragraph_id = first.expect("a paragraph");
            let ops = vec![Operation::SetParagraphFormat { paragraph_id, format }];
            assert!(apply_operations(&mut state, &ops, &styles, &NoAssets).is_err(), "refusal {index} is an error");
        }
    }

    /// A superscript set on a named style, and a subscript set on the first grapheme of its paragraph, read back as the
    /// model: the first run keeps the direct subscript, the rest of the paragraph the style's superscript.
    #[test]
    fn a_baseline_on_a_style_and_on_a_run_reads_back_as_the_model() {
        use designllm_contracts::{TextBaseline, TextRange};
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        let (mut state, styles) = read_model(original);
        let mut ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| ids.push(p.id.clone()));
        let ops = vec![
            Operation::SetNamedStyle {
                name: "LunaTitle".into(),
                patch: StylePatch { baseline: Some(TextBaseline::Superscript), ..StylePatch::default() },
                clear_overrides: false,
            },
            Operation::SetTextStyleRange {
                range: TextRange { paragraph_id: ids[0].clone(), start: 0, end: 1 },
                patch: StylePatch { baseline: Some(TextBaseline::Subscript), ..StylePatch::default() },
            },
        ];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let written = encode_package(original, &state, &styles, &NoAssets).unwrap();
        let (read_back, read_styles) = read_model(&written);
        assert_eq!(read_styles.model_style("LunaTitle").baseline, Some(TextBaseline::Superscript));
        let runs: Vec<Option<TextBaseline>> = match &read_back.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.style.baseline).collect(),
            _ => panic!("paragraph expected"),
        };
        assert_eq!(runs.first().copied().flatten(), Some(TextBaseline::Subscript), "the first grapheme is set directly: {runs:?}");
        assert!(runs.len() > 1 && runs[1..].iter().all(|b| *b == Some(TextBaseline::Superscript)), "the rest keeps the style's superscript: {runs:?}");
    }

    /// Underline and strikethrough are written to the run they are set on and read back as the model. A cleared run takes
    /// the value of its style again, and underline is refused on a named style (only text ranges write it).
    #[test]
    fn underline_and_strikethrough_on_a_range_read_back_clear_and_stay_off_named_styles() {
        use designllm_contracts::{FlowDocument, StyleField, TextRange};
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        let (mut state, styles) = read_model(original);
        let mut ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| ids.push(p.id.clone()));
        let range = TextRange { paragraph_id: ids[0].clone(), start: 0, end: 1 };
        let first_run = |doc: &FlowDocument| match &doc.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => (p.runs[0].style.underline, p.runs[0].style.strikethrough),
            _ => panic!("paragraph expected"),
        };
        let set = vec![Operation::SetTextStyleRange {
            range: range.clone(),
            patch: StylePatch { underline: Some(true), strikethrough: Some(true), ..StylePatch::default() },
        }];
        apply_operations(&mut state, &set, &styles, &NoAssets).unwrap();
        let written = encode_package(original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        assert_eq!(first_run(&read_back.document), (Some(true), Some(true)), "set on the run and read back");

        let mut named = read_model(original).0;
        let mut named_ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&named.document, |p| named_ids.push(p.id.clone()));
        let refused = vec![Operation::SetNamedStyle {
            name: "LunaTitle".into(),
            patch: StylePatch { underline: Some(true), ..StylePatch::default() },
            clear_overrides: false,
        }];
        let err = apply_operations(&mut named, &refused, &styles, &NoAssets).err().expect("refused");
        assert!(err.message.contains("StylePatch.underline"), "named style refusal: {}", err.message);
        let bad_clear = vec![Operation::SetTextStyleRange {
            range: TextRange { paragraph_id: named_ids[0].clone(), start: 0, end: 1 },
            patch: StylePatch { clear: [StyleField::FontWeight].into_iter().collect(), ..StylePatch::default() },
        }];
        let err = apply_operations(&mut named, &bad_clear, &styles, &NoAssets).err().expect("refused");
        assert!(err.message.contains("StylePatch.clear.font_weight"), "clear refusal: {}", err.message);

        let mut cleared = read_model(&written).0;
        let mut cleared_ids = Vec::new();
        designllm_flow::tree::for_each_paragraph(&cleared.document, |p| cleared_ids.push(p.id.clone()));
        let clear = vec![Operation::SetTextStyleRange {
            range: TextRange { paragraph_id: cleared_ids[0].clone(), start: 0, end: 1 },
            patch: StylePatch { clear: [StyleField::Underline, StyleField::Strikethrough].into_iter().collect(), ..StylePatch::default() },
        }];
        apply_operations(&mut cleared, &clear, &styles, &NoAssets).unwrap();
        assert_eq!(first_run(&cleared.document), (None, None), "a cleared run takes the style value");
        let written_clear = encode_package(&written, &cleared, &styles, &NoAssets).unwrap();
        let (again, _) = read_model(&written_clear);
        assert_eq!(first_run(&again.document), (None, None), "the cleared value is not written");
    }

    /// The numbering of the list fixtures: one decimal list (`numId` 1) with the levels `%1.` and `%2)`.
    const DECIMAL_NUMBERING: &str = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2)"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;

    /// A paragraph of the file's decimal list (`numId` 1) at `level`.
    fn numbered_item(level: u8, text: &str) -> String {
        format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
    }

    /// A blank package whose body is `body`, with `DECIMAL_NUMBERING` as its numbering part.
    fn package_with_body(body: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/numbering.xml", DECIMAL_NUMBERING.as_bytes().to_vec()).unwrap();
        let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        let doc_part = main_document_part(&package).unwrap();
        package.set_part(&doc_part, xml.into_bytes()).unwrap();
        package.encode().unwrap()
    }

    /// The operation that inserts a paragraph `text` of `list` at `index` of the first section.
    fn insert_list_item(state: &State, index: u32, text: &str, list: designllm_contracts::ParagraphList) -> Operation {
        let format = ParagraphFormat { list: Some(list), ..ParagraphFormat::default() };
        let paragraph = Paragraph { id: String::new(), runs: vec![TextRun::new(String::new(), text)], style_ref: None, format };
        Operation::InsertFlowBlock { section_id: state.document.sections[0].id.clone(), index, block: FlowBlock::Paragraph(paragraph) }
    }

    /// The id of the paragraph at `index` of the first section.
    fn paragraph_id_at(state: &State, index: usize) -> String {
        match &state.document.sections[0].blocks[index] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("a paragraph is expected at {index}"),
        }
    }

    /// The list reference of the paragraph at `index` of the first section.
    fn list_ref_at(state: &State, index: usize) -> model::ListRef {
        match state.records.get(&paragraph_id_at(state, index)) {
            Some(Rec::Paragraph { list: Some(reference), .. }) => reference.clone(),
            other => panic!("no list reference at {index}: {other:?}"),
        }
    }

    /// The markers of the list paragraphs of a saved package, in document order, counted from its numbering part.
    fn list_markers(written: &[u8], state: &State) -> Vec<String> {
        let package = Package::open(written).unwrap();
        let numbering = crate::numbering::Numbering::parse(package.part("word/numbering.xml").ok()).unwrap();
        let mut counters = crate::numbering::Counters::default();
        let mut markers = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| {
            if let (Some(list), Some(Rec::Paragraph { list: Some(reference), .. })) = (&p.format.list, state.records.get(&p.id)) {
                markers.push(counters.next(&numbering, reference.num_id, list.level).unwrap().0);
            }
        });
        markers
    }

    /// Table cell paragraphs that carry the list's `w:numPr` are items of that list (Word 16, bug 319): they number on from
    /// the items above the table, a hidden continuation cell of a vertical merge counts no item, a cell paragraph without
    /// `w:numPr` gets no marker, and an empty paragraph after the table with the `w:numPr` takes the next number.
    #[test]
    fn list_items_in_table_cells_continue_the_body_list_as_word_does() {
        let plain = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
        let cell = |content: String, merge: &str| format!("<w:tc><w:tcPr><w:tcW w:w=\"2000\" w:type=\"dxa\"/>{merge}</w:tcPr>{content}</w:tc>");
        let restart = "<w:vMerge w:val=\"restart\"/>";
        let table = format!(
            "<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
            cell(numbered_item(0, "Cell"), restart),
            cell(plain("Plain cell"), ""),
            cell(numbered_item(0, ""), "<w:vMerge/>"),
            cell(numbered_item(0, "Lower"), ""),
        );
        let body = format!("{}{}{table}{}", numbered_item(0, "Alpha"), numbered_item(0, "Bravo"), numbered_item(0, ""));
        let original = package_with_body(&body);
        let (state, _) = read_model(&original);
        assert_eq!(list_markers(&original, &state), ["1.", "2.", "3.", "4.", "5."]);
        let mut unlisted = Vec::new();
        designllm_flow::tree::for_each_paragraph(&state.document, |p| {
            if p.format.list.is_none() {
                unlisted.push(p.runs.iter().map(|run| run.text.as_str()).collect::<String>());
            }
        });
        assert_eq!(unlisted, ["Plain cell"]);
    }

    /// Enter after a list item continues its list (measured, bug 140): a list paragraph inserted after an item of the same
    /// kind, marker and level takes that item's `w:numId`, so the labels run on and the numbering gets no new list. The same
    /// holds for a bullet list DesignLLMTool created.
    #[test]
    fn an_inserted_list_item_continues_the_list_before_it() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let body = format!("{}{}<w:p><w:r><w:t>Plain</w:t></w:r></w:p>", numbered_item(0, "Alpha"), numbered_item(0, "Bravo"));
        let original = package_with_body(&body);
        let (mut state, styles) = read_model(&original);
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let ops = vec![insert_list_item(&state, 1, "Inserted", decimal)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_eq!(list_ref_at(&state, 1).num_id, 1, "the inserted item takes the numId of the item before it");
        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        assert_eq!(list_ref_at(&read_back, 1).num_id, 1, "the saved item keeps that numId");
        assert_eq!(list_markers(&written, &read_back), ["1.", "2.", "3."], "the labels run on across the inserted item");

        let original = package_with_body("<w:p><w:r><w:t>Plain</w:t></w:r></w:p>");
        let (mut state, styles) = read_model(&original);
        let bullet = ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None };
        let format = ParagraphFormat { list: Some(bullet.clone()), ..ParagraphFormat::default() };
        let set = vec![Operation::SetParagraphFormat { paragraph_id: paragraph_id_at(&state, 0), format }];
        apply_operations(&mut state, &set, &styles, &NoAssets).unwrap();
        let created = list_ref_at(&state, 0).num_id;
        let ops = vec![insert_list_item(&state, 1, "Inserted", bullet)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_eq!(list_ref_at(&state, 1), list_ref_at(&state, 0), "the bullet joins the bullet list before it");
        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let numbering = String::from_utf8(Package::open(&written).unwrap().part("word/numbering.xml").unwrap().to_vec()).unwrap();
        assert_eq!(numbering.matches(&format!(r#"<w:num w:numId="{created}">"#)).count(), 1, "one definition for the shared list");
    }

    /// A list paragraph inserted after an item of another kind, marker or level, after a plain paragraph, or at the start of
    /// a section starts a list of its own.
    #[test]
    fn an_inserted_list_item_that_differs_from_the_item_before_it_starts_its_own_list() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let original = package_with_body(&numbered_item(0, "Alpha"));
        let requests = [
            ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None },
            ParagraphList { kind: TextListKind::Numbered, level: 1, marker: None },
            ParagraphList { kind: TextListKind::Numbered, level: 0, marker: Some("(%1)".into()) },
        ];
        for request in requests {
            let (mut state, styles) = read_model(&original);
            let ops = vec![insert_list_item(&state, 1, "Inserted", request.clone())];
            apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
            assert_ne!(list_ref_at(&state, 1).num_id, 1, "{request:?} starts a list of its own");
        }
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let (mut state, styles) = read_model(&original);
        let ops = vec![insert_list_item(&state, 0, "First", decimal.clone())];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_ne!(list_ref_at(&state, 0).num_id, 1, "at the start of the section the list is its own");

        let original = package_with_body(&format!("<w:p><w:r><w:t>Plain</w:t></w:r></w:p>{}", numbered_item(0, "Alpha")));
        let (mut state, styles) = read_model(&original);
        let ops = vec![insert_list_item(&state, 1, "Inserted", decimal)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_ne!(list_ref_at(&state, 1).num_id, 1, "after a plain paragraph the list is its own");
    }

    /// The list value of the paragraph at `index` of the first section.
    fn list_at(state: &State, index: usize) -> Option<designllm_contracts::ParagraphList> {
        match &state.document.sections[0].blocks[index] {
            FlowBlock::Paragraph(p) => p.format.list.clone(),
            _ => panic!("a paragraph is expected at {index}"),
        }
    }

    /// A decimal item and a bullet item inserted into one document, each by its own change, are new lists with a `w:num` of
    /// their own (bug 180): both keep their kind and label after saving and reopening. Before, both took `w:num` 1000000 and
    /// the saved numbering kept only the first definition.
    #[test]
    fn inserted_lists_of_different_kinds_get_numbering_of_their_own() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let original = package_with_body("<w:p><w:r><w:t>Plain</w:t></w:r></w:p><w:p><w:r><w:t>Tail</w:t></w:r></w:p>");
        let (mut state, styles) = read_model(&original);
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let ops = vec![insert_list_item(&state, 1, "Decimal", decimal)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let bullet = ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None };
        let ops = vec![insert_list_item(&state, 3, "Bullet", bullet)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_ne!(list_ref_at(&state, 1).num_id, list_ref_at(&state, 3).num_id, "the two new lists do not share a w:num");

        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        assert_eq!(list_at(&read_back, 1).map(|list| list.kind), Some(TextListKind::Numbered), "the decimal item is saved as decimal");
        assert_eq!(list_at(&read_back, 3).map(|list| list.kind), Some(TextListKind::Bullet), "the bullet item is saved as a bullet");
        assert_eq!(list_markers(&written, &read_back), ["1.", "•"], "each item keeps its label");
    }

    /// The same two insertions in one change: the bullet item sees the list the decimal item created earlier in the change.
    #[test]
    fn lists_of_different_kinds_inserted_by_one_change_get_numbering_of_their_own() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let original = package_with_body("<w:p><w:r><w:t>Plain</w:t></w:r></w:p><w:p><w:r><w:t>Tail</w:t></w:r></w:p>");
        let (mut state, styles) = read_model(&original);
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let bullet = ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None };
        let ops = vec![insert_list_item(&state, 1, "Decimal", decimal), insert_list_item(&state, 3, "Bullet", bullet)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_ne!(list_ref_at(&state, 1).num_id, list_ref_at(&state, 3).num_id, "the two new lists do not share a w:num");

        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&written);
        assert_eq!(list_at(&read_back, 1).map(|list| list.kind), Some(TextListKind::Numbered), "the decimal item is saved as decimal");
        assert_eq!(list_at(&read_back, 3).map(|list| list.kind), Some(TextListKind::Bullet), "the bullet item is saved as a bullet");
    }

    /// A list item inserted away from the item before it joins the list of its kind in the document, in the same session and
    /// after the file is saved and reopened. This keeps the numbering the insertion had before bug 180 was fixed.
    #[test]
    fn an_inserted_list_item_joins_the_list_of_its_kind_in_the_document() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let original = package_with_body("<w:p><w:r><w:t>Plain</w:t></w:r></w:p><w:p><w:r><w:t>Tail</w:t></w:r></w:p>");
        let (mut state, styles) = read_model(&original);
        let ops = vec![insert_list_item(&state, 1, "Alpha", decimal.clone())];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let ops = vec![insert_list_item(&state, 3, "Bravo", decimal.clone())];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert_eq!(list_ref_at(&state, 3).num_id, list_ref_at(&state, 1).num_id, "the later decimal item joins the first list");

        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (mut reopened, styles) = read_model(&written);
        let ops = vec![insert_list_item(&reopened, 1, "Charlie", decimal)];
        apply_operations(&mut reopened, &ops, &styles, &NoAssets).unwrap();
        assert_eq!(list_ref_at(&reopened, 1).num_id, list_ref_at(&reopened, 2).num_id, "after reopening, the decimal item joins the saved list");
        let saved = encode_package(&written, &reopened, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&saved);
        assert_eq!(list_markers(&saved, &read_back), ["1.", "2.", "3."], "the labels run on through the inserted items");
    }

    /// A decimal item inserted after the file is reopened, into a document whose bullet list was saved earlier, starts a list
    /// of its own (bug 180). Before, it took the bullet list's `w:num`, and the save refused the other kind of definition.
    #[test]
    fn an_inserted_decimal_item_after_reopening_does_not_join_a_saved_bullet_list() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let original = package_with_body("<w:p><w:r><w:t>Plain</w:t></w:r></w:p><w:p><w:r><w:t>Tail</w:t></w:r></w:p>");
        let (mut state, styles) = read_model(&original);
        let bullet = ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None };
        let ops = vec![insert_list_item(&state, 1, "Bullet", bullet)];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let written = encode_package(&original, &state, &styles, &NoAssets).unwrap();

        let (mut reopened, styles) = read_model(&written);
        let decimal = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
        let ops = vec![insert_list_item(&reopened, 3, "Decimal", decimal)];
        apply_operations(&mut reopened, &ops, &styles, &NoAssets).unwrap();
        assert_ne!(list_ref_at(&reopened, 1).num_id, list_ref_at(&reopened, 3).num_id, "the decimal item does not take the bullet list's w:num");
        let saved = encode_package(&written, &reopened, &styles, &NoAssets).unwrap();
        let (read_back, _) = read_model(&saved);
        assert_eq!(list_at(&read_back, 1).map(|list| list.kind), Some(TextListKind::Bullet), "the bullet item stays a bullet");
        assert_eq!(list_at(&read_back, 3).map(|list| list.kind), Some(TextListKind::Numbered), "the decimal item is saved as decimal");
    }
    /// Styles for the cell tests: document defaults of 160 twips after, the default table style (TableNormal, 40 twips
    /// after; named "Plain Table", since Word uses nothing of a style named "Normal Table"), and TableGrid, based on it, with 0
    /// after. Normal has no paragraph properties of its own.
    const CELL_STYLES: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Plain Table"/><w:pPr><w:spacing w:after="40"/></w:pPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:style></w:styles>"#;

    /// A blank package with `CELL_STYLES` as its styles part and `body` as its body.
    fn package_with_cell_styles(body: &str) -> Vec<u8> {
        package_with_styles(CELL_STYLES, body)
    }

    /// A blank package with `styles` as its styles part and `body` as its body.
    fn package_with_styles(styles: &[u8], body: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part(STYLES_PART, styles.to_vec()).unwrap();
        let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        let doc_part = main_document_part(&package).unwrap();
        package.set_part(&doc_part, xml.into_bytes()).unwrap();
        package.encode().unwrap()
    }

    /// The first paragraph of the first cell of the table that starts the body.
    fn first_cell_paragraph(state: &State) -> &Paragraph {
        let FlowBlock::Table(t) = &state.document.sections[0].blocks[0] else { panic!("the body starts with a table") };
        let FlowBlock::Paragraph(p) = &t.rows[0][0].blocks[0] else { panic!("the cell starts with a paragraph") };
        p
    }

    #[test]
    fn a_table_style_reaches_cell_paragraphs_and_an_edit_outside_the_table_keeps_them() {
        let original = package_with_cell_styles(
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>Outside</w:t></w:r></w:p>"#,
        );
        let (mut state, styles) = read_model(&original);
        assert_eq!(first_cell_paragraph(&state).format.space_after, 0, "the table style's 0 after replaces the document default");
        let outside = match &state.document.sections[0].blocks[1] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            other => panic!("the second block is {other:?}"),
        };
        let format = ParagraphFormat { align: "center".into(), ..ParagraphFormat::default() };
        let ops = vec![Operation::SetParagraphFormat { paragraph_id: outside, format }];
        let outcome = apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let cell = first_cell_paragraph(&state);
        assert!(!outcome.changed.contains(&cell.id), "an edit outside the table leaves the cell paragraph: {:?}", outcome.changed);
        assert_eq!(cell.format.space_after, 0, "the cell keeps the table style's spacing after the edit");
    }

    #[test]
    fn a_new_table_keeps_an_explicit_spacing_that_the_default_table_style_would_change() {
        let original = package_with_cell_styles(r#"<w:p><w:r><w:t>Outside</w:t></w:r></w:p>"#);
        let (mut state, styles) = read_model(&original);
        let explicit = 8 * EMU_PER_PT;
        let cell = Paragraph {
            id: "cp1".into(),
            runs: vec![TextRun { id: "cr1".into(), text: "Inserted".into(), style: Style::default(), protected: false }],
            style_ref: Some("Normal".into()),
            format: ParagraphFormat { space_after: explicit, ..ParagraphFormat::default() },
        };
        let table = designllm_contracts::Table {
            id: "t1".into(),
            column_widths: vec![2_540_000],
            rows: vec![vec![designllm_contracts::TableCell {
                id: "c1".into(),
                blocks: vec![FlowBlock::Paragraph(cell)],
                column_span: 1,
                row_span: 1,
                fill: None,
                vertical_align: None,
                padding: designllm_contracts::CellPadding::default(),
            }]],
            style: Style::default(),
        };
        let section_id = state.document.sections[0].id.clone();
        let ops = vec![Operation::InsertFlowBlock { section_id, index: 1, block: FlowBlock::Table(table) }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let FlowBlock::Table(t) = &state.document.sections[0].blocks[1] else { panic!("the table is inserted after the paragraph") };
        let FlowBlock::Paragraph(p) = &t.rows[0][0].blocks[0] else { panic!("the cell starts with a paragraph") };
        assert_eq!(p.format.space_after, explicit, "a spacing the default table style would change stays as written");
        match state.records.get(&p.id) {
            Some(Rec::Paragraph { direct, .. }) => assert!(direct.contains("space_after"), "the spacing is direct formatting: {direct:?}"),
            other => panic!("no paragraph record for the cell: {other:?}"),
        }
    }

    /// Styles for the conditional-format test: `Banded` has a bold first row and an italic band 1 of one-row bands (Word draws no band without a band size, TS8).
    const BANDED_STYLES: &[u8] = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style><w:style w:type="table" w:styleId="Banded"><w:name w:val="Banded"/><w:tblPr><w:tblStyleRowBandSize w:val="1"/></w:tblPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr></w:tblStylePr><w:tblStylePr w:type="band1Horz"><w:rPr><w:i/></w:rPr></w:tblStylePr></w:style></w:styles>"#;

    /// The first run of the first cell in row `row` of the table that starts the body.
    fn first_cell_run(state: &State, row: usize) -> &TextRun {
        let FlowBlock::Table(t) = &state.document.sections[0].blocks[0] else { panic!("the body starts with a table") };
        let FlowBlock::Paragraph(p) = &t.rows[row][0].blocks[0] else { panic!("the cell starts with a paragraph") };
        &p.runs[0]
    }

    #[test]
    fn a_conditional_table_format_reaches_its_cells_and_an_edit_outside_the_table_keeps_them() {
        // tblLook 0420 turns firstRow on and noVBand on: row 0 is the header and row 1 is band 1.
        let original = package_with_styles(
            BANDED_STYLES,
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="Banded"/><w:tblW w:w="4000" w:type="dxa"/><w:tblLook w:val="0420"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Head</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Band</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>Outside</w:t></w:r></w:p>"#,
        );
        let (mut state, styles) = read_model(&original);
        assert!(first_cell_run(&state, 0).style.bold, "the header takes firstRow");
        assert!(first_cell_run(&state, 1).style.italic, "row 1 takes band 1");
        let header_run = first_cell_run(&state, 0).id.clone();
        let outside = match &state.document.sections[0].blocks[1] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            other => panic!("the second block is {other:?}"),
        };
        let format = ParagraphFormat { align: "center".into(), ..ParagraphFormat::default() };
        let ops = vec![Operation::SetParagraphFormat { paragraph_id: outside, format }];
        let outcome = apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert!(!outcome.changed.contains(&header_run), "an edit outside the table leaves the header run: {:?}", outcome.changed);
        assert!(first_cell_run(&state, 0).style.bold, "the header keeps firstRow after the edit");
        assert!(first_cell_run(&state, 1).style.italic, "row 1 keeps band 1 after the edit");
    }
}

#[cfg(test)]
mod table_merge_tests {
    use super::*;
    use crate::parse::parse_document;
    use std::collections::BTreeMap;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    fn state_with_table(rows: &str) -> State {
        let styles = StyleTable::parse(None).unwrap();
        let xml = format!(
            r#"<w:document {NS}><w:body><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl><w:sectPr/></w:body></w:document>"#
        );
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        State { document: parsed.document, records: parsed.records, overrides: Overrides::default(), figure_links: Vec::new(), track_revisions: false }
    }

    fn cell(text: &str) -> String {
        format!(r#"<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
    }

    fn table_of(state: &State) -> &designllm_contracts::Table {
        match &state.document.sections[0].blocks[0] {
            FlowBlock::Table(t) => t,
            _ => panic!("table expected"),
        }
    }

    #[test]
    fn merging_a_row_keeps_the_paragraphs_of_the_cells_with_text() {
        let rows = format!("<w:tr>{}{}</w:tr><w:tr>{}{}</w:tr>", cell("A"), cell(""), cell("C"), cell("D"));
        let mut state = state_with_table(&rows);
        let id = table_of(&state).id.clone();
        merge_table_cells(&mut state, &id, (0, 0, 1, 2), &mut Changed::default()).unwrap();
        let t = table_of(&state);
        assert_eq!(t.rows[0].len(), 1);
        assert_eq!((t.rows[0][0].column_span, t.rows[0][0].row_span), (2, 1));
        assert_eq!(t.rows[0][0].blocks.len(), 1, "the empty cell adds no paragraph");
        assert_eq!(t.rows[1].len(), 2, "the row below is untouched");
    }

    #[test]
    fn a_merge_that_cuts_through_a_merged_cell_is_refused() {
        let rows = format!("<w:tr>{}{}</w:tr><w:tr>{}{}</w:tr>", cell("A"), cell("B"), cell("C"), cell("D"));
        let mut state = state_with_table(&rows);
        let id = table_of(&state).id.clone();
        merge_table_cells(&mut state, &id, (0, 0, 1, 2), &mut Changed::default()).unwrap();
        assert!(merge_table_cells(&mut state, &id, (0, 1, 2, 1), &mut Changed::default()).is_err());
    }
}
