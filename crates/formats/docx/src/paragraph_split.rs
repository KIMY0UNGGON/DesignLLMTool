//! Word's Enter, and Backspace at a paragraph's start / Delete at its end (record 386): a paragraph split in two, and two
//! paragraphs joined into one.
//!
//! Word's rules (measured, `tests/word-oracle/paragraph_split_merge.py`):
//! - Enter keeps the paragraph's style, direct properties and list on both sides; at the end of a paragraph whose style names
//!   a following style (`w:next`, Heading 1 → Normal), the new paragraph has that style and no direct properties.
//! - Two paragraphs joined keep the first one's properties, or the second one's when the first has no text.
//!
//! The writer rebuilds an original paragraph's runs from its original element (each run's `origin` is a child index of it).
//! A split keeps every run on that element: the second paragraph is written from the same element's children
//! (`split_from`, 393), so links, inline objects, fields, markers and tracked changes on both sides keep their XML. A join of
//! the two parts of one element puts the runs back; a join of different elements moves only plain runs (the others are
//! refused).

use designllm_contracts::{DltError, DltResult, FlowBlock, FlowDocument, Id, Paragraph};
use designllm_flow::LogicalParagraph;

use crate::model::{self, Rec, Records, Revision};
use crate::ops::{own_insertion, split_at, Changed, State};
use crate::styles::StyleTable;

