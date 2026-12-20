//! Page breaks written in the text of a DOCX (`w:br w:type="page"`).
//!
//! A page break run is plain text in the document model: a form feed (U+000C), which the parser reads and the writer writes
//! back as `w:br w:type="page"`. The flow layout breaks the page after the line that holds it, so a paragraph of only breaks
//! ends the page where it stands, as Word does. A break run that also holds a rendered-page marker stays a protected atom in the
//! model; the layout copy of the document writes that atom as a form feed (`mark_for_layout`).

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Id, TextRun};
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

/// The protected runs that are page breaks, or breaks outside a run (a line or page break), by id.
pub(crate) fn run_ids(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeSet<Id>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(BTreeSet::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut out = BTreeSet::new();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id) else { continue };
            // A `w:br` outside a run is an atom that holds its break already (`parse::atom_display`).
            if is_break_run(child) || is_w(child, "br") {
                out.insert(run.id.clone());
            }
        }
    });
    Ok(out)
}

/// The breaks that stand outside any paragraph (a `w:br` in the body, a cell or a block-level content control), by the paragraph
/// they go to: Word reads each as a break at the start of the next paragraph in document order and writes it there on save (Word
/// 16, body_level_cases.py br_page, br_text, br_cell; bugs/docx-body-level-break.md). A page break is a form feed, any other a
/// line feed. The parser skips them (`parse::is_stray`) and the writer keeps them where they are.
///
/// Column breaks are laid out by [`column_breaks_for_layout`].
pub(crate) fn stray_breaks(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeMap<Id, String>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(BTreeMap::new()) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let root = tree.root();
    let stray = |n: &Node<'_, '_>| is_w(*n, "br") && !n.ancestors().skip(1).any(|a| is_w(a, "p") || is_w(a, "r"));
    let mut out = BTreeMap::new();
    if !root.descendants().any(|n| stray(&n)) {
        return Ok(out);
    }
    let paragraphs: BTreeMap<usize, &Id> = records
        .iter()
        .filter_map(|(id, rec)| match rec {
            Rec::Paragraph { path: Some(path), .. } => tree::node_at(root, path).map(|node| (node.range().start, id)),
            _ => None,
        })
        .collect();
    let mut pending = String::new();
    for node in root.descendants() {
        if stray(&node) {
            pending.push(if is_page_br(node) { '\u{000C}' } else { '\n' });
        } else if is_w(node, "p") && !pending.is_empty() {
            if let Some(id) = paragraphs.get(&node.range().start) {
                let lead = std::mem::take(&mut pending);
                out.entry((*id).clone()).and_modify(|text: &mut String| text.insert_str(0, &lead)).or_insert(lead);
            }
        }
    }
    Ok(out)
}

fn is_column_br(node: Node<'_, '_>) -> bool {
    is_w(node, "br") && w_attr(node, "type") == Some("column")
}


/// Puts the breaks of [`stray_breaks`] at the start of their paragraphs in `document` (the copy the layout reads), as a run in
/// the style of the paragraph's first run.
pub(crate) fn lead_for_layout(document: &mut FlowDocument, leads: &BTreeMap<Id, String>) {
    if leads.is_empty() {
        return;
    }
    for section in &mut document.sections {
        lead_blocks(&mut section.blocks, leads);
    }
}

fn lead_blocks(blocks: &mut [FlowBlock], leads: &BTreeMap<Id, String>) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                if let Some(text) = leads.get(&paragraph.id) {
                    let mut run = TextRun::new(format!("{}#br", paragraph.id), text.clone());
                    if let Some(first) = paragraph.runs.first() {
                        run.style = first.style.clone();
                    }
                    paragraph.runs.insert(0, run);
                }
            }
            FlowBlock::Table(table) => {
                for cell in table.rows.iter_mut().flatten() {
                    lead_blocks(&mut cell.blocks, leads);
                }
            }
            FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
        }
    }
}

/// Writes each page break run in `document` (the copy the layout reads) as a form feed, and each break outside a run as the break it
/// holds, in the sections and in their table cells.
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
                    if run.text != "\n" && run.text != "\u{000C}" {
                        run.text = "\u{000C}".to_string();
                    }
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

/// The text the layout reads for a column break (word-layout-model.md §4.30): U+000E, Word's own character for one, in a section
/// with columns; a page break (U+000C) in a section of one column, where the text restarts on the next page (ECMA-376 Part 1
/// §17.3.3.1, continuous_page_cases.py H2, column_break_cases.py `one_col_mid`).
fn column_break_text(columns: u32) -> &'static str {
    if columns > 1 { "\u{000E}" } else { "\u{000C}" }
}

