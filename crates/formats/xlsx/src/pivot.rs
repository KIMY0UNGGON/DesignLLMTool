//! Pivot tables (X5-F): create (삽입 > 피벗 테이블), refresh (새로 고침), change the layout or the source, and delete. A pivot table
//! is the table part, its cache definition and records, the cells it shows, and the relationships and content types that tie them
//! together. The values come from the calculation model of the source range; the shown cells are written as ordinary cell values so
//! the grid and a file opened in Excel show the same numbers before any refresh.
use super::pivot_cache::{self, CacheMeta, REL};
use super::pivot_layout::{ItemKind, Layout, Out, Source};
use super::pivot_xml;
use super::{sheet, style};
use designllm_contracts::{
    DltError, DltResult, OfficeEdit, StylePatch, WorkbookPivotItems, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotStyleLook,
    WorkbookPivotTable,
};
use designllm_package::{opc, xml, Package};
use ironcalc::base::{cell::CellValue, Model};
use roxmltree::Document;
use std::collections::{BTreeMap, BTreeSet};

/// The style the table gets when its spec names none (the same default `pivot_xml` writes).
const DEFAULT_STYLE: &str = designllm_contracts::DEFAULT_PIVOT_STYLE;

const BOOK: &str = "xl/workbook.xml";
const BOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
const CONTENT_TYPES: &str = "[Content_Types].xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_PIVOT_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable";
const REL_PIVOT_CACHE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";
const REL_PIVOT_RECORDS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheRecords";
const CT_PIVOT_TABLE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml";
const CT_PIVOT_CACHE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml";
const CT_PIVOT_RECORDS: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml";
/// Workbook elements that come after `pivotCaches` (ECMA-376 order), used to place a new `pivotCaches` before them.
const AFTER_PIVOT_CACHES: [&str; 6] = ["smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst"];

fn invalid(message: impl Into<String>) -> DltError {
    DltError::invalid(format!("XLSX: {}", message.into()))
}

/// The A1 address of a one-based cell.
pub(crate) fn a1(row: i32, column: i32) -> String {
    let mut n = column;
    let mut letters = String::new();
    while n > 0 {
        letters.insert(0, (b'A' + ((n - 1) % 26) as u8) as char);
        n = (n - 1) / 26;
    }
    format!("{letters}{row}")
}

/// A normalised one-based rectangle (top, left, bottom, right) from an A1 range.
fn rect(reference: &str) -> DltResult<(i32, i32, i32, i32)> {
    let ((r0, c0), (r1, c1)) = sheet::bounds(&reference.to_ascii_uppercase())?;
    Ok((r0.min(r1), c0.min(c1), r0.max(r1), c0.max(c1)))
}

/// One pivot table of the workbook and the parts it uses.
#[derive(Debug, Clone)]
struct Found {
    name: String,
    table: String,
    sheet: String,
    cache: String,
    records: Option<String>,
}

/// The relationships of a part, empty when the part has no `.rels`.
fn rels_of(pkg: &Package, owner: &str) -> DltResult<Vec<opc::Relationship>> {
    let rels = opc::rels_part_for(owner);
    if pkg.has_part(&rels) { opc::parse_rels(pkg.part(&rels)?) } else { Ok(Vec::new()) }
}

fn write_rels(pkg: &mut Package, owner: &str, rels: &[opc::Relationship]) -> DltResult<()> {
    let path = opc::rels_part_for(owner);
    if rels.is_empty() {
        if pkg.has_part(&path) {
            pkg.remove_part(&path)?;
        }
        return Ok(());
    }
    pkg.set_part(&path, opc::rels_to_xml(rels))
}

use opc::next_rel_id;

/// The smallest index `k` such that `{prefix}{k}{suffix}` is not a part of the package.
fn next_part(pkg: &Package, prefix: &str, suffix: &str) -> String {
    (1..).map(|k| format!("{prefix}{k}{suffix}")).find(|p| !pkg.has_part(p)).unwrap_or_default()
}

/// Every pivot table of the workbook, with its sheet, cache and records parts.
fn find_all(pkg: &Package, parts: &[String]) -> DltResult<Vec<Found>> {
    let mut found = Vec::new();
    for sheet_part in parts {
        for rel in rels_of(pkg, sheet_part)?.into_iter().filter(|r| !r.external && r.rel_type == REL_PIVOT_TABLE) {
            let table = opc::resolve_target(sheet_part, &rel.target)?;
            let table_bytes = pkg.part(&table)?;
            let name = Document::parse(std::str::from_utf8(table_bytes).map_err(|_| invalid("pivot table is not UTF-8"))?)
                .map_err(|e| invalid(format!("pivot table is not valid XML: {e}")))?
                .root_element()
                .attribute("name")
                .unwrap_or_default()
                .to_owned();
            let mut cache = String::new();
            let mut records = None;
            for trel in rels_of(pkg, &table)?.into_iter().filter(|r| !r.external && r.rel_type == REL_PIVOT_CACHE) {
                cache = opc::resolve_target(&table, &trel.target)?;
            }
            if !cache.is_empty() {
                for crel in rels_of(pkg, &cache)?.into_iter().filter(|r| !r.external && r.rel_type == REL_PIVOT_RECORDS) {
                    records = Some(opc::resolve_target(&cache, &crel.target)?);
                }
            }
            found.push(Found { name, table, sheet: sheet_part.clone(), cache, records });
        }
    }
    Ok(found)
}

fn find(pkg: &Package, parts: &[String], name: &str) -> DltResult<Found> {
    find_all(pkg, parts)?
        .into_iter()
        .find(|f| f.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| invalid(format!("pivot table {name} was not found")))
}

/// Writes one cell value: text is literal, numbers are numbers, nothing clears the cell.
fn put(pkg: &mut Package, part: &str, row: i32, column: i32, value: &Out) -> DltResult<()> {
    let input = match value {
        Out::Blank => String::new(),
        // -0.0 == 0.0, but it would be written as "-0".
        Out::Number(n) => format!("{}", if *n == 0.0 { 0.0 } else { *n }),
        Out::Text(text) => format!("'{text}"),
    };
    let bytes = sheet::set_cell(pkg, part, &a1(row, column), row, column, &input)?;
    pkg.set_part(part, bytes)
}

/// Clears a rectangle of cells and resets their formats, so a rebuilt table does not keep the number formats or indents of the old one.
fn clear(pkg: &mut Package, part: &str, rect: (i32, i32, i32, i32)) -> DltResult<()> {
    let (top, left, bottom, right) = rect;
    for row in top..=bottom {
        for column in left..=right {
            put(pkg, part, row, column, &Out::Blank)?;
        }
    }
    style::clear_formats(pkg, part, ((top, left), (bottom, right)))
}

/// The look of a table's style, or None when the style name is not a built-in one (the cells then keep their formats).
fn look_of(spec: &WorkbookPivotSpec) -> Option<WorkbookPivotStyleLook> {
    WorkbookPivotStyleLook::of(spec.style.as_deref().unwrap_or(DEFAULT_STYLE))
}

