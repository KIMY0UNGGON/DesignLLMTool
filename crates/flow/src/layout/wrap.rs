//! Text wrapping around floating objects (DOCX anchors with `wrapTopAndBottom`, `wrapSquare`, `wrapTight` or `wrapThrough`).
//!
//! An object shown on a page is an obstacle to each line that overlaps it. A topAndBottom object's band (its frame grown by
//! its top and bottom distances from text) moves the line below it. A square or tight object's band narrows the line to the
//! free span of the column on the side its wrap allows (`wrapText`). An object positioned relative to the page or the margin
//! is shown on the page its anchor was placed on in the previous layout pass (`layout_document_lines`); an object positioned
//! relative to its paragraph is shown from its anchor line on, and its anchor line moves to the next page with it when the
//! object runs past the bottom of the column.
//!
//! Measured against Word (docs/office/word-axes2.md, the image family): topAndBottom and square objects with rectangle
//! outlines, distances 0 and 9 pt, anchored on the first or the 33rd paragraph. Measured in word-layout-model.md §4.16
//! (tests/word-oracle/float_wrap_cases.py): with `bothSides` a line takes every free span beside the object, left to right,
//! each span a line of its own; a span narrower than 18 pt takes no text, nor one too narrow for its first word; a tight or
//! through object keeps each line from the part of its outline within the line's height. Not measured: objects in table cells
//! (not wrapped), and horizontal references other than page, margin and column (the anchor's own x is used).
use super::*;

/// The most times a line is broken again because the objects beside it changed its span (see `place_wrapped_line`).
const MAX_LINE_BREAKS: usize = 4;

/// The narrowest free span beside an object that Word puts text in: 18 pt, whatever the font size (word-layout-model.md
/// §4.16 `s2_g17.9`/`s2_g18`, `f5_g17.9`/`f5_g18`, `s2_r17.9`/`s2_r18`).
const MIN_SPAN: i64 = 18 * 12_700;

/// Whether a paragraph of `n` lines under widow control, whose lines `moves` start a new column or page, moves whole to the next
/// column or page: it is split, and it has two or three lines or its first part is one line (`Layouter::place_lines`). Word moves a
/// moved paragraph on again while it splits so (keep_section_cases.py `cx_w`, H5 15/15, word-layout-model.md §4.19).
pub(super) fn splits_whole(n: usize, moves: &[usize]) -> bool {
    n >= 2 && moves.first().is_some_and(|&first| n <= 3 || first == 1)
}

/// The sides of the column a square or tight wrap leaves to text (`wrapText`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapSides {
    Both,
    Left,
    Right,
    Largest,
}

/// How text wraps around a floating object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapMode {
    /// Text does not wrap around the object; the lines do not move for it.
    NoWrap,
    /// The lines beside the object are narrowed to the side its wrap allows.
    Square(WrapSides),
    /// The lines that overlap the object move below it.
    TopAndBottom,
}

/// How a floating object is placed on one axis: the reference its offset is measured from (`relativeFrom`), the offset, and
/// the alignment within the reference (`align`), when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatAxis {
    pub from: String,
    pub offset: i64,
    pub align: Option<String>,
}

/// A floating object that text wraps around (see the module documentation). EMU throughout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatWrap {
    /// The protected run that anchors the object: its placeholder is in the anchor's line.
    pub run: Id,
    pub width: i64,
    pub height: i64,
    pub horizontal: FloatAxis,
    pub vertical: FloatAxis,
    /// The distances from text: left, top, right and bottom.
    pub dist: [i64; 4],
    pub mode: WrapMode,
    /// The outline a square object wraps tightly around (`wrapTight`, `wrapThrough`), relative to the frame's top left: the
    /// points of a closed polygon. Empty: the frame.
    pub outline: Vec<(i64, i64)>,
}

impl FloatWrap {
    /// Whether the object is positioned relative to the page or the margin: it is then shown on the page its anchor was placed on.
    pub fn on_page(&self) -> bool {
        matches!(self.vertical.from.as_str(), "page" | "margin")
    }
}

/// The frame of an object on its page, in page coordinates. `margins` are left, top, right and bottom; `anchor` is the
/// position of the anchor's placeholder, which a reference other than page, margin and column is measured from. `topMargin` and
/// `bottomMargin` are the bands above and below the margins (header_picture_cases.py `a_center`, `ftr_a_bottom`); `leftMargin` and
/// `rightMargin` the bands beside them (ECMA-376 §20.4.3.4, not measured).
pub fn float_frame(object: &FloatWrap, page: Size, margins: [i64; 4], anchor: (i64, i64)) -> Rect {
    let [left, top, right, bottom] = margins;
    let (x_base, x_span) = match object.horizontal.from.as_str() {
        "page" => (0, page.width),
        "margin" | "column" => (left, page.width - left - right),
        "leftMargin" => (0, left),
        "rightMargin" => (page.width - right, right),
        _ => (anchor.0, 0),
    };
    let (y_base, y_span) = match object.vertical.from.as_str() {
        "page" => (0, page.height),
        "margin" => (top, page.height - top - bottom),
        "topMargin" => (0, top),
        "bottomMargin" => (page.height - bottom, bottom),
        _ => (anchor.1, 0),
    };
    Rect {
        x: place(&object.horizontal, x_base, x_span, object.width),
        y: place(&object.vertical, y_base, y_span, object.height),
        width: object.width,
        height: object.height,
    }
}

/// `FloatAxis::align` of a drop cap in the margin (`w:dropCap="margin"`, `LayoutOptions::body_frames`): the frame's right is
/// `hSpace` (its right distance) left of the column's left (word-layout-model.md §4.29 `margin3`, `margin3_hspace`).
const DROP_MARGIN: &str = "dropMargin";

/// The left of the leftmost and the right of the rightmost text of `items`, None without text.
fn text_extent(items: &[Primitive]) -> Option<(i64, i64)> {
    items.iter().fold(None, |extent, item| match item {
        Primitive::Text { bounds, .. } => {
            let (start, end) = (bounds.x, bounds.x + bounds.width);
            Some(extent.map_or((start, end), |(a, b): (i64, i64)| (a.min(start), b.max(end))))
        }
        _ => extent,
    })
}

/// The position of an object of `size` in the span of `span` from `base`: by the alignment of `axis` when it has one, else by its offset.
fn place(axis: &FloatAxis, base: i64, span: i64, size: i64) -> i64 {
    match axis.align.as_deref() {
        Some("center") => base + (span - size) / 2,
        Some("right") | Some("bottom") | Some("outside") => base + span - size,
        _ => base + axis.offset,
    }
}

/// An object shown on a page, as an obstacle to the lines of that page.
#[derive(Debug, Clone)]
pub(super) struct Obstacle {
    pub(super) frame: Rect,
    pub(super) dist: [i64; 4],
    pub(super) mode: WrapMode,
    /// `FloatWrap::outline`.
    pub(super) outline: Vec<(i64, i64)>,
    /// The narrowest side beside the object that takes text: [`MIN_SPAN`], or `EdgeFrames::min_side` for an edge frame.
    pub(super) min_span: i64,
    /// A line whose first word fits no side beside the object moves below it ([`room_for`]): a floating object or a text frame
    /// of the body. Not an edge frame: beside a header's text frame Word keeps such a line on the wider side
    /// (word-layout-model.md §4.28, `oxmlsdk__complex0` page 9: a 427.5 pt picture runs past the margin).
    pub(super) pushes: bool,
}

