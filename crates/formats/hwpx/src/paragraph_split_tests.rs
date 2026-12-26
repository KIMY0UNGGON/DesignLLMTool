//! Enter in an HWPX paragraph (record 412): `SplitParagraph`, saved and read back. Hangul's rules are from
//! `tests/hangul-oracle/paragraph_keys.py`.

use std::collections::{BTreeMap, HashSet};

use designllm_contracts::{sha256, AssetRef, AssetStore, DltError, DltResult, ErrorCode, FlowBlock, FlowDocument, Operation, Paragraph, StylePatch, TextRange};

use crate::doc;
use crate::ops::{prepare, ChangeInputs, NativeLines};
use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
use crate::verify::verify;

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

/// Applies `operations` as a change does, saves and verifies the result. A blocking verification is an error.
fn save(source: &[u8], operations: impl FnOnce(&FlowDocument) -> Vec<Operation>) -> DltResult<Vec<u8>> {
    let (_, loaded) = doc::load_bytes(source, &NoAssets)?;
    // As `lib::removable_objects`: the top-level pictures and tables that are the sole content of their paragraph.
    let removable: HashSet<String> = loaded
        .sections
        .iter()
        .flat_map(|section| &section.blocks)
        .filter(|block| matches!(block, crate::section::PBlock::Table(t) if t.sole_content) || matches!(block, crate::section::PBlock::Image(i) if i.sole_content))
        .map(|block| block.id().to_string())
        .collect();
    let locked = HashSet::new();
    let mut source_blocks = HashSet::new();
    designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
        source_blocks.insert(p.id.clone());
    });
    let inputs = ChangeInputs { assets: &NoAssets, figure_links: &[], locked_paragraphs: &locked, source_blocks: &source_blocks, removable_objects: &removable, loaded: &loaded };
    let mut lines = NativeLines::new();
    let operations = operations(&loaded.flow);
    let prepared = prepare(&loaded.flow, &operations, &inputs, &mut lines)?;
    let written = crate::writer::encode(source.to_vec(), &prepared.body, &lines, &NoAssets, &BTreeMap::new())?;
    let report = verify(&prepared.body, &lines, source, &written.bytes, &NoAssets, &[]);
    let blocking: Vec<String> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).collect();
    if !blocking.is_empty() {
        return Err(DltError::invalid(blocking.join("; ")));
    }
    Ok(written.bytes)
}

fn body(doc: &FlowDocument) -> Vec<Paragraph> {
    doc.sections[0].blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.clone()), _ => None }).collect()
}

fn read(bytes: &[u8]) -> Vec<Paragraph> {
    body(&doc::load_bytes(bytes, &NoAssets).expect("the saved file reads").1.flow)
}

fn section_xml(bytes: &[u8]) -> String {
    let package = designllm_package::Package::open(bytes).expect("a package");
    String::from_utf8(package.part("Contents/section0.xml").expect("section0").to_vec()).expect("UTF-8")
}

/// `가나다라`, centred, with a page break before it, `다라` bold.
fn source() -> Vec<u8> {
    let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
    save(&blank, |doc| {
        let p = body(doc)[0].clone();
        let mut format = p.format.clone();
        format.align = "center".into();
        format.page_break_before = true;
        vec![
            Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 0 }, text: "가나다라".into() },
            Operation::SetTextStyleRange { range: TextRange { paragraph_id: p.id.clone(), start: 2, end: 4 }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } },
            Operation::SetParagraphFormat { paragraph_id: p.id, format },
        ]
    })
    .expect("the source")
}

fn split(source: &[u8], offset: u32) -> DltResult<Vec<u8>> {
    save(source, |doc| {
        let id = body(doc)[0].id.clone();
        vec![Operation::SplitParagraph { paragraph_id: id, offset, new_paragraph_id: designllm_contracts::new_id() }]
    })
}

