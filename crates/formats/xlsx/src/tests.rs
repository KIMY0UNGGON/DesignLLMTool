use super::*;

#[path = "formula_preview_tests.rs"]
mod formula_preview_tests;
#[path = "protection_allowances_tests.rs"]
mod protection_allowances_tests;

#[derive(Default)]
struct TestAssets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for TestAssets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> { Ok(self.0.lock().unwrap()[&asset.sha256].clone()) }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> { unreachable!() }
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

fn open_fixture(bytes: &[u8], assets: &TestAssets) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    let asset = assets.put(bytes, MIME).unwrap();
    WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "fixture".into(), asset }, &ctx).unwrap()
}

#[test]
fn strict_workbook_keeps_its_namespaces_and_cell_text_after_editing() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = "xl/worksheets/sheet1.xml";
    let url = "http://purl.oclc.org/ooxml/spreadsheetml/main";
    pkg.set_part(part, format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{url}</t></is></c><c r="B1" t="d"><v>1990-01-01</v></c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    sheet::namespaces(&mut pkg, true).unwrap();
    let assets = TestAssets::default();
    let artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    let cells = &sheets(&artifact).unwrap()[0].cells;
    assert_eq!(cells["A1"].input, url);
    assert_eq!(cells["B1"].numeric_value, Some(32874.0));
    let edited = edit_fixture(&artifact, &assets, "1!C1", "25");
    let saved = package_of(&edited, &assets);
    assert!(sheet::is_strict(&saved).unwrap());
    let xml = sheet::document(saved.part(part).unwrap()).unwrap();
    assert!(xml.descendants().any(|n| n.has_tag_name((url, "c")) && n.attribute("r") == Some("C1")));
    assert!(xml.descendants().any(|n| n.has_tag_name((url, "t")) && n.text() == Some(url)));
}

#[test]
fn empty_relationships_on_normal_sheets_remain_invalid() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = "xl/workbook.xml";
    let text = std::str::from_utf8(pkg.part(part).unwrap()).unwrap().replace("r:id=\"rId1\"", "r:id=\"\"");
    pkg.set_part(part, text.into_bytes()).unwrap();
    sheet::prepare_view(&mut pkg).unwrap();
    assert!(sheet::parts(&pkg).is_err());
}

#[test]
fn macro_table_bounds_reject_malformed_ref_and_preserve_vba_on_edit() {
    let source = include_bytes!("../../../../fixtures/office/native-macro.xlsm");
    let mut pkg = Package::open(source).unwrap();
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let kind = ArtifactKind::Xlsm;
    let open = |bytes: &[u8]| {
        let asset = assets.put(bytes, mime(kind)).unwrap();
        WorkbookEngine.open(&OpenInput { kind, title: "macro".into(), asset }, &ctx).unwrap()
    };
    let original = open(source);
    let ops = [set_text("1!B2", "17")];
    let error = WorkbookEngine.prepare_change(&original, &ops, &ctx).expect_err("malformed table");
    let part = "xl/tables/table1.xml";
    assert!(error.message.contains(part) && error.message.contains("A1:C3'"), "{}", error.message);
    assert_eq!(sheets(&original).unwrap()[0].cells["B2"].display, "20");

    let xml = std::str::from_utf8(pkg.part(part).unwrap()).unwrap().replace("A1:C3'", "A1:C3");
    pkg.set_part(part, xml.into_bytes()).unwrap();
    let edited = apply_ops(&open(&pkg.encode().unwrap()), &assets, ops.to_vec());
    let saved = WorkbookEngine.encode_native(&edited, &ctx).unwrap();
    let reopened = open(&saved.bytes);
    assert_eq!(sheets(&reopened).unwrap()[0].cells["B2"].display, "17");
    let vba = "xl/vbaProject.bin";
    assert_eq!(package_of(&reopened, &assets).part(vba).unwrap(), pkg.part(vba).unwrap());
}

fn edit_fixture(artifact: &Artifact, assets: &TestAssets, id: &str, text: &str) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    WorkbookEngine.prepare_change(artifact, &[Operation::SetText { node_id: id.into(), text: text.into() }], &ctx).unwrap().artifact
}

#[test]
fn extreme_float_workbook_snapshot_round_trip_is_byte_identical() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let cells = ["13.200000000000001", "0.30000000000000004", "1e-300", "1.7976931348623157e308", "-0.0", "5e-324"]
        .iter().enumerate().map(|(i, v)| format!("<row r=\"{}\"><c r=\"A{}\"><v>{v}</v></c></row>", i + 1, i + 1)).collect::<String>();
    pkg.set_part(&part, format!("<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{cells}</sheetData></worksheet>").into_bytes()).unwrap();
    let assets = TestAssets::default();
    let artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    let first = WorkbookEngine.snapshot(&artifact).unwrap();
    assert_eq!(first, WorkbookEngine.snapshot(&WorkbookEngine.restore(&first).unwrap()).unwrap());
}

#[test]
fn unsupported_formulas_keep_their_source_cache_and_never_write_invalid_errors() {
    let mut custom = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&custom).unwrap().remove(0);
    custom.set_part(&part, br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1" t="n"><f>IFERROR(UNSUPPORTEDFUNCTION(A1),0)</f><v>123.00</v></c></row></sheetData></worksheet>"#.to_vec()).unwrap();
    let assets = TestAssets::default();
    let original = open_fixture(&custom.encode().unwrap(), &assets);
    let edited = edit_fixture(&original, &assets, "1!A1", "2");
    let saved = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
    assert!(std::str::from_utf8(saved.part(&part).unwrap()).unwrap().contains("<v>123.00</v>"));
    for bytes in [include_bytes!("../testdata/05_defined_names.xlsx").as_slice(), include_bytes!("../testdata/20_external_link.xlsx").as_slice()] {
        let assets = TestAssets::default();
        let original = open_fixture(bytes, &assets);
        let edited = edit_fixture(&original, &assets, "1!A1", "edited");
        let before = Package::open(bytes).unwrap();
        let after = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
        let parts = sheet::parts(&before).unwrap();
        for (part, addresses) in if before.names().iter().any(|p| p.starts_with("xl/externalLinks/")) { vec![(parts[0].clone(), vec!["B2", "B3"])] } else { vec![(parts[1].clone(), vec!["D2"])] } {
            let old = sheet::document(before.part(&part).unwrap()).unwrap();
            let new = sheet::document(after.part(&part).unwrap()).unwrap();
            for address in addresses {
                let a = old.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
                let b = new.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
                assert_eq!((a.attribute("t"), sheet::child(a, "v").and_then(|v| v.text())), (b.attribute("t"), sheet::child(b, "v").and_then(|v| v.text())));
            }
        }
        for part in sheet::parts(&after).unwrap() {
            let doc = sheet::document(after.part(&part).unwrap()).unwrap();
            for c in doc.descendants().filter(|n| n.tag_name().name() == "c" && n.attribute("t") == Some("e")) {
                assert!(matches!(sheet::child(c, "v").and_then(|v| v.text()), Some("#NULL!" | "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A" | "#GETTING_DATA" | "#SPILL!" | "#CALC!" | "#FIELD!" | "#BLOCKED!" | "#CONNECT!" | "#BUSY!" | "#UNKNOWN!")));
            }
        }
    }
    let assets = TestAssets::default();
    let original = open_fixture(include_bytes!("../testdata/20_external_link.xlsx"), &assets);
    let edited = edit_fixture(&original, &assets, "1!B2", "=[1]Rates!B2+5");
    let pkg = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
    let part = &sheet::parts(&pkg).unwrap()[0];
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B2")).unwrap();
    assert!(sheet::child(cell, "v").is_none());
    let edited = edit_fixture(&edited, &assets, "1!C30", "=UNSUPPORTEDFUNCTION(1)");
    let pkg = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
    let part = &sheet::parts(&pkg).unwrap()[0];
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("C30")).unwrap();
    assert!(sheet::child(cell, "v").is_none());
    let edited = edit_fixture(&edited, &assets, "1!C31", "=IFERROR(UNSUPPORTEDFUNCTION(1),0)");
    let pkg = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
    let part = &sheet::parts(&pkg).unwrap()[0];
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("C31")).unwrap();
    assert!(sheet::child(cell, "v").is_none());
}

#[test]
fn three_dimensional_sum_and_ordinary_formula_recalculate() {
    let bytes = include_bytes!("../testdata/16_formulas_arrays_3d.xlsx");
    let assets = TestAssets::default();
    let artifact = open_fixture(bytes, &assets);
    let artifact = edit_fixture(&artifact, &assets, "1!G20", "=A1*2");
    let artifact = edit_fixture(&artifact, &assets, "1!A1", "20");
    let pkg = Package::open(&assets.read(&native(&artifact).unwrap().asset).unwrap()).unwrap();
    let part = &sheet::parts(&pkg).unwrap()[0];
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    for (addr, value) in [("F2", "70"), ("G20", "40")] {
        let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(addr)).unwrap();
        assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some(value));
    }
}

#[test]
fn row_insert_moves_individual_references_but_keeps_the_common_sheet_span_address() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    for index in 1..4 {
        tabs::insert(&mut pkg, index, &format!("Sheet{}", index + 1)).unwrap();
    }
    let parts = sheet::parts(&pkg).unwrap();
    for (part, n) in parts.iter().zip([2, 5, 6, 7]) {
        let bytes = sheet::set_cell(&pkg, part, "C1", 1, 3, &n.to_string()).unwrap();
        pkg.set_part(part, bytes).unwrap();
    }
    names::add(&mut pkg, "TotalRange", None, "Sheet1:Sheet4!$C$1", false, None).unwrap();
    let formula = "=SUM(Sheet1:Sheet4!C1)";
    for (addr, col, expr) in [("B2", 2, formula), ("D2", 4, "=COUNT(Sheet1:Sheet4!C1)"), ("E2", 5, "=SUM(TotalRange)")] {
        let bytes = sheet::set_cell(&pkg, &parts[0], addr, 2, col, expr).unwrap();
        pkg.set_part(&parts[0], bytes).unwrap();
    }
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 0, 1, true).unwrap();
    let a = open_fixture(&pkg.encode().unwrap(), &TestAssets::default());
    let cells = &sheets(&a).unwrap()[0].cells;
    assert_eq!(cells["B3"].input, formula);
    assert_eq!(cells["B3"].numeric_value, Some(18.0));
    assert_eq!(cells["D3"].numeric_value, Some(3.0));
    assert_eq!(cells["E3"].numeric_value, Some(18.0));
    assert_eq!(cells["E3"].input, "=SUM(TotalRange)");
    assert_eq!(cells["C2"].numeric_value, Some(2.0));
}

#[test]
fn embedded_lookup_uses_the_link_relationship_and_recalculates_after_a_key_edit() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = "xl/workbook.xml";
    let book = std::str::from_utf8(pkg.part(part).unwrap()).unwrap().replace("</sheets>",
        r#"</sheets><externalReferences><externalReference xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="link"/></externalReferences>"#);
    pkg.set_part(part, book.into_bytes()).unwrap();
    let rel = opc::rels_part_for(part);
    let rels = std::str::from_utf8(pkg.part(&rel).unwrap()).unwrap().replace("</Relationships>",
        r#"<Relationship Id="link" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="externalLinks/data.xml"/></Relationships>"#);
    pkg.set_part(&rel, rels.into_bytes()).unwrap();
    pkg.set_part("xl/externalLinks/data.xml", br#"<externalLink xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <externalBook><sheetNames><sheetName val="Data"/></sheetNames><sheetDataSet><sheetData sheetId="0">
        <row r="1"><cell r="A1" t="str"><v>C</v></cell><cell r="B1"><v>333</v></cell></row>
        <row r="2"><cell r="A2" t="str"><v>D</v></cell><cell r="B2"><v>444</v></cell></row>
        </sheetData></sheetDataSet></externalBook></externalLink>"#.to_vec()).unwrap();
    let sheet = &sheet::parts(&pkg).unwrap()[0];
    table_create::create(&mut pkg, sheet, ((1, 4), (2, 5)), true, Some("LocalData"), None).unwrap();
    let formula = "=VLOOKUP(B1,[1]Data!A1:B2,2)";
    for (addr, col, text) in [("B1", 2, "C"), ("A1", 1, formula)] {
        let bytes = sheet::set_cell(&pkg, sheet, addr, 1, col, text).unwrap();
        pkg.set_part(sheet, bytes).unwrap();
    }
    let assets = TestAssets::default();
    let a = open_fixture(&pkg.encode().unwrap(), &assets);
    assert_eq!(sheets(&a).unwrap()[0].cells["A1"].display, "333");
    let edited = edit_fixture(&a, &assets, "1!B1", "DLTWORD");
    let cell = &sheets(&edited).unwrap()[0].cells["A1"];
    assert_eq!(cell.input, formula);
    assert_eq!(cell.display, "444");
    assert!(sheet::lookup_table(&pkg, "[1]Data!A1:B3").is_none());
    assert!(sheet::lookup_table(&pkg, "[2]Data!A1:B2").is_none());
}

#[test]
fn edate_zero_and_text_format_sections_follow_excel() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = "xl/worksheets/sheet1.xml";
    pkg.set_part(part, br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">
        <c r="A1"><f>EDATE(0,0)</f></c><c r="B1"><f>EDATE(0,1)</f></c><c r="C1"><f>EDATE(0,2)</f></c>
        <c r="D1"><f>TEXT("jello",";;;-@-@-")</f></c><c r="E1"><f>TEXT(TRUE(),";;;""hi""")</f></c>
        <c r="F1"><f>EDATE(1,2147483647)</f></c>
        </row></sheetData></worksheet>"#.to_vec()).unwrap();
    let model = read_model(&pkg.encode().unwrap()).unwrap();
    for (col, value) in ["0", "31", "60", "-jello-jello-", "hi", "#NUM!"].iter().enumerate() {
        assert_eq!(model.get_formatted_cell_value(0, 1, col as i32 + 1).unwrap(), *value);
    }
}

fn saved_sum_after_deleting(deleted: &[&str]) -> String {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::rename(&mut pkg, "1", "S1").unwrap();
    for (at, name) in [(1, "S2"), (2, "S3"), (3, "Calc")] {
        tabs::insert(&mut pkg, at, name).unwrap();
    }
    let calc = sheet::parts(&pkg).unwrap().pop().unwrap();
    let cell = sheet::set_cell(&pkg, &calc, "A1", 1, 1, "=SUM('S1:S3'!A1)").unwrap();
    pkg.set_part(&calc, cell).unwrap();

    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    for &name in deleted {
        let index = sheets(&artifact).unwrap().iter().position(|sheet| sheet.name == name).unwrap();
        let deletion = Operation::RemovePage { page_id: (index + 1).to_string() };
        artifact = WorkbookEngine.prepare_change(&artifact, &[deletion], &ctx).unwrap().artifact;
    }
    let saved = Package::open(&WorkbookEngine.encode_native(&artifact, &ctx).unwrap().bytes).unwrap();
    let doc = sheet::document(saved.part(&calc).unwrap()).unwrap();
    doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text().unwrap().to_owned()
}

#[test]
fn sheet_span_delete_middle_preserves_formula_text() {
    assert_eq!(saved_sum_after_deleting(&["S2"]), "SUM('S1:S3'!A1)");
}

#[test]
fn sheet_span_delete_first_advances_quoted_endpoint() {
    assert_eq!(saved_sum_after_deleting(&["S1"]), "SUM('S2:S3'!A1)");
}

#[test]
fn sheet_span_delete_last_retracts_quoted_endpoint() {
    assert_eq!(saved_sum_after_deleting(&["S3"]), "SUM('S1:S2'!A1)");
}

#[test]
fn sheet_span_delete_two_collapses_to_one_quoted_sheet() {
    for order in [["S1", "S2"], ["S2", "S1"]] {
        assert_eq!(saved_sum_after_deleting(&order), "SUM('S3'!A1)");
    }
}

#[test]
fn sheet_span_delete_all_saves_ref_error_without_cell_address() {
    for order in [["S1", "S2", "S3"], ["S2", "S1", "S3"]] {
        assert_eq!(saved_sum_after_deleting(&order), "SUM(#REF!)");
    }
}

#[test]
fn chart_sheet_opens_read_only_and_survives_an_edit() {
    let bytes = include_bytes!("../testdata/08_charts_chartsheet.xlsx");
    let assets = TestAssets::default();
    let original = open_fixture(bytes, &assets);
    let index = sheets(&original).unwrap().iter().position(|s| s.sheet_kind.as_deref() == Some("chartsheet")).unwrap();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    assert!(WorkbookEngine.prepare_change(&original, &[Operation::SetText { node_id: format!("{}!A1", index + 1), text: "x".into() }], &ctx).is_err());
    let worksheet = sheets(&original).unwrap().iter().position(|s| s.sheet_kind.is_none()).unwrap();
    let edited = edit_fixture(&original, &assets, &format!("{}!A1", worksheet + 1), "edited");
    let before = Package::open(bytes).unwrap();
    let after = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
    let parts = sheet::parts(&before).unwrap();
    assert_eq!(parts, sheet::parts(&after).unwrap());
    for name in before.names().iter().filter(|n| n.starts_with("xl/chartsheets/") || n.starts_with("xl/charts/")) {
        assert_eq!(before.part(name).unwrap(), after.part(name).unwrap(), "{name}");
    }
    let rel_path = opc::rels_part_for("xl/workbook.xml");
    let relationship = |bytes: &[u8]| -> Vec<u8> {
        let doc = sheet::document(bytes).unwrap();
        let rel = doc.descendants().find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/chartsheet"))).unwrap();
        bytes[rel.range()].to_vec()
    };
    assert_eq!(relationship(before.part(&rel_path).unwrap()), relationship(after.part(&rel_path).unwrap()));
    open_fixture(&assets.read(&native(&edited).unwrap().asset).unwrap(), &assets);
}

#[test]
fn dialog_and_macro_sheets_are_read_only_and_preserved() {
    for (rel_type, kind) in [("dialogsheet", "dialogsheet"), ("xlMacrosheet", "macrosheet")] {
        let mut pkg = Package::open(include_bytes!("../testdata/08_charts_chartsheet.xlsx")).unwrap();
        let rel_path = opc::rels_part_for("xl/workbook.xml");
        let bytes = pkg.part(&rel_path).unwrap();
        let doc = sheet::document(bytes).unwrap();
        let rel = doc.descendants().find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/chartsheet"))).unwrap();
        let edit = designllm_package::xml::set_attribute(bytes, &rel.range(), "Type", &format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{rel_type}")).unwrap();
        pkg.set_part(&rel_path, designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
        let bytes = pkg.encode().unwrap();
        let assets = TestAssets::default();
        let original = open_fixture(&bytes, &assets);
        let index = sheets(&original).unwrap().iter().position(|s| s.sheet_kind.as_deref() == Some(kind)).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        assert!(WorkbookEngine.prepare_change(&original, &[Operation::SetText { node_id: format!("{}!A1", index + 1), text: "x".into() }], &ctx).is_err());
        let edited = edit_fixture(&original, &assets, "2!A1", "edited");
        let after = Package::open(&assets.read(&native(&edited).unwrap().asset).unwrap()).unwrap();
        let part = &sheet::parts(&pkg).unwrap()[index];
        assert_eq!(pkg.part(part).unwrap(), after.part(part).unwrap());
    }
}

#[test]
fn blank_workbook_uses_excel_normal_font_and_dimensions() {
    let bytes = blank().unwrap();
    let pkg = Package::open(&bytes).unwrap();
    assert_eq!(sheet::normal_font(&pkg), Some(("Calibri".into(), 11.0)));
    let sheets = view(&read_model(&bytes).unwrap(), &pkg).unwrap();
    assert!((sheets[0].default_column_width.unwrap() - (8.43 + 5.0 / 7.0 - sheet::normal_width_padding(&pkg))).abs() < 1e-9);
    assert_eq!(sheets[0].default_row_height, Some(15.0));
    let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    assert!(styles.descendants().any(|n| n.tag_name().name() == "cellStyle" && n.attribute("name") == Some("Normal")));
    let font = styles.descendants().find(|n| n.tag_name().name() == "font").unwrap();
    assert_eq!(sheet::child(font, "scheme").and_then(|n| n.attribute("val")), Some("none"));
    let mut pkg = pkg;
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let cell = sheet::set_cell(&pkg, &part, "A1", 1, 1, "42").unwrap();
    pkg.set_part(&part, cell).unwrap();
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    assert_eq!(sheets[0].cells["A1"].font_family, "Calibri");
    assert_eq!(sheets[0].cells["A1"].font_size, 11.0);
}

#[test]
fn worksheet_view_reads_default_dimensions_and_hidden_rows_and_columns() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetFormatPr baseColWidth="9" defaultRowHeight="18"/><cols><col min="2" max="3" hidden="1"/></cols><sheetData><row r="4" hidden="1" ht="27" customHeight="1"><c r="A4"><v>1</v></c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    let sheet = &view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap()[0];
    assert_eq!(sheet.default_column_width, Some(9.0));
    assert_eq!(sheet.default_row_height, Some(18.0));
    assert!(sheet.column_widths[0].hidden);
    assert!(sheet.hidden_rows.contains(&4));
    assert_eq!(sheet.row_heights["4"], 27.0);
}

/// A formula typed with a function added after Excel 2007 is stored with Excel's `_xlfn.` prefix (Excel shows #NAME?
/// without it), and the engine still reads and computes it.
#[test]
fn written_future_functions_carry_the_xlfn_prefix() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (address, row, column, value) in [("A1", 1, 1, "1"), ("A2", 2, 1, "2"), ("B1", 1, 2, "10"), ("B2", 2, 2, "20"), ("C1", 1, 3, "=XLOOKUP(2,A1:A2,B1:B2)+SUM(A1)")] {
        let updated = sheet::set_cell(&pkg, &part, address, row, column, value).unwrap();
        pkg.set_part(&part, updated).unwrap();
    }
    let text = String::from_utf8(pkg.part(&part).unwrap().to_vec()).unwrap();
    assert!(text.contains(">_xlfn.XLOOKUP(2,A1:A2,B1:B2)+SUM(A1)</f>"), "{text}");
    let mut model = read_model(&pkg.encode().unwrap()).unwrap();
    model.evaluate();
    assert_eq!(model.get_cell_formula(0, 1, 3).unwrap().as_deref(), Some("=XLOOKUP(2,A1:A2,B1:B2)+SUM(A1)"));
    assert_eq!(model.get_formatted_cell_value(0, 1, 3).unwrap(), "21");
}

#[test]
fn worksheet_view_classifies_values_and_normal_font() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (address, row, column, value) in [("A1", 1, 1, "42"), ("B1", 1, 2, "hello"), ("C1", 1, 3, "TRUE"), ("D1", 1, 4, "45292")] {
        let updated = sheet::set_cell(&pkg, &part, address, row, column, value).unwrap();
        pkg.set_part(&part, updated).unwrap();
    }
    style::format(&mut pkg, &part, style::target("1!D1").unwrap().1, Some("yyyy-mm-dd"), None).unwrap();
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    let sheet = &sheets[0];
    assert!(sheet.normal_font_family.is_some() && sheet.normal_font_size.is_some());
    for (address, kind) in [("A1", "number"), ("B1", "text"), ("C1", "boolean"), ("D1", "date")] {
        assert_eq!(sheet.cells[address].value_kind.as_deref(), Some(kind), "{address}");
    }
}

#[test]
fn old_worksheet_json_keeps_its_shape_without_new_dimensions() {
    let old = json!({"name":"Sheet1", "visible":true, "rows":0, "columns":0, "cells":{}, "merges":[], "column_widths":[{"min":1,"max":1,"width":8.0}], "row_heights":{}, "frozen_panes":null});
    let sheet: Worksheet = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(sheet).unwrap(), old);
}

#[test]
fn cell_format_reuses_formats_and_preserves_other_styles() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let (_, a) = style::target("1!A1:B2").unwrap();
    style::apply(&mut pkg, &part, a, &StylePatch { bold: Some(true), align: Some("center".into()), ..Default::default() }).unwrap();
    style::format(&mut pkg, &part, a, Some("0.00"), Some(true)).unwrap();
    style::format(&mut pkg, &part, style::target("1!C1").unwrap().1, Some("0.00"), None).unwrap();
    style::format(&mut pkg, &part, a, Some("0.0000 xyz"), None).unwrap();
    style::format(&mut pkg, &part, style::target("1!C1").unwrap().1, Some("0.0000 xyz"), Some(false)).unwrap();
    let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    let formats: Vec<_> = styles.descendants().filter(|n| n.tag_name().name() == "numFmt" && n.attribute("formatCode") == Some("0.0000 xyz")).collect();
    assert_eq!(formats.len(), 1);
    assert!(formats[0].attribute("numFmtId").unwrap().parse::<u32>().unwrap() >= 164);
    assert!(styles.descendants().any(|n| n.tag_name().name() == "xf" && n.attribute("numFmtId") == Some("2")));
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    let cell = &sheets[0].cells["A1"];
    assert!(cell.bold && cell.wrap);
    assert_eq!(cell.align, "center");
    assert_eq!(cell.number_format, "0.0000 xyz");
    assert!(!sheets[0].cells["C1"].wrap);
    assert!(style::format(&mut pkg, &part, a, None, None).is_err());
}

#[test]
fn cell_format_operation_runs_through_engine() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let op: Operation = serde_json::from_value(json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"cell_format", "range":"B2:C3", "number_format":"0.00", "wrap_text":true}})).unwrap();
    assert_eq!(op.intent(), Intent::Design);
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap();
    assert_eq!(result.changed_ids, ["1!B2:C3"]);
    let cells = &sheets(&result.artifact).unwrap()[0].cells;
    assert!(cells["B2"].wrap);
    assert_eq!(cells["C3"].number_format, "0.00");
    assert_eq!(WorkbookEngine.inspect(&result.artifact, &["1!B2".into()]).unwrap()[0]["cell"]["wrap"], true);
}

