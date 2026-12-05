//! Insert and delete cells with a shift (Excel's Insert and Delete dialogs for cells).
//! Only the cells of the block move. Row heights and column widths stay. Formulas, defined names,
//! charts, merged ranges, and conditional-format and validation ranges follow the moved cells.
//!
//! Reference rules follow Excel 16 (x1f_exp): a single-cell reference follows its cell, or becomes
//! `#REF!` when its cell is deleted. A range follows its endpoints when the block covers the range
//! across the shift direction. A range that only partly meets the block is left as it is on insert;
//! on delete, a range that is partly cut is refused.

use super::*;
use designllm_package::xml::{self, Splice};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const BOOK: &str = "xl/workbook.xml";
const LAST_ROW: u32 = 1_048_575;
const LAST_COLUMN: u32 = 16_383;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op { InsertRight, InsertDown, DeleteLeft, DeleteUp }

/// Zero-based inclusive rectangle: (top, left, bottom, right).
pub(super) type Rect = (u32, u32, u32, u32);

/// The block that is inserted or deleted, zero-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Band { pub op: Op, pub block: Rect }

fn address(row: u32, column: u32) -> DltResult<String> {
    Ok(format!("{}{}", number_to_column((column + 1) as i32).ok_or_else(|| invalid("invalid column"))?, row + 1))
}

fn zero_based(addr: &str) -> DltResult<(u32, u32)> {
    let (r, c) = sheet::coordinate(addr)?;
    if r < 1 || c < 1 { return Err(invalid("invalid cell address")); }
    Ok(((r - 1) as u32, (c - 1) as u32))
}

