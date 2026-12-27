//! Conditional formats of the grid (X5-C). The commands send one edit each; the rule manager and the new-rule dialog build the rule.
//! The matching is the shared evaluator of `designllm-workbook-render` (X5-E): this module builds rules and paints the overrides
//! that evaluator returns for the cells on screen.
pub use designllm_workbook_ui::conditional::*;


use super::data_tools::dialog_state::{sheet_arg, with_sheet, SheetDialog};
use super::*;
use designllm_contracts::{OfficeEdit, WorkbookCfKind, WorkbookCfRule, WorkbookDataBarOptions};
use designllm_workbook_render::{IconMark};
use eframe::egui::{Color32, Id, Stroke};
use serde_json::{json, Value};

impl DesktopApp {
    /// The sheet a command acts on (its `sheet` argument, else the active sheet), the selection and the sheet's rule count.
    fn cf_context(&self, args: &Value) -> Result<CfContext, String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let sheet = sheet_arg(args, grid.sheet);
        let ws = sheets.get(sheet).ok_or("시트를 찾을 수 없습니다")?;
        let ((top, left), (bottom, right)) = grid.selection_bounds();
        Ok(CfContext { sheet, range: area_text(top, left, bottom, right), rules: ws.conditional_formats.iter().map(|b| b.rules.len()).sum() })
    }

    /// The conditional-format commands: the two windows open on the selection; the edits send one `EditOfficeObject` each. A range in
    /// the arguments is the scope; without it the selection is. A `sheet` argument (the sheet the window was opened on) names the
    /// sheet; without it the active sheet is.
    pub(in crate::app) fn workbook_cf_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let cx = self.cf_context(args)?;
        let range = match args.get("range").and_then(Value::as_str) {
            Some(text) => {
                range_bounds(text).ok_or("범위를 읽을 수 없습니다")?;
                text.to_owned()
            }
            None => cx.range.clone(),
        };
        let priority = || args.get("priority").and_then(Value::as_u64).map(|p| p as u32).ok_or_else(|| "priority가 필요합니다".to_owned());
        let rule = || serde_json::from_value::<WorkbookCfRule>(args.get("rule").cloned().unwrap_or(Value::Null)).map_err(|e| format!("rule: {e}"));
        let mut edits = match id {
            "workbook.cf_manage" => return self.open_cf_dialog(CfDialog::Manager, cx.sheet),
            "workbook.cf_new" => return self.open_cf_dialog(CfDialog::Rule { draft: Box::new(CfDraft::new(range)), priority: None }, cx.sheet),
            "workbook.cf_add" => {
                let mut edits = vec![OfficeEdit::AddConditionalFormat { range, rule: rule()? }];
                let next = cx.rules as u32 + 1;
                if next > 1 {
                    edits.push(OfficeEdit::MoveConditionalFormat { priority: next, to: 1 });
                }
                edits
            }
            "workbook.cf_edit" => vec![OfficeEdit::EditConditionalFormat {
                priority: priority()?,
                range: args.get("range").and_then(Value::as_str).map(str::to_owned),
                rule: rule()?,
            }],
            "workbook.cf_delete" => vec![OfficeEdit::DeleteConditionalFormat { priority: priority()? }],
            "workbook.cf_move" => {
                let to = args.get("to").and_then(Value::as_u64).map(|t| t as u32).ok_or("to가 필요합니다")?;
                vec![OfficeEdit::MoveConditionalFormat { priority: priority()?, to }]
            }
            "workbook.cf_clear" => vec![OfficeEdit::ClearConditionalFormats { range }],
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        // A data bar's Excel 2010 options follow its rule. A new rule is first after the add and the move, so it is priority 1.
        if matches!(id, "workbook.cf_add" | "workbook.cf_edit") {
            if let Some(value) = args.get("bar_options").filter(|v| !v.is_null()) {
                let options = serde_json::from_value::<WorkbookDataBarOptions>(value.clone()).map_err(|e| format!("bar_options: {e}"))?;
                let priority = if id == "workbook.cf_add" { 1 } else { priority()? };
                edits.push(OfficeEdit::SetDataBarOptions { priority, options });
            }
        }
        let sheet = (cx.sheet + 1).to_string();
        let operations = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: sheet.clone(), edit }).collect();
        self.change_needed(operations)
    }

    fn open_cf_dialog(&mut self, dialog: CfDialog, sheet: usize) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
        grid.cf_dialog = Some(dialog);
        SheetDialog::Conditional.opened(&active, sheet);
        Ok(())
    }

    /// Draws the rule manager or the new-rule dialog of the active workbook and sends what the window asks for. Both act on the
    /// sheet the window was opened on.
    pub(in crate::app) fn draw_cf_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        let sheet_index = match self.workbook_grids.get(&active).and_then(|g| g.cf_dialog.as_ref().map(|_| g.sheet)) {
            Some(index) => SheetDialog::Conditional.sheet(&active, index),
            None => return,
        };
        let rules = match self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) {
            Some(ArtifactBody::Workbook(sheets)) => sheets.get(sheet_index).map(rule_list).unwrap_or_default(),
            _ => Vec::new(),
        };
        let Some(grid) = self.workbook_grids.get_mut(&active) else { return };
        let Some(dialog) = grid.cf_dialog.take() else { return };
        let mut keep: Option<CfDialog> = None;
        let mut actions: Vec<(&'static str, Value)> = Vec::new();
        match dialog {
            CfDialog::Manager => {
                let mut open = true;
                let mut next: Option<CfDialog> = None;
                egui::Window::new(crate::i18n::tr("조건부 서식 규칙 관리자")).id(Id::new("workbook-cf-manager")).open(&mut open).collapsible(false).default_width(560.0).show(ctx, |ui| {
                    if rules.is_empty() {
                        ui.label(crate::i18n::tr("규칙이 없습니다"));
                    }
                    let last = rules.last().map_or(0, |r| r.0);
                    for (priority, ranges, rule) in &rules {
                        ui.horizontal(|ui| {
                            let fill = rule.format.as_ref().and_then(|f| f.fill.clone()).or_else(|| match &rule.kind {
                                WorkbookCfKind::DataBar { color, .. } => Some(color.clone()),
                                WorkbookCfKind::ColorScale { colors, .. } => colors.first().cloned(),
                                _ => None,
                            });
                            let (swatch, _) = ui.allocate_exact_size(egui::vec2(22.0, 16.0), egui::Sense::hover());
                            if matches!(rule.kind, WorkbookCfKind::IconSet { .. }) {
                                // An icon set has no fill: its swatch is the three icon colours, red, yellow and green.
                                for index in 0u32..3 {
                                    let icon = IconMark { set: String::new(), index, count: 3, show_value: false };
                                    paint_icon(ui.painter(), swatch.center() + egui::vec2((index as f32 - 1.0) * 7.0, 0.0), &icon);
                                }
                            } else {
                                ui.painter().rect_filled(swatch, 2.0, fill.as_deref().and_then(widgets::parse_hex).unwrap_or(Color32::WHITE));
                                ui.painter().rect_stroke(swatch, 2.0, Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Inside);
                            }
                            ui.label(format!("{priority}"));
                            ui.label(describe(&rule.kind));
                            ui.label(ranges.as_str());
                            if rule.stop_if_true {
                                ui.label(crate::i18n::tr("중지"));
                            }
                            if ui.add_enabled(*priority > 1, egui::Button::new("▲")).clicked() {
                                actions.push(("workbook.cf_move", json!({"priority": priority, "to": priority - 1})));
                            }
                            if ui.add_enabled(*priority < last, egui::Button::new("▼")).clicked() {
                                actions.push(("workbook.cf_move", json!({"priority": priority, "to": priority + 1})));
                            }
                            if ui.button(crate::i18n::tr("편집")).clicked() {
                                next = Some(CfDialog::Rule { draft: Box::new(CfDraft::from_rule(ranges.clone(), rule)), priority: Some(*priority) });
                            }
                            if ui.button(crate::i18n::tr("삭제")).clicked() {
                                actions.push(("workbook.cf_delete", json!({"priority": priority})));
                            }
                        });
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr("새 규칙…")).clicked() {
                            next = Some(CfDialog::Rule { draft: Box::new(CfDraft::new(String::new())), priority: None });
                        }
                        if ui.add_enabled(!rules.is_empty(), egui::Button::new(crate::i18n::tr("선택 영역의 규칙 지우기"))).clicked() {
                            actions.push(("workbook.cf_clear", json!({})));
                        }
                    });
                });
                keep = match next {
                    Some(next) => Some(next),
                    None if open => Some(CfDialog::Manager),
                    None => None,
                };
            }
            CfDialog::Rule { mut draft, priority } => {
                let mut open = true;
                let mut submit = false;
                let mut cancel = false;
                let mut error: Option<String> = None;
                egui::Window::new(crate::i18n::tr(if priority.is_some() { "규칙 편집" } else { "새 서식 규칙" })).id(Id::new("workbook-cf-rule")).open(&mut open).collapsible(false).default_width(480.0).resizable(false).show(ctx, |ui| {
                    rule_form(ui, &mut draft);
                    if let Err(message) = draft.rule() {
                        error = Some(message);
                    }
                    if let Some(message) = &error {
                        ui.colored_label(Color32::from_rgb(0xB0, 0x30, 0x30), crate::i18n::tr(message).as_ref());
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(error.is_none() && range_bounds(draft.range.trim()).is_some(), egui::Button::new(crate::i18n::tr("확인"))).clicked() {
                            submit = true;
                        }
                        if ui.button(crate::i18n::tr("취소")).clicked() {
                            cancel = true;
                        }
                    });
                });
                if submit {
                    match draft.rule() {
                        Ok(rule) => {
                            let rule = serde_json::to_value(rule).unwrap_or(Value::Null);
                            // A new data bar sends its options. An edited one sends them only when the dialog changed them: the file keeps the rest.
                            let bar = (draft.kind == 8 && (priority.is_none() || draft.bar.touched)).then(|| draft.bar.options().ok()).flatten();
                            let mut args = json!({"range": draft.range.trim(), "rule": rule});
                            if let Some(options) = bar {
                                args["bar_options"] = serde_json::to_value(options).unwrap_or(Value::Null);
                            }
                            match priority {
                                Some(priority) => {
                                    args["priority"] = json!(priority);
                                    actions.push(("workbook.cf_edit", args));
                                }
                                None => actions.push(("workbook.cf_add", args)),
                            }
                        }
                        Err(_) => keep = Some(CfDialog::Rule { draft, priority }),
                    }
                } else if open && !cancel {
                    keep = Some(CfDialog::Rule { draft, priority });
                }
            }
        }
        if keep.is_none() {
            SheetDialog::Conditional.closed(&active);
        }
        if let Some(grid) = self.workbook_grids.get_mut(&active) {
            grid.cf_dialog = keep;
        }
        for (command, args) in actions {
            self.invoke_ui(command, with_sheet(args, sheet_index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conditional_format_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.cf_clear", json!({})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
