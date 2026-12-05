#![allow(clippy::unwrap_used)]

//! Cycles of ordinary formulas, as Excel 16 ko-KR shows them (own instance, calculation automatic, iteration off; measured in
//! `target/agile/s20x2/excel/measurement*.json`, see FORK.md). The cell that closes a cycle shows 0. The other cells of the cycle,
//! and every cell that reads one of them, keep the value they had before the cycle was closed. A cell that is not on a cycle and
//! does not read one is calculated as usual.

use crate::test::util::new_empty_model;

#[test]
fn the_cell_that_closes_a_cycle_shows_zero_and_the_other_keeps_its_value() {
    let mut model = new_empty_model();
    model._set("A1", "=B1+1");
    model.evaluate();
    model._set("B1", "=A1+1");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "1");
    assert_eq!(model._get_text("B1"), "0");
}

#[test]
fn the_other_entry_order_gives_the_other_values() {
    let mut model = new_empty_model();
    model._set("B1", "=A1+1");
    model.evaluate();
    model._set("A1", "=B1+1");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "0");
    assert_eq!(model._get_text("B1"), "1");
}

#[test]
fn a_self_reference_shows_zero() {
    let mut model = new_empty_model();
    model._set("A1", "=A1+1");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "0");
}

#[test]
fn a_three_cell_cycle_closed_last_shows_zero_and_the_others_keep_theirs() {
    let mut model = new_empty_model();
    model._set("C1", "=C2+1");
    model.evaluate();
    model._set("C2", "=C3+1");
    model.evaluate();
    model._set("C3", "=C1+1");
    model.evaluate();
    assert_eq!(model._get_text("C1"), "2");
    assert_eq!(model._get_text("C2"), "1");
    assert_eq!(model._get_text("C3"), "0");
}

#[test]
fn a_cell_entered_on_a_cycle_shows_zero() {
    let mut model = new_empty_model();
    model._set("C1", "=C2+1");
    model.evaluate();
    model._set("C2", "=C3+1");
    model.evaluate();
    model._set("C3", "=C1+1");
    model.evaluate();
    model._set("C4", "=C2*2");
    model.evaluate();
    assert_eq!(model._get_text("C4"), "0");
}

#[test]
fn a_reader_computed_before_the_cycle_keeps_its_value() {
    // X1 = 5, Y1 = X1*3 = 15, Y2 = Y1+1 = 16; then X1 = X1+1 closes a loop on itself.
    let mut model = new_empty_model();
    model._set("X1", "5");
    model._set("Y1", "=X1*3");
    model._set("Y2", "=Y1+1");
    model.evaluate();
    model._set("X1", "=X1+1");
    model.evaluate();
    assert_eq!(model._get_text("X1"), "0");
    assert_eq!(model._get_text("Y1"), "15");
    assert_eq!(model._get_text("Y2"), "16");
}

#[test]
fn a_cycle_member_keeps_its_value_when_a_precedent_outside_the_cycle_changes() {
    // A1 = B1*5+Z1 = 36 with B1 = 7 and Z1 = 1; B1 = A1+1 closes the loop (B1 shows 0), A1 keeps 36 and so does
    // it after Z1 changes.
    let mut model = new_empty_model();
    model._set("B1", "7");
    model._set("Z1", "1");
    model._set("A1", "=B1*5+Z1");
    model.evaluate();
    model._set("B1", "=A1+1");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "36");
    assert_eq!(model._get_text("B1"), "0");
    model._set("Z1", "2");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "36");
    assert_eq!(model._get_text("B1"), "0");
}

#[test]
fn formulas_that_are_not_on_a_cycle_still_update_while_a_cycle_exists() {
    let mut model = new_empty_model();
    model._set("C1", "100");
    model._set("C2", "=C1*2");
    model._set("D1", "=C2+1");
    model._set("A1", "=B1+1");
    model.evaluate();
    model._set("B1", "=A1+1");
    model.evaluate();
    assert_eq!(model._get_text("D1"), "201");
    model._set("C1", "5");
    model.evaluate();
    assert_eq!(model._get_text("C2"), "10");
    assert_eq!(model._get_text("D1"), "11");
}
