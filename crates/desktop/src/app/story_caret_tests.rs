//! The caret across a Word document's paragraphs (record 385), driven by keys through the window's input path.

use designllm_contracts::{ArtifactBody, FlowBlock, FlowDocument, Intent, Operation, Table, TableCell, TextPosition};
use eframe::egui::{self, Event, Key, Modifiers};

use super::link_flow_tests::paragraph;
use super::test_support::{Host, Window};
use super::Screen;

/// A Word document whose body starts with `blocks`, open in the editor with its pages drawn.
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

fn flow(host: &mut Host, id: &str) -> FlowDocument {
    match host.artifact(id).body {
        ArtifactBody::Flow(flow) => flow,
        _ => unreachable!("a flowing document"),
    }
}

/// The body's paragraphs in document order (table cells' too): (id, text).
fn texts(host: &mut Host, id: &str) -> Vec<(String, String)> {
    let document = flow(host, id);
    super::story::body_paragraph_ids(&document)
        .into_iter()
        .map(|p| {
            let text = designllm_flow::tree::find_paragraph(&document, &p).map(crate::app::doc_tree::paragraph_text).unwrap_or_default();
            (p, text)
        })
        .collect()
}

fn id_of(host: &mut Host, id: &str, text: &str) -> String {
    texts(host, id).into_iter().find(|(_, t)| t == text).map(|(p, _)| p).unwrap_or_else(|| panic!("a paragraph {text:?}"))
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
}

/// Frames with `events` first, then enough empty ones for an edit to end and the next to open.
fn press(window: &mut Window, host: &mut Host, events: Vec<Event>) {
    window.frame(host, 1.0, events);
    for _ in 0..10 {
        window.frame(host, 1.0, Vec::new());
    }
}

/// The edited paragraph and the caret's grapheme in it.
fn caret(window: &Window) -> (String, u32) {
    let session = window.app.inline_text_edit.as_ref().expect("a paragraph is edited");
    let index = egui::TextEdit::load_state(&window.ctx, window.app.text_editor_id)
        .and_then(|state| state.cursor.char_range())
        .expect("the editor has a caret")
        .primary
        .index;
    let grapheme = crate::grapheme::scalar_range_to_grapheme_range(&window.app.text_draft, index..index).expect("a boundary").start;
    (session.node_id.clone(), grapheme)
}

fn edit(window: &mut Window, host: &mut Host, paragraph_id: &str, at: u32) {
    let position = TextPosition { paragraph_id: paragraph_id.to_owned(), grapheme_index: at, trailing: false };
    let page = window.app.page_textures.iter().find(|(_, page)| page.frames.contains_key(paragraph_id)).map(|(index, _)| *index).expect("drawn");
    assert!(window.app.begin_inline_text_edit(&window.ctx, paragraph_id, page, Some(position)));
    window.frame(host, 1.0, Vec::new());
}

/// Left at a paragraph's start goes to the end of the one before, Right at its end to the next one's start, Ctrl+Left and
/// Ctrl+Right too (measured in Word); Ctrl+Home and Ctrl+End go to the body's start and end. Inside a paragraph the keys
/// stay the editor's.
#[test]
fn story_caret_left_right_and_the_document_ends_cross_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("첫째 문단"), paragraph("둘째 문단"), paragraph("셋째 문단")]);
    let [first, second, third] = ["첫째 문단", "둘째 문단", "셋째 문단"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &second, 0);
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 5), "Left at the start: the end of the paragraph before");
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 4), "inside a paragraph Left is the editor's");
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert_eq!(caret(&window), (second.clone(), 0), "Right at the end: the start of the next paragraph");
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::COMMAND)]);
    assert_eq!(caret(&window), (first.clone(), 5), "Ctrl+Left at the start: the end of the paragraph before, as Word");
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::COMMAND)]);
    assert_eq!(caret(&window), (second.clone(), 0), "Ctrl+Right at the end: the next paragraph's start");
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::COMMAND)]);
    let last = texts(&mut host, &id).last().expect("paragraphs").0.clone();
    assert_eq!(caret(&window), (last, 0), "Ctrl+End: the end of the body (the new document's empty paragraph)");
    press(&mut window, &mut host, vec![key(Key::Home, Modifiers::COMMAND)]);
    assert_eq!(caret(&window), (first.clone(), 0), "Ctrl+Home: the start of the body");
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first, 0), "Left at the start of the body stays");
    assert_ne!(third, second);
    let texts: Vec<String> = texts(&mut host, &id).into_iter().map(|(_, text)| text).collect();
    assert_eq!(&texts[..3], ["첫째 문단", "둘째 문단", "셋째 문단"], "moving the caret changes nothing");
}

