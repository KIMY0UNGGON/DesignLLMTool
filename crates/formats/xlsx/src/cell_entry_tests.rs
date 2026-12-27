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
            for (cell, expected) in [("A1", 45293.0), ("A2", 1234.5), ("A3", 0.125), ("A4", 1234.5), ("A5", 123.0), ("A6", 1234567890123450.0), ("A8", 123456789012345.0), ("A10", 45293.0), ("A11", 12345678901234500.0), ("A12", 9007199254740990.0), ("A13", 3.14159265358979)] {
                assert_eq!(cells[cell].numeric_value, Some(expected), "{kind:?} batch={batch} {cell}");
            }
            assert_eq!(cells["A7"].display, "1234567890123456");
            assert_eq!(cells["A7"].value_kind.as_deref(), Some("text"));
            assert_eq!(cells["A14"].display, "Item-1234567890123456");
            assert_eq!(cells["A15"].value_kind.as_deref(), Some("text"));
            assert_eq!(cells["A15"].display, "₩1,234.50");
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
    builtin_formats::with_locale("ko-KR", || {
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
    })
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
    let bytes = package_of(&book, &assets).encode().unwrap();
    assert!(entry_alert(&bytes, 0, 1, 1, "12.5%").unwrap().is_none());
    let rule = serde_json::from_value(json!({"kind":{"type":"custom","formula":"ISNUMBER(B1)"},"alert":{"style":"stop"}})).unwrap();
    let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetDataValidation { range: "B1".into(), rule })]);
    for text in ["'=1+1", "'2"] {
        assert!(refused(&book, &assets, vec![set_text("1!B1", text)]));
        assert!(refused(&book, &assets, vec![sheet_edit(OfficeEdit::SetCellText { cell: "B1".into(), text: text.into(), confirmed: false })]));
    }
    assert_eq!(sheets(&book).unwrap()[0].cells["A1"].numeric_value, Some(0.125));
}

fn reopen_entry(book: &Artifact, assets: &TestAssets, case: &str) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    let saved = WorkbookEngine.encode_native(book, &ctx).unwrap();
    if let Some(dir) = std::env::var_os("DLT_EXCEL_DUMP").filter(|_| book.kind == ArtifactKind::Xlsx) {
        let dir = std::path::PathBuf::from(dir).join("input-tools");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{case}.xlsx")), &saved.bytes).unwrap();
    }
    let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
    WorkbookEngine.open(&OpenInput { kind: book.kind, title: case.into(), asset }, &ctx).unwrap()
}

