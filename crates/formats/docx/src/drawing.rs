//! Floating pictures and text boxes of a DOCX layout, drawn where their anchor puts them.
//!
//! The flow lays a run with an anchored object out as a placeholder box at the anchor. This module takes that box away and
//! draws the object at the place `wp:positionH` and `wp:positionV` give: relative to the page, the margins, the column, or
//! the anchor line, with an offset or an alignment. A picture is drawn at its size. A rectangle `wps` shape is drawn with
//! its fill and line, and a text box with a `wps:txbx` has its paragraphs laid out as a part of their own, inside its
//! insets. The VML copy of an object (`mc:Fallback`) is not read.
//! Not drawn: text does not wrap around a picture or a box that wraps (`docx.floating_wrap_not_applied`), a shape other
//! than a rectangle, a colour from the theme, and an object whose parts are missing (`docx.floating_object_not_rendered`).

use std::collections::BTreeMap;

use designllm_contracts::{
    Artifact, AssetRef, DltResult, EngineContext, FlowBlock, FlowDocument, Id, PageSetup, Primitive, Rect, RenderScene, Section, Size,
    Style,
};
use designllm_flow as flow;
use designllm_package::opc;
use roxmltree::Node;

use crate::chart;
use crate::diag;
use crate::engine;
use crate::guard;
use crate::header_footer;
use crate::model::{self, Rec};
use crate::parse;
use crate::styles::StyleTable;
use crate::tree::{self, elements, is_ns, is_w, NS_A, NS_PIC, NS_R, NS_WP};
use crate::units;
use crate::write;

const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
/// The default insets of a text box (`wps:bodyPr`): 0.1 inch across and 0.05 inch down, in EMU.
const DEFAULT_INSET_X: i64 = 91_440;
const DEFAULT_INSET_Y: i64 = 45_720;
/// The line of a shape without a width: 0.75 pt, in EMU.
const DEFAULT_LINE_WIDTH: i64 = 9_525;
/// The height of the page a text box is laid out on: its text runs down without a page break (EMU). It is the largest
/// page height the flow accepts (Size::valid); a taller frame is an invalid page and the flow lays it out as A4.
const UNBROKEN_HEIGHT: i64 = 10_000 * designllm_contracts::EMU_PER_MM;

/// Where an object sits along one axis: the reference it is measured from, its offset (EMU) or its alignment.
struct Along {
    from: String,
    offset: i64,
    align: Option<String>,
}

/// The paragraphs of a text box, with their left indents by the box's own ids.
struct BoxText {
    blocks: Vec<FlowBlock>,
    left_indents: BTreeMap<Id, i64>,
}

enum Content {
    Picture(AssetRef),
    Box { fill: String, line: Option<(String, i64)>, insets: [i64; 4], text: Option<BoxText> },
    Chart(Box<chart::Chart>),
    /// A chart this module does not draw: its placeholder stays, and the flow's placeholder diagnostic is informational.
    Unsupported,
}

struct Floating {
    width: i64,
    height: i64,
    horizontal: Along,
    vertical: Along,
    behind: bool,
    wraps: bool,
    content: Content,
}

/// The floating objects of the document by the id of their anchor run; `None` for an object this module cannot draw.
fn floating_objects(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(Id, Option<Floating>)>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let rels: BTreeMap<String, String> = write::read_rels(&package, &original.doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some(Rec::Paragraph { path: Some(path), .. }) = records.get(&p.id) else { return };
        let Some(node) = tree::node_at(tree.root(), path) else { return };
        let kids = elements(node);
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { origin: Some(index), atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = kids.get(*index).copied() else { continue };
            if !is_w(child, "r") {
                continue;
            }
            let Some(anchor) = child.descendants().find(|n| is_ns(*n, NS_WP, "anchor")) else { continue };
            let object = floating_object(anchor, &run.id, &tree, &rels, &original.styles, &read);
            out.push((run.id.clone(), object));
        }
    });
    Ok(out)
}

