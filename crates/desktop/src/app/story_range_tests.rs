//! A selection across a Word document's paragraphs (record 387), driven by keys through the window's input path.

use designllm_contracts::{ArtifactBody, FlowBlock, FlowDocument, Intent, Operation, TextPosition, TextRange};
use eframe::egui::{self, Event, Key, Modifiers};
use serde_json::json;

use super::link_flow_tests::paragraph;
use super::test_support::{Host, Window};
use super::Screen;

pub(super) fn document(host: &mut Host, blocks: Vec<FlowBlock>) -> (String, Window) {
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

pub(super) fn edit(window: &mut Window, host: &mut Host, paragraph_id: &str, at: u32) {
    let position = TextPosition { paragraph_id: paragraph_id.to_owned(), grapheme_index: at, trailing: false };
    let page = window.app.page_textures.iter().find(|(_, page)| page.frames.contains_key(paragraph_id)).map(|(index, _)| *index).expect("drawn");
    assert!(window.app.begin_inline_text_edit(&window.ctx, paragraph_id, page, Some(position)));
    window.frame(host, 1.0, Vec::new());
}

/// The edited paragraph and its selection (anchor, caret) in graphemes.
#[track_caller]
pub(super) fn editor_selection(window: &Window) -> (String, u32, u32) {
    let session = window.app.inline_text_edit.as_ref().expect("a paragraph is edited");
    let range = egui::TextEdit::load_state(&window.ctx, window.app.text_editor_id).and_then(|state| state.cursor.char_range()).expect("a caret");
    let grapheme = |index: usize| crate::grapheme::scalar_range_to_grapheme_range(&window.app.text_draft, index..index).expect("a boundary").start;
    (session.node_id.clone(), grapheme(range.secondary.index), grapheme(range.primary.index))
}

fn text_range(paragraph_id: &str, start: u32, end: u32) -> TextRange {
    TextRange { paragraph_id: paragraph_id.to_owned(), start, end }
}

fn range(paragraph_id: &str, start: u32, end: u32) -> (String, u32, u32) {
    (paragraph_id.to_owned(), start, end)
}

/// The characters the selection's commands act on, per paragraph.
fn spans(window: &Window) -> Vec<(String, u32, u32)> {
    window.app.story_text_ranges().into_iter().map(|r| (r.paragraph_id, r.start, r.end)).collect()
}

/// The bold state of each grapheme of a paragraph, as text with `*` for bold ones.
pub(super) fn bold_marks(host: &mut Host, id: &str, paragraph_id: &str) -> String {
    let document = flow(host, id);
    let paragraph = designllm_flow::tree::find_paragraph(&document, paragraph_id).expect("the paragraph");
    paragraph.runs.iter().flat_map(|run| run.text.chars().map(move |c| if run.style.bold { '*' } else { c })).collect()
}

/// Shift+Right at the end of a paragraph's edit carries the selection into the next paragraph; more Shift keys move its
/// focus (back into one paragraph it is that paragraph's selection again). Bold then goes on the selected characters only,
/// in one change, and the paragraph commands act on every paragraph the selection touches. A plain Right ends it at its end.
#[test]
fn story_range_grows_across_paragraphs_with_shift_and_bold_takes_only_its_characters() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사"), paragraph("아자차")]);
    let [first, second, third] = ["가나다라", "마바사", "아자차"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &first, 2);
    let shift_right = || key(Key::ArrowRight, Modifiers::SHIFT);
    press(&mut window, &mut host, vec![shift_right()]);
    press(&mut window, &mut host, vec![shift_right()]);
    assert_eq!(editor_selection(&window), (first.clone(), 2, 4), "inside the paragraph Shift+Right is the editor's");
    press(&mut window, &mut host, vec![shift_right()]);
    assert!(window.app.inline_text_edit.is_none(), "the edit ended");
    assert_eq!(spans(&window), [range(&first, 2, 4), range(&second, 0, 0)]);
    press(&mut window, &mut host, vec![shift_right(), key(Key::ArrowDown, Modifiers::SHIFT)]);
    assert_eq!(spans(&window), [range(&first, 2, 4), range(&second, 0, 3), range(&third, 0, 1)]);
    assert_eq!(window.app.selected_paragraphs(), [first.clone(), second.clone(), third.clone()]);
    press(&mut window, &mut host, vec![key(Key::ArrowUp, Modifiers::SHIFT)]);
    assert_eq!(spans(&window), [range(&first, 2, 4), range(&second, 0, 1)]);

    let revision = host.artifact(&id).revision;
    window.step(&mut host, "text.style_range", json!({ "bold": true })).expect("bold");
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    assert_eq!(bold_marks(&mut host, &id, &first), "가나**");
    assert_eq!(bold_marks(&mut host, &id, &second), "*바사");
    assert_eq!(bold_marks(&mut host, &id, &third), "아자차");

    window.step(&mut host, "doc.paragraph_format", json!({ "align": "center" })).expect("centre");
    let align = |host: &mut Host, p: &str| designllm_flow::tree::find_paragraph(&flow(host, &id), p).map(|p| p.format.align.clone()).unwrap_or_default();
    assert_eq!([align(&mut host, &first), align(&mut host, &second), align(&mut host, &third)], ["center", "center", "left"]);

    // Shift+Left back to the first paragraph: its own selection again.
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::SHIFT), key(Key::ArrowLeft, Modifiers::SHIFT)]);
    assert_eq!(editor_selection(&window), (first.clone(), 2, 4));
}

