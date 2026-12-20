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

struct Product {
    assets: Mem,
    renderer: Renderer,
    engine: HwpEngine,
}

/// One paragraph of an input file: text, alignment, page break before it, bold graphemes.
struct Spec(&'static str, &'static str, bool, Option<(u32, u32)>);

impl Product {
    fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        Product { assets: Mem::default(), renderer: Renderer::bundled_only(&dir).unwrap(), engine: HwpEngine::default() }
    }

    fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    fn open(&self, bytes: &[u8]) -> Artifact {
        let asset = self.assets.put(bytes, MIME_HWP).unwrap();
        self.engine.open(&OpenInput { kind: ArtifactKind::Hwp, title: "paragraph keys".into(), asset }, &self.ctx()).unwrap()
    }

    fn apply(&self, artifact: &Artifact, ops: Vec<Operation>) -> DltResult<Artifact> {
        Ok(self.engine.prepare_change(artifact, &ops, &self.ctx())?.artifact)
    }

    /// The saved file of `artifact`, verified as a save is.
    fn save(&self, artifact: &Artifact) -> Vec<u8> {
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

fn flow(artifact: &Artifact) -> &FlowDocument {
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
        let mut format = ParagraphFormat::default();
        format.align = align.into();
        ops.push(Operation::SetParagraphFormat { paragraph_id: id.clone(), format });
    }
    if length >= 2 {
        ops.push(Operation::SetTextStyleRange { range: TextRange { paragraph_id: head, start: length - 2, end: length }, patch: StylePatch { bold: Some(true), ..StylePatch::default() } });
    }
    artifact = product.apply(&artifact, ops).unwrap();
    product.open(&product.save(&artifact))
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
