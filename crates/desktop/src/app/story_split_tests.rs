//! Enter in a Word paragraph whose two sides both hold links, pictures or tracked changes (record 393), driven by keys through
//! the window's input path on a file opened from disk; the saved file is read back and opened again.

use designllm_contracts::{Intent, Operation};
use eframe::egui::{Key, Modifiers};
use serde_json::json;

use super::story_enter_tests::{caret, edit, id_of, key, press, save_and_reopen, texts};
use super::test_support::{Host, Window};
use super::Screen;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";

/// An inline picture run (`rIdImg`) with drawing id `id`.
pub(super) fn picture(id: u32) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="190500" cy="190500"/><wp:docPr id="{id}" name="Picture {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="190500" cy="190500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// A DOCX file whose body is `body` (with `settings` holding `w:trackRevisions` when `track`), opened from disk in a window.
pub(super) fn open_docx(host: &mut Host, body: &str, track: bool) -> (String, Window) {
    let blank = host.create("docx", "문서");
    let dir = std::env::temp_dir().join(format!("designllm-story-split-{}", designllm_contracts::new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let template = dir.join("blank.docx");
    let revision = host.artifact(&blank).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": blank, "expected_revision": revision,
        "target_path": template.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let mut package = designllm_package::Package::open(&std::fs::read(&template).expect("the blank file")).expect("a package");
    let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#);
    package.set_part("word/document.xml", xml.into_bytes()).expect("the document part");
    if body.contains("rIdImg") {
        let image = r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#;
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").expect("rels").to_vec()).expect("UTF-8");
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{image}</Relationships>")).into_bytes()).expect("rels");
        package.set_part("word/media/image1.png", PNG.to_vec()).expect("the picture");
        let types = String::from_utf8(package.part("[Content_Types].xml").expect("types").to_vec()).expect("UTF-8");
        if !types.contains(r#"Extension="png""#) {
            package.set_part("[Content_Types].xml", types.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#).into_bytes()).expect("types");
        }
    }
    if track {
        let settings = String::from_utf8(package.part("word/settings.xml").expect("settings").to_vec()).expect("UTF-8");
        let at = settings.find("<w:settings").and_then(|start| settings[start..].find('>').map(|end| start + end + 1)).expect("the settings element");
        package.set_part("word/settings.xml", format!("{}<w:trackRevisions/>{}", &settings[..at], &settings[at..]).into_bytes()).expect("settings");
    }
    let path = dir.join("input.docx");
    std::fs::write(&path, package.encode().expect("the package")).expect("written");
    let opened = host.call("artifact.open", json!({
        "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
    }))
    .expect("opened");
    let id = opened["id"].as_str().expect("an id").to_owned();
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    (id, window)
}

/// The `w:p` elements of the saved body, in order.
pub(super) fn body_paragraphs(xml: &str) -> Vec<String> {
    let body = &xml[xml.find("<w:body>").expect("a body") + "<w:body>".len()..xml.rfind("<w:sectPr").expect("a section")];
    body.split("<w:p>").flat_map(|part| part.split("<w:p ")).filter(|part| !part.is_empty()).map(str::to_string).collect()
}

/// Enter inside a link that has another link after it: both paragraphs keep a `w:hyperlink` with the link's start tag.
#[test]
fn story_enter_inside_a_link_with_a_link_after_it() {
    let mut host = Host::start();
    let link = |text: &str| format!(r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:t>{text}</w:t></w:r></w:hyperlink>"#);
    let body = format!(r#"<w:p>{}<w:r><w:t xml:space="preserve"> mid </w:t></w:r>{}</w:p>"#, link("LINKTEXT"), link("TAIL"));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let first = id_of(&mut host, &id, "LINKTEXT mid TAIL");
    edit(&mut window, &mut host, &first, 4);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_ne!(caret(&window).0, first, "the caret is in the new paragraph");
    assert_eq!(caret(&window).1, 0);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    assert_eq!(texts(&mut host, &id), ["LINK", "TEXT mid TAIL"]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert_eq!(paragraphs[0].matches(r#"<w:hyperlink w:anchor="mark" w:history="1">"#).count(), 1, "{xml}");
    assert_eq!(paragraphs[1].matches(r#"<w:hyperlink w:anchor="mark" w:history="1">"#).count(), 2, "{xml}");
    assert_eq!(reopened, ["LINK", "TEXT mid TAIL"]);
}

/// A paragraph that holds a picture cannot be edited in the window yet (`inline_text_target_node_ids` refuses protected runs), so
/// the split between two pictures goes through the operation an agent sends (`SplitParagraph`): each paragraph has one whole
/// picture.
#[test]
fn split_paragraph_operation_between_two_pictures() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{}<w:r><w:t>B</w:t></w:r>{}<w:r><w:t>C</w:t></w:r></w:p>"#, picture(1), picture(2));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let document = super::story_enter_tests::flow(&mut host, &id);
    let first = super::story::body_paragraph_ids(&document)[0].clone();
    // A, picture, B | picture, C.
    let split = Operation::SplitParagraph { paragraph_id: first, offset: 3, new_paragraph_id: designllm_contracts::new_id() };
    host.apply(&id, vec![split], [Intent::Content].into_iter().collect()).expect("the paragraph is split");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<wp:docPr id="1""#) && paragraphs[0].contains(">B</w:t>") && !paragraphs[0].contains(r#"<wp:docPr id="2""#), "{xml}");
    assert!(paragraphs[1].contains(r#"<wp:docPr id="2""#) && paragraphs[1].contains(">C</w:t>"), "{xml}");
    assert_eq!(reopened.len(), 2, "{reopened:?}");
}

/// Enter inside a tracked insertion with track changes off: each paragraph holds one part of the insertion, the second with
/// a new `w:id`; both marks are plain.
#[test]
fn story_enter_inside_a_tracked_insertion() {
    let mut host = Host::start();
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:ins w:id="5" w:author="Ann" w:date="2026-01-02T03:04:00Z"><w:r><w:t>INSERTED</w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>"#;
    let (id, mut window) = open_docx(&mut host, body, false);
    let first = id_of(&mut host, &id, "Hello INSERTEDworld");
    edit(&mut window, &mut host, &first, 10);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    window.app.finish_inline_text_edit();
    press(&mut window, &mut host, Vec::new());
    assert_eq!(texts(&mut host, &id), ["Hello INSE", "RTEDworld"]);
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<w:ins w:id="5" w:author="Ann""#) && paragraphs[0].contains(">INSE</w:t>"), "{xml}");
    assert!(paragraphs[1].contains(r#"w:author="Ann" w:date="2026-01-02T03:04:00Z"><w:r><w:t xml:space="preserve">RTED</w:t>"#), "{xml}");
    assert!(!paragraphs[1].contains(r#"w:id="5""#), "{xml}");
    assert_eq!(reopened, ["Hello INSE", "RTEDworld"]);
}

/// Enter, then Backspace at the new paragraph's start, gives back one paragraph with the link whole.
#[test]
fn story_enter_then_backspace_in_a_link_gives_the_paragraph_back() {
    let mut host = Host::start();
    let body = r#"<w:p><w:hyperlink w:anchor="mark"><w:r><w:t>LINKTEXT</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> mid </w:t></w:r><w:hyperlink w:anchor="other"><w:r><w:t>TAIL</w:t></w:r></w:hyperlink></w:p>"#;
    let (id, mut window) = open_docx(&mut host, body, false);
    let first = id_of(&mut host, &id, "LINKTEXT mid TAIL");
    edit(&mut window, &mut host, &first, 4);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE)]);
    press(&mut window, &mut host, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 4), "the caret where the texts meet");
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(body_paragraphs(&xml).len(), 1, "{xml}");
    assert_eq!(xml.matches("<w:hyperlink").count(), 2, "the link is whole again: {xml}");
    assert!(xml.contains(r#">LINK</w:t></w:r><w:r><w:t xml:space="preserve">TEXT</w:t></w:r></w:hyperlink>"#), "{xml}");
    assert_eq!(reopened, ["LINKTEXT mid TAIL"]);
}