impl Band {
    /// The block is the given A1 range. `shift` is the direction the cells move.
    pub(super) fn new(range: &str, op: Op) -> DltResult<Self> {
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        let (r1, c1) = zero_based(a)?;
        let (r2, c2) = zero_based(b)?;
        let block = (r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2));
        if block.2 > LAST_ROW || block.3 > LAST_COLUMN {
            return Err(invalid("cell range is outside the worksheet"));
        }
        Ok(Self { op, block })
    }

    fn width(&self) -> u32 { self.block.3 - self.block.1 + 1 }
    fn height(&self) -> u32 { self.block.2 - self.block.0 + 1 }
    fn along_columns(&self) -> bool { matches!(self.op, Op::InsertRight | Op::DeleteLeft) }
    fn inserting(&self) -> bool { matches!(self.op, Op::InsertRight | Op::InsertDown) }
    fn in_block(&self, row: u32, column: u32) -> bool {
        (self.block.0..=self.block.2).contains(&row) && (self.block.1..=self.block.3).contains(&column)
    }

    /// Where the cell at (row, column) goes. `None` when the cell is deleted.
    pub(super) fn point(&self, row: u32, column: u32) -> Option<(u32, u32)> {
        let (top, left, bottom, right) = self.block;
        let (w, h) = (self.width(), self.height());
        match self.op {
            Op::InsertRight => Some(if (top..=bottom).contains(&row) && column >= left { (row, column + w) } else { (row, column) }),
            Op::InsertDown => Some(if (left..=right).contains(&column) && row >= top { (row + h, column) } else { (row, column) }),
            Op::DeleteLeft => {
                if !(top..=bottom).contains(&row) { return Some((row, column)); }
                if self.in_block(row, column) { None } else if column > right { Some((row, column - w)) } else { Some((row, column)) }
            }
            Op::DeleteUp => {
                if !(left..=right).contains(&column) { return Some((row, column)); }
                if self.in_block(row, column) { None } else if row > bottom { Some((row - h, column)) } else { Some((row, column)) }
            }
        }
    }

    /// Maps a range's rectangle (top, left, bottom, right). `None` when the whole range is deleted.
    pub(super) fn rect(&self, rect: Rect) -> DltResult<Option<Rect>> {
        let (top, left, bottom, right) = rect;
        let (shift, cross) = if self.along_columns() { ((left, right), (top, bottom)) } else { ((top, bottom), (left, right)) };
        let (block_shift, block_cross) = if self.along_columns() {
            ((self.block.1, self.block.3), (self.block.0, self.block.2))
        } else {
            ((self.block.0, self.block.2), (self.block.1, self.block.3))
        };
        let n = i64::from(if self.along_columns() { self.width() } else { self.height() });
        let cross_inside = block_cross.0 <= cross.0 && cross.1 <= block_cross.1;
        let cross_meets = cross.0 <= block_cross.1 && block_cross.0 <= cross.1;
        let (s, x): ((i64, i64), (i64, i64)) = if self.inserting() {
            if !cross_inside { return Ok(Some(rect)); }
            let moved = |e: u32| if e >= block_shift.0 { i64::from(e) + n } else { i64::from(e) };
            ((moved(shift.0), moved(shift.1)), (i64::from(cross.0), i64::from(cross.1)))
        } else if cross_inside {
            // The deleted block covers the whole cross span: the shift-axis endpoints follow the cells.
            let start = if (block_shift.0..=block_shift.1).contains(&shift.0) { i64::from(block_shift.0) }
                else if shift.0 > block_shift.1 { i64::from(shift.0) - n } else { i64::from(shift.0) };
            let end = if (block_shift.0..=block_shift.1).contains(&shift.1) { i64::from(block_shift.0) - 1 }
                else if shift.1 > block_shift.1 { i64::from(shift.1) - n } else { i64::from(shift.1) };
            ((start, end), (i64::from(cross.0), i64::from(cross.1)))
        } else if shift.0 >= block_shift.0 && shift.1 <= block_shift.1 && cross_meets {
            // The range sits inside the deleted shift span and only its cross ends meet the block.
            let start = if (block_cross.0..=block_cross.1).contains(&cross.0) { i64::from(block_cross.1) + 1 } else { i64::from(cross.0) };
            let end = if (block_cross.0..=block_cross.1).contains(&cross.1) { i64::from(block_cross.0) - 1 } else { i64::from(cross.1) };
            ((i64::from(shift.0), i64::from(shift.1)), (start, end))
        } else if cross_meets && shift.1 >= block_shift.0 {
            return Err(DltError::unsupported("cell delete would cut through a reference; delete the whole block the reference covers"));
        } else {
            return Ok(Some(rect));
        };
        if s.0 > s.1 || x.0 > x.1 || s.0 < 0 || x.0 < 0 { return Ok(None); }
        let to = |v: i64| u32::try_from(v).map_err(|_| DltError::unsupported("reference moves outside the worksheet"));
        Ok(Some(if self.along_columns() {
            (to(x.0)?, to(s.0)?, to(x.1)?, to(s.1)?)
        } else {
            (to(s.0)?, to(x.0)?, to(s.1)?, to(x.1)?)
        }))
    }

    /// Rectangles of cells that move (with their shift) and cells that are deleted.
    fn regions(&self) -> (Rect, (i64, i64), Option<Rect>) {
        let (top, left, bottom, right) = self.block;
        let (w, h) = (i64::from(self.width()), i64::from(self.height()));
        match self.op {
            Op::InsertRight => ((top, left, bottom, LAST_COLUMN), (0, w), None),
            Op::InsertDown => ((top, left, LAST_ROW, right), (h, 0), None),
            Op::DeleteLeft => ((top, right + 1, bottom, LAST_COLUMN), (0, -w), Some(self.block)),
            Op::DeleteUp => ((bottom + 1, left, LAST_ROW, right), (-h, 0), Some(self.block)),
        }
    }

    /// Merged ranges cannot be split: a merge must move or be deleted as a whole.
    fn merged(&self, rect: Rect) -> DltResult<Option<Rect>> {
        let (moved, (dr, dc), deleted) = self.regions();
        let inside = |outer: Rect| rect.0 >= outer.0 && rect.1 >= outer.1 && rect.2 <= outer.2 && rect.3 <= outer.3;
        let meets = |outer: Rect| !(rect.2 < outer.0 || rect.0 > outer.2 || rect.3 < outer.1 || rect.1 > outer.3);
        if deleted.is_some_and(inside) { return Ok(None); }
        if inside(moved) {
            let shifted = |v: u32, d: i64| u32::try_from(i64::from(v) + d).map_err(|_| DltError::unsupported("merged range moves outside the worksheet"));
            return Ok(Some((shifted(rect.0, dr)?, shifted(rect.1, dc)?, shifted(rect.2, dr)?, shifted(rect.3, dc)?)));
        }
        if meets(moved) || deleted.is_some_and(meets) {
            return Err(DltError::unsupported("cell insert or delete would split a merged range"));
        }
        Ok(Some(rect))
    }

    /// Whether a rectangle touches the cells that move or are deleted.
    fn touches(&self, rect: Rect) -> bool {
        let (moved, _, deleted) = self.regions();
        let meets = |outer: Rect| !(rect.2 < outer.0 || rect.0 > outer.2 || rect.3 < outer.1 || rect.1 > outer.3);
        meets(moved) || deleted.is_some_and(meets)
    }
}

