//! Excel tables (ListObject, X5-G 홈 > 표로 서식 지정 and 표 디자인). A table is `xl/tables/tableN.xml`, linked from its
//! sheet by a relationship and a `tablePart` entry, and typed in [Content_Types].xml. Edits change the table part and the
//! header or totals cells (through the sheet cell writer). The table is also registered with the calculation engine so
//! that structured references (`표1[열]`, `표1[[#This Row],[열]]`) evaluate.
use crate::{invalid, sheet, sqref, table_refs};
use designllm_contracts::{DltError, DltResult, TableTotal};
use designllm_package::{opc, xml, Package};
use roxmltree::{Document, Node};

type Bounds = ((i32, i32), (i32, i32));

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/table";
const TABLE_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml";
/// Text Excel writes in the first cell of a totals row.
const TOTALS_LABEL: &str = "요약";
const DEFAULT_STYLE: &str = "TableStyleMedium2";

fn doc(bytes: &[u8]) -> DltResult<Document<'_>> {
    Document::parse(std::str::from_utf8(bytes).map_err(invalid)?).map_err(invalid)
}

fn address(row: i32, column: i32) -> String {
    format!("{}{}", sqref::column_letters(column), row)
}

fn reference(b: Bounds) -> String {
    format!("{}:{}", address(b.0 .0, b.0 .1), address(b.1 .0, b.1 .1))
}

fn element_child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.is_element() && n.tag_name().name() == name)
}

/// Parses a `A1:B2` reference of a table part into bounds.
fn parse_reference(text: &str) -> DltResult<Bounds> {
    sheet::bounds(text)
}

/// The table parts linked from the sheet `part`.
pub(crate) fn sheet_tables(pkg: &Package, part: &str) -> DltResult<Vec<String>> {
    let rels_part = opc::rels_part_for(part);
    if !pkg.has_part(&rels_part) {
        return Ok(Vec::new());
    }
    let rels = opc::parse_rels(pkg.part(&rels_part)?)?;
    rels.iter().filter(|r| r.rel_type == REL_TABLE).map(|r| opc::resolve_target(part, &r.target)).collect()
}

/// The table part of the sheet `part` whose name is `name`.
pub(crate) fn find_table(pkg: &Package, part: &str, name: &str) -> DltResult<String> {
    for table in sheet_tables(pkg, part)? {
        let d = doc(pkg.part(&table)?)?;
        if d.root_element().attribute("name") == Some(name) || d.root_element().attribute("displayName") == Some(name) {
            return Ok(table);
        }
    }
    Err(invalid(format!("table not found: {name}")))
}

/// Every table part of the workbook (the parts named `xl/tables/*.xml`).
fn all_table_parts(pkg: &Package) -> Vec<String> {
    pkg.names().into_iter().filter(|n| n.starts_with("xl/tables/") && n.ends_with(".xml")).collect()
}

fn next_table_part(pkg: &Package) -> String {
    (1..).map(|n| format!("xl/tables/table{n}.xml")).find(|p| !pkg.has_part(p)).unwrap_or_default()
}

fn next_table_id(pkg: &Package) -> DltResult<u32> {
    let mut max = 0;
    for part in all_table_parts(pkg) {
        let d = doc(pkg.part(&part)?)?;
        max = max.max(d.root_element().attribute("id").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0));
    }
    Ok(max + 1)
}

/// `base` when no table of the workbook has the name, otherwise the first `base` + number that is free.
fn free_name(pkg: &Package, base: &str) -> DltResult<String> {
    let mut used = Vec::new();
    for part in all_table_parts(pkg) {
        let d = doc(pkg.part(&part)?)?;
        used.push(d.root_element().attribute("name").unwrap_or("").to_lowercase());
    }
    Ok((1..).map(|n| format!("{base}{n}")).find(|n| !used.contains(&n.to_lowercase())).unwrap_or_default())
}

fn check_name(pkg: &Package, name: &str, except: Option<&str>) -> DltResult<()> {
    let first = name.chars().next().ok_or_else(|| invalid("table name is empty"))?;
    if name.chars().any(char::is_whitespace) || !(first.is_alphabetic() || first == '_') || name.chars().count() > 255 {
        return Err(invalid("table name must start with a letter or underscore and contain no spaces"));
    }
    for part in all_table_parts(pkg) {
        let d = doc(pkg.part(&part)?)?;
        let existing = d.root_element().attribute("name").unwrap_or("");
        if existing.eq_ignore_ascii_case(name) && Some(existing) != except {
            return Err(invalid(format!("table name already exists: {name}")));
        }
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Header {
    text: String,
    numeric: bool,
    formula: bool,
}

fn read_headers(pkg: &Package, part: &str, ((row, left), (_, right)): Bounds) -> DltResult<Vec<Header>> {
    let mut wanted: std::collections::HashMap<_, _> =
        (left..=right).enumerate().map(|(i, col)| (address(row, col), i)).collect();
    let mut headers = vec![Header::default(); wanted.len()];
    let d = doc(pkg.part(part)?)?;
    let Some(data) = sheet::child(d.root_element(), "sheetData") else { return Ok(headers) };
    let strings = sheet::SharedStrings::default();
    for cell in data.children().filter(Node::is_element).flat_map(|r| r.children().filter(Node::is_element)) {
        let Some(i) = cell.attribute("r").and_then(|address| wanted.remove(address)) else { continue };
        let value = element_child(cell, "v").and_then(|v| v.text()).unwrap_or("");
        let text = match cell.attribute("t") {
            Some("s") => strings.get(pkg, value.parse().map_err(invalid)?)?,
            Some("inlineStr") => sheet::child(cell, "is").map(sheet::string_item_text).unwrap_or_default(),
            _ => value.to_string(),
        };
        let formula = element_child(cell, "f").is_some();
        let numeric = !formula && matches!(cell.attribute("t"), None | Some("n")) && !text.is_empty();
        headers[i] = Header { text, numeric, formula };
        if wanted.is_empty() { break; }
    }
    Ok(headers)
}

/// Excel reserves even the names to the right before suffixing duplicates.
fn create_columns(pkg: &mut Package, part: &str, bounds: Bounds, header: bool) -> DltResult<Vec<String>> {
    let ((row, left), (_, right)) = bounds;
    if !header { return Ok((1..=right - left + 1).map(|i| format!("열{i}")).collect()); }
    let headers = read_headers(pkg, part, bounds)?;
    let mut names: Vec<_> = headers.iter().enumerate()
        .map(|(i, cell)| if cell.text.is_empty() { format!("열{}", i + 1) } else { cell.text.clone() })
        .collect();
    let mut reserved: std::collections::HashSet<_> = names.iter().map(|name| name.to_lowercase()).collect();
    let mut suffixes = std::collections::HashMap::new();
    for (i, (cell, name)) in headers.into_iter().zip(&mut names).enumerate() {
        let next = suffixes.entry(name.to_lowercase()).or_insert(1);
        if *next > 1 {
            loop {
                let candidate = format!("{name}{next}");
                if reserved.insert(candidate.to_lowercase()) {
                    *name = candidate;
                    break;
                }
                *next += 1;
            }
        }
        *next += 1;
        if cell.numeric || cell.text != *name {
            if cell.formula { return Err(invalid("table header would overwrite a formula")); }
            let column = left + i as i32;
            let bytes = sheet::set_cell_with_mode(pkg, part, &address(row, column), row, column, name, true)?;
            pkg.set_part(part, bytes)?;
        }
    }
    Ok(names)
}

/// `tableColumn` elements for `(index, name)` pairs; the id is the index plus one.
fn table_columns_xml<'a>(columns: impl Iterator<Item = (usize, &'a String)>) -> DltResult<String> {
    columns.map(|(i, c)| Ok(format!("<tableColumn id=\"{}\" name=\"{}\"/>", i + 1, xml::escape_attr(c)?))).collect()
}

