//! Word's 디자인 > 페이지 테두리 (record 437): the `w:pgBorders` of every section, set or taken away (a package operation that
//! rewrites each `w:sectPr` and reads the document back), and the solid and double lines drawn on each page.
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/page_border_cases.py, analysis docs/office/word-page-border.md):
//! - a box is `<w:pgBorders w:offsetFrom="page">` with `w:top`, `w:left`, `w:bottom`, `w:right` (`w:val`, `w:sz`, `w:space`,
//!   `w:color`, `auto` for automatic), after `w:pgMar` in schema order; every section gets it (B1, B2, B6); none takes it out
//!   (B7). Measured from the text, `w:offsetFrom` is left out (B5).
//! - From the page edge, each line's outer edge is `w:space` pt inside the page edge and the line goes inwards (B3); from the
//!   text, its inner edge is `w:space` pt outside the text margin and the line goes outwards (B5). A line is `w:sz`/8 pt wide;
//!   a double line is a line, a white gap and a line of that width each (B4). Along a side the outer line runs from corner to
//!   corner of the box; a double line's gap and inner line run between the corners of their own ring.

use std::collections::BTreeMap;

use designllm_contracts::{
    Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, PageBorder, PageSetup, Primitive, Rect, RenderScene, Style,
};
use designllm_package::xml as bx;
use roxmltree::Node;

use crate::engine::{self, DocxEngine, Original};
use crate::guard;
use crate::model::{self, Rec};
use crate::props;
use crate::tree::{self, elements, is_w, qkey, w_attr, Tree};

