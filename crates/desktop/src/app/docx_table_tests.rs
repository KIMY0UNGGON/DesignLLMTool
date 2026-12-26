//! 표 레이아웃 in a Word document (record 487, the GUI part), driven through the window: the tab and its buttons are clicked, the
//! saved DOCX is read back (rows, cell texts), the caret is checked after the edit, and Undo is run.

use eframe::egui::{Pos2, Shape};
use serde_json::json;

use super::docx_table::{caret_cells, frame_operations, grid, selected_cells, split_args, table_operation, GridCell};
use super::story_enter_tests::{id_of, save_and_reopen};
use super::story_range_tests::select;
use super::story_split_tests::open_docx;
use super::test_support::{Host, Window};
use designllm_contracts::{FlowBlock, OfficeEdit, Operation, Paragraph, Selection, Table, TableCell, TextRange};

fn p(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

/// A table of one-paragraph cells, `rows` of `columns` texts each.
fn table(rows: &[&[&str]]) -> String {
    let columns = rows[0].len();
    let grid: String = (0..columns).map(|_| r#"<w:gridCol w:w="2000"/>"#).collect();
    let body: String = rows
        .iter()
        .map(|row| {
            let cells: String = row.iter().map(|text| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{}</w:tc>"#, p(text))).collect();
            format!("<w:tr>{cells}</w:tr>")
        })
        .collect();
    format!(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"#)
}

/// The shown texts of the cells (`w:tc`) of the saved body, each cell's paragraphs joined by "|".
fn cell_texts(xml: &str) -> Vec<String> {
    xml.split("<w:tc>")
        .skip(1)
        .map(|cell| {
            let cell = &cell[..cell.find("</w:tc>").unwrap_or(cell.len())];
            super::story_enter_tests::paragraph_texts(&format!("<w:body>{cell}<w:sectPr/></w:body>")).join("|")
        })
        .collect()
}

/// The rows of the saved table.
fn rows(xml: &str) -> usize {
    xml.matches("<w:tr>").count() + xml.matches("<w:tr ").count()
}

/// The error the window shows now, if any.
fn error(window: &Window) -> Option<String> {
    window.app.notices.current(std::time::Instant::now()).filter(|notice| notice.severity == crate::notice::Severity::Error).map(|notice| notice.text.clone())
}

/// The centre of the one text `label` the last frame drew.
fn at(window: &Window, label: &str) -> Pos2 {
    fn walk(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(text) => found.push((text.galley.text().to_owned(), text.pos + text.galley.size() / 2.0)),
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    window.shapes.iter().for_each(|clipped| walk(&clipped.shape, &mut found));
    let matches: Vec<Pos2> = found.iter().filter(|(text, _)| text == label).map(|(_, centre)| *centre).collect();
    match matches.as_slice() {
        [centre] => *centre,
        _ => panic!("{} texts {label:?} drawn", matches.len()),
    }
}

/// The text of the paragraph the caret is in, which must be in a table cell.
fn caret_text(window: &mut Window, host: &mut Host, id: &str) -> String {
    let document = super::story_enter_tests::flow(host, id);
    let paragraph = window.app.selection_anchor().expect("the caret is somewhere");
    super::docx_table::cell_of(&document, &paragraph).expect("the caret is in a table cell");
    let found = designllm_flow::tree::find_paragraph(&document, &paragraph).expect("the paragraph");
    crate::app::doc_tree::paragraph_text(found)
}

/// The texts the last frame drew.
fn drawn_texts(window: &Window) -> Vec<String> {
    fn walk(shape: &Shape, found: &mut Vec<String>) {
        match shape {
            Shape::Text(text) => found.push(text.galley.text().to_owned()),
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    window.shapes.iter().for_each(|clipped| walk(&clipped.shape, &mut found));
    found
}

/// A click on the text `label` in the window, then the frames that settle what it sent.
fn click(window: &mut Window, host: &mut Host, label: &str) {
    window.settled_draw(host, 1.0);
    let position = at(window, label);
    window.click(host, 1.0, position, false);
    window.settle(host);
    window.settled_draw(host, 1.0);
}

/// A Word document with a paragraph, a table of `rows` and a paragraph, open in the editor.
fn open(host: &mut Host, rows: &[&[&str]]) -> (String, Window) {
    let body = format!("{}{}{}", p("Body"), table(rows), p("Next"));
    open_docx(host, &body, false)
}

/// Puts the caret in the paragraph `paragraph` as a click does (the selection's text range), then the frames that draw it.
fn put_caret(window: &mut Window, host: &mut Host, paragraph: &str) {
    let range = TextRange { paragraph_id: paragraph.to_owned(), start: 1, end: 1 };
    window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(range) });
    window.settle(host);
    window.settled_draw(host, 1.0);
}

/// Puts the caret in `text`'s cell and opens the 표 레이아웃 tab (the tab's own click is checked in the first test).
fn caret_in(window: &mut Window, host: &mut Host, id: &str, text: &str) {
    let paragraph = id_of(host, id, text);
    put_caret(window, host, &paragraph);
    open_tab(window, host);
}

/// Opens the 표 레이아웃 tab through the nav command the tab's click sends.
fn open_tab(window: &mut Window, host: &mut Host) {
    window.step(host, "nav.ribbon_tab", json!({"tab": "word_table"})).expect("the tab opens");
    window.settled_draw(host, 1.0);
}

#[test]
fn the_tab_shows_only_while_the_caret_is_in_a_table() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"], &["b1", "b2"]]);
    let body = id_of(&mut host, &id, "Body");
    put_caret(&mut window, &mut host, &body);
    assert!(!drawn_texts(&window).iter().any(|text| text == "표 레이아웃"), "no 표 레이아웃 tab with the caret in a body paragraph");
    caret_in(&mut window, &mut host, &id, "b2");
    assert!(drawn_texts(&window).iter().any(|text| text == "표 레이아웃"), "the tab shows with the caret in a cell");
    assert!(drawn_texts(&window).iter().any(|text| text == "위에 삽입"), "the 행 및 열 buttons are drawn");
}

#[test]
fn insert_rows_above_adds_rows_above_the_caret_row_and_keeps_the_caret() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    caret_in(&mut window, &mut host, &id, "b2");
    click(&mut window, &mut host, "위에 삽입");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(rows(&xml), 3, "{xml}");
    assert_eq!(cell_texts(&xml), ["a1", "a2", "a3", "", "", "", "b1", "b2", "b3"], "{xml}");
    assert_eq!(window.app.selection_anchor(), Some(id_of(&mut host, &id, "b2")), "the caret stays in its cell");
}

#[test]
fn insert_rows_below_copies_the_row_under_the_caret() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    caret_in(&mut window, &mut host, &id, "a2");
    click(&mut window, &mut host, "아래에 삽입");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(cell_texts(&xml), ["a1", "a2", "a3", "", "", "", "b1", "b2", "b3"], "{xml}");
}

#[test]
fn a_selection_over_two_rows_inserts_two_rows() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    let (a1, b2) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "b2"));
    select(&mut window, &mut host, (&a1, 0), (&b2, 1));
    open_tab(&mut window, &mut host);
    click(&mut window, &mut host, "위에 삽입");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(rows(&xml), 4, "the selection covers two rows, so two rows go in: {xml}");
    assert_eq!(cell_texts(&xml), ["", "", "", "", "", "", "a1", "a2", "a3", "b1", "b2", "b3"], "{xml}");
}

