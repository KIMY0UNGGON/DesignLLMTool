//! Page layout commands of the grid (X5-E): the print settings of the active sheet (margins, orientation, paper size, scale
//! or fit-to-page, printed gridlines and headings), its print area and print titles, and manual page breaks. Each command
//! sends one `EditOfficeObject` on the active sheet. `SetPageSetup` replaces the whole setup of the sheet, so a command reads
//! the current setup, changes only its own fields and sends the setup back whole. The print area and titles travel in the
//! same setup, so a command that does not own them passes them on unchanged.
pub use designllm_workbook_ui::page::*;


use super::*;
use serde_json::Value;

impl DesktopApp {
    /// A page layout command of the active workbook sheet. The change is one design change set on that sheet.
    pub(in crate::app) fn workbook_page_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        let current = ws.page_setup.clone().unwrap_or_default();
        let ((top, left), (bottom, right)) = grid.selection_bounds();
        let at = (top > 0 && left > 0).then_some(PageSelection { row: grid.row, col: grid.col, top, left, bottom, right });
        let edits = page_edits(id, args, &current, at)?;
        let sheet = (grid.sheet + 1).to_string();
        let operations = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: sheet.clone(), edit }).collect();
        self.change_needed(operations)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_support::{Host, Window};
    use serde_json::json;

    #[test]
    fn a_page_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.page_orientation", json!({"orientation": "landscape"})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
