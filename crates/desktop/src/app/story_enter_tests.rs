//! Enter, Shift+Enter, Backspace and Delete in a Word paragraph's edit (record 386), driven by keys through the window's
//! input path; the saved file is read back.

use designllm_contracts::{ArtifactBody, FlowBlock, FlowDocument, Intent, Operation, Table, TableCell, TextPosition};
use eframe::egui::{self, Event, Key, Modifiers};
use serde_json::json;

use super::link_flow_tests::paragraph;
use super::test_support::{Host, Window};
use super::Screen;

fn document(host: &mut Host, blocks: Vec<FlowBlock>) -> (String, Window) {
    let id = host.create("docx", "문서");
    let section = match &host.artifact(&id).body {
        ArtifactBody::Flow(flow) => flow.sections[0].id.clone(),
        _ => unreachable!("a flowing document"),
    };
    let operations = blocks
        .into_iter()
        .enumerate()
        .map(|(index, block)| Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32, block })
        .collect();
    host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the blocks are inserted");
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    (id, window)
}

pub(super) fn flow(host: &mut Host, id: &str) -> FlowDocument {
    match host.artifact(id).body {
        ArtifactBody::Flow(flow) => flow,
        _ => unreachable!("a flowing document"),
    }
}

/// The texts of the body's paragraphs (cells' too) that are not empty, in order.
pub(super) fn texts(host: &mut Host, id: &str) -> Vec<String> {
    let document = flow(host, id);
    super::story::body_paragraph_ids(&document)
        .into_iter()
        .filter_map(|p| designllm_flow::tree::find_paragraph(&document, &p).map(crate::app::doc_tree::paragraph_text))
        .filter(|text| !text.is_empty())
        .collect()
}

pub(super) fn id_of(host: &mut Host, id: &str, text: &str) -> String {
    let document = flow(host, id);
    super::story::body_paragraph_ids(&document)
        .into_iter()
        .find(|p| designllm_flow::tree::find_paragraph(&document, p).map(crate::app::doc_tree::paragraph_text).as_deref() == Some(text))
        .unwrap_or_else(|| panic!("a paragraph {text:?}"))
}

pub(super) fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
}

pub(super) fn press(window: &mut Window, host: &mut Host, events: Vec<Event>) {
    window.frame(host, 1.0, events);
    for _ in 0..12 {
        window.frame(host, 1.0, Vec::new());
    }
}

pub(super) fn caret(window: &Window) -> (String, u32) {
    let session = window.app.inline_text_edit.as_ref().expect("a paragraph is edited");
    let index = egui::TextEdit::load_state(&window.ctx, window.app.text_editor_id)
        .and_then(|state| state.cursor.char_range())
        .expect("the editor has a caret")
        .primary
        .index;
    let grapheme = crate::grapheme::scalar_range_to_grapheme_range(&window.app.text_draft, index..index).expect("a boundary").start;
    (session.node_id.clone(), grapheme)
}

pub(super) fn edit(window: &mut Window, host: &mut Host, paragraph_id: &str, at: u32) {
    let position = TextPosition { paragraph_id: paragraph_id.to_owned(), grapheme_index: at, trailing: false };
    let page = window.app.page_textures.iter().find(|(_, page)| page.frames.contains_key(paragraph_id)).map(|(index, _)| *index).expect("drawn");
    let began = window.app.begin_inline_text_edit(&window.ctx, paragraph_id, page, Some(position));
    assert!(began, "the edit begins: {:?}", window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone()));
    window.frame(host, 1.0, Vec::new());
}

