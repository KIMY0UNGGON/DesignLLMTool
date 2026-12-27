//! Replay docs/office/ppt-axes.jsonl: crossed conditions whose every expected value PowerPoint measured
//! (tests/ppt-oracle/ppt_axes.py). No expected PowerPoint value is written by hand here.
//!
//! The truth file holds two blank base decks PowerPoint saved, each distinct input deck as the parts that differ from its
//! base, and per case PowerPoint's readings and the parts of its saved result that differ from the input. The replay
//! rebuilds those exact bytes, opens the input in the slides engine, applies the same edit, and compares the product's
//! saved XML and layout with PowerPoint's.
//!
//! Families: `text` (line breaks and text block height against TextRange2.Lines and BoundTop/BoundHeight, autofit, shape
//! size and run fonts after a text edit, and a stored shrink result read on open), `layout` (placeholders after a layout
//! change), `table` (cell text, merge, split, row and column edits), `group` (children of rotated and mirrored groups),
//! `zorder`, `deck` (duplicate slide, PDF pages and text) and `chart` (PowerPoint reads the product's edited chart).
//!
//! Invariants on every case: `repeat` (the product's saved file reopens to the same texts and bounds), `untouched` (shapes
//! the edit does not target keep their text and bounds) and `reopen` (PowerPoint opens the product's saved file and reads
//! the same slides, texts, notes, tables and chart values: docs/office/ppt-axes.reopen.jsonl, measured by
//! `ppt_axes.py reopen` from the files `DLT_PPT_DUMP=<dir>` writes). A reopen record whose file hash no longer matches the
//! product's output is unverified; the strict test lists it, the default test only counts it.
//!
//! The default test is a ratchet over the exact set of known differences in `ppt_axes_known.txt`: a new difference fails,
//! and so does a listed difference that no longer occurs. `DLT_WRITE_KNOWN=1` rewrites the list after review.
//!
//! The product lays text out with the bundled fonts only (`Renderer::bundled_only`), so the result does not depend on the
//! installed fonts; the oracle checks that PowerPoint draws the same Pretendard Bold.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

use designllm_contracts::{
    sha256, Artifact, ArtifactKind, AssetRef, AssetStore, DltResult, EngineAdapter, EngineContext, ExportRequest, Node,
    OfficeEdit, OfficeObjectBody, OpenInput, Operation,
};
use designllm_package::Package;
use designllm_pptx::text::RichText;
use roxmltree::{Document, Node as XNode};
use serde_json::{json, Value};
use unicode_segmentation::UnicodeSegmentation;

use crate::{page_map, shape_map, state_of, SlidesEngine};

const CASES: &str = include_str!("../../../docs/office/ppt-axes.jsonl");
const REOPEN: &str = include_str!("../../../docs/office/ppt-axes.reopen.jsonl");
const KNOWN: &str = include_str!("ppt_axes_known.txt");
const FIXTURE: &[u8] = include_bytes!("../../../fixtures/office/native-data.pptx");
pub(crate) const NS_P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
pub(crate) const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub(crate) const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// One point in EMU: the tolerance of every position and size comparison.
pub(crate) const PT: i64 = 12_700;

#[derive(Default)]
pub(crate) struct Assets(Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        Ok(self.0.lock().unwrap()[&asset.sha256].clone())
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        unreachable!()
    }
}

pub(crate) struct Env {
    pub(crate) assets: Assets,
    pub(crate) renderer: designllm_render::Renderer,
}

impl Env {
    pub(crate) fn new() -> Self {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        Env { assets: Assets::default(), renderer: designllm_render::Renderer::bundled_only(&fonts).unwrap() }
    }
    pub(crate) fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }
    pub(crate) fn open(&self, bytes: &[u8]) -> Result<Artifact, String> {
        let asset = self.assets.put(bytes, designllm_pptx::ns::PPTX_MIME).unwrap();
        SlidesEngine.open(&OpenInput { kind: ArtifactKind::Slides, title: "ppt axes".into(), asset }, &self.ctx()).map_err(|e| e.message)
    }
    pub(crate) fn change(&self, artifact: &Artifact, ops: Vec<Operation>) -> Result<Artifact, String> {
        SlidesEngine.prepare_change(artifact, &ops, &self.ctx()).map(|c| c.artifact).map_err(|e| e.message)
    }
    pub(crate) fn save(&self, artifact: &Artifact) -> Result<Vec<u8>, String> {
        SlidesEngine.encode_native(artifact, &self.ctx()).map(|e| e.bytes).map_err(|e| e.message)
    }
}

// ---------------------------------------------------------------- truth file

pub(crate) fn b64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// `base` with the delta's parts written over it and its removed parts taken out.
pub(crate) fn overlay(base: &[u8], delta: &Value) -> Vec<u8> {
    let mut pkg = Package::open(base).unwrap();
    let parts = Package::open(&b64(delta["parts"].as_str().unwrap())).unwrap();
    for name in parts.names() {
        pkg.set_part(&name, parts.part(&name).unwrap().to_vec()).unwrap();
    }
    for name in delta["removed"].as_array().unwrap() {
        pkg.remove_part(name.as_str().unwrap()).unwrap();
    }
    pkg.encode().unwrap()
}

struct Truth {
    bases: BTreeMap<String, (Vec<u8>, Value)>,
    inputs: BTreeMap<String, Vec<u8>>,
    cases: Vec<Value>,
}

fn truth() -> Truth {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let mut truth = Truth { bases: BTreeMap::new(), inputs: BTreeMap::new(), cases: Vec::new() };
    for line in lines {
        if let Some(name) = line.get("base").and_then(Value::as_str).filter(|_| line.get("pptx").is_some()) {
            truth.bases.insert(name.to_owned(), (b64(line["pptx"].as_str().unwrap()), line["layouts"].clone()));
        } else if let Some(key) = line.get("input").and_then(Value::as_str).filter(|_| line.get("parts").is_some()) {
            let base = &truth.bases[line["base"].as_str().unwrap()].0;
            truth.inputs.insert(key.to_owned(), overlay(base, &line));
        } else {
            truth.cases.push(line);
        }
    }
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, truth.cases.len());
    truth
}

fn input_of(truth: &Truth, case: &Value) -> Vec<u8> {
    match case["input"].as_str() {
        Some(key) => truth.inputs[key].clone(),
        None => FIXTURE.to_vec(),
    }
}

// ---------------------------------------------------------------- saved XML

pub(crate) fn slide_parts(bytes: &[u8]) -> Vec<String> {
    let pkg = Package::open(bytes).unwrap();
    let pres = String::from_utf8(pkg.part("ppt/presentation.xml").unwrap().to_vec()).unwrap();
    let rels = String::from_utf8(pkg.part("ppt/_rels/presentation.xml.rels").unwrap().to_vec()).unwrap();
    let (pres, rels) = (Document::parse(&pres).unwrap(), Document::parse(&rels).unwrap());
    let targets: BTreeMap<&str, &str> = rels
        .root_element()
        .children()
        .filter(|n| n.is_element())
        .map(|n| (n.attribute("Id").unwrap(), n.attribute("Target").unwrap()))
        .collect();
    pres.descendants()
        .filter(|n| n.has_tag_name((NS_P, "sldId")))
        .map(|n| {
            let target = targets[n.attribute((NS_R, "id")).unwrap()].trim_start_matches('/');
            if target.starts_with("ppt/") { target.to_owned() } else { format!("ppt/{target}") }
        })
        .collect()
}

