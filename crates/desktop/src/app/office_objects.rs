use super::*;
#[cfg(test)]
mod tests;
use crate::{theme, widgets};
use designllm_contracts::{FlowBlock, FlowDocument, OfficeCell, OfficeEdit, OfficeObject, OfficeObjectBody};

pub(super) fn label(kind: ArtifactKind) -> Option<&'static str> {
    match kind {
        ArtifactKind::Slides => Some("차트·표 편집"),
        ArtifactKind::Hwp | ArtifactKind::Hwpx => Some("표 편집"),
        ArtifactKind::Xlsm => Some("매크로"),
        _ => None,
    }
}
/// The tables of an HWPX document, those in table cells included, as the window lists them. The HWPX engine edits a table by its
/// id in the model and has no `office_objects` listing, so the list is made from the model the window holds.
fn hwpx_tables(document: &FlowDocument) -> Vec<OfficeObject> {
    fn walk(blocks: &[FlowBlock], found: &mut Vec<OfficeObject>) {
        for block in blocks {
            let FlowBlock::Table(table) = block else { continue };
            let text = |at: &super::docx_table::GridCell| {
                let lines = table.rows[at.row as usize][at.index].blocks.iter().filter_map(|block| match block {
                    FlowBlock::Paragraph(paragraph) => Some(super::doc_tree::paragraph_text(paragraph)),
                    _ => None,
                });
                lines.collect::<Vec<_>>().join("\n")
            };
            let cells = super::docx_table::grid(table)
                .iter()
                .map(|at| OfficeCell { row: at.row, column: at.column, row_span: at.row_span, column_span: at.column_span, text: text(at) })
                .collect();
            let (rows, columns) = (table.rows.len() as u32, table.column_widths.len() as u32);
            found.push(OfficeObject {
                id: table.id.clone(),
                name: format!("표 {} · {rows} × {columns}", found.len() + 1),
                page: None,
                body: OfficeObjectBody::Table { rows, columns, cells, merge: true },
            });
            table.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, found));
        }
    }
    let mut found = Vec::new();
    document.sections.iter().for_each(|section| walk(&section.blocks, &mut found));
    found
}

