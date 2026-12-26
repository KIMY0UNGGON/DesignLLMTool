//! Product half of the real-world HWP round trip (tests/hangul-oracle/corpus_roundtrip.py, docs/office/hangul-corpus-roundtrip.md).
//!
//! For every `.hwp` under `DLT_HCORPUS_IN` (recursively, name order) it opens the file as the application does
//! (`HwpEngine::open`), lays it out, and saves it four times into `DLT_HCORPUS_OUT`: unedited (`__none`), with a paragraph
//! inserted after the first body paragraph with text (`__para`), with one word replaced (`__word`), and with text
//! appended to the first table cell (`__cell`). Each output is opened again by the product. `<key>.json` records what
//! happened (panic, error, time out), the product's body text, its page count, the diagnostics of the open, and for each
//! edit the text it removed and added, which the Python half compares with Hangul's reading of the source and of each output.
//!
//! The file key is the path under the input directory with `/` replaced by `__` (`hwplib__Foo.hwp`), so the names of
//! sources from different folders cannot collide.
//!
//! Run: `DLT_HCORPUS_IN=DIR DLT_HCORPUS_OUT=DIR cargo test -p designllm-hwp --lib corpus_roundtrip -- --ignored --nocapture`.
//! `DLT_HCORPUS_ONLY=a,b` restricts the files to keys containing one of the substrings.
//! `DLT_HCORPUS_LINES=1` also records the drawn lines of each page.
//! `DLT_HCORPUS_PDF=1` also exports each file as PDF.
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use designllm_contracts::{
    new_id, sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext,
    ErrorCode, FlowBlock, FlowDocument, OpenInput, Operation, Paragraph, Style, TextRange, TextRun,
};
use designllm_flow as flow;
use designllm_render::Renderer;
use serde_json::{json, Map, Value};

use crate::{HwpEngine, MIME_HWP};

/// The text the edits add; ASCII markers Hangul cannot confuse with document text.
const PARA_TEXT: &str = "DLTPARA 삽입한 문단";
const WORD_TEXT: &str = "DLTWORD";
const CELL_TEXT: &str = " DLTCELL";
/// A file whose open, layout and saves take longer than this is recorded as `timeout`.
const FILE_LIMIT: Duration = Duration::from_secs(180);
const EXT: &str = "hwp";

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

impl Product {
    fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        // With `DLT_HANGUL_SYSTEM_FONTS=1` the installed fonts too, to tell what font substitution changes from what the layout gets wrong.
        let renderer = if std::env::var_os("DLT_HANGUL_SYSTEM_FONTS").is_some() { Renderer::new(&dir) } else { Renderer::bundled_only(&dir) };
        Product { assets: Mem::default(), renderer: renderer.unwrap(), engine: HwpEngine::default() }
    }

    fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    fn open(&self, bytes: &[u8]) -> DltResult<Artifact> {
        let asset = self.assets.put(bytes, MIME_HWP)?;
        self.engine.open(&OpenInput { kind: ArtifactKind::Hwp, title: "Hangul corpus".into(), asset }, &self.ctx())
    }
}

fn body(artifact: &Artifact) -> DltResult<&FlowDocument> {
    match &artifact.body {
        ArtifactBody::Flow(document) => Ok(document),
        _ => Err(DltError::new(ErrorCode::IntegrityError, "the HWP artifact body is not a flow document")),
    }
}

/// Every paragraph's text as the product holds it, protected runs included; object placeholders out.
fn body_text(document: &FlowDocument) -> String {
    let mut out = String::new();
    flow::tree::for_each_paragraph(document, |p| {
        for run in &p.runs {
            out.extend(run.text.chars().filter(|c| *c != '\u{FFFC}'));
        }
        out.push('\n');
    });
    out
}

fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_else(|| "panic".into())
}

/// Runs `f`, turning a panic into `Err("panic: ...")`.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(e) => Err(format!("panic: {}", panic_text(e))),
    }
}

/// A new paragraph with `text`, in the formatting of `like`.
fn like_paragraph(like: &Paragraph, text: &str) -> Paragraph {
    let style = like.runs.first().map(|r| r.style.clone()).unwrap_or_else(Style::default);
    let runs = if text.is_empty() { Vec::new() } else { vec![TextRun { id: new_id(), text: text.into(), style, protected: false }] };
    Paragraph { id: new_id(), runs, style_ref: like.style_ref.clone(), format: like.format.clone() }
}

