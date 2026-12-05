//! Host acceptance of the table and cell-style commands (X5-G). Each command runs through the window and the real host (the core
//! pipeline, the xlsx engine and its content check). The host must accept the change that each command sends, so a change whose
//! intents do not cover the cell contents it writes fails here.

use crate::app::test_support::{Host, Window};
use designllm_contracts::{ArtifactBody, ErrorCode, Intent, OfficeEdit, Operation};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// One-based (row, column).
type Cell = (u32, u32);

/// The object id of the first sheet, as the window's commands address it.
const SHEET: &str = "1";

/// A workbook with the table `Sales` on A2:C4 (header row 2, two data rows) and `=SUM(Sales[단가])` in E1.
fn fixture(host: &mut Host) -> String {
    let id = host.create("xlsx", "표");
    let set = |cell: &str, text: &str| Operation::EditOfficeObject {
        object_id: SHEET.into(),
        edit: OfficeEdit::SetCellText { cell: cell.into(), text: text.into(), confirmed: false },
    };
    let cells = [("A2", "품목"), ("B2", "단가"), ("C2", "금액"), ("A3", "사과"), ("B3", "100"), ("C3", "200"), ("A4", "배"), ("B4", "150"), ("C4", "300")];
    host.apply(&id, cells.iter().map(|(cell, text)| set(cell, text)).collect(), [Intent::Content].into()).expect("the cells");
    let table = OfficeEdit::CreateTable { range: "A2:C4".into(), name: Some("Sales".into()), header: true, style: Some("TableStyleMedium2".into()) };
    host.apply(&id, vec![Operation::EditOfficeObject { object_id: SHEET.into(), edit: table }], [Intent::Data, Intent::Content].into()).expect("the table");
    host.apply(&id, vec![set("E1", "=SUM(Sales[단가])")], [Intent::Content].into()).expect("the formula");
    id
}

/// Runs `command` through the window with `active` as the active cell and `far` as the other corner of the selection. Returns
/// the operations of the one change it sent, or why it was refused by the window or by the host.
fn run(host: &mut Host, window: &mut Window, id: &str, command: &str, args: Value, active: Cell, far: Cell) -> Result<Vec<Value>, String> {
    // A draw first, as in the app: each command runs after the window has drawn the change before it.
    window.draw(host, 1.0);
    window.app.workbook_grids.get_mut(id).ok_or("the workbook has no grid")?.destination_for_test(active, far);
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
    Ok(params["operations"].as_array().cloned().unwrap_or_default())
}

/// The table commands in the order the test runs them. Each step works on the table the steps before it left; the active cell
/// (B3) stays inside the table in every state, and the last step converts the table to a range.
fn table_steps() -> Vec<(&'static str, Value, Cell, Cell)> {
    let inside: Cell = (3, 2);
    vec![
        // The header row: its cells are cleared (contents) and written again; the filter buttons turn the header row on.
        ("workbook.table_header", json!({"on": false}), inside, inside),
        ("workbook.table_header", json!({"on": true}), inside, inside),
        ("workbook.table_filter", json!({"on": false}), inside, inside),
        ("workbook.table_header", json!({"on": false}), inside, inside),
        ("workbook.table_filter", json!({"on": true}), inside, inside),
        // The totals row: its label, and the SUBTOTAL formula of a column.
        ("workbook.table_totals", json!({"on": true}), inside, inside),
        ("workbook.table_total_function", json!({"column": 1, "function": "sum"}), inside, inside),
        ("workbook.table_total_function", json!({"column": 1, "function": "none"}), inside, inside),
        ("workbook.table_totals", json!({"on": false}), inside, inside),
        // The style options and the style: formats only.
        ("workbook.table_banded_rows", json!({"on": false}), inside, inside),
        ("workbook.table_banded_columns", json!({"on": true}), inside, inside),
        ("workbook.table_first_column", json!({"on": true}), inside, inside),
        ("workbook.table_last_column", json!({"on": true}), inside, inside),
        ("workbook.table_style", json!({"style": "TableStyleDark2"}), inside, inside),
        // Resizing adds a header cell; renaming rewrites the formula that uses the table.
        ("workbook.table_resize", json!({"range": "A2:D5"}), inside, inside),
        ("workbook.table_rename", json!({"name": "판매"}), inside, inside),
        // A selection outside every table creates one (its header cells are written).
        ("workbook.table_style", json!({"style": "TableStyleMedium5"}), (10, 5), (12, 6)),
        // Converting rewrites the formula's structured reference to A1.
        ("workbook.table_to_range", json!({}), inside, inside),
    ]
}