#[test]
fn number_format_round_trips_through_xlsx() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let cell = sheet::set_cell(&pkg, &part, "A1", 1, 1, "1234.5").unwrap();
    pkg.set_part(&part, cell).unwrap();
    let code = "₩#,##0.00";
    style::format(&mut pkg, &part, style::target("1!A1").unwrap().1, Some(code), None).unwrap();
    let saved = pkg.encode().unwrap();
    let reopened = Package::open(&saved).unwrap();
    let sheets = view(&read_model(&saved).unwrap(), &reopened).unwrap();
    // Excel saves a literal ₩ quoted; an unquoted ₩ would read back as !₩.
    assert_eq!(sheets[0].cells["A1"].number_format, "\"₩\"#,##0.00");
    assert!(sheets[0].cells["A1"].display.contains("1,234.50"));
    assert!(sheets[0].cells["A1"].display.contains('₩'));
    let fraction = sheet::set_cell(&pkg, &part, "B1", 1, 2, "1.25").unwrap();
    pkg.set_part(&part, fraction).unwrap();
    style::format(&mut pkg, &part, style::target("1!B1").unwrap().1, Some("# ?/?"), None).unwrap();
    let saved = pkg.encode().unwrap();
    let reopened = Package::open(&saved).unwrap();
    let sheets = view(&read_model(&saved).unwrap(), &reopened).unwrap();
    assert_eq!(sheets[0].cells["B1"].display, "1 1/4");
}

#[test]
fn remove_sheet_deletes_only_unshared_relationship_subgraphs() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Gone").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let rel = |id: &str, target: &str| opc::Relationship { id: id.into(), rel_type: format!("{}/drawing", opc::NS_OFFICE_RELATIONSHIPS), target: target.into(), external: false };
    let extra = ["tables/table1.xml", "comments2.xml", "drawings/vmlDrawing1.vml", "printerSettings/printerSettings1.bin", "threadedComments/threadedComment1.xml", "pivotCache/pivotCacheDefinition1.xml"];
    let mut removed_rels = vec![rel("a", "../drawings/drawing1.xml"), rel("b", "../comments1.xml")];
    removed_rels.extend(extra.iter().enumerate().map(|(i, p)| rel(&format!("extra{i}"), &format!("../{p}"))));
    pkg.set_part(&opc::rels_part_for(&parts[1]), opc::rels_to_xml(&removed_rels)).unwrap();
    pkg.set_part(&opc::rels_part_for(&parts[0]), opc::rels_to_xml(&[rel("shared", "../comments1.xml"), rel("cache", "../pivotCache/pivotCacheDefinition1.xml")])).unwrap();
    pkg.set_part("xl/drawings/drawing1.xml", b"<drawing/>".to_vec()).unwrap();
    pkg.set_part(&opc::rels_part_for("xl/drawings/drawing1.xml"), opc::rels_to_xml(&[rel("chart", "../charts/chart1.xml")])).unwrap();
    pkg.set_part("xl/charts/chart1.xml", b"<chart/>".to_vec()).unwrap();
    pkg.set_part(&opc::rels_part_for("xl/charts/chart1.xml"), opc::rels_to_xml(&[rel("style", "style1.xml"), rel("colors", "colors1.xml")])).unwrap();
    for path in ["xl/charts/style1.xml", "xl/charts/colors1.xml", "xl/comments1.xml"] { pkg.set_part(path, b"<test/>".to_vec()).unwrap(); }
    for path in extra { pkg.set_part(&format!("xl/{path}"), b"<test/>".to_vec()).unwrap(); }
    let types = "[Content_Types].xml";
    let bytes = pkg.part(types).unwrap();
    let root = sheet::document(bytes).unwrap().root_element().range();
    let fragments = ["xl/drawings/drawing1.xml", "xl/charts/chart1.xml", "xl/charts/style1.xml", "xl/charts/colors1.xml", "xl/comments1.xml"].iter().map(|p| format!("<Override xmlns=\"{}\" PartName=\"/{p}\" ContentType=\"test/xml\"/>", opc::NS_CONTENT_TYPES)).collect::<String>();
    let edit = designllm_package::xml::insert_child(bytes, &root, None, &fragments).unwrap();
    pkg.set_part(types, designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
    tabs::remove(&mut pkg, "2").unwrap();
    let overrides = opc::ContentTypes::parse(pkg.part(types).unwrap()).unwrap().overrides;
    for path in ["xl/drawings/drawing1.xml", "xl/charts/chart1.xml", "xl/charts/style1.xml", "xl/charts/colors1.xml"] {
        assert!(!pkg.has_part(path));
        assert!(!pkg.has_part(&opc::rels_part_for(path)));
        assert!(!overrides.contains_key(path));
    }
    assert!(pkg.has_part("xl/comments1.xml"));
    assert!(overrides.contains_key("xl/comments1.xml"));
    for path in &extra[..5] { assert!(!pkg.has_part(&format!("xl/{path}"))); }
    assert!(pkg.has_part("xl/pivotCache/pivotCacheDefinition1.xml"));
}

#[test]
fn workbook_inspection_includes_styles_dimensions_merges_and_freeze() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let updated = sheet::set_cell(&pkg, &part, "A1", 1, 1, "42").unwrap();
    pkg.set_part(&part, updated).unwrap();
    let range = style::target("1!A1").unwrap().1;
    style::apply(&mut pkg, &part, range, &StylePatch { font_family: Some("Arial".into()), font_size: Some(15 * EMU_PER_PT), underline: Some(true), strikethrough: Some(true), align: Some("right".into()), vertical_align: Some(VerticalAlign::Top), stroke: Some("#112233".into()), stroke_width: Some(EMU_PER_PT), ..Default::default() }).unwrap();
    style::format(&mut pkg, &part, range, Some("0.00%"), Some(true)).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column: 0, width: 18.5 }).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 0, height: 24.0 }).unwrap();
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 }).unwrap();
    let bytes = pkg.part(&part).unwrap();
    let doc = sheet::document(bytes).unwrap();
    let views = sheet::child(doc.root_element(), "sheetViews").unwrap();
    let sheet_view = views.children().find(|n| n.is_element()).unwrap();
    let pane = format!("<pane xmlns=\"{}\" xSplit=\"1\" ySplit=\"2\" topLeftCell=\"B3\" activePane=\"bottomRight\" state=\"frozen\"/>", "http://schemas.openxmlformats.org/spreadsheetml/2006/main");
    let edit = designllm_package::xml::insert_child(bytes, &sheet_view.range(), None, &pane).unwrap();
    pkg.set_part(&part, designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
    let result = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    let sheet = &result[0];
    let cell = &sheet.cells["A1"];
    assert_eq!((&cell.number_format[..], &cell.font_family[..], cell.font_size), ("0.00%", "Arial", 15.0));
    assert!(cell.underline && cell.strikethrough && cell.wrap);
    assert_eq!((&cell.align[..], &cell.vertical_align[..]), ("right", "top"));
    assert!(cell.border.to_string().contains("thin"));
    assert_eq!(sheet.merges, ["A1:B1"]);
    assert_eq!(sheet.column_widths[0].width, 18.5);
    assert_eq!(sheet.row_heights["1"], 24.0);
    assert_eq!(sheet.frozen_panes.as_ref().unwrap().top_left_cell.as_deref(), Some("B3"));
}

#[test]
fn engine_set_style_on_empty_cells_preserves_content_digest() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    assert_eq!(WorkbookEngine.inspect(&artifact, &["1!B2:C3".into()]).unwrap()[0]["range"], "B2:C3");
    let op = Operation::SetStyle { node_ids: vec!["1!B2:C3".into()], patch: StylePatch { bold: Some(true), ..Default::default() } };
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap();
    assert_eq!(WorkbookEngine.content_digest(&artifact).unwrap().content, WorkbookEngine.content_digest(&result.artifact).unwrap().content);
    assert_eq!(result.changed_ids, ["1!B2:C3"]);
    let bytes = WorkbookEngine.encode_native(&result.artifact, &ctx).unwrap().bytes;
    let pkg = Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let doc = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    assert_eq!(doc.descendants().filter(|n| n.has_tag_name(("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "c"))).count(), 4);
}

#[test]
fn cell_styles_clone_records_and_create_range_cells() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let updated = sheet::set_cell(&pkg, &part, "A1", 1, 1, "42").unwrap();
    pkg.set_part(&part, updated).unwrap();
    let original = pkg.part("xl/styles.xml").unwrap().to_vec();
    let patch = StylePatch {
        bold: Some(true), italic: Some(true), underline: Some(true), strikethrough: Some(true),
        font_family: Some("Test & Font".into()), font_size: Some(15 * EMU_PER_PT),
        color: Some("#123456".into()), fill: Some("#ABCDEF".into()), align: Some("center".into()),
        vertical_align: Some(VerticalAlign::Middle), stroke: Some("#224466".into()),
        stroke_width: Some(2 * EMU_PER_PT), ..Default::default()
    };
    let (_, range) = style::target("1!A1:B2").unwrap();
    style::apply(&mut pkg, &part, range, &patch).unwrap();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let styles = roxmltree::Document::parse(std::str::from_utf8(pkg.part("xl/styles.xml").unwrap()).unwrap()).unwrap();
    let before = roxmltree::Document::parse(std::str::from_utf8(&original).unwrap()).unwrap();
    for group in ["fonts", "fills", "borders", "cellXfs"] {
        let a = before.root_element().children().find(|n| n.has_tag_name((ns, group))).unwrap();
        let b = styles.root_element().children().find(|n| n.has_tag_name((ns, group))).unwrap();
        let old: Vec<_> = a.children().filter(|n| n.is_element()).map(|n| &original[n.range()]).collect();
        let current: Vec<_> = b.children().filter(|n| n.is_element()).collect();
        assert_eq!(b.attribute("count").unwrap().parse::<usize>().unwrap(), current.len());
        assert_eq!(current.len(), old.len() + 1, "{group}");
        for (item, prior) in current.iter().zip(old) { assert_eq!(&pkg.part("xl/styles.xml").unwrap()[item.range()], prior); }
    }
    let font = styles.descendants().rfind(|n| n.has_tag_name((ns, "font"))).unwrap();
    for tag in ["b", "i", "u", "strike"] { assert!(font.children().any(|n| n.has_tag_name((ns, tag)))); }
    assert_eq!(font.children().find(|n| n.has_tag_name((ns, "sz"))).unwrap().attribute("val"), Some("15"));
    assert_eq!(font.children().find(|n| n.has_tag_name((ns, "name"))).unwrap().attribute("val"), Some("Test & Font"));
    assert_eq!(font.children().find(|n| n.has_tag_name((ns, "color"))).unwrap().attribute("rgb"), Some("FF123456"));
    let xf = styles.descendants().find(|n| n.has_tag_name((ns, "cellXfs"))).unwrap().children().rfind(|n| n.is_element()).unwrap();
    let alignment = xf.children().find(|n| n.has_tag_name((ns, "alignment"))).unwrap();
    assert_eq!((alignment.attribute("horizontal"), alignment.attribute("vertical")), (Some("center"), Some("center")));
    let border = styles.descendants().rfind(|n| n.has_tag_name((ns, "border"))).unwrap();
    for tag in ["left", "right", "top", "bottom"] { assert_eq!(border.children().find(|n| n.has_tag_name((ns, tag))).unwrap().attribute("style"), Some("medium")); }
    let sheet = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    let cells: Vec<_> = sheet.descendants().filter(|n| n.has_tag_name((ns, "c"))).collect();
    assert_eq!(cells.len(), 4);
    assert!(cells.iter().all(|c| c.attribute("s") == cells[0].attribute("s")));
    assert_eq!(cells[0].descendants().find(|n| n.has_tag_name((ns, "v"))).unwrap().text(), Some("42"));
    read_model(&pkg.encode().unwrap()).unwrap();
    let snapshot = pkg.part("xl/styles.xml").unwrap().to_vec();
    style::apply(&mut pkg, &part, range, &patch).unwrap();
    assert_eq!(pkg.part("xl/styles.xml").unwrap(), snapshot);
}

#[test]
fn style_clear_and_partial_border_edits_preserve_other_properties() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let (_, range) = style::target("1!C3").unwrap();
    style::apply(&mut pkg, &part, range, &StylePatch { bold: Some(true), stroke: Some("#112233".into()), stroke_width: Some(2 * EMU_PER_PT), ..Default::default() }).unwrap();
    style::apply(&mut pkg, &part, range, &StylePatch { clear: [StyleField::Bold].into(), stroke_width: Some(EMU_PER_PT), ..Default::default() }).unwrap();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let styles = roxmltree::Document::parse(std::str::from_utf8(pkg.part("xl/styles.xml").unwrap()).unwrap()).unwrap();
    let border = styles.descendants().rfind(|n| n.has_tag_name((ns, "border"))).unwrap();
    let left = border.children().find(|n| n.has_tag_name((ns, "left"))).unwrap();
    assert_eq!(left.attribute("style"), Some("thin"));
    assert_eq!(left.children().find(|n| n.has_tag_name((ns, "color"))).unwrap().attribute("rgb"), Some("FF112233"));
    let sheet = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    let cell = sheet.descendants().find(|n| n.has_tag_name((ns, "c")) && n.attribute("r") == Some("C3")).unwrap();
    let xf_index: usize = cell.attribute("s").unwrap().parse().unwrap();
    let xfs = styles.descendants().find(|n| n.has_tag_name((ns, "cellXfs"))).unwrap();
    let xf = xfs.children().filter(|n| n.is_element()).nth(xf_index).unwrap();
    let font_index: usize = xf.attribute("fontId").unwrap().parse().unwrap();
    let fonts = styles.descendants().find(|n| n.has_tag_name((ns, "fonts"))).unwrap();
    let font = fonts.children().filter(|n| n.is_element()).nth(font_index).unwrap();
    assert!(!font.children().any(|n| n.has_tag_name((ns, "b"))));
    assert!(style::target("1!B2:A1").is_err());
    assert!(style::target("1!A1:XFD1048576").is_err());
}

#[test]
fn range_keeps_each_cells_existing_style_and_style_collection_order() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let (_, first) = style::target("1!A1").unwrap();
    style::apply(&mut pkg, &part, first, &StylePatch { italic: Some(true), ..Default::default() }).unwrap();
    let (_, both) = style::target("1!A1:B1").unwrap();
    style::apply(&mut pkg, &part, both, &StylePatch { bold: Some(true), ..Default::default() }).unwrap();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let styles = roxmltree::Document::parse(std::str::from_utf8(pkg.part("xl/styles.xml").unwrap()).unwrap()).unwrap();
    let order = ["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles", "colors", "extLst"];
    let positions: Vec<_> = styles.root_element().children().filter(|n| n.is_element()).filter_map(|n| order.iter().position(|v| *v == n.tag_name().name())).collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    let xfs = styles.descendants().find(|n| n.has_tag_name((ns, "cellXfs"))).unwrap();
    let fonts = styles.descendants().find(|n| n.has_tag_name((ns, "fonts"))).unwrap();
    let sheet = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    for (addr, italic) in [("A1", true), ("B1", false)] {
        let cell = sheet.descendants().find(|n| n.has_tag_name((ns, "c")) && n.attribute("r") == Some(addr)).unwrap();
        let xf = xfs.children().filter(|n| n.is_element()).nth(cell.attribute("s").unwrap().parse().unwrap()).unwrap();
        let font = fonts.children().filter(|n| n.is_element()).nth(xf.attribute("fontId").unwrap().parse().unwrap()).unwrap();
        assert!(font.children().any(|n| n.has_tag_name((ns, "b"))));
        assert_eq!(font.children().any(|n| n.has_tag_name((ns, "i"))), italic);
    }
}

#[test]
fn missing_style_collections_are_inserted_in_schema_order() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part("xl/styles.xml", format!("<styleSheet xmlns=\"{ns}\"><numFmts count=\"0\"/><cellStyles count=\"0\"/><dxfs count=\"0\"/><tableStyles count=\"0\"/><colors/><extLst/></styleSheet>").into_bytes()).unwrap();
    let (_, range) = style::target("1!B2").unwrap();
    style::apply(&mut pkg, &part, range, &StylePatch { italic: Some(true), ..Default::default() }).unwrap();
    let styles = roxmltree::Document::parse(std::str::from_utf8(pkg.part("xl/styles.xml").unwrap()).unwrap()).unwrap();
    let names: Vec<_> = styles.root_element().children().filter(|n| n.is_element()).map(|n| n.tag_name().name()).collect();
    assert_eq!(names, ["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles", "colors", "extLst"]);
}

#[test]
fn workbook_without_styles_gets_a_styles_part_and_relationship() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.remove_part("xl/styles.xml").unwrap();
    let rels_part = opc::rels_part_for("xl/workbook.xml");
    let mut rels = opc::parse_rels(pkg.part(&rels_part).unwrap()).unwrap();
    rels.retain(|r| !r.rel_type.ends_with("/styles"));
    pkg.set_part(&rels_part, opc::rels_to_xml(&rels)).unwrap();
    let (_, range) = style::target("1!A1").unwrap();
    style::apply(&mut pkg, &part, range, &StylePatch { bold: Some(true), ..Default::default() }).unwrap();
    assert!(pkg.has_part("xl/styles.xml"));
    assert!(opc::parse_rels(pkg.part(&rels_part).unwrap()).unwrap().iter().any(|r| r.rel_type.ends_with("/styles") && r.target == "styles.xml"));
    read_model(&pkg.encode().unwrap()).unwrap();
}

#[test]
fn dimensions_preserve_column_ranges_and_follow_worksheet_order() {
    for edit in [
        json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"column_width", "column":0, "width":18.5}}),
        json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"row_height", "row":2, "height":24.0}}),
    ] {
        let op: Operation = serde_json::from_value(edit).unwrap();
        assert_eq!(op.intent(), Intent::Design);
    }
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column: 0, width: 18.5 }).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 2, height: 24.0 }).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 0, height: 15.0 }).unwrap();
    let text = std::str::from_utf8(pkg.part(&part).unwrap()).unwrap();
    let doc = roxmltree::Document::parse(text).unwrap();
    let root = doc.root_element();
    let names: Vec<_> = root.children().filter(|n| n.is_element()).map(|n| n.tag_name().name()).collect();
    assert!(names.iter().position(|n| *n == "cols") < names.iter().position(|n| *n == "sheetData"));
    let col = root.descendants().find(|n| n.has_tag_name(("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "col"))).unwrap();
    assert_eq!((col.attribute("min"), col.attribute("max"), col.attribute("width"), col.attribute("customWidth")), (Some("1"), Some("1"), Some("19.1328125"), Some("1")));
    let rows: Vec<_> = root.descendants().filter(|n| n.has_tag_name(("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "row"))).collect();
    assert_eq!(rows.iter().map(|n| n.attribute("r").unwrap()).collect::<Vec<_>>(), ["1", "3"]);
    assert_eq!((rows[1].attribute("ht"), rows[1].attribute("customHeight")), (Some("24"), Some("1")));
    assert!(sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column: 16_384, width: 1.0 }).is_err());
    assert!(sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 0, height: 410.0 }).is_err());
    read_model(&pkg.encode().unwrap()).unwrap();
}

#[test]
fn resizing_a_column_splits_existing_ranges_without_losing_other_settings() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetViews/><sheetFormatPr defaultRowHeight="15"/><cols><col min="1" max="5" width="11" customWidth="1" hidden="1"/></cols><sheetData><row r="3"><c r="A3"><v>4</v></c></row></sheetData><pageMargins/></worksheet>"#).into_bytes()).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column: 2, width: 20.0 }).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 2, height: 23.5 }).unwrap();
    let doc = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    let root_names: Vec<_> = doc.root_element().children().filter(|n| n.is_element()).map(|n| n.tag_name().name()).collect();
    assert_eq!(root_names, ["sheetViews", "sheetFormatPr", "cols", "sheetData", "pageMargins"]);
    let cols: Vec<_> = doc.descendants().filter(|n| n.has_tag_name((ns, "col"))).collect();
    assert_eq!(cols.iter().map(|n| (n.attribute("min").unwrap(), n.attribute("max").unwrap(), n.attribute("width").unwrap(), n.attribute("hidden").unwrap())).collect::<Vec<_>>(), [("1", "2", "11", "1"), ("3", "3", "20.6328125", "1"), ("4", "5", "11", "1")]);
    let row = doc.descendants().find(|n| n.has_tag_name((ns, "row"))).unwrap();
    assert_eq!((row.attribute("ht"), row.attribute("customHeight")), (Some("23.5"), Some("1")));
    assert_eq!(row.descendants().find(|n| n.has_tag_name((ns, "v"))).unwrap().text(), Some("4"));
}

#[test]
fn explicit_font_family_removes_theme_scheme_from_cloned_font() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let styles = String::from_utf8(pkg.part("xl/styles.xml").unwrap().to_vec()).unwrap();
    let styles = styles.replacen("</font>", "<scheme val=\"minor\"/></font>", 1);
    pkg.set_part("xl/styles.xml", styles.into_bytes()).unwrap();
    style::apply(&mut pkg, &part, style::target("1!A1").unwrap().1, &StylePatch { font_family: Some("Arial".into()), ..Default::default() }).unwrap();
    let d = roxmltree::Document::parse(std::str::from_utf8(pkg.part("xl/styles.xml").unwrap()).unwrap()).unwrap();
    let fonts: Vec<_> = d.descendants().filter(|n| n.tag_name().name() == "font" && n.is_element()).collect();
    assert!(fonts[0].children().any(|n| n.tag_name().name() == "scheme"));
    let font = fonts.last().unwrap();
    assert!(font.children().any(|n| n.tag_name().name() == "name" && n.attribute("val") == Some("Arial")));
    assert!(!font.children().any(|n| n.tag_name().name() == "scheme"));
}

#[test]
fn column_width_uses_normal_style_font_metrics() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (column, width, expected) in [(0, 18.5, 19.1328125), (1, 9.0, 9.6328125), (2, 8.43, 9.0625)] {
        sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column, width }).unwrap();
        let d = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
        let value: f64 = d.descendants().filter(|n| n.tag_name().name() == "col").nth(column as usize).unwrap().attribute("width").unwrap().parse().unwrap();
        assert_eq!(value, expected);
    }
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part("xl/styles.xml", format!(r#"<styleSheet xmlns="{ns}"><fonts><font><name val="Calibri"/><sz val="11"/></font><font><name val="Arial"/><sz val="11.0"/></font></fonts><cellStyleXfs><xf fontId="0"/><xf fontId="1"/></cellStyleXfs><cellStyles><cellStyle name="Normal" xfId="1" builtinId="0"/></cellStyles></styleSheet>"#).into_bytes()).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column: 3, width: 9.0 }).unwrap();
    let d = roxmltree::Document::parse(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap()).unwrap();
    assert_eq!(d.descendants().filter(|n| n.tag_name().name() == "col").nth(3).unwrap().attribute("width"), Some("9.59765625"));
}

#[test]
fn korean_excel_column_width_round_trip() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let original_styles = pkg.part("xl/styles.xml").unwrap().to_vec();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    // Measured in Excel: Malgun Gothic 11 pads 149/256 and Calibri 11 pads 162/256. Other sizes and fonts use the estimate.
    for (name, size, padding) in [("맑은 고딕", 10, 30.0 / 46.0), ("맑은 고딕", 11, 149.0 / 256.0), ("Malgun Gothic", 11, 149.0 / 256.0), ("Aptos Narrow", 11, 30.0 / 50.0), ("Calibri", 11, 162.0 / 256.0)] {
        pkg.set_part("xl/styles.xml", format!(r#"<styleSheet xmlns="{ns}"><fonts><font><name val="{name}"/><sz val="{size}"/></font></fonts><cellStyleXfs><xf fontId="0"/></cellStyleXfs><cellStyles><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#).into_bytes()).unwrap();
        assert_eq!(sheet::normal_width_padding(&pkg), padding);
    }
    let doc = sheet::document(&original_styles).unwrap();
    let font = sheet::child(doc.root_element(), "fonts").unwrap().children().find(|n| n.is_element()).unwrap();
    // Korean Excel keeps <scheme val="minor"/> next to <name val="맑은 고딕"/>; the theme's latin face must not win.
    assert!(sheet::child(font, "scheme").is_some(), "the blank workbook's Normal font is a scheme font");
    let edits = vec![designllm_package::xml::set_attribute(&original_styles, &sheet::child(font, "name").unwrap().range(), "val", "맑은 고딕").unwrap(), designllm_package::xml::set_attribute(&original_styles, &sheet::child(font, "sz").unwrap().range(), "val", "11").unwrap()];
    pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&original_styles, edits).unwrap()).unwrap();
    for (column, width, expected) in [(0, 1.0, 1.58203125), (1, 18.5, 19.08203125), (2, 22.0, 22.58203125), (3, 50.0, 50.58203125)] {
        sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::ColumnWidth { column, width }).unwrap();
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let stored: f64 = doc.descendants().filter(|n| n.tag_name().name() == "col").nth(column as usize).unwrap().attribute("width").unwrap().parse().unwrap();
        assert_eq!(stored, expected);
    }
    let model = read_model(&pkg.encode().unwrap()).unwrap();
    let widths: Vec<_> = view(&model, &pkg).unwrap()[0].column_widths.iter().map(|c| c.width).collect();
    assert_eq!(widths, [1.0, 18.5, 22.0, 50.0]);
}

#[test]
fn freeze_panes_sets_and_clears_views() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (row, column, pane, top_left) in [(2, 1, "bottomRight", "B3"), (1, 0, "bottomLeft", "A2"), (0, 1, "topRight", "B1")] {
        sheet::freeze_panes(&mut pkg, &part, row, column, 0, 0, (row, column)).unwrap();
        let d = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let p = d.descendants().find(|n| n.tag_name().name() == "pane").unwrap();
        assert_eq!((p.attribute("state"), p.attribute("activePane"), p.attribute("topLeftCell")), (Some("frozen"), Some(pane), Some(top_left)));
        assert!(d.descendants().any(|n| n.tag_name().name() == "selection" && n.attribute("pane") == Some(pane)));
    }
    sheet::freeze_panes(&mut pkg, &part, 0, 0, 0, 0, (0, 0)).unwrap();
    assert!(!sheet::document(pkg.part(&part).unwrap()).unwrap().descendants().any(|n| n.tag_name().name() == "pane"));
    assert!(sheet::freeze_panes(&mut pkg, &part, 1_048_576, 0, 0, 0, (1_048_576, 0)).is_err());
    let op: Operation = serde_json::from_value(json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"freeze_panes", "row":2, "column":1}})).unwrap();
    assert_eq!(op.intent(), Intent::Design);
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap();
    assert_eq!(sheets(&result.artifact).unwrap()[0].frozen_panes.as_ref().unwrap().top_left_cell.as_deref(), Some("B3"));
}

