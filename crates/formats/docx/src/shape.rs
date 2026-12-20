//! Word's Insert > Shapes for the gallery's rectangle, oval, line and arrow (record 470), written into the package as the text
//! boxes are (`text_box.rs`: a mark at the caret, the package written, the mark turned into Word's run, the document read
//! back). The layout draws the shape from its `wps:style` (`drawing.rs`).
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/shape_cases.py, analysis docs/office/word-shapes-insert.md):
//! `Shapes.AddShape` / `Shapes.AddLine` write one run `w:rPr/w:noProof` + `mc:AlternateContent`. The choice is a `wp:anchor`
//! in front of the text (`wp:wrapNone`, distances 0 and 114300, `relativeHeight` as the text boxes take it) named `직사각형 n`,
//! `타원 n` or `직선 연결선 n` (n the `wp:docPr id`), whose `wps:wsp` has no fill or line of its own but a `wps:style`: a
//! rectangle or oval `lnRef idx="2"` accent1 shade 50 %, `fillRef idx="1"` accent1, text centred (`anchor="ctr"`); a line
//! (`wps:cNvCnPr`, `prst="line"`) `lnRef idx="1"` accent1 and no fill, an arrow the same with `a:ln/a:tailEnd type="triangle"`.
//! The fallback is the VML `v:rect`, `v:oval` or `v:line` with Word's colours.

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, ShapeKind, TextRange};

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::{marked_bytes, with_document_part};
use crate::guard;
use crate::review::{refuse_marker_text, replace_text_marks, RANGE_START};
use crate::text_box::{next_spid, vml_points, with_namespaces, Numbers};

