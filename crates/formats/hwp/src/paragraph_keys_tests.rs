//! Enter, and Backspace at a paragraph's start or Delete at its end, in an HWP document (record 412). Hangul's rules,
//! measured with `tests/hangul-oracle/paragraph_keys.py`: the new paragraph keeps the paragraph shape and style but not the
//! page break, and an empty paragraph made at the end takes the caret's character shape; a join keeps the first paragraph's
//! shapes, or the second's when the first has no text. Each case starts from a saved file, and the result is saved, verified
//! and read again.
use std::collections::BTreeMap;
use std::sync::Mutex;

use designllm_contracts::{
    new_id, sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, CreateRequest, DltError, DltResult, EngineAdapter, EngineContext,
    ErrorCode, FlowBlock, FlowDocument, OpenInput, Operation, Paragraph, ParagraphFormat, Style, StylePatch, TextRange, TextRun,
};
use designllm_render::Renderer;

use crate::{edit, HwpEngine, MIME_HWP};

#[derive(Default)]
struct Mem(Mutex<BTreeMap<String, Vec<u8>>>);

impl AssetStore for Mem {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let hash = sha256(bytes);
        self.0.lock().unwrap().insert(hash.clone(), bytes.to_vec());
        Ok(AssetRef { sha256: hash, mime: mime.to_string(), bytes: bytes.len() as u64 })
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        self.0.lock().unwrap().get(&asset.sha256).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset not stored"))
    }
    fn lookup(&self, hash: &str) -> DltResult<AssetRef> {
        let bytes = self.0.lock().unwrap().get(hash).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset not stored"))?;
        Ok(AssetRef { sha256: hash.to_string(), mime: MIME_HWP.into(), bytes: bytes.len() as u64 })
    }
}

pub(crate) struct Product {
    assets: Mem,
    renderer: Renderer,
    pub(crate) engine: HwpEngine,
}

/// One paragraph of an input file: text, alignment, page break before it, bold graphemes.
struct Spec(&'static str, &'static str, bool, Option<(u32, u32)>);

#[test]
fn memory_audit_hwp_session_borrows_the_input_until_edit() {
    let product = Product::new();
    let mut original = product.open(crate::BLANK_TEMPLATE);
    original.native.as_mut().unwrap().preserved.insert("other".into(), serde_json::json!([42]));
    let id = ids(&original)[0].clone();
    let session = product.engine.session(&original, &product.ctx()).unwrap();
    assert!(std::ptr::eq(&*session.body, flow(&original)));
    let edited = product.apply(&original, vec![Operation::ReplaceText { range: TextRange { paragraph_id: id, start: 0, end: 0 }, text: "new".into() }]).unwrap();
    assert_eq!(edited.native.as_ref().unwrap().preserved["other"], serde_json::json!([42]));
    assert_eq!(designllm_flow::logical_text(body(&original)[0]), "");
    let reopened = product.open(&product.save(&edited));
    assert_eq!(designllm_flow::logical_text(body(&reopened)[0]), "new");
}

#[test]
fn scale_audit_inspect_preserves_native_location_and_validates_all_mappings() {
    let product = Product::new();
    let mut artifact = product.open(crate::BLANK_TEMPLATE);
    let id = flow(&artifact).sections[0].id.clone();
    let inspected = product.engine.inspect(&artifact, std::slice::from_ref(&id)).unwrap();
    let mappings = &mut artifact.native.as_mut().unwrap().mappings;
    assert_eq!(inspected["nodes"][0]["native"], mappings[&id]);
    mappings.insert("invalid".into(), serde_json::Value::Null);
    assert_eq!(product.engine.inspect(&artifact, &[]).unwrap_err().code, ErrorCode::IntegrityError);
}

