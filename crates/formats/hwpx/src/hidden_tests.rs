//! Footnotes and other hidden items of a paragraph keep their place in its text when the text is edited, saved and opened
//! again (bugs/hangul-footnote-position-shift.md). The inputs are the page story fixtures: `fn_mid-text` is
//! `P00 앞 글[1] 뒤 글 이어짐`, `fn_two-in-line` is `P00 앞[1] 가운데[2] 뒤`.
use std::path::Path;

use designllm_contracts::{EngineAdapter, FlowBlock, FlowDocument, Operation, StylePatch, TextRange, TextRun};
use roxmltree::Node;

use crate::hangul_axes::Product;
use crate::HwpxEngine;

const SECTION: &str = "Contents/section0.xml";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories").join(name)).unwrap()
}

/// The body paragraphs of a saved file as Hangul reads them: the text, `[id]` where a footnote stands (its `instId`), `|` for a
/// tab, `<` and `>` where a field begins and ends.
fn body(bytes: &[u8]) -> Vec<String> {
    let package = designllm_package::Package::open(bytes).unwrap();
    let source = std::str::from_utf8(package.part(SECTION).unwrap()).unwrap().to_string();
    let doc = roxmltree::Document::parse(&source).unwrap();
    let mut out = Vec::new();
    for p in doc.root_element().children().filter(|n| n.tag_name().name() == "p") {
        let mut text = String::new();
        for item in p.children().filter(|n| n.tag_name().name() == "run").flat_map(|run| run.children()) {
            read(item, &mut text);
        }
        out.push(text);
    }
    out
}

fn read(item: Node<'_, '_>, out: &mut String) {
    match item.tag_name().name() {
        "t" => item.children().for_each(|c| match c.tag_name().name() {
            "tab" => out.push('|'),
            _ => out.push_str(c.text().unwrap_or("")),
        }),
        "ctrl" => item.children().for_each(|c| match c.tag_name().name() {
            "footNote" => out.push_str(&format!("[{}]", c.attribute("instId").unwrap())),
            "fieldBegin" => out.push('<'),
            "fieldEnd" => out.push('>'),
            _ => {}
        }),
        _ => {}
    }
}

fn ids(doc: &FlowDocument) -> Vec<String> {
    let mut ids = Vec::new();
    designllm_flow::tree::for_each_paragraph(doc, |p| ids.push(p.id.clone()));
    ids
}

fn first_id(doc: &FlowDocument) -> String {
    ids(doc).swap_remove(0)
}

fn replace(id: &str, start: u32, end: u32, text: &str) -> Operation {
    Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: text.into() }
}

type Replacement<'a> = (u32, u32, &'a str);

