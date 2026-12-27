//! Pivot tests (X5-F). The layout expectations are the cell texts Excel 16 (Korean) shows for the 5-row source table below; they were
//! measured with COM in `target/agile/x5/p/p_exp2.py` and `p_exp3.py` (cases c01..c18 and d01..d10).
use super::pivot_layout::{compute, compute_keeping_order, number_text, Cell, Key, Layout, Out, Source};
use super::*;
#[path = "pivot_regression_tests.rs"]
mod regression;
use designllm_contracts::{
    OfficeEdit, WorkbookPivotFilter, WorkbookPivotFunction, WorkbookPivotLayout, WorkbookPivotPage, WorkbookPivotShowAs, WorkbookPivotSort,
    WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotTable, WorkbookPivotValue,
};

fn text(value: &str) -> Key {
    Key::Text(value.into())
}

fn num(value: f64) -> Key {
    Key::Number(value)
}

/// The source of the layout experiments: 지역, 제품, 매출, 수량.
fn source() -> Source {
    let rows = [("서울", "A", 10.0, 1.0), ("서울", "B", 20.0, 2.0), ("부산", "A", 30.0, 3.0), ("부산", "B", 5.0, 4.0), ("서울", "A", 7.0, 5.0)];
    Source {
        fields: ["지역", "제품", "매출", "수량"].map(String::from).to_vec(),
        records: rows.iter().map(|(a, b, c, d)| vec![text(a), text(b), num(*c), num(*d)]).collect(),
    }
}

fn value(field: &str, function: WorkbookPivotFunction) -> WorkbookPivotValue {
    WorkbookPivotValue { field: field.into(), function, name: None, number_format: None, show_as: WorkbookPivotShowAs::None }
}

fn spec(rows: &[&str], columns: &[&str], values: Vec<WorkbookPivotValue>) -> WorkbookPivotSpec {
    WorkbookPivotSpec {
        rows: rows.iter().map(|s| s.to_string()).collect(),
        columns: columns.iter().map(|s| s.to_string()).collect(),
        values,
        ..Default::default()
    }
}

/// The text a cell shows: percentages with two decimals, two-decimal formats, and General numbers.
fn shown(cell: &Cell) -> String {
    match &cell.value {
        Out::Blank => ".".into(),
        Out::Text(t) => t.clone(),
        Out::Number(v) => match cell.number_format.as_deref() {
            Some("0.00%") => format!("{:.2}%", v * 100.0),
            Some("#,##0.00") => format!("{v:.2}"),
            _ => number_text(*v),
        },
    }
}

/// The rendered body: one `|`-separated line per row.
fn grid(spec: &WorkbookPivotSpec) -> Vec<String> {
    let layout = compute(&source(), spec).expect("layout");
    layout.body.iter().map(|row| row.iter().map(shown).collect::<Vec<_>>().join(" | ")).collect()
}

fn expect(actual: Vec<String>, expected: &[&str]) {
    let expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    assert_eq!(actual, expected);
}

#[test]
fn c01_row_field_sum_has_grand_row() {
    let s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 35", "서울 | 37", "총합계 | 72"]);
}

#[test]
fn c02_two_row_fields_compact_subtotal_on_parent_row() {
    let s = spec(&["지역", "제품"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 35", "A | 30", "B | 5", "서울 | 37", "A | 17", "B | 20", "총합계 | 72"]);
}

#[test]
fn c03_column_field_with_two_values_nests_values_and_grand_per_value() {
    let s = spec(
        &["지역"],
        &["제품"],
        vec![value("매출", WorkbookPivotFunction::Sum), value("수량", WorkbookPivotFunction::Count)],
    );
    expect(
        grid(&s),
        &[
            ". | 열 레이블 | . | . | . | . | .",
            ". | A | . | B | . | 전체 합계 : 매출 | 전체 개수 : 수량",
            "행 레이블 | 합계 : 매출 | 개수 : 수량 | 합계 : 매출 | 개수 : 수량 | . | .",
            "부산 | 30 | 1 | 5 | 1 | 35 | 2",
            "서울 | 17 | 2 | 20 | 1 | 37 | 3",
            "총합계 | 47 | 3 | 25 | 2 | 72 | 5",
        ],
    );
}

#[test]
fn c04_two_values_without_columns_caption_in_header_row() {
    let s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum), value("수량", WorkbookPivotFunction::Sum)]);
    expect(grid(&s), &["행 레이블 | 합계 : 매출 | 합계 : 수량", "부산 | 35 | 7", "서울 | 37 | 8", "총합계 | 72 | 15"]);
}