#[test]
fn merge_and_split_preserve_anchor_and_reject_overlaps() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (addr, row, col, value) in [("A1", 1, 1, "anchor"), ("B2", 2, 2, "discard")] {
        let bytes = sheet::set_cell(&pkg, &part, addr, row, col, value).unwrap();
        pkg.set_part(&part, bytes).unwrap();
    }
    let merge = OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 2 };
    sheet::edit_merge(&mut pkg, &part, &merge).unwrap();
    let xml = std::str::from_utf8(pkg.part(&part).unwrap()).unwrap();
    assert!(xml.contains("ref=\"A1:B2\""));
    assert!(xml.contains("anchor"));
    assert!(!xml.contains("discard"));
    assert!(sheet::edit_merge(&mut pkg, &part, &merge).is_err());
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Merge { row: 2, column: 0, row_span: 1, column_span: 2 }).unwrap();
    assert!(std::str::from_utf8(pkg.part(&part).unwrap()).unwrap().contains("count=\"2\""));
    assert!(sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Split { row: 1, column: 1, into: None }).is_err());
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Split { row: 0, column: 0, into: None }).unwrap();
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Split { row: 2, column: 0, into: None }).unwrap();
    assert!(!std::str::from_utf8(pkg.part(&part).unwrap()).unwrap().contains("mergeCells"));
    read_model(&pkg.encode().unwrap()).unwrap();
}

#[test]
fn chart_workbook_from_powerpoint_opens_for_native_cell_edits() {
    let slide = Package::open(include_bytes!("../../../../fixtures/office/native-data.pptx")).unwrap();
    let bytes = slide.part("ppt/embeddings/Microsoft_Excel_Worksheet1.xlsx").unwrap();
    let book = read_model(bytes).unwrap();
    assert_eq!(book.get_formatted_cell_value(0, 3, 3).unwrap(), "36");
    let edited = edit_chart_cell(bytes, "Sheet1", "C3", "53.5").unwrap();
    assert_eq!(read_model(&edited.bytes).unwrap().get_formatted_cell_value(0, 3, 3).unwrap(), "53.5");
}

#[test]
fn workbook_reopens_with_calculated_values_and_original_styles_and_parts() {
    let mut model = Model::new_empty("Test", "en", "UTC", "en").unwrap();
    model.add_sheet("Other").unwrap();
    model.set_user_input(0, 1, 1, "2".into()).unwrap();
    model.set_user_input(1, 2, 2, "=SUM(Sheet1!A1:A2)".into()).unwrap();
    model.evaluate();
    let src = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).unwrap().into_inner();
    let mut pkg = Package::open(&src).unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
    pkg.set_part("customXml/item1.xml", b"<preserved/>".to_vec()).unwrap();
    for (addr, row, col, value) in [("A2", 2, 1, "3.5"), ("C1", 1, 3, "한글 & <test>"), ("B1", 1, 2, "=A1+A2")] {
        let changed = sheet::set_cell(&pkg, &parts[0], addr, row, col, value).unwrap();
        pkg.set_part(&parts[0], changed).unwrap();
    }
    let (m, state) = read_calc(&pkg.encode().unwrap(), Some(&BTreeSet::new())).unwrap();
    sheet::refresh_calculation(&mut pkg, &parts, &m, &state.surrogates).unwrap();
    let saved = pkg.encode().unwrap();
    let reopened = Package::open(&saved).unwrap();
    assert_eq!(reopened.part("customXml/item1.xml").unwrap(), b"<preserved/>");
    assert_eq!(reopened.part("xl/styles.xml").unwrap(), styles);
    let cells = view(&read_model(&saved).unwrap(), &Package::open(&saved).unwrap()).unwrap();
    assert!(cells[0].visible);
    assert_eq!(cells[0].cells["C1"].display, "한글 & <test>");
    assert_eq!(cells[0].cells["B1"].display, "5.5");
    assert_eq!(cells[1].cells["B2"].display, "5.5");
    assert!(std::str::from_utf8(reopened.part(&parts[1]).unwrap()).unwrap().contains(">5.5</v>"));
}

#[test]
fn a_new_sheet_can_be_reopened_with_its_name_and_data() {
    let mut p = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::append_sheet(&mut p, "비용 & 지출").unwrap();
    assert!(sheet::append_sheet(&mut p, "비용 & 지출").is_err());
    let bytes = sheet::set_cell(&p, &part, "B2", 2, 2, "42").unwrap();
    p.set_part(&part, bytes).unwrap();
    let ws = view(&read_model(&p.encode().unwrap()).unwrap(), &p).unwrap();
    assert_eq!(ws[1].name, "비용 & 지출");
    assert_eq!(ws[1].cells["B2"].display, "42");
}

#[test]
fn protected_parts_and_merged_followers_cannot_be_overwritten() {
    let mut p = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&p).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    for extra in [
        "<sheetProtection sheet=\"1\"/>",
        "<mergeCells><mergeCell ref=\"A1:B2\"/></mergeCells>",
        "<sheetData><row r=\"1\"><c r=\"A1\"><f t=\"array\" ref=\"A1:B2\">ABS(A3)</f></c></row></sheetData>",
    ] {
        let data = if extra.starts_with("<sheetData>") { "" } else { "<sheetData/>" };
        p.set_part(&part, format!("<worksheet xmlns=\"{ns}\">{data}{extra}</worksheet>").into_bytes()).unwrap();
        assert!(sheet::set_cell(&p, &part, "B2", 2, 2, "overwrite").is_err());
    }
    for bad in ["0!A1", "1!A0", "1!XFE1", "1!A1048577", "1!A01"] {
        assert!(sheet::target(bad).is_err());
    }
}

#[test]
fn sheet_management_updates_formulas_names_views_and_app_properties() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Data").unwrap();
    tabs::insert(&mut pkg, 2, "Third").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="1"><c r="A1"><f>SUM(Data!A1,'Data'!B2)+IF("Data!A1"="",0,1)+[Other.xlsx]Data!C3</f><v>0</v></c></row></sheetData><conditionalFormatting><cfRule><formula>Data!A1&gt;0</formula></cfRule></conditionalFormatting><dataValidations><dataValidation><formula1>Data!B1</formula1><formula2>Data!B2</formula2></dataValidation></dataValidations></worksheet>"#);
    pkg.set_part(&parts[0], xml.into_bytes()).unwrap();
    let bytes = pkg.part("xl/workbook.xml").unwrap();
    let doc = sheet::document(bytes).unwrap();
    let root = doc.root_element();
    let definitions = format!(r#"<definedNames xmlns="{ns}"><definedName name="global">Data!$A$1</definedName><definedName name="local" localSheetId="1">Data!$B$2</definedName><definedName name="later" localSheetId="2">Third!$A$1</definedName></definedNames>"#);
    let before = root.children().find(|n| n.is_element() && n.tag_name().name() == "calcPr").map(|n| n.range().start);
    let splice = designllm_package::xml::insert_child(bytes, &root.range(), before, &definitions).unwrap();
    pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(bytes, vec![splice]).unwrap()).unwrap();
    let app = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><HeadingPairs><vt:vector size="4" baseType="variant"><vt:variant><vt:lpstr>워크시트</vt:lpstr></vt:variant><vt:variant><vt:i4>3</vt:i4></vt:variant><vt:variant><vt:lpstr>Named Ranges</vt:lpstr></vt:variant><vt:variant><vt:i4>1</vt:i4></vt:variant></vt:vector></HeadingPairs><TitlesOfParts><vt:vector size="4" baseType="lpstr"><vt:lpstr>Sheet1</vt:lpstr><vt:lpstr>Data</vt:lpstr><vt:lpstr>Third</vt:lpstr><vt:lpstr>global</vt:lpstr></vt:vector></TitlesOfParts></Properties>"#;
    pkg.set_part("docProps/app.xml", app.as_bytes().to_vec()).unwrap();
    tabs::rename(&mut pkg, "2", "My Sheet").unwrap();
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    let formula = doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text().unwrap();
    assert_eq!(formula, "SUM('My Sheet'!A1,'My Sheet'!B2)+IF(\"Data!A1\"=\"\",0,1)+[Other.xlsx]Data!C3");
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "formula").unwrap().text(), Some("'My Sheet'!A1>0"));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "formula1").unwrap().text(), Some("'My Sheet'!B1"));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "formula2").unwrap().text(), Some("'My Sheet'!B2"));
    tabs::insert(&mut pkg, 0, "First").unwrap();
    tabs::reorder(&mut pkg, &["4".into(), "2".into(), "3".into(), "1".into()], None).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let names: Vec<_> = book.descendants().filter(|n| n.tag_name().name() == "sheet").map(|n| n.attribute("name").unwrap()).collect();
    assert_eq!(names, ["Third", "Sheet1", "My Sheet", "First"]);
    let defs: Vec<_> = book.descendants().filter(|n| n.tag_name().name() == "definedName").map(|n| (n.attribute("name").unwrap(), n.attribute("localSheetId"), n.text().unwrap())).collect();
    assert_eq!(defs, [("global", None, "'My Sheet'!$A$1"), ("local", Some("2"), "'My Sheet'!$B$2"), ("later", Some("0"), "Third!$A$1")]);
    let removed = sheet::parts(&pkg).unwrap()[2].clone();
    let rels = opc::rels_part_for(&removed);
    pkg.set_part(&rels, br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#.to_vec()).unwrap();
    tabs::remove(&mut pkg, "3").unwrap();
    assert!(!pkg.has_part(&removed));
    assert!(!pkg.has_part(&rels));
    let types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml").unwrap()).unwrap();
    assert!(!types.overrides.contains_key(&removed));
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let defs: Vec<_> = book.descendants().filter(|n| n.tag_name().name() == "definedName").map(|n| (n.attribute("name").unwrap(), n.attribute("localSheetId"), n.text().unwrap())).collect();
    assert_eq!(defs, [("global", None, "#REF!"), ("later", Some("0"), "Third!$A$1")]);
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    let formula = doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text().unwrap();
    assert_eq!(formula, "SUM(#REF!,#REF!)+IF(\"Data!A1\"=\"\",0,1)+[Other.xlsx]Data!C3");
    let app = sheet::document(pkg.part("docProps/app.xml").unwrap()).unwrap();
    let titles = app.descendants().find(|n| n.tag_name().name() == "TitlesOfParts").unwrap();
    let vector = titles.children().find(|n| n.is_element()).unwrap();
    assert_eq!(vector.attribute("size"), Some("4"));
    assert_eq!(vector.children().filter(|n| n.is_element()).map(|n| n.text().unwrap()).collect::<Vec<_>>(), ["Third", "Sheet1", "First", "global"]);
    let headings = app.descendants().find(|n| n.tag_name().name() == "HeadingPairs").unwrap();
    assert_eq!(headings.descendants().find(|n| n.tag_name().name() == "i4").unwrap().text(), Some("3"));
}

#[test]
fn sheet_names_and_last_visible_sheet_are_checked() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    assert!(tabs::remove(&mut pkg, "1").is_err());
    for name in ["History", "Bad/Name", "'bad", "bad'", "12345678901234567890123456789012"] {
        assert!(tabs::insert(&mut pkg, 0, name).is_err(), "{name}");
    }
    assert!(tabs::rename(&mut pkg, "1", "history").is_err());
    tabs::insert(&mut pkg, 0, "Other").unwrap();
    assert!(tabs::rename(&mut pkg, "2", "other").is_err());
    tabs::rename(&mut pkg, "2", "A1").unwrap();
}

#[test]
fn sheet_visibility_moves_active_tab_and_protects_last_visible_sheet() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Second").unwrap();
    tabs::set_visibility(&mut pkg, 0, false).unwrap();
    let doc = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    assert_eq!(view.attribute("activeTab"), Some("1"));
    assert!(!tabs::visible(&pkg, 0).unwrap());
    assert!(tabs::set_visibility(&mut pkg, 1, false).is_err());
    assert!(tabs::remove(&mut pkg, "2").is_err());
    tabs::set_visibility(&mut pkg, 0, true).unwrap();
    assert!(tabs::visible(&pkg, 0).unwrap());
    tabs::set_visibility(&mut pkg, 1, false).unwrap();
}

#[test]
fn sheet_rename_updates_chart_and_pivot_sources_but_not_hyperlinks() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Data").unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.set_part(&part, br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/><hyperlinks><hyperlink ref="A1" location="Data!A1"/></hyperlinks></worksheet>"#.to_vec()).unwrap();
    pkg.set_part("xl/charts/chart1.xml", br#"<c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:f>Data!$A$1:$A$2</c:f></c:chart>"#.to_vec()).unwrap();
    pkg.set_part("xl/pivotCache/pivotCacheDefinition1.xml", br#"<pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheSource><worksheetSource sheet="Data" ref="A1"/></cacheSource></pivotCacheDefinition>"#.to_vec()).unwrap();
    tabs::rename(&mut pkg, "2", "New Name").unwrap();
    let chart = sheet::document(pkg.part("xl/charts/chart1.xml").unwrap()).unwrap();
    assert_eq!(chart.descendants().find(|n| n.tag_name().name() == "f").unwrap().text(), Some("'New Name'!$A$1:$A$2"));
    let pivot = sheet::document(pkg.part("xl/pivotCache/pivotCacheDefinition1.xml").unwrap()).unwrap();
    assert_eq!(pivot.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap().attribute("sheet"), Some("New Name"));
    let sheet = sheet::document(pkg.part(&part).unwrap()).unwrap();
    assert_eq!(sheet.descendants().find(|n| n.tag_name().name() == "hyperlink").unwrap().attribute("location"), Some("Data!A1"));
}

#[test]
fn very_hidden_sheet_stays_distinct_and_cannot_be_unhidden() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Secret").unwrap();
    let bytes = pkg.part("xl/workbook.xml").unwrap();
    let doc = sheet::document(bytes).unwrap();
    let tab = doc.descendants().filter(|n| n.tag_name().name() == "sheet").nth(1).unwrap();
    let edit = designllm_package::xml::set_attribute(bytes, &tab.range(), "state", "veryHidden").unwrap();
    pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
    let model = read_model(&pkg.encode().unwrap()).unwrap();
    let sheets = view(&model, &pkg).unwrap();
    assert!(!sheets[1].visible && sheets[1].very_hidden);
    assert!(tabs::set_visibility(&mut pkg, 1, true).is_err());
}

#[test]
fn hiding_active_sheet_moves_selection_and_first_sheet() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Second").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    for (index, part) in parts.iter().enumerate() {
        pkg.set_part(part, format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0" tabSelected="{}"/></sheetViews><sheetData/></worksheet>"#, usize::from(index == 0)).into_bytes()).unwrap();
    }
    tabs::set_visibility(&mut pkg, 0, false).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let view = book.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    assert_eq!((view.attribute("activeTab"), view.attribute("firstSheet")), (Some("1"), Some("1")));
    for (index, part) in parts.iter().enumerate() {
        let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
        assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap().attribute("tabSelected"), Some(if index == 0 { "0" } else { "1" }));
    }
}

#[test]
fn engine_hides_and_unhides_a_sheet_without_losing_its_cells() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let a = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "test".into(), size: None, template: None }, &ctx).unwrap();
    let mut page = Page::new("second", Size::slide());
    page.name = Some("Second".into());
    let a = WorkbookEngine.prepare_change(&a, &[Operation::InsertPage { index: 1, page }, Operation::SetText { node_id: "1!A1".into(), text: "42".into() }], &ctx).unwrap().artifact;
    let visibility = |id: &str, visible| Operation::EditOfficeObject { object_id: id.into(), edit: OfficeEdit::SetSheetVisibility { visible } };
    let a = WorkbookEngine.prepare_change(&a, &[visibility("1", false)], &ctx).unwrap().artifact;
    assert!(!sheets(&a).unwrap()[0].visible);
    assert!(WorkbookEngine.prepare_change(&a, &[visibility("2", false)], &ctx).is_err());
    assert!(WorkbookEngine.prepare_change(&a, &[Operation::RemovePage { page_id: "2".into() }], &ctx).is_err());
    let a = WorkbookEngine.prepare_change(&a, &[visibility("1", true)], &ctx).unwrap().artifact;
    assert!(sheets(&a).unwrap()[0].visible);
    assert_eq!(sheets(&a).unwrap()[0].cells["A1"].display, "42");
}

#[path = "replace_batch_tests.rs"]
mod replace_batch_tests;

#[path = "cell_entry_tests.rs"]
mod cell_entry_tests;

#[test]
fn formula_preservation_value_replace_survives_save_and_reopen() {
    use designllm_contracts::{FindLookIn, FindOptions};
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for replacement in ["old", "new"] {
            let assets = TestAssets::default();
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let book = new_book_of_kind(&assets, kind);
            let book = apply_ops(&book, &assets, vec![set_text("1!A1", "old"), set_text("1!A2", "=A1&\" text\"")]);
            let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ReplaceText {
                range: Some("A1:A2".into()), find: "old".into(), replace: replacement.into(),
                options: FindOptions { look_in: FindLookIn::Values, ..Default::default() },
            })]);
            let sheet = &sheets(&book).unwrap()[0];
            assert_eq!(sheet.cells["A1"].display, replacement);
            assert_eq!(sheet.cells["A2"].input, "=A1&\" text\"");
            assert_eq!(sheet.cells["A2"].display, format!("{replacement} text"));
            let book = apply_ops(&book, &assets, vec![set_text("1!A1", "changed")]);
            let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
            let pkg = Package::open(&saved.bytes).unwrap();
            let part = &sheet::parts(&pkg).unwrap()[0];
            let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("A2")).unwrap();
            assert_eq!(sheet::child(cell, "f").and_then(|n| n.text()), Some("A1&\" text\""));
            assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some("changed text"));
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
            let sheet = &sheets(&reopened).unwrap()[0];
            assert_eq!(sheet.cells["A2"].input, "=A1&\" text\"");
            assert_eq!(sheet.cells["A2"].display, "changed text");
        }
    }
}

#[test]
fn formula_preservation_replace_counts_and_keeps_text_types() {
    use designllm_contracts::{FindLookIn, FindOptions};
    let options = FindOptions { look_in: FindLookIn::Values, ..Default::default() };
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = new_book_of_kind(&assets, kind);
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "old"), set_text("1!A2", "OLD"), set_text("1!A3", "old01")]);
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        assert_eq!(replace::replace(&mut pkg, &part, None, "old", "old", &options).unwrap(), 1);
        assert_eq!(replace::replace(&mut pkg, &part, None, "old", "0", &options).unwrap(), 3);
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("A3")).unwrap();
        assert_eq!(cell.attribute("t"), Some("inlineStr"));
        assert_eq!(sheet::child(cell, "is").map(sheet::string_item_text).as_deref(), Some("001"));
        for replacement in ["42", "TRUE", "=1+1", "'quoted"] {
            let mut copy = package_of(&book, &assets);
            assert_eq!(replace::replace(&mut copy, &part, Some(((1, 1), (1, 1))), "old", replacement, &options).unwrap(), 1);
            let doc = sheet::document(copy.part(&part).unwrap()).unwrap();
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("A1")).unwrap();
            assert_eq!(cell.attribute("t"), Some("inlineStr"));
            assert_eq!(sheet::child(cell, "is").map(sheet::string_item_text).as_deref(), Some(replacement));
            assert!(sheet::child(cell, "f").is_none());
        }
    }
}

#[test]
fn formula_preservation_shared_formula_and_protection() {
    use designllm_contracts::{FindLookIn, FindOptions};
    let values = FindOptions { look_in: FindLookIn::Values, ..Default::default() };
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = new_book_of_kind(&assets, kind);
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let xml = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="str"><f t="shared" si="0" ref="A1:A2">"old"</f><v>old</v></c></row><row r="2"><c r="A2" t="str"><f t="shared" si="0"/><v>old</v></c></row></sheetData></worksheet>"#;
        pkg.set_part(&part, xml.to_vec()).unwrap();
        assert_eq!(replace::replace(&mut pkg, &part, None, "old", "new", &values).unwrap(), 0);
        assert_eq!(pkg.part(&part).unwrap(), xml);

        let protected = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>old</t></is></c></row></sheetData><sheetProtection sheet="1"/></worksheet>"#;
        pkg.set_part(&part, protected.to_vec()).unwrap();
        assert_eq!(replace::replace(&mut pkg, &part, None, "old", "old", &values).unwrap(), 0);
        assert!(replace::replace(&mut pkg, &part, None, "old", "new", &values).is_err());
        assert_eq!(pkg.part(&part).unwrap(), protected);
    }
}

#[test]
fn formula_preservation_formula_search_still_edits_formulas() {
    use designllm_contracts::{FindLookIn, FindOptions};
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = new_book_of_kind(&assets, kind);
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "1"), set_text("1!B1", "2"), set_text("1!C1", "=A1+1")]);
        let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ReplaceText {
            range: Some("C1".into()), find: "A1".into(), replace: "B1".into(),
            options: FindOptions { look_in: FindLookIn::Formulas, ..Default::default() },
        })]);
        let cell = &sheets(&book).unwrap()[0].cells["C1"];
        assert_eq!(cell.input, "=B1+1");
        assert_eq!(cell.display, "3");
    }
}

#[test]
fn formula_preservation_inspect_reentry_and_reopen() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for (formula, before, after) in [
            ("=AGGREGATE(9,6,A1:A2)", "3", "12"),
            ("=DOLLAR(A1,2)", "₩1.00", "₩10.00"),
            ("=SUM(A1:A2)", "3", "12"),
            ("=IF(A1>0,AGGREGATE(9, 6, A1:A2),0)", "3", "12"),
            ("=DOLLAR(AGGREGATE(9,6,A1:A2),2)", "₩3.00", "₩12.00"),
            ("=AGGREGATE(9,6,A1:A2)&\"_xlfn.AGGREGATE(A1)\"", "3_xlfn.AGGREGATE(A1)", "12_xlfn.AGGREGATE(A1)"),
        ] {
            let assets = TestAssets::default();
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let book = new_book_of_kind(&assets, kind);
            let mut page = Page::new("second", Size::slide());
            page.name = Some("Second".into());
            let book = apply_ops(&book, &assets, vec![
                Operation::InsertPage { index: 1, page },
                set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!B1", formula),
                set_text("1!C1", "=\"AGGREGATE(9,6,A1:A2)\""),
                set_text("2!A1", "20"), set_text("2!A2", "2"), set_text("2!B1", "=SUM(A1:A2)"),
            ]);
            let inspected = WorkbookEngine.inspect(&book, &["1!B1".into()]).unwrap();
            let input = inspected[0]["cell"]["input"].as_str().unwrap();
            assert_eq!(input, formula, "{kind:?}");
            assert_eq!(inspected[0]["cell"]["display"], before, "{kind:?} {formula}");
            let book = apply_ops(&book, &assets, vec![set_text("1!B1", input)]);
            let book = apply_ops(&book, &assets, vec![set_text("1!A1", "10")]);
            let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
            let pkg = Package::open(&saved.bytes).unwrap();
            let parts = sheet::parts(&pkg).unwrap();
            let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B1")).unwrap();
            let stored = cell.children().find(|n| n.tag_name().name() == "f").and_then(|n| n.text()).unwrap();
            let expected_stored = formula[1..].replacen("AGGREGATE(", "_xlfn.AGGREGATE(", 1);
            assert_eq!(stored, expected_stored, "{kind:?}");
            assert_eq!(cell.children().find(|n| n.tag_name().name() == "v").and_then(|n| n.text()), Some(after));

            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "Reopened".into(), asset }, &ctx).unwrap();
            let cells = WorkbookEngine.inspect(&reopened, &["1!B1".into(), "2!B1".into(), "1!C1".into()]).unwrap();
            assert_eq!(cells[0]["cell"]["input"], formula, "{kind:?}");
            assert_eq!(cells[0]["cell"]["display"], after, "{kind:?} {formula}");
            assert_eq!(cells[1]["cell"]["input"], "=SUM(A1:A2)");
            assert_eq!(cells[1]["cell"]["display"], "22");
            assert_eq!(cells[2]["cell"]["input"], "=\"AGGREGATE(9,6,A1:A2)\"");
        }
    }
}

#[test]
fn recalculation_prefixes_future_functions_in_existing_formulas() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut pkg = package_of(&new_book_of_kind(&assets, kind), &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let xml = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">
            <c r="A1"><v>2</v></c><c r="B1"><f>AGGREGATE(9,4,A1)</f><v>0</v></c>
            <c r="C1" t="str"><f>"AGGREGATE(1)"</f><v>AGGREGATE(1)</v></c>
            <c r="D1"><f><![CDATA[AGGREGATE(9,4,A1)]]></f><v>0</v></c>
            <c r="E1"><f><![CDATA[_xlfn.AGGREGATE(9,4,A1)]]></f><v>0</v></c>
            <c r="F1"><f><![CDATA[IF(A1<4,AGGREGATE(9,4,A1),"A&B")]]></f><v>0</v></c>
            <c r="G1"><f><![CDATA[AGGREGATE(9,4,A1)]]><!--keep--></f><v>0</v></c>
            <c r="H1"><f><![CDATA[AGGREGATE(9,4,A1)]]><![CDATA[+1]]></f><v>0</v></c>
        </row></sheetData></worksheet>"#;
        pkg.set_part(&part, xml.to_vec()).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let asset = assets.put(&pkg.encode().unwrap(), MIME).unwrap();
        let original = WorkbookEngine.open(&OpenInput { kind, title: "fixture".into(), asset }, &ctx).unwrap();
        let changed = apply_ops(&original, &assets, vec![set_text("1!A1", "3")]);
        let pkg = package_of(&changed, &assets);
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let formula = |addr| doc.descendants().find(|n| n.attribute("r") == Some(addr) && n.has_tag_name("c")).and_then(|c| sheet::child(c, "f")).and_then(|f| f.text());
        assert_eq!(formula("B1"), Some("_xlfn.AGGREGATE(9,4,A1)"));
        assert_eq!(formula("C1"), Some("\"AGGREGATE(1)\""));
        for (address, expected) in [
            ("D1", "<![CDATA[_xlfn.AGGREGATE(9,4,A1)]]>"),
            ("E1", "<![CDATA[_xlfn.AGGREGATE(9,4,A1)]]>"),
            ("F1", r#"<![CDATA[IF(A1<4,_xlfn.AGGREGATE(9,4,A1),"A&B")]]>"#),
            ("G1", "<![CDATA[AGGREGATE(9,4,A1)]]><!--keep-->"),
            ("H1", "<![CDATA[AGGREGATE(9,4,A1)]]><![CDATA[+1]]>"),
        ] {
            let cell = doc.descendants().find(|n| n.attribute("r") == Some(address) && n.has_tag_name("c")).unwrap();
            let raw = &doc.input_text()[sheet::child(cell, "f").unwrap().range()];
            assert_eq!(raw, format!("<f>{expected}</f>"), "{kind:?} {address}");
        }
    }
}

