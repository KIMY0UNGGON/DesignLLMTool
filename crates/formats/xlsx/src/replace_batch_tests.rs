use super::*;
use designllm_contracts::{FindLookIn, FindOptions};

#[test]
fn scale_audit_shared_strings_in_formula_preparation_and_replace() {
    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let mut strings = format!(r#"<sst xmlns="{NS}">"#);
    let mut rows = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    for i in 1..=512 {
        strings.push_str(&format!("<si><t>문자{i}</t></si>"));
        rows.push_str(&format!(r#"<row r="{i}"><c r="A{i}" t="s"><v>{}</v></c><c r="B{i}"><f>LEN(A{i})</f><v>0</v></c></row>"#, 512 - i));
    }
    strings.push_str("</sst>");
    rows.push_str("</sheetData></worksheet>");
    pkg.set_part("xl/sharedStrings.xml", strings.as_bytes().to_vec()).unwrap();
    pkg.set_part(&part, rows.as_bytes().to_vec()).unwrap();

    sheet::SHARED_PARSES.set(0);
    assert_eq!(replace::replace(&mut pkg, &part, None, "absent", "new", &FindOptions::default()).unwrap(), 0);
    assert_eq!(pkg.part(&part).unwrap(), rows.as_bytes());
    assert_eq!(pkg.part("xl/sharedStrings.xml").unwrap(), strings.as_bytes());
    assert_eq!(sheet::SHARED_PARSES.get(), 2, "one per formula preparation and search");
}

#[test]
fn replace_displayed_formatted_numbers_and_future_formulas() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "1234.5"), set_text("1!A2", "0.125"), set_text("1!A3", "1234.5"), set_text("1!A4", "5"), set_text("1!A5", "45292"),
            set_text("1!B1", "=AGGREGATE(9,6,A1:A2)"), set_text("1!B2", "=IFNA(A1,0)"),
            sheet_edit(OfficeEdit::CellFormat { range: "A1".into(), number_format: Some("#,##0.00".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "A2".into(), number_format: Some("0.0%".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "A3".into(), number_format: Some("\"₩\"#,##0.00".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "A4".into(), number_format: Some("0.00\" kg\"".into()), wrap_text: None }),
            sheet_edit(OfficeEdit::CellFormat { range: "A5".into(), number_format: Some("yyyy-mm-dd".into()), wrap_text: None }),
        ]);
        let edit = |find: &str, replacement: &str, look_in| sheet_edit(OfficeEdit::ReplaceText {
            range: None, find: find.into(), replace: replacement.into(),
            options: FindOptions { look_in, entire_cell: look_in == FindLookIn::Values, ..Default::default() },
        });
        let unchanged = WorkbookEngine.prepare_change(&book, &[edit("_xlfn.", "", FindLookIn::Formulas)], &ctx).unwrap();
        assert!(unchanged.changed_ids.is_empty());
        let unchanged = WorkbookEngine.prepare_change(&book, &[edit("1,234.50", "1234.50", FindLookIn::Values)], &ctx).unwrap();
        assert!(unchanged.changed_ids.is_empty());
        let book = apply_ops(&book, &assets, vec![edit("1,234.50", "2,000.25", FindLookIn::Values)]);
        let book = apply_ops(&book, &assets, vec![edit("12.5%", "20.0%", FindLookIn::Values)]);
        let book = apply_ops(&book, &assets, vec![edit("₩1,234.50", "₩3,000.25", FindLookIn::Values)]);
        let book = apply_ops(&book, &assets, vec![edit("5.00 kg", "6.50 kg", FindLookIn::Values)]);
        let book = apply_ops(&book, &assets, vec![edit("2024-01-01", "2024-01-02", FindLookIn::Values)]);
        let book = apply_ops(&book, &assets, vec![edit("AGGREGATE", "SUM", FindLookIn::Formulas)]);
        let s = &sheets(&book).unwrap()[0];
        assert_eq!(s.cells["A1"].display, "2,000.25");
        assert_eq!(s.cells["A2"].display, "20.0%");
        assert_eq!(s.cells["A3"].numeric_value, Some(3000.25));
        assert_eq!(s.cells["A4"].numeric_value, Some(6.5));
        assert_eq!(s.cells["A5"].numeric_value, Some(45293.0));
        assert_eq!(s.cells["B1"].input, "=SUM(9,6,A1:A2)");
        let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        let s = &sheets(&reopened).unwrap()[0];
        assert_eq!(s.cells["A1"].display, "2,000.25");
        assert_eq!(s.cells["A2"].display, "20.0%");
        assert_eq!(s.cells["A3"].numeric_value, Some(3000.25));
        assert_eq!(s.cells["A4"].numeric_value, Some(6.5));
        assert_eq!(s.cells["A5"].numeric_value, Some(45293.0));
        assert_eq!(s.cells["B1"].input, "=SUM(9,6,A1:A2)");
    }
}

#[test]
fn replace_notes_preserves_author_visibility_and_threaded_fallbacks() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            sheet_edit(OfficeEdit::SetCellNote { cell: "A1".into(), author: "Alice".into(), text: "old note".into() }),
            sheet_edit(OfficeEdit::ThreadedComment { cell: "B2".into(), change: designllm_contracts::WorkbookThreadChange::Create { author: "Bob".into(), text: "old thread".into() } }),
        ]);
        let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ReplaceText {
            range: None, find: "old".into(), replace: "new".into(),
            options: FindOptions { look_in: FindLookIn::Notes, ..Default::default() },
        })]);
        let note = &sheets(&book).unwrap()[0].notes["A1"];
        assert_eq!((&*note.author, &*note.text, note.visible), ("Alice", "new note", false));
        assert_eq!(sheets(&book).unwrap()[0].threads["B2"].messages[0].text, "old thread");
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&reopened).unwrap()[0].notes["A1"].text, "new note");
        assert_eq!(sheets(&reopened).unwrap()[0].threads["B2"].messages[0].text, "old thread");
    }
}