/// Enter between `나` and `다`: `가나` | `다라`. The new paragraph is centred, has no page break, and `다라` keeps its bold
/// character shape (the same `charPrIDRef`); the first keeps its page break. Hangul: the same (measured).
#[test]
fn enter_in_the_middle_keeps_the_shapes() {
    let source = source();
    let bold_cp = |xml: &str| -> String {
        let at = xml.find(">다라<").expect("다라");
        let run = xml[..at].rfind("charPrIDRef=\"").expect("its run");
        xml[run + 13..].split('"').next().unwrap().to_owned()
    };
    let before = bold_cp(&section_xml(&source));
    let saved = split(&source, 2).expect("the split");
    let paragraphs = read(&saved);
    let texts: Vec<String> = paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts, ["가나", "다라"]);
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(paragraphs[0].format.page_break_before && !paragraphs[1].format.page_break_before);
    assert!(paragraphs[1].runs.iter().all(|r| r.style.bold));
    assert_eq!(bold_cp(&section_xml(&saved)), before, "the same character shape");
    let xml = section_xml(&saved);
    let para_prs: Vec<&str> = xml.match_indices("<hp:p ").map(|(i, _)| xml[i..].split("paraPrIDRef=\"").nth(1).unwrap().split('"').next().unwrap()).collect();
    assert_eq!(para_prs[0], para_prs[1], "the same paragraph shape: {xml}");
}

/// Enter at the end: an empty paragraph whose run has the bold shape of the character before the caret (Hangul: bold).
#[test]
fn enter_at_the_end_keeps_the_caret_shape() {
    let source = source();
    let saved = split(&source, 4).expect("the split");
    let paragraphs = read(&saved);
    assert_eq!(paragraphs.len(), 2);
    assert!(paragraphs[1].runs.iter().all(|r| r.text.is_empty()));
    let xml = section_xml(&saved);
    let bold = xml[..xml.find(">다라<").unwrap()].rsplit("charPrIDRef=\"").next().unwrap().split('"').next().unwrap().to_owned();
    let last = xml.rfind("<hp:p ").unwrap();
    assert!(xml[last..].contains(&format!("<hp:run charPrIDRef=\"{bold}\"/>")), "{}", &xml[last..]);
}

/// Enter at the start: an empty first paragraph and `가나다라` after it.
#[test]
fn enter_at_the_start() {
    let saved = split(&source(), 0).expect("the split");
    let texts: Vec<String> = read(&saved).iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    assert_eq!(texts, ["", "가나다라"]);
}

/// A file of paragraphs as Hangul writes them, every `hp:p` with `id="0"`: the section's head paragraph (empty), then one
/// paragraph per text. `shapes` gives each text paragraph its alignment, page break and whether it is bold.
fn file(texts: &[&str], shapes: &[(&str, bool, bool)]) -> Vec<u8> {
    let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
    let paragraphs: String = texts
        .iter()
        .map(|text| match *text {
            "" => r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"/></hp:p>"#.to_owned(),
            text => format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>{text}</hp:t></hp:run></hp:p>"#),
        })
        .collect();
    let xml = section_xml(&blank).replace("</hs:sec>", &format!("{paragraphs}</hs:sec>"));
    let mut package = designllm_package::Package::open(&blank).expect("a package");
    package.set_part("Contents/section0.xml", xml.into_bytes()).expect("the section");
    let source = package.encode().expect("bytes");
    save(&source, |doc| {
        let paragraphs = body(doc);
        let mut operations = Vec::new();
        for (p, (align, page_break, bold)) in paragraphs[1..].iter().zip(shapes) {
            let mut format = p.format.clone();
            format.align = (*align).into();
            format.page_break_before = *page_break;
            operations.push(Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format });
            let length = p.runs.iter().map(|r| r.text.chars().count() as u32).sum();
            if *bold && length > 0 {
                let range = TextRange { paragraph_id: p.id.clone(), start: 0, end: length };
                operations.push(Operation::SetTextStyleRange { range, patch: StylePatch { bold: Some(true), ..StylePatch::default() } });
            }
        }
        operations
    })
    .expect("the file")
}

