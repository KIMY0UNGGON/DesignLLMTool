//! Replay docs/office/hangul-axes.jsonl for the HWP families: `hwp-table` and `convert` from HWP to HWPX. Every expected
//! value is what Hancom Hangul measured (tests/hangul-oracle/hangul_axes.py); none is written by hand here.
//!
//! The only HWP writer available is the product, so each HWP input is made by this engine from the spec (a blank document,
//! paragraphs, a table and its merges) and its hash must equal the hash of the file Hangul measured. Hangul's reading of
//! that input must equal the spec (`setup`); a different reading is a product defect of the input itself.
//!
//! Compared with Hangul: every cell's address, spans and text and the paragraphs around the table after the edit
//! (`hwp-table`), and the paragraphs and tables of the HWPX the product converts the input to (`convert`). Invariants:
//! `untouched` (the paragraphs outside the edit keep their text) and `hangul-read` (Hangul reads the product's saved file
//! as the product reads it; a file with another hash than the measured one is `stale`). The ratchet and the
//! `DLT_WRITE_KNOWN=1` rewrite work as in crates/formats/hwpx/src/hangul_axes.rs.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use designllm_contracts::{
    new_id, sha256, ArtifactKind, AssetRef, AssetStore, CreateRequest, DltError, DltResult, EngineAdapter, EngineContext, ErrorCode,
    FlowBlock, OfficeEdit, OpenInput, Operation, Paragraph, ParagraphFormat, Style, Table, TableCell, TextRange, TextRun, EMU_PER_HWPUNIT,
};
use designllm_render::Renderer;
use rhwp::model::control::Control;
use serde_json::{json, Value};

use crate::{HwpEngine, MIME_HWP};

const CASES: &str = include_str!("../../../../docs/office/hangul-axes.jsonl");
const KNOWN: &str = include_str!("hangul_axes_known.txt");
/// Text width of the blank template's A4 page (HWPUNIT), split evenly between the columns of an input table.
const TEXT_WIDTH_HU: i64 = 42520;

const WORDS: [&str; 24] = ["한글", "문서의", "쪽", "나눔을", "비교한다", "Layout", "page", "break", "글꼴", "크기와", "줄", "간격을", "2026년", "HWPX",
    "표와", "단락이", "이어진다", "measured", "by", "Hangul", "가나다라", "마바사", "아자차카", "타파하"];

/// `para_text` of the oracle: the text a spec block `{"gen": [i, length]}` stands for.
fn generated(i: usize, length: usize) -> String {
    let (mut out, mut k) = (format!("P{i:02} 한"), i * 7);
    while out.chars().count() < length {
        out.push(' ');
        out.push_str(WORDS[k % WORDS.len()]);
        k += 3;
    }
    out
}

/// The text of a paragraph block of the spec; empty for a table.
fn block_text(block: &Value) -> String {
    match (block.get("gen"), block["p"].as_str()) {
        (Some(g), _) => generated(g[0].as_u64().unwrap() as usize, g[1].as_u64().unwrap() as usize),
        (None, Some(text)) => text.to_string(),
        (None, None) => String::new(),
    }
}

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
    /// Inputs by spec: the cases share a few documents, and each input takes several verified saves.
    inputs: Mutex<BTreeMap<String, Vec<u8>>>,
    assets: Mem,
    renderer: Renderer,
    engine: HwpEngine,
}

fn paragraph(text: &str) -> Paragraph {
    let runs = if text.is_empty() { Vec::new() } else { vec![TextRun { id: new_id(), text: text.into(), style: Style::default(), protected: false }] };
    Paragraph { id: new_id(), runs, style_ref: None, format: ParagraphFormat::default() }
}

fn first_table(artifact: &designllm_contracts::Artifact) -> Option<String> {
    let designllm_contracts::ArtifactBody::Flow(flow) = &artifact.body else { return None };
    flow.sections.iter().flat_map(|s| s.blocks.iter()).find_map(|b| match b {
        FlowBlock::Table(t) => Some(t.id.clone()),
        _ => None,
    })
}

