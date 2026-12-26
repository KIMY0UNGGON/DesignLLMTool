//! Edits that were refused in files Hangul saves (record 489). The inputs are
//! `hangul_letter_table.hwp` with records of the real files put in: a table caption, a revision mark, a hidden comment, an
//! equation alone in a cell.
use std::io::{Cursor, Write};

use designllm_contracts::{Artifact, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, FlowBlock, Operation, Paragraph, TextRange, TextRun};
use rhwp::model::control::Control;

use crate::inspect::{self, Hwp5, Record};
use crate::kept_records_tests::{append, first_cell_paragraph, first_paragraph, records, LETTER, SECTION};
use crate::paragraph_keys_tests::{flow, Product};
use crate::{edit, guard, table_edit, view};

fn record(tag: u16, level: u16, hex: &str) -> Record {
    let payload = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    Record { tag, level, payload }
}

/// `source` with the records of its first section changed.
fn rewritten(source: &[u8], change: impl FnOnce(&mut Vec<Record>)) -> Vec<u8> {
    let mut file = inspect::open(source).unwrap();
    change(file.records.get_mut(SECTION).unwrap());
    let stream = table_edit::encode(&file.records[SECTION], file.header.compressed()).unwrap();
    let mut package = cfb::CompoundFile::open(Cursor::new(source.to_vec())).unwrap();
    package.create_stream(SECTION).unwrap().write_all(&stream).unwrap();
    package.flush().unwrap();
    package.into_inner().into_inner()
}

/// The index of the table's CTRL_HEADER, and the end of its records.
fn table(recs: &[Record]) -> (usize, usize) {
    let at = recs.iter().position(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b" lbt")).expect("a table");
    let end = recs[at + 1..].iter().position(|r| r.level <= recs[at].level).map_or(recs.len(), |n| at + 1 + n);
    (at, end)
}

fn texts(file: &Hwp5) -> Vec<Vec<u8>> {
    records(file).iter().filter(|r| r.tag == inspect::TAG_PARA_TEXT).map(|r| r.payload.clone()).collect()
}

fn assert_not_protected(artifact: &Artifact) {
    assert!(!artifact.diagnostics.iter().any(|d| d.code == "hwp_paragraphs_protected"), "{:?}", artifact.diagnostics);
}

/// The caption of a table is a paragraph list in front of TABLE. The check read it as one more cell, so the two parsers
/// disagreed and the table was protected.
#[test]
fn a_cell_of_a_table_with_a_caption_is_edited_and_the_caption_kept() {
    let caption = [
        record(inspect::TAG_LIST_HEADER, 2, "010000000000000003000000382100005203e0a300000000000000000000"),
        record(inspect::TAG_PARA_HEADER, 2, "0c0000800008040000000000010000000100000000000000"),
        record(inspect::TAG_PARA_TEXT, 3, "5cd4200012006f6e74610000000000000000120020000d00"),
        record(inspect::TAG_PARA_CHAR_SHAPE, 3, "0000000000000000"),
        record(inspect::TAG_PARA_LINE_SEG, 3, "0000000000000000e8030000e8030000520300005802000000000000e0a3000000000600"),
        record(inspect::TAG_CTRL_HEADER, 3, "6f6e7461040000000100000000000000"),
    ];
    let source = rewritten(LETTER, |recs| {
        let at = table(recs).0 + 1;
        // The flag of a table with a caption (bit 29).
        recs[at - 1].payload[7] |= 0x20;
        recs.splice(at..at, caption.clone());
    });
    let product = Product::new();
    let artifact = product.open(&source);
    assert_not_protected(&artifact);
    let saved = product.save(&product.apply(&artifact, vec![append(first_cell_paragraph(&artifact), " 1")]).unwrap());

    let (before, after) = (inspect::open(&source).unwrap(), inspect::open(&saved).unwrap());
    let at = table(records(&after)).0 + 1;
    let kept = |recs: &[Record]| recs.iter().filter(|r| r.tag != inspect::TAG_PARA_LINE_SEG).cloned().collect::<Vec<_>>();
    assert_eq!(kept(&records(&after)[at..at + caption.len()]), kept(&caption));

    // The views leave the caption out, so its own check finds a change of it.
    let mut plan = guard::Plan::identity(&before);
    let host = records(&before)[..at].iter().filter(|r| r.level == 0).count() - 1;
    plan.subtree_edited.insert((0, host));
    assert_eq!(view::caption_problem(&before, &after, &plan), None);
    let changed = rewritten(&saved, |recs| recs[at + 2].payload[0] ^= 1);
    let problem = view::caption_problem(&before, &inspect::open(&changed).unwrap(), &plan);
    assert!(problem.as_deref().is_some_and(|p| p.contains("caption")), "{problem:?}");
}

