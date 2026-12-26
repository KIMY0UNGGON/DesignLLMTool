//! A footnote or endnote reference deleted, and text typed over fields, links and note references, with Track Changes on (record
//! 414). Word 16's results are from `word-oracle/tracked_note_and_replace_cases.py`.

use designllm_contracts::{Operation, TextRange};
use designllm_package::Package;

use crate::paragraph_split_tests::{body_paragraphs, Doc};
use crate::tracked_atom_delete_tests::{open_body_linked, word_form};

fn replace(doc: &mut Doc, id: &str, start: u32, end: u32, text: &str) -> Result<(), String> {
    doc.apply(vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: text.into() }])
}

fn part(doc: &Doc, name: &str) -> String {
    String::from_utf8(Package::open(&doc.save_bytes()).unwrap().part(name).unwrap().to_vec()).unwrap()
}

/// The `w:footnote` or `w:endnote` elements of the saved part that are notes of the document (not the separators).
fn notes(doc: &Doc, kind: &str) -> Vec<String> {
    let xml = part(doc, &format!("word/{kind}s.xml"));
    let (open, close) = (format!("<w:{kind} "), format!("</w:{kind}>"));
    xml.split(&open).skip(1).map(|rest| rest[..rest.find(&close).unwrap()].to_string()).filter(|note| !note.contains("eparator")).collect()
}

/// `AB` with a note after `A`, made without Track Changes; `inside` changes the saved note's markup. Track Changes is on after.
fn with_note(kind: &str, inside: impl Fn(String) -> String) -> (Doc, String) {
    let mut doc = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p>", false);
    let paragraph_id = doc.paragraphs()[0].id.clone();
    let text = "note one".to_string();
    let insert = if kind == "footnote" { Operation::InsertFootnote { paragraph_id, offset: 1, text } } else { Operation::InsertEndnote { paragraph_id, offset: 1, text } };
    doc.apply(vec![insert]).unwrap();
    let mut package = Package::open(&doc.save_bytes()).unwrap();
    let name = format!("word/{kind}s.xml");
    let xml = inside(String::from_utf8(package.part(&name).unwrap().to_vec()).unwrap());
    package.set_part(&name, xml.into_bytes()).unwrap();
    let mut doc = Doc::from_bytes(&package.encode().unwrap());
    doc.apply(vec![Operation::SetTrackChanges { on: true }]).unwrap();
    let id = doc.paragraphs()[0].id.clone();
    (doc, id)
}