#[test]
fn c05_grand_row_off_removes_total_row() {
    let mut s = spec(&["지역", "제품"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.column_grand_totals = false;
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 35", "A | 30", "B | 5", "서울 | 37", "A | 17", "B | 20"]);
}

#[test]
fn c06_subtotal_off_leaves_parent_row_blank() {
    let mut s = spec(&["지역", "제품"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.subtotals_off = vec!["지역".into()];
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | .", "A | 30", "B | 5", "서울 | .", "A | 17", "B | 20", "총합계 | 72"]);
}

#[test]
fn c07_tabular_subtotal_after_group_with_summary_label() {
    let mut s = spec(&["지역", "제품"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.layout = WorkbookPivotLayout::Tabular;
    expect(
        grid(&s),
        &["지역 | 제품 | 합계 : 매출", "부산 | A | 30", ". | B | 5", "부산 요약 | . | 35", "서울 | A | 17", ". | B | 20", "서울 요약 | . | 37", "총합계 | . | 72"],
    );
}

#[test]
fn c08_outline_subtotal_on_parent_row_and_labels_per_column() {
    let mut s = spec(&["지역", "제품"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.layout = WorkbookPivotLayout::Outline;
    expect(
        grid(&s),
        &["지역 | 제품 | 합계 : 매출", "부산 | . | 35", ". | A | 30", ". | B | 5", "서울 | . | 37", ". | A | 17", ". | B | 20", "총합계 | . | 72"],
    );
}

#[test]
fn c09_average_with_number_format() {
    let mut value = value("매출", WorkbookPivotFunction::Average);
    value.name = Some("평균 매출".into());
    value.number_format = Some("#,##0.00".into());
    let s = spec(&["지역"], &[], vec![value]);
    expect(grid(&s), &["행 레이블 | 평균 매출", "부산 | 17.50", "서울 | 12.33", "총합계 | 14.40"]);
}

#[test]
fn c10_page_field_does_not_enter_the_body() {
    let mut s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.pages = vec![WorkbookPivotPage { field: "제품".into(), item: None }];
    let layout = compute(&source(), &s).expect("layout");
    assert_eq!(layout.page_rows(), 2);
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 35", "서울 | 37", "총합계 | 72"]);
}

#[test]
fn c10b_selected_page_item_filters_records() {
    let mut s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.pages = vec![WorkbookPivotPage { field: "제품".into(), item: Some("B".into()) }];
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 5", "서울 | 20", "총합계 | 25"]);
}

#[test]
fn c11_percent_of_grand_total() {
    let mut value = value("매출", WorkbookPivotFunction::Sum);
    value.show_as = WorkbookPivotShowAs::PercentOfTotal;
    let s = spec(&["지역"], &[], vec![value]);
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "부산 | 48.61%", "서울 | 51.39%", "총합계 | 100.00%"]);
}

#[test]
fn c12_percent_of_column() {
    let mut value = value("매출", WorkbookPivotFunction::Sum);
    value.show_as = WorkbookPivotShowAs::PercentOfColumn;
    let s = spec(&["지역"], &["제품"], vec![value]);
    expect(
        grid(&s),
        &[
            "합계 : 매출 | 열 레이블 | . | .",
            "행 레이블 | A | B | 총합계",
            "부산 | 63.83% | 20.00% | 48.61%",
            "서울 | 36.17% | 80.00% | 51.39%",
            "총합계 | 100.00% | 100.00% | 100.00%",
        ],
    );
}

#[test]
fn c13_percent_of_row() {
    let mut value = value("매출", WorkbookPivotFunction::Sum);
    value.show_as = WorkbookPivotShowAs::PercentOfRow;
    let s = spec(&["지역"], &["제품"], vec![value]);
    expect(
        grid(&s),
        &[
            "합계 : 매출 | 열 레이블 | . | .",
            "행 레이블 | A | B | 총합계",
            "부산 | 85.71% | 14.29% | 100.00%",
            "서울 | 45.95% | 54.05% | 100.00%",
            "총합계 | 65.28% | 34.72% | 100.00%",
        ],
    );
}

#[test]
fn c14_descending_sort_on_row_field() {
    let mut s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.sorts = vec![WorkbookPivotSort { field: "지역".into(), descending: true }];
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "서울 | 37", "부산 | 35", "총합계 | 72"]);
}

#[test]
fn c15_hidden_item_is_left_out_and_total_follows() {
    let mut s = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.filters = vec![WorkbookPivotFilter { field: "지역".into(), hidden: vec!["부산".into()] }];
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "서울 | 37", "총합계 | 37"]);
}

#[test]
fn c16_two_row_fields_and_numeric_column_field() {
    let s = spec(&["지역", "제품"], &["수량"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    expect(
        grid(&s),
        &[
            "합계 : 매출 | 열 레이블 | . | . | . | . | .",
            "행 레이블 | 1 | 2 | 3 | 4 | 5 | 총합계",
            "부산 | . | . | 30 | 5 | . | 35",
            "A | . | . | 30 | . | . | 30",
            "B | . | . | . | 5 | . | 5",
            "서울 | 10 | 20 | . | . | 7 | 37",
            "A | 10 | . | . | . | 7 | 17",
            "B | . | 20 | . | . | . | 20",
            "총합계 | 10 | 20 | 30 | 5 | 7 | 72",
        ],
    );
}

#[test]
fn c17_numeric_row_field_sorts_numerically() {
    let s = spec(&["수량"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    expect(grid(&s), &["행 레이블 | 합계 : 매출", "1 | 10", "2 | 20", "3 | 30", "4 | 5", "5 | 7", "총합계 | 72"]);
}

#[test]
fn c18_count_on_row_field_only() {
    let s = spec(&["제품"], &[], vec![value("수량", WorkbookPivotFunction::Count)]);
    expect(grid(&s), &["행 레이블 | 개수 : 수량", "A | 3", "B | 2", "총합계 | 5"]);
}

#[test]
fn d01_two_column_fields_compact_with_subtotals_to_the_right() {
    let s = spec(&["지역"], &["제품", "수량"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    expect(
        grid(&s),
        &[
            "합계 : 매출 | 열 레이블 | . | . | . | . | . | . | .",
            ". | A | . | . | A 요약 | B | . | B 요약 | 총합계",
            "행 레이블 | 1 | 3 | 5 | . | 2 | 4 | . | .",
            "부산 | . | 30 | . | 30 | . | 5 | 5 | 35",
            "서울 | 10 | . | 7 | 17 | 20 | . | 20 | 37",
            "총합계 | 10 | 30 | 7 | 47 | 20 | 5 | 25 | 72",
        ],
    );
}

/// Checks the leading rows only. Used where the Excel measurement covers part of the body (the grand total row of d02 was not captured).
fn expect_prefix(actual: Vec<String>, expected: &[&str]) {
    assert!(actual.len() >= expected.len(), "{actual:?}");
    expect(actual[..expected.len()].to_vec(), expected);
}

#[test]
fn d02_three_row_fields_tabular_repeat_labels_off() {
    let s = WorkbookPivotSpec {
        rows: vec!["지역".into(), "제품".into(), "수량".into()],
        values: vec![value("매출", WorkbookPivotFunction::Sum)],
        layout: WorkbookPivotLayout::Tabular,
        ..Default::default()
    };
    expect_prefix(
        grid(&s),
        &[
            "지역 | 제품 | 수량 | 합계 : 매출",
            "부산 | A | 3 | 30",
            ". | A 요약 | . | 30",
            ". | B | 4 | 5",
            ". | B 요약 | . | 5",
            "부산 요약 | . | . | 35",
            "서울 | A | 1 | 10",
            ". | . | 5 | 7",
            ". | A 요약 | . | 17",
            ". | B | 2 | 20",
            ". | B 요약 | . | 20",
            "서울 요약 | . | . | 37",
        ],
    );
}

#[test]
fn d05_row_grand_off_removes_right_column() {
    let mut s = spec(&["지역"], &["제품"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.row_grand_totals = false;
    expect(grid(&s), &["합계 : 매출 | 열 레이블 | .", "행 레이블 | A | B", "부산 | 30 | 5", "서울 | 17 | 20", "총합계 | 47 | 25"]);
}

#[test]
fn d06_column_grand_off_removes_bottom_row() {
    let mut s = spec(&["지역"], &["제품"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.column_grand_totals = false;
    expect(grid(&s), &["합계 : 매출 | 열 레이블 | . | .", "행 레이블 | A | B | 총합계", "부산 | 30 | 5 | 35", "서울 | 17 | 20 | 37"]);
}

#[test]
fn d08_percent_of_column_beside_plain_sum() {
    let mut percent = value("매출", WorkbookPivotFunction::Sum);
    percent.show_as = WorkbookPivotShowAs::PercentOfColumn;
    let s = spec(&["지역"], &["제품"], vec![percent, value("수량", WorkbookPivotFunction::Sum)]);
    expect(
        grid(&s),
        &[
            ". | 열 레이블 | . | . | . | . | .",
            ". | A | . | B | . | 전체 합계 : 매출 | 전체 합계 : 수량",
            "행 레이블 | 합계 : 매출 | 합계 : 수량 | 합계 : 매출 | 합계 : 수량 | . | .",
            "부산 | 63.83% | 3 | 20.00% | 4 | 48.61% | 7",
            "서울 | 36.17% | 6 | 80.00% | 2 | 51.39% | 8",
            "총합계 | 100.00% | 9 | 100.00% | 6 | 100.00% | 15",
        ],
    );
}

/// Sum over a record of blank cells is blank (bug 105); text in the record gives a positive 0, never -0.
#[test]
fn sum_of_blank_cells_is_blank_and_text_sums_to_positive_zero() {
    use super::pivot_layout::aggregate;
    let blank = Key::Blank;
    assert_eq!(aggregate(WorkbookPivotFunction::Sum, &[&blank, &blank]), None);
    assert_eq!(aggregate(WorkbookPivotFunction::Sum, &[]), None);
    let text = Key::Text("x".into());
    let zero = aggregate(WorkbookPivotFunction::Sum, &[&blank, &text]).expect("text record shows 0");
    assert!(zero == 0.0 && zero.is_sign_positive(), "got {zero:?}");
}

/// A refresh keeps the item order of the table it replaces; a new item goes after them, in ascending order (bug 103). A sort wins.
#[test]
fn refresh_keeps_item_order_and_appends_new_items() {
    let mut s = source();
    s.records.push(vec![text("대구"), text("A"), num(1.0), num(1.0)]);
    let labels = |layout: &Layout| layout.items[0].iter().map(|k| k.label()).collect::<Vec<_>>();
    let rows = spec(&["지역"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    let fresh = compute(&s, &rows).expect("layout");
    assert_eq!(labels(&fresh), ["대구", "부산", "서울"]);
    let previous = vec![vec!["서울".to_string(), "부산".to_string()], vec![], vec![], vec![]];
    let kept = compute_keeping_order(&s, &rows, &previous).expect("layout");
    assert_eq!(labels(&kept), ["서울", "부산", "대구"]);
    let mut sorted = rows.clone();
    sorted.sorts = vec![WorkbookPivotSort { field: "지역".into(), descending: true }];
    let by_sort = compute_keeping_order(&s, &sorted, &previous).expect("layout");
    assert_eq!(labels(&by_sort), ["서울", "부산", "대구"]);
    let mut desc_previous = previous.clone();
    desc_previous[0] = vec!["부산".to_string(), "서울".to_string()];
    let by_sort_over_old = compute_keeping_order(&s, &sorted, &desc_previous).expect("layout");
    assert_eq!(labels(&by_sort_over_old), ["서울", "부산", "대구"]);
}

/// The summary functions on the measured groups: 부산 = {30, 5}, 서울 = {10, 20, 7}, all = both. Values are the ones Excel 16 returned.
#[test]
fn summary_functions_match_excel_values() {
    use super::pivot_layout::aggregate;
    let busan = [num(30.0), num(5.0)];
    let seoul = [num(10.0), num(20.0), num(7.0)];
    let all: Vec<Key> = busan.iter().chain(seoul.iter()).cloned().collect();
    let cases: [(WorkbookPivotFunction, [f64; 3]); 10] = [
        (WorkbookPivotFunction::Count, [2.0, 3.0, 5.0]),
        (WorkbookPivotFunction::Average, [17.5, 37.0 / 3.0, 14.4]),
        (WorkbookPivotFunction::Max, [30.0, 20.0, 30.0]),
        (WorkbookPivotFunction::Min, [5.0, 7.0, 5.0]),
        (WorkbookPivotFunction::Product, [150.0, 1400.0, 210_000.0]),
        (WorkbookPivotFunction::CountNums, [2.0, 3.0, 5.0]),
        (WorkbookPivotFunction::StdDev, [17.677_669_53, 6.806_859_286, 10.454_664_03]),
        (WorkbookPivotFunction::StdDevP, [12.5, 5.557_777_334, 9.350_935_782]),
        (WorkbookPivotFunction::Var, [312.5, 46.333_333_33, 109.3]),
        (WorkbookPivotFunction::VarP, [156.25, 30.888_888_89, 87.44]),
    ];
    for (function, expected) in cases {
        for (group, want) in [&busan[..], &seoul[..], &all[..]].into_iter().zip(expected) {
            let refs: Vec<&Key> = group.iter().collect();
            let got = aggregate(function, &refs).expect("value");
            assert!((got - want).abs() <= want.abs() * 1e-7 + 1e-9, "{function:?}: got {got}, want {want}");
        }
    }
}

#[test]
fn d03_outline_with_column_field_caption_is_field_name() {
    let mut s = spec(&["지역", "제품"], &["수량"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.layout = WorkbookPivotLayout::Outline;
    expect(
        grid(&s),
        &[
            "합계 : 매출 | . | 수량 | . | . | . | . | .",
            "지역 | 제품 | 1 | 2 | 3 | 4 | 5 | 총합계",
            "부산 | . | . | . | 30 | 5 | . | 35",
            ". | A | . | . | 30 | . | . | 30",
            ". | B | . | . | . | 5 | . | 5",
            "서울 | . | 10 | 20 | . | . | 7 | 37",
            ". | A | 10 | . | . | . | 7 | 17",
            ". | B | . | 20 | . | . | . | 20",
            "총합계 | . | 10 | 20 | 30 | 5 | 7 | 72",
        ],
    );
}

#[test]
fn d04_tabular_with_column_field() {
    let mut s = spec(&["지역", "제품"], &["수량"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    s.layout = WorkbookPivotLayout::Tabular;
    expect(
        grid(&s),
        &[
            "합계 : 매출 | . | 수량 | . | . | . | . | .",
            "지역 | 제품 | 1 | 2 | 3 | 4 | 5 | 총합계",
            "부산 | A | . | . | 30 | . | . | 30",
            ". | B | . | . | . | 5 | . | 5",
            "부산 요약 | . | . | . | 30 | 5 | . | 35",
            "서울 | A | 10 | . | . | . | 7 | 17",
            ". | B | . | 20 | . | . | . | 20",
            "서울 요약 | . | 10 | 20 | . | . | 7 | 37",
            "총합계 | . | 10 | 20 | 30 | 5 | 7 | 72",
        ],
    );
}

#[test]
fn d10_tabular_with_column_field_and_two_values_puts_values_caption_in_the_top_row() {
    let mut s = spec(
        &["지역"],
        &["제품"],
        vec![value("매출", WorkbookPivotFunction::Sum), value("수량", WorkbookPivotFunction::Count)],
    );
    s.layout = WorkbookPivotLayout::Tabular;
    expect(
        grid(&s),
        &[
            ". | 제품 | 값 | . | . | . | .",
            ". | A | . | B | . | 전체 합계 : 매출 | 전체 개수 : 수량",
            "지역 | 합계 : 매출 | 개수 : 수량 | 합계 : 매출 | 개수 : 수량 | . | .",
            "부산 | 30 | 1 | 5 | 1 | 35 | 2",
            "서울 | 17 | 2 | 20 | 1 | 37 | 3",
            "총합계 | 47 | 3 | 25 | 2 | 72 | 5",
        ],
    );
}

#[test]
fn unknown_field_is_refused() {
    let s = spec(&["없는필드"], &[], vec![value("매출", WorkbookPivotFunction::Sum)]);
    assert!(compute(&source(), &s).is_err());
}

#[test]
fn a_field_used_twice_is_refused() {
    let s = spec(&["지역"], &["지역"], vec![value("매출", WorkbookPivotFunction::Sum)]);
    assert!(compute(&source(), &s).is_err());
}

// ---- engine round trips: the pivot edits go through the workbook engine like any other edit ----

#[derive(Default)]
struct Assets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        Ok(self.0.lock().unwrap()[&asset.sha256].clone())
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        unreachable!()
    }
}

struct NoRenderer;
impl RenderProvider for NoRenderer {
    fn shape_text(&self, _: &str, _: &Style) -> DltResult<ShapedText> { unreachable!() }
    fn encode(&self, _: &RenderScene, _: &str, _: &RenderProfile, _: &dyn AssetStore) -> DltResult<EncodedOutput> { unreachable!() }
    fn font_catalog_fingerprint(&self) -> String { String::new() }
    fn available_fonts(&self) -> Vec<String> { Vec::new() }
    fn hit_test(&self, _: &RenderPage, _: Point) -> DltResult<Option<HitTestResult>> { unreachable!() }
    fn caret_rect(&self, _: &RenderPage, _: &TextPosition) -> DltResult<Rect> { unreachable!() }
    fn selection_rects(&self, _: &RenderPage, _: &TextRange) -> DltResult<Vec<Rect>> { unreachable!() }
}

fn ctx(assets: &Assets) -> EngineContext<'_> {
    EngineContext { assets, renderer: &NoRenderer }
}

fn book(assets: &Assets) -> Artifact {
    WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx(assets)).unwrap()
}

/// Types the given cells into sheet 1.
fn typed(artifact: &Artifact, assets: &Assets, cells: &[(&str, &str)]) -> Artifact {
    let ops: Vec<Operation> = cells.iter().map(|(cell, text)| Operation::SetText { node_id: format!("1!{cell}"), text: (*text).into() }).collect();
    WorkbookEngine.prepare_change(artifact, &ops, &ctx(assets)).unwrap().artifact
}

fn edit(artifact: &Artifact, assets: &Assets, edit: OfficeEdit) -> DltResult<Artifact> {
    WorkbookEngine.prepare_change(artifact, &[Operation::EditOfficeObject { object_id: "1".into(), edit }], &ctx(assets)).map(|prepared| prepared.artifact)
}

fn input(artifact: &Artifact, cell: &str) -> String {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets[0].cells.get(cell).map(|c| c.input.clone()).unwrap_or_default(),
        _ => panic!("not a workbook"),
    }
}

fn pivot_tables(artifact: &Artifact) -> Vec<WorkbookPivotTable> {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets[0].pivot_tables.clone(),
        _ => panic!("not a workbook"),
    }
}

fn package_of(artifact: &Artifact, assets: &Assets) -> Package {
    let source = native(artifact).unwrap();
    Package::open(&assets.read(&source.asset).unwrap()).unwrap()
}

/// Sales by region and product, headers in row 1, five records below.
fn sales(assets: &Assets) -> Artifact {
    typed(&book(assets), assets, &[
        ("A1", "지역"), ("B1", "제품"), ("C1", "매출"),
        ("A2", "서울"), ("B2", "A"), ("C2", "10"),
        ("A3", "서울"), ("B3", "B"), ("C3", "20"),
        ("A4", "부산"), ("B4", "A"), ("C4", "30"),
        ("A5", "부산"), ("B5", "B"), ("C5", "5"),
        ("A6", "서울"), ("B6", "A"), ("C6", "7"),
    ])
}

fn region_sales(cell: &str) -> OfficeEdit {
    by_region("A1:C6", cell, false)
}

/// Sums the sales of the source range on sheet 0 by region, at `cell` (of the source sheet, or of a new sheet when `new_sheet`).
fn by_region(range: &str, cell: &str, new_sheet: bool) -> OfficeEdit {
    OfficeEdit::PivotCreate {
        source: WorkbookPivotSource { sheet: 0, range: range.into() },
        cell: cell.into(),
        name: None,
        spec: WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![value("매출", WorkbookPivotFunction::Sum)], ..Default::default() },
        new_sheet,
    }
}

/// The region sums with a built-in pivot style (`None` keeps the default style).
fn styled(style: Option<&str>) -> OfficeEdit {
    OfficeEdit::PivotCreate {
        source: WorkbookPivotSource { sheet: 0, range: "A1:C6".into() },
        cell: "E3".into(),
        name: None,
        spec: WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![value("매출", WorkbookPivotFunction::Sum)], style: style.map(str::to_owned), ..Default::default() },
        new_sheet: false,
    }
}

/// The input of a cell of the worksheet at `sheet` (zero-based).
fn input_on(artifact: &Artifact, sheet: usize, cell: &str) -> String {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets[sheet].cells.get(cell).map(|c| c.input.clone()).unwrap_or_default(),
        _ => panic!("not a workbook"),
    }
}

fn sheet_names(artifact: &Artifact) -> Vec<String> {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets.iter().map(|s| s.name.clone()).collect(),
        _ => panic!("not a workbook"),
    }
}

fn tables_on(artifact: &Artifact, sheet: usize) -> Vec<WorkbookPivotTable> {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => sheets[sheet].pivot_tables.clone(),
        _ => panic!("not a workbook"),
    }
}

/// The XML of the worksheet part at `index` (zero-based).
fn sheet_xml(artifact: &Artifact, assets: &Assets, index: usize) -> String {
    let package = package_of(artifact, assets);
    let parts = sheet::parts(&package).unwrap();
    String::from_utf8(package.part(&parts[index]).unwrap().to_vec()).unwrap()
}

#[test]
fn pivot_parts_share_one_item_list_per_write() {
    let assets = Assets::default();
    let mut pkg = package_of(&sales(&assets), &assets);
    let parts = sheet::parts(&pkg).unwrap();
    let names = structural::names(&pkg).unwrap();
    for op in [region_sales("E3"), OfficeEdit::PivotRefresh { name: None }] {
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        pivot_cache::SHARED_ITEM_BUILDS.set(0);
        pivot::apply(&mut pkg, &model, &names, &parts, 0, &op).unwrap();
        assert_eq!(pivot_cache::SHARED_ITEM_BUILDS.get(), 1);
    }
}

#[test]
fn create_writes_the_body_and_a_table_that_reads_back_with_its_spec() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    assert_eq!(input(&created, "E4"), "부산");
    assert_eq!(input(&created, "F4"), "35");
    assert_eq!(input(&created, "F5"), "37");
    assert_eq!(input(&created, "F6"), "72");
    let tables = pivot_tables(&created);
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "피벗 테이블1");
    assert_eq!(tables[0].range, "E3:F6");
    assert_eq!(tables[0].spec.rows, vec!["지역".to_string()]);
    let package = package_of(&created, &assets);
    for part in ["xl/pivotCache/pivotCacheDefinition1.xml", "xl/pivotCache/pivotCacheRecords1.xml", "xl/pivotTables/pivotTable1.xml"] {
        assert!(package.has_part(part), "{part}");
    }
}

#[test]
fn refresh_recomputes_the_body_after_a_source_change() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let changed = typed(&created, &assets, &[("C2", "100")]);
    let refreshed = edit(&changed, &assets, OfficeEdit::PivotRefresh { name: None }).unwrap();
    assert_eq!(input(&refreshed, "F5"), "127");
    assert_eq!(input(&refreshed, "F6"), "162");
}

#[test]
fn set_spec_relays_the_body_and_keeps_the_table_name() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let spec = WorkbookPivotSpec {
        rows: vec!["지역".into()],
        columns: vec!["제품".into()],
        values: vec![value("매출", WorkbookPivotFunction::Sum)],
        ..Default::default()
    };
    let laid = edit(&created, &assets, OfficeEdit::PivotSetSpec { name: "피벗 테이블1".into(), spec }).unwrap();
    assert_eq!(input(&laid, "E3"), "합계 : 매출");
    assert_eq!(input(&laid, "F3"), "열 레이블");
    assert_eq!(input(&laid, "F5"), "30");
    assert_eq!(input(&laid, "H7"), "72");
    let tables = pivot_tables(&laid);
    assert_eq!(tables[0].name, "피벗 테이블1");
    assert_eq!(tables[0].range, "E3:H7");
    assert_eq!(tables[0].spec.columns, vec!["제품".to_string()]);
}

#[test]
fn delete_clears_the_cells_and_removes_the_table_parts() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let deleted = edit(&created, &assets, OfficeEdit::PivotDelete { name: "피벗 테이블1".into() }).unwrap();
    assert_eq!(input(&deleted, "E4"), "");
    assert_eq!(input(&deleted, "F6"), "");
    assert!(pivot_tables(&deleted).is_empty());
    let package = package_of(&deleted, &assets);
    assert!(!package.has_part("xl/pivotTables/pivotTable1.xml"));
    assert!(!package.has_part("xl/pivotCache/pivotCacheDefinition1.xml"));
}

#[test]
fn create_refuses_a_destination_that_already_has_content() {
    let assets = Assets::default();
    for content in ["x", "=\"\""] {
        let grid = typed(&sales(&assets), &assets, &[("F5", content)]);
        assert!(edit(&grid, &assets, region_sales("E3")).is_err());
    }
}

#[test]
fn moving_a_pivot_source_is_refused_even_when_the_table_is_on_another_sheet() {
    let assets = Assets::default();
    let book = edit(&sales(&assets), &assets, by_region("A1:C6", "A3", true)).unwrap();
    for op in [
        OfficeEdit::InsertRows { row: 0, count: 1, above: false },
        OfficeEdit::DeleteColumns { column: 0, count: 1 },
        OfficeEdit::InsertCells { range: "A2".into(), shift: InsertShift::Down },
    ] {
        let err = WorkbookEngine.prepare_change(&book, &[Operation::EditOfficeObject { object_id: "2".into(), edit: op }], &ctx(&assets)).unwrap_err();
        assert!(err.message.contains("pivot source"), "{}", err.message);
    }
    WorkbookEngine.prepare_change(&book, &[Operation::EditOfficeObject { object_id: "2".into(), edit: OfficeEdit::InsertRows { row: 20, count: 1, above: false } }], &ctx(&assets)).unwrap();
}

#[test]
fn new_pivot_sheet_precedes_active_sheet_and_keeps_original_source() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, by_region("A1:C6", "A3", true)).unwrap();
    assert_eq!(sheet_names(&created).len(), 2);
    assert_eq!(sheet_names(&created)[0], "Sheet2");
    assert_eq!(input_on(&created, 0, "A3"), "행 레이블");
    assert_eq!(input_on(&created, 0, "B3"), "합계 : 매출");
    assert_eq!(input_on(&created, 0, "A4"), "부산");
    assert_eq!(input_on(&created, 0, "B4"), "35");
    assert_eq!(input_on(&created, 0, "B6"), "72");
    assert_eq!(input_on(&created, 1, "E3"), "", "the source sheet gets no table cells");
    assert!(tables_on(&created, 1).is_empty());
    let on_new = tables_on(&created, 0);
    assert_eq!(on_new.len(), 1);
    assert_eq!((on_new[0].name.as_str(), on_new[0].range.as_str()), ("피벗 테이블1", "A3:B6"));
    assert_eq!(on_new[0].source_sheet, sheet_names(&created)[1]);
}

