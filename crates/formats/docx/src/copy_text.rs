//! Word's paste of a copy made in the same document (record 395, `Operation::CopyText`).
//!
//! The copied characters go in as runs of their own, each with the record of the run it was copied from: its character
//! formatting (direct properties and run style), its place in a link (`w:hyperlink`), or its object (a picture, a simple field,
//! an equation). The record points at the original child it was read from (`Rec::Run::from`), so the save writes the copy
//! from that child: a link's start tag and its relationship, a picture's drawing with a new `wp:docPr` id (`write.rs`).
//!
//! As Word's paste (measured, `tests/word-oracle/paragraph_copy_objects.py`): bookmarks and comment ranges stay where they are
//! (they are markers of a run, not copied); a tracked deletion is not copied and a tracked insertion is copied as plain text.
//! A footnote reference is left out (Word copies the note too: not implemented). With track changes on, the copy is a tracked
//! insertion; a link in it stays a link, written as Word writes it: a `HYPERLINK` field inside the insertion (413, `write.rs`).

use designllm_contracts::{DltError, DltResult, Paragraph, TextRange, TextRun};
use designllm_flow::tree::{find_paragraph, find_paragraph_mut};
use designllm_flow::LogicalParagraph;

use crate::model::{self, ClipRun, Rec, Records, Revision};
use crate::ops::{own_insertion, split_at, Changed, State};

/// The id prefix of a cut kept for its paste (411, `Rec::Clip`). `CopyText` into a paragraph id with it keeps the copy there
/// instead of in the document; `CopyText` from a range of such an id pastes it. A new cut's pieces drop the cut kept before. The cut's change set keeps the copy, so a paste
/// after the cut brings back the links and pictures the cut took out of the document.
pub const CLIP_PREFIX: &str = "clip:";

/// Puts a copy of `source` at grapheme `at` of paragraph `paragraph_id`, or keeps it as the cut `paragraph_id` (`CLIP_PREFIX`).
pub(crate) fn copy_text(work: &mut State, source: &TextRange, paragraph_id: &str, at: u32, changed: &mut Changed) -> DltResult<()> {
    let copies = copied_runs(work, source)?;
    if paragraph_id.starts_with(CLIP_PREFIX) {
        let runs = copies.into_iter().map(|(run, record)| ClipRun { text: run.text, style: run.style, protected: run.protected, record }).collect();
        // Only the last cut is kept: its pieces share the id up to the last ':' (`clip:<cut>:<piece>`).
        let cut = paragraph_id.rsplit_once(':').map_or(paragraph_id, |(cut, _)| cut);
        work.records.retain(|id, rec| !matches!(rec, Rec::Clip { .. }) || id.rsplit_once(':').is_some_and(|(other, _)| other == cut));
        work.records.insert(paragraph_id.to_string(), Rec::Clip { runs });
        return Ok(());
    }
    let date = work.track_revisions.then(model::now_utc);
    let p = find_paragraph_mut(&mut work.document, paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(paragraph_id))?;
    LogicalParagraph::new(p).check_range(at, at)?;
    split_at(p, &mut work.records, at)?;
    let mut index = if at == 0 {
        0
    } else {
        let lp = LogicalParagraph::new(p);
        lp.graphemes[at as usize - 1].pieces.last().map(|piece| piece.run + 1).unwrap_or(p.runs.len())
    };
    for (run, mut record) in copies {
        if let (Some(date), Rec::Run { revision, .. }) = (&date, &mut record) {
            *revision = Some(own_insertion(date));
        }
        changed.add(&run.id);
        work.records.insert(run.id.clone(), record);
        p.runs.insert(index, run);
        index += 1;
    }
    changed.add(paragraph_id);
    Ok(())
}

/// The runs a copy of `source` is made of, with new ids, and their records.
fn copied_runs(work: &State, source: &TextRange) -> DltResult<Vec<(TextRun, Rec)>> {
    if source.paragraph_id.starts_with(CLIP_PREFIX) {
        return clip_runs(work, source);
    }
    let p = find_paragraph(&work.document, &source.paragraph_id).ok_or_else(|| crate::ops::not_found_paragraph(&source.paragraph_id))?;
    runs_of(p, &work.records, source)
}

