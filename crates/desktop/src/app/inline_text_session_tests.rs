//! The document text editor's caret is a selection only while the editor has the focus, and a closed inline text session
//! leaves no protected draft behind.

use super::test_support::{canvas_with_page, Harness, Host, Window};
use super::*;
use eframe::egui::RawInput;

/// A paragraph range chosen in the outline or by find, with the document text editor not focused (no inline edit open).
fn unfocused_paragraph_selection() -> (Harness, TextRange) {
    let mut harness = Harness::new();
    harness.open_document("canvas", 1);
    let _ = harness.sent();
    let range = TextRange { paragraph_id: "p1".into(), start: 1, end: 3 };
    harness.app.text_target = Some(TextTarget::Paragraph { paragraph_id: "p1".into(), original: "Hello".into(), editable: true });
    harness.app.text_draft = "Hello".into();
    harness.app.context.as_mut().expect("context").selection = Selection { node_ids: Vec::new(), text_range: Some(range.clone()) };
    (harness, range)
}

#[test]
fn an_unfocused_document_editor_does_not_collapse_the_chosen_range() {
    let (mut harness, range) = unfocused_paragraph_selection();
    let ctx = harness.ctx.clone();
    let before = serde_json::to_value(&harness.app.local_selection).expect("selection JSON");
    for _ in 0..3 {
        eframe::App::raw_input_hook(&mut harness.app, &ctx, &mut RawInput::default());
    }
    assert!(harness.sent().iter().all(|request| request.1 != "selection.set"), "no caret of the closed editor is sent");
    assert_eq!(serde_json::to_value(&harness.app.local_selection).expect("selection JSON"), before, "nor asked for");
    let kept = harness.app.context.as_ref().and_then(|context| context.selection.text_range.clone()).expect("the chosen range");
    assert_eq!((kept.paragraph_id, kept.start, kept.end), (range.paragraph_id, range.start, range.end));
}

#[test]
fn a_focused_document_editor_sends_its_caret_once() {
    let (mut harness, _) = unfocused_paragraph_selection();
    let ctx = harness.ctx.clone();
    ctx.memory_mut(|memory| memory.request_focus(harness.app.text_editor_id));
    for _ in 0..3 {
        eframe::App::raw_input_hook(&mut harness.app, &ctx, &mut RawInput::default());
    }
    let sent = harness.sent();
    let selections: Vec<_> = sent.iter().filter(|request| request.1 == "selection.set").collect();
    assert_eq!(selections.len(), 1, "the caret is asked for once while its answer is on the way: {selections:?}");
    assert_eq!(selections[0].2["selection"]["text_range"]["paragraph_id"], "p1");
}

#[test]
fn a_finished_inline_edit_leaves_no_protected_draft_behind() {
    let mut host = Host::start();
    let canvas = canvas_with_page(&mut host, "Inline");
    let node = serde_json::from_value(json!({"id": "text-1", "kind": "text", "text": "원문",
        "bounds": {"x": 0, "y": 0, "width": 3000000, "height": 1200000}})).expect("a text node");
    host.apply(&canvas, vec![Operation::AddNode { page_id: "page-1".into(), parent_id: None, node }], [Intent::Content].into()).expect("the text");
    let mut window = Window::open(&mut host, &canvas);
    window.draw(&mut host, 1.0);
    assert!(window.app.begin_inline_text_edit(&window.ctx, "text-1", 0, None), "the text opens for editing");
    // The session's change was committed: its committed text moved on from the text the target opened with.
    window.app.inline_text_edit.as_mut().expect("inline session").committed_text = "새 글".into();
    window.app.text_draft = "새 글".into();
    window.app.finish_inline_text_edit();
    assert!(window.app.inline_text_edit.is_none(), "nothing is pending, so the session closes");
    assert_eq!(window.app.text_draft, "새 글");
    assert!(
        matches!(window.app.text_target.as_ref(), Some(TextTarget::Node { original, .. }) if original == "새 글"),
        "the committed text is the target's original"
    );
    assert!(!window.app.protect_text_draft(), "agent follow and live view are not held back by a closed session");
}
