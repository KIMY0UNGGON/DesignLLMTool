//! Review > 적용, 적용 안 함, 이전 and 다음 clicked in the window (record 493).

use designllm_contracts::{FlowBlock, DOCX_REVISIONS_KEY};
use eframe::egui::{Key, Modifiers};
use serde_json::{json, Value};

use super::link_flow_tests::paragraph;
use super::story_objects_tests::saved_package;
use super::story_range_tests::{document, edit, editor_selection, flow, id_of, key, press};
use super::test_support::{Host, Window};

/// `document` in a window that has drawn its first frame as the app does (`App::update` keeps the context for what follows a
/// command).
fn open(host: &mut Host, blocks: Vec<FlowBlock>) -> (String, Window) {
    let (id, mut window) = document(host, blocks);
    window.app.exit_ctx = Some(window.ctx.clone());
    (id, window)
}

/// The last drawn control named `label`.
fn control(window: &mut Window, host: &mut Host, label: &str) -> crate::ui_record::Control {
    crate::ui_record::begin();
    window.frame(host, 1.0, Vec::new());
    crate::ui_record::finish().into_iter().rev().find(|control| control.label == label).unwrap_or_else(|| panic!("{label} is drawn"))
}

/// Clicks the ribbon button `label` and lets the window do what follows.
fn click(window: &mut Window, host: &mut Host, label: &str) {
    let button = control(window, host, label);
    assert!(button.enabled, "{label} is on");
    window.click(host, 1.0, button.rect.center(), false);
    for _ in 0..20 {
        window.settle(host);
        window.frame(host, 1.0, Vec::new());
    }
}

/// `kind text` of the document's changes.
fn changes(host: &mut Host, id: &str) -> Vec<String> {
    let native = host.artifact(id).native.expect("a DOCX document");
    let field = |change: &Value, name: &str| change[name].as_str().unwrap_or_default().to_string();
    let list = native.preserved.get(DOCX_REVISIONS_KEY).and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter().map(|change| format!("{} {}", field(change, "kind"), field(change, "text"))).collect()
}

fn texts(host: &mut Host, id: &str) -> Vec<String> {
    let document = flow(host, id);
    super::story::body_paragraph_ids(&document)
        .iter()
        .filter_map(|p| designllm_flow::tree::find_paragraph(&document, p).map(crate::app::doc_tree::paragraph_text))
        .collect()
}

/// Turns tracking on and replaces characters `start..end` of each named paragraph.
fn track(window: &mut Window, host: &mut Host, edits: &[(&str, u32, u32, &str)]) {
    window.step(host, "doc.track_changes", json!({ "on": true })).expect("tracking");
    for (paragraph, start, end, text) in edits {
        window.step(host, "text.replace", json!({ "paragraph_id": paragraph, "start": start, "end": end, "text": text })).expect("a tracked edit");
    }
    window.step(host, "nav.ribbon_tab", json!({ "tab": "review" })).expect("the Review tab");
    window.settled_draw(host, 1.0);
}

/// The steps Word makes on such a document (docs/office/word-review-model.md 8.3): 다음 and 이전 select the changes and go round,
/// 적용 and 적용 안 함 resolve the selected one only and select the next.
#[test]
fn the_review_buttons_resolve_one_change_and_go_to_the_next() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, ["가나다라마바", "둘째 문단", "셋째 문단"].map(paragraph).to_vec());
    let [first, second, third] = ["가나다라마바", "둘째 문단", "셋째 문단"].map(|text| id_of(&mut host, &id, text));
    window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "review" })).expect("the Review tab");
    for label in ["적용", "적용 안 함", "이전", "다음"] {
        assert!(!control(&mut window, &mut host, label).enabled, "{label} waits for a tracked change");
    }
    track(&mut window, &mut host, &[(&first, 1, 2, "XY"), (&third, 5, 5, "끝")]);
    assert_eq!(changes(&mut host, &id), ["insertion XY", "deletion 나", "insertion 끝"]);

    edit(&mut window, &mut host, &second, 2);
    click(&mut window, &mut host, "다음");
    assert_eq!(editor_selection(&window), (third.clone(), 5, 6), "the change after the caret");
    click(&mut window, &mut host, "다음");
    assert_eq!(editor_selection(&window), (first.clone(), 1, 3), "round to the first change");
    click(&mut window, &mut host, "다음");
    assert_eq!(editor_selection(&window), (first.clone(), 3, 3), "the place of the deletion, whose text the page does not show");
    assert_eq!(window.message().as_deref(), Some("삭제한 글: 나"));
    click(&mut window, &mut host, "이전");
    assert_eq!(editor_selection(&window), (first.clone(), 1, 3));

    click(&mut window, &mut host, "적용");
    assert_eq!(changes(&mut host, &id), ["deletion 나", "insertion 끝"], "the deletion beside the selection stays");
    assert_eq!(editor_selection(&window), (first.clone(), 3, 3), "적용 goes to the next change");
    click(&mut window, &mut host, "적용 안 함");
    assert_eq!(changes(&mut host, &id), ["insertion 끝"]);
    assert_eq!(texts(&mut host, &id)[..3], ["가XY나다라마바", "둘째 문단", "셋째 문단끝"]);
    assert_eq!(editor_selection(&window), (third.clone(), 5, 6));

    // No change at the caret: 적용 goes to the next one and changes nothing.
    window.app.finish_inline_text_edit();
    window.settled_draw(&mut host, 1.0);
    edit(&mut window, &mut host, &second, 0);
    let revision = host.artifact(&id).revision;
    click(&mut window, &mut host, "적용");
    assert_eq!((host.artifact(&id).revision, editor_selection(&window)), (revision, (third.clone(), 5, 6)));

    click(&mut window, &mut host, "적용");
    assert!(changes(&mut host, &id).is_empty());
    assert_eq!(editor_selection(&window), (third, 5, 5), "the caret stays where the last change was");
    assert!(!control(&mut window, &mut host, "다음").enabled && !control(&mut window, &mut host, "적용").enabled);
}

