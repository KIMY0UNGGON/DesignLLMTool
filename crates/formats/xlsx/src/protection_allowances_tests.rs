use super::*;

fn fixture(kind: ArtifactKind, assets: &TestAssets, allow: SheetAllowances) -> Artifact {
    let ctx = EngineContext { assets, renderer: &NoRenderer };
    let book = WorkbookEngine.create(&CreateRequest { kind, title: "protected".into(), size: None, template: None }, &ctx).unwrap();
    let mut pkg = package_of(&book, assets);
    let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
    let doc = sheet::document(&styles).unwrap();
    let xfs = doc.descendants().find(|n| n.tag_name().name() == "cellXfs").unwrap();
    let index = xfs.children().filter(|n| n.tag_name().name() == "xf").count();
    let edits = vec![
        designllm_package::xml::set_attribute(&styles, &xfs.range(), "count", &(index + 1).to_string()).unwrap(),
        designllm_package::xml::insert_child(&styles, &xfs.range(), None, r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="0"/></xf>"#).unwrap(),
    ];
    pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&styles, edits).unwrap()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let xml = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="1" max="2" style="{index}" width="20" customWidth="1"/></cols><sheetData><row r="1" s="{index}" customFormat="1" ht="25" customHeight="1"><c r="A1" s="{index}"><v>2</v></c><c r="B1" s="{index}"><v>10</v></c></row><row r="2"><c r="A2" s="{index}"><v>1</v></c><c r="B2" s="0"><v>20</v></c></row></sheetData></worksheet>"#);
    pkg.set_part(&part, xml.into_bytes()).unwrap();
    protect::protect_sheet(&mut pkg, &part, None, &allow).unwrap();
    let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
    WorkbookEngine.open(&OpenInput { kind, title: "protected".into(), asset }, &ctx).unwrap()
}

#[test]
fn protected_insertions_require_the_matching_permission_and_keep_existing_cells() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let locked = fixture(kind, &assets, SheetAllowances::default());
        let allowed = fixture(kind, &assets, SheetAllowances { insert_rows: true, insert_columns: true, ..Default::default() });
        assert!(refused(&allowed, &assets, vec![sheet_edit(OfficeEdit::InsertRows { row: 1, count: 100_001, above: false })]));
        for (edit, moved) in [(OfficeEdit::InsertRows { row: 1, count: 1, above: false }, "A3"), (OfficeEdit::InsertColumns { column: 1, count: 1 }, "C2")] {
            assert!(refused(&locked, &assets, vec![sheet_edit(edit.clone())]), "{kind:?} {edit:?}");
            let changed = apply_ops(&allowed, &assets, vec![sheet_edit(edit)]);
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let saved = WorkbookEngine.encode_native(&changed, &ctx).unwrap();
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
            assert_eq!(sheets(&reopened).unwrap()[0].cells[moved].display, if moved == "A3" { "1" } else { "20" });
            assert_eq!(refused(&reopened, &assets, vec![set_text(&format!("1!{moved}"), "changed")]), moved == "C2");
            let inherited = if moved == "A3" { "1!C2" } else { "1!B3" };
            assert!(!refused(&reopened, &assets, vec![set_text(inherited, "unlocked")]), "{kind:?} {inherited}");
        }
    }
}

#[test]
fn first_row_and_column_insertions_do_not_unlock_new_default_cells() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = fixture(kind, &assets, SheetAllowances { insert_rows: true, insert_columns: true, ..Default::default() });
        let row = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::InsertRows { row: 0, count: 1, above: false })]);
        assert!(refused(&row, &assets, vec![set_text("1!C1", "locked")]));
        assert!(!refused(&row, &assets, vec![set_text("1!A2", "unlocked")]));
        let col = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::InsertColumns { column: 0, count: 1 })]);
        assert!(refused(&col, &assets, vec![set_text("1!A3", "locked")]));
        assert!(!refused(&col, &assets, vec![set_text("1!B1", "unlocked")]));
    }
}

