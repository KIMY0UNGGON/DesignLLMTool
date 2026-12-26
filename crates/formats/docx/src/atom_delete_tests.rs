//! Deleting a picture, a field, a link or a note reference as one character of a text edit (record 410): the model after
//! `ReplaceText` over the atom, the saved `document.xml`, and the file read back.

use designllm_contracts::{Operation, TextRange};

use crate::paragraph_split_tests::{body_paragraphs, picture, Doc};

fn delete(doc: &Doc, paragraph_id: &str, start: u32, end: u32, text: &str) -> Operation {
    let _ = doc;
    Operation::ReplaceText { range: TextRange { paragraph_id: paragraph_id.into(), start, end }, text: text.into() }
}

/// The picture between `A` and `B` goes with a text edit over it; the saved paragraph has no drawing.
#[test]
fn a_text_edit_over_a_picture_deletes_it() {
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{}<w:r><w:t>B</w:t></w:r></w:p>"#, picture(1));
    let mut doc = Doc::open(&body, false);
    let id = doc.paragraphs()[0].id.clone();
    let op = delete(&doc, &id, 1, 2, "");
    doc.apply(vec![op]).expect("the picture is deleted");
    assert_eq!(doc.texts(), ["AB"]);
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert!(!paragraphs[0].contains("<w:drawing>"), "{xml}");
    assert_eq!(reopened, ["AB"]);
}

