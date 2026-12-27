//! Replay docs/office/word-axes2.jsonl: lists, styles, fields, revisions and comments, pictures, and section headers,
//! each crossed over conditions whose every expected value Word measured (tests/word-oracle/word_axes2.py). No
//! expected value is written by hand here.
//!
//! The file stores each base document as its parts; a case names its base and, for an edit, one operation. The SHA-256
//! of every part must equal the one the oracle stored with the case, or the replay stops.
//!
//! - `list`: the list label the product draws before each marked paragraph (the `#marker` text of the scene) against
//!   Word's `ListFormat.ListString`, before and after insert, delete and level edits. The top of each marked paragraph
//!   (`y`) is compared with Word's `Information(6)` of the product's line top on the file's y grid (word_axes.rs `info_y`); the same for `style`,
//!   `field_page`, `field_body` (before and after `UpdateFields`) and `header`.
//! - `review`: the revisions in document order with the index of their top-level block and whether they mark a paragraph.
//! - `style`: font size, bold, italic, colour of the first run and space before and after of each marked paragraph in
//!   the product's model, and the page of the paragraph in its layout, against Word's; also after named-style edits.
//! - `field_page`: the footer field text drawn on each page against Word's PDF.
//! - `field_body`: the text the product shows for each body paragraph (object placeholders U+FFFC removed) against
//!   Word's display before `Fields.Update` (`cached`), and the text after `UpdateFields` against Word's after it (`updated`).
//! - `image`: the page and box of the picture, and the page and line top of each marked paragraph.
//! - `header`: header and footer tokens on each page.
//!
//! Invariants: `save` (an unchanged save keeps document.xml), `roundtrip` (reopening and saving an edit keeps it), and
//! `reopen` (Word opens the product's edited file without repair and reads the same text, labels, revisions and comments;
//! recorded by `word_axes2.py --reopen` and checked when the output's digest, revision dates blanked, still matches).
//!
//! The default test is a ratchet over `word_axes2_known.txt` (a new difference fails, and so does a listed one that no
//! longer occurs); `DLT_WRITE_KNOWN=1` rewrites the list after review. Families that need the layout are skipped, with
//! their lines, when Times New Roman or Malgun Gothic is missing. `DLT_WORD_AXES2_OUT=DIR` writes the edited outputs.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use designllm_contracts::{
    sha256, Artifact, EngineAdapter, EngineContext, FlowBlock, FlowDocument, Operation, ParagraphFormat, Primitive, RenderScene, StoryKind,
    StoryPart, StylePatch, TextRange, EMU_PER_PT,
};
use designllm_flow as flow;
use designllm_package::Package;
use roxmltree::Node;
use serde_json::{json, Value};

use crate::engine::{document_of, DocxEngine};
use crate::word_axes::{
    block_after, find_paragraph, first_token, first_y_difference, int, layout_marker, new_paragraph, package_struct, st, text_only, tokens,
    info_y, y_grid, y_values, Assets, Product,
};

const CASES: &str = include_str!("../../../../docs/office/word-axes2.jsonl");
const KNOWN: &str = include_str!("word_axes2_known.txt");
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// Families whose answers come from the product's layout (system fonts).
const LAYOUT_FAMILIES: [&str; 6] = ["list", "style", "field_page", "field_body", "image", "header"];
/// Largest distance (pt) between Word's and the product's position of a picture or a line that counts as equal.
const POSITION_TOLERANCE: f64 = 1.0;

struct Data {
    bases: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    cases: Vec<Value>,
    reopen: BTreeMap<String, Value>,
    /// The y grid in pt of this file (`word_axes::y_grid`); Word's y is `word_axes::info_y` of the product's line top.
    grid: f64,
}

fn base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("base64 {c}"),
    };
    let clean: Vec<u8> = text.bytes().filter(|c| *c != b'=').collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= u32::from(value(*c)) << (18 - 6 * i);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..chunk.len()]);
    }
    out
}

fn load() -> Data {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let mut data = Data { bases: BTreeMap::new(), cases: Vec::new(), reopen: BTreeMap::new(), grid: 0.0 };
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for line in lines {
        if let Some(zipped) = line.get("blobs") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(base64(st(zipped)))).unwrap();
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i).unwrap();
                let name = entry.name().unwrap().to_string();
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
                blobs.insert(name, bytes);
            }
        } else if let Some(name) = line.get("base").filter(|_| line.get("parts").is_some()) {
            let parts = line["parts"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), blobs[st(v)].clone())).collect();
            data.bases.insert(st(name).to_owned(), parts);
        } else if let Some(id) = line.get("reopen") {
            data.reopen.insert(st(id).to_owned(), line.clone());
        } else {
            data.cases.push(line);
        }
    }
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, data.cases.len());
    let mut ys = Vec::new();
    data.cases.iter().for_each(|case| y_values(&case["word"], &mut ys));
    let grid = y_grid(&meta, &ys);
    data.grid = grid;
    eprintln!("word_axes2: Word's y grid {grid} pt");
    data
}

/// The case's package. Panics when a part differs from the one Word measured.
fn source(data: &Data, case: &Value) -> Vec<u8> {
    let parts = &data.bases[st(&case["base"])];
    let measured: BTreeMap<String, String> = case["word"]["parts"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), st(v).to_owned())).collect();
    let built: BTreeMap<String, String> = parts.iter().map(|(k, v)| (k.clone(), sha256(v))).collect();
    assert_eq!(built, measured, "{}: the stored base differs from the parts Word measured", st(&case["id"]));
    let mut package = Package::new();
    for (name, bytes) in parts {
        package.set_part(name, bytes.clone()).unwrap();
    }
    package.encode().unwrap()
}

