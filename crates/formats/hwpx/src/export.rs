//! Layout and visual export. Same-format export is the native save in `lib.rs`.
//!
//! Layout always computes lines fresh. Line-segment caches from the file are never replayed,
//! because they can describe an older text. Content this engine does not render is listed as a
//! blocking loss; the export is refused unless the caller allows that loss code.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use designllm_contracts::page_losses::{
    self,
    HEADER_FOOTER_NOT_RENDERED, MASTER_PAGE_NOT_RENDERED, NOTE_NOT_RENDERED, PAGE_BACKGROUND_NOT_RENDERED,
    PAGE_BORDER_NOT_RENDERED, PAGE_NUMBER_NOT_RENDERED, WHOLE_DOCUMENT_LOSSES,
};
use designllm_contracts::{
    Diagnostic, DltError, DltResult, EncodedOutput, EngineContext, ExportRequest, FlowBlock, FlowDocument, Id, Paragraph,
    RenderScene,
};
use designllm_flow::page_stories::layout_with_stories;
use designllm_flow::{grapheme_span, HangulLayout, LogicalParagraph, ObjectLine, TableInsets, TextLinkSpan, OBJECT_REPLACEMENT};
use designllm_package::xml::direct_text;
use designllm_package::Package;
use roxmltree::Node as XNode;
use serde_json::json;

use crate::diag;
use crate::doc::Loaded;
use crate::header::{child_el, is_el, PHeader};
use crate::ops::NativeLines;
use crate::section::{node_id, object_line, run_items, AtomKind, PBlock, POpaque, PSection, PTable, RunItem};
use crate::stories::Read;
use crate::xmlx::{Xml, NS_HC, NS_HH, NS_HP};

/// Local names of object kinds that are visible in the page but are not laid out by this engine.
/// Opaque records carry local names (`pic`, `rect`, ...).
pub(crate) const VISIBLE_UNMODELED_LABELS: &[&str] = &[
    "pic",
    "rect",
    "ellipse",
    "line",
    "arc",
    "polygon",
    "curve",
    "container",
    "ole",
    "textart",
    "video",
    "equation",
    "compose",
    "chart",
];

