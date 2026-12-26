//! Headers and footers drawn on the pages of a DOCX layout.
//!
//! A section's `headerReference` and `footerReference` parts are parsed by [`parse::parse_part`] and laid out on each
//! page between the page's side margins: a header starts at the header distance from the top edge, a footer ends at the
//! footer distance from the bottom edge. `PAGE` takes the number format of its switch (`\* ROMAN`, `\* roman`, `\* Arabic`),
//! else of its section (`w:pgNumType w:fmt`); `NUMPAGES` and `SECTIONPAGES` count in decimal. A type a section does not
//! reference is inherited from the previous section; the first-page type applies with
//! `w:titlePg`, and the even-page type with `w:evenAndOddHeaders`.
//! A header taller than the top margin starts the body below it, and a footer taller than the bottom margin ends the body above
//! it (see `body_tops` and `body_bottoms`). A part whose content the preview does not draw in full is reported as
//! `header_footer_not_rendered`, and its drawable blocks are still drawn.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    Artifact, AssetStore, Diagnostic, DltResult, EngineContext, FlowBlock, FlowDocument, Id, NodeClip, PageSetup, Paragraph, Primitive, Rect, RenderScene, Section,
    SourceRegion, Size, Style, TextRun,
};
use designllm_flow as flow;
use designllm_package::{opc, Package};
use roxmltree::Node;

use crate::diag;
use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::numbering::{format_number, Fmt};
use crate::parse;
use crate::styles::StyleTable;
use crate::text_frame::{self, TextFrame};
use crate::tree::{self, is_w, w_attr, Tree};
use crate::units;
use crate::write;

/// Placeholders of the page fields. A header or footer part keeps them in run text until the layout of a page replaces
/// them; they never reach the document model or a written package. A `PAGE` with a format switch has one placeholder per
/// format, so the placeholder carries the switch to the page.
pub const PAGE_TOKEN: &str = "\u{E000}PAGE\u{E001}";
const PAGE_DECIMAL_TOKEN: &str = "\u{E000}PAGE\u{E002}decimal\u{E001}";
const PAGE_UPPER_ROMAN_TOKEN: &str = "\u{E000}PAGE\u{E002}upperRoman\u{E001}";
const PAGE_LOWER_ROMAN_TOKEN: &str = "\u{E000}PAGE\u{E002}lowerRoman\u{E001}";
pub const NUMPAGES_TOKEN: &str = "\u{E000}NUMPAGES\u{E001}";
pub const SECTIONPAGES_TOKEN: &str = "\u{E000}SECTIONPAGES\u{E001}";
/// Every placeholder of a page field.
const PLACEHOLDERS: [&str; 6] = [
    PAGE_TOKEN,
    PAGE_DECIMAL_TOKEN,
    PAGE_UPPER_ROMAN_TOKEN,
    PAGE_LOWER_ROMAN_TOKEN,
    NUMPAGES_TOKEN,
    SECTIONPAGES_TOKEN,
];

/// The default header and footer distance: 720 twips (0.5 inch), in EMU.
const DEFAULT_DISTANCE: i64 = 457_200;

/// The number formats a page number takes here: decimal and the two roman formats. A section's `w:pgNumType w:fmt` and a
/// `PAGE` switch name one of them; any other format counts in decimal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PageNumberFormat {
    #[default]
    Decimal,
    UpperRoman,
    LowerRoman,
}

impl PageNumberFormat {
    fn numbering(self) -> Fmt {
        match self {
            PageNumberFormat::Decimal => Fmt::Decimal,
            PageNumberFormat::UpperRoman => Fmt::UpperRoman,
            PageNumberFormat::LowerRoman => Fmt::LowerRoman,
        }
    }
}

/// The format a `PAGE` instruction's switch names: `\* ROMAN`, `\* roman` or `\* Arabic`. Other switches, such as
/// `\* MERGEFORMAT`, name no format here.
fn switch_format(instruction: &str) -> Option<PageNumberFormat> {
    instruction.split('\\').skip(1).find_map(|switch| {
        let name = switch.strip_prefix('*')?.split_whitespace().next()?;
        match name {
            "ROMAN" => Some(PageNumberFormat::UpperRoman),
            "roman" => Some(PageNumberFormat::LowerRoman),
            "Arabic" => Some(PageNumberFormat::Decimal),
            _ => None,
        }
    })
}

/// The placeholder of a field whose instruction is `PAGE`, `NUMPAGES` or `SECTIONPAGES`; `None` for any other field.
/// A `PAGE` takes the placeholder of the format its switch names, or the section's format when the switch names none.
pub fn field_token(instruction: &str) -> Option<&'static str> {
    match instruction.split_whitespace().next()? {
        "PAGE" => Some(match switch_format(instruction) {
            None => PAGE_TOKEN,
            Some(PageNumberFormat::Decimal) => PAGE_DECIMAL_TOKEN,
            Some(PageNumberFormat::UpperRoman) => PAGE_UPPER_ROMAN_TOKEN,
            Some(PageNumberFormat::LowerRoman) => PAGE_LOWER_ROMAN_TOKEN,
        }),
        "NUMPAGES" => Some(NUMPAGES_TOKEN),
        "SECTIONPAGES" => Some(SECTIONPAGES_TOKEN),
        _ => None,
    }
}

/// The header or footer type of a page: `first` on the first page of a section with `w:titlePg`, `even` on an even page
/// of a document with `w:evenAndOddHeaders`, and `default` otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageKind {
    Default,
    First,
    Even,
}

fn page_kind(title_page: bool, even_and_odd: bool, first_of_section: bool, page_number: u32) -> PageKind {
    if title_page && first_of_section {
        PageKind::First
    } else if even_and_odd && page_number % 2 == 0 {
        PageKind::Even
    } else {
        PageKind::Default
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Edge {
    Header,
    Footer,
}

/// The part names of one edge (header or footer) by type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TypedParts {
    pub(crate) default: Option<String>,
    pub(crate) first: Option<String>,
    pub(crate) even: Option<String>,
}

impl TypedParts {
    fn get(&self, kind: PageKind) -> Option<&str> {
        match kind {
            PageKind::Default => self.default.as_deref(),
            PageKind::First => self.first.as_deref(),
            PageKind::Even => self.even.as_deref(),
        }
    }

    fn inherit(&mut self, previous: &TypedParts) {
        if self.default.is_none() {
            self.default = previous.default.clone();
        }
        if self.first.is_none() {
            self.first = previous.first.clone();
        }
        if self.even.is_none() {
            self.even = previous.even.clone();
        }
    }
}

/// What a section's `sectPr` gives for its headers and footers and page numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SectionRefs {
    pub(crate) header: TypedParts,
    pub(crate) footer: TypedParts,
    pub(crate) title_page: bool,
    /// EMU from the top edge to the top of the header, and from the bottom edge to the bottom of the footer.
    header_distance: i64,
    footer_distance: i64,
    /// A negative `w:pgMar w:top` (`w:bottom`): the body keeps that margin however tall the header (footer) is (ECMA-376 §17.6.11,
    /// bugs/docx-negative-page-margin.md).
    fixed_top: bool,
    fixed_bottom: bool,
    /// `w:pgNumType w:start`: the number of the section's first page.
    page_start: Option<u32>,
    /// `w:pgNumType w:fmt`: the format of the section's page numbers. A section without one counts in decimal.
    page_format: PageNumberFormat,
}

/// The values a placeholder takes on one page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageValues {
    page: u32,
    pages: u32,
    section_pages: u32,
    /// The format of the page's section, which a `PAGE` without a switch takes.
    page_format: PageNumberFormat,
}

/// A header or footer part, parsed once: its blocks with unique ids, and whether the layout draws it in full.
struct PartContent {
    blocks: Vec<FlowBlock>,
    left_indents: BTreeMap<Id, i64>,
    /// The row properties of the part's tables (`parse::PartBlocks::table_rows`): Word lays out a header's or footer's table as a
    /// body table (docs/office/word-table-stories.md §3.1).
    table_rows: BTreeMap<Id, flow::TableRowFlags>,
    /// The frames of the same tables (`parse::PartBlocks::table_frames`), placed by the document's compatibility mode.
    table_insets: BTreeMap<Id, flow::TableInsets>,
    /// The mark's run style of the part's paragraphs without runs (`parse::PartBlocks::mark_styles`).
    mark_styles: BTreeMap<Id, Style>,
    /// The markers of the part's list paragraphs and their layout (`parse::PartBlocks::list_markers`, `list_layouts`).
    list_markers: BTreeMap<Id, flow::ListMarker>,
    list_layouts: BTreeMap<Id, flow::ListLayout>,
    /// The tab stops of the part's paragraphs (`parse::PartBlocks::tab_sets`).
    tab_sets: BTreeMap<Id, flow::TabSet>,
    /// The document's default tab stop interval (`engine::Original::default_tab_stop`).
    default_tab_stop: Option<i64>,
    /// Whether justified lines squeeze (`flow::LayoutOptions::justify_squeeze`): the document is in compatibility mode 15.
    justify_squeeze: bool,
    /// The hidden runs and paragraph marks of the part (`parse::PartBlocks::hidden`).
    hidden: flow::HiddenText,
    /// How its paragraphs break their lines (`engine::story_word_breaks`).
    word_breaks: crate::engine::StoryBreaks,
    drawable: bool,
    has_fields: bool,
    /// Space before the first paragraph and after the last one (EMU): Word's header and footer block includes them.
    first_space_before: i64,
    last_space_after: i64,
    /// The frame of each framed paragraph, by its index in `blocks` (`parse::PartBlocks::frames`).
    frames: BTreeMap<usize, TextFrame>,
    /// The pictures inside its text lines by run id (`parse::PartBlocks::pictures`): they give their lines their height.
    pictures: BTreeMap<Id, flow::InlinePicture>,
    /// The runs holding an anchored object, which take no width in their line, and the anchored pictures among them by run id
    /// (`parse::PartBlocks::anchor_runs`, `anchors`; §4.21).
    anchor_runs: BTreeSet<Id>,
    anchors: BTreeMap<Id, crate::drawing::PartAnchor>,
}