/// Rewrites every reference of `formula` for the band. `target` is the sheet the block is in.
pub(super) fn rewrite_formula(formula: &str, formula_sheet: Option<&str>, sheets: &[String], target: &str, band: &Band) -> DltResult<String> {
    refshift::rewrite_band(formula, formula_sheet, sheets, target, band)
}

/// Parses a range attribute such as `sqref` (space-separated) and maps every range.
fn map_sqref(value: &str, band: &Band) -> DltResult<Option<String>> {
    let mut out = Vec::new();
    for part in value.split_whitespace() {
        let (a, b) = part.split_once(':').unwrap_or((part, part));
        let (r1, c1) = zero_based(a)?;
        let (r2, c2) = zero_based(b)?;
        let rect = (r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2));
        if let Some((t, l, b2, r)) = band.rect(rect)? {
            out.push(if (t, l) == (b2, r) { address(t, l)? } else { format!("{}:{}", address(t, l)?, address(b2, r)?) });
        }
    }
    Ok(if out.is_empty() { None } else { Some(out.join(" ")) })
}

fn attr_u32(node: roxmltree::Node<'_, '_>, attr: &str) -> DltResult<u32> {
    node.attribute(attr).ok_or_else(|| invalid(format!("missing {attr}")))?.parse().map_err(invalid)
}