#[test]
fn replace_shared_formula_follower_is_rejected_without_losing_formula() {
    let mut pkg = Package::open(&blank().unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="str"><f t="shared" si="0" ref="A1:A2">&quot;old&quot;</f><v>old</v></c></row><row r="2"><c r="A2" t="str"><f t="shared" si="0"/><v>old</v></c></row></sheetData></worksheet>"#;
    pkg.set_part(&part, xml.to_vec()).unwrap();
    let options = FindOptions { look_in: FindLookIn::Formulas, ..Default::default() };
    assert!(replace::replace(&mut pkg, &part, Some(((2, 1), (2, 1))), "old", "new", &options).is_err());
    assert_eq!(pkg.part(&part).unwrap(), xml);
}

#[test]
fn replace_notes_with_multiple_format_runs_rejects_without_partial_changes() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            sheet_edit(OfficeEdit::SetCellNote { cell: "A1".into(), author: "Alice".into(), text: "old one".into() }),
            sheet_edit(OfficeEdit::SetCellNote { cell: "B1".into(), author: "Alice".into(), text: "old two".into() }),
        ]);
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let comments = notes::target(&pkg, &part, notes::COMMENTS).unwrap().unwrap();
        let bytes = pkg.part(&comments).unwrap().to_vec();
        let doc = sheet::document(&bytes).unwrap();
        let note = doc.descendants().find(|n| n.tag_name().name() == "comment" && n.attribute("ref") == Some("B1")).unwrap();
        let text = sheet::child(note, "text").unwrap();
        let rich = r#"<text xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><r><rPr><b/></rPr><t>old </t></r><r><t>two</t></r></text>"#;
        let bytes = designllm_package::xml::apply_checked(&bytes, vec![designllm_package::xml::replace_element(&text.range(), rich)]).unwrap();
        pkg.set_part(&comments, bytes).unwrap();
        let original = pkg.encode().unwrap();
        let asset = assets.put(&original, mime(kind)).unwrap();
        let book = WorkbookEngine.open(&OpenInput { kind, title: "rich".into(), asset }, &ctx).unwrap();
        let edit = sheet_edit(OfficeEdit::ReplaceText { range: None, find: "old".into(), replace: "new".into(), options: FindOptions { look_in: FindLookIn::Notes, ..Default::default() } });
        assert!(WorkbookEngine.prepare_change(&book, &[edit], &ctx).is_err());
        assert_eq!(assets.read(&native(&book).unwrap().asset).unwrap(), original);
    }
}

#[test]
fn replace_reports_only_actual_cells() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!A1", "old"), set_text("1!A2", "OLD"), set_text("1!A3", "=\"old\""),
        ]);
        let edit = |find: &str, replace: &str| sheet_edit(OfficeEdit::ReplaceText {
            range: None, find: find.into(), replace: replace.into(),
            options: FindOptions { look_in: FindLookIn::Values, ..Default::default() },
        });
        let unchanged = WorkbookEngine.prepare_change(&book, &[edit("missing", "new")], &ctx).unwrap();
        assert!(unchanged.changed_ids.is_empty(), "no matching cells");
        assert_eq!(unchanged.diagnostics.iter().find(|d| d.code == "WORKBOOK_REPLACE_COUNT").unwrap().params["count"], 0);
        assert_eq!(serde_json::to_value(&unchanged.artifact).unwrap(), serde_json::to_value(&book).unwrap(), "no-op keeps the artifact unchanged");
        let changed = WorkbookEngine.prepare_change(&book, &[edit("old", "new")], &ctx).unwrap();
        assert_eq!(changed.changed_ids, ["1!A1", "1!A2", "1!A3"]);
        let sheet = &sheets(&changed.artifact).unwrap()[0];
        assert_eq!(sheet.cells["A1"].display, "new");
        assert_eq!(sheet.cells["A2"].display, "new");
        assert_eq!(sheet.cells["A3"].input, "=\"new\"");
    }
}

