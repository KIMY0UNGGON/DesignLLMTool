//! New drawing objects: rectangles, ellipses, lines, arrows and text boxes, in the form Hangul reads (tests/hangul-oracle/drawing_objects.py)
//! and with the look of its own new objects: a black line of 0.12 mm and a white fill.
use designllm_contracts::{DltError, DltResult, Operation, ShapeKind, TextBoxWrap, EMU_PER_HWPUNIT};

use super::inline::{self, Side};
use super::Work;
use crate::diag;
use crate::xmlx::esc_text;

/// The largest side and offset of an object (EMU), 22 inches.
const MAX: i64 = 20_116_800;
/// The smallest side of an object with an area (EMU), 0.1 inch.
const MIN: i64 = 91_440;
/// The space between the line of a text box and its text (HWP units), 1 mm.
const TEXT_MARGIN: i64 = 283;
const IDENTITY: &str = r#"e1="1" e2="0" e3="0" e4="0" e5="1" e6="0""#;

/// The look and place of a new object, in HWP units. `place` is None for an object in the line of text.
struct Object<'a> {
    tag: &'static str,
    width: i64,
    height: i64,
    arrow: bool,
    text: Option<&'a str>,
    place: Option<(&'static str, i64, i64)>,
}

/// Puts the object of `InsertShape` or `InsertTextBox` before a character of a paragraph.
pub(super) fn insert(work: &mut Work<'_>, op: &Operation) -> DltResult<()> {
    let hu = |emu: i64| (emu as f64 / EMU_PER_HWPUNIT as f64).round() as i64;
    let sized = |min: i64, sides: [i64; 2]| sides.iter().all(|side| (min..=MAX).contains(side));
    let (paragraph_id, offset, object) = match op {
        Operation::InsertShape { paragraph_id, offset, shape, width, height, left, top } => {
            let (tag, line, arrow) = match shape {
                ShapeKind::Rectangle => ("rect", false, false),
                ShapeKind::Ellipse => ("ellipse", false, false),
                ShapeKind::Line => ("line", true, false),
                ShapeKind::Arrow => ("line", true, true),
                ShapeKind::RoundedRectangle
                | ShapeKind::Triangle
                | ShapeKind::Diamond
                | ShapeKind::RightArrow
                | ShapeKind::LeftArrow
                | ShapeKind::RectangleCallout
                | ShapeKind::Star5 => return Err(diag::unsupported("HWPX documents take the shapes rectangle, ellipse, line and arrow")),
            };
            if !sized(if line { 0 } else { MIN }, [*width, *height]) || (hu(*width), hu(*height)) == (0, 0) {
                return Err(DltError::invalid("a shape is 0.1 to 22 inches wide and high; a line may have no width or no height"));
            }
            check_offsets(*left, *top)?;
            let place = Some(("IN_FRONT_OF_TEXT", hu(*left), hu(*top)));
            (paragraph_id, *offset, Object { tag, width: hu(*width), height: hu(*height), arrow, text: None, place })
        }
        Operation::InsertTextBox { paragraph_id, offset, text, width, height, wrap, left, top } => {
            if !sized(MIN, [*width, *height]) {
                return Err(DltError::invalid("a text box is 0.1 to 22 inches wide and high"));
            }
            check_offsets(*left, *top)?;
            let wrap = wrap.as_ref().map(|wrap| match wrap {
                TextBoxWrap::Square => "SQUARE",
                TextBoxWrap::TopAndBottom => "TOP_AND_BOTTOM",
                TextBoxWrap::InFront => "IN_FRONT_OF_TEXT",
                TextBoxWrap::Behind => "BEHIND_TEXT",
            });
            if wrap.is_none() && (*left, *top) != (0, 0) {
                return Err(DltError::invalid("a text box in the line of text has no left or top: give wrap"));
            }
            let place = wrap.map(|wrap| (wrap, hu(*left), hu(*top)));
            (paragraph_id, *offset, Object { tag: "rect", width: hu(*width), height: hu(*height), arrow: false, text: Some(text), place })
        }
        other => return Err(DltError::invalid(format!("{} is not a new object", other.name()))),
    };
    let host = work.paragraph(paragraph_id)?;
    let markup = markup(work, &object)?;
    inline::insert(work, host, offset, Side::After, &markup)?;
    if object.place.is_none() {
        // The object is a character of the paragraph now.
        work.loose.insert(paragraph_id.clone());
    }
    work.touch(host.section, host.block);
    work.change(paragraph_id);
    Ok(())
}

fn check_offsets(left: i64, top: i64) -> DltResult<()> {
    if [left, top].iter().any(|offset| offset.abs() > MAX) {
        return Err(DltError::invalid("an object is at most 22 inches from its paragraph"));
    }
    Ok(())
}