impl Product {
    pub(crate) fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        Product { inputs: Mutex::default(), assets: Mem::default(), renderer: Renderer::bundled_only(&dir).unwrap(), engine: HwpEngine::default() }
    }

    fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    pub(crate) fn open(&self, bytes: &[u8]) -> DltResult<designllm_contracts::Artifact> {
        let asset = self.assets.put(bytes, MIME_HWP)?;
        self.engine.open(&OpenInput { kind: ArtifactKind::Hwp, title: "Hangul axes".into(), asset }, &self.ctx())
    }

    /// Applies the operations, saves, and verifies the save; a blocking verification is a refusal too.
    pub(crate) fn save(&self, artifact: &designllm_contracts::Artifact, ops: &[Operation]) -> Result<(designllm_contracts::Artifact, Vec<u8>), String> {
        let changed = self.engine.prepare_change(artifact, ops, &self.ctx()).map_err(|e| e.message)?.artifact;
        let saved = self.engine.encode_native(&changed, &self.ctx()).map_err(|e| e.message)?;
        let report = self.engine.verify_saved(&changed, &saved.bytes, &self.ctx()).map_err(|e| e.message)?;
        let blocking: Vec<String> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.clone()).collect();
        if !blocking.is_empty() {
            return Err(format!("save verification: {}", blocking.join("; ")));
        }
        Ok((changed, saved.bytes))
    }

    /// The HWP input of a spec, made by this engine: a blank document, the spec's blocks, then the table's merges. The
    /// engine keeps an empty paragraph after an inserted table (`hwp_table_trailing_paragraph`), so the block after a table
    /// is written into that paragraph and the file holds exactly the spec's blocks.
    fn build(&self, doc: &Value) -> Vec<u8> {
        let key = doc.to_string();
        if let Some(bytes) = self.inputs.lock().unwrap().get(&key) {
            return bytes.clone();
        }
        let bytes = self.write_input(doc);
        self.inputs.lock().unwrap().insert(key, bytes.clone());
        bytes
    }

    fn write_input(&self, doc: &Value) -> Vec<u8> {
        let mut artifact = self.engine.create(&CreateRequest { kind: ArtifactKind::Hwp, title: "input".into(), size: None, template: None }, &self.ctx()).unwrap();
        let mut bytes = Vec::new();
        let blocks = doc["blocks"].as_array().unwrap();
        let mut merges = Vec::new();
        for (i, block) in blocks.iter().enumerate() {
            let designllm_contracts::ArtifactBody::Flow(flow) = &artifact.body else { panic!("flow body") };
            let section = flow.sections[0].id.clone();
            let existing = flow.sections[0].blocks.get(i);
            let op = match (block.get("table"), existing) {
                (Some(table), _) => {
                    let (rows, cols) = (table["rows"].as_u64().unwrap() as usize, table["cols"].as_u64().unwrap() as usize);
                    let mut grid: Vec<Vec<TableCell>> = (0..rows)
                        .map(|_| (0..cols).map(|_| TableCell { id: new_id(), blocks: vec![FlowBlock::Paragraph(paragraph(""))], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() }).collect())
                        .collect();
                    for cell in table["cells"].as_array().unwrap() {
                        let n = |k: usize| cell[k].as_u64().unwrap() as u32;
                        grid[n(0) as usize][n(1) as usize].blocks = vec![FlowBlock::Paragraph(paragraph(cell[4].as_str().unwrap()))];
                        if (n(2), n(3)) != (1, 1) {
                            merges.push(OfficeEdit::Merge { row: n(0), column: n(1), row_span: n(2), column_span: n(3) });
                        }
                    }
                    let block = FlowBlock::Table(Table { id: new_id(), column_widths: vec![TEXT_WIDTH_HU / cols as i64 * EMU_PER_HWPUNIT; cols], rows: grid, style: Style::default() });
                    Operation::InsertFlowBlock { section_id: section, index: i as u32, block }
                }
                // The blank document's paragraph, or the empty paragraph the engine keeps after a table.
                (None, Some(FlowBlock::Paragraph(p))) if p.runs.iter().all(|r| r.text.is_empty()) => {
                    Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 0 }, text: block_text(block) }
                }
                (None, _) => Operation::InsertFlowBlock { section_id: section, index: i as u32, block: FlowBlock::Paragraph(paragraph(&block_text(block))) },
            };
            (artifact, bytes) = self.save(&artifact, &[op]).unwrap_or_else(|e| panic!("input not written: {e}"));
        }
        for merge in merges {
            let table = first_table(&artifact).expect("the input has a table");
            (artifact, bytes) = self.save(&artifact, &[Operation::EditOfficeObject { object_id: table, edit: merge }]).unwrap_or_else(|e| panic!("input merge not written: {e}"));
        }
        bytes
    }
}

