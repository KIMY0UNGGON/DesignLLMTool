//! Floating pictures and text boxes of a DOCX layout, drawn where their anchor puts them.
//!
//! The flow lays a run with an anchored object out as a placeholder box at the anchor. This module takes that box away and
//! draws the object at the place `wp:positionH` and `wp:positionV` give: relative to the page, the margins, the column, or
//! the anchor line, with an offset or an alignment. A picture is drawn at its size. A closed `wps` shape is drawn with
//! its fill and line, and a text box with a `wps:txbx` has its paragraphs laid out as a part of their own, inside half its
//! line (`a:ln w`, drawn or not) and its insets, moved down by its `wps:bodyPr anchor` when it is lower than the box, and clipped
//! to the box as Word clips it; with `a:spAutoFit` the box takes the height of its text, and text wraps around that height. A
//! turned box (`a:xfrm rot`) is drawn unturned and reported. A VML text box (`w:pict`, [`vml_text_box`]) placed on the page is
//! drawn as the same box (word-layout-model.md §4.13 VML8); other VML is not drawn. Of an `mc:AlternateContent`, the object of the
//! branch Word reads is drawn ([`chosen_branch`]): the `mc:Choice` whose `Requires` it knows, else the `mc:Fallback`.
//! Text wraps around a picture or a box with `wrapSquare`, `wrapTight` or `wrapThrough` (its bounding box, on the sides `wrapText`
//! names) or with `wrapTopAndBottom` (`flow::FloatWrap`), when its anchor is a paragraph of the body. Elsewhere, such as a table
//! cell, the wrap is not applied and is reported (`docx.floating_wrap_not_applied`). Not drawn: unsupported geometry,
//! a colour from the theme, and an object whose parts are missing (`docx.floating_object_not_rendered`).
//!
//! A `wp:anchor`'s frame is its extent grown by its `wp:effectExtent`: an alignment places that frame, an offset places the
//! extent, and `wp14:sizeRelH`/`wp14:sizeRelV` give the frame a share of the page or of the margins (word-layout-model.md §4.28,
//! record 391).
//!
//! A `wps` shape or text box inside a text line (`wp:inline`) takes the room of its extent in the line as a picture does (the
//! flow reserves it with a stand-in picture, [`SHAPE_MIME`]), and a text box with `a:spAutoFit` the height of its text; a
//! rectangle is drawn in that box as a floating one is (word-layout-model.md §4.26, record 381).

use std::collections::BTreeMap;

use designllm_contracts::{
    Artifact, AssetRef, Diagnostic, DltResult, EngineContext, FlowBlock, FlowDocument, Id, NodeClip, NodeTransform, PageSetup, PathCommand, PathSpec,
    Point, Primitive, Rect, RenderPage, RenderProvider, RenderScene, Section, Size, SourceRegion, Style,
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
use crate::tree::{self, elements, is_ns, is_w, NS_A, NS_MC, NS_PIC, NS_R, NS_W14, NS_WP};
use crate::units;
use crate::write;

const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
/// `wp14`: Word 2010's drawing extensions (`wp14:sizeRelH`, `wp14:sizeRelV`).
const NS_WP14_DRAWING: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
const NS_V: &str = "urn:schemas-microsoft-com:vml";
const NS_O: &str = "urn:schemas-microsoft-com:office:office";
const NS_W10: &str = "urn:schemas-microsoft-com:office:word";
/// The namespaces whose prefixes in an `mc:Choice Requires` take the Choice: `wps` (measured, word-layout-model.md §4.13
/// `vml8/mc/choice`), and `wpg`, `wp14`, `w14`, `a14` and VML, which §8 step 5f (f) lists as known (not measured). A prefix of
/// another namespace, or one not declared, takes the `mc:Fallback` (`vml8/mc/fallback`, `Requires="zz"`).
const CHOICE_NAMESPACES: [&str; 7] = [
    NS_WPS,
    "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup",
    "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing",
    NS_W14,
    "http://schemas.microsoft.com/office/drawing/2010/main",
    NS_V,
    NS_O,
];
/// The stand-in asset type of a `wps` shape in a text line ([`shape_asset`]): the flow reserves the shape's extent with it as with a
/// picture's, and [`draw_inline_shapes`] draws the shape in that box. It is never stored or read.
pub(crate) const SHAPE_MIME: &str = "application/vnd.ms-office.wordprocessingShape+xml";
/// The default insets of a text box (`wps:bodyPr`): 0.1 inch across and 0.05 inch down, in EMU.
const DEFAULT_INSET_X: i64 = 91_440;
const DEFAULT_INSET_Y: i64 = 45_720;
/// The line of a shape without a width: 0.75 pt, in EMU.
const DEFAULT_LINE_WIDTH: i64 = 9_525;
/// The height of the page a text box is laid out on: its text runs down without a page break (EMU). It is the largest
/// page height the flow accepts (Size::valid); a taller frame is an invalid page and the flow lays it out as A4.
const UNBROKEN_HEIGHT: i64 = 10_000 * designllm_contracts::EMU_PER_MM;

/// The paragraphs of a text box, with their left indents and the row properties of its tables by the box's own ids.
struct BoxText {
    blocks: Vec<FlowBlock>,
    left_indents: BTreeMap<Id, i64>,
    table_rows: BTreeMap<Id, flow::TableRowFlags>,
    table_insets: BTreeMap<Id, flow::TableInsets>,
    /// The mark's run style of its paragraphs without runs (`parse::PartBlocks::mark_styles`).
    mark_styles: BTreeMap<Id, Style>,
    /// The markers of its list paragraphs and their layout (`parse::PartBlocks::list_markers`, `list_layouts`).
    list_markers: BTreeMap<Id, flow::ListMarker>,
    list_layouts: BTreeMap<Id, flow::ListLayout>,
    /// The tab stops of its paragraphs (`parse::PartBlocks::tab_sets`).
    tab_sets: BTreeMap<Id, flow::TabSet>,
    /// The document's default tab stop interval (`engine::Original::default_tab_stop`), set by `floating_objects`.
    default_tab_stop: Option<i64>,
    /// Whether justified lines squeeze (`flow::LayoutOptions::justify_squeeze`), set by `floating_objects`.
    justify_squeeze: bool,
    /// The document grid its text takes (the anchor section's, word-snapchars-model.md §8.1), set by `floating_objects`.
    grid: BoxGrid,
    /// How its paragraphs break and spread their lines (`parse::PartBlocks::breaks`).
    word_breaks: engine::StoryBreaks,
}

/// The document grid of a text box's text ([`BoxText::grid`]): the line pitch and the base cell of a snap-to-characters grid (the
/// Normal style's font size and `w:charSpace`) of the anchor's section, the paragraphs whose style chain leaves `w:snapToGrid` on,
/// whether table cells take the line grid, and compatibility mode 15 (the cell fits the text's width).
#[derive(Clone, Debug, Default)]
struct BoxGrid {
    pitch: Option<i64>,
    cell: Option<i64>,
    snapping: std::collections::BTreeSet<Id>,
    in_tables: bool,
    fit: bool,
}

/// The vertical place of a text box's text (`wps:bodyPr anchor`): `t` (and `just`, `dist`, not measured) at the top, `ctr` in
/// the middle, `b` at the bottom of the box's clip.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TextAnchor {
    Top,
    Center,
    Bottom,
}

enum Content {
    /// A picture, with how it is drawn (`vml_picture_style`).
    Picture(AssetRef, Option<Style>),
    /// A closed shape, including its optional text story.
    Box(BoxPaint),
    /// A line `wps` shape (`prst="line"`, record 470) from the top left to the bottom right of its box, or across it as
    /// `flipH`/`flipV` turn it; `arrow` an arrowhead at its end (`a:tailEnd`).
    Line { line: (String, i64), arrow: bool, flip_h: bool, flip_v: bool },
    Chart(Box<chart::Chart>),
    /// A SmartArt, drawn from its stored drawing (`diagram::paint`).
    Diagram(Box<crate::diagram::Diagram>),
    /// A chart this module does not draw: its placeholder stays, and the flow's placeholder diagnostic is informational.
    Unsupported,
}

struct Floating {
    /// The size, place, distances from text and wrap of the object (EMU).
    wrap: flow::FloatWrap,
    behind: bool,
    /// The object has a wrap other than `wrapNone`.
    wraps: bool,
    /// The anchor is a paragraph of the body, which the layout lays out.
    in_body: bool,
    content: Content,
    /// The `wp:effectExtent` (left, top, right, bottom) that `wrap`'s frame holds around the object ([`frame_anchor`]).
    effect: [i64; 4],
}

impl Floating {
    /// Whether the layout wraps text around the object.
    fn applied(&self) -> bool {
        self.in_body && self.wrap.mode != flow::WrapMode::NoWrap
    }
}

/// The floating objects of the document by the id of their anchor run; for an object this module cannot draw, the report, and
/// the wrap of a `wp:anchor` among them that text wraps around in the layout (Word wraps text around it all the same:
/// word-corpus-roundtrip.md, `lo_import__tdf143219_ContourWrap_rotate`, a `wps` triangle).
#[allow(clippy::type_complexity)]
fn floating_objects(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(Id, Result<Floating, String>, Option<flow::FloatWrap>)>> {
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
    let setup = TextSetup::new(artifact, context, document, &original)?;
    // The paragraphs of the body: the layout lays these out, so only their objects wrap text.
    let body: std::collections::BTreeSet<Id> = document
        .sections
        .iter()
        .flat_map(|s| s.blocks.iter())
        .filter_map(|b| match b {
            FlowBlock::Paragraph(p) => Some(p.id.clone()),
            _ => None,
        })
        .collect();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = crate::model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id) else { continue };
            if !is_w(child, "r") {
                continue;
            }
            let mut undrawn = None;
            let object = match placed_object(child) {
                None => continue,
                Some(Placed::Anchor(anchor)) => {
                    let page = setup.page_of(&p.id, document);
                    let object = floating_object(anchor, &run.id, &tree, &rels, &original.styles, &read, original.legacy_tables).map(|mut object| {
                        object.effect = frame_anchor(&mut object.wrap, anchor, page);
                        object
                    });
                    // A box that takes the height of its text (`spAutoFit`) has a height only its laid out text gives
                    // (`wrap_floats`), and is left out when it is not drawn.
                    let autofit = anchor.descendants().any(|n| n.tag_name().name() == "spAutoFit");
                    if object.is_none() && body.contains(&p.id) && !autofit {
                        undrawn = anchor_wrap(anchor, &run.id).filter(|wrap| wrap.mode != flow::WrapMode::NoWrap).map(|mut wrap| {
                            frame_anchor(&mut wrap, anchor, page);
                            wrap
                        });
                    }
                    object.ok_or_else(|| "floating object kept in the package and not drawn".to_string())
                }
                Some(Placed::Vml(shape)) => vml_object(shape, &run.id, &tree, &rels, &original.styles, &read, original.legacy_tables),
                Some(Placed::VmlPicture(shape)) if word_art(shape).is_some() => Err("VML WordArt text in the body kept in the package and not drawn".to_string()),
                Some(Placed::VmlPicture(shape)) => vml_floating_picture(shape, &run.id, &rels, &read)
                    .ok_or_else(|| "VML picture kept in the package and not drawn: its size, place or image is not read".to_string()),
            };
            out.push((run.id.clone(), object.map(|mut object| {
                if let Content::Box(BoxPaint { text: Some(text), .. }) = &mut object.content {
                    setup.apply(text, &p.id, &original.styles);
                }
                Floating { in_body: body.contains(&p.id), ..object }
            }), undrawn));
        }
    });
    Ok(out)
}

/// What the text of a text box takes from its document ([`BoxText`]'s `default_tab_stop`, `justify_squeeze` and `grid`): the
/// document's default tab stop and the document grid of the section of the box's paragraph.
struct TextSetup {
    default_tab_stop: Option<i64>,
    legacy_tables: bool,
    grids: Vec<crate::grid::SectionGrid>,
    in_tables: bool,
    normal: i64,
    section_of_paragraph: BTreeMap<Id, usize>,
}

impl TextSetup {
    fn new(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument, original: &engine::Original) -> DltResult<Self> {
        // The document grid of each section, which the text of the boxes anchored in it takes.
        let grids = crate::grid::section_grids(artifact, context)?;
        let in_tables = crate::grid::grid_in_tables(artifact, context)?;
        let normal = original.styles.run_style(original.styles.default_paragraph_style(), None, &crate::props::RunProps::default()).font_size;
        let mut section_of_paragraph = BTreeMap::new();
        for (index, section) in document.sections.iter().enumerate() {
            let alone = FlowDocument { sections: vec![section.clone()], styles: BTreeMap::new() };
            flow::tree::for_each_paragraph(&alone, |p| {
                section_of_paragraph.insert(p.id.clone(), index);
            });
        }
        Ok(TextSetup { default_tab_stop: original.default_tab_stop, legacy_tables: original.legacy_tables, grids, in_tables, normal, section_of_paragraph })
    }

    /// The page setup of the section of paragraph `paragraph` of `document`.
    fn page_of<'d>(&self, paragraph: &Id, document: &'d FlowDocument) -> Option<&'d PageSetup> {
        self.section_of_paragraph.get(paragraph).and_then(|&index| document.sections.get(index)).map(|section| &section.setup)
    }

    /// Sets what `text`, the text of a box of paragraph `paragraph`, takes from the document.
    fn apply(&self, text: &mut BoxText, paragraph: &Id, styles: &StyleTable) {
        text.default_tab_stop = self.default_tab_stop;
        text.justify_squeeze = !self.legacy_tables;
        let grid = self.section_of_paragraph.get(paragraph).and_then(|&index| self.grids.get(index)).cloned().unwrap_or_default();
        let mut snapping = std::collections::BTreeSet::new();
        let blocks = FlowDocument { sections: vec![Section { id: String::new(), setup: PageSetup::default(), blocks: text.blocks.clone() }], styles: BTreeMap::new() };
        flow::tree::for_each_paragraph(&blocks, |p| {
            if styles.para_snap_to_grid(p.style_ref.as_deref(), &crate::props::ParaProps::default()) {
                snapping.insert(p.id.clone());
            }
        });
        text.grid = BoxGrid { pitch: grid.line_pitch, cell: grid.snap_chars.map(|space| self.normal + space), snapping, in_tables: self.in_tables, fit: !self.legacy_tables };
    }
}

