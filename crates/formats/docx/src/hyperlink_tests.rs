//! Links read run by run (353, bugs/docx-hyperlink-atom-runs.md): a `w:hyperlink` of plain runs is model runs in their own
//! formatting that break like other text, and the save writes them back inside the link, whose start tag it keeps.

use designllm_contracts::{AssetRef, AssetStore, DltError, DltResult, FlowBlock, Operation, Paragraph, TextRange};
use designllm_package::Package;

use crate::ops::apply_operations;
use crate::write::tracked_writer_tests::state_of;
use crate::write::{encode_package, MAIN_DOCUMENT_PART};

struct NoAssets;

impl AssetStore for NoAssets {
    fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
        Err(DltError::unsupported("no assets"))
    }
    fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
        Err(DltError::unsupported("no assets"))
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        Err(DltError::unsupported("no assets"))
    }
}

const LINK: &str = r#"<w:hyperlink r:id="rId90" w:history="1" w:tooltip="Visit"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:b/><w:sz w:val="28"/></w:rPr><w:t xml:space="preserve">Health Scholars </w:t></w:r><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>Web site</w:t></w:r></w:hyperlink>"#;
const ANCHOR: &str = r#"<w:hyperlink w:anchor="_Toc1" w:history="1"><w:r><w:t>Section one</w:t></w:r></w:hyperlink>"#;

/// The blank package with a paragraph "Read the " + external link + " now." and a paragraph with an internal link.
fn package() -> Vec<u8> {
    let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
    let xml = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:r><w:t xml:space="preserve">Read the </w:t></w:r>{LINK}<w:r><w:t xml:space="preserve"> now.</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">See </w:t></w:r>{ANCHOR}</w:p><w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#
    );
    package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    let rels_name = "word/_rels/document.xml.rels";
    let rels = String::from_utf8(package.part(rels_name).unwrap().to_vec()).unwrap();
    let rel = r#"<Relationship Id="rId90" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org/" TargetMode="External"/></Relationships>"#;
    package.set_part(rels_name, rels.replace("</Relationships>", rel).into_bytes()).unwrap();
    package.encode().unwrap()
}

fn document_xml(bytes: &[u8]) -> String {
    String::from_utf8(Package::open(bytes).unwrap().part(MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap()
}

fn paragraph(state: &crate::ops::State, index: usize) -> &Paragraph {
    match &state.document.sections[0].blocks[index] {
        FlowBlock::Paragraph(p) => p,
        _ => panic!("paragraph expected"),
    }
}

/// Writes the saved file for the Word check (`DLT_HYPERLINK_OUT`, a folder), when set.
fn keep(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("DLT_HYPERLINK_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
    }
}

#[test]
fn hyperlink_runs_keep_their_own_formatting_and_are_not_protected() {
    let (state, _) = state_of(&package());
    let p = paragraph(&state, 0);
    let texts: Vec<&str> = p.runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["Read the ", "Health Scholars ", "Web site", " now."]);
    assert!(p.runs.iter().all(|r| !r.protected), "a link of plain runs is text, not an atom");
    let first = &p.runs[1].style;
    assert_eq!(first.font_family, "Arial");
    assert!(first.bold);
    assert_eq!(first.font_size, 14 * 12_700, "w:sz 28 is 14 pt (EMU)");
    assert!(!p.runs[2].style.bold);
    assert_eq!(paragraph(&state, 1).runs[1].text, "Section one");
}

#[test]
fn hyperlink_save_without_edit_keeps_the_bytes() {
    let original = package();
    let (state, styles) = state_of(&original);
    let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
    assert_eq!(document_xml(&saved), document_xml(&original));
}

#[test]
fn hyperlink_untouched_in_an_edited_paragraph_keeps_its_bytes() {
    let original = package();
    let (mut state, styles) = state_of(&original);
    let paragraph_id = paragraph(&state, 0).id.clone();
    let anchor_id = paragraph(&state, 1).id.clone();
    let ops = [
        Operation::ReplaceText { range: TextRange { paragraph_id, start: 0, end: 4 }, text: "Open".into() },
        Operation::ReplaceText { range: TextRange { paragraph_id: anchor_id, start: 0, end: 3 }, text: "Read".into() },
    ];
    apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
    let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
    keep("link_untouched.docx", &saved);
    let xml = document_xml(&saved);
    assert!(xml.contains(LINK), "{xml}");
    assert!(xml.contains(ANCHOR), "{xml}");
    assert!(xml.contains("Open the "), "{xml}");
    let (back, _) = state_of(&saved);
    let texts: Vec<&str> = paragraph(&back, 0).runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["Open the ", "Health Scholars ", "Web site", " now."]);
}