fn top_paragraphs(document: &FlowDocument) -> Vec<(String, usize, &Paragraph)> {
    let mut out = Vec::new();
    for section in &document.sections {
        for (i, block) in section.blocks.iter().enumerate() {
            if let FlowBlock::Paragraph(p) = block {
                out.push((section.id.clone(), i, p));
            }
        }
    }
    out
}

/// Candidate operations for one edit kind, with the text each removes and adds; the first the product accepts is used.
fn candidates(document: &FlowDocument, kind: &str) -> Vec<(Operation, String, String)> {
    let mut out = Vec::new();
    match kind {
        "para" => {
            let paragraphs = top_paragraphs(document);
            let (section_id, index, like) = match paragraphs.iter().find(|(_, _, p)| !flow::logical_text(p).trim().is_empty()) {
                Some((s, i, p)) => (s.clone(), *i as u32 + 1, Some(*p)),
                None => (document.sections.first().map(|s| s.id.clone()).unwrap_or_default(), 0, None),
            };
            let mut block = match like {
                Some(p) => like_paragraph(p, PARA_TEXT),
                None => like_paragraph(&Paragraph { id: String::new(), runs: Vec::new(), style_ref: None, format: Default::default() }, PARA_TEXT),
            };
            block.format.page_break_before = false;
            out.push((Operation::InsertFlowBlock { section_id, index, block: FlowBlock::Paragraph(block) }, String::new(), PARA_TEXT.into()));
        }
        "word" => {
            let mut paragraphs = Vec::new();
            flow::tree::for_each_paragraph(document, |p| paragraphs.push(p));
            for p in paragraphs {
                let lp = flow::LogicalParagraph::new(p);
                // The first run of at least three letters or digits that holds no protected grapheme.
                let mut start = None;
                for (i, g) in lp.graphemes.iter().enumerate() {
                    let text = &lp.text[g.logical.clone()];
                    let word = !g.protected && !text.is_empty() && text.chars().all(char::is_alphanumeric);
                    match (word, start) {
                        (true, None) => start = Some(i),
                        (false, Some(s)) if i - s >= 3 => {
                            out.push(word_edit(p, &lp, s, i));
                            break;
                        }
                        (false, Some(_)) => start = None,
                        _ => {}
                    }
                }
                if let Some(s) = start {
                    if lp.graphemes.len() - s >= 3 && !out.iter().any(|(op, _, _)| matches!(op, Operation::ReplaceText { range, .. } if range.paragraph_id == p.id)) {
                        out.push(word_edit(p, &lp, s, lp.graphemes.len()));
                    }
                }
                if out.len() >= 20 {
                    break;
                }
            }
        }
        "cell" => {
            fn first_cell_paragraph(blocks: &[FlowBlock]) -> Option<&Paragraph> {
                blocks.iter().find_map(|b| match b {
                    FlowBlock::Table(t) => t.rows.iter().flatten().find_map(|c| {
                        c.blocks.iter().find_map(|b| match b {
                            FlowBlock::Paragraph(p) => Some(p),
                            _ => None,
                        })
                    }),
                    _ => None,
                })
            }
            if let Some(p) = document.sections.iter().find_map(|s| first_cell_paragraph(&s.blocks)) {
                let len = flow::grapheme_count(p);
                out.push((
                    Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: len, end: len }, text: CELL_TEXT.into() },
                    String::new(),
                    CELL_TEXT.into(),
                ));
            }
        }
        _ => unreachable!(),
    }
    out
}

fn word_edit(p: &Paragraph, lp: &flow::LogicalParagraph, start: usize, end: usize) -> (Operation, String, String) {
    let removed = lp.text[lp.graphemes[start].logical.start..lp.graphemes[end - 1].logical.end].to_owned();
    let range = TextRange { paragraph_id: p.id.clone(), start: start as u32, end: end as u32 };
    (Operation::ReplaceText { range, text: WORD_TEXT.into() }, removed, WORD_TEXT.into())
}

