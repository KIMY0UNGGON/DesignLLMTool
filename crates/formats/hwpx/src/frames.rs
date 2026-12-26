//! Paragraph borders and background (`hh:paraPr/hh:border`), drawn as Hangul 11 draws them (measured:
//! `tests/oracle/paragraph_borders.py`).
//!
//! 1. The frame takes no room: no line of text moves for it.
//! 2. It spans the whole column or cell, whatever the paragraph's margins, and from the space above the paragraph to the spacing below
//!    its last line and the space after it. With `ignoreMargin="1"` it spans only the lines between the left and right margins, from the
//!    top of the first line to the bottom of the last one's characters.
//! 3. The offsets push its four sides outwards. A line is centred on its side.
//! 4. Where a page ends inside the paragraph, the frame has neither an offset nor a line.
//! 5. Two neighbours that both have `connect="1"` and a line on some side are one frame: between them there is neither a line, an offset
//!    nor a gap. Their lines, colours and margins can differ.
//!
//! The flow engine draws the frames of DOCX, which take room and lie 1.5 pt outside the indents ([`ParagraphFrame`]). Here it only marks
//! each line of a framed paragraph ([`marks`]): the mark gives the column or cell that the line is in and its place among what is drawn.
//! [`draw`] puts the frame in place of the marks.
use std::collections::{BTreeMap, HashMap, HashSet};

use designllm_contracts::{FlowBlock, Id, Paragraph, Point, Primitive, Rect, RenderScene, StrokeDash, Style};
use designllm_flow::{FrameEdge, Frames, ParagraphFrame, FRAME, FRAME_OUTSET};

use crate::header::{BorderFill, BorderLine, PHeader, PParaPr, ParaBorder};

/// The colours of the marks: the lines of a paragraph, the top of its first one and the bottom of its last one.
const LINE: &str = "line";
const FIRST: &str = "first";
const LAST: &str = "last";
/// The sides of a border fill and of the offsets.
const LEFT: usize = 0;
const RIGHT: usize = 1;
const TOP: usize = 2;
const BOTTOM: usize = 3;

/// A paragraph with a border or a background, with what its frame needs of the paragraph.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Framed {
    pub fill: BorderFill,
    pub border: ParaBorder,
    /// Whether the frame goes on in the paragraph before and the one after.
    pub joined: [bool; 2],
    /// The left and right margins of the shape.
    pub margins: [i64; 2],
    /// Where the layout starts the lines after the first one, and where it ends them before the right.
    laid: [i64; 2],
    /// The space above and below the paragraph.
    space: [i64; 2],
    /// The font size of a line without text.
    size: i64,
    runs: HashSet<Id>,
}

/// The shape of a paragraph and the size of its empty line; `laid` as in [`Framed`].
pub(crate) struct Shape {
    pub para: PParaPr,
    pub size: i64,
    pub laid: [i64; 2],
}

/// Adds the framed paragraphs of `blocks` and of their table cells to `out`. `floating` tells the blocks that stand inside the
/// paragraph before them.
pub(crate) fn collect(blocks: &[FlowBlock], header: &PHeader, floating: &dyn Fn(&str) -> bool, shape: &dyn Fn(&Paragraph) -> Option<Shape>, out: &mut BTreeMap<Id, Framed>) {
    let mut before: Option<Id> = None;
    for block in blocks {
        let p = match block {
            FlowBlock::Paragraph(p) => p,
            FlowBlock::Table(t) => {
                t.rows.iter().flatten().for_each(|cell| collect(&cell.blocks, header, floating, shape, out));
                if !floating(&t.id) {
                    before = None;
                }
                continue;
            }
            FlowBlock::Image(node) if floating(&node.id) => continue,
            _ => {
                before = None;
                continue;
            }
        };
        let framed = shape(p).and_then(|shape| {
            let border = shape.para.border.clone()?;
            let fill = header.border_fills.get(&border.fill).filter(|fill| fill.paints())?.clone();
            Some(Framed {
                fill,
                border,
                joined: [false; 2],
                margins: [shape.para.format.left_indent, shape.para.format.right_indent],
                laid: shape.laid,
                space: [p.format.space_before, p.format.space_after],
                size: shape.size,
                runs: p.runs.iter().map(|run| run.id.clone()).collect(),
            })
        });
        let Some(mut framed) = framed else {
            before = None;
            continue;
        };
        let connects = |framed: &Framed| framed.border.connect && framed.fill.sides.iter().any(Option::is_some);
        if let Some(previous) = before.as_ref().and_then(|id| out.get_mut(id)).filter(|previous| connects(previous) && connects(&framed)) {
            previous.joined[1] = true;
            framed.joined[0] = true;
        }
        out.insert(p.id.clone(), framed);
        before = Some(p.id.clone());
    }
}

