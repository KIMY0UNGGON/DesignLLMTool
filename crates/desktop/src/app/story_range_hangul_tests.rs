//! A selection across the paragraphs of a Hangul document (HWPX, HWP; record 439) typed over, deleted, replaced by Enter,
//! cut and pasted over, as Hangul does it (measured: `tests/hangul-oracle/range_keys.py`): the first and the last paragraph
//! always join, keeping the first one's shapes, or the last one's when nothing of the first is left.

use designllm_contracts::{ArtifactBody, Intent, Operation};
use eframe::egui::{Event, Key, Modifiers};
use serde_json::json;

use super::link_flow_tests::paragraph;
use super::story_range_tests::{body, editor_selection, id_of, key, pair, press, select};
use super::test_support::{Host, Window};
use super::Screen;

const KINDS: [&str; 2] = ["hwpx", "hwp"];

/// A `kind` document with `가나다라` (centred), `마바사` and `아자차` (right), drawn in the editor.
pub(super) fn three(host: &mut Host, kind: &str) -> (String, Window, [String; 3]) {
    three_with(host, kind, None)
}

/// `three`, with `block` put between `마바사` and `아자차`.
fn three_with(host: &mut Host, kind: &str, block: Option<designllm_contracts::FlowBlock>) -> (String, Window, [String; 3]) {
    let id = host.create(kind, "문서");
    let section = match &host.artifact(&id).body {
        ArtifactBody::Flow(flow) => flow.sections[0].id.clone(),
        _ => unreachable!("a flowing document"),
    };
    // The first text goes into the document's first paragraph, which holds the section definition; the others after it.
    let first = match &host.artifact(&id).body {
        ArtifactBody::Flow(flow) => designllm_flow::tree::block_id(&flow.sections[0].blocks[0]).to_owned(),
        _ => unreachable!("a flowing document"),
    };
    let mut operations = vec![Operation::ReplaceText { range: designllm_contracts::TextRange { paragraph_id: first, start: 0, end: 0 }, text: "가나다라".into() }];
    for (index, text) in ["마바사", "아자차"].into_iter().enumerate() {
        operations.push(Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32 + 1, block: paragraph(text) });
    }
    if let Some(block) = block {
        operations.push(Operation::InsertFlowBlock { section_id: section.clone(), index: 2, block });
    }
    host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the paragraphs");
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    let ids = ["가나다라", "마바사", "아자차"].map(|text| id_of(host, &id, text));
    for (paragraph_id, align) in [(&ids[0], "center"), (&ids[2], "right")] {
        window.step(host, "doc.paragraph_format", json!({ "paragraph_id": paragraph_id, "align": align })).expect("aligned");
    }
    window.settled_draw(host, 1.0);
    (id, window, ids)
}

/// The document saved as `kind` and opened again: its paragraphs with text, as `body` reads them.
fn reopened(window: &mut Window, host: &mut Host, id: &str, kind: &str, name: &str) -> Vec<(String, String)> {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join(format!("saved.{kind}"));
    let revision = host.artifact(id).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
        std::fs::copy(&path, std::path::Path::new(&folder).join(format!("range_{name}.{kind}"))).expect("a copy");
    }
    let opened = host.call("artifact.open", json!({ "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": kind }))
        .expect("opened again");
    let read = body(host, opened["id"].as_str().expect("an id"));
    let _ = std::fs::remove_dir_all(&dir);
    read
}

/// Delete over `다라` | `마바사` | `아` joins the first and the last paragraph (Word leaves them apart): `가나자차`, centred,
/// the caret where the selection began. Backspace does the same. One change; the saved file reads the same.
#[test]
fn hangul_range_delete_joins_the_paragraphs_with_the_first_ones_shape() {
    for kind in KINDS {
        for (name, pressed) in [("delete", Key::Delete), ("back", Key::Backspace)] {
            let mut host = Host::start();
            let (id, mut window, [first, _, third]) = three(&mut host, kind);
            select(&mut window, &mut host, (&first, 2), (&third, 1));
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![key(pressed, Modifiers::NONE)]);
            let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
            assert_eq!(host.artifact(&id).revision, revision + 1, "{kind} {name}: one change ({notice:?})");
            assert_eq!(body(&mut host, &id), [pair("가나자차", "center")], "{kind} {name}");
            assert_eq!(editor_selection(&window), (first.clone(), 2, 2), "{kind} {name}");
            assert_eq!(reopened(&mut window, &mut host, &id, kind, name), [pair("가나자차", "center")], "{kind} {name}");
        }
    }
}

