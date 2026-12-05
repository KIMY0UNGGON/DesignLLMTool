//! Tests of the workbook conditional formats and data validation (X5-C), and of the data tools and protection (X5-G part A): the exact edit each command sends, the priority
//! moves, the dialogs and the data tab, the ribbon presets, and the message of a refused entry in the grid.

use super::ribbon::Tab;
use super::test_support::{canvas_with_page, Host, Window};
use super::workbook::conditional::{preset_rule, CfDialog};
use crate::commands;
use crate::rpc::RpcPayload;
use designllm_contracts::{DltError, ErrorCode, OfficeEdit, Operation, WorkbookAlertStyle, WorkbookCfRule};
use serde_json::{json, Value};

/// A workbook with one conditional format on A1:A3: cells greater than 10 get a light red fill.
fn workbook(host: &mut Host) -> String {
    let id = host.create("xlsx", "Conditional formats");
    let rule: WorkbookCfRule = serde_json::from_value(json!({
        "priority": 1, "stop_if_true": false,
        "kind": {"type": "cell_is", "operator": "greaterThan", "formulas": ["10"]},
        "format": {"fill": "#FFC7CE"}
    }))
    .unwrap();
    let edit = OfficeEdit::AddConditionalFormat { range: "A1:A3".into(), rule };
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit };
    let allowed = super::kind_commands::intents_of(std::slice::from_ref(&op));
    host.apply(&id, vec![op], allowed).unwrap();
    id
}

/// Runs a workbook command with `active` as the active cell and `far` as the other corner of the selection, and returns the
/// edits of the change it sends. The change goes to the first sheet and allows the intents its operations need.
fn send(host: &mut Host, window: &mut Window, id: &str, command: &str, args: Value, active: (u32, u32), far: (u32, u32)) -> Vec<Value> {
    // A draw first: the grid clears `confirmed` on a draw, and the last change must be confirmed before the next command runs.
    window.draw(host, 1.0);
    window.app.workbook_grids.get_mut(id).unwrap().destination_for_test(active, far);
    let mark = window.calls.len();
    window.step(host, command, args).unwrap();
    let change = window.calls[mark..].iter().find(|(method, _, _)| method == "changes.apply").unwrap_or_else(|| panic!("{command} sends no change")).1.clone();
    // The change allows the intents its operations need, as the host derives them (`Operation::intents`).
    let operations: Vec<Operation> = change["operations"].as_array().unwrap().iter().map(|op| serde_json::from_value(op.clone()).unwrap()).collect();
    assert_eq!(change["allowed_intents"], serde_json::to_value(super::kind_commands::intents_of(&operations)).unwrap(), "{command}");
    assert_eq!(commands::core_calls(command), Some(&["changes.apply:edit_office_object"][..]), "{command}");
    change["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|op| {
            assert_eq!(op["object_id"], "1", "{command}");
            op["edit"].clone()
        })
        .collect()
}

#[test]
fn cf_add_puts_the_new_rule_first_and_only_moves_it_when_rules_exist() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    let mut window = Window::open(&mut host, &id);
    let rule = json!({"priority": 1, "stop_if_true": false, "kind": {"type": "cell_is", "operator": "lessThan", "formulas": ["5"]}});
    let edits = send(&mut host, &mut window, &id, "workbook.cf_add", json!({"rule": rule}), (1, 1), (3, 1));
    assert_eq!(
        edits,
        vec![
            json!({"action": "add_conditional_format", "range": "A1:A3", "rule": rule}),
            json!({"action": "move_conditional_format", "priority": 2, "to": 1}),
        ]
    );

    let empty = host.create("xlsx", "Empty");
    let mut empty_window = Window::open(&mut host, &empty);
    let edits = send(&mut host, &mut empty_window, &empty, "workbook.cf_add", json!({"rule": rule}), (2, 2), (4, 2));
    assert_eq!(edits, vec![json!({"action": "add_conditional_format", "range": "B2:B4", "rule": rule})]);
}

