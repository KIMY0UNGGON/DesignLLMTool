//! Workbook cell commands run right after a sheet rename, before the window has drawn it. The cell commands used to wait for that
//! redraw; now they wait only for the host to have the change (`x5g_cells_ready`). Each command family has one case, and each
//! case checks the intents of the change the command sends.

use crate::app::test_support::{Host, Window};
use serde_json::{json, Value};

/// A workbook window with its active cell on `cell`, right after a sheet rename that the window has not drawn yet.
fn window_after_rename(cell: (u32, u32)) -> (Host, Window, String) {
    let mut host = Host::start();
    let id = host.create("xlsx", "시트");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test(cell, cell);
    window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
    // No draw here: the window has not drawn the renamed sheet yet.
    (host, window, id)
}

/// The intents, sorted, of the one change that `window` sent since `mark`. Errors when it sent no single change or the host refused it.
fn intents_sent_since(window: &Window, mark: usize) -> Result<Vec<String>, String> {
    let sent: Vec<&(String, Value, Value)> = window.calls[mark..].iter().filter(|(method, _, _)| method == "changes.apply").collect();
    let [(_, params, answer)] = sent.as_slice() else {
        return Err(format!("it sent {} changes, expected one", sent.len()));
    };
    if answer.is_null() {
        return Err(format!("the host refused the change: {}", window.message().unwrap_or_default()));
    }
    let mut intents: Vec<String> = params["allowed_intents"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    intents.sort();
    Ok(intents)
}

/// Runs `command` on `cell` right after the rename and returns the intents of the change it sent, or why it was refused.
fn run_after_rename(cell: (u32, u32), command: &str, args: Value) -> Result<Vec<String>, String> {
    let (mut host, mut window, _) = window_after_rename(cell);
    let mark = window.calls.len();
    window.step(&mut host, command, args).map_err(|error| format!("the window refused {command}: {error}"))?;
    intents_sent_since(&window, mark)
}

#[test]
fn a_paste_of_values_right_after_a_sheet_rename_needs_only_contents() {
    let (mut host, mut window, id) = window_after_rename((1, 1));
    window.step(&mut host, "workbook.copy", json!({})).expect("the copy runs right after the rename");
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 1), (2, 1));
    let mark = window.calls.len();
    window.step(&mut host, "workbook.paste_values", json!({})).expect("the paste runs right after the rename");
    assert_eq!(intents_sent_since(&window, mark), Ok(vec!["content".to_owned()]), "pasting values writes contents only");
}

#[test]
fn a_border_command_right_after_a_sheet_rename_needs_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.border_all", json!({})), Ok(vec!["design".to_owned()]));
}

#[test]
fn an_indent_command_right_after_a_sheet_rename_needs_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.indent_increase", json!({})), Ok(vec!["design".to_owned()]));
}

#[test]
fn a_clear_all_command_right_after_a_sheet_rename_needs_contents_and_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.clear_all", json!({})), Ok(vec!["content".to_owned(), "design".to_owned()]));
}

#[test]
fn a_number_format_command_right_after_a_sheet_rename_needs_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.percent_style", json!({})), Ok(vec!["design".to_owned()]));
}

#[test]
fn a_font_command_right_after_a_sheet_rename_needs_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.bold", json!({})), Ok(vec!["design".to_owned()]));
}

#[test]
fn an_alignment_command_right_after_a_sheet_rename_needs_design() {
    assert_eq!(run_after_rename((2, 2), "workbook.align_center", json!({})), Ok(vec!["design".to_owned()]));
}

#[test]
fn an_insert_command_right_after_a_sheet_rename_needs_contents() {
    assert_eq!(run_after_rename((2, 2), "workbook.insert_rows", json!({})), Ok(vec!["content".to_owned()]));
}
