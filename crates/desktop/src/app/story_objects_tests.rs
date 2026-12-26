//! Typing, Enter, Backspace and Delete next to a picture, a field, a link, a bookmark and a footnote reference in a Word
//! paragraph (record 410), driven by keys through the window's input path on a file opened from disk; the saved file is read
//! back and opened again. Word's results are from `tests/word-oracle/inline_object_keys.py`.

use eframe::egui::{Event, Key, Modifiers};

use super::story_enter_tests::{caret, edit, key, press, save_and_reopen};
use super::story_split_tests::{body_paragraphs, open_docx, picture};
use super::test_support::Host;

const FLD_SIMPLE: &str = r#"<w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple>"#;

/// The paragraph `A` + `object` + `B`, its edit opened at `at`, `keys` pressed one frame each; the saved body's `w:p`
/// elements and the paragraph texts of the file opened again.
fn keys_next_to(object: &str, at: u32, keys: Vec<Vec<Event>>) -> (Vec<String>, Vec<String>) {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{object}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#);
    let (id, mut window) = open_docx(&mut host, &body, false);
    let document = super::story_enter_tests::flow(&mut host, &id);
    let first = super::story::body_paragraph_ids(&document)[0].clone();
    edit(&mut window, &mut host, &first, at);
    for events in keys {
        press(&mut window, &mut host, events);
    }
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    (body_paragraphs(&xml), reopened)
}

fn text(value: &str) -> Vec<Event> {
    vec![Event::Text(value.into())]
}

fn backspace() -> Vec<Event> {
    vec![key(Key::Backspace, Modifiers::NONE)]
}

fn delete() -> Vec<Event> {
    vec![key(Key::Delete, Modifiers::NONE)]
}

fn enter() -> Vec<Event> {
    vec![key(Key::Enter, Modifiers::NONE)]
}

/// The edit of a paragraph with a picture opens, its text one U+FFFC for the picture; X typed after the picture and before it
/// stays outside it (Word: `A/XB`, `AX/B`).
#[test]
fn story_object_typing_next_to_a_picture() {
    let (after, reopened) = keys_next_to(&picture(1), 2, vec![text("X")]);
    assert!(after[0].contains("<w:drawing>") && after[0].find("<w:drawing>") < after[0].find(">X"), "{after:?}");
    assert!(reopened[0].starts_with('A') && reopened[0].ends_with("XB"), "{reopened:?}");
    let (before, _) = keys_next_to(&picture(1), 1, vec![text("X")]);
    assert!(before[0].find(">AX<").or(before[0].find(">X<")) < before[0].find("<w:drawing>"), "{before:?}");
}

/// Backspace after a picture selects it (Word: the picture is selected, nothing goes); a second Backspace deletes it. Delete
/// before it deletes it at once. The saved file has no drawing and no picture relationship is left in the paragraph.
#[test]
fn story_object_backspace_selects_then_deletes_a_picture_and_delete_deletes_it() {
    let (once, _) = keys_next_to(&picture(1), 2, vec![backspace()]);
    assert!(once[0].contains("<w:drawing>"), "the first Backspace selects the picture: {once:?}");
    let (twice, reopened) = keys_next_to(&picture(1), 2, vec![backspace(), backspace()]);
    assert!(!twice[0].contains("<w:drawing>"), "{twice:?}");
    assert_eq!(reopened, ["AB", "Next"]);
    let (deleted, reopened) = keys_next_to(&picture(1), 1, vec![delete()]);
    assert!(!deleted[0].contains("<w:drawing>"), "{deleted:?}");
    assert_eq!(reopened, ["AB", "Next"]);
}

/// Enter after a picture and before it splits the paragraph there (Word: `A/` | `B`, `A` | `/B`).
#[test]
fn story_object_enter_next_to_a_picture() {
    let (after, _) = keys_next_to(&picture(1), 2, vec![enter()]);
    assert_eq!(after.len(), 3, "{after:?}");
    assert!(after[0].contains("<w:drawing>") && after[1].contains(">B<") && !after[1].contains("<w:drawing>"), "{after:?}");
    let (before, _) = keys_next_to(&picture(1), 1, vec![enter()]);
    assert!(!before[0].contains("<w:drawing>") && before[1].contains("<w:drawing>"), "{before:?}");
}

/// A simple field is one character: typed around, Backspace after it selects it and a second deletes it, Delete before it
/// deletes it (Word: `A1XB`, `AX1B`; `A1B` then `AB`; `AB`).
#[test]
fn story_object_keys_next_to_a_simple_field() {
    let (typed, reopened) = keys_next_to(FLD_SIMPLE, 2, vec![text("X")]);
    assert!(typed[0].contains("<w:fldSimple") && typed[0].find("</w:fldSimple>") < typed[0].find(">X"), "{typed:?}");
    assert_eq!(reopened[0].chars().last(), Some('B'));
    let (once, _) = keys_next_to(FLD_SIMPLE, 2, vec![backspace()]);
    assert!(once[0].contains("<w:fldSimple"), "{once:?}");
    let (twice, _) = keys_next_to(FLD_SIMPLE, 2, vec![backspace(), backspace()]);
    assert!(!twice[0].contains("fldSimple"), "{twice:?}");
    let (deleted, reopened) = keys_next_to(FLD_SIMPLE, 1, vec![delete()]);
    assert!(!deleted[0].contains("fldSimple"), "{deleted:?}");
    assert_eq!(reopened, ["AB", "Next"]);
}

/// Text typed between two letters of a link joins the link (Word: `L` `X` `M` in one `w:hyperlink`).
#[test]
fn story_object_typing_inside_a_link_joins_it() {
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let (typed, reopened) = keys_next_to(link, 2, vec![text("X")]);
    let inside = &typed[0][typed[0].find("<w:hyperlink").unwrap()..typed[0].find("</w:hyperlink>").unwrap()];
    assert!(inside.contains("LXM"), "{typed:?}");
    assert_eq!(reopened, ["ALXMB", "Next"]);
}

/// The caret at a paragraph's end with a picture there: Backspace selects it; the caret keeps its place between keys.
#[test]
fn story_object_caret_after_backspace_onto_a_picture() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{}<w:r><w:t>B</w:t></w:r></w:p>"#, picture(1));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    edit(&mut window, &mut host, &first, 2);
    press(&mut window, &mut host, backspace());
    assert_eq!(caret(&window).0, first);
}

