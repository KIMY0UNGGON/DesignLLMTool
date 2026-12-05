//! 보기 탭 (표시, 확대/축소, 창). 눈금선 and 머리글 are sheet view attributes; 확대/축소 is the sheet's zoom scale. 선택 영역
//! 확대/축소 picks the zoom that fills the grid area with the selection's width. 나누기 splits the window at the top-left
//! corner of the active cell (`SetWindowSplit`, positions in twips); choosing it again removes the split. 수식 입력줄 is a
//! UI setting and is not saved in the file.
//!
//! A split has up to four panes: a top and a bottom row band, a left and a right column band. Each pane is drawn in its own
//! scroll area. The two panes of a row band share its vertical offset, the two of a column band share its horizontal offset.
//! The offsets (`Scroll`) are saved as the first visible cell of the top-left pane (`sheetView/@topLeftCell`) and the first
//! cell of the bottom-right pane (`pane/@topLeftCell`).


use super::x5g::*;
use super::*;
pub use designllm_contracts::{OfficeEdit, WorkbookSplitPanes};

/// Twips per pixel at 100 % (a pixel is 0.75 pt and a twip is 1/20 pt).
pub const TWIPS_PER_PIXEL: f32 = 15.0;

/// One pane of a split. `row` and `col` name its band: 0 is the top or left band, 1 the bottom or right band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    pub row: usize,
    pub col: usize,
    pub rect: Rect,
}

impl Pane {
    /// Key of the pane in widget ids, so that one cell can sit in two panes without the ids clashing.
    pub fn key(&self) -> usize {
        self.row * 2 + self.col
    }

    /// Whether the pane shows the column headings (top band) and the row headings (left band). Excel draws each heading once
    /// per band: the top-right pane has column headings only, the bottom-left pane row headings only.
    pub fn headings(&self) -> (bool, bool) {
        (self.row == 0, self.col == 0)
    }
}

/// The split of the file in px at the sheet's zoom, measured from the top-left corner of the cell area. 0 = no split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub x: f32,
    pub y: f32,
}

impl Layout {
    pub fn of(split: Option<&WorkbookSplitPanes>, zoom: f32) -> Self {
        let px = |twips: f64| if twips > 0.0 { twips as f32 / TWIPS_PER_PIXEL * zoom } else { 0.0 };
        split.map_or(Self { x: 0.0, y: 0.0 }, |s| Self { x: px(s.x_split), y: px(s.y_split) })
    }

    pub fn is_split(&self) -> bool {
        self.x > 0.0 || self.y > 0.0
    }

    /// The panes over `area`, the window's grid area. Split positions are measured from the cell area, which starts after
    /// the row headings (`gutter`) and the column headings (`header`). Without a split there is one pane that fills `area`.
    pub fn panes(&self, area: Rect, gutter: f32, header: f32) -> Vec<Pane> {
        let x = if self.x > 0.0 && gutter + self.x < area.width() { self.x } else { 0.0 };
        let y = if self.y > 0.0 && header + self.y < area.height() { self.y } else { 0.0 };
        let (vx, hy) = (area.left() + gutter + x, area.top() + header + y);
        let pane = |row: usize, col: usize, rect: Rect| Pane { row, col, rect };
        match (x > 0.0, y > 0.0) {
            (false, false) => vec![pane(0, 0, area)],
            (false, true) => vec![
                pane(0, 0, Rect::from_min_max(area.min, Pos2::new(area.right(), hy))),
                pane(1, 0, Rect::from_min_max(Pos2::new(area.left(), hy), area.max)),
            ],
            (true, false) => vec![
                pane(0, 0, Rect::from_min_max(area.min, Pos2::new(vx, area.bottom()))),
                pane(0, 1, Rect::from_min_max(Pos2::new(vx, area.top()), area.max)),
            ],
            (true, true) => vec![
                pane(0, 0, Rect::from_min_max(area.min, Pos2::new(vx, hy))),
                pane(0, 1, Rect::from_min_max(Pos2::new(vx, area.top()), Pos2::new(area.right(), hy))),
                pane(1, 0, Rect::from_min_max(Pos2::new(area.left(), hy), Pos2::new(vx, area.bottom()))),
                pane(1, 1, Rect::from_min_max(Pos2::new(vx, hy), area.max)),
            ],
        }
    }
}

