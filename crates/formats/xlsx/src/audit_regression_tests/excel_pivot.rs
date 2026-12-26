//! Replay docs/office/excel-pivot.jsonl: pivot tables under crossed conditions, every expected value measured in Excel
//! (tests/excel-oracle/excel_pivot.py, method in docs/office/excel-test-method.md). No expected value is written here.
//!
//! A case is a workbook and neutral steps (create, spec, set, insert_rows, delete_rows, resize_table, format, refresh).
//! Family `create` builds the data here and runs every step in the product; family `excel` opens the workbook Excel saved
//! after its first `split` steps (a pivot Excel made) and runs the rest. The saved file is read the same way as the oracle
//! reads Excel's: every cell, the number format of numeric pivot cells, the red manual fills, and each pivot's name,
//! sheet, location, fields, value fields and cache source. Step outcomes (applied or refused) are compared too.
//!
//! Each case runs with an explicit refresh (`excel ...` keys) and, when it has a refresh step, relying on the product's
//! automatic refresh alone (`auto ...` keys, only where that differs from the explicit run). Invariants:
//! - `format`: XLSX and XLSM give the same observations;
//! - `untouched`: a value cell outside every pivot and every edit keeps its value;
//! - `repeat`: opening the saved file again and editing an unrelated cell keeps every observation.
//!
//! The default test is a ratchet over the exact set in `excel_pivot_known.txt`; `excel_pivot_strict` lists every difference.
use super::excel_axes::{empty, engine_open, position, ratchet, same_value, source};
use super::*;
use ::base64::Engine as _;

const CASES: &str = include_str!("../../../../../docs/office/excel-pivot.jsonl");
const KNOWN: &str = include_str!("excel_pivot_known.txt");
const PIVOT_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable";

#[derive(Clone, Copy, PartialEq)]
enum Refresh {
    Explicit,
    Auto,
}

/// What the product did with each step (None: not run in this mode) and the saved bytes at the end.
struct Run {
    outcomes: Vec<Option<Result<(), String>>>,
    labels: BTreeMap<String, String>,
    bytes: Vec<u8>,
}

fn names_of(artifact: &Artifact) -> Vec<String> {
    let ArtifactBody::Workbook(sheets) = &artifact.body else { panic!("not a workbook") };
    sheets.iter().map(|s| s.name.clone()).collect()
}

fn pivot_names(artifact: &Artifact) -> BTreeSet<String> {
    let ArtifactBody::Workbook(sheets) = &artifact.body else { panic!("not a workbook") };
    sheets.iter().flat_map(|s| s.pivot_tables.iter().map(|p| p.name.clone())).collect()
}

fn sheet_number(artifact: &Artifact, name: &str) -> usize {
    names_of(artifact).iter().position(|n| n == name).unwrap_or_else(|| panic!("no sheet {name}")) + 1
}

fn office(object: usize, edit: OfficeEdit) -> Operation {
    Operation::EditOfficeObject { object_id: object.to_string(), edit }
}

