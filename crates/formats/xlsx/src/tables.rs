//! Excel tables (ListObjects) of each worksheet (X5-E): the range, the header and totals rows, and the built-in table
//! style. The cell values come from the engine. This reads the `tableParts` of a sheet and its `xl/tables/*.xml` parts.

use crate::invalid;
use designllm_contracts::{DltResult, WorkbookTable};
use designllm_package::opc;
use designllm_package::Package;
use roxmltree::{Document, Node};

const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/table";

/// The tables of every worksheet, in sheet order.
pub(crate) fn tables_by_sheet(package: &Package) -> DltResult<Vec<Vec<WorkbookTable>>> {
    crate::sheet::parts(package)?.iter().map(|part| sheet_tables(package, part)).collect()
}

/// Excel suffixes a typed duplicate header before updating structured references.
pub(super) fn unique_header(pkg: &Package, part: &str, table: &str, old: &str, input: &str) -> DltResult<String> {
    let path = crate::table_create::find_table(pkg, part, table)?;
    let info = crate::table_refs::read_table(pkg, &path, "")?;
    let taken: std::collections::BTreeSet<_> = info.columns.iter().filter(|name| *name != old).map(|name| name.to_lowercase()).collect();
    let text = input.strip_prefix('\'').unwrap_or(input);
    if !taken.contains(&text.to_lowercase()) { return Ok(input.into()); }
    for i in 2..=taken.len() + 2 {
        let name = format!("{text}{i}");
        if !taken.contains(&name.to_lowercase()) { return Ok(format!("'{name}")); }
    }
    unreachable!()
}

fn sheet_tables(package: &Package, part: &str) -> DltResult<Vec<WorkbookTable>> {
    let text = std::str::from_utf8(package.part(part)?).map_err(invalid)?;
    if !text.contains("tablePart") { return Ok(Vec::new()); }
    let doc = Document::parse(text).map_err(invalid)?;
    let ids: Vec<&str> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "tablePart")
        .filter_map(|n| n.attribute((REL_NS, "id")))
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rels = opc::parse_rels(package.part(&opc::rels_part_for(part))?)?;
    let mut out = Vec::new();
    for id in ids {
        let Some(rel) = rels.iter().find(|r| r.id == id && r.rel_type == REL_TABLE) else { continue };
        let target = opc::resolve_target(part, &rel.target)?;
        out.push(table_of(package.part(&target)?)?);
    }
    Ok(out)
}

/// One `xl/tables/tableN.xml` part. `headerRowCount` defaults to 1; `totalsRowCount` defaults to 0.
fn table_of(bytes: &[u8]) -> DltResult<WorkbookTable> {
    let text = std::str::from_utf8(bytes).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let root = doc.root_element();
    let style: Option<Node> = root.children().find(|n| n.is_element() && n.tag_name().name() == "tableStyleInfo");
    let flag = |name: &str| style.and_then(|n| n.attribute(name)).is_some_and(|v| v == "1" || v == "true");
    Ok(WorkbookTable {
        name: root.attribute("displayName").or_else(|| root.attribute("name")).unwrap_or("").to_string(),
        range: root.attribute("ref").unwrap_or("").to_string(),
        header_row: root.attribute("headerRowCount").is_none_or(|v| v != "0"),
        totals_row: root.attribute("totalsRowCount").is_some_and(|v| v != "0"),
        style: style.and_then(|n| n.attribute("name")).unwrap_or("").to_string(),
        show_first_column: flag("showFirstColumn"),
        show_last_column: flag("showLastColumn"),
        show_row_stripes: flag("showRowStripes"),
        show_column_stripes: flag("showColumnStripes"),
        columns: Vec::new(),
        totals: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::table_of;

    #[test]
    fn table_part_gives_range_rows_and_style() {
        let xml = br#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Table1" displayName="Sales" ref="A1:C5" totalsRowCount="1"><tableColumns count="3"/><tableStyleInfo name="TableStyleMedium9" showFirstColumn="0" showLastColumn="1" showRowStripes="1" showColumnStripes="0"/></table>"#;
        let table = table_of(xml).unwrap();
        assert_eq!(table.name, "Sales");
        assert_eq!(table.range, "A1:C5");
        assert!(table.header_row, "headerRowCount defaults to one");
        assert!(table.totals_row);
        assert_eq!(table.style, "TableStyleMedium9");
        assert!(!table.show_first_column && table.show_last_column && table.show_row_stripes && !table.show_column_stripes);
    }
}
