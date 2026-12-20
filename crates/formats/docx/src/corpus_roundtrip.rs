//! Product half of the real-world DOCX round trip (tests/word-oracle/corpus_roundtrip.py, docs/office/word-corpus-roundtrip.md).
//!
//! For every `.docx` in `DLT_CORPUS_IN` it opens the file as the application does (`DocxEngine::open`), lays it out,
//! and saves it four times into `DLT_CORPUS_OUT`: unedited (`__none`), with a paragraph inserted after the first body
//! paragraph (`__para`), with one word replaced (`__word`), and with text appended to the first table cell (`__cell`).
//! Each output is opened again by the product. `<stem>.json` records what happened (panic, error, time out), the
//! product's body text, its page count, and for each edit the text it removed and added, which the Python half
//! compares with Word's reading of the source and of each output.
//!
//! Run: `DLT_CORPUS_IN=DIR DLT_CORPUS_OUT=DIR cargo test -p designllm-docx --lib corpus_roundtrip -- --ignored --nocapture`.
//! Files are taken in name order; `DLT_CORPUS_ONLY=a,b` restricts them to names containing one of the substrings.
//! The record also holds the laid-out text items (`page_items`) and the body paragraphs (`paragraphs`) for the line
//! comparison with Word's PDF (`tests/word-oracle/created_breaks.py corpus`); `DLT_CORPUS_LAYOUT_ONLY=1` skips the saves.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, FlowBlock, FlowDocument, Operation, Paragraph, TextRange};
use designllm_flow as flow;
use serde_json::{json, Map, Value};

use crate::engine::{document_of, DocxEngine};
use crate::word_axes::{new_paragraph, Assets, Product};

/// The text the edits add; ASCII markers Word cannot confuse with document text.
const PARA_TEXT: &str = "DLTPARA 삽입한 문단";
const WORD_TEXT: &str = "DLTWORD";
const CELL_TEXT: &str = " DLTCELL";
/// A file whose open, layout and saves take longer than this is recorded as `timeout`.
const FILE_LIMIT: Duration = Duration::from_secs(180);

/// Every paragraph's text as the product holds it, protected runs (fields, symbols) included; object placeholders out.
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

/// Body paragraphs by paragraph id and by the id of each of their runs (the node of a text item): [ordinal in body order,
/// inside a table].
fn body_paragraphs(document: &FlowDocument) -> Value {
    fn walk(blocks: &[FlowBlock], in_table: bool, out: &mut Map<String, Value>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    let n = out.get("#count").and_then(Value::as_u64).unwrap_or(0);
                    out.insert("#count".into(), json!(n + 1));
                    out.insert(p.id.clone(), json!([n, in_table]));
                    for run in &p.runs {
                        out.insert(run.id.clone(), json!([n, in_table]));
                    }
                }
                FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|c| walk(&c.blocks, true, out)),
                _ => {}
            }
        }
    }
    let mut out = Map::new();
    document.sections.iter().for_each(|s| walk(&s.blocks, false, &mut out));
    Value::Object(out)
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
                Some(p) => new_paragraph(p, PARA_TEXT),
                None => new_paragraph(&Paragraph { id: String::new(), runs: Vec::new(), style_ref: None, format: Default::default() }, PARA_TEXT),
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