/// The stand-in asset of the `wps` shape of `wp:inline` `inline` ([`SHAPE_MIME`]), which the flow lays out as a picture of the
/// shape's extent (`parse::inline_picture_of`).
pub(crate) fn shape_asset(inline: Node<'_, '_>) -> AssetRef {
    let name = inline.descendants().find(|n| is_ns(*n, NS_WP, "docPr")).and_then(|n| n.attribute("id")).unwrap_or_default();
    AssetRef { sha256: designllm_contracts::sha256(name.as_bytes()), mime: SHAPE_MIME.to_string(), bytes: 0 }
}

/// The `wps` graphic of the `wp:inline` of run `run` in the branch Word reads (`parse::inline_picture_of`), and its width (EMU).
fn inline_shape_graphic<'a, 'input>(run: Node<'a, 'input>) -> Option<(Node<'a, 'input>, i64)> {
    let scope = match elements(run).into_iter().find(|n| is_ns(*n, NS_MC, "AlternateContent")) {
        Some(alternate) => chosen_branch(alternate)?,
        None => run,
    };
    let inline = scope.descendants().find(|n| is_ns(*n, NS_WP, "inline"))?;
    let width = elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "extent")).and_then(|e| e.attribute("cx")).and_then(units::parse_int)?;
    let graphic = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
    (graphic.attribute("uri") == Some(NS_WPS) && graphic.descendants().any(|n| is_ns(n, NS_WPS, "wsp"))).then_some((graphic, width))
}

/// Whether the engine draws the `wps` shape in the line of run `run` (`parse::drawn_object`): a closed shape whose fill and line it
/// reads, as [`shape_content`] reads them.
pub(crate) fn drawn_inline_shape(run: Node<'_, '_>) -> bool {
    let Some((graphic, _)) = inline_shape_graphic(run) else { return false };
    let Some(sppr) = graphic.descendants().find(|n| is_ns(*n, NS_WPS, "wsp")).and_then(|wsp| elements(wsp).into_iter().find(|n| is_ns(*n, NS_WPS, "spPr"))) else { return false };
    let closed = elements(sppr).into_iter().any(|n| {
        is_ns(n, NS_A, "prstGeom") && n.attribute("prst").is_some_and(|name| name == "rect" || preset_geometry(name, n, sppr).is_some())
    });
    let fill = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")).is_none_or(|solid| solid_color(solid).is_some());
    let line = elements(sppr)
        .into_iter()
        .find(|n| is_ns(*n, NS_A, "ln"))
        .and_then(|ln| elements(ln).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")))
        .is_none_or(|solid| solid_color(solid).is_some());
    closed && fill && line
}

/// A `wps` shape in a text line: its run, its width (EMU), and what is drawn (`None`: a shape this module does not draw, which
/// keeps its room).
struct InlineShape {
    run: Id,
    width: i64,
    content: Option<Content>,
}

/// The `wps` shapes and text boxes inside the text lines of the document's body (word-layout-model.md §4.26).
fn inline_shapes(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<InlineShape>> {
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
    let mut found = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = crate::model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            // A run, or the run of a tracked insertion of a text box (Word's tracked Insert Text Box, 425).
            let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id).and_then(crate::parse::object_run) else { continue };
            if let Some((graphic, width)) = inline_shape_graphic(child) {
                let content = shape_content(graphic, &run.id, &tree, &rels, &original.styles, &read, original.legacy_tables).filter(|c| matches!(c, Content::Box(_)));
                found.push((p.id.clone(), InlineShape { run: run.id.clone(), width, content }));
            }
        }
    });
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let setup = TextSetup::new(artifact, context, document, &original)?;
    Ok(found
        .into_iter()
        .map(|(paragraph, mut shape)| {
            if let Some(Content::Box(BoxPaint { text: Some(text), .. })) = &mut shape.content {
                setup.apply(text, &paragraph, &original.styles);
            }
            shape
        })
        .collect())
}

/// The height (EMU) of each text box in a text line of the body that takes the height of its text (`a:spAutoFit`), by its run:
/// Word lays its text out again and the line takes the new height (word-layout-model.md §4.26 `autofit`: a 30 pt box of four
/// lines is 60.9 pt in the line). The flow lays the box out at this height (`engine::inline_pictures`).
pub(crate) fn inline_shape_heights(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<BTreeMap<Id, i64>> {
    let mut out = BTreeMap::new();
    let shapes = inline_shapes(artifact, context)?;
    if shapes.is_empty() {
        return Ok(out);
    }
    let document = engine::document_of(artifact)?;
    for shape in shapes {
        if let Some(Content::Box(BoxPaint { autofit: true, text: Some(text), insets, line_width, .. })) = shape.content {
            let half = line_width / 2;
            if let Some(end) = lay_out_box_text(text, shape.width, insets, half, &shape.run, document, context)?.end {
                out.insert(shape.run, autofit_height(end, insets, half));
            }
        }
    }
    Ok(out)
}

/// Draws the `wps` shapes in the text lines of the body over the boxes the flow reserved for them ([`SHAPE_MIME`]): a rectangle
/// as a floating one ([`paint_box`]); a shape this module does not draw leaves its room empty.
fn draw_inline_shapes(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let shapes = inline_shapes(artifact, context)?;
    if shapes.is_empty() {
        return Ok(());
    }
    let document = engine::document_of(artifact)?;
    for shape in shapes {
        let reserved = |p: &Primitive| matches!(p, Primitive::Image { node_id, asset, .. } if node_id == &shape.run && asset.mime == SHAPE_MIME);
        let Some((page_index, index)) = scene.pages.iter().enumerate().find_map(|(k, page)| page.primitives.iter().position(reserved).map(|index| (k, index))) else { continue };
        let Primitive::Image { bounds, .. } = scene.pages[page_index].primitives.remove(index) else { continue };
        let Some(Content::Box(paint)) = shape.content else { continue };
        let painted = paint_box(paint, bounds, shape.width, &shape.run, document, context)?;
        scene.diagnostics.extend(painted.diagnostics);
        let page = &mut scene.pages[page_index];
        page.node_clips.extend(painted.clips);
        page.node_transforms.extend(painted.transforms);
        page.source_map.extend(painted.regions);
        for (offset, primitive) in painted.primitives.into_iter().enumerate() {
            page.primitives.insert(index + offset, primitive);
        }
    }
    Ok(())
}

/// The fields of a [`Content::Box`] that [`paint_box`] draws.
struct BoxPaint {
    preset: Option<Preset>,
    fill: String,
    line: Option<(String, i64)>,
    line_width: i64,
    insets: [i64; 4],
    autofit: bool,
    anchor: TextAnchor,
    rotation: i64,
    vml: bool,
    text: Option<BoxText>,
}

/// A box drawn by [`paint_box`]: its primitives, the clips of its text, and what is reported.
struct PaintedBox {
    transforms: Vec<NodeTransform>,
    primitives: Vec<Primitive>,
    clips: Vec<NodeClip>,
    diagnostics: Vec<Diagnostic>,
    /// The source regions of the box's text lines shown in the box, in page coordinates: a click there edits the box's text
    /// (record 434).
    regions: Vec<SourceRegion>,
}

/// Draws a closed `wps` shape or text box in `bounds` (`width` wide, its text laid out at that width), the run `run_id`'s.
fn paint_box(paint: BoxPaint, bounds: Rect, width: i64, run_id: &Id, document: &FlowDocument, context: &EngineContext<'_>) -> DltResult<PaintedBox> {
    let BoxPaint { preset, fill, line, line_width, insets, autofit, anchor, rotation, vml, text } = paint;
    let mut diagnostics = Vec::new();
    let mut clips: Vec<NodeClip> = Vec::new();
    let mut transforms = Vec::new();
    let mut regions: Vec<SourceRegion> = Vec::new();
    let (stroke, stroke_width) = line.unwrap_or(("none".to_string(), 0));
    // Word's text area starts half the outline inside the box's edge, then the insets (word-table-stories.md §3.6), with
    // the outline's width whether it is drawn or not (word-layout-model.md §4.13).
    let half = line_width / 2;
    if preset.is_none() && rotation != 0 {
        // Word turns the box and its text about the box's centre (word-layout-model.md §4.13 `rot90`), and a VML box's
        // outline but not its text (`vml8/rot90`); the renderer has no turned text yet, so the box is drawn unturned
        // (owner decision 3 of §8 step 5f).
        let degrees = rotation as f64 / 60_000.0;
        let message = if vml {
            format!("VML text box drawn without its rotation of {degrees} degrees (style rotation); Word turns the box's outline and places its text level in the turned box")
        } else {
            format!("text box drawn without its rotation of {degrees} degrees (a:xfrm rot); Word turns the box and its text")
        };
        diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, message, Some(run_id)));
    }
    let outer = bounds;
    let mut bounds = preset.as_ref().map_or(outer, |p| p.text_rect(outer));
    let width = if preset.is_some() { bounds.width } else { width };
    let mut content: Vec<Primitive> = Vec::new();
    let no_room = preset.is_some() && (width <= insets[0] + insets[2] + 2 * half || bounds.height <= insets[1] + insets[3] + 2 * half);
    if text.is_some() && no_room {
        diagnostics.push(diag::info(flow::DOC_CONTENT_CLIPPED, format!("The insets leave no text area inside shape {run_id}"), Some(run_id)));
    } else if let Some(text) = text {
        let BoxPage { page, diagnostics: text_diagnostics, end } = lay_out_box_text(text, width, insets, half, run_id, document, context)?;
        diagnostics.extend(text_diagnostics);
        if let Some(page) = page {
            // An autofit box ends below its text's last line box by the bottom inset and half the outline.
            if autofit {
                if let Some(end) = end {
                    bounds.height = autofit_height(end, insets, half);
                }
            }
            let clip = box_clip(bounds, half, insets);
            let dy = anchor_offset(anchor, half + insets[1], end, clip.height);
            // D2: a box smaller than its text hides the rest, as Word does; the report says so (the text's lines are
            // in the box's own coordinates, so the clip is moved there).
            let local = Rect { x: clip.x - bounds.x, y: clip.y - bounds.y - dy, ..clip };
            if let Some(hidden) = flow::hidden_content(&page.source_map, local) {
                let message = format!(
                    "Text box {run_id}: the box is smaller than its text and hides part of it ({}; {}), as Word does; enlarge the box or let it resize to fit its text (spAutoFit)",
                    hidden.sides(),
                    hidden.line_counts(),
                );
                diagnostics.push(hidden.params(diag::info(flow::DOC_CONTENT_CLIPPED, message, Some(run_id))));
            }
            for mut primitive in page.primitives {
                shift(&mut primitive, bounds.x, bounds.y + dy);
                content.push(primitive);
            }
            // The cell clips of the box's tables move with the box's text.
            clips.extend(page.node_clips.iter().map(|clip| header_footer::shift_clip(clip, bounds.x, bounds.y + dy)));
            // The regions of the lines the box shows (a line wholly outside its clip is hidden, as Word hides it).
            let shown = box_clip(bounds, half, insets);
            let moved = |r: Rect| Rect { x: r.x + bounds.x, y: r.y + bounds.y + dy, ..r };
            for region in page.source_map {
                let at = moved(region.bounds);
                if at.y + at.height <= shown.y || at.y >= shown.y + shown.height {
                    continue;
                }
                regions.push(SourceRegion { bounds: at, grapheme_rects: region.grapheme_rects.into_iter().map(moved).collect(), ..region });
            }
        }
        clip_to_box(&content, box_clip(bounds, half, insets), &mut clips);
    }
    let style = Style { fill, stroke, stroke_width, ..Style::default() };
    let mut drawn = if let Some(preset) = preset {
        let Preset { geometry, adjust, flip_h, flip_v } = preset;
        if rotation != 0 || flip_h || flip_v {
            let turn = NodeTransform { node_id: run_id.clone(), bounds: outer, rotation_millidegrees: (rotation / 60) as i32, flip_h, flip_v };
            let ids: std::collections::BTreeSet<_> = content.iter().map(|p| node_and_box(p).0).collect();
            transforms.extend(ids.into_iter().map(|id| NodeTransform { node_id: id.to_string(), ..turn.clone() }));
            transforms.push(turn);
        }
        paint_preset(&geometry, &adjust, &style, outer, run_id)
    } else {
        vec![Primitive::Shape { node_id: run_id.clone(), bounds, shape: "rect".into(), style }]
    };
    drawn.extend(content);
    Ok(PaintedBox { primitives: drawn, clips, transforms, diagnostics, regions })
}