/// Of two pictures, the first goes; a later edit of the paragraph keeps the second, and the save checks it as the paragraph's
/// only picture.
#[test]
fn a_later_edit_after_a_deleted_picture_keeps_the_other_picture() {
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{}<w:r><w:t>B</w:t></w:r>{}<w:r><w:t>C</w:t></w:r></w:p>"#, picture(1), picture(2));
    let mut doc = Doc::open(&body, false);
    let id = doc.paragraphs()[0].id.clone();
    let op = delete(&doc, &id, 1, 2, "");
    doc.apply(vec![op]).expect("the first picture is deleted");
    let op = delete(&doc, &id, 0, 0, "X");
    doc.apply(vec![op]).expect("a later edit");
    let op = delete(&doc, &id, 4, 4, "Y");
    doc.apply(vec![op]).expect("another edit");
    let (xml, _) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert!(!paragraphs[0].contains(r#"<wp:docPr id="1""#) && paragraphs[0].contains(r#"<wp:docPr id="2""#), "{xml}");
    assert_protected(&doc, "Picture 2");
    let second = designllm_contracts::new_id();
    doc.apply(vec![Operation::SplitParagraph { paragraph_id: id, offset: 3, new_paragraph_id: second.clone() }]).unwrap();
    doc.apply(vec![delete(&doc, &second, 0, 0, "Z")]).unwrap();
    assert_eq!(doc.saved().1, ["XAB", "Z\u{FFFC}YC"]);
    assert_protected(&doc, "Picture 2");
}

fn assert_protected(doc: &Doc, original: &str) {
    let mut package = designllm_package::Package::open(&doc.save_bytes()).unwrap();
    let name = crate::write::MAIN_DOCUMENT_PART;
    let xml = std::str::from_utf8(package.part(name).unwrap()).unwrap();
    assert!(xml.contains(original));
    package.set_part(name, xml.replacen(original, "changed", 1).into_bytes()).unwrap();
    let report = crate::verify::verify_output(doc.artifact(), &package.encode().unwrap());
    assert!(report.diagnostics.iter().any(|d| d.blocking && d.code == crate::diag::PROTECTED_CHANGED), "{report:?}");
}

#[test]
fn a_second_deletion_keeps_the_last_fields_markers_protected() {
    let mut doc = Doc::open(&format!("<w:p>{FIELD}{FIELD}{FIELD}</w:p>"), false);
    let id = doc.paragraphs()[0].id.clone();
    for _ in 0..2 {
        doc.apply(vec![delete(&doc, &id, 0, 3, "")]).unwrap();
    }
    assert_eq!(doc.saved().1, ["LMN"]);
    assert_protected(&doc, "QUOTE");
}

#[test]
fn typing_after_a_final_link_keeps_its_formatting_outside_the_link() {
    let body = r#"<w:p><w:r><w:t>A</w:t></w:r><w:hyperlink w:anchor="mark"><w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:rStyle w:val="Hyperlink"/><w:i/></w:rPr><w:t>M</w:t></w:r></w:hyperlink></w:p>"#;
    for track in [false, true] {
        let mut doc = Doc::open(body, track);
        doc.apply(vec![delete(&doc, &doc.id("ALM"), 3, 3, "X")]).unwrap();
        let (xml, reopened) = doc.saved();
        assert_eq!(reopened, ["ALMX"]);
        let after = xml.split_once("</w:hyperlink>").unwrap().1;
        assert!(after.contains(r#"<w:rPr><w:rStyle w:val="Hyperlink"/><w:i/></w:rPr>"#) && after.contains(">X</w:t>"), "{xml}");
        assert_eq!(after.contains("<w:ins "), track);
    }
}

#[test]
fn typing_past_a_link_keeps_its_hidden_deletion_and_bookmark_together() {
    let body = r#"<w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r><w:del w:id="6" w:author="Other"><w:r><w:delText>D</w:delText></w:r></w:del></w:hyperlink><w:bookmarkEnd w:id="1"/></w:p>"#;
    let mut doc = Doc::open(body, false);
    doc.apply(vec![delete(&doc, &doc.id("LM"), 2, 2, "X")]).unwrap();
    let (xml, reopened) = doc.saved();
    assert_eq!(reopened, ["LMX"]);
    assert_eq!(xml.matches("<w:hyperlink ").count(), 1);
    assert!(xml.contains(r#"</w:del></w:hyperlink><w:bookmarkEnd w:id="1"/><w:r><w:t xml:space="preserve">X"#), "{xml}");
}

const FIELD: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> QUOTE "LMN" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LMN</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

fn field_doc(before: &str, after: &str) -> (Doc, String) {
    let text = |t: &str| if t.is_empty() { String::new() } else { format!("<w:r><w:t>{t}</w:t></w:r>") };
    let doc = Doc::open(&format!("<w:p>{}{FIELD}{}</w:p>", text(before), text(after)), false);
    let id = doc.paragraphs()[0].id.clone();
    (doc, id)
}

/// Word's own field (410b): a deletion of its whole result deletes the field; no field character or code is left.
#[test]
fn deleting_a_whole_field_result_deletes_the_field() {
    let (mut doc, id) = field_doc("A", "B");
    let op = delete(&doc, &id, 1, 4, "");
    doc.apply(vec![op]).expect("the field is deleted");
    let (xml, reopened) = doc.saved();
    let paragraph = &body_paragraphs(&xml)[0];
    assert!(!paragraph.contains("fldChar") && !paragraph.contains("instrText"), "{xml}");
    assert_eq!(reopened, ["AB"]);
}

/// Deleting one letter inside the result keeps the field (Word: `L|MN` Delete gives `ALNB`).
#[test]
fn deleting_inside_a_field_result_keeps_the_field() {
    let (mut doc, id) = field_doc("A", "B");
    let op = delete(&doc, &id, 2, 3, "");
    doc.apply(vec![op]).expect("one letter");
    let (xml, reopened) = doc.saved();
    let paragraph = &body_paragraphs(&xml)[0];
    assert_eq!(paragraph.matches("<w:fldChar").count(), 3, "{xml}");
    assert_eq!(reopened, ["ALNB"]);
}

/// Text typed right after a field goes after its end, before it at a paragraph's start, and after it at a paragraph's end
/// (Word: `ALMNXB`; the field stays `LMN`).
#[test]
fn text_typed_at_a_field_edge_goes_outside_the_field() {
    for (before, after, at, expected) in [("A", "B", 4, "ALMNXB"), ("", "B", 0, "XLMNB"), ("A", "", 4, "ALMNX")] {
        let (mut doc, id) = field_doc(before, after);
        let op = delete(&doc, &id, at, at, "X");
        doc.apply(vec![op]).expect("typed");
        let (xml, reopened) = doc.saved();
        let paragraph = &body_paragraphs(&xml)[0];
        let result = &paragraph[paragraph.find(r#"w:fldCharType="separate""#).unwrap()..paragraph.find(r#"w:fldCharType="end""#).unwrap()];
        assert!(result.contains(">LMN<") && !result.contains('X'), "{expected}: {xml}");
        assert_eq!(reopened, [expected], "{xml}");
    }
}

/// The texts of the notes of the `kind` part (`footnote`, `endnote`) of the package `bytes`, separators left out.
fn note_texts(bytes: &[u8], kind: &str) -> Vec<String> {
    let package = designllm_package::Package::open(bytes).unwrap();
    let xml = String::from_utf8(package.part(&format!("word/{kind}s.xml")).unwrap().to_vec()).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let w = crate::tree::NS_W;
    doc.root_element()
        .children()
        .filter(|n| n.is_element() && n.attribute((w, "type")).is_none())
        .map(|n| n.descendants().filter(|t| t.has_tag_name((w, "t"))).filter_map(|t| t.text()).collect::<String>().trim().to_owned())
        .collect()
}

/// A footnote or an endnote reference of the file deleted with a text edit takes its note out of the notes part; the other
/// note stays (Word: tests/word-oracle/note_reference_delete.py, record 417).
#[test]
fn deleting_a_note_reference_deletes_its_note() {
    for kind in ["footnote", "endnote"] {
        let mut made = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>", false);
        let ids: Vec<String> = made.paragraphs().iter().map(|p| p.id.clone()).collect();
        let insert = |paragraph_id: &str, offset: u32, text: &str| {
            let (paragraph_id, text) = (paragraph_id.into(), text.into());
            if kind == "footnote" { Operation::InsertFootnote { paragraph_id, offset, text } } else { Operation::InsertEndnote { paragraph_id, offset, text } }
        };
        made.apply(vec![insert(&ids[0], 1, "note1"), insert(&ids[1], 4, "note2")]).expect("two notes");
        let mut doc = Doc::from_bytes(&made.save_bytes());
        assert_eq!(note_texts(&doc.save_bytes(), kind), ["note1", "note2"], "{kind}");
        let id = doc.paragraphs()[0].id.clone();
        let op = delete(&doc, &id, 1, 2, "");
        doc.apply(vec![op]).expect("the reference is deleted");
        // The note left is the first one: Word shows it as 1 (i).
        assert_eq!(doc.texts(), ["AB", if kind == "footnote" { "Next1" } else { "Nexti" }]);
        assert_eq!(note_texts(&doc.save_bytes(), kind), ["note2"], "{kind}");
        let (xml, reopened) = doc.saved();
        assert!(!body_paragraphs(&xml)[0].contains("Reference"), "{xml}");
        assert_eq!(reopened[0], "AB", "{kind}");
    }
}
