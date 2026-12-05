//! Data validation of the grid (X5-C): the 데이터 유효성 검사 dialog with its 설정, 입력 메시지 and 오류 메시지 tabs, the commands
//! that send one edit each, the list arrow and input message of the selected cell, and the alert of a refused entry. The check of an
//! entry is the engine's (`designllm-xlsx`); this module builds rules and draws what the rules ask for.

use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::{DltError, OfficeEdit, WorkbookAlertStyle, WorkbookDataValidation, WorkbookListSource, WorkbookValidation, WorkbookValidationAlert, WorkbookValidationKind, WorkbookValidationMessage, Worksheet};
use eframe::egui::{Align2, Area, Color32, Frame, Id, Order, Pos2, Rect, Stroke};
use serde_json::{json, Value};

const KINDS: [&str; 8] = ["모든 값", "정수", "소수", "목록", "날짜", "시간", "텍스트 길이", "사용자 지정"];
const OPERATORS: [(&str, &str); 8] = [
    ("between", "사이"), ("notBetween", "사이 아님"), ("equal", "같음"), ("notEqual", "같지 않음"),
    ("greaterThan", "보다 큼"), ("lessThan", "보다 작음"), ("greaterThanOrEqual", "크거나 같음"), ("lessThanOrEqual", "작거나 같음"),
];
const STYLES: [(&str, &str); 3] = [("stop", "중지"), ("warning", "경고"), ("information", "정보")];

/// The dialog's fields. `tab` is 0 for 설정, 1 for 입력 메시지 and 2 for 오류 메시지.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct DvDraft {
    tab: usize,
    range: String,
    kind: usize,
    operator: usize,
    value1: String,
    value2: String,
    list_source: String,
    list_from_range: bool,
    custom: String,
    ignore_blank: bool,
    in_cell_dropdown: bool,
    input_on: bool,
    input_title: String,
    input_text: String,
    alert_on: bool,
    alert_style: usize,
    alert_title: String,
    alert_text: String,
}

impl DvDraft {
    fn new(range: String) -> Self {
        Self {
            tab: 0, range, kind: 0, operator: 0, value1: String::new(), value2: String::new(), list_source: String::new(),
            list_from_range: false, custom: String::new(), ignore_blank: true, in_cell_dropdown: true, input_on: true,
            input_title: String::new(), input_text: String::new(), alert_on: true, alert_style: 0, alert_title: String::new(), alert_text: String::new(),
        }
    }

    fn from_rule(range: String, validation: &WorkbookDataValidation) -> Self {
        let rule = &validation.rule;
        let mut draft = Self::new(range);
        draft.ignore_blank = rule.ignore_blank;
        draft.in_cell_dropdown = rule.in_cell_dropdown;
        let pair = |operator: &str, formulas: &[String], draft: &mut Self| {
            draft.operator = OPERATORS.iter().position(|(id, _)| *id == operator).unwrap_or(0);
            draft.value1 = formulas.first().cloned().unwrap_or_default();
            draft.value2 = formulas.get(1).cloned().unwrap_or_default();
        };
        match &rule.kind {
            WorkbookValidationKind::Any => draft.kind = 0,
            WorkbookValidationKind::Whole { operator, formulas } => { draft.kind = 1; pair(operator, formulas, &mut draft); }
            WorkbookValidationKind::Decimal { operator, formulas } => { draft.kind = 2; pair(operator, formulas, &mut draft); }
            WorkbookValidationKind::List { source } => {
                draft.kind = 3;
                match source {
                    WorkbookListSource::Items { values } => draft.list_source = values.join(", "),
                    WorkbookListSource::Range { range } => {
                        draft.list_from_range = true;
                        draft.list_source = range.clone();
                    }
                }
            }
            WorkbookValidationKind::Date { operator, formulas } => { draft.kind = 4; pair(operator, formulas, &mut draft); }
            WorkbookValidationKind::Time { operator, formulas } => { draft.kind = 5; pair(operator, formulas, &mut draft); }
            WorkbookValidationKind::TextLength { operator, formulas } => { draft.kind = 6; pair(operator, formulas, &mut draft); }
            WorkbookValidationKind::Custom { formula } => {
                draft.kind = 7;
                draft.custom = formula.clone();
            }
        }
        if let Some(input) = &rule.input {
            draft.input_on = true;
            draft.input_title = input.title.clone();
            draft.input_text = input.text.clone();
        }
        draft.alert_on = rule.alert.is_some();
        if let Some(alert) = &rule.alert {
            draft.alert_style = match alert.style {
                WorkbookAlertStyle::Stop => 0,
                WorkbookAlertStyle::Warning => 1,
                WorkbookAlertStyle::Information => 2,
            };
            draft.alert_title = alert.title.clone();
            draft.alert_text = alert.text.clone();
        }
        draft
    }

