//! SmartArt (`a:graphicData uri=".../diagram"`, word-layout-model.md §4.35, record 406). Word lays a SmartArt out as a box of its
//! `wp:extent`, in the line or floating as a picture is, and draws it from the drawing it stored last (`word/diagrams/drawingN.xml`,
//! `dsp:drawing`), which the diagram's data part names (`dsp:dataModelExt relId`, a relationship of the document part). This module
//! reads that drawing: each `dsp:sp` is a preset shape at `a:xfrm` (EMU from the box's top left) with its fill and outline, and
//! its text in `dsp:txXfrm`. A SmartArt without a stored drawing keeps an empty box, and the report says so. The diagram parts are
//! never written: a save keeps them as they are.

use std::collections::BTreeMap;

use designllm_contracts::{AssetRef, Artifact, DltResult, EngineContext, Id, Point, Primitive, Rect, RenderProvider, RenderScene, Style};
use designllm_flow as flow;
use designllm_package::opc;
use roxmltree::Node;

use crate::diag;
use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::theme::Theme;
use crate::tree::{self, elements, is_ns, is_w, NS_A, NS_R, NS_WP};

pub(crate) const NS_DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const NS_DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
/// The stand-in asset of a SmartArt's box: the flow reserves the extent with it, and [`draw_inline`] replaces it.
pub(crate) const DIAGRAM_MIME: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml";

/// A SmartArt's stored drawing: its shapes, or none (no `dsp:drawing` reached).
pub(crate) struct Diagram {
    pub(crate) shapes: Option<Vec<DspShape>>,
}

/// One `dsp:sp` of a stored drawing (EMU from the SmartArt box's top left).
pub(crate) struct DspShape {
    bounds: Rect,
    geometry: String,
    adjust: Vec<(String, i64)>,
    fill: String,
    stroke: Option<(String, i64)>,
    opacity: Option<u16>,
    rotation: i64,
    text: Option<DspText>,
}

struct DspText {
    area: Rect,
    insets: [i64; 4],
    anchor: char,
    paragraphs: Vec<DspParagraph>,
}

struct DspParagraph {
    align: char,
    line_pct: f64,
    before_pct: f64,
    after_pct: f64,
    runs: Vec<(String, Style)>,
    /// The size of an empty paragraph (`a:endParaRPr sz`), EMU.
    end_size: i64,
}

/// The stand-in asset of the SmartArt of `wp:inline` or `wp:anchor` `object` ([`DIAGRAM_MIME`]).
pub(crate) fn asset(object: Node<'_, '_>) -> AssetRef {
    let name = object.descendants().find(|n| is_ns(*n, NS_WP, "docPr")).and_then(|n| n.attribute("id")).unwrap_or_default();
    AssetRef { sha256: designllm_contracts::sha256(format!("diagram {name}").as_bytes()), mime: DIAGRAM_MIME.to_string(), bytes: 0 }
}

/// The SmartArt of a `a:graphicData` element, its stored drawing read through the document relationships `rels`. `None` when the
/// element is not a SmartArt.
pub(crate) fn frame(graphic: Node<'_, '_>, rels: &BTreeMap<String, String>, read: &dyn Fn(&str) -> Option<Vec<u8>>, theme: &Theme) -> Option<Diagram> {
    if graphic.attribute("uri") != Some(NS_DGM) {
        return None;
    }
    let shapes = (|| {
        let data_id = graphic.descendants().find(|n| is_ns(*n, NS_DGM, "relIds"))?.attribute((NS_R, "dm"))?;
        let data = read(rels.get(data_id)?)?;
        let data = std::str::from_utf8(bx_strip(&data)).ok()?;
        let data = roxmltree::Document::parse(data).ok()?;
        let drawing_id = data.descendants().find(|n| n.tag_name().name() == "dataModelExt").and_then(|n| n.attribute("relId"))?;
        let bytes = read(rels.get(drawing_id)?)?;
        let text = std::str::from_utf8(bx_strip(&bytes)).ok()?;
        let drawing = roxmltree::Document::parse(text).ok()?;
        Some(drawing.descendants().filter(|n| is_ns(*n, NS_DSP, "sp")).filter_map(|sp| shape(sp, theme)).collect::<Vec<_>>())
    })();
    Some(Diagram { shapes })
}