impl Product {
    pub(crate) fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        Product { assets: Mem::default(), renderer: Renderer::bundled_only(&dir).unwrap(), engine: HwpEngine::default() }
    }

    pub(crate) fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    pub(crate) fn open(&self, bytes: &[u8]) -> Artifact {
        let asset = self.assets.put(bytes, MIME_HWP).unwrap();
        self.engine.open(&OpenInput { kind: ArtifactKind::Hwp, title: "paragraph keys".into(), asset }, &self.ctx()).unwrap()
    }

    pub(crate) fn apply(&self, artifact: &Artifact, ops: Vec<Operation>) -> DltResult<Artifact> {
        Ok(self.engine.prepare_change(artifact, &ops, &self.ctx())?.artifact)
    }

    /// The saved file of `artifact`, verified as a save is.
    pub(crate) fn save(&self, artifact: &Artifact) -> Vec<u8> {
        let saved = self.engine.encode_native(artifact, &self.ctx()).unwrap();
        let report = self.engine.verify_saved(artifact, &saved.bytes, &self.ctx()).unwrap();
        let blocking: Vec<&str> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.as_str()).collect();
        assert!(blocking.is_empty(), "save verification: {blocking:?}");
        if let Ok(dir) = std::env::var("DLT_SPLIT_DUMP") {
            let path = std::path::Path::new(&dir).join(format!("hwp-{}.hwp", artifact.id));
            std::fs::write(path, &saved.bytes).unwrap();
        }
        saved.bytes
    }

    /// A saved file with the paragraphs of `specs`, opened again.
    fn file(&self, specs: &[Spec]) -> Artifact {
        let bytes = self.file_bytes(specs);
        self.open(&bytes)
    }

    /// A saved file with the paragraphs of `specs`.
    fn file_bytes(&self, specs: &[Spec]) -> Vec<u8> {
        let mut artifact = self.engine.create(&CreateRequest { kind: ArtifactKind::Hwp, title: "input".into(), size: None, template: None }, &self.ctx()).unwrap();
        for (i, Spec(text, align, page_break, bold)) in specs.iter().enumerate() {
            let id = match body(&artifact).get(i) {
                Some(p) if i == 0 => p.id.clone(),
                _ => {
                    let section_id = flow(&artifact).sections[0].id.clone();
                    let block = Paragraph { id: new_id(), runs: Vec::new(), style_ref: None, format: ParagraphFormat::default() };
                    let id = block.id.clone();
                    artifact = self.apply(&artifact, vec![Operation::InsertFlowBlock { section_id, index: i as u32, block: FlowBlock::Paragraph(block) }]).unwrap();
                    id
                }
            };
            let mut ops = Vec::new();
            if !text.is_empty() {
                ops.push(Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start: 0, end: 0 }, text: (*text).into() });
            }
            let mut format = body(&artifact)[i].format.clone();
            format.align = (*align).into();
            format.page_break_before = *page_break;
            ops.push(Operation::SetParagraphFormat { paragraph_id: id.clone(), format });
            // A paragraph inserted after a bold one starts bold: each paragraph sets its own weight.
            if !text.is_empty() {
                let end = text.chars().count() as u32;
                ops.push(Operation::SetTextStyleRange { range: TextRange { paragraph_id: id.clone(), start: 0, end }, patch: StylePatch { bold: Some(false), ..StylePatch::default() } });
            }
            if let Some((start, end)) = bold {
                ops.push(Operation::SetTextStyleRange { range: TextRange { paragraph_id: id.clone(), start: *start, end: *end }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } });
            }
            artifact = self.apply(&artifact, ops).unwrap();
        }
        self.save(&artifact)
    }

    /// `artifact` after `ops`, saved and opened again: its paragraphs as read, and the saved file's rhwp model.
    fn after(&self, artifact: &Artifact, ops: Vec<Operation>) -> (Artifact, Vec<Read>, rhwp::model::document::Document) {
        let changed = self.apply(artifact, ops).unwrap();
        let bytes = self.save(&changed);
        let reopened = self.open(&bytes);
        let read = body(&reopened).into_iter().map(read).collect();
        let doc = edit::open_core(&bytes).unwrap().document().clone();
        (changed, read, doc)
    }
}

pub(crate) fn flow(artifact: &Artifact) -> &FlowDocument {
    let ArtifactBody::Flow(flow) = &artifact.body else { panic!("flow body") };
    flow
}

fn body(artifact: &Artifact) -> Vec<&Paragraph> {
    flow(artifact).sections[0].blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p), _ => None }).collect()
}

/// A paragraph as read: text, alignment, page break, bold of each character.
#[derive(Debug, PartialEq)]
struct Read(String, String, bool, String);

fn read(p: &Paragraph) -> Read {
    let text: String = p.runs.iter().map(|r| r.text.as_str()).collect();
    let bold: String = p.runs.iter().flat_map(|r: &TextRun| r.text.chars().map(move |_| if style_bold(&r.style) { 'B' } else { '-' })).collect();
    Read(text, p.format.align.clone(), p.format.page_break_before, bold)
}

fn style_bold(style: &Style) -> bool { style.bold }

fn r(text: &str, align: &str, page_break: bool, bold: &str) -> Read { Read(text.into(), align.into(), page_break, bold.into()) }

fn ids(artifact: &Artifact) -> Vec<String> { body(artifact).iter().map(|p| p.id.clone()).collect() }

/// `가나`|`다라` (centred, page break, `다라` bold): `가나` keeps the page break, `다라` is centred and bold without it, and
/// both paragraphs have the same paragraph shape and style. Enter at the end of `다라` then makes an empty paragraph with
/// the bold character shape of the caret.
#[test]
fn enter_in_the_middle_keeps_the_shapes_and_not_the_page_break() {
    let product = Product::new();
    let file = product.file(&[Spec("가나다라", "center", true, Some((2, 4)))]);
    let first = ids(&file)[0].clone();
    let second = new_id();
    let (split, read, doc) = product.after(&file, vec![Operation::SplitParagraph { paragraph_id: first.clone(), offset: 2, new_paragraph_id: second.clone() }]);
    assert_eq!(read, [r("가나", "center", true, "--"), r("다라", "center", false, "BB")]);
    assert_eq!(ids(&split), [first.clone(), second.clone()], "the new paragraph has the id asked for");
    let paras = &doc.sections[0].paragraphs;
    assert_eq!((paras[0].para_shape_id, paras[0].style_id), (paras[1].para_shape_id, paras[1].style_id));
    let bold_shape = paras[1].char_shapes[0].char_shape_id;
    let third = new_id();
    let (_, read, doc) = product.after(&split, vec![Operation::SplitParagraph { paragraph_id: second, offset: 2, new_paragraph_id: third }]);
    assert_eq!(read, [r("가나", "center", true, "--"), r("다라", "center", false, "BB"), r("", "center", false, "")]);
    let empty = &doc.sections[0].paragraphs[2];
    assert_eq!(empty.char_shapes.iter().map(|c| c.char_shape_id).collect::<Vec<_>>(), [bold_shape], "the caret's character shape");
}

/// Enter at the start of the section's first paragraph: the empty first paragraph keeps the section definition and the page
/// break; the text follows in the new paragraph.
#[test]
fn enter_at_the_start_of_the_first_paragraph() {
    let product = Product::new();
    let file = product.file(&[Spec("가나", "right", false, None), Spec("끝", "left", false, None)]);
    let [first, end] = <[String; 2]>::try_from(ids(&file)).unwrap();
    let second = new_id();
    let (split, read, doc) = product.after(&file, vec![Operation::SplitParagraph { paragraph_id: first.clone(), offset: 0, new_paragraph_id: second.clone() }]);
    assert_eq!(read, [r("", "right", false, ""), r("가나", "right", false, "--"), r("끝", "left", false, "-")]);
    assert_eq!(ids(&split), [first, second, end], "the paragraphs after the split keep their ids");
    let controls = |k: usize| doc.sections[0].paragraphs[k].controls.len();
    assert!(controls(0) >= 1 && controls(1) == 0, "the section definition stays in the first paragraph");
}

