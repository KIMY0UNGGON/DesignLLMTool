#![allow(clippy::unwrap_used)]

use crate::test::util::new_empty_model;

#[test]
fn arguments() {
    let mut model = new_empty_model();
    model._set("A1", "=ARABIC()");
    model._set("A2", "=ARABIC(\"V\")");
    model._set("A3", "=ARABIC(\"V\", 2)");

    model._set("A4", "=ROMAN()");
    model._set("A5", "=ROMAN(5)");
    model._set("A6", "=ROMAN(5, 0)");
    model._set("A7", "=ROMAN(5, 0, 2)");

    model.evaluate();

    assert_eq!(model._get_text("A1"), *"#ERROR!");
    assert_eq!(model._get_text("A2"), *"5");
    assert_eq!(model._get_text("A3"), *"#ERROR!");

    assert_eq!(model._get_text("A4"), *"#ERROR!");
    assert_eq!(model._get_text("A5"), *"V");
    assert_eq!(model._get_text("A6"), *"V");
    assert_eq!(model._get_text("A7"), *"#ERROR!");
}

#[test]
fn arabic_excel_numeral_rules() {
    let mut model = new_empty_model();
    for (cell, formula) in [
        ("B1", "=ARABIC(\"  XL  \")"),
        ("B2", "=ARABIC(\"IIII\")"),
        ("B3", "=ARABIC(\"MMMM\")"),
        ("B4", "=ARABIC(\"-X\")"),
        ("B5", "=ARABIC(\"IIV\")"),
        ("B6", "=ARABIC(\"IXC\")"),
        ("B7", "=ARABIC(\"VV\")"),
        ("B8", "=ARABIC(A1)"),
        ("B9", "=ARABIC(\"X V\")"),
        ("B10", "=ARABIC(\"-\")"),
    ] { model._set(cell, formula); }
    model.evaluate();
    for (cell, expected) in [("B1", "40"), ("B2", "4"), ("B3", "4000"),
        ("B4", "-10"), ("B5", "3"), ("B6", "89"), ("B7", "10"),
        ("B8", "0"), ("B9", "#VALUE!"), ("B10", "#NUM!")] {
        assert_eq!(model._get_text(cell), expected, "{cell}");
    }
}
