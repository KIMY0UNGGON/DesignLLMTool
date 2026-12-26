//! Footnotes and endnotes of a DOCX document.
//!
//! The body shows each reference as a protected run with the note's number. A footnote is drawn at the bottom of the page its
//! reference is on, above the bottom margin, under a separator line. The body keeps the room of the note lines on each page free
//! (see [`room`] and `flow::LayoutOptions::note_lines`), so the body is laid out once. A note that does not fit on the page of its
//! reference continues on the next page with its remaining lines, under a continuation separator (`flow::NoteSlice`). An endnote is
//! drawn at the end of the document, under a separator line, as flow content. The sizes follow Word's output for a fixture with one
//! footnote and one endnote.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, FlowBlock, FlowDocument, Id, NodeClip, PageSetup, Paragraph, ParagraphFormat, Point, Primitive, RenderScene, Section, Size, Style, TextRange, TextRun};
use designllm_flow as flow;

use crate::engine;
use crate::footnote::NoteKind;
use crate::guard;
use crate::header_footer::{internal_rels, label_blocks, shift_clip, Labeler};
use crate::model::{self, Rec};
use crate::parse;
use crate::props::RunProps;
use crate::tree::{self, elements, is_w, w_attr};

/// The length of a separator line: 2 in (144 pt), as Word draws it for the fixture.
const SEPARATOR_LENGTH: i64 = 2 * 914_400;
/// The thickness of a separator line: 0.5 pt.
const SEPARATOR_THICKNESS: i64 = 6_350;
/// The distance from the bottom of the single-spaced separator line up to the middle of its rule: 5.46 pt. Word 16 draws the rule
/// at the separator line's baseline plus the depth of the document default font, less this (footnotes on a page of new notes and on
/// a continued one, whatever the note font: SEP, SEP2, 28 rules; separator line spacing and endnotes: NOTE10 `sepline`, `end`,
/// docs/office/word-layout-model.md §4.4, §4.15).
const SEPARATOR_GAP: i64 = 69_342;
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
    /// The line pitch of the document grid of the section of the reference (`grid::SectionGrid`), which its note's text takes
    /// (docs/office/word-docgrid-model.md §3.5).
    grid: Option<i64>,
    /// The `w:charSpace` of the reference section's snap-to-characters grid (`grid::SectionGrid::snap_chars`), whose cells its note's
    /// text takes (docs/office/word-snapchars-model.md §3.5).
    cells: Option<i64>,
}

/// The paragraph formats of the separator notes of a document (`parse::note_separators`): single-spaced with no space after when
/// missing.
#[derive(Clone, Debug)]
struct Separators {
    footnote: ParagraphFormat,
    continuation: ParagraphFormat,
    endnote: ParagraphFormat,
}

impl Default for Separators {
    fn default() -> Self {
        Self { footnote: separator_format(None), continuation: separator_format(None), endnote: separator_format(None) }
    }
}

/// The notes of a document: its references in document order, the blocks of each note (numbered, labelled, and derived), and the
/// lines of the note of each footnote reference, by the run that shows the reference.
pub(crate) struct Notes {
    refs: Vec<NoteRef>,
    /// The settings put the endnotes at the end of each section (`w:endnotePr/w:pos w:val="sectEnd"`, record 440) rather than
    /// at the end of the document.
    section_end: bool,
    bodies: BTreeMap<String, Vec<FlowBlock>>,
    pub(crate) lines: BTreeMap<Id, Vec<flow::LaidLine>>,
    /// The run style of the separator paragraph: the document default (no paragraph style, see `separator`).
    separator_style: Style,
    /// The paragraph formats of the footnote separator, the footnote continuation separator and the endnote separator
    /// (`parse::note_separators`).
    separators: Separators,
    /// The row properties of the tables of every note by their labelled ids (`parse::NoteBody::table_rows`). The footnote lines
    /// are laid out with them, and the body layout takes them for the endnotes it holds (Word lays out a note's table as a body
    /// table, docs/office/word-table-stories.md §3.4, §3.5).
    pub(crate) table_rows: BTreeMap<Id, flow::TableRowFlags>,
    /// The frames of the same tables (`parse::NoteBody::table_frames`), placed by the document's compatibility mode.
    pub(crate) table_insets: BTreeMap<Id, flow::TableInsets>,
    /// The mark's run style of the paragraphs without runs of every note by their labelled ids (`parse::NoteBody::mark_styles`), for
    /// the footnote lines and the endnotes in the body layout.
    pub(crate) mark_styles: BTreeMap<Id, Style>,
    /// The left indents of the paragraphs of every note and the markers of their list paragraphs with their layout, by their labelled
    /// ids (`parse::NoteBody::left_indents`, `list_markers`, `list_layouts`), for the footnote lines and the endnotes in the body layout.
    pub(crate) left_indents: BTreeMap<Id, i64>,
    pub(crate) list_markers: BTreeMap<Id, flow::ListMarker>,
    pub(crate) list_layouts: BTreeMap<Id, flow::ListLayout>,
    /// The tab stops of the paragraphs of every note by their labelled ids (`parse::NoteBody::tab_sets`).
    pub(crate) tab_sets: BTreeMap<Id, flow::TabSet>,
    /// The hidden runs and paragraph marks of every note by their labelled ids (`parse::NoteBody::hidden`).
    pub(crate) hidden: flow::HiddenText,
    /// How the paragraphs of every note break and spread their lines, by their labelled ids (`parse::NoteBody::breaks`).
    pub(crate) breaks: engine::StoryBreaks,
    /// The `DOC_CONTENT_CLIPPED` reports of the footnotes' tables (a cell of an exact row that hides its text), for the scene.
    clipped: Vec<Diagnostic>,
}

/// The separator and the notes of one page, as primitives at the bottom of the page.
pub(crate) struct Area {
    primitives: Vec<Primitive>,
    /// The cell clips of the note lines (`flow::LaidLine::clips`), moved with their primitives.
    clips: Vec<NodeClip>,
}

