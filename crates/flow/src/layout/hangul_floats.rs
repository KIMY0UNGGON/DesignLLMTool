//! Floating tables and pictures of Hangul documents (HWPX `hp:pos treatAsChar="0"`, [`HangulLayout::floats`]).
//!
//! The model keeps such an object as a block after the paragraph that holds it (its host). The object takes no place in the flow of
//! blocks: it is placed when the line with its anchor is, and the lines go around it. The rules are those of
//! docs/office/hangul-floating-objects-model.md §3.1, measured in Hangul 11; the numbers in brackets below are that section's.
//!
//! - An object relative to its paragraph stands at the top of its anchor's line plus its offset [1], below the objects it would
//!   cover [5]. A line whose glyphs meet a topAndBottom object goes below it [3], one that meets a square object beside it [6].
//! - The line of a paragraph with nothing but one object is not moved by that object [4].
//! - A picture, and a table that is not cut, goes whole to the next page when it runs past the bottom of the text area [7]. The text
//!   after it fills the page it left; the lines of the next page go around it.
//! - A table is cut between its rows or inside them [8, 9] ([`Layouter::table_run`]).
//! - In a table cell the same rules hold in the cell's content area, and an object makes the cell taller [10].
//!
//! An object relative to the page or the paper also moves the lines before its anchor: the pass before says on which page the anchor
//! is ([`HangulFloats::hints`]), as for DOCX (`wrap`).
use std::rc::Rc;

use super::wrap::{room_for, Obstacle, Room, WrapMode, WrapSides};
use super::*;

/// One HWPUNIT (1/100 pt).
const UNIT: i64 = EMU_PER_PT / 100;
/// Rows are cut this much above the bottom of the text area [9].
const CUT_ABOVE_BOTTOM: i64 = 100 * UNIT;
/// What a cut leaves of a row without text is dropped when it is lower than this [9].
const LEAST_REST: i64 = 1282 * UNIT;
/// The narrowest side of a square object that takes text: measured between 1300 and 1500 [6].
const LEAST_SIDE: i64 = 1400 * UNIT;
/// The most times a line is broken again because the objects beside it changed its spans.
const MAX_BREAKS: usize = 4;

/// How the text goes around an object (`textWrap`, `textFlow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangulWrap {
    /// 자리 차지.
    TopAndBottom,
    /// 어울림.
    Square(WrapSides),
    /// 글 앞으로.
    InFront,
    /// 글 뒤로.
    Behind,
}

/// What an offset is measured from (`vertRelTo`, `horzRelTo`). `Page` is the text area of the page, `Paper` the sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangulFrom {
    Para,
    Column,
    Page,
    Paper,
}

/// The alignment in the reference (`vertAlign`, `horzAlign`): top or left, centre, bottom or right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangulAlign {
    Start,
    Center,
    End,
}

/// The place of an object on one axis; `offset` (EMU) counts with [`HangulAlign::Start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HangulAxis {
    pub from: HangulFrom,
    pub align: HangulAlign,
    pub offset: i64,
}

/// Where a table is cut at the foot of a page (`pageBreak`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangulSplit {
    /// `CELL`: inside its cells.
    Cell,
    /// `TABLE`: between its rows, when it is taller than a page.
    Row,
    /// `NONE`: nowhere.
    Whole,
}

/// A floating table or picture ([`HangulLayout::floats`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HangulFloat {
    /// The paragraph that holds the object, and the graphemes of its text before the object.
    pub host: Id,
    pub at: u32,
    /// Its number among the objects of its host, in the order of the file.
    pub nth: u32,
    /// The drawing order among the objects before and behind the text (`zOrder`).
    pub order: i64,
    pub wrap: HangulWrap,
    pub vertical: HangulAxis,
    pub horizontal: HangulAxis,
    /// The outer margins (EMU): left, top, right, bottom.
    pub margin: [i64; 4],
    pub flow_with_text: bool,
    pub allow_overlap: bool,
    pub split: HangulSplit,
    /// The leading rows of a table that each page it goes on to repeats.
    pub header_rows: usize,
}

impl HangulFloat {
    fn in_flow(&self) -> bool {
        matches!(self.wrap, HangulWrap::TopAndBottom | HangulWrap::Square(_))
    }

    fn on_page(&self) -> bool {
        matches!(self.vertical.from, HangulFrom::Page | HangulFrom::Paper)
    }

    /// The object at `frame` as an obstacle to the lines of a column that spans `column` (x coordinates). None for an object that moves
    /// none: one in front of or behind the text, or a topAndBottom object beside the column.
    fn obstacle(&self, frame: Rect, column: (i64, i64)) -> Option<Obstacle> {
        let mode = match self.wrap {
            HangulWrap::TopAndBottom if frame.x < column.1 && frame.x + frame.width > column.0 => WrapMode::TopAndBottom,
            HangulWrap::Square(sides) => WrapMode::Square(sides),
            _ => return None,
        };
        Some(Obstacle { frame, dist: self.margin, mode, outline: Vec::new(), min_span: LEAST_SIDE, pushes: true })
    }

    /// The top of the object [1]: in the text area or the sheet from `base` to `base + span`, or from the top `base` of its line.
    fn top(&self, base: i64, span: i64, height: i64) -> i64 {
        let [_, above, _, below] = self.margin;
        match self.vertical.align {
            _ if !self.on_page() => base + above + self.vertical.offset.max(0),
            HangulAlign::Start => base + above + self.vertical.offset,
            HangulAlign::Center => base + (span - height - above - below) / 2 + above,
            HangulAlign::End => base + span - height - below,
        }
    }

