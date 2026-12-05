//! Tests of the workbook page layout (X5-E): the edit each page command builds, the change it sends, the print preview's page
//! count against the engine's own layout, and the page-break preview switch.

use super::ribbon::Tab;
use super::test_support::{Host, Window};
use super::workbook::page::{page_edits, PageSelection};
use crate::commands;
use designllm_contracts::{ArtifactBody, Intent, OfficeEdit, Operation, WorkbookPageSetup};
use serde_json::{json, Value};

/// The page layout commands. The ones that change the sheet are checked in `page_commands_send_one_design_change_each`; the
/// two views in their own tests.
const PAGE_COMMANDS: [&str; 16] = [
    "workbook.page_margins",
    "workbook.page_orientation",
    "workbook.page_size",
    "workbook.page_print_area",
    "workbook.page_print_area_clear",
    "workbook.page_print_titles",
    "workbook.page_print_titles_clear",
    "workbook.page_break_insert",
    "workbook.page_break_remove",
    "workbook.page_break_reset",
    "workbook.page_scale",
    "workbook.page_fit",
    "workbook.page_print_gridlines",
    "workbook.page_print_headings",
    "workbook.page_preview",
    "workbook.page_break_preview",
];

fn cell(row: u32, col: u32) -> PageSelection {
    PageSelection { row, col, top: row, left: col, bottom: row, right: col }
}

/// The one page setup a command builds, or the failure it reports.
fn setup_of(edits: Result<Vec<OfficeEdit>, String>) -> WorkbookPageSetup {
    match edits.expect("the command builds an edit").as_slice() {
        [OfficeEdit::SetPageSetup { setup }] => setup.clone(),
        _ => panic!("expected one set_page_setup"),
    }
}

#[test]
fn margin_preset_and_single_margins_change_only_their_own_fields() {
    let mut current = WorkbookPageSetup::default();
    current.orientation = "landscape".into();
    current.print_area = Some("A1:C3".into());
    current.margins.right = 2.0;
    let preset = setup_of(page_edits("workbook.page_margins", &json!({"preset": "wide"}), &current, None));
    assert_eq!((preset.margins.left, preset.margins.header), (1.0, 0.5));
    assert_eq!(preset.margins.right, 1.0);
    assert_eq!(preset.orientation, "landscape");
    assert_eq!(preset.print_area.as_deref(), Some("A1:C3"));
    let single = setup_of(page_edits("workbook.page_margins", &json!({"left": 1.25, "center_horizontally": true}), &current, None));
    assert_eq!(single.margins.left, 1.25);
    assert_eq!(single.margins.right, 2.0);
    assert!(single.center_horizontally);
    for args in [json!({}), json!({"left": 11}), json!({"top": "x"}), json!({"preset": "tall"})] {
        assert!(page_edits("workbook.page_margins", &args, &current, None).is_err(), "{args}");
    }
}

#[test]
fn orientation_size_scale_and_fit_reject_values_outside_their_ranges() {
    let current = WorkbookPageSetup { scale: 100, ..WorkbookPageSetup::default() };
    assert_eq!(setup_of(page_edits("workbook.page_orientation", &json!({"orientation": "landscape"}), &current, None)).orientation, "landscape");
    assert!(page_edits("workbook.page_orientation", &json!({"orientation": "diagonal"}), &current, None).is_err());
    assert_eq!(setup_of(page_edits("workbook.page_size", &json!({"paper_size": 9}), &current, None)).paper_size, 9);
    assert!(page_edits("workbook.page_size", &json!({"paper_size": 2}), &current, None).is_err());
    let scaled = WorkbookPageSetup { fit_to_page: true, ..current.clone() };
    let scaled = setup_of(page_edits("workbook.page_scale", &json!({"percent": 80}), &scaled, None));
    assert_eq!((scaled.scale, scaled.fit_to_page), (80, false));
    for percent in [5, 401] {
        assert!(page_edits("workbook.page_scale", &json!({"percent": percent}), &current, None).is_err());
    }
    let fitted = setup_of(page_edits("workbook.page_fit", &json!({"width": 1, "height": 0}), &current, None));
    assert_eq!((fitted.fit_to_page, fitted.fit_to_width, fitted.fit_to_height), (true, 1, 0));
    assert!(page_edits("workbook.page_fit", &json!({"width": 0, "height": 0}), &current, None).is_err());
    assert!(page_edits("workbook.page_fit", &json!({"height": 1000}), &current, None).is_err());
}