/// Joins paragraph `index` of the body with the next one, saves and verifies; a copy goes to the folder `DLT_JOIN_DUMP` names,
/// for opening in Hangul (`paragraph_keys.py FILE`).
fn join(source: &[u8], index: usize, name: &str) -> DltResult<Vec<u8>> {
    let saved = save(source, |doc| {
        let paragraphs = body(doc);
        vec![Operation::MergeParagraphs { paragraph_id: paragraphs[index].id.clone(), next_id: paragraphs[index + 1].id.clone() }]
    })?;
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwpx")), &saved).expect("a copy");
    }
    Ok(saved)
}

fn texts(paragraphs: &[Paragraph]) -> Vec<String> {
    paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect()
}

/// Backspace at the start of `다라` (right, bold) after `가나` (centred, page break), in a file whose paragraphs all have
/// `id="0"`: `가나다라`, centred with the page break, `다라` still bold, as Hangul (`paragraph_keys.py --join`
/// back_text_text). The `hp:p` of `다라` goes; `끝` after it keeps its shape, text and tab (its anchor and its tab's are one
/// lower: the save is verified with `removal_shifts`).
#[test]
fn joining_two_paragraphs_of_a_file_keeps_the_first_shape() {
    let tab = r#"끝<hp:tab width="4000" leader="0" type="1"/>"#;
    let source = file(&["가나", "다라", tab], &[("center", true, false), ("right", false, true), ("right", false, false)]);
    let before = read(&source);
    let saved = join(&source, 1, "join_text_text").expect("the join");
    let paragraphs = read(&saved);
    assert_eq!(texts(&paragraphs), ["".to_owned(), "가나다라".to_owned(), texts(&before)[3].clone()]);
    assert!(paragraphs[2].runs.iter().any(|r| r.protected), "the tab stays");
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(paragraphs[1].format.page_break_before);
    assert!(paragraphs[1].runs.iter().filter(|r| r.text.contains('가')).all(|r| !r.style.bold));
    assert!(paragraphs[1].runs.iter().filter(|r| r.text.contains('다')).all(|r| r.style.bold));
    assert_eq!(paragraphs[2].format.align, before[3].format.align);
    assert_eq!(section_xml(&saved).matches("<hp:p ").count(), 3);
}

/// Backspace at the start of `가나` after the empty head paragraph: the joined paragraph is `가나` with its own shape (centred,
/// page break), as Hangul (back_empty_text); the head paragraph's `hp:p` goes and its section properties move to `가나`'s.
#[test]
fn joining_into_an_empty_head_paragraph_keeps_the_second_shape() {
    let source = file(&["가나", "다라"], &[("center", true, true), ("right", false, false)]);
    let saved = join(&source, 0, "join_empty_text").expect("the join");
    let paragraphs = read(&saved);
    assert_eq!(texts(&paragraphs), ["가나", "다라"]);
    assert_eq!(paragraphs[0].format.align, "center");
    assert!(paragraphs[0].format.page_break_before && paragraphs[0].runs.iter().all(|r| r.style.bold));
    let xml = section_xml(&saved);
    assert_eq!(xml.matches("<hp:p ").count(), 2);
    let head = &xml[xml.find("<hp:p ").unwrap()..xml.find("</hp:p>").unwrap()];
    assert!(head.contains("<hp:secPr ") && head.contains(">가나</hp:t>"), "{head}");
}

/// Delete at the end of `가나` (centred) before an empty paragraph (right, page break): `가나`, centred, no page break, as
/// Hangul (delete_text_empty).
#[test]
fn delete_before_an_empty_paragraph_keeps_the_first_shape() {
    let source = file(&["가나", "", "끝"], &[("center", false, false), ("right", true, false), ("left", false, false)]);
    let saved = join(&source, 1, "join_text_empty").expect("the join");
    let paragraphs = read(&saved);
    assert_eq!(texts(&paragraphs), ["", "가나", "끝"]);
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(!paragraphs[1].format.page_break_before);
}