/// The protected runs that are floating anchors. They take no inline width ([`flow::LayoutOptions::zero_advance`]).
pub(crate) fn anchor_run_ids(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<std::collections::BTreeSet<Id>> {
    Ok(floating_objects(artifact, context)?.into_iter().map(|(id, _, _)| id).collect())
}

/// The floating objects that text wraps around in the layout (`flow::LayoutOptions::floats`). A text box that takes the height of
/// its text (`a:spAutoFit`) wraps the text around that height, not its `wp:extent` (word-layout-model.md §4.13 `tbx8/wrap/fit`).
/// Only a box placed down the page by an offset or at the top: the top of a box aligned otherwise depends on its height, and
/// [`draw`] places it by its `wp:extent` (not measured).
pub(crate) fn wrap_floats(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<flow::FloatWrap>> {
    let mut out = Vec::new();
    for (_, object, undrawn) in floating_objects(artifact, context)? {
        let object = match object {
            Ok(object) if object.applied() => object,
            Ok(_) => continue,
            Err(_) => {
                out.extend(undrawn);
                continue;
            }
        };
        let mut wrap = object.wrap;
        let [left, top, right, bottom] = object.effect;
        if let Content::Box(BoxPaint { autofit: true, text: Some(text), insets, line_width, .. }) = object.content {
            if matches!(wrap.vertical.align.as_deref(), None | Some("top")) {
                let half = line_width / 2;
                let document = engine::document_of(artifact)?;
                if let Some(end) = lay_out_box_text(text, wrap.width - left - right, insets, half, &wrap.run, document, context)?.end {
                    wrap.height = autofit_height(end, insets, half) + top + bottom;
                }
            }
        }
        out.push(wrap);
    }
    Ok(out)
}

fn floating_object(
    anchor: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    legacy_tables: bool,
) -> Option<Floating> {
    let wrap = anchor_wrap(anchor, run_id)?;
    let behind = matches!(anchor.attribute("behindDoc"), Some("1") | Some("true"));
    let wraps = elements(anchor).into_iter().any(|n| n.tag_name().namespace() == Some(NS_WP) && n.tag_name().name().starts_with("wrap") && n.tag_name().name() != "wrapNone");
    let graphic = anchor.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
    let content = match graphic.attribute("uri") {
        Some(NS_PIC) => {
            let blip = graphic.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
            let part = rels.get(blip.attribute((NS_R, "embed"))?)?.clone();
            let bytes = read(&part)?;
            Content::Picture(AssetRef { sha256: designllm_contracts::sha256(&bytes), mime: parse::mime_for(&part).to_string(), bytes: bytes.len() as u64 }, None)
        }
        Some(NS_WPS) => shape_content(graphic, run_id, tree, rels, styles, read, legacy_tables)?,
        Some(chart::NS_CHART) => match chart::frame(graphic, rels, read)? {
            chart::Frame::Supported { chart: parsed, .. } => Content::Chart(parsed),
            chart::Frame::Unsupported => Content::Unsupported,
        },
        Some(crate::diagram::NS_DGM) => Content::Diagram(Box::new(crate::diagram::frame(graphic, rels, read, &styles.theme)?)),
        _ => return None,
    };
    Some(Floating { wrap, behind, wraps, in_body: false, content, effect: [0; 4] })
}

/// An anchored picture of a header or footer part (word-layout-model.md §4.21): where it stands, its image, and whether it is
/// behind the part's text (`behindDoc`).
#[derive(Clone, Debug)]
pub(crate) struct PartAnchor {
    pub(crate) wrap: flow::FloatWrap,
    pub(crate) drawing: PartDrawing,
    pub(crate) behind: bool,
    /// How the picture is drawn: Word's watermark washout as an opacity (`vml_picture_style`), or none.
    pub(crate) style: Option<Style>,
}

/// What an anchored object of a header or footer draws.
#[derive(Clone, Debug)]
pub(crate) enum PartDrawing {
    Picture(AssetRef),
    /// VML WordArt text (Word's text watermark, [`vml_word_art`]).
    Text(WordArt),
}

/// The picture of the `wp:anchor` of the run `run` (a `w:r`) of a header or footer part, read through the part's relationships
/// `rels`; `None` when the run has no anchored picture or its image is missing.
pub(crate) fn part_anchor(run: Node<'_, '_>, run_id: &Id, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<PartAnchor> {
    let anchor = match placed_object(run)? {
        Placed::Anchor(anchor) => anchor,
        Placed::VmlPicture(shape) => {
            let (wrap, behind) = vml_wrap(shape, run_id)?;
            if let Some(art) = word_art(shape) {
                return Some(PartAnchor { wrap, drawing: PartDrawing::Text(art), behind, style: None });
            }
            return Some(PartAnchor { wrap, drawing: PartDrawing::Picture(vml_image(shape, rels, read)?), behind, style: vml_picture_style(shape) });
        }
        Placed::Vml(_) => return None,
    };
    let wrap = anchor_wrap(anchor, run_id)?;
    let graphic = anchor.descendants().find(|n| is_ns(*n, NS_A, "graphicData")).filter(|g| g.attribute("uri") == Some(NS_PIC))?;
    let blip = graphic.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
    let part = rels.get(blip.attribute((NS_R, "embed"))?)?;
    let bytes = read(part)?;
    let asset = AssetRef { sha256: designllm_contracts::sha256(&bytes), mime: parse::mime_for(part).to_string(), bytes: bytes.len() as u64 };
    Some(PartAnchor { wrap, drawing: PartDrawing::Picture(asset), behind: matches!(anchor.attribute("behindDoc"), Some("1") | Some("true")), style: None })
}

/// The size, place, distances from text and wrap of a `wp:anchor` (EMU). A square or top and bottom wrap keeps the text from
/// `wp:extent` grown by `wp:effectExtent` (ECMA-376 §20.4.2.6) and the distances; the turn (`a:xfrm rot`) adds nothing else
/// (word-layout-model.md §4.16 `eff`, `rot45`). A tight or through wrap keeps it from its `wp:wrapPolygon`, 21600 units across
/// `wp:extent`, turned with the object about the extent's centre, and the left and right distances (`tri`, `tri_r90`, `tri_d`).
fn anchor_wrap(anchor: Node<'_, '_>, run_id: &Id) -> Option<flow::FloatWrap> {
    let extent = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
    let width = extent.attribute("cx").and_then(units::parse_int)?;
    let height = extent.attribute("cy").and_then(units::parse_int)?;
    // A straight line may have no width or no height (a flat or upright line, record 470); such an object is placed only when
    // the text does not wrap around it.
    if width < 0 || height < 0 || (width == 0 && height == 0) {
        return None;
    }
    let horizontal = axis(anchor, "positionH")?;
    let vertical = axis(anchor, "positionV")?;
    let mut dist = ["distL", "distT", "distR", "distB"].map(|name| anchor.attribute(name).and_then(units::parse_int).unwrap_or(0));
    let wrap = elements(anchor).into_iter().find(|n| n.tag_name().namespace() == Some(NS_WP) && n.tag_name().name().starts_with("wrap"));
    let mode = wrap.map_or(flow::WrapMode::NoWrap, wrap_mode);
    if (width == 0 || height == 0) && mode != flow::WrapMode::NoWrap {
        return None;
    }
    let rotation = anchor.descendants().find(|n| is_ns(*n, NS_A, "xfrm")).and_then(|xfrm| xfrm.attribute("rot")).and_then(units::parse_int).unwrap_or(0);
    let outline = wrap.and_then(|wrap| wrap_outline(wrap, width, height, rotation)).unwrap_or_default();
    if outline.is_empty() {
        if let Some(effect) = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, "effectExtent")) {
            for (k, name) in ["l", "t", "r", "b"].into_iter().enumerate() {
                dist[k] += effect.attribute(name).and_then(units::parse_int).unwrap_or(0);
            }
        }
    }
    Some(flow::FloatWrap { run: run_id.clone(), width, height, horizontal, vertical, dist, mode, outline })
}

/// Makes the wrap of `anchor` ([`anchor_wrap`]) place the frame Word places, and returns the `wp:effectExtent` (left, top, right,
/// bottom; EMU) the frame now holds around the object (word-layout-model.md §4.28):
///
/// - the frame is the extent grown by the effectExtent; an alignment places the frame (`right_eff`: the box's right 18 pt inside
///   the column; `wide`: centred 0.9 pt left of `noeffect`), an offset places the extent (`offset_eff`). The frame keeps the
///   text away by the distances alone, and a wrap polygon is moved with the extent.
/// - `wp14:sizeRelH`/`wp14:sizeRelV` with a share (thousandths of a percent) above 0 of `margin` or `page` make the frame that
///   share of the page's width or height, less the margins for `margin` (`pct_margin`, `pct_page`, `pct_h_margin`), the object
///   the frame less the effectExtent (`pct_margin_eff`, `pct_h_eff`). A share of 0 keeps the extent (`pct_zero`); other
///   references are not measured and keep it. A box that takes the height of its text takes it whatever the share (`pct_h_fit`,
///   [`wrap_floats`]).
fn frame_anchor(wrap: &mut flow::FloatWrap, anchor: Node<'_, '_>, page: Option<&PageSetup>) -> [i64; 4] {
    let effect = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, "effectExtent")).map_or([0; 4], |e| {
        ["l", "t", "r", "b"].map(|name| e.attribute(name).and_then(units::parse_int).unwrap_or(0))
    });
    let [left, top, right, bottom] = effect;
    wrap.width += left + right;
    wrap.height += top + bottom;
    if wrap.outline.is_empty() {
        // `anchor_wrap` keeps the text from the effectExtent with the distances; the frame holds it now.
        for (dist, grown) in wrap.dist.iter_mut().zip(effect) {
            *dist -= grown;
        }
    } else {
        for point in &mut wrap.outline {
            *point = (point.0 + left, point.1 + top);
        }
    }
    if wrap.horizontal.align.is_none() {
        wrap.horizontal.offset -= left;
    }
    if wrap.vertical.align.is_none() {
        wrap.vertical.offset -= top;
    }
    let Some(page) = page else { return effect };
    let share = |element: &str, value: &str| {
        let node = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP14_DRAWING, element))?;
        let share = elements(node).into_iter().find(|n| is_ns(*n, NS_WP14_DRAWING, value))?.text()?.trim().parse::<i64>().ok().filter(|&s| s > 0)?;
        Some((node.attribute("relativeFrom")?.to_string(), share))
    };
    let scaled = |base: i64, share: i64| (i128::from(base) * i128::from(share) / 100_000) as i64;
    match share("sizeRelH", "pctWidth") {
        Some((from, share)) if from == "page" => wrap.width = scaled(page.size.width, share),
        Some((from, share)) if from == "margin" => wrap.width = scaled(page.size.width - page.margin_left - page.margin_right, share),
        _ => {}
    }
    match share("sizeRelV", "pctHeight") {
        Some((from, share)) if from == "page" => wrap.height = scaled(page.size.height, share),
        Some((from, share)) if from == "margin" => wrap.height = scaled(page.size.height - page.margin_top - page.margin_bottom, share),
        _ => {}
    }
    effect
}

/// The `wp:wrapPolygon` of a tight or through wrap relative to the top left of an object of `width` × `height` EMU turned by
/// `rotation` (60000ths of a degree, clockwise) about its centre. None for other wraps and polygons of fewer than three points.
fn wrap_outline(wrap: Node<'_, '_>, width: i64, height: i64, rotation: i64) -> Option<Vec<(i64, i64)>> {
    if !matches!(wrap.tag_name().name(), "wrapTight" | "wrapThrough") {
        return None;
    }
    let polygon = elements(wrap).into_iter().find(|n| is_ns(*n, NS_WP, "wrapPolygon"))?;
    let (sin, cos) = (rotation as f64 / 60_000.0).to_radians().sin_cos();
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    let points: Vec<(i64, i64)> = elements(polygon)
        .into_iter()
        .filter(|n| is_ns(*n, NS_WP, "start") || is_ns(*n, NS_WP, "lineTo"))
        .filter_map(|n| {
            let x = n.attribute("x").and_then(units::parse_int)? as f64 * width as f64 / 21_600.0 - cx;
            let y = n.attribute("y").and_then(units::parse_int)? as f64 * height as f64 / 21_600.0 - cy;
            Some(((cx + x * cos - y * sin).round() as i64, (cy + x * sin + y * cos).round() as i64))
        })
        .collect();
    (points.len() >= 3).then_some(points)
}

/// The wrap of an object by its wrap element. Square, tight and through wrap around the object's outline, which a polygon takes
/// as its bounding box; top and bottom keeps the text above and below the object.
fn wrap_mode(wrap: Node<'_, '_>) -> flow::WrapMode {
    let sides = match wrap.attribute("wrapText") {
        Some("left") => flow::WrapSides::Left,
        Some("right") => flow::WrapSides::Right,
        Some("largest") => flow::WrapSides::Largest,
        _ => flow::WrapSides::Both,
    };
    match wrap.tag_name().name() {
        "wrapSquare" | "wrapTight" | "wrapThrough" => flow::WrapMode::Square(sides),
        "wrapTopAndBottom" => flow::WrapMode::TopAndBottom,
        _ => flow::WrapMode::NoWrap,
    }
}

fn axis(anchor: Node<'_, '_>, name: &str) -> Option<flow::FloatAxis> {
    let node = elements(anchor).into_iter().find(|n| is_ns(*n, NS_WP, name))?;
    let from = node.attribute("relativeFrom")?.to_string();
    let offset = elements(node)
        .into_iter()
        .find(|n| is_ns(*n, NS_WP, "posOffset"))
        .and_then(|n| n.text())
        .and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let align = elements(node).into_iter().find(|n| is_ns(*n, NS_WP, "align")).and_then(|n| n.text()).map(|t| t.trim().to_string());
    Some(flow::FloatAxis { from, offset, align })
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

/// A `wps` shape: its fill, its line, and the paragraphs of its text box when it has one.
fn shape_content(
    graphic: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    legacy_tables: bool,
) -> Option<Content> {
    let wsp = graphic.descendants().find(|n| is_ns(*n, NS_WPS, "wsp"))?;
    let sppr = elements(wsp).into_iter().find(|n| is_ns(*n, NS_WPS, "spPr"))?;
    let geometry = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "prstGeom"))?;
    let preset = geometry.attribute("prst");
    let preset = match preset? {
        "rect" => None,
        "line" if !wsp.descendants().any(|n| is_ns(n, NS_WPS, "txbx")) => return line_content(sppr, wsp, styles),
        name => Some(preset_geometry(name, geometry, sppr)?),
    };
    let fill = shape_fill(sppr, wsp, styles)?;
    // Word's text area starts half the outline's width inside the box whether the outline is drawn or not (word-layout-model.md
    // §4.13: `nofill6`, an `a:ln w` of 6 pt with `a:noFill`, places the text as the drawn 6 pt line does; `noln`, no `a:ln`, as
    // none). An `a:ln` without `w` and without a drawn fill is not measured and takes no room, as before.
    let (line, line_width) = match elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "ln")) {
        // Without its own line the shape takes its style's (`wps:style/a:lnRef`, record 470), else none.
        None => style_line(sppr, wsp, styles)?,
        Some(ln) if preset.is_some() => {
            let (line, width) = style_line(sppr, wsp, styles)?;
            (line, ln.attribute("w").and_then(units::parse_int).unwrap_or(width).max(0))
        }
        Some(ln) => {
            let given = ln.attribute("w").and_then(units::parse_int);
            let width = given.unwrap_or(DEFAULT_LINE_WIDTH);
            match elements(ln).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")) {
                Some(solid) => (Some((solid_color(solid)?, width)), width),
                None => (None, given.unwrap_or(0).max(0)),
            }
        }
    };
    let rotation = elements(sppr)
        .into_iter()
        .find(|n| is_ns(*n, NS_A, "xfrm"))
        .and_then(|xfrm| xfrm.attribute("rot"))
        .and_then(units::parse_int)
        .map_or(0, |rot| rot.rem_euclid(21_600_000));
    let body = wsp.descendants().find(|n| is_ns(*n, NS_WPS, "bodyPr"));
    let inset = |name: &str, default: i64| body.and_then(|b| b.attribute(name)).and_then(units::parse_int).unwrap_or(default);
    let insets = [inset("lIns", DEFAULT_INSET_X), inset("tIns", DEFAULT_INSET_Y), inset("rIns", DEFAULT_INSET_X), inset("bIns", DEFAULT_INSET_Y)];
    let autofit = preset.is_none() && body.is_some_and(|b| elements(b).into_iter().any(|n| is_ns(n, NS_A, "spAutoFit")));
    let anchor = match body.and_then(|b| b.attribute("anchor")) {
        Some("ctr") => TextAnchor::Center,
        Some("b") => TextAnchor::Bottom,
        _ => TextAnchor::Top,
    };
    let text = match wsp.descendants().find(|n| is_ns(*n, NS_WPS, "txbx")).and_then(|txbx| txbx.descendants().find(|n| is_w(*n, "txbxContent"))) {
        None => None,
        Some(content) => Some(box_text(content, run_id, tree, rels, styles, read, legacy_tables)?),
    };
    Some(Content::Box(BoxPaint { preset, fill, line, line_width, insets, autofit, anchor, rotation, vml: false, text }))
}

