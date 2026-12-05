//! The fill handle: the small square on the bottom-right corner of a selection. Dragging it fills the selection into the
//! cells the pointer reaches, along the axis the pointer moved farther. A double-click fills down to the last row of the
//! neighbouring column that has data. Both send one `AutoFill` edit with Excel's default fill type.

use super::filter::{area_text, Funnels};
use super::*;
use designllm_contracts::{AutoFillKind, OfficeEdit, Worksheet};

/// ((top, left), (bottom, right)) of a cell range, one-based.
pub(super) type Bounds = ((u32, u32), (u32, u32));

/// A handle drag in progress: the selection it started from, and the cell the pointer is over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FillDrag {
    source: Bounds,
    pub(super) hover: Option<(u32, u32)>,
}

/// The range a drag from `source` fills when the pointer is on the cell `hover`. The fill runs along the axis the pointer has
/// moved farther (ties go down or right). The destination includes the source, as `AutoFill` requires.
pub(super) fn drag_destination(source: Bounds, hover: (u32, u32)) -> Option<Bounds> {
    let ((r1, c1), (r2, c2)) = source;
    let (row, col) = hover;
    let (down, up) = (row.saturating_sub(r2), r1.saturating_sub(row));
    let (right, left) = (col.saturating_sub(c2), c1.saturating_sub(col));
    let (vertical, horizontal) = (down.max(up), right.max(left));
    if vertical == 0 && horizontal == 0 {
        return None;
    }
    Some(if vertical >= horizontal {
        if down >= up { ((r1, c1), (row, c2)) } else { ((row, c1), (r2, c2)) }
    } else if right >= left {
        ((r1, c1), (r2, col))
    } else {
        ((r1, col), (r2, c2))
    })
}

/// The range a double-click on the handle fills: down from the selection to the last row of the neighbouring column (the
/// column left of it, else the one right of it) that has data there. `filled(row, column)` tells whether a cell has data.
pub(super) fn fill_down_end(source: Bounds, filled: impl Fn(u32, u32) -> bool) -> Option<Bounds> {
    let ((r1, c1), (r2, c2)) = source;
    let neighbour = [(c1 > 1).then(|| c1 - 1), (c2 < MAX_COL).then(|| c2 + 1)]
        .into_iter()
        .flatten()
        .find(|&c| filled(r2 + 1, c))?;
    let mut last = r2;
    while last < MAX_ROW && filled(last + 1, neighbour) {
        last += 1;
    }
    (last > r2).then_some(((r1, c1), (last, c2)))
}

/// The on-screen rectangle of one cell, with the arithmetic the cell painter uses.
fn cell_rect(geometry: &Funnels<'_>, row: u32, col: u32) -> Rect {
    let x = geometry.origin.x + geometry.gutter + geometry.band.x(geometry.x_axis, col) + if geometry.band.pins_col(col) { geometry.viewport.left() } else { 0.0 };
    let y = geometry.origin.y + geometry.row_header + geometry.band.y(geometry.y_axis, row) + if geometry.band.pins_row(row) { geometry.viewport.top() } else { 0.0 };
    Rect::from_min_size(Pos2::new(x, y), egui::vec2(geometry.x_axis.size(col), geometry.y_axis.size(row)))
}

/// The `AutoFill` edit that fills `destination` from `source` on the grid's sheet. The selection moves onto the destination.
fn fill_edit(grid: &mut GridState, source: Bounds, destination: Bounds) -> Operation {
    grid.selection = Some(destination);
    let ((r1, c1), (r2, c2)) = source;
    let ((d1, e1), (d2, e2)) = destination;
    Operation::EditOfficeObject {
        object_id: (grid.sheet + 1).to_string(),
        edit: OfficeEdit::AutoFill {
            source: area_text(r1, c1, r2, c2),
            destination: area_text(d1, e1, d2, e2),
            kind: AutoFillKind::Default,
        },
    }
}

/// Draws the handle on the bottom-right cell of the selection and runs its drag and double-click. Returns the fill to send
/// once the grid is drawn, because sending needs the whole app.
pub(super) fn draw_handle(ui: &mut Ui, p: &theme::Palette, ws: &Worksheet, grid: &mut GridState, id: &str, geometry: &Funnels<'_>) -> Option<Operation> {
    if grid.has_edits() {
        return None;
    }
    let source = grid.selection_bounds();
    let (_, (bottom, right)) = source;
    let size = (7.0 * geometry.zoom).max(6.0);
    let handle = Rect::from_center_size(cell_rect(geometry, bottom, right).right_bottom(), egui::vec2(size, size));
    let clip = ui.clip_rect();
    let response = ui.interact(handle.intersect(clip), ui.make_persistent_id((id, grid.sheet, "fill-handle")), Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(clip);
    painter.rect_filled(handle, 0.0, p.surface);
    painter.rect_stroke(handle, 0.0, Stroke::new(1.0_f32, p.accent), StrokeKind::Inside);
    if response.drag_started() {
        grid.fill = Some(FillDrag { source, hover: None });
    }
    let mut command = None;
    if response.drag_stopped() {
        if let Some(drag) = grid.fill.take() {
            if let Some(destination) = drag.hover.and_then(|hover| drag_destination(drag.source, hover)) {
                command = Some(fill_edit(grid, drag.source, destination));
            }
        }
    }
    if response.double_clicked() {
        let filled = |row: u32, col: u32| ws.cells.get(&format!("{}{row}", column_name(col))).is_some_and(|cell| !cell.input.is_empty());
        if let Some(destination) = fill_down_end(source, filled) {
            command = Some(fill_edit(grid, source, destination));
        }
    }
    if let Some(destination) = grid.fill.and_then(|drag| drag.hover.and_then(|hover| drag_destination(drag.source, hover))) {
        let ((top, left), (bottom, right)) = destination;
        let outline = cell_rect(geometry, top, left).union(cell_rect(geometry, bottom, right));
        painter.rect_stroke(outline, 0.0, Stroke::new(1.5_f32, p.accent), StrokeKind::Outside);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_fills_along_the_axis_the_pointer_moved_farther() {
        let source = ((2, 1), (3, 1));
        assert_eq!(drag_destination(source, (9, 1)), Some(((2, 1), (9, 1))));
        assert_eq!(drag_destination(source, (1, 1)), Some(((1, 1), (3, 1))));
        assert_eq!(drag_destination(source, (2, 4)), Some(((2, 1), (3, 4))));
        assert_eq!(drag_destination(source, (5, 3)), Some(((2, 1), (5, 1))));
        assert_eq!(drag_destination(source, (3, 1)), None);
    }

    #[test]
    fn double_click_fills_down_to_the_end_of_the_neighbouring_column() {
        let source = ((2, 1), (3, 1));
        let column_b = |row: u32, col: u32| col == 2 && (2..=9).contains(&row);
        assert_eq!(fill_down_end(source, column_b), Some(((2, 1), (9, 1))));
        assert_eq!(fill_down_end(source, |_, _| false), None);
    }
}
