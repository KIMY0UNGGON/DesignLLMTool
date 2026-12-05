//! Tests against Excel 16.0 (ko-KR) results in `truth/excel_truth.tsv`, and against the evaluator's edge cases.

use super::*;
use ironcalc::base::Model;

const TRUTH: &str = include_str!("truth/excel_truth.tsv");

fn put(model: &mut Model<'_>, row: i32, column: i32, input: &str) {
    model.set_user_input(0, row, column, input.to_owned()).unwrap();
}

/// The workbook of the Excel run: A1:C12 (rows 3 and 8 hidden) and the edge cases in D1:G3, on a sheet named `Data`.
fn truth_model() -> Model<'static> {
    let mut model = Model::new_empty("Truth", "en", "UTC", "en").unwrap();
    model.rename_sheet("Sheet1", "Data").unwrap();
    for row in 1..=12 {
        put(&mut model, row, 1, &row.to_string());
        if row != 11 {
            put(&mut model, row, 2, &(row * 10).to_string());
        }
        put(&mut model, row, 3, &row.to_string());
    }
    put(&mut model, 4, 2, "=1/0");
    put(&mut model, 6, 2, "t");
    put(&mut model, 9, 2, "=NA()");
    put(&mut model, 4, 3, "=SUBTOTAL(9,A1:A3)");
    put(&mut model, 6, 3, "=SUBTOTAL(9,A1:A3)+1");
    put(&mut model, 8, 3, "=1+SUBTOTAL(9,A1:A3)");
    put(&mut model, 10, 3, "=AGGREGATE(9,6,A1:A5)");
    put(&mut model, 1, 4, "=C4*2");
    put(&mut model, 1, 5, "5");
    put(&mut model, 1, 6, "a");
    put(&mut model, 2, 6, "b");
    put(&mut model, 3, 6, "c");
    put(&mut model, 1, 7, "TRUE");
    put(&mut model, 2, 7, "FALSE");
    model.set_row_hidden(0, 3, true).unwrap();
    model.set_row_hidden(0, 8, true).unwrap();
    model.evaluate();
    model
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-9 * expected.abs().max(1.0)
}

fn matches(kind: &str, expected: &str, actual: &Value) -> bool {
    match (kind, actual) {
        ("NUM", Value::Number(a)) => expected.parse::<f64>().is_ok_and(|e| close(*a, e)),
        ("STR", Value::Text(a)) => a == expected,
        ("ERR", Value::Error(a)) => a == expected,
        ("BOOL", Value::Bool(a)) => (expected == "TRUE") == *a,
        _ => false,
    }
}

#[test]
fn matches_excel_on_every_case() {
    let cases: Vec<(&str, &str, &str)> = TRUTH
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let mut parts = line.splitn(3, '\t');
            (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap())
        })
        .collect();
    let mut model = truth_model();
    for (index, (formula, _, _)) in cases.iter().enumerate() {
        put(&mut model, index as i32 + 1, 13, formula);
    }
    model.evaluate();
    apply(&mut model);
    let extents = extents(&model);
    let book = Book::new(&model, &[], &extents);
    let mut failures = Vec::new();
    for (index, (formula, kind, expected)) in cases.iter().enumerate() {
        let actual = book.value(0, index as i32 + 1, 13).unwrap();
        if !matches(kind, expected, &actual) {
            failures.push(format!("{formula}: excel {kind} {expected}, got {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn handles_both_functions_with_or_without_prefix() {
    assert!(handles("AGGREGATE"));
    assert!(handles("_xlfn.aggregate"));
    assert!(handles("dollar"));
    assert!(!handles("SUM"));
}

#[test]
fn evaluates_arguments_like_excel() {
    let model = truth_model();
    let extents = extents(&model);
    let book = Book::new(&model, &[], &extents);
    let eval = |text: &str| expr::scalar(&book, 0, text);
    assert_eq!(eval("1+2*3"), Some(Value::Number(7.0)));
    assert_eq!(eval("-2^2"), Some(Value::Number(4.0)));
    assert_eq!(eval("2^-1"), Some(Value::Number(0.5)));
    assert_eq!(eval("50%*4"), Some(Value::Number(2.0)));
    assert_eq!(eval("\"a\"\"b\"&\"c\""), Some(Value::Text("a\"bc".to_owned())));
    assert_eq!(eval("SUM(A1:A3,TRUE,\"2\")"), Some(Value::Number(9.0)));
    assert_eq!(eval("AVERAGE(H1:H3)"), Some(Value::Error("#DIV/0!".to_owned())));
    assert_eq!(eval("ROUND(1234.567,1)"), Some(Value::Number(1234.6)));
    assert_eq!(eval("INT(-1.5)"), Some(Value::Number(-2.0)));
    assert_eq!(eval("Data!C4"), Some(Value::Number(6.0)));
    assert_eq!(eval("#N/A+1"), Some(Value::Error("#N/A".to_owned())));
    assert_eq!(eval("1/0"), Some(Value::Error("#DIV/0!".to_owned())));
    assert_eq!(eval("\"x\"+1"), Some(Value::Error("#VALUE!".to_owned())));
}

#[test]
fn leaves_unsupported_expressions_unknown() {
    let model = truth_model();
    let extents = extents(&model);
    let book = Book::new(&model, &[], &extents);
    for text in ["A1=1", "LOG10(10)", "Missing!A1", "A1:A3", "{1,2}", "IF(A1,1,2)", "2.5.5"] {
        assert_eq!(expr::scalar(&book, 0, text), None, "{text}");
    }
    assert_eq!(expr::number(&book, 0, "TEXT(1,\"0\")"), None);
}

#[test]
fn unknown_arguments_mark_the_cell_unknown() {
    let mut model = Model::new_empty("Unknown", "en", "UTC", "en").unwrap();
    put(&mut model, 1, 1, "=AGGREGATE(9,6,IF(TRUE,A2:A3))");
    put(&mut model, 2, 1, "=DOLLAR(LOG10(100),2)&\"x\"");
    model.evaluate();
    apply(&mut model);
    assert_eq!(model.get_formatted_cell_value(0, 1, 1).unwrap(), "#NAME?");
    assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "#NAME?");
}
