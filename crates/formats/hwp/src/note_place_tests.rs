//! Footnotes of an HWP file keep their place in the text when the text around them is edited, saved and opened again. The save
//! puts text into the file's own paragraph, where a note is a character, so it has no defect of the HWPX save
//! (bugs/hangul-footnote-position-shift.md).
use std::path::Path;

use designllm_contracts::{Artifact, ArtifactBody, Operation, Paragraph, TextRange};
use designllm_flow::LogicalParagraph;

use crate::paragraph_keys_tests::Product;

/// The paragraphs with a note: the text, with U+FFFC where a note stands.
fn noted(artifact: &Artifact) -> Vec<(String, String)> {
    let ArtifactBody::Flow(flow) = &artifact.body else { panic!("a flow document") };
    let mut out = Vec::new();
    designllm_flow::tree::for_each_paragraph(flow, |p: &Paragraph| {
        let text = LogicalParagraph::new(p).text;
        if text.contains('\u{FFFC}') {
            out.push((p.id.clone(), text));
        }
    });
    out
}

#[test]
fn footnotes_keep_their_places_when_the_text_is_edited() {
    let product = Product::new();
    let mut after = 0;
    for name in ["fn_mid-text.hwp", "fn_two.hwp", "fn_beneath.hwp", "fn_numbering_page.hwp"] {
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../hwpx/tests/fixtures/page_stories").join(name)).unwrap();
        let artifact = product.open(&bytes);
        let before = noted(&artifact);
        assert!(!before.is_empty(), "{name}");
        // Text before the note, after it, and at the end; then the first character goes. Right beside a note text is refused.
        for (id, text) in &before {
            let at = text.split('\u{FFFC}').next().unwrap().chars().count() as u32;
            let len = text.chars().count() as u32;
            assert!(at > 1, "{name}: {text:?}");
            let edit = |start, end, new: &str| {
                let op = Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start, end }, text: new.into() };
                product.apply(&artifact, vec![op])
            };
            assert!(edit(at + 1, at + 1, "나 ").unwrap_err().message.contains("next to an embedded object"));
            let mut edits = vec![(0, 0, "가 "), (0, 1, ""), (at - 1, at - 1, "라")];
            if len > at + 2 {
                edits.extend([(at + 2, at + 2, "나 "), (len, len, " 다")]);
                after += 1;
            }
            for (start, end, new) in edits {
                let saved = product.save(&edit(start, end, new).unwrap());
                let chars: Vec<char> = text.chars().collect();
                let wanted: String = chars[..start as usize].iter().copied().chain(new.chars()).chain(chars[end as usize..].iter().copied()).collect();
                assert!(noted(&product.open(&saved)).iter().any(|(_, text)| *text == wanted), "{name}: {start}..{end} {new:?} of {text:?}");
            }
        }
    }
    assert!(after > 0, "a paragraph with text after its note");
}
