//! 자간 (character spacing) of HWPX runs: read per language class from `hh:charPr/hh:spacing`, kept on save, and refused
//! when an operation sets a value the character shapes do not have (record 490).

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use designllm_contracts::{
    new_id, sha256, AssetRef, AssetStore, DltError, DltResult, ErrorCode, FlowBlock, FlowDocument, Operation, Paragraph, Style,
    StylePatch, TextRange, TextRun,
};

use crate::doc;
use crate::ops::{prepare, ChangeInputs, NativeLines};
use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
use crate::verify::verify;

/// `hh:spacing` of the blank package's charPr 0, the shape every new text takes.
const BLANK_SPACING: &str = r#"<hh:spacing hangul="0" latin="0" hanja="0" japanese="0" other="0" symbol="0" user="0"/>"#;

struct NoAssets;

impl AssetStore for NoAssets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        Ok(AssetRef { sha256: sha256(bytes), mime: mime.to_string(), bytes: bytes.len() as u64 })
    }
    fn read(&self, _asset: &AssetRef) -> DltResult<Vec<u8>> {
        Err(DltError::new(ErrorCode::NotFound, "no asset"))
    }
    fn lookup(&self, _hash: &str) -> DltResult<AssetRef> {
        Err(DltError::new(ErrorCode::NotFound, "no asset"))
    }
}

/// The blank package whose charPr 0 has the given spacings of the Hangul, Latin and Hanja classes, in percent.
fn spaced_blank(hangul: i64, latin: i64, hanja: i64) -> Vec<u8> {
    let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
    let spacing = format!(r#"<hh:spacing hangul="{hangul}" latin="{latin}" hanja="{hanja}" japanese="0" other="0" symbol="0" user="0"/>"#);
    assert!(blank_has_spacing(&blank), "the blank package has the spacing element to change");
    replace_part(&blank, "Contents/header.xml", |xml| xml.replacen(BLANK_SPACING, &spacing, 1))
}

fn blank_has_spacing(blank: &[u8]) -> bool {
    header_xml(blank).contains(BLANK_SPACING)
}

pub(crate) fn header_xml(bytes: &[u8]) -> String {
    let package = designllm_package::Package::open(bytes).expect("a package");
    String::from_utf8(package.part("Contents/header.xml").expect("header").to_vec()).expect("UTF-8")
}

/// Replaces the text of one part of a package, keeping the other entries.
pub(crate) fn replace_part(bytes: &[u8], name: &str, edit: impl Fn(String) -> String) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).expect("entry");
        let (entry_name, method) = (entry.name().expect("name").to_string(), entry.compression());
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut data).expect("read");
        if entry_name == name {
            data = edit(String::from_utf8(data).expect("UTF-8")).into_bytes();
        }
        out.start_file(entry_name, zip::write::SimpleFileOptions::default().compression_method(method)).expect("start");
        out.write_all(&data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

/// Applies `operations` to `body` as a change does, saves and verifies the result. A blocking verification is an error.
fn save_body(source: &[u8], body: FlowDocument, operations: &[Operation]) -> DltResult<Vec<u8>> {
    let (_, loaded) = doc::load_bytes(source, &NoAssets)?;
    let removable = HashSet::new();
    let locked = HashSet::new();
    let mut source_blocks = HashSet::new();
    designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
        source_blocks.insert(p.id.clone());
    });
    let inputs = ChangeInputs { assets: &NoAssets, figure_links: &[], locked_paragraphs: &locked, source_blocks: &source_blocks, removable_objects: &removable, loaded: &loaded };
    let mut lines = NativeLines::new();
    let prepared = prepare(&body, operations, &inputs, &mut lines)?;
    let written = crate::writer::encode(source.to_vec(), &prepared.body, &lines, &NoAssets, &BTreeMap::new())?;
    let report = verify(&prepared.body, &lines, source, &written.bytes, &NoAssets, &[]);
    let blocking: Vec<String> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).collect();
    if !blocking.is_empty() {
        return Err(DltError::invalid(blocking.join("; ")));
    }
    Ok(written.bytes)
}

