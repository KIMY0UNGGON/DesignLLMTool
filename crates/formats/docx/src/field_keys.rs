//! Word's own fields (`w:fldChar`) under the keys (record 410b). The model keeps a field's result as text runs and its field
//! characters and code as markers in front of runs (`Rec::Run::lead`) or after the last one (`Rec::Paragraph::tail`); the
//! paragraph record lists the fields whose begin and end are both its children (`Rec::Paragraph::fields`). Word treats a field
//! as one piece at its edges (measured, `tests/word-oracle/inline_object_keys.py`):
//!
//! - text typed right after the result goes after the field, and at the start of a paragraph before it;
//! - Backspace right after the field selects it whole, Delete just before it or on the result's last character deletes it
//!   whole; inside the result both delete one character;
//! - a deletion that covers the whole result deletes the field: its characters and code leave the paragraph (`deleted`), so
//!   the save writes no field character without its partner.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use designllm_contracts::{DltResult, FlowDocument, Paragraph, TextRun};
use serde_json::{json, Value};
use designllm_flow::LogicalParagraph;

use crate::model::{FieldSpan, Rec, Records};

/// A whole field of a paragraph: its span, the run that holds its begin, the runs of its result and the run holding its end
/// (`runs.len()` when the end is after the last run), and the graphemes of its result.
#[derive(Debug, Clone)]
pub(crate) struct FieldResult {
    pub span: FieldSpan,
    pub begin_run: usize,
    pub end_run: usize,
    pub graphemes: Range<u32>,
}

/// Where each marker child index of the paragraph is held: before run `i`, or after the last run (`runs.len()`).
fn held_at(p: &Paragraph, records: &Records, index: usize) -> Option<usize> {
    for (i, run) in p.runs.iter().enumerate() {
        if let Some(Rec::Run { lead, from: None, .. }) = records.get(&run.id) {
            if lead.contains(&index) {
                return Some(i);
            }
        }
    }
    match records.get(&p.id) {
        Some(Rec::Paragraph { tail, .. }) if tail.contains(&index) => Some(p.runs.len()),
        _ => None,
    }
}

/// The paragraph's fields that it holds whole and whose result is not empty, in order of their begin.
pub(crate) fn field_results(p: &Paragraph, records: &Records) -> Vec<FieldResult> {
    let Some(Rec::Paragraph { fields, .. }) = records.get(&p.id) else { return Vec::new() };
    if fields.is_empty() {
        return Vec::new();
    }
    let lp = LogicalParagraph::new(p);
    let mut out: Vec<FieldResult> = fields
        .iter()
        .filter_map(|span| {
            let begin_run = held_at(p, records, span.begin)?;
            let separate_run = held_at(p, records, span.separate?)?;
            let end_run = held_at(p, records, span.end)?;
            if !(begin_run <= separate_run && separate_run <= end_run) {
                return None;
            }
            let graphemes = lp.run_start_index(separate_run)..lp.run_start_index(end_run);
            (graphemes.start < graphemes.end).then(|| FieldResult { span: span.clone(), begin_run, end_run, graphemes })
        })
        .collect();
    out.sort_by_key(|field| field.span.begin);
    out
}

/// Whether deleting graphemes `[start, end)` reaches a character of one of the paragraph's fields without taking the field
/// whole: the range crosses the field's begin, its separator or its end and does not cover its whole result. A field with an
/// empty result is never taken whole. Word's Backspace and Delete take a field whole (410b); what they do to a range that only
/// crosses an edge is not measured, so a tracked deletion of one is refused (414b).
pub(crate) fn deletion_cuts_field(p: &Paragraph, records: &Records, start: u32, end: u32) -> bool {
    let Some(Rec::Paragraph { fields, .. }) = records.get(&p.id) else { return false };
    if start >= end || fields.is_empty() {
        return false;
    }
    let lp = LogicalParagraph::new(p);
    let inside = |at: u32| start < at && at < end;
    fields.iter().any(|span| {
        let (Some(begin_run), Some(end_run)) = (held_at(p, records, span.begin), held_at(p, records, span.end)) else { return false };
        let result_run = span.separate.and_then(|separate| held_at(p, records, separate)).unwrap_or(begin_run);
        let (begin, first, last) = (lp.run_start_index(begin_run), lp.run_start_index(result_run), lp.run_start_index(end_run));
        let whole = first < last && start <= first && last <= end;
        !whole && (inside(begin) || inside(first) || inside(last))
    })
}

/// The fields whose whole result lies in `[start, end)`: a deletion of that range takes them whole.
pub(crate) fn covered_fields(p: &Paragraph, records: &Records, start: u32, end: u32) -> Vec<FieldResult> {
    field_results(p, records).into_iter().filter(|field| start <= field.graphemes.start && field.graphemes.end <= end).collect()
}