/// A join that would leave out a paragraph that holds a control is refused, and nothing is lost.
#[test]
fn joins_that_would_lose_content_are_refused() {
    let control = file(&["가나", "다라"], &[("left", false, false), ("left", false, false)]);
    let xml = section_xml(&control).replacen(r#"<hp:t>다라</hp:t>"#, r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="1" sameSz="1" sameGap="0"/></hp:ctrl><hp:t>다라</hp:t>"#, 1);
    let mut package = designllm_package::Package::open(&control).expect("a package");
    package.set_part("Contents/section0.xml", xml.into_bytes()).expect("the section");
    let control = package.encode().expect("bytes");
    let error = join(&control, 1, "refused_control").expect_err("the control would be lost");
    assert!(error.message.contains("cannot be joined"), "{}", error.message);
}

/// Splits paragraph `index` of the body (paragraphs only) at `offset`, saves and verifies; a copy goes to `DLT_JOIN_DUMP`.
fn split_at(source: &[u8], index: usize, offset: u32, name: &str) -> DltResult<Vec<u8>> {
    let saved = save(source, |doc| {
        vec![Operation::SplitParagraph { paragraph_id: body(doc)[index].id.clone(), offset, new_paragraph_id: designllm_contracts::new_id() }]
    })?;
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwpx")), &saved).expect("a copy");
    }
    Ok(saved)
}

/// Enter before a tab, a line break and an inline object (record 412; before, it was refused): the object moves to the new
/// paragraph with the text after it, written as the file had it, and the first paragraph keeps the ones before the caret. The
/// save is verified with the objects' anchors under the new paragraph (`moved_atom_maps`).
#[test]
fn enter_before_a_tab_or_a_line_break_moves_it_to_the_new_paragraph() {
    let tab = r#"<hp:tab width="4000" leader="0" type="1"/>"#;
    let equation = r#"</hp:t><hp:equation id="5" version="Equation Version 60"><hp:pos treatAsChar="1"/><hp:script>x</hp:script></hp:equation><hp:t>"#;
    let source = file(&[&format!("가{tab}나{tab}다"), "라<hp:lineBreak/>마", &format!("바{equation}사")], &[("center", false, false), ("left", false, true), ("left", false, false)]);
    let saved = split_at(&source, 1, 3, "enter_before_tab").expect("Enter before the second tab");
    let paragraphs = read(&saved);
    let protected = |p: &Paragraph| p.runs.iter().filter(|r| r.protected).count();
    assert_eq!(paragraphs.len(), 5);
    assert_eq!((protected(&paragraphs[1]), protected(&paragraphs[2])), (1, 1));
    assert!(texts(&paragraphs)[1].starts_with('가') && texts(&paragraphs)[2].ends_with('다'), "{:?}", texts(&paragraphs));
    assert_eq!(paragraphs[2].format.align, "center");
    let xml = section_xml(&saved);
    assert_eq!(xml.matches("<hp:tab ").count(), 2, "{xml}");
    let broken = split_at(&saved, 3, 1, "enter_before_line_break").expect("Enter before the line break");
    let last = read(&broken);
    assert_eq!(last.len(), 6);
    assert_eq!(texts(&last)[3], "라");
    assert!(protected(&last[4]) == 1 && last[4].runs.iter().filter(|r| !r.protected).all(|r| r.style.bold), "{:?}", last[4].runs);
    let objected = split_at(&broken, 5, 1, "enter_before_object").expect("Enter before the equation");
    let object = read(&objected);
    assert_eq!(object.len(), 7);
    assert_eq!((texts(&object)[5].as_str(), protected(&object[6])), ("바", 1));
    assert_eq!(section_xml(&objected).matches("<hp:equation ").count(), 1);
}

/// Enter in a table cell (record 412; before, adding a paragraph to a cell was refused): `가나|다라` in the first cell gives
/// `가나` and `다라` in that cell; the other cell is as it was.
fn two_cells() -> Vec<u8> {
    use designllm_contracts::{ParagraphFormat, Style, Table, TableCell, TextRun};
    let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
    let cell = |text: &str| TableCell {
        fill: None,
        vertical_align: None,
        padding: Default::default(),
        id: designllm_contracts::new_id(),
        blocks: vec![FlowBlock::Paragraph(Paragraph {
            id: designllm_contracts::new_id(),
            runs: vec![TextRun::new(designllm_contracts::new_id(), text.to_owned())],
            style_ref: None,
            format: ParagraphFormat::default(),
        })],
        column_span: 1,
        row_span: 1,
    };
    let table = Table { id: designllm_contracts::new_id(), column_widths: vec![1_500_000; 2], rows: vec![vec![cell("가나다라"), cell("끝")]], style: Style::default() };
    save(&blank, |doc| vec![Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 1, block: FlowBlock::Table(table) }]).expect("a table")
}