/// Backspace at the start of `다라` (right, bold) after `가나` (centred, page break), then `끝`: `가나다라` centred with the
/// page break, `다라` still bold, `끝` as it was. Delete at the end of `가나` does the same.
#[test]
fn joining_two_paragraphs_of_a_file_keeps_the_first_shape() {
    let product = Product::new();
    let file = product.file(&[Spec("가나", "center", true, None), Spec("다라", "right", false, Some((0, 2))), Spec("끝", "left", false, None)]);
    let [first, second, end] = <[String; 3]>::try_from(ids(&file)).unwrap();
    let (joined, read, _) = product.after(&file, vec![Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: second }]);
    assert_eq!(read, [r("가나다라", "center", true, "--BB"), r("끝", "left", false, "-")]);
    assert_eq!(ids(&joined), [first, end], "the first paragraph stays, and the one after keeps its id");
}

/// An empty paragraph (left) before `다라` (centred, page break, bold): the join keeps `다라` with its own shapes. A
/// paragraph with text before an empty one (right, page break) keeps its own, without the page break.
#[test]
fn a_join_with_an_empty_paragraph_keeps_the_shape_of_the_one_with_text() {
    let product = Product::new();
    let file = product.file(&[Spec("가나", "left", false, None), Spec("", "left", false, None), Spec("다라", "center", true, Some((0, 2)))]);
    let [_, empty, text] = <[String; 3]>::try_from(ids(&file)).unwrap();
    let (joined, read, _) = product.after(&file, vec![Operation::MergeParagraphs { paragraph_id: empty, next_id: text.clone() }]);
    assert_eq!(read, [r("가나", "left", false, "--"), r("다라", "center", true, "BB")]);
    assert_eq!(ids(&joined)[1], text, "the paragraph with text stays");

    let file = product.file(&[Spec("가나", "center", false, None), Spec("", "right", true, None), Spec("끝", "left", false, None)]);
    let [first, empty, _] = <[String; 3]>::try_from(ids(&file)).unwrap();
    let (_, read, _) = product.after(&file, vec![Operation::MergeParagraphs { paragraph_id: first, next_id: empty }]);
    assert_eq!(read, [r("가나", "center", false, "--"), r("끝", "left", false, "-")]);
}

/// A section's empty first paragraph holds the section definition: joined to `가나` (centred, page break, bold) it stays,
/// with the text and the shapes of `가나`, and takes its id; the section definition stays first.
#[test]
fn joining_into_the_empty_first_paragraph_keeps_the_second_shape() {
    let product = Product::new();
    let file = product.file(&[Spec("", "left", false, None), Spec("가나", "center", true, Some((0, 2))), Spec("끝", "right", false, None)]);
    let [head, next, end] = <[String; 3]>::try_from(ids(&file)).unwrap();
    let (joined, read, doc) = product.after(&file, vec![Operation::MergeParagraphs { paragraph_id: head, next_id: next.clone() }]);
    assert_eq!(read, [r("가나", "center", true, "BB"), r("끝", "right", false, "-")]);
    assert_eq!(ids(&joined), [next, end], "the paragraph with text keeps its id");
    let first = &doc.sections[0].paragraphs[0];
    assert!(first.controls.iter().any(|c| matches!(c, rhwp::model::control::Control::SectionDef(_))), "the section definition stays first");
    let end_shape = doc.sections[0].paragraphs[1].style_id;
    assert_eq!(first.style_id, end_shape, "the style of the joined paragraph");
}

/// A saved file with `앞` and a one-cell table whose cell holds `first` (centred, its last two characters bold) and `마바`
/// (right), opened again. The cell's second paragraph is made with Enter at the end of the first (record 452).
fn cell_file(product: &Product, first: &str) -> Artifact {
    let mut artifact = product.file(&[Spec("앞", "left", false, None)]);
    let section_id = flow(&artifact).sections[0].id.clone();
    let cell = designllm_contracts::TableCell {
        id: new_id(),
        blocks: vec![FlowBlock::Paragraph(Paragraph { id: new_id(), runs: vec![TextRun { id: new_id(), text: first.into(), style: Style::default(), protected: false }], style_ref: None, format: ParagraphFormat::default() })],
        column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default(),
    };
    let grid = designllm_contracts::Table { id: new_id(), column_widths: vec![20000 * designllm_contracts::EMU_PER_HWPUNIT], rows: vec![vec![cell]], style: Style::default() };
    artifact = product.apply(&artifact, vec![Operation::InsertFlowBlock { section_id, index: 1, block: FlowBlock::Table(grid) }]).unwrap();
    let head = cell_ids(&artifact)[0].clone();
    let second = new_id();
    let length = first.chars().count() as u32;
    let mut ops = vec![
        Operation::SplitParagraph { paragraph_id: head.clone(), offset: length, new_paragraph_id: second.clone() },
        Operation::ReplaceText { range: TextRange { paragraph_id: second.clone(), start: 0, end: 0 }, text: "마바".into() },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: second.clone(), start: 0, end: 2 }, patch: StylePatch { bold: Some(false), ..StylePatch::default() } },
    ];
    for (id, align) in [(&head, "center"), (&second, "right")] {
        let format = ParagraphFormat { align: align.into(), ..Default::default() };
        ops.push(Operation::SetParagraphFormat { paragraph_id: id.clone(), format });
    }
    if length >= 2 {
        ops.push(Operation::SetTextStyleRange { range: TextRange { paragraph_id: head, start: length - 2, end: length }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } });
    }
    artifact = product.apply(&artifact, ops).unwrap();
    product.open(&product.save(&artifact))
}