/// The block list holding paragraph `id` (a section's, or a table cell's at any depth), and its index there.
fn slot<'a>(blocks: &'a mut Vec<FlowBlock>, id: &str) -> Option<(&'a mut Vec<FlowBlock>, usize)> {
    if let Some(index) = blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == id)) {
        return Some((blocks, index));
    }
    for block in blocks.iter_mut() {
        if let FlowBlock::Table(table) = block {
            for cell in table.rows.iter_mut().flatten() {
                if let Some(found) = slot(&mut cell.blocks, id) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn document_slot<'a>(document: &'a mut FlowDocument, id: &str) -> Option<(&'a mut Vec<FlowBlock>, usize)> {
    document.sections.iter_mut().find_map(|section| slot(&mut section.blocks, id))
}

/// Whether paragraph `id` is the last block of a section that is not the last one: it carries that section's break.
fn carries_section_break(document: &FlowDocument, id: &str) -> bool {
    let count = document.sections.len();
    document.sections.iter().enumerate().any(|(index, section)| {
        index + 1 < count && matches!(section.blocks.last(), Some(FlowBlock::Paragraph(p)) if p.id == id)
    })
}

/// The index of the section whose break paragraph `first` carries when `next` is the first block of the section after it.
fn section_break_before(document: &FlowDocument, first: &str, next: &str) -> Option<usize> {
    let sections = &document.sections;
    (0..sections.len().saturating_sub(1)).find(|&index| {
        matches!(sections[index].blocks.last(), Some(FlowBlock::Paragraph(p)) if p.id == first)
            && matches!(sections[index + 1].blocks.first(), Some(FlowBlock::Paragraph(p)) if p.id == next)
    })
}

fn refused(message: impl Into<String>, id: &str) -> DltError {
    let mut error = DltError::unsupported(message);
    error.affected_ids = vec![id.to_string()];
    error
}

fn missing_record(id: &str) -> DltError {
    DltError::new(designllm_contracts::ErrorCode::IntegrityError, format!("{id} has no native record"))
}

/// A new paragraph record like the one of `id`: its direct properties and list, no original element.
fn record_like(records: &Records, id: &str) -> DltResult<Rec> {
    match records.get(id) {
        Some(Rec::Paragraph { direct, list, .. }) => Ok(Rec::Paragraph {
            path: None,
            direct: direct.clone(),
            tail: Vec::new(),
            revision: None,
            list: list.clone(),
            split_from: None,
            fresh_mark: false,
            format_change: None,
            fields: Vec::new(),
            deleted: Vec::new(),
            tracked_deleted: Vec::new(),
            bookmarks: Vec::new(),
        }),
        _ => Err(missing_record(id)),
    }
}

/// Word's Enter at grapheme `offset` of `paragraph_id`: the text after it goes to a new paragraph `new_id` after it.
///
/// Word ends the text before the caret with a new paragraph mark; the text after it keeps the original mark (measured,
/// `tests/word-oracle/paragraph_split_objects.py`). So the second paragraph is the later part of the original element
/// (`split_from`): its runs, links, pictures, markers and tracked changes keep their XML, and it keeps the element's
/// properties, its mark (with the mark's tracked change) and the markers after its last run. The first paragraph keeps the
/// element with a new mark: plain, or a tracked insertion while the document tracks changes.
pub(crate) fn split_paragraph(work: &mut State, styles: &StyleTable, paragraph_id: &str, offset: u32, new_id: &Id, changed: &mut Changed) -> DltResult<()> {
    if new_id.is_empty() || model::collect_ids(&work.document)?.contains(new_id) {
        return Err(DltError::invalid(format!("split_paragraph: the new paragraph id {new_id:?} is empty or in use")));
    }
    let tracked = work.track_revisions;
    let (container, index) = document_slot(&mut work.document, paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(paragraph_id))?;
    let FlowBlock::Paragraph(p) = &mut container[index] else { unreachable!("slot finds paragraphs") };
    let length = LogicalParagraph::new(p).len();
    LogicalParagraph::new(p).check_range(offset, offset)?;
    split_at(p, &mut work.records, offset)?;
    // The first run of the text after the offset (all runs at the end).
    let boundary = if offset >= length {
        p.runs.len()
    } else {
        let lp = LogicalParagraph::new(p);
        lp.graphemes[offset as usize].pieces.first().map_or(p.runs.len(), |piece| piece.run)
    };
    let original = match work.records.get(paragraph_id) {
        Some(rec @ Rec::Paragraph { .. }) => rec.clone(),
        _ => return Err(missing_record(paragraph_id)),
    };
    let element = model::element_path(Some(&original)).cloned();
    let after_runs: Vec<_> = p.runs.split_off(boundary);
    let mut second = Paragraph { id: new_id.clone(), runs: after_runs, style_ref: p.style_ref.clone(), format: p.format.clone() };
    // At the end of a paragraph whose style names a following style, the new paragraph takes it, without direct properties or
    // list (Heading 1 → Normal).
    let style = p.style_ref.clone().or_else(|| styles.default_paragraph.clone());
    let next = style.as_deref().and_then(|id| styles.styles.get(id)).and_then(|def| def.next.clone()).filter(|next| Some(next) != style.as_ref());
    let next = next.filter(|next| offset >= length && styles.styles.contains_key(next));
    // The new paragraph's record, and the first paragraph's mark.
    let (fresh, first_mark_is_new) = match (&next, &original, element) {
        (Some(next), _, _) => {
            second.style_ref = Some(next.clone());
            second.format.list = None;
            let mut fresh = record_like(&work.records, paragraph_id)?;
            if let Rec::Paragraph { direct, list, .. } = &mut fresh {
                direct.clear();
                *list = None;
            }
            (fresh, false)
        }
        (None, Rec::Paragraph { direct, tail, revision, list, fresh_mark, fields, deleted, tracked_deleted, bookmarks, .. }, Some(element)) => (
            Rec::Paragraph {
                path: None,
                direct: direct.clone(),
                tail: tail.clone(),
                revision: revision.clone(),
                list: list.clone(),
                split_from: Some(element),
                fresh_mark: *fresh_mark,
                format_change: None,
                // The parts of a split paragraph index the same element's children (a field is whole in the part holding
                // its begin and end, `field_results`).
                fields: fields.clone(),
                deleted: deleted.clone(),
                tracked_deleted: tracked_deleted.clone(),
                bookmarks: bookmarks.clone(),
            },
            true,
        ),
        // A paragraph this session made has no element: its runs are all plain text, and the new paragraph is rebuilt too.
        _ => (record_like(&work.records, paragraph_id)?, false),
    };
    if first_mark_is_new {
        if let Some(Rec::Paragraph { tail, revision, fresh_mark, .. }) = work.records.get_mut(paragraph_id) {
            tail.clear();
            *revision = None;
            *fresh_mark = true;
        }
    } else if tracked && matches!(original, Rec::Paragraph { revision: Some(_), .. }) {
        return Err(refused("a paragraph with a tracked mark cannot be split at its end while the document tracks changes", paragraph_id));
    }
    // Text typed in a new empty paragraph goes on in the formatting at the end of the paragraph (Word keeps the mark's
    // formatting): an empty run with the last run's character formatting.
    if next.is_none() && second.runs.is_empty() {
        if let Some(last) = p.runs.iter().rev().find(|run| !run.protected && matches!(work.records.get(&run.id), Some(Rec::Run { atom: false, revision: None, note: None, link: None, .. }))) {
            if let Some(Rec::Run { direct, rstyle, .. }) = work.records.get(&last.id).cloned() {
                let run_id = designllm_contracts::new_id();
                second.runs.push(designllm_contracts::TextRun { style: last.style.clone(), ..designllm_contracts::TextRun::new(run_id.clone(), "") });
                work.records.insert(run_id, Rec::Run {
                    origin: None, atom: false, direct, rstyle, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(),
                    revision: None, note: None, link: None, from: None,
                });
            }
        }
    }
    work.records.insert(new_id.clone(), fresh);
    // With track changes on, the first paragraph's mark is the new one (Word ends the paragraph at the caret).
    if tracked {
        if let Some(Rec::Paragraph { revision, .. }) = work.records.get_mut(paragraph_id) {
            *revision = Some(own_insertion(&model::now_utc()));
        }
    }
    for run in p.runs.iter().chain(&second.runs) {
        changed.add(&run.id);
    }
    changed.add(paragraph_id);
    changed.add(new_id);
    container.insert(index + 1, FlowBlock::Paragraph(second));
    Ok(())
}

/// Word's Backspace at the start of `next_id` / Delete at the end of `paragraph_id`: the two paragraphs become one.
///
/// With track changes on, Word marks the first paragraph's mark deleted (measured, `tests/word-oracle/paragraph_tracked_join.py`,
/// 394): both paragraphs stay in the file, and the second takes the first one's properties (its own become a `w:pPrChange`)
/// unless the first has no text. A mark that this session inserted with track changes on is removed outright.
pub(crate) fn merge_paragraphs(work: &mut State, paragraph_id: &str, next_id: &str, changed: &mut Changed) -> DltResult<()> {
    let own_mark = matches!(
        work.records.get(paragraph_id),
        Some(Rec::Paragraph { revision: Some(Revision::Inserted { author, source: None, .. }), .. }) if author == model::REVISION_AUTHOR
    );
    if matches!(work.records.get(paragraph_id), Some(Rec::Paragraph { revision: Some(Revision::Deleted { .. }), .. })) {
        return Err(refused("the paragraph's mark is already a tracked deletion; the paragraphs are joined", paragraph_id));
    }
    // The joined paragraph ends with the second paragraph's mark.
    let second_mark = match work.records.get(next_id) {
        Some(Rec::Paragraph { revision, .. }) => revision.clone(),
        _ => return Err(missing_record(next_id)),
    };
    // The first paragraph carries a section break and the second begins the next section: Word deletes the break and the two
    // sections become one with the second's page setup (measured, paragraph_range_objects.py sections_across, 396).
    if !(work.track_revisions && !own_mark) {
        if let Some(index) = section_break_before(&work.document, paragraph_id, next_id) {
            crate::ops::merge_section_into_next(work, index, changed);
        }
    }
    let first_empty = {
        let (container, index) = document_slot(&mut work.document, paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(paragraph_id))?;
        if !matches!(container.get(index + 1), Some(FlowBlock::Paragraph(next)) if next.id == next_id) {
            return Err(DltError::invalid(format!("merge_paragraphs: {next_id} is not the paragraph right after {paragraph_id} in the same body or cell")));
        }
        let FlowBlock::Paragraph(first) = &container[index] else { unreachable!("slot finds paragraphs") };
        LogicalParagraph::new(first).len() == 0
    };
    if work.track_revisions && !own_mark {
        return tracked_join(work, paragraph_id, first_empty, changed);
    }
    // The paragraph that goes: the first when it has no text (the second keeps its properties), else the second.
    let gone = if first_empty { paragraph_id } else { next_id };
    if carries_section_break(&work.document, gone) {
        return Err(refused("the paragraph carries a section break; joining it would join two sections", gone));
    }
    let (container, index) = document_slot(&mut work.document, paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(paragraph_id))?;
    if first_empty {
        let FlowBlock::Paragraph(removed) = container.remove(index) else { unreachable!("checked above") };
        for run in &removed.runs {
            work.records.remove(&run.id);
            changed.add(&run.id);
        }
        work.records.remove(&removed.id);
        changed.add(&removed.id);
        changed.add(next_id);
        return Ok(());
    }
    let FlowBlock::Paragraph(second) = &container[index + 1] else { unreachable!("checked above") };
    // Two parts of one original element (Enter, then Backspace or Delete): the runs of the second go back with their XML, and
    // the joined paragraph ends with the second's mark and markers.
    let first_element = model::element_path(work.records.get(paragraph_id)).cloned();
    if first_element.is_some() && first_element.as_ref() == model::element_path(work.records.get(next_id)) {
        let FlowBlock::Paragraph(second) = container.remove(index + 1) else { unreachable!("checked above") };
        let FlowBlock::Paragraph(first) = &mut container[index] else { unreachable!("checked above") };
        let (second_tail, second_fresh) = match work.records.remove(&second.id) {
            Some(Rec::Paragraph { tail, fresh_mark, .. }) => (tail, fresh_mark),
            _ => return Err(missing_record(&second.id)),
        };
        let first_tail = match work.records.get_mut(&first.id) {
            Some(Rec::Paragraph { tail, fresh_mark, revision, .. }) => {
                *fresh_mark = second_fresh;
                *revision = second_mark;
                std::mem::replace(tail, second_tail)
            }
            _ => return Err(missing_record(&first.id)),
        };
        let target = match second.runs.first() {
            Some(head) => match work.records.get_mut(&head.id) {
                Some(Rec::Run { lead, .. }) => Some(lead),
                _ => None,
            },
            None => match work.records.get_mut(&first.id) {
                Some(Rec::Paragraph { tail, .. }) => Some(tail),
                _ => None,
            },
        };
        if let Some(target) = target {
            target.extend(first_tail);
            target.sort_unstable();
        }
        for run in &second.runs {
            changed.add(&run.id);
        }
        first.runs.extend(second.runs);
        changed.add(&second.id);
        changed.add(paragraph_id);
        return Ok(());
    }
    // Markers before the second paragraph's runs go with it (the writer drops the markers of a removed paragraph). Its inline
    // objects and links move with their XML: such a run keeps its original child and points at the second paragraph's element
    // (`Rec::Run::from`, as a copy does, 395), so a picture or a link at the end of a selection survives the join (Word keeps
    // them, paragraph_range_objects.py picture_in_last, 396). Tracked changes of the file and footnote references cannot be
    // rebuilt in the first paragraph.
    let second_element = model::element_path(work.records.get(next_id)).cloned();
    let movable = |records: &Records, run: &designllm_contracts::TextRun| match records.get(&run.id) {
        Some(Rec::Run { revision, note: None, origin, from, atom, link, .. }) => {
            let plain_revision = matches!(revision, None | Some(Revision::Inserted { source: None, .. }));
            let object = run.protected || *atom || link.is_some();
            plain_revision && (!object || (origin.is_some() && (from.is_some() || second_element.is_some())))
        }
        _ => false,
    };
    if let Some(run) = second.runs.iter().find(|run| !movable(&work.records, run)) {
        return Err(refused("the paragraph holds a tracked change of the file or a footnote reference that cannot move into the paragraph before it", &run.id));
    }
    let FlowBlock::Paragraph(second) = container.remove(index + 1) else { unreachable!("checked above") };
    let FlowBlock::Paragraph(first) = &mut container[index] else { unreachable!("checked above") };
    let moved: Vec<_> = second.runs.into_iter().filter(|run| !run.text.is_empty() || run.protected).collect();
    for run in &moved {
        if let Some(Rec::Run { origin, atom, link, from, lead, range_starts, range_ends, .. }) = work.records.get_mut(&run.id) {
            if *atom || run.protected || link.is_some() {
                // An object or a link run keeps its original child, read from the second paragraph's element.
                if from.is_none() {
                    *from = second_element.clone();
                }
            } else {
                *origin = None;
            }
            lead.clear();
            range_starts.clear();
            range_ends.clear();
        }
        changed.add(&run.id);
    }
    // The markers that ended the first paragraph (its tail) now stand where the text of the second begins: before the first
    // moved run, which is written with the first paragraph's element.
    if let Some(head) = moved.first() {
        let tail = match work.records.get_mut(&first.id) {
            Some(Rec::Paragraph { tail, .. }) => std::mem::take(tail),
            _ => Vec::new(),
        };
        if let Some(Rec::Run { lead, .. }) = work.records.get_mut(&head.id) {
            *lead = tail;
        }
    }
    first.runs.extend(moved);
    if let Some(Rec::Paragraph { revision, .. }) = work.records.get_mut(&first.id) {
        *revision = second_mark;
    }
    work.records.remove(&second.id);
    changed.add(&second.id);
    changed.add(paragraph_id);
    Ok(())
}

/// A join with track changes on (394): the first paragraph's mark becomes a tracked deletion, and the second paragraph takes the
/// first one's properties unless the first has no text. Both paragraphs stay in the model and the file; layout shows them as
/// one (a deleted mark, word-layout-model.md §4.25).
fn tracked_join(work: &mut State, paragraph_id: &str, first_empty: bool, changed: &mut Changed) -> DltResult<()> {
    if carries_section_break(&work.document, paragraph_id) {
        return Err(refused("the paragraph carries a section break; joining it would join two sections", paragraph_id));
    }
    let date = model::now_utc();
    match work.records.get_mut(paragraph_id) {
        Some(Rec::Paragraph { revision, .. }) => *revision = Some(Revision::Deleted { date: date.clone(), text: String::new(), within: None, id: None }),
        _ => return Err(missing_record(paragraph_id)),
    }
    changed.add(paragraph_id);
    if first_empty {
        return Ok(());
    }
    let (direct, list) = match work.records.get(paragraph_id) {
        Some(Rec::Paragraph { direct, list, .. }) => (direct.clone(), list.clone()),
        _ => return Err(missing_record(paragraph_id)),
    };
    let (container, index) = document_slot(&mut work.document, paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(paragraph_id))?;
    let FlowBlock::Paragraph(first) = &container[index] else { unreachable!("slot finds paragraphs") };
    let (style, format) = (first.style_ref.clone(), first.format.clone());
    // Every paragraph of the joined run takes them: the next one, and on while a paragraph's mark is deleted (Word gives the
    // middle and the last paragraph of a deleted range the first one's properties, range_delete_three).
    for block in container[index + 1..].iter_mut() {
        let FlowBlock::Paragraph(p) = block else { break };
        let mark_deleted = matches!(work.records.get(&p.id), Some(Rec::Paragraph { revision: Some(Revision::Deleted { .. }), .. }));
        // `ParagraphFormat` has no `PartialEq`; its serialized form is compared.
        if p.style_ref != style || serde_json::to_value(&p.format).ok() != serde_json::to_value(&format).ok() {
            p.style_ref = style.clone();
            p.format = format.clone();
            if let Some(Rec::Paragraph { direct: d, list: l, format_change, .. }) = work.records.get_mut(&p.id) {
                *d = direct.clone();
                *l = list.clone();
                format_change.get_or_insert_with(|| date.clone());
            }
            changed.add(&p.id);
        }
        if !mark_deleted {
            break;
        }
    }
    Ok(())
}
