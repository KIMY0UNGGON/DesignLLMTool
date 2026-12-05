//! Host acceptance of the Data tab tools and of sheet and workbook protection (S2-0o). Each run command goes through the window and
//! the real host (the core pipeline, the xlsx engine and its content check). The host must accept the change, the change must allow
//! exactly the intents its operations need, and the effect must show: rows moved by an edit, rows and columns hidden by an outline,
//! or a lock that refuses an edit.

use crate::app::ribbon::Tab;
use crate::app::test_support::{canvas_with_page, Host, Window};
use designllm_contracts::{ArtifactBody, ErrorCode, Intent, OfficeEdit, Operation, SheetAllowances, Worksheet};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// The object id of the first sheet, as the window's commands address it.
const SHEET: &str = "1";

/// The run commands of the Data tab and of the protection in the Review tab. Each dialog sends one of them on OK.
/// `workbook.data_dialog_open` sends no change and is not listed.
const RUNS: [&str; 10] = [
    "workbook.dedupe_run",
    "workbook.sort_run",
    "workbook.subtotal_run",
    "workbook.text_to_columns_run",
    "workbook.outline_group",
    "workbook.outline_levels",
    "workbook.protect_sheet_run",
    "workbook.unprotect_sheet_run",
    "workbook.protect_workbook_run",
    "workbook.unprotect_workbook_run",
];

/// A sheet with the header 품목 and 수량 in A1:B1 and `rows` below it in columns A and B. Empty texts are left out.
fn fixture(host: &mut Host, rows: &[(&str, &str)]) -> String {
    let id = host.create("xlsx", "데이터");
    let mut texts = vec![("A1".to_owned(), "품목".to_owned()), ("B1".to_owned(), "수량".to_owned())];
    for (index, (item, quantity)) in rows.iter().enumerate() {
        texts.push((format!("A{}", index + 2), item.to_string()));
        texts.push((format!("B{}", index + 2), quantity.to_string()));
    }
    let operations = texts.iter().filter(|(_, text)| !text.is_empty()).map(|(cell, text)| set_text(cell, text)).collect();
    host.apply(&id, operations, [Intent::Content].into()).expect("the sheet's cells");
    id
}

fn set_text(cell: &str, text: &str) -> Operation {
    Operation::EditOfficeObject { object_id: SHEET.into(), edit: OfficeEdit::SetCellText { cell: cell.into(), text: text.into(), confirmed: false } }
}

/// What one run sent: the intents its change allows.
struct Sent {
    intents: BTreeSet<String>,
}