fn value_format_ids(pkg: &mut Package, spec: &WorkbookPivotSpec) -> DltResult<Vec<Option<i32>>> {
    spec.values.iter().map(|value| {
        let format = value.number_format.as_deref().or_else(|| (value.show_as != designllm_contracts::WorkbookPivotShowAs::None).then_some("0.00%"));
        format.map(|format| style::ensure_number_format(pkg, format)).transpose()
    }).collect()
}

/// Writes the look of the table's style into its cells: the header rows, then the subtotal and grand total rows and columns.
/// Excel draws a pivot style when it shows the table; here the cells carry the look, so the grid and the saved file show the same.
fn apply_look(pkg: &mut Package, part: &str, layout: &Layout, look: &WorkbookPivotStyleLook, top: i32, left: i32) -> DltResult<()> {
    let rows = layout.body.len() as i32;
    let width = layout.body.first().map_or(0, Vec::len) as i32;
    let header = layout.header_rows as i32;
    if rows == 0 || width == 0 {
        return Ok(());
    }
    let header_patch = StylePatch { bold: Some(true), color: Some(look.header_text()), fill: look.header_fill(), ..Default::default() };
    let total_patch = StylePatch { bold: Some(true), fill: Some(look.total_fill()), ..Default::default() };
    for r in 0..header.min(rows) {
        style::apply(pkg, part, ((top + r, left), (top + r, left + width - 1)), &header_patch)?;
    }
    // Body row `header + r` is `row_items[r]`; body column `label_columns + c` is `col_items[c]`.
    for (r, item) in layout.row_items.iter().enumerate() {
        let row = top + header + r as i32;
        if item.kind != ItemKind::Item && row < top + rows {
            style::apply(pkg, part, ((row, left), (row, left + width - 1)), &total_patch)?;
        }
    }
    for (c, item) in layout.col_items.iter().enumerate() {
        let column = left + layout.label_columns as i32 + c as i32;
        if item.kind != ItemKind::Item && header < rows && column < left + width {
            style::apply(pkg, part, ((top + header, column), (top + rows - 1, column)), &total_patch)?;
        }
    }
    Ok(())
}

/// Writes the page fields above the body and the body itself, then applies the number formats, the compact indents and the look.
fn write_block(pkg: &mut Package, part: &str, layout: &Layout, field_names: &[String], top: i32, left: i32, look: Option<&WorkbookPivotStyleLook>) -> DltResult<()> {
    let page_rows = layout.page_rows() as i32;
    for (i, (field, item)) in layout.page_fields.iter().enumerate() {
        let row = top - page_rows + i as i32;
        put(pkg, part, row, left, &Out::Text(field_names[*field].clone()))?;
        let selected = match item {
            Some(position) => layout.items[*field][*position].label(),
            None => "(모두)".into(),
        };
        put(pkg, part, row, left + 1, &Out::Text(selected))?;
    }
    for (r, row_cells) in layout.body.iter().enumerate() {
        for (c, cell) in row_cells.iter().enumerate() {
            put(pkg, part, top + r as i32, left + c as i32, &cell.value)?;
        }
    }
    for (r, row_cells) in layout.body.iter().enumerate() {
        for (c, cell) in row_cells.iter().enumerate() {
            let address = (top + r as i32, left + c as i32);
            if let Some(code) = &cell.number_format {
                style::format(pkg, part, (address, address), Some(code), None)?;
            }
            if cell.indent > 0 {
                style::indent(pkg, part, (address, address), cell.indent as i32)?;
            }
        }
    }
    if let Some(look) = look {
        apply_look(pkg, part, layout, look, top, left)?;
    }
    Ok(())
}

/// The body rectangle of a layout placed at (top, left).
fn body_rect(layout: &Layout, top: i32, left: i32) -> (i32, i32, i32, i32) {
    let rows = layout.body.len() as i32;
    let width = layout.body.first().map_or(0, Vec::len) as i32;
    (top, left, top + rows - 1, left + width - 1)
}

/// Keeps explicit cell formats with uniquely identifiable row labels and value captions across a rebuild.
fn preserved_item_formats(pkg: &Package, part: &str, model: &Model, sheet_index: u32, old: (i32, i32, i32, i32), old_headers: usize, old_keys: &[Option<String>], layout: &Layout, fields: &[String]) -> DltResult<Vec<((i32, i32), usize, Option<String>)>> {
    fn model_key(value: CellValue) -> Option<String> {
        match value { CellValue::String(value) if !value.is_empty() => Some(format!("s:{value}")), CellValue::Number(value) => Some(format!("n:{}", value.to_bits())), CellValue::Boolean(value) => Some(format!("b:{value}")), _ => None }
    }
    fn output_key(value: &Out) -> Option<String> {
        match value { Out::Text(value) if !value.is_empty() => Some(format!("s:{value}")), Out::Number(value) => Some(format!("n:{}", value.to_bits())), _ => None }
    }
    let (top, left, _bottom, right) = old;
    let mut old_rows: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    let mut new_rows: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for (index, key) in old_keys.iter().enumerate() {
        if let Some(key) = key { old_rows.entry(key.clone()).or_default().push(top + old_headers as i32 + index as i32); }
    }
    let mut previous = Vec::<usize>::new();
    for (index, item) in layout.row_items.iter().enumerate() {
        let key = if item.kind == ItemKind::Grand { Some("grand".to_owned()) } else if item.repeat <= previous.len() {
            let mut positions = previous[..item.repeat].to_vec();
            positions.extend_from_slice(&item.path);
            let labels: Option<Vec<_>> = positions.iter().enumerate().map(|(level, &position)| {
                let field = *layout.row_fields.get(level)?;
                Some((fields.get(field)?.clone(), layout.items.get(field)?.get(position)?.label()))
            }).collect();
            previous = positions;
            let kind = if item.kind == ItemKind::Subtotal { "default" } else { "item" };
            labels.and_then(|labels| serde_json::to_string(&(kind, labels)).ok())
        } else { None };
        if let Some(key) = key { new_rows.entry(key).or_default().push(top + layout.header_rows as i32 + index as i32); }
    }
    let mut rows: BTreeMap<i32, i32> = old_rows.into_iter().filter_map(|(key, old)| {
        let new = new_rows.get(&key)?;
        (old.len() == 1 && new.len() == 1).then_some((old[0], new[0]))
    }).collect();
    if old_headers > 0 && layout.header_rows > 0 {
        let old_header = top + old_headers as i32 - 1;
        let new_header = top + layout.header_rows as i32 - 1;
        let old_label = model_key(model.get_cell_value_by_index(sheet_index, old_header, left).map_err(invalid)?);
        let new_label = layout.body[layout.header_rows - 1].first().and_then(|cell| output_key(&cell.value));
        if old_label.is_some() && old_label == new_label { rows.insert(old_header, new_header); }
    }
    let mut columns = BTreeMap::from([(left, left)]);
    if old_headers > 0 && layout.header_rows > 0 {
        for old_col in (left + 1)..=right {
            let Some(key) = model_key(model.get_cell_value_by_index(sheet_index, top + old_headers as i32 - 1, old_col).map_err(invalid)?) else { continue };
            let matches: Vec<_> = layout.body[layout.header_rows - 1].iter().enumerate().filter_map(|(index, cell)| (output_key(&cell.value).as_ref() == Some(&key)).then_some(left + index as i32)).collect();
            if matches.len() == 1 { columns.insert(old_col, matches[0]); }
        }
    }
    let doc = sheet::document(pkg.part(part)?)?;
    let mut result = Vec::new();
    for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
        let Some(address) = cell.attribute("r") else { continue };
        let (row, column) = sheet::coordinate(address)?;
        if let (Some(&target_row), Some(&target_column), Some(style)) = (rows.get(&row), columns.get(&column), cell.attribute("s")) {
            let code = layout.body[(target_row - top) as usize][(target_column - left) as usize].number_format.clone();
            result.push(((target_row, target_column), style.parse().map_err(|e: std::num::ParseIntError| invalid(e.to_string()))?, code));
        }
    }
    Ok(result)
}