/// SHA-256 of a product output with revision dates blanked, as `word_axes2.py` `output_digest` computes it: the product
/// stamps tracked changes with the time of the edit.
fn output_digest(bytes: &[u8]) -> String {
    let package = Package::open(bytes).unwrap();
    let mut names = package.names();
    names.sort();
    let mut all = Vec::new();
    for name in names {
        let data = package.part(&name).unwrap();
        all.extend_from_slice(name.as_bytes());
        all.push(0);
        let mut i = 0;
        const KEY: &[u8] = b"w:date=\"";
        while i < data.len() {
            if data[i..].starts_with(KEY) {
                all.extend_from_slice(KEY);
                i += KEY.len();
                while i < data.len() && data[i] != b'"' {
                    i += 1;
                }
                continue;
            }
            all.push(data[i]);
            i += 1;
        }
        all.push(0);
    }
    sha256(&all)
}

// ---------------------------------------------------------------- readings of the product

/// The label drawn before each marked paragraph (`""` for none), by marker.
fn labels(document: &FlowDocument, scene: &RenderScene) -> BTreeMap<String, String> {
    let mut drawn = BTreeMap::new();
    for page in &scene.pages {
        for primitive in &page.primitives {
            if let Primitive::Text { node_id, text, .. } = primitive {
                if let Some(pid) = node_id.strip_suffix("#marker") {
                    drawn.insert(pid.to_owned(), text.clone());
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        if let Some((marker, _)) = layout_marker(&flow::logical_text(p)) {
            out.entry(marker).or_insert_with(|| drawn.get(&p.id).cloned().unwrap_or_default());
        }
    });
    out
}

/// Page (1-based) and top (pt) of the line that holds the marker of each marked paragraph, in document order.
fn marker_positions(document: &FlowDocument, scene: &RenderScene) -> Vec<(String, i64, f64)> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some((marker, offset)) = layout_marker(&flow::logical_text(p)) else { return };
        let mut found = (0, 0.0);
        'pages: for (index, page) in scene.pages.iter().enumerate() {
            for region in &page.source_map {
                let Some(range) = region.logical_range.as_ref().filter(|r| r.paragraph_id == p.id) else { continue };
                if (range.start as usize) <= offset && offset < range.end as usize {
                    found = (index as i64 + 1, region.bounds.y as f64 / EMU_PER_PT as f64);
                    break 'pages;
                }
            }
        }
        out.push((marker, found.0, found.1));
    });
    out
}

fn pt(emu: i64) -> f64 {
    (emu as f64 / EMU_PER_PT as f64 * 100.0).round() / 100.0
}

/// Size, bold, italic, colour of the first run and spacing of each marked paragraph of the model.
fn style_props(document: &FlowDocument) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some((marker, _)) = layout_marker(&flow::logical_text(p)) else { return };
        let style = p.runs.first().map(|r| r.style.clone()).unwrap_or_default();
        let color = style.color.trim_start_matches('#').to_uppercase();
        out.insert(
            marker,
            json!({"size": pt(style.font_size), "bold": style.bold, "italic": style.italic, "color": color,
                   "before": pt(p.format.space_before), "after": pt(p.format.space_after)}),
        );
    });
    out
}

/// The footer fields of a page as `word_axes2.py` `FOOTER_FIELDS` finds them: `FTRA/1/4/2`, joined by spaces.
fn footer_fields(text: &str) -> String {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("FTR") {
        let after = &rest[at..];
        let token: String = after.chars().take_while(char::is_ascii_uppercase).collect();
        let tail = &after[token.len()..];
        let parsed = (|| {
            let tail = tail.strip_prefix(" PG-")?;
            let (page, tail) = tail.split_once("-OF-")?;
            let (pages, tail) = tail.split_once("-SP-")?;
            let (section, _) = tail.split_once("-END")?;
            Some(format!("{token}/{page}/{pages}/{section}"))
        })();
        if token.len() > 3 {
            if let Some(f) = parsed {
                found.push(f);
            }
        }
        rest = &rest[at + 3..];
    }
    found.join(" ")
}

fn page_text(page: &designllm_contracts::RenderPage) -> String {
    page.primitives.iter().filter_map(|p| if let Primitive::Text { text, .. } = p { Some(text.as_str()) } else { None }).collect()
}

/// The text the product shows for each body paragraph: its logical text without object placeholders.
fn shown_texts(document: &FlowDocument) -> Vec<String> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| out.push(flow::logical_text(p).replace('\u{FFFC}', "")));
    out
}

// ---------------------------------------------------------------- review reading (copy of word_axes2.py review_struct)

fn is_w(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(W) && n.tag_name().name() == name
}

fn wattr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute((W, name))
}

fn text_of(el: Node, deleted: bool) -> String {
    el.descendants().filter(|c| is_w(*c, "t") || (deleted && is_w(*c, "delText"))).map(|c| c.text().unwrap_or("")).collect()
}

