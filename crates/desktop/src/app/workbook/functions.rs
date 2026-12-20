//! Function selection, argument editing, and read-only previews for the workbook formula bar.
pub use designllm_workbook_ui::functions::*;


use super::*;
use crate::app::state::PendingAction;
use eframe::egui;
use serde_json::{json, Value};

impl DesktopApp {
    /// `workbook.function_insert_dialog` opens the 함수 삽입 window, on the category named by `category` when given.
    /// `workbook.function_insert` opens the arguments of the function named by `name`.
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
                grid.function_dialog = Some(FunctionDialog { selected: Some(name), arguments: Some(FunctionArguments::new(name, (grid.sheet, grid.row, grid.col))), ..FunctionDialog::default() });
            }
            _ => return Err(format!("알 수 없는 함수 명령입니다: {id}")),
        }
        Ok(())
    }

    /// The 함수 삽입 window: the search text, the category, the functions (of every category while searching), 확인 and 취소.
    pub(in crate::app) fn draw_function_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        if self.workbook_grids.get(&active.id).and_then(|grid| grid.function_dialog.as_ref()).is_some_and(|dialog| dialog.arguments.is_some()) {
            self.draw_function_arguments(ctx);
            return;
        }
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
                if let Some(description) = dialog.selected.and_then(function_description) { ui.label(crate::i18n::tr(description)); }
                ui.horizontal(|ui| {
                    confirm = ui.add_enabled_ui(dialog.selected.is_some(), |ui| ui.button(crate::i18n::tr(OK_LABEL)).clicked()).inner;
                    cancel = ui.button(crate::i18n::tr(CANCEL_LABEL)).clicked();
                });
            });
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) { cancel = true; }
        if !open {
            cancel = true;
        }
        if cancel {
            grid.function_dialog = None;
        } else if confirm {
            let chosen = grid.function_dialog.as_ref().and_then(|dialog| dialog.selected);
            if let Some(name) = chosen {
                let arguments = FunctionArguments::new(name, (grid.sheet, grid.row, grid.col));
                grid.function_dialog.as_mut().unwrap().arguments = Some(arguments);
            }
        }
    }

    fn draw_function_arguments(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let id = active.id.clone();
        let Some(grid) = self.workbook_grids.get_mut(&id) else { return };
        let sheets = self.artifact.as_ref().and_then(|artifact| match &artifact.body { ArtifactBody::Workbook(sheets) => Some(sheets.as_slice()), _ => None });
        let Some(arguments) = grid.function_dialog.as_ref().and_then(|dialog| dialog.arguments.as_ref()) else { return };
        let picking = arguments.picking;
        let bounds = grid.selection_bounds();
        let mut open = true;
        let (mut confirm, mut cancel, mut pick, mut picked, mut add) = (false, false, None, false, false);
        let mut changed = Vec::new();
        let arguments = grid.function_dialog.as_mut().unwrap().arguments.as_mut().unwrap();
        if picking.is_some() {
            egui::Window::new(crate::i18n::tr("범위 선택")).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-20.0, 60.0)).collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.label(designllm_workbook_ui::x5g::a1_range(bounds));
                picked = ui.button(crate::i18n::tr("확인")).clicked();
                cancel = ui.button(crate::i18n::tr("취소")).clicked();
            });
        } else {
            egui::Window::new(crate::i18n::tr("함수 인수")).collapsible(false).resizable(true).open(&mut open).show(ctx, |ui| {
                ui.heading(arguments.name);
                if let Some(description) = function_description(arguments.name) { ui.label(crate::i18n::tr(description)); }
                let name = arguments.name;
                let results = &arguments.argument_results;
                let help_index = &mut arguments.help_index;
                let target_sheet = arguments.target.0;
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for (index, value) in arguments.values.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let item = argument_label(name, index);
                            let label = item.map(|item| crate::i18n::tr(item.0).into_owned()).unwrap_or_else(|| format!("{} {}", crate::i18n::tr("인수"), index + 1));
                            ui.label(label);
                            let response = ui.add(egui::TextEdit::singleline(value).desired_width(220.0));
                            if response.changed() { changed.push(index); }
                            if response.has_focus() { *help_index = index; }
                            if let Some((_, help)) = item { response.on_hover_text(crate::i18n::tr(help)); }
                            if ui.button(crate::i18n::tr("범위 선택")).clicked() { pick = Some(index); }
                            if let Some(summary) = sheets.and_then(|sheets| range_preview_in_book(sheets, target_sheet, value)) { ui.label(summary); }
                            else if let Some(Some(result)) = results.get(index) { ui.label(result); }
                        });
                    }
                });
                add = ui.add_enabled(arguments.values.len() < argument_limit(arguments.name), egui::Button::new(crate::i18n::tr("인수 추가"))).clicked();
                if let Some((_, help)) = argument_label(name, *help_index) { ui.label(crate::i18n::tr(help)); }
                ui.separator();
                ui.label(format!("{}: {}", crate::i18n::tr("수식 결과"), arguments.result.as_deref().unwrap_or("…")));
                ui.horizontal(|ui| {
                    confirm = ui.button(crate::i18n::tr(OK_LABEL)).clicked();
                    cancel = ui.button(crate::i18n::tr(CANCEL_LABEL)).clicked();
                });
            });
        }
        if !open || ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) { cancel = true; }
        if picking.is_some() {
            if picked {
                let index = picking.unwrap();
                let range = designllm_workbook_ui::x5g::a1_range(bounds);
                arguments.values[index] = if grid.sheet == arguments.target.0 { range } else {
                    let Some(name) = sheets.and_then(|sheets| sheets.get(grid.sheet)).map(|sheet| &sheet.name) else { return };
                    format!("'{}'!{range}", name.replace('\'', "''"))
                };
                arguments.argument_requests[index].clear();
                arguments.argument_results[index] = None;
                arguments.requested.clear();
                arguments.result = None;
                arguments.last_change = std::time::Instant::now();
                arguments.picking = None;
                grid.selection = arguments.selection_before_pick.take();
                grid.sheet = arguments.target.0;
                grid.jump = true;
            } else if cancel {
                arguments.picking = None;
                grid.selection = arguments.selection_before_pick.take();
                grid.sheet = arguments.target.0;
                grid.jump = true;
            }
            return;
        }
        if cancel { grid.function_dialog = None; return; }
        if let Some(index) = pick { arguments.selection_before_pick = grid.selection; arguments.picking = Some(index); return; }
        if add { arguments.values.push(String::new()); arguments.argument_requests.push(String::new()); arguments.argument_results.push(None); }
        if !changed.is_empty() {
            for index in changed { arguments.argument_requests[index].clear(); arguments.argument_results[index] = None; }
            arguments.requested.clear();
            arguments.result = None;
            arguments.last_change = std::time::Instant::now();
        }
        let formula = arguments.formula();
        let name = arguments.name;
        let target = arguments.target;
        let text = &formula[1..];
        if confirm {
            insert_at_cursor(grid, text, text.chars().count());
            grid.function_dialog = None;
            grid.recent_functions.retain(|recent| *recent != name);
            grid.recent_functions.insert(0, name);
            grid.recent_functions.truncate(10);
            self.submit_workbook_entry(&id, false);
            return;
        }
        let full_formula = preview_insertion(grid, text);
        let arguments = grid.function_dialog.as_mut().unwrap().arguments.as_mut().unwrap();
        let delay = std::time::Duration::from_millis(250);
        if arguments.last_change.elapsed() < delay {
            ctx.request_repaint_after(delay.saturating_sub(arguments.last_change.elapsed()));
            return;
        }
        let mut requests = Vec::new();
        if arguments.requested != full_formula {
            arguments.requested = full_formula.clone();
            arguments.result = None;
            requests.push((None, full_formula));
        }
        for (index, value) in arguments.values.iter().enumerate() {
            if value.trim().is_empty() { continue; }
            if sheets.is_some_and(|sheets| range_preview_in_book(sheets, target.0, value).is_some()) { continue; }
            let formula = format!("={value}");
            if arguments.argument_requests[index] != formula {
                arguments.argument_requests[index] = formula.clone();
                requests.push((Some(index), formula));
            }
        }
        let revision = grid.revision;
        let cell = format!("{}{}", column_name(target.2), target.1);
        for (argument, formula) in requests {
            self.call("artifact.inspect", json!({"artifact_id": id, "revision": revision, "evaluate_step": {"sheet": target.0 + 1, "cell": cell, "formula": formula}}),
                PendingAction::FunctionPreview { artifact_id: id.clone(), revision, target, formula, argument });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{Host, Window};
    use designllm_contracts::Intent;

    #[test]
    fn function_preview_and_cancel_leave_the_workbook_unchanged() {
        for kind in ["xlsx", "xlsm"] {
            let mut host = Host::start();
            let id = host.create(kind, "함수");
            let operations = [("1!A1", "1"), ("1!A2", "2")].into_iter().map(|(node_id, text)| Operation::SetText { node_id: node_id.into(), text: text.into() }).collect();
            host.apply(&id, operations, [Intent::Content].into()).unwrap();
            let mut window = Window::open(&mut host, &id);
            window.draw(&mut host, 1.0);
            let grid = window.app.workbook_grids.get_mut(&id).unwrap();
            grid.destination_for_test((1, 2), (1, 2));
            grid.input.clear();
            grid.original.clear();
            let mark = window.calls.len();
            window.step(&mut host, "workbook.function_insert", json!({"name": "SUM"})).unwrap();
            let draft = window.app.workbook_grids.get_mut(&id).unwrap().function_dialog.as_mut().unwrap().arguments.as_mut().unwrap();
            draft.values[0] = "A1:A2".into();
            draft.last_change = std::time::Instant::now() - std::time::Duration::from_secs(1);
            window.draw(&mut host, 1.0);
            let draft = window.app.workbook_grids[&id].function_dialog.as_ref().unwrap().arguments.as_ref().unwrap();
            assert_eq!(draft.result.as_deref(), Some("3"), "{kind}");
            fn cancel(shape: &egui::epaint::Shape) -> Option<egui::Pos2> {
                match shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == "취소" => Some(text.pos + text.galley.size() / 2.0),
                    egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(cancel),
                    _ => None,
                }
            }
            let position = window.shapes.iter().find_map(|shape| cancel(&shape.shape)).expect("cancel button");
            window.click(&mut host, 1.0, position, false);
            window.draw(&mut host, 1.0);
            assert!(window.app.workbook_grids[&id].function_dialog.is_none());
            assert!(window.calls[mark..].iter().all(|(method, _, _)| method != "changes.apply"));
            let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
            assert!(!sheets[0].cells.contains_key("B1"), "{kind}");
        }
    }

    #[test]
    fn cancelling_function_with_escape_keeps_uncommitted_formula_bar_text() {
        let mut host = Host::start();
        let id = host.create("xlsx", "함수");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let grid = window.app.workbook_grids.get_mut(&id).unwrap();
        grid.input = "=1+".into();
        grid.formula_cursor = Some((3, 3));
        let mark = window.calls.len();
        window.step(&mut host, "workbook.function_insert", json!({"name": "SUM"})).unwrap();
        window.draw(&mut host, 1.0);
        let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        window.frame(&mut host, 1.0, vec![escape]);
        assert!(window.app.workbook_grids[&id].function_dialog.is_none());
        assert_eq!(window.app.workbook_grids[&id].input, "=1+");
        assert!(window.calls[mark..].iter().all(|(method, _, _)| method != "changes.apply"));
    }

    #[test]
    fn function_argument_window_shows_specific_korean_help() {
        let mut host = Host::start();
        let id = host.create("xlsx", "함수");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.step(&mut host, "workbook.function_insert", json!({"name": "BETA.DIST"})).unwrap();
        window.draw(&mut host, 1.0);
        fn contains(shape: &egui::epaint::Shape, value: &str) -> bool {
            match shape {
                egui::epaint::Shape::Text(text) => text.galley.text() == value,
                egui::epaint::Shape::Vec(shapes) => shapes.iter().any(|shape| contains(shape, value)),
                _ => false,
            }
        }
        for expected in ["베타분포에서 지정 값의 확률밀도 또는 누적확률을 구합니다.", "알파", "베타", "누적", "확률을 구할 값입니다."] {
            assert!(window.shapes.iter().any(|shape| contains(&shape.shape, expected)), "missing {expected}");
        }
    }

    #[test]
    fn selecting_a_range_and_confirming_writes_the_formula_to_the_original_cell() {
        use crate::app::test_support::primary_button;
        let mut host = Host::start();
        let id = host.create("xlsx", "함수");
        let ops = [("1!A5", "1"), ("1!A6", "2")].into_iter().map(|(node_id, text)| Operation::SetText { node_id: node_id.into(), text: text.into() }).collect();
        host.apply(&id, ops, [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        fn text_position(window: &Window, label: &str, within: Option<egui::Rect>) -> egui::Pos2 {
            fn walk(shape: &egui::epaint::Shape, label: &str, within: Option<egui::Rect>) -> Option<egui::Pos2> {
                match shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                        let center = text.pos + text.galley.size() / 2.0;
                        within.is_none_or(|rect| rect.contains(center)).then_some(center)
                    }
                    egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(|shape| walk(shape, label, within)),
                    _ => None,
                }
            }
            window.shapes.iter().find_map(|shape| walk(&shape.shape, label, within)).unwrap_or_else(|| panic!("missing {label}"))
        }
        let board = window.app.board_rect.unwrap();
        let a = text_position(&window, "A", Some(board)).x;
        let b = text_position(&window, "B", Some(board)).x;
        let one = text_position(&window, "1", Some(board)).y;
        let five = text_position(&window, "5", Some(board)).y;
        let six = text_position(&window, "6", Some(board)).y;
        window.click(&mut host, 1.0, egui::pos2(b, one), false);
        window.step(&mut host, "workbook.function_insert", json!({"name": "SUM"})).unwrap();
        window.draw(&mut host, 1.0);
        let pick = text_position(&window, "범위 선택", None);
        window.click(&mut host, 1.0, pick, false);
        window.draw(&mut host, 1.0);
        let first = egui::pos2(a, five);
        let last = egui::pos2(a, six);
        window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(first), primary_button(first, true)]);
        window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(last)]);
        window.frame(&mut host, 1.0, vec![primary_button(last, false)]);
        assert_eq!(window.app.workbook_grids[&id].selection_bounds(), ((5, 1), (6, 1)));
        assert_eq!((window.app.workbook_grids[&id].row, window.app.workbook_grids[&id].col), (1, 2));
        let ok = text_position(&window, "확인", None);
        window.click(&mut host, 1.0, ok, false);
        window.draw(&mut host, 1.0);
        assert_eq!(window.app.workbook_grids[&id].function_dialog.as_ref().unwrap().arguments.as_ref().unwrap().values[0], "A5:A6");
        assert!(window.app.workbook_grids[&id].selection.is_none());
        let ok = text_position(&window, "확인", None);
        window.click(&mut host, 1.0, ok, false);
        window.draw(&mut host, 1.0);
        let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
        assert_eq!(sheets[0].cells["B1"].input, "=SUM(A5:A6)");
        assert_eq!(sheets[0].cells["B1"].display, "3");
    }

    #[test]
    fn cross_sheet_pick_restores_draft_and_writes_to_original_cell() {
        use crate::app::test_support::primary_button;
        for kind in ["xlsx", "xlsm"] {
            let mut host = Host::start();
            let id = host.create(kind, "함수");
            let mut page = Page::new("second", Size::slide());
            page.name = Some("O'Brien!자료".into());
            host.apply(&id, vec![Operation::InsertPage { index: 1, page },
                Operation::SetText { node_id: "2!A5".into(), text: "1".into() },
                Operation::SetText { node_id: "2!A6".into(), text: "2".into() }], [Intent::Content].into()).unwrap();
            let mut window = Window::open(&mut host, &id);
            window.draw(&mut host, 1.0);
            fn position(window: &Window, label: &str, within: Option<egui::Rect>) -> egui::Pos2 {
                fn walk(shape: &egui::epaint::Shape, label: &str, within: Option<egui::Rect>) -> Option<egui::Pos2> {
                    match shape {
                        egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                            let at = text.pos + text.galley.size() / 2.0;
                            within.is_none_or(|rect| rect.contains(at)).then_some(at)
                        }
                        egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(|shape| walk(shape, label, within)),
                        _ => None,
                    }
                }
                window.shapes.iter().find_map(|shape| walk(&shape.shape, label, within)).unwrap_or_else(|| panic!("missing {label}"))
            }
            let board = window.app.board_rect.unwrap();
            let b = position(&window, "B", Some(board)).x;
            let one = position(&window, "1", Some(board)).y;
            window.click(&mut host, 1.0, egui::pos2(b, one), false);
            let grid = window.app.workbook_grids.get_mut(&id).unwrap();
            grid.input = "=1+".into();
            grid.formula_cursor = Some((3, 3));
            grid.selection = Some(((1, 2), (2, 2)));
            window.step(&mut host, "workbook.function_insert", json!({"name": "SUM"})).unwrap();
            window.draw(&mut host, 1.0);
            let pick = position(&window, "범위 선택", None);
            window.click(&mut host, 1.0, pick, false);
            window.draw(&mut host, 1.0);
            let tab = position(&window, "O'Brien!자료", None);
            window.click(&mut host, 1.0, tab, false);
            window.draw(&mut host, 1.0);
            assert_eq!(window.app.workbook_grids[&id].sheet, 1, "{kind}");
            let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
            window.frame(&mut host, 1.0, vec![escape]);
            window.draw(&mut host, 1.0);
            let grid = &window.app.workbook_grids[&id];
            assert_eq!((grid.sheet, grid.row, grid.col, grid.input.as_str()), (0, 1, 2, "=1+"), "{kind}");
            assert_eq!(grid.selection, Some(((1, 2), (2, 2))), "{kind}");
            let pick = position(&window, "범위 선택", None);
            window.click(&mut host, 1.0, pick, false);
            window.draw(&mut host, 1.0);
            let tab = position(&window, "O'Brien!자료", None);
            window.click(&mut host, 1.0, tab, false);
            window.draw(&mut host, 1.0);
            let board = window.app.board_rect.unwrap();
            let a = position(&window, "A", Some(board)).x;
            let five = position(&window, "5", Some(board)).y;
            let six = position(&window, "6", Some(board)).y;
            let first = egui::pos2(a, five);
            let last = egui::pos2(a, six);
            window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(first), primary_button(first, true)]);
            window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(last)]);
            window.frame(&mut host, 1.0, vec![primary_button(last, false)]);
            let ok = position(&window, "확인", None);
            window.click(&mut host, 1.0, ok, false);
            window.draw(&mut host, 1.0);
            let grid = &window.app.workbook_grids[&id];
            assert_eq!((grid.sheet, grid.row, grid.col), (0, 1, 2), "{kind}");
            assert_eq!(grid.input, "=1+", "{kind}");
            assert_eq!(grid.selection, Some(((1, 2), (2, 2))), "{kind}");
            assert_eq!(grid.function_dialog.as_ref().unwrap().arguments.as_ref().unwrap().values[0], "'O''Brien!자료'!A5:A6", "{kind}");
            window.app.workbook_grids.get_mut(&id).unwrap().function_dialog.as_mut().unwrap().arguments.as_mut().unwrap().last_change = std::time::Instant::now() - std::time::Duration::from_secs(1);
            window.draw(&mut host, 1.0);
            assert_eq!(window.app.workbook_grids[&id].function_dialog.as_ref().unwrap().arguments.as_ref().unwrap().result.as_deref(), Some("4"), "{kind}");
            position(&window, "[1, 2]", None);
            let ok = position(&window, "확인", None);
            window.click(&mut host, 1.0, ok, false);
            window.draw(&mut host, 1.0);
            let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("not a workbook") };
            assert_eq!(sheets[0].cells["B1"].input, "=1+SUM('O''Brien!자료'!A5:A6)", "{kind}");
            assert_eq!(sheets[0].cells["B1"].display, "4", "{kind}");
            assert!(!sheets[1].cells.contains_key("B1"), "{kind}");
        }
    }
}