/// Lays out the document with the shared flow engine and marks the result as fresh layout. `links` are the body's
/// hyperlinks (see [`text_link_spans`]). `sections` are those of the original package (none for a document without
/// one): the page-break carriers that the save folds into an object's host (`crate::writer::folded_carriers`) take no
/// line. `read` has the headers and footers it draws on the pages and the drawing objects of the body ([`crate::stories`]). The preview and the visual export both lay out through here, so they give the same pages.
pub fn layout(body: &FlowDocument, loaded: Option<&Loaded>, read: Option<&Read>, links: &[TextLinkSpan], lines: &NativeLines, ctx: &EngineContext<'_>) -> DltResult<RenderScene> {
    let sections = loaded.map_or(&[][..], |loaded| &loaded.sections);
    let body = &*crate::floats::settled(sections, body, &lines.hidden);
    // The columns are laid out from the file (`crate::columns`); those of the page setup are Word's.
    let body = &*without_columns(body);
    let carriers = crate::writer::folded_carriers(sections, body, lines);
    let keep_words = loaded.map(|loaded| sections.iter().flat_map(|s| crate::stories::keep_words(&s.blocks, &loaded.header)).collect()).unwrap_or_default();
    let blocks = body.sections.iter().flat_map(|s| &s.blocks);
    let (mut keep_next, mut widow_control) = (BTreeSet::new(), BTreeSet::new());
    if let Some(loaded) = loaded {
        for section in sections {
            walk_blocks(&section.blocks, &mut |block| {
                let PBlock::Para(p) = block else { return };
                let Some(shape) = loaded.header.para_pr(p.para_pr) else { return };
                let Some(brk) = shape.elements.iter().find(|e| e.name == "breakSetting") else { return };
                let enabled = |key| crate::section::flag_on(brk.attrs.get(key).map(String::as_str));
                if enabled("keepWithNext") { keep_next.insert(p.id.clone()); }
                if enabled("widowOrphan") { widow_control.insert(p.id.clone()); }
            });
        }
    }
    let mut right_indents = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(body, |p| {
        if p.format.right_indent != 0 { right_indents.insert(p.id.clone(), p.format.right_indent); }
    });
    let mut hangul = HangulLayout { keep_words, right_indents, floats: crate::floats::drawn(sections, body, &lines.hidden), ..Default::default() };
    if let Some(loaded) = loaded {
        hangul.char_shapes = sections.iter().flat_map(|s| crate::stories::char_shapes(&s.blocks, &loaded.header)).collect();
        if !hangul.char_shapes.is_empty() {
            designllm_flow::character_spacing::fill_char_shapes(body, &mut hangul.char_shapes);
            for (id, edit) in &lines.chars {
                let shape = hangul.char_shapes.entry(id.clone()).or_default();
                if let Some(cp) = edit.source.and_then(|cp| loaded.header.char_pr(cp)) { *shape = cp.shape; }
                if let Some(percent) = edit.metrics.ratio { shape.ratio = [percent; 7]; }
                if let Some(percent) = edit.metrics.rel_size { shape.size = [percent; 7]; }
                if let Some(percent) = edit.metrics.offset { shape.offset = [percent; 7]; }
            }
        }
    }
    if let Some(read) = read {
        hangul.floats.extend(read.shapes.floats.clone());
        hangul.columns = read.columns.sections.clone();
        hangul.column_breaks = read.columns.breaks.clone();
        for (id, shape) in &read.shapes.shapes {
            hangul.drawings.insert(id.clone(), shape.lay(ctx)?);
        }
    }
    let insets = drawn_tables(blocks, sections.iter().flat_map(|s| &s.blocks), loaded.map(|loaded| &loaded.header), &mut hangul);
    let (markers, left_indents) = loaded.map(|loaded| crate::lists::drawn(body, loaded, lines)).unwrap_or_default();
    let mut framed = BTreeMap::new();
    if let Some(loaded) = loaded {
        frame_body(body, loaded, lines, &hangul, &left_indents, &mut framed);
    }
    let frames = crate::frames::marks(&framed);
    if let Some(read) = read { framed.extend(read.framed.clone()); }
    // HWPX files are laid out with the same Hangul line model as HWP (line height, baseline, space width, cell rules).
    let options = designllm_flow::LayoutOptions { widow_control: Some(&widow_control), page_break_carriers: Some(&carriers), hangul_lines: true, hangul: Some(&hangul), table_insets: Some(&insets), left_indents: Some(&left_indents), list_markers: Some(&markers), frames: Some(&frames), ..Default::default() };
    let layout = |options| match read.map(|read| &read.stories) {
        Some(stories) => layout_with_stories(body, links, options, stories, ctx),
        None => designllm_flow::layout_flow_with_options(body, links, options, ctx),
    };
    let mut scene = layout(options)?;
    if !keep_next.is_empty() {
        // Hangul keeps the last line with the next paragraph without moving an already split paragraph wholesale.
        let mut first = BTreeMap::new();
        for (page, sheet) in scene.pages.iter().enumerate() {
            for item in &sheet.source_map {
                if keep_next.contains(&item.node_id) && *first.entry(&item.node_id).or_insert(page) != page {
                    keep_next.remove(&item.node_id);
                }
            }
        }
        if !keep_next.is_empty() {
            scene = layout(designllm_flow::LayoutOptions { keep_next: Some(&keep_next), ..options })?;
        }
    }
    crate::frames::draw(&mut scene, &framed);
    scene.metadata.insert("layout_origin".into(), json!("fresh"));
    scene.metadata.insert("engine".into(), json!("hwpx"));
    scene.metadata.insert("line_cache".into(), json!("invalidated_on_reflow_not_replayed"));
    scene.diagnostics.push(diag::info(
        diag::LAYOUT_APPROXIMATE,
        "HWPX layout uses this engine's line breaking; Hancom's line layout can differ",
        None,
    ));
    Ok(scene)
}

/// The paragraphs of the body with a border or a background ([`crate::frames`]), each with the shape that the save gives it: that of
/// its style for a paragraph the file does not have.
fn frame_body(body: &FlowDocument, loaded: &Loaded, lines: &NativeLines, hangul: &HangulLayout, left_indents: &BTreeMap<Id, i64>, out: &mut BTreeMap<Id, crate::frames::Framed>) {
    let header = &loaded.header;
    let mut sources = BTreeMap::new();
    loaded.sections.iter().for_each(|section| walk_blocks(&section.blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            sources.insert(p.id.as_str(), p);
        }
    }));
    let shape = |p: &Paragraph| {
        let para = match sources.get(p.id.as_str()) {
            Some(source) => {
                let own = header.para_pr(source.para_pr)?;
                match header.restyle(source.style_ref.as_deref(), p.style_ref.as_deref(), lines.resets.contains(&p.id)) {
                    Some(restyle) => restyle.para(own).ok()?.0,
                    None => own.clone(),
                }
            }
            None => p.style_ref.as_deref().and_then(|name| header.style_by_name(name)).and_then(|style| header.para_pr(style.para_pr)).or_else(|| header.default_para())?.clone(),
        };
        let base = sources.get(p.id.as_str()).and_then(|source| header.char_pr(source.base_char_pr)).map(|c| c.style.font_size);
        let hanging = (-p.format.indent).max(0);
        let left = left_indents.get(&p.id).copied();
        // The left margin of the document, which an edit can have changed.
        let mut para = para;
        para.format.left_indent = p.format.left_indent;
        para.format.right_indent = p.format.right_indent;
        let laid = [left.unwrap_or(hanging), hangul.right_indents.get(&p.id).copied().unwrap_or(0)];
        Some(crate::frames::Shape { para, size: crate::header::paragraph_font_size(&p.runs, base), laid })
    };
    for section in &body.sections {
        crate::frames::collect(&section.blocks, header, &|id| hangul.floats.contains_key(id), &shape, out);
    }
}

