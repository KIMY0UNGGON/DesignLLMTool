//! DOCX paragraph borders and shading (`w:pBdr`, `w:shd` of `w:pPr`) and character borders and shading (`w:bdr`, `w:shd` of
//! `w:rPr`), drawn as Word 16 draws them (docs/office/word-borders-model.md). The layout ([`crate::LayoutOptions::frames`]) gives a
//! framed paragraph the room of its top and bottom borders and draws the frame on each of its lines; the source format resolves which
//! borders a paragraph shows in its group of paragraphs with the same frame.

use designllm_contracts::{Id, Primitive, Rect, Style, EMU_PER_PT};
use std::collections::BTreeMap;

/// The frame of a paragraph lies this far outside its left and right indents: 1.5 pt, whatever the font, borders and indents
/// (word-borders-model.md §2, B1-B3).
pub const FRAME_OUTSET: i64 = EMU_PER_PT * 3 / 2;

/// The suffix of the node of a paragraph's frame primitives (`{paragraph id}#frame`) and of a run's (`{run id}#frame`).
pub const FRAME: &str = "#frame";

/// The borders and shading of the paragraphs and runs of a document, by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frames {
    pub paragraphs: BTreeMap<Id, ParagraphFrame>,
    pub runs: BTreeMap<Id, RunFrame>,
}

/// A horizontal border line of a paragraph: `lead` EMU of room above the line, the line `width` EMU thick, and `trail` EMU of room
/// below it. A top border is `(0, w, space)`, a bottom border `(space, w, 0)`, the line between two paragraphs of a group
/// `(space, w, space)` (word-borders-model.md §2, B4-B6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameEdge {
    pub lead: i64,
    pub width: i64,
    pub trail: i64,
    pub color: String,
}

impl FrameEdge {
    fn room(&self) -> i64 {
        self.lead + self.width + self.trail
    }
}

/// A vertical border of a paragraph, or the box of a run: the line `width` EMU thick, `space` EMU from the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameSide {
    pub width: i64,
    pub space: i64,
    pub color: String,
}

/// What Word draws around one paragraph. `above` is its top border when it starts its group, or the line between it and the
/// paragraph before in the group; `below` its bottom border when it ends its group. `fill` is its shading (`#RRGGBB`).
/// `extend_below` is the room below its last line that the frame goes on through to the next paragraph of its group (the space
/// between the two); 0 for the last one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParagraphFrame {
    pub above: Option<FrameEdge>,
    pub below: Option<FrameEdge>,
    pub left: Option<FrameSide>,
    pub right: Option<FrameSide>,
    pub fill: Option<String>,
    pub extend_below: i64,
}

/// The shading (`#RRGGBB`) and the box of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunFrame {
    pub fill: Option<String>,
    pub border: Option<FrameSide>,
}

fn rect(node: &str, x0: i64, y0: i64, x1: i64, y1: i64, color: &str) -> Option<Primitive> {
    (x1 > x0 && y1 > y0).then(|| Primitive::Shape {
        node_id: format!("{node}{FRAME}"),
        bounds: Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 },
        shape: "rect".into(),
        style: Style { fill: color.to_string(), stroke: "none".into(), stroke_width: 0, ..Style::default() },
    })
}

impl ParagraphFrame {
    /// The room the frame adds above the paragraph's first line.
    pub fn room_above(&self) -> i64 {
        self.above.as_ref().map_or(0, FrameEdge::room)
    }

    /// The room the frame adds below the paragraph's last line.
    pub fn room_below(&self) -> i64 {
        self.below.as_ref().map_or(0, FrameEdge::room)
    }

