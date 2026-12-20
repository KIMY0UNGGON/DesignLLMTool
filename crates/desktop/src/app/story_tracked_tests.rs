//! Joins and range edits in a Word document that tracks changes (record 394), driven by keys through the window's input path;
//! the saved file is read back. Word marks the first paragraph's mark deleted (`w:pPr/w:rPr/w:del`) and keeps both paragraphs
//! in the file (measured, `tests/word-oracle/paragraph_tracked_join.py`).

use eframe::egui::{Event, Key, Modifiers};

use super::story_enter_tests::{caret, edit, id_of, key, press, save_and_reopen};
use super::story_range_tests::select;
use super::story_split_tests::{body_paragraphs, open_docx};
use super::test_support::Host;

/// The `w:p` of `paragraphs` that holds the shown text `text` (its `w:t` contents joined; deleted text is not counted).
fn holding<'a>(paragraphs: &'a [String], text: &str) -> &'a str {
    paragraphs
        .iter()
        .find(|p| {
            let mut shown = String::new();
            let mut rest = p.as_str();
            while let Some(open) = rest.find("<w:t") {
                rest = &rest[open..];
                if rest.starts_with("<w:t>") || rest.starts_with("<w:t ") {
                    let content = &rest[rest.find('>').unwrap_or(0) + 1..];
                    let end = content.find("</w:t>").unwrap_or(0);
                    shown.push_str(&content[..end]);
                    rest = &content[end..];
                } else {
                    rest = &rest[4..];
                }
            }
            shown == text
        })
        .unwrap_or_else(|| panic!("a paragraph showing {text:?}: {paragraphs:?}"))
}

fn deleted_mark(paragraph: &str) -> bool {
    paragraph.find("</w:pPr>").is_some_and(|end| paragraph[..end].contains("<w:rPr><w:del "))
}

/// Backspace at the start of a paragraph: the mark before it is a tracked deletion, the caret goes to the end of the paragraph
/// before, and text typed there is a tracked insertion in that paragraph (Word: join_backspace).
#[test]
fn story_tracked_backspace_deletes_the_mark_before() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, true);
    let (first, second) = (id_of(&mut host, &id, "First"), id_of(&mut host, &id, "Second"));
    edit(&mut window, &mut host, &second, 0);
    press(&mut window, &mut host, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 5));
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "both paragraphs stay in the file: {xml}");
    let first_xml = holding(&paragraphs, "FirstX");
    assert!(deleted_mark(first_xml), "{xml}");
    assert!(first_xml.contains(">X</w:t></w:r></w:ins>"), "X is a tracked insertion: {xml}");
    assert!(!deleted_mark(holding(&paragraphs, "Second")), "{xml}");
    assert_eq!(reopened, ["FirstX", "Second"]);
}

/// Delete at a paragraph's end does the same to its own mark (Word: join_delete).
#[test]
fn story_tracked_delete_deletes_the_paragraphs_mark() {
    let mut host = Host::start();
    let (id, mut window) = open_docx(&mut host, r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, true);
    let first = id_of(&mut host, &id, "First");
    edit(&mut window, &mut host, &first, 5);
    press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert!(deleted_mark(holding(&paragraphs, "First")), "{xml}");
    assert!(!deleted_mark(holding(&paragraphs, "Second")), "{xml}");
}

/// Typing over "rst¶Sec": the selected text is a tracked deletion, the first mark is deleted, the typed text is a tracked
/// insertion (Word: range_type).
#[test]
fn story_tracked_typing_over_paragraphs() {
    let mut host = Host::start();
    let body = r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#;
    let (id, mut window) = open_docx(&mut host, body, true);
    let (first, second) = (id_of(&mut host, &id, "First"), id_of(&mut host, &id, "Second"));
    select(&mut window, &mut host, (&first, 2), (&second, 3));
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert!(xml.contains(">rst</w:delText>") && xml.contains(">Sec</w:delText>"), "{xml}");
    assert!(xml.contains(">X</w:t></w:r></w:ins>"), "{xml}");
    assert!(deleted_mark(holding(&paragraphs, "FiX")), "{xml}");
    assert!(!deleted_mark(holding(&paragraphs, "ond")), "{xml}");
    assert_eq!(reopened, ["FiX", "ond", "Third"]);
}

/// Delete over "rst¶Second¶Th": with tracking on the first and the last paragraph are joined too (Word: range_delete_three);
/// the middle paragraph's text and mark are tracked deletions.
#[test]
fn story_tracked_delete_over_three_paragraphs() {
    let mut host = Host::start();
    let body = r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#;
    let (id, mut window) = open_docx(&mut host, body, true);
    let (first, third) = (id_of(&mut host, &id, "First"), id_of(&mut host, &id, "Third"));
    select(&mut window, &mut host, (&first, 2), (&third, 2));
    press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 3, "{xml}");
    assert!(xml.contains(">rst</w:delText>") && xml.contains(">Second</w:delText>") && xml.contains(">Th</w:delText>"), "{xml}");
    assert!(deleted_mark(&paragraphs[0]) && deleted_mark(&paragraphs[1]) && !deleted_mark(&paragraphs[2]), "{xml}");
}