fn operation(artifact: &Artifact, step: &Value, labels: &BTreeMap<String, String>) -> Operation {
    let text = |key: &str| step[key].as_str().unwrap().to_owned();
    let number = |key: &str| step[key].as_u64().unwrap() as u32;
    match step["op"].as_str().unwrap() {
        "create" => {
            let src = &step["source"];
            assert!(src.get("table").is_none(), "a table source is only made by Excel in the base");
            let src_sheet = src["sheet"].as_str().unwrap();
            let dest = &step["dest"];
            let new_sheet = dest["new_sheet"] == json!(true);
            let object = if new_sheet { sheet_number(artifact, src_sheet) } else { sheet_number(artifact, dest["sheet"].as_str().unwrap()) };
            let name = step["name"].as_str().filter(|n| !n.is_empty()).map(str::to_owned);
            office(object, OfficeEdit::PivotCreate {
                source: WorkbookPivotSource { sheet: (sheet_number(artifact, src_sheet) - 1) as u32, range: src["range"].as_str().unwrap().into() },
                cell: dest["cell"].as_str().unwrap().into(),
                name,
                spec: serde_json::from_value(step["spec"].clone()).unwrap(),
                new_sheet,
            })
        }
        "spec" => office(1, OfficeEdit::PivotSetSpec { name: labels[step["label"].as_str().unwrap()].clone(), spec: serde_json::from_value(step["spec"].clone()).unwrap() }),
        "set" => {
            let object = sheet_number(artifact, step["sheet"].as_str().unwrap());
            match &step["value"] {
                Value::Null => office(object, OfficeEdit::ClearCells { range: text("cell"), what: ClearCellsWhat::Contents }),
                Value::Number(n) => Operation::SetText { node_id: format!("{object}!{}", text("cell")), text: n.to_string() },
                Value::String(s) => Operation::SetText { node_id: format!("{object}!{}", text("cell")), text: s.clone() },
                other => panic!("unsupported value {other}"),
            }
        }
        "insert_rows" | "delete_rows" => {
            let object = sheet_number(artifact, step["sheet"].as_str().unwrap());
            let (row, count) = (number("row") - 1, number("count"));
            office(object, if step["op"] == "insert_rows" { OfficeEdit::InsertRows { row, count, above: false } } else { OfficeEdit::DeleteRows { row, count } })
        }
        "resize_table" => office(1, OfficeEdit::ResizeTable { name: text("name"), range: text("range") }),
        "format" => Operation::SetStyle {
            node_ids: vec![format!("{}!{}", sheet_number(artifact, step["sheet"].as_str().unwrap()), text("cell"))],
            patch: StylePatch { fill: Some("#FF0000".into()), bold: Some(true), ..Default::default() },
        },
        "refresh" => office(1, OfficeEdit::PivotRefresh { name: None }),
        op => panic!("unknown step {op}"),
    }
}

fn base(case: &Value, kind: ArtifactKind) -> Vec<u8> {
    match case["excel"].get("base").and_then(Value::as_str) {
        Some(b64) => {
            let bytes = ::base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
            if kind == ArtifactKind::Xlsm { sheet::macro_enabled_blank(&bytes).unwrap() } else { bytes }
        }
        None => source(case, kind).0,
    }
}

fn run_steps(bytes: &[u8], kind: ArtifactKind, steps: &[Value], split: usize, mut labels: BTreeMap<String, String>, mode: Refresh) -> Run {
    let assets = Assets::default();
    let ctx = EngineContext { assets: &assets, renderer: &Renderer };
    let mut book = engine_open(bytes, kind, &assets);
    let mut outcomes = vec![None; split];
    for step in &steps[split..] {
        if mode == Refresh::Auto && step["op"] == "refresh" {
            outcomes.push(None);
            continue;
        }
        if step["op"] == "spec" && !labels.contains_key(step["label"].as_str().unwrap()) {
            outcomes.push(Some(Err("no such pivot".into())));
            continue;
        }
        let before = pivot_names(&book);
        let op = operation(&book, step, &labels);
        match WorkbookEngine.prepare_change(&book, &[op], &ctx) {
            Ok(changed) => {
                book = changed.artifact;
                if step["op"] == "create" {
                    let new: Vec<String> = pivot_names(&book).difference(&before).cloned().collect();
                    assert_eq!(new.len(), 1, "one new pivot");
                    labels.insert(step["label"].as_str().unwrap().to_owned(), new[0].clone());
                }
                outcomes.push(Some(Ok(())));
            }
            Err(e) => outcomes.push(Some(Err(e.message))),
        }
    }
    let bytes = WorkbookEngine.encode_native(&book, &ctx).unwrap().bytes;
    Run { outcomes, labels, bytes }
}

// ---------------------------------------------------------------- saved-file reading (mirrors read_saved in excel_pivot.py)