/// [`save_body`] on the document the source file reads as.
fn save(source: &[u8], operations: impl FnOnce(&FlowDocument) -> Vec<Operation>) -> DltResult<Vec<u8>> {
    let (_, loaded) = doc::load_bytes(source, &NoAssets)?;
    let ops = operations(&loaded.flow);
    save_body(source, loaded.flow, &ops)
}

fn paragraphs(bytes: &[u8]) -> Vec<Paragraph> {
    let (_, loaded) = doc::load_bytes(bytes, &NoAssets).expect("the saved file reads");
    loaded.flow.sections[0].blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.clone()), _ => None }).collect()
}

fn first_paragraph(doc: &FlowDocument) -> Paragraph {
    doc.sections[0].blocks.iter().find_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.clone()), _ => None }).expect("a paragraph")
}

/// `가가`, `AA` and `漢` as three paragraphs, every run in charPr 0 with spacings -10 (Hangul), 5 (Latin) and 20 (Hanja).
fn three_classes() -> Vec<u8> {
    let source = spaced_blank(-10, 5, 20);
    save(&source, |doc| {
        let p = first_paragraph(doc).id;
        let second = designllm_contracts::new_id();
        let third = designllm_contracts::new_id();
        vec![
            Operation::ReplaceText { range: TextRange { paragraph_id: p.clone(), start: 0, end: 0 }, text: "가가AA漢".into() },
            Operation::SplitParagraph { paragraph_id: p, offset: 2, new_paragraph_id: second.clone() },
            Operation::SplitParagraph { paragraph_id: second, offset: 2, new_paragraph_id: third },
        ]
    })
    .expect("three paragraphs")
}

/// The letter spacing of a run of `size` that the charPr spacing `percent` gives it.
fn letter(size: i64, percent: i64) -> Option<i64> {
    Some(size * percent / 100)
}

#[test]
fn spacing_is_read_per_language_class() {
    let saved = three_classes();
    let paragraphs = paragraphs(&saved);
    let texts: Vec<String> = paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts, ["가가", "AA", "漢"]);
    let size = paragraphs[0].runs[0].style.font_size;
    let spacings: Vec<Option<i64>> = paragraphs.iter().map(|p| p.runs[0].style.letter_spacing).collect();
    assert_eq!(spacings, [letter(size, -10), letter(size, 5), letter(size, 20)]);
}

#[test]
fn a_run_without_spacing_has_no_letter_spacing() {
    let source = spaced_blank(0, 0, 0);
    let saved = save(&source, |doc| {
        let p = first_paragraph(doc).id;
        vec![Operation::ReplaceText { range: TextRange { paragraph_id: p, start: 0, end: 0 }, text: "가A".into() }]
    })
    .expect("the text");
    assert!(paragraphs(&saved).iter().flat_map(|p| &p.runs).all(|r| r.style.letter_spacing.is_none()));
}

