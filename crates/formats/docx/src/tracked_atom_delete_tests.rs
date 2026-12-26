//! Deleting a picture, a field or a link while Track Changes is on (record 414). Word's results are from
//! `tests/word-oracle/tracked_object_delete.py`.

use designllm_contracts::{Operation, TextRange};

use designllm_package::Package;

use crate::paragraph_split_tests::{body_paragraphs, docx, picture, Doc};

const FLD_SIMPLE: &str = r#"<w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple>"#;
const LINK: &str = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#;

/// Word's own field with result `result`.
fn field(result: &str) -> String {
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> QUOTE "{result}" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>{result}</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
    )
}

/// What Word writes when it deletes a `PAGE` field whole with Track Changes on (`tracked_object_delete.py` field_sel, Word 16).
const WORD_DELETED_FIELD: &str = r#"<w:del w:id="0" w:author="user" w:date="2026-12-20T12:02:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:delInstrText xml:space="preserve"> PAGE  </w:delInstrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:delText>1</w:delText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:del>"#;
/// What Word writes when it deletes a link whole (`tracked_object_delete.py` link_sel): a deleted `HYPERLINK` field.
const WORD_DELETED_LINK: &str = r#"<w:del w:id="0" w:author="user" w:date="2026-12-20T12:02:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:delInstrText xml:space="preserve"> HYPERLINK "http://example.com/" </w:delInstrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:delText>LM</w:delText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:del>"#;

/// `A` + `object` + `B`, with Track Changes on.
fn open(object: &str) -> (Doc, String) {
    let doc = Doc::open(&format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{object}<w:r><w:t>B</w:t></w:r></w:p>"#), true);
    let id = doc.paragraphs()[0].id.clone();
    (doc, id)
}

fn replace(doc: &mut Doc, id: &str, start: u32, end: u32, text: &str) -> Result<(), String> {
    doc.apply(vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: text.into() }])
}

fn records(doc: &Doc) -> crate::model::Records {
    crate::model::records_from_mappings(&doc.artifact().native.as_ref().expect("a native source").mappings).expect("records")
}

fn paragraph(doc: &Doc) -> String {
    body_paragraphs(&doc.saved().0)[0].clone()
}