/// Text typed right after a link's last letter goes after the link (Word: `ALM` linked, `X` and `B` not).
#[test]
fn story_object_typing_after_a_link_stays_outside_it() {
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let (typed, reopened) = keys_next_to(link, 3, vec![text("X")]);
    let inside = &typed[0][typed[0].find("<w:hyperlink").unwrap()..typed[0].find("</w:hyperlink>").unwrap()];
    assert!(inside.contains(">LM<") && !inside.contains('X'), "{typed:?}");
    assert_eq!(reopened, ["ALMXB", "Next"]);
}

/// Text typed right before a link or a Word field goes before it, and Backspace there deletes the letter before: Word's caret
/// that the arrow keys bring there stands before the field, not at its result's start (record 415, measured
/// `tests/word-oracle/field_result_start_keys.py`: `AXLMNB` with the result `LMN`; Backspace gives `LMNB`).
#[test]
fn story_object_keys_right_before_a_link_or_a_field_stay_outside_it() {
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let (typed, reopened) = keys_next_to(link, 1, vec![text("X")]);
    assert!(typed[0].find(">AX<").is_some_and(|x| typed[0].find("<w:hyperlink").is_some_and(|link| x < link)), "{typed:?}");
    assert_eq!(reopened, ["AXLMB", "Next"]);
    let (typed, reopened) = keys_next_to(FLD_QUOTE, 1, vec![text("X")]);
    assert!(typed[0].find(">AX<").is_some_and(|x| typed[0].find(r#"w:fldCharType="begin""#).is_some_and(|begin| x < begin)), "{typed:?}");
    assert_eq!(reopened, ["AXLMNB", "Next"]);
    for object in [link, FLD_QUOTE] {
        let (deleted, reopened) = keys_next_to(object, 1, vec![backspace()]);
        assert!(deleted[0].contains("LM") && !deleted[0].contains(">A<"), "{deleted:?}");
        assert!(reopened[0].starts_with("LM") && reopened[0].ends_with('B'), "{reopened:?}");
    }
}

/// A link made of a field code and other runs is one character (a protected run): typed around, deleted whole with Delete.
#[test]
fn story_object_keys_next_to_a_link_kept_whole() {
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>L</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:hyperlink>"#;
    let (typed, _) = keys_next_to(link, 2, vec![text("X")]);
    assert!(typed[0].find("</w:hyperlink>") < typed[0].find(">XB<"), "{typed:?}");
    let (deleted, reopened) = keys_next_to(link, 1, vec![delete()]);
    assert!(!deleted[0].contains("hyperlink"), "{deleted:?}");
    assert_eq!(reopened, ["AB", "Next"]);
}

/// A footnote reference read from a file: X typed after it stays outside the reference run; Delete before it deletes it
/// (Word: `A²XB`; `AB`), and so does Backspace twice after it.
#[test]
fn story_object_keys_next_to_a_footnote_reference() {
    for (at, keys, expected) in [
        (2, vec![text("X")], "AXB"),
        (1, vec![delete()], "AB"),
        (2, vec![backspace(), backspace()], "AB"),
    ] {
        let mut host = Host::start();
        let (id, mut window) = with_footnote(&mut host);
        let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
        edit(&mut window, &mut host, &first, at);
        for events in keys {
            press(&mut window, &mut host, events);
        }
        let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
        let paragraph = &body_paragraphs(&xml)[0];
        assert_eq!(paragraph.contains("<w:footnoteReference"), expected == "AXB", "{paragraph}");
        assert_eq!(reopened[0].replace('1', ""), expected, "{reopened:?}");
    }
}

/// Delete before a footnote or an endnote reference of the file, or Backspace twice after it, deletes the reference and its
/// note; the other note stays and is numbered 1 (i) (Word: tests/word-oracle/note_reference_delete.py, record 417).
#[test]
fn story_object_deleting_a_note_reference_deletes_its_note() {
    let body = r#"<w:p><w:r><w:t>AB</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#;
    for endnote in [false, true] {
        for (at, keys) in [(1, vec![delete()]), (2, vec![backspace(), backspace()])] {
            let mut host = Host::start();
            let (id, mut window) = with_notes(&mut host, body, endnote, &[(0, 1), (1, 4)]);
            let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
            edit(&mut window, &mut host, &first, at);
            for events in keys {
                press(&mut window, &mut host, events);
            }
            let (bytes, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "docx");
            let part = if endnote { "word/endnotes.xml" } else { "word/footnotes.xml" };
            let notes = String::from_utf8(designllm_package::Package::open(&bytes).expect("a package").part(part).expect("the notes").to_vec()).expect("UTF-8");
            assert!(!notes.contains("note1") && notes.contains("note2"), "{notes}");
            assert_eq!(reopened[..2], ["AB", if endnote { "Nexti" } else { "Next1" }], "endnote {endnote}, at {at}");
        }
    }
}

/// The paragraph `A` + a footnote reference + `B`, saved by this app and opened again from the file.
fn with_footnote(host: &mut Host) -> (String, super::test_support::Window) {
    with_notes(host, r#"<w:p><w:r><w:t>AB</w:t></w:r></w:p>"#, false, &[(0, 1)])
}

/// The paragraphs of `body` with a note ("note1", "note2", ...; endnotes if `endnote`) at each (paragraph, offset) of `at`,
/// saved by this app and opened again from the file.
fn with_notes(host: &mut Host, body: &str, endnote: bool, at: &[(usize, u32)]) -> (String, super::test_support::Window) {
    use designllm_contracts::{Intent, Operation};
    let (id, mut window) = open_docx(host, body, false);
    let ids = super::story::body_paragraph_ids(&super::story_enter_tests::flow(host, &id));
    let notes = at
        .iter()
        .enumerate()
        .map(|(k, (paragraph, offset))| {
            let (paragraph_id, offset, text) = (ids[*paragraph].clone(), *offset, format!("note{}", k + 1));
            if endnote { Operation::InsertEndnote { paragraph_id, offset, text } } else { Operation::InsertFootnote { paragraph_id, offset, text } }
        })
        .collect();
    host.apply(&id, notes, [Intent::Content].into_iter().collect()).expect("the notes");
    window.app.finish_inline_text_edit();
    let dir = std::env::temp_dir().join(format!("designllm-story-objects-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("note.docx");
    let revision = host.artifact(&id).revision;
    host.call("artifact.save", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let opened = host.call("artifact.open", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
    }))
    .expect("opened");
    let id = opened["id"].as_str().expect("an id").to_owned();
    let mut window = super::test_support::Window::open_with_previews(host, &id);
    window.app.screen = super::Screen::Editor;
    window.settled_draw(host, 1.0);
    (id, window)
}

/// A bookmark with nothing in it between `A` and `B`: X typed there, and Enter there, keep the bookmark and the text.
#[test]
fn story_object_keys_at_a_bookmark() {
    let mark = r#"<w:bookmarkStart w:id="0" w:name="mark"/><w:bookmarkEnd w:id="0"/>"#;
    let (typed, reopened) = keys_next_to(mark, 1, vec![text("X")]);
    assert!(typed[0].contains(r#"w:name="mark""#), "{typed:?}");
    assert_eq!(reopened, ["AXB", "Next"]);
    let (split, reopened) = keys_next_to(mark, 1, vec![enter()]);
    assert_eq!(split.iter().filter(|p| p.contains("bookmarkStart")).count(), 1, "{split:?}");
    assert_eq!(reopened, ["A", "B", "Next"]);
}

/// `paragraph` with Track Changes off or on, its edit opened at `at`, `keys` pressed one frame each; the saved paragraph and
/// the texts of the file opened again.
fn keys_in(paragraph: &str, track: bool, at: u32, keys: Vec<Vec<Event>>) -> (String, Vec<String>) {
    let mut host = Host::start();
    let body = format!(r#"<w:p>{paragraph}</w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#);
    let (id, mut window) = open_docx(&mut host, &body, track);
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    edit(&mut window, &mut host, &first, at);
    for events in keys {
        press(&mut window, &mut host, events);
    }
    press(&mut window, &mut host, Vec::new());
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    (body_paragraphs(&xml)[0].clone(), reopened)
}

/// Whether each of `pieces` is found in `paragraph` after the one before it.
fn in_order(paragraph: &str, pieces: &[&str]) -> bool {
    let mut at = 0;
    pieces.iter().all(|piece| match paragraph[at..].find(piece) {
        Some(found) => {
            at += found + piece.len();
            true
        }
        None => false,
    })
}

/// Text typed where bookmark markers stand goes after them, as Word types it (record 419, `empty_bookmark_typing.py`): after an
/// empty bookmark (the caret brought there with the arrow key), inside a bookmark that starts there, outside one that ends
/// there, at the paragraph's end (the End key) too; with Track Changes off and on.
#[test]
fn story_object_typing_at_bookmark_markers_goes_after_them() {
    let (start, end) = (r#"<w:bookmarkStart w:id="0" w:name="mark"/>"#, r#"<w:bookmarkEnd w:id="0"/>"#);
    let (a, b) = ("<w:r><w:t>A</w:t></w:r>", "<w:r><w:t>B</w:t></w:r>");
    let right = vec![key(Key::ArrowRight, Modifiers::NONE)];
    let end_key = vec![key(Key::End, Modifiers::NONE)];
    for track in [false, true] {
        let (typed, reopened) = keys_in(&format!("{a}{start}{end}{b}"), track, 0, vec![right.clone(), text("X"), text("Y")]);
        // One run untracked; one insertion per key tracked.
        let xy: &[&str] = if track { &[">X<", ">Y<"] } else { &[">XY<"] };
        assert!(in_order(&typed, &[&[">A<", "<w:bookmarkStart", "<w:bookmarkEnd"][..], xy, &[">B<"]].concat()), "{typed}");
        assert_eq!(reopened, ["AXYB", "Next"]);
        let (typed, reopened) = keys_in(&format!("{a}{start}{b}{end}"), track, 1, vec![text("X")]);
        assert!(in_order(&typed, &[">A<", "<w:bookmarkStart", ">X<", ">B<", "<w:bookmarkEnd"]), "{typed}");
        assert_eq!(reopened, ["AXB", "Next"]);
        let (typed, reopened) = keys_in(&format!("{start}{a}{end}{b}"), track, 1, vec![text("X")]);
        assert!(in_order(&typed, &["<w:bookmarkStart", ">A<", "<w:bookmarkEnd", ">X<", ">B<"]), "{typed}");
        assert_eq!(reopened, ["AXB", "Next"]);
        let (typed, reopened) = keys_in(&format!("{a}{start}{b}{end}"), track, 0, vec![end_key.clone(), text("X")]);
        assert!(in_order(&typed, &[">A<", "<w:bookmarkStart", ">B<", "<w:bookmarkEnd", ">X<"]), "{typed}");
        assert_eq!(reopened, ["ABX", "Next"]);
        assert_eq!(typed.contains("<w:ins "), track, "{typed}");
    }
}

const FLD_QUOTE: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> QUOTE "LMN" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LMN</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

/// Word's own field (`fldChar`, result `LMN`) under the keys (410b, measured `quote_*`): X typed after it goes after its end;
/// Backspace after it selects it and a second deletes it; Delete before it, or on the result's last letter, deletes it whole;
/// inside the result Delete and Backspace delete one letter. A deleted field leaves no field character or code.
#[test]
fn story_object_keys_next_to_a_word_field() {
    let field_count = |paragraph: &str| paragraph.matches("<w:fldChar").count();
    let (typed, reopened) = keys_next_to(FLD_QUOTE, 4, vec![text("X")]);
    assert!(typed[0].find(r#"w:fldCharType="end""#) < typed[0].find(">XB<"), "{typed:?}");
    assert_eq!(reopened, ["ALMNXB", "Next"]);
    let (once, reopened) = keys_next_to(FLD_QUOTE, 4, vec![backspace()]);
    assert_eq!((field_count(&once[0]), reopened[0].as_str()), (3, "ALMNB"), "the first Backspace selects the field: {once:?}");
    for (at, keys, inside) in [
        (4, vec![backspace(), backspace()], ""),
        (1, vec![delete()], ""),
        (3, vec![delete()], ""),
        (2, vec![delete()], "ALNB"),
        (2, vec![backspace()], "AMNB"),
    ] {
        let (saved, reopened) = keys_next_to(FLD_QUOTE, at, keys);
        if inside.is_empty() {
            assert!(!saved[0].contains("fldChar") && !saved[0].contains("instrText"), "at {at}: {saved:?}");
            assert_eq!(reopened, ["AB", "Next"], "at {at}");
        } else {
            assert_eq!(field_count(&saved[0]), 3, "at {at}: {saved:?}");
            assert_eq!(reopened, [inside, "Next"], "at {at}");
        }
    }
}


/// Paragraph `paragraph_id`'s text, objects as U+FFFC.
fn flow_text(host: &mut Host, id: &str, paragraph_id: &str) -> String {
    let document = super::story_enter_tests::flow(host, id);
    designllm_flow::LogicalParagraph::new(designllm_flow::tree::find_paragraph(&document, paragraph_id).expect("the paragraph")).text
}

/// The package saved now: its bytes.
pub(super) fn saved_package(window: &mut super::test_support::Window, host: &mut Host, id: &str) -> Vec<u8> {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
    let path = std::env::temp_dir().join(format!("designllm-cut-{}.docx", designllm_contracts::new_id()));
    let revision = host.artifact(id).revision;
    host.call("artifact.save", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let bytes = std::fs::read(&path).expect("the saved file");
    let _ = std::fs::remove_file(&path);
    bytes
}

/// The package's part names, sorted, and whether any part holds `clip:` (a kept cut's id).
fn parts(bytes: &[u8]) -> (Vec<String>, bool) {
    let package = designllm_package::Package::open(bytes).expect("a package");
    let mut names = package.names();
    names.sort();
    let leaked = names.iter().any(|name| package.part(name).expect("a part").windows(5).any(|w| w == b"clip:"));
    (names, leaked)
}

/// What MCP reads of the artifact answer (`artifact.inspect`, `context.read`): neither holds a kept cut.
fn reads_hold_a_kept_cut(window: &super::test_support::Window, host: &mut Host, id: &str) -> bool {
    let inspect = host.call("artifact.inspect", serde_json::json!({ "artifact_id": id })).expect("inspect").to_string();
    let context = host.call("context.read", serde_json::json!({ "artifact_id": id, "view_id": window.app.view_id.clone() })).expect("context").to_string();
    inspect.contains("clip:") || context.contains("clip:")
}

const LINK: &str = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LINK</w:t></w:r></w:hyperlink>"#;

/// Ctrl+X over a link and a picture in a paragraph's edit, then Ctrl+V of it at the paragraph's end: the link and the picture
/// come back (record 411; before, the paste had only the text `LINK`). The cut is one change and the paste one more; one undo
/// takes the paste back. The saved package has the same parts as before the cut and no `clip:` in any of them, and neither
/// `artifact.inspect` nor `context.read` shows the kept cut.
#[test]
fn story_object_cut_and_paste_keeps_a_link_and_a_picture() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{LINK}{}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#, picture(1));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let (before, _) = parts(&saved_package(&mut window, &mut host, &id));
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    edit(&mut window, &mut host, &first, 1);
    for _ in 0..5 {
        press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::SHIFT)]);
    }
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, vec![Event::Cut]);
    press(&mut window, &mut host, Vec::new());
    assert_eq!(window.copied.as_deref(), Some("LINK"));
    assert_eq!(host.artifact(&id).revision, revision + 1, "the cut is one change");
    assert_eq!(caret(&window), (first.clone(), 1), "the caret where the cut was");
    let cut = parts(&saved_package(&mut window, &mut host, &id));
    assert_eq!(cut, (before.clone(), false), "the cut leaves the parts as they were");
    assert!(!reads_hold_a_kept_cut(&window, &mut host, &id));

    edit(&mut window, &mut host, &first, 2);
    let copied = window.copied.clone().expect("cut");
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 2, "the paste is one change");
    assert!(!reads_hold_a_kept_cut(&window, &mut host, &id));
    let bytes = saved_package(&mut window, &mut host, &id);
    assert_eq!(parts(&bytes), (before, false), "the same parts, no kept cut in them");
    let package = designllm_package::Package::open(&bytes).expect("a package");
    let xml = String::from_utf8(package.part("word/document.xml").expect("the document").to_vec()).expect("UTF-8");
    let paragraph = &body_paragraphs(&xml)[0];
    let (link, drawing, b) = (paragraph.find(r#"<w:hyperlink w:anchor="mark">"#), paragraph.find("<w:drawing>"), paragraph.find(">B<"));
    assert!(b.is_some() && b < link && link < drawing && paragraph.contains(">LINK<"), "A B, then the link and the picture: {paragraph}");
    let (_, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert!(reopened[0].starts_with("ABLINK"), "{reopened:?}");
    window.step(&mut host, "edit.undo", serde_json::json!({})).expect("undo the paste");
    assert_eq!(flow_text(&mut host, &id, &first), "AB");
}

/// Ctrl+X over a selection across paragraphs that holds a link, then Ctrl+V of it in another paragraph: the link comes back.
#[test]
fn story_object_cut_across_paragraphs_and_paste_keeps_a_link() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{LINK}</w:p><w:p><w:r><w:t>CD</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#);
    let (id, mut window) = open_docx(&mut host, &body, false);
    let ids = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id));
    super::story_range_tests::select(&mut window, &mut host, (&ids[0], 1), (&ids[1], 1));
    press(&mut window, &mut host, vec![Event::Cut]);
    press(&mut window, &mut host, Vec::new());
    assert!(!reads_hold_a_kept_cut(&window, &mut host, &id));
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    let ids = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id));
    let next = ids.iter().find(|p| flow_text(&mut host, &id, p) == "Next").expect("Next").clone();
    edit(&mut window, &mut host, &next, 4);
    let copied = window.copied.clone().expect("cut");
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    let bytes = saved_package(&mut window, &mut host, &id);
    assert!(!parts(&bytes).1);
    let package = designllm_package::Package::open(&bytes).expect("a package");
    let xml = String::from_utf8(package.part("word/document.xml").expect("the document").to_vec()).expect("UTF-8");
    let paragraphs = body_paragraphs(&xml);
    let pasted = paragraphs.iter().position(|p| p.contains(">Next<")).expect("Next");
    assert!(paragraphs[pasted].contains(r#"<w:hyperlink w:anchor="mark">"#) && paragraphs[pasted].contains(">LINK<"), "{paragraphs:?}");
}

/// `A` + link + picture + `B`, its edit opened at the start.
fn typed_cut_document(host: &mut Host) -> (String, super::test_support::Window, String) {
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{LINK}{}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#, picture(1));
    let (id, mut window) = open_docx(host, &body, false);
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(host, &id))[0].clone();
    edit(&mut window, host, &first, 0);
    (id, window, first)
}

/// `X` typed at the start of `A` + link + picture + `B`, then, before the host has answered the typing, the link and the
/// picture selected and cut (record 416): the cut goes once the typing is in, as the keep-and-delete change (411), so pasting
/// it at the paragraph's end brings the link and the picture back. Before, the editor deleted them with the typing and the
/// paste had only the text. Word (`tests/word-oracle/typed_cut_objects.py`): `XAB` after the cut, `XAB` + link + picture
/// after the paste; one undo takes the cut back and keeps `X`.
#[test]
fn story_object_cut_right_after_typing_keeps_a_link_and_a_picture() {
    let mut host = Host::start();
    let (id, mut window, first) = typed_cut_document(&mut host);
    let revision = host.artifact(&id).revision;
    let mut keys = vec![Event::Text("X".into()), key(Key::ArrowRight, Modifiers::NONE)];
    keys.extend((0..5).map(|_| key(Key::ArrowRight, Modifiers::SHIFT)));
    keys.push(Event::Cut);
    for event in keys {
        window.frame_unanswered(1.0, vec![event], Modifiers::NONE);
    }
    assert_eq!(host.artifact(&id).revision, revision, "the typing is not in when Ctrl+X comes");
    press(&mut window, &mut host, Vec::new());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(window.copied.as_deref(), Some("LINK"));
    assert_eq!(flow_text(&mut host, &id, &first), "XAB");
    assert_eq!(host.artifact(&id).revision, revision + 2, "the typing, then the cut");
    assert_eq!(caret(&window), (first.clone(), 2), "the caret where the cut was");

    press(&mut window, &mut host, vec![key(Key::End, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 3));
    let copied = window.copied.clone().expect("cut");
    press(&mut window, &mut host, vec![Event::Paste(copied)]);
    press(&mut window, &mut host, Vec::new());
    assert!(!reads_hold_a_kept_cut(&window, &mut host, &id));
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraph = &body_paragraphs(&xml)[0];
    let (b, link, drawing) = (paragraph.find("B<"), paragraph.find(r#"<w:hyperlink w:anchor="mark">"#), paragraph.find("<w:drawing>"));
    assert!(b.is_some() && b < link && link < drawing && paragraph.contains(">LINK<"), "XAB, then the link and the picture: {paragraph}");
    assert!(reopened[0].starts_with("XABLINK"), "{reopened:?}");
    window.step(&mut host, "edit.undo", serde_json::json!({})).expect("undo the paste");
    window.step(&mut host, "edit.undo", serde_json::json!({})).expect("undo the cut");
    assert_eq!(flow_text(&mut host, &id, &first), "XALINK\u{FFFC}B", "one undo takes the cut back, the typing stays");
}

/// The same keys in one frame: the caret keys and the cut wait for the next frames in their order, so the cut takes the
/// selection the keys made (before, the cut went before them and took nothing).
#[test]
fn story_object_cut_in_the_frame_of_its_typing_takes_the_selection() {
    let mut host = Host::start();
    let (id, mut window, first) = typed_cut_document(&mut host);
    let mut keys = vec![Event::Text("X".into()), key(Key::ArrowRight, Modifiers::NONE)];
    keys.extend((0..5).map(|_| key(Key::ArrowRight, Modifiers::SHIFT)));
    keys.push(Event::Cut);
    press(&mut window, &mut host, keys);
    assert_eq!(window.copied.as_deref(), Some("LINK"));
    assert_eq!(flow_text(&mut host, &id, &first), "XAB");
}

/// `A` + `object` + `B` with Track Changes on, its edit opened at `at`, `keys` pressed one frame each. The revision before the
/// keys, the saved paragraph and the texts of the file opened again.
fn tracked_keys(object: &str, at: u32, keys: Vec<Vec<Event>>) -> (Host, String, super::test_support::Window, u64, String, Vec<String>) {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{object}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#);
    let (id, mut window) = open_docx(&mut host, &body, true);
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    edit(&mut window, &mut host, &first, at);
    let revision = host.artifact(&id).revision;
    for events in keys {
        press(&mut window, &mut host, events);
    }
    press(&mut window, &mut host, Vec::new());
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraph = body_paragraphs(&xml)[0].clone();
    (host, id, window, revision, paragraph, reopened)
}

/// `A` + `object` + `B` with Track Changes on, Backspace twice right after the one-letter object (the first selects it, the
/// second deletes it).
fn tracked_backspace_twice(object: &str) -> (Host, String, super::test_support::Window, u64, String, Vec<String>) {
    tracked_keys(object, 2, vec![backspace(), backspace()])
}

/// Whether `paragraph` holds, in this order, one `w:del` with each of `inside` in it, then `B`.
fn deleted_in_order(paragraph: &str, inside: &[&str]) -> bool {
    let (Some(start), Some(end)) = (paragraph.find("<w:del "), paragraph.find("</w:del>")) else { return false };
    let mut at = start;
    for piece in inside {
        match paragraph[at..end].find(piece) {
            Some(found) => at += found + piece.len(),
            None => return false,
        }
    }
    paragraph.matches("<w:del ").count() == 1 && paragraph.find(">B<").is_some_and(|b| b > end)
}

/// Reject All (`doc.revisions`), then the saved paragraph and the texts of the file opened again.
fn rejected(window: &mut super::test_support::Window, host: &mut Host, id: &str) -> (String, Vec<String>) {
    window.step(host, "doc.revisions", serde_json::json!({ "accept": false })).expect("reject all");
    let (xml, reopened) = save_and_reopen(window, host, id);
    (body_paragraphs(&xml)[0].clone(), reopened)
}

/// Backspace twice right after a picture with Track Changes on deletes it as a tracked change (record 414; before, the change
/// was refused). Word (`tests/word-oracle/tracked_object_delete.py`): `<w:del><w:r><w:drawing/></w:r></w:del>`, and Reject All
/// brings the picture back.
#[test]
fn story_object_tracked_backspace_deletes_a_picture_as_a_tracked_change() {
    let (mut host, id, mut window, revision, paragraph, reopened) = tracked_backspace_twice(&picture(1));
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let (del, drawing, end) = (paragraph.find("<w:del "), paragraph.find("<w:drawing>"), paragraph.find("</w:del>"));
    assert!(del.is_some() && del < drawing && drawing < end && paragraph.find(">B<") > end, "{paragraph}");
    assert!(reopened[0].starts_with('A') && reopened[0].ends_with('B'), "{reopened:?}");
    window.step(&mut host, "doc.revisions", serde_json::json!({ "accept": false })).expect("reject all");
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let rejected = &body_paragraphs(&xml)[0];
    assert!(rejected.contains("<w:drawing>") && !rejected.contains("<w:del "), "{rejected}");
}

/// Backspace twice right after a simple field with Track Changes on deletes it as Word does (414b; before, the change was
/// refused): a Word field in one `w:del` (`tests/word-oracle/tracked_object_delete.py` fldsimple). One change; the file opened
/// again reads `AB`; Reject All gives the field back as a Word field and `A1B`.
#[test]
fn story_object_tracked_backspace_deletes_a_simple_field_as_word_does() {
    let (mut host, id, mut window, revision, paragraph, reopened) = tracked_backspace_twice(FLD_SIMPLE);
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let inside = [r#"w:fldCharType="begin""#, r#"<w:delInstrText xml:space="preserve"> PAGE </w:delInstrText>"#, r#"w:fldCharType="separate""#, ">1</w:delText>", r#"w:fldCharType="end""#];
    assert!(deleted_in_order(&paragraph, &inside) && !paragraph.contains("fldSimple"), "{paragraph}");
    assert_eq!(reopened, ["AB", "Next"]);
    let (paragraph, reopened) = rejected(&mut window, &mut host, &id);
    assert!(paragraph.contains("> PAGE </w:instrText>") && !paragraph.contains("<w:del"), "{paragraph}");
    assert_eq!(reopened, ["A1B", "Next"]);
}

/// Backspace twice right after a Word field (result `LMN`) with Track Changes on deletes the whole field as Word does (414b;
/// before, it was refused): its begin, code (`w:delInstrText`), separator, result and end in one `w:del`. One change; the file
/// opened again reads `AB`; Reject All gives the field back and `ALMNB`.
#[test]
fn story_object_tracked_backspace_deletes_a_word_field_as_word_does() {
    let (mut host, id, mut window, revision, paragraph, reopened) = tracked_keys(FLD_QUOTE, 4, vec![backspace(), backspace()]);
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let inside = [r#"w:fldCharType="begin""#, r#"> QUOTE "LMN" </w:delInstrText>"#, r#"w:fldCharType="separate""#, ">LMN</w:delText>", r#"w:fldCharType="end""#];
    assert!(deleted_in_order(&paragraph, &inside), "{paragraph}");
    assert_eq!(reopened, ["AB", "Next"]);
    let (paragraph, reopened) = rejected(&mut window, &mut host, &id);
    assert!(paragraph.contains(r#"> QUOTE "LMN" </w:instrText>"#) && !paragraph.contains("<w:del"), "{paragraph}");
    assert_eq!(reopened, ["ALMNB", "Next"]);
}

/// A link selected (Shift+Right over its text) and deleted with Track Changes on is written as Word writes it (414b,
/// `tests/word-oracle/tracked_field_forms.py` linkanchor): a `HYPERLINK \l "mark" \h` field in one `w:del`, no `w:hyperlink`.
/// One change; the file opened again reads `AB`; Reject All gives `ALINKB` back as a `HYPERLINK` field.
#[test]
fn story_object_tracked_delete_of_a_selected_link_writes_a_deleted_hyperlink_field() {
    let mut keys: Vec<Vec<Event>> = (0..4).map(|_| vec![key(Key::ArrowRight, Modifiers::SHIFT)]).collect();
    keys.push(delete());
    let (mut host, id, mut window, revision, paragraph, reopened) = tracked_keys(LINK, 1, keys);
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let inside = [r#"w:fldCharType="begin""#, r#"> HYPERLINK \l "mark" \h </w:delInstrText>"#, r#"w:fldCharType="separate""#, ">LINK</w:delText>", r#"w:fldCharType="end""#];
    assert!(deleted_in_order(&paragraph, &inside) && !paragraph.contains("<w:hyperlink"), "{paragraph}");
    assert_eq!(reopened, ["AB", "Next"]);
    let (paragraph, reopened) = rejected(&mut window, &mut host, &id);
    assert!(paragraph.contains(r#"> HYPERLINK \l "mark" \h </w:instrText>"#) && !paragraph.contains("<w:del"), "{paragraph}");
    assert_eq!(reopened, ["ALINKB", "Next"]);
}

/// Enter in an HWPX paragraph (record 412) splits it as Hangul's Enter does (measured: `tests/hangul-oracle/paragraph_keys.py`):
/// `가나|다라`, centred, `다라` bold, gives `가나` | `다라`, both centred, `다라` still bold; the caret at the new paragraph's
/// start; one change. The saved file opens again with the two paragraphs. Backspace at the new paragraph's start joins them
/// again (`paragraph_keys.py --join`): `가나다라`, the caret between `나` and `다`, one more change.
#[test]
fn story_object_hwpx_enter_splits_the_paragraph() {
    use designllm_contracts::{ArtifactBody, Intent, Operation, StylePatch, TextRange};
    let mut host = Host::start();
    let id = host.create("hwpx", "문서");
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    let paragraph = designllm_flow::tree::find_paragraph(&super::story_enter_tests::flow(&mut host, &id), &first).expect("the paragraph").clone();
    let mut format = paragraph.format.clone();
    format.align = "center".into();
    host.apply(&id, vec![
        Operation::ReplaceText { range: TextRange { paragraph_id: first.clone(), start: 0, end: 0 }, text: "가나다라".into() },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: first.clone(), start: 2, end: 4 }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } },
        Operation::SetParagraphFormat { paragraph_id: first.clone(), format },
    ], [Intent::Content, Intent::Design].into_iter().collect()).expect("the paragraph");
    let mut window = super::test_support::Window::open_with_previews(&mut host, &id);
    window.app.screen = super::Screen::Editor;
    window.settled_draw(&mut host, 1.0);
    edit(&mut window, &mut host, &first, 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, enter());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let document = super::story_enter_tests::flow(&mut host, &id);
    let ids = super::story::body_paragraph_ids(&document);
    let paragraphs: Vec<_> = ids.iter().filter_map(|p| designllm_flow::tree::find_paragraph(&document, p)).collect();
    let texts: Vec<String> = paragraphs.iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
    assert_eq!(&texts[..2], ["가나", "다라"], "{texts:?}");
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(paragraphs[1].runs.iter().filter(|r| !r.text.is_empty()).all(|r| r.style.bold));
    assert_eq!(caret(&window), (ids[1].clone(), 0), "the caret at the new paragraph's start");
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwpx");
    assert_eq!(&reopened[..2], ["가나", "다라"]);
    edit(&mut window, &mut host, &ids[1], 0);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, backspace());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "Backspace at the start joins the paragraphs");
    assert_eq!(super::story_enter_tests::texts(&mut host, &id), ["가나다라"]);
    assert_eq!(caret(&window), (ids[0].clone(), 2), "the caret where the texts meet");
    let _ = ArtifactBody::Flow;
}

/// Enter in a paragraph of an HWP document (record 412; before, the editor took it as a line break, which HWP text edits
/// refuse) splits it as Hangul's Enter does: `가나|다라`, centred, `다라` bold, gives `가나` | `다라`, both centred, `다라`
/// still bold; the caret at the new paragraph's start; one change. The saved file opens again with the two paragraphs.
/// Backspace at the new paragraph's start joins them again, and so does Delete at the end of the first after another Enter.
#[test]
fn story_object_hwp_enter_splits_and_backspace_and_delete_join() {
    use designllm_contracts::{Intent, Operation, StylePatch, TextRange};
    let mut host = Host::start();
    let id = host.create("hwp", "문서");
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    let paragraph = designllm_flow::tree::find_paragraph(&super::story_enter_tests::flow(&mut host, &id), &first).expect("the paragraph").clone();
    let mut format = paragraph.format.clone();
    format.align = "center".into();
    host.apply(&id, vec![
        Operation::ReplaceText { range: TextRange { paragraph_id: first.clone(), start: 0, end: 0 }, text: "가나다라".into() },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: first.clone(), start: 2, end: 4 }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } },
        Operation::SetParagraphFormat { paragraph_id: first.clone(), format },
    ], [Intent::Content, Intent::Design].into_iter().collect()).expect("the paragraph");
    let mut window = super::test_support::Window::open_with_previews(&mut host, &id);
    window.app.screen = super::Screen::Editor;
    window.settled_draw(&mut host, 1.0);
    edit(&mut window, &mut host, &first, 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, enter());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let document = super::story_enter_tests::flow(&mut host, &id);
    let ids = super::story::body_paragraph_ids(&document);
    let paragraphs: Vec<_> = ids.iter().filter_map(|p| designllm_flow::tree::find_paragraph(&document, p)).collect();
    let texts: Vec<String> = paragraphs.iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
    assert_eq!(texts, ["가나", "다라"]);
    assert_eq!((paragraphs[0].format.align.as_str(), paragraphs[1].format.align.as_str()), ("center", "center"));
    assert!(paragraphs[1].runs.iter().filter(|r| !r.text.is_empty()).all(|r| r.style.bold));
    assert_eq!(caret(&window), (ids[1].clone(), 0), "the caret at the new paragraph's start");
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwp");
    assert_eq!(reopened, ["가나", "다라"]);
    edit(&mut window, &mut host, &ids[1], 0);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, backspace());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "Backspace at the start joins the paragraphs");
    assert_eq!(super::story_enter_tests::texts(&mut host, &id), ["가나다라"]);
    assert_eq!(caret(&window), (ids[0].clone(), 2), "the caret where the texts meet");
    press(&mut window, &mut host, enter());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(super::story_enter_tests::texts(&mut host, &id), ["가나", "다라"]);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    edit(&mut window, &mut host, &ids[0], 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, delete());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "Delete at the end joins the paragraphs");
    assert_eq!(super::story_enter_tests::texts(&mut host, &id), ["가나다라"]);
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwp");
    assert_eq!(reopened, ["가나다라"]);
}

/// Delete at the end of a paragraph of an HWPX file joins the next paragraph of the file to it (record 412; before, Delete did
/// nothing): `가나` (centred) and `다라` (right, bold) give `가나다라`, centred, `다라` bold, as Hangul's Delete does
/// (`paragraph_keys.py --join`). One change; the saved file opens again with the one paragraph.
#[test]
fn story_object_hwpx_delete_joins_the_paragraphs_of_a_file() {
    use designllm_contracts::{Intent, Operation, StylePatch, TextRange};
    let mut host = Host::start();
    let made = host.create("hwpx", "문서");
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &made))[0].clone();
    let paragraph = designllm_flow::tree::find_paragraph(&super::story_enter_tests::flow(&mut host, &made), &first).expect("the paragraph").clone();
    let (mut centred, mut right) = (paragraph.format.clone(), paragraph.format.clone());
    centred.align = "center".into();
    right.align = "right".into();
    let second = designllm_contracts::new_id();
    let intents: std::collections::BTreeSet<Intent> = [Intent::Content, Intent::Design].into_iter().collect();
    host.apply(&made, vec![
        Operation::ReplaceText { range: TextRange { paragraph_id: first.clone(), start: 0, end: 0 }, text: "가나다라".into() },
        Operation::SetParagraphFormat { paragraph_id: first.clone(), format: centred },
    ], intents.clone()).expect("the paragraph");
    host.apply(&made, vec![
        Operation::SplitParagraph { paragraph_id: first.clone(), offset: 2, new_paragraph_id: second.clone() },
    ], intents.clone()).expect("the split");
    host.apply(&made, vec![
        Operation::SetParagraphFormat { paragraph_id: second.clone(), format: right },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: second.clone(), start: 0, end: 2 }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } },
    ], intents).expect("two paragraphs");
    // The file's paragraphs: the saved file opened again.
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("two.hwpx");
    let revision = host.artifact(&made).revision;
    host.call("artifact.save", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": made, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let opened = host.call("artifact.open", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "hwpx"
    }))
    .expect("opened");
    let id = opened["id"].as_str().expect("an id").to_owned();
    let mut window = super::test_support::Window::open_with_previews(&mut host, &id);
    window.app.screen = super::Screen::Editor;
    window.settled_draw(&mut host, 1.0);
    let ids = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id));
    assert_eq!(super::story_enter_tests::texts(&mut host, &id), ["가나", "다라"]);
    edit(&mut window, &mut host, &ids[0], 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, delete());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let document = super::story_enter_tests::flow(&mut host, &id);
    let joined = designllm_flow::tree::find_paragraph(&document, &ids[0]).expect("the first paragraph stays");
    assert_eq!(crate::app::doc_tree::paragraph_text(joined), "가나다라");
    assert_eq!(joined.format.align, "center");
    assert!(joined.runs.iter().filter(|r| r.text.contains('다')).all(|r| r.style.bold) && joined.runs.iter().filter(|r| r.text.contains('가')).all(|r| !r.style.bold));
    assert_eq!(caret(&window), (ids[0].clone(), 2), "the caret where the texts meet");
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwpx");
    assert_eq!(reopened, ["가나다라"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Enter in a table cell of an HWPX file makes a new paragraph in that cell (record 412; before, the writer refused a paragraph
/// added to a cell): `A1` gives `A` | `1` in the first cell, the caret at the new paragraph's start; one change. The saved
/// file opens again with the two paragraphs in the cell. Backspace at the start of `1` joins them again (before, joins were
/// for a section's body only): `A1`, the caret between `A` and `1`; one change; the saved file reads `A1`.
#[test]
fn story_object_hwpx_enter_in_a_table_cell_of_a_file() {
    use designllm_contracts::{FlowBlock, Intent, Operation, Paragraph, Table, TableCell, TextRun};
    let mut host = Host::start();
    let made = host.create("hwpx", "문서");
    let section = super::story_enter_tests::flow(&mut host, &made).sections[0].id.clone();
    let cell = |text: &str| TableCell {
        fill: None, vertical_align: None, padding: Default::default(), id: designllm_contracts::new_id(),
        blocks: vec![FlowBlock::Paragraph(Paragraph { id: designllm_contracts::new_id(), runs: vec![TextRun::new(designllm_contracts::new_id(), text.to_owned())], style_ref: None, format: Default::default() })],
        column_span: 1, row_span: 1,
    };
    let table = Table { id: designllm_contracts::new_id(), column_widths: vec![40 * designllm_contracts::EMU_PER_MM; 2], rows: vec![vec![cell("A1"), cell("B1")]], style: Default::default() };
    host.apply(&made, vec![Operation::InsertFlowBlock { section_id: section, index: 1, block: FlowBlock::Table(table) }], [Intent::Content].into_iter().collect()).expect("a table");
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("table.hwpx");
    let revision = host.artifact(&made).revision;
    host.call("artifact.save", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": made, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let opened = host.call("artifact.open", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "hwpx"
    }))
    .expect("opened");
    let id = opened["id"].as_str().expect("an id").to_owned();
    let mut window = super::test_support::Window::open_with_previews(&mut host, &id);
    window.app.screen = super::Screen::Editor;
    window.settled_draw(&mut host, 1.0);
    let a1 = super::story_enter_tests::id_of(&mut host, &id, "A1");
    edit(&mut window, &mut host, &a1, 1);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, enter());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let cells = |host: &mut Host, id: &str| -> Vec<Vec<String>> {
        super::story_enter_tests::flow(host, id).sections[0].blocks.iter().find_map(|block| match block {
            FlowBlock::Table(table) => Some(table.rows[0].iter().map(|cell| cell.blocks.iter().filter_map(|b| match b {
                FlowBlock::Paragraph(p) => Some(crate::app::doc_tree::paragraph_text(p)),
                _ => None,
            }).collect()).collect()),
            _ => None,
        }).expect("the table")
    };
    assert_eq!(cells(&mut host, &id), [vec!["A".to_owned(), "1".to_owned()], vec!["B1".to_owned()]]);
    let (new_paragraph, at) = caret(&window);
    assert!(new_paragraph != a1 && at == 0, "the caret at the new paragraph's start");
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwpx");
    assert!(reopened.windows(2).any(|pair| pair == ["A", "1"]), "{reopened:?}");
    edit(&mut window, &mut host, &new_paragraph, 0);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, backspace());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "Backspace joins in one change");
    assert_eq!(cells(&mut host, &id), [vec!["A1".to_owned()], vec!["B1".to_owned()]]);
    assert_eq!(caret(&window), (a1.clone(), 1), "the caret where the two texts meet");
    let (_, reopened) = save_and_reopen_as(&mut window, &mut host, &id, "hwpx");
    assert!(reopened.iter().any(|text| text == "A1") && !reopened.iter().any(|text| text == "A"), "{reopened:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Saves the artifact as a `kind` file (a copy goes to the folder `DLT_SPLIT_DUMP` names, for opening in Hangul or Word), opens
/// the file again and returns the saved bytes and the paragraph texts of the opened file.
fn save_and_reopen_as(window: &mut super::test_support::Window, host: &mut Host, id: &str, kind: &str) -> (Vec<u8>, Vec<String>) {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join(format!("saved.{kind}"));
    let revision = host.artifact(id).revision;
    host.call("artifact.save", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let bytes = std::fs::read(&path).expect("the saved file");
    if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
        let name = std::thread::current().name().unwrap_or("saved").rsplit("::").next().unwrap_or("saved").to_owned();
        std::fs::write(std::path::Path::new(&folder).join(format!("{name}.{kind}")), &bytes).expect("a copy");
    }
    let opened = host.call("artifact.open", serde_json::json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": kind
    }))
    .expect("opened again");
    let reopened = super::story_enter_tests::texts(host, opened["id"].as_str().expect("an id"));
    let _ = std::fs::remove_dir_all(&dir);
    (bytes, reopened)
}

