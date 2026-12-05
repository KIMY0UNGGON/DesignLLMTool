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
use designllm_contracts::{OfficeEdit, WorkbookSplitPanes};

/// Twips per pixel at 100 % (a pixel is 0.75 pt and a twip is 1/20 pt).
pub(in crate::app) const TWIPS_PER_PIXEL: f32 = 15.0;

/// One pane of a split. `row` and `col` name its band: 0 is the top or left band, 1 the bottom or right band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Pane {
    pub row: usize,
    pub col: usize,
    pub rect: Rect,
}

impl Pane {
    /// Key of the pane in widget ids, so that one cell can sit in two panes without the ids clashing.
    pub(in crate::app) fn key(&self) -> usize {
        self.row * 2 + self.col
    }

    /// Whether the pane shows the column headings (top band) and the row headings (left band). Excel draws each heading once
    /// per band: the top-right pane has column headings only, the bottom-left pane row headings only.
    pub(in crate::app) fn headings(&self) -> (bool, bool) {
        (self.row == 0, self.col == 0)
    }
}

/// The split of the file in px at the sheet's zoom, measured from the top-left corner of the cell area. 0 = no split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Layout {
    pub x: f32,
    pub y: f32,
}

impl Layout {
    pub(in crate::app) fn of(split: Option<&WorkbookSplitPanes>, zoom: f32) -> Self {
        let px = |twips: f64| if twips > 0.0 { twips as f32 / TWIPS_PER_PIXEL * zoom } else { 0.0 };
        split.map_or(Self { x: 0.0, y: 0.0 }, |s| Self { x: px(s.x_split), y: px(s.y_split) })
    }

    pub(in crate::app) fn is_split(&self) -> bool {
        self.x > 0.0 || self.y > 0.0
    }

