//! The text columns of Hangul documents (docs/office/hangul-columns-margin-model.md): the column definitions of a section
//! ([`HangulLayout::columns`]), the breaks between columns ([`HangulLayout::column_breaks`]) and the notes in columns
//! ([`HangulLayout::note_places`]). The names in brackets are the measured cases of that document.
//!
//! A definition is in force from the block that holds it to the next one: a zone. A section is laid out zone by zone, each with the
//! columns of its definition, under the lowest text of the zone before it. The page setup of the model (`PageSetup::columns`) holds none
//! of this: the writers cannot store it.
use super::*;
use crate::tree::block_id;

/// How the text fills the columns of a zone (`hp:colPr type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ZoneKind {
    /// 일반 다단: one column after the other. The columns are balanced where another zone follows.
    #[default]
    Newspaper,
    /// 배분 다단: balanced at the end of the section too.
    Balanced,
    /// 평행 다단: only a column break goes on to the next column.
    Parallel,
}

/// The side the first column is on (`hp:colPr layout`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ZoneDirection {
    #[default]
    Left,
    Right,
    /// Left on the pages with an odd number, right on the others (`col/layout/mirror`, `z2/mirror/start2`).
    Mirror,
}

/// The line between two columns (`hp:colLine`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZoneLine {
    pub width: i64,
    pub color: String,
}

/// One column definition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnZone {
    pub kind: ZoneKind,
    /// The columns in the order the text fills them, as (x, width) in EMU from the side the first one is on. One column, or none, is the
    /// whole width of the text area.
    pub grid: Vec<(i64, i64)>,
    pub direction: ZoneDirection,
    pub line: Option<ZoneLine>,
}

impl ColumnZone {
    /// `count` columns of the same width in `width`, `gap` apart (`col/equal`).
    pub fn equal(width: i64, count: usize, gap: i64) -> Vec<(i64, i64)> {
        let n = count.max(1) as i64;
        let column = ((width - gap * (n - 1)) / n).max(1);
        (0..n).map(|k| (k * (column + gap), column)).collect()
    }

    /// Columns whose widths and the gaps after them are shares of `width` in 1/32768 (`col/widths`). They are not made to fit: a sum over
    /// 32768 runs off the text area.
    pub fn shares(width: i64, columns: &[(i64, i64)]) -> Vec<(i64, i64)> {
        let mut x = 0;
        columns.iter().map(|&(share, gap)| {
            let column = (mul_div_round(width, share, 32768).max(1), mul_div_round(width, gap, 32768));
            let at = x;
            x += column.0 + column.1;
            (at, column.0)
        }).collect()
    }
}

/// The column definitions of a section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionColumns {
    /// The space (EMU) between the lowest text of a zone and the next zone (`hp:secPr spaceColumns`; `z2/space`).
    pub gap: i64,
    /// The definition the section starts with.
    pub first: ColumnZone,
    /// The later ones, by the id of the first block of the paragraph that holds each. It is in force for that whole paragraph
    /// (`col/mid/in-text`).
    pub rest: BTreeMap<Id, ColumnZone>,
}

impl SectionColumns {
    /// The definitions of the blocks of a section, in order: the one each block is in.
    fn zone_of<'a>(&'a self, blocks: &[FlowBlock], block: usize) -> &'a ColumnZone {
        blocks[..=block].iter().rev().find_map(|b| self.rest.get(block_id(b))).unwrap_or(&self.first)
    }

    /// The width of the columns that hold the paragraph `paragraph` of `blocks`, in the order the text fills them; empty for one column.
    pub(crate) fn widths_at(&self, blocks: &[FlowBlock], paragraph: &str) -> Vec<i64> {
        fn holds(block: &FlowBlock, id: &str) -> bool {
            block_id(block) == id || matches!(block, FlowBlock::Table(t) if t.rows.iter().flatten().flat_map(|cell| &cell.blocks).any(|b| holds(b, id)))
        }
        blocks.iter().position(|b| holds(b, paragraph)).map_or_else(Vec::new, |at| widths(self.zone_of(blocks, at)))
    }

    /// The width of the columns the section ends with; empty for one column.
    pub(crate) fn widths_at_end(&self, blocks: &[FlowBlock]) -> Vec<i64> {
        blocks.len().checked_sub(1).map_or_else(Vec::new, |last| widths(self.zone_of(blocks, last)))
    }
}