#[test]
fn insert_columns_left_and_right_of_the_caret_column() {
    for (command, expected) in [
        ("왼쪽에 삽입", ["a1", "", "a2", "a3", "b1", "", "b2", "b3"]),
        ("오른쪽에 삽입", ["a1", "a2", "", "a3", "b1", "b2", "", "b3"]),
    ] {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
        caret_in(&mut window, &mut host, &id, "a2");
        click(&mut window, &mut host, command);
        let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
        assert_eq!(cell_texts(&xml), expected, "{command}: {xml}");
    }
}

#[test]
fn delete_rows_removes_the_caret_row() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    caret_in(&mut window, &mut host, &id, "b2");
    click(&mut window, &mut host, "삭제");
    click(&mut window, &mut host, "행 삭제");
    let caret_cell = caret_text(&mut window, &mut host, &id);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(rows(&xml), 1, "{xml}");
    assert_eq!(cell_texts(&xml), ["a1", "a2", "a3"], "{xml}");
    assert_eq!(caret_cell, "a2", "the caret goes to the cell above the deleted one, in its column");
}

#[test]
fn delete_columns_removes_the_caret_column() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    caret_in(&mut window, &mut host, &id, "a2");
    click(&mut window, &mut host, "삭제");
    click(&mut window, &mut host, "열 삭제");
    let caret_cell = caret_text(&mut window, &mut host, &id);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(cell_texts(&xml), ["a1", "a3", "b1", "b3"], "{xml}");
    assert_eq!(caret_cell, "a3", "the caret goes to the cell that takes the deleted column's place");
}

