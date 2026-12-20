//! `Operation::CopyText` (record 395): Word's paste of a copy made in the same document, saved and read back. The expected
//! XML is what Word writes for the same paste (`tests/word-oracle/paragraph_copy_objects.py`).

use designllm_contracts::{Operation, TextRange};

use crate::paragraph_split_tests::{body_paragraphs, picture, Doc};

const LINK: &str = r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:t>LINK</w:t></w:r></w:hyperlink>"#;

/// "ab BOLD LINK [picture] z" with a bookmark over "ab ", the paragraph a copy is taken from.
fn source() -> String {
    format!(
        r#"<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t xml:space="preserve">ab </w:t></w:r><w:bookmarkEnd w:id="0"/><w:r><w:rPr><w:b/></w:rPr><w:t>BOLD</w:t></w:r>{LINK}{}<w:r><w:t>z</w:t></w:r></w:p>"#,
        picture(1)
    )
}

fn length(doc: &Doc, id: &str) -> u32 {
    designllm_flow::LogicalParagraph::new(&doc.paragraph(id)).len()
}

/// Copies "b BOLD LINK [picture] z" (from the second character to the end) to grapheme `at` of paragraph `to`.
fn copy(doc: &mut Doc, from: &str, to: &str, at: u32) {
    let end = length(doc, from);
    doc.apply(vec![Operation::CopyText { source: TextRange { paragraph_id: from.into(), start: 1, end }, paragraph_id: to.into(), at }]).unwrap();
}

fn source_id(doc: &Doc) -> String {
    doc.paragraphs().into_iter().find(|p| p.runs.iter().any(|r| r.text == "BOLD")).expect("the source paragraph").id
}