#[test]
fn replace_searches_literals_in_formula_mode_and_numeric_values() {
    let assets = TestAssets::default();
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let book = apply_ops(&new_book(&assets), &assets, vec![set_text("1!A1", "old"), set_text("1!A2", "123")]);
    let edit = |find: &str, replace: &str, look_in| sheet_edit(OfficeEdit::ReplaceText {
        range: None, find: find.into(), replace: replace.into(),
        options: FindOptions { look_in, ..Default::default() },
    });
    let changed = WorkbookEngine.prepare_change(&book, &[edit("old", "new", FindLookIn::Formulas)], &ctx).unwrap();
    assert_eq!(changed.changed_ids, ["1!A1"]);
    assert_eq!(sheets(&changed.artifact).unwrap()[0].cells["A1"].display, "new");
    let changed = WorkbookEngine.prepare_change(&changed.artifact, &[edit("123", "321", FindLookIn::Values)], &ctx).unwrap();
    assert_eq!(changed.changed_ids, ["1!A2"]);
    assert_eq!(sheets(&changed.artifact).unwrap()[0].cells["A2"].display, "321");
}

#[test]
fn batch_preserves_order_and_duplicate_addresses() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
            set_text("1!B2", "first"), set_text("1!A1", "7"), set_text("1!B2", "last"),
            set_text("1!A2", "=A1+1"),
        ]);
        let sheet = &sheets(&book).unwrap()[0];
        assert_eq!(sheet.cells["B2"].display, "last");
        assert_eq!(sheet.cells["A2"].display, "8");
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let opened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&opened).unwrap()[0].cells["B2"].display, "last");
        assert_eq!(sheets(&opened).unwrap()[0].cells["A2"].display, "8");
    }
}

#[test]
fn batch_existing_cells_and_multiple_sheets_matches_sequential_edits() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let mut page = Page::new("second", Size::slide());
        page.name = Some("Second".into());
        let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![Operation::InsertPage { index: 1, page }]);
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "old"), set_text("1!C1", "untouched"), set_text("2!B2", "4")]);
        let book = apply_ops(&book, &assets, vec![Operation::SetStyle { node_ids: vec!["1!A1".into()], patch: StylePatch { bold: Some(true), ..Default::default() } }]);
        let pkg = package_of(&book, &assets);
        let part = &sheet::parts(&pkg).unwrap()[0];
        let cells = vec![("A1".to_owned(), 1, 1, "new".to_owned()), ("B1".to_owned(), 1, 2, "<x>".to_owned())];
        assert!(sheet::set_cells(&pkg, part, &cells).unwrap().is_some(), "existing sheet uses the fast path");
        let edits = vec![set_text("1!A1", "new"), set_text("2!B2", "9"), set_text("1!B1", "<x>"), set_text("2!A3", "=B2+1")];
        let batched = apply_ops(&book, &assets, edits.clone());
        let sequential = edits.into_iter().fold(book, |book, edit| apply_ops(&book, &assets, vec![edit]));
        for (actual, expected) in sheets(&batched).unwrap().iter().zip(sheets(&sequential).unwrap()) {
            assert_eq!(serde_json::to_value(&actual.cells).unwrap(), serde_json::to_value(&expected.cells).unwrap());
        }
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let saved = WorkbookEngine.encode_native(&batched, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&reopened).unwrap()[1].cells["A3"].display, "10");
    }
}

#[test]
fn batch_keeps_protected_sheet_rejection() {
    let assets = TestAssets::default();
    let book = apply_ops(&new_book(&assets), &assets, vec![set_text("1!A1", "old")]);
    let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ProtectSheet { password: None, allow: Default::default() })]);
    let pkg = package_of(&book, &assets);
    let part = &sheet::parts(&pkg).unwrap()[0];
    let cells = vec![("A1".to_owned(), 1, 1, "new".to_owned()), ("B1".to_owned(), 1, 2, "new".to_owned())];
    assert!(sheet::set_cells(&pkg, part, &cells).unwrap().is_none());
    assert!(refused(&book, &assets, vec![set_text("1!A1", "new"), set_text("1!B1", "new")]));
    assert_eq!(sheets(&book).unwrap()[0].cells["A1"].display, "old");
}