/// Plain keys end the selection: Left at its start, Right at its end (Word).
#[test]
fn story_range_ends_with_a_plain_key() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사")]);
    let [first, second] = ["가나다라", "마바사"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &second, 1);
    press(&mut window, &mut host, vec![key(Key::Home, Modifiers::SHIFT)]);
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::SHIFT)]);
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::SHIFT)]);
    assert_eq!(spans(&window), [range(&first, 3, 4), range(&second, 0, 1)]);
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert_eq!(editor_selection(&window), (second.clone(), 1, 1), "Right: the caret at the selection's end");
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::SHIFT), key(Key::ArrowLeft, Modifiers::SHIFT)]);
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(editor_selection(&window), (first.clone(), 4, 4), "Left: the caret at the selection's start");
}

/// Ctrl+Shift+End selects to the end of the body; after 모두 선택, Shift+Left takes the last character off.
#[test]
fn story_range_reaches_the_document_end_and_shrinks_a_select_all() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사")]);
    let [first, second] = ["가나다라", "마바사"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &first, 1);
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::SHIFT | Modifiers::CTRL)]);
    let ranges = spans(&window);
    assert_eq!(&ranges[..2], [range(&first, 1, 4), range(&second, 0, 3)]);
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, Vec::new());
    let before = spans(&window);
    press(&mut window, &mut host, vec![key(Key::ArrowLeft, Modifiers::SHIFT)]);
    let after = spans(&window);
    assert_eq!(before, [range(&first, 0, 4), range(&second, 0, 3), range(&before[2].0, 0, 0)], "the body and its last empty paragraph");
    assert_eq!(after, before[..2], "Shift+Left takes the last paragraph mark off");
}

/// The shading covers the selected graphemes only: part of the first paragraph's line, all of the second's.
#[test]
fn story_range_shades_only_the_selected_characters() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사")]);
    let [first, second] = ["가나다라", "마바사"].map(|text| id_of(&mut host, &id, text));
    let page = window.app.page_textures.get(&0).expect("page 0").page.clone();
    let lines = super::story_caret::page_lines(&page, |p| p == first || p == second);
    let width = |p: &str| lines.iter().find(|line| line.paragraph_id == p).map(|line| line.right - line.left).expect("a line");
    let boxes = super::story_range::shade_boxes(&page, &[text_range(&first, 2, 4), text_range(&second, 0, 3)]);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(boxes[0].width < width(&first) && boxes[0].width > width(&first) / 4, "{boxes:?}");
    assert_eq!(boxes[1].width, width(&second));
    let _ = &mut window;
}

/// The screen point in the middle of grapheme `at` of a paragraph, on the drawn page.
fn point_of(window: &Window, paragraph_id: &str, at: u32) -> egui::Pos2 {
    let rects = window.app.toolbox_page_rects().expect("pages on the board");
    for (index, rect) in rects {
        let Some(page) = window.app.page_textures.get(&index) else { continue };
        for line in super::story_caret::page_lines(&page.page, |p| p == paragraph_id) {
            if let Some((_, glyph)) = line.graphemes.iter().find(|(i, _)| *i == at) {
                return super::page_to_screen(*glyph, page.page.size, rect).center();
            }
        }
    }
    panic!("grapheme {at} of {paragraph_id} is not drawn");
}

