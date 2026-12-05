//! 셀 스타일 (홈 > 스타일). 적용 applies a named cell style to the selection. 새 셀 스타일 opens the 스타일 dialog with the
//! formats of the active cell, 수정 opens it for a style, 복제 adds a copy, and 삭제 removes a style. The gallery shows
//! the styles in Excel's sections. The engine keeps styles.xml in Excel's order: built-in styles are written in canonical
//! order and deleting a built-in hides it.
pub use designllm_workbook_ui::styles::*;


use super::x5g::*;
use super::*;
use designllm_contracts::{OfficeEdit, WorkbookCellStyle};
use eframe::egui::{self};

impl DesktopApp {
    /// The gallery of the active sheet's cell styles, by section.
    pub(in crate::app) fn cell_style_gallery(&self) -> Vec<(&'static str, Vec<WorkbookCellStyle>)> {
        self.x5g_sheet()
            .map(|sheet| gallery(&sheet.data.cell_styles).into_iter().map(|(label, styles)| (label, styles.into_iter().cloned().collect())).collect())
            .unwrap_or_default()
    }

    /// 셀 스타일 적용, 새 셀 스타일, 셀 스타일 수정 and 셀 스타일 삭제 with a name (the MCP path). 새 셀 스타일 and 셀 스타일 수정
    /// from the ribbon open the 스타일 dialog instead.
    pub(in crate::app) fn cell_style_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or("셀 스타일 이름이 필요합니다")?
            .to_owned();
        let (object_id, range, patch) = {
            let sheet = self.x5g_sheet()?;
            let cell = sheet.data.cells.get(&a1(sheet.active.0, sheet.active.1));
            (sheet.object_id.clone(), a1_range(sheet.selection), patch_of(cell))
        };
        let edit = match id {
            "workbook.cell_style_apply" => OfficeEdit::ApplyCellStyle { range, name },
            "workbook.cell_style_new" => OfficeEdit::AddCellStyle { name, patch },
            "workbook.cell_style_modify" => OfficeEdit::EditCellStyle { name, patch },
            _ => OfficeEdit::DeleteCellStyle { name },
        };
        self.x5g_send_needed(&object_id, vec![edit])
    }

    /// Opens the 스타일 dialog: a new style from the active cell (`original` None) or a change of the style named `original`.
    pub(in crate::app) fn cell_style_dialog_open(&mut self, original: Option<&str>) -> Result<(), String> {
        let dialog = {
            let sheet = self.x5g_sheet()?;
            match original {
                Some(name) => {
                    let style = sheet.data.cell_styles.iter().find(|style| style.name == name).ok_or_else(|| "셀 스타일을 찾을 수 없습니다".to_owned())?;
                    Dialog::of_style(style)
                }
                None => Dialog::new_from_cell(sheet.data.cells.get(&a1(sheet.active.0, sheet.active.1))),
            }
        };
        self.x5g_grid_mut()?.x5g.style_dialog = Some(dialog);
        Ok(())
    }

    /// 복제: adds a copy of the style named `name` as "name 2" (or the next free number), with the same formats and 스타일 포함.
    pub(in crate::app) fn cell_style_duplicate(&mut self, name: &str) -> Result<(), String> {
        let (object_id, copy, patch) = {
            let sheet = self.x5g_sheet()?;
            let style = sheet.data.cell_styles.iter().find(|style| style.name == name).ok_or_else(|| "셀 스타일을 찾을 수 없습니다".to_owned())?;
            let taken = |candidate: &str| sheet.data.cell_styles.iter().any(|style| style.name == candidate);
            let copy = (2..).map(|n| format!("{name} {n}")).find(|candidate| !taken(candidate)).unwrap_or_default();
            (sheet.object_id.clone(), copy, Format::of_style(style).to_patch(style.includes))
        };
        self.x5g_send_needed(&object_id, vec![OfficeEdit::AddCellStyle { name: copy, patch }])
    }

    /// 셀 스타일 대화상자 (MCP and ribbon): opens the 스타일 dialog for the style `name`, or for a new style when no name is given.
    pub(in crate::app) fn cell_style_dialog_command(&mut self, args: &Value) -> Result<(), String> {
        let name = args.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty());
        self.cell_style_dialog_open(name)
    }

    /// 셀 스타일 복제 for the style named in `args`.
    pub(in crate::app) fn cell_style_duplicate_command(&mut self, args: &Value) -> Result<(), String> {
        let name = args.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).ok_or("셀 스타일 이름이 필요합니다")?;
        self.cell_style_duplicate(name)
    }

    /// The 스타일 dialog's 확인: adds the new style, or changes the style being edited (renamed first when its name changed).
    fn cell_style_dialog_send(&mut self, dialog: &Dialog) -> Result<(), String> {
        let name = dialog.name.trim().to_owned();
        if name.is_empty() {
            return Err("스타일 이름을 입력하세요".into());
        }
        let font_size = dialog.format.font_size.trim();
        if dialog.includes.font && !font_size.is_empty() && font_size.parse::<f64>().map_or(true, |size| size <= 0.0) {
            return Err("글꼴 크기는 0보다 큰 숫자여야 합니다".into());
        }
        let (object_id, taken) = {
            let sheet = self.x5g_sheet()?;
            let taken = sheet.data.cell_styles.iter().any(|style| style.name == name && Some(&style.name) != dialog.original.as_ref());
            (sheet.object_id.clone(), taken)
        };
        if taken {
            return Err("같은 이름의 셀 스타일이 있습니다".into());
        }
        let patch = dialog.format.to_patch(dialog.includes);
        let edits = match &dialog.original {
            None => vec![OfficeEdit::AddCellStyle { name, patch }],
            Some(original) if *original == name => vec![OfficeEdit::EditCellStyle { name, patch }],
            Some(original) => vec![OfficeEdit::RenameCellStyle { name: original.clone(), new_name: name.clone() }, OfficeEdit::EditCellStyle { name, patch }],
        };
        self.x5g_send_needed(&object_id, edits)
    }

    /// Draws the 스타일 dialog while it is open, with the 서식… window over it. 확인 sends the edit and closes the dialog;
    /// a refusal stays on it.
    pub(in crate::app) fn draw_style_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.x5g_grid().ok().and_then(|grid| grid.x5g.style_dialog.clone()) else { return };
        let mut open = true;
        let mut outcome: Option<bool> = None;
        egui::Window::new(crate::i18n::tr("스타일").as_ref()).collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("스타일 이름(N):").as_ref());
                ui.text_edit_singleline(&mut dialog.name);
            });
            ui.label(crate::i18n::tr("서식 스타일 포함").as_ref());
            ui.horizontal_wrapped(|ui| {
                let flags = [
                    ("표시 형식", &mut dialog.includes.number),
                    ("맞춤", &mut dialog.includes.alignment),
                    ("글꼴", &mut dialog.includes.font),
                    (if crate::i18n::language() == crate::i18n::Language::English { "Border" } else { "테두리" }, &mut dialog.includes.border),
                    ("채우기", &mut dialog.includes.fill),
                    ("보호", &mut dialog.includes.protection),
                ];
                for (label, flag) in flags {
                    ui.checkbox(flag, crate::i18n::tr(label).as_ref());
                }
            });
            ui.horizontal(|ui| {
                if ui.button(crate::i18n::tr("서식…").as_ref()).clicked() {
                    dialog.format_open = true;
                }
                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error.as_str());
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(crate::i18n::tr("확인").as_ref()).clicked() {
                    outcome = Some(true);
                }
                if ui.button(crate::i18n::tr("취소").as_ref()).clicked() {
                    outcome = Some(false);
                }
            });
        });
        if dialog.format_open {
            let mut format_open = true;
            egui::Window::new(crate::i18n::tr("셀 서식").as_ref()).collapsible(false).open(&mut format_open).show(ctx, |ui| draw_format_fields(ui, &mut dialog.format));
            dialog.format_open = format_open;
        }
        let keep = match outcome {
            Some(true) => match self.cell_style_dialog_send(&dialog) {
                Ok(()) => None,
                Err(error) => {
                    dialog.error = Some(error);
                    Some(dialog)
                }
            },
            Some(false) => None,
            None if !open => None,
            None => Some(dialog),
        };
        if let Ok(grid) = self.x5g_grid_mut() {
            grid.x5g.style_dialog = keep;
        }
    }
}