#[test]
fn empty_page_break_head_yields_to_the_following_paragraph() {
    let product = Product::new();
    let file = product.file(&[Spec("", "left", true, None), Spec("가나", "center", false, Some((0, 2)))]);
    let [head, next] = <[String; 2]>::try_from(ids(&file)).unwrap();
    let joined = product.apply(&file, vec![Operation::MergeParagraphs { paragraph_id: head, next_id: next.clone() }]).unwrap();
    assert_eq!(ids(&joined), [next]);
    let bytes = save_case(&product, &joined, "empty_break");
    assert_eq!(read(body(&product.open(&bytes))[0]), r("가나", "center", false, "BB"));
    let core = edit::open_core(&bytes).unwrap();
    let p = &core.document().sections[0].paragraphs[0];
    assert_eq!(p.raw_break_type & 4, 0);
    assert!(p.controls.iter().any(|c| matches!(c, rhwp::model::control::Control::SectionDef(_))));
}

fn inline_file(product: &Product, cell: bool, text: &str, ranges: &[(u32, u32, u32)]) -> Artifact {
    let file = if cell { cell_file(product, "") } else { product.file(&[Spec("", "distribute", false, None)]) };
    let mut core = edit::open_core(&product.save(&file)).unwrap();
    if !cell { core.apply_para_format_native(0, 0, r#"{"pageBreakBefore":true,"marginLeft":2400,"marginRight":1200}"#).unwrap(); }
    let s = &mut core.document_mut().sections[0];
    s.raw_stream = None;
    let p = if cell {
        let rhwp::model::control::Control::Table(t) = &mut s.paragraphs[1].controls[0] else { panic!() };
        &mut t.cells[0].paragraphs[0]
    } else { &mut s.paragraphs[0] };
    p.insert_text_at(0, text);
    if text.contains('\t') { p.tab_extended = vec![[2092, 0, 256, 0, 0, 0, 9]]; }
    let base = 8 * p.controls.len() as u32;
    p.range_tags = ranges.iter().map(|&(start, end, tag)| rhwp::model::paragraph::RangeTag { start: start + base, end: end + base, tag }).collect();
    let bytes = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
    product.open(&crate::compressed::add_trailers(bytes).unwrap())
}

fn key_ids(file: &Artifact, cell: bool) -> Vec<String> { if cell { cell_ids(file) } else { ids(file) } }

fn remove_anchored(product: &Product, file: &Artifact, name: &str) {
    let object = flow(file).sections[0].blocks.iter().find(|b| matches!(b, FlowBlock::Table(_) | FlowBlock::Image(_))).unwrap();
    let node_id = designllm_flow::tree::block_id(object).to_owned();
    let expected: Vec<_> = body(file).into_iter().map(read).collect();
    let removed = product.apply(file, vec![Operation::RemoveNode { node_id }]).unwrap();
    assert_eq!(ids(&removed), ids(file));
    let bytes = save_case(product, &removed, name);
    let reopened = product.open(&bytes);
    assert_eq!(body(&reopened).into_iter().map(read).collect::<Vec<_>>(), expected);
    assert_eq!(flow(&reopened).sections[0].blocks.len(), expected.len());
    let core = edit::open_core(&bytes).unwrap();
    assert!(core.document().sections[0].paragraphs.iter().all(|p| p.control_mask & 0x800 == 0));
}

#[test]
fn anchored_object_removal_keeps_text_and_page_controls() {
    use designllm_contracts::{Node, NodeKind, Rect, EMU_PER_HWPUNIT};
    let product = Product::new();
    let file = product.file(&[Spec("앞", "center", false, None), Spec("끝", "right", false, None)]);
    let asset = product.ctx().assets.put(include_bytes!("../../../../fixtures/assets/pixel.png"), "image/png").unwrap();
    let image = Node {
        id: new_id(), kind: NodeKind::Image, bounds: Rect { x: 0, y: 0, width: 8504 * EMU_PER_HWPUNIT, height: 5669 * EMU_PER_HWPUNIT },
        text: String::new(), style: Style::default(), asset: Some(asset), children: vec![], layout: None, interactions: vec![],
        variants: Default::default(), ext: Default::default(),
    };
    let picture = product.apply(&file, vec![Operation::InsertFlowBlock {
        section_id: flow(&file).sections[0].id.clone(), index: 1, block: FlowBlock::Image(image),
    }]).unwrap();
    for (file, name) in [(picture, "removed_picture"), (cell_file(&product, "칸"), "removed_table")] {
        let mut core = edit::open_core(&product.save(&file)).unwrap();
        core.merge_paragraph_native(0, 1).unwrap();
        let bytes = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
        let shared = product.open(&crate::compressed::add_trailers(bytes).unwrap());
        remove_anchored(&product, &shared, name);
        let node_id = designllm_flow::tree::block_id(&flow(&shared).sections[0].blocks[1]).to_owned();
        let paragraphs = ids(&shared);
        let joined = product.apply(&shared, vec![
            Operation::RemoveNode { node_id },
            Operation::MergeParagraphs { paragraph_id: paragraphs[0].clone(), next_id: paragraphs[1].clone() },
        ]).unwrap();
        let reopened = product.open(&save_case(&product, &joined, &format!("{name}_joined")));
        assert_eq!(body(&reopened).len(), 1);
        assert_eq!(read(body(&reopened)[0]).0, if name == "removed_picture" { "앞끝" } else { "앞" });
    }
}

#[test]
#[ignore = "DLT_HWP_KEYS_SOURCE contains Hangul 11 picture and table hosts"]
fn hangul_object_files() {
    let dir = std::path::PathBuf::from(std::env::var("DLT_HWP_KEYS_SOURCE").unwrap());
    let product = Product::new();
    for name in ["mixed_picture", "anchor_table"] {
        let file = product.open(&std::fs::read(dir.join(format!("{name}.hwp"))).unwrap());
        remove_anchored(&product, &file, &format!("real_removed_{name}"));
    }
}

#[test]
fn body_and_cell_move_tabs_and_breaks_and_clear_the_tail_shape_break() {
    let product = Product::new();
    for cell in [false, true] {
        let name = if cell { "cell" } else { "body" };
        let file = inline_file(&product, cell, "A\tB\nC", &[]);
        let paragraph_id = key_ids(&file, cell)[0].clone();
        let split = product.apply(&file, vec![Operation::SplitParagraph { paragraph_id, offset: 1, new_paragraph_id: new_id() }]).unwrap();
        let bytes = save_case(&product, &split, &format!("{name}_split"));
        let split = product.open(&bytes);
        let (head, tail) = {
            let ids = key_ids(&split, cell);
            (ids[0].clone(), ids[1].clone())
        };
        for (id, text, pb) in [(&head, "A", !cell), (&tail, "\tB\nC", false)] {
            let p = designllm_flow::find_paragraph(flow(&split), id).unwrap();
            assert_eq!((read(p).0.as_str(), p.format.page_break_before), (text, pb));
        }
        let joined = product.apply(&split, vec![Operation::MergeParagraphs { paragraph_id: head, next_id: tail }]).unwrap();
        let joined_bytes = save_case(&product, &joined, &format!("{name}_joined"));
        for (data, expected) in [(&bytes, vec![0, 0x600]), (&joined_bytes, vec![0x600])] {
            let core = edit::open_core(data).unwrap();
            let paras = &core.document().sections[0].paragraphs;
            let paras = if cell {
                let rhwp::model::control::Control::Table(t) = &paras[1].controls[0] else { panic!() };
                &t.cells[0].paragraphs
            } else { paras };
            let masks: Vec<_> = paras.iter().take(expected.len()).map(|p| p.control_mask).collect();
            let mut expected = expected;
            if !cell { expected[0] |= 4; }
            assert_eq!(masks, expected);
            assert_eq!(paras.iter().flat_map(|p| &p.tab_extended).copied().collect::<Vec<_>>(), [[2092, 0, 256, 0, 0, 0, 9]]);
        }
        let reopened = product.open(&joined_bytes);
        let p = designllm_flow::find_paragraph(flow(&reopened), &key_ids(&reopened, cell)[0]).unwrap();
        assert_eq!(read(p).0, "A\tB\nC");
        assert_eq!(p.format.page_break_before, !cell);
    }
}

#[test]
fn highlight_ranges_are_cut_and_rejoined_without_moving_opaque_tags() {
    let product = Product::new();
    let yellow = 0x0200ffff;
    for cell in [false, true] {
        let name = if cell { "cell" } else { "body" };
        let file = inline_file(&product, cell, "ABCD", &[(1, 3, yellow)]);
        let paragraph_id = key_ids(&file, cell)[0].clone();
        let op = Operation::SplitParagraph { paragraph_id, offset: 2, new_paragraph_id: new_id() };
        let split = product.apply(&file, vec![op]).unwrap();
        let bytes = save_case(&product, &split, &format!("{name}_highlight_split"));
        let positions = |bytes: &[u8]| {
            let core = edit::open_core(bytes).unwrap();
            let paras = &core.document().sections[0].paragraphs;
            let paras = if cell {
                let rhwp::model::control::Control::Table(t) = &paras[1].controls[0] else { panic!() };
                &t.cells[0].paragraphs
            } else { paras };
            paras.iter().flat_map(|p| p.range_tags.iter().map(|r| (r.start, r.end, r.tag))).collect::<Vec<_>>()
        };
        let base = if cell { 0 } else { 16 };
        assert_eq!(positions(&bytes), [(base + 1, base + 2, yellow), (0, 1, yellow)]);
        let split = product.open(&bytes);
        let ids = key_ids(&split, cell);
        let join = Operation::MergeParagraphs { paragraph_id: ids[0].clone(), next_id: ids[1].clone() };
        let joined = product.apply(&split, vec![join]).unwrap();
        assert_eq!(positions(&save_case(&product, &joined, &format!("{name}_highlight_join"))), [(base + 1, base + 3, yellow)]);
    }
    let file = inline_file(&product, false, "ABCD", &[(1, 3, 0x01000003)]);
    let op = Operation::SplitParagraph { paragraph_id: ids(&file)[0].clone(), offset: 2, new_paragraph_id: new_id() };
    assert!(product.apply(&file, vec![op]).is_err());
}

#[test]
fn title_mark_moves_but_a_field_is_refused() {
    let product = Product::new();
    let mut core = edit::open_core(&product.file_bytes(&[Spec("ABCD", "left", false, None)])).unwrap();
    let s = &mut core.document_mut().sections[0];
    s.raw_stream = None;
    let p = &mut s.paragraphs[0];
    p.title_marks.push(rhwp::model::paragraph::TitleMark { char_idx: 2, ignore: true });
    for off in &mut p.char_offsets[2..] { *off += 8; }
    p.char_count += 8;
    let bytes = rhwp::serializer::serialize_hwp_with_report(core.document()).unwrap().into_bytes();
    let file = product.open(&crate::compressed::add_trailers(bytes).unwrap());
    let paragraph_id = ids(&file)[0].clone();
    let next_id = new_id();
    let op = Operation::SplitParagraph { paragraph_id: paragraph_id.clone(), offset: 1, new_paragraph_id: next_id.clone() };
    let split = product.apply(&file, vec![op.clone()]).unwrap();
    let bytes = save_case(&product, &split, "title_split");
    let core = edit::open_core(&bytes).unwrap();
    assert_eq!(core.document().sections[0].paragraphs[1].title_marks[0].char_idx, 1);
    let joined = product.apply(&split, vec![Operation::MergeParagraphs { paragraph_id: paragraph_id.clone(), next_id }]).unwrap();
    let bytes = save_case(&product, &joined, "title_join");
    assert_eq!(edit::open_core(&bytes).unwrap().document().sections[0].paragraphs[0].title_marks[0].char_idx, 2);
    let field = Operation::InsertHyperlink {
        range: TextRange { paragraph_id, start: 0, end: 1 }, url: "https://example.org".into(), tooltip: None,
    };
    let linked = product.apply(&file, vec![field]).unwrap();
    assert!(product.apply(&linked, vec![op]).is_err());
}

#[test]
#[ignore = "DLT_HWP_KEYS_SOURCE contains the four Hangul 11 inputs in hwp-parity-model.md"]
fn hangul_inline_files() {
    let dir = std::path::PathBuf::from(std::env::var("DLT_HWP_KEYS_SOURCE").unwrap());
    let product = Product::new();
    let file = product.open(&std::fs::read(dir.join("section1.hwp")).unwrap());
    let mut current = file;
    for count in 2..=3 {
        let section_id = flow(&current).sections.last().unwrap().id.clone();
        let split = product.apply(&current, vec![Operation::InsertSectionBreak { section_id, index: 1 }]).unwrap();
        current = product.open(&save_case(&product, &split, &format!("real_sections{count}")));
        assert_eq!(flow(&current).sections.len(), count);
        assert_eq!(product.engine.layout(&current, &product.ctx()).unwrap().pages.len(), count);
    }
    for (name, cell, offset) in [("body_join", false, 1), ("cell_join", true, 1), ("range", false, 2)] {
        let file = product.open(&std::fs::read(dir.join(format!("{name}.hwp"))).unwrap());
        let paragraph_id = key_ids(&file, cell)[0].clone();
        let next_id = new_id();
        let op = Operation::SplitParagraph { paragraph_id, offset, new_paragraph_id: next_id };
        let split = product.apply(&file, vec![op]).unwrap();
        let split = product.open(&save_case(&product, &split, &format!("real_{name}_split")));
        let ps = key_ids(&split, cell);
        let op = Operation::MergeParagraphs { paragraph_id: ps[0].clone(), next_id: ps[1].clone() };
        let joined = product.apply(&split, vec![op]).unwrap();
        let joined = product.open(&save_case(&product, &joined, &format!("real_{name}_merge")));
        assert_eq!(key_ids(&joined, cell).len(), key_ids(&file, cell).len());
    }
}

#[test]
fn section_before_table_keeps_the_cell_addressable() {
    let product = Product::new();
    let file = cell_file(&product, "가나");
    let section_id = flow(&file).sections[0].id.clone();
    let paragraph_id = cell_ids(&file)[0].clone();
    let changed = product.apply(&file, vec![
        Operation::InsertSectionBreak { section_id, index: 1 },
        Operation::ReplaceText { range: TextRange { paragraph_id, start: 2, end: 2 }, text: "!".into() },
    ]).unwrap();
    let saved = product.open(&save_case(&product, &changed, "sections_table"));
    let FlowBlock::Table(t) = &flow(&saved).sections[1].blocks[0] else { panic!() };
    let FlowBlock::Paragraph(p) = &t.rows[0][0].blocks[0] else { panic!() };
    assert_eq!(read(p).0, "가나!");
}

#[test]
fn section_breaks_move_paragraphs_and_keep_section_ids() {
    let product = Product::new();
    let file = product.file(&[Spec("A", "left", false, None), Spec("B", "center", false, None), Spec("C", "right", false, None)]);
    let original = ids(&file);
    let section_id = flow(&file).sections[0].id.clone();
    let split = |index| Operation::InsertSectionBreak { section_id: section_id.clone(), index };
    for invalid in [0, 3, 4] { assert!(product.apply(&file, vec![split(invalid)]).is_err()); }
    let two = product.apply(&file, vec![split(2)]).unwrap();
    let last = flow(&two).sections[1].id.clone();
    let three = product.apply(&two, vec![split(1)]).unwrap();
    assert_eq!(flow(&three).sections[2].id, last);
    for (artifact, counts, name) in [(&two, vec![2, 1], "sections2"), (&three, vec![1, 1, 1], "sections3")] {
        let ps = flow(artifact).sections.iter().flat_map(|s| &s.blocks).map(designllm_flow::tree::block_id);
        assert!(ps.eq(original.iter().map(String::as_str)));
        let bytes = save_case(&product, artifact, name);
        let h = crate::inspect::open(&bytes).unwrap();
        assert_eq!(h.declared_section_count(), Some(counts.len() as u16));
        assert_eq!(h.section_paths().len(), counts.len());
        assert!(h.doc_info_consistency().is_empty());
        let mut changed = h.clone();
        changed.records.get_mut("/BodyText/Section1").unwrap()[0].payload[11] = 0;
        assert!(crate::guard::check_record_edit(&h, &changed).is_err());
        let mut extra = h.clone();
        extra.streams.insert("/unexpected".into(), h.streams["/DocInfo"].clone());
        assert!(crate::guard::check_record_edit(&h, &extra).is_err());
        let core = edit::open_core(&bytes).unwrap();
        for (sec, &n) in core.document().sections.iter().zip(&counts) {
            assert_eq!(sec.paragraphs.len(), n);
            let head = &sec.paragraphs[0];
            assert_eq!(head.control_mask, 4);
            assert_eq!(head.raw_break_type, 3);
            assert_eq!(head.controls.iter().filter_map(crate::view::control_id).collect::<Vec<_>>(), ["secd", "cold"]);
        }
        let opened = product.open(&bytes);
        assert_eq!(product.save(&opened), bytes);
        assert_eq!(product.engine.layout(&opened, &product.ctx()).unwrap().pages.len(), counts.len());
        let texts: Vec<_> = flow(&opened).sections.iter().flat_map(|s| &s.blocks).filter_map(|b| match b {
            FlowBlock::Paragraph(p) => Some(read(p)), _ => None,
        }).collect();
        assert_eq!(texts, [r("A", "left", false, "-"), r("B", "center", false, "-"), r("C", "right", false, "-")]);
    }
    let op = Operation::ReplaceText { range: TextRange { paragraph_id: original[2].clone(), start: 1, end: 1 }, text: "!".into() };
    let edited = product.apply(&three, vec![op]).unwrap();
    let after = product.open(&save_case(&product, &edited, "sections_edited"));
    let FlowBlock::Paragraph(p) = &flow(&after).sections[2].blocks[0] else { panic!() };
    assert_eq!(read(p).0, "C!");
}

fn save_case(product: &Product, artifact: &Artifact, name: &str) -> Vec<u8> {
    let bytes = product.save(artifact);
    if let Ok(dir) = std::env::var("DLT_HWP_AUTHOR_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwp")), &bytes).unwrap();
    }
    bytes
}

