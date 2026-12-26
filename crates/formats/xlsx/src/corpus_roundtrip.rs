//! Product half of the real-world XLSX/XLSM round trip (tests/excel-oracle/corpus_roundtrip.py, docs/office/ooxml-corpus-roundtrip.md).
//!
//! For every `.xlsx` and `.xlsm` under `DLT_XCORPUS_IN` (recursively, name order) it opens the file as the application does
//! (`WorkbookEngine::open`), reads its sheets and cells, and saves it four times into `DLT_XCORPUS_OUT`: unedited (`none`), with one word
//! of a text cell replaced (`word`), with a new value in the first empty row below the used range of the first sheet
//! (`cell`), and with one row inserted at the top of the first sheet (`struct`). Each output is opened again by the product.
//! `<key>.json` records the status of each step, the message, the time, the sheets (name, used size, every cell's input
//! and displayed value) of the source and of each output, and the edit that was applied. The Python half compares these
//! with Excel's reading of the same files, including the values Excel recalculates.
//!
//! The macros of an `.xlsm` are never run: the product only runs a macro when an edit asks for it. Statuses per step:
//! `ok`, `open_error`, `save_error` (encode, verification or reopen), `edit_refused` (no candidate
//! edit accepted), `no_target` (no text cell for the word edit), `crash` (panic or timeout).
//!
//! Run: `DLT_XCORPUS_IN=DIR DLT_XCORPUS_OUT=DIR cargo test -p designllm-xlsx --lib corpus_roundtrip -- --ignored --nocapture`.
//! `DLT_XCORPUS_ONLY=a,b` restricts the files to keys containing one of the substrings.
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use designllm_contracts::{
    sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext,
    ErrorCode, OfficeEdit, OpenInput, Operation, Worksheet,
};
use designllm_render::Renderer;
use serde_json::{json, Map, Value};

use crate::WorkbookEngine;

const MIME_XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const MIME_XLSM: &str = "application/vnd.ms-excel.sheet.macroEnabled.12";
const WORD_TEXT: &str = "DLTWORD";
const CELL_TEXT: &str = "DLTCELL";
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
        Ok(AssetRef { sha256: hash.to_string(), mime: MIME_XLSX.into(), bytes: bytes.len() as u64 })
    }
}

struct Product {
    assets: Mem,
    renderer: Renderer,
    engine: WorkbookEngine,
}

impl Product {
    fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        Product { assets: Mem::default(), renderer: Renderer::bundled_only(&dir).unwrap(), engine: WorkbookEngine }
    }

    fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    fn open(&self, bytes: &[u8], kind: ArtifactKind) -> DltResult<Artifact> {
        let mime = if kind == ArtifactKind::Xlsm { MIME_XLSM } else { MIME_XLSX };
        let asset = self.assets.put(bytes, mime)?;
        self.engine.open(&OpenInput { kind, title: "XLSX corpus".into(), asset }, &self.ctx())
    }
}

