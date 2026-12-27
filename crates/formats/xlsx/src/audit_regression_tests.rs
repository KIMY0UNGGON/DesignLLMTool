use super::*;

mod excel_axes;
mod excel_data_tools;
mod excel_display;
mod excel_functions;
mod excel_pivot;
mod excel_sheets;
mod excel_cases;
mod stale_ref_cache;

#[derive(Default)]
struct Assets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> { Ok(self.0.lock().unwrap()[&asset.sha256].clone()) }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> { unreachable!() }
}
struct Renderer;
impl RenderProvider for Renderer {
    fn shape_text(&self, _: &str, _: &Style) -> DltResult<ShapedText> { unreachable!() }
    fn encode(&self, _: &RenderScene, _: &str, _: &RenderProfile, _: &dyn AssetStore) -> DltResult<EncodedOutput> { unreachable!() }
    fn font_catalog_fingerprint(&self) -> String { String::new() }
    fn available_fonts(&self) -> Vec<String> { Vec::new() }
    fn hit_test(&self, _: &RenderPage, _: Point) -> DltResult<Option<HitTestResult>> { unreachable!() }
    fn caret_rect(&self, _: &RenderPage, _: &TextPosition) -> DltResult<Rect> { unreachable!() }
    fn selection_rects(&self, _: &RenderPage, _: &TextRange) -> DltResult<Vec<Rect>> { unreachable!() }
}

fn formula_book(kind: ArtifactKind, array: bool) -> (Package, String) {
    let bytes = blank().unwrap();
    let bytes = if kind == ArtifactKind::Xlsm { sheet::macro_enabled_blank(&bytes).unwrap() } else { bytes };
    let mut pkg = Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let mut rows = String::new();
    for row in 1..=50 {
        let input = if row == 15 { 100 } else { row };
        let formula = if array {
            if row == 1 { "<f t=\"array\" ref=\"B1:B50\">A1:A50*2</f>".to_owned() } else { String::new() }
        } else if row == 1 {
            "<f t=\"shared\" si=\"0\" ref=\"B1:B50\">A1*2</f>".to_owned()
        } else { "<f t=\"shared\" si=\"0\"/>".to_owned() };
        let sum = if row == 1 { "<c r=\"C1\"><f>SUM(B1:B50)</f><v>2550</v></c>" } else { "" };
        rows.push_str(&format!("<row r=\"{row}\"><c r=\"A{row}\"><v>{input}</v></c><c r=\"B{row}\">{formula}<v>{}</v></c>{sum}</row>", row * 2));
    }
    pkg.set_part(&part, format!("<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{rows}</sheetData></worksheet>").into_bytes()).unwrap();
    (pkg, part)
}

fn saved_value(pkg: &Package, part: &str, addr: &str) -> Option<String> {
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(addr))?
        .children().find(|n| n.tag_name().name() == "v").and_then(|n| n.text()).map(str::to_owned)
}

#[test]
fn whole_column_match_and_frequency_keep_blank_rows_and_scalar_branches() {
    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
    model.set_user_input(0, 1, 1, "7".into()).unwrap();
    model.set_user_input(0, 5, 1, "0".into()).unwrap();
    model.set_user_input(0, 1, 2, "=MATCH(0,A:A,0)".into()).unwrap();
    model.set_user_input(0, 2, 2, "=MATCH(42,A:A,0)".into()).unwrap();
    model.set_user_array_formula(0, 1, 3, 1, 2, r#"=FREQUENCY(IFERROR(IF(A:A=7,MATCH(7,A:A,0)),""),{1})"#).unwrap();
    model.set_user_array_formula(0, 1, 4, 1, 2, r#"=FREQUENCY(IF(A:A="",2,1),{1})"#).unwrap();
    model.evaluate();
    let value = |r, c| model.get_formatted_cell_value(0, r, c).unwrap();
    assert_eq!(value(1, 2), "5");
    assert_eq!(value(2, 2), "#N/A");
    assert_eq!(value(1, 3), "1");
    assert_eq!(value(2, 3), "0");
    assert_eq!(value(1, 4), "2");
    assert_eq!(value(2, 4), "1048574");
}

#[test]
fn repeated_literals_keep_cell_types_styles_and_merge_protection() {
    let mut package = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&package).unwrap().remove(0);
    let body = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><v>1</v></c><c r="B1" t="b"><v>1</v></c><c r="C1"><v>1</v></c></row>
        <row r="2"><c r="A2"><v>1</v></c><c r="B2"><f>A1+1</f><v>2</v></c></row>
        </sheetData><mergeCells count="1"><mergeCell ref="C1:D1"/></mergeCells></worksheet>"#;
    package.set_part(&part, body.as_bytes().to_vec()).unwrap();
    style::format(&mut package, &part, ((2, 1), (2, 1)), Some("0.00"), None).unwrap();
    let model = read_model(&package.encode().unwrap()).unwrap();
    let sheet = &view(&model, &package).unwrap()[0];
    assert_eq!(sheet.cells["A1"], sheet.cells["C1"]);
    assert_eq!(sheet.cells["B1"].value_kind.as_deref(), Some("boolean"));
    assert_eq!(sheet.cells["A2"].display, "1.00");
    assert_eq!(sheet.cells["B2"].input, "=A1+1");
    assert_eq!(sheet.merges, ["C1:D1"]);
    assert!(sheet::set_cell(&package, &part, "D1", 1, 4, "blocked").is_err());
}

#[test]
fn bug58_shared_and_fixed_array_cache_follows_evaluated_cells() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for array in [true, false] {
            let (mut pkg, part) = formula_book(kind, array);
            let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
            assert!(state.special_complete && state.array_complete && state.safety_tracked);
            sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, None, true).unwrap();
            assert_eq!(saved_value(&pkg, &part, "B15").as_deref(), Some("200"), "{kind:?} array={array}");
            assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2720"), "{kind:?} array={array}");
            assert_eq!(saved_value(&pkg, &part, "B1").as_deref(), Some("2"));
            assert_eq!(saved_value(&pkg, &part, "B50").as_deref(), Some("100"));
        }
    }
}