fn shift_click(window: &mut Window, host: &mut Host, position: egui::Pos2) {
    let button = |pressed| Event::PointerButton { pos: position, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT };
    window.frame_with(host, 1.0, vec![Event::PointerMoved(position), button(true), button(false)], Modifiers::SHIFT);
    for _ in 0..12 {
        window.frame(host, 1.0, Vec::new());
    }
}

/// Shift+click off a paragraph's edit selects from the editor's caret to the grapheme clicked; Shift+click again moves the
/// selection's end there (Word). The click before a grapheme's middle puts the end before it.
#[test]
fn story_range_shift_click_selects_across_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사"), paragraph("아자차")]);
    let [first, second, third] = ["가나다라", "마바사", "아자차"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &first, 1);
    let at = point_of(&window, &second, 2) + egui::vec2(2.0, 0.0);
    shift_click(&mut window, &mut host, at);
    assert!(window.app.inline_text_edit.is_none());
    assert_eq!(spans(&window), [range(&first, 1, 4), range(&second, 0, 3)]);
    let at = point_of(&window, &third, 1) - egui::vec2(2.0, 0.0);
    shift_click(&mut window, &mut host, at);
    assert_eq!(spans(&window), [range(&first, 1, 4), range(&second, 0, 3), range(&third, 0, 1)]);
}

/// A drag that begins in a paragraph's edit and goes on into the next paragraphs selects across them, its end following
/// the pointer until the button is released.
#[test]
fn story_range_drag_selects_across_paragraphs() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사"), paragraph("아자차")]);
    let [first, second, third] = ["가나다라", "마바사", "아자차"].map(|text| id_of(&mut host, &id, text));
    edit(&mut window, &mut host, &first, 0);
    let start = point_of(&window, &first, 1) - egui::vec2(3.0, 0.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(start), button(start, true)]);
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(start + egui::vec2(4.0, 0.0))]);
    let middle = point_of(&window, &second, 1) + egui::vec2(3.0, 0.0);
    for _ in 0..8 {
        window.frame(&mut host, 1.0, vec![Event::PointerMoved(middle)]);
    }
    assert!(window.app.inline_text_edit.is_none(), "the drag left the edit");
    assert_eq!(spans(&window), [range(&first, 1, 4), range(&second, 0, 2)]);
    let end = point_of(&window, &third, 1) - egui::vec2(3.0, 0.0);
    for _ in 0..4 {
        window.frame(&mut host, 1.0, vec![Event::PointerMoved(end)]);
    }
    window.frame(&mut host, 1.0, vec![button(end, false)]);
    for _ in 0..6 {
        window.frame(&mut host, 1.0, Vec::new());
    }
    assert_eq!(spans(&window), [range(&first, 1, 4), range(&second, 0, 3), range(&third, 0, 1)]);
    assert!(window.app.story_drag.is_none(), "the drag ended with the button");
}

/// A drag that begins on a paragraph that is not edited (the usual drag) selects across paragraphs too; dragged back
/// into its paragraph it is that paragraph's edit with the characters selected.
#[test]
fn story_range_drag_from_a_click_that_opens_the_edit() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("가나다라"), paragraph("마바사")]);
    let [first, second] = ["가나다라", "마바사"].map(|text| id_of(&mut host, &id, text));
    let start = point_of(&window, &first, 1) - egui::vec2(3.0, 0.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(start), button(start, true)]);
    let end = point_of(&window, &second, 2) - egui::vec2(3.0, 0.0);
    for _ in 0..8 {
        window.frame(&mut host, 1.0, vec![Event::PointerMoved(end)]);
    }
    window.frame(&mut host, 1.0, vec![button(end, false)]);
    for _ in 0..6 {
        window.frame(&mut host, 1.0, Vec::new());
    }
    assert_eq!(spans(&window), [range(&first, 1, 4), range(&second, 0, 2)]);
    // A second drag, kept within the first paragraph.
    let back = point_of(&window, &first, 3) - egui::vec2(3.0, 0.0);
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(start), button(start, true)]);
    for _ in 0..6 {
        window.frame(&mut host, 1.0, vec![Event::PointerMoved(back)]);
    }
    window.frame(&mut host, 1.0, vec![button(back, false)]);
    for _ in 0..6 {
        window.frame(&mut host, 1.0, Vec::new());
    }
    assert_eq!(editor_selection(&window), (first.clone(), 1, 3));
}

// Record 388: typing, Delete, Backspace and Enter over a selection across paragraphs, as Word does them (measured:
// tests/word-oracle/paragraph_range_edit.py).

