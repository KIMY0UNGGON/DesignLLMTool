//! Calculation options and recalculation of a workbook (X5-D): 계산 옵션 (자동, 수동, 데이터 표만 제외), 지금 계산 (F9), 시트 계산 (Shift+F9).
//! The engine recalculates; the calculation mode itself is written to the file (`calcPr calcMode`).

use super::*;
use designllm_contracts::{OfficeEdit, WorkbookCalcMode};

impl DesktopApp {
    /// Runs a calculation command on the active workbook.
    pub(in crate::app) fn workbook_calc_command(&mut self, id: &str) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let (sheet, object_id) = (grid.sheet, (grid.sheet + 1).to_string());
        let edit = match id {
            "workbook.calc_mode_automatic" => OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Automatic },
            "workbook.calc_mode_auto_except_tables" => OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::AutomaticExceptTables },
            "workbook.calc_mode_manual" => OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Manual },
            "workbook.calc_now" => OfficeEdit::Recalculate { sheet: None },
            "workbook.calc_sheet" => OfficeEdit::Recalculate { sheet: Some(sheet as u32) },
            _ => return Err(format!("알 수 없는 계산 명령입니다: {id}")),
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id, edit }])
    }
}

impl DesktopApp {
    /// The calculation mode the open workbook records, and whether a manual recalculation is pending.
    pub(in crate::app) fn workbook_calc_mode(&self) -> (WorkbookCalcMode, bool) {
        let state = self.artifact.as_ref().and_then(|a| a.native.as_ref()).and_then(|n| n.preserved.get(designllm_contracts::WORKBOOK_CALC_KEY));
        let mode = state.and_then(|v| serde_json::from_value(v["mode"].clone()).ok()).unwrap_or(WorkbookCalcMode::Automatic);
        (mode, state.and_then(|v| v["pending"].as_bool()).unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{repository_root, Host, Window};
    use designllm_contracts::{new_id, Intent, Operation};
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn the_calculation_mode_of_an_opened_file_reaches_the_window() {
        let mut host = Host::start();
        let path = repository_root().join("crates/formats/xlsx/testdata/05_defined_names.xlsx");
        let opened = host.call("artifact.open", json!({ "actor": "test", "request_id": new_id(), "path": path })).unwrap();
        let id = opened["id"].as_str().unwrap().to_owned();
        // The engine writes the mode into the file on save; the saved copy is what the window opens.
        let set_manual = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Manual } };
        host.apply(&id, vec![set_manual], BTreeSet::from([Intent::Data])).expect("the calculation mode changes");
        let revision = host.artifact(&id).revision;
        let save = std::env::temp_dir().join(format!("designllm-calc-mode-{}.xlsx", new_id()));
        host.call("artifact.save", json!({ "request_id": new_id(), "artifact_id": id, "expected_revision": revision, "target_path": save })).expect("the workbook saves");
        let reopened = host.call("artifact.open", json!({ "actor": "test", "request_id": new_id(), "path": save }));
        std::fs::remove_file(&save).expect("remove the saved test file");
        let reopened = reopened.expect("the saved workbook reopens");
        let window = Window::open(&mut host, reopened["id"].as_str().unwrap());
        assert_eq!(window.app.workbook_calc_mode().0, WorkbookCalcMode::Manual, "the window shows the file's manual mode");
    }

    #[test]
    fn a_calculation_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.calc_mode_manual", json!({})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
