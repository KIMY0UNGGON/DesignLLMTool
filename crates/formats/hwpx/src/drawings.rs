//! The drawing objects of the body: shapes, text boxes, groups and their captions (bugs/hangul-drawing-objects-not-drawn.md,
//! docs/office/hangul-drawing-objects-model.md).
//!
//! The model keeps such an object as its file has it. One that is treated as a character is a protected run of its paragraph, any other
//! one a hidden item (`crate::hidden`); the layout draws both from the [`HangulShape`] read here. An object of a kind, or with a part,
//! that is not measured keeps its loss (`crate::export::visible_losses`); in a line of text it shows as a box of its size.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use designllm_contracts::{DltResult, Id, LineEnd, Primitive, Rect, StrokeDash, Style, EMU_PER_HWPUNIT, EMU_PER_PT};
use designllm_flow::drawings::{draw_outline, Affine, CaptionSide, Fill, GradientKind, HangulShape, Outline, Pen, ShapeCaption, ShapePart, TextPlace};
use designllm_flow::page_stories::Story;
use designllm_flow::HangulFloat;
use roxmltree::Node as XNode;

use crate::doc::Loaded;
use crate::header::child_el;
use crate::hidden::{item_id, Placed};
use crate::lists::Head;
use crate::section::{floating, flow_run_id, AtomKind, PBlock, PSection};
use crate::stories::read_story;
use crate::xmlx::{Xml, NS_HC, NS_HP};

/// The drawing objects of a document.
#[derive(Debug, Default)]
pub struct Shapes {
    /// By the id of the protected run, or of the floating object.
    pub shapes: BTreeMap<Id, HangulShape>,
    pub floats: BTreeMap<Id, HangulFloat>,
    /// The objects that are drawn whole: section part and anchor.
    pub drawn: BTreeSet<(String, String)>,
}

impl Shapes {
    /// Reads the objects of `section`, whose paragraphs hold their hidden items as `placed` says (`crate::hidden::placed`).
    pub fn read<'x>(&mut self, xml: &'x Xml<'x>, section: &PSection, loaded: &Loaded, placed: &HashMap<String, Vec<Placed<'_>>>, framed: &mut BTreeMap<Id, crate::frames::Framed>) -> DltResult<()> {
        let mut reader = Reader { xml, section, loaded, framed };
        let mut inline = Vec::new();
        crate::export::walk_blocks(&section.blocks, &mut |block| {
            let PBlock::Para(p) = block else { return };
            let runs = p.runs.iter().enumerate().filter(|(_, run)| run.protected).map(|(index, _)| flow_run_id(&p.id, index));
            inline.extend(runs.zip(&p.atoms).filter(|(_, atom)| atom.kind == AtomKind::Object));
        });
        for (id, atom) in inline {
            let Some(node) = xml.node(&atom.key) else { continue };
            let shape = match reader.shape(node, &id, true)? {
                Some((shape, whole)) => {
                    if whole {
                        self.drawn.insert((section.part.clone(), atom.key.clone()));
                    }
                    shape
                }
                None => reader.placeholder(node, &id),
            };
            self.shapes.insert(id, shape);
        }
        for (host, items) in placed {
            for (nth, item) in items.iter().enumerate().filter(|(_, item)| !item.item.in_t && !item.item.head) {
                let Some(node) = xml.node(&item.item.key).filter(|n| n.is_element() && is_shape(n.tag_name().name())) else { continue };
                let Some(float) = floating(node, host, item.at, nth as u32) else { continue };
                let id = item_id(&section.part, item.item);
                let Some((shape, whole)) = reader.shape(node, &id, false)? else { continue };
                if whole {
                    self.drawn.insert((section.part.clone(), item.item.key.clone()));
                }
                self.shapes.insert(id.clone(), shape);
                self.floats.insert(id, float);
            }
        }
        Ok(())
    }
}

/// The kinds drawn here. A floating picture or table is a block of the document (`crate::floats`).
fn is_shape(name: &str) -> bool {
    matches!(name, "rect" | "ellipse" | "line" | "polygon" | "arc" | "connectLine" | "container")
}

struct Reader<'a, 'x> {
    xml: &'x Xml<'x>,
    section: &'a PSection,
    loaded: &'a Loaded,
    framed: &'a mut BTreeMap<Id, crate::frames::Framed>,
}