pub(crate) fn part_text(bytes: &[u8], name: &str) -> String {
    String::from_utf8(Package::open(bytes).unwrap().part(name).unwrap().to_vec()).unwrap()
}

pub(crate) fn slide_xml(bytes: &[u8], index: usize) -> String {
    part_text(bytes, &slide_parts(bytes)[index])
}

pub(crate) fn child<'a, 'b>(n: XNode<'a, 'b>, ns: &str, name: &str) -> Option<XNode<'a, 'b>> {
    n.children().find(|c| c.has_tag_name((ns, name)))
}

pub(crate) fn para_texts(body: XNode) -> Vec<String> {
    body.children()
        .filter(|p| p.has_tag_name((NS_A, "p")))
        .map(|p| {
            p.descendants()
                .filter(|n| n.has_tag_name((NS_A, "t")) || n.has_tag_name((NS_A, "br")))
                .map(|n| if n.has_tag_name((NS_A, "br")) { "\u{b}".to_owned() } else { n.text().unwrap_or("").to_owned() })
                .collect()
        })
        .collect()
}

/// One top-level shape of a slide's tree as the saved XML states it.
#[derive(Clone, Debug, Default)]
struct XShape {
    name: String,
    id: u32,
    ph: Option<String>,
    xfrm: Option<[i64; 4]>,
    text: Option<String>,
    autofit: String,
    runs: BTreeSet<String>,
    table: Option<Value>,
}

pub(crate) fn xfrm_of(x: XNode) -> Option<[i64; 4]> {
    let off = child(x, NS_A, "off")?;
    let ext = child(x, NS_A, "ext")?;
    let n = |e: XNode, a: &str| e.attribute(a).and_then(|v| v.parse().ok()).unwrap_or(0);
    Some([n(off, "x"), n(off, "y"), n(ext, "cx"), n(ext, "cy")])
}

fn table_of(tbl: XNode) -> Value {
    let grid: Vec<i64> = child(tbl, NS_A, "tblGrid")
        .map(|g| g.children().filter(|c| c.is_element()).map(|c| c.attribute("w").and_then(|w| w.parse().ok()).unwrap_or(0)).collect())
        .unwrap_or_default();
    let mut heights = Vec::new();
    let mut cells = Vec::new();
    for tr in tbl.children().filter(|c| c.has_tag_name((NS_A, "tr"))) {
        heights.push(tr.attribute("h").and_then(|h| h.parse::<i64>().ok()).unwrap_or(0));
        let row: Vec<Value> = tr
            .children()
            .filter(|c| c.has_tag_name((NS_A, "tc")))
            .map(|tc| {
                let num = |a: &str| tc.attribute(a).and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
                let flag = |a: &str| matches!(tc.attribute(a), Some("1") | Some("true"));
                let text = child(tc, NS_A, "txBody").map(|b| para_texts(b).join("\n")).unwrap_or_default();
                json!({"span": [num("rowSpan"), num("gridSpan")], "merged": [flag("vMerge"), flag("hMerge")], "text": text})
            })
            .collect();
        cells.push(row);
    }
    json!({"grid": grid, "heights": heights, "cells": cells})
}

fn shapes_of(xml: &str) -> Vec<XShape> {
    let doc = Document::parse(xml).unwrap();
    let tree = doc.descendants().find(|n| n.has_tag_name((NS_P, "spTree"))).unwrap();
    let mut out = Vec::new();
    for node in tree.children().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        if tag == "nvGrpSpPr" || tag == "grpSpPr" || tag == "extLst" {
            continue;
        }
        let mut shape = XShape::default();
        if let Some(c) = node.descendants().find(|n| n.has_tag_name((NS_P, "cNvPr"))) {
            shape.name = c.attribute("name").unwrap_or("").to_owned();
            shape.id = c.attribute("id").and_then(|v| v.parse().ok()).unwrap_or(0);
        }
        if let Some(ph) = node.children().next().and_then(|nv| nv.descendants().find(|n| n.has_tag_name((NS_P, "ph")))) {
            shape.ph = Some(format!("{}/{}", ph.attribute("type").unwrap_or("-"), ph.attribute("idx").unwrap_or("-")));
        }
        let xfrm = match tag {
            "sp" | "pic" | "cxnSp" => child(node, NS_P, "spPr").and_then(|s| child(s, NS_A, "xfrm")),
            "graphicFrame" => child(node, NS_P, "xfrm"),
            "grpSp" => child(node, NS_P, "grpSpPr").and_then(|s| child(s, NS_A, "xfrm")),
            _ => None,
        };
        shape.xfrm = xfrm.and_then(xfrm_of);
        if let Some(body) = child(node, NS_P, "txBody") {
            shape.text = Some(para_texts(body).join("\n"));
            if let Some(pr) = child(body, NS_A, "bodyPr") {
                shape.autofit = pr
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name().ends_with("utofit") || c.has_tag_name((NS_A, "spAutoFit")))
                    .map(|c| {
                        let mut attrs: Vec<String> = c.attributes().map(|a| format!("{}={}", a.name(), a.value())).collect();
                        attrs.sort();
                        std::iter::once(c.tag_name().name().to_owned()).chain(attrs).collect::<Vec<_>>().join(" ")
                    })
                    .collect::<Vec<_>>()
                    .join(",");
            }
            for rpr in body.descendants().filter(|n| n.has_tag_name((NS_A, "rPr"))) {
                let face = |name: &str| child(rpr, NS_A, name).and_then(|f| f.attribute("typeface")).unwrap_or("-").to_owned();
                shape.runs.insert(format!(
                    "b={} sz={} latin={} ea={}",
                    rpr.attribute("b").unwrap_or("-"),
                    rpr.attribute("sz").unwrap_or("-"),
                    face("latin"),
                    face("ea")
                ));
            }
        }
        if let Some(tbl) = node.descendants().find(|n| n.has_tag_name((NS_A, "tbl"))) {
            shape.table = Some(table_of(tbl));
        }
        out.push(shape);
    }
    out
}

fn named<'a>(shapes: &'a [XShape], name: &str) -> &'a XShape {
    shapes.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no shape {name}"))
}

fn slide_layout_target(bytes: &[u8], index: usize) -> String {
    let part = &slide_parts(bytes)[index];
    let (dir, file) = part.rsplit_once('/').unwrap();
    let rels = part_text(bytes, &format!("{dir}/_rels/{file}.rels"));
    let doc = Document::parse(&rels).unwrap();
    let target = doc
        .root_element()
        .children()
        .find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/slideLayout")))
        .and_then(|n| n.attribute("Target"))
        .unwrap_or("-");
    target.rsplit('/').next().unwrap().to_owned()
}

