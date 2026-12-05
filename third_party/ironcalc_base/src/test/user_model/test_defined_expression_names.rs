#![allow(clippy::unwrap_used)]

//! Defined names whose formula is an expression, a constant or a relative reference, as a file import stores them.
//! Expected values are what Excel 16 ko-KR gives (measured in `crates/formats/xlsx/testdata/05_defined_names.xlsx`
//! and `06_sheet_scoped_names.xlsx`, and in a probe of relative names defined with A1 active).

use crate::{test::user_model::util::new_empty_user_model, types::DefinedName, UserModel};

/// Adds a defined name with its formula as it is stored in a file. `new_defined_name` takes only references and
/// LAMBDAs, so the expression names of these tests come in this way.
fn import_name(model: &mut UserModel, name: &str, sheet: Option<u32>, formula: &str) {
    let sheet_id = sheet.map(|index| model.model.workbook.worksheets[index as usize].sheet_id);
    model.model.workbook.defined_names.push(DefinedName {
        name: name.to_string(),
        formula: formula.to_string(),
        sheet_id,
    });
    model.model.reset_parsed_structures();
}

/// Adds many workbook names, then reparses once (`import_name` reparses on each call).
fn import_names(model: &mut UserModel, names: &[(String, String)]) {
    for (name, formula) in names {
        model.model.workbook.defined_names.push(DefinedName {
            name: name.clone(),
            formula: formula.clone(),
            sheet_id: None,
        });
    }
    model.model.reset_parsed_structures();
}

fn shown(model: &UserModel, sheet: u32, row: i32, column: i32) -> String {
    model.get_formatted_cell_value(sheet, row, column).unwrap()
}

/// A workbook with Sheet1 (B2 = 0.1 as `TaxRate`, B3:B5 = 10, 20, 30) and Sheet2 (C5 = 7 as `Local_Total`, B3 = 0.25
/// as a Sheet2 `TaxRate`).
fn two_sheets() -> UserModel<'static> {
    let mut model = new_empty_user_model();
    model.set_user_input(0, 2, 2, "0.1").unwrap();
    model.set_user_input(0, 3, 2, "10").unwrap();
    model.set_user_input(0, 4, 2, "20").unwrap();
    model.set_user_input(0, 5, 2, "30").unwrap();
    model.new_sheet().unwrap();
    model.set_user_input(1, 3, 2, "0.25").unwrap();
    model.set_user_input(1, 5, 3, "7").unwrap();
    import_name(&mut model, "TaxRate", None, "Sheet1!$B$2");
    model
}

#[test]
fn constant_name_in_a_cell() {
    // Excel: ConstPi = 6.28318 (a number), `=ConstPi*2` shows 12.56636.
    let mut model = new_empty_user_model();
    import_name(&mut model, "ConstPi", None, "6.28318");
    model.set_user_input(0, 1, 8, "=ConstPi*2").unwrap();
    assert_eq!(shown(&model, 0, 1, 8), "12.56636");
}

#[test]
fn expression_name_in_a_cell_follows_its_references() {
    let mut model = two_sheets();
    import_name(&mut model, "NetPrice", None, "TaxRate*100");
    model.set_user_input(0, 9, 1, "=NetPrice").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "10");
}

#[test]
fn expression_name_is_recalculated_when_an_input_changes() {
    let mut model = two_sheets();
    import_name(&mut model, "NetPrice", None, "TaxRate*100");
    model.set_user_input(0, 9, 1, "=NetPrice").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "10");
    model.set_user_input(0, 2, 2, "0.2").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "20");
}

#[test]
fn sheet_name_and_workbook_expression_in_one_formula() {
    // Excel 05 Sheet2!C2 `=Local_Total+NetPrice` = 17 (7 + 10).
    let mut model = two_sheets();
    import_name(&mut model, "Local_Total", Some(1), "Sheet2!$C$5");
    import_name(&mut model, "NetPrice", None, "TaxRate*100");
    model
        .set_user_input(1, 2, 3, "=Local_Total+NetPrice")
        .unwrap();
    assert_eq!(shown(&model, 1, 2, 3), "17");
}

#[test]
fn name_that_is_a_reference_times_a_number_in_a_cell() {
    // Excel 05 Sheet2!D2 `=세율*2` = 0.2.
    let mut model = two_sheets();
    import_name(&mut model, "세율", None, "Sheet1!$B$2");
    model.set_user_input(1, 2, 4, "=세율*2").unwrap();
    assert_eq!(shown(&model, 1, 2, 4), "0.2");
}

#[test]
fn relative_reference_name_is_relative_to_the_cell_that_uses_it() {
    // Measured: a name `Sheet1!B2` defined with A1 active is stored as `Sheet1!B2` and, used in Sheet2!D5, reads
    // Sheet1!E6 (offset +1 row, +1 column from A1, applied to D5).
    let mut model = two_sheets();
    model.set_user_input(0, 6, 5, "999").unwrap();
    import_name(&mut model, "RelB2", None, "Sheet1!B2");
    model.set_user_input(1, 5, 4, "=RelB2").unwrap();
    assert_eq!(shown(&model, 1, 5, 4), "999");
}