#[test]
fn bug58_engine_edit_save_reopen_keeps_formula_groups_and_values() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for array in [false, true] {
            let (mut pkg, part) = formula_book(kind, array);
            let bytes = sheet::set_cell(&pkg, &part, "A15", 15, 1, "15").unwrap();
            pkg.set_part(&part, bytes).unwrap();
            let assets = Assets::default();
            let ctx = EngineContext { assets: &assets, renderer: &Renderer };
            let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
            let book = WorkbookEngine.open(&OpenInput { kind, title: "group".into(), asset }, &ctx).unwrap();
            let edit = Operation::SetText { node_id: "1!A15".into(), text: "100".into() };
            let changed = WorkbookEngine.prepare_change(&book, &[edit], &ctx).unwrap().artifact;
            let saved = WorkbookEngine.encode_native(&changed, &ctx).unwrap();
            let output = Package::open(&saved.bytes).unwrap();
            assert_eq!(saved_value(&output, &part, "B15").as_deref(), Some("200"), "{kind:?} array={array}");
            assert_eq!(saved_value(&output, &part, "C1").as_deref(), Some("2720"), "{kind:?} array={array}");
            let doc = sheet::document(output.part(&part).unwrap()).unwrap();
            let first = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B1")).unwrap();
            let f = sheet::child(first, "f").unwrap();
            assert_eq!(f.attribute("t"), Some(if array { "array" } else { "shared" }));
            assert_eq!(f.attribute("ref"), Some("B1:B50"));
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
            let ArtifactBody::Workbook(sheets) = reopened.body else { panic!("not workbook") };
            assert_eq!(sheets[0].cells["B15"].display, "200");
            assert_eq!(sheets[0].cells["C1"].display, "2720");
        }
    }
}

#[test]
fn bug58_manual_mode_keeps_shared_and_array_caches_until_recalculation() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for array in [false, true] {
            let (mut pkg, part) = formula_book(kind, array);
            calc::set_mode(&mut pkg, WorkbookCalcMode::Manual).unwrap();
            let (model, state) = read_calc(&pkg.encode().unwrap(), Some(&BTreeSet::new())).unwrap();
            sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, Some(&BTreeSet::new()), false).unwrap();
            assert_eq!(saved_value(&pkg, &part, "B15").as_deref(), Some("30"), "{kind:?} array={array}");
            assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2550"), "{kind:?} array={array}");
        }
    }
}

#[test]
fn bug58_manual_recalculation_updates_the_whole_fixed_array_only() {
    let (mut pkg, part) = formula_book(ArtifactKind::Xlsx, true);
    calc::set_mode(&mut pkg, WorkbookCalcMode::Manual).unwrap();
    let only = BTreeSet::from([(0, 1, 2)]);
    let (model, state) = read_calc(&pkg.encode().unwrap(), Some(&only)).unwrap();
    assert!(state.source_complete && state.safety_tracked);
    sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, Some(&only), false).unwrap();
    assert_eq!(saved_value(&pkg, &part, "B15").as_deref(), Some("200"));
    assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2550"));
}