#[test]
fn cell_start_enter_then_backspace_replaces_only_the_first_paragraph() {
    let source = two_cells();
    let first = |doc: &FlowDocument| {
        let FlowBlock::Table(t) = &doc.sections[0].blocks[1] else { panic!("table") };
        let FlowBlock::Paragraph(p) = &t.rows[0][0].blocks[0] else { panic!("paragraph") };
        p.id.clone()
    };
    let saved = save(&source, |doc| {
        let paragraph_id = first(doc);
        let next_id = designllm_contracts::new_id();
        vec![
            Operation::SplitParagraph { paragraph_id: paragraph_id.clone(), offset: 0, new_paragraph_id: next_id.clone() },
            Operation::MergeParagraphs { paragraph_id, next_id },
        ]
    }).expect("Enter then Backspace");
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join("cell_start.hwpx"), &saved).unwrap();
    }
    let (_, loaded) = doc::load_bytes(&saved, &NoAssets).unwrap();
    let FlowBlock::Table(t) = &loaded.flow.sections[0].blocks[1] else { panic!("table") };
    for (cell, text) in t.rows[0].iter().zip(["가나다라", "끝"]) {
        let [FlowBlock::Paragraph(p)] = cell.blocks.as_slice() else { panic!("one paragraph") };
        assert_eq!(texts(std::slice::from_ref(p)), [text]);
    }
}

#[test]
fn enter_in_a_table_cell_adds_a_paragraph_to_the_cell() {
    let source = two_cells();
    let cells = |bytes: &[u8]| -> Vec<Vec<String>> {
        let (_, loaded) = doc::load_bytes(bytes, &NoAssets).expect("reads");
        let table = loaded.flow.sections[0].blocks.iter().find_map(|b| match b { FlowBlock::Table(t) => Some(t.clone()), _ => None }).expect("the table");
        table.rows[0].iter().map(|c| c.blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()), _ => None }).collect()).collect()
    };
    assert_eq!(cells(&source), [vec!["가나다라".to_owned()], vec!["끝".to_owned()]]);
    let saved = save(&source, |doc| {
        let FlowBlock::Table(table) = doc.sections[0].blocks.iter().find(|b| matches!(b, FlowBlock::Table(_))).expect("the table") else { unreachable!() };
        let FlowBlock::Paragraph(p) = &table.rows[0][0].blocks[0] else { unreachable!() };
        vec![Operation::SplitParagraph { paragraph_id: p.id.clone(), offset: 2, new_paragraph_id: designllm_contracts::new_id() }]
    })
    .expect("Enter in the cell");
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join("enter_in_cell.hwpx"), &saved).expect("a copy");
    }
    assert_eq!(cells(&saved), [vec!["가나".to_owned(), "다라".to_owned()], vec!["끝".to_owned()]]);
}