/// Relabels the blocks of one part with ids that do not change from one layout to the next.
pub(crate) struct Labeler {
    pub(crate) prefix: String,
    pub(crate) next: usize,
    pub(crate) renamed: BTreeMap<Id, Id>,
}

impl Labeler {
    fn fresh(&mut self, id: &mut Id) {
        self.next += 1;
        let new = format!("{}#{}", self.prefix, self.next);
        self.renamed.insert(id.clone(), new.clone());
        *id = new;
    }

    /// The side data `map` of a part's blocks (left indents, table row properties) under the ids the blocks were given; an entry
    /// whose id was not renamed is left out.
    pub(crate) fn rename<T: Clone>(&self, map: &BTreeMap<Id, T>) -> BTreeMap<Id, T> {
        map.iter().filter_map(|(id, value)| self.renamed.get(id).map(|new| (new.clone(), value.clone()))).collect()
    }

    /// [`Labeler::rename`] for how a part's paragraphs break and spread their lines (`engine::StoryBreaks`).
    pub(crate) fn rename_breaks(&self, breaks: &crate::engine::StoryBreaks) -> crate::engine::StoryBreaks {
        crate::engine::StoryBreaks {
            paragraphs: self.rename(&breaks.paragraphs),
            langs: self.rename(&breaks.langs),
            distributed: breaks.distributed.iter().filter_map(|id| self.renamed.get(id).cloned()).collect(),
        }
    }

    /// [`Labeler::rename`] for the hidden runs and paragraph marks of a part (`flow::HiddenText`).
    pub(crate) fn rename_hidden(&self, hidden: &flow::HiddenText) -> flow::HiddenText {
        let rename = |set: &BTreeSet<Id>| set.iter().filter_map(|id| self.renamed.get(id).cloned()).collect();
        flow::HiddenText { runs: rename(&hidden.runs), marks: rename(&hidden.marks), deleted_marks: rename(&hidden.deleted_marks) }
    }
}

pub(crate) fn label_blocks(blocks: &mut [FlowBlock], labeler: &mut Labeler) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                labeler.fresh(&mut paragraph.id);
                for run in &mut paragraph.runs {
                    labeler.fresh(&mut run.id);
                }
            }
            FlowBlock::Table(table) => {
                labeler.fresh(&mut table.id);
                for row in &mut table.rows {
                    for cell in row {
                        labeler.fresh(&mut cell.id);
                        label_blocks(&mut cell.blocks, labeler);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Gives the blocks of a part stable ids under `prefix` and returns the labeler, whose [`Labeler::rename`] renames the part's side
/// data to match (see [`load_part`]).
pub(crate) fn label_part(blocks: &mut [FlowBlock], prefix: &str) -> Labeler {
    let mut labeler = Labeler { prefix: prefix.to_string(), next: 0, renamed: BTreeMap::new() };
    label_blocks(blocks, &mut labeler);
    labeler
}

fn for_each_run(blocks: &[FlowBlock], visit: &mut dyn FnMut(&TextRun)) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                for run in &paragraph.runs {
                    visit(run);
                }
            }
            FlowBlock::Table(table) => {
                for cell in table.rows.iter().flatten() {
                    for_each_run(&cell.blocks, visit);
                }
            }
            _ => {}
        }
    }
}

fn for_each_run_mut(blocks: &mut [FlowBlock], visit: &mut dyn FnMut(&mut TextRun)) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                for run in &mut paragraph.runs {
                    visit(run);
                }
            }
            FlowBlock::Table(table) => {
                for row in &mut table.rows {
                    for cell in row {
                        for_each_run_mut(&mut cell.blocks, visit);
                    }
                }
            }
            _ => {}
        }
    }
}

fn has_page_field(blocks: &[FlowBlock]) -> bool {
    let mut found = false;
    for_each_run(blocks, &mut |run| {
        found |= PLACEHOLDERS.iter().any(|token| run.text.contains(*token));
    });
    found
}

/// The page number in `format`. Zero has no roman numeral, so it stays in decimal: Word's zero is not measured.
fn page_text(page: u32, format: PageNumberFormat) -> String {
    if page == 0 {
        return page.to_string();
    }
    format_number(page, &format.numbering())
}

fn substitute(blocks: &mut [FlowBlock], values: PageValues) {
    for_each_run_mut(blocks, &mut |run| {
        if run.text.contains('\u{E000}') {
            // A page field is one inline item. Word balances the spaces on either side of it.
            run.protected |= run.style.shaping.is_some_and(|s| s.balanced_spaces) && PLACEHOLDERS.contains(&run.text.as_str());
            run.text = run
                .text
                .replace(PAGE_TOKEN, &page_text(values.page, values.page_format))
                .replace(PAGE_DECIMAL_TOKEN, &page_text(values.page, PageNumberFormat::Decimal))
                .replace(PAGE_UPPER_ROMAN_TOKEN, &page_text(values.page, PageNumberFormat::UpperRoman))
                .replace(PAGE_LOWER_ROMAN_TOKEN, &page_text(values.page, PageNumberFormat::LowerRoman))
                .replace(NUMPAGES_TOKEN, &values.pages.to_string())
                .replace(SECTIONPAGES_TOKEN, &values.section_pages.to_string());
        }
    });
}

/// Parses one header or footer part by its package name. `None` when the part is missing or cannot be parsed. `legacy_tables`
/// places its tables as the document's compatibility mode does (`engine::Original::legacy_tables`), and `default_tab_stop` is the
/// document's default tab stop interval (`engine::Original::default_tab_stop`).
fn load_part(package: &Package, rels: &BTreeMap<String, String>, styles: &StyleTable, legacy_tables: bool, default_tab_stop: Option<i64>, name: &str) -> Option<PartContent> {
    let bytes = package.part(name).ok()?;
    let read = |part: &str| package.part(part).ok().map(|data| data.to_vec());
    // The part's pictures are read through its own relationships.
    let part_rels: BTreeMap<String, String> = write::read_rels(package, name)
        .map(|rels| rels.iter().filter(|r| !r.external).map(|r| (r.id.clone(), opc::resolve_target(name, &r.target).unwrap_or_default())).collect())
        .unwrap_or_default();
    let parsed = parse::parse_part_with(bytes, styles, rels, Some(&part_rels), &read).ok()?;
    let mut blocks = parsed.blocks;
    let labeler = label_part(&mut blocks, name);
    let pictures = labeler.rename(&parsed.pictures);
    let anchor_runs: BTreeSet<Id> = parsed.anchor_runs.iter().filter_map(|id| labeler.renamed.get(id).cloned()).collect();
    let mut anchors = labeler.rename(&parsed.anchors);
    for (id, anchor) in anchors.iter_mut() {
        anchor.wrap.run = id.clone();
    }
    let left_indents = labeler.rename(&parsed.left_indents);
    let table_rows = labeler.rename(&parsed.table_rows);
    let table_insets = crate::table_rows::insets(&labeler.rename(&parsed.table_frames), legacy_tables);
    let mark_styles = labeler.rename(&parsed.mark_styles);
    let list_markers = labeler.rename(&parsed.list_markers);
    let list_layouts = labeler.rename(&parsed.list_layouts);
    let tab_sets = labeler.rename(&parsed.tab_sets);
    let hidden = labeler.rename_hidden(&parsed.hidden);
    let has_fields = has_page_field(&blocks);
    let word_breaks = labeler.rename_breaks(&parsed.breaks);
    // A hidden paragraph takes no room, its spacing included (§4.12, `flow::HiddenText`).
    let shown = |p: &&Paragraph| !(hidden.marks.contains(&p.id) && p.runs.iter().all(|run| hidden.runs.contains(&run.id)));
    // The flow's first and last blocks: a framed paragraph is not in the flow (§4.20).
    let mut flow_blocks = blocks.iter().enumerate().filter(|(index, _)| !parsed.frames.get(index).is_some_and(|f| f.drop_cap.is_none())).map(|(_, b)| b);
    let first_space_before = match flow_blocks.next() {
        Some(FlowBlock::Paragraph(p)) => Some(p).filter(shown).map_or(0, |p| p.format.space_before),
        _ => 0,
    };
    let last_space_after = match blocks.iter().enumerate().rev().find(|(index, _)| !parsed.frames.get(index).is_some_and(|f| f.drop_cap.is_none())).map(|(_, b)| b) {
        Some(FlowBlock::Paragraph(p)) => Some(p).filter(shown).map_or(0, |p| p.format.space_after),
        _ => 0,
    };
    // A shape, chart, VML object or content control inside a run is not drawn by the part's layout, and the parser keeps no
    // diagnostic for a drawn object, so the part is marked here: it has more runs with objects than the pictures it draws.
    let objects = Tree::parse(bytes).map_or(usize::MAX, |tree| {
        tree.root().descendants().filter(|r| is_w(*r, "r") && r.descendants().any(|n| is_w(n, "drawing") || is_w(n, "pict") || is_w(n, "object"))).count()
    });
    let drawn = pictures.values().filter(|p| p.asset.mime != crate::chart::CHART_MIME && p.asset.mime != crate::drawing::SHAPE_MIME && p.asset.mime != crate::diagram::DIAGRAM_MIME).count() + anchors.len();
    let drawable = parsed.drawable && objects <= drawn;
    Some(PartContent { blocks, left_indents, table_rows, table_insets, mark_styles, list_markers, list_layouts, tab_sets, hidden, word_breaks, default_tab_stop, justify_squeeze: !legacy_tables, drawable, has_fields, first_space_before, last_space_after, frames: parsed.frames, pictures, anchor_runs, anchors })
}