#[test]
fn an_unedited_save_keeps_the_character_shape_with_its_spacing() {
    let saved = save(&three_classes(), |_| Vec::new()).expect("the unedited save");
    assert!(header_xml(&saved).contains(r#"<hh:spacing hangul="-10" latin="5" hanja="20""#), "charPr 0 keeps its spacing");
    let spacings: Vec<Option<i64>> = paragraphs(&saved).iter().map(|p| p.runs[0].style.letter_spacing).collect();
    let size = paragraphs(&saved)[0].runs[0].style.font_size;
    assert_eq!(spacings, [letter(size, -10), letter(size, 5), letter(size, 20)]);
}

#[test]
fn a_text_edit_that_changes_the_language_class_keeps_the_shape() {
    let saved = three_classes();
    let edited = save(&saved, |doc| {
        let aa = doc.sections[0].blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.clone()), _ => None }).nth(1).expect("AA");
        vec![Operation::ReplaceText { range: TextRange { paragraph_id: aa.id, start: 0, end: 2 }, text: "나다".into() }]
    })
    .expect("the edit");
    let texts: Vec<String> = paragraphs(&edited).iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts, ["가가", "나다", "漢"]);
    assert!(header_xml(&edited).contains(r#"<hh:spacing hangul="-10" latin="5" hanja="20""#));
}

#[test]
fn a_new_paragraph_equal_to_its_neighbour_gets_its_character_shape() {
    let saved = three_classes();
    let edited = save(&saved, |doc| {
        let neighbour = first_paragraph(doc);
        let style: Style = neighbour.runs[0].style.clone();
        let block = Paragraph { id: new_id(), runs: vec![TextRun { id: new_id(), style, ..TextRun::new(String::new(), "나나") }], ..neighbour };
        vec![Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 1, block: FlowBlock::Paragraph(block) }]
    })
    .expect("the new paragraph");
    let after = paragraphs(&edited);
    let texts: Vec<String> = after.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts, ["가가", "나나", "AA", "漢"]);
    let size = after[0].runs[0].style.font_size;
    assert_eq!(after[1].runs[0].style.letter_spacing, letter(size, -10));
}

#[test]
fn a_range_sets_and_clears_spacing_but_an_insertion_with_unknown_spacing_is_refused() {
    let saved = three_classes();
    let set = |source: &[u8], patch| save(source, |doc| {
        let p = first_paragraph(doc).id;
        vec![Operation::SetTextStyleRange { range: TextRange { paragraph_id: p, start: 0, end: 2 }, patch }]
    }).unwrap();
    let changed = set(&saved, StylePatch { letter_spacing: Some(12_700), ..Default::default() });
    let run = &paragraphs(&changed)[0].runs[0];
    assert_eq!(run.style.letter_spacing, Some(12_700));
    assert_eq!(run.style.shaping.unwrap().char_spacing_percent, Some([10; 7]));
    let reset = set(&changed, StylePatch { clear: [designllm_contracts::StyleField::LetterSpacing].into(), ..Default::default() });
    assert_eq!(paragraphs(&reset)[0].runs[0].style.letter_spacing, None);

    let refused = save(&saved, |doc| {
        let mut block = first_paragraph(doc);
        block.id = new_id();
        block.runs = vec![TextRun { id: new_id(), style: Style { letter_spacing: Some(12_345), ..block.runs[0].style.clone() }, ..TextRun::new(String::new(), "나") }];
        vec![Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 1, block: FlowBlock::Paragraph(block) }]
    })
    .expect_err("a value no character shape has");
    assert!(refused.message.contains("character spacing"), "{}", refused.message);
}

#[test]
fn a_session_saved_before_the_spacing_was_read_opens_and_saves() {
    let saved = three_classes();
    let (_, loaded) = doc::load_bytes(&saved, &NoAssets).expect("the file");
    // The stored model of an older session has no letter spacing in its styles.
    let mut value = serde_json::to_value(&loaded.flow).expect("JSON");
    strip_letter_spacing(&mut value);
    let old: FlowDocument = serde_json::from_value(value).expect("the old model");
    let p = first_paragraph(&old).id;
    let ops = vec![Operation::ReplaceText { range: TextRange { paragraph_id: p, start: 0, end: 2 }, text: "나다".into() }];
    let edited = save_body(&saved, old, &ops).expect("the old session saves");
    let texts: Vec<String> = paragraphs(&edited).iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts[0], "나다");
    assert!(header_xml(&edited).contains(r#"<hh:spacing hangul="-10" latin="5" hanja="20""#));
}

fn strip_letter_spacing(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("letter_spacing");
            map.values_mut().for_each(strip_letter_spacing);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_letter_spacing),
        _ => {}
    }
}