/// Saves `artifact` (edited by the first accepted candidate of `kind`), writes `<stem>__<kind>.docx`, and reopens it.
fn save_variant(product: &Product, artifact: &Artifact, assets: &Assets, kind: &str, out: &Path, stem: &str) -> Value {
    let mut record = Map::new();
    let changed = if kind == "none" {
        artifact.clone()
    } else {
        let document = document_of(artifact).unwrap();
        let ctx = EngineContext { assets, renderer: &product.renderer };
        let mut refusals = Vec::new();
        let mut applied = None;
        for (op, removed, added) in candidates(document, kind) {
            match guarded(|| DocxEngine.prepare_change(artifact, &[op], &ctx).map_err(|e| e.message)) {
                Ok(prepared) => {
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
    let bytes = match guarded(|| product.save(&changed, assets)) {
        Ok(b) => b,
        Err(e) => {
            record.insert("status".into(), json!("save_error"));
            record.insert("error".into(), json!(e));
            return Value::Object(record);
        }
    };
    let name = format!("{stem}__{kind}.docx");
    std::fs::write(out.join(&name), &bytes).unwrap();
    record.insert("file".into(), json!(name));
    let again = Assets::default();
    match guarded(|| product.open(&bytes, &again)) {
        Ok(reopened) => {
            record.insert("status".into(), json!("saved"));
            record.insert("reopen_text".into(), json!(body_text(document_of(&reopened).unwrap())));
        }
        Err(e) => {
            record.insert("status".into(), json!("reopen_error"));
            record.insert("error".into(), json!(e));
        }
    }
    Value::Object(record)
}

fn one_file(product: &Product, path: &Path, out: &Path) -> Value {
    let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
    let bytes = std::fs::read(path).unwrap();
    let mut record = Map::new();
    record.insert("file".into(), json!(path.file_name().unwrap().to_string_lossy()));
    let assets = Assets::default();
    let started = Instant::now();
    let artifact = match guarded(|| product.open(&bytes, &assets)) {
        Ok(a) => a,
        Err(e) => {
            record.insert("open".into(), json!(if e.starts_with("panic") { "panic" } else { "error" }));
            record.insert("error".into(), json!(e));
            return Value::Object(record);
        }
    };
    record.insert("open".into(), json!("ok"));
    record.insert("open_ms".into(), json!(started.elapsed().as_millis() as u64));
    let document = document_of(&artifact).unwrap();
    record.insert("text".into(), json!(body_text(document)));
    record.insert("sections".into(), json!(document.sections.len()));
    let started = Instant::now();
    match guarded(|| product.layout(&artifact, &assets)) {
        Ok(scene) => {
            record.insert("pages".into(), json!(scene.pages.len()));
            // The first text of each page with its font, size and top, to see where the product's pages part from Word's.
            let heads: Vec<Value> = scene
                .pages
                .iter()
                .map(|page| {
                    let texts: Vec<_> = page.primitives.iter().filter_map(|p| match p {
                        designllm_contracts::Primitive::Text { text, style, bounds, .. } => Some((text, style, bounds)),
                        _ => None,
                    }).collect();
                    let images: Vec<String> = page.primitives.iter().filter_map(|p| match p {
                        designllm_contracts::Primitive::Image { bounds, .. } => Some(format!("{:.0}x{:.0}@{:.0}", bounds.width as f64 / 12700.0, bounds.height as f64 / 12700.0, bounds.y as f64 / 12700.0)),
                        _ => None,
                    }).collect();
                    match texts.first() {
                        Some((text, style, bounds)) => json!({"images": images, "text": text.chars().take(40).collect::<String>(), "font": style.font_family, "chars": texts.iter().map(|t| t.0.chars().count()).sum::<usize>(), "last": texts.last().map(|t| t.0.chars().take(40).collect::<String>()),
                            "size_pt": style.font_size as f64 / designllm_contracts::EMU_PER_PT as f64, "lines": texts.len(),
                            "top_pt": bounds.y as f64 / designllm_contracts::EMU_PER_PT as f64}),
                        None => json!({"images": images}),
                    }
                })
                .collect();
            record.insert("page_heads".into(), json!(heads));
            // Line starts against Word's PDF (tests/word-oracle/created_breaks.py `corpus`).
            record.insert("page_items".into(), json!(crate::created_docs::page_items(&scene)));
            record.insert("paragraphs".into(), body_paragraphs(document));
        }
        Err(e) => {
            record.insert("layout_error".into(), json!(e));
        }
    }
    record.insert("layout_ms".into(), json!(started.elapsed().as_millis() as u64));
    let mut saves = Map::new();
    // `DLT_CORPUS_LAYOUT_ONLY=1`: open and lay out only, for the line comparison.
    let kinds: &[&str] = if std::env::var_os("DLT_CORPUS_LAYOUT_ONLY").is_some() { &[] } else { &["none", "para", "word", "cell"] };
    for &kind in kinds {
        saves.insert(kind.into(), save_variant(product, &artifact, &assets, kind, out, &stem));
    }
    record.insert("saves".into(), Value::Object(saves));
    Value::Object(record)
}

#[test]
#[ignore = "real-world corpus round trip; needs DLT_CORPUS_IN and DLT_CORPUS_OUT"]
fn corpus_roundtrip() {
    let (Some(input), Some(out)) = (std::env::var_os("DLT_CORPUS_IN"), std::env::var_os("DLT_CORPUS_OUT")) else {
        eprintln!("corpus_roundtrip: set DLT_CORPUS_IN and DLT_CORPUS_OUT");
        return;
    };
    let (input, out) = (PathBuf::from(input), PathBuf::from(out));
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("DLT_CORPUS_ONLY").ok();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&input)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("docx")))
        .filter(|p| only.as_deref().is_none_or(|o| o.split(",").any(|o| p.to_string_lossy().contains(o))))
        .collect();
    files.sort();
    let product = Arc::new(Product::new());
    for path in files {
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let (tx, rx) = mpsc::channel();
        let (p, f, o) = (product.clone(), path.clone(), out.clone());
        // A file that hangs is recorded and left running; the next file goes on.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let _ = tx.send(one_file(&p, &f, &o));
            })
            .unwrap();
        let record = rx.recv_timeout(FILE_LIMIT).unwrap_or_else(|_| json!({"file": path.file_name().unwrap().to_string_lossy(), "open": "timeout"}));
        eprintln!("{stem}: open {} pages {}", record["open"], record.get("pages").unwrap_or(&Value::Null));
        std::fs::write(out.join(format!("{stem}.json")), serde_json::to_string_pretty(&record).unwrap()).unwrap();
    }
}