#[test]
fn a_new_sheet_name_is_the_first_free_number_after_the_sheet_count() {
    assert_eq!(pivot::new_sheet_name(&["Sheet1".to_string()]), "Sheet2");
    assert_eq!(pivot::new_sheet_name(&["Sheet1".to_string(), "Sheet3".to_string()]), "Sheet4");
    assert_eq!(pivot::new_sheet_name(&["Sheet1".to_string(), "sheet2".to_string()]), "Sheet3");
}

#[test]
fn a_table_on_another_sheet_does_not_block_the_same_cells() {
    let assets = Assets::default();
    let first = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let created = edit(&first, &assets, by_region("A1:C6", "E3", true)).unwrap();
    assert_eq!(tables_on(&created, 0).len(), 1);
    assert_eq!(tables_on(&created, 1).len(), 1);
    assert_eq!(input_on(&created, 1, "E3"), "행 레이블");
    assert!(edit(&first, &assets, by_region("A1:C6", "F4", false)).is_err(), "a table on the same sheet still blocks its cells");
}

#[test]
fn a_source_change_refreshes_the_table_without_a_refresh_command() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let created = typed(&created, &assets, &[("I1", "=F6*2")]);
    let changed = typed(&created, &assets, &[("C2", "100")]);
    assert_eq!(input(&changed, "F5"), "127");
    assert_eq!(input(&changed, "F6"), "162");
    let xml = sheet_xml(&changed, &assets, 0);
    let doc = sheet::document(xml.as_bytes()).unwrap();
    let cell = doc.descendants().find(|n| n.attribute("r") == Some("I1")).unwrap();
    assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some("324"));
}