/// Three paragraphs: centred, plain, right-aligned.
pub(super) fn three(host: &mut Host) -> (String, Window, [String; 3]) {
    let (id, mut window) = document(host, vec![paragraph("가나다라"), paragraph("마바사"), paragraph("아자차")]);
    let ids = ["가나다라", "마바사", "아자차"].map(|text| id_of(host, &id, text));
    for (paragraph_id, align) in [(&ids[0], "center"), (&ids[2], "right")] {
        window.step(host, "doc.paragraph_format", json!({ "paragraph_id": paragraph_id, "align": align })).expect("aligned");
    }
    window.settled_draw(host, 1.0);
    (id, window, ids)
}

pub(super) fn select(window: &mut Window, host: &mut Host, anchor: (&str, u32), focus: (&str, u32)) {
    let point = |(paragraph_id, at): (&str, u32)| super::story_range::StoryPoint { paragraph_id: paragraph_id.to_owned(), at };
    let ctx = window.ctx.clone();
    window.app.set_story_range(&ctx, point(anchor), point(focus), 0);
    press(window, host, Vec::new());
    assert!(window.app.story_range().is_some(), "a selection across paragraphs");
}

/// The body's paragraphs that are not the template's empty last one: (text, alignment).
pub(super) fn body(host: &mut Host, id: &str) -> Vec<(String, String)> {
    let document = flow(host, id);
    super::story::body_paragraph_ids(&document)
        .into_iter()
        .filter_map(|p| designllm_flow::tree::find_paragraph(&document, &p).map(|p| (crate::app::doc_tree::paragraph_text(p), p.format.align.clone())))
        .filter(|(text, _)| !text.is_empty())
        .collect()
}

pub(super) fn pair(text: &str, align: &str) -> (String, String) {
    (text.to_owned(), align.to_owned())
}

/// Typing over a selection from inside the first paragraph to inside the third: one paragraph with the first one's
/// properties, the caret after the typed text, and the keys typed with it go on there. One change; one undo takes it back.
#[test]
fn story_range_typing_joins_the_paragraphs_with_the_first_ones_properties() {
    let mut host = Host::start();
    let (id, mut window, [first, _, third]) = three(&mut host);
    select(&mut window, &mut host, (&first, 2), (&third, 1));
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, vec![Event::Text("X".into()), Event::Text("Y".into())]);
    assert_eq!(body(&mut host, &id), [pair("가나XY자차", "center")]);
    assert_eq!(editor_selection(&window), (first.clone(), 4, 4));
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 2, "the replacement, then the Y typed in the edit");
    window.step(&mut host, "edit.undo", json!({})).expect("undo Y");
    window.step(&mut host, "edit.undo", json!({})).expect("undo the replacement");
    assert_eq!(body(&mut host, &id), [pair("가나다라", "center"), pair("마바사", "left"), pair("아자차", "right")]);
}

/// From the first paragraph's start, the joined paragraph keeps the last one's properties (measured).
#[test]
fn story_range_typing_from_the_first_paragraphs_start_keeps_the_last_ones_properties() {
    let mut host = Host::start();
    let (id, mut window, [first, _, third]) = three(&mut host);
    select(&mut window, &mut host, (&third, 1), (&first, 0));
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    assert_eq!(body(&mut host, &id), [pair("X자차", "right")]);
    assert_eq!(editor_selection(&window), (third.clone(), 1, 1));
}

/// Delete and Backspace take the selected text and the paragraphs inside it, and leave the first and the last paragraph
/// apart, each with its own properties (measured).
#[test]
fn story_range_delete_leaves_the_end_paragraphs_apart() {
    for key_pressed in [Key::Delete, Key::Backspace] {
        let mut host = Host::start();
        let (id, mut window, [first, _, third]) = three(&mut host);
        select(&mut window, &mut host, (&first, 2), (&third, 1));
        press(&mut window, &mut host, vec![key(key_pressed, Modifiers::NONE)]);
        assert_eq!(body(&mut host, &id), [pair("가나", "center"), pair("자차", "right")], "{key_pressed:?}");
        assert_eq!(editor_selection(&window), (first.clone(), 2, 2));
    }
}

/// Enter: the selection goes and the paragraph ends there; both halves have the first paragraph's properties (measured).
#[test]
fn story_range_enter_replaces_the_selection_with_a_paragraph_end() {
    let mut host = Host::start();
    let (id, mut window, [first, second, _]) = three(&mut host);
    select(&mut window, &mut host, (&first, 2), (&second, 1));
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(body(&mut host, &id), [pair("가나", "center"), pair("바사", "center"), pair("아자차", "right")]);
    let (paragraph, anchor, caret) = editor_selection(&window);
    assert_ne!(paragraph, first);
    assert_eq!((anchor, caret), (0, 0));
}

