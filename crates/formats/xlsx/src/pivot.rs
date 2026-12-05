//! Pivot tables (X5-F): create (삽입 > 피벗 테이블), refresh (새로 고침), change the layout or the source, and delete. A pivot table
//! is the table part, its cache definition and records, the cells it shows, and the relationships and content types that tie them
//! together. The values come from the calculation model of the source range; the shown cells are written as ordinary cell values so
//! the grid and a file opened in Excel show the same numbers before any refresh.
use super::pivot_cache::{self, CacheMeta, REL};
use super::pivot_layout::{Layout, Out, Source};
use super::pivot_xml;
use super::{sheet, style};
use designllm_contracts::{
    DltError, DltResult, OfficeEdit, WorkbookPivotItems, WorkbookPivotSource, WorkbookPivotSpec, WorkbookPivotTable,
};
use designllm_package::{opc, xml, Package};
use ironcalc::base::{cell::CellValue, Model};
use roxmltree::Document;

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

fn next_rel_id(rels: &[opc::Relationship]) -> String {
    (1..).map(|n| format!("rId{n}")).find(|id| !rels.iter().any(|r| r.id == *id)).unwrap_or_default()
}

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
        Out::Number(n) => format!("{n}"),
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

/// Writes the page fields above the body and the body itself, then applies the number formats and the compact indents.
fn write_block(pkg: &mut Package, part: &str, layout: &Layout, field_names: &[String], top: i32, left: i32) -> DltResult<()> {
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
    Ok(())
}

/// The body rectangle of a layout placed at (top, left).
fn body_rect(layout: &Layout, top: i32, left: i32) -> (i32, i32, i32, i32) {
    let rows = layout.body.len() as i32;
    let width = layout.body.first().map_or(0, Vec::len) as i32;
    (top, left, top + rows - 1, left + width - 1)
}

/// The cells a pivot table occupies including its page fields, from its location and page row count.
fn occupied(location: (i32, i32, i32, i32), page_rows: usize) -> (i32, i32, i32, i32) {
    let (top, left, bottom, right) = location;
    (top - page_rows as i32, left, bottom, right.max(left + 1))
}

