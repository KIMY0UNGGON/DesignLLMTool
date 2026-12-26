//! The text a text or logical value shows under a number format is its fourth section, with `@` for the value (record 76).
//! The expected values are Excel 16.0 build 10417 `Range.Text` results (docs/office/excel-display.jsonl, `display/sections`).

use ironcalc::base::{expressions::types::Area, Model, UserModel};

fn shown_under(input: &str, format: &str) -> String {
    let mut model = UserModel::from_model(Model::new_empty("Workbook", "en", "UTC", "en").unwrap());
    model.set_user_input(0, 1, 1, input).unwrap();
    model.update_range_style(&Area { sheet: 0, row: 1, column: 1, width: 1, height: 1 }, "num_fmt", format).unwrap();
    model.get_formatted_cell_value(0, 1, 1).unwrap()
}

#[test]
fn text_value_shows_the_text_section_of_the_number_format() {
    let cases = [
        ("#,##0.00;[Red]-#,##0.00", "abc"),
        (";;;", ""),
        ("0;0;0", "abc"),
        ("0;0;0;", ""),
        ("0;0;0;\"MASKED\"", "MASKED"),
        ("@@", "abcabc"),
        ("\"pre \"@\" post\"", "pre abc post"),
        ("0;-0;;@", "abc"),
        ("_-* #,##0_-;-* #,##0_-;_-* \"-\"_-;_-@_-", " abc "),
        ("0.0;@", "abc"),
        ("0;;", "abc"),
        (";0;", "abc"),
    ];
    for (format, expected) in cases {
        assert_eq!(shown_under("abc", format), expected, "text under {format}");
    }
}

#[test]
fn logical_value_shows_the_text_section_of_the_number_format() {
    let cases = [
        ("#,##0.00;[Red]-#,##0.00", "TRUE"),
        (";;;", ""),
        ("0;0;0", "TRUE"),
        ("0;0;0;", ""),
        ("0;0;0;\"MASKED\"", "MASKED"),
        ("@@", "TRUETRUE"),
        ("\"pre \"@\" post\"", "pre TRUE post"),
        ("0;-0;;@", "TRUE"),
        ("_-* #,##0_-;-* #,##0_-;_-* \"-\"_-;_-@_-", " TRUE "),
    ];
    for (format, expected) in cases {
        assert_eq!(shown_under("TRUE", format), expected, "TRUE under {format}");
    }
}