/// The `wps:style` reference `name` (`a:fillRef`, `a:lnRef`) of a shape: its index and its colour through the theme.
fn style_ref(wsp: Node<'_, '_>, name: &str, styles: &StyleTable) -> Option<(usize, Option<String>)> {
    let style = elements(wsp).into_iter().find(|n| is_ns(*n, NS_WPS, "style"))?;
    let reference = elements(style).into_iter().find(|n| is_ns(*n, NS_A, name))?;
    let idx = reference.attribute("idx")?.parse::<usize>().ok()?;
    let colour = elements(reference).into_iter().find_map(|c| crate::diagram::colour(c, &styles.theme)).map(|(hex, _)| hex.to_ascii_uppercase());
    Some((idx, colour))
}

/// A shape's fill: its own `a:solidFill` (an RGB or preset colour; another is not drawn), `none` for `a:noFill` or a fill the
/// product does not draw by its own element, else its style's `a:fillRef` (index 1 and up: the theme colour as a solid fill,
/// record 470), else none.
fn shape_fill(sppr: Node<'_, '_>, wsp: Node<'_, '_>, styles: &StyleTable) -> Option<String> {
    if let Some(solid) = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")) {
        return solid_color(solid);
    }
    let own = elements(sppr).into_iter().any(|n| is_ns(n, NS_A, "noFill") || is_ns(n, NS_A, "gradFill") || is_ns(n, NS_A, "blipFill") || is_ns(n, NS_A, "pattFill"));
    if own {
        return Some("none".to_string());
    }
    match style_ref(wsp, "fillRef", styles) {
        Some((idx, colour)) if idx > 0 => colour,
        _ => Some("none".to_string()),
    }
}

/// A shape's outline from its style's `a:lnRef` (the theme colour, the theme line style's width) where its `a:ln` does not
/// give them, and the width the outline takes from the text area: `(None, 0)` without a style line. `None` when the line's
/// colour is not drawn.
fn style_line(sppr: Node<'_, '_>, wsp: Node<'_, '_>, styles: &StyleTable) -> Option<(Option<(String, i64)>, i64)> {
    let ln = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "ln"));
    if ln.is_some_and(|ln| elements(ln).into_iter().any(|n| is_ns(n, NS_A, "noFill"))) {
        return Some((None, 0));
    }
    let given_width = ln.and_then(|ln| ln.attribute("w")).and_then(units::parse_int);
    let own_colour = ln.and_then(|ln| elements(ln).into_iter().find(|n| is_ns(*n, NS_A, "solidFill")));
    let Some((idx, colour)) = style_ref(wsp, "lnRef", styles).filter(|(idx, _)| *idx > 0) else {
        return match own_colour {
            Some(solid) => {
                let width = given_width.unwrap_or(DEFAULT_LINE_WIDTH);
                Some((Some((solid_color(solid)?, width)), width))
            }
            None => Some((None, 0)),
        };
    };
    let width = given_width.or_else(|| styles.theme.line_width(idx))?;
    let colour = match own_colour {
        Some(solid) => solid_color(solid)?,
        None => colour?,
    };
    Some((Some((colour, width)), width))
}

struct Preset {
    geometry: String,
    adjust: Vec<(String, i64)>,
    flip_h: bool,
    flip_v: bool,
}

impl Preset {
    /// DrawingML presetShapeDefinitions.xml rect, before bodyPr insets (word-shapes-insert.md).
    fn text_rect(&self, bounds: Rect) -> Rect {
        let (w, h) = (bounds.width, bounds.height);
        let adj = |key: &str, default| self.adjust.iter().find(|(k, _)| k == key).map_or(default, |(_, v)| *v);
        let scale = |side, value| designllm_render::mul_div_round(side, value, 100_000);
        let (l, t, r, b) = match self.geometry.as_str() {
            "roundRect" => {
                let d = scale(scale(w.min(h), adj("adj", 16667).clamp(0, 50000)), 29289);
                (d, d, d, d)
            }
            "ellipse" => (scale(w, 14645), scale(h, 14645), scale(w, 14645), scale(h, 14645)),
            "diamond" => (w / 4, h / 4, w / 4, h / 4),
            "triangle" => {
                let x = scale(w / 2, adj("adj", 50000).clamp(0, 100000));
                (x, h / 2, w / 2 - x, 0)
            }
            "rightArrow" | "leftArrow" => {
                let shaft = adj("adj1", 50000).clamp(0, 100000);
                let y = scale(h / 2, 100000 - shaft);
                let x = scale(scale(w.min(h), adj("adj2", 50000)).clamp(0, w), shaft);
                if self.geometry == "leftArrow" { (x, y, 0, y) } else { (0, y, x, y) }
            }
            "star5" => {
                let a = adj("adj", 19098).clamp(0, 50000);
                let cy = scale(h / 2, 110557);
                let dx = scale(scale(scale(w, 105146), a), 95106); // cos 18°
                let dy = scale(2 * cy, a);
                (w / 2 - dx, cy - scale(dy, 80902), w / 2 - dx, h - cy - dy)
            }
            _ => return bounds,
        };
        Rect { x: bounds.x + if self.flip_h { r } else { l }, y: bounds.y + t, width: w - l - r, height: h - t - b }
    }
}

/// A shape of the preset table: its adjust values and flips. `None` for a name the table does
/// not have, and for an open outline (a connector or bracket), whose ends are not measured.
fn preset_geometry(preset: &str, geometry: Node<'_, '_>, sppr: Node<'_, '_>) -> Option<Preset> {
    let adjust = crate::diagram::adjust_values(geometry);
    let at = Rect { x: 0, y: 0, width: 914_400, height: 914_400 };
    let closed = |p: &Primitive| matches!(p, Primitive::Path { path, style, .. } if style.fill == "none" || path.commands.contains(&PathCommand::Close));
    if !matches!(preset, "roundRect" | "ellipse") {
        let paths = designllm_render::preset_shape("", at, preset, &adjust, &Style { fill: "#000000".into(), ..Style::default() })?;
        let filled = paths.iter().any(|p| matches!(p, Primitive::Path { style, .. } if style.fill != "none"));
        if !filled || !paths.iter().all(closed) {
            return None;
        }
    }
    let xfrm = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "xfrm"));
    let flip = |name: &str| xfrm.and_then(|x| x.attribute(name)).is_some_and(|v| v == "1" || v == "true");
    Some(Preset { geometry: preset.to_string(), adjust, flip_h: flip("flipH"), flip_v: flip("flipV") })
}

/// The primitives of a preset shape in `bounds`.
fn paint_preset(geometry: &str, adjust: &[(String, i64)], style: &Style, bounds: Rect, run_id: &Id) -> Vec<Primitive> {
    if geometry == "ellipse" {
        return vec![Primitive::Shape { node_id: run_id.clone(), bounds, shape: "ellipse".into(), style: style.clone() }];
    }
    if geometry == "roundRect" {
        // The renderer draws a rounded rectangle itself: its corners are `adj` (16667 of 100000 without one) of the shorter side.
        let adj = adjust.iter().find(|(name, _)| name == "adj").map_or(16_667, |(_, value)| (*value).clamp(0, 50_000));
        let radius = bounds.width.min(bounds.height).saturating_mul(adj) / 100_000;
        return vec![Primitive::Shape { node_id: run_id.clone(), bounds, shape: "round_rect".into(), style: Style { corner_radius: Some(radius), ..style.clone() } }];
    }
    designllm_render::preset_shape(run_id, bounds, geometry, adjust, style).unwrap_or_default()
}

/// A line shape (`prst="line"`): its outline (its own or its style's), its arrowhead and its flips. `None` for a line the
/// product does not draw: no outline, or an arrowhead at its start.
fn line_content(sppr: Node<'_, '_>, wsp: Node<'_, '_>, styles: &StyleTable) -> Option<Content> {
    let (line, _) = style_line(sppr, wsp, styles)?;
    let ln = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "ln"));
    let end = |name: &str| ln.and_then(|ln| elements(ln).into_iter().find(|n| is_ns(*n, NS_A, name))).and_then(|end| end.attribute("type")).is_some_and(|t| t != "none");
    if end("headEnd") {
        return None;
    }
    let xfrm = elements(sppr).into_iter().find(|n| is_ns(*n, NS_A, "xfrm"));
    let flip = |name: &str| xfrm.and_then(|x| x.attribute(name)).is_some_and(|v| v == "1" || v == "true");
    Some(Content::Line { line: line?, arrow: end("tailEnd"), flip_h: flip("flipH"), flip_v: flip("flipV") })
}

/// The paragraphs of a text box: the source of its `w:txbxContent` is parsed as a part of its own.
fn box_text(
    content: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    legacy_tables: bool,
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
    let mut labeler = header_footer::label_part(&mut blocks, &format!("{run_id}#text"));
    // The paragraphs of the box's own text are named by their place (`text_box_edit::paragraph_id`), so an edit of the box's
    // text names them before and after it (record 434).
    let mut place = 0;
    for block in &mut blocks {
        if let FlowBlock::Paragraph(paragraph) = block {
            let named = crate::text_box_edit::paragraph_id(run_id, place);
            for value in labeler.renamed.values_mut().filter(|value| **value == paragraph.id) {
                *value = named.clone();
            }
            paragraph.id = named;
            place += 1;
        }
    }
    let left_indents = labeler.rename(&parsed.left_indents);
    let table_rows = labeler.rename(&parsed.table_rows);
    let table_insets = crate::table_rows::insets(&labeler.rename(&parsed.table_frames), legacy_tables);
    let mark_styles = labeler.rename(&parsed.mark_styles);
    let list_markers = labeler.rename(&parsed.list_markers);
    let list_layouts = labeler.rename(&parsed.list_layouts);
    let tab_sets = labeler.rename(&parsed.tab_sets);
    Some(BoxText { blocks, left_indents, table_rows, table_insets, mark_styles, list_markers, list_layouts, tab_sets, default_tab_stop: None, justify_squeeze: false, grid: BoxGrid::default(), word_breaks: labeler.rename_breaks(&parsed.breaks) })
}

/// What a run places on the page: the `wp:anchor` of a DrawingML object, or a VML text box ([`vml_text_box`]).
#[derive(Clone, Copy)]
pub(crate) enum Placed<'a, 'input> {
    Anchor(Node<'a, 'input>),
    Vml(Node<'a, 'input>),
    /// A VML picture ([`vml_picture`]) or WordArt text ([`vml_word_art`]) placed with `position:absolute`.
    VmlPicture(Node<'a, 'input>),
}

/// The floating object under `node` (a run) as Word reads it: the first `wp:anchor` or VML text box in document order, where
/// an `mc:AlternateContent` shows only the branch [`chosen_branch`] picks.
pub(crate) fn placed_object<'a, 'input>(node: Node<'a, 'input>) -> Option<Placed<'a, 'input>> {
    elements(node).into_iter().find_map(|child| {
        if is_ns(child, NS_MC, "AlternateContent") {
            chosen_branch(child).and_then(placed_object)
        } else if is_ns(child, NS_WP, "anchor") {
            Some(Placed::Anchor(child))
        } else if is_w(child, "pict") || is_w(child, "object") {
            vml_text_box(child)
                .map(Placed::Vml)
                .or_else(|| vml_picture(child).filter(|shape| vml_absolute(*shape)).map(Placed::VmlPicture))
                .or_else(|| vml_word_art(child).map(Placed::VmlPicture))
        } else {
            placed_object(child)
        }
    })
}

/// The branch of an `mc:AlternateContent` Word reads (word-layout-model.md §4.13): the first `mc:Choice` whose `Requires`
/// prefixes all name [`CHOICE_NAMESPACES`] (`vml8/mc/choice`, `wps`), else the `mc:Fallback` (`vml8/mc/fallback`, `zz`).
pub(crate) fn chosen_branch<'a, 'input>(alternate: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let branches = elements(alternate);
    let known = |choice: Node<'_, '_>| {
        let prefixes: Vec<&str> = choice.attribute("Requires").unwrap_or_default().split_whitespace().collect();
        !prefixes.is_empty() && prefixes.iter().all(|prefix| choice.lookup_namespace_uri(Some(prefix)).is_some_and(|uri| CHOICE_NAMESPACES.contains(&uri)))
    };
    branches
        .iter()
        .copied()
        .find(|n| is_ns(*n, NS_MC, "Choice") && known(*n))
        .or_else(|| branches.iter().copied().find(|n| is_ns(*n, NS_MC, "Fallback")))
}

/// The VML text box of a `w:pict`: its first shape when that is a rectangle (`v:rect`, or a `v:shape` of type `#_x0000_t202`, the
/// text box, or `#_x0000_t1` without a `path` of its own) holding a `v:textbox`, placed with `position:absolute`. Other VML
/// (lines, ovals, round rectangles, groups, pictures, shapes without text, shapes in the line) is not drawn, as before.
pub(crate) fn vml_text_box<'a, 'input>(pict: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let shape = elements(pict).into_iter().find(|n| n.tag_name().namespace() == Some(NS_V) && n.tag_name().name() != "shapetype")?;
    let shape_type = shape.attribute("type").map(|t| t.trim().trim_start_matches('#'));
    let rectangle = is_ns(shape, NS_V, "rect") || (is_ns(shape, NS_V, "shape") && shape.attribute("path").is_none() && matches!(shape_type, Some("_x0000_t202" | "_x0000_t1")));
    let absolute = vml_style(shape.attribute("style").unwrap_or_default()).get("position").is_some_and(|p| p.eq_ignore_ascii_case("absolute"));
    let text = elements(shape).into_iter().any(|n| is_ns(n, NS_V, "textbox"));
    (rectangle && absolute && text).then_some(shape)
}