/// Puts the pictures of the document's header and footer parts into the asset store, as the body's are put when the document is
/// opened, so the renderer reads them (§4.21). The store keeps one copy of each picture.
pub(crate) fn store_part_images(package: &Package, doc_part: &str, assets: &dyn AssetStore) -> DltResult<()> {
    for rel in write::read_rels(package, doc_part)? {
        if rel.external || !(rel.rel_type.ends_with("/header") || rel.rel_type.ends_with("/footer")) {
            continue;
        }
        let Ok(part) = opc::resolve_target(doc_part, &rel.target) else { continue };
        let Ok(part_rels) = write::read_rels(package, &part) else { continue };
        for image in part_rels.iter().filter(|r| !r.external && r.rel_type.ends_with("/image")) {
            let Ok(name) = opc::resolve_target(&part, &image.target) else { continue };
            let Ok(bytes) = package.part(&name) else { continue };
            assets.put(bytes, parse::mime_for(&name))?;
        }
    }
    Ok(())
}

/// The top and bottom edge (EMU) of a set of primitives; `None` when there are none.
fn vertical_extent(primitives: &[Primitive]) -> Option<(i64, i64)> {
    let mut extent: Option<(i64, i64)> = None;
    for primitive in primitives {
        let (top, bottom) = match primitive {
            Primitive::Line { from, to, .. } => (from.y.min(to.y), from.y.max(to.y)),
            Primitive::Text { bounds, .. }
            | Primitive::Shape { bounds, .. }
            | Primitive::Image { bounds, .. }
            | Primitive::Path { bounds, .. } => (bounds.y, bounds.y + bounds.height),
        };
        extent = Some(match extent {
            Some((t, b)) => (t.min(top), b.max(bottom)),
            None => (top, bottom),
        });
    }
    extent
}

/// Moves a primitive by `dy` (EMU) along the page's vertical axis.
fn translate(primitive: &mut Primitive, dy: i64) {
    match primitive {
        Primitive::Text { bounds, origin, .. } => {
            bounds.y += dy;
            origin.y += dy;
        }
        Primitive::Line { from, to, .. } => {
            from.y += dy;
            to.y += dy;
        }
        Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => bounds.y += dy,
    }
}

/// A node clip (`RenderPage::node_clips`) moved by `dx` and `dy` (EMU). A part laid out on its own page and drawn on another
/// (a header or footer, a text box, a note) moves the clips of its cells with its primitives, or the clipped content would be cut
/// in the wrong place.
pub(crate) fn shift_clip(clip: &NodeClip, dx: i64, dy: i64) -> NodeClip {
    let Rect { x, y, width, height } = clip.rect;
    NodeClip { node_id: clip.node_id.clone(), rect: Rect { x: x + dx, y: y + dy, width, height } }
}

/// What one header or footer draws on a page: its primitives and the clips of the nodes among them that reach outside their
/// table cell, both in page coordinates.
#[derive(Clone, Debug, Default)]
struct EdgeContent {
    primitives: Vec<Primitive>,
    clips: Vec<NodeClip>,
    /// The `DOC_CONTENT_CLIPPED` reports of its tables (a cell of an exact row that hides its text).
    clipped: Vec<Diagnostic>,
    /// Its text frames and where they stand on the page (§4.20).
    frames: Vec<(TextFrame, Rect)>,
    /// Its anchored pictures that text wraps around, placed on the page (from the page's corner; §4.21).
    floats: Vec<flow::FloatWrap>,
}

/// The primitives of one header or footer on one page, with their cell clips. The part is laid out on a page of the page's size
/// with the section's side margins and no top or bottom margin, then moved: the header block goes to `distance` from the top
/// edge, and the footer block ends `distance` from the bottom edge.
#[allow(clippy::too_many_arguments)]
fn edge_primitives(
    content: &PartContent,
    edge: Edge,
    page: &Size,
    setup: &PageSetup,
    distance: i64,
    values: PageValues,
    styles: &BTreeMap<String, Style>,
    context: &EngineContext<'_>,
) -> DltResult<(EdgeContent, i64)> {
    let mut blocks = content.blocks.clone();
    if content.has_fields {
        substitute(&mut blocks, values);
    }
    crate::pitch::derive_blocks_with(&mut blocks, context.renderer, &content.mark_styles, &content.hidden.runs)?;
    // Framed paragraphs leave the flow: the next block starts where they would have, and each frame is laid out on its own
    // (§4.20, `header_frame_cases.py` F1).
    let (blocks, groups) = text_frame::split_frames(blocks, &content.frames);
    let ids: Vec<Id> = blocks.iter().map(|block| model::block_id(block).cloned().unwrap_or_default()).collect();
    let spacing: Vec<(i64, i64)> = blocks
        .iter()
        .map(|block| match block {
            FlowBlock::Paragraph(p) => (p.format.space_before, p.format.space_after),
            _ => (0, 0),
        })
        .collect();
    let width = page.width - setup.margin_left - setup.margin_right;
    let laid = lay_part(content, blocks, page, setup.margin_left, width, styles, context)?;
    let clipped: Vec<Diagnostic> = laid.diagnostics.iter().filter(|d| d.code == flow::DOC_CONTENT_CLIPPED).cloned().collect();
    // The block is measured by its line boxes, as Word measures it; a block without line boxes by its glyph boxes. A block of
    // empty paragraphs takes its room like one with text (word-layout-model.md §4.39, `empty_footer_cases.py`: an empty 10 pt
    // exact paragraph ends the body 46 pt above the page bottom under a 14 pt margin). Its lines also place the frames anchored
    // to them (`May_12_04`: the page number stands on the footer's empty paragraph).
    let extent = line_box_extent(&laid.regions).or_else(|| vertical_extent(&laid.primitives));
    let (dy, room) = match extent {
        // The block of the header starts `first_space_before` above its first line, and the block of the footer ends
        // `last_space_after` below its last line. The room the block takes from the page edge: its distance, the block itself,
        // and the space after its last line.
        Some((top, bottom)) => (
            match edge {
                Edge::Header => distance - (top - content.first_space_before),
                Edge::Footer => page.height - distance - (bottom + content.last_space_after),
            },
            distance + (bottom - top) + content.last_space_after,
        ),
        None => (if edge == Edge::Header { distance } else { page.height - distance }, 0),
    };
    let mut primitives = laid.primitives;
    for primitive in &mut primitives {
        translate(primitive, dy);
    }
    let mut clips: Vec<NodeClip> = laid.clips.iter().map(|clip| shift_clip(clip, 0, dy)).collect();
    // The frames do not take room from the body (`base`: the body starts below the header's flow and wraps around the frame).
    let margins = [setup.margin_left, setup.margin_top, setup.margin_right, setup.margin_bottom];
    let mut frames = Vec::with_capacity(groups.len());
    for group in groups {
        let anchor = anchor_top(&laid.regions, &ids, &spacing, group.next) + dy;
        let inner = lay_part(content, group.blocks, page, 0, group.frame.width.unwrap_or(width), styles, context)?;
        let text_width = inner.primitives.iter().filter_map(|p| match p {
            Primitive::Text { bounds, .. } => Some(bounds.x + bounds.width),
            _ => None,
        });
        let text_width = text_width.max().unwrap_or(0).max(0);
        let text_height = line_box_extent(&inner.regions).map_or(0, |(_, bottom)| bottom.max(0));
        let size = text_frame::frame_size(&group.frame, text_width, text_height);
        let rect = text_frame::frame_rect(&group.frame, size, page, margins, anchor);
        for mut primitive in inner.primitives {
            text_frame::shift(&mut primitive, rect.x, rect.y);
            primitives.push(primitive);
        }
        clips.extend(inner.clips.iter().map(|clip| shift_clip(clip, rect.x, rect.y)));
        frames.push((group.frame, rect));
    }
    let floats = place_anchors(content, &mut primitives, page, margins, context.renderer);
    Ok((EdgeContent { primitives, clips, clipped, frames, floats }, room))
}