fn number_code(custom: &BTreeMap<i64, String>, id: i64) -> String {
    let builtin = match id {
        0 => Some("General"),
        1 => Some("0"),
        2 => Some("0.00"),
        3 => Some("#,##0"),
        4 => Some("#,##0.00"),
        9 => Some("0%"),
        10 => Some("0.00%"),
        11 => Some("0.00E+00"),
        _ => None,
    };
    custom.get(&id).cloned().or(builtin.map(str::to_owned)).unwrap_or_else(|| format!("builtin:{id}"))
}

fn elements<'a>(node: roxmltree::Node<'a, 'a>, name: &'a str) -> impl Iterator<Item = roxmltree::Node<'a, 'a>> + 'a {
    node.children().filter(move |n| n.tag_name().name() == name)
}

fn rels(pkg: &Package, part: &str) -> Vec<(String, String, String)> {
    let path = opc::rels_part_for(part);
    if !pkg.has_part(&path) {
        return Vec::new();
    }
    opc::parse_rels(pkg.part(&path).unwrap()).unwrap().into_iter().filter(|r| !r.external).map(|r| (r.id, r.rel_type, opc::resolve_target(part, &r.target).unwrap())).collect()
}

fn inside(reference: &str, addr: &str) -> bool {
    let (a, b) = reference.split_once(':').unwrap_or((reference, reference));
    let ((r1, c1), (r2, c2), (r, c)) = (position(a), position(b), position(addr));
    (r1..=r2).contains(&r) && (c1..=c2).contains(&c)
}

