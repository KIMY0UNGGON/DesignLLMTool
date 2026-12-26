//! Insert > Column Break (`column_break.rs`) against the paragraphs Word 16 wrote (`word-oracle/merged_cell_and_break_cases.py`),
//! which are the same with one column and with two.

use designllm_contracts::{Operation, TextRange};

use crate::column_break::COLUMN_BREAK;
use crate::paragraph_split_tests::{body_paragraphs, Doc};

const BREAK: &str = r#"<w:r><w:br w:type="column"/></w:r>"#;

fn body(paragraphs: &[&str]) -> String {
    paragraphs.iter().map(|text| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")).collect()
}

fn put(doc: &mut Doc, id: &str, start: u32, end: u32) -> Result<(), String> {
    doc.apply(vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: COLUMN_BREAK.into() }])
}

/// The content of the saved paragraphs, without what a run's text needs no more (`xml:space`).
fn written(doc: &Doc) -> Vec<String> {
    body_paragraphs(&doc.saved().0).iter().map(|xml| xml.trim_end_matches("</w:p>").replace(r#" xml:space="preserve""#, "")).collect()
}

fn text(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

/// In the middle the paragraph is split and its rest starts with the break; at the start nothing is split; at the end the new
/// paragraph holds only the break.
#[test]
fn a_column_break_is_written_as_word_does() {
    let cases = [
        (1, vec![text("one"), text("t"), format!("{BREAK}{}", text("wo")), text("three")]),
        (0, vec![text("one"), format!("{BREAK}{}", text("two")), text("three")]),
        (3, vec![text("one"), text("two"), BREAK.to_string(), text("three")]),
    ];
    for (offset, expected) in cases {
        let mut doc = Doc::open(&body(&["one", "two", "three"]), false);
        let id = doc.id("two");
        put(&mut doc, &id, offset, offset).unwrap();
        assert_eq!(written(&doc), expected, "at {offset}");
        // Read back and saved once more, the break stays.
        assert_eq!(written(&Doc::from_bytes(&doc.save_bytes())), expected, "at {offset}, saved again");
    }
}

/// In a section of two columns the text after the break is laid out at the top of the second column.
#[test]
fn the_text_after_a_column_break_starts_the_next_column() {
    use designllm_contracts::Primitive;
    let section = r#"<w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:num="2" w:space="720"/></w:sectPr></w:pPr></w:p>"#;
    let mut doc = Doc::open(&format!("{}{section}", body(&["one", "two", "three"])), false);
    let id = doc.id("two");
    let place = |doc: &Doc, wanted: &str| {
        doc.scene().pages[0]
            .primitives
            .iter()
            .find_map(|p| match p {
                Primitive::Text { text, bounds, .. } if text.contains(wanted) => Some((bounds.x, bounds.y)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{wanted} is not drawn"))
    };
    let (first, before) = (place(&doc, "one"), place(&doc, "two"));
    assert!(before.0 == first.0 && before.1 > first.1);
    put(&mut doc, &id, 0, 0).unwrap();
    let after = place(&doc, "two");
    assert!(after.0 > first.0 + 2_000_000 && after.1 == first.1, "{first:?} {after:?}");
}

/// Refused with a reason: over selected text, in a table cell, with Track Changes on.
#[test]
fn a_column_break_word_does_otherwise_is_refused() {
    let mut doc = Doc::open(&body(&["one", "two"]), false);
    let id = doc.id("two");
    assert!(put(&mut doc, &id, 0, 2).unwrap_err().contains("caret"));
    let table = format!(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr></w:tbl>{}"#, body(&["cell"]), body(&["after"]));
    let mut doc = Doc::open(&table, false);
    let id = doc.id("cell");
    assert!(put(&mut doc, &id, 0, 0).unwrap_err().contains("body"));
    let mut doc = Doc::open(&body(&["one", "two"]), true);
    let id = doc.id("two");
    assert!(put(&mut doc, &id, 0, 0).unwrap_err().contains("Track Changes"));
    assert_eq!(doc.texts(), ["one", "two"]);
}