fn without_columns(body: &FlowDocument) -> std::borrow::Cow<'_, FlowDocument> {
    let mut body = std::borrow::Cow::Borrowed(body);
    if body.sections.iter().any(|section| section.setup.columns.count > 1) {
        body.to_mut().sections.iter_mut().for_each(|section| section.setup.columns = Default::default());
    }
    body
}

/// The frame of every table of `blocks` by table id; in `hangul` its row heights (`crate::writer::drawn_table`) and the lines of
/// the tables and pictures. `native` are the blocks of the file. Every table and picture of the model is treated as a character but for
/// those in `HangulLayout::floats`, which take no line. One that the file does not have yet gets the line of the base shapes, which the
/// save gives its paragraph.
pub(crate) fn drawn_tables<'a>(blocks: impl IntoIterator<Item = &'a FlowBlock>, native: impl IntoIterator<Item = &'a PBlock>, header: Option<&PHeader>, hangul: &mut HangulLayout) -> BTreeMap<Id, TableInsets> {
    #[derive(Default)]
    struct Native<'a> { tables: BTreeMap<&'a str, &'a PTable>, pictures: BTreeMap<&'a str, ObjectLine>, new: ObjectLine }
    fn visit(block: &FlowBlock, native: &Native<'_>, insets: &mut BTreeMap<Id, TableInsets>, hangul: &mut HangulLayout) {
        match block {
            FlowBlock::Table(t) => {
                let orig = native.tables.get(t.id.as_str()).copied();
                let (frame, heights) = crate::writer::drawn_table(orig, t);
                insets.insert(t.id.clone(), frame);
                hangul.row_heights.insert(t.id.clone(), heights);
                if !hangul.floats.contains_key(&t.id) {
                    hangul.whole_tables.insert(t.id.clone());
                    hangul.object_lines.insert(t.id.clone(), orig.map_or(native.new, |orig| orig.line));
                }
                t.rows.iter().flatten().flat_map(|cell| &cell.blocks).for_each(|block| visit(block, native, insets, hangul));
            }
            FlowBlock::Image(node) if !hangul.floats.contains_key(&node.id) => { hangul.object_lines.insert(node.id.clone(), native.pictures.get(node.id.as_str()).copied().unwrap_or(native.new)); }
            _ => {}
        }
    }
    let new = header.and_then(|header| Some(object_line(header, header.para_prs.first()?.id, header.char_prs.first()?.id, None))).unwrap_or_default();
    let mut found = Native { new, ..Native::default() };
    for block in native {
        walk_blocks(std::slice::from_ref(block), &mut |block| match block {
            PBlock::Table(t) => { found.tables.insert(t.id.as_str(), t); }
            PBlock::Image(image) => { found.pictures.insert(image.id.as_str(), image.line); }
            _ => {}
        });
    }
    let mut insets = BTreeMap::new();
    blocks.into_iter().for_each(|block| visit(block, &found, &mut insets, hangul));
    insets
}

/// Visits every block of `blocks`, and the blocks of their table cells, in document order.
pub(crate) fn walk_blocks<'a>(blocks: &'a [PBlock], visit: &mut impl FnMut(&'a PBlock)) {
    for block in blocks {
        visit(block);
        if let PBlock::Table(t) = block {
            for cell in t.rows.iter().flatten() {
                walk_blocks(&cell.blocks, visit);
            }
        }
    }
}

/// The key of the `hp:p` that holds the element at `key` (the last paragraph step of the anchor path), if any.
fn anchor_paragraph(key: &str) -> Option<&str> {
    let mut end = None;
    let mut offset = 0;
    for step in key.split('/') {
        offset += step.len();
        if step == "hp:p" || step.starts_with("hp:p[") || step.starts_with("hp:p#") {
            end = Some(offset);
        }
        offset += 1;
    }
    end.map(|end| &key[..end])
}