/// Typing over a selection from the first paragraph's start keeps the last one's shape (measured: type_start_mid); a
/// selection that ends at a paragraph's start joins that paragraph (delete_mid_next_start).
#[test]
fn hangul_range_typing_from_the_start_keeps_the_last_ones_shape() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window, [first, second, third]) = three(&mut host, kind);
        select(&mut window, &mut host, (&first, 0), (&third, 1));
        press(&mut window, &mut host, vec![Event::Text("X".into())]);
        assert_eq!(body(&mut host, &id), [pair("X자차", "right")], "{kind}");
        assert_eq!(editor_selection(&window), (third.clone(), 1, 1), "{kind}");
        assert_eq!(reopened(&mut window, &mut host, &id, kind, "type"), [pair("X자차", "right")], "{kind}");

        let mut host = Host::start();
        let (id, mut window, [first, second_again, _]) = three(&mut host, kind);
        let _ = second;
        select(&mut window, &mut host, (&first, 2), (&second_again, 0));
        press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
        assert_eq!(body(&mut host, &id), [pair("가나마바사", "center"), pair("아자차", "right")], "{kind}");
    }
}

/// Enter over a selection removes it, joins, and splits there: `가나` | `자차`, both centred, the caret at the second's
/// start. 모두 선택 then Delete leaves one empty paragraph with the last paragraph's shape.
#[test]
fn hangul_range_enter_and_a_whole_body_delete() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window, [first, _, third]) = three(&mut host, kind);
        select(&mut window, &mut host, (&first, 2), (&third, 1));
        press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(body(&mut host, &id), [pair("가나", "center"), pair("자차", "center")], "{kind}");
        let (paragraph, from, to) = editor_selection(&window);
        assert_eq!((from, to), (0, 0), "{kind}: the caret at the new paragraph's start");
        assert_ne!(paragraph, first, "{kind}");
        assert_eq!(reopened(&mut window, &mut host, &id, kind, "enter"), [pair("가나", "center"), pair("자차", "center")], "{kind}");

        window.step(&mut host, "edit.select_all", json!({})).expect("select all");
        press(&mut window, &mut host, Vec::new());
        assert!(window.app.story_range().is_some(), "{kind}: the whole body is selected");
        press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
        let document = super::story_range_tests::flow(&mut host, &id);
        let left = super::story::body_paragraph_ids(&document);
        assert_eq!(left.len(), 1, "{kind}: one paragraph is left");
        let last = designllm_flow::tree::find_paragraph(&document, &left[0]).expect("the paragraph");
        assert_eq!(crate::app::doc_tree::paragraph_text(last), "", "{kind}");
        assert_eq!(reopened(&mut window, &mut host, &id, kind, "all"), Vec::<(String, String)>::new(), "{kind}");
    }
}

/// Ctrl+X over a selection takes it as Delete does; a paste of two lines over another selection replaces it and starts a
/// paragraph at the line break: `가P` | `Q바사`... as typing and Enter would.
#[test]
fn hangul_range_cut_and_paste_over_a_selection() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window, [first, second, third]) = three(&mut host, kind);
        select(&mut window, &mut host, (&first, 2), (&second, 1));
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, vec![Event::Cut]);
        assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: the cut is one change");
        assert_eq!(body(&mut host, &id), [pair("가나바사", "center"), pair("아자차", "right")], "{kind}");
        window.app.finish_inline_text_edit();
        press(&mut window, &mut host, Vec::new());
        select(&mut window, &mut host, (&first, 1), (&third, 2));
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, vec![Event::Paste("P\nQ".into())]);
        assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: the paste is one change");
        assert_eq!(body(&mut host, &id), [pair("가P", "center"), pair("Q차", "center")], "{kind}");
        assert_eq!(reopened(&mut window, &mut host, &id, kind, "paste"), [pair("가P", "center"), pair("Q차", "center")], "{kind}");
    }
}

