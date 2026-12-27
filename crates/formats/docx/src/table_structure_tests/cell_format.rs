//! Shading and borders of table cells (`Operation::SetBordersShading` on cell ids, `table_structure/cell_format.rs`) against what
//! Word 16 wrote for the same buttons on the same cells: `word-oracle/cell-format.jsonl` (office cell_format_cases and
//! office merged_cell_and_break_cases). `DLT_TABLE_OUT=DIR` writes every saved file for the check in Word.

use designllm_contracts::{BorderMode, BorderSide, Primitive};

use super::*;

const ALL: [BorderSide; 4] = [BorderSide::Top, BorderSide::Left, BorderSide::Bottom, BorderSide::Right];

fn width(value: u32) -> String {
    format!(r#"<w:tcW w:w="{value}" w:type="dxa"/>"#)
}

fn cell(properties: &str, text: &str) -> String {
    let run = if text.is_empty() { String::new() } else { format!("<w:r><w:t>{text}</w:t></w:r>") };
    format!("<w:tc><w:tcPr>{properties}</w:tcPr><w:p>{run}</w:p></w:tc>")
}

/// The 3 x 3 table of the measured documents, in the style Table Grid or without borders, with its first cell merged as `merge`.
fn table(style: &str, merge: Option<&str>) -> String {
    let style = if style == "grid" { r#"<w:tblStyle w:val="a4"/>"# } else { "" };
    let rows: String = (1..=3)
        .map(|r| {
            let cells: String = (1..=3)
                .filter(|c| !(merge == Some("columns") && r == 1 && *c == 2))
                .map(|c| match (merge, r, c) {
                    (Some("rows"), 1, 1) => cell(&format!(r#"{}<w:vMerge w:val="restart"/>"#, width(3000)), "11"),
                    (Some("rows"), 2, 1) => cell(&format!("{}<w:vMerge/>", width(3000)), ""),
                    (Some("columns"), 1, 1) => cell(&format!(r#"{}<w:gridSpan w:val="2"/>"#, width(6000)), "11"),
                    _ => cell(&width(3000), &format!("{r}{c}")),
                })
                .collect();
            format!("<w:tr>{cells}</w:tr>")
        })
        .collect();
    format!(r#"<w:tbl><w:tblPr>{style}<w:tblW w:w="0" w:type="auto"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>{rows}</w:tbl>"#)
}

/// The operation of one button on the cells `places` (row and place in the row, from 1).
fn button(table: &Table, places: &[(usize, usize)], action: &str) -> Operation {
    let (borders, border_mode, shading) = match action {
        "shade" => (None, BorderMode::Toggle, Some("#FFC000")),
        "unshade" => (None, BorderMode::Toggle, Some("none")),
        "none" => (Some(Vec::new()), BorderMode::Replace, None),
        "outside" => (Some(ALL.to_vec()), BorderMode::Toggle, None),
        "top" => (Some(vec![BorderSide::Top]), BorderMode::Toggle, None),
        "left" => (Some(vec![BorderSide::Left]), BorderMode::Toggle, None),
        "bottom" => (Some(vec![BorderSide::Bottom]), BorderMode::Toggle, None),
        "right" => (Some(vec![BorderSide::Right]), BorderMode::Toggle, None),
        other => panic!("{other}"),
    };
    let paragraph_ids = places.iter().map(|(r, c)| table.rows[r - 1][c - 1].id.clone()).collect();
    Operation::SetBordersShading { paragraph_ids, range: None, borders, border_mode, shading: shading.map(str::to_string) }
}

/// The fill and the lines (`single`, `nil`) of each `w:tc` of a saved table, by row and place in the row, from 1.
fn formats(markup: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let document = format!(r#"<x xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{markup}</x>"#);
    let document = roxmltree::Document::parse(&document).unwrap();
    let named = |n: Node<'_, '_>, name: &str| n.tag_name().name() == name;
    let value = |n: Node<'_, '_>, key: &str| n.attributes().find(|a| a.name() == key).map(|a| a.value().to_string());
    let mut out = BTreeMap::new();
    for (r, row) in document.descendants().filter(|n| named(*n, "tr")).enumerate() {
        for (c, cell) in row.children().filter(|n| named(*n, "tc")).enumerate() {
            let mut format = BTreeMap::new();
            for part in cell.children().filter(|n| named(*n, "tcPr")).flat_map(|n| n.children()) {
                if named(part, "shd") {
                    format.insert("fill".to_string(), value(part, "fill").unwrap());
                } else if named(part, "tcBorders") {
                    format.extend(part.children().map(|side| (side.tag_name().name().to_string(), value(side, "val").unwrap())));
                }
            }
            if !format.is_empty() {
                out.insert(format!("{}.{}", r + 1, c + 1), format);
            }
        }
    }
    out
}

/// `formats` without what draws nothing new: a line in a table that draws it anyway, a `nil` in a table without lines.
fn drawn(style: &str, formats: &BTreeMap<String, BTreeMap<String, String>>) -> BTreeMap<String, BTreeMap<String, String>> {
    let idle = if style == "grid" { "single" } else { "nil" };
    let mut out = formats.clone();
    out.values_mut().for_each(|format| format.retain(|_, value| value != idle));
    out.retain(|_, format| !format.is_empty());
    out
}

/// Every measured case draws what Word's file draws, in every cell. The files are the same element for element but where Word
/// wrote a line that its table draws already or left a `nil` that takes nothing away; those cases are listed.
#[test]
fn cells_take_the_shading_and_the_borders_word_gives_them() {
    let bench = Bench::new();
    let data = include_str!("../../word-oracle/cell-format.jsonl");
    let mut other = Vec::new();
    let mut count = 0;
    for line in data.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let (name, style) = (case["case"].as_str().unwrap(), case["style"].as_str().unwrap());
        let places: Vec<(usize, usize)> = case["select"].as_array().unwrap().iter().map(|at| (at[0].as_u64().unwrap() as usize, at[1].as_u64().unwrap() as usize)).collect();
        let mut markup = table(style, case["merge"].as_str());
        for (step, action) in case["actions"].as_array().unwrap().iter().enumerate() {
            markup = bench.edited_by(&format!("{name}_{step}"), &markup, 0, false, |table| button(table, &places, action.as_str().unwrap())).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let word: BTreeMap<String, BTreeMap<String, String>> = serde_json::from_value(case["cells"].clone()).unwrap();
        let got = formats(&markup);
        assert_eq!(drawn(style, &got), drawn(style, &word), "{name}");
        if got != word {
            other.push(name.to_string());
        }
        count += 1;
    }
    assert_eq!(count, 60);
    let same_line_written_again = [
        "grid_shade", "grid_left", "grid_bottom", "grid_right", "grid_outside", "grid_unshade", "grid_right_twice", "plain_right_twice", "grid_outside_twice",
    ];
    assert_eq!(other, same_line_written_again);
}

/// The markup Word writes, and the place of `w:tcBorders` and `w:shd` among the properties a cell has already: after
/// `w:vMerge`, before `w:noWrap`, `w:tcMar` and `w:vAlign` (CT_TcPr is a sequence). The other properties stay byte for byte, and
/// so do the sides of the border that no button touched.
#[test]
fn cell_borders_and_shading_go_in_the_order_of_the_schema() {
    let bench = Bench::new();
    let before = r#"<w:cnfStyle w:val="001000000000"/><w:tcW w:w="6000" w:type="dxa"/><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/>"#;
    let after = r#"<w:noWrap/><w:tcMar><w:top w:w="60" w:type="dxa"/><w:left w:w="200" w:type="dxa"/></w:tcMar><w:textDirection w:val="btLr"/><w:vAlign w:val="center"/><w:hideMark/>"#;
    let double = r#"<w:top w:val="double" w:sz="12" w:space="0" w:color="FF0000"/>"#;
    let line = r#"w:val="single" w:sz="4" w:space="0" w:color="auto""#;
    let shd = r#"<w:shd w:val="clear" w:color="auto" w:fill="FFC000"/>"#;
    let of = |inside: &str| {
        let rows = [
            format!("<w:tr>{}{}</w:tr>", cell(&format!("{before}{inside}{after}"), "a"), cell(&width(3000), "b")),
            format!(r#"<w:tr>{}{}</w:tr>"#, cell(r#"<w:tcW w:w="6000" w:type="dxa"/><w:gridSpan w:val="2"/><w:vMerge/>"#, ""), cell(&width(3000), "c")),
        ];
        format!(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>{}</w:tbl>"#, rows.concat())
    };
    let first = |markup: &str| markup[markup.find("<w:tcPr>").unwrap() + "<w:tcPr>".len()..markup.find("</w:tcPr>").unwrap()].to_string();
    let both = |mode: BorderMode, sides: Vec<BorderSide>, shading: Option<&str>| {
        let shading = shading.map(str::to_string);
        move |table: &Table| Operation::SetBordersShading { paragraph_ids: vec![table.rows[0][0].id.clone()], range: None, borders: Some(sides), border_mode: mode, shading }
    };
    // A cell without either gets both, in one edit.
    let got = bench.edited_by("order_new", &of(""), 0, false, both(BorderMode::Add, vec![BorderSide::Left, BorderSide::Top], Some("#FFC000"))).unwrap();
    assert_eq!(first(&got), format!("{before}<w:tcBorders><w:top {line}/><w:left {line}/></w:tcBorders>{shd}{after}"));
    assert!(got.contains(&format!(r#"<w:vMerge/><w:tcBorders><w:left {line}/></w:tcBorders>{shd}</w:tcPr>"#)), "the cell goes on in the row below: {got}");
    // A border and a fill the cell has: the side of another line stays, the fill is replaced.
    let own = format!(r#"<w:tcBorders>{double}</w:tcBorders><w:shd w:val="pct25" w:color="auto" w:fill="00FF00"/>"#);
    let got = bench.edited_by("order_own", &of(&own), 0, false, both(BorderMode::Add, vec![BorderSide::Right], Some("#FFC000"))).unwrap();
    assert_eq!(first(&got), format!("{before}<w:tcBorders>{double}<w:right {line}/></w:tcBorders>{shd}{after}"));
    // Taken away in a table without lines, the element goes with its last side.
    let got = bench.edited_by("order_none", &of(&own), 0, false, both(BorderMode::Replace, Vec::new(), None)).unwrap();
    assert_eq!(first(&got), format!(r#"{before}<w:shd w:val="pct25" w:color="auto" w:fill="00FF00"/>{after}"#));
}

/// The model reads the new fill, and the layout draws the cell filled with its own four lines: none where `nil` took one away.
#[test]
fn the_layout_draws_the_fill_and_the_lines_of_each_cell() {
    let bench = Bench::new();
    let lines = |markup: &str| {
        let artifact = bench.product.open(&docx(markup, false), &bench.assets).unwrap();
        let table = tables(&artifact).remove(0);
        let scene = bench.product.layout(&artifact, &bench.assets).unwrap();
        let mut out: BTreeMap<(usize, usize), (String, String, Vec<&'static str>)> = BTreeMap::new();
        for (r, row) in table.rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let primitives = || scene.pages.iter().flat_map(|p| &p.primitives);
                let (bounds, style) = primitives()
                    .find_map(|p| match p {
                        Primitive::Shape { node_id, bounds, style, .. } if *node_id == cell.id => Some((*bounds, style.clone())),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("cell {r}.{c} is not drawn"));
                let mut sides: Vec<&'static str> = primitives()
                    .filter_map(|p| match p {
                        Primitive::Line { node_id, from, to, style, .. } if *node_id == cell.id => {
                            assert_eq!((style.stroke.as_str(), style.stroke_width), ("#000000", 6_350));
                            Some(match (from.y == to.y, from.y == bounds.y, from.x == bounds.x) {
                                (true, true, _) => "top",
                                (true, false, _) => "bottom",
                                (false, _, true) => "left",
                                (false, _, false) => "right",
                            })
                        }
                        _ => None,
                    })
                    .collect();
                sides.sort_unstable();
                assert_eq!(cell.fill.clone().unwrap_or_else(|| "none".into()), if style.fill.is_empty() { "none".to_string() } else { style.fill.clone() }, "{r}.{c}");
                out.insert((r + 1, c + 1), (style.fill, style.stroke, sides));
            }
        }
        out
    };
    let edited = |style: &str, places: &[(usize, usize)], actions: &[&str]| {
        actions.iter().fold(table(style, None), |markup, action| bench.edited_by("layout", &markup, 0, false, |table| button(table, places, action)).unwrap())
    };
    let plain = lines(&edited("plain", &[(2, 2)], &["shade", "outside"]));
    assert_eq!(plain[&(2, 2)], ("#FFC000".into(), "none".into(), vec!["bottom", "left", "right", "top"]));
    assert_eq!((&plain[&(1, 2)].2, &plain[&(2, 1)].2, &plain[&(1, 1)].2), (&vec!["bottom"], &vec!["right"], &vec![]));
    let grid = lines(&edited("grid", &[(2, 2)], &["bottom"]));
    assert_eq!(grid[&(2, 2)].2, ["left", "right", "top"]);
    assert_eq!(grid[&(3, 2)].2, ["bottom", "left", "right"]);
    assert_eq!(grid[&(1, 1)].2, ["bottom", "left", "right", "top"]);
    // A fill alone leaves the table's own lines to the flow layout.
    let shaded = lines(&edited("grid", &[(2, 2)], &["shade"]));
    assert!(shaded[&(2, 2)].0 == "#FFC000" && shaded[&(2, 2)].1 != "none" && shaded[&(2, 2)].2.is_empty(), "{:?}", shaded[&(2, 2)]);
}

/// Refused with a reason, and nothing changed: with Track Changes on (the contract), cells and paragraphs in one edit, a range of
/// characters with cells.
#[test]
fn a_cell_format_that_word_does_otherwise_is_refused() {
    let bench = Bench::new();
    let markup = table("grid", None);
    let error = bench.edited_by("tracked", &markup, 0, true, |table| button(table, &[(2, 2)], "shade")).unwrap_err();
    assert!(error.contains("rack"), "{error}");
    let error = bench
        .edited_by("mixed", &markup, 0, false, |table| {
            let FlowBlock::Paragraph(p) = &table.rows[0][0].blocks[0] else { panic!("a paragraph") };
            Operation::SetBordersShading { paragraph_ids: vec![table.rows[1][1].id.clone(), p.id.clone()], range: None, borders: None, border_mode: BorderMode::Add, shading: Some("#FFC000".into()) }
        })
        .unwrap_err();
    assert!(error.contains("is not a cell of the table"), "{error}");
}
