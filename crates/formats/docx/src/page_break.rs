//! Page breaks written in the text of a DOCX (`w:br w:type="page"`).
//!
//! A page break run is plain text in the document model: a form feed (U+000C), which the parser reads and the writer writes
//! back as `w:br w:type="page"`. The flow layout breaks the page after the line that holds it, so a paragraph of only breaks
//! ends the page where it stands, as Word does. A break run that also holds a rendered-page marker stays a protected atom in the
//! model; the layout copy of the document writes that atom as a form feed (`mark_for_layout`).

use std::collections::BTreeSet;

use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Id};
use designllm_flow as flow;
use roxmltree::Node;

use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::tree::{self, elements, is_w, w_attr};

/// Whether `run` is a page break and nothing else: its children are run properties, rendered-page markers and page breaks, and
/// at least one of them is a page break.
pub(crate) fn is_break_run(run: Node<'_, '_>) -> bool {
    let children = elements(run);
    is_w(run, "r") && children.iter().any(|c| is_page_br(*c)) && children.iter().all(|c| is_w(*c, "rPr") || is_w(*c, "lastRenderedPageBreak") || is_page_br(*c))
}

fn is_page_br(node: Node<'_, '_>) -> bool {
    is_w(node, "br") && w_attr(node, "type") == Some("page")
}

/// The protected runs that are page breaks, by id.
pub(crate) fn run_ids(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeSet<Id>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(BTreeSet::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut out = BTreeSet::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some(Rec::Paragraph { path: Some(path), .. }) = records.get(&p.id) else { return };
        let Some(node) = tree::node_at(tree.root(), path) else { return };
        let kids = elements(node);
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { origin: Some(index), atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = kids.get(*index).copied() else { continue };
            if is_break_run(child) {
                out.insert(run.id.clone());
            }
        }
    });
    Ok(out)
}

/// Writes each page break run in `document` (the copy the layout reads) as a form feed, in the sections and in their table cells.
pub(crate) fn mark_for_layout(document: &mut FlowDocument, breaks: &BTreeSet<Id>) {
    for section in &mut document.sections {
        mark_blocks(&mut section.blocks, breaks);
    }
}

fn mark_blocks(blocks: &mut [FlowBlock], breaks: &BTreeSet<Id>) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                for run in paragraph.runs.iter_mut().filter(|run| run.protected && breaks.contains(&run.id)) {
                    run.protected = false;
                    run.text = "\u{000C}".to_string();
                }
            }
            FlowBlock::Table(table) => {
                for cell in table.rows.iter_mut().flatten() {
                    mark_blocks(&mut cell.blocks, breaks);
                }
            }
            FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{PageSetup, Paragraph, ParagraphFormat, Section, TextRun};

    fn paragraph(id: &str, runs: Vec<TextRun>) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs, style_ref: None, format: ParagraphFormat::default() })
    }

    #[test]
    fn a_new_run_may_hold_a_form_feed_but_no_other_control_character() {
        assert!(crate::ops::validate_new_run_text("가\u{000C}나").is_ok());
        assert!(crate::ops::validate_new_run_text("a\u{0007}b").is_err());
        assert!(crate::ops::validate_new_run_text("a\u{FFFC}b").is_err());
    }

    #[test]
    fn a_page_break_run_is_a_form_feed_in_the_layout_copy_wherever_it_stands() {
        let breaks: BTreeSet<Id> = ["brk".to_string()].into_iter().collect();
        let protected = TextRun { protected: true, ..TextRun::new("brk", "\u{FFFC}") };
        let mut document = FlowDocument {
            sections: vec![Section {
                id: "s".into(),
                setup: PageSetup::default(),
                blocks: vec![
                    paragraph("only", vec![protected.clone(), TextRun::new("empty", "")]),
                    paragraph("mixed", vec![TextRun::new("t", "text"), protected]),
                ],
            }],
            styles: Default::default(),
        };
        mark_for_layout(&mut document, &breaks);
        let FlowBlock::Paragraph(only) = &document.sections[0].blocks[0] else { panic!("a paragraph") };
        assert_eq!((only.runs[0].text.as_str(), only.runs[0].protected), ("\u{000C}", false));
        assert_eq!(only.runs[1].text, "");
        let FlowBlock::Paragraph(mixed) = &document.sections[0].blocks[1] else { panic!("a paragraph") };
        assert_eq!((mixed.runs[0].text.as_str(), mixed.runs[1].text.as_str(), mixed.runs[1].protected), ("text", "\u{000C}", false));
    }
}