fn table_xml(id: u32, name: &str, reference: &str, header: bool, columns: &[String], style: &str) -> DltResult<String> {
    let header_rows = if header { "" } else { " headerRowCount=\"0\"" };
    let filter = if header { format!("<autoFilter ref=\"{reference}\"/>") } else { String::new() };
    let cols = table_columns_xml(columns.iter().enumerate())?;
    Ok(format!(
        "<table xmlns=\"{NS}\" id=\"{id}\" name=\"{n}\" displayName=\"{n}\" ref=\"{reference}\" totalsRowShown=\"0\"{header_rows}>{filter}<tableColumns count=\"{}\">{cols}</tableColumns><tableStyleInfo name=\"{}\" showFirstColumn=\"0\" showLastColumn=\"0\" showRowStripes=\"1\" showColumnStripes=\"0\"/></table>",
        columns.len(),
        xml::escape_attr(style)?,
        n = xml::escape_attr(name)?
    ))
}

/// Links the table part `table` to the sheet `part` (relationship, tablePart entry, content type).
fn link(pkg: &mut Package, part: &str, table: &str) -> DltResult<()> {
    let rels_part = opc::rels_part_for(part);
    let mut rels = if pkg.has_part(&rels_part) { opc::parse_rels(pkg.part(&rels_part)?)? } else { Vec::new() };
    let id = opc::next_rel_id(&rels);
    let target = opc::relative_target(part, table);
    rels.push(opc::Relationship { id: id.clone(), rel_type: REL_TABLE.to_string(), target, external: false });
    pkg.set_part(&rels_part, opc::rels_to_xml(&rels))?;

    let mut types = opc::ContentTypes::parse(pkg.part(opc::CONTENT_TYPES_PART)?)?;
    types.set_override(table, TABLE_TYPE);
    pkg.set_part(opc::CONTENT_TYPES_PART, types.to_xml())?;

    let sheet_bytes = pkg.part(part)?.to_vec();
    let fragment = format!("<tablePart xmlns:r=\"{REL_NS}\" r:id=\"{id}\"/>");
    let splices = {
        let d = doc(&sheet_bytes)?;
        let root = d.root_element();
        match sheet::child(root, "tableParts") {
            Some(parts) => {
                let count = parts.children().filter(Node::is_element).count();
                vec![
                    xml::insert_child(&sheet_bytes, &parts.range(), None, &fragment)?,
                    xml::set_attribute(&sheet_bytes, &parts.range(), "count", &(count + 1).to_string())?,
                ]
            }
            None => {
                let before = root.children().find(|n| n.is_element() && n.tag_name().name() == "extLst").map(|n| n.range().start);
                vec![xml::insert_child(&sheet_bytes, &root.range(), before, &format!("<tableParts xmlns=\"{NS}\" count=\"1\">{fragment}</tableParts>"))?]
            }
        }
    };
    pkg.set_part(part, xml::apply_checked(&sheet_bytes, splices)?)
}

/// Creates a table over `bounds` on the sheet `part` (표로 서식 지정). `header` makes the first row the header.
pub(crate) fn create(pkg: &mut Package, part: &str, bounds: Bounds, header: bool, name: Option<&str>, style_name: Option<&str>) -> DltResult<()> {
    if bounds.1 .0 < bounds.0 .0 || bounds.1 .1 < bounds.0 .1 {
        return Err(invalid("table range is reversed"));
    }
    let table_name = match name {
        Some(n) => {
            check_name(pkg, n, None)?;
            n.to_string()
        }
        None => free_name(pkg, "표")?,
    };
    for existing in sheet_tables(pkg, part)? {
        let d = doc(pkg.part(&existing)?)?;
        let other = parse_reference(d.root_element().attribute("ref").unwrap_or("A1"))?;
        if other.0 .0 <= bounds.1 .0 && bounds.0 .0 <= other.1 .0 && other.0 .1 <= bounds.1 .1 && bounds.0 .1 <= other.1 .1 {
            return Err(invalid("table overlaps another table"));
        }
    }
    let columns = create_columns(pkg, part, bounds, header)?;
    let table = next_table_part(pkg);
    let id = next_table_id(pkg)?;
    let xml = table_xml(id, &table_name, &reference(bounds), header, &columns, style_name.unwrap_or(DEFAULT_STYLE))?;
    pkg.set_part(&table, xml.into_bytes())?;
    link(pkg, part, &table)
}

/// Sets the table's style and its four style options (표 디자인 > 표 스타일 옵션).
pub(crate) fn set_style(pkg: &mut Package, part: &str, name: &str, style_name: &str, options: [bool; 4]) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let bytes = pkg.part(&table)?.to_vec();
    let splices = {
        let d = doc(&bytes)?;
        let info = element_child(d.root_element(), "tableStyleInfo").ok_or_else(|| invalid("table has no style"))?;
        let flags = ["showFirstColumn", "showLastColumn", "showRowStripes", "showColumnStripes"];
        let mut edits = vec![xml::set_attribute(&bytes, &info.range(), "name", style_name)?];
        for (flag, on) in flags.iter().zip(options) {
            edits.push(xml::set_attribute(&bytes, &info.range(), flag, if on { "1" } else { "0" })?);
        }
        edits
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, splices)?)
}

