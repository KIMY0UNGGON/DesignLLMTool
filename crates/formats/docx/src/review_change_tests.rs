//! One tracked change at a time (record 493). Word's results are measured in docs/office/word-review-one.jsonl,
//! word-review-model.jsonl and word-review-fix.jsonl; `tests/word-oracle/review_one_product.py` lets Word open the results of
//! every measured case.

use designllm_contracts::{Operation, TextRange, DOCX_REVISIONS_KEY};
use serde_json::{json, Value};

use crate::paragraph_split_tests::Doc;

/// The document's changes as the window and `artifact_inspect` get them.
fn changes(doc: &Doc) -> Vec<Value> {
    doc.artifact().native.as_ref().and_then(|n| n.preserved.get(DOCX_REVISIONS_KEY)).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn by_id(accept: bool, id: &str) -> Vec<Operation> {
    vec![Operation::ResolveRevision { accept, revision_id: Some(id.to_string()), ranges: Vec::new() }]
}

fn selection(doc: &Doc, accept: bool, ranges: &[(usize, u32, u32)]) -> Vec<Operation> {
    selection_in(doc, accept, ranges, false)
}

fn selection_in(doc: &Doc, accept: bool, ranges: &[(usize, u32, u32)], markup: bool) -> Vec<Operation> {
    let paragraphs = doc.paragraphs();
    let ranges = ranges.iter().map(|&(p, start, end)| {
        let id = &paragraphs[p].id;
        TextRange { paragraph_id: if markup { format!("markup:{id}") } else { id.clone() }, start, end }
    }).collect();
    vec![Operation::ResolveRevision { accept, revision_id: None, ranges }]
}

/// Resolves every measured case with the product, for `review_one_product.py check`.
#[test]
#[ignore = "needs the folder that review_one_product.py jobs writes"]
fn resolve_the_measured_changes() {
    let folder = std::path::PathBuf::from(std::env::var("DESIGNLLM_REVIEW_ONE").expect("DESIGNLLM_REVIEW_ONE names the folder"));
    let data: Value = serde_json::from_slice(&std::fs::read(folder.join("jobs.json")).unwrap()).unwrap();
    let open = |case: &str| Doc::from_bytes(&std::fs::read(folder.join("in").join(format!("{case}.docx"))).unwrap());
    let lists: serde_json::Map<String, Value> =
        data["lists"].as_object().unwrap().keys().filter(|case| *case != "T15").map(|case| (case.clone(), json!(changes(&open(case))))).collect();
    let mut errors = serde_json::Map::new();
    let stories = [(2, "footnote"), (3, "endnote"), (5, "text_box"), (7, "header")];
    for job in data["jobs"].as_array().unwrap() {
        let (name, accept) = (job["name"].as_str().unwrap(), job["accept"].as_bool().unwrap());
        let mut doc = open(job["case"].as_str().unwrap());
        let operations = if let Some(ranges) = job.get("ranges") {
            let ranges: Vec<(usize, u32, u32)> = serde_json::from_value(ranges.clone()).unwrap();
            selection_in(&doc, accept, &ranges, job["markup_positions"] == true)
        } else {
            let story = job.get("story").and_then(|s| stories.iter().find(|(number, _)| json!(number) == *s)).map(|(_, story)| *story);
            let list: Vec<Value> = changes(&doc).into_iter().filter(|c| story.is_none_or(|story| c["story"] == story)).collect();
            let index = usize::try_from(job["k"].as_u64().unwrap()).unwrap();
            match list.get(index) {
                Some(change) => by_id(accept, change["id"].as_str().unwrap()),
                None => {
                    errors.insert(name.to_string(), json!(format!("no change {index} in {list:?}")));
                    continue;
                }
            }
        };
        // `apply` panics when the result does not validate: that is an answer too.
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| doc.apply(operations)));
        match answer.unwrap_or_else(|_| Err("the result does not validate".to_string())) {
            Ok(()) => std::fs::write(folder.join("out").join(format!("{name}.docx")), doc.save_bytes()).unwrap(),
            Err(error) => {
                errors.insert(name.to_string(), json!(error));
            }
        }
    }
    std::fs::write(folder.join("results.json"), json!({ "lists": lists, "errors": errors }).to_string()).unwrap();
}

const WHEN: &str = "2026-12-01T00:00:00Z";