/// The cells a pivot table occupies including its page fields, from its location and page row count.
fn occupied(location: (i32, i32, i32, i32), page_rows: usize) -> (i32, i32, i32, i32) {
    let (top, left, bottom, right) = location;
    (top - page_rows as i32, left, bottom, right.max(left + 1))
}

/// Whether two rectangles (top, left, bottom, right) share a cell.
fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3
}

fn inside(rect: (i32, i32, i32, i32), row: i32, column: i32) -> bool {
    rect.0 <= row && row <= rect.2 && rect.1 <= column && column <= rect.3
}

/// Rebuilding a shared cache must not change a different protected pivot behind its protection boundary.
fn refuse_protected_shared_cache(pkg: &Package, parts: &[String], found: &Found) -> DltResult<()> {
    for other in find_all(pkg, parts)?.into_iter().filter(|other| other.cache == found.cache && !other.name.eq_ignore_ascii_case(&found.name)) {
        let doc = sheet::document(pkg.part(&other.sheet)?)?;
        if sheet::child(doc.root_element(), "sheetProtection").is_some() {
            return Err(DltError::unsupported("a protected pivot shares this cache"));
        }
    }
    Ok(())
}

/// Runs a permitted pivot edit on a private copy and restores sheet and cell protection before adopting it.
fn protected_edit<T>(pkg: &mut Package, part: &str, allowed: bool, edit: impl FnOnce(&mut Package) -> DltResult<T>) -> DltResult<T> {
    let before = pkg.part(part)?.to_vec();
    let doc = sheet::document(&before)?;
    let root = doc.root_element();
    let Some(protection) = sheet::child(root, "sheetProtection") else { return edit(pkg) };
    if !allowed || !super::protect::allows(root, "pivotTables") { return Err(DltError::unsupported("worksheet is protected")); }
    let fragment = std::str::from_utf8(&before[protection.range()]).map_err(|e| invalid(e.to_string()))?.to_owned();
    let mut staged = pkg.clone();
    staged.set_part(part, xml::apply_checked(&before, vec![xml::remove_element(&protection.range())])?)?;
    let result = edit(&mut staged)?;
    let after = staged.part(part)?.to_vec();
    let previous = sheet::document(&before)?;
    let current = sheet::document(&after)?;
    let old_data = sheet::child(previous.root_element(), "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let new_data = sheet::child(current.root_element(), "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut old_rows = BTreeMap::new();
    let mut old_cells = BTreeMap::new();
    for row in old_data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let number: i32 = row.attribute("r").ok_or_else(|| invalid("missing row number"))?.parse::<i32>().map_err(|e| invalid(e.to_string()))?;
        if old_rows.insert(number, row).is_some() { return Err(invalid("duplicate row")); }
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let (r, c) = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("missing cell address"))?)?;
            if r != number || old_cells.insert((r, c), cell).is_some() { return Err(invalid("invalid or duplicate cell")); }
        }
    }
    let mut restore = Vec::new();
    for row in new_data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let (r, c) = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("missing cell address"))?)?;
            if old_cells.get(&(r, c)).is_some_and(|old| before[old.range()] == after[cell.range()]) { continue; }
            let style = super::protect::effective_style(previous.root_element(), old_rows.get(&r).copied(), old_cells.get(&(r, c)).copied(), c)?;
            restore.push(((r, c), style));
        }
    }
    for (pos, previous_style) in restore { style::restore_pivot_protection(&mut staged, part, pos, previous_style)?; }
    let bytes = staged.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some() { return Err(invalid("pivot edit unexpectedly changed sheet protection")); }
    let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "protectedRanges" | "scenarios" | "autoFilter" | "sortState" | "dataConsolidate" | "customSheetViews" | "mergeCells" | "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
    let splice = xml::insert_child(&bytes, &root.range(), before, &fragment)?;
    staged.set_part(part, xml::apply_checked(&bytes, vec![splice])?)?;
    *pkg = staged;
    Ok(result)
}

/// Refuses a placement `area` on the worksheet `sheet_part` that would overwrite a value or the cells of another pivot table on that
/// sheet. `own` is the rectangle the table holds now, which a rebuild may write over (a create passes None); `table` is the name of
/// the table being placed, so it is not compared with itself.
#[allow(clippy::too_many_arguments)]
fn room(pkg: &Package, model: &Model, parts: &[String], found: &[Found], table: Option<&str>, sheet_part: &str, area: (i32, i32, i32, i32), own: Option<(i32, i32, i32, i32)>) -> DltResult<()> {
    let sheet_index = parts.iter().position(|p| p == sheet_part).ok_or_else(|| invalid("unknown worksheet"))?;
    let (top, left, bottom, right) = area;
    for row in top..=bottom {
        for column in left..=right {
            if own.is_some_and(|rect| inside(rect, row, column)) {
                continue;
            }
            let value = model.get_cell_value_by_index(sheet_index as u32, row, column).map_err(invalid)?;
            if !matches!(value, CellValue::None) || model.get_cell_formula(sheet_index as u32, row, column).map_err(invalid)?.is_some() {
                return Err(invalid(format!("the pivot table would overwrite {}", a1(row, column))));
            }
        }
    }
    // A table on another sheet does not share cells with this one; on the same sheet an overlap is refused, as Excel does.
    for other in found.iter().filter(|f| f.sheet == sheet_part && Some(f.name.as_str()) != table) {
        if let Ok(loc) = read_location(pkg, &other.table) {
            let (ot, ol, ob, or) = occupied(loc.0, loc.1);
            if overlaps((ot, ol, ob, or), area) {
                return Err(invalid(format!("the pivot table would overlap {}", other.name)));
            }
        }
    }
    Ok(())
}