#[test]
fn print_area_and_titles_come_from_the_selection_and_keep_the_other_side() {
    let current = WorkbookPageSetup { print_title_columns: Some("A:A".into()), ..WorkbookPageSetup::default() };
    let block = PageSelection { row: 2, col: 2, top: 2, left: 2, bottom: 9, right: 4 };
    match page_edits("workbook.page_print_area", &json!({}), &current, Some(block)).expect("print area").as_slice() {
        [OfficeEdit::SetPrintArea { range }] => assert_eq!(range.as_deref(), Some("B2:D9")),
        _ => panic!("set_print_area"),
    }
    assert!(page_edits("workbook.page_print_area", &json!({}), &current, None).is_err());
    match page_edits("workbook.page_print_titles", &json!({"target": "rows"}), &current, Some(block)).expect("titles").as_slice() {
        [OfficeEdit::SetPrintTitles { rows, columns }] => {
            assert_eq!(rows.as_deref(), Some("2:9"));
            assert_eq!(columns.as_deref(), Some("A:A"));
        }
        _ => panic!("set_print_titles"),
    }
    match page_edits("workbook.page_print_titles_clear", &json!({"target": "rows"}), &current, None).expect("clear rows").as_slice() {
        [OfficeEdit::SetPrintTitles { rows, columns }] => {
            assert!(rows.is_none());
            assert_eq!(columns.as_deref(), Some("A:A"));
        }
        _ => panic!("set_print_titles"),
    }
    assert!(matches!(
        page_edits("workbook.page_print_area_clear", &json!({}), &current, None).expect("clear area").as_slice(),
        [OfficeEdit::SetPrintArea { range: None }]
    ));
}

#[test]
fn page_breaks_need_a_row_or_column_past_the_first_and_an_existing_break_to_remove() {
    let current = WorkbookPageSetup { row_breaks: vec![5], column_breaks: vec![4], ..WorkbookPageSetup::default() };
    match page_edits("workbook.page_break_insert", &json!({"axis": "row"}), &current, Some(cell(5, 2))).expect("row break").as_slice() {
        [OfficeEdit::InsertPageBreak { row: Some(5), column: None }] => {}
        _ => panic!("insert_page_break row"),
    }
    match page_edits("workbook.page_break_insert", &json!({"axis": "column"}), &current, Some(cell(2, 6))).expect("column break").as_slice() {
        [OfficeEdit::InsertPageBreak { row: None, column: Some(6) }] => {}
        _ => panic!("insert_page_break column"),
    }
    assert!(page_edits("workbook.page_break_insert", &json!({"axis": "row"}), &current, Some(cell(1, 2))).is_err());
    assert!(page_edits("workbook.page_break_remove", &json!({"axis": "row"}), &current, Some(cell(6, 2))).is_err());
    match page_edits("workbook.page_break_remove", &json!({"axis": "column"}), &current, Some(cell(2, 4))).expect("remove").as_slice() {
        [OfficeEdit::RemovePageBreak { row: None, column: Some(4) }] => {}
        _ => panic!("remove_page_break column"),
    }
    let reset = setup_of(page_edits("workbook.page_break_reset", &json!({}), &current, None));
    assert!(reset.row_breaks.is_empty() && reset.column_breaks.is_empty());
}

#[test]
fn print_switches_need_an_explicit_on_value_and_unknown_commands_are_refused() {
    let current = WorkbookPageSetup::default();
    assert!(setup_of(page_edits("workbook.page_print_gridlines", &json!({"on": true}), &current, None)).print_gridlines);
    let headings = WorkbookPageSetup { print_headings: true, ..current.clone() };
    assert!(!setup_of(page_edits("workbook.page_print_headings", &json!({"on": false}), &headings, None)).print_headings);
    assert!(page_edits("workbook.page_print_gridlines", &json!({}), &current, None).is_err());
    assert!(page_edits("workbook.page_unknown", &json!({}), &current, None).is_err());
}

#[test]
fn page_command_schemas_are_objects_and_every_page_command_is_registered() {
    for id in PAGE_COMMANDS {
        let spec = commands::find(id).unwrap_or_else(|| panic!("{id} is not registered"));
        assert!(commands::available(id), "{id}");
        let schema: Value = serde_json::from_str(spec.args).unwrap_or_else(|error| panic!("{id}: {error}"));
        assert_eq!(schema["type"], "object", "{id}");
    }
}

/// Runs a page command with `active` as the active cell and `far` as the other corner of the selection, and returns the edit it
/// sent. The command must send one change set to the sheet with the call its registry entry declares.
fn send(host: &mut Host, window: &mut Window, id: &str, command: &str, args: Value, active: (u32, u32), far: (u32, u32)) -> Value {
    // A draw first: the last change must be confirmed (the grid clears `confirmed` on a draw) before the next command runs.
    window.draw(host, 1.0);
    window.app.workbook_grids.get_mut(id).unwrap().destination_for_test(active, far);
    let mark = window.calls.len();
    window.step(host, command, args).unwrap();
    let change = window.calls[mark..].iter().find(|(method, _, _)| method == "changes.apply").unwrap_or_else(|| panic!("{command} sends no change")).1.clone();
    assert_eq!(change["operations"][0]["object_id"], "1", "{command}");
    assert_eq!(commands::core_calls(command), Some(&["changes.apply:edit_office_object"][..]), "{command}");
    change["operations"][0]["edit"].clone()
}