impl Obstacle {
    /// The rows the object takes from text, as (top, bottom): its frame grown by its top and bottom distances, or the rows of
    /// its outline.
    fn rows(&self) -> (i64, i64) {
        if self.outline.is_empty() {
            return (self.frame.y - self.dist[1], self.frame.y + self.frame.height + self.dist[3]);
        }
        let (low, high) = self.outline.iter().fold((i64::MAX, i64::MIN), |(low, high), p| (low.min(p.1), high.max(p.1)));
        (self.frame.y + low, self.frame.y + high)
    }

    /// The columns the object takes from a line from `top` to `bottom`, as (left, right), grown by its left and right
    /// distances: its frame's, or those of the part of its outline between `top` and `bottom` (word-layout-model.md §4.16
    /// `tri`, `tri_d`, `tri_r90`). None when the line does not meet the object.
    fn cols(&self, top: i64, bottom: i64) -> Option<(i64, i64)> {
        let (start, end) = self.rows();
        if !(top < end && bottom > start) {
            return None;
        }
        let (left, right) = if self.outline.is_empty() {
            (self.frame.x, self.frame.x + self.frame.width)
        } else {
            let (x, y) = (self.frame.x, self.frame.y);
            let (low, high) = strip_span(&self.outline, top.max(start) - y, bottom.min(end) - y)?;
            (x + low, x + high)
        };
        Some((left - self.dist[0], right + self.dist[2]))
    }
}

/// The least and greatest x of the part of the closed polygon `points` between `y0` and `y1`: its vertices there and where its
/// edges cross those two rows.
fn strip_span(points: &[(i64, i64)], y0: i64, y1: i64) -> Option<(i64, i64)> {
    let (mut low, mut high) = (i64::MAX, i64::MIN);
    let mut take = |x: i64| {
        low = low.min(x);
        high = high.max(x);
    };
    for (k, &(ax, ay)) in points.iter().enumerate() {
        let (bx, by) = points[(k + 1) % points.len()];
        if (y0..=y1).contains(&ay) {
            take(ax);
        }
        for y in [y0, y1] {
            if (ay < y && y < by) || (by < y && y < ay) {
                let x = i128::from(ax) + i128::from(bx - ax) * i128::from(y - ay) / i128::from(by - ay);
                take(x as i64);
            }
        }
    }
    (low <= high).then_some((low, high))
}

/// Where a line goes: its top, and the spans of the column it fills, left to right (page coordinates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Room {
    pub(super) top: i64,
    pub(super) spans: Vec<(i64, i64)>,
}

/// The room a line of `height` that starts at `top` has in a column spanning `column` (page x coordinates), given the objects
/// of its page. A topAndBottom object the line overlaps moves it below the object. A square object the line overlaps leaves
/// it the free spans of the column on the sides the object's wrap allows: with `bothSides` every free span, else one. A span
/// narrower than the objects' `min_span` is not free. When no span is free, the line moves below the nearest of those objects.
#[cfg(test)]
pub(super) fn room(obstacles: &[Obstacle], column: (i64, i64), top: i64, height: i64) -> Room {
    room_for(obstacles, column, top, height, &|_| true)
}

/// [`room`] for a line whose first word fits a span of a width when `takes` says so: when no free span beside an object that
/// [`Obstacle::pushes`] takes it, the line moves below the nearest of those objects as when no span is free (word-layout-model.md
/// §4.28 `wide`, `longword`, `text_pic`, `frame_wide`: an inline picture or a word wider than both sides of a square text box or
/// of a text frame goes below it).
pub(super) fn room_for(obstacles: &[Obstacle], column: (i64, i64), mut top: i64, height: i64, takes: &dyn Fn(i64) -> bool) -> Room {
    loop {
        let meeting: Vec<(&Obstacle, (i64, i64))> = obstacles.iter().filter_map(|o| o.cols(top, top + height).map(|cols| (o, cols))).collect();
        if let Some(end) = meeting.iter().filter(|(o, _)| o.mode == WrapMode::TopAndBottom).map(|(o, _)| o.rows().1).max() {
            top = end;
            continue;
        }
        let beside: Vec<(&Obstacle, (i64, i64), WrapSides)> = meeting
            .iter()
            .filter_map(|&(o, cols)| match o.mode {
                WrapMode::Square(sides) => Some((o, cols, sides)),
                _ => None,
            })
            .collect();
        let Some(&(_, _, sides)) = beside.first() else {
            return Room { top, spans: vec![column] };
        };
        let mut blocked: Vec<(i64, i64)> = beside.iter().map(|&(_, cols, _)| cols).collect();
        blocked.sort_unstable();
        let mut spans = Vec::new();
        let mut at = column.0;
        for (start, end) in blocked {
            if start > at {
                spans.push((at, start.min(column.1)));
            }
            at = at.max(end);
        }
        if at < column.1 {
            spans.push((at, column.1));
        }
        let chosen: Vec<(i64, i64)> = match sides {
            WrapSides::Both => spans,
            WrapSides::Left => spans.into_iter().filter(|s| s.0 == column.0).collect(),
            WrapSides::Right => spans.into_iter().filter(|s| s.1 == column.1).collect(),
            WrapSides::Largest => spans.into_iter().max_by_key(|s| s.1 - s.0).into_iter().collect(),
        };
        let narrowest = beside.iter().map(|(o, _, _)| o.min_span).max().unwrap_or(MIN_SPAN);
        let chosen: Vec<(i64, i64)> = chosen.into_iter().filter(|s| s.1 - s.0 >= narrowest).collect();
        let pushing = beside.iter().any(|(o, _, _)| o.pushes);
        if !chosen.is_empty() && (!pushing || chosen.iter().any(|s| takes(s.1 - s.0))) {
            return Room { top, spans: chosen };
        }
        top = beside.iter().map(|(o, _, _)| o.rows().1).min().unwrap_or(top);
    }
}

/// An object shown on a page: the page, the index of the object in the layout's list, and its frame (page coordinates).
#[derive(Debug, Clone, Copy)]
pub(super) struct Shown {
    page: usize,
    object: usize,
    frame: Rect,
}