fn bx_strip(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn kid<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    elements(node).into_iter().find(|n| is_ns(*n, ns, name))
}

fn int(node: Option<Node<'_, '_>>, name: &str) -> Option<i64> {
    node?.attribute(name)?.trim().parse::<i64>().ok()
}

/// A DrawingML percentage: thousandths of a percent (`90000`), or a Strict percentage (`90%`), as a fraction.
fn pct(text: &str) -> Option<f64> {
    let text = text.trim();
    match text.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|v| v / 100.0),
        None => text.parse::<f64>().ok().map(|v| v / 100_000.0),
    }
}

fn xfrm(node: Node<'_, '_>) -> Option<Rect> {
    let off = kid(node, NS_A, "off");
    let ext = kid(node, NS_A, "ext");
    Some(Rect { x: int(off, "x").unwrap_or(0), y: int(off, "y").unwrap_or(0), width: int(ext, "cx")?, height: int(ext, "cy")? })
}

/// The colour (`#RRGGBB`) and alpha (thousandths) of a colour element through the theme: `a:srgbClr`, `a:schemeClr` (`lt1`/`bg1`
/// the light 1 slot, `dk1`/`tx1` dark 1, ...), `a:prstClr` black and white, `a:sysClr` (its `lastClr`), `a:scrgbClr`, with
/// `lumMod`, `lumOff`, `tint`, `shade` (the shared DrawingML rule) and `alpha`.
pub(crate) fn colour(node: Node<'_, '_>, theme: &Theme) -> Option<(String, Option<u16>)> {
    use designllm_contracts::color::{apply_drawingml_transforms, parse_hex, rgb_to_hex, DRAWINGML_TRANSFORMS};
    let base = match node.tag_name().name() {
        "srgbClr" => format!("#{}", node.attribute("val")?),
        "sysClr" => format!("#{}", node.attribute("lastClr")?),
        "prstClr" => match node.attribute("val")? {
            "black" => "#000000".to_string(),
            "white" => "#FFFFFF".to_string(),
            _ => return None,
        },
        "scrgbClr" => {
            // Linear RGB to sRGB (IEC 61966-2-1).
            let encode = |v: f64| if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            let channel = |name: &str| node.attribute(name).and_then(pct).map(|v| (encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8);
            rgb_to_hex([channel("r")?, channel("g")?, channel("b")?])
        }
        "schemeClr" => {
            let name = match node.attribute("val")? {
                "lt1" | "bg1" => "light1",
                "dk1" | "tx1" => "dark1",
                "lt2" | "bg2" => "light2",
                "dk2" | "tx2" => "dark2",
                "hlink" => "hyperlink",
                "folHlink" => "followedHyperlink",
                other => other,
            };
            format!("#{}", theme.color(name)?)
        }
        _ => return None,
    };
    let rgb = parse_hex(&base)?.rgb();
    let mut transforms: Vec<(&str, f64)> = Vec::new();
    let mut alpha = None;
    for modifier in elements(node) {
        let name = modifier.tag_name().name();
        let Some(value) = modifier.attribute("val").and_then(pct) else { continue };
        if DRAWINGML_TRANSFORMS.contains(&name) {
            transforms.push((name, value * 100_000.0));
        } else if name == "alpha" {
            alpha = Some((value * 1000.0).round().clamp(0.0, 1000.0) as u16);
        }
    }
    let rgb = if transforms.is_empty() { rgb } else { apply_drawingml_transforms(rgb, transforms) };
    Some((rgb_to_hex(rgb), alpha))
}

/// The colour of the first colour element under `node`.
fn first_colour(node: Node<'_, '_>, theme: &Theme) -> Option<(String, Option<u16>)> {
    elements(node).into_iter().find_map(|c| colour(c, theme))
}

/// A fill: `Some(colour)` for a solid fill (or the first stop of a gradient), `Some("none")` for no fill, `None` when not given.
fn fill_of(sppr: Node<'_, '_>, theme: &Theme) -> Option<(String, Option<u16>)> {
    if let Some(solid) = kid(sppr, NS_A, "solidFill") {
        return first_colour(solid, theme);
    }
    if let Some(gradient) = kid(sppr, NS_A, "gradFill") {
        return gradient.descendants().find(|n| is_ns(*n, NS_A, "gs")).and_then(|gs| first_colour(gs, theme));
    }
    kid(sppr, NS_A, "noFill").map(|_| ("none".to_string(), None))
}

fn shape(sp: Node<'_, '_>, theme: &Theme) -> Option<DspShape> {
    let sppr = kid(sp, NS_DSP, "spPr")?;
    let transform = kid(sppr, NS_A, "xfrm")?;
    let bounds = xfrm(transform)?;
    let rotation = transform.attribute("rot").and_then(|r| r.parse::<i64>().ok()).unwrap_or(0);
    let (geometry, adjust) = match kid(sppr, NS_A, "prstGeom") {
        Some(preset) => {
            (preset.attribute("prst").unwrap_or("rect").to_string(), adjust_values(preset))
        }
        None => ("rect".to_string(), Vec::new()),
    };
    let (fill, opacity) = fill_of(sppr, theme).unwrap_or(("none".to_string(), None));
    let stroke = kid(sppr, NS_A, "ln").and_then(|ln| {
        let width = int(Some(ln), "w").unwrap_or(12_700);
        match fill_of(ln, theme) {
            Some((colour, _)) if colour != "none" => Some((colour, width)),
            _ => None,
        }
    });
    let font_colour = kid(sp, NS_DSP, "style").and_then(|s| kid(s, NS_A, "fontRef")).and_then(|f| first_colour(f, theme)).map(|(c, _)| c);
    let major = kid(sp, NS_DSP, "style").and_then(|s| kid(s, NS_A, "fontRef")).and_then(|f| f.attribute("idx")) == Some("major");
    let text = kid(sp, NS_DSP, "txBody").and_then(|body| {
        let area = kid(sp, NS_DSP, "txXfrm").and_then(xfrm).unwrap_or(bounds);
        text_of(body, area, font_colour.as_deref(), major, theme)
    });
    Some(DspShape { bounds, geometry, adjust, fill, stroke, opacity, rotation, text })
}

/// The adjust values of an `a:prstGeom` (`a:avLst/a:gd` with a `val`), by name.
pub(crate) fn adjust_values(geometry: Node<'_, '_>) -> Vec<(String, i64)> {
    geometry
        .descendants()
        .filter(|n| is_ns(*n, NS_A, "gd"))
        .filter_map(|gd| Some((gd.attribute("name")?.to_string(), gd.attribute("fmla")?.strip_prefix("val ")?.trim().parse::<i64>().ok()?)))
        .collect()
}

fn text_of(body: Node<'_, '_>, area: Rect, font_colour: Option<&str>, major: bool, theme: &Theme) -> Option<DspText> {
    let body_pr = kid(body, NS_A, "bodyPr");
    let insets = [("lIns", 91_440), ("tIns", 45_720), ("rIns", 91_440), ("bIns", 45_720)].map(|(name, default)| int(body_pr, name).unwrap_or(default));
    let anchor = match body_pr.and_then(|b| b.attribute("anchor")) {
        Some("ctr") => 'c',
        Some("b") => 'b',
        _ => 't',
    };
    let scale = body_pr.and_then(|b| kid(b, NS_A, "normAutofit")).and_then(|n| n.attribute("fontScale")).and_then(pct).unwrap_or(1.0);
    let (latin, east_asia) = if major { ("majorHAnsi", "majorEastAsia") } else { ("minorHAnsi", "minorEastAsia") };
    let family = theme.resolve(latin).unwrap_or("Calibri").to_string();
    let east = theme.resolve(east_asia).filter(|f| !f.is_empty()).map(str::to_string);
    let mut paragraphs = Vec::new();
    for p in elements(body).into_iter().filter(|n| is_ns(*n, NS_A, "p")) {
        let ppr = kid(p, NS_A, "pPr");
        let spacing = |name: &str| ppr.and_then(|p| kid(p, NS_A, name)).and_then(|s| kid(s, NS_A, "spcPct")).and_then(|s| s.attribute("val")).and_then(pct);
        let align = match ppr.and_then(|p| p.attribute("algn")) {
            Some("ctr") => 'c',
            Some("r") => 'r',
            _ => 'l',
        };
        let style_of = |rpr: Option<Node<'_, '_>>| {
            let size = int(rpr, "sz").map(|sz| (sz as f64 * scale) as i64 * designllm_contracts::EMU_PER_PT / 100).unwrap_or(18 * designllm_contracts::EMU_PER_PT);
            let colour = rpr.and_then(|r| kid(r, NS_A, "solidFill")).and_then(|f| first_colour(f, theme)).map(|(c, _)| c).or(font_colour.map(str::to_string)).unwrap_or_else(|| "#000000".into());
            let face = rpr.and_then(|r| kid(r, NS_A, "latin")).and_then(|l| l.attribute("typeface")).filter(|t| !t.starts_with('+')).map(str::to_string).unwrap_or_else(|| family.clone());
            Style {
                font_family: face,
                east_asia_family: east.clone(),
                font_size: size,
                color: colour,
                bold: rpr.and_then(|r| r.attribute("b")).is_some_and(|b| b == "1" || b == "true"),
                italic: rpr.and_then(|r| r.attribute("i")).is_some_and(|b| b == "1" || b == "true"),
                ..Style::default()
            }
        };
        let mut runs = Vec::new();
        for r in elements(p) {
            if is_ns(r, NS_A, "r") || is_ns(r, NS_A, "fld") {
                let text: String = kid(r, NS_A, "t").and_then(|t| t.text()).unwrap_or_default().to_string();
                runs.push((text, style_of(kid(r, NS_A, "rPr"))));
            } else if is_ns(r, NS_A, "br") {
                runs.push(("\n".to_string(), style_of(kid(r, NS_A, "rPr"))));
            }
        }
        let end_size = style_of(kid(p, NS_A, "endParaRPr")).font_size;
        paragraphs.push(DspParagraph {
            align,
            line_pct: ppr.and_then(|p| kid(p, NS_A, "lnSpc")).and_then(|s| kid(s, NS_A, "spcPct")).and_then(|s| s.attribute("val")).and_then(pct).unwrap_or(1.0),
            before_pct: spacing("spcBef").unwrap_or(0.0),
            after_pct: spacing("spcAft").unwrap_or(0.0),
            runs,
            end_size,
        });
    }
    Some(DspText { area, insets, anchor, paragraphs })
}

// ------------------------------------------------------------------------------------------------ drawing

/// One laid out line: its pieces (x from the line start, text, style, shaped) and its height above and below the baseline.
struct TextLine {
    pieces: Vec<(i64, String, Style, designllm_contracts::ShapedText)>,
    width: i64,
    above: i64,
    below: i64,
    align: char,
    gap_before: i64,
}

/// The primitives of a SmartArt drawn in `bounds` (the run `node_id`'s). An undrawn one (no stored drawing) is an outline.
pub(crate) fn paint(diagram: &Diagram, bounds: Rect, node_id: &Id, renderer: &dyn RenderProvider, diagnostics: &mut Vec<designllm_contracts::Diagnostic>) -> DltResult<Vec<Primitive>> {
    let Some(shapes) = &diagram.shapes else {
        diagnostics.push(diag::info(
            diag::FLOATING_OBJECT_NOT_RENDERED,
            "SmartArt without a stored drawing (word/diagrams/drawingN.xml): its box is kept empty; Word draws it again from its data and layout",
            Some(node_id),
        ));
        let style = Style { fill: "none".into(), stroke: "#9AA3AF".into(), stroke_width: designllm_contracts::EMU_PER_PT / 2, ..Default::default() };
        return Ok(vec![Primitive::Shape { node_id: node_id.clone(), bounds, shape: "rect".into(), style }]);
    };
    let mut out = Vec::new();
    let mut turned = false;
    for shape in shapes {
        let at = Rect { x: bounds.x + shape.bounds.x, y: bounds.y + shape.bounds.y, ..shape.bounds };
        turned |= shape.rotation != 0;
        let (stroke, stroke_width) = shape.stroke.clone().unwrap_or(("none".to_string(), 0));
        let style = Style { fill: shape.fill.clone(), stroke, stroke_width, opacity_milli: shape.opacity.map(u32::from), ..Style::default() };
        if shape.fill != "none" || stroke_width > 0 {
            match designllm_render::preset_shape(node_id, at, &shape.geometry, &shape.adjust, &style) {
                Some(paths) => out.extend(paths),
                None => out.push(Primitive::Shape { node_id: node_id.clone(), bounds: at, shape: shape.geometry.clone(), style }),
            }
        }
        if let Some(text) = &shape.text {
            out.extend(paint_text(text, bounds, node_id, renderer)?);
        }
    }
    if turned {
        diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, "SmartArt shapes drawn without their rotation (a:xfrm rot)", Some(node_id)));
    }
    Ok(out)
}