fn widths(zone: &ColumnZone) -> Vec<i64> {
    if zone.grid.len() > 1 { zone.grid.iter().map(|column| column.1).collect() } else { Vec::new() }
}

/// Where the footnotes of a page with columns stand (`hp:placement place`, docs/office/hangul-page-stories-model.md §각주).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotePlace {
    /// In the column of the reference, which alone is shorter for them.
    #[default]
    EachColumn,
    /// Under all columns, as wide as the text area.
    Merged,
    /// In the last column.
    RightMost,
}

/// The number of the first page and, by section id, the number a section starts at (0: it goes on) and the parity of its first page
/// (`Some(true)`: even). [`ZoneDirection::Mirror`] asks for the number of a page. A number given inside a section (`hp:newNum`) is not
/// counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageStarts {
    pub first: u32,
    pub sections: BTreeMap<Id, (u32, Option<bool>)>,
}

/// Where a section with columns ends, for the endnotes that follow its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnsEnd {
    /// The columns on the last page, in the order the text fills them: the left edge on the page and the width.
    pub columns: Vec<(i64, i64)>,
    /// The column the text ends in and the bottom of its text.
    pub column: usize,
    pub bottom: i64,
    /// The top of the later columns of the last page.
    pub top: i64,
}

/// The zone being laid out.
#[derive(Debug, Clone, Default)]
pub(super) struct ZoneState {
    /// The section has column definitions.
    pub active: bool,
    kind: ZoneKind,
    direction: ZoneDirection,
    /// [`SectionColumns::gap`].
    gap: i64,
    /// The bottom of the text of each column of the zone, by page and column.
    bottoms: BTreeMap<(usize, usize), i64>,
    /// The top of the zone on the page it starts on.
    top: Option<(usize, i64)>,
    /// The pages a column break of the zone is on.
    breaks: BTreeSet<usize>,
    note_place: NotePlace,
    /// The number of a page less its index.
    number_shift: i64,
}

impl<'r> Layouter<'r> {
    /// Takes the column settings of section `section_id`, whose first page is the current one.
    pub(super) fn open_hangul_section(&mut self, section_id: &str) {
        if !self.hangul_lines {
            return;
        }
        let page = self.pages.len() as i64 - 1;
        let next = page + self.zone.number_shift;
        let (start, even) = self.hangul.page_starts.sections.get(section_id).copied().unwrap_or_default();
        let first = i64::from(self.hangul.page_starts.first.max(1));
        let mut number = if start > 0 { i64::from(start) } else if page == 0 { first } else { next };
        if even.is_some_and(|even| (number % 2 == 0) != even) {
            number += 1;
        }
        self.zone = ZoneState {
            active: self.hangul.columns.contains_key(section_id),
            gap: self.hangul.columns.get(section_id).map_or(0, |columns| columns.gap),
            note_place: self.hangul.note_places.get(section_id).copied().unwrap_or_default(),
            number_shift: number - page,
            ..ZoneState::default()
        };
    }

