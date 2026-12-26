//! Product half of the real-world PPTX round trip (tests/ppt-oracle/corpus_roundtrip.py, docs/office/ooxml-corpus-roundtrip.md).
//!
//! For every `.pptx` or `.pptm` under `DLT_PCORPUS_IN` (recursively, name order) it opens the file as the application does
//! (`SlidesEngine::open`), lays it out, and saves it four times into `DLT_PCORPUS_OUT`: unedited (`none`), with one word of
//! the first text node replaced (`word`), with a paragraph appended to that node (`para`), and with the first slide
//! duplicated at the end (`struct`). Each output is opened again by the product. `<key>.json` records the status of each
//! step, the message, the time, the slide count, the text of each slide of the source and of each output, and the edit
//! that was applied. The Python half compares these with PowerPoint's reading of the same files.
//!
//! The file key is the path under the input directory with `/` replaced by `__`, so sources from different folders
//! cannot collide. Statuses per step: `ok`, `open_error`, `render_error` (layout), `save_error` (encode, verification or
//! reopen), `edit_refused` (no candidate edit accepted), `no_target` (the file has no text node for the word and paragraph
//! edits), `crash` (panic or timeout).
//!
//! Run: `DLT_PCORPUS_IN=DIR DLT_PCORPUS_OUT=DIR cargo test -p designllm-slides --lib corpus_roundtrip -- --ignored --nocapture`.
//! `DLT_PCORPUS_ONLY=a,b` restricts the files to keys containing one of the substrings.
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use designllm_contracts::{
    sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext,
    ErrorCode, Node, OpenInput, Operation, Page,
};
use designllm_render::Renderer;
use serde_json::{json, Map, Value};

use crate::SlidesEngine;

const MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const WORD_TEXT: &str = "DLTWORD";
const PARA_TEXT: &str = "DLTPARA";
/// A file whose open, layout and saves take longer than this is recorded as `crash` (timeout).
const FILE_LIMIT: Duration = Duration::from_secs(180);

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
        Ok(AssetRef { sha256: hash.to_string(), mime: MIME.into(), bytes: bytes.len() as u64 })
    }
}

struct Product {
    assets: Mem,
    renderer: Renderer,
    engine: SlidesEngine,
}

impl Product {
    fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        Product { assets: Mem::default(), renderer: Renderer::bundled_only(&dir).unwrap(), engine: SlidesEngine }
    }

    fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    fn open(&self, bytes: &[u8]) -> DltResult<Artifact> {
        let asset = self.assets.put(bytes, MIME)?;
        self.engine.open(&OpenInput { kind: ArtifactKind::Slides, title: "PPTX corpus".into(), asset }, &self.ctx())
    }
}

fn pages(artifact: &Artifact) -> Result<&[Page], String> {
    match &artifact.body {
        ArtifactBody::Slides(deck) => Ok(&deck.pages),
        _ => Err("not a slide deck".into()),
    }
}

fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_else(|| "panic".into())
}

/// Runs `f`; a panic becomes an error whose text starts with `panic:` so the caller can classify it as `crash`.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(e) => Err(format!("panic: {}", panic_text(e))),
    }
}

fn text_nodes<'a>(nodes: &'a [Node], out: &mut Vec<&'a Node>) {
    for n in nodes {
        if !n.text.trim().is_empty() {
            out.push(n);
        }
        text_nodes(&n.children, out);
    }
}

/// Byte range of the first run of alphanumeric characters.
fn first_word(text: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start {
            return Some((s, i));
        }
    }
    start.map(|s| (s, text.len()))
}

/// Edit candidates of one kind, in order: (operation, text removed, text added).
fn candidates(pages: &[Page], kind: &str) -> Vec<(Operation, String, String)> {
    let mut out = Vec::new();
    match kind {
        "word" | "para" => {
            let mut nodes = Vec::new();
            for p in pages {
                text_nodes(&p.nodes, &mut nodes);
            }
            for n in nodes.iter().take(40) {
                if kind == "word" {
                    if let Some((s, e)) = first_word(&n.text) {
                        let text = format!("{}{}{}", &n.text[..s], WORD_TEXT, &n.text[e..]);
                        out.push((Operation::SetText { node_id: n.id.clone(), text }, n.text[s..e].to_string(), WORD_TEXT.into()));
                    }
                } else {
                    let added = format!("\n{PARA_TEXT}");
                    out.push((Operation::SetText { node_id: n.id.clone(), text: format!("{}{}", n.text, added) }, String::new(), added));
                }
            }
        }
        "struct" => {
            if let Some(p) = pages.first() {
                out.push((Operation::DuplicatePage { page_id: p.id.clone(), index: pages.len() as u32 }, String::new(), p.id.clone()));
            }
        }
        _ => {}
    }
    out
}

