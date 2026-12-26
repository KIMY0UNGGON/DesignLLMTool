//! Drawings of a worksheet (X5-E): pictures, shapes, connectors and chart frames, each with the cells it is anchored to.
//! A picture keeps the package part of its image (`xl/media/...`); the core export reads that part when it prints. Chart
//! frames keep their title. Groups, SmartArt, OLE objects and absolute anchors are kept as gaps or skipped.

use crate::invalid;
use designllm_contracts::{DltResult, WorkbookAnchor, WorkbookChartSpec, WorkbookDrawing, WorkbookDrawingKind};
use designllm_package::{opc, Package};
use roxmltree::{Document, Node};
use std::collections::BTreeMap;

const THEME_PART: &str = "xl/theme/theme1.xml";

/// The package and the parts a drawing part refers to.
struct Context<'a> {
    package: &'a Package,
    /// The drawing part's name, the owner of its relationships.
    part: &'a str,
    rels: &'a [opc::Relationship],
    /// Theme colours by scheme name (`dk1`, `accent1`, ...), as `#RRGGBB`.
    theme: &'a BTreeMap<String, String>,
}

/// The drawings of the worksheet at `sheet_part` (its root element is `sheet`), in file order. Empty when it has none.
pub(crate) fn view(package: &Package, sheet_part: &str, sheet: Node<'_, '_>) -> DltResult<Vec<WorkbookDrawing>> {
    drawings_of(package, sheet_part, sheet, false)
}

/// The drawings of a chart sheet: its chart sits in an absolute anchor, which a worksheet's grid cannot place, so only this reads it.
pub(crate) fn chart_sheet_view(package: &Package, sheet_part: &str, sheet: Node<'_, '_>) -> DltResult<Vec<WorkbookDrawing>> {
    drawings_of(package, sheet_part, sheet, true)
}

fn drawings_of(package: &Package, sheet_part: &str, sheet: Node<'_, '_>, absolute: bool) -> DltResult<Vec<WorkbookDrawing>> {
    let Some(reference) = sheet.children().find(|n| n.is_element() && n.tag_name().name() == "drawing") else {
        return Ok(Vec::new());
    };
    let Some(id) = reference.attribute((opc::NS_OFFICE_RELATIONSHIPS, "id")) else { return Ok(Vec::new()) };
    let Some(drawing_part) = relation_target(package, sheet_part, id)? else { return Ok(Vec::new()) };
    let rels = relationships(package, &drawing_part)?;
    let theme = theme_colours(package)?;
    let text = std::str::from_utf8(package.part(&drawing_part)?).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let ctx = Context { package, part: &drawing_part, rels: &rels, theme: &theme };
    let mut out = Vec::new();
    for anchor in doc.root_element().children().filter(|n| n.is_element()) {
        if let Some(drawing) = anchor_view(&ctx, anchor, absolute) {
            out.push(drawing);
        }
    }
    Ok(out)
}

/// The relationships of a part (empty when it has none).
fn relationships(package: &Package, part: &str) -> DltResult<Vec<opc::Relationship>> {
    let rels_part = opc::rels_part_for(part);
    if !package.has_part(&rels_part) {
        return Ok(Vec::new());
    }
    opc::parse_rels(package.part(&rels_part)?)
}

/// The part a relationship `id` of `owner` points to, or `None` for an external or unknown target.
fn relation_target(package: &Package, owner: &str, id: &str) -> DltResult<Option<String>> {
    for rel in relationships(package, owner)? {
        if rel.id == id && !rel.external {
            return Ok(Some(opc::resolve_target(owner, &rel.target)?));
        }
    }
    Ok(None)
}

/// Theme colours of the workbook by scheme name. Empty when the package has no theme part.
fn theme_colours(package: &Package) -> DltResult<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    if !package.has_part(THEME_PART) {
        return Ok(out);
    }
    let text = std::str::from_utf8(package.part(THEME_PART)?).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let Some(scheme) = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "clrScheme") else { return Ok(out) };
    for slot in scheme.children().filter(|n| n.is_element()) {
        let Some(colour) = slot.children().find(|n| n.is_element()) else { continue };
        let value = match colour.tag_name().name() {
            "srgbClr" => colour.attribute("val").map(str::to_owned),
            "sysClr" => colour.attribute("lastClr").map(str::to_owned),
            _ => None,
        };
        if let Some(value) = value {
            out.insert(slot.tag_name().name().to_string(), format!("#{}", value.to_ascii_uppercase()));
        }
    }
    Ok(out)
}

/// The first element child of `node` with this local name.
fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.is_element() && n.tag_name().name() == name)
}

/// The first descendant element with this local name.
fn descendant<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.descendants().find(|n| n.is_element() && n.tag_name().name() == name)
}

