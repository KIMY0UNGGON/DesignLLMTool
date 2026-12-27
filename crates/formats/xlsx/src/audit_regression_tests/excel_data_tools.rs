//! Replay docs/office/excel-data-tools.jsonl: sort, remove duplicates, AutoFilter with SUBTOTAL/AGGREGATE, text to
//! columns and replace under crossed conditions. Every expected value was measured in Excel by
//! tests/excel-oracle/excel_data_tools.py; the product edit of each case (`ops`) is written there beside Excel's.
//! No expected value is written by hand here.
//!
//! Besides Excel equality, these invariants are checked:
//! - `format`: XLSX and XLSM give the same observations;
//! - `untouched`: a value cell outside the edited range keeps its value;
//! - `repeat`: opening the saved file again and editing an unrelated cell keeps every formula result;
//! - `count`: the replace count the product reports equals the number of cells whose content it changed.
//!
//! A case whose `ops` is null is an Excel option the product cannot express; it is listed as `unsupported`.
//!
//! Differences are keyed per row for sort, remove duplicates and text to columns, per cell otherwise.
//!
//! The default test is a ratchet over the exact set of known differences in `excel_data_tools_known.txt` (see
//! `excel_axes::ratchet`). Set `DLT_WRITE_KNOWN=1` to rewrite the list after reviewing the reported changes.
use super::excel_axes::{engine_open, escape, position, ratchet, same_value, touch};
use super::*;

const CASES: &str = include_str!("../../../../../docs/office/excel-data-tools.jsonl");
const KNOWN: &str = include_str!("excel_data_tools_known.txt");
const SEED: &str = "-987654321";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// Built-in number formats whose code does not depend on the locale; a custom format with one of these codes is that id.
const BUILTIN: [(&str, u32); 11] = [
    ("General", 0), ("0", 1), ("0.00", 2), ("#,##0", 3), ("#,##0.00", 4), ("0%", 9), ("0.00%", 10), ("0.00E+00", 11),
    ("# ?/?", 12), ("# ??/??", 13), ("@", 49),
];