/// Encodes, verifies and reports blocking diagnostics, as the application does before writing a file.
fn save(product: &Product, artifact: &Artifact) -> Result<designllm_contracts::EncodedOutput, String> {
    let ctx = product.ctx();
    let saved = product.engine.encode_native(artifact, &ctx).map_err(|e| e.message)?;
    let report = product.engine.verify_saved(artifact, &saved.bytes, &ctx).map_err(|e| e.message)?;
    let blocking: Vec<String> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.clone()).collect();
    if !blocking.is_empty() {
        return Err(format!("save verification: {}", blocking.join("; ")));
    }
    Ok(saved)
}

fn step(status: &str, message: Option<String>) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("status".into(), json!(status));
    if let Some(msg) = message {
        m.insert("message".into(), json!(msg));
    }
    m
}

/// Writes the first accepted edit in the format declared by the encoder and reopens it.
fn save_variant(product: &Product, artifact: &Artifact, kind: &str, out: &Path, stem: &str) -> Value {
    let started = Instant::now();
    let mut record = Map::new();
    let edited = if kind == "none" {
        artifact.clone()
    } else {
        let pages_of = match pages(artifact) {
            Ok(p) => p,
            Err(e) => return Value::Object(step("render_error", Some(e))),
        };
        let ctx = product.ctx();
        let mut refusals = Vec::new();
        let mut applied = None;
        for (op, removed, added) in candidates(pages_of, kind) {
            match guarded(|| product.engine.prepare_change(artifact, std::slice::from_ref(&op), &ctx).map_err(|e| e.message)) {
                Ok(prepared) => {
                    applied = Some((prepared.artifact, removed, added));
                    break;
                }
                Err(e) => refusals.push(e),
            }
        }
        match applied {
            Some((a, removed, added)) => {
                record.insert("removed".into(), json!(removed));
                record.insert("added".into(), json!(added));
                a
            }
            None => {
                let (status, msg) = if refusals.is_empty() {
                    ("no_target", "no candidate edit for this file".to_string())
                } else {
                    ("edit_refused", refusals.iter().take(3).cloned().collect::<Vec<_>>().join(" | "))
                };
                let mut m = step(status, Some(msg));
                m.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
                return Value::Object(m);
            }
        }
    };
    let saved = match guarded(|| save(product, &edited)) {
        Ok(b) => b,
        Err(e) => {
            let mut m = step(if e.starts_with("panic:") { "crash" } else { "save_error" }, Some(e));
            m.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
            return Value::Object(m);
        }
    };
    let Some(extension) = designllm_pptx::ns::presentation_extension(&saved.mime) else {
        return Value::Object(step("save_error", Some(format!("unexpected MIME {}", saved.mime))));
    };
    let bytes = saved.bytes;
    let name = format!("{stem}__{kind}.{extension}");
    std::fs::write(out.join(&name), &bytes).unwrap();
    record.insert("file".into(), json!(name));
    let reopened = guarded(|| product.open(&bytes).map_err(|e| e.message));
    let mut m = match reopened {
        Ok(reopened) => {
            let texts = match product.engine.slide_texts(&reopened, &product.ctx()) {
                Ok(texts) => texts,
                Err(e) => return Value::Object(step("save_error", Some(e.message))),
            };
            let mut m = step("ok", None);
            m.insert("slides".into(), json!(texts.len()));
            m.insert("texts".into(), json!(texts));
            m
        }
        Err(e) => step(if e.starts_with("panic:") { "crash" } else { "save_error" }, Some(format!("reopen: {e}"))),
    };
    m.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
    for (k, v) in record {
        m.insert(k, v);
    }
    Value::Object(m)
}