fn rect_of(reference: &str) -> DltResult<Rect> {
    let (a, b) = reference.split_once(':').unwrap_or((reference, reference));
    let (r1, c1) = zero_based(a)?;
    let (r2, c2) = zero_based(b)?;
    Ok((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
}

/// Moves the cells of the target sheet and rewrites the sheet's own references.
pub(super) fn apply(pkg: &mut Package, sheet_index: usize, band: Band) -> DltResult<BTreeSet<String>> {
    let parts = sheet::parts(pkg)?;
    let sheet_names = structural::names(pkg)?;
    let target_name = sheet_names.get(sheet_index).ok_or_else(|| invalid("unknown worksheet"))?.clone();
    let target = parts[sheet_index].clone();
    let mut changed = BTreeSet::new();

    // Refuse what cannot be moved safely before any part is changed.
    {
        let bytes = pkg.part(&target)?;
        let doc = sheet::document(bytes)?;
        for n in doc.descendants().filter(|n| n.is_element()) {
            if matches!(n.tag_name().name(), "sheetProtection" | "rowBreaks" | "colBreaks" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "oleObjects" | "controls" | "pivotTableParts") {
                return Err(DltError::unsupported(format!("cell insert or delete does not yet support worksheet {}", n.tag_name().name())));
            }
        }
        for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("array")) {
            let range = f.attribute("ref").ok_or_else(|| invalid("array formula missing range"))?;
            if band.touches(rect_of(range)?) { return Err(DltError::unsupported("cell insert or delete cuts through an array formula")); }
        }
    }
    for part in &parts {
        let doc = sheet::document(pkg.part(part)?)?;
        if doc.descendants().any(|n| n.has_tag_name((NS, "f")) && n.attribute("t") == Some("dataTable")) {
            return Err(DltError::unsupported("cell insert or delete does not yet support data-table formulas"));
        }
    }
    let rel_path = opc::rels_part_for(&target);
    if pkg.has_part(&rel_path) {
        for rel in opc::parse_rels(pkg.part(&rel_path)?)?.iter().filter(|r| r.rel_type == format!("{}/table", opc::NS_OFFICE_RELATIONSHIPS) && !r.external) {
            let path = opc::resolve_target(&target, &rel.target)?;
            let doc = sheet::document(pkg.part(&path)?)?;
            let table_ref = doc.root_element().attribute("ref").ok_or_else(|| invalid("table missing range"))?;
            if band.touches(rect_of(table_ref)?) {
                return Err(DltError::unsupported("cell insert or delete does not yet support cells inside a table"));
            }
        }
    }

    structural::expand_shared(pkg, &target)?;

    // Formulas, names, and charts name cells by address, so they are rewritten before the cells move.
    for (i, part) in parts.iter().enumerate() {
        let bytes = pkg.part(part)?.to_vec();
        let doc = sheet::document(&bytes)?;
        let mut edits = Vec::new();
        for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f"))) {
            if let Some(text) = f.text() {
                let updated = rewrite_formula(text, Some(&sheet_names[i]), &sheet_names, &target_name, &band)?;
                if updated != text {
                    let address = f.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("formula has no cell address"))?;
                    changed.insert(format!("{}!{address}", i + 1));
                    edits.push(xml::set_text(&bytes, &f.range(), &updated)?);
                }
            }
        }
        for f in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "formula" | "formula1" | "formula2")) {
            if let Some(text) = f.text() {
                let updated = rewrite_formula(text, Some(&sheet_names[i]), &sheet_names, &target_name, &band)?;
                if updated != text { edits.push(xml::set_text(&bytes, &f.range(), &updated)?); }
            }
        }
        if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(&bytes, edits)?)?; }
    }
    for path in pkg.names().into_iter().filter(|p| p.starts_with("xl/tables/") && p.ends_with(".xml")).collect::<Vec<_>>() {
        let doc = sheet::document(pkg.part(&path)?)?;
        for n in doc.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "calculatedColumnFormula" | "totalsRowFormula")) {
            let text = n.text().unwrap_or("");
            if rewrite_formula(text, None, &sheet_names, &target_name, &band)? != text {
                return Err(DltError::unsupported("cell insert or delete does not yet support table formulas that reference the changed sheet"));
            }
        }
    }
    let bytes = pkg.part(BOOK)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let mut edits = Vec::new();
    for n in doc.descendants().filter(|n| n.has_tag_name((NS, "definedName"))) {
        if let Some(text) = n.text() {
            let context = match n.attribute("localSheetId") {
                Some(id) => Some(sheet_names.get(id.parse::<usize>().map_err(invalid)?).ok_or_else(|| invalid("invalid defined name sheet"))?.as_str()),
                None => None,
            };
            let updated = refshift::rewrite_band(text, context, &sheet_names, &target_name, &band)?;
            if context.is_none() && refshift::rewrite_band(text, Some(&target_name), &sheet_names, &target_name, &band)? != updated {
                return Err(DltError::unsupported("cell insert or delete does not yet support unqualified workbook-scoped defined names"));
            }
            if updated != text { edits.push(xml::set_text(&bytes, &n.range(), &updated)?); }
        }
    }
    if !edits.is_empty() { pkg.set_part(BOOK, xml::apply_checked(&bytes, edits)?)?; }
    let chart_paths: Vec<String> = pkg.names().into_iter().filter(|p| p.starts_with("xl/charts/") && p.ends_with(".xml")).collect();
    for path in chart_paths {
        let bytes = pkg.part(&path)?.to_vec();
        let doc = sheet::document(&bytes)?;
        let mut edits = Vec::new();
        for f in doc.descendants().filter(|n| n.has_tag_name(("http://schemas.openxmlformats.org/drawingml/2006/chart", "f"))) {
            if let Some(text) = f.text() {
                let updated = refshift::rewrite_band(text, None, &sheet_names, &target_name, &band)?;
                if updated != text { edits.push(xml::set_text(&bytes, &f.range(), &updated)?); }
            }
        }
        if !edits.is_empty() { pkg.set_part(&path, xml::apply_checked(&bytes, edits)?)?; }
    }

    move_cells(pkg, &target, sheet_index, &band, &mut changed)?;
    update_ranges(pkg, &target, sheet_index, &band, &mut changed)?;
    Ok(changed)
}