    /// The rule this draft describes, or the message of the field that is missing.
    fn rule(&self) -> Result<WorkbookValidation, String> {
        let required = |text: &str| {
            let text = text.trim();
            if text.is_empty() { Err("값을 입력해 주세요".to_owned()) } else { Ok(text.to_owned()) }
        };
        let operator = OPERATORS[self.operator].0.to_owned();
        let formulas = || -> Result<Vec<String>, String> {
            if matches!(operator.as_str(), "between" | "notBetween") {
                Ok(vec![required(&self.value1)?, required(&self.value2)?])
            } else {
                Ok(vec![required(&self.value1)?])
            }
        };
        let kind = match self.kind {
            0 => WorkbookValidationKind::Any,
            1 => WorkbookValidationKind::Whole { operator: operator.clone(), formulas: formulas()? },
            2 => WorkbookValidationKind::Decimal { operator: operator.clone(), formulas: formulas()? },
            3 => WorkbookValidationKind::List {
                source: if self.list_from_range {
                    WorkbookListSource::Range { range: required(&self.list_source)? }
                } else {
                    let values: Vec<String> = self.list_source.split(',').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect();
                    if values.is_empty() {
                        return Err("목록 항목을 입력해 주세요".into());
                    }
                    WorkbookListSource::Items { values }
                },
            },
            4 => WorkbookValidationKind::Date { operator: operator.clone(), formulas: formulas()? },
            5 => WorkbookValidationKind::Time { operator: operator.clone(), formulas: formulas()? },
            6 => WorkbookValidationKind::TextLength { operator: operator.clone(), formulas: formulas()? },
            _ => WorkbookValidationKind::Custom { formula: required(self.custom.trim_start_matches('='))? },
        };
        let input = self.input_on.then(|| WorkbookValidationMessage { title: self.input_title.trim().to_owned(), text: self.input_text.trim().to_owned() });
        let alert = self.alert_on.then(|| WorkbookValidationAlert {
            style: match self.alert_style {
                1 => WorkbookAlertStyle::Warning,
                2 => WorkbookAlertStyle::Information,
                _ => WorkbookAlertStyle::Stop,
            },
            title: self.alert_title.trim().to_owned(),
            text: self.alert_text.trim().to_owned(),
        });
        Ok(WorkbookValidation { kind, ignore_blank: self.ignore_blank, in_cell_dropdown: self.in_cell_dropdown, input, alert })
    }
}

/// The validation whose ranges include the cell (one-based), if any.
pub(super) fn validation_at(ws: &Worksheet, row: u32, col: u32) -> Option<&WorkbookDataValidation> {
    ws.data_validations.iter().find(|v| {
        v.ranges.iter().any(|range| range_bounds(range).is_some_and(|((top, left), (bottom, right))| (top..=bottom).contains(&row) && (left..=right).contains(&col)))
    })
}

/// The text the alert shows for a refused entry, from the engine's refusal message.
pub(super) fn refusal_message(error: &str) -> Option<String> {
    // The error arrives with its format prefix ("XLSX: entry refused by data validation: …"): the text after the marker is the alert.
    const MARKER: &str = "entry refused by data validation: ";
    match error.find(MARKER) {
        Some(at) => Some(error[at + MARKER.len()..].to_owned()),
        None => error.contains("data validation").then(|| error.to_owned()),
    }
}

