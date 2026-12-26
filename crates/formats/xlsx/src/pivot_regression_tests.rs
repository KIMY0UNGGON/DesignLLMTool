use super::*;

fn opened(pkg: &Package, kind: ArtifactKind, assets: &Assets) -> Artifact {
    let bytes = pkg.encode().unwrap();
    let asset = assets.put(&bytes, mime(kind)).unwrap();
    WorkbookEngine.open(&OpenInput { kind, title: "fixture".into(), asset }, &ctx(assets)).unwrap()
}

#[test]
fn excel_style_table_source_keeps_number_format_and_manual_cell_style() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = Assets::default();
        let blank = WorkbookEngine.create(&CreateRequest { kind, title: "Test".into(), size: None, template: None }, &ctx(&assets)).unwrap();
        let book = typed(&blank, &assets, &[("A1", "지역"), ("B1", "제품"), ("C1", "매출"), ("A2", "서울"), ("B2", "A"), ("C2", "10"), ("A3", "부산"), ("B3", "B"), ("C3", "20"), ("A4", "서울"), ("B4", "A"), ("C4", "5")]);
        let table = edit(&book, &assets, OfficeEdit::CreateTable { range: "A1:C4".into(), name: Some("SalesAudit".into()), header: true, style: None }).unwrap();
        let pivot = edit(&table, &assets, by_region("A1:C4", "E3", false)).unwrap();
        let pivot = edit(&pivot, &assets, OfficeEdit::CellFormat { range: "F4:F6".into(), number_format: Some("0.00".into()), wrap_text: None }).unwrap();
        let styled = WorkbookEngine.prepare_change(&pivot, &[Operation::SetStyle { node_ids: vec!["1!E4".into()], patch: StylePatch { bold: Some(true), fill: Some("#FF0000".into()), ..Default::default() } }], &ctx(&assets)).unwrap().artifact;
        let mut pkg = package_of(&styled, &assets);
        let cache = "xl/pivotCache/pivotCacheDefinition1.xml";
        let bytes = pkg.part(cache).unwrap().to_vec();
        let doc = sheet::document(&bytes).unwrap();
        let source = doc.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap();
        let change = designllm_package::xml::replace_element(&source.range(), r#"<worksheetSource name="SalesAudit"/>"#);
        pkg.set_part(cache, designllm_package::xml::apply_checked(&bytes, vec![change]).unwrap()).unwrap();
        let table = "xl/pivotTables/pivotTable1.xml";
        let bytes = pkg.part(table).unwrap().to_vec();
        let doc = sheet::document(&bytes).unwrap();
        let field = doc.descendants().find(|n| n.tag_name().name() == "dataField").unwrap();
        let ext = doc.root_element().children().find(|n| n.tag_name().name() == "extLst").unwrap();
        let changes = vec![designllm_package::xml::set_attribute(&bytes, &field.range(), "numFmtId", "2").unwrap(), designllm_package::xml::remove_element(&ext.range())];
        pkg.set_part(table, designllm_package::xml::apply_checked(&bytes, changes).unwrap()).unwrap();
        let native = opened(&pkg, kind, &assets);
        assert_eq!(pivot_tables(&native)[0].spec.values[0].number_format.as_deref(), Some("0.00"));
        let changed = typed(&native, &assets, &[("C3", "25")]);
        let ArtifactBody::Workbook(sheets) = &changed.body else { panic!("not a workbook") };
        assert_eq!(sheets[0].cells["E4"].fill.as_deref(), Some("#FF0000"), "{kind:?}");
        assert!(sheets[0].cells["E4"].bold);
        assert_eq!(sheets[0].cells["F6"].display, "40.00");
        let out = package_of(&changed, &assets);
        let cache_doc = sheet::document(out.part(cache).unwrap()).unwrap();
        let source = cache_doc.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap();
        assert_eq!(source.attribute("name"), Some("SalesAudit"));
        let table_doc = sheet::document(out.part(table).unwrap()).unwrap();
        assert_eq!(table_doc.descendants().find(|n| n.tag_name().name() == "dataField").unwrap().attribute("numFmtId"), Some("2"));
        let refreshed = edit(&changed, &assets, OfficeEdit::PivotRefresh { name: Some("피벗 테이블1".into()) }).unwrap();
        assert_eq!(pivot_tables(&refreshed)[0].spec.values[0].number_format.as_deref(), Some("0.00"));
        let refreshed_pkg = package_of(&refreshed, &assets);
        let refreshed_cache = sheet::document(refreshed_pkg.part(cache).unwrap()).unwrap();
        assert_eq!(refreshed_cache.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap().attribute("name"), Some("SalesAudit"));
        let reordered = typed(&refreshed, &assets, &[("A2", "가")]);
        let ArtifactBody::Workbook(sheets) = &reordered.body else { panic!("not a workbook") };
        // The items keep their order and the new one goes last (record 103).
        assert_eq!(sheets[0].cells["E4"].display, "부산");
        assert_eq!(sheets[0].cells["E4"].fill.as_deref(), Some("#FF0000"));
        assert!(sheets[0].cells["E4"].bold);
        let renamed = edit(&reordered, &assets, OfficeEdit::RenameTable { name: "SalesAudit".into(), new_name: "NewSales".into() }).unwrap();
        let renamed_pkg = package_of(&renamed, &assets);
        let doc = sheet::document(renamed_pkg.part(cache).unwrap()).unwrap();
        assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap().attribute("name"), Some("NewSales"));
        assert!(edit(&renamed, &assets, OfficeEdit::ConvertTableToRange { name: "NewSales".into() }).is_err());
        let totals = edit(&renamed, &assets, OfficeEdit::SetTableTotalsRow { name: "NewSales".into(), visible: true }).unwrap();
        assert_eq!(pivot_tables(&totals)[0].source_range, "A1:C4");
        let changed = typed(&totals, &assets, &[("C3", "30")]);
        let changed_pkg = package_of(&changed, &assets);
        let doc = sheet::document(changed_pkg.part(cache).unwrap()).unwrap();
        assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "worksheetSource").unwrap().attribute("name"), Some("NewSales"));
    }
}