    /// The panes over `area`, the window's grid area. Split positions are measured from the cell area, which starts after
    /// the row headings (`gutter`) and the column headings (`header`). Without a split there is one pane that fills `area`.
    pub(in crate::app) fn panes(&self, area: Rect, gutter: f32, header: f32) -> Vec<Pane> {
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
pub(in crate::app) struct Scroll {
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
    pub(in crate::app) fn touch(&mut self) {
        self.dirty = true;
        self.quiet = 0;
    }
}

/// Moves the offset `px` of a band that shows `visible` px, the least that brings the cell `index` (one-based) into view.
pub(super) fn follow(axis: &Axis, px: &mut f32, visible: f32, index: u32) {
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
pub(super) fn drop_boundary(axis: &Axis, from: u32, px: f32, limit: u32) -> u32 {
    let target = axis.offset(from) + px.max(0.0);
    let mut cell = axis.at(target, limit);
    if target - axis.offset(cell) > axis.size(cell) / 2.0 {
        cell += 1;
    }
    cell.max(from)
}

/// Twips at 100 % for a zoomed distance of `px` pixels.
pub(in crate::app) fn twips(px: f32, zoom: f32) -> u32 {
    (px / zoom * TWIPS_PER_PIXEL).round().max(0.0) as u32
}

/// The `SetWindowSplit` edit that writes a split. `x` and `y` are twips (0 = no split in that direction). `top_left` is the first
/// visible cell of the top-left pane and `bottom_right` the first cell of the bottom-right pane (both one-based). The engine
/// reads a split direction from a non-zero index, so the bottom-right origin is at least the second cell while the split is on.
pub(in crate::app) fn window_split(x: u32, y: u32, top_left: (u32, u32), bottom_right: (u32, u32), active: Option<(u32, u32)>) -> OfficeEdit {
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

impl DesktopApp {
    /// 보기 commands: 눈금선, 머리글, 선택 영역 확대/축소, 100 %. 나누기 goes to `split_toggle`.
    pub(in crate::app) fn view_command(&mut self, id: &str) -> Result<(), String> {
        if id == "workbook.split" {
            return self.split_toggle();
        }
        let (object_id, grid_lines, headings, selection, axes) = {
            let sheet = self.x5g_sheet()?;
            let grid = self.x5g_grid()?;
            let axes = axes(sheet.data, grid.x5g.split.mdw.max(1.0));
            (sheet.object_id.clone(), sheet.data.show_grid_lines, sheet.data.show_headers, sheet.selection, axes)
        };
        let view = |show_grid_lines: Option<bool>, show_headers: Option<bool>, zoom_scale: Option<u32>| OfficeEdit::SetSheetView { show_grid_lines, show_headers, zoom_scale };
        let edit = match id {
            "workbook.view_gridlines" => view(Some(!grid_lines), None, None),
            "workbook.view_headings" => view(None, Some(!headings), None),
            "workbook.zoom_100" => view(None, None, Some(100)),
            _ => {
                let viewport = self.x5g_grid()?.x5g.viewport_width;
                let width: f32 = (selection.0 .1..=selection.1 .1).map(|column| axes.0.size(column)).sum();
                if width <= 0.0 || viewport <= 0.0 {
                    return Err("선택 영역을 확대/축소할 수 없습니다".into());
                }
                view(None, None, Some(((viewport / width) * 100.0).floor().clamp(10.0, 400.0) as u32))
            }
        };
        self.x5g_send_needed(&object_id, vec![edit])
    }

    /// 보기 > 나누기: splits the window at the top-left corner of the active cell, or removes the split. The window keeps its
    /// first visible cell; the split bars sit at the active cell's edges.
    fn split_toggle(&mut self) -> Result<(), String> {
        let (object_id, index, active, on, axes, scroll, origin) = {
            let sheet = self.x5g_sheet()?;
            let grid = self.x5g_grid()?;
            let scroll = grid.x5g.split;
            let zoom = if scroll.zoom > 0.0 { scroll.zoom } else { 1.0 };
            let axes = axes(sheet.data, scroll.mdw.max(1.0));
            let on = sheet.data.split_panes.as_ref().is_some_and(|s| s.x_split > 0.0 || s.y_split > 0.0);
            // The first visible cell of the window: the top-left band's origin while a split is on, else the grid's view.
            let origin = if on && scroll.sheet == Some(sheet.index) {
                (axes.1.at(scroll.y[0] / zoom, MAX_ROW), axes.0.at(scroll.x[0] / zoom, MAX_COL))
            } else {
                grid.view_origin
            };
            (sheet.object_id.clone(), sheet.index, sheet.active, on, axes, scroll, origin)
        };
        let zoom = if scroll.zoom > 0.0 { scroll.zoom } else { 1.0 };
        let (top, left) = origin;
        if on {
            let edit = window_split(0, 0, (top, left), (0, 0), None);
            let grid = self.x5g_grid_mut()?;
            grid.x5g.split = Scroll { sheet: None, dirty: false, ..scroll };
            grid.open_scroll = Some((scroll.x[0], scroll.y[0]));
            grid.open_scroll_armed = false;
            return self.x5g_send_needed(&object_id, vec![edit]);
        }
        let (row, column) = active;
        let y: f32 = if row > top { (top..row).map(|r| axes.1.size(r)).sum::<f32>() * TWIPS_PER_PIXEL } else { 0.0 };
        let x: f32 = if column > left { (left..column).map(|c| axes.0.size(c)).sum::<f32>() * TWIPS_PER_PIXEL } else { 0.0 };
        if x == 0.0 && y == 0.0 {
            return Err("활성 셀이 창의 첫 행과 열에 있어 나눌 수 없습니다".into());
        }
        let edit = window_split(x.round() as u32, y.round() as u32, (top, left), (row, column), Some((row, column)));
        let grid = self.x5g_grid_mut()?;
        grid.x5g.split = Scroll {
            y: [axes.1.offset(top) * zoom, axes.1.offset(row) * zoom],
            x: [axes.0.offset(left) * zoom, axes.0.offset(column) * zoom],
            active: (usize::from(y > 0.0), usize::from(x > 0.0)),
            sheet: Some(index),
            dirty: false,
            quiet: 0,
            zoom,
            mdw: scroll.mdw,
        };
        self.x5g_send_needed(&object_id, vec![edit])
    }

    /// 수식 입력줄: shows or hides the formula bar. UI only.
    pub(in crate::app) fn formula_bar_toggle(&mut self) -> Result<(), String> {
        let grid = self.x5g_grid_mut()?;
        grid.x5g.formula_bar_hidden = !grid.x5g.formula_bar_hidden;
        Ok(())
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