/// The observation of a saved workbook: cells, formats, manual, pivots, new_sheets (same shape as the oracle's).
fn observe_saved(bytes: &[u8], order: &[String], labels: &BTreeMap<String, String>) -> Value {
    let pkg = Package::open(bytes).unwrap();
    let strings: Vec<String> = pkg.part("xl/sharedStrings.xml").ok().map(|xml| {
        let doc = sheet::document(xml).unwrap();
        elements(doc.root_element(), "si").map(|si| si.descendants().filter(|n| n.tag_name().name() == "t").filter_map(|n| n.text()).collect()).collect()
    }).unwrap_or_default();
    let styles_xml = pkg.part("xl/styles.xml").unwrap().to_vec();
    let styles = sheet::document(&styles_xml).unwrap();
    let sroot = styles.root_element();
    let custom: BTreeMap<i64, String> = styles.descendants().filter(|n| n.tag_name().name() == "numFmt")
        .map(|n| (n.attribute("numFmtId").unwrap().parse().unwrap(), n.attribute("formatCode").unwrap().to_owned())).collect();
    let fills: Vec<Option<String>> = elements(sroot, "fills").flat_map(|f| elements(f, "fill")).map(|f| {
        f.descendants().find(|n| n.tag_name().name() == "fgColor").and_then(|n| n.attribute("rgb")).map(str::to_owned)
    }).collect();
    let bold: Vec<bool> = elements(sroot, "fonts").flat_map(|f| elements(f, "font")).map(|f| {
        elements(f, "b").next().is_some_and(|b| !matches!(b.attribute("val"), Some("0") | Some("false")))
    }).collect();
    let xfs: Vec<(i64, usize, usize)> = elements(sroot, "cellXfs").flat_map(|x| elements(x, "xf")).map(|x| {
        let attr = |k: &str| x.attribute(k).unwrap_or("0").parse::<i64>().unwrap();
        (attr("numFmtId"), attr("fillId") as usize, attr("fontId") as usize)
    }).collect();
    let red = |fill: usize| fills.get(fill).cloned().flatten().is_some_and(|rgb| rgb.len() >= 6 && rgb[rgb.len() - 6..].eq_ignore_ascii_case("FF0000"));

    let book_xml = pkg.part("xl/workbook.xml").unwrap().to_vec();
    let book = sheet::document(&book_xml).unwrap();
    let brels = rels(&pkg, "xl/workbook.xml");
    let target = |id: &str| brels.iter().find(|r| r.0 == id).unwrap().2.clone();
    let rid = |n: roxmltree::Node| n.attributes().find(|a| a.name() == "id" && a.namespace().is_some_and(|ns| ns.contains("relationships"))).unwrap().value().to_owned();
    let caches: BTreeMap<String, String> = elements(book.root_element(), "pivotCaches").flat_map(|p| elements(p, "pivotCache"))
        .map(|p| (p.attribute("cacheId").unwrap().to_owned(), target(&rid(p)))).collect();
    let sheets: Vec<(String, String)> = elements(book.root_element(), "sheets").flat_map(|s| elements(s, "sheet"))
        .map(|s| (s.attribute("name").unwrap().to_owned(), target(&rid(s)))).collect();
    let by_name: BTreeMap<&String, &String> = labels.iter().map(|(k, v)| (v, k)).collect();

    let mut pivots = serde_json::Map::new();
    let mut alias: BTreeMap<String, String> = BTreeMap::new();
    for (name, part) in &sheets {
        for (_, kind, table) in rels(&pkg, part) {
            if kind != PIVOT_REL {
                continue;
            }
            let xml = pkg.part(&table).unwrap().to_vec();
            let doc = sheet::document(&xml).unwrap();
            let root = doc.root_element();
            let pname = root.attribute("name").unwrap().to_owned();
            let label = by_name.get(&pname).map(|l| l.to_string()).unwrap_or_else(|| format!("?{pname}"));
            let loc = elements(root, "location").next().unwrap();
            let cache_xml = pkg.part(&caches[root.attribute("cacheId").unwrap()]).unwrap().to_vec();
            let cache = sheet::document(&cache_xml).unwrap();
            let fields: Vec<String> = cache.descendants().filter(|n| n.tag_name().name() == "cacheField").map(|n| n.attribute("name").unwrap().to_owned()).collect();
            let field_name = |x: &str| if x == "-2" { "Σ".to_owned() } else { fields[x.parse::<usize>().unwrap()].clone() };
            let axis = |tag: &str| -> Vec<String> { elements(root, tag).flat_map(|f| elements(f, "field")).map(|f| field_name(f.attribute("x").unwrap())).collect() };
            let data: Vec<Value> = elements(root, "dataFields").flat_map(|d| elements(d, "dataField")).map(|d| json!({
                "name": d.attribute("name"),
                "field": fields[d.attribute("fld").unwrap().parse::<usize>().unwrap()],
                "subtotal": d.attribute("subtotal").unwrap_or("sum"),
                "show": d.attribute("showDataAs").unwrap_or("normal"),
                "fmt": d.attribute("numFmtId").map(|id| number_code(&custom, id.parse().unwrap())),
            })).collect();
            let mut src = serde_json::Map::new();
            if let Some(ws) = cache.descendants().find(|n| n.tag_name().name() == "worksheetSource") {
                for key in ["sheet", "ref", "name"] {
                    if let Some(v) = ws.attribute(key) {
                        src.insert(key.into(), json!(v));
                    }
                }
            }
            let first: Vec<i64> = ["firstHeaderRow", "firstDataRow", "firstDataCol"].iter().map(|k| loc.attribute(*k).unwrap_or("0").parse().unwrap()).collect();
            pivots.insert(label.clone(), json!({
                "name": pname, "sheet": name, "ref": loc.attribute("ref").unwrap(), "first": first,
                "rows": axis("rowFields"), "cols": axis("colFields"), "data": data, "source": src,
            }));
            if !order.contains(name) {
                alias.insert(name.clone(), format!("@{label}"));
            }
        }
    }
    let (mut cells, mut formats, mut manual) = (serde_json::Map::new(), serde_json::Map::new(), serde_json::Map::new());
    for (name, part) in &sheets {
        let key = alias.get(name).unwrap_or(name);
        let refs: Vec<String> = pivots.values().filter(|p| p["sheet"] == json!(name)).map(|p| p["ref"].as_str().unwrap().to_owned()).collect();
        let xml = pkg.part(part).unwrap().to_vec();
        let doc = sheet::document(&xml).unwrap();
        for c in doc.descendants().filter(|n| n.tag_name().name() == "c") {
            let addr = c.attribute("r").unwrap();
            let f = sheet::child(c, "f");
            let v = sheet::child(c, "v").and_then(|v| v.text()).map(str::to_owned);
            let mut t = c.attribute("t").unwrap_or("n").to_owned();
            let mut value = v.clone();
            if t == "s" {
                t = "str".into();
                value = v.map(|i| strings[i.parse::<usize>().unwrap()].clone());
            } else if t == "inlineStr" {
                t = "str".into();
                value = Some(c.descendants().filter(|n| n.tag_name().name() == "t").filter_map(|n| n.text()).collect());
            }
            let (fmt, fill, font) = xfs.get(c.attribute("s").unwrap_or("0").parse::<usize>().unwrap()).copied().unwrap_or((0, 0, 0));
            if red(fill) {
                manual.insert(format!("{key}!{addr}"), json!(bold.get(font).copied().unwrap_or(false)));
            }
            if f.is_none() && value.is_none() {
                continue;
            }
            let mut cell = json!({"t": t, "v": value});
            if let Some(f) = f {
                cell["f"] = json!(f.text().unwrap_or(""));
            }
            cells.insert(format!("{key}!{addr}"), cell);
            if t == "n" && value.is_some() && refs.iter().any(|r| inside(r, addr)) {
                formats.insert(format!("{key}!{addr}"), json!(number_code(&custom, fmt)));
            }
        }
    }
    for p in pivots.values_mut() {
        let sheet = p["sheet"].as_str().unwrap().to_owned();
        if let Some(a) = alias.get(&sheet) {
            p["sheet"] = json!(a);
        }
    }
    let new_sheets: serde_json::Map<String, Value> = sheets.iter().enumerate().filter_map(|(i, (n, _))| alias.get(n).map(|a| (a.clone(), json!({"name": n, "index": i})))).collect();
    json!({"cells": cells, "formats": formats, "manual": manual, "pivots": pivots, "new_sheets": new_sheets})
}