#[test]
fn two_values_share_the_row_header_and_shrink_back_cleanly() {
    let assets = Assets::default();
    let book = sales(&assets);
    let created = edit(&book, &assets, region_sales("E3")).unwrap();
    let created = WorkbookEngine.prepare_change(&created, &[Operation::SetStyle { node_ids: vec!["1!E3".into()], patch: StylePatch { fill: Some("#FF0000".into()), ..Default::default() } }], &ctx(&assets)).unwrap().artifact;
    let two = WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![value("매출", WorkbookPivotFunction::Sum), value("제품", WorkbookPivotFunction::Count)], ..Default::default() };
    let expanded = edit(&created, &assets, OfficeEdit::PivotSetSpec { name: "피벗 테이블1".into(), spec: two }).unwrap();
    assert_eq!(input(&expanded, "F3"), "합계 : 매출");
    assert_eq!(input(&expanded, "E3"), "행 레이블");
    let pkg = package_of(&expanded, &assets);
    let doc = sheet::document(pkg.part("xl/pivotTables/pivotTable1.xml").unwrap()).unwrap();
    let loc = sheet::child(doc.root_element(), "location").unwrap();
    assert_eq!((loc.attribute("firstHeaderRow"), loc.attribute("firstDataRow")), (Some("0"), Some("1")));
    let ArtifactBody::Workbook(sheets) = &expanded.body else { panic!("not a workbook") };
    assert_eq!(sheets[0].cells["E3"].fill.as_deref(), Some("#FF0000"));
    assert_eq!(pivot_tables(&expanded)[0].range, "E3:G6");
    let single = WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![value("매출", WorkbookPivotFunction::Sum)], ..Default::default() };
    let reduced = edit(&expanded, &assets, OfficeEdit::PivotSetSpec { name: "피벗 테이블1".into(), spec: single }).unwrap();
    assert_eq!(pivot_tables(&reduced)[0].range, "E3:F6");
    assert_eq!(input(&reduced, "G6"), "");
}

