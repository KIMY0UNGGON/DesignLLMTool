//! `word/document.xml` to the shared flow model, with native records for every node.
//!
//! Classification is conservative. A run is editable only when it holds plain text, tabs, and line
//! breaks. Anything else becomes a protected inline atom whose XML bytes are kept, and a block the
//! engine cannot model becomes an opaque block. Nothing is dropped silently.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    new_id, sha256, AssetRef, CellPadding, Columns, Diagnostic, DltResult, FlowBlock, FlowDocument, Id, NodeKind, PageSetup, Paragraph,
    ParagraphFormat, ParagraphList, Rect, Section, SectionBreak, Size, Style, Table, TableCell, TextRun,
};
use designllm_contracts::page_losses::{PAGE_BACKGROUND_NOT_RENDERED, PAGE_BORDER_NOT_RENDERED};
use roxmltree::Node;
use serde_json::Value;

use designllm_package::xml::direct_text;

use crate::diag;
use crate::header_footer::field_token;
use crate::model::{self, LevelIndents, ListRef, Rec, Records, Revision, Source};
use crate::numbering::{marker_of, Counters, Numbering};
use crate::props::{ParaProps, RunProps};
use crate::styles::{table_border_edges, table_places, BorderLine, CellStyle, Shading, StyleTable, TableBorderEdges, TableLook};
use crate::tree::{self, elements, is_ns, is_w, qkey, w_attr, w_text, Tree, NS_A, NS_M, NS_MC, NS_PIC, NS_R, NS_WP};
use crate::units;

/// Object-replacement character: the one-grapheme placeholder for an inline object.
pub const OBJECT_CHAR: &str = "\u{FFFC}";

/// A protected child of a paragraph (or a protected opaque block) with its byte hash in the original part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtomRec {
    pub qname: String,
    pub occ: u32,
    pub sha: String,
}

/// VML, the legacy drawing markup of `w:pict`.
const NS_V: &str = "urn:schemas-microsoft-com:vml";

/// A section break found in a paragraph's `w:pPr` (or the body-level `w:sectPr`).
pub struct SectBreak {
    pub setup: PageSetup,
    pub path: Vec<usize>,
    pub has_page_borders: bool,
}

/// Result of parsing one document part.
pub struct Parsed {
    pub document: FlowDocument,
    pub records: Records,
    /// Owner block or paragraph id to its protected children.
    pub atoms: BTreeMap<Id, Vec<AtomRec>>,
    /// Deep canonical form of every block at its original path (the writer's change check).
    pub canon_by_path: BTreeMap<Vec<usize>, Value>,
    /// Canonical form of every section setup at its `sectPr` path.
    pub section_by_path: BTreeMap<Vec<usize>, Value>,
    pub diagnostics: Vec<Diagnostic>,
    /// Image payloads referenced by block pictures, keyed by SHA-256 hex, with their MIME type.
    pub image_bytes: BTreeMap<String, (String, Vec<u8>)>,
    /// Block pictures of the original part, keyed by their original path.
    pub pictures: BTreeMap<Vec<usize>, OriginalPicture>,
    /// The mark's run style of each paragraph without runs, by id ([`mark_style`]), and of each paragraph whose last line can be a line
    /// of its mark ([`mark_line_possible`]).
    pub mark_styles: BTreeMap<Id, Style>,
    /// The hidden runs and paragraph marks (`w:vanish`, [`run_hidden`], [`mark_hidden`]), as `LayoutOptions::hidden`.
    pub hidden: designllm_flow::HiddenText,
    /// Paths of the block-level content controls (`w:sdt`) whose content is read as blocks ([`flatten_blocks`]); the writer
    /// puts the control's own markup back around them.
    pub sdt_wrappers: BTreeSet<Vec<usize>>,
}

/// A block picture of the original package: its payload, the relationship its `a:blip` uses, and the part.
#[derive(Clone, Debug)]
pub struct OriginalPicture {
    pub sha: String,
    pub rel_id: String,
    pub part: String,
    /// Original block-picture description; absent and empty are equivalent to an empty model alt string.
    pub descr: Option<String>,
    /// Set when giving the picture new bytes would silently keep a setting the model does not represent.
    pub replace_problem: Option<String>,
}

/// Parses `document_bytes`.
///
/// The numbering part among the parts the document part relates (`rels`, ids to part names): the one named
/// `numbering.xml`, in whatever folder; `word/numbering.xml` when there is none.
fn numbering_part(rels: &BTreeMap<String, String>) -> &str {
    rels.values().find(|part| part.rsplit('/').next() == Some("numbering.xml")).map_or("word/numbering.xml", String::as_str)
}

/// `rels` maps relationship ids of the document part to package part names. `read_part` returns the
/// payload of a package part, or `None` when it is missing.
pub fn parse_document(
    document_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> DltResult<Parsed> {
    let tree = Tree::parse(document_bytes)?;
    let root = tree.root();
    if !is_w(root, "document") {
        return Err(tree::malformed("word/document.xml root is not w:document"));
    }
    let (body_index, body) = elements(root)
        .into_iter()
        .enumerate()
        .find(|(_, n)| is_w(*n, "body"))
        .ok_or_else(|| tree::malformed("w:body is missing"))?;
    // A numbering part that cannot be read leaves its lists out (the file keeps them), and the document says so.
    let (numbering, numbering_diagnostic) = match Numbering::parse(read_part(numbering_part(rels)).as_deref()) {
        Ok(numbering) => (numbering, None),
        Err(error) => (
            Numbering::default(),
            Some(diag::info(
                diag::NUMBERING_MALFORMED,
                format!("{} cannot be read, its lists are not shown: {}", numbering_part(rels), error.message),
                None,
            )),
        ),
    };
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        current_note: None,
        note_numbers: BTreeMap::new(),
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: false,
        part_rels: None,
        part_pictures: BTreeMap::new(),
        part_anchor_runs: BTreeSet::new(),
        part_anchors: BTreeMap::new(),
        part_left: BTreeMap::new(),
        numbering: &numbering,
        marks: BTreeMap::new(),
        hidden: designllm_flow::HiddenText::default(),
        part_counters: Counters::default(),
        part_markers: BTreeMap::new(),
        part_layouts: BTreeMap::new(),
        part_tabs: BTreeMap::new(),
        part_breaks: crate::engine::StoryBreaks::default(),
        sdt_wrappers: BTreeSet::new(),
        bound_text: crate::binding::shown_values(root, read_part),
    };
    if let Some(found) = numbering_diagnostic {
        parser.diagnostics.push(found);
    }
    // A solid page colour is drawn on every page (`engine::draw_page_color`); another fill is kept and reported.
    if page_paint(root, &styles.theme) == PagePaint::Undrawn {
        parser.diagnostics.push(diag::info(
            PAGE_BACKGROUND_NOT_RENDERED,
            "the page background (w:background) has a gradient, picture, pattern or texture fill, or a colour that cannot be read; it is preserved in the package and not drawn in the preview",
            None,
        ));
    }
    let sections = parser.parse_body(&tree, body, vec![body_index])?;
    let style_map: BTreeMap<String, Style> = styles.styles.keys().map(|id| (id.clone(), styles.model_style(id))).collect();
    let mut document = FlowDocument { sections, styles: style_map };
    // Provisional pitch of an automatic multiple (percent of the font size); `pitch` sets it from the natural line height
    // when the document is opened or laid out.
    designllm_flow::tree::for_each_paragraph_mut(&mut document, designllm_flow::line_spacing::refresh_pitch);
    Ok(Parsed {
        document,
        records: parser.records,
        atoms: parser.atoms,
        canon_by_path: parser.canon_by_path,
        section_by_path: parser.section_by_path,
        diagnostics: parser.diagnostics,
        image_bytes: parser.image_bytes,
        pictures: parser.pictures,
        mark_styles: parser.marks,
        hidden: parser.hidden,
        sdt_wrappers: parser.sdt_wrappers,
    })
}

/// The blocks of a header or footer part (`w:hdr` or `w:ftr`) for the layout in [`crate::header_footer`].
pub struct PartBlocks {
    pub blocks: Vec<FlowBlock>,
    /// Left indent (EMU) of each paragraph that has one, by its id; the flow layout takes it as side data.
    pub left_indents: BTreeMap<Id, i64>,
    /// False when a block or a diagnostic shows content the preview does not draw in full.
    pub drawable: bool,
    /// The row properties of each table, nested ones included, by its id (`crate::table_rows::table_flags`); the flow layout
    /// takes them as `LayoutOptions::table_rows`.
    pub table_rows: BTreeMap<Id, designllm_flow::TableRowFlags>,
    /// The horizontal frame of each table, nested ones included, by its id (`crate::table_rows::table_frame`); the flow layout
    /// takes them as `LayoutOptions::table_insets` (`crate::table_rows::insets`).
    pub(crate) table_frames: BTreeMap<Id, crate::table_rows::TableFrame>,
    /// The mark's run style of each paragraph without runs, by id ([`mark_style`]); the flow layout takes them as
    /// `LayoutOptions::mark_styles`.
    pub mark_styles: BTreeMap<Id, Style>,
    /// The hidden runs and paragraph marks ([`Parsed::hidden`]); the flow layout takes them as `LayoutOptions::hidden`.
    pub hidden: designllm_flow::HiddenText,
    /// The marker of each list paragraph, by id, counted in the part alone; the flow layout takes them as
    /// `LayoutOptions::list_markers`.
    pub list_markers: BTreeMap<Id, designllm_flow::ListMarker>,
    /// The layout of the same markers (`crate::numbering::list_layout`), as `LayoutOptions::list_layouts`.
    pub list_layouts: BTreeMap<Id, designllm_flow::ListLayout>,
    /// The tab stops of each paragraph that has any (`StyleTable::para_tabs`), as `LayoutOptions::tab_sets`.
    pub tab_sets: BTreeMap<Id, designllm_flow::TabSet>,
    /// How its paragraphs break and spread their lines (`engine::StoryBreaks`).
    pub(crate) breaks: crate::engine::StoryBreaks,
    /// The frame of each framed paragraph (`w:framePr`), by its index in `blocks` (`crate::text_frame`).
    pub(crate) frames: BTreeMap<usize, crate::text_frame::TextFrame>,
    /// The pictures inside text lines by the id of their protected run, read through the part's own relationships
    /// ([`parse_part_with`]); the flow layout takes them as `LayoutOptions::inline_pictures`.
    pub(crate) pictures: BTreeMap<Id, designllm_flow::InlinePicture>,
    /// The protected runs that hold a `wp:anchor`, which take no width in their line, and the anchored pictures among them
    /// (`drawing::part_anchor`), read the same way.
    pub(crate) anchor_runs: BTreeSet<Id>,
    pub(crate) anchors: BTreeMap<Id, crate::drawing::PartAnchor>,
}

/// The row properties and horizontal frames of a part's tables by their ids.
#[derive(Default)]
struct PartTables {
    rows: BTreeMap<Id, designllm_flow::TableRowFlags>,
    frames: BTreeMap<Id, crate::table_rows::TableFrame>,
}

/// Moves the tables the parser recorded since it last took them into `out` with their row properties and frames: the table
/// `table`, which was parsed with an empty path, and the tables nested in it, whose recorded paths start at `table`. The records
/// of a part are not kept (see [`parse_part`]), so they are taken away.
fn take_table_flags(records: &mut Records, table: Node<'_, '_>, styles: &StyleTable, out: &mut PartTables) {
    for (id, rec) in std::mem::take(records) {
        let Rec::Table { path: Some(path), .. } = rec else { continue };
        if let Some(node) = tree::node_at(table, &path) {
            out.rows.insert(id.clone(), crate::table_rows::table_flags(node, styles));
            out.frames.insert(id, crate::table_rows::table_frame(node, styles));
        }
    }
}

/// Parses a header or footer part. `rels` maps the relationship ids of the document part, as for [`parse_document`].
pub fn parse_part(
    part_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> DltResult<PartBlocks> {
    parse_part_with(part_bytes, styles, rels, None, read_part)
}

/// [`parse_part`] that also reads its pictures, inside its text lines (`PartBlocks::pictures`) and anchored (`PartBlocks::anchors`),
/// through `part_rels`, the part's own relationships (ids to part names).
pub(crate) fn parse_part_with(
    part_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    part_rels: Option<&BTreeMap<String, String>>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> DltResult<PartBlocks> {
    let tree = Tree::parse(part_bytes)?;
    // A header or footer part has no numbering part of its own: its lists take the document's numbering as it is read
    // with the document, and their markers count in the part alone.
    let numbering = Numbering::parse(read_part(numbering_part(rels)).as_deref()).unwrap_or_default();
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        current_note: None,
        note_numbers: BTreeMap::new(),
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: true,
        part_rels,
        part_pictures: BTreeMap::new(),
        part_anchor_runs: BTreeSet::new(),
        part_anchors: BTreeMap::new(),
        part_left: BTreeMap::new(),
        numbering: &numbering,
        marks: BTreeMap::new(),
        hidden: designllm_flow::HiddenText::default(),
        part_counters: Counters::default(),
        part_markers: BTreeMap::new(),
        part_layouts: BTreeMap::new(),
        part_tabs: BTreeMap::new(),
        part_breaks: crate::engine::StoryBreaks::default(),
        sdt_wrappers: BTreeSet::new(),
        bound_text: BTreeMap::new(),
    };
    let mut blocks = Vec::new();
    let mut drawable = true;
    let mut tables = PartTables::default();
    let mut wrappers = BTreeSet::new();
    let mut frames = BTreeMap::new();
    for (child, _) in flatten_blocks(tree.root(), &[], &mut wrappers) {
        if is_stray(child) {
            continue;
        }
        if is_w(child, "p") {
            if let Some(frame) = crate::text_frame::text_frame(child) {
                frames.insert(blocks.len(), frame);
            }
            let (block, _) = parser.parse_paragraph(&tree, child, Vec::new(), None)?;
            blocks.push(block);
        } else if is_w(child, "tbl") {
            blocks.push(parser.parse_table(&tree, child, Vec::new())?);
            take_table_flags(&mut parser.records, child, styles, &mut tables);
        } else {
            drawable = false;
            blocks.push(parser.opaque_block(&tree, child, Vec::new()));
        }
    }
    let drawable = drawable && parser.diagnostics.is_empty();
    Ok(PartBlocks {
        blocks,
        left_indents: parser.part_left,
        drawable,
        table_rows: tables.rows,
        table_frames: tables.frames,
        mark_styles: parser.marks,
        hidden: parser.hidden,
        list_markers: parser.part_markers,
        list_layouts: parser.part_layouts,
        tab_sets: parser.part_tabs,
        breaks: parser.part_breaks,
        frames,
        pictures: parser.part_pictures,
        anchor_runs: parser.part_anchor_runs,
        anchors: parser.part_anchors,
    })
}

/// One note of a footnotes or endnotes part: its key (`f<id>` for a footnote, `e<id>` for an endnote), its blocks, the row
/// properties and frames of its tables, the marks of its paragraphs without runs, the left indents of its paragraphs and the markers
/// of its list paragraphs with their layout, by their ids (see [`PartBlocks::table_rows`], [`PartBlocks::table_frames`],
/// [`PartBlocks::mark_styles`], [`PartBlocks::left_indents`], [`PartBlocks::list_markers`], [`PartBlocks::list_layouts`]). The list
/// counters run on through the notes of the part.
pub(crate) struct NoteBody {
    pub(crate) key: String,
    pub(crate) blocks: Vec<FlowBlock>,
    pub(crate) table_rows: BTreeMap<Id, designllm_flow::TableRowFlags>,
    pub(crate) table_frames: BTreeMap<Id, crate::table_rows::TableFrame>,
    pub(crate) mark_styles: BTreeMap<Id, Style>,
    pub(crate) hidden: designllm_flow::HiddenText,
    pub(crate) left_indents: BTreeMap<Id, i64>,
    pub(crate) list_markers: BTreeMap<Id, designllm_flow::ListMarker>,
    pub(crate) list_layouts: BTreeMap<Id, designllm_flow::ListLayout>,
    pub(crate) tab_sets: BTreeMap<Id, designllm_flow::TabSet>,
    /// How its paragraphs break and spread their lines (`engine::StoryBreaks`).
    pub(crate) breaks: crate::engine::StoryBreaks,
}

/// The paragraph formats of the separator and continuation separator notes of a footnotes or endnotes part (`kind` is `footnote`
/// or `endnote`), through their paragraph styles; `None` for a missing one. Word lays out a separator note as a paragraph: its line
/// spacing sets the height of the separator line and its space after the room down to the first note (docs/office/word-layout-model.md
/// §4.4, §4.15).
pub(crate) fn note_separators(part_bytes: &[u8], kind: &str, styles: &StyleTable) -> DltResult<(Option<ParagraphFormat>, Option<ParagraphFormat>)> {
    let tree = Tree::parse(part_bytes)?;
    let (mut separator, mut continuation) = (None, None);
    for note in elements(tree.root()).into_iter().filter(|n| is_w(*n, kind)) {
        let slot = match w_attr(note, "type") {
            Some("separator") => &mut separator,
            Some("continuationSeparator") => &mut continuation,
            _ => continue,
        };
        let Some(p) = elements(note).into_iter().find(|c| is_w(*c, "p")) else { continue };
        let ppr = elements(p).into_iter().find(|c| is_w(*c, "pPr"));
        let pstyle = ppr.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "pStyle"))).and_then(|c| w_attr(c, "val"));
        *slot = Some(styles.para_format(pstyle, &ParaProps::parse(ppr)));
    }
    Ok((separator, continuation))
}

/// Whether `w:r` element `run` holds a note reference with a custom mark (`w:customMarkFollows` on): Word shows no number for it,
/// the runs after it are the mark (word-story-props-model.md §2.5). The product keeps it as a hidden run.
pub(crate) fn custom_mark_reference(run: roxmltree::Node<'_, '_>) -> bool {
    is_w(run, "r")
        && run.descendants().any(|n| {
            (is_w(n, "footnoteReference") || is_w(n, "endnoteReference")) && w_attr(n, "customMarkFollows").is_some() && crate::props::on_off(w_attr(n, "customMarkFollows"))
        })
}