#[test]
fn formula_preservation_shared_inputs_follow_references_and_manual_cache() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let sheet = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" si="0" ref="B1:B2">_xlfn.AGGREGATE(9,6,A1:A2)</f><v>48</v></c></row>
        <row r="2"><c r="A2"><v>2</v></c><c r="B2"><f t="shared" si="0"/><v>49</v></c></row>
        <row r="3"><c r="A3"><v>3</v></c></row>
    </sheetData></worksheet>"#;
    pkg.set_part("xl/worksheets/sheet1.xml", sheet.to_vec()).unwrap();
    for (mode, first, second) in [(WorkbookCalcMode::Automatic, "3", "5"), (WorkbookCalcMode::Manual, "48", "49")] {
        calc::set_mode(&mut pkg, mode).unwrap();
        let book = open_fixture(&pkg.encode().unwrap(), &TestAssets::default());
        let cells = &sheets(&book).unwrap()[0].cells;
        assert_eq!(cells["B1"].input, "=AGGREGATE(9,6,A1:A2)");
        assert_eq!(cells["B2"].input, "=AGGREGATE(9,6,A2:A3)");
        assert_eq!(cells["B1"].display, first);
        assert_eq!(cells["B2"].display, second);
    }
}

#[test]
fn sheet_operations_run_through_engine_for_xlsx_and_xlsm() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let a = WorkbookEngine.create(&CreateRequest { kind, title: "test".into(), size: None, template: None }, &ctx).unwrap();
        let mut page = Page::new("new", Size::slide());
        page.name = Some("New".into());
        let ops = [Operation::InsertPage { index: 0, page }, Operation::SetText { node_id: "1!A1".into(), text: "42".into() }, Operation::RenamePage { page_id: "1".into(), name: Some("Budget Plan".into()) }, Operation::ReorderPages { page_ids: vec!["2".into(), "1".into()] }];
        let changed = WorkbookEngine.prepare_change(&a, &ops, &ctx).unwrap().artifact;
        let result_sheets = sheets(&changed).unwrap();
        assert_eq!(result_sheets[1].name, "Budget Plan");
        assert_eq!(result_sheets[1].cells["A1"].display, "42");
        let changed = WorkbookEngine.prepare_change(&changed, &[Operation::RemovePage { page_id: "1".into() }], &ctx).unwrap().artifact;
        assert_eq!(sheets(&changed).unwrap()[0].name, "Budget Plan");
    }
}

#[test]
fn engine_renames_and_removes_a_sheet_referenced_by_formula() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let a = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "test".into(), size: None, template: None }, &ctx).unwrap();
    let mut page = Page::new("new", Size::slide());
    page.name = Some("Data".into());
    let ops = [Operation::InsertPage { index: 1, page }, Operation::SetText { node_id: "2!A1".into(), text: "7".into() }, Operation::SetText { node_id: "1!A1".into(), text: "=Data!A1".into() }];
    let a = WorkbookEngine.prepare_change(&a, &ops, &ctx).unwrap().artifact;
    let a = WorkbookEngine.prepare_change(&a, &[Operation::RenamePage { page_id: "2".into(), name: Some("My Sheet".into()) }], &ctx).unwrap().artifact;
    let pkg = Package::open(&WorkbookEngine.encode_native(&a, &ctx).unwrap().bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text(), Some("'My Sheet'!A1"));
    let a = WorkbookEngine.prepare_change(&a, &[Operation::RemovePage { page_id: "2".into() }], &ctx).unwrap().artifact;
    let pkg = Package::open(&WorkbookEngine.encode_native(&a, &ctx).unwrap().bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text(), Some("#REF!"));
}

#[test]
fn sheet_operations_keep_views_and_last_visible_sheet_valid() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Hidden").unwrap();
    tabs::insert(&mut pkg, 2, "Visible").unwrap();
    let bytes = pkg.part("xl/workbook.xml").unwrap();
    let doc = sheet::document(bytes).unwrap();
    let hidden = doc.descendants().filter(|n| n.tag_name().name() == "sheet").nth(1).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    let changes = vec![designllm_package::xml::set_attribute(bytes, &hidden.range(), "state", "hidden").unwrap(), designllm_package::xml::set_attribute(bytes, &view.range(), "activeTab", "2").unwrap(), designllm_package::xml::set_attribute(bytes, &view.range(), "firstSheet", "1").unwrap()];
    pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(bytes, changes).unwrap()).unwrap();
    tabs::insert(&mut pkg, 0, "New").unwrap();
    let doc = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    assert_eq!((view.attribute("activeTab"), view.attribute("firstSheet")), (Some("3"), Some("0")));
    tabs::reorder(&mut pkg, &["4".into(), "2".into(), "3".into(), "1".into()], None).unwrap();
    let doc = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    assert_eq!((view.attribute("activeTab"), view.attribute("firstSheet")), (Some("0"), Some("3")));
    tabs::remove(&mut pkg, "1").unwrap();
    tabs::remove(&mut pkg, "1").unwrap();
    assert!(tabs::remove(&mut pkg, "2").is_err());
    tabs::remove(&mut pkg, "1").unwrap();
    assert!(tabs::remove(&mut pkg, "1").is_err());
    let doc = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "workbookView").unwrap();
    assert_eq!((view.attribute("activeTab"), view.attribute("firstSheet")), (Some("0"), Some("0")));
}

#[test]
fn structural_edits_move_cells_styles_merges_and_cross_sheet_formulas() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Second").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let first_name = book.descendants().find(|n| n.tag_name().name() == "sheet").unwrap().attribute("name").unwrap().to_string();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part(&parts[0], format!(r#"<worksheet xmlns="{ns}"><dimension ref="A1:D6"/><cols><col min="2" max="4" width="14" hidden="1"/></cols><sheetData><row r="2" spans="1:4" ht="25" customHeight="1" hidden="1"><c r="A2"><v>1</v></c><c r="D2"><f>A2</f><v>1</v></c></row><row r="6"><c r="B6"><v>2</v></c></row></sheetData><mergeCells count="2"><mergeCell ref="A1:B3"/><mergeCell ref="C5:D6"/></mergeCells></worksheet>"#).into_bytes()).unwrap();
    pkg.set_part(&parts[1], format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="1"><c r="A1"><f>'{first_name}'!A2</f><v>1</v></c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    let changed = structural::apply(&mut pkg, 0, refshift::Axis::Row, 1, 2, true).unwrap();
    for id in ["1!A2", "1!A4", "1!D2", "1!D4", "2!A1"] { assert!(changed.contains(id), "{id}"); }
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    let row = doc.descendants().find(|n| n.tag_name().name() == "row").unwrap();
    assert_eq!((row.attribute("r"),row.attribute("ht"),row.attribute("customHeight"),row.attribute("hidden")),(Some("4"),Some("25"),Some("1"),Some("1")));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "dimension").unwrap().attribute("ref"),Some("A1:D8"));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "mergeCell").unwrap().attribute("ref"),Some("A1:B5"));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "f").unwrap().text(),Some("A4"));
    let second = sheet::document(pkg.part(&parts[1]).unwrap()).unwrap();
    assert_eq!(second.descendants().find(|n| n.tag_name().name() == "f").unwrap().text(),Some(format!("'{first_name}'!A4").as_str()));
    structural::apply(&mut pkg, 0, refshift::Axis::Column, 1, 2, false).unwrap();
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    let col = doc.descendants().find(|n| n.tag_name().name() == "col").unwrap();
    assert_eq!((col.attribute("min"),col.attribute("max"),col.attribute("width"),col.attribute("hidden")),(Some("2"),Some("2"),Some("14"),Some("1")));
    assert!(doc.descendants().any(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B4")));
    assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "row").unwrap().attribute("spans"),Some("1:2"));
}

#[test]
fn structural_edits_refuse_unsupported_features_and_overflow() {
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    {
        let feature = "sheetProtection";
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        pkg.set_part(&part,format!(r#"<worksheet xmlns="{ns}"><sheetData/><{feature}/></worksheet>"#).into_bytes()).unwrap();
        assert_eq!(structural::apply(&mut pkg,0,refshift::Axis::Row,0,1,true).unwrap_err().code,ErrorCode::UnsupportedOperation,"{feature}");
    }
    {
        let formula = r#"<f t="dataTable" ref="A1:B2"/>"#;
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        pkg.set_part(&part,format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="1"><c r="A1">{formula}</c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
        assert_eq!(structural::apply(&mut pkg,0,refshift::Axis::Row,0,1,true).unwrap_err().code,ErrorCode::UnsupportedOperation);
    }
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.set_part(&part,format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="1048576"><c r="A1048576"/></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    assert_eq!(structural::apply(&mut pkg,0,refshift::Axis::Row,0,1,true).unwrap_err().code,ErrorCode::UnsupportedOperation);
    assert!(structural::apply(&mut pkg,0,refshift::Axis::Row,0,0,true).is_err());
}

#[test]
fn structural_edits_expand_shared_and_shift_array_formulas() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="2"><c r="B2"><f t="shared" si="0" ref="B2:B3">$A2+B$1+$C$3+'Other'!D2+[Book.xlsx]Other!E2</f></c></row><row r="3"><c r="B3"><m:f xmlns:m="{ns}" t="shared" si="0"/></c></row><row r="5"><c r="E5"><f t="array" ref="E5:F6">A3</f></c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    assert_eq!(structural::apply(&mut pkg, 0, refshift::Axis::Row, 5, 1, true).unwrap_err().code, ErrorCode::UnsupportedOperation);
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 0, 1, true).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let formulas: Vec<_> = doc.descendants().filter(|n| n.has_tag_name((ns, "f"))).collect();
    assert_eq!(formulas[0].text(), Some("$A3+B$2+$C$4+'Other'!D2+[Book.xlsx]Other!E2"));
    assert_eq!(formulas[1].text(), Some("$A4+B$2+$C$4+'Other'!D3+[Book.xlsx]Other!E3"));
    assert_eq!(formulas[0].attribute("t"), None);
    assert_eq!(formulas[1].attribute("si"), None);
    assert_eq!((formulas[2].attribute("ref"), formulas[2].text()), (Some("E6:F7"), Some("A4")));
}

#[test]
fn structural_edits_shift_worksheet_feature_ranges_and_formulas() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Other").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let name = book.descendants().find(|n| n.tag_name().name() == "sheet").unwrap().attribute("name").unwrap().to_string();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    pkg.set_part(&parts[0], format!(r#"<worksheet xmlns="{ns}"><dimension ref="A1:D4"/><sheetViews><sheetView workbookViewId="0" topLeftCell="A3"><pane topLeftCell="B3"/><selection activeCell="C3" sqref="C3:D4"/></sheetView></sheetViews><sheetData/><autoFilter ref="A1:D4"/><conditionalFormatting sqref="A1:A4 C3:C4"><cfRule><formula>A3&gt;0</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation sqref="B2:B4"><formula1>B3</formula1><formula2>B4</formula2></dataValidation></dataValidations><hyperlinks><hyperlink ref="D3"/></hyperlinks></worksheet>"#).into_bytes()).unwrap();
    pkg.set_part(&parts[1], format!(r#"<worksheet xmlns="{ns}"><sheetData/><conditionalFormatting sqref="A1"><cfRule><formula>'{name}'!A3</formula></cfRule></conditionalFormatting></worksheet>"#).into_bytes()).unwrap();
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 2, 1, true).unwrap();
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    for (tag, attr, expected) in [("dimension", "ref", "A1:D5"), ("sheetView", "topLeftCell", "A4"), ("pane", "topLeftCell", "B4"), ("selection", "activeCell", "C4"), ("selection", "sqref", "C4:D5"), ("autoFilter", "ref", "A1:D5"), ("conditionalFormatting", "sqref", "A1:A5 C4:C5"), ("dataValidation", "sqref", "B2:B5"), ("hyperlink", "ref", "D4")] {
        assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, tag))).unwrap().attribute(attr), Some(expected), "{tag}");
    }
    for (tag, expected) in [("formula", "A4>0"), ("formula1", "B4"), ("formula2", "B5")] {
        assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, tag))).unwrap().text(), Some(expected));
    }
    let other = sheet::document(pkg.part(&parts[1]).unwrap()).unwrap();
    assert_eq!(other.descendants().find(|n| n.has_tag_name((ns, "formula"))).unwrap().text(), Some(format!("'{name}'!A4").as_str()));
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 0, 5, false).unwrap();
    let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    for tag in ["autoFilter", "conditionalFormatting", "dataValidations", "hyperlink", "hyperlinks"] { assert!(!doc.descendants().any(|n| n.has_tag_name((ns, tag))), "{tag}"); }
}

#[test]
fn structural_deletion_normalizes_single_cell_feature_ranges() {
    for (axis, range) in [(refshift::Axis::Row, "B2:B3"), (refshift::Axis::Column, "B2:C2")] {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetViews><sheetView workbookViewId="0"><selection sqref="{range} D4:D4"/></sheetView></sheetViews><sheetData><row r="1"><c r="A1"><f>SUM({range})</f></c></row></sheetData><mergeCells count="2"><mergeCell ref="{range}"/><mergeCell ref="E5:F6"/></mergeCells><conditionalFormatting sqref="{range} D4:D4"><cfRule><formula>SUM({range})</formula></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation sqref="{range}"/></dataValidations><hyperlinks><hyperlink ref="{range}"/></hyperlinks></worksheet>"#).into_bytes()).unwrap();
        structural::apply(&mut pkg, 0, axis, 2, 1, false).unwrap();
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let other = if axis == refshift::Axis::Row { "D3" } else { "C4" };
        for tag in ["selection", "conditionalFormatting"] {
            assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, tag))).unwrap().attribute("sqref"), Some(format!("B2 {other}").as_str()), "{tag}");
        }
        for (tag, attr) in [("dataValidation", "sqref"), ("hyperlink", "ref")] {
            assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, tag))).unwrap().attribute(attr), Some("B2"), "{tag}");
        }
        let merges: Vec<_> = doc.descendants().filter(|n| n.has_tag_name((ns, "mergeCell"))).collect();
        assert_eq!(merges.len(), 1);
        assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, "mergeCells"))).unwrap().attribute("count"), Some("1"));
        for tag in ["f", "formula"] {
            assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, tag))).unwrap().text(), Some("SUM(B2:B2)"));
        }
    }
}

#[test]
fn structural_office_operations_are_exposed_as_content() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    for edit in [json!({"action":"insert_rows","row":0,"count":1}),json!({"action":"delete_rows","row":0,"count":1}),json!({"action":"insert_columns","column":0,"count":1}),json!({"action":"delete_columns","column":0,"count":1}),json!({"action":"insert_cells","range":"A1:B2","shift":"right"}),json!({"action":"delete_cells","range":"A1:B2","shift":"up"})] {
        let op: Operation = serde_json::from_value(json!({"op":"edit_office_object","object_id":"1","edit":edit})).unwrap();
        assert_eq!(op.intent(), Intent::Content);
        artifact = WorkbookEngine.prepare_change(&artifact,&[op],&ctx).unwrap().artifact;
    }
}

#[test]
fn cell_indent_and_underline_are_design_edits() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    for edit in [json!({"action":"cell_indent","range":"A1:B2","delta":1}),json!({"action":"cell_underline","range":"A1:B2","kind":"double"})] {
        let op: Operation = serde_json::from_value(json!({"op":"edit_office_object","object_id":"1","edit":edit})).unwrap();
        assert_eq!(op.intent(), Intent::Design);
        artifact = WorkbookEngine.prepare_change(&artifact,&[op],&ctx).unwrap().artifact;
    }
}

#[test]
fn structural_edits_rewrite_defined_names_and_drop_deleted_merges() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg,1,"Second").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    let book = pkg.part("xl/workbook.xml").unwrap();
    let doc = sheet::document(book).unwrap();
    let name = doc.descendants().find(|n| n.tag_name().name()=="sheet").unwrap().attribute("name").unwrap().to_string();
    let before = sheet::child(doc.root_element(),"calcPr").map(|n|n.range().start);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let fragment=format!(r#"<definedNames xmlns="{ns}"><definedName name="Global">'{name}'!$B$2:$B$6</definedName><definedName name="Local" localSheetId="0">A2</definedName></definedNames>"#);
    let edit=designllm_package::xml::insert_child(book,&doc.root_element().range(),before,&fragment).unwrap();
    pkg.set_part("xl/workbook.xml",designllm_package::xml::apply_checked(book,vec![edit]).unwrap()).unwrap();
    pkg.set_part(&parts[0],format!(r#"<worksheet xmlns="{ns}"><dimension ref="A1:C7"/><sheetData><row r="7"><c r="C7"/></row></sheetData><mergeCells count="2"><mergeCell ref="A2:B6"/><mergeCell ref="A1:C7"/></mergeCells></worksheet>"#).into_bytes()).unwrap();
    structural::apply(&mut pkg,0,refshift::Axis::Row,1,5,false).unwrap();
    let book=sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let formulas: Vec<_> = book.descendants().filter(|n| n.tag_name().name()=="definedName").map(|n|n.text().unwrap()).collect();
    assert_eq!(formulas,[format!("'{name}'!#REF!"), "#REF!".to_owned()]);
    let doc=sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
    let merges: Vec<_>=doc.descendants().filter(|n|n.tag_name().name()=="mergeCell").map(|n|n.attribute("ref").unwrap()).collect();
    assert_eq!(merges,["A1:C2"]);
    assert_eq!(doc.descendants().find(|n|n.tag_name().name()=="mergeCells").unwrap().attribute("count"),Some("1"));
    assert!(doc.descendants().any(|n|n.tag_name().name()=="c" && n.attribute("r")==Some("C2")));
}

#[test]
fn structural_edits_shift_workbook_scoped_builtin_names() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Other").unwrap();
    let book = pkg.part("xl/workbook.xml").unwrap();
    let doc = sheet::document(book).unwrap();
    let name = doc.descendants().find(|n| n.tag_name().name() == "sheet").unwrap().attribute("name").unwrap().to_string();
    let before = sheet::child(doc.root_element(), "calcPr").map(|n| n.range().start);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let fragment = format!(r#"<definedNames xmlns="{ns}"><definedName name="Normal">'{name}'!$D$2:$D$6</definedName><definedName name="_xlnm.Print_Area">'{name}'!$D$2:$D$6</definedName><definedName name="_xlnm.Print_Titles">'{name}'!$2:$6</definedName><definedName name="_xlnm._FilterDatabase">'{name}'!$D$2:$D$6</definedName><definedName name="Other">Other!$D$2:$D$6</definedName></definedNames>"#);
    let edit = designllm_package::xml::insert_child(book, &doc.root_element().range(), before, &fragment).unwrap();
    pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(book, vec![edit]).unwrap()).unwrap();
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 3, 1, true).unwrap();
    let book = sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let values: Vec<_> = book.descendants().filter(|n| n.tag_name().name() == "definedName").map(|n| n.text().unwrap()).collect();
    assert_eq!(values, [format!("'{name}'!$D$2:$D$7"), format!("'{name}'!$D$2:$D$7"), format!("'{name}'!$2:$7"), format!("'{name}'!$D$2:$D$7"), "Other!$D$2:$D$6".into()]);
}

#[test]
fn structural_edit_updates_chart_references_without_touching_caches() {
    let mut pkg=Package::open(&blank().unwrap()).unwrap();
    let doc=sheet::document(pkg.part("xl/workbook.xml").unwrap()).unwrap();
    let name=doc.descendants().find(|n|n.tag_name().name()=="sheet").unwrap().attribute("name").unwrap().to_string();
    let ns = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    pkg.set_part("xl/charts/chart99.xml",format!("<c:chart xmlns:c=\"{ns}\"><c:f>'{name}'!A1:A2</c:f><c:numCache><c:ptCount val=\"2\"/></c:numCache><c:strCache><c:ptCount val=\"3\"/></c:strCache></c:chart>").into_bytes()).unwrap();
    structural::apply(&mut pkg,0,refshift::Axis::Row,0,1,true).unwrap();
    let chart = sheet::document(pkg.part("xl/charts/chart99.xml").unwrap()).unwrap();
    assert_eq!(chart.descendants().find(|n| n.has_tag_name((ns, "f"))).unwrap().text(), Some(format!("'{name}'!A2:A3").as_str()));
    let counts: Vec<_> = chart.descendants().filter(|n| n.has_tag_name((ns, "ptCount"))).map(|n| n.attribute("val").unwrap()).collect();
    assert_eq!(counts, ["2", "3"]);
}

#[test]
fn structural_edits_update_table_columns_and_refuse_header_deletion() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let relationship = opc::Relationship { id: "rId1".into(), rel_type: format!("{}/table", opc::NS_OFFICE_RELATIONSHIPS), target: "../tables/table1.xml".into(), external: false };
    pkg.set_part(&opc::rels_part_for(&part), opc::rels_to_xml(&[relationship])).unwrap();
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetData><row r="2"><c r="B2" t="inlineStr"><is><t>Column1</t></is></c><c r="C2" t="inlineStr"><is><t>Value</t></is></c></row></sheetData><tableParts count="1"/></worksheet>"#).into_bytes()).unwrap();
    pkg.set_part("xl/tables/table1.xml", format!(r#"<table xmlns="{ns}" ref="B2:C5"><autoFilter ref="B2:C5"/><tableColumns count="2"><tableColumn id="1" name="Column1"/><tableColumn id="2" name="Value"/></tableColumns></table>"#).into_bytes()).unwrap();
    assert_eq!(structural::apply(&mut pkg, 0, refshift::Axis::Row, 1, 1, false).unwrap_err().code, ErrorCode::UnsupportedOperation);
    structural::apply(&mut pkg, 0, refshift::Axis::Column, 2, 1, true).unwrap();
    let doc = sheet::document(pkg.part("xl/tables/table1.xml").unwrap()).unwrap();
    assert_eq!(doc.root_element().attribute("ref"), Some("B2:D5"));
    assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, "autoFilter"))).unwrap().attribute("ref"), Some("B2:D5"));
    let names: Vec<_> = doc.descendants().filter(|n| n.has_tag_name((ns, "tableColumn"))).map(|n| n.attribute("name").unwrap()).collect();
    let inserted = if builtin_formats::korean() { "세로 막대형1" } else { "Column2" };
    assert_eq!(names, ["Column1", inserted, "Value"]);
    assert_eq!(doc.descendants().find(|n| n.has_tag_name((ns, "tableColumns"))).unwrap().attribute("count"), Some("3"));
    let sheet = sheet::document(pkg.part(&part).unwrap()).unwrap();
    assert!(sheet.descendants().any(|n| n.has_tag_name((ns, "c")) && n.attribute("r") == Some("C2") && n.descendants().any(|x| x.text() == Some(inserted))));
    structural::apply(&mut pkg, 0, refshift::Axis::Column, 1, 1, false).unwrap();
    let doc = sheet::document(pkg.part("xl/tables/table1.xml").unwrap()).unwrap();
    let names: Vec<_> = doc.descendants().filter(|n| n.has_tag_name((ns, "tableColumn"))).map(|n| n.attribute("name").unwrap()).collect();
    assert_eq!(names, [inserted, "Value"]);
    assert_eq!(doc.root_element().attribute("ref"), Some("B2:C5"));
    let bytes = pkg.part(&part).unwrap();
    let sheet = sheet::document(bytes).unwrap();
    let row = sheet.descendants().find(|n| n.has_tag_name((ns, "row"))).unwrap();
    let edit = designllm_package::xml::insert_child(bytes, &row.range(), None, r#"<c r="E2"><f>Table1[Value]</f></c>"#).unwrap();
    pkg.set_part(&part, designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
    assert_eq!(structural::apply(&mut pkg, 0, refshift::Axis::Column, 1, 1, false).unwrap_err().code, ErrorCode::UnsupportedOperation);
    let bytes = pkg.part("xl/tables/table1.xml").unwrap();
    let table = sheet::document(bytes).unwrap();
    let column = table.descendants().find(|n| n.has_tag_name((ns, "tableColumn"))).unwrap();
    let edit = designllm_package::xml::insert_child(bytes, &column.range(), None, "<calculatedColumnFormula>A3</calculatedColumnFormula>").unwrap();
    pkg.set_part("xl/tables/table1.xml", designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap()).unwrap();
    assert_eq!(structural::apply(&mut pkg, 0, refshift::Axis::Row, 0, 1, true).unwrap_err().code, ErrorCode::UnsupportedOperation);
}

#[test]
fn structural_deletion_refuses_removing_all_table_data_or_columns() {
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    for (table_ref, extra, axis, at, count) in [
        ("L1:M5", "", refshift::Axis::Row, 1, 5),
        ("L1:M5", "", refshift::Axis::Row, 0, 5),
        ("L1:M5", "", refshift::Axis::Column, 11, 2),
        ("L1:M5", " totalsRowCount=\"1\"", refshift::Axis::Row, 1, 3),
        ("L1:M5", " headerRowCount=\"0\"", refshift::Axis::Row, 0, 5),
    ] {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let relationship = opc::Relationship { id: "rId1".into(), rel_type: format!("{}/table", opc::NS_OFFICE_RELATIONSHIPS), target: "../tables/table1.xml".into(), external: false };
        pkg.set_part(&opc::rels_part_for(&part), opc::rels_to_xml(&[relationship])).unwrap();
        let worksheet = format!(r#"<worksheet xmlns="{ns}"><sheetData/><tableParts count="1"/></worksheet>"#);
        let table = format!(r#"<table xmlns="{ns}" name="Tbl" displayName="Tbl" ref="{table_ref}"{extra}><tableColumns count="2"><tableColumn id="1" name="A"/><tableColumn id="2" name="B"/></tableColumns></table>"#);
        pkg.set_part(&part, worksheet.as_bytes().to_vec()).unwrap();
        pkg.set_part("xl/tables/table1.xml", table.as_bytes().to_vec()).unwrap();
        let error = structural::apply(&mut pkg, 0, axis, at, count, false).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert_eq!(error.message, "deleting every data row of table Tbl is not supported; Excel keeps one empty row");
        assert_eq!(pkg.part(&part).unwrap(), worksheet.as_bytes());
        assert_eq!(pkg.part("xl/tables/table1.xml").unwrap(), table.as_bytes());
        structural::apply(&mut pkg, 0, refshift::Axis::Row, 2, 1, false).unwrap();
        let doc = sheet::document(pkg.part("xl/tables/table1.xml").unwrap()).unwrap();
        assert_eq!(doc.root_element().attribute("ref"), Some("L1:M4"));
    }
}

#[test]
fn structural_delete_updates_formula_through_engine() {
    let assets=TestAssets::default();
    let ctx=EngineContext { assets:&assets, renderer:&NoRenderer };
    let mut artifact=WorkbookEngine.create(&CreateRequest { kind:ArtifactKind::Xlsx,title:"Test".into(),size:None,template:None },&ctx).unwrap();
    let ops=[Operation::SetText { node_id:"1!B2".into(),text:"2".into() },Operation::SetText { node_id:"1!A1".into(),text:"=SUM(B2:B6)".into() }];
    artifact=WorkbookEngine.prepare_change(&artifact,&ops,&ctx).unwrap().artifact;
    let op=Operation::EditOfficeObject { object_id:"1".into(),edit:OfficeEdit::DeleteRows { row:1,count:5 } };
    artifact=WorkbookEngine.prepare_change(&artifact,&[op],&ctx).unwrap().artifact;
    assert_eq!(sheets(&artifact).unwrap()[0].cells["A1"].input,"=SUM(#REF!)");
}

#[test]
fn aggregate_formula_and_clear_contents_round_trip() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [Operation::SetText { node_id: "1!B2".into(), text: "2".into() }, Operation::SetText { node_id: "1!B3".into(), text: "3".into() }, Operation::SetText { node_id: "1!B4".into(), text: "=SUM(B2:B3)".into() }];
    artifact = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    assert_eq!(sheets(&artifact).unwrap()[0].cells["B4"].input, "=SUM(B2:B3)");
    artifact = WorkbookEngine.prepare_change(&artifact, &[Operation::SetText { node_id: "1!B2".into(), text: String::new() }], &ctx).unwrap().artifact;
    let ws = &sheets(&artifact).unwrap()[0];
    assert!(ws.cells.get("B2").is_none_or(|c| c.input.is_empty()));
    assert_eq!(ws.cells["B3"].input, "3");
}

#[test]
fn clearing_a_styled_cell_keeps_its_format_and_makes_it_blank_for_formulas() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [
        Operation::SetText { node_id: "1!A1".into(), text: "7".into() },
        Operation::SetText { node_id: "1!B1".into(), text: "=COUNT(A1)".into() },
        Operation::SetStyle { node_ids: vec!["1!A1".into()], patch: StylePatch { bold: Some(true), ..Default::default() } },
    ];
    artifact = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    artifact = WorkbookEngine.prepare_change(&artifact, &[Operation::SetText { node_id: "1!A1".into(), text: String::new() }], &ctx).unwrap().artifact;
    let ws = &sheets(&artifact).unwrap()[0];
    assert!(ws.cells["A1"].input.is_empty());
    assert!(ws.cells["A1"].bold);
    assert_eq!(ws.cells["B1"].display, "0");
}

#[test]
fn clear_cells_preserves_only_requested_parts() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut original = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    original = WorkbookEngine.prepare_change(&original, &[
        Operation::SetText { node_id: "1!A1".into(), text: "42".into() },
        Operation::SetStyle { node_ids: vec!["1!A1".into()], patch: StylePatch { bold: Some(true), ..Default::default() } },
    ], &ctx).unwrap().artifact;
    for what in [ClearCellsWhat::All, ClearCellsWhat::Formats, ClearCellsWhat::Contents] {
        let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::ClearCells { range: "A1".into(), what } };
        let result = WorkbookEngine.prepare_change(&original, &[op], &ctx).unwrap().artifact;
        let ws = &sheets(&result).unwrap()[0];
        let cell = ws.cells.get("A1");
        assert_eq!(cell.is_some_and(|c| c.input == "42"), what == ClearCellsWhat::Formats);
        assert_eq!(cell.is_some_and(|c| c.bold), what == ClearCellsWhat::Contents);
    }
}

