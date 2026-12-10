//! PresentationML (PPTX) codec for DesignLLMTool.
//!
//! The codec opens an existing `.pptx` into slide pages with mapping records, writes model changes back into a
//! copy of the original package with raw preserving edits, verifies saved bytes by re-reading them, and creates
//! new decks, including the figure export `encode_scene`.
//!
//! Support in this release, in short: text boxes and preset shapes with text, straight lines, PNG/JPEG/GIF/BMP
//! pictures, slide order and insertion/removal, notes text, and theme colours and fonts. An outer shadow of a
//! rectangle or ellipse and a vector path are editable in their canonical forms (see `editable`). The slides engine edits native table
//! and chart frames directly in a copy of the source package. This codec preserves those frames when writing shapes.

#![forbid(unsafe_code)]

pub mod create;
pub mod editable;
pub mod guard;
pub mod model;
pub mod ns;
pub mod reader;
pub mod text;
pub mod slide_layouts;
pub mod theme;
pub mod v12;
pub mod verify;
pub mod writer;
mod xmlx;

use std::collections::BTreeSet;

use designllm_contracts::{
    AssetRef, Diagnostic, DltError, DltResult, ErrorCode, Node, OpaqueRegion, Page, PreservationManifest, Size,
};
use designllm_package::opc;
use designllm_package::Package;

pub use create::{blank_deck, encode_scene, SCENE_PRESETS};
pub use model::{BodyMap, Mappings, PageMap, ParagraphMap, SegmentMap, ShapeMap, ORIGIN_ADDED, ORIGIN_COPY, ORIGIN_SOURCE};
pub use text::{ParaProps, RichText, Unit};
pub use verify::{owned_part, verify_bytes, VerifyInput};
pub use writer::WriteInput;

/// Everything `open_deck` produces for the engine to store.
#[derive(Clone, Debug)]
pub struct OpenedDeck {
    pub pages: Vec<Page>,
    /// Page and node mapping records, keyed by `Page.id` and `Node.id`.
    pub mappings: Mappings,
    pub slide_size: Size,
    /// The slide layouts the deck's slide masters list, in master order.
    pub layouts: Vec<slide_layouts::LayoutInfo>,
    /// The layout part each slide uses, keyed by `Page.id`.
    pub page_layouts: std::collections::BTreeMap<String, String>,
    /// Preserved parts and elements: part, anchor, and hash.
    pub opaque: Vec<OpaqueRegion>,
    /// Payload hashes of every part of the original package.
    pub manifest: PreservationManifest,
    /// Non-blocking findings from opening (unmodelled objects, unsupported render features, and so on).
    pub diagnostics: Vec<Diagnostic>,
}

/// Opens a PresentationML package. Malformed, unsafe, or structurally broken packages are refused. Objects
/// that the model does not cover are preserved and reported.
pub fn open_deck(package: &Package, put: &dyn Fn(&[u8], &str) -> DltResult<AssetRef>) -> DltResult<OpenedDeck> {
    guard::check_package(package)?;
    let report = opc::verify(package, ns::EXPECTED_TARGET_TYPES);
    if !report.errors.is_empty() {
        let mut err = DltError::new(ErrorCode::InvalidArgument, "the package structure is broken; it cannot be opened safely");
        err.diagnostics = report
            .errors
            .iter()
            .map(|e| Diagnostic { code: "PPTX_OPC_ERROR".into(), message: e.clone(), node_id: None, blocking: true, params: Default::default() })
            .collect();
        return Err(err);
    }
    let (presentation, read_pages) = reader::read_presentation(package, put)?;
    let mut diagnostics = presentation.diagnostics.clone();
    diagnostics.extend(report.warnings.iter().map(|w| Diagnostic {
        code: "PPTX_OPC_WARNING".into(),
        message: w.clone(),
        node_id: None,
        blocking: false,
        params: Default::default(),
    }));
    let mut mappings = Mappings::new();
    let mut opaque = presentation.opaque.clone();
    let mut pages = Vec::with_capacity(read_pages.len());
    let mut page_layouts = std::collections::BTreeMap::new();
    for read in read_pages {
        mappings.insert(read.page.id.clone(), model::to_value(&read.map)?);
        if let Some(layout) = slide_layouts::slide_layout_part(&read.map.part, &read.relationships)? {
            page_layouts.insert(read.page.id.clone(), layout);
        }
        let mut nodes = Vec::with_capacity(read.shapes.len());
        for shape in &read.shapes {
            mappings.insert(shape.node.id.clone(), model::to_value(&shape.map)?);
            nodes.push(shape.node.clone());
        }
        opaque.extend(read.opaque.iter().cloned());
        diagnostics.extend(read.diagnostics.iter().cloned());
        pages.push(Page { nodes, notes: read.page.notes, name: read.page.name, ..Page::new(read.page.id, read.page.size) });
    }
    Ok(OpenedDeck {
        pages,
        layouts: slide_layouts::deck_layouts(package).unwrap_or_default(),
        page_layouts,
        mappings,
        slide_size: presentation.slide_size,
        opaque,
        manifest: package.preservation_manifest(),
        diagnostics,
    })
}