fn table_edit(op: &Value) -> OfficeEdit {
    let n = |key: &str| op[key].as_u64().unwrap() as u32;
    match op["kind"].as_str().unwrap() {
        "merge" => OfficeEdit::Merge { row: n("row"), column: n("col"), row_span: n("rows"), column_span: n("cols") },
        "split" => OfficeEdit::Split { row: n("row"), column: n("col"), into: None },
        "insert_rows" => OfficeEdit::InsertRows { row: n("at"), count: n("count"), above: false },
        "delete_rows" => OfficeEdit::DeleteRows { row: n("at"), count: n("count") },
        "insert_cols" => OfficeEdit::InsertColumns { column: n("at"), count: n("count") },
        "delete_cols" => OfficeEdit::DeleteColumns { column: n("at"), count: n("count") },
        "text" => OfficeEdit::TableText { row: n("row"), column: n("col"), text: op["text"].as_str().unwrap().into() },
        other => panic!("unknown table op {other}"),
    }
}

/// Text of an rhwp paragraph without control characters (the oracle reads only `hp:t` text).
fn text_of(p: &rhwp::model::paragraph::Paragraph) -> String {
    p.text.chars().filter(|c| *c >= ' ' && *c != '\u{FFFC}').collect()
}

/// Body paragraphs and top-level tables of a document as rhwp reads it, in the oracle's form.
fn read_doc(doc: &rhwp::model::document::Document) -> Value {
    let (mut paras, mut tables) = (Vec::new(), Vec::new());
    for section in &doc.sections {
        for p in &section.paragraphs {
            paras.push(json!(text_of(p)));
            for control in &p.controls {
                if let Control::Table(t) = control {
                    let mut cells: Vec<_> = t
                        .cells
                        .iter()
                        .map(|c| (c.row, c.col, c.row_span, c.col_span, c.paragraphs.iter().map(text_of).collect::<Vec<_>>().join("\n")))
                        .collect();
                    cells.sort_by_key(|c| (c.0, c.1));
                    tables.push(json!({"rows": t.row_count, "cols": t.col_count, "cells": cells.into_iter().map(|(r, c, rs, cs, x)| json!([r, c, rs, cs, x])).collect::<Vec<_>>()}));
                }
            }
        }
    }
    json!({"paras": paras, "tables": tables})
}

fn mine(case: &Value) -> bool {
    case["family"] == "hwp-table" || (case["family"] == "convert" && case["axes"]["direction"] == "hwp-to-hwpx")
}

/// The product's file for a case (HWP for an edit, HWPX for a conversion) or its refusal.
fn product_output(product: &Product, case: &Value, input: &[u8]) -> Result<Vec<u8>, String> {
    let artifact = product.open(input).map_err(|e| e.message)?;
    if case["family"] == "convert" {
        let native = product.engine.encode_native(&artifact, &product.ctx()).map_err(|e| e.message)?;
        return crate::convert::hwp_to_hwpx(&native.bytes).map_err(|e| e.message);
    }
    let table = first_table(&artifact).ok_or("the product models no table in this document")?;
    product.save(&artifact, &[Operation::EditOfficeObject { object_id: table, edit: table_edit(&case["op"]) }]).map(|(_, bytes)| bytes)
}

fn read_output(case: &Value, bytes: &[u8]) -> DltResult<Value> {
    if case["family"] == "convert" {
        Ok(read_doc(&crate::convert::read_hwpx(bytes)?))
    } else {
        Ok(read_doc(crate::edit::open_core(bytes)?.document()))
    }
}

