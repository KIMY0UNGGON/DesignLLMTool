//! Tests against Excel 16.0 (ko-KR) results in `truth/excel_truth.tsv`, and against the evaluator's edge cases.

use super::*;
use ironcalc::base::Model;

const TRUTH: &str = include_str!("truth/excel_truth.tsv");

fn put(model: &mut Model<'_>, row: i32, column: i32, input: &str) {
    // Feed formula literals through the same entry path as a user typing them into a worksheet.
    let text = if input.starts_with('=') { crate::sheet::user_input(input, "General", 0.0).unwrap().text } else { input.to_owned() };
    model.set_user_input(0, row, column, text).unwrap();
}

#[test]
fn long_chain_keeps_independent_results() {
    let mut model = Model::new_empty("Chain", "en", "UTC", "en").unwrap();
    for (row, col, text) in [(1, 1, "1"), (2, 1, "2"), (1, 2, "=AGGREGATE(9,6,A1:A2)"), (2, 3, "=IFERROR(B1,0)"), (1, 4, "1")] {
        put(&mut model, row, col, text);
    }
    for row in 2..=39 {
        put(&mut model, row, 4, &format!("=AGGREGATE(9,4,D{}:D{})+1", row - 1, row - 1));
    }
    model.evaluate();
    apply(&mut model);
    for (row, col, expected) in [(1, 2, "3"), (2, 3, "3"), (39, 4, "39")] {
        assert_eq!(model.get_formatted_cell_value(0, row, col).unwrap(), expected);
    }
}

#[test]
fn nonconvergent_cycle_does_not_invalidate_independent_cell() {
    let mut model = Model::new_empty("Cycle", "en", "UTC", "en").unwrap();
    put(&mut model, 1, 1, "=AGGREGATE(9,6,A1:A1)+1");
    put(&mut model, 1, 2, "=AGGREGATE(9,6,C1:C2)");
    put(&mut model, 1, 3, "1");
    put(&mut model, 2, 3, "2");
    model.evaluate();
    assert!(!apply(&mut model));
    assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "3");
    assert_eq!(model.get_formatted_cell_value(0, 1, 1).unwrap(), "#NAME?");
}

#[test]
fn unknown_argument_result_is_not_a_trusted_calculation() {
    let mut model = Model::new_empty("Unknown dependency", "en", "UTC", "en").unwrap();
    put(&mut model, 1, 1, "=NONEXISTENT(1)");
    put(&mut model, 1, 2, "=DOLLAR(A1,2)");
    model.evaluate();
    assert!(!apply(&mut model));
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
    // An array condition is not decided here, so the IF stays unknown.
    put(&mut model, 1, 1, "=AGGREGATE(9,6,IF(A2:A3>0,A2:A3))");
    put(&mut model, 2, 1, "=DOLLAR(LOG10(100),2)&\"x\"");
    model.evaluate();
    assert!(!apply(&mut model));
    assert_eq!(model.get_formatted_cell_value(0, 1, 1).unwrap(), "#NAME?");
    assert_eq!(model.get_formatted_cell_value(0, 2, 1).unwrap(), "#NAME?");
}

/// A model with `cells` (row, column, input) on its first sheet and `hidden` rows, evaluated with the special functions
/// applied. The flag is what `apply` reports: every call resolved.
fn computed(cells: &[(i32, i32, String)], hidden: &[i32]) -> (Model<'static>, bool) {
    let mut model = Model::new_empty("Case", "en", "UTC", "en").unwrap();
    for (row, column, input) in cells {
        put(&mut model, *row, *column, input);
    }
    for &row in hidden {
        model.set_row_hidden(0, row, true).unwrap();
    }
    model.evaluate();
    let complete = apply(&mut model);
    (model, complete)
}

fn cells(list: &[(i32, i32, &str)]) -> Vec<(i32, i32, String)> {
    list.iter().map(|&(row, column, input)| (row, column, input.to_owned())).collect()
}

fn value_at(model: &Model<'_>, row: i32, column: i32) -> Value {
    let extents = extents(model);
    Book::new(model, &[], &extents).value(0, row, column).unwrap()
}

/// `raw × 10^-scale` as decimal text: `decimal_text(2675, 3)` is `"2.675"`.
fn decimal_text(raw: u64, scale: u32) -> String {
    let digits = format!("{raw:0>width$}", width = scale as usize + 1);
    let (integer, fraction) = digits.split_at(digits.len() - scale as usize);
    if fraction.is_empty() { integer.to_owned() } else { format!("{integer}.{fraction}") }
}