/// Shows or hides the totals row (표 디자인 > 요약 행). A shown row is the last row of the table range.
pub(crate) fn set_totals_row(pkg: &mut Package, part: &str, name: &str, visible: bool) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let bytes = pkg.part(&table)?.to_vec();
    let (bounds, shown, columns) = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let bounds = parse_reference(root.attribute("ref").unwrap_or("A1"))?;
        let shown = root.attribute("totalsRowCount").is_some_and(|v| v != "0");
        let columns: Vec<String> = element_child(root, "tableColumns")
            .map(|c| c.children().filter(|n| n.is_element()).map(|n| n.attribute("name").unwrap_or("").to_string()).collect())
            .unwrap_or_default();
        (bounds, shown, columns)
    };
    if shown == visible {
        return Ok(());
    }
    let new_bounds = if visible {
        ((bounds.0 .0, bounds.0 .1), (bounds.1 .0 + 1, bounds.1 .1))
    } else {
        ((bounds.0 .0, bounds.0 .1), (bounds.1 .0 - 1, bounds.1 .1))
    };
    // The totals row is the new last row when shown (label in the first column) and the old last row when hidden (cleared).
    let totals_row = if visible { bounds.1 .0 + 1 } else { bounds.1 .0 };
    for i in 0..columns.len() {
        let column = bounds.0 .1 + i as i32;
        let value = if visible && i == 0 { TOTALS_LABEL } else { "" };
        let bytes = sheet::set_cell(pkg, part, &address(totals_row, column), totals_row, column, value)?;
        pkg.set_part(part, bytes)?;
    }
    let bytes = pkg.part(&table)?.to_vec();
    let splices = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let mut edits = vec![xml::set_attribute(&bytes, &root.range(), "ref", &reference(new_bounds))?];
        if visible {
            edits.push(xml::set_attribute(&bytes, &root.range(), "totalsRowCount", "1")?);
        } else {
            edits.push(xml::set_attribute(&bytes, &root.range(), "totalsRowCount", "0")?);
        }
        edits.push(xml::set_attribute(&bytes, &root.range(), "totalsRowShown", if visible { "1" } else { "0" })?);
        if let Some(filter) = element_child(root, "autoFilter") {
            let filter_ref = if visible { reference(bounds) } else { reference(new_bounds) };
            edits.push(xml::set_attribute(&bytes, &filter.range(), "ref", &filter_ref)?);
        }
        if let Some(cols) = element_child(root, "tableColumns") {
            for (i, col) in cols.children().filter(|n| n.is_element()).enumerate() {
                if visible && i == 0 {
                    edits.push(xml::set_attribute(&bytes, &col.range(), "totalsRowLabel", TOTALS_LABEL)?);
                }
                if !visible {
                    edits.extend(remove_attr(&bytes, &col.range(), "totalsRowLabel")?);
                    edits.extend(remove_attr(&bytes, &col.range(), "totalsRowFunction")?);
                }
            }
        }
        edits
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, splices)?)
}

/// Removes attribute `name` of the element at `range`, when present.
fn remove_attr(bytes: &[u8], range: &std::ops::Range<usize>, name: &str) -> DltResult<Option<xml::Splice>> {
    let Some(value) = xml::attr_value_range(bytes, range.start, name)? else { return Ok(None) };
    let start = value.start.checked_sub(name.len() + 3).ok_or_else(|| invalid("malformed attribute"))?;
    Ok(Some(xml::Splice { range: start..value.end + 1, replacement: Vec::new() }))
}

/// The SUBTOTAL function number of a totals function (표 디자인 > 요약 행, 109 = sum and so on).
fn subtotal_code(total: TableTotal) -> Option<(u32, &'static str)> {
    Some(match total {
        TableTotal::None => return None,
        TableTotal::Average => (101, "average"),
        TableTotal::CountNumbers => (102, "countNums"),
        TableTotal::Count => (103, "count"),
        TableTotal::Max => (104, "max"),
        TableTotal::Min => (105, "min"),
        TableTotal::StdDev => (107, "stdDev"),
        TableTotal::Sum => (109, "sum"),
        TableTotal::Var => (110, "var"),
    })
}

/// Sets the totals function of column `column` (zero-based within the table): the SUBTOTAL formula in the totals row.
pub(crate) fn set_total(pkg: &mut Package, part: &str, name: &str, column: u32, total: TableTotal) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let bytes = pkg.part(&table)?.to_vec();
    let (bounds, header_name, shown) = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let bounds = parse_reference(root.attribute("ref").unwrap_or("A1"))?;
        let shown = root.attribute("totalsRowCount").is_some_and(|v| v != "0");
        let cols = element_child(root, "tableColumns").ok_or_else(|| invalid("table has no columns"))?;
        let col = cols.children().filter(|n| n.is_element()).nth(column as usize).ok_or_else(|| invalid("table column out of range"))?;
        (bounds, col.attribute("name").unwrap_or("").to_string(), shown)
    };
    if !shown {
        return Err(invalid("show the totals row before setting a totals function"));
    }
    let row = bounds.1 .0;
    let cell_column = bounds.0 .1 + column as i32;
    let formula = match subtotal_code(total) {
        Some((code, _)) => format!("=SUBTOTAL({code},{}[{}])", table_name(&bytes)?, table_refs::escape_column(&header_name)),
        None => String::new(),
    };
    let sheet_bytes = sheet::set_cell(pkg, part, &address(row, cell_column), row, cell_column, &formula)?;
    pkg.set_part(part, sheet_bytes)?;
    let bytes = pkg.part(&table)?.to_vec();
    let splices = {
        let d = doc(&bytes)?;
        let cols = element_child(d.root_element(), "tableColumns").ok_or_else(|| invalid("table has no columns"))?;
        let col = cols.children().filter(|n| n.is_element()).nth(column as usize).ok_or_else(|| invalid("table column out of range"))?;
        let mut edits = remove_attr(&bytes, &col.range(), "totalsRowFunction")?.into_iter().collect::<Vec<_>>();
        if let Some((_, function)) = subtotal_code(total) {
            edits.push(xml::set_attribute(&bytes, &col.range(), "totalsRowFunction", function)?);
        }
        edits
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, splices)?)
}

fn table_name(bytes: &[u8]) -> DltResult<String> {
    let d = doc(bytes)?;
    Ok(d.root_element().attribute("displayName").or_else(|| d.root_element().attribute("name")).unwrap_or("").to_string())
}