#[test]
fn relative_expression_name_is_relative_to_the_cell_that_uses_it() {
    // Measured: `Sheet1!B2*10` used in Sheet2!D6 reads Sheet1!E7 * 10.
    let mut model = two_sheets();
    model.set_user_input(0, 7, 5, "888").unwrap();
    import_name(&mut model, "RelX", None, "Sheet1!B2*10");
    model.set_user_input(1, 6, 4, "=RelX").unwrap();
    assert_eq!(shown(&model, 1, 6, 4), "8880");
}

#[test]
fn sheet_scoped_name_is_seen_on_its_own_sheet_and_by_qualified_formulas() {
    let mut model = two_sheets();
    import_name(&mut model, "Local_Total", Some(1), "Sheet2!$C$5");
    model.set_user_input(1, 8, 4, "=Local_Total").unwrap();
    model.set_user_input(0, 1, 8, "=Local_Total").unwrap();
    model
        .set_user_input(0, 2, 8, "=Sheet2!Local_Total")
        .unwrap();
    assert_eq!(shown(&model, 1, 8, 4), "7");
    // Measured: not visible from another sheet unqualified.
    assert_eq!(shown(&model, 0, 1, 8), "#NAME?");
    // Measured: `Sheet2!Local_Total` from Sheet1 is 7.
    assert_eq!(shown(&model, 0, 2, 8), "7");
}

#[test]
fn own_sheet_name_wins_and_other_sheets_see_the_workbook_name() {
    let mut model = two_sheets();
    import_name(&mut model, "TaxRate", Some(1), "Sheet2!$B$3");
    model.set_user_input(1, 8, 4, "=TaxRate").unwrap();
    model.set_user_input(0, 8, 4, "=TaxRate").unwrap();
    assert_eq!(shown(&model, 1, 8, 4), "0.25");
    assert_eq!(shown(&model, 0, 8, 4), "0.1");
}

#[test]
fn sheet_qualified_name_falls_back_to_the_workbook_name() {
    // Measured: `Sheet1!TaxRate` where Sheet1 has no TaxRate reads the workbook TaxRate.
    let mut model = two_sheets();
    import_name(&mut model, "TaxRate", Some(1), "Sheet2!$B$3");
    model.set_user_input(0, 5, 8, "=Sheet1!TaxRate").unwrap();
    assert_eq!(shown(&model, 0, 5, 8), "0.1");
    // Measured: `Sheet2!TaxRate` from Sheet1 reads Sheet2's own TaxRate.
    model.set_user_input(0, 6, 8, "=Sheet2!TaxRate").unwrap();
    assert_eq!(shown(&model, 0, 6, 8), "0.25");
}

#[test]
fn sheet_qualified_name_that_does_not_exist_is_a_name_error() {
    let mut model = two_sheets();
    model.set_user_input(1, 5, 8, "=Sheet2!NoSuchName").unwrap();
    assert_eq!(shown(&model, 1, 5, 8), "#NAME?");
}

#[test]
fn sheet_scoped_name_qualified_from_another_sheet() {
    // Measured: `Sheet1!SheetX` from Sheet2 reads Sheet1's SheetX = $B$3*5 = 50.
    let mut model = two_sheets();
    import_name(&mut model, "SheetX", Some(0), "Sheet1!$B$3*5");
    model.set_user_input(1, 12, 4, "=Sheet1!SheetX").unwrap();
    assert_eq!(shown(&model, 1, 12, 4), "50");
    // Measured: unqualified from Sheet2 is #NAME?.
    model.set_user_input(1, 13, 4, "=SheetX").unwrap();
    assert_eq!(shown(&model, 1, 13, 4), "#NAME?");
}

#[test]
fn qualified_sheet_name_inside_a_workbook_name_formula() {
    // Excel 06 WbSeesLocal `=Sheet2!Local_Total*2` = 14.
    let mut model = two_sheets();
    import_name(&mut model, "Local_Total", Some(1), "Sheet2!$C$5");
    import_name(&mut model, "WbSeesLocal", None, "Sheet2!Local_Total*2");
    model.set_user_input(0, 1, 8, "=WbSeesLocal").unwrap();
    assert_eq!(shown(&model, 0, 1, 8), "14");
}

#[test]
fn unqualified_sheet_name_is_not_seen_from_a_name_formula() {
    // Excel 06 L1_Chain `=L1_Q*3` (L1_Q is Sheet1-scoped) is #NAME?.
    let mut model = two_sheets();
    import_name(&mut model, "L1_Q", Some(0), "Sheet1!$B$2*2");
    import_name(&mut model, "L1_Chain", Some(0), "L1_Q*3");
    model.set_user_input(0, 1, 8, "=L1_Chain").unwrap();
    assert_eq!(shown(&model, 0, 1, 8), "#NAME?");
}

