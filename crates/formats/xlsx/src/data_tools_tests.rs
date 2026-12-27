//! Engine checks for the Data tab sort and duplicate tools (X5-G). Expected results were read from Excel 16 through COM
//! (target/agile/x5/g: diag_sort2.py, diag_case.py, diag_dedupe.py, capture_g_truth.py).
use super::*;
use designllm_contracts::text_to_columns::TextColumnFormat;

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

/// Types the given cells into sheet 1 (blank cells are simply not listed).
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

#[test]
fn update_fields_is_refused_for_workbooks() {
    let assets = Assets::default();
    let artifact = book(&assets);
    let error = WorkbookEngine.prepare_change(&artifact, &[Operation::UpdateFields], &ctx(&assets)).unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedOperation);
    assert!(error.message.contains("update_fields"));
}

fn sort_keys(column: u32, descending: bool) -> SortKeySpec {
    SortKeySpec { column, descending, custom_order: None, on: designllm_contracts::SortOn::Values, colour: None }
}

#[test]
fn remove_duplicates_keeps_first_rows_ignores_case_and_clears_the_tail() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "이름"), ("B1", "부서"), ("C1", "점수"),
        ("A2", "김"), ("B2", "영업"), ("C2", "90"),
        ("A3", "이"), ("B3", "개발"), ("C3", "80"),
        ("A4", "김"), ("B4", "영업"), ("C4", "70"),
        ("A5", "Kim"), ("B5", "x"), ("C5", "1"),
        ("A6", "KIM"), ("B6", "x"), ("C6", "2"),
        ("B7", "y"), ("C7", "3"),
        ("B8", "y"), ("C8", "4"),
        ("A10", "outside"),
    ]);
    let result = edit(&grid, &assets, OfficeEdit::RemoveDuplicates { range: "A1:C8".into(), columns: vec![1, 2], header: true }).unwrap();
    // Excel 16: the later copies of 김/영업 and KIM/x and the later blank/y row go; the rows below move up inside A:C.
    for (cell, text) in [("A1", "이름"), ("B1", "부서"), ("C1", "점수"), ("A2", "김"), ("B2", "영업"), ("C2", "90"), ("A3", "이"), ("B3", "개발"), ("C3", "80"), ("A4", "Kim"), ("B4", "x"), ("C4", "1"), ("B5", "y"), ("C5", "3")] {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
    for cell in ["A5", "A6", "B6", "C6", "B7", "C7", "B8", "C8"] {
        assert_eq!(input(&result, cell), "", "{cell} should be empty");
    }
    assert_eq!(input(&result, "A10"), "outside", "cells outside the range do not move");
}

#[test]
fn remove_duplicates_moves_a_formula_with_its_row_like_excel() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "h"), ("B1", "h2"),
        ("A2", "x"), ("B2", "1"), ("C2", "=B2*2"),
        ("A3", "x"), ("B3", "1"), ("C3", "=B3*2"),
        ("A4", "y"), ("B4", "2"), ("C4", "=B4*2"),
    ]);
    let result = edit(&grid, &assets, OfficeEdit::RemoveDuplicates { range: "A1:C4".into(), columns: vec![1, 2], header: true }).unwrap();
    // Excel 16 (COM): the row that moves from row 4 to row 3 has its same-row reference rebased to row 3.
    assert_eq!(input(&result, "A3"), "y");
    assert_eq!(input(&result, "C3"), "=B3*2");
    assert_eq!(input(&result, "C4"), "");
}

fn format(artifact: &Artifact, assets: &Assets, range: &str, number_format: &str) -> Artifact {
    edit(artifact, assets, OfficeEdit::CellFormat { range: range.into(), number_format: Some(number_format.into()), wrap_text: None }).unwrap()
}