/// The list arrow of the selected cell, drawn at its bottom right when its rule is a list with the arrow shown.
pub(super) fn paint_list_arrow(painter: &egui::Painter, rect: Rect) {
    let arrow = Rect::from_min_size(Pos2::new(rect.right() - 16.0, rect.bottom() - 16.0), egui::vec2(16.0, 16.0));
    painter.rect_filled(arrow, 0.0, Color32::from_rgb(0xF2, 0xF2, 0xF2));
    painter.rect_stroke(arrow, 0.0, Stroke::new(1.0, Color32::from_rgb(0x9A, 0x9A, 0x9A)), egui::StrokeKind::Inside);
    let c = arrow.center();
    painter.add(egui::Shape::convex_polygon(vec![Pos2::new(c.x - 4.0, c.y - 2.0), Pos2::new(c.x + 4.0, c.y - 2.0), Pos2::new(c.x, c.y + 3.0)], Color32::from_rgb(0x40, 0x40, 0x40), Stroke::NONE));
}

/// Whether the value of a cell breaks its rule: the check behind 잘못된 데이터 표시. The value is the entry as typed, or the number
/// it shows. A blank cell passes. A formula entry, a date, a time, a custom formula, a list range and an operand that is a cell
/// reference are not evaluated here and pass; the engine's check of an entry is the one that refuses it.
pub(super) fn breaks_rule(rule: &WorkbookValidation, cell: &designllm_contracts::WorkbookCell) -> bool {
    let entry = cell.input.trim();
    if entry.is_empty() || entry.starts_with('=') {
        return false;
    }
    let number = cell.numeric_value.or_else(|| entry.parse::<f64>().ok());
    match &rule.kind {
        WorkbookValidationKind::Any | WorkbookValidationKind::Custom { .. } => false,
        WorkbookValidationKind::Whole { operator, formulas } => match number {
            Some(value) => value.fract() != 0.0 || within(value, operator, formulas) == Some(false),
            None => true,
        },
        WorkbookValidationKind::Decimal { operator, formulas } => match number {
            Some(value) => within(value, operator, formulas) == Some(false),
            None => true,
        },
        WorkbookValidationKind::TextLength { operator, formulas } => within(entry.chars().count() as f64, operator, formulas) == Some(false),
        WorkbookValidationKind::List { source: WorkbookListSource::Items { values } } => !values.iter().any(|value| value == entry),
        WorkbookValidationKind::List { .. } | WorkbookValidationKind::Date { .. } | WorkbookValidationKind::Time { .. } => false,
    }
}

/// The comparison of a value with the operands of a rule: `Some(true)` when it passes, `None` when an operand is not a number
/// (a reference or a formula), which this check does not evaluate.
fn within(value: f64, operator: &str, formulas: &[String]) -> Option<bool> {
    let operands = formulas.iter().map(|formula| formula.trim().parse::<f64>().ok()).collect::<Option<Vec<f64>>>()?;
    Some(match (operator, operands.as_slice()) {
        ("between", [low, high]) => (*low..=*high).contains(&value),
        ("notBetween", [low, high]) => !(*low..=*high).contains(&value),
        ("equal", [a]) => value == *a,
        ("notEqual", [a]) => value != *a,
        ("greaterThan", [a]) => value > *a,
        ("lessThan", [a]) => value < *a,
        ("greaterThanOrEqual", [a]) => value >= *a,
        ("lessThanOrEqual", [a]) => value <= *a,
        _ => return None,
    })
}

/// The red circle of 잘못된 데이터 표시, drawn inside the cell.
pub(super) fn paint_invalid_circle(painter: &egui::Painter, rect: Rect) {
    let radius = (rect.width().min(rect.height()) / 2.0 - 2.0).max(2.0);
    painter.circle_stroke(rect.center(), radius, Stroke::new(1.5, Color32::from_rgb(0xE5, 0x39, 0x35)));
}

impl DesktopApp {
    /// The data-validation commands: the dialog opens on the selection (or on the rule of its active cell); the edits send one
    /// `EditOfficeObject` each. A range in the arguments is the scope; without it the selection is.
    pub(in crate::app) fn workbook_dv_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get(&active).ok_or("셀을 선택해 주세요")?;
        let sheet_index = grid.sheet;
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
        if let Some(grid) = self.workbook_grids.get_mut(&active) {
            if keep {
                grid.dv_dialog = Some(draft);
            }
        }
        for (command, args) in actions {
            self.invoke_ui(command, args);
        }
    }
}