/// Stories keep their original paragraph shapes. Place marks locally, then paint at the final page coordinates.
pub(crate) fn story_marks(story: &designllm_flow::page_stories::Story, blocks: &[crate::section::PBlock], header: &PHeader, out: &mut BTreeMap<Id, Framed>) -> Frames {
    let mut sources = BTreeMap::new();
    crate::export::walk_blocks(blocks, &mut |block| {
        if let crate::section::PBlock::Para(p) = block {
            sources.insert(&p.id, p);
        }
    });
    let shape = |p: &Paragraph| {
        let source = sources.get(&p.id)?;
        let para = header.para_pr(source.para_pr)?;
        para.border.as_ref()?;
        let base = header.char_pr(source.base_char_pr).map(|c| c.style.font_size);
        let left = story.left_indents.get(&p.id).copied().unwrap_or_else(|| (-p.format.indent).max(0));
        Some(Shape { para: para.clone(), size: crate::header::paragraph_font_size(&p.runs, base), laid: [left, para.format.right_indent] })
    };
    let mut framed = BTreeMap::new();
    collect(&story.blocks, header, &|_| false, &shape, &mut framed);
    let frames = marks(&framed);
    out.append(&mut framed);
    frames
}

/// The marks of the lines of the framed paragraphs. Their edges add up to no room.
pub(crate) fn marks(framed: &BTreeMap<Id, Framed>) -> Frames {
    let frame = ParagraphFrame {
        above: Some(FrameEdge { lead: 0, width: 1, trail: -1, color: FIRST.into() }),
        below: Some(FrameEdge { lead: -1, width: 1, trail: 0, color: LAST.into() }),
        fill: Some(LINE.into()),
        ..ParagraphFrame::default()
    };
    Frames { paragraphs: framed.keys().map(|id| (id.clone(), frame.clone())).collect(), ..Frames::default() }
}

/// Lines of one paragraph right below one another in one column.
struct Piece {
    id: Id,
    /// The index of the first mark among the primitives that stay.
    at: usize,
    bounds: Rect,
    /// The top of the last line.
    line: i64,
    first: bool,
    last: bool,
}

/// Draws the frames in place of the marks.
pub(crate) fn draw(scene: &mut RenderScene, framed: &BTreeMap<Id, Framed>) {
    if framed.is_empty() {
        return;
    }
    for page in &mut scene.pages {
        let mut pieces: Vec<Piece> = Vec::new();
        let mut open: HashMap<Id, usize> = HashMap::new();
        let mut kept = Vec::with_capacity(page.primitives.len());
        for primitive in std::mem::take(&mut page.primitives) {
            let mark = match &primitive {
                Primitive::Shape { node_id, bounds, style, .. } if [LINE, FIRST, LAST].contains(&style.fill.as_str()) => {
                    node_id.strip_suffix(FRAME).filter(|id| framed.contains_key(*id)).map(|id| (id.to_string(), *bounds, style.fill.clone()))
                }
                _ => None,
            };
            let Some((id, bounds, kind)) = mark else {
                kept.push(primitive);
                continue;
            };
            let current = open.get(&id).copied();
            if kind != LINE {
                if let Some(piece) = current.map(|at| &mut pieces[at]) {
                    // The line's own mark leaves out the marks of the first and the last line.
                    if kind == FIRST {
                        piece.first = true;
                        (piece.bounds.y, piece.bounds.height) = (bounds.y, piece.bounds.height + piece.bounds.y - bounds.y);
                        piece.line = piece.line.min(bounds.y);
                    } else {
                        piece.last = true;
                        piece.bounds.height = bounds.y + bounds.height - piece.bounds.y;
                    }
                }
                continue;
            }
            match current.map(|at| &mut pieces[at]) {
                Some(piece) if !piece.last && piece.bounds.x == bounds.x && piece.bounds.width == bounds.width && piece.bounds.y + piece.bounds.height == bounds.y => {
                    piece.bounds.height += bounds.height;
                    piece.line = bounds.y;
                }
                _ => {
                    open.insert(id.clone(), pieces.len());
                    pieces.push(Piece { id, at: kept.len(), bounds, line: bounds.y, first: false, last: false });
                }
            }
        }
        let mut frames: Vec<(usize, Vec<Primitive>)> = pieces.iter().map(|piece| (piece.at, frame(piece, &framed[&piece.id], &kept))).collect();
        let mut drawn = Vec::with_capacity(kept.len() + frames.len());
        let mut frames = frames.drain(..).peekable();
        for (index, primitive) in kept.into_iter().enumerate() {
            while let Some((_, frame)) = frames.next_if(|(at, _)| *at == index) {
                drawn.extend(frame);
            }
            drawn.push(primitive);
        }
        drawn.extend(frames.flat_map(|(_, frame)| frame));
        page.primitives = drawn;
    }
}

