#![allow(clippy::unwrap_used)]

use crate::test::util::new_empty_model;

// Excel 16 ko-KR, measured (see test_circular_excel.rs): the cell that closes a cycle shows 0.
#[test]
fn test_simple_circ() {
    let mut model = new_empty_model();
    model._set("A1", "=A1+1");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "0");
}

// Entered one cell at a time, as a user does: A1 = B6 shows 0 (B6 empty), then A2 = 1, A3 = 2, A4 = 7, and B6 = A4*7
// closes the cycle, so B6 shows 0 and the others keep the values they had.
#[test]
fn test_simple_circ_propagate() {
    let mut model = new_empty_model();
    model._set("A1", "=B6");
    model.evaluate();
    model._set("A2", "=A1+1");
    model.evaluate();
    model._set("A3", "=A2+1");
    model.evaluate();
    model._set("A4", "=A3+5");
    model.evaluate();
    model._set("B6", "=A4*7");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "0");
    assert_eq!(model._get_text("A2"), "1");
    assert_eq!(model._get_text("A3"), "2");
    assert_eq!(model._get_text("A4"), "7");
    assert_eq!(model._get_text("B6"), "0");
}
