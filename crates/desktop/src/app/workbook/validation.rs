//! Data validation of the grid (X5-C): the 데이터 유효성 검사 dialog with its 설정, 입력 메시지 and 오류 메시지 tabs, the commands
//! that send one edit each, the list arrow and input message of the selected cell, and the alert of a refused entry. The check of an
//! entry is the engine's (`designllm-xlsx`); this module builds rules and draws what the rules ask for.
pub use designllm_workbook_ui::validation::*;


use super::conditional::{area_text, range_bounds};
use super::data_tools::dialog_state::{sheet_arg, with_sheet, SheetDialog};
use super::*;
use designllm_contracts::{OfficeEdit, WorkbookValidation};
use eframe::egui::{Align2, Color32, Id};
use serde_json::{json, Value};

impl DesktopApp {
    /// The data-validation commands: the dialog opens on the selection (or on the rule of its active cell); the edits send one
    /// `EditOfficeObject` each. A range in the arguments is the scope; without it the selection is. A `sheet` argument (the sheet the
    /// dialog was opened on) names the sheet; without it the active sheet is.
    pub(in crate::app) fn workbook_dv_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get(&active).ok_or("셀을 선택해 주세요")?;
        let sheet_index = sheet_arg(args, grid.sheet);
        let ((top, left), (bottom, right)) = grid.selection_bounds();
        let (row, col) = (grid.row, grid.col);
        let selection = area_text(top, left, bottom, right);
        let range = match args.get("range").and_then(Value::as_str) {
            Some(text) => {
                range_bounds(text).ok_or("범위를 읽을 수 없습니다")?;
                text.to_owned()
            }
            None => selection.clone(),
        };
        let sheet = (sheet_index + 1).to_string();
        let edit = match id {
            "workbook.dv_open" => {
                let draft = match self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) {
                    Some(ArtifactBody::Workbook(sheets)) => sheets
                        .get(sheet_index)
                        .and_then(|ws| validation_at(ws, row, col).map(|v| DvDraft::from_rule(range.clone(), v)))
                        .unwrap_or_else(|| DvDraft::new(selection)),
                    _ => DvDraft::new(selection),
                };
                let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
                grid.dv_dialog = Some(draft);
                SheetDialog::Validation.opened(&active, sheet_index);
                return Ok(());
            }
            "workbook.dv_circles" => {
                let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
                grid.show_invalid = !grid.show_invalid;
                return Ok(());
            }
            "workbook.dv_set" => {
                let rule: WorkbookValidation = serde_json::from_value(args.get("rule").cloned().unwrap_or(Value::Null)).map_err(|e| format!("rule: {e}"))?;
                OfficeEdit::SetDataValidation { range, rule }
            }
            "workbook.dv_clear" => OfficeEdit::ClearDataValidation { range },
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet, edit }])
    }

    /// Draws the data-validation dialog of the active workbook and sends what it asks for.
    pub(in crate::app) fn draw_dv_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&active) else { return };
        let sheet = SheetDialog::Validation.sheet(&active, grid.sheet);
        let Some(mut draft) = grid.dv_dialog.take() else { return };
        let mut open = true;
        let mut submit = false;
        let mut clear = false;
        let mut error: Option<String> = None;
        egui::Window::new(crate::i18n::tr("데이터 유효성 검사")).id(Id::new("workbook-dv")).open(&mut open).collapsible(false).anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).default_width(460.0).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (index, name) in ["설정", "입력 메시지", "오류 메시지"].iter().enumerate() {
                    ui.selectable_value(&mut draft.tab, index, crate::i18n::tr(name));
                }
            });
            ui.separator();
            match draft.tab {
                0 => settings_tab(ui, &mut draft),
                1 => input_tab(ui, &mut draft),
                _ => alert_tab(ui, &mut draft),
            }
            ui.separator();
            if let Err(message) = draft.rule() {
                error = Some(message);
            }
            if let Some(message) = &error {
                ui.colored_label(Color32::from_rgb(0xB0, 0x30, 0x30), crate::i18n::tr(message).as_ref());
            }
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("적용 범위"));
                ui.add(egui::TextEdit::singleline(&mut draft.range).desired_width(140.0));
                if ui.add_enabled(error.is_none() && range_bounds(draft.range.trim()).is_some(), egui::Button::new(crate::i18n::tr("확인"))).clicked() {
                    submit = true;
                }
                if ui.button(crate::i18n::tr("모두 지우기")).clicked() {
                    clear = true;
                }
            });
        });
        let mut actions: Vec<(&'static str, Value)> = Vec::new();
        if submit {
            if let Ok(rule) = draft.rule() {
                actions.push(("workbook.dv_set", json!({"range": draft.range.trim(), "rule": rule})));
            }
        }
        if clear {
            actions.push(("workbook.dv_clear", json!({"range": draft.range.trim()})));
        }
        let keep = open && !submit && !clear;
        if keep {
            if let Some(grid) = self.workbook_grids.get_mut(&active) {
                grid.dv_dialog = Some(draft);
            }
        } else {
            SheetDialog::Validation.closed(&active);
        }
        for (command, args) in actions {
            self.invoke_ui(command, with_sheet(args, sheet));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_confirmation_sends_the_original_entry_again() {
        use crate::app::test_support::{Host, Window};
        use designllm_contracts::{ArtifactBody, WorkbookAlertStyle, WorkbookValidation, WorkbookValidationAlert, WorkbookValidationKind};
        let mut host = Host::start();
        let id = host.create("xlsx", "검증");
        let rule = WorkbookValidation { kind: WorkbookValidationKind::Decimal { operator: "greaterThan".into(), formulas: vec!["0".into()] }, ignore_blank: true, in_cell_dropdown: true, input: None,
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Warning, title: String::new(), text: "양수를 입력하세요".into() }) };
        let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SetDataValidation { range: "A1".into(), rule } };
        let intents = op.intents();
        host.apply(&id, vec![op], intents).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().input = "-3".into();
        window.app.submit_workbook_entry(&id, false);
        window.settle(&mut host);
        assert!(window.app.workbook_grids[&id].message_alert.is_some());
        window.draw(&mut host, 1.0);
        fn button(shape: &egui::epaint::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "예" => Some(text.pos + text.galley.size() / 2.0),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(button),
                _ => None,
            }
        }
        let yes = window.shapes.iter().find_map(|shape| button(&shape.shape)).expect("warning confirmation button");
        window.click(&mut host, 1.0, yes, false);
        window.draw(&mut host, 1.0);
        let sent: Vec<_> = window.calls.iter().filter(|(method, _, _)| method == "changes.apply").collect();
        assert_eq!(sent.len(), 2);
        assert!(!sent[0].1["operations"][0]["edit"]["confirmed"].as_bool().unwrap_or(false));
        assert_eq!(sent[1].1["operations"][0]["edit"]["confirmed"], true);
        assert_eq!(sent[1].1["operations"][0]["edit"]["text"], "-3");
        let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
        assert_eq!(sheets[0].cells["A1"].input, "-3");
    }

    #[test]
    fn a_validation_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.dv_clear", json!({})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