#[test]
fn bug58_unsupported_shared_and_array_never_replace_source_or_dependent_cache() {
    for array in [false, true] {
        let (mut pkg, part) = formula_book(ArtifactKind::Xlsx, array);
        let bytes = pkg.part(&part).unwrap();
        let text = std::str::from_utf8(bytes).unwrap()
            .replace(if array { "A1:A50*2" } else { "A1*2" }, if array { "IFERROR(UNSUPPORTEDFUNCTION(A1:A50),0)" } else { "IFERROR(UNSUPPORTEDFUNCTION(A1),0)" })
            .replace("SUM(B1:B50)", "IFERROR(SUM(B1:B50),77)");
        pkg.set_part(&part, text.into_bytes()).unwrap();
        let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
        let empty = BTreeSet::new();
        sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, if state.safety_tracked { None } else { Some(&empty) }, true).unwrap();
        assert_eq!(saved_value(&pkg, &part, "B15").as_deref(), Some("30"), "array={array}");
        assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2550"), "array={array}");
    }
}

#[test]
fn bug58_fixed_array_conditional_does_not_write_wrong_values() {
    let (mut pkg, part) = formula_book(ArtifactKind::Xlsx, true);
    let text = std::str::from_utf8(pkg.part(&part).unwrap()).unwrap().replace("A1:A50*2", "IF(A1:A50&gt;10,A1:A50*2,0)");
    pkg.set_part(&part, text.into_bytes()).unwrap();
    let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    let empty = BTreeSet::new();
    sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, if state.safety_tracked { None } else { Some(&empty) }, true).unwrap();
    let actual = (saved_value(&pkg, &part, "B1"), saved_value(&pkg, &part, "B15"), saved_value(&pkg, &part, "C1"));
    assert_eq!(actual, (Some("0".into()), Some("200".into()), Some("2610".into())));
    assert_eq!(saved_value(&pkg, &part, "B50").as_deref(), Some("100"));
}

#[test]
fn bug58_shared_follower_outside_master_range_keeps_all_caches() {
    let (mut pkg, part) = formula_book(ArtifactKind::Xlsx, false);
    let text = std::str::from_utf8(pkg.part(&part).unwrap()).unwrap().replace("ref=\"B1:B50\"", "ref=\"B1:B2\"");
    pkg.set_part(&part, text.into_bytes()).unwrap();
    let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    assert!(!state.source_complete && !state.safety_tracked);
    sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, Some(&BTreeSet::new()), true).unwrap();
    assert_eq!(saved_value(&pkg, &part, "B15").as_deref(), Some("30"));
    assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2550"));
}

#[test]
fn bug58_missing_array_output_does_not_save_an_inconsistent_total() {
    let (mut pkg, part) = formula_book(ArtifactKind::Xlsx, true);
    let text = std::str::from_utf8(pkg.part(&part).unwrap()).unwrap().replace("<c r=\"B15\"><v>30</v></c>", "");
    pkg.set_part(&part, text.into_bytes()).unwrap();
    let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    assert!(!state.source_complete && !state.safety_tracked);
    sheet::refresh_calculation_in(&mut pkg, std::slice::from_ref(&part), &model, &state.surrogates, Some(&BTreeSet::new()), true).unwrap();
    assert_eq!(saved_value(&pkg, &part, "B15"), None);
    assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("2550"));
}

fn metadata_book(kind: ArtifactKind, validation_formula: &str) -> (Package, String) {
    let bytes = blank().unwrap();
    let bytes = if kind == ArtifactKind::Xlsm { sheet::macro_enabled_blank(&bytes).unwrap() } else { bytes };
    let mut pkg = Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (address, row, col, value) in [("C1", 1, 3, "9"), ("C2", 2, 3, "3"), ("C3", 3, 3, "6")] {
        let bytes = sheet::set_cell(&pkg, &part, address, row, col, value).unwrap();
        pkg.set_part(&part, bytes).unwrap();
    }
    notes::set(&mut pkg, &part, "A1", "tester", "preserved").unwrap();
    let bytes = pkg.part(&part).unwrap().to_vec();
    let doc = sheet::document(&bytes).unwrap();
    let rule = format!("<dataValidations xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"1\"><dataValidation type=\"whole\" sqref=\"V1\"><formula1>{validation_formula}</formula1></dataValidation></dataValidations>");
    let at = doc.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "legacyDrawing").map(|n| n.range().start);
    let updated = designllm_package::xml::apply_checked(&bytes, vec![designllm_package::xml::insert_child(&bytes, &doc.root_element().range(), at, &rule).unwrap()]).unwrap();
    pkg.set_part(&part, updated).unwrap();
    (pkg, part)
}