/// The bottom of the characters of the last line of `piece`, which is as high as its largest font.
fn characters_end(piece: &Piece, framed: &Framed, page: &[Primitive]) -> i64 {
    let bottom = piece.bounds.y + piece.bounds.height;
    let size = page.iter().filter_map(|primitive| match primitive {
        Primitive::Text { node_id, origin, style, .. } if framed.runs.contains(node_id) && (piece.line..bottom).contains(&origin.y) => Some(style.font_size),
        _ => None,
    });
    (piece.line + size.max().unwrap_or(framed.size)).min(bottom)
}

fn frame(piece: &Piece, framed: &Framed, page: &[Primitive]) -> Vec<Primitive> {
    let (bounds, border, ignore) = (piece.bounds, &framed.border, framed.border.ignore_margin);
    let node = format!("{}{FRAME}", piece.id);
    let margin = |side: usize| if ignore { framed.margins[side] } else { 0 };
    // The mark lies `FRAME_OUTSET` outside the lines after the first one.
    let left = bounds.x + FRAME_OUTSET - framed.laid[0] + margin(LEFT) - border.offsets[LEFT];
    let right = bounds.x + bounds.width - FRAME_OUTSET + framed.laid[1] - margin(RIGHT) + border.offsets[RIGHT];
    let (above, below) = (piece.first && !framed.joined[0], piece.last && !framed.joined[1]);
    let space = |whole: bool, side: usize| if whole { framed.space[side] } else { 0 };
    let top = bounds.y - space(piece.first && (!ignore || framed.joined[0]), 0) - if above { border.offsets[TOP] } else { 0 };
    let end = if below && ignore { characters_end(piece, framed, page) } else { bounds.y + bounds.height };
    let bottom = end + space(piece.last && (!ignore || framed.joined[1]), 1) + if below { border.offsets[BOTTOM] } else { 0 };
    if right <= left || bottom <= top {
        return Vec::new();
    }

    let rect = |x0: i64, y0: i64, x1: i64, y1: i64| Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
    let box_of = |bounds: Rect, color: &str| Primitive::Shape {
        node_id: node.clone(),
        bounds,
        shape: "rect".into(),
        style: Style { fill: color.to_string(), stroke: "none".into(), stroke_width: 0, ..Style::default() },
    };
    let mut out: Vec<Primitive> = framed.fill.face.iter().map(|face| box_of(rect(left, top, right, bottom), face)).collect();
    let lines = &framed.fill.sides;
    let ends = [above && lines[TOP].is_some(), below && lines[BOTTOM].is_some()];
    for side in [LEFT, RIGHT, TOP, BOTTOM] {
        let Some(line) = lines[side].as_ref().filter(|_| side < TOP || ends[side - TOP]) else { continue };
        if let Some(dash) = line.dash() {
            let (from, to) = match side {
                LEFT => ((left, top), (left, bottom)),
                RIGHT => ((right, top), (right, bottom)),
                TOP => ((left, top), (right, top)),
                _ => ((left, bottom), (right, bottom)),
            };
            let point = |(x, y)| Point { x, y };
            let style = Style { stroke: line.color.clone(), stroke_width: line.width, stroke_dash: Some(dash), ..Style::default() };
            out.push(Primitive::Line { node_id: node.clone(), from: point(from), to: point(to), style, arrow: false });
            continue;
        }
        for (out_by, width) in line.strips() {
            // The strip lies `out_by` outside the side, and reaches the strips of the sides it meets.
            let (near, far) = (out_by - width / 2, out_by - width / 2 + width);
            let over = |meets: bool| if meets { far } else { 0 };
            out.push(box_of(
                match side {
                    LEFT => rect(left - far, top - over(ends[0]), left - near, bottom + over(ends[1])),
                    RIGHT => rect(right + near, top - over(ends[0]), right + far, bottom + over(ends[1])),
                    TOP => rect(left - far, top - far, right + far, top - near),
                    _ => rect(left - far, bottom + near, right + far, bottom + far),
                },
                &line.color,
            ));
        }
    }
    out
}

impl BorderLine {
    fn dash(&self) -> Option<StrokeDash> {
        match self.kind.as_str() {
            "DASH" | "LONG_DASH" | "DASH_DOT" | "DASH_DOT_DOT" => Some(StrokeDash::Dashed),
            "DOT" | "CIRCLE" => Some(StrokeDash::Dotted),
            _ => None,
        }
    }

    /// The strips of the line: how far each lies outside the middle of the line, and its width. A double line is two strips of a
    /// quarter of its width at its edges.
    fn strips(&self) -> Vec<(i64, i64)> {
        match self.kind.as_str() {
            "DOUBLE_SLIM" => vec![(self.width * 3 / 8, self.width / 4), (-self.width * 3 / 8, self.width / 4)],
            _ => vec![(0, self.width)],
        }
    }
}