/// A revision mark is `%%*c` in PARA_TEXT and `%unk` in its CTRL_HEADER. rhwp reads the header.
#[test]
fn a_field_has_the_kind_of_its_header_and_its_text_keeps_its_bytes() {
    let text = "0b00206c627400000000000000000b0000ac0300632a25250000000000000000030098b0e4b20400632a2500000000000100000004000d00";
    let source = rewritten(LETTER, |recs| {
        let (at, end) = table(recs);
        let host = recs[..at].iter().rposition(|r| r.level == 0).unwrap();
        let last = recs[host].payload[3];
        recs[host].payload[..8].copy_from_slice(&[0x1c, 0, 0, last, 0x18, 0x08, 0, 0]);
        let row = recs[host..at].iter().position(|r| r.tag == inspect::TAG_PARA_TEXT).unwrap() + host;
        recs[row] = record(inspect::TAG_PARA_TEXT, 1, text);
        let field = "6b6e75250080000000160024005200650076006900730069006f006e00530069006d0070006c0065004300680061006e00670065003b00e240b85b01000000";
        recs.insert(end, record(inspect::TAG_CTRL_HEADER, 1, field));
    });
    let product = Product::new();
    let artifact = product.open(&source);
    assert_not_protected(&artifact);
    let saved = product.save(&product.apply(&artifact, vec![append(first_cell_paragraph(&artifact), " 1")]).unwrap());
    let text = record(0, 0, text).payload;
    assert!(texts(&inspect::open(&saved).unwrap()).contains(&text), "the revision mark's PARA_TEXT changed");
}

/// A new paragraph in front of the first block.
fn insert_first(artifact: &Artifact, text: &str) -> Operation {
    let like = first_paragraph(artifact);
    let runs = vec![TextRun { style: like.runs[0].style.clone(), ..TextRun::new("new-0", text) }];
    let block = Paragraph { id: "new".into(), runs, style_ref: like.style_ref.clone(), format: like.format.clone() };
    Operation::InsertFlowBlock { section_id: flow(artifact).sections[0].id.clone(), index: 0, block: FlowBlock::Paragraph(block) }
}

#[test]
fn insertion_before_a_trailing_table_keeps_the_table_and_cell_ids() {
    let source = rewritten(LETTER, |rs| {
        let (start, end) = table(rs);
        let host = rs[..start].iter().rposition(|r| r.level == 0).unwrap();
        let controls = rs[start..end].to_vec();
        rs.drain(host..end);
        let next = 1 + rs[1..].iter().position(|r| r.level == 0).unwrap();
        rs.splice(next..next, controls);
        rs[0].payload[0] = 27;
        rs[0].payload[5] = 8;
        rs[0].payload[12] = 2;
        rs[1].payload.truncate(32);
        rs[1].payload.extend(record(67, 1, "00ac98b00b00206c627400000000000000000b000d00").payload);
        rs[2].payload.extend(record(68, 1, "1200000001000000").payload);
    });
    let product = Product::new();
    let artifact = product.open(&source);
    let mut op = insert_first(&artifact, "DLTPARA");
    if let Operation::InsertFlowBlock { index, .. } = &mut op { *index = 1; }
    let edited = product.apply(&artifact, vec![op]).unwrap();
    assert_eq!(first_cell_paragraph(&edited).id, first_cell_paragraph(&artifact).id);
    assert_eq!(designllm_flow::tree::block_id(&flow(&artifact).sections[0].blocks[1]), designllm_flow::tree::block_id(&flow(&edited).sections[0].blocks[2]));
    let before = inspect::open(&source).unwrap();
    let bytes = product.save(&edited);
    let after = inspect::open(&bytes).unwrap();
    let (a, b) = (records(&before), records(&after));
    let ((i, j), (k, l)) = (table(a), table(b));
    assert_eq!(a[i..j], b[k..l]);
    assert_eq!(guard::runs(&b[..k].iter().rev().find(|r| r.tag == 68).unwrap().payload).collect::<Vec<_>>(), [(0, 1)]);
    let paras = &view::inspect_view(&after).unwrap().sections[0].paras;
    assert_eq!(paras[0].text, "가나");
    assert_eq!(paras[1].text, "DLTPARA");
    assert_eq!(paras[2].ctrls[0].pos, 0);
    for changed in [rewritten(&bytes, |rs| rs[k].payload[8] ^= 1), rewritten(&bytes, |rs| {
        rs[..k].iter_mut().rev().find(|r| r.tag == 68).unwrap().payload[4] ^= 1;
    })] {
        assert!(product.engine.verify_saved(&edited, &changed, &product.ctx()).unwrap().diagnostics.iter().any(|d| d.blocking));
    }
    let cell_edit = product.apply(&edited, vec![append(first_cell_paragraph(&artifact), "X")]).unwrap();
    product.save(&cell_edit);
}

