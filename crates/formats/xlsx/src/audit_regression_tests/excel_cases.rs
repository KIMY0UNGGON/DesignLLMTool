//! Replay the Excel 16.0 observations in docs/office/excel-review.md without Excel.
//! The default test is a ratchet over the exact set in `excel_cases_known.txt`: a new or changed error fails, and so does
//! a listed difference that no longer occurs (remove its line, so the fix cannot regress). Strict mode reports every
//! difference. `DLT_WRITE_KNOWN=1` rewrites the list from the current result.
use super::*;

const OBSERVATIONS: &str = include_str!("../../../../../docs/office/excel-review.jsonl");
const BOUNDARIES: &str = include_str!("../../../../../docs/office/excel-method-formulas.jsonl");
const KNOWN: &str = include_str!("excel_cases_known.txt");

fn calculate(kind: ArtifactKind, body: &str, edit: &str) -> Vec<u8> {
    let mut bytes = blank().unwrap();
    if kind == ArtifactKind::Xlsm {
        bytes = sheet::macro_enabled_blank(&bytes).unwrap();
    }
    let mut pkg = Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{body}</worksheet>"#);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    let assets = Assets::default();
    let ctx = EngineContext {
        assets: &assets,
        renderer: &Renderer,
    };
    let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
    let book = WorkbookEngine
        .open(
            &OpenInput {
                kind,
                title: "Excel comparison".into(),
                asset,
            },
            &ctx,
        )
        .unwrap();
    let op = Operation::SetText {
        node_id: format!("1!{edit}"),
        text: "17".into(),
    };
    let changed = WorkbookEngine.prepare_change(&book, &[op], &ctx).unwrap().artifact;
    let output = WorkbookEngine.encode_native(&changed, &ctx).unwrap();
    Package::open(&output.bytes).unwrap().part(&part).unwrap().to_vec()
}