/// The engine's save of `artifact`: the native encoding, verified; a blocking verification is an error.
fn save(product: &Product, artifact: &Artifact) -> Result<Vec<u8>, String> {
    let ctx = product.ctx();
    let saved = product.engine.encode_native(artifact, &ctx).map_err(|e| e.message)?;
    let report = product.engine.verify_saved(artifact, &saved.bytes, &ctx).map_err(|e| e.message)?;
    let blocking: Vec<String> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.clone()).collect();
    if !blocking.is_empty() {
        return Err(format!("save verification: {}", blocking.join("; ")));
    }
    Ok(saved.bytes)
}

/// Saves `artifact` (edited by the first accepted candidate of `kind`), writes `<key>__<kind>.hwp`, and reopens it.
fn save_variant(product: &Product, artifact: &Artifact, kind: &str, out: &Path, stem: &str) -> Value {
    let mut record = Map::new();
    let changed = if kind == "none" {
        artifact.clone()
    } else {
        let document = body(artifact).unwrap();
        let ctx = product.ctx();
        let mut refusals = Vec::new();
        let mut applied = None;
        for (op, removed, added) in candidates(document, kind) {
            let started = Instant::now();
            match guarded(|| product.engine.prepare_change(artifact, std::slice::from_ref(&op), &ctx).map_err(|e| e.message)) {
                Ok(prepared) => {
                    record.insert("edit_ms".into(), json!(started.elapsed().as_millis() as u64));
                    applied = Some((prepared.artifact, removed, added));
                    break;
                }
                Err(e) => refusals.push(e),
            }
        }
        if !refusals.is_empty() {
            record.insert("refusals".into(), json!(refusals.iter().take(3).collect::<Vec<_>>()));
        }
        match applied {
            Some((a, removed, added)) => {
                record.insert("removed".into(), json!(removed));
                record.insert("added".into(), json!(added));
                a
            }
            None => {
                record.insert("status".into(), json!(if refusals.is_empty() { "no_target" } else { "refused" }));
                return Value::Object(record);
            }
        }
    };
    let started = Instant::now();
    let bytes = match guarded(|| save(product, &changed)) {
        Ok(b) => b,
        Err(e) => {
            record.insert("status".into(), json!("save_error"));
            record.insert("error".into(), json!(e));
            return Value::Object(record);
        }
    };
    record.insert("save_ms".into(), json!(started.elapsed().as_millis() as u64));
    let name = format!("{stem}__{kind}.{EXT}");
    std::fs::write(out.join(&name), &bytes).unwrap();
    record.insert("file".into(), json!(name));
    match guarded(|| product.open(&bytes).map_err(|e| e.message)) {
        Ok(reopened) => {
            record.insert("status".into(), json!("saved"));
            record.insert("reopen_text".into(), json!(body_text(body(&reopened).unwrap())));
        }
        Err(e) => {
            record.insert("status".into(), json!("reopen_error"));
            record.insert("error".into(), json!(e));
        }
    }
    Value::Object(record)
}

/// The baseline (pt) and text of each drawn line of a page, from the top, to compare with Hangul's PDF.
fn page_lines(primitives: &[designllm_contracts::Primitive]) -> Vec<(f64, String)> {
    let mut lines: BTreeMap<i64, Vec<(i64, &str)>> = BTreeMap::new();
    for primitive in primitives {
        if let designllm_contracts::Primitive::Text { origin, text, .. } = primitive { lines.entry(origin.y).or_default().push((origin.x, text)); }
    }
    lines.into_iter().map(|(y, mut pieces)| { pieces.sort(); (y as f64 / 12700.0, pieces.into_iter().map(|p| p.1).collect()) }).collect()
}