// ---------------------------------------------------------------- product model

/// The node of page `page` whose source shape has `p:cNvPr/@id` = `id`.
pub(crate) fn node_by_id(artifact: &Artifact, page: usize, id: u32) -> Option<&Node> {
    let state = state_of(artifact).unwrap();
    let wanted = state.pages[page].nodes.iter().find(|n| shape_map(&state.mappings, &n.id).is_ok_and(|m| m.cnvpr_id == id))?.id.clone();
    pages(artifact)[page].nodes.iter().find(|n| n.id == wanted)
}

pub(crate) fn pages(artifact: &Artifact) -> &[designllm_contracts::Page] {
    match &artifact.body {
        designllm_contracts::ArtifactBody::Slides(doc) => &doc.pages,
        _ => unreachable!(),
    }
}

type VisualLines = (Vec<(String, i64)>, Option<(i64, i64)>);

/// Visual lines of node `node_id` on page 0 with each line's top, and the text block's top and bottom in EMU, from the
/// product's layout.
pub(crate) fn product_lines(env: &Env, artifact: &Artifact, node_id: &str) -> VisualLines {
    let scene = SlidesEngine.layout(artifact, &env.ctx()).unwrap();
    let state = state_of(artifact).unwrap();
    let node = pages(artifact)[0].nodes.iter().find(|n| n.id == node_id).unwrap();
    let map = shape_map(&state.mappings, node_id).unwrap();
    let rich = RichText::from_parts(&node.text, &map.paragraphs).unwrap();
    let graphemes: Vec<Vec<String>> =
        rich.paragraphs.iter().map(|p| p.plain().graphemes(true).map(str::to_owned).collect()).collect();
    let mut lines = Vec::new();
    let mut block: Option<(i64, i64)> = None;
    for region in scene.pages[0].source_map.iter().filter(|r| r.node_id == node_id) {
        let Some(range) = &region.logical_range else { continue };
        let para: usize = range.paragraph_id.rsplit_once("#p").unwrap().1.parse().unwrap();
        let text: String = graphemes[para][range.start as usize..range.end as usize].concat();
        lines.push((text, region.bounds.y));
        let (top, bottom) = (region.bounds.y, region.bounds.y + region.bounds.height);
        block = Some(block.map_or((top, bottom), |(t, b)| (t.min(top), b.max(bottom))));
    }
    (lines, block)
}

pub(crate) fn clean(line: &str) -> String {
    line.trim_matches(|c: char| c.is_whitespace() || c == '\u{b}').to_owned()
}

pub(crate) fn emu(points: &Value) -> i64 {
    (points.as_f64().unwrap() * PT as f64).round() as i64
}

pub(crate) fn near(a: i64, b: i64) -> bool {
    (a - b).abs() <= PT
}

/// Texts of a page's nodes that hold text, in order, as the reopen and duplicate comparisons read them.
pub(crate) fn page_texts(page: &designllm_contracts::Page) -> Vec<String> {
    page.nodes.iter().map(|n| n.text.replace('\u{b}', "\n")).filter(|t| !t.trim().is_empty()).collect()
}

fn ppt_texts(slide: &Value) -> Vec<String> {
    slide["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s.get("table").is_none())
        .filter_map(|s| s.get("text").and_then(Value::as_str))
        .map(|t| t.replace('\u{b}', "\n"))
        .filter(|t| !t.trim().is_empty())
        .collect()
}

fn product_tables(env: &Env, artifact: &Artifact) -> BTreeMap<usize, Vec<Vec<String>>> {
    let mut out = BTreeMap::new();
    for object in SlidesEngine.office_objects(artifact, &env.ctx()).unwrap_or_default() {
        if let OfficeObjectBody::Table { rows, columns, cells, .. } = object.body {
            let mut grid = vec![vec![String::new(); columns as usize]; rows as usize];
            for cell in &cells {
                grid[cell.row as usize][cell.column as usize] = cell.text.replace('\r', "\n");
            }
            // PowerPoint reports a merged area's text in every cell of the area; the product's covered cells are
            // empty. The anchor's text is spread over its area so the two readings compare.
            for cell in cells.iter().filter(|c| c.row_span > 1 || c.column_span > 1) {
                for r in cell.row..(cell.row + cell.row_span).min(rows) {
                    for c in cell.column..(cell.column + cell.column_span).min(columns) {
                        grid[r as usize][c as usize] = cell.text.replace('\r', "\n");
                    }
                }
            }
            out.insert(object.page.unwrap(), grid);
        }
    }
    out
}

fn ppt_tables(slides: &Value) -> BTreeMap<usize, Vec<Vec<String>>> {
    let mut out = BTreeMap::new();
    for (i, slide) in slides.as_array().unwrap().iter().enumerate() {
        for shape in slide["shapes"].as_array().unwrap() {
            if let Some(table) = shape.get("table") {
                out.insert(i, serde_json::from_value(table.clone()).unwrap());
            }
        }
    }
    out
}

pub(crate) fn layout_name(artifact: &Artifact, page: usize) -> String {
    let state = state_of(artifact).unwrap();
    let part = state.page_layouts.get(&state.pages[page].id).cloned().unwrap_or_default();
    state.base_layouts.iter().find(|l| l.part == part).map(|l| l.name.clone()).unwrap_or(part)
}

// ---------------------------------------------------------------- one case

struct Run<'a> {
    env: &'a Env,
    id: String,
    found: BTreeMap<String, String>,
    /// The product's saved file of the case, for the reopen comparison.
    output: Option<Vec<u8>>,
    /// The product's PDF export of the case, for the PDF text comparison of the reopen pass.
    pdf: Option<Vec<u8>>,
    /// Comparisons made, including the one for whether the edit applies.
    compared: usize,
}

impl Run<'_> {
    fn note(&mut self, key: String, detail: String) {
        self.found.insert(key, detail);
    }
    fn differ(&mut self, what: &str, ppt: impl std::fmt::Debug, product: impl std::fmt::Debug) {
        let id = self.id.clone();
        self.note(format!("ppt {id} {what}"), format!("PowerPoint {ppt:?}, product {product:?}"));
    }
}

