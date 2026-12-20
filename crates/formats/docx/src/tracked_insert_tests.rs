//! Footnotes, endnotes, bookmarks, captions and text boxes inserted while Track Changes is on (record 425). Word's markup is
//! from `tests/word-oracle/tracked_insert_cases.py` (Word 16).

use designllm_contracts::Operation;

use crate::paragraph_split_tests::{body_paragraphs, Doc};

/// The part `name` of the package `bytes`.
fn part(bytes: &[u8], name: &str) -> String {
    let package = designllm_package::Package::open(bytes).expect("a package");
    String::from_utf8(package.part(name).unwrap_or_else(|_| panic!("{name}")).to_vec()).expect("UTF-8")
}

/// The `w:id`s of the `w:ins` elements of `xml`.
fn insertion_ids(xml: &str) -> Vec<String> {
    xml.match_indices("<w:ins w:id=\"").map(|(at, tag)| xml[at + tag.len()..].split('"').next().unwrap_or_default().to_string()).collect()
}

/// A footnote and an endnote inserted while Track Changes is on: Word writes the reference run inside a `w:ins` and the note's
/// mark and text inside one `w:ins` of the note, its paragraph mark as it is (`tracked_insert_cases.py` foot, end; before, the
/// insertion was refused). The `w:id`s are unique in the document. The file reads back with the reference showing its number;
/// Reject All takes the reference out, Accept All keeps it and leaves no change.
#[test]
fn a_note_inserted_with_track_changes_on_is_an_insertion() {
    for (kind, style, mark) in [("footnote", "FootnoteReference", "1"), ("endnote", "EndnoteReference", "i")] {
        let mut doc = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p>", true);
        let (paragraph_id, text) = (doc.paragraphs()[0].id.clone(), "Note.".to_string());
        let insert = if kind == "footnote" { Operation::InsertFootnote { paragraph_id, offset: 1, text } } else { Operation::InsertEndnote { paragraph_id, offset: 1, text } };
        doc.apply(vec![insert]).expect("a note while tracking");
        assert_eq!(doc.texts(), [format!("A{mark}B")]);
        let bytes = doc.save_bytes();
        let (xml, read_back) = doc.saved();
        assert_eq!(read_back, [format!("A{mark}B")]);
        let body = body_paragraphs(&xml)[0].clone();
        let reference = format!(r#"<w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:{kind}Reference w:id="1"/></w:r></w:ins>"#);
        assert!(body.contains(r#"w:author="DesignLLMTool""#) && body.contains(&reference), "{body}");
        let notes = part(&bytes, &format!("word/{kind}s.xml"));
        let note = &notes[notes.find(&format!(r#"<w:{kind} w:id="1">"#)).expect("the note")..];
        let open = format!(r#"<w:rStyle w:val="{style}"/></w:rPr><w:{kind}Ref/></w:r><w:r><w:t xml:space="preserve"> </w:t><w:t xml:space="preserve">Note.</w:t></w:r></w:ins></w:p></w:{kind}>"#);
        assert!(note.contains(r#"</w:pPr><w:ins w:id=""#) && note.contains(&open), "{note}");
        let ids: Vec<String> = insertion_ids(&body).into_iter().chain(insertion_ids(note)).collect();
        assert!(ids.len() == 2 && ids[0] != ids[1], "{ids:?}");
        let reopened = Doc::from_bytes(&bytes);
        assert_eq!(reopened.texts(), [format!("A{mark}B")]);
        assert!(reopened.paragraphs()[0].runs.iter().any(|run| run.protected && run.text == mark), "the reference shows its number");

        let mut rejected = Doc::from_bytes(&bytes);
        rejected.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
        assert_eq!(rejected.texts(), ["AB"], "{kind}");
        let mut accepted = Doc::from_bytes(&bytes);
        accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
        assert_eq!(accepted.texts(), [format!("A{mark}B")], "{kind}");
        let kept = accepted.save_bytes();
        assert!(!part(&kept, "word/document.xml").contains("<w:ins ") && !part(&kept, &format!("word/{kind}s.xml")).contains("<w:ins "), "{kind}");
    }
}

/// A note whose reference Reject All or Accept All removes goes with it, as Word removes it (before, the command was refused):
/// Reject All of a tracked insertion of a reference (this engine's, above) and Accept All of a tracked deletion of one (Word's
/// markup, `tracked_insert_cases.py` footdel; Word's Accept All leaves no note, `tracked_resolve_saved.py`). The other way round
/// keeps the note.
#[test]
fn resolving_a_tracked_note_reference_away_takes_its_note() {
    let note = r#"<w:footnote w:id="1">"#;
    let mut doc = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p>", true);
    let paragraph_id = doc.paragraphs()[0].id.clone();
    doc.apply(vec![Operation::InsertFootnote { paragraph_id, offset: 1, text: "Note.".into() }]).expect("a note while tracking");
    let inserted = doc.save_bytes();
    let mut rejected = Doc::from_bytes(&inserted);
    rejected.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert!(!part(&rejected.save_bytes(), "word/footnotes.xml").contains(note), "the note goes with its reference");

    // Word's tracked deletion of the reference of a note.
    let mut plain = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p>", false);
    let paragraph_id = plain.paragraphs()[0].id.clone();
    plain.apply(vec![Operation::InsertFootnote { paragraph_id, offset: 1, text: "Note.".into() }]).expect("a note");
    let bytes = plain.save_bytes();
    let mut package = designllm_package::Package::open(&bytes).expect("a package");
    let reference = r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let body = part(&bytes, "word/document.xml");
    assert!(body.contains(reference), "{body}");
    let deleted = body.replace(reference, &format!(r#"<w:del w:id="90" w:author="Other" w:date="2026-01-01T00:00:00Z">{reference}</w:del>"#));
    package.set_part("word/document.xml", deleted.into_bytes()).expect("the body");
    let deleted = package.encode().expect("bytes");
    for (accept, kept) in [(true, false), (false, true)] {
        let mut doc = Doc::from_bytes(&deleted);
        doc.apply(vec![Operation::ResolveAllRevisions { accept }]).expect("resolved");
        assert_eq!(part(&doc.save_bytes(), "word/footnotes.xml").contains(note), kept, "accept {accept}");
        assert_eq!(doc.texts(), [if kept { "A1B" } else { "AB" }], "accept {accept}");
    }
}

/// A bookmark added while Track Changes is on is no change, as Word writes it (`tracked_insert_cases.py` mark); a cross-reference
/// is Word's field whose begin and code runs are one `w:ins`, whose separator run is outside, and whose result and end runs are
/// the next `w:ins`, with the hyperlink box (`REF name \h`) or without it (`REF name`, a field, not `w:fldSimple`)
/// (`tracked_insert_cases.py` xref, xrefplain). Before, both were refused. The file reads back with the field's result; Accept
/// All keeps the field and the bookmark.
#[test]
fn a_bookmark_and_a_cross_reference_inserted_with_track_changes_on() {
    use designllm_contracts::TextRange;
    for hyperlink in [true, false] {
        let mut doc = Doc::open("<w:p><w:r><w:t>Alpha beta.</w:t></w:r></w:p><w:p><w:r><w:t>End.</w:t></w:r></w:p>", true);
        let ids: Vec<String> = doc.paragraphs().iter().map(|p| p.id.clone()).collect();
        doc.apply(vec![Operation::InsertBookmark { range: TextRange { paragraph_id: ids[0].clone(), start: 6, end: 10 }, name: "Target".into() }]).expect("a bookmark");
        let body = part(&doc.save_bytes(), "word/document.xml");
        assert!(body.contains(r#"w:name="Target"/><w:r><w:t xml:space="preserve">beta</w:t></w:r><w:bookmarkEnd "#) && !body.contains("<w:ins "), "{body}");
        let ids: Vec<String> = doc.paragraphs().iter().map(|p| p.id.clone()).collect();
        doc.apply(vec![Operation::InsertCrossReference { paragraph_id: ids[1].clone(), offset: 4, bookmark: "Target".into(), hyperlink }]).expect("a cross-reference");
        assert_eq!(doc.texts(), ["Alpha beta.", "End.beta"]);
        let (xml, read_back) = doc.saved();
        assert_eq!(read_back, ["Alpha beta.", "End.beta"]);
        let code = if hyperlink { r#" REF Target \h "# } else { " REF Target " };
        let field = body_paragraphs(&xml)[1].clone();
        let split = format!(r#"<w:instrText xml:space="preserve">{code}</w:instrText></w:r></w:ins><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:ins "#);
        assert!(field.contains(&split) && field.contains(r#">beta</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins>"#), "{field}");
        assert!(!field.contains("fldSimple"), "{field}");
        let ins = insertion_ids(&xml);
        assert!(ins.len() == 2 && ins[0] != ins[1] && !xml.contains(&format!(r#"<w:bookmarkStart w:id="{}""#, ins[0])), "{ins:?} {xml}");
        // Reject All takes the whole field, the separator run outside the insertions too, as Word does (tracked_resolve_saved.py:
        // codes=[] fldChar=0); the bookmark, no change, stays. Accept All keeps the field.
        let mut rejected = Doc::from_bytes(&doc.save_bytes());
        rejected.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
        assert_eq!(rejected.texts(), ["Alpha beta.", "End."]);
        let (gone, read_back) = rejected.saved();
        assert_eq!(read_back, ["Alpha beta.", "End."]);
        assert!(!gone.contains("fldChar") && !gone.contains("instrText") && !gone.contains("<w:ins ") && gone.contains(r#"w:name="Target""#), "{gone}");
        doc.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
        assert_eq!(doc.texts(), ["Alpha beta.", "End.beta"]);
        let kept = part(&doc.save_bytes(), "word/document.xml");
        assert!(kept.contains(r#"w:name="Target""#) && kept.contains(code) && !kept.contains("<w:ins "), "{kept}");
    }
}

/// The body of the caption cases of `tracked_insert_cases.py`: "Alpha beta.", a centred paragraph holding a picture alone, a
/// 2 × 2 table, "End.".
fn caption_body() -> String {
    let cell = |text: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#);
    let row = |a: &str, b: &str| format!("<w:tr>{}{}</w:tr>", cell(a), cell(b));
    format!(
        r#"<w:p><w:r><w:t>Alpha beta.</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/></w:pPr>{}</w:p><w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{}{}</w:tbl><w:p><w:r><w:t>End.</w:t></w:r></w:p>"#,
        crate::paragraph_split_tests::picture(1),
        row("a", "b"),
        row("c", "d")
    )
}

/// The body's blocks of `doc`: a paragraph as its text and style, a table as "[table]", a picture as "[picture]", with the ids.
fn caption_blocks(doc: &Doc) -> Vec<(String, Option<String>, String)> {
    use designllm_contracts::FlowBlock;
    crate::engine::document_of(doc.artifact()).unwrap().sections[0]
        .blocks
        .iter()
        .map(|block| match block {
            FlowBlock::Paragraph(p) => (p.runs.iter().map(|r| r.text.as_str()).collect(), p.style_ref.clone(), p.id.clone()),
            FlowBlock::Table(t) => ("[table]".into(), None, t.id.clone()),
            FlowBlock::Image(n) => ("[picture]".into(), None, n.id.clone()),
            FlowBlock::Opaque { id, .. } => ("[opaque]".into(), None, id.clone()),
        })
        .collect()
}

/// Captions inserted while Track Changes is on, as Word writes them (`tracked_insert_cases.py` cap, captitle, cappicjc, captab,
/// captababove; before, the insertion was refused): the label, the field's begin and code are one `w:ins`, the separator run is
/// outside, the result, the end and the title the next `w:ins`. At a caret the paragraph takes the caption style with a
/// `w:pPrChange`. Below the centred picture the picture's paragraph ends with the inserted mark and takes `w:keepNext` with a
/// `w:pPrChange`; the caption keeps the old mark, centred in the caption style, with a `w:pPrChange` of the centring. Above the
/// table the caption's mark is inserted and it keeps with the table; below it the caption's mark is inserted and the table's last
/// paragraph keeps with it. The captions are numbered again; every `w:id` is its own. Accept All keeps the captions untracked.
#[test]
fn captions_inserted_with_track_changes_on_are_words_tracked_insertions() {
    let caption = |target_id: String, offset: u32, label: &str, title: &str, above: bool, exclude_label: bool| Operation::InsertCaption {
        target_id,
        offset,
        label: label.into(),
        title: title.into(),
        above,
        exclude_label,
        number_format: None,
    };
    let mut doc = Doc::open(&caption_body(), true);
    let id_of = |doc: &Doc, text: &str| caption_blocks(doc).into_iter().find(|(t, _, _)| t == text).map(|(_, _, id)| id).expect(text);
    doc.apply(vec![caption(id_of(&doc, "[picture]"), 0, "그림", ": 설명", false, false)]).expect("below the picture");
    doc.apply(vec![caption(id_of(&doc, "[table]"), 0, "표", "", true, false)]).expect("above the table");
    doc.apply(vec![caption(id_of(&doc, "Alpha beta."), 11, "그림", "", false, false)]).expect("at the caret");
    doc.apply(vec![caption(id_of(&doc, "[table]"), 0, "표", "", false, true)]).expect("below the table");
    let cap = Some("Caption".to_string());
    let shown = |doc: &Doc| -> Vec<(String, Option<String>)> { caption_blocks(doc).into_iter().map(|(text, style, _)| (text, style)).collect() };
    let expected: Vec<(String, Option<String>)> = vec![
        ("Alpha beta.그림 1".into(), cap.clone()),
        ("[picture]".into(), None),
        ("그림 2: 설명".into(), cap.clone()),
        ("표 1".into(), cap.clone()),
        ("[table]".into(), None),
        ("2".into(), cap.clone()),
        ("End.".into(), None),
    ];
    assert_eq!(shown(&doc), expected);
    let (xml, read_back) = doc.saved();
    assert_eq!(read_back, ["Alpha beta.그림 1", "그림 2: 설명", "표 1", "a", "b", "c", "d", "2", "End."]);
    let body = body_paragraphs(&xml);
    let code = |label: &str| format!(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SEQ {label} \* ARABIC </w:instrText></w:r></w:ins><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:ins "#);
    // At the caret: the caption style with the old (empty) properties; the mark is not tracked.
    assert!(body[0].starts_with(r#"<w:pPr><w:pStyle w:val="Caption"/><w:pPrChange "#) && body[0].contains("><w:pPr/></w:pPrChange></w:pPr>"), "{}", body[0]);
    assert!(body[0].contains(r#"<w:t xml:space="preserve">그림 </w:t></w:r>"#) && body[0].contains(&code("그림")), "{}", body[0]);
    // Below the picture: the picture's paragraph ends with the inserted mark; the caption keeps the centring.
    let centred = r#"><w:pPr><w:jc w:val="center"/></w:pPr></w:pPrChange></w:pPr>"#;
    assert!(body[1].starts_with(r#"<w:pPr><w:keepNext/><w:jc w:val="center"/><w:rPr><w:ins "#) && body[1].contains(centred) && body[1].contains("<w:drawing>"), "{}", body[1]);
    assert!(body[2].starts_with(r#"<w:pPr><w:pStyle w:val="Caption"/><w:jc w:val="center"/><w:pPrChange "#) && body[2].contains(centred), "{}", body[2]);
    assert!(body[2].contains(&code("그림")) && body[2].contains(r#"<w:t xml:space="preserve">: 설명</w:t></w:r></w:ins></w:p>"#), "the title in the second insertion: {}", body[2]);
    // Above the table: the caption's mark is inserted and it keeps with the table.
    assert!(body[3].starts_with(r#"<w:pPr><w:pStyle w:val="Caption"/><w:keepNext/><w:rPr><w:ins "#) && body[3].contains("><w:pPr/></w:pPrChange></w:pPr>"), "{}", body[3]);
    // Below the table: the last cell's paragraph keeps with the caption, whose mark is inserted; no label.
    assert!(body[7].starts_with(r#"<w:pPr><w:keepNext/><w:pPrChange "#) && body[7].contains(">d</w:t>"), "{}", body[7]);
    assert!(body[8].starts_with(r#"<w:pPr><w:pStyle w:val="Caption"/><w:rPr><w:ins "#) && !body[8].contains("pPrChange") && !body[8].contains(">표 </w:t>"), "{}", body[8]);
    let mut ids: Vec<&str> = xml.match_indices(" w:id=\"").map(|(at, tag)| xml[at + tag.len()..].split('"').next().unwrap()).collect();
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), count, "every w:id is its own: {xml}");

    let bytes = doc.save_bytes();
    let mut accepted = Doc::from_bytes(&bytes);
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(shown(&accepted), expected);
    let kept = part(&accepted.save_bytes(), "word/document.xml");
    assert!(!kept.contains("<w:ins ") && !kept.contains("pPrChange") && kept.matches(" SEQ ").count() == 4, "{kept}");

    // Reject All gives the body back as it was, as Word does (tracked_resolve_saved.py: 'Alpha beta.', the picture, the table,
    // 'End.'): every field goes whole with its separator, the caption above the table goes before it, and the paragraphs take
    // their old properties.
    let mut rejected = Doc::from_bytes(&bytes);
    rejected.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    let original: Vec<(String, Option<String>)> =
        ["Alpha beta.", "[picture]", "[table]", "End."].into_iter().map(|text| (text.to_string(), None)).collect();
    assert_eq!(shown(&rejected), original);
    let (gone, read_back) = rejected.saved();
    assert_eq!(read_back, ["Alpha beta.", "a", "b", "c", "d", "End."]);
    assert!(!gone.contains("fldChar") && !gone.contains("<w:ins ") && !gone.contains("pPrChange") && !gone.contains("keepNext") && !gone.contains("Caption"), "{gone}");
    assert!(body_paragraphs(&gone)[1].starts_with(r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#), "{gone}");
}

/// A caption at a caret inside text typed with Track Changes on stands between the two pieces of that insertion, never inside
/// it (a `w:ins` holds no `w:ins`); Accept All leaves the text and the caption.
#[test]
fn a_tracked_caption_inside_tracked_typing_splits_the_typing() {
    use designllm_contracts::TextRange;
    let mut doc = Doc::open("<w:p><w:r><w:t>AB</w:t></w:r></w:p>", true);
    let id = doc.paragraphs()[0].id.clone();
    doc.apply(vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start: 1, end: 1 }, text: "XY".into() }]).expect("typed");
    doc.apply(vec![Operation::InsertCaption { target_id: id, offset: 2, label: "그림".into(), title: String::new(), above: false, exclude_label: false, number_format: None }]).expect("a caption");
    assert_eq!(doc.texts(), ["AX그림 1YB"]);
    let (xml, read_back) = doc.saved();
    assert_eq!(read_back, ["AX그림 1YB"]);
    let body = &body_paragraphs(&xml)[0];
    for piece in body.split("<w:ins ").skip(1) {
        assert!(piece.contains("</w:ins>") && !piece[..piece.find("</w:ins>").unwrap()].contains("<w:ins "), "{body}");
    }
    let mut accepted = Doc::from_bytes(&doc.save_bytes());
    accepted.apply(vec![Operation::ResolveAllRevisions { accept: true }]).expect("accepted");
    assert_eq!(accepted.texts(), ["AX그림 1YB"]);
    let mut rejected = Doc::from_bytes(&doc.save_bytes());
    rejected.apply(vec![Operation::ResolveAllRevisions { accept: false }]).expect("rejected");
    assert_eq!(rejected.texts(), ["AB"]);
    assert_eq!(rejected.saved().1, ["AB"]);
}
