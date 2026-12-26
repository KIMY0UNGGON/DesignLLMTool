//! Edits in documents that Hangul saved: what the edit does not touch keeps its record bytes, and the save check accepts
//! what the edit changes (record 489).
use std::io::{Cursor, Write};

use designllm_contracts::{Artifact, EngineAdapter, FlowBlock, Operation, Paragraph, ParagraphFormat, ParagraphList, Primitive, Style, StylePatch, TextBaseline, TextListKind, TextRange, TextRun};

use crate::inspect::{self, Hwp5, Record};
use crate::paragraph_keys_tests::{flow, Product};
use crate::table_edit;

/// Saved by Hangul 11.0.0.9083: a letter with a table of three rows and columns.
pub(crate) const LETTER: &[u8] = include_bytes!("../tests/fixtures/hangul_letter_table.hwp");
/// Saved by Hangul 11.0.0.9083: a bookmark, hyperlinks and a table over two pages.
const LINKS: &[u8] = include_bytes!("../tests/fixtures/hangul_links_long_table.hwp");

pub(crate) const SECTION: &str = "/BodyText/Section0";

pub(crate) fn records(file: &Hwp5) -> &[Record] {
    &file.records[SECTION]
}

pub(crate) fn append(paragraph: &Paragraph, text: &str) -> Operation {
    let end = designllm_flow::LogicalParagraph::new(paragraph).graphemes.len() as u32;
    Operation::ReplaceText { range: TextRange { paragraph_id: paragraph.id.clone(), start: end, end }, text: text.into() }
}

pub(crate) fn first_paragraph(artifact: &Artifact) -> &Paragraph {
    flow(artifact).sections[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            FlowBlock::Paragraph(p) if p.runs.iter().any(|r| !r.protected && !r.text.trim().is_empty()) => Some(p),
            _ => None,
        })
        .expect("a paragraph with text")
}

pub(crate) fn first_cell_paragraph(artifact: &Artifact) -> &Paragraph {
    flow(artifact).sections[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            FlowBlock::Table(t) => t.rows[0][0].blocks.iter().find_map(|b| match b {
                FlowBlock::Paragraph(p) => Some(p),
                _ => None,
            }),
            _ => None,
        })
        .expect("a cell with a paragraph")
}

/// The width and height of the first table.
fn table_size(file: &Hwp5) -> (u32, u32) {
    let table = records(file).iter().find(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b" lbt")).expect("table");
    let at = |i: usize| u32::from_le_bytes(table.payload[i..i + 4].try_into().unwrap());
    (at(16), at(20))
}

/// The save check took the height of the table for a change that no edit made.
#[test]
fn cell_text_that_takes_another_line_makes_the_table_higher() {
    let product = Product::new();
    let artifact = product.open(LETTER);
    let edit = append(first_cell_paragraph(&artifact), " 셀 너비보다 긴 글을 덧붙인다");
    let saved = product.save(&product.apply(&artifact, vec![edit]).unwrap());
    let (before, after) = (table_size(&inspect::open(LETTER).unwrap()), table_size(&inspect::open(&saved).unwrap()));
    assert_eq!(before.0, after.0, "width");
    assert!(after.1 > before.1, "height {} -> {}", before.1, after.1);
}

/// rhwp writes other data after the end mark of a field than Hangul does.
#[test]
fn fields_of_untouched_paragraphs_keep_their_bytes() {
    let product = Product::new();
    let artifact = product.open(LINKS);
    let saved = product.save(&product.apply(&artifact, vec![append(first_paragraph(&artifact), " 덧붙임")]).unwrap());
    let (original, saved) = (inspect::open(LINKS).unwrap(), inspect::open(&saved).unwrap());
    let fields = |file: &Hwp5| -> Vec<Vec<u8>> {
        records(file).iter().filter(|r| r.tag == inspect::TAG_PARA_TEXT && r.payload.chunks_exact(2).any(|c| c == [4, 0])).map(|r| r.payload.clone()).collect()
    };
    assert!(!fields(&original).is_empty(), "premise: the file has a field");
    assert_eq!(fields(&saved), fields(&original));
}