/// Writes the model into a copy of `base` and returns the losses of the objects it wrote: non-blocking `PPTX_LOSS`
/// entries for values that PowerPoint draws differently. The result is ready to encode and then verify.
pub fn write_deck_reporting(
    base: &Package,
    pages: &[Page],
    mappings: &Mappings,
    layouts: &std::collections::BTreeMap<String, String>,
    assets: &dyn designllm_contracts::AssetStore,
) -> DltResult<(Package, Vec<Diagnostic>)> {
    writer::write_pptx(&WriteInput { base, pages, mappings, layouts, assets })
}

/// Writes the model into a copy of `base`. The losses are not returned; an engine that saves a document uses
/// `write_deck_reporting`.
pub fn write_deck(base: &Package, pages: &[Page], mappings: &Mappings, assets: &dyn designllm_contracts::AssetStore) -> DltResult<Package> {
    write_deck_reporting(base, pages, mappings, &Default::default(), assets).map(|(package, _)| package)
}

/// Stores rich text on a node and its mapping record, and keeps the node's font fields in step with its first
/// character. The paragraph structure is rebuilt from `rich`.
pub fn store_rich_text(node: &mut Node, map: &mut ShapeMap, rich: &RichText) {
    let (text, paragraphs) = rich.to_parts();
    node.text = text;
    map.paragraphs = paragraphs;
    let first_char = rich.paragraphs.iter().flat_map(|p| p.units.iter()).find_map(|u| match u {
        Unit::Char { style, .. } => Some(style.clone()),
        _ => None,
    });
    if let Some(style) = first_char {
        node.style.font_family = style.font_family;
        node.style.font_size = style.font_size;
        node.style.color = style.color;
        node.style.bold = style.bold;
        node.style.italic = style.italic;
    }
    if let Some(first) = rich.paragraphs.first() {
        node.style.align = first.props.align.clone();
    }
}

/// Sorted `p:sldId` values of an existing presentation, so new ids never collide with them.
pub fn existing_sld_ids(base: &Package) -> DltResult<BTreeSet<u32>> {
    let (doc, _) = xmlx::parse(base.part(ns::PRESENTATION_PART)?)?;
    let root = doc.root_element();
    let mut out = BTreeSet::new();
    if let Some(list) = xmlx::child(root, ns::NS_P, "sldIdLst") {
        for entry in xmlx::children(list, ns::NS_P, "sldId") {
            if let Some(id) = xmlx::attr_i64(entry, "id").and_then(|v| u32::try_from(v).ok()) {
                out.insert(id);
            }
        }
    }
    Ok(out)
}

/// Identifiers for a new slide: `p:sldId` (at least 256 and above every existing id), the slide part, and
/// the notes part when the page has notes. Names avoid every part of `base` and every part recorded in mappings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageAllocation {
    pub sld_id: u32,
    pub part: String,
    pub notes_part: Option<String>,
}

pub fn allocate_page(base: &Package, mappings: &Mappings, with_notes: bool) -> DltResult<PageAllocation> {
    let mut used_ids = existing_sld_ids(base)?;
    let mut used_parts: BTreeSet<String> = base.names().into_iter().map(|n| n.to_ascii_lowercase()).collect();
    for value in mappings.values() {
        if let Ok(page) = serde_json::from_value::<PageMap>(value.clone()) {
            used_ids.insert(page.sld_id);
            used_parts.insert(page.part.to_ascii_lowercase());
            if let Some(notes) = page.notes_part {
                used_parts.insert(notes.to_ascii_lowercase());
            }
        }
    }
    let sld_id = used_ids.iter().next_back().map_or(256, |max| (*max + 1).max(256));
    let part = first_free_part("ppt/slides/slide", ".xml", &used_parts);
    let notes_part = with_notes.then(|| first_free_part("ppt/notesSlides/notesSlide", ".xml", &used_parts));
    Ok(PageAllocation { sld_id, part, notes_part })
}

fn first_free_part(prefix: &str, suffix: &str, used: &BTreeSet<String>) -> String {
    let mut number = 1usize;
    loop {
        let candidate = format!("{prefix}{number}{suffix}");
        if !used.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
        number += 1;
    }
}

/// Media part for a picture. An identical picture already in `base` is reused. Otherwise the name is derived
/// from the content hash, so the same picture always gets the same name.
pub fn allocate_media(base: &Package, asset: &AssetRef) -> DltResult<String> {
    let extension = ns::extension_for_mime(&asset.mime)
        .ok_or_else(|| DltError::unsupported(format!("picture type {} cannot be written to PPTX", asset.mime)))?;
    for name in base.names() {
        if name.starts_with("ppt/media/") {
            if let Ok(bytes) = base.part(&name) {
                if designllm_contracts::sha256(bytes) == asset.sha256 {
                    return Ok(name);
                }
            }
        }
    }
    let name = format!("ppt/media/image-{}.{extension}", &asset.sha256[..16]);
    if base.has_part(&name) {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("media name {name} is already used by different content")));
    }
    Ok(name)
}