/// The reference goes into a `w:del` and the note stays, its paragraph marks and all its text deleted too, its own number among
/// it (Word's footnote_sel, endnote_sel, footnote_two). Accept All leaves `AB` and no note; Reject All gives the reference and the
/// note back.
#[test]
fn a_tracked_delete_of_a_note_reference_deletes_its_note_too() {
    for kind in ["footnote", "endnote"] {
        for two in [false, true] {
            let second = |xml: String| if two { xml.replacen(&format!("</w:p></w:{kind}>"), &format!(r#"</w:p><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>second</w:t></w:r></w:p></w:{kind}>"#), usize::MAX) } else { xml };
            let only_note = |xml: String| {
                let at = xml.find("note one").unwrap();
                format!("{}{}", &xml[..at], second(xml[at..].to_string()))
            };
            let (mut doc, id) = with_note(kind, only_note);
            let (body, note) = (body_paragraphs(&part(&doc, "word/document.xml"))[0].clone(), notes(&doc, kind));
            assert_eq!(note.len(), 1);
            replace(&mut doc, &id, 1, 2, "").unwrap();
            assert_eq!(doc.texts()[0], "AB");
            let saved = word_form(&body_paragraphs(&doc.saved().0)[0]);
            assert!(saved.starts_with("<w:r><w:t>A</w:t></w:r><w:del><w:r>") && saved.ends_with("</w:r></w:del><w:r><w:t>B</w:t></w:r>"), "{saved}");
            assert!(saved.contains(&format!("<w:{kind}Reference ")) && saved.matches("<w:del>").count() == 1, "{saved}");
            let deleted = notes(&doc, kind);
            assert_eq!(deleted.len(), 1, "the note stays");
            let marked = word_form(&deleted[0]);
            let paragraphs = 1 + usize::from(two);
            // One `w:del` in each paragraph's mark and one around its runs.
            assert_eq!((marked.matches("<w:p>").count(), marked.matches("<w:del/>").count() + marked.matches("<w:del>").count()), (paragraphs, 2 * paragraphs), "{marked}");
            let whole = |start: usize| (marked[..start].rfind("<w:del>"), marked[..start].rfind("</w:del>"));
            for held in [format!("<w:{kind}Ref/>"), "note one</w:delText>".to_string()] {
                let (open, close) = whole(marked.find(&held).unwrap_or_else(|| panic!("{held}: {marked}")));
                assert!(open > close, "{held} is deleted: {marked}");
            }
            let shown = |doc: &Doc, wanted: &str| {
                doc.scene().pages.into_iter().flat_map(|page| page.primitives).any(|p| matches!(p, designllm_contracts::Primitive::Text { text, .. } if text.contains(wanted)))
            };
            assert!(!shown(&doc, "note") && !shown(&doc, "second"), "the page shows no deleted note");
            assert!(!marked.contains("<w:t>") && marked.contains("<w:delText>second</w:delText>") == two, "{marked}");
            let mut accepted = Doc::from_bytes(&doc.save_bytes());
            accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).unwrap();
            assert_eq!(accepted.texts()[0], "AB");
            assert!(!accepted.saved().0.contains("Reference"));
            doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).unwrap();
            assert_eq!(word_form(&body_paragraphs(&doc.saved().0)[0]), word_form(&body), "rejected");
            let back = notes(&doc, kind);
            assert!(!back[0].contains("w:del") && back[0].contains("note one") && back[0].contains(&format!("<w:{kind}Ref/>")) && back[0].contains("second") == two, "{}", back[0]);
            assert_eq!(back[0].matches("<w:p>").count() + back[0].matches("<w:p ").count(), note[0].matches("<w:p>").count() + note[0].matches("<w:p ").count());
        }
    }
}

/// The ids of the changes are each used once in the document, its footnotes and its endnotes.
#[test]
fn the_changes_of_a_deleted_note_have_ids_of_their_own() {
    let (mut doc, id) = with_note("footnote", |xml| xml);
    replace(&mut doc, &id, 0, 2, "").unwrap();
    let ids = |xml: &str| -> Vec<String> { xml.split("<w:del ").skip(1).map(|rest| rest[rest.find("w:id=\"").unwrap() + 6..].split('"').next().unwrap().to_string()).collect() };
    let mut all = ids(&doc.saved().0);
    all.extend(ids(&part(&doc, "word/footnotes.xml")));
    let count = all.len();
    all.sort();
    all.dedup();
    assert!(count >= 3 && all.len() == count, "{all:?}");
    assert_eq!(doc.texts()[0], "B");
}

/// A note that holds more than runs of text is not deleted with Track Changes on: Word's markup for it is not measured.
#[test]
fn a_note_with_a_link_or_a_change_in_it_is_not_deleted_as_a_change() {
    for (from, to) in [
        ("</w:p></w:footnote>", r#"<w:hyperlink w:anchor="x"><w:r><w:t>link</w:t></w:r></w:hyperlink></w:p></w:footnote>"#),
        ("</w:p></w:footnote>", r#"<w:ins w:id="90" w:author="Other" w:date="2026-01-01T00:00:00Z"><w:r><w:t>more</w:t></w:r></w:ins></w:p></w:footnote>"#),
    ] {
        let (mut doc, id) = with_note("footnote", |xml| {
            let at = xml.find("note one").unwrap();
            format!("{}{}", &xml[..at], xml[at..].replacen(from, to, 1))
        });
        let before = doc.saved().0;
        assert!(replace(&mut doc, &id, 1, 2, "").is_err(), "{to}");
        assert_eq!(doc.saved().0, before);
    }
}

const A: &str = "<w:r><w:t>A</w:t></w:r>";
const B: &str = "<w:r><w:t>B</w:t></w:r>";
const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
const X: &str = "<w:ins><w:r><w:t>X</w:t></w:r></w:ins>";

fn page(code: &str) -> String {
    format!(r#"{BEGIN}<w:r><w:{code} xml:space="preserve"> PAGE </w:{code}></w:r>{SEPARATE}<w:r><w:rPr><w:noProof/></w:rPr><w:{}>1</w:{}></w:r>{END}"#, result(code), result(code))
}

fn result(code: &str) -> &'static str {
    if code == "instrText" { "t" } else { "delText" }
}

/// Text typed over a range that takes fields and links whole: one `w:del` with all of it and one `w:ins` of plain text in the
/// formatting around the range (Word's replace_page_before, replace_link_before). The engine puts the insertion first, Word the
/// deletion; both leave the same text when accepted and when rejected.
#[test]
fn text_typed_over_a_field_or_a_link_is_one_insertion_beside_one_deletion() {
    let link = r#"<w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let deleted_link = format!(r#"{BEGIN}<w:r><w:delInstrText> HYPERLINK "http://example.com/" \h </w:delInstrText></w:r>{SEPARATE}<w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:delText>LM</w:delText></w:r><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:fldChar w:fldCharType="end"/></w:r>"#);
    let simple = r#"<w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple>"#;
    let deleted_simple = format!(r#"{BEGIN}<w:r><w:delInstrText> PAGE </w:delInstrText></w:r>{SEPARATE}<w:r><w:delText>1</w:delText></w:r>{END}"#);
    let deleted_page = page("delInstrText").replace(r#" xml:space="preserve""#, "");
    let of = |text: &str| format!("<w:r><w:delText>{text}</w:delText></w:r>");
    // (between A and B, range, the paragraph saved, the text rejected, the text accepted)
    let cases = [
        (page("instrText"), (1, 2), format!("{A}{X}<w:del>{deleted_page}</w:del>{B}"), "A1B", "AXB"),
        (page("instrText"), (0, 2), format!("{X}<w:del>{}{deleted_page}</w:del>{B}", of("A")), "A1B", "XB"),
        (page("instrText"), (1, 3), format!("{A}{X}<w:del>{deleted_page}{}</w:del>", of("B")), "A1B", "AX"),
        (simple.to_string(), (1, 2), format!("{A}{X}<w:del>{deleted_simple}</w:del>{B}"), "A1B", "AXB"),
        (link.to_string(), (0, 3), format!("{X}<w:del>{}{deleted_link}</w:del>{B}", of("A")), "ALMB", "XB"),
        (link.to_string(), (1, 4), format!("{A}{X}<w:del>{deleted_link}{}</w:del>", of("B")), "ALMB", "AX"),
    ];
    for (object, (start, end), expected, rejected, accepted) in cases {
        let open = || open_body_linked(&format!(r#"<w:p>{A}{object}{B}</w:p>"#), "http://example.com/");
        let mut doc = open();
        let id = doc.paragraphs()[0].id.clone();
        replace(&mut doc, &id, start, end, "X").unwrap_or_else(|e| panic!("{object} {start}..{end}: {e}"));
        assert_eq!(doc.texts(), [accepted], "{object} {start}..{end}");
        assert_eq!(word_form(&body_paragraphs(&doc.saved().0)[0]), expected, "{object} {start}..{end}");
        let mut yes = Doc::from_bytes(&doc.save_bytes());
        yes.apply(vec![Operation::ResolveAllRevisions { accept: true }]).unwrap();
        assert_eq!(yes.texts(), [accepted]);
        assert!(!yes.saved().0.contains("fldChar") && !yes.saved().0.contains("hyperlink"));
        doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).unwrap();
        assert_eq!(doc.texts(), [rejected]);
        assert!(doc.saved().0.contains("</w:instrText>"));
    }
}

#[test]
fn replacing_a_standalone_field_or_link_tracks_both_changes() {
    let link = r#"<w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let simple = r#"<w:fldSimple w:instr=" PAGE "><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:fldSimple>"#;
    let page = page("instrText").replace("<w:noProof/>", "<w:b/><w:noProof/>");
    for (object, end, original) in [(page.clone(), 1, "1"), (simple.to_string(), 1, "1"), (link.to_string(), 2, "LM"), (format!("{page}{link}"), 3, "1LM")] {
        let mut doc = open_body_linked(&format!("<w:p>{object}</w:p>"), "http://example.com/");
        let id = doc.paragraphs()[0].id.clone();
        replace(&mut doc, &id, 0, end, "X").unwrap();
        let (xml, reopened) = doc.saved();
        assert_eq!(reopened, ["X"]);
        let saved = word_form(&body_paragraphs(&xml)[0]);
        assert_eq!(saved.matches("<w:del>").count(), 1, "{saved}");
        assert_eq!(saved.matches("<w:ins>").count(), 1, "{saved}");
        assert!(saved.starts_with("<w:del>") && saved.ends_with("</w:ins>"), "{saved}");
        if original == "LM" {
            assert_eq!(saved.matches("HYPERLINK").count(), 2, "{saved}");
            assert!(saved.contains(r#"<w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>X</w:t>"#), "{saved}");
        } else {
            assert!(saved.contains(X), "{saved}");
        }
        for accept in [false, true] {
            let mut resolved = Doc::from_bytes(&doc.save_bytes());
            resolved.apply(vec![Operation::ResolveAllRevisions { accept }]).unwrap();
            assert_eq!(resolved.texts(), [if accept { "X" } else { original }]);
        }
    }
}

#[test]
fn replacing_a_standalone_link_keeps_attributes_without_field_switches() {
    let body = r#"<w:p><w:hyperlink r:id="rIdL" w:docLocation="section"><w:r><w:t>LM</w:t></w:r></w:hyperlink></w:p>"#;
    let mut doc = open_body_linked(body, "http://example.com/");
    let id = doc.id("LM");
    replace(&mut doc, &id, 0, 2, "X").unwrap();
    let (xml, reopened) = doc.saved();
    assert_eq!(reopened, ["X"]);
    assert!(xml.contains(r#"w:docLocation="section""#) && xml.contains(">LM</w:delText>"), "{xml}");
}

/// Text typed over exactly a link stays in the link (Word's replace_link_alone).
#[test]
fn text_typed_over_exactly_a_link_stays_in_the_link() {
    let link = r#"<w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>LM</w:t></w:r></w:hyperlink>"#;
    let mut doc = open_body_linked(&format!("<w:p>{A}{link}{B}</w:p>"), "http://example.com/");
    let id = doc.paragraphs()[0].id.clone();
    replace(&mut doc, &id, 1, 3, "X").unwrap();
    assert_eq!(doc.texts(), ["AXB"]);
    let saved = word_form(&body_paragraphs(&doc.saved().0)[0]);
    let typed = r#"<w:hyperlink r:id="rIdL"><w:ins><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>X</w:t></w:r></w:ins>"#;
    assert!(saved.starts_with(&format!("{A}{typed}")) && saved.matches("<w:del>").count() == 1 && saved.contains("<w:delText>LM</w:delText>"), "{saved}");
    let mut accepted = Doc::from_bytes(&doc.save_bytes());
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).unwrap();
    assert_eq!(accepted.texts(), ["AXB"]);
    assert!(accepted.saved().0.contains("<w:hyperlink ") && !accepted.saved().0.contains("LM"));
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).unwrap();
    assert_eq!(doc.texts(), ["ALMB"]);
}

/// Text typed over a note reference: the insertion beside the deleted reference, the note deleted (Word's footnote_x, which
/// also gives the typed text the reference's style; here it takes the text's formatting).
#[test]
fn text_typed_over_a_note_reference_deletes_the_note() {
    let (mut doc, id) = with_note("footnote", |xml| xml);
    replace(&mut doc, &id, 1, 2, "X").unwrap();
    assert_eq!(doc.texts()[0], "AXB");
    let saved = word_form(&body_paragraphs(&doc.saved().0)[0]);
    assert!(saved.starts_with(&format!("{A}<w:ins><w:r>")) && saved.contains("<w:t>X</w:t></w:r></w:ins><w:del><w:r>") && saved.contains("<w:footnoteReference "), "{saved}");
    assert!(notes(&doc, "footnote")[0].contains("note one</w:delText>"));
}