/// Content that the visual output would omit, one diagnostic for each object so that a page selection keeps those of
/// its pages. An object placed as a character (an inline atom of its paragraph) is shown as a placeholder in the text, so
/// it names that paragraph. Any other visible unmodeled object floats, and its page is not known, so it names itself: a drawing object,
/// or a table or picture whose place this engine does not know (`section::floating`).
/// No page draws that id, and every page selection keeps the loss. The objects of `drawn` (section part and anchor) are drawn whole
/// ([`crate::drawings`]). An opaque block names itself and follows the page
/// that draws its placeholder.
pub fn visible_losses(sections: &[PSection], drawn: &BTreeSet<(String, String)>) -> Vec<Diagnostic> {
    let mut modeled_pictures: BTreeSet<&str> = BTreeSet::new();
    let mut inline_objects: BTreeSet<&str> = BTreeSet::new();
    for section in sections {
        walk_blocks(&section.blocks, &mut |block| {
            if let PBlock::Image(image) = block {
                modeled_pictures.insert(image.key.as_str());
            }
            if let PBlock::Para(p) = block {
                inline_objects.extend(p.atoms.iter().filter(|a| a.kind == AtomKind::Object).map(|a| a.key.as_str()));
            }
        });
    }
    let mut out = Vec::new();
    for section in sections {
        let visible = section.opaque.iter().filter(|r| {
            let shown = VISIBLE_UNMODELED_LABELS.contains(&r.label.as_str()) || r.label == "tbl" && !inline_objects.contains(r.key.as_str());
            shown && !modeled_pictures.contains(r.key.as_str()) && !drawn.contains(&(section.part.clone(), r.key.clone()))
        });
        for record in visible {
            let anchor = anchor_paragraph(&record.key).filter(|_| inline_objects.contains(record.key.as_str()));
            out.push(diag::blocking(
                diag::FLOATING_NOT_RENDERED,
                format!("A visible {} object ({}) is preserved in the native file but not drawn in visual output", record.label, record.key),
                Some(node_id(&section.part, anchor.unwrap_or(&record.key))),
            ));
        }
    }
    for section in sections {
        let mut opaque_blocks: Vec<&POpaque> = Vec::new();
        walk_blocks(&section.blocks, &mut |block| {
            if let PBlock::Opaque(o) = block {
                opaque_blocks.push(o);
            }
        });
        for block in opaque_blocks {
            out.push(diag::blocking(
                diag::EXPORT_OMITS,
                format!("A {} block that this engine cannot draw is omitted from visual output", block.label),
                Some(block.id.clone()),
            ));
        }
    }
    out
}

/// Page content that the native file keeps and visual output does not draw: headers and footers, page numbers, footnotes
/// and endnotes (each a child of an `hp:ctrl`), and a page border, a page background or a master page of a section (a
/// child of `hp:secPr`). A page border fill counts only when its `hh:borderFill` draws a line or paints a fill.
/// `package` is the original package, the one `sections` were read from. Each section part gives one blocking loss for each code, naming the first such element. No page draws that
/// element and the codes are [`WHOLE_DOCUMENT_LOSSES`], so every page selection keeps the loss. The elements in `drawn` (section
/// part and anchor) are drawn by the layout and give no loss.
pub fn unrendered_page_content(package: &Package, drawn: &BTreeSet<(String, String)>) -> DltResult<Vec<Diagnostic>> {
    let header_source = utf8_part(package, crate::package::HEADER)?;
    let header = Xml::parse(header_source).map_err(|e| diag::malformed(format!("{}: {e}", crate::package::HEADER)))?;
    let fills: BTreeMap<&str, (bool, bool)> = header
        .doc
        .descendants()
        .filter(|n| is_el(*n, NS_HH, "borderFill"))
        .filter_map(|n| Some((n.attribute("id")?, border_fill_paints(n))))
        .collect();
    let mut out = Vec::new();
    for part in crate::package::section_parts(package) {
        let source = utf8_part(package, &part)?;
        let xml = Xml::parse(source).map_err(|e| diag::malformed(format!("{part}: {e}")))?;
        // Code -> (key of the first element, number of elements).
        let mut found: BTreeMap<&'static str, (&str, usize)> = BTreeMap::new();
        for node in xml.doc.descendants().filter(|n| n.is_element()) {
            let Some(key) = xml.key(node) else { continue };
            if drawn.contains(&(part.clone(), key.to_string())) {
                continue;
            }
            for code in page_element_losses(node, &fills) {
                found.entry(code).or_insert((key, 0)).1 += 1;
            }
        }
        for (code, (key, count)) in found {
            out.push(diag::blocking(
                code,
                format!("{count} {} of {part} preserved in the native file and not drawn in visual output", page_element_name(code)),
                Some(node_id(&part, key)),
            ));
        }
    }
    Ok(out)
}

pub(crate) fn utf8_part<'p>(package: &'p Package, part: &str) -> DltResult<&'p str> {
    std::str::from_utf8(package.part(part)?).map_err(|e| diag::malformed(format!("{part} is not UTF-8: {e}")))
}

/// Whether an `hh:borderFill` draws a line on a side of the page, and whether it paints the page. A side draws a line
/// when its type is not `NONE` and its width (`"0.1 mm"`) is not zero. The `alpha` of a brush is not read.
fn border_fill_paints(fill: XNode<'_, '_>) -> (bool, bool) {
    let drawn = |side: XNode<'_, '_>| {
        let width = side.attribute("width").and_then(|w| w.split_whitespace().next()).and_then(|w| w.parse::<f64>().ok());
        side.attribute("type").is_some_and(|t| t != "NONE") && width.is_none_or(|w| w > 0.0)
    };
    let line = ["leftBorder", "rightBorder", "topBorder", "bottomBorder"].iter().any(|side| child_el(fill, NS_HH, side).is_some_and(drawn));
    let paint = child_el(fill, NS_HC, "fillBrush").is_some_and(|brush| {
        brush.children().filter(|c| c.is_element()).any(|c| {
            if c.tag_name().name() != "winBrush" {
                // hc:gradation, hc:imgBrush.
                return true;
            }
            let face = c.attribute("faceColor").unwrap_or("none");
            let hatch = c.attribute("hatchStyle").is_some_and(|h| h != "NONE");
            hatch || !(face.eq_ignore_ascii_case("none") || face.eq_ignore_ascii_case("#FFFFFF"))
        })
    });
    (line, paint)
}