#[test]
fn excel_entry_types_formats_and_error_constants() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut ops = vec![
            sheet_edit(OfficeEdit::CellFormat { range: "B1:B2".into(), number_format: Some("0%".into()), wrap_text: None }),
            set_text("1!B1", "1/2"), set_text("1!B2", "12.5%"),
        ];
        let inputs = ["0 1/2", "1 1/2", "(1,234.50)", "1:30 PM", "12:30:45", "25:30", "Mar 2024", "1900-2-29",
            "2024.1.2", "1월 2일", "오후 1:30", "'001", "$1,234.50", "1:30:45 AM", "(123)", "오전 1:30", "Jan-2", "2-Jan", "Jan 2, 2024", "2-Jan-24", "2 Jan 2024", "$-1"];
        let errors = ["#DIV/0!", "#N/A", "#REF!", "#VALUE!", "#NAME?", "#NULL!", "#NUM!"];
        for (i, text) in inputs.iter().enumerate() { ops.push(set_text(&format!("1!A{}", i + 1), text)); }
        for (i, text) in errors.iter().enumerate() { ops.push(set_text(&format!("1!C{}", i + 1), text)); }
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, ops);
        let reopened = reopen_entry(&book, &assets, "125");
        let cells = &sheets(&reopened).unwrap()[0].cells;
        for (addr, value) in [("A1", 0.5), ("A2", 1.5), ("A3", -1234.5), ("A4", 0.5625), ("A6", 1.0625),
            ("A7", 45352.0), ("A8", 60.0), ("A13", 1234.5), ("A15", -123.0), ("A19", 45293.0), ("A20", 45293.0), ("A21", 45293.0), ("A22", -1.0), ("B1", 0.5)] {
            assert_eq!(cells[addr].numeric_value, Some(value), "{addr}");
        }
        for (addr, value) in [("A1", " 1/2"), ("A4", "1:30 PM"), ("A5", "12:30:45"), ("A6", "25:30:00"), ("A9", "2024.1.2"),
            ("A10", "1월 2일"), ("A11", "오후 1:30"), ("A12", "001"), ("A14", "1:30:45 AM"), ("A16", "오전 1:30"), ("B2", "13%")] {
            assert_eq!(cells[addr].display, value, "{addr}");
        }
        assert_eq!(cells["A17"].numeric_value, cells["A18"].numeric_value);
        assert!(cells["A17"].numeric_value.is_some());
        let pkg = package_of(&book, &assets);
        let doc = sheet::document(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).unwrap();
        let cell = |addr: &str| doc.descendants().find(|n| n.attribute("r") == Some(addr)).unwrap();
        for (i, text) in errors.iter().enumerate() {
            let addr = format!("C{}", i + 1);
            assert_eq!(cell(&addr).attribute("t"), Some("e"));
            assert_eq!(cells[&addr].display, *text);
        }
        let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
        let xfs = sheet::child(styles.root_element(), "cellXfs").unwrap();
        let xf = |addr: &str| xfs.children().filter(|n| n.is_element()).nth(cell(addr).attribute("s").unwrap().parse().unwrap()).unwrap();
        assert_eq!(xf("A12").attribute("quotePrefix"), Some("1"));
        let unquoted = apply_ops(&reopened, &assets, vec![set_text("1!A12", "42"), set_text("1!D1", "normal")]);
        assert_eq!(sheets(&unquoted).unwrap()[0].cells["A12"].numeric_value, Some(42.0));
        for (addr, id) in [("A1", "12"), ("A4", "18"), ("A5", "21"), ("A6", "46"), ("A7", "17"), ("A8", "14"), ("A17", "16")] {
            assert_eq!(xf(addr).attribute("numFmtId"), Some(id), "{addr}");
        }
    }
}

