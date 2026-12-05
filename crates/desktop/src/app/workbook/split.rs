//! 보기 탭 (표시, 확대/축소, 창). 눈금선 and 머리글 are sheet view attributes; 확대/축소 is the sheet's zoom scale. 선택 영역
//! 확대/축소 picks the zoom that fills the grid area with the selection's width. 나누기 splits the window at the top-left
//! corner of the active cell (`SetWindowSplit`, positions in twips); choosing it again removes the split. 수식 입력줄 is a
//! UI setting and is not saved in the file.
//!
//! A split has up to four panes: a top and a bottom row band, a left and a right column band. Each pane is drawn in its own
//! scroll area. The two panes of a row band share its vertical offset, the two of a column band share its horizontal offset.
//! The offsets (`Scroll`) are saved as the first visible cell of the top-left pane (`sheetView/@topLeftCell`) and the first
//! cell of the bottom-right pane (`pane/@topLeftCell`).
pub use designllm_workbook_ui::split::*;


use super::*;
use designllm_contracts::{OfficeEdit};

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