/// The runs of the cut kept as `source.paragraph_id`, graphemes `source.start..source.end` (the end held to the cut's length),
/// with new ids.
fn clip_runs(work: &State, source: &TextRange) -> DltResult<Vec<(TextRun, Rec)>> {
    let Some(Rec::Clip { runs }) = work.records.get(&source.paragraph_id) else {
        return Err(DltError::new(designllm_contracts::ErrorCode::NotFound, format!("no cut is kept as {}", source.paragraph_id)));
    };
    let mut records = Records::new();
    let mut paragraph = Paragraph { id: source.paragraph_id.clone(), runs: Vec::new(), style_ref: None, format: Default::default() };
    for clip in runs {
        let id = designllm_contracts::new_id();
        records.insert(id.clone(), clip.record.clone());
        paragraph.runs.push(TextRun { style: clip.style.clone(), protected: clip.protected, ..TextRun::new(id, clip.text.clone()) });
    }
    let length = LogicalParagraph::new(&paragraph).len();
    let range = TextRange { paragraph_id: source.paragraph_id.clone(), start: source.start.min(length), end: source.end.min(length) };
    runs_of(&paragraph, &records, &range)
}

/// The runs a copy of graphemes `source.start..source.end` of paragraph `p` is made of, with new ids, and their records.
fn runs_of(p: &Paragraph, records: &Records, source: &TextRange) -> DltResult<Vec<(TextRun, Rec)>> {
    let lp = LogicalParagraph::new(p);
    lp.check_range(source.start, source.end)?;
    if source.start >= source.end {
        return Err(DltError::invalid("copy_text needs a source range with characters"));
    }
    // Each run's part of the range, as a byte range of its text.
    let mut spans: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
    for grapheme in &lp.graphemes[source.start as usize..source.end as usize] {
        for piece in &grapheme.pieces {
            match spans.last_mut() {
                Some((run, bytes)) if *run == piece.run => bytes.end = piece.bytes.end,
                _ => spans.push((piece.run, piece.bytes.clone())),
            }
        }
    }
    let element = model::element_path(records.get(&source.paragraph_id)).cloned();
    let mut out = Vec::new();
    for (run_index, bytes) in spans {
        let run = &p.runs[run_index];
        let Some(Rec::Run { origin, atom, direct, rstyle, revision, note, link, from, .. }) = records.get(&run.id) else {
            return Err(DltError::new(designllm_contracts::ErrorCode::IntegrityError, format!("run {} has no native record", run.id)));
        };
        if matches!(revision, Some(Revision::Deleted { .. })) || note.is_some() {
            continue;
        }
        let object = run.protected || *atom;
        // An object an edit made (no original child) is not copied.
        if object && origin.is_none() {
            continue;
        }
        let text = if object { run.text.clone() } else { run.text[bytes].to_string() };
        if text.is_empty() && !object {
            continue;
        }
        // A run of a tracked insertion of the file is copied as plain text: it does not point into that insertion.
        let in_insertion = matches!(revision, Some(Revision::Inserted { source: Some(_), .. }));
        let from = origin.filter(|_| !in_insertion).and_then(|_| from.clone().or_else(|| element.clone()));
        let origin = origin.filter(|_| from.is_some());
        if object && origin.is_none() {
            continue;
        }
        let id = designllm_contracts::new_id();
        let record = Rec::Run {
            origin,
            atom: *atom,
            direct: direct.clone(),
            rstyle: rstyle.clone(),
            lead: Vec::new(),
            range_starts: Vec::new(),
            range_ends: Vec::new(),
            revision: None,
            note: None,
            link: origin.and(*link),
            from,
        };
        out.push((TextRun { style: run.style.clone(), protected: run.protected, ..TextRun::new(id, text) }, record));
    }
    Ok(out)
}
