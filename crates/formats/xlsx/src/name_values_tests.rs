//! The 값 of a formula name that the desktop cannot read from its text (`names::engine_values`). The expectations are what
//! Excel 16 ko-KR's 이름 관리자 shows, measured in `crates/desktop/src/app/workbook/defined_names_truth.json` (sections m2 and
//! m4) and, for the sheet-scoped names, in `testdata/06_sheet_scoped_names_truth.json` (the measured book
//! `testdata/06_sheet_scoped_names.xlsx`). The sheet is `Sheet1` with A1 `Rate`, B2 0.1 (so `TaxRate` is B2), and B3:B5 = 10,
//! 20, 30.
use super::*;

const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Rate</t></is></c></row><row r="2"><c r="B2"><v>0.1</v></c></row><row r="3"><c r="B3"><v>10</v></c></row><row r="4"><c r="B4"><v>20</v></c></row><row r="5"><c r="B5"><v>30</v></c></row></sheetData></worksheet>"#;

/// Formula names that Excel shows as a value the engine computes: name, refers-to text, the 값 Excel shows.
const MEASURED: [(&str, &str, &str); 17] = [
    ("NetPrice", "TaxRate*100", "10"),
    ("DivErr", "1/0", "#DIV/0!"),
    ("F_ArrMul", "Sheet1!$B$3:$B$5*2", "{20;40;60}"),
    ("F_Big", "2^70", "1.18059162071741E+21"),
    ("F_Bool", "1=1", "TRUE"),
    ("F_NoName", "NoSuchName+1", "#NAME?"),
    ("F_Sum01", "0.1+0.2", "0.3"),
    ("F_Third", "1/3", "0.333333333333333"),
    ("F_Text", "\"a\"&\"b\"", "ab"),
    ("F_Times2", "Sheet1!$B$3*2", "20"),
    ("G_Cmp", "1<2", "TRUE"),
    ("G_Div", "10/4", "2.5"),
    ("G_ErrConst", "#DIV/0!", "#DIV/0!"),
    ("G_Pow", "2^3", "8"),
    ("G_RefErr", "Sheet1!$B$3+Sheet1!$A$1", "#VALUE!"),
    ("G_TextCat", "Sheet1!$A$1&\"x\"", "Ratex"),
    ("G_TrueF", "TRUE", "TRUE"),
];

/// Names the desktop shows from their text (a constant, a function, a parenthesis, a percent sign, a range): no engine value.
const TEXT_DECIDED: [(&str, &str); 9] = [
    ("Qty", "Sheet1!$B$3:$B$5"),
    ("ConstPi", "6.28318"),
    ("TextConst", "\"hello\""),
    ("SumQty", "SUM(Sheet1!$B$3:$B$5)"),
    ("F_Ref1", "Sheet1!$B$3:$B$3"),
    ("G_Paren", "(1+2)"),
    ("G_Pct", "50%"),
    ("G_TextRef", "Sheet1!$A$1"),
    ("F_Neg", "-0.5"),
];

fn book(defined: &[(&str, Option<u32>, &str)]) -> Vec<u8> {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    pkg.set_part("xl/worksheets/sheet1.xml", SHEET.as_bytes().to_vec()).unwrap();
    names::add(&mut pkg, "TaxRate", None, "Sheet1!$B$2", false, None).unwrap();
    for (name, scope, refers_to) in defined {
        names::add(&mut pkg, name, *scope, refers_to, false, None).unwrap();
    }
    pkg.encode().unwrap()
}

fn open(bytes: &[u8]) -> Artifact {
    let asset = AssetRef { sha256: sha256(bytes), mime: MIME.into(), bytes: bytes.len() as u64 };
    from_bytes(ArtifactKind::Xlsx, bytes, asset, "names", "imported").unwrap()
}

/// The 값 the file's name list carries for the name `name` in `scope` (`None` for the workbook); None when it has none.
fn value_of(artifact: &Artifact, name: &str, scope: Option<u64>) -> Option<String> {
    let list = artifact.native.as_ref().unwrap().preserved.get(WORKBOOK_NAMES_KEY)?.as_array()?;
    list.iter()
        .find(|item| item["name"].as_str() == Some(name) && item["scope"].as_u64() == scope)
        .and_then(|item| item["value"].as_str().map(str::to_owned))
}