fn settings_tab(ui: &mut Ui, draft: &mut DvDraft) {
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("허용"));
        egui::ComboBox::from_id_salt("workbook-dv-kind").selected_text(crate::i18n::tr(KINDS[draft.kind])).show_ui(ui, |ui| {
            for (index, name) in KINDS.iter().enumerate() {
                ui.selectable_value(&mut draft.kind, index, crate::i18n::tr(name));
            }
        });
    });
    match draft.kind {
        1..=2 | 4..=6 => {
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("데이터"));
                egui::ComboBox::from_id_salt("workbook-dv-operator").selected_text(crate::i18n::tr(OPERATORS[draft.operator].1)).show_ui(ui, |ui| {
                    for (index, (_, label)) in OPERATORS.iter().enumerate() {
                        ui.selectable_value(&mut draft.operator, index, crate::i18n::tr(label));
                    }
                });
            });
            let between = matches!(OPERATORS[draft.operator].0, "between" | "notBetween");
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr(if between { "최솟값" } else { "값" }));
                ui.add(egui::TextEdit::singleline(&mut draft.value1).desired_width(160.0));
                if between {
                    ui.label(crate::i18n::tr("최댓값"));
                    ui.add(egui::TextEdit::singleline(&mut draft.value2).desired_width(160.0));
                }
            });
        }
        3 => {
            ui.horizontal(|ui| {
                ui.radio_value(&mut draft.list_from_range, false, crate::i18n::tr("값 목록"));
                ui.radio_value(&mut draft.list_from_range, true, crate::i18n::tr("범위 참조"));
            });
            ui.add(egui::TextEdit::singleline(&mut draft.list_source).desired_width(380.0).hint_text(if draft.list_from_range { "$H$1:$H$5" } else { "예: 예, 아니요, 보류" }));
            ui.checkbox(&mut draft.in_cell_dropdown, crate::i18n::tr("셀 안에 드롭다운 목록 표시"));
        }
        7 => {
            ui.horizontal(|ui| {
                ui.label("=");
                ui.add(egui::TextEdit::singleline(&mut draft.custom).desired_width(340.0));
            });
        }
        _ => {}
    }
    ui.checkbox(&mut draft.ignore_blank, crate::i18n::tr("빈 셀 무시"));
}

fn input_tab(ui: &mut Ui, draft: &mut DvDraft) {
    ui.checkbox(&mut draft.input_on, crate::i18n::tr("셀을 선택하면 입력 메시지 표시"));
    ui.add_enabled_ui(draft.input_on, |ui| {
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("제목"));
            ui.add(egui::TextEdit::singleline(&mut draft.input_title).desired_width(340.0));
        });
        ui.add(egui::TextEdit::multiline(&mut draft.input_text).desired_width(420.0).desired_rows(4));
    });
}

fn alert_tab(ui: &mut Ui, draft: &mut DvDraft) {
    ui.checkbox(&mut draft.alert_on, crate::i18n::tr("잘못된 데이터를 입력하면 오류 메시지 표시"));
    ui.add_enabled_ui(draft.alert_on, |ui| {
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("스타일"));
            egui::ComboBox::from_id_salt("workbook-dv-style").selected_text(crate::i18n::tr(STYLES[draft.alert_style].1)).show_ui(ui, |ui| {
                for (index, (_, label)) in STYLES.iter().enumerate() {
                    ui.selectable_value(&mut draft.alert_style, index, crate::i18n::tr(label));
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("제목"));
            ui.add(egui::TextEdit::singleline(&mut draft.alert_title).desired_width(340.0));
        });
        ui.add(egui::TextEdit::multiline(&mut draft.alert_text).desired_width(420.0).desired_rows(4));
    });
}

/// The input message of the selected cell, shown under it while the cell is selected.
pub(super) fn paint_input_message(ctx: &egui::Context, anchor: Pos2, title: &str, text: &str) {
    Area::new(Id::new("workbook-dv-input-message")).order(Order::Tooltip).fixed_pos(anchor).interactable(false).show(ctx, |ui| {
        Frame::new().fill(Color32::from_rgb(0xFF, 0xFF, 0xE1)).stroke(Stroke::new(1.0, Color32::from_rgb(0x60, 0x60, 0x60))).inner_margin(6.0).show(ui, |ui| {
            ui.set_max_width(260.0);
            if !title.is_empty() {
                ui.label(egui::RichText::new(title).strong());
            }
            if !text.is_empty() {
                ui.label(text);
            }
        });
    });
}

