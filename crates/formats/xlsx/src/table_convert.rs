//! ConvertTableToRange (표 > 범위로 변환). The table part is removed, the values stay, every structured reference to the
//! table becomes an absolute A1 reference, and the table style is written as direct formats: the header row, the
//! banded rows, the totals row and the borders of each cell. The formats come from `table_style_formats.json`, measured
//! from Excel 16 (COM) for the 60 built-in table styles: per row role (header, band 1, band 2, total, last data row)
//! and column position (first, middle, last, only). Colours are theme colours with their tints (`theme:<index>:<tint>`),
//! written as Excel writes them.

use crate::table_refs::TableInfo;
use crate::{invalid, sheet, style, table_create, table_refs};
use designllm_contracts::{DltResult, StylePatch};
use designllm_package::{opc, xml, Package};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TABLE_SUFFIX: &str = "/table";

/// The direct formats one cell gets from the table style.
#[derive(Default)]
struct Edit {
    fill: Option<String>,
    font: Option<String>,
    bold: bool,
    /// (side, line style, colour) per edge; a later entry for a side replaces an earlier one.
    borders: Vec<(&'static str, String, String)>,
}

fn side_of(name: &str) -> &'static str {
    match name {
        "top" => "top",
        "left" => "left",
        "bottom" => "bottom",
        _ => "right",
    }
}

/// Reads a measured cell: its fill, font colour, bold and borders.
fn read_cell(value: &serde_json::Value) -> Edit {
    let mut edit = Edit {
        fill: value.get("fill").and_then(|v| v.as_str()).map(str::to_string),
        font: value.get("font").and_then(|v| v.as_str()).map(str::to_string),
        bold: value.get("bold").and_then(|v| v.as_bool()).unwrap_or(false),
        borders: Vec::new(),
    };
    if let Some(map) = value.get("borders").and_then(|v| v.as_object()) {
        for side in ["top", "left", "bottom", "right"] {
            let Some(edge) = map.get(side).and_then(|v| v.as_array()) else { continue };
            let line = edge.first().and_then(|v| v.as_str()).unwrap_or("thin");
            let colour = edge.get(1).and_then(|v| v.as_str()).unwrap_or("000000");
            edit.borders.push((side_of(side), line.to_string(), colour.to_string()));
        }
    }
    edit
}

/// Adds the borders of `from` to `to`, replacing a side that `to` already has.
fn merge_borders(to: &mut Edit, from: &Edit) {
    for (side, line, colour) in &from.borders {
        to.borders.retain(|(s, _, _)| *s != *side);
        to.borders.push((*side, line.clone(), colour.clone()));
    }
}

/// The formats of every cell of the table, or nothing when the style is not a built-in style.
fn baked(info: &TableInfo, style_name: &str, stripes: bool) -> DltResult<Vec<((i32, i32), Edit)>> {
    static DATA: &str = include_str!("table_style_formats.json");
    let all: serde_json::Value = serde_json::from_str(DATA).map_err(|e| invalid(format!("table style data: {e}")))?;
    let Some(roles) = all.get(style_name) else { return Ok(Vec::new()) };
    let ((r1, c1), (r2, c2)) = info.bounds;
    let first_data = r1 + i32::from(info.header);
    let last_data = r2 - i32::from(info.totals);
    let mut out = Vec::new();
    for row in r1..=r2 {
        for column in c1..=c2 {
            let position = match (column == c1, column == c2) {
                (true, true) => "only",
                (true, false) => "first",
                (false, true) => "last",
                _ => "middle",
            };
            let role = if info.header && row == r1 {
                "header"
            } else if info.totals && row == r2 {
                "total"
            } else if (first_data..=last_data).contains(&row) {
                if (row - first_data) % 2 == 0 { "band1" } else { "band2" }
            } else {
                continue;
            };
            let Some(value) = roles.get(role).and_then(|r| r.get(position)) else { continue };
            let mut edit = read_cell(value);
            if !stripes && role.starts_with("band") {
                edit.fill = None;
            }
            // The last data row of a table without a totals row carries the table's bottom edge.
            if !info.totals && row == last_data && role.starts_with("band") {
                if let Some(last) = roles.get("lastrow").and_then(|r| r.get(position)) {
                    merge_borders(&mut edit, &read_cell(last));
                }
            }
            if edit.fill.is_some() || edit.font.is_some() || edit.bold || !edit.borders.is_empty() {
                out.push(((row, column), edit));
            }
        }
    }
    Ok(out)
}

