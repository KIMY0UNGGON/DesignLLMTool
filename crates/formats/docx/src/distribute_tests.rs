//! 홈 > 균등 분할 (record 471, docs/office/word-distribute-edit.md): a paragraph whose `w:jc` is `distribute`, its own or its
//! style's, reads as `align` `distribute`; an edit of its text writes `distribute` back (before, the model read it as `justify`
//! and a rewritten paragraph took `both`); `set_paragraph_format` with `distribute` writes Word's `<w:jc w:val="distribute"/>`
//! and lays the paragraph out as Word's own distributed paragraphs (docs/office/word-distribute-model.md).

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, FlowDocument, Operation, Paragraph, Primitive, RenderScene, TextRange};
use designllm_flow as flow;
use designllm_package::Package;
use serde_json::Value;

use crate::engine::{document_of, DocxEngine};
use crate::word_axes::{Assets, Product};
use crate::write::MAIN_DOCUMENT_PART;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DISTRIBUTE: &str = r#"<w:jc w:val="distribute"/>"#;

/// The blank package with "Spread one." (`w:jc` distribute), "Styled two." (style XDist, whose `w:jc` is distribute), a table
/// cell "Cell three." (distribute), "Plain four." (no `w:jc`) and "Plain four." again, distributed.
fn package() -> Vec<u8> {
    let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
    let p = |ppr: &str, text: &str| format!("<w:p><w:pPr>{ppr}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>");
    let body = [
        p(DISTRIBUTE, "Spread one."),
        p(r#"<w:pStyle w:val="XDist"/>"#, "Styled two."),
        format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
            p(DISTRIBUTE, "Cell three.")
        ),
        p("", "Plain four."),
        p(DISTRIBUTE, "Plain four."),
    ]
    .concat();
    let xml = format!(
        r#"<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap();
    let style = r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="XDist"><w:name w:val="XDist"/><w:pPr><w:jc w:val="distribute"/></w:pPr></w:style></w:styles>"#;
    assert!(styles.contains("</w:styles>"));
    package.set_part("word/styles.xml", styles.replace("</w:styles>", style).into_bytes()).unwrap();
    package.encode().unwrap()
}

fn paragraphs(document: &FlowDocument) -> Vec<Paragraph> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| out.push(p.clone()));
    out
}

fn text(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}

/// (text, align) of every paragraph, the cell's included.
fn aligns(artifact: &Artifact) -> Vec<(String, String)> {
    paragraphs(document_of(artifact).unwrap()).iter().map(|p| (text(p), p.format.align.clone())).collect()
}

fn apply(product: &Product, assets: &Assets, artifact: &Artifact, ops: Vec<Operation>) -> Artifact {
    let ctx = EngineContext { assets, renderer: &product.renderer };
    DocxEngine.prepare_change(artifact, &ops, &ctx).map_err(|e| e.message).unwrap().artifact
}

fn document_xml(bytes: &[u8]) -> String {
    String::from_utf8(Package::open(bytes).unwrap().part(MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap()
}

/// The `w:p` elements of `xml`, each with its text.
fn paragraph_xml<'a>(xml: &'a str, text: &str) -> Vec<&'a str> {
    xml.split("<w:p>").skip(1).map(|p| p.split("</w:p>").next().unwrap()).filter(|p| p.contains(text)).collect()
}

/// The lines whose text is `text`, each as its Text primitives less what tells the lines apart (node ids, vertical place).
fn lines_of(scene: &RenderScene, text: &str) -> Vec<Vec<Value>> {
    let mut lines: Vec<(i64, String, Vec<Value>)> = Vec::new();
    for page in &scene.pages {
        for primitive in &page.primitives {
            let Primitive::Text { text: t, .. } = primitive else { continue };
            let mut value = serde_json::to_value(primitive).unwrap();
            let y = (value["origin"]["y"].as_f64().unwrap() * 100.0).round() as i64;
            for key in ["node_id"] {
                value.as_object_mut().unwrap().remove(key);
            }
            value["origin"]["y"] = Value::Null;
            value["bounds"]["y"] = Value::Null;
            match lines.iter_mut().find(|line| line.0 == y) {
                Some(line) => {
                    line.1.push_str(t);
                    line.2.push(value);
                }
                None => lines.push((y, t.clone(), vec![value])),
            }
        }
    }
    lines.into_iter().filter(|line| line.1 == text).map(|line| line.2).collect()
}