#[test]
fn formula_names_show_the_values_excel_shows() {
    let mut defined: Vec<(&str, Option<u32>, &str)> = MEASURED.iter().map(|(name, refers_to, _)| (*name, None, *refers_to)).collect();
    defined.extend(TEXT_DECIDED.iter().map(|(name, refers_to)| (*name, None, *refers_to)));
    let artifact = open(&book(&defined));
    let mut mismatches = Vec::new();
    for (name, refers_to, excel) in MEASURED {
        let shown = value_of(&artifact, name, None);
        if shown.as_deref() != Some(excel) {
            mismatches.push(format!("{name} (={refers_to}): Excel {excel:?}, ours {shown:?}"));
        }
    }
    assert!(mismatches.is_empty(), "values differ from Excel:\n{}", mismatches.join("\n"));
}

#[test]
fn names_the_desktop_reads_from_their_text_get_no_engine_value() {
    let mut defined: Vec<(&str, Option<u32>, &str)> = TEXT_DECIDED.iter().map(|(name, refers_to)| (*name, None, *refers_to)).collect();
    defined.push(("NetPrice", None, "TaxRate*100"));
    let artifact = open(&book(&defined));
    for (name, refers_to) in TEXT_DECIDED {
        assert_eq!(value_of(&artifact, name, None), None, "{name} (={refers_to}) is shown from its text");
    }
    assert_eq!(value_of(&artifact, "TaxRate", None), None, "a reference to a cell is shown from its text");
}

#[test]
fn the_fixture_net_price_is_ten_and_its_text_names_have_no_value() {
    let bytes = include_bytes!("../testdata/05_defined_names.xlsx");
    let artifact = open(bytes);
    assert_eq!(value_of(&artifact, "NetPrice", None).as_deref(), Some("10"), "NetPrice = TaxRate*100 in Excel");
    assert_eq!(value_of(&artifact, "Qty", None), None, "a range is listed element by element from its cells");
    assert_eq!(value_of(&artifact, "AllSheetsB2", None), None, "a 3-D reference is shown as {{...}}");
}

#[test]
fn the_first_reference_to_a_local_name_is_not_bound() {
    // Measured (testdata/07_local_name_binding_truth.json): the first formula in the list that reads Local_Total stays as it is and
    // is #NAME?; a later one reads a local name (the test below).
    let mut pkg = Package::open(include_bytes!("../testdata/05_defined_names.xlsx")).unwrap();
    names::add(&mut pkg, "LocalDouble", Some(1), "Local_Total*2", false, None).unwrap();
    let artifact = open(&pkg.encode().unwrap());
    assert_eq!(value_of(&artifact, "LocalDouble", Some(1)).as_deref(), Some("#NAME?"));
}

#[test]
fn a_sheet_scoped_array_name_is_written_on_its_own_sheet() {
    // Measured in Excel (이름 관리자 값 {20;40;60}): Sheet1!B3:B5 is 10, 20, 30, so Sheet2's LocalArr is {20;40;60}.
    let mut pkg = Package::open(include_bytes!("../testdata/05_defined_names.xlsx")).unwrap();
    names::add(&mut pkg, "LocalArr", Some(1), "Sheet1!$B$3:$B$5*2", false, None).unwrap();
    let artifact = open(&pkg.encode().unwrap());
    assert_eq!(value_of(&artifact, "LocalArr", Some(1)).as_deref(), Some("{20;40;60}"));
}