fn review_struct(bytes: &[u8]) -> Value {
    let package = Package::open(bytes).unwrap();
    let text = std::str::from_utf8(package.part("word/document.xml").unwrap()).unwrap().to_owned();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let body = doc.root_element().children().find(|c| is_w(*c, "body")).unwrap();
    // [kind, text, index of the top-level block in body, "mark" or "run"], in document order, as word_axes2.py review_struct.
    let mut revisions = Vec::new();
    let blocks: Vec<Node> = body.children().filter(|c| c.is_element()).collect();
    for (index, block) in blocks.iter().enumerate() {
        for el in block.descendants().filter(|n| is_w(*n, "ins") || is_w(*n, "del")) {
            let runs: Vec<Node> = el.children().filter(|c| is_w(*c, "r")).collect();
            let shown = if runs.is_empty() { "\u{00B6}".to_owned() } else { runs.iter().map(|r| text_of(*r, true)).collect() };
            let mark = el.parent_element().is_some_and(|r| is_w(r, "rPr") && r.parent_element().is_some_and(|p| is_w(p, "pPr")));
            revisions.push(json!([el.tag_name().name(), shown, index, if mark { "mark" } else { "run" }]));
        }
    }
    let mut notes = BTreeMap::new();
    if let Ok(comments) = package.part("word/comments.xml") {
        let text = std::str::from_utf8(comments).unwrap().to_owned();
        let cdoc = roxmltree::Document::parse(&text).unwrap();
        for c in cdoc.root_element().children().filter(|c| is_w(*c, "comment")) {
            notes.insert(wattr(c, "id").unwrap_or_default().to_owned(), text_of(c, false));
        }
    }
    let (mut order, mut scopes, mut open, mut refs) = (Vec::<String>::new(), BTreeMap::<String, String>::new(), Vec::<String>::new(), BTreeSet::new());
    for el in body.descendants().filter(|n| n.is_element()) {
        let id = || wattr(el, "id").unwrap_or_default().to_owned();
        if is_w(el, "commentRangeStart") {
            let cid = id();
            if !order.contains(&cid) {
                order.push(cid.clone());
            }
            scopes.entry(cid.clone()).or_default();
            open.push(cid);
        } else if is_w(el, "commentRangeEnd") {
            let cid = id();
            if let Some(i) = open.iter().position(|c| *c == cid) {
                open.remove(i);
            }
        } else if is_w(el, "commentReference") {
            let cid = id();
            refs.insert(cid.clone());
            if !order.contains(&cid) {
                order.push(cid);
            }
        } else if is_w(el, "t") {
            for cid in &open {
                scopes.get_mut(cid).unwrap().push_str(el.text().unwrap_or(""));
            }
        }
    }
    let comments: Vec<Value> = order.iter().map(|c| json!({"text": notes.get(c), "scope": scopes.get(c), "ref": refs.contains(c)})).collect();
    let mut orphans: Vec<&String> = notes.iter().filter(|(c, _)| !order.contains(c)).map(|(_, t)| t).collect();
    orphans.sort();
    let paras: Vec<Value> = text_only(&package_struct(bytes))
        .as_array()
        .unwrap()
        .iter()
        .map(|b| if st(&b["t"]) == "p" { b["text"].clone() } else { json!("<table>") })
        .collect();
    json!({"paras": paras, "revisions": revisions, "comments": comments, "orphans": orphans})
}

// ---------------------------------------------------------------- edits

fn shown(p: &designllm_contracts::Paragraph) -> String {
    flow::logical_text(p).replace('\u{FFFC}', "")
}

fn edit_operation(document: &FlowDocument, op: &Value) -> Result<Operation, String> {
    let marker = |key: &str| st(&op[key]);
    Ok(match st(&op["op"]) {
        "remove" => Operation::RemoveNode { node_id: find_paragraph(document, marker("target")).id.clone() },
        "replace" => {
            let p = find_paragraph(document, marker("target"));
            let text = flow::logical_text(p);
            let at = text.find(st(&op["find"])).ok_or_else(|| format!("{} not in {text:?}", st(&op["find"])))?;
            let start = text[..at].chars().count() as u32;
            let end = start + st(&op["find"]).chars().count() as u32;
            Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start, end }, text: st(&op["text"]).into() }
        }
        "set_text" => {
            let id = match op.get("find") {
                Some(find) => {
                    let mut found = None;
                    flow::tree::for_each_paragraph(document, |p| {
                        if found.is_none() && shown(p) == st(find) {
                            found = Some(p.id.clone());
                        }
                    });
                    found.ok_or("no paragraph with that text")?
                }
                None => find_paragraph(document, marker("target")).id.clone(),
            };
            Operation::SetText { node_id: id, text: st(&op["text"]).into() }
        }
        "insert_para" => {
            let after = marker("after");
            let (section_id, index) = block_after(document, after);
            let like_marker = op.get("like").map_or(after, |l| st(l));
            let mut block = new_paragraph(find_paragraph(document, like_marker), st(&op["text"]));
            if op.get("list").and_then(Value::as_str) == Some("none") {
                block.format.list = None;
                block.format.left_indent = 0;
                block.format.indent = 0;
            }
            if op.get("page_break_before").and_then(Value::as_bool) == Some(true) {
                block.format.page_break_before = true;
            }
            Operation::InsertFlowBlock { section_id, index, block: FlowBlock::Paragraph(block) }
        }
        "level" => {
            let p = find_paragraph(document, marker("target"));
            let mut list = p.format.list.clone().ok_or("not a list paragraph")?;
            list.level = int(&op["level"]) as u8;
            Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: ParagraphFormat { list: Some(list), ..p.format.clone() } }
        }
        "named" => {
            let patch = StylePatch {
                font_size: op.get("size").map(|s| int(s) * EMU_PER_PT),
                bold: op.get("bold").and_then(Value::as_bool),
                italic: op.get("italic").and_then(Value::as_bool),
                ..StylePatch::default()
            };
            Operation::SetNamedStyle { name: st(&op["style"]).into(), patch, clear_overrides: false }
        }
        "header_text" => {
            // Word's section and kind are 1-based (Sections(n), Headers(1) default, 2 first page, 3 even page).
            let section = op["section"].as_u64().ok_or("section")? as u32 - 1;
            let kind = match op["kind"].as_u64() {
                Some(1) => StoryKind::Default,
                Some(2) => StoryKind::First,
                Some(3) => StoryKind::Even,
                _ => return Err("kind".into()),
            };
            Operation::SetStoryText { section, kind, part: StoryPart::Header, paragraph: 0, text: st(&op["text"]).into(), unlink: false, fields: false }
        }
        other => panic!("unknown edit {other}"),
    })
}

