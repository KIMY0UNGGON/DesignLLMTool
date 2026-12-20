//! Word's Insert > Text Box (records 433, 438), written into the package as the engine writes bookmarks (`bookmark.rs`): the
//! engine marks the place with a private-use character, writes the package, turns the mark into Word's run and reads the
//! document back. The layout draws the box (`drawing.rs`, a `wps` text box in the line or floating).
//!
//! Word 16 (Korean, measured 2026-12-20 in a document of compatibility mode 15 with tests/word-oracle/textbox_cases.py and
//! textbox_wrap_cases.py; analyses docs/office/word-text-box-insert.md and word-text-box-float.md): `Shapes.AddTextbox` writes
//! one run `w:rPr/w:noProof` + `mc:AlternateContent`. Its `mc:Choice Requires="wps"` holds a `w:drawing` with a `wps:wsp`
//! (`wps:cNvSpPr txBox="1"`, a rectangle, no fill, a 6350 EMU black line, `wps:txbx/w:txbxContent`, `wps:bodyPr` with Word's
//! insets and `a:noAutofit`), in a `wp:inline` (`wrapFormat.Type = wdWrapInline`) or a `wp:anchor` (distances 0 and 114300,
//! `relativeHeight` 251659264 and 1024 more for each further shape, `positionH` from the column and `positionV` from the
//! paragraph, `wp:wrapSquare wrapText="bothSides"`, `wp:wrapTopAndBottom` or `wp:wrapNone`, `behindDoc="1"` behind the text).
//! Its `mc:Fallback` holds the VML of the same box (`v:shape` of the `_x0000_t202` type, which the document's first box
//! declares, `o:spid` `_x0000_s1026` and up, the same `w:txbxContent`, `w10:wrap` for square and top-and-bottom and
//! `w10:anchorlock` in the line). Word's `o:gfxdata` (the DrawingML again, zipped) is optional and not written. With Track
//! Changes on (record 425) the run and the runs of the box's text are tracked insertions, in the line or floating.

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, TextBoxWrap, TextRange};
use designllm_package::xml as bx;
use designllm_package::Package;

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::{marked_bytes, with_document_part};
use crate::guard;
use crate::review::{highest_w_id, refuse_marker_text, replace_mark_tracked, replace_text_marks, story_parts, RANGE_START};
use crate::tree::{is_ns, Tree};
use crate::write;

