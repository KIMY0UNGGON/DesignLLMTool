//! Hangul's tables after structure edits (docs/office/hangul-table-model.md) against what this engine saves: the cells,
//! their spans and sizes, and the cell each new cell copies. The answers come from
//! tests/hangul-oracle/hangul_table_model.py; every input is built from the table Hangul read back.
use crate::hangul_axes::{build, flow_tables, Product};
use designllm_contracts::{OfficeEdit, Operation, EMU_PER_HWPUNIT};
use serde_json::{json, Value};
use std::path::PathBuf;

const CASES: &str = include_str!("../../../../docs/office/hangul-table-model.jsonl");

fn cases() -> Vec<Value> {
    CASES.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).filter(|v: &Value| v.get("id").is_some()).collect()
}

fn n(value: &Value) -> i64 {
    value.as_i64().unwrap()
}

fn cells(table: &Value) -> &Vec<Value> {
    table["cells"].as_array().unwrap()
}

/// An HWPX file that holds `table`: `[row, column, row span, column span, width, height, colour, text]` cells. The colour
/// is the row and column of the cell in the first input of the case.
fn file(table: &Value) -> Vec<u8> {
    let page = json!({"width": 59528, "height": 84186, "left": 8504, "right": 8504, "top": 5668, "bottom": 4252, "header": 4252, "footer": 4252});
    let one = json!({"rows": 1, "cols": 1, "cells": [[0, 0, 1, 1, ""]]});
    let doc = json!({"page": page, "font": {"hangul": "함초롬바탕", "latin": "함초롬바탕"}, "size": 1000, "line": ["PERCENT", 160], "after": 0,
        "columns": 1, "header": null, "footer": null, "blocks": [{"p": "앞"}, {"table": one}, {"p": "뒤"}]});
    let mut pkg = designllm_package::Package::open(&build(&doc).0).unwrap();
    let part = |pkg: &designllm_package::Package, name: &str| String::from_utf8(pkg.part(name).unwrap().to_vec()).unwrap();
    let (header, section) = (part(&pkg, crate::package::HEADER), part(&pkg, "Contents/section0.xml"));
    let (mut fills, mut rows) = (String::new(), String::new());
    for r in 0..n(&table["rows"]) {
        rows.push_str("<hp:tr>");
        for (i, cell) in cells(table).iter().enumerate().filter(|(_, cell)| n(&cell[0]) == r) {
            let side = |tag: &str| format!(r##"<hh:{tag} type="SOLID" width="0.12 mm" color="#000000"/>"##);
            fills.push_str(&format!(
                r##"<hh:borderFill id="{}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{}{}{}{}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/><hc:fillBrush><hc:winBrush faceColor="#{:02X}{:02X}C0" hatchColor="#000000" alpha="0"/></hc:fillBrush></hh:borderFill>"##,
                i + 3, side("leftBorder"), side("rightBorder"), side("topBorder"), side("bottomBorder"), n(&cell[6][0]) + 0x40, n(&cell[6][1]) + 0x80
            ));
            let paras: String = cell[7]
                .as_str()
                .unwrap()
                .split('\n')
                .map(|line| format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">{}</hp:run></hp:p>"#, if line.is_empty() { String::new() } else { format!("<hp:t>{line}</hp:t>") }))
                .collect();
            rows.push_str(&format!(
                r#"<hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="CENTER" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{paras}</hp:subList><hp:cellAddr colAddr="{}" rowAddr="{r}"/><hp:cellSpan colSpan="{}" rowSpan="{}"/><hp:cellSz width="{}" height="{}"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc>"#,
                i + 3, cell[1], cell[3], cell[2], cell[4], cell[5]
            ));
        }
        rows.push_str("</hp:tr>");
    }
    let between = |text: &str, from: &str, to: &str, new: &str| {
        let start = text.find(from).unwrap();
        let end = start + text[start..].find(to).unwrap() + to.len();
        format!("{}{new}{}", &text[..start], &text[end..])
    };
    let section = between(&section, r#"rowCnt=""#, r#" cellSpacing"#, &format!(r#"rowCnt="{}" colCnt="{}" cellSpacing"#, table["rows"], table["cols"]));
    let section = between(&section, "<hp:sz ", "/>", &format!(r#"<hp:sz width="{}" widthRelTo="ABSOLUTE" height="{}" heightRelTo="ABSOLUTE" protect="0"/>"#, table["width"], table["height"]));
    let section = between(&section, "<hp:tr>", "</hp:tr>", &rows);
    let header = header.replace("</hh:borderFills>", &format!("{fills}</hh:borderFills>"));
    let header = header.replace(r#"<hh:borderFills itemCnt="2">"#, &format!(r#"<hh:borderFills itemCnt="{}">"#, 2 + cells(table).len()));
    pkg.set_part(crate::package::HEADER, header.into_bytes()).unwrap();
    pkg.set_part("Contents/section0.xml", section.into_bytes()).unwrap();
    pkg.encode().unwrap()
}

/// The table of a saved file, as the oracle records one.
fn read(bytes: &[u8]) -> Value {
    let pkg = designllm_package::Package::open(bytes).unwrap();
    let part = |name: &str| String::from_utf8(pkg.part(name).unwrap().to_vec()).unwrap();
    let (header, section) = (part(crate::package::HEADER), part("Contents/section0.xml"));
    let (header, section) = (roxmltree::Document::parse(&header).unwrap(), roxmltree::Document::parse(&section).unwrap());
    let colour = |id: &str| -> Value {
        let fill = header.descendants().find(|e| e.tag_name().name() == "borderFill" && e.attribute("id") == Some(id));
        let face = fill.and_then(|e| e.descendants().find(|e| e.tag_name().name() == "winBrush")).and_then(|e| e.attribute("faceColor"));
        let byte = |face: &str, at: usize| i64::from_str_radix(&face[at..at + 2], 16).unwrap();
        face.map_or(Value::Null, |face| json!([byte(face, 1) - 0x40, byte(face, 3) - 0x80]))
    };
    let tbl = section.descendants().find(|e| e.tag_name().name() == "tbl").unwrap();
    let child = |e: roxmltree::Node<'_, '_>, name: &str, attr: &str| -> i64 {
        e.children().find(|c| c.tag_name().name() == name).unwrap().attribute(attr).unwrap().parse().unwrap()
    };
    let mut cells: Vec<Value> = tbl
        .descendants()
        .filter(|e| e.tag_name().name() == "tc")
        .map(|tc| {
            let paras: Vec<String> = tc.descendants().filter(|e| e.tag_name().name() == "p").map(|p| p.descendants().filter_map(|t| t.is_text().then(|| t.text().unwrap())).collect()).collect();
            json!([child(tc, "cellAddr", "rowAddr"), child(tc, "cellAddr", "colAddr"), child(tc, "cellSpan", "rowSpan"), child(tc, "cellSpan", "colSpan"),
                child(tc, "cellSz", "width"), child(tc, "cellSz", "height"), colour(tc.attribute("borderFillIDRef").unwrap()), paras.join("\n")])
        })
        .collect();
    cells.sort_by_key(|c| (n(&c[0]), n(&c[1])));
    let count = |attr: &str| tbl.attribute(attr).unwrap().parse::<i64>().unwrap();
    json!({"rows": count("rowCnt"), "cols": count("colCnt"), "width": child(tbl, "sz", "width"), "height": child(tbl, "sz", "height"), "cells": cells})
}

/// The product's edit for Hangul's `edit` on `table`; `None` for a split, which Hangul does by the cell's size and not by
/// the grid, and for an insertion after a line in the middle, which the product does as one before the next line.
fn product_edit(table: &Value, edit: &Value) -> Option<OfficeEdit> {
    let (r, c) = (n(&edit[1]), n(&edit[2]));
    let caret = cells(table).iter().find(|v| (n(&v[0])..n(&v[0]) + n(&v[2])).contains(&r) && (n(&v[1])..n(&v[1]) + n(&v[3])).contains(&c)).unwrap();
    let u = |value: i64| value as u32;
    let (row, column, rows, columns) = (u(n(&caret[0])), u(n(&caret[1])), u(n(&caret[2])), u(n(&caret[3])));
    Some(match edit[0].as_str().unwrap() {
        "merge" => OfficeEdit::Merge { row: u(r), column: u(c), row_span: u(n(&edit[3])), column_span: u(n(&edit[4])) },
        "upper" => OfficeEdit::InsertRows { row, count: 1, above: false },
        "left" => OfficeEdit::InsertColumns { column, count: 1 },
        "lower" if i64::from(row + rows) == n(&table["rows"]) => OfficeEdit::InsertRows { row: row + rows, count: 1, above: false },
        "right" if i64::from(column + columns) == n(&table["cols"]) => OfficeEdit::InsertColumns { column: column + columns, count: 1 },
        "delrow" => OfficeEdit::DeleteRows { row, count: rows },
        "delcol" => OfficeEdit::DeleteColumns { column, count: columns },
        _ => return None,
    })
}

/// Runs `check(name, edit, file saved by the product or its refusal, Hangul's step)` for every edit the product has.
fn each_edit(mut check: impl FnMut(&str, &Value, Result<Vec<u8>, String>, &Value)) {
    let product = Product::new();
    for case in cases() {
        let mut table = case["setup"].clone();
        for (k, (edit, step)) in case["edits"].as_array().unwrap().iter().zip(case["steps"].as_array().unwrap()).enumerate() {
            if edit[0] == "reopen" {
                continue;
            }
            if let Some(change) = product_edit(&table, edit) {
                let saved = product.change(&file(&table), |flow| {
                    let id = flow_tables(flow).first().unwrap_or_else(|| panic!("{} {edit}: Hangul's table is not modeled", case["id"])).id.clone();
                    vec![Operation::EditOfficeObject { object_id: id, edit: change }]
                });
                check(&format!("{}/{k}", case["id"].as_str().unwrap()), edit, saved, step);
            }
            table = step["table"].clone();
        }
    }
}

#[test]
fn saved_tables_are_hanguls() {
    let mut compared = 0;
    each_edit(|name, edit, saved, step| {
        let saved = match saved {
            Ok(saved) => saved,
            Err(e) => {
                assert_eq!(step["ok"], false, "{name}: refused ({e})");
                return;
            }
        };
        assert_eq!(step["ok"], true, "{name}: Hangul refuses");
        let (ours, theirs) = (read(&saved), &step["table"]);
        let inserted = ["upper", "lower", "left", "right"].contains(&edit[0].as_str().unwrap());
        // Hangul leaves the size of a cell that an insertion grew as it was (table_grid.rs compares the other sizes).
        let keys = |table: &Value| -> Vec<Value> {
            cells(table).iter().map(|c| if inserted { json!([c[0], c[1], c[2], c[3], c[6], c[7]]) } else { c.clone() }).collect()
        };
        assert_eq!(keys(&ours), keys(theirs), "{name} {edit}");
        // The table is as large as its cells.
        let sum = |line: usize, size: usize| cells(&ours).iter().filter(|c| n(&c[line]) == 0).map(|c| n(&c[size])).sum::<i64>();
        assert_eq!((n(&ours["width"]), n(&ours["height"])), (sum(0, 4), sum(1, 5)), "{name} {edit}: size of {ours}");
        compared += 1;
    });
    assert_eq!(compared, 128, "edits compared");
}

#[test]
fn a_table_hangul_merged_opens_as_a_table_with_every_column_width() {
    let product = Product::new();
    for case in cases().iter().filter(|c| c["id"].as_str().unwrap().starts_with("nosingle/") && c["id"].as_str().unwrap().ends_with("/merge")) {
        let artifact = product.open(&file(&case["steps"][0]["table"])).unwrap();
        let widths: Vec<i64> = flow_tables(crate::body(&artifact).unwrap())[0].column_widths.iter().map(|w| w / EMU_PER_HWPUNIT).collect();
        assert_eq!(widths, [6000, 9000, 13000], "{}", case["id"]);
    }
}

/// Every file that Hangul saved (`hangul_table_model.py open $DLT_HANGUL_WORK/model-hwpx $DLT_HANGUL_WORK/model-hangul`)
/// opens with its table as a table.
#[test]
#[ignore = "oracle step: DLT_HANGUL_WORK=<dir>"]
fn hangul_table_model_open_hangul_files() {
    let dir = PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK")).join("model-hangul");
    let product = Product::new();
    let mut opened = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let table = read(&bytes);
        let artifact = product.open(&bytes).unwrap();
        let tables = flow_tables(crate::body(&artifact).unwrap());
        let table_of = tables.first().unwrap_or_else(|| panic!("{}: not a table", path.display()));
        assert_eq!((table_of.rows.len() as i64, table_of.column_widths.len() as i64), (n(&table["rows"]), n(&table["cols"])), "{}", path.display());
        assert_eq!(table_of.column_widths.iter().sum::<i64>() / EMU_PER_HWPUNIT, n(&table["width"]), "{}", path.display());
        opened += 1;
    }
    eprintln!("{opened} files");
    assert!(opened > 0, "no files");
}

/// Writes what the product saves into `$DLT_HANGUL_WORK/model-hwpx`, for `hangul_table_model.py open`.
#[test]
#[ignore = "oracle step: DLT_HANGUL_WORK=<dir>"]
fn hangul_table_model_write_files() {
    let dir = PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK")).join("model-hwpx");
    std::fs::create_dir_all(&dir).unwrap();
    each_edit(|name, _, saved, _| {
        if let Ok(saved) = saved {
            std::fs::write(dir.join(format!("{}.hwpx", name.replace('/', "_"))), saved).unwrap();
        }
    });
}