#[test]
fn a_change_on_the_source_sheet_refreshes_a_table_on_a_new_sheet() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, by_region("A1:C6", "A3", true)).unwrap();
    let changed = WorkbookEngine.prepare_change(&created, &[Operation::SetText { node_id: "2!C3".into(), text: "50".into() }], &ctx(&assets)).unwrap().artifact;
    assert_eq!(input_on(&changed, 0, "B5"), "67");
    assert_eq!(input_on(&changed, 0, "B6"), "102");
}

#[test]
fn a_formula_source_refreshes_when_a_cell_it_reads_changes() {
    let assets = Assets::default();
    let book = typed(&book(&assets), &assets, &[("A1", "지역"), ("B1", "원가"), ("C1", "매출"), ("A2", "서울"), ("B2", "10"), ("C2", "=B2*2"), ("A3", "부산"), ("B3", "30"), ("C3", "=B3*2")]);
    let created = edit(&book, &assets, by_region("A1:C3", "E3", false)).unwrap();
    assert_eq!(input(&created, "F5"), "20");
    let changed = typed(&created, &assets, &[("B2", "100")]);
    assert_eq!(input(&changed, "F5"), "200");
    assert_eq!(input(&changed, "F6"), "260");
}

#[test]
fn an_edit_that_leaves_the_source_values_alone_does_not_rebuild_the_table() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let typed_into = typed(&created, &assets, &[("F5", "999")]);
    assert_eq!(input(&typed_into, "F5"), "999");
    let unrelated = typed(&typed_into, &assets, &[("H9", "memo")]);
    assert_eq!(input(&unrelated, "F5"), "999");
}