/// Re-keys the cells of `target` and rebuilds `sheetData` in row and column order.
/// Row start tags stay with their row numbers, because row heights do not move with the cells.
fn move_cells(pkg: &mut Package, target: &str, sheet_index: usize, band: &Band, changed: &mut BTreeSet<String>) -> DltResult<()> {
    let bytes = pkg.part(target)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let data = sheet::child(doc.root_element(), "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut starts: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut keep: BTreeSet<u32> = BTreeSet::new();
    let mut cells: BTreeMap<u32, Vec<(u32, Vec<u8>)>> = BTreeMap::new();
    let mut styles: BTreeMap<(u32, u32), String> = BTreeMap::new();
    let mut plain: BTreeMap<String, usize> = BTreeMap::new();
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let number = attr_u32(row, "r")?;
        let tag_end = xml::start_tag_end(&bytes, row.range().start)?;
        starts.insert(number, bytes[row.range().start..tag_end].to_vec());
        if row.attributes().any(|a| a.name() != "r" && a.name() != "spans") { keep.insert(number); }
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let reference = cell.attribute("r").ok_or_else(|| DltError::unsupported("implicit cell references are not editable"))?;
            let (r, c) = zero_based(reference)?;
            let element = &bytes[cell.range()];
            if let Some(style) = cell.attribute("s").filter(|s| *s != "0") { styles.insert((r, c), style.to_string()); }
            match band.point(r, c) {
                None => { changed.insert(format!("{}!{reference}", sheet_index + 1)); }
                Some((nr, nc)) if (nr, nc) == (r, c) => cells.entry(nr + 1).or_default().push((nc + 1, element.to_vec())),
                Some((nr, nc)) => {
                    if nr > LAST_ROW || nc > LAST_COLUMN { return Err(DltError::unsupported("cells would move past the last row or column")); }
                    let moved_to = address(nr, nc)?;
                    changed.insert(format!("{}!{reference}", sheet_index + 1));
                    changed.insert(format!("{}!{moved_to}", sheet_index + 1));
                    let relocated = xml::apply(element, vec![xml::set_attribute(element, &(0..element.len()), "r", &moved_to)?])?;
                    cells.entry(nr + 1).or_default().push((nc + 1, relocated));
                }
            }
        }
    }
    // Inserted cells take the format of the cell they open against: the cell above for an insert down,
    // the cell to the left for an insert right. Neither neighbour moves, so its recorded style is current.
    if matches!(band.op, Op::InsertDown | Op::InsertRight) {
        let (top, left, bottom, right) = band.block;
        for r in top..=bottom {
            for c in left..=right {
                let source = match band.op {
                    Op::InsertDown => top.checked_sub(1).map(|row| (row, c)),
                    _ => left.checked_sub(1).map(|column| (r, column)),
                };
                let Some(style) = source.and_then(|key| styles.get(&key)).cloned() else { continue };
                if cells.get(&(r + 1)).is_some_and(|list| list.iter().any(|(column, _)| *column == c + 1)) { continue; }
                let index = match plain.get(&style) {
                    Some(index) => *index,
                    None => {
                        let index = style::without_borders(pkg, style.parse::<usize>().map_err(invalid)?)?;
                        plain.insert(style.clone(), index);
                        index
                    }
                };
                let reference = address(r, c)?;
                cells.entry(r + 1).or_default().push((c + 1, format!("<c r=\"{reference}\" s=\"{index}\"/>").into_bytes()));
                changed.insert(format!("{}!{reference}", sheet_index + 1));
            }
        }
    }
    let numbers: BTreeSet<u32> = starts.keys().copied().chain(cells.keys().copied()).collect();
    let mut body = Vec::new();
    for number in numbers {
        let mut list = cells.remove(&number).unwrap_or_default();
        if list.is_empty() && !keep.contains(&number) { continue; }
        list.sort_by_key(|(column, _)| *column);
        let mut tag = starts.get(&number).cloned().unwrap_or_else(|| format!("<row r=\"{number}\">").into_bytes());
        if !list.is_empty() {
            if let Some(first) = list.first().map(|(c, _)| *c) {
                let last = list.last().map(|(c, _)| *c).unwrap_or(first);
                if attr_present(&tag, "spans") {
                    let spans = format!("{first}:{last}");
                    tag = xml::apply(&tag, vec![xml::set_attribute(&tag, &(0..tag.len()), "spans", &spans)?])?;
                }
            }
        }
        let closed = tag.ends_with(b"/>");
        if list.is_empty() {
            body.extend_from_slice(&tag);
            if !closed { body.extend_from_slice(b"</row>"); }
            continue;
        }
        if closed { tag.truncate(tag.len() - 2); tag.push(b'>'); }
        body.extend_from_slice(&tag);
        for (_, element) in &list { body.extend_from_slice(element); }
        body.extend_from_slice(b"</row>");
    }
    let open = bytes[data.range().start..xml::start_tag_end(&bytes, data.range().start)?].to_vec();
    let mut element = if open.ends_with(b"/>") { let mut o = open[..open.len() - 2].to_vec(); o.push(b'>'); o } else { open };
    element.extend_from_slice(&body);
    element.extend_from_slice(b"</sheetData>");
    let updated = xml::apply_checked(&bytes, vec![Splice { range: data.range(), replacement: element }])?;
    pkg.set_part(target, updated)
}