/// The ko-KR DOLLAR text of `units × 10^-places`, built from integers.
fn currency(units: u64, places: u32, negative: bool) -> String {
    let scale = 10u64.pow(places);
    let integer = (units / scale).to_string();
    let mut grouped = String::new();
    for (index, digit) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let fraction = if places == 0 { String::new() } else { format!(".{:0>width$}", units % scale, width = places as usize) };
    format!("{}₩{grouped}{fraction}", if negative { "-" } else { "" })
}

/// Bug 61. Excel 16 gives `₩2.68` for `DOLLAR(2.675,2)`, and the same half-away rounding for 1.005, 1.015, 9.995,
/// 0.145 and their negatives. Generated ties at 0 to 3 places, values typed just below them, DOLLAR of a nested ROUND,
/// and IF cells that compare the DOLLAR text must all agree with integer arithmetic.
#[test]
fn dollar_rounds_decimal_ties_half_away_and_feeds_dependent_ifs() {
    let mut list = Vec::new();
    let mut expected = Vec::new();
    let mut row = 0;
    for places in 0..=3u32 {
        for kept in (0..24u64).map(|n| n * n * 7_919 + n * 13 + 1) {
            for negative in [false, true] {
                row += 1;
                let sign = if negative { "-" } else { "" };
                let tie = format!("{sign}{}", decimal_text(kept * 10 + 5, places + 1));
                let up = currency(kept + 1, places, negative);
                // `kept`, then 4 and nines up to 15 significant digits: still below the tie.
                let nines = 14 - kept.to_string().len();
                let point = if places == 0 { "." } else { "" };
                let below = format!("{sign}{}{point}4{}", decimal_text(kept, places), "9".repeat(nines));
                let down = currency(kept, places, negative);
                list.push((row, 1, format!("=DOLLAR({tie},{places})")));
                list.push((row, 2, format!("=IF(DOLLAR({tie},{places})=\"{up}\",1,0)")));
                list.push((row, 3, format!("=DOLLAR(ROUND({tie},{places}),{places})")));
                list.push((row, 4, format!("=DOLLAR({below},{places})")));
                list.push((row, 5, format!("=IF(DOLLAR({below},{places})=\"{down}\",1,0)")));
                expected.push((row, up, down));
            }
        }
    }
    let (model, complete) = computed(&list, &[]);
    assert!(complete);
    for (row, up, down) in expected {
        assert_eq!(value_at(&model, row, 1), Value::Text(up.clone()), "{}", list[(row as usize - 1) * 5].2);
        assert_eq!(value_at(&model, row, 2), Value::Number(1.0), "{}", list[(row as usize - 1) * 5 + 1].2);
        assert_eq!(value_at(&model, row, 3), Value::Text(up), "{}", list[(row as usize - 1) * 5 + 2].2);
        assert_eq!(value_at(&model, row, 4), Value::Text(down), "{}", list[(row as usize - 1) * 5 + 3].2);
        assert_eq!(value_at(&model, row, 5), Value::Number(1.0), "{}", list[(row as usize - 1) * 5 + 4].2);
    }
}

/// The values measured in the Excel 16 run for bug 61, with the dependent formulas of `audit.py --dependent`.
#[test]
fn dollar_matches_the_measured_excel_boundaries() {
    let measured = [
        ("2.675", "₩2.68"), ("-2.675", "-₩2.68"), ("1.005", "₩1.01"), ("-1.005", "-₩1.01"), ("1.015", "₩1.02"),
        ("-1.015", "-₩1.02"), ("9.995", "₩10.00"), ("-9.995", "-₩10.00"), ("0.145", "₩0.15"), ("-0.145", "-₩0.15"),
        ("0.005", "₩0.01"), ("-0.005", "-₩0.01"),
    ];
    let mut list: Vec<(i32, i32, String)> = measured
        .iter()
        .enumerate()
        .map(|(index, (value, _))| (index as i32 + 1, 1, format!("=DOLLAR({value},2)")))
        .collect();
    list.extend(cells(&[
        (1, 2, "=IF(DOLLAR(2.675,2)=\"₩2.68\",1,0)"),
        (2, 2, "=DOLLAR(2.675,2)=\"₩2.68\""),
        (3, 2, "=IF(DOLLAR(-1.005,2)=\"-₩1.01\",\"correct\",\"incorrect\")"),
        (4, 2, "=DOLLAR(ROUND(2.675,2),2)"),
        (5, 2, "=DOLLAR(1250,-2)"),
        (6, 2, "=DOLLAR(-1250,-2)"),
        (7, 2, "=DOLLAR(-2.5,0)"),
    ]));
    let (model, complete) = computed(&list, &[]);
    assert!(complete);
    for (index, (value, text)) in measured.iter().enumerate() {
        assert_eq!(value_at(&model, index as i32 + 1, 1), Value::Text((*text).to_owned()), "DOLLAR({value},2)");
    }
    assert_eq!(value_at(&model, 1, 2), Value::Number(1.0));
    assert_eq!(value_at(&model, 2, 2), Value::Bool(true));
    assert_eq!(value_at(&model, 3, 2), Value::Text("correct".to_owned()));
    assert_eq!(value_at(&model, 4, 2), Value::Text("₩2.68".to_owned()));
    assert_eq!(value_at(&model, 5, 2), Value::Text("₩1,300".to_owned()));
    assert_eq!(value_at(&model, 6, 2), Value::Text("-₩1,300".to_owned()));
    assert_eq!(value_at(&model, 7, 2), Value::Text("-₩3".to_owned()));
}

