//! 수식 계산 (Evaluate Formula). The steps come from the engine (`artifact.inspect` with `evaluate_step`); this file keeps
//! the stack of formulas the dialog is on. 들어가기 pushes the formula cell a reference points to, 나가기 pops it, and each
//! formula keeps the steps made on it.
use super::*;
use crate::app::state::PendingAction;
use designllm_contracts::WorkbookEvaluateStepResult;
use eframe::egui;
use serde_json::{json, Value};

/// One formula of the stack: its one-based sheet, its A1 address and the steps made on it.
#[derive(Clone, Debug, PartialEq)]
struct Frame {
    sheet: u32,
    cell: String,
    step: u32,
}

/// The open 수식 계산 dialog of a workbook grid.
#[derive(Default)]
pub(in crate::app) struct EvaluateDialog {
    frames: Vec<Frame>,
    /// The engine's answer for the last frame at its step. None while the query is pending.
    result: Option<WorkbookEvaluateStepResult>,
}

/// Labels of the 수식 계산 dialog, as Korean keys (`tr` gives the English). The first step button is `step_button_label`.
pub(super) const TITLE: &str = "수식 계산";
pub(super) const ENTER_LABEL: &str = "들어가기";
pub(super) const EXIT_LABEL: &str = "나가기";
pub(super) const RESTART_LABEL: &str = "다시 시작";
pub(super) const CLOSE_LABEL: &str = "닫기";

/// The first step button: 계산 in Korean and Evaluate in English. 계산 is also the ribbon group's key, which the table maps to
/// "Calculation", so the button's English is picked here.
pub(super) fn step_button_label() -> &'static str {
    match crate::i18n::language() {
        crate::i18n::Language::English => "Evaluate",
        _ => "계산",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Step,
    Enter,
    Exit,
    Restart,
    Close,
}

/// The formula as the engine wrote it, with the next sub-expression underlined.
fn formula_text(ui: &egui::Ui, result: &WorkbookEvaluateStepResult) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let plain = egui::text::TextFormat::simple(font, ui.visuals().text_color());
    let underlined = egui::text::TextFormat { underline: egui::Stroke::new(1.0, ui.visuals().text_color()), ..plain.clone() };
    let text = result.formula.as_str();
    let mut job = egui::text::LayoutJob::default();
    let span = result.underline.and_then(|span| {
        let valid = span.start <= span.end && text.is_char_boundary(span.start) && text.is_char_boundary(span.end);
        valid.then_some(span)
    });
    match span {
        Some(span) => {
            job.append(&text[..span.start], 0.0, plain.clone());
            job.append(&text[span.start..span.end], 0.0, underlined);
            job.append(&text[span.end..], 0.0, plain);
        }
        None => job.append(text, 0.0, plain),
    }
    job
}

