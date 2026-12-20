use super::*;

#[test]
fn typed_formula_limits_literals_before_rounding_without_changing_names_or_text() {
    let expression = r#"=SUM('A1234567890123456'!B1,Table1[1234567890123456],0.1234567890123456,1.234567890123456E+3)&"1234567890123456""#;
    assert_eq!(xlfn::typed_formula(expression), expression.replace("0.1234567890123456", "0.1234567890123450").replace("1.234567890123456E", "1.234567890123450E"));
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "=DOLLAR(0.1234567890123456,15)"),
            set_text("1!A2", "=IF(DOLLAR(2.675,2)=\"₩2.68\",1,0)"),
            set_text("1!A3", "=LCM(9007199254740992,6)"),
        ]);
        let cells = &sheets(&book).unwrap()[0].cells;
        assert_eq!(cells["A1"].display, "₩0.123456789012345");
        assert_eq!(cells["A2"].display, "1");
        assert_eq!(cells["A3"].numeric_value, Some(9007199254740990.0));
    }
}

#[test]
// 3.14159265358979 is the 15-digit value Excel stores for the typed 3.1415926535897932, not an approximation of PI.
#[allow(clippy::approx_constant)]
fn cell_entry_types_and_precision_survive_save_and_reopen() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for batch in [false, true] {
            let assets = TestAssets::default();
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let mut book = new_book_of_kind(&assets, kind);
            let entries = [
                ("A1", "2024-01-02"), ("A2", "1,234.50"), ("A3", "12.5%"),
                ("A4", "$1,234.50"), ("A5", " 123 "), ("A6", "1234567890123456"),
                ("A7", "'1234567890123456"), ("A8", "123456789012345"), ("A9", "=SUM(A1:A5)"),
                ("A10", "2024/01/02"), ("A11", "12345678901234567"), ("A12", "9007199254740993"), ("A13", "3.1415926535897932"), ("A14", "Item-1234567890123456"), ("A15", "₩1,234.50"),
            ];
            let ops: Vec<_> = entries.iter().map(|(cell, text)| set_text(&format!("1!{cell}"), text)).collect();
            if batch { book = apply_ops(&book, &assets, ops); } else { for op in ops { book = apply_ops(&book, &assets, vec![op]); } }
            let cells = &sheets(&book).unwrap()[0].cells;
            for (cell, expected) in [("A1", 45293.0), ("A2", 1234.5), ("A3", 0.125), ("A4", 1234.5), ("A5", 123.0), ("A6", 1234567890123450.0), ("A8", 123456789012345.0), ("A10", 45293.0), ("A11", 12345678901234500.0), ("A12", 9007199254740990.0), ("A13", 3.14159265358979), ("A15", 1234.5)] {
                assert_eq!(cells[cell].numeric_value, Some(expected), "{kind:?} batch={batch} {cell}");
            }
            assert_eq!(cells["A7"].display, "1234567890123456");
            assert_eq!(cells["A7"].value_kind.as_deref(), Some("text"));
            assert_eq!(cells["A14"].display, "Item-1234567890123456");
            assert!(cells["A15"].number_format.contains('₩'));
            assert_eq!(cells["A9"].numeric_value, Some(47885.125));
            assert_ne!(cells["A1"].number_format.to_ascii_lowercase(), "general");
            assert!(cells["A3"].number_format.contains('%'));
            let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
            assert_eq!(sheets(&reopened).unwrap()[0].cells["A9"].numeric_value, Some(47885.125));
            assert_eq!(sheets(&reopened).unwrap()[0].cells["A7"].display, "1234567890123456");
            assert_eq!(sheets(&reopened).unwrap()[0].cells["A14"].display, "Item-1234567890123456");
        }
    }
}

#[test]
fn cell_entry_keeps_year_month_text_distinct_from_month_year_and_full_dates() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "2026/5"), set_text("1!A2", "2026-05"),
            set_text("1!A3", "5/2026"), set_text("1!A4", "1/2/26"),
            set_text("1!A5", "2026/5/1"), set_text("1!A6", "26/1/2"), set_text("1!A7", "1/1900"),
        ]);
        let cells = &sheets(&book).unwrap()[0].cells;
        for address in ["A1", "A2", "A6"] { assert_eq!(cells[address].value_kind.as_deref(), Some("text")); }
        assert_eq!(cells["A3"].numeric_value, Some(46143.0));
        assert_eq!(cells["A4"].numeric_value, Some(46024.0));
        assert_eq!(cells["A5"].numeric_value, Some(46143.0));
        assert_eq!(cells["A7"].numeric_value, Some(1.0));
    }
}

