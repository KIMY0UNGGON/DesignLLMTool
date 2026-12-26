#![allow(clippy::unwrap_used)]

use crate::test::util::new_empty_model;

// ── BYTE VARIANTS (delegate to non-B) ────────────────────────────────────────

#[test]
fn test_findb_same_as_find() {
    let mut model = new_empty_model();
    model._set("A1", "=FINDB(\"b\", \"abc\")");
    model._set("A2", "=FIND(\"b\", \"abc\")");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_leftb_same_as_left() {
    let mut model = new_empty_model();
    model._set("A1", "=LEFTB(\"hello\", 3)");
    model._set("A2", "=LEFT(\"hello\", 3)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_lenb_same_as_len() {
    let mut model = new_empty_model();
    model._set("A1", "=LENB(\"hello\")");
    model._set("A2", "=LEN(\"hello\")");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_midb_same_as_mid() {
    let mut model = new_empty_model();
    model._set("A1", "=MIDB(\"hello\", 2, 3)");
    model._set("A2", "=MID(\"hello\", 2, 3)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_rightb_same_as_right() {
    let mut model = new_empty_model();
    model._set("A1", "=RIGHTB(\"hello\", 3)");
    model._set("A2", "=RIGHT(\"hello\", 3)");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_searchb_same_as_search() {
    let mut model = new_empty_model();
    model._set("A1", "=SEARCHB(\"l\", \"hello\")");
    model._set("A2", "=SEARCH(\"l\", \"hello\")");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn test_replaceb_same_as_replace() {
    let mut model = new_empty_model();
    model._set("A1", "=REPLACEB(\"hello\", 2, 2, \"XY\")");
    model._set("A2", "=REPLACE(\"hello\", 2, 2, \"XY\")");
    model.evaluate();
    assert_eq!(model._get_text("A1"), model._get_text("A2"));
}

#[test]
fn excel16_utf16_positions() {
    let mut model = new_empty_model();
    for (formula, want) in [
        (r#"=LEN("A😃B")"#, "4"),
        (r#"=FIND("B","A😃B",3)"#, "4"),
        (r#"=SEARCH("?b","A😃B")"#, "3"),
        (r#"=LEFT("A😃B",2)"#, "A_xD83D_"),
        (r#"=RIGHT("A😃B",2)"#, "_xDE03_B"),
        (r#"=MID("A😃B","2",2)"#, "😃"),
        (r#"=REPLACE("A😃B",1,2,"X")"#, "X_xDE03_B"),
        (r#"=SUBSTITUTE("😃a😃","😃","x",2)"#, "😃ax"),
        (r#"=FIND("","abc",4)"#, "4"),
    ] {
        model._set("A1", formula);
        model.evaluate();
        assert_eq!(model._get_text("A1"), want, "{formula}");
    }
}

#[test]
fn excel16_korean_bytes() {
    let mut model = new_empty_model();
    model._set("B1", "a_x0007_b");
    model.set_korean_text_format(true);
    for (formula, want) in [
        (r#"=LENB("한글A")"#, "7"),
        (r#"=FINDB("글","한글A")"#, "3"),
        (r#"=SEARCHB("a","漢ＡA")"#, "5"),
        (r#"=LEFTB("한글",1)"#, " "),
        (r#"=RIGHTB("한글",3)"#, " 글"),
        (r#"=MIDB("한글",2,2)"#, "  "),
        (r#"=LEFTB("A😃B",2)"#, "A😃"),
        (r#"=MIDB("A😃B",1,2)"#, "A_xD83D_"),
        (r#"=REPLACEB("한글",2,1,"X")"#, " X글"),
        (r#"=CODE("한")"#, "60821"),
        ("=MIDB(B1,1,2)", "a\u{0007}"),
        ("=LEN(MIDB(B1,1,2))", "2"),
    ] {
        model._set("A1", formula);
        model.evaluate();
        assert_eq!(model._get_text("A1"), want, "{formula}");
    }
}

#[test]
fn excel16_text_and_numbers() {
    let mut model = new_empty_model();
    model.set_korean_text_format(true);
    for (formula, want) in [
        (r#"=TEXT("12","0.00")"#, "12.00"),
        (r#"=TEXT(1.005,"0.00")"#, "1.01"),
        (r#"=TEXT(2.5,"0.0E+00")"#, "2.5E+00"),
        (r##"=TEXT(2.5,"# ?/?")"##, "2 1/2"),
        (r#"=TEXT(2.5,"")"#, ""),
        (r#"=NUMBERVALUE("1.234,5%",",",".")"#, "12.345"),
        (r#"=NUMBERVALUE("12",".","12")"#, "2"),
        (r#"=NUMBERVALUE("12",".","")"#, "#VALUE!"),
        (r#"=NUMBERVALUE("")"#, "0"),
        (r#"=VALUE("₩1,000")"#, "1000"),
        (r#"=VALUE("(１２)")"#, "-12"),
        (r#"=VALUE("1 1/2")"#, "1.5"),
        (r#"=VALUE("12:30")*1440"#, "750"),
        (r#"=DATEVALUE("2024년 2월 29일")"#, "45351"),
        (r#"=TIMEVALUE("25:00")*24"#, "1"),
    ] {
        model._set("A1", formula);
        model.evaluate();
        assert_eq!(model._get_text("A1"), want, "{formula}");
    }
}
