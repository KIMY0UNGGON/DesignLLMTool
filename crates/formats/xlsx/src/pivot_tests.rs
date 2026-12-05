//! Pivot tests (X5-F). The layout expectations are the cell texts Excel 16 (Korean) shows for the 5-row source table below; they were
//! measured with COM in `target/agile/x5/p/p_exp2.py` and `p_exp3.py` (cases c01..c18 and d01..d10).
use super::pivot_layout::{compute, number_text, Cell, Key, Out, Source};
use super::*;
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
    OfficeEdit::PivotCreate {
        source: WorkbookPivotSource { sheet: 0, range: "A1:C6".into() },
        cell: cell.into(),
        name: None,
        spec: WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![value("매출", WorkbookPivotFunction::Sum)], ..Default::default() },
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
    assert_eq!(tables[0].name, "PivotTable1");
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
    let laid = edit(&created, &assets, OfficeEdit::PivotSetSpec { name: "PivotTable1".into(), spec }).unwrap();
    assert_eq!(input(&laid, "E3"), "합계 : 매출");
    assert_eq!(input(&laid, "F3"), "열 레이블");
    assert_eq!(input(&laid, "F5"), "30");
    assert_eq!(input(&laid, "H7"), "72");
    let tables = pivot_tables(&laid);
    assert_eq!(tables[0].name, "PivotTable1");
    assert_eq!(tables[0].range, "E3:H7");
    assert_eq!(tables[0].spec.columns, vec!["제품".to_string()]);
}

#[test]
fn delete_clears_the_cells_and_removes_the_table_parts() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let deleted = edit(&created, &assets, OfficeEdit::PivotDelete { name: "PivotTable1".into() }).unwrap();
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
    let grid = typed(&sales(&assets), &assets, &[("F5", "x")]);
    assert!(edit(&grid, &assets, region_sales("E3")).is_err());
}
