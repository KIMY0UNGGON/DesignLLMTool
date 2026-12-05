//! 서식 복사 (홈 > 클립보드). The armed painter copies the formats of its source range to the next range the user
//! clicks. A single click applies once; a double click (sticky) keeps the painter armed until its button is pressed again.
//! The engine's `PaintFormats` edit copies the cell formats and the conditional formats that cover the source's first cell.

use super::x5g::*;
use super::*;
use designllm_contracts::OfficeEdit;

/// The armed source: the sheet it is on, its one-based range, and whether it stays armed after one use.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Painter {
    pub(in crate::app) sheet: usize,
    pub(in crate::app) source: ((u32, u32), (u32, u32)),
    pub(in crate::app) sticky: bool,
}

/// The range the painter paints for a click or a drop on `target`. A single cell takes the size of the source from its
/// top-left cell. A larger target is kept as it is: the engine repeats the source pattern over it, as Excel does.
pub(in crate::app) fn paint_destination(source: ((u32, u32), (u32, u32)), target: ((u32, u32), (u32, u32))) -> ((u32, u32), (u32, u32)) {
    let ((top, left), (bottom, right)) = target;
    if top != bottom || left != right {
        return target;
    }
    let height = source.1 .0 - source.0 .0;
    let width = source.1 .1 - source.0 .1;
    ((top, left), (top + height, left + width))
}

impl DesktopApp {
    /// 서식 복사 pressed. Arms the painter on the current selection. Pressing the button again while the painter is
    /// sticky turns it off; a plain press on an armed single-use painter re-arms it on the current selection.
    pub(in crate::app) fn paint_arm(&mut self, args: &Value) -> Result<(), String> {
        let sticky = args.get("sticky").and_then(Value::as_bool).unwrap_or(false);
        let (index, selection) = {
            let sheet = self.x5g_sheet()?;
            (sheet.index, sheet.selection)
        };
        let grid = self.x5g_grid_mut()?;
        let turn_off = !sticky && grid.x5g.painter.as_ref().is_some_and(|painter| painter.sticky);
        grid.x5g.painter = if turn_off { None } else { Some(Painter { sheet: index, source: selection, sticky }) };
        Ok(())
    }

    /// The grid calls this when a click or a drag ends on `target` while the painter is armed. A single cell takes the
    /// size of the source, so one click pastes the whole pattern from its top-left cell.
    pub(in crate::app) fn paint_apply(&mut self, target: ((u32, u32), (u32, u32))) -> Result<(), String> {
        let (painter, object_id) = {
            let sheet = self.x5g_sheet()?;
            let painter = self.x5g_grid()?.x5g.painter.clone().ok_or("서식 복사가 켜져 있지 않습니다")?;
            (painter, sheet.object_id.clone())
        };
        let dest = paint_destination(painter.source, target);
        let edit = OfficeEdit::PaintFormats { source: painter.sheet as u32 + 1, from: a1_range(painter.source), to: a1_range(dest) };
        self.x5g_send_needed(&object_id, vec![edit])?;
        if !painter.sticky {
            self.x5g_grid_mut()?.x5g.painter = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_painter_single_cell_takes_the_source_size() {
        // A 2 x 3 source (B2:D3) clicked on F5 covers F5:H6.
        assert_eq!(paint_destination(((2, 2), (3, 4)), ((5, 6), (5, 6))), ((5, 6), (6, 8)));
    }

    #[test]
    fn x5g_painter_larger_target_is_kept_for_the_engine_to_repeat() {
        // A drop on F5:F10 keeps the whole range; the engine repeats the 2 x 3 pattern over it.
        assert_eq!(paint_destination(((2, 2), (3, 4)), ((5, 6), (10, 6))), ((5, 6), (10, 6)));
    }

    #[test]
    fn x5g_painter_single_source_cell_paints_one_cell() {
        assert_eq!(paint_destination(((1, 1), (1, 1)), ((4, 4), (4, 4))), ((4, 4), (4, 4)));
    }
}