// ---------------------------------------------------------------- comparison

fn short(v: &Value) -> String {
    v.to_string()
}

/// Differences of an observation to Excel's: key suffix -> description.
fn compare(excel: &Value, got: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let (ec, gc) = (excel["cells"].as_object().unwrap(), got["cells"].as_object().unwrap());
    for addr in ec.keys().chain(gc.keys()).collect::<BTreeSet<_>>() {
        let (e, g) = (ec.get(addr).cloned().unwrap_or_else(empty), gc.get(addr).cloned().unwrap_or_else(empty));
        let formula_differs = e.get("f").cloned().unwrap_or(Value::Null) != g.get("f").cloned().unwrap_or(Value::Null);
        if formula_differs || !same_value(&e, &g) {
            out.insert(addr.clone(), format!("Excel {}, got {}", short(&e), short(&g)));
        }
    }
    for (addr, code) in excel["formats"].as_object().unwrap() {
        let mine = got["formats"].get(addr).cloned().unwrap_or(json!("General"));
        // Only where the product also has a number; a differing cell is reported above.
        if gc.get(addr).is_some_and(|c| c["t"] == json!("n")) && *code != mine {
            out.insert(format!("fmt {addr}"), format!("Excel {code}, got {mine}"));
        }
    }
    let (em, gm) = (excel["manual"].as_object().unwrap(), got["manual"].as_object().unwrap());
    for addr in em.keys().chain(gm.keys()).collect::<BTreeSet<_>>() {
        if em.get(addr) != gm.get(addr) {
            out.insert(format!("manual {addr}"), format!("Excel bold={:?}, got bold={:?}", em.get(addr), gm.get(addr)));
        }
    }
    let (ep, gp) = (excel["pivots"].as_object().unwrap(), got["pivots"].as_object().unwrap());
    for label in ep.keys().chain(gp.keys()).collect::<BTreeSet<_>>() {
        match (ep.get(label), gp.get(label)) {
            (Some(e), Some(g)) => {
                for field in ["name", "sheet", "ref", "first", "rows", "cols", "data", "source"] {
                    if e[field] != g[field] {
                        out.insert(format!("pivot {label} {field}"), format!("Excel {}, got {}", short(&e[field]), short(&g[field])));
                    }
                }
            }
            (e, g) => {
                out.insert(format!("pivot {label}"), format!("Excel {}, got {}", e.is_some(), g.is_some()));
            }
        }
    }
    let (en, gn) = (excel["new_sheets"].as_object().unwrap(), got["new_sheets"].as_object().unwrap());
    for alias in en.keys().chain(gn.keys()).collect::<BTreeSet<_>>() {
        if en.get(alias) != gn.get(alias) {
            out.insert(format!("new_sheet {alias}"), format!("Excel {:?}, got {:?}", en.get(alias), gn.get(alias)));
        }
    }
    out
}