#[test]
fn an_inherited_shrink_and_new_anchor_share_one_body() {
    use designllm_contracts::{StylePatch, VerticalAlign};
    let env = Env::new();
    let truth = truth();
    let case = truth.cases.iter().find(|c| c["id"] == "text/shrink/placeholder/latin/32/none").unwrap();
    let input = input_of(&truth, case);
    let xml = slide_xml(&input, 0).replace(r#"<a:bodyPr wrap="square"><a:normAutofit/></a:bodyPr>"#, "<a:bodyPr/>");
    let id = named(&shapes_of(&xml), "T1").id;
    let mut pkg = Package::open(&input).unwrap();
    pkg.set_part("ppt/slides/slide1.xml", xml.into_bytes()).unwrap();
    let opened = env.open(&pkg.encode().unwrap()).unwrap();
    let node = node_by_id(&opened, 0, id).unwrap();
    let patch = StylePatch { vertical_align: Some(VerticalAlign::Bottom), ..Default::default() };
    let edited = env.change(&opened, vec![
        Operation::SetText { node_id: node.id.clone(), text: node.text.repeat(4) },
        Operation::SetStyle { node_ids: vec![node.id.clone()], patch },
    ]).unwrap();
    let saved = env.save(&edited).unwrap();
    let xml = slide_xml(&saved, 0);
    assert!(xml.contains(r#"<a:bodyPr anchor="b"><a:normAutofit fontScale="92500" lnSpcReduction="20000"/>"#));
    let report = SlidesEngine.verify_saved(&edited, &saved, &env.ctx()).unwrap();
    assert!(!report.diagnostics.iter().any(|d| d.blocking), "{:?}", report.diagnostics);
    if let Some(dir) = std::env::var_os("DLT_PPT_DUMP") {
        std::fs::write(Path::new(&dir).join("inherited.pptx"), saved).unwrap();
    }
}

#[test]
fn clearing_uses_the_paragraph_mark_or_the_last_run_when_absent() {
    let env = Env::new();
    let truth = truth();
    let case = truth.cases.iter().find(|c| c["id"] == "text/edit/textbox/shape/latin/32/long").unwrap();
    let bytes = overlay(&input_of(&truth, case), &case["output"]);
    let source = slide_xml(&bytes, 0);
    let doc = Document::parse(&source).unwrap();
    let mark = doc.descendants().find(|n| n.has_tag_name((NS_A, "endParaRPr"))).unwrap().range();
    for (replacement, points, height) in [("", 32, 584775), (r#"<a:endParaRPr sz="1800"/>"#, 18, 369332)] {
        let mut xml = source.clone();
        xml.replace_range(mark.clone(), replacement);
        let mut pkg = Package::open(&bytes).unwrap();
        pkg.set_part("ppt/slides/slide1.xml", xml.into_bytes()).unwrap();
        let opened = env.open(&pkg.encode().unwrap()).unwrap();
        let id = named(&shapes_of(&source), "T1").id;
        let node_id = node_by_id(&opened, 0, id).unwrap().id.clone();
        let edited = env.change(&opened, vec![Operation::SetText { node_id, text: String::new() }]).unwrap();
        let saved = env.save(&edited).unwrap();
        let reopened = env.open(&saved).unwrap();
        let node = node_by_id(&reopened, 0, id).unwrap();
        assert_eq!((node.style.font_size, node.bounds.height), (points * PT, height));
        let report = SlidesEngine.verify_saved(&edited, &saved, &env.ctx()).unwrap();
        assert!(!report.diagnostics.iter().any(|d| d.blocking), "{:?}", report.diagnostics);
        if let Some(dir) = std::env::var_os("DLT_PPT_DUMP") {
            std::fs::write(Path::new(&dir).join(format!("mark-{points}.pptx")), saved).unwrap();
        }
    }
}

#[test]
fn edited_autofit_matches_powerpoint_and_survives_save() {
    let env = Env::new();
    let truth = truth();
    let check = |key: &str, repeats: usize, expected: &str, height: Option<i64>| {
        let case = truth.cases.iter().find(|case| case["id"] == key).unwrap();
        let mut input = input_of(&truth, case);
        if height.is_some() {
            input = overlay(&input, &case["output"]); // Start with the tall box from PowerPoint.
        }
        let id = named(&shapes_of(&slide_xml(&input, 0)), "T1").id;
        let opened = env.open(&input).unwrap();
        let node = node_by_id(&opened, 0, id).unwrap();
        let text = if repeats == 0 && height.is_none() { "Short".into() } else { node.text.repeat(repeats) };
        let edited = env.change(&opened, vec![Operation::SetText { node_id: node.id.clone(), text }]).unwrap();
        let saved = env.save(&edited).unwrap();
        let shapes = shapes_of(&slide_xml(&saved, 0));
        let actual = named(&shapes, "T1");
        assert_eq!(actual.autofit, expected, "{key} × {repeats}");
        let reopened = env.open(&saved).unwrap();
        let back = node_by_id(&reopened, 0, id).unwrap();
        assert_eq!(back.bounds.height, height.unwrap_or(node.bounds.height), "{key}");
        assert_eq!(back.style.font_size, node.style.font_size);
        let report = SlidesEngine.verify_saved(&edited, &saved, &env.ctx()).unwrap();
        assert!(!report.diagnostics.iter().any(|d| d.blocking), "{key}: {:?}", report.diagnostics);
        if let Some(dir) = std::env::var_os("DLT_PPT_DUMP") {
            let dir = Path::new(&dir).join("autofit");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{}-{repeats}.pptx", key.replace('/', "-"))), saved).unwrap();
        }
    };
    for (kind, size, height) in [("textbox", 18, 369332), ("textbox", 32, 584775), ("placeholder", 18, 341632), ("placeholder", 32, 535531)] {
        check(&format!("text/edit/{kind}/shape/latin/{size}/long"), 0, "spAutoFit", Some(height));
    }
    check("text/shrink/textbox/latin/18/85000-10000", 0, "normAutofit", None);
    check("text/shrink/textbox/latin/18/none", 1, "normAutofit lnSpcReduction=10000", None);
    for (key, repeats, scale) in [
        ("textbox/latin/18", 2, 70000), ("textbox/latin/18", 4, 47500), ("textbox/korean/18", 2, 85000),
        ("textbox/latin/32", 8, 25000), ("textbox/korean/32", 1, 62500), ("placeholder/latin/32", 4, 92500),
    ] {
        check(&format!("text/shrink/{key}/none"), repeats, &format!("normAutofit fontScale={scale} lnSpcReduction=20000"), None);
    }
}

fn text_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let id_t1 = named(&shapes_of(&slide_xml(&input, 0)), "T1").id;
    let opened = env.open(&input).unwrap();
    let node_id = node_by_id(&opened, 0, id_t1).expect("T1 is a node").id.clone();
    let ppt = &case["ppt"];
    let compare_layout = |run: &mut Run, stage: &str, artifact: &Artifact| {
        let (lines, block) = product_lines(env, artifact, &node_id);
        let want: Vec<String> = ppt["lines"].as_array().unwrap().iter().map(|l| clean(l.as_str().unwrap())).collect();
        let got: Vec<String> = lines.iter().map(|(l, _)| clean(l)).collect();
        run.compared += 1;
        if want != got {
            run.differ(&format!("{stage} lines"), &want, &got);
        } else {
            // Where each line is drawn: PowerPoint's line BoundTop against the product's line box top. PowerPoint's
            // BoundTop of a paragraph's first line includes the paragraph's space before, the product's line box does
            // not, so only the first line of the text and lines that continue a paragraph are compared; the space
            // between paragraphs shows in the block height.
            let raw: Vec<&str> = ppt["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
            let keep = |i: usize| i == 0 || !raw[i - 1].ends_with('\r');
            let tops: Vec<i64> = ppt["line_tops"].as_array().unwrap().iter().map(emu).enumerate().filter(|(i, _)| keep(*i)).map(|(_, t)| t).collect();
            let mine: Vec<i64> = lines.iter().map(|(_, t)| *t).enumerate().filter(|(i, _)| keep(*i)).map(|(_, t)| t).collect();
            run.compared += 1;
            if tops.iter().zip(&mine).any(|(a, b)| !near(*a, *b)) {
                run.differ(&format!("{stage} line tops"), &tops, &mine);
            }
        }
        let bound = ppt["bound"].as_array().unwrap();
        let (top, height) = (emu(&bound[1]), emu(&bound[3]));
        match block {
            Some((t, b)) => {
                run.compared += 1;
                if !near(top, t) {
                    run.differ(&format!("{stage} top"), top, t);
                }
                run.compared += 1;
                if !near(height, b - t) {
                    run.differ(&format!("{stage} height"), height, b - t);
                }
            }
            None => run.differ(&format!("{stage} height"), height, "no text laid out"),
        }
    };
    let edit = case["edit"].as_array().unwrap();
    if edit.is_empty() {
        compare_layout(run, "open", &opened);
        run.output = env.save(&opened).ok();
        return;
    }
    let text = edit[0]["text"].as_str().unwrap();
    let edited = match env.change(&opened, vec![Operation::SetText { node_id: node_id.clone(), text: text.into() }]) {
        Ok(a) => a,
        Err(message) => return run.differ("refused", "applied", message),
    };
    compare_layout(run, "edit", &edited);
    let saved = match env.save(&edited) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    let ppt_output = overlay(&input, &case["output"]);
    let (want, got) = (shapes_of(&slide_xml(&ppt_output, 0)), shapes_of(&slide_xml(&saved, 0)));
    let (want, got) = (named(&want, "T1"), named(&got, "T1"));
    run.compared += 1;
    if want.autofit != got.autofit {
        run.differ("autofit", &want.autofit, &got.autofit);
    }
    run.compared += 1;
    if want.xfrm != got.xfrm {
        run.differ("xfrm", want.xfrm, got.xfrm);
    }
    run.compared += 1;
    if want.runs != got.runs {
        run.differ("runs", &want.runs, &got.runs);
    }
    run.compared += 1;
    if want.text != got.text {
        run.differ("text", &want.text, &got.text);
    }
    // The product opens PowerPoint's saved result: the same lines PowerPoint measured before saving.
    match env.open(&ppt_output) {
        Ok(theirs) => compare_layout(run, "open", &theirs),
        Err(message) => run.differ("open", "opened", message),
    }
    run.output = Some(saved);
}

fn layout_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let opened = env.open(&input).unwrap();
    let to = case["edit"][0]["layout"].as_u64().unwrap() as usize;
    let layouts = &truth.bases[case["base"].as_str().unwrap()].1;
    let name = layouts[to - 1]["name"].as_str().unwrap();
    let state = state_of(&opened).unwrap();
    let part = state.base_layouts.iter().find(|l| l.name == name).map(|l| l.part.clone()).expect("the product lists the layout");
    let op = Operation::SetPageLayout { page_id: state.pages[0].id.clone(), layout: part };
    let edited = match env.change(&opened, vec![op]) {
        Ok(a) => a,
        Err(message) => return run.differ("refused", "applied", message),
    };
    let saved = match env.save(&edited) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    let ppt_output = overlay(&input, &case["output"]);
    run.compared += 1;
    if slide_layout_target(&ppt_output, 0) != slide_layout_target(&saved, 0) {
        run.differ("layout part", slide_layout_target(&ppt_output, 0), slide_layout_target(&saved, 0));
    }
    let want = shapes_of(&slide_xml(&ppt_output, 0));
    let got = shapes_of(&slide_xml(&saved, 0));
    let key = |s: &XShape| s.ph.clone().unwrap_or_else(|| format!("shape {}", s.name));
    let want_ph: BTreeMap<String, &XShape> = want.iter().map(|s| (key(s), s)).collect();
    let got_ph: BTreeMap<String, &XShape> = got.iter().map(|s| (key(s), s)).collect();
    let order = |list: &[XShape]| list.iter().map(key).collect::<Vec<_>>();
    run.compared += 1;
    if order(&want) != order(&got) {
        run.differ("placeholders", order(&want), order(&got));
    }
    // PowerPoint's resolved boxes, by shape name, from COM after the change.
    let boxes: BTreeMap<String, [i64; 4]> = case["ppt"]["after"][0]["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let b = s["box"].as_array().unwrap();
            (s["name"].as_str().unwrap().to_owned(), [emu(&b[0]), emu(&b[1]), emu(&b[2]), emu(&b[3])])
        })
        .collect();
    let reopened = env.open(&saved).ok();
    for (k, w) in &want_ph {
        let Some(g) = got_ph.get(k) else { continue };
        run.compared += 1;
        if w.text.as_deref().unwrap_or("") != g.text.as_deref().unwrap_or("") {
            run.differ(&format!("text {k}"), &w.text, &g.text);
        }
        if let (Some(b), Some(reopened)) = (boxes.get(&w.name), &reopened) {
            match node_by_id(reopened, 0, g.id) {
                Some(node) => {
                    let r = node.bounds;
                    let got_box = [r.x, r.y, r.width, r.height];
                    run.compared += 1;
                    if b.iter().zip(&got_box).any(|(a, c)| !near(*a, *c)) {
                        run.differ(&format!("box {k}"), b, got_box);
                    }
                }
                None => run.differ(&format!("box {k}"), b, "no node"),
            }
        }
    }
    run.output = Some(saved);
}

fn table_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let mut artifact = env.open(&input).unwrap();
    let frame = named(&shapes_of(&slide_xml(&input, 0)), "Table").id;
    let object_id = format!("{}:{frame}", pages(&artifact)[0].id);
    let ppt_refused = case["ppt"].get("refused").and_then(Value::as_str);
    let n = |s: &Value, k: &str| s[k].as_u64().unwrap() as u32;
    for step in case["edit"].as_array().unwrap() {
        let edit = match step["op"].as_str().unwrap() {
            "table_text" => OfficeEdit::TableText { row: n(step, "row"), column: n(step, "col"), text: step["text"].as_str().unwrap().into() },
            "merge" => OfficeEdit::Merge { row: n(step, "row"), column: n(step, "col"), row_span: n(step, "rows"), column_span: n(step, "cols") },
            "split" => OfficeEdit::Split { row: n(step, "row"), column: n(step, "col"), into: None },
            "insert_row" => OfficeEdit::InsertRows { row: n(step, "index"), count: 1, above: false },
            "delete_row" => OfficeEdit::DeleteRows { row: n(step, "index"), count: 1 },
            "insert_col" => OfficeEdit::InsertColumns { column: n(step, "index"), count: 1 },
            "delete_col" => OfficeEdit::DeleteColumns { column: n(step, "index"), count: 1 },
            other => panic!("unknown table op {other}"),
        };
        match env.change(&artifact, vec![Operation::EditOfficeObject { object_id: object_id.clone(), edit }]) {
            Ok(next) => artifact = next,
            Err(message) => {
                run.compared += 1;
                if ppt_refused.is_none() {
                    run.differ("refused", "applied", message);
                }
                return;
            }
        }
    }
    if let Some(message) = ppt_refused {
        run.differ("refused", message, "applied");
    }
    let saved = match env.save(&artifact) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    let ppt_output = overlay(&input, &case["output"]);
    let want = named(&shapes_of(&slide_xml(&ppt_output, 0)), "Table").clone();
    let got = named(&shapes_of(&slide_xml(&saved, 0)), "Table").clone();
    run.compared += 1;
    if want.xfrm != got.xfrm {
        run.differ("frame", want.xfrm, got.xfrm);
    }
    let (w, g) = (want.table.unwrap(), got.table.unwrap());
    run.compared += 1;
    if w["grid"] != g["grid"] {
        run.differ("grid", &w["grid"], &g["grid"]);
    }
    run.compared += 1;
    if w["heights"] != g["heights"] {
        run.differ("row heights", &w["heights"], &g["heights"]);
    }
    let (wc, gc) = (w["cells"].as_array().unwrap(), g["cells"].as_array().unwrap());
    run.compared += 1;
    if wc.len() != gc.len() || wc.iter().zip(gc).any(|(a, b)| a.as_array().unwrap().len() != b.as_array().unwrap().len()) {
        run.differ("shape", wc.iter().map(|r| r.as_array().unwrap().len()).collect::<Vec<_>>(), gc.iter().map(|r| r.as_array().unwrap().len()).collect::<Vec<_>>());
    } else {
        for (r, (a, b)) in wc.iter().zip(gc).enumerate() {
            for (c, (x, y)) in a.as_array().unwrap().iter().zip(b.as_array().unwrap()).enumerate() {
                run.compared += 1;
                if x != y {
                    run.differ(&format!("cell {r},{c}"), x, y);
                }
            }
        }
    }
    run.output = Some(saved);
}

fn group_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let artifact = env.open(&input).unwrap();
    let state = state_of(&artifact).unwrap();
    let display = page_map(&state.mappings, &state.pages[0].id).unwrap().display;
    let group = case["ppt"]["before"][0]["shapes"].as_array().unwrap().iter().find(|s| s.get("leaves").is_some()).unwrap().clone();
    for leaf in group["leaves"].as_array().unwrap() {
        let text = leaf["text"].as_str().unwrap();
        run.compared += 1;
        let Some(item) = display.iter().find(|d| d.node.text == text) else {
            run.differ(&format!("leaf {text}"), "drawn", "missing");
            continue;
        };
        let b = leaf["box"].as_array().unwrap();
        let want = [emu(&b[0]), emu(&b[1]), emu(&b[2]), emu(&b[3])];
        let r = item.node.bounds;
        let got = [r.x, r.y, r.width, r.height];
        run.compared += 1;
        if want.iter().zip(&got).any(|(a, c)| !near(*a, *c)) {
            run.differ(&format!("leaf {text} box"), want, got);
        }
        let rotation = leaf["rotation"].as_f64().unwrap().rem_euclid(360.0);
        let product = f64::from(item.node.ext.rotation_millidegrees.unwrap_or(0)) / 1000.0;
        run.compared += 1;
        if (rotation - product.rem_euclid(360.0)).abs() > 0.5 {
            run.differ(&format!("leaf {text} rotation"), rotation, product);
        }
        let flips = (leaf["flip_h"].as_bool().unwrap(), leaf["flip_v"].as_bool().unwrap());
        run.compared += 1;
        if flips != (item.node.ext.flip_h, item.node.ext.flip_v) {
            run.differ(&format!("leaf {text} flip"), flips, (item.node.ext.flip_h, item.node.ext.flip_v));
        }
    }
    run.output = env.save(&artifact).ok();
}

