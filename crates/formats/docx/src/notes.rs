//! Footnotes and endnotes of a DOCX document.
//!
//! The body shows each reference as a protected run with the note's number. A footnote is drawn at the bottom of the page of
//! its reference, above the bottom margin, under a separator line. The body keeps the room of the notes on each page free (see
//! [`room`] and `flow::LayoutOptions::note_heights`), so the body is laid out once. An endnote is drawn at the end of the
//! document, under a separator line, as flow content. The sizes follow Word's output for a fixture with one footnote and one
//! endnote. A note is not split across pages.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Id, PageSetup, Paragraph, ParagraphFormat, Point, Primitive,
    RenderScene, Section, Size, Style,
};
use designllm_flow as flow;

use crate::engine;
use crate::guard;
use crate::header_footer::{internal_rels, label_blocks, line_box_extent, Labeler};
use crate::model::{self, Rec};
use crate::parse;
use crate::tree::{self, elements, is_w, w_attr};

/// The length of a separator line: 2 in (144 pt), as Word draws it for the fixture.
const SEPARATOR_LENGTH: i64 = 2 * 914_400;
/// The thickness of a separator line: 0.5 pt.
const SEPARATOR_THICKNESS: i64 = 6_350;
/// The distance from the top of the first note line up to the separator line: 7.05 pt (Word, fx08, both notes).
const SEPARATOR_OFFSET: i64 = 89_535;
/// The id of the separator paragraph that opens the endnotes at the end of the document.
pub(crate) const ENDNOTE_SEPARATOR: &str = "endnote-separator";

/// One reference of the body: the run that shows it, the key of the note it opens (`f<id>` or `e<id>`), its number, and the
/// frame its note is laid out in: the text width and the page height of the section of the reference.
#[derive(Debug, Clone)]
pub(crate) struct NoteRef {
    run: Id,
    key: String,
    endnote: bool,
    number: String,
    frame: Size,
}

/// The notes of a document: its references in document order, and the blocks of each note (numbered, labelled, and derived).
pub(crate) struct Notes {
    refs: Vec<NoteRef>,
    bodies: BTreeMap<String, Vec<FlowBlock>>,
}

/// The separator and the notes of one page, as primitives at the bottom of the page.
pub(crate) struct Area {
    primitives: Vec<Primitive>,
}

