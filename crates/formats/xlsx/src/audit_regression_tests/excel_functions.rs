//! Replay docs/office/excel-functions.jsonl: worksheet functions under generated argument conditions (argument kind x
//! value pool x literal / cell reference / range source, 1900 and 1904 date systems, CSE array blocks). Every expected
//! value was measured in Excel by tests/excel-oracle/excel_functions.py; the formula text fed to the product is the text
//! Excel saved. INFO("system") identifies the host OS, so its Windows observation is translated on macOS.
//!
//! Each book is one sheet: the value pool in A and C:H, one case per odd row of K, CSE blocks from M. Formula caches are
//! seeded with -987654321, so skipped recalculation cannot pass. The edit is typing 17 into Z1.
//!
//! Keys of the difference list:
//! - `excel <system> <function> <formula>`: the saved type or value differs from Excel (CSE blocks add `{}` and the range);
//! - `spill <system> <function> <formula>`: the product wrote a value into the empty row below the case;
//! - `unsupported <function>`: every case of the function kept the seeded cache, so the product computed none of them
//!   (the case lines of that function are then left out);
//! - `panic <system> <function> <formula>`: the product panicked; a panicking book is halved until the formula is alone;
//! - `hang <system> <function> <formula>`: no result within 30 s. Listed hang cases are left out of the books; the
//!   default test reports them without evaluating them, the strict test evaluates each alone with the time limit
//!   (a thread that does not finish keeps running until the test binary exits). `DLT_HANG_SCAN=1` (with `DLT_BOOKS`)
//!   runs every case alone with a 10 s limit and prints the ones without a result;
//! - `hang-book <book>`: a whole book gave no result within 10 minutes (a new hang; scan it);
//! - `refused <system> <function> <formula>`: the product refused the edit; a refused book is halved like a panicking one.
//!
//! Invariants on every book: `format` (XLSX and XLSM give the same observations), `untouched` (a pool value keeps its
//! value), `repeat` (reopening the saved file and editing an unrelated cell keeps every formula result).
//!
//! The default test is a ratchet over the exact set in `excel_functions_known.txt` (see `excel_axes::ratchet`).
//! Set `DLT_WRITE_KNOWN=1` to rewrite the list after reviewing the reported changes.
use super::excel_axes::{escape, position, ratchet, run, same_value, saved, touch};
use super::*;

/// Whether a formula calls a function whose result changes on every recalculation.
fn volatile(formula: &str) -> bool {
    let formula = formula.to_ascii_uppercase();
    ["RAND(", "RANDBETWEEN(", "RANDARRAY(", "NOW(", "TODAY("].iter().any(|name| formula.contains(name))
}

const CASES: &str = include_str!("../../../../../docs/office/excel-functions.jsonl");
const KNOWN: &str = include_str!("excel_functions_known.txt");
const SEED: &str = "-987654321";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const SHEET: &str = "Main";

/// OOXML ST_Xstring escape for characters XML 1.0 cannot hold, as Excel writes them (`_x0007_`).
fn xstring(text: &str) -> String {
    let escaped: String = text.chars().map(|c| if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') { format!("_x{:04X}_", c as u32) } else { c.to_string() }).collect();
    escape(&escaped)
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("_x") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let code = tail.get(2..6).filter(|h| h.chars().all(|c| c.is_ascii_hexdigit()) && tail.get(6..7) == Some("_"));
        match code.and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            Some(c) => {
                out.push(c);
                rest = &tail[7..];
            }
            None => {
                out.push_str("_x");
                rest = &tail[2..];
            }
        }
    }
    out + rest
}