    /// The left of the object [2] in the reference from `base` to `base + span`.
    fn left(&self, base: i64, span: i64, width: i64) -> i64 {
        let [left, _, right, _] = self.margin;
        let offset = if matches!(self.horizontal.from, HangulFrom::Para | HangulFrom::Column) { self.horizontal.offset.max(0) } else { self.horizontal.offset };
        match self.horizontal.align {
            HangulAlign::Start => base + left + offset,
            HangulAlign::Center => base + (span - width) / 2,
            HangulAlign::End => base + span - width - right,
        }
    }

    /// `frame` moved below the frames of `others` that it covers [5].
    fn clear_of(&self, mut frame: Rect, others: &[(Rect, [i64; 4])]) -> Rect {
        if self.allow_overlap || !self.in_flow() {
            return frame;
        }
        let grown = |f: Rect, m: [i64; 4]| (f.x - m[0], f.y - m[1], f.x + f.width + m[2], f.y + f.height + m[3]);
        loop {
            let own = grown(frame, self.margin);
            let below = others.iter().map(|&(f, m)| grown(f, m)).filter(|o| own.0 < o.2 && own.2 > o.0 && own.1 < o.3 && own.3 > o.1).map(|o| o.3).max();
            match below {
                Some(bottom) => frame.y = bottom + self.margin[1],
                None => return frame,
            }
        }
    }
}

/// An object on a page: its frame, grown to the foot of the page for a table that goes on.
struct Held {
    page: usize,
    frame: Rect,
    float: Rc<HangulFloat>,
}

/// What is drawn on a page the layout has not reached yet.
struct Later {
    page: usize,
    float: Rc<HangulFloat>,
    unit: Unit,
}

/// The floating objects of one layout pass.
#[derive(Default)]
pub(super) struct HangulFloats {
    floats: BTreeMap<Id, Rc<HangulFloat>>,
    /// The block of each object, and the objects of each host in the order of their anchors.
    blocks: BTreeMap<Id, Rc<FlowBlock>>,
    hosts: BTreeMap<Id, Vec<Id>>,
    held: Vec<Held>,
    later: Vec<Later>,
    /// What is drawn in front of (`true`) and behind the text of a page, with its order.
    layers: Vec<(usize, bool, i64, Vec<Primitive>)>,
    /// The extents of the objects of the section being laid out.
    extents: Vec<(usize, Id, Rect)>,
    placed: BTreeSet<Id>,
    /// The paragraphs of floating tables shaped so far ([`Layouter::shaped_once`]).
    shaped: BTreeMap<Id, Rc<Shaped>>,
    /// The page of the anchor of each object relative to the page or the paper: from the pass before, and in this one.
    hints: BTreeMap<Id, usize>,
    pub(super) found: BTreeMap<Id, usize>,
    /// The first error of an object laid out where no error can be returned (`Layouter::hangul_page_started`).
    pub(super) error: Option<DltError>,
}

impl HangulFloats {
    pub(super) fn new<'b>(lists: impl Iterator<Item = &'b [FlowBlock]>, hangul: &HangulLayout, hints: &BTreeMap<Id, usize>) -> Self {
        let mut out = HangulFloats { hints: hints.clone(), ..Default::default() };
        if !hangul.floats.is_empty() {
            lists.for_each(|blocks| out.collect(blocks, &hangul.floats));
            // A drawing object of HWPX is no block of the document: it is known by its host alone.
            for (id, float) in hangul.floats.iter().filter(|(id, _)| hangul.drawings.contains_key(*id)) {
                if out.floats.contains_key(id) {
                    continue;
                }
                out.add(id, float, FlowBlock::Opaque { id: id.clone(), label: String::new() });
            }
        }
        for objects in out.hosts.values_mut() {
            objects.sort_by_key(|id| (out.floats[id].at, out.floats[id].nth));
        }
        out
    }

    /// Takes the objects of `blocks` whose host is among `blocks`, and those of the cells of its tables.
    fn collect(&mut self, blocks: &[FlowBlock], floats: &BTreeMap<Id, HangulFloat>) {
        for block in blocks {
            if let FlowBlock::Table(t) = block {
                t.rows.iter().flatten().for_each(|cell| self.collect(&cell.blocks, floats));
            }
            let Some((id, float)) = block_id(block).and_then(|id| floats.get_key_value(id)) else { continue };
            if blocks.iter().any(|b| matches!(b, FlowBlock::Paragraph(p) if p.id == float.host)) {
                self.add(id, float, block.clone());
            }
        }
    }

    fn add(&mut self, id: &Id, float: &HangulFloat, block: FlowBlock) {
        self.floats.insert(id.clone(), Rc::new(float.clone()));
        self.blocks.insert(id.clone(), Rc::new(block));
        self.hosts.entry(float.host.clone()).or_default().push(id.clone());
    }

    pub(super) fn is_empty(&self) -> bool {
        self.floats.is_empty()
    }

    /// Whether `block` is a floating object: it is placed with its host.
    pub(super) fn holds(&self, block: &FlowBlock) -> bool {
        !self.is_empty() && block_id(block).is_some_and(|id| self.floats.contains_key(id))
    }

    pub(super) fn is_host(&self, p: &Paragraph) -> bool {
        self.hosts.contains_key(&p.id)
    }

    /// Whether laying out `blocks` again would place an object again: one that a paragraph of `blocks` holds, or one that waits for the
    /// page it is on.
    pub(super) fn move_with(&self, blocks: &[FlowBlock]) -> bool {
        !self.is_empty() && (!self.hints.is_empty() || !self.later.is_empty() || blocks.iter().any(|b| self.holds(b) || matches!(b, FlowBlock::Paragraph(p) if self.is_host(p))))
    }

    fn objects_of(&self, p: &Paragraph) -> Vec<(Rc<HangulFloat>, Rc<FlowBlock>)> {
        self.hosts.get(&p.id).into_iter().flatten().map(|id| (self.floats[id].clone(), self.blocks[id].clone())).collect()
    }

    /// Whether the line of paragraph `p` stays where it is although its object covers it [4].
    fn keeps_line(p: &Paragraph, objects: &[(Rc<HangulFloat>, Rc<FlowBlock>)]) -> bool {
        p.runs.iter().all(|run| run.text.is_empty() && !run.protected) && matches!(objects, [(float, _)] if !(float.allow_overlap && float.flow_with_text))
    }

    fn obstacles(&self, page: usize, column: (i64, i64)) -> Vec<Obstacle> {
        self.held.iter().filter(|held| held.page == page).filter_map(|held| held.float.obstacle(held.frame, column)).collect()
    }

    /// The frames of the objects of `page` that another object goes below.
    fn covered(&self, page: usize) -> Vec<(Rect, [i64; 4])> {
        self.held.iter().filter(|held| held.page == page && held.float.in_flow()).map(|held| (held.frame, held.float.margin)).collect()
    }
}