fn one_file(product: &Product, path: &Path, key: &str, out: &Path) -> Value {
    let started = Instant::now();
    let mut rec = Map::new();
    rec.insert("file".into(), json!(key));
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return json!({"file": key, "status": "open_error", "message": format!("read: {e}")}),
    };
    let artifact = match guarded(|| product.open(&bytes).map_err(|e| e.message)) {
        Ok(a) => a,
        Err(e) => {
            let status = if e.starts_with("panic:") { "crash" } else { "open_error" };
            return json!({"file": key, "status": status, "message": e, "ms": started.elapsed().as_millis() as u64});
        }
    };
    let ctx = product.ctx();
    if let Err(e) = guarded(|| product.engine.layout(&artifact, &ctx).map(|_| ()).map_err(|e| e.message)) {
        let status = if e.starts_with("panic:") { "crash" } else { "render_error" };
        return json!({"file": key, "status": status, "message": e, "ms": started.elapsed().as_millis() as u64});
    }
    let stem = key.to_owned();
    let mut variants = Map::new();
    for kind in ["none", "word", "para", "struct"] {
        let v = save_variant(product, &artifact, kind, out, &stem);
        variants.insert(kind.into(), v);
    }
    let source_texts = match product.engine.slide_texts(&artifact, &ctx) {
        Ok(texts) => texts,
        Err(e) => return json!({"file": key, "status": "open_error", "message": e.message}),
    };
    rec.insert("slides".into(), json!(source_texts.len()));
    rec.insert("source_texts".into(), json!(source_texts));
    rec.insert("variants".into(), Value::Object(variants.clone()));
    // Overall: the worst status over the steps. A step with no candidate (no text to edit) is not counted.
    let order = ["crash", "open_error", "render_error", "save_error", "edit_refused", "ok"];
    let mut worst = "ok";
    let mut message = String::new();
    for v in variants.values() {
        let s = v["status"].as_str().unwrap_or("ok");
        if s == "no_target" {
            continue;
        }
        if order.iter().position(|o| *o == s) < order.iter().position(|o| *o == worst) {
            worst = s;
            message = v.get("message").and_then(Value::as_str).unwrap_or("").to_string();
        }
    }
    rec.insert("status".into(), json!(worst));
    rec.insert("message".into(), json!(message));
    rec.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
    Value::Object(rec)
}

fn corpus_files(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            corpus_files(&p, base, out);
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pptx") || e.eq_ignore_ascii_case("pptm")) {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/").replace('/', "__");
            out.push((rel, p));
        }
    }
}

#[test]
#[ignore = "real-world corpus round trip; needs DLT_PCORPUS_IN and DLT_PCORPUS_OUT"]
fn corpus_roundtrip() {
    let (Some(input), Some(out)) = (std::env::var_os("DLT_PCORPUS_IN"), std::env::var_os("DLT_PCORPUS_OUT")) else {
        eprintln!("corpus_roundtrip: set DLT_PCORPUS_IN and DLT_PCORPUS_OUT");
        return;
    };
    let (input, out) = (PathBuf::from(input), PathBuf::from(out));
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("DLT_PCORPUS_ONLY").ok();
    let mut files = Vec::new();
    corpus_files(&input, &input, &mut files);
    files.retain(|(key, _)| only.as_deref().is_none_or(|o| o.split(',').any(|o| key.contains(o))));
    let product = Arc::new(Product::new());
    for (key, path) in files {
        let (tx, rx) = mpsc::channel();
        let (p, f, o, k) = (product.clone(), path.clone(), out.clone(), key.clone());
        // A file that hangs is recorded as crash and left running; the next file goes on.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let _ = tx.send(one_file(&p, &f, &k, &o));
            })
            .unwrap();
        let record = rx.recv_timeout(FILE_LIMIT).unwrap_or_else(|_| json!({"file": key, "status": "crash", "message": "timeout"}));
        eprintln!("{key}: {} {}", record["status"], record.get("message").unwrap_or(&Value::Null));
        std::fs::write(out.join(format!("{key}.json")), serde_json::to_string_pretty(&record).unwrap()).unwrap();
    }
}
