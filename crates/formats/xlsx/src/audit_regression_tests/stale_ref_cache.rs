//! Bug 98: a formula whose reference was deleted is saved as `Sheet!#REF!`. Excel evaluates it as #REF! and stores the
//! error; the product must store the error over the cached number instead of keeping the old result. The expected
//! results are the ones Excel saved (docs/office/excel-sheets-axes.md, bug 98).
use super::excel_axes::{run, saved, touch};
use super::*;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// Main!B2:B6 = 1..5. `Other` holds the given cells, each a formula cached with the stale number 2.
fn workbook(formulas: &[(&str, &str)]) -> Vec<u8> {
    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", "Main").unwrap();
    model.add_sheet("Other").unwrap();
    let bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    let mut pkg = Package::open(&bytes).unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let main: String = (2..=6).map(|r| format!(r#"<row r="{r}"><c r="B{r}"><v>{}</v></c></row>"#, r - 1)).collect();
    let other: String = formulas
        .iter()
        .enumerate()
        .map(|(i, (_, f))| {
            let r = i + 1;
            let f = designllm_package::xml::escape_text(f).unwrap();
            format!(r#"<row r="{r}"><c r="A{r}"><f>{f}</f><v>2</v></c></row>"#)
        })
        .collect();
    pkg.set_part(&parts[0], format!(r#"<worksheet xmlns="{NS}"><sheetData>{main}</sheetData></worksheet>"#).into_bytes()).unwrap();
    pkg.set_part(&parts[1], format!(r#"<worksheet xmlns="{NS}"><sheetData>{other}</sheetData></worksheet>"#).into_bytes()).unwrap();
    pkg.encode().unwrap()
}

fn names() -> Vec<String> {
    vec!["Main".into(), "Other".into()]
}

#[test]
fn deleted_reference_formulas_store_ref_error_over_stale_cache() {
    // Excel's saved results: #REF! for each of these after the referenced row or sheet was deleted.
    let formulas = [
        ("A1", "Main!#REF!"),
        ("A2", "'O''Brien'!#REF!"),
        ("A3", "SUM(Main!#REF!)"),
        ("A4", "Main!#REF!*2"),
    ];
    let input = workbook(&formulas);
    let out = run(&input, ArtifactKind::Xlsx, touch("x")).unwrap();
    let cells = saved(&out, &names());
    for (addr, formula) in formulas {
        let cell = &cells[&format!("Other!{addr}")];
        assert_eq!(cell["f"], json!(formula), "{addr}: formula text changed");
        assert_eq!(cell["t"], json!("e"), "{addr}: type");
        assert_eq!(cell["v"], json!("#REF!"), "{addr}: value");
    }
    // Saved, then read and saved again: the error and the formula text stay.
    let again = run(&out, ArtifactKind::Xlsx, touch("y")).unwrap();
    let cells = saved(&again, &names());
    for (addr, formula) in formulas {
        assert_eq!(cells[&format!("Other!{addr}")], json!({"t": "e", "v": "#REF!", "f": formula}), "{addr}: second save");
    }
}

#[test]
fn cut_overwrites_only_destination_references_and_copy_preserves_them() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for case in super::excel_axes::case_lines(include_str!("../../../../../docs/office/excel-axes.jsonl"))
            .into_iter().filter(|case| case["family"] == "move") {
            let (input, names) = super::excel_axes::source(&case, kind);
            let from = case["axes"]["from"].as_str().unwrap().to_owned();
            let to = case["axes"]["to"].as_str().unwrap().to_owned();
            let edit = |edit| Operation::EditOfficeObject { object_id: "1".into(), edit };
            let output = run(&input, kind, edit(OfficeEdit::MoveRange { from: from.clone(), to: to.clone() })).unwrap();
            let cells = saved(&output, &names);
            for (addr, cell) in case["excel"]["cells"].as_object().unwrap().iter().filter(|(_, v)| v.get("f").is_some()) {
                assert_eq!(&cells[addr], cell, "{from} to {to} at {addr}");
            }
            let copy = run(&input, kind, edit(OfficeEdit::CopyRange { from, to, mode: CopyMode::All })).unwrap();
            let copied = saved(&copy, &names);
            for (addr, cell) in saved(&input, &names).iter().filter(|(_, v)| v.get("f").is_some()) {
                assert_eq!(copied[addr]["f"], cell["f"]);
            }
        }
    }
}

#[test]
fn sum_over_three_sheets_feeds_an_ordinary_formula_before_and_after_deletion() {
    let kind = ArtifactKind::Xlsx;
    let (input, mut order) = super::excel_axes::source(&json!({
        "order": ["Sheet1", "Sheet2", "Sheet3", "Check"],
        "sheets": {
            "Sheet1": {"A1": 10}, "Sheet2": {"A1": 20}, "Sheet3": {"A1": 30},
            "Check": {"B1": "=SUM(Sheet1:Sheet3!A1)", "C1": "=B1*2"}
        }
    }), kind);
    let initial = run(&input, kind, touch("x")).unwrap();
    assert_eq!(saved(&initial, &order)["Check!C1"]["v"], "120");
    let removed = run(&initial, kind, Operation::RemovePage { page_id: "2".into() }).unwrap();
    order.remove(1);
    let cells = saved(&removed, &order);
    assert_eq!(cells["Check!B1"], json!({"t":"n", "f":"SUM(Sheet1:Sheet3!A1)", "v":"40"}));
    assert_eq!(cells["Check!C1"], json!({"t":"n", "f":"B1*2", "v":"80"}));
}