/// The protected runs that are floating anchors. They take no inline width ([`flow::LayoutOptions::zero_advance`]).
pub(crate) fn anchor_run_ids(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<std::collections::BTreeSet<Id>> {
    Ok(floating_objects(artifact, context)?.into_iter().map(|(id, _)| id).collect())
}

fn floating_object(
    anchor: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<Floating> {
    let extent = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
    let width = extent.attribute("cx").and_then(units::parse_int)?;
    let height = extent.attribute("cy").and_then(units::parse_int)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    let horizontal = along(anchor, "positionH")?;
    let vertical = along(anchor, "positionV")?;
    let behind = matches!(anchor.attribute("behindDoc"), Some("1") | Some("true"));
    let wrap = elements(anchor).into_iter().find(|n| n.tag_name().namespace() == Some(NS_WP) && n.tag_name().name().starts_with("wrap"));
    let wraps = wrap.is_some_and(|n| n.tag_name().name() != "wrapNone");
    let graphic = anchor.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
    let content = match graphic.attribute("uri") {
        Some(NS_PIC) => {
            let blip = graphic.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
            let part = rels.get(blip.attribute((NS_R, "embed"))?)?.clone();
            let bytes = read(&part)?;
            Content::Picture(AssetRef { sha256: designllm_contracts::sha256(&bytes), mime: parse::mime_for(&part).to_string(), bytes: bytes.len() as u64 })
        }
        Some(NS_WPS) => shape_content(graphic, run_id, tree, rels, styles, read)?,
        Some(chart::NS_CHART) => match chart::frame(graphic, rels, read)? {
            chart::Frame::Supported { chart: parsed, .. } => Content::Chart(parsed),
            chart::Frame::Unsupported => Content::Unsupported,
        },
        _ => return None,
    };
    Some(Floating { width, height, horizontal, vertical, behind, wraps, content })
}

fn along(anchor: Node<'_, '_>, name: &str) -> Option<Along> {
    let node = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, name))?;
    let from = node.attribute("relativeFrom")?.to_string();
    let offset = elements(node)
        .into_iter()
        .find(|n| is_ns(*n, NS_WP, "posOffset"))
        .and_then(|n| n.text())
        .and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let align = elements(node).into_iter().find(|n| is_ns(*n, NS_WP, "align")).and_then(|n| n.text()).map(|t| t.trim().to_string());
    Some(Along { from, offset, align })
}

/// The colour of a `a:solidFill`: an RGB value, or the black and white preset colours.
fn solid_color(fill: Node<'_, '_>) -> Option<String> {
    let color = elements(fill).into_iter().next()?;
    match (color.tag_name().name(), color.attribute("val")) {
        ("srgbClr", Some(hex)) if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) => Some(format!("#{}", hex.to_ascii_uppercase())),
        ("prstClr", Some("black")) => Some("#000000".to_string()),
        ("prstClr", Some("white")) => Some("#FFFFFF".to_string()),
        _ => None,
    }
}

/// A `wps` rectangle: its fill, its line, and the paragraphs of its text box when it has one.
fn shape_content(
    graphic: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<Content> {
    let wsp = graphic.descendants().find(|n| is_ns(*n, NS_WPS, "wsp"))?;
    let sppr = elements(wsp).into_iter().find(|n| is_ns(*n, NS_WPS, "spPr"))?;
    let geometry = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "prstGeom"))?;
    if geometry.attribute("prst") != Some("rect") {
        return None;
    }
    let fill = match elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")) {
        Some(solid) => solid_color(solid)?,
        None => "none".to_string(),
    };
    let line = match elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "ln")) {
        None => None,
        Some(ln) => {
            let width = ln.attribute("w").and_then(units::parse_int).unwrap_or(DEFAULT_LINE_WIDTH);
            match elements(ln).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")) {
                Some(solid) => Some((solid_color(solid)?, width)),
                None => None,
            }
        }
    };
    let body = wsp.descendants().find(|n| is_ns(*n, NS_WPS, "bodyPr"));
    let inset = |name: &str, default: i64| body.and_then(|b| b.attribute(name)).and_then(units::parse_int).unwrap_or(default);
    let insets = [inset("lIns", DEFAULT_INSET_X), inset("tIns", DEFAULT_INSET_Y), inset("rIns", DEFAULT_INSET_X), inset("bIns", DEFAULT_INSET_Y)];
    let text = match wsp.descendants().find(|n| is_ns(*n, NS_WPS, "txbx")).and_then(|txbx| txbx.descendants().find(|n| is_w(*n, "txbxContent"))) {
        None => None,
        Some(content) => Some(box_text(content, run_id, tree, rels, styles, read)?),
    };
    Some(Content::Box { fill, line, insets, text })
}