/// Draws the anchored pictures of a part where Word puts them (§4.21, `header_picture_cases.py`): each takes the place of its
/// run's placeholder, which stands in its line where the anchor is; `wp:positionH` and `wp:positionV` place it from there, the
/// page, or the section's margins (`flow::float_frame`). A picture behind the text (`behindDoc`) goes under the part's text, the
/// others over it. VML WordArt (Word's text watermark) is drawn as its glyph outlines (`drawing::word_art_path`, §4.31). Returns
/// those text wraps around, placed from the page's corner.
fn place_anchors(content: &PartContent, primitives: &mut Vec<Primitive>, page: &Size, margins: [i64; 4], renderer: &dyn designllm_contracts::RenderProvider) -> Vec<flow::FloatWrap> {
    let mut floats = Vec::new();
    if content.anchors.is_empty() {
        return floats;
    }
    let mut behind = Vec::new();
    let mut front = Vec::new();
    primitives.retain(|primitive| {
        let Primitive::Shape { node_id, bounds, .. } = primitive else { return true };
        let Some(anchor) = content.anchors.get(node_id) else { return true };
        let rect = flow::float_frame(&anchor.wrap, page.clone(), margins, (bounds.x, bounds.y));
        let drawn = match &anchor.drawing {
            crate::drawing::PartDrawing::Picture(asset) => {
                Some(Primitive::Image { node_id: node_id.clone(), bounds: rect, asset: asset.clone(), fit: None, image_crop_pixel_rect: None, style: anchor.style.clone() })
            }
            crate::drawing::PartDrawing::Text(art) => crate::drawing::word_art_path(art, node_id, rect, renderer),
        };
        if let Some(drawn) = drawn {
            if anchor.behind { behind.push(drawn) } else { front.push(drawn) }
        }
        if anchor.wrap.mode != flow::WrapMode::NoWrap {
            let at = |offset: i64| flow::FloatAxis { from: "page".into(), offset, align: None };
            floats.push(flow::FloatWrap { horizontal: at(rect.x), vertical: at(rect.y), ..anchor.wrap.clone() });
        }
        false
    });
    primitives.splice(0..0, behind);
    primitives.extend(front);
    floats
}

/// A part's blocks laid out on one page of the page's height, `width` wide from `left`, with no top margin.
struct LaidPart {
    primitives: Vec<Primitive>,
    clips: Vec<NodeClip>,
    regions: Vec<SourceRegion>,
    diagnostics: Vec<Diagnostic>,
}

fn lay_part(content: &PartContent, blocks: Vec<FlowBlock>, page: &Size, left: i64, width: i64, styles: &BTreeMap<String, Style>, context: &EngineContext<'_>) -> DltResult<LaidPart> {
    let frame = PageSetup {
        size: page.clone(),
        margin_left: left,
        margin_top: 0,
        margin_right: (page.width - left - width).max(0),
        margin_bottom: 0,
        ..Default::default()
    };
    let document = FlowDocument { sections: vec![Section { id: "header-footer".to_string(), setup: frame, blocks }], styles: styles.clone() };
    let options = flow::LayoutOptions {
        model: flow::LayoutModel::Word,
        left_indents: Some(&content.left_indents),
        table_rows: Some(&content.table_rows),
        table_insets: Some(&content.table_insets),
        mark_styles: Some(&content.mark_styles),
        list_markers: Some(&content.list_markers),
        list_layouts: Some(&content.list_layouts),
        tab_sets: Some(&content.tab_sets),
        default_tab_stop: content.default_tab_stop,
        justify_squeeze: content.justify_squeeze,
        distributed: Some(&content.word_breaks.distributed),
        hidden: Some(&content.hidden),
        word_breaks: Some(&content.word_breaks.paragraphs),
        east_asian_langs: Some(&content.word_breaks.langs),
        inline_pictures: Some(&content.pictures),
        zero_advance: Some(&content.anchor_runs),
        ..Default::default()
    };
    let scene = flow::layout_flow_with_options(&document, &[], options, context)?;
    let diagnostics = scene.diagnostics;
    let page = scene.pages.into_iter().next();
    Ok(match page {
        // A chart or a `wps` shape in a line keeps its height and is not drawn (`chart::draw_inline` and
        // `drawing::draw_inline_shapes` draw the body's).
        Some(page) => LaidPart {
            primitives: page
                .primitives
                .into_iter()
                .filter(|p| !matches!(p, Primitive::Image { asset, .. } if asset.mime == crate::chart::CHART_MIME || asset.mime == crate::drawing::SHAPE_MIME || asset.mime == crate::diagram::DIAGRAM_MIME))
                .collect(),
            clips: page.node_clips,
            regions: page.source_map,
            diagnostics,
        },
        None => LaidPart { primitives: Vec::new(), clips: Vec::new(), regions: Vec::new(), diagnostics },
    })
}

/// The top of the place in the flow of a frame followed by the flow's block `next`, in the coordinates of the flow laid out
/// with `regions`: the top of that block above its space before, else the bottom of the block before it below its space after,
/// else the top of the flow.
fn anchor_top(regions: &[SourceRegion], ids: &[Id], spacing: &[(i64, i64)], next: usize) -> i64 {
    let extent = |id: &Id| line_box_extent(&regions.iter().filter(|r| &r.node_id == id).cloned().collect::<Vec<_>>());
    if let Some((top, _)) = ids.get(next).and_then(|id| extent(id)) {
        return top - spacing[next].0;
    }
    match next.checked_sub(1).and_then(|before| ids.get(before).and_then(|id| extent(id)).map(|(_, bottom)| bottom + spacing[before].1)) {
        Some(bottom) => bottom,
        None => 0,
    }
}

/// The top and bottom of the line boxes of a laid-out block (the regions of its blocks), or None when it has none.
pub(crate) fn line_box_extent(regions: &[SourceRegion]) -> Option<(i64, i64)> {
    regions.iter().map(|r| (r.bounds.y, r.bounds.y + r.bounds.height)).reduce(|(t0, b0), (t, b)| (t0.min(t), b0.max(b)))
}

