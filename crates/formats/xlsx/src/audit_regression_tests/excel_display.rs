//! Replay docs/office/excel-display.jsonl: cell display under number formats, typed input, conditional formats, AutoFill
//! and defined names under crossed conditions. Every expected value was measured in Excel by
//! tests/excel-oracle/excel_display.py, which also wrote each case's workbook parts (`parts`) and the product edit (`ops`,
//! `Operation` JSON, one inner list per change). No expected value is written by hand here.
//!
//! Compared per family:
//! - `display`: the view's `display` of every cell against Excel's Range.Text (wide column). Path `file` has the format in
//!   the file, path `op` sets the custom codes with CellFormat.
//! - `input`: after SetText (`single`: one change per entry, `batch`: one change), the saved type and value, the number
//!   format and quote prefix, and the view's `display`, against what Excel saved and showed after Range.Formula.
//! - `cf`: the rule the product writes with AddConditionalFormat against the rule Excel saved for the same input, both as
//!   the product's own view of each and as normalized XML. Excel's per-cell evaluation is in the file but the evaluator
//!   (designllm-workbook-render) is not reachable from this crate, so each case lists `unsupported ... evaluation`.
//! - `autofill`: each destination cell's saved type, value, number format, formula text and display.
//! - `names`: formula text and result of every formula cell, and the saved defined names.
//!
//! Invariants: `format` (XLSX and XLSM observations are equal), `untouched` (value cells outside the edit keep their
//! value), `repeat` (reopening the saved file and editing an unrelated cell keeps every observation).
//!
//! A difference key names the fields that differ, so a regression in another field of a listed cell is new. The default
//! test is a ratchet over `excel_display_known.txt` (see `excel_axes::ratchet`).
use super::excel_axes::{engine_open, position, ratchet, same_value};
use super::*;

const CASES: &str = include_str!("../../../../../docs/office/excel-display.jsonl");
const KNOWN: &str = include_str!("excel_display_known.txt");
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
/// An unrelated cell, outside every case's cells.
const FAR: &str = "1!AZ99";

fn far(text: &str) -> Operation {
    Operation::SetText { node_id: FAR.into(), text: text.into() }
}

fn order(case: &Value) -> Vec<String> {
    case["order"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).collect()
}