/// Mapping record for a shape the editor adds. The shape id follows the page's current largest id.
pub fn new_shape_map(kind: &str, cnvpr_id: u32, geometry: &str, text_box: bool, rich: &RichText, body: BodyMap) -> ShapeMap {
    ShapeMap {
        kind: kind.to_string(),
        origin: ORIGIN_ADDED.to_string(),
        cnvpr_id,
        geometry: geometry.to_string(),
        adjust: Vec::new(),
        text_box,
        has_text_body: !rich.paragraphs.is_empty() || kind == model::KIND_SHAPE,
        paragraphs: rich.to_parts().1,
        body,
        media_part: None,
        rel_id: None,
        flip_h: false,
        flip_v: false,
        rotation: 0,
        arrow: false,
        unmapped_head_end: false,
        unmapped_tail_end: false,
        custom_head_end_size: false,
        custom_tail_end_size: false,
        placeholder: None,
        render_notes: Vec::new(),
        anchor: String::new(),
    }
}

/// Verifies saved bytes with a mapping-based input. Convenience for callers that hold the artifact pieces.
pub fn verify_saved(pages: &[Page], mappings: &Mappings, slide_size: Size, manifest: &PreservationManifest, opaque: &[OpaqueRegion], bytes: &[u8]) -> designllm_contracts::PreservationVerification {
    verify_bytes(&VerifyInput { pages, mappings, slide_size, manifest, opaque }, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asset store for a deck without pictures.
    struct NoAssets;

    impl designllm_contracts::AssetStore for NoAssets {
        fn put(&self, _bytes: &[u8], _mime: &str) -> crate::DltResult<designllm_contracts::AssetRef> {
            Err(crate::DltError::unsupported("this test stores no assets"))
        }
        fn read(&self, _asset: &designllm_contracts::AssetRef) -> crate::DltResult<Vec<u8>> {
            Err(crate::DltError::unsupported("this test reads no assets"))
        }
        fn lookup(&self, _hash: &str) -> crate::DltResult<designllm_contracts::AssetRef> {
            Err(crate::DltError::unsupported("this test looks up no assets"))
        }
    }

    /// Adds a node the way the slides engine adds a rectangle or text box: the canonical run style of its style,
    /// a mapping with the next shape id, and the page's id counter moved on.
    fn add_default_node(pages: &mut [designllm_contracts::Page], mappings: &mut model::Mappings, page_index: usize, mut node: designllm_contracts::Node, geometry: &str, text_box: bool) {
        let page_id = pages[page_index].id.clone();
        let mut page_record: model::PageMap = model::from_value(&page_id, mappings.get(&page_id).expect("page mapping")).unwrap();
        let cnvpr = page_record.max_shape_id.max(1) + 1;
        page_record.max_shape_id = cnvpr;
        mappings.insert(page_id, model::to_value(&page_record).unwrap());
        let props = text::ParaProps { align: node.style.align.clone(), ..text::ParaProps::default() };
        let rich = text::RichText::from_plain(&node.text, &text::canonical_run_style(node.style.clone()), &props).unwrap();
        let mut map = new_shape_map("shape", cnvpr, geometry, text_box, &rich, model::BodyMap::default());
        map.has_text_body = true;
        store_rich_text(&mut node, &mut map, &rich);
        mappings.insert(node.id.clone(), model::to_value(&map).unwrap());
        pages[page_index].nodes.push(node);
    }

    /// The style keys whose values differ between the model and the read-back style.
    fn style_differences(model: &designllm_contracts::Style, read: &designllm_contracts::Style) -> Vec<String> {
        let mut left = serde_json::to_value(model).unwrap();
        let mut right = serde_json::to_value(read).unwrap();
        // The same normalization as the verifier: an absent vertical alignment and a top anchor draw alike.
        for value in [&mut left, &mut right] {
            if let Some(map) = value.as_object_mut() {
                if map.get("vertical_align").is_some_and(|v| v == "top") {
                    map.remove("vertical_align");
                }
            }
        }
        let (Some(l), Some(r)) = (left.as_object(), right.as_object()) else { return vec!["not objects".into()] };
        let keys: std::collections::BTreeSet<&String> = l.keys().chain(r.keys()).collect();
        keys.into_iter().filter(|k| l.get(*k) != r.get(*k)).map(|k| format!("{k}: model {:?} read {:?}", l.get(k), r.get(k))).collect()
    }

    /// The page and mapping table of a created deck, with one empty page when the deck has none.
    fn created_deck_page(base: &Package) -> (Vec<designllm_contracts::Page>, model::Mappings) {
        let size = designllm_contracts::Size { width: 12_192_000, height: 6_858_000 };
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let opened = open_deck(base, &put).unwrap();
        let (mut pages, mut mappings) = (opened.pages, opened.mappings);
        if pages.is_empty() {
            let allocation = allocate_page(base, &mappings, false).unwrap();
            let id = "page_added".to_string();
            let record = model::PageMap {
                kind: model::KIND_PAGE.into(),
                origin: model::ORIGIN_ADDED.into(),
                part: allocation.part,
                sld_id: allocation.sld_id,
                rel_id: String::new(),
                notes_part: allocation.notes_part,
                max_shape_id: 1,
                copy_of: None,
                hidden: false,
                display: Vec::new(),
            };
            mappings.insert(id.clone(), model::to_value(&record).unwrap());
            pages.push(designllm_contracts::Page { id, size, nodes: Vec::new(), notes: String::new(), name: None, role: None });
        }
        (pages, mappings)
    }

    /// Changes paragraph 0 of a text node the way the slides engine does: the rich text is rebuilt from the mapping,
    /// the paragraph properties change, and the node text and mapping are stored again.
    fn set_first_paragraph(node: &mut designllm_contracts::Node, mappings: &mut model::Mappings, change: impl FnOnce(&mut text::ParaProps)) {
        let mut map: model::ShapeMap = model::from_value(&node.id, mappings.get(&node.id).expect("node mapping")).unwrap();
        let mut rich = text::RichText::from_parts(&node.text, &map.paragraphs).unwrap();
        let mut props = rich.paragraphs[0].props.clone();
        change(&mut props);
        rich.set_props(0, props).unwrap();
        store_rich_text(node, &mut map, &rich);
        mappings.insert(node.id.clone(), model::to_value(&map).unwrap());
    }

    /// Paragraph 0 of the only shape of the first page, as the reader reads it from a saved package.
    fn read_first_paragraph(package: &Package) -> model::ParagraphMap {
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let (_, pages) = crate::reader::read_presentation(package, &put).unwrap();
        pages[0].shapes[0].map.paragraphs[0].clone()
    }

    /// A bullet with indents written to a created deck reads back, and a second save on the saved deck that changes the
    /// list, the indents, and the number start (a paragraph that already has a bullet element) reads back as well.
    #[test]
    fn list_and_indent_changes_write_and_read_back_on_a_created_deck_and_on_the_saved_deck() {
        use designllm_contracts::{ParagraphList, TextListKind};
        let base = guard::open_package(&create::blank_deck("Deck", designllm_contracts::Size { width: 12_192_000, height: 6_858_000 }).unwrap()).unwrap();
        let (mut pages, mut mappings) = created_deck_page(&base);
        let text = designllm_contracts::Node {
            id: "text".into(),
            kind: designllm_contracts::NodeKind::Text,
            bounds: designllm_contracts::Rect { x: 914_400, y: 914_400, width: 3_048_000, height: 1_524_000 },
            text: "Item".into(),
            style: designllm_contracts::Style::default(),
            asset: None,
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: Default::default(),
            ext: Default::default(),
        };
        add_default_node(&mut pages, &mut mappings, 0, text, "rect", true);
        set_first_paragraph(&mut pages[0].nodes[0], &mut mappings, |props| {
            props.left_indent = 457_200;
            props.indent = -342_900;
            props.right_indent = 91_440;
            props.list = Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None });
        });
        let (first, _) = write_deck_reporting(&base, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let saved = guard::open_package(&first.encode().unwrap()).unwrap();
        let read = read_first_paragraph(&saved);
        assert_eq!((read.left_indent, read.indent, read.right_indent), (457_200, -342_900, 91_440), "first save");
        assert_eq!(read.list.as_ref().map(|list| list.kind.clone()), Some(TextListKind::Bullet), "first save");

        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let opened = open_deck(&saved, &put).unwrap();
        let (mut pages, mut mappings) = (opened.pages, opened.mappings);
        set_first_paragraph(&mut pages[0].nodes[0], &mut mappings, |props| {
            props.left_indent = 0;
            props.indent = 0;
            props.right_indent = 182_880;
            props.list = Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: Some("arabicPeriod".into()) });
            props.start_at = Some(4);
        });
        let (second, _) = write_deck_reporting(&saved, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let read = read_first_paragraph(&guard::open_package(&second.encode().unwrap()).unwrap());
        assert_eq!((read.left_indent, read.indent, read.right_indent), (0, 0, 182_880), "second save");
        assert_eq!(read.list.map(|list| (list.kind, list.marker)), Some((TextListKind::Numbered, Some("arabicPeriod".into()))), "second save");
        assert_eq!(read.start_at, Some(4), "second save");
    }

    /// The model side of a copy of page `index`, as the slides engine makes it: the copy's mapping (a copy of the original
    /// part, with its own sld id, part, and notes slide), the copied node mappings, and the copied page after the original.
    fn copy_page_model(base: &Package, pages: &mut Vec<designllm_contracts::Page>, mappings: &mut model::Mappings, index: usize, copy_id: &str) {
        let source = pages[index].clone();
        let source_record: model::PageMap = model::from_value(&source.id, mappings.get(&source.id).expect("page mapping")).unwrap();
        let allocation = allocate_page(base, mappings, !source.notes.is_empty()).unwrap();
        let record = model::PageMap {
            kind: model::KIND_PAGE.into(),
            origin: model::ORIGIN_COPY.into(),
            part: allocation.part,
            sld_id: allocation.sld_id,
            rel_id: String::new(),
            notes_part: allocation.notes_part,
            max_shape_id: source_record.max_shape_id,
            copy_of: Some(source_record.copy_of.clone().unwrap_or_else(|| source_record.part.clone())),
            hidden: source_record.hidden,
            display: source_record.display.clone(),
        };
        mappings.insert(copy_id.into(), model::to_value(&record).unwrap());
        let mut nodes = Vec::new();
        for node in &source.nodes {
            let map: model::ShapeMap = model::from_value(&node.id, mappings.get(&node.id).expect("node mapping")).unwrap();
            let copy_node_id = format!("{copy_id}:{}", node.id);
            mappings.insert(copy_node_id.clone(), model::to_value(&map).unwrap());
            nodes.push(designllm_contracts::Node { id: copy_node_id, ..node.clone() });
        }
        pages.insert(index + 1, designllm_contracts::Page { id: copy_id.into(), nodes, ..source });
    }

    /// The package with one section that lists `sld_ids` (a PowerPoint 2010 section list in the presentation part).
    fn with_one_section(package: &Package, sld_ids: &[u32]) -> Package {
        let xml = String::from_utf8(package.part(crate::ns::PRESENTATION_PART).unwrap().to_vec()).unwrap();
        let items: String = sld_ids.iter().map(|id| format!("<p14:sldId id=\"{id}\"/>")).collect();
        let section = format!(
            "<p:ext uri=\"{{521415D9-36F7-43E2-AB2F-B90AF26B5E84}}\"><p14:sectionLst xmlns:p14=\"http://schemas.microsoft.com/office/powerpoint/2010/main\">\
             <p14:section name=\"Test\" id=\"{{6A3F4B0E-1C2D-4E5F-8A9B-0C1D2E3F4A5B}}\"><p14:sldIdLst>{items}</p14:sldIdLst></p14:section>\
             </p14:sectionLst></p:ext>"
        );
        let patched = if xml.contains("<p:extLst>") {
            xml.replacen("<p:extLst>", &format!("<p:extLst>{section}"), 1)
        } else {
            xml.replacen("</p:presentation>", &format!("<p:extLst>{section}</p:extLst></p:presentation>"), 1)
        };
        let mut out = package.clone();
        out.set_part(crate::ns::PRESENTATION_PART, patched.into_bytes()).unwrap();
        out
    }

    /// The slide ids of each section, in the order the package lists them.
    fn section_slide_ids(package: &Package) -> Vec<Vec<u32>> {
        const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
        let text = std::str::from_utf8(package.part(crate::ns::PRESENTATION_PART).unwrap()).unwrap();
        let doc = roxmltree::Document::parse(text).unwrap();
        doc.descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "section" && n.tag_name().namespace() == Some(P14))
            .map(|section| {
                section
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "sldId" && n.tag_name().namespace() == Some(P14))
                    .filter_map(|n| n.attribute("id")?.parse().ok())
                    .collect()
            })
            .collect()
    }

    /// A copy of a saved slide with a text box and speaker notes is a new slide: the same text, its own part and its own
    /// notes slide. A copy of a copy takes another part. The copy joins the section of its original, directly after it;
    /// a copy that is removed leaves the section.
    #[test]
    fn a_copied_slide_writes_as_new_slides_with_the_same_text_its_own_notes_and_the_original_section() {
        let size = designllm_contracts::Size { width: 12_192_000, height: 6_858_000 };
        let base = guard::open_package(&create::blank_deck("Deck", size).unwrap()).unwrap();
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let (mut pages, mut mappings) = created_deck_page(&base);
        let text = designllm_contracts::Node {
            id: "text".into(),
            kind: designllm_contracts::NodeKind::Text,
            bounds: designllm_contracts::Rect { x: 914_400, y: 914_400, width: 3_048_000, height: 1_524_000 },
            text: "Item".into(),
            style: designllm_contracts::Style::default(),
            asset: None,
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: Default::default(),
            ext: Default::default(),
        };
        add_default_node(&mut pages, &mut mappings, 0, text, "rect", true);
        let page_id = pages[0].id.clone();
        let allocation = allocate_page(&base, &mappings, true).unwrap();
        let mut record: model::PageMap = model::from_value(&page_id, mappings.get(&page_id).unwrap()).unwrap();
        record.notes_part = allocation.notes_part;
        mappings.insert(page_id.clone(), model::to_value(&record).unwrap());
        pages[0].notes = "Speaker note".into();
        let (first, _) = write_deck_reporting(&base, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let saved = guard::open_package(&first.encode().unwrap()).unwrap();

        let opened = open_deck(&saved, &put).unwrap();
        let (mut pages, mut mappings) = (opened.pages, opened.mappings);
        copy_page_model(&saved, &mut pages, &mut mappings, 0, "copy_one");
        copy_page_model(&saved, &mut pages, &mut mappings, 0, "copy_two");
        let (second, _) = write_deck_reporting(&saved, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let read = open_deck(&guard::open_package(&second.encode().unwrap()).unwrap(), &put).unwrap();
        assert_eq!(read.pages.len(), 3, "the original and two copies");
        let records: Vec<model::PageMap> = read.pages.iter().map(|p| model::from_value(&p.id, read.mappings.get(&p.id).unwrap()).unwrap()).collect();
        let parts: BTreeSet<&str> = records.iter().map(|r| r.part.as_str()).collect();
        assert_eq!(parts.len(), 3, "each slide has its own part");
        let notes: BTreeSet<&str> = records.iter().map(|r| r.notes_part.as_deref().unwrap_or("none")).collect();
        assert_eq!(notes.len(), 3, "each slide has its own notes slide");
        for page in &read.pages {
            assert_eq!(page.nodes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), vec!["Item"], "the same text box");
            assert_eq!(page.notes, "Speaker note", "the same speaker notes");
        }

        // The section of the original: the copies join it right after the original.
        let original_sld = read.mappings.get(&read.pages[0].id).map(|v| model::from_value::<model::PageMap>(&read.pages[0].id, v).unwrap().sld_id).unwrap();
        let sectioned = with_one_section(&second, &[original_sld]);
        let opened = open_deck(&sectioned, &put).unwrap();
        let (manifest, opaque) = (opened.manifest, opened.opaque);
        let (mut pages, mut mappings) = (opened.pages, opened.mappings);
        copy_page_model(&sectioned, &mut pages, &mut mappings, 0, "copy_three");
        let (third, _) = write_deck_reporting(&sectioned, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        // The check the engine runs on a change: the section list may change, every other preserved region must not.
        let report = crate::verify::verify_bytes(
            &crate::verify::VerifyInput { pages: &pages, mappings: &mappings, slide_size: size, manifest: &manifest, opaque: &opaque },
            &third.encode().unwrap(),
        );
        let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).collect();
        assert!(blocking.is_empty(), "blocking diagnostics after the copy: {blocking:?}");
        let copy_sld = model::from_value::<model::PageMap>("copy_three", mappings.get("copy_three").unwrap()).unwrap().sld_id;
        let lists = section_slide_ids(&third);
        let in_order: Vec<u32> = pages.iter().map(|p| model::from_value::<model::PageMap>(&p.id, mappings.get(&p.id).unwrap()).unwrap().sld_id).collect();
        assert_eq!(lists.len(), 1, "one section");
        assert_eq!(&lists[0][..2], &[original_sld, copy_sld], "the copy follows its original in the section");
        assert_eq!(lists[0], in_order, "the section lists every slide in page order");

        // Removing the copy removes its id from the section.
        let saved_third = guard::open_package(&third.encode().unwrap()).unwrap();
        let opened = open_deck(&saved_third, &put).unwrap();
        let (mut pages, mappings) = (opened.pages, opened.mappings);
        let removed = pages.iter().position(|p| model::from_value::<model::PageMap>(&p.id, mappings.get(&p.id).unwrap()).unwrap().sld_id == copy_sld).unwrap();
        pages.remove(removed);
        let (fourth, _) = write_deck_reporting(&saved_third, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let lists = section_slide_ids(&fourth);
        assert_eq!(lists, vec![pages.iter().map(|p| model::from_value::<model::PageMap>(&p.id, mappings.get(&p.id).unwrap()).unwrap().sld_id).collect::<Vec<u32>>()], "the removed copy is gone from the section");
        assert!(!lists[0].contains(&copy_sld));
    }

    /// A slide that another slide links to, or that a custom show lists, is not removed: the reference is preserved as it
    /// is and would dangle, and the package check would refuse every later save. A slide nothing points at is removed,
    /// and so is a linked slide together with the slide that links to it.
    #[test]
    fn a_slide_still_linked_or_in_a_custom_show_is_refused_removal_and_an_unreferenced_one_is_removed() {
        let size = designllm_contracts::Size { width: 12_192_000, height: 6_858_000 };
        let spec = || create::SlideSpec { shapes: String::new(), pictures: vec![] };
        let base = guard::open_package(&create::build_deck("Deck", size, &[spec(), spec(), spec()]).unwrap()).unwrap();
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let records = |opened: &OpenedDeck| -> Vec<model::PageMap> {
            opened.pages.iter().map(|p| model::from_value(&p.id, opened.mappings.get(&p.id).unwrap()).unwrap()).collect()
        };
        let save_without = |package: &Package, removed: std::ops::Range<usize>| {
            let opened = open_deck(package, &put).unwrap();
            let mut pages = opened.pages.clone();
            pages.drain(removed);
            write_deck_reporting(package, &pages, &opened.mappings, &Default::default(), &NoAssets).map(|(out, _)| out)
        };
        let clean = |out: &Package| opc::verify(out, ns::EXPECTED_TARGET_TYPES).errors;
        let slides = records(&open_deck(&base, &put).unwrap());

        let out = save_without(&base, 2..3).expect("an unreferenced slide is removed");
        assert!(clean(&out).is_empty(), "{:?}", clean(&out));

        // Slide 1 jumps to slide 2.
        let mut linked = base.clone();
        let rels_part = opc::rels_part_for(&slides[0].part);
        let mut rels = opc::parse_rels(linked.part(&rels_part).unwrap()).unwrap();
        rels.push(opc::Relationship {
            id: writer::next_rel_id(&rels),
            rel_type: ns::REL_SLIDE.into(),
            target: writer::relative(&slides[0].part, &slides[1].part),
            external: false,
        });
        linked.set_part(&rels_part, opc::rels_to_xml(&rels)).unwrap();
        let error = save_without(&linked, 1..2).expect_err("the linked slide stays");
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert!(error.message.contains(&slides[1].part) && error.message.contains(&slides[0].part), "{}", error.message);
        let out = save_without(&linked, 0..2).expect("the link goes with the slide that holds it");
        assert!(clean(&out).is_empty(), "{:?}", clean(&out));

        // A custom show lists slide 2.
        let xml = String::from_utf8(base.part(ns::PRESENTATION_PART).unwrap().to_vec()).unwrap();
        let at = xml.find("<p:notesSz").unwrap();
        let at = at + xml[at..].find("/>").unwrap() + 2;
        let show = format!("<p:custShowLst><p:custShow name=\"Short\" id=\"0\"><p:sldLst><p:sld r:id=\"{}\"/></p:sldLst></p:custShow></p:custShowLst>", slides[1].rel_id);
        let mut shown = base.clone();
        shown.set_part(ns::PRESENTATION_PART, format!("{}{show}{}", &xml[..at], &xml[at..]).into_bytes()).unwrap();
        let error = save_without(&shown, 1..2).expect_err("the slide in the custom show stays");
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert!(error.message.contains("custom show \"Short\""), "{}", error.message);
        assert!(save_without(&shown, 2..3).is_ok(), "a slide the custom show does not list is removed");
    }

    /// Regression: a rectangle and a text box with the default style, added to a created deck, write and verify
    /// without a semantic mismatch. The read-back style must equal the model style.
    #[test]
    fn a_rectangle_and_a_text_box_with_the_default_style_verify_after_writing_to_a_created_deck() {
        let size = designllm_contracts::Size { width: 12_192_000, height: 6_858_000 };
        let base = guard::open_package(&create::blank_deck("Deck", size).unwrap()).unwrap();
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let opened = open_deck(&base, &put).unwrap();
        let (mut pages, mut mappings) = (opened.pages, opened.mappings);
        if pages.is_empty() {
            let allocation = allocate_page(&base, &mappings, false).unwrap();
            let id = "page_added".to_string();
            let record = model::PageMap {
                kind: model::KIND_PAGE.into(),
                origin: model::ORIGIN_ADDED.into(),
                part: allocation.part,
                sld_id: allocation.sld_id,
                rel_id: String::new(),
                notes_part: allocation.notes_part,
                max_shape_id: 1,
                copy_of: None,
                hidden: false,
                display: Vec::new(),
            };
            mappings.insert(id.clone(), model::to_value(&record).unwrap());
            pages.push(designllm_contracts::Page { id, size, nodes: Vec::new(), notes: String::new(), name: None, role: None });
        }
        let page_index = 0;
        let node = |id: &str, kind: designllm_contracts::NodeKind, text: &str| designllm_contracts::Node {
            id: id.into(),
            kind,
            bounds: designllm_contracts::Rect { x: 914_400, y: 914_400, width: 3_048_000, height: 1_524_000 },
            text: text.into(),
            style: designllm_contracts::Style::default(),
            asset: None,
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: Default::default(),
            ext: Default::default(),
        };
        add_default_node(&mut pages, &mut mappings, page_index, node("rect", designllm_contracts::NodeKind::Rectangle, ""), "rect", false);
        add_default_node(&mut pages, &mut mappings, page_index, node("text", designllm_contracts::NodeKind::Text, "Hello"), "rect", true);

        let (package, _) = write_deck_reporting(&base, &pages, &mappings, &Default::default(), &NoAssets).unwrap();
        let bytes = package.encode().unwrap();
        let saved = guard::open_package(&bytes).unwrap();
        let (_, read_pages) = crate::reader::read_presentation(&saved, &put).unwrap();
        let read_shapes = &read_pages[page_index].shapes;
        // The verifier compares the style of a node with no text only in its shape fields (font fields are run formatting).
        let mut differences = Vec::new();
        for node in &pages[page_index].nodes {
            let map: model::ShapeMap = model::from_value(&node.id, &mappings[&node.id]).unwrap();
            let read = read_shapes.iter().find(|s| s.map.cnvpr_id == map.cnvpr_id).expect("the shape is saved");
            let mut found = style_differences(&node.style, &read.node.style);
            if node.text.is_empty() {
                found.retain(|d| !["font_family", "font_size", "color", "bold", "italic", "align"].iter().any(|k| d.starts_with(k)));
            }
            differences.extend(found.into_iter().map(|d| format!("{}: {d}", node.id)));
        }
        assert!(differences.is_empty(), "style differs after writing: {differences:#?}");

        let verification = verify_bytes(
            &VerifyInput { pages: &pages, mappings: &mappings, slide_size: size, manifest: &opened.manifest, opaque: &opened.opaque },
            &bytes,
        );
        let blocking: Vec<String> = verification.diagnostics.iter().map(|d| format!("{:?}", d)).collect();
        assert!(blocking.iter().all(|d| !d.contains("PPTX_SEMANTIC_MISMATCH")), "{blocking:?}");
    }

    /// A blank deck whose master lists a second slide layout. The second layout is a copy of the first.
    fn two_layout_deck() -> Package {
        let size = designllm_contracts::Size { width: 12_192_000, height: 6_858_000 };
        let mut package = guard::open_package(&create::blank_deck("Deck", size).unwrap()).unwrap();
        let layout = package.part("ppt/slideLayouts/slideLayout1.xml").unwrap().to_vec();
        let layout_rels = package.part("ppt/slideLayouts/_rels/slideLayout1.xml.rels").unwrap().to_vec();
        package.set_part("ppt/slideLayouts/slideLayout2.xml", layout).unwrap();
        package.set_part("ppt/slideLayouts/_rels/slideLayout2.xml.rels", layout_rels).unwrap();
        let master = String::from_utf8(package.part("ppt/slideMasters/slideMaster1.xml").unwrap().to_vec()).unwrap();
        assert!(master.contains("</p:sldLayoutIdLst>"));
        let master = master.replacen("</p:sldLayoutIdLst>", "<p:sldLayoutId id=\"2147483650\" r:id=\"rId3\"/></p:sldLayoutIdLst>", 1);
        package.set_part("ppt/slideMasters/slideMaster1.xml", master.into_bytes()).unwrap();
        let master_rels_part = "ppt/slideMasters/_rels/slideMaster1.xml.rels";
        let mut master_rels = designllm_package::opc::parse_rels(package.part(master_rels_part).unwrap()).unwrap();
        master_rels.push(designllm_package::opc::Relationship {
            id: "rId3".into(),
            rel_type: crate::ns::REL_SLIDE_LAYOUT.into(),
            target: "../slideLayouts/slideLayout2.xml".into(),
            external: false,
        });
        package.set_part(master_rels_part, designllm_package::opc::rels_to_xml(&master_rels)).unwrap();
        let types = String::from_utf8(package.part(designllm_package::opc::CONTENT_TYPES_PART).unwrap().to_vec()).unwrap();
        assert!(types.contains("</Types>"));
        let types = types.replacen(
            "</Types>",
            &format!("<Override PartName=\"/ppt/slideLayouts/slideLayout2.xml\" ContentType=\"{}\"/></Types>", crate::ns::CT_SLIDE_LAYOUT),
            1,
        );
        package.set_part(designllm_package::opc::CONTENT_TYPES_PART, types.into_bytes()).unwrap();
        package
    }

    #[test]
    fn a_slide_moves_to_the_layout_the_model_names_and_reads_back() {
        let put = |_: &[u8], _: &str| -> crate::DltResult<designllm_contracts::AssetRef> { Err(crate::DltError::unsupported("no assets")) };
        let base = two_layout_deck();
        let opened = open_deck(&base, &put).unwrap();
        let first = "ppt/slideLayouts/slideLayout1.xml";
        let second = "ppt/slideLayouts/slideLayout2.xml";
        let listed: Vec<&str> = opened.layouts.iter().map(|layout| layout.part.as_str()).collect();
        assert_eq!(listed, vec![first, second]);
        let page = opened.pages[0].id.clone();
        assert_eq!(opened.page_layouts.get(&page).map(String::as_str), Some(first));

        let mut layouts = std::collections::BTreeMap::new();
        layouts.insert(page.clone(), second.to_string());
        let (written, _) = write_deck_reporting(&base, &opened.pages, &opened.mappings, &layouts, &NoAssets).unwrap();
        let saved = guard::open_package(&written.encode().unwrap()).unwrap();
        let reopened = open_deck(&saved, &put).unwrap();
        assert_eq!(reopened.layouts.len(), 2);
        assert_eq!(reopened.page_layouts.get(&page).map(String::as_str), Some(second));
    }

    #[test]
    fn first_free_part_skips_used_names_case_insensitively() {
        let used: BTreeSet<String> = ["ppt/slides/slide1.xml".to_string()].into_iter().collect();
        assert_eq!(first_free_part("ppt/slides/slide", ".xml", &used), "ppt/slides/slide2.xml");
    }
}
