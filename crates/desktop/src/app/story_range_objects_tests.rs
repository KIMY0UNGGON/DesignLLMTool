//! Edits over a selection that holds a table or a picture, crosses table cells or a section break, or is the whole of a
//! document of several sections; the menu's delete over paragraphs; and Backspace / Delete next to a paragraph mark that is
//! already a tracked deletion (record 396). Driven through the window's input path on a file opened from disk; the saved
//! file is read back. Word's results: `tests/word-oracle/paragraph_range_objects.py`.

use std::time::Instant;

use eframe::egui::{Event, Key, Modifiers};
use serde_json::json;

use super::story_enter_tests::{caret, edit, id_of, key, press, save_and_reopen, texts};
use super::story_range_tests::select;
use super::story_split_tests::{body_paragraphs, open_docx, picture};
use super::test_support::{Host, Window};

fn p(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

/// A table of `rows` of one-paragraph cells.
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

fn type_x() -> Vec<Event> {
    vec![Event::Text("X".into())]
}

fn delete() -> Vec<Event> {
    vec![key(Key::Delete, Modifiers::NONE)]
}

fn backspace() -> Vec<Event> {
    vec![key(Key::Backspace, Modifiers::NONE)]
}

/// The error the window shows now, if any.
fn error(window: &Window) -> Option<String> {
    window.app.notices.current(Instant::now()).filter(|notice| notice.severity == crate::notice::Severity::Error).map(|notice| notice.text.clone())
}

/// The shown texts of the cells (`w:tc`) of the saved body, each cell's paragraphs joined by "|".
fn cell_texts(xml: &str) -> Vec<String> {
    xml.split("<w:tc>")
        .skip(1)
        .map(|cell| {
            let cell = &cell[..cell.find("</w:tc>").unwrap_or(cell.len())];
            super::story_enter_tests::paragraph_texts(&format!("<w:body>{cell}<w:sectPr/>")).join("|")
        })
        .collect()
}

/// Typing over `Bo|dy` .. `Ne|xt` with a table between: one paragraph `BoXxt`, the table gone (Word: table_between_type).
/// Delete leaves `Bo` and `xt` apart (table_between_delete).
#[test]
fn story_range_over_a_table_removes_it() {
    for (keys, expected) in [(type_x(), vec!["BoXxt"]), (delete(), vec!["Bo", "xt"])] {
        let mut host = Host::start();
        let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["c1", "c2"]]), p("Next")), false);
        let (body, next) = (id_of(&mut host, &id, "Body"), id_of(&mut host, &id, "Next"));
        select(&mut window, &mut host, (&body, 2), (&next, 2));
        press(&mut window, &mut host, keys);
        assert_eq!(error(&window), None);
        let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
        assert!(!xml.contains("<w:tbl>"), "the table goes: {xml}");
        assert_eq!(reopened, expected);
    }
}

/// A paragraph holding only a picture between the ends goes; a picture in the last paragraph stays after the join (Word:
/// picture_between_type, picture_in_last_type).
#[test]
fn story_range_over_a_picture_keeps_the_one_in_the_last_paragraph() {
    let mut host = Host::start();
    let body = format!("{}<w:p>{}</w:p><w:p><w:r><w:t>Ne</w:t></w:r>{}<w:r><w:t>xt</w:t></w:r></w:p>", p("Body"), picture(1), picture(2));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let document = super::story_enter_tests::flow(&mut host, &id);
    let ids = super::story::body_paragraph_ids(&document);
    let (first, last) = (ids.first().expect("Body").clone(), ids.last().expect("the last paragraph").clone());
    select(&mut window, &mut host, (&first, 2), (&last, 1));
    press(&mut window, &mut host, type_x());
    // The caret cannot open an edit in a paragraph that holds a picture (inline_text_target_node_ids): the change is in, and
    // the window says so as before.
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 1, "{xml}");
    assert_eq!(xml.matches("<w:drawing>").count(), 1, "the middle picture goes, the last paragraph's stays: {xml}");
    assert_eq!(super::story_enter_tests::paragraph_texts(&xml), ["BoXext"]);
}