#[test]
fn distribute_and_margins_survive_authoring_and_format_changes() {
    let product = Product::new();
    let file = product.file(&[Spec("가나다라", "left", false, None)]);
    let section_id = flow(&file).sections[0].id.clone();
    let format = ParagraphFormat { align: "distribute".into(), left_indent: crate::project::hu(1200), right_indent: crate::project::hu(600), ..ParagraphFormat::default() };
    let paragraph = |text: &str| FlowBlock::Paragraph(Paragraph {
        id: new_id(), runs: vec![TextRun::new(new_id(), text.to_owned())], style_ref: None, format: format.clone(),
    });
    let cell = designllm_contracts::TableCell { id: new_id(), blocks: vec![paragraph("칸")], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() };
    let grid = designllm_contracts::Table { id: new_id(), column_widths: vec![20000 * designllm_contracts::EMU_PER_HWPUNIT], rows: vec![vec![cell]], style: Style::default() };
    let set = |format| Operation::SetParagraphFormat { paragraph_id: body(&file)[0].id.clone(), format };
    for invalid in [ParagraphFormat { align: "distribute_space".into(), ..format.clone() }, ParagraphFormat { right_indent: i64::MIN, ..format.clone() }] {
        assert!(product.apply(&file, vec![set(invalid)]).is_err());
    }
    let edited = product.apply(&file, vec![
        Operation::InsertFlowBlock { section_id: section_id.clone(), index: 1, block: FlowBlock::Table(grid) },
        Operation::InsertFlowBlock { section_id, index: 1, block: paragraph("마바") },
        set(format.clone()),
    ]).unwrap();
    let bytes = save_case(&product, &edited, "distribute");
    let reopened = product.open(&bytes);
    let FlowBlock::Paragraph(cp) = &cell_of(&reopened).blocks[0] else { panic!() };
    for p in [body(&reopened)[0], body(&reopened)[1], cp] {
        assert_eq!(p.format.align, "distribute");
        assert_eq!((p.format.left_indent, p.format.right_indent), (format.left_indent, format.right_indent));
    }
    let core = edit::open_core(&bytes).unwrap();
    let shape = &core.document().doc_info.para_shapes[core.document().sections[0].paragraphs[0].para_shape_id as usize];
    assert_eq!((crate::view::alignment_code(&shape.alignment), shape.margin_left, shape.margin_right), (4, 2400, 1200));
    let restored = product.apply(&edited, vec![set(ParagraphFormat { align: "justify".into(), ..Default::default() })]).unwrap();
    let reopened = product.open(&save_case(&product, &restored, "justify"));
    let p = &body(&reopened)[0].format;
    assert_eq!((p.align.as_str(), p.left_indent, p.right_indent), ("justify", 0, 0));
}