#[test]
fn delete_table_removes_the_table_and_keeps_the_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"], &["b1", "b2"]]);
    caret_in(&mut window, &mut host, &id, "a2");
    click(&mut window, &mut host, "삭제");
    click(&mut window, &mut host, "표 삭제");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert!(!xml.contains("<w:tbl>"), "{xml}");
    assert_eq!(reopened, ["Body", "Next"]);
}

#[test]
fn the_engine_refusal_comes_back_as_the_notice_and_changes_nothing() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"]]);
    let before = host.artifact(&id).revision;
    caret_in(&mut window, &mut host, &id, "a1");
    click(&mut window, &mut host, "삭제");
    click(&mut window, &mut host, "행 삭제");
    assert!(error(&window).is_some(), "the engine refuses the last row");
    assert_eq!(host.artifact(&id).revision, before);
}

#[test]
fn undo_takes_back_an_insert() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"], &["b1", "b2"]]);
    caret_in(&mut window, &mut host, &id, "b1");
    click(&mut window, &mut host, "아래에 삽입");
    window.step(&mut host, "edit.undo", json!({})).expect("undo");
    window.settled_draw(&mut host, 1.0);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(cell_texts(&xml), ["a1", "a2", "b1", "b2"], "{xml}");
}

#[test]
fn merge_joins_the_selected_cells() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    let (first, last) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "a2"));
    caret_in(&mut window, &mut host, &id, "a1");
    select(&mut window, &mut host, (&first, 0), (&last, 2));
    click(&mut window, &mut host, "셀 병합");
    let caret_cell = caret_text(&mut window, &mut host, &id);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(rows(&xml), 2, "{xml}");
    assert_eq!(cell_texts(&xml), ["a1|a2", "a3", "b1", "b2", "b3"], "the two paragraphs of the merged cells stay in it: {xml}");
    assert_eq!(caret_cell, "a1", "the caret stays in the first cell");
}

#[test]
fn undo_takes_back_a_merge() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    let (first, last) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "a2"));
    caret_in(&mut window, &mut host, &id, "a1");
    select(&mut window, &mut host, (&first, 0), (&last, 2));
    click(&mut window, &mut host, "셀 병합");
    window.step(&mut host, "edit.undo", json!({})).expect("undo");
    window.settled_draw(&mut host, 1.0);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(cell_texts(&xml), ["a1", "a2", "a3", "b1", "b2", "b3"], "{xml}");
}