/// Ends the edit and saves the document to a new file: its document part, and the paragraph texts of the file opened again.
pub(super) fn save_and_reopen(window: &mut Window, host: &mut Host, id: &str) -> (String, Vec<String>) {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
    let dir = std::env::temp_dir().join(format!("designllm-story-enter-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("saved.docx");
    let revision = host.artifact(id).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let bytes = std::fs::read(&path).expect("the saved file");
    // For opening in Word (tests/word-oracle/open_saved.py): DLT_SPLIT_DUMP names a folder for the saved files.
    if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
        let name = std::thread::current().name().unwrap_or("saved").rsplit("::").next().unwrap_or("saved").to_owned();
        let mut copy = std::path::Path::new(&folder).join(format!("{name}.docx"));
        for k in 2.. {
            if !copy.exists() {
                break;
            }
            copy.set_file_name(format!("{name}_{k}.docx"));
        }
        std::fs::write(copy, &bytes).expect("a copy for Word");
    }
    let package = designllm_package::Package::open(&bytes).expect("a package");
    let xml = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
    let opened = host.call("artifact.open", json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
    }))
    .expect("opened again");
    let reopened = texts(host, opened["id"].as_str().expect("an id"));
    let _ = std::fs::remove_dir_all(&dir);
    (xml, reopened)
}

/// The texts of the `w:p` elements of `xml` that are not self-closing (their `w:t`, a `w:br` as "\n"), in order.
pub(super) fn paragraph_texts(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in xml.split("</w:p>") {
        let start = [chunk.rfind("<w:p>"), chunk.rfind("<w:p ")].into_iter().flatten().max();
        let Some(start) = start else { continue };
        let body = &chunk[start..];
        let mut text = String::new();
        let mut rest = body;
        while let Some(open) = rest.find("<w:") {
            rest = &rest[open..];
            if rest.starts_with("<w:t>") || rest.starts_with("<w:t ") {
                let content = &rest[rest.find('>').expect("a tag end") + 1..];
                let end = content.find("</w:t>").expect("a text end");
                text.push_str(&content[..end]);
                rest = &content[end..];
            } else {
                if rest.starts_with("<w:br") {
                    text.push('\n');
                }
                rest = &rest[3..];
            }
        }
        out.push(text);
    }
    out
}

/// Enter in the middle of a paragraph ends it there: the text after the caret is a new paragraph, the caret at its start,
/// and the keys typed with Enter go there. The saved file has two `w:p` and no line break; it opens again as two paragraphs.
/// Undo takes the split back in one step.
#[test]
fn story_enter_splits_the_paragraph_and_the_saved_file_has_two_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라")]);
    let first = id_of(&mut host, &id, "가나다라");
    edit(&mut window, &mut host, &first, 2);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE), Event::Text("X".into())]);
    let (paragraph_id, at) = caret(&window);
    assert_ne!(paragraph_id, first, "the caret is in the new paragraph");
    assert_eq!(at, 1, "after the X typed with Enter");
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    assert_eq!(texts(&mut host, &id), ["가나", "X다라"]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(paragraph_texts(&xml), ["가나", "X다라"], "two w:p with text (the template's empty `<w:p/>` is not counted): {xml}");
    assert!(!xml.contains("<w:br"), "{xml}");
    assert_eq!(reopened, ["가나", "X다라"]);

    // Undo: the X first (its own typing step), then the split in one step.
    window.step(&mut host, "edit.undo", json!({})).expect("undo the typing");
    window.step(&mut host, "edit.undo", json!({})).expect("undo the split");
    assert_eq!(texts(&mut host, &id), ["가나다라"]);
}

/// Shift+Enter stays a line break inside the paragraph (`w:br`).
#[test]
fn story_shift_enter_keeps_a_line_break_in_the_paragraph() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라")]);
    let first = id_of(&mut host, &id, "가나다라");
    edit(&mut window, &mut host, &first, 2);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::SHIFT)]);
    assert_eq!(caret(&window), (first.clone(), 3), "the same paragraph, after the break");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(reopened, ["가나\n다라"]);
    assert_eq!(paragraph_texts(&xml), ["가나\n다라"], "{xml}");
}