/// Excel 16 (record 78): a number equals another only when its value and its shown text are both equal, and a text equals a
/// number when the text is the number's shown text. Measured rows: 45292 `yyyy-mm-dd`, 45292 `0`, text `2024-01-01`,
/// 45292.5 `yyyy-mm-dd`, 45292.5 `0.0` keep rows 1, 2, 4, 5.
#[test]
fn remove_duplicates_compares_shown_text_of_numbers_and_text() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "값"), ("B1", "이름"),
        ("A2", "45292"), ("B2", "R01"),
        ("A3", "45292"), ("B3", "R02"),
        ("A4", "'2024-01-01"), ("B4", "R03"),
        ("A5", "45292.5"), ("B5", "R04"),
        ("A6", "45292.5"), ("B6", "R05"),
    ]);
    let grid = format(&grid, &assets, "A2:A2", "yyyy-mm-dd");
    let grid = format(&grid, &assets, "A3:A3", "0");
    let grid = format(&grid, &assets, "A5:A5", "yyyy-mm-dd");
    let grid = format(&grid, &assets, "A6:A6", "0.0");
    let result = edit(&grid, &assets, OfficeEdit::RemoveDuplicates { range: "A1:B6".into(), columns: vec![1], header: true }).unwrap();
    for (cell, text) in [("B2", "R01"), ("B3", "R02"), ("B4", "R04"), ("B5", "R05"), ("B6", "")] {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
}

/// Record 78: a text `1.2` before the numbers 1.234 and 1.23 (both shown as 1.2) keeps one row; after them it keeps two.
#[test]
fn remove_duplicates_keeps_later_numbers_next_to_an_earlier_text() {
    let assets = Assets::default();
    let text_first = typed(&book(&assets), &assets, &[("A1", "값"), ("A2", "'1.2"), ("A3", "1.234"), ("A4", "1.23")]);
    let text_first = format(&text_first, &assets, "A3:A4", "0.0");
    let text_first = edit(&text_first, &assets, OfficeEdit::RemoveDuplicates { range: "A1:A4".into(), columns: vec![1], header: true }).unwrap();
    assert_eq!(input(&text_first, "A2"), "1.2");
    assert_eq!(input(&text_first, "A3"), "", "1.234 equals the text 1.2");
    let numbers_first = typed(&book(&assets), &assets, &[("A1", "값"), ("A2", "1.234"), ("A3", "1.23"), ("A4", "'1.2")]);
    let numbers_first = format(&numbers_first, &assets, "A2:A3", "0.0");
    let numbers_first = edit(&numbers_first, &assets, OfficeEdit::RemoveDuplicates { range: "A1:A4".into(), columns: vec![1], header: true }).unwrap();
    assert_eq!(input(&numbers_first, "A2"), "1.234");
    assert_eq!(input(&numbers_first, "A3"), "1.23", "1.23 is not 1.234");
    assert_eq!(input(&numbers_first, "A4"), "");
}

#[test]
fn remove_duplicates_without_header_treats_the_first_row_as_data() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "a"), ("A2", "A"), ("A3", "b")]);
    let result = edit(&grid, &assets, OfficeEdit::RemoveDuplicates { range: "A1:A3".into(), columns: vec![1], header: false }).unwrap();
    assert_eq!(input(&result, "A1"), "a");
    assert_eq!(input(&result, "A2"), "b");
    assert_eq!(input(&result, "A3"), "");
}

#[test]
fn multi_key_sort_orders_by_each_key_in_turn_and_keeps_equal_rows_in_order() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "이름"), ("B1", "부서"), ("C1", "점수"),
        ("A2", "김"), ("B2", "영업"), ("C2", "90"),
        ("A3", "이"), ("B3", "개발"), ("C3", "80"),
        ("A4", "박"), ("B4", "영업"), ("C4", "90"),
        ("A5", "최"), ("B5", "개발"), ("C5", "70"),
        ("A6", "정"), ("B6", "영업"), ("C6", "80"),
    ]);
    let op = OfficeEdit::SortRangeKeys { range: "A1:C6".into(), keys: vec![sort_keys(2, false), sort_keys(3, true)], header: true, match_case: false };
    let result = edit(&grid, &assets, op).unwrap();
    // Excel 16 (COM, same input): header kept; 개발 before 영업; by score descending inside each department; ties keep their order.
    let expect = [("A1", "이름"), ("A2", "이"), ("C2", "80"), ("A3", "최"), ("C3", "70"), ("A4", "김"), ("A5", "박"), ("A6", "정"), ("C6", "80")];
    for (cell, text) in expect {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
}

#[test]
fn descending_sort_puts_text_first_and_blanks_last() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "30"), ("A3", "x"), ("A4", "5"), ("A5", "10")]);
    let result = edit(&grid, &assets, OfficeEdit::SortRange { range: "A1:A6".into(), key_column: 1, descending: true, header: false }).unwrap();
    // Excel 16 (COM): x, 30, 10, 5, then the blanks.
    for (cell, text) in [("A1", "x"), ("A2", "30"), ("A3", "10"), ("A4", "5"), ("A5", ""), ("A6", "")] {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
}