fn attr_present(tag: &[u8], name: &str) -> bool {
    let text = String::from_utf8_lossy(tag);
    text.split_whitespace().any(|part| part.split('=').next().is_some_and(|key| key == name))
}

/// Maps merged ranges, conditional-format and validation ranges, hyperlinks, filters, and the dimension.
fn update_ranges(pkg: &mut Package, target: &str, sheet_index: usize, band: &Band, changed: &mut BTreeSet<String>) -> DltResult<()> {
    let bytes = pkg.part(target)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let mut edits = Vec::new();
    if let Some(parent) = doc.descendants().find(|n| n.has_tag_name((NS, "mergeCells"))) {
        let mut retained = 0usize;
        let mut merge_edits = Vec::new();
        for merge in parent.children().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
            let reference = merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?;
            let rect = rect_of(reference)?;
            match band.merged(rect)? {
                None => { merge_edits.push(xml::remove_element(&merge.range())); changed.insert(format!("{}!{reference}", sheet_index + 1)); }
                Some(moved) => {
                    retained += 1;
                    if moved != rect {
                        let text = if moved.0 == moved.2 && moved.1 == moved.3 { address(moved.0, moved.1)? } else { format!("{}:{}", address(moved.0, moved.1)?, address(moved.2, moved.3)?) };
                        merge_edits.push(xml::set_attribute(&bytes, &merge.range(), "ref", &text)?);
                        changed.insert(format!("{}!{text}", sheet_index + 1));
                    }
                }
            }
        }
        if retained == 0 { edits.push(xml::remove_element(&parent.range())); }
        else {
            edits.extend(merge_edits);
            if parent.attribute("count").is_some() { edits.push(xml::set_attribute(&bytes, &parent.range(), "count", &retained.to_string())?); }
        }
    }
    for n in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS) && matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation" | "hyperlink" | "autoFilter")) {
        let attr = if matches!(n.tag_name().name(), "conditionalFormatting" | "dataValidation") { "sqref" } else { "ref" };
        let old = n.attribute(attr).ok_or_else(|| invalid(format!("{} missing {attr}", n.tag_name().name())))?;
        match map_sqref(old, band)? {
            None => edits.push(xml::remove_element(&n.range())),
            Some(new) if new != old => edits.push(xml::set_attribute(&bytes, &n.range(), attr, &new)?),
            Some(_) => {}
        }
    }
    for container in doc.descendants().filter(|n| n.has_tag_name((NS, "dataValidations")) || n.has_tag_name((NS, "hyperlinks"))) {
        let remaining = container.children().filter(|c| c.is_element() && !edits.iter().any(|e| matches!(e, Splice { range, .. } if *range == c.range()))).count();
        if remaining == 0 { edits.push(xml::remove_element(&container.range())); }
        else if container.has_tag_name((NS, "dataValidations")) && container.attribute("count").is_some() {
            edits.push(xml::set_attribute(&bytes, &container.range(), "count", &remaining.to_string())?);
        }
    }
    let bytes_after = if edits.is_empty() { bytes.clone() } else { xml::apply_checked(&bytes, edits)? };
    pkg.set_part(target, bytes_after)?;
    refresh_dimension(pkg, target)
}