/// Parses the notes of a footnotes or endnotes part. `numbers` maps a note key to the number its mark shows (the number of its
/// reference in the body). Word's separator notes are left out.
pub(crate) fn parse_note_part(
    part_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
    numbers: &BTreeMap<String, String>,
) -> DltResult<Vec<NoteBody>> {
    let tree = Tree::parse(part_bytes)?;
    let numbering = Numbering::parse(read_part(numbering_part(rels)).as_deref()).unwrap_or_default();
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: true,
        part_rels: None,
        part_pictures: BTreeMap::new(),
        part_anchor_runs: BTreeSet::new(),
        part_anchors: BTreeMap::new(),
        part_left: BTreeMap::new(),
        numbering: &numbering,
        current_note: None,
        note_numbers: numbers.clone(),
        marks: BTreeMap::new(),
        hidden: designllm_flow::HiddenText::default(),
        part_counters: Counters::default(),
        part_markers: BTreeMap::new(),
        part_layouts: BTreeMap::new(),
        part_tabs: BTreeMap::new(),
        part_breaks: crate::engine::StoryBreaks::default(),
        sdt_wrappers: BTreeSet::new(),
        bound_text: BTreeMap::new(),
    };
    let mut notes = Vec::new();
    for note in elements(tree.root()) {
        let prefix = if is_w(note, "footnote") {
            "f"
        } else if is_w(note, "endnote") {
            "e"
        } else {
            continue;
        };
        if matches!(w_attr(note, "type"), Some("separator" | "continuationSeparator" | "continuationNotice")) {
            continue;
        }
        let Some(id) = w_attr(note, "id") else { continue };
        let key = format!("{prefix}{id}");
        parser.current_note = Some(key.clone());
        let mut blocks = Vec::new();
        let mut tables = PartTables::default();
        for child in elements(note) {
            if is_w(child, "p") {
                let (block, _) = parser.parse_paragraph(&tree, child, Vec::new(), None)?;
                blocks.push(block);
            } else if is_w(child, "tbl") {
                blocks.push(parser.parse_table(&tree, child, Vec::new())?);
                take_table_flags(&mut parser.records, child, styles, &mut tables);
            }
        }
        notes.push(NoteBody {
            key,
            blocks,
            table_rows: tables.rows,
            table_frames: tables.frames,
            mark_styles: std::mem::take(&mut parser.marks),
            hidden: std::mem::take(&mut parser.hidden),
            left_indents: std::mem::take(&mut parser.part_left),
            list_markers: std::mem::take(&mut parser.part_markers),
            list_layouts: std::mem::take(&mut parser.part_layouts),
            tab_sets: std::mem::take(&mut parser.part_tabs),
            breaks: std::mem::take(&mut parser.part_breaks),
        });
    }
    Ok(notes)
}

/// What a field result run shows in a header or footer part: the field's placeholder, or nothing for a later run of
/// the same result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldMark {
    Show(&'static str),
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FldChar {
    Begin,
    Separate,
    End,
}

pub(crate) fn fld_char_kind(run: Node<'_, '_>) -> Option<FldChar> {
    let kind = elements(run).into_iter().find(|c| is_w(*c, "fldChar")).and_then(|c| w_attr(c, "fldCharType"))?;
    match kind {
        "begin" => Some(FldChar::Begin),
        "separate" => Some(FldChar::Separate),
        "end" => Some(FldChar::End),
        _ => None,
    }
}

/// The instruction text of a run (its `w:instrText` elements).
fn instr_text(run: Node<'_, '_>) -> String {
    elements(run).into_iter().filter(|c| is_w(*c, "instrText")).map(|c| c.text().unwrap_or_default().to_string()).collect()
}

/// Marks the result runs of complex `PAGE`, `NUMPAGES` and `SECTIONPAGES` fields among a paragraph's children (by child
/// index): the first result run with text shows the placeholder and the later ones are hidden. Other fields keep their
/// cached result.
fn field_marks(kids: &[Node<'_, '_>]) -> BTreeMap<usize, FieldMark> {
    let mut marks = BTreeMap::new();
    let mut instruction: Option<String> = None;
    let mut result: Option<(&'static str, bool)> = None;
    for (index, child) in kids.iter().enumerate() {
        if !is_w(*child, "r") {
            continue;
        }
        match fld_char_kind(*child) {
            Some(FldChar::Begin) => {
                instruction = Some(String::new());
                result = None;
                continue;
            }
            Some(FldChar::Separate) => {
                result = instruction.take().and_then(|text| field_token(&text)).map(|token| (token, false));
                continue;
            }
            Some(FldChar::End) => {
                instruction = None;
                result = None;
                continue;
            }
            None => {}
        }
        if let Some(text) = instruction.as_mut() {
            text.push_str(&instr_text(*child));
        } else if let Some((token, shown)) = result.as_mut() {
            if elements(*child).into_iter().any(|c| is_w(c, "t")) {
                let mark = if *shown { FieldMark::Hide } else { FieldMark::Show(*token) };
                marks.insert(index, mark);
                *shown = true;
            }
        }
    }
    marks
}

/// The element children of a body, a table cell or a header part, with their paths below `base`, where a block-level
/// content control (`w:sdt` whose `w:sdtContent` holds a paragraph or a table) is replaced by its content, read the same
/// way. Word shows and edits that content as ordinary paragraphs and tables (a table of contents, a cover page, a
/// text control); the control's path goes into `wrappers`.
pub(crate) fn flatten_blocks<'a, 'i>(node: Node<'a, 'i>, base: &[usize], wrappers: &mut BTreeSet<Vec<usize>>) -> Vec<(Node<'a, 'i>, Vec<usize>)> {
    let mut out = Vec::new();
    for (index, child) in elements(node).into_iter().enumerate() {
        let mut path = base.to_vec();
        path.push(index);
        match block_sdt_content(child) {
            Some((content_index, content)) => {
                wrappers.insert(path.clone());
                path.push(content_index);
                out.extend(flatten_blocks(content, &path, wrappers));
            }
            None => out.push((child, path)),
        }
    }
    out
}

/// The `w:sdtContent` of a block-level content control and its index, when it holds a paragraph or a table (directly or
/// in a nested control).
fn block_sdt_content<'a, 'i>(node: Node<'a, 'i>) -> Option<(usize, Node<'a, 'i>)> {
    if !is_w(node, "sdt") {
        return None;
    }
    let (index, content) = elements(node).into_iter().enumerate().find(|(_, c)| is_w(*c, "sdtContent"))?;
    let holds_blocks = elements(content).into_iter().any(|c| is_w(c, "p") || is_w(c, "tbl") || block_sdt_content(c).is_some());
    holds_blocks.then_some((index, content))
}

/// A marker without content that may stand between the rows of a table or the cells of a row (ECMA-376 `CT_Tbl`, `CT_Row`:
/// range markup, `w:proofErr`, `w:permStart`, `w:permEnd`). Word keeps a bookmark that ends after a row this way
/// (bugs/docx-table-row-markers-opaque.md). The writer copies it as it is.
pub(crate) fn is_table_marker(node: Node<'_, '_>) -> bool {
    const NAMES: [&str; 17] = [
        "bookmarkStart", "bookmarkEnd", "commentRangeStart", "commentRangeEnd", "moveFromRangeStart", "moveFromRangeEnd", "moveToRangeStart",
        "moveToRangeEnd", "customXmlInsRangeStart", "customXmlInsRangeEnd", "customXmlDelRangeStart", "customXmlDelRangeEnd",
        "customXmlMoveFromRangeStart", "customXmlMoveFromRangeEnd", "customXmlMoveToRangeStart", "customXmlMoveToRangeEnd", "proofErr",
    ];
    NAMES.iter().any(|name| is_w(node, name)) || is_w(node, "permStart") || is_w(node, "permEnd")
}

/// A child of a body, a table cell or a header that is no block: a marker without content (`is_table_marker`), which takes no room
/// in Word (block_marker_cases.py, bugs/docx-block-range-markers.md), or a `w:br` outside a paragraph, which Word reads as a break
/// at the start of the next paragraph (body_level_cases.py, `page_break::stray_breaks`, bugs/docx-body-level-break.md). The parser
/// skips it; the writer copies it as it is with the element after it (`write.rs` `Writer::leading_metadata`).
pub(crate) fn is_stray(node: Node<'_, '_>) -> bool {
    is_table_marker(node) || is_w(node, "br")
}

/// The empty grid columns of a row before its first cell (`name` `gridBefore`) or after its last (`gridAfter`), from its `w:trPr`.
pub(crate) fn grid_skip(tr: Node<'_, '_>, name: &str) -> usize {
    elements(tr)
        .into_iter()
        .find(|n| is_w(*n, "trPr"))
        .and_then(|pr| elements(pr).into_iter().find(|n| is_w(*n, name)))
        .and_then(|n| w_attr(n, "val").and_then(units::parse_int))
        .map_or(0, |v| v.clamp(0, 1_024) as usize)
}

/// The `w:sdtContent` of a row-level content control (`w:tbl/w:sdt`, Word's repeating section) and its index: one that
/// holds rows only (directly or in nested row-level controls).
pub(crate) fn row_sdt_content<'a, 'i>(node: Node<'a, 'i>) -> Option<(usize, Node<'a, 'i>)> {
    if !is_w(node, "sdt") {
        return None;
    }
    let (index, content) = elements(node).into_iter().enumerate().find(|(_, c)| is_w(*c, "sdtContent"))?;
    let rows = elements(content);
    (!rows.is_empty() && rows.iter().all(|c| is_w(*c, "tr") || row_sdt_content(*c).is_some())).then_some((index, content))
}

/// The `w:sdtContent` of a cell-level content control (`w:tr/w:sdt`) and its index: one that holds cells only (directly or in
/// nested cell-level controls).
pub(crate) fn cell_sdt_content<'a, 'i>(node: Node<'a, 'i>) -> Option<(usize, Node<'a, 'i>)> {
    if !is_w(node, "sdt") {
        return None;
    }
    let (index, content) = elements(node).into_iter().enumerate().find(|(_, c)| is_w(*c, "sdtContent"))?;
    let cells = elements(content);
    (!cells.is_empty() && cells.iter().all(|c| is_w(*c, "tc") || cell_sdt_content(*c).is_some())).then_some((index, content))
}

/// The children of a row (`w:tr`) in order with their paths below it, the cells inside cell-level content controls in place of
/// their controls.
pub(crate) fn row_children<'a, 'i>(tr: Node<'a, 'i>) -> Vec<(Vec<usize>, Node<'a, 'i>)> {
    fn walk<'a, 'i>(node: Node<'a, 'i>, base: &[usize], out: &mut Vec<(Vec<usize>, Node<'a, 'i>)>) {
        for (index, child) in elements(node).into_iter().enumerate() {
            let mut path = base.to_vec();
            path.push(index);
            if let Some((content_index, content)) = cell_sdt_content(child) {
                path.push(content_index);
                walk(content, &path, out);
            } else {
                out.push((path, child));
            }
        }
    }
    let mut out = Vec::new();
    walk(tr, &[], &mut out);
    out
}

/// The text width of Word's Normal template page (A4, 1440-twip side margins), in twips: the width an auto-width table without a
/// `w:tblGrid` takes for its columns without a width ([`derived_grid`]).
const TEMPLATE_TEXT_TWIPS: i64 = 11906 - 2 * 1440;

/// The grid (twips) Word builds for a table without a `w:tblGrid` (Word 16, tests/word-oracle/table_grid_cases.py,
/// bugs/docx-table-without-grid.md): as many columns as the widest row covers; a column is as wide as the widest cell that starts
/// there alone with a `w:tcW` in twips (a `pct`, `auto` or `nil` width gives none); a cell spanning columns widens the ones of its
/// span without a width to its own width. Columns left without a width share a `w:tblW` in twips (Word: equal shares); in an
/// auto-width table Word fits them to their content, which is not modelled: they share the template text width.
pub(crate) fn derived_grid(tbl: Node<'_, '_>) -> Result<Vec<i64>, String> {
    let twips_of = |pr: Option<Node<'_, '_>>, name: &str| {
        pr.and_then(|p| elements(p).into_iter().find(|n| is_w(*n, name)))
            .filter(|n| matches!(w_attr(*n, "type"), None | Some("dxa")))
            .and_then(|n| w_attr(n, "w").and_then(units::parse_int))
            .filter(|w| *w > 0)
    };
    // Per row, per cell: (first column, span, width).
    let mut rows = Vec::new();
    for (_, tr) in table_rows(tbl) {
        let mut cells = Vec::new();
        let mut column = grid_skip(tr, "gridBefore");
        for (_, tc) in row_children(tr).into_iter().filter(|(_, n)| is_w(*n, "tc")) {
            let tcpr = elements(tc).into_iter().find(|n| is_w(*n, "tcPr"));
            let span = tcpr
                .and_then(|p| elements(p).into_iter().find(|n| is_w(*n, "gridSpan")))
                .and_then(|n| w_attr(n, "val").and_then(units::parse_int))
                .unwrap_or(1);
            if !(1..=1_024).contains(&span) {
                return Err("gridSpan out of supported range".into());
            }
            cells.push((column, span as usize, twips_of(tcpr, "tcW")));
            column += span as usize;
        }
        rows.push((cells, column + grid_skip(tr, "gridAfter")));
    }
    let columns = rows.iter().map(|(_, end)| *end).max().unwrap_or(0);
    let rows: Vec<Vec<(usize, usize, Option<i64>)>> = rows.into_iter().map(|(cells, _)| cells).collect();
    if columns == 0 || columns > 1_024 {
        return Err("no grid columns can be derived".into());
    }
    let mut grid: Vec<Option<i64>> = vec![None; columns];
    for (start, _, width) in rows.iter().flatten().filter(|(_, span, _)| *span == 1) {
        if let Some(width) = width {
            grid[*start] = Some(grid[*start].map_or(*width, |w| w.max(*width)));
        }
    }
    for (start, span, width) in rows.iter().flatten().filter(|(_, span, _)| *span > 1) {
        let Some(width) = width else { continue };
        let range = *start..start + span;
        let known: i64 = grid[range.clone()].iter().flatten().sum();
        let open = grid[range.clone()].iter().filter(|w| w.is_none()).count() as i64;
        if open > 0 && *width > known {
            let share = (width - known) / open;
            grid[range].iter_mut().filter(|w| w.is_none()).for_each(|w| *w = Some(share));
        }
    }
    let open = grid.iter().filter(|w| w.is_none()).count() as i64;
    if open > 0 {
        let known: i64 = grid.iter().flatten().sum();
        let tbl_pr = elements(tbl).into_iter().find(|n| is_w(*n, "tblPr"));
        let total = twips_of(tbl_pr, "tblW").unwrap_or(TEMPLATE_TEXT_TWIPS);
        let share = ((total - known) / open).max(360);
        grid.iter_mut().filter(|w| w.is_none()).for_each(|w| *w = Some(share));
    }
    Ok(grid.into_iter().flatten().collect())
}

/// The rows of a table (`w:tbl`) in order with their paths below it, the rows inside row-level content controls included.
pub(crate) fn table_rows<'a, 'i>(tbl: Node<'a, 'i>) -> Vec<(Vec<usize>, Node<'a, 'i>)> {
    fn walk<'a, 'i>(node: Node<'a, 'i>, base: &[usize], out: &mut Vec<(Vec<usize>, Node<'a, 'i>)>) {
        for (index, child) in elements(node).into_iter().enumerate() {
            let mut path = base.to_vec();
            path.push(index);
            if is_w(child, "tr") {
                out.push((path, child));
            } else if let Some((content_index, content)) = row_sdt_content(child) {
                path.push(content_index);
                walk(content, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(tbl, &[], &mut out);
    out
}

struct Parser<'a> {
    /// See [`Parsed::sdt_wrappers`].
    sdt_wrappers: BTreeSet<Vec<usize>>,
    /// The text Word shows in the paragraph of a data-bound control, by the paragraph's path ([`crate::binding::shown_values`]).
    bound_text: BTreeMap<Vec<usize>, String>,
    styles: &'a StyleTable,
    rels: &'a BTreeMap<String, String>,
    read_part: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    records: Records,
    atoms: BTreeMap<Id, Vec<AtomRec>>,
    canon_by_path: BTreeMap<Vec<usize>, Value>,
    section_by_path: BTreeMap<Vec<usize>, Value>,
    diagnostics: Vec<Diagnostic>,
    image_bytes: BTreeMap<String, (String, Vec<u8>)>,
    pictures: BTreeMap<Vec<usize>, OriginalPicture>,
    /// Set by `parse_part`: field results show their page value, and paragraphs keep their left indent.
    part_mode: bool,
    /// Set by `parse_part_with`: the part's own relationships, which its pictures are read through, and the pictures it read
    /// (`PartBlocks::pictures`, `anchor_runs`, `anchors`).
    part_rels: Option<&'a BTreeMap<String, String>>,
    part_pictures: BTreeMap<Id, designllm_flow::InlinePicture>,
    part_anchor_runs: BTreeSet<Id>,
    part_anchors: BTreeMap<Id, crate::drawing::PartAnchor>,
    part_left: BTreeMap<Id, i64>,
    /// The lists of the document (`word/numbering.xml`); none for a header or footer part.
    numbering: &'a Numbering,
    /// Footnote references read so far, in document order: each one shows its number (Word numbers them in order).
    footnote_refs: u32,
    /// Endnote references read so far, in document order: each one shows its lower-case Roman numeral.
    endnote_refs: u32,
    /// The note being read (`f<id>` or `e<id>`, see [`parse_note_part`]): the mark that opens it shows its number.
    current_note: Option<String>,
    /// The number each note shows, by note key: the number of its reference in the body.
    note_numbers: BTreeMap<String, String>,
    /// Current nested table recursion depth (capped to prevent stack overflow on crafted DOCX).
    table_depth: u8,
    /// The mark's run style of each paragraph without runs, by id ([`mark_style`]), and of each paragraph whose last line can be a
    /// line of its mark ([`mark_line_possible`]).
    marks: BTreeMap<Id, Style>,
    /// The hidden runs and paragraph marks ([`Parsed::hidden`]).
    hidden: designllm_flow::HiddenText,
    /// Set by `parse_part` and `parse_note_part`: the list counters of the part, advanced paragraph by paragraph.
    part_counters: Counters,
    /// The list marker of each list paragraph of a part, by id (`flow::LayoutOptions::list_markers`).
    part_markers: BTreeMap<Id, designllm_flow::ListMarker>,
    /// The layout of the same markers (`flow::LayoutOptions::list_layouts`).
    part_layouts: BTreeMap<Id, designllm_flow::ListLayout>,
    /// The tab stops of each paragraph of a part that has any, by id (`flow::LayoutOptions::tab_sets`).
    part_tabs: BTreeMap<Id, designllm_flow::TabSet>,
    /// How the paragraphs of a part break and spread their lines (`engine::StoryBreaks`).
    part_breaks: crate::engine::StoryBreaks,
}

/// The run style of a paragraph's mark: its own `w:pPr/w:rPr` (with a `w:rStyle`) over the paragraph style chain, the table style
/// `table` and the document defaults, as a run's style is resolved. Word lays out a paragraph without text as one line of its mark
/// (Word 16, docs/office/word-layout-model.md §4.7): the mark's Latin font (`w:ascii`), even beside an East Asian `w:eastAsia` font.
pub(crate) fn mark_style(styles: &StyleTable, pstyle: Option<&str>, ppr: Option<Node<'_, '_>>, table: Option<&CellStyle<'_>>) -> Style {
    let rpr = ppr.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "rPr")));
    let direct = RunProps::parse(rpr, &styles.theme);
    let rstyle = rpr.and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle"))).and_then(|c| w_attr(c, "val"));
    styles.run_style_in(pstyle, rstyle, &direct, table)
}

/// Whether a run whose `w:rPr` is `rpr` (with its `w:rStyle`) is hidden (`w:vanish`), over the paragraph style chain, the table style
/// `table` and the document defaults (`StyleTable::run_hidden_in`). Word does not print hidden text (Word 16, docs/office/
/// word-layout-model.md §4.12); `w:webHidden` and `w:specVanish` alone hide nothing.
pub(crate) fn run_hidden(styles: &StyleTable, pstyle: Option<&str>, rpr: Option<Node<'_, '_>>, table: Option<&CellStyle<'_>>) -> bool {
    let direct = RunProps::parse(rpr, &styles.theme);
    let rstyle = rpr.and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle"))).and_then(|c| w_attr(c, "val"));
    styles.run_hidden_in(pstyle, rstyle, &direct, table)
}

/// Whether the mark of a paragraph (its `w:pPr/w:rPr`) is hidden, as [`run_hidden`] reads a run.
pub(crate) fn mark_hidden(styles: &StyleTable, pstyle: Option<&str>, ppr: Option<Node<'_, '_>>, table: Option<&CellStyle<'_>>) -> bool {
    run_hidden(styles, pstyle, ppr.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "rPr"))), table)
}