/// Deletes `fields` whole as a tracked change of `date` (414b): their children from the begin to the end (the field characters,
/// the code, and any empty run or marker among them) stay where they are and are listed in `tracked_deleted`, so the save
/// writes them in the deletion with the result, as Word does. They are no longer fields the keys know. The result's text is
/// left to the text edit.
pub(crate) fn delete_fields_tracked(p: &Paragraph, records: &mut Records, fields: &[FieldResult], date: &str) {
    let Some(Rec::Paragraph { fields: spans, tracked_deleted, .. }) = records.get_mut(&p.id) else { return };
    for field in fields {
        for index in field.span.begin..=field.span.end {
            tracked_deleted.retain(|(held, _)| *held != index);
            tracked_deleted.push((index, date.to_string()));
        }
        tracked_deleted.sort();
        spans.retain(|span| *span != field.span);
    }
}

/// Keeps where the results of Word's own fields are, by paragraph, under `DOCX_FIELDS_KEY` (the window's keys read it, 410b):
/// `{paragraph id: [[start, end], ...]}`, left out while there are none.
pub(crate) fn store(document: &FlowDocument, records: &Records, preserved: &mut BTreeMap<String, Value>) {
    let mut fields = serde_json::Map::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        let results = field_results(p, records);
        if !results.is_empty() {
            let ranges: Vec<Value> = results.iter().map(|field| json!([field.graphemes.start, field.graphemes.end])).collect();
            fields.insert(p.id.clone(), Value::Array(ranges));
        }
    });
    let key = designllm_contracts::DOCX_FIELDS_KEY.to_string();
    if fields.is_empty() {
        preserved.remove(&key);
    } else {
        preserved.insert(key, Value::Object(fields));
    }
}

/// Deletes the fields whose whole result lies in `[start, end)`: their characters and code (the begin, the code up to the
/// separator, the separator and the end) leave the runs' leads and the paragraph tail and are listed in `deleted`. The result
/// text is left to the text edit, which covers it.
pub(crate) fn delete_covered_fields(p: &Paragraph, records: &mut Records, start: u32, end: u32) -> bool {
    let covered: Vec<FieldResult> =
        field_results(p, records).into_iter().filter(|field| start <= field.graphemes.start && field.graphemes.end <= end).collect();
    if covered.is_empty() {
        return false;
    }
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    for field in &covered {
        let separate = field.span.separate.unwrap_or(field.span.end);
        gone.extend(field.span.begin..=separate);
        gone.insert(field.span.end);
    }
    for run in &p.runs {
        if let Some(Rec::Run { lead, range_starts, range_ends, .. }) = records.get_mut(&run.id) {
            lead.retain(|index| !gone.contains(index));
            range_starts.retain(|index| !gone.contains(index));
            range_ends.retain(|index| !gone.contains(index));
        }
    }
    if let Some(Rec::Paragraph { tail, fields, deleted, .. }) = records.get_mut(&p.id) {
        let held: Vec<usize> = gone.iter().copied().collect();
        tail.retain(|index| !gone.contains(index));
        fields.retain(|span| !covered.iter().any(|field| field.span == *span));
        deleted.extend(held);
        deleted.sort_unstable();
        deleted.dedup();
    }
    true
}

/// Where text typed at grapheme `at` goes when `at` is the end of a field's result (after the field, 410b) or the start of a
/// field's result at the start of the paragraph (before it): `Some((run, 0))`, after making the run when there is none to take
/// it. A new run takes the formatting of `like` (the run before it) and, after a field, the markers up to the field's end.
pub(crate) fn field_insertion(p: &mut Paragraph, records: &mut Records, at: u32, like: impl Fn(&Records, &TextRun) -> (TextRun, Rec)) -> DltResult<Option<(usize, usize)>> {
    let fields = field_results(p, records);
    // The outermost field that ends here.
    if let Some(field) = fields.iter().filter(|field| field.graphemes.end == at).min_by_key(|field| field.span.begin) {
        let run = field.end_run;
        let end = field.span.end;
        if run < p.runs.len() && !p.runs[run].protected {
            return Ok(Some((run, 0)));
        }
        // A run of its own after the field's end: it takes the markers up to the end from the run (or tail) that holds them.
        let source = p.runs[field.end_run.saturating_sub(1).min(p.runs.len().saturating_sub(1))].clone();
        let (new_run, mut new_rec) = like(records, &source);
        let taken: Vec<usize> = if run < p.runs.len() {
            match records.get_mut(&p.runs[run].id) {
                Some(Rec::Run { lead, .. }) => {
                    let cut = lead.iter().position(|index| *index == end).map_or(0, |i| i + 1);
                    lead.drain(..cut).collect()
                }
                _ => Vec::new(),
            }
        } else {
            match records.get_mut(&p.id) {
                Some(Rec::Paragraph { tail, .. }) => {
                    let cut = tail.iter().position(|index| *index == end).map_or(0, |i| i + 1);
                    tail.drain(..cut).collect()
                }
                _ => Vec::new(),
            }
        };
        if let Rec::Run { lead, .. } = &mut new_rec {
            *lead = taken;
        }
        records.insert(new_run.id.clone(), new_rec);
        p.runs.insert(run, new_run);
        return Ok(Some((run, 0)));
    }
    if at == 0 {
        if let Some(field) = fields.iter().find(|field| field.graphemes.start == 0) {
            let run = field.begin_run;
            let (new_run, new_rec) = like(records, &p.runs[run].clone());
            records.insert(new_run.id.clone(), new_rec);
            p.runs.insert(run, new_run);
            return Ok(Some((run, 0)));
        }
    }
    Ok(None)
}