fn block_id(block: &FlowBlock) -> Option<&Id> {
    match block {
        FlowBlock::Table(t) => Some(&t.id),
        FlowBlock::Image(node) => Some(&node.id),
        FlowBlock::Opaque { id, .. } => Some(id),
        _ => None,
    }
}

/// The objects of `objects`, from `next` on, whose anchors are in the line that ends at grapheme `end`.
fn anchored_until(objects: &[(Rc<HangulFloat>, Rc<FlowBlock>)], next: usize, end: usize, last: bool) -> usize {
    next + objects[next..].iter().take_while(|(float, _)| last || (float.at as usize) < end).count()
}

/// The bottom of the glyphs of a unit: the spacing below a line's text goes around no object.
fn glyphs(unit: &Unit) -> i64 {
    if unit.glyphs > 0 { unit.glyphs } else { (unit.height - unit.fit_slack).max(1) }
}

// ---------------------------------------------------------------------- the body

impl<'r> Layouter<'r> {
    /// Whether paragraph `p` is placed line by line around objects.
    pub(super) fn hangul_walks(&self, p: &Paragraph) -> bool {
        !self.hangul_floats.is_empty() && (self.hangul_floats.is_host(p) || self.hangul_floats.held.iter().any(|held| held.page + 1 >= self.pages.len()))
    }