/// Replace text in a note by the paragraph id assigned by label_blocks (word-note-edit-model.md).
/// The note mark is one protected grapheme. Use the current save so earlier body edits survive.
pub(crate) fn replace_text(
    engine: &engine::DocxEngine, artifact: &Artifact, range: &TextRange, text: &str, context: &EngineContext<'_>,
) -> DltResult<Option<Artifact>> {
    use designllm_package::xml::{self as bx, Splice};
    let id = &range.paragraph_id;
    let Some((prefix, _)) = id.split_once('#') else { return Ok(None) };
    let Some((story, key)) = prefix.split_once('-') else { return Ok(None) };
    let Some(kind) = NoteKind::ALL.into_iter().find(|k| k.element() == story) else { return Ok(None) };
    let Some(number) = key.strip_prefix(kind.key_prefix()) else { return Ok(None) };
    if flow::tree::find_node(engine::document_of(artifact)?, id).is_some() {
        return Ok(None);
    }
    flow::validate_edit_text(text)?;
    if engine::native_of(artifact)?.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("editing note text with Track Changes on"));
    }
    let missing = || DltError::invalid(format!("no referenced note paragraph {id}"));
    let notes = load(artifact, context)?.ok_or_else(missing)?;
    if !notes.refs.iter().any(|reference| reference.key == key) {
        return Err(missing());
    }
    let blocks = notes.bodies.get(key).ok_or_else(missing)?;
    let (index, paragraph) = blocks.iter().filter_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    }).enumerate().find(|(_, p)| p.id == *id).ok_or_else(missing)?;
    let logical = flow::LogicalParagraph::new(paragraph);
    let mut spans = logical.text_spans(range.start, range.end)?;
    if spans.is_empty() {
        if let Some((run, at)) = logical.insertion_point(range.start) {
            spans.push(flow::RunPiece { run, bytes: at..at });
        }
    }
    let bytes = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&bytes)?;
    let main = crate::write::main_document_part(&package)?;
    let (name, related) = crate::footnote::part_name(&package, &main, kind)?;
    if !related { return Err(missing()); }
    let xml = package.part(&name)?;
    let tree = tree::Tree::parse(xml)?;
    let mut matches = tree.root().children().filter(|n| is_w(*n, story) && w_attr(*n, "id") == Some(number));
    let note = matches.next().ok_or_else(missing)?;
    if matches.next().is_some() || !matches!(w_attr(note, "type"), None | Some("normal")) {
        return Err(missing());
    }
    let p = note.children().filter(|n| is_w(*n, "p")).nth(index).ok_or_else(missing)?;
    let complex = || DltError::unsupported("the note paragraph must contain only direct text runs and the note mark");
    let runs: Vec<_> = elements(p).into_iter().filter(|n| !is_w(*n, "pPr")).collect();
    if runs.len() != paragraph.runs.len() || !runs.iter().all(|n| is_w(*n, "r")) {
        return Err(complex());
    }
    let mut edits = Vec::new();
    if spans.is_empty() {
        // A cleared note still has its protected number. Type after it in a new, unstyled run.
        let mark = format!("{story}Ref");
        if range.start != logical.len() || p.lookup_namespace_uri(Some("w")) != Some(tree::NS_W)
            || !runs.iter().all(|r| elements(*r).iter().all(|n| is_w(*n, "rPr") || is_w(*n, &mark)))
        {
            return Err(complex());
        }
        let run = format!("<w:r>{}</w:r>", crate::write::text_markup(text)?);
        edits.push(bx::insert_child(xml, &tree.span(p), None, &run)?);
    }
    for (i, span) in spans.into_iter().enumerate() {
        let run = runs[span.run];
        let value = &paragraph.runs[span.run].text;
        if !parse::is_plain_run(run) || parse::plain_run_text(run) != *value || run.lookup_namespace_uri(Some("w")) != Some(tree::NS_W) {
            return Err(complex());
        }
        // Splice only touched children. A neighbouring break can carry a wrapping rule (w:clear).
        let mut at = 0;
        let mut insert = if i == 0 { text } else { "" };
        for child in elements(run) {
            if is_w(child, "rPr") || is_w(child, "lastRenderedPageBreak") { continue; }
            let start = at;
            at += if is_w(child, "t") { bx::direct_text(child).len() } else { 1 };
            if span.bytes.is_empty() && span.bytes.start == start && start < value.len() {
                edits.push(bx::insert_at(tree.span(child).start, &crate::write::text_markup(insert)?));
                break;
            }
            if span.bytes.start >= at || span.bytes.end <= start { continue; }
            let mut part = value[start..at].to_owned();
            part.replace_range(span.bytes.start.saturating_sub(start)..span.bytes.end.min(at) - start, insert);
            edits.push(Splice { range: tree.span(child), replacement: crate::write::text_markup(&part)?.into_bytes() });
            insert = "";
            if span.bytes.end <= at { break; }
        }
        if span.bytes.is_empty() && span.bytes.start == value.len() {
            edits.push(bx::insert_child(xml, &tree.span(run), None, &crate::write::text_markup(insert)?)?);
        }
    }
    let updated = bx::apply_checked(xml, edits)?;
    package.set_part(&name, updated)?;
    engine.rebuild(artifact, &package.encode()?, "note text", context).map(Some)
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
    let mut table_rows = BTreeMap::new();
    let mut table_insets = BTreeMap::new();
    let mut mark_styles = BTreeMap::new();
    let mut left_indents = BTreeMap::new();
    let mut list_markers = BTreeMap::new();
    let mut list_layouts = BTreeMap::new();
    let mut tab_sets = BTreeMap::new();
    let mut hidden = flow::HiddenText::default();
    let mut breaks = engine::StoryBreaks::default();
    // The notes `insert_footnote` and `insert_endnote` made are read from the XML the save writes for them, with the note styles
    // it adds.
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let new_notes: Vec<(NoteKind, Vec<(Id, String)>)> =
        NoteKind::ALL.into_iter().map(|kind| (kind, crate::footnote::new_notes(document, &records, kind))).filter(|(_, notes)| !notes.is_empty()).collect();
    let new_keys: BTreeMap<&str, &str> = refs.iter().map(|r| (r.run.as_str(), r.key.as_str())).collect();
    let kinds: Vec<NoteKind> = new_notes.iter().map(|(kind, _)| *kind).collect();
    let note_styles = if kinds.is_empty() { original.styles.clone() } else { crate::footnote::with_note_styles(&original.styles, &kinds)? };
    let mut sources: Vec<(Vec<u8>, &str)> = Vec::new();
    let (footnotes, _) = crate::footnote::part_name(&package, &original.doc_part, NoteKind::Footnote)?;
    let (endnotes, _) = crate::footnote::part_name(&package, &original.doc_part, NoteKind::Endnote)?;
    for (part, label) in [(&footnotes, "footnote"), (&endnotes, "endnote")] {
        if let Ok(bytes) = package.part(part) {
            sources.push((bytes.to_vec(), label));
        }
    }
    for (kind, notes) in &new_notes {
        let added: Vec<(i64, &str)> = notes
            .iter()
            .filter_map(|(run, text)| Some((new_keys.get(run.as_str())?.strip_prefix(kind.key_prefix())?.parse::<i64>().ok()?, text.as_str())))
            .collect();
        if !added.is_empty() {
            sources.push((crate::footnote::bare_part(*kind, &added, &crate::footnote::note_styles(&original.styles, *kind))?, kind.element()));
        }
    }
    for (bytes, label) in &sources {
        let label = *label;
        for note in parse::parse_note_part(bytes, &note_styles, &rels, &read, &numbers)? {
            let mut blocks = note.blocks;
            let mut labeler = Labeler { prefix: format!("{label}-{}", note.key), next: 0, renamed: BTreeMap::new() };
            label_blocks(&mut blocks, &mut labeler);
            table_rows.extend(labeler.rename(&note.table_rows));
            table_insets.extend(crate::table_rows::insets(&labeler.rename(&note.table_frames), original.legacy_tables));
            let marks = labeler.rename(&note.mark_styles);
            let note_hidden = labeler.rename_hidden(&note.hidden);
            crate::pitch::derive_blocks_with(&mut blocks, context.renderer, &marks, &note_hidden.runs)?;
            hidden.runs.extend(note_hidden.runs);
            hidden.marks.extend(note_hidden.marks);
            mark_styles.extend(marks);
            left_indents.extend(labeler.rename(&note.left_indents));
            list_markers.extend(labeler.rename(&note.list_markers));
            list_layouts.extend(labeler.rename(&note.list_layouts));
            tab_sets.extend(labeler.rename(&note.tab_sets));
            breaks.extend(&labeler.rename_breaks(&note.breaks));
            bodies.insert(note.key, blocks);
        }
    }
    let read_separators = |part: &str, kind: &str| match package.part(part) {
        Ok(bytes) => parse::note_separators(bytes, kind, &original.styles),
        Err(_) => Ok((None, None)),
    };
    let (footnote, continuation) = read_separators(&footnotes, "footnote")?;
    let (endnote, _) = read_separators(&endnotes, "endnote")?;
    let separators = Separators { footnote: separator_format(footnote), continuation: separator_format(continuation), endnote: separator_format(endnote) };
    let slot_bodies = footnote_slots(&refs, &bodies, &mut mark_styles);
    let mut lines = BTreeMap::new();
    let mut clipped: Vec<Diagnostic> = Vec::new();
    let in_tables = crate::grid::grid_in_tables(artifact, context)?;
    let options = flow::LayoutOptions {
        table_rows: Some(&table_rows),
        table_insets: Some(&table_insets),
        mark_styles: Some(&mark_styles),
        left_indents: Some(&left_indents),
        list_markers: Some(&list_markers),
        list_layouts: Some(&list_layouts),
        tab_sets: Some(&tab_sets),
        default_tab_stop: original.default_tab_stop,
        justify_squeeze: !original.legacy_tables,
        distributed: Some(&breaks.distributed),
        word_breaks: Some(&breaks.paragraphs),
        east_asian_langs: Some(&breaks.langs),
        hidden: Some(&hidden),
        ..Default::default()
    };
    for reference in refs.iter().filter(|r| !r.endnote) {
        let Some(body) = slot_bodies.get(&reference.run) else { continue };
        // The note's text takes the grid of its reference's section, but for the paragraphs whose style turns `w:snapToGrid` off.
        let line_grid = note_line_grid(body, reference.grid, in_tables, &original.styles);
        let char_cells = note_char_cells(body, reference.cells, &original);
        let options = flow::LayoutOptions { line_grid: Some(&line_grid), char_cells: Some(&char_cells), ..options };
        let (laid, diagnostics) = flow::lines_and_diagnostics_of(body, reference.frame.width, &options, context)?;
        for d in diagnostics.into_iter().filter(|d| d.code == flow::DOC_CONTENT_CLIPPED) {
            if !clipped.iter().any(|c| c.node_id == d.node_id) {
                clipped.push(d);
            }
        }
        lines.insert(reference.run.clone(), laid);
    }
    let mut separator_style = original.styles.run_style(None, None, &RunProps::default());
    separator_style.east_asia_family = None;
    let section_end = endnotes_at_section_end(&package, &original.doc_part)?;
    Ok(Some(Notes { refs, section_end, bodies, lines, separator_style, separators, table_rows, table_insets, mark_styles, left_indents, list_markers, list_layouts, tab_sets, hidden, breaks, clipped }))
}