/// A two-cell table (`칸` | `칸`).
pub(super) fn table_block() -> designllm_contracts::FlowBlock {
    use designllm_contracts::{FlowBlock, Paragraph, ParagraphFormat, Style, Table, TableCell, TextRun};
    let new_id = designllm_contracts::new_id;
    let cell = || TableCell {
        id: new_id(),
        blocks: vec![FlowBlock::Paragraph(Paragraph { id: new_id(), runs: vec![TextRun { id: new_id(), text: "칸".into(), style: Style::default(), protected: false }], style_ref: None, format: ParagraphFormat::default() })],
        column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default(),
    };
    FlowBlock::Table(Table { id: new_id(), column_widths: vec![20000 * designllm_contracts::EMU_PER_HWPUNIT; 2], rows: vec![vec![cell(), cell()]], style: Style::default() })
}

/// A 4 x 4 PNG picture, imported into the host's assets.
fn picture_block(host: &mut Host) -> designllm_contracts::FlowBlock {
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("picture.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 80, 40, 255])).save(&path).expect("the picture is written");
    let asset = host.call("asset.import", json!({ "path": path.to_string_lossy() })).expect("imported");
    let _ = std::fs::remove_dir_all(&dir);
    let size = 30 * designllm_contracts::EMU_PER_MM;
    designllm_contracts::FlowBlock::Image(designllm_contracts::Node {
        id: designllm_contracts::new_id(),
        kind: designllm_contracts::NodeKind::Image,
        bounds: designllm_contracts::Rect { x: 0, y: 0, width: size, height: size },
        text: String::new(),
        style: designllm_contracts::Style::default(),
        asset: Some(serde_json::from_value(asset).expect("an asset")),
        children: vec![],
        layout: None,
        interactions: vec![],
        variants: Default::default(),
        ext: Default::default(),
    })
}

/// The tables and pictures of the body.
fn objects(host: &mut Host, id: &str) -> usize {
    let document = super::story_range_tests::flow(host, id);
    document.sections.iter().flat_map(|section| &section.blocks).filter(|block| matches!(block, designllm_contracts::FlowBlock::Table(_) | designllm_contracts::FlowBlock::Image(_))).count()
}

/// The document saved as `kind` and opened again as a new artifact, drawn in the editor: its id and window.
fn from_file(window: &mut Window, host: &mut Host, id: &str, kind: &str, name: &str) -> (String, Window) {
    window.app.finish_inline_text_edit();
    press(window, host, Vec::new());
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join(format!("saved.{kind}"));
    let revision = host.artifact(id).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
        std::fs::copy(&path, std::path::Path::new(&folder).join(format!("range_{name}.{kind}"))).expect("a copy");
    }
    let opened = host.call("artifact.open", json!({ "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": kind }))
        .expect("opened again");
    let again = opened["id"].as_str().expect("an id").to_owned();
    let mut window = Window::open_with_previews(host, &again);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    (again, window)
}

