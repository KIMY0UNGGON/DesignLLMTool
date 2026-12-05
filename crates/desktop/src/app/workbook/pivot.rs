//! Pivot tables of a workbook (X5-F): 피벗 테이블 만들기 (a window on the selection), 피벗 테이블 필드 (the field editor of the table under
//! the active cell) and the refresh, source and delete commands. Each command sends one `EditOfficeObject`; the engine computes the body,
//! so the windows only edit the `WorkbookPivotSpec` the table stores.
use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::{
    OfficeEdit, WorkbookPivotFilter, WorkbookPivotFunction, WorkbookPivotItems, WorkbookPivotLayout, WorkbookPivotPage,
    WorkbookPivotShowAs, WorkbookPivotSort, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotTable, WorkbookPivotValue,
};
use eframe::egui::{self, Id};
use serde_json::{json, Value};

/// Where a field sits in the layout: 없음, 필터 (page), 열, 행 or 값.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Area {
    Off,
    Page,
    Column,
    Row,
    Value,
}

const AREAS: [Area; 5] = [Area::Off, Area::Page, Area::Column, Area::Row, Area::Value];

impl Area {
    fn label(self) -> &'static str {
        match self {
            Area::Off => "없음",
            Area::Page => "필터",
            Area::Column => "열",
            Area::Row => "행",
            Area::Value => "값",
        }
    }
}

const FUNCTIONS: [(WorkbookPivotFunction, &str); 11] = [
    (WorkbookPivotFunction::Sum, "합계"),
    (WorkbookPivotFunction::Count, "개수"),
    (WorkbookPivotFunction::Average, "평균"),
    (WorkbookPivotFunction::Max, "최대"),
    (WorkbookPivotFunction::Min, "최소"),
    (WorkbookPivotFunction::Product, "곱"),
    (WorkbookPivotFunction::CountNums, "숫자 개수"),
    (WorkbookPivotFunction::StdDev, "표준 편차"),
    (WorkbookPivotFunction::StdDevP, "표준 편차(모집단)"),
    (WorkbookPivotFunction::Var, "분산"),
    (WorkbookPivotFunction::VarP, "분산(모집단)"),
];

const SHOW_AS: [(WorkbookPivotShowAs, &str); 4] = [
    (WorkbookPivotShowAs::None, "기본 값"),
    (WorkbookPivotShowAs::PercentOfTotal, "총합계에 대한 비율"),
    (WorkbookPivotShowAs::PercentOfRow, "행 합계에 대한 비율"),
    (WorkbookPivotShowAs::PercentOfColumn, "열 합계에 대한 비율"),
];

const LAYOUTS: [(WorkbookPivotLayout, &str); 3] = [
    (WorkbookPivotLayout::Compact, "압축 형식으로 표시"),
    (WorkbookPivotLayout::Outline, "개요 형식으로 표시"),
    (WorkbookPivotLayout::Tabular, "테이블 형식으로 표시"),
];