#[test]
fn unlocked_cells_remain_editable_for_all_apply_protection_flags() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = fixture(kind, &assets, SheetAllowances::default());
        for value in [None, Some("0"), Some("1")] {
            let mut pkg = package_of(&book, &assets);
            let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
            let doc = sheet::document(&styles).unwrap();
            let xf = doc.descendants().find(|n| n.tag_name().name() == "cellXfs").unwrap().children().filter(|n| n.tag_name().name() == "xf").last().unwrap();
            let edit = match value {
                Some(value) => Some(designllm_package::xml::set_attribute(&styles, &xf.range(), "applyProtection", value).unwrap()),
                None => filter::remove_attribute(&styles, &xf.range(), "applyProtection").unwrap(),
            };
            if let Some(edit) = edit { pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&styles, vec![edit]).unwrap()).unwrap(); }
            let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
            let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
            let book = WorkbookEngine.open(&OpenInput { kind, title: "protected".into(), asset }, &ctx).unwrap();
            assert!(!refused(&book, &assets, vec![set_text("1!A1", "changed")]), "{kind:?} {value:?}");
            assert!(refused(&book, &assets, vec![set_text("1!B2", "locked")]), "{kind:?} {value:?}");
        }
    }
}

#[test]
fn protected_deletion_and_sort_respect_inherited_and_explicit_locks() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let allowed = fixture(kind, &assets, SheetAllowances { delete_rows: true, delete_columns: true, sort: true, ..Default::default() });
        assert!(refused(&allowed, &assets, vec![sheet_edit(OfficeEdit::DeleteRows { row: 1, count: 1 })]));
        assert!(refused(&allowed, &assets, vec![sheet_edit(OfficeEdit::DeleteColumns { column: 1, count: 1 })]));
        assert!(refused(&allowed, &assets, vec![sheet_edit(OfficeEdit::SortRange { range: "A1:B2".into(), key_column: 1, descending: false, header: false })]));
        let sorted = apply_ops(&allowed, &assets, vec![sheet_edit(OfficeEdit::SortRange { range: "A1:A3".into(), key_column: 1, descending: false, header: false })]);
        assert_eq!(sheets(&sorted).unwrap()[0].cells["A1"].display, "1");
        let row = apply_ops(&allowed, &assets, vec![sheet_edit(OfficeEdit::DeleteRows { row: 0, count: 1 })]);
        assert_eq!(sheets(&row).unwrap()[0].cells["B1"].display, "20");
        let col = apply_ops(&allowed, &assets, vec![sheet_edit(OfficeEdit::DeleteColumns { column: 0, count: 1 })]);
        assert_eq!(sheets(&col).unwrap()[0].cells["A2"].display, "20");
    }
}

