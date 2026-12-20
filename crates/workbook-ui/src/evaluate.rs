//! 수식 계산 (Evaluate Formula). The steps come from the engine (`artifact.inspect` with `evaluate_step`); this file keeps
//! the stack of formulas the dialog is on. 들어가기 pushes the formula cell a reference points to, 나가기 pops it, and each
//! formula keeps the steps made on it.


use designllm_contracts::WorkbookEvaluateStepResult;
use egui;
pub use serde_json::{json, Value};

/// One formula of the stack: its one-based sheet, its A1 address and the steps made on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub sheet: u32,
    pub cell: String,
    pub step: u32,
}

/// The open 수식 계산 dialog of a workbook grid.
#[derive(Default)]
pub struct EvaluateDialog {
    pub frames: Vec<Frame>,
    /// The engine's answer for the last frame at its step. None while the query is pending.
    pub result: Option<WorkbookEvaluateStepResult>,
}

impl EvaluateDialog {
    pub fn would_cycle(&self, target: &designllm_contracts::WorkbookEvaluateTarget) -> bool {
        self.frames.iter().any(|frame| frame.sheet == target.sheet && frame.cell.eq_ignore_ascii_case(&target.cell))
    }
}

/// Labels of the 수식 계산 dialog, as Korean keys (`tr` gives the English). The first step button is `step_button_label`.
pub const TITLE: &str = "수식 계산";
pub const ENTER_LABEL: &str = "들어가기";
pub const EXIT_LABEL: &str = "나가기";
pub const RESTART_LABEL: &str = "다시 시작";
pub const CLOSE_LABEL: &str = "닫기";

/// The first step button: 계산 in Korean and Evaluate in English. 계산 is also the ribbon group's key, which the table maps to
/// "Calculation", so the button's English is picked here.
pub fn step_button_label() -> &'static str {
    match designllm_desktop_ui::i18n::language() {
        designllm_desktop_ui::i18n::Language::English => "Evaluate",
        _ => "계산",
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Step,
    Enter,
    Exit,
    Restart,
    Close,
}

/// The formula as the engine wrote it, with the next sub-expression underlined.
pub fn formula_text(ui: &egui::Ui, result: &WorkbookEvaluateStepResult) -> egui::text::LayoutJob {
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

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::WorkbookEvaluateTarget;

    #[test]
    fn entering_an_ancestor_would_repeat_a_cycle() {
        let dialog = EvaluateDialog { frames: vec![Frame { sheet: 1, cell: "A1".into(), step: 0 }, Frame { sheet: 1, cell: "B1".into(), step: 2 }], result: None };
        assert!(dialog.would_cycle(&WorkbookEvaluateTarget { sheet: 1, cell: "a1".into() }));
        assert!(!dialog.would_cycle(&WorkbookEvaluateTarget { sheet: 2, cell: "A1".into() }));
        assert!(!dialog.would_cycle(&WorkbookEvaluateTarget { sheet: 1, cell: "C1".into() }));
    }
}