#[test]
fn sort_moves_rows_stably_and_rebases_formulas() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let inputs = [("A1", "2"), ("B1", "=C1+$C$1"), ("A2", "1"), ("B2", "first"), ("A3", "1"), ("B3", "second"), ("A4", "text"), ("B5", "blank")];
    let ops: Vec<_> = inputs.into_iter().map(|(addr, value)| Operation::SetText { node_id: format!("1!{addr}"), text: value.into() }).collect();
    artifact = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SortRange { range: "A1:B5".into(), key_column: 1, descending: false, header: false } };
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap().artifact;
    let ws = &sheets(&result).unwrap()[0];
    assert_eq!(ws.cells["B1"].input, "first");
    assert_eq!(ws.cells["B2"].input, "second");
    assert_eq!(ws.cells["B3"].input, "=C3+$C$1");
    assert_eq!(ws.cells["B5"].input, "blank");
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SortRange { range: "A1:B5".into(), key_column: 1, descending: true, header: false } };
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap().artifact;
    let ws = &sheets(&result).unwrap()[0];
    // Excel 16 (COM): descending puts text first (the "text" row), then numbers from high to low, and blanks last.
    assert_eq!(ws.cells.get("B1").map_or("", |cell| cell.input.as_str()), "");
    assert_eq!(ws.cells["B2"].input, "=C2+$C$1");
    assert_eq!(ws.cells["B3"].input, "first");
    assert_eq!(ws.cells["B4"].input, "second");
    assert_eq!(ws.cells["B5"].input, "blank");
}

#[test]
fn sort_header_stays_in_place_and_formulas_move_with_rows() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [("A1", "Heading"), ("A2", "2"), ("A3", "1"), ("B2", "=C2+$C$1")].into_iter().map(|(cell, text)| Operation::SetText { node_id: format!("1!{cell}"), text: text.into() }).collect::<Vec<_>>();
    let artifact = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::SortRange { range: "A1:B3".into(), key_column: 1, descending: false, header: true } };
    let result = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap().artifact;
    let ws = &sheets(&result).unwrap()[0];
    assert_eq!(ws.cells["A1"].input, "Heading");
    assert_eq!(ws.cells["A2"].input, "1");
    assert_eq!(ws.cells["B3"].input, "=C3+$C$1");
}

#[test]
fn unrelated_merge_does_not_block_copy_or_sort() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Merge { row: 8, column: 0, row_span: 1, column_span: 2 }).unwrap();
    let bytes = sheet::set_cell(&pkg, &part, "A1", 1, 1, "2").unwrap();
    pkg.set_part(&part, bytes).unwrap();
    copy_range::apply(&mut pkg, 0, "A1", "B1", Some(CopyMode::All)).unwrap();
    sort::apply(&mut pkg, &part, 0, ((1, 1), (2, 2)), 1, false, false).unwrap();
    assert!(copy_range::apply(&mut pkg, 0, "A1", "A9", Some(CopyMode::All)).is_err());
}

#[test]
fn inserted_rows_and_columns_inherit_adjacent_cell_styles() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    style::format(&mut pkg, &part, style::target("1!A1").unwrap().1, Some("#,##0.00"), None).unwrap();
    sheet::edit_dimensions(&mut pkg, &part, &OfficeEdit::RowHeight { row: 0, height: 24.0 }).unwrap();
    structural::apply(&mut pkg, 0, refshift::Axis::Row, 1, 1, true).unwrap();
    structural::apply(&mut pkg, 0, refshift::Axis::Column, 1, 1, true).unwrap();
    let ws = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    assert_eq!(ws[0].cells["A2"].number_format, "#,##0.00");
    assert_eq!(ws[0].cells["B1"].number_format, "#,##0.00");
    assert_eq!(ws[0].row_heights["2"], 24.0);
}

#[test]
fn top_border_replaces_the_opposite_edge_with_its_line() {
    // Excel (x1f_sum_borders, border_medium_above [top]): the neighbour's bottom takes the new thin line.
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    style::borders(&mut pkg, &part, style::target("1!A1").unwrap().1, BorderPreset::ThickOutside, None).unwrap();
    style::borders(&mut pkg, &part, style::target("1!A2").unwrap().1, BorderPreset::Top, None).unwrap();
    let sheet_xml = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let styles_xml = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    let cell = sheet_xml.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("A1")).unwrap();
    let index: usize = cell.attribute("s").unwrap().parse().unwrap();
    let xf = sheet::child(styles_xml.root_element(), "cellXfs").unwrap().children().filter(|n| n.is_element()).nth(index).unwrap();
    let index: usize = xf.attribute("borderId").unwrap().parse().unwrap();
    let border = sheet::child(styles_xml.root_element(), "borders").unwrap().children().filter(|n| n.is_element()).nth(index).unwrap();
    assert_eq!(sheet::child(border, "bottom").unwrap().attribute("style"), Some("thin"));
}

#[test]
fn border_presets_keep_other_edges_and_set_perimeter() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let bounds = style::target("1!A1:B2").unwrap().1;
    style::borders(&mut pkg, &part, bounds, BorderPreset::All, Some("#123456")).unwrap();
    style::borders(&mut pkg, &part, bounds, BorderPreset::ThickOutside, None).unwrap();
    let sheet_xml = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let style_xml = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    let styles = style_xml.root_element();
    for (address, expected) in [("A1", [("left", "thick"), ("top", "thick"), ("right", "thin"), ("bottom", "thin")]), ("B2", [("left", "thin"), ("top", "thin"), ("right", "thick"), ("bottom", "thick")])] {
        let cell = sheet_xml.descendants().find(|n| n.is_element() && n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
        let index: usize = cell.attribute("s").unwrap().parse().unwrap();
        let xf = sheet::child(styles, "cellXfs").unwrap().children().filter(|n| n.is_element()).nth(index).unwrap();
        let border: usize = xf.attribute("borderId").unwrap().parse().unwrap();
        let border = sheet::child(styles, "borders").unwrap().children().filter(|n| n.is_element()).nth(border).unwrap();
        for (side, expected_style) in expected { assert_eq!(sheet::child(border, side).unwrap().attribute("style"), Some(expected_style)); }
    }
}

#[test]
fn copy_range_modes_tile_and_survive_save_reopen() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut original = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [
        Operation::SetText { node_id: "1!C1".into(), text: "4".into() },
        Operation::SetText { node_id: "1!D1".into(), text: "3".into() },
        Operation::SetText { node_id: "1!A1".into(), text: "=C1+$D$1".into() },
        Operation::SetText { node_id: "1!B1".into(), text: "99".into() },
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CellFormat { range: "B1".into(), number_format: Some("0.0".into()), wrap_text: None } },
        Operation::SetStyle { node_ids: vec!["1!A1".into()], patch: StylePatch { bold: Some(true), ..Default::default() } },
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CellFormat { range: "A1".into(), number_format: Some("0.00".into()), wrap_text: None } },
    ];
    original = WorkbookEngine.prepare_change(&original, &ops, &ctx).unwrap().artifact;
    for (mode, expected_input, bold, format) in [
        (CopyMode::All, "=D1+$D$1", true, "0.00"),
        (CopyMode::Values, "7", false, "0.0"),
        (CopyMode::Formats, "99", true, "0.00"),
    ] {
        let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CopyRange { from: "A1".into(), to: "B1".into(), mode } };
        let result = WorkbookEngine.prepare_change(&original, &[op], &ctx).unwrap().artifact;
        let saved = WorkbookEngine.encode_native(&result, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "Reopened".into(), asset }, &ctx).unwrap();
        let cell = &sheets(&reopened).unwrap()[0].cells["B1"];
        assert_eq!(cell.input, expected_input, "{mode:?}");
        assert_eq!(cell.bold, bold, "{mode:?}");
        assert_eq!(cell.number_format, format, "{mode:?}");
    }
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CopyRange { from: "C1:D1".into(), to: "A2:D3".into(), mode: CopyMode::All } };
    let result = WorkbookEngine.prepare_change(&original, &[op], &ctx).unwrap().artifact;
    let cells = &sheets(&result).unwrap()[0].cells;
    for (addr, value) in [("A2", "4"), ("B2", "3"), ("C2", "4"), ("D3", "3")] { assert_eq!(cells[addr].input, value); }
    let op: Operation = serde_json::from_value(json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"copy_range", "from":"A1", "to":"B1"}})).unwrap();
    assert!(matches!(op, Operation::EditOfficeObject { edit: OfficeEdit::CopyRange { mode: CopyMode::All, .. }, .. }));
    assert_eq!(op.intent(), Intent::Content);
}

#[test]
fn move_range_updates_references_across_sheets_and_survives_reopen() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Other").unwrap();
    let bytes = pkg.encode().unwrap();
    let asset = assets.put(&bytes, MIME).unwrap();
    let original = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "Test".into(), asset }, &ctx).unwrap();
    let inputs = [("1!A1", "2"), ("1!A2", "=D1"), ("1!D1", "3"), ("1!E1", "=SUM(A1:A2)"), ("1!E2", "=SUM(A1:A3)"), ("2!A1", "=SUM(Sheet1!$A$1:$A$2)")];
    let ops: Vec<_> = inputs.into_iter().map(|(node_id, text)| Operation::SetText { node_id: node_id.into(), text: text.into() }).collect();
    let original = WorkbookEngine.prepare_change(&original, &ops, &ctx).unwrap().artifact;
    let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::MoveRange { from: "A1:A2".into(), to: "C1".into() } };
    assert_eq!(op.intent(), Intent::Content);
    let result = WorkbookEngine.prepare_change(&original, &[op], &ctx).unwrap().artifact;
    let saved = WorkbookEngine.encode_native(&result, &ctx).unwrap();
    let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
    let reopened = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "Reopened".into(), asset }, &ctx).unwrap();
    let sheets = sheets(&reopened).unwrap();
    let cells = &sheets[0].cells;
    assert!(cells.get("A1").is_none_or(|c| c.input.is_empty()));
    assert!(cells.get("A2").is_none_or(|c| c.input.is_empty()));
    assert_eq!(cells["C1"].input, "2");
    assert_eq!(cells["C2"].input, "=D1");
    assert_eq!(cells["E1"].input, "=SUM(C1:C2)");
    assert_eq!(cells["E2"].input, "=SUM(A1:A3)");
    assert_eq!(sheets[1].cells["A1"].input, "=SUM(Sheet1!$C$1:$C$2)");
}

#[test]
fn overlapping_move_uses_original_cells_and_clears_vacated_styles() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let original = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [
        Operation::SetText { node_id: "1!A1".into(), text: "1".into() },
        Operation::SetText { node_id: "1!A2".into(), text: "2".into() },
        Operation::SetStyle { node_ids: vec!["1!A1".into()], patch: StylePatch { bold: Some(true), ..Default::default() } },
    ];
    let original = WorkbookEngine.prepare_change(&original, &ops, &ctx).unwrap().artifact;
    let edit = OfficeEdit::MoveRange { from: "A1:A2".into(), to: "A2".into() };
    let result = WorkbookEngine.prepare_change(&original, &[Operation::EditOfficeObject { object_id: "1".into(), edit }], &ctx).unwrap().artifact;
    let cells = &sheets(&result).unwrap()[0].cells;
    assert!(cells.get("A1").is_none_or(|c| c.input.is_empty() && !c.bold));
    assert_eq!(cells["A2"].input, "1");
    assert!(cells["A2"].bold);
    assert_eq!(cells["A3"].input, "2");
}

#[test]
fn copy_values_keeps_error_types_and_overlapping_copy_uses_original_cells() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let original = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let inputs = [("A1", "1"), ("A2", "2"), ("C1", "=1/0")];
    let ops: Vec<_> = inputs.into_iter().map(|(addr, text)| Operation::SetText { node_id: format!("1!{addr}"), text: text.into() }).collect();
    let original = WorkbookEngine.prepare_change(&original, &ops, &ctx).unwrap().artifact;
    let ops = [
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CopyRange { from: "A1:A2".into(), to: "A2".into(), mode: CopyMode::All } },
        Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CopyRange { from: "C1".into(), to: "D1".into(), mode: CopyMode::Values } },
    ];
    let result = WorkbookEngine.prepare_change(&original, &ops, &ctx).unwrap().artifact;
    let cells = &sheets(&result).unwrap()[0].cells;
    assert_eq!(cells["A2"].input, "1");
    assert_eq!(cells["A3"].input, "2");
    assert_eq!(cells["D1"].value_kind.as_deref(), Some("error"));
    assert_eq!(cells["D1"].display, "#DIV/0!");
}

#[test]
fn copying_formats_to_empty_rows_creates_valid_sheet() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    copy_range::apply(&mut pkg, 0, "A1", "B2:C3", Some(CopyMode::Formats)).unwrap();
    let bytes = pkg.encode().unwrap();
    let reopened = Package::open(&bytes).unwrap();
    let sheets = view(&read_model(&bytes).unwrap(), &reopened).unwrap();
    for addr in ["B2", "C2", "B3", "C3"] { assert!(sheets[0].cells[addr].input.is_empty()); }
}

#[test]
fn copies_formulas_with_inherited_worksheet_namespaces() {
    for prefix in ["", "x:"] {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let namespace = if prefix.is_empty() { "xmlns" } else { "xmlns:x" };
        let xml = format!("<{prefix}worksheet {namespace}=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><{prefix}sheetData><{prefix}row r=\"1\"><{prefix}c r=\"A1\"><{prefix}f>C1+$D$1</{prefix}f><{prefix}v>7</{prefix}v></{prefix}c></{prefix}row></{prefix}sheetData></{prefix}worksheet>");
        pkg.set_part(&part, xml.into_bytes()).unwrap();
        copy_range::apply(&mut pkg, 0, "A1", "B1", Some(CopyMode::All)).unwrap();
        let bytes = pkg.part(&part).unwrap();
        let doc = sheet::document(bytes).unwrap();
        let cell = doc.descendants().find(|n| n.attribute("r") == Some("B1")).unwrap();
        assert_eq!(sheet::child(cell, "f").unwrap().text(), Some("D1+$D$1"));
    }
}

fn xml_style_edge(pkg: &Package, part: &str, address: &str, side: &str) -> String {
    let sheet_xml = sheet::document(pkg.part(part).unwrap()).unwrap();
    let style_xml = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    let styles = style_xml.root_element();
    let index: usize = sheet_xml.descendants().find(|n| n.is_element() && n.tag_name().name() == "c" && n.attribute("r") == Some(address))
        .and_then(|n| n.attribute("s")).map_or(0, |s| s.parse().unwrap());
    let xf = sheet::child(styles, "cellXfs").unwrap().children().filter(|n| n.is_element()).nth(index).unwrap();
    let border: usize = xf.attribute("borderId").unwrap_or("0").parse().unwrap();
    let border = sheet::child(styles, "borders").unwrap().children().filter(|n| n.is_element()).nth(border).unwrap();
    sheet::child(border, side).and_then(|n| n.attribute("style")).unwrap_or("none").to_owned()
}

fn xml_row(pkg: &Package, part: &str, row: i32) -> String {
    let sheet_xml = sheet::document(pkg.part(part).unwrap()).unwrap();
    let key = row.to_string();
    sheet_xml.descendants().find(|n| n.is_element() && n.tag_name().name() == "row" && n.attribute("r") == Some(key.as_str()))
        .map(|n| n.attributes().map(|a| format!("{}=\"{}\"", a.name(), a.value())).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

fn merge_refs(pkg: &Package, part: &str) -> String {
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "mergeCell").map(|n| n.attribute("ref").unwrap()).collect::<Vec<_>>().join(",")
}

#[test]
fn heavy_shared_edges_follow_excel_range_and_single_side_rules() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let bounds = style::target("1!B7:C8").unwrap().1;
    style::borders(&mut pkg, &part, bounds, BorderPreset::ThickOutside, None).unwrap();
    assert_eq!(xml_style_edge(&pkg, &part, "B6", "bottom"), "thick");
    assert_eq!(xml_style_edge(&pkg, &part, "A7", "right"), "thick");
    // Range preset: the existing thick shared line stays, the empty interior line becomes thin.
    style::borders(&mut pkg, &part, bounds, BorderPreset::All, None).unwrap();
    assert_eq!(xml_style_edge(&pkg, &part, "B6", "bottom"), "thick");
    assert_eq!(xml_style_edge(&pkg, &part, "B7", "bottom"), "thin");
    // Single-side preset: replaces the shared line on both cells.
    style::borders(&mut pkg, &part, bounds, BorderPreset::Top, None).unwrap();
    assert_eq!(xml_style_edge(&pkg, &part, "B6", "bottom"), "thin");
    assert_eq!(xml_style_edge(&pkg, &part, "B7", "top"), "thin");
}

#[test]
fn thick_outside_sets_row_marks_and_automatic_height() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    style::borders(&mut pkg, &part, style::target("1!A2:B3").unwrap().1, BorderPreset::ThickOutside, None).unwrap();
    // A blank sheet's rows are 15 pt; a thick line raises the automatic height by 0.5 pt (base workbook: 17 -> 17.5).
    let row2 = xml_row(&pkg, &part, 2);
    assert!(row2.contains("thickTop=\"1\"") && row2.contains("ht=\"15.5\""), "{row2}");
    assert!(xml_row(&pkg, &part, 3).contains("thickBot=\"1\""));
    assert!(xml_row(&pkg, &part, 4).contains("thickTop=\"1\""));
    assert!(xml_row(&pkg, &part, 1).contains("thickBot=\"1\""));
    assert!(!xml_row(&pkg, &part, 5).contains("thick"));
}

#[test]
fn number_formats_store_the_codes_excel_writes() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let accounting = "_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-";
    style::format(&mut pkg, &part, style::target("1!A1").unwrap().1, Some(accounting), None).unwrap();
    style::format(&mut pkg, &part, style::target("1!A2").unwrap().1, Some("₩#,##0"), None).unwrap();
    let style_xml = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
    let codes: Vec<&str> = style_xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "numFmt").filter_map(|n| n.attribute("formatCode")).collect();
    assert!(codes.contains(&accounting), "{codes:?}");
    assert!(codes.contains(&"\"₩\"#,##0"), "{codes:?}");
}

#[test]
fn sort_moves_full_width_merged_bands_and_refuses_a_partial_merge() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (addr, row, text) in [("A2", 2, "c"), ("A3", 3, "a"), ("A4", 4, "b")] {
        let bytes = sheet::set_cell(&pkg, &part, addr, row, 1, text).unwrap();
        pkg.set_part(&part, bytes).unwrap();
    }
    for row in 1..=3 {
        sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Merge { row, column: 0, row_span: 1, column_span: 2 }).unwrap();
    }
    sort::apply(&mut pkg, &part, 0, ((2, 1), (4, 2)), 1, false, false).unwrap();
    let saved = pkg.encode().unwrap();
    let sheets = view(&read_model(&saved).unwrap(), &Package::open(&saved).unwrap()).unwrap();
    assert_eq!(sheets[0].cells["A2"].display, "a");
    assert_eq!(sheets[0].cells["A4"].display, "c");
    assert_eq!(merge_refs(&pkg, &part), "A2:B2,A3:B3,A4:B4");

    let mut partial = Package::open(&blank().unwrap()).unwrap();
    let part2 = sheet::parts(&partial).unwrap().remove(0);
    sheet::edit_merge(&mut partial, &part2, &OfficeEdit::Merge { row: 1, column: 0, row_span: 1, column_span: 2 }).unwrap();
    assert!(sort::apply(&mut partial, &part2, 0, ((2, 1), (4, 2)), 1, false, false).is_err());
}

#[test]
fn copy_replicates_merges_inside_the_source_and_refuses_a_partly_covered_destination() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let bytes = sheet::set_cell(&pkg, &part, "A1", 1, 1, "x").unwrap();
    pkg.set_part(&part, bytes).unwrap();
    sheet::edit_merge(&mut pkg, &part, &OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 }).unwrap();
    copy_range::apply(&mut pkg, 0, "A1:B1", "D1", Some(CopyMode::All)).unwrap();
    assert_eq!(merge_refs(&pkg, &part), "A1:B1,D1:E1");
    assert!(copy_range::apply(&mut pkg, 0, "A1:B1", "E1", Some(CopyMode::All)).is_err());
}

