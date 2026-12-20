//! The text of a Word text box as a story of its own (record 434).
//!
//! The engine lists the text boxes of the body whose text can be edited under `DOCX_TEXT_BOXES_KEY`: each box's own paragraphs,
//! named `{run}#text#p{n}` by their place, and the page's source map has their lines. A click on a box's line opens the edit of
//! that paragraph as a body paragraph's ([`super::doc_tree::find_paragraph`] finds it here); typing sends `replace_text`, Enter
//! `split_paragraph` naming the new paragraph by the next place, and Backspace at a paragraph's start or Delete at its end
//! `merge_paragraphs` with the box's paragraph before or after it. The caret keys move among the box's paragraphs and do not
//! leave the box, as in Word. While Track Changes is on the box's text is not edited (not measured against Word).

use designllm_contracts::{Artifact, FlowBlock, FlowDocument, Paragraph, Section};

/// The run and the place of a text box paragraph id.
pub(super) fn parse_id(id: &str) -> Option<(&str, usize)> {
    let (run, index) = id.rsplit_once("#text#p")?;
    if run.is_empty() || index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((run, index.parse().ok()?))
}

/// The id of paragraph `index` of the text box of run `run`.
pub(super) fn place_id(run: &str, index: usize) -> String {
    format!("{run}#text#p{index}")
}

/// The paragraphs of the text box holding paragraph `id`, from the document's key, in order.
pub(super) fn box_paragraphs(artifact: &Artifact, id: &str) -> Option<Vec<Paragraph>> {
    let (run, _) = parse_id(id)?;
    let list = artifact.native.as_ref()?.preserved.get(designllm_contracts::DOCX_TEXT_BOXES_KEY)?.as_array()?;
    let entry = list.iter().find(|entry| entry.get("run").and_then(serde_json::Value::as_str) == Some(run))?;
    serde_json::from_value(entry.get("paragraphs")?.clone()).ok()
}

/// Paragraph `id` of a text box.
pub(super) fn box_paragraph(artifact: &Artifact, id: &str) -> Option<Paragraph> {
    box_paragraphs(artifact, id)?.into_iter().find(|p| p.id == id)
}

/// The text box holding paragraph `id` as a document of one section, for the keys that find a paragraph's neighbours
/// (`story_enter::paragraph_change`).
pub(super) fn box_document(artifact: &Artifact, id: &str) -> Option<FlowDocument> {
    let paragraphs = box_paragraphs(artifact, id)?;
    let blocks = paragraphs.into_iter().map(FlowBlock::Paragraph).collect();
    let section = Section { id: "text-box".into(), setup: Default::default(), blocks };
    Some(FlowDocument { sections: vec![section], styles: Default::default() })
}

/// The ids of the paragraphs of the text box holding paragraph `id`, in order.
pub(super) fn box_order(artifact: &Artifact, id: &str) -> Option<Vec<String>> {
    Some(box_paragraphs(artifact, id)?.into_iter().map(|p| p.id).collect())
}