#[test]
fn numbers_texts_and_arrays_are_written_as_excel_writes_them() {
    // 2/3 and 1/7 are 15 significant digits, rounded; 0-2^70 is the negative of the measured 2^70. The text array and the
    // two-dimensional array are the form Excel uses for arrays (quoted texts, ";" between rows, "," between columns); they
    // are not measured here.
    let cases = [
        ("TwoThirds", "2/3", "0.666666666666667"),
        ("Seventh", "1/7", "0.142857142857143"),
        ("NegBig", "0-2^70", "-1.18059162071741E+21"),
        ("TextArr", "Sheet1!$B$3:$B$5&\"x\"", "{\"10x\";\"20x\";\"30x\"}"),
        ("Grid", "{1,2;3,4}*2", "{2,4;6,8}"),
    ];
    let defined: Vec<(&str, Option<u32>, &str)> = cases.iter().map(|(name, refers_to, _)| (*name, None, *refers_to)).collect();
    let artifact = open(&book(&defined));
    let mut mismatches = Vec::new();
    for (name, refers_to, expected) in cases {
        let shown = value_of(&artifact, name, None);
        if shown.as_deref() != Some(expected) {
            mismatches.push(format!("{name} (={refers_to}): expected {expected:?}, ours {shown:?}"));
        }
    }
    assert!(mismatches.is_empty(), "values differ:\n{}", mismatches.join("\n"));
}

/// Every stored cell of the model with its value, in the model's order. Empty cells are listed too, so a cell left behind shows.
fn cells_of(model: &Model<'_>) -> Vec<String> {
    model
        .get_all_cells()
        .into_iter()
        .map(|cell| format!("{}!{}:{} = {:?}", cell.index, cell.row, cell.column, model.get_cell_value_by_index(cell.index, cell.row, cell.column)))
        .collect()
}

#[test]
fn the_scratch_evaluation_leaves_the_model_the_view_and_the_saved_bytes_as_they_were() {
    let bytes = book(&[("NetPrice", None, "TaxRate*100"), ("ArrMul", None, "Sheet1!$B$3:$B$5*2"), ("Cmp", Some(0), "1<2"), ("LocalArr", Some(0), "Sheet1!$B$3:$B$5*2")]);
    let package = Package::open(&bytes).unwrap();
    let saved = package.encode().unwrap();
    let (mut model, _) = read_calc(&bytes, Some(&BTreeSet::new())).unwrap();
    let sheets_before = model.get_worksheets_properties().len();
    let cells_before = cells_of(&model);
    let view_before = serde_json::to_string(&view(&model, &package).unwrap()).unwrap();
    let mut rows = names::list(&package).unwrap();
    names::engine_values(&mut model, &mut rows).unwrap();
    assert_eq!(rows.iter().filter(|row| row.value.is_some()).count(), 4, "all four names get a value");
    assert_eq!(rows.iter().find(|row| row.name == "LocalArr").unwrap().value.as_deref(), Some("{20;40;60}"), "the sheet name's array");
    assert_eq!(model.get_worksheets_properties().len(), sheets_before, "the scratch sheet is deleted");
    assert_eq!(cells_of(&model), cells_before, "the stored cells are the ones the file gave the model");
    assert_eq!(serde_json::to_string(&view(&model, &package).unwrap()).unwrap(), view_before, "the view is the same");
    assert_eq!(package.encode().unwrap(), saved, "the saved bytes are the same");
    // A second evaluation on the same model gives the same values, so nothing the first one wrote is left to change them.
    let first: Vec<Option<String>> = rows.iter().map(|row| row.value.clone()).collect();
    let mut again = names::list(&package).unwrap();
    names::engine_values(&mut model, &mut again).unwrap();
    assert_eq!(again.iter().map(|row| row.value.clone()).collect::<Vec<_>>(), first, "a second evaluation gives the same values");
}

#[test]
fn a_workbook_without_engine_names_is_not_evaluated() {
    let bytes = book(&[("Qty", None, "Sheet1!$B$3:$B$5"), ("ConstPi", None, "6.28318")]);
    let package = Package::open(&bytes).unwrap();
    let (mut model, _) = read_calc(&bytes, Some(&BTreeSet::new())).unwrap();
    let before = model.get_worksheets_properties().len();
    let mut rows = names::list(&package).unwrap();
    names::engine_values(&mut model, &mut rows).unwrap();
    assert_eq!(model.get_worksheets_properties().len(), before, "no scratch sheet is added");
    assert!(rows.iter().all(|row| row.value.is_none()));
}