#[test]
fn inserted_column_copies_the_neighbour_width_attribute_exactly() {
    // Widths are stored on a 1/256 grid. The inherited width goes through the padding round trip, which must not
    // drop a grid step for any neighbour width.
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let mut drifted = Vec::new();
    for k in (1_280..65_280).step_by(173) {
        let width = format!("{}", f64::from(k) / 256.0);
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        pkg.set_part(&part, format!(r#"<worksheet xmlns="{ns}"><sheetViews/><sheetFormatPr defaultRowHeight="15"/><cols><col min="1" max="1" width="{width}" customWidth="1"/></cols><sheetData/><pageMargins/></worksheet>"#).into_bytes()).unwrap();
        structural::apply(&mut pkg, 0, refshift::Axis::Column, 1, 1, true).unwrap();
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let inserted = doc.descendants().find(|n| n.has_tag_name((ns, "col")) && n.attribute("min") == Some("2")).unwrap();
        if inserted.attribute("width") != Some(width.as_str()) { drifted.push((k, inserted.attribute("width").map(str::to_owned))); }
    }
    assert!(drifted.is_empty(), "{drifted:?}");
}

// ---- X1-G: cell insert and delete, indent, double underline, row autofit ----

const SHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A worksheet part holding `cells` as (address, text, is_formula). Rows and columns are written in order.
fn sheet_of(cells: &[(&str, &str, bool)]) -> (Package, String) {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let mut sorted: Vec<(i32, i32, &str, &str, bool)> = cells.iter().map(|(a, t, f)| {
        let (r, c) = sheet::coordinate(a).unwrap();
        (r, c, *a, *t, *f)
    }).collect();
    sorted.sort();
    let mut data = String::new();
    let mut current = None;
    for (r, _, addr, text, formula) in &sorted {
        if current != Some(*r) {
            if current.is_some() { data.push_str("</row>"); }
            data.push_str(&format!(r#"<row r="{r}">"#));
            current = Some(*r);
        }
        if *formula {
            data.push_str(&format!(r#"<c r="{addr}"><f>{text}</f></c>"#));
        } else {
            data.push_str(&format!(r#"<c r="{addr}"><v>{text}</v></c>"#));
        }
    }
    if current.is_some() { data.push_str("</row>"); }
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{SHEET_NS}"><sheetFormatPr defaultRowHeight="17"/><sheetData>{data}</sheetData></worksheet>"#).into_bytes()).unwrap();
    (pkg, part)
}

/// Address → `=formula` or stored value, for every cell that has content.
fn cells_of(pkg: &Package, part: &str) -> BTreeMap<String, String> {
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    let mut out = BTreeMap::new();
    for c in doc.descendants().filter(|n| n.has_tag_name((SHEET_NS, "c"))) {
        let addr = c.attribute("r").unwrap().to_string();
        if let Some(f) = c.children().find(|n| n.has_tag_name((SHEET_NS, "f"))) {
            out.insert(addr, format!("={}", f.text().unwrap_or("")));
        } else if let Some(v) = c.children().find(|n| n.has_tag_name((SHEET_NS, "v"))) {
            out.insert(addr, v.text().unwrap_or("").to_string());
        }
    }
    out
}

/// x1f_exp layout: A1:A5 = 1..5, B1:B5 = 10..50, C1:C5 = 100..500, E1 =SUM(B1:B5), E2 =B2, E3 =C2+B3, E4 =B1:B2, E5 =C4.
fn excel_insert_delete_sheet() -> (Package, String) {
    let mut cells: Vec<(String, String, bool)> = Vec::new();
    for i in 1..=5 {
        cells.push((format!("A{i}"), i.to_string(), false));
        cells.push((format!("B{i}"), (i * 10).to_string(), false));
        cells.push((format!("C{i}"), (i * 100).to_string(), false));
    }
    for (a, f) in [("E1", "SUM(B1:B5)"), ("E2", "B2"), ("E3", "C2+B3"), ("E4", "B1:B2"), ("E5", "C4")] {
        cells.push((a.to_string(), f.to_string(), true));
    }
    let refs: Vec<(&str, &str, bool)> = cells.iter().map(|(a, t, f)| (a.as_str(), t.as_str(), *f)).collect();
    sheet_of(&refs)
}

fn expected(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, v)| (a.to_string(), v.to_string())).collect()
}

fn run_band(pkg: &mut Package, op: cellband::Op, range: &str) -> DltResult<BTreeSet<String>> {
    cellband::apply(pkg, 0, cellband::Band::new(range, op)?)
}

#[test]
fn insert_down_follows_excel_for_cells_and_references() {
    // x1f_exp I1: insert cells down over B2:B3.
    let (mut pkg, part) = excel_insert_delete_sheet();
    run_band(&mut pkg, cellband::Op::InsertDown, "B2:B3").unwrap();
    assert_eq!(cells_of(&pkg, &part), expected(&[
        ("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4"), ("A5", "5"),
        ("B1", "10"), ("B4", "20"), ("B5", "30"), ("B6", "40"), ("B7", "50"),
        ("C1", "100"), ("C2", "200"), ("C3", "300"), ("C4", "400"), ("C5", "500"),
        ("E1", "=SUM(B1:B7)"), ("E2", "=B4"), ("E3", "=C2+B5"), ("E4", "=B1:B4"), ("E5", "=C4"),
    ]));
}

#[test]
fn insert_right_moves_only_the_block_rows_and_keeps_a_range_that_only_meets_the_block() {
    // x1f_exp I2: insert cells right over B2:C2. The moved E2 formula (=B2) goes to G2 as =D2.
    let (mut pkg, part) = excel_insert_delete_sheet();
    run_band(&mut pkg, cellband::Op::InsertRight, "B2:C2").unwrap();
    let got = cells_of(&pkg, &part);
    assert_eq!(got, expected(&[
        ("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4"), ("A5", "5"),
        ("B1", "10"), ("B3", "30"), ("B4", "40"), ("B5", "50"),
        ("C1", "100"), ("C3", "300"), ("C4", "400"), ("C5", "500"),
        ("D2", "20"), ("E2", "200"),
        ("E1", "=SUM(B1:B5)"), ("E3", "=E2+B3"), ("E4", "=B1:B2"), ("E5", "=C4"), ("G2", "=D2"),
    ]));
}

#[test]
fn delete_up_shrinks_ranges_and_makes_a_single_reference_ref_error() {
    // x1f_exp I3: delete cells up over B2:B3.
    let (mut pkg, part) = excel_insert_delete_sheet();
    run_band(&mut pkg, cellband::Op::DeleteUp, "B2:B3").unwrap();
    assert_eq!(cells_of(&pkg, &part), expected(&[
        ("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4"), ("A5", "5"),
        ("B1", "10"), ("B2", "40"), ("B3", "50"),
        ("C1", "100"), ("C2", "200"), ("C3", "300"), ("C4", "400"), ("C5", "500"),
        ("E1", "=SUM(B1:B3)"), ("E2", "=#REF!"), ("E3", "=C2+#REF!"), ("E4", "=B1:B1"), ("E5", "=C4"),
    ]));
}

#[test]
fn delete_left_keeps_a_range_with_a_hole_and_shrinks_one_cut_at_its_end() {
    // x1f_exp I4: delete cells left over B2:C2. E2 (=B2) moves to C2 and becomes #REF!.
    let (mut pkg, part) = excel_insert_delete_sheet();
    run_band(&mut pkg, cellband::Op::DeleteLeft, "B2:C2").unwrap();
    assert_eq!(cells_of(&pkg, &part), expected(&[
        ("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4"), ("A5", "5"),
        ("B1", "10"), ("B3", "30"), ("B4", "40"), ("B5", "50"),
        ("C1", "100"), ("C2", "=#REF!"), ("C3", "300"), ("C4", "400"), ("C5", "500"),
        ("E1", "=SUM(B1:B5)"), ("E3", "=#REF!+B3"), ("E4", "=B1:B1"), ("E5", "=C4"),
    ]));
}

#[test]
fn cell_insert_refuses_a_merge_it_would_split_and_keeps_custom_row_heights() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{SHEET_NS}"><sheetFormatPr defaultRowHeight="17"/><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="2" ht="30" customHeight="1"><c r="B2"><v>2</v></c></row><row r="3"><c r="A3"><v>3</v></c><c r="B3"><v>4</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A3:B3"/></mergeCells></worksheet>"#).into_bytes()).unwrap();
    let saved = pkg.encode().unwrap();
    // A3:B3 meets the moved part of a cell insert at B3 (column B from row 3 on), so the merge would split.
    assert!(run_band(&mut Package::open(&saved).unwrap(), cellband::Op::InsertRight, "B3").is_err());
    // Insert down at C1 meets no merge; cell inserts never change row heights.
    let mut pkg2 = Package::open(&saved).unwrap();
    run_band(&mut pkg2, cellband::Op::InsertDown, "C1:C1").unwrap();
    let doc = sheet::document(pkg2.part(&part).unwrap()).unwrap();
    let row2 = doc.descendants().find(|n| n.has_tag_name((SHEET_NS, "row")) && n.attribute("r") == Some("2")).unwrap();
    assert_eq!((row2.attribute("ht"), row2.attribute("customHeight")), (Some("30"), Some("1")));
    assert_eq!(doc.descendants().find(|n| n.has_tag_name((SHEET_NS, "mergeCell"))).unwrap().attribute("ref"), Some("A3:B3"));
}

#[test]
fn font_size_change_auto_fits_the_row_to_excel_heights() {
    // FT06/FT07/FT08 heights measured with Excel in 맑은 고딕: 14 pt -> 21, 12 pt -> 17.5, 72 pt -> 101.5. Floor is the sheet default (17).
    let (mut pkg, part) = sheet_of(&[("A2", "a", false), ("B3", "b", false), ("A4", "c", false)]);
    let xml = String::from_utf8(pkg.part(&part).unwrap().to_vec()).unwrap()
        .replace(r#"<row r="4">"#, r#"<row r="4" ht="30" customHeight="1">"#);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    let rect = style::target("1!A2:B3").unwrap().1;
    style::apply(&mut pkg, &part, rect, &StylePatch { font_family: Some("맑은 고딕".into()), ..Default::default() }).unwrap();
    let heights = |pkg: &Package| -> Vec<(String, Option<String>)> {
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        doc.descendants().filter(|n| n.has_tag_name((SHEET_NS, "row"))).map(|n| (n.attribute("r").unwrap().to_string(), n.attribute("ht").map(str::to_owned))).collect()
    };
    for (size, want) in [(14, "21"), (12, "17.5"), (72, "101.5")] {
        style::apply(&mut pkg, &part, rect, &StylePatch { font_size: Some(size * EMU_PER_PT), ..Default::default() }).unwrap();
        autofit::fit_rows(&mut pkg, &part, (2, 3)).unwrap();
        let got = heights(&pkg);
        assert!(got.contains(&("2".into(), Some(want.into()))), "{size} pt: {got:?}");
        assert!(got.contains(&("3".into(), Some(want.into()))), "{size} pt: {got:?}");
        assert!(got.contains(&("4".into(), Some("30".into()))), "custom row 4 must keep its height: {got:?}");
    }
    style::apply(&mut pkg, &part, rect, &StylePatch { font_size: Some(9 * EMU_PER_PT), ..Default::default() }).unwrap();
    autofit::fit_rows(&mut pkg, &part, (2, 3)).unwrap();
    assert!(heights(&pkg).contains(&("2".into(), Some("17".into()))), "shrink returns to the sheet default height");
}

#[test]
fn indent_steps_and_double_underline_are_written_to_the_style() {
    let (mut pkg, part) = sheet_of(&[("A1", "x", false)]);
    let rect = style::target("1!A1").unwrap().1;
    // (horizontal, indent) of the cell format of A1, read from the styles part.
    let align = |pkg: &Package| -> (Option<String>, Option<String>) {
        let sheet_doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        let s: usize = sheet_doc.descendants().find(|n| n.has_tag_name((SHEET_NS, "c")) && n.attribute("r") == Some("A1")).unwrap().attribute("s").unwrap_or("0").parse().unwrap();
        let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
        let xfs = styles.descendants().find(|n| n.has_tag_name((SHEET_NS, "cellXfs"))).unwrap();
        let xf = xfs.children().filter(|n| n.has_tag_name((SHEET_NS, "xf"))).nth(s).unwrap();
        let a = xf.children().find(|n| n.has_tag_name((SHEET_NS, "alignment")));
        (a.and_then(|a| a.attribute("horizontal")).map(str::to_owned), a.and_then(|a| a.attribute("indent")).map(str::to_owned))
    };
    style::indent(&mut pkg, &part, rect, 1).unwrap();
    assert_eq!(align(&pkg), (Some("left".into()), Some("1".into())));
    style::indent(&mut pkg, &part, rect, 1).unwrap();
    assert_eq!(align(&pkg).1.as_deref(), Some("2"));
    style::indent(&mut pkg, &part, rect, -5).unwrap();
    assert_eq!(align(&pkg).1.as_deref(), Some("0"));
    style::indent(&mut pkg, &part, rect, 1000).unwrap();
    assert_eq!(align(&pkg).1.as_deref(), Some("250"), "indent clamps at 250");
    style::underline(&mut pkg, &part, rect, UnderlineKind::Double).unwrap();
    let styles = String::from_utf8(pkg.part("xl/styles.xml").unwrap().to_vec()).unwrap();
    assert!(styles.contains(r#"val="double""#), "{styles}");
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    assert_eq!(sheets[0].cells["A1"].underline_kind.as_deref(), Some("double"));
    style::underline(&mut pkg, &part, rect, UnderlineKind::Single).unwrap();
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    assert_eq!(sheets[0].cells["A1"].underline_kind.as_deref(), Some("single"));
    style::underline(&mut pkg, &part, rect, UnderlineKind::None).unwrap();
    let sheets = view(&read_model(&pkg.encode().unwrap()).unwrap(), &pkg).unwrap();
    assert!(!sheets[0].cells["A1"].underline);
}

#[test]
fn cell_insert_delete_and_indent_run_through_the_engine() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops: Vec<Operation> = [
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"insert_cells","range":"B2:B3","shift":"down"}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"delete_cells","range":"B2:C2","shift":"left"}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"cell_indent","range":"A1:A2","delta":1}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"cell_underline","range":"A1:A2","kind":"double"}}),
    ].into_iter().map(|v| serde_json::from_value(v).unwrap()).collect();
    assert_eq!(ops[2].intent(), Intent::Design);
    assert_eq!(ops[3].intent(), Intent::Design);
    let result = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap();
    let cells = &sheets(&result.artifact).unwrap()[0].cells;
    assert_eq!(cells["A1"].underline_kind.as_deref(), Some("double"));
}

#[test]
fn inserted_cells_take_the_font_and_fill_of_the_cell_they_open_against_but_no_border() {
    let (mut pkg, part) = sheet_of(&[]);
    let plain = r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#;
    let xfs = [plain, plain, plain, plain, plain, r#"<xf numFmtId="0" fontId="1" fillId="0" borderId="1" xfId="0"/>"#, plain, r#"<xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0"/>"#].concat();
    pkg.set_part("xl/styles.xml", format!(r#"<styleSheet xmlns="{SHEET_NS}"><fonts count="3"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font><font><i/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left/><right/><top/><bottom style="thin"/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="8">{xfs}</cellXfs></styleSheet>"#).into_bytes()).unwrap();
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{SHEET_NS}"><sheetData><row r="1"><c r="B1" s="5"><v>1</v></c></row><row r="2"><c r="A2" s="7"><v>2</v></c><c r="B2"><v>3</v></c></row></sheetData></worksheet>"#).into_bytes()).unwrap();
    let saved = pkg.encode().unwrap();
    let style_of = |pkg: &Package, address: &str| -> Option<String> {
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        doc.descendants().find(|n| n.has_tag_name((SHEET_NS, "c")) && n.attribute("r") == Some(address)).and_then(|n| n.attribute("s")).map(str::to_owned)
    };
    // (fontId, borderId) of a cell format.
    let xf_of = |pkg: &Package, index: &str| -> (String, String) {
        let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
        let xfs = styles.descendants().find(|n| n.has_tag_name((SHEET_NS, "cellXfs"))).unwrap();
        let xf = xfs.children().filter(|n| n.has_tag_name((SHEET_NS, "xf"))).nth(index.parse().unwrap()).unwrap();
        (xf.attribute("fontId").unwrap_or("0").to_owned(), xf.attribute("borderId").unwrap_or("0").to_owned())
    };
    // Insert down at B2:B3 opens against B1 (format 5: bold font, thin bottom border). The inserted cells keep the font, lose the border.
    let mut down = Package::open(&saved).unwrap();
    run_band(&mut down, cellband::Op::InsertDown, "B2:B3").unwrap();
    let inserted = style_of(&down, "B2").unwrap();
    assert_eq!(style_of(&down, "B3").as_deref(), Some(inserted.as_str()));
    assert_eq!(xf_of(&down, inserted.as_str()), ("1".into(), "0".into()), "bold font kept, border dropped");
    assert_eq!(xf_of(&down, "5"), ("1".into(), "1".into()), "the source format keeps its border");
    assert_eq!(style_of(&down, "B4"), None, "the moved value keeps no style");
    // Insert right at B2:C2 opens against A2 (format 7: italic font, no border).
    let mut right = Package::open(&saved).unwrap();
    run_band(&mut right, cellband::Op::InsertRight, "B2:C2").unwrap();
    let inserted = style_of(&right, "B2").unwrap();
    assert_eq!(style_of(&right, "C2").as_deref(), Some(inserted.as_str()));
    assert_eq!(xf_of(&right, inserted.as_str()), ("2".into(), "0".into()));
    assert_eq!(style_of(&right, "D2"), None, "the moved value keeps no style");
}

// X5-A: AutoFilter criteria, hidden rows, SUBTOTAL over a filter, reopen, foreign criteria, and freeze selections.

use designllm_contracts::{FilterCondition, FilterCriteria, FilterOperator};

fn new_book(assets: &TestAssets) -> Artifact {
    new_book_of_kind(assets, ArtifactKind::Xlsx)
}

fn new_book_of_kind(assets: &TestAssets, kind: ArtifactKind) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    WorkbookEngine.create(&CreateRequest { kind, title: "Test".into(), size: None, template: None }, &ctx).unwrap()
}

fn apply_ops(artifact: &Artifact, assets: &TestAssets, ops: Vec<Operation>) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    WorkbookEngine.prepare_change(artifact, &ops, &ctx).unwrap().artifact
}

/// Whether the engine refuses `ops` on `artifact`.
fn refused(artifact: &Artifact, assets: &TestAssets, ops: Vec<Operation>) -> bool {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    WorkbookEngine.prepare_change(artifact, &ops, &ctx).is_err()
}

fn set_text(node: &str, text: &str) -> Operation {
    Operation::SetText { node_id: node.into(), text: text.into() }
}

fn sheet_edit(edit: OfficeEdit) -> Operation {
    Operation::EditOfficeObject { object_id: "1".into(), edit }
}

fn greater(value: &str) -> FilterCriteria {
    FilterCriteria::Custom { first: FilterCondition { operator: FilterOperator::GreaterThan, value: value.into() }, second: None, and: false }
}

/// Header row "Name" and "Score", then rows 2 to 6: Ann, Bob, Cy, Dee, Eve with scores 10 to 50.
fn scored_book(assets: &TestAssets) -> Artifact {
    let mut ops = vec![set_text("1!A1", "Name"), set_text("1!B1", "Score")];
    for (i, name) in ["Ann", "Bob", "Cy", "Dee", "Eve"].into_iter().enumerate() {
        ops.push(set_text(&format!("1!A{}", i + 2), name));
        ops.push(set_text(&format!("1!B{}", i + 2), &((i + 1) * 10).to_string()));
    }
    apply_ops(&new_book(assets), assets, ops)
}

fn hidden(artifact: &Artifact) -> Vec<u32> {
    sheets(artifact).unwrap()[0].hidden_rows.iter().copied().collect()
}

fn package_of(artifact: &Artifact, assets: &TestAssets) -> Package {
    Package::open(&assets.read(&native(artifact).unwrap().asset).unwrap()).unwrap()
}

#[test]
fn validation_reports_formula_errors_with_cell_addresses() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let normal = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![set_text("1!A1", "2"), set_text("1!B1", "=A1+1")]);
        assert!(WorkbookEngine.validate(&normal, &ctx).is_empty());
        let errors = apply_ops(&normal, &assets, vec![set_text("1!A2", "=1/0"), set_text("1!B2", "=NONEXISTENT(A1)"), set_text("1!C2", "'#DIV/0!")]);
        let found = WorkbookEngine.validate(&errors, &ctx);
        for (address, value) in [("1!A2", "#DIV/0!"), ("1!B2", "#NAME?")] {
            assert!(found.iter().any(|d| d.node_id.as_deref() == Some(address) && d.message.contains(value)), "missing {address}: {found:?}");
        }
        assert_eq!(found.len(), 2, "{found:?}");
    }
}

#[test]
fn long_special_chain_preserves_independent_saved_results() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut ops = vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!B1", "=AGGREGATE(9,6,A1:A2)"), set_text("1!C2", "=IFERROR(B1,0)"), set_text("1!D1", "1")];
        ops.extend((2..=39).map(|row| set_text(&format!("1!D{row}"), &format!("=AGGREGATE(9,4,D{}:D{})+1", row - 1, row - 1))));
        let artifact = apply_ops(&new_book_of_kind(&assets, kind), &assets, ops);
        let cells = &sheets(&artifact).unwrap()[0].cells;
        for (address, expected) in [("B1", "3"), ("C2", "3"), ("D39", "39")] {
            assert_eq!(cells[address].display, expected, "{address}");
        }
        let pkg = package_of(&artifact, &assets);
        let part = &sheet::parts(&pkg).unwrap()[0];
        let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
        for (address, expected) in [("B1", "3"), ("C2", "3"), ("D39", "39")] {
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
            assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some(expected), "{address}");
        }
    }
}

#[test]
fn incomplete_special_calculation_keeps_saved_caches_and_reports_it() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let base = apply_ops(&new_book(&assets), &assets, vec![set_text("1!A1", "9"), set_text("1!B1", "=IFERROR(A1,7)"), set_text("1!C1", "=B1+1"), set_text("1!D1", "2"), set_text("1!D2", "=D1*2"), set_text("1!E1", "=AGGREGATE(9,6,A1:A1)"), set_text("1!F1", "=E1+1")]);
    let prepared = WorkbookEngine.prepare_change(&base, &[set_text("1!A1", "=AGGREGATE(9,6,A1:A1)+1"), set_text("1!D1", "3")], &ctx).unwrap();
    assert!(prepared.diagnostics.iter().any(|d| d.code == "CALCULATION_INCOMPLETE"));
    let changed = prepared.artifact;
    let pkg = package_of(&changed, &assets);
    let part = &sheet::parts(&pkg).unwrap()[0];
    let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
    for (address, expected) in [("B1", "9"), ("C1", "10"), ("D2", "6"), ("E1", "9"), ("F1", "10")] {
        let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
        assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some(expected), "{address}");
    }
    assert!(WorkbookEngine.validate(&changed, &ctx).iter().any(|d| d.code == "CALCULATION_INCOMPLETE"));
}

#[test]
fn evaluate_steps_keep_special_formulas_and_calculate_their_results() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = apply_ops(&new_book(&assets), &assets, vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!B1", "=AGGREGATE(9,6,A1:A2)")]);
    let request = WorkbookEvaluateStep { sheet: 1, cell: "B1".into(), step: 0, formula: None };
    let first = WorkbookEngine.evaluate_step(&artifact, &ctx, &request).unwrap();
    assert!(first.formula.contains("AGGREGATE"), "{}", first.formula);
    let final_step = WorkbookEngine.evaluate_step(&artifact, &ctx, &WorkbookEvaluateStep { step: first.steps, ..request }).unwrap();
    assert_eq!(final_step.value.as_deref(), Some("3"));
}

#[test]
fn array_cycle_uses_cached_values_and_calculates_independent_cells() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><f t="array" ref="A1:A2">B1:B2+1</f><v>1</v></c><c r="B1"><f>A1</f><v>0</v></c><c r="C1"><f>1+2</f><v>999</v></c></row>
        <row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>2</v></c></row></sheetData></worksheet>"#;
    pkg.set_part(&part, xml.as_bytes().to_vec()).unwrap();
    let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    let actual: Vec<_> = [(1, 1), (2, 1), (1, 2), (1, 3)].into_iter().map(|(r, c)| model.get_formatted_cell_value(0, r, c).unwrap()).collect();
    assert_eq!(actual, ["1", "3", "0", "3"]);
    let assets = TestAssets::default();
    let artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    let edited = edit_fixture(&artifact, &assets, "1!D1", "4");
    let saved = package_of(&edited, &assets);
    let doc = sheet::document(saved.part(&part).unwrap()).unwrap();
    for (address, expected) in [("A1", "1"), ("A2", "3"), ("B1", "0"), ("C1", "3")] {
        let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
        assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some(expected), "{address}");
    }
    let changed = edit_fixture(&edited, &assets, "1!B2", "4");
    assert_eq!(sheets(&changed).unwrap()[0].cells["A2"].display, "5");
    let saved = assets.read(&native(&changed).unwrap().asset).unwrap();
    let reopened = open_fixture(&saved, &assets);
    assert_eq!(sheets(&reopened).unwrap()[0].cells["A2"].display, "5");
}

#[test]
fn array_reading_a_cycle_recalculates_unaffected_elements() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><f>A1+1</f><v>0</v></c><c r="B1"><f t="array" ref="B1:B2">A1:A2+1</f><v>0</v></c></row>
        <row r="2"><c r="A2"><v>4</v></c><c r="B2"><v>3</v></c></row></sheetData></worksheet>"#;
    pkg.set_part(&part, xml.as_bytes().to_vec()).unwrap();
    let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    let actual: Vec<_> = [(1, 1), (2, 1), (1, 2), (2, 2)].into_iter().map(|(r, c)| model.get_formatted_cell_value(0, r, c).unwrap()).collect();
    assert_eq!(actual, ["0", "4", "0", "5"]);
    let assets = TestAssets::default();
    let artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    let edited = edit_fixture(&artifact, &assets, "1!C1", "3");
    let saved = assets.read(&native(&edited).unwrap().asset).unwrap();
    let reopened = open_fixture(&saved, &assets);
    assert_eq!(sheets(&reopened).unwrap()[0].cells["B2"].display, "5");
    let saved = Package::open(&saved).unwrap();
    let doc = sheet::document(saved.part(&part).unwrap()).unwrap();
    for (address, expected) in [("B1", "0"), ("B2", "5")] {
        let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
        assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some(expected));
    }
}

#[test]
fn array_cycle_recovers_measured_row_column_and_abs_functions() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for (formula, input, old, expected) in [
            ("A1:A2+ROW(A1:A2)", "4", "4", "6"),
            ("A1:A2+COLUMN(A1:A2)", "4", "3", "5"),
            ("ABS(A1:A2)+1", "4", "3", "5"),
            ("ABS(A1:A2)+1", "-4", "3", "5"),
        ] {
            let bytes = if kind == ArtifactKind::Xlsm { sheet::macro_enabled_blank(&blank().unwrap()).unwrap() } else { blank().unwrap() };
            let mut pkg = Package::open(&bytes).unwrap();
            let part = sheet::parts(&pkg).unwrap().remove(0);
            let xml = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
                <row r="1"><c r="A1"><f>A1+1</f><v>0</v></c><c r="B1"><f t="array" ref="B1:B2">{formula}</f><v>0</v></c></row>
                <row r="2"><c r="A2"><v>{input}</v></c><c r="B2"><v>{old}</v></c></row></sheetData></worksheet>"#);
            pkg.set_part(&part, xml.into_bytes()).unwrap();
            let assets = TestAssets::default();
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
            let book = WorkbookEngine.open(&OpenInput { kind, title: "array".into(), asset }, &ctx).unwrap();
            let cells = &sheets(&book).unwrap()[0].cells;
            assert_eq!((cells["B1"].display.as_str(), cells["B2"].display.as_str()), ("0", expected), "{formula}");
            assert!(!WorkbookEngine.validate(&book, &ctx).iter().any(|d| d.code == "CALCULATION_INCOMPLETE"), "{formula}");
            let edited = edit_fixture(&book, &assets, "1!C1", "1");
            let asset = native(&edited).unwrap().asset.clone();
            let saved = Package::open(&assets.read(&asset).unwrap()).unwrap();
            let doc = sheet::document(saved.part(&part).unwrap()).unwrap();
            let cell = |address: &str| doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
            assert_eq!(sheet::child(cell("B1"), "f").and_then(|n| n.text()), Some(formula));
            assert_eq!(sheet::child(cell("B2"), "v").and_then(|n| n.text()), Some(expected));
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "array".into(), asset }, &ctx).unwrap();
            assert_eq!(sheets(&reopened).unwrap()[0].cells["B2"].display, expected, "{formula}");
        }
    }
}