    /// Places paragraph `p` and the objects it holds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_hangul_paragraph(&mut self, p: &Paragraph, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let shaped = self.shape_paragraph(p)?;
        let langs = self.cluster_langs(p, &shaped.clusters);
        let objects = self.hangul_floats.objects_of(p);
        let keeps_line = HangulFloats::keeps_line(p, &objects);
        let (mut start, mut line_no, mut next) = (0, 0, 0);
        loop {
            let mut broken = self.break_for(p, &shaped, start, line_no, &[self.full_span(content, cur.column)]);
            let mut breaks = 0;
            loop {
                let area = self.column_rect(self.current_content(content), cur.column);
                self.ensure_carried(area.y + area.height, cur.column);
                let natural = self.natural_top(cur, &broken.unit);
                let fits = !cur.has_content || self.fits_at(&broken.unit, cur, area, natural);
                let room = if fits {
                    let takes = |width: i64| start >= shaped.clusters.len() || self.first_word_fits(&shaped.clusters, start, &p.format, width, &p.id, line_no, &langs);
                    let column = (area.x, area.x + area.width);
                    room_for(&self.hangul_floats.obstacles(self.pages.len() - 1, column), column, natural, glyphs(&broken.unit), &takes)
                } else {
                    Room { top: natural, spans: Vec::new() }
                };
                if !fits || (cur.has_content || room.top > natural) && !self.fits_at(&broken.unit, cur, area, room.top) {
                    self.wrap_move(cur, content, section_id, size, &broken.unit);
                    broken = self.break_for(p, &shaped, start, line_no, &[self.full_span(content, cur.column)]);
                    breaks = 0;
                    continue;
                }
                let wanted: Vec<(i64, i64)> = room.spans.iter().map(|s| (s.0 - area.x, s.1 - area.x)).collect();
                if wanted != broken.spans && breaks < MAX_BREAKS {
                    broken = self.break_for(p, &shaped, start, line_no, &wanted);
                    breaks += 1;
                    continue;
                }
                let anchored = anchored_until(&objects, next, broken.end, broken.last);
                if anchored > next {
                    for (float, block) in &objects[next..anchored] {
                        self.place_hangul_object(float, block, room.top, cur.column, content, size)?;
                    }
                    next = anchored;
                    if !keeps_line {
                        // The line goes around its own objects too.
                        breaks = 0;
                        continue;
                    }
                }
                broken.unit.min_top = room.top;
                break;
            }
            let (end, last) = (broken.end, broken.last);
            self.place(Unit { settled: true, ..broken.unit }, cur, content, section_id, size, extents);
            if last {
                return Ok(());
            }
            (start, line_no) = (end, line_no + 1);
        }
    }

    /// Moves the cursor and the top of a unit that is not a paragraph line (a table or picture treated as a character) below the
    /// topAndBottom objects it meets.
    pub(super) fn settle_hangul_unit(&mut self, unit: &mut Unit, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        if self.hangul_floats.held.is_empty() || unit.settled {
            return;
        }
        loop {
            let area = self.column_rect(self.current_content(content), cur.column);
            self.ensure_carried(area.y + area.height, cur.column);
            let natural = self.natural_top(cur, unit);
            let column = (area.x, area.x + area.width);
            let mut obstacles = self.hangul_floats.obstacles(self.pages.len() - 1, column);
            obstacles.retain(|o| o.mode == WrapMode::TopAndBottom);
            let top = room_for(&obstacles, column, natural, glyphs(unit), &|_| true).top;
            if (cur.has_content || top > natural) && !self.fits_at(unit, cur, area, top) {
                self.wrap_move(cur, content, section_id, size, unit);
                continue;
            }
            unit.min_top = top;
            return;
        }
    }

    /// The column and page after `slot` (page, column), and its text area.
    fn next_slot(&self, slot: (usize, usize), content: Rect) -> ((usize, usize), Rect) {
        let next = if slot.1 + 1 < self.column_count() { (slot.0, slot.1 + 1) } else { (slot.0 + 1, 0) };
        let page = if next.0 + 1 == self.pages.len() { self.current_content(content) } else { content };
        (next, self.column_rect(page, next.1))
    }

    /// Places an object whose anchor is in the line at `line_top` in column `column` of the current page.
    fn place_hangul_object(&mut self, float: &Rc<HangulFloat>, block: &FlowBlock, line_top: i64, column: usize, content: Rect, size: Size) -> DltResult<()> {
        let Some(id) = block_id(block) else { return Ok(()) };
        let page = self.pages.len() - 1;
        if float.on_page() {
            self.hangul_floats.found.insert(id.clone(), page);
        }
        if !self.hangul_floats.placed.insert(id.clone()) {
            return Ok(());
        }
        let sheet = self.current_content(content);
        let mut slot = (page, column);
        let mut area = self.column_rect(sheet, column);
        let (mut table, whole) = match block {
            FlowBlock::Table(t) => {
                let table = self.float_table(t)?;
                let run = self.table_run(&mut table.clone(), HangulSplit::Whole, None, i64::MAX, 0)?;
                (Some(table), run.into_iter().flatten().next().unwrap_or_default())
            }
            FlowBlock::Image(node) => (None, self.float_picture(node)),
            FlowBlock::Opaque { id, .. } => (None, self.float_drawing(id)),
            _ => return Ok(()),
        };
        let (width, height) = (whole.width, whole.unit.height);
        let (x_base, x_span) = match float.horizontal.from {
            HangulFrom::Para | HangulFrom::Column => (area.x, area.width),
            HangulFrom::Page => (content.x, content.width),
            HangulFrom::Paper => (0, size.width),
        };
        let (y_base, y_span) = match float.vertical.from {
            HangulFrom::Para | HangulFrom::Column => (line_top, 0),
            HangulFrom::Page => (sheet.y, sheet.height),
            HangulFrom::Paper => (0, size.height),
        };
        let [_, above, _, below] = float.margin;
        let mut frame = Rect { x: float.left(x_base, x_span, width), y: float.top(y_base, y_span, height), width, height };
        if !float.on_page() {
            frame = float.clear_of(frame, &self.hangul_floats.covered(slot.0));
        }
        let bottom_of = |l: &Self, slot: (usize, usize), area: Rect| area.y + area.height - if slot.0 == page { l.notes_in(slot.1) } else { 0 } - below;
        let mut bottom = bottom_of(self, slot, area);
        let body = content.height - above - below;
        let cuts = table.is_some() && (float.split == HangulSplit::Cell || float.split == HangulSplit::Row && height > body);
        if cuts && frame.y + height > bottom - CUT_ABOVE_BOTTOM {
            let Some(table) = table.as_mut() else { return Ok(()) };
            let edge = |bottom: i64| bottom - CUT_ABOVE_BOTTOM;
            let pieces = self.table_run(table, float.split, Some(edge(bottom) - frame.y), body - CUT_ABOVE_BOTTOM, float.header_rows)?;
            let last = pieces.len().saturating_sub(1);
            for (index, piece) in pieces.into_iter().enumerate() {
                if index > 0 {
                    (slot, area) = self.next_slot(slot, content);
                    bottom = bottom_of(self, slot, area);
                    frame.x += if matches!(float.horizontal.from, HangulFrom::Para | HangulFrom::Column) { area.x - x_base } else { 0 };
                    frame.y = area.y + above;
                }
                let Some(piece) = piece else { continue };
                frame.height = piece.unit.height;
                let held = Rect { height: if index < last { (bottom + below - frame.y).max(frame.height) } else { frame.height }, ..frame };
                self.show_hangul_object(float, slot.0, frame, held, piece.unit);
            }
            return Ok(());
        }
        // A picture that does not flow with the text stays where its anchor puts it.
        let moves = !float.on_page() && (table.is_some() || float.flow_with_text);
        while moves && frame.y + height > bottom && frame.y > area.y + above {
            (slot, area) = self.next_slot(slot, content);
            bottom = bottom_of(self, slot, area);
            frame.x = if matches!(float.horizontal.from, HangulFrom::Para | HangulFrom::Column) { float.left(area.x, area.width, width) } else { frame.x };
            frame.y = area.y + above;
            frame = float.clear_of(frame, &self.hangul_floats.covered(slot.0));
        }
        self.show_hangul_object(float, slot.0, frame, frame, whole.unit);
        Ok(())
    }

    /// Draws `unit` at `frame` on page `page`, and holds `held` against the lines of that page.
    fn show_hangul_object(&mut self, float: &Rc<HangulFloat>, page: usize, frame: Rect, held: Rect, mut unit: Unit) {
        translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, frame.x, frame.y);
        for id in &unit.blocks {
            self.hangul_floats.extents.push((page, id.clone(), frame));
        }
        self.hangul_floats.held.push(Held { page, frame: held, float: float.clone() });
        if page < self.pages.len() {
            self.draw_hangul_object(page, float, unit);
        } else {
            self.hangul_floats.later.push(Later { page, float: float.clone(), unit });
        }
    }

    fn draw_hangul_object(&mut self, page: usize, float: &HangulFloat, mut unit: Unit) {
        self.record_links(&unit.regions, page);
        let page_id = self.pages[page].id.clone();
        self.links.extend(unit.text_links.drain(..).map(|link| SceneLink { page_id: page_id.clone(), node_id: link.node_id, bounds: link.bounds, url: link.url }));
        let target = &mut self.pages[page];
        target.source_map.append(&mut unit.regions);
        target.node_clips.append(&mut unit.clips);
        match float.wrap {
            HangulWrap::InFront => self.hangul_floats.layers.push((page, true, float.order, unit.items)),
            HangulWrap::Behind => self.hangul_floats.layers.push((page, false, float.order, unit.items)),
            _ => target.primitives.append(&mut unit.items),
        }
    }

    /// Draws what was left for the page that starts now, and shows the objects relative to the page or the paper whose anchors the pass
    /// before put on it.
    pub(super) fn hangul_page_started(&mut self) {
        if self.hangul_floats.is_empty() {
            return;
        }
        let page = self.pages.len() - 1;
        let (now, later) = std::mem::take(&mut self.hangul_floats.later).into_iter().partition(|later| later.page <= page);
        self.hangul_floats.later = later;
        let now: Vec<Later> = now;
        for Later { float, unit, .. } in now {
            self.draw_hangul_object(page, &float, unit);
        }
        let Some((_, size, content)) = self.frame.clone() else { return };
        let ids: Vec<Id> = self.hangul_floats.hints.iter().filter(|(_, &hint)| hint == page).map(|(id, _)| id.clone()).collect();
        for id in ids {
            let (float, block) = (self.hangul_floats.floats[&id].clone(), self.hangul_floats.blocks[&id].clone());
            if let Err(error) = self.place_hangul_object(&float, &block, content.y, 0, content, size) {
                self.hangul_floats.error.get_or_insert(error);
            }
            self.hangul_floats.found.remove(&id);
        }
    }

    /// Adds the pages that the objects of the section still need, and gives their extents.
    pub(super) fn finish_hangul_section(&mut self, section_id: &str, size: Size, extents: &mut Extents) {
        while !self.hangul_floats.later.is_empty() {
            self.new_page(section_id, size);
        }
        for (page, id, rect) in std::mem::take(&mut self.hangul_floats.extents) {
            extents.add(page, &id, rect);
        }
    }

    /// Turns the turned pictures of the drawing objects ([`HangulDrawing::turns`]) on the pages they are on.
    pub(super) fn turn_pictures(&mut self) {
        let turns: BTreeMap<&Id, (i32, bool)> = self.hangul.drawings.values().flat_map(|drawing| &drawing.turns).map(|(id, turn)| (id, *turn)).collect();
        if turns.is_empty() {
            return;
        }
        for page in &mut self.pages {
            for primitive in &page.primitives {
                let Primitive::Image { node_id, bounds, .. } = primitive else { continue };
                if let Some(&(rotation_millidegrees, flip_v)) = turns.get(node_id) {
                    page.node_transforms.push(NodeTransform { node_id: node_id.clone(), bounds: *bounds, rotation_millidegrees, flip_h: false, flip_v });
                }
            }
        }
    }

    /// Puts the objects behind the text below it and those in front of it above, by their order.
    pub(super) fn merge_hangul_layers(&mut self) {
        let mut layers = std::mem::take(&mut self.hangul_floats.layers);
        layers.sort_by_key(|&(_, _, order, _)| order);
        let (front, behind): (Vec<_>, Vec<_>) = layers.into_iter().partition(|layer| layer.1);
        for (page, _, _, items) in behind.into_iter().rev() {
            self.pages[page].primitives.splice(0..0, items);
        }
        for (page, _, _, mut items) in front {
            self.pages[page].primitives.append(&mut items);
        }
    }

    /// A floating picture at its own size, from its top left.
    fn float_picture(&mut self, node: &Node) -> TablePiece {
        let width = node.bounds.width.max(1);
        let line = self.hangul.object_lines.remove(&node.id);
        let mut unit = self.image_unit(node, width, None);
        if let Some(line) = line {
            self.hangul.object_lines.insert(node.id.clone(), line);
        }
        (unit.trailing, unit.gap_before, unit.gap_after) = (0, 0, 0);
        TablePiece { width, unit }
    }

    fn float_drawing(&self, id: &Id) -> TablePiece {
        let Some(drawing) = self.hangul.drawings.get(id).cloned() else { return TablePiece::default() };
        TablePiece { width: drawing.width, unit: Unit { height: drawing.height, items: drawing.primitives, clips: drawing.clips, ..Unit::default() } }
    }
}