const MEASURED_BOOK: &[u8] = include_bytes!("../testdata/06_sheet_scoped_names.xlsx");
const MEASURED_TRUTH: &str = include_str!("../testdata/06_sheet_scoped_names_truth.json");

/// Each name of the measured book whose 값 the engine gives (check `engine`) has the value Excel shows, and each name the desktop
/// shows from its text (check `text`) has no engine value. The `known_limit` rows are not asserted; their notes say why.
#[test]
fn the_measured_book_has_the_values_excel_shows() {
    let truth: Value = serde_json::from_str(MEASURED_TRUTH).unwrap();
    let artifact = open(MEASURED_BOOK);
    let mut mismatches = Vec::new();
    for item in truth["names"].as_array().unwrap() {
        let name = item["name"].as_str().unwrap();
        let scope: Option<u64> = match item["scope"].as_str().unwrap() {
            "workbook" => None,
            "Sheet1" => Some(0),
            "Sheet2" => Some(1),
            other => panic!("unknown scope {other}"),
        };
        let shown = value_of(&artifact, name, scope);
        match item["check"].as_str().unwrap() {
            "engine" => {
                let excel = item["excel_value"].as_str().unwrap();
                if shown.as_deref() != Some(excel) {
                    mismatches.push(format!("{name} ({}) = {}: Excel {excel:?}, ours {shown:?}", item["scope"], item["refers_to"]));
                }
            }
            "text" if shown.is_some() => mismatches.push(format!("{name} ({}) is shown from its text, but has {shown:?}", item["scope"])),
            _ => {}
        }
    }
    assert!(mismatches.is_empty(), "values differ from Excel:\n{}", mismatches.join("\n"));
}

#[test]
fn a_sheet_name_reads_the_workbook_name_not_the_sheet_name_of_the_same_name() {
    // Measured: Sheet1's TaxRate is 20 and the workbook TaxRate is 0.1, so L1_Shadow = TaxRate*100 is 10 (Sheet2's too).
    let artifact = open(MEASURED_BOOK);
    assert_eq!(value_of(&artifact, "L1_Shadow", Some(0)).as_deref(), Some("10"));
    assert_eq!(value_of(&artifact, "L2_Shadow", Some(1)).as_deref(), Some("10"));
}

#[test]
fn a_far_corner_cell_is_read_as_the_data_in_it() {
    // Measured: Sheet2's XFB1048576, XFC1048576 and XFD1048576 hold 3, 4 and 5; Sheet1's XFD10 holds 100.
    let artifact = open(MEASURED_BOOK);
    assert_eq!(value_of(&artifact, "L2_Far", Some(1)).as_deref(), Some("10"));
    assert_eq!(value_of(&artifact, "L2_FarSum", Some(1)).as_deref(), Some("15"));
    assert_eq!(value_of(&artifact, "L1_Cell", Some(0)).as_deref(), Some("200"));
    assert_eq!(value_of(&artifact, "WbFar", None).as_deref(), Some("10"));
}

#[test]
fn a_formula_name_that_uses_another_formula_name_takes_its_value() {
    // Measured: W_Q = Sheet1!$B$2*2 is 0.2, WbChain = W_Q*3 is 0.6, WbChain2 = WbChain*2 is 1.2, Sheet1's L1_WbRef = W_Q*3 is 0.6.
    let artifact = open(MEASURED_BOOK);
    assert_eq!(value_of(&artifact, "WbChain", None).as_deref(), Some("0.6"));
    assert_eq!(value_of(&artifact, "WbChain2", None).as_deref(), Some("1.2"));
    assert_eq!(value_of(&artifact, "L1_WbRef", Some(0)).as_deref(), Some("0.6"));
}

#[test]
fn a_sheet_qualified_name_in_a_formula_name_is_the_name_of_that_sheet() {
    // Measured (Evaluate): Sheet1!L1_Q*3 is 0.6 and Sheet2!Local_Total*2 is 14. The 이름 관리자 shows {...} for these; the desktop
    // dialog still shows the value (its display rule is a follow-up in workbook-ui).
    let artifact = open(MEASURED_BOOK);
    assert_eq!(value_of(&artifact, "L1_QualChain", Some(0)).as_deref(), Some("0.6"));
    assert_eq!(value_of(&artifact, "LocalQualDouble", Some(1)).as_deref(), Some("14"));
    assert_eq!(value_of(&artifact, "WbSeesLocal", None).as_deref(), Some("14"));
}

