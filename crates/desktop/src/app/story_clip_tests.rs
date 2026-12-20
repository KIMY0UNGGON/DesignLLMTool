//! Copy, cut and paste across a Word document's paragraphs (record 389), driven through the window's input path.

use designllm_contracts::{Intent, Operation, StylePatch, TextRange};
use eframe::egui::Event;
use serde_json::json;

use super::link_flow_tests::paragraph;
use super::story_range_tests::{body, bold_marks, document, editor_selection, flow, id_of, pair, press, select, three};
use super::test_support::Host;

const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// The body's paragraphs' style ids, empty ones included (the template's last one left out).
fn styles(host: &mut Host, id: &str) -> Vec<(String, Option<String>)> {
    let document = flow(host, id);
    let mut out: Vec<(String, Option<String>)> = super::story::body_paragraph_ids(&document)
        .into_iter()
        .filter_map(|p| designllm_flow::tree::find_paragraph(&document, &p).map(|p| (crate::app::doc_tree::paragraph_text(p), p.style_ref.clone())))
        .collect();
    out.pop();
    out
}

/// Ctrl+C over a selection from inside the first paragraph to inside the second puts its text on the clipboard, one line
/// per paragraph, and leaves the document and the selection. Ctrl+V of it in the middle of the third paragraph ends that
/// paragraph at the line break: the first line joins the text before the caret and takes the copied mark's properties
/// (centred), the last joins the text after it and keeps the third's (right), and the bold of the copied text stays.
/// One change; one undo takes it back. The saved file has the paragraphs as `w:p`.
#[test]
fn story_clip_copy_and_paste_keeps_the_copied_marks_and_formatting() {
    let mut host = Host::start();
    let (id, mut window, [first, second, third]) = three(&mut host);
    let bold = StylePatch { bold: Some(true), ..StylePatch::default() };
    host.apply(&id, vec![Operation::SetTextStyleRange { range: TextRange { paragraph_id: second.clone(), start: 0, end: 1 }, patch: bold }], [Intent::Design].into_iter().collect())
        .expect("bold");
    refresh(&mut window, &mut host);
    select(&mut window, &mut host, (&first, 2), (&second, 2));
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, vec![Event::Copy]);
    assert_eq!(window.copied.as_deref(), Some(format!("다라{NEWLINE}마바").as_str()));
    assert_eq!(host.artifact(&id).revision, revision, "copying changes nothing");
    assert!(window.app.story_range().is_some(), "the selection stays");

    super::story_range_tests::edit(&mut window, &mut host, &third, 1);
    let copied = window.copied.clone().expect("copied");
    press(&mut window, &mut host, vec![Event::Paste(copied), Event::Text("Q".into())]);
    assert_eq!(
        body(&mut host, &id),
        [pair("가나다라", "center"), pair("마바사", "left"), pair("아다라", "center"), pair("마바Q자차", "right")]
    );
    let last = id_of(&mut host, &id, "마바Q자차");
    assert_eq!(bold_marks(&mut host, &id, &last), "*바Q자차", "the copied bold stays; the typed Q takes the caret's");
    assert_eq!(editor_selection(&window), (last.clone(), 3, 3), "the caret after the pasted text and the Q typed with it");
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 2, "the paste, then the Q typed in the edit");
    let (xml, reopened) = super::story_enter_tests::save_and_reopen(&mut window, &mut host, &id);
    let saved = super::story_enter_tests::paragraph_texts(&xml);
    assert!(saved.windows(2).any(|pair| pair == ["아다라", "마바Q자차"]), "two w:p: {saved:?}");
    assert!(reopened.iter().any(|text| text == "아다라") && reopened.iter().any(|text| text == "마바Q자차"), "{reopened:?}");
    window.step(&mut host, "edit.undo", json!({})).expect("undo Q");
    window.step(&mut host, "edit.undo", json!({})).expect("undo the paste");
    assert_eq!(body(&mut host, &id), [pair("가나다라", "center"), pair("마바사", "left"), pair("아자차", "right")]);
}