/// The note blocks each footnote reference run carries, as Word 16 lays out footnotes with custom marks (`w:customMarkFollows`,
/// word-story-props-model.md §2.5): a numbered note's slot is its number, a custom mark note's the number the next numbered note
/// gets. The notes of a slot are one footnote, the higher note id first, carried by the slot's numbered reference (or its first);
/// the other references of the slot carry none. Each note merged into another leaves an empty paragraph at the end of the footnote
/// story: they close the last slot, with the format and the mark font of its last paragraph (in `mark_styles`).
fn footnote_slots(refs: &[NoteRef], bodies: &BTreeMap<String, Vec<FlowBlock>>, mark_styles: &mut BTreeMap<Id, Style>) -> BTreeMap<Id, Vec<FlowBlock>> {
    let id_of = |r: &NoteRef| r.key[1..].parse::<i64>().unwrap_or(0);
    let mut slots: Vec<(u32, Vec<&NoteRef>)> = Vec::new();
    let mut numbered = 0u32;
    for reference in refs.iter().filter(|r| !r.endnote) {
        // `parse` shows a custom mark reference as a word joiner and does not number it.
        let custom = reference.number == "\u{2060}";
        let slot = if custom { numbered + 1 } else { numbered += 1; numbered };
        match slots.iter_mut().find(|(s, _)| *s == slot) {
            Some((_, members)) => members.push(reference),
            None => slots.push((slot, vec![reference])),
        }
    }
    slots.sort_by_key(|(slot, _)| *slot);
    let blanks: usize = slots.iter().map(|(_, members)| members.len() - 1).sum();
    let mut out = BTreeMap::new();
    let last = slots.len().saturating_sub(1);
    for (k, (_, members)) in slots.iter().enumerate() {
        let carrier = members.iter().find(|r| r.number != "\u{2060}").unwrap_or(&members[0]);
        let mut ordered = members.clone();
        ordered.sort_by_key(|r| std::cmp::Reverse(id_of(r)));
        let mut blocks: Vec<FlowBlock> = ordered.iter().filter_map(|r| bodies.get(&r.key)).flatten().cloned().collect();
        if k == last && blanks > 0 {
            if let Some(FlowBlock::Paragraph(end)) = blocks.last().cloned() {
                let mark = mark_styles.get(&end.id).cloned().or_else(|| end.runs.last().map(|run| run.style.clone()));
                for n in 0..blanks {
                    let id = format!("{}-merged-{n}", end.id);
                    if let Some(mark) = &mark {
                        mark_styles.insert(id.clone(), mark.clone());
                    }
                    blocks.push(FlowBlock::Paragraph(Paragraph { id, runs: Vec::new(), ..end.clone() }));
                }
            }
        }
        out.insert(carrier.run.clone(), blocks);
    }
    out
}