/// Typed literals are cut to 15 digits as Excel reads them; results of inner calls keep their full value.
#[test]
fn typed_literals_are_cut_but_inner_results_are_not() {
    let (model, complete) = computed(
        &cells(&[
            (1, 1, "=2/3"),
            (1, 2, "=DOLLAR(AGGREGATE(9,4,A1),15)"),
            (1, 3, "=DOLLAR(A1,15)"),
            (2, 2, "=DOLLAR(0.12345678901234567,15)"),
            (2, 3, "=DOLLAR(0.123456789012345,15)"),
        ]),
        &[],
    );
    assert!(complete);
    assert_eq!(value_at(&model, 1, 2), value_at(&model, 1, 3));
    assert_eq!(value_at(&model, 2, 2), value_at(&model, 2, 3));
}

#[test]
fn decides_if_conditions_like_excel() {
    let (model, _) = computed(&cells(&[(1, 1, "10"), (3, 1, "abc"), (4, 1, "TRUE"), (5, 1, "=1/0")]), &[]);
    let extents = extents(&model);
    let book = Book::new(&model, &[], &extents);
    let decide = |text: &str| expr::condition(&book, 0, text).and_then(Result::ok);
    for (text, expected) in [
        ("A1>0", true),
        ("A1 >= 10", true),
        ("A1<>10", false),
        ("A1<=9.5", false),
        ("-A1<0", true),
        ("1+1=2", true),
        ("A1", true),
        ("A2", false),
        ("A2=0", true),
        ("A2=\"\"", true),
        ("A2=FALSE", true),
        ("A3=\"ABC\"", true),
        ("A3<\"abd\"", true),
        ("A1<A3", true),
        ("A4>A3", true),
        ("A4=1", false),
        ("A1=\"10\"", false),
    ] {
        assert_eq!(decide(text), Some(expected), "{text}");
    }
    for text in ["A5>0", "A3", "A1:A2>0", "A1=A1=TRUE", "\"가\"<\"나\"", "\"a-b\"<\"ab\"", "0.1+0.2=0.3", "AND(A1>0)", ""] {
        assert_eq!(decide(text), None, "{text}");
    }
}

/// Bug 63, the Excel 16 trace: with A2 = 2, `AGGREGATE(9,6,IF(A1>0,A1:A2,0))` and `IFERROR` of it are 3 for A1 = 1
/// and 12 for A1 = 10, like the plain range.
#[test]
fn aggregate_follows_the_reference_an_if_chooses() {
    for (a1, total) in [("1", 3.0), ("10", 12.0)] {
        let (model, complete) = computed(
            &cells(&[
                (1, 1, a1),
                (2, 1, "2"),
                (3, 2, "=AGGREGATE(9,6,IF(A1>0,A1:A2,0))"),
                (4, 2, "=IFERROR(B3,777)"),
                (8, 2, "=AGGREGATE(9,6,(A1:A2))"),
                (10, 2, "=IFERROR(AGGREGATE(9,6,IF(A1>0,A1:A2,0)),777)"),
            ]),
            &[],
        );
        assert!(complete, "A1 = {a1}");
        for row in [3, 4, 8, 10] {
            assert_eq!(value_at(&model, row, 2), Value::Number(total), "A1 = {a1}, B{row}");
        }
    }
}