#[test]
fn a_source_that_no_longer_fits_the_table_is_reported_and_the_table_keeps_its_cells() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let prepared = WorkbookEngine.prepare_change(&created, &[Operation::SetText { node_id: "1!A1".into(), text: "구역".into() }], &ctx(&assets)).unwrap();
    let codes: Vec<String> = prepared.diagnostics.iter().map(|d| d.code.clone()).collect();
    assert!(codes.iter().any(|code| code == "PIVOT_REFRESH_FAILED"), "{codes:?}");
    assert_eq!(input(&prepared.artifact, "A1"), "구역");
    assert_eq!(input(&prepared.artifact, "F5"), "37");
}

#[test]
fn a_new_table_keeps_the_existing_table_and_the_sheet_data_validation() {
    let assets = Assets::default();
    let rule = designllm_contracts::WorkbookValidation {
        kind: designllm_contracts::WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] },
        ignore_blank: true,
        in_cell_dropdown: true,
        input: None,
        alert: None,
    };
    let validated = edit(&sales(&assets), &assets, OfficeEdit::SetDataValidation { range: "D2:D6".into(), rule }).unwrap();
    let first = edit(&validated, &assets, region_sales("E3")).unwrap();
    let second = edit(&first, &assets, by_region("A1:C6", "A3", true)).unwrap();
    assert_eq!(tables_on(&second, 1).iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["피벗 테이블1"]);
    assert_eq!(tables_on(&second, 0)[0].name, "피벗 테이블2");
    assert_eq!(input_on(&second, 1, "F5"), "37");
    assert!(sheet_xml(&second, &assets, 1).contains("dataValidation"), "the validation of the source sheet survives");
}

