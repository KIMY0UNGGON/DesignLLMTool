//! Pivot tables of a workbook (X5-F): 피벗 테이블 만들기 (a window on the selection), 피벗 테이블 필드 (the field editor of the table under
//! the active cell) and the refresh, source and delete commands. Each command sends one `EditOfficeObject`; the engine computes the body,
//! so the windows only edit the `WorkbookPivotSpec` the table stores.
pub use designllm_workbook_ui::pivot::*;

use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::{OfficeEdit, WorkbookPivotItems, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotTable};
use eframe::egui::{self, Id};
use serde_json::{json, Value};

impl DesktopApp {
    /// The active sheet, the active cell and the selection of the active grid.
    fn pivot_grid_selection(&self) -> Result<(usize, (u32, u32), ((u32, u32), (u32, u32))), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        Ok((grid.sheet, (grid.row, grid.col), grid.selection_bounds()))
    }

    /// The pivot commands. The two windows open without a change; the other commands send one `EditOfficeObject` each.
    pub(in crate::app) fn workbook_pivot_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        match id {
            "workbook.pivot_new" => {
                let (_, _, ((top, left), (bottom, right))) = self.pivot_grid_selection()?;
                let source = area_text(top, left, bottom, right);
                let dialog = PivotDialog::Create {
                    destination: new_destination(true, &source),
                    source,
                    name: String::new(),
                    spec: WorkbookPivotSpec::default(),
                    error: None,
                    new_sheet: true,
                };
                return self.open_pivot_dialog(dialog);
            }
            "workbook.pivot_fields" => {
                let (sheet, (row, col), _) = self.pivot_grid_selection()?;
                let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?.id.clone();
                let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active).ok_or("작업물을 아직 읽는 중입니다")?.body else {
                    return Err("통합 문서가 아닙니다".into());
                };
                let table = sheets.get(sheet).and_then(|ws| pivot_table_at(&ws.pivot_tables, (row, col))).cloned().ok_or("피벗 테이블 안의 셀을 선택해 주세요")?;
                let spec = table.spec.clone();
                return self.open_pivot_dialog(PivotDialog::Fields { table, spec, error: None });
            }
            _ => {}
        }
        let (sheet, _, ((top, left), (bottom, right))) = self.pivot_grid_selection()?;
        let edit = match id {
            "workbook.pivot_create" => {
                let source = match args.get("source") {
                    None | Some(Value::Null) => WorkbookPivotSource { sheet: sheet as u32, range: area_text(top, left, bottom, right) },
                    Some(_) => source_arg(args)?,
                };
                let new_sheet = args.get("new_sheet").and_then(Value::as_bool).unwrap_or(false);
                let cell = optional_name(args, "cell").unwrap_or_else(|| if new_sheet { NEW_SHEET_CELL.to_owned() } else { default_destination(top, right) });
                OfficeEdit::PivotCreate { source, cell, name: optional_name(args, "name"), spec: spec_arg(args)?, new_sheet }
            }
            "workbook.pivot_refresh" => OfficeEdit::PivotRefresh { name: optional_name(args, "name") },
            "workbook.pivot_refresh_all" => OfficeEdit::PivotRefresh { name: None },
            "workbook.pivot_set_spec" => OfficeEdit::PivotSetSpec { name: name_arg(args)?, spec: spec_arg(args)? },
            "workbook.pivot_set_source" => OfficeEdit::PivotSetSource { name: name_arg(args)?, source: source_arg(args)? },
            "workbook.pivot_delete" => OfficeEdit::PivotDelete { name: name_arg(args)? },
            _ => return Err(format!("알 수 없는 피벗 테이블 명령입니다: {id}")),
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id: (sheet + 1).to_string(), edit }])
    }

    pub(in crate::app) fn open_pivot_dialog(&mut self, dialog: PivotDialog) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
        grid.pivot_dialog = Some(dialog);
        Ok(())
    }

    /// Opens 피벗 테이블 원본 for `table` with the range it reads now, on the worksheet it names (the active sheet when that is gone).
    pub(in crate::app) fn open_pivot_source_dialog(&mut self, table: &WorkbookPivotTable) -> Result<(), String> {
        let (active_sheet, _, _) = self.pivot_grid_selection()?;
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active).ok_or("작업물을 아직 읽는 중입니다")?.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let sheet = sheets.iter().position(|ws| ws.name == table.source_sheet).unwrap_or(active_sheet);
        self.open_pivot_dialog(PivotDialog::Source { name: table.name.clone(), sheet: sheet as u32, range: table.source_range.clone(), error: None })
    }

    /// Draws the pivot window of the active workbook and sends what it asks for.
    pub(in crate::app) fn draw_pivot_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        let Some(ArtifactBody::Workbook(sheets)) = self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&active) else { return };
        let Some(mut dialog) = grid.pivot_dialog.take() else { return };
        let sheet = grid.sheet;
        let headers: Vec<String> = match &dialog {
            PivotDialog::Create { source, .. } => sheets.get(sheet).map(|ws| headers_of(ws, source)).unwrap_or_default(),
            PivotDialog::Fields { table, .. } => table.fields.clone(),
            PivotDialog::Source { .. } => Vec::new(),
        };
        let items: Vec<WorkbookPivotItems> = match &dialog {
            PivotDialog::Fields { table, .. } => table.items.clone(),
            PivotDialog::Create { .. } | PivotDialog::Source { .. } => Vec::new(),
        };
        let mut open = true;
        let mut action: Option<(&'static str, Value)> = None;
        // A source change closes its window once sent; the other windows stay open for the next step.
        let mut close = false;
        match &mut dialog {
            PivotDialog::Create { source, destination, name, spec, error, new_sheet } => {
                egui::Window::new(crate::i18n::tr("피벗 테이블 만들기").as_ref())
                    .id(Id::new("workbook-pivot-create"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_width(560.0)
                    .show(ctx, |ui| {
                        let mut sheet_choice = *new_sheet;
                        egui::Grid::new("workbook-pivot-create-form").min_col_width(90.0).show(ui, |ui| {
                            ui.label(crate::i18n::tr("원본").as_ref());
                            ui.add(egui::TextEdit::singleline(source).desired_width(200.0));
                            ui.end_row();
                            ui.label("");
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut sheet_choice, true, crate::i18n::tr("새 워크시트").as_ref());
                                ui.radio_value(&mut sheet_choice, false, crate::i18n::tr("기존 워크시트").as_ref());
                            });
                            ui.end_row();
                            ui.label(crate::i18n::tr("위치").as_ref());
                            ui.add(egui::TextEdit::singleline(destination).desired_width(200.0));
                            ui.end_row();
                            ui.label(crate::i18n::tr("이름").as_ref());
                            ui.add(egui::TextEdit::singleline(name).hint_text("PivotTable1").desired_width(200.0));
                            ui.end_row();
                        });
                        if sheet_choice != *new_sheet {
                            *new_sheet = sheet_choice;
                            *destination = new_destination(sheet_choice, source);
                        }
                        ui.separator();
                        draw_spec(ui, spec, &headers, &items);
                        if let Some(message) = error.as_deref() {
                            ui.colored_label(egui::Color32::from_rgb(190, 40, 40), message);
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("만들기").as_ref()).clicked() {
                                if range_bounds(source).is_none() {
                                    *error = Some("원본 범위를 읽을 수 없습니다".into());
                                } else if range_bounds(destination).is_none_or(|((t, l), (b, r))| t != b || l != r) {
                                    *error = Some("위치는 셀 하나(예: E3)로 적어 주세요".into());
                                } else if headers.is_empty() {
                                    *error = Some("원본 범위의 첫 행에 필드 이름이 있어야 합니다".into());
                                } else {
                                    action = Some((
                                        "workbook.pivot_create",
                                        json!({
                                            "source": { "sheet": sheet, "range": source },
                                            "new_sheet": *new_sheet,
                                            "cell": destination,
                                            "name": if name.trim().is_empty() { Value::Null } else { Value::String(name.trim().to_owned()) },
                                            "spec": spec.clone(),
                                        }),
                                    ));
                                }
                            }
                            if ui.button(crate::i18n::tr("취소").as_ref()).clicked() {
                                action = Some(("", Value::Null));
                            }
                        });
                    });
            }
            PivotDialog::Fields { table, spec, error } => {
                egui::Window::new(crate::i18n::tr("피벗 테이블 필드").as_ref())
                    .id(Id::new("workbook-pivot-fields"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_width(600.0)
                    .show(ctx, |ui| {
                        ui.label(format!("{}: {}", crate::i18n::tr("피벗 테이블").as_ref(), table.name));
                        draw_spec(ui, spec, &headers, &items);
                        if let Some(message) = error.as_deref() {
                            ui.colored_label(egui::Color32::from_rgb(190, 40, 40), message);
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("적용").as_ref()).clicked() {
                                action = Some(("workbook.pivot_set_spec", json!({ "name": table.name, "spec": spec.clone() })));
                            }
                            if ui.button(crate::i18n::tr("새로 고침").as_ref()).clicked() {
                                action = Some(("workbook.pivot_refresh", json!({ "name": table.name })));
                            }
                            if ui.button(crate::i18n::tr("닫기").as_ref()).clicked() {
                                action = Some(("", Value::Null));
                            }
                        });
                    });
            }
            PivotDialog::Source { name, sheet, range, error } => {
                egui::Window::new(crate::i18n::tr("피벗 테이블 원본").as_ref())
                    .id(Id::new("workbook-pivot-source"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_width(420.0)
                    .show(ctx, |ui| {
                        ui.label(format!("{}: {}", crate::i18n::tr("피벗 테이블").as_ref(), name));
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr("원본").as_ref());
                            ui.add(egui::TextEdit::singleline(range).desired_width(200.0));
                        });
                        if let Some(message) = error.as_deref() {
                            ui.colored_label(egui::Color32::from_rgb(190, 40, 40), message);
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("확인").as_ref()).clicked() {
                                if range_bounds(range).is_none() {
                                    *error = Some("원본 범위를 읽을 수 없습니다".into());
                                } else {
                                    action = Some(("workbook.pivot_set_source", json!({ "name": name.as_str(), "source": { "sheet": *sheet, "range": range.as_str() } })));
                                    close = true;
                                }
                            }
                            if ui.button(crate::i18n::tr("취소").as_ref()).clicked() {
                                action = Some(("", Value::Null));
                            }
                        });
                    });
            }
        }
        let closed = !open || close || matches!(action, Some(("", _)));
        if let Some(grid) = self.workbook_grids.get_mut(&active) {
            if !closed {
                grid.pivot_dialog = Some(dialog);
            }
        }
        if let Some((command, args)) = action {
            if !command.is_empty() {
                self.invoke_ui(command, args);
            }
        }
    }
}