fn author_field() -> Vec<u8> {
    rewritten(LETTER, |rs| {
        let next = 1 + rs[1..].iter().position(|r| r.level == 0).unwrap();
        rs[0].payload[0] = 36;
        rs[0].payload[4] |= 0x18;
        rs[1].payload.truncate(32);
        rs[1].payload.extend(record(67, 1, "0300726d73250000000000000000030000ac98b0e4b20400726d7308000000000000000004000d00").payload);
        rs.insert(next, record(71, 1, "726d732500000000080700240061007500740068006f007200e140b85b00000000"));
    })
}

fn stream(source: &[u8], path: &str, data: Option<&[u8]>) -> Vec<u8> {
    let mut file = cfb::CompoundFile::open(Cursor::new(source.to_vec())).unwrap();
    if let Some(data) = data {
        file.create_storage_all(std::path::Path::new(path).parent().unwrap()).unwrap();
        file.create_stream(path).unwrap().write_all(data).unwrap();
    } else {
        file.remove_stream(path).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}

#[test]
fn author_field_updates_only_its_property_and_keeps_both_brackets() {
    use crate::summary::PATH;
    let product = Product::new();
    let source = author_field();
    for bytes in [&source, &stream(&source, PATH, None)] {
        let original = inspect::open(bytes).unwrap();
        let artifact = product.open(bytes);
        let range = TextRange { paragraph_id: first_paragraph(&artifact).id.clone(), start: 0, end: 3 };
        let edited = product.apply(&artifact, vec![Operation::ReplaceText { range, text: "DLTWORD".into() }]).unwrap();
        let saved = product.save(&edited);
        let after = inspect::open(&saved).unwrap();
        let summary = &after.streams[PATH].raw;
        assert_eq!(summary, &crate::summary::updated(&original, &[(4, "DLTWORD".into())].into()).unwrap());
        assert!(summary.windows(16).any(|w| w == b"D\0L\0T\0W\0O\0R\0D\0\0\0"));
        let (a, b) = (&records(&original)[1].payload, &records(&after)[1].payload);
        assert_eq!(&a[..48], &b[..48]);
        assert_eq!(&a[54..], &b[62..]);
        assert_eq!(records(&original)[2], records(&after)[2]);
        let mut corrupt = summary.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        for bad in [stream(&saved, PATH, Some(&corrupt)), stream(&saved, PATH, None), rewritten(&saved, |rs| rs[1].payload[68] ^= 1),
            rewritten(&saved, |rs| rs[1].payload[76] ^= 1)] {
            assert!(product.engine.verify_saved(&edited, &bad, &product.ctx()).unwrap().diagnostics.iter().any(|d| d.code == "hwp_summary_mismatch"));
        }
    }
}

#[test]
fn an_author_display_retains_its_own_character_shape() {
    let source = rewritten(&author_field(), |rs| {
        rs[0].payload[12] = 3;
        rs[2].payload.extend([24u32, 1, 27, 0].into_iter().flat_map(u32::to_le_bytes));
    });
    let product = Product::new();
    let artifact = product.open(&source);
    let range = TextRange { paragraph_id: first_paragraph(&artifact).id.clone(), start: 0, end: 3 };
    let edited = product.apply(&artifact, vec![Operation::ReplaceText { range, text: "DLTWORD".into() }]).unwrap();
    let saved = inspect::open(&product.save(&edited)).unwrap();
    assert_eq!(guard::runs(&records(&saved)[2].payload).collect::<Vec<_>>(), [(0, 0), (24, 1), (31, 0)]);
}

#[test]
fn inserting_at_either_author_boundary_keeps_the_text_inside_the_field() {
    let product = Product::new();
    let artifact = product.open(&author_field());
    for (position, expected) in [(0, "X가나다"), (3, "가나다X")] {
        let range = TextRange { paragraph_id: first_paragraph(&artifact).id.clone(), start: position, end: position };
        let edited = product.apply(&artifact, vec![Operation::ReplaceText { range, text: "X".into() }]).unwrap();
        let bytes = product.save(&edited);
        let core = edit::open_core(&bytes).unwrap();
        let p = &core.document().sections[0].paragraphs[0];
        assert_eq!(p.text, expected);
        let r = &p.field_ranges[0];
        assert_eq!((r.start_char_idx, r.end_char_idx), (0, 4));
    }
}

#[test]
fn partial_summary_changes_relocate_other_properties_without_rewriting_them() {
    use crate::summary::{updated, PATH};
    let product = Product::new();
    for (command, id) in [("$author", 4), ("$title", 2), ("$subject", 3), ("$keyword", 5)] {
        let bytes = rewritten(&author_field(), |rs| {
            let header = &mut rs.iter_mut().find(|r| r.tag == 71 && r.payload.starts_with(b"rms%")).unwrap().payload;
            header[9] = command.len() as u8;
            header.splice(11..25, command.encode_utf16().flat_map(u16::to_le_bytes));
        });
        let blank = stream(&bytes, PATH, None);
        let file = inspect::open(&blank).unwrap();
        let properties = updated(&file, &[(2, "title".into()), (4, "가나다".into()), (6, "untouched".into())].into()).unwrap();
        let source = stream(&blank, PATH, Some(&properties));
        let artifact = product.open(&source);
        let range = TextRange { paragraph_id: first_paragraph(&artifact).id.clone(), start: 1, end: 2 };
        let edited = product.apply(&artifact, vec![Operation::ReplaceText { range, text: "한글".into() }]).unwrap();
        let saved = product.save(&edited);
        let out = inspect::open(&saved).unwrap();
        let summary = &out.streams[PATH].raw;
        let table = summary[56..].chunks_exact(8).take(summary[52] as usize);
        let read = |key: u8| {
            let slot = table.clone().find(|entry| entry[0] == key).unwrap();
            let at = 48 + u32::from_le_bytes(slot[4..8].try_into().unwrap()) as usize;
            assert_eq!(summary[at], 31);
            let n = summary[at + 4] as usize;
            String::from_utf16(&summary[at + 8..at + 8 + 2 * (n - 1)].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).unwrap()
        };
        assert_eq!(read(id), "가한글다");
        assert_eq!(read(6), "untouched");
        assert_eq!(first_paragraph(&product.open(&saved)).runs[0].text, "가한글다");
    }
}

#[test]
fn view_text_uses_hanguls_positions_and_keeps_the_flattened_history() {
    const VIEW: &str = "/ViewText/Section0";
    let letter = inspect::open(LETTER).unwrap();
    let rs = records(&letter);
    let tree = inspect::build_tree(rs).unwrap();
    let mut view = rs.to_vec();
    let (i, j) = (tree[1].index, tree[2].index);
    let mut extra = rs[i..j].to_vec();
    extra[1].payload[0..2].copy_from_slice(&[b'X', 0]);
    extra[0].payload[14] = 1;
    extra.push(record(70, 1, "000000000100000001000011"));
    view.splice(i..i, extra);
    let stored = table_edit::encode(&view, true).unwrap();
    let stale = stream(LETTER, VIEW, Some(&stored));
    let mut header = letter.streams["/FileHeader"].raw.clone();
    let product = Product::new();
    for active in [false, true] {
        if active { header[37] |= 0x40; }
        let mut input = stream(&stale, "/FileHeader", Some(&header));
        if active {
            let mut info = letter.doc_info().to_vec();
            let mapping = info.iter_mut().find(|r| r.tag == 17).unwrap();
            mapping.payload[64..72].copy_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0]);
            let after_styles = info.iter().rposition(|r| r.tag == 26).unwrap() + 1;
            info.splice(after_styles..after_styles, [
                record(97, 1, "01000000410001000000000000000000"),
                record(96, 1, "11000000e5070c000d000b000900010000000000000000000000"),
            ]);
            input = stream(&input, "/DocInfo", Some(&table_edit::encode(&info, true).unwrap()));
        }
        let artifact = product.open(&input);
        let paras = &flow(&artifact).sections[0].blocks;
        let FlowBlock::Paragraph(second) = &paras[1] else { panic!() };
        assert_eq!(designllm_flow::logical_text(second).starts_with('X'), active);
        let FlowBlock::Paragraph(target) = &paras[2 + usize::from(active)] else { panic!() };
        let changed = product.apply(&artifact, vec![append(target, "EDIT")]).unwrap();
        let bytes = product.save(&changed);
        let file = inspect::open(&bytes).unwrap();
        let edit = |rs: &[Record], idx| {
            let tree = inspect::build_tree(rs).unwrap();
            let p: &inspect::RecNode = &tree[idx];
            rs[p.index + 1].payload.ends_with(b"E\0D\0I\0T\0\r\0")
        };
        assert!(edit(records(&file), 2));
        if active {
            assert!(edit(&file.records[VIEW], 3));
            assert_eq!(file.id_mappings()[16..18], [1, 1]);
            let mut info = file.doc_info().to_vec();
            info.iter_mut().find(|r| r.tag == 17).unwrap().payload[64..72].fill(0);
            let reset = stream(&bytes, "/DocInfo", Some(&table_edit::encode(&info, true).unwrap()));
            assert!(product.engine.verify_saved(&changed, &reset, &product.ctx()).unwrap().diagnostics.iter().any(|d| d.code == "hwp_review_mismatch"));
            assert!(product.apply(&artifact, vec![append(second, "X")]).is_err());
            let wrong = stream(&bytes, SECTION, Some(&letter.streams[SECTION].raw));
            assert!(product.engine.verify_saved(&changed, &wrong, &product.ctx()).unwrap().diagnostics.iter().any(|d| d.code == "hwp_review_mismatch"));
        } else {
            assert_eq!(file.streams[VIEW].raw, stored);
        }
        product.open(&bytes);
    }
    header[36] |= 4;
    assert!(edit::open_core(&stream(&stale, "/FileHeader", Some(&header))).is_err());
}