#[test]
fn unresolved_array_cycle_warns_and_preserves_dependent_cache() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><f t="array" ref="A1:A2">IFERROR(B1:B2+1,0)</f><v>1</v></c><c r="B1"><f>A1</f><v>0</v></c><c r="C1"><f>IFERROR(A1,7)</f><v>42</v></c><c r="D1"><v>2</v></c></row>
        <row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>2</v></c><c r="D2"><f>D1*2</f><v>4</v></c></row></sheetData></worksheet>"#;
    pkg.set_part(&part, xml.as_bytes().to_vec()).unwrap();
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = open_fixture(&pkg.encode().unwrap(), &assets);
    assert!(WorkbookEngine.validate(&artifact, &ctx).iter().any(|d| d.code == "CALCULATION_INCOMPLETE"));
    let change = WorkbookEngine.prepare_change(&artifact, &[set_text("1!D1", "3")], &ctx).unwrap();
    assert!(change.diagnostics.iter().any(|d| d.code == "CALCULATION_INCOMPLETE"));
    let saved = package_of(&change.artifact, &assets);
    let doc = sheet::document(saved.part(&part).unwrap()).unwrap();
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("C1")).unwrap();
    assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some("42"));
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("D2")).unwrap();
    assert_eq!(sheet::child(cell, "v").and_then(|v| v.text()), Some("6"));
}

#[test]
fn recovered_array_cycle_round_trips_as_xlsm() {
    let bytes = sheet::macro_enabled_blank(&blank().unwrap()).unwrap();
    let mut pkg = Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1"><c r="A1"><f>A1+1</f><v>0</v></c><c r="B1"><f t="array" ref="B1:B2">A1:A2+1</f><v>0</v></c></row>
        <row r="2"><c r="A2"><v>4</v></c><c r="B2"><v>3</v></c></row></sheetData></worksheet>"#;
    pkg.set_part(&part, xml.as_bytes().to_vec()).unwrap();
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let asset = assets.put(&pkg.encode().unwrap(), mime(ArtifactKind::Xlsm)).unwrap();
    let book = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsm, title: "array".into(), asset }, &ctx).unwrap();
    let edited = edit_fixture(&book, &assets, "1!C1", "3");
    let asset = native(&edited).unwrap().asset.clone();
    let reopened = WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsm, title: "array".into(), asset }, &ctx).unwrap();
    assert_eq!(sheets(&reopened).unwrap()[0].cells["B2"].display, "5");
    assert_eq!(sheet::kind(&package_of(&reopened, &assets)).unwrap(), ArtifactKind::Xlsm);
}

#[test]
fn manual_new_formula_reads_cached_dependencies_until_automatic_recalculation() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let original = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!C1", "=SUM(A1:A2)")]);
        let manual = apply_ops(&original, &assets, vec![sheet_edit(OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Manual })]);
        let changed = apply_ops(&manual, &assets, vec![set_text("1!A1", "10")]);
        let changed = apply_ops(&changed, &assets, vec![set_text("1!B1", "=C1+1")]);
        let cells = &sheets(&changed).unwrap()[0].cells;
        assert_eq!((cells["C1"].display.as_str(), cells["B1"].display.as_str()), ("3", "4"));
        let asset = native(&changed).unwrap().asset.clone();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "manual".into(), asset }, &ctx).unwrap();
        let cells = &sheets(&reopened).unwrap()[0].cells;
        assert_eq!((cells["C1"].display.as_str(), cells["B1"].display.as_str()), ("3", "4"));
        let automatic = apply_ops(&reopened, &assets, vec![sheet_edit(OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Automatic })]);
        let cells = &sheets(&automatic).unwrap()[0].cells;
        assert_eq!((cells["C1"].display.as_str(), cells["B1"].display.as_str()), ("12", "13"));
    }
}

#[test]
fn manual_new_formula_reads_cached_error_values() {
    let assets = TestAssets::default();
    let book = apply_ops(&new_book(&assets), &assets, vec![set_text("1!A1", "0"), set_text("1!C1", "=1/A1")]);
    let manual = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Manual })]);
    let changed = apply_ops(&manual, &assets, vec![set_text("1!A1", "1")]);
    let changed = apply_ops(&changed, &assets, vec![set_text("1!B1", "=IFERROR(C1,7)")]);
    let cells = &sheets(&changed).unwrap()[0].cells;
    assert_eq!((cells["C1"].display.as_str(), cells["B1"].display.as_str()), ("#DIV/0!", "7"));
    let automatic = apply_ops(&changed, &assets, vec![sheet_edit(OfficeEdit::SetCalcMode { mode: WorkbookCalcMode::Automatic })]);
    let cells = &sheets(&automatic).unwrap()[0].cells;
    assert_eq!((cells["C1"].display.as_str(), cells["B1"].display.as_str()), ("1", "1"));
}

#[test]
fn formula_names_can_depend_on_special_function_names() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (address, row, value) in [("A1", 1, "1"), ("A2", 2, "2")] {
        let updated = sheet::set_cell(&pkg, &part, address, row, 1, value).unwrap();
        pkg.set_part(&part, updated).unwrap();
    }
    names::add(&mut pkg, "SpecialTotal", None, "AGGREGATE(9,6,Sheet1!$A$1:$A$2)", false, None).unwrap();
    names::add(&mut pkg, "DoubleTotal", None, "SpecialTotal*2", false, None).unwrap();
    let mut model = read_model(&pkg.encode().unwrap()).unwrap();
    let mut rows = names::list(&pkg).unwrap();
    names::engine_values(&mut model, &mut rows).unwrap();
    assert_eq!(rows.iter().find(|name| name.name == "DoubleTotal").unwrap().value.as_deref(), Some("6"));
}

#[test]
fn formula_cells_can_read_special_function_names() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    for (address, row, col, value) in [("A1", 1, 1, "1"), ("A2", 2, 1, "2"), ("B1", 1, 2, "=DoubleTotal")] {
        let updated = sheet::set_cell(&pkg, &part, address, row, col, value).unwrap();
        pkg.set_part(&part, updated).unwrap();
    }
    names::add(&mut pkg, "SpecialTotal", None, "AGGREGATE(9,6,Sheet1!$A$1:$A$2)", false, None).unwrap();
    names::add(&mut pkg, "DoubleTotal", None, "SpecialTotal*2", false, None).unwrap();
    let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");
    let assets = TestAssets::default();
    let original = open_fixture(&pkg.encode().unwrap(), &assets);
    let changed = edit_fixture(&original, &assets, "1!A1", "10");
    let saved = assets.read(&native(&changed).unwrap().asset).unwrap();
    let reopened = open_fixture(&saved, &assets);
    assert_eq!(sheets(&reopened).unwrap()[0].cells["B1"].input, "=DoubleTotal");
    assert_eq!(sheets(&reopened).unwrap()[0].cells["B1"].display, "24");
    let saved = Package::open(&saved).unwrap();
    let doc = sheet::document(saved.part(&part).unwrap()).unwrap();
    let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B1")).unwrap();
    assert_eq!(sheet::child(cell, "f").and_then(|n| n.text()), Some("DoubleTotal"));
    assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some("24"));
}

#[test]
fn special_names_respect_sheet_scope_and_relative_references() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    tabs::insert(&mut pkg, 1, "Second").unwrap();
    let parts = sheet::parts(&pkg).unwrap();
    for (sheet_index, address, row, col, value) in [
        (0, "A1", 1, 1, "1"), (0, "A2", 2, 1, "2"), (0, "B1", 1, 2, "=Total"),
        (0, "B3", 3, 2, "4"), (0, "B4", 4, 2, "5"), (0, "B2", 2, 2, "=RelativeTotal"),
        (1, "B1", 1, 2, "=Total"),
    ] {
        let updated = sheet::set_cell(&pkg, &parts[sheet_index], address, row, col, value).unwrap();
        pkg.set_part(&parts[sheet_index], updated).unwrap();
    }
    names::add(&mut pkg, "Total", None, "AGGREGATE(9,6,Sheet1!$A$1:$A$2)", false, None).unwrap();
    names::add(&mut pkg, "Total", Some(0), "7", false, None).unwrap();
    names::add(&mut pkg, "RelativeTotal", None, "AGGREGATE(9,6,Sheet1!A2:A3)", false, None).unwrap();
    let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
    assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "7");
    assert_eq!(model.get_formatted_cell_value(1, 1, 2).unwrap(), "3");
    assert_eq!(model.get_formatted_cell_value(0, 2, 2).unwrap(), "9");
}

#[test]
fn autofilter_criteria_hide_the_rows_they_reject() {
    let assets = TestAssets::default();
    let on = apply_ops(&scored_book(&assets), &assets, vec![sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true })]);
    assert!(hidden(&on).is_empty());
    assert_eq!(sheets(&on).unwrap()[0].auto_filter.as_ref().unwrap().range, "A1:B6");
    let begins_b = FilterCriteria::Custom { first: FilterCondition { operator: FilterOperator::BeginsWith, value: "B".into() }, second: None, and: false };
    let between = FilterCriteria::Custom {
        first: FilterCondition { operator: FilterOperator::GreaterThan, value: "15".into() },
        second: Some(FilterCondition { operator: FilterOperator::LessThan, value: "45".into() }),
        and: true,
    };
    let cases: Vec<(&str, u32, FilterCriteria, Vec<u32>)> = vec![
        ("score > 25", 1, greater("25"), vec![2, 3]),
        ("name is Ann or Eve", 0, FilterCriteria::Values { values: vec!["Ann".into(), "Eve".into()], blanks: false }, vec![3, 4, 5]),
        ("top 2 scores", 1, FilterCriteria::Top10 { top: true, percent: false, value: 2.0 }, vec![2, 3, 4]),
        ("above average", 1, FilterCriteria::Average { above: true }, vec![2, 3, 4]),
        ("name begins with B", 0, begins_b, vec![2, 4, 5, 6]),
        ("15 < score < 45", 1, between, vec![2, 6]),
    ];
    for (label, column, criteria, expected) in cases {
        let filtered = apply_ops(&on, &assets, vec![sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column, criteria })]);
        assert_eq!(hidden(&filtered), expected, "{label}");
    }
}

#[test]
fn filter_survives_a_save_and_reopen() {
    let assets = TestAssets::default();
    let filtered = apply_ops(&scored_book(&assets), &assets, vec![
        sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true }),
        sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column: 1, criteria: greater("25") }),
    ]);
    let reopened = open_fixture(&assets.read(&native(&filtered).unwrap().asset).unwrap(), &assets);
    assert_eq!(hidden(&reopened), vec![2, 3]);
    let filter = sheets(&reopened).unwrap()[0].auto_filter.clone().unwrap();
    assert_eq!(filter.columns.len(), 1);
    assert_eq!(filter.columns[0].column, 1);
    assert_eq!(filter.columns[0].criteria, Some(greater("25")));
}

#[test]
fn subtotal_skips_rows_the_filter_hides() {
    let assets = TestAssets::default();
    let book = apply_ops(&scored_book(&assets), &assets, vec![set_text("1!D1", "=SUBTOTAL(9,B2:B6)")]);
    let total = |artifact: &Artifact| read_model(&assets.read(&native(artifact).unwrap().asset).unwrap()).unwrap().get_formatted_cell_value(0, 1, 4).unwrap();
    assert_eq!(total(&book), "150");
    let filtered = apply_ops(&book, &assets, vec![
        sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true }),
        sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column: 1, criteria: greater("25") }),
    ]);
    assert_eq!(total(&filtered), "120");
    let cleared = apply_ops(&filtered, &assets, vec![sheet_edit(OfficeEdit::ClearFilter { range: "A1:B6".into(), column: None })]);
    assert_eq!(total(&cleared), "150");
}

#[test]
fn filter_writes_database_name_and_filter_mode() {
    let assets = TestAssets::default();
    let on = apply_ops(&scored_book(&assets), &assets, vec![
        sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true }),
        sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column: 1, criteria: greater("25") }),
    ]);
    let pkg = package_of(&on, &assets);
    let book = String::from_utf8_lossy(pkg.part("xl/workbook.xml").unwrap()).into_owned();
    assert!(book.contains(r#"name="_xlnm._FilterDatabase" localSheetId="0" hidden="1""#) && book.contains("$A$1:$B$6<"), "{book}");
    let sheet_xml = String::from_utf8_lossy(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).into_owned();
    assert!(sheet_xml.contains(r#"filterMode="1""#), "{sheet_xml}");
    let cleared = apply_ops(&on, &assets, vec![sheet_edit(OfficeEdit::ClearFilter { range: "A1:B6".into(), column: None })]);
    let pkg = package_of(&cleared, &assets);
    let sheet_xml = String::from_utf8_lossy(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).into_owned();
    assert!(!sheet_xml.contains("filterMode"), "{sheet_xml}");
    let off = apply_ops(&cleared, &assets, vec![sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: false })]);
    let pkg = package_of(&off, &assets);
    // Excel keeps the hidden database name after the filter is turned off (target/agile/x5/spec-a.md, surprise 1).
    assert!(String::from_utf8_lossy(pkg.part("xl/workbook.xml").unwrap()).contains("_xlnm._FilterDatabase"));
    assert!(!String::from_utf8_lossy(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).contains("autoFilter"));
}

#[test]
fn criteria_this_engine_cannot_express_are_kept_as_written() {
    let assets = TestAssets::default();
    let book = scored_book(&assets);
    let mut pkg = package_of(&book, &assets);
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = String::from_utf8(pkg.part(&part).unwrap().to_vec()).unwrap();
    let foreign = r#"<autoFilter ref="A1:B6"><filterColumn colId="0"><colorFilter dxfId="0"/></filterColumn></autoFilter>"#;
    pkg.set_part(&part, xml.replacen("</sheetData>", &format!("</sheetData>{foreign}"), 1).into_bytes()).unwrap();
    let opened = open_fixture(&pkg.encode().unwrap(), &assets);
    assert_eq!(sheets(&opened).unwrap()[0].auto_filter.as_ref().unwrap().columns[0].criteria, None);
    let edited = apply_ops(&opened, &assets, vec![sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column: 1, criteria: greater("25") })]);
    let saved = package_of(&edited, &assets);
    let xml = String::from_utf8_lossy(saved.part(&part).unwrap()).into_owned();
    assert!(xml.contains(r#"<colorFilter dxfId="0"/>"#), "{xml}");
    assert!(xml.contains(r#"<customFilter operator="greaterThan" val="25"/>"#), "{xml}");
}

#[test]
fn freeze_at_b3_writes_excel_panes_and_unfreeze_keeps_the_cell() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    sheet::freeze_panes(&mut pkg, &part, 2, 1, 0, 0, (2, 1)).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap();
    let pane = view.children().find(|n| n.tag_name().name() == "pane").unwrap();
    assert_eq!([pane.attribute("xSplit"), pane.attribute("ySplit"), pane.attribute("topLeftCell"), pane.attribute("activePane")], [Some("1"), Some("2"), Some("B3"), Some("bottomRight")]);
    let selections: Vec<_> = view.children().filter(|n| n.tag_name().name() == "selection")
        .map(|n| [n.attribute("pane"), n.attribute("activeCell"), n.attribute("sqref")]).collect();
    assert_eq!(selections, [[Some("topRight"), Some("B1"), Some("B1")], [Some("bottomLeft"), Some("A3"), Some("A3")], [Some("bottomRight"), Some("B3"), Some("B3")]]);
    sheet::freeze_panes(&mut pkg, &part, 0, 0, 0, 0, (0, 0)).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap();
    let kept: Vec<_> = view.children().filter(|n| n.is_element()).map(|n| (n.tag_name().name(), n.attribute("activeCell"), n.attribute("sqref"))).collect();
    assert_eq!(kept, [("selection", Some("B3"), Some("B3"))]);
}

#[test]
fn freeze_while_scrolled_splits_from_the_view_origin() {
    // FZ07 and FZ10 of target/agile/x5/spec-a.md: the window starts at B10, the active cell is E14.
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    sheet::freeze_panes(&mut pkg, &part, 13, 4, 9, 1, (13, 4)).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap();
    assert_eq!(view.attribute("topLeftCell"), Some("B10"));
    let pane = view.children().find(|n| n.tag_name().name() == "pane").unwrap();
    assert_eq!(
        [pane.attribute("xSplit"), pane.attribute("ySplit"), pane.attribute("topLeftCell"), pane.attribute("activePane"), pane.attribute("state")],
        [Some("3"), Some("4"), Some("E14"), Some("bottomRight"), Some("frozen")]
    );
    let selections: Vec<_> = view.children().filter(|n| n.tag_name().name() == "selection")
        .map(|n| [n.attribute("pane"), n.attribute("activeCell"), n.attribute("sqref")]).collect();
    assert_eq!(selections, [
        [None, Some("B10"), Some("B10")],
        [Some("topRight"), Some("E10"), Some("E10")],
        [Some("bottomLeft"), Some("B14"), Some("B14")],
        [Some("bottomRight"), Some("E14"), Some("E14")],
    ]);
    sheet::freeze_panes(&mut pkg, &part, 0, 0, 0, 0, (0, 0)).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap();
    assert_eq!(view.attribute("topLeftCell"), Some("B10"));
    let kept: Vec<_> = view.children().filter(|n| n.is_element()).map(|n| (n.tag_name().name(), n.attribute("pane"), n.attribute("activeCell"))).collect();
    assert_eq!(kept, [("selection", None, Some("E14"))]);
}

#[test]
fn filtered_copy_carries_visible_rows_and_aggregate_follows_the_filter() {
    // target/agile/x5/spec-a.md AF24 (visible-row copy) and AF25 (AGGREGATE 9 with option 5 and option 4).
    let assets = TestAssets::default();
    let filtered = apply_ops(&scored_book(&assets), &assets, vec![
        sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true }),
        sheet_edit(OfficeEdit::ApplyFilter { range: "A1:B6".into(), column: 0, criteria: FilterCriteria::Values { values: vec!["Ann".into(), "Eve".into()], blanks: false } }),
    ]);
    let copied = apply_ops(&filtered, &assets, vec![sheet_edit(OfficeEdit::CopyRange { from: "A1:B6".into(), to: "D1".into(), mode: CopyMode::default() })]);
    let with_totals = apply_ops(&copied, &assets, vec![set_text("1!G1", "=AGGREGATE(9,5,B2:B6)"), set_text("1!H1", "=AGGREGATE(9,4,B2:B6)")]);
    let model = read_model(&assets.read(&native(&with_totals).unwrap().asset).unwrap()).unwrap();
    let shown = |row: i32, col: i32| model.get_formatted_cell_value(0, row, col).unwrap();
    assert_eq!([shown(2, 4), shown(2, 5), shown(3, 4), shown(3, 5), shown(4, 4)], ["Ann", "10", "Eve", "50", ""]);
    assert_eq!([shown(1, 7), shown(1, 8)], ["60", "150"]);
}

#[test]
fn special_functions_write_computed_cache_and_never_write_unknown_results() {
    // AGGREGATE and DOLLAR are computed before the cache is written. A cell that cannot be computed gets no cached value
    // rather than the #NAME? placeholder.
    let assets = TestAssets::default();
    let book = apply_ops(&scored_book(&assets), &assets, vec![
        set_text("1!D1", "=AGGREGATE(9,6,B2:B6)"),
        set_text("1!D2", "=DOLLAR(B2*1234.5,0)"),
        set_text("1!D3", "=AGGREGATE(9,6,LOG10(B2))"),
    ]);
    assert_eq!(sheets(&book).unwrap()[0].cells["D3"].input, "=AGGREGATE(9,6,LOG10(B2))");
    let pkg = package_of(&book, &assets);
    let bytes = pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap();
    assert!(!String::from_utf8_lossy(bytes).contains("#NAME?"));
    let doc = sheet::document(bytes).unwrap();
    let cell = |reference: &str| doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(reference)).unwrap();
    let cached = |reference: &str| cell(reference).children().find(|n| n.tag_name().name() == "v").and_then(|v| v.text().map(str::to_owned));
    assert_eq!(cached("D1").as_deref(), Some("150"));
    assert_eq!((cell("D2").attribute("t"), cached("D2").as_deref()), (Some("str"), Some("₩12,345")));
    assert_eq!(cached("D3"), None);
}

#[test]
fn sorting_a_filtered_range_records_sort_state() {
    // target/agile/x5/spec-a.md AF21: the sort is recorded inside autoFilter after the filter columns.
    let assets = TestAssets::default();
    let filtered = apply_ops(&scored_book(&assets), &assets, vec![sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:B6".into(), enabled: true })]);
    let sorted = apply_ops(&filtered, &assets, vec![sheet_edit(OfficeEdit::SortRange { range: "A1:B6".into(), key_column: 2, descending: true, header: true })]);
    let pkg = package_of(&sorted, &assets);
    let xml = String::from_utf8_lossy(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).into_owned();
    assert!(xml.contains(r#"<sortState"#) && xml.contains(r#"ref="A2:B6""#) && xml.contains(r#"<sortCondition descending="1" ref="B2:B6"/>"#), "{xml}");
    let model = read_model(&assets.read(&native(&sorted).unwrap().asset).unwrap()).unwrap();
    assert_eq!(model.get_formatted_cell_value(0, 2, 2).unwrap(), "50");
}

#[test]
fn freeze_with_a_scrolled_pane_keeps_the_split_and_sets_the_pane_origin() {
    // X5A08: freeze at B3, then scroll so the scrolling pane starts at E12. Only the pane origin changes.
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    sheet::freeze_panes(&mut pkg, &part, 2, 1, 0, 0, (11, 4)).unwrap();
    let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
    let view = doc.descendants().find(|n| n.tag_name().name() == "sheetView").unwrap();
    assert_eq!(view.attribute("topLeftCell"), None);
    let pane = view.children().find(|n| n.tag_name().name() == "pane").unwrap();
    assert_eq!(
        [pane.attribute("xSplit"), pane.attribute("ySplit"), pane.attribute("topLeftCell"), pane.attribute("activePane"), pane.attribute("state")],
        [Some("1"), Some("2"), Some("E12"), Some("bottomRight"), Some("frozen")]
    );
    // The scrolling pane may not start above or left of the split.
    assert!(sheet::freeze_panes(&mut pkg, &part, 2, 1, 0, 0, (1, 4)).is_err());
}

#[test]
fn dynamic_month_filter_hides_other_months_and_reads_back_as_dynamic() {
    let assets = TestAssets::default();
    // Serials: 45000 = 2023-03-15, 45050 = 2023-05-04, 45200 = 2023-08-17, 45430 = 2024-05-18.
    let mut ops = vec![set_text("1!A1", "Date")];
    for (i, serial) in ["45000", "45050", "45200", "45430"].into_iter().enumerate() {
        ops.push(set_text(&format!("1!A{}", i + 2), serial));
    }
    let book = apply_ops(&new_book(&assets), &assets, ops);
    let on = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:A5".into(), enabled: true })]);
    let may = apply_ops(&on, &assets, vec![sheet_edit(OfficeEdit::ApplyFilter { range: "A1:A5".into(), column: 0, criteria: FilterCriteria::Dynamic { filter_type: "M5".into() } })]);
    // Rows 3 (May 2023) and 5 (May 2024) stay visible: May of any year.
    assert_eq!(hidden(&may), vec![2, 4]);
    let saved = sheets(&may).unwrap()[0].auto_filter.clone().unwrap();
    assert_eq!(saved.columns[0].criteria, Some(FilterCriteria::Dynamic { filter_type: "M5".into() }));
    assert!(refused(&on, &assets, vec![sheet_edit(OfficeEdit::ApplyFilter { range: "A1:A5".into(), column: 0, criteria: FilterCriteria::Dynamic { filter_type: "M13".into() } })]));
}

#[test]
fn today_filter_keeps_the_cell_dated_today_and_writes_its_period() {
    let assets = TestAssets::default();
    let today = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86_400 + 25_569) as f64;
    let mut ops = vec![set_text("1!A1", "Date"), set_text("1!A2", &(today - 40.0).to_string()), set_text("1!A3", &today.to_string())];
    ops.push(sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:A3".into(), enabled: true }));
    let book = apply_ops(&new_book(&assets), &assets, ops);
    let filtered = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ApplyFilter { range: "A1:A3".into(), column: 0, criteria: FilterCriteria::Dynamic { filter_type: "today".into() } })]);
    assert_eq!(hidden(&filtered), vec![2]);
    let bytes = package_of(&filtered, &assets);
    let doc = sheet::document(bytes.part(&sheet::parts(&bytes).unwrap()[0]).unwrap()).unwrap();
    let dynamic = doc.descendants().find(|n| n.tag_name().name() == "dynamicFilter").unwrap();
    assert_eq!(dynamic.attribute("type"), Some("today"));
    assert_eq!(dynamic.attribute("val").and_then(|v| v.parse::<f64>().ok()), Some(today.floor()));
    assert_eq!(dynamic.attribute("maxVal").and_then(|v| v.parse::<f64>().ok()), Some(today.floor() + 1.0));
}

#[test]
fn manual_hidden_row_is_excluded_from_subtotal_109_only() {
    // X5A37: Rows(2).Hidden with no filter. SUBTOTAL(9) counts the hidden row, SUBTOTAL(109) does not.
    let assets = TestAssets::default();
    let mut ops = vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!A3", "3")];
    ops.push(set_text("1!B1", "=SUBTOTAL(9,A1:A3)"));
    ops.push(set_text("1!B2", "=SUBTOTAL(109,A1:A3)"));
    let book = apply_ops(&new_book(&assets), &assets, ops);
    let hide = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetRowsHidden { row: 1, count: 1, hidden: true })]);
    assert_eq!(hidden(&hide), vec![2]);
    let cells = &sheets(&hide).unwrap()[0].cells;
    assert_eq!(cells["B1"].display, "6");
    assert_eq!(cells["B2"].display, "4");
    let shown = apply_ops(&hide, &assets, vec![sheet_edit(OfficeEdit::SetRowsHidden { row: 1, count: 1, hidden: false })]);
    assert!(hidden(&shown).is_empty());
}