/// `LETTER` with `change` applied to every record `tag` of the stream `path`.
fn changed(path: &str, tag: u16, mut change: impl FnMut(&mut Vec<u8>)) -> Vec<u8> {
    let mut file = inspect::open(LETTER).unwrap();
    file.records.get_mut(path).unwrap().iter_mut().filter(|r| r.tag == tag).for_each(|r| change(&mut r.payload));
    let stream = table_edit::encode(&file.records[path], file.header.compressed()).unwrap();
    let mut package = cfb::CompoundFile::open(Cursor::new(LETTER.to_vec())).unwrap();
    package.create_stream(path).unwrap().write_all(&stream).unwrap();
    package.flush().unwrap();
    package.into_inner().into_inner()
}

/// What rhwp does not know in a paragraph that no edit touched, here six bytes after the known part of the table's header, is
/// kept; the save was refused.
#[test]
fn untouched_paragraphs_keep_records_that_rhwp_writes_differently() {
    let unknown = |header: &[u8]| header.starts_with(b" lbt") && header.ends_with(b"unread");
    let source = changed(SECTION, inspect::TAG_CTRL_HEADER, |header| if header.starts_with(b" lbt") { header.extend(b"unread") });
    let product = Product::new();
    let artifact = product.open(&source);
    let saved = product.save(&product.apply(&artifact, vec![append(first_paragraph(&artifact), " 덧붙임")]).unwrap());
    let subtree = |bytes: &[u8]| -> Vec<Record> {
        let file = inspect::open(bytes).unwrap();
        let start = records(&file).iter().position(|r| r.tag == inspect::TAG_CTRL_HEADER && unknown(&r.payload)).expect("the table");
        let level = records(&file)[start].level;
        let end = records(&file)[start + 1..].iter().position(|r| r.level <= level).map_or(records(&file).len(), |n| start + 1 + n);
        records(&file)[start..end].to_vec()
    };
    assert_eq!(subtree(&saved), subtree(&source));
}

/// A document with character spacing (자간) was neither drawn nor stored nor saved (record 490).
#[test]
fn text_with_character_spacing_is_drawn_and_saved() {
    // Bytes 21..28 of a character shape are the spacings of the seven language classes, in percent.
    let source = changed("/DocInfo", inspect::TAG_CHAR_SHAPE, |shape| shape[21..28].fill(-10i8 as u8));
    let product = Product::new();
    let artifact = product.open(&source);
    let run = |a: &Artifact| first_paragraph(a).runs.iter().find(|r| !r.text.trim().is_empty()).unwrap().style.clone();
    assert_eq!(run(&artifact).letter_spacing, Some(-run(&artifact).font_size / 10));
    product.engine.persisted_features(&artifact).expect("the document is stored");
    // The distance from the first character of the document to the second.
    let advance = |bytes: &[u8]| {
        let scene = product.engine.layout(&product.open(bytes), &product.ctx()).expect("the document is drawn");
        let rects = &scene.pages[0].source_map.iter().find(|r| r.grapheme_rects.len() > 1).expect("a line of text").grapheme_rects;
        rects[1].x - rects[0].x
    };
    // The class percent is of the character's own advance, not of the font size (docs/office/hangul-character-shape-model.md §자간).
    let own = advance(LETTER);
    let narrower = own - advance(&source);
    assert!((narrower - own / 10).abs() <= 2, "each character is 10 % of its own advance narrower: {narrower} of {own}");
    let saved = product.save(&product.apply(&artifact, vec![append(first_paragraph(&artifact), " 덧붙임")]).unwrap());
    let shapes = |bytes: &[u8]| -> Vec<Vec<u8>> {
        inspect::open(bytes).unwrap().records["/DocInfo"].iter().filter(|r| r.tag == inspect::TAG_CHAR_SHAPE).map(|r| r.payload[21..28].to_vec()).collect()
    };
    assert_eq!(shapes(&saved), shapes(&source));
    assert_eq!(run(&product.open(&saved)).letter_spacing, run(&artifact).letter_spacing);
}