/// The form a tracked deletion of a whole field or link is written in (414b) is Word's: the field, its code as
/// `w:delInstrText` and its result as `w:delText`, in one `w:del`. The model reads that deletion as one marker before `B`: the
/// text is `AB` and the paragraph has no field. Text typed after `B` is saved (the save check passes) and the `w:del` stays as
/// it is; Reject All gives the field back with its code and result, Accept All leaves `AB` and no field.
#[test]
fn a_field_that_word_deleted_whole_reads_back_as_one_marker() {
    for (deleted, rejected) in [(WORD_DELETED_FIELD, "A1B"), (WORD_DELETED_LINK, "ALMB")] {
        let (mut doc, id) = open(deleted);
        assert_eq!(doc.texts(), ["AB"]);
        assert!(crate::field_keys::field_results(&doc.paragraphs()[0], &records(&doc)).is_empty());
        replace(&mut doc, &id, 2, 2, "X").expect("X after B");
        assert_eq!(doc.texts(), ["ABX"]);
        let saved = paragraph(&doc);
        assert!(saved.contains(deleted) && saved.find(deleted) < saved.find(">B<") && saved.contains("<w:ins "), "{saved}");
        doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
        assert_eq!(doc.texts(), [rejected]);
        let restored = paragraph(&doc);
        assert!(restored.contains("<w:instrText") && restored.contains(r#"w:fldCharType="end""#) && !restored.contains("<w:del"), "{restored}");
        let (mut accepted, _) = open(deleted);
        accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
        assert_eq!(accepted.texts(), ["AB"]);
        assert!(!paragraph(&accepted).contains("fldChar"));
    }
}

/// Word: `<w:del><w:r><w:drawing/></w:r></w:del>` between `A` and `B`; Reject All gives the paragraph back as it was, Accept
/// All leaves `AB` and no picture.
#[test]
fn a_tracked_delete_of_a_picture_writes_its_run_inside_a_deletion() {
    let (mut doc, id) = open(&picture(1));
    let original = paragraph(&doc);
    replace(&mut doc, &id, 1, 2, "").expect("the picture is deleted");
    assert_eq!(doc.texts(), ["AB"]);
    let deleted = paragraph(&doc);
    let (del, drawing, end) = (deleted.find("<w:del "), deleted.find("<w:drawing>"), deleted.find("</w:del>"));
    assert!(del.is_some() && del < drawing && drawing < end && deleted.matches("<w:del ").count() == 1, "{deleted}");
    assert!(deleted.contains(&picture(1)), "the picture's run as it was: {deleted}");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["A\u{FFFC}B"]);
    let plain = |xml: String| xml.replace(r#" xml:space="preserve""#, "");
    assert_eq!(plain(paragraph(&doc)), plain(original));
    let (mut accepted, id) = open(&picture(1));
    replace(&mut accepted, &id, 1, 2, "").expect("the picture is deleted");
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["AB"]);
    assert!(!paragraph(&accepted).contains("<w:drawing>"));
}

/// Text typed over a picture with Track Changes on: the insertion goes before the deletion, as Word writes `w:ins` then
/// `w:del`.
#[test]
fn a_tracked_replace_of_a_picture_writes_the_insertion_first() {
    let (mut doc, id) = open(&picture(1));
    replace(&mut doc, &id, 1, 2, "X").expect("replaced");
    let saved = paragraph(&doc);
    assert!(saved.find("<w:ins ") < saved.find("<w:del ") && saved.find(">X<").is_some(), "{saved}");
    assert_eq!(doc.texts(), ["AXB"]);
}

/// A saved paragraph's content as `tests/word-oracle/paragraph_range_objects.py` `body_of` prints Word's: a change without its
/// `w:id`, `w:author` and `w:date`, no `xml:space`, no end tag.
pub(crate) fn word_form(xml: &str) -> String {
    let mut out = xml.trim_end_matches("</w:p>").replace(r#" xml:space="preserve""#, "");
    for tag in ["<w:del ", "<w:ins "] {
        while let Some(at) = out.find(tag) {
            let end = at + out[at..].find('>').expect("a start tag");
            out.replace_range(at..end, tag.trim_end());
        }
    }
    out
}

/// `A` + `object` + `B` with Track Changes on and the external link relationship `rIdL` to `target`.
fn open_linked(object: &str, target: &str) -> (Doc, String) {
    let doc = open_body_linked(&format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{object}<w:r><w:t>B</w:t></w:r></w:p>"#), target);
    let id = doc.paragraphs()[0].id.clone();
    (doc, id)
}

/// The body `body` with Track Changes on and the external link relationship `rIdL` to `target`.
pub(crate) fn open_body_linked(body: &str, target: &str) -> Doc {
    let mut package = Package::open(&docx(body, true)).expect("a package");
    let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").expect("rels").to_vec()).expect("UTF-8");
    let rel = format!(r#"<Relationship Id="rIdL" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="{target}" TargetMode="External"/>"#);
    package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{rel}</Relationships>")).into_bytes()).expect("rels set");
    Doc::from_bytes(&package.encode().expect("encoded"))
}

const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
const A: &str = "<w:r><w:t>A</w:t></w:r>";
const B: &str = "<w:r><w:t>B</w:t></w:r>";

/// `A`, then a `w:del` of `inside`, then `B`: Word's paragraph after it deleted the object between them.
fn deleted(inside: &str) -> String {
    format!("{A}<w:del>{inside}</w:del>{B}")
}

/// A Word field deleted whole with Track Changes on (Backspace twice after it, or Delete with it selected) is written as Word
/// writes it (414b, `tracked_object_delete.py` field): its begin, its code as `w:delInstrText`, its separator, its result as
/// `w:delText` and its end, all in one `w:del`. The input is the `PAGE` field Word wrote; the output is Word's deleted field,
/// byte for byte but the change's attributes. Reject All gives the field back as it was, Accept All leaves `AB` and no field.
/// A range of the field and the text around it goes in the same `w:del`.
#[test]
fn a_tracked_delete_of_a_whole_field_writes_it_inside_one_deletion() {
    let page = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE  </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let (mut doc, id) = open(page);
    let original = paragraph(&doc);
    replace(&mut doc, &id, 1, 2, "").expect("the field is deleted");
    assert_eq!(doc.texts(), ["AB"]);
    assert_eq!(word_form(&paragraph(&doc)), format!("{A}{}{B}", word_form(WORD_DELETED_FIELD)));
    assert!(crate::field_keys::field_results(&doc.paragraphs()[0], &records(&doc)).is_empty(), "no field for the keys");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["A1B"]);
    assert_eq!(word_form(&paragraph(&doc)), word_form(&original));
    let (mut accepted, id) = open(page);
    replace(&mut accepted, &id, 1, 2, "").expect("the field is deleted");
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["AB"]);
    assert!(!paragraph(&accepted).contains("fldChar"));
    let (mut around, id) = open(&field("LMN"));
    replace(&mut around, &id, 0, 5, "").expect("A, the field and B");
    let quote = r#"<w:r><w:delInstrText> QUOTE "LMN" </w:delInstrText></w:r>"#;
    let inside = format!("<w:r><w:delText>A</w:delText></w:r>{BEGIN}{quote}{SEPARATE}<w:r><w:delText>LMN</w:delText></w:r>{END}<w:r><w:delText>B</w:delText></w:r>");
    assert_eq!(word_form(&paragraph(&around)), format!("<w:del>{inside}</w:del>"));
}

/// A simple field deleted with Track Changes on is written as Word writes it (414b, `tracked_object_delete.py` fldsimple,
/// `tracked_field_forms.py` fldsimplebold, fldsimplelock): a Word field in one `w:del`, whose begin keeps `w:fldLock`, whose
/// result is the field's runs and whose end takes the last run's properties. Reject All gives a Word field (as Word's), Accept
/// All leaves `AB`.
#[test]
fn a_tracked_delete_of_a_simple_field_writes_a_deleted_word_field() {
    let cases = [
        (FLD_SIMPLE, format!(r#"{BEGIN}<w:r><w:delInstrText> PAGE </w:delInstrText></w:r>{SEPARATE}<w:r><w:delText>1</w:delText></w:r>{END}"#)),
        (
            r#"<w:fldSimple w:instr=" PAGE "><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:fldSimple>"#,
            format!(r#"{BEGIN}<w:r><w:delInstrText> PAGE </w:delInstrText></w:r>{SEPARATE}<w:r><w:rPr><w:b/></w:rPr><w:delText>1</w:delText></w:r><w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="end"/></w:r>"#),
        ),
        (
            r#"<w:fldSimple w:instr=" PAGE " w:fldLock="true"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#,
            format!(r#"<w:r><w:fldChar w:fldCharType="begin" w:fldLock="1"/></w:r><w:r><w:delInstrText> PAGE </w:delInstrText></w:r>{SEPARATE}<w:r><w:delText>1</w:delText></w:r>{END}"#),
        ),
        (
            r#"<w:fldSimple w:instr=" PAGE " w:dirty="true"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#,
            format!(r#"{BEGIN}<w:r><w:delInstrText> PAGE </w:delInstrText></w:r>{SEPARATE}<w:r><w:delText>1</w:delText></w:r>{END}"#),
        ),
    ];
    for (simple, inside) in cases {
        let (mut doc, id) = open(simple);
        replace(&mut doc, &id, 1, 2, "").expect("the simple field is deleted");
        assert_eq!(doc.texts(), ["AB"]);
        assert_eq!(word_form(&paragraph(&doc)), deleted(&inside), "{simple}");
        doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
        assert_eq!(doc.texts(), ["A1B"]);
        let rejected = paragraph(&doc);
        assert!(rejected.contains("PAGE </w:instrText>") && !rejected.contains("<w:del") && !rejected.contains("fldSimple"), "{rejected}");
        let (mut accepted, id) = open(simple);
        replace(&mut accepted, &id, 1, 2, "").expect("the simple field is deleted");
        accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
        assert_eq!(accepted.texts(), ["AB"]);
        assert!(!paragraph(&accepted).contains("fld"));
    }
}

/// A link deleted whole with Track Changes on is written as Word writes it (414b, `tracked_field_forms.py`): a `HYPERLINK`
/// field in one `w:del`, its code from the link (target, `\l` anchor, `\t` frame, `\o` tooltip with `\"` and `\\`, `\h` without
/// `w:history`), its result the link's runs, its end with the last run's properties. Reject All gives the text back as a
/// `HYPERLINK` field (Word's Backspace leaves that form too); Accept All leaves `AB`, no field and no link.
#[test]
fn a_tracked_delete_of_a_whole_link_writes_a_deleted_hyperlink_field() {
    let code = |code: &str| format!("{BEGIN}<w:r><w:delInstrText>{code}</w:delInstrText></w:r>{SEPARATE}");
    let cases = [
        (LINK, "", format!(r#"{}<w:r><w:delText>LM</w:delText></w:r>{END}"#, code(r#" HYPERLINK \l "mark" \h "#))),
        (
            r#"<w:hyperlink r:id="rIdL" w:anchor="mark" w:tooltip="tip &quot;q&quot; \ x" w:tgtFrame="_blank" w:history="1"><w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>M</w:t></w:r></w:hyperlink>"#,
            "http://example.com/a?b=1&amp;c=2",
            format!(
                r#"{}<w:r><w:delText>L</w:delText></w:r><w:r><w:rPr><w:b/></w:rPr><w:delText>M</w:delText></w:r><w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="end"/></w:r>"#,
                code(r#" HYPERLINK "http://example.com/a?b=1&amp;c=2" \l "mark" \t "_blank" \o "tip \"q\" \\ x" "#)
            ),
        ),
        (r#"<w:hyperlink r:id="rIdL"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#, r"file:///C:\dir\x.docx", format!(r#"{}<w:r><w:delText>LM</w:delText></w:r>{END}"#, code(r#" HYPERLINK "file:///C:\\dir\\x.docx" \h "#))),
        (
            r#"<w:hyperlink r:id="rIdL" w:tooltip="tip" w:tgtFrame="_blank"><w:r><w:t>LM</w:t></w:r></w:hyperlink>"#,
            "http://example.com/",
            format!(r#"{}<w:r><w:delText>LM</w:delText></w:r>{END}"#, code(r#" HYPERLINK "http://example.com/" \t "_blank" \o "tip" \h "#)),
        ),
    ];
    for (link, target, inside) in cases {
        let open_case = || if target.is_empty() { open(link) } else { open_linked(link, target) };
        let (mut doc, id) = open_case();
        replace(&mut doc, &id, 1, 3, "").expect("the link is deleted");
        assert_eq!(doc.texts(), ["AB"]);
        assert_eq!(word_form(&paragraph(&doc)), deleted(&inside), "{link}");
        doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
        assert_eq!(doc.texts(), ["ALMB"]);
        let rejected = paragraph(&doc);
        assert!(rejected.contains(" HYPERLINK ") && rejected.contains("</w:instrText>") && !rejected.contains("<w:del"), "{rejected}");
        let (mut accepted, id) = open_case();
        replace(&mut accepted, &id, 1, 3, "").expect("the link is deleted");
        accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
        assert_eq!(accepted.texts(), ["AB"]);
        let left = paragraph(&accepted);
        assert!(!left.contains("fldChar") && !left.contains("hyperlink"), "{left}");
    }
}

/// What a tracked deletion of a whole field or link does not do yet stays refused and changes nothing: a range that only
/// crosses a field's begin or end (Word's result not measured), and taking the rest of a field or link that holds an earlier
/// deletion (it would not be one `w:del`). A deletion inside a result, which leaves the field, goes on. (Typing over a whole
/// field or link is done: `tracked_note_delete_tests.rs`.)
#[test]
fn a_tracked_delete_that_cuts_a_field_is_refused() {
    let refused = |object: &str, steps: &[(u32, u32, &str)]| {
        let (mut doc, id) = open(object);
        let (last, done) = steps.split_last().expect("a step");
        for (start, end, text) in done {
            replace(&mut doc, &id, *start, *end, text).expect("the first step");
        }
        let before = paragraph(&doc);
        assert!(replace(&mut doc, &id, last.0, last.1, last.2).is_err(), "{object} {steps:?}");
        assert_eq!(paragraph(&doc), before, "{object} {steps:?}");
    };
    refused(&field("LMN"), &[(0, 2, "")]);
    refused(&field("LMN"), &[(3, 5, "")]);
    refused(&field("LMN"), &[(0, 2, "X")]);
    refused(&field("LMN"), &[(2, 3, ""), (1, 3, "")]);
    refused(LINK, &[(1, 2, ""), (1, 2, "")]);
    let (mut doc, id) = open(&field("LMN"));
    replace(&mut doc, &id, 2, 3, "").expect("M inside the result");
    assert_eq!(doc.texts(), ["ALNB"]);
}

/// Part of a link's text deleted, or text typed inside a link, with Track Changes on (record 418): the change is written inside
/// the `w:hyperlink` and the file reads back the same, so the save check passes (before, the link with a `w:del` or `w:ins` in
/// it read back as one protected atom: `docx.verify_mismatch`, blocking). Word (`tracked_object_delete.py` linkpart) shows
/// `ALNB` with one deletion; Reject All gives the link its text back, Accept All leaves the link with the rest.
#[test]
fn a_tracked_edit_of_part_of_a_link_reads_back_the_same() {
    let (mut doc, id) = open(LINK);
    replace(&mut doc, &id, 1, 2, "").expect("L inside the link");
    assert_eq!(doc.texts(), ["AMB"]);
    let saved = paragraph(&doc);
    assert!(saved.starts_with(r#"<w:r><w:t xml:space="preserve">A</w:t></w:r><w:hyperlink w:anchor="mark"><w:del "#), "{saved}");
    assert!(saved.contains(">L</w:delText></w:r></w:del><w:r>") && saved.contains(">M</w:t></w:r></w:hyperlink>"), "{saved}");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["ALMB"]);
    let rejected = paragraph(&doc);
    assert!(rejected.contains(r#"<w:hyperlink w:anchor="mark">"#) && !rejected.contains("<w:del ") && rejected.contains(">M<") && rejected.find(">M<") < rejected.find("</w:hyperlink>"), "{rejected}");
    let (mut accepted, id) = open(LINK);
    replace(&mut accepted, &id, 1, 2, "").expect("L inside the link");
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["AMB"]);
    let (mut inside, id) = open(LINK);
    replace(&mut inside, &id, 2, 2, "X").expect("X inside the link");
    let saved = paragraph(&inside);
    assert!(saved.contains("<w:ins ") && saved.find("<w:ins ") < saved.find("</w:hyperlink>") && saved.contains(r#"<w:hyperlink w:anchor="mark">"#), "{saved}");
    assert_eq!(inside.texts(), ["ALXMB"]);
}

/// A deletion the file already has, later in the paragraph, is kept as it is when a field, a simple field, a link or a picture
/// before it is deleted as a tracked change, and the save check passes (before, the new `w:del` moved the file's one to the
/// second occurrence and the save was blocked with `docx.protected_subtree_changed`).
#[test]
fn a_tracked_object_delete_before_a_deletion_of_the_file_saves() {
    let later = r#"<w:del w:id="7" w:author="Other" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Z</w:delText></w:r></w:del>"#;
    for (object, shown) in [(FLD_SIMPLE.to_string(), 1), (field("LMN"), 3), (LINK.to_string(), 2), (picture(1), 1)] {
        let (mut doc, id) = open(&format!("{object}<w:r><w:t>Q</w:t></w:r>{later}<w:r><w:t>C</w:t></w:r>"));
        replace(&mut doc, &id, 1, 1 + shown, "").expect("the object is deleted");
        assert_eq!(doc.texts(), ["AQCB"], "{object}");
        let saved = paragraph(&doc);
        assert!(saved.contains(later) && saved.matches("<w:del ").count() == 2, "{saved}");
    }
}

/// Another author's insertion inside a link, `LMN` in bold (424).
const OTHER_INSERTED_LINK: &str = r#"<w:hyperlink w:anchor="mark"><w:ins w:id="5" w:author="Other" w:date="2026-01-01T00:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:t>LMN</w:t></w:r></w:ins></w:hyperlink>"#;
/// Another author's deletion of `D` inside a link of `L` and `M` in italics (424).
const OTHER_DELETION: &str = r#"<w:del w:id="6" w:author="Other" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>D</w:delText></w:r></w:del>"#;

#[test]
fn tracked_text_edits_keep_another_authors_deletion_separate() {
    for (body, edits, typed, original) in [
        (format!("{A}{OTHER_DELETION}"), 1, "", "AD"),
        (format!("{OTHER_DELETION}{A}"), 1, "X", "DA"),
        (format!("{A}{OTHER_DELETION}{B}"), 2, "", "ADB"),
    ] {
        let mut doc = Doc::open(&format!("<w:p>{body}</w:p>"), true);
        let id = doc.paragraphs()[0].id.clone();
        for _ in 0..edits {
            replace(&mut doc, &id, 0, 1, typed).unwrap();
        }
        let saved = paragraph(&doc);
        assert!(saved.contains(OTHER_DELETION), "{saved}");
        assert_eq!(saved.matches("<w:del ").count(), edits + 1, "{saved}");
        for accept in [false, true] {
            let mut resolved = Doc::from_bytes(&doc.save_bytes());
            resolved.apply(vec![Operation::ResolveAllRevisions { accept }]).unwrap();
            assert_eq!(resolved.texts(), [if accept { typed } else { original }]);
        }
    }
}

fn other_deleted_link() -> String {
    format!(r#"<w:hyperlink w:anchor="mark"><w:r><w:rPr><w:i/></w:rPr><w:t>L</w:t></w:r>{OTHER_DELETION}<w:r><w:rPr><w:i/></w:rPr><w:t>M</w:t></w:r></w:hyperlink>"#)
}

/// A link that holds another author's insertion is edited as that insertion is in the paragraph (424; before, the link was one
/// protected atom and every edit in it was refused). With Track Changes on, a deletion of `M` is this engine's `w:del` inside the
/// other author's `w:ins` (R5), and text typed inside it splits that insertion around this engine's `w:ins`; all of it stays in
/// the one `w:hyperlink`. Without Track Changes the text typed is plain, inside the link. Reject All takes the other author's
/// text out, Accept All keeps the link with what is left. A deletion of the whole link is still refused.
#[test]
fn a_link_with_another_authors_insertion_is_edited_inside_it() {
    let other = r#"<w:ins w:id="5" w:author="Other" w:date="2026-01-01T00:00:00Z">"#;
    let (mut doc, id) = open(OTHER_INSERTED_LINK);
    assert_eq!(doc.texts(), ["ALMNB"]);
    replace(&mut doc, &id, 2, 3, "").expect("M inside the other author's insertion");
    assert_eq!(doc.texts(), ["ALNB"]);
    let saved = paragraph(&doc);
    let own_del = format!(r#"<w:del w:id="#);
    assert!(saved.contains(&format!(r#"<w:hyperlink w:anchor="mark">{other}<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">L</w:t></w:r>{own_del}"#)), "{saved}");
    assert!(saved.contains(r#"w:author="DesignLLMTool""#) && saved.contains(">M</w:delText></w:r></w:del><w:r>") && saved.contains(">N</w:t></w:r></w:ins></w:hyperlink>"), "{saved}");
    assert_eq!((saved.matches("<w:hyperlink ").count(), saved.matches("<w:ins ").count()), (1, 1), "{saved}");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["AB"]);
    let (mut accepted, id) = open(OTHER_INSERTED_LINK);
    replace(&mut accepted, &id, 2, 3, "").expect("M");
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["ALNB"]);
    let kept = paragraph(&accepted);
    assert!(kept.contains(r#"<w:hyperlink w:anchor="mark">"#) && kept.find(">N<") < kept.find("</w:hyperlink>"), "{kept}");

    let (mut typed, id) = open(OTHER_INSERTED_LINK);
    replace(&mut typed, &id, 2, 2, "X").expect("X inside the other author's insertion");
    assert_eq!(typed.texts(), ["ALXMNB"]);
    let saved = paragraph(&typed);
    assert_eq!((saved.matches("<w:hyperlink ").count(), saved.matches(r#"w:author="Other""#).count(), saved.matches("<w:ins ").count()), (1, 2, 3), "{saved}");
    assert!(saved.contains(other) && saved.find(">L<") < saved.find(">X<") && saved.find(">X<") < saved.find(">MN<") && saved.find(">MN<") < saved.find("</w:hyperlink>"), "{saved}");
    assert!(saved.contains(r#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">X</w:t>"#), "X takes the link run's formatting: {saved}");

    let mut plain = Doc::open(&format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{OTHER_INSERTED_LINK}<w:r><w:t>B</w:t></w:r></w:p>"#), false);
    let id = plain.paragraphs()[0].id.clone();
    replace(&mut plain, &id, 2, 2, "X").expect("X without Track Changes");
    assert_eq!(plain.texts(), ["ALXMNB"]);
    let saved = paragraph(&plain);
    let x = saved.find(">X<").expect("X");
    assert_eq!(saved.matches("<w:hyperlink ").count(), 1, "{saved}");
    assert!(saved[..x].rfind("</w:ins>") > saved[..x].rfind("<w:ins ") && x < saved.find("</w:hyperlink>").unwrap_or(0), "X is plain, inside the link: {saved}");

    let (mut whole, id) = open(OTHER_INSERTED_LINK);
    assert!(replace(&mut whole, &id, 1, 4, "").is_err());
    assert_eq!(whole.texts(), ["ALMNB"]);
}

/// Another author's deletion inside a link is kept as it is (424; before, the link was one protected atom). Text typed beside it
/// with Track Changes on is this engine's `w:ins` inside the link, in the formatting of the link's run before it; a deletion of
/// `M` is this engine's `w:del` inside the link; the other author's `w:del` is written unchanged. Reject All gives `D` back, Accept
/// All leaves the link without it. A deletion of the whole link is refused.
#[test]
fn a_link_with_another_authors_deletion_keeps_it_as_it_is() {
    let link = other_deleted_link();
    let (mut doc, id) = open(&link);
    assert_eq!(doc.texts(), ["ALMB"]);
    replace(&mut doc, &id, 2, 2, "X").expect("X after the other author's deletion");
    assert_eq!(doc.texts(), ["ALXMB"]);
    let saved = paragraph(&doc);
    assert!(saved.contains(OTHER_DELETION) && saved.matches("<w:hyperlink ").count() == 1, "{saved}");
    assert!(saved.contains(r#"<w:rPr><w:i/></w:rPr><w:t xml:space="preserve">X</w:t>"#) && saved.find(">X<") < saved.find("</w:hyperlink>"), "{saved}");
    doc.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(doc.texts(), ["ALDMB"]);
    let (mut accepted, id) = open(&link);
    replace(&mut accepted, &id, 2, 2, "X").expect("X");
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["ALXMB"]);

    let (mut deleted, id) = open(&link);
    replace(&mut deleted, &id, 2, 3, "").expect("M");
    assert_eq!(deleted.texts(), ["ALB"]);
    let saved = paragraph(&deleted);
    assert!(saved.contains(OTHER_DELETION) && saved.contains(">M</w:delText>") && saved.find(">M</w:delText>") < saved.find("</w:hyperlink>"), "{saved}");
    assert_eq!(saved.matches("<w:del ").count(), 2, "{saved}");

    let mut plain = Doc::open(&format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{link}<w:r><w:t>B</w:t></w:r></w:p>"#), false);
    let id = plain.paragraphs()[0].id.clone();
    replace(&mut plain, &id, 1, 2, "").expect("L without Track Changes");
    assert_eq!(plain.texts(), ["AMB"]);
    assert!(paragraph(&plain).contains(OTHER_DELETION));

    let (mut whole, id) = open(&link);
    assert!(replace(&mut whole, &id, 1, 3, "").is_err());
    assert_eq!(whole.texts(), ["ALMB"]);
}
