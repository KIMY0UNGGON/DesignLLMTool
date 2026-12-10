//! Change operations on the DOCX model (the prepare step).
//!
//! The steps run on a copy of the model. Native records (origin child index, direct formatting,
//! character style, markers) are updated with every model change, so the writer can always rebuild the
//! XML of an edited node from the original bytes. Values are quantized to the native grid before they
//! are stored, and the stored value is the one the file will contain.

use std::collections::BTreeSet;

use designllm_contracts::{
    new_id, sha256, AssetRef, AssetStore, DltError, DltResult, ErrorCode, FigureLink, FlowBlock, FlowDocument, Id, Operation,
    PageSetup, Paragraph, ParagraphFormat, Rect, Size, Style, StyleField, StylePatch, TextRange, TextRun, EMU_PER_PT,
};
use designllm_flow::tree::{
    find_cell_mut, find_image_mut, find_node, find_paragraph_mut, find_run_mut, find_table_mut, page_setup_problem, FlowNode,
};
use designllm_contracts::media_header::{self, FIGURE_REPRESENTATIONS};
use designllm_flow::{validate_edit_text, LogicalParagraph};

use crate::diag;
use crate::model::{self, Rec, Records, Revision};
use crate::png;
use crate::props::{ParaProps, RunProps, PARA_NAMES};
use crate::styles::{Overrides, StyleOverride, StyleTable};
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
    for (index, op) in operations.iter().enumerate() {
        apply_one(&mut work, op, &mut styles, base_styles, assets, &mut changed, &mut diagnostics).map_err(|mut e| {
            e.message = format!("operation {index}: {}", e.message);
            e
        })?;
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
struct Changed {
    ids: Vec<Id>,
    seen: BTreeSet<Id>,
}

impl Changed {
    fn add(&mut self, id: &str) {
        if self.seen.insert(id.to_string()) {
            self.ids.push(id.to_string());
        }
    }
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
        Operation::SetPageSetup { section_id, setup } => set_page_setup(work, section_id, setup, changed, diagnostics),
        Operation::SetTableDimensions { table_id, column_widths } => {
            set_table_dimensions(work, table_id, column_widths, changed, diagnostics)
        }
        Operation::InsertFlowBlock { section_id, index, block } => {
            insert_block(work, section_id, *index, block, styles, assets, changed, diagnostics)
        }
        Operation::RemoveNode { node_id } => remove_node(work, node_id, changed),
        Operation::UpdateFigureLink { link } => update_figure_link(work, link, assets, changed),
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

fn run_rec_mut<'a>(records: &'a mut Records, id: &str) -> DltResult<(&'a mut BTreeSet<String>, &'a mut Option<String>, &'a mut Vec<usize>, &'a mut Option<usize>)> {
    match records.get_mut(id) {
        Some(Rec::Run { direct, rstyle, lead, origin, .. }) => Ok((direct, rstyle, lead, origin)),
        _ => Err(DltError::new(ErrorCode::IntegrityError, format!("run {id} has no native record"))),
    }
}

fn para_rec_mut<'a>(records: &'a mut Records, id: &str) -> DltResult<(&'a mut BTreeSet<String>, &'a mut Vec<usize>)> {
    match records.get_mut(id) {
        Some(Rec::Paragraph { direct, tail, .. }) => Ok((direct, tail)),
        _ => Err(DltError::new(ErrorCode::IntegrityError, format!("paragraph {id} has no native record"))),
    }
}

fn run_record(records: &Records, id: &str) -> Option<(BTreeSet<String>, Option<String>, Option<usize>, bool)> {
    match records.get(id) {
        Some(Rec::Run { direct, rstyle, origin, atom, .. }) => Some((direct.clone(), rstyle.clone(), *origin, *atom)),
        _ => None,
    }
}