fn zorder_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let artifact = env.open(&input).unwrap();
    let step = &case["edit"][0];
    let id = named(&shapes_of(&slide_xml(&input, 0)), step["shape"].as_str().unwrap()).id;
    let node_id = node_by_id(&artifact, 0, id).unwrap().id.clone();
    let op = Operation::SetZOrder { node_id, index: step["index"].as_u64().unwrap() as u32 };
    let edited = match env.change(&artifact, vec![op]) {
        Ok(a) => a,
        Err(message) => return run.differ("refused", "applied", message),
    };
    let saved = match env.save(&edited) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    let ppt_output = overlay(&input, &case["output"]);
    let names = |b: &[u8]| shapes_of(&slide_xml(b, 0)).into_iter().map(|s| s.name).collect::<Vec<_>>();
    run.compared += 1;
    if names(&ppt_output) != names(&saved) {
        run.differ("order", names(&ppt_output), names(&saved));
    }
    run.output = Some(saved);
}

fn deck_compare(run: &mut Run, slides: &Value, artifact: &Artifact) {
    let env = run.env;
    let list = slides.as_array().unwrap();
    let product = pages(artifact);
    run.compared += 1;
    if list.len() != product.len() {
        run.differ("slides", list.len(), product.len());
    }
    let tables = product_tables(env, artifact);
    let want_tables = ppt_tables(slides);
    for (i, (slide, page)) in list.iter().zip(product).enumerate() {
        run.compared += 1;
        if slide["layout"].as_str().unwrap() != layout_name(artifact, i) {
            run.differ(&format!("slide {i} layout"), &slide["layout"], layout_name(artifact, i));
        }
        run.compared += 1;
        if ppt_texts(slide) != page_texts(page) {
            run.differ(&format!("slide {i} texts"), ppt_texts(slide), page_texts(page));
        }
        run.compared += 1;
        if slide["notes"].as_str().unwrap().trim() != page.notes.trim() {
            run.differ(&format!("slide {i} notes"), &slide["notes"], &page.notes);
        }
        run.compared += 1;
        if want_tables.get(&i) != tables.get(&i) {
            run.differ(&format!("slide {i} table"), want_tables.get(&i), tables.get(&i));
        }
    }
}