#[test]
fn hiding_columns_splits_the_column_run_and_showing_them_restores_the_width() {
    let assets = TestAssets::default();
    let book = new_book(&assets);
    let hide = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetColumnsHidden { column: 1, count: 1, hidden: true })]);
    let hidden_columns = |a: &Artifact| sheets(a).unwrap()[0].column_widths.iter().filter(|c| c.hidden).map(|c| (c.min, c.max)).collect::<Vec<_>>();
    assert_eq!(hidden_columns(&hide), vec![(2, 2)]);
    let shown = apply_ops(&hide, &assets, vec![sheet_edit(OfficeEdit::SetColumnsHidden { column: 1, count: 1, hidden: false })]);
    assert!(hidden_columns(&shown).is_empty());
    assert!(sheets(&shown).unwrap()[0].column_widths.iter().any(|c| c.min <= 2 && c.max >= 2 && c.width > 0.0));
}

#[test]
fn page_setup_edits_run_through_the_engine_and_survive_a_save() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Print".into(), size: None, template: None }, &ctx).unwrap();
    let ops: Vec<Operation> = [
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"set_page_setup","setup":{"paper_size":9,"orientation":"landscape","scale":85,"print_gridlines":true,"center_horizontally":true,"header":{"left":"&A","center":"","right":"&D"},"footer":{"left":"","center":"Page &P of &N","right":""},"row_breaks":[22]}}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"insert_page_break","row":40}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"set_print_area","range":"A1:F62"}}),
        json!({"op":"edit_office_object","object_id":"1","edit":{"action":"set_print_titles","rows":"1:2"}}),
    ]
    .into_iter()
    .map(|v| serde_json::from_value(v).unwrap())
    .collect();
    let result = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap();
    let setup = sheets(&result.artifact).unwrap()[0].page_setup.clone().expect("page setup");
    assert_eq!(setup.orientation, "landscape");
    assert_eq!(setup.row_breaks, vec![22, 40]);
    assert_eq!(setup.print_area.as_deref(), Some("A1:F62"));
    assert_eq!(setup.print_title_rows.as_deref(), Some("1:2"));
    let saved = WorkbookEngine.encode_native(&result.artifact, &ctx).unwrap().bytes;
    let reopened = open_fixture(&saved, &assets);
    assert_eq!(sheets(&reopened).unwrap()[0].page_setup, Some(setup));
}

#[test]
fn a_chart_frame_keeps_its_anchor_name_and_title() {
    let bytes = include_bytes!("../testdata/08_charts_chartsheet.xlsx");
    let assets = TestAssets::default();
    let original = open_fixture(bytes, &assets);
    let all = sheets(&original).unwrap();
    let worksheet = all.iter().find(|s| s.sheet_kind.is_none()).expect("a worksheet");
    assert_eq!(worksheet.drawings.len(), 1);
    let drawing = &worksheet.drawings[0];
    assert_eq!(drawing.name, "SalesCombo");
    assert_eq!((drawing.from.col, drawing.from.row, drawing.from.col_off, drawing.from.row_off), (5, 1, 0, 38_100));
    let to = drawing.to.expect("a two-cell anchor");
    assert_eq!((to.col, to.row, to.col_off, to.row_off), (14, 17, 152_400, 139_700));
    match &drawing.kind {
        WorkbookDrawingKind::Chart { title, media, .. } => {
            assert_eq!(title, "Sales and target");
            assert!(media.is_none(), "the fixture has no cached picture");
        }
        other => panic!("a chart frame, got {other:?}"),
    }
}

#[test]
fn table_header_rename_and_convert_run_through_engine() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let artifact = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let object_edit = |edit: serde_json::Value| -> Operation { serde_json::from_value(json!({"op": "edit_office_object", "object_id": "1", "edit": edit})).unwrap() };
    let mut ops: Vec<Operation> = [("A1", "Sales"), ("B1", "Price"), ("A2", "10"), ("B2", "2"), ("A3", "20"), ("B3", "3")]
        .iter()
        .map(|(cell, text)| Operation::SetText { node_id: format!("1!{cell}"), text: text.to_string() })
        .collect();
    ops.push(object_edit(json!({"action": "create_table", "range": "A1:B3", "header": true, "name": "Table1"})));
    ops.push(Operation::SetText { node_id: "1!D1".into(), text: "=SUM(Table1[Sales])".into() });
    let built = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    assert_eq!(sheets(&built).unwrap()[0].cells["D1"].display, "30");

    // Editing a header cell renames the column, and the structured reference follows.
    let renamed = WorkbookEngine
        .prepare_change(&built, &[Operation::SetText { node_id: "1!A1".into(), text: "Revenue".into() }], &ctx)
        .unwrap()
        .artifact;
    assert!(sheet_xml_of(&renamed, &assets).contains("SUM(Table1[Revenue])"));

    // Converting removes the table, keeps the value, and writes an A1 reference.
    let converted = WorkbookEngine
        .prepare_change(&renamed, &[object_edit(json!({"action": "convert_table_to_range", "name": "Table1"}))], &ctx)
        .unwrap()
        .artifact;
    let xml = sheet_xml_of(&converted, &assets);
    assert!(xml.contains("$A$2:$A$3)") && !xml.contains("Table1"), "{xml}");
    assert_eq!(sheets(&converted).unwrap()[0].cells["D1"].display, "30");
}

/// The first worksheet part of an artifact's native workbook, as written.
fn sheet_xml_of(artifact: &Artifact, assets: &TestAssets) -> String {
    let bytes = assets.read(&native(artifact).unwrap().asset).unwrap();
    let pkg = designllm_package::Package::open(&bytes).unwrap();
    let part = sheet::parts(&pkg).unwrap()[0].clone();
    String::from_utf8(pkg.part(&part).unwrap().to_vec()).unwrap()
}

// X5-F: charts inserted, rewritten, moved and deleted through the engine, saved and read back.

fn data_sheet_object(artifact: &Artifact) -> (usize, String) {
    let all = sheets(artifact).unwrap();
    let index = all.iter().position(|s| s.name == "Data").expect("the Data sheet");
    (index, (index + 1).to_string())
}

fn chart_spec_at(artifact: &Artifact, sheet: usize, index: usize) -> designllm_contracts::WorkbookChartSpec {
    match &sheets(artifact).unwrap()[sheet].drawings[index].kind {
        WorkbookDrawingKind::Chart { spec: Some(spec), .. } => spec.clone(),
        other => panic!("a chart with a spec, got {other:?}"),
    }
}

#[test]
fn a_chart_inserted_from_a_selection_reads_back_with_its_references_and_keeps_the_other_parts() {
    use designllm_contracts::WorkbookChartType;
    let bytes = include_bytes!("../testdata/08_charts_chartsheet.xlsx");
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let original = open_fixture(bytes, &assets);
    let (sheet, object) = data_sheet_object(&original);
    let before = sheets(&original).unwrap()[sheet].drawings.len();
    let op = Operation::EditOfficeObject {
        object_id: object,
        edit: OfficeEdit::InsertChart { data: "A1:B7".into(), place: "E20:M36".into(), chart_type: WorkbookChartType::ColumnClustered },
    };
    let inserted = WorkbookEngine.prepare_change(&original, &[op], &ctx).unwrap().artifact;
    let saved = WorkbookEngine.encode_native(&inserted, &ctx).unwrap().bytes;
    let reopened = open_fixture(&saved, &assets);
    let drawings = &sheets(&reopened).unwrap()[sheet].drawings;
    assert_eq!(drawings.len(), before + 1, "the new chart is listed after the existing drawings");
    let spec = chart_spec_at(&reopened, sheet, before);
    assert_eq!(spec.chart_type, WorkbookChartType::ColumnClustered);
    assert_eq!(spec.categories.as_deref(), Some("Data!$A$2:$A$7"));
    assert_eq!(spec.series.len(), 1);
    assert_eq!(spec.series[0].name_ref.as_deref(), Some("Data!$B$1"));
    assert_eq!(spec.series[0].values, "Data!$B$2:$B$7");
    let to = drawings[before].to.expect("a two-cell anchor");
    assert_eq!((drawings[before].from.col, drawings[before].from.row, to.col, to.row), (4, 19, 13, 36), "E20 to the edge of column N and row 36");
    // The parts the insert does not touch keep their bytes.
    let before_pkg = Package::open(bytes).unwrap();
    let after_pkg = Package::open(&saved).unwrap();
    for name in ["xl/charts/chart1.xml", "xl/charts/chart2.xml", "xl/drawings/drawing1.xml", "xl/worksheets/sheet1.xml"] {
        assert_eq!(before_pkg.part(name).unwrap(), after_pkg.part(name).unwrap(), "{name} is untouched");
    }
    assert!(after_pkg.has_part("xl/charts/chart3.xml"), "the new chart part is written");
}

#[test]
fn a_chart_is_rewritten_moved_and_deleted_with_its_part() {
    use designllm_contracts::{WorkbookAnchor, WorkbookChartType};
    let bytes = include_bytes!("../testdata/08_charts_chartsheet.xlsx");
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let original = open_fixture(bytes, &assets);
    let (sheet, object) = data_sheet_object(&original);
    let insert = Operation::EditOfficeObject {
        object_id: object.clone(),
        edit: OfficeEdit::InsertChart { data: "A1:B7".into(), place: "E20:M36".into(), chart_type: WorkbookChartType::Line },
    };
    let with_chart = WorkbookEngine.prepare_change(&original, &[insert], &ctx).unwrap().artifact;
    let index = sheets(&with_chart).unwrap()[sheet].drawings.len() - 1;
    let mut spec = chart_spec_at(&with_chart, sheet, index);
    spec.title = Some("Quarterly".into());
    spec.legend = Some("r".into());
    let edit = Operation::EditOfficeObject { object_id: object.clone(), edit: OfficeEdit::EditChart { index: index as u32, spec } };
    let moved = Operation::EditOfficeObject {
        object_id: object.clone(),
        edit: OfficeEdit::SetDrawingAnchor {
            index: index as u32,
            from: WorkbookAnchor { col: 1, col_off: 0, row: 2, row_off: 0 },
            to: WorkbookAnchor { col: 9, col_off: 0, row: 14, row_off: 0 },
        },
    };
    let changed = WorkbookEngine.prepare_change(&with_chart, &[edit, moved], &ctx).unwrap().artifact;
    let saved = WorkbookEngine.encode_native(&changed, &ctx).unwrap().bytes;
    let reopened = open_fixture(&saved, &assets);
    let spec = chart_spec_at(&reopened, sheet, index);
    assert_eq!(spec.chart_type, WorkbookChartType::Line);
    assert_eq!(spec.title.as_deref(), Some("Quarterly"));
    assert_eq!(spec.legend.as_deref(), Some("r"));
    let drawing = &sheets(&reopened).unwrap()[sheet].drawings[index];
    assert_eq!((drawing.from.col, drawing.from.row), (1, 2));
    assert_eq!(drawing.to.map(|to| (to.col, to.row)), Some((9, 14)));
    // Deleting the chart removes its frame and its part.
    let delete = Operation::EditOfficeObject { object_id: object, edit: OfficeEdit::DeleteDrawing { index: index as u32 } };
    let deleted = WorkbookEngine.prepare_change(&reopened, &[delete], &ctx).unwrap().artifact;
    let saved = WorkbookEngine.encode_native(&deleted, &ctx).unwrap().bytes;
    let after = open_fixture(&saved, &assets);
    assert_eq!(sheets(&after).unwrap()[sheet].drawings.len(), index);
    assert!(!Package::open(&saved).unwrap().has_part("xl/charts/chart3.xml"), "the deleted chart's part is removed");
}

#[test]
fn a_chart_takes_a_new_data_range_and_keeps_its_title() {
    use designllm_contracts::WorkbookChartType;
    let bytes = include_bytes!("../testdata/08_charts_chartsheet.xlsx");
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let original = open_fixture(bytes, &assets);
    let (sheet, object) = data_sheet_object(&original);
    let insert = Operation::EditOfficeObject {
        object_id: object.clone(),
        edit: OfficeEdit::InsertChart { data: "A1:B7".into(), place: "E20:M36".into(), chart_type: WorkbookChartType::ColumnClustered },
    };
    let with_chart = WorkbookEngine.prepare_change(&original, &[insert], &ctx).unwrap().artifact;
    let index = sheets(&with_chart).unwrap()[sheet].drawings.len() - 1;
    let mut spec = chart_spec_at(&with_chart, sheet, index);
    spec.title = Some("Kept".into());
    let edit = Operation::EditOfficeObject { object_id: object.clone(), edit: OfficeEdit::EditChart { index: index as u32, spec } };
    let titled = WorkbookEngine.prepare_change(&with_chart, &[edit], &ctx).unwrap().artifact;
    let range = Operation::EditOfficeObject { object_id: object, edit: OfficeEdit::SetChartData { index: index as u32, data: "A1:C7".into() } };
    let changed = WorkbookEngine.prepare_change(&titled, &[range], &ctx).unwrap().artifact;
    let saved = WorkbookEngine.encode_native(&changed, &ctx).unwrap().bytes;
    let reopened = open_fixture(&saved, &assets);
    let spec = chart_spec_at(&reopened, sheet, index);
    assert_eq!(spec.title.as_deref(), Some("Kept"), "the title stays");
    assert_eq!(spec.categories.as_deref(), Some("Data!$A$2:$A$7"));
    assert_eq!(spec.series.len(), 2, "one series per column of the new range");
    assert_eq!(spec.series[1].values, "Data!$C$2:$C$7");
}

/// Writes the X5-F Excel COM fixtures to `target/agile/x5/fixtures` (run by hand: `cargo test -p designllm-xlsx x5f_com_fixtures --
/// --ignored`). `c_insert_types.xlsx` is a new workbook with the Q1 to Q4 data of the frames test and one chart of each type inserted
/// from it. `c_edited.xlsx` is the same workbook after the edits the dialog sends. `c_chartsheet_source.xlsx` is the chart sheet fixture
/// as it is. Each written file is opened again here and checked before the COM harness reads it.
#[test]
#[ignore = "writes the X5-F Excel COM fixtures"]
fn x5f_com_fixtures() {
    use designllm_contracts::{ArtifactKind, CreateRequest, OfficeEdit, WorkbookAnchor, WorkbookChartType};
    let out = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../target/agile/x5/fixtures"));
    std::fs::create_dir_all(out).unwrap();
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let mut artifact = WorkbookEngine
        .create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "x5f".into(), size: None, template: None }, &ctx)
        .unwrap();
    let rows = [("Q1", 4.3, 2.4), ("Q2", 2.5, 4.4), ("Q3", 3.5, 1.8), ("Q4", 4.5, 2.8)];
    let mut cells: Vec<(String, String)> = vec![("1!B1".into(), "North".into()), ("1!C1".into(), "South".into())];
    for (i, (label, a, b)) in rows.iter().enumerate() {
        let row = i + 2;
        cells.push((format!("1!A{row}"), label.to_string()));
        cells.push((format!("1!B{row}"), a.to_string()));
        cells.push((format!("1!C{row}"), b.to_string()));
    }
    let ops: Vec<Operation> = cells.into_iter().map(|(node_id, text)| Operation::SetText { node_id, text }).collect();
    artifact = WorkbookEngine.prepare_change(&artifact, &ops, &ctx).unwrap().artifact;
    let kinds = [
        WorkbookChartType::ColumnClustered,
        WorkbookChartType::ColumnStacked,
        WorkbookChartType::BarClustered,
        WorkbookChartType::BarStacked,
        WorkbookChartType::Line,
        WorkbookChartType::Area,
        WorkbookChartType::AreaStacked,
        WorkbookChartType::Pie,
        WorkbookChartType::Doughnut,
        WorkbookChartType::Scatter,
    ];
    for (i, kind) in kinds.iter().enumerate() {
        let row = 2 + i as u32 * 18;
        let op = Operation::EditOfficeObject {
            object_id: "1".into(),
            edit: OfficeEdit::InsertChart { data: "A1:C5".into(), place: format!("E{row}:M{}", row + 16), chart_type: *kind },
        };
        artifact = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap().artifact;
    }
    for (i, kind) in kinds.iter().enumerate() {
        let spec = chart_spec_at(&artifact, 0, i);
        assert_eq!(spec.chart_type, *kind, "chart {i} as inserted");
        assert_eq!(spec.series.len(), if matches!(kind, WorkbookChartType::Pie | WorkbookChartType::Doughnut) { 1 } else { 2 }, "chart {i} as inserted");
    }
    // The frames test's settings (title, "Units" axis, legend at the bottom; scatter X values in the Y columns), so Excel's exports and
    // the engine's frames show the same chart for each type.
    let names = ["column clustered", "column stacked", "bar clustered", "bar stacked", "line", "area", "area stacked", "pie", "doughnut", "scatter"];
    for (i, kind) in kinds.iter().enumerate() {
        let mut spec = chart_spec_at(&artifact, 0, i);
        spec.title = Some(names[i].into());
        spec.y_axis_title = Some("Units".into());
        spec.legend = Some("b".into());
        spec.data_labels = true;
        if *kind == WorkbookChartType::Scatter {
            for series in &mut spec.series {
                series.x_values = Some(series.values.clone());
            }
        }
        let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::EditChart { index: i as u32, spec } };
        artifact = WorkbookEngine.prepare_change(&artifact, &[op], &ctx).unwrap().artifact;
    }
    let inserted = WorkbookEngine.encode_native(&artifact, &ctx).unwrap().bytes;
    std::fs::write(out.join("c_insert_types.xlsx"), &inserted).unwrap();
    let reopened = open_fixture(&inserted, &assets);
    assert_eq!(sheets(&reopened).unwrap()[0].drawings.len(), kinds.len(), "one drawing per inserted chart");
    for (i, kind) in kinds.iter().enumerate() {
        assert_eq!(chart_spec_at(&reopened, 0, i).chart_type, *kind, "chart {i} after the settings");
        assert_eq!(chart_spec_at(&reopened, 0, i).title.as_deref(), Some(names[i]), "chart {i} title");
    }

    // The edits the dialog sends. The first chart's dialog changes its type, titles, legend and labels. The second's changes its type and
    // its data range in one change set. The third is moved and the fourth deleted.
    let mut retitled = chart_spec_at(&artifact, 0, 0);
    retitled.chart_type = WorkbookChartType::Line;
    retitled.title = Some("Sales by quarter".into());
    retitled.legend = Some("b".into());
    retitled.data_labels = true;
    retitled.x_axis_title = Some("Quarter".into());
    retitled.y_axis_title = Some("Units".into());
    let mut restyled = chart_spec_at(&artifact, 0, 1);
    restyled.chart_type = WorkbookChartType::Area;
    let mut edited = artifact;
    let object = "1";
    edited = WorkbookEngine
        .prepare_change(&edited, &[Operation::EditOfficeObject { object_id: object.into(), edit: OfficeEdit::EditChart { index: 0, spec: retitled } }], &ctx)
        .unwrap()
        .artifact;
    edited = WorkbookEngine
        .prepare_change(
            &edited,
            &[
                Operation::EditOfficeObject { object_id: object.into(), edit: OfficeEdit::EditChart { index: 1, spec: restyled } },
                Operation::EditOfficeObject { object_id: object.into(), edit: OfficeEdit::SetChartData { index: 1, data: "A1:B5".into() } },
            ],
            &ctx,
        )
        .unwrap()
        .artifact;
    let moved = OfficeEdit::SetDrawingAnchor {
        index: 2,
        from: WorkbookAnchor { col: 13, col_off: 0, row: 2, row_off: 0 },
        to: WorkbookAnchor { col: 20, col_off: 0, row: 18, row_off: 0 },
    };
    edited = WorkbookEngine.prepare_change(&edited, &[Operation::EditOfficeObject { object_id: object.into(), edit: moved }], &ctx).unwrap().artifact;
    let deleted = OfficeEdit::DeleteDrawing { index: 3 };
    edited = WorkbookEngine.prepare_change(&edited, &[Operation::EditOfficeObject { object_id: object.into(), edit: deleted }], &ctx).unwrap().artifact;
    let edited_bytes = WorkbookEngine.encode_native(&edited, &ctx).unwrap().bytes;
    std::fs::write(out.join("c_edited.xlsx"), &edited_bytes).unwrap();
    let reopened = open_fixture(&edited_bytes, &assets);
    let drawings = &sheets(&reopened).unwrap()[0].drawings;
    assert_eq!(drawings.len(), kinds.len() - 1, "the deleted chart is gone");
    assert_eq!(chart_spec_at(&reopened, 0, 0).chart_type, WorkbookChartType::Line);
    assert_eq!(chart_spec_at(&reopened, 0, 0).title.as_deref(), Some("Sales by quarter"));
    assert_eq!(chart_spec_at(&reopened, 0, 1).chart_type, WorkbookChartType::Area, "the type edit and the data range go in one change set");
    assert_eq!(chart_spec_at(&reopened, 0, 1).series.len(), 1, "the new data range has one series");
    assert_eq!(drawings[2].from.col, 13, "the third chart moved to column N");
    assert_eq!(chart_spec_at(&reopened, 0, 8).chart_type, WorkbookChartType::Scatter, "the last chart is the scatter");

    std::fs::write(out.join("c_chartsheet_source.xlsx"), include_bytes!("../testdata/08_charts_chartsheet.xlsx")).unwrap();
}

#[test]
fn opening_a_workbook_lists_its_defined_names_for_the_desktop() {
    // 이름 관리자 and 수식에서 사용 read `native.preserved[WORKBOOK_NAMES_KEY]`: every name the file defines, hidden ones
    // included, with the sheet index of a sheet-scoped name.
    let assets = TestAssets::default();
    let artifact = open_fixture(include_bytes!("../testdata/05_defined_names.xlsx"), &assets);
    let listed = native(&artifact).unwrap().preserved.get(WORKBOOK_NAMES_KEY).and_then(Value::as_array).expect("the names list");
    let names: Vec<(&str, Option<u64>, bool)> =
        listed.iter().map(|item| (item["name"].as_str().unwrap(), item["scope"].as_u64(), item["hidden"].as_bool().unwrap())).collect();
    assert_eq!(names.len(), 9);
    assert!(names.contains(&("Secret_Hidden", None, true)), "a hidden name keeps its flag");
    assert!(names.contains(&("TaxRate", Some(1), false)), "a sheet-scoped name carries its sheet index");
    assert!(names.contains(&("TaxRate", None, false)), "a workbook name and a sheet name can share a name");
    assert!(names.contains(&("세율", None, false)));
}

/// A range id given to artifact.inspect lists its cells with their values (bug 12 review): a cell range in row order, whole
/// columns or rows up to the used range, at most 1,000 cells with `truncated` beyond. A single cell id keeps its answer.
#[test]
fn inspect_expands_a_range_into_its_cells_up_to_the_used_range_and_a_cap() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let blank = WorkbookEngine.create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "Test".into(), size: None, template: None }, &ctx).unwrap();
    let ops = [("1!A1", "Region"), ("1!B1", "Sales"), ("1!A2", "North"), ("1!B2", "12"), ("1!C3", "=B2*2")]
        .map(|(id, text)| Operation::SetText { node_id: id.into(), text: text.into() });
    let artifact = WorkbookEngine.prepare_change(&blank, &ops, &ctx).unwrap().artifact;
    let addresses = |answer: &Value| -> Vec<String> {
        answer["cells"].as_array().unwrap().iter().map(|cell| cell["address"].as_str().unwrap().to_owned()).collect()
    };

    let small = WorkbookEngine.inspect(&artifact, &["1!A1:B2".into()]).unwrap()[0].clone();
    assert_eq!((small["range"].as_str(), small["truncated"].as_bool()), (Some("A1:B2"), Some(false)));
    assert_eq!(addresses(&small), ["A1", "B1", "A2", "B2"]);
    assert_eq!(small["cells"][0]["cell"]["input"], "Region");
    assert_eq!(small["cells"][3]["cell"]["display"], "12");

    // Whole columns stop at the used range (3 rows here); an empty cell is listed with a null cell.
    let columns = WorkbookEngine.inspect(&artifact, &["1!B:C".into()]).unwrap()[0].clone();
    assert_eq!(addresses(&columns), ["B1", "C1", "B2", "C2", "B3", "C3"]);
    assert!(columns["cells"][1]["cell"].is_null());
    assert_eq!(columns["cells"][5]["cell"]["display"], "24");
    let rows = WorkbookEngine.inspect(&artifact, &["1!2:3".into()]).unwrap()[0].clone();
    assert_eq!(addresses(&rows), ["A2", "B2", "C2", "A3", "B3", "C3"]);

    // A range larger than the cap answers its first 1,000 cells and says it was cut.
    let large = WorkbookEngine.inspect(&artifact, &["1!A1:J200".into()]).unwrap()[0].clone();
    assert_eq!((large["cells"].as_array().unwrap().len(), large["truncated"].as_bool()), (1_000, Some(true)));
    assert_eq!(large["cells"][999]["address"], "J100");

    // Unchanged: a single cell, a reversed or mixed range is refused.
    assert_eq!(WorkbookEngine.inspect(&artifact, &["1!B2".into()]).unwrap()[0]["cell"]["input"], "12");
    assert!(WorkbookEngine.inspect(&artifact, &["1!B2:A1".into()]).is_err());
    assert!(WorkbookEngine.inspect(&artifact, &["1!A:3".into()]).is_err());
    assert!(WorkbookEngine.inspect(&artifact, &["2!A1:B2".into()]).is_err(), "unknown sheet");
}