/// The notes of the document, or `None` when it has no reference to a note.
pub(crate) fn load(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Option<Notes>> {
    let refs = references(artifact, context)?;
    if refs.is_empty() {
        return Ok(None);
    }
    let Some(native) = artifact.native.as_ref() else { return Ok(None) };
    let numbers: BTreeMap<String, String> = refs.iter().map(|r| (r.key.clone(), r.number.clone())).collect();
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = internal_rels(&package, &original.doc_part)?;
    let read = |part: &str| package.part(part).ok().map(|data| data.to_vec());
    let mut bodies = BTreeMap::new();
    for (part, label) in [("word/footnotes.xml", "footnote"), ("word/endnotes.xml", "endnote")] {
        let Ok(bytes) = package.part(part) else { continue };
        for note in parse::parse_note_part(bytes, &original.styles, &rels, &read, &numbers)? {
            let mut blocks = note.blocks;
            let mut labeler = Labeler { prefix: format!("{label}-{}", note.key), next: 0, renamed: BTreeMap::new() };
            label_blocks(&mut blocks, &mut labeler);
            crate::pitch::derive_blocks(&mut blocks, context.renderer)?;
            bodies.insert(note.key, blocks);
        }
    }
    Ok(Some(Notes { refs, bodies }))
}

/// The reference runs of the body, in document order. A reference run is a protected atom whose child element is a
/// `footnoteReference` or an `endnoteReference` (the records give the child's index in the original paragraph).
fn references(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<NoteRef>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut out = Vec::new();
    for section in &document.sections {
        // The paragraphs of a section are visited with the section alone: its notes are laid out at its text width.
        let setup = &section.setup;
        let frame = Size { width: setup.size.width - setup.margin_left - setup.margin_right, height: setup.size.height };
        let alone = FlowDocument { sections: vec![section.clone()], styles: document.styles.clone() };
        flow::tree::for_each_paragraph(&alone, |p| {
            let Some(Rec::Paragraph { path: Some(path), .. }) = records.get(&p.id) else { return };
            let Some(node) = tree::node_at(tree.root(), path) else { return };
            let kids = elements(node);
            for run in p.runs.iter().filter(|r| r.protected) {
                let Some(Rec::Run { origin: Some(index), atom: true, .. }) = records.get(&run.id) else { continue };
                let Some(child) = kids.get(*index).copied() else { continue };
                if !is_w(child, "r") {
                    continue;
                }
                let reference = child.descendants().find_map(|n| {
                    let endnote = if is_w(n, "footnoteReference") {
                        false
                    } else if is_w(n, "endnoteReference") {
                        true
                    } else {
                        return None;
                    };
                    let id = w_attr(n, "id")?;
                    Some((endnote, format!("{}{id}", if endnote { "e" } else { "f" })))
                });
                let Some((endnote, key)) = reference else { continue };
                out.push(NoteRef { run: run.id.clone(), key, endnote, number: run.text.clone(), frame: frame.clone() });
            }
        });
    }
    Ok(out)
}

/// The separator paragraph of a note area: empty, on single spacing, as Word's separator paragraph is. Its line is drawn at its top.
fn separator(id: &str, context: &EngineContext<'_>) -> DltResult<FlowBlock> {
    let mut blocks = vec![FlowBlock::Paragraph(Paragraph {
        id: id.into(),
        runs: Vec::new(),
        style_ref: None,
        format: ParagraphFormat { line_spacing_percent: Some(100), ..Default::default() },
    })];
    crate::pitch::derive_blocks(&mut blocks, context.renderer)?;
    Ok(blocks.remove(0))
}

/// Adds the endnotes to the end of the last section: the separator paragraph, then each endnote in the order of its reference.
pub(crate) fn add_endnotes(document: &mut FlowDocument, notes: &Notes, context: &EngineContext<'_>) -> DltResult<()> {
    let endnotes: Vec<&NoteRef> = notes.refs.iter().filter(|r| r.endnote && notes.bodies.contains_key(&r.key)).collect();
    if endnotes.is_empty() {
        return Ok(());
    }
    let Some(section) = document.sections.last_mut() else { return Ok(()) };
    section.blocks.push(separator(ENDNOTE_SEPARATOR, context)?);
    for reference in endnotes {
        section.blocks.extend(notes.bodies[&reference.key].iter().cloned());
    }
    Ok(())
}

/// The room the body keeps free at the bottom of its page for the notes: the height of the note of each footnote reference, by the
/// run that shows the reference, and the height of the separator above the notes of a page. A note is measured alone, in the frame
/// of its section, from the top of the frame (which holds its space before) to the bottom of its last line with its space after.
/// Notes that share a page take at least this much, since the layout collapses the space between two notes to the larger of the two.
pub(crate) fn room(notes: &Notes, styles: &BTreeMap<String, Style>, context: &EngineContext<'_>) -> DltResult<(BTreeMap<Id, i64>, i64)> {
    let footnotes: Vec<&NoteRef> = notes.refs.iter().filter(|r| !r.endnote && notes.bodies.contains_key(&r.key)).collect();
    let Some(first) = footnotes.first() else { return Ok((BTreeMap::new(), 0)) };
    let line = measure(vec![separator("footnote-room", context)?], "", first.frame.width, first.frame.height, styles, context)?;
    let mut heights = BTreeMap::new();
    for reference in footnotes {
        let body = notes.bodies[&reference.key].clone();
        let measured = measure(body, "", reference.frame.width, reference.frame.height, styles, context)?;
        heights.insert(reference.run.clone(), measured.top + measured.height);
    }
    Ok((heights, line.top + line.height))
}

/// The note areas of a laid-out scene. For each page with a footnote reference, its notes are laid out above the bottom margin
/// of the page (the first page of a section takes its own margin, see `first_page_bottoms`), under a separator line.
pub(crate) fn footnote_areas(
    scene: &RenderScene,
    notes: &Notes,
    document: &FlowDocument,
    first_page_bottoms: &BTreeMap<Id, i64>,
    context: &EngineContext<'_>,
) -> DltResult<BTreeMap<usize, Area>> {
    let mut areas = BTreeMap::new();
    for (index, page) in scene.pages.iter().enumerate() {
        let placed: BTreeSet<&Id> =
            page.primitives.iter().filter_map(|p| if let Primitive::Text { node_id, .. } = p { Some(node_id) } else { None }).collect();
        let keys: Vec<&String> = notes.refs.iter().filter(|r| !r.endnote && placed.contains(&r.run)).map(|r| &r.key).collect();
        if keys.is_empty() {
            continue;
        }
        // The page id is `<section id>/page/<index within the section>`; the first page of a section is index 0.
        let (section_id, local) = page.id.split_once("/page/").unwrap_or((page.id.as_str(), "0"));
        let Some(section) = document.sections.iter().find(|s| s.id.as_str() == section_id) else { continue };
        let setup = &section.setup;
        let bottom = match (local == "0", first_page_bottoms.get(&section.id)) {
            (true, Some(first)) => *first,
            _ => setup.margin_bottom,
        };
        let width = page.size.width - setup.margin_left - setup.margin_right;
        let separator_id = format!("footnote-separator-{index}");
        let mut blocks = vec![separator(&separator_id, context)?];
        for key in keys {
            if let Some(body) = notes.bodies.get(key) {
                blocks.extend(body.iter().cloned());
            }
        }
        let measured = measure(blocks, &separator_id, width, page.size.height, &document.styles, context)?;
        let content_bottom = page.size.height - bottom;
        let origin = content_bottom - measured.height;
        let (dx, dy) = (setup.margin_left, origin - measured.top);
        let mut primitives = measured.primitives;
        for primitive in &mut primitives {
            shift(primitive, dx, dy);
        }
        primitives.push(separator_line(&separator_id, dx, measured.notes_top + dy - SEPARATOR_OFFSET));
        areas.insert(index, Area { primitives });
    }
    Ok(areas)
}

/// The laid-out size of a note area and its primitives, with the page top at 0 and the left margin at 0.
struct Measured {
    /// The top of the first line box.
    top: i64,
    /// The height from the top of the first line box to the bottom of the last one, and the space after the last paragraph.
    height: i64,
    /// The top of the first line of the notes (below the separator paragraph).
    notes_top: i64,
    primitives: Vec<Primitive>,
}

fn measure(
    blocks: Vec<FlowBlock>,
    separator_id: &str,
    width: i64,
    height: i64,
    styles: &BTreeMap<String, Style>,
    context: &EngineContext<'_>,
) -> DltResult<Measured> {
    let space_after = match blocks.last() {
        Some(FlowBlock::Paragraph(p)) => p.format.space_after,
        _ => 0,
    };
    let frame = PageSetup {
        size: Size { width, height },
        margin_left: 0,
        margin_top: 0,
        margin_right: 0,
        margin_bottom: 0,
        ..Default::default()
    };
    let document = FlowDocument { sections: vec![Section { id: "notes".into(), setup: frame, blocks }], styles: styles.clone() };
    let options = flow::LayoutOptions { word_spacing: true, ..Default::default() };
    let scene = flow::layout_flow_with_options(&document, &[], options, context)?;
    let Some(page) = scene.pages.into_iter().next() else {
        return Ok(Measured { top: 0, height: 0, notes_top: 0, primitives: Vec::new() });
    };
    // The block is measured by its line boxes, as Word measures it; a block without line boxes by nothing.
    let (top, bottom) = line_box_extent(&page.source_map).unwrap_or((0, 0));
    let notes_top = page.source_map.iter().filter(|r| r.node_id.as_str() != separator_id).map(|r| r.bounds.y).min().unwrap_or(top);
    Ok(Measured { top, height: bottom - top + space_after, notes_top, primitives: page.primitives })
}

/// Adds the note areas to the scene, and the separator line of the endnotes at the end of the document.
pub(crate) fn draw(scene: &mut RenderScene, areas: BTreeMap<usize, Area>, notes: &Notes) {
    for (index, area) in areas {
        if let Some(page) = scene.pages.get_mut(index) {
            page.primitives.extend(area.primitives);
        }
    }
    if !notes.refs.iter().any(|r| r.endnote && notes.bodies.contains_key(&r.key)) {
        return;
    }
    for page in &mut scene.pages {
        let Some(separator) = page.source_map.iter().find(|r| r.node_id.as_str() == ENDNOTE_SEPARATOR) else { continue };
        let (x, top) = (separator.bounds.x, separator.bounds.y);
        // The first endnote line below the separator (the endnotes are labelled `endnote-...`, see `load`).
        let notes_top = page
            .source_map
            .iter()
            .filter(|r| r.node_id.as_str().starts_with("endnote-") && r.node_id.as_str() != ENDNOTE_SEPARATOR && r.bounds.y >= top)
            .map(|r| r.bounds.y)
            .min()
            .unwrap_or(top);
        page.primitives.push(separator_line(ENDNOTE_SEPARATOR, x, notes_top - SEPARATOR_OFFSET));
        break;
    }
}

/// A separator line of [`SEPARATOR_LENGTH`] from `(x, y)`.
fn separator_line(node: &str, x: i64, y: i64) -> Primitive {
    Primitive::Line {
        node_id: node.into(),
        from: Point { x, y },
        to: Point { x: x + SEPARATOR_LENGTH, y },
        style: Style { stroke: "#000000".into(), stroke_width: SEPARATOR_THICKNESS, ..Style::default() },
        arrow: false,
    }
}

/// Moves a primitive by `dx` and `dy` (EMU).
fn shift(primitive: &mut Primitive, dx: i64, dy: i64) {
    match primitive {
        Primitive::Text { bounds, origin, .. } => {
            bounds.x += dx;
            bounds.y += dy;
            origin.x += dx;
            origin.y += dy;
        }
        Primitive::Line { from, to, .. } => {
            from.x += dx;
            to.x += dx;
            from.y += dy;
            to.y += dy;
        }
        Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => {
            bounds.x += dx;
            bounds.y += dy;
        }
    }
}