fn spans(table: &Value) -> Vec<Value> {
    table["cells"].as_array().map(|cells| cells.iter().map(|c| json!([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
}

fn observe(product: &Product, case: &Value) -> BTreeMap<String, String> {
    let id = case["id"].as_str().unwrap();
    let family = case["family"].as_str().unwrap();
    let hangul = &case["hangul"];
    let mut found = BTreeMap::new();
    let input = product.build(&case["doc"]);
    if case["input_sha"].as_str() != Some(sha256(&input).as_str()) {
        found.insert(format!("input {id}"), "the input the product writes for the spec is not the one Hangul measured: measure again".into());
        return found;
    }
    if hangul.get("hang").is_some() {
        found.insert(format!("hang {id}"), "Hangul hung on this case".into());
        return found;
    }
    if let Some(setup) = hangul.get("setup") {
        found.insert(format!("setup {id}"), format!("Hangul reads the product's input as {setup}"));
    }
    let saved = match product_output(product, case, input.as_slice()) {
        Ok(saved) => saved,
        Err(_) if hangul.get("refused").is_some() => return found,
        Err(message) => {
            found.insert(format!("{family} {id} refused"), format!("Hangul applied it, product refused: {message}"));
            return found;
        }
    };
    let read = match read_output(case, &saved) {
        Ok(read) => read,
        Err(e) => {
            found.insert(format!("reopen {id}"), format!("the product cannot read its own file: {}", e.message));
            return found;
        }
    };
    if family == "hwp-table" {
        let ours = read["tables"].get(0).cloned().unwrap_or(Value::Null);
        let theirs = &hangul["table"];
        if ours["rows"] != theirs["rows"] || ours["cols"] != theirs["cols"] || spans(&ours) != spans(theirs) {
            found.insert(format!("hwp-table {id} spans"), format!("Hangul {theirs}, product {ours}"));
        } else if &ours != theirs {
            found.insert(format!("hwp-table {id} text"), format!("Hangul {theirs}, product {ours}"));
        }
        if read["paras"] != hangul["paras"] {
            found.insert(format!("hwp-table {id} paragraphs"), format!("Hangul {}, product {}", hangul["paras"], read["paras"]));
        }
    } else {
        // Hangul's reading of the HWP source is the truth of the conversion.
        if read["paras"] != hangul["paras"] || read["tables"] != hangul["tables"] {
            found.insert(format!("convert {id}"), format!("Hangul reads the source as {} {}, product wrote {} {}", hangul["paras"], hangul["tables"], read["paras"], read["tables"]));
        }
    }
    let expected: Vec<Value> = case["doc"]["blocks"].as_array().unwrap().iter().map(|b| json!(block_text(b))).collect();
    if read["paras"].as_array() != Some(&expected) {
        found.insert(format!("untouched {id}"), format!("expected {}, saved {}", json!(expected), read["paras"]));
    }
    let by_hangul = &hangul["product_read"];
    if by_hangul["sha"].as_str() != Some(sha256(&saved).as_str()) {
        found.insert(format!("stale {id}"), "the product saves a different file than Hangul opened: measure again".into());
    } else if let Some(error) = by_hangul.get("error") {
        found.insert(format!("hangul-read {id}"), format!("Hangul cannot read the product's file: {error}"));
    } else if by_hangul["paras"] != read["paras"] || by_hangul["tables"] != read["tables"] {
        found.insert(format!("hangul-read {id}"), format!("Hangul reads {} {}, product wrote {} {}", by_hangul["paras"], by_hangul["tables"], read["paras"], read["tables"]));
    }
    found
}

fn replay() -> BTreeMap<String, String> {
    let mut lines = CASES.lines().filter(|l| !l.trim().is_empty()).map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().expect("meta line");
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let product = Product::new();
    let mut found = BTreeMap::new();
    for case in cases.iter().filter(|c| mine(c)) {
        found.extend(observe(&product, case));
    }
    found
}

fn ratchet(found: &BTreeMap<String, String>, known_text: &str, file: &str) {
    let known: BTreeSet<String> = known_text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        let head: String = known_text.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn hangul_axes_known_differences_only() {
    ratchet(&replay(), KNOWN, "hangul_axes_known.txt");
}

#[test]
#[ignore = "Strict Hangul equality and invariants over crossed conditions; open issues are listed in hangul_axes_known.txt"]
fn hangul_axes_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Writes the inputs and product files of the HWP cases in `$DLT_HANGUL_WORK/specs.jsonl` for the oracle to measure.
#[test]
#[ignore = "oracle step: DLT_HANGUL_WORK=<dir> after `hangul_axes.py specs <dir>`"]
fn hangul_axes_write_inputs() {
    let work = PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK"));
    let dir = work.join("hwp");
    std::fs::create_dir_all(&dir).unwrap();
    let product = Product::new();
    let specs = std::fs::read_to_string(work.join("specs.jsonl")).unwrap();
    let mut lines = String::new();
    for (n, case) in specs.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).enumerate().filter(|(_, c)| mine(c)) {
        let input = product.build(&case["doc"]);
        let input_file = dir.join(format!("{n:03}.in.hwp"));
        std::fs::write(&input_file, &input).unwrap();
        let mut record = json!({"id": case["id"], "input_file": input_file, "input_sha": sha256(&input), "output_file": null, "output_sha": null, "refused": null});
        match product_output(&product, &case, &input) {
            Ok(output) => {
                let ext = if case["family"] == "convert" { "hwpx" } else { "hwp" };
                let output_file = dir.join(format!("{n:03}.out.{ext}"));
                std::fs::write(&output_file, &output).unwrap();
                record["output_file"] = json!(output_file);
                record["output_sha"] = json!(sha256(&output));
            }
            Err(message) => record["refused"] = json!(message),
        }
        lines.push_str(&format!("{record}\n"));
    }
    std::fs::write(work.join("product-hwp.jsonl"), lines).unwrap();
}