/// rhwp's split left a hidden comment in the new first paragraph, and the insert was refused.
#[test]
fn a_paragraph_is_inserted_before_one_with_a_hidden_comment() {
    let source = rewritten(LETTER, |recs| {
        recs[0].payload[0] += 8;
        recs[0].payload[6] |= 0x80;
        // The comment follows the section and column definitions (32 bytes).
        recs[1].payload.splice(32..32, record(0, 0, "1700746d637400000000000000001700").payload);
        let end = recs[1..].iter().position(|r| r.level == 0).unwrap() + 1;
        recs.splice(end..end, [
            record(inspect::TAG_CTRL_HEADER, 1, "746d6374"),
            record(inspect::TAG_LIST_HEADER, 2, "01000000000000000000000000000000"),
            record(inspect::TAG_PARA_HEADER, 2, "090000800008000000000000010000000100000000000000"),
            record(inspect::TAG_PARA_TEXT, 3, "b0c6acb994b22000b0c6acb9e4b22e000d00"),
            record(inspect::TAG_PARA_CHAR_SHAPE, 3, "0000000000000000"),
            record(inspect::TAG_PARA_LINE_SEG, 3, "0000000000000000e8030000e803000052030000580200000000000074dd000000000600"),
        ]);
    });
    let product = Product::new();
    let artifact = product.open(&source);
    assert_not_protected(&artifact);
    let saved = product.save(&product.apply(&artifact, vec![insert_first(&artifact, "새 문단")]).unwrap());
    let after = inspect::open(&saved).unwrap();
    let controls = |recs: &[Record]| -> Vec<Vec<String>> {
        let mut out: Vec<Vec<String>> = Vec::new();
        for r in recs {
            if r.level == 0 { out.push(Vec::new()); }
            if r.level == 1 && r.tag == inspect::TAG_CTRL_HEADER { out.last_mut().unwrap().push(r.payload[..4].iter().rev().map(|&b| b as char).collect()); }
        }
        out
    };
    assert_eq!(controls(records(&after))[..2], [vec!["secd".to_string(), "cold".into()], vec!["tcmt".into()]]);
    let texts = texts(&after);
    assert_eq!(texts[1], records(&inspect::open(&source).unwrap())[1].payload[32..], "the old paragraph starts at the comment");
}