/// Writes the cache definition and records of a source (the definition's relationship id is `rId1`).
fn write_cache(pkg: &mut Package, cache: &str, records: &str, source: &Source, axis: &[bool], sheet_name: &str, source_ref: &str, source_name: Option<&str>) -> DltResult<()> {
    let shared = pivot_cache::shared_items(source, axis);
    pkg.set_part(cache, pivot_cache::definition_xml(source, &shared, sheet_name, source_ref, source_name, "rId1")?.into_bytes())?;
    pkg.set_part(records, pivot_cache::records_xml(source, &shared).into_bytes())?;
    let rel = opc::Relationship { id: "rId1".into(), rel_type: REL_PIVOT_RECORDS.into(), target: records.rsplit('/').next().unwrap_or_default().into(), external: false };
    write_rels(pkg, cache, &[rel])
}

fn axis_flags(layout: &Layout, fields: usize) -> Vec<bool> {
    (0..fields)
        .map(|f| layout.row_fields.contains(&f) || layout.col_fields.contains(&f) || layout.page_fields.iter().any(|(p, _)| *p == f))
        .collect()
}

fn read_cache_meta(pkg: &Package, cache: &str) -> DltResult<CacheMeta> {
    pivot_cache::parse_definition(pkg.part(cache)?)
}

/// Resolves an Excel table-name cache source to its current sheet and data range.
fn cache_source(pkg: &Package, names: &[String], cache: &CacheMeta) -> DltResult<(usize, String)> {
    if let Some(name) = cache.source_name.as_deref() {
        let mut found = None;
        for (index, tables) in super::tables::tables_by_sheet(pkg)?.into_iter().enumerate() {
            for table in tables.into_iter().filter(|table| table.name.eq_ignore_ascii_case(name)) {
                if found.is_some() { return Err(invalid("pivot source table name is ambiguous")); }
                if !table.header_row { return Err(invalid("pivot source table has no header row")); }
                let (top, left, mut bottom, right) = rect(&table.range)?;
                if table.totals_row { bottom -= 1; }
                if bottom <= top { return Err(invalid("pivot source needs at least one data row")); }
                found = Some((index, format!("{}:{}", a1(top, left), a1(bottom, right))));
            }
        }
        return found.ok_or_else(|| invalid(format!("pivot source table {name} does not exist")));
    }
    let index = names.iter().position(|name| name.eq_ignore_ascii_case(&cache.source_sheet)).ok_or_else(|| invalid("pivot source sheet does not exist"))?;
    Ok((index, cache.source_ref.clone()))
}

/// Updates a table-name source when the table is renamed, keeping the cache connected.
pub(super) fn rename_table_source(pkg: &mut Package, old: &str, new: &str) -> DltResult<()> {
    let paths: Vec<_> = pkg.names().into_iter().filter(|path| path.starts_with("xl/pivotCache/pivotCacheDefinition") && path.ends_with(".xml")).collect();
    for path in paths {
        let bytes = pkg.part(&path)?.to_vec();
        let doc = sheet::document(&bytes)?;
        let edits = doc.descendants().filter(|node| node.has_tag_name((NS, "worksheetSource")) && node.attribute("name").is_some_and(|name| name.eq_ignore_ascii_case(old)))
            .map(|node| xml::set_attribute(&bytes, &node.range(), "name", new)).collect::<DltResult<Vec<_>>>()?;
        if !edits.is_empty() { pkg.set_part(&path, xml::apply_checked(&bytes, edits)?)?; }
    }
    Ok(())
}

/// A table converted to an ordinary range cannot remain the named source of a pivot cache.
pub(super) fn refuse_table_source_removal(pkg: &Package, name: &str) -> DltResult<()> {
    for path in pkg.names().into_iter().filter(|path| path.starts_with("xl/pivotCache/pivotCacheDefinition") && path.ends_with(".xml")) {
        let doc = sheet::document(pkg.part(&path)?)?;
        if doc.descendants().any(|node| node.has_tag_name((NS, "worksheetSource")) && node.attribute("name").is_some_and(|source| source.eq_ignore_ascii_case(name))) {
            return Err(DltError::unsupported("cannot convert a table used as a pivot source"));
        }
    }
    Ok(())
}

/// A whole data-row change can resize a source without changing its field identities.
pub(super) fn source_edits(pkg: &Package, parts: &[String], change: super::refshift::Change<'_>) -> DltResult<Vec<(String, Vec<u8>)>> {
    let mut edits = BTreeMap::new();
    let names = super::structural::names(pkg)?;
    for table in find_all(pkg, parts)? {
        let cache = read_cache_meta(pkg, &table.cache)?;
        let (index, old) = cache_source(pkg, &names, &cache)?;
        if names[index] != change.sheet { continue; }
        let new = super::structural::shift_range(&old, change)?;
        if new.as_ref() == Some(&old) { continue; }
        let (top, _, _, _) = rect(&old)?;
        let Some(new) = new.filter(|_| change.axis == super::refshift::Axis::Row && change.at >= top as u32) else {
            return Err(DltError::unsupported(format!("cannot shift pivot source {}!{old} for {}", change.sheet, table.name)));
        };
        let (t, l, b, r) = rect(&new)?;
        pivot_cache::check_size(t, l, b, r)?;
        let report = sheet::document(pkg.part(&table.sheet)?)?;
        if sheet::child(report.root_element(), "sheetProtection").is_some() {
            return Err(DltError::unsupported("cannot resize the source of a protected pivot"));
        }
        refuse_protected_shared_cache(pkg, parts, &table)?;
        if cache.source_name.is_some() { continue; } // The table edit owns its range.
        let bytes = pkg.part(&table.cache)?;
        let doc = sheet::document(bytes)?;
        let source = doc.descendants().find(|n| n.has_tag_name((NS, "worksheetSource"))).ok_or_else(|| invalid("missing pivot source"))?;
        let edit = xml::set_attribute(bytes, &source.range(), "ref", &new)?;
        edits.insert(table.cache, xml::apply_checked(bytes, vec![edit])?);
    }
    Ok(edits.into_iter().collect())
}

/// A pivot on another sheet can still depend on the cells being shifted.
pub(super) fn check_source_move(pkg: &Package, parts: &[String], sheet: &str, moves: impl Fn(&str) -> DltResult<bool>) -> DltResult<()> {
    for table in find_all(pkg, parts)? {
        let cache = read_cache_meta(pkg, &table.cache)?;
        let names = super::structural::names(pkg)?;
        let (source_index, source_ref) = cache_source(pkg, &names, &cache)?;
        if names[source_index].eq_ignore_ascii_case(sheet) && moves(&source_ref)? {
            return Err(DltError::unsupported(format!("cannot shift pivot source {sheet}!{source_ref} for {}", table.name)));
        }
    }
    Ok(())
}

fn sheet_name_of(model: &Model, index: usize) -> DltResult<String> {
    model
        .get_worksheets_properties()
        .get(index)
        .map(|p| p.name.clone())
        .ok_or_else(|| invalid("unknown worksheet"))
}