fn deck_case(run: &mut Run, truth: &Truth, case: &Value) {
    let env = run.env;
    let input = input_of(truth, case);
    let artifact = env.open(&input).unwrap();
    let ppt = &case["ppt"];
    if case["axes"]["edit"] == "pdf" {
        deck_compare(run, &ppt["before"], &artifact);
        let request: ExportRequest = serde_json::from_value(json!({
            "artifact_id": "a", "expected_revision": 0, "format": "pdf", "required_editability": "none"
        }))
        .unwrap();
        match SlidesEngine.export(&artifact, &request, &env.ctx()) {
            Ok(pdf) => {
                let pages_in_pdf = pdf_page_count(&pdf.bytes);
                let want = ppt["pdf"].as_array().unwrap();
                run.compared += 1;
                if pages_in_pdf != want.len() {
                    run.differ("pdf pages", want.len(), pages_in_pdf);
                }
                // The page texts are compared in the reopen pass, which extracts them from this PDF with PyMuPDF.
                run.pdf = Some(pdf.bytes);
            }
            Err(e) => run.differ("pdf", "exported", e.message),
        }
        run.output = env.save(&artifact).ok();
        return;
    }
    let k = case["edit"][0]["slide"].as_u64().unwrap() as usize;
    let op = Operation::DuplicatePage { page_id: pages(&artifact)[k - 1].id.clone(), index: k as u32 };
    let edited = match env.change(&artifact, vec![op]) {
        Ok(a) => a,
        Err(message) => return run.differ("refused", "applied", message),
    };
    let saved = match env.save(&edited) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    match env.open(&saved) {
        Ok(reopened) => deck_compare(run, &ppt["after"], &reopened),
        Err(message) => run.differ("reopen", "opened", message),
    }
    run.output = Some(saved);
}