#[test]
fn replace_table_header_updates_structured_references() {
  for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
    let assets = TestAssets::default();
    let mut other = Page::new("other", Size::slide());
    other.name = Some("Other".into());
    let book = apply_ops(&new_book_of_kind(&assets, kind), &assets, vec![
        Operation::InsertPage { index: 1, page: other },
        set_text("1!A1", "Sales"), set_text("1!A2", "10"),
        serde_json::from_value(json!({"op":"edit_office_object", "object_id":"1", "edit":{"action":"create_table", "range":"A1:A2", "header":true, "name":"Table1"}})).unwrap(),
        set_text("1!C1", "=SUM(Table1[Sales])"),
        set_text("2!C1", "=SUM(20,1)"),
    ]);
    let inspected = WorkbookEngine.inspect(&book, &["1!C1".into()]).unwrap();
    let input = inspected[0]["cell"]["input"].as_str().unwrap();
    assert_eq!(input, "=SUM(Table1[Sales])");
    let book = apply_ops(&book, &assets, vec![set_text("1!C1", input), set_text("1!A2", "20")]);
    let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
    let changed = WorkbookEngine.prepare_change(&book, &[sheet_edit(OfficeEdit::ReplaceText {
        range: Some("A1".into()), find: "Sales".into(), replace: "Revenue".into(),
        options: FindOptions { look_in: FindLookIn::Values, ..Default::default() },
    })], &ctx).unwrap();
    assert_eq!(changed.changed_ids, ["1!A1", "1!C1"]);
    assert_eq!(changed.diagnostics.iter().find(|d| d.code == "WORKBOOK_REPLACE_COUNT").unwrap().params["count"], 1);
    let book = changed.artifact;
    let pkg = package_of(&book, &assets);
    let part = &sheet::parts(&pkg).unwrap()[0];
    let table = table_create::find_table(&pkg, part, "Table1").unwrap();
    assert_eq!(table_refs::read_table(&pkg, &table, "").unwrap().columns, ["Revenue"]);
    assert!(sheet_xml_of(&book, &assets).contains("SUM(Table1[Revenue])"));
    let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
    let saved_pkg = Package::open(&saved.bytes).unwrap();
    let saved_part = &sheet::parts(&saved_pkg).unwrap()[0];
    let saved_table = table_create::find_table(&saved_pkg, saved_part, "Table1").unwrap();
    assert_eq!(table_refs::read_table(&saved_pkg, &saved_table, "").unwrap().columns, ["Revenue"]);
    assert!(std::str::from_utf8(saved_pkg.part(saved_part).unwrap()).unwrap().contains("SUM(Table1[Revenue])"));
    let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
    let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
    assert_eq!(sheets(&reopened).unwrap()[0].cells["C1"].display, "20");
    assert_eq!(sheets(&reopened).unwrap()[0].cells["C1"].input, "=SUM(Table1[Revenue])");
    assert_eq!(sheets(&reopened).unwrap()[1].cells["C1"].input, "=SUM(20,1)");
    assert_eq!(sheets(&reopened).unwrap()[1].cells["C1"].display, "21");
    assert!(refused(&reopened, &assets, vec![sheet_edit(OfficeEdit::ReplaceText {
        range: Some("A1".into()), find: "Revenue".into(), replace: "".into(),
        options: FindOptions { look_in: FindLookIn::Values, ..Default::default() },
    })]));
  }
}

#[test]
fn structured_shared_formula_inputs_follow_relative_references() {
    let assets = TestAssets::default();
    let book = apply_ops(&new_book(&assets), &assets, vec![set_text("1!C1", "=1"), set_text("1!C2", "=2")]);
    let mut view = sheets(&book).unwrap()[0].clone();
    let source = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
      <row r="1"><c r="C1"><f t="shared" si="0" ref="C1:C2">SUM(Table1[Sales])+A1</f></c></row>
      <row r="2"><c r="C2"><f t="shared" si="0"/></c></row>
    </sheetData></worksheet>"#;
    let doc = sheet::document(source).unwrap();
    sheet::restore_formula_inputs(doc.root_element(), &mut view, 0, None, &[], &[]).unwrap();
    assert_eq!(view.cells["C1"].input, "=SUM(Table1[Sales])+A1");
    assert_eq!(view.cells["C2"].input, "=SUM(Table1[Sales])+A2");
}