const EMU_PER_PT: f64 = 12_700.0;
const SIDES: [&str; 4] = ["top", "left", "bottom", "right"];

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::SetPageBorders { border } = operation else {
        return Err(DltError::invalid(format!("{} is not a page border", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("set_page_borders is not applied while Track Changes is on (not measured against Word)"));
    }
    let element = border.as_ref().map(element).transpose()?;
    // The package of the document as it stands, its edits since it was opened included (record 442).
    let current = engine.encode_with_released(artifact, context)?.0.bytes;
    let mut package = guard::open_input_package(&current)?;
    let xml = package.part(&original.doc_part)?.to_vec();
    let rewritten = {
        let tree = Tree::parse(&xml)?;
        let root = tree.root();
        if root.lookup_prefix(tree::NS_W) != Some("w") {
            return Err(DltError::unsupported("the document part does not use the prefix w for WordprocessingML"));
        }
        let sects = section_properties(root);
        if sects.is_empty() {
            return Err(DltError::unsupported("the document has no section properties (w:sectPr) to carry a page border"));
        }
        let own = props::sect_rank("w:pgBorders").expect("w:pgBorders is a sectPr child");
        let mut splices = Vec::new();
        for sect in sects {
            let present = elements(sect).into_iter().find(|c| is_w(*c, "pgBorders"));
            match (present, element.as_deref()) {
                (Some(old), Some(new)) => splices.push(bx::replace_element(&tree.span(old), new)),
                (Some(old), None) => splices.push(bx::remove_element(&tree.span(old))),
                (None, Some(new)) => {
                    let before = elements(sect).into_iter().find(|c| props::sect_rank(&qkey(*c)).is_some_and(|rank| rank > own));
                    splices.push(bx::insert_child(&xml, &tree.span(sect), before.map(|c| tree.span(c).start), new)?);
                }
                (None, None) => {}
            }
        }
        if splices.is_empty() {
            return Err(DltError::invalid("the document has no page border to take away"));
        }
        bx::apply_checked(&xml, splices)?
    };
    package.set_part(&original.doc_part, rewritten)?;
    let next = engine.rebuild(artifact, &package.encode()?, "page border", context)?;
    let sections = match &next.body {
        ArtifactBody::Flow(document) => document.sections.iter().map(|section| section.id.clone()).collect(),
        _ => Vec::new(),
    };
    Ok((next, sections, Vec::new()))
}

/// The `w:pgBorders` Word writes for `border` (B1, B2, B5).
fn element(border: &PageBorder) -> DltResult<String> {
    if !matches!(border.style.as_str(), "single" | "double") {
        return Err(DltError::invalid(format!("a page border style is single or double, not {:?}", border.style)));
    }
    if !(2..=96).contains(&border.size) {
        return Err(DltError::invalid(format!("a page border width is 2 to 96 eighths of a point, not {}", border.size)));
    }
    if border.space > 31 {
        return Err(DltError::invalid(format!("a page border distance is 0 to 31 pt, not {}", border.space)));
    }
    let color = match border.color.as_deref() {
        None => "auto".to_string(),
        Some(value) => {
            let digits = value.trim().trim_start_matches('#');
            if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(DltError::invalid(format!("a page border colour is six hex digits RRGGBB, not {value:?}")));
            }
            digits.to_ascii_uppercase()
        }
    };
    let offset = if border.from_text { "" } else { r#" w:offsetFrom="page""# };
    let sides: String = SIDES
        .iter()
        .map(|side| format!(r#"<w:{side} w:val="{}" w:sz="{}" w:space="{}" w:color="{color}"/>"#, border.style, border.size, border.space))
        .collect();
    Ok(format!("<w:pgBorders{offset}>{sides}</w:pgBorders>"))
}

/// The `w:sectPr` of each section: in a body paragraph's `w:pPr` and the body's own, not the old properties of a change.
fn section_properties<'a, 'i>(root: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    let Some(body) = elements(root).into_iter().find(|n| is_w(*n, "body")) else { return Vec::new() };
    body.descendants()
        .filter(|n| is_w(*n, "sectPr"))
        .filter(|n| n.ancestors().skip(1).all(|a| !is_w(a, "sectPrChange") && !is_w(a, "pPrChange") && !is_w(a, "txbxContent")))
        .filter(|n| n.parent().is_some_and(|p| is_w(p, "body") || (is_w(p, "pPr") && p.parent().is_some_and(|q| is_w(q, "p")))))
        .collect()
}

/// One side's line as the preview draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    double: bool,
    /// The width of one line (pt): `w:sz`/8.
    width: f64,
    /// `w:space` (pt).
    space: f64,
    /// `#RRGGBB`.
    color: String,
}

/// The page borders of a section as the preview reads them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Borders {
    /// No `w:pgBorders`, or no side with a line.
    Nothing,
    /// Lines the preview draws, top, left, bottom, right; measured from the text margins when `from_text`.
    Drawn { from_text: bool, sides: [Option<Line>; 4] },
    /// A line the preview does not draw (art, dotted and other line kinds, a shadow, a first-page-only or behind-the-text
    /// border): reported when the document is opened.
    Undrawn,
}

/// Reads the `w:pgBorders` of a `w:sectPr`.
pub(crate) fn read(sect: Node<'_, '_>) -> Borders {
    let Some(borders) = elements(sect).into_iter().find(|c| is_w(*c, "pgBorders")) else { return Borders::Nothing };
    if !matches!(w_attr(borders, "display"), None | Some("allPages")) || !matches!(w_attr(borders, "zOrder"), None | Some("front")) {
        return Borders::Undrawn;
    }
    let from_text = match w_attr(borders, "offsetFrom") {
        None | Some("text") => true,
        Some("page") => false,
        Some(_) => return Borders::Undrawn,
    };
    let mut sides: [Option<Line>; 4] = Default::default();
    for child in elements(borders) {
        let Some(k) = SIDES.iter().position(|side| is_w(child, side)) else { continue };
        let double = match w_attr(child, "val") {
            None | Some("none") | Some("nil") => continue,
            Some("single") => false,
            Some("double") => true,
            Some(_) => return Borders::Undrawn,
        };
        if matches!(w_attr(child, "shadow"), Some("1" | "true" | "on")) || matches!(w_attr(child, "frame"), Some("1" | "true" | "on")) {
            return Borders::Undrawn;
        }
        let Some(size) = w_attr(child, "sz").and_then(|v| v.parse::<u32>().ok()).filter(|v| *v > 0) else { return Borders::Undrawn };
        let space = w_attr(child, "space").map_or(Some(0), |v| v.parse::<u32>().ok());
        let Some(space) = space else { return Borders::Undrawn };
        let color = match w_attr(child, "color") {
            None | Some("auto") => "#000000".to_string(),
            Some(v) if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) => format!("#{}", v.to_ascii_uppercase()),
            Some(_) => return Borders::Undrawn,
        };
        sides[k] = Some(Line { double, width: f64::from(size.min(96)) / 8.0, space: f64::from(space), color });
    }
    if sides.iter().all(Option::is_none) {
        Borders::Nothing
    } else {
        Borders::Drawn { from_text, sides }
    }
}

