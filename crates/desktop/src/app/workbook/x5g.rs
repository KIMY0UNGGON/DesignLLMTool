//! X5-G workbook tools: 서식 복사, 셀 스타일, 표로 서식 지정, 찾기 및 선택, 보기 탭 (눈금선, 머리글, 수식 입력줄,
//! 확대/축소, 나누기). Each command sends the edits the Excel command maps to; the engine writes the file. The UI state
//! (painter, dialog, formula bar, split drag) lives in `State` on the grid of the sheet and is not saved in the file.
pub use designllm_workbook_ui::x5g::*;


use super::*;
use designllm_contracts::{OfficeEdit};
use serde_json::Value;

impl DesktopApp {
    /// The grid of the open workbook, read-only.
    pub(in crate::app) fn x5g_grid(&self) -> Result<&GridState, String> {
        let id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
        self.workbook_grids.get(&id).ok_or_else(|| "셀을 선택해 주세요".to_owned())
    }

    /// The grid of the open workbook, for changing its UI state.
    pub(in crate::app) fn x5g_grid_mut(&mut self) -> Result<&mut GridState, String> {
        let id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
        self.workbook_grids.get_mut(&id).ok_or_else(|| "셀을 선택해 주세요".to_owned())
    }

    /// The sheet under the grid. Errors when no workbook or grid is open.
    pub(in crate::app) fn x5g_sheet(&self) -> Result<Sheet<'_>, String> {
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body
        else {
            return Err("통합 문서가 아닙니다".into());
        };
        let data = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        Ok(Sheet { index: grid.sheet, object_id: (grid.sheet + 1).to_string(), data, active: (grid.row, grid.col), selection: grid.selection_bounds() })
    }

    /// Sends `edits` to the sheet `object_id` as one change.
    pub(in crate::app) fn x5g_send(&mut self, object_id: &str, edits: Vec<OfficeEdit>, intents: &[Intent]) -> Result<(), String> {
        let ops = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: object_id.to_owned(), edit }).collect();
        self.change(ops, intents)
    }

    /// Sends `operations` as one change that allows the intents they need (`Operation::intents`). A command names no intent
    /// list of its own; a list that differs from these would be refused or would allow more than the change needs.
    pub(in crate::app) fn change_needed(&mut self, operations: Vec<Operation>) -> Result<(), String> {
        let allowed: Vec<Intent> = crate::app::kind_commands::intents_of(&operations).into_iter().collect();
        self.change(operations, &allowed)
    }

    /// Sends `edits` to the sheet `object_id` as one change that allows the intents they need (`change_needed`).
    pub(in crate::app) fn x5g_send_needed(&mut self, object_id: &str, edits: Vec<OfficeEdit>) -> Result<(), String> {
        let operations = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: object_id.to_owned(), edit }).collect();
        self.change_needed(operations)
    }

    /// Whether an X5-G command may run now. A change the window has sent but not drawn yet (`confirmed`) is in the artifact once
    /// the artifact reaches its revision. The grid's sheet and cells are the ones that change left, so the command runs without
    /// waiting for the redraw. An entry still being typed blocks it.
    pub(crate) fn x5g_cells_ready(&self) -> bool {
        self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id).map(|g| (a, g))).is_some_and(|(a, g)| {
            let settled = match g.confirmed {
                Some(revision) => a.revision >= revision,
                None => g.revision == a.revision,
            };
            self.workbook_selection_key().is_some() && !g.has_edits() && g.function_dialog.is_none() && settled
        })
    }

    /// Runs one X5-G command. The dispatcher sends only the ids in `IDS` here.
    pub(in crate::app) fn workbook_x5g_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        match id {
            "workbook.format_painter" => self.paint_arm(args),
            "workbook.cell_style_apply" | "workbook.cell_style_new" | "workbook.cell_style_modify" | "workbook.cell_style_delete" => {
                self.cell_style_command(id, args)
            }
            "workbook.table_style"
            | "workbook.table_totals"
            | "workbook.table_total_function"
            | "workbook.table_banded_rows"
            | "workbook.table_banded_columns"
            | "workbook.table_first_column"
            | "workbook.table_last_column"
            | "workbook.table_header"
            | "workbook.table_filter"
            | "workbook.table_resize"
            | "workbook.table_to_range"
            | "workbook.table_rename" => self.table_command(id, args),
            "workbook.cell_style_dialog" => self.cell_style_dialog_command(args),
            "workbook.cell_style_duplicate" => self.cell_style_duplicate_command(args),
            "workbook.find" | "workbook.replace" => self.find_open(id == "workbook.replace"),
            "workbook.goto" => self.goto_command(args),
            "workbook.view_formula_bar" => self.formula_bar_toggle(),
            "workbook.view_gridlines" | "workbook.view_headings" | "workbook.zoom_100" | "workbook.zoom_selection" | "workbook.split" => {
                self.view_command(id)
            }
            _ => Err(format!("알 수 없는 명령입니다: {id}")),
        }
    }
}

#[cfg(test)]
mod acceptance_tests;
