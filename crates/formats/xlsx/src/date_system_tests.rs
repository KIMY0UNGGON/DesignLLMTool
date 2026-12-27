use super::*;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn fixture(kind: ArtifactKind, date1904: bool) -> Package {
    let bytes = blank().unwrap();
    let bytes = if kind == ArtifactKind::Xlsm { sheet::macro_enabled_blank(&bytes).unwrap() } else { bytes };
    let mut pkg = Package::open(&bytes).unwrap();
    if date1904 {
        let bytes = pkg.part("xl/workbook.xml").unwrap();
        let doc = sheet::document(bytes).unwrap();
        let root = doc.root_element();
        let edit = match sheet::child(root, "workbookPr") {
            Some(node) => designllm_package::xml::set_attribute(bytes, &node.range(), "date1904", "1").unwrap(),
            None => designllm_package::xml::insert_child(bytes, &root.range(), root.children().find(|n| n.is_element()).map(|n| n.range().start), &format!(r#"<workbookPr xmlns="{NS}" date1904="1"/>"#)).unwrap(),
        };
        let updated = designllm_package::xml::apply_checked(bytes, vec![edit]).unwrap();
        pkg.set_part("xl/workbook.xml", updated).unwrap();
    }
    let styles = format!(r#"<styleSheet xmlns="{NS}"><numFmts count="3"><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/><numFmt numFmtId="165" formatCode="[h]:mm"/><numFmt numFmtId="166" formatCode="hh:mm"/></numFmts><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="165" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="166" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#);
    pkg.set_part("xl/styles.xml", styles.into_bytes()).unwrap();
    let part = sheet::parts(&pkg).unwrap().remove(0);
    let sheet = format!(r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1" s="1"><v>43860</v></c><c r="B1"><f>YEAR(A1)</f><v>2024</v></c><c r="C1"><f>DATE(2024,2,1)</f><v>43861</v></c><c r="D1" s="1"><f>A1+1</f><v>43861</v></c><c r="E1"><f>A1+1</f><v>43861</v></c><c r="F1"><v>42.5</v></c><c r="G1" s="2"><v>1.5</v></c><c r="H1" s="3"><v>0.5</v></c></row><row r="2"><c r="A2" s="1"><v>0</v></c><c r="B2" s="1"><v>0.5</v></c></row></sheetData></worksheet>"#);
    pkg.set_part(&part, sheet.into_bytes()).unwrap();
    pkg
}

#[test]
fn date_system_1904_and_1900_survive_calculation_and_save() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        for date1904 in [false, true] {
            let mut pkg = fixture(kind, date1904);
            let parts = sheet::parts(&pkg).unwrap();
            let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
            let cells = &view(&model, &pkg).unwrap()[0].cells;
            let (date, year, serial, next) = if date1904 { ("2024-01-31", "2024", "43861", "2024-02-01") } else { ("2020-01-30", "2020", "45323", "2020-01-31") };
            assert_eq!(cells["A1"].input, date);
            assert_eq!(cells["A1"].numeric_value, Some(43860.0));
            for (address, expected) in [("A1", date), ("B1", year), ("C1", serial), ("D1", next), ("E1", "43861"), ("F1", "42.5"), ("G1", "36:00"), ("H1", "12:00")] {
                assert_eq!(cells[address].display, expected, "{kind:?} date1904={date1904} {address}");
            }
            let edited = sheet::set_cell(&pkg, &parts[0], "F1", 1, 6, "17").unwrap();
            pkg.set_part(&parts[0], edited).unwrap();
            let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
            sheet::refresh_calculation(&mut pkg, &parts, &model, &state.surrogates).unwrap();
            let saved = pkg.encode().unwrap();
            let reopened = Package::open(&saved).unwrap();
            let doc = sheet::document(reopened.part(&parts[0]).unwrap()).unwrap();
            for (address, expected) in [("A1", "43860"), ("B1", year), ("C1", serial), ("D1", "43861"), ("E1", "43861")] {
                let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address)).unwrap();
                assert_eq!(sheet::child(cell, "v").and_then(|n| n.text()), Some(expected), "{kind:?} date1904={date1904} {address}");
            }
            let (model, _) = read_calc(&saved, None).unwrap();
            assert_eq!(view(&model, &reopened).unwrap()[0].cells["A1"].display, date);
        }
    }
}

#[test]
fn date_system_1904_boundaries_and_text() {
    for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
        let mut pkg = fixture(kind, true);
        let part = sheet::parts(&pkg).unwrap().remove(0);
        for (column, formula) in [
            "=YEAR(0)", "=MONTH(0)", "=DAY(-1)", "=DATE(1904,1,1)", "=DATE(1903,12,31)",
            "=TEXT(0,\"yyyy-mm-dd hh:mm\")", "=TEXT(0.5,\"yyyy-mm-dd hh:mm\")", "=WEEKDAY(0)",
            "=TEXT(1.5,\"[h]:mm\")", "=YEAR(DATE(2024,1,1))", "=DATEVALUE(\"2024-01-31\")",
            "=EDATE(A1,1)", "=EOMONTH(A1,0)", "=YEAR(\"2024-01-31\")", "=MONTH(\"2024-01-31\")",
            "=DATE(1900,1,1)", "=YEAR(-1)", "=DATE(2024,1,1)",
        ].into_iter().enumerate() {
            let col = column as i32 + 9;
            let address = format!("{}1", number_to_column(col).unwrap());
            let updated = sheet::set_cell(&pkg, &part, &address, 1, col, formula).unwrap();
            pkg.set_part(&part, updated).unwrap();
        }
        let (model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
        let cells = &view(&model, &pkg).unwrap()[0].cells;
        assert_eq!((cells["A2"].display.as_str(), cells["B2"].display.as_str()), ("1904-01-01", "1904-01-01"));
        for (address, expected) in [
            ("I1", "1904"), ("J1", "1"), ("K1", "#NUM!"), ("L1", "0"), ("M1", "#NUM!"),
            ("N1", "1904-01-01 00:00"), ("O1", "1904-01-01 12:00"), ("P1", "6"),
            ("Q1", "36:00"), ("R1", "2024"), ("S1", "43860"), ("T1", "43889"), ("U1", "43860"), ("V1", "2024"), ("W1", "1"),
            ("X1", "#NUM!"), ("Y1", "#NUM!"), ("Z1", "43830"),
        ] {
            assert_eq!(cells[address].display, expected, "{kind:?} {address}");
        }
    }
}