fn pool_cell(addr: &str, spec: &Value) -> String {
    let v = &spec[1];
    match spec[0].as_str().unwrap() {
        "n" => format!(r#"<c r="{addr}"><v>{v}</v></c>"#),
        "s" => format!(r#"<c r="{addr}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, xstring(v.as_str().unwrap())),
        "b" => format!(r#"<c r="{addr}" t="b"><v>{}</v></c>"#, u8::from(v.as_bool().unwrap())),
        "e" => format!(r#"<c r="{addr}" t="e"><v>{}</v></c>"#, escape(v.as_str().unwrap())),
        "f" => format!(r#"<c r="{addr}"><f>{}</f><v>{SEED}</v></c>"#, escape(&v.as_str().unwrap()[1..])),
        kind => panic!("unknown pool kind {kind}"),
    }
}

fn block_cells(range: &str) -> Vec<String> {
    super::excel_axes::cells_in(range)
}

/// The book as Excel stored its inputs: pool values, the formula text Excel saved for each case and CSE block.
fn source(book: &Value, pool: &serde_json::Map<String, Value>, kind: ArtifactKind) -> Vec<u8> {
    let mut cells: BTreeMap<(u32, u32), String> = BTreeMap::new();
    for (addr, spec) in pool {
        cells.insert(position(addr), pool_cell(addr, spec));
    }
    cells.insert(position("Z1"), r#"<c r="Z1"><v>17</v></c>"#.to_owned());
    for case in book["cases"].as_array().unwrap() {
        let addr = case[0].as_str().unwrap();
        cells.insert(position(addr), format!(r#"<c r="{addr}"><f>{}</f><v>{SEED}</v></c>"#, escape(case[2].as_str().unwrap())));
    }
    for block in book["blocks"].as_array().unwrap() {
        let range = block[0].as_str().unwrap();
        for (i, addr) in block_cells(range).iter().enumerate() {
            let xml = if i == 0 {
                format!(r#"<c r="{addr}"><f t="array" ref="{range}">{}</f><v>{SEED}</v></c>"#, escape(block[2].as_str().unwrap()))
            } else {
                format!(r#"<c r="{addr}"><v>{SEED}</v></c>"#)
            };
            cells.insert(position(addr), xml);
        }
    }
    let mut xml = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    let mut row = 0;
    for ((r, _), cell) in &cells {
        if *r != row {
            if row != 0 {
                xml.push_str("</row>");
            }
            row = *r;
            xml.push_str(&format!(r#"<row r="{r}">"#));
        }
        xml.push_str(cell);
    }
    xml.push_str("</row></sheetData></worksheet>");

    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", SHEET).unwrap();
    let mut bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    if kind == ArtifactKind::Xlsm {
        bytes = sheet::macro_enabled_blank(&bytes).unwrap();
    }
    let mut pkg = Package::open(&bytes).unwrap();
    if book["date1904"] == json!(true) {
        let wb = pkg.part("xl/workbook.xml").unwrap().to_vec();
        let doc = sheet::document(&wb).unwrap();
        let root = doc.root_element();
        let edit = match sheet::child(root, "workbookPr") {
            Some(node) => designllm_package::xml::set_attribute(&wb, &node.range(), "date1904", "1").unwrap(),
            None => designllm_package::xml::insert_child(&wb, &root.range(), root.children().find(|n| n.is_element()).map(|n| n.range().start), &format!(r#"<workbookPr xmlns="{NS}" date1904="1"/>"#)).unwrap(),
        };
        pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(&wb, vec![edit]).unwrap()).unwrap();
    }
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    pkg.encode().unwrap()
}

fn actual(cells: &BTreeMap<String, Value>, addr: &str) -> Value {
    let mut cell = cells.get(&format!("{SHEET}!{addr}")).cloned().unwrap_or_else(|| json!({"t": "blank", "v": null}));
    if cell["t"] == "str" {
        if let Some(text) = cell["v"].as_str() {
            cell["v"] = json!(unescape(text));
        }
    }
    json!({"t": cell["t"], "v": cell["v"]})
}

fn expected(t: &Value, v: &Value) -> Value {
    json!({"t": t, "v": v})
}

fn is_seed(cell: &Value) -> bool {
    cell["t"] == "n" && cell["v"].as_str().and_then(|v| v.parse::<f64>().ok()) == Some(-987654321.0)
}

/// What one book shows in one format.
#[derive(Default, PartialEq, Debug)]
struct Observed {
    /// key -> description of the difference to Excel
    excel: BTreeMap<String, String>,
    /// function -> (cases, cases that kept the seeded cache)
    seeded: BTreeMap<String, (usize, usize)>,
    invariants: BTreeMap<String, String>,
}

impl Observed {
    fn merge(&mut self, other: Observed) {
        self.excel.extend(other.excel);
        self.invariants.extend(other.invariants);
        for (function, (cases, kept)) in other.seeded {
            let entry = self.seeded.entry(function).or_default();
            entry.0 += cases;
            entry.1 += kept;
        }
    }
}

fn system_of(book: &Value) -> &'static str {
    if book["date1904"] == json!(true) { "1904" } else { "1900" }
}

/// The same book with only the given cases and CSE blocks.
fn sub_book(book: &Value, cases: Vec<Value>, blocks: Vec<Value>) -> Value {
    json!({"id": book["id"], "date1904": book["date1904"], "cases": cases, "blocks": blocks})
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    let text = payload.downcast_ref::<String>().cloned().or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_default();
    text.lines().next().unwrap_or("").to_owned()
}

/// The product panicked on the book or refused the edit: halve it until the formulas responsible are alone (cases are
/// independent of each other; they only read the pool), and observe the rest normally.
fn split(book: &Value, pool: &serde_json::Map<String, Value>, kind: ArtifactKind, what: &str, message: String) -> Observed {
    let items: Vec<(bool, Value)> = book["cases"].as_array().unwrap().iter().map(|c| (false, c.clone())).chain(book["blocks"].as_array().unwrap().iter().map(|b| (true, b.clone()))).collect();
    let mut out = Observed::default();
    if items.len() == 1 {
        let item = &items[0].1;
        let formula = if items[0].0 { format!("{{{}}} {}", item[2].as_str().unwrap(), item[0].as_str().unwrap()) } else { item[2].as_str().unwrap().to_owned() };
        out.excel.insert(format!("{what} {} {} {formula}", system_of(book), item[1].as_str().unwrap()), message);
        return out;
    }
    let half = items.len() / 2;
    for part in [&items[..half], &items[half..]] {
        let cases = part.iter().filter(|(block, _)| !block).map(|(_, v)| v.clone()).collect();
        let blocks = part.iter().filter(|(block, _)| *block).map(|(_, v)| v.clone()).collect();
        out.merge(observe(&sub_book(book, cases, blocks), pool, kind));
    }
    out
}

fn observe(book: &Value, pool: &serde_json::Map<String, Value>, kind: ArtifactKind) -> Observed {
    let id = book["id"].as_str().unwrap();
    let system = system_of(book);
    if book["cases"].as_array().unwrap().is_empty() && book["blocks"].as_array().unwrap().is_empty() {
        return Observed::default();
    }
    let names = vec![SHEET.to_owned()];
    let mut out = Observed::default();
    let bytes = source(book, pool, kind);
    let output = match std::panic::catch_unwind(|| run(&bytes, kind, touch("17"))) {
        Ok(Ok(output)) => output,
        Ok(Err(message)) => return split(book, pool, kind, "refused", message),
        Err(payload) => return split(book, pool, kind, "panic", panic_text(payload)),
    };
    let cells = saved(&output, &names);
    let mut known_addrs: BTreeSet<String> = pool.keys().cloned().collect();
    known_addrs.insert("Z1".into());
    let mut below: BTreeMap<String, (String, String)> = BTreeMap::new();
    for case in book["cases"].as_array().unwrap() {
        let (addr, function, formula) = (case[0].as_str().unwrap(), case[1].as_str().unwrap(), case[2].as_str().unwrap());
        known_addrs.insert(addr.to_owned());
        let (r, c) = position(addr);
        below.insert(format!("{}{}", number_to_column(c as i32).unwrap(), r + 1), (function.to_owned(), formula.to_owned()));
        // https://support.microsoft.com/en-gb/excel/functions/info-function
        let want = if cfg!(target_os = "macos") && formula == r#"INFO("system")"# {
            expected(&case[3], &json!("mac"))
        } else {
            expected(&case[3], &case[4])
        };
        let got = actual(&cells, addr);
        let entry = out.seeded.entry(function.to_owned()).or_default();
        entry.0 += 1;
        if is_seed(&got) && !is_seed(&want) {
            entry.1 += 1;
        }
        if !same_value(&want, &got) {
            out.excel.insert(format!("excel {system} {function} {formula}"), format!("Excel {want}, got {got}"));
        }
    }
    for block in book["blocks"].as_array().unwrap() {
        let (range, function, formula) = (block[0].as_str().unwrap(), block[1].as_str().unwrap(), block[2].as_str().unwrap());
        let mut wrong = Vec::new();
        let mut seeded = 0;
        let addrs = block_cells(range);
        for addr in &addrs {
            known_addrs.insert(addr.clone());
            let want = expected(&block[3][addr.as_str()][0], &block[3][addr.as_str()][1]);
            let got = actual(&cells, addr);
            seeded += usize::from(is_seed(&got) && !is_seed(&want));
            if !same_value(&want, &got) {
                wrong.push(format!("{addr}: Excel {want}, got {got}"));
            }
        }
        let entry = out.seeded.entry(function.to_owned()).or_default();
        entry.0 += 1;
        entry.1 += usize::from(seeded == addrs.len());
        if !wrong.is_empty() {
            out.excel.insert(format!("excel {system} {function} {{{formula}}} {range}"), wrong.join("; "));
        }
    }
    // A value the product wrote where Excel's book has no cell (a spill out of a single-cell formula).
    for key in cells.keys() {
        let addr = key.strip_prefix(&format!("{SHEET}!")).unwrap();
        if known_addrs.contains(addr) {
            continue;
        }
        let got = actual(&cells, addr);
        match below.get(addr) {
            Some((function, formula)) => out.excel.insert(format!("spill {system} {function} {formula}"), format!("{addr} {got}")),
            None => out.excel.insert(format!("extra {system} {addr}"), format!("{got}")),
        };
    }
    // A pool value keeps its value.
    for (addr, spec) in pool {
        let want = match spec[0].as_str().unwrap() {
            "n" => json!({"t": "n", "v": spec[1].to_string()}),
            "s" => json!({"t": "str", "v": spec[1]}),
            "b" => json!({"t": "b", "v": if spec[1] == json!(true) { "1" } else { "0" }}),
            "e" => json!({"t": "e", "v": spec[1]}),
            _ => continue,
        };
        let got = actual(&cells, addr);
        if !same_value(&want, &got) {
            out.invariants.insert(format!("untouched {id} {addr}"), format!("input {want}, saved {got}"));
        }
    }
    // Reopening the saved file and editing an unrelated cell keeps every formula result, except volatile draws:
    // RAND, RANDBETWEEN, RANDARRAY, NOW and TODAY recalculate on every edit in Excel too.
    match std::panic::catch_unwind(|| run(&output, kind, touch("18"))) {
        Ok(Ok(again)) => {
            let repeated = saved(&again, &names);
            for (addr, cell) in cells.iter().filter(|(_, c)| c.get("f").and_then(Value::as_str).is_some_and(|f| !volatile(f))) {
                let next = repeated.get(addr).cloned().unwrap_or_else(|| json!({"t": "blank", "v": null}));
                if !same_value(cell, &next) {
                    out.invariants.insert(format!("repeat {id} {addr}"), format!("first {cell}, again {next}"));
                }
            }
        }
        _ => {
            out.invariants.insert(format!("repeat {id}"), "reopen and edit refused".into());
        }
    }
    out
}

fn both(book: Value, pool: serde_json::Map<String, Value>) -> (Observed, Observed) {
    (observe(&book, &pool, ArtifactKind::Xlsx), observe(&book, &pool, ArtifactKind::Xlsm))
}

fn hang_key(book: &Value, case: &Value) -> String {
    format!("hang {} {} {}", system_of(book), case[1].as_str().unwrap(), case[2].as_str().unwrap())
}

/// `check_hangs`: evaluate the cases listed as `hang` alone, each with a time limit (strict mode). Otherwise they are
/// reported as listed without being evaluated, so the default run cannot stall on them.
fn replay(check_hangs: bool) -> BTreeMap<String, String> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let books: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["books"].as_u64().unwrap() as usize, books.len());
    let measured: usize = books.iter().map(|b| b["cases"].as_array().unwrap().len()).sum();
    assert_eq!(meta["meta"]["cases_measured"].as_u64().unwrap() as usize, measured);
    // Development aid: DLT_BOOKS=1900/03,1904/00 replays only those books (the ratchet then fails on the others' lines).
    let books: Vec<Value> = match std::env::var("DLT_BOOKS") {
        Ok(only) => books.into_iter().filter(|b| only.split(',').any(|id| b["id"] == json!(id))).collect(),
        Err(_) => books,
    };
    let pools = meta["meta"]["pools"].as_object().unwrap();
    let pool_of = |book: &Value| pools[system_of(book)].as_object().unwrap().clone();
    let listed: BTreeSet<&str> = KNOWN.lines().map(str::trim).filter(|l| l.starts_with("hang ")).collect();
    let scan = std::env::var_os("DLT_HANG_SCAN").is_some();
    let limit = std::time::Duration::from_secs(if scan { 10 } else { 30 });

    let mut found = BTreeMap::new();
    let mut results: Vec<(Observed, Observed)> = Vec::new();
    let mut singles: Vec<(Value, Value)> = Vec::new();
    let mut whole: Vec<Value> = Vec::new();
    for book in &books {
        let (held, rest): (Vec<Value>, Vec<Value>) = book["cases"].as_array().unwrap().iter().cloned().partition(|c| scan || listed.contains(hang_key(book, c).as_str()));
        for case in held {
            singles.push((book.clone(), case));
        }
        whole.push(sub_book(book, rest, book["blocks"].as_array().unwrap().clone()));
    }
    // Books run in waves on their own threads; a book without a result after ten minutes is reported, not waited for.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(6);
    for wave in whole.chunks(threads) {
        let pending: Vec<_> = wave
            .iter()
            .map(|book| {
                let (tx, rx) = std::sync::mpsc::channel();
                let name = book["id"].as_str().unwrap().to_owned();
                let (book, pool) = (book.clone(), pool_of(book));
                std::thread::spawn(move || {
                    let start = std::time::Instant::now();
                    let id = book["id"].as_str().unwrap().to_owned();
                    let pair = both(book, pool);
                    if std::env::var_os("DLT_TIMING").is_some() {
                        eprintln!("book {id} {:.1}s", start.elapsed().as_secs_f64());
                    }
                    let _ = tx.send(pair);
                });
                (name, rx)
            })
            .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
        for (id, rx) in pending {
            match rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(pair) => results.push(pair),
                Err(_) => {
                    found.insert(format!("hang-book {id}"), "no result within 10 minutes; find the formula with DLT_HANG_SCAN=1".to_owned());
                }
            }
        }
    }
    for wave in singles.chunks(threads * 2) {
        let pending: Vec<_> = wave
            .iter()
            .map(|(book, case)| {
                let key = hang_key(book, case);
                let one = sub_book(book, vec![case.clone()], Vec::new());
                let pool = pool_of(book);
                let rx = (check_hangs || scan).then(|| {
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(both(one, pool));
                    });
                    rx
                });
                (key, rx)
            })
            .collect();
        let deadline = std::time::Instant::now() + limit;
        for (key, rx) in pending {
            match rx.map(|rx| rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))) {
                Some(Ok(pair)) => results.push(pair),
                Some(Err(_)) => {
                    if scan {
                        eprintln!("{key}");
                    }
                    found.insert(key, format!("no result within {} s", limit.as_secs()));
                }
                None => {
                    found.insert(key, "listed as hanging; evaluated only in strict mode".to_owned());
                }
            }
        }
    }

    let mut seeded: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut lines_of: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (xlsx, xlsm) in results {
        if xlsx != xlsm {
            let a: BTreeSet<_> = xlsx.excel.keys().chain(xlsx.invariants.keys()).collect();
            let b: BTreeSet<_> = xlsm.excel.keys().chain(xlsm.invariants.keys()).collect();
            for key in a.symmetric_difference(&b) {
                found.insert(format!("format {key}"), "XLSX and XLSM observations differ".to_owned());
            }
            if a == b {
                found.insert("format values".to_owned(), "XLSX and XLSM report the same keys with different values".to_owned());
            }
        }
        for (function, (cases, kept)) in xlsx.seeded {
            let entry = seeded.entry(function).or_default();
            entry.0 += cases;
            entry.1 += kept;
        }
        for (key, value) in xlsx.excel {
            let function = key.split(' ').nth(2).unwrap_or("").to_owned();
            lines_of.entry(function).or_default().push((key, value));
        }
        found.extend(xlsx.invariants);
    }
    for (function, lines) in lines_of {
        let unsupported = seeded.get(&function).is_some_and(|(cases, kept)| cases == kept && *cases > 0);
        if unsupported {
            found.insert(format!("unsupported {function}"), "every case kept the seeded cache".to_owned());
        } else {
            found.extend(lines);
        }
    }
    found
}

#[test]
fn excel_rate_known_differences_only() {
    let cases = include_str!("../../../../../docs/office/excel-rate.tsv").lines().skip(1);
    assert_eq!(cases.clone().count(), 899);
    let mut book = Model::new_empty("rate", "en", "UTC", "en").unwrap();
    for (i, line) in cases.clone().enumerate() {
        let (formula, _) = line.split_once('\t').unwrap();
        book.set_user_input(0, i as i32 + 1, 1, format!("={formula}")).unwrap();
    }
    book.evaluate();
    let mut found = BTreeMap::new();
    for (i, line) in cases.enumerate() {
        let (formula, rest) = line.split_once('\t').unwrap();
        let (expected, _) = rest.split_once('\t').unwrap();
        if let Err(message) = check_rate(&book, &format!("A{}", i + 1), expected) {
            found.insert(formula.to_owned(), message);
        }
    }
    ratchet(&found, include_str!("excel_rate_known.txt"), "excel_rate_known.txt");
}

fn check_rate(book: &Model, addr: &str, expected: &str) -> Result<(), String> {
    use ironcalc::base::cell::CellValue;
    let actual = book.get_cell_value_by_ref(&format!("Sheet1!{addr}")).unwrap();
    let matches = match &actual {
        CellValue::Number(v) if v.is_finite() => expected.parse::<f64>().is_ok_and(|x| x.to_bits() == v.to_bits()),
        CellValue::String(s) => expected.starts_with('#') && s == expected,
        _ => false,
    };
    if matches { Ok(()) } else { Err(format!("Excel {expected}, got {actual:?}")) }
}

#[test]
fn excel_rate_boundary_controls_and_cell_references() {
    let cases = include_str!("../../../../../docs/office/excel-rate-controls.tsv").lines().skip(1);
    let mut book = Model::new_empty("rate", "en", "UTC", "en").unwrap();
    let mut references = 0;
    for (row, line) in (1..).zip(cases.clone()) {
        let mut fields = line.split('\t');
        let formula = fields.next().unwrap();
        book.set_user_input(0, row, 1, format!("={formula}")).unwrap();
        if let Some(args) = fields.nth(1) {
            for (col, value) in (2..).zip(args.split(',')) {
                book.set_user_input(0, row, col, value.to_owned()).unwrap();
            }
            let refs = match args.split(',').count() {
                3 => format!("=RATE(B{row},C{row},D{row})"),
                6 => format!("=RATE(B{row},C{row},D{row},E{row},F{row},G{row})"),
                _ => panic!("unexpected reference arguments: {args}"),
            };
            book.set_user_input(0, row, 8, refs).unwrap();
            references += 1;
        }
    }
    assert_eq!((cases.clone().count(), references), (10_376, 2_776));
    book.evaluate();
    for (row, line) in (1..).zip(cases) {
        let mut fields = line.split('\t');
        let formula = fields.next().unwrap();
        check_rate(&book, &format!("A{row}"), fields.next().unwrap()).unwrap_or_else(|e| panic!("{formula}: {e}"));
        if let Some(expected) = fields.nth(1) {
            check_rate(&book, &format!("H{row}"), expected).unwrap_or_else(|e| panic!("{formula} by reference: {e}"));
        }
    }
}

#[test]
fn excel_functions_known_differences_only() {
    ratchet(&replay(false), KNOWN, "excel_functions_known.txt");
}

#[test]
#[ignore = "Strict Excel equality of worksheet functions; open issues are listed in excel_functions_known.txt"]
fn excel_functions_strict() {
    let found = replay(true);
    let mut by_function: BTreeMap<&str, usize> = BTreeMap::new();
    for key in found.keys() {
        *by_function.entry(key.split(' ').nth(2).unwrap_or(key.as_str())).or_default() += 1;
    }
    eprintln!("{} differences; per function: {by_function:?}", found.len());
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}