/// The VML picture under `node` (a run, a `w:pict` or a `w:object`): its first `v:shape` or `v:rect` with a `v:imagedata`, outside
/// a `v:group` (word-layout-model.md §4.22).
pub(crate) fn vml_picture<'a, 'input>(node: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    node.descendants().find(|n| {
        n.tag_name().namespace() == Some(NS_V)
            && matches!(n.tag_name().name(), "shape" | "rect")
            && elements(*n).into_iter().any(|c| is_ns(c, NS_V, "imagedata"))
            && !n.ancestors().skip(1).any(|a| is_ns(a, NS_V, "group"))
    })
}

/// The VML WordArt shape of a `w:pict` (Word's text watermark, a `v:shape` of type `#_x0000_t136`): its first shape, placed with
/// `position:absolute`, holding a `v:textpath` with a `string` (word-layout-model.md §4.31).
pub(crate) fn vml_word_art<'a, 'input>(pict: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let shape = elements(pict).into_iter().find(|n| n.tag_name().namespace() == Some(NS_V) && n.tag_name().name() != "shapetype")?;
    (vml_absolute(shape) && word_art(shape).is_some()).then_some(shape)
}

/// The text of a VML WordArt shape and how Word draws it (word-layout-model.md §4.31, `watermark_cases.py`).
#[derive(Clone, Debug)]
pub(crate) struct WordArt {
    text: String,
    /// `#RRGGBB` of `fillcolor` (white when missing), or None when the shape is not filled.
    fill: Option<String>,
    /// `v:fill opacity`, thousandths.
    opacity_milli: Option<u32>,
    /// `rotation` in the shape's style: degrees clockwise about the shape's centre.
    rotation: f64,
    /// `v:textpath trim="t"`: the ink of the string, not its line, fills the shape.
    trim: bool,
}

/// The WordArt of a VML shape: its `v:textpath`'s `string`, fill and turn. None when the shape has no text path with text.
fn word_art(shape: Node<'_, '_>) -> Option<WordArt> {
    let path = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "textpath"))?;
    let text = path.attribute("string").filter(|t| !t.trim().is_empty())?.to_string();
    let fill_node = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "fill"));
    // A `v:fill` attribute, else the shape's own.
    let attribute = |child: Option<Node<'_, '_>>, of_child: &str, of_shape: &str| child.and_then(|c| c.attribute(of_child)).or(shape.attribute(of_shape)).map(str::to_string);
    let filled = attribute(fill_node, "on", "filled").map_or(Some(true), |v| vml_bool(&v)).unwrap_or(true);
    let fill = filled.then(|| attribute(fill_node, "color", "fillcolor").and_then(|c| vml_color(&c)).unwrap_or_else(|| "#FFFFFF".into()));
    let opacity_milli = fill_node.and_then(|f| f.attribute("opacity")).and_then(vml_fraction).map(|o| (o.clamp(0.0, 1.0) * 1000.0).round() as u32);
    let rotation = vml_style(shape.attribute("style").unwrap_or_default()).get("rotation").and_then(|r| vml_fraction(r)).unwrap_or(0.0);
    let trim = path.attribute("trim").and_then(vml_bool).unwrap_or(false);
    Some(WordArt { text, fill, opacity_milli, rotation, trim })
}

/// A VML number: plain (`.5`, `315`) or in 65536ths (`32768f`).
fn vml_fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    match value.strip_suffix('f') {
        Some(units) => units.trim().parse::<f64>().ok().map(|u| u / 65536.0),
        None => value.parse::<f64>().ok(),
    }
}

/// The WordArt `art` of the run `node_id` drawn in the shape box `rect` (EMU, before the turn) as one filled path of glyph outlines,
/// as Word 16 draws it (word-layout-model.md §4.31 G1-G5): in Arial whatever the text path's family (F1-F6), at the box's height,
/// the advance run stretched to the box's width, the baseline the box's bottom less Arial's descent; with `trim` the ink of the string
/// fills the box; turned clockwise about the box's centre. None when the renderer gives no outlines.
pub(crate) fn word_art_path(art: &WordArt, node_id: &str, rect: Rect, renderer: &dyn RenderProvider) -> Option<Primitive> {
    let fill = art.fill.clone()?;
    let style = Style { font_family: "Arial".into(), font_size: rect.height.max(1), ..Style::default() };
    let shaped = renderer.shape_text(&art.text, &style).ok()?;
    let commands = renderer.glyph_outlines(&shaped, &style)?;
    let points = || {
        commands.iter().flat_map(|c| match *c {
            PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => vec![(x, y)],
            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => vec![(x1, y1), (x2, y2), (x, y)],
            PathCommand::Close => Vec::new(),
        })
    };
    let (min_x, max_x) = points().fold((i64::MAX, i64::MIN), |(a, b), (x, _)| (a.min(x), b.max(x)));
    let (min_y, max_y) = points().fold((i64::MAX, i64::MIN), |(a, b), (_, y)| (a.min(y), b.max(y)));
    if min_x >= max_x || min_y >= max_y || shaped.size.width <= 0 {
        return None;
    }
    let (left, top, width, height) = (rect.x as f64, rect.y as f64, rect.width as f64, rect.height as f64);
    let descent = if shaped.win_descent > 0 { shaped.win_descent } else { shaped.descent } as f64;
    let place = |x: i64, y: i64| -> (f64, f64) {
        if art.trim {
            (left + (x - min_x) as f64 * width / (max_x - min_x) as f64, top + (y - min_y) as f64 * height / (max_y - min_y) as f64)
        } else {
            (left + x as f64 * width / shaped.size.width as f64, top + height - descent + y as f64)
        }
    };
    let (sin, cos) = art.rotation.to_radians().sin_cos();
    let (cx, cy) = (left + width / 2.0, top + height / 2.0);
    let turn = |x: i64, y: i64| -> (i64, i64) {
        let (px, py) = place(x, y);
        let (dx, dy) = (px - cx, py - cy);
        ((cx + dx * cos - dy * sin).round() as i64, (cy + dx * sin + dy * cos).round() as i64)
    };
    let commands: Vec<PathCommand> = commands
        .iter()
        .map(|c| match *c {
            PathCommand::MoveTo { x, y } => {
                let (x, y) = turn(x, y);
                PathCommand::MoveTo { x, y }
            }
            PathCommand::LineTo { x, y } => {
                let (x, y) = turn(x, y);
                PathCommand::LineTo { x, y }
            }
            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => {
                let ((x1, y1), (x2, y2), (x, y)) = (turn(x1, y1), turn(x2, y2), turn(x, y));
                PathCommand::CubicTo { x1, y1, x2, y2, x, y }
            }
            PathCommand::Close => PathCommand::Close,
        })
        .collect();
    let mut bounds: Option<(i64, i64, i64, i64)> = None;
    for c in &commands {
        let points = match *c {
            PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => vec![(x, y)],
            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => vec![(x1, y1), (x2, y2), (x, y)],
            PathCommand::Close => Vec::new(),
        };
        for (x, y) in points {
            bounds = Some(bounds.map_or((x, y, x, y), |(a, b, c, d)| (a.min(x), b.min(y), c.max(x), d.max(y))));
        }
    }
    let (x0, y0, x1, y1) = bounds?;
    let bounds = Rect { x: x0, y: y0, width: (x1 - x0).max(1), height: (y1 - y0).max(1) };
    let paint = Style { fill, stroke: "none".into(), stroke_width: 0, opacity_milli: art.opacity_milli, ..Style::default() };
    Some(Primitive::Path { node_id: node_id.to_string(), bounds, path: PathSpec { view_box: bounds, fill_rule: Default::default(), commands }, style: paint })
}

/// Whether a VML shape is placed on the page (`position:absolute`) rather than in its line.
pub(crate) fn vml_absolute(shape: Node<'_, '_>) -> bool {
    vml_style(shape.attribute("style").unwrap_or_default()).get("position").is_some_and(|p| p.eq_ignore_ascii_case("absolute"))
}

/// The image of a VML picture (`v:imagedata r:id`, or `o:relid`) read through `rels`.
pub(crate) fn vml_image(shape: Node<'_, '_>, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<AssetRef> {
    let data = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "imagedata"))?;
    let id = data.attribute((NS_R, "id")).or_else(|| data.attribute((NS_O, "relid")))?;
    let part = rels.get(id)?;
    let bytes = read(part)?;
    Some(AssetRef { sha256: designllm_contracts::sha256(&bytes), mime: parse::mime_for(part).to_string(), bytes: bytes.len() as u64 })
}

/// The width and height of a VML shape from its `style` (EMU).
fn vml_size(shape: Node<'_, '_>) -> Option<(i64, i64)> {
    let style = vml_style(shape.attribute("style").unwrap_or_default());
    let width = vml_length(style.get("width")?)?;
    let height = vml_length(style.get("height")?)?;
    (width > 0 && height > 0).then_some((width, height))
}

/// An inline VML picture (not `position:absolute`) under `node`: its width and height from its style and its image, as
/// `parse::inline_picture_of` gives a DrawingML one (word-layout-model.md §4.22 `inl_body`, `inl_hdr`).
pub(crate) fn vml_inline_picture(node: Node<'_, '_>, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<(i64, i64, AssetRef)> {
    let shape = vml_picture(node).filter(|shape| !vml_absolute(*shape))?;
    let (width, height) = vml_size(shape)?;
    Some((width, height, vml_image(shape, rels, read)?))
}

/// Word's picture watermark washout (`v:imagedata gain="19661f" blacklevel="22938f"`) drawn as an opacity over the page: Word
/// draws a red picture (255, 0, 0) as (255, 205, 205), 0.196 of its colour over white (word-layout-model.md §4.22 `pic_wm`, one
/// colour measured). Other gains and black levels are drawn as they are.
fn vml_picture_style(shape: Node<'_, '_>) -> Option<Style> {
    let data = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "imagedata"))?;
    (data.attribute("gain") == Some("19661f") && data.attribute("blacklevel") == Some("22938f")).then(|| Style { opacity_milli: Some(196), ..Style::default() })
}

/// One axis of a VML shape placed with `position:absolute`: `mso-position-horizontal-relative` (or `-vertical-relative`) as the
/// frame, `text` (the default) being the column across and the paragraph down; `mso-position-horizontal` (`-vertical`) as the
/// alignment in it, else `margin-left` (`margin-top`) and `left` (`top`) as the offset (word-layout-model.md §4.22 V2).
fn vml_axis(style: &BTreeMap<String, String>, horizontal: bool) -> Option<flow::FloatAxis> {
    let (relative, position, margin, plain) =
        if horizontal { ("mso-position-horizontal-relative", "mso-position-horizontal", "margin-left", "left") } else { ("mso-position-vertical-relative", "mso-position-vertical", "margin-top", "top") };
    let from = match style.get(relative).map(|v| v.to_ascii_lowercase()).as_deref() {
        None | Some("text") => if horizontal { "column" } else { "paragraph" },
        Some("page") => "page",
        Some("margin") => "margin",
        Some("char") => "character",
        Some("line") => "line",
        Some("left-margin-area") => "leftMargin",
        Some("right-margin-area") => "rightMargin",
        Some("top-margin-area") => "topMargin",
        Some("bottom-margin-area") => "bottomMargin",
        Some(_) => return None,
    };
    let align = match style.get(position).map(|v| v.to_ascii_lowercase()) {
        None => None,
        Some(a) if a == "absolute" => None,
        Some(a) if ["left", "center", "right", "inside", "outside", "top", "bottom"].contains(&a.as_str()) => Some(a),
        Some(_) => return None,
    };
    let length = |key: &str| style.get(key).map_or(Some(0), |v| vml_length(v));
    let offset = if align.is_some() { 0 } else { length(margin)? + length(plain)? };
    Some(flow::FloatAxis { from: from.to_string(), offset, align })
}

/// The size, place, distances from text and wrap of a VML shape placed with `position:absolute`, and whether it is behind the text
/// (a negative `z-index`). `w10:wrap type="square"` (`tight`, `through`: their box) and `topAndBottom` wrap text around it;
/// without `w10:wrap` text does not wrap (§4.22 V3). The distances are `mso-wrap-distance-*`, by default 9 pt across and 0 down.
fn vml_wrap(shape: Node<'_, '_>, run_id: &Id) -> Option<(flow::FloatWrap, bool)> {
    let style = vml_style(shape.attribute("style").unwrap_or_default());
    let (width, height) = vml_size(shape)?;
    let horizontal = vml_axis(&style, true)?;
    let vertical = vml_axis(&style, false)?;
    let distance = |key: &str, default: i64| style.get(key).and_then(|v| vml_length(v)).unwrap_or(default);
    let side = 9 * designllm_contracts::EMU_PER_PT;
    let dist = [distance("mso-wrap-distance-left", side), distance("mso-wrap-distance-top", 0), distance("mso-wrap-distance-right", side), distance("mso-wrap-distance-bottom", 0)];
    let wrap = elements(shape).into_iter().find(|n| is_ns(*n, NS_W10, "wrap"));
    let sides = match wrap.and_then(|w| w.attribute("side")) {
        Some("left") => flow::WrapSides::Left,
        Some("right") => flow::WrapSides::Right,
        Some("largest") => flow::WrapSides::Largest,
        _ => flow::WrapSides::Both,
    };
    let mode = match wrap.and_then(|w| w.attribute("type")) {
        Some("square" | "tight" | "through") => flow::WrapMode::Square(sides),
        Some("topAndBottom") => flow::WrapMode::TopAndBottom,
        _ => flow::WrapMode::NoWrap,
    };
    let behind = style.get("z-index").and_then(|z| z.parse::<i64>().ok()).is_some_and(|z| z < 0);
    Some((flow::FloatWrap { run: run_id.clone(), width, height, horizontal, vertical, dist, mode, outline: Vec::new() }, behind))
}