/// The number of column breaks of `node` when it is a run of column breaks and nothing else (its children are run properties,
/// rendered-page markers and column breaks), which the parser keeps as a marker without text (`Rec::Run::lead`,
/// `Rec::Paragraph::tail`); 0 otherwise.
fn column_break_run(node: Node<'_, '_>) -> usize {
    let children = elements(node);
    let breaks = children.iter().filter(|c| is_column_br(**c)).count();
    let only = children.iter().all(|c| is_w(*c, "rPr") || is_w(*c, "lastRenderedPageBreak") || is_column_br(*c));
    if is_w(node, "r") && only { breaks } else { 0 }
}

/// The text of a run that holds a column break among its text (a protected atom in the model, shown without its breaks): its text,
/// tabs and breaks in order, with `column` for each column break. None for a run with anything else in it (an object, a field).
fn run_text_with_column_breaks(node: Node<'_, '_>, column: &str) -> Option<String> {
    if !is_w(node, "r") || !elements(node).iter().any(|c| is_column_br(*c)) {
        return None;
    }
    let mut text = String::new();
    for child in elements(node) {
        if is_w(child, "t") {
            text.push_str(&tree::w_text(child));
        } else if is_column_br(child) {
            text.push_str(column);
        } else if is_page_br(child) {
            text.push('\u{000C}');
        } else if is_w(child, "br") || is_w(child, "cr") {
            text.push('\n');
        } else if is_w(child, "tab") {
            text.push('\t');
        } else if !is_w(child, "rPr") && !is_w(child, "lastRenderedPageBreak") {
            return None;
        }
    }
    Some(text)
}

/// The column breaks of the body for the layout (word-layout-model.md §4.30): by run id, the breaks that go before that run (its
/// lead markers) and the text of an atom run with breaks among its text; by paragraph id, the breaks that end the paragraph (its tail
/// markers). Only the paragraphs of the sections' blocks: a column break in a table cell breaks nothing (`table`, C4).
#[derive(Debug, Default)]
pub(crate) struct ColumnBreaks {
    before: BTreeMap<Id, String>,
    runs: BTreeMap<Id, String>,
    after: BTreeMap<Id, String>,
}