/// The scroll state of the panes. `y` holds the vertical offsets of the top and bottom row bands and `x` the horizontal
/// offsets of the left and right column bands, in px at the sheet's zoom. `active` is the band pair of the active pane. `sheet`
/// is the sheet the offsets belong to (None while no split is on). `dirty` marks offsets not yet saved to the file. `zoom` and
/// `mdw` are the values of the last frame, which the 나누기 command needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    pub y: [f32; 2],
    pub x: [f32; 2],
    pub active: (usize, usize),
    pub sheet: Option<usize>,
    pub dirty: bool,
    /// Frames since the offsets last changed. They are saved once they have been still for a few frames, so a wheel
    /// scroll writes one edit instead of one per frame.
    pub quiet: u32,
    pub zoom: f32,
    pub mdw: f64,
}

impl Default for Scroll {
    fn default() -> Self {
        Self { y: [0.0; 2], x: [0.0; 2], active: (0, 0), sheet: None, dirty: false, quiet: 0, zoom: 1.0, mdw: 7.0 }
    }
}

impl Scroll {
    /// Records a change of an offset.
    pub fn touch(&mut self) {
        self.dirty = true;
        self.quiet = 0;
    }
}

/// Moves the offset `px` of a band that shows `visible` px, the least that brings the cell `index` (one-based) into view.
pub fn follow(axis: &Axis, px: &mut f32, visible: f32, index: u32) {
    let (top, bottom) = (axis.offset(index), axis.offset(index + 1));
    if top < *px {
        *px = top;
    } else if bottom > *px + visible {
        // The least scroll that shows the cell's bottom edge; a cell taller than the band shows its top edge instead.
        *px = (bottom - visible).min(top);
    }
}

/// The cell boundary that a split bar dropped `px` pixels (zoomed) from the top-left of the cell area makes. The offset is
/// measured from the first visible cell `from` of the band. The boundary is the cell edge nearest to the drop, one-based.
pub fn drop_boundary(axis: &Axis, from: u32, px: f32, limit: u32) -> u32 {
    let target = axis.offset(from) + px.max(0.0);
    let mut cell = axis.at(target, limit);
    if target - axis.offset(cell) > axis.size(cell) / 2.0 {
        cell += 1;
    }
    cell.max(from)
}

/// Twips at 100 % for a zoomed distance of `px` pixels.
pub fn twips(px: f32, zoom: f32) -> u32 {
    (px / zoom * TWIPS_PER_PIXEL).round().max(0.0) as u32
}

