use super::*;
use project::emu_to_hu;
use rhwp::model::shape::{HorzRelTo, ShapeObject, TextWrap, VertRelTo};

impl Work<'_> {
    pub(super) fn drawing(&mut self, op: &Operation) -> DltResult<Id> {
        const MAX: i64 = 20_116_800;
        let (id, offset, kind, width, height, left, top, wrap, text) = match op {
            Operation::InsertShape { paragraph_id, offset, shape, width, height, left, top } => {
                let kind = match shape {
                    ShapeKind::Rectangle => "rectangle",
                    ShapeKind::Ellipse => "ellipse",
                    ShapeKind::Arrow | ShapeKind::Line => "line",
                    _ => return Err(DltError::unsupported("HWP supports rectangles, ellipses, lines and arrows")),
                };
                (paragraph_id, *offset, kind, *width, *height, *left, *top, Some(TextBoxWrap::InFront), None)
            }
            Operation::InsertTextBox { paragraph_id, offset, text, width, height, wrap, left, top } => {
                (paragraph_id, *offset, "textbox", *width, *height, *left, *top, *wrap, Some(text))
            }
            _ => unreachable!(),
        };
        let (path, at) = self.position(id, offset)?;
        let min = if kind == "line" { 0 } else { 91_440 };
        if !(min..=MAX).contains(&width) || !(min..=MAX).contains(&height) || !(-MAX..=MAX).contains(&left) || !(-MAX..=MAX).contains(&top)
        {
            return Err(DltError::invalid("HWP shape dimensions or offsets out of range"));
        }
        if wrap.is_none() && (left, top) != (0, 0) {
            return Err(DltError::invalid("an inline HWP text box takes no offset"));
        }
        let (w, h) = (emu_to_hu(width) as u32, emu_to_hu(height) as u32);
        if (w, h) == (0, 0) {
            return Err(DltError::invalid("zero-length line"));
        }
        // Use the library's constructor on an empty host. Only the new object's records
        // are imported, so controls, fields and layout caches of other objects stay intact.
        let mut scratch = edit::open_core(BLANK_TEMPLATE)?;
        scratch
            .create_shape_control_native(0, 0, 0, w.max(1), h.max(1), 0, 0, wrap.is_none(), "Square", kind, false, false, &[])
            .map_err(|e| bad(e.to_string()))?;
        let ctrl = scratch.document_mut().sections[0].paragraphs[0]
            .controls
            .iter_mut()
            .find(|c| matches!(c, Control::Shape(_)))
            .ok_or_else(|| bad("shape creation failed"))?;
        let Control::Shape(shape) = ctrl else { unreachable!() };
        let common = shape.common_mut();
        common.vert_rel_to = VertRelTo::Para;
        common.horz_rel_to = HorzRelTo::Column;
        common.horizontal_offset = emu_to_hu(left) as u32;
        common.vertical_offset = emu_to_hu(top) as u32;
        common.allow_overlap = wrap.is_some();
        common.flow_with_text = wrap.is_none();
        common.text_wrap = match wrap {
            None | Some(TextBoxWrap::Square) => TextWrap::Square,
            Some(TextBoxWrap::TopAndBottom) => TextWrap::TopAndBottom,
            Some(TextBoxWrap::InFront) => TextWrap::InFrontOfText,
            Some(TextBoxWrap::Behind) => TextWrap::BehindText,
        };
        common.z_order = self
            .file
            .records
            .values()
            .flatten()
            .filter(|r| r.tag == TAG_CTRL_HEADER && (r.payload.starts_with(b" osg") || r.payload.starts_with(b" lbt")))
            .filter_map(|r| r.payload.get(24..28))
            .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
            .max()
            .unwrap_or(-1)
            .checked_add(1)
            .ok_or_else(|| bad("shape order overflow"))?;
        let instance = next_id(self.file)?;
        common.instance_id = instance;
        shape.drawing_mut().ok_or_else(|| bad("missing drawing"))?.inst_id = (instance & 0x3fff_ffff) + 1;
        if let ShapeObject::Line(line) = shape.as_mut() {
            // A horizontal or vertical line still needs a nonzero enclosing rectangle.
            line.end.x = w as i32;
            line.end.y = h as i32;
            if matches!(op, Operation::InsertShape { shape: ShapeKind::Arrow, .. }) {
                line.drawing.border_line.attr |= 1 << 16;
            }
        }
        if let Some(text) = text {
            let area = shape.drawing_mut().and_then(|d| d.text_box.as_mut()).ok_or_else(|| bad("missing text box"))?;
            if text.split('\n').count() > i16::MAX as usize {
                return Err(DltError::invalid("too many text box paragraphs"));
            }
            area.paragraphs = text
                .split('\n')
                .map(|line| stories::content(self.file, "Normal", line.strip_suffix('\r').unwrap_or(line), false, None))
                .collect::<DltResult<_>>()?;
        }
        self.insert(&path, at, 11, records(ctrl, 1), None)?;
        Ok(id.clone())
    }
}
