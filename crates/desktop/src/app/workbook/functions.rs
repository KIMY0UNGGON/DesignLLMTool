//! The 함수 라이브러리 of the 수식 tab (X5-D): the ribbon categories, the 함수 삽입 dialog and the recently used list. A chosen
//! function goes onto the formula bar as `=NAME()`, as Excel does, and is committed like any other entry; choosing it sends no
//! change. Not built: the 함수 인수 dialog (Excel's argument names are not verified) and the 함수 더 보기 submenus. Category
//! membership follows Excel's standard categories and is not checked against Excel.
pub use designllm_workbook_ui::functions::*;


use super::*;
use eframe::egui;
use serde_json::Value;

impl DesktopApp {
    /// `workbook.function_insert_dialog` opens the 함수 삽입 window, on the category named by `category` when given.
    /// `workbook.function_insert` puts the function named by `name` on the formula bar.
    pub(in crate::app) fn workbook_function_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get_mut(&active.id).ok_or("셀을 선택해 주세요")?;
        match id {
            "workbook.function_insert_dialog" => {
                let category = args.get("category").and_then(Value::as_u64).map_or(0, |index| index as usize).min(CATEGORIES.len() - 1);
                grid.function_dialog = Some(FunctionDialog { category, ..FunctionDialog::default() });
            }
            "workbook.function_insert" => {
                let wanted = args.get("name").and_then(Value::as_str).unwrap_or_default();
                let name = CATEGORIES.iter().flat_map(|(_, names)| names.iter().copied()).find(|known| *known == wanted).ok_or("알 수 없는 함수입니다")?;
                insert_function(grid, name);
            }
            _ => return Err(format!("알 수 없는 함수 명령입니다: {id}")),
        }
        Ok(())
    }

    /// The 함수 삽입 window: the search text, the category, the functions (of every category while searching), 확인 and 취소.
    pub(in crate::app) fn draw_function_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&active.id) else { return };
        let Some(dialog) = grid.function_dialog.as_mut() else { return };
        let (mut open, mut confirm, mut cancel) = (true, false, false);
        egui::Window::new(crate::i18n::tr(DIALOG_TITLE))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr(SEARCH_LABEL));
                    ui.text_edit_singleline(&mut dialog.search);
                });
                let needle = dialog.search.trim().to_ascii_uppercase();
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr(CATEGORY_LABEL));
                    egui::ComboBox::from_id_salt("function-category").selected_text(crate::i18n::tr(DIALOG_CATEGORY_LABELS[dialog.category])).show_ui(ui, |ui| {
                        for (index, label) in DIALOG_CATEGORY_LABELS.iter().enumerate() {
                            ui.selectable_value(&mut dialog.category, index, crate::i18n::tr(label));
                        }
                    });
                });
                let names: Vec<&'static str> = if needle.is_empty() {
                    CATEGORIES[dialog.category].1.to_vec()
                } else {
                    CATEGORIES.iter().flat_map(|(_, names)| names.iter().copied()).filter(|name| name.contains(needle.as_str())).collect()
                };
                ui.label(crate::i18n::tr(FUNCTION_LABEL));
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for name in names {
                        if ui.selectable_label(dialog.selected == Some(name), name).clicked() {
                            dialog.selected = Some(name);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    confirm = ui.add_enabled_ui(dialog.selected.is_some(), |ui| ui.button(crate::i18n::tr(OK_LABEL)).clicked()).inner;
                    cancel = ui.button(crate::i18n::tr(CANCEL_LABEL)).clicked();
                });
            });
        if !open {
            cancel = true;
        }
        if cancel {
            grid.function_dialog = None;
        } else if confirm {
            let chosen = grid.function_dialog.as_ref().and_then(|dialog| dialog.selected);
            if let Some(name) = chosen {
                insert_function(grid, name);
            }
        }
    }
}