/// The text of a shape, laid out in its text area (`dsp:txXfrm` less the insets): words wrapped at the area's width, each line
/// as tall as its tallest run's font line times the paragraph's line spacing, placed by the body's anchor and the paragraph's
/// alignment.
fn paint_text(text: &DspText, origin: Rect, node_id: &Id, renderer: &dyn RenderProvider) -> DltResult<Vec<Primitive>> {
    let area = Rect {
        x: origin.x + text.area.x + text.insets[0],
        y: origin.y + text.area.y + text.insets[1],
        width: (text.area.width - text.insets[0] - text.insets[2]).max(0),
        height: (text.area.height - text.insets[1] - text.insets[3]).max(0),
    };
    let mut lines: Vec<TextLine> = Vec::new();
    for (k, paragraph) in text.paragraphs.iter().enumerate() {
        let start = lines.len();
        // Words with their trailing spaces, in their run's style; a line break ends a line.
        let mut words: Vec<(String, Style)> = Vec::new();
        for (t, style) in &paragraph.runs {
            if t == "\n" {
                words.push(("\n".into(), style.clone()));
                continue;
            }
            let mut word = String::new();
            for c in t.chars() {
                word.push(c);
                if c == ' ' {
                    words.push((std::mem::take(&mut word), style.clone()));
                }
            }
            if !word.is_empty() {
                words.push((word, style.clone()));
            }
        }
        let new_line = |paragraph: &DspParagraph| TextLine { pieces: Vec::new(), width: 0, above: 0, below: 0, align: paragraph.align, gap_before: 0 };
        let mut line = new_line(paragraph);
        let metrics = |style: &Style| -> DltResult<(i64, i64)> {
            let probe = renderer.shape_text("x", style)?;
            // The font's OS/2 Windows ascent and its descent, with no line gap (§4.35: Malgun Gothic 31 pt, whose hhea and
            // Windows ascents are the same, and Calibri 24 pt, whose hhea ascent is smaller).
            let ascent = probe.scripts.map(|s| s.win_ascent).filter(|&a| a > 0).unwrap_or(probe.ascent);
            Ok((ascent, probe.descent))
        };
        let close = |mut line: TextLine, lines: &mut Vec<TextLine>, paragraph: &DspParagraph| -> DltResult<()> {
            if line.pieces.is_empty() {
                let (a, d) = metrics(&Style { font_size: paragraph.end_size, ..Style::default() })?;
                line.above = a;
                line.below = d;
            }
            let height = line.above + line.below;
            let extra = ((height as f64) * (paragraph.line_pct - 1.0)).round() as i64;
            // The line spacing percentage scales the line: the room above the baseline takes the difference.
            line.above += extra;
            lines.push(line);
            Ok(())
        };
        for (word, style) in words {
            if word == "\n" {
                let full = std::mem::replace(&mut line, new_line(paragraph));
                close(full, &mut lines, paragraph)?;
                continue;
            }
            let shaped = renderer.shape_text(&word, &style)?;
            let trimmed = word.trim_end_matches(' ');
            let visible = if trimmed.len() < word.len() { renderer.shape_text(trimmed, &style)?.size.width } else { shaped.size.width };
            if !line.pieces.is_empty() && line.width + visible > area.width {
                let full = std::mem::replace(&mut line, new_line(paragraph));
                close(full, &mut lines, paragraph)?;
            }
            let (a, d) = metrics(&style)?;
            line.above = line.above.max(a);
            line.below = line.below.max(d);
            line.pieces.push((line.width, word.clone(), style, shaped.clone()));
            line.width += shaped.size.width;
        }
        close(line, &mut lines, paragraph)?;
        // Space before and after the paragraph: a share of its first line's height.
        if let Some(first) = lines.get_mut(start) {
            if k > 0 {
                first.gap_before = ((first.above + first.below) as f64 * paragraph.before_pct).round() as i64;
            }
        }
        if k + 1 < text.paragraphs.len() {
            if let Some(last) = lines.last_mut() {
                last.below += ((last.above + last.below) as f64 * paragraph.after_pct).round() as i64;
            }
        }
    }
    let total: i64 = lines.iter().map(|l| l.gap_before + l.above + l.below).sum();
    let mut y = match text.anchor {
        'c' => area.y + (area.height - total) / 2,
        'b' => area.y + area.height - total,
        _ => area.y,
    };
    let mut out = Vec::new();
    for line in lines {
        y += line.gap_before + line.above;
        // The trailing space of the last piece takes no room in the alignment.
        let width = line.pieces.last().map_or(0, |(x, word, style, shaped)| {
            let trimmed = word.trim_end_matches(' ');
            if trimmed.len() < word.len() {
                x + renderer.shape_text(trimmed, style).map(|s| s.size.width).unwrap_or(shaped.size.width)
            } else {
                line.width
            }
        });
        let x0 = match line.align {
            'c' => area.x + (area.width - width) / 2,
            'r' => area.x + area.width - width,
            _ => area.x,
        };
        for (x, word, style, shaped) in line.pieces {
            let origin = Point { x: x0 + x, y };
            let bounds = Rect { x: origin.x, y: y - shaped.ascent, width: shaped.size.width, height: shaped.ascent + shaped.descent };
            out.push(Primitive::Text { node_id: node_id.clone(), bounds, origin, text: word, style, shaped });
        }
        y += line.below;
    }
    Ok(out)
}