/// Backspace between `L` and `M` of a link with Track Changes on deletes `L` as a tracked change inside the link (record 418;
/// before, the file read back differently from the model and the change was blocked with `docx.verify_mismatch`). One change;
/// the saved link holds the deletion and `M`; the file opened again reads `AMB`.
#[test]
fn story_object_tracked_backspace_inside_a_link_deletes_one_letter() {
    let mut host = Host::start();
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{link}<w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#);
    let (id, mut window) = open_docx(&mut host, &body, true);
    let first = super::story::body_paragraph_ids(&super::story_enter_tests::flow(&mut host, &id))[0].clone();
    edit(&mut window, &mut host, &first, 2);
    let revision = host.artifact(&id).revision;
    press(&mut window, &mut host, backspace());
    press(&mut window, &mut host, Vec::new());
    assert_eq!(host.artifact(&id).revision, revision + 1, "one change");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraph = &body_paragraphs(&xml)[0];
    let (start, del, m, end) = (paragraph.find("<w:hyperlink"), paragraph.find("<w:del "), paragraph.find(">M<"), paragraph.find("</w:hyperlink>"));
    assert!(start.is_some() && start < del && del < m && m < end && paragraph.contains(">L</w:delText>"), "{paragraph}");
    assert_eq!(reopened, ["AMB", "Next"]);
}
