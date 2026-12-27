//! Text edits inside text boxes (record 434, `text_box_edit.rs`): typing, Delete, Enter and a join in a box's paragraphs are
//! written into the box's `w:txbxContent` and, as Word writes them, into the `mc:Fallback`'s too; the page's source map has the
//! box's lines; the window's key lists the box's paragraphs.

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, Id, Operation, TextRange};
use designllm_flow as flow;
use designllm_package::Package;

use crate::engine::{document_of, DocxEngine};
use crate::template;
use crate::text_box_edit::paragraph_id;
use crate::word_axes::{Assets, Product};
use crate::write;

const ROOT: &str = concat!(
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" "#,
    r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" "#,
    r#"xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" "#,
    r#"xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" "#,
    r#"xmlns:w10="urn:schemas-microsoft-com:office:word">"#
);

/// Word's inline text box run (Word 16, `textbox_edit_cases.py` start document, `o:gfxdata` left out), holding `content` in its
/// choice and in its VML fallback.
fn word_box(content: &str) -> String {
    format!(
        concat!(
            r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">"#,
            r#"<wp:extent cx="1828800" cy="457200"/><wp:effectExtent l="0" t="0" r="19050" b="19050"/><wp:docPr id="1" name="Text Box 1"/><wp:cNvGraphicFramePr/>"#,
            r#"<a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">"#,
            r#"<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
            r#"<a:noFill/><a:ln w="6350"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent>{c}</w:txbxContent></wps:txbx>"#,
            r#"<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr>"#,
            r#"</wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice><mc:Fallback><w:pict>"#,
            r#"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#,
            r##"<v:shape id="Text Box 1" o:spid="_x0000_s1026" type="#_x0000_t202" style="width:2in;height:36pt;visibility:visible;mso-wrap-style:square;mso-position-horizontal:absolute;mso-position-horizontal-relative:char;mso-position-vertical:absolute;mso-position-vertical-relative:line;v-text-anchor:top" filled="f" strokeweight=".5pt">"##,
            r#"<v:fill o:detectmouseclick="t"/><v:textbox><w:txbxContent>{c}</w:txbxContent></v:textbox><w10:anchorlock/></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>"#
        ),
        c = content
    )
}

/// A floating VML text box (`w:pict`, no alternate content) holding `content`.
fn vml_box(content: &str) -> String {
    format!(
        concat!(
            r##"<w:r><w:pict><v:shape id="Text Box 2" type="#_x0000_t202" style="position:absolute;margin-left:72pt;margin-top:300pt;width:200pt;height:60pt;mso-position-horizontal-relative:page;mso-position-vertical-relative:page" strokeweight=".5pt">"##,
            r#"<v:textbox><w:txbxContent>{c}</w:txbxContent></v:textbox></v:shape></w:pict></w:r>"#
        ),
        c = content
    )
}

/// The blank package with `body` as its body (Word's namespaces declared) and `w:trackRevisions` when `track`.
fn docx(body: &str, track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    let xml = format!(r#"{ROOT}<w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#);
    package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    if track {
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:trackRevisions/></w:settings>"#;
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    package.encode().unwrap()
}

type ListedBox = (Id, Id, Vec<(Id, String)>);

/// The boxes of the window's key: (run, body paragraph, the box paragraphs' ids and texts).
fn listed(artifact: &Artifact) -> Vec<ListedBox> {
    let Some(list) = artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_TEXT_BOXES_KEY)) else { return Vec::new() };
    list.as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let paragraphs: Vec<designllm_contracts::Paragraph> = serde_json::from_value(entry["paragraphs"].clone()).unwrap();
            let texts = paragraphs.iter().map(|p| (p.id.clone(), p.runs.iter().map(|r| r.text.as_str()).collect())).collect();
            (entry["run"].as_str().unwrap().to_string(), entry["paragraph"].as_str().unwrap().to_string(), texts)
        })
        .collect()
}

fn change(product: &Product, assets: &Assets, artifact: &Artifact, operations: Vec<Operation>) -> Result<Artifact, String> {
    let ctx = EngineContext { assets, renderer: &product.renderer };
    let next = DocxEngine.prepare_change(artifact, &operations, &ctx).map_err(|e| e.message)?.artifact;
    let blocking: Vec<_> = DocxEngine.validate(&next, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    Ok(next)
}

/// The inner XML of each `w:txbxContent` of the saved document part, in order.
fn saved_contents(product: &Product, assets: &Assets, artifact: &Artifact) -> (Vec<String>, String) {
    let bytes = product.save(artifact, assets).unwrap();
    let package = Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let mut out = Vec::new();
    let mut rest = xml.as_str();
    while let Some(at) = rest.find("<w:txbxContent>") {
        let inner = &rest[at + "<w:txbxContent>".len()..];
        let end = inner.find("</w:txbxContent>").unwrap();
        out.push(inner[..end].to_string());
        rest = &inner[end..];
    }
    (out, xml)
}

fn replace(id: &str, start: u32, end: u32, text: &str) -> Operation {
    Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: text.into() }
}