/// Cells of one row: typing replaces the first cell's text only, Delete empties both, Enter leaves the first cell two empty
/// paragraphs (Word: cells_type, cells_delete, cells_enter, grid_row_part_*). Backspace over part of a row is refused.
#[test]
fn story_range_across_cells_of_a_row() {
    let cases: [(Vec<Event>, Vec<&str>); 3] = [
        (type_x(), vec!["X", "beta", "gamma"]),
        (delete(), vec!["", "", "gamma"]),
        (vec![key(Key::Enter, Modifiers::NONE)], vec!["|", "beta", "gamma"]),
    ];
    for (keys, expected) in cases {
        let mut host = Host::start();
        let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["alpha", "beta", "gamma"]]), p("Next")), false);
        let (alpha, beta) = (id_of(&mut host, &id, "alpha"), id_of(&mut host, &id, "beta"));
        select(&mut window, &mut host, (&alpha, 2), (&beta, 2));
        press(&mut window, &mut host, keys);
        assert_eq!(error(&window), None);
        let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
        assert_eq!(cell_texts(&xml), expected, "{xml}");
    }
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["alpha", "beta", "gamma"]]), p("Next")), false);
    let (alpha, beta) = (id_of(&mut host, &id, "alpha"), id_of(&mut host, &id, "beta"));
    let before = host.artifact(&id).revision;
    select(&mut window, &mut host, (&alpha, 2), (&beta, 2));
    press(&mut window, &mut host, backspace());
    assert!(error(&window).is_some_and(|text| text.contains("Backspace")), "{:?}", error(&window));
    assert_eq!(host.artifact(&id).revision, before);
}

/// Backspace over the whole row of a one-row table removes the table (Word: cells_backspace).
#[test]
fn story_range_backspace_over_a_whole_one_row_table_removes_it() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["alpha", "beta"]]), p("Next")), false);
    let (alpha, beta) = (id_of(&mut host, &id, "alpha"), id_of(&mut host, &id, "beta"));
    select(&mut window, &mut host, (&alpha, 2), (&beta, 2));
    press(&mut window, &mut host, backspace());
    assert_eq!(error(&window), None);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert!(!xml.contains("<w:tbl>"), "{xml}");
    assert_eq!(reopened, ["Body", "Next"]);
}

/// From a paragraph into a cell of a table's last row: the table goes and the paragraphs around it join, for typing and
/// Delete (Word: before_into_cell_*). From a cell of the first row out to the paragraph after: the table and the selected text
/// go, the paragraph before stays (cell_into_after_*, first_row_into_after_*).
#[test]
fn story_range_across_a_tables_edge() {
    for (keys, expected) in [(type_x(), vec!["BoXNext"]), (delete(), vec!["BoNext"])] {
        let mut host = Host::start();
        let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["a1", "b1"], &["a2", "b2"]]), p("Next")), false);
        let (body, a2) = (id_of(&mut host, &id, "Body"), id_of(&mut host, &id, "a2"));
        select(&mut window, &mut host, (&body, 2), (&a2, 1));
        press(&mut window, &mut host, keys);
        assert_eq!(error(&window), None);
        let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
        assert!(!xml.contains("<w:tbl>"), "{xml}");
        assert_eq!(reopened, expected);
    }
    for (keys, expected) in [(type_x(), vec!["Body", "Xxt"]), (delete(), vec!["Body", "xt"])] {
        let mut host = Host::start();
        let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["a1", "b1"], &["a2", "b2"]]), p("Next")), false);
        let (b1, next) = (id_of(&mut host, &id, "b1"), id_of(&mut host, &id, "Next"));
        select(&mut window, &mut host, (&b1, 1), (&next, 2));
        press(&mut window, &mut host, keys);
        assert_eq!(error(&window), None);
        let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
        assert!(!xml.contains("<w:tbl>"), "{xml}");
        assert_eq!(reopened, expected);
    }
}

