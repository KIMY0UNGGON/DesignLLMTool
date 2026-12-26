//! 찾기 및 바꾸기 and 이동 (홈 > 편집 > 찾기 및 선택). 모두 찾기 and 다음 찾기 search the cells the grid holds (formula text
//! or displayed value, with 대/소문자 구분 and 전체 셀 내용 일치). 바꾸기 changes the active cell and 모두 바꾸기 changes the
//! selection (or the sheet when one cell is selected) through the engine's `ReplaceText` edit.
pub use designllm_workbook_ui::find::*;


use super::x5g::*;
use super::*;
use designllm_contracts::{OfficeEdit};
use eframe::egui;

impl DesktopApp {
    /// 찾기 (`replace` false) and 바꾸기 (`replace` true) open the dialog.
    pub(in crate::app) fn find_open(&mut self, replace: bool) -> Result<(), String> {
        let grid = self.x5g_grid_mut()?;
        grid.x5g.find.open = true;
        grid.x5g.find.replace_mode = replace;
        grid.x5g.find.message.clear();
        Ok(())
    }

    /// 이동 with a range moves the selection there; without one it opens the 이동 box.
    pub(in crate::app) fn goto_command(&mut self, args: &Value) -> Result<(), String> {
        match args.get("range").and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => {
                let bounds = parse_area(text).ok_or("이동할 범위를 읽을 수 없습니다")?;
                self.x5g_select(bounds)
            }
            None => {
                self.x5g_grid_mut()?.x5g.find.goto_open = true;
                Ok(())
            }
        }
    }

    /// Moves the active cell and the selection to `bounds` (one-based), and puts the new active cell's entry on the formula bar.
    /// An entry still on the bar is applied to its own cell first; the move happens when that change is confirmed (`follow`),
    /// as it does when the selection moves by key or click.
    pub(in crate::app) fn x5g_select(&mut self, bounds: ((u32, u32), (u32, u32))) -> Result<(), String> {
        let (id, revision) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| (a.id.clone(), a.revision)).ok_or("통합 문서가 아닙니다")?;
        let (row, col) = bounds.0;
        let grid = self.workbook_grids.get_mut(&id).ok_or("셀을 선택해 주세요")?;
        if grid.has_edits() {
            // The move happens when the entry is confirmed; the whole range is selected then (`settle_pending_move`).
            grid.follow = Some((grid.sheet, row, col));
            grid.x5g.find.pending_move = Some(PendingMove { sheet: grid.sheet, bounds });
            self.submit_workbook_edit(&id);
            return Ok(());
        }
        grid.x5g.find.pending_move = None;
        let artifact = self.artifact.as_ref().filter(|a| a.id == id && a.revision == revision).ok_or("작업물을 아직 읽는 중입니다")?;
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return Err("통합 문서가 아닙니다".into()) };
        let grid = self.workbook_grids.get_mut(&id).ok_or("셀을 선택해 주세요")?;
        let sheet = grid.sheet;
        let ws = sheets.get(sheet).ok_or("시트를 찾을 수 없습니다")?;
        grid.choose(sheet, row, col, ws, revision);
        grid.selection = Some(bounds);
        grid.focus_cell = true;
        Ok(())
    }

    /// Runs one dialog action. Results and messages go back into the dialog state.
    fn find_action(&mut self, action: FindAction) -> Result<(), String> {
        let (object_id, active, selection, dialog) = {
            let sheet = self.x5g_sheet()?;
            let dialog = self.x5g_grid()?.x5g.find.clone();
            (sheet.object_id.clone(), sheet.active, sheet.selection, dialog)
        };
        let whole_sheet_scope = selection.0 == selection.1;
        let scope = if action == FindAction::ReplaceAll && !whole_sheet_scope { Some(selection) } else { None };
        match action {
            FindAction::Goto => {
                let text = dialog.goto_text.trim().to_owned();
                let bounds = parse_area(&text).ok_or("이동할 범위를 읽을 수 없습니다")?;
                self.x5g_select(bounds)?;
                self.x5g_grid_mut()?.x5g.find.goto_open = false;
                return Ok(());
            }
            FindAction::Select(index) => {
                let at = *dialog.results.get(index).ok_or("결과 항목을 찾을 수 없습니다")?;
                return self.x5g_select((at, at));
            }
            _ => {}
        }
        if dialog.find.is_empty() {
            return Err("찾을 내용을 입력해 주세요".into());
        }
        let found = {
            let sheet = self.x5g_sheet()?;
            matching_cells(sheet.data, &dialog, scope)
        };
        match action {
            FindAction::FindAll => {
                let message = if found.is_empty() { "찾는 내용이 없습니다".to_owned() } else { format!("{}개 셀을 찾았습니다", found.len()) };
                let grid = self.x5g_grid_mut()?;
                grid.x5g.find.results = found;
                grid.x5g.find.message = message;
            }
            FindAction::FindNext => {
                let key = order_key(active, dialog.by_columns);
                let next = found.iter().copied().find(|at| order_key(*at, dialog.by_columns) > key).or(found.first().copied());
                match next {
                    Some(at) => self.x5g_select((at, at))?,
                    None => self.x5g_grid_mut()?.x5g.find.message = "찾는 내용이 없습니다".to_owned(),
                }
            }
            FindAction::ReplaceOne => {
                if !found.contains(&active) {
                    self.x5g_grid_mut()?.x5g.find.message = "바꿀 셀이 없습니다".to_owned();
                    return Ok(());
                }
                let edit = OfficeEdit::ReplaceText {
                    range: Some(a1(active.0, active.1)),
                    find: dialog.find.clone(),
                    replace: dialog.replace.clone(),
                    options: options(&dialog),
                };
                self.send_replace(&object_id, edit)?;
            }
            FindAction::ReplaceAll => {
                let edit = OfficeEdit::ReplaceText { range: scope.map(a1_range), find: dialog.find.clone(), replace: dialog.replace.clone(), options: options(&dialog) };
                self.send_replace(&object_id, edit)?;
            }
            FindAction::Select(_) | FindAction::Goto => {}
        }
        Ok(())
    }

    fn send_replace(&mut self, object_id: &str, edit: OfficeEdit) -> Result<(), String> {
        let artifact_id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
        let operations = vec![Operation::EditOfficeObject { object_id: object_id.to_owned(), edit }];
        let intents = crate::app::kind_commands::intents_of(&operations);
        self.enqueue_operations_for(operations, intents, PendingAction::WorkbookReplace { artifact_id })
            .ok_or("바꾸기를 요청하지 못했습니다")?;
        self.x5g_grid_mut()?.x5g.find.message = "바꾸는 중입니다".to_owned();
        Ok(())
    }

    /// Selects the range of a 이동 that waited for an entry on the bar (`x5g_select`). The move happens when the entry is confirmed,
    /// which spends the grid's `follow` and clears its selection; while the follow is pending the window keeps drawing, so the
    /// range is selected on the first frame after the move.
    fn settle_pending_move(&mut self, ctx: &egui::Context) {
        let Ok(grid) = self.x5g_grid_mut() else { return };
        let Some(pending) = grid.x5g.find.pending_move else { return };
        if grid.follow.is_some() {
            ctx.request_repaint();
            return;
        }
        grid.x5g.find.pending_move = None;
        if grid.sheet == pending.sheet && (grid.row, grid.col) == pending.bounds.0 {
            grid.selection = Some(pending.bounds);
        }
    }

    /// Draws the 찾기 및 바꾸기 dialog and the 이동 box, and runs the action they ask for.
    pub(in crate::app) fn draw_find_dialog(&mut self, ctx: &egui::Context) {
        self.settle_pending_move(ctx);
        let Ok(grid) = self.x5g_grid() else { return };
        if !grid.x5g.find.open && !grid.x5g.find.goto_open {
            return;
        }
        let mut dialog = grid.x5g.find.clone();
        let mut action: Option<FindAction> = None;
        if dialog.open {
            let mut open = true;
            let title = if dialog.replace_mode { "찾기 및 바꾸기" } else { "찾기" };
            egui::Window::new(title).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                egui::Grid::new("x5g_find_fields").num_columns(2).show(ui, |ui| {
                    ui.label("찾을 내용");
                    ui.text_edit_singleline(&mut dialog.find);
                    ui.end_row();
                    if dialog.replace_mode {
                        ui.label("바꿀 내용");
                        ui.text_edit_singleline(&mut dialog.replace);
                        ui.end_row();
                    }
                });
                ui.checkbox(&mut dialog.match_case, "대/소문자 구분");
                ui.checkbox(&mut dialog.entire_cell, "전체 셀 내용 일치");
                ui.horizontal(|ui| {
                    ui.label("찾는 위치");
                    ui.radio_value(&mut dialog.look_in, FindLookIn::Formulas, "수식");
                    ui.radio_value(&mut dialog.look_in, FindLookIn::Values, "값");
                    ui.radio_value(&mut dialog.look_in, FindLookIn::Notes, "메모");
                });
                ui.horizontal(|ui| {
                    ui.label("검색");
                    ui.radio_value(&mut dialog.by_columns, false, "행");
                    ui.radio_value(&mut dialog.by_columns, true, "열");
                });
                ui.horizontal(|ui| {
                    if ui.button("모두 찾기").clicked() {
                        action = Some(FindAction::FindAll);
                    }
                    if ui.button("다음 찾기").clicked() {
                        action = Some(FindAction::FindNext);
                    }
                    if dialog.replace_mode {
                        if ui.button("바꾸기").clicked() {
                            action = Some(FindAction::ReplaceOne);
                        }
                        if ui.button("모두 바꾸기").clicked() {
                            action = Some(FindAction::ReplaceAll);
                        }
                    }
                });
                if !dialog.message.is_empty() {
                    ui.label(dialog.message.as_str());
                }
                if !dialog.results.is_empty() {
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for (index, (row, column)) in dialog.results.iter().enumerate() {
                            if ui.button(a1(*row, *column)).clicked() {
                                action = Some(FindAction::Select(index));
                            }
                        }
                    });
                }
            });
            dialog.open = open;
        }
        if dialog.goto_open {
            let mut open = true;
            let mut confirm = false;
            egui::Window::new("이동").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label("참조 영역");
                let response = ui.text_edit_singleline(&mut dialog.goto_text);
                if ui.button("확인").clicked() || (response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))) {
                    confirm = true;
                }
            });
            dialog.goto_open = open && !confirm;
            if confirm {
                action = Some(FindAction::Goto);
            }
        }
        if let Ok(grid) = self.x5g_grid_mut() {
            grid.x5g.find = dialog;
        }
        if let Some(action) = action {
            if let Err(error) = self.find_action(action) {
                if let Ok(grid) = self.x5g_grid_mut() {
                    grid.x5g.find.message = error;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FindAction, FindLookIn};
    use crate::app::test_support::{Host, Window};
    use designllm_contracts::{Intent, Operation};
    use serde_json::json;

    /// A workbook with A1 = 2 and B1 = `=A1+1`, and a window on it with A1 active.
    fn window_on_formulas(host: &mut Host) -> (String, Window) {
        let id = host.create("xlsx", "Workbook");
        let ops = [("A1", "2"), ("B1", "=A1+1")].into_iter().map(|(cell, text)| Operation::SetText { node_id: format!("1!{cell}"), text: text.into() }).collect();
        host.apply(&id, ops, [Intent::Content].into()).unwrap();
        let mut window = Window::open(host, &id);
        window.draw(host, 1.0);
        (id, window)
    }

    #[test]
    fn replace_reports_confirmed_count_and_zero() {
        let mut host = Host::start();
        let (id, mut window) = window_on_formulas(&mut host);
        {
            let find = &mut window.app.workbook_grids.get_mut(&id).unwrap().x5g.find;
            find.find = "2".into();
            find.replace = "5".into();
            find.look_in = FindLookIn::Values;
        }
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "바꾸는 중입니다");
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "1개 셀을 바꿨습니다");
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().x5g.find.find = "missing".into();
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "0개 셀을 바꿨습니다");
    }

    #[test]
    fn replace_table_header_respects_formula_cell_reservation() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Workbook");
        let operations: Vec<Operation> = serde_json::from_value(json!([
            {"op":"set_text", "node_id":"1!A1", "text":"Sales"},
            {"op":"set_text", "node_id":"1!A2", "text":"10"},
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"create_table", "range":"A1:A2", "header":true, "name":"Table1"}},
            {"op":"set_text", "node_id":"1!C1", "text":"=SUM(Table1[Sales])"}
        ])).unwrap();
        let revision = host.apply(&id, operations, [Intent::Content, Intent::Design, Intent::Data].into()).unwrap();
        host.call("targets.reserve", json!({"artifact_id":id, "expected_revision":revision, "view_id":"other", "owner":"other", "node_ids":["1!C1"]})).unwrap();
        let edits: Vec<Operation> = serde_json::from_value(json!([
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"replace_text", "range":"A1", "find":"Sales", "replace":"Revenue", "options":{"look_in":"values"}}},
            {"op":"set_text", "node_id":"1!A1", "text":"Revenue"},
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"set_cell_text", "cell":"A1", "text":"Revenue"}}
        ])).unwrap();
        for edit in edits {
            let error = host.apply(&id, vec![edit], [Intent::Content].into()).expect_err("the reserved formula changes along with its table header");
            assert_eq!(error.code, designllm_contracts::ErrorCode::TargetBusy);
        }
    }

    #[test]
    fn replace_table_header_counts_matches_not_updated_references() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Workbook");
        let operations: Vec<Operation> = serde_json::from_value(json!([
            {"op":"set_text", "node_id":"1!A1", "text":"Sales"},
            {"op":"set_text", "node_id":"1!A2", "text":"10"},
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"create_table", "range":"A1:A2", "header":true, "name":"Table1"}},
            {"op":"set_text", "node_id":"1!C1", "text":"=SUM(Table1[Sales])"}
        ])).unwrap();
        host.apply(&id, operations, [Intent::Content, Intent::Design, Intent::Data].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let find = &mut window.app.workbook_grids.get_mut(&id).unwrap().x5g.find;
        find.find = "Sales".into();
        find.replace = "Revenue".into();
        find.look_in = FindLookIn::Values;
        find.entire_cell = true;
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "1개 셀을 바꿨습니다");
        let artifact = host.artifact(&id);
        let designllm_contracts::ArtifactBody::Workbook(sheets) = artifact.body else { panic!("workbook") };
        assert_eq!(sheets[0].cells["C1"].input, "=SUM(Table1[Revenue])");
    }

    #[test]
    fn find_and_replace_legacy_notes_excludes_threads() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Workbook");
        let operations: Vec<Operation> = serde_json::from_value(json!([
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"set_cell_note", "cell":"A1", "author":"Alice", "text":"old note"}},
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"threaded_comment", "cell":"B2", "change":{"kind":"create", "author":"Bob", "text":"old thread"}}}
        ])).unwrap();
        host.apply(&id, operations, [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let find = &mut window.app.workbook_grids.get_mut(&id).unwrap().x5g.find;
        find.find = "old".into();
        find.replace = "new".into();
        find.look_in = FindLookIn::Notes;
        window.app.find_action(FindAction::FindAll).unwrap();
        assert_eq!(window.app.workbook_grids[&id].x5g.find.results, [(1, 1)]);
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "1개 셀을 바꿨습니다");
        let artifact = host.artifact(&id);
        let designllm_contracts::ArtifactBody::Workbook(sheets) = artifact.body else { panic!("workbook") };
        assert_eq!(sheets[0].notes["A1"].text, "new note");
        assert_eq!(sheets[0].threads["B2"].messages[0].text, "old thread");
    }

    #[test]
    fn find_and_replace_uses_displayed_numbers_and_formula_inputs() {
        let mut host = Host::start();
        let id = host.create("xlsx", "Workbook");
        let operations: Vec<Operation> = serde_json::from_value(json!([
            {"op":"set_text", "node_id":"1!A1", "text":"1234.5"},
            {"op":"set_text", "node_id":"1!B1", "text":"=AGGREGATE(9,6,A1:A1)"},
            {"op":"edit_office_object", "object_id":"1", "edit":{"action":"cell_format", "range":"A1", "number_format":"#,##0.00"}}
        ])).unwrap();
        host.apply(&id, operations, [Intent::Content, Intent::Design].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let find = &mut window.app.workbook_grids.get_mut(&id).unwrap().x5g.find;
        find.find = "1,234.50".into();
        find.replace = "2,000.25".into();
        find.look_in = FindLookIn::Values;
        window.app.find_action(FindAction::FindAll).unwrap();
        assert!(window.app.workbook_grids[&id].x5g.find.results.contains(&(1, 1)));
        // Excel Replace searches the formula bar ("1234.5") for partial matches, while whole-cell Replace accepts displayed formatting.
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "0개 셀을 바꿨습니다");
        window.app.workbook_grids.get_mut(&id).unwrap().x5g.find.entire_cell = true;
        window.app.find_action(FindAction::ReplaceAll).unwrap();
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].x5g.find.message, "1개 셀을 바꿨습니다");
        let artifact = host.artifact(&id);
        let designllm_contracts::ArtifactBody::Workbook(sheets) = artifact.body else { panic!("workbook") };
        assert_eq!(sheets[0].cells["A1"].display, "2,000.25");
        assert_eq!(sheets[0].cells["B1"].input, "=AGGREGATE(9,6,A1:A1)");
    }

    #[test]
    fn goto_puts_the_cell_on_the_formula_bar_so_that_evaluate_runs() {
        let mut host = Host::start();
        let (id, mut window) = window_on_formulas(&mut host);
        window.step(&mut host, "workbook.goto", json!({ "range": "B1" })).unwrap();
        assert_eq!(window.app.workbook_grids.get(&id).unwrap().formula_bar_for_test(), "=A1+1");
        let mark = window.calls.len();
        window.step(&mut host, "workbook.evaluate_formula_dialog", json!({})).unwrap();
        let query = window.calls[mark..].iter().find(|(method, _, _)| method == "artifact.inspect").expect("the dialog asks the engine");
        assert_eq!(query.1["evaluate_step"], json!({ "sheet": 1, "cell": "B1", "step": 0 }));
        assert!(window.calls[mark..].iter().all(|(method, _, _)| method != "changes.apply"), "evaluating changes nothing");
    }

    #[test]
    fn a_move_with_an_entry_on_the_bar_applies_the_entry_to_its_own_cell_first() {
        // The X5-G command gate refuses 이동 while an entry is pending, so this calls the move the 이동 box and the find
        // results make (`x5g_select`) with the entry still on the bar.
        let mut host = Host::start();
        let (id, mut window) = window_on_formulas(&mut host);
        window.app.workbook_grids.get_mut(&id).unwrap().input = "=7".into();
        let mark = window.calls.len();
        window.app.x5g_select(((1, 2), (1, 2))).unwrap();
        window.settle(&mut host);
        let change = window.calls[mark..].iter().find(|(method, _, _)| method == "changes.apply").expect("the entry is sent");
        assert_eq!(change.1["operations"][0]["edit"]["cell"], "A1");
        assert_eq!(change.1["operations"][0]["edit"]["text"], "=7");
        window.draw(&mut host, 1.0);
        assert_eq!(window.app.workbook_grids.get(&id).unwrap().formula_bar_for_test(), "=A1+1", "the move follows the confirmed change");
    }

    #[test]
    fn goto_a_range_selects_it_with_its_first_cell_active() {
        let mut host = Host::start();
        let (id, mut window) = window_on_formulas(&mut host);
        window.step(&mut host, "workbook.goto", json!({ "range": "B2:C3" })).unwrap();
        let grid = window.app.workbook_grids.get(&id).unwrap();
        assert_eq!((grid.row, grid.col), (2, 2), "B2 is the active cell");
        assert_eq!(grid.selection, Some(((2, 2), (3, 3))), "B2:C3 is selected");
    }

    #[test]
    fn a_range_move_with_an_entry_on_the_bar_selects_the_range_once_the_entry_is_applied() {
        // Excel 16: 이동 to A1:C3 while B1 has an entry on the bar. The entry goes to B1 first, then the range is selected with A1 active.
        let mut host = Host::start();
        let (id, mut window) = window_on_formulas(&mut host);
        window.step(&mut host, "workbook.goto", json!({ "range": "B1" })).unwrap();
        window.app.workbook_grids.get_mut(&id).unwrap().input = "=9".into();
        let mark = window.calls.len();
        window.app.x5g_select(((1, 1), (3, 3))).unwrap();
        window.settle(&mut host);
        let change = window.calls[mark..].iter().find(|(method, _, _)| method == "changes.apply").expect("the entry is sent");
        assert_eq!(change.1["operations"][0]["edit"]["cell"], "B1");
        window.draw(&mut host, 1.0);
        window.draw(&mut host, 1.0);
        let grid = window.app.workbook_grids.get(&id).unwrap();
        assert_eq!((grid.row, grid.col), (1, 1), "A1 is the active cell");
        assert_eq!(grid.selection, Some(((1, 1), (3, 3))), "A1:C3 stays selected after the entry is applied");
    }
}