/// Runs `command` through the window on the workbook `id`. Returns what it sent, or why the window or the host refused it.
fn run(host: &mut Host, window: &mut Window, id: &str, command: &str, args: Value) -> Result<Sent, String> {
    // A draw first, as in the app: each command runs after the window has drawn the change before it.
    window.draw(host, 1.0);
    window.app.workbook_grids.get_mut(id).ok_or("the workbook has no grid")?.destination_for_test((2, 1), (2, 1));
    let mark = window.calls.len();
    window.step(host, command, args).map_err(|error| format!("the window refused it: {error}"))?;
    let sent: Vec<(Value, Value)> = window.calls[mark..]
        .iter()
        .filter(|(method, _, _)| method == "changes.apply")
        .map(|(_, params, answer)| (params.clone(), answer.clone()))
        .collect();
    let [(params, answer)] = sent.as_slice() else {
        return Err(format!("it sent {} changes, expected one", sent.len()));
    };
    if answer.is_null() {
        return Err(format!("the host refused the change: {}", window.message().unwrap_or_default()));
    }
    let intents = params["allowed_intents"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    Ok(Sent { intents })
}

/// Records a run that must be accepted, must allow exactly `intents`, and must show its effect (`effect`, described by `expected`).
fn judge(problems: &mut Vec<String>, command: &str, sent: &Result<Sent, String>, intents: &[&str], effect: bool, expected: &str) {
    match sent {
        Err(problem) => problems.push(format!("{command}: {problem}")),
        Ok(sent) => {
            let wanted: BTreeSet<String> = intents.iter().map(|intent| intent.to_string()).collect();
            if sent.intents != wanted {
                problems.push(format!("{command}: allowed_intents {:?}, expected {wanted:?}", sent.intents));
            }
            if !effect {
                problems.push(format!("{command}: the effect is not visible ({expected})"));
            }
        }
    }
}

/// The first sheet of the workbook as the host reports it now.
fn sheet_of(host: &mut Host, id: &str) -> Worksheet {
    let ArtifactBody::Workbook(mut sheets) = host.artifact(id).body else { panic!("a workbook") };
    sheets.remove(0)
}

fn input(sheet: &Worksheet, cell: &str) -> String {
    sheet.cells.get(cell).map(|found| found.input.clone()).unwrap_or_default()
}

#[test]
fn every_data_tool_and_protection_run_is_accepted_by_the_host() {
    let mut host = Host::start();
    let mut problems = Vec::new();
    let mut ran = BTreeSet::new();
    let sample = [("사과", "3"), ("배", "5"), ("사과", "3"), ("귤", "7")];
    let three = [("사과", "3"), ("배", "5"), ("귤", "7")];
    let sorted = [("사과", "3"), ("사과", "3"), ("배", "5"), ("귤", "7")];

    // Remove Duplicates: row 4 repeats row 2, so 귤 moves up into row 4 and row 5 is empty.
    let id = fixture(&mut host, &sample);
    let mut window = Window::open(&mut host, &id);
    let sent = run(&mut host, &mut window, &id, "workbook.dedupe_run", json!({"range": "A1:B5", "columns": [1, 2], "header": true}));
    let sheet = sheet_of(&mut host, &id);
    let moved = input(&sheet, "A4") == "귤" && input(&sheet, "A5").is_empty();
    // Remove Duplicates moves the rows, formats too, so it also needs design.
    judge(&mut problems, "workbook.dedupe_run", &sent, &["content", "data", "design"], moved, "A4 holds 귤 and A5 is empty");
    ran.insert("workbook.dedupe_run");

    // Sort: the largest quantity goes first, and the header row stays in place.
    let id = fixture(&mut host, &three);
    let mut window = Window::open(&mut host, &id);
    let sent = run(&mut host, &mut window, &id, "workbook.sort_run", json!({"range": "A1:B4", "keys": [{"column": 2, "descending": true, "on": "values"}], "header": true}));
    let sheet = sheet_of(&mut host, &id);
    let reordered = input(&sheet, "A2") == "귤" && input(&sheet, "B2") == "7";
    // A sort moves the formats of the rows too, so it also needs design.
    judge(&mut problems, "workbook.sort_run", &sent, &["content", "data", "design"], reordered, "A2 holds 귤 with 7");
    ran.insert("workbook.sort_run");

    // Subtotal: a SUBTOTAL formula after each item (three items) and one grand total.
    let id = fixture(&mut host, &sorted);
    let mut window = Window::open(&mut host, &id);
    let sent = run(&mut host, &mut window, &id, "workbook.subtotal_run", json!({"range": "A1:B5", "group_column": 1, "function": "sum", "columns": [2], "header": true}));
    let sheet = sheet_of(&mut host, &id);
    let formulas = sheet.cells.values().filter(|cell| cell.input.starts_with("=SUBTOTAL(9,")).count();
    // Subtotal is a data tool. It writes formulas (content) and outline levels (design).
    judge(&mut problems, "workbook.subtotal_run", &sent, &["content", "data", "design"], formulas == 4, "three item subtotals and a grand total");
    ran.insert("workbook.subtotal_run");

    // Text to Columns: 사과,3 in A2 splits into 사과 in A2 and 3 in B2.
    let id = fixture(&mut host, &[("사과,3", ""), ("배,5", "")]);
    let mut window = Window::open(&mut host, &id);
    let split = json!({"kind": "delimited", "tab": false, "semicolon": false, "comma": true, "space": false, "other": null, "consecutive": false, "qualifier": null});
    let sent = run(&mut host, &mut window, &id, "workbook.text_to_columns_run", json!({"range": "A2:A3", "split": split}));
    let sheet = sheet_of(&mut host, &id);
    let split_done = input(&sheet, "A2") == "사과" && input(&sheet, "B2") == "3";
    // Text to Columns sets the number format of each cell it fills, so it also needs design.
    judge(&mut problems, "workbook.text_to_columns_run", &sent, &["content", "data", "design"], split_done, "A2 holds 사과 and B2 holds 3");
    ran.insert("workbook.text_to_columns_run");

    // Outline of rows 2 and 3: level 1 hides them, level 2 shows them, and ungrouping removes their level.
    let id = fixture(&mut host, &three);
    let mut window = Window::open(&mut host, &id);
    let grouped = run(&mut host, &mut window, &id, "workbook.outline_group", json!({"range": "A2:B3", "axis": "rows"}));
    let level_one = run(&mut host, &mut window, &id, "workbook.outline_levels", json!({"axis": "rows", "level": 1}));
    let hidden = sheet_of(&mut host, &id).hidden_rows == BTreeSet::from([2, 3]);
    judge(&mut problems, "workbook.outline_group", &grouped, &["design"], hidden, "rows 2 and 3 are hidden at level 1");
    judge(&mut problems, "workbook.outline_levels", &level_one, &["design"], hidden, "rows 2 and 3 are hidden at level 1");
    ran.insert("workbook.outline_group");
    ran.insert("workbook.outline_levels");
    let level_two = run(&mut host, &mut window, &id, "workbook.outline_levels", json!({"axis": "rows", "level": 2}));
    let shown = sheet_of(&mut host, &id).hidden_rows.is_empty();
    judge(&mut problems, "workbook.outline_levels", &level_two, &["design"], shown, "no row is hidden at level 2");
    let ungrouped = run(&mut host, &mut window, &id, "workbook.outline_group", json!({"range": "A2:B3", "axis": "rows", "ungroup": true}));
    let level_one_again = run(&mut host, &mut window, &id, "workbook.outline_levels", json!({"axis": "rows", "level": 1}));
    let no_level = sheet_of(&mut host, &id).hidden_rows.is_empty();
    judge(&mut problems, "workbook.outline_group", &ungrouped, &["design"], no_level, "no row has an outline level left");
    judge(&mut problems, "workbook.outline_levels", &level_one_again, &["design"], no_level, "no row has an outline level left");

    // Outline of columns A and B: level 1 hides them.
    let id = fixture(&mut host, &three);
    let mut window = Window::open(&mut host, &id);
    let grouped = run(&mut host, &mut window, &id, "workbook.outline_group", json!({"range": "A1:B4", "axis": "columns"}));
    let level_one = run(&mut host, &mut window, &id, "workbook.outline_levels", json!({"axis": "columns", "level": 1}));
    let sheet = sheet_of(&mut host, &id);
    let columns_hidden = (1..=2).all(|column| sheet.column_widths.iter().any(|width| width.hidden && width.min <= column && column <= width.max));
    judge(&mut problems, "workbook.outline_group", &grouped, &["design"], columns_hidden, "columns A and B are hidden at level 1");
    judge(&mut problems, "workbook.outline_levels", &level_one, &["design"], columns_hidden, "columns A and B are hidden at level 1");

    // Protect Sheet locks the cells. A wrong password does not unprotect the sheet; the right one does.
    let id = fixture(&mut host, &three);
    let mut window = Window::open(&mut host, &id);
    let protected = run(&mut host, &mut window, &id, "workbook.protect_sheet_run", json!({"password": "pw", "allow": SheetAllowances::default()}));
    let locked = host.apply(&id, vec![set_text("A2", "x")], [Intent::Content].into());
    let is_locked = matches!(&locked, Err(error) if error.code == ErrorCode::UnsupportedOperation);
    judge(&mut problems, "workbook.protect_sheet_run", &protected, &["design"], is_locked, "A2 refuses an edit");
    ran.insert("workbook.protect_sheet_run");
    if run(&mut host, &mut window, &id, "workbook.unprotect_sheet_run", json!({"password": "wrong"})).is_ok() {
        problems.push("workbook.unprotect_sheet_run: a wrong password unprotected the sheet".to_owned());
    }
    let unprotected = run(&mut host, &mut window, &id, "workbook.unprotect_sheet_run", json!({"password": "pw"}));
    let editable = host.apply(&id, vec![set_text("A2", "x")], [Intent::Content].into()).is_ok();
    judge(&mut problems, "workbook.unprotect_sheet_run", &unprotected, &["design"], editable, "A2 takes an edit again");
    ran.insert("workbook.unprotect_sheet_run");

    // Protect Workbook: a second protect is refused while it is on; Unprotect Workbook turns it off, and a second one is refused.
    let id = fixture(&mut host, &three);
    let mut window = Window::open(&mut host, &id);
    let protect = json!({"password": "pw", "structure": true, "windows": false});
    let protected = run(&mut host, &mut window, &id, "workbook.protect_workbook_run", protect.clone());
    let again = run(&mut host, &mut window, &id, "workbook.protect_workbook_run", protect);
    judge(&mut problems, "workbook.protect_workbook_run", &protected, &["design"], again.is_err(), "a second protect is refused");
    ran.insert("workbook.protect_workbook_run");
    let unprotected = run(&mut host, &mut window, &id, "workbook.unprotect_workbook_run", json!({"password": "pw"}));
    let once_more = run(&mut host, &mut window, &id, "workbook.unprotect_workbook_run", json!({"password": "pw"}));
    judge(&mut problems, "workbook.unprotect_workbook_run", &unprotected, &["design"], once_more.is_err(), "a second unprotect is refused");
    ran.insert("workbook.unprotect_workbook_run");

    let required: BTreeSet<&str> = RUNS.into_iter().collect();
    assert_eq!(ran, required, "every data tool and protection run has an acceptance case");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_review_tab_opens_on_a_workbook_and_is_refused_on_a_document_without_one() {
    let mut host = Host::start();
    let id = fixture(&mut host, &[]);
    let mut window = Window::open(&mut host, &id);
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "review"})).expect("the review tab opens on a workbook");
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::Review);
    let deck = canvas_with_page(&mut host, "Deck");
    let mut deck_window = Window::open(&mut host, &deck);
    deck_window.draw(&mut host, 1.0);
    assert!(deck_window.step(&mut host, "nav.ribbon_tab", json!({"tab": "review"})).is_err(), "a canvas has no review tab");
}