/// A selection that ends at a paragraph's start leaves that paragraph (measured: its mark before it stays).
#[test]
fn story_range_ending_at_a_paragraph_start_leaves_that_paragraph() {
    let mut host = Host::start();
    let (id, mut window, [first, _, third]) = three(&mut host);
    select(&mut window, &mut host, (&first, 2), (&third, 0));
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    assert_eq!(body(&mut host, &id), [pair("가나X", "center"), pair("아자차", "right")]);
}

/// 모두 선택: typing leaves one paragraph, the body's last, with its properties; Delete leaves it empty without its direct
/// properties (measured). The saved file has that one paragraph.
#[test]
fn story_range_typing_or_deleting_over_select_all_leaves_one_paragraph() {
    let mut host = Host::start();
    let (id, mut window, _) = three(&mut host);
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    assert_eq!(body(&mut host, &id), [pair("X", "left")]);
    let (xml, reopened) = super::story_enter_tests::save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(super::story_enter_tests::paragraph_texts(&xml), ["X"], "{xml}");
    assert_eq!(reopened, ["X"]);

    let mut host = Host::start();
    let (id, mut window, [_, _, third]) = three(&mut host);
    // The body ends with the right-aligned paragraph here: select all, then Delete.
    let last = super::story::body_paragraph_ids(&flow(&mut host, &id)).last().cloned().expect("a last paragraph");
    window.step(&mut host, "doc.paragraph_format", json!({ "paragraph_id": last, "align": "right" })).expect("aligned");
    let _ = third;
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
    let document = flow(&mut host, &id);
    let ids = super::story::body_paragraph_ids(&document);
    assert_eq!(ids.as_slice(), std::slice::from_ref(&last), "one paragraph left");
    let p = designllm_flow::tree::find_paragraph(&document, &last).expect("the paragraph");
    assert_eq!((crate::app::doc_tree::paragraph_text(p).as_str(), p.format.align.as_str()), ("", "left"), "no direct alignment");
}

/// Shift+PageDown moves the selection's end a screen down, and the board with it.
#[test]
fn story_range_shift_page_down_extends_a_screen() {
    let mut host = Host::start();
    let blocks = (0..90).map(|index| paragraph(&format!("문단 {index}"))).collect();
    let (id, mut window) = document(&mut host, blocks);
    let first = id_of(&mut host, &id, "문단 0");
    edit(&mut window, &mut host, &first, 1);
    let pan = window.app.view_ref().pan.y;
    press(&mut window, &mut host, vec![key(Key::PageDown, Modifiers::SHIFT)]);
    let spans = spans(&window);
    assert!(spans.len() > 3, "{spans:?}");
    assert_eq!(spans.first(), Some(&range(&first, 1, 4)));
    assert!(window.app.view_ref().pan.y < pan, "the board scrolled");
    let before = spans.len();
    press(&mut window, &mut host, vec![key(Key::PageDown, Modifiers::SHIFT)]);
    assert!(spans_len(&window) > before);
}

fn spans_len(window: &Window) -> usize {
    window.app.story_text_ranges().len()
}

/// A drag held below the board scrolls it, and the selection's end goes on with it.
#[test]
fn story_range_drag_below_the_board_scrolls() {
    let mut host = Host::start();
    let blocks = (0..90).map(|index| paragraph(&format!("문단 {index}"))).collect();
    let (id, mut window) = document(&mut host, blocks);
    let first = id_of(&mut host, &id, "문단 0");
    let start = point_of(&window, &first, 1) - egui::vec2(3.0, 0.0);
    let board = window.app.board_rect.expect("the board");
    let below = egui::pos2(start.x, board.bottom() + 60.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(start), button(start, true)]);
    window.frame(&mut host, 1.0, vec![Event::PointerMoved(below)]);
    let pan = window.app.view_ref().pan.y;
    let reached = spans_len(&window);
    for _ in 0..30 {
        window.frame(&mut host, 1.0, Vec::new());
    }
    assert!(window.app.view_ref().pan.y < pan - 100.0, "the board scrolled while the pointer was held below it");
    assert!(spans_len(&window) > reached, "the selection went on");
    window.frame(&mut host, 1.0, vec![button(below, false)]);
}