/// Into a row that is not the table's last: Word does not type there, and deletes rows; refused, nothing changes.
#[test]
fn story_range_into_part_of_a_table_is_refused() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("Body"), table(&[&["a1", "b1"], &["a2", "b2"]]), p("Next")), false);
    let (body, a1) = (id_of(&mut host, &id, "Body"), id_of(&mut host, &id, "a1"));
    let before = host.artifact(&id).revision;
    select(&mut window, &mut host, (&body, 2), (&a1, 1));
    press(&mut window, &mut host, type_x());
    assert!(error(&window).is_some_and(|text| text.contains("일부 행")), "{:?}", error(&window));
    assert_eq!(host.artifact(&id).revision, before);
}

const LANDSCAPE: &str = r#"<w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr>"#;

/// Two sections, the first landscape. 모두 선택 typed over: one paragraph "X", one section with the last one's setup (Word:
/// sections_all_type). Across the break, typing joins `O` and `wo` in one section (sections_across_type).
#[test]
fn story_range_over_a_section_break_leaves_one_section() {
    let body = format!("{}<w:p><w:pPr>{LANDSCAPE}</w:pPr></w:p>{}{}", p("One"), p("Two"), p("Three"));
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &body, false);
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, type_x());
    assert_eq!(error(&window), None);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(xml.matches("<w:sectPr").count(), 1, "{xml}");
    assert!(!xml.contains("landscape"), "{xml}");
    assert_eq!(reopened, ["X"]);

    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &body, false);
    let (one, two) = (id_of(&mut host, &id, "One"), id_of(&mut host, &id, "Two"));
    select(&mut window, &mut host, (&one, 1), (&two, 1));
    press(&mut window, &mut host, type_x());
    assert_eq!(error(&window), None);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(xml.matches("<w:sectPr").count(), 1, "{xml}");
    assert!(!xml.contains("landscape"), "{xml}");
    assert_eq!(reopened, ["OXwo", "Three"]);
}

/// The menu's 삭제 (`edit.delete`) over 모두 선택 deletes as the Delete key: one paragraph is left. Over a selection across
/// paragraphs it deletes the selected text (388), not the paragraphs whole.
#[test]
fn story_edit_delete_command_deletes_selected_paragraphs_text() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("First"), p("Second"), p("Third")), false);
    let (first, third) = (id_of(&mut host, &id, "First"), id_of(&mut host, &id, "Third"));
    select(&mut window, &mut host, (&first, 2), (&third, 2));
    window.step(&mut host, "edit.delete", json!({})).expect("deleted");
    window.settled_draw(&mut host, 1.0);
    assert_eq!(texts(&mut host, &id), ["Fi", "ird"]);
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    window.step(&mut host, "edit.delete", json!({})).expect("deleted");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(body_paragraphs(&xml).len(), 1, "{xml}");
    assert!(reopened.is_empty(), "{reopened:?}");
}

/// Track changes on. Backspace at the start of "Third" right after "Second"'s deleted mark only moves the caret before that
/// mark (Word: tracked_backspace_after_deleted_mark, three times the same); the next Backspace deletes "d". Delete at the end of
/// "Second" before its deleted mark deletes "T" (tracked_delete_before_deleted_mark).
#[test]
fn story_tracked_keys_next_to_a_deleted_mark() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, &format!("{}{}{}", p("First"), p("Second"), p("Third")), true);
    let (second, third) = (id_of(&mut host, &id, "Second"), id_of(&mut host, &id, "Third"));
    edit(&mut window, &mut host, &third, 0);
    press(&mut window, &mut host, backspace());
    assert_eq!(caret(&window), (second.clone(), 6), "the mark of Second is deleted");
    let after_join = host.artifact(&id).revision;
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert_eq!(caret(&window), (third.clone(), 0), "Right goes past the deleted mark to Third's start");
    press(&mut window, &mut host, backspace());
    assert_eq!(error(&window), None);
    assert_eq!(caret(&window), (second.clone(), 6), "the caret moves before the deleted mark");
    assert_eq!(host.artifact(&id).revision, after_join, "nothing changes");
    press(&mut window, &mut host, backspace());
    press(&mut window, &mut host, delete());
    assert_eq!(error(&window), None);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert!(xml.contains(">d</w:delText>"), "Backspace deleted d: {xml}");
    assert!(xml.contains(">T</w:delText>"), "Delete deleted T: {xml}");
}