/// The cells each paragraph of a note's `blocks` takes (`flow::LayoutOptions::char_cells`) in a snap-to-characters grid of `space`
/// (`w:charSpace` in EMU): the Normal style's font size and `space`, fitting the width in compatibility mode 15.
fn note_char_cells(blocks: &[FlowBlock], space: Option<i64>, original: &engine::Original) -> BTreeMap<Id, flow::CharCells> {
    let Some(space) = space else { return BTreeMap::new() };
    let normal = original.styles.run_style(original.styles.default_paragraph_style(), None, &RunProps::default()).font_size;
    let cells = flow::CharCells { base: normal + space, fit: !original.legacy_tables, loose: BTreeSet::new() };
    let document = FlowDocument { sections: vec![Section { id: String::new(), setup: PageSetup::default(), blocks: blocks.to_vec() }], styles: BTreeMap::new() };
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(&document, |p| {
        out.insert(p.id.clone(), cells.clone());
    });
    out
}

/// The line pitch each paragraph of a note's `blocks` takes (`flow::LayoutOptions::line_grid`): the grid `pitch` of its reference's
/// section, for the paragraphs whose style chain leaves `w:snapToGrid` on (a note paragraph's own `w:snapToGrid` is not read), in
/// table cells only when `in_tables`.
fn note_line_grid(blocks: &[FlowBlock], pitch: Option<i64>, in_tables: bool, styles: &crate::styles::StyleTable) -> BTreeMap<Id, i64> {
    let Some(pitch) = pitch else { return BTreeMap::new() };
    let document = FlowDocument { sections: vec![Section { id: String::new(), setup: PageSetup::default(), blocks: blocks.to_vec() }], styles: BTreeMap::new() };
    let mut snapping = BTreeSet::new();
    flow::tree::for_each_paragraph(&document, |p| {
        if styles.para_snap_to_grid(p.style_ref.as_deref(), &crate::props::ParaProps::default()) {
            snapping.insert(p.id.clone());
        }
    });
    let grid = crate::grid::SectionGrid { line_pitch: Some(pitch), char_space: None, snap_chars: None };
    crate::grid::line_grid_paragraphs(&document, &[grid], in_tables, &snapping)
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
    let grids = crate::grid::section_grids(artifact, context)?;
    // The notes `insert_footnote` and `insert_endnote` made take the ids the save gives them (`footnote::plan`).
    let note_ids = crate::footnote::plan(&package, &original.doc_part, document, &records)?.ids;
    let mut out = Vec::new();
    for (index, section) in document.sections.iter().enumerate() {
        let grid = grids.get(index).and_then(|grid| grid.line_pitch);
        let cells = grids.get(index).and_then(|grid| grid.snap_chars);
        // The paragraphs of a section are visited with the section alone: its notes are laid out at its text width.
        let setup = &section.setup;
        let frame = Size { width: setup.size.width - setup.margin_left - setup.margin_right, height: setup.size.height };
        let alone = FlowDocument { sections: vec![section.clone()], styles: document.styles.clone() };
        flow::tree::for_each_paragraph(&alone, |p| {
            let kids = match records.get(&p.id) {
                rec @ Some(Rec::Paragraph { .. }) => crate::model::element_path(rec).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default(),
                _ => Vec::new(),
            };
            for run in p.runs.iter().filter(|r| r.protected) {
                if let Some((kind, id)) = note_ids.get(&run.id) {
                    let key = format!("{}{id}", kind.key_prefix());
                    out.push(NoteRef { run: run.id.clone(), key, endnote: *kind == NoteKind::Endnote, number: run.text.clone(), frame: frame.clone(), grid, cells });
                    continue;
                }
                let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
                let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id) else { continue };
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
                out.push(NoteRef { run: run.id.clone(), key, endnote, number: run.text.clone(), frame: frame.clone(), grid, cells });
            }
        });
    }
    Ok(out)
}

/// The format of a separator note's paragraph: single spacing with no space after when the note is missing (`parse::note_separators`).
fn separator_format(found: Option<ParagraphFormat>) -> ParagraphFormat {
    found.unwrap_or(ParagraphFormat { space_after: 0, line_spacing_percent: Some(100), ..Default::default() })
}