struct NoAssets;
impl AssetStore for NoAssets {
    fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
}

/// rhwp's split keeps an OLE object with square wrap (a chart too) in the first part and adds an empty paragraph after it.
#[test]
fn a_paragraph_is_inserted_before_an_ole_object_with_square_wrap() {
    use rhwp::model::shape::{ShapeObject, TextWrap};
    let bytes = include_bytes!("../tests/fixtures/blank2010.hwp");
    let mut core = edit::open_core(bytes).unwrap();
    let first = &mut core.document_mut().sections[0].paragraphs[0];
    assert!(first.text.is_empty() && !first.line_segs.is_empty(), "premise");
    let mut ole = rhwp::model::shape::OleShape::default();
    (ole.common.text_wrap, ole.common.height, ole.common.width) = (TextWrap::Square, 5000, 5000);
    first.controls.push(Control::Shape(Box::new(ShapeObject::Ole(Box::new(ole)))));
    first.char_count += 8;
    (first.line_segs[0].column_start, first.line_segs[0].segment_width) = (6000, 30000);

    let mut plan = guard::Plan::identity(&inspect::open(bytes).unwrap());
    let insert = edit::NativeEdit::InsertLeadingParagraph { section: 0 };
    let before = view::rhwp_view(core.document());
    edit::apply_native(&mut core, &insert, &NoAssets, &mut plan).unwrap();
    edit::check_intent(&insert, &before, &view::rhwp_view(core.document()), core.document(), &plan).unwrap();
    let paragraphs = &core.document().sections[0].paragraphs;
    assert!(matches!(paragraphs[1].controls.as_slice(), [Control::Shape(_)]), "the object follows the new paragraph");
    assert!(paragraphs[0].controls.iter().all(|c| matches!(c, Control::SectionDef(_) | Control::ColumnDef(_))));
}