// ---------------------------------------------------------------------- cells

/// A cell of a floating table.
#[derive(Clone)]
struct FloatCell {
    row: usize,
    rows: usize,
    x: i64,
    width: i64,
    insets: CellInsets,
    cell: Rc<TableCell>,
    flow: CellFlow,
    /// The top of the part of the cell that is on the current page, in the piece.
    start: i64,
}

/// Where the content of a cell goes on: the block, and in it the first cluster of the next line, or the next unit of another block.
#[derive(Clone, Default)]
struct CellFlow {
    block: usize,
    start: usize,
    line_no: usize,
    /// The objects of that paragraph placed already, or left for the next page.
    objects: usize,
    /// The objects that did not fit: they stand at the top of the next part.
    left: Vec<(Rc<HangulFloat>, Rc<FlowBlock>)>,
    continued: bool,
    done: bool,
}

/// The part of a cell's content in some room, from the top of its content area.
struct CellPart {
    units: Vec<(i64, Unit)>,
    bottom: i64,
    /// Whether anything new was placed.
    any: bool,
}

/// A floating table laid out for its cuts ([`Layouter::table_run`]).
#[derive(Clone)]
pub(super) struct FloatTable {
    id: Id,
    style: Style,
    width: i64,
    /// The least height of each row.
    least: Vec<i64>,
    cells: Vec<FloatCell>,
}