#[test]
fn workbook_name_is_seen_from_a_sheet_scoped_name_formula() {
    // Excel 06 L1_WbRef `=W_Q*3` = 0.6 with W_Q = Sheet1!$B$2*2.
    let mut model = two_sheets();
    import_name(&mut model, "W_Q", None, "Sheet1!$B$2*2");
    import_name(&mut model, "L1_WbRef", Some(0), "W_Q*3");
    model.set_user_input(0, 1, 8, "=L1_WbRef").unwrap();
    assert_eq!(shown(&model, 0, 1, 8), "0.6");
}

#[test]
fn sheet_scoped_expression_sees_the_workbook_name_not_its_own_sheet() {
    // Excel 06 TaxShadow2 (Sheet2) `=TaxRate*100` = 10 (the workbook TaxRate, not Sheet2's 0.25).
    let mut model = two_sheets();
    import_name(&mut model, "TaxRate", Some(1), "Sheet2!$B$3");
    import_name(&mut model, "TaxShadow2", Some(1), "TaxRate*100");
    model.set_user_input(1, 8, 4, "=TaxShadow2").unwrap();
    assert_eq!(shown(&model, 1, 8, 4), "10");
}

#[test]
fn range_name_still_works_as_a_reference() {
    let mut model = two_sheets();
    import_name(&mut model, "Qty", None, "Sheet1!$B$3:$B$5");
    model.set_user_input(0, 9, 1, "=SUM(Qty)").unwrap();
    model.set_user_input(0, 9, 2, "=INDEX(Qty,2)").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "60");
    assert_eq!(shown(&model, 0, 9, 2), "20");
}

#[test]
fn offset_name_works_as_a_reference() {
    let mut model = two_sheets();
    import_name(&mut model, "OffsetQty", None, "OFFSET(Sheet1!$B$3,0,0,2,1)");
    model.set_user_input(0, 9, 1, "=SUM(OffsetQty)").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "30");
}

#[test]
fn name_cycle_terminates_with_an_error() {
    let mut model = two_sheets();
    import_name(&mut model, "CycA", None, "CycB+1");
    import_name(&mut model, "CycB", None, "CycA*2");
    import_name(&mut model, "SelfRef", None, "SelfRef+1");
    model.set_user_input(0, 9, 1, "=CycA").unwrap();
    model.set_user_input(0, 9, 2, "=SelfRef").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "#NAME?");
    assert_eq!(shown(&model, 0, 9, 2), "#NAME?");
}

#[test]
fn name_cycle_through_a_cell_terminates_with_an_error() {
    let mut model = two_sheets();
    import_name(&mut model, "CircX", None, "Sheet1!$C$1*2");
    model.set_user_input(0, 1, 3, "=CircX+1").unwrap();
    model.set_user_input(0, 9, 1, "=CircX").unwrap();
    assert!(shown(&model, 0, 9, 1).starts_with('#'));
    assert!(shown(&model, 0, 1, 3).starts_with('#'));
}

#[test]
fn chain_of_names_is_followed_and_a_very_long_one_terminates() {
    let mut model = two_sheets();
    for i in 0..20 {
        import_name(
            &mut model,
            &format!("Chain{i}"),
            None,
            &format!("Chain{}+1", i + 1),
        );
    }
    import_name(&mut model, "Chain20", None, "1");
    model.set_user_input(0, 9, 1, "=Chain0").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "21");

    let mut long = two_sheets();
    let mut names: Vec<(String, String)> = (0..1000)
        .map(|i| (format!("Long{i}"), format!("Long{}+1", i + 1)))
        .collect();
    names.push(("Long1000".to_string(), "1".to_string()));
    import_names(&mut long, &names);
    long.set_user_input(0, 9, 1, "=Long0").unwrap();
    assert!(shown(&long, 0, 9, 1).starts_with('#'));
}

#[test]
fn qualified_name_that_begins_like_a_cell_is_a_name() {
    // `L1_Q` begins like the cell L1: the whole identifier is the name. Excel 06 `Sheet1!L1_Q*3` = 0.6.
    let mut model = two_sheets();
    import_name(&mut model, "L1_Q", Some(0), "Sheet1!$B$2*2");
    model.set_user_input(0, 9, 1, "=Sheet1!L1_Q*3").unwrap();
    assert_eq!(shown(&model, 0, 9, 1), "0.6");
}

#[test]
fn sheet_qualified_whole_column_is_still_a_reference() {
    // `A` is a valid name, so the `:` after `Sheet1!A` must keep this a range.
    let mut model = two_sheets();
    // The formula is in column C, outside the column it sums.
    model.set_user_input(0, 2, 1, "5").unwrap();
    model.set_user_input(0, 9, 3, "=SUM(Sheet1!A:A)").unwrap();
    assert_eq!(shown(&model, 0, 9, 3), "5");
}