/// The losses of one element of a section part (see [`unrendered_page_content`]).
fn page_element_losses(node: XNode<'_, '_>, fills: &BTreeMap<&str, (bool, bool)>) -> Vec<&'static str> {
    if node.tag_name().namespace() != Some(NS_HP) {
        return Vec::new();
    }
    let parent = node.parent_element();
    let in_ctrl = parent.is_some_and(|p| is_el(p, NS_HP, "ctrl"));
    let in_section_props = parent.is_some_and(|p| is_el(p, NS_HP, "secPr"));
    match node.tag_name().name() {
        "header" | "footer" if in_ctrl && draws_content(node) => vec![HEADER_FOOTER_NOT_RENDERED],
        "pageNum" if in_ctrl && node.attribute("pos") != Some("NONE") => vec![PAGE_NUMBER_NOT_RENDERED],
        "footNote" | "endNote" if in_ctrl => vec![NOTE_NOT_RENDERED],
        "masterPage" if in_section_props => vec![MASTER_PAGE_NOT_RENDERED],
        "pageBorderFill" if in_section_props => {
            let (line, paint) = node.attribute("borderFillIDRef").and_then(|id| fills.get(id)).copied().unwrap_or_default();
            let mut codes = Vec::new();
            if line {
                codes.push(PAGE_BORDER_NOT_RENDERED);
            }
            if paint {
                codes.push(PAGE_BACKGROUND_NOT_RENDERED);
            }
            codes
        }
        _ => Vec::new(),
    }
}

/// Whether a header or footer shows anything: text, a visible object, a table, or an automatic number. An empty one
/// shows nothing.
fn draws_content(node: XNode<'_, '_>) -> bool {
    node.descendants().any(|n| {
        if is_el(n, NS_HP, "t") {
            return n.children().any(|c| c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty()));
        }
        let name = n.tag_name().name();
        n.is_element() && n.tag_name().namespace() == Some(NS_HP) && (VISIBLE_UNMODELED_LABELS.contains(&name) || matches!(name, "tbl" | "autoNum" | "pageNum"))
    })
}

fn page_element_name(code: &str) -> &'static str {
    match code {
        HEADER_FOOTER_NOT_RENDERED => "header or footer element(s)",
        PAGE_NUMBER_NOT_RENDERED => "page number element(s)",
        NOTE_NOT_RENDERED => "footnote or endnote element(s)",
        PAGE_BORDER_NOT_RENDERED => "page border fill(s) with a border line",
        PAGE_BACKGROUND_NOT_RENDERED => "page border fill(s) with a background",
        _ => "master page reference(s)",
    }
}

/// Visual export (PDF, SVG, PNG) through the injected renderer. `package` is the original package (see
/// [`unrendered_page_content`]).
pub fn export_visual(
    body: &FlowDocument,
    loaded: &Loaded,
    stories: &Read,
    package: &Package,
    links: &[TextLinkSpan],
    lines: &NativeLines,
    request: &ExportRequest,
    ctx: &EngineContext<'_>,
) -> DltResult<EncodedOutput> {
    let format = request.format.to_ascii_lowercase();
    if !matches!(format.as_str(), "pdf" | "svg" | "png") {
        return Err(DltError::unsupported(format!("HWPX cannot export to {}", request.format)));
    }
    let mut scene = layout(body, Some(loaded), Some(stories), links, lines, ctx)?;
    // The omitted content goes through the page selection with the layout's own diagnostics, and the renderer reports
    // all of them once with its own.
    let mut diagnostics = visible_losses(&loaded.sections, &stories.shapes.drawn);
    diagnostics.append(&mut unrendered_page_content(package, &stories.drawn)?);
    diagnostics.append(&mut scene.diagnostics);
    scene.diagnostics = diagnostics;
    designllm_flow::page_select::select_export_pages(&mut scene, body, &format, request.page_indices.as_deref(), WHOLE_DOCUMENT_LOSSES)?;
    // A loss the request allows is reported without blocking, as the DOCX export does.
    page_losses::release_allowed(&mut scene.diagnostics, &request.allowed_losses, is_export_loss);
    ctx.renderer.encode(&scene, &format, &request.profile, ctx.assets)
}

/// The losses of this file: content the visual export does not draw.
fn is_export_loss(code: &str) -> bool {
    code == diag::FLOATING_NOT_RENDERED || code == diag::EXPORT_OMITS || WHOLE_DOCUMENT_LOSSES.contains(&code)
}