#[test]
fn match_case_puts_lower_case_before_upper_case_of_the_same_letter() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "A"), ("A2", "a"), ("A3", "b"), ("A4", "B")]);
    let sensitive = OfficeEdit::SortRangeKeys { range: "A1:A4".into(), keys: vec![sort_keys(1, false)], header: false, match_case: true };
    let result = edit(&grid, &assets, sensitive).unwrap();
    // Excel 16 (COM): a, A, b, B.
    assert_eq!(["A1", "A2", "A3", "A4"].map(|cell| input(&result, cell)), ["a", "A", "b", "B"]);
    let insensitive = OfficeEdit::SortRangeKeys { range: "A1:A4".into(), keys: vec![sort_keys(1, false)], header: false, match_case: false };
    let result = edit(&grid, &assets, insensitive).unwrap();
    // Excel 16 (COM): equal letters keep their order, so A (row 1) stays before a.
    assert_eq!(["A1", "A2", "A3", "A4"].map(|cell| input(&result, cell)), ["A", "a", "b", "B"]);
}

#[test]
fn custom_order_list_sorts_its_values_in_list_order() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "Tue"), ("A2", "Sun"), ("A3", "Thu"), ("A4", "Mon")]);
    let list: Vec<String> = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].iter().map(|s| s.to_string()).collect();
    let op = OfficeEdit::SortRangeKeys { range: "A1:A4".into(), keys: vec![SortKeySpec { column: 1, descending: false, custom_order: Some(list), on: designllm_contracts::SortOn::Values, colour: None }], header: false, match_case: false };
    let result = edit(&grid, &assets, op).unwrap();
    // Excel 16 (COM, SortFields CustomOrder): Sun, Mon, Tue, Thu.
    assert_eq!(["A1", "A2", "A3", "A4"].map(|cell| input(&result, cell)), ["Sun", "Mon", "Tue", "Thu"]);
}

/// Column B holds the row number of each row of A, so the order of A is read back as the order of B.
fn sorted_ids(result: &Artifact) -> Vec<String> {
    (1..=8).map(|row| input(result, &format!("B{row}"))).collect()
}

#[test]
fn an_error_value_sorts_after_the_logical_values_and_keeps_its_own_order() {
    let assets = Assets::default();
    let mut cells: Vec<(String, String)> = [("A1", "2"), ("A2", "b"), ("A3", "a"), ("A5", "FALSE"), ("A6", "=1/0"), ("A7", "-1"), ("A8", "TRUE")]
        .iter()
        .map(|(c, t)| (c.to_string(), t.to_string()))
        .collect();
    cells.extend((1..=8).map(|row| (format!("B{row}"), row.to_string())));
    let refs: Vec<(&str, &str)> = cells.iter().map(|(c, t)| (c.as_str(), t.as_str())).collect();
    let grid = typed(&book(&assets), &assets, &refs);
    let asc = edit(&grid, &assets, OfficeEdit::SortRange { range: "A1:B8".into(), key_column: 1, descending: false, header: false }).unwrap();
    // Excel 16 (COM): numbers, text, FALSE, TRUE, the error (row 6), then the blank (row 4).
    assert_eq!(sorted_ids(&asc), ["7", "1", "3", "2", "5", "8", "6", "4"]);
    let desc = edit(&grid, &assets, OfficeEdit::SortRange { range: "A1:B8".into(), key_column: 1, descending: true, header: false }).unwrap();
    // Excel 16 (COM): the error first, then TRUE, FALSE, text, numbers, and the blank last.
    assert_eq!(sorted_ids(&desc), ["6", "8", "5", "2", "3", "1", "7", "4"]);
}

#[test]
fn a_hyphen_does_not_count_in_text_order() {
    let assets = Assets::default();
    // Text results of formulas, so that "0.5" and "-1" stay text.
    let grid = typed(&book(&assets), &assets, &[("A1", "=\"-1\""), ("A2", "=\"0.5\""), ("A3", "=\"a\""), ("B1", "1"), ("B2", "2"), ("B3", "3")]);
    let asc = edit(&grid, &assets, OfficeEdit::SortRange { range: "A1:B3".into(), key_column: 1, descending: false, header: false }).unwrap();
    // Excel 16 (COM): "0.5" (row 2) before "-1" (row 1), because the hyphen is ignored and "-1" reads as "1"; then "a" (row 3).
    assert_eq!(["B1", "B2", "B3"].map(|cell| input(&asc, cell)), ["2", "1", "3"]);
}

