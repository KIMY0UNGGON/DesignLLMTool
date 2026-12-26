//! Word's Layout > Breaks > Column (단 나누기): `Operation::ReplaceText` that puts Word's own character for the break, U+000E,
//! at a caret.
//!
//! Word 16 (measured 2026-12-25, `word-oracle/merged_cell_and_break_cases.py`, `Selection.InsertBreak(8)`): the paragraph is
//! split at the caret, and the paragraph after it starts with the run `<w:r><w:br w:type="column"/></w:r>`. At the start of a
//! paragraph nothing is split; at its end the new paragraph holds the break only. One column or several makes no difference.

use designllm_contracts::{new_id, Artifact, Diagnostic, DltError, DltResult, EngineContext, FlowBlock, Id, Operation, TextRange};

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::{marked_bytes, with_document_part};
use crate::review::{refuse_marker_text, replace_text_marks, RANGE_START};

/// Word's character for a column break.
pub(crate) const COLUMN_BREAK: &str = "\u{000E}";

const BREAK_RUN: &str = r#"<w:r><w:br w:type="column"/></w:r>"#;

pub(crate) fn apply(engine: &DocxEngine, artifact: &Artifact, original: &Original, range: &TextRange, context: &EngineContext<'_>) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    if range.start != range.end {
        return Err(DltError::invalid("a column break goes at a caret: give an empty range"));
    }
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("a column break is not inserted while Track Changes is on (not measured against Word)"));
    }
    let state = engine::load_state(artifact)?;
    let body = state.document.sections.iter().flat_map(|section| &section.blocks).any(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == range.paragraph_id));
    if !body {
        return Err(DltError::unsupported("a column break goes in a paragraph of the body: in a table cell it breaks nothing"));
    }
    refuse_marker_text(&state.document)?;
    let mut operations = Vec::new();
    let mut paragraph = range.paragraph_id.clone();
    if range.start > 0 {
        let new = new_id();
        operations.push(Operation::SplitParagraph { paragraph_id: paragraph, offset: range.start, new_paragraph_id: new.clone() });
        paragraph = new;
    }
    operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: paragraph, start: 0, end: 0 }, text: RANGE_START.to_string() });
    let bytes = marked_bytes(engine, artifact, state, original, &operations, context)?;
    let rewritten = with_document_part(&bytes, |xml| {
        let placed = replace_text_marks(xml, &[(RANGE_START, BREAK_RUN.to_string())])?;
        // The empty run of a new paragraph without text.
        let placed = String::from_utf8(placed).map_err(|e| DltError::invalid(e.to_string()))?;
        Ok(placed.replace(&format!("{BREAK_RUN}<w:r></w:r>"), BREAK_RUN).into_bytes())
    })?;
    let next = engine.rebuild(artifact, &rewritten, "column break", context)?;
    Ok((next, vec![range.paragraph_id.clone()], Vec::new()))
}
