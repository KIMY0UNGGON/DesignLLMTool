use super::*;
use designllm_package::xml::{self, Splice};
use refshift::{Axis, Change};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const BOOK: &str = "xl/workbook.xml";

pub(super) fn names(pkg: &Package) -> DltResult<Vec<String>> {
    Ok(sheet::document(pkg.part(BOOK)?)?.descendants().filter(|n| n.has_tag_name((NS, "sheet")))
        .map(|n| n.attribute("name").unwrap_or("").to_string()).collect())
}
fn cell_ref(r: u32, c: u32) -> String { format!("{}{}", number_to_column((c + 1) as i32).unwrap(), r + 1) }
fn parse_cell(s: &str) -> DltResult<(u32, u32)> { let (r,c) = sheet::coordinate(s)?; Ok(((r-1) as u32,(c-1) as u32)) }
fn shift_cell(s: &str, change: Change<'_>) -> DltResult<Option<String>> {
    let (mut r, mut c) = parse_cell(s)?;
    let n = if change.axis == Axis::Row { r } else { c };
    let Some((v,_)) = change.interval(n,n)? else { return Ok(None) };
    if change.axis == Axis::Row { r = v } else { c = v }
    Ok(Some(cell_ref(r,c)))
}
pub(super) fn shift_range(s: &str, change: Change<'_>) -> DltResult<Option<String>> {
    let (a,b) = s.split_once(':').unwrap_or((s,s));
    let (mut ar, mut ac) = parse_cell(a)?; let (mut br, mut bc) = parse_cell(b)?;
    let (lo, hi) = if change.axis == Axis::Row { (ar,br) } else { (ac,bc) };
    let Some((lo,hi)) = change.interval(lo,hi)? else { return Ok(None) };
    if change.axis == Axis::Row { ar=lo; br=hi; } else { ac=lo; bc=hi; }
    let a=cell_ref(ar,ac); let b=cell_ref(br,bc);
    Ok(Some(if s.contains(':') { format!("{a}:{b}") } else { a }))
}
fn single_cell_range(s: String) -> String {
    match s.split_once(':') {
        Some((a, b)) if a == b => a.to_string(),
        _ => s,
    }
}
fn attr_u32(node: roxmltree::Node<'_, '_>, attr: &str) -> DltResult<u32> {
    node.attribute(attr).ok_or_else(|| invalid(format!("missing {attr}")))?.parse().map_err(invalid)
}

pub(super) fn expand_shared(pkg: &mut Package, part: &str) -> DltResult<()> {
    let bytes = pkg.part(part)?;
    if !sheet::may_have_formulas(bytes) { return Ok(()); }
    let doc = sheet::document(bytes)?;
    let mut masters = std::collections::BTreeMap::new();
    for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("shared")) {
        if let Some(text) = f.text().filter(|s| !s.is_empty()) {
            let si = f.attribute("si").ok_or_else(|| invalid("shared formula missing index"))?;
            let address = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("shared formula missing cell"))?;
            if masters.insert(si, (parse_cell(address)?, text)).is_some() { return Err(invalid("duplicate shared formula master")); }
        }
    }
    let mut edits = Vec::new();
    for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("shared")) {
        let si = f.attribute("si").ok_or_else(|| invalid("shared formula missing index"))?;
        let &((master_row, master_col), text) = masters.get(si).ok_or_else(|| invalid("shared formula missing master"))?;
        let address = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("shared formula missing cell"))?;
        let (row, col) = parse_cell(address)?;
        let formula = refshift::translate(text, i64::from(row) - i64::from(master_row), i64::from(col) - i64::from(master_col))?;
        let qname = xml::qname(bytes, f.range().start)?;
        let begin = f.range().start;
        let end = xml::start_tag_end(bytes, begin)?;
        let attributes = f.attributes().filter(|a| matches!(a.name(), "t" | "si" | "ref"))
            .map(|a| Splice { range: a.range().start - begin..a.range().end - begin, replacement: Vec::new() }).collect();
        let mut replacement = xml::apply(&bytes[begin..end], attributes)?;
        replacement.pop();
        if replacement.last() == Some(&b'/') { replacement.pop(); }
        replacement.extend_from_slice(format!(">{}</{qname}>", xml::escape_text(&formula)?).as_bytes());
        edits.push(Splice { range: f.range(), replacement });
    }
    if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(bytes, edits)?)?; }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// Shared by the row/column moves here and the cell moves of `cellband`.
// ---------------------------------------------------------------------------------------------------------------------

const REL_PIVOT_TABLE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable";
/// Worksheet elements whose positions a move does not carry yet.
const UNMOVABLE: [&str; 9] = ["sheetProtection", "protectedRanges", "rowBreaks", "colBreaks", "drawing", "legacyDrawing", "legacyDrawingHF", "oleObjects", "controls"];

/// Refuses a move of cells on worksheet `target` that would leave part of the workbook at the wrong cells: an element of
/// `UNMOVABLE`, a pivot table on the sheet (linked through the sheet's relationships, not an element), and a data-table
/// formula on any sheet. `what` names the move in the message.
pub(super) fn refuse_unmovable(pkg: &Package, parts: &[String], target: &str, what: &str) -> DltResult<()> {
    refuse_unmovable_inner(pkg, parts, target, what, false, &sheet::document(pkg.part(target)?)?)
}