#[test]
fn hyperlink_edit_inside_the_link_keeps_it_a_link() {
    let original = package();
    let (mut state, styles) = state_of(&original);
    let paragraph_id = paragraph(&state, 0).id.clone();
    // "Read the " is 9 graphemes; "Health" is 9..15 inside the link's first run.
    let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start: 9, end: 15 }, text: "Society".into() }];
    apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
    let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
    keep("link_edited.docx", &saved);
    let xml = document_xml(&saved);
    let start = xml.find(r#"<w:hyperlink r:id="rId90" w:history="1" w:tooltip="Visit">"#).expect("the link keeps its start tag");
    let end = start + xml[start..].find("</w:hyperlink>").expect("the link is closed");
    let link = &xml[start..end];
    assert!(link.contains("Society Scholars ") && link.contains("Web site"), "{link}");
    assert!(link.contains(r#"<w:rStyle w:val="Hyperlink"/><w:rFonts w:ascii="Arial""#) && link.contains("<w:b/>"), "{link}");
    assert_eq!(xml.matches("<w:hyperlink").count(), 2, "{xml}");
    let (back, _) = state_of(&saved);
    let p = paragraph(&back, 0);
    let texts: Vec<&str> = p.runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["Read the ", "Society Scholars ", "Web site", " now."]);
    assert!(p.runs[1].style.bold && p.runs[1].style.font_family == "Arial");
}

#[test]
fn hyperlink_tracked_edit_inside_the_link_stays_inside_it() {
    let original = package();
    let (mut state, styles) = state_of(&original);
    state.track_revisions = true;
    let paragraph_id = paragraph(&state, 0).id.clone();
    let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start: 25, end: 33 }, text: "page".into() }];
    apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
    let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
    keep("link_tracked.docx", &saved);
    let xml = document_xml(&saved);
    let start = xml.find(r#"<w:hyperlink r:id="rId90""#).expect("the link keeps its start tag");
    let end = start + xml[start..].find("</w:hyperlink>").expect("the link is closed");
    let link = &xml[start..end];
    assert!(link.contains("<w:ins ") && link.contains("<w:del ") && link.contains(">Web site</w:delText>"), "{link}");
}

/// The PDF of a document with links keeps the link annotation of the external link, now that its runs are model runs: one
/// annotation for its two runs on one line, to its relationship's target. The internal link (`w:anchor`) has no URL and none.
#[test]
fn hyperlink_runs_keep_their_pdf_link_annotation() {
    use designllm_contracts::{Editability, EngineAdapter, EngineContext, ExportRequest, RenderProfile};
    let product = crate::word_axes::Product::new();
    if !product.layout_fonts {
        return;
    }
    let assets = crate::word_axes::Assets::default();
    let artifact = product.open(&package(), &assets).unwrap();
    let scene = product.layout(&artifact, &assets).unwrap();
    let urls: Vec<&str> = scene.links.iter().map(|link| link.url.as_str()).collect();
    assert_eq!(urls, ["https://example.org/"], "scene links");
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let request = ExportRequest {
        artifact_id: artifact.id.clone(),
        expected_revision: artifact.revision,
        format: "pdf".into(),
        required_editability: Editability::None,
        allowed_losses: Vec::new(),
        profile: RenderProfile::default(),
        page_indices: None,
        node_ids: None,
    };
    let pdf = crate::engine::DocxEngine.export(&artifact, &request, &ctx).unwrap().bytes;
    let count = |needle: &[u8]| pdf.windows(needle.len()).filter(|w| *w == needle).count();
    assert_eq!(count(b"/Subtype /Link"), 1, "link annotations");
    assert_eq!(count(b"/URI (https://example.org/)"), 1, "link target");
}