/// Resizes the table to `bounds` (표 크기 조정). Added columns get default names and header text.
pub(crate) fn resize(pkg: &mut Package, part: &str, name: &str, bounds: Bounds) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let bytes = pkg.part(&table)?.to_vec();
    let (old_columns, shown, header_rows) = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let cols: Vec<String> = element_child(root, "tableColumns")
            .map(|c| c.children().filter(|n| n.is_element()).map(|n| n.attribute("name").unwrap_or("").to_string()).collect())
            .unwrap_or_default();
        (cols, root.attribute("totalsRowCount").is_some_and(|v| v != "0"), root.attribute("headerRowCount").map_or(1, |v| v.parse().unwrap_or(1)))
    };
    // The old bounds and the calculated-column formulas (column index, formula text) of the table.
    let (old_bounds, calculated) = {
        let d = doc(pkg.part(&table)?)?;
        let root = d.root_element();
        let old = parse_reference(root.attribute("ref").unwrap_or("A1"))?;
        let calculated: Vec<(usize, String)> = element_child(root, "tableColumns")
            .map(|c| {
                c.children()
                    .filter(|n| n.is_element())
                    .enumerate()
                    .filter_map(|(i, n)| element_child(n, "calculatedColumnFormula").and_then(|f| f.text()).map(|t| (i, t.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        (old, calculated)
    };
    let width = (bounds.1 .1 - bounds.0 .1 + 1) as usize;
    let header = header_rows > 0;
    let mut columns = old_columns.clone();
    if width > columns.len() {
        for i in columns.len()..width {
            let mut name = format!("열{}", i + 1);
            let mut k = 2;
            while columns.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                name = format!("열{}{}", i + 1, k);
                k += 1;
            }
            columns.push(name);
        }
    }
    columns.truncate(width);
    if header {
        let header_row = bounds.0 .0;
        for (i, col) in columns.iter().enumerate().skip(old_columns.len().min(width)) {
            let column = bounds.0 .1 + i as i32;
            let bytes = sheet::set_cell(pkg, part, &address(header_row, column), header_row, column, col)?;
            pkg.set_part(part, bytes)?;
        }
    }
    let bytes = pkg.part(&table)?.to_vec();
    let body = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let cols_node = element_child(root, "tableColumns").ok_or_else(|| invalid("table has no columns"))?;
        let mut edits = vec![xml::set_attribute(&bytes, &root.range(), "ref", &reference(bounds))?];
        if let Some(filter) = element_child(root, "autoFilter") {
            let filter_bounds = if shown { ((bounds.0 .0, bounds.0 .1), (bounds.1 .0 - 1, bounds.1 .1)) } else { bounds };
            edits.push(xml::set_attribute(&bytes, &filter.range(), "ref", &reference(filter_bounds))?);
        }
        let existing: Vec<Node> = cols_node.children().filter(|n| n.is_element()).collect();
        for col in existing.iter().skip(width) {
            edits.push(xml::remove_element(&col.range()));
        }
        let fragment = table_columns_xml(columns.iter().enumerate().skip(existing.len()))?;
        if !fragment.is_empty() {
            edits.push(xml::insert_child(&bytes, &cols_node.range(), None, &fragment)?);
        }
        edits.push(xml::set_attribute(&bytes, &cols_node.range(), "count", &width.to_string())?);
        edits
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, body)?)?;
    // Calculated columns fill the data rows that the table gains (Excel fills them at once).
    let totals = i32::from(shown);
    for row in (old_bounds.1 .0 - totals + 1)..=(bounds.1 .0 - totals) {
        for (index, formula) in &calculated {
            let column = bounds.0 .1 + *index as i32;
            let bytes = sheet::set_cell(pkg, part, &address(row, column), row, column, &format!("={formula}"))?;
            pkg.set_part(part, bytes)?;
        }
    }
    // Excel also extends the cell formats of the last data row into the rows the table gains (non-default styles only).
    let last_data_row = old_bounds.1 .0 - totals;
    if last_data_row >= old_bounds.0 .0 + header_rows {
        let formats = row_styles(pkg, part, last_data_row, bounds.0 .1, bounds.1 .1)?;
        for row in (last_data_row + 1)..=(bounds.1 .0 - totals) {
            for (column, style) in &formats {
                set_cell_style(pkg, part, row, *column, style)?;
            }
        }
    }
    Ok(())
}

/// The non-default cell styles (`s`) of the cells in `row` from column `first` to `last`, as (column, style index) pairs.
fn row_styles(pkg: &Package, part: &str, row: i32, first: i32, last: i32) -> DltResult<Vec<(i32, String)>> {
    let sheet_doc = sheet::document(pkg.part(part)?)?;
    let mut styles = Vec::new();
    for cell in sheet_doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
        let Some(reference) = cell.attribute("r") else { continue };
        let (cell_row, column) = sheet::coordinate(reference)?;
        if cell_row == row && (first..=last).contains(&column) {
            if let Some(style) = cell.attribute("s").filter(|s| *s != "0") {
                styles.push((column, style.to_string()));
            }
        }
    }
    Ok(styles)
}

/// Sets the cell style (`s`) of the cell at `row`, `column`. A missing row or cell is created empty; an existing cell keeps
/// its value and formula.
fn set_cell_style(pkg: &mut Package, part: &str, row: i32, column: i32, style: &str) -> DltResult<()> {
    let addr = address(row, column);
    let bytes = pkg.part(part)?.to_vec();
    let edit = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        if element_child(root, "sheetProtection").is_some() && !crate::protect::cell_is_editable(pkg, part, &addr)? {
            return Err(DltError::unsupported("the cell is locked on a protected worksheet; unprotect the sheet to change it"));
        }
        let data = element_child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
        let mut found_row = None;
        let mut next_row = None;
        for r in data.children().filter(Node::is_element) {
            let nr: i32 = r.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
            if nr == row {
                found_row = Some(r);
                break;
            }
            if nr > row {
                next_row = Some(r.range().start);
                break;
            }
        }
        match found_row {
            None => xml::insert_child(
                &bytes,
                &data.range(),
                next_row,
                &format!("<row xmlns=\"{NS}\" r=\"{row}\"><c r=\"{addr}\" s=\"{style}\"/></row>"),
            )?,
            Some(r) => {
                let mut found_cell = None;
                let mut next_cell = None;
                for c in r.children().filter(Node::is_element) {
                    if !c.has_tag_name((NS, "c")) {
                        next_cell = Some(c.range().start);
                        break;
                    }
                    let reference = c.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
                    let (_, nc) = sheet::coordinate(reference)?;
                    if nc == column {
                        found_cell = Some(c);
                        break;
                    }
                    if nc > column {
                        next_cell = Some(c.range().start);
                        break;
                    }
                }
                match found_cell {
                    Some(c) => xml::set_attribute(&bytes, &c.range(), "s", style)?,
                    None => xml::insert_child(&bytes, &r.range(), next_cell, &format!("<c xmlns=\"{NS}\" r=\"{addr}\" s=\"{style}\"/>"))?,
                }
            }
        }
    };
    let bytes = xml::apply_checked(&bytes, vec![edit])?;
    pkg.set_part(part, bytes)?;
    Ok(())
}

/// Sets the calculated column `column` (zero-based within the table) of the table `name` (표 디자인 > 계산 열): the table column
/// keeps `formula` as its calculated column formula, and every data cell of the column takes it. `formula` is written as the file
/// stores it (structured references such as `Table1[[#This Row],[Sales]]`); a leading equals sign is dropped. A resize fills the
/// rows it gains with the same formula (see `resize`).
pub(crate) fn set_calculated_column(pkg: &mut Package, part: &str, name: &str, column: u32, formula: &str) -> DltResult<()> {
    let formula = formula.trim();
    let formula = crate::xlfn::with_prefixes(formula.strip_prefix('=').unwrap_or(formula).trim());
    let formula = formula.as_str();
    if formula.is_empty() || formula.encode_utf16().count() > 8192 {
        return Err(invalid("calculated column formula is empty or too long"));
    }
    let table = find_table(pkg, part, name)?;
    let bytes = pkg.part(&table)?.to_vec();
    let (bounds, header_rows, shown) = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let bounds = parse_reference(root.attribute("ref").unwrap_or("A1"))?;
        let header_rows = root.attribute("headerRowCount").map_or(1, |v| v.parse::<i32>().unwrap_or(1));
        let shown = root.attribute("totalsRowCount").is_some_and(|v| v != "0");
        (bounds, header_rows, shown)
    };
    let splices = {
        let d = doc(&bytes)?;
        let cols = element_child(d.root_element(), "tableColumns").ok_or_else(|| invalid("table has no columns"))?;
        let col = cols.children().filter(Node::is_element).nth(column as usize).ok_or_else(|| invalid("table column out of range"))?;
        match element_child(col, "calculatedColumnFormula") {
            Some(existing) => vec![xml::set_text(&bytes, &existing.range(), formula)?],
            // The calculated column formula comes first among the children of a table column (before totalsRowFormula).
            None => {
                let before = col.children().find(Node::is_element).map(|n| n.range().start);
                let fragment = format!("<calculatedColumnFormula>{}</calculatedColumnFormula>", xml::escape_text(formula)?);
                vec![xml::insert_child(&bytes, &col.range(), before, &fragment)?]
            }
        }
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, splices)?)?;
    let cell_column = bounds.0 .1 + column as i32;
    let fill = format!("={formula}");
    for row in (bounds.0 .0 + header_rows)..=(bounds.1 .0 - i32::from(shown)) {
        let bytes = sheet::set_cell(pkg, part, &address(row, cell_column), row, cell_column, &fill)?;
        pkg.set_part(part, bytes)?;
    }
    Ok(())
}