fn refuse_unmovable_inner(pkg: &Package, parts: &[String], target: &str, what: &str, allow_protection: bool, doc: &roxmltree::Document) -> DltResult<()> {
    if let Some(n) = doc.descendants().find(|n| n.is_element() && UNMOVABLE.contains(&n.tag_name().name()) && !(allow_protection && n.tag_name().name() == "sheetProtection")) {
        return Err(DltError::unsupported(format!("{what}: worksheet {} is not supported yet", n.tag_name().name())));
    }
    let rels = opc::rels_part_for(target);
    if pkg.has_part(&rels) && opc::parse_rels(pkg.part(&rels)?)?.iter().any(|r| r.rel_type == REL_PIVOT_TABLE) {
        return Err(DltError::unsupported(format!("{what}: a worksheet with a pivot table is not supported yet")));
    }
    for part in parts {
        let bytes = pkg.part(part)?;
        if !sheet::may_have_formulas(bytes) { continue; }
        let d = sheet::document(bytes)?;
        if d.descendants().any(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("dataTable")) {
            return Err(DltError::unsupported(format!("{what}: data-table formulas are not supported yet")));
        }
    }
    Ok(())
}

/// Whether `formula` (on sheet `formula_sheet`) refers to a cell, row or column of sheet `target`: a row or a column
/// inserted before all of them moves it. A formula the probe cannot rewrite counts as referring.
fn refers_to(formula: &str, formula_sheet: &str, sheets: &[String], target: &str) -> bool {
    [Axis::Row, Axis::Column].into_iter().any(|axis| {
        let probe = Change { sheet: target, axis, at: 0, count: 1, insert: true, table_data: &[] };
        !matches!(refshift::rewrite(formula, Some(formula_sheet), sheets, probe), Ok(ref s) if s == formula)
    })
}

/// Expands the shared formulas of the worksheets a move rewrites: `parts[target]`, whose cells move, and every other
/// sheet with a shared formula that refers to the target sheet. A dependent cell (`<f t="shared" si=".."/>`) has no text
/// of its own, so only the expanded formula can follow the moved cells.
pub(super) fn expand_affected_shared(pkg: &mut Package, parts: &[String], sheet_names: &[String], target: usize) -> DltResult<()> {
    let target_name = sheet_names.get(target).ok_or_else(|| invalid("unknown worksheet"))?;
    for (i, part) in parts.iter().enumerate() {
        let affected = i == target || {
            let doc = sheet::document(pkg.part(part)?)?;
            let sheet_name = sheet_names.get(i).map_or("", String::as_str);
            doc.descendants()
                .filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("shared"))
                .filter_map(|f| f.text())
                .any(|text| refers_to(text, sheet_name, sheet_names, target_name))
        };
        if affected { expand_shared(pkg, part)?; }
    }
    Ok(())
}

/// Rewrites the formulas of every worksheet with `rewrite` (formula text, the sheet it is on): cell formulas,
/// conditional-format and validation formulas, and the x14 formulas (`xm:f`) of the extension list. A changed cell
/// formula marks its cell in `changed`.
pub(super) fn rewrite_sheet_formulas(pkg: &mut Package, parts: &[String], sheet_names: &[String], changed: &mut BTreeSet<String>, rewrite: impl Fn(&str, &str) -> DltResult<String>) -> DltResult<()> {
    for (i, part) in parts.iter().enumerate() {
        let sheet_name = sheet_names.get(i).ok_or_else(|| invalid("unknown worksheet"))?;
        let bytes = pkg.part(part)?;
        if !sheet::may_have_formulas(bytes) { continue; }
        let doc = sheet::document(bytes)?;
        let mut edits = Vec::new();
        for f in doc.descendants().filter(|n| n.is_element()) {
            let name = f.tag_name().name();
            let cell = f.has_tag_name((NS, "f"));
            let other = (f.tag_name().namespace() == Some(NS) && matches!(name, "formula" | "formula1" | "formula2")) || f.has_tag_name((crate::cond_format::XM, "f"));
            if !(cell || other) { continue; }
            let Some(text) = f.text() else { continue };
            let updated = rewrite(text, sheet_name)?;
            if updated == text { continue; }
            if cell {
                let address = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("formula has no cell address"))?;
                changed.insert(format!("{}!{address}", i + 1));
            }
            edits.push(xml::set_text(bytes, &f.range(), &updated)?);
        }
        if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(bytes, edits)?)?; }
    }
    Ok(())
}