/// The SmartArts of the inline objects of the document's body, by the id of their protected run.
fn inline_diagrams(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<(Id, Diagram)>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let main = package.part(&original.doc_part)?;
    if !std::str::from_utf8(main).is_ok_and(|text| text.contains(NS_DGM)) {
        return Ok(Vec::new());
    }
    let tree = tree::Tree::parse(main)?;
    let rels: BTreeMap<String, String> = crate::write::read_rels(&package, &original.doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = model::run_child(tree.root(), &kids, &records, &run.id).filter(|c| is_w(*c, "r")) else { continue };
            let Some(inline) = child.descendants().find(|n| is_ns(*n, NS_WP, "inline")) else { continue };
            let Some(graphic) = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData")) else { continue };
            if let Some(found) = frame(graphic, &rels, &read, &original.styles.theme) {
                out.push((run.id.clone(), found));
            }
        }
    });
    Ok(out)
}

/// Draws the SmartArts in the lines of the body over the boxes the flow reserved for them ([`DIAGRAM_MIME`]).
pub(crate) fn draw_inline(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    for (run_id, diagram) in inline_diagrams(artifact, context)? {
        let reserved = |p: &Primitive| matches!(p, Primitive::Image { node_id, asset, .. } if node_id == &run_id && asset.mime == DIAGRAM_MIME);
        let Some((page_index, index)) = scene.pages.iter().enumerate().find_map(|(k, page)| page.primitives.iter().position(reserved).map(|i| (k, i))) else { continue };
        let Primitive::Image { bounds, .. } = scene.pages[page_index].primitives.remove(index) else { continue };
        let mut diagnostics = Vec::new();
        let drawn = paint(&diagram, bounds, &run_id, context.renderer, &mut diagnostics)?;
        scene.diagnostics.extend(diagnostics);
        let primitives = &mut scene.pages[page_index].primitives;
        for (offset, primitive) in drawn.into_iter().enumerate() {
            primitives.insert(index + offset, primitive);
        }
    }
    Ok(())
}