fn source_of(names: &[String], source: &WorkbookPivotSource) -> DltResult<(usize, String)> {
    let index = source.sheet as usize;
    if index >= names.len() {
        return Err(invalid("pivot source sheet does not exist"));
    }
    Ok((index, source.range.to_ascii_uppercase()))
}

/// Korean Excel uses the first free numbered caption in a new workbook.
fn default_name(found: &[Found]) -> String {
    (1..).map(|n| format!("피벗 테이블{n}")).find(|name| !found.iter().any(|f| f.name.eq_ignore_ascii_case(name))).unwrap_or_default()
}

/// Adds `pivotCache` to the workbook (creating `pivotCaches` when absent) and returns the next cache id.
fn add_cache_entry(pkg: &mut Package, cache_id: u32, rid: &str) -> DltResult<()> {
    let bytes = pkg.part(BOOK)?.to_vec();
    let entry = format!(r#"<pivotCache xmlns="{NS}" xmlns:r="{REL}" cacheId="{cache_id}" r:id="{rid}"/>"#);
    let doc = Document::parse(std::str::from_utf8(&bytes).map_err(|_| invalid("workbook is not UTF-8"))?)
        .map_err(|e| invalid(format!("workbook is not valid XML: {e}")))?;
    let root = doc.root_element();
    let edit = match root.children().find(|n| n.has_tag_name((NS, "pivotCaches"))) {
        Some(container) => xml::insert_child(&bytes, &container.range(), None, &entry)?,
        None => {
            let before = root
                .children()
                .find(|n| n.is_element() && AFTER_PIVOT_CACHES.contains(&n.tag_name().name()))
                .map(|n| n.range().start);
            xml::insert_child(&bytes, &root.range(), before, &format!(r#"<pivotCaches xmlns="{NS}" xmlns:r="{REL}">{entry}</pivotCaches>"#))?
        }
    };
    pkg.set_part(BOOK, xml::apply_checked(&bytes, vec![edit])?)
}

fn remove_cache_entry(pkg: &mut Package, cache_id: u32) -> DltResult<()> {
    let bytes = pkg.part(BOOK)?.to_vec();
    let doc = Document::parse(std::str::from_utf8(&bytes).map_err(|_| invalid("workbook is not UTF-8"))?)
        .map_err(|e| invalid(format!("workbook is not valid XML: {e}")))?;
    let entry = doc
        .root_element()
        .descendants()
        .find(|n| n.has_tag_name((NS, "pivotCache")) && n.attribute("cacheId") == Some(cache_id.to_string().as_str()));
    if let Some(entry) = entry {
        // CT_PivotCaches needs at least one pivotCache: when this is the last one, the container goes with it.
        let container = entry.parent().filter(|p| p.has_tag_name((NS, "pivotCaches")));
        let range = match container {
            Some(c) if c.children().filter(|n| n.has_tag_name((NS, "pivotCache"))).count() == 1 => c.range(),
            _ => entry.range(),
        };
        let edit = xml::remove_element(&range);
        pkg.set_part(BOOK, xml::apply_checked(&bytes, vec![edit])?)?;
    }
    Ok(())
}

/// The largest cache id in the workbook (0 when there is none).
fn max_cache_id(pkg: &Package) -> DltResult<u32> {
    let bytes = pkg.part(BOOK)?;
    let doc = Document::parse(std::str::from_utf8(bytes).map_err(|_| invalid("workbook is not UTF-8"))?)
        .map_err(|e| invalid(format!("workbook is not valid XML: {e}")))?;
    Ok(doc
        .root_element()
        .descendants()
        .filter(|n| n.has_tag_name((NS, "pivotCache")))
        .filter_map(|n| n.attribute("cacheId")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0))
}

fn add_workbook_relationship(pkg: &mut Package, rel_type: &str, target: &str) -> DltResult<String> {
    let mut rels = rels_of(pkg, BOOK)?;
    let id = next_rel_id(&rels);
    rels.push(opc::Relationship { id: id.clone(), rel_type: rel_type.into(), target: target.into(), external: false });
    pkg.set_part(BOOK_RELS, opc::rels_to_xml(&rels))?;
    Ok(id)
}

fn set_content_type(pkg: &mut Package, part: &str, content_type: &str) -> DltResult<()> {
    let mut types = opc::ContentTypes::parse(pkg.part(CONTENT_TYPES)?)?;
    types.set_override(part, content_type);
    pkg.set_part(CONTENT_TYPES, types.to_xml())
}

fn remove_content_type(pkg: &mut Package, part: &str) -> DltResult<()> {
    let mut types = opc::ContentTypes::parse(pkg.part(CONTENT_TYPES)?)?;
    types.remove_override(part);
    pkg.set_part(CONTENT_TYPES, types.to_xml())
}

/// Adds the sheet's relationship to a new pivot table part.
fn link_sheet(pkg: &mut Package, sheet_part: &str, table: &str) -> DltResult<()> {
    let mut rels = rels_of(pkg, sheet_part)?;
    let id = next_rel_id(&rels);
    let target = table.strip_prefix("xl/").map(|t| format!("../{t}")).unwrap_or_else(|| table.to_owned());
    rels.push(opc::Relationship { id, rel_type: REL_PIVOT_TABLE.into(), target, external: false });
    write_rels(pkg, sheet_part, &rels)
}

fn unlink_sheet(pkg: &mut Package, sheet_part: &str, table: &str) -> DltResult<()> {
    let rels: Vec<opc::Relationship> = rels_of(pkg, sheet_part)?
        .into_iter()
        .filter(|r| !(r.rel_type == REL_PIVOT_TABLE && opc::resolve_target(sheet_part, &r.target).is_ok_and(|t| t == table)))
        .collect();
    write_rels(pkg, sheet_part, &rels)
}

/// Creates a pivot table. The body's top-left cell is `cell`; its page fields sit above it.
#[allow(clippy::too_many_arguments)]
fn create(pkg: &mut Package, model: &Model, names: &[String], parts: &[String], dest_part: &str, source: &WorkbookPivotSource, cell: &str, name: Option<&str>, spec: &WorkbookPivotSpec) -> DltResult<Vec<String>> {
    let (source_index, source_ref) = source_of(names, source)?;
    let source_data = pivot_cache::read_source(model, source_index as u32, {
        let (t, l, b, r) = rect(&source_ref)?;
        ((t, l), (b, r))
    })?;
    let layout = super::pivot_layout::compute(&source_data, spec)?;
    let found = find_all(pkg, parts)?;
    let table_name = match name {
        Some(n) if !n.trim().is_empty() => {
            if found.iter().any(|f| f.name.eq_ignore_ascii_case(n)) {
                return Err(invalid(format!("pivot table name {n} is already used")));
            }
            n.to_owned()
        }
        _ => default_name(&found),
    };
    let (top_row, left) = {
        let ((r, c), _) = sheet::bounds(&format!("{0}:{0}", cell.to_ascii_uppercase()))?;
        (r, c)
    };
    if top_row - (layout.page_rows() as i32) < 1 {
        return Err(invalid("the page fields of the pivot table would be above row 1"));
    }
    let body = body_rect(&layout, top_row, left);
    let target_occupied = occupied(body, layout.page_rows());
    let dest_index = parts.iter().position(|p| p == dest_part).ok_or_else(|| invalid("unknown worksheet"))?;
    if source_index == dest_index && overlaps(rect(&source_ref)?, target_occupied) {
        return Err(invalid("the pivot table would overlap its source range"));
    }
    room(pkg, model, parts, &found, None, dest_part, target_occupied, None)?;

    let axis = axis_flags(&layout, source_data.fields.len());
    let cache_part = next_part(pkg, "xl/pivotCache/pivotCacheDefinition", ".xml");
    let records_part = cache_part.replace("pivotCacheDefinition", "pivotCacheRecords");
    let table_part = next_part(pkg, "xl/pivotTables/pivotTable", ".xml");
    let source_sheet_name = sheet_name_of(model, source_index)?;
    write_cache(pkg, &cache_part, &records_part, &source_data, &axis, &source_sheet_name, &source_ref, None)?;
    let cache_id = max_cache_id(pkg)? + 1;
    let cache_rid = add_workbook_relationship(pkg, REL_PIVOT_CACHE, cache_part.trim_start_matches("xl/"))?;
    add_cache_entry(pkg, cache_id, &cache_rid)?;
    set_content_type(pkg, &cache_part, CT_PIVOT_CACHE)?;
    set_content_type(pkg, &records_part, CT_PIVOT_RECORDS)?;

    let location = a1(body.0, body.1) + ":" + &a1(body.2, body.3);
    let shared = pivot_cache::shared_items(&source_data, &axis);
    let format_ids = value_format_ids(pkg, spec)?;
    let table_xml = pivot_xml::table_xml(&layout, &shared, &source_data.fields, spec, &table_name, cache_id, &location, &format_ids, true)?;
    pkg.set_part(&table_part, table_xml.into_bytes())?;
    let table_rels = vec![opc::Relationship { id: "rId1".into(), rel_type: REL_PIVOT_CACHE.into(), target: format!("../{}", cache_part.trim_start_matches("xl/")), external: false }];
    write_rels(pkg, &table_part, &table_rels)?;
    set_content_type(pkg, &table_part, CT_PIVOT_TABLE)?;
    link_sheet(pkg, dest_part, &table_part)?;

    let field_names = source_data.fields.clone();
    write_block(pkg, dest_part, &layout, &field_names, body.0, body.1, look_of(spec).as_ref())?;
    Ok(vec![dest_part.to_owned()])
}

/// The location and page row count of a pivot table part.
fn read_location(pkg: &Package, table: &str) -> DltResult<((i32, i32, i32, i32), usize)> {
    let parsed = pivot_xml::parse_table(pkg.part(table)?, &[], pkg.part("xl/styles.xml").unwrap_or(&[]))?;
    let loc = rect(&parsed.location_ref)?;
    Ok((loc, parsed.page_rows))
}

/// Recomputes a pivot table in place: its cache, its definition and the cells it shows. `new_spec` and `new_source` replace the
/// stored ones when given. The table keeps its name, cache id and top-left cell.
fn rebuild(pkg: &mut Package, model: &Model, names: &[String], parts: &[String], found: &Found, new_spec: Option<&WorkbookPivotSpec>, new_source: Option<&WorkbookPivotSource>) -> DltResult<String> {
    let cache_meta = read_cache_meta(pkg, &found.cache)?;
    let table_bytes = pkg.part(&found.table)?.to_vec();
    let parsed = pivot_xml::parse_table(&table_bytes, &cache_meta.fields, pkg.part("xl/styles.xml").unwrap_or(&[]))?;
    let spec = new_spec.cloned().unwrap_or_else(|| parsed.spec.clone());
    let (source_sheet_name, source_ref) = match new_source {
        Some(source) => {
            let (index, range) = source_of(names, source)?;
            (sheet_name_of(model, index)?, range)
        }
        None => { let (index, range) = cache_source(pkg, names, &cache_meta)?; (sheet_name_of(model, index)?, range) },
    };
    let source_index = names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(&source_sheet_name))
        .ok_or_else(|| invalid("pivot source sheet does not exist"))?;
    let source = {
        let (t, l, b, r) = rect(&source_ref)?;
        pivot_cache::read_source(model, source_index as u32, ((t, l), (b, r)))?
    };
    // The items keep the display order of the table being refreshed (bug 103); a new item follows them.
    let previous: Vec<Vec<String>> = source
        .fields
        .iter()
        .map(|name| parsed.items.iter().find(|(field, _, _)| field == name).map(|(_, labels, _)| labels.clone()).unwrap_or_default())
        .collect();
    let layout = super::pivot_layout::compute_keeping_order(&source, &spec, &previous)?;

    // The old cells go first (the page fields and the body), then the new block at the same top-left cell.
    let old_location = rect(&parsed.location_ref)?;
    let old_occupied = occupied(old_location, parsed.page_rows);
    let top = old_location.0;
    let left = old_location.1;
    let body = body_rect(&layout, top, left);
    if top - (layout.page_rows() as i32) < 1 {
        return Err(invalid("the page fields of the pivot table would be above row 1"));
    }
    // A refresh that grows the table must not overwrite a value or another table: the check runs before anything is cleared.
    let all = find_all(pkg, parts)?;
    room(pkg, model, parts, &all, Some(found.name.as_str()), &found.sheet, occupied(body, layout.page_rows()), Some(old_occupied))?;
    let preserve = parsed.preserve_formatting;
    let formats = if preserve {
        let sheet_index = parts.iter().position(|part| part == &found.sheet).ok_or_else(|| invalid("unknown worksheet"))?;
        preserved_item_formats(pkg, &found.sheet, model, sheet_index as u32, old_location, parsed.header_rows, &parsed.row_keys, &layout, &source.fields)?
    } else { Vec::new() };
    clear(pkg, &found.sheet, old_occupied)?;

    let axis = axis_flags(&layout, source.fields.len());
    let records = found.records.clone().unwrap_or_else(|| found.cache.replace("pivotCacheDefinition", "pivotCacheRecords"));
    write_cache(pkg, &found.cache, &records, &source, &axis, &source_sheet_name, &source_ref, if new_source.is_none() { cache_meta.source_name.as_deref() } else { None })?;
    let shared = pivot_cache::shared_items(&source, &axis);
    let location = a1(body.0, body.1) + ":" + &a1(body.2, body.3);
    let cache_id = parsed.cache_id;
    let format_ids = value_format_ids(pkg, &spec)?;
    let table_xml = pivot_xml::table_xml(&layout, &shared, &source.fields, &spec, &parsed.name, cache_id, &location, &format_ids, parsed.preserve_formatting)?;
    pkg.set_part(&found.table, table_xml.into_bytes())?;
    write_block(pkg, &found.sheet, &layout, &source.fields, body.0, body.1, look_of(&spec).as_ref())?;
    for (position, format, code) in formats {
        style::set_index(pkg, &found.sheet, (position, position), format)?;
        if let Some(code) = code { style::format(pkg, &found.sheet, (position, position), Some(&code), None)?; }
    }
    Ok(found.sheet.clone())
}

/// Deletes a pivot table, its cells and, when no other table uses it, its cache.
fn delete(pkg: &mut Package, parts: &[String], found: &Found) -> DltResult<Vec<String>> {
    let table_bytes = pkg.part(&found.table)?.to_vec();
    let cache_meta = read_cache_meta(pkg, &found.cache)?;
    let parsed = pivot_xml::parse_table(&table_bytes, &cache_meta.fields, pkg.part("xl/styles.xml").unwrap_or(&[]))?;
    let location = rect(&parsed.location_ref)?;
    clear(pkg, &found.sheet, occupied(location, parsed.page_rows))?;
    unlink_sheet(pkg, &found.sheet, &found.table)?;
    pkg.remove_part(&found.table)?;
    write_rels(pkg, &found.table, &[])?;
    remove_content_type(pkg, &found.table)?;
    let others_use_cache = find_all(pkg, parts)?.iter().any(|other| other.name != found.name && other.cache == found.cache);
    if !others_use_cache {
        let cache_id = parsed.cache_id;
        remove_cache_entry(pkg, cache_id)?;
        if let Some(records) = &found.records {
            remove_content_type(pkg, records)?;
            pkg.remove_part(records)?;
        }
        write_rels(pkg, &found.cache, &[])?;
        remove_content_type(pkg, &found.cache)?;
        pkg.remove_part(&found.cache)?;
        // Drop the workbook relationship that points at the removed cache.
        let target = found.cache.trim_start_matches("xl/").to_owned();
        let rels: Vec<opc::Relationship> = rels_of(pkg, BOOK)?.into_iter().filter(|r| !(r.rel_type == REL_PIVOT_CACHE && r.target == target)).collect();
        pkg.set_part(BOOK_RELS, opc::rels_to_xml(&rels))?;
    }
    Ok(vec![found.sheet.clone()])
}

/// Applies a pivot edit to the package. `object` is the zero-based sheet index named by the operation; the sheets whose cells changed
/// are returned so the caller can recalculate them.
pub(super) fn apply(pkg: &mut Package, model: &Model, names: &[String], parts: &[String], object: usize, edit: &OfficeEdit) -> DltResult<Vec<String>> {
    let object_part = parts.get(object).cloned().ok_or_else(|| invalid("unknown worksheet"))?;
    match edit {
        OfficeEdit::PivotCreate { source, cell, name, spec, new_sheet } => {
            let mut source = source.clone();
            if *new_sheet && source.sheet as usize >= object {
                source.sheet = source.sheet.checked_add(1).ok_or_else(|| invalid("invalid source sheet"))?;
            }
            protected_edit(pkg, &object_part, true, |pkg| create(pkg, model, names, parts, &object_part, &source, cell, name.as_deref(), spec))
        }
        OfficeEdit::PivotSetSpec { name, spec } => {
            let found = find(pkg, parts, name)?;
            refuse_protected_shared_cache(pkg, parts, &found)?;
            let sheet_part = protected_edit(pkg, &found.sheet, true, |pkg| rebuild(pkg, model, names, parts, &found, Some(spec), None))?;
            Ok(vec![sheet_part])
        }
        OfficeEdit::PivotSetSource { name, source } => {
            let found = find(pkg, parts, name)?;
            refuse_protected_shared_cache(pkg, parts, &found)?;
            let sheet_part = protected_edit(pkg, &found.sheet, true, |pkg| rebuild(pkg, model, names, parts, &found, None, Some(source)))?;
            Ok(vec![sheet_part])
        }
        OfficeEdit::PivotRefresh { name } => {
            let targets: Vec<Found> = match name {
                Some(n) => vec![find(pkg, parts, n)?],
                None => find_all(pkg, parts)?,
            };
            for found in &targets { refuse_protected_shared_cache(pkg, parts, found)?; }
            let mut changed = Vec::new();
            for found in &targets {
                changed.push(protected_edit(pkg, &found.sheet, false, |pkg| rebuild(pkg, model, names, parts, found, None, None))?);
            }
            Ok(changed)
        }
        OfficeEdit::PivotDelete { name } => {
            let found = find(pkg, parts, name)?;
            protected_edit(pkg, &found.sheet, false, |pkg| delete(pkg, parts, &found))
        }
        _ => Err(DltError::unsupported("not a pivot table edit")),
    }
}

/// The name of a worksheet that a new-sheet pivot table is put on: `Sheet{n}` for the first n after the sheet count that no sheet has
/// (the same name the add-sheet command gives).
pub(super) fn new_sheet_name(taken: &[String]) -> String {
    (taken.len() + 1..).map(|n| format!("Sheet{n}")).find(|name| !taken.iter().any(|t| t.eq_ignore_ascii_case(name))).unwrap_or_default()
}

/// The values of each pivot table's source before a batch, by table name. A table missing here has no value to compare.
pub(super) type Before = BTreeMap<String, Source>;

/// What the refresh after a batch did: the worksheet parts it rewrote, and one message per table it could not refresh. A table that
/// cannot refresh keeps the cells it shows; the edit that changed its source is still applied.
#[derive(Debug, Default)]
pub(super) struct Synced {
    pub(super) sheets: BTreeSet<String>,
    pub(super) failed: Vec<(String, String)>,
}

/// The current source values of a table, read from `model`.
fn source_now(pkg: &Package, model: &Model, names: &[String], found: &Found) -> DltResult<Source> {
    let cache = read_cache_meta(pkg, &found.cache)?;
    let (index, source_ref) = cache_source(pkg, names, &cache)?;
    let (t, l, b, r) = rect(&source_ref)?;
    pivot_cache::read_source(model, index as u32, ((t, l), (b, r)))
}

/// The source values of every pivot table before a batch, when the workbook has pivot tables; None otherwise. The values are
/// read from the workbook as it is now, so a formula source has its calculated value.
pub(super) fn snapshot(pkg: &Package, parts: &[String]) -> DltResult<Option<Before>> {
    let found = find_all(pkg, parts)?;
    if found.is_empty() {
        return Ok(None);
    }
    // An unwritable source has no snapshot. sync still reports the failed refresh and preserves its cache.
    let names = super::structural::names(pkg)?;
    if found.iter().all(|table| {
        read_cache_meta(pkg, &table.cache).and_then(|cache| cache_source(pkg, &names, &cache))
            .and_then(|(_, reference)| rect(&reference)).is_ok_and(|(t, l, b, r)| pivot_cache::check_size(t, l, b, r).is_err())
    }) {
        return Ok(Some(Before::new()));
    }
    // A workbook that cannot be read here is left to the edit itself, which reads it again; no snapshot means every table refreshes.
    let Ok(model) = super::read_model(&pkg.encode()?) else { return Ok(None) };
    let names: Vec<String> = model.get_worksheets_properties().iter().map(|p| p.name.clone()).collect();
    let mut before = Before::new();
    for table in &found {
        if let Ok(source) = source_now(pkg, &model, &names, table) {
            before.insert(table.name.clone(), source);
        }
    }
    Ok(Some(before))
}

/// Refreshes every pivot table whose source values differ from `before` (every table when there is no snapshot), reading the source
/// from `model`, the workbook after the batch. A table that refreshes rewrites its cells, so the tables it feeds are compared again
/// with a fresh model. Each table refreshes once.
pub(super) fn sync(pkg: &mut Package, parts: &[String], before: Option<&Before>, model: &Model<'static>) -> DltResult<Synced> {
    let mut out = Synced::default();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut fresh: Option<Model<'static>> = None;
    loop {
        let current: &Model<'static> = fresh.as_ref().unwrap_or(model);
        let names: Vec<String> = current.get_worksheets_properties().iter().map(|p| p.name.clone()).collect();
        let mut next = None;
        for found in find_all(pkg, parts)? {
            if done.contains(&found.name) {
                continue;
            }
            let changed = match (before, source_now(pkg, current, &names, &found)) {
                (None, _) => true,
                (Some(old), Ok(now)) => old.get(&found.name) != Some(&now),
                (Some(_), Err(_)) => true,
            };
            if changed {
                next = Some(found);
                break;
            }
        }
        let Some(found) = next else { break };
        done.insert(found.name.clone());
        // Rebuild clears the old area before writing. A failed automatic refresh must leave the old table intact.
        let mut updated = pkg.clone();
        let result = refuse_protected_shared_cache(&updated, parts, &found)
            .and_then(|_| protected_edit(&mut updated, &found.sheet, false, |pkg| rebuild(pkg, current, &names, parts, &found, None, None)));
        match result {
            Ok(sheet_part) => {
                *pkg = updated;
                out.sheets.insert(sheet_part);
                fresh = Some(super::read_model(&pkg.encode()?)?);
            }
            Err(error) => out.failed.push((found.name.clone(), error.message)),
        }
    }
    Ok(out)
}

pub(super) fn is_data_call(text: &str) -> bool {
    text.get(.."GETPIVOTDATA(".len()).is_some_and(|s| s.eq_ignore_ascii_case("GETPIVOTDATA("))
}

/// Resolve a static GETPIVOTDATA against the displayed axes so ordinary dependents use the same value.
pub(super) fn data_reference(pkg: &Package, names: &[String], current: usize, text: &str) -> Option<String> {
    let (_, args) = super::refshift::simple_args(text)?;
    let [field, address, pairs @ ..] = args.as_slice() else { return None };
    let field = super::refshift::literal(field)?;
    if pairs.len() % 2 != 0 || pairs.len() > 252 { return None; }
    let filters = pairs.chunks_exact(2).map(|pair| {
        let value = super::refshift::literal(pair[1]).or_else(|| pair[1].parse::<f64>().ok().map(|n| n.to_string()))?;
        Some((super::refshift::literal(pair[0])?, value))
    }).collect::<Option<Vec<_>>>()?;
    if filters.iter().map(|(name, _)| name.to_lowercase()).collect::<BTreeSet<_>>().len() != filters.len() {
        return Some("#REF!".into());
    }
    let (index, addr) = match super::refshift::qualifier(address, 0) {
        Some((end, sheets)) if sheets.len() == 1 => (names.iter().position(|n| n.eq_ignore_ascii_case(&sheets[0]))?, &address[end..]),
        None => (current, *address),
        _ => return None,
    };
    let anchor = rect(&addr.replace('$', "")).ok()?;
    let parts = sheet::parts(pkg).ok()?;
    for table in find_all(pkg, std::slice::from_ref(parts.get(index)?)).ok()? {
        let bytes = pkg.part(&table.table).ok()?;
        let doc = sheet::document(bytes).ok()?;
        let root = doc.root_element();
        let area = rect(sheet::child(root, "location")?.attribute("ref")?).ok()?;
        if !overlaps(area, anchor) { continue; }
        if root.attribute("dataOnRows").is_some_and(|v| matches!(v, "1" | "true")) { return None; }
        let cache = read_cache_meta(pkg, &table.cache).ok()?;
        let parsed = pivot_xml::parse_table(bytes, &cache.fields, pkg.part("xl/styles.xml").unwrap_or_default()).ok()?;
        let Some((r, c)) = pivot_xml::data_offset(root, &parsed, &field, &filters) else { break };
        if r > (area.2 - area.0) as usize || c > (area.3 - area.1) as usize { break; }
        return Some(format!("{}!{}", super::tabs::quoted(&names[index]), a1(area.0 + r as i32, area.1 + c as i32)));
    }
    Some("#REF!".into())
}

/// The pivot tables whose body sits on a sheet, as the contract describes them.
pub(super) fn tables_on_sheet(pkg: &Package, sheet_part: &str) -> DltResult<Vec<WorkbookPivotTable>> {
    let mut out = Vec::new();
    for rel in rels_of(pkg, sheet_part)?.into_iter().filter(|r| !r.external && r.rel_type == REL_PIVOT_TABLE) {
        let table = opc::resolve_target(sheet_part, &rel.target)?;
        let mut cache_part = String::new();
        for trel in rels_of(pkg, &table)?.into_iter().filter(|r| !r.external && r.rel_type == REL_PIVOT_CACHE) {
            cache_part = opc::resolve_target(&table, &trel.target)?;
        }
        let cache = read_cache_meta(pkg, &cache_part)?;
        let parsed = pivot_xml::parse_table(pkg.part(&table)?, &cache.fields, pkg.part("xl/styles.xml").unwrap_or(&[]))?;
        let items = parsed
            .items
            .iter()
            .filter(|(field, _, _)| {
                parsed.spec.rows.contains(field)
                    || parsed.spec.columns.contains(field)
                    || parsed.spec.pages.iter().any(|p| p.field == *field)
            })
            .map(|(field, labels, hidden)| WorkbookPivotItems { field: field.clone(), items: labels.clone(), hidden: hidden.clone() })
            .collect();
        let loc = rect(&parsed.location_ref)?;
        let range = a1(loc.0, loc.1) + ":" + &a1(loc.2, loc.3);
        let names = super::structural::names(pkg)?;
        let resolved = cache_source(pkg, &names, &cache).ok();
        out.push(WorkbookPivotTable {
            name: parsed.name.clone(),
            source_sheet: resolved.as_ref().map(|(index, _)| names[*index].clone()).unwrap_or_else(|| cache.source_sheet.clone()),
            source_range: resolved.map(|(_, range)| range).unwrap_or_else(|| cache.source_name.clone().unwrap_or_else(|| cache.source_ref.clone())),
            range,
            fields: parsed.fields.clone(),
            spec: parsed.spec.clone(),
            items,
        });
    }
    Ok(out)
}