/// The separator paragraph of a note area: one line of `text` (empty for the drawn separator) in the line spacing of `format`, with
/// the space after `after`. The paragraph has no style, so `style` (the document default run style) sets its line height: a Korean
/// document's Malgun Gothic line is taller than a Times New Roman one.
fn separator(id: &str, style: &Style, format: &ParagraphFormat, after: i64, text: &str, context: &EngineContext<'_>) -> DltResult<FlowBlock> {
    let format = ParagraphFormat {
        space_after: after,
        line_spacing: format.line_spacing,
        line_spacing_percent: format.line_spacing_percent,
        line_rule: format.line_rule,
        ..Default::default()
    };
    let mut blocks = vec![FlowBlock::Paragraph(Paragraph {
        id: id.into(),
        runs: vec![TextRun { id: format!("{id}/run"), text: text.into(), style: style.clone(), protected: false }],
        style_ref: None,
        format,
    })];
    crate::pitch::derive_blocks(&mut blocks, context.renderer, &BTreeMap::new())?;
    Ok(blocks.remove(0))
}

/// Whether the settings part of the document part `doc_part` puts the endnotes at the end of each section: its
/// `w:endnotePr/w:pos` is `sectEnd` (Word 16, record 440, docs/office/word-endnote-section-end.md).
pub(crate) fn endnotes_at_section_end(package: &designllm_package::Package, doc_part: &str) -> DltResult<bool> {
    let rels = crate::write::read_rels(package, doc_part)?;
    let settings = crate::write::related_part(&rels, doc_part, engine::REL_SETTINGS).unwrap_or_else(|| "word/settings.xml".to_string());
    let Ok(bytes) = package.part(&settings) else { return Ok(false) };
    let tree = crate::tree::Tree::parse(bytes)?;
    let at_end = tree.root().children().filter(|n| is_w(*n, "endnotePr")).flat_map(|n| n.children()).any(|n| is_w(n, "pos") && w_attr(n, "val") == Some("sectEnd"));
    Ok(at_end)
}

/// The id of the endnote separator paragraph of the `n`th group of endnotes (0 for the first, the only one at the end of
/// the document).
fn endnote_separator_id(n: usize) -> String {
    if n == 0 {
        ENDNOTE_SEPARATOR.to_string()
    } else {
        format!("{ENDNOTE_SEPARATOR}-{n}")
    }
}

/// Whether `id` is the id of an endnote separator paragraph ([`endnote_separator_id`]).
pub(crate) fn is_endnote_separator(id: &str) -> bool {
    id.strip_prefix(ENDNOTE_SEPARATOR).is_some_and(|rest| rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| n.parse::<usize>().is_ok()))
}

/// The ids of the runs of `blocks`, at any depth.
fn run_ids(blocks: &[FlowBlock], out: &mut BTreeSet<Id>) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => out.extend(p.runs.iter().map(|r| r.id.clone())),
            FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| run_ids(&cell.blocks, out)),
            _ => {}
        }
    }
}

/// Adds the endnotes as flow content: the separator paragraph, then each endnote in the order of its reference, at the end of
/// the last section; with the settings' `sectEnd`, at the end of each section holding references (record 440).
pub(crate) fn add_endnotes(document: &mut FlowDocument, notes: &Notes, context: &EngineContext<'_>) -> DltResult<()> {
    let endnotes: Vec<&NoteRef> = notes.refs.iter().filter(|r| r.endnote && notes.bodies.contains_key(&r.key)).collect();
    if endnotes.is_empty() || document.sections.is_empty() {
        return Ok(());
    }
    let last = document.sections.len() - 1;
    let mut groups: Vec<Vec<&NoteRef>> = vec![Vec::new(); document.sections.len()];
    if notes.section_end {
        let sections: Vec<BTreeSet<Id>> = document
            .sections
            .iter()
            .map(|section| {
                let mut ids = BTreeSet::new();
                run_ids(&section.blocks, &mut ids);
                ids
            })
            .collect();
        for reference in endnotes {
            let at = sections.iter().position(|ids| ids.contains(&reference.run)).unwrap_or(last);
            groups[at].push(reference);
        }
    } else {
        groups[last] = endnotes;
    }
    let format = &notes.separators.endnote;
    let mut n = 0;
    for (section, group) in document.sections.iter_mut().zip(groups) {
        if group.is_empty() {
            continue;
        }
        section.blocks.push(separator(&endnote_separator_id(n), &notes.separator_style, format, format.space_after, "", context)?);
        n += 1;
        for reference in group {
            section.blocks.extend(notes.bodies[&reference.key].iter().cloned());
        }
    }
    Ok(())
}

/// The line height of the footnote separator paragraph in `format` and the middle of its rule below the line's top (see
/// `separator_metrics`), or `None` when no footnote is referenced.
fn footnote_separator(notes: &Notes, format: &ParagraphFormat, context: &EngineContext<'_>) -> DltResult<Option<(i64, i64)>> {
    let Some(first) = notes.refs.iter().find(|r| !r.endnote) else { return Ok(None) };
    separator_metrics(&notes.separator_style, format, first.frame.width, context).map(Some)
}

/// The line height of a separator paragraph with the run style `style` and the line spacing of `format`, in a text `width`, and the
/// middle of its rule below the line's top: the line's baseline (exact: 0.8 of the line, multiple: the single line's, at least: the
/// line less the depth) plus the depth of the style's single line, less [`SEPARATOR_GAP`] (Word 16, §4.15).
fn separator_metrics(style: &Style, format: &ParagraphFormat, width: i64, context: &EngineContext<'_>) -> DltResult<(i64, i64)> {
    let lay_out = |format: &ParagraphFormat, text: &str| -> DltResult<Vec<flow::LaidLine>> {
        flow::lines_of(&[separator("footnote-room", style, format, 0, text, context)?], width, &flow::LayoutOptions::default(), context)
    };
    let baseline = |lines: &[flow::LaidLine]| {
        let line = lines.first();
        line.and_then(|line| line.primitives.iter().find_map(|p| match p { Primitive::Text { origin, .. } => Some(origin.y - line.top), _ => None }))
    };
    let height = extent(&lay_out(format, "")?);
    let single = lay_out(&separator_format(None), "x")?;
    let (Some(at), Some(single_at)) = (baseline(&lay_out(format, "x")?), baseline(&single)) else { return Ok((height, height - SEPARATOR_GAP)) };
    let depth = extent(&single) - single_at;
    Ok((height, at + depth - SEPARATOR_GAP))
}