#[test]
fn page_commands_send_one_design_change_each_with_their_declared_call() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Page layout");
    let breaks = vec![
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::InsertPageBreak { row: Some(5), column: None } },
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::InsertPageBreak { row: None, column: Some(4) } },
    ];
    host.apply(&id, breaks, [Intent::Design].into()).unwrap();
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);

    let edit = send(&mut host, &mut window, &id, "workbook.page_margins", json!({"preset": "narrow"}), (2, 2), (2, 2));
    assert_eq!(edit["action"], "set_page_setup");
    assert_eq!(edit["setup"]["margins"]["left"], 0.25);
    let edit = send(&mut host, &mut window, &id, "workbook.page_orientation", json!({"orientation": "landscape"}), (2, 2), (2, 2));
    assert_eq!(edit["setup"]["orientation"], "landscape");
    let edit = send(&mut host, &mut window, &id, "workbook.page_size", json!({"paper_size": 9}), (2, 2), (2, 2));
    assert_eq!(edit["setup"]["paper_size"], 9);
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_area", json!({}), (2, 2), (3, 4));
    assert_eq!((edit["action"].as_str(), edit["range"].as_str()), (Some("set_print_area"), Some("B2:D3")));
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_area_clear", json!({}), (2, 2), (2, 2));
    assert_eq!((edit["action"].as_str(), edit.get("range").is_none()), (Some("set_print_area"), true));
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_titles", json!({"target": "rows"}), (2, 2), (3, 4));
    assert_eq!((edit["action"].as_str(), edit["rows"].as_str()), (Some("set_print_titles"), Some("2:3")));
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_titles_clear", json!({"target": "both"}), (2, 2), (2, 2));
    assert_eq!((edit["action"].as_str(), edit.get("rows").is_none(), edit.get("columns").is_none()), (Some("set_print_titles"), true, true));
    let edit = send(&mut host, &mut window, &id, "workbook.page_break_insert", json!({"axis": "row"}), (5, 2), (5, 2));
    assert_eq!((edit["action"].as_str(), edit["row"].as_u64()), (Some("insert_page_break"), Some(5)));
    let edit = send(&mut host, &mut window, &id, "workbook.page_break_remove", json!({"axis": "column"}), (2, 4), (2, 4));
    assert_eq!((edit["action"].as_str(), edit["column"].as_u64()), (Some("remove_page_break"), Some(4)));
    let edit = send(&mut host, &mut window, &id, "workbook.page_break_reset", json!({}), (2, 2), (2, 2));
    assert_eq!(edit["action"], "set_page_setup");
    assert_eq!(edit["setup"]["row_breaks"], json!([]));
    let edit = send(&mut host, &mut window, &id, "workbook.page_scale", json!({"percent": 80}), (2, 2), (2, 2));
    assert_eq!((edit["setup"]["scale"].as_u64(), edit["setup"]["fit_to_page"].as_bool()), (Some(80), Some(false)));
    let edit = send(&mut host, &mut window, &id, "workbook.page_fit", json!({"width": 1, "height": 0}), (2, 2), (2, 2));
    assert_eq!((edit["setup"]["fit_to_page"].as_bool(), edit["setup"]["fit_to_width"].as_u64()), (Some(true), Some(1)));
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_gridlines", json!({"on": true}), (2, 2), (2, 2));
    assert_eq!(edit["setup"]["print_gridlines"], true);
    let edit = send(&mut host, &mut window, &id, "workbook.page_print_headings", json!({"on": true}), (2, 2), (2, 2));
    assert_eq!(edit["setup"]["print_headings"], true);
    assert!(window.app.invoke("workbook.page_margins", json!({})).is_err());
}

#[test]
fn page_setup_keeps_the_print_area_and_titles_the_sheet_already_has() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Carry");
    let areas = vec![
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SetPrintArea { range: Some("B2:C3".into()) } },
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SetPrintTitles { rows: Some("1:1".into()), columns: None } },
    ];
    host.apply(&id, areas, [Intent::Design].into()).unwrap();
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    let edit = send(&mut host, &mut window, &id, "workbook.page_orientation", json!({"orientation": "landscape"}), (1, 1), (1, 1));
    assert_eq!(edit["setup"]["print_area"], "B2:C3");
    assert_eq!(edit["setup"]["print_title_rows"], "1:1");
}

