#![allow(clippy::unwrap_used)]

use crate::test::util::new_empty_model;

#[test]
fn test_match_array_row_vector() {
    let mut model = new_empty_model();
    model._set("A1", "=MATCH(69,{24,43.5,52.8,69,269,387,770},0)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "4");
}

#[test]
fn test_match_array_column_vector() {
    let mut model = new_empty_model();
    model._set("A1", "=MATCH(52.8,{24;43.5;52.8;69;269;387;770},0)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "3");
}

#[test]
fn test_match_array_exact_string() {
    let mut model = new_empty_model();
    model._set("A1", r#"=MATCH("banana",{"apple","banana","cherry"},0)"#);
    model.evaluate();
    assert_eq!(model._get_text("A1"), "2");
}

#[test]
fn test_match_array_not_found() {
    let mut model = new_empty_model();
    model._set("A1", "=MATCH(100,{24,43.5,52.8,69},0)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "#N/A");
}

#[test]
fn test_match_array_ascending_default() {
    let mut model = new_empty_model();
    // match_type 1 (default): largest value <= target in an ascending array
    model._set("A1", "=MATCH(70,{24,43.5,52.8,69,269,387,770})");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "4");
}

#[test]
fn test_match_array_descending() {
    let mut model = new_empty_model();
    // match_type -1: smallest value >= target in a descending array.
    // Values >= 70 are 770, 387, 269; the smallest of those is 269 at position 3.
    model._set("A1", "=MATCH(70,{770,387,269,69,52.8,43.5,24},-1)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "3");
}

#[test]
fn test_match_array_wildcard() {
    let mut model = new_empty_model();
    model._set("A1", r#"=MATCH("ban*",{"apple","banana","cherry"},0)"#);
    model.evaluate();
    assert_eq!(model._get_text("A1"), "2");
}

#[test]
fn test_match_array_not_a_vector() {
    let mut model = new_empty_model();
    model._set("A1", "=MATCH(1,{1,2;3,4},0)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), "#ERROR!");
}

#[test]
fn excel16_mixed_types_and_ties() {
    let mut model = crate::test::util::new_empty_model();
    for (i, v) in ["1", "'1", "TRUE", "apple", "3"].iter().enumerate() {
        model._set(&format!("A{}", i + 1), v);
        model._set(&format!("B{}", i + 1), &(i + 1).to_string());
    }
    for (formula, want) in [
        ("=MATCH(3,A1:A5)", "5"),
        (r#"=MATCH("APPLE",A1:A5,0.5)"#, "4"),
        (r#"=MATCH("1",{1;2;3},1)"#, "#N/A"),
        ("=MATCH(3,{1;3;3;3;5},1)", "4"),
        ("=MATCH(3,{5;3;3;3;1},-2)", "2"),
        ("=LOOKUP(3,A1:A5,B1:B5)", "5"),
        ("=VLOOKUP(3,A1:B5,2)", "5"),
        (r#"=HLOOKUP("APPLE",{1,"apple",3;1,2,3},2)"#, "2"),
        ("=XLOOKUP(2,A1:A5,B1:B5,0,1)", "5"),
        ("=XMATCH(2,A1:A5,1,2)", "5"),
    ] {
        model._set("C1", formula);
        model.evaluate();
        assert_eq!(model._get_text("C1"), want, "{formula}");
    }
}