fn run(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// `<w:NAME w:id="ID" ...>INNER</w:NAME>`, or an empty mark.
fn change(name: &str, id: u32, author: &str, inner: &str) -> String {
    let head = format!(r#"<w:{name} w:id="{id}" w:author="{author}" w:date="{WHEN}""#);
    if inner.is_empty() { format!("{head}/>") } else { format!("{head}>{inner}</w:{name}>") }
}

fn ins(id: u32, author: &str, text: &str) -> String {
    change("ins", id, author, &run(text))
}

fn del(id: u32, author: &str, text: &str) -> String {
    change("del", id, author, &run(text).replace("w:t", "w:delText"))
}

fn paragraph(ppr: &str, inner: &str) -> String {
    let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
    format!("<w:p>{ppr}{inner}</w:p>")
}

/// `kind author text` of every change.
fn listed(doc: &Doc) -> Vec<String> {
    let field = |c: &Value, name: &str| c[name].as_str().unwrap_or_default().to_string();
    changes(doc).iter().map(|c| format!("{} {} {}", field(c, "kind"), field(c, "author"), field(c, "text"))).collect()
}

fn body(doc: &Doc) -> String {
    doc.saved().0
}

fn grid(widths: &[u32]) -> String {
    let cols: String = widths.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
    format!("<w:tblGrid>{cols}</w:tblGrid>")
}

fn cell(text: &str, properties: &str, width: u32) -> String {
    format!(r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{properties}</w:tcPr><w:p>{text}</w:p></w:tc>"#)
}

fn table(width: u32, widths: &[u32], rows: &str) -> Doc {
    Doc::open(&format!(r#"<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/></w:tblPr>{}{rows}</w:tbl><w:p/>"#, grid(widths)), false)
}

#[test]
fn removing_a_revision_cell_keeps_the_boundary_only_where_another_row_needs_it() {
    // G15/G16 and the unequal columns of word-review-model §8.5.
    for (mark, accept) in [("cellIns", false), ("cellDel", true)] {
        let text = if accept { del(1, "A", "middle") } else { ins(1, "A", "middle") };
        let middle = cell(&text, &change(mark, 2, "A", ""), 2000);
        let outer = cell(&run("outer"), "", 2000);
        let mut doc = table(6000, &[2000; 3], &format!("<w:tr>{outer}{middle}{outer}</w:tr>"));
        doc.apply(by_id(accept, "document:2")).unwrap();
        assert!(body(&doc).contains(&format!("{}<w:tr>{outer}{outer}</w:tr>", grid(&[4000, 2000]))));
        assert!(changes(&doc).is_empty());
    }
    let first = cell(&ins(1, "A", "new"), &change("cellIns", 2, "A", ""), 1200);
    let a = cell(&run("a"), "", 1200);
    let b = cell(&run("b"), "", 1800);
    let c = cell(&run("c"), "", 2100);
    let mut doc = table(5100, &[1200, 1800, 2100], &format!("<w:tr>{first}{b}{c}</w:tr><w:tr>{a}{b}{c}</w:tr>"));
    doc.apply(by_id(false, "document:2")).unwrap();
    let xml = body(&doc);
    assert!(xml.contains(&grid(&[1200, 1800, 2100])));
    assert!(xml.contains(r#"<w:tcW w:w="1800" w:type="dxa"/><w:gridSpan w:val="2"/>"#));
}

#[test]
fn rejecting_properties_without_a_former_grid_refits_the_affected_rows() {
    let row = |id| format!(r#"<w:trPr><w:trHeight w:val="900"/>{}</w:trPr>"#, change("trPrChange", id, "A", "<w:trPr/>"));
    let now = cell(&run("c1"), &change("tcPrChange", 2, "A", r#"<w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>"#), 2000);
    let b = cell(&run("c2"), "", 2000);
    let mut doc = table(4000, &[2000; 2], &format!("<w:tr>{}{now}{b}</w:tr>", row(1)));
    doc.apply(by_id(false, "document:1")).unwrap();
    let xml = body(&doc);
    assert!(xml.contains(&grid(&[360, 360])));
    assert_eq!(xml.matches(r#"<w:tcW w:w="0" w:type="auto"/>"#).count(), 1);
    let rows = format!("<w:tr>{}{b}{b}</w:tr><w:tr>{}{b}{b}</w:tr><w:tr>{b}{b}</w:tr>", row(1), row(2));
    let mut doc = table(4000, &[2000; 2], &rows);
    doc.apply(by_id(false, "document:1")).unwrap();
    let xml = body(&doc);
    assert!(xml.contains(&grid(&[360, 360, 1280, 2000])));
    assert_eq!(xml.matches(r#"<w:gridAfter w:val="2"/><w:wAfter w:w="3280" w:type="dxa"/>"#).count(), 2);
    assert_eq!(xml.matches(r#"<w:gridSpan w:val="3"/>"#).count(), 1);
    assert!(changes(&doc).is_empty());
}

#[test]
fn rejecting_cell_text_keeps_the_equal_pre_edit_fit() {
    let a = cell(&run("cell"), "", 4000);
    let b = cell(&ins(1, "A", "cell ins"), "", 4000);
    for (before, after) in [([4000; 2], [2500; 2]), ([2900, 2100], [2900, 2100])] {
        let mut doc = table(5000, &before, &format!("<w:tr>{a}{b}</w:tr>"));
        doc.apply(by_id(false, "document:1")).unwrap();
        let xml = body(&doc);
        assert!(xml.contains(&grid(&after)));
        assert_eq!(xml.matches(r#"<w:tcW w:w="4000" w:type="dxa"/>"#).count(), 2);
    }
}

#[test]
fn an_explicit_former_row_omission_survives_rejection() {
    let old = r#"<w:trPr><w:gridAfter w:val="1"/><w:wAfter w:w="2000" w:type="dxa"/></w:trPr>"#;
    let revision = change("trPrChange", 1, "A", old);
    let c = cell(&run("a"), "", 2000);
    let mut doc = table(4000, &[2000; 2], &format!("<w:tr><w:trPr>{revision}</w:trPr>{c}</w:tr><w:tr>{c}{c}</w:tr>"));
    doc.apply(by_id(false, "document:1")).unwrap();
    assert!(body(&doc).contains(&format!("{}<w:tr>{old}{c}</w:tr>", grid(&[2000, 2000]))));
}

#[test]
fn rejecting_a_section_inherits_orientation_only_when_absent() {
    for (now, before, expected) in [("landscape", "", "landscape"), ("landscape", "portrait", "portrait"), ("portrait", "landscape", "landscape")] {
        let orient = if before.is_empty() { String::new() } else { format!(r#" w:orient="{before}""#) };
        let old = format!(r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"{orient}/></w:sectPr>"#);
        let changed = change("sectPrChange", 3, "A", &old);
        let section = format!(r#"<w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="{now}"/>{changed}</w:sectPr>"#);
        let mut doc = Doc::open(&format!("{}<w:p/>", paragraph(&section, &run("text"))), false);
        doc.apply(by_id(false, "document:3")).unwrap();
        assert!(body(&doc).contains(&format!(r#"<w:pgSz w:w="12240" w:h="15840" w:orient="{expected}"/>"#)));
    }
}

/// Word's list (T01 to T24, G01, G02, G07, G08): neighbouring text of one author and one kind is one change, whatever its dates
/// and formatting. A change of the body names its place in the document's text; a deletion has no width there.
#[test]
fn neighbouring_text_of_one_author_and_kind_is_one_change() {
    let parts = [run("A "), del(1, "A", "old"), ins(2, "A", "new"), ins(3, "A", "er"), ins(4, "B", "est"), run(" Z")];
    let doc = Doc::open(&paragraph("", &parts.concat()), false);
    assert_eq!(listed(&doc), ["deletion A old", "insertion A newer", "insertion B est"]);
    let id = doc.paragraphs()[0].id.clone();
    let places: Vec<(Value, Value)> = changes(&doc).iter().map(|c| (c["start"].clone(), c["end"].clone())).collect();
    assert_eq!(places, [(json!([id, 2]), json!([id, 2])), (json!([id, 2]), json!([id, 7])), (json!([id, 7]), json!([id, 10]))]);
    let markup = format!("markup:{id}");
    let places: Vec<_> = changes(&doc).iter().map(|c| (c["markup_start"].clone(), c["markup_end"].clone())).collect();
    assert_eq!(places, [(json!([markup, 2]), json!([markup, 5])), (json!([markup, 5]), json!([markup, 10])), (json!([markup, 10]), json!([markup, 13]))]);
    assert_eq!(changes(&doc).iter().map(|c| c["id"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["document:1", "document:2", "document:4"]);
    // No tracked change: no list.
    assert!(changes(&Doc::open(&paragraph("", &run("plain")), false)).is_empty());
}

/// One change resolved leaves the others and every byte around them as they were.
#[test]
fn one_change_is_resolved_and_the_rest_keeps_its_bytes() {
    let (old, new, est) = (del(1, "A", "old"), ins(2, "A", "new"), ins(4, "B", "est"));
    let text = |middle: &[&str]| paragraph("", &[run("A ").as_str(), &middle.concat(), &run(" Z")].concat());
    let source = text(&[&old, &new, &est]);
    for (accept, id, left, shown) in [
        (true, "document:1", text(&[&new, &est]), "A newest Z"),
        (false, "document:1", text(&[&run("old"), &new, &est]), "A oldnewest Z"),
        (true, "document:2", text(&[&old, &run("new"), &est]), "A newest Z"),
        (false, "document:2", text(&[&old, &est]), "A est Z"),
        (false, "document:4", text(&[&old, &new]), "A new Z"),
    ] {
        let mut doc = Doc::open(&source, false);
        let before = body(&doc);
        assert!(before.contains(&source));
        doc.apply(by_id(accept, id)).expect(id);
        assert_eq!(body(&doc), before.replace(&source, &left), "{id} {accept}");
        assert_eq!(doc.texts(), [shown]);
        assert_eq!(changes(&doc).len(), 2);
    }
    let mut doc = Doc::open(&source, false);
    let error = doc.apply(by_id(true, "document:9")).unwrap_err();
    assert!(error.contains("document:9"), "{error}");
}

/// Word (T01, T10): the selected characters of an insertion or of a formatting change are resolved, the others stay changes.
#[test]
fn a_selection_takes_only_the_selected_characters() {
    let source = paragraph("", &[run("Hello "), ins(1, "A", "big"), run(" world")].concat());
    let mut doc = Doc::open(&source, false);
    doc.apply(selection(&doc, true, &[(0, 7, 8)])).unwrap();
    assert_eq!((listed(&doc), doc.texts()), (vec!["insertion A b".to_string(), "insertion A g".into()], vec!["Hello big world".to_string()]));
    let ids: Vec<String> = changes(&doc).iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
    assert_ne!(ids[0], ids[1]);
    let mut doc = Doc::open(&source, false);
    doc.apply(selection(&doc, false, &[(0, 7, 8)])).unwrap();
    assert_eq!((listed(&doc), doc.texts()), (vec!["insertion A bg".to_string()], vec!["Hello bg world".to_string()]));

    let bold = format!(r#"<w:r><w:rPr><w:b/>{}</w:rPr><w:t>bold now</w:t></w:r>"#, change("rPrChange", 1, "A", "<w:rPr/>"));
    let source = paragraph("", &[run("A "), bold, run(" Z")].concat());
    for (accept, resolved) in [(true, "<w:rPr><w:b/></w:rPr>"), (false, "")] {
        let mut doc = Doc::open(&source, false);
        doc.apply(selection(&doc, accept, &[(0, 4, 6)])).unwrap();
        assert_eq!(listed(&doc), ["format A bo", "format A  now"]);
        let xml = body(&doc);
        assert!(xml.contains(&format!(r#"<w:r>{resolved}<w:t xml:space="preserve">ld</w:t></w:r>"#)) || xml.contains(&r#"<w:r><w:rPr></w:rPr><w:t xml:space="preserve">ld</w:t></w:r>"#.to_string()), "{xml}");
    }
}

/// Word (T06, G22): a caret takes the change of the character after it; behind the last character of a change there is none.
#[test]
fn a_caret_takes_the_change_of_the_next_character() {
    let source = paragraph("", &[run("A "), ins(1, "A", "one"), run(" mid "), del(2, "A", "two"), run(" Z")].concat());
    for (at, left) in [(2, "deletion A two"), (4, "deletion A two"), (10, "insertion A one")] {
        let mut doc = Doc::open(&source, false);
        doc.apply(selection(&doc, true, &[(0, at, at)])).unwrap();
        assert_eq!(listed(&doc), [left], "{at}");
    }
    for at in [0, 1, 5, 11] {
        let mut doc = Doc::open(&source, false);
        let error = doc.apply(selection(&doc, true, &[(0, at, at)])).unwrap_err();
        assert!(error.contains("no tracked change"), "{at} {error}");
        assert_eq!(listed(&doc).len(), 2);
    }
}

/// Word (T08, T09, G21): a paragraph mark is part of the change around it. Removed, it joins its paragraph to the next one, which
/// keeps its own properties.
#[test]
fn a_removed_paragraph_mark_joins_the_paragraphs() {
    let mark = |name: &str, id: u32| format!("<w:rPr>{}</w:rPr>", change(name, id, "A", ""));
    let inserted = [
        paragraph(&mark("ins", 2), &[run("First "), ins(1, "A", "added")].concat()),
        paragraph(r#"<w:jc w:val="center"/>"#, &[ins(3, "A", "second"), run(" tail")].concat()),
    ]
    .concat();
    let mut doc = Doc::open(&inserted, false);
    assert_eq!(listed(&doc), ["insertion A added\nsecond"]);
    doc.apply(by_id(false, "document:1")).unwrap();
    assert_eq!(doc.texts(), ["First  tail"]);
    assert!(body(&doc).contains(r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#));
    let mut doc = Doc::open(&inserted, false);
    doc.apply(by_id(true, "document:1")).unwrap();
    assert_eq!((doc.texts(), listed(&doc).len()), (vec!["First added".to_string(), "second tail".into()], 0));
    // Only the mark selected: the text on both sides stays inserted.
    let mut doc = Doc::open(&inserted, false);
    doc.apply(selection(&doc, true, &[(0, 11, 11), (1, 0, 0)])).unwrap();
    assert_eq!((doc.texts().len(), listed(&doc)), (2, vec!["insertion A added".to_string(), "insertion A second".into()]));
}

/// Word (T13, G04, G05): neighbouring inserted rows are one change that covers their text; text selected inside one cell is
/// resolved alone, and the row's change stays.
#[test]
fn an_inserted_row_is_one_change_with_its_text() {
    let cell = |inner: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{}</w:tc>"#, paragraph("", inner));
    let row = |id: u32, a: &str, b: &str| format!("<w:tr><w:trPr>{}</w:trPr>{}{}</w:tr>", change("ins", id, "A", ""), cell(&ins(id + 1, "A", a)), cell(&ins(id + 2, "A", b)));
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr>{}{}</w:tr>{}{}</w:tbl>{}"#,
        cell(&run("a")), cell(&run("b")), row(10, "c", "d"), row(20, "e", "f"), paragraph("", &run("after"))
    );
    let mut doc = Doc::open(&table, false);
    assert_eq!(listed(&doc), ["insertion A c\td\t\ne\tf\t\n"]);
    let id = changes(&doc)[0]["id"].as_str().unwrap().to_string();
    doc.apply(by_id(false, &id)).unwrap();
    assert_eq!((doc.texts(), listed(&doc).len()), (vec!["a".to_string(), "b".into(), "after".into()], 0));
    let mut doc = Doc::open(&table, false);
    doc.apply(selection(&doc, true, &[(2, 0, 1)])).unwrap();
    let xml = body(&doc);
    assert!(xml.contains(&change("ins", 10, "A", "")) && !xml.contains(&ins(11, "A", "c")) && xml.contains(&ins(12, "A", "d")), "{xml}");
    let mut doc = Doc::open(&table, false);
    doc.apply(selection(&doc, true, &[(2, 0, 1), (3, 0, 1)])).unwrap();
    let xml = body(&doc);
    assert!(!xml.contains(&change("ins", 10, "A", "")) && !xml.contains(&ins(12, "A", "d")) && xml.contains(&change("ins", 20, "A", "")), "{xml}");
}

/// Word (G19, H10): the formatting of rows that follow each other, and of their cells, is one change. Accepting it keeps the
/// properties, rejecting it brings the recorded ones back. The columns' record goes with it when nothing else is tracked in the
/// table's rows; a change of the whole table (T12, H12) is not resolved alone.
#[test]
fn the_formatting_of_rows_and_cells_is_one_change() {
    let old_cell = |id: u32| change("tcPrChange", id, "A", r#"<w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>"#);
    let cell = |id: u32, text: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:vAlign w:val="center"/>{}</w:tcPr>{}</w:tc>"#, old_cell(id), paragraph("", &run(text)));
    let row = |id: u32, texts: [&str; 2]| {
        let old = change("trPrChange", id, "A", r#"<w:trPr><w:trHeight w:val="300"/></w:trPr>"#);
        format!(r#"<w:tr><w:trPr><w:trHeight w:val="600"/>{old}</w:trPr>{}{}</w:tr>"#, cell(id + 1, texts[0]), cell(id + 2, texts[1]))
    };
    let grid = r#"<w:tblGridChange w:id="9"><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid></w:tblGridChange>"#;
    let table = |tblpr: &str, grid: &str, rows: &str| {
        format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/>{tblpr}</w:tblPr><w:tblGrid><w:gridCol w:w="2100"/><w:gridCol w:w="1900"/>{grid}</w:tblGrid>{rows}</w:tbl>{}"#,
            paragraph("", &run("after"))
        )
    };
    let rows = [row(10, ["a", "b"]), row(20, ["c", "d"])];
    let whole = table("", grid, &rows.concat());
    let accepted = |xml: &str| (10..=22).fold(xml.to_string(), |xml, id| {
        let old = change("trPrChange", id, "A", r#"<w:trPr><w:trHeight w:val="300"/></w:trPr>"#);
        xml.replace(&old_cell(id), "").replace(&old, "")
    });
    let rejected = |xml: &str| accepted(xml).replace(r#"<w:vAlign w:val="center"/>"#, "").replace(r#"w:val="600""#, r#"w:val="300""#);
    let former = |xml: &str| xml.replace(grid, "").replace(r#"w:w="2100""#, r#"w:w="2000""#).replace(r#"w:w="1900""#, r#"w:w="2000""#);

    let doc = Doc::open(&whole, false);
    assert_eq!(listed(&doc), ["table_format A a\tb\t\nc\td\t\n"]);
    assert!(changes(&doc)[0].get("refused").is_none());
    for (accept, expected) in [(true, accepted(&whole).replace(grid, "")), (false, former(&rejected(&whole)))] {
        let mut doc = Doc::open(&whole, false);
        doc.apply(by_id(accept, "document:10")).unwrap();
        assert!(body(&doc).contains(&expected), "{accept}\n{expected}\n{}", body(&doc));
        assert!(changes(&doc).is_empty());
    }
    // One of the two rows: the record of the columns stays with the other row's.
    let mut doc = Doc::open(&whole, false);
    doc.apply(selection(&doc, false, &[(0, 0, 1), (1, 0, 1)])).unwrap();
    assert!(body(&doc).contains(&table("", grid, &[rejected(&rows[0]), rows[1].clone()].concat())), "{}", body(&doc));
    // Another author's row is a change of its own, and so the columns' record is too.
    let doc = Doc::open(&table("", grid, &[rows[0].clone(), rows[1].replace(r#"w:author="A""#, r#"w:author="B""#)].concat()), false);
    assert_eq!(listed(&doc), ["table_format  ", "table_format A a\tb\t\n", "table_format B c\td\t\n"]);
    // The whole table's formatting stays in the file, outside the list (T12).
    let tblpr = change("tblPrChange", 5, "A", r#"<w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr>"#);
    let mut doc = Doc::open(&table(&tblpr, "", &rows.concat()), false);
    assert!(doc.apply(by_id(false, "document:5")).is_err());
    doc.apply(by_id(false, "document:10")).unwrap();
    assert!(listed(&doc).is_empty());
    assert!(body(&doc).contains(&tblpr));

    // H12: the first item is the insertion in the cell, for both commands.
    let row = format!("<w:tr><w:tc>{}</w:tc></w:tr>", paragraph("", &[run("a2 "), ins(91, "A", "new")].concat()));
    for accept in [false, true] {
        let mut doc = Doc::open(&table(&tblpr, "", &row), false);
        assert_eq!(listed(&doc), ["insertion A new"]);
        doc.apply(by_id(accept, "document:91")).unwrap();
        assert!(changes(&doc).is_empty());
        assert_eq!(body(&doc).contains(">new<"), accept);
        assert!(body(&doc).contains(&tblpr));
    }
}

#[test]
fn resolving_a_link_or_field_result_keeps_the_target_and_empty_separator() {
    let begin = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
    let separate = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    let end = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let field = |code| format!(r#"{begin}<w:r><w:instrText xml:space="preserve"> {code} </w:instrText></w:r>{separate}"#);
    let link = |text: &str| format!(r#"<w:hyperlink w:anchor="bm">{text}</w:hyperlink>"#);
    let result = ins(2, "A", "link");
    let source = paragraph("", &[ins(1, "A", "x"), link(&result), ins(3, "A", "y")].concat());
    for (accept, expected) in [(false, field(r#"HYPERLINK \l "bm" \h"#) + end), (true, link(&run("link")))] {
        let mut doc = Doc::open(&source, false);
        doc.apply(by_id(accept, "document:2")).unwrap();
        assert!(body(&doc).contains(&source.replace(&link(&result), &expected)));
        assert_eq!(listed(&doc), ["insertion A x", "insertion A y"]);
    }
    let quote = field(r#"QUOTE "x""#);
    let mut doc = Doc::open(&paragraph("", &format!("{quote}{result}{end}")), false);
    doc.apply(by_id(false, "document:2")).unwrap();
    assert!(body(&doc).contains(&format!("{quote}{end}")));
}

#[test]
fn markup_selects_only_the_deleted_characters_and_distinguishes_both_edges() {
    let source = paragraph("", &[run("A "), del(1, "A", "old"), ins(2, "A", "new"), run(" Z")].concat());
    for accept in [false, true] {
        for (start, end, left) in [
            (2, 2, vec!["insertion A new"]),
            (5, 5, vec!["deletion A old"]),
            (2, 8, vec![]),
            (3, 7, vec!["deletion A o", "insertion A w"]),
        ] {
            let mut doc = Doc::open(&source, false);
            doc.apply(selection_in(&doc, accept, &[(0, start, end)], true)).unwrap();
            assert_eq!(listed(&doc), left);
        }
        let mut doc = Doc::open(&source, false);
        assert!(doc.apply(selection_in(&doc, accept, &[(0, 2, 11)], true)).is_err());
        doc.apply(selection(&doc, accept, &[(0, 2, 2)])).unwrap();
        assert_eq!(listed(&doc), ["insertion A new"]);
    }
    let source = paragraph("", &[run("Hello "), del(1, "A", "o한d"), run(" world")].concat());
    let mut doc = Doc::open(&source, false);
    doc.apply(selection_in(&doc, false, &[(0, 7, 8)], true)).unwrap();
    assert_eq!(doc.texts(), ["Hello 한 world"]);
    assert_eq!(listed(&doc), ["deletion A o", "deletion A d"]);
    assert_eq!(changes(&doc)[1]["id"], "document:2");
    let mut doc = Doc::open(&source, false);
    doc.apply(selection_in(&doc, true, &[(0, 7, 8), (0, 7, 8)], true)).unwrap();
    assert_eq!(listed(&doc), ["deletion A od"]);
}

#[test]
fn selecting_inside_a_nested_deletion_leaves_the_outer_insertion() {
    let inner = [run("keep "), del(1, "B", "gone")].concat();
    let source = paragraph("", &[run("A "), change("ins", 2, "A", &inner), run(" Z")].concat());
    for (start, end, accept, expected) in [
        (8, 10, true, change("del", 1, "B", &[run("g"), run("e")].concat().replace("w:t", "w:delText"))),
        (8, 10, false, [del(1, "B", "g"), run("on"), del(3, "B", "e")].concat()),
        (9, 9, true, String::new()),
        (9, 9, false, run("gone")),
    ] {
        let mut doc = Doc::open(&source, false);
        doc.apply(selection_in(&doc, accept, &[(0, start, end)], true)).unwrap();
        assert!(body(&doc).contains(&source.replace(&del(1, "B", "gone"), &expected)), "{}", body(&doc));
    }
}

#[test]
fn a_selection_ending_after_a_deletion_in_all_markup_includes_its_collapsed_span() {
    let source = paragraph("", &[run("Hello "), del(1, "A", "old"), run(" world")].concat());
    for accept in [false, true] {
        let mut doc = Doc::open(&source, false);
        assert!(doc.apply(selection(&doc, accept, &[(0, 0, 6)])).is_err());
        doc.apply(selection(&doc, accept, &[(0, 0, 6), (0, 6, 6)])).unwrap();
        assert!(changes(&doc).is_empty());
        assert_eq!(body(&doc).contains(">old<"), !accept);
    }
}

/// A change whose result in Word is not known is listed with the reason and refused; with others in a selection it stays.
#[test]
fn an_unknown_change_is_refused_and_never_dropped() {
    let numbering = format!(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="0"/>{}</w:numPr>"#, change("ins", 7, "A", ""));
    let source = paragraph(&numbering, &[run("A "), ins(1, "A", "new"), run(" Z")].concat());
    let mut doc = Doc::open(&source, false);
    let list = changes(&doc);
    assert_eq!(list.len(), 2, "{list:?}");
    let refused = list.iter().find(|c| c["kind"] == "numbering").expect("the numbering change");
    assert!(refused["refused"].as_str().is_some());
    let error = doc.apply(by_id(true, refused["id"].as_str().unwrap())).unwrap_err();
    assert!(error.contains("refused") && error.contains("numbering"), "{error}");
    doc.apply(selection(&doc, true, &[(0, 0, 7)])).unwrap();
    assert_eq!(listed(&doc).len(), 1);
    assert!(body(&doc).contains(&numbering));
}

/// Word keeps a list for each story (docs/office/word-review-model.md section 7): a change of a header, a note or a text box is
/// listed with its story and no place in the body, and resolving it leaves the other stories' bytes alone.
#[test]
fn a_change_of_a_header_a_note_or_a_text_box_is_resolved_in_its_story() {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml""#;
    let picture = format!(
        r#"<w:pict><v:shape style="width:90pt;height:40pt"><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape></w:pict>"#,
        paragraph("", &ins(3, "A", "box"))
    );
    let boxed = format!(r#"<w:r><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="v">{picture}</mc:Choice><mc:Fallback>{picture}</mc:Fallback></mc:AlternateContent></w:r>"#);
    let document = format!(
        r#"<w:document {W}><w:body>{}<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/><w:footerReference w:type="default" r:id="rIdF"/><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#,
        paragraph("", &[ins(1, "A", "body"), r#"<w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r>"#.into(), boxed, ins(4, "A", "last")].concat())
    );
    let header = format!("<w:hdr {W}>{}</w:hdr>", paragraph("", &[run("H "), ins(1, "B", "head")].concat()));
    let footer = format!("<w:ftr {W}>{}</w:ftr>", paragraph("", &ins(1, "B", "footer")));
    let note = format!(r#"<w:footnotes {W}><w:footnote w:id="1">{}</w:footnote></w:footnotes>"#, paragraph("", &[run("N "), del(1, "B", "note")].concat()));
    let endnote = format!(r#"<w:endnotes {W}><w:endnote w:id="1">{}</w:endnote></w:endnotes>"#, paragraph("", &ins(1, "B", "end")));
    let part = |name, kind: &'static str, rel_id, xml| Part { name, content_type: word_content_type(kind), rel_type: kind, rel_id, xml };
    let parts = [
        part("word/endnotes.xml", "endnotes", "rIdE", endnote),
        part("word/footnotes.xml", "footnotes", "rIdN", note),
        part("word/footer1.xml", "footer", "rIdF", footer),
        part("word/header1.xml", "header", "rIdH", header),
    ];
    let bytes = package_with_parts(&crate::template::blank_package(None, "Test").unwrap(), &document, &parts, None);
    let stories = |doc: &Doc| -> Vec<String> {
        changes(doc).iter().map(|c| format!("{} {} {}", c["id"].as_str().unwrap(), c["story"].as_str().unwrap(), c["text"].as_str().unwrap())).collect()
    };
    let doc = Doc::from_bytes(&bytes);
    let all = ["document:1 body body", "document:4 body last", "header1:1 header head", "footer1:1 footer footer",
        "document:3 text_box box", "footnotes:1 footnote note", "endnotes:1 endnote end"];
    assert_eq!(stories(&doc), all);
    for c in changes(&doc) {
        assert!(c["paragraph_id"].is_string());
        assert_eq!(c["start"][0], c["paragraph_id"]);
        assert_eq!(c["end"][0], c["paragraph_id"]);
        assert_eq!(c["date"], WHEN);
        if c["story"] == "footnote" {
            assert_eq!((c["start"][1].as_u64(), c["end"][1].as_u64()), (Some(2), Some(6)));
        }
    }

    let xml = |doc: &Doc, name: &str| String::from_utf8(designllm_package::Package::open(&doc.save_bytes()).unwrap().part(name).unwrap().to_vec()).unwrap();
    for (id, name, gone, left) in [
        ("document:3", "word/document.xml", ins(3, "A", "box"), String::new()),
        ("header1:1", "word/header1.xml", ins(1, "B", "head"), String::new()),
        ("footer1:1", "word/footer1.xml", ins(1, "B", "footer"), String::new()),
        ("footnotes:1", "word/footnotes.xml", del(1, "B", "note"), run("note")),
        ("endnotes:1", "word/endnotes.xml", ins(1, "B", "end"), String::new()),
    ] {
        let mut doc = Doc::from_bytes(&bytes);
        let names = ["word/document.xml", "word/header1.xml", "word/footer1.xml", "word/footnotes.xml", "word/endnotes.xml"];
        let before: Vec<String> = names.iter().map(|n| xml(&doc, n)).collect();
        doc.apply(by_id(false, id)).expect(id);
        for (part, before) in names.iter().zip(before) {
            let expected = if *part == name { before.replace(&gone, &left) } else { before };
            assert_eq!(xml(&doc, part), expected, "{id}: {part}");
        }
        assert_eq!(stories(&doc).len(), all.len() - 1, "{id}");
    }
}
