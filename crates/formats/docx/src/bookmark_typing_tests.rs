//! Text typed where bookmark markers stand (record 419). Word's results are from `tests/word-oracle/empty_bookmark_typing.py`.

use designllm_contracts::{Operation, TextRange};

use crate::paragraph_split_tests::{body_paragraphs, Doc};

const START: &str = r#"<w:bookmarkStart w:id="0" w:name="mark"/>"#;
const END: &str = r#"<w:bookmarkEnd w:id="0"/>"#;
const A: &str = r#"<w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r>"#;
const B: &str = r#"<w:r><w:rPr><w:i/></w:rPr><w:t>B</w:t></w:r>"#;

/// A paragraph as the order of its bookmark markers (`[`, `]`) and runs (`text(format)`, `+` for a tracked insertion), with
/// next runs of one format and revision joined.
fn order(paragraph: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut rest = paragraph;
    let mut inserted = false;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let tag = &rest[..rest.find('>').expect("a whole tag") + 1];
        if tag.starts_with("<w:bookmarkStart") {
            out.push("[".into());
        } else if tag.starts_with("<w:bookmarkEnd") {
            out.push("]".into());
        } else if tag == "<w:ins>" || tag.starts_with("<w:ins ") {
            inserted = true;
        } else if tag == "</w:ins>" {
            inserted = false;
        } else if tag == "<w:r>" || tag.starts_with("<w:r ") {
            let run = &rest[..rest.find("</w:r>").expect("a whole run")];
            let text = run.find("<w:t").map_or("", |t| &run[run[t..].find('>').unwrap() + t + 1..run.find("</w:t>").unwrap()]);
            let format = if run.contains("<w:b/>") { "b" } else if run.contains("<w:i/>") { "i" } else { "" };
            let sign = if inserted { "+" } else { "" };
            let joined = out.last_mut().and_then(|last| {
                let open = last.rfind('(')?;
                (last.starts_with(sign) && (inserted || !last.starts_with('+')) && last[open..] == format!("({format})")).then_some((last, open))
            });
            match joined {
                Some((last, open)) => last.insert_str(open, text),
                None => out.push(format!("{sign}{text}({format})")),
            }
            rest = &rest[run.len()..];
            continue;
        }
        rest = &rest[tag.len()..];
    }
    out.join(" ")
}

fn typed(paragraph: &str, track: bool, at: u32, keys: &[&str]) -> (String, Vec<String>) {
    let mut doc = Doc::open(&format!("<w:p>{paragraph}</w:p><w:p><w:r><w:t>Next</w:t></w:r></w:p>"), track);
    let id = doc.paragraphs()[0].id.clone();
    for (k, key) in keys.iter().enumerate() {
        let start = at + k as u32;
        doc.apply(vec![Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start, end: start }, text: key.to_string() }])
            .expect("typing is done");
    }
    let (xml, texts) = doc.saved();
    (order(&body_paragraphs(&xml)[0]), texts)
}

/// Text typed where bookmark markers stand goes after all of them, in the formatting of the text before it (the text after it
/// at the paragraph's start), with Track Changes off and on: an empty bookmark stays before the new text, a bookmark that
/// starts there takes it and one that ends there does not. Word (`empty_bookmark_typing.py`, the caret set there or brought
/// there with the arrow key): `A[]XB`, `A[XB]`, `[A]XB`, `[XA]B`, `A[B]X`, X bold but italic at the end.
#[test]
fn text_typed_at_bookmark_markers_goes_after_them_as_word_types_it() {
    let cases = [
        (format!("{A}{START}{END}{B}"), 1, "A(b) [ ] X(b) B(i)", "A(b) [ ] +X(b) B(i)", "AXB"),
        (format!("{A}{START}{B}{END}"), 1, "A(b) [ X(b) B(i) ]", "A(b) [ +X(b) B(i) ]", "AXB"),
        (format!("{START}{A}{END}{B}"), 1, "[ A(b) ] X(b) B(i)", "[ A(b) ] +X(b) B(i)", "AXB"),
        (format!("{START}{A}{END}{B}"), 0, "[ XA(b) ] B(i)", "[ +X(b) A(b) ] B(i)", "XAB"),
        (format!("{A}{START}{B}{END}"), 2, "A(b) [ B(i) ] X(i)", "A(b) [ B(i) ] +X(i)", "ABX"),
    ];
    for (paragraph, at, plain, tracked, text) in &cases {
        assert_eq!(typed(paragraph, false, *at, &["X"]), (plain.to_string(), vec![text.to_string(), "Next".into()]), "{paragraph} at {at}");
        assert_eq!(typed(paragraph, true, *at, &["X"]), (tracked.to_string(), vec![text.to_string(), "Next".into()]), "{paragraph} at {at}");
    }
    // The next key goes on after the first: the markers stay where the first key left them.
    assert_eq!(typed(&format!("{A}{START}{END}{B}"), false, 1, &["X", "Y"]).0, "A(b) [ ] XY(b) B(i)");
    assert_eq!(typed(&format!("{A}{START}{END}{B}"), true, 1, &["X", "Y"]).0, "A(b) [ ] +XY(b) B(i)");
    assert_eq!(typed(&format!("{A}{START}{B}{END}"), false, 2, &["X", "Y"]).0, "A(b) [ B(i) ] XY(i)");
}
