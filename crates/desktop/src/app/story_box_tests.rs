//! Editing a Word text box's text in the window (record 434): a click on the box's line opens its paragraph's edit; typing,
//! Enter, Backspace at a paragraph's start and Delete at the box's end act in the box; the saved file has the edited paragraphs in
//! the box's choice and fallback; Track Changes on keeps the box closed.

use eframe::egui::{self, Event, Key, Modifiers};

use super::story_enter_tests::{caret, key, press, save_and_reopen};
use super::story_split_tests::open_docx;
use super::test_support::{Host, Window};

/// Word's inline text box run (Word 16 output with its `o:gfxdata` left out, the namespaces declared on the run) holding `text` in
/// its `wps` choice and its VML fallback.
fn word_box(text: &str) -> String {
    let content = format!("<w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent>");
    format!(
        concat!(
            r#"<w:r xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" "#,
            r#"xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word">"#,
            r#"<w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">"#,
            r#"<wp:extent cx="1828800" cy="457200"/><wp:effectExtent l="0" t="0" r="19050" b="19050"/><wp:docPr id="1" name="Text Box 1"/><wp:cNvGraphicFramePr/>"#,
            r#"<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr>"#,
            r#"<a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>"#,
            r#"<a:ln w="6350"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr><wps:txbx>{c}</wps:txbx>"#,
            r#"<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr>"#,
            r#"</wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice><mc:Fallback><w:pict>"#,
            r##"<v:shape id="Text Box 1" o:spid="_x0000_s1026" type="#_x0000_t202" style="width:2in;height:36pt;mso-position-horizontal-relative:char;mso-position-vertical-relative:line" filled="f" strokeweight=".5pt">"##,
            r#"<v:textbox>{c}</v:textbox><w10:anchorlock/></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>"#
        ),
        c = content
    )
}

/// The ids of the paragraphs of the document's first text box, from the window's key.
fn box_ids(host: &mut Host, id: &str) -> Vec<String> {
    let artifact = host.artifact(id);
    let list = artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_TEXT_BOXES_KEY)).cloned().expect("the document lists its text box");
    list[0]["paragraphs"].as_array().expect("paragraphs").iter().map(|p| p["id"].as_str().expect("an id").to_owned()).collect()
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

/// A click before grapheme `at` of a box paragraph.
fn click_box(window: &mut Window, host: &mut Host, paragraph_id: &str, at: u32) {
    let point = point_of(window, paragraph_id, at) - egui::vec2(2.0, 0.0);
    window.click(host, 1.0, point, false);
    press(window, host, Vec::new());
}

/// The texts of the paragraphs of each `w:txbxContent` of a saved document part.
fn box_texts(xml: &str) -> Vec<Vec<String>> {
    xml.split("<w:txbxContent>")
        .skip(1)
        .map(|part| super::story_enter_tests::paragraph_texts(&part[..part.find("</w:txbxContent>").expect("an end")]))
        .collect()
}

#[test]
fn text_box_click_type_enter_backspace_save_and_reopen() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">알파 </w:t></w:r>{}<w:r><w:t>베타</w:t></w:r></w:p>"#, word_box("Box text"));
    let (id, mut window) = open_docx(&mut host, &body, false);
    let first = box_ids(&mut host, &id)[0].clone();

    // A click on the box's line opens its paragraph; typing goes into the box.
    click_box(&mut window, &mut host, &first, 3);
    assert_eq!(caret(&window), (first.clone(), 3), "the caret is in the box: {:?}", window.message());
    assert_eq!(window.message(), None, "the click on the box's text is answered without an error");
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    // Enter at the end makes the box's second paragraph, where the caret goes.
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::NONE)]);
    press(&mut window, &mut host, vec![key(Key::Enter, Modifiers::NONE), Event::Text("둘".into())]);
    let ids = box_ids(&mut host, &id);
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(caret(&window), (ids[1].clone(), 1));
    let (xml, reopened) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(box_texts(&xml), [vec!["BoxX text".to_string(), "둘".to_string()], vec!["BoxX text".to_string(), "둘".to_string()]], "the choice and the fallback: {xml}");
    assert!(reopened.iter().any(|t| t.starts_with("알파 ") && t.ends_with("베타")), "the body keeps its text: {reopened:?}");

    // Backspace at the start of the second paragraph joins it to the first; Delete at the box's end does nothing.
    click_box(&mut window, &mut host, &ids[1], 0);
    assert_eq!(caret(&window), (ids[1].clone(), 0));
    press(&mut window, &mut host, vec![key(Key::Backspace, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 9), "where the texts meet");
    press(&mut window, &mut host, vec![key(Key::End, Modifiers::NONE), key(Key::Delete, Modifiers::NONE)]);
    assert_eq!(caret(&window), (first.clone(), 10));
    // The caret keys stay in the box.
    press(&mut window, &mut host, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    assert_eq!(caret(&window).0, first);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    assert_eq!(box_texts(&xml), [vec!["BoxX text둘".to_string()], vec!["BoxX text둘".to_string()]], "{xml}");
}

/// With Track Changes on, typing and Delete in a box are tracked as Word tracks them (record 450; before, the box stayed
/// closed): `X` typed after `B` is a tracked insertion and the `o` Delete takes a tracked deletion, in the choice and the
/// fallback alike.
#[test]
fn text_box_edits_are_tracked_while_tracking_changes() {
    let mut host = Host::start();
    let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">알파 </w:t></w:r>{}</w:p>"#, word_box("Box"));
    let (id, mut window) = open_docx(&mut host, &body, false);
    window.step(&mut host, "doc.track_changes", serde_json::json!({ "on": true })).expect("tracking");
    window.settled_draw(&mut host, 1.0);
    let first = box_ids(&mut host, &id)[0].clone();
    click_box(&mut window, &mut host, &first, 1);
    assert_eq!(caret(&window), (first.clone(), 1), "the box opens: {:?}", window.message());
    press(&mut window, &mut host, vec![Event::Text("X".into())]);
    press(&mut window, &mut host, vec![key(Key::Delete, Modifiers::NONE)]);
    let (xml, _) = save_and_reopen(&mut window, &mut host, &id);
    let contents: Vec<&str> = xml.split("<w:txbxContent>").skip(1).map(|part| &part[..part.find("</w:txbxContent>").expect("an end")]).collect();
    assert_eq!(contents.len(), 2, "{xml}");
    for content in contents {
        assert!(content.contains("<w:ins ") && content.contains(">X</w:t>"), "the typed X is a tracked insertion: {content}");
        assert!(content.contains("<w:del ") && content.contains(">o</w:delText>"), "the o is a tracked deletion: {content}");
    }
}
