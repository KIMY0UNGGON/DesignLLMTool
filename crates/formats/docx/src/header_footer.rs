//! Headers and footers drawn on the pages of a DOCX layout.
//!
//! A section's `headerReference` and `footerReference` parts are parsed by [`parse::parse_part`] and laid out on each
//! page between the page's side margins: a header starts at the header distance from the top edge, a footer ends at the
//! footer distance from the bottom edge. `PAGE`, `NUMPAGES` and `SECTIONPAGES` fields take the value of their page. A
//! type a section does not reference is inherited from the previous section; the first-page type applies with
//! `w:titlePg`, and the even-page type with `w:evenAndOddHeaders`.
//! Not drawn: a header taller than the top margin does not push the body down. A part whose content the preview does
//! not draw in full is reported as `header_footer_not_rendered`, and its drawable blocks are still drawn.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    Artifact, Diagnostic, DltResult, EngineContext, FlowBlock, FlowDocument, Id, PageSetup, Primitive, RenderScene, Section, SourceRegion,
    Size, Style, TextRun,
};
use designllm_flow as flow;
use designllm_package::{opc, Package};
use roxmltree::Node;

use crate::diag;
use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::parse;
use crate::styles::StyleTable;
use crate::tree::{self, is_w, w_attr, Tree};
use crate::units;
use crate::write;

/// Placeholders of the page fields. A header or footer part keeps them in run text until the layout of a page replaces
/// them; they never reach the document model or a written package.
pub const PAGE_TOKEN: &str = "\u{E000}PAGE\u{E001}";
pub const NUMPAGES_TOKEN: &str = "\u{E000}NUMPAGES\u{E001}";
pub const SECTIONPAGES_TOKEN: &str = "\u{E000}SECTIONPAGES\u{E001}";

/// The default header and footer distance: 720 twips (0.5 inch), in EMU.
const DEFAULT_DISTANCE: i64 = 457_200;

/// The placeholder of a field whose instruction is `PAGE`, `NUMPAGES` or `SECTIONPAGES`; `None` for any other field.
pub fn field_token(instruction: &str) -> Option<&'static str> {
    match instruction.split_whitespace().next()? {
        "PAGE" => Some(PAGE_TOKEN),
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
struct TypedParts {
    default: Option<String>,
    first: Option<String>,
    even: Option<String>,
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
struct SectionRefs {
    header: TypedParts,
    footer: TypedParts,
    title_page: bool,
    /// EMU from the top edge to the top of the header, and from the bottom edge to the bottom of the footer.
    header_distance: i64,
    footer_distance: i64,
    /// `w:pgNumType w:start`: the number of the section's first page.
    page_start: Option<u32>,
}

/// The values a placeholder takes on one page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageValues {
    page: u32,
    pages: u32,
    section_pages: u32,
}

/// A header or footer part, parsed once: its blocks with unique ids, and whether the layout draws it in full.
struct PartContent {
    blocks: Vec<FlowBlock>,
    left_indents: BTreeMap<Id, i64>,
    drawable: bool,
    has_fields: bool,
    /// Space before the first paragraph and after the last one (EMU): Word's header and footer block includes them.
    first_space_before: i64,
    last_space_after: i64,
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

/// Gives the blocks of a part stable ids under `prefix` and returns its left indents renamed to match (see [`load_part`]).
pub(crate) fn label_part(blocks: &mut [FlowBlock], left_indents: &BTreeMap<Id, i64>, prefix: &str) -> BTreeMap<Id, i64> {
    let mut labeler = Labeler { prefix: prefix.to_string(), next: 0, renamed: BTreeMap::new() };
    label_blocks(blocks, &mut labeler);
    left_indents.iter().filter_map(|(id, left)| labeler.renamed.get(id).map(|new| (new.clone(), *left))).collect()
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
        found |= [PAGE_TOKEN, NUMPAGES_TOKEN, SECTIONPAGES_TOKEN].iter().any(|token| run.text.contains(*token));
    });
    found
}

fn substitute(blocks: &mut [FlowBlock], values: PageValues) {
    for_each_run_mut(blocks, &mut |run| {
        if run.text.contains('\u{E000}') {
            run.text = run
                .text
                .replace(PAGE_TOKEN, &values.page.to_string())
                .replace(NUMPAGES_TOKEN, &values.pages.to_string())
                .replace(SECTIONPAGES_TOKEN, &values.section_pages.to_string());
        }
    });
}