/// The height the separator above the notes of a page takes: its line (see `separator_metrics`) and the space after of the separator
/// paragraph. The space after of the page's last body paragraph is kept above it by the layout (`Layouter::note_tail`, Word 16,
/// bug record 221). The notes of a page are laid out below it (see `footnote_areas`).
pub(crate) fn separator_height(notes: &Notes, context: &EngineContext<'_>) -> DltResult<i64> {
    separator_room(notes, &notes.separators.footnote, context)
}

/// The height the continuation separator takes above a page whose first note continues from the previous page: its line and the
/// space after of the continuation separator paragraph. Word 16 leaves the same room as above new notes for the same paragraph (NOTE2,
/// SEP, SEP2: the body ends 13.1 to 13.8 pt above the first note line in a Times New Roman 12 pt document, whose line is 13.8 pt;
/// docs/office/word-layout-model.md §4.4).
pub(crate) fn continuation_height(notes: &Notes, context: &EngineContext<'_>) -> DltResult<i64> {
    separator_room(notes, &notes.separators.continuation, context)
}

/// The separator line in `format` and its space after, or 0 when no footnote is referenced.
fn separator_room(notes: &Notes, format: &ParagraphFormat, context: &EngineContext<'_>) -> DltResult<i64> {
    Ok(footnote_separator(notes, format, context)?.map_or(0, |(line, _)| line + format.space_after))
}

/// The lines `slice` shows of the note of its reference (see `flow::NoteSlice`), or `None` for a note without lines.
fn note_lines<'a>(notes: &'a Notes, slice: &flow::NoteSlice) -> Option<&'a [flow::LaidLine]> {
    notes.lines.get(&slice.run)?.get(slice.first..slice.end)
}

/// The height of lines from the top of the first one to the bottom of the lowest line box among them (see `flow::LaidLine`).
fn extent(lines: &[flow::LaidLine]) -> i64 {
    match (lines.first(), lines.iter().map(|line| line.box_bottom).max()) {
        (Some(head), Some(bottom)) => bottom - head.top,
        _ => 0,
    }
}

/// The note areas of a laid-out scene: for each page with note lines (`slices`, see `flow::layout_flow_with_notes`), its lines under a
/// separator line, above the bottom margin of the page (the first page of a section takes its own margin, see `first_page_bottoms`).
/// A note continued from the previous page starts its part of the area with its remaining lines.
pub(crate) fn footnote_areas(
    scene: &RenderScene,
    slices: &[Vec<flow::NoteSlice>],
    notes: &Notes,
    (separator_height, continuation_height): (i64, i64),
    document: &FlowDocument,
    first_page_bottoms: &BTreeMap<Id, i64>,
    context: &EngineContext<'_>,
) -> DltResult<BTreeMap<usize, Area>> {
    let rule_of = |format: &ParagraphFormat| -> DltResult<i64> { Ok(footnote_separator(notes, format, context)?.map_or(0, |(_, rule)| rule)) };
    let rules = (rule_of(&notes.separators.footnote)?, rule_of(&notes.separators.continuation)?);
    let mut areas = BTreeMap::new();
    for (index, page) in scene.pages.iter().enumerate() {
        let Some(on_page) = slices.get(index).filter(|s| !s.is_empty()) else { continue };
        let continued = on_page.first().is_some_and(|slice| slice.continued);
        let (separator_height, rule) = if continued { (continuation_height, rules.1) } else { (separator_height, rules.0) };
        // The page id is `<section id>/page/<index within the section>`; the first page of a section is index 0.
        let (section_id, local) = page.id.split_once("/page/").unwrap_or((page.id.as_str(), "0"));
        let Some(section) = document.sections.iter().find(|s| s.id.as_str() == section_id) else { continue };
        let setup = &section.setup;
        let bottom = match (local == "0", first_page_bottoms.get(&section.id)) {
            (true, Some(first)) => *first,
            _ => setup.margin_bottom,
        };
        let parts: Vec<&[flow::LaidLine]> = on_page.iter().filter_map(|slice| note_lines(notes, slice)).filter(|lines| !lines.is_empty()).collect();
        let height = separator_height + parts.iter().map(|lines| extent(lines)).sum::<i64>();
        let origin = page.size.height - bottom - height;
        let dx = setup.margin_left;
        // The separator rule lies `rule` below the top of the separator line (`separator_metrics`), moved by the leading of the first
        // note line's glyphs as Word 16 moves it (SEP, SEP2).
        let leading = parts.first().and_then(|lines| lines.first()).map_or(0, |line| line.box_top - line.top);
        let mut primitives = Vec::new();
        let mut clips = Vec::new();
        let mut y = origin + separator_height;
        for lines in parts {
            let Some(head) = lines.first() else { continue };
            for line in lines {
                let dy = y + line.top - head.top;
                for mut primitive in line.primitives.iter().cloned() {
                    shift(&mut primitive, dx, dy);
                    primitives.push(primitive);
                }
                clips.extend(line.clips.iter().map(|clip| shift_clip(clip, dx, dy)));
            }
            y += extent(lines);
        }
        primitives.push(separator_line(&format!("footnote-separator-{index}"), dx, origin + rule + leading));
        areas.insert(index, Area { primitives, clips });
    }
    Ok(areas)
}