#[test]
fn cf_move_delete_edit_and_clear_send_their_exact_edits() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    let mut window = Window::open(&mut host, &id);
    let rule = json!({"priority": 1, "stop_if_true": false, "kind": {"type": "cell_is", "operator": "lessThan", "formulas": ["5"]}});
    let edits = send(&mut host, &mut window, &id, "workbook.cf_move", json!({"priority": 1, "to": 2}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "move_conditional_format", "priority": 1, "to": 2})]);
    let edits = send(&mut host, &mut window, &id, "workbook.cf_delete", json!({"priority": 1}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "delete_conditional_format", "priority": 1})]);
    // cf_edit passes an explicit `range` through as the edit's optional range and omits it when not given.
    let edits = send(&mut host, &mut window, &id, "workbook.cf_edit", json!({"priority": 1, "range": "A1:B2", "rule": rule}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "edit_conditional_format", "priority": 1, "range": "A1:B2", "rule": rule})]);
    let edits = send(&mut host, &mut window, &id, "workbook.cf_edit", json!({"priority": 1, "rule": rule}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "edit_conditional_format", "priority": 1, "rule": rule})]);
    // The range given to a command overrides the selection.
    let edits = send(&mut host, &mut window, &id, "workbook.cf_clear", json!({}), (2, 1), (3, 1));
    assert_eq!(edits, vec![json!({"action": "clear_conditional_formats", "range": "A2:A3"})]);
    let edits = send(&mut host, &mut window, &id, "workbook.cf_clear", json!({"range": "C1:C9"}), (2, 1), (3, 1));
    assert_eq!(edits, vec![json!({"action": "clear_conditional_formats", "range": "C1:C9"})]);
}

#[test]
fn dv_set_and_clear_send_their_exact_edits_and_the_circles_only_switch_the_view() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    let mut window = Window::open(&mut host, &id);
    let rule = json!({
        "kind": {"type": "whole", "operator": "between", "formulas": ["1", "10"]},
        "ignore_blank": true, "in_cell_dropdown": true,
        "alert": {"style": "stop", "title": "", "text": "1부터 10까지"}
    });
    let edits = send(&mut host, &mut window, &id, "workbook.dv_set", json!({"rule": rule}), (2, 2), (3, 2));
    assert_eq!(edits, vec![json!({"action": "set_data_validation", "range": "B2:B3", "rule": rule})]);
    // The grid takes its next command only once the last change is read back, and a window reads it when it opens.
    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.dv_clear", json!({"range": "C1:C9"}), (2, 2), (2, 2));
    assert_eq!(edits, vec![json!({"action": "clear_data_validation", "range": "C1:C9"})]);

    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    let mark = window.calls.len();
    window.step(&mut host, "workbook.dv_circles", json!({})).unwrap();
    assert!(window.app.workbook_grids.get(&id).unwrap().show_invalid);
    window.step(&mut host, "workbook.dv_circles", json!({})).unwrap();
    assert!(!window.app.workbook_grids.get(&id).unwrap().show_invalid);
    assert!(!window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"));
}

#[test]
fn the_dialogs_open_and_the_data_tab_is_for_workbooks_only() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.step(&mut host, "workbook.cf_manage", json!({})).unwrap();
    assert_eq!(window.app.workbook_grids.get(&id).unwrap().cf_dialog, Some(CfDialog::Manager));
    window.step(&mut host, "workbook.cf_new", json!({})).unwrap();
    assert!(matches!(window.app.workbook_grids.get(&id).unwrap().cf_dialog, Some(CfDialog::Rule { .. })));
    window.step(&mut host, "workbook.dv_open", json!({})).unwrap();
    assert!(window.app.workbook_grids.get(&id).unwrap().dv_dialog.is_some());
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "data"})).unwrap();
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::Data);

    let deck = canvas_with_page(&mut host, "Deck");
    let mut deck_window = Window::open(&mut host, &deck);
    deck_window.draw(&mut host, 1.0);
    assert!(deck_window.step(&mut host, "nav.ribbon_tab", json!({"tab": "data"})).is_err());
}