fn body_texts(artifact: &Artifact) -> Vec<String> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document_of(artifact).unwrap(), |p| out.push(p.runs.iter().map(|r| r.text.as_str()).collect()));
    out
}

/// Typing, Delete, Enter and a join in Word's inline box (choice and VML fallback): both contents take the written paragraphs
/// as Word writes them (`type_mid`, `delete_char`, `enter_end`, `backspace_join`), the body keeps its text, the page's source
/// map has the box's line, the key lists the box, and the saved file opens again with the edited box.
#[test]
fn text_box_edits_are_written_into_the_choice_and_the_fallback() {
    let product = Product::new();
    let assets = Assets::default();
    let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">Alpha </w:t></w:r>{}<w:r><w:t>beta.</w:t></w:r></w:p><w:p><w:r><w:t>End.</w:t></w:r></w:p>"#, word_box("<w:p><w:r><w:t>Box text</w:t></w:r></w:p>"));
    let artifact = product.open(&docx(&body, false), &assets).unwrap();
    let boxes = listed(&artifact);
    assert_eq!(boxes.len(), 1, "{boxes:?}");
    let (run, paragraph, paragraphs) = boxes[0].clone();
    let p0 = paragraph_id(&run, 0);
    assert_eq!(paragraphs, vec![(p0.clone(), "Box text".to_string())]);
    let inspected = DocxEngine.inspect(&artifact, &[paragraph.clone(), p0.clone(), paragraph.clone()]).unwrap();
    assert_eq!(inspected["nodes"][0]["id"], paragraph);
    assert_eq!(inspected["nodes"][1]["text"], "Box text");
    assert_eq!(inspected["nodes"][2], inspected["nodes"][0]);
    let missing = DocxEngine.inspect(&artifact, &["missing".into()]).unwrap_err();
    assert_eq!(missing.affected_ids, ["missing"]);
    let scene = product.layout(&artifact, &assets).unwrap();
    let region = scene.pages[0].source_map.iter().find(|r| r.logical_range.as_ref().is_some_and(|l| l.paragraph_id == p0));
    assert!(region.is_some_and(|r| r.grapheme_rects.len() == 8), "the box's line is in the source map: {:?}", scene.pages[0].source_map);

    // Typing "X" after "Box": both contents.
    let typed = change(&product, &assets, &artifact, vec![replace(&p0, 3, 3, "X")]).unwrap();
    let (contents, xml) = saved_contents(&product, &assets, &typed);
    assert_eq!(contents.len(), 2, "{xml}");
    assert_eq!(contents[0], contents[1], "the fallback is kept in step");
    assert!(contents[0].contains("BoxX") || (contents[0].contains(">Box<") && contents[0].contains(">X<")), "{}", contents[0]);
    assert_eq!(listed(&typed)[0].2, vec![(p0.clone(), "BoxX text".to_string())]);
    assert_eq!(body_texts(&typed), body_texts(&artifact), "the body keeps its text");
    assert!(listed(&typed)[0].1 == paragraph);

    // Delete the "X" again, then Enter at the end and "Two".
    let deleted = change(&product, &assets, &typed, vec![replace(&p0, 3, 4, "")]).unwrap();
    assert_eq!(listed(&deleted)[0].2[0].1, "Box text");
    let p1 = paragraph_id(&run, 1);
    let wrong = change(&product, &assets, &deleted, vec![Operation::SplitParagraph { paragraph_id: p0.clone(), offset: 8, new_paragraph_id: "elsewhere".into() }]);
    assert!(wrong.is_err_and(|e| e.contains(&p1)), "a new box paragraph is named by its place");
    let entered = change(&product, &assets, &deleted, vec![Operation::SplitParagraph { paragraph_id: p0.clone(), offset: 8, new_paragraph_id: p1.clone() }]).unwrap();
    let entered = change(&product, &assets, &entered, vec![replace(&p1, 0, 0, "Two")]).unwrap();
    assert_eq!(listed(&entered)[0].2, vec![(p0.clone(), "Box text".to_string()), (p1.clone(), "Two".to_string())]);
    let (contents, _) = saved_contents(&product, &assets, &entered);
    assert_eq!(contents[0], contents[1]);
    assert_eq!(contents[0].matches("<w:p>").count() + contents[0].matches("<w:p ").count(), 2, "{}", contents[0]);

    // Backspace at the start of "Two" joins it to the first paragraph.
    let joined = change(&product, &assets, &entered, vec![Operation::MergeParagraphs { paragraph_id: p0.clone(), next_id: p1.clone() }]).unwrap();
    assert_eq!(listed(&joined)[0].2, vec![(p0.clone(), "Box textTwo".to_string())]);
    let (contents, _) = saved_contents(&product, &assets, &joined);
    assert_eq!(contents[0], contents[1]);

    // A change set that mixes a box and the body, or splits before typing, is refused.
    let body_paragraph = paragraph.clone();
    assert!(change(&product, &assets, &joined, vec![replace(&p0, 0, 0, "a"), replace(&body_paragraph, 0, 0, "b")]).is_err());
    assert!(change(&product, &assets, &joined, vec![Operation::SplitParagraph { paragraph_id: p0.clone(), offset: 1, new_paragraph_id: p1.clone() }, replace(&p0, 0, 0, "a")]).is_err());

    // The saved file opens again with the edited box, and saves again.
    let bytes = product.save(&joined, &assets).unwrap();
    let reopened = product.open(&bytes, &assets).unwrap();
    assert_eq!(listed(&reopened)[0].2[0].1, "Box textTwo");
    product.save(&reopened, &assets).unwrap();
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("edited_word_box.docx"), &bytes).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("edited_word_box_typed.docx"), product.save(&typed, &assets).unwrap()).unwrap();
    }
}