    /// The primitives of the frame on one line of the paragraph `node`, in the line's coordinates: the shading, drawn under the
    /// text, and the borders, drawn over it. The line is `height` high with the room of the frame (`first` takes `room_above`,
    /// `last` `room_below`); `left` and `right` are the paragraph's left and right indents from the left of its text area.
    pub fn draw(&self, node: &str, first: bool, last: bool, height: i64, left: i64, right: i64) -> (Vec<Primitive>, Vec<Primitive>) {
        // The frame: 1.5 pt outside the indents, and a side's space further out (B1-B3, B9).
        let inner_left = left - FRAME_OUTSET - self.left.as_ref().map_or(0, |s| s.space);
        let inner_right = right + FRAME_OUTSET + self.right.as_ref().map_or(0, |s| s.space);
        let outer_left = inner_left - self.left.as_ref().map_or(0, |s| s.width);
        let outer_right = inner_right + self.right.as_ref().map_or(0, |s| s.width);
        let above = if first { self.above.as_ref() } else { None };
        let below = if last { self.below.as_ref() } else { None };
        let bottom = if last { height + if below.is_none() { self.extend_below } else { 0 } } else { height };
        let mut under = Vec::new();
        if let Some(fill) = &self.fill {
            // Inside the borders: below a top border, above a bottom border; a line between two paragraphs lies on it (B9, B10).
            let top = above.filter(|edge| edge.lead == 0).map_or(0, |edge| edge.width);
            let end = below.map_or(bottom, |edge| height - edge.width);
            under.extend(rect(node, inner_left, top, inner_right, end, fill));
        }
        let mut over = Vec::new();
        if let Some(edge) = above {
            over.extend(rect(node, outer_left, edge.lead, outer_right, edge.lead + edge.width, &edge.color));
        }
        if let Some(edge) = below {
            let y = height - edge.width - edge.trail;
            over.extend(rect(node, outer_left, y, outer_right, y + edge.width, &edge.color));
        }
        if let Some(side) = &self.left {
            over.extend(rect(node, outer_left, 0, inner_left, bottom, &side.color));
        }
        if let Some(side) = &self.right {
            over.extend(rect(node, inner_right, 0, outer_right, bottom, &side.color));
        }
        (under, over)
    }
}

impl RunFrame {
    /// The primitives of the run `node` between `x0` and `x1` on a line whose text band runs from `top` to `bottom` (the band of a
    /// highlight): its shading under the text and its box over it (B11, B12).
    pub fn draw(&self, node: &str, x0: i64, x1: i64, top: i64, bottom: i64) -> (Vec<Primitive>, Vec<Primitive>) {
        let under = self.fill.as_deref().and_then(|fill| rect(node, x0, top, x1, bottom, fill)).into_iter().collect();
        let mut over = Vec::new();
        if let Some(side) = &self.border {
            let w = side.width;
            over.extend(rect(node, x0, top, x1, top + w, &side.color));
            over.extend(rect(node, x0, bottom - w, x1, bottom, &side.color));
            over.extend(rect(node, x0, top, x0 + w, bottom, &side.color));
            over.extend(rect(node, x1 - w, top, x1, bottom, &side.color));
        }
        (under, over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(p: &Primitive) -> Rect {
        match p {
            Primitive::Shape { bounds, .. } => *bounds,
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_box_lies_outside_the_indents_by_the_outset_and_its_spaces() {
        let side = |space| Some(FrameSide { width: EMU_PER_PT, space: space * EMU_PER_PT, color: "#000000".into() });
        let frame = ParagraphFrame {
            above: Some(FrameEdge { lead: 0, width: EMU_PER_PT, trail: EMU_PER_PT, color: "#000000".into() }),
            below: Some(FrameEdge { lead: EMU_PER_PT, width: EMU_PER_PT, trail: 0, color: "#000000".into() }),
            left: side(4),
            right: side(4),
            fill: Some("#D9D9D9".into()),
            extend_below: 0,
        };
        let (under, over) = frame.draw("p", true, true, 20 * EMU_PER_PT, 36 * EMU_PER_PT, 450 * EMU_PER_PT);
        let fill = bounds(&under[0]);
        assert_eq!((fill.x, fill.y, fill.x + fill.width, fill.y + fill.height), (EMU_PER_PT * 61 / 2, EMU_PER_PT, EMU_PER_PT * 911 / 2, 19 * EMU_PER_PT));
        let top = bounds(&over[0]);
        assert_eq!((top.x, top.width), (EMU_PER_PT * 59 / 2, EMU_PER_PT * 427));
        assert_eq!(over.len(), 4);
    }
}
