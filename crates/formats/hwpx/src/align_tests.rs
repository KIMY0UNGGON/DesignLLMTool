//! The alignments of Hangul in the model and in the file: `DISTRIBUTE` (배분, room between the characters) is `distribute`, and
//! `DISTRIBUTE_SPACE` (나눔, room between the words) is `distribute_space`.
use designllm_contracts::{new_id, EngineAdapter, FlowBlock, FlowDocument, Operation, Paragraph, ParagraphFormat, TextRange, TextRun};

use crate::hangul_axes::Product;
use crate::HwpxEngine;

const NAMES: [&str; 6] = ["JUSTIFY", "LEFT", "RIGHT", "CENTER", "DISTRIBUTE", "DISTRIBUTE_SPACE"];
const SPREAD: [&str; 2] = ["distribute", "distribute_space"];

fn part(bytes: &[u8], name: &str) -> String {
    let package = designllm_package::Package::open(bytes).unwrap();
    String::from_utf8(package.part(name).unwrap().to_vec()).unwrap()
}

/// A paragraph of each alignment, whose text is the name.
fn file() -> Vec<u8> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/hangul-oracle/shape/base.hwpx");
    let bytes = std::fs::read(base).unwrap();
    let mut package = designllm_package::Package::open(&bytes).unwrap();
    let (header, section) = (part(&bytes, crate::package::HEADER), part(&bytes, "Contents/section0.xml"));
    let count = header.matches("<hh:paraPr ").count();
    let from = header.find(r#"<hh:paraPr id="0""#).unwrap();
    let shape = &header[from..from + header[from..].find("</hh:paraPr>").unwrap() + "</hh:paraPr>".len()];
    let shapes: String = NAMES.iter().enumerate().map(|(i, name)| {
        shape.replacen(r#"id="0""#, &format!(r#"id="{}""#, count + i), 1).replacen(r#"horizontal="JUSTIFY""#, &format!(r#"horizontal="{name}""#), 1)
    }).collect();
    let header = header
        .replacen(&format!(r#"<hh:paraProperties itemCnt="{count}">"#), &format!(r#"<hh:paraProperties itemCnt="{}">"#, count + NAMES.len()), 1)
        .replacen("</hh:paraProperties>", &format!("{shapes}</hh:paraProperties>"), 1);
    let body: String = NAMES.iter().enumerate().map(|(i, name)| {
        format!(r#"<hp:p id="0" paraPrIDRef="{}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>{name} 가나 다라</hp:t></hp:run></hp:p>"#, count + i)
    }).collect();
    let lead = section.find("</hp:p>").unwrap() + "</hp:p>".len();
    package.set_part(crate::package::HEADER, header.into_bytes()).unwrap();
    package.set_part("Contents/section0.xml", format!("{}{body}</hs:sec>", &section[..lead]).into_bytes()).unwrap();
    package.encode().unwrap()
}

fn paragraphs(doc: &FlowDocument) -> Vec<&Paragraph> {
    doc.sections[0].blocks.iter().filter_map(|b| if let FlowBlock::Paragraph(p) = b { Some(p) } else { None }).skip(1).collect()
}

/// The text and the `horizontal` of each paragraph of a file.
fn saved(bytes: &[u8]) -> Vec<(String, String)> {
    let (header, section) = (part(bytes, crate::package::HEADER), part(bytes, "Contents/section0.xml"));
    let (header, section) = (roxmltree::Document::parse(&header).unwrap(), roxmltree::Document::parse(&section).unwrap());
    let named = |n: &roxmltree::Node<'_, '_>, name: &str| n.tag_name().name() == name;
    let align = |id: &str| {
        let shape = header.descendants().find(|n| named(n, "paraPr") && n.attribute("id") == Some(id)).unwrap();
        shape.children().find(|n| named(n, "align")).unwrap().attribute("horizontal").unwrap().to_string()
    };
    let text = |p: roxmltree::Node<'_, '_>| p.descendants().filter(|n| named(n, "t")).filter_map(|t| t.text().map(str::to_string)).collect::<String>();
    section.root_element().children().filter(|n| named(n, "p")).skip(1).map(|p| (text(p), align(p.attribute("paraPrIDRef").unwrap()))).collect()
}

fn aligned(bytes: &[u8]) -> Vec<String> {
    saved(bytes).into_iter().map(|(_, align)| align).collect()
}

#[test]
fn every_alignment_is_read_and_an_unchanged_file_is_kept() {
    let (product, source) = (Product::new(), file());
    let artifact = product.open(&source).unwrap();
    let found: Vec<&str> = paragraphs(crate::body(&artifact).unwrap()).iter().map(|p| p.format.align.as_str()).collect();
    assert_eq!(found, ["justify", "left", "right", "center", "distribute", "distribute_space"]);
    assert_eq!(HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes, source);
}

/// Hangul 11 PDF for 가나 다라 at 10 pt: first/last pens at 85.03/500.25 pt for both modes,
/// second pen at 189.98 pt (배분) or 94.75 pt (나눔). The bundled face has a different natural advance.
#[test]
fn distribution_reaches_the_right_margin_on_the_last_line() {
    use designllm_contracts::{Primitive, RenderProfile, EMU_PER_INCH};
    let product = Product::new();
    let mut source = part(&file(), "Contents/section0.xml");
    for name in NAMES { source = source.replace(&format!("{name} 가나 다라"), "가나 다라"); }
    let layout = |text: &str| {
        let bytes = crate::character_spacing_tests::replace_part(&file(), "Contents/section0.xml", |_| source.replace("가나 다라", text));
        let artifact = product.open(&bytes).unwrap();
        HwpxEngine.layout(&artifact, &product.ctx()).unwrap()
    };
    let scene = layout("가나 다라");
    let page = &scene.pages[0];
    let lines: Vec<_> = page.primitives.iter().filter_map(|p| match p {
        Primitive::Text { text, origin, shaped, .. } if text == "가나 다라" => Some((origin, shaped)),
        _ => None,
    }).collect();
    let [_, (_, left), (right, _), _, (letters, spread), (words, spaced)] = lines[..] else { panic!("expected all six alignments") };
    let end = right.x + left.size.width;
    let extra = end - letters.x - left.size.width;
    assert!(extra > 0);
    for (origin, shaped) in [(letters, spread), (words, spaced)] {
        assert_eq!(origin.x + shaped.size.width, end);
        let last = shaped.glyphs.last().unwrap();
        assert_eq!(origin.x + last.position.x + last.advance_x, end);
    }
    for k in 0..5 {
        assert!((spread.caret_x[k] - left.caret_x[k] - extra * k as i64 / 4).abs() <= 1);
        assert_eq!(spaced.caret_x[k] - left.caret_x[k], if k > 2 { extra } else { 0 });
    }
    let ctx = product.ctx();
    let png = ctx.renderer.encode(&scene, "png", &RenderProfile::default(), ctx.assets).unwrap();
    let (width, _, pixels) = designllm_render::decode_image(&png.bytes).unwrap();
    let px = |v: i64| (v * 144 / EMU_PER_INCH) as usize;
    for origin in [letters, words] {
        assert!((px(origin.y) - 16..px(origin.y)).any(|y| (px(end) - 14..px(end)).any(|x| pixels[(y * width as usize + x) * 4] < 128)));
    }
    let single = layout("가나다라");
    let widths: Vec<_> = single.pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Text { text, shaped, .. } if text == "가나다라" => Some(shaped.size.width),
        _ => None,
    }).collect();
    assert_eq!(widths[4], spread.size.width);
    assert_eq!(widths[5], widths[1], "나눔 leaves a word without spaces intact");
}

/// Text edits, a split, a join and another spacing leave a distributed paragraph distributed.
#[test]
fn edits_keep_a_distributed_paragraph_distributed() {
    let (product, source) = (Product::new(), file());
    let edited = product.change(&source, |doc| {
        paragraphs(doc)[4..].iter().flat_map(|p| [
            Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 0 }, text: "새 ".into() },
            Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: ParagraphFormat { space_before: 127_000, ..p.format.clone() } },
            Operation::SplitParagraph { paragraph_id: p.id.clone(), offset: 2, new_paragraph_id: new_id() },
        ]).collect()
    }).unwrap();
    let found = saved(&edited);
    let found: Vec<(&str, &str)> = found[4..].iter().map(|(text, align)| (text.as_str(), align.as_str())).collect();
    assert_eq!(found, [("새 ", "DISTRIBUTE"), ("DISTRIBUTE 가나 다라", "DISTRIBUTE"), ("새 ", "DISTRIBUTE_SPACE"), ("DISTRIBUTE_SPACE 가나 다라", "DISTRIBUTE_SPACE")]);
    let artifact = product.open(&edited).unwrap();
    let doc = crate::body(&artifact).unwrap();
    assert!(paragraphs(doc)[4..].iter().all(|p| p.format.space_before == 127_000));
    let joined = product.change(&edited, |doc| vec![Operation::MergeParagraphs { paragraph_id: paragraphs(doc)[6].id.clone(), next_id: paragraphs(doc)[7].id.clone() }]).unwrap();
    assert_eq!(saved(&joined)[6], ("새 DISTRIBUTE_SPACE 가나 다라".into(), "DISTRIBUTE_SPACE".into()));
    dump("align_edited", &joined);
}