/// Whether the last line of a paragraph with `runs` can be a line of its mark (`flow::LayoutOptions::mark_styles`): its runs show
/// nothing but tabs and spaces (U+0020, U+3000; hidden runs, `hidden`, and protected runs such as floating anchors aside; the layout decides which of those
/// take room), or its last shown run ends with a line break, so its last line is empty (Word 16, §4.12: an anchor-only paragraph,
/// the line after a `w:br` and a tab-only line are as tall as the mark; word-balance-model.md §6 U2: so is a line of spaces).
pub(crate) fn mark_line_possible(runs: &[TextRun], hidden: &BTreeSet<Id>) -> bool {
    let shown = |run: &&TextRun| !hidden.contains(&run.id);
    runs.iter().filter(shown).all(|run| run.protected || run.text.chars().all(|c| matches!(c, '\t' | ' ' | '\u{3000}')))
        || runs.iter().rfind(shown).is_some_and(|run| !run.protected && run.text.ends_with('\n'))
}

/// What a paragraph's own `w:numPr` says about its list.
enum DirectList {
    /// No `w:numPr`, or one without `w:numId` and `w:ilvl`: the style's list.
    Absent,
    /// `w:numId` 0: no list, whatever the style says.
    Off,
    /// A `w:numId` above 0: that list (`ParaProps::num`).
    Set,
    /// Only `w:ilvl`: the style's list at this level.
    Level(u8),
}

fn direct_list(ppr: Option<Node<'_, '_>>) -> DirectList {
    let Some(num_pr) = ppr.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "numPr"))) else { return DirectList::Absent };
    let value = |name: &str| elements(num_pr).into_iter().find(|c| is_w(*c, name)).map(|c| w_attr(c, "val").and_then(units::parse_int));
    match (value("numId"), value("ilvl")) {
        (Some(Some(id)), _) if id > 0 => DirectList::Set,
        (Some(_), _) => DirectList::Off,
        (None, Some(Some(level))) => DirectList::Level(level.clamp(0, 8) as u8),
        (None, _) => DirectList::Absent,
    }
}

/// The page of a body without a `w:sectPr`: Word 16 takes its Normal template's section (Korean UI: A4, margins 1701 twips at the
/// top and 1440 on the other sides; tests/word-oracle/no_styles_defaults.py, bugs/docx-missing-styles-defaults.md).
pub(crate) fn word_template_setup() -> PageSetup {
    let emu = |twips: i64| units::twips_to_emu(twips).unwrap_or_default();
    PageSetup {
        size: Size { width: emu(11906), height: emu(16838) },
        margin_top: emu(1701),
        margin_right: emu(1440),
        margin_bottom: emu(1440),
        margin_left: emu(1440),
        ..PageSetup::default()
    }
}

/// Page setup from a `w:sectPr`. Word 16 fills what the element leaves out: no `w:pgSz` is Letter (12240 × 15840 twips), and a
/// margin `w:pgMar` does not give is its Normal template's (Korean UI: 1701 twips at the top, 1440 on the other sides).
/// tests/word-oracle/no_styles_defaults.py `empty_sect`, `pgsz_only`, `pgmar_only`, `pgmar_partial`; bugs record 310.
fn setup_from(sect: Node<'_, '_>) -> PageSetup {
    let emu = |twips: i64| units::twips_to_emu(twips).unwrap_or_default();
    let mut setup = PageSetup { size: Size { width: emu(12240), height: emu(15840) }, ..word_template_setup() };
    for child in elements(sect) {
        if is_w(child, "pgSz") {
            let w = w_attr(child, "w").and_then(units::parse_int);
            let h = w_attr(child, "h").and_then(units::parse_int);
            if let (Some(w), Some(h)) = (w, h) {
                if let (Ok(w), Ok(h)) = (units::twips_to_emu(w), units::twips_to_emu(h)) {
                    setup.size = Size { width: w, height: h };
                }
            }
        } else if is_w(child, "pgMar") {
            let get = |name: &str| w_attr(child, name).and_then(units::parse_int).and_then(|t| units::twips_to_emu(t).ok());
            if let Some(v) = get("left") {
                setup.margin_left = v;
            }
            // A negative top or bottom margin is that distance, kept even when the header or footer is taller (ECMA-376
            // §17.6.11; Word 16 measured in bugs/docx-negative-page-margin.md). `header_footer::section_refs` reads the sign, and
            // the writer keeps it.
            if let Some(v) = get("top") {
                setup.margin_top = v.saturating_abs();
            }
            if let Some(v) = get("right") {
                setup.margin_right = v;
            }
            if let Some(v) = get("bottom") {
                setup.margin_bottom = v.saturating_abs();
            }
        } else if is_w(child, "type") {
            setup.section_break = match w_attr(child, "val") {
                Some("continuous") => SectionBreak::Continuous,
                Some("evenPage") => SectionBreak::EvenPage,
                Some("oddPage") => SectionBreak::OddPage,
                _ => SectionBreak::NextPage,
            };
        } else if is_w(child, "cols") {
            setup.columns = columns_from(child);
        }
    }
    setup
}

/// The text columns of a `w:cols` element. Word's defaults: one column; 720 twips between columns when `w:space` is absent;
/// equal widths unless `w:equalWidth` is off and a `w:col` gives each width.
fn columns_from(cols: Node<'_, '_>) -> Columns {
    let emu = |value: Option<&str>| value.and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok());
    let count = w_attr(cols, "num").and_then(units::parse_int).unwrap_or(1).clamp(1, 13);
    if count == 1 {
        return Columns::default();
    }
    let count = count as u32;
    let on = |value: Option<&str>| matches!(value, Some("1" | "true" | "on"));
    let explicit_children: Vec<Node<'_, '_>> = elements(cols).into_iter().filter(|c| is_w(*c, "col")).collect();
    let equal_width = w_attr(cols, "equalWidth").map_or(true, |value| on(Some(value)));
    let explicit = !equal_width && explicit_children.len() == count as usize;
    let mut widths = Vec::new();
    let mut spacings = Vec::new();
    if explicit {
        for col in &explicit_children {
            widths.push(emu(w_attr(*col, "w")).unwrap_or(0));
            spacings.push(emu(w_attr(*col, "space")).unwrap_or(0));
        }
        spacings.pop();
    }
    Columns {
        count,
        spacing: emu(w_attr(cols, "space")).unwrap_or(720 * 635),
        equal_width: !explicit,
        widths,
        spacings,
        separator: on(w_attr(cols, "sep")),
    }
}

/// Whether the `w:pgBorders` of a `w:sectPr` draws a line the preview does not draw (`page_border::read`; solid and double
/// lines on every page, in front of the text, are drawn).
fn has_page_borders(sect: Node<'_, '_>) -> bool {
    matches!(crate::page_border::read(sect), crate::page_border::Borders::Undrawn)
}

/// What the document's `w:background` paints on every page. Word's PDF draws a page colour as a page-size rectangle before
/// anything else on the page, whatever `w:displayBackgroundShape` says (Word 16, docs/office/word-layout-model.md §4.10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PagePaint {
    /// Nothing: no `w:background`, or `w:color="auto"` without another colour.
    Nothing,
    /// A solid colour, `#RRGGBB` (white too: Word draws a white rectangle).
    Color(String),
    /// A fill the preview does not draw: a VML gradient, picture, pattern or texture fill, a colour it cannot read, or a theme
    /// colour it cannot resolve. The package keeps it and `PAGE_BACKGROUND_NOT_RENDERED` reports it.
    Undrawn,
}

/// The page paint of a `w:document` root ([`PagePaint`]), with the theme's colour scheme for `w:themeColor`.
pub(crate) fn page_paint(root: Node<'_, '_>, theme: &crate::theme::Theme) -> PagePaint {
    match elements(root).into_iter().find(|n| is_w(*n, "background")) {
        Some(background) => background_paint(background, theme),
        None => PagePaint::Nothing,
    }
}

