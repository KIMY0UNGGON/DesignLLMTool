//! Replay docs/office/excel-sheets.jsonl: sheet structure and reference edits over crossed conditions, every expected
//! value measured in Excel by tests/excel-oracle/excel_sheets.py. No expected value is written by hand here.
//!
//! Each case's workbook (cells, defined names, tables, charts) is built from the case spec. Chart caches come from the
//! workbook Excel saved before the edit. The product's own calculation of the input is checked first (`setup`, one key per
//! family): formula caches are seeded there, so a formula the product does not calculate cannot pass. The product keeps the
//! cached result of formulas it does not calculate (3-D and structured references, sheet.rs `unsupported_reference`), so
//! the edit itself is replayed on the input with Excel's pre-edit caches, as in a file Excel saved: a kept cache then
//! differs exactly where the edit changed the result in Excel (bug 81). The saved result is compared with what Excel saved
//! after the same edit: sheet order and states, every cell's formula text, type and value, defined names, tables, and
//! chart series formulas with their caches.
//!
//! Invariants: `format` (XLSX and XLSM observations equal), `untouched` (for sheet and table edits, value cells outside
//! the edit keep their values), `repeat` (reopening and editing an unrelated cell keeps every formula result), and
//! `changed` (for table edits, every formula cell the edit rewrote is reported in changed_ids, the engine side of bug 42).
//!
//! The default test is an exact ratchet over `excel_sheets_known.txt`; the ignored strict test lists every difference.
use super::excel_axes::{empty, engine_open, position, ratchet, same_value, saved, source};
use super::*;

const CASES: &str = include_str!("../../../../../docs/office/excel-sheets.jsonl");
const KNOWN: &str = include_str!("excel_sheets_known.txt");
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const XDR_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const TOUCH: &str = "AZ999";

fn text(xml: &str) -> String {
    designllm_package::xml::escape_text(xml).unwrap()
}

fn add_rel(pkg: &mut Package, owner: &str, id: &str, kind: &str, target: &str) {
    let path = opc::rels_part_for(owner);
    let rel = format!(r#"<Relationship Id="{id}" Type="{R_NS}/{kind}" Target="{target}"/>"#);
    let xml = match pkg.part(&path) {
        Ok(bytes) => String::from_utf8(bytes.to_vec()).unwrap().replace("</Relationships>", &format!("{rel}</Relationships>")),
        Err(_) => format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rel}</Relationships>"#),
    };
    pkg.set_part(&path, xml.into_bytes()).unwrap();
}