/// Removes run `index` from `p`. Its leading markers move to the next run, or to the paragraph tail.
fn drop_run(p: &mut Paragraph, records: &mut Records, index: usize) -> DltResult<()> {
    let removed = p.runs.remove(index);
    let lead = match records.remove(&removed.id) {
        Some(Rec::Run { lead, .. }) => lead,
        _ => Vec::new(),
    };
    if lead.is_empty() {
        return Ok(());
    }
    if let Some(next) = p.runs.get(index) {
        let next_id = next.id.clone();
        if let Some(Rec::Run { lead: next_lead, .. }) = records.get_mut(&next_id) {
            let mut merged = lead;
            merged.append(next_lead);
            *next_lead = merged;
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
fn split_at(p: &mut Paragraph, records: &mut Records, index: u32) -> DltResult<()> {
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
    let right_id = new_id();
    p.runs.insert(piece.run + 1, TextRun { style: right_style, ..TextRun::new(right_id.clone(), right_text) });
    records.insert(right_id, Rec::Run { origin, atom: false, direct, rstyle, lead: Vec::new(), revision });
    Ok(())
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
    let (spans, target, new_run_at) = {
        let lp = LogicalParagraph::new(p);
        lp.check_range(range.start, range.end).map_err(|e| e)?;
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
            None => match lp.insertion_point(range.start) {
                Some(point) => (spans.clone(), point, None),
                None => {
                    // Only protected atoms (or nothing) next to the position: a new run is needed.
                    let at = if range.start == 0 {
                        0
                    } else {
                        lp.graphemes[range.start as usize - 1].pieces.last().map(|piece| piece.run + 1).unwrap_or(0)
                    };
                    (spans.clone(), (at, 0), Some(at))
                }
            },
        }
    };
    let nonempty_before: BTreeSet<Id> = p.runs.iter().filter(|r| !r.protected && !r.text.is_empty()).map(|r| r.id.clone()).collect();
    if let Some(at) = new_run_at {
        // The new run inherits the character style and direct formatting of its neighbour run.
        let neighbour = if at > 0 { at - 1 } else { 0 };
        let (style, neighbour_record) = match p.runs.get(neighbour) {
            Some(r) if !r.protected => (r.style.clone(), run_record(&work.records, &r.id)),
            Some(r) => (Style { ..r.style.clone() }, None),
            None => (Style::default(), None),
        };
        let (direct, rstyle, origin) = match neighbour_record {
            Some((direct, rstyle, origin, false)) => (direct, rstyle, origin),
            _ => (BTreeSet::new(), None, None),
        };
        let run_id = new_id();
        p.runs.insert(at, TextRun { style, ..TextRun::new(run_id.clone(), String::new()) });
        work.records.insert(run_id.clone(), Rec::Run { origin, atom: false, direct, rstyle, lead: Vec::new(), revision: None });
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
    // Remove runs that this edit emptied (not the target, not protected, not already empty).
    let emptied: Vec<usize> = p
        .runs
        .iter()
        .enumerate()
        .filter(|(i, r)| !r.protected && r.text.is_empty() && nonempty_before.contains(&r.id) && *i != target_run)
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

/// Replaces text as a tracked change: the removed text is written as `w:del`, the new text as `w:ins`. A run that this
/// session inserted is removed outright, as Word does. Any other removed run becomes a deletion: it has no visible text
/// in the model, and its removed text stays in its record for the writer.
fn replace_text_tracked(work: &mut State, range: &TextRange, text: &str, changed: &mut Changed) -> DltResult<()> {
    validate_edit_text(text)?;
    let date = model::now_utc();
    let p = find_paragraph_mut(&mut work.document, &range.paragraph_id)
        .ok_or_else(|| not_found("Paragraph", &range.paragraph_id))?;
    {
        let lp = LogicalParagraph::new(p);
        lp.check_range(range.start, range.end)?;
        if lp.range_has_protected(range.start, range.end) {
            return Err(unsupported_with(
                diag::PROTECTED_INLINE,
                "the range contains a protected inline object; text edits cannot change it",
                Some(&range.paragraph_id),
            ));
        }
    }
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
    let (style, direct, rstyle, origin) = format_of(p, &work.records, source);
    // Removed runs, last to first, so earlier indices stay valid.
    let mut last_kept: Option<Id> = None;
    for piece in spans.iter().rev() {
        let id = p.runs[piece.run].id.clone();
        match run_revision(&work.records, &id) {
            Some(Revision::Inserted { .. }) => drop_run(p, &mut work.records, piece.run)?,
            _ => {
                let removed = std::mem::take(&mut p.runs[piece.run].text);
                let Some(Rec::Run { revision, .. }) = work.records.get_mut(&id) else {
                    return Err(DltError::new(ErrorCode::IntegrityError, format!("run {id} has no native record")));
                };
                *revision = Some(Revision::Deleted { date: date.clone(), text: removed });
                if last_kept.is_none() {
                    last_kept = Some(id.clone());
                }
            }
        }
        changed.add(&id);
    }
    // New text follows the last deletion, so the deleted text reads first, as in Word.
    let insert_at = match &last_kept {
        Some(id) => p.runs.iter().position(|r| &r.id == id).map(|i| i + 1).unwrap_or(p.runs.len()),
        None => first_removed.unwrap_or(point),
    };
    if !text.is_empty() {
        let run_id = new_id();
        p.runs.insert(insert_at, TextRun { style, ..TextRun::new(run_id.clone(), text.to_string()) });
        work.records.insert(
            run_id.clone(),
            Rec::Run { origin, atom: false, direct, rstyle, lead: Vec::new(), revision: Some(Revision::Inserted { date }) },
        );
        changed.add(&run_id);
    }
    changed.add(&range.paragraph_id);
    Ok(())
}

/// The tracked change of a run record, if any.
fn run_revision(records: &Records, id: &str) -> Option<Revision> {
    match records.get(id) {
        Some(Rec::Run { revision, .. }) => revision.clone(),
        _ => None,
    }
}

/// Formatting a new run takes from the run at `index`: its style and, for a plain run of the original document, its
/// direct formatting, character style and origin.
fn format_of(p: &Paragraph, records: &Records, index: Option<usize>) -> (Style, BTreeSet<String>, Option<String>, Option<usize>) {
    let Some(run) = index.and_then(|i| p.runs.get(i)) else {
        return (Style::default(), BTreeSet::new(), None, None);
    };
    match (run.protected, run_record(records, &run.id)) {
        (false, Some((direct, rstyle, origin, false))) => (run.style.clone(), direct, rstyle, origin),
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
    let mut lead_markers: Vec<usize> = Vec::new();
    let mut removed = Vec::new();
    for run in p.runs.iter().skip(1) {
        removed.push(run.id.clone());
    }
    for id in &removed {
        if let Some(Rec::Run { lead, .. }) = work.records.remove(id) {
            lead_markers.extend(lead);
        }
    }
    if p.runs.is_empty() {
        let run_id = new_id();
        p.runs.push(TextRun::new(run_id.clone(), String::new()));
        work.records.insert(run_id.clone(), Rec::Run { origin: None, atom: false, direct: BTreeSet::new(), rstyle: None, lead: Vec::new(), revision: None });
        changed.add(&run_id);
    }
    p.runs.truncate(1);
    let first_id = p.runs[0].id.clone();
    p.runs[0].text = text.to_string();
    if let Some(Rec::Run { lead, .. }) = work.records.get_mut(&first_id) {
        let mut merged = std::mem::take(lead);
        merged.extend(lead_markers);
        *lead = merged;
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
    if patch.fill.is_some() || patch.stroke.is_some() || patch.stroke_width.is_some() {
        return Err(DltError::unsupported("fill, stroke and stroke width do not apply to DOCX text"));
    }
    if let Some(size) = patch.font_size {
        if size <= 0 || size > 1_000 * EMU_PER_PT {
            return Err(DltError::invalid("Font size must be positive and at most 1000 pt"));
        }
    }
    if let Some(family) = &patch.font_family {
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
    if let Some(v) = &patch.font_family {
        run.style.font_family = v.clone();
        // The written `w:eastAsia` takes the same face (props::apply_run_props).
        run.style.east_asia_family = Some(v.clone());
        names.push("font_family");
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
    if let Some(v) = patch.underline {
        run.style.underline = Some(v);
        names.push("underline");
    }
    if let Some(v) = patch.strikethrough {
        run.style.strikethrough = Some(v);
        names.push("strikethrough");
    }
    // A cleared field leaves the run's direct formatting. `refresh` then takes the value that the style chain gives.
    let cleared: Vec<&str> = patch.clear.iter().filter_map(|f| run_direct_name(*f)).filter(|name| !names.contains(name)).collect();
    let (direct, _, _, _) = run_rec_mut(&mut work.records, &run_id)?;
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
    if !matches!(align, "left" | "center" | "right" | "justify") {
        return Err(DltError::invalid(format!("align must be left, center, right or justify, got {align}")));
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
    let entry = work.overrides.entry(id.clone()).or_insert_with(StyleOverride::default);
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
        prepare_new_block(block, styles, &NoAssets, &BTreeSet::new(), &mut records, &mut changed, &mut diagnostics).unwrap();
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

    #[test]
    fn a_paragraph_inserted_with_tracking_is_marked_as_an_insertion() {
        let (mut state, styles) = state_with(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, true);
        let section_id = state.document.sections[0].id.clone();
        let block = FlowBlock::Paragraph(Paragraph {
            id: "fresh".into(),
            runs: vec![TextRun::new("fresh-run".to_string(), "Added".to_string())],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let ops = [Operation::InsertFlowBlock { section_id, index: 1, block }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        assert!(matches!(state.records.get("fresh"), Some(Rec::Paragraph { revision: Some(Revision::Inserted { .. }), .. })));
        assert!(matches!(state.records.get("fresh-run"), Some(Rec::Run { revision: Some(Revision::Inserted { .. }), .. })));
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
                        let (direct, _, _, _) = run_rec_mut(records, &run.id)?;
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
        refresh_blocks(&mut section.blocks, &snapshot, styles, &mut changed);
    }
    work.document.styles = styles.styles.keys().map(|id| (id.clone(), styles.model_style(id))).collect();
    changed
}

fn refresh_blocks(blocks: &mut [FlowBlock], snapshot: &Records, styles: &StyleTable, changed: &mut Vec<Id>) {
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
                let mut format = styles.para_format(p.style_ref.as_deref(), &direct_pp);
                let ind = styles.para_indents(p.style_ref.as_deref(), &direct_pp, level.as_ref());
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
                        direct_rp.font_family = Some(run.style.font_family.clone());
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
                    let mut style = styles.run_style(p.style_ref.as_deref(), rstyle.as_deref(), &direct_rp);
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
                for row in t.rows.iter_mut() {
                    for cell in row.iter_mut() {
                        refresh_blocks(&mut cell.blocks, snapshot, styles, changed);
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

/// The list reference of a paragraph whose list becomes `requested`: its own list when the kind and marker stay, else the
/// DesignLLMTool list of that kind and marker (created on first use, then shared by the paragraphs that ask for it).
fn list_after_change(
    records: &Records,
    prev: Option<(&model::ListRef, &designllm_contracts::ParagraphList)>,
    requested: &designllm_contracts::ParagraphList,
) -> model::ListRef {
    if let Some((prev_ref, prev_list)) = prev {
        if prev_list.kind == requested.kind && prev_list.marker == requested.marker {
            return prev_ref.clone();
        }
    }
    let shared = records.values().find_map(|rec| match rec {
        Rec::Paragraph { list: Some(list), .. } => list
            .created
            .as_ref()
            .filter(|created| created.kind == requested.kind && created.marker == requested.marker)
            .map(|created| (list.num_id, created.clone())),
        _ => None,
    });
    match shared {
        Some((num_id, created)) => model::ListRef { num_id, created: Some(created), indents: Default::default() },
        None => {
            let num_id = next_created_num_id(records);
            let created = model::CreatedList { abstract_id: num_id, kind: requested.kind, marker: requested.marker.clone() };
            model::ListRef { num_id, created: Some(created), indents: Default::default() }
        }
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
    if !matches!(format.align.as_str(), "left" | "center" | "right" | "justify") {
        return Err(DltError::invalid(format!("align must be left, center, right or justify, got {}", format.align)));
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
    if [format.space_before, format.space_after, format.indent.abs(), format.line_spacing.abs(), format.left_indent, format.right_indent]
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
    if format.left_indent < 0 || format.right_indent < 0 {
        return Err(DltError::unsupported("left and right indents must not be negative"));
    }
    applied.left_indent = round("left_indent", format.left_indent)?;
    applied.right_indent = round("right_indent", format.right_indent)?;
    applied.line_spacing = if format.line_spacing > 0 { round("line_spacing", format.line_spacing)? } else { format.line_spacing };
    // Inside a table cell a page break does not start a page: turning one on is refused, as HWP refuses it.
    let top_level = work.document.sections.iter().any(|s| s.blocks.iter().any(|b| matches!(b, FlowBlock::Paragraph(q) if q.id == paragraph_id)));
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
    let list_ref = applied
        .list
        .as_ref()
        .map(|requested| list_after_change(&work.records, prev_ref.as_ref().zip(prev_list.as_ref()), requested));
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

fn set_page_setup(
    work: &mut State,
    section_id: &str,
    setup: &PageSetup,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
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
    let applied = PageSetup { section_break: Default::default(), columns: Default::default(), 
        size: Size { width: round("page_width", setup.size.width)?, height: round("page_height", setup.size.height)? },
        margin_left: round("margin_left", setup.margin_left)?,
        margin_top: round("margin_top", setup.margin_top)?,
        margin_right: round("margin_right", setup.margin_right)?,
        margin_bottom: round("margin_bottom", setup.margin_bottom)?,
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

#[allow(clippy::too_many_arguments)]
fn insert_block(
    work: &mut State,
    section_id: &str,
    index: u32,
    block: &FlowBlock,
    styles: &StyleTable,
    assets: &dyn AssetStore,
    changed: &mut Changed,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    let section_count = work.document.sections.len();
    let section_position = work.document.sections.iter().position(|s| s.id == section_id).ok_or_else(|| not_found("Section", section_id))?;
    let existing = model::collect_ids(&work.document)?;
    let mut new_records = Records::new();
    let mut new_changed = Vec::new();
    let mut prepared = block.clone();
    prepare_new_block(&mut prepared, styles, assets, &existing, &mut new_records, &mut new_changed, diagnostics)?;
    if work.track_revisions {
        mark_inserted(&mut new_records);
    }
    let section = &mut work.document.sections[section_position];
    if index as usize > section.blocks.len() {
        return Err(DltError::invalid(format!("insert index {index} is past the {} blocks of section {section_id}", section.blocks.len())));
    }
    if section_position + 1 < section_count && index as usize == section.blocks.len() {
        return Err(DltError::invalid(
            "inserting after the section break paragraph of a section would move the block into the next section; insert before it",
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
fn mark_inserted(records: &mut Records) {
    let date = model::now_utc();
    for rec in records.values_mut() {
        match rec {
            Rec::Paragraph { path: None, revision, .. } => *revision = Some(Revision::Inserted { date: date.clone() }),
            Rec::Run { atom: false, revision, .. } => *revision = Some(Revision::Inserted { date: date.clone() }),
            _ => {}
        }
    }
}

/// Whether a new run's field is direct formatting. A value equal to the document default, or to the default of an
/// omitted field (what a missing field becomes), is not set, so the style chain supplies it. Any other value is direct
/// when the style chain gives a different one.
fn run_field_is_direct<T: PartialEq>(value: &T, inherited: &T, document: &T, omitted: &T) -> bool {
    value != document && value != omitted && value != inherited
}

/// Validates a new block, quantizes its native values, and creates native records for its nodes.
/// Text of a run in a new block: as `validate_edit_text`, but a form feed is allowed, since the writer saves it as a page break run.
pub(crate) fn validate_new_run_text(text: &str) -> DltResult<()> {
    validate_edit_text(&text.replace('\u{000C}', ""))
}

fn prepare_new_block(
    block: &mut FlowBlock,
    styles: &StyleTable,
    assets: &dyn AssetStore,
    existing: &BTreeSet<Id>,
    records: &mut Records,
    changed: &mut Vec<Id>,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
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
            if !matches!(quantized.align.as_str(), "left" | "center" | "right" | "justify") {
                return Err(DltError::invalid(format!("align must be left, center, right or justify, got {}", quantized.align)));
            }
            quantize_format(&mut quantized, &p.id, diagnostics)?;
            checked_list(&mut quantized.list)?;
            let became_list = quantized.list.is_some();
            list_default_indents(&mut quantized, became_list);
            let inherited = styles.para_format(p.style_ref.as_deref(), &ParaProps::default());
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
            let inherited_ind = styles.para_indents(p.style_ref.as_deref(), &ParaProps::default(), None);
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
            let ind = styles.para_indents(p.style_ref.as_deref(), &direct_pp, None);
            quantized = styles.para_format(p.style_ref.as_deref(), &direct_pp);
            quantized.left_indent = ind.left;
            quantized.right_indent = ind.right;
            quantized.indent = ind.indent;
            quantized.list = requested_list;
            let list = quantized.list.as_ref().map(|requested| list_after_change(records, None, requested));
            p.format = quantized;
            changed.push(p.id.clone());
            records.insert(p.id.clone(), Rec::Paragraph { path: None, direct: names, tail: Vec::new(), revision: None, list });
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
                let inherited_run = styles.run_style(p.style_ref.as_deref(), None, &RunProps::default());
                let document_run = styles.run_style(None, None, &RunProps::default());
                let omitted_run = Style::default();
                let mut direct = BTreeSet::new();
                if run_field_is_direct(&run.style.font_family, &inherited_run.font_family, &document_run.font_family, &omitted_run.font_family) {
                    direct.insert("font_family".to_string());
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
                run.style = styles.run_style(p.style_ref.as_deref(), None, &RunProps {
                    font_family: direct.contains("font_family").then(|| run.style.font_family.clone()),
                    font_size: direct.contains("font_size").then_some(run.style.font_size),
                    color: direct.contains("color").then(|| run.style.color.clone()),
                    bold: direct.contains("bold").then_some(run.style.bold),
                    italic: direct.contains("italic").then_some(run.style.italic),
                    baseline: direct.contains("baseline").then_some(run.style.baseline).flatten(),
                    // A new block's runs carry no underline or strikethrough: `check_style` refuses them in inserted blocks.
                    ..RunProps::default()
                });
                records.insert(run.id.clone(), Rec::Run { origin: None, atom: false, direct, rstyle: None, lead: Vec::new(), revision: None });
                changed.push(run.id.clone());
            }
        }
        FlowBlock::Table(t) => {
            check_id(&mut t.id)?;
            let cols = t.column_widths.len();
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
            for row in t.rows.iter_mut() {
                let spans: u32 = row.iter().map(|c| c.column_span).sum();
                if spans as usize != cols {
                    return Err(DltError::invalid(format!("table row covers {spans} columns, the table has {cols}")));
                }
                for cell in row.iter_mut() {
                    if cell.row_span != 1 || cell.column_span == 0 {
                        return Err(DltError::unsupported("vertical merges cannot be created with insert_flow_block; insert unmerged cells"));
                    }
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
                        prepare_new_block(child, styles, assets, existing, records, changed, diagnostics)?;
                    }
                    if cell.blocks.is_empty() {
                        return Err(DltError::invalid("a table cell needs at least one block"));
                    }
                }
            }
            records.insert(t.id.clone(), Rec::Table { path: None, hidden: false });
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
    if format.left_indent < 0 || format.right_indent < 0 {
        return Err(DltError::unsupported("left and right indents must not be negative"));
    }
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
    let mut removed_ids = Vec::new();
    for section_index in 0..work.document.sections.len() {
        let is_last = section_index + 1 == work.document.sections.len();
        let section = &mut work.document.sections[section_index];
        if let Some(index) = section.blocks.iter().position(|b| model::block_id(b).map(|id| id == node_id).unwrap_or(false)) {
            if matches!(section.blocks[index], FlowBlock::Opaque { .. }) {
                return Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(&node_id.to_string())));
            }
            if !is_last && index + 1 == section.blocks.len() {
                return Err(DltError::unsupported("removing the section break paragraph would merge two sections"));
            }
            let block = section.blocks.remove(index);
            collect_block_ids(&block, &mut removed_ids);
            guard_removable(&block, &work.records)?;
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
        if remove_from_cells(&mut section.blocks, node_id, &mut removed_ids, &work.records)?.is_some() {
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

fn guard_removable(block: &FlowBlock, records: &Records) -> DltResult<()> {
    match block {
        FlowBlock::Opaque { id, .. } => Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(id))),
        FlowBlock::Paragraph(p) => {
            if p.runs.iter().any(|r| r.protected) {
                return Err(unsupported_with(diag::PROTECTED_INLINE, "a paragraph with protected inline content cannot be removed", Some(&p.id)));
            }
            if let Some(Rec::Paragraph { tail, .. }) = records.get(&p.id) {
                if !tail.is_empty() {
                    return Err(unsupported_with(diag::PROTECTED_INLINE, "a paragraph with preserved markers cannot be removed", Some(&p.id)));
                }
            }
            for run in &p.runs {
                if let Some(Rec::Run { lead, .. }) = records.get(&run.id) {
                    if !lead.is_empty() {
                        return Err(unsupported_with(diag::PROTECTED_INLINE, "a paragraph with preserved markers cannot be removed", Some(&p.id)));
                    }
                }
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

/// Removes a block nested in table cells. Returns `Some(())` when the block was found and removed.
fn remove_from_cells(blocks: &mut [FlowBlock], node_id: &str, removed: &mut Vec<Id>, records: &Records) -> DltResult<Option<()>> {
    for block in blocks.iter_mut() {
        if let FlowBlock::Table(t) = block {
            for row in t.rows.iter_mut() {
                for cell in row.iter_mut() {
                    if let Some(index) = cell.blocks.iter().position(|b| model::block_id(b).map(|id| id == node_id).unwrap_or(false)) {
                        if cell.blocks.len() == 1 {
                            return Err(DltError::invalid("a table cell must keep at least one block"));
                        }
                        if matches!(cell.blocks[index], FlowBlock::Opaque { .. }) {
                            let id = model::block_id(&cell.blocks[index]).cloned().unwrap_or_default();
                            return Err(unsupported_with(diag::PROTECTED_BLOCK, "opaque content cannot be removed", Some(&id)));
                        }
                        guard_removable(&cell.blocks[index], records)?;
                        let block = cell.blocks.remove(index);
                        collect_block_ids(&block, removed);
                        return Ok(Some(()));
                    }
                    if let Some(found) = remove_from_cells(&mut cell.blocks, node_id, removed, records)? {
                        return Ok(Some(found));
                    }
                }
            }
        }
    }
    Ok(None)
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

    /// A request the file cannot hold is refused and the document is not changed: a negative indent, a list level above
    /// 8, a bullet marker of more than one character, and a number marker without `%1`.
    #[test]
    fn a_list_or_indent_the_file_cannot_hold_is_refused() {
        use designllm_contracts::{ParagraphFormat, ParagraphList, TextListKind};
        let original: &[u8] = include_bytes!("../../../../fixtures/office/basic-preserve.docx");
        let refused = [
            ParagraphFormat { left_indent: -1, ..ParagraphFormat::default() },
            ParagraphFormat { right_indent: -1, ..ParagraphFormat::default() },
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
}