/// Reads the column breaks of the body paragraphs (see [`ColumnBreaks`]).
pub(crate) fn column_breaks(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<ColumnBreaks> {
    let mut out = ColumnBreaks::default();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let root = tree.root();
    if !root.descendants().any(|n| is_column_br(n)) {
        return Ok(out);
    }
    let records = model::records_from_mappings(&native.mappings)?;
    let document = engine::document_of(artifact)?;
    for section in &document.sections {
        let column = column_break_text(section.setup.columns.count);
        for block in &section.blocks {
            let FlowBlock::Paragraph(p) = block else { continue };
            let Some(Rec::Paragraph { path: Some(path), tail, .. }) = records.get(&p.id) else { continue };
            let Some(node) = tree::node_at(root, path) else { continue };
            let kids = elements(node);
            let breaks = |indices: &[usize]| column.repeat(indices.iter().filter_map(|i| kids.get(*i)).map(|k| column_break_run(*k)).sum());
            for run in &p.runs {
                let Some(Rec::Run { origin, lead, atom, .. }) = records.get(&run.id) else { continue };
                let before = breaks(lead);
                if !before.is_empty() {
                    out.before.insert(run.id.clone(), before);
                }
                if let Some(text) = origin.filter(|_| *atom).and_then(|i| kids.get(i)).and_then(|k| run_text_with_column_breaks(*k, column)) {
                    out.runs.insert(run.id.clone(), text);
                }
            }
            let after = breaks(tail);
            if !after.is_empty() {
                out.after.insert(p.id.clone(), after);
            }
        }
    }
    Ok(out)
}

/// Writes the column breaks of [`column_breaks`] into `document` (the copy the layout reads): a run of breaks before the run whose
/// lead they are, or at the end of the paragraph, in the style of the run next to it; an atom run with breaks among its text as that
/// text. The breaks of the first run of a paragraph that starts with them go at its start.
pub(crate) fn column_breaks_for_layout(document: &mut FlowDocument, breaks: &ColumnBreaks) {
    if breaks.before.is_empty() && breaks.runs.is_empty() && breaks.after.is_empty() {
        return;
    }
    for section in &mut document.sections {
        for block in &mut section.blocks {
            let FlowBlock::Paragraph(paragraph) = block else { continue };
            let mut runs = Vec::with_capacity(paragraph.runs.len());
            for (index, mut run) in std::mem::take(&mut paragraph.runs).into_iter().enumerate() {
                if let Some(text) = breaks.before.get(&run.id) {
                    let mut lead = TextRun::new(format!("{}#colbr{index}", paragraph.id), text.clone());
                    lead.style = run.style.clone();
                    runs.push(lead);
                }
                if let Some(text) = breaks.runs.get(&run.id) {
                    run.text = text.clone();
                    run.protected = false;
                }
                runs.push(run);
            }
            if let Some(text) = breaks.after.get(&paragraph.id) {
                let mut end = TextRun::new(format!("{}#colbr", paragraph.id), text.clone());
                end.style = runs.last().map(|run: &TextRun| run.style.clone()).unwrap_or_default();
                runs.push(end);
            }
            paragraph.runs = runs;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{document_of, DocxEngine};
    use crate::template::DOCX_MIME;
    use crate::word_axes::Assets;
    use designllm_contracts::{ArtifactKind, AssetStore, EngineAdapter, OpenInput, PageSetup, Paragraph, ParagraphFormat, RenderScene, Section, TextRun};
    use designllm_package::Package;
    use designllm_render::Renderer;
    use std::path::PathBuf;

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

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// The engine's layout of a blank DOCX whose body is `body` (bundled fonts only), and the ids of its body paragraphs.
    fn layout_of(body: &str) -> (RenderScene, Vec<Id>) {
        let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        let mut package = Package::open(&crate::template::blank_package(None, "Break").unwrap()).unwrap();
        package.set_part("word/document.xml", xml.into_bytes()).unwrap();
        let assets = Assets::default();
        let asset = assets.put(&package.encode().unwrap(), DOCX_MIME).unwrap();
        let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let artifact = DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Break".into(), asset }, &ctx).unwrap();
        let ids = document_of(&artifact).unwrap().sections[0]
            .blocks
            .iter()
            .filter_map(|block| match block {
                FlowBlock::Paragraph(p) => Some(p.id.clone()),
                _ => None,
            })
            .collect();
        (DocxEngine.layout(&artifact, &ctx).unwrap(), ids)
    }

    /// The top of each text line of paragraph `id` on page `page`, in ascending order.
    fn line_tops(scene: &RenderScene, page: usize, id: &str) -> Vec<i64> {
        let tops: BTreeSet<i64> = scene.pages[page]
            .source_map
            .iter()
            .filter(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id.as_str() == id))
            .map(|r| r.bounds.y)
            .collect();
        tops.into_iter().collect()
    }

    #[test]
    fn a_page_break_at_the_end_of_a_paragraph_leaves_it_one_line_and_the_next_paragraph_at_the_top_of_the_next_page() {
        let (scene, ids) = layout_of(r#"<w:p><w:r><w:t>첫 문단</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p><w:p><w:r><w:t>다음 문단</w:t></w:r></w:p>"#);
        assert_eq!(scene.pages.len(), 2);
        assert_eq!(line_tops(&scene, 0, &ids[0]).len(), 1, "the paragraph with the break is one line");
        assert!(line_tops(&scene, 1, &ids[0]).is_empty(), "no line of it follows the break");
        assert_eq!(line_tops(&scene, 1, &ids[1]), line_tops(&scene, 0, &ids[0]), "the next paragraph starts at the top of the next page");
    }

    #[test]
    fn a_page_break_at_the_start_and_page_break_before_still_start_the_next_page_at_its_top() {
        for body in [
            r#"<w:p><w:r><w:t>첫 문단</w:t></w:r></w:p><w:p><w:r><w:br w:type="page"/></w:r><w:r><w:t>다음 문단</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>첫 문단</w:t></w:r></w:p><w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>다음 문단</w:t></w:r></w:p>"#,
        ] {
            let (scene, ids) = layout_of(body);
            assert_eq!(scene.pages.len(), 2, "{body}");
            assert_eq!(line_tops(&scene, 1, &ids[1]), line_tops(&scene, 0, &ids[0]), "{body}");
        }
    }

    #[test]
    fn a_column_break_that_starts_a_paragraph_of_a_one_column_section_starts_the_next_page() {
        // Word 16 (tests/word-oracle/continuous_page_cases.py `colbr`, `pagebr`; bugs/docx-column-break-one-column.md): the text after
        // the column break starts page 2 at the top, as after a page break, and the page is the section's.
        let body = r#"<w:p><w:r><w:t>첫 문단</w:t></w:r></w:p><w:p><w:r><w:rPr><w:b/></w:rPr><w:br w:type="column"/></w:r><w:r><w:t>다음 문단</w:t></w:r></w:p>"#;
        let (scene, ids) = layout_of(body);
        assert_eq!(scene.pages.len(), 2);
        assert_eq!(line_tops(&scene, 1, &ids[1]), line_tops(&scene, 0, &ids[0]));
        // A column break after text ends its line, and the text after it starts page 2 (column_break_cases.py `one_col_mid`, record 400).
        let later = r#"<w:p><w:r><w:t>첫 문단</w:t></w:r><w:r><w:br w:type="column"/></w:r><w:r><w:t>뒤</w:t></w:r></w:p>"#;
        assert_eq!(layout_of(later).0.pages.len(), 2);
    }
}