#[test]
fn sort_refuses_a_key_outside_the_range_and_empty_key_lists() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "x")]);
    let outside = OfficeEdit::SortRangeKeys { range: "A1:B2".into(), keys: vec![sort_keys(3, false)], header: false, match_case: false };
    assert!(edit(&grid, &assets, outside).is_err());
    let empty = OfficeEdit::SortRangeKeys { range: "A1:B2".into(), keys: Vec::new(), header: false, match_case: false };
    assert!(edit(&grid, &assets, empty).is_err());
}

use designllm_contracts::SubtotalFunction;

fn subtotal(range: &str, group_column: u32, function: SubtotalFunction, columns: Vec<u32>) -> OfficeEdit {
    OfficeEdit::Subtotal { range: range.into(), group_column, function, columns, header: true }
}

/// The saved sheet XML of an artifact (one worksheet workbook).
fn saved_sheet_xml(artifact: &Artifact, assets: &Assets) -> String {
    let asset = &artifact.native.as_ref().unwrap().asset;
    let pkg = Package::open(&assets.read(asset).unwrap()).unwrap();
    String::from_utf8(pkg.part("xl/worksheets/sheet1.xml").unwrap().to_vec()).unwrap()
}

/// Value of one attribute of a start tag (attribute order does not matter; rows written by the engine may begin with xmlns).
fn attribute<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=\"");
    head.split_whitespace().find_map(|token| token.strip_prefix(prefix.as_str()).map(|rest| rest.trim_end_matches(['"', '/'])))
}

/// Outline level of each row that has one (one-based row numbers).
fn row_levels(xml: &str) -> BTreeMap<i32, u8> {
    let mut levels = BTreeMap::new();
    for tag in xml.split("<row ").skip(1) {
        let head = &tag[..tag.find('>').unwrap()];
        let row: i32 = attribute(head, "r").unwrap().parse().unwrap();
        if let Some(level) = attribute(head, "outlineLevel") {
            levels.insert(row, level.parse().unwrap());
        }
    }
    levels
}

#[test]
fn subtotal_sum_puts_a_summary_after_each_group_and_a_grand_total_below() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "부서"), ("B1", "매출"),
        ("A2", "영업"), ("B2", "10"), ("A3", "영업"), ("B3", "20"),
        ("A4", "개발"), ("B4", "5"), ("A5", "개발"), ("B5", "7"),
    ]);
    let result = edit(&grid, &assets, subtotal("A1:B5", 1, SubtotalFunction::Sum, vec![2])).unwrap();
    // Excel 16 (COM): rows 2-3 영업, row 4 summary, rows 5-6 개발, row 7 summary, row 8 grand total.
    let expect = [
        ("A2", "영업"), ("B2", "10"), ("A3", "영업"), ("B3", "20"),
        ("A4", "영업 요약"), ("B4", "=SUBTOTAL(9,B2:B3)"),
        ("A5", "개발"), ("B5", "5"), ("A6", "개발"), ("B6", "7"),
        ("A7", "개발 요약"), ("B7", "=SUBTOTAL(9,B5:B6)"),
        ("A8", "총합계"), ("B8", "=SUBTOTAL(9,B2:B6)"),
    ];
    for (cell, text) in expect {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
    let xml = saved_sheet_xml(&result, &assets);
    assert_eq!(row_levels(&xml), BTreeMap::from([(2, 2), (3, 2), (4, 1), (5, 2), (6, 2), (7, 1)]));
    assert!(xml.contains("outlineLevelRow=\"2\""));
}