/// One change per story, with the same w:id in different parts. Relationships deliberately run in reverse order.
fn six_stories() -> Vec<u8> {
    use designllm_package::opc::{rels_to_xml, ContentTypes, Relationship, NS_OFFICE_RELATIONSHIPS};

    let ns = format!(r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{NS_OFFICE_RELATIONSHIPS}" xmlns:v="urn:schemas-microsoft-com:vml""#);
    let insert = |id, text: &str| format!(r#"<w:ins w:id="{id}" w:author="민지"><w:r><w:t>{text}</w:t></w:r></w:ins>"#);
    let document = format!(r#"<w:document {ns}><w:body>
        <w:p><w:r><w:t>A</w:t></w:r>{}</w:p>
        <w:p><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r>
        <w:r><w:pict><v:shape style="width:90pt;height:40pt"><v:textbox><w:txbxContent><w:p>{}</w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>
        <w:sectPr><w:headerReference w:type="default" r:id="header"/><w:footerReference w:type="default" r:id="footer"/>
        <w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#, insert(1, "B"), insert(2, "상자"));
    let rel = |kind: &str, target: &str| Relationship {
        id: kind.into(), rel_type: format!("{NS_OFFICE_RELATIONSHIPS}/{kind}"), target: target.into(), external: false,
    };
    let mut package = designllm_package::Package::new();
    let mut types = ContentTypes::default();
    types.set_default("rels", "application/vnd.openxmlformats-package.relationships+xml");
    types.set_override("word/document.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml");
    package.set_part("_rels/.rels", rels_to_xml(&[rel("officeDocument", "word/document.xml")])).unwrap();
    package.set_part("word/document.xml", document.into_bytes()).unwrap();
    let mut rels = Vec::new();
    for (kind, file, xml) in [
        ("endnotes", "endnotes.xml", format!(r#"<w:endnotes {ns}><w:endnote w:id="1"><w:p>{}</w:p></w:endnote></w:endnotes>"#, insert(1, "끝"))),
        ("footnotes", "footnotes.xml", format!(r#"<w:footnotes {ns}><w:footnote w:id="1"><w:p><w:del w:id="1" w:author="준"><w:r><w:delText>주석</w:delText></w:r></w:del></w:p></w:footnote></w:footnotes>"#)),
        ("footer", "footer1.xml", format!("<w:ftr {ns}><w:p>{}</w:p></w:ftr>", insert(1, "쪽"))),
        ("header", "header1.xml", format!("<w:hdr {ns}><w:p>{}</w:p></w:hdr>", insert(1, "제목"))),
    ] {
        rels.push(rel(kind, file));
        let path = format!("word/{file}");
        types.set_override(&path, &format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml"));
        package.set_part(&path, xml.into_bytes()).unwrap();
    }
    package.set_part("word/_rels/document.xml.rels", rels_to_xml(&rels)).unwrap();
    package.set_part("[Content_Types].xml", types.to_xml()).unwrap();
    package.encode().unwrap()
}

fn review_file(host: &mut Host, bytes: &[u8]) -> (String, Window) {
    let path = std::env::temp_dir().join(format!("review-{}.docx", designllm_contracts::new_id()));
    std::fs::write(&path, bytes).unwrap();
    let opened = host.call("artifact.open", json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path, "kind": "docx"
    })).expect("the DOCX opens");
    std::fs::remove_file(path).unwrap();
    let id = opened["id"].as_str().unwrap().to_owned();
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = super::Screen::Editor;
    window.app.exit_ctx = Some(window.ctx.clone());
    window.step(host, "nav.ribbon_tab", json!({ "tab": "review" })).unwrap();
    window.settled_draw(host, 1.0);
    (id, window)
}

const NOTICES: [&str; 5] = [
    "머리글 변경(삽입, 민지): \"제목\"",
    "바닥글 변경(삽입, 민지): \"쪽\"",
    "글상자 변경(삽입, 민지): \"상자\"",
    "각주 변경(삭제, 준): \"주석\"",
    "미주 변경(삽입, 민지): \"끝\"",
];

#[test]
fn next_and_previous_wrap_across_all_six_stories_and_a_new_caret_replaces_focus() {
    let mut host = Host::start();
    let (id, mut window) = review_file(&mut host, &six_stories());
    let body = id_of(&mut host, &id, "AB");
    click(&mut window, &mut host, "다음");
    assert_eq!(editor_selection(&window), (body.clone(), 1, 2));
    for (button, order) in [("다음", [0, 1, 2, 3, 4]), ("이전", [4, 3, 2, 1, 0])] {
        for index in order {
            click(&mut window, &mut host, button);
            assert_eq!(window.message().as_deref(), Some(NOTICES[index]), "{button}");
            assert!(window.app.inline_text_edit.is_none() && window.app.insertion_range().is_none());
        }
        click(&mut window, &mut host, button);
        assert_eq!(editor_selection(&window), (body.clone(), 1, 2));
        assert_eq!(window.message(), None, "the previous story's notice is gone");
    }
    click(&mut window, &mut host, "다음");
    edit(&mut window, &mut host, &body, 1);
    assert_eq!(window.message(), None, "a body caret also clears the previous story's notice");
    click(&mut window, &mut host, "적용 안 함");
    assert_eq!(texts(&mut host, &id)[0], "A");
    assert_eq!(window.message().as_deref(), Some(NOTICES[0]), "the header is still pending");
}

#[test]
fn a_pending_body_selection_cannot_replace_a_newer_header_focus() {
    let mut host = Host::start();
    let (id, mut window) = review_file(&mut host, &six_stories());
    window.step(&mut host, "doc.revision_next", json!({})).unwrap();
    assert!(window.app.cell_follow_pending());
    window.step(&mut host, "doc.revision_next", json!({})).unwrap();
    window.settled_draw(&mut host, 1.0);
    assert_eq!(window.message().as_deref(), Some(NOTICES[0]));
    assert!(window.app.inline_text_edit.is_none() && window.app.insertion_range().is_none());
    click(&mut window, &mut host, "적용 안 함");
    assert_eq!(texts(&mut host, &id)[0], "AB");
    assert_eq!(window.message().as_deref(), Some(NOTICES[1]));
}

#[test]
fn review_resolves_by_story_id_advances_and_reopens_with_only_a_footer_change() {
    let mut host = Host::start();
    let (id, mut window) = review_file(&mut host, &six_stories());
    click(&mut window, &mut host, "다음");
    click(&mut window, &mut host, "다음");
    for (label, revision, next) in [
        ("적용", "header1:1", 1),
        ("다음", "", 2),
        ("적용 안 함", "document:2", 3),
        ("적용 안 함", "footnotes:1", 4),
    ] {
        let before = window.calls.len();
        click(&mut window, &mut host, label);
        if !revision.is_empty() {
            let (_, params, _) = window.calls[before..].iter().find(|(method, _, _)| method == "changes.apply").unwrap();
            assert_eq!(params["operations"][0]["revision_id"], revision);
        }
        assert_eq!(window.message().as_deref(), Some(NOTICES[next]));
    }
    click(&mut window, &mut host, "적용");
    assert_eq!(editor_selection(&window), (id_of(&mut host, &id, "AB"), 1, 2));
    click(&mut window, &mut host, "적용");
    assert_eq!(window.message().as_deref(), Some(NOTICES[1]));

    let bytes = saved_package(&mut window, &mut host, &id);
    let package = designllm_package::Package::open(&bytes).unwrap();
    let xml = |name| std::str::from_utf8(package.part(name).unwrap()).unwrap();
    assert!(xml("word/header1.xml").contains("제목"));
    assert!(!xml("word/document.xml").contains("상자"));
    assert!(xml("word/footnotes.xml").contains("주석"));
    let (reopened, mut window) = review_file(&mut host, &bytes);
    assert_eq!(changes(&mut host, &reopened), ["insertion 쪽"]);
    click(&mut window, &mut host, "이전");
    assert_eq!(window.message().as_deref(), Some(NOTICES[1]));
    click(&mut window, &mut host, "적용 안 함");
    assert!(changes(&mut host, &reopened).is_empty());
    for label in ["적용", "적용 안 함", "이전", "다음"] {
        assert!(!control(&mut window, &mut host, label).enabled);
    }
}

/// 적용 on selected characters resolves those, and the rest of the change comes next.
#[test]
fn accept_takes_the_selected_characters_only() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, vec![paragraph("가나다")]);
    let first = id_of(&mut host, &id, "가나다");
    track(&mut window, &mut host, &[(&first, 1, 1, "WXYZ")]);
    edit(&mut window, &mut host, &first, 2);
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::SHIFT)]);
    press(&mut window, &mut host, vec![key(Key::ArrowRight, Modifiers::SHIFT)]);
    assert_eq!(editor_selection(&window), (first.clone(), 2, 4));
    click(&mut window, &mut host, "적용");
    assert_eq!(changes(&mut host, &id), ["insertion W", "insertion Z"]);
    assert_eq!(editor_selection(&window), (first, 4, 5));
}

/// A change on a page that is not drawn: the page is found from the pages drawn, and its paragraph opens there.
#[test]
fn next_reaches_a_change_many_pages_away() {
    let mut host = Host::start();
    let names: Vec<String> = (0..400).map(|index| format!("문단 {index}")).collect();
    let (id, mut window) = open(&mut host, names.iter().map(|name| paragraph(name)).collect());
    let (near, far) = (id_of(&mut host, &id, "문단 1"), id_of(&mut host, &id, "문단 390"));
    track(&mut window, &mut host, &[(&near, 0, 0, "앞 "), (&far, 0, 0, "뒤 ")]);
    let pages = window.app.page_sizes().len();
    assert!(pages > 5, "{pages} pages");
    edit(&mut window, &mut host, &near, 4);
    click(&mut window, &mut host, "다음");
    for _ in 0..200 {
        if window.app.inline_text_edit.is_some() {
            break;
        }
        window.settle(&mut host);
        window.frame(&mut host, 1.0, Vec::new());
    }
    assert_eq!(editor_selection(&window), (far.clone(), 0, 2));
    let page = window.app.inline_text_edit.as_ref().expect("the paragraph is edited").page_index;
    assert!(window.app.page_textures.get(&page).is_some_and(|page| page.frames.contains_key(&far)));
}

/// `text parent done` of the document's comments.
fn comments(host: &mut Host, id: &str) -> Vec<(String, bool, bool)> {
    let native = host.artifact(id).native.expect("a DOCX document");
    let list = native.preserved.get(designllm_contracts::DOCX_COMMENTS_KEY).and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter().map(|c| (c["text"].as_str().unwrap_or_default().to_owned(), c["parent"].is_string(), c["done"] == true)).collect()
}

/// Clicks the entry of an open 메모 menu that shows `text`.
fn click_entry(window: &mut Window, host: &mut Host, text: &str) {
    crate::ui_record::begin();
    window.frame(host, 1.0, Vec::new());
    let entry = crate::ui_record::finish().into_iter().rev().find(|control| control.label.contains(text)).unwrap_or_else(|| panic!("{text} is listed"));
    window.click(host, 1.0, entry.rect.center(), false);
    for _ in 0..20 {
        window.settle(host);
        window.frame(host, 1.0, Vec::new());
    }
}

/// 회신 opens a dialog on the comment chosen in its menu, and 완료 turns the chosen comment's mark on and off.
#[test]
fn the_comment_buttons_reply_and_mark_done() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, vec![paragraph("가나다")]);
    let first = id_of(&mut host, &id, "가나다");
    window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "review" })).expect("the Review tab");
    for label in ["회신", "완료"] {
        assert!(!control(&mut window, &mut host, label).enabled, "{label} waits for a comment");
    }
    window.step(&mut host, "doc.comment", json!({ "paragraph_id": first, "start": 0, "end": 2, "text": "질문" })).expect("a comment");
    window.settled_draw(&mut host, 1.0);

    click(&mut window, &mut host, "회신");
    click_entry(&mut window, &mut host, "질문");
    let text = control(&mut window, &mut host, "내용");
    window.click(&mut host, 1.0, text.rect.center(), false);
    press(&mut window, &mut host, vec![eframe::egui::Event::Text("답".into())]);
    click(&mut window, &mut host, "확인");
    let listed = |text: &str, reply: bool, done: bool| (text.to_owned(), reply, done);
    assert_eq!(comments(&mut host, &id), [listed("질문", false, false), listed("답", true, false)]);

    for done in [true, false] {
        click(&mut window, &mut host, "완료");
        click_entry(&mut window, &mut host, "질문");
        assert_eq!(comments(&mut host, &id), [listed("질문", false, done), listed("답", true, false)]);
    }
}