#[test]
fn a_table_that_would_grow_over_a_value_is_refused_and_nothing_is_written() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let blocked = typed(&created, &assets, &[("G4", "x")]);
    let spec = WorkbookPivotSpec {
        rows: vec!["지역".into()],
        columns: vec!["제품".into()],
        values: vec![value("매출", WorkbookPivotFunction::Sum)],
        ..Default::default()
    };
    let error = edit(&blocked, &assets, OfficeEdit::PivotSetSpec { name: "피벗 테이블1".into(), spec }).unwrap_err();
    assert!(error.message.contains("G4"), "{}", error.message);
    assert_eq!(input(&blocked, "G4"), "x");
    assert_eq!(input(&blocked, "E4"), "부산");
}

/// Bold, font colour and fill of a cell of the first sheet, the colours in upper case ("" when none).
fn look_of_cell(artifact: &Artifact, cell: &str) -> (bool, String, String) {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => {
            let found = sheets[0].cells.get(cell).expect("a styled cell");
            (found.bold, found.color.clone().unwrap_or_default().to_ascii_uppercase(), found.fill.clone().unwrap_or_default().to_ascii_uppercase())
        }
        _ => panic!("not a workbook"),
    }
}

#[test]
fn a_built_in_style_writes_the_header_and_total_cells() {
    let assets = Assets::default();
    let light = edit(&sales(&assets), &assets, styled(None)).unwrap();
    let (bold, colour, _) = look_of_cell(&light, "E3");
    assert!(bold && colour.ends_with("4472C4"), "{bold} {colour}");
    let medium = edit(&sales(&assets), &assets, styled(Some("PivotStyleMedium9"))).unwrap();
    let (bold, colour, fill) = look_of_cell(&medium, "E3");
    assert!(bold && colour.ends_with("FFFFFF") && fill.ends_with("4472C4"), "{bold} {colour} {fill}");
    let (bold, _, fill) = look_of_cell(&medium, "F6");
    assert!(bold && fill.ends_with("B4C7E7"), "{bold} {fill}");
    let plain = edit(&sales(&assets), &assets, styled(Some("TableStyleLight1"))).unwrap();
    assert!(!look_of_cell(&plain, "E3").0, "a name that is not a built-in pivot style writes no look");
}