const EQUATION_TEXT: &str = "0b006465716500000000000000000b00";

/// The letter with an equation alone in the first cell, as `current-cell-after-edit-90.hwp` has it.
fn equation_in_the_first_cell() -> Vec<u8> {
    rewritten(LETTER, |recs| {
        let at = table(recs).0;
        let cell = at + recs[at..].iter().position(|r| r.tag == inspect::TAG_PARA_HEADER).unwrap();
        recs[cell].payload[..8].copy_from_slice(&[9, 0, 0, 0x80, 0, 0x08, 0, 0]);
        recs[cell + 1] = record(inspect::TAG_PARA_TEXT, 3, &format!("{EQUATION_TEXT}0d00"));
        let end = cell + 1 + recs[cell + 1..].iter().position(|r| r.level <= 2).unwrap();
        recs.splice(end..end, [
            record(inspect::TAG_CTRL_HEADER, 3, "6465716501000a000000000000000000a80c0000f80a000000000000000000000000000000000000000000000000"),
            record(88, 4, "00000000090000ac00ac20006f00760065007200200098b0b0040000000000005a000000000007004800590068007700700045005100"),
        ]);
    })
}

/// Hangul has a caret position before and after an equation that is alone in its paragraph. The expected PARA_TEXT records
/// are the ones Hangul 11.0.0.9083 saved after typing at the start and at the end of that cell (record 489).
#[test]
fn text_goes_before_or_after_an_equation_alone_in_a_cell() {
    let source = equation_in_the_first_cell();
    let product = Product::new();
    let artifact = product.open(&source);
    assert_not_protected(&artifact);
    let cell = first_cell_paragraph(&artifact);
    assert_eq!(designllm_flow::grapheme_count(cell), 1, "premise: only the equation");
    let typed = |at: u32, text: &str| Operation::ReplaceText { range: TextRange { paragraph_id: cell.id.clone(), start: at, end: at }, text: text.into() };
    let dlt = "44004c005400";
    for (ops, expected) in [
        (vec![typed(0, "DLT")], format!("{dlt}{EQUATION_TEXT}0d00")),
        (vec![typed(1, "DLT")], format!("{EQUATION_TEXT}{dlt}0d00")),
        // The text after the equation can be continued.
        (vec![typed(1, "D"), typed(2, "LT")], format!("{EQUATION_TEXT}{dlt}0d00")),
    ] {
        let saved = product.save(&product.apply(&artifact, ops).unwrap());
        let saved = inspect::open(&saved).unwrap();
        assert!(texts(&saved).contains(&record(0, 0, &expected).payload), "{expected}");
    }
}