/// A VML picture placed with `position:absolute` as a floating picture (§4.22).
fn vml_floating_picture(shape: Node<'_, '_>, run_id: &Id, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<Floating> {
    let (wrap, behind) = vml_wrap(shape, run_id)?;
    let wraps = wrap.mode != flow::WrapMode::NoWrap;
    Some(Floating { wrap, behind, wraps, in_body: false, content: Content::Picture(vml_image(shape, rels, read)?, vml_picture_style(shape)), effect: [0; 4] })
}

/// The declarations of a VML `style` attribute by their lower-case names.
fn vml_style(style: &str) -> BTreeMap<String, String> {
    style.split(';').filter_map(|d| d.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect()
}

/// A VML length in EMU: a number of pt, in, cm or mm, or a bare 0. Other units and bare numbers are not read.
fn vml_length(value: &str) -> Option<i64> {
    let value = value.trim();
    let units = [("pt", designllm_contracts::EMU_PER_PT as f64), ("in", 914_400.0), ("cm", 360_000.0), ("mm", 36_000.0)];
    let (number, per) = match units.iter().find_map(|(unit, per)| value.strip_suffix(unit).map(|n| (n, *per))) {
        Some(found) => found,
        None => (value, 0.0),
    };
    let n: f64 = number.trim().parse().ok()?;
    if !n.is_finite() || (per == 0.0 && n != 0.0) {
        return None;
    }
    Some((n * per).round() as i64)
}

/// A VML boolean: `t`, `true`, `on`, `1` or `f`, `false`, `off`, `0`.
fn vml_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "t" | "true" | "on" | "1" => Some(true),
        "f" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// `#RRGGBB` of a VML colour: `#rrggbb`, `#rgb` or one of the 16 VML colour names, optionally followed by Word's palette index
/// (`red [3213]`). The measured outline is `red` (word-layout-model.md §4.13, FF0000).
fn vml_color(value: &str) -> Option<String> {
    let token = value.split_whitespace().next()?.to_ascii_lowercase();
    let hex = |digits: &str| (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", digits.to_ascii_uppercase()));
    if let Some(digits) = token.strip_prefix('#') {
        return match digits.len() {
            3 => hex(&digits.chars().flat_map(|c| [c, c]).collect::<String>()),
            _ => hex(digits),
        };
    }
    let named = match token.as_str() {
        "black" => "000000",
        "silver" => "C0C0C0",
        "gray" => "808080",
        "white" => "FFFFFF",
        "maroon" => "800000",
        "red" => "FF0000",
        "purple" => "800080",
        "fuchsia" => "FF00FF",
        "green" => "008000",
        "lime" => "00FF00",
        "olive" => "808000",
        "yellow" => "FFFF00",
        "navy" => "000080",
        "blue" => "0000FF",
        "teal" => "008080",
        "aqua" => "00FFFF",
        _ => return None,
    };
    Some(format!("#{named}"))
}

/// The insets of a `v:textbox` (`inset="l,t,r,b"`, an empty or missing value takes VML's default 0.1 in across, 0.05 in down).
fn vml_insets(inset: Option<&str>) -> Option<[i64; 4]> {
    let mut out = [DEFAULT_INSET_X, DEFAULT_INSET_Y, DEFAULT_INSET_X, DEFAULT_INSET_Y];
    let Some(inset) = inset else { return Some(out) };
    let parts: Vec<&str> = inset.split(',').map(str::trim).collect();
    if parts.len() > 4 {
        return None;
    }
    for (slot, part) in out.iter_mut().zip(parts) {
        if !part.is_empty() {
            *slot = vml_length(part)?;
        }
    }
    Some(out)
}

/// A VML `rotation` (degrees, or 65536ths of a degree with `fd`) in 60000ths of a degree, as `a:xfrm rot`.
fn vml_rotation(value: &str) -> Option<i64> {
    let value = value.trim();
    let degrees = match value.strip_suffix("fd") {
        Some(fixed) => fixed.trim().parse::<f64>().ok()? / 65_536.0,
        None => value.parse::<f64>().ok()?,
    };
    degrees.is_finite().then(|| ((degrees * 60_000.0).round() as i64).rem_euclid(21_600_000))
}

/// A VML text box ([`vml_text_box`]) as the box of a `wps` text box of the same size (word-layout-model.md §4.13 VML8, record
/// 216): the outline (`stroked`, `strokeweight` default 0.75 pt, `strokecolor`, or `v:stroke`) takes half its width as `a:ln`
/// does and none when `stroked="f"`; the `v:textbox` `inset` (default 0.1 in, 0.05 in), `mso-fit-shape-to-text` and
/// `v-text-anchor` are `wps:bodyPr`'s; `rotation` is drawn unturned and reported. Only the measured placement is read:
/// `margin-left`, `margin-top`, `width` and `height` relative to the page, without a wrap (`w10:wrap`). Anything else is reported
/// and the box is not drawn.
fn vml_object(
    shape: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    legacy_tables: bool,
) -> Result<Floating, String> {
    let bad = |what: &str| format!("VML text box kept in the package and not drawn: {what} is not read (word-layout-model.md §4.13 measures a box placed on the page)");
    let style = vml_style(shape.attribute("style").unwrap_or_default());
    let get = |key: &str| style.get(key).map(String::as_str);
    for key in ["mso-position-horizontal-relative", "mso-position-vertical-relative"] {
        let value = get(key).unwrap_or("text");
        if !value.eq_ignore_ascii_case("page") {
            return Err(bad(&format!("{key}:{value}")));
        }
    }
    for key in ["mso-position-horizontal", "mso-position-vertical"] {
        if let Some(value) = get(key).filter(|v| !v.eq_ignore_ascii_case("absolute")) {
            return Err(bad(&format!("{key}:{value}")));
        }
    }
    for key in ["mso-width-percent", "mso-height-percent"] {
        if let Some(value) = get(key).filter(|v| v.parse::<f64>().ok() != Some(0.0)) {
            return Err(bad(&format!("{key}:{value}")));
        }
    }
    for key in ["left", "top"] {
        if let Some(value) = get(key).filter(|v| vml_length(v) != Some(0)) {
            return Err(bad(&format!("{key}:{value}")));
        }
    }
    let length = |key: &str, default: Option<i64>| match get(key) {
        None => default.ok_or_else(|| bad(&format!("a box without {key}"))),
        Some(value) => vml_length(value).ok_or_else(|| bad(&format!("{key}:{value}"))),
    };
    let (x, y, width, height) = (length("margin-left", Some(0))?, length("margin-top", Some(0))?, length("width", None)?, length("height", None)?);
    if width <= 0 || height <= 0 {
        return Err(bad("a box without area"));
    }
    if let Some(wrap) = elements(shape).into_iter().find(|n| is_ns(*n, NS_W10, "wrap")) {
        let kind = wrap.attribute("type").unwrap_or_default();
        if kind != "none" {
            return Err(bad(&format!("the text wrap w10:wrap type=\"{kind}\"")));
        }
    }
    let rotation = get("rotation").map_or(Some(0), vml_rotation).ok_or_else(|| bad("rotation"))?;
    let behind = get("z-index").and_then(|z| z.parse::<i64>().ok()).is_some_and(|z| z < 0);
    // The outline: its own attributes, or those of its `v:stroke`.
    let stroke = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "stroke"));
    let attribute = |child: Option<Node<'_, '_>>, of_child: &str, of_shape: &str| child.and_then(|c| c.attribute(of_child)).or(shape.attribute(of_shape)).map(str::to_string);
    let stroked = attribute(stroke, "on", "stroked").map_or(Some(true), |v| vml_bool(&v)).ok_or_else(|| bad("stroked"))?;
    let (line, line_width) = if stroked {
        let weight = attribute(stroke, "weight", "strokeweight").unwrap_or_else(|| ".75pt".into());
        let width = vml_length(&weight).ok_or_else(|| bad(&format!("strokeweight {weight}")))?;
        let color = attribute(stroke, "color", "strokecolor").unwrap_or_else(|| "black".into());
        (Some((vml_color(&color).ok_or_else(|| bad(&format!("strokecolor {color}")))?, width)), width)
    } else {
        // `stroked="f"` takes no room (`vml8/nostroke`, unlike a wps outline without fill).
        (None, 0)
    };
    let fill_node = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "fill"));
    let filled = attribute(fill_node, "on", "filled").map_or(Some(true), |v| vml_bool(&v)).ok_or_else(|| bad("filled"))?;
    let fill = if filled {
        if let Some(kind) = fill_node.and_then(|f| f.attribute("type")).filter(|t| !t.eq_ignore_ascii_case("solid")) {
            return Err(bad(&format!("a fill of type {kind}")));
        }
        if let Some(opacity) = fill_node.and_then(|f| f.attribute("opacity")).filter(|o| o.trim().parse::<f64>().ok() != Some(1.0)) {
            return Err(bad(&format!("a fill of opacity {opacity}")));
        }
        let color = attribute(fill_node, "color", "fillcolor").unwrap_or_else(|| "white".into());
        vml_color(&color).ok_or_else(|| bad(&format!("fillcolor {color}")))?
    } else {
        "none".to_string()
    };
    let textbox = elements(shape).into_iter().find(|n| is_ns(*n, NS_V, "textbox")).ok_or_else(|| bad("a shape without v:textbox"))?;
    let insets = vml_insets(textbox.attribute("inset")).ok_or_else(|| bad(&format!("inset {}", textbox.attribute("inset").unwrap_or_default())))?;
    let box_style = vml_style(textbox.attribute("style").unwrap_or_default());
    if let Some(flow) = box_style.get("layout-flow").filter(|f| !f.eq_ignore_ascii_case("horizontal")) {
        return Err(bad(&format!("layout-flow:{flow}")));
    }
    let fits = |declarations: &BTreeMap<String, String>| declarations.get("mso-fit-shape-to-text").and_then(|v| vml_bool(v)) == Some(true);
    let autofit = fits(&box_style) || fits(&style);
    let anchor = match get("v-text-anchor").map(str::to_ascii_lowercase) {
        Some(a) if a.starts_with("middle") => TextAnchor::Center,
        Some(a) if a.starts_with("bottom") => TextAnchor::Bottom,
        _ => TextAnchor::Top,
    };
    let content = textbox.descendants().find(|n| is_w(*n, "txbxContent")).ok_or_else(|| bad("a v:textbox without w:txbxContent"))?;
    let text = box_text(content, run_id, tree, rels, styles, read, legacy_tables).ok_or_else(|| bad("its text"))?;
    let axis = |offset: i64| flow::FloatAxis { from: "page".into(), offset, align: None };
    let wrap = flow::FloatWrap { run: run_id.clone(), width, height, horizontal: axis(x), vertical: axis(y), dist: [0; 4], mode: flow::WrapMode::NoWrap, outline: Vec::new() };
    let content = Content::Box(BoxPaint { preset: None, fill, line, line_width, insets, autofit, anchor, rotation, vml: true, text: Some(text) });
    Ok(Floating { wrap, behind, wraps: false, in_body: false, content, effect: [0; 4] })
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

/// The clip of a text box's text (word-table-stories.md §3.6): across, inside the outline (the side insets are in it); down,
/// inside the outline and the top and bottom insets. `half` is half the outline's width (EMU).
fn box_clip(bounds: Rect, half: i64, insets: [i64; 4]) -> Rect {
    let top = half + insets[1];
    Rect { x: bounds.x + half, y: bounds.y + top, width: (bounds.width - 2 * half).max(0), height: (bounds.height - top - half - insets[3]).max(0) }
}

/// The text of a text box laid out on a page of its own, in the box's coordinates (the box's top left corner is 0, 0).
struct BoxPage {
    /// The page, `None` when the layout gives none.
    page: Option<RenderPage>,
    diagnostics: Vec<Diagnostic>,
    /// The end of the text below the box's top: the last line box, then the space after the last paragraph (EMU). `None`
    /// without lines.
    end: Option<i64>,
}

/// The paragraphs of the own text of a text box (`w:txbxContent` `content` of run `run_id`), named as the drawing names them
/// ([`box_text`]), for the window's list of boxes whose text is edited (`text_box_edit::listing`, record 434).
pub(crate) fn box_paragraphs(
    content: Node<'_, '_>,
    run_id: &Id,
    tree: &tree::Tree<'_>,
    rels: &BTreeMap<String, String>,
    styles: &StyleTable,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    legacy_tables: bool,
) -> Option<Vec<designllm_contracts::Paragraph>> {
    let text = box_text(content, run_id, tree, rels, styles, read, legacy_tables)?;
    Some(text.blocks.into_iter().filter_map(|block| if let FlowBlock::Paragraph(p) = block { Some(p) } else { None }).collect())
}

/// Lays the paragraphs of a text box `width` wide out inside half its outline (`half`) and its insets. Its text runs down
/// without a page break.
fn lay_out_box_text(text: BoxText, width: i64, insets: [i64; 4], half: i64, run_id: &Id, document: &FlowDocument, context: &EngineContext<'_>) -> DltResult<BoxPage> {
    let frame = PageSetup {
        size: Size { width, height: UNBROKEN_HEIGHT },
        margin_left: insets[0] + half,
        margin_top: insets[1] + half,
        margin_right: insets[2] + half,
        margin_bottom: 0,
        ..Default::default()
    };
    // The space after the last paragraph ends the text (8th measurement: `tbx8/fit/shrink_after12`, 12 pt in an autofit box).
    let last_space_after = match text.blocks.last() {
        Some(FlowBlock::Paragraph(p)) => p.format.space_after,
        _ => 0,
    };
    let mut blocks = text.blocks;
    crate::pitch::derive_blocks(&mut blocks, context.renderer, &text.mark_styles)?;
    let laid_out = FlowDocument {
        sections: vec![Section { id: format!("{run_id}#box"), setup: frame, blocks }],
        styles: document.styles.clone(),
    };
    // The box's tables follow the body's row rules (docs/office/word-table-stories.md §3.6), and its list paragraphs show their
    // markers as the body's do (word-layout-model.md §4.11 `lst/textbox`).
    let options = flow::LayoutOptions {
        model: flow::LayoutModel::Word,
        left_indents: Some(&text.left_indents),
        table_rows: Some(&text.table_rows),
        table_insets: Some(&text.table_insets),
        mark_styles: Some(&text.mark_styles),
        list_markers: Some(&text.list_markers),
        list_layouts: Some(&text.list_layouts),
        tab_sets: Some(&text.tab_sets),
        default_tab_stop: text.default_tab_stop,
        justify_squeeze: text.justify_squeeze,
        distributed: Some(&text.word_breaks.distributed),
        ..Default::default()
    };
    // The anchor section's document grid (word-snapchars-model.md §8.1, `third/textbox`): the line grid, and the cells of a
    // snap-to-characters grid fitting the text's width.
    let grid = &text.grid;
    let line_grid = grid.pitch.map_or_else(BTreeMap::new, |pitch| {
        crate::grid::line_grid_paragraphs(&laid_out, &[crate::grid::SectionGrid { line_pitch: Some(pitch), char_space: None, snap_chars: None }], grid.in_tables, &grid.snapping)
    });
    let mut char_cells = BTreeMap::new();
    if let Some(base) = grid.cell {
        flow::tree::for_each_paragraph(&laid_out, |p| {
            char_cells.insert(p.id.clone(), flow::CharCells { base, fit: grid.fit, loose: Default::default() });
        });
    }
    let options = flow::LayoutOptions { line_grid: Some(&line_grid), char_cells: Some(&char_cells), word_breaks: Some(&text.word_breaks.paragraphs), east_asian_langs: Some(&text.word_breaks.langs), ..options };
    let text_scene = flow::layout_flow_with_options(&laid_out, &[], options, context)?;
    let page = text_scene.pages.into_iter().next();
    let end = page.as_ref().and_then(|page| header_footer::line_box_extent(&page.source_map)).map(|(_, end)| end + last_space_after);
    Ok(BoxPage { page, diagnostics: text_scene.diagnostics, end })
}