const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const NS_V: &str = "urn:schemas-microsoft-com:vml";
const NS_O: &str = "urn:schemas-microsoft-com:office:office";
const NS_W10: &str = "urn:schemas-microsoft-com:office:word";
/// The `relativeHeight` of the first floating shape Word adds to a document.
const FIRST_RELATIVE_HEIGHT: i64 = 251_659_264;

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::InsertTextBox { paragraph_id, offset, text, width, height, wrap, left, top } = operation else {
        return Err(DltError::invalid(format!("{} is not a text box", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    let tracking = native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true);
    // Between 0.1 inch and the 22 inches Word takes for a shape.
    let size = 91_440..=20_116_800;
    if !size.contains(width) || !size.contains(height) {
        return Err(DltError::invalid("a text box is 0.1 to 22 inches wide and high"));
    }
    // Word's Layout dialog takes a position of -22 to 22 inches.
    let place = -20_116_800..=20_116_800;
    if !place.contains(left) || !place.contains(top) {
        return Err(DltError::invalid("a text box is placed within 22 inches of its column and paragraph"));
    }
    if wrap.is_none() && (*left != 0 || *top != 0) {
        return Err(DltError::invalid("a text box in the line (without wrap) has no left or top"));
    }
    let state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let range = TextRange { paragraph_id: paragraph_id.clone(), start: *offset, end: *offset };
    // The mark is placed with tracking off (`load_state`): it is not text of the document.
    let bytes = marked_bytes(engine, artifact, state, original, &[Operation::ReplaceText { range, text: RANGE_START.to_string() }], context)?;
    let package = guard::open_input_package(&bytes)?;
    let spid = next_spid(&package)?;
    let mut next_id = if tracking {
        let doc_part = write::main_document_part(&package)?;
        highest_w_id(&package, &story_parts(&package, &doc_part)?)? + 1
    } else {
        0
    };
    let rewritten = with_document_part(&bytes, |xml| {
        let declared = with_namespaces(xml)?;
        let numbers = Numbers::of(&declared, spid)?;
        let shape = Shape { width: *width, height: *height, wrap: *wrap, left: *left, top: *top };
        if !tracking {
            return replace_text_marks(&declared, &[(RANGE_START, text_box_run(&numbers, &shape, text, None)?)]);
        }
        // With Track Changes on (record 425, tests/word-oracle/tracked_insert_cases.py box and boxfloat) Word writes the box's
        // run inside a `w:ins` and the runs of each paragraph of its text inside a `w:ins` of their own, in the DrawingML and
        // again, with the next ids, in the VML fallback; the paragraph marks of the box are not tracked. A floating box is
        // written so as a box in the line is (boxfloat, record 438).
        let open = |id: &mut i64| {
            let ins = format!(r#"<w:ins w:id="{id}" w:author="{}" w:date="{}">"#, bx::escape_attr(crate::model::REVISION_AUTHOR)?, crate::model::now_utc());
            *id += 1;
            Ok::<_, DltError>(ins)
        };
        let outer = open(&mut next_id)?;
        let lines = text.split('\n').count();
        let choice = (0..lines).map(|_| open(&mut next_id)).collect::<DltResult<Vec<_>>>()?;
        let fallback = (0..lines).map(|_| open(&mut next_id)).collect::<DltResult<Vec<_>>>()?;
        let markup = format!("{outer}{}</w:ins>", text_box_run(&numbers, &shape, text, Some((&choice, &fallback)))?);
        replace_mark_tracked(&declared, RANGE_START, &markup, &mut next_id)
    })?;
    let next = engine.rebuild(artifact, &rewritten, "text box", context)?;
    Ok((next, vec![paragraph_id.clone()], Vec::new()))
}

/// The size (EMU), wrap and place (EMU from the column and the paragraph) of a new box.
struct Shape {
    width: i64,
    height: i64,
    wrap: Option<TextBoxWrap>,
    left: i64,
    top: i64,
}

/// The numbers a new box takes so that it shares none with the document: its `wp:docPr id` (one more than the document
/// part's highest), its `o:spid` (one more than the package's highest, `_x0000_s1026` first, as Word numbers), its
/// `relativeHeight` (1024 over the document part's highest), and whether the document part declares the VML text box type.
pub(crate) struct Numbers {
    pub(crate) id: u64,
    pub(crate) spid: u64,
    pub(crate) relative_height: i64,
    declares_type: bool,
}

impl Numbers {
    pub(crate) fn of(xml: &[u8], spid: u64) -> DltResult<Numbers> {
        let tree = Tree::parse(xml)?;
        let mut id = 0;
        let mut relative_height = None;
        let mut declares_type = false;
        for node in tree.root().descendants() {
            if is_ns(node, NS_WP, "docPr") {
                id = id.max(node.attribute("id").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0));
            }
            if is_ns(node, NS_WP, "anchor") {
                if let Some(height) = node.attribute("relativeHeight").and_then(|v| v.parse::<i64>().ok()) {
                    relative_height = Some(relative_height.map_or(height, |h: i64| h.max(height)));
                }
            }
            declares_type |= is_ns(node, NS_V, "shapetype") && node.attribute("id") == Some("_x0000_t202");
        }
        let relative_height = relative_height.map_or(FIRST_RELATIVE_HEIGHT, |h| h.saturating_add(1024).max(FIRST_RELATIVE_HEIGHT));
        Ok(Numbers { id: id + 1, spid, relative_height, declares_type })
    }
}

/// One more than the highest `o:spid` (`_x0000_sN`) of any part of the package, and at least 1026.
pub(crate) fn next_spid(package: &Package) -> DltResult<u64> {
    let mut highest = 1025;
    for name in package.names().iter().filter(|n| n.ends_with(".xml")) {
        let Ok(tree) = Tree::parse(package.part(name)?) else { continue };
        for node in tree.root().descendants() {
            if let Some(value) = node.attribute((NS_O, "spid")).and_then(|v| v.strip_prefix("_x0000_s")).and_then(|v| v.parse::<u64>().ok()) {
                highest = highest.max(value);
            }
        }
    }
    Ok(highest + 1)
}

/// A length in EMU as VML writes it: points, `0` for none.
pub(crate) fn vml_points(emu: i64) -> String {
    if emu == 0 {
        return "0".into();
    }
    let points = format!("{:.2}", emu as f64 / 12_700.0);
    format!("{}pt", points.trim_end_matches('0').trim_end_matches('.'))
}

/// The paragraphs of a box's text, one for each line; with Track Changes on `tracked` gives the start tag of the `w:ins` of
/// each line's run.
fn box_paragraphs(text: &str, tracked: Option<&[String]>) -> DltResult<String> {
    let mut paragraphs = String::new();
    for (k, line) in text.split('\n').enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            paragraphs.push_str("<w:p/>");
        } else {
            let run = format!("<w:r>{}</w:r>", write::text_markup(line)?);
            match tracked.and_then(|starts| starts.get(k)) {
                Some(start) => paragraphs.push_str(&format!("<w:p>{start}{run}</w:ins></w:p>")),
                None => paragraphs.push_str(&format!("<w:p>{run}</w:p>")),
            }
        }
    }
    Ok(paragraphs)
}