/// A floating box inserted here (record 438, with Word's VML fallback) and a VML box are edited where they are: the inserted box's
/// fallback is kept in step, and the VML box stays VML (`vml_only`).
#[test]
fn inserted_and_vml_boxes_are_edited() {
    let product = Product::new();
    let assets = Assets::default();
    let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">Alpha </w:t></w:r>{}</w:p>"#, vml_box("<w:p><w:r><w:t>Vml text</w:t></w:r></w:p>"));
    let artifact = product.open(&docx(&body, false), &assets).unwrap();
    let mut alpha = None;
    flow::tree::for_each_paragraph(document_of(&artifact).unwrap(), |p| alpha = alpha.clone().or(Some(p.id.clone())));
    let inserted = change(&product, &assets, &artifact, vec![Operation::InsertTextBox { paragraph_id: alpha.unwrap(), offset: 6, text: "새 상자".into(), width: 1_828_800, height: 457_200, wrap: Some(designllm_contracts::TextBoxWrap::Square), left: 0, top: 0 }]).unwrap();
    let boxes = listed(&inserted);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    let new_box = boxes.iter().find(|b| b.2[0].1 == "새 상자").unwrap();
    let vml = boxes.iter().find(|b| b.2[0].1 == "Vml text").unwrap();
    let edited = change(&product, &assets, &inserted, vec![replace(&paragraph_id(&new_box.0, 0), 4, 4, " 글")]).unwrap();
    let edited = change(&product, &assets, &edited, vec![replace(&paragraph_id(&vml.0, 0), 0, 3, "VML")]).unwrap();
    let (contents, xml) = saved_contents(&product, &assets, &edited);
    assert_eq!(contents.len(), 3, "{xml}");
    assert!(xml.contains("<wp:anchor "), "the inserted box floats: {xml}");
    assert_eq!(contents.iter().filter(|c| c.contains("새 상자 글")).count(), 2, "the inserted box's VML fallback is kept in step: {xml}");
    assert!(xml.contains("<v:textbox><w:txbxContent>") && contents.iter().any(|c| c.contains("VML")), "{xml}");
    let texts: Vec<String> = listed(&edited).iter().map(|b| b.2[0].1.clone()).collect();
    assert!(texts.contains(&"새 상자 글".to_string()) && texts.contains(&"VML text".to_string()), "{texts:?}");
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("edited_inserted_and_vml.docx"), product.save(&edited, &assets).unwrap()).unwrap();
    }
}