fn cell_of(artifact: &Artifact) -> &designllm_contracts::TableCell {
    let FlowBlock::Table(t) = flow(artifact).sections[0].blocks.iter().find(|b| matches!(b, FlowBlock::Table(_))).expect("the table") else { unreachable!() };
    &t.rows[0][0]
}

fn cell_ids(artifact: &Artifact) -> Vec<String> {
    cell_of(artifact).blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.id.clone()), _ => None }).collect()
}

/// `artifact` after `ops`, saved, verified and opened again: the cell's paragraphs as read.
fn cell_after(product: &Product, artifact: &Artifact, ops: Vec<Operation>) -> (Artifact, Vec<Read>) {
    let changed = product.apply(artifact, ops).unwrap();
    let reopened = product.open(&product.save(&changed));
    let read = cell_of(&reopened).blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(read(p)), _ => None }).collect();
    (changed, read)
}

/// Enter in a table cell (record 452; before, it was refused), as Hangul (`cell_keys.py` enter_mid, enter_end): the new
/// paragraph keeps the paragraph shape, its characters keep theirs, and the paragraphs after it keep their ids.
#[test]
fn enter_in_a_table_cell_splits_its_paragraph() {
    let product = Product::new();
    let file = cell_file(&product, "가나다라");
    let [head, second] = <[String; 2]>::try_from(cell_ids(&file)).unwrap();
    let new = new_id();
    let (split, read) = cell_after(&product, &file, vec![Operation::SplitParagraph { paragraph_id: head.clone(), offset: 2, new_paragraph_id: new.clone() }]);
    assert_eq!(read, [r("가나", "center", false, "--"), r("다라", "center", false, "BB"), r("마바", "right", false, "--")]);
    assert_eq!(cell_ids(&split), [head.clone(), new.clone(), second.clone()]);
    // The paragraph after the new one is found by its id.
    let (_, read) = cell_after(&product, &split, vec![Operation::ReplaceText { range: TextRange { paragraph_id: second, start: 2, end: 2 }, text: "사".into() }]);
    assert_eq!(read[2].0, "마바사");
}