#[test]
fn excel_entry_fill_month_ends_ordinals_and_reference_edges() {
    builtin_formats::with_locale("ko-KR", || {
        let assets = TestAssets::default();
        let fill = |source: &str, dest: &str| sheet_edit(OfficeEdit::AutoFill { source: source.into(), destination: dest.into(), kind: AutoFillKind::Default });
        let book = apply_ops(&new_book(&assets), &assets, vec![
            set_text("1!A1", "2024-01-31"), set_text("1!A2", "2024-02-29"), fill("A1:A2", "A1:A5"),
            set_text("1!B1", "1st"), fill("B1", "B1:B23"), set_text("1!C6", "Q1"), fill("C6", "C1:C6"),
            set_text("1!H1", "Item001"), fill("H1", "D1:H1"), set_text("1!H2", "1위"), fill("H2", "D2:H2"),
            set_text("1!H3", "=SUM($A$3:A3)"), fill("H3", "D3:H3"), set_text("1!H4", "1분기"), fill("H4", "H4:H8"),
        ]);
        let reopened = reopen_entry(&book, &assets, "126");
        let cells = &sheets(&reopened).unwrap()[0].cells;
        for (addr, expected) in [("A3", "2024-03-31"), ("A4", "2024-04-30"), ("A5", "2024-05-31"), ("B2", "2nd"),
            ("B3", "3rd"), ("B11", "11th"), ("B13", "13th"), ("B21", "21st"), ("B22", "22nd"), ("B23", "23rd"),
            ("C5", "Q4"), ("C1", "Q4"), ("G1", "Item000"), ("D1", "Item003"), ("D2", "3위"), ("G3", "#REF!"), ("H8", "5분기")] {
            assert_eq!(cells[addr].display, expected, "{addr}");
        }
        assert_eq!(cells["G3"].input, "=SUM(#REF!)");
        assert_eq!(translate_formula(r#"=SUM(A1:$B$2)&"A1:B2""#, -1, 0).unwrap(), r#"=SUM(#REF!)&"A1:B2""#);
        assert_eq!(translate_formula("=SUM($A$3:XFD3)", 0, 1).unwrap(), "=SUM(#REF!)");
        assert_eq!(translate_formula("=SUM(A1:A1048576)", 1, 0).unwrap(), "=SUM(#REF!)");
    })
}

#[test]
fn excel_entry_relative_and_deleted_names_keep_the_original_formula() {
    let assets = TestAssets::default();
    let add = |name: &str, scope, refers_to: &str| sheet_edit(OfficeEdit::AddDefinedName {
        name: name.into(), scope, refers_to: refers_to.into(), hidden: false, comment: None,
    });
    let mut other = Page::new("other", Size::slide());
    other.name = Some("Other".into());
    let book = apply_ops(&new_book(&assets), &assets, vec![
        Operation::InsertPage { index: 1, page: other },
        set_text("1!D3", "34"), set_text("1!A3", "31"), set_text("1!C4", "43"),
        add("Prev", None, "Sheet1!A1048576"), add("LeftCell", None, "Sheet1!XFD1"),
        add("FixedCol", None, "Sheet1!$A1048576"), add("Rate", None, "Sheet1!$A$3"), add("Rate", Some(1), "Sheet1!$D$3"),
        set_text("1!D4", "=Prev"), set_text("1!D5", "=LeftCell"), set_text("1!C5", "53"), set_text("1!E4", "=FixedCol"),
        set_text("1!F1", "=Rate*2"), set_text("1!F2", "=Other!Rate"), set_text("2!F1", "=Rate"),
    ]);
    assert_eq!(sheets(&book).unwrap()[0].cells["F1"].display, "62");
    assert_eq!(sheets(&book).unwrap()[0].cells["F2"].display, "34");
    let delete = |scope| sheet_edit(OfficeEdit::DeleteDefinedName { name: "Rate".into(), scope });
    let local = apply_ops(&book, &assets, vec![delete(Some(1))]);
    let local = reopen_entry(&local, &assets, "127-local");
    assert_eq!(sheets(&local).unwrap()[0].cells["F2"].display, "#NAME?");
    assert_eq!(sheets(&local).unwrap()[1].cells["F1"].display, "31");
    let global = apply_ops(&book, &assets, vec![delete(None)]);
    let global = reopen_entry(&global, &assets, "127-global");
    let cells = &sheets(&global).unwrap()[0].cells;
    for (addr, value) in [("D4", "34"), ("D5", "53"), ("E4", "31"), ("F1", "#NAME?"), ("F2", "34")] {
        assert_eq!(cells[addr].display, value, "{addr}");
    }
    assert_eq!(cells["F1"].input, "=Rate*2");
    assert_eq!(cells["D4"].input, "=Prev");
    for (book, address) in [(&local, "F2"), (&global, "F1")] {
        let pkg = package_of(book, &assets);
        let doc = sheet::document(pkg.part(&sheet::parts(&pkg).unwrap()[0]).unwrap()).unwrap();
        let cell = doc.descendants().find(|n| n.attribute("r") == Some(address)).unwrap();
        assert_eq!(cell.attribute("t"), Some("e"));
        assert_eq!(sheet::child(cell, "v").unwrap().text(), Some("#NAME?"));
    }
}

#[test]
fn midb_caches_preserve_lone_utf16_units_and_literal_tokens() {
    // Excel 16, ko-KR. See docs/office/excel-final-polish-model.md.
    builtin_formats::with_locale("ko-KR", check_midb_caches);
}

fn check_midb_caches() {
    let cases = [
        ("=MIDB(A1,2,2)", "_xDE03_"),
        ("=MIDB(\"😃\",1,1)", "_xD83D_"),
        ("=MIDB(A2,1,7)", "_x005F_xDE03_"),
        ("=MIDB(A3,1,8)", "_x005F_xDE03__xD83D_"),
        ("=MIDB(A3,8,2)", "😃"),
        ("=MIDB(\"😃_xDE03_\",2,8)", "_xDE03__x005F_xDE03_"),
        ("=MIDB(\"😃\",2,2)", "_xDE03_"),
        ("=MIDB(\"😃😃\",2,2)", "_xDE03__xD83D_"),
        ("=MIDB(\"_xDE03_\",1,7)", "_x005F_xDE03_"),
        ("=MIDB(\"😃xDE03_\",2,7)", "_xDE03_xDE03_"),
        ("=MIDB(\"😃x0041_\",2,7)", "_xDE03_x0041_"),
        ("=LEFT(\"A😃B\",2)", "A😃"),
        ("=RIGHT(\"A😃B\",2)", "😃B"),
        ("=LEFT(\"😃😃A\",2)", "😃😃"),
        ("=RIGHT(\"😃😃A\",2)", "😃A"),
        ("=MID(\"A😃B\",2,1)", "_xD83D_"),
        ("=REPLACE(\"A😃B\",1,2,\"X\")", "X_xDE03_B"),
        ("=REPLACEB(\"A😃B\",1,2,\"X\")", "X_xDE03_B"),
        ("=REPLACE(\"한😃B\",3,0,\"Y\")", "한_xD83D_Y_xDE03_B"),
        ("=REPLACEB(\"한😃B\",4,0,\"Y\")", "한_xD83D_Y_xDE03_B"),
        ("=B1", "_xDE03_"),
        ("=$B$21", "_xDE03_"),
        ("=B3", "_x005F_xDE03_"),
        ("=REPLACEB(\"한😃B\",2,0,\"Y\")", " Y"),
        ("=REPLACEB(\"A한C\",3,0,\"Y\")", "A Y"),
        ("=REPLACEB(\"한자\",4,0,\"Y\")", "한자Y"),
        ("=REPLACEB(\"漢字B\",4,0,\"\")", "漢 "),
        ("=REPLACEB(\"한😃B\",4,0,\"\")", "한😃B"),
    ];
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut ops = vec![set_text("1!A1", "😃"), set_text("1!A2", "_xDE03_"), set_text("1!A3", "_xDE03_😃")];
        for (i, (formula, _)) in cases.iter().enumerate() {
            ops.push(set_text(&format!("1!B{}", i + 1), formula));
        }
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, ops);
        let mut pkg = package_of(&book, &assets);
        let xml = sheet_xml_of(&book, &assets);
        let doc = sheet::document(xml.as_bytes()).unwrap();
        for (i, (formula, expected)) in cases.iter().enumerate() {
            let addr = format!("B{}", i + 1);
            let cell = doc.descendants().find(|n| n.attribute("r") == Some(&addr)).unwrap();
            let stored = formula[1..].replace("_xDE03_", "_x005F_xDE03_");
            assert_eq!(sheet::child(cell, "f").unwrap().text(), Some(stored.as_str()));
            assert_eq!(sheets(&book).unwrap()[0].cells[&addr].input, *formula);
            assert_eq!(sheet::child(cell, "v").unwrap().text(), Some(*expected), "{formula}");
        }
        calc::set_mode(&mut pkg, WorkbookCalcMode::Manual).unwrap();
        let (model, state) = read_calc(&pkg.encode().unwrap(), Some(&BTreeSet::new())).unwrap();
        assert!(!state.pending);
        assert_eq!(model.get_formatted_cell_value(0, 11, 2).unwrap(), "_xDE03_x0041_");
        // An old literal cache is distinct even when the new result looks identical in a Rust string.
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let old = xml.replacen(">_xDE03_</v>", ">_x005F_xDE03_</v>", 1);
        assert_ne!(old, xml);
        pkg.set_part(&part, old.as_bytes().to_vec()).unwrap();
        let (_, state) = read_calc(&pkg.encode().unwrap(), Some(&BTreeSet::new())).unwrap();
        assert!(state.pending);
        assert_eq!(pkg.part(&part).unwrap(), old.as_bytes());
    }
}