/// The case's workbook: its sheets in `order`, the oracle's sheet and styles parts, the date system and (when `names`) its
/// defined names. `sheets` replaces sheet parts by name.
fn source(case: &Value, kind: ArtifactKind, sheets: &BTreeMap<String, String>, styles: &str, names: bool) -> Vec<u8> {
    let names_order = order(case);
    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", &names_order[0]).unwrap();
    for name in &names_order[1..] {
        model.add_sheet(name).unwrap();
    }
    let mut bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    if kind == ArtifactKind::Xlsm {
        bytes = sheet::macro_enabled_blank(&bytes).unwrap();
    }
    let mut pkg = Package::open(&bytes).unwrap();
    let mut book = String::from_utf8(pkg.part("xl/workbook.xml").unwrap().to_vec()).unwrap();
    if case["date1904"] == json!(true) {
        let doc = sheet::document(book.as_bytes()).unwrap();
        let root = doc.root_element();
        let edit = match sheet::child(root, "workbookPr") {
            Some(node) => designllm_package::xml::set_attribute(book.as_bytes(), &node.range(), "date1904", "1").unwrap(),
            None => designllm_package::xml::insert_child(book.as_bytes(), &root.range(), root.children().find(|n| n.is_element()).map(|n| n.range().start), &format!(r#"<workbookPr xmlns="{NS}" date1904="1"/>"#)).unwrap(),
        };
        book = String::from_utf8(designllm_package::xml::apply_checked(book.as_bytes(), vec![edit]).unwrap()).unwrap();
    }
    if names && !case["names"].as_array().unwrap().is_empty() {
        let defined: String = case["names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                let scope = n["scope"].as_u64().map(|s| format!(r#" localSheetId="{s}""#)).unwrap_or_default();
                format!(r#"<definedName name="{}"{scope}>{}</definedName>"#, n["name"].as_str().unwrap(), escape(n["text"].as_str().unwrap()))
            })
            .collect();
        // The blank workbook has an empty `definedNames`.
        assert!(!book.contains("<definedName "), "the blank workbook already has defined names");
        let at = book.find("</definedNames>").expect("blank definedNames");
        book.insert_str(at, &defined);
    }
    pkg.set_part("xl/workbook.xml", book.into_bytes()).unwrap();
    pkg.set_part("xl/styles.xml", styles.as_bytes().to_vec()).unwrap();
    for (name, part) in names_order.iter().zip(sheet::parts(&pkg).unwrap()) {
        pkg.set_part(&part, sheets[name].as_bytes().to_vec()).unwrap();
    }
    pkg.encode().unwrap()
}

fn escape(text: &str) -> String {
    super::excel_axes::escape(text)
}

fn case_sheets(case: &Value) -> BTreeMap<String, String> {
    case["parts"]["sheets"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect()
}

fn changes(case: &Value) -> Vec<Vec<Operation>> {
    case["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change.as_array().unwrap().iter().map(|op| serde_json::from_value(op.clone()).unwrap()).collect())
        .collect()
}

/// Applies the changes in turn: the final artifact and its saved bytes, and the refusals (change index, message). A refused
/// change leaves the workbook as it was and the next change still runs.
fn apply(bytes: &[u8], kind: ArtifactKind, changes: Vec<Vec<Operation>>) -> (Artifact, Vec<u8>, Vec<(usize, String)>) {
    let assets = Assets::default();
    let ctx = EngineContext { assets: &assets, renderer: &Renderer };
    let mut book = engine_open(bytes, kind, &assets);
    let mut refused = Vec::new();
    for (i, ops) in changes.into_iter().enumerate() {
        match WorkbookEngine.prepare_change(&book, &ops, &ctx) {
            Ok(prepared) => book = prepared.artifact,
            Err(e) => refused.push((i, e.message)),
        }
    }
    let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap().bytes;
    (book, saved, refused)
}

fn view(artifact: &Artifact) -> &[Worksheet] {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets,
        _ => panic!("not a workbook"),
    }
}

fn shown(sheets: &[Worksheet], index: usize, addr: &str) -> (String, String) {
    sheets[index].cells.get(addr).map(|c| (c.display.clone(), c.input.clone())).unwrap_or_default()
}

/// Saved cells per sheet index: addr -> {t, v, f?, fmt, quote}, the way the oracle reads Excel's file. `fmt` is the custom
/// code of the cell's number format, or `#id` for a built-in id the file does not define.
fn saved_cells(bytes: &[u8]) -> Vec<BTreeMap<String, Value>> {
    let pkg = Package::open(bytes).unwrap();
    let strings: Vec<String> = pkg
        .part("xl/sharedStrings.xml")
        .ok()
        .map(|xml| {
            let doc = sheet::document(xml).unwrap();
            doc.root_element()
                .children()
                .filter(|n| n.tag_name().name() == "si")
                .map(|si| {
                    let direct = si.children().filter(|n| n.tag_name().name() == "t");
                    let runs = si.children().filter(|n| n.tag_name().name() == "r").filter_map(|r| r.children().find(|n| n.tag_name().name() == "t"));
                    direct.chain(runs).filter_map(|n| n.text()).collect()
                })
                .collect()
        })
        .unwrap_or_default();
    let styles = pkg.part("xl/styles.xml").unwrap();
    let doc = sheet::document(styles).unwrap();
    let root = doc.root_element();
    let codes: BTreeMap<String, String> = root
        .descendants()
        .filter(|n| n.tag_name().name() == "numFmt")
        .map(|n| (n.attribute("numFmtId").unwrap().to_owned(), n.attribute("formatCode").unwrap().to_owned()))
        .collect();
    let xfs: Vec<(String, bool)> = sheet::child(root, "cellXfs")
        .map(|x| {
            x.children()
                .filter(|n| n.is_element())
                .map(|n| {
                    let id = n.attribute("numFmtId").unwrap_or("0");
                    (codes.get(id).cloned().unwrap_or_else(|| format!("#{id}")), matches!(n.attribute("quotePrefix"), Some("1" | "true")))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for part in sheet::parts(&pkg).unwrap() {
        let xml = pkg.part(&part).unwrap();
        let doc = sheet::document(xml).unwrap();
        let mut cells = BTreeMap::new();
        for c in doc.descendants().filter(|n| n.tag_name().name() == "c") {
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
            let (fmt, quote) = xfs.get(c.attribute("s").unwrap_or("0").parse::<usize>().unwrap()).cloned().unwrap_or(("#0".into(), false));
            let mut cell = json!({"t": t, "v": value, "fmt": fmt, "quote": quote});
            if let Some(f) = sheet::child(c, "f") {
                cell["f"] = json!(f.text().unwrap_or(""));
            }
            cells.insert(c.attribute("r").unwrap().to_owned(), cell);
        }
        out.push(cells);
    }
    out
}

fn blank() -> Value {
    json!({"t": "blank", "v": null, "fmt": "#0", "quote": false})
}

fn saved_at(cells: &[BTreeMap<String, Value>], index: usize, addr: &str) -> Value {
    cells.get(index).and_then(|s| s.get(addr)).cloned().unwrap_or_else(blank)
}

/// An empty cell with no value and a style is "blank" for the comparison, like a missing one.
fn value_of(cell: &Value) -> Value {
    if cell["v"].is_null() && cell.get("f").is_none() {
        return json!({"t": "blank", "v": null});
    }
    json!({"t": cell["t"], "v": cell["v"]})
}

/// A display text for the comparison. Excel fills a cell it cannot show (a negative date or time in the 1900 system, a
/// date past 9999) with `#` to the column width; the view has no width, so any run of `#` alone is one token.
fn shown_text(text: &str) -> String {
    if text.len() > 1 && text.chars().all(|c| c == '#') {
        return "\"#…#\"".into();
    }
    format!("{text:?}")
}

/// A number format for the comparison: Excel writes literal characters escaped (`\-`, `"월"`), the product may not.
fn format_text(fmt: &Value) -> String {
    fmt.as_str().unwrap_or("").replace(['\\', '"'], "")
}

/// Collapses runs of white space: Excel's Range.Text repeats a `*` fill character to the column width.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

type Found = BTreeMap<String, String>;

struct Observation {
    excel: Found,
    invariants: Found,
}

impl Observation {
    fn new() -> Self {
        Self { excel: Found::new(), invariants: Found::new() }
    }
    fn differ(&mut self, key: String, fields: &[(&str, String, String)]) {
        let differing: Vec<_> = fields.iter().filter(|(_, a, b)| a != b).collect();
        if !differing.is_empty() {
            let names: Vec<&str> = differing.iter().map(|(n, _, _)| *n).collect();
            let detail: Vec<String> = differing.iter().map(|(n, a, b)| format!("{n}: Excel {a}, got {b}")).collect();
            self.excel.insert(format!("{key} {}", names.join(",")), detail.join("; "));
        }
    }
    fn refusals(&mut self, id: &str, refused: &[(usize, String)]) {
        for (i, message) in refused {
            self.excel.insert(format!("excel {id} refused {i}"), format!("Excel applied it, refused: {message}"));
        }
    }
}

/// Reopens the saved file, edits an unrelated cell and returns the new artifact and saved bytes, or the refusal.
fn again(saved: &[u8], kind: ArtifactKind) -> Result<(Artifact, Vec<u8>), String> {
    let (book, bytes, refused) = apply(saved, kind, vec![vec![far("18")]]);
    match refused.first() {
        Some((_, message)) => Err(message.clone()),
        None => Ok((book, bytes)),
    }
}

fn observe_display(case: &Value, kind: ArtifactKind) -> Observation {
    let id = case["id"].as_str().unwrap();
    let mut obs = Observation::new();
    let (book, saved, refused) = edited(case, kind);
    obs.refusals(id, &refused);
    let saved_formats = case["excel"]["saved_formats"].as_object().unwrap();
    let texts = case["excel"]["text"].as_object().unwrap();
    let sheets = view(&book);
    for addr in case["read"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()) {
        let fmt = case["formats"][addr].as_str().unwrap();
        let fill = fmt.contains('*') || saved_formats[fmt].as_str().unwrap().contains('*');
        let excel = texts[addr].as_str().unwrap();
        let (display, _) = shown(sheets, 0, addr);
        let (a, b) = if fill { (collapse(excel), collapse(&display)) } else { (excel.to_owned(), display) };
        obs.differ(format!("excel {id} {addr}"), &[("display", shown_text(&a), shown_text(&b))]);
    }
    match again(&saved, kind) {
        Ok((next, _)) => {
            for addr in case["read"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()) {
                let (first, second) = (shown(sheets, 0, addr).0, shown(view(&next), 0, addr).0);
                if first != second {
                    obs.invariants.insert(format!("repeat {id} {addr}"), format!("first {first:?}, again {second:?}"));
                }
            }
        }
        Err(message) => {
            obs.invariants.insert(format!("repeat {id}"), format!("reopen and edit refused: {message}"));
        }
    }
    obs
}

/// The year this test runs in (UTC), to know whether a year-less date entry can still be compared.
fn current_year() -> i64 {
    let days = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86_400) as i64;
    // Civil-from-days (Howard Hinnant), year only.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
}

fn observe_input(case: &Value, kind: ArtifactKind, measured_year: i64) -> Observation {
    let id = case["id"].as_str().unwrap();
    let mut obs = Observation::new();
    let (book, saved, refused) = edited(case, kind);
    // In `single`, change i is entry i; in `batch`, one refusal refuses every entry.
    obs.refusals(id, &refused);
    let cells = saved_cells(&saved);
    let sheets = view(&book);
    let stale: BTreeSet<&str> = if current_year() == measured_year {
        BTreeSet::new()
    } else {
        case["year_less"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect()
    };
    for addr in case["entries"].as_object().unwrap().keys() {
        if stale.contains(addr.as_str()) {
            continue;
        }
        let excel = &case["excel"]["cells"][addr];
        let actual = saved_at(&cells, 0, addr);
        let value_same = same_value(&value_of(excel), &value_of(&actual));
        let value = if value_same { (String::new(), String::new()) } else { (value_of(excel).to_string(), value_of(&actual).to_string()) };
        obs.differ(
            format!("excel {id} {addr}"),
            &[
                ("value", value.0, value.1),
                ("format", format_text(&excel["fmt"]), format_text(&actual["fmt"])),
                ("quote", excel["quote"].to_string(), actual["quote"].to_string()),
                ("display", shown_text(case["excel"]["text"][addr].as_str().unwrap()), shown_text(&shown(sheets, 0, addr).0)),
            ],
        );
    }
    // The probes beside the entries keep their value and format.
    for (addr, spec) in case["cells"].as_object().unwrap().iter().filter(|(_, s)| !s.is_null()) {
        let actual = saved_at(&cells, 0, addr);
        let expected = json!({"t": "n", "v": spec["v"].to_string()});
        if !same_value(&expected, &value_of(&actual)) || actual["fmt"] != case["formats"][addr] {
            obs.invariants.insert(format!("untouched {id} {addr}"), format!("input {spec} {}, saved {actual}", case["formats"][addr]));
        }
    }
    repeat_values(&mut obs, id, &saved, kind, &cells, case["entries"].as_object().unwrap().keys().map(|a| (0, a.clone())).collect());
    obs
}

/// `repeat`: after reopening and an unrelated edit, the listed cells keep their saved type and value.
fn repeat_values(obs: &mut Observation, id: &str, saved: &[u8], kind: ArtifactKind, cells: &[BTreeMap<String, Value>], read: Vec<(usize, String)>) {
    match again(saved, kind) {
        Ok((_, bytes)) => {
            let next = saved_cells(&bytes);
            for (index, addr) in read {
                let (a, b) = (value_of(&saved_at(cells, index, &addr)), value_of(&saved_at(&next, index, &addr)));
                if !same_value(&a, &b) {
                    obs.invariants.insert(format!("repeat {id} {}!{addr}", index + 1), format!("first {a}, again {b}"));
                }
            }
        }
        Err(message) => {
            obs.invariants.insert(format!("repeat {id}"), format!("reopen and edit refused: {message}"));
        }
    }
}

/// The sheet XML with Excel's saved conditional formats (and worksheet extLst) put after its sheetData.
fn with_excel_rules(plain: &str, cf: &str, ext: &str) -> String {
    let at = plain.find("</sheetData>").unwrap() + "</sheetData>".len();
    let end = plain.rfind("</worksheet>").unwrap();
    format!("{}{cf}{}{ext}</worksheet>", &plain[..at], &plain[at..end])
}

fn with_dxfs(styles: &str, dxfs: &str) -> String {
    let start = styles.find("<dxfs").unwrap();
    let rest = &styles[start..];
    let len = if let Some(close) = rest.find("</dxfs>") { close + "</dxfs>".len() } else { rest.find("/>").unwrap() + 2 };
    format!("{}{dxfs}{}", &styles[..start], &rest[len..])
}

/// Every element below `node` (except an `extLst` subtree) as "tag attr=value ... text", attributes sorted, for the
/// attributes not in `skip`.
fn flat(node: roxmltree::Node, skip: &[&str], out: &mut Vec<String>) {
    for child in node.children().filter(|n| n.is_element()) {
        if child.tag_name().name() == "extLst" {
            continue;
        }
        let mut attrs: Vec<String> = child.attributes().filter(|a| !skip.contains(&a.name())).map(|a| format!("{}={}", a.name(), a.value())).collect();
        attrs.sort();
        let text = child.children().filter(|n| n.is_text()).filter_map(|n| n.text()).collect::<String>();
        out.push(format!("{} {} {}", child.tag_name().name(), attrs.join(" "), text.trim()));
        flat(child, skip, out);
    }
}

/// The conditional formats of a sheet as normalized XML: per rule its range, attributes (without priority, dxfId and id),
/// the elements below it and its differential format; the x14 rules likewise.
fn cf_norm(sheet_xml: &[u8], styles: &[u8]) -> Vec<String> {
    let styles_doc = sheet::document(styles).unwrap();
    let dxfs: Vec<roxmltree::Node> = sheet::child(styles_doc.root_element(), "dxfs").map(|d| d.children().filter(|n| n.is_element()).collect()).unwrap_or_default();
    let doc = sheet::document(sheet_xml).unwrap();
    let mut out = Vec::new();
    let skip = ["priority", "dxfId", "id"];
    for cf in doc.root_element().children().filter(|n| n.has_tag_name((NS, "conditionalFormatting"))) {
        for rule in cf.children().filter(|n| n.has_tag_name((NS, "cfRule"))) {
            let mut lines = vec![format!("range {}", cf.attribute("sqref").unwrap_or(""))];
            let mut attrs: Vec<String> = rule.attributes().filter(|a| !skip.contains(&a.name())).map(|a| format!("{}={}", a.name(), a.value())).collect();
            attrs.sort();
            lines.push(format!("cfRule {}", attrs.join(" ")));
            flat(rule, &skip, &mut lines);
            if let Some(dxf) = rule.attribute("dxfId").and_then(|i| dxfs.get(i.parse::<usize>().ok()?)) {
                let mut format = Vec::new();
                flat(*dxf, &[], &mut format);
                lines.push(format!("dxf [{}]", format.join(" | ")));
            }
            out.push(lines.join(" / "));
        }
    }
    for cf in doc.descendants().filter(|n| n.has_tag_name((X14, "conditionalFormatting"))) {
        let range = cf.children().find(|n| n.tag_name().name() == "sqref").and_then(|n| n.text()).unwrap_or("");
        for rule in cf.children().filter(|n| n.has_tag_name((X14, "cfRule"))) {
            let mut lines = vec![format!("x14 range {range}")];
            let mut attrs: Vec<String> = rule.attributes().filter(|a| !skip.contains(&a.name())).map(|a| format!("{}={}", a.name(), a.value())).collect();
            attrs.sort();
            lines.push(format!("cfRule {}", attrs.join(" ")));
            flat(rule, &skip, &mut lines);
            out.push(lines.join(" / "));
        }
    }
    out
}

/// The conditional formats the product reads from a workbook, without priorities.
fn cf_view(bytes: &[u8], kind: ArtifactKind) -> Value {
    let assets = Assets::default();
    let book = engine_open(bytes, kind, &assets);
    let mut formats = serde_json::to_value(&view(&book)[0].conditional_formats).unwrap();
    for block in formats.as_array_mut().unwrap() {
        for rule in block["rules"].as_array_mut().unwrap() {
            rule.as_object_mut().unwrap().remove("priority");
        }
    }
    formats
}

fn observe_cf(case: &Value, kind: ArtifactKind) -> Observation {
    let id = case["id"].as_str().unwrap();
    let mut obs = Observation::new();
    let plain = case["plain"].as_str().unwrap();
    let styles = case["parts"]["styles"].as_str().unwrap();
    let excel = &case["excel"];
    let excel_sheet = with_excel_rules(plain, excel["cf_xml"].as_str().unwrap(), excel["ext_xml"].as_str().unwrap());
    let excel_styles = with_dxfs(styles, excel["dxfs_xml"].as_str().unwrap());
    let excel_book = source(case, kind, &BTreeMap::from([("Main".to_owned(), excel_sheet.clone())]), &excel_styles, false);
    let (_, saved, refused) = edited(case, kind);
    obs.refusals(id, &refused);
    obs.excel.insert(
        format!("unsupported {id} evaluation"),
        "Excel's DisplayFormat per cell is measured; the evaluator (designllm-workbook-render) is not reachable from designllm-xlsx".into(),
    );
    if !refused.is_empty() {
        return obs;
    }
    let (expected, actual) = (cf_view(&excel_book, kind), cf_view(&saved, kind));
    obs.differ(format!("excel {id}"), &[("rule", expected.to_string(), actual.to_string())]);
    let pkg = Package::open(&saved).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ours = cf_norm(pkg.part(&part).unwrap(), pkg.part("xl/styles.xml").unwrap());
    let theirs = cf_norm(excel_sheet.as_bytes(), excel_styles.as_bytes());
    obs.differ(format!("excel {id}"), &[("xml", theirs.join("\n"), ours.join("\n"))]);
    match again(&saved, kind) {
        Ok((_, next)) => {
            let second = cf_view(&next, kind);
            if second != actual {
                obs.invariants.insert(format!("repeat {id}"), format!("first {actual}, again {second}"));
            }
        }
        Err(message) => {
            obs.invariants.insert(format!("repeat {id}"), format!("reopen and edit refused: {message}"));
        }
    }
    obs
}

fn observe_autofill(case: &Value, kind: ArtifactKind) -> Observation {
    let id = case["id"].as_str().unwrap();
    let mut obs = Observation::new();
    let (book, saved, refused) = edited(case, kind);
    obs.refusals(id, &refused);
    if !refused.is_empty() {
        return obs;
    }
    let cells = saved_cells(&saved);
    let sheets = view(&book);
    let read: Vec<String> = case["read"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect();
    for addr in &read {
        let excel = &case["excel"]["cells"][addr];
        let actual = saved_at(&cells, 0, addr);
        let (display, input) = shown(sheets, 0, addr);
        let value_same = same_value(&value_of(excel), &value_of(&actual));
        let value = if value_same { (String::new(), String::new()) } else { (value_of(excel).to_string(), value_of(&actual).to_string()) };
        let formula = match case["excel"]["formula"][addr].as_str() {
            Some(f) => (f.to_owned(), if actual.get("f").is_some() { input } else { "no formula".into() }),
            None => ("no formula".into(), if actual.get("f").is_some() { input } else { "no formula".into() }),
        };
        obs.differ(
            format!("excel {id} {addr}"),
            &[
                ("value", value.0, value.1),
                ("format", format_text(&excel["fmt"]), format_text(&actual["fmt"])),
                ("formula", formula.0, formula.1),
                ("display", shown_text(case["excel"]["text"][addr].as_str().unwrap()), shown_text(&display)),
            ],
        );
    }
    untouched(&mut obs, id, case["cells"].as_object().unwrap(), &cells, 0, &read);
    repeat_values(&mut obs, id, &saved, kind, &cells, read.iter().map(|a| (0, a.clone())).collect());
    obs
}

/// `untouched`: number and text cells of `spec` outside `affected` keep their value.
fn untouched(obs: &mut Observation, id: &str, spec: &serde_json::Map<String, Value>, cells: &[BTreeMap<String, Value>], index: usize, affected: &[String]) {
    for (addr, value) in spec {
        if affected.contains(addr) || value.is_null() {
            continue;
        }
        let expected = match value["k"].as_str().unwrap() {
            "n" => json!({"t": "n", "v": value["v"].to_string()}),
            "s" => json!({"t": "str", "v": value["v"]}),
            _ => continue,
        };
        let actual = value_of(&saved_at(cells, index, addr));
        if !same_value(&expected, &actual) {
            obs.invariants.insert(format!("untouched {id} {}!{addr}", index + 1), format!("input {expected}, saved {actual}"));
        }
    }
}

fn saved_names(bytes: &[u8]) -> Value {
    let pkg = Package::open(bytes).unwrap();
    let doc = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let mut names: Vec<(String, i64, Value)> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "definedName")
        .filter(|n| !n.attribute("name").unwrap_or("").starts_with("_xlnm"))
        .map(|n| {
            let scope = n.attribute("localSheetId").map(|s| s.parse::<i64>().unwrap());
            let name = n.attribute("name").unwrap().to_owned();
            (name.to_lowercase(), scope.unwrap_or(-1), json!({"name": name, "scope": scope, "text": n.text().unwrap_or("")}))
        })
        .collect();
    names.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    Value::Array(names.into_iter().map(|n| n.2).collect())
}

fn observe_names(case: &Value, kind: ArtifactKind) -> Observation {
    let id = case["id"].as_str().unwrap();
    let mut obs = Observation::new();
    let (book, saved, refused) = edited(case, kind);
    obs.refusals(id, &refused);
    let cells = saved_cells(&saved);
    let sheets = view(&book);
    let names = order(case);
    let read: Vec<(usize, String)> = case["read"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let (sheet, addr) = r.as_str().unwrap().split_once('!').unwrap();
            (names.iter().position(|n| n == sheet).unwrap(), addr.to_owned())
        })
        .collect();
    for (index, addr) in &read {
        let reference = format!("{}!{addr}", names[*index]);
        let excel = &case["excel"]["cells"][&reference];
        let actual = saved_at(&cells, *index, addr);
        let value_same = same_value(&value_of(excel), &value_of(&actual));
        let value = if value_same { (String::new(), String::new()) } else { (value_of(excel).to_string(), value_of(&actual).to_string()) };
        obs.differ(
            format!("excel {id} {reference}"),
            &[
                ("value", value.0, value.1),
                ("formula", case["excel"]["formula"][&reference].as_str().unwrap().to_owned(), shown(sheets, *index, addr).1),
            ],
        );
    }
    obs.differ(format!("excel {id}"), &[("names", case["excel"]["names"].to_string(), saved_names(&saved).to_string())]);
    for (index, name) in names.iter().enumerate() {
        let affected: Vec<String> = case["ops"].to_string().contains(&format!("\"{}!B1\"", index + 1)).then(|| vec!["B1".to_owned()]).unwrap_or_default();
        untouched(&mut obs, id, case["cells"][name].as_object().unwrap(), &cells, index, &affected);
    }
    repeat_values(&mut obs, id, &saved, kind, &cells, read);
    obs
}

/// The case's workbook after the product's edits: the final artifact, its saved bytes and the refusals (see `apply`).
fn edited(case: &Value, kind: ArtifactKind) -> (Artifact, Vec<u8>, Vec<(usize, String)>) {
    let styles = case["parts"]["styles"].as_str().unwrap();
    match case["family"].as_str().unwrap() {
        "display" => {
            let mut steps = vec![vec![far("17")]];
            steps.extend(changes(case));
            apply(&source(case, kind, &case_sheets(case), styles, false), kind, steps)
        }
        "input" | "autofill" => apply(&source(case, kind, &case_sheets(case), styles, false), kind, changes(case)),
        "cf" => {
            let plain = case["plain"].as_str().unwrap();
            apply(&source(case, kind, &BTreeMap::from([("Main".to_owned(), plain.to_owned())]), styles, false), kind, changes(case))
        }
        "names" => {
            let file_names = case["file_names"] == json!(true);
            // The oracle's formulas carry no cached result: a first unrelated edit makes the product calculate them, as Excel
            // does on open. Change i of the case is change i + 1 here.
            let mut steps = vec![vec![far("17")]];
            steps.extend(changes(case));
            apply(&source(case, kind, &case_sheets(case), styles, file_names), kind, steps)
        }
        family => panic!("unknown family {family}"),
    }
}

/// Every workbook the product saved after a case's edits, for the reopen comparison (excel_axes `reopen_compare`).
pub(super) fn products() -> Vec<super::excel_axes::Produced> {
    let mut out = Vec::new();
    for case in super::excel_axes::case_lines(CASES) {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            out.push((case["id"].as_str().unwrap().to_owned(), kind, edited(&case, kind).1));
        }
    }
    out
}

fn observe(case: &Value, kind: ArtifactKind, measured_year: i64) -> Observation {
    match case["family"].as_str().unwrap() {
        "display" => observe_display(case, kind),
        "input" => observe_input(case, kind, measured_year),
        "cf" => observe_cf(case, kind),
        "autofill" => observe_autofill(case, kind),
        "names" => observe_names(case, kind),
        family => panic!("unknown family {family}"),
    }
}

fn cases() -> (Value, Vec<Value>) {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    (meta, cases)
}

/// The user locale of the PC Excel was measured on (Excel's UI language, `meta.language`, is 1042 there). Built-in number
/// formats follow the user's locale (`builtin_formats`), so the replay runs in this locale, not the locale of the machine.
const MEASURED_LOCALE: &str = "ko-KR";

fn replay() -> Found {
    let (meta, cases) = cases();
    assert_eq!(meta["meta"]["language"], 1042, "the measured locale is {MEASURED_LOCALE}");
    let year = meta["meta"]["year"].as_i64().unwrap();
    crate::builtin_formats::with_locale(MEASURED_LOCALE, || {
        let mut found = Found::new();
        for case in &cases {
            let id = case["id"].as_str().unwrap();
            let xlsx = observe(case, ArtifactKind::Xlsx, year);
            let xlsm = observe(case, ArtifactKind::Xlsm, year);
            if xlsx.excel != xlsm.excel || xlsx.invariants != xlsm.invariants {
                found.insert(format!("format {id}"), "XLSX and XLSM observations differ".to_owned());
            }
            found.extend(xlsx.excel);
            found.extend(xlsx.invariants);
        }
        found
    })
}

/// The known list without the lines of year-less entries that cannot be compared this year (see `observe_input`).
fn known_this_year() -> String {
    let (meta, cases) = cases();
    if current_year() == meta["meta"]["year"].as_i64().unwrap() {
        return KNOWN.to_owned();
    }
    let stale: Vec<String> = cases
        .iter()
        .filter(|c| c["family"] == "input")
        .flat_map(|c| {
            let id = c["id"].as_str().unwrap().to_owned();
            c["year_less"].as_array().unwrap().iter().map(move |a| format!("excel {id} {} ", a.as_str().unwrap())).collect::<Vec<_>>()
        })
        .collect();
    KNOWN.lines().filter(|l| !stale.iter().any(|s| l.starts_with(s.as_str()))).map(|l| format!("{l}\n")).collect()
}

#[test]
fn excel_display_known_differences_only() {
    ratchet(&replay(), &known_this_year(), "excel_display_known.txt");
}

#[test]
#[ignore = "Strict Excel equality and invariants for display, input, conditional formats, AutoFill and names; open issues are listed in excel_display_known.txt"]
fn excel_display_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

#[test]
fn excel_display_cases_cover_every_family() {
    let (_, cases) = cases();
    for family in ["display", "input", "cf", "autofill", "names"] {
        assert!(cases.iter().any(|c| c["family"] == family), "no {family} case");
    }
    // `position` keeps the oracle's A1 parsing in step with excel_axes.
    assert_eq!(position("AE20"), (20, 31));
}