#[test]
fn excel_style_percent_and_custom_value_formats_survive_rebuild_and_reopen() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for format in ["0.00%", "0.000\" units\""] {
            let assets = Assets::default();
            let blank = WorkbookEngine.create(&CreateRequest { kind, title: "formats".into(), size: None, template: None }, &ctx(&assets)).unwrap();
            let book = typed(&blank, &assets, &[("A1", "지역"), ("B1", "매출"), ("A2", "서울"), ("B2", "10"), ("A3", "부산"), ("B3", "20")]);
            let mut field = value("매출", WorkbookPivotFunction::Sum);
            field.number_format = Some(format.into());
            if format.ends_with('%') { field.show_as = WorkbookPivotShowAs::PercentOfTotal; }
            let spec = WorkbookPivotSpec { rows: vec!["지역".into()], values: vec![field], ..Default::default() };
            let pivot = edit(&book, &assets, OfficeEdit::PivotCreate { source: WorkbookPivotSource { sheet: 0, range: "A1:B3".into() }, cell: "D1".into(), name: None, spec, new_sheet: false }).unwrap();
            let mut pkg = package_of(&pivot, &assets);
            let table = "xl/pivotTables/pivotTable1.xml";
            let bytes = pkg.part(table).unwrap().to_vec();
            let doc = sheet::document(&bytes).unwrap();
            let ext = doc.root_element().children().find(|n| n.tag_name().name() == "extLst").unwrap();
            pkg.set_part(table, designllm_package::xml::apply_checked(&bytes, vec![designllm_package::xml::remove_element(&ext.range())]).unwrap()).unwrap();
            let book = opened(&pkg, kind, &assets);
            assert_eq!(pivot_tables(&book)[0].spec.values[0].number_format.as_deref(), Some(format));
            let changed = typed(&book, &assets, &[("B2", "17")]);
            let saved = package_of(&changed, &assets);
            let doc = sheet::document(saved.part(table).unwrap()).unwrap();
            let id = doc.descendants().find(|n| n.tag_name().name() == "dataField").unwrap().attribute("numFmtId").unwrap().parse::<i32>().unwrap();
            assert_eq!(style::number_format_code(saved.part("xl/styles.xml").unwrap(), id).unwrap(), format);
            let reopened = opened(&saved, kind, &assets);
            assert_eq!(pivot_tables(&reopened)[0].spec.values[0].number_format.as_deref(), Some(format));
            if format.ends_with('%') { assert_eq!(pivot_tables(&reopened)[0].spec.values[0].show_as, WorkbookPivotShowAs::PercentOfTotal); }
        }
    }
}

#[test]
fn externally_changed_or_unsupported_value_calculations_are_not_silently_overwritten() {
    let assets = Assets::default();
    let pivot = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let mut pkg = package_of(&pivot, &assets);
    let part = "xl/pivotTables/pivotTable1.xml";
    let bytes = pkg.part(part).unwrap().to_vec();
    let doc = sheet::document(&bytes).unwrap();
    let field = doc.descendants().find(|n| n.tag_name().name() == "dataField").unwrap();
    let change = designllm_package::xml::set_attribute(&bytes, &field.range(), "showDataAs", "difference").unwrap();
    pkg.set_part(part, designllm_package::xml::apply_checked(&bytes, vec![change]).unwrap()).unwrap();
    let prior = pkg.part(part).unwrap().to_vec();
    let pivot = opened(&pkg, ArtifactKind::Xlsx, &assets);
    let result = WorkbookEngine.prepare_change(&pivot, &[Operation::SetText { node_id: "1!C2".into(), text: "50".into() }], &ctx(&assets)).unwrap();
    assert!(result.diagnostics.iter().any(|d| d.code == "PIVOT_REFRESH_FAILED"));
    assert_eq!(package_of(&result.artifact, &assets).part(part).unwrap(), prior);
}

#[test]
fn manual_format_follows_the_full_item_path_when_labels_repeat() {
    let assets = Assets::default();
    let spec = WorkbookPivotSpec { rows: vec!["지역".into(), "제품".into()], values: vec![value("매출", WorkbookPivotFunction::Sum)], ..Default::default() };
    let created = edit(&sales(&assets), &assets, OfficeEdit::PivotCreate { source: WorkbookPivotSource { sheet: 0, range: "A1:C6".into() }, cell: "E3".into(), name: None, spec, new_sheet: false }).unwrap();
    assert_eq!(input(&created, "E5"), "A");
    assert_eq!(input(&created, "E8"), "A");
    let styled = WorkbookEngine.prepare_change(&created, &[Operation::SetStyle { node_ids: vec!["1!E5".into()], patch: StylePatch { fill: Some("#FF0000".into()), ..Default::default() } }], &ctx(&assets)).unwrap().artifact;
    let changed = typed(&styled, &assets, &[("A2", "가")]);
    let ArtifactBody::Workbook(sheets) = &changed.body else { panic!("not a workbook") };
    // 부산 stays first and the new item goes last (record 103); only its own "A" keeps the fill.
    assert_eq!(sheets[0].cells["E5"].display, "A");
    assert_eq!(sheets[0].cells["E5"].fill.as_deref(), Some("#FF0000"));
    assert_eq!(sheets[0].cells["E8"].display, "A");
    assert_ne!(sheets[0].cells["E8"].fill.as_deref(), Some("#FF0000"));
    assert_ne!(sheets[0].cells.get("E10").and_then(|cell| cell.fill.as_deref()), Some("#FF0000"));
}