#[test]
fn subtotal_blank_group_cells_break_runs_and_get_no_summary() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "g"), ("B1", "v"),
        ("A2", "x"), ("B2", "1"), ("A3", "x"), ("B3", "2"),
        ("B4", "3"),
        ("A5", "x"), ("B5", "4"),
    ]);
    let result = edit(&grid, &assets, subtotal("A1:B5", 1, SubtotalFunction::Sum, vec![2])).unwrap();
    // Excel 16 (COM): x, x, blank, x -> summary after rows 2-3, the blank row 5 gets no summary, summary after row 6, total row 8.
    let expect = [
        ("A4", "x 요약"), ("B4", "=SUBTOTAL(9,B2:B3)"), ("B5", "3"), ("A6", "x"), ("B6", "4"),
        ("A7", "x 요약"), ("B7", "=SUBTOTAL(9,B6:B6)"), ("A8", "총합계"), ("B8", "=SUBTOTAL(9,B2:B6)"),
    ];
    for (cell, text) in expect {
        assert_eq!(input(&result, cell), text, "{cell}");
    }
    let xml = saved_sheet_xml(&result, &assets);
    assert_eq!(row_levels(&xml), BTreeMap::from([(2, 2), (3, 2), (4, 1), (5, 1), (6, 2), (7, 1)]));
}

#[test]
fn subtotal_ending_in_a_blank_group_puts_the_grand_total_at_level_one() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "g"), ("B1", "v"), ("A2", "x"), ("B2", "1"), ("B3", "2")]);
    let result = edit(&grid, &assets, subtotal("A1:B3", 1, SubtotalFunction::Sum, vec![2])).unwrap();
    // Excel 16 (COM): x summary at row 3 (SUBTOTAL(9,B2:B2)), blank row 4, grand total row 5 (SUBTOTAL(9,B2:B4)).
    assert_eq!(input(&result, "A3"), "x 요약");
    assert_eq!(input(&result, "B5"), "=SUBTOTAL(9,B2:B4)");
    let xml = saved_sheet_xml(&result, &assets);
    assert_eq!(row_levels(&xml), BTreeMap::from([(2, 2), (3, 1), (4, 1), (5, 1)]));
}

#[test]
fn subtotal_uses_the_function_code_and_label_excel_writes() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "g"), ("B1", "v"), ("A2", "a"), ("B2", "4"), ("A3", "A"), ("B3", "8")]);
    // Excel 16 (COM): Average gives SUBTOTAL(1) with "평균"; a case-only change of the group value is the same group.
    let result = edit(&grid, &assets, subtotal("A1:B3", 1, SubtotalFunction::Average, vec![2])).unwrap();
    assert_eq!(input(&result, "A4"), "a 평균");
    assert_eq!(input(&result, "B4"), "=SUBTOTAL(1,B2:B3)");
    assert_eq!(input(&result, "A5"), "전체 평균");
}

#[test]
fn subtotal_refuses_rows_that_already_have_an_outline() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "g"), ("B1", "v"), ("A2", "x"), ("B2", "1")]);
    let grouped = edit(&grid, &assets, OfficeEdit::Subtotal { range: "A1:B2".into(), group_column: 1, function: SubtotalFunction::Sum, columns: vec![2], header: true });
    assert!(grouped.is_ok());
    let again = edit(&grouped.unwrap(), &assets, subtotal("A1:B4", 1, SubtotalFunction::Sum, vec![2]));
    assert!(again.is_err());
}

/// Fills the given cells of sheet 1 (`#RRGGBB`).
fn filled(artifact: &Artifact, assets: &Assets, cells: &[(&str, &str)]) -> Artifact {
    let ops: Vec<Operation> = cells
        .iter()
        .map(|(cell, colour)| Operation::SetStyle { node_ids: vec![format!("1!{cell}")], patch: StylePatch { fill: Some((*colour).into()), ..Default::default() } })
        .collect();
    WorkbookEngine.prepare_change(artifact, &ops, &ctx(assets)).unwrap().artifact
}

#[test]
fn colour_key_puts_the_chosen_colour_first_and_keeps_the_other_cells_in_order() {
    // Excel 16 (COM, SortFields on Cell Color): the chosen colour goes to the top (ascending) or bottom (descending); the others keep their order.
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "red"), ("A2", "plain"), ("A3", "blue"), ("A4", "red2"), ("A5", "plain2"), ("A6", "green")]);
    let grid = filled(&grid, &assets, &[("A1", "#FF0000"), ("A3", "#0000FF"), ("A4", "#FF0000"), ("A6", "#00FF00")]);
    let sorted = |key: SortKeySpec| -> Vec<String> {
        let op = OfficeEdit::SortRangeKeys { range: "A1:A6".into(), keys: vec![key], header: false, match_case: false };
        let result = edit(&grid, &assets, op).unwrap();
        (1..=6).map(|row| input(&result, &format!("A{row}"))).collect()
    };
    let key = |descending: bool, colour: Option<&str>| SortKeySpec {
        column: 1,
        descending,
        custom_order: None,
        on: designllm_contracts::SortOn::CellColor,
        colour: colour.map(str::to_owned),
    };
    assert_eq!(sorted(key(false, Some("rgb:FFFF0000"))), ["red", "red2", "plain", "blue", "plain2", "green"]);
    assert_eq!(sorted(key(true, Some("rgb:FF00FF00"))), ["red", "plain", "blue", "red2", "plain2", "green"]);
    assert_eq!(sorted(key(false, None)), ["plain", "plain2", "red", "blue", "red2", "green"]);
}