/// The distances from the text Word gives a new floating shape (as a text box, `text_box.rs`).
const ANCHOR_DISTANCES: &str = r#"distT="0" distB="0" distL="114300" distR="114300""#;

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::InsertShape { paragraph_id, offset, shape, width, height, left, top } = operation else {
        return Err(DltError::invalid(format!("{} is not a shape", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("insert_shape is not applied while Track Changes is on (not measured against Word)"));
    }
    // A rectangle or oval is 0.1 to 22 inches each way; a line may be flat (0) one way.
    let size = 0..=20_116_800;
    let least = if matches!(shape, ShapeKind::Line | ShapeKind::Arrow) { 0 } else { 91_440 };
    if !size.contains(width) || !size.contains(height) || *width < least || *height < least || (*width == 0 && *height == 0) {
        return Err(DltError::invalid("a shape is up to 22 inches wide and high, a rectangle or oval at least 0.1 inch, a line not a point"));
    }
    let place = -20_116_800..=20_116_800;
    if !place.contains(left) || !place.contains(top) {
        return Err(DltError::invalid("a shape is placed within 22 inches of its column and paragraph"));
    }
    let state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let range = TextRange { paragraph_id: paragraph_id.clone(), start: *offset, end: *offset };
    let bytes = marked_bytes(engine, artifact, state, original, &[Operation::ReplaceText { range, text: RANGE_START.to_string() }], context)?;
    let spid = next_spid(&guard::open_input_package(&bytes)?)?;
    let rewritten = with_document_part(&bytes, |xml| {
        let declared = with_namespaces(xml)?;
        let numbers = Numbers::of(&declared, spid)?;
        replace_text_marks(&declared, &[(RANGE_START, shape_run(&numbers, *shape, *width, *height, *left, *top))])
    })?;
    let next = engine.rebuild(artifact, &rewritten, "shape", context)?;
    Ok((next, vec![paragraph_id.clone()], Vec::new()))
}

/// The run of a shape, as Word writes one.
fn shape_run(numbers: &Numbers, shape: ShapeKind, width: i64, height: i64, left: i64, top: i64) -> String {
    let id = numbers.id;
    let rh = numbers.relative_height;
    let line = matches!(shape, ShapeKind::Line | ShapeKind::Arrow);
    let name = match shape {
        ShapeKind::Rectangle => "직사각형",
        ShapeKind::Ellipse => "타원",
        ShapeKind::Line | ShapeKind::Arrow => "직선 연결선",
    };
    let effect = if shape == ShapeKind::Arrow { r#"r="76200" b="57150""# } else { r#"r="19050" b="19050""# };
    let wsp = if line {
        let ln = if shape == ShapeKind::Arrow { r#"<a:ln><a:tailEnd type="triangle"/></a:ln>"# } else { "" };
        format!(
            concat!(
                r#"<wps:wsp><wps:cNvCnPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom>{ln}</wps:spPr>"#,
                r#"<wps:style><a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="0"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="tx1"/></a:fontRef></wps:style>"#,
                r#"<wps:bodyPr/></wps:wsp>"#
            ),
            w = width,
            h = height,
            ln = ln
        )
    } else {
        let geometry = if shape == ShapeKind::Ellipse { "ellipse" } else { "rect" };
        format!(
            concat!(
                r#"<wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom></wps:spPr>"#,
                r#"<wps:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></wps:style>"#,
                r#"<wps:bodyPr rot="0" spcFirstLastPara="0" vertOverflow="overflow" horzOverflow="overflow" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" numCol="1" spcCol="0" rtlCol="0" fromWordArt="0" anchor="ctr" anchorCtr="0" forceAA="0" compatLnSpc="1"><a:prstTxWarp prst="textNoShape"><a:avLst/></a:prstTxWarp><a:noAutofit/></wps:bodyPr></wps:wsp>"#
            ),
            w = width,
            h = height,
            geometry = geometry
        )
    };
    let choice = format!(
        concat!(
            r#"<wp:anchor {distances} simplePos="0" relativeHeight="{rh}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>"#,
            r#"<wp:positionH relativeFrom="column"><wp:posOffset>{left}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{top}</wp:posOffset></wp:positionV>"#,
            r#"<wp:extent cx="{w}" cy="{h}"/><wp:effectExtent l="0" t="0" {effect}/><wp:wrapNone/><wp:docPr id="{id}" name="{name} {id}"/><wp:cNvGraphicFramePr/>"#,
            r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">{wsp}</a:graphicData></a:graphic></wp:anchor>"#
        ),
        distances = ANCHOR_DISTANCES,
        rh = rh,
        left = left,
        top = top,
        w = width,
        h = height,
        effect = effect,
        id = id,
        name = name,
        wsp = wsp
    );
    let wrap_style = "visibility:visible;mso-wrap-style:square;mso-wrap-distance-left:9pt;mso-wrap-distance-top:0;mso-wrap-distance-right:9pt;mso-wrap-distance-bottom:0;mso-position-horizontal:absolute;mso-position-horizontal-relative:text;mso-position-vertical:absolute;mso-position-vertical-relative:text";
    let spid = numbers.spid;
    let vml = match shape {
        ShapeKind::Line | ShapeKind::Arrow => {
            let arrow = if shape == ShapeKind::Arrow { r#" endarrow="block""# } else { "" };
            format!(
                r##"<v:line id="{name} {id}" o:spid="_x0000_s{spid}" style="position:absolute;left:0;text-align:left;z-index:{rh};{wrap_style}" from="{x0},{y0}" to="{x1},{y1}" strokecolor="#4472c4 [3204]" strokeweight=".5pt"><v:stroke{arrow} joinstyle="miter"/></v:line>"##,
                x0 = vml_points(left),
                y0 = vml_points(top),
                x1 = vml_points(left + width),
                y1 = vml_points(top + height),
            )
        }
        ShapeKind::Rectangle | ShapeKind::Ellipse => {
            let (tag, inner) = if shape == ShapeKind::Ellipse { ("oval", r#"<v:stroke joinstyle="miter"/>"#) } else { ("rect", "") };
            let style = format!(
                "position:absolute;left:0;text-align:left;margin-left:{};margin-top:{};width:{};height:{};z-index:{rh};{wrap_style};v-text-anchor:middle",
                vml_points(left),
                vml_points(top),
                vml_points(width),
                vml_points(height)
            );
            let attributes = format!(r##"id="{name} {id}" o:spid="_x0000_s{spid}" style="{style}" fillcolor="#4472c4 [3204]" strokecolor="#1f3763 [1604]" strokeweight="1pt""##);
            if inner.is_empty() {
                format!("<v:{tag} {attributes}/>")
            } else {
                format!("<v:{tag} {attributes}>{inner}</v:{tag}>")
            }
        }
    };
    format!(r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>{choice}</w:drawing></mc:Choice><mc:Fallback><w:pict>{vml}</w:pict></mc:Fallback></mc:AlternateContent></w:r>"#)
}