impl<'x> Reader<'_, 'x> {
    fn number(&self, node: Option<XNode<'x, 'x>>, name: &str) -> i64 {
        // Hangul writes a negative number as an unsigned 32-bit one.
        node.and_then(|n| n.attribute(name)).and_then(|v| v.parse::<i64>().ok()).map_or(0, |v| i64::from(v as u32 as i32))
    }

    fn size(&self, node: XNode<'x, 'x>, name: &str) -> (i64, i64) {
        let size = child_el(node, NS_HP, name);
        (self.number(size, "width"), self.number(size, "height"))
    }

    /// `orgSz`, in whose coordinates the geometry is written.
    fn own_size(&self, node: XNode<'x, 'x>) -> (f64, f64) {
        let (width, height) = self.size(node, "orgSz");
        (width as f64, height as f64)
    }

    fn sides(&self, node: Option<XNode<'x, 'x>>) -> [i64; 4] {
        ["left", "top", "right", "bottom"].map(|side| self.number(node, side) * EMU_PER_HWPUNIT)
    }

    fn matrices(&self, node: XNode<'x, 'x>) -> Affine {
        let Some(info) = child_el(node, NS_HP, "renderingInfo") else { return Affine::IDENTITY };
        let read = |m: XNode<'x, 'x>| Affine(["e1", "e2", "e3", "e4", "e5", "e6"].map(|name| m.attribute(name).and_then(|v| v.parse().ok()).unwrap_or(0.0)));
        let mut all = info.children().filter(|n| n.is_element()).map(read);
        let translation = all.next().unwrap_or(Affine::IDENTITY);
        let rest: Vec<Affine> = all.collect();
        let levels: Vec<(Affine, Affine)> = rest.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect();
        Affine::rendering(translation, &levels)
    }

    /// The object `node` and whether every part of it is drawn as Hangul draws it; `None` when it is not drawn at all.
    fn shape(&mut self, node: XNode<'x, 'x>, id: &Id, inline: bool) -> DltResult<Option<(HangulShape, bool)>> {
        let name = node.tag_name().name();
        if !is_shape(name) && name != "pic" {
            return Ok(None);
        }
        let (width, height) = self.frame(node);
        let (mut parts, mut whole) = (Vec::new(), true);
        if name == "pic" {
            whole = self.picture(node, id, None, &mut parts);
            if let [ShapePart::Drawn(Primitive::Image { bounds, .. })] = &mut parts[..] {
                *bounds = Rect { x: 0, y: 0, width, height };
            }
        } else {
            self.parts(node, id, &self.fit(node, width, height), &mut parts, &mut whole)?;
        }
        if parts.is_empty() {
            return Ok(None);
        }
        let caption = match child_el(node, NS_HP, "caption") {
            Some(caption) => self.caption(caption, &mut whole)?,
            None => None,
        };
        let margin = if inline { self.sides(child_el(node, NS_HP, "outMargin")) } else { [0; 4] };
        Ok(Some((HangulShape { width, height, margin, parts, grows: name != "container", caption, placeholder: false }, whole)))
    }

    /// The box of a top object (EMU): `hp:sz`, or, when that is a share of the page, the box of the shape as it is turned.
    fn frame(&self, node: XNode<'x, 'x>) -> (i64, i64) {
        let size = child_el(node, NS_HP, "sz");
        let (width, height) = self.size(node, "sz");
        let absolute = ["widthRelTo", "heightRelTo"].iter().all(|name| size.and_then(|n| n.attribute(*name)).unwrap_or("ABSOLUTE") == "ABSOLUTE");
        if absolute && width >= 0 && height >= 0 && (width, height) != (0, 0) {
            return (width * EMU_PER_HWPUNIT, height * EMU_PER_HWPUNIT);
        }
        let bounds = self.matrices(node).bounds(self.own_size(node));
        (bounds.width, bounds.height)
    }

    fn fit(&self, node: XNode<'x, 'x>, width: i64, height: i64) -> Affine {
        let leaves = node.descendants().filter(|n| n.is_element() && n.tag_name().name() != "container" && child_el(*n, NS_HP, "renderingInfo").is_some());
        // The objects in the text of a text box are not parts of it.
        let parts = leaves.filter(|n| n.ancestors().take_while(|a| a.id() != node.id()).all(|a| a.tag_name().name() != "drawText"));
        Affine::fitting(parts.map(|n| self.matrices(n).bounds(self.own_size(n))), width, height)
    }

    fn parts(&mut self, node: XNode<'x, 'x>, id: &Id, fit: &Affine, parts: &mut Vec<ShapePart>, whole: &mut bool) -> DltResult<()> {
        let name = node.tag_name().name();
        if name == "container" {
            for child in node.children().filter(|n| n.is_element() && child_el(*n, NS_HP, "renderingInfo").is_some()) {
                match child.tag_name().name() {
                    "pic" => *whole &= self.picture(child, id, Some(fit), parts),
                    name if is_shape(name) => self.parts(child, id, fit, parts, whole)?,
                    _ => *whole = false,
                }
            }
            return Ok(());
        }
        let size = self.own_size(node);
        let point = |name: &str| child_el(node, NS_HC, name).map(|p| (self.number(Some(p), "x") as f64, self.number(Some(p), "y") as f64));
        let outline = match name {
            "rect" => {
                *whole &= node.attribute("ratio").is_none_or(|ratio| ratio == "0");
                Some(Outline::Rect)
            }
            "ellipse" => (node.attribute("hasArcPr") != Some("1")).then_some(Outline::Ellipse),
            "polygon" => Some(Outline::Polygon(
                node.children().filter(|n| n.is_element() && n.tag_name().name() == "pt").map(|p| (self.number(Some(p), "x") as f64, self.number(Some(p), "y") as f64)).collect(),
            )),
            "arc" if node.attribute("type") == Some("PIE") => match (point("center"), point("ax1"), point("ax2")) {
                (Some(center), Some(from), Some(to)) => Some(Outline::quarter(center, from, to)),
                _ => None,
            },
            "line" => point("startPt").zip(point("endPt")).map(|(from, to)| Outline::Line(from, to)),
            "connectLine" if node.attribute("type").is_some_and(|t| t.starts_with("STRAIGHT")) => point("startPt").zip(point("endPt")).map(|(from, to)| Outline::Line(from, to)),
            _ => None,
        };
        let Some(outline) = outline else {
            *whole = false;
            return Ok(());
        };
        let fill = self.fill(child_el(node, NS_HC, "fillBrush"), whole);
        let pen = child_el(node, NS_HP, "lineShape").and_then(|line| self.pen(line));
        *whole &= child_el(node, NS_HP, "shadow").and_then(|n| n.attribute("type")).is_none_or(|kind| kind == "NONE");
        let place = fit.after(&self.matrices(node));
        parts.extend(draw_outline(id, &outline, size, &place, &fill, pen.as_ref()).into_iter().map(ShapePart::Drawn));
        if let Some(text) = child_el(node, NS_HP, "drawText") {
            if let Some(list) = child_el(text, NS_HP, "subList") {
                let (story, all) = self.story(list)?;
                *whole &= all;
                let area = place.bounds(size);
                let place = match list.attribute("vertAlign") {
                    Some("CENTER") => TextPlace::Center,
                    Some("BOTTOM") => TextPlace::Bottom,
                    _ => TextPlace::Top,
                };
                parts.push(ShapePart::Text { area, margin: self.sides(child_el(text, NS_HP, "textMargin")), place, story: Box::new(story) });
            }
        }
        Ok(())
    }

    /// Whether the picture is drawn as Hangul draws it. `fit`: a picture of a group, turned as its matrices say (the first page of
    /// the 75-page corpus document); a turned one alone is not measured and stands upright. What `imgClip`
    /// cuts off is drawn, and `bright` and `contrast` are left out.
    fn picture(&self, node: XNode<'x, 'x>, id: &Id, fit: Option<&Affine>, parts: &mut Vec<ShapePart>) -> bool {
        let bin = child_el(node, NS_HC, "img").and_then(|img| img.attribute("binaryItemIDRef")).and_then(|id| self.loaded.bins.get(id));
        let Some(bin) = bin else { return false };
        let (clip, size) = (child_el(node, NS_HP, "imgClip"), child_el(node, NS_HP, "imgDim"));
        let cut = [("left", 0), ("top", 0), ("right", self.number(size, "dimwidth")), ("bottom", self.number(size, "dimheight"))];
        let plain = clip.is_none() || cut.iter().all(|(side, whole)| self.number(clip, side) == *whole);
        let img = child_el(node, NS_HC, "img");
        let plain = plain && self.number(img, "bright") == 0 && self.number(img, "contrast") == 0;
        let Some(fit) = fit else {
            let bounds = Rect { x: 0, y: 0, width: 0, height: 0 };
            parts.push(ShapePart::Drawn(Primitive::Image { node_id: id.clone(), bounds, asset: bin.asset.clone(), fit: None, image_crop_pixel_rect: None, style: None }));
            return plain && self.number(child_el(node, NS_HP, "rotationInfo"), "angle") == 0;
        };
        let (part, square) = ShapePart::picture(id, parts.len(), bin.asset.clone(), &fit.after(&self.matrices(node)), self.own_size(node));
        parts.push(part);
        plain && square
    }

    fn fill(&self, brush: Option<XNode<'x, 'x>>, whole: &mut bool) -> Fill {
        let Some(brush) = brush else { return Fill::None };
        if child_el(brush, NS_HC, "imgBrush").is_some() {
            *whole = false;
        }
        if let Some(gradation) = child_el(brush, NS_HC, "gradation") {
            let kind = match gradation.attribute("type") {
                Some("LINEAR") => Some(GradientKind::Linear),
                Some("RADIAL") => Some(GradientKind::Radial),
                Some("SQUARE") => Some(GradientKind::Square),
                _ => None,
            };
            let colors: Vec<String> = gradation.children().filter(|n| n.tag_name().name() == "color").filter_map(|n| color(n.attribute("value"))).collect();
            let number = |name: &str| self.number(Some(gradation), name) as i32;
            // Only the turns 0 and 90 of a gradient are measured, and only a linear one was turned.
            *whole &= kind.is_some() && matches!(number("angle"), 0 | 90) && number("stepCenter") == 50;
            if !colors.is_empty() {
                return match kind {
                    Some(kind) => Fill::Gradient { kind, angle: number("angle"), center: (number("centerX"), number("centerY")), steps: number("step").max(0) as usize, colors },
                    None => Fill::Color(colors[0].clone()),
                };
            }
        }
        let Some(solid) = child_el(brush, NS_HC, "winBrush") else { return Fill::None };
        *whole &= solid.attribute("hatchStyle").is_none();
        color(solid.attribute("faceColor")).map_or(Fill::None, Fill::Color)
    }

    fn pen(&self, line: XNode<'x, 'x>) -> Option<Pen> {
        let dash = match line.attribute("style") {
            Some("NONE") => return None,
            Some("DASH" | "LONG_DASH" | "DASH_DOT" | "DASH_DOT_DOT") => Some(StrokeDash::Dashed),
            Some("DOT" | "CIRCLE") => Some(StrokeDash::Dotted),
            _ => None,
        };
        let end = |name: &str| match line.attribute(name) {
            Some("ARROW") => Some(LineEnd::Filled),
            _ => None,
        };
        Some(Pen {
            color: color(line.attribute("color")).unwrap_or_else(|| "#000000".into()),
            width: self.number(Some(line), "width").max(0) * EMU_PER_HWPUNIT,
            dash,
            ends: [end("headStyle"), end("tailStyle")],
        })
    }

    /// The text of a text box or a caption, and whether all of it is drawn: a number or a bullet of a paragraph is not.
    fn story(&mut self, list: XNode<'x, 'x>) -> DltResult<(Story, bool)> {
        let (story, all) = read_story(self.xml, list, self.section, self.loaded, self.framed)?;
        let shape = |p: XNode<'x, 'x>| self.loaded.header.para_pr(p.attribute("paraPrIDRef")?.parse().ok()?);
        let headed = list.descendants().filter(|n| n.has_tag_name((NS_HP, "p"))).any(|p| shape(p).is_some_and(|shape| Head::of(shape).kind != "NONE"));
        Ok((story, all && !headed))
    }

    fn caption(&mut self, caption: XNode<'x, 'x>, whole: &mut bool) -> DltResult<Option<ShapeCaption>> {
        let Some(list) = child_el(caption, NS_HP, "subList") else { return Ok(None) };
        let (story, all) = self.story(list)?;
        *whole &= all;
        let side = match caption.attribute("side") {
            Some("LEFT") => CaptionSide::Left,
            Some("RIGHT") => CaptionSide::Right,
            Some("TOP") => CaptionSide::Top,
            _ => CaptionSide::Bottom,
        };
        let number = |name: &str| self.number(Some(caption), name) * EMU_PER_HWPUNIT;
        Ok(Some(ShapeCaption { side, gap: number("gap"), width: number("width"), story }))
    }

    /// The box of an object that is not drawn, in its line of text.
    fn placeholder(&self, node: XNode<'x, 'x>, id: &Id) -> HangulShape {
        let (width, height) = self.frame(node);
        let style = Style { fill: "none".into(), stroke: "#9AA3AF".into(), stroke_width: EMU_PER_PT / 2, ..Style::default() };
        let frame = Primitive::Shape { node_id: id.clone(), bounds: Rect { x: 0, y: 0, width: width.max(1), height: height.max(1) }, shape: "rect".into(), style };
        let margin = self.sides(child_el(node, NS_HP, "outMargin"));
        HangulShape { width, height, margin, parts: vec![ShapePart::Drawn(frame)], grows: false, caption: None, placeholder: true }
    }
}

/// `#RRGGBB`; `none` and other values are no colour.
fn color(value: Option<&str>) -> Option<String> {
    value.filter(|v| v.len() == 7 && v.starts_with('#') && v[1..].bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string)
}