/// With Track Changes on, a box's edits are tracked as Word tracks them (record 450, `textbox_track_cases.py`): typed text in
/// `w:ins`, deleted text in `w:del`, the mark of Enter's paragraph inserted and the mark a join takes deleted, the same in the
/// choice and the fallback. The body's tracked insertion has `w:id="1"`; the box's changes take other ids.
#[test]
fn track_changes_tracks_a_boxs_edits_as_word_does() {
    let product = Product::new();
    let assets = Assets::default();
    let body = format!(
        r#"<w:p><w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Alpha</w:t></w:r></w:ins>{}</w:p>"#,
        word_box("<w:p><w:r><w:t>Box text</w:t></w:r></w:p>")
    );
    let tracked = product.open(&docx(&body, true), &assets).unwrap();
    let run = listed(&tracked)[0].0.clone();
    let (p0, p1) = (paragraph_id(&run, 0), paragraph_id(&run, 1));
    // The ids of the tracked insertions and deletions of a document part.
    let ids = |xml: &str| -> Vec<String> {
        let mut found: Vec<String> = ["<w:ins w:id=\"", "<w:del w:id=\""]
            .iter()
            .flat_map(|key| xml.split(key).skip(1).map(|rest| rest[..rest.find('"').unwrap()].to_string()))
            .collect();
        found.sort();
        found
    };
    let distinct = |xml: &str| {
        let all = ids(xml);
        let mut unique = all.clone();
        unique.dedup();
        assert_eq!(all, unique, "every tracked change has an id of its own, the fallback's too");
    };
    let saved = |artifact: &Artifact, name: &str| {
        if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
            std::fs::write(std::path::Path::new(&dir).join(format!("tracked_{name}.docx")), product.save(artifact, &assets).unwrap()).unwrap();
        }
        let (contents, xml) = saved_contents(&product, &assets, artifact);
        assert_eq!(contents.len(), 2, "{xml}");
        let same_ids = |c: &str| c.split(" w:id=\"").map(|piece| piece.split_once('"').map_or(piece, |(_, rest)| rest).to_string()).collect::<Vec<_>>();
        assert_eq!(same_ids(&contents[0]), same_ids(&contents[1]), "the fallback is kept in step");
        distinct(&xml);
        (contents[0].clone(), xml)
    };

    let typed = change(&product, &assets, &tracked, vec![replace(&p0, 3, 3, "X")]).unwrap();
    let (content, xml) = saved(&typed, "type_mid");
    assert!(content.contains(">Box<") && content.contains("<w:ins ") && content.contains(">X</w:t></w:r></w:ins>"), "{content}");
    let all = ids(&xml);
    assert_eq!(all.iter().filter(|id| *id == "1").count(), 1, "the body's id stays its own: {all:?}");
    // A second edit of the box: the changes of both edits keep ids of their own in both copies.
    let twice = change(&product, &assets, &typed, vec![replace(&p0, 0, 0, "Y")]).unwrap();
    let (content, xml) = saved(&twice, "type_twice");
    assert_eq!((content.matches("<w:ins ").count(), ids(&xml).len()), (2, 5), "{xml}");

    let deleted = change(&product, &assets, &tracked, vec![replace(&p0, 3, 4, "")]).unwrap();
    let (content, _) = saved(&deleted, "delete_char");
    assert!(content.contains("<w:del ") && content.contains("<w:delText xml:space=\"preserve\"> </w:delText>"), "{content}");
    // The box with a tracked deletion is edited again; the deletion stays.
    let again = change(&product, &assets, &deleted, vec![replace(&p0, 0, 0, "Z")]).unwrap();
    let (content, _) = saved(&again, "delete_then_type");
    assert!(content.contains(">Z</w:t></w:r></w:ins>") && content.contains("> </w:delText>"), "{content}");

    let entered = change(&product, &assets, &tracked, vec![Operation::SplitParagraph { paragraph_id: p0.clone(), offset: 3, new_paragraph_id: p1.clone() }]).unwrap();
    let (content, _) = saved(&entered, "enter_mid");
    assert_eq!(content.matches("<w:p>").count() + content.matches("<w:p ").count(), 2, "{content}");
    assert!(content.contains("<w:rPr><w:ins "), "the first paragraph's mark is inserted: {content}");

    let two = format!("<w:p>{}</w:p>", word_box("<w:p><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"));
    let two = product.open(&docx(&two, true), &assets).unwrap();
    let run = listed(&two)[0].0.clone();
    let joined = change(&product, &assets, &two, vec![Operation::MergeParagraphs { paragraph_id: paragraph_id(&run, 0), next_id: paragraph_id(&run, 1) }]).unwrap();
    let (content, _) = saved(&joined, "backspace_join");
    assert!(content.contains("<w:rPr><w:del "), "the joined mark is deleted: {content}");
}