/// A table or a picture inside the selection goes with its paragraph, as Hangul removes it (measured:
/// `tests/hangul-oracle/range_objects.py`, record 451): Delete over `다라` | `마바사` | the object | `아` leaves `가나자차`,
/// centred, and typing over `마바사` | the object leaves `가나다라` | `X아자차`. 모두 선택 then Delete leaves one empty
/// paragraph. The object is in the opened file, so each save removes it from the file's own section.
#[test]
fn hangul_range_over_a_table_or_a_picture_removes_it() {
    for kind in KINDS {
        for object in ["table", "picture"] {
            let name = format!("{kind} {object}");
            let mut host = Host::start();
            let block = if object == "table" { table_block() } else { picture_block(&mut host) };
            let (made, mut window, _) = three_with(&mut host, kind, Some(block));
            let (id, mut window) = from_file(&mut window, &mut host, &made, kind, &format!("{object}_source"));
            assert_eq!(objects(&mut host, &id), 1, "{name}: the object is in the file");
            let [first, third] = ["가나다라", "아자차"].map(|text| id_of(&mut host, &id, text));
            select(&mut window, &mut host, (&first, 2), (&third, 1));
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
            let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
            assert_eq!(host.artifact(&id).revision, revision + 1, "{name}: one change ({notice:?})");
            assert_eq!(body(&mut host, &id), [pair("가나자차", "center")], "{name}");
            assert_eq!(objects(&mut host, &id), 0, "{name}: the object went");
            assert_eq!(editor_selection(&window), (first.clone(), 2, 2), "{name}");
            let (again, _) = from_file(&mut window, &mut host, &id, kind, &format!("{object}_delete"));
            assert_eq!((body(&mut host, &again), objects(&mut host, &again)), (vec![pair("가나자차", "center")], 0), "{name}: saved");

            let (id, mut window) = from_file(&mut window, &mut host, &made, kind, &format!("{object}_source2"));
            let [second, third] = ["마바사", "아자차"].map(|text| id_of(&mut host, &id, text));
            select(&mut window, &mut host, (&second, 0), (&third, 0));
            press(&mut window, &mut host, vec![Event::Text("X".into())]);
            assert_eq!(body(&mut host, &id), [pair("가나다라", "center"), pair("X아자차", "right")], "{name}: typed");
            assert_eq!(objects(&mut host, &id), 0, "{name}: typed");
            let (again, _) = from_file(&mut window, &mut host, &id, kind, &format!("{object}_type"));
            assert_eq!((body(&mut host, &again), objects(&mut host, &again)), (vec![pair("가나다라", "center"), pair("X아자차", "right")], 0), "{name}: typed, saved");

            let (id, mut window) = from_file(&mut window, &mut host, &made, kind, &format!("{object}_source3"));
            window.step(&mut host, "edit.select_all", json!({})).expect("select all");
            press(&mut window, &mut host, Vec::new());
            press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
            let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
            assert_eq!((objects(&mut host, &id), super::story::body_paragraph_ids(&super::story_range_tests::flow(&mut host, &id)).len()), (0, 1), "{name}: all ({notice:?})");
            let (again, _) = from_file(&mut window, &mut host, &id, kind, &format!("{object}_all"));
            assert_eq!((body(&mut host, &again), objects(&mut host, &again)), (Vec::new(), 0), "{name}: all, saved");
        }
    }
}

