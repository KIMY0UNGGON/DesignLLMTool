//! Word's Insert > Shapes for shapes of the gallery (record 470), written into the package as the text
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

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, PathCommand, Primitive, Rect, Style, TextRange};

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::{marked_bytes, with_document_part};
use crate::guard;
use crate::review::{refuse_marker_text, replace_text_marks, RANGE_START};
use crate::text_box::{next_spid, vml_points, with_namespaces, Numbers};

/// A closed shape of the gallery: the name it has in the operation (`ShapeKind`), its `a:prstGeom`, the name Word gives it, the
/// room its outline takes around it (`wp:effectExtent`, measured at 144 x 72 pt) and its VML.
struct Preset {
    kind: &'static str,
    geometry: &'static str,
    name: &'static str,
    effect: &'static str,
    vml: Vml,
}

/// How the VML fallback draws a shape.
enum Vml {
    /// An element of its own (`v:rect`), with attributes and content of its own.
    Element(&'static str, &'static str, &'static str),
    /// A `v:shape` of the shape type `_x0000_tN`, declared once in the document part.
    Type(u32, &'static str),
    /// A `v:shape` with the outline of its preset geometry.
    Path,
}

const MITER: &str = r#"<v:stroke joinstyle="miter"/>"#;

/// Word 16 (Korean, measured 2026-12-20 and 2026-12-25 with `word-oracle/preset_shape_cases.py`), by the wire names of `ShapeKind`.
const PRESETS: [Preset; 9] = [
    Preset { kind: "rectangle", geometry: "rect", name: "직사각형", effect: r#"l="0" t="0" r="19050" b="19050""#, vml: Vml::Element("rect", "", "") },
    Preset { kind: "ellipse", geometry: "ellipse", name: "타원", effect: r#"l="0" t="0" r="19050" b="19050""#, vml: Vml::Element("oval", "", MITER) },
    Preset { kind: "rounded_rectangle", geometry: "roundRect", name: "사각형: 둥근 모서리", effect: r#"l="0" t="0" r="19050" b="19050""#, vml: Vml::Element("roundrect", r#" arcsize="10923f""#, MITER) },
    Preset {
        kind: "triangle",
        geometry: "triangle",
        name: "이등변 삼각형",
        effect: r#"l="19050" t="19050" r="38100" b="19050""#,
        vml: Vml::Type(5, r##"<v:shapetype id="_x0000_t5" coordsize="21600,21600" o:spt="5" adj="10800" path="m@0,l,21600r21600,xe"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="val #0"/><v:f eqn="prod #0 1 2"/><v:f eqn="sum @1 10800 0"/></v:formulas><v:path gradientshapeok="t" o:connecttype="custom" o:connectlocs="@0,0;@1,10800;0,21600;10800,21600;21600,21600;@2,10800" textboxrect="0,10800,10800,18000;5400,10800,16200,18000;10800,10800,21600,18000;0,7200,7200,21600;7200,7200,14400,21600;14400,7200,21600,21600"/><v:handles><v:h position="#0,topLeft" xrange="0,21600"/></v:handles></v:shapetype>"##),
    },
    Preset {
        kind: "diamond",
        geometry: "diamond",
        name: "다이아몬드",
        effect: r#"l="19050" t="19050" r="19050" b="38100""#,
        vml: Vml::Type(4, r##"<v:shapetype id="_x0000_t4" coordsize="21600,21600" o:spt="4" path="m10800,l,10800,10800,21600,21600,10800xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect" textboxrect="5400,5400,16200,16200"/></v:shapetype>"##),
    },
    Preset {
        kind: "right_arrow",
        geometry: "rightArrow",
        name: "화살표: 오른쪽",
        effect: r#"l="0" t="19050" r="38100" b="38100""#,
        vml: Vml::Type(13, r##"<v:shapetype id="_x0000_t13" coordsize="21600,21600" o:spt="13" adj="16200,5400" path="m@0,l@0@1,0@1,0@2@0@2@0,21600,21600,10800xe"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="val #0"/><v:f eqn="val #1"/><v:f eqn="sum height 0 #1"/><v:f eqn="sum 10800 0 #1"/><v:f eqn="sum width 0 #0"/><v:f eqn="prod @4 @3 10800"/><v:f eqn="sum width 0 @5"/></v:formulas><v:path o:connecttype="custom" o:connectlocs="@0,0;0,10800;@0,21600;21600,10800" o:connectangles="270,180,90,0" textboxrect="0,@1,@6,@2"/><v:handles><v:h position="#0,#1" xrange="0,21600" yrange="0,10800"/></v:handles></v:shapetype>"##),
    },
    Preset {
        kind: "left_arrow",
        geometry: "leftArrow",
        name: "화살표: 왼쪽",
        effect: r#"l="19050" t="19050" r="19050" b="38100""#,
        vml: Vml::Type(66, r##"<v:shapetype id="_x0000_t66" coordsize="21600,21600" o:spt="66" adj="5400,5400" path="m@0,l@0@1,21600@1,21600@2@0@2@0,21600,,10800xe"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="val #0"/><v:f eqn="val #1"/><v:f eqn="sum 21600 0 #1"/><v:f eqn="prod #0 #1 10800"/><v:f eqn="sum #0 0 @3"/></v:formulas><v:path o:connecttype="custom" o:connectlocs="@0,0;0,10800;@0,21600;21600,10800" o:connectangles="270,180,90,0" textboxrect="@4,@1,21600,@2"/><v:handles><v:h position="#0,#1" xrange="0,21600" yrange="0,10800"/></v:handles></v:shapetype>"##),
    },
    Preset {
        kind: "rectangle_callout",
        geometry: "wedgeRectCallout",
        name: "말풍선: 사각형",
        effect: r#"l="0" t="0" r="19050" b="152400""#,
        vml: Vml::Type(61, r##"<v:shapetype id="_x0000_t61" coordsize="21600,21600" o:spt="61" adj="1350,25920" path="m,l0@8@12@24,0@9,,21600@6,21600@15@27@7,21600,21600,21600,21600@9@18@30,21600@8,21600,0@7,0@21@33@6,xe"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="sum 10800 0 #0"/><v:f eqn="sum 10800 0 #1"/><v:f eqn="sum #0 0 #1"/><v:f eqn="sum @0 @1 0"/><v:f eqn="sum 21600 0 #0"/><v:f eqn="sum 21600 0 #1"/><v:f eqn="if @0 3600 12600"/><v:f eqn="if @0 9000 18000"/><v:f eqn="if @1 3600 12600"/><v:f eqn="if @1 9000 18000"/><v:f eqn="if @2 0 #0"/><v:f eqn="if @3 @10 0"/><v:f eqn="if #0 0 @11"/><v:f eqn="if @2 @6 #0"/><v:f eqn="if @3 @6 @13"/><v:f eqn="if @5 @6 @14"/><v:f eqn="if @2 #0 21600"/><v:f eqn="if @3 21600 @16"/><v:f eqn="if @4 21600 @17"/><v:f eqn="if @2 #0 @6"/><v:f eqn="if @3 @19 @6"/><v:f eqn="if #1 @6 @20"/><v:f eqn="if @2 @8 #1"/><v:f eqn="if @3 @22 @8"/><v:f eqn="if #0 @8 @23"/><v:f eqn="if @2 21600 #1"/><v:f eqn="if @3 21600 @25"/><v:f eqn="if @5 21600 @26"/><v:f eqn="if @2 #1 @8"/><v:f eqn="if @3 @8 @28"/><v:f eqn="if @4 @8 @29"/><v:f eqn="if @2 #1 0"/><v:f eqn="if @3 @31 0"/><v:f eqn="if #1 0 @32"/><v:f eqn="val #0"/><v:f eqn="val #1"/></v:formulas><v:path o:connecttype="custom" o:connectlocs="10800,0;0,10800;10800,21600;21600,10800;@34,@35"/><v:handles><v:h position="#0,#1"/></v:handles></v:shapetype>"##),
    },
    Preset { kind: "star5", geometry: "star5", name: "별: 꼭짓점 5개", effect: r#"l="38100" t="19050" r="0" b="38100""#, vml: Vml::Path },
];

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
    let kind = serde_json::to_value(shape).map_err(|e| DltError::invalid(e.to_string()))?;
    let kind = kind.as_str().unwrap_or_default();
    let at = Place { paragraph_id, offset: *offset, width: *width, height: *height, left: *left, top: *top };
    insert(engine, artifact, original, kind, &at, context)
}

/// Where a shape goes and how large it is (EMU).
pub(crate) struct Place<'a> {
    pub(crate) paragraph_id: &'a Id,
    pub(crate) offset: u32,
    pub(crate) width: i64,
    pub(crate) height: i64,
    pub(crate) left: i64,
    pub(crate) top: i64,
}

/// Inserts the shape `kind` (a name of `ShapeKind`).
pub(crate) fn insert(engine: &DocxEngine, artifact: &Artifact, original: &Original, kind: &str, at: &Place<'_>, context: &EngineContext<'_>) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Place { paragraph_id, offset, width, height, left, top } = at;
    let shape = match kind {
        "line" => Shape::Line { arrow: false },
        "arrow" => Shape::Line { arrow: true },
        _ => Shape::Closed(PRESETS.iter().find(|preset| preset.kind == kind).ok_or_else(|| DltError::unsupported(format!("the shape {kind} is not inserted in DOCX")))?),
    };
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported("insert_shape is not applied while Track Changes is on (not measured against Word)"));
    }
    // A rectangle or oval is 0.1 to 22 inches each way; a line may be flat (0) one way.
    let size = 0..=20_116_800;
    let least = if matches!(shape, Shape::Line { .. }) { 0 } else { 91_440 };
    if !size.contains(width) || !size.contains(height) || *width < least || *height < least || (*width == 0 && *height == 0) {
        return Err(DltError::invalid("a shape is up to 22 inches wide and high, a rectangle or oval at least 0.1 inch, a line not a point"));
    }
    let place = -20_116_800..=20_116_800;
    if !place.contains(left) || !place.contains(top) {
        return Err(DltError::invalid("a shape is placed within 22 inches of its column and paragraph"));
    }
    let state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let range = TextRange { paragraph_id: (*paragraph_id).clone(), start: *offset, end: *offset };
    let bytes = marked_bytes(engine, artifact, state, original, &[Operation::ReplaceText { range, text: RANGE_START.to_string() }], context)?;
    let spid = next_spid(&guard::open_input_package(&bytes)?)?;
    let rewritten = with_document_part(&bytes, |xml| {
        let declared = with_namespaces(xml)?;
        let numbers = Numbers::of(&declared, spid)?;
        replace_text_marks(&declared, &[(RANGE_START, shape_run(&numbers, &shape, &declared, at)?)])
    })?;
    let next = engine.rebuild(artifact, &rewritten, "shape", context)?;
    Ok((next, vec![(*paragraph_id).clone()], Vec::new()))
}

enum Shape {
    Line { arrow: bool },
    Closed(&'static Preset),
}

/// The run of a shape, as Word writes one, for the document part `document`.
fn shape_run(numbers: &Numbers, shape: &Shape, document: &[u8], at: &Place<'_>) -> DltResult<String> {
    let Place { width, height, left, top, .. } = *at;
    let id = numbers.id;
    let rh = numbers.relative_height;
    let (name, effect) = match shape {
        Shape::Closed(preset) => (preset.name, preset.effect),
        Shape::Line { arrow: false } => ("직선 연결선", r#"l="0" t="0" r="19050" b="19050""#),
        Shape::Line { arrow: true } => ("직선 연결선", r#"l="0" t="0" r="76200" b="57150""#),
    };
    let wsp = match shape {
        Shape::Line { arrow } => {
        let ln = if *arrow { r#"<a:ln><a:tailEnd type="triangle"/></a:ln>"# } else { "" };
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
        }
        Shape::Closed(preset) => {
        let geometry = preset.geometry;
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
        }
    };
    let choice = format!(
        concat!(
            r#"<wp:anchor {distances} simplePos="0" relativeHeight="{rh}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>"#,
            r#"<wp:positionH relativeFrom="column"><wp:posOffset>{left}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{top}</wp:posOffset></wp:positionV>"#,
            r#"<wp:extent cx="{w}" cy="{h}"/><wp:effectExtent {effect}/><wp:wrapNone/><wp:docPr id="{id}" name="{name} {id}"/><wp:cNvGraphicFramePr/>"#,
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
        Shape::Line { arrow } => {
            let arrow = if *arrow { r#" endarrow="block""# } else { "" };
            format!(
                r##"<v:line id="{name} {id}" o:spid="_x0000_s{spid}" style="position:absolute;left:0;text-align:left;z-index:{rh};{wrap_style}" from="{x0},{y0}" to="{x1},{y1}" strokecolor="#4472c4 [3204]" strokeweight=".5pt"><v:stroke{arrow} joinstyle="miter"/></v:line>"##,
                x0 = vml_points(left),
                y0 = vml_points(top),
                x1 = vml_points(left + width),
                y1 = vml_points(top + height),
            )
        }
        Shape::Closed(preset) => {
            let style = format!(
                "position:absolute;left:0;text-align:left;margin-left:{};margin-top:{};width:{};height:{};z-index:{rh};{wrap_style};v-text-anchor:middle",
                vml_points(left),
                vml_points(top),
                vml_points(width),
                vml_points(height)
            );
            let attributes = format!(r##"id="{name} {id}" o:spid="_x0000_s{spid}" style="{style}" fillcolor="#4472c4 [3204]" strokecolor="#1f3763 [1604]" strokeweight="1pt""##);
            match &preset.vml {
                Vml::Element(tag, own, "") => format!("<v:{tag} {attributes}{own}/>"),
                Vml::Element(tag, own, inner) => format!("<v:{tag} {attributes}{own}>{inner}</v:{tag}>"),
                Vml::Type(number, declaration) => {
                    let known = String::from_utf8_lossy(document).contains(&format!(r#"id="_x0000_t{number}""#));
                    let declaration = if known { "" } else { declaration };
                    format!(r##"{declaration}<v:shape type="#_x0000_t{number}" {attributes}{}/>"##, adjustment(preset.geometry, width, height))
                }
                Vml::Path => format!(r#"<v:shape {attributes} coordsize="{width},{height}" path="{}">{MITER}<v:path arrowok="t"/></v:shape>"#, outline(preset.geometry, width, height)?),
            }
        }
    };
    Ok(format!(r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>{choice}</w:drawing></mc:Choice><mc:Fallback><w:pict>{vml}</w:pict></mc:Fallback></mc:AlternateContent></w:r>"#))
}

/// The `adj` of the VML shape type where the preset's own adjust values give another than the type's default. DrawingML measures
/// an arrow's head by the shorter side (half of it), VML by the width.
fn adjustment(geometry: &str, width: i64, height: i64) -> String {
    let head = 10_800 * width.min(height) / width.max(1);
    match geometry {
        "rightArrow" if head != 5_400 => format!(r#" adj="{}""#, 21_600 - head),
        "leftArrow" if head != 5_400 => format!(r#" adj="{head}""#),
        "wedgeRectCallout" => r#" adj="6300,24300""#.into(),
        _ => String::new(),
    }
}

/// The VML path of a preset shape's outline, in EMU.
fn outline(geometry: &str, width: i64, height: i64) -> DltResult<String> {
    let bounds = Rect { x: 0, y: 0, width, height };
    let paths = designllm_render::preset_shape("", bounds, geometry, &[], &Style::default()).unwrap_or_default();
    let [Primitive::Path { path, .. }] = paths.as_slice() else { return Err(DltError::unsupported(format!("the shape {geometry} has no outline of straight lines"))) };
    let mut out = String::new();
    for command in &path.commands {
        match command {
            PathCommand::MoveTo { x, y } => out.push_str(&format!("m{x},{y}")),
            PathCommand::LineTo { x, y } => out.push_str(&format!("l{x},{y}")),
            PathCommand::Close => out.push('x'),
            PathCommand::CubicTo { .. } => return Err(DltError::unsupported(format!("the shape {geometry} has no outline of straight lines"))),
        }
    }
    out.push('e');
    Ok(out)
}