/// Both alignments can be set, given to a new paragraph, and taken away again.
#[test]
fn a_paragraph_is_distributed_and_put_back() {
    let (product, source) = (Product::new(), file());
    let set = |doc: &FlowDocument, at: usize, align: &str| {
        let p = paragraphs(doc)[at];
        Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: ParagraphFormat { align: align.into(), ..p.format.clone() } }
    };
    let changed = product.change(&source, |doc| {
        let mut ops: Vec<Operation> = SPREAD.iter().enumerate().map(|(at, align)| set(doc, at, align)).collect();
        ops.extend(SPREAD.iter().map(|align| {
            let block = Paragraph { id: new_id(), runs: vec![TextRun::new(new_id(), "새 문단 글")], style_ref: None, format: ParagraphFormat { align: (*align).into(), ..ParagraphFormat::default() } };
            Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 1, block: FlowBlock::Paragraph(block) }
        }));
        ops
    }).unwrap();
    assert_eq!(aligned(&changed), ["DISTRIBUTE_SPACE", "DISTRIBUTE", "DISTRIBUTE", "DISTRIBUTE_SPACE", "RIGHT", "CENTER", "DISTRIBUTE", "DISTRIBUTE_SPACE"]);
    dump("align_set", &changed);
    // The last of the changes to one paragraph counts.
    let back = product.change(&source, |doc| vec![set(doc, 0, "distribute_space"), set(doc, 0, "left"), set(doc, 5, "justify"), set(doc, 4, "distribute_space")]).unwrap();
    assert_eq!(aligned(&back), ["LEFT", "LEFT", "RIGHT", "CENTER", "DISTRIBUTE_SPACE", "JUSTIFY"]);
}

/// Writes a saved file for a look with Hangul (`office floating_edits --open`).
fn dump(name: &str, bytes: &[u8]) {
    if let Some(dir) = std::env::var_os("DLT_FLOAT_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwpx")), bytes).unwrap();
    }
}