/// The run of a text box, as Word writes one. `tracked` gives the start tags of the `w:ins` of each line's run in the
/// DrawingML and in the VML fallback, with Track Changes on.
fn text_box_run(numbers: &Numbers, shape: &Shape, text: &str, tracked: Option<(&[String], &[String])>) -> DltResult<String> {
    let paragraphs = box_paragraphs(text, tracked.map(|(choice, _)| choice))?;
    let fallback_paragraphs = box_paragraphs(text, tracked.map(|(_, fallback)| fallback))?;
    let (w, h, id) = (shape.width, shape.height, numbers.id);
    let graphic = format!(
        concat!(
            r#"<wp:docPr id="{id}" name="Text Box {id}"/><wp:cNvGraphicFramePr/>"#,
            r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">"#,
            r#"<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
            r#"<a:noFill/><a:ln w="6350"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr>"#,
            r#"<wps:txbx><w:txbxContent>{paragraphs}</w:txbxContent></wps:txbx>"#,
            r#"<wps:bodyPr rot="0" spcFirstLastPara="0" vertOverflow="overflow" horzOverflow="overflow" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" numCol="1" spcCol="0" rtlCol="0" fromWordArt="0" anchor="t" anchorCtr="0" forceAA="0" compatLnSpc="1"><a:prstTxWarp prst="textNoShape"><a:avLst/></a:prstTxWarp><a:noAutofit/></wps:bodyPr>"#,
            r#"</wps:wsp></a:graphicData></a:graphic>"#
        ),
        w = w,
        h = h,
        id = id,
        paragraphs = paragraphs
    );
    let extent = format!(r#"<wp:extent cx="{w}" cy="{h}"/><wp:effectExtent l="0" t="0" r="19050" b="19050"/>"#);
    let size = format!("width:{};height:{}", vml_points(w), vml_points(h));
    let (drawing, style, vml_tail) = match shape.wrap {
        None => (
            format!(r#"<wp:inline distT="0" distB="0" distL="0" distR="0">{extent}{graphic}</wp:inline>"#),
            format!(
                "{size};visibility:visible;mso-wrap-style:square;mso-left-percent:-10001;mso-top-percent:-10001;mso-position-horizontal:absolute;mso-position-horizontal-relative:char;mso-position-vertical:absolute;mso-position-vertical-relative:line;mso-left-percent:-10001;mso-top-percent:-10001;v-text-anchor:top"
            ),
            "<w10:anchorlock/>",
        ),
        Some(wrap) => {
            let behind = wrap == TextBoxWrap::Behind;
            let relative_height = numbers.relative_height;
            let (wrap_element, vml_wrap) = match wrap {
                TextBoxWrap::Square => (r#"<wp:wrapSquare wrapText="bothSides"/>"#, r#"<w10:wrap type="square"/>"#),
                TextBoxWrap::TopAndBottom => ("<wp:wrapTopAndBottom/>", r#"<w10:wrap type="topAndBottom"/>"#),
                TextBoxWrap::InFront | TextBoxWrap::Behind => ("<wp:wrapNone/>", ""),
            };
            // Word's VML puts a box behind the text at a negative z-index (-251657216 for the first, relativeHeight 251659264).
            let z_index = if behind { -(relative_height - 2048) } else { relative_height };
            (
                format!(
                    concat!(
                        r#"<wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{rh}" behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1">"#,
                        r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>{left}</wp:posOffset></wp:positionH>"#,
                        r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>{top}</wp:posOffset></wp:positionV>{extent}{wrap}{graphic}</wp:anchor>"#
                    ),
                    rh = relative_height,
                    behind = u8::from(behind),
                    left = shape.left,
                    top = shape.top,
                    extent = extent,
                    wrap = wrap_element,
                    graphic = graphic
                ),
                format!(
                    "position:absolute;left:0;text-align:left;margin-left:{};margin-top:{};{size};z-index:{z_index};visibility:visible;mso-wrap-style:square;mso-wrap-distance-left:9pt;mso-wrap-distance-top:0;mso-wrap-distance-right:9pt;mso-wrap-distance-bottom:0;mso-position-horizontal:absolute;mso-position-horizontal-relative:text;mso-position-vertical:absolute;mso-position-vertical-relative:text;v-text-anchor:top",
                    vml_points(shape.left),
                    vml_points(shape.top)
                ),
                vml_wrap,
            )
        }
    };
    let shape_type = if numbers.declares_type {
        ""
    } else {
        r#"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#
    };
    Ok(format!(
        concat!(
            r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>{drawing}</w:drawing></mc:Choice>"#,
            r##"<mc:Fallback><w:pict>{shape_type}<v:shape id="Text Box {id}" o:spid="_x0000_s{spid}" type="#_x0000_t202" style="{style}" filled="f" strokeweight=".5pt">"##,
            r#"<v:fill o:detectmouseclick="t"/><v:textbox><w:txbxContent>{fallback_paragraphs}</w:txbxContent></v:textbox>{vml_tail}</v:shape></w:pict></mc:Fallback>"#,
            r#"</mc:AlternateContent></w:r>"#
        ),
        drawing = drawing,
        shape_type = shape_type,
        id = id,
        spid = numbers.spid,
        style = style,
        fallback_paragraphs = fallback_paragraphs,
        vml_tail = vml_tail
    ))
}

/// The document part `xml` with the `mc`, `wps`, `wp`, `v`, `o` and `w10` prefixes declared on its root, as Word declares them.
pub(crate) fn with_namespaces(xml: &[u8]) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let root = tree.root();
    let mut missing = String::new();
    for (prefix, uri) in [("mc", NS_MC), ("wps", NS_WPS), ("wp", NS_WP), ("v", NS_V), ("o", NS_O), ("w10", NS_W10)] {
        match root.lookup_namespace_uri(Some(prefix)) {
            Some(bound) if bound == uri => {}
            Some(other) => return Err(DltError::unsupported(format!("the document part binds the prefix {prefix} to {other}"))),
            None => missing.push_str(&format!(r#" xmlns:{prefix}="{uri}""#)),
        }
    }
    if missing.is_empty() {
        return Ok(xml.to_vec());
    }
    let span = tree.span(root);
    let end = bx::start_tag_end(xml, span.start)?;
    // Before the `>` (or `/>`) that ends the root's start tag.
    let at = if xml[..end].ends_with(b"/>") { end - 2 } else { end - 1 };
    bx::apply_checked(xml, vec![bx::insert_at(at, &missing)])
}