/// The paragraphs of a text box: the source of its `w:txbxContent` is parsed as a part of its own.
fn box_text(
    content: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<BoxText> {
    let mut inner = String::new();
    for child in elements(content) {
        inner.push_str(std::str::from_utf8(tree.raw(&tree.span(child))).ok()?);
    }
    let root = tree.root();
    let namespaces: String = root
        .namespaces()
        .map(|ns| match ns.name() {
            Some(prefix) => format!(" xmlns:{prefix}=\"{}\"", ns.uri()),
            None => format!(" xmlns=\"{}\"", ns.uri()),
        })
        .collect();
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document{namespaces}>{inner}</w:document>");
    let parsed = parse::parse_part(xml.as_bytes(), styles, rels, read).ok()?;
    let mut blocks = parsed.blocks;
    let left_indents = header_footer::label_part(&mut blocks, &parsed.left_indents, &format!("{run_id}#text"));
    Some(BoxText { blocks, left_indents })
}

/// The page of a section: the section of a page is in the page id (`{section id}/page/{n}`, see the flow layout).
fn section_of(page_id: &str, document: &FlowDocument) -> Option<usize> {
    let (id, _) = page_id.rsplit_once("/page/")?;
    document.sections.iter().position(|s| s.id == id)
}

/// Takes the placeholder box of an anchor run away and returns its page, and its left and top edge (EMU).
fn take_placeholder(scene: &mut RenderScene, run_id: &Id) -> Option<(usize, i64, i64)> {
    for (index, page) in scene.pages.iter_mut().enumerate() {
        if let Some(position) = page.primitives.iter().position(|p| matches!(p, Primitive::Shape { node_id, .. } if node_id == run_id)) {
            if let Primitive::Shape { bounds, .. } = page.primitives.remove(position) {
                return Some((index, bounds.x, bounds.y));
            }
        }
    }
    None
}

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
            from.y += dy;
            to.x += dx;
            to.y += dy;
        }
        Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => {
            bounds.x += dx;
            bounds.y += dy;
        }
    }
}

/// The position of an object along one axis (EMU): `base` and `span` are the reference frame, the object is `size` long.
fn place(along: &Along, base: i64, span: i64, size: i64) -> i64 {
    match along.align.as_deref() {
        Some("center") => base + (span - size) / 2,
        Some("right") | Some("bottom") | Some("outside") => base + span - size,
        _ => base + along.offset,
    }
}

