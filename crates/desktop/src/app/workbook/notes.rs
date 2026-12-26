use super::*;
use eframe::egui::{self, Id};

#[derive(Clone, Default)]
struct NoteDialog {
    artifact: String,
    revision: u64,
    sheet: usize,
    cell: String,
    author: String,
    text: String,
    existing: bool,
    error: Option<String>,
}

impl DesktopApp {
    pub(in crate::app) fn open_note_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|active| active.kind.is_workbook()) else { return };
        let Some(grid) = self.workbook_grids.get(&active.id) else { return };
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision) else { return };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return };
        let Some(sheet) = sheets.get(grid.sheet) else { return };
        if grid.row == 0 || grid.col == 0 { return; }
        let cell = format!("{}{row}", column_name(grid.col), row = grid.row);
        let note = sheet.notes.get(&cell);
        let dialog = NoteDialog {
            artifact: active.id.clone(), revision: active.revision, sheet: grid.sheet, cell,
            author: note.map(|n| n.author.clone()).unwrap_or_default(),
            text: note.map(|n| n.text.clone()).unwrap_or_default(), existing: note.is_some(), error: None,
        };
        ctx.data_mut(|data| data.insert_temp(Id::new("workbook-note-dialog"), dialog));
    }

    pub(super) fn draw_note_dialog(&mut self, ctx: &egui::Context) {
        let id = Id::new("workbook-note-dialog");
        let Some(mut dialog) = ctx.data_mut(|data| data.remove_temp::<NoteDialog>(id)) else { return };
        let mut open = true;
        let mut close = false;
        let mut action = None;
        egui::Window::new(format!("{} · {}", crate::i18n::tr("메모"), dialog.cell)).id(id).open(&mut open).collapsible(false).show(ctx, |ui| {
            ui.label(crate::i18n::tr("작성자"));
            let author = ui.add_enabled(!dialog.existing, egui::TextEdit::singleline(&mut dialog.author));
            crate::ui_record::note(ui, "메모 작성자", &author);
            ui.label(crate::i18n::tr("메모"));
            let text = ui.add(egui::TextEdit::multiline(&mut dialog.text).desired_rows(6).desired_width(320.0));
            crate::ui_record::note(ui, "메모 내용", &text);
            if let Some(error) = &dialog.error { ui.label(crate::i18n::tr(error)); }
            ui.horizontal(|ui| {
                let save = ui.button(crate::i18n::tr("저장"));
                crate::ui_record::note(ui, "메모 저장", &save);
                if save.clicked() { action = Some(false); }
                if dialog.existing {
                    let delete = ui.button(crate::i18n::tr("삭제"));
                    crate::ui_record::note(ui, "메모 삭제", &delete);
                    if delete.clicked() { action = Some(true); }
                }
                let cancel = ui.button(crate::i18n::tr("닫기"));
                crate::ui_record::note(ui, "메모 닫기", &cancel);
                if cancel.clicked() { close = true; }
            });
        });
        if close { open = false; }
        if let Some(delete) = action {
            if !self.active.as_ref().is_some_and(|a| a.id == dialog.artifact && a.revision == dialog.revision) {
                dialog.error = Some("문서가 변경되었습니다. 메모를 다시 열어 주세요.".into());
            } else if !self.workbook_grids.get(&dialog.artifact).is_some_and(|grid| grid.sheet == dialog.sheet) {
                dialog.error = Some("시트가 변경되었습니다. 메모를 다시 열어 주세요.".into());
            } else if !delete && !dialog.existing && dialog.author.trim().is_empty() {
                dialog.error = Some("작성자를 입력해 주세요.".into());
            } else {
                let edit = if delete { OfficeEdit::DeleteCellNote { cell: dialog.cell.clone() } } else {
                    OfficeEdit::SetCellNote { cell: dialog.cell.clone(), author: dialog.author.clone(), text: dialog.text.clone() }
                };
                match self.change_needed(vec![Operation::EditOfficeObject { object_id: (dialog.sheet + 1).to_string(), edit }]) {
                    Ok(()) => open = false,
                    Err(error) => dialog.error = Some(error),
                }
            }
        }
        if open { ctx.data_mut(|data| data.insert_temp(id, dialog)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{Host, Window};
    use designllm_contracts::Intent;
    use std::collections::BTreeSet;

    #[test]
    fn note_dialog_loads_selected_cell_and_keeps_the_author() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Notes");
        let edit = OfficeEdit::SetCellNote { cell: "B2".into(), author: "Alice".into(), text: "hello".into() };
        host.apply(&id, vec![Operation::EditOfficeObject { object_id: "1".into(), edit }], BTreeSet::from([Intent::Content])).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().destination_for_test((2, 2), (2, 2));
        window.app.open_note_dialog(&window.ctx);
        let dialog = window.ctx.data(|data| data.get_temp::<NoteDialog>(Id::new("workbook-note-dialog"))).unwrap();
        assert_eq!((dialog.cell.as_str(), dialog.author.as_str(), dialog.text.as_str()), ("B2", "Alice", "hello"));
        assert!(dialog.existing);
        let mut dialog = dialog;
        dialog.text = "edited".into();
        window.ctx.data_mut(|data| data.insert_temp(Id::new("workbook-note-dialog"), dialog));
        window.draw(&mut host, 1.0);
        crate::ui_record::begin();
        window.frame(&mut host, 1.0, Vec::new());
        let controls = crate::ui_record::finish();
        let save = controls.iter().find(|control| control.label == "메모 저장").unwrap();
        assert!(save.visible && save.enabled, "{save:?}");
        let save = save.rect.center();
        let mark = window.calls.len();
        window.click(&mut host, 1.0, save, false);
        assert!(window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"), "{:?}", window.message());
        let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
        assert_eq!(sheets[0].notes["B2"].text, "edited", "{:?}", window.message());
    }

    #[test]
    fn note_dialog_does_not_save_after_switching_sheets() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Notes");
        let mut page = designllm_contracts::Page::new("second", designllm_contracts::Size::slide());
        page.name = Some("Second".into());
        host.apply(&id, vec![Operation::InsertPage { index: 1, page }], BTreeSet::from([Intent::Content])).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.open_note_dialog(&window.ctx);
        window.ctx.data_mut(|data| {
            let mut dialog = data.remove_temp::<NoteDialog>(Id::new("workbook-note-dialog")).unwrap();
            dialog.author = "A".into();
            dialog.text = "note".into();
            data.insert_temp(Id::new("workbook-note-dialog"), dialog);
        });
        window.draw(&mut host, 1.0);
        crate::ui_record::begin();
        window.frame(&mut host, 1.0, Vec::new());
        let save = crate::ui_record::finish().into_iter().find(|control| control.label == "메모 저장").unwrap().rect.center();
        window.app.workbook_grids.get_mut(&id).unwrap().sheet = 1;
        let mark = window.calls.len();
        window.click(&mut host, 1.0, save, false);
        assert!(!window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"));
    }
}