/// The object an anchor holds. An `AlternateContent` gives its `Choice`, the object as Excel writes it; a `Fallback` is
/// used only without one.
fn object_of<'a, 'input>(anchor: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    for node in anchor.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "from" | "to" | "ext" | "pos" | "clientData" => continue,
            "AlternateContent" => {
                let branch = child(node, "Choice").or_else(|| child(node, "Fallback"))?;
                return branch.children().find(|n| n.is_element());
            }
            _ => return Some(node),
        }
    }
    None
}

/// The `Fallback` of an anchor's `AlternateContent`: what readers without the newer feature show. For a chart it can hold the
/// cached picture of the chart.
fn fallback_of<'a, 'input>(anchor: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let alternate = anchor.children().find(|n| n.is_element() && n.tag_name().name() == "AlternateContent")?;
    child(alternate, "Fallback")
}

fn number<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Option<T> {
    child(node, name)?.text()?.trim().parse().ok()
}

fn point(node: Node<'_, '_>) -> Option<WorkbookAnchor> {
    Some(WorkbookAnchor {
        col: number(node, "col")?,
        col_off: number(node, "colOff").unwrap_or(0),
        row: number(node, "row")?,
        row_off: number(node, "rowOff").unwrap_or(0),
    })
}

/// One drawing from its anchor. An absolute anchor is read only when `absolute` (a chart sheet): it is taken at the sheet's origin
/// with its own size, and its `xdr:pos` is not read.
fn anchor_view(ctx: &Context<'_>, anchor: Node<'_, '_>, absolute: bool) -> Option<WorkbookDrawing> {
    let object = object_of(anchor)?;
    let (from, to, size_emu) = match anchor.tag_name().name() {
        "twoCellAnchor" => (point(child(anchor, "from")?)?, Some(point(child(anchor, "to")?)?), (0, 0)),
        "oneCellAnchor" => {
            let ext = child(anchor, "ext")?;
            let cx = ext.attribute("cx")?.parse().ok()?;
            let cy = ext.attribute("cy")?.parse().ok()?;
            (point(child(anchor, "from")?)?, None, (cx, cy))
        }
        // A chart sheet's chart is placed at the sheet's origin with its own size (`xdr:ext`).
        "absoluteAnchor" if absolute => {
            let ext = child(anchor, "ext")?;
            let cx = ext.attribute("cx")?.parse().ok()?;
            let cy = ext.attribute("cy")?.parse().ok()?;
            (designllm_contracts::WorkbookAnchor { col: 0, col_off: 0, row: 0, row_off: 0 }, None, (cx, cy))
        }
        _ => return None,
    };
    let (flip_h, flip_v) = match descendant(object, "xfrm") {
        Some(xfrm) => (flag(xfrm.attribute("flipH")), flag(xfrm.attribute("flipV"))),
        None => (false, false),
    };
    let name = descendant(object, "cNvPr").and_then(|n| n.attribute("name")).unwrap_or("").to_string();
    let cached = fallback_of(anchor).and_then(|f| descendant(f, "pic")).and_then(|pic| picture_media(ctx, pic));
    let mut drawing = WorkbookDrawing { name, from, to, size_emu, flip_h, flip_v, kind: kind_of(ctx, object, cached) };
    if !prints_with_sheet(anchor) {
        // Keep the screen geometry and object index, including one-cell anchors with a fixed extent.
        drawing.to.get_or_insert(WorkbookAnchor {
            col_off: from.col_off.saturating_add(size_emu.0),
            row_off: from.row_off.saturating_add(size_emu.1),
            ..from
        });
        drawing.size_emu = designllm_drawingml_chart::workbook::SCREEN_ONLY_EXTENT;
    }
    Some(drawing)
}

fn prints_with_sheet(anchor: Node<'_, '_>) -> bool {
    !anchor.descendants().filter(Node::is_element).any(|n| {
        (n.tag_name().name() == "cNvPr" && flag(n.attribute("hidden")))
            || n.attributes().any(|a| matches!(a.name(), "printObject" | "fPrintsWithSheet")
                && matches!(a.value(), "0" | "false" | "off"))
    })
}