/// Parses one header or footer part by its package name. `None` when the part is missing or cannot be parsed.
fn load_part(package: &Package, rels: &BTreeMap<String, String>, styles: &StyleTable, name: &str) -> Option<PartContent> {
    let bytes = package.part(name).ok()?;
    let read = |part: &str| package.part(part).ok().map(|data| data.to_vec());
    let parsed = parse::parse_part(bytes, styles, rels, &read).ok()?;
    let mut blocks = parsed.blocks;
    let mut labeler = Labeler { prefix: name.to_string(), next: 0, renamed: BTreeMap::new() };
    label_blocks(&mut blocks, &mut labeler);
    let left_indents = parsed
        .left_indents
        .iter()
        .filter_map(|(id, left)| labeler.renamed.get(id).map(|new| (new.clone(), *left)))
        .collect();
    let has_fields = has_page_field(&blocks);
    let first_space_before = match blocks.first() {
        Some(FlowBlock::Paragraph(p)) => p.format.space_before,
        _ => 0,
    };
    let last_space_after = match blocks.last() {
        Some(FlowBlock::Paragraph(p)) => p.format.space_after,
        _ => 0,
    };
    Some(PartContent { blocks, left_indents, drawable: parsed.drawable, has_fields, first_space_before, last_space_after })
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

/// The primitives of one header or footer on one page. The part is laid out on a page of the page's size with the
/// section's side margins and no top or bottom margin, then moved: the header block goes to `distance` from the top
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
) -> DltResult<(Vec<Primitive>, i64)> {
    let mut blocks = content.blocks.clone();
    if content.has_fields {
        substitute(&mut blocks, values);
    }
    crate::pitch::derive_blocks(&mut blocks, context.renderer)?;
    let frame = PageSetup { section_break: Default::default(), columns: Default::default(), 
        size: page.clone(),
        margin_left: setup.margin_left,
        margin_top: 0,
        margin_right: setup.margin_right,
        margin_bottom: 0,
    };
    let document = FlowDocument { sections: vec![Section { id: "header-footer".to_string(), setup: frame, blocks }], styles: styles.clone() };
    let options = flow::LayoutOptions { word_spacing: true, left_indents: Some(&content.left_indents), ..Default::default() };
    let scene = flow::layout_flow_with_options(&document, &[], options, context)?;
    // The block is measured by its line boxes, as Word measures it; a block without line boxes by its glyph boxes.
    let line_boxes = scene.pages.first().and_then(|p| line_box_extent(&p.source_map));
    let mut primitives = scene.pages.into_iter().next().map(|p| p.primitives).unwrap_or_default();
    // A block with nothing to draw, such as empty paragraphs, reserves no room: Word leaves the body alone for it.
    if primitives.is_empty() {
        return Ok((primitives, 0));
    }
    let Some((top, bottom)) = line_boxes.or_else(|| vertical_extent(&primitives)) else { return Ok((primitives, 0)) };
    // The block of the header starts `first_space_before` above its first line, and the block of the footer ends
    // `last_space_after` below its last line.
    let dy = match edge {
        Edge::Header => distance - (top - content.first_space_before),
        Edge::Footer => page.height - distance - (bottom + content.last_space_after),
    };
    for primitive in &mut primitives {
        translate(primitive, dy);
    }
    // The room the block takes from the page edge: its distance, the block itself, and the space after its last line.
    Ok((primitives, distance + (bottom - top) + content.last_space_after))
}

/// The top and bottom of the line boxes of a laid-out block (the regions of its blocks), or None when it has none.
pub(crate) fn line_box_extent(regions: &[SourceRegion]) -> Option<(i64, i64)> {
    regions.iter().map(|r| (r.bounds.y, r.bounds.y + r.bounds.height)).reduce(|(t0, b0), (t, b)| (t0.min(t), b0.max(b)))
}

/// The bottom margin of each section's body in EMU, as (default, first page). Word's footer rule: a footer with text ends the body
/// above its block, so a page with such a footer has its body end higher. A title page has its own first-page footer. A footer
/// without text reserves no room. A section without footer parts keeps its margin.
pub(crate) fn body_bottoms(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(i64, i64)>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = internal_rels(&package, &original.doc_part)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    let raw: Vec<SectionRefs> = document
        .sections
        .iter()
        .map(|section| {
            let sect = match records.get(&section.id) {
                Some(Rec::Section { sect: Some(path) }) => tree::node_at(tree.root(), path),
                _ => None,
            };
            section_refs(sect, &rels)
        })
        .collect();
    let all_refs = inherit(&raw);
    let values = PageValues { page: 1, pages: 1, section_pages: 1 };
    let mut parts: BTreeMap<String, Option<PartContent>> = BTreeMap::new();
    // The room a footer part takes from the bottom edge on a page of `section`, 0 when the part is missing or has no text.
    let mut footer_room = |name: Option<&str>, distance: i64, section: &Section| -> i64 {
        let Some(name) = name else { return 0 };
        if !parts.contains_key(name) {
            let loaded = load_part(&package, &rels, &original.styles, name);
            parts.insert(name.to_string(), loaded);
        }
        let Some(content) = parts.get(name).and_then(Option::as_ref) else { return 0 };
        match edge_primitives(content, Edge::Footer, &section.setup.size, &section.setup, distance, values, &document.styles, context) {
            Ok((_, room)) => room,
            Err(_) => 0,
        }
    };
    let mut bottoms = Vec::with_capacity(document.sections.len());
    for (section, page_refs) in document.sections.iter().zip(&all_refs) {
        let margin = section.setup.margin_bottom;
        let default = footer_room(page_refs.footer.default.as_deref(), page_refs.footer_distance, section);
        let first = if page_refs.title_page { footer_room(page_refs.footer.first.as_deref(), page_refs.footer_distance, section) } else { default };
        bottoms.push((margin.max(default), margin.max(first)));
    }
    Ok(bottoms)
}