#[test]
fn every_table_command_is_accepted_by_the_host() {
    let mut host = Host::start();
    let id = fixture(&mut host);
    let mut window = Window::open(&mut host, &id);
    let mut problems = Vec::new();
    let mut ran = BTreeSet::new();
    for (command, args, active, far) in table_steps() {
        ran.insert(command);
        if let Err(problem) = run(&mut host, &mut window, &id, command, args, active, far) {
            problems.push(format!("{command}: {problem}"));
        }
    }
    // The 스타일 dialog opens and sends nothing until 확인.
    ran.insert("workbook.cell_style_dialog");
    window.draw(&mut host, 1.0);
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((3, 2), (3, 2));
    let mark = window.calls.len();
    match window.step(&mut host, "workbook.cell_style_dialog", json!({})) {
        Ok(()) if window.calls[mark..].iter().all(|(method, _, _)| method != "changes.apply") => {}
        Ok(()) => problems.push("workbook.cell_style_dialog: it sent a change before 확인".into()),
        Err(error) => problems.push(format!("workbook.cell_style_dialog: {error}")),
    }
    let required: BTreeSet<&str> = super::IDS.iter().copied().filter(|name| name.starts_with("workbook.table_") || *name == "workbook.cell_style_dialog").collect();
    assert_eq!(ran, required, "every table command and the style dialog have an acceptance case");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_cell_style_command_is_accepted_by_the_host() {
    let mut host = Host::start();
    let id = fixture(&mut host);
    let mut window = Window::open(&mut host, &id);
    let mut problems = Vec::new();
    let mut ran = BTreeSet::new();
    // A new style from the active cell, its change, its use on a range, a copy and a removal.
    let (cell, range_far): (Cell, Cell) = ((3, 2), (4, 3));
    for (command, args, far) in [
        ("workbook.cell_style_new", json!({"name": "강조"}), cell),
        ("workbook.cell_style_modify", json!({"name": "강조"}), cell),
        ("workbook.cell_style_apply", json!({"name": "강조"}), range_far),
        ("workbook.cell_style_duplicate", json!({"name": "강조"}), cell),
        ("workbook.cell_style_delete", json!({"name": "강조 2"}), cell),
    ] {
        ran.insert(command);
        if let Err(problem) = run(&mut host, &mut window, &id, command, args, cell, far) {
            problems.push(format!("{command}: {problem}"));
        }
    }
    let required: BTreeSet<&str> = super::IDS.iter().copied().filter(|name| name.starts_with("workbook.cell_style_") && *name != "workbook.cell_style_dialog").collect();
    assert_eq!(ran, required, "every cell style command has an acceptance case");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn an_x5g_command_runs_right_after_a_sheet_rename_without_a_redraw() {
    let mut host = Host::start();
    let id = host.create("xlsx", "시트");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
    window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
    // No draw here: the window has not drawn the renamed sheet yet.
    let mark = window.calls.len();
    window.step(&mut host, "workbook.view_gridlines", json!({})).expect("an X5-G command runs right after the rename");
    assert!(
        window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()),
        "the host accepts the grid lines change"
    );
    let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("a workbook") };
    assert_eq!(sheets[0].name, "이름");
}

#[test]
fn the_host_refuses_cell_contents_that_the_change_does_not_allow() {
    let mut host = Host::start();
    let id = fixture(&mut host);
    let header_off = Operation::EditOfficeObject { object_id: SHEET.into(), edit: OfficeEdit::SetTableHeaderRow { name: "Sales".into(), visible: false } };
    let refused = host.apply(&id, vec![header_off.clone()], [Intent::Design].into()).expect_err("the header cells are contents");
    assert_eq!(refused.code, ErrorCode::ContentLocked);
    let table = OfficeEdit::CreateTable { range: "E10:F12".into(), name: None, header: true, style: None };
    let refused = host
        .apply(&id, vec![Operation::EditOfficeObject { object_id: SHEET.into(), edit: table }], [Intent::Data, Intent::Design].into())
        .expect_err("the new header cells are contents");
    assert_eq!(refused.code, ErrorCode::ContentLocked);
    host.apply(&id, vec![header_off], [Intent::Design, Intent::Content].into()).expect("with Content the change is accepted");
}
