use super::*;

#[test]
fn unsaved_formula_preview_uses_real_workbook_without_changing_it() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "preview".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!B1", "original")]);
        let original = assets.read(&native(&book).unwrap().asset).unwrap();
        for formula in ["=SUM(A1:A2)", "=AGGREGATE(9,6,A1:A2)", "=DOLLAR(A1,2)"] {
            let request = WorkbookEvaluateStep { sheet: 1, cell: "B1".into(), step: 0, formula: Some(formula.into()) };
            let preview = WorkbookEngine.evaluate_step(&book, &ctx, &request).unwrap();
            let edited = apply_ops(&book, &assets, vec![set_text("1!B1", formula)]);
            assert_eq!(preview.value.as_deref(), Some(sheets(&edited).unwrap()[0].cells["B1"].display.as_str()), "{kind:?}: {formula}");
            assert_eq!(sheets(&book).unwrap()[0].cells["B1"].input, "original");
            assert_eq!(assets.read(&native(&book).unwrap().asset).unwrap(), original);
        }
        let invalid = WorkbookEvaluateStep { sheet: 1, cell: "B1".into(), step: 0, formula: Some("plain text".into()) };
        assert!(WorkbookEngine.evaluate_step(&book, &ctx, &invalid).is_err());
    }
}

#[test]
fn unsaved_formula_preview_respects_manual_calculation_cache() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "preview".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "1"), set_text("1!A2", "2"), set_text("1!C1", "=SUM(A1:A2)")]);
        for (mode, expected) in [(WorkbookCalcMode::Automatic, "13"), (WorkbookCalcMode::Manual, "4")] {
            let changed = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SetCalcMode { mode })]);
            let changed = apply_ops(&changed, &assets, vec![set_text("1!A1", "10")]);
            let request = WorkbookEvaluateStep { sheet: 1, cell: "B1".into(), step: 0, formula: Some("=C1+1".into()) };
            let preview = WorkbookEngine.evaluate_step(&changed, &ctx, &request).unwrap();
            let committed = apply_ops(&changed, &assets, vec![set_text("1!B1", "=C1+1")]);
            assert_eq!(preview.value.as_deref(), Some(expected), "{kind:?} {mode:?}");
            assert_eq!(sheets(&committed).unwrap()[0].cells["B1"].display, expected);
        }
    }
}

#[test]
fn text_to_columns_dym_preserves_date_with_and_without_delimiters() {
    builtin_formats::with_locale("ko-KR", || {
        use designllm_contracts::text_to_columns::TextColumnFormat;
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            for other in [Some("|".to_owned()), None] {
                let assets = TestAssets::default();
                let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
                let book = WorkbookEngine.create(&CreateRequest { kind, title: "dates".into(), size: None, template: None }, &ctx).unwrap();
                let book = apply_ops(&book, &assets, vec![set_text("1!A1", "2026/5")]);
                assert_eq!(sheets(&book).unwrap()[0].cells["A1"].value_kind.as_deref(), Some("text"));
                let split = TextSplit::Delimited { tab: false, semicolon: false, comma: false, space: false, other, consecutive: false, qualifier: None };
                let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::TextToColumns { range: "A1:A1".into(), split, columns: vec![TextColumnFormat::Dym] })]);
                let cell = &sheets(&book).unwrap()[0].cells["A1"];
                assert_eq!(cell.numeric_value, Some(46162.0), "{kind:?}");
                assert_eq!(cell.number_format, "yyyy-mm-dd", "{kind:?}");
            }
        }
    })
}