pub(crate) fn pdf_page_count(bytes: &[u8]) -> usize {
    let needle = b"/Type /Page";
    let compact = b"/Type/Page";
    let mut count = 0;
    for n in [&needle[..], &compact[..]] {
        let mut i = 0;
        while let Some(at) = bytes[i..].windows(n.len()).position(|w| w == n) {
            let end = i + at + n.len();
            if bytes.get(end) != Some(&b's') {
                count += 1;
            }
            i = end;
        }
    }
    count
}

/// The chart series PowerPoint is expected to read from the product's file: its reading of the input with the edit applied.
fn chart_expected(case: &Value) -> Value {
    let mut series = chart_series(&case["ppt"]["input"]).unwrap();
    let step = &case["edit"][0];
    let s = step["series"].as_u64().unwrap() as usize;
    let value = step["value"].as_str().unwrap();
    match step["field"].as_str().unwrap() {
        "value" => {
            let values = series[s]["values"].as_array_mut().unwrap();
            let i = chart_index(step, values.len());
            values[i] = json!(value.parse::<f64>().unwrap());
        }
        "category" => {
            for one in series.as_array_mut().unwrap() {
                let cats = one["categories"].as_array_mut().unwrap();
                let i = chart_index(step, cats.len());
                cats[i] = json!(value);
            }
        }
        "name" => series[s]["name"] = json!(value),
        other => panic!("unknown chart field {other}"),
    }
    series
}

fn chart_index(step: &Value, len: usize) -> usize {
    let i = step["index"].as_i64().unwrap();
    if i < 0 { (len as i64 + i) as usize } else { i as usize }
}

fn chart_series(slides: &Value) -> Option<Value> {
    slides.as_array()?.iter().flat_map(|s| s["shapes"].as_array().unwrap()).find_map(|s| s.get("chart").cloned())
}

fn chart_case(run: &mut Run, _truth: &Truth, case: &Value) {
    let env = run.env;
    let artifact = env.open(FIXTURE).unwrap();
    let objects = SlidesEngine.office_objects(&artifact, &env.ctx()).unwrap();
    let chart = objects.iter().find(|o| matches!(o.body, OfficeObjectBody::Chart { .. })).expect("the fixture has a chart");
    let step = &case["edit"][0];
    let (series, field) = (step["series"].as_u64().unwrap() as u32, step["field"].as_str().unwrap());
    let OfficeObjectBody::Chart { fields } = &chart.body else { unreachable!() };
    let count = fields.iter().filter(|f| f.series == series && f.field == field).count();
    let index = chart_index(step, count) as u32;
    let value = step["value"].as_str().unwrap();
    let edit = OfficeEdit::ChartValue { series, field: field.into(), index, value: value.into() };
    let edited = match env.change(&artifact, vec![Operation::EditOfficeObject { object_id: chart.id.clone(), edit }]) {
        Ok(a) => a,
        Err(message) => return run.differ("refused", "applied", message),
    };
    let saved = match env.save(&edited) {
        Ok(b) => b,
        Err(message) => return run.differ("save", "saved", message),
    };
    // The product reads back what it wrote.
    let reopened = env.open(&saved).unwrap();
    let back = SlidesEngine.office_objects(&reopened, &env.ctx()).unwrap();
    let stored = back.iter().find_map(|o| match &o.body {
        OfficeObjectBody::Chart { fields } => fields.iter().find(|f| f.series == series && f.field == field && f.index == index).map(|f| f.value.clone()),
        _ => None,
    });
    run.compared += 1;
    if stored.as_deref() != Some(value) {
        let id = run.id.clone();
        run.note(format!("chart_cache {id}"), format!("edit {value}, reopened {stored:?}"));
    }
    run.output = Some(saved);
}

/// Shapes the edit does not target keep their text and bounds through save and reopen; the saved file reopens to the
/// same pages, texts and bounds as the edited model (`repeat`).
fn invariants(run: &mut Run, truth: &Truth, case: &Value) {
    let Some(output) = run.output.clone() else { return };
    let env = run.env;
    let id = run.id.clone();
    let reopened = match env.open(&output) {
        Ok(a) => a,
        Err(message) => return run.note(format!("repeat {id}"), format!("the saved file does not reopen: {message}")),
    };
    let input = input_of(truth, case);
    let original = env.open(&input).unwrap();
    let family = case["family"].as_str().unwrap();
    let target = case["edit"].get(0).and_then(|s| s.get("shape")).and_then(Value::as_str).map(str::to_owned);
    if matches!(family, "text" | "table" | "zorder" | "chart" | "group") {
        let before = shapes_of(&slide_xml(&input, 0));
        for shape in before.iter().filter(|s| Some(&s.name) != target.as_ref() && !(family == "text" && s.name == "T1")) {
            let (Some(a), Some(b)) = (node_by_id(&original, 0, shape.id), node_by_id(&reopened, 0, shape.id)) else { continue };
            run.compared += 1;
            if a.text != b.text || a.bounds != b.bounds {
                run.note(format!("untouched {id} {}", shape.name), format!("input {:?} {:?}, saved {:?} {:?}", a.text, a.bounds, b.text, b.bounds));
            }
        }
    }
    // `repeat`: the reopened file against the product's own saved model, page by page.
    run.compared += 1;
    let again = env.save(&reopened).ok();
    if again.as_deref() != Some(output.as_slice()) {
        let first: Vec<_> = pages(&reopened).iter().map(page_texts).collect();
        let second = again.and_then(|b| env.open(&b).ok()).map(|a| pages(&a).iter().map(page_texts).collect::<Vec<_>>());
        if Some(&first) != second.as_ref() {
            run.note(format!("repeat {id}"), format!("first {first:?}, again {second:?}"));
        }
    }
}

fn reopen_records() -> BTreeMap<String, Value> {
    let mut lines = REOPEN.lines().filter(|l| !l.trim().is_empty());
    lines.next();
    lines.map(|l| serde_json::from_str::<Value>(l).unwrap()).map(|v| (v["id"].as_str().unwrap().to_owned(), v)).collect()
}