#[test]
fn the_ribbon_presets_build_rules_the_engine_accepts() {
    for kind in [8, 7, 5] {
        let rule = preset_rule(kind);
        assert!(!rule.is_null(), "preset {kind}");
        serde_json::from_value::<WorkbookCfRule>(rule).unwrap_or_else(|error| panic!("preset {kind}: {error}"));
    }
    assert_eq!(preset_rule(8)["kind"]["type"], "data_bar");
    assert_eq!(preset_rule(7)["kind"]["type"], "color_scale");
    assert_eq!(preset_rule(5)["kind"]["type"], "duplicate");
}

#[test]
fn a_refused_entry_shows_its_message_in_the_grid_and_other_errors_do_not() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Validation");
    let rule = serde_json::from_value(json!({
        "kind": {"type": "whole", "operator": "between", "formulas": ["1", "10"]},
        "alert": {"style": "stop", "text": "1부터 10까지"}
    }))
    .unwrap();
    let edit = OfficeEdit::SetDataValidation { range: "A1:A3".into(), rule };
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit };
    let allowed = super::kind_commands::intents_of(std::slice::from_ref(&op));
    host.apply(&id, vec![op], allowed).unwrap();
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);

    window.app.workbook_grids.get_mut(&id).unwrap().set_pending_for_test(8);
    let other: Result<RpcPayload, DltError> = Err(DltError::new(ErrorCode::Unavailable, "no answer"));
    window.app.answer_workbook_edit(8, &other);
    assert_eq!(window.app.workbook_grids.get(&id).unwrap().message_alert, None);

    window.app.workbook_grids.get_mut(&id).unwrap().set_pending_for_test(9);
    let refused: Result<RpcPayload, DltError> = Err(DltError::new(ErrorCode::Unavailable, "entry refused by data validation: 1부터 10까지"));
    window.app.answer_workbook_edit(9, &refused);
    let alert = window.app.workbook_grids.get(&id).unwrap().message_alert.clone().expect("the refusal raises an alert");
    assert_eq!((alert.style, alert.message.as_str(), alert.needs_confirmation), (WorkbookAlertStyle::Stop, "1부터 10까지", false));
}

#[test]
fn a_data_bar_sends_its_options_as_a_set_edit_after_the_rule() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    let mut window = Window::open(&mut host, &id);
    let options = json!({"gradient": false, "border_color": "#1E78D2", "axis": "middle", "axis_color": null, "negative_fill_color": "#FF0000", "negative_border_color": null});
    // A new rule goes first: the add, the move from the last place and the options on priority 1.
    let edits = send(&mut host, &mut window, &id, "workbook.cf_add", json!({"rule": preset_rule(8), "bar_options": options}), (2, 2), (4, 2));
    assert_eq!(edits.len(), 3, "{edits:?}");
    assert_eq!(edits[0]["action"], "add_conditional_format");
    assert_eq!(edits[1]["action"], "move_conditional_format");
    assert_eq!((edits[2]["action"].clone(), edits[2]["priority"].clone()), (json!("set_data_bar_options"), json!(1)));
    assert_eq!(edits[2]["options"]["gradient"], false);
    assert_eq!(edits[2]["options"]["axis"], "middle");
    assert_eq!(edits[2]["options"]["border_color"], "#1E78D2");
    // An edited rule gets the options on its own priority; without options only the rule is sent.
    let edits = send(&mut host, &mut window, &id, "workbook.cf_edit", json!({"priority": 2, "range": "A1:A3", "rule": preset_rule(8), "bar_options": options}), (1, 1), (1, 1));
    assert_eq!(edits.len(), 2, "{edits:?}");
    assert_eq!((edits[1]["action"].clone(), edits[1]["priority"].clone()), (json!("set_data_bar_options"), json!(2)));
    let edits = send(&mut host, &mut window, &id, "workbook.cf_edit", json!({"priority": 2, "rule": preset_rule(8)}), (1, 1), (1, 1));
    assert_eq!(edits.len(), 1, "{edits:?}");
}