/// Renames the table (표 이름). Structured references to it are rewritten in every formula of the workbook.
pub(crate) fn rename(pkg: &mut Package, part: &str, name: &str, new_name: &str) -> DltResult<()> {
    check_name(pkg, new_name, Some(name))?;
    let table = find_table(pkg, part, name)?;
    let tables = table_refs::load(pkg)?;
    let bytes = pkg.part(&table)?.to_vec();
    let splices = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        vec![
            xml::set_attribute(&bytes, &root.range(), "name", new_name)?,
            xml::set_attribute(&bytes, &root.range(), "displayName", new_name)?,
        ]
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, splices)?)?;
    table_refs::rewrite_package(pkg, &tables, &table_refs::Mode::RenameTable { old: name, new: new_name })?;
    crate::pivot::rename_table_source(pkg, name, new_name)
}

/// Renames the column `old` of table `name` to `new` (a header cell was edited): the column name, and every
/// structured reference to the column.
pub(crate) fn rename_column(pkg: &mut Package, part: &str, name: &str, old: &str, new: &str) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let info = table_refs::read_table(pkg, &table, "")?;
    if new.trim().is_empty() {
        return Err(invalid("column name must not be empty"));
    }
    if info.columns.iter().any(|c| c.as_str() != old && c.to_lowercase() == new.to_lowercase()) {
        return Err(invalid(format!("duplicate column name: {new}")));
    }
    let tables = table_refs::load(pkg)?;
    let bytes = pkg.part(&table)?.to_vec();
    let splice = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let column = element_child(root, "tableColumns")
            .and_then(|c| c.children().find(|n| n.is_element() && n.attribute("name") == Some(old)))
            .ok_or_else(|| invalid(format!("column not found: {old}")))?;
        xml::set_attribute(&bytes, &column.range(), "name", new)?
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, vec![splice])?)?;
    table_refs::rewrite_package(pkg, &tables, &table_refs::Mode::RenameColumn { table: name, old, new })
}

/// Writes `text` into the cell (`row`, `column`) of the sheet `part`. A table header cell renames its column, and every
/// structured reference to the column follows.
pub(crate) fn write_cell_text(pkg: &mut Package, part: &str, address: &str, row: i32, column: i32, text: &str) -> DltResult<()> {
    write_cell_text_with_mode(pkg, part, address, row, column, text, false)
}

pub(crate) fn write_cell_text_with_mode(pkg: &mut Package, part: &str, address: &str, row: i32, column: i32, text: &str, literal: bool) -> DltResult<()> {
    let header = header_cell(pkg, part, row, column)?;
    // A header is text, and its column name is the text: a header typed as `2024` stays a string, and a leading apostrophe is
    // not part of the name (records 101, 179).
    let (text, literal) = if header.is_some() { (text.strip_prefix('\'').unwrap_or(text), true) } else { (text, literal) };
    if header.is_some() && text.trim().is_empty() {
        return Err(invalid("a table header cell must not be empty"));
    }
    let updated = sheet::set_cell_with_mode(pkg, part, address, row, column, text, literal)?;
    pkg.set_part(part, updated)?;
    if let Some((table, old)) = header {
        if old != text {
            rename_column(pkg, part, &table, &old, text)?;
        }
    }
    Ok(())
}

/// The table column whose header cell is (`row`, `column`): (table name, column name). None for other cells.
pub(crate) fn header_cell(pkg: &Package, part: &str, row: i32, column: i32) -> DltResult<Option<(String, String)>> {
    for table in sheet_tables(pkg, part)? {
        let info = table_refs::read_table(pkg, &table, "")?;
        if !info.header || info.bounds.0 .0 != row || column < info.bounds.0 .1 || column > info.bounds.1 .1 {
            continue;
        }
        let old = info.columns.get((column - info.bounds.0 .1) as usize).cloned().unwrap_or_default();
        return Ok(Some((info.name, old)));
    }
    Ok(None)
}

/// Shows or hides the header row of table `name` (표 디자인 > 머리글 행); the column names stay in the table. Hiding
/// clears the header cells and removes the filter buttons. Showing writes the column names into the row above.
pub(crate) fn set_header_row(pkg: &mut Package, part: &str, name: &str, visible: bool) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let info = table_refs::read_table(pkg, &table, "")?;
    if info.header == visible {
        return Ok(());
    }
    let ((r1, c1), (r2, c2)) = info.bounds;
    let totals = i32::from(info.totals);
    let new_top = if visible {
        if r1 <= 1 {
            return Err(invalid("no row above the table for its header"));
        }
        r1 - 1
    } else {
        r1 + 1
    };
    for (i, col) in info.columns.iter().enumerate() {
        let column = c1 + i as i32;
        let (row, text) = if visible { (new_top, col.as_str()) } else { (r1, "") };
        let bytes = sheet::set_cell(pkg, part, &address(row, column), row, column, text)?;
        pkg.set_part(part, bytes)?;
    }
    let bytes = pkg.part(&table)?.to_vec();
    let body = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let mut edits = vec![xml::set_attribute(&bytes, &root.range(), "ref", &reference(((new_top, c1), (r2, c2))))?];
        if visible {
            if let Some(splice) = remove_attr(&bytes, &root.range(), "headerRowCount")? {
                edits.push(splice);
            }
        } else {
            edits.push(xml::set_attribute(&bytes, &root.range(), "headerRowCount", "0")?);
        }
        if let Some(filter) = element_child(root, "autoFilter") {
            edits.push(xml::remove_element(&filter.range()));
        }
        if visible {
            let filter = reference(((new_top, c1), (r2 - totals, c2)));
            let columns_start = element_child(root, "tableColumns").ok_or_else(|| invalid("table has no columns"))?.range().start;
            edits.push(xml::insert_child(&bytes, &root.range(), Some(columns_start), &format!("<autoFilter xmlns=\"{NS}\" ref=\"{filter}\"/>"))?);
        }
        edits
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, body)?)
}