fn cell_xml(addr: &str, spec: &Value, style: usize) -> String {
    let s = if style > 0 { format!(r#" s="{style}""#) } else { String::new() };
    let v = &spec["v"];
    match spec["k"].as_str().unwrap() {
        "n" => format!(r#"<c r="{addr}"{s}><v>{v}</v></c>"#),
        "s" | "es" => format!(r#"<c r="{addr}"{s} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, escape(v.as_str().unwrap())),
        "b" => format!(r#"<c r="{addr}"{s} t="b"><v>{}</v></c>"#, u8::from(v.as_bool().unwrap())),
        "e" => format!(r#"<c r="{addr}"{s} t="e"><v>{}</v></c>"#, escape(v.as_str().unwrap())),
        "f" => format!(r#"<c r="{addr}"{s}><f>{}</f><v>{SEED}</v></c>"#, escape(&v.as_str().unwrap()[1..])),
        kind => panic!("unknown cell kind {kind}"),
    }
}

/// The styles part for the number formats Excel stored for the inputs ("#N" is built-in id N, anything else a custom
/// code), and the cell style index of each format.
fn styles(formats: &BTreeSet<String>) -> (String, BTreeMap<String, usize>) {
    let mut custom = String::new();
    let mut xfs = String::from(r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#);
    let mut index = BTreeMap::new();
    let mut next = 164;
    for fmt in formats.iter().filter(|f| *f != "#0") {
        let id = match fmt.strip_prefix('#').and_then(|n| n.parse::<u32>().ok()) {
            Some(id) => id,
            None => {
                custom.push_str(&format!(r#"<numFmt numFmtId="{next}" formatCode="{}"/>"#, escape(fmt).replace('"', "&quot;")));
                next += 1;
                next - 1
            }
        };
        index.insert(fmt.clone(), index.len() + 1);
        xfs.push_str(&format!(r#"<xf numFmtId="{id}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>"#));
    }
    let count = index.len() + 1;
    let num_fmts = if custom.is_empty() { String::new() } else { format!(r#"<numFmts count="{}">{custom}</numFmts>"#, next - 164) };
    let xml = format!(
        r#"<styleSheet xmlns="{NS}">{num_fmts}<fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{count}">{xfs}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#
    );
    (xml, index)
}

/// The case's input as Excel stored it before the edit: cells with their number formats, and for the `file` filter path
/// the AutoFilter element and hidden rows Excel saved.
fn source(case: &Value, kind: ArtifactKind) -> Vec<u8> {
    let cells = case["cells"].as_object().unwrap();
    let input = case["excel"]["input"].as_object().unwrap();
    let formats: BTreeSet<String> = input.values().map(|f| f.as_str().unwrap().to_owned()).collect();
    let (styles_xml, style_of) = styles(&formats);
    let from_file = case["family"] == "filter" && case["ops"].as_array().is_some_and(Vec::is_empty);
    let hidden: BTreeSet<u32> = if from_file {
        case["excel"]["hidden"].as_array().unwrap().iter().map(|r| r.as_u64().unwrap() as u32).collect()
    } else {
        BTreeSet::new()
    };
    let mut rows: BTreeMap<u32, Vec<(u32, String)>> = hidden.iter().map(|r| (*r, Vec::new())).collect();
    for (addr, spec) in cells {
        let (r, c) = position(addr);
        let style = input.get(addr).and_then(Value::as_str).and_then(|f| style_of.get(f)).copied().unwrap_or(0);
        rows.entry(r).or_default().push((c, cell_xml(addr, spec, style)));
    }
    let mut xml = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    for (r, mut row) in rows {
        row.sort();
        let attr = if hidden.contains(&r) { r#" hidden="1""# } else { "" };
        xml.push_str(&format!(r#"<row r="{r}"{attr}>"#));
        row.into_iter().for_each(|(_, c)| xml.push_str(&c));
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    if from_file {
        if let Some(filter) = case["excel"]["autofilter"].as_str() {
            xml.push_str(filter);
        }
    }
    xml.push_str("</worksheet>");

    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", "Main").unwrap();
    let mut bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    if kind == ArtifactKind::Xlsm {
        bytes = sheet::macro_enabled_blank(&bytes).unwrap();
    }
    let mut pkg = Package::open(&bytes).unwrap();
    pkg.set_part("xl/styles.xml", styles_xml.into_bytes()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    pkg.encode().unwrap()
}

/// The product edits of the case: each inner list is one change. `{"set_text": addr}` types into sheet 1, anything else is
/// an OfficeEdit of sheet 1.
fn changes(case: &Value) -> Vec<Vec<Operation>> {
    let changes: Vec<Vec<Operation>> = case["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            change
                .as_array()
                .unwrap()
                .iter()
                .map(|op| match op.get("set_text") {
                    Some(addr) => Operation::SetText { node_id: format!("1!{}", addr.as_str().unwrap()), text: op["text"].as_str().unwrap().into() },
                    None => Operation::EditOfficeObject { object_id: "1".into(), edit: serde_json::from_value(op.clone()).unwrap() },
                })
                .collect()
        })
        .collect();
    // A first unrelated edit computes every seeded cache, so a later edit that changes nothing (and need not recalculate)
    // is not reported as stale; an edit that changes data but skips recalculation still leaves the earlier results.
    std::iter::once(vec![touch("17")]).chain(changes).collect()
}

/// Applies the changes in turn. Ok((saved bytes, replace counts the product reported)) or Err(refusal text).
fn apply(bytes: &[u8], kind: ArtifactKind, changes: Vec<Vec<Operation>>) -> Result<(Vec<u8>, Vec<u64>), String> {
    builtin_formats::with_locale("ko-KR", || {
        let assets = Assets::default();
        let ctx = EngineContext { assets: &assets, renderer: &Renderer };
        let mut book = engine_open(bytes, kind, &assets);
        let mut counts = Vec::new();
        for ops in changes {
            let prepared = WorkbookEngine.prepare_change(&book, &ops, &ctx).map_err(|e| e.message)?;
            counts.extend(prepared.diagnostics.iter().filter(|d| d.code == "WORKBOOK_REPLACE_COUNT").map(|d| d.params["count"].as_u64().unwrap()));
            book = prepared.artifact;
        }
        Ok((WorkbookEngine.encode_native(&book, &ctx).unwrap().bytes, counts))
    })
}

struct Saved {
    cells: BTreeMap<String, Value>,
    hidden: Vec<u32>,
    tables: Vec<Vec<String>>,
}

/// The first sheet as the oracle reads Excel's file: addr -> {t, v, fmt, f}. A cell without formula and value is blank.
fn read(bytes: &[u8]) -> Saved {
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
    let styles = pkg.part("xl/styles.xml").unwrap();
    let styles = sheet::document(styles).unwrap();
    let codes: BTreeMap<u32, String> = styles
        .descendants()
        .filter(|n| n.tag_name().name() == "numFmt")
        .map(|n| (n.attribute("numFmtId").unwrap().parse().unwrap(), n.attribute("formatCode").unwrap().to_owned()))
        .collect();
    let xfs: Vec<u32> = styles
        .descendants()
        .find(|n| n.tag_name().name() == "cellXfs")
        .map(|x| x.children().filter(|n| n.tag_name().name() == "xf").map(|n| n.attribute("numFmtId").unwrap_or("0").parse().unwrap()).collect())
        .unwrap_or_default();
    let fmt = |id: u32| match codes.get(&id) {
        Some(code) => BUILTIN.iter().find(|(c, _)| c == code).map(|(_, id)| format!("#{id}")).unwrap_or_else(|| code.clone()),
        None => format!("#{id}"),
    };
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let mut cells = BTreeMap::new();
    for c in doc.descendants().filter(|n| n.tag_name().name() == "c") {
        let f = sheet::child(c, "f");
        let v = sheet::child(c, "v");
        let mut t = c.attribute("t").unwrap_or("n").to_owned();
        let mut value = v.and_then(|v| v.text()).map(str::to_owned);
        if t == "s" {
            t = "str".into();
            value = value.map(|i| strings[i.parse::<usize>().unwrap()].clone());
        } else if t == "inlineStr" {
            t = "str".into();
            value = Some(c.descendants().filter(|n| n.tag_name().name() == "t").filter_map(|n| n.text()).collect());
        }
        if f.is_none() && v.is_none() && t != "str" {
            t = "blank".into();
        }
        let style: usize = c.attribute("s").map(|s| s.parse().unwrap()).unwrap_or(0);
        let mut cell = json!({"t": t, "v": value, "fmt": fmt(xfs.get(style).copied().unwrap_or(0))});
        if let Some(f) = f {
            cell["f"] = json!(f.text().unwrap_or(""));
        }
        cells.insert(c.attribute("r").unwrap().to_owned(), cell);
    }
    let hidden = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "row" && matches!(n.attribute("hidden"), Some("1" | "true")))
        .map(|n| n.attribute("r").unwrap().parse().unwrap())
        .collect();
    let mut names = pkg.names();
    names.sort();
    let tables = names
        .iter()
        .filter(|n| n.starts_with("xl/tables/table") && n.ends_with(".xml"))
        .map(|n| {
            let doc = sheet::document(pkg.part(n).unwrap()).unwrap();
            doc.descendants().filter(|x| x.tag_name().name() == "tableColumn").map(|x| x.attribute("name").unwrap().to_owned()).collect()
        })
        .collect();
    Saved { cells, hidden, tables }
}

fn blank_cell() -> Value {
    json!({"t": "blank", "v": null, "fmt": "#0"})
}

/// Formula text without the `_xlfn.` prefixes Excel's COM text leaves out.
fn formula(cell: &Value) -> Option<String> {
    cell.get("f").and_then(Value::as_str).map(|f| f.replace("_xlfn.", ""))
}

/// Observations of one format: key -> description of the difference to Excel, plus invariant breaks.
fn observe(case: &Value, kind: ArtifactKind) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let id = case["id"].as_str().unwrap();
    let family = case["family"].as_str().unwrap();
    let bytes = source(case, kind);
    let mut excel = BTreeMap::new();
    let mut invariants = BTreeMap::new();
    if case["ops"].is_null() {
        // An Excel option no product edit can express: listed, not skipped.
        excel.insert(format!("unsupported {id}"), format!("Excel applied {}, the product has no such edit", case["axes"]["option"]));
        return (excel, invariants);
    }
    let (output, counts) = match apply(&bytes, kind, changes(case)) {
        Ok(result) => result,
        Err(message) => {
            excel.insert(format!("excel {id} refused"), format!("Excel applied it, refused: {message}"));
            return (excel, invariants);
        }
    };
    let saved = read(&output);
    for (addr, expected) in case["excel"]["cells"].as_object().unwrap() {
        let actual = saved.cells.get(addr).cloned().unwrap_or_else(blank_cell);
        let mut parts = Vec::new();
        if !same_value(expected, &actual) {
            parts.push("value");
        }
        if family != "filter" && formula(expected) != formula(&actual) {
            parts.push("formula");
        }
        if family != "filter" && expected["fmt"] != actual["fmt"] {
            parts.push("format");
        }
        if !parts.is_empty() {
            // Sort, remove duplicates and text to columns move whole rows: one line per row keeps the list readable.
            let key = match family {
                "sort" | "dedup" | "ttc" => format!("excel {id} row {}", position(addr).0),
                _ => format!("excel {id} {addr}"),
            };
            let entry = excel.entry(key).or_insert_with(String::new);
            if !entry.is_empty() {
                entry.push_str("; ");
            }
            entry.push_str(&format!("{addr} {}: Excel {expected}, got {actual}", parts.join("+")));
        }
    }
    let expected_hidden: Vec<u32> = case["excel"]["hidden"].as_array().unwrap().iter().map(|r| r.as_u64().unwrap() as u32).collect();
    if saved.hidden != expected_hidden {
        excel.insert(format!("excel {id} hidden rows"), format!("Excel {expected_hidden:?}, got {:?}", saved.hidden));
    }
    if let Some(tables) = case["excel"].get("tables") {
        if *tables != json!(saved.tables) {
            excel.insert(format!("excel {id} table columns"), format!("Excel {tables}, got {:?}", saved.tables));
        }
    }
    // A value cell outside the edited range keeps its value.
    for addr in case["outside"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()) {
        let spec = &case["cells"][addr];
        let input = match spec["k"].as_str().unwrap() {
            "n" => json!({"t": "n", "v": spec["v"].to_string()}),
            "s" => json!({"t": "str", "v": spec["v"]}),
            other => panic!("outside cell {addr} of kind {other}"),
        };
        let actual = saved.cells.get(addr).cloned().unwrap_or_else(blank_cell);
        if !same_value(&input, &actual) {
            invariants.insert(format!("untouched {id} {addr}"), format!("input {input}, saved {actual}"));
        }
    }
    // The replace count the product reports equals the cells whose content it changed.
    if family == "replace" {
        let before = read(&bytes);
        let changed = before
            .cells
            .iter()
            .filter(|(addr, _)| addr.starts_with('A'))
            .filter(|(addr, cell)| {
                let after = saved.cells.get(*addr).cloned().unwrap_or_else(blank_cell);
                match formula(cell) {
                    Some(f) => formula(&after).as_deref() != Some(f.as_str()),
                    None => !same_value(cell, &after) || after.get("f").is_some(),
                }
            })
            .count() as u64;
        if counts != [changed] {
            invariants.insert(format!("count {id}"), format!("reported {counts:?}, changed {changed}"));
        }
    }
    // Opening the saved file again and editing an unrelated cell keeps every formula result.
    match apply(&output, kind, vec![vec![touch("18")]]) {
        Ok((again, _)) => {
            let repeated = read(&again);
            for (addr, cell) in saved.cells.iter().filter(|(_, c)| c.get("f").is_some()) {
                let next = repeated.cells.get(addr).cloned().unwrap_or_else(blank_cell);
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
    let mut comparisons = 0;
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        // Every input cell was read back from Excel's file before the edit; the formats it stored drive the source.
        for addr in case["cells"].as_object().unwrap().keys() {
            assert!(case["excel"]["input"].get(addr).is_some(), "{id}: no stored format for {addr}");
        }
        if !case["ops"].is_null() {
            comparisons += case["excel"]["cells"].as_object().unwrap().len();
        }
        let xlsx = observe(case, ArtifactKind::Xlsx);
        let xlsm = observe(case, ArtifactKind::Xlsm);
        if xlsx != xlsm {
            found.insert(format!("format {id}"), "XLSX and XLSM observations differ".to_owned());
        }
        found.extend(xlsx.0);
        found.extend(xlsx.1);
    }
    eprintln!("excel_data_tools: {} cases, {comparisons} cell comparisons per format", cases.len());
    found
}

#[test]
fn excel_data_tools_known_differences_only() {
    ratchet(&replay(), KNOWN, "excel_data_tools_known.txt");
}

#[test]
#[ignore = "Strict Excel equality and invariants for the data tools; open issues are listed in excel_data_tools_known.txt"]
fn excel_data_tools_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Every workbook the product saved after a case's edits, for the reopen comparison (excel_axes `reopen_compare`).
pub(super) fn products() -> Vec<super::excel_axes::Produced> {
    let mut out = Vec::new();
    for case in super::excel_axes::case_lines(CASES).iter().filter(|c| !c["ops"].is_null()) {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            if let Ok((saved, _)) = apply(&source(case, kind), kind, changes(case)) {
                out.push((case["id"].as_str().unwrap().to_owned(), kind, saved));
            }
        }
    }
    out
}