/// Backspace before `다<tab>라`, `마<lineBreak>바` and `사<equation>아` (record 412; before, it was refused): the second
/// paragraph's tab, line break and object move to the first with its text, written as the file had them, and the first keeps
/// its shape (centred). The save is verified with the objects' anchors under the first paragraph (`moved_atom_maps`).
#[test]
fn joins_move_tabs_line_breaks_and_objects_to_the_first_paragraph() {
    let tab = r#"<hp:tab width="4000" leader="0" type="1"/>"#;
    let equation = r#"</hp:t><hp:equation id="5" version="Equation Version 60"><hp:pos treatAsChar="1"/><hp:script>x</hp:script></hp:equation><hp:t>"#;
    let source = file(
        &["가나", &format!("다{tab}라"), "마<hp:lineBreak/>바", &format!("사{equation}아")],
        &[("center", false, false), ("right", false, true), ("left", false, false), ("left", false, false)],
    );
    let protected = |p: &Paragraph| p.runs.iter().filter(|r| r.protected).count();
    let tabbed = join(&source, 1, "join_tab").expect("Backspace before the tab's paragraph");
    let paragraphs = read(&tabbed);
    assert_eq!(paragraphs.len(), 4, "{:?}", texts(&paragraphs));
    assert_eq!((texts(&paragraphs)[1].replace('\t', "<tab>"), protected(&paragraphs[1])), ("가나다<tab>라".to_owned(), 1));
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(paragraphs[1].runs.iter().filter(|r| r.text == "다" || r.text == "라").all(|r| r.style.bold), "{:?}", paragraphs[1].runs);
    assert_eq!(section_xml(&tabbed).matches("<hp:tab ").count(), 1);
    let broken = join(&tabbed, 1, "join_line_break").expect("Backspace before the line break's paragraph");
    let paragraphs = read(&broken);
    assert_eq!((paragraphs.len(), protected(&paragraphs[1])), (3, 2), "{:?}", texts(&paragraphs));
    assert_eq!(section_xml(&broken).matches("<hp:lineBreak").count(), 1);
    let objected = join(&broken, 1, "join_object").expect("Backspace before the equation's paragraph");
    let paragraphs = read(&objected);
    assert_eq!((paragraphs.len(), protected(&paragraphs[1])), (2, 3), "{:?}", texts(&paragraphs));
    assert!(texts(&paragraphs)[1].starts_with("가나다") && texts(&paragraphs)[1].ends_with('아'), "{:?}", texts(&paragraphs));
    assert_eq!(section_xml(&objected).matches("<hp:equation ").count(), 1);
}

/// Backspace at the start of a table cell's second paragraph (record 412; before, joins were for a section's body only):
/// `가나` | `다라` in the first cell join to `가나다라`; the other cell is as it was.
#[test]
fn backspace_in_a_table_cell_joins_its_paragraphs() {
    use designllm_contracts::{ParagraphFormat, Style, Table, TableCell, TextRun};
    let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
    let paragraph = |text: &str| FlowBlock::Paragraph(Paragraph {
        id: designllm_contracts::new_id(),
        runs: vec![TextRun::new(designllm_contracts::new_id(), text.to_owned())],
        style_ref: None,
        format: ParagraphFormat::default(),
    });
    let cell = |texts: &[&str]| TableCell {
        fill: None,
        vertical_align: None,
        padding: Default::default(),
        id: designllm_contracts::new_id(),
        blocks: texts.iter().map(|text| paragraph(text)).collect(),
        column_span: 1,
        row_span: 1,
    };
    let table = Table { id: designllm_contracts::new_id(), column_widths: vec![1_500_000; 2], rows: vec![vec![cell(&["가나", "다라"]), cell(&["끝"])]], style: Style::default() };
    let source = save(&blank, |doc| vec![Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 1, block: FlowBlock::Table(table) }]).expect("a table");
    let cells = |bytes: &[u8]| -> Vec<Vec<String>> {
        let (_, loaded) = doc::load_bytes(bytes, &NoAssets).expect("reads");
        let table = loaded.flow.sections[0].blocks.iter().find_map(|b| match b { FlowBlock::Table(t) => Some(t.clone()), _ => None }).expect("the table");
        table.rows[0].iter().map(|c| c.blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()), _ => None }).collect()).collect()
    };
    assert_eq!(cells(&source), [vec!["가나".to_owned(), "다라".to_owned()], vec!["끝".to_owned()]]);
    let saved = save(&source, |doc| {
        let FlowBlock::Table(table) = doc.sections[0].blocks.iter().find(|b| matches!(b, FlowBlock::Table(_))).expect("the table") else { unreachable!() };
        let (FlowBlock::Paragraph(first), FlowBlock::Paragraph(second)) = (&table.rows[0][0].blocks[0], &table.rows[0][0].blocks[1]) else { unreachable!() };
        vec![Operation::MergeParagraphs { paragraph_id: first.id.clone(), next_id: second.id.clone() }]
    })
    .expect("Backspace in the cell");
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join("join_in_cell.hwpx"), &saved).expect("a copy");
    }
    assert_eq!(cells(&saved), [vec!["가나다라".to_owned()], vec!["끝".to_owned()]]);
}