    /// Lays out the blocks of a section with column definitions, zone by zone.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hangul_zones(&mut self, blocks: &[FlowBlock], columns: &SectionColumns, cur: &mut Cursor, content: Rect, section_id: &str, size: Size, extents: &mut Extents) -> DltResult<()> {
        let mut from = 0;
        while from < blocks.len() {
            let end = (from + 1..blocks.len()).find(|&at| columns.rest.contains_key(block_id(&blocks[at]))).unwrap_or(blocks.len());
            let (zone, slice, follows) = (columns.zone_of(blocks, from), &blocks[from..end], end < blocks.len());
            self.open_zone(zone, from > 0, cur, content, section_id, size);
            let balances = self.columns.len() > 1 && zone.kind != ZoneKind::Parallel && (follows || zone.kind == ZoneKind::Balanced) && !self.hangul_floats.move_with(slice);
            let (mut marks, mut own) = (Vec::new(), Extents::default());
            self.section_blocks(slice, 0, false, cur, content, section_id, size, &mut own, balances.then_some(&mut marks))?;
            // A page with a column break of the zone or a note in a column keeps its columns (`col/mid/break`, `z2/note/balanced-end`).
            let page = self.pages.len() - 1;
            if balances && !self.zone.breaks.contains(&page) && !self.holds_column_notes() {
                self.balance_columns(slice, &marks, false, cur, content, section_id, size, &mut own)?;
            }
            extents.absorb(own);
            if let Some(line) = &zone.line {
                self.draw_zone_lines(line, content, section_id);
            }
            from = end;
        }
        let page = self.pages.len() - 1;
        if self.columns.len() > 1 {
            let area = |k: usize| self.column_rect(content, k);
            let columns: Vec<(i64, i64)> = (0..self.columns.len()).map(|k| (area(k).x, area(k).width)).collect();
            let bottom = self.zone.bottoms.get(&(page, cur.column)).copied().unwrap_or(cur.y);
            self.column_ends.insert(section_id.to_string(), ColumnsEnd { columns, column: cur.column, bottom, top: self.column_top(1, content) });
        }
        Ok(())
    }

    /// Starts `zone`. A later zone of the section (`later`) starts under the lowest text of the page and the gap (`col/mid/short`), or on
    /// the next page when a note stands in a column of this one (`col/mid/note-above`).
    fn open_zone(&mut self, zone: &ColumnZone, later: bool, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        self.columns = if zone.grid.len() > 1 { zone.grid.clone() } else { Vec::new() };
        (self.zone.kind, self.zone.direction) = (zone.kind, zone.direction);
        self.zone.bottoms.clear();
        self.zone.breaks.clear();
        self.zone.top = None;
        if later {
            if self.holds_column_notes() {
                self.new_page(section_id, size);
                *cur = Cursor { y: content.y, pending_gap: 0, has_content: false, after_break: true, column: 0, alone_page: None };
            } else {
                self.start_zone_row(cur);
            }
        }
        let page = self.pages.len() - 1;
        self.zone.top = Some((page, if cur.has_content { cur.y + cur.pending_gap } else { cur.y }));
    }

    /// Moves the cursor to the first column under the lowest text of the page and the gap between two zones. Without text on the page it
    /// goes to the top of the page.
    fn start_zone_row(&mut self, cur: &mut Cursor) {
        let page = self.pages.len() - 1;
        let bottom = self.text_bottoms[page];
        if bottom > 0 {
            let top = bottom + self.zone.gap;
            *cur = Cursor { y: top, pending_gap: 0, has_content: true, after_break: false, column: 0, alone_page: None };
            self.continuous_top = Some((page, top));
        } else {
            cur.column = 0;
        }
    }

    /// Whether the cursor is at the top of a zone under another one: a unit that does not fit there goes to the next page, not to the next
    /// column (`z2/late/43`).
    pub(super) fn at_zone_top(&self, cur: &Cursor) -> bool {
        self.zone.active && cur.has_content && cur.column == 0 && cur.pending_gap == 0 && self.continuous_top == Some((self.pages.len() - 1, cur.y))
    }

    /// The column a unit that does not fit in the cursor's column goes to on the same page; `None` when it goes to the next page.
    pub(super) fn next_column(&self, cur: &Cursor) -> Option<usize> {
        let parallel = self.zone.active && self.zone.kind == ZoneKind::Parallel;
        (cur.column + 1 < self.column_count() && !parallel && !self.at_zone_top(cur)).then_some(cur.column + 1)
    }

    /// A column break before `block` (`columnBreak`, 단 나누기). In the last column it goes to the next page (`col/break/last`), and in
    /// parallel columns to a new row of columns (`col/type/parallel/break`). The first block of a zone has none.
    pub(super) fn hangul_column_break(&mut self, cur: &mut Cursor, content: Rect, section_id: &str, size: Size) {
        let page = self.pages.len() - 1;
        self.zone.breaks.insert(page);
        if self.column_count() == 1 {
            self.break_page(cur, content, section_id, size);
        } else if self.zone.active && self.zone.kind == ZoneKind::Parallel && cur.column + 1 == self.column_count() {
            self.start_zone_row(cur);
        } else {
            self.force_column_break(cur, content, section_id, size);
        }
    }

    /// Whether the first column of the page the layout is on is on the right.
    pub(super) fn columns_from_right(&self) -> bool {
        self.zone.active
            && match self.zone.direction {
                ZoneDirection::Left => false,
                ZoneDirection::Right => true,
                ZoneDirection::Mirror => (self.pages.len() as i64 - 1 + self.zone.number_shift) % 2 == 0,
            }
    }

    /// Notes the bottom of a unit in the cursor's column.
    pub(super) fn zone_unit_placed(&mut self, column: usize, bottom: i64) {
        if self.zone.active {
            let lowest = self.zone.bottoms.entry((self.pages.len() - 1, column)).or_insert(bottom);
            *lowest = bottom.max(*lowest);
        }
    }

    /// Drops what the zone holds of page `page` and later, before it is laid out again.
    pub(super) fn zone_rewound(&mut self, page: usize) {
        self.zone.bottoms.retain(|key, _| key.0 < page);
    }

    // ------------------------------------------------------------------ notes

    fn note_place(&self) -> Option<NotePlace> {
        (self.zone.active && self.columns.len() > 1).then_some(self.zone.note_place)
    }

    /// Whether the page holds a note that stands in a column.
    fn holds_column_notes(&self) -> bool {
        self.note_slices.last().is_some_and(|slices| !slices.is_empty()) && self.zone.note_place != NotePlace::Merged
    }

    /// The left edge and the width of the notes that go with column `column`; `None` for the whole text area.
    pub(super) fn note_column(&self, content: Rect, column: usize) -> Option<(i64, i64)> {
        let column = match self.note_place()? {
            NotePlace::EachColumn => column,
            NotePlace::Merged => return None,
            NotePlace::RightMost => self.columns.len() - 1,
        };
        let area = self.column_rect(content, column);
        Some((area.x, area.width))
    }

    /// The room the notes of the page take in column `column`.
    pub(super) fn notes_in(&self, column: usize) -> i64 {
        if self.spares(column) { 0 } else { self.page_notes }
    }

    /// Whether the notes of column `column` stand in another one.
    fn spares(&self, column: usize) -> bool {
        self.note_place() == Some(NotePlace::RightMost) && column + 1 < self.columns.len()
    }

    /// The bottom of the text above the notes of a unit that ends at `bottom` in column `column`.
    pub(super) fn text_above_notes(&self, bottom: i64, column: usize, content: Rect) -> i64 {
        if self.spares(column) { self.column_top(column + 1, content) } else { bottom }
    }

    /// The cursor went to the next column of the page: notes that stand in each column start over there.
    pub(super) fn column_started(&mut self) {
        if self.note_place() == Some(NotePlace::EachColumn) {
            self.page_notes = 0;
            self.page_has_notes = false;
            self.notes_split = false;
            self.carry_placed = false;
        }
    }

    // ------------------------------------------------------------------ lines

    /// Draws the lines of the zone on each of its pages: in the middle of each gap, from the top of the zone to the lower of the texts on
    /// both sides (`col/line/three`), also beside a column without text (`col/line/half`).
    fn draw_zone_lines(&mut self, line: &ZoneLine, content: Rect, section_id: &str) {
        if self.columns.len() < 2 || line.width <= 0 {
            return;
        }
        let pages: BTreeSet<usize> = self.zone.bottoms.keys().map(|key| key.0).collect();
        let style = Style { fill: "none".into(), stroke: line.color.clone(), stroke_width: line.width, ..Style::default() };
        for page in pages {
            let top = self.zone.top.filter(|top| top.0 == page).map_or(content.y, |top| top.1);
            let right = match self.zone.direction {
                ZoneDirection::Left => false,
                ZoneDirection::Right => true,
                ZoneDirection::Mirror => (page as i64 + self.zone.number_shift) % 2 == 0,
            };
            for k in 1..self.columns.len() {
                let bottom = |column: usize| self.zone.bottoms.get(&(page, column)).copied();
                let Some(bottom) = bottom(k - 1).max(bottom(k)) else { continue };
                let (left, next) = (self.columns[k - 1], self.columns[k]);
                let middle = (left.0 + left.1 + next.0) / 2;
                let x = content.x + if right { content.width - middle } else { middle };
                self.pages[page].primitives.push(Primitive::Line { node_id: section_id.to_string(), from: Point { x, y: top }, to: Point { x, y: bottom }, style: style.clone(), arrow: false });
            }
        }
    }
}