/// An HWPX file whose table or picture floats (글자처럼 취급 off) after the first letter of `마바사`, as Hangul saves one, opened in
/// the editor: its id and window, and the paragraphs' ids.
fn floating(host: &mut Host, object: &str) -> (String, Window, [String; 3]) {
    let block = if object == "table" { table_block() } else { picture_block(host) };
    let (made, _, _) = three_with(host, "hwpx", Some(block));
    let dir = std::env::temp_dir().join(format!("designllm-story-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join("floating.hwpx");
    let revision = host.artifact(&made).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": made, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let mut package = designllm_package::Package::open(&std::fs::read(&path).expect("the file")).expect("a package");
    let part = "Contents/section0.xml";
    let xml = String::from_utf8(package.part(part).expect("the section").to_vec()).expect("UTF-8");
    let tag = if object == "table" { "tbl" } else { "pic" };
    // The object leaves its own paragraph, which goes, and stands in the text of the one before.
    let from = xml.find(&format!("<hp:{tag} ")).expect("the object");
    let to = xml.find(&format!("</hp:{tag}>")).expect("its end") + tag.len() + "</hp:>".len();
    let inline = &xml[from..to];
    let outer = (xml[..from].rfind("<hp:p ").expect("its paragraph"), to + xml[to..].find("</hp:p>").expect("the paragraph's end") + "</hp:p>".len());
    let mut moved = inline.replacen(r#"treatAsChar="1""#, r#"treatAsChar="0""#, 1);
    assert_ne!(moved, inline, "the object was inline");
    if !moved.contains("textWrap=\"TOP_AND_BOTTOM\"") {
        moved = moved.replacen("textWrap=\"SQUARE\"", "textWrap=\"TOP_AND_BOTTOM\"", 1);
    }
    let rest = format!("{}{}", &xml[..outer.0], &xml[outer.1..]);
    let floated = rest.replacen("마바사</hp:t>", &format!("마</hp:t>{moved}<hp:t>바사</hp:t>"), 1);
    assert_ne!(floated, rest, "the text to stand in");
    package.set_part(part, floated.into_bytes()).expect("the section");
    std::fs::write(&path, package.encode().expect("a package")).expect("written");
    let opened = host.call("artifact.open", json!({ "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "hwpx" }))
        .expect("opened");
    let _ = std::fs::remove_dir_all(&dir);
    let id = opened["id"].as_str().expect("an id").to_owned();
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    assert_eq!((window.app.floats().len(), objects(host, &id)), (1, 1), "the {object} floats and is a block");
    let ids = ["가나다라", "마바사", "아자차"].map(|text| id_of(host, &id, text));
    (id, window, ids)
}

/// Keys around a floating table or picture (record 488). The object is a block between the paragraph it stands in and the next one,
/// but in the text it is not between them: Backspace and Delete join the two and the object stays. A selection after its place in the
/// text leaves it; one with the object in it is refused, and nothing changes.
#[test]
fn hangul_keys_around_a_floating_object() {
    for object in ["table", "picture"] {
        let joined = [pair("가나다라", "center"), pair("마바사아자차", "left")];
        for (from, pressed, at) in [(2, Key::Backspace, 0), (1, Key::Delete, 3)] {
            let mut host = Host::start();
            let (id, mut window, ids) = floating(&mut host, object);
            crate::app::story_enter_tests::edit(&mut window, &mut host, &ids[from], at);
            press(&mut window, &mut host, vec![key(pressed, Modifiers::NONE)]);
            let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
            assert_eq!(body(&mut host, &id)[..2], joined, "{object} {pressed:?} ({notice:?})");
            assert_eq!((objects(&mut host, &id), window.app.floats().len()), (1, 1), "{object} {pressed:?}: the object stays");
            assert_eq!(editor_selection(&window), (ids[1].clone(), 3, 3), "{object} {pressed:?}: where the texts meet");
            let (again, window) = from_file(&mut window, &mut host, &id, "hwpx", &format!("float_{object}_{pressed:?}"));
            assert_eq!(body(&mut host, &again)[..2], joined, "{object} {pressed:?}: saved");
            assert_eq!((objects(&mut host, &again), window.app.floats().len()), (1, 1), "{object} {pressed:?}: saved");
        }

        let mut host = Host::start();
        let (id, mut window, [_, second, third]) = floating(&mut host, object);
        select(&mut window, &mut host, (&second, 2), (&third, 1));
        press(&mut window, &mut host, vec![Event::Text("X".into())]);
        let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
        assert_eq!(body(&mut host, &id)[1].0, "마바X자차", "{object}: typed after its place ({notice:?})");
        assert_eq!((objects(&mut host, &id), window.app.floats().len()), (1, 1), "{object}: it stays");

        let mut host = Host::start();
        let (id, mut window, [first, second, third]) = floating(&mut host, object);
        let (before, revision) = (body(&mut host, &id), host.artifact(&id).revision);
        for (from, to) in [((&first, 2), (&third, 1)), ((&second, 0), (&third, 1)), ((&second, 1), (&third, 1)), ((&first, 2), (&second, 2))] {
            select(&mut window, &mut host, (from.0, from.1), (to.0, to.1));
            press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
            assert_eq!(window.message().as_deref(), Some("한글 문서에서는 떠 있는 표나 그림이 낀 선택을 아직 지우거나 덮어쓸 수 없습니다"), "{object}");
        }
        window.step(&mut host, "edit.select_all", json!({})).expect("select all");
        press(&mut window, &mut host, Vec::new());
        press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
        assert_eq!((body(&mut host, &id), host.artifact(&id).revision), (before, revision), "{object}: nothing changed");

        // The caret goes down past the object and up again.
        crate::app::story_enter_tests::edit(&mut window, &mut host, &first, 1);
        for pressed in [Key::ArrowDown, Key::ArrowDown, Key::ArrowUp, Key::ArrowUp] {
            press(&mut window, &mut host, vec![key(pressed, Modifiers::NONE)]);
        }
        assert_eq!(editor_selection(&window).0, first, "{object}: back in the first paragraph");
        window.app.finish_inline_text_edit();
        press(&mut window, &mut host, Vec::new());
        crate::app::story_enter_tests::edit(&mut window, &mut host, &second, 3);
        press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::NONE)]);
        // Right goes into the table's first cell, as it does with a table in the text, and past a picture.
        let next = if object == "table" { id_of(&mut host, &id, "칸") } else { third.clone() };
        assert_eq!(editor_selection(&window), (next, 0, 0), "{object}: Right at the end");
    }
}

/// Remove the floating table after committing its cell text, then reopen the file.
#[test]
fn a_floating_table_takes_text_and_is_deleted() {
    let mut host = Host::start();
    let (id, mut window, _) = floating(&mut host, "table");
    let cell = id_of(&mut host, &id, "칸");
    crate::app::story_enter_tests::edit(&mut window, &mut host, &cell, 1);
    press(&mut window, &mut host, vec![Event::Text("막이".into())]);
    assert_eq!(first_cell(&mut host, &id)[0].0, "칸막이");
    window.step(&mut host, "doc.table.delete_table", json!({})).expect("delete floating table");
    let (again, _) = from_file(&mut window, &mut host, &id, "hwpx", "float_cell");
    assert_eq!(objects(&mut host, &again), 0);
}

/// The paragraphs of the body's first table's first cell: text and alignment.
pub(super) fn first_cell(host: &mut Host, id: &str) -> Vec<(String, String)> {
    let document = super::story_range_tests::flow(host, id);
    let cell = document.sections.iter().flat_map(|section| &section.blocks).find_map(|block| match block {
        designllm_contracts::FlowBlock::Table(table) => table.rows.first().and_then(|row| row.first()).cloned(),
        _ => None,
    }).expect("a table");
    cell.blocks.iter().filter_map(|block| match block {
        designllm_contracts::FlowBlock::Paragraph(p) => Some((crate::app::doc_tree::paragraph_text(p), p.format.align.clone())),
        _ => None,
    }).collect()
}

/// Enter at the end of a table cell's paragraph in a Hangul document made elsewhere makes an empty paragraph in the cell, and
/// Backspace in it joins it again (record 452; HWP refused both before), as Hangul (`tests/hangul-oracle/cell_keys.py`).
#[test]
fn hangul_enter_and_backspace_in_a_table_cell() {
    for kind in KINDS {
        let mut host = Host::start();
        let (made, mut window, _) = three_with(&mut host, kind, Some(table_block()));
        let (id, mut window) = from_file(&mut window, &mut host, &made, kind, "cell_source");
        let cell = match &first_cell(&mut host, &id)[..] { [(text, _)] => text.clone(), other => panic!("{kind}: {other:?}") };
        assert_eq!(cell, "칸", "{kind}");
        let document = super::story_range_tests::flow(&mut host, &id);
        let a1 = document.sections[0].blocks.iter().find_map(|block| match block {
            designllm_contracts::FlowBlock::Table(table) => Some(designllm_flow::tree::block_id(&table.rows[0][0].blocks[0]).to_owned()),
            _ => None,
        }).expect("a table");
        super::story_enter_tests::edit(&mut window, &mut host, &a1, 1);
        press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
        let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
        assert_eq!(first_cell(&mut host, &id).iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["칸", ""], "{kind}: Enter ({notice:?})");
        let (moved, at) = super::story_enter_tests::caret(&window);
        assert_eq!(at, 0, "{kind}");
        assert_ne!(moved, a1, "{kind}: the caret is in the new paragraph");
        let (again, _) = from_file(&mut window, &mut host, &id, kind, "cell_enter");
        assert_eq!(first_cell(&mut host, &again).iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["칸", ""], "{kind}: Enter, saved");
        super::story_enter_tests::edit(&mut window, &mut host, &moved, 0);
        press(&mut window, &mut host, vec![key(Key::Backspace, Modifiers::NONE)]);
        let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
        assert_eq!(first_cell(&mut host, &id).iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["칸"], "{kind}: Backspace ({notice:?})");
        let (again, _) = from_file(&mut window, &mut host, &id, kind, "cell_join");
        assert_eq!(first_cell(&mut host, &again).iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["칸"], "{kind}: Backspace, saved");
    }
}