fn formula_cell(addr: &str, formula: &str) -> String {
    let body = designllm_package::xml::escape_text(formula.strip_prefix('=').unwrap()).unwrap();
    // Seed a different value so skipping cache refresh cannot make the comparison pass.
    format!(r#"<c r="{addr}"><f>{body}</f><v>-987654321</v></c>"#)
}

fn grid(cases: &[&Value], inputs: &[Value]) -> String {
    let mut xml = String::from("<sheetData>");
    for (i, case) in cases.iter().enumerate() {
        let r = i + 1;
        xml.push_str(&format!(r#"<row r="{r}">"#));
        if let Some(input) = inputs.get(i) {
            match input {
                Value::Null => (),
                Value::Bool(b) => xml.push_str(&format!(r#"<c r="A{r}" t="b"><v>{}</v></c>"#, u8::from(*b))),
                Value::Number(n) => xml.push_str(&format!(r#"<c r="A{r}"><v>{n}</v></c>"#)),
                Value::String(s) if s.starts_with('=') => xml.push_str(&formula_cell(&format!("A{r}"), s)),
                Value::String(s) => {
                    let text = designllm_package::xml::escape_text(s).unwrap();
                    xml.push_str(&format!(
                        r#"<c r="A{r}" t="inlineStr"><is><t xml:space="preserve">{text}</t></is></c>"#
                    ));
                }
                _ => panic!("invalid input {input}"),
            }
            xml.push_str(&format!(r#"<c r="B{r}"><v>{r}</v></c>"#));
        }
        let addr = format!("C{r}");
        assert_eq!(case["cell"], addr);
        xml.push_str(&formula_cell(&addr, case["formula"].as_str().unwrap()));
        xml.push_str("</row>");
    }
    xml + "</sheetData>"
}

fn filtered(case: &Value, formulas: &Value) -> String {
    let mut xml = String::from(
        r#"<sheetData><row r="1"><c r="A1" t="str"><v>Group</v></c><c r="B1" t="str"><v>Amount</v></c><c r="C1" t="str"><v>Outside</v></c></row>"#,
    );
    // Excel expanded the active filter over the two subtotal rows in these files.
    let active = matches!(case["mode"].as_str(), Some("filter" | "mixed"));
    let end = if active && formulas.get("B8").is_some() { 8 } else { 6 };
    for r in 2..=24 {
        let hidden = (r > 6 && r <= end) || case["hidden"].as_array().unwrap().contains(&json!(r));
        xml.push_str(&format!(r#"<row r="{r}" hidden="{}">"#, u8::from(hidden)));
        if r <= 6 {
            let group = if r % 2 == 0 { "Keep" } else { "Drop" };
            xml.push_str(&format!(
                r#"<c r="A{r}" t="str"><v>{group}</v></c><c r="B{r}"><v>{}0</v></c><c r="C{r}"><v>{}</v></c>"#,
                r - 1,
                r - 1
            ));
        }
        for addr in [format!("B{r}"), format!("H{r}")] {
            if let Some(f) = formulas[&addr].as_str() {
                xml.push_str(&formula_cell(&addr, f));
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    match case["mode"].as_str().unwrap() {
        "none" | "manual" => xml,
        "filter_no_criteria" => xml + r#"<autoFilter ref="A1:B6"/>"#,
        "filter" | "mixed" => format!(
            r#"{xml}<autoFilter ref="A1:B{end}"><filterColumn colId="0"><filters><filter val="Keep"/></filters></filterColumn></autoFilter>"#
        ),
        mode => panic!("unknown filter mode {mode}"),
    }
}

fn replay(strict: bool) {
    builtin_formats::with_locale("ko-KR", || replay_korean(strict));
}

fn replay_korean(strict: bool) {
    let data: Vec<Value> = OBSERVATIONS
        .lines()
        .chain(BOUNDARIES.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let suite = |name: &str| data.iter().filter(|x| x["suite"] == name).collect::<Vec<_>>();
    let mut failures = Vec::new();
    let mut count = 0;
    let mut differences = BTreeSet::new();
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let mut verify = |doc: &roxmltree::Document<'_>, label: &str, addr: &str, ty: &str, expected: &str, previous: &str, tol: f64| {
            count += 1;
            let cell = doc
                .descendants()
                .find(|n| n.attribute("r") == Some(addr) && n.tag_name().name() == "c")
                .unwrap();
            assert!(sheet::child(cell, "f").is_some());
            let actual = sheet::child(cell, "v").and_then(|v| v.text()).unwrap();
            let matches = |value: &str| {
                if ty != "n" {
                    return actual == value;
                }
                let (a, b) = (actual.parse::<f64>().unwrap(), value.parse::<f64>().unwrap());
                a.is_finite() && (a - b).abs() <= tol * a.abs().max(b.abs()).max(1.0)
            };
            let actual_type = cell.attribute("t").unwrap_or("n");
            if actual_type != ty || !matches(expected) {
                differences.insert(format!("{kind:?} {label} {addr}"));
                if strict || actual_type != ty || !matches(previous) {
                    failures.push(format!(
                        "{kind:?} {label} {addr}: Excel {ty} {expected}, previous {previous}, got {actual_type} {actual}"
                    ));
                }
            }
        };
        for name in ["grid", "edge", "extra", "float"] {
            let cases = suite(name);
            let input_name = if name == "edge" { "grid" } else { name };
            let inputs = suite(&format!("{input_name}_inputs"))[0]["values"].as_array().unwrap();
            let xml = calculate(kind, &grid(&cases, inputs), "H1");
            let doc = sheet::document(&xml).unwrap();
            for row in cases {
                let scalar = |v: &Value| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
                verify(
                    &doc,
                    name,
                    row["cell"].as_str().unwrap(),
                    row["excel"][0].as_str().unwrap(),
                    &scalar(&row["excel"][1]),
                    &scalar(&row["tool"][1]),
                    1e-10,
                );
            }
        }
        for name in ["subtotal", "variance"] {
            let formulas = &suite(&format!("{name}_formulas"))[0]["formulas"];
            for case in suite(name) {
                let xml = calculate(kind, &filtered(case, formulas), "G1");
                let doc = sheet::document(&xml).unwrap();
                let label = format!("{name} {}", case["mode"].as_str().unwrap());
                for (addr, pair) in case["values"].as_object().unwrap() {
                    let expected = pair[0].as_str().unwrap();
                    let ty = if expected.parse::<f64>().is_ok() { "n" } else { "str" };
                    verify(&doc, &label, addr, ty, expected, pair[1].as_str().unwrap(), 1e-12);
                }
            }
        }
    }
    assert_eq!(count, 1024);
    eprintln!("Excel reference: {} differences in {count} comparisons", differences.len());
    if !strict {
        let known: BTreeSet<String> = KNOWN.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
        if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/audit_regression_tests/excel_cases_known.txt");
            let head: String = KNOWN.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
            std::fs::write(path, head + &differences.iter().map(|k| format!("{k}\n")).collect::<String>()).unwrap();
        }
        failures.extend(differences.difference(&known).map(|k| format!("{k}: not in excel_cases_known.txt")));
        failures.extend(known.difference(&differences).map(|k| format!("{k}: matches Excel now, remove it from excel_cases_known.txt")));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn excel_reference_no_new_differences() {
    replay(false);
}

#[test]
#[ignore = "Strict Excel equality, open issues 87–96"]
fn excel_reference_strict() {
    replay(true);
}