/// The `SetWindowSplit` edit that writes a split. `x` and `y` are twips (0 = no split in that direction). `top_left` is the first
/// visible cell of the top-left pane and `bottom_right` the first cell of the bottom-right pane (both one-based). The engine
/// reads a split direction from a non-zero index, so the bottom-right origin is at least the second cell while the split is on.
pub fn window_split(x: u32, y: u32, top_left: (u32, u32), bottom_right: (u32, u32), active: Option<(u32, u32)>) -> OfficeEdit {
    OfficeEdit::SetWindowSplit {
        row: if y > 0 { bottom_right.0.max(2) - 1 } else { 0 },
        column: if x > 0 { bottom_right.1.max(2) - 1 } else { 0 },
        x,
        y,
        view_row: top_left.0.max(1) - 1,
        view_column: top_left.1.max(1) - 1,
        active: active.map(|(row, column)| a1(row.max(1), column.max(1))),
        // Each pane keeps the selection it has in the sheet; the desktop does not track per-pane selections yet.
        selections: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(default: f32) -> Axis {
        Axis { default, changes: Vec::new() }
    }

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(width, height))
    }

    fn split(x: f32, y: f32) -> Layout {
        Layout { x, y }
    }

    fn window_parts(edit: OfficeEdit) -> (u32, u32, u32, u32, u32, u32) {
        match edit {
            OfficeEdit::SetWindowSplit { row, column, x, y, view_row, view_column, .. } => (row, column, x, y, view_row, view_column),
            other => panic!("expected SetWindowSplit, got {other:?}"),
        }
    }

    #[test]
    fn x5g_drop_boundary_snaps_to_the_nearest_cell_edge() {
        // Cells are 20 px. A drop at 45 px is nearer to the edge at 40 px, which is the start of cell 3.
        assert_eq!(drop_boundary(&axis(20.0), 1, 45.0, 100), 3);
        // 55 px is nearer to the edge at 60 px, the start of cell 4.
        assert_eq!(drop_boundary(&axis(20.0), 1, 55.0, 100), 4);
        // Measured from cell 5 (offset 80 px), 45 px lands on the edge at 120 px, which is the start of cell 7.
        assert_eq!(drop_boundary(&axis(20.0), 5, 45.0, 100), 7);
    }

    #[test]
    fn x5g_twips_are_fifteen_per_pixel_at_100_percent() {
        assert_eq!(twips(60.0, 1.0), 900);
        assert_eq!(twips(60.0, 2.0), 450);
    }

    #[test]
    fn x5g_layout_gives_four_panes_for_a_split_in_both_directions() {
        let panes = split(100.0, 50.0).panes(area(300.0, 200.0), 0.0, 0.0);
        let rects: Vec<_> = panes.iter().map(|p| (p.row, p.col, p.rect.min.x, p.rect.min.y, p.rect.max.x, p.rect.max.y)).collect();
        assert_eq!(rects, vec![
            (0, 0, 10.0, 20.0, 110.0, 70.0),
            (0, 1, 110.0, 20.0, 310.0, 70.0),
            (1, 0, 10.0, 70.0, 110.0, 220.0),
            (1, 1, 110.0, 70.0, 310.0, 220.0),
        ]);
        assert_eq!(panes.iter().map(Pane::key).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn x5g_layout_gives_two_panes_for_a_single_direction_and_one_without_a_split() {
        let rows = split(0.0, 50.0).panes(area(300.0, 200.0), 0.0, 0.0);
        assert_eq!(rows.iter().map(|p| (p.row, p.col)).collect::<Vec<_>>(), vec![(0, 0), (1, 0)]);
        assert_eq!(rows[1].rect.height(), 150.0);
        let cols = split(100.0, 0.0).panes(area(300.0, 200.0), 0.0, 0.0);
        assert_eq!(cols.iter().map(|p| (p.row, p.col)).collect::<Vec<_>>(), vec![(0, 0), (0, 1)]);
        assert_eq!(cols[0].rect.width(), 100.0);
        let none = split(0.0, 0.0).panes(area(300.0, 200.0), 0.0, 0.0);
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].rect, area(300.0, 200.0));
    }

    #[test]
    fn x5g_split_positions_start_after_the_headings() {
        // The row headings take 10 px on the left and the column headings 5 px on the top: the split is 100 px and 50 px into
        // the cell area, so the bars sit at x = 120 and y = 75.
        let panes = split(100.0, 50.0).panes(area(300.0, 200.0), 10.0, 5.0);
        let rects: Vec<_> = panes.iter().map(|p| (p.rect.min.x, p.rect.min.y, p.rect.max.x, p.rect.max.y)).collect();
        assert_eq!(rects, vec![(10.0, 20.0, 120.0, 75.0), (120.0, 20.0, 310.0, 75.0), (10.0, 75.0, 120.0, 220.0), (120.0, 75.0, 310.0, 220.0)]);
    }

    #[test]
    fn x5g_follow_brings_a_cell_into_the_band() {
        let axis = axis(20.0);
        let mut px = 0.0;
        follow(&axis, &mut px, 100.0, 10); // cell 10 spans 180..200 px: the least scroll puts its bottom edge at the window's bottom
        assert_eq!(px, 100.0);
        follow(&axis, &mut px, 100.0, 3); // cell 3 spans 40..60, above the window
        assert_eq!(px, 40.0);
        follow(&axis, &mut px, 100.0, 5); // cell 5 spans 80..100, already visible
        assert_eq!(px, 40.0);
    }

    #[test]
    fn x5g_headings_sit_on_the_top_and_left_bands() {
        let panes = split(100.0, 50.0).panes(area(300.0, 200.0), 0.0, 0.0);
        let headings: Vec<_> = panes.iter().map(Pane::headings).collect();
        assert_eq!(headings, vec![(true, true), (true, false), (false, true), (false, false)]);
    }

    #[test]
    fn x5g_window_split_writes_the_origins_the_engine_reads() {
        // Top-left pane starts at B3, bottom-right pane at E9, split at 300 and 600 twips.
        let edit = window_split(600, 300, (3, 2), (9, 5), Some((9, 5)));
        assert_eq!(window_parts(edit), (8, 4, 600, 300, 2, 1));
        // A horizontal split only: no column split, so the column of the bottom pane is not written.
        let edit = window_split(0, 300, (1, 1), (5, 1), None);
        assert_eq!(window_parts(edit), (4, 0, 0, 300, 0, 0));
    }

    #[test]
    fn x5g_window_split_keeps_a_split_present_at_the_second_cell() {
        // A bottom origin at the first cell would read as no split, so it is written as the second cell.
        let edit = window_split(0, 300, (1, 1), (1, 1), None);
        assert_eq!(window_parts(edit).0, 1);
    }
}