/// Every reference-form function and option gives through IF, parentheses and nested IF what it gives for the plain
/// range, including errors in the range (kept by option 4, skipped by 6) and hidden rows (skipped by 5).
#[test]
fn aggregate_if_references_match_the_plain_range() {
    let datasets: [[&str; 5]; 2] = [["3", "-2.5", "7", "=1/0", "11"], ["0.5", "4", "4", "9", "x"]];
    for data in datasets {
        let mut list: Vec<(i32, i32, String)> = Vec::new();
        for (index, value) in data.iter().enumerate() {
            list.push((index as i32 + 1, 1, (*value).to_owned()));
            list.push((index as i32 + 1, 3, format!("{}", index * 100)));
        }
        let mut row = 0;
        for function in 1..=13 {
            for option in [4, 5, 6] {
                row += 1;
                list.push((row, 4, format!("=AGGREGATE({function},{option},A1:A5)")));
                list.push((row, 5, format!("=AGGREGATE({function},{option},IF(A1>0,A1:A5,0))")));
                list.push((row, 6, format!("=AGGREGATE({function},{option},IF(A1<0,C1:C5,(A1:A5)))")));
                list.push((row, 7, format!("=AGGREGATE({function},{option},IF(A1>0,IF(A1=\"x\",C1:C5,A1:A5)))")));
            }
        }
        let (model, complete) = computed(&list, &[3]);
        assert!(complete, "{data:?}");
        for row in 1..=row {
            let plain = value_at(&model, row, 4);
            for column in 5..=7 {
                assert_eq!(value_at(&model, row, column), plain, "{data:?} row {row} column {column}");
            }
        }
        if data.contains(&"=1/0") {
            // SUM (function 9) is row 25 with option 4 and row 27 with option 6.
            assert_eq!(value_at(&model, 25, 4), Value::Error("#DIV/0!".to_owned()));
            assert!(matches!(value_at(&model, 27, 4), Value::Number(_)));
        }
    }
}

#[test]
fn reads_references_from_parentheses_and_if() {
    let (model, _) = computed(&cells(&[(1, 1, "1"), (2, 1, "2")]), &[]);
    let extents = extents(&model);
    let book = Book::new(&model, &[], &extents);
    let area = |text: &str| expr::reference_expression(&book, 0, text).and_then(Result::ok).map(|a| (a.top, a.left, a.bottom, a.right));
    assert_eq!(area("if(A1>0, (A1:A2) ,B1)"), Some((1, 1, 2, 1)));
    assert_eq!(area("IF(A1>1,A1:A2,IF(A2=2,B1:B3,C1))"), Some((1, 2, 3, 2)));
    assert_eq!(area("((B2))"), Some((2, 2, 2, 2)));
    for text in ["IF(A1>0,A1:A2,0,1)", "IF(A1>0)", "IF()", "(A1:A2)+1", "(A1:A2", "IF (A1>0,A1:A2)", "IF(A1>0,1,A1:A2)"] {
        assert_eq!(area(text), None, "{text}");
    }
}

#[test]
fn aggregate_distinguishes_a_scalar_branch_from_an_unknown_reference() {
    for (arg, expected) in [
        ("IF(A1>5,A1:A2,0)", "#VALUE!"), ("IF(A1>5,A1:A2)", "#VALUE!"),
        ("IF(A1>0,,A1:A2)", "#VALUE!"), ("IF(A3>0,A1:A2,0)", "#DIV/0!"),
        ("IF(A4,A1:A2,0)", "#VALUE!"), ("IF(FALSE,A1:A2,1/0)", "#DIV/0!"),
        ("A1:A2*2", "#VALUE!"),
    ] {
        let formula = format!("=AGGREGATE(9,6,{arg})");
        let (model, complete) = computed(
            &cells(&[(1, 1, "1"), (2, 1, "2"), (3, 1, "=1/0"), (4, 1, "t"), (1, 2, &formula), (2, 2, "=IFERROR(B1,777)")]), &[]);
        assert!(complete, "{arg}");
        assert_eq!(value_at(&model, 1, 2), Value::Error(expected.into()), "{arg}");
        assert_eq!(value_at(&model, 2, 2), Value::Number(777.0));
    }
}

#[test]
fn aggregate_if_without_a_decided_reference_stays_unknown() {
    for formula in [
        "=AGGREGATE(9,6,IF(A1:A2>0,A1:A2,0))",
        "=AGGREGATE(9,6,IF(A1>0,A1:A2,0)+1)",
        "=AGGREGATE(9,6,IF(\"가\"<\"나\",A1:A2,0))",
        "=AGGREGATE(14,6,IF(A1>0,A1:A2),1)",
    ] {
        let (model, complete) =
            computed(&cells(&[(1, 1, "1"), (2, 1, "2"), (3, 1, "=1/0"), (4, 1, "t"), (1, 2, formula)]), &[]);
        assert!(!complete, "{formula}");
        assert_eq!(value_at(&model, 1, 2), Value::Error("#NAME?".to_owned()), "{formula}");
    }
}