/// The floating objects of one layout pass (`LayoutOptions::floats`), and what the pass learns about them.
#[derive(Debug, Default)]
pub(super) struct Floats {
    pub(super) objects: Vec<FloatWrap>,
    /// The page each object positioned relative to the page or the margin is shown on, from the previous pass.
    hints: Vec<Option<usize>>,
    /// The page each object's anchor was placed on in this pass.
    pub(super) anchored: Vec<Option<usize>>,
    /// The objects shown so far in this pass.
    pub(super) shown: Vec<Shown>,
    /// The page size and the margins (left, top, right, bottom) of the section being laid out.
    geometry: Option<(Size, [i64; 4])>,
    /// The edge frames ([`EdgeFrames`]) are the objects from this index on; by section, the indices of those of its pages other
    /// than the first and of its first page.
    pub(super) edge_start: usize,
    edges: BTreeMap<Id, [Vec<usize>; 2]>,
    /// `EdgeFrames::min_side`.
    pub(super) edge_side: i64,
    /// The text frames of the body ([`EdgeFrames::body`]) are the objects from this index on (after the edge frames): one object for
    /// each framed paragraph, by its id. A frame of several paragraphs is the object of its first; its size is set when it is placed
    /// ([`Layouter::place_body_frame`]), and kept from the pass before for a frame shown before its paragraphs are reached.
    pub(super) body_start: usize,
    pub(super) body: BTreeMap<Id, usize>,
    /// The body's text frames as the options give them, in the order of their objects.
    body_specs: Vec<FloatWrap>,
}

impl Floats {
    pub(super) fn new(objects: &[FloatWrap], hints: Vec<Option<usize>>) -> Self {
        let edge_start = objects.len();
        Floats { objects: objects.to_vec(), hints, anchored: vec![None; edge_start], shown: Vec::new(), geometry: None, edge_start, edges: BTreeMap::new(), edge_side: MIN_SPAN, body_start: usize::MAX, body: BTreeMap::new(), body_specs: Vec::new() }
    }

    /// Whether object `object` is a text frame of a header or footer ([`EdgeFrames`]).
    pub(super) fn is_edge(&self, object: usize) -> bool {
        object >= self.edge_start && object < self.body_start
    }

    /// The text frame of the body that object `object` is, as the layout options give it.
    pub(super) fn body_spec(&self, object: usize) -> FloatWrap {
        self.body_specs[object - self.body_start].clone()
    }

    /// Whether object `object` is a text frame of the body ([`EdgeFrames::body`]).
    pub(super) fn is_body(&self, object: usize) -> bool {
        object >= self.body_start
    }

    /// Adds the text frames of the body after the edge frames, one object for each framed paragraph. A frame placed by the pass
    /// before keeps its size, and a frame fixed to the page its place, from `previous`, the objects of that pass.
    pub(super) fn with_body(mut self, frames: &BTreeMap<Id, FloatWrap>, previous: &[FloatWrap]) -> Self {
        self.body_start = self.objects.len();
        for (id, frame) in frames {
            let index = self.objects.len();
            self.body_specs.push(frame.clone());
            let placed = previous.get(index).filter(|placed| placed.run == frame.run);
            self.objects.push(placed.unwrap_or(frame).clone());
            self.body.insert(id.clone(), index);
        }
        self.hints.resize(self.objects.len(), None);
        self.anchored.resize(self.objects.len(), None);
        self
    }

    /// Adds the edge frames after the floating objects: they have no anchor and are shown on every page of their section.
    pub(super) fn with_edges(mut self, edges: &EdgeFrames) -> Self {
        for (section, kinds) in &edges.sections {
            let indices = kinds.clone().map(|frames| {
                frames
                    .into_iter()
                    .map(|frame| {
                        self.objects.push(frame);
                        self.objects.len() - 1
                    })
                    .collect()
            });
            self.edges.insert(section.clone(), indices);
        }
        // The hints may already hold the body's text frames, which come after the edge frames (`with_body`).
        self.hints.resize(self.objects.len().max(self.hints.len()), None);
        self.anchored.resize(self.objects.len(), None);
        if edges.min_side > 0 {
            self.edge_side = edges.min_side;
        }
        self
    }
}

/// The text frames of the headers and footers (`LayoutOptions::edge_frames`) that the body wraps around, and the narrowest side
/// beside them that takes text (`LayoutOptions::edge_frame_side`, 0 for [`MIN_SPAN`]); and the text frames of the body
/// (`LayoutOptions::body_frames`).
#[derive(Debug, Clone, Default)]
pub(crate) struct EdgeFrames {
    pub(crate) sections: BTreeMap<Id, [Vec<FloatWrap>; 2]>,
    pub(crate) min_side: i64,
    pub(crate) body: BTreeMap<Id, FloatWrap>,
}

/// A line broken for the spans of a column (relative to the column's left), with the cluster where the next line starts.
pub(super) struct Broken {
    pub(super) unit: Unit,
    pub(super) end: usize,
    pub(super) last: bool,
    pub(super) spans: Vec<(i64, i64)>,
}

impl<'r> Layouter<'r> {
    /// Records the page size and the margins (left, top, right, bottom) of the section being laid out.
    pub(super) fn float_section_started(&mut self, size: Size, margins: [i64; 4]) {
        self.floats.geometry = Some((size, margins));
    }

    /// Shows the objects positioned relative to the page or the margin that the previous pass put on the page that starts now, and
    /// the edge frames of the page's header and footer: those of the section's first page when the page is its first (`first`).
    pub(super) fn float_page_started(&mut self, section_id: &str, first: bool) {
        let Some((size, margins)) = self.floats.geometry else { return };
        let page = self.pages.len() - 1;
        if let Some(kinds) = self.floats.edges.get(section_id) {
            for &object in &kinds[usize::from(first)] {
                let frame = float_frame(&self.floats.objects[object], size, margins, (0, 0));
                self.floats.shown.push(Shown { page, object, frame });
            }
        }
        for (object, spec) in self.floats.objects.iter().enumerate() {
            // A text frame of the body is shown before its paragraphs with the size the pass before gave it (`Floats::with_body`).
            let sized = !self.floats.is_body(object) || spec.width > 0 && spec.height > 0;
            if spec.on_page() && self.floats.hints[object] == Some(page) && sized {
                let frame = float_frame(spec, size, margins, (margins[0], margins[1]));
                self.floats.shown.push(Shown { page, object, frame });
            }
        }
    }

    /// The top a table row of `height` that would start at `top` takes on the current page: below the edge frames (other than
    /// those text does not wrap around) its rows meet. Word starts the row below such a frame whatever room is beside it
    /// (header_frame_cases.py `tbl15`, `tbl12`).
    pub(super) fn below_edge_frames(&self, mut top: i64, height: i64) -> i64 {
        let page = self.pages.len().saturating_sub(1);
        loop {
            let below = self
                .floats
                .shown
                .iter()
                .filter(|shown| shown.page == page && (self.floats.is_edge(shown.object) || self.floats.is_body(shown.object)))
                .filter(|shown| self.floats.objects[shown.object].mode != WrapMode::NoWrap)
                .map(|shown| {
                    let dist = self.floats.objects[shown.object].dist;
                    (shown.frame.y - dist[1], shown.frame.y + shown.frame.height + dist[3])
                })
                .filter(|&(start, end)| top < end && top + height > start)
                .map(|(_, end)| end)
                .max();
            match below {
                Some(end) if end > top => top = end,
                _ => return top,
            }
        }
    }

    /// Whether the paragraphs of the section are placed line by line (`place_wrapped_paragraph`). They are whenever the layout
    /// has floating objects: a page can start inside any paragraph, and the objects shown on that page must reach its lines. They
    /// are also when the section's text columns differ in width: Word breaks each line at the width of the column it is placed in
    /// (word-layout-model.md §4.18, `column_width_cases.py` H1 4/4).
    pub(super) fn wraps_paragraphs(&self) -> bool {
        !self.floats.objects.is_empty() || self.columns.windows(2).any(|pair| pair[0].1 != pair[1].1)
    }