fn sheets(artifact: &Artifact) -> Result<&[Worksheet], String> {
    match &artifact.body {
        ArtifactBody::Workbook(s) => Ok(s),
        _ => Err("not a workbook".into()),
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

/// Every cell of every sheet: name, used size, and each cell's input and displayed value, keyed by address.
fn sheet_dump(list: &[Worksheet]) -> Value {
    Value::Array(list.iter().map(|s| {
        let mut sheet = json!({"name": s.name, "visible": s.visible, "rows": s.rows, "columns": s.columns});
        sheet["cells"] = Value::Object(s.cells.iter().map(|(a, c)| {
            (a.clone(), json!({"input": c.input, "display": c.display}))
        }).collect());
        sheet
    }).collect())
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

fn office(object: usize, edit: OfficeEdit) -> Operation {
    Operation::EditOfficeObject { object_id: (object + 1).to_string(), edit }
}

/// Edit candidates of one kind, in order: (operation, text removed, text added).
fn candidates(list: &[Worksheet], kind: &str) -> Vec<(Operation, String, String)> {
    let mut out = Vec::new();
    match kind {
        "word" => {
            for (i, sheet) in list.iter().enumerate() {
                for (addr, cell) in &sheet.cells {
                    if cell.input.is_empty() || cell.input.starts_with('=') {
                        continue;
                    }
                    if let Some((s, e)) = first_word(&cell.input) {
                        let text = format!("{}{}{}", &cell.input[..s], WORD_TEXT, &cell.input[e..]);
                        let edit = OfficeEdit::SetCellText { cell: addr.clone(), text, confirmed: false };
                        out.push((office(i, edit), cell.input[s..e].to_string(), WORD_TEXT.into()));
                        if out.len() >= 40 {
                            return out;
                        }
                    }
                }
            }
        }
        "cell" => {
            if let Some(sheet) = list.first() {
                let addr = format!("A{}", sheet.rows + 2);
                let edit = OfficeEdit::SetCellText { cell: addr, text: CELL_TEXT.into(), confirmed: false };
                out.push((office(0, edit), String::new(), CELL_TEXT.into()));
            }
        }
        "struct" => {
            if !list.is_empty() {
                out.push((office(0, OfficeEdit::InsertRows { row: 0, count: 1, above: false }), String::new(), "row 1".into()));
            }
        }
        _ => {}
    }
    out
}

/// Encodes, verifies and reports blocking diagnostics, as the application does before writing a file.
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

fn step(status: &str, message: Option<String>) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("status".into(), json!(status));
    if let Some(msg) = message {
        m.insert("message".into(), json!(msg));
    }
    m
}

/// Applies the first accepted candidate of `kind` (or none for `none`), writes `<stem>__<kind>.<ext>`, reopens it.
fn save_variant(product: &Product, artifact: &Artifact, kind: &str, ext: &str, out: &Path, stem: &str) -> Value {
    let started = Instant::now();
    let mut record = Map::new();
    let edited = if kind == "none" {
        std::borrow::Cow::Borrowed(artifact)
    } else {
        let list = match sheets(artifact) {
            Ok(l) => l,
            Err(e) => return Value::Object(step("render_error", Some(e))),
        };
        let ctx = product.ctx();
        let mut refusals = Vec::new();
        let mut applied = None;
        for (op, removed, added) in candidates(list, kind) {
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
                std::borrow::Cow::Owned(a)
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
    let bytes = match guarded(|| save(product, &edited)) {
        Ok(b) => b,
        Err(e) => {
            let mut m = step(if e.starts_with("panic:") { "crash" } else { "save_error" }, Some(e));
            m.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
            return Value::Object(m);
        }
    };
    drop(edited);
    let name = format!("{stem}__{kind}.{ext}");
    std::fs::write(out.join(&name), &bytes).unwrap();
    record.insert("file".into(), json!(name));
    let kind_of = if ext == "xlsm" { ArtifactKind::Xlsm } else { ArtifactKind::Xlsx };
    let mut m = match guarded(|| product.open(&bytes, kind_of).map_err(|e| e.message)) {
        Ok(reopened) => {
            let dump = sheets(&reopened).map(sheet_dump).unwrap_or(Value::Null);
            let mut m = step("ok", None);
            m.insert("sheets".into(), json!(dump.as_array().map(Vec::len).unwrap_or(0)));
            m.insert("cells_dump".into(), dump);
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
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("xlsx").to_ascii_lowercase();
    let kind = if ext == "xlsm" { ArtifactKind::Xlsm } else { ArtifactKind::Xlsx };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return json!({"file": key, "status": "open_error", "message": format!("read: {e}")}),
    };
    let artifact = match guarded(|| product.open(&bytes, kind).map_err(|e| e.message)) {
        Ok(a) => a,
        Err(e) => {
            let status = if e.starts_with("panic:") { "crash" } else { "open_error" };
            return json!({"file": key, "status": status, "message": e, "ms": started.elapsed().as_millis() as u64});
        }
    };
    let open_ms = started.elapsed().as_millis() as u64;
    let mut variants = Map::new();
    for kind in ["none", "word", "cell", "struct"] {
        variants.insert(kind.into(), save_variant(product, &artifact, kind, &ext, out, key));
    }
    let source = sheets(&artifact).map(sheet_dump).unwrap_or(Value::Null);
    let mut rec = Map::new();
    rec.insert("file".into(), json!(key));
    rec.insert("sheet_names".into(), json!(sheets(&artifact).map(|l| l.iter().map(|s| s.name.clone()).collect::<Vec<_>>()).unwrap_or_default()));
    rec.insert("source_cells".into(), source);
    rec.insert("open_ms".into(), json!(open_ms));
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
    rec.insert("variants".into(), Value::Object(variants));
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
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xlsx") || e.eq_ignore_ascii_case("xlsm")) {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/").replace('/', "__");
            out.push((rel, p));
        }
    }
}

#[test]
#[ignore = "real-world corpus round trip; needs DLT_XCORPUS_IN and DLT_XCORPUS_OUT"]
fn corpus_roundtrip() {
    let (Some(input), Some(out)) = (std::env::var_os("DLT_XCORPUS_IN"), std::env::var_os("DLT_XCORPUS_OUT")) else {
        eprintln!("corpus_roundtrip: set DLT_XCORPUS_IN and DLT_XCORPUS_OUT");
        return;
    };
    let (input, out) = (PathBuf::from(input), PathBuf::from(out));
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("DLT_XCORPUS_ONLY").ok();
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