/// Some files have a bit in the control mask of a paragraph without its control character. rhwp drops it.
#[test]
fn control_masks_of_paragraphs_with_the_same_controls_are_kept() {
    let mut marked = 0;
    let source = changed(SECTION, inspect::TAG_PARA_HEADER, |header| {
        marked += u32::from(header[5] & 0x08 == 0);
        header[5] |= 0x08;
    });
    assert!(marked > 5, "premise: body and cell paragraphs without an object");

    let product = Product::new();
    let artifact = product.open(&source);
    let edits = vec![append(first_paragraph(&artifact), " 덧붙임"), append(first_cell_paragraph(&artifact), " 1")];
    let saved = product.save(&product.apply(&artifact, edits).unwrap());
    let masks = |bytes: &[u8]| -> Vec<Vec<u8>> {
        records(&inspect::open(bytes).unwrap()).iter().filter(|r| r.tag == inspect::TAG_PARA_HEADER).map(|r| r.payload[4..8].to_vec()).collect()
    };
    assert_eq!(masks(&saved), masks(&source));
}

/// A new paragraph after `like` with its style and format, and runs of the given text and style.
fn insert_after(artifact: &Artifact, like: &Paragraph, style_ref: Option<&str>, runs: &[(&str, Style)]) -> Operation {
    let section = &flow(artifact).sections[0];
    let index = section.blocks.iter().position(|b| matches!(b, FlowBlock::Paragraph(p) if p.id == like.id)).unwrap() as u32 + 1;
    let runs = runs.iter().enumerate().map(|(i, (text, style))| TextRun { style: style.clone(), ..TextRun::new(format!("new-{i}"), *text) }).collect();
    let block = Paragraph { id: "new".into(), runs, style_ref: style_ref.map(String::from), format: like.format.clone() };
    Operation::InsertFlowBlock { section_id: section.id.clone(), index, block: FlowBlock::Paragraph(block) }
}

#[test]
fn inserting_a_paragraph_saves_the_same_bytes_after_a_cold_replay() {
    let product = Product::new();
    let artifact = product.open(include_bytes!("../tests/fixtures/hello_world.hwp"));
    let like = first_paragraph(&artifact);
    let op = insert_after(&artifact, like, None, &[("new text", like.runs[0].style.clone())]);
    let changed = product.apply(&artifact, vec![op]).unwrap();
    let saved = product.save(&changed);
    let replay = crate::HwpEngine::default().encode_native(&changed, &product.ctx()).unwrap();
    assert!(saved == replay.bytes);
}

/// The paragraph after the first one with text, in the saved and reopened document.
fn inserted(product: &Product, artifact: &Artifact, operation: Operation) -> Paragraph {
    let saved = product.save(&product.apply(artifact, vec![operation]).unwrap());
    let opened = product.open(&saved);
    let section = &flow(&opened).sections[0];
    let first = section.blocks.iter().position(|b| matches!(b, FlowBlock::Paragraph(p) if p.id == first_paragraph(&opened).id)).unwrap();
    let FlowBlock::Paragraph(p) = &section.blocks[first + 1] else { panic!("no paragraph was inserted") };
    p.clone()
}