/// Backspace at the start of `마바` and Delete at the end of `가나다라` in a table cell join them with the first one's shapes;
/// after an empty first paragraph, `마바` keeps its own (right) and its id, as Hangul (`cell_keys.py` back_join,
/// back_empty_first).
#[test]
fn joins_in_a_table_cell_keep_the_shape_of_the_paragraph_with_text() {
    let product = Product::new();
    let file = cell_file(&product, "가나다라");
    let [head, second] = <[String; 2]>::try_from(cell_ids(&file)).unwrap();
    let (joined, read) = cell_after(&product, &file, vec![Operation::MergeParagraphs { paragraph_id: head.clone(), next_id: second }]);
    assert_eq!(read, [r("가나다라마바", "center", false, "--BB--")]);
    assert_eq!(cell_ids(&joined), [head]);

    let file = cell_file(&product, "");
    let [head, second] = <[String; 2]>::try_from(cell_ids(&file)).unwrap();
    let (joined, read) = cell_after(&product, &file, vec![Operation::MergeParagraphs { paragraph_id: head, next_id: second.clone() }]);
    assert_eq!(read, [r("마바", "right", false, "--")]);
    assert_eq!(cell_ids(&joined), [second]);
}

/// Enter at the end of a cell's paragraph and Backspace in the new paragraph leave the file as it was: the save writes the
/// original bytes and is accepted, since the edited document reads as the file does (record 452).
#[test]
fn enter_then_backspace_in_a_table_cell_saves_the_file_as_it_was() {
    let product = Product::new();
    let file = cell_file(&product, "가나다라");
    let original = product.save(&file);
    let head = cell_ids(&file)[0].clone();
    let new = new_id();
    let split = product.apply(&file, vec![Operation::SplitParagraph { paragraph_id: head.clone(), offset: 4, new_paragraph_id: new.clone() }]).unwrap();
    let joined = product.apply(&split, vec![Operation::MergeParagraphs { paragraph_id: head, next_id: new }]).unwrap();
    assert_eq!(product.save(&joined), original);
}