/// The part of a table on one page, or a picture.
#[derive(Default)]
struct TablePiece {
    width: i64,
    unit: Unit,
}

impl<'r> Layouter<'r> {
    /// The content of a table cell that holds floating objects [10].
    pub(super) fn hangul_column(&mut self, blocks: &[FlowBlock], width: i64) -> DltResult<Column> {
        let mut flow = CellFlow::default();
        let part = self.fill_cell(blocks, &mut flow, width, None, true)?;
        let mut column = Column { height: part.bottom, items: vec![], regions: vec![], text_lines: vec![], text_links: vec![], clips: vec![], trailing: 0 };
        for (top, mut unit) in part.units {
            column.text_lines.extend(unit.items.iter().filter(|p| is_line_text(p)).map(|_| top));
            column.items.append(&mut unit.items);
            column.regions.append(&mut unit.regions);
            column.text_links.append(&mut unit.text_links);
            column.clips.append(&mut unit.clips);
        }
        Ok(column)
    }

    /// Places the content of a cell from `flow` on, `width` wide, down to `room` (None: all of it). `force` places the first line even
    /// when it is taller than the room. The units are in the coordinates of the content area.
    fn fill_cell(&mut self, blocks: &[FlowBlock], flow: &mut CellFlow, width: i64, room: Option<i64>, force: bool) -> DltResult<CellPart> {
        let column = (0, width);
        let mut part = CellPart { units: Vec::new(), bottom: 0, any: false };
        let (mut under, mut over) = (Vec::new(), Vec::new());
        let mut held: Vec<(Rect, Rc<HangulFloat>)> = Vec::new();
        let mut extents = Extents::default();
        // The bottom of the last unit with its spacing, that spacing, and what of it the end of the cell does not count.
        let (mut y, mut pending, mut trailing) = (0, 0, 0);
        let mut first = true;
        let fits = |bottom: i64, any: bool| room.is_none_or(|room| bottom <= room) || force && !any;
        // The objects left by the page before stand at its top, without their offsets [7].
        let mut waiting = std::mem::take(&mut flow.left);
        let mut moved = true;
        let mut line_top = 0;
        'blocks: loop {
            // The objects whose anchors were reached, then the next line.
            for (float, block) in std::mem::take(&mut waiting) {
                let piece = match &*block {
                    FlowBlock::Table(t) => {
                        let mut table = self.float_table(t)?;
                        self.table_run(&mut table, HangulSplit::Whole, None, i64::MAX, 0)?.into_iter().flatten().next().unwrap_or_default()
                    }
                    FlowBlock::Image(node) => self.float_picture(node),
                    FlowBlock::Opaque { id, .. } => self.float_drawing(id),
                    _ => continue,
                };
                let mut unit = piece.unit;
                let height = unit.height;
                let top = if moved { float.margin[1] } else { line_top + float.margin[1] + float.vertical.offset.max(0) };
                let frame = Rect { x: float.left(0, width, piece.width), y: top, width: piece.width, height };
                let others: Vec<(Rect, [i64; 4])> = held.iter().filter(|(_, f)| f.in_flow()).map(|(rect, f)| (*rect, f.margin)).collect();
                let frame = float.clear_of(frame, &others);
                let bottom = frame.y + height + float.margin[3];
                if !fits(bottom, part.any) {
                    flow.left.push((float, block));
                    continue;
                }
                translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, frame.x, frame.y);
                for id in std::mem::take(&mut unit.blocks) {
                    extents.add(0, &id, frame);
                }
                part.bottom = part.bottom.max(bottom);
                part.any = true;
                held.push((frame, float.clone()));
                match float.wrap {
                    HangulWrap::Behind => under.push((float.order, frame.y, unit)),
                    HangulWrap::InFront => over.push((float.order, frame.y, unit)),
                    _ => part.units.push((frame.y, unit)),
                }
            }
            moved = false;
            while blocks.get(flow.block).is_some_and(|block| self.hangul_floats.holds(block)) {
                flow.block += 1;
            }
            let Some(block) = blocks.get(flow.block) else {
                flow.done = flow.left.is_empty();
                part.bottom = part.bottom.max(y + pending - trailing);
                break;
            };
            let obstacles: Vec<Obstacle> = held.iter().filter_map(|(frame, float)| float.obstacle(*frame, column)).collect();
            let gap = |unit: &Unit| if !first { y + pending + unit.gap_before } else if flow.continued { 0 } else { unit.gap_before };
            let (unit, top, next) = match block {
                FlowBlock::Paragraph(p) => {
                    let shaped = self.shaped_once(p)?;
                    let langs = self.cluster_langs(p, &shaped.clusters);
                    let objects = self.hangul_floats.objects_of(p);
                    let mut broken = self.break_for(p, &shaped, flow.start, flow.line_no, &[column]);
                    let mut found = Room { top: 0, spans: vec![column] };
                    for _ in 0..=MAX_BREAKS {
                        let takes = |width: i64| flow.start >= shaped.clusters.len() || self.first_word_fits(&shaped.clusters, flow.start, &p.format, width, &p.id, flow.line_no, &langs);
                        found = room_for(&obstacles, column, gap(&broken.unit), glyphs(&broken.unit), &takes);
                        if found.spans == broken.spans {
                            break;
                        }
                        broken = self.break_for(p, &shaped, flow.start, flow.line_no, &found.spans);
                    }
                    let fits_here = fits(found.top + glyphs(&broken.unit), part.any);
                    let anchored = anchored_until(&objects, flow.objects, broken.end, broken.last);
                    if fits_here && anchored > flow.objects {
                        waiting = objects[flow.objects..anchored].to_vec();
                        flow.objects = anchored;
                        line_top = found.top;
                        if !HangulFloats::keeps_line(p, &objects) {
                            continue 'blocks;
                        }
                    }
                    let next = if broken.last { None } else { Some((broken.end, flow.line_no + 1)) };
                    (broken.unit, found.top, next)
                }
                _ => {
                    let units = self.block_units(block, width, None)?;
                    let count = units.len();
                    let Some(unit) = units.into_iter().nth(flow.start) else {
                        flow.block += 1;
                        flow.start = 0;
                        continue;
                    };
                    let below: Vec<Obstacle> = obstacles.into_iter().filter(|o| o.mode == WrapMode::TopAndBottom).collect();
                    let top = room_for(&below, column, gap(&unit), glyphs(&unit), &|_| true).top;
                    let next = (flow.start + 1 < count).then_some((flow.start + 1, 0));
                    (unit, top, next)
                }
            };
            if !fits(top + glyphs(&unit), part.any) {
                break;
            }
            (y, pending, trailing) = (top + unit.height, unit.gap_after, unit.trailing);
            part.bottom = part.bottom.max(top + glyphs(&unit));
            part.any = true;
            first = false;
            let mut unit = unit;
            translate_all(&mut unit.items, &mut unit.regions, &mut unit.text_links, &mut unit.clips, 0, top);
            for id in std::mem::take(&mut unit.blocks) {
                extents.add(0, &id, Rect { x: 0, y: top, width, height: unit.height });
            }
            part.units.push((top, unit));
            match next {
                Some((start, line_no)) => (flow.start, flow.line_no) = (start, line_no),
                None => (flow.block, flow.start, flow.line_no, flow.objects) = (flow.block + 1, 0, 0, 0),
            }
        }
        flow.continued = true;
        under.sort_by_key(|&(order, _, _)| order);
        over.sort_by_key(|&(order, _, _)| order);
        part.units.splice(0..0, under.into_iter().map(|(_, top, unit)| (top, unit)));
        part.units.extend(over.into_iter().map(|(_, top, unit)| (top, unit)));
        part.units.push((0, Unit { regions: extents.take().into_iter().map(|(_, region)| region).collect(), ..Default::default() }));
        Ok(part)
    }

    /// The paragraph shaped, once in a pass: a cut table lays the same cells out several times.
    fn shaped_once(&mut self, p: &Paragraph) -> DltResult<Rc<Shaped>> {
        if let Some(shaped) = self.hangul_floats.shaped.get(&p.id) {
            return Ok(shaped.clone());
        }
        let shaped = Rc::new(self.shape_paragraph(p)?);
        self.hangul_floats.shaped.insert(p.id.clone(), shaped.clone());
        Ok(shaped)
    }

    /// The cells of a floating table on its column grid, and the least height of its rows.
    fn float_table(&mut self, t: &Table) -> DltResult<FloatTable> {
        if self.depth >= MAX_NESTING {
            return Err(DltError::unsupported(format!("Tables nested deeper than {MAX_NESTING} levels are not supported")));
        }
        let padding = self.table_insets.get(&t.id).map_or(CELL_PADDING, |frame| frame.cell_padding);
        let grid = self.table_grid(t, t.column_widths.iter().sum())?;
        let mut left = vec![0; grid.cols.len() + 1];
        for (k, width) in grid.cols.iter().enumerate() {
            left[k + 1] = left[k] + width;
        }
        let own_padding = t.rows.iter().flatten().any(|cell| !cell.padding.is_empty());
        let empty = if own_padding { 1 } else { padding[0] + padding[2] + 1 };
        let mut least = vec![empty; t.rows.len()];
        if let Some(heights) = self.hangul.row_heights.get(&t.id).filter(|heights| heights.len() == least.len()) {
            least.iter_mut().zip(heights).for_each(|(least, height)| *least = (*least).max(*height));
        }
        let cells = grid
            .placed
            .iter()
            .map(|at| FloatCell {
                row: at.row,
                rows: at.rs,
                x: left[at.col],
                width: left[at.col + at.cs] - left[at.col],
                insets: cell_insets(at.cell, padding, 0),
                cell: Rc::new(at.cell.clone()),
                flow: CellFlow::default(),
                start: 0,
            })
            .collect();
        Ok(FloatTable { id: t.id.clone(), style: t.style.clone(), width: left[grid.cols.len()], least, cells })
    }

    /// The parts of a table on the pages it takes [8, 9]: `first` is the room on the first (None: all the table needs), `room` that on
    /// each other page. The first part is None when no row fits there. The first `header` rows are drawn again on each later page.
    fn table_run(&mut self, table: &mut FloatTable, split: HangulSplit, first: Option<i64>, room: i64, header: usize) -> DltResult<Vec<Option<TablePiece>>> {
        self.depth += 1;
        let run = self.table_run_in(table, split, first, room, header);
        self.depth -= 1;
        run
    }

    fn table_run_in(&mut self, table: &mut FloatTable, split: HangulSplit, first: Option<i64>, room: i64, header: usize) -> DltResult<Vec<Option<TablePiece>>> {
        let rows = table.least.len();
        let header = header.min(rows);
        let mut pieces: Vec<Option<TablePiece>> = Vec::new();
        let piece = |id: &Id| Unit { blocks: vec![id.clone()], ..Default::default() };
        let mut unit = piece(&table.id);
        // The rows a later page repeats, as the first page drew them, and their height; the piece that begins with them.
        let mut repeat: Option<(Vec<Primitive>, i64)> = None;
        let mut header_piece = 0;
        let (mut limit, mut y, mut page_start, mut row) = (first, 0, 0, 0);
        // The height of the current row that is left after a cut.
        let mut rest: Option<i64> = None;
        // Whether the table starts at the top of its page: then a row does not move on for want of room.
        let whole_page = first.is_some_and(|first| first >= room);
        while row < rows {
            let at_top = y == page_start && (whole_page || !pieces.is_empty());
            if row == header && header > 0 && repeat.is_none() && pieces.len() == header_piece {
                repeat = Some((unit.items.clone(), y));
            }
            for cell in table.cells.iter_mut().filter(|cell| cell.row == row && rest.is_none()) {
                cell.start = y;
            }
            let least = rest.unwrap_or(table.least[row]);
            // The cells that end in the row must hold all that is left of their content.
            let mut height = least;
            for cell in table.cells.iter().filter(|cell| cell.row + cell.rows == row + 1) {
                let part = self.fill_cell(&cell.cell.blocks, &mut cell.flow.clone(), cell.inner(), None, true)?;
                height = height.max(cell.start + cell.insets.top + part.bottom + cell.insets.bottom - y);
            }
            if limit.is_none_or(|limit| y + height <= limit) || split != HangulSplit::Cell && at_top {
                for cell in table.cells.iter_mut().filter(|cell| cell.row + cell.rows == row + 1) {
                    self.draw_cell(&table.style, cell, y + height, None, &mut unit)?;
                }
                y += height;
                row += 1;
                rest = None;
                continue;
            }
            let limit_now = limit.unwrap_or(i64::MAX);
            let mut cut = 0;
            let mut starts = at_top;
            // The rows that are repeated go whole to the next page.
            if split == HangulSplit::Cell && (at_top || row >= header) {
                // The lines that fit above the cut; a row starts here only when a line of it does.
                let mut texts = 0;
                for cell in table.cells.iter().filter(|cell| cell.row <= row && row < cell.row + cell.rows) {
                    let inside = limit_now - cell.start - cell.insets.top - cell.insets.bottom;
                    let part = self.fill_cell(&cell.cell.blocks, &mut cell.flow.clone(), cell.inner(), Some(inside), at_top)?;
                    starts |= part.any && cell.row == row;
                    if part.any {
                        texts = texts.max(cell.start + cell.insets.top + part.bottom + cell.insets.bottom - y);
                    }
                }
                if starts {
                    cut = texts.max(least.min(limit_now - y));
                }
            }
            if y + cut > 0 {
                let mut done = true;
                for cell in table.cells.iter_mut().filter(|cell| row < cell.row + cell.rows && (cell.row < row || cut > 0 && cell.row == row)) {
                    self.draw_cell(&table.style, cell, y + cut, Some(at_top), &mut unit)?;
                    done &= cell.flow.done || cell.row + cell.rows > row + 1;
                }
                if cut > 0 {
                    let left = least - cut;
                    if done && left < LEAST_REST {
                        row += 1;
                        rest = None;
                    } else {
                        rest = Some(left.max(0));
                    }
                }
                unit.height = y + cut;
                pieces.push(Some(TablePiece { width: table.width, unit: std::mem::replace(&mut unit, piece(&table.id)) }));
            } else {
                pieces.push(None);
            }
            if row == 0 && rest.is_none() {
                header_piece = pieces.len();
            }
            limit = Some(room);
            (y, page_start) = (0, 0);
            if row < rows {
                if let Some((items, height)) = repeat.as_ref().filter(|_| row >= header) {
                    unit.items = items.clone();
                    (y, page_start) = (*height, *height);
                }
            }
            for cell in table.cells.iter_mut().filter(|cell| cell.row < row || rest.is_some() && cell.row == row) {
                cell.start = y;
            }
        }
        if y > page_start || pieces.is_empty() {
            unit.height = y;
            pieces.push(Some(TablePiece { width: table.width, unit }));
        }
        Ok(pieces)
    }

    /// Draws the part of a cell from its start to `end`: the rest of its content, or, where the table is cut (`cut`: whether the first line
    /// is placed even when it is too tall), what fits there. The content is aligned in the part.
    fn draw_cell(&mut self, style: &Style, cell: &mut FloatCell, end: i64, cut: Option<bool>, unit: &mut Unit) -> DltResult<()> {
        let bounds = Rect { x: cell.x, y: cell.start, width: cell.width, height: end - cell.start };
        let inside = (bounds.height - cell.insets.top - cell.insets.bottom).max(0);
        let blocks = cell.cell.clone();
        let width = cell.inner();
        let part = self.fill_cell(&blocks.blocks, &mut cell.flow, width, cut.map(|_| inside), cut.unwrap_or(true))?;
        let room = (inside - part.bottom).max(0);
        let offset = match cell.cell.vertical_align.as_deref() {
            Some("center") => room / 2,
            Some("bottom") => room,
            _ => 0,
        };
        unit.items.push(Primitive::Shape { node_id: cell.cell.id.clone(), bounds, shape: "rect".into(), style: table_cell_style(style, cell.cell.fill.as_deref()) });
        unit.regions.push(SourceRegion { node_id: cell.cell.id.clone(), bounds, logical_range: None, grapheme_rects: vec![] });
        for (_, mut content) in part.units {
            translate_all(&mut content.items, &mut content.regions, &mut content.text_links, &mut content.clips, cell.x + cell.insets.left, cell.start + cell.insets.top + offset);
            unit.items.append(&mut content.items);
            unit.regions.append(&mut content.regions);
            unit.text_links.append(&mut content.text_links);
            unit.clips.append(&mut content.clips);
        }
        Ok(())
    }
}

impl FloatCell {
    /// The width of the cell's content area.
    fn inner(&self) -> i64 {
        (self.width - self.insets.left - self.insets.right).max(1)
    }
}