/// Shows or hides the filter buttons of the table `name` (표 디자인 > 필터 단추). Showing them turns the header row on when it is
/// off, as Excel does. Hiding them removes the autoFilter; when its filter criteria had hidden rows, the rows of the data area
/// are shown again. Rows hidden by hand, without criteria, stay hidden.
pub(crate) fn set_filter_button(pkg: &mut Package, part: &str, name: &str, visible: bool) -> DltResult<()> {
    let table = find_table(pkg, part, name)?;
    let info = table_refs::read_table(pkg, &table, "")?;
    if visible {
        if !info.header {
            return set_header_row(pkg, part, name, true);
        }
        let bytes = pkg.part(&table)?.to_vec();
        let edits = {
            let d = doc(&bytes)?;
            let root = d.root_element();
            if element_child(root, "autoFilter").is_some() {
                return Ok(());
            }
            let ((r1, c1), (r2, c2)) = info.bounds;
            let filter = reference(((r1, c1), (r2 - i32::from(info.totals), c2)));
            let columns_start = element_child(root, "tableColumns").ok_or_else(|| invalid("table has no columns"))?.range().start;
            vec![xml::insert_child(&bytes, &root.range(), Some(columns_start), &format!("<autoFilter xmlns=\"{NS}\" ref=\"{filter}\"/>"))?]
        };
        return pkg.set_part(&table, xml::apply_checked(&bytes, edits)?);
    }
    let bytes = pkg.part(&table)?.to_vec();
    let (edits, has_criteria) = {
        let d = doc(&bytes)?;
        let root = d.root_element();
        let Some(filter) = element_child(root, "autoFilter") else { return Ok(()) };
        (vec![xml::remove_element(&filter.range())], element_child(filter, "filterColumn").is_some())
    };
    pkg.set_part(&table, xml::apply_checked(&bytes, edits)?)?;
    if has_criteria {
        let ((r1, _), (r2, _)) = info.bounds;
        show_rows(pkg, part, r1 + i32::from(info.header), r2 - i32::from(info.totals))?;
    }
    Ok(())
}

/// Removes the `hidden` attribute of the rows `first`..=`last` (one-based) of the worksheet part `part`.
fn show_rows(pkg: &mut Package, part: &str, first: i32, last: i32) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let edits = {
        let d = doc(&bytes)?;
        let data = element_child(d.root_element(), "sheetData").ok_or_else(|| invalid("worksheet has no sheetData"))?;
        let mut edits = Vec::new();
        for row in data.children().filter(|n| n.is_element()) {
            let Some(index) = row.attribute("r").and_then(|v| v.parse::<i32>().ok()) else { continue };
            if (first..=last).contains(&index) && matches!(row.attribute("hidden"), Some("1" | "true")) {
                edits.extend(remove_attr(&bytes, &row.range(), "hidden")?);
            }
        }
        edits
    };
    pkg.set_part(part, xml::apply_checked(&bytes, edits)?)
}