/// The table style name and the row-stripes option of the table part.
fn table_style(pkg: &Package, table: &str) -> DltResult<(Option<String>, bool)> {
    let doc = sheet::document(pkg.part(table)?)?;
    let info = doc.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "tableStyleInfo");
    let name = info.and_then(|n| n.attribute("name")).map(str::to_string);
    let stripes = info.and_then(|n| n.attribute("showRowStripes")).is_some_and(|v| v == "1" || v == "true");
    Ok((name, stripes))
}

/// Removes the table's relationship from the sheet, its `tablePart` entry, and its content type override.
fn unlink(pkg: &mut Package, part: &str, table: &str) -> DltResult<()> {
    let rels_part = opc::rels_part_for(part);
    let mut removed: Option<String> = None;
    if pkg.has_part(&rels_part) {
        let mut kept = Vec::new();
        for rel in opc::parse_rels(pkg.part(&rels_part)?)? {
            let is_table = rel.rel_type.ends_with(REL_TABLE_SUFFIX) && !rel.external && opc::resolve_target(part, &rel.target)? == table;
            if is_table {
                removed = Some(rel.id.clone());
            } else {
                kept.push(rel);
            }
        }
        pkg.set_part(&rels_part, opc::rels_to_xml(&kept))?;
    }
    let mut types = opc::ContentTypes::parse(pkg.part(opc::CONTENT_TYPES_PART)?)?;
    types.remove_override(table);
    pkg.set_part(opc::CONTENT_TYPES_PART, types.to_xml())?;

    let bytes = pkg.part(part)?.to_vec();
    let splices = {
        let doc = sheet::document(&bytes)?;
        match sheet::child(doc.root_element(), "tableParts") {
            Some(container) => {
                let entries: Vec<_> = container.children().filter(|n| n.is_element() && n.has_tag_name((NS, "tablePart"))).collect();
                let (gone, kept): (Vec<_>, Vec<_>) = entries.into_iter().partition(|n| n.attribute((REL_NS, "id")) == removed.as_deref());
                if kept.is_empty() {
                    vec![xml::remove_element(&container.range())]
                } else {
                    let mut splices: Vec<xml::Splice> = gone.iter().map(|n| xml::remove_element(&n.range())).collect();
                    splices.push(xml::set_attribute(&bytes, &container.range(), "count", &kept.len().to_string())?);
                    splices
                }
            }
            None => Vec::new(),
        }
    };
    if !splices.is_empty() {
        pkg.set_part(part, xml::apply_checked(&bytes, splices)?)?;
    }
    Ok(())
}

/// The colour argument of a style call: `theme:<index>:<tint>` as it is, or an RGB value with its `#`.
fn colour_spec(colour: &str) -> String {
    if colour.starts_with("theme:") { colour.to_owned() } else { format!("#{colour}") }
}

/// Writes one cell's direct formats: fill, font colour and bold through the style patch, then each border edge.
fn bake_cell(pkg: &mut Package, part: &str, row: i32, column: i32, edit: &Edit) -> DltResult<()> {
    let range = ((row, column), (row, column));
    if edit.fill.is_some() || edit.font.is_some() || edit.bold {
        let patch = StylePatch {
            fill: edit.fill.as_ref().map(|c| colour_spec(c)),
            color: edit.font.as_ref().map(|c| colour_spec(c)),
            bold: edit.bold.then_some(true),
            ..Default::default()
        };
        style::apply(pkg, part, range, &patch)?;
    }
    for (side, line, colour) in &edit.borders {
        style::set_edge(pkg, part, range, side, line, &colour_spec(colour))?;
    }
    Ok(())
}