/// How far a text box's text moves down from the top of its clip (EMU): by its anchor (`wps:bodyPr anchor`), when the text,
/// from the top inset to its `end`, is lower than the clip `clip_height`; a taller text stays at the top (word-layout-model.md
/// §4.13: `anchor_b/small`, the last line box ends on the clip's bottom; `anchor_ctr/small`, half the room above; both `over`
/// cases at the top). `top` is where the text starts below the box's top (half the outline and the top inset).
fn anchor_offset(anchor: TextAnchor, top: i64, end: Option<i64>, clip_height: i64) -> i64 {
    let Some(end) = end else { return 0 };
    let room = clip_height - (end - top);
    match anchor {
        _ if room <= 0 => 0,
        TextAnchor::Top => 0,
        TextAnchor::Center => room / 2,
        TextAnchor::Bottom => room,
    }
}

/// The height of a box that takes the height of its text (`a:spAutoFit`): the text's end, the bottom inset and half the outline
/// (word-layout-model.md §4.13: it grows and shrinks; `fit/shrink` 349.3, `fit/shrink_after12` 361.3, `fit/grow_after12` 430.3).
fn autofit_height(end: i64, insets: [i64; 4], half: i64) -> i64 {
    end + insets[3] + half
}

/// The node of a primitive and the box it is drawn in: its bounds, or the box of a line's ends.
fn node_and_box(primitive: &Primitive) -> (&str, Rect) {
    match primitive {
        Primitive::Text { node_id, bounds, .. } | Primitive::Shape { node_id, bounds, .. } | Primitive::Image { node_id, bounds, .. } | Primitive::Path { node_id, bounds, .. } => (node_id, *bounds),
        Primitive::Line { node_id, from, to, .. } => {
            (node_id, Rect { x: from.x.min(to.x), y: from.y.min(to.y), width: (from.x - to.x).abs(), height: (from.y - to.y).abs() })
        }
    }
}

/// Clips the text of a text box to `clip`, as Word clips the whole box content: each node with a primitive reaching outside it
/// gets one entry, which the renderer intersects with the node's cell clips. A node wholly inside gets none, so a box whose text
/// fits leaves its nodes unclipped.
fn clip_to_box(primitives: &[Primitive], clip: Rect, out: &mut Vec<NodeClip>) {
    let mut clipped: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for primitive in primitives {
        let (node, b) = node_and_box(primitive);
        let inside = b.x >= clip.x && b.y >= clip.y && b.x + b.width <= clip.x + clip.width && b.y + b.height <= clip.y + clip.height;
        if inside || !clipped.insert(node) {
            continue;
        }
        out.push(NodeClip { node_id: node.to_string(), rect: clip });
    }
}