/// The engine's default message of a refused entry (`designllm-xlsx`, validation_check.rs). The alert shows Excel's own text for
/// it; a rule's own alert text is shown as written.
const ENGINE_DEFAULT_MESSAGE: &str = "The value does not match the data validation of this cell.";
/// Excel's default text of its Stop alert, Korean UI. Captured from Excel 16 (target/agile/x5/c/alert_capture.json).
const EXCEL_STOP_TEXT: &str = "이 값은 이 셀에 정의된 데이터 유효성 검사 제한에 부합하지 않습니다.";

/// The text the alert shows: Excel's default for the engine's default message, otherwise the rule's own text.
pub(super) fn alert_text(message: &str) -> &str {
    if message == ENGINE_DEFAULT_MESSAGE { EXCEL_STOP_TEXT } else { message }
}

/// Excel's alert icon of a style: the Stop sign (a red circle with a white cross), a yellow warning triangle with a mark, or a blue
/// information circle with an "i".
fn alert_icon(ui: &mut Ui, style: WorkbookAlertStyle) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    match style {
        WorkbookAlertStyle::Stop => {
            painter.circle_filled(c, 15.0, Color32::from_rgb(0xE0, 0x2B, 0x1B));
            let stroke = Stroke::new(3.0, Color32::WHITE);
            painter.line_segment([Pos2::new(c.x - 6.0, c.y - 6.0), Pos2::new(c.x + 6.0, c.y + 6.0)], stroke);
            painter.line_segment([Pos2::new(c.x + 6.0, c.y - 6.0), Pos2::new(c.x - 6.0, c.y + 6.0)], stroke);
        }
        WorkbookAlertStyle::Warning => {
            let triangle = vec![Pos2::new(c.x, c.y - 15.0), Pos2::new(c.x + 16.0, c.y + 13.0), Pos2::new(c.x - 16.0, c.y + 13.0)];
            painter.add(egui::Shape::convex_polygon(triangle, Color32::from_rgb(0xFF, 0xC1, 0x07), Stroke::NONE));
            painter.line_segment([Pos2::new(c.x, c.y - 6.0), Pos2::new(c.x, c.y + 4.0)], Stroke::new(3.0, Color32::BLACK));
            painter.circle_filled(Pos2::new(c.x, c.y + 8.0), 2.0, Color32::BLACK);
        }
        WorkbookAlertStyle::Information => {
            painter.circle_filled(c, 15.0, Color32::from_rgb(0x1E, 0x78, 0xD2));
            painter.circle_filled(Pos2::new(c.x, c.y - 7.0), 2.2, Color32::WHITE);
            painter.line_segment([Pos2::new(c.x, c.y - 2.0), Pos2::new(c.x, c.y + 8.0)], Stroke::new(3.0, Color32::WHITE));
        }
    }
}

/// The answer to the alert of a refused entry. 다시 시도 and 아니요 keep the entry in the cell for another try, 취소 (and closing the
/// window) discards it, and 예 or 확인 keeps it as confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlertAnswer {
    Retry,
    Cancel,
    Confirm,
}

/// The alert of a refused entry: its style, the title and text Excel shows, and whether the user must answer before the entry is kept.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RefusalAlert {
    pub style: WorkbookAlertStyle,
    pub title: String,
    pub message: String,
    pub needs_confirmation: bool,
}