fn keep(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("DLT_DISTRIBUTE_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
    }
}

#[test]
fn distributed_paragraphs_read_as_distribute_and_stay_so_when_edited() {
    let (product, assets) = (Product::new(), Assets::default());
    let artifact = product.open(&package(), &assets).unwrap();
    let read = aligns(&artifact);
    let align = |text: &str| read.iter().find(|(t, _)| t == text).map(|(_, a)| a.clone()).unwrap();
    assert_eq!(
        [align("Spread one."), align("Styled two."), align("Cell three.")],
        ["distribute", "distribute", "distribute"],
        "its own w:jc, its style's and a cell's: {read:?}"
    );
    assert_ne!(read[3].1, "distribute");

    // Typing in each of them rewrites the paragraph: its own w:jc stays distribute, the styled one gets none.
    let ids: Vec<String> = paragraphs(document_of(&artifact).unwrap()).iter().take(3).map(|p| p.id.clone()).collect();
    let ops = ids.iter().map(|id| Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start: 0, end: 0 }, text: "X".into() }).collect();
    let edited = apply(&product, &assets, &artifact, ops);
    let bytes = product.save(&edited, &assets).unwrap();
    keep("distribute_edited.docx", &bytes);
    let xml = document_xml(&bytes);
    for text in ["XSpread one.", "XCell three."] {
        let found = paragraph_xml(&xml, text);
        assert!(found.len() == 1 && found[0].contains(DISTRIBUTE), "{text} keeps w:jc distribute: {found:?}");
    }
    let styled = paragraph_xml(&xml, "XStyled two.");
    assert!(styled.len() == 1 && !styled[0].contains("<w:jc "), "the style gives it: {styled:?}");
    assert!(!xml.contains(r#"<w:jc w:val="both"/>"#), "{xml}");
    let reopened = product.open(&bytes, &assets).unwrap();
    assert_eq!(aligns(&reopened)[..3].iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>(), ["distribute"; 3]);
}

#[test]
fn distribute_set_on_a_paragraph_is_written_and_laid_out_as_word_does() {
    let (product, assets) = (Product::new(), Assets::default());
    let artifact = product.open(&package(), &assets).unwrap();
    let before = product.layout(&artifact, &assets).unwrap();
    let lines = lines_of(&before, "Plain four.");
    assert_eq!(lines.len(), 2);
    assert_ne!(lines[0], lines[1], "left, then Word's own distributed paragraph");

    let all = paragraphs(document_of(&artifact).unwrap());
    let (first, plain) = (&all[0], &all[3]);
    let format = |p: &Paragraph, align: &str| {
        let mut format = p.format.clone();
        format.align = align.into();
        format
    };
    let ops = vec![
        Operation::SetParagraphFormat { paragraph_id: plain.id.clone(), format: format(plain, "distribute") },
        Operation::SetParagraphFormat { paragraph_id: first.id.clone(), format: format(first, "justify") },
    ];
    let changed = apply(&product, &assets, &artifact, ops);
    let read = aligns(&changed);
    assert_eq!((read[0].1.as_str(), read[3].1.as_str()), ("justify", "distribute"));
    let after = product.layout(&changed, &assets).unwrap();
    let lines = lines_of(&after, "Plain four.");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], lines[1], "the paragraph set to distribute lies as the file's distributed one");

    let bytes = product.save(&changed, &assets).unwrap();
    keep("distribute_set.docx", &bytes);
    let xml = document_xml(&bytes);
    let plain = paragraph_xml(&xml, "Plain four.");
    assert!(plain.len() == 2 && plain.iter().all(|p| p.contains(DISTRIBUTE)), "{plain:?}");
    let spread = paragraph_xml(&xml, "Spread one.");
    assert!(spread[0].contains(r#"<w:jc w:val="both"/>"#), "양쪽 맞춤 writes both: {spread:?}");
    let reopened = product.open(&bytes, &assets).unwrap();
    assert_eq!(aligns(&reopened)[3].1, "distribute");

    let bad = Operation::SetParagraphFormat { paragraph_id: all[3].id.clone(), format: format(&all[3], "spread") };
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let error = DocxEngine.prepare_change(&artifact, &[bad], &ctx).err().expect("an unknown alignment is refused");
    assert!(error.message.contains("justify or distribute"), "{}", error.message);
}