/// An opened case after its edit: the artifact as edited (with its asset store), the saved bytes, and the artifact
/// reopened from them (with its own store).
struct Edited {
    changed: Artifact,
    changed_assets: Assets,
    output: Vec<u8>,
    reopened: Artifact,
    assets: Assets,
}

/// The artifact a case reads: the opened base, or the edit saved and reopened.
struct Opened {
    edited: Option<Edited>,
    base: Option<(Artifact, Assets)>,
}

impl Opened {
    fn artifact(&self) -> (&Artifact, &Assets) {
        match (&self.edited, &self.base) {
            (Some(e), _) => (&e.reopened, &e.assets),
            (None, Some((a, s))) => (a, s),
            (None, None) => unreachable!(),
        }
    }
}

fn edit(case: &Value, product: &Product, bytes: &[u8], found: &mut BTreeMap<String, String>) -> Option<Edited> {
    let id = st(&case["id"]);
    let family = st(&case["family"]);
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).unwrap_or_else(|e| panic!("{id}: open {e}"));
    let operation = match edit_operation(document_of(&artifact).unwrap(), &case["op"]) {
        Ok(op) => op,
        Err(message) => {
            found.insert(format!("{family} {id} unsupported"), message);
            return None;
        }
    };
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let changed = match DocxEngine.prepare_change(&artifact, &[operation], &ctx) {
        Ok(prepared) => prepared.artifact,
        Err(error) => {
            if case["word"].get("refused").is_none() {
                found.insert(format!("{family} {id} refused"), format!("Word applied it, product refused: {}", error.message));
            }
            return None;
        }
    };
    if let Some(message) = case["word"].get("refused") {
        found.insert(format!("{family} {id} applied"), format!("Word refused it ({message}), product applied it"));
    }
    let output = match product.save(&changed, &assets) {
        Ok(o) => o,
        Err(message) => {
            found.insert(format!("{family} {id} save"), message);
            return None;
        }
    };
    let again = Assets::default();
    let reopened = match product.open(&output, &again) {
        Ok(a) => a,
        Err(message) => {
            found.insert(format!("invariant {id} roundtrip"), format!("reopen refused: {message}"));
            return None;
        }
    };
    // Reopening the output and saving it again keeps the body.
    match product.save(&reopened, &again) {
        Ok(resaved) if package_struct(&resaved) != package_struct(&output) => {
            found.insert(format!("invariant {id} roundtrip"), "the body changes on a second save".into());
        }
        Err(message) => {
            found.insert(format!("invariant {id} roundtrip"), format!("second save refused: {message}"));
        }
        _ => {}
    }
    Some(Edited { changed, changed_assets: assets, output, reopened, assets: again })
}

// ---------------------------------------------------------------- comparisons

fn first_map_difference(word: &BTreeMap<String, Value>, product: &BTreeMap<String, Value>, order: &[String]) -> Option<String> {
    let differing: Vec<&String> = order.iter().filter(|m| word.get(*m) != product.get(*m)).collect();
    let first = differing.first()?;
    Some(format!(
        "{first}: Word {}, product {}; {} of {} differ",
        word.get(*first).map_or("none".into(), Value::to_string),
        product.get(*first).map_or("none".into(), Value::to_string),
        differing.len(),
        order.len()
    ))
}

fn list_difference(word: &[Value], product: &[Value]) -> Option<String> {
    let n = word.len().max(product.len());
    let differing: Vec<usize> = (0..n).filter(|&i| word.get(i) != product.get(i)).collect();
    let &first = differing.first()?;
    let show = |v: Option<&Value>| v.map_or("none".into(), Value::to_string);
    Some(format!("[{first}] Word {}, product {}; {} of {n} differ", show(word.get(first)), show(product.get(first)), differing.len()))
}

fn order_of(word: &Value) -> Vec<String> {
    word.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

/// Word's labels and props are JSON objects in document order; serde_json keeps keys sorted, so the order is the markers'.
fn markers_in(document: &FlowDocument) -> Vec<String> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        if let Some((m, _)) = layout_marker(&flow::logical_text(p)) {
            out.push(m);
        }
    });
    out
}

struct Run<'a> {
    product: &'a Product,
    data: &'a Data,
    out_dir: Option<PathBuf>,
    found: BTreeMap<String, String>,
    stale: Vec<String>,
}