#[test]
fn negative_data_bar_options_survive_save_and_reopen() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "bars".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "-10"), set_text("1!A2", "20")]);
        let options = WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Automatic, axis_color: Some("#000000".into()), negative_fill_color: Some("#FF0000".into()), ..Default::default() };
        let rule = WorkbookCfRule { priority: 1, stop_if_true: false, format: None, kind: WorkbookCfKind::DataBar {
            min: WorkbookCfPoint { kind: "min".into(), value: String::new(), gte: true },
            max: WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true },
            color: "#638EC6".into(), show_value: true, options: Some(options.clone()),
        } };
        let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::AddConditionalFormat { range: "A1:A2".into(), rule })]);
        let encoded = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let asset = assets.put(&encoded.bytes, &encoded.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        let view = sheets(&reopened).unwrap();
        let WorkbookCfKind::DataBar { options: actual, .. } = &view[0].conditional_formats[0].rules[0].kind else { panic!("not a data bar") };
        assert_eq!(actual.as_ref(), Some(&options), "{kind:?}");
    }
}

#[test]
fn protection_respects_formatting_and_existing_filter_allowances() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "protection".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "Header"), set_text("1!A2", "1"), set_text("1!A3", "2"), sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:A3".into(), enabled: true })]);
        let locked = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ProtectSheet { password: None, allow: SheetAllowances::default() })]);
        let allow = SheetAllowances { format_cells: true, format_rows: true, format_columns: true, autofilter: true, ..Default::default() };
        let allowed = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ProtectSheet { password: None, allow })]);
        let edits = [
            OfficeEdit::CellFormat { range: "A2".into(), number_format: Some("0.00".into()), wrap_text: None },
            OfficeEdit::RowHeight { row: 1, height: 25.0 },
            OfficeEdit::ColumnWidth { column: 0, width: 15.0 },
            OfficeEdit::SetRowsHidden { row: 1, count: 1, hidden: true },
            OfficeEdit::SetColumnsHidden { column: 0, count: 1, hidden: true },
            OfficeEdit::ApplyFilter { range: "A1:A3".into(), column: 0, criteria: FilterCriteria::Values { values: vec!["1".into()], blanks: false } },
        ];
        for edit in edits {
            assert!(refused(&locked, &assets, vec![sheet_edit(edit.clone())]), "{kind:?} {edit:?}");
            let result = WorkbookEngine.prepare_change(&allowed, &[sheet_edit(edit.clone())], &ctx).unwrap_or_else(|e| panic!("{kind:?} {edit:?}: {e:?}"));
            let encoded = WorkbookEngine.encode_native(&result.artifact, &ctx).unwrap();
            let asset = assets.put(&encoded.bytes, &encoded.mime).unwrap();
            WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        }
        assert!(refused(&allowed, &assets, vec![set_text("1!A2", "3")]));
        assert!(refused(&allowed, &assets, vec![sheet_edit(OfficeEdit::SetAutoFilter { range: "A1:A3".into(), enabled: false })]));
    }
}

#[test]
fn protected_unlocked_cells_sort_and_reopen_in_both_formats() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "sort".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "2"), set_text("1!A2", "1")]);
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
        let doc = sheet::document(&styles).unwrap();
        let xfs = doc.descendants().find(|n| n.tag_name().name() == "cellXfs").unwrap();
        let index = xfs.children().filter(|n| n.tag_name().name() == "xf").count();
        let edits = vec![
            designllm_package::xml::set_attribute(&styles, &xfs.range(), "count", &(index + 1).to_string()).unwrap(),
            designllm_package::xml::insert_child(&styles, &xfs.range(), None, r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="0"/></xf>"#).unwrap(),
        ];
        pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&styles, edits).unwrap()).unwrap();
        style::set_index(&mut pkg, &part, ((1, 1), (2, 1)), index).unwrap();
        protect::protect_sheet(&mut pkg, &part, None, &SheetAllowances { sort: true, ..Default::default() }).unwrap();
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let book = WorkbookEngine.open(&OpenInput { kind, title: "protected".into(), asset }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SortRange { range: "A1:A2".into(), key_column: 1, descending: false, header: false })]);
        let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&reopened).unwrap()[0].cells["A1"].display, "1", "{kind:?}");
        assert!(refused(&reopened, &assets, vec![set_text("1!B1", "locked")]));
    }
}