/// Registers every table of the workbook with the calculation engine, so that structured references evaluate.
pub(crate) fn register(pkg: &Package, workbook: &mut ironcalc::base::types::Workbook) -> DltResult<()> {
    use ironcalc::base::types::{Table, TableColumn, TableStyleInfo};
    for (index, part) in sheet::parts(pkg)?.iter().enumerate() {
        if sheet::part_kind(pkg, part)? != "worksheet" {
            continue;
        }
        let Some(sheet_name) = workbook.worksheets.get(index).map(|s| s.name.clone()) else { continue };
        for table in sheet_tables(pkg, part)? {
            let d = doc(pkg.part(&table)?)?;
            let root = d.root_element();
            let name = root.attribute("displayName").or_else(|| root.attribute("name")).unwrap_or("").to_string();
            let Some(reference) = root.attribute("ref").map(str::to_string) else { continue };
            let columns = element_child(root, "tableColumns")
                .map(|c| {
                    c.children()
                        .filter(|n| n.is_element())
                        .enumerate()
                        .map(|(i, n)| TableColumn {
                            id: n.attribute("id").and_then(|v| v.parse().ok()).unwrap_or(i as u32 + 1),
                            name: n.attribute("name").unwrap_or("").to_string(),
                            totals_row_label: n.attribute("totalsRowLabel").map(str::to_string),
                            totals_row_function: n.attribute("totalsRowFunction").map(str::to_string),
                            ..Default::default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            let style_node = element_child(root, "tableStyleInfo");
            let flag = |attr: &str| style_node.and_then(|n| n.attribute(attr)).is_some_and(|v| v == "1" || v == "true");
            let style_info = TableStyleInfo {
                name: style_node.and_then(|n| n.attribute("name")).map(str::to_string),
                show_first_column: flag("showFirstColumn"),
                show_last_column: flag("showLastColumn"),
                show_row_stripes: flag("showRowStripes"),
                show_column_stripes: flag("showColumnStripes"),
            };
            workbook.tables.insert(
                name.clone(),
                Table {
                    name: name.clone(),
                    display_name: name,
                    sheet_name: sheet_name.clone(),
                    reference,
                    totals_row_count: root.attribute("totalsRowCount").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0),
                    header_row_count: root.attribute("headerRowCount").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1),
                    header_row_dxf_id: None,
                    data_dxf_id: None,
                    totals_row_dxf_id: None,
                    columns,
                    style_info,
                    has_filters: element_child(root, "autoFilter").is_some_and(|f| crate::filter::has_criteria(&f)),
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn table_xml_lists_columns_and_style() {
        let xml = table_xml(3, "표1", "A1:B4", true, &["Qty".to_string(), "열2".to_string()], "TableStyleLight9").unwrap();
        assert!(xml.contains(r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="3" name="표1" displayName="표1" ref="A1:B4" totalsRowShown="0"><autoFilter ref="A1:B4"/><tableColumns count="2"><tableColumn id="1" name="Qty"/><tableColumn id="2" name="열2"/></tableColumns><tableStyleInfo name="TableStyleLight9""#), "{xml}");
    }

    #[test]
    fn structured_column_names_escape_special_characters() {
        assert_eq!(table_refs::escape_column("a[b]"), "a'[b']");
        assert_eq!(table_refs::escape_column("plain"), "plain");
    }

    /// A name with `&` is escaped once: renaming the table and a column to "R&D" stores `R&amp;D`, which reads back as "R&D".
    #[test]
    fn renamed_names_are_escaped_once() {
        let (mut pkg, part) = filter_fixture();
        rename(&mut pkg, &part, "Table1", "R&D").expect("rename table");
        rename_column(&mut pkg, &part, "R&D", "Price", "P&L").expect("rename column");
        let table = find_table(&pkg, &part, "R&D").expect("found by its unescaped name");
        let text = text_of(&pkg, &table);
        assert!(text.contains(r#"name="R&amp;D" displayName="R&amp;D""#), "{text}");
        assert!(text.contains(r#"name="P&amp;L""#), "{text}");
        assert!(!text.contains("&amp;amp;"), "{text}");
    }

    /// The `t` type of a cell ("n" when absent), read from the sheet part.
    fn cell_type(pkg: &Package, part: &str, address: &str) -> String {
        let bytes = pkg.part(part).expect("part").to_vec();
        let d = doc(&bytes).expect("xml");
        let cell = d.descendants().find(|n| n.has_tag_name((NS, "c")) && n.attribute("r") == Some(address)).expect("cell");
        cell.attribute("t").unwrap_or("n").to_string()
    }

    /// A header typed as a number is stored as text, as its column name is: Excel repairs a table whose header cell is a number (records 101, 179).
    #[test]
    fn a_header_typed_as_a_number_is_stored_as_text() {
        let (mut pkg, part) = filter_fixture();
        write_cell_text(&mut pkg, &part, "B1", 1, 2, "2024").expect("header");
        assert_eq!(cell_type(&pkg, &part, "B1"), "inlineStr");
        assert_eq!(read_headers(&pkg, &part, ((1, 2), (1, 2))).unwrap()[0].text, "2024");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        assert!(text_of(&pkg, &table).contains(r#"name="2024""#));
    }

    #[test]
    fn creating_headers_never_replaces_a_formula_without_a_cached_value() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let xml = sheet::set_cell(&pkg, &part, "A1", 1, 1, "=1+1").unwrap();
        pkg.set_part(&part, xml.clone()).unwrap();
        assert!(create(&mut pkg, &part, ((1, 1), (2, 2)), true, None, None).is_err());
        assert_eq!(pkg.part(&part).unwrap(), xml);
    }

    #[test]
    fn scale_audit_shared_headers_use_one_index_and_keep_escaped_strings() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        let strings = format!(r#"<sst xmlns="{NS}"><si><t>A&amp;B</t></si><si><t>Cost</t></si></sst>"#);
        let rows = format!(r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1" t="s"><v>1</v></c><c r="B1" t="s"><v>0</v></c><c r="C1" t="inlineStr"><is><t>A&amp;B</t></is></c></row></sheetData></worksheet>"#);
        pkg.set_part("xl/sharedStrings.xml", strings.into_bytes()).unwrap();
        pkg.set_part(&part, rows.into_bytes()).unwrap();
        sheet::SHARED_PARSES.set(0);
        let names = create_columns(&mut pkg, &part, ((1, 1), (2, 3)), true).unwrap();
        assert_eq!(sheet::SHARED_PARSES.get(), 1);
        assert_eq!(names, ["Cost", "A&B", "A&B2"]);
        assert!(text_of(&pkg, &part).contains(">A&amp;B2</t>"));
    }

    #[test]
    fn scale_audit_table_headers_match_excel_after_duplicate_names() {
        // Excel 16.0 build 10417. See docs/office/excel-create-table-headers-model.md.
        for (input, expected) in [
            ("Cost,Cost", "Cost,Cost2"),
            ("Cost,cost", "Cost,cost2"),
            ("Cost,Cost,Cost", "Cost,Cost2,Cost3"),
            ("Cost,Cost2,Cost", "Cost,Cost2,Cost3"),
            ("Cost,Cost,Cost2", "Cost,Cost3,Cost2"),
            ("Cost, Cost ", "Cost, Cost "),
            ("매출,매출", "매출,매출2"),
            ("café,CAFÉ", "café,CAFÉ2"),
            ("Revenue2,Revenue2", "Revenue2,Revenue22"),
        ] {
            let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
            let part = sheet::parts(&pkg).unwrap().remove(0);
            let width = input.split(',').count() as i32;
            for (col, name) in (1..).zip(input.split(',')) {
                let xml = sheet::set_cell(&pkg, &part, &address(1, col), 1, col, name).unwrap();
                pkg.set_part(&part, xml).unwrap();
            }
            create(&mut pkg, &part, ((1, 1), (2, width)), true, Some("Table1"), None).unwrap();
            let table = find_table(&pkg, &part, "Table1").unwrap();
            let names = table_refs::read_table(&pkg, &table, "").unwrap().columns;
            assert_eq!(names.join(","), expected);
            for (cell, name) in read_headers(&pkg, &part, ((1, 1), (2, width))).unwrap().into_iter().zip(names) {
                assert_eq!(cell.text, name);
            }
        }
    }

    /// Creating a table over a numeric header cell stores the header as text too.
    #[test]
    fn a_table_over_a_numeric_header_keeps_the_header_as_text() {
        let blank = crate::blank().expect("blank");
        let mut pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        for (address, row, column, input) in [("A1", 1, 1, "2024"), ("B1", 1, 2, "Price"), ("A2", 2, 1, "10"), ("B2", 2, 2, "3")] {
            let bytes = sheet::set_cell(&pkg, &part, address, row, column, input).expect("cell");
            pkg.set_part(&part, bytes).expect("set cell");
        }
        create(&mut pkg, &part, ((1, 1), (2, 2)), true, Some("Table1"), None).expect("create");
        assert_eq!(cell_type(&pkg, &part, "A1"), "inlineStr");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        assert!(text_of(&pkg, &table).contains(r#"name="2024""#));
    }

    /// A leading apostrophe marks text in Excel: the header shows `Net` and the column is named `Net`.
    #[test]
    fn an_apostrophe_header_is_the_column_name_without_it() {
        let (mut pkg, part) = filter_fixture();
        write_cell_text(&mut pkg, &part, "B1", 1, 2, "'Net").expect("header");
        assert_eq!(read_headers(&pkg, &part, ((1, 2), (1, 2))).unwrap()[0].text, "Net");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        assert!(text_of(&pkg, &table).contains(r#"name="Net""#));
    }

    fn filter_fixture() -> (Package, String) {
        let blank = crate::blank().expect("blank");
        let mut pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        let cells = [("A1", 1, 1, "Sales"), ("B1", 1, 2, "Price"), ("A2", 2, 1, "10"), ("A3", 3, 1, "20"), ("A4", 4, 1, "10")];
        for (address, row, column, input) in cells {
            let bytes = sheet::set_cell(&pkg, &part, address, row, column, input).expect("cell");
            pkg.set_part(&part, bytes).expect("set cell");
        }
        create(&mut pkg, &part, ((1, 1), (4, 2)), true, Some("Table1"), None).expect("create");
        (pkg, part)
    }

    fn text_of(pkg: &Package, part: &str) -> String {
        String::from_utf8(pkg.part(part).expect("part").to_vec()).expect("utf8")
    }

    #[test]
    fn filter_button_adds_and_removes_the_auto_filter() {
        let (mut pkg, part) = filter_fixture();
        let table = find_table(&pkg, &part, "Table1").expect("table");
        set_filter_button(&mut pkg, &part, "Table1", false).expect("hide");
        assert!(!text_of(&pkg, &table).contains("autoFilter"));
        set_filter_button(&mut pkg, &part, "Table1", true).expect("show");
        let text = text_of(&pkg, &table);
        assert!(text.contains("<autoFilter") && text.contains("ref=\"A1:B4\""), "{text}");
    }

    #[test]
    fn filter_button_on_turns_the_header_row_on_when_it_is_off() {
        let (mut pkg, part) = filter_fixture();
        set_header_row(&mut pkg, &part, "Table1", false).expect("header off");
        set_filter_button(&mut pkg, &part, "Table1", true).expect("button on");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        let info = table_refs::read_table(&pkg, &table, "").expect("info");
        assert!(info.header);
        assert_eq!(info.bounds, ((1, 1), (4, 2)));
        assert!(text_of(&pkg, &table).contains("<autoFilter"));
    }

    #[test]
    fn hiding_the_filter_button_shows_the_rows_its_criteria_hid() {
        let (mut pkg, part) = filter_fixture();
        let table = find_table(&pkg, &part, "Table1").expect("table");
        set_filter_button(&mut pkg, &part, "Table1", false).expect("hide");
        set_filter_button(&mut pkg, &part, "Table1", true).expect("show");
        let plain = format!("<autoFilter xmlns=\"{NS}\" ref=\"A1:B4\"/>");
        let criteria = format!("<autoFilter xmlns=\"{NS}\" ref=\"A1:B4\"><filterColumn colId=\"0\"><filters><filter val=\"10\"/></filters></filterColumn></autoFilter>");
        let filtered_table = text_of(&pkg, &table).replace(&plain, &criteria);
        pkg.set_part(&table, filtered_table.into_bytes()).expect("criteria");
        let hidden_sheet = text_of(&pkg, &part).replacen("r=\"3\">", "r=\"3\" hidden=\"1\">", 1);
        assert!(hidden_sheet.contains("hidden=\"1\""), "setup: row 3 not hidden: {hidden_sheet}");
        pkg.set_part(&part, hidden_sheet.into_bytes()).expect("hide row");
        set_filter_button(&mut pkg, &part, "Table1", false).expect("hide button");
        assert!(!text_of(&pkg, &table).contains("autoFilter"));
        assert!(!text_of(&pkg, &part).contains("hidden=\"1\""));
    }

    #[test]
    fn hiding_the_filter_button_keeps_rows_hidden_by_hand_without_criteria() {
        let (mut pkg, part) = filter_fixture();
        let hidden_sheet = text_of(&pkg, &part).replacen("r=\"3\">", "r=\"3\" hidden=\"1\">", 1);
        assert!(hidden_sheet.contains("hidden=\"1\""), "setup: row 3 not hidden: {hidden_sheet}");
        pkg.set_part(&part, hidden_sheet.into_bytes()).expect("hide row");
        set_filter_button(&mut pkg, &part, "Table1", false).expect("hide button");
        assert!(text_of(&pkg, &part).contains("hidden=\"1\""));
    }

    #[test]
    fn calculated_column_fills_the_data_rows_and_is_kept_on_the_column() {
        let (mut pkg, part) = filter_fixture();
        set_calculated_column(&mut pkg, &part, "Table1", 1, "=Table1[[#This Row],[Sales]]*2").expect("calc");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        let text = text_of(&pkg, &table);
        assert!(text.contains(r#"<tableColumn id="2" name="Price"><calculatedColumnFormula>Table1[[#This Row],[Sales]]*2</calculatedColumnFormula></tableColumn>"#), "{text}");
        let sheet = text_of(&pkg, &part);
        assert_eq!(sheet.matches("Table1[[#This Row],[Sales]]*2</f>").count(), 3, "B2 to B4 take the formula, the header does not: {sheet}");
    }

    #[test]
    fn inserted_rows_inherit_the_calculated_column_in_one_batch() {
        let (mut pkg, part) = filter_fixture();
        set_calculated_column(&mut pkg, &part, "Table1", 1, "=Table1[[#This Row],[Sales]]*2").unwrap();
        let changed = crate::structural::apply(&mut pkg, 0, crate::refshift::Axis::Row, 2, 2, true).unwrap();
        assert!(changed.contains("1!B3") && changed.contains("1!B4"));
        assert_eq!(text_of(&pkg, &part).matches("Table1[[#This Row],[Sales]]*2</f>").count(), 5);
    }

    #[test]
    fn resize_fills_the_rows_the_table_gains_with_the_calculated_formula() {
        let (mut pkg, part) = filter_fixture();
        set_calculated_column(&mut pkg, &part, "Table1", 1, "=Table1[[#This Row],[Sales]]*2").expect("calc");
        resize(&mut pkg, &part, "Table1", ((1, 1), (6, 2))).expect("resize");
        let sheet = text_of(&pkg, &part);
        assert_eq!(sheet.matches("Table1[[#This Row],[Sales]]*2</f>").count(), 5, "B2 to B6 take the formula: {sheet}");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        assert!(text_of(&pkg, &table).contains(r#"ref="A1:B6""#));
    }

    #[test]
    fn a_second_calculated_formula_replaces_the_first_and_bad_input_is_refused() {
        let (mut pkg, part) = filter_fixture();
        set_calculated_column(&mut pkg, &part, "Table1", 1, "Table1[[#This Row],[Sales]]*2").expect("first");
        set_calculated_column(&mut pkg, &part, "Table1", 1, "=Table1[[#This Row],[Sales]]*3").expect("second");
        let table = find_table(&pkg, &part, "Table1").expect("table");
        let text = text_of(&pkg, &table);
        assert_eq!(text.matches("<calculatedColumnFormula>").count(), 1, "{text}");
        assert!(text.contains("<calculatedColumnFormula>Table1[[#This Row],[Sales]]*3</calculatedColumnFormula>"), "{text}");
        assert!(set_calculated_column(&mut pkg, &part, "Table1", 2, "Table1[[#This Row],[Sales]]").is_err(), "column 2 is outside the table");
        assert!(set_calculated_column(&mut pkg, &part, "Table1", 0, "=").is_err(), "an empty formula is refused");
        assert!(set_calculated_column(&mut pkg, &part, "Missing", 0, "1").is_err(), "an unknown table is refused");
    }

    fn style_at(pkg: &Package, part: &str, address: &str) -> Option<String> {
        let bytes = pkg.part(part).expect("part");
        let d = doc(bytes).expect("xml");
        d.descendants().find(|n| n.has_tag_name((NS, "c")) && n.attribute("r") == Some(address)).and_then(|n| n.attribute("s")).map(str::to_owned)
    }

    #[test]
    fn resize_extends_the_cell_format_of_the_last_data_row_into_the_rows_it_gains() {
        let (mut pkg, part) = filter_fixture();
        let styled = text_of(&pkg, &part).replacen("r=\"A4\"", "r=\"A4\" s=\"3\"", 1);
        pkg.set_part(&part, styled.into_bytes()).expect("style A4");
        resize(&mut pkg, &part, "Table1", ((1, 1), (6, 2))).expect("resize");
        assert_eq!(style_at(&pkg, &part, "A4").as_deref(), Some("3"), "the last data row keeps its format");
        assert_eq!(style_at(&pkg, &part, "A5").as_deref(), Some("3"));
        assert_eq!(style_at(&pkg, &part, "A6").as_deref(), Some("3"));
        assert_eq!(style_at(&pkg, &part, "B5"), None, "B4 has no format, so the new B cells get none");
    }

    #[test]
    fn subtotal_codes_match_excel() {
        assert_eq!(subtotal_code(TableTotal::Sum), Some((109, "sum")));
        assert_eq!(subtotal_code(TableTotal::Count), Some((103, "count")));
        assert_eq!(subtotal_code(TableTotal::Var), Some((110, "var")));
        assert_eq!(subtotal_code(TableTotal::None), None);
    }
}
