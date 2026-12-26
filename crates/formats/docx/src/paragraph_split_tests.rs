//! Word's Enter and joins of paragraphs on a DOCX (record 386): the model after `split_paragraph` / `merge_paragraphs`, the
//! saved `document.xml`, and the file read back.

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, FlowDocument, Id, Operation, Paragraph, TextRange};
use designllm_package::Package;

use crate::engine::{document_of, DocxEngine};
use crate::template;
use crate::word_axes::{Assets, Product};
use crate::write;

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";

/// An inline picture run (`rIdImg`, a 1 × 1 PNG) with drawing id `id`.
pub(crate) fn picture(id: u32) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="190500" cy="190500"/><wp:docPr id="{id}" name="Picture {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="190500" cy="190500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

pub(crate) fn docx(body: &str, track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
    package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    if body.contains("rIdImg") {
        let image = r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#;
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{image}</Relationships>")).into_bytes()).unwrap();
        package.set_part("word/media/image1.png", PNG.to_vec()).unwrap();
        let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
        if !types.contains(r#"Extension="png""#) {
            package.set_part("[Content_Types].xml", types.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#).into_bytes()).unwrap();
        }
    }
    if track {
        let settings = format!(r#"<w:settings {NS}><w:trackRevisions/><w:defaultTabStop w:val="720"/></w:settings>"#);
        package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

pub(crate) struct Doc {
    product: Product,
    assets: Assets,
    artifact: Artifact,
}

impl Doc {
    pub(crate) fn open(body: &str, track: bool) -> Self {
        Self::from_bytes(&docx(body, track))
    }

    /// The document of the package `bytes`.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        let product = Product::new();
        let assets = Assets::default();
        let artifact = product.open(bytes, &assets).unwrap();
        Doc { product, assets, artifact }
    }

    pub(crate) fn apply(&mut self, operations: Vec<Operation>) -> Result<(), String> {
        let ctx = EngineContext { assets: &self.assets, renderer: &self.product.renderer };
        let changed = DocxEngine.prepare_change(&self.artifact, &operations, &ctx).map_err(|e| e.message)?.artifact;
        let blocking: Vec<_> = DocxEngine.validate(&changed, &ctx).into_iter().filter(|d| d.blocking).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
        self.artifact = changed;
        Ok(())
    }

    fn flow(&self) -> &FlowDocument {
        document_of(&self.artifact).unwrap()
    }

    pub(crate) fn paragraphs(&self) -> Vec<Paragraph> {
        let mut out = Vec::new();
        designllm_flow::tree::for_each_paragraph(self.flow(), |p| out.push(p.clone()));
        out
    }

    pub(crate) fn texts(&self) -> Vec<String> {
        self.paragraphs().iter().map(text).collect()
    }

    pub(crate) fn id(&self, text_now: &str) -> Id {
        self.paragraphs().into_iter().find(|p| text(p) == text_now).unwrap_or_else(|| panic!("no paragraph {text_now:?}")).id
    }

    pub(crate) fn paragraph(&self, id: &str) -> Paragraph {
        self.paragraphs().into_iter().find(|p| p.id == id).expect("the paragraph")
    }

    /// The saved package's bytes.
    pub(crate) fn save_bytes(&self) -> Vec<u8> {
        self.product.save(&self.artifact, &self.assets).unwrap()
    }

    /// The artifact as it is now.
    pub(crate) fn artifact(&self) -> &Artifact {
        &self.artifact
    }

    /// The pages as they are laid out now.
    pub(crate) fn scene(&self) -> designllm_contracts::RenderScene {
        self.product.layout(&self.artifact, &self.assets).unwrap()
    }

    /// The saved document part, and the texts of the file read back.
    pub(crate) fn saved(&self) -> (String, Vec<String>) {
        let bytes = self.product.save(&self.artifact, &self.assets).unwrap();
        // For opening in Word (tests/word-oracle/open_saved.py): DLT_SPLIT_DUMP names a folder for the saved files.
        if let Ok(dir) = std::env::var("DLT_SPLIT_DUMP") {
            let name = std::thread::current().name().unwrap_or("saved").rsplit("::").next().unwrap_or("saved").to_string();
            let mut path = std::path::PathBuf::from(dir).join(format!("{name}.docx"));
            for k in 2.. {
                if !path.exists() {
                    break;
                }
                path.set_file_name(format!("{name}_{k}.docx"));
            }
            std::fs::write(path, &bytes).unwrap();
        }
        let xml = String::from_utf8(Package::open(&bytes).unwrap().part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap();
        let reopened = Doc { artifact: self.product.open(&bytes, &self.assets).unwrap(), product: Product::new(), assets: Assets::default() };
        (xml, reopened.texts())
    }
}

fn text(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}

/// The `w:p` elements of `xml` (the body's and the cells').
fn paragraph_count(xml: &str) -> usize {
    xml.matches("<w:p>").count() + xml.matches("<w:p ").count()
}

fn split(paragraph_id: &str, offset: u32) -> (Operation, Id) {
    let new_paragraph_id = designllm_contracts::new_id();
    (Operation::SplitParagraph { paragraph_id: paragraph_id.into(), offset, new_paragraph_id: new_paragraph_id.clone() }, new_paragraph_id)
}

#[test]
fn enter_in_the_middle_makes_two_paragraphs_with_the_same_properties_and_saves_two_w_p() {
    let mut doc = Doc::open(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Hello world</w:t></w:r></w:p>"#, false);
    let id = doc.id("Hello world");
    let (op, new_id) = split(&id, 5);
    doc.apply(vec![op]).unwrap();
    assert_eq!(doc.texts(), ["Hello", " world"]);
    let second = doc.paragraph(&new_id);
    assert_eq!(second.format.align, "center", "the new paragraph keeps the direct alignment");
    assert!(second.runs.iter().all(|run| run.style.bold), "and the character formatting");
    let (xml, reopened) = doc.saved();
    assert_eq!(paragraph_count(&xml), 2, "{xml}");
    assert!(!xml.contains("<w:br"), "no line break: {xml}");
    assert_eq!(xml.matches(r#"<w:jc w:val="center"/>"#).count(), 2, "{xml}");
    assert_eq!(reopened, ["Hello", " world"]);
}

#[test]
fn enter_at_the_end_of_a_heading_makes_a_paragraph_of_its_next_style_without_direct_properties() {
    let mut doc = Doc::open(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#, false);
    let id = doc.id("Head");
    let (op, new_id) = split(&id, 4);
    doc.apply(vec![op]).unwrap();
    let second = doc.paragraph(&new_id);
    assert_eq!(second.style_ref.as_deref(), Some("Normal"), "Heading 1's w:next");
    assert_ne!(second.format.align, "center", "no direct alignment (measured: Normal's own)");
    assert!(second.runs.is_empty());
    // In the middle the new paragraph keeps the heading.
    let mut doc = Doc::open(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#, false);
    let id = doc.id("Head");
    let (op, new_id) = split(&id, 2);
    doc.apply(vec![op]).unwrap();
    assert_eq!(doc.paragraph(&new_id).style_ref.as_deref(), Some("Heading1"));
    let (xml, reopened) = doc.saved();
    assert_eq!(xml.matches(r#"<w:pStyle w:val="Heading1"/>"#).count(), 2, "{xml}");
    assert_eq!(reopened, ["He", "ad"]);
}

#[test]
fn text_typed_after_enter_at_the_end_keeps_the_formatting_there() {
    let mut doc = Doc::open(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Bold</w:t></w:r></w:p>"#, false);
    let id = doc.id("Bold");
    let (op, new_id) = split(&id, 4);
    doc.apply(vec![op, Operation::ReplaceText { range: TextRange { paragraph_id: new_id.clone(), start: 0, end: 0 }, text: "X".into() }]).unwrap();
    let second = doc.paragraph(&new_id);
    assert_eq!(text(&second), "X");
    assert!(second.runs.iter().filter(|run| !run.text.is_empty()).all(|run| run.style.bold), "{:?}", second.runs);
    let (xml, reopened) = doc.saved();
    assert_eq!(paragraph_count(&xml), 2, "{xml}");
    assert_eq!(reopened, ["Bold", "X"]);
}

#[test]
fn enter_in_a_list_item_continues_the_list() {
    let mut doc = Doc::open(r#"<w:p><w:r><w:t>one</w:t></w:r></w:p>"#, false);
    let id = doc.id("one");
    doc.apply(vec![Operation::ApplyListTemplate { paragraph_id: id.clone(), template: Some(2), level: 0 }]).unwrap();
    let (op, new_id) = split(&id, 3);
    doc.apply(vec![op]).unwrap();
    let (first, second) = (doc.paragraph(&id), doc.paragraph(&new_id));
    assert!(second.format.list.is_some(), "the new paragraph is an item of the list");
    assert_eq!(first.format.list, second.format.list);
    let (xml, _) = doc.saved();
    assert_eq!(xml.matches("<w:numPr>").count(), 2, "{xml}");
}

#[test]
fn enter_in_a_table_cell_makes_a_new_paragraph_in_that_cell() {
    let body = r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell text</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let mut doc = Doc::open(body, false);
    let id = doc.id("cell text");
    let (op, _) = split(&id, 4);
    doc.apply(vec![op]).unwrap();
    let (xml, reopened) = doc.saved();
    let cell = &xml[xml.find("<w:tc>").unwrap()..xml.find("</w:tc>").unwrap()];
    assert_eq!(paragraph_count(cell), 2, "{xml}");
    assert_eq!(&reopened[..2], ["cell", " text"]);
}

#[test]
fn a_paragraph_with_line_breaks_is_written_unchanged_by_an_edit_elsewhere() {
    let kept = r#"<w:p><w:r><w:t>line</w:t><w:br/><w:t>break</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(&format!(r#"{kept}<w:p><w:r><w:t>other</w:t></w:r></w:p>"#), false);
    let id = doc.id("other");
    let (op, _) = split(&id, 2);
    doc.apply(vec![op]).unwrap();
    let (xml, _) = doc.saved();
    assert!(xml.contains(kept), "{xml}");
}

/// The `w:p` elements of the saved body, in order.
pub(crate) fn body_paragraphs(xml: &str) -> Vec<String> {
    let body = &xml[xml.find("<w:body>").unwrap() + "<w:body>".len()..xml.find("<w:sectPr").unwrap()];
    body.split("<w:p>").flat_map(|part| part.split("<w:p ")).filter(|part| !part.is_empty()).map(str::to_string).collect()
}

#[test]
fn enter_inside_a_link_with_links_on_both_sides_writes_the_link_in_both_paragraphs() {
    // Word: the link goes on over the new mark (as a field from paragraph to paragraph); a `w:hyperlink` cannot, so each
    // paragraph has one with the link's start tag.
    let link = r#"<w:hyperlink w:anchor="mark" w:history="1"><w:r><w:rPr><w:b/></w:rPr><w:t>LINKTEXT</w:t></w:r></w:hyperlink>"#;
    let body = format!(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr>{link}<w:r><w:t xml:space="preserve"> mid </w:t></w:r>{link}</w:p>"#);
    let mut doc = Doc::open(&body, false);
    let id = doc.id("LINKTEXT mid LINKTEXT");
    let (op, new_id) = split(&id, 4);
    doc.apply(vec![op]).unwrap();
    assert_eq!(doc.texts(), ["LINK", "TEXT mid LINKTEXT"]);
    assert_eq!(doc.paragraph(&new_id).format.align, "center");
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert_eq!(paragraphs[0].matches(r#"<w:hyperlink w:anchor="mark" w:history="1">"#).count(), 1, "{xml}");
    assert_eq!(paragraphs[1].matches(r#"<w:hyperlink w:anchor="mark" w:history="1">"#).count(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<w:b/></w:rPr><w:t xml:space="preserve">LINK</w:t>"#) && paragraphs[1].contains(r#"<w:b/></w:rPr><w:t xml:space="preserve">TEXT</w:t>"#), "{xml}");
    assert!(paragraphs.iter().all(|p| p.contains(r#"<w:jc w:val="center"/>"#)), "{xml}");
    assert_eq!(reopened, ["LINK", "TEXT mid LINKTEXT"]);
}

#[test]
fn enter_between_two_pictures_keeps_each_picture_whole() {
    let body = format!(r#"<w:p><w:r><w:t>A</w:t></w:r>{}<w:r><w:t>B</w:t></w:r>{}<w:r><w:t>C</w:t></w:r></w:p>"#, picture(1), picture(2));
    let mut doc = Doc::open(&body, false);
    let id = doc.paragraphs()[0].id.clone();
    // A, picture, B | picture, C.
    let (op, new_id) = split(&id, 3);
    doc.apply(vec![op]).unwrap();
    let parts = [doc.paragraph(&id), doc.paragraph(&new_id)];
    assert_eq!(parts.iter().map(|p| p.runs.iter().filter(|r| r.protected).count()).collect::<Vec<_>>(), [1, 1]);
    let (xml, _) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<wp:docPr id="1""#) && paragraphs[0].contains(">B</w:t>"), "{xml}");
    assert!(paragraphs[1].contains(r#"<wp:docPr id="2""#) && paragraphs[1].contains(">C</w:t>"), "{xml}");
    assert_eq!(xml.matches("<w:drawing>").count(), 2, "{xml}");
    let reopened = Doc { artifact: doc.product.open(&doc.product.save(&doc.artifact, &doc.assets).unwrap(), &doc.assets).unwrap(), product: Product::new(), assets: Assets::default() };
    let counts: Vec<usize> = reopened.paragraphs().iter().map(|p| p.runs.iter().filter(|r| r.protected).count()).collect();
    assert_eq!(counts, [1, 1]);
}

#[test]
fn enter_inside_a_tracked_insertion_writes_one_insertion_in_each_paragraph_with_its_own_id() {
    // Word: `w:ins` 0 "INSE" | `w:ins` 2 "RTED", the same author and date (paragraph_split_objects.py).
    let ins = r#"<w:ins w:id="5" w:author="Ann" w:date="2026-01-02T03:04:00Z"><w:r><w:t>INSERTED</w:t></w:r></w:ins>"#;
    let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r>{ins}<w:r><w:t>world</w:t></w:r></w:p>"#);
    let mut doc = Doc::open(&body, false);
    let id = doc.id("Hello INSERTEDworld");
    let (op, _) = split(&id, 10);
    doc.apply(vec![op]).unwrap();
    assert_eq!(doc.texts(), ["Hello INSE", "RTEDworld"]);
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains(r#"<w:ins w:id="5" w:author="Ann" w:date="2026-01-02T03:04:00Z"><w:r><w:t xml:space="preserve">INSE</w:t></w:r></w:ins>"#), "{xml}");
    assert!(paragraphs[1].contains(r#"w:author="Ann" w:date="2026-01-02T03:04:00Z"><w:r><w:t xml:space="preserve">RTED</w:t></w:r></w:ins>"#), "{xml}");
    assert!(!paragraphs[1].contains(r#"w:id="5""#), "a second id: {xml}");
    assert!(!paragraphs.iter().any(|p| p.contains("<w:pPr>")), "both marks are plain while tracking is off: {xml}");
    assert_eq!(reopened, ["Hello INSE", "RTEDworld"]);
}

#[test]
fn enter_with_tracking_marks_only_the_new_mark_and_the_second_paragraph_keeps_the_original_one() {
    // Word: with tracking on, the first paragraph's new mark is an insertion; a mark that was already one stays with the text
    // after the caret, and with tracking off the new mark is plain (inserted_mark_split_track0/1).
    let body = r#"<w:p><w:pPr><w:rPr><w:ins w:id="7" w:author="Ann" w:date="2026-01-02T03:04:00Z"/><w:b/></w:rPr></w:pPr><w:r><w:t>one</w:t></w:r><w:hyperlink w:anchor="m"><w:r><w:t>link</w:t></w:r></w:hyperlink></w:p><w:p><w:r><w:t>two</w:t></w:r></w:p>"#;
    for track in [false, true] {
        let mut doc = Doc::open(body, track);
        let id = doc.id("onelink");
        let (op, _) = split(&id, 1);
        doc.apply(vec![op]).unwrap();
        let (xml, reopened) = doc.saved();
        let paragraphs = body_paragraphs(&xml);
        assert_eq!(paragraphs.len(), 3, "{xml}");
        assert_eq!(paragraphs[0].matches("<w:ins ").count(), usize::from(track), "track {track}: {xml}");
        assert!(paragraphs[0].contains("<w:b/>"), "the new mark keeps the mark's formatting: {xml}");
        assert!(paragraphs[1].contains(r#"<w:ins w:id="7" w:author="Ann""#), "{xml}");
        assert_eq!(&reopened[..2], ["o", "nelink"]);
    }
}

#[test]
fn enter_inside_a_bookmark_leaves_its_start_and_end_in_the_two_paragraphs() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">x </w:t></w:r><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t>BOOK</w:t></w:r><w:bookmarkEnd w:id="0"/><w:hyperlink w:anchor="mark"><w:r><w:t xml:space="preserve"> y</w:t></w:r></w:hyperlink></w:p>"#;
    let mut doc = Doc::open(body, false);
    let id = doc.id("x BOOK y");
    let (op, _) = split(&id, 4);
    doc.apply(vec![op]).unwrap();
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert!(paragraphs[0].contains(r#"<w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t xml:space="preserve">BO</w:t></w:r>"#), "{xml}");
    assert!(paragraphs[1].contains(r#">OK</w:t></w:r><w:bookmarkEnd w:id="0"/>"#), "{xml}");
    assert_eq!(reopened, ["x BO", "OK y"]);
}

#[test]
fn enter_then_a_join_gives_back_the_paragraph_as_it_was_read() {
    let link = r#"<w:hyperlink w:anchor="mark"><w:r><w:t>LINKTEXT</w:t></w:r></w:hyperlink>"#;
    let paragraph = format!(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr>{link}<w:r><w:t xml:space="preserve"> mid </w:t></w:r>{link}{}</w:p>"#, picture(3));
    let mut doc = Doc::open(&paragraph, false);
    let id = doc.paragraphs()[0].id.clone();
    let (op, new_id) = split(&id, 4);
    doc.apply(vec![op]).unwrap();
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: id.clone(), next_id: new_id }]).unwrap();
    assert_eq!(doc.paragraphs().len(), 1);
    let (xml, _) = doc.saved();
    assert_eq!(body_paragraphs(&xml).len(), 1, "{xml}");
    assert_eq!(xml.matches("<w:hyperlink").count(), 2, "the two parts of the link are one link again: {xml}");
    assert!(xml.contains(r#">LINK</w:t></w:r><w:r><w:t xml:space="preserve">TEXT</w:t></w:r></w:hyperlink>"#), "{xml}");
    assert!(xml.contains(r#"<w:jc w:val="center"/>"#), "{xml}");
    assert_eq!(xml.matches("<w:drawing>").count(), 1, "{xml}");
}

#[test]
fn a_tracked_enter_marks_the_first_paragraphs_mark_inserted() {
    let mut doc = Doc::open(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#, true);
    let id = doc.id("Hello world");
    let (op, _) = split(&id, 5);
    doc.apply(vec![op]).unwrap();
    let (xml, _) = doc.saved();
    assert_eq!(paragraph_count(&xml), 2, "{xml}");
    let first = &xml[..xml.find("Hello").unwrap()];
    assert!(first.contains("<w:ins "), "the first paragraph's mark is the new one: {xml}");
}

#[test]
fn a_join_keeps_the_first_paragraphs_properties_or_the_seconds_when_the_first_is_empty() {
    let body = r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>Body</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, false);
    let (first, second) = (doc.id("Body"), doc.id("Head"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: second }]).unwrap();
    assert_eq!(doc.texts(), ["BodyHead"]);
    let merged = doc.paragraph(&first);
    assert_eq!(merged.style_ref, None, "the first paragraph's style");
    assert_eq!(merged.format.align, "left");
    let (xml, reopened) = doc.saved();
    assert_eq!(paragraph_count(&xml), 1, "{xml}");
    assert!(!xml.contains("Heading1"), "{xml}");
    assert_eq!(reopened, ["BodyHead"]);
    let body = r#"<w:p/><w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, false);
    let first = doc.paragraphs()[0].id.clone();
    let second = doc.id("Head");
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second.clone() }]).unwrap();
    assert_eq!(doc.texts(), ["Head"]);
    let kept = doc.paragraph(&second);
    assert_eq!((kept.style_ref.as_deref(), kept.format.align.as_str()), (Some("Heading1"), "center"), "the empty first paragraph goes");
}

#[test]
fn a_join_keeps_a_bookmark_that_ended_the_first_paragraph_and_refuses_paragraphs_not_side_by_side() {
    let body = r#"<w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:r><w:t>First</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:p><w:r><w:t>Third</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, false);
    let (first, second, third) = (doc.id("First"), doc.id("Second"), doc.id("Third"));
    assert!(doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: third }]).is_err());
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    let (xml, reopened) = doc.saved();
    assert!(xml.contains(r#">First</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r>"#), "the bookmark still ends after First: {xml}");
    assert_eq!(&reopened[..2], ["FirstSecond", "Third"]);
}

/// The paragraph mark properties (`w:pPr/w:rPr`) of the `w:p` holding `text` in `xml`, or "" when it has none.
fn mark_of<'a>(paragraphs: &'a [String], text: &str) -> &'a str {
    let p = paragraphs.iter().find(|p| p.contains(&format!(">{text}</w:t>"))).unwrap_or_else(|| panic!("a paragraph {text:?}: {paragraphs:?}"));
    let Some(ppr) = p.find("<w:pPr>").map(|start| &p[start..p.find("</w:pPr>").map_or(start, |end| end + 8)]) else { return "" };
    ppr.find("<w:rPr>").map_or("", |start| &ppr[start..ppr[start..].find("</w:rPr>").map_or(ppr.len(), |end| start + end + 8)])
}

#[test]
fn a_tracked_join_marks_the_first_paragraphs_mark_deleted_and_keeps_both_paragraphs() {
    // Word: `<w:pPr><w:rPr><w:del/></w:rPr></w:pPr>` in "First"; "Second" unchanged (paragraph_tracked_join.py join_backspace).
    let mut doc = Doc::open(r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, true);
    let (first, second) = (doc.id("First"), doc.id("Second"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    assert_eq!(doc.texts(), ["First", "Second"], "both stay; layout shows them as one");
    let (xml, reopened) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(mark_of(&paragraphs, "First").starts_with("<w:rPr><w:del "), "{xml}");
    assert_eq!(mark_of(&paragraphs, "Second"), "", "{xml}");
    assert!(!xml.contains("pPrChange"), "the same properties: no change of them: {xml}");
    assert_eq!(reopened, ["First", "Second"]);
}

#[test]
fn a_tracked_join_gives_the_second_paragraph_the_firsts_properties_as_a_tracked_change() {
    // Word: Heading 1 + centred Normal → the second takes Heading 1 with `w:pPrChange` holding its `w:jc` (join_heading_body).
    let body = r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Body</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, true);
    let (first, second) = (doc.id("Head"), doc.id("Body"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second.clone() }]).unwrap();
    let kept = doc.paragraph(&second);
    assert_eq!(kept.style_ref.as_deref(), Some("Heading1"));
    let (xml, _) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    let body = paragraphs.iter().find(|p| p.contains(">Body</w:t>")).unwrap();
    assert!(body.contains(r#"<w:pStyle w:val="Heading1"/>"#), "{xml}");
    assert!(body.contains(r#"<w:pPrChange w:id=""#) && body.contains(r#"><w:pPr><w:jc w:val="center"/></w:pPr></w:pPrChange>"#), "{xml}");
    assert!(!body[..body.find("<w:pPrChange").unwrap()].contains("<w:jc "), "the centring is the old value only: {xml}");
    assert!(mark_of(&paragraphs, "Head").contains("<w:del "), "{xml}");
}

#[test]
fn a_tracked_join_after_an_empty_paragraph_keeps_the_seconds_properties() {
    // Word: the empty first paragraph's mark is deleted; the second is unchanged (join_empty_first).
    let body = r#"<w:p/><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Body</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, true);
    let first = doc.paragraphs()[0].id.clone();
    let second = doc.id("Body");
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    let (xml, _) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    assert_eq!(paragraphs.len(), 2, "{xml}");
    assert!(paragraphs[0].contains("<w:del "), "{xml}");
    assert!(paragraphs[1].contains(r#"<w:jc w:val="center"/>"#) && !xml.contains("pPrChange"), "{xml}");
}

#[test]
fn a_join_of_a_mark_inserted_with_tracking_on_removes_it_outright() {
    // Word: "one" + tracked Enter + "two", then Backspace → one paragraph, no tracked mark (join_inserted_mark).
    let mut doc = Doc::open(r#"<w:p><w:r><w:t>onetwo</w:t></w:r></w:p>"#, true);
    let id = doc.id("onetwo");
    let (op, new_id) = split(&id, 3);
    doc.apply(vec![op]).unwrap();
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: id, next_id: new_id }]).unwrap();
    assert_eq!(doc.texts(), ["onetwo"]);
    let (xml, reopened) = doc.saved();
    assert_eq!(body_paragraphs(&xml).len(), 1, "{xml}");
    assert!(!xml.contains("<w:ins ") && !xml.contains("<w:del "), "{xml}");
    assert_eq!(reopened, ["onetwo"]);
}

#[test]
fn a_tracked_join_of_a_deleted_mark_is_refused() {
    let mut doc = Doc::open(r#"<w:p><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#, true);
    let (first, second) = (doc.id("First"), doc.id("Second"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: second.clone() }]).unwrap();
    let error = doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap_err();
    assert!(error.contains("already a tracked deletion"), "{error}");
}

#[test]
fn a_tracked_join_of_a_mark_another_author_inserted_keeps_that_insertion_before_the_deletion() {
    let body = r#"<w:p><w:pPr><w:rPr><w:ins w:id="9" w:author="Ann" w:date="2026-01-02T03:04:00Z"/></w:rPr></w:pPr><w:r><w:t>First</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p>"#;
    let mut doc = Doc::open(body, true);
    let (first, second) = (doc.id("First"), doc.id("Second"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    let (xml, _) = doc.saved();
    let paragraphs = body_paragraphs(&xml);
    let mark = mark_of(&paragraphs, "First");
    assert!(mark.starts_with(r#"<w:rPr><w:ins w:id="9" w:author="Ann" w:date="2026-01-02T03:04:00Z"/><w:del "#), "{xml}");
}

#[test]
fn a_join_moves_a_picture_and_a_link_of_the_second_paragraph_with_their_xml() {
    let body = format!(
        r#"<w:p><w:r><w:t>Body</w:t></w:r></w:p><w:p><w:r><w:t>Ne</w:t></w:r>{}<w:hyperlink w:anchor="x"><w:r><w:t>LK</w:t></w:r></w:hyperlink><w:r><w:t>xt</w:t></w:r></w:p>"#,
        picture(1)
    );
    let mut doc = Doc::open(&body, false);
    let (first, second) = (doc.id("Body"), doc.paragraphs()[1].id.clone());
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    assert_eq!(doc.texts(), ["BodyNe\u{FFFC}LKxt"]);
    let (xml, reopened) = doc.saved();
    assert_eq!(paragraph_count(&xml), 1, "{xml}");
    assert_eq!(xml.matches("<w:drawing>").count(), 1, "{xml}");
    assert_eq!(xml.matches(r#"r:embed="rIdImg""#).count(), 1, "{xml}");
    assert!(xml.contains(r#"<w:hyperlink w:anchor="x"><w:r><w:t xml:space="preserve">LK</w:t></w:r></w:hyperlink>"#), "{xml}");
    assert_eq!(reopened, ["BodyNe\u{FFFC}LKxt"]);
}

const LANDSCAPE: &str = r#"<w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr>"#;

#[test]
fn removing_the_paragraph_that_carries_a_section_break_joins_the_two_sections_with_the_seconds_setup() {
    let body = format!(r#"<w:p><w:r><w:t>One</w:t></w:r></w:p><w:p><w:pPr>{LANDSCAPE}</w:pPr></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#);
    let mut doc = Doc::open(&body, false);
    assert_eq!(doc.flow().sections.len(), 2);
    let carrier = doc.paragraphs()[1].id.clone();
    doc.apply(vec![Operation::RemoveNode { node_id: carrier }]).unwrap();
    assert_eq!(doc.flow().sections.len(), 1);
    assert_eq!(doc.texts(), ["One", "Two"]);
    let (xml, reopened) = doc.saved();
    assert_eq!(xml.matches("<w:sectPr").count(), 1, "{xml}");
    assert!(!xml.contains("landscape"), "the second section's setup stays: {xml}");
    assert_eq!(reopened, ["One", "Two"]);
}

#[test]
fn a_join_across_a_section_break_joins_the_sections() {
    let body = format!(r#"<w:p><w:pPr>{LANDSCAPE}</w:pPr><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#);
    let mut doc = Doc::open(&body, false);
    let (first, second) = (doc.id("One"), doc.id("Two"));
    doc.apply(vec![Operation::MergeParagraphs { paragraph_id: first, next_id: second }]).unwrap();
    assert_eq!(doc.flow().sections.len(), 1);
    assert_eq!(doc.texts(), ["OneTwo"]);
    let (xml, reopened) = doc.saved();
    assert_eq!(xml.matches("<w:sectPr").count(), 1, "{xml}");
    assert!(!xml.contains("landscape"), "{xml}");
    assert_eq!(reopened, ["OneTwo"]);
}

#[test]
fn with_tracking_on_a_section_break_paragraph_is_not_removed() {
    let body = format!(r#"<w:p><w:r><w:t>One</w:t></w:r></w:p><w:p><w:pPr>{LANDSCAPE}</w:pPr></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#);
    let mut doc = Doc::open(&body, true);
    let carrier = doc.paragraphs()[1].id.clone();
    assert!(doc.apply(vec![Operation::RemoveNode { node_id: carrier }]).is_err());
}