fn label_of<T: Copy + PartialEq>(table: &[(T, &'static str)], value: T) -> &'static str {
    table.iter().find(|(v, _)| *v == value).map_or("", |(_, label)| label)
}

/// A pivot window: 피벗 테이블 만들기 (`Create`, the source and destination are typed) or 피벗 테이블 필드 of `table` (`Fields`).
/// `spec` is the layout being edited; `error` is the last refusal of the window.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum PivotDialog {
    Create { source: String, destination: String, name: String, spec: WorkbookPivotSpec, error: Option<String> },
    Fields { table: WorkbookPivotTable, spec: WorkbookPivotSpec, error: Option<String> },
}

/// The area of a field in a spec.
pub(in crate::app) fn area_of(spec: &WorkbookPivotSpec, field: &str) -> Area {
    if spec.rows.iter().any(|f| f == field) {
        Area::Row
    } else if spec.columns.iter().any(|f| f == field) {
        Area::Column
    } else if spec.pages.iter().any(|p| p.field == field) {
        Area::Page
    } else if spec.values.iter().any(|v| v.field == field) {
        Area::Value
    } else {
        Area::Off
    }
}

/// Moves a field to an area. Leaving the row or column area also drops the field's sort, subtotal and hidden items, as the layout
/// no longer shows them.
pub(in crate::app) fn set_area(spec: &mut WorkbookPivotSpec, field: &str, area: Area) {
    spec.rows.retain(|f| f != field);
    spec.columns.retain(|f| f != field);
    spec.pages.retain(|p| p.field != field);
    spec.values.retain(|v| v.field != field);
    if area != Area::Row {
        spec.sorts.retain(|s| s.field != field);
        spec.subtotals_off.retain(|f| f != field);
    }
    if !matches!(area, Area::Row | Area::Column) {
        spec.filters.retain(|f| f.field != field);
    }
    match area {
        Area::Off => {}
        Area::Row => spec.rows.push(field.to_owned()),
        Area::Column => spec.columns.push(field.to_owned()),
        Area::Page => spec.pages.push(WorkbookPivotPage { field: field.to_owned(), item: None }),
        Area::Value => spec.values.push(WorkbookPivotValue {
            field: field.to_owned(),
            function: WorkbookPivotFunction::Sum,
            name: None,
            number_format: None,
            show_as: WorkbookPivotShowAs::None,
        }),
    }
}

/// The hidden items of a field (its `filters` entry).
fn hidden_of(spec: &WorkbookPivotSpec, field: &str) -> Vec<String> {
    spec.filters.iter().find(|f| f.field == field).map(|f| f.hidden.clone()).unwrap_or_default()
}

fn set_hidden(spec: &mut WorkbookPivotSpec, field: &str, hidden: Vec<String>) {
    spec.filters.retain(|f| f.field != field);
    if !hidden.is_empty() {
        spec.filters.push(WorkbookPivotFilter { field: field.to_owned(), hidden });
    }
}

fn descending_of(spec: &WorkbookPivotSpec, field: &str) -> bool {
    spec.sorts.iter().any(|s| s.field == field && s.descending)
}

fn set_descending(spec: &mut WorkbookPivotSpec, field: &str, descending: bool) {
    spec.sorts.retain(|s| s.field != field);
    if descending {
        spec.sorts.push(WorkbookPivotSort { field: field.to_owned(), descending: true });
    }
}

fn subtotal_of(spec: &WorkbookPivotSpec, field: &str) -> bool {
    !spec.subtotals_off.iter().any(|f| f == field)
}

fn set_subtotal(spec: &mut WorkbookPivotSpec, field: &str, shown: bool) {
    spec.subtotals_off.retain(|f| f != field);
    if !shown {
        spec.subtotals_off.push(field.to_owned());
    }
}

/// The header texts of an A1 range on a sheet: the first row, read as the engine reads the source.
fn headers_of(sheet: &designllm_contracts::Worksheet, range: &str) -> Vec<String> {
    let Some(((top, left), (_, right))) = range_bounds(range) else { return Vec::new() };
    (left..=right)
        .map(|col| sheet.cells.get(&format!("{}{top}", super::column_name(col))).map(|c| c.input.trim().to_owned()).unwrap_or_default())
        .collect()
}

/// The arguments of a command that take a spec, or the empty spec when none is given.
fn spec_arg(args: &Value) -> Result<WorkbookPivotSpec, String> {
    match args.get("spec") {
        None | Some(Value::Null) => Ok(WorkbookPivotSpec::default()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| format!("피벗 테이블 설정을 읽을 수 없습니다: {e}")),
    }
}

fn source_arg(args: &Value) -> Result<WorkbookPivotSource, String> {
    serde_json::from_value(args.get("source").cloned().unwrap_or(Value::Null)).map_err(|e| format!("원본 범위를 읽을 수 없습니다: {e}"))
}

fn optional_name(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn name_arg(args: &Value) -> Result<String, String> {
    optional_name(args, "name").ok_or_else(|| "피벗 테이블 이름이 필요합니다".to_owned())
}

/// The destination cell of a new table when none is given: two columns right of the source, on its top row.
fn default_destination(top: u32, right: u32) -> String {
    format!("{}{top}", super::column_name((right + 2).min(16_384)))
}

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

/// The field list, the value settings, the row options, the page items, the hidden items and the layout of a spec.
fn draw_spec(ui: &mut egui::Ui, spec: &mut WorkbookPivotSpec, fields: &[String], items: &[WorkbookPivotItems]) {
    if fields.is_empty() {
        ui.label(crate::i18n::tr("원본 범위의 첫 행에 필드 이름이 없습니다").as_ref());
        return;
    }
    egui::Grid::new("workbook-pivot-fields-grid").striped(true).min_col_width(70.0).show(ui, |ui| {
        for header in ["필드", "영역", "집계", "값 표시", "이름", "표시 형식"] {
            ui.strong(crate::i18n::tr(header).as_ref());
        }
        ui.end_row();
        for field in fields {
            ui.label(field);
            let current = area_of(spec, field);
            let mut area = current;
            egui::ComboBox::from_id_salt(("workbook-pivot-area", field.as_str())).selected_text(crate::i18n::tr(area.label()).as_ref()).width(70.0).show_ui(ui, |ui| {
                for option in AREAS {
                    ui.selectable_value(&mut area, option, crate::i18n::tr(option.label()).as_ref());
                }
            });
            if area != current {
                set_area(spec, field, area);
            }
            if let Some(value) = spec.values.iter_mut().find(|v| v.field == *field) {
                let mut function = value.function;
                egui::ComboBox::from_id_salt(("workbook-pivot-function", field.as_str())).selected_text(crate::i18n::tr(label_of(&FUNCTIONS, function)).as_ref()).width(110.0).show_ui(ui, |ui| {
                    for (option, label) in FUNCTIONS {
                        ui.selectable_value(&mut function, option, crate::i18n::tr(label).as_ref());
                    }
                });
                value.function = function;
                let mut show_as = value.show_as;
                egui::ComboBox::from_id_salt(("workbook-pivot-show-as", field.as_str())).selected_text(crate::i18n::tr(label_of(&SHOW_AS, show_as)).as_ref()).width(130.0).show_ui(ui, |ui| {
                    for (option, label) in SHOW_AS {
                        ui.selectable_value(&mut show_as, option, crate::i18n::tr(label).as_ref());
                    }
                });
                value.show_as = show_as;
                let mut name = value.name.clone().unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut name).hint_text(crate::i18n::tr("기본값").as_ref()).desired_width(120.0)).changed() {
                    value.name = Some(name).filter(|n| !n.trim().is_empty());
                }
                let mut format = value.number_format.clone().unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut format).hint_text("#,##0").desired_width(90.0)).changed() {
                    value.number_format = Some(format).filter(|f| !f.trim().is_empty());
                }
            } else {
                ui.label("");
                ui.label("");
                ui.label("");
                ui.label("");
            }
            ui.end_row();
        }
    });
    let row_fields = spec.rows.clone();
    if !row_fields.is_empty() {
        ui.add_space(6.0);
        ui.strong(crate::i18n::tr("행 옵션").as_ref());
        for field in &row_fields {
            ui.horizontal(|ui| {
                ui.label(field);
                let mut subtotal = subtotal_of(spec, field);
                if ui.checkbox(&mut subtotal, crate::i18n::tr("부분합").as_ref()).changed() {
                    set_subtotal(spec, field, subtotal);
                }
                let mut descending = descending_of(spec, field);
                if ui.checkbox(&mut descending, crate::i18n::tr("내림차순").as_ref()).changed() {
                    set_descending(spec, field, descending);
                }
            });
        }
    }
    let page_fields = spec.pages.clone();
    if !page_fields.is_empty() {
        ui.add_space(6.0);
        ui.strong(crate::i18n::tr("필터 항목").as_ref());
        for page in &page_fields {
            let labels: Vec<String> = items.iter().find(|i| i.field == page.field).map(|i| i.items.clone()).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(&page.field);
                let mut selected = page.item.clone();
                let text = selected.clone().unwrap_or_else(|| crate::i18n::tr("(모두)").into_owned());
                egui::ComboBox::from_id_salt(("workbook-pivot-page", page.field.as_str())).selected_text(text).width(140.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, None, crate::i18n::tr("(모두)").as_ref());
                    for label in &labels {
                        ui.selectable_value(&mut selected, Some(label.clone()), label);
                    }
                });
                if let Some(entry) = spec.pages.iter_mut().find(|p| p.field == page.field) {
                    entry.item = selected;
                }
            });
        }
    }
    let axis_fields: Vec<String> = spec.rows.iter().chain(spec.columns.iter()).chain(page_fields.iter().map(|p| &p.field)).cloned().collect();
    for field in &axis_fields {
        let Some(item_list) = items.iter().find(|i| i.field == *field) else { continue };
        egui::CollapsingHeader::new(format!("{}: {field}", crate::i18n::tr("항목 표시").as_ref())).id_salt(("workbook-pivot-items", field.as_str())).default_open(false).show(ui, |ui| {
            for label in &item_list.items {
                let mut hidden = hidden_of(spec, field);
                let mut shown = !hidden.contains(label);
                if ui.checkbox(&mut shown, label).changed() {
                    if shown {
                        hidden.retain(|h| h != label);
                    } else if !hidden.contains(label) {
                        hidden.push(label.clone());
                    }
                    set_hidden(spec, field, hidden);
                }
            }
        });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("보고서 레이아웃").as_ref());
        egui::ComboBox::from_id_salt("workbook-pivot-layout").selected_text(crate::i18n::tr(label_of(&LAYOUTS, spec.layout)).as_ref()).width(170.0).show_ui(ui, |ui| {
            for (option, label) in LAYOUTS {
                ui.selectable_value(&mut spec.layout, option, crate::i18n::tr(label).as_ref());
            }
        });
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut spec.row_grand_totals, crate::i18n::tr("행 총합계").as_ref());
        ui.checkbox(&mut spec.column_grand_totals, crate::i18n::tr("열 총합계").as_ref());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_with(rows: &[&str], columns: &[&str]) -> WorkbookPivotSpec {
        WorkbookPivotSpec { rows: rows.iter().map(|s| s.to_string()).collect(), columns: columns.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn set_area_moves_a_field_and_area_of_reads_it_back() {
        let mut spec = spec_with(&["지역"], &[]);
        assert_eq!(area_of(&spec, "지역"), Area::Row);
        set_area(&mut spec, "지역", Area::Column);
        assert_eq!(area_of(&spec, "지역"), Area::Column);
        assert!(spec.rows.is_empty());
        set_area(&mut spec, "지역", Area::Value);
        assert_eq!(area_of(&spec, "지역"), Area::Value);
        assert_eq!(spec.values[0].function, WorkbookPivotFunction::Sum);
        set_area(&mut spec, "지역", Area::Off);
        assert_eq!(area_of(&spec, "지역"), Area::Off);
        assert!(spec.values.is_empty() && spec.columns.is_empty());
    }

    #[test]
    fn leaving_the_row_area_drops_its_sort_subtotal_and_hidden_items() {
        let mut spec = spec_with(&["지역"], &[]);
        set_descending(&mut spec, "지역", true);
        set_subtotal(&mut spec, "지역", false);
        set_hidden(&mut spec, "지역", vec!["부산".into()]);
        set_area(&mut spec, "지역", Area::Value);
        assert!(spec.sorts.is_empty() && spec.subtotals_off.is_empty() && spec.filters.is_empty());
    }

    #[test]
    fn hidden_items_and_sort_are_stored_per_field_and_replaced_not_duplicated() {
        let mut spec = spec_with(&["제품"], &[]);
        set_hidden(&mut spec, "제품", vec!["A".into()]);
        set_hidden(&mut spec, "제품", vec!["A".into(), "B".into()]);
        assert_eq!(spec.filters.len(), 1);
        assert_eq!(hidden_of(&spec, "제품"), vec!["A".to_string(), "B".to_string()]);
        set_descending(&mut spec, "제품", true);
        set_descending(&mut spec, "제품", true);
        assert_eq!(spec.sorts.len(), 1);
        assert!(descending_of(&spec, "제품"));
    }

    #[test]
    fn default_destination_is_two_columns_right_of_the_source_top_row() {
        assert_eq!(default_destination(3, 3), "E3");
        assert_eq!(default_destination(1, 26), "AB1");
    }

    #[test]
    fn spec_arg_reads_the_engine_json_and_defaults_when_absent() {
        let args = json!({ "spec": { "rows": ["지역"], "values": [{ "field": "매출", "function": "average", "name": null, "number_format": null, "show_as": "percent_of_total" }], "layout": "tabular" } });
        let spec = spec_arg(&args).unwrap();
        assert_eq!(spec.rows, vec!["지역".to_string()]);
        assert_eq!(spec.values[0].function, WorkbookPivotFunction::Average);
        assert_eq!(spec.values[0].show_as, WorkbookPivotShowAs::PercentOfTotal);
        assert_eq!(spec.layout, WorkbookPivotLayout::Tabular);
        assert!(spec.row_grand_totals && spec.column_grand_totals);
        assert_eq!(spec_arg(&json!({})).unwrap(), WorkbookPivotSpec::default());
    }
}