fn flag(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

/// `cached` is the picture in the anchor's `Fallback`, used for a chart frame.
fn kind_of(ctx: &Context<'_>, object: Node<'_, '_>, cached: Option<String>) -> WorkbookDrawingKind {
    match object.tag_name().name() {
        "pic" => picture(ctx, object),
        "sp" | "cxnSp" => shape(ctx, object),
        "graphicFrame" => frame(ctx, object, cached),
        other => WorkbookDrawingKind::Unsupported { what: other.to_string() },
    }
}

/// The package part of the image a picture element shows, from its `blip`.
fn picture_media(ctx: &Context<'_>, pic: Node<'_, '_>) -> Option<String> {
    let blip = descendant(pic, "blip")?;
    resolve(ctx, blip.attribute((opc::NS_OFFICE_RELATIONSHIPS, "embed"))?)
}

fn picture(ctx: &Context<'_>, pic: Node<'_, '_>) -> WorkbookDrawingKind {
    let Some(media) = picture_media(ctx, pic) else {
        return WorkbookDrawingKind::Unsupported { what: "picture without an image".into() };
    };
    // Cuts are in thousandths of a percent: 100000 is the whole picture.
    let cut = |name: &str| descendant(pic, "srcRect").and_then(|r| r.attribute(name)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 100_000.0;
    WorkbookDrawingKind::Picture { media, crop: [cut("l"), cut("t"), cut("r"), cut("b")] }
}

/// The part a relationship of the drawing part points to.
fn resolve(ctx: &Context<'_>, id: &str) -> Option<String> {
    let rel = ctx.rels.iter().find(|r| r.id == id && !r.external)?;
    opc::resolve_target(ctx.part, &rel.target).ok()
}

/// A colour of a fill or outline element: its first solid fill, as `#RRGGBB`.
fn colour_of(ctx: &Context<'_>, parent: Node<'_, '_>) -> Option<String> {
    let solid = child(parent, "solidFill")?;
    let colour = solid.children().find(|n| n.is_element())?;
    match colour.tag_name().name() {
        "srgbClr" => colour.attribute("val").map(|v| format!("#{}", v.to_ascii_uppercase())),
        "sysClr" => colour.attribute("lastClr").map(|v| format!("#{}", v.to_ascii_uppercase())),
        "schemeClr" => {
            let name = match colour.attribute("val")? {
                "tx1" => "dk1",
                "bg1" => "lt1",
                "tx2" => "dk2",
                "bg2" => "lt2",
                other => other,
            };
            ctx.theme.get(name).cloned()
        }
        _ => None,
    }
}

/// A preset shape or a connector: its geometry, fill, outline, text and arrowhead.
fn shape(ctx: &Context<'_>, sp: Node<'_, '_>) -> WorkbookDrawingKind {
    if descendant(sp, "custGeom").is_some() {
        return WorkbookDrawingKind::Unsupported { what: "custom geometry".into() };
    }
    let preset = descendant(sp, "prstGeom").and_then(|g| g.attribute("prst")).unwrap_or("rect").to_string();
    let props = child(sp, "spPr");
    let fill = props.and_then(|p| colour_of(ctx, p));
    let outline = props.and_then(|p| child(p, "ln"));
    let line = outline.and_then(|l| colour_of(ctx, l));
    // Excel's default outline width is 0.75 pt (9525 EMU) when the file leaves it out.
    let line_width_emu = outline.and_then(|l| l.attribute("w")).and_then(|w| w.parse().ok()).unwrap_or(9_525);
    let arrow_end = outline.and_then(|l| child(l, "tailEnd")).and_then(|t| t.attribute("type")).is_some_and(|t| t != "none");

    let body = child(sp, "txBody");
    let paragraphs: Vec<Node<'_, '_>> = body.map(|b| b.children().filter(|n| n.is_element() && n.tag_name().name() == "p").collect()).unwrap_or_default();
    let text: Vec<String> = paragraphs
        .iter()
        .map(|p| p.descendants().filter(|n| n.is_element() && n.tag_name().name() == "t").filter_map(|t| t.text()).collect::<String>())
        .collect();
    let first_run = body.and_then(|b| descendant(b, "rPr"));
    let text_size_pt = first_run.and_then(|r| r.attribute("sz")).and_then(|s| s.parse::<f64>().ok()).map_or(11.0, |v| v / 100.0);
    let text_color = first_run.and_then(|r| colour_of(ctx, r));
    let bold = first_run.is_some_and(|r| flag(r.attribute("b")));
    let align = paragraphs
        .first()
        .and_then(|p| child(*p, "pPr"))
        .and_then(|pp| pp.attribute("algn"))
        .map_or("l", |a| match a {
            "ctr" => "ctr",
            "r" => "r",
            _ => "l",
        })
        .to_string();
    let anchor_middle = body.and_then(|b| child(b, "bodyPr")).and_then(|bp| bp.attribute("anchor")) == Some("ctr");

    WorkbookDrawingKind::Shape {
        preset,
        fill,
        line,
        line_width_emu,
        arrow_end,
        text,
        text_size_pt,
        text_color,
        bold,
        align,
        anchor_middle,
    }
}

/// A chart frame (classic `chart` or Office 2016 `chartex`) keeps its title and its cached picture when the file has one.
/// Other frames (tables, diagrams, OLE objects) are gaps.
fn frame(ctx: &Context<'_>, frame: Node<'_, '_>, cached: Option<String>) -> WorkbookDrawingKind {
    let uri = descendant(frame, "graphicData").and_then(|g| g.attribute("uri")).unwrap_or("");
    if !(uri.ends_with("/chart") || uri.ends_with("/chartex")) {
        return WorkbookDrawingKind::Unsupported { what: "graphic frame".into() };
    }
    let part = descendant(frame, "chart").and_then(|c| c.attribute((opc::NS_OFFICE_RELATIONSHIPS, "id"))).and_then(|id| resolve(ctx, id));
    let title = part.as_deref().and_then(|part| chart_title(ctx.package, part)).unwrap_or_default();
    let spec = part.as_deref().and_then(|part| chart_spec(ctx.package, part));
    WorkbookDrawingKind::Chart { title, media: cached, part: part.unwrap_or_default(), spec }
}

/// The spec of a classic chart part the workbook reads and edits (X5-F). None for chartex and for the charts the spec does not name.
pub(crate) fn chart_spec(package: &Package, part: &str) -> Option<WorkbookChartSpec> {
    let bytes = package.part(part).ok()?;
    let theme = package.part(THEME_PART).ok();
    designllm_drawingml_chart::spec_of(&designllm_drawingml_chart::parse(bytes, theme)?)
}

/// The title text of a chart part. Classic charts keep it in `a:t` or a cached `c:v`; chartex in `cx:v`.
fn chart_title(package: &Package, part: &str) -> Option<String> {
    let bytes = package.part(part).ok()?;
    let doc = Document::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let chart = child(doc.root_element(), "chart")?;
    let title = child(chart, "title")?;
    let text: String = title
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "t" | "v"))
        .filter_map(|n| n.text())
        .collect();
    (!text.is_empty()).then_some(text)
}