#[test]
fn replacing_a_label_keeps_the_empty_field_prompt_and_its_character_shape() {
    use rhwp::model::control::{Field, FieldType};
    let product = Product::new();
    let blank = product.open(crate::BLANK_TEMPLATE);
    let FlowBlock::Paragraph(p) = &flow(&blank).sections[0].blocks[0] else { panic!() };
    let labelled = product.save(&product.apply(&blank, vec![append(p, "필드1 : ")]).unwrap());
    let guide = "이곳을 마우스로 누르고 내용을 입력하세요.";
    let mut suffix = record(67, 1, "03006b6c632500000000000000000300").payload;
    suffix.extend(guide.encode_utf16().flat_map(u16::to_le_bytes));
    suffix.extend(record(67, 1, "04006b6c6309010000000000000004000d00").payload);
    let source = rewritten(&labelled, |rs| {
        let text = &mut rs.iter_mut().find(|r| r.tag == 67).unwrap().payload;
        text.truncate(text.len()-2);
        let start = text.len() as u32 / 2 + 8;
        text.extend(&suffix);
        let count = (text.len() as u32 / 2) | 0x8000_0000;
        rs[0].payload[..4].copy_from_slice(&count.to_le_bytes());
        rs[0].payload[4] |= 0x18;
        rs[0].payload[12..14].copy_from_slice(&3u16.to_le_bytes());
        let end = start + guide.encode_utf16().count() as u32;
        rs.iter_mut().find(|r| r.tag == 68).unwrap().payload.extend([start,7,end,0].into_iter().flat_map(u32::to_le_bytes));
        let ctrl = Control::Field(Field {
            field_type: FieldType::ClickHere, ctrl_id: u32::from_be_bytes(*b"%clk"), properties: 1, extra_properties: 9,
            command: Field::build_clickhere_command(guide,""), ctrl_data_name: Some("필드1".into()), field_id: 42, ..Default::default()
        });
        let mut raw = vec![];
        rhwp::serializer::control::serialize_control(&ctrl,1,None,&mut raw);
        rs.extend(raw.into_iter().map(|r|Record {tag:r.tag_id,level:r.level,payload:r.data}));
    });
    let artifact = product.open(&source);
    assert_not_protected(&artifact);
    let range = TextRange { paragraph_id:first_paragraph(&artifact).id.clone(),start:0,end:3 };
    let edited = product.apply(&artifact, vec![Operation::ReplaceText {range,text:"DLTWORD".into()}]).unwrap();
    let saved = product.save(&edited);
    assert!(texts(&inspect::open(&saved).unwrap())[0].ends_with(&suffix));
    let out = inspect::open(&saved).unwrap();
    let runs = records(&out).iter().find(|r| r.tag == 68).unwrap();
    assert_eq!(guard::runs(&runs.payload).collect::<Vec<_>>(), [(0,0),(34,7),(57,0)]);
    let core = edit::open_core(&saved).unwrap();
    let p = &core.document().sections[0].paragraphs[0];
    assert_eq!(p.text,"DLTWORD : ");
    let Some(Control::Field(field)) = p.controls.last() else {panic!()};
    let prompt = field.guide_residue.as_ref().unwrap();
    assert_eq!((prompt.text.as_str(),prompt.char_shape_id),(guide,7));
    assert_eq!(field.field_name(),Some("필드1"));
}