/// Saves `source` with the edits, each a replacement in the first paragraph.
fn edited(product: &Product, source: &[u8], edits: &[Replacement<'_>]) -> Vec<u8> {
    product.change(source, |doc| {
        let id = first_id(doc);
        edits.iter().map(|(start, end, text)| replace(&id, *start, *end, text)).collect()
    }).unwrap()
}

#[test]
fn a_footnote_keeps_its_place_when_the_text_is_edited() {
    let product = Product::new();
    let source = fixture("fn_mid-text.hwpx");
    assert_eq!(body(&source)[0], "P00 앞 글[3106] 뒤 글 이어짐");
    let cases: &[(&[Replacement<'_>], &str)] = &[
        // Text before the note, after it, and at both ends.
        (&[(4, 5, "바로 앞의")], "P00 바로 앞의 글[3106] 뒤 글 이어짐"),
        (&[(8, 9, "다음")], "P00 앞 글[3106] 다음 글 이어짐"),
        (&[(0, 0, "가")], "가P00 앞 글[3106] 뒤 글 이어짐"),
        (&[(15, 15, " 끝")], "P00 앞 글[3106] 뒤 글 이어짐 끝"),
        // Text put in at the note goes after it.
        (&[(7, 7, "X")], "P00 앞 글[3106]X 뒤 글 이어짐"),
        // The text around the note goes.
        (&[(4, 10, "")], "P00 [3106]글 이어짐"),
        (&[(0, 15, "")], "[3106]"),
        // A replacement across the note: the note stays after as many characters of the new text.
        (&[(6, 9, "말씀은")], "P00 앞 말[3106]씀은 글 이어짐"),
        // Two edits on both sides, and an insertion that repeats the text before the note.
        (&[(0, 4, ""), (4, 5, "뒷")], "앞 글[3106] 뒷 글 이어짐"),
        (&[(4, 4, "앞 글")], "P00 앞 글앞 글[3106] 뒤 글 이어짐"),
    ];
    for (edits, wanted) in cases {
        let saved = edited(&product, &source, edits);
        assert_eq!(&body(&saved)[0], wanted, "{edits:?}");
        assert_eq!(body(&saved)[1], "P01 끝");
        // Opened again and edited again.
        let again = edited(&product, &saved, &[(0, 0, "다시 ")]);
        let wanted = if wanted.starts_with('[') { format!("{wanted}다시 ") } else { format!("다시 {wanted}") };
        assert_eq!(body(&again)[0], wanted, "{edits:?} again");
    }
}

type Change<'a> = &'a dyn Fn(&[String]) -> Operation;

/// Makes the changes one after another in the open document, each from the paragraph ids it has then, and saves once.
fn changed(product: &Product, source: &[u8], changes: &[Change<'_>]) -> Vec<u8> {
    let mut artifact = product.open(source).unwrap();
    for change in changes {
        let ids = ids(crate::body(&artifact).unwrap());
        artifact = HwpxEngine.prepare_change(&artifact, &[change(&ids)], &product.ctx()).unwrap().artifact;
    }
    let saved = HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes;
    let report = HwpxEngine.verify_saved(&artifact, &saved, &product.ctx()).unwrap();
    let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| &d.message).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    saved
}

fn split(id: &str, offset: u32) -> Operation {
    Operation::SplitParagraph { paragraph_id: id.into(), offset, new_paragraph_id: "new".into() }
}

fn join(first: &str, second: &str) -> Operation {
    Operation::MergeParagraphs { paragraph_id: first.into(), next_id: second.into() }
}

#[test]
fn a_footnote_follows_its_text_to_another_paragraph() {
    let product = Product::new();
    let source = fixture("fn_two-in-line.hwpx");
    // Enter between the notes, before both, at a note (it stays before the caret) and at the end.
    for (offset, first, second) in [
        (7, "P00 앞[3107] 가", "운데[3108] 뒤"),
        (2, "P0", "0 앞[3107] 가운데[3108] 뒤"),
        (5, "P00 앞[3107]", " 가운데[3108] 뒤"),
        (11, "P00 앞[3107] 가운데[3108] 뒤", ""),
    ] {
        let saved = changed(&product, &source, &[&|ids| split(&ids[0], offset)]);
        assert_eq!(body(&saved)[..2], [first, second], "Enter at {offset}");
        // Joined again before the save, the paragraph is the file's.
        let joined = changed(&product, &source, &[&|ids| split(&ids[0], offset), &|ids| join(&ids[0], &ids[1])]);
        assert_eq!(body(&joined)[0], body(&source)[0], "joined again after Enter at {offset}");
    }
    // Enter, an edit before each note, a join, and an edit of the joined text.
    let saved = changed(&product, &source, &[
        &|ids| split(&ids[0], 7),
        &|ids| replace(&ids[1], 0, 1, "우운"),
        &|ids| replace(&ids[0], 0, 4, ""),
        &|ids| join(&ids[0], &ids[1]),
        &|ids| replace(&ids[0], 0, 0, "맨 "),
    ]);
    assert_eq!(body(&saved)[0], "맨 앞[3107] 가우운데[3108] 뒤");
    // The first paragraph has no text left, only its note, so the join keeps the second one.
    let saved = changed(&product, &source, &[&|ids| split(&ids[0], 5), &|ids| replace(&ids[0], 0, 5, ""), &|ids| replace(&ids[1], 0, 1, "")]);
    assert_eq!(body(&saved)[..2], ["[3107]", "가운데[3108] 뒤"]);
}

#[test]
fn a_new_text_keeps_the_footnote_where_it_differs() {
    let product = Product::new();
    let source = fixture("fn_mid-text.hwpx");
    let saved = changed(&product, &source, &[&|ids| Operation::SetText { node_id: ids[0].clone(), text: "P00 저 앞 글 뒤 글 이어짐".into() }]);
    assert_eq!(body(&saved)[0], "P00 저 앞 글[3106] 뒤 글 이어짐");
}

/// `source` with `xml` in place of `text` in its section, which has it once.
fn with(source: &[u8], text: &str, xml: &str) -> Vec<u8> {
    let mut package = designllm_package::Package::open(source).unwrap();
    let section = std::str::from_utf8(package.part(SECTION).unwrap()).unwrap().to_string();
    assert_eq!(section.matches(text).count(), 1, "{text}");
    package.set_part(SECTION, section.replacen(text, xml, 1).into_bytes()).unwrap();
    package.encode().unwrap()
}

#[test]
fn a_field_keeps_the_text_it_covers() {
    let product = Product::new();
    let begin = r#"<hp:ctrl><hp:fieldBegin id="77" type="HYPERLINK" name="" editable="0" dirty="0" zorder="-1" fieldid="78"/></hp:ctrl>"#;
    let end = r#"<hp:ctrl><hp:fieldEnd beginIDRef="77" fieldid="78"/></hp:ctrl>"#;
    let source = with(&fixture("fn_mid-text.hwpx"), " 뒤 글 이어짐", &format!(" 뒤 </hp:t>{begin}<hp:t>글</hp:t>{end}<hp:t> 이어<hp:tab width=\"4000\" leader=\"0\" type=\"1\"/>짐"));
    assert_eq!(body(&source)[0], "P00 앞 글[3106] 뒤 <글> 이어|짐");
    for (edit, wanted) in [
        ((4, 5, "그"), "P00 그 글[3106] 뒤 <글> 이어|짐"),
        ((10, 11, "링크"), "P00 앞 글[3106] 뒤 <링크> 이어|짐"),
        ((15, 16, "."), "P00 앞 글[3106] 뒤 <글> 이어|."),
    ] {
        assert_eq!(body(&edited(&product, &source, &[edit]))[0], wanted, "{edit:?}");
    }
    let saved = changed(&product, &source, &[&|ids| split(&ids[0], 9)]);
    assert_eq!(body(&saved)[..2], ["P00 앞 글[3106] 뒤", " <글> 이어|짐"]);
}

/// A paragraph put before the first one takes the section setup and the columns from it; the other controls stay with their text.
#[test]
fn controls_stay_when_a_paragraph_comes_first() {
    let product = Product::new();
    let controls = r#"<hp:ctrl><hp:pageNum pos="NONE" formatType="IDEOGRAPH" sideChar="-"/></hp:ctrl><hp:ctrl><hp:newNum num="1" numType="PAGE"/></hp:ctrl>"#;
    let source = with(&fixture("fn_mid-text.hwpx"), " 뒤 글 이어짐", &format!(" 뒤 </hp:t>{controls}<hp:t>글 이어짐"));
    let saved = product.change(&source, |doc| {
        let section = &doc.sections[0];
        let Some(FlowBlock::Paragraph(like)) = section.blocks.first() else { unreachable!() };
        let mut new = like.clone();
        new.id = "new".into();
        new.runs = vec![TextRun { id: "new-run".into(), text: "처음".into(), style: Default::default(), protected: false }];
        vec![Operation::InsertFlowBlock { section_id: section.id.clone(), index: 0, block: FlowBlock::Paragraph(new) }]
    }).unwrap();
    assert_eq!(body(&saved)[..2], ["처음", "P00 앞 글[3106] 뒤 글 이어짐"]);
}

/// The `charPrIDRef` of the `hp:run` that holds the first footnote, and those of the runs with text, in the first paragraph.
fn shapes(bytes: &[u8]) -> (String, Vec<String>) {
    let package = designllm_package::Package::open(bytes).unwrap();
    let source = std::str::from_utf8(package.part(SECTION).unwrap()).unwrap().to_string();
    let doc = roxmltree::Document::parse(&source).unwrap();
    let p = doc.root_element().children().find(|n| n.tag_name().name() == "p").unwrap();
    let runs = || p.children().filter(|n| n.tag_name().name() == "run");
    let shape = |run: Node<'_, '_>| run.attribute("charPrIDRef").unwrap().to_string();
    let note = runs().find(|run| run.children().flat_map(|c| c.children()).any(|c| c.tag_name().name() == "footNote")).unwrap();
    (shape(note), runs().filter(|run| run.children().any(|c| c.tag_name().name() == "t")).map(shape).collect())
}

#[test]
fn a_footnote_takes_the_shape_of_the_text_around_it() {
    let product = Product::new();
    let source = fixture("fn_mid-text.hwpx");
    let (own, _) = shapes(&source);
    let bold = |start, end| move |ids: &[String]| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: ids[0].clone(), start, end },
        patch: StylePatch { bold: Some(true), ..StylePatch::default() },
    };
    // The text on both sides of the note gets bold, and the note with it.
    let saved = changed(&product, &source, &[&bold(4, 10)]);
    let (note, texts) = shapes(&saved);
    assert_eq!(body(&saved)[0], "P00 앞 글[3106] 뒤 글 이어짐");
    assert_ne!(note, own);
    assert!(texts.contains(&note) && texts.contains(&own), "{note} {texts:?}");
    // The text on one side only: the note keeps its shape.
    let saved = changed(&product, &source, &[&bold(4, 7)]);
    assert_eq!(body(&saved)[0], "P00 앞 글[3106] 뒤 글 이어짐");
    assert_eq!(shapes(&saved).0, own);
}

#[test]
fn an_edited_document_shows_the_footnote_where_the_save_writes_it() {
    let product = Product::new();
    let source = fixture("fn_mid-text.hwpx");
    let package = crate::package::open(&source).unwrap();
    let loaded = crate::doc::load_package(&package, product.ctx().assets).unwrap();
    let mut artifact = product.open(&source).unwrap();
    for (edit, wanted) in [((4, 5, "바로 앞의"), 11), ((0, 1, ""), 10), ((10, 12, ""), 10)] {
        let id = first_id(crate::body(&artifact).unwrap());
        artifact = HwpxEngine.prepare_change(&artifact, &[replace(&id, edit.0, edit.1, edit.2)], &product.ctx()).unwrap().artifact;
        let read = crate::stories::read(&package, &loaded, crate::body(&artifact).unwrap(), &crate::native_lines(&artifact).unwrap()).unwrap();
        let notes: Vec<u32> = read.stories.sections[0].controls.iter().filter(|c| c.block == id && c.offset > 0).map(|c| c.offset).collect();
        assert_eq!(notes, [wanted], "{edit:?}");
    }
}

#[test]
fn two_footnotes_keep_their_places() {
    let product = Product::new();
    let source = fixture("fn_two-in-line.hwpx");
    assert_eq!(body(&source)[0], "P00 앞[3107] 가운데[3108] 뒤");
    let saved = edited(&product, &source, &[(6, 9, "중간 글")]);
    assert_eq!(body(&saved)[0], "P00 앞[3107] 중간 글[3108] 뒤");
}

/// The content of each body paragraph of a saved file in order: its text, and `{name}` for every other element.
fn contents(bytes: &[u8]) -> Vec<String> {
    fn content(item: Node<'_, '_>, out: &mut String) {
        match item.tag_name().name() {
            "t" => item.children().for_each(|c| if c.is_text() { out.push_str(c.text().unwrap_or("")) } else { content(c, out) }),
            "ctrl" => item.children().filter(|c| c.is_element()).for_each(|c| content(c, out)),
            name if !name.is_empty() => out.push_str(&format!("{{{name}}}")),
            _ => {}
        }
    }
    let package = designllm_package::Package::open(bytes).unwrap();
    let mut out = Vec::new();
    for part in crate::package::section_parts(&package) {
        let source = std::str::from_utf8(package.part(&part).unwrap()).unwrap().to_string();
        let doc = roxmltree::Document::parse(&source).unwrap();
        for p in doc.root_element().children().filter(|n| n.tag_name().name() == "p") {
            let mut text = String::new();
            p.children().filter(|n| n.tag_name().name() == "run").flat_map(|run| run.children()).for_each(|item| content(item, &mut text));
            out.push(text);
        }
    }
    out
}

/// Every body paragraph with a hidden item in the files under `DLT_HCORPUS_IN` gets text at its start and its end; the saved
/// file has everything else in the order of the source.
#[test]
#[ignore = "real-world files; needs DLT_HCORPUS_IN"]
fn hidden_items_of_real_files_keep_their_places() {
    fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if entry.is_dir() {
                files(&entry, out);
            } else if entry.extension().is_some_and(|e| e == "hwpx") {
                out.push(entry);
            }
        }
    }
    let (mut paths, product) = (Vec::new(), Product::new());
    files(Path::new(&std::env::var_os("DLT_HCORPUS_IN").expect("DLT_HCORPUS_IN")), &mut paths);
    paths.sort();
    let (mut paragraphs, mut items, mut refused, mut wrong) = (0, 0, Vec::new(), Vec::new());
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let source = std::fs::read(path).unwrap();
        let Ok(package) = crate::package::open(&source) else { continue };
        let Ok(loaded) = crate::doc::load_package(&package, product.ctx().assets) else { continue };
        let mut ops = Vec::new();
        for block in loaded.sections.iter().flat_map(|s| &s.blocks) {
            let crate::section::PBlock::Para(p) = block else { continue };
            let hidden = crate::hidden::items(p).filter(|h| !h.head).count();
            if hidden == 0 || p.regen_locked {
                continue;
            }
            let end = designllm_flow::grapheme_count(&crate::section::flow_paragraph(p));
            ops.push(replace(&p.id, end, end, "\u{E001}"));
            ops.push(replace(&p.id, 0, 0, "\u{E000}"));
            paragraphs += 1;
            items += hidden;
        }
        if ops.is_empty() {
            continue;
        }
        match product.change(&source, |_| ops) {
            Ok(saved) => {
                let after: Vec<String> = contents(&saved).iter().map(|text| text.replace(['\u{E000}', '\u{E001}'], "")).collect();
                if let Some((a, b)) = contents(&source).iter().zip(&after).find(|(a, b)| a != b) {
                    wrong.push(format!("{name}: {a:.200} -> {b:.200}"));
                }
            }
            Err(error) => refused.push(format!("{name}: {error:.300}")),
        }
    }
    eprintln!("{} files, {paragraphs} paragraphs, {items} hidden items\nrefused {}:\n{}\nwrong {}:\n{}", paths.len(), refused.len(), refused.join("\n"), wrong.len(), wrong.join("\n"));
    assert!(wrong.is_empty() && paragraphs > 0);
}