fn markup(work: &mut Work<'_>, object: &Object<'_>) -> DltResult<String> {
    let Object { tag, width, height, arrow, text, place } = object;
    // Hangul divides by the sides of the box: it drops a flat or upright line in a box without height or width.
    let (w, h) = ((*width).max(1), (*height).max(1));
    let order = work.sections.iter().flat_map(|xml| xml.doc.descendants()).filter_map(|n| n.attribute("zOrder")?.parse::<i64>().ok()).max().map_or(0, |top| top + 1);
    let (id, instance) = (work.fresh_id(), work.fresh_id());
    let (attributes, geometry) = match *tag {
        "line" => (r#" isReverseHV="0""#, format!(r#"<hc:startPt x="0" y="0"/><hc:endPt x="{width}" y="{height}"/>"#)),
        "ellipse" => {
            let (x, y) = (w / 2, h / 2);
            let points = format!(
                r#"<hc:center x="{x}" y="{y}"/><hc:ax1 x="{w}" y="{y}"/><hc:ax2 x="{x}" y="0"/><hc:start1 x="0" y="0"/><hc:end1 x="{w}" y="{y}"/><hc:start2 x="{x}" y="{h}"/><hc:end2 x="{x}" y="{h}"/>"#
            );
            (r#" intervalDirty="0" hasArcPr="0" arcType="NORMAL""#, points)
        }
        _ => (r#" ratio="0""#, format!(r#"<hc:pt0 x="0" y="0"/><hc:pt1 x="{w}" y="0"/><hc:pt2 x="{w}" y="{h}"/><hc:pt3 x="0" y="{h}"/>"#)),
    };
    let fill = if *tag == "line" { "" } else { r##"<hc:fillBrush><hc:winBrush faceColor="#FFFFFF" hatchColor="#000000" alpha="0"/></hc:fillBrush>"## };
    let draw_text = match text {
        Some(text) => {
            let style = work.loaded.header.default_style().map_or((0, 0, 0), |style| (style.para_pr, style.id, style.char_pr));
            let mut paragraphs = String::new();
            for line in text.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line);
                if line.contains(['\t', '\r']) {
                    return Err(diag::unsupported("the text of a new text box cannot have tabs"));
                }
                let content = if line.is_empty() { String::new() } else { format!("<hp:t>{}</hp:t>", esc_text(line).map_err(diag::unsupported)?) };
                paragraphs.push_str(&inline::paragraph(0, style, &content));
            }
            format!(
                r#"<hp:drawText lastWidth="{w}" name="" editable="0"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{paragraphs}</hp:subList><hp:textMargin left="{TEXT_MARGIN}" right="{TEXT_MARGIN}" top="{TEXT_MARGIN}" bottom="{TEXT_MARGIN}"/></hp:drawText>"#
            )
        }
        None => String::new(),
    };
    let wrap = place.map_or("TOP_AND_BOTTOM", |(wrap, ..)| wrap);
    let position = match place {
        // A negative offset is written as an unsigned number of 32 bits.
        Some((_, left, top)) => format!(
            r#"treatAsChar="0" affectLSpacing="0" flowWithText="0" allowOverlap="1" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="{}" horzOffset="{}""#,
            *top as i32 as u32, *left as i32 as u32
        ),
        None => r#"treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="PARA" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0""#.to_string(),
    };
    let tail = if *arrow { "ARROW" } else { "NORMAL" };
    Ok(format!(
        concat!(
            r#"<hp:{tag} id="{id}" zOrder="{order}" numberingType="PICTURE" textWrap="{wrap}" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" href="" groupLevel="0" instid="{instance}"{attributes}>"#,
            r#"<hp:offset x="0" y="0"/><hp:orgSz width="{w}" height="{h}"/><hp:curSz width="0" height="0"/><hp:flip horizontal="0" vertical="0"/>"#,
            r#"<hp:rotationInfo angle="0" centerX="{x}" centerY="{y}" rotateimage="1"/>"#,
            r#"<hp:renderingInfo><hc:transMatrix {IDENTITY}/><hc:scaMatrix {IDENTITY}/><hc:rotMatrix {IDENTITY}/></hp:renderingInfo>"#,
            r##"<hp:lineShape color="#000000" width="33" style="SOLID" endCap="FLAT" headStyle="NORMAL" tailStyle="{tail}" headfill="1" tailfill="1" headSz="MEDIUM_MEDIUM" tailSz="MEDIUM_MEDIUM" outlineStyle="NORMAL" alpha="0"/>"##,
            r##"{fill}<hp:shadow type="NONE" color="#B2B2B2" offsetX="0" offsetY="0" alpha="0"/>{draw_text}{geometry}"##,
            r#"<hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos {position}/><hp:outMargin left="0" right="0" top="0" bottom="0"/></hp:{tag}>"#
        ),
        tag = tag, id = id, order = order, wrap = wrap, instance = instance, attributes = attributes, w = w, h = h, x = w / 2, y = h / 2,
        IDENTITY = IDENTITY, tail = tail, fill = fill, draw_text = draw_text, geometry = geometry, position = position
    ))
}
