use super::*;
use designllm_contracts::{WorkbookThread, WorkbookThreadChange};
use eframe::egui::{self, Id};

#[derive(Clone, Default)]
struct Dialog {
    artifact: String,
    revision: u64,
    sheet: usize,
    cell: String,
    thread: Option<WorkbookThread>,
    selected: Option<String>,
    author: String,
    text: String,
    error: Option<String>,
}

impl DesktopApp {
    pub(in crate::app) fn open_thread_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let Some(grid) = self.workbook_grids.get(&active.id) else { return };
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision) else { return };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return };
        let Some(sheet) = sheets.get(grid.sheet) else { return };
        if grid.row == 0 || grid.col == 0 { return; }
        let cell = format!("{}{row}", column_name(grid.col), row = grid.row);
        let dialog = Dialog { artifact: active.id.clone(), revision: active.revision, sheet: grid.sheet, thread: sheet.threads.get(&cell).cloned(), cell, ..Default::default() };
        ctx.data_mut(|data| data.insert_temp(Id::new("workbook-thread-dialog"), dialog));
    }

    pub(super) fn draw_thread_dialog(&mut self, ctx: &egui::Context) {
        let id = Id::new("workbook-thread-dialog");
        let Some(mut dialog) = ctx.data_mut(|data| data.remove_temp::<Dialog>(id)) else { return };
        let mut open = true;
        let mut close = false;
        let mut action = None;
        egui::Window::new(format!("{} · {}", crate::i18n::tr("댓글"), dialog.cell)).id(id).open(&mut open).collapsible(false).show(ctx, |ui| {
            if let Some(thread) = &dialog.thread {
                for message in &thread.messages {
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(dialog.selected.as_deref() == Some(&message.id), &message.author).clicked() {
                            dialog.selected = Some(message.id.clone());
                            dialog.text.clone_from(&message.text);
                        }
                        ui.label(&message.text);
                    });
                }
                let resolve = ui.button(crate::i18n::tr(if thread.resolved { "다시 열기" } else { "해결" }));
                crate::ui_record::note(ui, "댓글 해결 상태", &resolve);
                if resolve.clicked() { action = Some(WorkbookThreadChange::Resolve { resolved: !thread.resolved }); }
            }
            if dialog.selected.is_none() {
                ui.label(crate::i18n::tr("작성자"));
                let author = ui.text_edit_singleline(&mut dialog.author);
                crate::ui_record::note(ui, "댓글 작성자", &author);
            }
            let text = ui.add(egui::TextEdit::multiline(&mut dialog.text).desired_rows(4).desired_width(320.0));
            crate::ui_record::note(ui, "댓글 내용", &text);
            if let Some(error) = &dialog.error { ui.label(crate::i18n::tr(error)); }
            ui.horizontal(|ui| {
                if let Some(selected) = dialog.selected.clone() {
                    let edit = ui.button(crate::i18n::tr("수정"));
                    crate::ui_record::note(ui, "댓글 수정", &edit);
                    if edit.clicked() { action = Some(WorkbookThreadChange::Edit { id: selected.clone(), text: dialog.text.clone() }); }
                    let delete = ui.button(crate::i18n::tr("삭제"));
                    crate::ui_record::note(ui, "댓글 삭제", &delete);
                    if delete.clicked() { action = Some(WorkbookThreadChange::Delete { id: selected }); }
                    if ui.button(crate::i18n::tr("답글 작성")).clicked() { dialog.selected = None; dialog.text.clear(); }
                } else {
                    let submit = ui.button(crate::i18n::tr(if dialog.thread.is_some() { "답글" } else { "작성" }));
                    crate::ui_record::note(ui, "댓글 작성", &submit);
                    if submit.clicked() {
                        action = Some(if dialog.thread.is_some() { WorkbookThreadChange::Reply { author: dialog.author.clone(), text: dialog.text.clone() } }
                            else { WorkbookThreadChange::Create { author: dialog.author.clone(), text: dialog.text.clone() } });
                    }
                }
                if ui.button(crate::i18n::tr("닫기")).clicked() { close = true; }
            });
        });
        if close { open = false; }
        if let Some(change) = action {
            if !self.active.as_ref().is_some_and(|a| a.id == dialog.artifact && a.revision == dialog.revision) {
                dialog.error = Some("문서가 변경되었습니다. 댓글을 다시 열어 주세요.".into());
            } else if !self.workbook_grids.get(&dialog.artifact).is_some_and(|grid| grid.sheet == dialog.sheet) {
                dialog.error = Some("시트가 변경되었습니다. 댓글을 다시 열어 주세요.".into());
            } else if matches!(&change, WorkbookThreadChange::Create { author, .. } | WorkbookThreadChange::Reply { author, .. } if author.trim().is_empty()) {
                dialog.error = Some("작성자를 입력해 주세요.".into());
            } else {
                let edit = OfficeEdit::ThreadedComment { cell: dialog.cell.clone(), change };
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
    fn threaded_comment_dialog_loads_the_selected_conversation() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Comments");
        let op = |change| Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::ThreadedComment { cell: "B2".into(), change } };
        host.apply(&id, vec![op(WorkbookThreadChange::Create { author: "Alice".into(), text: "Question".into() }), op(WorkbookThreadChange::Reply { author: "Bob".into(), text: "Answer".into() })], BTreeSet::from([Intent::Content])).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().destination_for_test((2, 2), (2, 2));
        window.app.open_thread_dialog(&window.ctx);
        let dialog = window.ctx.data(|data| data.get_temp::<Dialog>(Id::new("workbook-thread-dialog"))).unwrap();
        let thread = dialog.thread.unwrap();
        assert_eq!(dialog.cell, "B2");
        assert_eq!(thread.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Question", "Answer"]);
        window.ctx.data_mut(|data| {
            let mut dialog = data.remove_temp::<Dialog>(Id::new("workbook-thread-dialog")).unwrap();
            dialog.author = "Carol".into();
            dialog.text = "Another reply".into();
            data.insert_temp(Id::new("workbook-thread-dialog"), dialog);
        });
        window.draw(&mut host, 1.0);
        crate::ui_record::begin();
        window.frame(&mut host, 1.0, Vec::new());
        let controls = crate::ui_record::finish();
        let submit = controls.iter().find(|control| control.label == "댓글 작성").unwrap();
        assert!(submit.visible && submit.enabled, "{submit:?}");
        let submit = submit.rect.center();
        let mark = window.calls.len();
        window.click(&mut host, 1.0, submit, false);
        assert!(window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"), "{:?}", window.message());
        let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
        assert_eq!(sheets[0].threads["B2"].messages.get(2).map(|m| m.text.as_str()), Some("Another reply"), "{:?}", window.message());
    }
}