fn one_file(product: &Product, path: &Path, key: &str, out: &Path) -> Value {
    let stem = key.to_owned();
    let bytes = std::fs::read(path).unwrap();
    let mut record = Map::new();
    record.insert("file".into(), json!(key));
    let started = Instant::now();
    let artifact = match guarded(|| product.open(&bytes).map_err(|e| e.message)) {
        Ok(a) => a,
        Err(e) => {
            record.insert("open".into(), json!(if e.starts_with("panic") { "panic" } else { "error" }));
            record.insert("error".into(), json!(e));
            return Value::Object(record);
        }
    };
    record.insert("open".into(), json!("ok"));
    record.insert("open_ms".into(), json!(started.elapsed().as_millis() as u64));
    // Open diagnostics (the read-only reason of a protected file, unsupported parts): their codes and blocking flags.
    record.insert("diagnostics".into(), json!(artifact.diagnostics.iter().map(|d| json!({"code": d.code, "blocking": d.blocking, "message": d.message})).collect::<Vec<_>>()));
    let document = body(&artifact).unwrap();
    record.insert("text".into(), json!(body_text(document)));
    record.insert("sections".into(), json!(document.sections.len()));
    // With `DLT_HCORPUS_PDF=1` also a PDF, to hold beside the one Hangul saves.
    if std::env::var_os("DLT_HCORPUS_PDF").is_some() {
        let request = serde_json::from_value(json!({"artifact_id": "a", "expected_revision": 0, "format": "pdf", "required_editability": "none"})).unwrap();
        match guarded(|| product.engine.export(&artifact, &request, &product.ctx()).map_err(|e| e.message)) {
            Ok(pdf) => std::fs::write(out.join(format!("{stem}.pdf")), pdf.bytes).unwrap(),
            Err(e) => {
                record.insert("pdf_error".into(), json!(e));
            }
        }
    }
    let started = Instant::now();
    match guarded(|| product.engine.layout(&artifact, &product.ctx()).map_err(|e| e.message)) {
        Ok(scene) => {
            record.insert("pages".into(), json!(scene.pages.len()));
            if std::env::var_os("DLT_HCORPUS_LINES").is_some() {
                record.insert("lines".into(), json!(scene.pages.iter().map(|page| page_lines(&page.primitives)).collect::<Vec<_>>()));
            }
        }
        Err(e) => {
            record.insert("layout_error".into(), json!(e));
        }
    }
    record.insert("layout_ms".into(), json!(started.elapsed().as_millis() as u64));
    let mut saves = Map::new();
    // `DLT_HCORPUS_LAYOUT_ONLY=1`: open and lay out only.
    let kinds: &[&str] = if std::env::var_os("DLT_HCORPUS_LAYOUT_ONLY").is_some() { &[] } else { &["none", "para", "word", "cell"] };
    for &kind in kinds {
        saves.insert(kind.into(), save_variant(product, &artifact, kind, out, &stem));
    }
    record.insert("saves".into(), Value::Object(saves));
    Value::Object(record)
}

/// Every file with the extension under `dir`, recursively, as (key, path) in key order.
fn corpus_files(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            corpus_files(&p, base, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT)) {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel.replace('/', "__"), p));
        }
    }
}

#[test]
#[ignore = "real-world corpus round trip; needs DLT_HCORPUS_IN and DLT_HCORPUS_OUT"]
fn corpus_roundtrip() {
    let (Some(input), Some(out)) = (std::env::var_os("DLT_HCORPUS_IN"), std::env::var_os("DLT_HCORPUS_OUT")) else {
        eprintln!("corpus_roundtrip: set DLT_HCORPUS_IN and DLT_HCORPUS_OUT");
        return;
    };
    let (input, out) = (PathBuf::from(input), PathBuf::from(out));
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("DLT_HCORPUS_ONLY").ok();
    let mut files = Vec::new();
    corpus_files(&input, &input, &mut files);
    files.retain(|(key, _)| only.as_deref().is_none_or(|o| o.split(',').any(|o| key.contains(o))));
    let product = Arc::new(Product::new());
    for (key, path) in files {
        let stem = key.to_owned();
        let (tx, rx) = mpsc::channel();
        let (p, f, o, k) = (product.clone(), path.clone(), out.clone(), key.clone());
        // A file that hangs is recorded and left running; the next file goes on.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let _ = tx.send(one_file(&p, &f, &k, &o));
            })
            .unwrap();
        let record = rx.recv_timeout(FILE_LIMIT).unwrap_or_else(|_| json!({"file": key, "open": "timeout"}));
        eprintln!("{stem}: open {} pages {}", record["open"], record.get("pages").unwrap_or(&Value::Null));
        std::fs::write(out.join(format!("{stem}.json")), serde_json::to_string_pretty(&record).unwrap()).unwrap();
    }
}