/// The top margin of each section's body in EMU, as (default, first page). Word's header rule: a header starts the body below its
/// block when the block is taller than the top margin, also when its paragraphs are empty (§4.39). A title page has its own
/// first-page header. A section without header parts keeps its margin.
pub(crate) fn body_tops(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(i64, i64)>> {
    body_edges(artifact, context, Edge::Header)
}

/// The bottom margin of each section's body in EMU, as (default, first page). Word's footer rule: a footer ends the body above its
/// block, also when its paragraphs are empty (§4.39), so a page with a tall footer has its body end higher. A title page has its
/// own first-page footer. A section without footer parts keeps its margin.
pub(crate) fn body_bottoms(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(i64, i64)>> {
    body_edges(artifact, context, Edge::Footer)
}

/// The margin of each section's body on the edge `edge`, in EMU as (default, first page): the larger of the section's margin and
/// the room its header or footer takes on that edge.
fn body_edges(artifact: &Artifact, context: &EngineContext<'_>, edge: Edge) -> DltResult<Vec<(i64, i64)>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = internal_rels(&package, &original.doc_part)?;
    let all_refs = section_page_refs(artifact, &package, &original.doc_part)?;
    let mut parts: BTreeMap<String, Option<PartContent>> = BTreeMap::new();
    // The room a header or footer part takes from its page edge on a page of `section`, 0 when the part is missing.
    let mut room = |name: Option<&str>, distance: i64, section: &Section, values: PageValues| -> i64 {
        let Some(name) = name else { return 0 };
        if !parts.contains_key(name) {
            let loaded = load_part(&package, &rels, &original.styles, original.legacy_tables, original.default_tab_stop, name);
            parts.insert(name.to_string(), loaded);
        }
        let Some(content) = parts.get(name).and_then(Option::as_ref) else { return 0 };
        match edge_primitives(content, edge, &section.setup.size, &section.setup, distance, values, &document.styles, context) {
            Ok((_, extent)) => extent,
            Err(_) => 0,
        }
    };
    let mut margins = Vec::with_capacity(document.sections.len());
    for (section, page_refs) in document.sections.iter().zip(&all_refs) {
        let (margin, slots, distance, fixed) = match edge {
            Edge::Header => (section.setup.margin_top, &page_refs.header, page_refs.header_distance, page_refs.fixed_top),
            Edge::Footer => (section.setup.margin_bottom, &page_refs.footer, page_refs.footer_distance, page_refs.fixed_bottom),
        };
        if fixed {
            margins.push((margin, margin));
            continue;
        }
        let values = PageValues { page: 1, pages: 1, section_pages: 1, page_format: page_refs.page_format };
        let default = room(slots.default.as_deref(), distance, section, values);
        let first = if page_refs.title_page { room(slots.first.as_deref(), distance, section, values) } else { default };
        margins.push((margin.max(default), margin.max(first)));
    }
    Ok(margins)
}

/// The text frames of each section's header and footer that the body wraps around (`flow::LayoutOptions::edge_frames`), by
/// section id: those of its pages other than the first, then those of its first page. Word wraps body text around a header's
/// frame and starts a table below it, on every page that shows the header (§4.20, `header_frame_cases.py` `base`, `tbl15`).
pub(crate) fn edge_frames(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeMap<Id, [Vec<flow::FloatWrap>; 2]>> {
    let mut out = BTreeMap::new();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = internal_rels(&package, &original.doc_part)?;
    let all_refs = section_page_refs(artifact, &package, &original.doc_part)?;
    let mut parts: BTreeMap<String, Option<PartContent>> = BTreeMap::new();
    for (section, page_refs) in document.sections.iter().zip(&all_refs) {
        let values = PageValues { page: 1, pages: 1, section_pages: 1, page_format: page_refs.page_format };
        let mut kinds: [Vec<flow::FloatWrap>; 2] = Default::default();
        for (kind, first) in [(0, false), (1, true)] {
            for (edge, slots, distance) in [(Edge::Header, &page_refs.header, page_refs.header_distance), (Edge::Footer, &page_refs.footer, page_refs.footer_distance)] {
                let name = if first && page_refs.title_page { slots.first.as_deref() } else { slots.default.as_deref() };
                let Some(name) = name else { continue };
                if !parts.contains_key(name) {
                    let loaded = load_part(&package, &rels, &original.styles, original.legacy_tables, original.default_tab_stop, name);
                    parts.insert(name.to_string(), loaded);
                }
                let wraps = |c: &&PartContent| !c.frames.is_empty() || c.anchors.values().any(|a| a.wrap.mode != flow::WrapMode::NoWrap);
                let Some(content) = parts.get(name).and_then(Option::as_ref).filter(wraps) else { continue };
                let Ok((drawn, _)) = edge_primitives(content, edge, &section.setup.size, &section.setup, distance, values, &document.styles, context) else { continue };
                for (index, (frame, rect)) in drawn.frames.iter().enumerate() {
                    if let Some(float) = text_frame::float_of(frame, *rect, format!("{name}#frame{index}")) {
                        kinds[kind].push(float);
                    }
                }
                kinds[kind].extend(drawn.floats);
            }
        }
        if kinds.iter().any(|frames| !frames.is_empty()) {
            out.insert(section.id.clone(), kinds);
        }
    }
    Ok(out)
}

fn distance_emu(twips: Option<&str>) -> i64 {
    match twips.and_then(units::parse_int) {
        Some(value) => units::twips_to_emu(value).unwrap_or(DEFAULT_DISTANCE),
        None => DEFAULT_DISTANCE,
    }
}

/// The references of one section as its `sectPr` gives them, before inheritance.
pub(crate) fn section_refs(sect: Option<Node<'_, '_>>, rels: &BTreeMap<String, String>) -> SectionRefs {
    let mut refs = SectionRefs { header_distance: DEFAULT_DISTANCE, footer_distance: DEFAULT_DISTANCE, ..SectionRefs::default() };
    let Some(sect) = sect else { return refs };
    for child in tree::elements(sect) {
        if is_w(child, "headerReference") || is_w(child, "footerReference") {
            let part = child.attribute((tree::NS_R, "id")).and_then(|id| rels.get(id)).cloned();
            let slot = if is_w(child, "headerReference") { &mut refs.header } else { &mut refs.footer };
            match (w_attr(child, "type"), part) {
                (Some("default"), Some(name)) => slot.default = Some(name),
                (Some("first"), Some(name)) => slot.first = Some(name),
                (Some("even"), Some(name)) => slot.even = Some(name),
                _ => {}
            }
        } else if is_w(child, "titlePg") {
            refs.title_page = !matches!(w_attr(child, "val"), Some("0" | "false" | "off"));
        } else if is_w(child, "pgMar") {
            refs.header_distance = distance_emu(w_attr(child, "header"));
            refs.footer_distance = distance_emu(w_attr(child, "footer"));
            let negative = |name: &str| w_attr(child, name).and_then(units::parse_int).is_some_and(|v| v < 0);
            refs.fixed_top = negative("top");
            refs.fixed_bottom = negative("bottom");
        } else if is_w(child, "pgNumType") {
            refs.page_start = w_attr(child, "start").and_then(units::parse_int).and_then(|n| u32::try_from(n).ok());
            refs.page_format = match w_attr(child, "fmt") {
                Some("upperRoman") => PageNumberFormat::UpperRoman,
                Some("lowerRoman") => PageNumberFormat::LowerRoman,
                _ => PageNumberFormat::Decimal,
            };
        }
    }
    refs
}

/// The references of each section after inheritance: a type a section does not reference takes the previous section's.
pub(crate) fn inherit(raw: &[SectionRefs]) -> Vec<SectionRefs> {
    let mut resolved: Vec<SectionRefs> = Vec::with_capacity(raw.len());
    for section in raw {
        let mut next = section.clone();
        if let Some(previous) = resolved.last() {
            next.header.inherit(&previous.header);
            next.footer.inherit(&previous.footer);
        }
        resolved.push(next);
    }
    resolved
}

/// The references of each section of the artifact's document after inheritance (see [`inherit`]), read from the original
/// package `package` and its main document part `doc_part`.
pub(crate) fn section_page_refs(artifact: &Artifact, package: &Package, doc_part: &str) -> DltResult<Vec<SectionRefs>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let rels = internal_rels(package, doc_part)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let tree = Tree::parse(package.part(doc_part)?)?;
    let raw: Vec<SectionRefs> = document
        .sections
        .iter()
        .map(|section| {
            match records.get(&section.id) {
                Some(Rec::Section { sect: Some(path), .. }) => section_refs(tree::node_at(tree.root(), path), &rels),
                // A section made by a section break: the page settings of the copied `sectPr`, no part of its own.
                Some(Rec::Section { sect: None, like: Some(path) }) => {
                    let mut refs = section_refs(tree::node_at(tree.root(), path), &rels);
                    refs.header = TypedParts::default();
                    refs.footer = TypedParts::default();
                    refs
                }
                _ => section_refs(None, &rels),
            }
        })
        .collect();
    Ok(inherit(&raw))
}

/// The page numbers of a laid-out document, page by page.
pub(crate) struct PageNumbers {
    /// The section index of each page; `None` for a page that no section owns.
    pub(crate) section: Vec<Option<usize>>,
    /// The number of each page: its section's first page number plus its place in the section (0 for a page no section owns).
    pub(crate) number: Vec<u32>,
    /// The number of pages of each section.
    pub(crate) section_pages: Vec<u32>,
}

/// The page numbers of `scene`, whose sections are `sections` and whose references are `refs` (see [`section_page_refs`]).
pub(crate) fn page_numbers(scene: &RenderScene, sections: &[Section], refs: &[SectionRefs]) -> PageNumbers {
    let index_of: BTreeMap<&str, usize> = sections.iter().enumerate().map(|(k, s)| (s.id.as_str(), k)).collect();
    // Each page carries its section in its id: `{section id}/page/{n}` (see the flow layout).
    let section: Vec<Option<usize>> = scene
        .pages
        .iter()
        .map(|page| page.id.rsplit_once("/page/").and_then(|(id, _)| index_of.get(id).copied()))
        .collect();
    let mut section_pages = vec![0u32; sections.len()];
    for k in section.iter().flatten() {
        section_pages[*k] += 1;
    }
    let mut first_number = vec![0u32; sections.len()];
    let mut next_number = 1u32;
    for (k, r) in refs.iter().enumerate() {
        first_number[k] = r.page_start.unwrap_or(next_number);
        next_number = first_number[k] + section_pages[k];
    }
    let mut seen = vec![0u32; sections.len()];
    let number: Vec<u32> = section
        .iter()
        .map(|k| match k {
            Some(k) => {
                let n = first_number[*k] + seen[*k];
                seen[*k] += 1;
                n
            }
            None => 0,
        })
        .collect();
    PageNumbers { section, number, section_pages }
}

/// The text a page-number field shows for page `number`: the format its instruction's switch names, else the format of its
/// section (decimal for a page that no section owns).
pub(crate) fn page_number_text(number: u32, instruction: &str, section: Option<&SectionRefs>) -> String {
    let format = switch_format(instruction).unwrap_or_else(|| section.map_or(PageNumberFormat::Decimal, |s| s.page_format));
    page_text(number, format)
}

/// Whether the document's settings turn on `w:evenAndOddHeaders`.
pub(crate) fn even_and_odd_headers(package: &Package, doc_part: &str) -> DltResult<bool> {
    let rels = write::read_rels(package, doc_part)?;
    let settings = rels
        .iter()
        .find(|r| r.rel_type == engine::REL_SETTINGS && !r.external)
        .and_then(|r| opc::resolve_target(doc_part, &r.target).ok())
        .unwrap_or_else(|| engine::SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&settings) else { return Ok(false) };
    let tree = Tree::parse(bytes)?;
    Ok(tree
        .root()
        .descendants()
        .any(|n| is_w(n, "evenAndOddHeaders") && !matches!(w_attr(n, "val"), Some("0" | "false" | "off"))))
}

/// The internal relationships of the document part: relationship id to package part name.
pub(crate) fn internal_rels(package: &Package, doc_part: &str) -> DltResult<BTreeMap<String, String>> {
    Ok(write::read_rels(package, doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(doc_part, &r.target).unwrap_or_default()))
        .collect())
}

/// Adds the headers and footers of each section to the pages of `scene`. The scene is left as it is when no section
/// references a header or footer part.
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = internal_rels(&package, &original.doc_part)?;
    let refs = section_page_refs(artifact, &package, &original.doc_part)?;
    if refs.iter().all(|r| r.header == TypedParts::default() && r.footer == TypedParts::default()) {
        return Ok(());
    }
    let even_and_odd = even_and_odd_headers(&package, &original.doc_part)?;
    // A document opened before its header pictures were stored gets them now; a store that takes nothing leaves them undrawn.
    let _ = store_part_images(&package, &original.doc_part, context.assets);
    let sections = &document.sections;
    let numbers = page_numbers(scene, sections, &refs);
    let total = scene.pages.len() as u32;
    let mut parts: BTreeMap<String, Option<PartContent>> = BTreeMap::new();
    let mut cache: BTreeMap<(String, Edge, usize, u32, u32, u32), EdgeContent> = BTreeMap::new();
    let mut seen = vec![0u32; sections.len()];
    let mut notes: Vec<Diagnostic> = Vec::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();
    for (page_index, page) in scene.pages.iter_mut().enumerate() {
        let Some(k) = numbers.section[page_index] else { continue };
        let local = seen[k];
        seen[k] += 1;
        let number = numbers.number[page_index];
        let page_refs = &refs[k];
        let values = PageValues { page: number, pages: total, section_pages: numbers.section_pages[k], page_format: page_refs.page_format };
        let kind = page_kind(page_refs.title_page, even_and_odd, local == 0, number);
        let mut under = 0;
        for edge in [Edge::Header, Edge::Footer] {
            let (slots, distance) = match edge {
                Edge::Header => (&page_refs.header, page_refs.header_distance),
                Edge::Footer => (&page_refs.footer, page_refs.footer_distance),
            };
            let Some(name) = slots.get(kind) else { continue };
            if !parts.contains_key(name) {
                let loaded = load_part(&package, &rels, &original.styles, original.legacy_tables, original.default_tab_stop, name);
                parts.insert(name.to_string(), loaded);
            }
            let Some(content) = parts.get(name).and_then(Option::as_ref) else {
                if reported.insert(format!("missing {name}")) {
                    let message = format!("header or footer part {name} cannot be read; it is not drawn");
                    notes.push(diag::info(diag::HEADER_FOOTER_NOT_RENDERED, message, Some(&sections[k].id)));
                }
                continue;
            };
            if !content.drawable && reported.insert(format!("partial {name}")) {
                let message = format!("header or footer part {name} has content the preview does not draw in full");
                notes.push(diag::info(diag::HEADER_FOOTER_NOT_RENDERED, message, Some(&sections[k].id)));
            }
            let key = if content.has_fields {
                (name.to_string(), edge, k, number, total, numbers.section_pages[k])
            } else {
                (name.to_string(), edge, k, 0, 0, 0)
            };
            if !cache.contains_key(&key) {
                let drawn = match edge_primitives(
                    content,
                    edge,
                    &page.size,
                    &sections[k].setup,
                    distance,
                    values,
                    &document.styles,
                    context,
                ) {
                    Ok((drawn, _)) => drawn,
                    Err(error) => {
                        let message = format!("header or footer part {name} cannot be laid out: {}", error.message);
                        notes.push(diag::info(diag::HEADER_FOOTER_NOT_RENDERED, message, Some(&sections[k].id)));
                        EdgeContent::default()
                    }
                };
                cache.insert(key.clone(), drawn);
            }
            let drawn = &cache[&key];
            // The header and footer are drawn under the body: body text shows over a header picture, behind the text or not
            // (§4.21, `header_picture_cases.py` `a_front`, `a_behind`).
            page.primitives.splice(under..under, drawn.primitives.iter().cloned());
            under += drawn.primitives.len();
            page.node_clips.extend(drawn.clips.iter().cloned());
            // A header drawn on many pages reports its hidden content once.
            for d in &drawn.clipped {
                if !notes.iter().any(|n| n.code == d.code && n.node_id == d.node_id) {
                    notes.push(d.clone());
                }
            }
        }
    }
    scene.diagnostics.extend(notes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{document_of, DocxEngine};
    use crate::template::DOCX_MIME;
    use crate::word_axes::Assets;
    use designllm_contracts::{ArtifactKind, AssetStore, EngineAdapter, OpenInput, ParagraphFormat, Paragraph};
    use designllm_render::Renderer;
    use std::path::PathBuf;

    fn refs_with(header: TypedParts, footer: TypedParts, title_page: bool) -> SectionRefs {
        SectionRefs { header, footer, title_page, header_distance: 1, footer_distance: 2, fixed_top: false, fixed_bottom: false, page_start: None, page_format: PageNumberFormat::Decimal }
    }

    fn named(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    #[test]
    fn a_page_takes_the_first_even_or_default_type() {
        assert_eq!(page_kind(true, true, true, 1), PageKind::First);
        assert_eq!(page_kind(false, true, true, 1), PageKind::Default);
        assert_eq!(page_kind(true, false, false, 2), PageKind::Default);
        assert_eq!(page_kind(false, true, false, 4), PageKind::Even);
        assert_eq!(page_kind(false, false, false, 4), PageKind::Default);
    }

    #[test]
    fn a_type_a_section_does_not_reference_is_inherited_and_the_title_page_is_not() {
        let first = refs_with(
            TypedParts { default: named("h1"), first: named("h1-first"), even: None },
            TypedParts { default: named("f1"), first: None, even: None },
            true,
        );
        let mut second = refs_with(TypedParts { default: None, first: None, even: named("h2-even") }, TypedParts::default(), false);
        second.page_start = Some(5);
        let resolved = inherit(&[first, second]);
        assert_eq!(resolved[1].header.default.as_deref(), Some("h1"));
        assert_eq!(resolved[1].header.first.as_deref(), Some("h1-first"));
        assert_eq!(resolved[1].header.even.as_deref(), Some("h2-even"));
        assert_eq!(resolved[1].footer.default.as_deref(), Some("f1"));
        assert_eq!(resolved[1].header_distance, 1);
        assert_eq!(resolved[1].page_start, Some(5));
        assert!(!resolved[1].title_page);
    }

    #[test]
    fn page_fields_are_named_by_their_instruction() {
        assert_eq!(field_token(" PAGE \\* MERGEFORMAT "), Some(PAGE_TOKEN));
        assert_eq!(field_token("NUMPAGES"), Some(NUMPAGES_TOKEN));
        assert_eq!(field_token(" SECTIONPAGES "), Some(SECTIONPAGES_TOKEN));
        assert_eq!(field_token(" DATE \\@ \"yyyy\" "), None);
        assert_eq!(field_token("PAGEREF _Toc1"), None);
    }

    #[test]
    fn substitution_fills_the_page_values_in_every_run() {
        let text = format!("Page {PAGE_TOKEN} of {NUMPAGES_TOKEN} ({SECTIONPAGES_TOKEN})");
        let mut blocks = vec![FlowBlock::Paragraph(Paragraph {
            id: "p".into(),
            runs: vec![TextRun::new("r".to_string(), text)],
            style_ref: None,
            format: ParagraphFormat::default(),
        })];
        substitute(&mut blocks, PageValues { page: 3, pages: 12, section_pages: 5, page_format: PageNumberFormat::Decimal });
        let FlowBlock::Paragraph(paragraph) = &blocks[0] else { panic!("paragraph expected") };
        assert_eq!(paragraph.runs[0].text, "Page 3 of 12 (5)");
        assert!(!has_page_field(&blocks));
    }

    #[test]
    fn a_page_field_result_is_a_placeholder_and_its_cached_text_is_dropped() {
        let xml = br#"<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE \* MERGEFORMAT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:ftr>"#;
        let styles = StyleTable::parse(None).unwrap();
        let part = parse::parse_part(xml, &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(paragraph) = &part.blocks[0] else { panic!("paragraph expected") };
        let texts: Vec<&str> = paragraph.runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(texts, ["Page ", PAGE_TOKEN]);
        assert!(part.drawable);
    }

    #[test]
    fn a_simple_page_field_is_a_placeholder_too() {
        let xml = br#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t xml:space="preserve">Of </w:t></w:r><w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>5</w:t></w:r></w:fldSimple></w:p></w:hdr>"#;
        let styles = StyleTable::parse(None).unwrap();
        let part = parse::parse_part(xml, &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(paragraph) = &part.blocks[0] else { panic!("paragraph expected") };
        let texts: Vec<&str> = paragraph.runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(texts, ["Of ", NUMPAGES_TOKEN]);
    }

    #[test]
    fn a_page_switch_names_the_format_of_the_page_number() {
        assert_eq!(field_token(" PAGE \\* ROMAN "), Some(PAGE_UPPER_ROMAN_TOKEN));
        assert_eq!(field_token(" PAGE \\* roman \\* MERGEFORMAT "), Some(PAGE_LOWER_ROMAN_TOKEN));
        assert_eq!(field_token(" PAGE \\*Arabic"), Some(PAGE_DECIMAL_TOKEN));
        assert_eq!(field_token(" PAGE \\* MERGEFORMAT "), Some(PAGE_TOKEN));
        assert_eq!(field_token(" PAGEREF _Toc1 \\* ROMAN "), None);
    }

    #[test]
    fn the_section_format_applies_to_a_page_without_a_switch_only() {
        let values = PageValues { page: 3, pages: 4, section_pages: 2, page_format: PageNumberFormat::LowerRoman };
        let text = format!("{PAGE_TOKEN} | {PAGE_UPPER_ROMAN_TOKEN} | {PAGE_DECIMAL_TOKEN} | {NUMPAGES_TOKEN} | {SECTIONPAGES_TOKEN}");
        let mut blocks = vec![FlowBlock::Paragraph(Paragraph {
            id: "p".into(),
            runs: vec![TextRun::new("r".to_string(), text)],
            style_ref: None,
            format: ParagraphFormat::default(),
        })];
        assert!(has_page_field(&blocks));
        substitute(&mut blocks, values);
        let FlowBlock::Paragraph(paragraph) = &blocks[0] else { panic!("paragraph expected") };
        assert_eq!(paragraph.runs[0].text, "iii | III | 3 | 4 | 2");
        assert!(!has_page_field(&blocks));
    }

    #[test]
    fn a_zero_page_number_stays_in_decimal() {
        assert_eq!(page_text(0, PageNumberFormat::LowerRoman), "0");
        assert_eq!(page_text(4, PageNumberFormat::UpperRoman), "IV");
    }

    #[test]
    fn a_section_format_is_read_from_its_page_number_type() {
        fn format_of(xml: &[u8]) -> PageNumberFormat {
            let tree = Tree::parse(xml).unwrap();
            section_refs(Some(tree.root()), &BTreeMap::new()).page_format
        }
        let ns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let lower = format!(r#"<w:sectPr xmlns:w="{ns}"><w:pgNumType w:fmt="lowerRoman" w:start="1"/></w:sectPr>"#);
        assert_eq!(format_of(lower.as_bytes()), PageNumberFormat::LowerRoman);
        let upper = format!(r#"<w:sectPr xmlns:w="{ns}"><w:pgNumType w:fmt="upperRoman"/></w:sectPr>"#);
        assert_eq!(format_of(upper.as_bytes()), PageNumberFormat::UpperRoman);
        let start_only = format!(r#"<w:sectPr xmlns:w="{ns}"><w:pgNumType w:start="5"/></w:sectPr>"#);
        assert_eq!(format_of(start_only.as_bytes()), PageNumberFormat::Decimal);
        let letters = format!(r#"<w:sectPr xmlns:w="{ns}"><w:pgNumType w:fmt="upperLetter"/></w:sectPr>"#);
        assert_eq!(format_of(letters.as_bytes()), PageNumberFormat::Decimal, "letter formats are not handled");
    }

    #[test]
    fn a_page_field_with_a_switch_keeps_its_placeholder_in_both_forms() {
        let ns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let complex = format!(
            r#"<w:ftr xmlns:w="{ns}"><w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE \* ROMAN </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:ftr>"#
        );
        let simple = format!(
            r#"<w:hdr xmlns:w="{ns}"><w:p><w:r><w:t xml:space="preserve">Of </w:t></w:r><w:fldSimple w:instr=" PAGE \* roman "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
        );
        let styles = StyleTable::parse(None).unwrap();
        let cases = [(complex, ["Page ", PAGE_UPPER_ROMAN_TOKEN]), (simple, ["Of ", PAGE_LOWER_ROMAN_TOKEN])];
        for (xml, expected) in cases {
            let part = parse::parse_part(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
            let FlowBlock::Paragraph(paragraph) = &part.blocks[0] else { panic!("paragraph expected") };
            let texts: Vec<&str> = paragraph.runs.iter().map(|run| run.text.as_str()).collect();
            assert_eq!(texts, expected);
        }
    }

    #[test]
    fn a_part_with_a_content_control_is_not_drawn_in_full() {
        let xml = br#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>Head</w:t></w:r></w:p><w:sdt/></w:hdr>"#;
        let styles = StyleTable::parse(None).unwrap();
        let part = parse::parse_part(xml, &styles, &BTreeMap::new(), &|_| None).unwrap();
        assert_eq!(part.blocks.len(), 2);
        assert!(!part.drawable);
    }

    #[test]
    fn the_extent_and_the_move_follow_the_primitives() {
        assert_eq!(vertical_extent(&[]), None);
        let mut line = Primitive::Line {
            node_id: "l".into(),
            from: designllm_contracts::Point { x: 0, y: 30 },
            to: designllm_contracts::Point { x: 5, y: 10 },
            style: Style::default(),
            arrow: false,
        };
        assert_eq!(vertical_extent(std::slice::from_ref(&line)), Some((10, 30)));
        translate(&mut line, 7);
        assert_eq!(vertical_extent(std::slice::from_ref(&line)), Some((17, 37)));
    }

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

    /// One header or footer part of a test document: its edge (`header` or `footer`), its type, the text of its lines and
    /// their number, and whether it starts with a DrawingML picture.
    struct TestPart<'a> {
        edge: &'a str,
        kind: &'a str,
        text: &'a str,
        lines: usize,
        picture: bool,
    }

    /// Opens a blank DOCX (bundled fonts only) whose body has `paragraphs` one-line paragraphs and whose headers and footers
    /// are `parts`. `title_page` turns on `w:titlePg`, `even_and_odd` turns on `w:evenAndOddHeaders`. Returns the artifact,
    /// its assets and renderer, and the ids of the body paragraphs.
    fn open_with_parts(parts: &[TestPart<'_>], title_page: bool, even_and_odd: bool, paragraphs: usize) -> (Artifact, Assets, Renderer, Vec<Id>) {
        open_with_margins(parts, title_page, even_and_odd, paragraphs, "1440")
    }

    /// [`open_with_parts`] with `top` as the `w:pgMar` top and bottom (twips).
    fn open_with_margins(parts: &[TestPart<'_>], title_page: bool, even_and_odd: bool, paragraphs: usize, top: &str) -> (Artifact, Assets, Renderer, Vec<Id>) {
        let body: String = (1..=paragraphs).map(|k| format!("<w:p><w:r><w:t>문단 {k}</w:t></w:r></w:p>")).collect();
        let mut references = String::new();
        let mut relationships = String::new();
        let mut overrides = String::new();
        let mut files = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let (reference, root) = if part.edge == "header" { ("headerReference", "hdr") } else { ("footerReference", "ftr") };
            let name = format!("{}{index}.xml", part.edge);
            let id = format!("rId{}{index}", part.edge);
            references += &format!(r#"<w:{reference} w:type="{}" r:id="{id}"/>"#, part.kind);
            relationships += &format!(r#"<Relationship Id="{id}" Type="{R_NS}/{}" Target="{name}"/>"#, part.edge);
            overrides += &format!(
                r#"<Override PartName="/word/{name}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{}+xml"/>"#,
                part.edge
            );
            let picture = if part.picture {
                format!(
                    r#"<w:p><w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}"><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rIdImage"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
                )
            } else {
                String::new()
            };
            let lines: String = (1..=part.lines).map(|k| format!("<w:p><w:r><w:t>{} {k}</w:t></w:r></w:p>", part.text)).collect();
            files.push((format!("word/{name}"), format!(r#"<w:{root} xmlns:w="{W_NS}" xmlns:r="{R_NS}">{picture}{lines}</w:{root}>"#)));
        }
        let title_page = if title_page { "<w:titlePg/>" } else { "" };
        let xml = format!(
            r#"<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body>{body}<w:sectPr>{references}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="{top}" w:right="1440" w:bottom="{top}" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>{title_page}</w:sectPr></w:body></w:document>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Header").unwrap()).unwrap();
        package.set_part("word/document.xml", xml.into_bytes()).unwrap();
        if even_and_odd {
            let settings = format!(r#"<w:settings xmlns:w="{W_NS}"><w:evenAndOddHeaders/></w:settings>"#);
            package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
        }
        for (name, text) in files {
            package.set_part(&name, text.into_bytes()).unwrap();
        }
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{relationships}</Relationships>")).into_bytes()).unwrap();
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        package.set_part("[Content_Types].xml", types.replace("</Types>", &format!("{overrides}</Types>")).into_bytes()).unwrap();
        let assets = Assets::default();
        let asset = assets.put(&package.encode().unwrap(), DOCX_MIME).unwrap();
        let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let artifact = DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Header".into(), asset }, &ctx).unwrap();
        let ids = document_of(&artifact).unwrap().sections[0]
            .blocks
            .iter()
            .filter_map(|block| match block {
                FlowBlock::Paragraph(p) => Some(p.id.clone()),
                _ => None,
            })
            .collect();
        (artifact, assets, renderer, ids)
    }

    /// The layout of [`open_with_parts`] and the ids of its body paragraphs.
    fn layout_with_parts(parts: &[TestPart<'_>], title_page: bool, even_and_odd: bool, paragraphs: usize) -> (RenderScene, Vec<Id>) {
        let (artifact, assets, renderer, ids) = open_with_parts(parts, title_page, even_and_odd, paragraphs);
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        (DocxEngine.layout(&artifact, &ctx).unwrap(), ids)
    }

    /// The text of the lines drawn on page `page`, in drawing order.
    fn drawn_text(scene: &RenderScene, page: usize) -> String {
        scene.pages[page]
            .primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Primitive::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// [`layout_with_parts`] with default-type headers only: each (type, number of one-line paragraphs).
    fn layout_with_headers(headers: &[(&str, usize)], title_page: bool, paragraphs: usize) -> (RenderScene, Vec<Id>) {
        let parts: Vec<TestPart<'_>> = headers
            .iter()
            .map(|&(kind, lines)| TestPart { edge: "header", kind, text: kind, lines, picture: false })
            .collect();
        layout_with_parts(&parts, title_page, false, paragraphs)
    }


    /// The top of the highest line of the body on page `page`.
    fn body_top(scene: &RenderScene, page: usize, ids: &[Id]) -> i64 {
        ids.iter()
            .filter_map(|id| {
                scene.pages[page]
                    .source_map
                    .iter()
                    .filter(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id == *id))
                    .map(|r| r.bounds.y)
                    .min()
            })
            .min()
            .expect("a body line on the page")
    }

    /// The bottom of the lowest header line on page `page` whose text starts with `prefix`.
    fn header_bottom(scene: &RenderScene, page: usize, prefix: &str) -> i64 {
        scene.pages[page]
            .primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Primitive::Text { bounds, text, .. } if text.starts_with(prefix) => Some(bounds.y + bounds.height),
                _ => None,
            })
            .max()
            .expect("a header line on the page")
    }

    #[test]
    fn a_header_taller_than_the_top_margin_pushes_the_first_body_line_below_it() {
        let (scene, ids) = layout_with_headers(&[("default", 6)], false, 3);
        let (top, header) = (body_top(&scene, 0, &ids), header_bottom(&scene, 0, "default"));
        assert!(top >= header, "the body starts at {top} EMU, above the header's bottom at {header} EMU");
    }

    #[test]
    fn a_negative_top_margin_is_kept_under_a_header_taller_than_it() {
        // bugs/docx-negative-page-margin.md, Word 16: w:top="-1440" with an 8-line header puts the first body line at 72 pt, as
        // w:top="1440" without a tall header does (w:top="1440" with it: 249 pt).
        let layout = |top: &str, lines: usize| {
            let parts = [TestPart { edge: "header", kind: "default", text: "default", lines, picture: false }];
            let (artifact, assets, renderer, ids) = open_with_margins(&parts, false, false, 3, top);
            let ctx = EngineContext { assets: &assets, renderer: &renderer };
            let scene = DocxEngine.layout(&artifact, &ctx).unwrap();
            (body_top(&scene, 0, &ids), artifact)
        };
        let (fixed, artifact) = layout("-1440", 8);
        assert_eq!(document_of(&artifact).unwrap().sections[0].setup.margin_top, crate::units::twips_to_emu(1440).unwrap());
        assert_eq!(fixed, layout("1440", 1).0, "the body starts at the margin");
        assert!(layout("1440", 8).0 > fixed, "a positive margin is pushed by the header");
    }

    #[test]
    fn a_header_within_the_top_margin_leaves_the_body_where_a_document_without_one_puts_it() {
        let (plain, plain_ids) = layout_with_headers(&[], false, 3);
        let (scene, ids) = layout_with_headers(&[("default", 1)], false, 3);
        assert_eq!(body_top(&scene, 0, &ids), body_top(&plain, 0, &plain_ids));
        assert!(header_bottom(&scene, 0, "default") <= body_top(&scene, 0, &ids));
    }

    #[test]
    fn a_first_page_header_taller_than_the_top_margin_moves_only_the_first_page_body() {
        let (scene, ids) = layout_with_headers(&[("default", 1), ("first", 6)], true, 80);
        assert!(scene.pages.len() >= 2, "{} pages", scene.pages.len());
        assert!(body_top(&scene, 0, &ids) >= header_bottom(&scene, 0, "first"));
        // The second page takes the one-line default header, so its body starts where a document without a header starts.
        let (plain, plain_ids) = layout_with_headers(&[], false, 80);
        assert_eq!(body_top(&scene, 1, &ids), body_top(&plain, 1, &plain_ids));
    }


    #[test]
    fn the_default_first_and_even_headers_and_footers_are_drawn_on_their_pages() {
        let parts = [
            TestPart { edge: "header", kind: "default", text: "HDR default", lines: 1, picture: false },
            TestPart { edge: "header", kind: "first", text: "HDR first", lines: 1, picture: false },
            TestPart { edge: "header", kind: "even", text: "HDR even", lines: 1, picture: false },
            TestPart { edge: "footer", kind: "default", text: "FTR default", lines: 1, picture: false },
            TestPart { edge: "footer", kind: "first", text: "FTR first", lines: 1, picture: false },
            TestPart { edge: "footer", kind: "even", text: "FTR even", lines: 1, picture: false },
        ];
        let (scene, _) = layout_with_parts(&parts, true, true, 200);
        // Page 1 is the first page of the title page section; page 2 and page 4 are even, page 3 is odd.
        let expected = ["first", "even", "default", "even"];
        assert!(scene.pages.len() >= expected.len(), "{} pages", scene.pages.len());
        for (page, kind) in expected.iter().enumerate() {
            let text = drawn_text(&scene, page);
            for shown in ["first", "even", "default"] {
                let header = format!("HDR {shown} 1");
                let footer = format!("FTR {shown} 1");
                assert_eq!(text.contains(&header), shown == *kind, "page {}: {header} in {text}", page + 1);
                assert_eq!(text.contains(&footer), shown == *kind, "page {}: {footer} in {text}", page + 1);
            }
        }
    }

    #[test]
    fn a_picture_in_a_header_is_not_drawn_and_the_part_is_reported() {
        let parts = [TestPart { edge: "header", kind: "default", text: "HDR", lines: 1, picture: true }];
        let (scene, _) = layout_with_parts(&parts, false, false, 3);
        assert!(drawn_text(&scene, 0).contains("HDR 1"), "{}", drawn_text(&scene, 0));
        assert!(scene.diagnostics.iter().any(|d| d.code == diag::HEADER_FOOTER_NOT_RENDERED), "{:?}", scene.diagnostics);
    }

    #[test]
    fn the_page_setup_reason_says_which_headers_and_footers_are_drawn() {
        use designllm_contracts::Feature;
        let parts = [TestPart { edge: "header", kind: "default", text: "HDR", lines: 1, picture: false }];
        let (artifact, _, _, _) = open_with_parts(&parts, false, false, 1);
        let reason = &artifact.capabilities[&Feature::PageSetup].reason;
        assert!(reason.contains("headers and footers are drawn"), "{reason}");
        assert!(!reason.contains("kept but not drawn"), "{reason}");
        assert!(reason.contains("not editable"), "{reason}");
    }

    /// The body edge (`body_tops` or `body_bottoms`, default page) of a Letter page whose top or bottom margin (the edge's) is
    /// `margin` twips, the other 1 in, header and footer distance 36 pt, with the header or footer part `part` (its body XML).
    fn body_edge_pt(edge: &str, part: &str, margin: u32) -> f64 {
        let (root, reference) = if edge == "header" { ("hdr", "headerReference") } else { ("ftr", "footerReference") };
        let (top, bottom) = if edge == "header" { (margin, 1440) } else { (1440, margin) };
        let xml = format!(
            r#"<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body><w:p><w:r><w:t>body</w:t></w:r></w:p><w:sectPr><w:{reference} w:type="default" r:id="rIdEdge"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="{top}" w:right="1440" w:bottom="{bottom}" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Edge").unwrap()).unwrap();
        package.set_part("word/document.xml", xml.into_bytes()).unwrap();
        package.set_part("word/edge.xml", format!(r#"<w:{root} xmlns:w="{W_NS}" xmlns:r="{R_NS}">{part}</w:{root}>"#).into_bytes()).unwrap();
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        let rel = format!(r#"<Relationship Id="rIdEdge" Type="{R_NS}/{edge}" Target="edge.xml"/></Relationships>"#);
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &rel).into_bytes()).unwrap();
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        let over = format!(r#"<Override PartName="/word/edge.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{edge}+xml"/></Types>"#);
        package.set_part("[Content_Types].xml", types.replace("</Types>", &over).into_bytes()).unwrap();
        let assets = Assets::default();
        let asset = assets.put(&package.encode().unwrap(), DOCX_MIME).unwrap();
        let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let artifact = DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Edge".into(), asset }, &ctx).unwrap();
        let edges = if edge == "header" { body_tops(&artifact, &ctx) } else { body_bottoms(&artifact, &ctx) };
        edges.unwrap()[0].0 as f64 / 12700.0
    }

    #[test]
    fn a_footer_or_header_of_empty_paragraphs_takes_its_room_as_word_does() {
        // Word 16, tests/word-oracle/empty_footer_cases.py (word-layout-model.md §4.39, record 420): the body's bottom (top) edge
        // from a tower of 1 pt paragraphs. Margin 14 pt, distance 36 pt, no space before or after unless named; Word's room from
        // the page edge is within (n - 1, n].
        let exact10 = r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="200" w:lineRule="exact"/></w:pPr></w:p>"#;
        let after = r#"<w:p><w:pPr><w:spacing w:before="0" w:after="200" w:line="200" w:lineRule="exact"/></w:pPr></w:p>"#;
        let cases = [
            ("f_exact10", "footer", exact10.to_string(), 280, 46.0),
            ("f_two_exact10", "footer", exact10.repeat(2), 280, 56.0),
            ("f_exact10_after", "footer", after.to_string(), 280, 56.0),
            ("f_exact10_b72", "footer", exact10.to_string(), 1440, 72.0),
            ("h_exact10", "header", exact10.to_string(), 280, 46.0),
        ];
        for (name, edge, part, margin, word) in cases {
            let got = body_edge_pt(edge, &part, margin);
            assert!(got > word - 1.0 && got <= word + 0.01, "{name}: the {edge} takes {got} pt, Word within ({}, {word}]", word - 1.0);
        }
    }
}