impl DesktopApp {
    /// 수식 계산 on the active cell: opens the dialog on its formula and asks the engine for the first query.
    pub(in crate::app) fn workbook_evaluate_command(&mut self, id: &str) -> Result<(), String> {
        if id != "workbook.evaluate_formula_dialog" {
            return Err(format!("알 수 없는 수식 계산 명령입니다: {id}"));
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let artifact_id = active.id.clone();
        let grid = self.workbook_grids.get_mut(&artifact_id).ok_or("셀을 선택해 주세요")?;
        if grid.row == 0 || !grid.input.starts_with('=') {
            return Err("수식이 있는 셀을 선택해 주세요".into());
        }
        let frame = Frame { sheet: grid.sheet as u32 + 1, cell: format!("{}{}", column_name(grid.col), grid.row), step: 0 };
        let revision = grid.revision;
        grid.evaluate = Some(EvaluateDialog { frames: vec![frame.clone()], result: None });
        self.evaluate_query(&artifact_id, revision, &frame);
        Ok(())
    }

    fn evaluate_query(&mut self, artifact_id: &str, revision: u64, frame: &Frame) {
        self.call(
            "artifact.inspect",
            json!({"artifact_id": artifact_id, "revision": revision, "evaluate_step": {"sheet": frame.sheet, "cell": frame.cell, "step": frame.step}}),
            PendingAction::EvaluateStep { artifact_id: artifact_id.into(), revision, sheet: frame.sheet, cell: frame.cell.clone(), step: frame.step },
        );
    }

    /// The engine's answer to a query. It is kept only while the dialog is still on the frame and step it asked about.
    pub(in crate::app) fn evaluate_read(&mut self, artifact_id: &str, sheet: u32, cell: &str, step: u32, value: Value) {
        let Some(dialog) = self.workbook_grids.get_mut(artifact_id).and_then(|g| g.evaluate.as_mut()) else { return };
        let Some(frame) = dialog.frames.last() else { return };
        if frame.sheet != sheet || frame.cell != cell || frame.step != step {
            return;
        }
        dialog.result = serde_json::from_value(value).ok();
    }

    fn evaluate_act(&mut self, artifact_id: &str, action: Action) {
        let Some(grid) = self.workbook_grids.get_mut(artifact_id) else { return };
        let revision = grid.revision;
        if action == Action::Close {
            grid.evaluate = None;
            return;
        }
        let Some(dialog) = grid.evaluate.as_mut() else { return };
        let enter = dialog.result.as_ref().and_then(|r| r.enter.clone());
        let stepped = dialog.result.as_ref().is_some_and(|r| r.underline.is_some());
        match action {
            Action::Step if stepped => {
                if let Some(frame) = dialog.frames.last_mut() {
                    frame.step += 1;
                }
            }
            Action::Enter => match enter {
                Some(target) => dialog.frames.push(Frame { sheet: target.sheet, cell: target.cell, step: 0 }),
                None => return,
            },
            Action::Exit if dialog.frames.len() > 1 => {
                dialog.frames.pop();
            }
            Action::Restart => {
                dialog.frames.truncate(1);
                if let Some(frame) = dialog.frames.first_mut() {
                    frame.step = 0;
                }
            }
            _ => return,
        }
        dialog.result = None;
        let Some(frame) = dialog.frames.last().cloned() else { return };
        self.evaluate_query(artifact_id, revision, &frame);
    }

    pub(in crate::app) fn draw_evaluate_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let id = active.id.clone();
        let Some(dialog) = self.workbook_grids.get(&id).and_then(|g| g.evaluate.as_ref()) else { return };
        let result = dialog.result.clone();
        let depth = dialog.frames.len();
        let restartable = depth > 1 || dialog.frames.last().is_some_and(|f| f.step > 0);
        let mut open = true;
        let mut action = None;
        egui::Window::new(crate::i18n::tr(TITLE))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(result) = &result {
                    ui.label(formula_text(ui, result));
                }
                let stepped = result.as_ref().is_some_and(|r| r.underline.is_some());
                let entered = result.as_ref().is_some_and(|r| r.enter.is_some());
                ui.horizontal(|ui| {
                    if ui.add_enabled(stepped, egui::Button::new(step_button_label())).clicked() {
                        action = Some(Action::Step);
                    }
                    if ui.add_enabled(entered, egui::Button::new(crate::i18n::tr(ENTER_LABEL))).clicked() {
                        action = Some(Action::Enter);
                    }
                    if ui.add_enabled(depth > 1, egui::Button::new(crate::i18n::tr(EXIT_LABEL))).clicked() {
                        action = Some(Action::Exit);
                    }
                    if ui.add_enabled(restartable, egui::Button::new(crate::i18n::tr(RESTART_LABEL))).clicked() {
                        action = Some(Action::Restart);
                    }
                    if ui.button(crate::i18n::tr(CLOSE_LABEL)).clicked() {
                        action = Some(Action::Close);
                    }
                });
            });
        if !open {
            action = Some(Action::Close);
        }
        if let Some(action) = action {
            self.evaluate_act(&id, action);
        }
    }
}