fn add_override(pkg: &mut Package, part: &str, content_type: &str) {
    let path = "[Content_Types].xml";
    let xml = String::from_utf8(pkg.part(path).unwrap().to_vec()).unwrap();
    let xml = xml.replace("</Types>", &format!(r#"<Override PartName="/{part}" ContentType="{content_type}"/></Types>"#));
    pkg.set_part(path, xml.into_bytes()).unwrap();
}

fn append_to_sheet(pkg: &mut Package, part: &str, xml: &str) {
    let sheet = String::from_utf8(pkg.part(part).unwrap().to_vec()).unwrap();
    pkg.set_part(part, sheet.replace("</worksheet>", &format!("{xml}</worksheet>")).into_bytes()).unwrap();
}

/// The case's workbook: cells from `source`, then defined names, tables and charts as Excel stored them before the edit.
/// With `excel_caches`, every formula's cached result is the one Excel saved before the edit instead of the seed.
fn build(case: &Value, kind: ArtifactKind, excel_caches: bool) -> Vec<u8> {
    let (bytes, names) = source(case, kind);
    let mut pkg = Package::open(&bytes).unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let part_of = |sheet: &str| parts[names.iter().position(|n| n == sheet).unwrap()].clone();
    if excel_caches {
        for (key, cell) in case["excel"]["before"]["cells"].as_object().unwrap() {
            let Some(formula) = cell.get("f").and_then(Value::as_str) else { continue };
            let (sheet, addr) = key.rsplit_once('!').unwrap();
            let part = part_of(sheet);
            let xml = String::from_utf8(pkg.part(&part).unwrap().to_vec()).unwrap();
            let seeded = format!(r#"<c r="{addr}"><f>{}</f><v>-987654321</v></c>"#, text(formula));
            assert!(xml.contains(&seeded), "{key}: seeded formula cell not found");
            let t = match cell["t"].as_str().unwrap() { "n" => String::new(), t => format!(r#" t="{t}""#) };
            let cached = format!(r#"<c r="{addr}"{t}><f>{}</f><v>{}</v></c>"#, text(formula), text(cell["v"].as_str().unwrap_or("")));
            pkg.set_part(&part, xml.replacen(&seeded, &cached, 1).into_bytes()).unwrap();
        }
    }
    let defined = case["names"].as_object().unwrap();
    if !defined.is_empty() {
        let list: String = defined.iter().map(|(n, f)| format!(r#"<definedName name="{n}">{}</definedName>"#, text(f.as_str().unwrap()))).collect();
        let book = String::from_utf8(pkg.part("xl/workbook.xml").unwrap().to_vec()).unwrap();
        let book = if book.contains("<definedNames/>") {
            book.replacen("<definedNames/>", &format!("<definedNames>{list}</definedNames>"), 1)
        } else if book.contains("<definedNames>") {
            book.replacen("<definedNames>", &format!("<definedNames>{list}"), 1)
        } else {
            book.replacen("</sheets>", &format!("</sheets><definedNames>{list}</definedNames>"), 1)
        };
        pkg.set_part("xl/workbook.xml", book.into_bytes()).unwrap();
    }
    // Drawings go before table parts in a worksheet, so charts are appended first.
    for (n, chart) in case["charts"].as_array().unwrap().iter().enumerate() {
        let n = n + 1;
        let sheet = chart["sheet"].as_str().unwrap();
        let part = part_of(sheet);
        let caches = case["excel"]["before"]["charts"][sheet].as_array().unwrap();
        let mut series = String::new();
        for (i, f) in chart["series"].as_array().unwrap().iter().enumerate() {
            let cache = &caches[i]["cache"];
            let pts: String = cache["pts"].as_array().unwrap().iter()
                .map(|p| format!(r#"<c:pt idx="{}"><c:v>{}</c:v></c:pt>"#, p[0], p[1].as_str().unwrap())).collect();
            series.push_str(&format!(
                r#"<c:ser><c:idx val="{i}"/><c:order val="{i}"/><c:val><c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{}"/>{pts}</c:numCache></c:numRef></c:val></c:ser>"#,
                text(f.as_str().unwrap()), cache["count"]));
        }
        let chart_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}"><c:chart><c:autoTitleDeleted val="1"/><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series}<c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>"#);
        let drawing_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><xdr:wsDr xmlns:xdr="{XDR_NS}" xmlns:a="{A_NS}"><xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>10</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>15</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart {n}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{C_NS}"><c:chart xmlns:c="{C_NS}" xmlns:r="{R_NS}" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#);
        let (drawing, chart_part) = (format!("xl/drawings/drawing{n}.xml"), format!("xl/charts/chart{n}.xml"));
        pkg.set_part(&chart_part, chart_xml.into_bytes()).unwrap();
        pkg.set_part(&drawing, drawing_xml.into_bytes()).unwrap();
        add_rel(&mut pkg, &drawing, "rId1", "chart", &format!("../charts/chart{n}.xml"));
        add_rel(&mut pkg, &part, &format!("rIdD{n}"), "drawing", &format!("../drawings/drawing{n}.xml"));
        add_override(&mut pkg, &drawing, "application/vnd.openxmlformats-officedocument.drawing+xml");
        add_override(&mut pkg, &chart_part, "application/vnd.openxmlformats-officedocument.drawingml.chart+xml");
        append_to_sheet(&mut pkg, &part, &format!(r#"<drawing xmlns:r="{R_NS}" r:id="rIdD{n}"/>"#));
    }
    for (n, table) in case["tables"].as_array().unwrap().iter().enumerate() {
        let n = n + 1;
        let sheet = table["sheet"].as_str().unwrap();
        let reference = table["ref"].as_str().unwrap();
        let (first, last) = reference.split_once(':').unwrap();
        let ((row, c1), (_, c2)) = (position(first), position(last));
        let calc = table["calc"].as_object().unwrap();
        let mut columns = String::new();
        for (i, c) in (c1..=c2).enumerate() {
            let header = case["sheets"][sheet][format!("{}{row}", number_to_column(c as i32).unwrap())].as_str().unwrap();
            let formula = calc.get(header).map(|f| format!("<calculatedColumnFormula>{}</calculatedColumnFormula>", text(f["xml"].as_str().unwrap()))).unwrap_or_default();
            columns.push_str(&format!(r#"<tableColumn id="{}" name="{}">{formula}</tableColumn>"#, i + 1, text(header)));
        }
        let name = table["name"].as_str().unwrap();
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><table xmlns="{NS}" id="{n}" name="{name}" displayName="{name}" ref="{reference}" totalsRowShown="0"><autoFilter ref="{reference}"/><tableColumns count="{}">{columns}</tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#,
            c2 - c1 + 1);
        let path = format!("xl/tables/table{n}.xml");
        let part = part_of(sheet);
        pkg.set_part(&path, xml.into_bytes()).unwrap();
        add_rel(&mut pkg, &part, &format!("rIdT{n}"), "table", &format!("../tables/table{n}.xml"));
        add_override(&mut pkg, &path, "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml");
        append_to_sheet(&mut pkg, &part, &format!(r#"<tableParts count="1"><tablePart xmlns:r="{R_NS}" r:id="rIdT{n}"/></tableParts>"#));
    }
    pkg.encode().unwrap()
}

fn column_index(letters: &str) -> u32 {
    position(&format!("{letters}1")).1
}

/// The product operations for the case's edit, tracking the sheet order the way Excel's edit changes it.
fn operations(case: &Value) -> Vec<Operation> {
    let mut order: Vec<String> = case["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect();
    let index = |order: &[String], name: &str| (order.iter().position(|n| n == name).unwrap() + 1).to_string();
    let office = |object_id: String, edit: OfficeEdit| Operation::EditOfficeObject { object_id, edit };
    let mut ops = Vec::new();
    for op in case["ops"].as_array().unwrap() {
        let s = |key: &str| op[key].as_str().unwrap().to_owned();
        let n = |key: &str| op[key].as_u64().unwrap() as u32;
        match op["op"].as_str().unwrap() {
            "delete_sheet" => {
                ops.push(Operation::RemovePage { page_id: index(&order, &s("sheet")) });
                order.retain(|x| *x != s("sheet"));
            }
            "insert_sheet" => {
                let page = Page { id: s("name"), size: Size { width: 0, height: 0 }, nodes: Vec::new(), notes: String::new(), name: Some(s("name")), role: None };
                ops.push(Operation::InsertPage { index: n("at"), page });
                order.insert(n("at") as usize, s("name"));
            }
            "rename_sheet" => {
                let i = index(&order, &s("sheet"));
                ops.push(Operation::RenamePage { page_id: i.clone(), name: Some(s("name")) });
                order[i.parse::<usize>().unwrap() - 1] = s("name");
            }
            "hide_sheet" => ops.push(office(index(&order, &s("sheet")), OfficeEdit::SetSheetVisibility { visible: false })),
            "set" => ops.push(Operation::SetText { node_id: format!("{}!{}", index(&order, &s("sheet")), s("cell")), text: s("text") }),
            "insert_rows" => ops.push(office(index(&order, &s("sheet")), OfficeEdit::InsertRows { row: n("row") - 1, count: n("count"), above: false })),
            "delete_rows" => ops.push(office(index(&order, &s("sheet")), OfficeEdit::DeleteRows { row: n("row") - 1, count: n("count") })),
            "insert_columns" => ops.push(office(index(&order, &s("sheet")), OfficeEdit::InsertColumns { column: column_index(&s("column")) - 1, count: n("count") })),
            "delete_columns" => ops.push(office(index(&order, &s("sheet")), OfficeEdit::DeleteColumns { column: column_index(&s("column")) - 1, count: n("count") })),
            "copy" => {
                let mode = match s("mode").as_str() { "all" => CopyMode::All, "values" => CopyMode::Values, m => panic!("copy mode {m}") };
                ops.push(office(index(&order, &s("sheet")), OfficeEdit::CopyRange { from: s("from"), to: s("to"), mode }));
            }
            "replace" => {
                let options = FindOptions { entire_cell: op["whole"].as_bool().unwrap(), ..FindOptions::default() };
                ops.push(office(index(&order, &s("sheet")), OfficeEdit::ReplaceText { range: None, find: s("find"), replace: s("replace"), options }));
            }
            "rename_table" => ops.push(office("1".into(), OfficeEdit::RenameTable { name: s("name"), new_name: s("new") })),
            other => panic!("unknown op {other}"),
        }
    }
    ops
}

fn run_case(case: &Value, kind: ArtifactKind) -> Result<(Vec<u8>, Vec<String>), String> {
    let bytes = build(case, kind, true);
    let ops = case["ops"].as_array().unwrap();
    if let [op] = ops.as_slice() {
        if op["op"] == "move_sheet" {
            let from = case["order"].as_array().unwrap().iter().position(|name| name == &op["sheet"]).unwrap();
            let to = op["to"].as_u64().unwrap() as usize;
            let assets = Assets::default();
            let ctx = EngineContext { assets: &assets, renderer: &Renderer };
            let book = engine_open(&bytes, kind, &assets);
            let prepared = WorkbookEngine.prepare_sheet_move(&book, from, to, &ctx).map_err(|e| e.message)?;
            return Ok((WorkbookEngine.encode_native(&prepared.artifact, &ctx).unwrap().bytes, prepared.changed_ids));
        }
    }
    run_ops(&bytes, kind, operations(case))
}

/// Ok((saved bytes, changed ids)) or Err(refusal text).
fn run_ops(bytes: &[u8], kind: ArtifactKind, ops: Vec<Operation>) -> Result<(Vec<u8>, Vec<String>), String> {
    let assets = Assets::default();
    let ctx = EngineContext { assets: &assets, renderer: &Renderer };
    let book = engine_open(bytes, kind, &assets);
    let prepared = builtin_formats::with_locale("ko-KR", || WorkbookEngine.prepare_change(&book, &ops, &ctx)).map_err(|e| e.message)?;
    Ok((WorkbookEngine.encode_native(&prepared.artifact, &ctx).unwrap().bytes, prepared.changed_ids))
}

fn rels(pkg: &Package, owner: &str) -> Vec<(String, String)> {
    let Ok(bytes) = pkg.part(&opc::rels_part_for(owner)) else { return Vec::new() };
    opc::parse_rels(bytes).unwrap().into_iter().filter(|r| !r.external)
        .map(|r| (r.rel_type.rsplit('/').next().unwrap().to_owned(), opc::resolve_target(owner, &r.target).unwrap()))
        .collect()
}

/// Everything compared, in the shape excel_sheets.py records it.
fn snapshot(bytes: &[u8]) -> Value {
    let pkg = Package::open(bytes).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let mut order = Vec::new();
    let mut states = serde_json::Map::new();
    for tab in book.descendants().filter(|n| n.has_tag_name((NS, "sheet"))) {
        let name = tab.attribute("name").unwrap().to_owned();
        states.insert(name.clone(), json!(tab.attribute("state").unwrap_or("visible")));
        order.push(name);
    }
    let mut names = serde_json::Map::new();
    for dn in book.descendants().filter(|n| n.has_tag_name((NS, "definedName"))) {
        let name = dn.attribute("name").unwrap();
        if !name.starts_with("_xlnm.") {
            let key = format!("{name}{}", dn.attribute("localSheetId").map(|s| format!("@{s}")).unwrap_or_default());
            names.insert(key, json!(dn.text().unwrap_or("")));
        }
    }
    let mut tables = serde_json::Map::new();
    let mut charts = serde_json::Map::new();
    for (name, part) in order.iter().zip(sheet::parts(&pkg).unwrap()) {
        for (kind, target) in rels(&pkg, &part) {
            if kind == "table" {
                let doc = sheet::document(pkg.part(&target).unwrap()).unwrap();
                let root = doc.root_element();
                let cols: Vec<_> = root.descendants().filter(|n| n.has_tag_name((NS, "tableColumn"))).collect();
                let calc: serde_json::Map<String, Value> = cols.iter()
                    .filter_map(|c| sheet::child(*c, "calculatedColumnFormula").map(|f| (c.attribute("name").unwrap().to_owned(), json!(f.text().unwrap_or("")))))
                    .collect();
                tables.insert(root.attribute("displayName").unwrap().to_owned(), json!({
                    "sheet": name, "ref": root.attribute("ref"),
                    "columns": cols.iter().map(|c| c.attribute("name").unwrap()).collect::<Vec<_>>(), "calc": calc,
                }));
            } else if kind == "drawing" {
                let mut series = Vec::new();
                for (ckind, chart) in rels(&pkg, &target) {
                    if ckind != "chart" { continue; }
                    let doc = sheet::document(pkg.part(&chart).unwrap()).unwrap();
                    for ser in doc.descendants().filter(|n| n.has_tag_name((C_NS, "ser"))) {
                        let val = ser.children().find(|n| n.has_tag_name((C_NS, "val")));
                        let num_ref = val.and_then(|v| v.children().find(|n| n.has_tag_name((C_NS, "numRef"))));
                        let mut entry = json!({"f": null, "cache": null});
                        if let Some(r) = num_ref {
                            entry["f"] = json!(r.children().find(|n| n.has_tag_name((C_NS, "f"))).and_then(|f| f.text()));
                            if let Some(cache) = r.children().find(|n| n.has_tag_name((C_NS, "numCache"))) {
                                let mut pts: Vec<(u64, String)> = cache.children().filter(|n| n.has_tag_name((C_NS, "pt")))
                                    .map(|p| (p.attribute("idx").unwrap().parse().unwrap(),
                                              p.children().find(|n| n.has_tag_name((C_NS, "v"))).and_then(|v| v.text()).unwrap_or("").to_owned()))
                                    .collect();
                                pts.sort();
                                let count = cache.children().find(|n| n.has_tag_name((C_NS, "ptCount"))).and_then(|c| c.attribute("val")).map(|v| v.parse::<u64>().unwrap());
                                entry["cache"] = json!({"count": count, "pts": pts.into_iter().map(|(i, v)| json!([i, v])).collect::<Vec<_>>()});
                            }
                        } else if let Some(lit) = val.and_then(|v| v.children().find(|n| n.has_tag_name((C_NS, "numLit")))) {
                            entry["literal"] = json!(lit.children().filter(|n| n.has_tag_name((C_NS, "pt")))
                                .map(|p| json!([p.attribute("idx").unwrap().parse::<u64>().unwrap(), p.children().find(|n| n.has_tag_name((C_NS, "v"))).and_then(|v| v.text())]))
                                .collect::<Vec<_>>());
                        }
                        series.push(entry);
                    }
                }
                charts.insert(name.clone(), json!(series));
            }
        }
    }
    let cells: serde_json::Map<String, Value> = saved(bytes, &order).into_iter().collect();
    json!({"order": order, "states": states, "cells": cells, "names": names, "tables": tables, "charts": charts})
}

fn same_cell(excel: &Value, actual: &Value) -> bool {
    if let Some(f) = excel.get("f") {
        // A shared-formula child has no text of its own; COM reported its formula.
        let want = if excel.get("shared").is_some() { &excel["cf"] } else { f };
        if actual.get("f") != Some(want) {
            return false;
        }
    } else if actual.get("f").is_some() {
        return false;
    }
    same_value(excel, actual)
}

fn same_series(excel: &Value, actual: &Value) -> bool {
    let pts = |v: &Value| v["cache"]["pts"].as_array().cloned().unwrap_or_default();
    excel["f"] == actual["f"] && excel["cache"]["count"] == actual["cache"]["count"] && excel.get("literal") == actual.get("literal") && {
        let (a, b) = (pts(excel), pts(actual));
        a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x[0] == y[0] && same_value(&json!({"t": "n", "v": x[1]}), &json!({"t": "n", "v": y[1]})))
    }
}

/// Excel's saved state against the product's: key -> description, for every difference.
fn compare(prefix: &str, excel: &Value, actual: &Value, out: &mut BTreeMap<String, String>) {
    for key in ["order", "states"] {
        if excel[key] != actual[key] {
            out.insert(format!("{prefix} {key}"), format!("Excel {}, got {}", excel[key], actual[key]));
        }
    }
    let (ec, ac) = (excel["cells"].as_object().unwrap(), actual["cells"].as_object().unwrap());
    for addr in ec.keys().chain(ac.keys()).collect::<BTreeSet<_>>() {
        let (e, a) = (ec.get(addr).cloned().unwrap_or_else(empty), ac.get(addr).cloned().unwrap_or_else(empty));
        if !same_cell(&e, &a) {
            out.insert(format!("{prefix} {addr}"), format!("Excel {e}, got {a}"));
        }
    }
    for key in ["names", "tables"] {
        let (e, a) = (excel[key].as_object().unwrap(), actual[key].as_object().unwrap());
        for name in e.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
            if e.get(name) != a.get(name) {
                out.insert(format!("{prefix} {key} {name}"), format!("Excel {}, got {}", e.get(name).unwrap_or(&Value::Null), a.get(name).unwrap_or(&Value::Null)));
            }
        }
    }
    let (e, a) = (excel["charts"].as_object().unwrap(), actual["charts"].as_object().unwrap());
    for sheet in e.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
        let none = Vec::new();
        let (es, as_) = (e.get(sheet).and_then(Value::as_array).unwrap_or(&none), a.get(sheet).and_then(Value::as_array).unwrap_or(&none));
        for i in 0..es.len().max(as_.len()) {
            let (x, y) = (es.get(i).cloned().unwrap_or(Value::Null), as_.get(i).cloned().unwrap_or(Value::Null));
            if !same_series(&x, &y) {
                out.insert(format!("{prefix} chart {sheet} {i}"), format!("Excel {x}, got {y}"));
            }
        }
    }
}

type Observed = (BTreeMap<String, String>, BTreeMap<String, String>, BTreeMap<String, String>);

/// (Excel differences, setup differences, invariant breaks) of one format.
fn observe(case: &Value, kind: ArtifactKind) -> Observed {
    let id = case["id"].as_str().unwrap();
    let family = case["family"].as_str().unwrap();
    let seeded = build(case, kind, false);
    let (mut excel, mut setup, mut invariants) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    // The product's own calculation of the input, before any edit, against Excel's (one key per family: same input).
    match run_ops(&seeded, kind, vec![Operation::SetText { node_id: format!("1!{TOUCH}"), text: "17".into() }]) {
        Ok((before, _)) => {
            let mut found = BTreeMap::new();
            let mut actual = snapshot(&before);
            actual["cells"].as_object_mut().unwrap().remove(&format!("{}!{TOUCH}", case["order"][0].as_str().unwrap()));
            compare(&format!("setup {family}"), &case["excel"]["before"], &actual, &mut found);
            setup.extend(found);
        }
        Err(message) => {
            setup.insert(format!("setup {family}"), format!("touch refused: {message}"));
        }
    }
    let result = run_case(case, kind);
    let (output, changed) = match (result, case["excel"].get("error")) {
        (Err(message), None) => {
            excel.insert(format!("excel {id} refused"), format!("Excel applied it, refused: {message}"));
            return (excel, setup, invariants);
        }
        (Err(_), Some(_)) => return (excel, setup, invariants),
        (Ok(_), Some(error)) => {
            excel.insert(format!("excel {id} accepted"), format!("Excel refused it ({error}), the product applied it"));
            return (excel, setup, invariants);
        }
        (Ok(done), None) => done,
    };
    let actual = snapshot(&output);
    compare(&format!("excel {id}"), &case["excel"]["after"], &actual, &mut excel);
    let cells = actual["cells"].as_object().unwrap();
    let order: Vec<String> = actual["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect();
    if matches!(family, "sheets" | "table") {
        // A value cell outside the edit keeps its value (renamed sheets are followed, deleted ones skipped).
        let mut renamed: BTreeMap<String, String> = BTreeMap::new();
        let mut affected: BTreeSet<String> = BTreeSet::new();
        let mut finds: Vec<String> = Vec::new();
        for op in case["ops"].as_array().unwrap() {
            match op["op"].as_str().unwrap() {
                "rename_sheet" => { renamed.insert(op["sheet"].as_str().unwrap().into(), op["name"].as_str().unwrap().into()); }
                "set" => { affected.insert(format!("{}!{}", op["sheet"].as_str().unwrap(), op["cell"].as_str().unwrap())); }
                "replace" => finds.push(op["find"].as_str().unwrap().to_lowercase()),
                _ => {}
            }
        }
        for (sheet, sheet_cells) in case["sheets"].as_object().unwrap() {
            let now = renamed.get(sheet).cloned().unwrap_or_else(|| sheet.clone());
            if !order.contains(&now) { continue; }
            for (addr, value) in sheet_cells.as_object().unwrap() {
                let expected = match value {
                    Value::Number(n) => json!({"t": "n", "v": n.to_string()}),
                    Value::String(s) if s.starts_with('=') => continue,
                    Value::String(s) if finds.iter().any(|f| s.to_lowercase().contains(f)) => continue,
                    Value::String(s) => json!({"t": "str", "v": s}),
                    _ => unreachable!(),
                };
                if affected.contains(&format!("{sheet}!{addr}")) { continue; }
                let got = cells.get(&format!("{now}!{addr}")).cloned().unwrap_or_else(empty);
                if !same_value(&expected, &got) {
                    invariants.insert(format!("untouched {id} {now}!{addr}"), format!("input {expected}, saved {got}"));
                }
            }
        }
    }
    if family == "table" {
        // Every formula cell whose text the edit rewrote is reported as changed (what reservations are checked against).
        let reported: BTreeSet<&str> = changed.iter().map(String::as_str).collect();
        for (sheet, sheet_cells) in case["sheets"].as_object().unwrap() {
            let Some(i) = order.iter().position(|n| n == sheet) else { continue };
            for (addr, value) in sheet_cells.as_object().unwrap() {
                let Some(formula) = value.as_str().and_then(|s| s.strip_prefix('=')) else { continue };
                let now = cells.get(&format!("{sheet}!{addr}")).and_then(|c| c.get("f")).and_then(Value::as_str);
                let node = format!("{}!{addr}", i + 1);
                if now.is_some_and(|f| f != formula) && !reported.contains(node.as_str()) && !reported.contains(format!("{}", i + 1).as_str()) {
                    invariants.insert(format!("changed {id} {sheet}!{addr}"), format!("formula became {now:?}, changed_ids {changed:?}"));
                }
            }
        }
    }
    // Opening the saved file again and editing an unrelated cell keeps every formula result.
    let states = actual["states"].as_object().unwrap();
    let visible = order.iter().position(|n| states[n] == "visible").unwrap() + 1;
    match run_ops(&output, kind, vec![Operation::SetText { node_id: format!("{visible}!{TOUCH}"), text: "18".into() }]) {
        Ok((again, _)) => {
            let repeated = snapshot(&again);
            let next_cells = repeated["cells"].as_object().unwrap();
            for (addr, cell) in cells.iter().filter(|(_, c)| c.get("f").is_some()) {
                let next = next_cells.get(addr).cloned().unwrap_or_else(empty);
                if !same_value(cell, &next) {
                    invariants.insert(format!("repeat {id} {addr}"), format!("first {cell}, again {next}"));
                }
            }
        }
        Err(message) => {
            invariants.insert(format!("repeat {id}"), format!("reopen and edit refused: {message}"));
        }
    }
    (excel, setup, invariants)
}

fn replay() -> BTreeMap<String, String> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let mut found = BTreeMap::new();
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        // The oracle refused to record a workbook Excel saved differently from the spec; recheck the order it measured.
        assert_eq!(case["excel"]["before"]["order"], case["order"], "{id}: measured sheet order differs from the spec");
        let xlsx = observe(case, ArtifactKind::Xlsx);
        let xlsm = observe(case, ArtifactKind::Xlsm);
        if xlsx != xlsm {
            found.insert(format!("format {id}"), "XLSX and XLSM observations differ".to_owned());
        }
        found.extend(xlsx.0);
        found.extend(xlsx.1);
        found.extend(xlsx.2);
    }
    found
}

#[test]
fn excel_sheets_known_differences_only() {
    ratchet(&replay(), KNOWN, "excel_sheets_known.txt");
}

#[test]
#[ignore = "Strict Excel equality and invariants for sheet structure and references; open issues are listed in excel_sheets_known.txt"]
fn excel_sheets_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Every workbook the product saved after a case's edit, for the reopen comparison (excel_axes `reopen_compare`).
pub(super) fn products() -> Vec<super::excel_axes::Produced> {
    let mut out = Vec::new();
    for case in super::excel_axes::case_lines(CASES) {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            if let Ok((saved, _)) = run_case(&case, kind) {
                out.push((case["id"].as_str().unwrap().to_owned(), kind, saved));
            }
        }
    }
    out
}

#[test]
fn adjacent_moves_keep_direction_and_ambiguous_permutations_are_refused() {
    let cases = super::excel_axes::case_lines(CASES);
    for id in ["sheets/move/Pre/1", "sheets/move/Start/0"] {
        let case = cases.iter().find(|c| c["id"] == id).unwrap();
        let actual = snapshot(&run_case(case, ArtifactKind::Xlsx).unwrap().0);
        assert_eq!(actual["cells"]["Check!A12"], case["excel"]["after"]["cells"]["Check!A12"]);
        let order = Operation::ReorderPages { page_ids: ["2", "1", "3", "4", "5"].map(String::from).to_vec() };
        let bytes = build(case, ArtifactKind::Xlsx, true);
        assert!(run_ops(&bytes, ArtifactKind::Xlsx, vec![order]).unwrap_err().contains("3-D"));
    }
}

#[test]
fn deleting_each_sheet_refreshes_the_span_dependents_and_only_the_deleted_chart_series() {
    for case in super::excel_axes::case_lines(CASES).iter().filter(|c| matches!(c["id"].as_str(),
        Some("sheets/delete/Start" | "sheets/delete/O'Brien" | "sheets/delete/End"))) {
        let actual = snapshot(&run_case(case, ArtifactKind::Xlsx).unwrap().0);
        let excel = &case["excel"]["after"];
        for cell in ["Check!A1", "Check!A8", "Check!A9", "Check!A11", "End!B1"] {
            assert_eq!(actual["cells"][cell], excel["cells"][cell], "{cell}");
        }
        let series = actual["charts"]["Check"].as_array().unwrap();
        assert_eq!(series.len(), 2);
        for (i, entry) in series.iter().enumerate() {
            assert!(same_series(&excel["charts"]["Check"][i], entry));
        }
    }
}