/// `ConvertTableToRange`: converts the table `name` on the sheet `part` into a plain range.
pub(crate) fn convert(pkg: &mut Package, part: &str, name: &str) -> DltResult<()> {
    crate::pivot::refuse_table_source_removal(pkg, name)?;
    let table = table_create::find_table(pkg, part, name)?;
    let info = table_refs::read_table(pkg, &table, "")?;
    let (style_name, stripes) = table_style(pkg, &table)?;
    let formats = match style_name {
        Some(style_name) => baked(&info, &style_name, stripes)?,
        None => Vec::new(),
    };
    // The workbook as it is before the change: the rewrite of structured references resolves through it.
    let tables = table_refs::load(pkg)?;
    unlink(pkg, part, &table)?;
    pkg.remove_part(&table)?;
    table_refs::rewrite_package(pkg, &tables, &table_refs::Mode::ToA1 { table: name })?;
    for ((row, column), edit) in &formats {
        bake_cell(pkg, part, *row, *column, edit)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(pkg: &mut Package, part: &str, addr: &str, row: i32, column: i32, input: &str) {
        let bytes = sheet::set_cell(pkg, part, addr, row, column, input).expect("cell");
        pkg.set_part(part, bytes).expect("set part");
    }

    fn text(pkg: &Package, name: &str) -> String {
        String::from_utf8(pkg.part(name).expect("part").to_vec()).expect("utf8")
    }

    /// Sheet with the table `Table1` on A1:C6 (Sales, Price, Total), a formula in E1, and styles.
    fn fixture() -> (Package, String) {
        let blank = crate::blank().expect("blank");
        let mut pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        for (column, name) in ["Sales", "Price", "Total"].iter().enumerate() {
            put(&mut pkg, &part, &format!("{}1", ["A", "B", "C"][column]), 1, column as i32 + 1, name);
        }
        for row in 2..=6 {
            put(&mut pkg, &part, &format!("A{row}"), row, 1, &(row * 10).to_string());
            put(&mut pkg, &part, &format!("B{row}"), row, 2, &row.to_string());
            put(&mut pkg, &part, &format!("C{row}"), row, 3, &(row * row).to_string());
        }
        table_create::create(&mut pkg, &part, ((1, 1), (6, 3)), true, Some("Table1"), Some("TableStyleMedium2")).expect("create table");
        put(&mut pkg, &part, "E1", 1, 5, "=SUM(Table1[Sales])");
        (pkg, part)
    }

    #[test]
    fn convert_removes_the_table_rewrites_references_and_bakes_the_style() {
        let (mut pkg, part) = fixture();
        put(&mut pkg, &part, "C2", 2, 3, "=[@Sales]*[@Price]");
        convert(&mut pkg, &part, "Table1").expect("convert");
        assert!(!pkg.names().iter().any(|n| n.starts_with("xl/tables/")));
        let sheet_xml = text(&pkg, &part);
        assert!(!sheet_xml.contains("tableParts"));
        assert!(!sheet_xml.contains("Table1"));
        assert!(sheet_xml.contains("$A$2:$A$6)"));
        assert!(sheet_xml.contains("$A2*"));
        let styles = text(&pkg, "xl/styles.xml");
        assert!(styles.contains(r#"<fgColor theme="4"/>"#));
        assert!(styles.contains(r#"<fgColor theme="4" tint="0.79998168889431442"/>"#));
    }

    #[test]
    fn convert_keeps_the_relationship_of_other_parts_and_the_values() {
        let (mut pkg, part) = fixture();
        convert(&mut pkg, &part, "Table1").expect("convert");
        let sheet_xml = text(&pkg, &part);
        assert!(sheet_xml.contains("<v>50</v>") || sheet_xml.contains(">50<"));
        assert!(!pkg.has_part(&opc::rels_part_for(&part)) || !text(&pkg, &opc::rels_part_for(&part)).contains("/table"));
    }

    #[test]
    fn header_rename_updates_the_column_and_its_references() {
        let (mut pkg, part) = fixture();
        table_create::rename_column(&mut pkg, &part, "Table1", "Sales", "Revenue").expect("rename");
        assert!(text(&pkg, &part).contains("SUM(Table1[Revenue])"));
        assert!(text(&pkg, "xl/tables/table1.xml").contains(r#"name="Revenue""#));
        assert!(table_create::rename_column(&mut pkg, &part, "Table1", "Revenue", "Price").is_err());
    }

    #[test]
    fn header_row_toggle_moves_the_table_reference_and_the_filter() {
        let (mut pkg, part) = fixture();
        table_create::set_header_row(&mut pkg, &part, "Table1", false).expect("hide");
        let table = text(&pkg, "xl/tables/table1.xml");
        assert!(table.contains(r#"ref="A2:C6""#));
        assert!(table.contains(r#"headerRowCount="0""#));
        assert!(!table.contains("autoFilter"));
        table_create::set_header_row(&mut pkg, &part, "Table1", true).expect("show");
        let table = text(&pkg, "xl/tables/table1.xml");
        assert!(table.contains(r#"ref="A1:C6""#));
        assert!(!table.contains("headerRowCount"));
        assert!(table.contains(r#"<autoFilter xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" ref="A1:C6"/>"#));
    }

    #[test]
    fn resize_fills_calculated_columns_into_the_new_rows() {
        let (mut pkg, part) = fixture();
        let table = text(&pkg, "xl/tables/table1.xml").replace(r#"name="Total"/>"#, r#"name="Total"><calculatedColumnFormula>Table1[[#This Row],[Sales]]*Table1[[#This Row],[Price]]</calculatedColumnFormula></tableColumn>"#);
        pkg.set_part("xl/tables/table1.xml", table.into_bytes()).expect("set table");
        table_create::resize(&mut pkg, &part, "Table1", ((1, 1), (8, 3))).expect("resize");
        assert_eq!(text(&pkg, &part).matches("Table1[[#This Row],[Sales]]*Table1[[#This Row],[Price]]").count(), 2);
    }
}
