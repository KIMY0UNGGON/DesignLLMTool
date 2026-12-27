//! Replay docs/office/excel-axes.jsonl: crossed conditions whose every expected value Excel measured
//! (tests/excel-oracle/excel_axes.py). No expected value is written by hand here.
//!
//! Besides Excel equality, three invariants are checked on every case:
//! - `format`: XLSX and XLSM give the same observations;
//! - `untouched`: a value cell outside the edit keeps its value;
//! - `repeat`: opening the saved file again and editing an unrelated cell keeps every formula result.
//!
//! The default test is a ratchet over the exact set of known differences in `excel_axes_known.txt`: a new difference
//! fails, and so does a listed difference that no longer occurs (remove its line, so a fix cannot regress silently).
//! Set `DLT_WRITE_KNOWN=1` to rewrite the list from the current result after reviewing the reported changes.
use super::*;

const CASES: &str = include_str!("../../../../../docs/office/excel-axes.jsonl");
const KNOWN: &str = include_str!("excel_axes_known.txt");
const SEED: &str = "-987654321";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

pub(super) fn position(addr: &str) -> (u32, u32) {
    let split = addr.find(|c: char| c.is_ascii_digit()).unwrap();
    let col = addr[..split].bytes().fold(0, |n, b| n * 26 + u32::from(b - b'A' + 1));
    (addr[split..].parse().unwrap(), col)
}

pub(super) fn cells_in(range: &str) -> Vec<String> {
    let (a, b) = range.split_once(':').unwrap_or((range, range));
    let ((r1, c1), (r2, c2)) = (position(a), position(b));
    let mut out = Vec::new();
    for r in r1..=r2 {
        for c in c1..=c2 {
            out.push(format!("{}{r}", number_to_column(c as i32).unwrap()));
        }
    }
    out
}

pub(super) fn escape(text: &str) -> String {
    designllm_package::xml::escape_text(text).unwrap()
}