fn refresh_dimension(pkg: &mut Package, target: &str) -> DltResult<()> {
    let bytes = pkg.part(target)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let Some(dim) = doc.descendants().find(|n| n.has_tag_name((NS, "dimension"))) else { return Ok(()) };
    let mut bounds: Option<Rect> = None;
    for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
        if let Some(reference) = cell.attribute("r") {
            let (r, c) = zero_based(reference)?;
            bounds = Some(match bounds {
                None => (r, c, r, c),
                Some((t, l, b, rt)) => (t.min(r), l.min(c), b.max(r), rt.max(c)),
            });
        }
    }
    let text = match bounds {
        None => "A1".to_string(),
        Some((t, l, b, r)) => if (t, l) == (b, r) { address(t, l)? } else { format!("{}:{}", address(t, l)?, address(b, r)?) },
    };
    if dim.attribute("ref") != Some(text.as_str()) {
        let updated = xml::apply_checked(&bytes, vec![xml::set_attribute(&bytes, &dim.range(), "ref", &text)?])?;
        pkg.set_part(target, updated)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(op: Op, range: &str) -> Band { Band::new(range, op).unwrap() }
    fn cell(addr: &str) -> (u32, u32) { zero_based(addr).unwrap() }

    #[test]
    fn insert_down_moves_cells_and_range_ends_like_excel() {
        // x1f_exp I1: insert down over B2:B3.
        let b = band(Op::InsertDown, "B2:B3");
        assert_eq!(b.point(cell("B2").0, cell("B2").1), Some(cell("B4")));
        assert_eq!(b.point(cell("B5").0, cell("B5").1), Some(cell("B7")));
        assert_eq!(b.point(cell("C2").0, cell("C2").1), Some(cell("C2")));
        assert_eq!(b.rect(rect_of("B1:B5").unwrap()).unwrap(), Some(rect_of("B1:B7").unwrap()));
        assert_eq!(b.rect(rect_of("B1:B2").unwrap()).unwrap(), Some(rect_of("B1:B4").unwrap()));
    }

    #[test]
    fn insert_right_leaves_a_range_that_only_meets_the_block() {
        // x1f_exp I2: insert right over B2:C2. A single cell follows, a range that spans other rows stays.
        let b = band(Op::InsertRight, "B2:C2");
        assert_eq!(b.point(cell("B2").0, cell("B2").1), Some(cell("D2")));
        assert_eq!(b.point(cell("C2").0, cell("C2").1), Some(cell("E2")));
        assert_eq!(b.rect(rect_of("B1:B2").unwrap()).unwrap(), Some(rect_of("B1:B2").unwrap()));
        assert_eq!(b.rect(rect_of("B1:B5").unwrap()).unwrap(), Some(rect_of("B1:B5").unwrap()));
    }

    #[test]
    fn delete_up_shrinks_ranges_and_refuses_single_deleted_cells() {
        // x1f_exp I3: delete up over B2:B3.
        let b = band(Op::DeleteUp, "B2:B3");
        assert_eq!(b.point(cell("B2").0, cell("B2").1), None);
        assert_eq!(b.point(cell("B4").0, cell("B4").1), Some(cell("B2")));
        assert_eq!(b.rect(rect_of("B1:B5").unwrap()).unwrap(), Some(rect_of("B1:B3").unwrap()));
        assert_eq!(b.rect(rect_of("B1:B2").unwrap()).unwrap(), Some(rect_of("B1:B1").unwrap()));
        assert_eq!(b.rect(rect_of("B2:B3").unwrap()).unwrap(), None);
    }

    #[test]
    fn delete_left_keeps_a_range_that_has_a_hole_and_shrinks_one_cut_at_its_end() {
        // x1f_exp I4: delete left over B2:C2.
        let b = band(Op::DeleteLeft, "B2:C2");
        assert_eq!(b.point(cell("B2").0, cell("B2").1), None);
        assert_eq!(b.point(cell("E2").0, cell("E2").1), Some(cell("C2")));
        assert_eq!(b.point(cell("B3").0, cell("B3").1), Some(cell("B3")));
        assert_eq!(b.rect(rect_of("B1:B5").unwrap()).unwrap(), Some(rect_of("B1:B5").unwrap()));
        assert_eq!(b.rect(rect_of("B1:B2").unwrap()).unwrap(), Some(rect_of("B1:B1").unwrap()));
    }

    #[test]
    fn merged_range_inside_the_moved_region_moves_and_a_cut_one_is_refused() {
        let b = band(Op::InsertDown, "B2:B3");
        assert_eq!(b.merged(rect_of("C5:D6").unwrap()).unwrap(), Some(rect_of("C5:D6").unwrap()));
        assert_eq!(b.merged(rect_of("B5:B6").unwrap()).unwrap(), Some(rect_of("B7:B8").unwrap()));
        assert!(b.merged(rect_of("A1:B2").unwrap()).is_err());
    }
}