/// Delete over `나다` | a table | `사` (record 451) in a file whose paragraphs all have `id="0"`, the table's too, as Hangul
/// writes them: the table's paragraph goes with it and `가나다` and `사아자` join as `가아자`, as Hangul does
/// (`range_objects.py` delete_mid_mid). `끝` after them keeps its text and tab; their anchors are two lower (the save is
/// verified with `removal_shifts`, which counts the table's paragraph as a removed paragraph).
#[test]
fn a_selection_over_a_table_removes_its_paragraph() {
    use designllm_contracts::{ParagraphFormat, Style, Table, TableCell, TextRun};
    let tab = r#"끝<hp:tab width="4000" leader="0" type="1"/>"#;
    let source = file(&["가나다", "사아자", tab], &[("center", false, false), ("right", false, false), ("left", false, false)]);
    let cell = |text: &str| TableCell {
        fill: None,
        vertical_align: None,
        padding: Default::default(),
        id: designllm_contracts::new_id(),
        blocks: vec![FlowBlock::Paragraph(Paragraph { id: designllm_contracts::new_id(), runs: vec![TextRun::new(designllm_contracts::new_id(), text.to_owned())], style_ref: None, format: ParagraphFormat::default() })],
        column_span: 1,
        row_span: 1,
    };
    let table = Table { id: designllm_contracts::new_id(), column_widths: vec![1_500_000; 2], rows: vec![vec![cell("칸"), cell("끝칸")]], style: Style::default() };
    let with_table = save(&source, |doc| vec![Operation::InsertFlowBlock { section_id: doc.sections[0].id.clone(), index: 2, block: FlowBlock::Table(table) }]).expect("a table");
    // The table's paragraph as Hangul writes it: `id="0"` too.
    let xml = section_xml(&with_table);
    let at = xml[..xml.find("<hp:tbl").expect("the table")].rfind("<hp:p ").expect("its paragraph");
    let id = &xml[at..].split('"').nth(1).expect("an id").to_owned();
    let xml = format!("{}{}", &xml[..at], xml[at..].replacen(&format!("<hp:p id=\"{id}\""), "<hp:p id=\"0\"", 1));
    let mut package = designllm_package::Package::open(&with_table).expect("a package");
    package.set_part("Contents/section0.xml", xml.into_bytes()).expect("the section");
    let source = package.encode().expect("bytes");
    let before = texts(&read(&source));
    assert_eq!(before[..3], ["", "가나다", "사아자"]);
    let saved = save(&source, |doc| {
        let blocks = &doc.sections[0].blocks;
        let id = |text: &str| body(doc).into_iter().find(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text).expect("a paragraph").id;
        let table = blocks.iter().find_map(|b| match b { FlowBlock::Table(t) => Some(t.id.clone()), _ => None }).expect("the table");
        let (first, last) = (id("가나다"), id("사아자"));
        vec![
            Operation::ReplaceText { range: TextRange { paragraph_id: last.clone(), start: 0, end: 1 }, text: String::new() },
            Operation::RemoveNode { node_id: table },
            Operation::ReplaceText { range: TextRange { paragraph_id: first.clone(), start: 1, end: 3 }, text: String::new() },
            Operation::MergeParagraphs { paragraph_id: first, next_id: last },
        ]
    })
    .expect("the selection's delete");
    if let Ok(dir) = std::env::var("DLT_JOIN_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join("range_over_table.hwpx"), &saved).expect("a copy");
    }
    let paragraphs = read(&saved);
    assert_eq!(texts(&paragraphs), ["".to_owned(), "가아자".to_owned(), before[3].clone()]);
    assert!(paragraphs[2].runs.iter().any(|r| r.protected), "the tab stays");
    assert_eq!(paragraphs[1].format.align, "center");
    assert!(!section_xml(&saved).contains("<hp:tbl"), "the table went");
}