/// Maps the x14 ranges (`xm:sqref`) of worksheet `part` with `map` (a space-separated range list to its new value, `None`
/// when every range is gone). An entry left with no range is removed (an x14 conditional format, data validation or
/// sparkline), and so is a container it leaves empty, up to the extension list.
pub(super) fn map_x14_ranges(pkg: &mut Package, part: &str, map: impl Fn(&str) -> DltResult<Option<String>>) -> DltResult<()> {
    use crate::cond_format::{X14, XM};
    let bytes = pkg.part(part)?;
    let doc = sheet::document(bytes)?;
    let mut edits = Vec::new();
    let mut removed: std::collections::HashSet<roxmltree::NodeId> = std::collections::HashSet::new();
    for sqref in doc.descendants().filter(|n| n.has_tag_name((XM, "sqref"))) {
        let old = sqref.text().unwrap_or("");
        match map(old)? {
            Some(new) if new == old => {}
            Some(new) => edits.push(xml::set_text(bytes, &sqref.range(), &new)?),
            None => {
                let entry = sqref.parent_element().filter(|p| p.tag_name().namespace() == Some(X14)).ok_or_else(|| DltError::unsupported("an x14 range outside an x14 entry would be removed"))?;
                removed.insert(entry.id());
            }
        }
    }
    if !removed.is_empty() {
        // A container whose element children are all removed goes too; an emptied sparkline list takes its group with it.
        let mut changed = true;
        while changed {
            changed = false;
            let kept: Vec<roxmltree::Node> = doc.descendants().filter(|n| n.is_element() && !removed.contains(&n.id())).collect();
            for node in kept {
                let container = node.tag_name().namespace() == Some(X14) || node.has_tag_name((NS, "ext")) || node.has_tag_name((NS, "extLst"));
                let mut kids = node.children().filter(|c| c.is_element()).peekable();
                if container && kids.peek().is_some() && kids.all(|c| removed.contains(&c.id())) {
                    removed.insert(node.id());
                    if node.has_tag_name((X14, "sparklines")) {
                        if let Some(group) = node.parent_element() { removed.insert(group.id()); }
                    }
                    changed = true;
                }
            }
        }
        for node in doc.descendants().filter(|n| removed.contains(&n.id()) && !n.parent().is_some_and(|p| removed.contains(&p.id()))) {
            edits.push(xml::remove_element(&node.range()));
        }
        for list in doc.descendants().filter(|n| n.has_tag_name((X14, "dataValidations")) && !removed.contains(&n.id()) && n.attribute("count").is_some()) {
            let count = list.children().filter(|c| c.is_element() && !removed.contains(&c.id())).count();
            if Some(count.to_string().as_str()) != list.attribute("count") {
                edits.push(xml::set_attribute(bytes, &list.range(), "count", &count.to_string())?);
            }
        }
    }
    if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(bytes, edits)?)?; }
    Ok(())
}

/// The ranges of a space-separated list after `change`, with a one-cell range written as its cell; `None` when every
/// range is deleted.
fn shift_sqref(old: &str, change: Change<'_>) -> DltResult<Option<String>> {
    let mut ranges = Vec::new();
    for range in old.split_whitespace() {
        if let Some(new) = shift_range(range, change)? { ranges.push(single_cell_range(new)); }
    }
    Ok((!ranges.is_empty()).then(|| ranges.join(" ")))
}

type TableEdit = (String, Vec<u8>, Vec<(String, String)>);

fn table_edits(pkg: &Package, target: &str, change: Change<'_>, table_data: &mut Vec<(u32, u32, u32)>) -> DltResult<Vec<TableEdit>> {
    let rel_path = opc::rels_part_for(target);
    if !pkg.has_part(&rel_path) { return Ok(Vec::new()); }
    let mut result = Vec::new();
    for rel in opc::parse_rels(pkg.part(&rel_path)?)?.iter().filter(|r| r.rel_type == format!("{}/table", opc::NS_OFFICE_RELATIONSHIPS) && !r.external) {
        let path = opc::resolve_target(target, &rel.target)?;
        let bytes = pkg.part(&path)?; let doc = sheet::document(bytes)?; let root = doc.root_element();
        let old = root.attribute("ref").ok_or_else(|| invalid("table missing range"))?;
        let (a, b) = old.split_once(':').unwrap_or((old, old));
        let (top, left) = parse_cell(a)?; let (bottom, right) = parse_cell(b)?;
        if top > bottom || left > right { return Err(invalid("invalid table range")); }
        let header = root.attribute("headerRowCount") != Some("0");
        let totals: u32 = root.attribute("totalsRowCount").unwrap_or("0").parse().map_err(invalid)?;
        let data_start = top + u32::from(header);
        let data_end = bottom.checked_sub(totals).filter(|end| *end >= data_start);
        if !change.insert {
            let removes_all = match change.axis {
                Axis::Row => data_end.is_some_and(|end| change.at <= data_start && change.at + change.count > end)
                    || (header && change.at <= bottom && change.at + change.count > top
                        && change.interval(top, bottom)? == Some((top, top))),
                Axis::Column => change.at <= left && change.at + change.count > right,
            };
            if removes_all {
                let name = root.attribute("displayName").or_else(|| root.attribute("name")).unwrap_or("unknown");
                return Err(DltError::unsupported(format!("deleting every data row of table {name} is not supported; Excel keeps one empty row")));
            }
        }
        if header && change.axis == Axis::Row && !change.insert && change.at <= top && top < change.at + change.count {
            return Err(DltError::unsupported("row deletion removes a table header"));
        }
        for formula in doc.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "calculatedColumnFormula" | "totalsRowFormula")) {
            let text = formula.text().unwrap_or("");
            let probe = Change { at: 0, count: 1, insert: true, ..change };
            if refshift::rewrite(text, Some(change.sheet), &[change.sheet.to_string()], probe)? != text {
                return Err(DltError::unsupported("row/column changes do not yet support table formulas referencing the changed sheet"));
            }
        }
        let new = shift_range(old, change)?.ok_or_else(|| DltError::unsupported("row/column deletion removes an entire table"))?;
        let columns = sheet::child(root, "tableColumns").ok_or_else(|| invalid("table missing columns"))?;
        let list: Vec<_> = columns.children().filter(|n| n.has_tag_name((NS, "tableColumn"))).collect();
        if list.len() != (right - left + 1) as usize { return Err(invalid("table range and column count differ")); }
        let mut edits = Vec::new(); let mut writes = Vec::new();
        if old != new { edits.push(xml::set_attribute(bytes, &root.range(), "ref", &new)?); }
        if let Some(filter) = sheet::child(root, "autoFilter") {
            let old = filter.attribute("ref").ok_or_else(|| invalid("table filter missing range"))?;
            let new = shift_range(old, change)?.ok_or_else(|| DltError::unsupported("row/column deletion removes the table filter"))?;
            if old != new { edits.push(xml::set_attribute(bytes, &filter.range(), "ref", &new)?); }
        }
        if let Some(end) = data_end.filter(|end| change.axis == Axis::Row && change.insert
            && change.at > top && (data_start..=*end).contains(&change.at)) {
            if change.at == data_start { table_data.push((end, left, right)); }
            for (index, column) in list.iter().enumerate() {
                let Some(formula) = sheet::child(*column, "calculatedColumnFormula").and_then(|f| f.text()) else { continue };
                if writes.len() + change.count as usize > 100_000 {
                    return Err(invalid("inserted table formulas exceed 100000 cells"));
                }
                for row in change.at..change.at + change.count {
                    writes.push((cell_ref(row, left + index as u32), format!("={formula}")));
                }
            }
        }
        if change.axis == Axis::Column {
            let mut count = list.len();
            if change.insert && change.at > left && change.at <= right {
                let mut names: BTreeSet<String> = list.iter().filter_map(|n| n.attribute("name")).map(str::to_lowercase).collect();
                let mut id = list.iter().filter_map(|n| n.attribute("id").and_then(|s| s.parse::<u32>().ok())).max().unwrap_or(0);
                let mut number = 1u32; let mut fragment = String::new();
                for offset in 0..change.count {
                    let base = if builtin_formats::korean() { "세로 막대형" } else { "Column" };
                    while names.contains(&format!("{base}{number}").to_lowercase()) { number += 1; }
                    let name = format!("{base}{number}"); names.insert(name.to_lowercase()); number += 1;
                    id = id.checked_add(1).ok_or_else(|| invalid("table column id overflow"))?;
                    fragment.push_str(&format!(r#"<tableColumn xmlns="{NS}" id="{id}" name="{name}"/>"#));
                    if header { writes.push((cell_ref(top, change.at + offset), name)); }
                }
                let before = list.get((change.at - left) as usize).map(|n| n.range().start);
                edits.push(xml::insert_child(bytes, &columns.range(), before, &fragment)?);
                count += change.count as usize;
            } else if !change.insert {
                let removes_column = change.at <= right && change.at + change.count > left;
                if removes_column {
                    for formula_part in pkg.names().iter().filter(|p| (p.starts_with("xl/worksheets/") || p.starts_with("xl/tables/") || p.as_str() == BOOK) && p.ends_with(".xml")) {
                        let formula_doc = sheet::document(pkg.part(formula_part)?)?;
                        if formula_doc.descendants().any(|n| n.is_element() && matches!(n.tag_name().name(), "f" | "definedName" | "formula" | "formula1" | "formula2" | "calculatedColumnFormula" | "totalsRowFormula") && n.text().is_some_and(|s| s.contains('['))) {
                            return Err(DltError::unsupported("deleting table columns with structured or external formula references is not yet supported"));
                        }
                    }
                }
                for (i, column) in list.iter().enumerate() {
                    let index = left + i as u32;
                    if index >= change.at && index < change.at + change.count { edits.push(xml::remove_element(&column.range())); count -= 1; }
                }
            }
            if count != list.len() { edits.push(xml::set_attribute(bytes, &columns.range(), "count", &count.to_string())?); }
        }
        result.push((path, xml::apply_checked(bytes, edits)?, writes));
    }
    Ok(result)
}