#[test]
fn a_merge_of_one_cell_is_refused_with_the_reason() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"]]);
    let before = host.artifact(&id).revision;
    caret_in(&mut window, &mut host, &id, "a1");
    crate::ui_record::begin();
    window.settled_draw(&mut host, 1.0);
    assert!(crate::ui_record::finish().iter().any(|c| c.label == "셀 병합" && !c.enabled));
    assert!(window.step(&mut host, "doc.table.merge_cells", serde_json::json!({})).is_err());
    assert_eq!(host.artifact(&id).revision, before);
}

#[test]
fn split_makes_the_caret_cell_two_columns_by_default() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2", "a3"], &["b1", "b2", "b3"]]);
    caret_in(&mut window, &mut host, &id, "a2");
    click(&mut window, &mut host, "셀 분할");
    click(&mut window, &mut host, "확인");
    let caret_cell = caret_text(&mut window, &mut host, &id);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(rows(&xml), 2, "{xml}");
    assert_eq!(cell_texts(&xml), ["a1", "a2", "", "a3", "b1", "b2", "b3"], "{xml}");
    assert_eq!(caret_cell, "a2", "the caret stays in the cell that was split");
}

#[test]
fn row_height_and_alignment_change_the_caret_cell() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"], &["b1", "b2"]]);
    caret_in(&mut window, &mut host, &id, "b2");
    open_tab(&mut window, &mut host);
    click(&mut window, &mut host, "중간 맞춤");
    click(&mut window, &mut host, "행 높이");
    window.frame(&mut host, 1.0, vec![eframe::egui::Event::Text("20".into())]);
    click(&mut window, &mut host, "확인");
    assert_eq!(error(&window), None);
    assert_eq!(caret_text(&mut window, &mut host, &id), "b2", "the caret stays");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(xml.matches("<w:vAlign").count(), 1, "{xml}");
    let row = xml.rsplit("<w:tr>").next().expect("the last row");
    assert!(row.starts_with(r#"<w:trPr><w:trHeight w:val="400"/></w:trPr>"#), "{row}");
    assert!(row.find("center").expect("aligned") > row.find("b1").expect("b1"), "only b2 is aligned: {row}");
}

/// A click on the control `label` of the frame drawn now.
fn click_control(window: &mut Window, host: &mut Host, label: &str) {
    crate::ui_record::begin();
    window.settled_draw(host, 1.0);
    let control = crate::ui_record::finish().into_iter().rfind(|control| control.label == label).unwrap_or_else(|| panic!("{label} is drawn"));
    assert!(control.enabled, "{label} is on");
    window.click(host, 1.0, control.rect.center(), false);
    window.settle(host);
    window.settled_draw(host, 1.0);
}

/// 표 레이아웃 > 테두리: 음영 and 테두리 on the selected cells only, as `w:tcPr` of the saved file.
#[test]
fn cell_shading_and_borders_go_on_the_selected_cells() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"], &["b1", "b2"]]);
    caret_in(&mut window, &mut host, &id, "a1");
    click_control(&mut window, &mut host, "테두리");
    click_control(&mut window, &mut host, "모든 테두리");
    assert_eq!(error(&window), None);
    window.step(&mut host, "doc.table.cell_shading", json!({ "color": "#FFFF00" })).expect("the colour");
    let cells = |xml: &str| -> Vec<String> { xml.split("<w:tc>").skip(1).map(str::to_owned).collect() };
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let saved = cells(&xml);
    assert!(saved[0].contains("<w:tcBorders>") && saved[0].contains(r#"w:fill="FFFF00""#), "{}", saved[0]);
    for side in ["top", "left", "bottom", "right"] {
        assert!(saved[0].contains(&format!(r#"<w:{side} w:val="single""#)), "{side}: {}", saved[0]);
    }
    // The cells beside it take the line they share with it, as in Word, and nothing else.
    assert!(saved[1..].iter().all(|cell| !cell.contains("w:shd")) && !saved[3].contains("w:tcBorders"), "{xml}");

    let (first, last) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "b1"));
    select(&mut window, &mut host, (&first, 0), (&last, 2));
    window.step(&mut host, "doc.table.cell_borders", json!({ "borders": "none" })).expect("no lines");
    window.step(&mut host, "doc.table.cell_shading", json!({ "color": "none" })).expect("no colour");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert!(!xml.contains(r#"w:fill="FFFF00""#) && !xml.contains(r#"w:val="single""#), "{xml}");
}

#[test]
fn a_split_of_several_cells_is_refused_with_the_reason() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, &[&["a1", "a2"]]);
    let before = host.artifact(&id).revision;
    let (first, last) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "a2"));
    caret_in(&mut window, &mut host, &id, "a1");
    select(&mut window, &mut host, (&first, 0), (&last, 2));
    crate::ui_record::begin();
    window.settled_draw(&mut host, 1.0);
    assert!(crate::ui_record::finish().iter().any(|c| c.label == "셀 분할" && !c.enabled));
    assert!(window.step(&mut host, "doc.table.split_cell", serde_json::json!({})).is_err());
    assert_eq!(host.artifact(&id).revision, before);
}

// Pure layout: the grid and the selection, without a window.

/// A cell whose one paragraph has the id `text`.
fn cell(text: &str, column_span: u32, row_span: u32) -> TableCell {
    let paragraph = Paragraph { id: text.into(), runs: Vec::new(), style_ref: None, format: Default::default() };
    TableCell {
        id: format!("{text}-cell"),
        blocks: vec![FlowBlock::Paragraph(paragraph)],
        column_span,
        row_span,
        fill: None,
        vertical_align: None,
        padding: Default::default(),
    }
}

#[test]
fn a_vertical_merge_takes_its_grid_column_from_the_row_above() {
    // Row 0: a (spans two rows), b, c. Row 1: its covered column is skipped, so d sits at column 1.
    let table = Table {
        id: "t".into(),
        column_widths: vec![1, 1, 1],
        rows: vec![vec![cell("a", 1, 2), cell("b", 1, 1), cell("c", 1, 1)], vec![cell("d", 1, 1), cell("e", 1, 1)]],
        style: Default::default(),
    };
    let placed: Vec<(u32, usize, u32)> = grid(&table).iter().map(|c| (c.row, c.index, c.column)).collect();
    assert_eq!(placed, [(0, 0, 0), (0, 1, 1), (0, 2, 2), (1, 0, 1), (1, 1, 2)]);
}

#[test]
fn a_selection_widens_to_the_merged_cells_it_touches() {
    // a spans rows 0-1 in column 0. From b (row 0, column 1) to a the rectangle takes a's second row, so it covers rows 0-1.
    let table = Table {
        id: "t".into(),
        column_widths: vec![1, 1, 1],
        rows: vec![vec![cell("a", 1, 2), cell("b", 1, 1), cell("c", 1, 1)], vec![cell("d", 1, 1), cell("e", 1, 1)]],
        style: Default::default(),
    };
    let mut document = designllm_contracts::FlowDocument::default();
    document.sections.push(designllm_contracts::Section {
        id: "s".into(),
        setup: Default::default(),
        blocks: vec![designllm_contracts::FlowBlock::Table(table)],
    });
    let covered = selected_cells(&document, "b", "a").expect("both ends are in the table");
    assert_eq!((covered.top, covered.bottom, covered.left, covered.right), (0, 1, 0, 1), "{covered:?}");
    assert_eq!(covered.cells.len(), 3, "a, b and d");
    assert_eq!(caret_cells(&document, "b").expect("the caret cell").cells, vec![GridCell { row: 0, index: 1, column: 1, row_span: 1, column_span: 1 }]);
}

/// 바깥쪽 테두리 puts each side on the cells of that edge, a merged cell counting where it ends; one side toggles.
#[test]
fn the_edges_of_a_selection_go_on_its_outer_cells() {
    let table = Table {
        id: "t".into(),
        column_widths: vec![1, 1, 1],
        rows: vec![vec![cell("a", 2, 1), cell("b", 1, 1)], vec![cell("c", 1, 1), cell("d", 1, 1), cell("e", 1, 1)]],
        style: Default::default(),
    };
    let mut document = designllm_contracts::FlowDocument::default();
    document.sections.push(designllm_contracts::Section { id: "s".into(), setup: Default::default(), blocks: vec![FlowBlock::Table(table.clone())] });
    let covered = selected_cells(&document, "a", "d").expect("both ends are in the table");
    let edges = |borders: &str| -> Vec<(String, String)> {
        let operations = frame_operations("doc.table.cell_borders", &table, &covered, &json!({ "borders": borders })).expect("operations");
        operations.iter().map(|operation| {
            let sent = serde_json::to_value(operation).expect("json");
            let cells: String = sent["paragraph_ids"].as_array().expect("cells").iter().filter_map(|id| id.as_str()?.strip_suffix("-cell")).collect();
            let sides: Vec<&str> = sent["borders"].as_array().expect("sides").iter().filter_map(|side| side.as_str()).collect();
            (format!("{} {}", sent["border_mode"].as_str().unwrap_or("add"), sides.join(" ")), cells)
        }).collect()
    };
    let pair = |mode: &str, cells: &str| (mode.to_owned(), cells.to_owned());
    assert_eq!(edges("outside"), [pair("add top", "a"), pair("add bottom", "cd"), pair("add left", "ac"), pair("add right", "ad")]);
    assert_eq!(edges("right"), [pair("toggle right", "ad")]);
    assert_eq!(edges("all"), [pair("add top bottom left right", "acd")]);
    assert_eq!(edges("none"), [pair("replace ", "acd")]);
    assert!(frame_operations("doc.table.cell_borders", &table, &covered, &json!({})).is_err());
    assert!(frame_operations("doc.table.cell_shading", &table, &covered, &json!({ "color": " " })).is_err());
}

#[test]
fn the_commands_send_the_engine_operations_with_the_selected_counts() {
    let table = Table {
        id: "t".into(),
        column_widths: vec![1, 1, 1],
        rows: vec![vec![cell("a", 1, 1), cell("b", 1, 1), cell("c", 1, 1)], vec![cell("d", 1, 1), cell("e", 1, 1), cell("f", 1, 1)]],
        style: Default::default(),
    };
    let mut document = designllm_contracts::FlowDocument::default();
    document.sections.push(designllm_contracts::Section {
        id: "s".into(),
        setup: Default::default(),
        blocks: vec![designllm_contracts::FlowBlock::Table(table)],
    });
    let covered = selected_cells(&document, "a", "f").expect("the table");
    let edit_of = |id: &str| match table_operation(id, &covered, (1, 2)).expect("an operation") {
        Operation::EditOfficeObject { edit, .. } => edit,
        other => panic!("{other:?}"),
    };
    assert!(matches!(edit_of("doc.table.insert_rows_above"), OfficeEdit::InsertRows { row: 0, count: 2, above: true }));
    assert!(matches!(edit_of("doc.table.insert_rows_below"), OfficeEdit::InsertRows { row: 2, count: 2, above: false }));
    assert!(matches!(edit_of("doc.table.insert_columns_left"), OfficeEdit::InsertColumns { column: 0, count: 3 }));
    assert!(matches!(edit_of("doc.table.insert_columns_right"), OfficeEdit::InsertColumns { column: 3, count: 3 }));
    assert!(matches!(edit_of("doc.table.delete_rows"), OfficeEdit::DeleteRows { row: 0, count: 2 }));
    assert!(matches!(edit_of("doc.table.delete_columns"), OfficeEdit::DeleteColumns { column: 0, count: 3 }));
    assert_eq!(split_args(&json!({})), Ok((1, 2)), "Word's defaults: one row, two columns");
    assert!(split_args(&json!({ "rows": 0 })).is_err());
}