/// Text from elsewhere (not this app's copy) pastes plain: every paragraph it makes takes the edited paragraph's properties.
#[test]
fn story_clip_plain_text_takes_the_edited_paragraphs_properties() {
    let mut host = Host::start();
    let (id, mut window, [first, _, _]) = three(&mut host);
    super::story_range_tests::edit(&mut window, &mut host, &first, 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, vec![Event::Paste("X\r\nY\nZ".into())]);
    assert_eq!(
        body(&mut host, &id),
        [pair("가나X", "center"), pair("Y", "center"), pair("Z다라", "center"), pair("마바사", "left"), pair("아자차", "right")]
    );
    assert_eq!(editor_selection(&window).1, 1, "the caret after Z");
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
}

/// Ctrl+X over a selection copies it and deletes it as Delete does (the end paragraphs stay apart). Ctrl+V over another
/// selection across paragraphs takes that selection away; the paragraph left keeps the last selected paragraph's
/// properties (Word keeps that paragraph's mark), and the copied mark gives the first line its properties.
#[test]
fn story_clip_cut_and_paste_over_a_selection() {
    let mut host = Host::start();
    let (id, mut window, [first, second, third]) = three(&mut host);
    select(&mut window, &mut host, (&first, 2), (&second, 1));
    press(&mut window, &mut host, vec![Event::Cut]);
    assert_eq!(window.copied.as_deref(), Some(format!("다라{NEWLINE}마").as_str()));
    assert_eq!(body(&mut host, &id), [pair("가나", "center"), pair("바사", "left"), pair("아자차", "right")]);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    select(&mut window, &mut host, (&first, 1), (&third, 1));
    let copied = window.copied.clone().expect("cut");
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    assert_eq!(body(&mut host, &id), [pair("가다라", "center"), pair("마자차", "right")]);
    let _ = second;
}

/// Plain text ending with a line break pasted at the end of a heading: the empty paragraph it makes keeps the heading's
/// style (a paste is not Enter, which gives the style's next one).
#[test]
fn story_clip_paste_at_a_headings_end_keeps_its_style() {
    let mut host = Host::start();
    let (id, mut window) = document(&mut host, vec![paragraph("제목"), paragraph("본문")]);
    let heading = id_of(&mut host, &id, "제목");
    host.apply(&id, vec![Operation::SetParagraphStyle { paragraph_id: heading.clone(), style: "heading 1".into() }], [Intent::Design].into_iter().collect())
        .expect("a heading");
    refresh(&mut window, &mut host);
    let style = styles(&mut host, &id)[0].1.clone();
    assert!(style.is_some(), "the heading has a style");
    super::story_range_tests::edit(&mut window, &mut host, &heading, 2);
    press(&mut window, &mut host, vec![Event::Paste("X\n".into())]);
    let after = styles(&mut host, &id);
    assert_eq!(after[0], ("제목X".to_owned(), style.clone()));
    assert_eq!(after[1], (String::new(), style.clone()), "the empty paragraph keeps the heading's style (its w:next is Normal): {after:?}");
}

/// The window picks up a change made by another client.
fn refresh(window: &mut super::test_support::Window, host: &mut Host) {
    window.app.last_event_poll = std::time::Instant::now() - std::time::Duration::from_secs(3);
    window.app.poll_events();
    window.settled_draw(host, 1.0);
}

/// 모두 선택, Ctrl+C, then plain text pasted over 모두 선택 leaves only it; the copy pasted back over 모두 선택 brings
/// the paragraphs back with their properties.
#[test]
fn story_clip_select_all_copy_and_paste_back() {
    let mut host = Host::start();
    let (id, mut window, _) = three(&mut host);
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, vec![Event::Copy]);
    let copied = window.copied.clone().expect("copied");
    assert_eq!(copied, ["가나다라", "마바사", "아자차", ""].join(NEWLINE), "the body's empty last paragraph is a last empty line");
    press(&mut window, &mut host, vec![Event::Paste("A\nB".into())]);
    assert_eq!(body(&mut host, &id), [pair("A", "left"), pair("B", "left")]);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    window.step(&mut host, "edit.select_all", json!({})).expect("select all");
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    assert_eq!(body(&mut host, &id), [pair("가나다라", "center"), pair("마바사", "left"), pair("아자차", "right")]);
}