    /// Places a paragraph line by line (see `place_wrapped_line`). Under widow and orphan control (`widow`) the paragraph is first placed
    /// as a trial, with the rules of `Layouter::place_lines` applied to the lines that start a new column or page; the trial is rewound
    /// and the lines are placed again with the breaks those rules give (`Unit::break_before`). A paragraph moved whole to a narrower
    /// column breaks into more lines there and may split again: it moves on, as in `place_lines` (`splits_whole`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_wrapped_paragraph(&mut self, p: &Paragraph, widow: bool, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let shaped = self.shape_paragraph(p)?;
        // A paragraph with a form feed or a column break ends a line with a page or column break after it, and is placed as one run
        // (`place_lines`).
        let form_feed = shaped.clusters.iter().any(|c| c.kind == Kind::Break && (c.text == "\u{000C}" || c.text == "\u{000E}"));
        if !widow || form_feed {
            self.wrapped_lines(p, &shaped, &[], cur, content, section_id, size, extents);
            return Ok(());
        }
        let mark = self.mark(cur);
        let mut trial = Extents::default();
        let (mut n, mut moves) = self.wrapped_lines(p, &shaped, &[], cur, content, section_id, size, &mut trial);
        // The whole paragraph starts the next column or page, and the one after while it still splits so there, until it starts a page.
        let (mut steps, mut page_top) = (0, false);
        while mark.cursor.has_content && splits_whole(n, &moves) && !page_top && steps < self.column_count() {
            steps += 1;
            self.rewind(&mark, cur);
            trial = Extents::default();
            page_top = self.widow_move(p, &shaped, steps, mark.pages, cur, content, section_id, size);
            (n, moves) = self.wrapped_lines(p, &shaped, &[], cur, content, section_id, size, &mut trial);
        }
        // A last line alone moves along with the line before it, when the two lines before it can stay together.
        if n >= 4 {
            if let Some(&last) = moves.last() {
                let earlier = if moves.len() >= 2 { moves[moves.len() - 2] } else { 0 };
                if n - last == 1 && n - 2 >= earlier + 2 {
                    let k = moves.len() - 1;
                    moves[k] = n - 2;
                    self.rewind(&mark, cur);
                    trial = Extents::default();
                    self.widow_move(p, &shaped, steps, mark.pages, cur, content, section_id, size);
                    (n, moves) = self.wrapped_lines(p, &shaped, &moves, cur, content, section_id, size, &mut trial);
                }
            }
        }
        if splits_whole(n, &moves) {
            self.widow_split_at_top();
        }
        extents.absorb(trial);
        Ok(())
    }

    /// Moves the cursor on `steps` columns for paragraph `p` under widow control, where `place` moves its first line when it does not
    /// fit (`wrap_move`). Returns whether the paragraph then starts a page after the `pages` it started from.
    #[allow(clippy::too_many_arguments)]
    fn widow_move(&mut self, p: &Paragraph, shaped: &Shaped, steps: usize, pages: usize, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) -> bool {
        for _ in 0..steps {
            let first = self.break_for(p, shaped, 0, 0, &[self.full_span(content, cur.column)]);
            self.wrap_move(cur, content, section_id, size, &first.unit);
        }
        cur.column == 0 && self.pages.len() > pages
    }

    /// `widow_move` for a paragraph whose lines are broken already (`Layouter::place_lines`); `first` is its first line.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn widow_move_lines(&mut self, first: &Unit, steps: usize, pages: usize, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) -> bool {
        for _ in 0..steps {
            self.wrap_move(cur, content, section_id, size, first);
        }
        cur.column == 0 && self.pages.len() > pages
    }

    /// A paragraph under widow control that starts its column, and so cannot move, is split by the trial height of a balanced page
    /// (`Layouter::balance_columns`) so that a line is alone (`splits_whole`). Word 16 in compatibility mode 15 takes the height as
    /// too low, so the paragraph stays whole in the column; in an older mode it splits there (keep_section_cases.py `t2`, `t3`, `cx_w`,
    /// HT 10/10, word-layout-model.md §4.19, `LayoutOptions::balance_keeps_widows`).
    pub(super) fn widow_split_at_top(&mut self) {
        if self.word() && self.balance_keeps_widows && self.balance.is_some_and(|(page, _)| page + 1 == self.pages.len()) {
            self.balance_overrun = true;
        }
    }

    /// Places the lines of `p` from the cursor, with the lines in `breaks` forced to start a column or page. Returns the number of lines
    /// and the indices of the lines that started a column or page.
    #[allow(clippy::too_many_arguments)]
    fn wrapped_lines(&mut self, p: &Paragraph, shaped: &Shaped, breaks: &[usize], cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> (usize, Vec<usize>) {
        let mut moves = Vec::new();
        let (mut start, mut line_no) = (0, 0);
        loop {
            let before = (self.pages.len(), cur.column);
            let (end, last) = self.place_wrapped_line(p, shaped, start, line_no, breaks.contains(&line_no), cur, content, section_id, size, extents);
            if (self.pages.len(), cur.column) != before {
                moves.push(line_no);
            }
            line_no += 1;
            if last {
                return (line_no, moves);
            }
            start = end;
        }
    }

    /// Places the line that starts at cluster `start` as line `line_no` of its paragraph. The line goes where the cursor leaves
    /// it, moved below each topAndBottom object its band overlaps, and it is broken for the column span the square objects beside
    /// it leave. A line that does not fit there goes to the next column or page. Returns the cluster where the next line starts,
    /// and whether this line is the paragraph's last.
    #[allow(clippy::too_many_arguments)]
    fn place_wrapped_line(&mut self, p: &Paragraph, shaped: &Shaped, start: usize, line_no: usize, forced: bool, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> (usize, bool) {
        let mut broken = self.break_for(p, shaped, start, line_no, &[self.full_span(content, cur.column)]);
        let mut breaks = 0;
        let langs = self.cluster_langs(p, &shaped.clusters);
        loop {
            // The carried notes of the area are reserved before the room is checked, as `place` does.
            let area = self.column_rect(self.current_content(content), cur.column);
            self.ensure_carried(area.y + area.height, cur.column);
            broken.unit.break_before = forced;
            let column = (area.x, area.x + area.width);
            let natural = self.natural_top(cur, &broken.unit);
            if cur.has_content && !self.fits_at(&broken.unit, cur, area, natural) {
                self.wrap_move(cur, content, section_id, size, &broken.unit);
                broken = self.break_for(p, shaped, start, line_no, &[self.full_span(content, cur.column)]);
                breaks = 0;
                continue;
            }
            let page = self.pages.len() - 1;
            let anchors = self.anchors_in(&broken.unit.items, area.x, natural);
            // An object positioned relative to the page or the margin is shown on the page the previous pass put its anchor on.
            if let Some(target) = anchors.iter().filter_map(|&(object, _)| self.floats.hints[object]).max().filter(|&target| target > page) {
                while self.pages.len() - 1 < target {
                    self.force_break(cur, content, section_id, size);
                }
                broken = self.break_for(p, shaped, start, line_no, &[self.full_span(content, cur.column)]);
                breaks = 0;
                continue;
            }
            let mark = self.floats.shown.len();
            let margins = self.floats.geometry.map_or([0; 4], |g| g.1);
            let mut moves = false;
            for &(object, at) in &anchors {
                self.floats.anchored[object] = Some(page);
                if self.floats.objects[object].on_page() {
                    continue;
                }
                let frame = float_frame(&self.floats.objects[object], size, margins, at);
                // An object positioned relative to its paragraph that runs past the bottom of the column moves its anchor line to
                // the next column or page with it.
                if cur.has_content && frame.y + frame.height > area.y + area.height {
                    moves = true;
                    break;
                }
                self.floats.shown.push(Shown { page, object, frame });
            }
            if moves {
                self.floats.shown.truncate(mark);
                self.wrap_move(cur, content, section_id, size, &broken.unit);
                broken = self.break_for(p, shaped, start, line_no, &[self.full_span(content, cur.column)]);
                breaks = 0;
                continue;
            }
            let obstacles: Vec<Obstacle> = self
                .floats
                .shown
                .iter()
                .filter(|shown| shown.page == page)
                .map(|shown| {
                    let object = &self.floats.objects[shown.object];
                    let edge = self.floats.is_edge(shown.object);
                    let min_span = if edge { self.floats.edge_side } else { MIN_SPAN };
                    Obstacle { frame: shown.frame, dist: object.dist, mode: object.mode, outline: object.outline.clone(), min_span, pushes: !edge }
                })
                .collect();
            // Whether a span of a width takes the line's first word, as `break_for` asks of each span.
            let takes = |width: i64| start >= shaped.clusters.len() || self.first_word_fits(&shaped.clusters, start, &p.format, width, &p.id, line_no, &langs);
            let found = room_for(&obstacles, column, natural, broken.unit.height, &takes);
            let wanted: Vec<(i64, i64)> = found.spans.iter().map(|s| (s.0 - area.x, s.1 - area.x)).collect();
            if wanted != broken.spans && breaks < MAX_LINE_BREAKS {
                // The objects beside the line changed its spans: the line is broken again, with the objects of its new anchors.
                self.floats.shown.truncate(mark);
                broken = self.break_for(p, shaped, start, line_no, &wanted);
                breaks += 1;
                continue;
            }
            if cur.has_content && !self.fits_at(&broken.unit, cur, area, found.top) {
                self.floats.shown.truncate(mark);
                self.wrap_move(cur, content, section_id, size, &broken.unit);
                broken = self.break_for(p, shaped, start, line_no, &[self.full_span(content, cur.column)]);
                breaks = 0;
                continue;
            }
            broken.unit.min_top = found.top;
            break;
        }
        self.place(broken.unit, cur, content, section_id, size, extents);
        (broken.end, broken.last)
    }

    /// The line that starts at cluster `start` as line `line_no` of the paragraph, broken for the column spans `spans` (relative
    /// to the column's left, left to right). Word fills the spans in turn, each a line of its own on the same row; a span too
    /// narrow for its first word stays empty and the word goes on to the next span (word-layout-model.md §4.16 `long`,
    /// `s8_g48`). When no span takes the word, the widest takes what fits, as a lone span does. The units of the spans are
    /// one unit, as tall as the tallest.
    pub(super) fn break_for(&mut self, p: &Paragraph, shaped: &Shaped, start: usize, line_no: usize, spans: &[(i64, i64)]) -> Broken {
        if spans.len() == 1 || start >= shaped.clusters.len() {
            let mut row = self.break_span(p, shaped, start, line_no, spans[0]);
            row.spans = spans.to_vec();
            return row;
        }
        let langs = self.cluster_langs(p, &shaped.clusters);
        let mut row: Option<Broken> = None;
        for &span in spans {
            if row.as_ref().is_some_and(|r| r.last || r.unit.page_break_after || r.unit.column_break_after) {
                break;
            }
            // The first span of the row starts the paragraph's line `line_no`; the later ones are not its first line.
            let (at, no) = row.as_ref().map_or((start, line_no), |r| (r.end, line_no.max(1)));
            if !self.first_word_fits(&shaped.clusters, at, &p.format, span.1 - span.0, &p.id, no, &langs) {
                continue;
            }
            let segment = self.break_span(p, shaped, at, no, span);
            row = Some(match row {
                None => segment,
                Some(mut row) => {
                    let unit = segment.unit;
                    row.unit.height = row.unit.height.max(unit.height);
                    row.unit.trailing = row.unit.trailing.max(unit.trailing);
                    row.unit.fit_slack = row.unit.fit_slack.max(unit.fit_slack);
                    row.unit.gap_after = unit.gap_after;
                    row.unit.page_break_after = unit.page_break_after;
                    row.unit.column_break_after = unit.column_break_after;
                    row.unit.items.extend(unit.items);
                    row.unit.regions.extend(unit.regions);
                    row.unit.clips.extend(unit.clips);
                    row.unit.text_links.extend(unit.text_links);
                    row.end = segment.end;
                    row.last = segment.last;
                    row
                }
            });
        }
        let widest = spans.iter().copied().max_by_key(|s| s.1 - s.0).unwrap_or(spans[0]);
        let mut row = row.unwrap_or_else(|| self.break_span(p, shaped, start, line_no, widest));
        row.spans = spans.to_vec();
        row
    }

    /// The line that starts at cluster `start` as line `line_no` of the paragraph, broken for the column span `span` (relative
    /// to the column's left): its unit is moved right to the span's left.
    fn break_span(&mut self, p: &Paragraph, shaped: &Shaped, start: usize, line_no: usize, span: (i64, i64)) -> Broken {
        let n = shaped.clusters.len();
        let width = span.1 - span.0;
        let (line, last) = if start >= n {
            (Line { start: n, end: n, forced: false, hang: 0 }, true)
        } else {
            let langs = self.cluster_langs(p, &shaped.clusters);
            let line = self.break_line(&shaped.clusters, start, &p.format, width, &p.id, line_no, &langs);
            // The same rule as `break_lines`: a line that ends the paragraph ends it, but a forced break that does not end a
            // page or the paragraph leaves an empty line after it.
            let closed = line.forced && line.end == n && shaped.clusters[n - 1].kind == Kind::Break && shaped.clusters[n - 1].text == "\u{000C}";
            let last = line.end >= n && (!line.forced || closed);
            (line, last)
        };
        let mut unit = self.line_unit(p, &shaped.lp, &shaped.runs, &shaped.clusters, &line, line_no, last, width, shaped.empty_shape.as_ref());
        if line_no == 0 {
            unit.gap_before = p.format.space_before;
        }
        if last {
            unit.gap_after = p.format.space_after;
        }
        // DOCX borders and shading, as `paragraph_units` lays them on its lines: a page with a floating object places its
        // paragraphs line by line here, and the room of their top and bottom borders stays (word-layout-model.md §4.28,
        // `oxmlsdk__Strict01` page 4: a boxed paragraph at the top of the page 1.5 pt lower).
        if let Some(frame) = self.frames.paragraphs.get(&p.id) {
            let (left, right) = (self.line_left_of(&p.format, 1, &p.id), width - self.right_indent_of(&p.format, &p.id));
            let first = line_no == 0;
            let above = if first { frame.room_above() } else { 0 };
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, 0, above);
            unit.height += above + if last { frame.room_below() } else { 0 };
            let (under, over) = frame.draw(&p.id, first, last, unit.height, left, right);
            unit.items.splice(0..0, under);
            unit.items.extend(over);
        }
        unit.blocks.push(p.id.clone());
        if span.0 != 0 {
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, span.0, 0);
        }
        Broken { unit, end: line.end, last, spans: vec![span] }
    }

    /// The span of the whole column `column` of the current area, relative to its left.
    pub(super) fn full_span(&self, content: Rect, column: usize) -> (i64, i64) {
        (0, self.column_rect(self.current_content(content), column).width)
    }

    /// The top of a unit as `place` takes it from the cursor, before the unit is moved below an object.
    pub(super) fn natural_top(&self, cur: &Cursor, unit: &Unit) -> i64 {
        let gap = if cur.has_content {
            if self.word() { cur.pending_gap.max(unit.gap_before) } else { cur.pending_gap + unit.gap_before }
        } else if cur.after_break {
            self.space_at_top(unit)
        } else {
            unit.gap_before
        };
        cur.y + gap
    }

    /// Whether a unit fits in `area` at `top`, as `place` decides it: not under a forced break while the cursor has content, and above
    /// the notes of its references.
    pub(super) fn fits_at(&self, unit: &Unit, cur: &Cursor, area: Rect, top: i64) -> bool {
        let refs = self.note_refs(&unit.items, &unit.regions);
        !(unit.break_before && cur.has_content) && self.note_need(&refs).is_some_and(|need| top + unit.height - unit.fit_slack <= area.y + area.height - self.notes_in(cur.column) - need)
    }

    /// Moves the cursor where `place` moves a unit that does not fit: to the next column, or else to the next page, with the notes
    /// carried to that area reserved. A later column of a continuous section that the unit does not fit below moves on to the next page.
    pub(super) fn wrap_move(&mut self, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, unit: &Unit) {
        if let Some(column) = self.next_column(cur) {
            cur.column = column;
            self.column_started();
        } else {
            self.new_page(section_id, size);
            cur.column = 0;
        }
        let mut area = self.column_rect(self.current_content(content), cur.column);
        self.ensure_carried(area.y + area.height, cur.column);
        let mut top = self.column_top(cur.column, area);
        let refs = self.note_refs(&unit.items, &unit.regions);
        let fits_here = self.note_need(&refs).is_some_and(|need| top + self.space_at_top(unit) + unit.height - unit.fit_slack <= area.y + area.height - self.notes_in(cur.column) - need);
        if top > area.y && !fits_here {
            self.new_page(section_id, size);
            cur.column = 0;
            area = self.column_rect(self.current_content(content), cur.column);
            self.ensure_carried(area.y + area.height, cur.column);
            top = area.y;
        }
        *cur = Cursor { y: top, pending_gap: 0, has_content: false, after_break: true, column: cur.column, alone_page: None };
    }

    /// Moves the anchor placeholders in `items` up by `shift`, so each stays where its line would be without the object that
    /// pushes the line down. The object is drawn from that place (`drawing.rs`).
    pub(super) fn keep_anchors_at(&self, items: &mut [Primitive], shift: i64) {
        if shift == 0 || self.floats.objects.is_empty() {
            return;
        }
        for item in items {
            if let Primitive::Shape { node_id, bounds, .. } = item {
                if self.floats.objects.iter().any(|o| &o.run == node_id) {
                    bounds.y -= shift;
                }
            }
        }
    }

    /// Places the text frame of the body that the framed paragraphs `members` make (`LayoutOptions::body_frames`, word-layout-model.md
    /// §4.29) and shows it as an object the lines wrap around; `next` is the block after them. The cursor does not move: the frame is
    /// out of the flow, and the next block starts where the frame's first paragraph would have started.
    ///
    /// - Its place in the flow is the cursor after the space after the paragraph before (`prev_after`). A frame placed there goes to the
    ///   next column or page with the paragraph after it when that paragraph's first line does not fit here (`page_end`).
    /// - Its width is `w`, else its widest line laid out in the column with its paragraph's indents (`w_auto`, `w_auto_long`); its
    ///   height its text, each paragraph with its space before and after (`spacing`), at least `h`, or `h` exactly (`h_min`,
    ///   `h_exact`). Its text is laid out at its width from its top left.
    /// - Its left is the page's, the margin's or the column's left plus `x`, or aligned in that width; a drop cap in the margin stands
    ///   `hSpace` left of the column (`margin3_hspace`). Its top is the page's or the margin's top plus `y`, or aligned in that height,
    ///   or its place plus `y`; a frame that would run past the bottom of the page ends there (`bottom_margin`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_body_frame(&mut self, members: &[&Paragraph], next: Option<&FlowBlock>, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let Some(&object) = members.first().and_then(|first| self.floats.body.get(&first.id)) else { return Ok(()) };
        let spec = self.floats.body_spec(object);
        if !spec.on_page() && cur.has_content {
            if let Some(FlowBlock::Paragraph(q)) = next.filter(|block| !matches!(block, FlowBlock::Paragraph(q) if self.floats.body.contains_key(&q.id))) {
                let shaped = self.shape_paragraph(q)?;
                let first = self.break_for(q, &shaped, 0, 0, &[self.full_span(content, cur.column)]);
                let area = self.column_rect(self.current_content(content), cur.column);
                if !self.fits_at(&first.unit, cur, area, self.natural_top(cur, &first.unit)) {
                    self.wrap_move(cur, content, section_id, size, &first.unit);
                }
            }
        }
        let area = self.column_rect(self.current_content(content), cur.column);
        let spot = if cur.has_content { cur.y + cur.pending_gap } else { cur.y };
        let width = if spec.width > 0 {
            spec.width
        } else {
            let mut widest = 0;
            for p in members {
                let right = self.right_indent_of(&p.format, &p.id);
                let shifted = matches!(p.format.align.as_str(), "center" | "right");
                let left = self.line_left_of(&p.format, 1, &p.id);
                for unit in self.paragraph_units(p, area.width)? {
                    let Some((start, end)) = text_extent(&unit.items) else { continue };
                    widest = widest.max(if shifted { end - start + left } else { end } + right);
                }
            }
            widest.clamp(1, area.width.max(1))
        };
        // The text: the paragraphs one below the other at the frame's width, their spacing inside the frame.
        let mut laid = Vec::new();
        let (mut text_height, mut pending) = (0, 0);
        for (index, p) in members.iter().enumerate() {
            for (line, unit) in self.paragraph_units(p, width)?.into_iter().enumerate() {
                if line == 0 {
                    text_height += if index == 0 { unit.gap_before } else if self.word() { pending.max(unit.gap_before) } else { pending + unit.gap_before };
                }
                pending = unit.gap_after;
                laid.push((text_height, unit));
                text_height += laid.last().map_or(0, |(_, unit)| unit.height);
            }
        }
        text_height += pending;
        let height = match spec.height {
            least if least > 0 => least.max(text_height),
            exact if exact < 0 => -exact,
            _ => text_height,
        };
        let margins = self.floats.geometry.map_or([0; 4], |geometry| geometry.1);
        let [left, top, right, bottom] = margins;
        let (x_base, x_span) = match spec.horizontal.from.as_str() {
            "page" => (0, size.width),
            "margin" => (left, size.width - left - right),
            _ => (area.x, area.width),
        };
        let x = match spec.horizontal.align.as_deref() {
            Some(DROP_MARGIN) => area.x - width - spec.dist[2],
            _ => place(&spec.horizontal, x_base, x_span, width),
        };
        let (y_base, y_span) = match spec.vertical.from.as_str() {
            "page" => (0, size.height),
            "margin" => (top, size.height - top - bottom),
            _ => (spot, 0),
        };
        let y = place(&spec.vertical, y_base, y_span, height).min(size.height - height).max(0);
        let frame = Rect { x, y, width, height };
        let page = self.pages.len() - 1;
        let placed = &mut self.floats.objects[object];
        (placed.width, placed.height) = (width, height);
        if spec.on_page() {
            // Shown from the top of its page in the next pass, where this pass put it (`float_page_started`).
            placed.horizontal = FloatAxis { from: "page".to_string(), offset: x, align: None };
            placed.vertical = FloatAxis { from: "page".to_string(), offset: y, align: None };
        }
        self.floats.anchored[object] = Some(page);
        // A frame fixed to the page that the page shows already (the pass before placed it there) takes its place now.
        match self.floats.shown.iter_mut().find(|shown| shown.object == object && shown.page == page) {
            Some(shown) => shown.frame = frame,
            None => self.floats.shown.push(Shown { page, object, frame }),
        }
        let page_id = self.pages[page].id.clone();
        for (offset, mut unit) in laid {
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, frame.x, frame.y + offset);
            self.record_links(&unit.regions, page);
            self.links.extend(unit.text_links.drain(..).map(|link| SceneLink { page_id: page_id.clone(), node_id: link.node_id, bounds: link.bounds, url: link.url }));
            for id in &unit.blocks {
                extents.add(page, id, Rect { x: frame.x, y: frame.y + offset, width, height: unit.height });
            }
            let target = &mut self.pages[page];
            target.primitives.append(&mut unit.items);
            target.source_map.append(&mut unit.regions);
            target.node_clips.append(&mut unit.clips);
        }
        Ok(())
    }

    /// Places the floating table `t` (DOCX `w:tblpPr`, `LayoutOptions::body_frames` by the table's id, word-layout-model.md §4.40) and
    /// shows it as an object the lines wrap around. The cursor does not move: the table is out of the flow, and the next block starts
    /// where the table would have started (`float_table_cases.py` `page_y`: "B1" right below "A1").
    ///
    /// - It is laid out whole at the column's width, its rows not split.
    /// - Its top is the page's or the margin's top plus its offset, or aligned in that height (shown from the top of its page in the next
    ///   pass, so the lines before it on its page go around it too: `page_y_over_part`), or its place in the flow plus its offset
    ///   (`text_y`, `text_y_first`). Its left is the page's, the margin's or the column's left plus its offset, or aligned in that width;
    ///   the table's own indent is kept inside it.
    /// - Lines keep its distances from its drawn extent; a line that meets it goes beside it where the room is, else below it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_body_table(&mut self, t: &Table, cur: &mut Cursor, content: Rect, extents: &mut Extents, size: Size) -> DltResult<()> {
        let Some(&object) = self.floats.body.get(&t.id) else { return Ok(()) };
        let spec = self.floats.body_spec(object);
        let area = self.column_rect(self.current_content(content), cur.column);
        let spot = if cur.has_content { cur.y + cur.pending_gap } else { cur.y };
        let mut units = self.table_units(t, area.width, None)?;
        let height: i64 = units.iter().map(|unit| unit.height).sum();
        // The drawn extent across the table's rows, relative to the left of the column it was laid out in.
        let (mut min_x, mut max_x) = (i64::MAX, i64::MIN);
        for unit in &units {
            for item in &unit.items {
                let (x0, x1) = match item {
                    Primitive::Line { from, to, .. } => (from.x.min(to.x), from.x.max(to.x)),
                    Primitive::Text { bounds, .. } | Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => (bounds.x, bounds.x + bounds.width),
                };
                (min_x, max_x) = (min_x.min(x0), max_x.max(x1));
            }
        }
        if min_x > max_x {
            (min_x, max_x) = (0, area.width);
        }
        let width = (max_x - min_x).max(1);
        let [left, top, right, bottom] = self.floats.geometry.map_or([0; 4], |geometry| geometry.1);
        let (x_base, x_span) = match spec.horizontal.from.as_str() {
            "page" => (0, size.width),
            "margin" => (left, size.width - left - right),
            _ => (area.x, area.width),
        };
        // The table's left edge at the reference plus the offset; its drawn extent starts `min_x` right of the column's left.
        let origin_x = match spec.horizontal.align {
            Some(_) => place(&spec.horizontal, x_base, x_span, width) - min_x,
            None => x_base + spec.horizontal.offset,
        };
        let (y_base, y_span) = match spec.vertical.from.as_str() {
            "page" => (0, size.height),
            "margin" => (top, size.height - top - bottom),
            _ => (spot, 0),
        };
        let y = place(&spec.vertical, y_base, y_span, height).min(size.height - height).max(0);
        let frame = Rect { x: origin_x + min_x, y, width, height };
        let page = self.pages.len() - 1;
        let placed = &mut self.floats.objects[object];
        (placed.width, placed.height) = (width, height);
        if spec.on_page() {
            placed.horizontal = FloatAxis { from: "page".to_string(), offset: frame.x, align: None };
            placed.vertical = FloatAxis { from: "page".to_string(), offset: y, align: None };
        }
        self.floats.anchored[object] = Some(page);
        match self.floats.shown.iter_mut().find(|shown| shown.object == object && shown.page == page) {
            Some(shown) => shown.frame = frame,
            None => self.floats.shown.push(Shown { page, object, frame }),
        }
        let page_id = self.pages[page].id.clone();
        let mut offset = 0;
        for unit in &mut units {
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, origin_x, y + offset);
            self.record_links(&unit.regions, page);
            self.links.extend(unit.text_links.drain(..).map(|link| SceneLink { page_id: page_id.clone(), node_id: link.node_id, bounds: link.bounds, url: link.url }));
            for id in &unit.blocks {
                extents.add(page, id, Rect { x: frame.x, y: y + offset, width, height: unit.height });
            }
            offset += unit.height;
            let target = &mut self.pages[page];
            target.primitives.append(&mut unit.items);
            target.source_map.append(&mut unit.regions);
            target.node_clips.append(&mut unit.clips);
        }
        Ok(())
    }

    /// The floating objects whose anchor runs are in the items of a line, with the absolute position of each anchor's
    /// placeholder. `x0` is the left of the column the items are placed in, `top` the top of the line.
    fn anchors_in(&self, items: &[Primitive], x0: i64, top: i64) -> Vec<(usize, (i64, i64))> {
        let mut out = Vec::new();
        for item in items {
            if let Primitive::Shape { node_id, bounds, .. } = item {
                if let Some(object) = self.floats.objects.iter().position(|o| &o.run == node_id) {
                    out.push((object, (x0 + bounds.x, top + bounds.y)));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points in EMU.
    const PT: i64 = 12_700;

    fn object(x: i64, width: i64, mode: WrapMode, dist: [i64; 4]) -> Obstacle {
        Obstacle { frame: Rect { x: x * PT, y: 0, width: width * PT, height: 100 * PT }, dist: dist.map(|d| d * PT), mode, min_span: MIN_SPAN, outline: Vec::new(), pushes: true }
    }

    fn at(top: i64, spans: &[(i64, i64)]) -> Room {
        Room { top: top * PT, spans: spans.iter().map(|s| (s.0 * PT, s.1 * PT)).collect() }
    }

    fn room_pt(obstacles: &[Obstacle], column: (i64, i64), top: i64, height: i64) -> Room {
        room(obstacles, (column.0 * PT, column.1 * PT), top * PT, height * PT)
    }

    #[test]
    fn a_square_object_leaves_its_free_sides_of_the_column_to_the_text() {
        let column = (0, 1_000);
        let at_left = |sides| object(0, 300, WrapMode::Square(sides), [0; 4]);
        assert_eq!(room_pt(&[at_left(WrapSides::Both)], column, 10, 20), at(10, &[(300, 1_000)]), "both sides: the free right side");
        assert_eq!(room_pt(&[at_left(WrapSides::Right)], column, 10, 20), at(10, &[(300, 1_000)]), "right: the free right side");
        assert_eq!(room_pt(&[at_left(WrapSides::Left)], column, 10, 20), at(100, &[(0, 1_000)]), "left: no free left side, so the line goes below the object");
        let at_right = |sides| object(700, 300, WrapMode::Square(sides), [0; 4]);
        assert_eq!(room_pt(&[at_right(WrapSides::Left)], column, 10, 20), at(10, &[(0, 700)]), "left: the free left side");
        assert_eq!(room_pt(&[at_right(WrapSides::Largest)], column, 10, 20), at(10, &[(0, 700)]), "largest: the wider free side");
    }

    /// word-layout-model.md §4.16 `mid`/`largest`: a 120 pt object 150 pt into a 468 pt column.
    #[test]
    fn word_16_wrap_both_sides_takes_every_free_span_and_largest_the_wider() {
        let column = (72, 540);
        let mid = |sides| object(222, 120, WrapMode::Square(sides), [0; 4]);
        assert_eq!(room_pt(&[mid(WrapSides::Both)], column, 95, 11), at(95, &[(72, 222), (342, 540)]));
        assert_eq!(room_pt(&[mid(WrapSides::Largest)], column, 95, 11), at(95, &[(342, 540)]));
    }

    /// word-layout-model.md §4.16 `s2_g17.9`/`s2_g18`, `s2_r17.9`/`s2_r18`: a span narrower than 18 pt takes no text.
    #[test]
    fn word_16_wrap_span_narrower_than_18_pt_takes_no_text() {
        let column = (72 * 10, 540 * 10);
        let tenths = |x: i64| Obstacle { frame: Rect { x: x * PT / 10, y: 0, width: 120 * PT, height: 100 * PT }, dist: [0; 4], mode: WrapMode::Square(WrapSides::Both), outline: Vec::new(), min_span: MIN_SPAN, pushes: true };
        let spans = |x: i64| room(&[tenths(x)], (column.0 * PT / 10, column.1 * PT / 10), 10 * PT, 11 * PT).spans;
        assert_eq!(spans(899), vec![(899 * PT / 10 + 120 * PT, 540 * PT)], "17.9 pt left: no left span");
        assert_eq!(spans(900), vec![(72 * PT, 90 * PT), (90 * PT + 120 * PT, 540 * PT)], "18 pt left: a left span");
        assert_eq!(spans(4_021), vec![(72 * PT, 4_021 * PT / 10)], "17.9 pt right: no right span");
        assert_eq!(spans(4_020), vec![(72 * PT, 402 * PT), (522 * PT, 540 * PT)], "18 pt right: a right span");
    }

    #[test]
    fn the_distances_from_text_narrow_the_span_and_the_lines_clear_of_the_object_keep_the_column() {
        let column = (0, 1_000);
        let with_gap = object(0, 300, WrapMode::Square(WrapSides::Both), [0, 0, 50, 0]);
        assert_eq!(room_pt(&[with_gap], column, 10, 20), at(10, &[(350, 1_000)]), "the distance on the right is kept from the text");
        let square = object(0, 300, WrapMode::Square(WrapSides::Both), [0; 4]);
        assert_eq!(room_pt(&[square], column, 200, 20), at(200, &[(0, 1_000)]), "a line below the object is not narrowed");
    }

    #[test]
    fn a_line_with_no_free_side_goes_below_the_nearest_square_object() {
        let narrow = (0, 300);
        let full = object(0, 300, WrapMode::Square(WrapSides::Both), [0; 4]);
        assert_eq!(room_pt(&[full], narrow, 10, 20), at(100, &[(0, 300)]));
    }

    #[test]
    fn a_top_and_bottom_object_moves_the_line_below_its_band_and_keeps_the_column() {
        let column = (0, 1_000);
        let band = object(0, 300, WrapMode::TopAndBottom, [0, 0, 0, 25]);
        assert_eq!(room_pt(&[band], column, 10, 20), at(125, &[(0, 1_000)]), "the band includes its bottom distance");
    }

    /// word-layout-model.md §4.16 `tri`, `tri_d`: the lower left half of a 120 pt square at (172, 96), its outline 21600 units
    /// across. A line is kept from the part of the outline within its height: from 94.67 to 106 pt the right span starts at
    /// 172 + 10 pt (Word 182.09 for the characters' origin); a 12 pt distance moves it 12 pt (Word 194.09). A line above the
    /// outline is not narrowed.
    #[test]
    fn word_16_wrap_tight_keeps_the_line_from_the_outline_within_its_height() {
        let outline = vec![(0, 0), (0, 120 * PT), (120 * PT, 120 * PT), (0, 0)];
        let tri = |dist: i64| Obstacle { frame: Rect { x: 172 * PT, y: 96 * PT, width: 120 * PT, height: 120 * PT }, dist: [dist * PT, 0, dist * PT, 0], mode: WrapMode::Square(WrapSides::Both), outline: outline.clone(), min_span: MIN_SPAN, pushes: true };
        let top = 94 * PT + 2 * PT / 3;
        let height = 106 * PT - top;
        let column = (72 * PT, 540 * PT);
        assert_eq!(room(&[tri(0)], column, top, height).spans, vec![(72 * PT, 172 * PT), (182 * PT, 540 * PT)]);
        assert_eq!(room(&[tri(12)], column, top, height).spans, vec![(72 * PT, 160 * PT), (194 * PT, 540 * PT)]);
        assert_eq!(room(&[tri(0)], column, 80 * PT, height).spans, vec![column], "a line above the outline");
    }
}