/// Backspace at a paragraph's start joins it to the one before, Delete at a paragraph's end joins the next one; the caret
/// stays where the texts meet. Backspace at the body's first paragraph does nothing.
#[test]
fn story_backspace_at_the_start_and_delete_at_the_end_join_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("첫째"), paragraph("둘째"), paragraph("셋째")]);
    let [first, second] = ["첫째", "둘째"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &second, 0);
    press(&mut window, &mut host, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 2));
    assert_eq!(texts(&mut host, &id), ["첫째둘째", "셋째"]);
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::NONE)]);
    press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 4));
    assert_eq!(texts(&mut host, &id), ["첫째둘째셋째"]);
    press(&mut window, &mut host, vec![key(Key::Home, Modifiers::NONE), key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(super::story::body_paragraph_ids(&flow(&mut host, &id)).first(), Some(&first), "the body's first paragraph");
    assert_eq!(caret(&window), (first.clone(), 0), "nothing before the first paragraph");
    assert_eq!(texts(&mut host, &id), ["첫째둘째셋째"]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(paragraph_texts(&xml), ["첫째둘째셋째"], "{xml}");
    assert_eq!(reopened, ["첫째둘째셋째"]);
}

/// Enter in a table cell makes a new paragraph in that cell; the table keeps its rows.
#[test]
fn story_enter_in_a_table_cell_makes_a_paragraph_in_the_cell() {
    let mut host = Host::start();
    let cell = |text: &str| TableCell {
        fill: None, vertical_align: None, padding: Default::default(), id: designllm_contracts::new_id(),
        blocks: vec![paragraph(text)], column_span: 1, row_span: 1,
    };
    let table = FlowBlock::Table(Table {
        id: designllm_contracts::new_id(),
        column_widths: vec![60 * designllm_contracts::EMU_PER_MM, 60 * designllm_contracts::EMU_PER_MM],
        rows: vec![vec![cell("A1"), cell("B1")]],
        style: Default::default(),
    });
    let (id, mut window) = document(&mut host, vec![paragraph("위"), table]);
    let a1 = id_of(&mut host, &id, "A1");
    edit(&mut window, &mut host, &a1, 1);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_ne!(caret(&window).0, a1);
    let document = flow(&mut host, &id);
    let cells: Vec<Vec<String>> = document.sections[0]
        .blocks
        .iter()
        .find_map(|block| match block {
            FlowBlock::Table(table) => Some(table.rows[0].iter().map(|cell| {
                cell.blocks.iter().filter_map(|block| match block {
                    FlowBlock::Paragraph(p) => Some(crate::app::doc_tree::paragraph_text(p)),
                    _ => None,
                }).collect()
            }).collect()),
            _ => None,
        })
        .expect("the table");
    assert_eq!(cells, [vec!["A".to_owned(), "1".to_owned()], vec!["B1".to_owned()]]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(xml.matches("<w:tr").count(), 1, "{xml}");
    let first_cell = &xml[xml.find("<w:tc>").or_else(|| xml.find("<w:tc ")).expect("a cell")..xml.find("</w:tc>").expect("a cell end")];
    assert_eq!(first_cell.matches("<w:p>").count() + first_cell.matches("<w:p ").count(), 2, "{xml}");
}

/// Enter at the end of a list item makes the next item of the list; Enter in that empty item takes it out of the list
/// (Word's rule: Enter twice ends a list).
#[test]
fn story_enter_continues_a_list_and_enter_in_an_empty_item_ends_it() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("항목")]);
    let item = id_of(&mut host, &id, "항목");
    host.apply(&id, vec![Operation::ApplyListTemplate { paragraph_id: item.clone(), template: Some(2), level: 0 }], [Intent::Design].into_iter().collect())
        .expect("a list");
    window.settled_draw(&mut host, 1.0);
    edit(&mut window, &mut host, &item, 2);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    let (next, at) = caret(&window);
    assert_ne!(next, item);
    assert_eq!(at, 0);
    let list = |host: &mut Host, paragraph: &str| designllm_flow::tree::find_paragraph(&flow(host, &id), paragraph).and_then(|p| p.format.list.clone());
    assert!(list(&mut host, &next).is_some(), "the new paragraph is an item of the list");
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(caret(&window), (next.clone(), 0), "the caret stays in the emptied item");
    assert!(list(&mut host, &next).is_none(), "the empty item left the list");
    assert!(list(&mut host, &item).is_some());
}