/// PowerPoint's reading of the product's saved file against the product's own reopened model.
fn reopen_compare(run: &mut Run, case: &Value, record: Option<&Value>, stale: &mut BTreeMap<String, String>) {
    let Some(output) = run.output.clone() else { return };
    let id = run.id.clone();
    let digest = sha256(&output);
    let Some(record) = record.filter(|r| r["sha256"].as_str() == Some(digest.as_str())) else {
        stale.insert(format!("reopen {id} unverified"), "PowerPoint has not opened this output; run ppt_axes.py reopen".into());
        return;
    };
    run.compared += 1;
    if record["opened"] != json!(true) {
        return run.note(format!("reopen {id} failed"), record["error"].to_string());
    }
    let env = run.env;
    let reopened = env.open(&output).unwrap();
    let slides = &record["slides"];
    let list = slides.as_array().unwrap();
    let product = pages(&reopened);
    run.compared += 1;
    if list.len() != product.len() {
        run.note(format!("reopen {id} slides"), format!("PowerPoint {}, product {}", list.len(), product.len()));
    }
    let tables = product_tables(env, &reopened);
    let want_tables = ppt_tables(slides);
    for (i, (slide, page)) in list.iter().zip(product).enumerate() {
        // A group is opaque to the product (drawn, not a node), so group slides compare only the slide count.
        run.compared += 1;
        if case["family"] != "group" && ppt_texts(slide) != page_texts(page) {
            run.note(format!("reopen {id} slide {i} texts"), format!("PowerPoint {:?}, product {:?}", ppt_texts(slide), page_texts(page)));
        }
        run.compared += 1;
        if slide["notes"].as_str().unwrap().trim() != page.notes.trim() {
            run.note(format!("reopen {id} slide {i} notes"), format!("PowerPoint {:?}, product {:?}", slide["notes"], page.notes));
        }
        run.compared += 1;
        if want_tables.get(&i) != tables.get(&i) {
            run.note(format!("reopen {id} slide {i} table"), format!("PowerPoint {:?}, product {:?}", want_tables.get(&i), tables.get(&i)));
        }
    }
    // After a layout change, PowerPoint places each text where it places it after its own change.
    if case["family"] == "layout" {
        for shape in case["ppt"]["after"][0]["shapes"].as_array().unwrap() {
            let Some(text) = shape.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) else { continue };
            let found = list[0]["shapes"].as_array().unwrap().iter().find(|s| s.get("text").and_then(Value::as_str) == Some(text));
            let want: Vec<i64> = shape["box"].as_array().unwrap().iter().map(emu).collect();
            match found {
                Some(s) => {
                    let got: Vec<i64> = s["box"].as_array().unwrap().iter().map(emu).collect();
                    run.compared += 1;
                    if want.iter().zip(&got).any(|(a, b)| !near(*a, *b)) {
                        run.note(format!("reopen {id} box {text}"), format!("PowerPoint's own change {want:?}, product file {got:?}"));
                    }
                }
                None => run.note(format!("reopen {id} box {text}"), "the text is not on the slide".into()),
            }
        }
    }
    if let Some(pdf) = &run.pdf {
        match record.get("pdf_sha256").and_then(Value::as_str) {
            Some(hash) if hash == sha256(pdf) => {
                let squeeze = |v: &Value| v.as_str().unwrap().chars().filter(|c| !c.is_whitespace()).collect::<String>();
                let want = case["ppt"]["pdf"].as_array().unwrap();
                let got = record["pdf"].as_array().unwrap();
                for (i, (a, b)) in want.iter().zip(got).enumerate() {
                    run.compared += 1;
                    if squeeze(a) != squeeze(b) {
                        run.note(format!("ppt {id} pdf page {i} text"), format!("PowerPoint {:?}, product {:?}", squeeze(a), squeeze(b)));
                    }
                }
            }
            _ => {
                stale.insert(format!("reopen {id} pdf unverified"), "the product's PDF text has not been read; run ppt_axes.py reopen".into());
            }
        }
    }
    if case["family"] == "chart" {
        let want = chart_expected(case);
        let got = chart_series(slides);
        run.compared += 1;
        if Some(&want) != got.as_ref() {
            run.note(format!("reopen {id} chart"), format!("expected {want}, PowerPoint read {got:?}"));
        }
    }
}

struct Replay {
    found: BTreeMap<String, String>,
    stale: BTreeMap<String, String>,
    cases: usize,
    compared: usize,
}

fn replay() -> Replay {
    let truth = truth();
    let env = Env::new();
    let records = reopen_records();
    let dump = std::env::var_os("DLT_PPT_DUMP").map(std::path::PathBuf::from);
    let mut index = Vec::new();
    let mut out = Replay { found: BTreeMap::new(), stale: BTreeMap::new(), cases: 0, compared: 0 };
    for (n, case) in truth.cases.iter().enumerate() {
        let id = case["id"].as_str().unwrap().to_owned();
        // The first comparison: the edit applies, or both refuse it.
        let mut run = Run { env: &env, id: id.clone(), found: BTreeMap::new(), output: None, pdf: None, compared: 1 };
        match case["family"].as_str().unwrap() {
            "text" => text_case(&mut run, &truth, case),
            "layout" => layout_case(&mut run, &truth, case),
            "table" => table_case(&mut run, &truth, case),
            "group" => group_case(&mut run, &truth, case),
            "zorder" => zorder_case(&mut run, &truth, case),
            "deck" => deck_case(&mut run, &truth, case),
            "chart" => chart_case(&mut run, &truth, case),
            family => panic!("unknown family {family}"),
        }
        invariants(&mut run, &truth, case);
        reopen_compare(&mut run, case, records.get(&id), &mut out.stale);
        if let (Some(dir), Some(bytes)) = (&dump, &run.output) {
            std::fs::create_dir_all(dir).unwrap();
            let file = format!("{n:03}.pptx");
            std::fs::write(dir.join(&file), bytes).unwrap();
            let mut entry = json!({"id": id, "file": file, "sha256": sha256(bytes)});
            if let Some(pdf) = &run.pdf {
                let name = format!("{n:03}.pdf");
                std::fs::write(dir.join(&name), pdf).unwrap();
                entry["pdf"] = json!(name);
            }
            index.push(entry);
        }
        out.found.extend(run.found);
        out.cases += 1;
        out.compared += run.compared;
    }
    if let Some(dir) = &dump {
        std::fs::write(dir.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).unwrap();
    }
    out
}

pub(crate) fn ratchet(found: &BTreeMap<String, String>, known_text: &str, file: &str) {
    let known: BTreeSet<String> =
        known_text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        let head: String = known_text.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn ppt_axes_known_differences_only() {
    let replay = replay();
    eprintln!("ppt_axes: {} cases, {} comparisons", replay.cases, replay.compared);
    eprintln!("ppt_axes: {} reopen records unverified (strict test lists them)", replay.stale.len());
    ratchet(&replay.found, KNOWN, "ppt_axes_known.txt");
}

#[test]
#[ignore = "Strict PowerPoint equality and invariants over crossed conditions; open issues are listed in ppt_axes_known.txt"]
fn ppt_axes_strict() {
    let replay = replay();
    let mut all = replay.found;
    all.extend(replay.stale);
    assert!(all.is_empty(), "{}", all.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}