/// Draws the floating objects of the document on their pages (see the module documentation).
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    chart::draw_inline(scene, artifact, context)?;
    crate::diagram::draw_inline(scene, artifact, context)?;
    crate::math::draw(scene, artifact, context)?;
    crate::eq_field::draw(scene, artifact, context)?;
    draw_inline_shapes(scene, artifact, context)?;
    let objects = floating_objects(artifact, context)?;
    if objects.is_empty() {
        return Ok(());
    }
    let document = engine::document_of(artifact)?;
    for (run_id, object, _) in objects {
        let object = match object {
            Ok(object) => object,
            Err(message) => {
                scene.diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, message, Some(&run_id)));
                continue;
            }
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
        let setup = section_of(&page.id, document).map(|k| document.sections[k].setup.clone()).unwrap_or_else(|| PageSetup {
            size: size.clone(),
            margin_left: 0,
            margin_top: 0,
            margin_right: 0,
            margin_bottom: 0,
            ..Default::default()
        });
        // The wrap is reported when the layout does not apply it; read before the content is moved out below.
        let unapplied = object.wraps && !object.applied();
        let margins = [setup.margin_left, setup.margin_top, setup.margin_right, setup.margin_bottom];
        let frame = flow::float_frame(&object.wrap, size, margins, (anchor_x, anchor_y));
        // The object is the frame less its effectExtent ([`frame_anchor`]).
        let [left, top, right, bottom] = object.effect;
        let bounds = Rect { x: frame.x + left, y: frame.y + top, width: (frame.width - left - right).max(0), height: (frame.height - top - bottom).max(0) };
        let mut drawn: Vec<Primitive> = Vec::new();
        let mut clips: Vec<NodeClip> = Vec::new();
        let mut regions: Vec<SourceRegion> = Vec::new();
        match object.content {
            Content::Picture(asset, style) => drawn.push(Primitive::Image { node_id: run_id.clone(), bounds, asset, fit: None, image_crop_pixel_rect: None, style }),
            Content::Chart(parsed) => drawn.extend(chart::paint(&parsed, bounds, &run_id, context.renderer)?),
            Content::Diagram(parsed) => drawn.extend(crate::diagram::paint(&parsed, bounds, &run_id, context.renderer, &mut scene.diagnostics)?),
            Content::Unsupported => {}
            Content::Line { line: (stroke, stroke_width), arrow, flip_h, flip_v } => {
                let (left, right) = (bounds.x, bounds.x + bounds.width);
                let (top, bottom) = (bounds.y, bounds.y + bounds.height);
                let from = Point { x: if flip_h { right } else { left }, y: if flip_v { bottom } else { top } };
                let to = Point { x: if flip_h { left } else { right }, y: if flip_v { top } else { bottom } };
                drawn.push(Primitive::Line { node_id: run_id.clone(), from, to, style: Style { stroke, stroke_width, ..Style::default() }, arrow });
            }
            Content::Box(paint) => {
                let painted = paint_box(paint, bounds, bounds.width, &run_id, document, context)?;
                scene.diagnostics.extend(painted.diagnostics);
                scene.pages[page_index].node_transforms.extend(painted.transforms);
                clips.extend(painted.clips);
                regions.extend(painted.regions);
                drawn.extend(painted.primitives);
            }
        };
        if unapplied {
            scene.diagnostics.push(diag::info("docx.floating_wrap_not_applied", "text does not wrap around a floating object; it is drawn over the text", Some(&run_id)));
        }
        scene.pages[page_index].node_clips.extend(clips);
        scene.pages[page_index].source_map.extend(regions);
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
        floating_object(anchor, &"run-1".to_string(), &tree, rels, &styles, read, false)
    }

    #[test]
    fn a_placement_by_offset_or_alignment_within_its_frame() {
        // The page is 10000 square; the margins are left 1000, top 1000, right 4000 and bottom 1000.
        let page = Size { width: 10_000, height: 10_000 };
        let margins = [1_000, 1_000, 4_000, 1_000];
        let axis = |from: &str, offset: i64, align: Option<&str>| flow::FloatAxis { from: from.into(), offset, align: align.map(String::from) };
        let placed = |horizontal: flow::FloatAxis, vertical: flow::FloatAxis| flow::FloatWrap { run: "run-1".into(), width: 400, height: 400, horizontal, vertical, dist: [0; 4], mode: flow::WrapMode::NoWrap, outline: Vec::new() };
        let by_offset = flow::float_frame(&placed(axis("column", 300, None), axis("paragraph", 0, None)), page, margins, (2_000, 3_000));
        assert_eq!(by_offset.x, 1_000 + 300, "the offset is measured from the column's start");
        assert_eq!(by_offset.y, 3_000, "a paragraph offset is measured from the anchor");
        let centered = flow::float_frame(&placed(axis("column", 0, Some("center")), axis("margin", 0, Some("center"))), page, margins, (0, 0));
        assert_eq!(centered.x, 1_000 + (5_000 - 400) / 2, "centred in the column");
        assert_eq!(centered.y, 1_000 + (8_000 - 400) / 2, "centred in the margins");
        let right = flow::float_frame(&placed(axis("page", 0, Some("right")), axis("page", 0, Some("bottom"))), page, margins, (0, 0));
        assert_eq!((right.x, right.y), (10_000 - 400, 10_000 - 400), "right and bottom alignment end at the page's edge");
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
        assert_eq!((object.wrap.width, object.wrap.height), (1_000_000, 500_000));
        assert_eq!(object.wrap.horizontal.offset, 3_810_000);
        assert!(!object.wraps, "a picture with no wrap is not reported as wrapping");
        match object.content {
            Content::Picture(asset, _) => {
                assert_eq!(asset.sha256, sha256(&[1, 2, 3, 4]));
                assert_eq!((asset.mime.as_str(), asset.bytes), ("image/png", 4));
            }
            _ => panic!("the object is a picture"),
        }
    }

    #[test]
    fn a_top_and_bottom_wrap_is_applied_with_its_distances() {
        let picture = anchor_xml(
            "0",
            r#"<pic:pic><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill></pic:pic>"#,
        );
        let xml = document_with(&picture)
            .replace("<wp:wrapNone/>", "<wp:wrapTopAndBottom/>")
            .replace(r#"<wp:anchor behindDoc="0">"#, r#"<wp:anchor behindDoc="0" distT="12700" distB="25400">"#);
        let mut rels = BTreeMap::new();
        rels.insert("rId4".to_string(), "word/media/image1.png".to_string());
        let read = |part: &str| (part == "word/media/image1.png").then(|| vec![1u8, 2, 3, 4]);
        let object = floating(&xml, &rels, &read).expect("a floating picture is drawn");
        assert!(object.wraps, "a topAndBottom wrap is reported as wrapping");
        assert_eq!(object.wrap.mode, flow::WrapMode::TopAndBottom);
        assert_eq!(object.wrap.dist, [0, 12_700, 0, 25_400], "the distances are left, top, right and bottom");
    }

    #[test]
    fn a_square_wrap_takes_the_side_its_wrap_text_names() {
        let picture = anchor_xml("0", r#"<pic:pic><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill></pic:pic>"#);
        let xml = document_with(&picture).replace("<wp:wrapNone/>", r#"<wp:wrapSquare wrapText="left"/>"#);
        let mut rels = BTreeMap::new();
        rels.insert("rId4".to_string(), "word/media/image1.png".to_string());
        let read = |part: &str| (part == "word/media/image1.png").then(|| vec![1u8, 2, 3, 4]);
        let object = floating(&xml, &rels, &read).expect("a floating picture is drawn");
        assert_eq!(object.wrap.mode, flow::WrapMode::Square(flow::WrapSides::Left), "wrapText left leaves the text its left side");
    }

    #[test]
    fn a_text_box_keeps_its_fill_line_insets_and_paragraphs() {
        let shape = r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln w="12700"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Boxed text</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr lIns="50800" tIns="25400" rIns="50800" bIns="25400"/></wps:wsp>"#;
        let xml = document_with(&anchor_xml("0", shape));
        let object = floating(&xml, &BTreeMap::new(), &|_| None).expect("a text box is drawn");
        match object.content {
            Content::Box(BoxPaint { fill, line, line_width, insets, autofit, anchor, rotation, vml, text, .. }) => {
                assert!(!vml, "a wps box");
                assert_eq!(fill, "none", "no fill is drawn as none");
                assert_eq!(line, Some(("#000000".to_string(), 12_700)), "a 1 pt black line");
                assert_eq!(line_width, 12_700, "the drawn line takes its width");
                assert_eq!(insets, [50_800, 25_400, 50_800, 25_400]);
                assert!(!autofit, "a box without a:spAutoFit keeps its height");
                assert_eq!((anchor, rotation), (TextAnchor::Top, 0), "no anchor and no a:xfrm: top, unturned");
                let text = text.expect("the box has text");
                assert_eq!(text.blocks.len(), 1, "one paragraph in the box");
                assert!(matches!(text.blocks[0], FlowBlock::Paragraph(_)), "the box paragraph is a paragraph block, not an opaque one");
            }
            _ => panic!("the object is a shape"),
        }
    }

    #[test]
    fn a_text_box_with_sp_auto_fit_takes_the_height_of_its_text() {
        let shape = r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Boxed text</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr><a:spAutoFit/></wps:bodyPr></wps:wsp>"#;
        let xml = document_with(&anchor_xml("0", shape));
        let object = floating(&xml, &BTreeMap::new(), &|_| None).expect("a text box is drawn");
        assert!(matches!(object.content, Content::Box(BoxPaint { autofit: true, .. })), "a:spAutoFit in wps:bodyPr");
    }

    /// The outline's room, the anchor and the turn of a box (word-layout-model.md §4.13): an `a:ln w` without a drawn fill takes
    /// its width (`nofill6`), no `a:ln` and an `a:ln` without `w` or fill take none; `anchor` `b` and `ctr`; `a:xfrm rot`.
    #[test]
    fn a_text_box_reads_its_line_width_anchor_and_rotation() {
        let read = |sppr: &str, body: &str| {
            let shape = format!(r#"<wps:wsp><wps:spPr>{sppr}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></wps:spPr><wps:bodyPr{body}/></wps:wsp>"#);
            let xml = document_with(&anchor_xml("0", &shape));
            match floating(&xml, &BTreeMap::new(), &|_| None).expect("a text box is drawn").content {
                Content::Box(BoxPaint { line, line_width, anchor, rotation, .. }) => (line, line_width, anchor, rotation),
                _ => panic!("the object is a shape"),
            }
        };
        let no_fill = read(r#"<a:ln w="76200"><a:noFill/></a:ln>"#, "");
        assert_eq!((no_fill.0, no_fill.1), (None, 76_200), "a 6 pt line without fill is not drawn and takes 6 pt");
        assert_eq!(read("", "").1, 0, "no a:ln takes nothing");
        assert_eq!(read("<a:ln><a:noFill/></a:ln>", "").1, 0, "an a:ln without w and fill takes nothing (not measured)");
        assert_eq!(read("", r#" anchor="b""#).2, TextAnchor::Bottom);
        assert_eq!(read("", r#" anchor="ctr""#).2, TextAnchor::Center);
        assert_eq!(read("", r#" anchor="just""#).2, TextAnchor::Top, "the anchors not measured stay at the top");
        assert_eq!(read(r#"<a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="1" cy="1"/></a:xfrm>"#, "").3, 5_400_000);
        assert_eq!(read(r#"<a:xfrm rot="21600000"/>"#, "").3, 0, "a full turn is none");
    }

    /// The anchor's move (EMU): the room of the clip below the text, all of it for `b`, half for `ctr`; none when the text is
    /// taller than the clip or has no lines.
    #[test]
    fn the_anchor_moves_text_lower_than_its_clip() {
        assert_eq!(anchor_offset(TextAnchor::Bottom, 10, Some(50), 100), 60);
        assert_eq!(anchor_offset(TextAnchor::Center, 10, Some(50), 100), 30);
        assert_eq!(anchor_offset(TextAnchor::Top, 10, Some(50), 100), 0);
        assert_eq!(anchor_offset(TextAnchor::Bottom, 10, Some(150), 100), 0, "a taller text stays at the top");
        assert_eq!(anchor_offset(TextAnchor::Center, 10, None, 100), 0);
    }

    #[test]
    fn the_box_clip_lies_inside_half_the_line_and_the_insets() {
        // The 300 x 250 pt box at (72, 300) pt with a 0.75 pt line and the default insets: Word's clip 72.384, 304.01, 371.714,
        // 546.07 pt (word-table-stories.md §3.6; the side insets are inside the clip).
        let pt = designllm_contracts::EMU_PER_PT;
        let bounds = Rect { x: 72 * pt, y: 300 * pt, width: 300 * pt, height: 250 * pt };
        let clip = box_clip(bounds, DEFAULT_LINE_WIDTH / 2, [DEFAULT_INSET_X, DEFAULT_INSET_Y, DEFAULT_INSET_X, DEFAULT_INSET_Y]);
        let half = DEFAULT_LINE_WIDTH / 2;
        assert_eq!(clip, Rect { x: 72 * pt + half, y: 300 * pt + half + DEFAULT_INSET_Y, width: 300 * pt - 2 * half, height: 250 * pt - 2 * half - 2 * DEFAULT_INSET_Y });
        let collapsed = box_clip(Rect { height: pt, ..bounds }, half, [DEFAULT_INSET_X, DEFAULT_INSET_Y, DEFAULT_INSET_X, DEFAULT_INSET_Y]);
        assert_eq!(collapsed.height, 0, "a box lower than its insets shows nothing");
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

    const VML_NS: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word""#;
    const VML_STYLE: &str = "position:absolute;margin-left:72pt;margin-top:300pt;width:300pt;height:60pt;z-index:2;mso-position-horizontal-relative:page;mso-position-vertical-relative:page";

    /// A document whose one run holds `content` (the run's children).
    fn run_document(content: &str) -> String {
        format!("<w:document {DOC_NS} {VML_NS}><w:body><w:p><w:r>{content}</w:r></w:p></w:body></w:document>")
    }

    /// The script's `vml_shape8` rectangle with `attributes` and the `v:textbox` attributes `textbox`, in a `w:pict`.
    fn vml_rect(style: &str, attributes: &str, textbox: &str) -> String {
        format!(r#"<w:pict><v:rect id="vbox1" style="{style}" {attributes}><v:textbox{textbox}><w:txbxContent><w:p><w:r><w:t>S001</w:t></w:r></w:p></w:txbxContent></v:textbox></v:rect></w:pict>"#)
    }

    /// What the run of `xml` places: "anchor y" (EMU) for a `wp:anchor`, "vml" for a VML text box, "" for none.
    fn placed_kind(xml: &str) -> String {
        let tree = tree::Tree::parse(xml.as_bytes()).unwrap();
        let run = tree.root().descendants().find(|n| is_w(*n, "r")).unwrap();
        match placed_object(run) {
            Some(Placed::Anchor(anchor)) => format!("anchor {}", axis(anchor, "positionV").unwrap().offset),
            Some(Placed::Vml(_)) => "vml".into(),
            Some(Placed::VmlPicture(_)) => "vml picture".into(),
            None => String::new(),
        }
    }

    /// The VML text box of the run of `xml` read as a box, or its report.
    fn vml(xml: &str) -> Result<Floating, String> {
        let tree = tree::Tree::parse(xml.as_bytes()).unwrap();
        let run = tree.root().descendants().find(|n| is_w(*n, "r")).unwrap();
        let Some(Placed::Vml(shape)) = placed_object(run) else { panic!("the run holds a VML text box") };
        let styles = StyleTable::parse(None).unwrap();
        vml_object(shape, &"run-1".to_string(), &tree, &BTreeMap::new(), &styles, &|_| None, false)
    }

    /// `mc:AlternateContent` (word-layout-model.md §4.13 `vml8/mc`): a Choice whose `Requires` names `wps` is read, one naming
    /// a prefix of another namespace (`zz`) or an undeclared one gives the Fallback; a Choice without a placed object places
    /// nothing even when the Fallback has one.
    #[test]
    fn an_alternate_content_takes_the_choice_word_knows_else_the_fallback() {
        let anchor = |y: i64| anchor_xml("0", r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr></wps:wsp>"#).replace("<wp:posOffset>0</wp:posOffset></wp:positionV>", &format!("<wp:posOffset>{y}</wp:posOffset></wp:positionV>"));
        let alternate = |requires: &str, choice: &str, fallback: &str| {
            run_document(&format!(r#"<mc:AlternateContent xmlns:zz="urn:example:unknown"><mc:Choice Requires="{requires}">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#))
        };
        let drawing = format!("<w:drawing>{}</w:drawing>", anchor(500));
        let fallback = vml_rect(VML_STYLE, "", "");
        assert_eq!(placed_kind(&alternate("wps", &drawing, &fallback)), "anchor 500");
        assert_eq!(placed_kind(&alternate("zz", &drawing, &fallback)), "vml");
        assert_eq!(placed_kind(&alternate("wps zz", &drawing, &fallback)), "vml", "every prefix must be known");
        assert_eq!(placed_kind(&alternate("undeclared", &drawing, &fallback)), "vml");
        assert_eq!(placed_kind(&alternate("zz", &drawing, &format!("<w:drawing>{}</w:drawing>", anchor(300)))), "anchor 300");
        assert_eq!(placed_kind(&alternate("wps", "<w:t>no object</w:t>", &fallback)), "", "the chosen branch only");
        assert_eq!(placed_kind(&run_document(&format!("<w:drawing>{}</w:drawing>", anchor(7)))), "anchor 7", "an anchor outside mc:AlternateContent");
    }

    /// Only a VML rectangle with a `v:textbox` placed with `position:absolute` is a text box the module draws; other VML keeps
    /// the parser's report as before.
    #[test]
    fn only_a_placed_vml_rectangle_with_text_is_a_text_box() {
        assert_eq!(placed_kind(&run_document(&vml_rect(VML_STYLE, "", ""))), "vml");
        let t202 = format!(r##"<w:pict><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"/><v:shape id="vbox1" type="#_x0000_t202" style="{VML_STYLE}"><v:textbox><w:txbxContent><w:p/></w:txbxContent></v:textbox></v:shape></w:pict>"##);
        assert_eq!(placed_kind(&run_document(&t202)), "vml", "a v:shape of the text box type");
        let without_text = format!(r#"<w:pict><v:rect style="{VML_STYLE}" fillcolor="red"/></w:pict>"#);
        let line = r#"<w:pict><v:line style="position:absolute" from="0,0" to="100pt,0"/></w:pict>"#;
        let oval = format!(r#"<w:pict><v:oval style="{VML_STYLE}"><v:textbox><w:txbxContent><w:p/></w:txbxContent></v:textbox></v:oval></w:pict>"#);
        let inline = vml_rect("width:300pt;height:60pt", "", "");
        let other_type = t202.replace("type=\"#_x0000_t202\"", "type=\"#_x0000_t5\"");
        for (name, xml) in [("a rectangle without text", without_text.as_str()), ("a line", line), ("an oval", &oval), ("a shape in the line", &inline), ("a triangle", &other_type)] {
            assert_eq!(placed_kind(&run_document(xml)), "", "{name}");
        }
    }

    /// The VML box (word-layout-model.md §4.13 VML8) reads as the wps box of the same size: the place and size on the page, the
    /// outline (`strokeweight`, none with `stroked="f"`), the insets (default 7.2, 3.6 pt), `mso-fit-shape-to-text`,
    /// `v-text-anchor` and `rotation`.
    #[test]
    fn a_vml_text_box_reads_as_the_wps_box_of_its_size() {
        let pt = designllm_contracts::EMU_PER_PT;
        let object = vml(&run_document(&vml_rect(VML_STYLE, r#"strokecolor="red" strokeweight=".75pt" filled="f""#, ""))).expect("drawn");
        assert_eq!((object.wrap.width, object.wrap.height), (300 * pt, 60 * pt));
        assert_eq!((object.wrap.horizontal.from.as_str(), object.wrap.horizontal.offset, object.wrap.vertical.offset), ("page", 72 * pt, 300 * pt));
        assert_eq!(object.wrap.mode, flow::WrapMode::NoWrap);
        assert!(!object.behind && !object.wraps);
        let fields = |object: Floating| match object.content {
            Content::Box(BoxPaint { fill, line, line_width, insets, autofit, anchor, rotation, vml, text, .. }) => {
                assert!(vml && text.is_some(), "a VML box with its text");
                (fill, line, line_width, insets, autofit, anchor, rotation)
            }
            _ => panic!("the object is a box"),
        };
        let (fill, line, line_width, insets, autofit, anchor, rotation) = fields(object);
        assert_eq!((fill.as_str(), line, line_width), ("none", Some(("#FF0000".to_string(), 9_525)), 9_525));
        assert_eq!(insets, [DEFAULT_INSET_X, DEFAULT_INSET_Y, DEFAULT_INSET_X, DEFAULT_INSET_Y]);
        assert_eq!((autofit, anchor, rotation), (false, TextAnchor::Top, 0));
        let read = |attributes: &str, textbox: &str, extra: &str| fields(vml(&run_document(&vml_rect(&format!("{VML_STYLE}{extra}"), attributes, textbox))).expect("drawn"));
        let w6 = read(r#"strokecolor="red" strokeweight="6pt""#, "", "");
        assert_eq!((w6.1, w6.2), (Some(("#FF0000".to_string(), 76_200)), 76_200));
        assert_eq!(w6.0, "#FFFFFF", "VML fills white by default");
        let unstroked = read(r#"stroked="f" filled="f""#, "", "");
        assert_eq!((unstroked.1, unstroked.2), (None, 0), "stroked=\"f\" takes no room");
        assert_eq!(read("", "", "").1, Some(("#000000".to_string(), 9_525)), "the default outline: black 0.75 pt");
        assert_eq!(read("", r#" inset="0,0,0,0""#, "").3, [0; 4]);
        assert_eq!(read("", r#" inset="36pt,36pt,36pt,36pt""#, "").3, [457_200; 4]);
        assert_eq!(read("", r#" inset="0.05in,,1mm""#, "").3, [45_720, DEFAULT_INSET_Y, 36_000, DEFAULT_INSET_Y], "an empty or missing inset takes the default");
        assert!(read("", r#" style="mso-fit-shape-to-text:t""#, "").4, "mso-fit-shape-to-text on the v:textbox");
        assert_eq!(read("", "", ";v-text-anchor:bottom").5, TextAnchor::Bottom);
        assert_eq!(read("", "", ";v-text-anchor:middle").5, TextAnchor::Center);
        assert_eq!(read("", "", ";rotation:90").6, 5_400_000);
        assert!(vml(&run_document(&vml_rect(&VML_STYLE.replace("z-index:2", "z-index:-251658240"), "", ""))).unwrap().behind, "a negative z-index is behind the text");
    }

    /// A placement, wrap or fill the measurement does not cover is reported and the box is not drawn.
    #[test]
    fn a_vml_text_box_placed_otherwise_is_reported() {
        let report = |style: &str, attributes: &str, children: &str| {
            let xml = run_document(&vml_rect(style, attributes, "").replace("</v:rect>", &format!("{children}</v:rect>")));
            vml(&xml).err().unwrap_or_else(|| panic!("{style} {attributes} {children}: reported"))
        };
        let message = report(&VML_STYLE.replace("horizontal-relative:page", "horizontal-relative:margin"), "", "");
        assert!(message.contains("mso-position-horizontal-relative:margin"), "{message}");
        report(&VML_STYLE.replace(";mso-position-vertical-relative:page", ""), "", "");
        report(&format!("{VML_STYLE};mso-position-horizontal:center"), "", "");
        report(&VML_STYLE.replace("72pt", "96px"), "", "");
        report(&format!("{VML_STYLE};mso-width-percent:500"), "", "");
        report(VML_STYLE, "", r#"<w10:wrap type="square"/>"#);
        report(VML_STYLE, "", r#"<v:fill type="gradient" color2="blue"/>"#);
        report(VML_STYLE, r#"strokeweight="2""#, "");
        assert!(vml(&run_document(&vml_rect(VML_STYLE, "", "").replace("</v:rect>", r#"<w10:wrap type="none"/></v:rect>"#))).is_ok(), "no wrap is the measured one");
    }

    #[test]
    fn vml_values_read_their_units_and_names() {
        assert_eq!(vml_length("72pt"), Some(72 * 12_700));
        assert_eq!(vml_length(".75pt"), Some(9_525));
        assert_eq!((vml_length("1in"), vml_length("1cm"), vml_length("1mm"), vml_length("0")), (Some(914_400), Some(360_000), Some(36_000), Some(0)));
        assert_eq!((vml_length("10"), vml_length("10px"), vml_length("auto")), (None, None, None));
        assert_eq!(vml_color("red"), Some("#FF0000".into()));
        assert_eq!(vml_color("#0f0 [3213]"), Some("#00FF00".into()));
        assert_eq!(vml_color("windowText"), None);
        assert_eq!((vml_rotation("90"), vml_rotation("-90"), vml_rotation("5898240fd")), (Some(5_400_000), Some(16_200_000), Some(5_400_000)));
    }
}
