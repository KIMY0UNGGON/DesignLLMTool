//! Copy and paste in a Word document opened from disk (record 395), driven through the window's input path: a copy inside one
//! paragraph keeps its character formatting, a copy carries its links and inline pictures, and a paste goes into a table cell.
//! The saved file is read back; Word writes the same for the same paste (`tests/word-oracle/paragraph_copy_objects.py`).

use eframe::egui::{Event, Key, Modifiers};

use super::story_enter_tests::{edit, id_of, key, press, save_and_reopen};
use super::story_range_tests::select;
use super::story_split_tests::{body_paragraphs, open_docx, picture};
use super::test_support::Host;

const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

const LINK: &str = r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:t>LINK</w:t></w:r></w:hyperlink>"#;

fn source() -> String {
    format!(
        r#"<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t xml:space="preserve">ab </w:t></w:r><w:bookmarkEnd w:id="0"/><w:r><w:rPr><w:b/></w:rPr><w:t>BOLD</w:t></w:r>{LINK}{}<w:r><w:t>z</w:t></w:r></w:p>"#,
        picture(1)
    )
}

/// The source paragraph's id: the one with "BOLD" in it (its text has the picture's character).
fn source_id(host: &mut Host, id: &str) -> String {
    let document = super::story_enter_tests::flow(host, id);
    super::story::body_paragraph_ids(&document)
        .into_iter()
        .find(|p| designllm_flow::tree::find_paragraph(&document, p).is_some_and(|p| p.runs.iter().any(|run| run.text == "BOLD")))
        .expect("the source paragraph")
}

fn end_edit(window: &mut super::test_support::Window, host: &mut Host) {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
}