/// What the copy is in a saved paragraph: bold text, the link with its start tag, a picture with its own drawing id, and no
/// bookmark.
fn assert_copy(paragraph: &str, xml: &str) {
    assert!(paragraph.contains(r#"<w:t xml:space="preserve">b </w:t>"#), "{xml}");
    assert!(paragraph.contains(r#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">BOLD</w:t>"#), "{xml}");
    assert!(paragraph.contains(r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:t xml:space="preserve">LINK</w:t></w:r></w:hyperlink>"#), "{xml}");
    assert!(paragraph.contains(r#"<wp:docPr id="2" name="Picture 1"/>"#) && paragraph.contains(r#"r:embed="rIdImg""#), "{xml}");
    assert!(!paragraph.contains("bookmarkStart"), "{xml}");
}

#[test]
fn a_copy_pasted_in_another_paragraph_keeps_its_formatting_link_and_picture() {
    // Word: copy_to_paragraph.
    let mut doc = Doc::open(&format!(r#"{}<w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, source()), false);
    let (from, to) = (source_id(&doc), doc.id("Second"));
    copy(&mut doc, &from, &to, 6);
    let pasted = doc.paragraph(&to);
    assert!(pasted.runs.iter().any(|run| run.text == "BOLD" && run.style.bold), "{pasted:?}");
    assert!(pasted.runs.iter().any(|run| run.protected), "the picture is in the model: {pasted:?}");
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<wp:docPr id="1" name="Picture 1"/>"#) && paragraphs[0].contains("bookmarkStart"), "the source stays: {xml}");
    assert!(paragraphs[1].contains(r#"<w:t xml:space="preserve">Second</w:t></w:r><w:r><w:t xml:space="preserve">b </w:t>"#), "{xml}");
    assert_copy(&paragraphs[1], &xml);
    assert!(reopened[1].starts_with("Secondb BOLDLINK") && reopened[1].ends_with('z'), "{reopened:?}");
}

#[test]
fn a_copy_pasted_in_a_table_cell_goes_in_the_cell() {
    // Word: copy_to_cell.
    let table = r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>cell2</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let mut doc = Doc::open(&format!("{}{table}", source()), false);
    let (from, to) = (source_id(&doc), doc.id("cell"));
    copy(&mut doc, &from, &to, 4);
    let (xml, _) = doc.saved();
    let cell = &xml[xml.find("<w:tc>").unwrap()..xml.find("</w:tc>").unwrap()];
    assert!(cell.contains(r#"<w:t xml:space="preserve">cell</w:t>"#), "{xml}");
    assert_copy(cell, &xml);
}

/// A copy pasted with Track Changes on is a tracked insertion that keeps its link, as Word writes it (413): the link is a
/// `HYPERLINK` field (` \l "mark" `, no `\h` as the link has `w:history`) whose begin, code, separator, text and end are inside
/// one `w:ins`. Reject All leaves `Second` and no link or field; Accept All keeps the field.
#[test]
fn a_copy_pasted_with_tracking_on_keeps_its_link_as_word_does() {
    let open = || {
        let mut doc = Doc::open(&format!(r#"{}<w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, source()), true);
        let (from, to) = (source_id(&doc), doc.id("Second"));
        copy(&mut doc, &from, &to, 6);
        doc
    };
    let mut doc = open();
    let (xml, reopened) = doc.saved();
    let pasted = body_paragraphs(&xml)[1].replace(r#" xml:space="preserve""#, "");
    assert!(pasted.contains(r#"w:author="DesignLLMTool""#) && !pasted.contains("<w:hyperlink"), "{xml}");
    let field = format!(r#"{BEGIN}<w:r><w:instrText> HYPERLINK \l "mark" </w:instrText></w:r>{SEPARATE}<w:r><w:t>LINK</w:t></w:r>{END}</w:ins>"#);
    assert!(pasted.contains(&format!(r#"Z">{field}"#)), "one w:ins around the field: {pasted}");
    assert!(pasted.contains(r#"<wp:docPr id="2" "#), "{xml}");
    assert!(reopened[1].starts_with("Secondb BOLDLINK") && reopened[1].ends_with('z'), "{reopened:?}");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts()[1], "Second");
    let rejected = body_paragraphs(&doc.saved().0)[1].clone();
    assert!(!rejected.contains("fldChar") && !rejected.contains("instrText") && !rejected.contains("<w:hyperlink"), "{rejected}");
    let mut accepted = open();
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    let kept = body_paragraphs(&accepted.saved().0)[1].clone();
    assert!(kept.matches("<w:fldChar").count() == 3 && kept.contains(r#" HYPERLINK \l "mark" </w:instrText>"#) && !kept.contains("<w:ins "), "{kept}");
    assert!(accepted.texts()[1].starts_with("Secondb BOLDLINK"));
}

const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

/// What Word writes when it pastes a copy of the whole link `L` + bold `MN` to `http://example.com/` with Track Changes on
/// (`tests/word-oracle/tracked_paste_link.py` text_external_whole, Word 16), its `w:ins` without attributes.
const WORD_PASTED_LINK: &str = r#"<w:ins><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> HYPERLINK "http://example.com/" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>MN</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="end"/></w:r></w:ins>"#;

/// A paragraph with its `w:ins` attributes and `xml:space` taken out.
fn ins_form(paragraph: &str) -> String {
    let mut out = paragraph.replace(r#" xml:space="preserve""#, "");
    while let Some(at) = out.find("<w:ins ") {
        let close = at + out[at..].find('>').expect("a tag end");
        out.replace_range(at..close, "<w:ins");
    }
    out
}

/// The external link `L` + bold `MN` copied whole (or `LM` only) and pasted after `Next` with Track Changes on is written
/// exactly as Word writes it: the `HYPERLINK "http://example.com/"` field in one `w:ins`, the end run with the last run's bold.
#[test]
fn a_tracked_paste_of_an_external_link_is_the_field_word_writes() {
    let body = r#"<w:p><w:r><w:t>A</w:t></w:r><w:hyperlink r:id="rIdL" w:history="1"><w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>MN</w:t></w:r></w:hyperlink><w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"#;
    for (end, pasted) in [(4, WORD_PASTED_LINK.to_string()), (3, WORD_PASTED_LINK.replace(">MN<", ">M<"))] {
        let mut doc = crate::tracked_atom_delete_tests::open_body_linked(body, "http://example.com/");
        let (from, to) = (doc.paragraphs()[0].id.clone(), doc.id("Next"));
        doc.apply(vec![Operation::CopyText { source: TextRange { paragraph_id: from, start: 1, end }, paragraph_id: to, at: 4 }]).expect("pasted");
        let (xml, reopened) = doc.saved();
        assert_eq!(ins_form(&body_paragraphs(&xml)[1]), format!("<w:r><w:t>Next</w:t></w:r>{pasted}</w:p>"));
        assert_eq!(reopened[1], if end == 4 { "NextLMN" } else { "NextLM" });
    }
}

/// Word's tracked paste of a link (a `HYPERLINK` field in a `w:ins` of another author) reads as the insertion's text, `NextLMN`,
/// not as one object. Letters typed or deleted in it, its text replaced, with or without Track Changes, and a second save after
/// opening the saved file again, keep the field's begin, separator and end and its code. Deleting all of its text is refused
/// and changes nothing (Word deletes the field whole; the field would stay empty). Reject All leaves `Next` and no field.
#[test]
fn a_link_word_pasted_with_tracking_on_reads_as_its_text_and_stays_a_field() {
    let body = format!(r#"<w:p><w:r><w:t>Next</w:t></w:r>{}</w:p>"#, WORD_PASTED_LINK.replace("<w:ins>", r#"<w:ins w:id="2" w:author="user" w:date="2026-12-20T13:00:00Z">"#));
    let kept = |doc: &Doc| {
        let saved = body_paragraphs(&doc.saved().0)[0].clone();
        assert!(saved.matches("<w:fldChar").count() == 3 && saved.contains(r#" HYPERLINK "http://example.com/" </w:instrText>"#), "{saved}");
    };
    for track in [true, false] {
        for (start, end, text, after) in [(5, 5, "X", "NextLXMN"), (5, 6, "", "NextLN"), (4, 7, "X", "NextX")] {
            let mut doc = Doc::open(&body, track);
            assert_eq!(doc.texts(), ["NextLMN"]);
            let id = doc.paragraphs()[0].id.clone();
            let edit = vec![Operation::ReplaceText { range: TextRange { paragraph_id: id, start, end }, text: text.into() }];
            doc.apply(edit).unwrap_or_else(|error| panic!("track {track}, {start}..{end}: {error}"));
            assert_eq!(doc.texts(), [after], "track {track}, {start}..{end}");
            kept(&doc);
            let mut again = Doc::from_bytes(&doc.save_bytes());
            let id = again.paragraphs()[0].id.clone();
            let edit = vec![Operation::ReplaceText { range: TextRange { paragraph_id: id, start: 4, end: 4 }, text: "Y".into() }];
            again.apply(edit).unwrap_or_else(|error| panic!("again, track {track}, {start}..{end}: {error}"));
            kept(&again);
        }
    }
    for track in [true, false] {
        let mut doc = Doc::open(&body, track);
        let id = doc.paragraphs()[0].id.clone();
        let before = body_paragraphs(&doc.saved().0)[0].clone();
        for (start, end) in [(4, 7), (3, 7)] {
            let edit = vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start, end }, text: String::new() }];
            assert!(doc.apply(edit).is_err(), "track {track}, {start}..{end}");
        }
        assert_eq!((doc.texts(), body_paragraphs(&doc.saved().0)[0].clone()), (vec!["NextLMN".to_string()], before));
    }
    let mut doc = Doc::open(&body, true);
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["Next"]);
    assert!(!body_paragraphs(&doc.saved().0)[0].contains("fldChar"));
}

#[test]
fn each_copy_of_a_picture_has_its_own_drawing_id() {
    let mut doc = Doc::open(&format!(r#"{}<w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, source()), false);
    let (from, to) = (source_id(&doc), doc.id("Second"));
    copy(&mut doc, &from, &to, 6);
    copy(&mut doc, &from, &to, 0);
    let (xml, _) = doc.saved();
    let ids: Vec<&str> = xml.match_indices(r#"<wp:docPr id=""#).map(|(at, _)| &xml[at + 14..at + 15]).collect();
    assert_eq!(ids, ["1", "2", "3"], "ids in the order the copies are written: {xml}");
    assert_eq!(xml.matches("<w:hyperlink ").count(), 3, "{xml}");
    assert_eq!(xml.matches(r#"r:embed="rIdImg""#).count(), 3, "{xml}");
}

#[test]
fn a_copy_inside_one_paragraph_keeps_the_bold() {
    let mut doc = Doc::open(r#"<w:p><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:b/><w:i/></w:rPr><w:t>STRONG</w:t></w:r></w:p>"#, false);
    let id = doc.id("plain STRONG");
    doc.apply(vec![Operation::CopyText { source: TextRange { paragraph_id: id.clone(), start: 8, end: 12 }, paragraph_id: id.clone(), at: 0 }]).unwrap();
    assert_eq!(doc.texts(), ["RONGplain STRONG"]);
    let (xml, _) = doc.saved();
    assert!(xml.contains(r#"<w:r><w:rPr><w:b/><w:i/></w:rPr><w:t xml:space="preserve">RONG</w:t></w:r><w:r><w:t xml:space="preserve">plain </w:t></w:r>"#), "{xml}");
}
