//! Defined names through the import path (`read_calc`, which `from_bytes` uses to load a workbook), read from cells: the cells
//! of fixture 05 that use names, and each name of fixture 06 with check `engine` in
//! `testdata/06_sheet_scoped_names_truth.json`. The values are what Excel 16 ko-KR gives. Array values and whole columns are
//! not compared, because the name list shows them as `{...}` rather than as one cell's value. The names that read a loop of
//! the file are not compared here either (`LOOP_READERS`).
use super::*;

const MEASURED_BOOK: &[u8] = include_bytes!("../testdata/06_sheet_scoped_names.xlsx");
const MEASURED_TRUTH: &str = include_str!("../testdata/06_sheet_scoped_names_truth.json");

/// Names that read a loop of the file. Their value is the one Evaluate gives on a fresh open (`name_values_tests`). A formula typed
/// into a cell that reads a loop shows 0 instead (`a_cell_entered_on_a_cycle_of_a_file_shows_zero`), so this test skips them.
const LOOP_READERS: [&str; 2] = ["CircWb", "L1_Circ"];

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
        if LOOP_READERS.contains(&name.as_str()) {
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

/// Rows of a sheet XML from `(address, formula, cached value)` triples: each cell goes into the row its address names.
/// A cell with a formula and no cached value is written without `<v>`, as a file from another application may hold it.
fn sheet_rows(cells: &[(&str, Option<&str>, Option<&str>)]) -> String {
    let mut rows: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for (address, formula, cached) in cells {
        let row: u32 = address.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap();
        let mut body = String::new();
        if let Some(formula) = formula {
            body.push_str(&format!("<f>{formula}</f>"));
        }
        if let Some(cached) = cached {
            body.push_str(&format!("<v>{cached}</v>"));
        }
        rows.entry(row).or_default().push_str(&format!(r#"<c r="{address}">{body}</c>"#));
    }
    let body: String = rows.iter().map(|(row, cells)| format!(r#"<row r="{row}">{cells}</row>"#)).collect();
    format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{body}</sheetData></worksheet>"#)
}

fn sheet_book(cells: &[(&str, Option<&str>, Option<&str>)]) -> Vec<u8> {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    pkg.set_part("xl/worksheets/sheet1.xml", sheet_rows(cells).into_bytes()).unwrap();
    pkg.encode().unwrap()
}

#[test]
fn fixture_06_cycles_show_the_empty_text_excel_shows() {
    // Measured: the four cycles of fixture 06 are not calculated on open, and the file has no cached value for them, so Excel shows
    // empty text in each cycle cell (Sheet2 D6, D7; Sheet1 C20, C21).
    let (model, _) = read_calc(MEASURED_BOOK, None).unwrap();
    let shown: Vec<String> = [(1, 6, 4), (1, 7, 4), (0, 20, 3), (0, 21, 3)]
        .iter()
        .map(|(sheet, row, column)| model.get_formatted_cell_value(*sheet, *row, *column).unwrap())
        .collect();
    assert_eq!(shown, ["", "", "", ""]);
}

#[test]
fn a_cell_that_uses_a_name_that_reads_a_local_name_gets_the_bound_value() {
    // Excel binds `WbSeesLocal` (stored as `Local_Total*2`) to Sheet2's Local_Total when it opens the file, so the cell shows
    // 14 (measured in testdata/06_sheet_scoped_names_truth.json and 07_local_name_binding_truth.json).
    let (mut model, _) = read_calc(MEASURED_BOOK, None).unwrap();
    model.set_user_input(1, 1000, 1, "=WbSeesLocal".to_owned()).unwrap();
    model.set_user_input(1, 1001, 1, "=LocalDouble".to_owned()).unwrap();
    model.evaluate();
    assert_eq!(model.get_formatted_cell_value(1, 1000, 1).unwrap(), "14");
    assert_eq!(model.get_formatted_cell_value(1, 1001, 1).unwrap(), "#NAME?", "the first reference stays unbound");
}

#[test]
fn a_cell_entered_on_a_cycle_of_a_file_shows_zero() {
    // Measured in Excel: a formula entered where it reads a cycle is not calculated, and a new cell shows 0.
    let (mut model, _) = read_calc(MEASURED_BOOK, None).unwrap();
    model.set_user_input(1, 1001, 1, "=D6".to_owned()).unwrap();
    model.evaluate();
    assert_eq!(model.get_formatted_cell_value(1, 1001, 1).unwrap(), "0");
}

#[test]
fn a_file_with_cached_values_keeps_them_on_a_cycle_and_recalculates_the_rest() {
    // The cycle A1/B1, a self-cycle A2, and readers A3, A4 (of A1) and A7 (of A3) keep their cached values, as Excel does on
    // open; A6 = A5*2 has a stale cache and is calculated.
    let bytes = sheet_book(&[
        ("A1", Some("B1+1"), Some("5")),
        ("B1", Some("A1+1"), Some("7")),
        ("A2", Some("A2+1"), Some("3")),
        ("A3", Some("A1*2"), Some("10")),
        ("A4", Some("A1+1"), Some("6")),
        ("A5", None, Some("5")),
        ("A6", Some("A5*2"), Some("999")),
        ("A7", Some("A3+1"), Some("11")),
    ]);
    let (model, _) = read_calc(&bytes, None).unwrap();
    let shown: Vec<String> = (1..=7).map(|row| model.get_formatted_cell_value(0, row, 1).unwrap()).collect();
    assert_eq!(shown, ["5", "3", "10", "6", "5", "10", "11"]);
}

#[test]
fn a_file_without_cached_values_shows_empty_text_on_a_cycle_and_its_readers() {
    // Measured in Excel: without a cached value the cycle cells and what reads them show empty text; A6 = A5*2 is calculated.
    let bytes = sheet_book(&[
        ("A1", Some("B1+1"), None),
        ("B1", Some("A1+1"), None),
        ("A2", Some("A2+1"), None),
        ("A3", Some("A1*2"), None),
        ("A5", None, Some("5")),
        ("A6", Some("A5*2"), None),
        ("A7", Some("A3+1"), None),
    ]);
    let (model, _) = read_calc(&bytes, None).unwrap();
    let shown: Vec<String> = [1, 2, 3, 6, 7].iter().map(|row| model.get_formatted_cell_value(0, *row, 1).unwrap()).collect();
    assert_eq!(shown, ["", "", "", "10", ""]);
}
