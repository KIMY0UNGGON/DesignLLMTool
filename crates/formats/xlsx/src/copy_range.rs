use super::*;
use designllm_package::xml;
use ironcalc::base::cell::CellValue;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
type Pos = (i32, i32);
type Bounds = (Pos, Pos);
struct Cell {
    raw: Vec<u8>,
    style: String,
    formula: Option<(std::ops::Range<usize>, String)>,
}

fn address((row, col): Pos) -> String { format!("{}{row}", number_to_column(col).unwrap()) }
fn contains(bounds: Bounds, (row, col): Pos) -> bool {
    (bounds.0.0..=bounds.1.0).contains(&row) && (bounds.0.1..=bounds.1.1).contains(&col)
}
fn with_style(raw: &[u8], style: &str) -> DltResult<Vec<u8>> {
    xml::apply(raw, vec![xml::set_attribute(raw, &(0..raw.len()), "s", style)?])
}
fn blank(pos: Pos) -> Vec<u8> { format!("<c xmlns=\"{NS}\" r=\"{}\"/>", address(pos)).into_bytes() }
fn style_of(cell: Option<&Cell>) -> &str { cell.map_or("0", |c| &c.style) }

pub(super) fn apply(pkg: &mut Package, sheet_index: usize, from: &str, to: &str, mode: Option<CopyMode>) -> DltResult<BTreeSet<String>> {
    let source = style::target(&format!("1!{from}"))?.1;
    let mut target = style::target(&format!("1!{to}"))?.1;
    let height = source.1.0 - source.0.0 + 1;
    let width = source.1.1 - source.0.1 + 1;
    if target.0 == target.1 { target.1 = (target.0.0 + height - 1, target.0.1 + width - 1); }
    if target.1.0 > 1_048_576 || target.1.1 > 16_384 || i64::from(target.1.0-target.0.0+1) * i64::from(target.1.1-target.0.1+1) > 100_000 {
        return Err(invalid("destination range outside worksheet or exceeds 100000 cells"));
    }
    if target.1.0 - target.0.0 + 1 < height || target.1.1 - target.0.1 + 1 < width || (mode.is_none() && (target.1.0-target.0.0+1 != height || target.1.1-target.0.1+1 != width)) {
        return Err(invalid("destination range must fit the source; a move must have the same size"));
    }
    let parts = sheet::parts(pkg)?;
    let part = parts.get(sheet_index).ok_or_else(|| invalid("unknown worksheet"))?;
    let bytes = pkg.part(part)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some() { return Err(DltError::unsupported("worksheet is protected")); }
    if root.descendants().any(|n| n.is_element() && matches!(n.tag_name().name(), "hyperlink" | "conditionalFormatting")) {
        return Err(DltError::unsupported("copying or moving sheets with address-bound metadata is not supported"));
    }
    crate::metadata_guard::disjoint(pkg, part, &[source, target], mode.is_none())?;
    // Merges as Excel handles them: a merge inside the source moves or copies with its cells; a merge that only partly
    // covers the source is left out of a copy; a destination that partly covers a merge is refused. Paste values and
    // formats keep refusing any merge.
    let plain = matches!(mode, None | Some(CopyMode::All));
    let overlap = |a: Bounds, b: Bounds| a.0.0 <= b.1.0 && a.1.0 >= b.0.0 && a.0.1 <= b.1.1 && a.1.1 >= b.0.1;
    if let Some(tables) = sheet::child(root, "tableParts") {
        let paths = table_create::sheet_tables(pkg, part)?;
        if mode.is_none() || paths.len() != tables.children().filter(|n| n.has_tag_name((NS, "tablePart"))).count() {
            return Err(DltError::unsupported("cannot move cells on a sheet with tables or unresolved table references"));
        }
        for path in paths {
            let table = sheet::document(pkg.part(&path)?)?;
            let bounds = sheet::bounds(table.root_element().attribute("ref").ok_or_else(|| invalid("missing table range"))?)?;
            if overlap(source, bounds) || overlap(target, bounds) {
                return Err(DltError::unsupported("copying cells inside a table is not supported"));
            }
        }
    }
    let inside = |a: Bounds, b: Bounds| a.0.0 >= b.0.0 && a.1.0 <= b.1.0 && a.0.1 >= b.0.1 && a.1.1 <= b.1.1;
    let shift = (target.0.0 - source.0.0, target.0.1 - source.0.1);
    let mut removed: Vec<std::ops::Range<usize>> = Vec::new();
    let mut added: Vec<Bounds> = Vec::new();
    for merge in root.descendants().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
        let m = sheet::bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?)?;
        let (touches_source, touches_target) = (overlap(m, source), overlap(m, target));
        if !plain {
            if touches_source || touches_target { return Err(DltError::unsupported("pasting values or formats into or from merged cells is not supported")); }
            continue;
        }
        if touches_target && !inside(m, target) { return Err(DltError::unsupported("the destination partly covers a merged cell")); }
        if touches_source && inside(m, source) {
            if mode.is_none() && overlap(source, target) { return Err(DltError::unsupported("moving merged cells onto an overlapping range is not supported")); }
            added.push(((m.0.0 + shift.0, m.0.1 + shift.1), (m.1.0 + shift.0, m.1.1 + shift.1)));
            if mode.is_none() { removed.push(merge.range()); }
        } else if touches_source && mode.is_none() {
            return Err(DltError::unsupported("moving a part of a merged cell is not supported"));
        }
        if touches_target && inside(m, target) { removed.push(merge.range()); }
    }
    removed.sort_by_key(|r| r.start);
    removed.dedup_by_key(|r| r.start);
    let data = sheet::child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut cells = BTreeMap::new();
    let mut rows = BTreeMap::new();
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if rows.insert(index, row).is_some() { return Err(invalid("duplicate worksheet row")); }
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let pos = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?)?;
            let start = cell.range().start;
            let formula = sheet::child(cell, "f").map(|f| (f.range().start-start..f.range().end-start, f.text().unwrap_or("").to_owned()));
            let style: u32 = cell.attribute("s").unwrap_or("0").parse().map_err(invalid)?;
            let entry = Cell { raw: bytes[cell.range()].to_vec(), style: style.to_string(), formula };
            if pos.0 != index || cells.insert(pos, entry).is_some() { return Err(invalid("invalid or duplicate worksheet cell")); }
            if (contains(source, pos) || contains(target, pos)) && (cell.attribute("cm").is_some() || cell.attribute("vm").is_some() || sheet::child(cell, "f").is_some_and(|f| f.attributes().len() != 0)) {
                return Err(DltError::unsupported("copying cells with metadata or special formulas is not supported"));
            }
        }
    }
    // A source inside an AutoFilter range carries only its visible rows; they fill the destination from its first row on.
    let filter = sheet::child(root, "autoFilter").and_then(|f| f.attribute("ref")).and_then(|r| sheet::bounds(r).ok()).filter(|f| overlap(*f, source));
    let hidden: BTreeSet<i32> = root.descendants().filter(|n| n.has_tag_name((NS, "row")) && matches!(n.attribute("hidden"), Some("1" | "true")))
        .filter_map(|n| n.attribute("r")?.parse().ok()).collect();
    let source_rows: Vec<i32> = (source.0.0..=source.1.0)
        .filter(|row| !(filter.is_some_and(|f| (f.0.0..=f.1.0).contains(row)) && hidden.contains(row)))
        .collect();
    if source_rows.is_empty() { return Ok(BTreeSet::new()); }
    let last_row = if filter.is_some() { (target.0.0 + source_rows.len() as i32 - 1).min(target.1.0) } else { target.1.0 };
    let model = if mode == Some(CopyMode::Values) { Some(read_model(&pkg.encode()?)?) } else { None };
    let mut updates: BTreeMap<Pos, Option<Vec<u8>>> = BTreeMap::new();
    for row in target.0.0..=last_row {
        for col in target.0.1..=target.1.1 {
            let dest = (row, col);
            let src = (source_rows[(row - target.0.0) as usize % source_rows.len()], source.0.1 + (col-target.0.1)%width);
            let source_cell = cells.get(&src);
            let destination_cell = cells.get(&dest);
            let result = match mode {
                Some(CopyMode::Formats) => {
                    let original = destination_cell.map(|c| c.raw.clone()).unwrap_or_else(|| blank(dest));
                    Some(with_style(&original, style_of(source_cell))?)
                }
                Some(CopyMode::Values) => {
                    let style = style_of(destination_cell);
                    let model = model.as_ref().unwrap();
                    let value = model.get_cell_value_by_index(sheet_index as u32, src.0, src.1).map_err(invalid)?;
                    let (ty, body) = match value {
                        CellValue::Number(n) => ("n", format!("<v>{n}</v>")),
                        CellValue::Boolean(b) => ("b", format!("<v>{}</v>", u8::from(b))),
                        CellValue::String(s) if model.get_cell_type(sheet_index as u32, src.0, src.1).map_err(invalid)? == ironcalc::base::types::CellType::ErrorValue => ("e", format!("<v>{}</v>", xml::escape_text(&s)?)),
                        CellValue::String(s) => ("inlineStr", format!("<is><t xml:space=\"preserve\">{}</t></is>", xml::escape_text(&s)?)),
                        CellValue::None => ("n", String::new()),
                    };
                    Some(format!("<c xmlns=\"{NS}\" r=\"{}\" s=\"{style}\" t=\"{ty}\">{body}</c>", address(dest)).into_bytes())
                }
                _ => if let Some(cell) = source_cell {
                    let raw = &cell.raw;
                    let mut edits = vec![xml::set_attribute(raw, &(0..raw.len()), "r", &address(dest))?];
                    if mode.is_some() {
                        if let Some((range, text)) = &cell.formula {
                            let translated = refshift::translate(text, i64::from(row-src.0), i64::from(col-src.1))?;
                            edits.push(xml::set_text(raw, range, &translated)?);
                        }
                    }
                    Some(xml::apply(raw, edits)?)
                } else { None },
            };
            updates.insert(dest, result);
        }
    }
    if mode.is_none() {
        for row in source.0.0..=source.1.0 { for col in source.0.1..=source.1.1 {
            let pos = (row, col);
            if !contains(target, pos) { updates.insert(pos, None); }
        }}
    }
    let mut by_row: BTreeMap<i32, BTreeMap<i32, Vec<u8>>> = BTreeMap::new();
    let affected_rows: BTreeSet<_> = updates.keys().map(|p| p.0).collect();
    for (&(row,col), cell) in &cells { if affected_rows.contains(&row) { by_row.entry(row).or_default().insert(col, cell.raw.clone()); } }
    for (&(row,col), value) in &updates {
        let entries = by_row.entry(row).or_default();
        if let Some(raw) = value { entries.insert(col, raw.clone()); } else { entries.remove(&col); }
    }
    let mut edits = Vec::new();
    let mut new_rows: BTreeMap<Option<usize>, String> = BTreeMap::new();
    for (index, entries) in by_row {
        let fragments = entries.values().map(|raw| std::str::from_utf8(raw).map_err(invalid)).collect::<DltResult<String>>()?;
        if let Some(row) = rows.get(&index) {
            let first = row.children().find(|n| n.is_element()).map(|n| n.range().start);
            for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) { edits.push(xml::remove_element(&cell.range())); }
            if !fragments.is_empty() { edits.push(xml::insert_child(bytes, &row.range(), first, &fragments)?); }
        } else if !fragments.is_empty() {
            let before = rows.range(index..).next().map(|(_, row)| row.range().start);
            new_rows.entry(before).or_default().push_str(&format!("<row xmlns=\"{NS}\" r=\"{index}\">{fragments}</row>"));
        }
    }
    for (before, fragments) in new_rows { edits.push(xml::insert_child(bytes, &data.range(), before, &fragments)?); }
    if !removed.is_empty() || !added.is_empty() {
        let merges = sheet::child(root, "mergeCells");
        let count = merges.map_or(0, |m| m.children().filter(|n| n.has_tag_name((NS, "mergeCell"))).count());
        let kept = count as i64 + added.len() as i64 - removed.len() as i64;
        let fragments: String = added.iter().map(|b| format!(r#"<mergeCell xmlns="{NS}" ref="{}:{}"/>"#, address(b.0), address(b.1))).collect();
        match merges {
            Some(parent) if kept == 0 => edits.push(xml::remove_element(&parent.range())),
            Some(parent) => {
                for range in &removed { edits.push(xml::remove_element(range)); }
                if !fragments.is_empty() { edits.push(xml::insert_child(bytes, &parent.range(), None, &fragments)?); }
                edits.push(xml::set_attribute(bytes, &parent.range(), "count", &kept.to_string())?);
            }
            None => {
                let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
                edits.push(xml::insert_child(bytes, &root.range(), before, &format!(r#"<mergeCells xmlns="{NS}" count="{kept}">{fragments}</mergeCells>"#))?);
            }
        }
    }
    if let Some(dim) = sheet::child(root, "dimension") {
        let old = dim.attribute("ref").ok_or_else(|| invalid("missing dimension"))?;
        let (a,b) = old.split_once(':').unwrap_or((old,old));
        let (a,b) = (sheet::coordinate(a)?, sheet::coordinate(b)?);
        let range = format!("{}:{}", address((a.0.min(target.0.0), a.1.min(target.0.1))), address((b.0.max(target.1.0), b.1.max(target.1.1))));
        edits.push(xml::set_attribute(bytes, &dim.range(), "ref", &range)?);
    }
    pkg.set_part(part, xml::apply_checked(bytes, edits)?)?;
    let mut changed = BTreeSet::from([format!("{}!{from}", sheet_index+1), format!("{}!{}:{}", sheet_index+1, address(target.0), address(target.1))]);
    if mode.is_none() {
        let book = sheet::document(pkg.part("xl/workbook.xml")?)?;
        let names: Vec<String> = book.descendants().filter(|n| n.has_tag_name((NS,"sheet"))).map(|n| n.attribute("name").unwrap_or("").to_owned()).collect();
        let bounds = (((source.0.0-1) as u32,(source.0.1-1) as u32),((source.1.0-1) as u32,(source.1.1-1) as u32));
        let offset = (i64::from(target.0.0-source.0.0), i64::from(target.0.1-source.0.1));
        for (i, part) in parts.iter().enumerate() {
            let bytes = pkg.part(part)?; let doc = sheet::document(bytes)?; let mut edits = Vec::new();
            for f in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "f" | "formula" | "formula1" | "formula2")) {
                if f.has_tag_name((NS,"f")) && f.attributes().len() != 0 { return Err(DltError::unsupported("moving with shared or array formulas is not supported")); }
                let text = f.text().unwrap_or("");
                let updated = refshift::move_references(text, Some(&names[i]), &names, &names[sheet_index], bounds, offset)?;
                if updated != text {
                    if f.has_tag_name((NS,"f")) {
                        let addr = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("formula has no address"))?;
                        changed.insert(format!("{}!{addr}", i+1));
                    } else { changed.insert((i+1).to_string()); }
                    edits.push(xml::set_text(bytes, &f.range(), &updated)?);
                }
            }
            if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(bytes, edits)?)?; }
        }
    }
    Ok(changed)
}
