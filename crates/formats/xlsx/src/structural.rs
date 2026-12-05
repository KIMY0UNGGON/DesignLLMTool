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
fn shift_range(s: &str, change: Change<'_>) -> DltResult<Option<String>> {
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

fn table_edits(pkg: &Package, target: &str, change: Change<'_>) -> DltResult<Vec<(String, Vec<u8>, Vec<(String, String)>)>> {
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
        let mut edits = Vec::new(); let mut headers = Vec::new();
        if old != new { edits.push(xml::set_attribute(bytes, &root.range(), "ref", &new)?); }
        if let Some(filter) = sheet::child(root, "autoFilter") {
            let old = filter.attribute("ref").ok_or_else(|| invalid("table filter missing range"))?;
            let new = shift_range(old, change)?.ok_or_else(|| DltError::unsupported("row/column deletion removes the table filter"))?;
            if old != new { edits.push(xml::set_attribute(bytes, &filter.range(), "ref", &new)?); }
        }
        if change.axis == Axis::Column {
            let mut count = list.len();
            if change.insert && change.at > left && change.at <= right {
                let mut names: BTreeSet<String> = list.iter().filter_map(|n| n.attribute("name")).map(str::to_lowercase).collect();
                let mut id = list.iter().filter_map(|n| n.attribute("id").and_then(|s| s.parse::<u32>().ok())).max().unwrap_or(0);
                let mut number = 1u32; let mut fragment = String::new();
                for offset in 0..change.count {
                    while names.contains(&format!("column{number}")) { number += 1; }
                    let name = format!("Column{number}"); names.insert(name.to_lowercase()); number += 1;
                    id = id.checked_add(1).ok_or_else(|| invalid("table column id overflow"))?;
                    fragment.push_str(&format!(r#"<tableColumn xmlns="{NS}" id="{id}" name="{name}"/>"#));
                    if header { headers.push((cell_ref(top, change.at + offset), name)); }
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
        result.push((path, xml::apply_checked(bytes, edits)?, headers));
    }
    Ok(result)
}

pub(super) fn apply(pkg: &mut Package, sheet_index: usize, axis: Axis, at: u32, count: u32, insert: bool) -> DltResult<BTreeSet<String>> {
    let mut changed = BTreeSet::new();
    let parts = sheet::parts(pkg)?;
    let sheet_names = names(pkg)?;
    let name = sheet_names.get(sheet_index).ok_or_else(|| invalid("unknown worksheet"))?;
    let change = Change { sheet: name, axis, at, count, insert };
    change.validate()?;
    let target = &parts[sheet_index];
    let bytes = pkg.part(target)?;
    let doc = sheet::document(bytes)?;
    let mut inherited = Vec::new();
    let mut inherited_height = None;
    let mut inherited_width = None;
    if insert && at > 0 {
        for row in doc.descendants().filter(|n| n.has_tag_name((NS, "row"))) {
            let row_number = attr_u32(row, "r")?;
            if axis == Axis::Row && row_number == at {
                inherited_height = row.attribute("ht").and_then(|v| v.parse::<f64>().ok());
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
                }
            }
        }
        if inherited.len().saturating_mul(count as usize) > 100_000 { return Err(invalid("inserted formatting exceeds 100000 cells")); }
    }
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        if matches!(tag, "sheetProtection" | "rowBreaks" | "colBreaks" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "oleObjects" | "controls" | "pivotTableParts") {
            return Err(DltError::unsupported(format!("row/column changes do not yet support worksheet {tag}")));
        }
    }
    for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("array")) {
        let range = f.attribute("ref").ok_or_else(|| invalid("array formula missing range"))?;
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        let (ar, ac) = parse_cell(a)?; let (br, bc) = parse_cell(b)?;
        let (lo, hi) = if axis == Axis::Row { (ar, br) } else { (ac, bc) };
        let cut = if insert { lo < at && at <= hi } else { at <= hi && at + count > lo && !(at <= lo && at + count > hi) };
        if cut { return Err(DltError::unsupported("row/column change cuts through an array formula")); }
    }
    let tables = table_edits(pkg, target, change)?;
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
    for part in &parts {
        let d = sheet::document(pkg.part(part)?)?;
        if d.descendants().any(|n| n.has_tag_name((NS,"f")) && n.attribute("t") == Some("dataTable")) {
            return Err(DltError::unsupported("row/column changes do not yet support data-table formulas"));
        }
    }
    expand_shared(pkg, target)?;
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
            if new != old { edits.push(xml::set_attribute(bytes, &view.range(), "sqref", &new)?); }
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
    for (path, bytes, headers) in tables {
        pkg.set_part(&path, bytes)?;
        for (address, text) in headers {
            let (row, col) = sheet::coordinate(&address)?;
            let bytes = sheet::set_cell(pkg, target, &address, row, col, &text)?;
            pkg.set_part(target, bytes)?;
            changed.insert(format!("{}!{address}", sheet_index + 1));
        }
    }
    let bytes = pkg.part(target)?; let doc = sheet::document(bytes)?; let mut edits = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation" | "hyperlink" | "autoFilter")) {
        let attr = if matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation") { "sqref" } else { "ref" };
        let old = n.attribute(attr).ok_or_else(|| invalid(format!("{} missing {attr}", n.tag_name().name())))?;
        let mut ranges = Vec::new();
        for range in old.split_whitespace() {
            if let Some(new) = shift_range(range, change)? {
                ranges.push(if n.has_tag_name((NS, "autoFilter")) { new } else { single_cell_range(new) });
            }
        }
        if ranges.is_empty() { edits.push(xml::remove_element(&n.range())); }
        else {
            let new = ranges.join(" ");
            if new != old { edits.push(xml::set_attribute(bytes, &n.range(), attr, &new)?); }
        }
    }
    if !edits.is_empty() { pkg.set_part(target, xml::apply_checked(bytes, edits)?)?; }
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
    for (i, part) in parts.iter().enumerate() {
        let bytes=pkg.part(part)?; let doc=sheet::document(bytes)?; let mut edits=Vec::new();
        for f in doc.descendants().filter(|n| n.has_tag_name((NS,"f"))) {
            if let Some(text)=f.text() {
                let updated=refshift::rewrite(text,Some(&sheet_names[i]),&sheet_names,change)?;
                if updated != text {
                    let address = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("formula has no cell address"))?;
                    changed.insert(format!("{}!{address}", i + 1));
                    edits.push(xml::set_text(bytes,&f.range(),&updated)?);
                }
            }
        }
        for f in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "formula" | "formula1" | "formula2")) {
            if let Some(text) = f.text() {
                let updated = refshift::rewrite(text, Some(&sheet_names[i]), &sheet_names, change)?;
                if updated != text { edits.push(xml::set_text(bytes, &f.range(), &updated)?); }
            }
        }
        if !edits.is_empty() { pkg.set_part(part,xml::apply_checked(bytes,edits)?)?; }
    }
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
    if insert && at > 0 && (!inherited.is_empty() || inherited_height.is_some() || inherited_width.is_some()) {
        for offset in 0..count {
            for &(r, c, index) in &inherited {
                let pos = if axis == Axis::Row { ((at + offset + 1) as i32, c) } else { (r, (at + offset + 1) as i32) };
                style::set_index(pkg, target, (pos, pos), index)?;
            }
            if let Some(height) = inherited_height {
                sheet::edit_dimensions(pkg, target, &OfficeEdit::RowHeight { row: at + offset, height })?;
            }
            if let Some(width) = inherited_width {
                sheet::edit_dimensions(pkg, target, &OfficeEdit::ColumnWidth { column: at + offset, width })?;
            }
        }
    }
    Ok(changed)
}
