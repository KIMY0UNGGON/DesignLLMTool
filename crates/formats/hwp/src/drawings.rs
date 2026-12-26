//! The drawing objects (`gso` controls but pictures) of a native document for the layout: shapes, text boxes, groups and captions
//! (bugs/hangul-drawing-objects-not-drawn.md). The rules are those of HWPX: Hangul draws the 24 measured files the same after it saved
//! them as HWP (docs/office/hangul-drawing-objects-model.md §4.5).
//!
//! An object that is treated as a character is an atom of its paragraph, any other one a block beside it; both stay read-only.
use std::cell::Cell;

use designllm_contracts::{AssetRef, AssetStore, DltResult, EngineContext, Id, LineEnd, Primitive, Rect, StrokeDash, Style, EMU_PER_HWPUNIT, EMU_PER_PT};
use designllm_flow::drawings::{draw_outline, Affine, CaptionSide, Fill, GradientKind, HangulShape, Outline, Pen, ShapeCaption, ShapePart, TextPlace};
use designllm_flow::page_stories::Story;
use designllm_flow::{HangulAlign, HangulAxis, HangulFloat, HangulFrom, HangulLayout, HangulSplit, HangulWrap, WrapSides};
use rhwp::model::control::Control;
use rhwp::model::document::Document;
use rhwp::model::image::Picture;
use rhwp::model::paragraph::Paragraph;
use rhwp::model::shape::{Caption, CaptionDirection, CommonObjAttr, DrawingObjAttr, HorzAlign, HorzRelTo, ShapeComponentAttr, ShapeObject, SizeCriterion, TextFlow, TextWrap, VertAlign, VertRelTo};
use rhwp::model::style::HeadType;
use rhwp::model::table::VerticalAlign;
use rhwp::model::Point;

use crate::project::{color_hex, hu};
use crate::{bin_data, project, stories, IdMap, LocKind};

