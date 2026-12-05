//! AutoFilter and freeze commands of the grid. The funnel on each header cell of a filtered range opens the column menu
//! (sort, clear, criteria, value list). The menu and the commands send one AutoFilter edit each through `invoke_ui`, so
//! the MCP and ribbon paths run the same code.
pub use designllm_workbook_ui::filter::*;


use super::*;
use designllm_contracts::{FilterCriteria, OfficeEdit};
use serde_json::{Value};

impl DesktopApp {
    /// Whether the active sheet has an AutoFilter. The ribbon's filter button shows it pressed.
    pub(in crate::app) fn workbook_filter_on(&self) -> bool {
        let Some(active) = self.active.as_ref() else { return false };
        let Some(grid) = self.workbook_grids.get(&active.id) else { return false };
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == active.id) else { return false };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return false };
        sheets.get(grid.sheet).is_some_and(|ws| ws.auto_filter.is_some())
    }

    /// The freeze and AutoFilter commands. Each sends its `OfficeEdit` on the active sheet; a filter sort also re-applies
    /// the filter, so the rows that remain hidden follow the new order.
    pub(in crate::app) fn workbook_filter_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else { return Err("통합 문서가 아닙니다".into()) };
        let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        let sheet = (grid.sheet + 1).to_string();
        let (row, col) = (grid.row, grid.col);
        let (view_row, view_col) = (grid.view_origin.0.max(1) - 1, grid.view_origin.1.max(1) - 1);
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        let filter_range = || ws.auto_filter.as_ref().map(|f| f.range.clone()).ok_or_else(|| "필터가 켜져 있지 않습니다".to_owned());
        let column_arg = || args.get("column").and_then(Value::as_u64).map(|c| c as u32).ok_or_else(|| "column이 필요합니다".to_owned());
        let edits = match id {
            "workbook.freeze_panes" => {
                let (split_row, split_col) = (row.saturating_sub(1), col.saturating_sub(1));
                vec![freeze(split_row, split_col, view_row.min(split_row), view_col.min(split_col))]
            }
            "workbook.freeze_top_row" => vec![freeze(view_row + 1, view_col, view_row, view_col)],
            "workbook.freeze_first_column" => vec![freeze(view_row, view_col + 1, view_row, view_col)],
            "workbook.unfreeze" => vec![OfficeEdit::FreezePanes { row: 0, column: 0, view_row: None, view_column: None, pane_row: None, pane_column: None }],
            "workbook.filter_toggle" => match ws.auto_filter.as_ref().filter(|f| bounds_of(&f.range).is_some_and(|b| inside(b, (row, col)))) {
                Some(filter) => vec![OfficeEdit::SetAutoFilter { range: filter.range.clone(), enabled: false }],
                None => {
                    let ((top, left), (bottom, right)) = if r1 == r2 && c1 == c2 { current_region(ws, row, col) } else { ((r1, c1), (r2, c2)) };
                    if bottom <= top { return Err("필터할 데이터가 없습니다".into()); }
                    vec![OfficeEdit::SetAutoFilter { range: area_text(top, left, bottom, right), enabled: true }]
                }
            },
            "workbook.filter_apply" => {
                let range = filter_range()?;
                let criteria: FilterCriteria = serde_json::from_value(args.get("criteria").cloned().unwrap_or(Value::Null)).map_err(|e| format!("criteria: {e}"))?;
                vec![OfficeEdit::ApplyFilter { range, column: column_arg()?, criteria }]
            }
            "workbook.filter_clear" => {
                let range = filter_range()?;
                let column = args.get("column").and_then(Value::as_u64).map(|c| c as u32);
                vec![OfficeEdit::ClearFilter { range, column }]
            }
            "workbook.filter_reapply" => vec![OfficeEdit::ReapplyFilter { range: filter_range()? }],
            "workbook.filter_sort" => {
                let range = filter_range()?;
                let column = column_arg()?;
                let descending = args.get("descending").and_then(Value::as_bool).unwrap_or(false);
                vec![
                    OfficeEdit::SortRange { range: range.clone(), key_column: column + 1, descending, header: true },
                    OfficeEdit::ReapplyFilter { range },
                ]
            }
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        let ops = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: sheet.clone(), edit }).collect();
        self.change_needed(ops)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_freeze_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.freeze_panes", json!({})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