/// The hyperlinks of the body text, read from the original package. A HYPERLINK field runs from its `hp:fieldBegin` to
/// the `hp:fieldEnd` of the same paragraph, and its span is the text and inline objects between the two markers. The
/// offsets are the original text's. A paragraph whose text differs from the original text gives no span: an edit moves the
/// text under the offsets even when it keeps the byte length.
pub fn text_link_spans(body: &FlowDocument, package: &Package, loaded: &Loaded) -> DltResult<Vec<TextLinkSpan>> {
    let mut sections: BTreeMap<String, Xml<'_>> = BTreeMap::new();
    for part in crate::package::section_parts(package) {
        let source = utf8_part(package, &part)?;
        if source.contains("HYPERLINK") {
            let xml = Xml::parse(source).map_err(|e| diag::malformed(format!("{part}: {e}")))?;
            sections.insert(part, xml);
        }
    }
    if sections.is_empty() {
        return Ok(Vec::new());
    }
    let mut places: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    for section in &loaded.sections {
        walk_blocks(&section.blocks, &mut |block| {
            if let PBlock::Para(p) = block {
                places.insert(&p.id, (&section.part, &p.key));
            }
        });
    }
    let mut paragraphs = Vec::new();
    designllm_flow::tree::for_each_paragraph(body, |p| paragraphs.push(p));
    let mut spans = Vec::new();
    for p in paragraphs {
        let Some(&(part, key)) = places.get(p.id.as_str()) else { continue };
        let Some(node) = sections.get(part).and_then(|xml| xml.node(key)) else { continue };
        if !is_el(node, NS_HP, "p") {
            continue;
        }
        let (fields, text) = hyperlink_fields(node);
        let lp = LogicalParagraph::new(p);
        if fields.is_empty() || lp.text != text {
            continue;
        }
        for (url, bytes) in fields {
            if let Some((start, end)) = grapheme_span(&lp, bytes) {
                spans.push(TextLinkSpan { paragraph_id: p.id.clone(), start, end, url });
            }
        }
    }
    Ok(spans)
}