impl Run<'_> {
    fn layout(&mut self, id: &str, family: &str, artifact: &Artifact, assets: &Assets) -> Option<RenderScene> {
        match self.product.layout(artifact, assets) {
            Ok(scene) => Some(scene),
            Err(message) => {
                self.found.insert(format!("{family} {id} layout refused"), message);
                None
            }
        }
    }

    /// Word's top (`layout` of a case: markers, page, y) of each marked paragraph against the product's marker positions.
    /// Markers that differ in order or set are one key; the top is compared by the half-pixel rule.
    fn compare_tops(&mut self, key: &str, word: &Value, document: &FlowDocument, scene: &RenderScene) {
        let markers: Vec<String> = word["markers"].as_array().unwrap().iter().map(|m| st(m).to_owned()).collect();
        let positions = marker_positions(document, scene);
        let product_markers: Vec<String> = positions.iter().map(|(m, _, _)| m.clone()).collect();
        if product_markers != markers {
            self.found.insert(format!("{key} layout markers"), format!("Word {} marked paragraphs, product {}", markers.len(), product_markers.len()));
            return;
        }
        let word_y: Vec<f64> = word["y"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let product_y: Vec<f64> = positions.iter().map(|(_, _, y)| *y).collect();
        let product_pages: Vec<i64> = positions.iter().map(|(_, page, _)| *page).collect();
        if let Some((m, v)) = first_y_difference(&markers, &product_pages, &word_y, &product_y, self.data.grid, &BTreeMap::new()) {
            self.found.insert(format!("{key} y {m}"), v);
        }
        if let Some(path) = std::env::var_os("DLT_WORD_AXES2_Y_OUT") {
            // Every marked paragraph's pair for the error-distribution study: one JSON object per line, appended.
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
            let word_page: Vec<i64> = word["page"].as_array().map_or(vec![], |a| a.iter().map(int).collect());
            for (i, m) in markers.iter().enumerate() {
                let row = json!({"key": key, "marker": m, "word_page": word_page.get(i), "product_page": positions[i].1, "word_y": word_y[i], "product_y": product_y[i]});
                writeln!(file, "{row}").unwrap();
            }
        }
    }

    fn write_output(&self, id: &str, output: &[u8], extra: Value) {
        let Some(dir) = &self.out_dir else { return };
        let name = id.replace('/', "__");
        std::fs::write(dir.join(format!("{name}.docx")), output).unwrap();
        std::fs::write(dir.join(format!("{name}.json")), json!({"id": id, "product": extra}).to_string()).unwrap();
    }

    /// Word's reading of the product's output, when `word_axes2.py --reopen` recorded it for these bytes.
    fn check_reopen(&mut self, id: &str, output: &[u8], word_labels: Option<&Value>) {
        let Some(record) = self.data.reopen.get(id) else {
            self.stale.push(format!("{id} (no reopen record)"));
            return;
        };
        if st(&record["digest"]) != output_digest(output) {
            self.stale.push(format!("{id} (output changed since the reopen record)"));
            return;
        }
        if record["opened"] != json!(true) {
            self.found.insert(format!("reopen {id} opened"), record["error"].to_string());
            return;
        }
        // The text Word reads back is kept as a digest; the case's own comparisons show where a text differs.
        let mine = text_only(&package_struct(output));
        if st(&record["body_sha256"]) != sha256(serde_json::to_string(&mine).unwrap().as_bytes()) {
            self.found.insert(format!("reopen {id} text"), "Word reads other paragraph texts than the product wrote".into());
        }
        let review = review_struct(output);
        let comments = review["comments"].as_array().unwrap().iter().filter(|c| c["ref"] == json!(true)).count() as i64;
        if int(&record["counts"]["comments"]) != comments {
            self.found.insert(format!("reopen {id} comments"), format!("Word counts {}, product wrote {comments}", record["counts"]["comments"]));
        }
        if !record["review"].is_null() && (record["review"]["revisions"] != review["revisions"] || record["review"]["comments"] != review["comments"]) {
            self.found.insert(format!("reopen {id} review"), format!("Word reads {}, product wrote {}", record["review"], review));
        }
        // Word's labels of the product's file against Word's labels after its own edit: whether the saved lists are right,
        // whatever the product draws.
        if let Some(truth) = word_labels {
            let word: BTreeMap<String, Value> = truth.as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let reread: BTreeMap<String, Value> = record["labels"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let order: Vec<String> = word.keys().chain(reread.keys()).cloned().collect::<BTreeSet<_>>().into_iter().collect();
            if let Some(d) = first_map_difference(&word, &reread, &order) {
                self.found.insert(format!("reopen {id} labels"), d.replace("product", "Word on the product's file"));
            }
        }
    }

    fn case(&mut self, case: &Value) {
        let id = st(&case["id"]);
        let family = st(&case["family"]);
        let bytes = source(self.data, case);
        let word = &case["word"];
        let has_op = case.get("op").is_some();
        if !self.product.layout_fonts && LAYOUT_FAMILIES.contains(&family) {
            return;
        }
        // An unchanged save keeps document.xml byte for byte.
        if !has_op {
            let assets = Assets::default();
            let artifact = self.product.open(&bytes, &assets).unwrap_or_else(|e| panic!("{id}: open {e}"));
            match self.product.save(&artifact, &assets) {
                Ok(saved) => {
                    let part = |b: &[u8]| Package::open(b).unwrap().part("word/document.xml").unwrap().to_vec();
                    if part(&saved) != part(&bytes) {
                        self.found.insert(format!("invariant {id} save"), "document.xml changed on an unchanged save".into());
                    }
                }
                Err(message) => {
                    self.found.insert(format!("invariant {id} save"), format!("refused: {message}"));
                }
            }
        }
        match family {
            "list" => {
                let Some(opened) = self.opened_or_edited(case, &bytes) else { return };
                let (artifact, assets) = opened.artifact();
                let Some(scene) = self.layout(id, family, artifact, assets) else { return };
                let mine = labels(document_of(artifact).unwrap(), &scene);
                self.compare_tops(&format!("list {id}"), &word["layout"], document_of(artifact).unwrap(), &scene);
                if let Some(edited) = &opened.edited {
                    // The edited artifact draws the same labels before it is saved.
                    if let Some(before) = self.layout(id, family, &edited.changed, &edited.changed_assets) {
                        if labels(document_of(&edited.changed).unwrap(), &before) != mine {
                            self.found.insert(format!("invariant {id} roundtrip labels"), "the labels change when the edit is saved and reopened".into());
                        }
                    }
                    self.write_output(id, &edited.output, json!({"labels": mine}));
                    self.check_reopen(id, &edited.output, Some(&word["labels"]));
                }
                let word_labels: BTreeMap<String, Value> = word["labels"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                let product_labels: BTreeMap<String, Value> = mine.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                let order = markers_in(document_of(artifact).unwrap());
                if order.iter().cloned().collect::<BTreeSet<_>>() != word_labels.keys().cloned().collect::<BTreeSet<_>>() {
                    self.found.insert(format!("list {id} markers"), format!("Word {:?}, product {order:?}", order_of(&word["labels"])));
                    return;
                }
                if let Some(d) = first_map_difference(&word_labels, &product_labels, &order) {
                    self.found.insert(format!("list {id} labels"), d);
                }
            }
            "style" => {
                let Some(opened) = self.opened_or_edited(case, &bytes) else { return };
                let (artifact, assets) = opened.artifact();
                let Some(scene) = self.layout(id, family, artifact, assets) else { return };
                let document = document_of(artifact).unwrap();
                if let Some(edited) = &opened.edited {
                    self.write_output(id, &edited.output, json!({}));
                    self.check_reopen(id, &edited.output, None);
                }
                let props = style_props(document);
                let pages: BTreeMap<String, i64> = marker_positions(document, &scene).into_iter().map(|(m, p, _)| (m, p)).collect();
                let order = markers_in(document);
                let word_props = word["props"].as_object().unwrap();
                if order.iter().cloned().collect::<BTreeSet<_>>() != word_props.keys().cloned().collect::<BTreeSet<_>>() {
                    self.found.insert(format!("style {id} markers"), format!("product {order:?}"));
                    return;
                }
                let fields: Vec<&str> = word["prop_fields"].as_array().unwrap().iter().map(st).collect();
                for (index, field) in fields.iter().copied().enumerate() {
                    let w: BTreeMap<String, Value> = word_props.iter().map(|(m, v)| (m.clone(), v[index].clone())).collect();
                    let p: BTreeMap<String, Value> = order
                        .iter()
                        .map(|m| (m.clone(), if field == "page" { json!(pages.get(m).copied().unwrap_or(0)) } else { props[m][field].clone() }))
                        .collect();
                    let w = w.into_iter().map(|(k, v)| (k, normalize(field, v))).collect();
                    let p = p.into_iter().map(|(k, v)| (k, normalize(field, v))).collect();
                    if let Some(d) = first_map_difference(&w, &p, &order) {
                        self.found.insert(format!("style {id} {field}"), d);
                    }
                }
                if int(&word["pages"]) != scene.pages.len() as i64 {
                    self.found.insert(format!("style {id} pages"), format!("Word {}, product {}", word["pages"], scene.pages.len()));
                }
                self.compare_tops(&format!("style {id}"), &word["layout"], document, &scene);
            }
            "field_page" => {
                let assets = Assets::default();
                let artifact = self.product.open(&bytes, &assets).unwrap();
                let Some(scene) = self.layout(id, family, &artifact, &assets) else { return };
                let mine: Vec<Value> = scene.pages.iter().map(|p| json!(footer_fields(&page_text(p)))).collect();
                if let Some(d) = list_difference(word["footers"].as_array().unwrap(), &mine) {
                    self.found.insert(format!("field_page {id} footers"), d);
                }
                self.compare_tops(&format!("field_page {id}"), &word["layout"], document_of(&artifact).unwrap(), &scene);
            }
            "field_body" => {
                let Some(opened) = self.opened_or_edited(case, &bytes) else { return };
                if let Some(edited) = &opened.edited {
                    self.write_output(id, &edited.output, json!({}));
                    self.check_reopen(id, &edited.output, None);
                }
                let (artifact, assets) = opened.artifact();
                let mine: Vec<Value> = shown_texts(document_of(artifact).unwrap()).into_iter().map(Value::from).collect();
                if let Some(d) = list_difference(word["cached"].as_array().unwrap(), &mine) {
                    self.found.insert(format!("field_body {id} cached"), d);
                }
                if let Some(scene) = self.layout(id, family, artifact, assets) {
                    self.compare_tops(&format!("field_body {id} cached"), &word["layout_cached"], document_of(artifact).unwrap(), &scene);
                }
                // Word's updated view is Fields.Update on the document; the product's counterpart is UpdateFields on the same
                // document, read back from the model text.
                let context = EngineContext { assets, renderer: &self.product.renderer };
                let prepared = DocxEngine.prepare_change(artifact, &[Operation::UpdateFields], &context).unwrap_or_else(|e| panic!("{id}: UpdateFields {e:?}"));
                let updated: Vec<Value> = shown_texts(document_of(&prepared.artifact).unwrap()).into_iter().map(Value::from).collect();
                if let Some(d) = list_difference(word["updated"].as_array().unwrap(), &updated) {
                    self.found.insert(format!("field_body {id} updated"), d);
                }
                match self.product.layout(&prepared.artifact, assets) {
                    Ok(scene) => self.compare_tops(&format!("field_body {id} updated"), &word["layout"], document_of(&prepared.artifact).unwrap(), &scene),
                    Err(message) => {
                        self.found.insert(format!("field_body {id} layout refused"), message);
                    }
                }
            }
            "review" => {
                let Some(edited) = self.opened_or_edited(case, &bytes).and_then(|o| o.edited) else { return };
                self.write_output(id, &edited.output, json!({}));
                self.check_reopen(id, &edited.output, None);
                let mine = review_struct(&edited.output);
                for part in ["paras", "revisions", "comments", "orphans"] {
                    if word["review"][part] != mine[part] {
                        let d = list_difference(word["review"][part].as_array().unwrap(), mine[part].as_array().unwrap()).unwrap_or_default();
                        self.found.insert(format!("review {id} {part}"), d);
                    }
                }
            }
            "image" => {
                let assets = Assets::default();
                let artifact = self.product.open(&bytes, &assets).unwrap();
                let Some(scene) = self.layout(id, family, &artifact, &assets) else { return };
                self.image(id, word, &artifact, &scene);
            }
            "header" => {
                // An edited case is compared after its edit: the header tokens of each page, as Word shows them after the change.
                if has_op {
                    let Some(opened) = self.opened_or_edited(case, &bytes) else { return };
                    let (artifact, assets) = opened.artifact();
                    self.compare_header(id, family, word, artifact, assets);
                    if let Some(edited) = &opened.edited {
                        self.write_output(id, &edited.output, json!({}));
                        self.check_reopen(id, &edited.output, None);
                    }
                    return;
                }
                let assets = Assets::default();
                let artifact = self.product.open(&bytes, &assets).unwrap();
                self.compare_header(id, family, word, &artifact, &assets);
            }
            other => panic!("unknown family {other}"),
        }
    }

    /// The header and footer tokens of each page and the layout tops of a header case, against Word's.
    fn compare_header(&mut self, id: &str, family: &str, word: &Value, artifact: &Artifact, assets: &Assets) {
        let Some(scene) = self.layout(id, family, artifact, assets) else { return };
        let word_marks: Vec<BTreeSet<String>> =
            word["marks"].as_array().unwrap().iter().map(|p| p.as_array().unwrap().iter().map(|t| st(t).to_owned()).collect()).collect();
        let mine: Vec<BTreeSet<String>> = scene
            .pages
            .iter()
            .map(|page| {
                let mut set = BTreeSet::new();
                for p in &page.primitives {
                    if let Primitive::Text { text, .. } = p {
                        tokens(text, &mut set);
                    }
                }
                set.retain(|t| t.starts_with("HDR") || t.starts_with("FTR"));
                set
            })
            .collect();
        let w: Vec<Value> = word_marks.iter().map(|s| json!(s)).collect();
        let p: Vec<Value> = mine.iter().map(|s| json!(s)).collect();
        if let Some(d) = list_difference(&w, &p) {
            self.found.insert(format!("header {id} marks"), d);
        }
        self.compare_tops(&format!("header {id}"), &word["layout"], document_of(artifact).unwrap(), &scene);
    }

    /// The artifact to read: the opened base, or the edit saved and reopened. `None` when the edit stops (recorded).
    fn opened_or_edited(&mut self, case: &Value, bytes: &[u8]) -> Option<Opened> {
        if case.get("op").is_none() {
            let assets = Assets::default();
            let artifact = self.product.open(bytes, &assets).unwrap();
            return Some(Opened { edited: None, base: Some((artifact, assets)) });
        }
        let edited = edit(case, self.product, bytes, &mut self.found)?;
        Some(Opened { edited: Some(edited), base: None })
    }

    fn image(&mut self, id: &str, word: &Value, artifact: &Artifact, scene: &RenderScene) {
        let pictures: Vec<(usize, [f64; 4])> = scene
            .pages
            .iter()
            .enumerate()
            .flat_map(|(i, page)| {
                page.primitives.iter().filter_map(move |p| match p {
                    Primitive::Image { bounds, .. } => {
                        Some((i + 1, [pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)]))
                    }
                    _ => None,
                })
            })
            .collect();
        let word_page = int(&word["image"]["page"]) as usize;
        let word_box: Vec<f64> = word["image"]["box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        match pictures.as_slice() {
            [(page, bx)] => {
                if *page != word_page {
                    self.found.insert(format!("image {id} picture page"), format!("Word {word_page}, product {page}"));
                }
                if bx.iter().zip(&word_box).any(|(a, b)| (a - b).abs() > POSITION_TOLERANCE) {
                    self.found.insert(format!("image {id} picture box"), format!("Word {word_box:?}, product {bx:?}"));
                }
            }
            other => {
                self.found.insert(format!("image {id} picture count"), format!("Word 1 on page {word_page}, product {other:?}"));
            }
        }
        if int(&word["pages"]) != scene.pages.len() as i64 {
            self.found.insert(format!("image {id} pages"), format!("Word {}, product {}", word["pages"], scene.pages.len()));
        }
        let positions = marker_positions(document_of(artifact).unwrap(), scene);
        let markers: Vec<String> = word["markers"].as_array().unwrap().iter().map(|m| st(m).to_owned()).collect();
        if positions.iter().map(|(m, _, _)| m.clone()).collect::<Vec<_>>() != markers {
            self.found.insert(format!("image {id} markers"), format!("{} marked paragraphs, product {}", markers.len(), positions.len()));
            return;
        }
        let word_pages: Vec<i64> = word["page"].as_array().unwrap().iter().map(int).collect();
        let word_y: Vec<f64> = word["y"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let pages: Vec<usize> = (0..markers.len()).filter(|&i| positions[i].1 != word_pages[i]).collect();
        if let Some(&i) = pages.first() {
            self.found.insert(
                format!("image {id} page {}", markers[i]),
                format!("Word {}, product {}; {} of {} differ", word_pages[i], positions[i].1, pages.len(), markers.len()),
            );
        }
        let grid = self.data.grid;
        let tops: Vec<usize> = (0..markers.len())
            .filter(|&i| positions[i].1 == word_pages[i] && (info_y(positions[i].2, grid) - word_y[i]).abs() > 1e-6)
            .collect();
        if let Some(&i) = tops.first() {
            self.found.insert(
                format!("image {id} top {}", markers[i]),
                format!("Word {:.2}, product {:.2}; {} of {} on the same page differ", word_y[i], positions[i].2, tops.len(), markers.len()),
            );
        }
    }
}

/// Word reports automatic text colour as black (`000000`, see word_axes2.py `color_hex`); the product's model leaves
/// an automatic colour empty. Sizes and spacing are compared to the hundredth of a point.
fn normalize(field: &str, v: Value) -> Value {
    match (field, &v) {
        ("color", Value::String(s)) if s.is_empty() => json!("000000"),
        (_, Value::Number(n)) if n.is_f64() => json!((n.as_f64().unwrap() * 100.0).round() / 100.0),
        _ => v,
    }
}

fn replay() -> (BTreeMap<String, String>, bool) {
    let data = load();
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("word_axes2: Times New Roman or Malgun Gothic is not installed; the layout families are skipped");
    }
    let out_dir = std::env::var_os("DLT_WORD_AXES2_OUT").map(PathBuf::from);
    if let Some(dir) = &out_dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut run = Run { product: &product, data: &data, out_dir, found: BTreeMap::new(), stale: Vec::new() };
    for case in &data.cases {
        run.case(case);
    }
    if !run.stale.is_empty() {
        eprintln!("word_axes2: {} edited outputs without a current Word reopen record (run word_axes2.py --reopen):", run.stale.len());
        for s in &run.stale {
            eprintln!("  {s}");
        }
    }
    (run.found, product.layout_fonts)
}

/// The found keys must equal the listed keys exactly. Without the layout fonts the layout families' lines are not checked.
fn ratchet(found: &BTreeMap<String, String>, layout_measured: bool) {
    let layout_line = |l: &str| LAYOUT_FAMILIES.iter().any(|f| l.starts_with(&format!("{f} ")));
    let known: BTreeSet<String> = KNOWN
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| layout_measured || !layout_line(l))
        .map(str::to_owned)
        .collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("word_axes2_known.txt: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() && layout_measured {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("word_axes2_known.txt");
        let head: String = KNOWN.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from word_axes2_known.txt):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn word_axes2_known_differences_only() {
    let (found, layout_measured) = replay();
    ratchet(&found, layout_measured);
}

#[test]
#[ignore = "Strict Word equality over lists, styles, fields, revisions, pictures and headers; open issues are listed in word_axes2_known.txt"]
fn word_axes2_strict() {
    let (found, _) = replay();
    assert!(found.is_empty(), "{} differences:\n{}", found.len(), found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

#[test]
fn base64_decodes_a_png_signature() {
    assert_eq!(base64("iVBORw0KGgo="), b"\x89PNG\r\n\x1a\n");
    let _ = first_token("x");
}

/// Diagnosis of one case (`DLT_DEBUG_CASE=<id>`): Word's answer beside the product's, item by item.
#[test]
#[ignore = "diagnosis of one case named by DLT_DEBUG_CASE"]
fn word_axes2_debug() {
    let Ok(wanted) = std::env::var("DLT_DEBUG_CASE") else { return };
    let data = load();
    let product = Product::new();
    let mut found = BTreeMap::new();
    for case in data.cases.iter().filter(|c| st(&c["id"]) == wanted) {
        let bytes = source(&data, case);
        let word = &case["word"];
        let (artifact, assets, edited) = match case.get("op") {
            Some(_) => {
                let e = edit(case, &product, &bytes, &mut found).expect("edit stopped");
                (e.reopened.clone(), Assets::default(), Some(e))
            }
            None => {
                let assets = Assets::default();
                (product.open(&bytes, &assets).unwrap(), assets, None)
            }
        };
        let assets = match &edited {
            Some(e) => &e.assets,
            None => &assets,
        };
        let document = document_of(&artifact).unwrap();
        flow::tree::for_each_paragraph(document, |p| {
            let runs: Vec<String> = p.runs.iter().map(|r| format!("{:?}{}", r.text, if r.protected { "*" } else { "" })).collect();
            eprintln!("para {:?} list {:?} runs {}", flow::logical_text(p), p.format.list, runs.join(" "));
        });
        match st(&case["family"]) {
            "list" => {
                let scene = product.layout(&artifact, assets).unwrap();
                let mine = labels(document, &scene);
                let before = edited.as_ref().map(|e| labels(document_of(&e.changed).unwrap(), &product.layout(&e.changed, &e.changed_assets).unwrap()));
                for m in markers_in(document) {
                    eprintln!("{m} word {} product {:?} before-save {:?}", word["labels"][&m], mine[&m], before.as_ref().map(|b| b[&m].clone()));
                }
            }
            "review" => {
                let e = edited.as_ref().unwrap();
                eprintln!("word    {}\nproduct {}", word["review"], review_struct(&e.output));
                let doc = Package::open(&e.output).unwrap().part("word/document.xml").unwrap().to_vec();
                eprintln!("{}", String::from_utf8_lossy(&doc));
            }
            "image" => {
                let scene = product.layout(&artifact, assets).unwrap();
                for (i, (m, page, y)) in marker_positions(document, &scene).into_iter().enumerate() {
                    eprintln!("{m} word p{} y{} | product p{page} y{y:.2}", word["page"][i], word["y"][i]);
                }
            }
            _ => {
                let scene = product.layout(&artifact, assets).unwrap();
                for (i, page) in scene.pages.iter().enumerate() {
                    let text: Vec<char> = page_text(page).chars().collect();
                    let tail: String = text[text.len().saturating_sub(200)..].iter().collect();
                    eprintln!("page {}: {} ... {tail}", i + 1, text.iter().take(200).collect::<String>());
                }
                for (m, page, y) in marker_positions(document, &scene) {
                    eprintln!("pos {m} p{page} y{y:.2}");
                }
                if let Some(props) = word.get("props") {
                    let mine = style_props(document);
                    for (m, v) in props.as_object().unwrap() {
                        eprintln!("{m} word {v} product {}", mine.get(m).map_or("none".into(), Value::to_string));
                    }
                }
            }
        }
    }
    eprintln!("{found:?}");
}