#[test]
fn bug69_disjoint_notes_and_validation_allow_copy_move_and_sort() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let (original, part) = metadata_book(kind, "1");
        let vml = notes::vml_target(&original, &part).unwrap().unwrap();
        let original_vml = original.part(&vml).unwrap().to_vec();
        for mode in [Some(CopyMode::All), None] {
            let mut pkg = Package::open(&original.encode().unwrap()).unwrap();
            copy_range::apply(&mut pkg, 0, "C1", "C3", mode).unwrap();
            assert_eq!(saved_value(&pkg, &part, "C3").as_deref(), Some("9"));
            assert_eq!(notes::view(&pkg, &part).unwrap()["A1"].text, "preserved");
            assert_eq!(pkg.part(&vml).unwrap(), original_vml);
            assert!(String::from_utf8_lossy(pkg.part(&part).unwrap()).contains("sqref=\"V1\""));
        }
        let mut pkg = Package::open(&original.encode().unwrap()).unwrap();
        sort::apply(&mut pkg, &part, 0, ((1, 3), (3, 3)), 3, false, false).unwrap();
        assert_eq!(saved_value(&pkg, &part, "C1").as_deref(), Some("3"));
        assert_eq!(notes::view(&pkg, &part).unwrap()["A1"].text, "preserved");
        assert_eq!(pkg.part(&vml).unwrap(), original_vml);
        assert!(String::from_utf8_lossy(pkg.part(&part).unwrap()).contains("sqref=\"V1\""));
    }
}

#[test]
fn bug69_intersections_and_untracked_validation_formulas_are_refused() {
    let (original, part) = metadata_book(ArtifactKind::Xlsx, "1");
    for (from, to) in [("A1", "C3"), ("C1", "A1"), ("V1", "C1"), ("C1", "V1")] {
        let mut pkg = Package::open(&original.encode().unwrap()).unwrap();
        assert!(copy_range::apply(&mut pkg, 0, from, to, Some(CopyMode::All)).is_err(), "{from} to {to}");
    }
    let mut pkg = Package::open(&original.encode().unwrap()).unwrap();
    assert!(sort::apply(&mut pkg, &part, 0, ((1, 1), (3, 3)), 3, false, false).is_err());
    let (mut pkg, _) = metadata_book(ArtifactKind::Xlsx, "C1");
    assert!(copy_range::apply(&mut pkg, 0, "C1", "C3", None).is_err());
    let (mut pkg, part) = metadata_book(ArtifactKind::Xlsx, "W1");
    copy_range::apply(&mut pkg, 0, "C1", "C3", None).unwrap();
    assert!(String::from_utf8_lossy(pkg.part(&part).unwrap()).contains("<formula1>W1</formula1>"));
    let (mut pkg, _) = metadata_book(ArtifactKind::Xlsx, "&quot;x&quot;&amp;C1&amp;&quot;y&quot;");
    assert!(copy_range::apply(&mut pkg, 0, "C1", "C3", None).is_err());
    let (mut pkg, _) = metadata_book(ArtifactKind::Xlsx, "1");
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let sheet_name = book.descendants().find(|n| n.tag_name().name() == "sheet").unwrap().attribute("name").unwrap().to_owned();
    names::add(&mut pkg, "Watch", None, &format!("'{sheet_name}'!$C$1"), false, None).unwrap();
    let before = pkg.encode().unwrap();
    assert!(copy_range::apply(&mut pkg, 0, "C1", "C3", None).is_err());
    assert_eq!(pkg.encode().unwrap(), before);
    let (mut pkg, part) = metadata_book(ArtifactKind::Xlsx, "1");
    let vml = notes::vml_target(&pkg, &part).unwrap().unwrap();
    let bytes = pkg.part(&vml).unwrap().to_vec();
    let doc = sheet::document(&bytes).unwrap();
    let control = r#"<v:shape id="_x0000_s9000"><x:ClientData ObjectType="Button"><x:Row>8</x:Row><x:Column>8</x:Column></x:ClientData></v:shape>"#;
    let bytes = designllm_package::xml::apply_checked(&bytes, vec![designllm_package::xml::insert_child(&bytes, &doc.root_element().range(), None, control).unwrap()]).unwrap();
    pkg.set_part(&vml, bytes).unwrap();
    assert!(copy_range::apply(&mut pkg, 0, "C1", "C3", Some(CopyMode::All)).is_err());
}