#[test]
fn excel_entry_xstring_roundtrip_cells_caches_and_literal_tokens() {
    let controls: String = (0..32).map(char::from).collect();
    let literal = "_x0007_한글_x005F_x0007_&<>";
    let text = format!("{controls}{literal}");
    assert_eq!(sheet::decode_xstring(&sheet::encode_xstring(&text)), text);
    assert_eq!(sheet::encode_xstring("\t\n\r_x0007_\x07"), "\t\n\r_x005F_x0007__x0007_");
    assert_eq!(sheet::decode_xstring("_x005F_x0007_"), "_x0007_");
    for token in ["_xD800_", "_xDE03_", "_xDFFF_"] {
        assert_eq!(sheet::encode_xstring(token), format!("_x005F_{}", &token[1..]));
        assert_eq!(sheet::decode_xstring(&sheet::encode_xstring(token)), token);
    }
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "a\x07b"), set_text("1!A2", literal), set_text("1!A3", &text),
            set_text("1!B1", "=LEN(A1)"), set_text("1!B2", "=CLEAN(A1)"), set_text("1!B3", "=FIND(\"b\",A1)"),
            set_text("1!C1", "=CHAR(1)"), set_text("1!C2", "=UNICHAR(TRUE)"), set_text("1!C3", "=PROPER(A1)"),
            set_text("1!D1", "=A2"), set_text("1!D2", "=LEN(A3)"), set_text("1!D3", "=UPPER(A1)"),
        ]);
        let reopened = reopen_entry(&book, &assets, "167");
        let book = apply_ops(&reopened, &assets, vec![set_text("1!H1", "touch")]);
        let cells = &sheets(&book).unwrap()[0].cells;
        for (addr, expected) in [("A1", "a\x07b"), ("A2", literal), ("A3", text.as_str()), ("B1", "3"), ("B2", "ab"),
            ("B3", "3"), ("C1", "\x01"), ("C2", "\x01"), ("C3", "A\x07B"), ("D1", literal), ("D3", "A\x07B")] {
            assert_eq!(cells[addr].display, expected, "{addr}");
        }
        assert_eq!(cells["D2"].numeric_value, Some(text.encode_utf16().count() as f64));
        let xml = sheet_xml_of(&book, &assets);
        assert!(xml.contains("A_x0007_B") && xml.contains("_x0001_") && xml.contains("_x005F_x0007_"));
        let mut pkg = package_of(&book, &assets);
        calc::set_mode(&mut pkg, WorkbookCalcMode::Manual).unwrap();
        let (model, state) = read_calc(&pkg.encode().unwrap(), Some(&BTreeSet::new())).unwrap();
        assert!(!state.pending);
        assert_eq!(model.get_formatted_cell_value(0, 1, 3).unwrap(), "\x01");
        assert_eq!(model.get_formatted_cell_value(0, 1, 4).unwrap(), literal);
        pkg.set_part("xl/sharedStrings.xml", br#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><r><t>a_x0007_</t></r><r><t>b</t></r><rPh><t>ignored</t></rPh></si></sst>"#.to_vec()).unwrap();
        let strings = sheet::SharedStrings::default();
        assert_eq!(strings.get(&pkg, 0).unwrap(), "a\x07b");
        assert!(strings.get(&pkg, 1).is_err());
    }
}