fn step_differences(case: &Value, run: &Run) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let excel = case["excel"]["steps"].as_array().unwrap();
    for (i, (step, outcome)) in case["steps"].as_array().unwrap().iter().zip(&run.outcomes).enumerate() {
        let Some(outcome) = outcome else { continue };
        let excel_ok = excel[i] == json!("ok");
        if excel_ok != outcome.is_ok() {
            let mine = match outcome {
                Ok(()) => "applied".to_owned(),
                Err(m) => format!("refused: {m}"),
            };
            out.insert(format!("step{i} {}", step["op"].as_str().unwrap()), format!("Excel {}, product {mine}", excel[i].as_str().unwrap()));
        }
    }
    out
}

/// The product's run of the case's steps after its Excel-made base.
fn case_run(case: &Value, kind: ArtifactKind, mode: Refresh) -> Run {
    let split = case["split"].as_u64().unwrap() as usize;
    let labels: BTreeMap<String, String> = case["excel"].get("base_labels").and_then(Value::as_object)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect()).unwrap_or_default();
    run_steps(&base(case, kind), kind, case["steps"].as_array().unwrap(), split, labels, mode)
}

/// All differences of one format and refresh mode, plus the observation they were made from.
fn differences(case: &Value, kind: ArtifactKind, mode: Refresh) -> (BTreeMap<String, String>, Value, Run) {
    let order: Vec<String> = case["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect();
    let run = case_run(case, kind, mode);
    let seen = observe_saved(&run.bytes, &order, &run.labels);
    let mut diff = step_differences(case, &run);
    diff.extend(compare(&case["excel"], &seen));
    (diff, seen, run)
}

fn invariants(case: &Value, seen: &Value, run: &Run, kind: ArtifactKind) -> BTreeMap<String, String> {
    let id = case["id"].as_str().unwrap();
    let order: Vec<String> = case["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect();
    let mut out = BTreeMap::new();
    let steps = case["steps"].as_array().unwrap();
    let structural = steps.iter().any(|s| s["op"] == "insert_rows" || s["op"] == "delete_rows");
    let edited: BTreeSet<String> = steps.iter().filter(|s| s["op"] == "set").map(|s| format!("{}!{}", s["sheet"].as_str().unwrap(), s["cell"].as_str().unwrap())).collect();
    let pivot_cells = |obs: &Value, key: &str| {
        let (sheet, addr) = key.split_once('!').unwrap();
        obs["pivots"].as_object().unwrap().values().any(|p| p["sheet"] == json!(sheet) && inside(p["ref"].as_str().unwrap(), addr))
    };
    if !structural {
        for (sheet, cells) in case["sheets"].as_object().unwrap() {
            for (addr, value) in cells.as_object().unwrap() {
                let key = format!("{sheet}!{addr}");
                if value.as_str().is_some_and(|s| s.starts_with('=')) || edited.contains(&key) || pivot_cells(seen, &key) || pivot_cells(&case["excel"], &key) {
                    continue;
                }
                let expected = match value {
                    Value::Number(n) => json!({"t": "n", "v": n.to_string()}),
                    Value::String(s) => json!({"t": "str", "v": s}),
                    _ => unreachable!(),
                };
                let actual = seen["cells"].get(&key).cloned().unwrap_or_else(empty);
                if !same_value(&expected, &actual) {
                    out.insert(format!("untouched {id} {key}"), format!("input {expected}, saved {actual}"));
                }
            }
        }
    }
    let assets = Assets::default();
    let ctx = EngineContext { assets: &assets, renderer: &Renderer };
    let book = engine_open(&run.bytes, kind, &assets);
    let touch = Operation::SetText { node_id: format!("{}!Z1", sheet_number(&book, &order[0])), text: "18".into() };
    match WorkbookEngine.prepare_change(&book, &[touch], &ctx) {
        Ok(changed) => {
            let again = WorkbookEngine.encode_native(&changed.artifact, &ctx).unwrap().bytes;
            let mut repeated = observe_saved(&again, &order, &run.labels);
            let first_sheet = &order[0];
            repeated["cells"].as_object_mut().unwrap().remove(&format!("{first_sheet}!Z1"));
            let mut before = seen.clone();
            before["cells"].as_object_mut().unwrap().remove(&format!("{first_sheet}!Z1"));
            if repeated != before {
                for (k, v) in compare(&before, &repeated) {
                    out.insert(format!("repeat {id} {k}"), v.replace("Excel", "first").replace("got", "again"));
                }
            }
        }
        Err(e) => {
            out.insert(format!("repeat {id}"), format!("reopen and edit refused: {}", e.message));
        }
    }
    out
}

fn replay() -> BTreeMap<String, String> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let mut found = BTreeMap::new();
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        // The oracle recorded one outcome per step and a label for each pivot it made.
        assert_eq!(case["excel"]["steps"].as_array().unwrap().len(), case["steps"].as_array().unwrap().len(), "{id}");
        let (xlsx, seen, run) = differences(case, ArtifactKind::Xlsx, Refresh::Explicit);
        let (xlsm, seen_m, _) = differences(case, ArtifactKind::Xlsm, Refresh::Explicit);
        if xlsx != xlsm || seen != seen_m {
            found.insert(format!("format {id}"), "XLSX and XLSM observations differ".to_owned());
        }
        for (k, v) in &xlsx {
            found.insert(format!("excel {id} {k}"), v.clone());
        }
        if case["steps"].as_array().unwrap().iter().any(|s| s["op"] == "refresh") {
            let (auto, _, _) = differences(case, ArtifactKind::Xlsx, Refresh::Auto);
            // The refresh steps are not run in this mode, so their outcomes are not compared.
            for k in auto.keys().chain(xlsx.keys()).filter(|k| !(k.starts_with("step") && k.ends_with(" refresh"))).collect::<BTreeSet<_>>() {
                if auto.get(k) != xlsx.get(k) {
                    found.insert(format!("auto {id} {k}"), auto.get(k).cloned().unwrap_or_else(|| "matches Excel only after an explicit refresh".into()));
                }
            }
        }
        found.extend(invariants(case, &seen, &run, ArtifactKind::Xlsx));
    }
    found
}

#[test]
fn excel_pivot_known_differences_only() {
    ratchet(&replay(), KNOWN, "excel_pivot_known.txt");
}

#[test]
#[ignore = "Strict Excel equality and invariants for pivot tables; open differences are listed in excel_pivot_known.txt"]
fn excel_pivot_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Every workbook the product saved after a case's steps (explicit refresh), for the reopen comparison (excel_axes
/// `reopen_compare`).
pub(super) fn products() -> Vec<super::excel_axes::Produced> {
    let mut out = Vec::new();
    for case in super::excel_axes::case_lines(CASES) {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            out.push((case["id"].as_str().unwrap().to_owned(), kind, case_run(&case, kind, Refresh::Explicit).bytes));
        }
    }
    out
}