/// The run style and format of the paragraph above, with or without its style name, were refused when they were direct
/// formatting (record 491).
#[test]
fn a_new_paragraph_like_the_one_above_is_written() {
    let source = changed("/DocInfo", inspect::TAG_CHAR_SHAPE, |shape| shape[21..28].fill(-10i8 as u8));
    let product = Product::new();
    for source in [LETTER, &source] {
        let artifact = product.open(source);
        let patch = StylePatch { font_size: Some(19 * 12_700), color: Some("#C00000".into()), bold: Some(true), ..Default::default() };
        let like = first_paragraph(&artifact);
        let range = TextRange { paragraph_id: like.id.clone(), start: 0, end: 2 };
        let artifact = product.apply(&artifact, vec![Operation::SetTextStyleRange { range, patch }]).unwrap();
        let like = first_paragraph(&artifact);
        assert!(like.style_ref.is_some() && like.runs.len() > 1, "premise: a style, and direct formatting on a part");
        for style in [&like.runs[0].style, &like.runs.last().unwrap().style] {
            for style_ref in [None, like.style_ref.as_deref()] {
                let new = inserted(&product, &artifact, insert_after(&artifact, like, style_ref, &[("새 문단", style.clone())]));
                assert_eq!((&new.runs[0].style, &new.format.align, &new.style_ref), (style, &like.format.align, &like.style_ref));
            }
        }
    }
}

/// Each run of a new paragraph keeps the values that HWP text styling can set; other values are refused by name.
#[test]
fn the_runs_of_a_new_paragraph_keep_their_own_format() {
    let product = Product::new();
    let artifact = product.open(LETTER);
    let like = first_paragraph(&artifact);
    let plain = like.runs[0].style.clone();
    let marked = Style { font_size: 20 * 12_700, color: "#0000FF".into(), italic: true, underline: Some(true), baseline: Some(TextBaseline::Superscript), ..plain.clone() };
    let new = inserted(&product, &artifact, insert_after(&artifact, like, like.style_ref.as_deref(), &[("앞 ", plain.clone()), ("가운데", marked.clone()), (" 뒤", plain.clone())]));
    let runs: Vec<(&str, &Style)> = new.runs.iter().map(|r| (r.text.as_str(), &r.style)).collect();
    assert_eq!(runs, [("앞 ", &plain), ("가운데", &marked), (" 뒤", &plain)]);
    for (style, text, name) in [
        (Style { letter_spacing: Some(12_700), ..plain.clone() }, "글", "style.letter_spacing"),
        (Style { fill: "#FFFF00".into(), ..plain.clone() }, "글", "style.fill"),
        (marked, "", "style.font_size"),
    ] {
        let error = product.apply(&artifact, vec![insert_after(&artifact, like, None, &[(text, style)])]).err().expect("refused");
        assert!(error.message.contains(name), "{}", error.message);
    }
}

/// The save writes the original records of an untouched paragraph back (record 489). A list edit touches its paragraph: the
/// body one, and the table that holds the cell of the other. The cell's number follows the body's, which changes last.
#[test]
fn a_list_set_in_the_body_and_in_an_existing_cell_is_saved() {
    let product = Product::new();
    let artifact = product.open(LETTER);
    let numbered = |p: &Paragraph, level| Operation::SetParagraphFormat {
        paragraph_id: p.id.clone(),
        format: ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Numbered, level, marker: None }), ..p.format.clone() },
    };
    let drawn = |bytes: &[u8]| -> Vec<String> {
        let scene = product.engine.layout(&product.open(bytes), &product.ctx()).unwrap();
        let markers = scene.pages.iter().flat_map(|page| &page.primitives).filter_map(|item| match item {
            Primitive::Text { node_id, text, .. } if node_id.ends_with("#marker") => Some(text.clone()),
            _ => None,
        });
        markers.collect()
    };
    let one = product.apply(&artifact, vec![numbered(first_cell_paragraph(&artifact), 0)]).unwrap();
    let saved = product.save(&one);
    assert_eq!(drawn(&saved), ["1."]);
    let reopened = product.open(&saved);
    let two = product.apply(&reopened, vec![numbered(first_paragraph(&reopened), 0)]).unwrap();
    let saved = product.save(&two);
    assert_eq!(drawn(&saved), ["1.", "2."]);
    let reopened = product.open(&saved);
    let down = Operation::ListIndent { paragraph_id: first_cell_paragraph(&reopened).id.clone(), step: 1, selection: Vec::new() };
    let saved = product.save(&product.apply(&reopened, vec![down]).unwrap());
    assert_eq!(drawn(&saved), ["1.", "가."]);
}