/// The keys typed after a caret key that leaves the paragraph, in the same frame, go to the paragraph it lands in.
#[test]
fn story_caret_keys_after_a_move_go_to_the_paragraph_it_lands_in() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("위 문단"), paragraph("아래 문단")]);
    let (upper, lower) = (id_of(&mut host, &id, "위 문단"), id_of(&mut host, &id, "아래 문단"));
    edit(&mut window, &mut host, &upper, 0);
    press(&mut window, &mut host, vec![key(Key::ArrowDown, Modifiers::NONE), Event::Text("X".into())]);
    assert_eq!(caret(&window).0, lower);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    let texts: Vec<String> = texts(&mut host, &id).into_iter().map(|(_, text)| text).collect();
    assert_eq!(&texts[..2], ["위 문단", "X아래 문단"]);
}

/// Up and Down go by the page's lines at the caret's x, kept over a run of them: into the table cell under the caret's
/// column, to the cell below it (not the next cell of the row), out under the table, and back up the other column.
#[test]
fn story_caret_up_and_down_follow_the_lines_through_a_table_and_keep_the_x() {
    let mut host = Host::start();
    let cell = |text: &str| TableCell {
        fill: None, vertical_align: None, padding: Default::default(), id: designllm_contracts::new_id(),
        blocks: vec![paragraph(text)], column_span: 1, row_span: 1,
    };
    let table = FlowBlock::Table(Table {
        id: designllm_contracts::new_id(),
        column_widths: vec![60 * designllm_contracts::EMU_PER_MM, 60 * designllm_contracts::EMU_PER_MM],
        rows: vec![vec![cell("A1"), cell("B1")], vec![cell("A2"), cell("B2")]],
        style: Default::default(),
    });
    let long = "가나다라마바사아자차카타파하가나다라마바사아자차카타파하";
    let (id, mut window) = document(&mut host, vec![paragraph("위 문단"), table, paragraph(long)]);
    let [upper, a1, b1, a2, b2, lower] = ["위 문단", "A1", "B1", "A2", "B2", long].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &upper, 0);
    let down = || key(Key::ArrowDown, Modifiers::NONE);
    let up = || key(Key::ArrowUp, Modifiers::NONE);
    press(&mut window, &mut host, vec![down()]);
    assert_eq!(caret(&window), (a1.clone(), 0), "Down from the left: the first column's cell");
    press(&mut window, &mut host, vec![down()]);
    assert_eq!(caret(&window).0, a2, "Down in a cell: the cell below, not the next cell of the row");
    press(&mut window, &mut host, vec![down()]);
    assert_eq!(caret(&window), (lower.clone(), 0), "Down from the last row: the paragraph under the table");
    for _ in 0..25 {
        window.frame(&mut host, 1.0, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    }
    assert_eq!(caret(&window), (lower.clone(), 25));
    press(&mut window, &mut host, vec![up()]);
    assert_eq!(caret(&window).0, b2, "Up from the right: the second column's cell");
    press(&mut window, &mut host, vec![up()]);
    assert_eq!(caret(&window).0, b1);
    press(&mut window, &mut host, vec![up()]);
    assert_eq!(caret(&window).0, upper, "Up from the first row: the paragraph above the table");
    press(&mut window, &mut host, vec![down()]);
    assert_eq!(caret(&window).0, b1, "the x of the run is kept: back into the second column");
    for _ in 0..2 {
        window.frame(&mut host, 1.0, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    }
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(caret(&window), (a1.clone(), 2), "Left at a cell's start: the end of the cell before");
    let _ = a2;
}

/// Ctrl+End on a document of several pages opens the last paragraph on the last page and scrolls it into view;
/// PageUp scrolls a screen up and moves the caret there; Ctrl+Home goes back to the first page.
#[test]
fn story_caret_moves_across_pages_and_scrolls_the_caret_into_view() {
    let mut host = Host::start();
    let blocks: Vec<FlowBlock> = (0..90).map(|n| paragraph(&format!("문단 {n}"))).collect();
    let (id, mut window) = document(&mut host, blocks);
    let pages = window.app.page_sizes().len();
    assert!(pages >= 3, "the document has several pages: {pages}");
    let first = id_of(&mut host, &id, "문단 0");
    let on_screen = |window: &Window| {
        let session = window.app.inline_text_edit.as_ref().expect("a paragraph is edited");
        let board = window.app.board_rect.expect("the board is drawn");
        let rects = window.app.toolbox_page_rects().expect("the pages are placed");
        let (_, page_rect) = rects.into_iter().find(|(index, _)| *index == session.page_index).expect("the page");
        let texture = window.app.page_textures.get(&session.page_index).expect("the page is drawn");
        let frame = texture.frames.get(&session.node_id).copied().expect("the paragraph's frame");
        board.intersects(super::page_to_screen(frame, texture.page.size, page_rect))
    };
    // Down on page 1's last line: page 2's first line.
    let body: Vec<String> = texts(&mut host, &id).into_iter().map(|(p, _)| p).collect();
    let on_page = |window: &Window, page: u32| -> Vec<String> {
        let frames = &window.app.page_textures.get(&page).expect("the page is drawn").frames;
        body.iter().filter(|p| frames.contains_key(*p)).cloned().collect()
    };
    let page_one = on_page(&window, 0);
    let bottom = page_one.last().expect("page 1 has paragraphs").clone();
    edit(&mut window, &mut host, &bottom, 0);
    press(&mut window, &mut host, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    let (landed, _) = caret(&window);
    assert_eq!(window.app.inline_text_edit.as_ref().map(|session| session.page_index), Some(1), "Down off page 1's last line");
    assert_eq!(Some(&landed), on_page(&window, 1).first(), "page 2's first paragraph");
    assert!(on_screen(&window), "the caret was scrolled into view");
    press(&mut window, &mut host, vec![key(Key::ArrowUp, Modifiers::NONE)]);
    assert_eq!(caret(&window).0, bottom, "Up goes back to page 1's last line");
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::COMMAND)]);
    let last = texts(&mut host, &id).last().expect("paragraphs").0.clone();
    assert_eq!(caret(&window).0, last, "Ctrl+End: the body's last paragraph");
    assert_eq!(window.app.inline_text_edit.as_ref().map(|session| session.page_index), Some(pages as u32 - 1), "on the last page");
    assert!(on_screen(&window), "the caret was scrolled into view");
    let before = window.app.view_ref().pan.y;
    press(&mut window, &mut host, vec![key(Key::PageUp, Modifiers::NONE)]);
    assert!(window.app.view_ref().pan.y > before, "PageUp scrolls up");
    assert_ne!(caret(&window).0, last, "the caret moved up a screen");
    assert!(on_screen(&window));
    press(&mut window, &mut host, vec![key(Key::Home, Modifiers::COMMAND)]);
    assert_eq!(caret(&window), (first, 0), "Ctrl+Home: back to the start");
    assert_eq!(window.app.inline_text_edit.as_ref().map(|session| session.page_index), Some(0));
    assert!(on_screen(&window), "scrolled back to the first page");
}