#[derive(Default)]
pub(super) struct Editor {
    target: Option<String>,
    initial_page: usize,
    id: String,
    revision: u64,
    objects: Vec<OfficeObject>,
    object: usize,
    entry: usize,
    original: String,
    draft: String,
    height: u32,
    width: u32,
    ticket: Option<u64>,
    /// HWPX: the list is read from the model once the window holds `revision`.
    waiting: bool,
    message: String,
}
impl Editor {
    fn busy(&self) -> bool {
        self.ticket.is_some() || self.waiting
    }
    fn set_objects(&mut self, objects: Vec<OfficeObject>) {
        let selected = self.target.take().or_else(|| self.objects.get(self.object).map(|o| o.id.clone()));
        self.objects = objects;
        let i = selected
            .as_ref()
            .and_then(|s| self.objects.iter().position(|o| &o.id == s))
            .or_else(|| self.objects.iter().position(|o| o.page == Some(self.initial_page)))
            .unwrap_or(0);
        let count = self.objects.get(i).map_or(0, |o| match &o.body {
            OfficeObjectBody::Table { cells, .. } => cells.len(),
            OfficeObjectBody::Chart { fields } => fields.len(),
            OfficeObjectBody::MacroModule { procedures } => procedures.len(),
        });
        self.select(i, self.entry.min(count.saturating_sub(1)));
    }
    fn select(&mut self, object: usize, entry: usize) {
        self.object = object;
        self.entry = entry;
        self.height = 1;
        self.width = 1;
        self.original = self
            .objects
            .get(object)
            .and_then(|o| match &o.body {
                OfficeObjectBody::Table { cells, .. } => cells.get(entry).map(|c| &c.text),
                OfficeObjectBody::Chart { fields } => fields.get(entry).map(|c| &c.value),
                OfficeObjectBody::MacroModule { procedures } => procedures.get(entry),
            })
            .cloned()
            .unwrap_or_default();
        self.draft.clone_from(&self.original);
    }
}
impl DesktopApp {
    pub(super) fn open_office_editor(&mut self) {
        self.open_office_object(None);
    }
    pub(super) fn open_office_object(&mut self, target: Option<String>) {
        let Some((id, revision)) = self.active.as_ref().map(|a| (a.id.clone(), a.revision)) else { return };
        if self.office_editor.as_ref().is_some_and(|e| {
            e.id == id && (e.busy() || e.draft != e.original || (target.is_none() && e.message.is_empty()))
        }) {
            return;
        }
        self.office_editor = Some(Editor {
            target,
            initial_page: self.view_ref().page_index as usize,
            id: id.clone(),
            revision,
            ..Default::default()
        });
        self.refresh_office_editor(&id, revision, &Value::Null);
    }
    pub(super) fn refresh_office_editor(&mut self, id: &str, revision: u64, diagnostics: &Value) {
        if !self.office_editor.as_ref().is_some_and(|e| e.id == id) {
            return;
        }
        let hwpx = self.active.as_ref().is_some_and(|a| a.id == id && a.kind == ArtifactKind::Hwpx);
        let ticket = if hwpx {
            None
        } else {
            self.call(
                "artifact.inspect",
                json!({"artifact_id":id,"revision":revision,"office_objects":true}),
                PendingAction::OfficeObjects { artifact_id: id.into(), revision },
            )
        };
        if let Some(e) = &mut self.office_editor {
            e.revision = revision;
            e.ticket = ticket;
            e.waiting = hwpx;
            e.message = diagnostics
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| d["code"] == "VBA_MESSAGE")
                .filter_map(|d| d["message"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    pub(super) fn office_objects_read(&mut self, id: &str, revision: u64, value: Value) {
        let Some(e) = &mut self.office_editor else { return };
        if e.id != id || e.revision != revision {
            return;
        }
        e.ticket = None;
        match serde_json::from_value::<Vec<OfficeObject>>(value["objects"].clone()) {
            Ok(objects) => e.set_objects(objects),
            Err(_) => e.message = "원본 개체를 읽지 못했습니다".into(),
        }
    }
    /// Lists the HWPX document's tables when the window holds the revision the editor waits for, or a later one.
    fn read_hwpx_tables(&mut self) {
        let Some(e) = self.office_editor.as_mut().filter(|e| e.waiting) else { return };
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == e.id && a.revision >= e.revision) else { return };
        let ArtifactBody::Flow(document) = &artifact.body else { return };
        e.waiting = false;
        e.revision = artifact.revision;
        e.set_objects(hwpx_tables(document));
    }
    pub(super) fn office_edit_failed(&mut self, ticket: u64, message: &str) {
        if let Some(e) = self.office_editor.as_mut().filter(|e| e.ticket == Some(ticket)) {
            e.ticket = None;
            e.message = message.into();
        }
    }

    pub(super) fn draw_office_editor(&mut self, ctx: &Context) {
        let Some(kind) = self.active.as_ref().map(|a| a.kind) else { return };
        self.read_hwpx_tables();
        let Some(e) = self.office_editor.as_mut() else { return };
        let mut open = true;
        let mut edit = None;
        let mut refresh = false;
        let mut choice = None;
        let active_revision = self.active.as_ref().map(|a| a.revision);
        let stale = active_revision != Some(e.revision);
        let enabled = !stale
            && !e.busy()
            && self.inline_text_edit.is_none()
            && !self.workbook_grids.get(&e.id).is_some_and(|g| g.has_edits());
        let sheet = self.workbook_grids.get(&e.id).map_or(0, |g| g.sheet as u32);
        let palette = theme::palette(ctx);
        egui::Window::new(crate::i18n::tr(label(kind).unwrap_or("표 편집")))
            .id(Id::new("native-office-editor"))
            .open(&mut open)
            .default_width(570.0)
            .resizable(true)
            .show(ctx, |ui| {
                if !e.message.is_empty() {
                    ui.label(&e.message);
                }
                if stale && !e.busy() && widgets::labeled_button(ui, &palette, Some("refresh"), "다시 읽기", false).clicked() {
                    refresh = true;
                }
                let Some(object) = e.objects.get(e.object) else {
                    if e.busy() {
                        ui.spinner();
                    } else {
                        ui.label(crate::i18n::tr("편집할 원본 개체가 없습니다"));
                    }
                    return;
                };
                let name =
                    |o: &OfficeObject| o.page.map_or_else(|| o.name.clone(), |p| format!("{} · {}", p + 1, o.name));
                let objects = egui::ComboBox::from_id_salt("native-office-objects")
                    .selected_text(name(object))
                    .width(ui.available_width().min(420.0))
                    .show_ui(ui, |ui| {
                        for (i, o) in e.objects.iter().enumerate() {
                            if ui.selectable_label(i == e.object, name(o)).clicked() && i != e.object {
                                choice = Some((i, 0));
                            }
                        }
                    });
                widgets::accessible_name(&objects.response, &crate::i18n::tr("개체"));
                ui.add_space(4.);
                match &object.body {
                    OfficeObjectBody::Table { rows, columns, cells, merge } => {
                        egui::ScrollArea::both().id_salt("native-table").max_height(220.0).show(ui, |ui| {
                            let mut at = 0;
                            for row in 0..*rows {
                                ui.horizontal(|ui| {
                                    ui.weak(format!("{}", row + 1));
                                    while let Some(cell) = cells.get(at).filter(|v| v.row == row) {
                                        let text = if cell.text.is_empty() {
                                            format!("({},{})", cell.row + 1, cell.column + 1)
                                        } else {
                                            cell.text.lines().next().unwrap_or("").chars().take(18).collect()
                                        };
                                        if ui
                                            .add_sized([82., 24.], egui::Button::selectable(at == e.entry, text))
                                            .on_hover_text(&cell.text)
                                            .clicked()
                                            && at != e.entry
                                        {
                                            choice = Some((e.object, at));
                                        }
                                        at += 1;
                                    }
                                });
                            }
                        });
                        if let Some(cell) = cells.get(e.entry) {
                            let address = format!("{}{} · {}{}", crate::i18n::tr("행 "), cell.row + 1, crate::i18n::tr("열 "), cell.column + 1);
                            ui.label(&address);
                            let field = ui.add(
                                egui::TextEdit::multiline(&mut e.draft).desired_width(f32::INFINITY).desired_rows(2),
                            );
                            widgets::accessible_name(&field, &address);
                            let apply = ui.add_enabled_ui(enabled && e.draft != e.original, |ui| {
                                widgets::labeled_button(ui, &palette, None, "적용", true)
                            }).inner;
                            widgets::disabled_reason(&apply, &crate::i18n::tr(if enabled { "변경 사항이 없습니다" } else { "현재 사용할 수 없습니다" }));
                            if apply.clicked() {
                                edit = Some(OfficeEdit::TableText {
                                    row: cell.row,
                                    column: cell.column,
                                    text: e.draft.clone(),
                                });
                            }
                            if *merge {
                                ui.horizontal(|ui| {
                                    let rows = ui.add(
                                        egui::DragValue::new(&mut e.height)
                                            .range(1..=rows.saturating_sub(cell.row).max(1))
                                            .prefix(crate::i18n::tr("행 ")),
                                    );
                                    widgets::accessible_name(&rows, &crate::i18n::tr("행 개수"));
                                    let columns = ui.add(
                                        egui::DragValue::new(&mut e.width)
                                            .range(1..=columns.saturating_sub(cell.column).max(1))
                                            .prefix(crate::i18n::tr("열 ")),
                                    );
                                    widgets::accessible_name(&columns, &crate::i18n::tr("열 개수"));
                                    let clean = enabled && e.draft == e.original;
                                    let merge = ui.add_enabled_ui(clean && (e.width > 1 || e.height > 1), |ui| {
                                        widgets::labeled_button(ui, &palette, None, "셀 병합", false)
                                    }).inner;
                                    widgets::disabled_reason(&merge, &crate::i18n::tr(if clean { "병합할 칸을 두 개 이상 고르세요" } else { "현재 사용할 수 없습니다" }));
                                    if merge.clicked() {
                                        edit = Some(OfficeEdit::Merge {
                                            row: cell.row,
                                            column: cell.column,
                                            row_span: e.height,
                                            column_span: e.width,
                                        });
                                    }
                                    let split = ui.add_enabled_ui(clean && (cell.row_span > 1 || cell.column_span > 1), |ui| {
                                        widgets::labeled_button(ui, &palette, None, "병합 해제", false)
                                    }).inner;
                                    widgets::disabled_reason(&split, &crate::i18n::tr(if clean { "병합된 셀에 커서를 놓으세요" } else { "현재 사용할 수 없습니다" }));
                                    if split.clicked() {
                                        edit = Some(OfficeEdit::Split { row: cell.row, column: cell.column, into: None });
                                    }
                                });
                            }
                        }
                    }
                    OfficeObjectBody::Chart { fields } => {
                        egui::ScrollArea::vertical().id_salt("native-chart").max_height(240.).show_rows(
                            ui,
                            24.,
                            fields.len(),
                            |ui, range| {
                                for i in range {
                                    let f = &fields[i];
                                    let field = match f.field.as_str() {
                                        "title" => "차트 제목",
                                        "name" => "계열 이름",
                                        "category" => "범주",
                                        "value" => "값",
                                        "size" => "크기",
                                        other => other,
                                    };
                                    if ui
                                        .selectable_label(
                                            i == e.entry,
                                            format!(
                                                "{} · {} {}     {}",
                                                f.series + 1,
                                                crate::i18n::tr(field),
                                                f.index + 1,
                                                f.value
                                            ),
                                        )
                                        .clicked()
                                        && i != e.entry
                                    {
                                        choice = Some((e.object, i));
                                    }
                                }
                            },
                        );
                        if let Some(f) = fields.get(e.entry) {
                            ui.text_edit_singleline(&mut e.draft);
                            if ui
                                .add_enabled_ui(enabled && e.draft != e.original, |ui| {
                                    widgets::labeled_button(ui, &palette, None, "적용", true)
                                })
                                .inner
                                .clicked()
                            {
                                edit = Some(OfficeEdit::ChartValue {
                                    series: f.series,
                                    field: f.field.clone(),
                                    index: f.index,
                                    value: e.draft.clone(),
                                });
                            }
                        }
                    }
                    OfficeObjectBody::MacroModule { procedures } => {
                        for (i, p) in procedures.iter().enumerate() {
                            if ui.selectable_label(i == e.entry, p).clicked() {
                                choice = Some((e.object, i));
                            }
                        }
                        if let Some(proc) = procedures.get(e.entry) {
                            if ui
                                .add_enabled_ui(enabled, |ui| {
                                    widgets::labeled_button(ui, &palette, None, "매크로 실행", true)
                                })
                                .inner
                                .clicked()
                            {
                                edit = Some(OfficeEdit::RunMacro { procedure: proc.clone(), sheet });
                            }
                        }
                    }
                }
            });
        if !open {
            self.office_editor = None;
            return;
        }
        if let Some((o, k)) = choice {
            if !e.busy() {
                e.select(o, k);
            }
        }
        let id = e.id.clone();
        let rev = e.revision;
        if refresh {
            if let Some(rev) = active_revision {
                self.refresh_office_editor(&id, rev, &Value::Null);
            }
            return;
        }
        if let Some(edit) = edit {
            let Some(obj) = e.objects.get(e.object) else { return };
            let op = Operation::EditOfficeObject { object_id: obj.id.clone(), edit };
            let intents = op.intents();
            let ticket = self.apply_changes(vec![op], intents, rev, PendingAction::OfficeEdit { artifact_id: id });
            if let Some(e) = &mut self.office_editor {
                e.ticket = ticket;
            }
        }
    }
}