/// The alert of a refused entry in `error`: from the engine's `DATA_VALIDATION` diagnostic, or from the refusal text of an error
/// without one. Any other error gives None.
pub(crate) fn refusal_alert(error: &DltError) -> Option<RefusalAlert> {
    if let Some(found) = error.diagnostics.iter().find(|diagnostic| diagnostic.code == "DATA_VALIDATION") {
        let style = match found.params.get("style")?.as_str()? {
            "stop" => WorkbookAlertStyle::Stop,
            "warning" => WorkbookAlertStyle::Warning,
            "information" => WorkbookAlertStyle::Information,
            _ => return None,
        };
        return Some(RefusalAlert {
            style,
            title: found.params.get("title").and_then(Value::as_str).unwrap_or_default().to_owned(),
            message: found.message.clone(),
            needs_confirmation: found.params.get("needs_confirmation").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    refusal_message(&error.message).map(|message| RefusalAlert { style: WorkbookAlertStyle::Stop, title: String::new(), message, needs_confirmation: false })
}

/// The help link of the alert's 도움말 button: the project's README.
const HELP_URL: &str = "https://github.com/KIMY0UNGGON/DesignLLMTool#readme";

/// The alert of a refused entry, drawn over the grid until it is answered. Its buttons are Excel's buttons of the style: Stop has
/// 다시 시도 and 취소, Warning has 예, 아니요 and 취소, Information has 확인 and 취소. Each has 도움말. Closing the window is 취소.
/// Returns the answer given in this frame; the answer's effect on the grid is applied here, and a confirmation is sent by the caller.
pub(super) fn draw_refusal_alert(ctx: &egui::Context, grid: &mut super::GridState) -> Option<AlertAnswer> {
    let alert = grid.message_alert.clone()?;
    let mut open = true;
    let mut answer = None;
    let title = if alert.title.is_empty() { "Microsoft Excel".to_owned() } else { alert.title.clone() };
    egui::Window::new(title).id(Id::new("workbook-dv-alert")).open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
        ui.horizontal_top(|ui| {
            alert_icon(ui, alert.style);
            let mut body = crate::i18n::tr(alert_text(&alert.message)).into_owned();
            if alert.style == WorkbookAlertStyle::Warning {
                body.push_str("\n\n");
                body.push_str(&crate::i18n::tr("계속할까요?"));
            }
            ui.label(body);
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let buttons: &[(&str, AlertAnswer)] = match alert.style {
                WorkbookAlertStyle::Stop => &[("다시 시도", AlertAnswer::Retry), ("취소", AlertAnswer::Cancel)],
                WorkbookAlertStyle::Warning => &[("예", AlertAnswer::Confirm), ("아니요", AlertAnswer::Retry), ("취소", AlertAnswer::Cancel)],
                WorkbookAlertStyle::Information => &[("확인", AlertAnswer::Confirm), ("취소", AlertAnswer::Cancel)],
            };
            for (label, value) in buttons {
                if ui.button(crate::i18n::tr(label)).clicked() {
                    answer = Some(*value);
                }
            }
            if ui.button(crate::i18n::tr("도움말")).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(HELP_URL));
            }
        });
    });
    if !open && answer.is_none() {
        answer = Some(AlertAnswer::Cancel);
    }
    match answer {
        Some(AlertAnswer::Cancel) => {
            grid.input = grid.original.clone();
            grid.editing = false;
            grid.message_alert = None;
        }
        Some(AlertAnswer::Retry) => {
            grid.focus_cell = true;
            grid.message_alert = None;
        }
        Some(AlertAnswer::Confirm) => grid.message_alert = None,
        None => {}
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_rule_round_trips_and_rejects_a_missing_value() {
        let mut draft = DvDraft::new("B2:B9".into());
        draft.kind = 3;
        draft.list_source = "예, 아니요,".into();
        let rule = draft.rule().unwrap();
        assert_eq!(serde_json::to_value(&rule.kind).unwrap(), json!({"type": "list", "source": {"from": "items", "values": ["예", "아니요"]}}));
        let back = DvDraft::from_rule("B2:B9".into(), &WorkbookDataValidation { ranges: vec!["B2:B9".into()], rule: rule.clone() });
        assert_eq!((back.kind, back.list_source.as_str(), back.alert_on), (3, "예, 아니요", true));
        draft.list_source = " ".into();
        assert!(draft.rule().is_err());
    }

    /// A new rule sends Excel's defaults: the input message and the Stop alert are on, with empty title and text, blanks
    /// ignored, the dropdown shown. The engine writes these as Excel does (xlsx data_validation.rs gui_default_payloads_*).
    #[test]
    fn a_new_rule_sends_excels_defaults() {
        let mut draft = DvDraft::new("B2:B11".into());
        draft.kind = 0;
        let rule = draft.rule().unwrap();
        assert!(rule.ignore_blank && rule.in_cell_dropdown);
        match &rule.input {
            Some(designllm_contracts::WorkbookValidationMessage { title, text }) => assert!(title.is_empty() && text.is_empty()),
            None => panic!("a new rule shows the input message"),
        }
        match &rule.alert {
            Some(designllm_contracts::WorkbookValidationAlert { style: designllm_contracts::WorkbookAlertStyle::Stop, title, text }) => {
                assert!(title.is_empty() && text.is_empty())
            }
            _ => panic!("a new rule alerts with Stop"),
        }
    }

    #[test]
    fn refusal_text_comes_from_the_engine_message() {
        assert_eq!(refusal_message("entry refused by data validation: 1~10만"), Some("1~10만".to_owned()));
        assert_eq!(refusal_message("XLSX: entry refused by data validation: 1~10만"), Some("1~10만".to_owned()));
        assert_eq!(refusal_message("something else"), None);
    }

    #[test]
    fn a_refusal_alert_takes_its_style_title_and_confirmation_from_the_engine() {
        let mut error = DltError::invalid("XLSX: entry needs confirmation by data validation: 0보다 커야 함");
        error.diagnostics.push(designllm_contracts::Diagnostic {
            code: "DATA_VALIDATION".into(),
            message: "0보다 커야 함".into(),
            node_id: None,
            blocking: true,
            params: std::collections::BTreeMap::from([
                ("style".to_owned(), json!("warning")),
                ("title".to_owned(), json!("경고 제목")),
                ("needs_confirmation".to_owned(), json!(true)),
            ]),
        });
        assert_eq!(
            refusal_alert(&error),
            Some(RefusalAlert { style: WorkbookAlertStyle::Warning, title: "경고 제목".into(), message: "0보다 커야 함".into(), needs_confirmation: true })
        );
        // Without the diagnostic, the refusal text still makes a Stop alert.
        let plain = DltError::invalid("XLSX: entry refused by data validation: 1부터 10까지");
        assert_eq!(refusal_alert(&plain).map(|a| (a.style, a.needs_confirmation)), Some((WorkbookAlertStyle::Stop, false)));
        assert_eq!(refusal_alert(&DltError::invalid("XLSX: something else")), None);
    }

    #[test]
    fn the_dialog_default_rule_is_the_payload_whose_saved_xml_matches_excel() {
        // The same payload as the engine's test gui_default_payloads_match_excels_saved_xml (any value, input and alert on).
        let rule = DvDraft::new("K2:K11".into()).rule().unwrap();
        let expected: WorkbookValidation = serde_json::from_value(json!({
            "kind": {"type": "any"},
            "ignore_blank": true,
            "in_cell_dropdown": true,
            "input": {"title": "", "text": ""},
            "alert": {"style": "stop", "title": "", "text": ""}
        }))
        .unwrap();
        assert_eq!(rule, expected);
    }

    #[test]
    fn invalid_circles_follow_the_rule_and_pass_what_is_not_checked() {
        fn entry(input: &str) -> designllm_contracts::WorkbookCell {
            let number = input.parse::<f64>().ok();
            serde_json::from_value(json!({"input": input, "display": input, "bold": false, "italic": false, "numeric_value": number})).unwrap()
        }
        fn rule(kind: Value) -> WorkbookValidation {
            serde_json::from_value(json!({"kind": kind})).unwrap()
        }
        let whole = rule(json!({"type": "whole", "operator": "between", "formulas": ["1", "10"]}));
        assert!(!breaks_rule(&whole, &entry("5")));
        assert!(breaks_rule(&whole, &entry("11")));
        assert!(breaks_rule(&whole, &entry("2.5")));
        assert!(breaks_rule(&whole, &entry("abc")));
        assert!(!breaks_rule(&whole, &entry("")));
        let decimal = rule(json!({"type": "decimal", "operator": "greaterThan", "formulas": ["0"]}));
        assert!(!breaks_rule(&decimal, &entry("0.5")));
        assert!(breaks_rule(&decimal, &entry("-1")));
        let length = rule(json!({"type": "text_length", "operator": "lessThan", "formulas": ["4"]}));
        assert!(!breaks_rule(&length, &entry("abc")));
        assert!(breaks_rule(&length, &entry("abcd")));
        let list = rule(json!({"type": "list", "source": {"from": "items", "values": ["예", "아니요"]}}));
        assert!(!breaks_rule(&list, &entry("예")));
        assert!(breaks_rule(&list, &entry("보류")));
        let by_reference = rule(json!({"type": "whole", "operator": "between", "formulas": ["$B$1", "10"]}));
        assert!(!breaks_rule(&by_reference, &entry("50")));
        assert!(!breaks_rule(&whole, &entry("=A1")));
        assert!(!breaks_rule(&rule(json!({"type": "any"})), &entry("abc")));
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