#[test]
fn cell_entry_respects_existing_text_and_number_formats() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut book = new_book_of_kind(&assets, kind);
        book = apply_ops(&book, &assets, vec![
            sheet_edit(OfficeEdit::CellFormat { range: "B1".into(), number_format: Some("@".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "B2".into(), number_format: Some("0.000".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "B3".into(), number_format: Some("dd/mm/yyyy".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "B4".into(), number_format: Some("@".into()), wrap_text: None }),
        ]);
        book = apply_ops(&book, &assets, vec![set_text("1!B1", "0001234567890123456"), set_text("1!B2", "3.25"), set_text("1!B3", "2024-01-02"), set_text("1!B4", "=1+1")]);
        let cells = &sheets(&book).unwrap()[0].cells;
        assert_eq!(cells["B1"].display, "0001234567890123456");
        assert_eq!(cells["B1"].value_kind.as_deref(), Some("text"));
        assert_eq!(cells["B2"].number_format, "0.000");
        assert_eq!(cells["B3"].number_format, "dd/mm/yyyy");
        assert_eq!(cells["B3"].numeric_value, Some(45293.0));
        assert_eq!(cells["B4"].display, "=1+1");
        assert_eq!(cells["B4"].value_kind.as_deref(), Some("text"));
    }
}

#[test]
fn cell_entry_1904_dates_and_imported_precision_are_preserved() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let initial = new_book_of_kind(&assets, kind);
        let mut pkg = package_of(&initial, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let changed = sheet::set_cell(&pkg, &part, "C1", 1, 3, "1234567890123456").unwrap();
        pkg.set_part(&part, changed).unwrap();
        let workbook = pkg.part("xl/workbook.xml").unwrap().to_vec();
        let doc = sheet::document(&workbook).unwrap();
        let root = doc.root_element();
        let change = match sheet::child(root, "workbookPr") {
            Some(node) => designllm_package::xml::set_attribute(&workbook, &node.range(), "date1904", "1").unwrap(),
            None => designllm_package::xml::insert_child(&workbook, &root.range(), root.children().find(|n| n.is_element()).map(|n| n.range().start), "<workbookPr date1904=\"1\"/>").unwrap(),
        };
        pkg.set_part("xl/workbook.xml", designllm_package::xml::apply_checked(&workbook, vec![change]).unwrap()).unwrap();
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let opened = WorkbookEngine.open(&OpenInput { kind, title: "1904".into(), asset }, &ctx).unwrap();
        let book = apply_ops(&opened, &assets, vec![set_text("1!A1", "2024-01-02"), set_text("1!A2", "12:00"), set_text("1!A3", "100"), set_text("1!A4", "2024-01-02 12:00")]);
        let book = apply_ops(&book, &assets, vec![set_text("1!B1", "7"), set_text("1!B2", "8")]);
        let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let result = Package::open(&saved.bytes).unwrap();
        let xml = result.part(&part).unwrap();
        let doc = sheet::document(xml).unwrap();
        let raw = |address: &str| doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address))
            .and_then(|n| sheet::child(n, "v")).and_then(|n| n.text()).unwrap_or_else(|| panic!("missing numeric {address}: {}", String::from_utf8_lossy(xml))).to_owned();
        assert_eq!(raw("A1"), "43831");
        assert_eq!(raw("A2"), "0.5");
        assert_eq!(raw("A3"), "100");
        assert_eq!(raw("A4"), "43831.5");
        assert_eq!(raw("C1"), "1234567890123456", "editing other cells must not change imported precision");
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&reopened).unwrap()[0].cells["A1"].display, "2024-01-02");
    }
}

#[test]
fn cell_entry_grid_path_uses_the_same_conversion() {
    let assets = TestAssets::default();
    let book = new_book(&assets);
    let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetCellText { cell: "A1".into(), text: "12.5%".into(), confirmed: false })]);
    let cell = &sheets(&book).unwrap()[0].cells["A1"];
    assert_eq!(cell.numeric_value, Some(0.125));
    assert!(cell.number_format.contains('%'));
}

#[test]
fn cell_entry_long_numbers_use_fifteen_digits_in_fast_batch() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "1234567890123456"), set_text("1!A2", "9007199254740993"),
            set_text("1!A3", "123456789012345"), set_text("1!A4", "'1234567890123456"),
        ]);
        let cells = &sheets(&book).unwrap()[0].cells;
        assert_eq!(cells["A1"].numeric_value, Some(1234567890123450.0));
        assert_eq!(cells["A2"].numeric_value, Some(9007199254740990.0));
        assert_eq!(cells["A3"].numeric_value, Some(123456789012345.0));
        assert_eq!(cells["A4"].display, "1234567890123456");
    }
}

#[test]
fn cell_entry_table_headers_keep_reference_updates() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "Sales"), set_text("1!A2", "10"),
            serde_json::from_value(json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"create_table", "range":"A1:A2", "header":true, "name":"Table1"}})).unwrap(),
            set_text("1!C1", "=SUM(Table1[Sales])"),
        ]);
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "Revenue"), set_text("1!A2", "12.5%")]);
        let cells = &sheets(&book).unwrap()[0].cells;
        assert_eq!(cells["C1"].input, "=SUM(Table1[Revenue])");
        assert_eq!(cells["C1"].numeric_value, Some(0.125));
        let pkg = package_of(&book, &assets);
        let part = &sheet::parts(&pkg).unwrap()[0];
        let table = table_create::find_table(&pkg, part, "Table1").unwrap();
        assert_eq!(table_refs::read_table(&pkg, &table, "").unwrap().columns, ["Revenue"]);
    }
}

#[test]
fn cell_entry_validation_checks_the_converted_value() {
    let assets = TestAssets::default();
    let rule = serde_json::from_value(json!({"kind":{"type":"decimal","operator":"between","formulas":["0","1"]},"alert":{"style":"stop"}})).unwrap();
    let book = apply_ops(&new_book(&assets), &assets, vec![sheet_edit(OfficeEdit::SetDataValidation { range: "A1".into(), rule })]);
    let book = apply_ops(&book, &assets, vec![set_text("1!A1", "12.5%")]);
    assert_eq!(sheets(&book).unwrap()[0].cells["A1"].numeric_value, Some(0.125));
    assert!(refused(&book, &assets, vec![set_text("1!A1", "250%") ]));
    assert_eq!(sheets(&book).unwrap()[0].cells["A1"].numeric_value, Some(0.125));
}