#[test]
fn protected_pivots_allow_creation_and_layout_but_not_refresh_or_deletion() {
    use designllm_contracts::{WorkbookPivotFunction, WorkbookPivotShowAs, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotValue};
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "pivot".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "Group"), set_text("1!B1", "Amount"), set_text("1!A2", "North"), set_text("1!B2", "10"), set_text("1!A3", "South"), set_text("1!B3", "20"), set_text("1!A4", "West"), set_text("1!B4", "30")]);
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
        let doc = sheet::document(&styles).unwrap();
        let xfs = doc.descendants().find(|n| n.tag_name().name() == "cellXfs").unwrap();
        let index = xfs.children().filter(|n| n.tag_name().name() == "xf").count();
        let edits = vec![designllm_package::xml::set_attribute(&styles, &xfs.range(), "count", &(index + 1).to_string()).unwrap(),
            designllm_package::xml::insert_child(&styles, &xfs.range(), None, r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="0" hidden="1"/></xf>"#).unwrap()];
        pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&styles, edits).unwrap()).unwrap();
        style::set_index(&mut pkg, &part, ((1, 8), (1, 8)), index).unwrap();
        style::set_index(&mut pkg, &part, ((2, 2), (2, 2)), index).unwrap();
        let value = WorkbookPivotValue { field: "Amount".into(), function: WorkbookPivotFunction::Sum, name: None, number_format: None, show_as: WorkbookPivotShowAs::None };
        let spec = WorkbookPivotSpec { rows: vec!["Group".into()], values: vec![value.clone()], ..Default::default() };
        let create = OfficeEdit::PivotCreate { source: WorkbookPivotSource { sheet: 0, range: "A1:B3".into() }, cell: "H1".into(), name: Some("ProtectedPivot".into()), spec: spec.clone(), new_sheet: false };
        let mut denied_pkg = pkg.clone();
        protect::protect_sheet(&mut denied_pkg, &part, None, &SheetAllowances::default()).unwrap();
        let asset = assets.put(&denied_pkg.encode().unwrap(), mime(kind)).unwrap();
        let denied = WorkbookEngine.open(&OpenInput { kind, title: "denied".into(), asset }, &ctx).unwrap();
        assert!(refused(&denied, &assets, vec![sheet_edit(create.clone())]));
        protect::protect_sheet(&mut pkg, &part, Some("protect-secret"), &SheetAllowances { pivot_tables: true, insert_rows: true, ..Default::default() }).unwrap();
        let before_sheet = pkg.part(&part).unwrap();
        let before_doc = sheet::document(before_sheet).unwrap();
        let before_protection = before_doc.descendants().find(|n| n.tag_name().name() == "sheetProtection").unwrap();
        let protection_bytes = before_sheet[before_protection.range()].to_vec();
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let protected = WorkbookEngine.open(&OpenInput { kind, title: "protected".into(), asset }, &ctx).unwrap();
        let created = apply_ops(&protected, &assets, vec![sheet_edit(create)]);
        let after = package_of(&created, &assets);
        let doc = sheet::document(after.part(&part).unwrap()).unwrap();
        let protection = doc.descendants().find(|n| n.tag_name().name() == "sheetProtection").unwrap();
        assert_eq!(&after.part(&part).unwrap()[protection.range()], protection_bytes);
        assert!(protect::cell_is_editable(&after, &part, "H1").unwrap());
        assert!(!protect::cell_is_editable(&after, &part, "I1").unwrap());
        let sheet = sheet::document(after.part(&part).unwrap()).unwrap();
        let cell = sheet.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("H1")).unwrap();
        let actual: usize = cell.attribute("s").unwrap().parse().unwrap();
        assert!(protect::same_style_protection(after.part("xl/styles.xml").unwrap(), index, actual).unwrap());
        let mut expanded = spec;
        expanded.values.push(WorkbookPivotValue { name: Some("Second".into()), ..value });
        let mut conflict_pkg = pkg.clone();
        let xml = conflict_pkg.part(&part).unwrap().to_vec();
        let doc = sheet::document(&xml).unwrap();
        let protection = doc.descendants().find(|n| n.tag_name().name() == "sheetProtection").unwrap();
        conflict_pkg.set_part(&part, designllm_package::xml::apply_checked(&xml, vec![designllm_package::xml::remove_element(&protection.range())]).unwrap()).unwrap();
        let changed = sheet::set_cell(&conflict_pkg, &part, "J2", 2, 10, "occupied").unwrap();
        conflict_pkg.set_part(&part, changed).unwrap();
        protect::protect_sheet(&mut conflict_pkg, &part, None, &SheetAllowances { pivot_tables: true, ..Default::default() }).unwrap();
        let asset = assets.put(&conflict_pkg.encode().unwrap(), mime(kind)).unwrap();
        let conflict = WorkbookEngine.open(&OpenInput { kind, title: "conflict".into(), asset }, &ctx).unwrap();
        let conflict = apply_ops(&conflict, &assets, vec![sheet_edit(OfficeEdit::PivotCreate { source: WorkbookPivotSource { sheet: 0, range: "A1:B3".into() }, cell: "H1".into(), name: Some("ProtectedPivot".into()), spec: WorkbookPivotSpec { rows: vec!["Group".into()], values: vec![WorkbookPivotValue { field: "Amount".into(), function: WorkbookPivotFunction::Sum, name: None, number_format: None, show_as: WorkbookPivotShowAs::None }], ..Default::default() }, new_sheet: false })]);
        assert!(refused(&conflict, &assets, vec![sheet_edit(OfficeEdit::PivotSetSpec { name: "ProtectedPivot".into(), spec: expanded.clone() })]));
        assert_eq!(sheets(&conflict).unwrap()[0].cells["J2"].display, "occupied");
        let edited = apply_ops(&created, &assets, vec![sheet_edit(OfficeEdit::PivotSetSpec { name: "ProtectedPivot".into(), spec: expanded })]);
        let edited = apply_ops(&edited, &assets, vec![sheet_edit(OfficeEdit::PivotSetSource { name: "ProtectedPivot".into(), source: WorkbookPivotSource { sheet: 0, range: "A1:B4".into() } })]);
        assert!(refused(&edited, &assets, vec![sheet_edit(OfficeEdit::PivotRefresh { name: Some("ProtectedPivot".into()) })]));
        assert!(refused(&edited, &assets, vec![sheet_edit(OfficeEdit::PivotDelete { name: "ProtectedPivot".into() })]));
        assert!(refused(&edited, &assets, vec![sheet_edit(OfficeEdit::InsertRows { row: 1, count: 1, above: false })]), "pivot source ranges must not move");
        let saved = WorkbookEngine.encode_native(&edited, &ctx).unwrap();
        let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
        let reopened = WorkbookEngine.open(&OpenInput { kind, title: "reopened".into(), asset }, &ctx).unwrap();
        assert_eq!(sheets(&reopened).unwrap()[0].pivot_tables[0].source_range, "A1:B4");
        assert!(refused(&reopened, &assets, vec![set_text("1!I1", "locked")]));
        let change = WorkbookEngine.prepare_change(&created, &[set_text("1!B2", "99")], &ctx).unwrap();
        assert!(change.diagnostics.iter().any(|diagnostic| diagnostic.code == "PIVOT_REFRESH_FAILED"));
        assert_eq!(sheets(&change.artifact).unwrap()[0].cells["I2"].display, sheets(&created).unwrap()[0].cells["I2"].display);
    }
}