/// A paragraph of a saved file as both readers compare it: text, alignment, page break, bold of each character, and for an
/// empty paragraph whether the caret's character shape is bold.
fn file_rows(product: &Product, bytes: &[u8]) -> Vec<(Read, Option<bool>)> {
    let artifact = product.open(bytes);
    let doc = edit::open_core(bytes).unwrap().document().clone();
    body(&artifact).into_iter().zip(&doc.sections[0].paragraphs).map(|(p, native)| {
        let caret = native.text.is_empty().then(|| native.char_shapes.last().is_some_and(|c| crate::view::rhwp_char_style(&doc, c.char_shape_id).bold));
        (read(p), caret)
    }).collect()
}

/// Hangul's keys on an HWP file against the product's (record 412). `DLT_HWP_ORACLE=DIR`: writes `DIR/input.hwp` and the
/// product's result of each case of `tests/hangul-oracle/paragraph_keys.py` `KEY_CASES` as `DIR/product_<case>.hwp`; where
/// `DIR/hangul_<case>.hwp` (`paragraph_keys.py --keys DIR/input.hwp DIR`) is there, both files must read the same.
#[test]
#[ignore]
fn hangul_keys_on_a_file() {
    let Ok(dir) = std::env::var("DLT_HWP_ORACLE") else { return };
    let dir = std::path::PathBuf::from(dir);
    let product = Product::new();
    let input = product.file_bytes(&[Spec("가나다라", "center", true, Some((2, 4))), Spec("마바", "left", false, None)]);
    std::fs::write(dir.join("input.hwp"), &input).unwrap();
    let file = product.open(&input);
    let [first, second] = <[String; 2]>::try_from(ids(&file)).unwrap();
    let split = |offset: u32| Operation::SplitParagraph { paragraph_id: first.clone(), offset, new_paragraph_id: new_id() };
    let join = Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: second.clone() };
    let cases = [("enter_mid", split(2)), ("enter_end", split(4)), ("enter_start", split(0)), ("back_join", join.clone()), ("delete_join", join)];
    let mut compared = 0;
    for (name, op) in cases {
        let changed = product.apply(&file, vec![op]).unwrap();
        let bytes = product.save(&changed);
        std::fs::write(dir.join(format!("product_{name}.hwp")), &bytes).unwrap();
        let ours = file_rows(&product, &bytes);
        println!("{name} product {ours:?}");
        let Ok(theirs) = std::fs::read(dir.join(format!("hangul_{name}.hwp"))) else { continue };
        let theirs = file_rows(&product, &theirs);
        println!("{name} hangul  {theirs:?}");
        assert_eq!(ours, theirs, "{name}");
        compared += 1;
    }
    println!("compared {compared}");
}