/// The HYPERLINK fields of a paragraph element, with their URLs and byte ranges in the logical text, and that text. The text
/// is the one `section.rs` projects (`run_items`): the `hp:t` text, and one U+FFFC for each tab, line break and inline object.
/// Field markers and other hidden content add nothing. A `hp:fieldEnd` closes the open `hp:fieldBegin` whose `id` its
/// `beginIDRef` names, so crossed fields keep their own ranges; an end without that reference, or with one that no open
/// begin carries, closes the last open field.
fn hyperlink_fields(paragraph: XNode<'_, '_>) -> (Vec<(String, Range<usize>)>, String) {
    let mut text = String::new();
    let mut open: Vec<(Option<&str>, Option<String>, usize)> = Vec::new();
    let mut fields = Vec::new();
    for run in paragraph.children().filter(|c| is_el(*c, NS_HP, "run")) {
        for item in run_items(run) {
            match item {
                RunItem::Text(piece) => text.push_str(piece.text().unwrap_or("")),
                RunItem::Atom { .. } => text.push(OBJECT_REPLACEMENT),
                RunItem::Hidden { node, in_t: false } if node.is_element() && node.tag_name().name() == "ctrl" => {
                    for marker in node.children().filter(|c| c.is_element()) {
                        match marker.tag_name().name() {
                            "fieldBegin" => {
                                let url = if marker.attribute("type") == Some("HYPERLINK") { field_url(marker) } else { None };
                                open.push((marker.attribute("id"), url, text.len()));
                            }
                            "fieldEnd" => {
                                let named = marker.attribute("beginIDRef").and_then(|id| open.iter().rposition(|(begin, ..)| *begin == Some(id)));
                                let Some(index) = named.or_else(|| open.len().checked_sub(1)) else { continue };
                                if let (_, Some(url), start) = open.remove(index) {
                                    fields.push((url, start..text.len()));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    (fields, text)
}

/// The URL of a HYPERLINK field, read from its `Command` parameter: the text up to the first `;`, with a backslash taking
/// the next character, and with the surrounding whitespace removed. A blank result gives `None`. The command text is all
/// of its text children (see `direct_text`: a comment or an element inside it adds nothing).
fn field_url(field: XNode<'_, '_>) -> Option<String> {
    let command = field.descendants().find(|n| n.is_element() && n.tag_name().name() == "stringParam" && n.attribute("name") == Some("Command"))?;
    let command = direct_text(command);
    let mut url = String::new();
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    url.push(next);
                }
            }
            ';' => break,
            _ => url.push(c),
        }
    }
    let url = url.trim();
    (!url.is_empty()).then(|| url.to_string())
}

#[cfg(test)]
mod projection_tests {
    //! The text that [`hyperlink_fields`] reads from an `hp:p` is the logical text of the flow paragraph that
    //! `section.rs` projects from it (`Parser::parse_para`), for the HWPX fixtures, the blank template, and paragraphs
    //! with every kind of run item.
    use super::*;
    use designllm_contracts::{sha256, AssetRef, AssetStore, ErrorCode};

    struct Assets;

    impl AssetStore for Assets {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
            Ok(AssetRef { sha256: sha256(bytes), mime: mime.to_string(), bytes: bytes.len() as u64 })
        }
        fn read(&self, _asset: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::new(ErrorCode::NotFound, "the projection test stores no asset"))
        }
        fn lookup(&self, _hash: &str) -> DltResult<AssetRef> {
            Err(DltError::new(ErrorCode::NotFound, "the projection test stores no asset"))
        }
    }

    const SECTION: &str = "Contents/section0.xml";
    /// The last child of an `hp:run` of the common fixture; the cases put their run items in its place.
    const TEXT_RUN: &str = "<hp:t>어울림</hp:t>";
    const OBJ: char = OBJECT_REPLACEMENT;
    /// The digest of the dumps of all inputs, the same before and after the projection was shared (48-formats20). A change of
    /// the parsed model (`PSection` debug form) or of the export projection changes it; a deliberate one updates it.
    /// Updated for the page setup of `section.rs`: the body starts below the header distance and ends above the footer distance
    /// (as the HWP projection does), the gutter belongs to the left margin, and the section break and the columns are parsed.
    /// The paragraph lines (texts, ids and field ranges of the 41 compared paragraphs) are the same as before this change.
    /// Updated for `ParagraphFormat.line_rule` (`None` in these documents) and `Style.position` (`0` in these documents): the debug
    /// form gains those fields; the lines did not change. Updated for `Style.shaping` (`None` in HWPX) in the same way.
    /// Updated for `PPara.removable` (record 412) the same way: with that field left out the dump hashes to the digest before.
    /// Updated for `PPara.joinable` (record 412) the same way.
    /// Updated for `PSection.outline` (record 484) the same way.
    /// Updated for `PHidden.at`, `char_pr` and `head` (record 503) the same way.
    /// Updated for `PTable.float` and `PImage.float` (record 488; `None` in these documents) the same way.
    /// Updated for `HangulFloat.nth` (record 495; 0 in these documents) the same way.
    /// Updated for `PPara.joinable` of the 21 paragraphs that hold a floating object (record 488), now true: with it false the dump
    /// hashes to the digest before.
    /// Updated for `Style.char_scale_x_milli` (#490). Omitting the new None field recovers the preceding digest.
    /// The relative size, offset and both first-page flags add two None and two false fields to the debug form.
    const PROJECTION_DIGEST: &str = "bed22a2dadea78424714b4371e7178a17c82a6c287a21e9c9614ea9e07f1947b";

    fn fixture(relative: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures").join(relative);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The common fixture with [`TEXT_RUN`] replaced by `items`.
    fn with_items(items: &str) -> Vec<u8> {
        let source = fixture("hwpx/opaque-image-preserve.hwpx");
        let mut package = Package::open(&source).expect("package");
        let section = std::str::from_utf8(package.part(SECTION).expect("section")).expect("utf-8").to_string();
        assert!(section.contains(TEXT_RUN));
        package.set_part(SECTION, section.replacen(TEXT_RUN, items, 1).into_bytes()).expect("set part");
        package.encode().expect("encode")
    }

    /// Compares the two projections of every flow paragraph of `bytes` that names an `hp:p`. Returns the texts compared
    /// and a dump of the parsed sections and of the export projection (texts and field ranges).
    fn compare(bytes: &[u8]) -> (Vec<String>, String) {
        let (package, loaded) = crate::doc::load_bytes(bytes, &Assets).expect("load");
        let mut sections: BTreeMap<String, Xml<'_>> = BTreeMap::new();
        for part in crate::package::section_parts(&package) {
            let xml = Xml::parse(utf8_part(&package, &part).expect("utf-8")).expect("xml");
            sections.insert(part, xml);
        }
        let mut texts = Vec::new();
        let mut dump = format!("{:?}\n", loaded.sections);
        designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
            let Some((part, key)) = p.id.strip_prefix("hwpx:").and_then(|rest| rest.split_once('|')) else { return };
            let Some(node) = sections.get(part).and_then(|xml| xml.node(key)) else { return };
            if !is_el(node, NS_HP, "p") {
                return;
            }
            let (fields, text) = hyperlink_fields(node);
            assert_eq!(LogicalParagraph::new(p).text, text, "paragraph {}", p.id);
            dump.push_str(&format!("{}\t{text}\t{fields:?}\n", p.id));
            texts.push(text);
        });
        assert!(!texts.is_empty(), "no paragraph compared");
        (texts, dump)
    }

    #[test]
    fn the_export_text_of_every_paragraph_is_its_flow_projection() {
        let tab = r#"<hp:tab width="4000" leader="0" type="1"/>"#;
        let field = |id: u32, command: &str| {
            format!(
                r#"<hp:ctrl><hp:fieldBegin id="{id}" type="HYPERLINK" name="" editable="0" dirty="0" zOrder="0" fieldid="{id}"><hp:parameters cnt="1" name=""><hp:stringParam name="Command">{command}</hp:stringParam></hp:parameters></hp:fieldBegin></hp:ctrl>"#
            )
        };
        let end = |id: u32| format!(r#"<hp:ctrl><hp:fieldEnd beginIDRef="{id}" fieldid="{id}"/></hp:ctrl>"#);
        // (run items, the paragraph's logical text)
        let cases: Vec<(String, String)> = vec![
            (format!("<hp:t>가{tab}나<hp:lineBreak/>다</hp:t>"), format!("가{OBJ}나{OBJ}다")),
            ("<hp:t>앞<!-- note -->뒤<?pi x?></hp:t><!-- run note --><hp:t/><hp:t></hp:t>".into(), "앞뒤".into()),
            (
                format!("<hp:t>가나</hp:t>{}<hp:t>다{tab}라</hp:t>{}{}<hp:t>마</hp:t>{}", field(901, r"https://example.com/a\;b;1;0;0;"), end(901), field(902, "plain"), end(902)),
                format!("가나다{OBJ}라마"),
            ),
            (r##"<hp:t>가<hp:markpenBegin color="#FFFF00"/>나<hp:markpenEnd/></hp:t>"##.into(), "가나".into()),
            (
                r#"<hp:t>가</hp:t><hp:equation id="5"><hp:pos treatAsChar="1"/></hp:equation><hp:rect id="6"><hp:pos treatAsChar="0"/></hp:rect><hp:t>나</hp:t>"#.into(),
                format!("가{OBJ}나"),
            ),
            ("<hp:t>가</hp:t>직접<hp:t>나</hp:t>".into(), "가나".into()),
        ];
        let blank = crate::template::blank_package(crate::template::A4_WIDTH_HU, crate::template::A4_HEIGHT_HU, crate::template::DEFAULT_MARGINS_HU).expect("blank");
        let mut dumps = String::new();
        let mut compared = 0;
        for bytes in [fixture("hwpx/opaque-image-preserve.hwpx"), fixture("_sources/rhwp/test-image.hwpx"), blank] {
            let (texts, dump) = compare(&bytes);
            compared += texts.len();
            dumps.push_str(&dump);
        }
        for (items, expected) in &cases {
            let (texts, dump) = compare(&with_items(items));
            assert!(texts.contains(expected), "{items}: {expected:?} not among {texts:?}");
            compared += texts.len();
            dumps.push_str(&dump);
        }
        assert_eq!(compared, 41, "paragraphs compared");
        assert_eq!(sha256(dumps.as_bytes()), PROJECTION_DIGEST, "the parsed sections and the export projection are those of 48-formats20");
    }

    /// A field end closes the begin its `beginIDRef` names, also when fields cross; an end without the reference closes
    /// the last open field.
    #[test]
    fn a_field_end_closes_the_begin_it_names() {
        let begin = |id: u32, url: &str| {
            format!(r#"<hp:ctrl><hp:fieldBegin id="{id}" type="HYPERLINK"><hp:parameters><hp:stringParam name="Command">{url};1;0;0;</hp:stringParam></hp:parameters></hp:fieldBegin></hp:ctrl>"#)
        };
        let end = |reference: &str| format!(r#"<hp:ctrl><hp:fieldEnd{reference}/></hp:ctrl>"#);
        let fields_of = |runs: String| {
            let source = format!(r#"<hp:p xmlns:hp="{NS_HP}"><hp:run>{runs}</hp:run></hp:p>"#);
            let xml = Xml::parse(&source).expect("xml");
            hyperlink_fields(xml.doc.root_element())
        };
        let (a, b) = ("https://example.com/a", "https://example.com/b");
        // 가 [a 나 [b 다 a] 라 b] 마: a covers 나다, b covers 다라.
        let crossed = format!(
            "<hp:t>가</hp:t>{}<hp:t>나</hp:t>{}<hp:t>다</hp:t>{}<hp:t>라</hp:t>{}<hp:t>마</hp:t>",
            begin(1, a),
            begin(2, b),
            end(r#" beginIDRef="1""#),
            end(r#" beginIDRef="2""#)
        );
        let (fields, text) = fields_of(crossed);
        assert_eq!(text, "가나다라마");
        assert_eq!(fields, vec![(a.to_string(), 3..9), (b.to_string(), 6..12)]);
        // Without references the ends close the last open field: b covers 다, a covers 나다라.
        let unnamed = format!("<hp:t>가</hp:t>{}<hp:t>나</hp:t>{}<hp:t>다</hp:t>{}<hp:t>라</hp:t>{}<hp:t>마</hp:t>", begin(1, a), begin(2, b), end(""), end(""));
        assert_eq!(fields_of(unnamed).0, vec![(b.to_string(), 6..9), (a.to_string(), 3..12)]);
        // A reference that no open begin carries closes the last open field.
        let unknown = format!("{}<hp:t>나</hp:t>{}", begin(1, a), end(r#" beginIDRef="7""#));
        assert_eq!(fields_of(unknown).0, vec![(a.to_string(), 0..3)]);
    }
}