#[test]
fn protected_range_metadata_prevents_unsafe_structural_shifts() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = fixture(kind, &assets, SheetAllowances { insert_rows: true, insert_columns: true, ..Default::default() });
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let bytes = pkg.part(&part).unwrap().to_vec();
        let doc = sheet::document(&bytes).unwrap();
        let root = doc.root_element();
        let fragment = r#"<protectedRanges><protectedRange name="Restricted" sqref="A1:B2"/></protectedRanges>"#;
        let edit = designllm_package::xml::insert_child(&bytes, &root.range(), None, fragment).unwrap();
        pkg.set_part(&part, designllm_package::xml::apply_checked(&bytes, vec![edit]).unwrap()).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let book = WorkbookEngine.open(&OpenInput { kind, title: "protected ranges".into(), asset }, &ctx).unwrap();
        for edit in [OfficeEdit::InsertRows { row: 1, count: 1, above: false }, OfficeEdit::InsertColumns { column: 1, count: 1 }] {
            assert!(refused(&book, &assets, vec![sheet_edit(edit)]));
        }
        assert_eq!(package_of(&book, &assets).part(&part).unwrap(), pkg.part(&part).unwrap());
    }
}

#[test]
fn protected_sort_keeps_inherited_cell_format_with_the_moved_value() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let book = fixture(kind, &assets, SheetAllowances { sort: true, ..Default::default() });
        let mut pkg = package_of(&book, &assets);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let styles = pkg.part("xl/styles.xml").unwrap().to_vec();
        let doc = sheet::document(&styles).unwrap();
        let xfs = doc.descendants().find(|n| n.tag_name().name() == "cellXfs").unwrap();
        let second = xfs.children().filter(|n| n.tag_name().name() == "xf").count();
        let first = second - 1;
        let edits = vec![designllm_package::xml::set_attribute(&styles, &xfs.range(), "count", &(second + 1).to_string()).unwrap(),
            designllm_package::xml::insert_child(&styles, &xfs.range(), None, r#"<xf numFmtId="1" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="0"/></xf>"#).unwrap()];
        pkg.set_part("xl/styles.xml", designllm_package::xml::apply_checked(&styles, edits).unwrap()).unwrap();
        let xml = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1" s="{first}" customFormat="1"><c r="A1"><v>2</v></c><c r="B1"><f>A1*10</f><v>20</v></c></row><row r="2" s="{second}" customFormat="1"><c r="A2"><v>1</v></c><c r="B2"><f>A2*10</f><v>10</v></c></row></sheetData><sheetProtection sheet="1" sort="0"/></worksheet>"#);
        pkg.set_part(&part, xml.into_bytes()).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let book = WorkbookEngine.open(&OpenInput { kind, title: "sort".into(), asset }, &ctx).unwrap();
        let sorted = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::SortRange { range: "A1:B2".into(), key_column: 1, descending: false, header: false })]);
        let pkg = package_of(&sorted, &assets);
        let doc = sheet::document(pkg.part(&part).unwrap()).unwrap();
        for (address, expected) in [("A1", second), ("B1", second), ("A2", first), ("B2", first)] {
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
            assert_eq!(cell.attribute("s").unwrap().parse::<usize>().unwrap(), expected, "{kind:?} {address}");
        }
        assert_eq!(doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("B1")).and_then(|cell| sheet::child(cell, "f")).and_then(|formula| formula.text()), Some("A1*10"));
    }
}