/// Ctrl+C over "n BO" inside "plain BOLD", then Ctrl+V at the end of "Second": the copied "BO" stays bold.
#[test]
fn story_copy_inside_a_paragraph_keeps_its_bold() {
    let mut host = Host::start();
    let body = r#"<w:p><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>BOLD</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#;
    let (id, mut window) = open_docx(&mut host, body, false);
    let (first, second) = (id_of(&mut host, &id, "plain BOLD"), id_of(&mut host, &id, "Second"));
    edit(&mut window, &mut host, &first, 4);
    let shift_right = || key(Key::ArrowRight, Modifiers::SHIFT);
    press(&mut window, &mut host, vec![shift_right(), shift_right(), shift_right(), shift_right()]);
    press(&mut window, &mut host, vec![Event::Copy]);
    let copied = window.copied.clone().expect("copied");
    assert_eq!(copied, "n BO");
    end_edit(&mut window, &mut host);
    edit(&mut window, &mut host, &second, 6);
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let pasted = &body_paragraphs(&xml)[1];
    assert!(pasted.contains(r#"<w:t xml:space="preserve">n </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">BO</w:t>"#), "{xml}");
    assert_eq!(reopened[..2], ["plain BOLD", "Secondn BO"]);
}

/// A copy across paragraphs that holds a link and a picture, pasted at the end of "Third": the link and the picture come with
/// it (the picture with its own drawing id), the bookmark does not.
#[test]
fn story_copy_carries_a_link_and_a_picture() {
    let mut host = Host::start();
    let body = format!(r#"{}<w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#, source());
    let (id, mut window) = open_docx(&mut host, &body, false);
    let (from, second, third) = (source_id(&mut host, &id), id_of(&mut host, &id, "Second"), id_of(&mut host, &id, "Third"));
    select(&mut window, &mut host, (&from, 1), (&second, 0));
    press(&mut window, &mut host, vec![Event::Copy]);
    let copied = window.copied.clone().expect("copied");
    assert_eq!(copied, format!("b BOLDLINKz{NEWLINE}"), "the picture is not text");
    edit(&mut window, &mut host, &third, 5);
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    let pasted = paragraphs.iter().find(|p| p.contains(">Third</w:t>")).expect("Third");
    assert!(pasted.contains(r#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">BOLD</w:t>"#), "{xml}");
    assert!(pasted.contains(r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:t xml:space="preserve">LINK</w:t></w:r></w:hyperlink>"#), "{xml}");
    assert!(pasted.contains(r#"<wp:docPr id="2" name="Picture 1"/>"#) && !pasted.contains("bookmarkStart"), "{xml}");
    assert_eq!(xml.matches("bookmarkStart").count(), 1, "{xml}");
    assert_eq!(paragraphs.len(), 4, "the copied paragraph end makes a paragraph: {xml}");
}

/// Pasting in a table cell: text with a line break makes a second paragraph in the cell, and a copy with a link and a picture
/// goes into the cell with them (Word: copy_to_cell, copy_paragraphs_to_cell).
#[test]
fn story_paste_in_a_table_cell() {
    let mut host = Host::start();
    let table = r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>cell2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    let body = format!(r#"{}<w:p><w:r><w:t>Second</w:t></w:r></w:p>{table}<w:p/>"#, source());
    let (id, mut window) = open_docx(&mut host, &body, false);
    let (from, second, cell) = (source_id(&mut host, &id), id_of(&mut host, &id, "Second"), id_of(&mut host, &id, "cell"));
    edit(&mut window, &mut host, &cell, 2);
    press(&mut window, &mut host, vec![Event::Paste("X\r\nY".into())]);
    end_edit(&mut window, &mut host);
    select(&mut window, &mut host, (&from, 1), (&second, 0));
    press(&mut window, &mut host, vec![Event::Copy]);
    let copied = window.copied.clone().expect("copied");
    let y = id_of(&mut host, &id, "Yll");
    edit(&mut window, &mut host, &y, 3);
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let first_cell = &xml[xml.find("<w:tc>").or_else(|| xml.find("<w:tc ")).expect("a cell")..xml.find("</w:tc>").expect("a cell end")];
    let cell_paragraphs = first_cell.matches("<w:p>").count() + first_cell.matches("<w:p ").count();
    assert_eq!(cell_paragraphs, 3, "ceX / Yll and the copy / the copied paragraph end, in the cell: {xml}");
    assert!(first_cell.contains(r#"<w:hyperlink w:anchor="mark" w:history="1">"#) && first_cell.contains(r#"<wp:docPr id="2" "#), "{xml}");
    assert_eq!(xml.matches("<w:tc>").count() + xml.matches("<w:tc ").count(), 2, "{xml}");
}

/// With Track Changes on, the link `LINK` selected with Shift+Right, copied with Ctrl+C and pasted with Ctrl+V at the end of
/// "Second" keeps its link as Word writes it (413, `tests/word-oracle/tracked_paste_link.py`): one `w:ins` around a
/// `HYPERLINK \l "mark"` field (no `\h`: the link has `w:history`) whose result is `LINK`. The file opened again reads
/// `SecondLINK`; Reject All (`doc.revisions`) leaves `Second` with no field and no link.
#[test]
fn story_copy_of_a_link_pasted_with_tracking_on_keeps_the_link() {
    let mut host = Host::start();
    let body = format!(
        r#"<w:p><w:r><w:t>A</w:t></w:r>{LINK}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t>Second</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>"#
    );
    let (id, mut window) = open_docx(&mut host, &body, true);
    let (first, second) = (id_of(&mut host, &id, "ALINKB"), id_of(&mut host, &id, "Second"));
    edit(&mut window, &mut host, &first, 1);
    let shift_right = || key(Key::ArrowRight, Modifiers::SHIFT);
    press(&mut window, &mut host, vec![shift_right(), shift_right(), shift_right(), shift_right()]);
    press(&mut window, &mut host, vec![Event::Copy]);
    let copied = window.copied.clone().expect("copied");
    assert_eq!(copied, "LINK");
    end_edit(&mut window, &mut host);
    edit(&mut window, &mut host, &second, 6);
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let pasted = body_paragraphs(&xml)[1].replace(r#" xml:space="preserve""#, "");
    let field = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> HYPERLINK \l "mark" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LINK</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins>"#;
    assert!(pasted.contains(r#"w:author="DesignLLMTool""#) && pasted.contains(&format!(r#"Z">{field}"#)), "{xml}");
    assert!(!pasted.contains("<w:hyperlink"), "{xml}");
    assert_eq!(reopened[..2], ["ALINKB", "SecondLINK"]);
    window.step(&mut host, "doc.revisions", serde_json::json!({ "accept": false })).expect("reject all");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let rejected = &body_paragraphs(&xml)[1];
    assert!(!rejected.contains("fldChar") && !rejected.contains("<w:hyperlink") && !rejected.contains("<w:ins "), "{xml}");
    assert_eq!(reopened[..2], ["ALINKB", "Second"]);
}