/// Draws the floating objects of the document on their pages (see the module documentation).
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    chart::draw_inline(scene, artifact, context)?;
    let objects = floating_objects(artifact, context)?;
    if objects.is_empty() {
        return Ok(());
    }
    let document = engine::document_of(artifact)?;
    for (run_id, object) in objects {
        let Some(object) = object else {
            scene.diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, "floating object kept in the package and not drawn", Some(&run_id)));
            continue;
        };
        if matches!(object.content, Content::Unsupported) {
            chart::keep_placeholder(scene, &run_id);
            continue;
        }
        let Some((page_index, anchor_x, anchor_y)) = take_placeholder(scene, &run_id) else {
            scene.diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, "floating object has no anchor on a page", Some(&run_id)));
            continue;
        };
        // The flow reports its placeholder as blocking; the object takes its place.
        scene.diagnostics.retain(|d| !(d.code == "inline_object_placeholder" && d.node_id.as_ref() == Some(&run_id)));
        let page = &scene.pages[page_index];
        let size: Size = page.size.clone();
        let setup = section_of(&page.id, document).map(|k| document.sections[k].setup.clone()).unwrap_or_else(|| PageSetup { section_break: Default::default(), columns: Default::default(), 
            size: size.clone(),
            margin_left: 0,
            margin_top: 0,
            margin_right: 0,
            margin_bottom: 0,
        });
        let (x_base, x_span) = match object.horizontal.from.as_str() {
            "page" => (0, size.width),
            "margin" | "column" => (setup.margin_left, size.width - setup.margin_left - setup.margin_right),
            _ => (anchor_x, 0),
        };
        let (y_base, y_span) = match object.vertical.from.as_str() {
            "page" => (0, size.height),
            "margin" => (setup.margin_top, size.height - setup.margin_top - setup.margin_bottom),
            _ => (anchor_y, 0),
        };
        let x = place(&object.horizontal, x_base, x_span, object.width);
        let y = place(&object.vertical, y_base, y_span, object.height);
        let bounds = Rect { x, y, width: object.width, height: object.height };
        let mut drawn: Vec<Primitive> = Vec::new();
        match object.content {
            Content::Picture(asset) => drawn.push(Primitive::Image { node_id: run_id.clone(), bounds, asset, fit: None, image_crop_pixel_rect: None, style: None }),
            Content::Chart(parsed) => drawn.extend(chart::paint(&parsed, bounds, &run_id, context.renderer)?),
            Content::Unsupported => {}
            Content::Box { fill, line, insets, text } => {
                let (stroke, stroke_width) = line.unwrap_or(("none".to_string(), 0));
                let style = Style { fill, stroke, stroke_width, ..Style::default() };
                drawn.push(Primitive::Shape { node_id: run_id.clone(), bounds, shape: "rect".into(), style });
                if let Some(text) = text {
                    let frame = PageSetup { section_break: Default::default(), columns: Default::default(), 
                        size: Size { width: object.width, height: UNBROKEN_HEIGHT },
                        margin_left: insets[0],
                        margin_top: insets[1],
                        margin_right: insets[2],
                        margin_bottom: 0,
                    };
                    let mut blocks = text.blocks;
                    crate::pitch::derive_blocks(&mut blocks, context.renderer)?;
                    let laid_out = FlowDocument {
                        sections: vec![Section { id: format!("{run_id}#box"), setup: frame, blocks }],
                        styles: document.styles.clone(),
                    };
                    let options = flow::LayoutOptions { word_spacing: true, left_indents: Some(&text.left_indents), ..Default::default() };
                    let text_scene = flow::layout_flow_with_options(&laid_out, &[], options, context)?;
                    scene.diagnostics.extend(text_scene.diagnostics);
                    if let Some(page) = text_scene.pages.into_iter().next() {
                        for mut primitive in page.primitives {
                            shift(&mut primitive, x, y);
                            drawn.push(primitive);
                        }
                    }
                }
            }
        };
        if object.wraps {
            scene.diagnostics.push(diag::info("docx.floating_wrap_not_applied", "text does not wrap around a floating object; it is drawn over the text", Some(&run_id)));
        }
        let primitives = &mut scene.pages[page_index].primitives;
        if object.behind {
            for (offset, primitive) in drawn.into_iter().enumerate() {
                primitives.insert(offset, primitive);
            }
        } else {
            primitives.extend(drawn);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::styles::StyleTable;
    use designllm_contracts::sha256;

    const DOC_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#;

    /// A document with one run holding `drawing` (the XML of a `w:drawing`).
    fn document_with(drawing: &str) -> String {
        format!("<w:document {DOC_NS}><w:body><w:p><w:r><w:drawing>{drawing}</w:drawing></w:r></w:p></w:body></w:document>")
    }

    fn anchor_xml(position: &str, graphic: &str) -> String {
        format!(
            r#"<wp:anchor behindDoc="0"><wp:positionH relativeFrom="column"><wp:posOffset>{position}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1000000" cy="500000"/><wp:wrapNone/><a:graphic><a:graphicData uri="{uri}">{graphic}</a:graphicData></a:graphic></wp:anchor>"#,
            uri = if graphic.contains("wps:wsp") { NS_WPS } else { NS_PIC }
        )
    }

    fn floating(xml: &str, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Floating> {
        let tree = tree::Tree::parse(xml.as_bytes()).unwrap();
        let anchor = tree.root().descendants().find(|n| is_ns(*n, NS_WP, "anchor")).unwrap();
        let styles = StyleTable::parse(None).unwrap();
        floating_object(anchor, &"run-1".to_string(), &tree, rels, &styles, read)
    }

    #[test]
    fn a_placement_by_offset_or_alignment_within_its_frame() {
        let by_offset = Along { from: "column".into(), offset: 300, align: None };
        assert_eq!(place(&by_offset, 1000, 5000, 400), 1300, "the offset is measured from the frame's start");
        let centered = Along { from: "margin".into(), offset: 0, align: Some("center".into()) };
        assert_eq!(place(&centered, 1000, 5000, 400), 1000 + (5000 - 400) / 2);
        let right = Along { from: "page".into(), offset: 0, align: Some("right".into()) };
        assert_eq!(place(&right, 0, 5000, 400), 4600, "right alignment ends at the frame's end");
    }

    #[test]
    fn a_picture_keeps_its_size_and_the_bytes_of_its_image() {
        let picture = anchor_xml(
            "3810000",
            r#"<pic:pic><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill></pic:pic>"#,
        );
        let xml = document_with(&picture);
        let mut rels = BTreeMap::new();
        rels.insert("rId4".to_string(), "word/media/image1.png".to_string());
        let read = |part: &str| (part == "word/media/image1.png").then(|| vec![1u8, 2, 3, 4]);
        let object = floating(&xml, &rels, &read).expect("a floating picture is drawn");
        assert_eq!((object.width, object.height), (1_000_000, 500_000));
        assert_eq!(object.horizontal.offset, 3_810_000);
        assert!(!object.wraps, "a picture with no wrap is not reported as wrapping");
        match object.content {
            Content::Picture(asset) => {
                assert_eq!(asset.sha256, sha256(&[1, 2, 3, 4]));
                assert_eq!((asset.mime.as_str(), asset.bytes), ("image/png", 4));
            }
            _ => panic!("the object is a picture"),
        }
    }

    #[test]
    fn a_text_box_keeps_its_fill_line_insets_and_paragraphs() {
        let shape = r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln w="12700"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Boxed text</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr lIns="50800" tIns="25400" rIns="50800" bIns="25400"/></wps:wsp>"#;
        let xml = document_with(&anchor_xml("0", shape));
        let object = floating(&xml, &BTreeMap::new(), &|_| None).expect("a text box is drawn");
        match object.content {
            Content::Box { fill, line, insets, text } => {
                assert_eq!(fill, "none", "no fill is drawn as none");
                assert_eq!(line, Some(("#000000".to_string(), 12_700)), "a 1 pt black line");
                assert_eq!(insets, [50_800, 25_400, 50_800, 25_400]);
                let text = text.expect("the box has text");
                assert_eq!(text.blocks.len(), 1, "one paragraph in the box");
                assert!(matches!(text.blocks[0], FlowBlock::Paragraph(_)), "the box paragraph is a paragraph block, not an opaque one");
            }
            _ => panic!("the object is a shape"),
        }
    }

    #[test]
    fn a_shape_with_a_theme_colour_is_not_drawn() {
        let shape = r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></wps:spPr></wps:wsp>"#;
        let xml = document_with(&anchor_xml("0", shape));
        assert!(floating(&xml, &BTreeMap::new(), &|_| None).is_none(), "a theme colour is not resolved, so the object is left to the placeholder");
    }

    #[test]
    fn the_text_box_frame_is_a_page_the_flow_accepts() {
        assert!(designllm_contracts::Size { width: 1, height: UNBROKEN_HEIGHT }.valid());
    }
}