#[test]
fn a_shared_cache_cannot_be_rewritten_behind_another_protected_pivot() {
    use designllm_contracts::{WorkbookPivotFunction, WorkbookPivotShowAs, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotValue};
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let assets = TestAssets::default();
        let ctx = EngineContext { assets: &assets, renderer: &NoRenderer };
        let book = WorkbookEngine.create(&CreateRequest { kind, title: "shared cache".into(), size: None, template: None }, &ctx).unwrap();
        let book = apply_ops(&book, &assets, vec![set_text("1!A1", "Group"), set_text("1!B1", "Amount"), set_text("1!A2", "North"), set_text("1!B2", "10"), set_text("1!A3", "South"), set_text("1!B3", "20")]);
        let spec = WorkbookPivotSpec { rows: vec!["Group".into()], values: vec![WorkbookPivotValue { field: "Amount".into(), function: WorkbookPivotFunction::Sum, name: None, number_format: None, show_as: WorkbookPivotShowAs::None }], ..Default::default() };
        let create = |cell: &str, name: &str| sheet_edit(OfficeEdit::PivotCreate { source: WorkbookPivotSource { sheet: 0, range: "A1:B3".into() }, cell: cell.into(), name: Some(name.into()), spec: spec.clone(), new_sheet: false });
        let book = apply_ops(&book, &assets, vec![create("H1", "First"), create("N1", "Second")]);
        let book = apply_ops(&book, &assets, vec![sheet_edit(OfficeEdit::ProtectSheet { password: None, allow: SheetAllowances { pivot_tables: true, ..Default::default() } })]);
        let mut pkg = package_of(&book, &assets);
        let first = "xl/pivotTables/_rels/pivotTable1.xml.rels";
        let second = "xl/pivotTables/_rels/pivotTable2.xml.rels";
        let first_rels = designllm_package::opc::parse_rels(pkg.part(first).unwrap()).unwrap();
        let target = first_rels.iter().find(|rel| rel.rel_type.ends_with("/pivotCacheDefinition")).unwrap().target.clone();
        let mut second_rels = designllm_package::opc::parse_rels(pkg.part(second).unwrap()).unwrap();
        second_rels.iter_mut().find(|rel| rel.rel_type.ends_with("/pivotCacheDefinition")).unwrap().target = target;
        pkg.set_part(second, designllm_package::opc::rels_to_xml(&second_rels)).unwrap();
        let asset = assets.put(&pkg.encode().unwrap(), mime(kind)).unwrap();
        let book = WorkbookEngine.open(&OpenInput { kind, title: "shared".into(), asset }, &ctx).unwrap();
        assert!(refused(&book, &assets, vec![sheet_edit(OfficeEdit::PivotSetSource { name: "First".into(), source: WorkbookPivotSource { sheet: 0, range: "A1:B2".into() } })]));
        assert_eq!(sheets(&book).unwrap()[0].pivot_tables.len(), 2);
    }
}