pub(super) fn cell_xml(addr: &str, value: &Value) -> String {
    match value {
        Value::Number(n) => format!(r#"<c r="{addr}"><v>{n}</v></c>"#),
        Value::String(s) if s.starts_with('=') => format!(r#"<c r="{addr}"><f>{}</f><v>{SEED}</v></c>"#, escape(&s[1..])),
        Value::String(s) => format!(r#"<c r="{addr}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, escape(s)),
        other => panic!("unsupported cell value {other}"),
    }
}

pub(super) fn sheet_xml(cells: &serde_json::Map<String, Value>, validation: Option<&Value>) -> String {
    let mut rows: BTreeMap<u32, Vec<(u32, String)>> = BTreeMap::new();
    for (addr, value) in cells {
        let (r, c) = position(addr);
        rows.entry(r).or_default().push((c, cell_xml(addr, value)));
    }
    let mut xml = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    for (r, mut cells) in rows {
        cells.sort();
        xml.push_str(&format!(r#"<row r="{r}">"#));
        cells.into_iter().for_each(|(_, c)| xml.push_str(&c));
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    if let Some(rule) = validation {
        let operator = rule.get("operator").and_then(Value::as_str).map(|o| format!(r#" operator="{o}""#)).unwrap_or_default();
        let formula = |key: &str| rule.get(key).and_then(Value::as_str).map(|f| format!("<{key}>{}</{key}>", escape(f))).unwrap_or_default();
        xml.push_str(&format!(
            r#"<dataValidations count="1"><dataValidation type="{}"{operator} allowBlank="1" showErrorMessage="1" sqref="{}">{}{}</dataValidation></dataValidations>"#,
            rule["type"].as_str().unwrap(),
            rule["sqref"].as_str().unwrap(),
            formula("formula1"),
            formula("formula2"),
        ));
    }
    xml + "</worksheet>"
}

pub(super) fn source(case: &Value, kind: ArtifactKind) -> (Vec<u8>, Vec<String>) {
    let sheets = case["sheets"].as_object().unwrap();
    // JSON objects lose their key order here; the measured file records the sheet order separately.
    let names: Vec<String> = case["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect();
    assert_eq!(names.len(), sheets.len());
    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", &names[0]).unwrap();
    for name in &names[1..] {
        model.add_sheet(name).unwrap();
    }
    let mut bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    if kind == ArtifactKind::Xlsm {
        bytes = sheet::macro_enabled_blank(&bytes).unwrap();
    }
    let mut pkg = Package::open(&bytes).unwrap();
    if case["date1904"] == json!(true) {
        let book = pkg.part("xl/workbook.xml").unwrap().to_vec();
        let doc = sheet::document(&book).unwrap();
        let root = doc.root_element();
        let edit = match sheet::child(root, "workbookPr") {
            Some(node) => designllm_package::xml::set_attribute(&book, &node.range(), "date1904", "1").unwrap(),
            None => designllm_package::xml::insert_child(&book, &root.range(), root.children().find(|n| n.is_element()).map(|n| n.range().start), &format!(r#"<workbookPr xmlns="{NS}" date1904="1"/>"#)).unwrap(),
        };
        pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(&book, vec![edit]).unwrap()).unwrap();
    }
    let parts = sheet::parts(&pkg).unwrap();
    for (i, name) in names.iter().enumerate() {
        let validation = (i == 0).then(|| case.get("validation")).flatten();
        pkg.set_part(&parts[i], sheet_xml(sheets[name].as_object().unwrap(), validation).into_bytes()).unwrap();
    }
    (pkg.encode().unwrap(), names)
}

pub(super) fn engine_open(bytes: &[u8], kind: ArtifactKind, assets: &Assets) -> Artifact {
    let ctx = EngineContext { assets, renderer: &Renderer };
    let asset = assets.put(bytes, mime(kind)).unwrap();
    WorkbookEngine.open(&OpenInput { kind, title: "Excel axes".into(), asset }, &ctx).unwrap()
}

/// Applies the case's edit. Ok(saved bytes) or Err(refusal text).
pub(super) fn run(bytes: &[u8], kind: ArtifactKind, op: Operation) -> Result<Vec<u8>, String> {
    builtin_formats::with_locale("ko-KR", || {
        let assets = Assets::default();
        let ctx = EngineContext { assets: &assets, renderer: &Renderer };
        let book = engine_open(bytes, kind, &assets);
        let changed = WorkbookEngine.prepare_change(&book, &[op], &ctx).map_err(|e| e.message)?.artifact;
        Ok(WorkbookEngine.encode_native(&changed, &ctx).unwrap().bytes)
    })
}

pub(super) fn touch(text: &str) -> Operation {
    Operation::SetText { node_id: "1!Z1".into(), text: text.into() }
}

/// Saved cells as Excel's measurement records them: sheet!addr -> {t, v, f}. Shared and inline strings become `str`.
pub(super) fn saved(bytes: &[u8], names: &[String]) -> BTreeMap<String, Value> {
    let pkg = Package::open(bytes).unwrap();
    let strings: Vec<String> = pkg
        .part("xl/sharedStrings.xml")
        .ok()
        .map(|xml| {
            let doc = sheet::document(xml).unwrap();
            doc.root_element()
                .children()
                .filter(|n| n.tag_name().name() == "si")
                .map(|si| si.descendants().filter(|n| n.tag_name().name() == "t").filter_map(|n| n.text()).collect())
                .collect()
        })
        .unwrap_or_default();
    let mut out = BTreeMap::new();
    for (name, part) in names.iter().zip(sheet::parts(&pkg).unwrap()) {
        let xml = pkg.part(&part).unwrap();
        let doc = sheet::document(xml).unwrap();
        for c in doc.descendants().filter(|n| n.tag_name().name() == "c") {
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
            if f.is_none() && value.is_none() {
                continue;
            }
            let mut cell = json!({"t": t, "v": value});
            if let Some(f) = f {
                cell["f"] = json!(f.text().unwrap_or(""));
            }
            out.insert(format!("{name}!{}", c.attribute("r").unwrap()), cell);
        }
    }
    out
}

pub(super) fn empty() -> Value {
    json!({"t": "blank", "v": null})
}

pub(super) fn same_value(excel: &Value, actual: &Value) -> bool {
    if excel["t"] != actual["t"] {
        return false;
    }
    match (excel["t"].as_str(), excel["v"].as_str(), actual["v"].as_str()) {
        (Some("n"), Some(a), Some(b)) => {
            let (a, b) = (a.parse::<f64>().unwrap(), b.parse::<f64>().unwrap());
            (a - b).abs() <= 1e-10 * a.abs().max(b.abs()).max(1.0)
        }
        _ => excel["v"] == actual["v"],
    }
}

/// The case's edit and the cells it affects.
fn edit(case: &Value) -> (Operation, Vec<String>) {
    match case["family"].as_str().unwrap() {
        "formula" => (touch("17"), vec!["Z1".to_owned()]),
        "validation" => {
            let entry = &case["entry"];
            let cell = entry["cell"].as_str().unwrap();
            (Operation::SetText { node_id: format!("1!{cell}"), text: entry["text"].as_str().unwrap().into() }, vec![cell.to_owned()])
        }
        "move" => {
            let (from, to) = (case["move"]["from"].as_str().unwrap(), case["move"]["to"].as_str().unwrap());
            let mut cells = cells_in(from);
            cells.extend(cells_in(to));
            (Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::MoveRange { from: from.into(), to: to.into() } }, cells)
        }
        family => panic!("unknown family {family}"),
    }
}

/// Observations of one format: key -> description of the difference to Excel, plus invariant breaks.
fn observe(case: &Value, kind: ArtifactKind) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let id = case["id"].as_str().unwrap();
    let (bytes, names) = source(case, kind);
    let main = &names[0];
    let (op, affected) = edit(case);
    let mut excel = BTreeMap::new();
    let mut invariants = BTreeMap::new();
    let result = run(&bytes, kind, op);
    if case["family"] == "validation" {
        let expected = case["excel"]["accepted"].as_bool().unwrap();
        let accepted = match &result {
            Ok(_) => true,
            Err(message) if message.contains("data validation") => false,
            Err(message) => {
                excel.insert(format!("excel {id} accepted"), format!("Excel {expected}, error {message}"));
                return (excel, invariants);
            }
        };
        if accepted != expected {
            excel.insert(format!("excel {id} accepted"), format!("Excel {expected}, got {accepted}"));
        }
    }
    let output = match result {
        Ok(output) => output,
        Err(message) => {
            if case["family"] != "validation" {
                excel.insert(format!("excel {id} refused"), format!("Excel applied it, refused: {message}"));
            }
            return (excel, invariants);
        }
    };
    let cells = saved(&output, &names);
    if let Some(read) = case["excel"]["cells"].as_object() {
        for (addr, expected) in read {
            let actual = cells.get(addr).cloned().unwrap_or_else(empty);
            let formula_differs = case["family"] == "move" && expected.get("f").is_some() && expected["f"] != actual.get("f").cloned().unwrap_or(Value::Null);
            if formula_differs || !same_value(expected, &actual) {
                excel.insert(format!("excel {id} {addr}"), format!("Excel {expected}, got {actual}"));
            }
        }
    }
    // A value cell outside the edit keeps its value.
    for (addr, value) in case["sheets"][main.as_str()].as_object().unwrap() {
        let is_formula = value.as_str().is_some_and(|s| s.starts_with('='));
        if is_formula || affected.contains(addr) {
            continue;
        }
        let expected = match value {
            Value::Number(n) => json!({"t": "n", "v": n.to_string()}),
            Value::String(s) => json!({"t": "str", "v": s}),
            _ => unreachable!(),
        };
        let actual = cells.get(&format!("{main}!{addr}")).cloned().unwrap_or_else(empty);
        if !same_value(&expected, &actual) {
            invariants.insert(format!("untouched {id} {main}!{addr}"), format!("input {expected}, saved {actual}"));
        }
    }
    // Opening the saved file again and editing an unrelated cell keeps every formula result.
    match run(&output, kind, touch("18")) {
        Ok(again) => {
            let repeated = saved(&again, &names);
            for (addr, cell) in cells.iter().filter(|(_, c)| c.get("f").is_some()) {
                let next = repeated.get(addr).cloned().unwrap_or_else(empty);
                if !same_value(cell, &next) {
                    invariants.insert(format!("repeat {id} {addr}"), format!("first {cell}, again {next}"));
                }
            }
        }
        Err(message) => {
            invariants.insert(format!("repeat {id}"), format!("reopen and edit refused: {message}"));
        }
    }
    (excel, invariants)
}

fn replay() -> BTreeMap<String, String> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let mut found = BTreeMap::new();
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        // The oracle stored the rule as specified; otherwise its verdict would answer a different rule.
        if let Some(rule) = case.get("validation") {
            for key in ["formula1", "formula2"] {
                assert_eq!(case["excel"]["saved_rule"][key], rule.get(key).cloned().unwrap_or(Value::Null), "{id}: Excel saved a different {key}");
            }
        }
        let xlsx = observe(case, ArtifactKind::Xlsx);
        let xlsm = observe(case, ArtifactKind::Xlsm);
        if xlsx != xlsm {
            found.insert(format!("format {id}"), "XLSX and XLSM observations differ".to_owned());
        }
        found.extend(xlsx.0);
        found.extend(xlsx.1);
    }
    found
}

/// Shared ratchet for every crossed-condition module: the found keys must equal the listed keys exactly.
/// `file` is the list's name beside this module; `DLT_WRITE_KNOWN=1` rewrites it from `found`, keeping its comment head.
pub(super) fn ratchet(found: &BTreeMap<String, String>, known_text: &str, file: &str) {
    let known: BTreeSet<String> = known_text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/audit_regression_tests").join(file);
        let head: String = known_text.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn excel_axes_known_differences_only() {
    ratchet(&replay(), KNOWN, "excel_axes_known.txt");
}

#[test]
#[ignore = "Strict Excel equality and invariants over crossed conditions; open issues are listed in excel_axes_known.txt"]
fn excel_axes_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}


// ---------------------------------------------------------------- reopen in Excel (docs/office/excel-reopen.md)
//
// Every workbook the product saved after a case's edits, in both formats, is opened in Excel by
// tests/excel-oracle/excel_reopen.py: whether Excel opens it without repair, and whether Excel reads the sheets, the cells
// (as stored, and after Excel recalculates), pivot ranges and chart series the product wrote. `DLT_EXCEL_DUMP=<dir>` makes
// `excel_reopen_known_differences_only` write the files and their product view for the oracle. The test regenerates the
// files in-process and compares each with its record by the content and view hashes; a record whose hashes differ is
// unverified (counted by the default test, listed by the strict one). The default test is an exact ratchet over
// `excel_reopen_known.txt`, which also holds the lines of the workbook-parity modules (`print`, `cf`), checked there.

const REOPEN: &str = include_str!("../../../../../docs/office/excel-reopen.jsonl");
const REOPEN_KNOWN: &str = include_str!("excel_reopen_known.txt");
/// Modules whose files are made in this crate; the others are checked by crates/workbook-parity.
const REOPEN_HERE: [&str; 5] = ["axes", "sheets", "pivot", "data_tools", "display"];

/// One workbook the product saved after a case's edits: (case id, format, bytes).
pub(super) type Produced = (String, ArtifactKind, Vec<u8>);

/// The cases of a measured file (the meta line skipped).
pub(super) fn case_lines(text: &str) -> Vec<Value> {
    text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn products() -> Vec<Produced> {
    let mut out = Vec::new();
    for case in case_lines(CASES) {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            if let Ok(saved) = run(&source(&case, kind).0, kind, edit(&case).0) {
                out.push((case["id"].as_str().unwrap().to_owned(), kind, saved));
            }
        }
    }
    out
}

fn kid<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children().find(|n| n.tag_name().name() == name)
}

/// The reference under a series element (`tx`, `cat`, `val`, `xVal`, `yVal`), or null for a literal.
fn series_ref(ser: roxmltree::Node, names: &[&str]) -> Value {
    names.iter().filter_map(|n| kid(ser, n)).flat_map(|e| e.children()).find_map(|r| kid(r, "f")).and_then(|f| f.text()).map(|t| json!(t)).unwrap_or(Value::Null)
}

/// Match excel_reopen.py's notation for lone UTF-16 units. Do not decode a literal underscore twice.
fn reopen_text(mut text: &str) -> String {
    let mut out = String::new();
    while let Some(i) = text.find("_x") {
        out.push_str(&text[..i]);
        text = &text[i..];
        let code = text.get(2..6).filter(|_| text.as_bytes().get(6) == Some(&b'_'))
            .and_then(|digits| u16::from_str_radix(digits, 16).ok());
        match code {
            Some(0x005F) => out.push('_'),
            Some(unit @ 0xD800..=0xDFFF) => out.push_str(&format!("<U+{unit:04X}>")),
            _ => {
                out.push('_');
                text = &text[1..];
                continue;
            }
        }
        text = &text[7..];
    }
    out + text
}

#[test]
fn surrogate_reopen_view_separates_literal_and_cut_units() {
    assert_eq!(reopen_text("_x005F_xDE03__xD83D_"), "_xDE03_<U+D83D>");
    assert_eq!(reopen_text("_xDE03__x005F_xDE03_"), "<U+DE03>_xDE03_");
    assert_eq!(reopen_text("_xDE03__xD83D_"), "<U+DE03><U+D83D>");
}

/// The product's reading of a saved workbook, as compared with Excel's: sheets (order and state), every cell with a value or
/// a formula as `Sheet!A1 -> {t, v, f}` (shared and inline strings are `str`), pivot table ranges, and per chart the series
/// references in plot order.
pub(super) fn reopen_view(bytes: &[u8]) -> Value {
    let pkg = Package::open(bytes).unwrap();
    let rels = |owner: &str| -> Vec<(String, String, String)> {
        let Ok(xml) = pkg.part(&opc::rels_part_for(owner)) else { return Vec::new() };
        opc::parse_rels(xml).unwrap().into_iter().filter(|r| !r.external)
            .map(|r| (r.id.clone(), r.rel_type.rsplit('/').next().unwrap().to_owned(), opc::resolve_target(owner, &r.target).unwrap()))
            .collect()
    };
    let strings: Vec<String> = pkg.part("xl/sharedStrings.xml").ok().map(|xml| {
        let doc = sheet::document(xml).unwrap();
        doc.root_element().children().filter(|n| n.tag_name().name() == "si").map(|si| {
            let runs = si.children().filter(|n| n.tag_name().name() == "r").filter_map(|r| kid(r, "t"));
            kid(si, "t").into_iter().chain(runs).filter_map(|t| t.text()).collect()
        }).collect()
    }).unwrap_or_default();
    let book_rels = rels("xl/workbook.xml");
    let book_xml = pkg.part("xl/workbook.xml").unwrap().to_vec();
    let book = sheet::document(&book_xml).unwrap();
    let (mut sheets, mut cells, mut pivots, mut charts) = (Vec::new(), serde_json::Map::new(), Vec::new(), Vec::new());
    for tab in book.descendants().filter(|n| n.tag_name().name() == "sheet") {
        let name = tab.attribute("name").unwrap();
        sheets.push(json!({"name": name, "state": tab.attribute("state").unwrap_or("visible")}));
        let rid = tab.attributes().find(|a| a.name() == "id" && a.namespace().is_some_and(|ns| ns.contains("relationships"))).unwrap().value();
        let Some((_, _, part)) = book_rels.iter().find(|r| r.0 == rid) else { continue };
        let xml = pkg.part(part).unwrap().to_vec();
        let doc = sheet::document(&xml).unwrap();
        for c in doc.descendants().filter(|n| n.tag_name().name() == "c") {
            let f = kid(c, "f");
            let v = kid(c, "v").and_then(|v| {
                v.text().map(str::to_owned).or_else(|| (c.attribute("t") == Some("str")).then(String::new))
            });
            let (t, value) = match c.attribute("t").unwrap_or("n") {
                "s" => ("str".to_owned(), v.map(|i| strings[i.parse::<usize>().unwrap()].clone())),
                "inlineStr" => ("str".to_owned(), kid(c, "is").map(|is| is.descendants().filter(|n| n.tag_name().name() == "t" && n.parent().is_some_and(|p| p.tag_name().name() != "rPh")).filter_map(|n| n.text()).collect())),
                t => (t.to_owned(), v),
            };
            if f.is_none() && value.is_none() {
                continue;
            }
            let value = if t == "str" { value.map(|v| if v.contains("_x") { reopen_text(&v) } else { v }) } else { value };
            let mut cell = json!({"t": t, "v": value});
            if let Some(f) = f {
                cell["f"] = json!(f.text().unwrap_or(""));
            }
            cells.insert(format!("{name}!{}", c.attribute("r").unwrap()), cell);
        }
        for (_, kind, target) in rels(part) {
            if kind == "pivotTable" {
                let xml = pkg.part(&target).unwrap().to_vec();
                let doc = sheet::document(&xml).unwrap();
                let root = doc.root_element();
                pivots.push(json!({"sheet": name, "name": root.attribute("name"), "ref": kid(root, "location").and_then(|l| l.attribute("ref"))}));
            } else if kind == "drawing" {
                let targets = rels(&target);
                let xml = pkg.part(&target).unwrap().to_vec();
                let doc = sheet::document(&xml).unwrap();
                for frame in doc.descendants().filter(|n| n.tag_name().name() == "chart") {
                    let Some(id) = frame.attributes().find(|a| a.name() == "id").map(|a| a.value()) else { continue };
                    let Some((_, _, chart)) = targets.iter().find(|r| r.0 == id) else { continue };
                    let xml = pkg.part(chart).unwrap().to_vec();
                    let doc = sheet::document(&xml).unwrap();
                    let mut series: Vec<(u64, Value)> = doc.descendants().filter(|n| n.tag_name().name() == "ser").map(|ser| {
                        let order = kid(ser, "order").and_then(|o| o.attribute("val")).and_then(|o| o.parse().ok()).unwrap_or(u64::MAX);
                        (order, json!([series_ref(ser, &["tx"]), series_ref(ser, &["cat", "xVal"]), series_ref(ser, &["val", "yVal"])]))
                    }).collect();
                    series.sort_by_key(|s| s.0);
                    charts.push(json!({"sheet": name, "series": series.into_iter().map(|s| s.1).collect::<Vec<_>>()}));
                }
            }
        }
    }
    json!({"sheets": sheets, "cells": cells, "pivots": pivots, "charts": charts})
}

/// `text` with every `{8-4-4-4-12}` GUID, every `refreshedDate="…"` value and every W3CDTF time replaced by a fixed token: the
/// values written from the clock (data bar links, pivot cache refresh time, document created and modified times).
fn steady(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['{', 'r', 'W']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let b = rest.as_bytes();
        let guid = b[0] == b'{' && b.len() >= 38 && b[37] == b'}' && b[1..37].iter().enumerate().all(|(k, c)| if [8, 13, 18, 23].contains(&k) { *c == b'-' } else { c.is_ascii_hexdigit() });
        if guid {
            out.push_str("{GUID}");
            rest = &rest[38..];
        } else if let Some(tail) = rest.strip_prefix("refreshedDate=\"") {
            let end = tail.find('"').unwrap();
            out.push_str("refreshedDate=\"\"");
            rest = &tail[end + 1..];
        } else if let Some(tail) = rest.strip_prefix("W3CDTF\">") {
            let end = tail.find('<').unwrap_or(tail.len());
            out.push_str("W3CDTF\">");
            rest = &tail[end..];
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out + rest
}

/// A hash of the package's parts (names and bytes, clock-dependent values replaced), stable across runs unlike the zip.
pub(super) fn content_hash(bytes: &[u8]) -> String {
    let pkg = Package::open(bytes).unwrap();
    let mut names = pkg.names();
    names.sort();
    let mut all = Vec::new();
    for name in names {
        let part = pkg.part(&name).unwrap();
        all.extend_from_slice(name.as_bytes());
        all.push(0);
        match std::str::from_utf8(part) {
            Ok(text) => all.extend_from_slice(steady(text).as_bytes()),
            Err(_) => all.extend_from_slice(part),
        }
        all.push(0);
    }
    sha256(&all)[..16].to_owned()
}

pub(super) fn kind_name(kind: ArtifactKind) -> &'static str {
    if kind == ArtifactKind::Xlsm { "xlsm" } else { "xlsx" }
}

/// The product side of one file: its view and the two hashes the oracle copies into its record.
pub(super) fn reopen_sidecar(module: &str, id: &str, kind: ArtifactKind, bytes: &[u8]) -> Value {
    let view = reopen_view(bytes);
    let view_hash = sha256(serde_json::to_string(&view).unwrap().as_bytes())[..16].to_owned();
    json!({"module": module, "id": id, "kind": kind_name(kind), "content": content_hash(bytes), "view": view_hash, "product": view})
}

/// Writes a file and its sidecar for the oracle: `<dir>/<module>/<id with unsafe characters as _>-<id hash>.<ext>[.json]`.
pub(super) fn reopen_dump(dir: &std::path::Path, sidecar: &Value, bytes: &[u8]) {
    let id = sidecar["id"].as_str().unwrap();
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let folder = dir.join(sidecar["module"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{safe}-{}.{}", &sha256(id.as_bytes())[..8], sidecar["kind"].as_str().unwrap()));
    std::fs::write(&file, bytes).unwrap();
    let mut side = file.into_os_string();
    side.push(".json");
    std::fs::write(side, serde_json::to_string(sidecar).unwrap()).unwrap();
}

/// Excel's reading of one file (a record's `xlsx` or `xlsm` entry) against the product's view: key suffix -> description.
pub(super) fn reopen_differences(view: &Value, excel: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if excel["opened"] != json!(true) {
        out.insert("not opened".to_owned(), excel["error"].to_string());
        let repair = &excel["repair"];
        if repair["opened"] != json!(true) {
            out.insert("repair failed".to_owned(), repair["error"].to_string());
        }
        for record in repair["records"].as_array().into_iter().flatten() {
            out.insert(format!("repaired {}", record.as_str().unwrap()), "Excel's repair log".to_owned());
        }
    }
    let blank = json!({"t": "blank", "v": null});
    for stage in ["open", "calc"] {
        for (cell, read) in excel[stage].as_object().into_iter().flatten() {
            let mine = view["cells"].get(cell).map(|c| json!({"t": c["t"], "v": c["v"]})).filter(|c| !c["v"].is_null()).unwrap_or_else(|| blank.clone());
            if !same_value(read, &mine) {
                out.insert(format!("{stage} {cell}"), format!("Excel {read}, product {mine}"));
            }
        }
    }
    for (cell, formula) in excel["formula"].as_object().into_iter().flatten() {
        let mine = view["cells"][cell]["f"].as_str().unwrap_or("").replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "");
        if formula.as_str() != Some(mine.as_str()) {
            out.insert(format!("formula {cell}"), format!("Excel {formula}, product {mine:?}"));
        }
    }
    for part in ["sheets", "pivots", "charts"] {
        if let Some(read) = excel.get(part).filter(|r| **r != view[part]) {
            out.insert(part.to_owned(), format!("Excel {read}, product {}", view[part]));
        }
    }
    out
}

/// The reopen records: (module, id) -> record.
pub(super) fn reopen_records(text: &str) -> BTreeMap<(String, String), Value> {
    case_lines(text).into_iter().map(|r| ((r["module"].as_str().unwrap().to_owned(), r["id"].as_str().unwrap().to_owned()), r)).collect()
}

/// Excel's reopen of a module's files against the product, regenerated in-process. Returns (differences, unverified files,
/// files compared, cells compared). With `DLT_EXCEL_DUMP=<dir>`, also writes every file and its sidecar.
pub(super) fn reopen_compare(module: &str, produced: &[Produced], records: &BTreeMap<(String, String), Value>) -> (BTreeMap<String, String>, BTreeMap<String, String>, usize, u64) {
    let dump = std::env::var_os("DLT_EXCEL_DUMP").map(std::path::PathBuf::from);
    let (mut found, mut stale, mut files, mut cells) = (BTreeMap::new(), BTreeMap::new(), 0, 0);
    let mut by_case: BTreeMap<&str, BTreeMap<&str, BTreeMap<String, String>>> = BTreeMap::new();
    for (id, kind, bytes) in produced {
        let side = reopen_sidecar(module, id, *kind, bytes);
        if let Some(dir) = &dump {
            reopen_dump(dir, &side, bytes);
        }
        let ext = kind_name(*kind);
        let record = records.get(&(module.to_owned(), id.clone())).map(|r| &r[ext]).filter(|r| r.is_object());
        let Some(record) = record.filter(|r| r["content"] == side["content"] && r["view"] == side["view"]) else {
            stale.insert(format!("reopen {module} {id} {ext} unverified"), "Excel has not opened this output; run excel_reopen.py".to_owned());
            continue;
        };
        files += 1;
        cells += record["cells"].as_u64().unwrap_or(0);
        by_case.entry(id).or_default().insert(ext, reopen_differences(&side["product"], record));
    }
    for ((m, id), record) in records.iter().filter(|((m, _), _)| m == module) {
        for ext in ["xlsx", "xlsm"] {
            let made = produced.iter().any(|(i, k, _)| i == id && kind_name(*k) == ext);
            if record[ext].is_object() && !made {
                stale.insert(format!("reopen {m} {id} {ext} unverified"), "a record for a file the product no longer saves".to_owned());
            }
        }
    }
    for (id, kinds) in by_case {
        let none = BTreeMap::new();
        let (x, m) = (kinds.get("xlsx").unwrap_or(&none), kinds.get("xlsm").unwrap_or(&none));
        for (k, v) in x {
            found.insert(format!("reopen {module} {id} {k}"), v.clone());
        }
        // XLSM is held to XLSX: only where the two differ, with the XLSM description.
        for k in x.keys().chain(m.keys()).collect::<BTreeSet<_>>() {
            if kinds.len() == 2 && x.get(k) != m.get(k) {
                found.insert(format!("reopen {module} {id} format {k}"), m.get(k).cloned().unwrap_or_else(|| "XLSX only".to_owned()));
            }
        }
    }
    (found, stale, files, cells)
}

/// The reopen comparison of the modules made here, plus the listed lines of the other modules (checked where they are made).
fn reopen_replay() -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let records = reopen_records(REOPEN);
    type Maker = fn() -> Vec<Produced>;
    let makers: [(&str, Maker); 5] = [
        ("axes", products),
        ("sheets", super::excel_sheets::products),
        ("pivot", super::excel_pivot::products),
        ("data_tools", super::excel_data_tools::products),
        ("display", super::excel_display::products),
    ];
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = makers.iter().map(|(module, make)| {
            let records = &records;
            s.spawn(move || reopen_compare(module, &make(), records))
        }).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let (mut found, mut stale, mut files, mut cells) = (BTreeMap::new(), BTreeMap::new(), 0, 0);
    for (f, s, n, c) in results {
        found.extend(f);
        stale.extend(s);
        files += n;
        cells += c;
    }
    eprintln!("excel_reopen: {files} files and {cells} cells compared with Excel's reopen, {} unverified", stale.len());
    for line in REOPEN_KNOWN.lines().map(str::trim).filter(|l| l.starts_with("reopen ")) {
        let module = line.split(' ').nth(1).unwrap();
        if !REOPEN_HERE.contains(&module) {
            found.insert(line.to_owned(), "checked in crates/workbook-parity".to_owned());
        }
    }
    (found, stale)
}

#[test]
fn excel_reopen_known_differences_only() {
    ratchet(&reopen_replay().0, REOPEN_KNOWN, "excel_reopen_known.txt");
}

#[test]
fn reopen_view_distinguishes_empty_string_cache_from_absent_cache() {
    let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = format!(r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1" t="str"><f>""</f><v></v></c><c r="B1" t="str"><f>""</f></c><c r="C1"><f>1</f><v>1</v></c></row></sheetData></worksheet>"#);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    let view = reopen_view(&pkg.encode().unwrap());
    let name = view["sheets"][0]["name"].as_str().unwrap();
    assert_eq!(view["cells"][format!("{name}!A1")]["v"], json!(""));
    assert_eq!(view["cells"][format!("{name}!B1")]["v"], Value::Null);
    assert_eq!(view["cells"][format!("{name}!C1")]["v"], json!("1"));
}

#[test]
#[ignore = "Excel's reopen of every product file, strictly; open issues are listed in excel_reopen_known.txt"]
fn excel_reopen_strict() {
    let (found, stale) = reopen_replay();
    let all: Vec<String> = found.iter().chain(&stale).filter(|(_, v)| *v != "checked in crates/workbook-parity").map(|(k, v)| format!("{k}  ({v})")).collect();
    assert!(all.is_empty(), "{} differences:\n{}", all.len(), all.join("\n"));
}