/// Draws the page borders of each page's section over everything on the page (Word's default, in front of the text).
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let mut by_section: BTreeMap<&str, (Borders, &PageSetup)> = BTreeMap::new();
    for section in &document.sections {
        let path = match records.get(&section.id) {
            Some(Rec::Section { sect: Some(path), .. }) | Some(Rec::Section { sect: None, like: Some(path) }) => Some(path),
            _ => None,
        };
        let borders = path.and_then(|path| tree::node_at(tree.root(), path)).map_or(Borders::Nothing, read);
        by_section.insert(section.id.as_str(), (borders, &section.setup));
    }
    for page in &mut scene.pages {
        let Some((Borders::Drawn { from_text, sides }, setup)) = page.id.rsplit_once("/page/").and_then(|(id, _)| by_section.get(id)) else { continue };
        let width = page.size.width as f64 / EMU_PER_PT;
        let height = page.size.height as f64 / EMU_PER_PT;
        page.primitives.extend(lines(width, height, *from_text, sides, setup));
    }
    Ok(())
}

/// The rectangles of a box of `sides` on a page of `width` by `height` pt (B3, B4, B5).
fn lines(width: f64, height: f64, from_text: bool, sides: &[Option<Line>; 4], setup: &PageSetup) -> Vec<Primitive> {
    // The thickness of each side (a double line is three widths) and where its outer edge is, from the page edge (pt).
    let thick = |k: usize| sides[k].as_ref().map_or(0.0, |line| if line.double { 3.0 * line.width } else { line.width });
    let margin = |emu: i64| emu as f64 / EMU_PER_PT;
    let space = |k: usize| sides[k].as_ref().map_or(0.0, |line| line.space);
    let outer = |k: usize| -> f64 {
        if from_text {
            let text = [margin(setup.margin_top), margin(setup.margin_left), margin(setup.margin_bottom), margin(setup.margin_right)][k];
            (text - space(k) - thick(k)).max(0.0)
        } else {
            space(k)
        }
    };
    // The box's outer edges: top, left, bottom, right in page coordinates.
    let (top, left, bottom, right) = (outer(0), outer(1), height - outer(2), width - outer(3));
    let mut shapes = Vec::new();
    let mut rect = |x0: f64, y0: f64, x1: f64, y1: f64, color: &str| {
        if x1 > x0 && y1 > y0 {
            let emu = |pt: f64| (pt * EMU_PER_PT).round() as i64;
            let bounds = Rect { x: emu(x0), y: emu(y0), width: emu(x1) - emu(x0), height: emu(y1) - emu(y0) };
            let style = Style { fill: color.to_string(), stroke: "none".into(), stroke_width: 0, ..Default::default() };
            shapes.push(Primitive::Shape { node_id: String::new(), bounds, shape: "rect".into(), style });
        }
    };
    // Ring `ring` (0 outer line, 1 gap, 2 inner line) of each side, inset by `ring` widths of the sides that meet it.
    for ring in 0..3 {
        for (k, line) in sides.iter().enumerate() {
            let Some(line) = line else { continue };
            if ring > 0 && !line.double {
                continue;
            }
            let color = if ring == 1 { "#FFFFFF" } else { line.color.as_str() };
            let inset = |j: usize| sides[j].as_ref().map_or(0.0, |other| if other.double { ring as f64 * other.width } else { 0.0 });
            let (t, l, b, r) = (top + inset(0), left + inset(1), bottom - inset(2), right - inset(3));
            let w = line.width;
            match k {
                0 => rect(l, t, r, t + w, color),
                1 => rect(l, t, l + w, b, color),
                2 => rect(l, b - w, r, b, color),
                _ => rect(r - w, t, r, b, color),
            }
        }
    }
    shapes
}