/// Lays out the drawing objects of `paragraphs` (at `path`) and of the tables in them, for the blocks and atoms `ids` names.
pub(crate) fn lay(document: &Document, paragraphs: &[Paragraph], path: &[usize], ids: &IdMap, memo: &bin_data::Memo, context: &EngineContext<'_>, hangul: &mut HangulLayout) -> DltResult<()> {
    for (index, paragraph) in paragraphs.iter().enumerate() {
        let path = [path, &[index]].concat();
        for (k, control) in paragraph.controls.iter().enumerate() {
            let at = [&path[..], &[k]].concat();
            match control {
                Control::Table(table) => {
                    for (c, cell) in table.cells.iter().enumerate() {
                        lay(document, &cell.paragraphs, &[&at[..], &[c]].concat(), ids, memo, context, hangul)?;
                    }
                }
                Control::Shape(shape) => {
                    let inline = shape.common().treat_as_char;
                    let Some(id) = ids.id_at(if inline { LocKind::Atom } else { LocKind::Opaque }, &at) else { continue };
                    let reader = Reader { document, store: Some((context.assets, memo)), path: &at, parts: Cell::new(0) };
                    let shape_of = match reader.shape(shape, id)? {
                        Some((shape, _)) => shape,
                        None if inline => placeholder(shape.common(), id),
                        None => continue,
                    };
                    if !inline {
                        let host = ids.id_at(LocKind::Paragraph, &path).zip(floating(paragraph, k, shape.common()));
                        if let Some((host, float)) = host {
                            hangul.floats.insert(id.clone(), HangulFloat { host: host.clone(), ..float });
                        }
                    }
                    hangul.drawings.insert(id.clone(), shape_of.lay(context)?);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Whether the object is drawn as Hangul draws it: one with a part that is not measured is a loss.
pub(crate) fn drawn_whole(document: &Document, shape: &ShapeObject) -> bool {
    let reader = Reader { document, store: None, path: &[], parts: Cell::new(0) };
    reader.shape(shape, &Id::new()).is_ok_and(|shape| shape.is_some_and(|(_, whole)| whole))
}

/// The place of the floating object `control` of `paragraph`. None for a kind of place that is not measured
/// (docs/office/hangul-floating-objects-model.md §4): such an object is shown in text order.
fn floating(paragraph: &Paragraph, control: usize, common: &CommonObjAttr) -> Option<HangulFloat> {
    let before = paragraph.control_text_positions().get(control).copied().unwrap_or(0).min(paragraph.text.chars().count());
    let atoms = project::atoms_of(paragraph).iter().filter(|(_, k)| *k < control).count();
    let offset = |value: u32| i64::from(value as i32) * EMU_PER_HWPUNIT;
    let vertical = match common.vert_rel_to { VertRelTo::Paper => HangulFrom::Paper, VertRelTo::Page => HangulFrom::Page, VertRelTo::Para => HangulFrom::Para };
    let horizontal = match common.horz_rel_to {
        HorzRelTo::Paper => HangulFrom::Paper,
        HorzRelTo::Page => HangulFrom::Page,
        HorzRelTo::Column => HangulFrom::Column,
        HorzRelTo::Para => HangulFrom::Para,
    };
    let down = match common.vert_align { VertAlign::Top => HangulAlign::Start, VertAlign::Center => HangulAlign::Center, VertAlign::Bottom => HangulAlign::End, _ => return None };
    let across = match common.horz_align { HorzAlign::Left => HangulAlign::Start, HorzAlign::Center => HangulAlign::Center, HorzAlign::Right => HangulAlign::End, _ => return None };
    let wrap = match common.text_wrap {
        TextWrap::TopAndBottom => HangulWrap::TopAndBottom,
        TextWrap::Square => HangulWrap::Square(match common.text_flow {
            TextFlow::LeftOnly => WrapSides::Left,
            TextFlow::RightOnly => WrapSides::Right,
            TextFlow::LargestOnly => WrapSides::Largest,
            TextFlow::BothSides => WrapSides::Both,
        }),
        TextWrap::InFrontOfText => HangulWrap::InFront,
        TextWrap::BehindText => HangulWrap::Behind,
        _ => return None,
    };
    Some(HangulFloat {
        host: Id::new(),
        at: u32::try_from(before + atoms).ok()?,
        nth: u32::try_from(control).ok()?,
        order: i64::from(common.z_order),
        wrap,
        vertical: HangulAxis { from: vertical, align: down, offset: offset(common.vertical_offset) },
        horizontal: HangulAxis { from: horizontal, align: across, offset: offset(common.horizontal_offset) },
        margin: outer_margin(common),
        flow_with_text: common.flow_with_text,
        allow_overlap: common.allow_overlap,
        split: HangulSplit::Whole,
        header_rows: 0,
    })
}

fn outer_margin(common: &CommonObjAttr) -> [i64; 4] {
    [common.margin.left, common.margin.top, common.margin.right, common.margin.bottom].map(|side| hu(i64::from(side)))
}

/// The box of an object that is not drawn, in its line of text.
fn placeholder(common: &CommonObjAttr, id: &Id) -> HangulShape {
    let (width, height) = (hu(i64::from(common.width)), hu(i64::from(common.height)));
    let style = Style { fill: "none".into(), stroke: "#9AA3AF".into(), stroke_width: EMU_PER_PT / 2, ..Style::default() };
    let frame = Primitive::Shape { node_id: id.clone(), bounds: Rect { x: 0, y: 0, width: width.max(1), height: height.max(1) }, shape: "rect".into(), style };
    HangulShape { width, height, margin: outer_margin(common), parts: vec![ShapePart::Drawn(frame)], grows: false, caption: None, placeholder: true }
}

struct Reader<'a> {
    document: &'a Document,
    /// None to ask only whether an object is drawn whole: pictures and texts are not read then.
    store: Option<(&'a dyn AssetStore, &'a bin_data::Memo)>,
    /// The path of the object, and how many of its texts are read: each is a control of its own to the ids.
    path: &'a [usize],
    parts: Cell<usize>,
}

impl Reader<'_> {
    /// The object and whether every part of it is drawn as Hangul draws it; `None` when it is not drawn at all.
    fn shape(&self, shape: &ShapeObject, id: &Id) -> DltResult<Option<(HangulShape, bool)>> {
        let common = shape.common();
        let mut boxes = Vec::new();
        leaves(shape, &mut |attr| boxes.push(matrices(attr).bounds(own_size(attr))));
        let (width, height) = match (common.width_criterion, common.height_criterion) {
            (SizeCriterion::Absolute, SizeCriterion::Absolute) => (hu(i64::from(common.width)), hu(i64::from(common.height))),
            // The size is a share of the page: the box is that of the object as it is turned.
            _ => {
                let own = shape.shape_attr();
                let turned = matrices(own).bounds(own_size(own));
                (turned.width, turned.height)
            }
        };
        let fit = Affine::fitting(boxes, width, height);
        let (mut parts, mut whole) = (Vec::new(), true);
        self.read(shape, id, &fit, &mut parts, &mut whole)?;
        if parts.is_empty() {
            return Ok(None);
        }
        let caption = match shape {
            ShapeObject::Group(group) => group.caption.as_ref(),
            other => other.drawing().and_then(|drawing| drawing.caption.as_ref()),
        };
        let caption = caption.map(|caption| self.caption(caption, &mut whole)).transpose()?;
        let margin = if common.treat_as_char { outer_margin(common) } else { [0; 4] };
        Ok(Some((HangulShape { width, height, margin, parts, grows: !matches!(shape, ShapeObject::Group(_)), caption, placeholder: false }, whole)))
    }

    fn read(&self, shape: &ShapeObject, id: &Id, fit: &Affine, parts: &mut Vec<ShapePart>, whole: &mut bool) -> DltResult<()> {
        let point = |p: &Point| (f64::from(p.x), f64::from(p.y));
        let outline = match shape {
            ShapeObject::Group(group) => return group.children.iter().try_for_each(|child| self.read(child, id, fit, parts, whole)),
            ShapeObject::Picture(picture) => {
                *whole &= self.picture(picture, id, fit, parts)?;
                return Ok(());
            }
            ShapeObject::Rectangle(rect) => {
                // A percentage. Hangul leaves any byte here for a rectangle without one, and draws it square: seen with 64, 153, 221 and 248.
                *whole &= matches!(rect.round_rate, 0 | 64..);
                Some(Outline::Rect)
            }
            // Bit 1: the ellipse was made an arc.
            ShapeObject::Ellipse(ellipse) => (ellipse.attr & 2 == 0).then_some(Outline::Ellipse),
            ShapeObject::Polygon(polygon) => Some(Outline::Polygon(polygon.points.iter().map(point).collect())),
            ShapeObject::Arc(arc) if arc.arc_type == 1 => Some(Outline::quarter(point(&arc.center), point(&arc.axis1), point(&arc.axis2))),
            ShapeObject::Line(line) if line.connector.as_ref().is_none_or(|c| !c.link_type.is_stroke() && !c.link_type.is_arc()) => Some(Outline::Line(point(&line.start), point(&line.end))),
            _ => None,
        };
        let (Some(outline), Some(drawing)) = (outline, shape.drawing()) else {
            *whole = false;
            return Ok(());
        };
        let (size, place) = (own_size(&drawing.shape_attr), fit.after(&matrices(&drawing.shape_attr)));
        *whole &= drawing.shadow_type == 0;
        let fill = fill(drawing, whole);
        parts.extend(draw_outline(id, &outline, size, &place, &fill, pen(drawing).as_ref()).into_iter().map(ShapePart::Drawn));
        if let Some(text) = &drawing.text_box {
            let margin = [text.margin_left, text.margin_top, text.margin_right, text.margin_bottom].map(|side| hu(i64::from(side)));
            let turned = match text.vertical_align { VerticalAlign::Top => TextPlace::Top, VerticalAlign::Center => TextPlace::Center, VerticalAlign::Bottom => TextPlace::Bottom };
            let story = Box::new(self.story(&text.paragraphs, whole)?);
            parts.push(ShapePart::Text { area: place.bounds(size), margin, place: turned, story });
        }
        Ok(())
    }

    fn picture(&self, picture: &Picture, id: &Id, fit: &Affine, parts: &mut Vec<ShapePart>) -> DltResult<bool> {
        let Some(content) = bin_data::picture_content(self.document, picture.image_attr.bin_data_id) else { return Ok(false) };
        let asset = match self.store {
            Some((store, memo)) => {
                let mime = project::picture_mime(&content.extension);
                let Some(asset) = bin_data::Budget::new().asset(content, mime, Some(store), Some(memo))? else { return Ok(false) };
                asset
            }
            None => AssetRef { sha256: String::new(), mime: String::new(), bytes: 0 },
        };
        let attr = &picture.shape_attr;
        let (part, square) = ShapePart::picture(id, parts.len(), asset, &fit.after(&matrices(attr)), own_size(attr));
        parts.push(part);
        let crop = &picture.crop;
        let uncut = (crop.left, crop.top) == (0, 0) && (i64::from(crop.right), i64::from(crop.bottom)) == (i64::from(picture.img_dim.0), i64::from(picture.img_dim.1));
        Ok(square && uncut && picture.image_attr.brightness == 0 && picture.image_attr.contrast == 0)
    }

    fn caption(&self, caption: &Caption, whole: &mut bool) -> DltResult<ShapeCaption> {
        let side = match caption.direction {
            CaptionDirection::Left => CaptionSide::Left,
            CaptionDirection::Right => CaptionSide::Right,
            CaptionDirection::Top => CaptionSide::Top,
            CaptionDirection::Bottom => CaptionSide::Bottom,
        };
        Ok(ShapeCaption { side, gap: hu(i64::from(caption.spacing)), width: hu(i64::from(caption.width)), story: self.story(&caption.paragraphs, whole)? })
    }

    fn story(&self, paragraphs: &[Paragraph], whole: &mut bool) -> DltResult<Story> {
        *whole &= stories::drawn_whole(paragraphs, None) && !paragraphs.iter().any(|p| self.headed(p));
        let Some((store, _)) = self.store else { return Ok(Story::default()) };
        self.parts.set(self.parts.get() + 1);
        stories::story(self.document, paragraphs, &[self.path, &[self.parts.get() - 1]].concat(), None, store)
    }
}

impl Reader<'_> {
    /// A paragraph with a number or a bullet, which the texts of objects are drawn without.
    fn headed(&self, paragraph: &Paragraph) -> bool {
        self.document.doc_info.para_shapes.get(usize::from(paragraph.para_shape_id)).is_some_and(|shape| shape.head_type != HeadType::None)
    }
}

/// The attributes of the objects that are drawn: the object, or those in the group.
fn leaves(shape: &ShapeObject, visit: &mut dyn FnMut(&ShapeComponentAttr)) {
    match shape {
        ShapeObject::Group(group) => group.children.iter().for_each(|child| leaves(child, visit)),
        ShapeObject::Picture(picture) => visit(&picture.shape_attr),
        other => visit(other.shape_attr()),
    }
}

fn own_size(attr: &ShapeComponentAttr) -> (f64, f64) {
    (f64::from(attr.original_width), f64::from(attr.original_height))
}

/// The matrices of the record as they are written: their number, the translation, and a scaling and a rotation for each level.
fn matrices(attr: &ShapeComponentAttr) -> Affine {
    let numbers: Vec<f64> = attr.raw_rendering.get(2..).unwrap_or_default().chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap_or_default())).collect();
    let mut all = numbers.chunks_exact(6).map(|m| Affine([m[0], m[1], m[2], m[3], m[4], m[5]]));
    let translation = all.next().unwrap_or(Affine::IDENTITY);
    let rest: Vec<Affine> = all.collect();
    Affine::rendering(translation, &rest.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect::<Vec<_>>())
}