/// Adds the note areas to the scene, and the separator rule of the endnotes at the end of the document: below the top of the endnote
/// separator paragraph's line as a footnote separator's rule (`separator_metrics`; NOTE10 `end`, §4.15).
pub(crate) fn draw(scene: &mut RenderScene, areas: BTreeMap<usize, Area>, notes: &Notes, context: &EngineContext<'_>) -> DltResult<()> {
    for (index, area) in areas {
        if let Some(page) = scene.pages.get_mut(index) {
            page.primitives.extend(area.primitives);
            page.node_clips.extend(area.clips);
        }
    }
    scene.diagnostics.extend(notes.clipped.iter().cloned());
    let Some(endnote) = notes.refs.iter().find(|r| r.endnote && notes.bodies.contains_key(&r.key)) else { return Ok(()) };
    let (_, rule) = separator_metrics(&notes.separator_style, &notes.separators.endnote, endnote.frame.width, context)?;
    // Each group of endnotes (one, or one per section with `sectEnd`) has its separator paragraph, whose first line takes the rule.
    let mut drawn = BTreeSet::new();
    for page in &mut scene.pages {
        let separators: Vec<(String, i64, i64)> = page
            .source_map
            .iter()
            .filter(|r| is_endnote_separator(r.node_id.as_str()) && !drawn.contains(r.node_id.as_str()))
            .map(|r| (r.node_id.to_string(), r.bounds.x, r.bounds.y))
            .collect();
        for (id, x, y) in separators {
            if drawn.insert(id.clone()) {
                page.primitives.push(separator_line(&id, x, y + rule));
            }
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line_metrics::WordLines;
    use crate::word_axes::Assets;
    use designllm_contracts::{RenderProvider, EMU_PER_PT};
    use designllm_render::{mul_div_round, Renderer};
    use std::path::PathBuf;

    #[test]
    fn replace_text_in_existing_notes_keeps_the_marks_and_other_parts() {
        use crate::paragraph_split_tests::Doc;
        use designllm_contracts::Operation;
        use designllm_package::Package;
        let mut doc = Doc::open("<w:p><w:r><w:t>ABCD</w:t></w:r></w:p>", false);
        let paragraph_id = doc.paragraphs()[0].id.clone();
        doc.apply(vec![Operation::InsertEndnote { paragraph_id: paragraph_id.clone(), offset: 3, text: "original end".into() }]).unwrap();
        doc.apply(vec![Operation::InsertFootnote { paragraph_id, offset: 1, text: "original foot".into() }]).unwrap();
        let mut input = Package::open(&doc.save_bytes()).unwrap();
        let foot = "word/footnotes.xml";
        let xml = String::from_utf8(input.part(foot).unwrap().to_vec()).unwrap();
        input.set_part(foot, xml.replace("original foot", r#"orig</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>inal foot</w:t><w:br w:clear="all"/><w:t>tail"#).into_bytes()).unwrap();
        let mut cases = vec![("edited", input.encode().unwrap())];
        let folder = std::env::var_os("DLT_NOTE_EDIT_DIR").map(PathBuf::from);
        if let Some(path) = &folder {
            cases.push(("edited_word", std::fs::read(path.join("notes.docx")).unwrap()));
        }
        let replace = |id: &str, start, end, text: &str| Operation::ReplaceText {
            range: TextRange { paragraph_id: id.to_string(), start, end }, text: text.into(),
        };
        for (case, bytes) in cases {
            let mut doc = Doc::from_bytes(&bytes);
            let before = Package::open(&doc.save_bytes()).unwrap();
            for (id, part, mark) in [("footnote-f1#1", foot, "footnoteRef"), ("endnote-e1#1", "word/endnotes.xml", "endnoteRef")] {
                assert!(doc.apply(vec![replace(id, 0, 1, "lost")]).is_err());
                assert!(doc.apply(vec![replace(id, 2, 99, "past")]).is_err());
                doc.apply(vec![replace(id, 2, 10, "바꿈 &")]).unwrap();
                doc.apply(vec![replace(id, 4, 4, "!")]).unwrap();
                let saved = doc.save_bytes();
                let package = Package::open(&saved).unwrap();
                let xml = std::str::from_utf8(package.part(part).unwrap()).unwrap();
                assert!(xml.contains("바꿈! &amp;") && xml.contains(mark), "{xml}");
                assert_eq!(before.part("word/document.xml").unwrap(), package.part("word/document.xml").unwrap());
                if part == foot {
                    assert_eq!(before.part("word/endnotes.xml").unwrap(), package.part("word/endnotes.xml").unwrap());
                    if case == "edited" {
                        assert!(xml.contains("<w:b/>"));
                        assert!(xml.contains(r#"<w:br w:clear="all"/><w:t>tail</w:t>"#));
                    }
                }
                doc = Doc::from_bytes(&saved);
            }
            assert!(doc.apply(vec![replace("footnote-f0#1", 0, 0, "separator")]).is_err());
            let scene = doc.scene();
            let shown: String = scene.pages.iter().flat_map(|p| &p.primitives).filter_map(|p| match p {
                Primitive::Text { text, .. } => Some(text.as_str()),
                _ => None,
            }).collect();
            assert_eq!(shown.matches("바꿈!").count(), 2, "{shown}");
            if let Some(path) = &folder { std::fs::write(path.join(format!("{case}.docx")), doc.save_bytes()).unwrap(); }
        }
    }

    #[test]
    fn a_relocated_footnote_can_be_cleared_and_retyped_without_touching_the_mark() {
        use crate::paragraph_split_tests::Doc;
        use designllm_contracts::Operation;
        use designllm_package::Package;
        let mut doc = Doc::open("<w:p><w:r><w:t>A</w:t></w:r></w:p>", false);
        let paragraph_id = doc.paragraphs()[0].id.clone();
        doc.apply(vec![Operation::InsertFootnote { paragraph_id, offset: 1, text: "abc".into() }]).unwrap();
        let mut package = Package::open(&doc.save_bytes()).unwrap();
        for name in ["word/_rels/document.xml.rels", "[Content_Types].xml"] {
            let xml = std::str::from_utf8(package.part(name).unwrap()).unwrap().replace("footnotes.xml", "mynotes.xml");
            package.set_part(name, xml.into_bytes()).unwrap();
        }
        let name = "word/mynotes.xml";
        package.set_part(name, package.part("word/footnotes.xml").unwrap().to_vec()).unwrap();
        package.remove_part("word/footnotes.xml").unwrap();
        let mut doc = Doc::from_bytes(&package.encode().unwrap());
        let edit = |end, text: &str| Operation::ReplaceText {
            range: TextRange { paragraph_id: "footnote-f1#1".into(), start: 1, end }, text: text.into(),
        };
        doc.apply(vec![edit(5, "")]).unwrap();
        doc.apply(vec![edit(1, " again")]).unwrap();
        let saved = doc.save_bytes();
        let package = Package::open(&saved).unwrap();
        let xml = std::str::from_utf8(package.part(name).unwrap()).unwrap();
        assert!(xml.contains("footnoteRef") && xml.contains(" again") && !xml.contains("abc"));
        if let Some(path) = std::env::var_os("DLT_NOTE_EDIT_DIR") {
            std::fs::write(PathBuf::from(path).join("relocated.docx"), saved).unwrap();
        }
        doc.apply(vec![Operation::SetTrackChanges { on: true }]).unwrap();
        assert!(doc.apply(vec![edit(1, "tracked")]).is_err());
    }

    const TEXT_WIDTH: i64 = 5_000_000 * 100;

    fn renderer() -> Renderer {
        Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap()
    }

    fn style_of(font: &str) -> Style {
        Style { font_family: font.into(), font_size: 12 * EMU_PER_PT, ..Style::default() }
    }

    /// Notes with one footnote reference (so the notes have a separator).
    fn notes_with(separator_style: Style) -> Notes {
        let refs = vec![NoteRef { run: "run-1".into(), key: "f1".into(), endnote: false, number: "1".into(), frame: Size { width: TEXT_WIDTH, height: 0 }, grid: None, cells: None }];
        Notes { refs, section_end: false, bodies: BTreeMap::new(), lines: BTreeMap::new(), separator_style, separators: Separators::default(), table_rows: BTreeMap::new(), table_insets: BTreeMap::new(), mark_styles: BTreeMap::new(), left_indents: BTreeMap::new(), list_markers: BTreeMap::new(), list_layouts: BTreeMap::new(), tab_sets: BTreeMap::new(), hidden: flow::HiddenText::default(), breaks: engine::StoryBreaks::default(), clipped: Vec::new() }
    }

    #[test]
    fn the_separator_line_is_the_line_of_the_document_default_font() {
        let renderer = renderer();
        let word = WordLines(&renderer);
        let assets = Assets::default();
        let context = EngineContext { assets: &assets, renderer: &word };
        let single = separator_format(None);
        let malgun = separator_metrics(&style_of("Pretendard"), &single, TEXT_WIDTH, &context).unwrap().0;
        let roman = separator_metrics(&style_of("Times New Roman"), &single, TEXT_WIDTH, &context).unwrap().0;
        // A Korean font's lines (here the bundled Pretendard, 1949 + 494 units of 2048) take 1.3 times its Windows height, as Word
        // lays them out (line_metrics); the Times New Roman line (missing here, drawn in Pretendard) is the renderer's.
        assert_eq!(malgun, mul_div_round(12 * EMU_PER_PT, 3176, 2048));
        assert_eq!(roman, renderer.shape_text("", &style_of("Times New Roman")).unwrap().size.height);
        assert!(roman < malgun, "a Latin document's separator is shorter than a Korean one");
    }

    #[test]
    fn the_separator_paragraph_has_no_space_after() {
        let renderer = renderer();
        let word = WordLines(&renderer);
        let block = separator("footnote-room", &style_of("Malgun Gothic"), &separator_format(None), 0, "", &EngineContext { assets: &Assets::default(), renderer: &word }).unwrap();
        let FlowBlock::Paragraph(p) = block else { panic!("the separator is a paragraph") };
        assert_eq!(p.format.space_after, 0, "footnotes.xml gives the separator w:after=0");
        assert_eq!(p.runs.len(), 1, "the separator line takes the document default run style");
    }

    #[test]
    fn the_separator_height_is_the_line_alone_and_the_body_space_after_comes_from_the_layout() {
        // Word 16 (measured, bug records 187 and 221): the space above the notes is the separator line, below the space after of the
        // page's last body paragraph. The line is counted here; the space after by the layout.
        let renderer = renderer();
        let word = WordLines(&renderer);
        let assets = Assets::default();
        let context = EngineContext { assets: &assets, renderer: &word };
        let line = separator_metrics(&style_of("Malgun Gothic"), &separator_format(None), TEXT_WIDTH, &context).unwrap().0;

        let notes = notes_with(style_of("Malgun Gothic"));
        assert_eq!(separator_height(&notes, &context).unwrap(), line, "no space after of the body is added to the line");
        assert_eq!(continuation_height(&notes, &context).unwrap(), line, "a continued page takes the same line (word-layout-model.md §4.4)");

        let after = |space_after: i64| ParagraphFormat { space_after, ..separator_format(None) };
        let separators = Separators { footnote: after(76_200), continuation: after(50_800), endnote: after(0) };
        let spaced = Notes { separators: separators.clone(), ..notes_with(style_of("Malgun Gothic")) };
        assert_eq!(separator_height(&spaced, &context).unwrap(), line + 76_200, "the separator paragraph's space after is added");
        assert_eq!(continuation_height(&spaced, &context).unwrap(), line + 50_800, "and the continuation separator's");

        let no_note = Notes { refs: Vec::new(), separators, ..notes_with(style_of("Malgun Gothic")) };
        assert_eq!(separator_height(&no_note, &context).unwrap(), 0, "a document without a footnote reserves no separator");
        assert_eq!(continuation_height(&no_note, &context).unwrap(), 0, "nor a continuation separator");
    }

    #[test]
    fn the_separator_space_after_is_read_through_the_paragraph_style() {
        let styles = crate::styles::StyleTable::parse(Some(
            br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:styleId="Sep"><w:pPr><w:spacing w:after="240"/></w:pPr></w:style></w:styles>"#,
        ))
        .unwrap();
        let part = br#"<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="120"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:pStyle w:val="Sep"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:pPr><w:spacing w:after="480"/></w:pPr></w:p></w:footnote></w:footnotes>"#;
        let (separator, continuation) = crate::parse::note_separators(part, "footnote", &styles).unwrap();
        assert_eq!((separator.map(|f| f.space_after), continuation.map(|f| f.space_after)), (Some(76_200), Some(152_400)), "6 pt direct, 12 pt from the style");
        let empty = br#"<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let (separator, continuation) = crate::parse::note_separators(empty, "footnote", &styles).unwrap();
        assert!(separator.is_none() && continuation.is_none(), "no separator notes");
        assert_eq!(separator_format(None).space_after, 0, "a missing separator has no space after");
    }
}