#[test]
fn date_system_1900_date_functions_are_unchanged() {
    use ironcalc::base::cell::CellValue;
    let mut model = Model::new_empty("1900", "en", "UTC", "en").unwrap();
    for (row, (formula, _)) in [
        ("=YEAR(43860)", "2020"), ("=MONTH(43860)", "1"), ("=DAY(43860)", "30"),
        ("=DATE(2024,2,1)", "45323"), ("=TEXT(43860,\"yyyy-mm-dd\")", "2020-01-30"),
        ("=WEEKDAY(43860)", "5"), ("=EDATE(43860,1)", "43890"), ("=EOMONTH(43860,0)", "43861"),
    ].into_iter().enumerate() {
        model.set_user_input(0, row as i32 + 1, 1, formula.to_owned()).unwrap();
    }
    model.evaluate();
    for (row, expected) in [CellValue::Number(2020.0), CellValue::Number(1.0), CellValue::Number(30.0), CellValue::Number(45323.0), CellValue::String("2020-01-30".into()), CellValue::Number(5.0), CellValue::Number(43890.0), CellValue::Number(43861.0)].into_iter().enumerate() {
        assert_eq!(model.get_cell_value_by_index(0, row as i32 + 1, 1).unwrap(), expected);
    }
}

#[test]
fn coupon_periods_match_excel_across_month_ends() {
    let rows = include_str!("../../../../docs/office/excel-coupon-boundaries.jsonl");
    for system in [1900, 1904] {
        let pkg = fixture(ArtifactKind::Xlsx, system == 1904);
        let (mut model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
        let mut expected = Vec::new();
        for line in rows.lines().skip(1) {
            let [epoch, start, month, day, annual, half, quarter, interest]: [i32; 8] = serde_json::from_str(line).unwrap();
            if epoch != system { continue; }
            let end = format!("DATE(2027,{month},{day})");
            let row = expected.len() as i32 + 1;
            for (col, frequency) in [1, 2, 4].into_iter().enumerate() {
                model.set_user_input(0, row, col as i32 + 1, format!("=COUPDAYS({start},{end},{frequency},1)")).unwrap();
            }
            model.set_user_input(0, row, 4, format!("=YEARFRAC({start},{end},0)*360")).unwrap();
            expected.push([annual, half, quarter, interest]);
        }
        assert_eq!(expected.len(), 42);
        model.evaluate();
        for (row, values) in expected.iter().enumerate() {
            for (col, expected) in values.iter().enumerate() {
                let value = model.get_cell_value_by_index(0, row as i32 + 1, col as i32 + 1).unwrap();
                assert!(matches!(value, ironcalc::base::cell::CellValue::Number(n) if (n - f64::from(*expected)).abs() < 1e-8),
                    "{system} row {row} column {col}: {value:?} expected {expected}");
            }
        }
    }
}

#[test]
fn month_end_interest_matches_excel_in_both_date_systems() {
    use ironcalc::base::cell::CellValue;
    let cases = include_str!("../../../../docs/office/excel-limits.jsonl");
    for date1904 in [false, true] {
        let pkg = fixture(ArtifactKind::Xlsx, date1904);
        let (mut model, _) = read_calc(&pkg.encode().unwrap(), None).unwrap();
        for (row, date) in ["=DATE(2024,2,29)", "=DATE(2027,8,31)", "=DATE(2024,8,31)"].iter().enumerate() {
            model.set_user_input(0, row as i32 + 1, 1, date.to_string()).unwrap();
        }
        let mut expected = Vec::new();
        for line in cases.lines() {
            let case: serde_json::Value = serde_json::from_str(line).unwrap();
            if case["dates"] != "month_end" || case["epoch"] != if date1904 { "1904" } else { "1900" } { continue; }
            let row = case["cell"].as_str().unwrap()[1..].parse::<i32>().unwrap();
            if !matches!(row, 8..=12 | 14 | 17 | 28 | 29) { continue; }
            model.set_user_input(0, row, 2, case["formula"].as_str().unwrap().to_owned()).unwrap();
            expected.push((row, case["excel"].as_str().unwrap().parse::<f64>().unwrap()));
        }
        assert_eq!(expected.len(), 9);
        model.evaluate();
        for (row, expected) in expected {
            let value = model.get_cell_value_by_index(0, row, 2).unwrap();
            assert!(matches!(value, CellValue::Number(n) if (n - expected).abs() < 1e-9), "1904={date1904} B{row}: {value:?}");
        }
    }
}
