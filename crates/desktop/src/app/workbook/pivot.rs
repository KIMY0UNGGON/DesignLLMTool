//! Pivot tables of a workbook (X5-F): 피벗 테이블 만들기 (a window on the selection), 피벗 테이블 필드 (the field editor of the table under
//! the active cell) and the refresh, source and delete commands. Each command sends one `EditOfficeObject`; the engine computes the body,
//! so the windows only edit the `WorkbookPivotSpec` the table stores.
pub use designllm_workbook_ui::pivot::*;

use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::{OfficeEdit, WorkbookPivotItems, WorkbookPivotSource, WorkbookPivotSpec};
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
                let dialog = PivotDialog::Create {
                    source: area_text(top, left, bottom, right),
                    destination: default_destination(top, right),
                    name: String::new(),
                    spec: WorkbookPivotSpec::default(),
                    error: None,
                };
                return self.open_pivot_dialog(dialog);
            }
            "workbook.pivot_fields" => {
                let (sheet, (row, col), _) = self.pivot_grid_selection()?;
                let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?.id.clone();
                let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active).ok_or("작업물을 아직 읽는 중입니다")?.body else {
                    return Err("통합 문서가 아닙니다".into());
                };
                let table = sheets
                    .get(sheet)
                    .and_then(|ws| {
                        ws.pivot_tables.iter().find(|t| {
                            range_bounds(&t.range).is_some_and(|((top, left), (bottom, right))| (top..=bottom).contains(&row) && (left..=right).contains(&col))
                        })
                    })
                    .cloned()
                    .ok_or("피벗 테이블 안의 셀을 선택해 주세요")?;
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
                let cell = optional_name(args, "cell").unwrap_or_else(|| default_destination(top, right));
                OfficeEdit::PivotCreate { source, cell, name: optional_name(args, "name"), spec: spec_arg(args)? }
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

    fn open_pivot_dialog(&mut self, dialog: PivotDialog) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
        grid.pivot_dialog = Some(dialog);
        Ok(())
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
        };
        let items: Vec<WorkbookPivotItems> = match &dialog {
            PivotDialog::Fields { table, .. } => table.items.clone(),
            PivotDialog::Create { .. } => Vec::new(),
        };
        let mut open = true;
        let mut action: Option<(&'static str, Value)> = None;
        match &mut dialog {
            PivotDialog::Create { source, destination, name, spec, error } => {
                egui::Window::new(crate::i18n::tr("피벗 테이블 만들기").as_ref())
                    .id(Id::new("workbook-pivot-create"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_width(560.0)
                    .show(ctx, |ui| {
                        egui::Grid::new("workbook-pivot-create-form").min_col_width(90.0).show(ui, |ui| {
                            ui.label(crate::i18n::tr("원본").as_ref());
                            ui.add(egui::TextEdit::singleline(source).desired_width(200.0));
                            ui.end_row();
                            ui.label(crate::i18n::tr("위치").as_ref());
                            ui.add(egui::TextEdit::singleline(destination).desired_width(200.0));
                            ui.end_row();
                            ui.label(crate::i18n::tr("이름").as_ref());
                            ui.add(egui::TextEdit::singleline(name).hint_text("PivotTable1").desired_width(200.0));
                            ui.end_row();
                        });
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
        }
        let closed = !open || matches!(action, Some(("", _)));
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