#[test]
fn a_sort_colour_is_checked_against_its_form() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "x"), ("A2", "y")]);
    let run = |on: designllm_contracts::SortOn, colour: Option<&str>| {
        let key = SortKeySpec { column: 1, descending: false, custom_order: None, on, colour: colour.map(str::to_owned) };
        edit(&grid, &assets, OfficeEdit::SortRangeKeys { range: "A1:A2".into(), keys: vec![key], header: false, match_case: false })
    };
    assert!(run(designllm_contracts::SortOn::CellColor, Some("red")).is_err());
    assert!(run(designllm_contracts::SortOn::Values, Some("rgb:FFFF0000")).is_err());
    assert!(run(designllm_contracts::SortOn::FontColor, Some("indexed:2")).is_ok());
}

#[test]
fn text_to_columns_splits_each_text_cell_into_the_cells_to_its_right() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "a,1"), ("A2", "b,2"), ("A3", "plain")]);
    let split = designllm_contracts::TextSplit::Delimited { tab: false, semicolon: false, comma: true, space: false, other: None, consecutive: false, qualifier: None };
    let result = edit(&grid, &assets, OfficeEdit::TextToColumns { range: "A1:A3".into(), split, columns: Vec::new() }).unwrap();
    assert_eq!((input(&result, "A1"), input(&result, "B1")), ("a".to_owned(), "1".to_owned()));
    assert_eq!((input(&result, "A2"), input(&result, "B2")), ("b".to_owned(), "2".to_owned()));
    assert_eq!(input(&result, "A3"), "plain");
    assert_eq!(input(&result, "B3"), "");
}

fn shown(artifact: &Artifact, cell: &str) -> (String, String) {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => {
            let found = &sheets[0].cells[cell];
            (found.display.clone(), found.number_format.clone())
        }
        _ => panic!("not a workbook"),
    }
}

#[test]
fn text_to_columns_gives_each_part_the_data_format_of_its_column() {
    builtin_formats::with_locale("ko-KR", || {
        let assets = Assets::default();
        let grid = typed(&book(&assets), &assets, &[("A1", "12/4/26;12/4/26;abc")]);
        let split = designllm_contracts::TextSplit::Delimited { tab: false, semicolon: true, comma: false, space: false, other: None, consecutive: false, qualifier: None };
        let columns = vec![TextColumnFormat::Mdy, TextColumnFormat::Dmy, TextColumnFormat::General];
        let result = edit(&grid, &assets, OfficeEdit::TextToColumns { range: "A1:A1".into(), split, columns }).unwrap();
        assert_eq!(shown(&result, "A1"), ("2026-12-04".to_owned(), "yyyy-mm-dd".to_owned()));
        assert_eq!(shown(&result, "B1"), ("2026-04-12".to_owned(), "yyyy-mm-dd".to_owned()));
        assert_eq!(shown(&result, "C1"), ("abc".to_owned(), "general".to_owned()));
    })
}

#[test]
fn a_skipped_part_is_left_out_and_the_parts_after_it_move_one_column_left() {
    builtin_formats::with_locale("ko-KR", || {
        let assets = Assets::default();
        let grid = typed(&book(&assets), &assets, &[("A1", "x;12/4/26;y")]);
        let split = designllm_contracts::TextSplit::Delimited { tab: false, semicolon: true, comma: false, space: false, other: None, consecutive: false, qualifier: None };
        let columns = vec![TextColumnFormat::Skip, TextColumnFormat::Mdy, TextColumnFormat::General];
        let result = edit(&grid, &assets, OfficeEdit::TextToColumns { range: "A1:A1".into(), split, columns }).unwrap();
        assert_eq!(shown(&result, "A1").0, "2026-12-04");
        assert_eq!(input(&result, "B1"), "y");
        assert_eq!(input(&result, "C1"), "");
    })
}