pub(super) fn apply(pkg: &mut Package, sheet_index: usize, axis: Axis, at: u32, count: u32, insert: bool) -> DltResult<BTreeSet<String>> {
    let mut changed = BTreeSet::new();
    let parts = sheet::parts(pkg)?;
    let sheet_names = names(pkg)?;
    let name = sheet_names.get(sheet_index).ok_or_else(|| invalid("unknown worksheet"))?;
    let change = Change { sheet: name, axis, at, count, insert, table_data: &[] };
    change.validate()?;
    let target = &parts[sheet_index];
    let bytes = pkg.part(target)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    let protected = sheet::child(root, "sheetProtection").is_some();
    if protected {
        let action = match (axis, insert) {
            (Axis::Row, true) => "insertRows", (Axis::Row, false) => "deleteRows",
            (Axis::Column, true) => "insertColumns", (Axis::Column, false) => "deleteColumns",
        };
        if !protect::allows(root, action) { return Err(DltError::unsupported("worksheet is protected")); }
        if !insert {
            let first = at as i32 + 1;
            let last = (at + count) as i32;
            let range = match axis { Axis::Row => ((first, 1), (last, 16_384)), Axis::Column => ((1, first), (1_048_576, last)) };
            if !protect::range_is_unlocked(pkg, target, range)? { return Err(DltError::unsupported("deleting a protected row or column requires every affected cell to be unlocked")); }
        }
    }
    let mut inherited = Vec::new();
    let mut inherited_height = None;
    let mut inherited_width = None;
    let mut inherited_row_style = None;
    let mut inherited_column_style = None;
    if insert && at > 0 {
        for row in doc.descendants().filter(|n| n.has_tag_name((NS, "row"))) {
            let row_number = attr_u32(row, "r")?;
            if axis == Axis::Row && row_number == at {
                inherited_height = row.attribute("ht").and_then(|v| v.parse::<f64>().ok());
                if matches!(row.attribute("customFormat"), Some("1" | "true")) {
                    inherited_row_style = Some(row.attribute("s").map_or(Ok(0), str::parse::<usize>).map_err(invalid)?);
                }
            }
            for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
                let (r, c) = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("missing cell address"))?)?;
                if (axis == Axis::Row && r == at as i32) || (axis == Axis::Column && c == at as i32) {
                    if let Some(index) = cell.attribute("s") {
                        inherited.push((r, c, index.parse::<usize>().map_err(invalid)?));
                    }
                }
            }
        }
        if axis == Axis::Column {
            for col in doc.descendants().filter(|n| n.has_tag_name((NS, "col"))) {
                if attr_u32(col, "min")? <= at && at <= attr_u32(col, "max")? {
                    inherited_width = col.attribute("width").and_then(|v| v.parse::<f64>().ok()).map(|v| (v - sheet::normal_width_padding(pkg)).max(0.0));
                    inherited_column_style = col.attribute("style").map(str::parse::<usize>).transpose().map_err(invalid)?;
                }
            }
        }
        let inherited_per_band = inherited.len() + usize::from(inherited_height.is_some()) + usize::from(inherited_width.is_some())
            + usize::from(protected && inherited_row_style.is_some()) + usize::from(protected && inherited_column_style.is_some());
        if inherited_per_band.saturating_mul(count as usize) > 100_000 { return Err(invalid("inserted formatting exceeds 100000 cells")); }
    }
    refuse_unmovable_inner(pkg, &parts, target, "row/column changes", protected, &doc)?;
    let pivot_edits = pivot::source_edits(pkg, &parts, change)?;
    for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("array")) {
        let range = f.attribute("ref").ok_or_else(|| invalid("array formula missing range"))?;
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        let (ar, ac) = parse_cell(a)?; let (br, bc) = parse_cell(b)?;
        let (lo, hi) = if axis == Axis::Row { (ar, br) } else { (ac, bc) };
        let cut = if insert { lo < at && at <= hi } else { at <= hi && at + count > lo && !(at <= lo && at + count > hi) };
        if cut { return Err(DltError::unsupported("row/column change cuts through an array formula")); }
    }
    let mut table_data = Vec::new();
    let tables = table_edits(pkg, target, change, &mut table_data)?;
    let change = Change { table_data: &table_data, ..change };
    for path in pkg.names().iter().filter(|p| p.starts_with("xl/tables/") && p.ends_with(".xml")) {
        let table = sheet::document(pkg.part(path)?)?;
        for n in table.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "calculatedColumnFormula" | "totalsRowFormula")) {
            let text = n.text().unwrap_or("");
            let probe = Change { at: 0, count: 1, insert: true, ..change };
            if !matches!(refshift::rewrite(text, None, &sheet_names, probe), Ok(ref s) if s == text) {
                return Err(DltError::unsupported("row/column changes do not yet support table formulas referencing the changed sheet"));
            }
        }
    }
    expand_affected_shared(pkg, &parts, &sheet_names, sheet_index)?;
    let bytes = pkg.part(target)?;
    let doc = sheet::document(bytes)?;
    let mut edits: Vec<Splice> = Vec::new();
    for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("array")) {
        let old = f.attribute("ref").ok_or_else(|| invalid("array formula missing range"))?;
        if let Some(new) = shift_range(old, change)? {
            if new != old { edits.push(xml::set_attribute(bytes, &f.range(), "ref", &new)?); }
        }
    }
    for view in doc.descendants().filter(|n| n.has_tag_name((NS,"sheetView")) || n.has_tag_name((NS,"selection")) || n.has_tag_name((NS,"pane"))) {
        for attr in ["topLeftCell", "activeCell"] {
            if let Some(old) = view.attribute(attr) {
                let new = shift_cell(old, change)?.unwrap_or_else(|| "A1".into());
                if new != old { edits.push(xml::set_attribute(bytes, &view.range(), attr, &new)?); }
            }
        }
        if let Some(old) = view.attribute("sqref") {
            let mut ranges = Vec::new();
            for range in old.split_whitespace() {
                if let Some(new) = shift_range(range, change)? { ranges.push(single_cell_range(new)); }
            }
            let new = if ranges.is_empty() { "A1".to_string() } else { ranges.join(" ") };
            if new != old {
                edits.push(xml::set_attribute(bytes, &view.range(), "sqref", &new)?);
                // An omitted activeCell defaults to A1. It must stay inside the shifted selection.
                if view.attribute("activeCell").is_none() && view.has_tag_name((NS, "selection")) {
                    let index = view.attribute("activeCellId").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let range = ranges.get(index).or_else(|| ranges.first()).map_or("A1", String::as_str);
                    let anchor = range.split_once(':').map_or(range, |(first, _)| first);
                    if anchor != "A1" { edits.push(xml::set_attribute(bytes, &view.range(), "activeCell", anchor)?); }
                }
            }
        }
    }
    for row in doc.descendants().filter(|n| n.has_tag_name((NS,"row"))) {
        let number = attr_u32(row,"r")?.checked_sub(1).ok_or_else(|| invalid("invalid row"))?;
        if axis == Axis::Row {
            match change.interval(number,number)? {
                None => {
                    for cell in row.children().filter(|n| n.has_tag_name((NS,"c"))) {
                        let address = cell.attribute("r").ok_or_else(|| DltError::unsupported("implicit cell references are not editable"))?;
                        changed.insert(format!("{}!{address}", sheet_index + 1));
                    }
                    edits.push(xml::remove_element(&row.range())); continue;
                }
                Some((r,_)) if r != number => edits.push(xml::set_attribute(bytes,&row.range(),"r",&(r+1).to_string())?),
                _ => {}
            }
        }
        if axis == Axis::Column {
            if let Some(spans) = row.attribute("spans") {
                let mut shifted = Vec::new();
                for span in spans.split_whitespace() {
                    let (a,b) = span.split_once(':').ok_or_else(|| invalid("invalid row spans"))?;
                    let a: u32 = a.parse().map_err(invalid)?; let b: u32 = b.parse().map_err(invalid)?;
                    if a == 0 || b == 0 { return Err(invalid("invalid row spans")); }
                    if let Some((a,b)) = change.interval(a-1,b-1)? { shifted.push(format!("{}:{}",a+1,b+1)); }
                }
                // A broad valid hint is safe even when every hinted cell was removed.
                let value = if shifted.is_empty() { "1:1".to_string() } else { shifted.join(" ") };
                edits.push(xml::set_attribute(bytes,&row.range(),"spans",&value)?);
            }
        }
        for cell in row.children().filter(|n| n.has_tag_name((NS,"c"))) {
            let addr = cell.attribute("r").ok_or_else(|| DltError::unsupported("implicit cell references are not editable"))?;
            match shift_cell(addr,change)? {
                None => { changed.insert(format!("{}!{addr}", sheet_index + 1)); edits.push(xml::remove_element(&cell.range())); }
                Some(new) if new != addr => {
                    changed.insert(format!("{}!{addr}", sheet_index + 1));
                    changed.insert(format!("{}!{new}", sheet_index + 1));
                    edits.push(xml::set_attribute(bytes,&cell.range(),"r",&new)?);
                }
                _ => {}
            }
        }
    }
    if axis == Axis::Column {
        for col in doc.descendants().filter(|n| n.has_tag_name((NS,"col"))) {
            let a=attr_u32(col,"min")?; let b=attr_u32(col,"max")?;
            if a == 0 || b == 0 { return Err(invalid("invalid column range")); }
            if let Some((a,b)) = change.interval(a-1,b-1)? {
                edits.push(xml::set_attribute(bytes,&col.range(),"min",&(a+1).to_string())?);
                edits.push(xml::set_attribute(bytes,&col.range(),"max",&(b+1).to_string())?);
            } else { edits.push(xml::remove_element(&col.range())); }
        }
    }
    if let Some(parent) = doc.descendants().find(|n| n.has_tag_name((NS,"mergeCells"))) {
        let mut retained = 0;
        let mut merge_edits = Vec::new();
        for merge in parent.children().filter(|n| n.has_tag_name((NS,"mergeCell"))) {
            let old=merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?;
            match shift_range(old,change)? {
                None => merge_edits.push(xml::remove_element(&merge.range())),
                Some(new) if new.split_once(':').is_none_or(|(a,b)| a == b) => merge_edits.push(xml::remove_element(&merge.range())),
                Some(new) => { retained += 1; if new != old { merge_edits.push(xml::set_attribute(bytes,&merge.range(),"ref",&new)?); } }
            }
        }
        if retained == 0 { edits.push(xml::remove_element(&parent.range())); }
        else {
            edits.extend(merge_edits);
            if parent.attribute("count").is_some() { edits.push(xml::set_attribute(bytes,&parent.range(),"count",&retained.to_string())?); }
        }
    }
    if let Some(dim) = doc.descendants().find(|n| n.has_tag_name((NS,"dimension"))) {
        let old=dim.attribute("ref").ok_or_else(|| invalid("missing dimension ref"))?;
        let new=shift_range(old,change)?.unwrap_or_else(|| "A1".to_string());
        if new != old { edits.push(xml::set_attribute(bytes,&dim.range(),"ref",&new)?); }
    }
    let updated=xml::apply_checked(bytes,edits)?;
    pkg.set_part(target,updated)?;
    for (path, bytes) in pivot_edits { pkg.set_part(&path, bytes)?; }
    for (path, bytes, writes) in tables {
        pkg.set_part(&path, bytes)?;
        if writes.is_empty() { continue; }
        let cells = writes.into_iter().map(|(address, text)| {
            let (row, col) = sheet::coordinate(&address)?;
            changed.insert(format!("{}!{address}", sheet_index + 1));
            Ok((address, row, col, text))
        }).collect::<DltResult<Vec<_>>>()?;
        if cells.len() > 1 {
            if let Some(bytes) = sheet::batch_cells(pkg, target, &cells)? {
                pkg.set_part(target, bytes)?;
                continue;
            }
        }
        for (address, row, col, text) in cells {
            let bytes = sheet::set_cell(pkg, target, &address, row, col, &text)?;
            pkg.set_part(target, bytes)?;
        }
    }
    let bytes = pkg.part(target)?; let doc = sheet::document(bytes)?; let mut edits = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation" | "hyperlink" | "autoFilter")) {
        let attr = if matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation") { "sqref" } else { "ref" };
        let old = n.attribute(attr).ok_or_else(|| invalid(format!("{} missing {attr}", n.tag_name().name())))?;
        // A filter range stays a range; the other lists write a one-cell range as its cell.
        let new = if n.has_tag_name((NS, "autoFilter")) { shift_range(old.trim(), change)? } else { shift_sqref(old, change)? };
        match new {
            None => edits.push(xml::remove_element(&n.range())),
            Some(new) if new != old => edits.push(xml::set_attribute(bytes, &n.range(), attr, &new)?),
            Some(_) => {}
        }
    }
    if !edits.is_empty() { pkg.set_part(target, xml::apply_checked(bytes, edits)?)?; }
    map_x14_ranges(pkg, target, |old| shift_sqref(old, change))?;
    let bytes = pkg.part(target)?; let doc = sheet::document(bytes)?; let mut edits = Vec::new();
    for n in doc.descendants().filter(|n| n.has_tag_name((NS, "dataValidations"))) {
        let count = n.children().filter(|c| c.has_tag_name((NS, "dataValidation"))).count();
        if count == 0 { edits.push(xml::remove_element(&n.range())); }
        else if n.attribute("count").is_some() { edits.push(xml::set_attribute(bytes, &n.range(), "count", &count.to_string())?); }
    }
    for n in doc.descendants().filter(|n| n.has_tag_name((NS, "hyperlinks"))) {
        if !n.children().any(|c| c.has_tag_name((NS, "hyperlink"))) { edits.push(xml::remove_element(&n.range())); }
    }
    if !edits.is_empty() { pkg.set_part(target, xml::apply_checked(bytes, edits)?)?; }
    rewrite_sheet_formulas(pkg, &parts, &sheet_names, &mut changed, |text, sheet| refshift::rewrite(text, Some(sheet), &sheet_names, change))?;
    let bytes=pkg.part(BOOK)?; let doc=sheet::document(bytes)?; let mut edits=Vec::new();
    for n in doc.descendants().filter(|n| n.has_tag_name((NS,"definedName"))) {
        if let Some(text)=n.text() {
            let context = match n.attribute("localSheetId") {
                Some(id) => Some(sheet_names.get(id.parse::<usize>().map_err(invalid)?).ok_or_else(|| invalid("invalid defined name sheet"))?.as_str()),
                None => None,
            };
            let updated=refshift::rewrite(text,context,&sheet_names,change)?;
            if context.is_none() && refshift::rewrite(text,Some(name),&sheet_names,change)? != updated {
                return Err(DltError::unsupported("row/column changes do not yet support unqualified workbook-scoped defined names"));
            }
            if updated != text { edits.push(xml::set_text(bytes,&n.range(),&updated)?); }
        }
    }
    if !edits.is_empty() { pkg.set_part(BOOK,xml::apply_checked(bytes,edits)?)?; }
    let chart_paths: Vec<_> = pkg.names().into_iter().filter(|p| p.starts_with("xl/charts/") && p.ends_with(".xml")).collect();
    for path in chart_paths {
        let bytes = pkg.part(&path)?; let doc = sheet::document(bytes)?; let mut edits = Vec::new();
        for f in doc.descendants().filter(|n| n.has_tag_name(("http://schemas.openxmlformats.org/drawingml/2006/chart", "f"))) {
            if let Some(text) = f.text() {
                let updated = refshift::rewrite(text, None, &sheet_names, change)?;
                if updated != text { edits.push(xml::set_text(bytes, &f.range(), &updated)?); }
            }
        }
        if !edits.is_empty() { pkg.set_part(&path, xml::apply_checked(bytes, edits)?)?; }
    }
    if insert && at > 0 && (!inherited.is_empty() || inherited_height.is_some() || inherited_width.is_some() || (protected && (inherited_row_style.is_some() || inherited_column_style.is_some()))) {
        for offset in 0..count {
            if protected {
                if let Some(style) = inherited_row_style { sheet::style_for_insert(pkg, target, Some(at + offset + 1), None, style)?; }
                if let Some(style) = inherited_column_style { sheet::style_for_insert(pkg, target, None, Some(at + offset + 1), style)?; }
            }
            for &(r, c, index) in &inherited {
                let pos = if axis == Axis::Row { ((at + offset + 1) as i32, c) } else { (r, (at + offset + 1) as i32) };
                if protected { style::set_index_for_insert(pkg, target, pos, index)?; }
                else { style::set_index(pkg, target, (pos, pos), index)?; }
            }
            if let Some(height) = inherited_height {
                let edit = OfficeEdit::RowHeight { row: at + offset, height };
                if protected { sheet::edit_dimensions_for_insert(pkg, target, &edit)?; } else { sheet::edit_dimensions(pkg, target, &edit)?; }
            }
            if let Some(width) = inherited_width {
                let edit = OfficeEdit::ColumnWidth { column: at + offset, width };
                if protected { sheet::edit_dimensions_for_insert(pkg, target, &edit)?; } else { sheet::edit_dimensions(pkg, target, &edit)?; }
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cellband::{self, Band, Op};

    fn workbook(sheets: &[&str]) -> (Package, Vec<String>, String) {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        for (i, name) in sheets.iter().enumerate() {
            crate::tabs::insert(&mut pkg, i + 1, name).unwrap();
        }
        let parts = sheet::parts(&pkg).unwrap();
        let first = names(&pkg).unwrap()[0].clone();
        (pkg, parts, first)
    }

    fn set_sheet(pkg: &mut Package, part: &str, body: &str) {
        pkg.set_part(part, format!(r#"<worksheet xmlns="{NS}">{body}</worksheet>"#).into_bytes()).unwrap();
    }

    fn texts(pkg: &Package, part: &str, ns: &str, tag: &str) -> Vec<String> {
        let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
        doc.descendants().filter(|n| n.has_tag_name((ns, tag))).map(|n| n.text().unwrap_or("").to_owned()).collect()
    }

    #[test]
    fn the_default_active_cell_follows_its_selection() {
        let (mut pkg, parts, _) = workbook(&[]);
        set_sheet(&mut pkg, &parts[0], r#"<sheetViews><sheetView workbookViewId="0"><selection sqref="A1:B4"/></sheetView></sheetViews><sheetData/>"#);
        apply(&mut pkg, 0, Axis::Row, 0, 1, true).unwrap();
        let doc = sheet::document(pkg.part(&parts[0]).unwrap()).unwrap();
        let selection = doc.descendants().find(|n| n.has_tag_name((NS, "selection"))).unwrap();
        assert_eq!(selection.attribute("sqref"), Some("A2:B5"));
        assert_eq!(selection.attribute("activeCell"), Some("A2"));
    }

    /// Sheet2!B1:B10 is a fill-down of the first sheet's A1 (a shared formula whose dependents have no text). A row
    /// inserted on the first sheet, or cells inserted down there, move B5:B10 with the cells they read. A shared formula
    /// on a sheet that does not read the first sheet stays shared.
    #[test]
    fn shared_formulas_on_other_sheets_follow_the_moved_cells() {
        let setup = || {
            let (mut pkg, parts, first) = workbook(&["Second", "Third"]);
            let mut rows = format!(r#"<row r="1"><c r="B1"><f t="shared" ref="B1:B10" si="0">'{first}'!A1</f></c></row>"#);
            for r in 2..=10 {
                rows.push_str(&format!(r#"<row r="{r}"><c r="B{r}"><f t="shared" si="0"/></c></row>"#));
            }
            set_sheet(&mut pkg, &parts[1], &format!("<sheetData>{rows}</sheetData>"));
            set_sheet(&mut pkg, &parts[2], r#"<sheetData><row r="1"><c r="C1"><f t="shared" ref="C1:C2" si="0">D1*2</f></c></row><row r="2"><c r="C2"><f t="shared" si="0"/></c></row></sheetData>"#);
            (pkg, parts, first)
        };
        let expected = |first: &str| -> Vec<String> { (1..=10).map(|r| format!("'{first}'!A{}", if r >= 5 { r + 1 } else { r })).collect() };

        let (mut pkg, parts, first) = setup();
        let changed = apply(&mut pkg, 0, Axis::Row, 4, 1, true).unwrap();
        assert_eq!(texts(&pkg, &parts[1], NS, "f"), expected(&first));
        assert!(changed.contains("2!B5") && changed.contains("2!B10") && !changed.contains("2!B4"), "{changed:?}");
        assert_eq!(texts(&pkg, &parts[2], NS, "f"), ["D1*2", ""], "a sheet that does not read the target keeps its shared formula");

        let (mut pkg, parts, first) = setup();
        cellband::apply(&mut pkg, 0, Band::new("A5", Op::InsertDown).unwrap()).unwrap();
        assert_eq!(texts(&pkg, &parts[1], NS, "f"), expected(&first));
    }

    /// The x14 ranges and formulas that the crate's own data bars and x14 icon sets write move with the rows, and an x14
    /// entry whose cells are all deleted goes, with the containers it empties.
    #[test]
    fn x14_ranges_and_formulas_follow_the_rows() {
        use crate::cond_format::XM;
        let (mut pkg, parts, _) = workbook(&[]);
        let part = &parts[0];
        set_sheet(&mut pkg, part, "<sheetData/>");
        let point = |kind: &str, value: &str| WorkbookCfPoint { kind: kind.into(), value: value.into(), gte: true };
        let bar = WorkbookCfRule { priority: 1, stop_if_true: false, kind: WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true, options: None }, format: None };
        let stars = WorkbookCfRule { priority: 2, stop_if_true: false, kind: WorkbookCfKind::IconSet { set: "3Stars".into(), points: vec![point("percent", "0"), point("formula", "$C$3"), point("percent", "67")], reverse: false, show_value: true }, format: None };
        for (range, rule) in [("A3:A5", bar), ("B3:B4", stars)] {
            let (bytes, _) = crate::cond_format::apply(pkg.part(part).unwrap(), &[], &OfficeEdit::AddConditionalFormat { range: range.into(), rule }).unwrap();
            pkg.set_part(part, bytes).unwrap();
        }
        assert_eq!(texts(&pkg, part, XM, "sqref"), ["A3:A5", "B3:B4"]);

        apply(&mut pkg, 0, Axis::Row, 0, 1, true).unwrap();
        assert_eq!(texts(&pkg, part, XM, "sqref"), ["A4:A6", "B4:B5"]);
        assert!(texts(&pkg, part, XM, "f").contains(&"$C$4".to_owned()));
        let bands = crate::cond_format::view(pkg.part(part).unwrap(), &[]).unwrap();
        assert_eq!(bands.iter().map(|b| b.ranges.join(" ")).collect::<Vec<_>>(), ["A4:A6", "B4:B5"]);

        apply(&mut pkg, 0, Axis::Row, 3, 3, false).unwrap();
        let text = String::from_utf8(pkg.part(part).unwrap().to_vec()).unwrap();
        assert!(!text.contains("x14:conditionalFormatting") && !text.contains("extLst") && !text.contains("<conditionalFormatting"), "{text}");
    }

    /// A pivot table is linked from its sheet through a relationship; a move of rows or cells on that sheet is refused.
    #[test]
    fn a_sheet_with_a_pivot_table_refuses_moves() {
        let (mut pkg, parts, _) = workbook(&[]);
        let rel = opc::Relationship { id: "rId1".into(), rel_type: REL_PIVOT_TABLE.into(), target: "../pivotTables/pivotTable1.xml".into(), external: false };
        pkg.set_part(&opc::rels_part_for(&parts[0]), opc::rels_to_xml(&[rel])).unwrap();
        let before = pkg.part(&parts[0]).unwrap().to_vec();
        assert_eq!(apply(&mut pkg, 0, Axis::Row, 0, 1, true).unwrap_err().code, ErrorCode::UnsupportedOperation);
        assert_eq!(cellband::apply(&mut pkg, 0, Band::new("A1", Op::InsertDown).unwrap()).unwrap_err().code, ErrorCode::UnsupportedOperation);
        assert_eq!(pkg.part(&parts[0]).unwrap(), before.as_slice());
    }
}
