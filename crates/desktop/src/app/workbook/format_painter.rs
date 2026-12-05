//! 서식 복사 (홈 > 클립보드). The armed painter copies the formats of its source range to the next range the user
//! clicks. A single click applies once; a double click (sticky) keeps the painter armed until its button is pressed again.
//! The engine's `PaintFormats` edit copies the cell formats and the conditional formats that cover the source's first cell.
pub use designllm_workbook_ui::format_painter::*;


use super::x5g::*;
use super::*;
use designllm_contracts::OfficeEdit;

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