#[test]
fn the_scratch_evaluation_changes_nothing_in_the_measured_book() {
    let package = Package::open(MEASURED_BOOK).unwrap();
    let saved = package.encode().unwrap();
    let (mut model, _) = read_calc(MEASURED_BOOK, Some(&BTreeSet::new())).unwrap();
    let sheets_before = model.get_worksheets_properties().len();
    let cells_before = cells_of(&model);
    let view_before = serde_json::to_string(&view(&model, &package).unwrap()).unwrap();
    let mut rows = names::list(&package).unwrap();
    names::engine_values(&mut model, &mut rows).unwrap();
    assert_eq!(model.get_worksheets_properties().len(), sheets_before, "the scratch sheet is deleted");
    assert_eq!(cells_of(&model), cells_before, "the stored cells, circular ones included, are the ones the file gave the model");
    assert_eq!(serde_json::to_string(&view(&model, &package).unwrap()).unwrap(), view_before, "the view is the same");
    assert_eq!(package.encode().unwrap(), saved, "the saved bytes are the same");
}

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

#[test]
fn an_edit_keeps_the_values_and_changes_only_the_edited_cell() {
    let bytes = book(&[("NetPrice", None, "TaxRate*100")]);
    let assets = Assets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let asset = assets.put(&bytes, MIME).unwrap();
    let artifact = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "names".into(), asset }, &ctx).unwrap();
    assert_eq!(value_of(&artifact, "NetPrice", None).as_deref(), Some("10"));
    let edited = WorkbookEngine.prepare_change(&artifact, &[Operation::SetText { node_id: "1!B9".into(), text: "7".into() }], &ctx).unwrap().artifact;
    assert_eq!(value_of(&edited, "NetPrice", None).as_deref(), Some("10"), "the name keeps its value after an edit");
    assert_eq!(sheets(&edited).unwrap()[0].cells["B9"].display, "7", "the edit is in the cell");
    assert_eq!(sheets(&edited).unwrap()[0].cells["B3"].display, "10", "the other cells are as they were");
}

/// The fixture 05 with five names appended in this order. The first formula that reads Local_Total is #NAME?. Each later one reads
/// the local name of the lowest-numbered sheet listed before it: RefSecond reads Sheet2's (listed before Sheet1's, which comes later),
/// RefThird reads Sheet1's (listed before it), and RefFourth, a Sheet2 name, reads Sheet1's (the sheet name does not limit it).
/// Measured in Excel: testdata/07_local_name_binding_truth.json.
#[test]
fn a_later_reference_to_a_local_name_reads_the_lowest_sheet_listed_before_it() {
    let mut pkg = Package::open(include_bytes!("../testdata/05_defined_names.xlsx")).unwrap();
    names::add(&mut pkg, "RefFirst", Some(1), "Local_Total*2", false, None).unwrap();
    names::add(&mut pkg, "RefSecond", None, "Local_Total*3", false, None).unwrap();
    names::add(&mut pkg, "Local_Total", Some(0), "Sheet1!$B$3", false, None).unwrap();
    names::add(&mut pkg, "RefThird", None, "Local_Total*4", false, None).unwrap();
    names::add(&mut pkg, "RefFourth", Some(1), "Local_Total*5", false, None).unwrap();
    let artifact = open(&pkg.encode().unwrap());
    assert_eq!(value_of(&artifact, "RefFirst", Some(1)).as_deref(), Some("#NAME?"));
    assert_eq!(value_of(&artifact, "RefSecond", None).as_deref(), Some("21"));
    assert_eq!(value_of(&artifact, "RefThird", None).as_deref(), Some("40"));
    assert_eq!(value_of(&artifact, "RefFourth", Some(1)).as_deref(), Some("50"));
}