#[test]
fn page_break_preview_switch_is_a_view_with_no_change() {
    let mut host = Host::start();
    let id = host.create("xlsx", "View");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    let mark = window.calls.len();
    window.step(&mut host, "workbook.page_break_preview", json!({"on": true})).unwrap();
    assert!(window.app.workbook_grids.get(&id).unwrap().page.break_preview);
    assert!(!window.calls[mark..].iter().any(|(method, _, _)| method == "changes.apply"));
    assert_eq!(commands::core_calls("workbook.page_break_preview"), Some(&[][..]));
    window.step(&mut host, "workbook.page_break_preview", json!({"on": false})).unwrap();
    assert!(!window.app.workbook_grids.get(&id).unwrap().page.break_preview);
    assert!(window.app.invoke("workbook.page_break_preview", json!({})).is_err());
}

/// A one-column sheet of 120 rows with a manual break before row 41: several printed pages in one column strip.
fn paged_workbook(host: &mut Host) -> String {
    let id = host.create("xlsx", "Preview");
    let mut edits: Vec<Operation> = (1..=120).map(|row| Operation::SetText { node_id: format!("1!A{row}"), text: format!("row {row}") }).collect();
    edits.push(Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::InsertPageBreak { row: Some(41), column: None } });
    host.apply(&id, edits, [Intent::Content, Intent::Design].into()).unwrap();
    id
}

#[test]
fn print_preview_pages_match_the_engine_layout_of_the_same_sheet() {
    let mut host = Host::start();
    let id = paged_workbook(&mut host);
    let mut window = Window::open_with_previews(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.step(&mut host, "workbook.page_preview", json!({})).unwrap();
    let preview = window.app.workbook_grids.get(&id).unwrap().page.preview.clone().expect("the preview window is open");
    let shown = preview.total.expect("the engine reports its page count");
    assert!(preview.image.is_some(), "the first page picture is loaded");
    let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("workbook") };
    let renderer = designllm_render::Renderer::new(&super::test_support::repository_root().join("assets/fonts")).expect("bundled fonts");
    let engine = designllm_workbook_render::layout(&sheets, &renderer, &designllm_workbook_render::LayoutOptions::default()).expect("engine layout");
    assert_eq!(shown as usize, engine.pages.len());
    assert!(shown >= 2, "120 rows and a break after row 40 span several pages, got {shown}");
}

#[test]
fn page_break_preview_marks_the_manual_break_and_every_automatic_one() {
    let mut host = Host::start();
    let id = paged_workbook(&mut host);
    let ArtifactBody::Workbook(sheets) = host.artifact(&id).body else { panic!("workbook") };
    let setup = sheets[0].page_setup.clone().unwrap_or_default();
    let renderer = designllm_render::Renderer::new(&super::test_support::repository_root().join("assets/fonts")).expect("bundled fonts");
    let (rows, cols) = designllm_workbook_render::page_breaks(&sheets[0], &setup, &renderer);
    assert!(rows.contains(&41), "the manual break before row 41 is marked: {rows:?}");
    assert!(cols.is_empty(), "one column is one strip: {cols:?}");
    let engine = designllm_workbook_render::layout(&sheets, &renderer, &designllm_workbook_render::LayoutOptions::default()).expect("engine layout");
    assert_eq!(rows.len() + 1, engine.pages.len(), "one page per row strip: {rows:?}");
}

#[test]
fn page_layout_tab_opens_for_workbooks() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Tab");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "page_layout"})).unwrap();
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::PageLayout);
}

/// The controls one window frame draws, recorded the way the UI-test layout records them.
fn drawn_controls(window: &mut Window, host: &mut Host) -> Vec<crate::ui_record::Control> {
    crate::ui_record::begin();
    window.draw(host, 1.0);
    crate::ui_record::finish()
}

#[test]
fn the_top_bar_prints_a_workbook_and_other_kinds_keep_their_export() {
    let mut host = Host::start();
    let id = paged_workbook(&mut host);
    let mut window = Window::open_with_previews(&mut host, &id);
    let drawn = drawn_controls(&mut window, &mut host);
    assert!(!drawn.iter().any(|c| c.label == "내보내기"), "a workbook prints from 인쇄, not from the export popover");
    let print = drawn.iter().rev().find(|c| c.label == "인쇄").expect("the workbook's top bar has 인쇄").clone();
    window.click(&mut host, 1.0, print.rect.center(), false);
    let preview = window.app.workbook_grids.get(&id).unwrap().page.preview.clone();
    assert!(preview.is_some(), "인쇄 opens the workbook's print preview");

    let canvas = super::test_support::canvas_with_page(&mut host, "Canvas");
    let mut window = Window::open(&mut host, &canvas);
    let drawn = drawn_controls(&mut window, &mut host);
    assert!(!drawn.iter().any(|c| c.label == "인쇄"), "a canvas has no 인쇄");
    assert!(drawn.iter().any(|c| c.label == "내보내기"), "a canvas keeps its export popover");
}
