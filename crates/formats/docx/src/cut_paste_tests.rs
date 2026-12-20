//! A cut kept for its paste (record 411): `CopyText` into a `clip:` id in the cut's change set, and `CopyText` from it on paste.
//! The links and pictures the cut took out come back; the kept cut never reaches the saved package.

use designllm_contracts::{Operation, TextRange};
use designllm_package::Package;

use crate::paragraph_split_tests::{body_paragraphs, picture, Doc};

fn range(paragraph_id: &str, start: u32, end: u32) -> TextRange {
    TextRange { paragraph_id: paragraph_id.into(), start, end }
}

fn parts(bytes: &[u8]) -> Vec<String> {
    let mut names = Package::open(bytes).unwrap().names();
    names.sort();
    names
}

/// `A` + link `LINK` + picture + `B`: the link and the picture are cut, then pasted at the paragraph's end. The saved paragraph
/// has the link and the picture again; the package has the same parts as before and no `clip:` anywhere.
#[test]
fn a_cut_link_and_picture_come_back_on_paste() {
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r><w:hyperlink w:anchor="mark"><w:r><w:t>LINK</w:t></w:r></w:hyperlink>{}<w:r><w:t>B</w:t></w:r></w:p>"#, picture(1));
    let mut doc = Doc::open(&body, false);
    let before = parts(&doc.save_bytes());
    let id = doc.paragraphs()[0].id.clone();
    // Cut LINK and the picture (graphemes 1..6).
    let clip = format!("clip:{}", designllm_contracts::new_id());
    doc.apply(vec![
        Operation::CopyText { source: range(&id, 1, 6), paragraph_id: clip.clone(), at: 0 },
        Operation::ReplaceText { range: range(&id, 1, 6), text: String::new() },
    ])
    .expect("the cut");
    assert_eq!(doc.texts(), ["AB"]);
    let cut_bytes = doc.save_bytes();
    let cut_xml = String::from_utf8(Package::open(&cut_bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    assert!(!cut_xml.contains("hyperlink") && !cut_xml.contains("<w:drawing>"), "{cut_xml}");
    // Paste at the end.
    doc.apply(vec![Operation::CopyText { source: range(&clip, 0, 5), paragraph_id: id.clone(), at: 2 }]).expect("the paste");
    let bytes = doc.save_bytes();
    let package = Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let paragraph = &body_paragraphs(&xml)[0];
    assert!(paragraph.contains(r#"<w:hyperlink w:anchor="mark">"#) && paragraph.contains(">LINK<") && paragraph.contains("<w:drawing>"), "{xml}");
    assert_eq!(parts(&bytes), before, "the same parts");
    for name in package.names() {
        let data = package.part(&name).unwrap();
        assert!(!data.windows(5).any(|w| w == b"clip:"), "{name} holds the kept cut");
    }
    // The public view (what MCP reads and inspect return) has no records, so no kept cut.
    let public = serde_json::to_string(&doc.artifact().public_view()).unwrap();
    assert!(!public.contains("clip:"), "{public}");
    let (_, reopened) = doc.saved();
    assert_eq!(reopened.len(), 1);
}