/// A drawing of a worksheet as its drawing part holds it (X5-F): the drawing part, the byte range of its anchor element, and the
/// relationship id of its chart (None for the other kinds). `slots` lists them in the order `view` returns them.
pub(crate) struct Slot {
    pub(crate) drawing_part: String,
    pub(crate) anchor: std::ops::Range<usize>,
    pub(crate) chart_rel: Option<String>,
}

/// The drawing slots of the worksheet at `sheet_part`, in the order `view` lists its drawings. Empty when it has none.
pub(crate) fn slots(package: &Package, sheet_part: &str) -> DltResult<Vec<Slot>> {
    let sheet_text = std::str::from_utf8(package.part(sheet_part)?).map_err(invalid)?;
    let sheet_doc = Document::parse(sheet_text).map_err(invalid)?;
    let Some(reference) = sheet_doc.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "drawing") else {
        return Ok(Vec::new());
    };
    let Some(id) = reference.attribute((opc::NS_OFFICE_RELATIONSHIPS, "id")) else { return Ok(Vec::new()) };
    let Some(drawing_part) = relation_target(package, sheet_part, id)? else { return Ok(Vec::new()) };
    let rels = relationships(package, &drawing_part)?;
    let theme = theme_colours(package)?;
    let text = std::str::from_utf8(package.part(&drawing_part)?).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let ctx = Context { package, part: &drawing_part, rels: &rels, theme: &theme };
    // X10: a chart sheet's chart sits in an absolute anchor, listed as `chart_sheet_view` lists it.
    let absolute = sheet_doc.root_element().tag_name().name() == "chartsheet";
    let mut out = Vec::new();
    for anchor in doc.root_element().children().filter(|n| n.is_element()) {
        if anchor_view(&ctx, anchor, absolute).is_none() {
            continue;
        }
        let chart_rel = object_of(anchor)
            .and_then(|object| descendant(object, "chart"))
            .and_then(|chart| chart.attribute((opc::NS_OFFICE_RELATIONSHIPS, "id")))
            .map(str::to_string);
        out.push(Slot { drawing_part: drawing_part.clone(), anchor: anchor.range(), chart_rel });
    }
    Ok(out)
}

#[cfg(test)]
mod print_tests {
    use super::*;

    #[test]
    fn print_flags_default_on_and_an_explicit_false_on_anchor_or_object_wins() {
        for (xml, expected) in [
            ("<anchor><clientData/></anchor>", true),
            ("<anchor><clientData fPrintsWithSheet='1'/></anchor>", true),
            ("<anchor><clientData fPrintsWithSheet='0'/></anchor>", false),
            ("<anchor printObject='false'><graphicFrame/></anchor>", false),
            ("<anchor><graphicFrame printObject='0'/></anchor>", false),
            ("<anchor><pic><cNvPr hidden='1'/></pic></anchor>", false),
        ] {
            assert_eq!(prints_with_sheet(Document::parse(xml).unwrap().root_element()), expected);
        }
    }
}