/// `#RRGGBB` of a six-digit hex colour.
fn hex_color(value: &str) -> Option<String> {
    (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", value.to_ascii_uppercase()))
}

/// The 16 colour names of VML (the HTML 4 names), as `RRGGBB`. Word 16 paints `fillcolor="yellow"` FFFF00
/// (`page8/vml/named_color`, word-layout-model.md §4.10); the other 15 are the VML specification's values, not measured.
const VML_NAMED_COLORS: [(&str, &str); 16] = [
    ("black", "000000"),
    ("silver", "C0C0C0"),
    ("gray", "808080"),
    ("white", "FFFFFF"),
    ("maroon", "800000"),
    ("red", "FF0000"),
    ("purple", "800080"),
    ("fuchsia", "FF00FF"),
    ("green", "008000"),
    ("lime", "00FF00"),
    ("olive", "808000"),
    ("yellow", "FFFF00"),
    ("navy", "000080"),
    ("blue", "0000FF"),
    ("teal", "008080"),
    ("aqua", "00FFFF"),
];

/// `#RRGGBB` of a VML colour written `#rrggbb`, `#rgb` or as one of the 16 VML colour names, optionally followed by Word's
/// palette index (`#00ffff [3]`). Other names and colour functions give `None`.
fn vml_color(value: &str) -> Option<String> {
    let first = value.split_whitespace().next()?;
    let Some(digits) = first.strip_prefix('#') else {
        return VML_NAMED_COLORS.iter().find(|(name, _)| first.eq_ignore_ascii_case(name)).and_then(|(_, rgb)| hex_color(rgb));
    };
    match digits.len() {
        6 => hex_color(digits),
        3 => hex_color(&digits.chars().flat_map(|c| [c, c]).collect::<String>()),
        _ => None,
    }
}

/// The paint of a `w:background` (Word 16, §4.10, 7th to 9th rounds):
/// - The VML `v:background` counts only when the `w:background` has a `w:color` (`page8/vml/hex_nocolor` and `vml/named` without
///   it paint nothing). Then its `fillcolor` wins (`vml/on` 00FFFF over FFFF00, `vml/named_color` yellow FFFF00 over 00FF00),
///   `filled="f"` included (`vml/filledf`), and only a solid fill is drawn (a `v:fill` of another `type` is a gradient, picture,
///   pattern or frame).
/// - Then `w:themeColor` with `w:themeShade` / `w:themeTint` ([`crate::theme::Theme::color_with`]; `page8/color_theme`: accent1
///   wins over `w:color` FFFF00; without a theme part the Office theme, `notheme/accent2` ED7D31).
/// - Then `w:color` unless `auto` (`white/on` draws FFFFFF, `auto/on` nothing); a shade or tint beside it without a theme colour
///   is ignored (`thm/bg/color_shade80` 4472C4).
fn background_paint(background: Node<'_, '_>, theme: &crate::theme::Theme) -> PagePaint {
    let color_attr = w_attr(background, "color");
    let vml = elements(background).into_iter().find(|c| is_ns(*c, NS_V, "background"));
    if let Some(vml) = vml.filter(|_| color_attr.is_some()) {
        let fill_type = elements(vml).into_iter().find(|c| is_ns(*c, NS_V, "fill")).and_then(|f| f.attribute("type"));
        if fill_type.is_some_and(|t| !t.eq_ignore_ascii_case("solid")) {
            return PagePaint::Undrawn;
        }
        return vml.attribute("fillcolor").and_then(vml_color).map_or(PagePaint::Undrawn, PagePaint::Color);
    }
    let theme_color = w_attr(background, "themeColor");
    let themed = theme_color.and_then(|name| theme.color_with(name, w_attr(background, "themeShade"), w_attr(background, "themeTint")));
    if let Some(found) = themed.as_deref().and_then(hex_color) {
        return PagePaint::Color(found);
    }
    let color = color_attr.filter(|c| !c.eq_ignore_ascii_case("auto"));
    if let Some(found) = color.and_then(hex_color) {
        return PagePaint::Color(found);
    }
    // A theme colour or a colour that cannot be read, or a drawing other than VML, is kept and reported. A VML background without
    // `w:color` paints nothing in Word.
    let other_drawing = background.children().any(|c| c.is_element() && !is_ns(c, NS_V, "background"));
    if theme_color.is_some() || color.is_some() || other_drawing {
        return PagePaint::Undrawn;
    }
    PagePaint::Nothing
}

/// Whether an object is placed on the page rather than in the line: a DrawingML anchor (`wp:anchor`), or a VML shape with
/// `position:absolute` or `position:relative` in its style (VML places such a shape from its anchor, not in the line).
fn is_floating(node: Node<'_, '_>) -> bool {
    node.descendants().any(|n| {
        let positioned = || {
            n.attribute("style").is_some_and(|style| {
                style.split(';').filter_map(|d| d.split_once(':')).any(|(key, value)| {
                    key.trim().eq_ignore_ascii_case("position") && matches!(value.trim().to_ascii_lowercase().as_str(), "absolute" | "relative")
                })
            })
        };
        is_ns(n, NS_WP, "anchor") || (n.is_element() && n.tag_name().namespace() == Some(NS_V) && positioned())
    })
}

pub(crate) fn mime_for(part: &str) -> &'static str {
    let ext = part.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// What giving a picture new bytes would silently keep: a crop, a tiled or non-stretched fill, a rotation or a
/// flip, or an effect on the blip. `None` when the picture is a plain stretch of its image.
fn replace_problem(inline: Node<'_, '_>) -> Option<String> {
    let fill = inline.descendants().find(|n| is_ns(*n, NS_PIC, "blipFill"))?;
    for child in elements(fill) {
        if is_ns(child, NS_A, "blip") {
            if elements(child).into_iter().any(|effect| !is_ns(effect, NS_A, "extLst")) {
                return Some("the picture has an effect on its image".to_string());
            }
        } else if is_ns(child, NS_A, "srcRect") {
            if ["l", "t", "r", "b"].iter().any(|edge| child.attribute(*edge).is_some_and(|v| v.trim() != "0")) {
                return Some("the picture is cropped".to_string());
            }
        } else if !(is_ns(child, NS_A, "stretch") || is_ns(child, NS_A, "extLst")) {
            return Some(format!("the picture fill is not a plain stretch ({})", qkey(child)));
        }
    }
    let xfrm = inline.descendants().find(|n| is_ns(*n, NS_A, "xfrm"))?;
    if xfrm.attribute("rot").is_some_and(|v| v.trim() != "0") {
        return Some("the picture is rotated".to_string());
    }
    if ["flipH", "flipV"].iter().any(|flip| matches!(xfrm.attribute(*flip), Some("1") | Some("true"))) {
        return Some("the picture is flipped".to_string());
    }
    None
}

/// Plain run: `w:rPr` (first, optional), `w:t` without markup, `w:tab`, `w:cr`, and text-wrapping `w:br`.
/// A marker that a tracked change may hold: a range start or end, or a run with a comment reference.
fn is_tracked_marker(node: Node<'_, '_>) -> bool {
    ["commentRangeStart", "commentRangeEnd", "bookmarkStart", "bookmarkEnd", "permStart", "permEnd"].iter().any(|name| is_w(node, name))
        || (is_w(node, "r") && node.descendants().any(|n| is_w(n, "commentReference")))
}

pub(crate) fn is_plain_run(run: Node<'_, '_>) -> bool {
    // Hangul 11 writes leading tabs before rPr. Keep them as tabs when the text is laid out.
    let mut allow_props = true;
    for child in elements(run) {
        if is_w(child, "rPr") {
            if !allow_props {
                return false;
            }
        } else if is_w(child, "t") {
            if child.children().any(|c| c.is_element()) {
                return false;
            }
        } else if is_w(child, "tab") {
            continue;
        } else if is_w(child, "cr") || is_w(child, "lastRenderedPageBreak") {
            // `w:lastRenderedPageBreak` only records where Word last broke the page (Word writes it into most saved
            // multi-page documents); it has no text and no layout effect, so the run stays plain text.
        } else if is_w(child, "br") {
            match w_attr(child, "type") {
                None | Some("textWrapping") | Some("page") => {}
                Some(_) => return false,
            }
        } else {
            return false;
        }
        allow_props = false;
    }
    true
}

/// The runs of a `w:hyperlink` that are read as model runs, in order (353): every child element is a plain run. Word draws a
/// link's runs in their own formatting and breaks lines inside it. `None` keeps the link a protected atom (a link that holds a
/// field, a picture or another element).
pub(crate) fn hyperlink_runs<'a, 'b>(link: Node<'a, 'b>) -> Option<Vec<Node<'a, 'b>>> {
    tracked_hyperlink_runs(link).map(|runs| runs.into_iter().map(|(run, _)| run).collect())
}

/// The tracked change around a run of a `w:hyperlink`: the `w:ins` or `w:del` it is inside.
pub(crate) type LinkTrack<'a, 'b> = Option<Node<'a, 'b>>;

/// `hyperlink_runs` with the change each run is inside: a `w:ins` of plain runs or a `w:del` of plain deleted runs, of this
/// engine's author, also stands in a link (record 418: the save writes a tracked edit of a link's text inside it). So does
/// another author's change (424): a `w:ins` of plain runs, with this engine's deletions of plain runs inside it (R5), whose
/// runs are edited as that insertion's; and a `w:del` of plain deleted runs, which is one entry, the `w:del` itself, kept as it
/// is (its text is deleted already, as another author's `w:del` in the paragraph is a marker kept as it is). Each run comes
/// with the innermost change it is inside. A link that holds anything else stays a protected atom.
pub(crate) fn tracked_hyperlink_runs<'a, 'b>(link: Node<'a, 'b>) -> Option<Vec<(Node<'a, 'b>, LinkTrack<'a, 'b>)>> {
    let mut out = Vec::new();
    for kid in elements(link) {
        if is_w(kid, "r") && is_plain_run(kid) {
            out.push((kid, None));
            continue;
        }
        let own = w_attr(kid, "author") == Some(model::REVISION_AUTHOR);
        let runs = elements(kid);
        if runs.is_empty() {
            return None;
        }
        if is_w(kid, "del") {
            if !runs.iter().all(|run| is_w(*run, "r") && is_plain_deleted_run(*run)) {
                return None;
            }
            if own {
                out.extend(runs.into_iter().map(|run| (run, Some(kid))));
            } else {
                out.push((kid, Some(kid)));
            }
            continue;
        }
        if !is_w(kid, "ins") {
            return None;
        }
        for run in runs {
            if is_w(run, "r") && is_plain_run(run) {
                out.push((run, Some(kid)));
            } else if !own && is_w(run, "del") && w_attr(run, "author") == Some(model::REVISION_AUTHOR) {
                let deleted = elements(run);
                if deleted.is_empty() || !deleted.iter().all(|r| is_w(*r, "r") && is_plain_deleted_run(*r)) {
                    return None;
                }
                out.extend(deleted.into_iter().map(|r| (r, Some(run))));
            } else {
                return None;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The run of a footnote or endnote reference that a tracked insertion `node` holds alone: Word's tracked Insert Footnote and
/// Insert Endnote write `<w:ins><w:r><w:rPr>…</w:rPr><w:footnoteReference/></w:r></w:ins>` (record 425,
/// tests/word-oracle/tracked_insert_cases.py foot, end). `None` for anything else.
fn tracked_note_reference<'a, 'b>(node: Node<'a, 'b>) -> Option<Node<'a, 'b>> {
    if !is_w(node, "ins") {
        return None;
    }
    match elements(node).as_slice() {
        [run] if is_w(*run, "r") && elements(*run).into_iter().any(|n| is_w(n, "footnoteReference") || is_w(n, "endnoteReference")) => Some(*run),
        _ => None,
    }
}

/// The run of the object that the paragraph child `child` stands for: the child when it is a run, or the one run of a tracked
/// insertion (or move) of it, as Word writes a text box inserted with Track Changes on (`<w:ins><w:r>…</w:r></w:ins>`, record 425)
/// and this engine a picture pasted with Track Changes on (395). The layout draws the object of that run.
pub(crate) fn object_run<'a, 'b>(child: Node<'a, 'b>) -> Option<Node<'a, 'b>> {
    if is_w(child, "r") {
        return Some(child);
    }
    match elements(child).as_slice() {
        [run] if (is_w(child, "ins") || is_w(child, "moveTo")) && is_w(*run, "r") => Some(*run),
        _ => None,
    }
}

/// The children of a paragraph of a part (a header, a footer, a note, a text box), for its layout: a tracked insertion of runs that
/// is not read run by run (`insertion_runs`; it holds a note's mark, as Word's tracked Insert Footnote writes the note, 425) gives its
/// runs, which lay out as they would outside it. A part is only laid out; nothing is written from its records.
fn part_children<'a, 'b>(kids: Vec<Node<'a, 'b>>) -> Vec<Node<'a, 'b>> {
    kids.into_iter()
        .flat_map(|kid| {
            let runs = elements(kid);
            if is_w(kid, "ins") && !runs.is_empty() && runs.iter().all(|run| is_w(*run, "r")) && insertion_runs(kid).is_none() {
                runs
            } else {
                vec![kid]
            }
        })
        .collect()
}

/// Whether the entry `node` of `tracked_hyperlink_runs` is another author's `w:del` (424), kept as it is.
pub(crate) fn is_kept_link_deletion(node: Node<'_, '_>) -> bool {
    is_w(node, "del")
}

/// The deletion of a run inside an insertion: its date, its `w:id`, and the removed text.
pub(crate) type InsertedDeletion = (String, Option<String>, String);

/// A run of plain text inside a `w:del` (its only content: `rPr` and `w:delText`).
fn is_plain_deleted_run(run: Node<'_, '_>) -> bool {
    elements(run)
        .into_iter()
        .enumerate()
        .all(|(index, child)| (is_w(child, "rPr") && index == 0) || (is_w(child, "delText") && !child.children().any(|c| c.is_element())))
}

/// The runs of a tracked insertion the model can edit (184, S4): plain `w:r` elements, and `w:del` elements of this
/// engine's author holding plain runs (Word writes its deletion inside another author's insertion, R5). Each run comes with
/// its deletion when it is one. `None` when the insertion holds anything else (a field, a picture, a marker, another
/// author's deletion): such an insertion stays a protected atom.
pub(crate) fn insertion_runs<'a, 'b>(insertion: Node<'a, 'b>) -> Option<Vec<(Node<'a, 'b>, Option<InsertedDeletion>)>> {
    let mut out = Vec::new();
    // Word's tracked paste of a link is a whole `HYPERLINK` field inside the insertion (413). The field's character and code
    // runs are runs of the insertion with no text, written as they are. Text typed inside the field splits the insertion (R5),
    // so a field may begin in one `w:ins` and end in the next.
    for child in elements(insertion) {
        if is_w(child, "r") && (is_plain_run(child) || is_field_run(child)) {
            out.push((child, None));
        } else if is_w(child, "del") && w_attr(child, "author") == Some(model::REVISION_AUTHOR) {
            let date = w_attr(child, "date").unwrap_or_default().to_string();
            let id = w_attr(child, "id").map(str::to_string);
            for run in elements(child) {
                if !is_w(run, "r") || !is_plain_deleted_run(run) {
                    return None;
                }
                let text: String = elements(run).into_iter().filter(|c| is_w(*c, "delText")).map(|t| direct_text(t)).collect();
                out.push((run, Some((date.clone(), id.clone(), text))));
            }
        } else {
            return None;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Whether `run` is a run of a field's characters or code: its `w:rPr` (first, if any) and one `w:fldChar`, or `w:instrText`
/// elements only. It has no text; the writer writes it as it is.
pub(crate) fn is_field_run(run: Node<'_, '_>) -> bool {
    let kids: Vec<Node<'_, '_>> = elements(run).into_iter().filter(|c| !is_w(*c, "rPr")).collect();
    let rpr_first = elements(run).into_iter().position(|c| is_w(c, "rPr")).is_none_or(|at| at == 0);
    let one_char = kids.len() == 1 && is_w(kids[0], "fldChar") && fld_char_kind(run).is_some() && elements(kids[0]).is_empty();
    let code = !kids.is_empty() && kids.iter().all(|c| is_w(*c, "instrText"));
    rpr_first && (one_char || code)
}

pub(crate) fn plain_run_text(run: Node<'_, '_>) -> String {
    let mut out = String::new();
    for child in elements(run) {
        if is_w(child, "t") {
            out.push_str(&direct_text(child));
        } else if is_w(child, "tab") {
            out.push('\t');
        } else if is_w(child, "br") && w_attr(child, "type") == Some("page") {
            // A page break is a form feed: the layout breaks the page there, and the writer writes the break again.
            out.push('\u{000C}');
        } else if is_w(child, "br") || is_w(child, "cr") {
            out.push('\n');
        }
    }
    out
}

fn contains_object(node: Node<'_, '_>) -> bool {
    node.descendants().any(|n| {
        is_w(n, "drawing")
            || is_w(n, "pict")
            || is_w(n, "object")
            || is_w(n, "sym")
            || is_w(n, "footnoteReference")
            || is_w(n, "endnoteReference")
            || is_ns(n, NS_M, "oMath")
            || is_ns(n, NS_M, "oMathPara")
    })
}

const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

/// Whether the engine draws the picture or the text box of a run: an inline picture (a `pic` graphic with a blip), or the
/// floating object `drawing::placed_object` reads (the `mc:AlternateContent` branch Word reads): a floating picture, a `wps`
/// shape or text box, or a VML text box. Other VML (`w:pict`) is not drawn.
fn drawn_object(run: Node<'_, '_>) -> bool {
    let graphic = |object: Node<'_, '_>, floating: bool| {
        object.descendants().filter(|g| is_ns(*g, NS_A, "graphicData")).any(|graphic| {
            let picture = graphic.attribute("uri") == Some(NS_PIC) && graphic.descendants().any(|b| is_ns(b, NS_A, "blip"));
            let shape = floating && graphic.attribute("uri") == Some(NS_WPS) && graphic.descendants().any(|s| is_ns(s, NS_WPS, "wsp"));
            // A SmartArt is drawn from its stored drawing, or kept as a box that is reported (`diagram::paint`).
            let diagram = graphic.attribute("uri") == Some(crate::diagram::NS_DGM);
            picture || shape || diagram
        })
    };
    let inline = run.descendants().filter(|n| is_ns(*n, NS_WP, "inline")).any(|object| graphic(object, false));
    // A rectangle `wps` shape in the line (word-layout-model.md §4.26).
    let shape_inline = crate::drawing::drawn_inline_shape(run);
    // A VML picture in the line (§4.22).
    let vml_inline = !run.descendants().any(|n| is_ns(n, NS_WP, "inline") || is_ns(n, NS_WP, "anchor"))
        && crate::drawing::vml_picture(run).is_some_and(|shape| !crate::drawing::vml_absolute(shape));
    inline
        || vml_inline
        || shape_inline
        || match crate::drawing::placed_object(run) {
            Some(crate::drawing::Placed::Anchor(anchor)) => graphic(anchor, true),
            Some(crate::drawing::Placed::Vml(_) | crate::drawing::Placed::VmlPicture(_)) => true,
            None => false,
        }
}

/// The size (EMU) and the asset of the inline picture of a run (a `wp:inline` with a picture) read from the package, for the
/// flow (`flow::InlinePicture`). `None` when the run has no such picture or its image is missing.
/// The `wp:effectExtent` of the inline picture of `run`: left, top, right, bottom in EMU, 0 for a missing or negative side (record 357).
pub(crate) fn inline_effect_extent(run: Node<'_, '_>) -> [i64; 4] {
    let effect = run.descendants().find(|n| is_ns(*n, NS_WP, "inline")).and_then(|inline| elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "effectExtent")));
    let Some(effect) = effect else { return [0; 4] };
    ["l", "t", "r", "b"].map(|side| effect.attribute(side).and_then(units::parse_int).unwrap_or(0).max(0))
}

pub(crate) fn inline_picture_of(run: Node<'_, '_>, rels: &BTreeMap<String, String>, read_part: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<(i64, i64, AssetRef)> {
    // Of an `mc:AlternateContent`, the branch Word reads (`drawing::chosen_branch`): an Office 2016 chart (`cx`) Choice gives its
    // Fallback picture, drawn at the same extent (bugs/docx-corpus-page-count-objects.md).
    let scope = match elements(run).into_iter().find(|n| is_ns(*n, NS_MC, "AlternateContent")) {
        Some(alternate) => crate::drawing::chosen_branch(alternate)?,
        None => run,
    };
    // A VML picture in the line (`w:pict` or `w:object`) is one too (word-layout-model.md §4.22 V1).
    let Some(inline) = scope.descendants().find(|n| is_ns(*n, NS_WP, "inline")) else { return crate::drawing::vml_inline_picture(scope, rels, read_part) };
    let extent = elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
    let cx = extent.attribute("cx").and_then(units::parse_int)?;
    let cy = extent.attribute("cy").and_then(units::parse_int)?;
    if cx <= 0 || cy <= 0 {
        return None;
    }
    let graphic = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
    // A SmartArt takes the room of its extent as a picture does (word-layout-model.md §4.35); `diagram::draw_inline` draws it.
    if graphic.attribute("uri") == Some(crate::diagram::NS_DGM) {
        return Some((cx, cy, crate::diagram::asset(inline)));
    }
    if graphic.attribute("uri") == Some(crate::chart::NS_CHART) {
        return match crate::chart::frame(graphic, rels, read_part)? {
            crate::chart::Frame::Supported { asset, .. } => Some((cx, cy, asset)),
            // Word draws every chart at its extent; one the engine does not draw keeps that box (`chart::draw_inline`).
            crate::chart::Frame::Unsupported => Some((cx, cy, crate::chart::undrawn_asset(graphic))),
        };
    }
    // A `wps` shape or text box takes the room of its extent in the line as a picture does (Word 16, word-layout-model.md §4.26,
    // record 381); `drawing::draw_inline_shapes` draws it there. A Strict file's `wp:wsp` is read as `wps:wsp` (`strict`, record 391).
    if graphic.attribute("uri") == Some(NS_WPS) && graphic.descendants().any(|s| is_ns(s, NS_WPS, "wsp")) {
        return Some((cx, cy, crate::drawing::shape_asset(inline)));
    }
    if graphic.attribute("uri") != Some(NS_PIC) {
        return None;
    }
    let blip = inline.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
    let part = rels.get(blip.attribute((NS_R, "embed"))?)?.clone();
    let bytes = read_part(&part)?;
    Some((cx, cy, AssetRef { sha256: sha256(&bytes), mime: mime_for(&part).to_string(), bytes: bytes.len() as u64 }))
}

fn placeholder_if_empty(text: String) -> String {
    if text.is_empty() {
        OBJECT_CHAR.to_string()
    } else {
        text
    }
}

/// Lower-case Roman numeral of `n` (1 is "i"): the number of an endnote reference.
pub(crate) fn roman_lower(mut n: u32) -> String {
    const DIGITS: [(u32, &str); 13] = [
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut out = String::new();
    for (value, digits) in DIGITS {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

/// Display text of a protected atom, and the informational diagnostic it carries (code, message).
/// The fields whose `fldChar` begin and end are both direct children of a paragraph, by child index (410b). A field nested in
/// another is listed too; a field that starts or ends in another paragraph is not.
fn field_spans(kids: &[Node<'_, '_>]) -> Vec<model::FieldSpan> {
    let mut open: Vec<model::FieldSpan> = Vec::new();
    let mut spans = Vec::new();
    for (index, child) in kids.iter().enumerate() {
        if !is_w(*child, "r") {
            continue;
        }
        let Some(kind) = elements(*child).into_iter().find(|c| is_w(*c, "fldChar")).and_then(|c| w_attr(c, "fldCharType")) else { continue };
        match kind {
            "begin" => open.push(model::FieldSpan { begin: index, separate: None, end: index }),
            "separate" => {
                if let Some(field) = open.last_mut() {
                    field.separate = Some(index);
                }
            }
            "end" => {
                if let Some(mut field) = open.pop() {
                    field.end = index;
                    spans.push(field);
                }
            }
            _ => {}
        }
    }
    spans
}

fn atom_display(child: Node<'_, '_>) -> (String, Option<(&'static str, String)>) {
    let key = qkey(child);
    let text = w_text(child);
    match key.as_str() {
        "w:r" => {
            // A page break run is a protected atom: the model keeps it, and the layout breaks the page where it stands (see `page_break`).
            if crate::page_break::is_break_run(child) {
                return (placeholder_if_empty(text), None);
            }
            if child.descendants().any(|n| is_w(n, "drawing") || is_w(n, "pict") || is_w(n, "object")) {
                let diagnostic = if is_floating(child) {
                    (diag::FLOATING_OBJECT_NOT_RENDERED, "floating picture kept in the package and not drawn".to_string())
                } else {
                    (diag::INLINE_IMAGE_PLACEHOLDER, "inline picture inside a text paragraph is drawn as a placeholder".to_string())
                };
                // The run's own text only: the text of a text box sits under its drawing and is not part of the line.
                let own: String = elements(child).into_iter().filter(|c| is_w(*c, "t")).map(|t| direct_text(t)).collect();
                return (placeholder_if_empty(own), Some(diagnostic));
            }
            if contains_object(child) {
                let diagnostic = (diag::PROTECTED_INLINE, "object kept as protected inline content".to_string());
                return (placeholder_if_empty(text), Some(diagnostic));
            }
            (text, None)
        }
        // An inserted picture or object shows as one, as a run of it does (a pasted picture with track changes on, 395). The text
        // of an inserted text box sits under its drawing (Word's tracked Insert Text Box, 425): the line holds the run's own text.
        "w:ins" | "w:moveTo" if child.descendants().any(|n| is_w(n, "drawing") || is_w(n, "pict") || is_w(n, "object")) => {
            let own: String = match object_run(child) {
                Some(run) => elements(run).into_iter().filter(|c| is_w(*c, "t")).map(|t| direct_text(t)).collect(),
                None => text,
            };
            (placeholder_if_empty(own), Some((diag::TRACKED_CHANGE, "inserted text is kept as protected inline content".to_string())))
        }
        "w:ins" | "w:moveTo" => (
            text,
            Some((diag::TRACKED_CHANGE, "inserted text is kept as protected inline content".to_string())),
        ),
        "w:del" | "w:moveFrom" => (
            String::new(),
            Some((diag::TRACKED_CHANGE, "deleted text is preserved and hidden in the accepted view".to_string())),
        ),
        "w:bookmarkStart" | "w:bookmarkEnd" | "w:commentRangeStart" | "w:commentRangeEnd" | "w:proofErr" | "w:permStart"
        | "w:permEnd" => (String::new(), None),
        // A break outside a run breaks the line (or the page) where it stands, as a run's break does (Word 16, body_level_cases.py
        // br_para; bugs/docx-body-level-break.md).
        "w:br" if w_attr(child, "type") == Some("page") => ("\u{000C}".to_string(), None),
        "w:br" => ("\n".to_string(), None),
        "mc:AlternateContent" => {
            let choice = elements(child)
                .into_iter()
                .filter(|n| is_ns(*n, NS_MC, "Choice"))
                .map(w_text)
                .find(|t| !t.is_empty());
            let fallback = elements(child)
                .into_iter()
                .filter(|n| is_ns(*n, NS_MC, "Fallback"))
                .map(w_text)
                .find(|t| !t.is_empty());
            // A floating object's text is its text box content: the box draws it, the line shows the placeholder only.
            let display = if is_floating(child) { OBJECT_CHAR.to_string() } else { placeholder_if_empty(choice.or(fallback).unwrap_or_default()) };
            if is_floating(child) {
                let message = "floating object in mc:AlternateContent kept in the package and not drawn".to_string();
                return (display, Some((diag::FLOATING_OBJECT_NOT_RENDERED, message)));
            }
            (display, Some((diag::PROTECTED_INLINE, "mc:AlternateContent is kept as protected inline content".to_string())))
        }
        "m:oMath" | "m:oMathPara" => {
            let math: String = child.descendants().filter(|n| is_ns(*n, NS_M, "t")).filter_map(|n| n.text()).collect();
            (
                placeholder_if_empty(math),
                Some((diag::PROTECTED_INLINE, "equation is kept as protected inline content".to_string())),
            )
        }
        _ => (text, Some((diag::PROTECTED_INLINE, format!("{key} is kept as protected inline content")))),
    }
}

/// Vertical-merge state of a cell in the original table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VMerge {
    None,
    Restart,
    Continue,
}

/// Cell layout computed before any content is parsed.
struct CellShape<'n, 'i> {
    node: Node<'n, 'i>,
    /// Path of the cell below its row: its child index, or the path through a cell-level content control.
    cell_path: Vec<usize>,
    start: usize,
    span: usize,
    vmerge: VMerge,
}

struct TableShape<'n, 'i> {
    grid: Vec<i64>,
    /// Per row: the row's path below the table (its child index, or the path through a row-level content control) and its cells.
    rows: Vec<(Vec<usize>, Vec<CellShape<'n, 'i>>)>,
    /// Per row: its empty grid columns before its first cell (`w:gridBefore`).
    befores: Vec<usize>,
    /// The table's own `w:tblBorders` edges (the table style's edges are added when the table is built).
    borders: TableBorderEdges,
    /// The table's default cell margins (`w:tblPr/w:tblCellMar`).
    margins: CellMargins,
    /// The table style (`w:tblStyle`) and the conditional-format switches Word reads from `w:tblLook` for the table style's cell
    /// shading and its run and paragraph formatting ([`TableLook::word_shading`]).
    look: TableLook,
}

impl<'a> Parser<'a> {
    fn parse_body(&mut self, t: &Tree<'_>, body: Node<'_, '_>, body_path: Vec<usize>) -> DltResult<Vec<Section>> {
        let children = flatten_blocks(body, &body_path, &mut self.sdt_wrappers);
        // Word takes the last body-level `w:sectPr` for the last section wherever it stands, and ignores the others (Word 16,
        // body_level_cases.py s_mid, s_mid_end, s_two; bugs/docx-body-sectpr-middle.md). The writer moves it to the end and
        // keeps the others where they are (`write.rs` `is_stray_at`).
        let last_sect = children.iter().rposition(|(child, _)| is_w(*child, "sectPr"));
        let mut body_sect = None;
        let mut sections = Vec::new();
        let mut blocks: Vec<FlowBlock> = Vec::new();
        for (index, (child, path)) in children.into_iter().enumerate() {
            if is_w(child, "sectPr") {
                if Some(index) == last_sect {
                    body_sect = Some((setup_from(child), path, has_page_borders(child)));
                }
                continue;
            }
            if is_stray(child) {
                continue;
            }
            if is_w(child, "p") {
                let (block, section_break) = self.parse_paragraph(t, child, path, None)?;
                blocks.push(block);
                if let Some(SectBreak { setup, path, has_page_borders }) = section_break {
                    let section = self.make_section(setup, std::mem::take(&mut blocks), Some(path), has_page_borders);
                    sections.push(section);
                }
            } else if is_w(child, "tbl") {
                blocks.push(self.parse_table(t, child, path)?);
            } else {
                let block = self.opaque_block(t, child, path);
                // A body-level mc:AlternateContent with an anchored drawing is a floating object: Word places it from
                // its anchor, not where the opaque block's placeholder is drawn.
                if let (true, FlowBlock::Opaque { id, .. }) = (is_ns(child, NS_MC, "AlternateContent") && is_floating(child), &block) {
                    let message = "floating object in a body-level mc:AlternateContent kept in the package and not drawn";
                    self.diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, message, Some(id)));
                }
                blocks.push(block);
            }
        }
        let section = match body_sect {
            Some((setup, path, has_borders)) => self.make_section(setup, blocks, Some(path), has_borders),
            None => self.make_section(word_template_setup(), blocks, None, false),
        };
        sections.push(section);
        Ok(sections)
    }

    fn make_section(&mut self, setup: PageSetup, blocks: Vec<FlowBlock>, sect_path: Option<Vec<usize>>, has_borders: bool) -> Section {
        let id = new_id();
        let section = Section { id: id.clone(), setup, blocks };
        self.records.insert(id.clone(), Rec::Section { sect: sect_path.clone(), like: None });
        // A body without a `w:sectPr` keeps its default setup under the empty path, so the writer can tell that it is
        // unchanged and write no `w:sectPr` (the default is not on the twip grid).
        self.section_by_path.insert(sect_path.unwrap_or_default(), model::canon_section(&section));
        if has_borders {
            self.diagnostics.push(diag::info(
                PAGE_BORDER_NOT_RENDERED,
                "page borders (w:pgBorders) of a kind the preview does not draw are preserved in the package",
                Some(&id),
            ));
        }
        section
    }

    /// Parses a paragraph. Returns the block and the section break when the paragraph carries a `w:sectPr`.
    /// `table` is the table style of the cell the paragraph is in (None outside a table).
    fn parse_paragraph(
        &mut self,
        t: &Tree<'_>,
        p: Node<'_, '_>,
        path: Vec<usize>,
        table: Option<&CellStyle<'_>>,
    ) -> DltResult<(FlowBlock, Option<SectBreak>)> {
        let kids = if self.part_mode { part_children(elements(p)) } else { elements(p) };
        let ppr_index = kids.iter().position(|n| is_w(*n, "pPr"));
        let ppr = ppr_index.map(|i| kids[i]);
        let mut section_break = None;
        if let (Some(ppr_node), Some(ppr_pos)) = (ppr, ppr_index) {
            let sect = elements(ppr_node).into_iter().enumerate().find(|(_, n)| is_w(*n, "sectPr"));
            if let Some((sect_index, sect_node)) = sect {
                let mut sect_path = path.clone();
                sect_path.push(ppr_pos);
                sect_path.push(sect_index);
                section_break = Some(SectBreak {
                    setup: setup_from(sect_node),
                    path: sect_path,
                    has_page_borders: has_page_borders(sect_node),
                });
            }
        }
        let pstyle = ppr
            .and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "pStyle")))
            .and_then(|c| w_attr(c, "val"))
            .map(str::to_string);
        if section_break.is_none() && !self.part_mode {
            if let Some(block) = self.try_image_paragraph(p, &path, ppr) {
                return Ok((block, None));
            }
        }

        let para_id = new_id();
        let direct_pp = ParaProps::parse(ppr);
        let mut format: ParagraphFormat = self.styles.para_format_in(pstyle.as_deref(), &direct_pp, table);
        // A list membership is a numbering reference above 0 (0 is no list). The list level gives the indents the
        // paragraph does not set itself, and the style chain gives the rest (`para_indents`). Without a `w:numId` of its own the
        // paragraph takes its style's list, at its own `w:ilvl` when it has one (Word 16, `style_list_cases.py`, bugs record 371).
        let list = match direct_list(ppr) {
            DirectList::Off => None,
            DirectList::Set => direct_pp.num,
            DirectList::Level(ilvl) => self.styles.para_list(pstyle.as_deref()).map(|(num_id, _)| (num_id, ilvl)),
            DirectList::Absent => self.styles.para_list(pstyle.as_deref()),
        }
        .filter(|(num_id, _)| *num_id > 0)
        .and_then(|(num_id, ilvl)| self.numbering.level(num_id, ilvl).map(|level| (num_id, ilvl, level)));
        let level_indents = list.as_ref().map(|(_, _, level)| LevelIndents { left: level.left, right: level.right, indent: level.indent });
        let ind = self.styles.para_indents_in(pstyle.as_deref(), &direct_pp, level_indents.as_ref(), table);
        format.left_indent = ind.left;
        format.right_indent = ind.right;
        format.indent = ind.indent;
        if let Some((_, ilvl, level)) = &list {
            let kind = level.fmt.kind();
            format.list = Some(ParagraphList { marker: marker_of(&kind, *ilvl, &level.text), kind, level: *ilvl });
        }
        if self.part_mode {
            let tabs = self.styles.para_tabs(pstyle.as_deref(), &direct_pp);
            if tabs != designllm_flow::TabSet::default() {
                self.part_tabs.insert(para_id.clone(), tabs);
            }
            let left = direct_pp
                .left
                .or(level_indents.as_ref().and_then(|l| l.left))
                .or_else(|| self.styles.para_left_in(pstyle.as_deref(), &ParaProps::default(), table));
            if let Some(left) = left {
                self.part_left.insert(para_id.clone(), left);
            }
        }
        let mut runs: Vec<TextRun> = Vec::new();
        let mut atoms: Vec<AtomRec> = Vec::new();
        // How many atoms of each element name the paragraph has so far (the occurrence of the next one).
        let mut atom_counts: BTreeMap<String, u32> = BTreeMap::new();
        // Zero-width markers are not model runs (flow counts every protected run as one grapheme).
        // They are written back at their original place, before the next run or after the last one.
        let mut pending_lead: Vec<usize> = Vec::new();
        // The comment range starts and ends among `pending_lead` (see `Rec::Run::range_starts`).
        let mut pending_range_starts: Vec<usize> = Vec::new();
        let mut pending_range_ends: Vec<usize> = Vec::new();
        let marks = if self.part_mode { field_marks(&kids) } else { BTreeMap::new() };
        for (index, child) in kids.iter().enumerate() {
            if is_w(*child, "pPr") {
                continue;
            }
            let mark = marks.get(&index).copied();
            if mark == Some(FieldMark::Hide) {
                continue;
            }
            if self.part_mode && is_w(*child, "fldSimple") {
                if let Some(token) = w_attr(*child, "instr").and_then(field_token) {
                    let run_id = new_id();
                    let rpr = elements(*child).into_iter().find(|n| is_w(*n, "r")).and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rPr")));
                    let direct = RunProps::parse(rpr, &self.styles.theme);
                    let style = self.styles.run_style_in(pstyle.as_deref(), None, &direct, table);
                    if run_hidden(self.styles, pstyle.as_deref(), rpr, table) {
                        self.hidden.runs.insert(run_id.clone());
                    }
                    runs.push(TextRun { style, ..TextRun::new(run_id, token.to_string()) });
                    continue;
                }
            }
            let key = qkey(*child);
            if is_w(*child, "r") && is_plain_run(*child) {
                let run_id = new_id();
                let rpr = elements(*child).into_iter().find(|n| is_w(*n, "rPr"));
                let direct = RunProps::parse(rpr, &self.styles.theme);
                let rstyle = rpr
                    .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                    .and_then(|c| w_attr(c, "val"))
                    .map(str::to_string);
                let names: BTreeSet<String> = direct.direct();
                let text = match mark {
                    Some(FieldMark::Show(token)) => token.to_string(),
                    _ => plain_run_text(*child),
                };
                let style = self.styles.run_style_for_text(pstyle.as_deref(), rstyle.as_deref(), &direct, table, &text);
                if run_hidden(self.styles, pstyle.as_deref(), rpr, table) {
                    self.hidden.runs.insert(run_id.clone());
                }
                runs.push(TextRun { style, ..TextRun::new(run_id.clone(), text) });
                let lead = std::mem::take(&mut pending_lead);
                let range_starts = std::mem::take(&mut pending_range_starts);
                let range_ends = std::mem::take(&mut pending_range_ends);
                self.records.insert(run_id, Rec::Run { origin: Some(index), atom: false, direct: names, rstyle, lead, range_starts, range_ends, revision: None, note: None, link: None, from: None });
                continue;
            }
            // A link of plain runs is read run by run, each in its own formatting (353); the save writes them back inside the link.
            if is_w(*child, "hyperlink") && mark.is_none() {
                if let Some(inner) = tracked_hyperlink_runs(*child) {
                    for (link_index, (run, track)) in inner.into_iter().enumerate() {
                        let rpr = elements(run).into_iter().find(|n| is_w(*n, "rPr"));
                        let direct = RunProps::parse(rpr, &self.styles.theme);
                        let rstyle = rpr
                            .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                            .and_then(|c| w_attr(c, "val"))
                            .map(str::to_string);
                        // A run of a tracked change inside the link (418, 424): a deletion shows nothing and keeps its text; a run of
                        // another author's insertion is that insertion's (its source), as in the paragraph (184).
                        let date = track.and_then(|change| w_attr(change, "date")).unwrap_or_default().to_string();
                        // The source of a link's run names its `w:ins` by its index among the link's children: the save writes the
                        // runs of one `w:ins` in one (`Writer::link_groups`).
                        let link_kids = elements(*child);
                        let source_of = |change| Source {
                            id: w_attr(change, "id").map(str::to_string),
                            author: w_attr(change, "author").unwrap_or_default().to_string(),
                            date: w_attr(change, "date").unwrap_or_default().to_string(),
                            child: link_kids.iter().position(|kid| *kid == change).unwrap_or(link_index),
                        };
                        let kept_deletion = is_kept_link_deletion(run);
                        let (text, revision) = match track {
                            Some(_) if kept_deletion => (String::new(), None),
                            Some(change) if is_w(change, "del") => {
                                let removed: String = elements(run).into_iter().filter(|c| is_w(*c, "delText")).map(|t| direct_text(t)).collect();
                                let id = w_attr(change, "id").map(str::to_string);
                                let within = change.parent_element().filter(|parent| is_w(*parent, "ins")).map(source_of);
                                (String::new(), Some(Revision::Deleted { date, text: removed, within, id }))
                            }
                            Some(change) if w_attr(change, "author") == Some(model::REVISION_AUTHOR) => {
                                (plain_run_text(run), Some(Revision::Inserted { date, author: model::REVISION_AUTHOR.to_string(), source: None }))
                            }
                            Some(change) => {
                                let source = source_of(change);
                                (plain_run_text(run), Some(Revision::Inserted { date, author: source.author.clone(), source: Some(source) }))
                            }
                            None => (plain_run_text(run), None),
                        };
                        let style = self.styles.run_style_for_text(pstyle.as_deref(), rstyle.as_deref(), &direct, table, &text);
                        let run_id = new_id();
                        if run_hidden(self.styles, pstyle.as_deref(), rpr, table) {
                            self.hidden.runs.insert(run_id.clone());
                        }
                        runs.push(TextRun { style, ..TextRun::new(run_id.clone(), text) });
                        let lead = std::mem::take(&mut pending_lead);
                        let range_starts = std::mem::take(&mut pending_range_starts);
                        let range_ends = std::mem::take(&mut pending_range_ends);
                        self.records.insert(
                            run_id,
                            Rec::Run {
                                origin: Some(index),
                                // Another author's `w:del` (424) is an atom that shows nothing; the save writes it as it is.
                                atom: kept_deletion,
                                direct: direct.direct(),
                                rstyle,
                                lead,
                                range_starts,
                                range_ends,
                                revision,
                                note: None,
                                link: Some(link_index),
                                from: None,
                            },
                        );
                    }
                    continue;
                }
            }
            // A tracked insertion of plain runs is edited run by run (184, S4): its runs are model runs whose source is the
            // insertion. Other insertions stay protected atoms.
            if is_w(*child, "ins") {
                if let Some(inner) = insertion_runs(*child) {
                    let (ins_id, ins_author, ins_date) = (
                        w_attr(*child, "id").map(str::to_string),
                        w_attr(*child, "author").unwrap_or_default().to_string(),
                        w_attr(*child, "date").unwrap_or_default().to_string(),
                    );
                    for (child_index, (run, deleted)) in inner.into_iter().enumerate() {
                        let rpr = elements(run).into_iter().find(|n| is_w(*n, "rPr"));
                        let direct = RunProps::parse(rpr, &self.styles.theme);
                        let rstyle = rpr
                            .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                            .and_then(|c| w_attr(c, "val"))
                            .map(str::to_string);
                        let names: BTreeSet<String> = direct.direct();
                        let source = Source { id: ins_id.clone(), author: ins_author.clone(), date: ins_date.clone(), child: child_index };
                        let (text, revision) = match deleted {
                            Some((date, id, removed)) => (String::new(), Revision::Deleted { date, text: removed, within: Some(source), id }),
                            None => (
                                plain_run_text(run),
                                Revision::Inserted { date: ins_date.clone(), author: ins_author.clone(), source: Some(source) },
                            ),
                        };
                        let style = self.styles.run_style_for_text(pstyle.as_deref(), rstyle.as_deref(), &direct, table, &text);
                        let run_id = new_id();
                        if run_hidden(self.styles, pstyle.as_deref(), rpr, table) {
                            self.hidden.runs.insert(run_id.clone());
                        }
                        runs.push(TextRun { style, ..TextRun::new(run_id.clone(), text) });
                        let lead = std::mem::take(&mut pending_lead);
                        let range_starts = std::mem::take(&mut pending_range_starts);
                        let range_ends = std::mem::take(&mut pending_range_ends);
                        self.records.insert(
                            run_id,
                            Rec::Run { origin: Some(index), atom: false, direct: names, rstyle, lead, range_starts, range_ends, revision: Some(revision), note: None, link: None, from: None },
                        );
                    }
                    continue;
                }
            }
            let count = atom_counts.entry(key.clone()).or_insert(0);
            let occ = *count;
            *count += 1;
            let sha = sha256(t.raw(&t.span(*child)));
            atoms.push(AtomRec { qname: key, occ, sha });
            // A tracked change keeps the markers inside it (Word puts a comment's range and reference inside a deletion), so
            // they are atoms of the paragraph after the change, in document order, as they are when they stand in the paragraph.
            if is_w(*child, "ins") || is_w(*child, "del") {
                for nested in elements(*child).into_iter().filter(|n| is_tracked_marker(*n)) {
                    let nested_key = qkey(nested);
                    let count = atom_counts.entry(nested_key.clone()).or_insert(0);
                    let occ = *count;
                    *count += 1;
                    atoms.push(AtomRec { qname: nested_key, occ, sha: sha256(t.raw(&t.span(nested))) });
                }
            }
            let (display, diagnostic) = atom_display(*child);
            // A reference with a custom mark (`w:customMarkFollows`) shows nothing: the runs after it are the mark (Word 16,
            // word-story-props-model.md §2.5). It stays as a hidden run of a word joiner, which places its note; it takes no number
            // (`custom_num*`: the numbered note after it is 1).
            let custom_mark = custom_mark_reference(*child);
            // A note reference inside a tracked insertion (Word's tracked Insert Footnote, 425) is read as the reference is: the
            // `w:ins` is the atom, kept as it is, and its run gives the number and the style.
            let note_run = if is_w(*child, "r") { Some(*child) } else { tracked_note_reference(*child) };
            // A numbered footnote or endnote reference is marked in its record: an inserted note renumbers the ones of its kind
            // after it.
            let numbered_note = if custom_mark || note_run.is_none() {
                None
            } else if child.descendants().any(|n| is_w(n, "footnoteReference")) {
                Some(crate::model::Footnote::Kept)
            } else if child.descendants().any(|n| is_w(n, "endnoteReference")) {
                Some(crate::model::Footnote::EndnoteKept)
            } else {
                None
            };
            // A footnote or endnote reference shows its number, as a superscript run (the run keeps its own bytes on save).
            // Word numbers footnotes 1, 2, ... and endnotes i, ii, ... (the defaults when no number format is declared).
            let (display, diagnostic) = if custom_mark {
                ("\u{2060}".to_owned(), None)
            } else if note_run.is_some() && child.descendants().any(|n| is_w(n, "footnoteReference")) {
                self.footnote_refs += 1;
                (self.footnote_refs.to_string(), None)
            } else if note_run.is_some() && child.descendants().any(|n| is_w(n, "endnoteReference")) {
                self.endnote_refs += 1;
                (roman_lower(self.endnote_refs), None)
            } else if is_w(*child, "r") && child.descendants().any(|n| is_w(n, "footnoteRef") || is_w(n, "endnoteRef")) {
                // The mark that opens a note shows the number of its reference in the body.
                (self.current_note.as_ref().and_then(|key| self.note_numbers.get(key)).cloned().unwrap_or_default(), None)
            } else {
                (display, diagnostic)
            };
            if display.is_empty() {
                pending_lead.push(index);
                if is_w(*child, "commentRangeStart") {
                    pending_range_starts.push(index);
                } else if is_w(*child, "commentRangeEnd") {
                    pending_range_ends.push(index);
                }
                if let Some((code, message)) = diagnostic {
                    self.diagnostics.push(diag::info(code, message, Some(&para_id)));
                }
                continue;
            }
            let run_id = new_id();
            if is_w(*child, "r") {
                self.part_object(*child, &run_id);
            }
            // A picture or text box the engine draws is not reported as a placeholder (see `drawn_object`).
            let drawn = is_w(*child, "r") && (drawn_object(*child) || crate::chart::supported_in_run(*child, self.rels, self.read_part));
            if drawn {
                self.store_blips(*child);
            }
            if let Some((code, message)) = diagnostic.filter(|_| !drawn) {
                self.diagnostics.push(diag::info(code, message, Some(&run_id)));
            }
            // The atom shows with the run style of its own `w:r` (a picture's run keeps its size and colour), not the
            // contract default.
            let atom_rpr = note_run.and_then(|run| elements(run).into_iter().find(|n| is_w(*n, "rPr")));
            let atom_direct = RunProps::parse(atom_rpr, &self.styles.theme);
            let atom_rstyle = atom_rpr
                .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                .and_then(|c| w_attr(c, "val"));
            let mut style = self.styles.run_style_in(pstyle.as_deref(), atom_rstyle, &atom_direct, table);
            // A note reference takes no space from East Asian text on either side (Word 16, word-story-props-model.md §2.2).
            let note_reference = note_run.is_some()
                && elements(note_run.unwrap_or(*child)).into_iter().any(|n| ["footnoteReference", "endnoteReference", "footnoteRef", "endnoteRef"].iter().any(|name| is_w(n, name)));
            if let Some(shaping) = style.shaping.as_mut().filter(|_| note_reference) {
                shaping.east_asian_letter_spacing = false;
                shaping.east_asian_digit_spacing = false;
            }
            if custom_mark || (note_run.is_some() && run_hidden(self.styles, pstyle.as_deref(), atom_rpr, table)) {
                self.hidden.runs.insert(run_id.clone());
            }
            runs.push(TextRun { protected: true, style, ..TextRun::new(run_id.clone(), display) });
            let lead = std::mem::take(&mut pending_lead);
            let range_starts = std::mem::take(&mut pending_range_starts);
            let range_ends = std::mem::take(&mut pending_range_ends);
            self.records.insert(
                run_id,
                Rec::Run {
                    origin: Some(index),
                    atom: true,
                    direct: atom_direct.direct(),
                    rstyle: atom_rstyle.map(str::to_string),
                    lead,
                    range_starts,
                    range_ends,
                    revision: None,
                    note: numbered_note,
                    link: None,
                    from: None,
                },
            );
        }

        if mark_line_possible(&runs, &self.hidden.runs) {
            self.marks.insert(para_id.clone(), mark_style(self.styles, pstyle.as_deref(), ppr, table));
        }
        if mark_hidden(self.styles, pstyle.as_deref(), ppr, table) {
            self.hidden.marks.insert(para_id.clone());
        }
        // A list paragraph of a header, footer or note shows its marker as one of the body does (`engine::list_marker_map`); the
        // part's lists count on their own.
        if let (true, Some((num_id, ilvl, _))) = (self.part_mode, &list) {
            if let Some((text, level)) = self.part_counters.next(self.numbering, *num_id, *ilvl) {
                let style = crate::numbering::marker_style(&level, runs.first().map(|run| run.style.clone()).unwrap_or_default());
                self.part_markers.insert(para_id.clone(), designllm_flow::ListMarker { text, style, line_font: crate::numbering::marker_line_font(&level) });
                self.part_layouts.insert(para_id.clone(), crate::numbering::list_layout(&level, ppr));
            }
        }
        // A part's paragraph: how it breaks and spreads its lines, from its own properties and its runs' (`engine::StoryBreaks`).
        if self.part_mode {
            // Its `w:autoSpaceDE` and `w:autoSpaceDN` (the body's are `engine::east_asian_spacing`'s, word-story-props-model.md §2.3).
            let (letters, digits) = self.styles.para_east_asian_spacing(pstyle.as_deref(), &direct_pp);
            crate::engine::set_auto_spacing(&mut runs, letters, digits);
            self.part_breaks.paragraphs.insert(para_id.clone(), self.styles.para_word_breaks(pstyle.as_deref(), &direct_pp));
            if self.styles.para_distribute(pstyle.as_deref(), &direct_pp) {
                self.part_breaks.distributed.insert(para_id.clone());
            }
            for run in &runs {
                let Some(Rec::Run { origin, rstyle, link, .. }) = self.records.get(&run.id) else { continue };
                // A link's run takes the properties of its own `w:r` (353).
                let node = origin.and_then(|index| kids.get(index).copied());
                let node = match (node, link) {
                    (Some(node), Some(k)) => hyperlink_runs(node).and_then(|inner| inner.get(*k).copied()),
                    (node, _) => node,
                };
                let rpr = node.and_then(|node| node.descendants().find(|n| is_w(*n, "rPr")));
                let lang = self.styles.run_east_asian_lang(pstyle.as_deref(), rstyle.as_deref(), &RunProps::parse(rpr, &self.styles.theme));
                if lang != designllm_flow::EastAsianLang::Korean {
                    self.part_breaks.langs.insert(run.id.clone(), lang);
                }
            }
        }
        // A data-bound control shows its bound value (Word fills it on open): the first run takes it, the others show nothing.
        if let Some(value) = self.bound_text.get(&path) {
            let plain = |run: &TextRun| !run.protected && matches!(self.records.get(&run.id), Some(Rec::Run { atom: false, revision: None, link: None, .. }));
            if runs.iter().all(plain) && atoms.is_empty() {
                for (i, run) in runs.iter_mut().enumerate() {
                    run.text = if i == 0 { value.clone() } else { String::new() };
                }
            }
        }
        let paragraph = Paragraph { id: para_id.clone(), runs, style_ref: pstyle, format };
        self.records.insert(
            para_id.clone(),
            Rec::Paragraph {
                path: Some(path.clone()),
                direct: direct_pp.direct(),
                tail: pending_lead,
                revision: None,
                list: list.as_ref().map(|(num_id, _, _)| ListRef {
                    num_id: *num_id,
                    created: None,
                    indents: level_indents.clone().unwrap_or_default(),
                }),
                split_from: None,
                fresh_mark: false,
                format_change: None,
                fields: field_spans(&kids),
                deleted: Vec::new(),
                tracked_deleted: Vec::new(),
                bookmarks: kids.iter().enumerate().filter(|(_, k)| is_w(**k, "bookmarkStart") || is_w(**k, "bookmarkEnd")).map(|(i, _)| i).collect(),
            },
        );
        if !atoms.is_empty() {
            self.atoms.insert(para_id, atoms);
        }
        let block = FlowBlock::Paragraph(paragraph);
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        Ok((block, section_break))
    }

    /// Records the picture of the run `run` of a header or footer part (`part_rels` set): inside its line, or anchored.
    fn part_object(&mut self, run: Node<'_, '_>, run_id: &Id) {
        let Some(part_rels) = self.part_rels else { return };
        if let Some((width, height, asset)) = inline_picture_of(run, part_rels, self.read_part) {
            self.part_pictures.insert(run_id.clone(), designllm_flow::InlinePicture { width, height, asset, descent: 0, effect: inline_effect_extent(run) });
        } else if crate::drawing::placed_object(run).is_some() {
            self.part_anchor_runs.insert(run_id.clone());
            if let Some(anchor) = crate::drawing::part_anchor(run, run_id, part_rels, self.read_part) {
                self.part_anchors.insert(run_id.clone(), anchor);
            }
        }
    }

    /// A paragraph whose only content is one inline picture (no text, no other children) becomes a picture block.
    /// Keeps the bytes of the pictures a drawn run shows, so the asset store has them (see [`drawn_object`]).
    fn store_blips(&mut self, run: Node<'_, '_>) {
        // DrawingML pictures (`a:blip r:embed`) and VML ones (`v:imagedata r:id`, `o:relid`).
        let vml = |n: &Node<'_, '_>| n.tag_name().namespace() == Some("urn:schemas-microsoft-com:vml") && n.tag_name().name() == "imagedata";
        for blip in run.descendants().filter(|n| is_ns(*n, NS_A, "blip") || vml(n)) {
            let rel_id = if vml(&blip) {
                blip.attribute((NS_R, "id")).or_else(|| blip.attribute(("urn:schemas-microsoft-com:office:office", "relid")))
            } else {
                blip.attribute((NS_R, "embed"))
            };
            let Some(rel_id) = rel_id else { continue };
            let Some(part) = self.rels.get(rel_id).cloned() else { continue };
            let Some(bytes) = (self.read_part)(&part) else { continue };
            let sha = sha256(&bytes);
            let mime = mime_for(&part).to_string();
            self.image_bytes.entry(sha).or_insert((mime, bytes));
        }
    }

    fn try_image_paragraph(&mut self, p: Node<'_, '_>, path: &[usize], ppr: Option<Node<'_, '_>>) -> Option<FlowBlock> {
        let content: Vec<Node<'_, '_>> = elements(p).into_iter().filter(|n| !is_w(*n, "pPr")).collect();
        if content.len() != 1 || !is_w(content[0], "r") {
            return None;
        }
        let run_children = elements(content[0]);
        if run_children.iter().enumerate().any(|(i, n)| is_w(*n, "rPr") && i != 0) {
            return None;
        }
        let drawings: Vec<Node<'_, '_>> = run_children.iter().copied().filter(|n| !is_w(*n, "rPr")).collect();
        if drawings.len() != 1 || !is_w(drawings[0], "drawing") {
            return None;
        }
        let drawing = drawings[0];
        let inline = elements(drawing).into_iter().find(|n| is_ns(*n, NS_WP, "inline"))?;
        let extent = elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
        let cx = extent.attribute("cx").and_then(units::parse_int)?;
        let cy = extent.attribute("cy").and_then(units::parse_int)?;
        if cx <= 0 || cy <= 0 {
            return None;
        }
        let graphic = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
        if graphic.attribute("uri") != Some(NS_PIC) {
            return None;
        }
        let blip = inline.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
        let rel_id = blip.attribute((NS_R, "embed"))?;
        let part = self.rels.get(rel_id)?.clone();
        let bytes = (self.read_part)(&part)?;
        let sha = sha256(&bytes);
        let mime = mime_for(&part).to_string();
        let asset = AssetRef { sha256: sha.clone(), mime: mime.clone(), bytes: bytes.len() as u64 };
        let descr = inline
            .descendants()
            .find(|n| is_ns(*n, NS_WP, "docPr"))
            .and_then(|n| n.attribute("descr"))
            .map(str::to_string);
        let original = OriginalPicture {
            sha: sha.clone(), rel_id: rel_id.to_string(), part: part.clone(), descr: descr.clone(), replace_problem: replace_problem(inline),
        };
        self.pictures.insert(path.to_vec(), original);
        self.image_bytes.entry(sha).or_insert((mime, bytes));
        let align = ppr
            .and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "jc")))
            .and_then(|c| w_attr(c, "val"))
            .unwrap_or("left")
            .to_string();
        let id = new_id();
        let node = designllm_contracts::Node {
            id: id.clone(),
            kind: NodeKind::Image,
            bounds: Rect { x: 0, y: 0, width: cx, height: cy },
            text: descr.unwrap_or_default(),
            style: Style { align, ..Style::default() },
            asset: Some(asset),
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: BTreeMap::new(),
            ext: Default::default(),
        };
        let block = FlowBlock::Image(node);
        self.records.insert(id, Rec::Image { path: Some(path.to_vec()) });
        self.canon_by_path.insert(path.to_vec(), model::canon_block(&block, true));
        Some(block)
    }

    fn opaque_block(&mut self, t: &Tree<'_>, node: Node<'_, '_>, path: Vec<usize>) -> FlowBlock {
        let id = new_id();
        let label = qkey(node);
        let sha = sha256(t.raw(&t.span(node)));
        self.atoms.insert(id.clone(), vec![AtomRec { qname: label.clone(), occ: 1, sha }]);
        self.records.insert(id.clone(), Rec::Opaque { path: path.clone() });
        self.diagnostics.push(diag::info(diag::PROTECTED_BLOCK, format!("{label} is kept as an opaque block"), Some(&id)));
        let block = FlowBlock::Opaque { id, label };
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        block
    }

    fn parse_table(&mut self, t: &Tree<'_>, tbl: Node<'_, '_>, path: Vec<usize>) -> DltResult<FlowBlock> {
        const MAX_TABLE_NESTING: u8 = 32;
        if self.table_depth >= MAX_TABLE_NESTING {
            return Ok(self.opaque_block(t, tbl, path));
        }
        match table_shape(tbl) {
            Ok(shape) => {
                self.table_depth += 1;
                let res = self.build_table(t, path, shape);
                self.table_depth -= 1;
                res
            }
            Err(reason) => {
                let id = new_id();
                let sha = sha256(t.raw(&t.span(tbl)));
                self.atoms.insert(id.clone(), vec![AtomRec { qname: "w:tbl".into(), occ: 1, sha }]);
                self.records.insert(id.clone(), Rec::Opaque { path: path.clone() });
                self.diagnostics.push(diag::info(
                    diag::IRREGULAR_TABLE,
                    format!("table kept as an opaque block: {reason}"),
                    Some(&id),
                ));
                let block = FlowBlock::Opaque { id, label: "w:tbl".into() };
                self.canon_by_path.insert(path, model::canon_block(&block, true));
                Ok(block)
            }
        }
    }

    fn build_table(&mut self, t: &Tree<'_>, path: Vec<usize>, shape: TableShape<'_, '_>) -> DltResult<FlowBlock> {
        let mut rows: Vec<Vec<TableCell>> = Vec::new();
        let row_spans = row_span_table(&shape);
        // The place of each model cell. A cell covered by a vertical merge from above has no model cell.
        let spans: Vec<Vec<(usize, usize)>> = shape
            .rows
            .iter()
            .enumerate()
            .map(|(r, (_, cells))| {
                let before = (shape.befores[r] > 0).then_some((shape.befores[r], 1));
                before
                    .into_iter()
                    .chain(cells.iter().enumerate().filter(|(_, cell)| cell.vmerge != VMerge::Continue).map(|(i, cell)| (cell.span, row_spans[r][i] as usize)))
                    .collect()
            })
            .collect();
        let places = table_places(&spans, shape.grid.len());
        let styles = self.styles;
        for (row_index, (tr_rel_path, cells)) in shape.rows.iter().enumerate() {
            let mut tr_path = path.clone();
            tr_path.extend(tr_rel_path);
            let mut row = Vec::new();
            let mut model_cell = 0;
            if shape.befores[row_index] > 0 {
                // The empty grid columns before the row's cells: a cell without content that the writer leaves out.
                row.push(TableCell {
                    fill: None,
                    vertical_align: None,
                    padding: CellPadding::default(),
                    id: new_id(),
                    blocks: Vec::new(),
                    column_span: shape.befores[row_index] as u32,
                    row_span: 1,
                });
                model_cell = 1;
            }
            for (cell_index, cell) in cells.iter().enumerate() {
                if cell.vmerge == VMerge::Continue {
                    // Covered by the cell above: no model cell (flow uses HTML-style spans). The XML is kept
                    // by the writer through the original row.
                    continue;
                }
                let place = places[row_index][model_cell];
                let table_style = styles.table_style_at(&shape.look, place);
                model_cell += 1;
                let mut cell_path = tr_path.clone();
                cell_path.extend(&cell.cell_path);
                let mut blocks = Vec::new();
                for (child, child_path) in flatten_blocks(cell.node, &cell_path, &mut self.sdt_wrappers) {
                    if is_w(child, "tcPr") || is_stray(child) {
                        continue;
                    }
                    if is_w(child, "p") {
                        // A section break inside a table cell has no model; its w:sectPr stays in the XML.
                        let (block, _) = self.parse_paragraph(t, child, child_path, Some(&table_style))?;
                        blocks.push(block);
                    } else if is_w(child, "tbl") {
                        blocks.push(self.parse_table(t, child, child_path)?);
                    } else {
                        blocks.push(self.opaque_block(t, child, child_path));
                    }
                }
                let tcpr = elements(cell.node).into_iter().find(|n| is_w(*n, "tcPr"));
                let child = |name: &str| tcpr.and_then(|pr| elements(pr).into_iter().find(|n| is_w(*n, name)));
                let fill = styles.cell_fill(child("shd").map(Shading::parse).as_ref(), &shape.look, place);
                let vertical_align = child("vAlign")
                    .and_then(|n| w_attr(n, "val"))
                    .and_then(|val| match val {
                        "center" => Some("center"),
                        "bottom" => Some("bottom"),
                        _ => None,
                    })
                    .map(str::to_string);
                let padding = CellMargins::padding_of(CellMargins::read(child("tcMar")), shape.margins, styles.table_cell_margins(shape.look.style.as_deref()));
                row.push(TableCell {
                    fill,
                    vertical_align,
                    padding,
                    id: new_id(),
                    blocks,
                    column_span: cell.span as u32,
                    row_span: row_spans[row_index][cell_index],
                });
            }
            rows.push(row);
        }
        let style = table_border_style(self.styles.table_border_line(shape.look.style.as_deref(), &shape.borders));
        let table = Table { id: new_id(), column_widths: shape.grid.clone(), rows, style };
        let hidden = shape.rows.iter().any(|(_, cells)| cells.iter().any(|c| c.vmerge == VMerge::Continue));
        self.records.insert(table.id.clone(), Rec::Table { path: Some(path.clone()), hidden, look: Some(shape.look.clone()) });
        let block = FlowBlock::Table(table);
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        Ok(block)
    }
}

/// Validates the grid, cell spans, and vertical merges without parsing content. Returns the grid widths
/// (EMU) and the cells of every row, or the reason the table cannot be modelled.
fn table_shape<'n, 'i>(tbl: Node<'n, 'i>) -> Result<TableShape<'n, 'i>, String> {
    let mut grid = Vec::new();
    match elements(tbl).into_iter().find(|n| is_w(*n, "tblGrid")) {
        Some(grid_node) => {
            // The former grid of a tracked change (Word writes it beside changes of cells) is no column.
            for col in elements(grid_node).into_iter().filter(|n| !is_w(*n, "tblGridChange")) {
                if !is_w(col, "gridCol") {
                    return Err("unexpected child of w:tblGrid".into());
                }
                let twips = w_attr(col, "w").and_then(units::parse_int).ok_or("gridCol without a width")?;
                grid.push(units::twips_to_emu(twips).map_err(|_| "grid width overflows".to_string())?);
            }
            // A grid with fewer columns than a row covers: Word builds the grid from the cells as for a table without one, and
            // writes that grid on save (table_grid_cases.py K, L; bugs/docx-table-short-grid.md).
            if let Some(derived) = derived_grid(tbl).ok().filter(|derived| derived.len() > grid.len()) {
                grid = derived.into_iter().map(units::twips_to_emu).collect::<Result<_, _>>().map_err(|_| "grid width overflows".to_string())?;
            }
        }
        // Word builds the grid from the cells' widths and writes it on save; the writer adds it.
        None => {
            for twips in derived_grid(tbl)? {
                grid.push(units::twips_to_emu(twips).map_err(|_| "grid width overflows".to_string())?);
            }
        }
    }
    const MAX_DOCX_TABLE_COLS: usize = 1_024;
    if grid.is_empty() {
        return Err("empty grid".into());
    }
    if grid.len() > MAX_DOCX_TABLE_COLS {
        return Err(format!("table exceeds maximum column count ({MAX_DOCX_TABLE_COLS})"));
    }
    if elements(tbl).into_iter().any(|c| !(is_w(c, "tr") || is_w(c, "tblPr") || is_w(c, "tblGrid") || row_sdt_content(c).is_some() || is_table_marker(c))) {
        return Err("unexpected child of w:tbl".into());
    }
    let mut rows = Vec::new();
    let mut befores = Vec::new();
    for (row_path, tr) in table_rows(tbl) {
        let mut cells = Vec::new();
        // A row may leave grid columns empty before its first cell and after its last (`w:gridBefore`, `w:gridAfter`, or fewer
        // cells than the grid): Word draws no cell there. The model holds the columns before as an empty cell the writer leaves
        // out (`write.rs` `Writer::row`), and the columns after as a row with fewer cells.
        let before = grid_skip(tr, "gridBefore");
        if before >= grid.len() {
            return Err(format!("w:gridBefore {before} leaves no grid column of {} for the row's cells", grid.len()));
        }
        let mut column = before;
        for (cell_path, tc) in row_children(tr) {
            if is_w(tc, "trPr") || is_w(tc, "tblPrEx") || is_table_marker(tc) {
                continue;
            }
            if !is_w(tc, "tc") {
                return Err("unexpected child of w:tr".into());
            }
            let tcpr = elements(tc).into_iter().find(|n| is_w(*n, "tcPr"));
            let span = tcpr
                .and_then(|p| elements(p).into_iter().find(|n| is_w(*n, "gridSpan")))
                .and_then(|n| w_attr(n, "val").and_then(units::parse_int))
                .unwrap_or(1);
            if span < 1 || span as usize > MAX_DOCX_TABLE_COLS {
                return Err("gridSpan out of supported range".into());
            }
            let vmerge = match tcpr.and_then(|p| elements(p).into_iter().find(|n| is_w(*n, "vMerge"))) {
                None => VMerge::None,
                Some(node) => match w_attr(node, "val") {
                    Some("restart") => VMerge::Restart,
                    _ => VMerge::Continue,
                },
            };
            if !elements(tc).into_iter().any(|n| !is_w(n, "tcPr")) {
                return Err("cell without block content".into());
            }
            let next_column = column.checked_add(span as usize).ok_or_else(|| "column span overflow".to_string())?;
            if next_column > grid.len() {
                return Err(format!("row exceeds grid columns ({next_column} > {})", grid.len()));
            }
            cells.push(CellShape { node: tc, cell_path, start: column, span: span as usize, vmerge });
            column = next_column;
        }
        if cells.is_empty() {
            return Err("row without cells".into());
        }
        rows.push((row_path, cells));
        befores.push(before);
    }
    if rows.is_empty() {
        return Err("no rows".into());
    }
    let mut active = vec![false; grid.len()];
    for (_, cells) in &rows {
        // A grid column without a cell in this row ends any vertical merge through it.
        let mut covered = vec![false; grid.len()];
        for cell in cells {
            covered.iter_mut().skip(cell.start).take(cell.span).for_each(|c| *c = true);
        }
        active.iter_mut().zip(&covered).filter(|(_, c)| !**c).for_each(|(a, _)| *a = false);
        for cell in cells {
            match cell.vmerge {
                VMerge::Continue => {
                    if !active[cell.start] {
                        return Err("vertical merge continues a cell that does not exist".into());
                    }
                }
                VMerge::Restart | VMerge::None => {
                    let value = cell.vmerge == VMerge::Restart;
                    for flag in active.iter_mut().skip(cell.start).take(cell.span) {
                        *flag = value;
                    }
                }
            }
        }
    }
    let tbl_pr = elements(tbl).into_iter().find(|n| is_w(*n, "tblPr"));
    let margins = CellMargins::read(tbl_pr.and_then(|pr| elements(pr).into_iter().find(|n| is_w(*n, "tblCellMar"))));
    Ok(TableShape { grid, rows, befores, borders: table_border_edges(tbl_pr), margins, look: TableLook::word_shading(tbl_pr) })
}

/// Cell margins per side in EMU, from `w:tblCellMar` (the table) or `w:tcMar` (a cell). A side the element does not give is None.
#[derive(Clone, Copy, Default)]
pub(crate) struct CellMargins { pub(crate) top: Option<i64>, pub(crate) left: Option<i64>, bottom: Option<i64>, right: Option<i64> }

impl CellMargins {
    /// Reads the sides of a margin element; `start` and `end` are the names of the left and right sides in strict OOXML.
    pub(crate) fn read(node: Option<Node<'_, '_>>) -> CellMargins {
        let Some(node) = node else { return CellMargins::default() };
        let side = |names: &[&str]| {
            elements(node)
                .into_iter()
                .find(|n| names.iter().any(|name| is_w(*n, name)) && matches!(w_attr(*n, "type"), None | Some("dxa")))
                .and_then(|n| w_attr(n, "w").and_then(units::parse_int))
                .and_then(|twips| units::twips_to_emu(twips).ok())
        };
        CellMargins { top: side(&["top"]), left: side(&["left", "start"]), bottom: side(&["bottom"]), right: side(&["right", "end"]) }
    }

    /// The padding of a cell: its own margins over the table's, over those of the table's style (`style`: top, left, bottom, right,
    /// `StyleTable::table_cell_margins`) for a side neither gives.
    fn padding_of(cell: CellMargins, table: CellMargins, style: [i64; 4]) -> CellPadding {
        CellPadding {
            top: Some(cell.top.or(table.top).unwrap_or(style[0])),
            right: Some(cell.right.or(table.right).unwrap_or(style[3])),
            bottom: Some(cell.bottom.or(table.bottom).unwrap_or(style[2])),
            left: Some(cell.left.or(table.left).unwrap_or(style[1])),
        }
    }
}

/// Row span per cell: an origin spans its own row plus the continuation rows below it; a continuation
/// is stored as 0 (covered by the cell above). Other cells span one row.
fn row_span_table(shape: &TableShape<'_, '_>) -> Vec<Vec<u32>> {
    let mut out = Vec::with_capacity(shape.rows.len());
    for (row_index, (_, cells)) in shape.rows.iter().enumerate() {
        let mut row = Vec::with_capacity(cells.len());
        for cell in cells {
            let span = match cell.vmerge {
                VMerge::Continue => 0,
                VMerge::None => 1,
                VMerge::Restart => {
                    let mut count = 1u32;
                    for (_, below) in shape.rows.iter().skip(row_index + 1) {
                        match below.iter().find(|c| c.start == cell.start) {
                            Some(c) if c.vmerge == VMerge::Continue => count += 1,
                            _ => break,
                        }
                    }
                    count
                }
            };
            row.push(span);
        }
        out.push(row);
    }
    out
}

/// The table's border stroke: the width and colour of its resolved border line (see `StyleTable::table_border_line`). A table
/// with no line has no stroke, so no border is painted and no border width is added to its rows.
fn table_border_style(line: Option<BorderLine>) -> Style {
    match line {
        Some(line) => Style { stroke: line.color, stroke_width: line.width, ..Style::default() },
        None => Style { stroke: "none".into(), stroke_width: 0, ..Style::default() },
    }
}

#[cfg(test)]
mod table_border_tests {
    use super::*;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// A one-cell table whose `w:tblPr` holds `tbl_pr`.
    fn one_cell_table(tbl_pr: &str) -> Vec<u8> {
        format!(r#"<w:document {NS}><w:body><w:tbl><w:tblPr>{tbl_pr}</w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#).into_bytes()
    }

    fn table_of(parsed: &Parsed) -> &Table {
        let FlowBlock::Table(t) = &parsed.document.sections[0].blocks[0] else { panic!("table expected") };
        t
    }

    #[test]
    fn a_table_draws_the_line_of_its_table_style_at_the_style_width() {
        let styles_xml = format!(r#"<w:styles {NS}><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:color="auto"/><w:left w:val="single" w:sz="4" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:color="auto"/><w:right w:val="single" w:sz="4" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#);
        let styles = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
        let grid = parse_document(&one_cell_table(r#"<w:tblStyle w:val="TableGrid"/>"#), &styles, &BTreeMap::new(), &|_| None).unwrap();
        assert_eq!((table_of(&grid).style.stroke.as_str(), table_of(&grid).style.stroke_width), ("#000000", 6_350));
        // No `w:tblStyle` and no default table style with a border: the table has no stroke, so it adds no border width to its rows.
        let plain = parse_document(&one_cell_table(""), &styles, &BTreeMap::new(), &|_| None).unwrap();
        assert_eq!((table_of(&plain).style.stroke.as_str(), table_of(&plain).style.stroke_width), ("none", 0));
    }

    #[test]
    fn a_table_own_border_overrides_the_style_border() {
        let styles_xml = format!(r#"<w:styles {NS}><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:color="auto"/><w:left w:val="single" w:sz="4" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:color="auto"/><w:right w:val="single" w:sz="4" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#);
        let styles = StyleTable::parse(Some(styles_xml.as_bytes())).unwrap();
        let own = r#"<w:tblStyle w:val="TableGrid"/><w:tblBorders><w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/><w:right w:val="nil"/><w:insideH w:val="single" w:sz="12" w:color="FF0000"/></w:tblBorders>"#;
        let parsed = parse_document(&one_cell_table(own), &styles, &BTreeMap::new(), &|_| None).unwrap();
        assert_eq!((table_of(&parsed).style.stroke.as_str(), table_of(&parsed).style.stroke_width), ("#FF0000", 19_050));
    }
}

#[cfg(test)]
mod atom_style_tests {
    use super::*;
    use designllm_contracts::EMU_PER_PT;

    #[test]
    fn a_protected_run_takes_the_style_of_its_own_run() {
        let styles = StyleTable::parse(None).unwrap();
        let xml = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Before</w:t></w:r><w:r><w:rPr><w:sz w:val="20"/><w:color w:val="112233"/></w:rPr><w:drawing/></w:r></w:p></w:body></w:document>"#;
        let parsed = parse_document(xml, &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(p) = &parsed.document.sections[0].blocks[0] else { panic!("paragraph expected") };
        let atom = p.runs.iter().find(|r| r.protected).expect("the picture run is a protected atom");
        // The picture's run sets 10 pt and #112233; the contract default (12 pt, #20252D) must not show.
        assert_eq!(atom.style.font_size, 10 * EMU_PER_PT);
        assert_eq!(atom.style.color, "#112233");
    }

    #[test]
    fn a_drawn_object_is_not_reported_as_a_placeholder_but_vml_alone_is() {
        let styles = StyleTable::parse(None).unwrap();
        let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:v="urn:schemas-microsoft-com:vml""#;
        let picture = r#"<w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdX"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#.to_string();
        let vml = r#"<w:r><w:pict><v:shape style="position:absolute"/></w:pict></w:r>"#;
        let xml = format!("<w:document {ns}><w:body><w:p><w:r><w:t>Before</w:t></w:r>{picture}</w:p><w:p><w:r><w:t>After</w:t></w:r>{vml}</w:p></w:body></w:document>");
        let read = |_: &str| Some(vec![7u8; 3]);
        let mut rels = BTreeMap::new();
        rels.insert("rIdX".to_string(), "word/media/pic.png".to_string());
        let parsed = parse_document(xml.as_bytes(), &styles, &rels, &read).unwrap();
        let codes: Vec<&str> = parsed.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(!codes.contains(&diag::INLINE_IMAGE_PLACEHOLDER), "an inline picture the flow draws is not a placeholder: {codes:?}");
        assert!(parsed.image_bytes.values().any(|(mime, bytes)| mime == "image/png" && bytes.len() == 3), "the picture's bytes are kept for the asset store");
        let vml_placeholders = codes.iter().filter(|c| **c == diag::FLOATING_OBJECT_NOT_RENDERED).count();
        assert_eq!(vml_placeholders, 1, "a VML object alone is still reported: {codes:?}");
    }

    #[test]
    fn a_text_box_text_is_not_part_of_the_line() {
        let styles = StyleTable::parse(None).unwrap();
        let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
        let text_box = r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Inside</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#;
        let xml = format!("<w:document {ns}><w:body><w:p><w:r><w:t>Before</w:t></w:r>{text_box}</w:p></w:body></w:document>");
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(p) = &parsed.document.sections[0].blocks[0] else { panic!("paragraph expected") };
        assert!(p.runs.iter().all(|r| !r.text.contains("Inside")), "the text box text is drawn in the box, not in the line");
        let object = p.runs.iter().find(|r| r.protected).expect("the text box is a protected atom");
        assert_eq!(object.text, OBJECT_CHAR.to_string());
    }
}

#[cfg(test)]
mod part_table_rows_tests {
    use super::*;
    use designllm_contracts::EMU_PER_PT;
    use designllm_flow::{RowHeight, RowHeightRule};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    /// A one-cell table: its row `trpr`, its cell `content`, its top edge sz `top` (eighths of a point).
    fn table(trpr: &str, top: u32, content: &str) -> String {
        format!(
            r#"<w:tbl><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="{top}" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{content}</w:tc></w:tr></w:tbl>"#
        )
    }

    fn exact(twips: i64) -> String {
        format!(r#"<w:trPr><w:trHeight w:val="{twips}" w:hRule="exact"/></w:trPr>"#)
    }

    /// The table blocks of `blocks`, the nested ones after their table, by id.
    fn table_ids(blocks: &[FlowBlock], out: &mut Vec<Id>) {
        for block in blocks {
            if let FlowBlock::Table(table) = block {
                out.push(table.id.clone());
                for cell in table.rows.iter().flatten() {
                    table_ids(&cell.blocks, out);
                }
            }
        }
    }

    /// Record 203: a part's tables, a nested one included, get their row properties by their ids from their own `w:tbl` (the
    /// nested table's recorded path starts at its outer table, which was parsed with an empty path).
    #[test]
    fn a_header_and_a_note_give_the_row_properties_of_their_tables_and_of_nested_tables() {
        let styles = StyleTable::parse(None).unwrap();
        let nested = table(&exact(400), 12, "<w:p/>");
        let content = format!("<w:p/>{}<w:p/>{}<w:p/>", table(&exact(600), 4, &format!("<w:p/>{nested}<w:p/>")), table("", 4, "<w:p/>"));
        let check = |blocks: &[FlowBlock], rows: &BTreeMap<Id, designllm_flow::TableRowFlags>| {
            let mut ids = Vec::new();
            table_ids(blocks, &mut ids);
            assert_eq!(ids.len(), 3, "outer, nested and second table");
            assert_eq!(rows.len(), 3, "row properties of every table");
            let height = |k: usize| rows[&ids[k]].heights.clone();
            assert_eq!(height(0), vec![Some(RowHeight { rule: RowHeightRule::Exact, value: 30 * EMU_PER_PT })]);
            assert_eq!(height(1), vec![Some(RowHeight { rule: RowHeightRule::Exact, value: 20 * EMU_PER_PT })]);
            assert_eq!(height(2), vec![None]);
            // sz12 above the nested table, sz4 above the others: each table reads its own `w:tbl`.
            assert_eq!(rows[&ids[1]].lines[0], 3 * rows[&ids[0]].lines[0]);
            assert_eq!(rows[&ids[2]].lines[0], rows[&ids[0]].lines[0]);
        };
        let header = format!("<w:hdr {NS}>{content}</w:hdr>");
        let part = parse_part(header.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        check(&part.blocks, &part.table_rows);
        let notes = format!(r#"<w:footnotes {NS}><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1">{content}</w:footnote></w:footnotes>"#);
        let notes = parse_note_part(notes.as_bytes(), &styles, &BTreeMap::new(), &|_| None, &BTreeMap::new()).unwrap();
        assert_eq!(notes.len(), 1);
        check(&notes[0].blocks, &notes[0].table_rows);
    }
}

#[cfg(test)]
mod page_break_run_tests {
    use super::{is_plain_run, plain_run_text};

    #[test]
    fn a_page_break_run_is_plain_text_with_a_form_feed() {
        let xml = r#"<w:r xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:t>가</w:t><w:br w:type="page"/></w:r>"#;
        let document = roxmltree::Document::parse(xml).expect("xml");
        let run = document.root_element();
        assert!(is_plain_run(run), "a page break is plain text, not a protected atom");
        assert_eq!(plain_run_text(run), "가\u{000C}");
    }
}

#[cfg(test)]
mod page_paint_tests {
    use super::*;
    use crate::theme::Theme;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office""#;

    fn document(background: &str) -> String {
        format!(r#"<w:document {NS}>{background}<w:body><w:p/></w:body></w:document>"#)
    }

    fn paint(background: &str, theme: &Theme) -> PagePaint {
        let xml = document(background);
        let tree = Tree::parse(xml.as_bytes()).unwrap();
        page_paint(tree.root(), theme)
    }

    fn reported(background: &str) -> bool {
        let parsed = parse_document(document(background).as_bytes(), &StyleTable::default(), &BTreeMap::new(), &|_| None).unwrap();
        parsed.diagnostics.iter().any(|d| d.code == PAGE_BACKGROUND_NOT_RENDERED)
    }

    /// The PAGE cases of Word 16 (docs/office/word-layout-model.md §4.10): FFFF00 and FFFFFF are drawn, `auto` is not, accent1
    /// without a theme part is 4472C4, and the VML fill colour wins over `w:color`. A drawn colour is not reported.
    #[test]
    fn the_measured_backgrounds_give_their_page_colour() {
        let bare = Theme::default();
        let color = |c: &str| PagePaint::Color(c.to_owned());
        let vml = r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff"><v:fill color2="#00ffff"/></v:background></w:background>"##;
        let cases = [
            ("", PagePaint::Nothing),
            (r#"<w:background w:color="FFFF00"/>"#, color("#FFFF00")),
            (r#"<w:background w:color="FFFFFF"/>"#, color("#FFFFFF")),
            (r#"<w:background w:color="auto"/>"#, PagePaint::Nothing),
            (r#"<w:background w:themeColor="accent1"/>"#, color("#4472C4")),
            (vml, color("#00FFFF")),
        ];
        for (background, expected) in cases {
            assert_eq!(paint(background, &bare), expected, "{background}");
            assert!(!reported(background), "{background}: a drawn or empty background is not reported");
        }
    }

    /// Fills the preview does not draw stay reported: a VML gradient, picture or pattern fill beside `w:color`, a VML colour it
    /// cannot read, a theme colour name it does not know, and a colour that is not hex. `auto` lets the theme colour show; a theme
    /// part's scheme gives every slot.
    #[test]
    fn other_fills_are_reported_and_theme_colours_follow_the_scheme() {
        let bare = Theme::default();
        let undrawn = [
            r##"<w:background w:color="FFFF00"><v:background fillcolor="#00ffff"><v:fill type="gradient" color2="#ff0000"/></v:background></w:background>"##,
            r##"<w:background w:color="FFFF00"><v:background fillcolor="#00ffff"><v:fill type="frame" o:title="p"/></v:background></w:background>"##,
            r##"<w:background w:color="FFFF00"><v:background fillcolor="#00ffff"><v:fill type="pattern" color2="#ff00ff"/></v:background></w:background>"##,
            r#"<w:background w:color="FFFF00"><v:background fillcolor="darkorange"/></w:background>"#,
            r#"<w:background w:themeColor="accent9"/>"#,
            r#"<w:background w:color="FFFF0"/>"#,
        ];
        for background in undrawn {
            assert_eq!(paint(background, &bare), PagePaint::Undrawn, "{background}");
            assert!(reported(background), "{background}: reported");
        }
        assert_eq!(paint(r##"<w:background w:color="FFFF00"><v:background fillcolor="#0f0 [3]"><v:fill type="solid"/></v:background></w:background>"##, &bare), PagePaint::Color("#00FF00".into()));
        assert_eq!(paint(r#"<w:background w:color="FF0000" w:themeColor="accent9"/>"#, &bare), PagePaint::Color("#FF0000".into()), "an unknown theme name leaves w:color");
        assert_eq!(paint(r#"<w:background w:color="auto" w:themeColor="accent1"/>"#, &bare), PagePaint::Color("#4472C4".into()));
        let scheme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="c"><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:accent1><a:srgbClr val="5B9BD5"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2></a:clrScheme></a:themeElements></a:theme>"#;
        let theme = Theme::parse(Some(scheme.as_bytes())).unwrap();
        assert_eq!(paint(r#"<w:background w:themeColor="accent1"/>"#, &theme), PagePaint::Color("#5B9BD5".into()));
        assert_eq!(paint(r#"<w:background w:themeColor="accent2"/>"#, &theme), PagePaint::Color("#ED7D31".into()));
        assert_eq!(paint(r#"<w:background w:themeColor="background1"/>"#, &theme), PagePaint::Color("#FFFFFF".into()));
    }

    /// A theme part of the 9th round's form (`theme9` of the measurement script) with the colour scheme `slots`.
    fn theme_of(slots: &[(&str, &str)]) -> Theme {
        let scheme: String = slots.iter().map(|(slot, rgb)| format!(r#"<a:{slot}><a:srgbClr val="{rgb}"/></a:{slot}>"#)).collect();
        let xml = format!(r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T9"><a:themeElements><a:clrScheme name="T9">{scheme}</a:clrScheme></a:themeElements></a:theme>"#);
        Theme::parse(Some(xml.as_bytes())).unwrap()
    }

    /// The PAGE8 cases (word-layout-model-8.jsonl, §4.10): the VML background counts only beside `w:color`, then its colour wins
    /// (a VML name, `filled="f"` too); `w:themeColor` wins over `w:color`; without a theme part the Office theme, with one its
    /// scheme. The VML gradient, tile, frame and pattern fills are not drawn (reported). Word's first page fill or `Nothing`.
    #[test]
    fn word_16_page8_backgrounds_give_their_page_colour() {
        let bare = Theme::default();
        let part = theme_of(&[("accent1", "FF8000"), ("accent2", "00FF00")]);
        let color = |c: &str| PagePaint::Color(c.to_owned());
        let vml = |fill: &str, inner: &str| format!(r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff">{fill}</v:background>{inner}</w:background>"##);
        let cases = [
            ("vml/gradient", vml(r##"<v:fill color2="#ff00ff" focus="100%" type="gradient"/>"##, ""), &bare, PagePaint::Undrawn),
            ("vml/tile", vml(r#"<v:fill r:id="rIdImg1" o:title="t" type="tile"/>"#, ""), &bare, PagePaint::Undrawn),
            ("vml/frame", vml(r#"<v:fill r:id="rIdImg1" o:title="f" recolor="t" type="frame"/>"#, ""), &bare, PagePaint::Undrawn),
            ("vml/pattern", vml(r##"<v:fill r:id="rIdImg1" o:title="p" color2="#ff00ff" type="pattern"/>"##, ""), &bare, PagePaint::Undrawn),
            ("vml/named", r#"<w:background><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="yellow"/></w:background>"#.to_owned(), &bare, PagePaint::Nothing),
            ("vml/filledf", r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff" filled="f"></v:background></w:background>"##.to_owned(), &bare, color("#00FFFF")),
            ("vml/named_color", r#"<w:background w:color="00FF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="yellow"></v:background></w:background>"#.to_owned(), &bare, color("#FFFF00")),
            ("vml/hex_nocolor", r##"<w:background><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff"/></w:background>"##.to_owned(), &bare, PagePaint::Nothing),
            ("color_theme", r#"<w:background w:color="FFFF00" w:themeColor="accent1"/>"#.to_owned(), &bare, color("#4472C4")),
            ("themepart/accent1", r#"<w:background w:themeColor="accent1"/>"#.to_owned(), &part, color("#FF8000")),
            ("themepart/accent2", r#"<w:background w:themeColor="accent2"/>"#.to_owned(), &part, color("#00FF00")),
            ("notheme/accent2", r#"<w:background w:themeColor="accent2"/>"#.to_owned(), &bare, color("#ED7D31")),
        ];
        for (name, background, theme, expected) in cases {
            let background = background.replace("<w:background", r#"<w:background xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#);
            assert_eq!(paint(&background, theme), expected, "page8/{name}");
            assert_eq!(reported(&background), expected == PagePaint::Undrawn, "page8/{name}: reported only when not drawn");
        }
    }

    /// The 9th round's `thm/bg` cases (word-layout-model-9.jsonl, §4.10): a theme colour with a shade or tint. Word paints five of
    /// them as the same triple of a cell or text and three 1 off from it; the formula of `crate::theme::transform` gives three of
    /// them exactly and the other five 1 off (U46), so the product is within 1 per channel of every page. A shade beside `w:color`
    /// without a theme colour is ignored.
    #[test]
    fn word_16_theme_backgrounds_take_their_shade_and_tint() {
        let bare = Theme::default();
        let custom = theme_of(&[("accent2", "123456")]);
        // (case, w:background attributes, theme, Word's page fill, the formula's colour)
        let cases = [
            ("accent1/shade80", r#"w:themeColor="accent1" w:themeShade="80""#, &bare, "1F3763", "1F3864"),
            ("accent1/tint66", r#"w:themeColor="accent1" w:themeTint="66""#, &bare, "B4C6E7", "B4C6E7"),
            ("accent2/shadeBF", r#"w:themeColor="accent2" w:themeShade="BF""#, &bare, "C45911", "C55911"),
            ("accent2/tint33", r#"w:themeColor="accent2" w:themeTint="33""#, &bare, "FBE4D5", "FBE5D5"),
            ("dark2/tint99", r#"w:themeColor="dark2" w:themeTint="99""#, &bare, "8496B0", "8496B0"),
            ("light2/shadeE6", r#"w:themeColor="light2" w:themeShade="E6""#, &bare, "CFCDCD", "D0CECE"),
            ("accent4/tintCC", r#"w:themeColor="accent4" w:themeTint="CC""#, &bare, "FFCC33", "FFCC33"),
            ("custom_accent2/tint80", r#"w:themeColor="accent2" w:themeTint="80""#, &custom, "5799DC", "5699DB"),
            ("color_shade80", r#"w:color="4472C4" w:themeShade="80""#, &bare, "4472C4", "4472C4"),
        ];
        for (name, attrs, theme, word, formula) in cases {
            let PagePaint::Color(got) = paint(&format!("<w:background {attrs}/>"), theme) else { panic!("thm/bg/{name}: no colour") };
            assert_eq!(got, format!("#{formula}"), "thm/bg/{name}: the formula");
            let channel = |rgb: &str, i: usize| i32::from_str_radix(&rgb[i..i + 2], 16).unwrap();
            let within = [0, 2, 4].iter().all(|&i| (channel(&got[1..], i) - channel(word, i)).abs() <= 1);
            assert!(within, "thm/bg/{name}: product {got}, Word {word}");
        }
    }
}

#[cfg(test)]
mod alternate_picture_tests {
    use super::*;

    #[test]
    fn an_office_2016_chart_is_laid_out_as_its_fallback_picture_at_its_extent() {
        // bugs/docx-corpus-page-count-objects.md: the run had no inline picture, so the 252 pt chart took one text line.
        let xml = r#"<w:r xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:cx1="http://schemas.microsoft.com/office/drawing/2015/9/8/chartex" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><mc:AlternateContent><mc:Choice Requires="cx1"><w:drawing><wp:inline><wp:extent cx="5486400" cy="3200400"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/drawing/2014/chartex"><cx1:chart r:id="rId8"/></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice><mc:Fallback><w:drawing><wp:inline><wp:extent cx="5486400" cy="3200400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId9"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Fallback></mc:AlternateContent></w:r>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let mut rels = BTreeMap::new();
        rels.insert("rId9".to_string(), "word/media/image1.png".to_string());
        let read = |name: &str| (name == "word/media/image1.png").then(|| vec![1u8, 2, 3]);
        let (width, height, asset) = inline_picture_of(doc.root_element(), &rels, &read).expect("the fallback picture");
        assert_eq!((width, height, asset.bytes), (5_486_400, 3_200_400, 3));
    }
}

#[cfg(test)]
mod section_default_tests {
    use designllm_contracts::{Primitive, EMU_PER_PT};

    use crate::word_axes::{Assets, Product};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    /// tests/word-oracle/no_styles_defaults.py: Times New Roman 12 pt, no space after, single lines.
    const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;

    fn package(sect: &str) -> Vec<u8> {
        let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let body = r#"<w:p><w:r><w:t xml:space="preserve">Hello 가나다</w:t></w:r></w:p>"#.repeat(2);
        package.set_part("word/document.xml", format!("<w:document {NS}><w:body>{body}{sect}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", STYLES.as_bytes().to_vec()).unwrap();
        package.encode().unwrap()
    }

    /// The page size (pt) and the first two "Hello" glyph origins (pt) of the product's page 1 for the body's `w:sectPr` `sect`.
    fn first_page(product: &Product, sect: &str) -> ((f64, f64), Vec<(f64, f64)>) {
        let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
        let assets = Assets::default();
        let artifact = product.open(&package(sect), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let page = &scene.pages[0];
        let hello = page
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, origin, .. } if text.starts_with("Hello") => Some((pt(origin.x), pt(origin.y))),
                _ => None,
            })
            .collect();
        ((pt(page.size.width), pt(page.size.height)), hello)
    }

    #[test]
    fn a_section_without_page_size_or_margins_takes_words_letter_page_and_template_margins() {
        // Word 16, Korean UI (tests/word-oracle/no_styles_defaults.py, bugs/docx-sectpr-without-margins.md): no w:pgSz is Letter, a
        // margin w:pgMar leaves out is 1701 twips at the top and 1440 elsewhere. Word's PDF: page size, first glyph x, first baseline
        // (pt). The baseline is compared as its offset from the control `full` (A4, 1440 twips around: Word 87.50), so only the
        // top margin is measured; 0.5 pt tolerance.
        let full = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
        let cases = [
            ("<w:sectPr/>", (612.0, 792.0), 72.02, 100.58),
            (r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#, (612.0, 792.0), 72.02, 100.58),
            (r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1000" w:left="1300"/></w:sectPr>"#, (595.3, 841.9), 65.06, 65.52),
        ];
        let product = Product::new();
        let (_, control) = first_page(&product, full);
        for (sect, size, x, y) in cases {
            let (page, hello) = first_page(&product, sect);
            eprintln!("{sect} product {page:?} {hello:?} control {:?} Word x {x} y {y}", control[0]);
            assert!((page.0 - size.0).abs() < 0.1 && (page.1 - size.1).abs() < 0.1, "{sect}: page size");
            let (px, py) = hello[0];
            assert!((px - x).abs() <= 0.5, "{sect}: x {px:.2} off Word's {x:.2}");
            let (product_top, word_top) = (py - control[0].1, y - 87.5);
            assert!((product_top - word_top).abs() <= 0.5, "{sect}: top {product_top:.2} off Word's {word_top:.2}");
        }
    }
}

#[cfg(test)]
mod style_list_tests {
    use designllm_contracts::{Primitive, EMU_PER_PT};

    use crate::word_axes::{Assets, Product};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="ListA"><w:name w:val="List A"/><w:basedOn w:val="Normal"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="ListB"><w:name w:val="List B"/><w:basedOn w:val="ListA"/></w:style><w:style w:type="paragraph" w:styleId="ListZ"><w:name w:val="List Z"/><w:basedOn w:val="ListA"/><w:pPr><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="ListL"><w:name w:val="List L"/><w:basedOn w:val="ListA"/><w:pPr><w:numPr><w:ilvl w:val="1"/></w:numPr></w:pPr></w:style></w:styles>"#;
    const NUMBERING: &str = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;
    const SECT: &str = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;

    fn package(style: &str, num: &str) -> Vec<u8> {
        let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let pstyle = if style.is_empty() { String::new() } else { format!(r#"<w:pStyle w:val="{style}"/>"#) };
        let body: String = ["Alpha", "Beta", "Gamma"].iter().map(|w| format!("<w:p><w:pPr>{pstyle}{num}</w:pPr><w:r><w:t>{w}</w:t></w:r></w:p>")).collect();
        package.set_part("word/document.xml", format!("<w:document {NS}><w:body>{body}{SECT}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", STYLES.as_bytes().to_vec()).unwrap();
        package.set_part("word/numbering.xml", NUMBERING.as_bytes().to_vec()).unwrap();
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        if !rels.contains("numbering.xml") {
            let numbering = r#"<Relationship Id="rIdNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#;
            package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", numbering).into_bytes()).unwrap();
        }
        package.encode().unwrap()
    }

    #[test]
    fn a_paragraph_style_list_numbers_its_paragraphs_as_word_does() {
        // Word 16 (tests/word-oracle/style_list_cases.py, bugs/docx-style-list.md): H1 2/2, H2–H5 1/1 each. Each paragraph's marker
        // and the x (pt) of its word in Word's PDF, 0.5 pt tolerance.
        let level0 = (["1.", "2.", "3."].map(Some), 108.02);
        let level1 = (["a)", "b)", "c)"].map(Some), 144.02);
        let none = ([None; 3], 72.02);
        let cases = [
            ("", r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#, level0),
            ("ListA", "", level0),
            ("ListA", r#"<w:numPr><w:numId w:val="0"/></w:numPr>"#, none),
            ("ListA", r#"<w:numPr><w:ilvl w:val="1"/></w:numPr>"#, level1),
            ("ListB", "", level0),
            ("ListZ", "", none),
            ("ListL", "", level1),
        ];
        let product = Product::new();
        let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
        for (style, num, (markers, x)) in cases {
            let assets = Assets::default();
            let artifact = product.open(&package(style, num), &assets).unwrap();
            let scene = product.layout(&artifact, &assets).unwrap();
            let texts: Vec<(f64, f64, String)> = scene.pages[0]
                .primitives
                .iter()
                .filter_map(|p| match p {
                    Primitive::Text { text, origin, .. } if !text.trim().is_empty() => Some((pt(origin.x), pt(origin.y), text.trim().to_string())),
                    _ => None,
                })
                .collect();
            for (word, marker) in ["Alpha", "Beta", "Gamma"].iter().zip(markers) {
                let (wx, wy) = texts.iter().find(|(_, _, t)| t == word).map(|(x, y, _)| (*x, *y)).expect("the paragraph's word");
                let before = texts.iter().find(|(tx, ty, _)| (ty - wy).abs() < 0.5 && *tx < wx).map(|(_, _, t)| t.as_str());
                eprintln!("{style:5} {num:50} {word}: marker {before:?} x {wx:.2}");
                assert_eq!(before, marker, "{style} {num} {word}: marker");
                assert!((wx - x).abs() <= 0.5, "{style} {num} {word}: x {wx:.2} off Word's {x:.2}");
            }
        }
    }
}