fn fill(drawing: &DrawingObjAttr, whole: &mut bool) -> Fill {
    let fill = &drawing.fill;
    *whole &= fill.image.is_none();
    if let Some(gradient) = &fill.gradient {
        let kind = match gradient.gradient_type { 1 => Some(GradientKind::Linear), 2 => Some(GradientKind::Radial), 4 => Some(GradientKind::Square), _ => None };
        let colors: Vec<String> = gradient.colors.iter().map(|&c| color_hex(c)).collect();
        // Only the turns 0 and 90 of a gradient are measured.
        *whole &= kind.is_some() && matches!(gradient.angle, 0 | 90) && gradient.step_center == 50;
        if !colors.is_empty() {
            return match kind {
                Some(kind) => Fill::Gradient { kind, angle: i32::from(gradient.angle), center: (i32::from(gradient.center_x), i32::from(gradient.center_y)), steps: gradient.blur.max(0) as usize, colors },
                None => Fill::Color(colors[0].clone()),
            };
        }
    }
    let Some(solid) = &fill.solid else { return Fill::None };
    *whole &= solid.pattern_type <= 0;
    // `none` is a colour with its high byte set.
    if solid.background_color >> 24 != 0 { Fill::None } else { Fill::Color(color_hex(solid.background_color)) }
}

/// The line: bits 0-5 of its attribute are its kind, 10-15 and 16-21 the marks at its start and end.
fn pen(drawing: &DrawingObjAttr) -> Option<Pen> {
    let line = &drawing.border_line;
    let dash = match line.attr & 0x3f {
        0 => return None,
        2 | 4..=6 => Some(StrokeDash::Dashed),
        3 | 7 => Some(StrokeDash::Dotted),
        _ => None,
    };
    let end = |shift: u32| ((line.attr >> shift) & 0x3f == 1).then_some(LineEnd::Filled);
    Some(Pen { color: color_hex(line.color), width: hu(i64::from(line.width.max(0))), dash, ends: [end(10), end(16)] })
}