#[test]
fn disabled_pivot_format_preservation_stays_disabled() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("E3")).unwrap();
    let styled = WorkbookEngine.prepare_change(&created, &[Operation::SetStyle { node_ids: vec!["1!E4".into()], patch: StylePatch { fill: Some("#FF0000".into()), ..Default::default() } }], &ctx(&assets)).unwrap().artifact;
    let mut pkg = package_of(&styled, &assets);
    let path = "xl/pivotTables/pivotTable1.xml";
    let bytes = pkg.part(path).unwrap().to_vec();
    let doc = sheet::document(&bytes).unwrap();
    let change = designllm_package::xml::set_attribute(&bytes, &doc.root_element().range(), "preserveFormatting", "0").unwrap();
    pkg.set_part(path, designllm_package::xml::apply_checked(&bytes, vec![change]).unwrap()).unwrap();
    let changed = typed(&opened(&pkg, ArtifactKind::Xlsx, &assets), &assets, &[("C2", "50")]);
    let output = package_of(&changed, &assets);
    let doc = sheet::document(output.part(path).unwrap()).unwrap();
    assert_eq!(doc.root_element().attribute("preserveFormatting"), Some("0"));
    let ArtifactBody::Workbook(sheets) = &changed.body else { panic!("not a workbook") };
    assert_ne!(sheets[0].cells["E4"].fill.as_deref(), Some("#FF0000"));
}

#[test]
fn getpivotdata_and_its_dependent_keep_their_formulas_and_refresh_saved_values() {
    let assets = Assets::default();
    let created = edit(&sales(&assets), &assets, region_sales("G3")).unwrap();
    let formulas = [
        ("K2", r#"=GETPIVOTDATA("매출",$G$3)"#),
        ("K3", r#"=GETPIVOTDATA("매출",Sheet1!$G$3,"지역","서울")"#),
        ("K4", "=K2*2"),
        ("K5", r#"=GETPIVOTDATA("합계 : 매출",$G$3,"지역","부산")"#),
        ("K6", r#"=GETPIVOTDATA("매출",$G$3,"지역","없는 항목")"#),
    ];
    let book = typed(&created, &assets, &formulas);
    let changed = typed(&book, &assets, &[("C2", "100")]);
    for (book, expected) in [(&book, ["72", "37", "144", "35", "#REF!"]), (&changed, ["162", "127", "324", "35", "#REF!"])] {
        let xml = sheet_xml(book, &assets, 0);
        let doc = sheet::document(xml.as_bytes()).unwrap();
        for ((addr, formula), value) in formulas.iter().zip(expected) {
            let cell = doc.descendants().find(|n| n.attribute("r") == Some(addr)).unwrap();
            assert_eq!(sheet::child(cell, "f").and_then(|n| n.text()), Some(&formula[1..]));
            assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some(value), "{addr}");
            assert_eq!(input(book, addr), *formula);
        }
    }
}

#[test]
fn getpivotdata_resolves_columns_and_reports_unsupported_calculations() {
    let assets = Assets::default();
    let mut create = region_sales("G3");
    let OfficeEdit::PivotCreate { spec, .. } = &mut create else { unreachable!() };
    spec.columns.push("제품".into());
    let created = edit(&sales(&assets), &assets, create).unwrap();
    let report = typed(&created, &assets, &[
        ("M1", r#"=GETPIVOTDATA("매출",G3,"제품","A")"#),
        ("M2", r#"=GETPIVOTDATA("매출",G3,"제품","B","지역","서울")"#),
        ("M3", r#"=GETPIVOTDATA("매출",A1)"#),
    ]);
    let xml = sheet_xml(&report, &assets, 0);
    let doc = sheet::document(xml.as_bytes()).unwrap();
    for (addr, expected) in [("M1", "47"), ("M2", "20"), ("M3", "#REF!")] {
        let cell = doc.descendants().find(|n| n.attribute("r") == Some(addr)).unwrap();
        assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some(expected));
    }
    let dynamic = Operation::SetText { node_id: "1!M4".into(), text: "=GETPIVOTDATA(C1,G3)".into() };
    let result = WorkbookEngine.prepare_change(&report, &[dynamic], &ctx(&assets)).unwrap();
    assert!(result.diagnostics.iter().any(|d| d.code == "CALCULATION_INCOMPLETE"));
}