/// Writes the cache definition and records of a source (the definition's relationship id is `rId1`).
fn write_cache(pkg: &mut Package, cache: &str, records: &str, source: &Source, axis: &[bool], sheet_name: &str, source_ref: &str) -> DltResult<()> {
    let shared = pivot_cache::shared_items(source, axis);
    pkg.set_part(cache, pivot_cache::definition_xml(source, &shared, sheet_name, source_ref, "rId1")?.into_bytes())?;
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

/// The name of a new pivot table: `PivotTable{n}` with the smallest free `n`.
fn default_name(found: &[Found]) -> String {
    (1..).map(|n| format!("PivotTable{n}")).find(|name| !found.iter().any(|f| f.name.eq_ignore_ascii_case(name))).unwrap_or_default()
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
    let (occupy_top, occupy_left, occupy_bottom, occupy_right) = target_occupied;
    let dest_index = parts.iter().position(|p| p == dest_part).ok_or_else(|| invalid("unknown worksheet"))?;
    for row in occupy_top..=occupy_bottom {
        for column in occupy_left..=occupy_right {
            let value = model.get_cell_value_by_index(dest_index as u32, row, column).map_err(invalid)?;
            if !matches!(value, CellValue::None) && !matches!(&value, CellValue::String(text) if text.is_empty()) {
                return Err(invalid(format!("the pivot table would overwrite {}", a1(row, column))));
            }
        }
    }
    for other in &found {
        // Overlap with another pivot table is refused, as Excel does.
        let other_bounds = read_location(pkg, &other.table).ok();
        if let Some(loc) = other_bounds {
            let (ot, ol, ob, or) = occupied(loc.0, loc.1);
            if ot <= occupy_bottom && ob >= occupy_top && ol <= occupy_right && or >= occupy_left {
                return Err(invalid(format!("the pivot table would overlap {}", other.name)));
            }
        }
    }

    let axis = axis_flags(&layout, source_data.fields.len());
    let cache_part = next_part(pkg, "xl/pivotCache/pivotCacheDefinition", ".xml");
    let records_part = cache_part.replace("pivotCacheDefinition", "pivotCacheRecords");
    let table_part = next_part(pkg, "xl/pivotTables/pivotTable", ".xml");
    let source_sheet_name = sheet_name_of(model, source_index)?;
    write_cache(pkg, &cache_part, &records_part, &source_data, &axis, &source_sheet_name, &source_ref)?;
    let cache_id = max_cache_id(pkg)? + 1;
    let cache_rid = add_workbook_relationship(pkg, REL_PIVOT_CACHE, cache_part.trim_start_matches("xl/"))?;
    add_cache_entry(pkg, cache_id, &cache_rid)?;
    set_content_type(pkg, &cache_part, CT_PIVOT_CACHE)?;
    set_content_type(pkg, &records_part, CT_PIVOT_RECORDS)?;

    let location = a1(body.0, body.1) + ":" + &a1(body.2, body.3);
    let shared = pivot_cache::shared_items(&source_data, &axis);
    let table_xml = pivot_xml::table_xml(&layout, &shared, &source_data.fields, spec, &table_name, cache_id, &location)?;
    pkg.set_part(&table_part, table_xml.into_bytes())?;
    let table_rels = vec![opc::Relationship { id: "rId1".into(), rel_type: REL_PIVOT_CACHE.into(), target: format!("../{}", cache_part.trim_start_matches("xl/")), external: false }];
    write_rels(pkg, &table_part, &table_rels)?;
    set_content_type(pkg, &table_part, CT_PIVOT_TABLE)?;
    link_sheet(pkg, dest_part, &table_part)?;

    let field_names = source_data.fields.clone();
    write_block(pkg, dest_part, &layout, &field_names, body.0, body.1)?;
    Ok(vec![dest_part.to_owned()])
}

/// The location and page row count of a pivot table part.
fn read_location(pkg: &Package, table: &str) -> DltResult<((i32, i32, i32, i32), usize)> {
    let parsed = pivot_xml::parse_table(pkg.part(table)?, &[])?;
    let loc = rect(&parsed.location_ref)?;
    Ok((loc, parsed.page_rows))
}

/// Recomputes a pivot table in place: its cache, its definition and the cells it shows. `new_spec` and `new_source` replace the
/// stored ones when given. The table keeps its name, cache id and top-left cell.
fn rebuild(pkg: &mut Package, model: &Model, names: &[String], found: &Found, new_spec: Option<&WorkbookPivotSpec>, new_source: Option<&WorkbookPivotSource>) -> DltResult<String> {
    let cache_meta = read_cache_meta(pkg, &found.cache)?;
    let table_bytes = pkg.part(&found.table)?.to_vec();
    let parsed = pivot_xml::parse_table(&table_bytes, &cache_meta.fields)?;
    let spec = new_spec.cloned().unwrap_or_else(|| parsed.spec.clone());
    let (source_sheet_name, source_ref) = match new_source {
        Some(source) => {
            let (index, range) = source_of(names, source)?;
            (sheet_name_of(model, index)?, range)
        }
        None => (cache_meta.source_sheet.clone(), cache_meta.source_ref.clone()),
    };
    let source_index = names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(&source_sheet_name))
        .ok_or_else(|| invalid("pivot source sheet does not exist"))?;
    let source = {
        let (t, l, b, r) = rect(&source_ref)?;
        pivot_cache::read_source(model, source_index as u32, ((t, l), (b, r)))?
    };
    let layout = super::pivot_layout::compute(&source, &spec)?;

    // The old cells go first (the page fields and the body), then the new block at the same top-left cell.
    let old_location = rect(&parsed.location_ref)?;
    let old_occupied = occupied(old_location, parsed.page_rows);
    let top = old_location.0;
    let left = old_location.1;
    let body = body_rect(&layout, top, left);
    if top - (layout.page_rows() as i32) < 1 {
        return Err(invalid("the page fields of the pivot table would be above row 1"));
    }
    clear(pkg, &found.sheet, old_occupied)?;

    let axis = axis_flags(&layout, source.fields.len());
    let records = found.records.clone().unwrap_or_else(|| found.cache.replace("pivotCacheDefinition", "pivotCacheRecords"));
    write_cache(pkg, &found.cache, &records, &source, &axis, &source_sheet_name, &source_ref)?;
    let shared = pivot_cache::shared_items(&source, &axis);
    let location = a1(body.0, body.1) + ":" + &a1(body.2, body.3);
    let cache_id = parsed.cache_id;
    let table_xml = pivot_xml::table_xml(&layout, &shared, &source.fields, &spec, &parsed.name, cache_id, &location)?;
    pkg.set_part(&found.table, table_xml.into_bytes())?;
    write_block(pkg, &found.sheet, &layout, &source.fields, body.0, body.1)?;
    Ok(found.sheet.clone())
}

/// Deletes a pivot table, its cells and, when no other table uses it, its cache.
fn delete(pkg: &mut Package, parts: &[String], found: &Found) -> DltResult<Vec<String>> {
    let table_bytes = pkg.part(&found.table)?.to_vec();
    let cache_meta = read_cache_meta(pkg, &found.cache)?;
    let parsed = pivot_xml::parse_table(&table_bytes, &cache_meta.fields)?;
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
        OfficeEdit::PivotCreate { source, cell, name, spec } => create(pkg, model, names, parts, &object_part, source, cell, name.as_deref(), spec),
        OfficeEdit::PivotSetSpec { name, spec } => {
            let found = find(pkg, parts, name)?;
            let sheet_part = rebuild(pkg, model, names, &found, Some(spec), None)?;
            Ok(vec![sheet_part])
        }
        OfficeEdit::PivotSetSource { name, source } => {
            let found = find(pkg, parts, name)?;
            let sheet_part = rebuild(pkg, model, names, &found, None, Some(source))?;
            Ok(vec![sheet_part])
        }
        OfficeEdit::PivotRefresh { name } => {
            let targets: Vec<Found> = match name {
                Some(n) => vec![find(pkg, parts, n)?],
                None => find_all(pkg, parts)?,
            };
            let mut changed = Vec::new();
            for found in &targets {
                changed.push(rebuild(pkg, model, names, found, None, None)?);
            }
            Ok(changed)
        }
        OfficeEdit::PivotDelete { name } => {
            let found = find(pkg, parts, name)?;
            delete(pkg, parts, &found)
        }
        _ => Err(DltError::unsupported("not a pivot table edit")),
    }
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
        let parsed = pivot_xml::parse_table(pkg.part(&table)?, &cache.fields)?;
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
        out.push(WorkbookPivotTable {
            name: parsed.name.clone(),
            source_sheet: cache.source_sheet.clone(),
            source_range: cache.source_ref.clone(),
            range,
            fields: parsed.fields.clone(),
            spec: parsed.spec.clone(),
            items,
        });
    }
    Ok(out)
}