#[test]
fn a_text_column_keeps_digits_as_text_under_the_text_format() {
    builtin_formats::with_locale("ko-KR", || {
        let assets = Assets::default();
        let grid = typed(&book(&assets), &assets, &[("A1", "1204;12/4/26")]);
        let split = designllm_contracts::TextSplit::Delimited { tab: false, semicolon: true, comma: false, space: false, other: None, consecutive: false, qualifier: None };
        let columns = vec![TextColumnFormat::Text, TextColumnFormat::Mdy];
        let result = edit(&grid, &assets, OfficeEdit::TextToColumns { range: "A1:A1".into(), split, columns }).unwrap();
        assert_eq!(shown(&result, "A1"), ("1204".to_owned(), "@".to_owned()));
        assert_eq!(shown(&result, "B1").0, "2026-12-04");
    })
}

#[test]
fn a_protected_sheet_refuses_locked_cells_until_it_is_unprotected() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[("A1", "kept")]);
    let protected = edit(&grid, &assets, OfficeEdit::ProtectSheet { password: Some("pw".into()), allow: designllm_contracts::SheetAllowances::default() }).unwrap();
    let blocked = WorkbookEngine.prepare_change(&protected, &[Operation::SetText { node_id: "1!A1".into(), text: "changed".into() }], &ctx(&assets));
    assert!(blocked.is_err());
    assert_eq!(input(&protected, "A1"), "kept");
    assert!(edit(&protected, &assets, OfficeEdit::UnprotectSheet { password: Some("wrong".into()) }).is_err());
    let unprotected = edit(&protected, &assets, OfficeEdit::UnprotectSheet { password: Some("pw".into()) }).unwrap();
    assert_eq!(input(&typed(&unprotected, &assets, &[("A1", "changed")]), "A1"), "changed");
}

#[test]
fn excel_data_tools_decimal_ties_and_multiple_keys() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "'1.2"), ("B1", "y"), ("A2", "1.25"), ("B2", "Y"),
        ("A3", "1.25"), ("B3", "y"), ("A4", "1.25"), ("B4", "x"),
    ]);
    let grid = format(&grid, &assets, "A2:A4", "0.0");
    let result = edit(&grid, &assets, OfficeEdit::RemoveDuplicates { range: "A1:B4".into(), columns: vec![1, 2], header: false }).unwrap();
    assert_eq!(input(&result, "A1"), "1.2");
    assert_eq!(input(&result, "A2"), "1.25");
    assert_eq!(input(&result, "B2"), "Y");
    assert_eq!(input(&result, "B3"), "x");
    assert_eq!(input(&result, "B4"), "");
}

#[test]
fn excel_data_tools_replace_uses_formula_text_and_distinguishes_width() {
    let assets = Assets::default();
    let grid = typed(&book(&assets), &assets, &[
        ("A1", "ＡＢ"), ("A2", "AB"), ("A3", "ab"), ("A4", "=A1&\" text\""),
        ("A5", "=\"old\"&\"x\""), ("A6", "1234"), ("A7", "=SUM(A11,1)"),
    ]);
    let grid = format(&grid, &assets, "A6", "#,##0");
    let replace = |find: &str, replacement: &str| OfficeEdit::ReplaceText {
        range: Some("A1:A7".into()), find: find.into(), replace: replacement.into(),
        options: FindOptions { look_in: FindLookIn::Values, ..Default::default() },
    };
    let grid = edit(&grid, &assets, replace("AB", "x")).unwrap();
    assert_eq!(input(&grid, "A1"), "ＡＢ");
    assert_eq!(input(&grid, "A2"), "x");
    assert_eq!(input(&grid, "A3"), "x");
    let grid = edit(&grid, &assets, replace("1,234", "X")).unwrap();
    assert_eq!(input(&grid, "A6"), "1234");
    let grid = edit(&grid, &assets, replace("OLD", "x")).unwrap();
    assert_eq!(input(&grid, "A5"), "=\"x\"&\"x\"");
    let grid = edit(&grid, &assets, replace("1", "9")).unwrap();
    assert_eq!(input(&grid, "A4"), "=A9&\" text\"");
    assert_eq!(input(&grid, "A6"), "9234");
    assert_eq!(input(&grid, "A7"), "=SUM(A99,9)");
}
