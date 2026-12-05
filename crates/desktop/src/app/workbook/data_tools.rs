//! The Data tab tools and the Review tab of a workbook (X5-G part A): Remove Duplicates, Sort on several keys (values, cell colour,
//! font colour, custom lists), Subtotal, Group and Ungroup, Text to Columns, and sheet and workbook protection. A dialog opens with
//! `workbook.data_dialog_open` on the selection; its OK sends one run command, which sends one `EditOfficeObject` to the active sheet.
//! Coordinates are one-based, as the engine's ranges are (`B2:D9`).
pub use designllm_workbook_ui::data_tools::*;


use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::text_to_columns::{TextColumnFormat};
use designllm_contracts::{OfficeEdit, OutlineAxis, SortKeySpec, SubtotalFunction, TextSplit};
use eframe::egui::{Align2, Color32, Id};
use serde_json::{json, Value};

impl DesktopApp {
    /// Sends one data-tool or protection operation. The change allows the intents of the operation (`Operation::intents`), so the
    /// command and the host agree on what the operation may write.
    fn data_change(&mut self, operation: Operation) -> Result<(), String> {
        let allowed: Vec<Intent> = operation.intents().into_iter().collect();
        self.change(vec![operation], &allowed)
    }

    /// The data-tools commands. A dialog opens on the selection, or on the range the arguments give. A run command sends its edit to
    /// the active sheet; a dedupe run also sets the message box with the count of values it removed.
    pub(in crate::app) fn data_tools_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let (sheet, selection) = {
            let grid = self.workbook_grids.get(&active).ok_or("셀을 선택해 주세요")?;
            let ((top, left), (bottom, right)) = grid.selection_bounds();
            (grid.sheet, (top, left, bottom, right))
        };
        let scope = match args.get("range").and_then(Value::as_str) {
            Some(text) => {
                let ((top, left), (bottom, right)) = range_bounds(text).ok_or("범위를 읽을 수 없습니다")?;
                (top, left, bottom, right)
            }
            None => selection,
        };
        let range = area_text(scope.0, scope.1, scope.2, scope.3);
        let object = (sheet + 1).to_string();
        let flag = |name: &str| args.get(name).and_then(Value::as_bool).unwrap_or(false);
        let axis = || -> Result<OutlineAxis, String> {
            serde_json::from_value(args.get("axis").cloned().unwrap_or(Value::Null)).map_err(|error| format!("axis: {error}"))
        };
        let edit = match id {
            "workbook.data_dialog_open" => {
                let name = args.get("dialog").and_then(Value::as_str).ok_or("dialog 값이 필요합니다")?;
                let kind = Kind::parse(name).ok_or_else(|| format!("알 수 없는 대화 상자입니다: {name}"))?;
                let header = match self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) {
                    Some(ArtifactBody::Workbook(sheets)) => looks_like_header(sheets.get(sheet), scope),
                    _ => false,
                };
                let width = (scope.3 - scope.1 + 1) as usize;
                let dialog = Dialog::open(kind, scope, header, width);
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.dialog = Some(dialog);
                }
                return Ok(());
            }
            "workbook.dedupe_run" => {
                let columns = columns_arg(args)?;
                let header = flag("header");
                let before = self.data_rows(sheet, scope, &columns, header);
                let edit = OfficeEdit::RemoveDuplicates { range, columns: columns.clone(), header };
                self.data_change(Operation::EditOfficeObject { object_id: object, edit })?;
                let after = self.data_rows(sheet, scope, &columns, header);
                let message = dedupe_message(before.saturating_sub(after), after);
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.message = Some(message);
                }
                return Ok(());
            }
            "workbook.sort_run" => {
                let keys: Vec<SortKeySpec> = serde_json::from_value(args.get("keys").cloned().unwrap_or(Value::Null)).map_err(|error| format!("keys: {error}"))?;
                OfficeEdit::SortRangeKeys { range, keys, header: flag("header"), match_case: flag("match_case") }
            }
            "workbook.subtotal_run" => {
                let function: SubtotalFunction = serde_json::from_value(args.get("function").cloned().unwrap_or(Value::Null)).map_err(|error| format!("function: {error}"))?;
                OfficeEdit::Subtotal { range, group_column: number_arg(args, "group_column")?, function, columns: columns_arg(args)?, header: flag("header") }
            }
            "workbook.text_to_columns_run" => {
                let split: TextSplit = serde_json::from_value(args.get("split").cloned().unwrap_or(Value::Null)).map_err(|error| format!("split: {error}"))?;
                let columns: Vec<TextColumnFormat> = serde_json::from_value(args.get("columns").cloned().unwrap_or_else(|| json!([]))).map_err(|error| format!("columns: {error}"))?;
                OfficeEdit::TextToColumns { range, split, columns }
            }
            "workbook.outline_group" => OfficeEdit::OutlineGroup { range, axis: axis()?, ungroup: flag("ungroup") },
            "workbook.outline_levels" => {
                let level = args.get("level").and_then(Value::as_u64).filter(|level| (1..=8).contains(level)).ok_or("level은 1부터 8까지입니다")?;
                OfficeEdit::OutlineShowLevels { axis: axis()?, level: level as u8 }
            }
            "workbook.protect_sheet_run" => {
                let allow = serde_json::from_value(args.get("allow").cloned().unwrap_or_else(|| json!({}))).map_err(|error| format!("allow: {error}"))?;
                OfficeEdit::ProtectSheet { password: password_arg(args), allow }
            }
            "workbook.unprotect_sheet_run" => OfficeEdit::UnprotectSheet { password: password_arg(args) },
            "workbook.protect_workbook_run" => OfficeEdit::ProtectWorkbook { password: password_arg(args), structure: flag("structure"), windows: flag("windows") },
            "workbook.unprotect_workbook_run" => OfficeEdit::UnprotectWorkbook { password: password_arg(args) },
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        self.data_change(Operation::EditOfficeObject { object_id: object, edit })
    }

    /// The rows under the header that hold a value in one of `columns`: the rows a Remove Duplicates run leaves behind.
    fn data_rows(&self, sheet: usize, scope: (u32, u32, u32, u32), columns: &[u32], header: bool) -> usize {
        let Some(ArtifactBody::Workbook(sheets)) = self.artifact.as_ref().map(|a| &a.body) else { return 0 };
        let Some(ws) = sheets.get(sheet) else { return 0 };
        let (top, _, bottom, _) = scope;
        ((top + u32::from(header))..=bottom)
            .filter(|row| columns.iter().any(|col| ws.cells.get(&cell_address(*row, *col)).is_some_and(|cell| !cell.input.is_empty())))
            .count()
    }

    /// The column titles of the scope, and the fills and font colours below its header, read from the grid.
    fn facts(&self, sheet: usize, scope: (u32, u32, u32, u32), header: bool) -> Facts {
        let (top, left, bottom, right) = scope;
        let ws = match self.artifact.as_ref().map(|a| &a.body) {
            Some(ArtifactBody::Workbook(sheets)) => sheets.get(sheet),
            _ => None,
        };
        let first = top + u32::from(header);
        let mut facts = Facts::default();
        for col in left..=right {
            let title = if header { ws.and_then(|w| w.cells.get(&cell_address(top, col))).map(|cell| cell.display.clone()).filter(|text| !text.is_empty()) } else { None };
            facts.titles.push(title.unwrap_or_else(|| column_name(col)));
            let (mut fills, mut fonts) = (Vec::new(), Vec::new());
            for row in first..=bottom {
                let Some(cell) = ws.and_then(|w| w.cells.get(&cell_address(row, col))) else { continue };
                if let Some(grid) = &cell.fill {
                    push_colour(&mut fills, grid);
                }
                if let Some(grid) = &cell.color {
                    push_colour(&mut fonts, grid);
                }
            }
            facts.fills.push(fills);
            facts.fonts.push(fonts);
        }
        facts.texts = (first..=bottom).filter_map(|row| ws.and_then(|w| w.cells.get(&cell_address(row, left)))).map(|cell| cell.display.clone()).filter(|text| !text.is_empty()).collect();
        facts
    }

    /// Draws the message box of the last change, then the open dialog. OK sends the dialog's run command and closes the dialog.
    pub(in crate::app) fn draw_data_dialogs(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        if let Some(text) = self.workbook_grids.get(&active).and_then(|grid| grid.data_tools.message.clone()) {
            let mut open = true;
            let mut ok = false;
            egui::Window::new(crate::i18n::tr("데이터 도구"))
                .id(Id::new("workbook-data-message"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(text.as_str());
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ok = ui.button(crate::i18n::tr("확인")).clicked();
                    });
                });
            if ok || !open {
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.message = None;
                }
            }
            return;
        }
        let Some(sheet) = self.workbook_grids.get(&active).map(|grid| grid.sheet) else { return };
        let Some(mut dialog) = self.workbook_grids.get_mut(&active).and_then(|grid| grid.data_tools.dialog.take()) else { return };
        let facts = self.facts(sheet, dialog.scope, dialog.header);
        let mut open = true;
        let mut outcome = Outcome::Open;
        let title = crate::i18n::tr(dialog.kind.title()).into_owned();
        egui::Window::new(title)
            .id(Id::new("workbook-data-tools"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(440.0)
            .show(ctx, |ui| {
                body(ui, &mut dialog, &facts);
                if let Some(error) = &dialog.error {
                    ui.colored_label(Color32::from_rgb(0xB0, 0x30, 0x30), crate::i18n::tr(error).as_ref());
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let wizard = dialog.kind == Kind::TextToColumns;
                    if wizard && dialog.step > 0 && ui.button(crate::i18n::tr("돌아가기")).clicked() {
                        dialog.step -= 1;
                    }
                    if wizard && dialog.step < 2 {
                        if ui.button(crate::i18n::tr("다음")).clicked() {
                            dialog.step += 1;
                        }
                    } else if ui.button(crate::i18n::tr("확인")).clicked() {
                        outcome = Outcome::Submit;
                    }
                    if ui.button(crate::i18n::tr("취소")).clicked() {
                        outcome = Outcome::Cancel;
                    }
                });
            });
        let keep = match outcome {
            Outcome::Submit => match dialog.submit() {
                Ok((command, args)) => {
                    self.invoke_ui(command, args);
                    false
                }
                Err(message) => {
                    dialog.error = Some(message);
                    true
                }
            },
            Outcome::Cancel => false,
            Outcome::Open => open,
        };
        if keep {
            if let Some(grid) = self.workbook_grids.get_mut(&active) {
                grid.data_tools.dialog = Some(dialog);
            }
        }
    }
}

#[cfg(test)]
mod acceptance_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_tool_dialog_opens_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet. A dialog sends no change. The run commands are left out:
        // the host refuses the outline change, because the command's Data intent does not cover the Content intent its edit needs.
        window.step(&mut host, "workbook.data_dialog_open", json!({"dialog": "outline_group"})).expect("the dialog opens right after the rename");
    }
}