fn distance_emu(twips: Option<&str>) -> i64 {
    match twips.and_then(units::parse_int) {
        Some(value) => units::twips_to_emu(value).unwrap_or(DEFAULT_DISTANCE),
        None => DEFAULT_DISTANCE,
    }
}

/// The references of one section as its `sectPr` gives them, before inheritance.
fn section_refs(sect: Option<Node<'_, '_>>, rels: &BTreeMap<String, String>) -> SectionRefs {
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
        } else if is_w(child, "pgNumType") {
            refs.page_start = w_attr(child, "start").and_then(units::parse_int).and_then(|n| u32::try_from(n).ok());
        }
    }
    refs
}

/// The references of each section after inheritance: a type a section does not reference takes the previous section's.
fn inherit(raw: &[SectionRefs]) -> Vec<SectionRefs> {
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

/// Whether the document's settings turn on `w:evenAndOddHeaders`.
fn even_and_odd_headers(package: &Package, doc_part: &str) -> DltResult<bool> {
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
    let records = model::records_from_mappings(&native.mappings)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    let raw: Vec<SectionRefs> = document
        .sections
        .iter()
        .map(|section| {
            let sect = match records.get(&section.id) {
                Some(Rec::Section { sect: Some(path) }) => tree::node_at(tree.root(), path),
                _ => None,
            };
            section_refs(sect, &rels)
        })
        .collect();
    let refs = inherit(&raw);
    if refs.iter().all(|r| r.header == TypedParts::default() && r.footer == TypedParts::default()) {
        return Ok(());
    }
    let even_and_odd = even_and_odd_headers(&package, &original.doc_part)?;
    let sections = &document.sections;
    let index_of: BTreeMap<&str, usize> = sections.iter().enumerate().map(|(k, s)| (s.id.as_str(), k)).collect();
    // Each page carries its section in its id: `{section id}/page/{n}` (see the flow layout).
    let page_section: Vec<Option<usize>> = scene
        .pages
        .iter()
        .map(|page| page.id.rsplit_once("/page/").and_then(|(id, _)| index_of.get(id).copied()))
        .collect();
    let mut counts = vec![0u32; sections.len()];
    for k in page_section.iter().flatten() {
        counts[*k] += 1;
    }
    let mut first_number = vec![0u32; sections.len()];
    let mut next_number = 1u32;
    for (k, r) in refs.iter().enumerate() {
        first_number[k] = r.page_start.unwrap_or(next_number);
        next_number = first_number[k] + counts[k];
    }
    let total = scene.pages.len() as u32;
    let mut parts: BTreeMap<String, Option<PartContent>> = BTreeMap::new();
    let mut cache: BTreeMap<(String, Edge, usize, u32, u32, u32), Vec<Primitive>> = BTreeMap::new();
    let mut seen = vec![0u32; sections.len()];
    let mut notes: Vec<Diagnostic> = Vec::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();
    for (page_index, page) in scene.pages.iter_mut().enumerate() {
        let Some(k) = page_section[page_index] else { continue };
        let local = seen[k];
        seen[k] += 1;
        let number = first_number[k] + local;
        let values = PageValues { page: number, pages: total, section_pages: counts[k] };
        let page_refs = &refs[k];
        let kind = page_kind(page_refs.title_page, even_and_odd, local == 0, number);
        for edge in [Edge::Header, Edge::Footer] {
            let (slots, distance) = match edge {
                Edge::Header => (&page_refs.header, page_refs.header_distance),
                Edge::Footer => (&page_refs.footer, page_refs.footer_distance),
            };
            let Some(name) = slots.get(kind) else { continue };
            if !parts.contains_key(name) {
                let loaded = load_part(&package, &rels, &original.styles, name);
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
                (name.to_string(), edge, k, number, total, counts[k])
            } else {
                (name.to_string(), edge, k, 0, 0, 0)
            };
            if !cache.contains_key(&key) {
                let primitives = match edge_primitives(
                    content,
                    edge,
                    &page.size,
                    &sections[k].setup,
                    distance,
                    values,
                    &document.styles,
                    context,
                ) {
                    Ok((primitives, _)) => primitives,
                    Err(error) => {
                        let message = format!("header or footer part {name} cannot be laid out: {}", error.message);
                        notes.push(diag::info(diag::HEADER_FOOTER_NOT_RENDERED, message, Some(&sections[k].id)));
                        Vec::new()
                    }
                };
                cache.insert(key.clone(), primitives);
            }
            page.primitives.extend(cache[&key].iter().cloned());
        }
    }
    scene.diagnostics.extend(notes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{ParagraphFormat, Paragraph};

    fn refs_with(header: TypedParts, footer: TypedParts, title_page: bool) -> SectionRefs {
        SectionRefs { header, footer, title_page, header_distance: 1, footer_distance: 2, page_start: None }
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
        substitute(&mut blocks, PageValues { page: 3, pages: 12, section_pages: 5 });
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
}
