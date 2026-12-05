//! Defined names through the import path (`read_calc`, which `from_bytes` uses to load a workbook), read from cells: the cells
//! of fixture 05 that use names, and each name of fixture 06 with check `engine` in
//! `testdata/06_sheet_scoped_names_truth.json`. The values are what Excel 16 ko-KR gives. The `known_limit` rows are not
//! asserted: their notes say what the cycle rules need. Array values and whole columns are not compared, because the name
//! list shows them as `{...}` rather than as one cell's value. `WbSeesLocal` is left out: its truth row says
//! `Sheet2!Local_Total*2`, but the file stores `Local_Total*2`.
use super::*;

const MEASURED_BOOK: &[u8] = include_bytes!("../testdata/06_sheet_scoped_names.xlsx");
const MEASURED_TRUTH: &str = include_str!("../testdata/06_sheet_scoped_names_truth.json");

/// True when a sheet-qualified reference in `formula` has a relative cell part, such as `Sheet1!B3`
/// (`Sheet1!$B$3` is absolute, `Sheet1!Local_Total` is a name).
fn has_relative_reference(formula: &str) -> bool {
    formula.split('!').skip(1).any(|after| {
        let letters = after.chars().take_while(|c| c.is_ascii_uppercase()).count();
        let digits = after[letters..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let next = after[letters + digits..].chars().next();
        (1..=3).contains(&letters)
            && digits > 0
            && !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

#[test]
fn fixture_05_cells_that_use_names_show_excel_values() {
    // Sheet2: B2 `TaxRate*SUM(Qty)` uses Sheet2's own TaxRate (0.25) and Qty (60); C2 `Local_Total+NetPrice`; D2 `세율*2`;
    // E2 `ConstPi*2`.
    let (model, _) = read_calc(include_bytes!("../testdata/05_defined_names.xlsx"), None).unwrap();
    let shown: Vec<String> = [2, 3, 4, 5]
        .iter()
        .map(|column| model.get_formatted_cell_value(1, 2, *column).unwrap())
        .collect();
    assert_eq!(shown, ["15", "17", "0.2", "12.56636"]);
}

#[test]
fn fixture_06_names_read_from_a_cell_show_the_values_excel_shows() {
    let truth: Value = serde_json::from_str(MEASURED_TRUTH).unwrap();
    let (mut model, _) = read_calc(MEASURED_BOOK, None).unwrap();
    // A name without a relative reference is read from a row below the data. A name with one is read from A1 of its
    // sheet, the cell Excel measured it from: a relative reference is taken from the cell that uses the name.
    let mut far: Vec<(String, String, u32, i32)> = Vec::new();
    let mut from_a1: Vec<(String, String, u32)> = Vec::new();
    for (index, item) in truth["names"].as_array().unwrap().iter().enumerate() {
        if item["check"].as_str() != Some("engine") {
            continue;
        }
        let Some(excel) = item["excel_value"].as_str() else {
            continue;
        };
        if excel.starts_with('{') {
            continue;
        }
        let name = item["name"].as_str().unwrap().to_owned();
        if name == "WbSeesLocal" {
            continue;
        }
        let sheet = match item["scope"].as_str() {
            Some("workbook" | "Sheet1") => 0,
            Some("Sheet2") => 1,
            _ => continue,
        };
        if has_relative_reference(item["refers_to"].as_str().unwrap_or_default()) {
            from_a1.push((name, excel.to_owned(), sheet));
        } else {
            let row = 1000 + index as i32;
            model
                .set_user_input(sheet, row, 1, format!("={name}"))
                .unwrap();
            far.push((name, excel.to_owned(), sheet, row));
        }
    }
    model.evaluate();
    // Read before A1 is written below: `Secret_Hidden` reads Sheet1!A1.
    let mut mismatches = Vec::new();
    for (name, excel, sheet, row) in &far {
        let shown = model.get_formatted_cell_value(*sheet, *row, 1).unwrap();
        if shown != *excel {
            mismatches.push(format!("{name}: Excel {excel:?}, cell {shown:?}"));
        }
    }
    for (name, excel, sheet) in &from_a1 {
        model
            .set_user_input(*sheet, 1, 1, format!("={name}"))
            .unwrap();
        model.evaluate();
        let shown = model.get_formatted_cell_value(*sheet, 1, 1).unwrap();
        if shown != *excel {
            mismatches.push(format!("{name} from A1: Excel {excel:?}, cell {shown:?}"));
        }
    }
    assert!(
        !far.is_empty() && !from_a1.is_empty(),
        "the truth file has engine rows of both kinds"
    );
    assert!(
        mismatches.is_empty(),
        "cells differ from Excel:\n{}",
        mismatches.join("\n")
    );
}