#[test]
fn the_data_tool_commands_open_and_run_their_exact_edits() {
    let mut host = Host::start();
    let id = workbook(&mut host);
    // Each dialog opens on the selection and sends no change.
    for dialog in ["dedupe", "sort", "subtotal", "text_to_columns", "outline_group", "outline_ungroup", "protect_sheet", "unprotect_sheet", "protect_workbook", "unprotect_workbook"] {
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let mark = window.calls.len();
        window.step(&mut host, "workbook.data_dialog_open", json!({"dialog": dialog})).unwrap();
        assert!(window.app.workbook_grids.get(&id).unwrap().data_tools.is_open(), "{dialog} opens");
        assert!(!window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"), "{dialog} sends no change");
    }

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.dedupe_run", json!({"range": "A1:C9", "columns": [1, 2], "header": true}), (2, 2), (2, 2));
    assert_eq!(edits, vec![json!({"action": "remove_duplicates", "range": "A1:C9", "columns": [1, 2], "header": true})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.sort_run", json!({"range": "A1:C9", "keys": [{"column": 2, "descending": true, "on": "values"}], "header": true}), (2, 2), (2, 2));
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["action"], "sort_range_keys");
    assert_eq!(edits[0]["range"], "A1:C9");
    assert_eq!(edits[0]["header"], true);
    assert_eq!(edits[0]["keys"][0]["column"], 2);
    assert_eq!(edits[0]["keys"][0]["descending"], true);
    assert_eq!(edits[0]["keys"][0]["on"], "values");

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.subtotal_run", json!({"range": "A1:C9", "group_column": 1, "function": "sum", "columns": [2, 3], "header": true}), (2, 2), (2, 2));
    assert_eq!(edits, vec![json!({"action": "subtotal", "range": "A1:C9", "group_column": 1, "function": "sum", "columns": [2, 3], "header": true})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.text_to_columns_run", json!({"range": "A1:A5", "split": {"kind": "fixed", "breaks": [3, 5]}}), (2, 2), (2, 2));
    assert_eq!(edits, vec![json!({"action": "text_to_columns", "range": "A1:A5", "split": {"kind": "fixed", "breaks": [3, 5]}})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.outline_group", json!({"range": "B2:B4", "axis": "rows"}), (2, 2), (4, 2));
    assert_eq!(edits, vec![json!({"action": "outline_group", "range": "B2:B4", "axis": "rows"})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.outline_group", json!({"range": "B2:B4", "axis": "rows", "ungroup": true}), (2, 2), (4, 2));
    assert_eq!(edits, vec![json!({"action": "outline_group", "range": "B2:B4", "axis": "rows", "ungroup": true})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.outline_levels", json!({"axis": "columns", "level": 2}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "outline_show_levels", "axis": "columns", "level": 2})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.protect_sheet_run", json!({"password": "pw", "allow": {"sort": true}}), (1, 1), (1, 1));
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["action"], "protect_sheet");
    assert_eq!(edits[0]["password"], "pw");
    assert_eq!(edits[0]["allow"]["sort"], true);
    assert_eq!(edits[0]["allow"]["select_locked_cells"], true);
    assert_eq!(edits[0]["allow"]["format_cells"], false);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.unprotect_sheet_run", json!({}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "unprotect_sheet"})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.protect_workbook_run", json!({"password": "pw", "structure": true}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "protect_workbook", "password": "pw", "structure": true, "windows": false})]);

    let mut window = Window::open(&mut host, &id);
    let edits = send(&mut host, &mut window, &id, "workbook.unprotect_workbook_run", json!({}), (1, 1), (1, 1));
    assert_eq!(edits, vec![json!({"action": "unprotect_workbook"})]);
}
