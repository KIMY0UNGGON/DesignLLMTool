//! Edits live DrawingML objects in their source parts. The regular slide writer keeps those parts and frames.
use super::*;
use designllm_contracts::{ChartField, OfficeCell, OfficeEdit, OfficeObject, OfficeObjectBody};
use designllm_package::{
    opc,
    xml::{self, Splice},
};
use designllm_pptx::ns::{NS_A, NS_P, NS_R};
use roxmltree::{Document, Node as XmlNode};
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
mod preview;
pub(super) use preview::layout;
type El<'a> = XmlNode<'a, 'a>;
fn doc(bytes: &[u8]) -> DltResult<Document<'_>> {
    Document::parse(std::str::from_utf8(bytes).map_err(|e| DltError::invalid(e.to_string()))?)
        .map_err(|e| DltError::invalid(e.to_string()))
}
fn children<'a>(n: El<'a>, ns: &'static str, tag: &'static str) -> impl Iterator<Item = El<'a>> {
    n.children().filter(move |n| n.has_tag_name((ns, tag)))
}
fn child<'a>(n: El<'a>, ns: &'static str, tag: &'static str) -> Option<El<'a>> {
    children(n, ns, tag).next()
}
fn unsupported(s: &str) -> DltError {
    DltError::unsupported(s)
}
fn rel(pkg: &Package, owner: &str, id: &str, ty: &str) -> DltResult<String> {
    let rels = opc::parse_rels(pkg.part(&opc::rels_part_for(owner))?)?;
    let r = rels
        .iter()
        .find(|r| r.id == id && !r.external && r.rel_type == format!("{NS_R}/{ty}"))
        .ok_or_else(|| unsupported("the object refers to external or unavailable data"))?;
    opc::resolve_target(owner, &r.target)
}
fn frames<'a>(doc: &'a Document<'a>) -> impl Iterator<Item = (El<'a>, El<'a>)> {
    doc.descendants().filter(|n| n.has_tag_name((NS_P, "graphicFrame"))).filter_map(|f| {
        let nv = child(child(f, NS_P, "nvGraphicFramePr")?, NS_P, "cNvPr")?;
        Some((f, nv))
    })
}
fn frame_body<'a>(frame: El<'a>) -> Option<El<'a>> {
    child(child(frame, NS_A, "graphic")?, NS_A, "graphicData")?.children().find(XmlNode::is_element)
}
fn val(n: El, attr: &str) -> u32 {
    n.attribute(attr).and_then(|v| v.parse().ok()).unwrap_or(1)
}
fn covered(n: El) -> bool {
    ["hMerge", "vMerge"].iter().any(|a| matches!(n.attribute(*a), Some("1" | "true")))
}
fn para_text(p: El) -> String {
    p.descendants()
        .filter_map(|n| {
            if n.has_tag_name((NS_A, "t")) {
                n.text()
            } else if n.has_tag_name((NS_A, "br")) {
                Some("\n")
            } else {
                None
            }
        })
        .collect()
}
fn grid<'a>(table: El<'a>) -> DltResult<Vec<Vec<El<'a>>>> {
    let rows: Vec<Vec<_>> = children(table, NS_A, "tr").map(|r| children(r, NS_A, "tc").collect()).collect();
    let width = child(table, NS_A, "tblGrid").map(|g| children(g, NS_A, "gridCol").count()).unwrap_or(0);
    if width == 0 || rows.is_empty() || rows.iter().any(|r| r.len() != width) {
        return Err(unsupported("inconsistent DrawingML table grid"));
    }
    Ok(rows)
}
fn cell_text(tc: El) -> String {
    child(tc, NS_A, "txBody")
        .map(|body| children(body, NS_A, "p").map(para_text).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}
fn table_model(tbl: El) -> DltResult<OfficeObjectBody> {
    let rows = grid(tbl)?;
    let mut cells = vec![];
    for (r, row) in rows.iter().enumerate() {
        for (c, tc) in row.iter().enumerate().filter(|(_, tc)| !covered(**tc)) {
            let text = cell_text(*tc);
            cells.push(OfficeCell {
                row: r as u32,
                column: c as u32,
                row_span: val(*tc, "rowSpan"),
                column_span: val(*tc, "gridSpan"),
                text,
            });
        }
    }
    Ok(OfficeObjectBody::Table { rows: rows.len() as u32, columns: rows[0].len() as u32, cells, merge: true })
}

pub(super) fn table_texts(bytes: &[u8], out: &mut Vec<String>) -> DltResult<()> {
    let slide = doc(bytes)?;
    for table in frames(&slide).filter_map(|(frame, _)| frame_body(frame)).filter(|n| n.has_tag_name((NS_A, "tbl"))) {
        // PowerPoint's Cell(r,c) returns the anchor's text at each coordinate in a merge.
        let mut above: Vec<Option<usize>> = Vec::new();
        let mut remaining = designllm_package::Limits::default().max_entry_bytes;
        for row in grid(table)? {
            above.resize(row.len(), None);
            for (col, tc) in row.into_iter().enumerate() {
                let index = if matches!(tc.attribute("vMerge"), Some("1" | "true")) {
                    above[col]
                } else if covered(tc) {
                    col.checked_sub(1).and_then(|left| above[left])
                } else {
                    None
                };
                let text = match index {
                    Some(i) => out[i].clone(),
                    None if covered(tc) => return Err(unsupported("table cell has no merge anchor")),
                    None => cell_text(tc),
                };
                remaining = remaining.checked_sub(text.len() as u64).ok_or_else(|| unsupported("table text exceeds the part limit"))?;
                above[col] = Some(out.len());
                out.push(text);
            }
        }
    }
    out.retain(|text| !text.is_empty());
    Ok(())
}

struct Point<'a> {
    series: u32,
    field: &'static str,
    index: u32,
    value: El<'a>,
    formula: Option<&'a str>,
    numeric: bool,
}
fn title_paragraphs<'a>(d: &'a Document<'a>) -> Vec<El<'a>> {
    d.descendants()
        .find(|n| n.has_tag_name((C, "chart")))
        .and_then(|n| child(n, C, "title"))
        .and_then(|n| child(n, C, "tx"))
        .and_then(|n| child(n, C, "rich"))
        .map(|rich| children(rich, NS_A, "p").collect())
        .unwrap_or_default()
}
fn points<'a>(d: &'a Document<'a>) -> Vec<Point<'a>> {
    let mut out = Vec::new();
    for (si, ser) in d.descendants().filter(|n| n.has_tag_name((C, "ser"))).enumerate() {
        for (tag, field) in [
            ("tx", "name"),
            ("cat", "category"),
            ("val", "value"),
            ("xVal", "x"),
            ("yVal", "y"),
            ("bubbleSize", "size"),
        ] {
            let Some(src) = child(ser, C, tag) else { continue };
            if let Some(v) = child(src, C, "v") {
                out.push(Point { series: si as u32, field, index: 0, value: v, formula: None, numeric: false });
                continue;
            }
            for data in src.children().filter(|n| n.is_element() && n.tag_name().namespace() == Some(C)) {
                let (cache, numeric) = match data.tag_name().name() {
                    "strRef" => (child(data, C, "strCache"), false),
                    "numRef" => (child(data, C, "numCache"), true),
                    "multiLvlStrRef" => {
                        let Some(cache) = child(data, C, "multiLvlStrCache") else { continue };
                        let mut levels = children(cache, C, "lvl");
                        let first = levels.next();
                        if levels.next().is_some() {
                            continue;
                        }
                        (first, false)
                    }
                    "strLit" => (Some(data), false),
                    "numLit" => (Some(data), true),
                    _ => continue,
                };
                let formula = child(data, C, "f").and_then(|n| n.text());
                if let Some(cache) = cache {
                    for p in children(cache, C, "pt") {
                        if let (Some(index), Some(v)) =
                            (p.attribute("idx").and_then(|i| i.parse().ok()), child(p, C, "v"))
                        {
                            out.push(Point { series: si as u32, field, index, value: v, formula, numeric });
                        }
                    }
                }
            }
        }
    }
    out
}
pub(super) fn list(state: &SlideState, pkg: &Package) -> DltResult<Vec<OfficeObject>> {
    let mut objects = vec![];
    for (idx, page) in state.pages.iter().enumerate() {
        let part = page_map(&state.mappings, &page.id)?.part;
        if !pkg.has_part(&part) {
            continue;
        }
        let d = doc(pkg.part(&part)?)?;
        for (frame, nv) in frames(&d) {
            let Some(data) = frame_body(frame) else { continue };
            let body = if data.has_tag_name((NS_A, "tbl")) {
                table_model(data)?
            } else if data.has_tag_name((C, "chart")) {
                let path = rel(pkg, &part, data.attribute((NS_R, "id")).unwrap_or(""), "chart")?;
                let chart = doc(pkg.part(&path)?)?;
                let mut fields = title_paragraphs(&chart)
                    .into_iter()
                    .enumerate()
                    .map(|(i, p)| ChartField { series: 0, field: "title".into(), index: i as u32, value: para_text(p) })
                    .collect::<Vec<_>>();
                fields.extend(points(&chart).into_iter().map(|p| ChartField {
                    series: p.series,
                    field: p.field.into(),
                    index: p.index,
                    value: p.value.text().unwrap_or("").into(),
                }));
                OfficeObjectBody::Chart { fields }
            } else {
                continue;
            };
            let num = nv.attribute("id").ok_or_else(|| unsupported("missing graphic frame ID"))?;
            objects.push(OfficeObject {
                id: format!("{}:{num}", page.id),
                name: nv.attribute("name").unwrap_or(num).into(),
                page: Some(idx),
                body,
            });
        }
    }
    Ok(objects)
}

// Keep untouched runs on both sides of the replacement, including their character formatting.
fn replace_para(bytes: &[u8], p: El, new: &str) -> DltResult<Vec<Splice>> {
    if p.children().any(|n| n.is_element() && !["pPr", "r", "endParaRPr"].contains(&n.tag_name().name())) {
        return Err(unsupported("this paragraph has an inline field or break"));
    }
    let runs: Vec<_> = children(p, NS_A, "r").filter_map(|r| child(r, NS_A, "t")).collect();
    if runs.is_empty() {
        let before = child(p, NS_A, "endParaRPr").map(|n| n.range().start);
        return Ok(vec![xml::insert_child(
            bytes,
            &p.range(),
            before,
            &format!(r#"<r xmlns="{NS_A}"><t>{}</t></r>"#, xml::escape_text(new)?),
        )?]);
    }
    let old: Vec<_> = runs.iter().flat_map(|n| n.text().unwrap_or("").chars()).collect();
    let next: Vec<_> = new.chars().collect();
    if old == next {
        return Ok(vec![]);
    }
    let prefix = old.iter().zip(&next).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(next[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let end = old.len() - suffix;
    let mut offset = 0;
    let mut inserted = false;
    let mut edits = vec![];
    for r in runs {
        let orig = r.text().unwrap_or("");
        let length = orig.chars().count();
        let mut text = String::new();
        for i in offset..offset + length {
            if i == prefix && !inserted {
                text.extend(&next[prefix..next.len() - suffix]);
                inserted = true;
            }
            if i < prefix || i >= end {
                text.push(old[i]);
            }
        }
        offset += length;
        if offset == old.len() && !inserted {
            text.extend(&next[prefix..next.len() - suffix]);
            inserted = true;
        }
        if text != orig {
            edits.push(xml::set_text(bytes, &r.range(), &text)?);
        }
    }
    Ok(edits)
}
fn table_grid_edit(bytes: &[u8], tbl: El, cells: &[Vec<El>], edit: &OfficeEdit) -> DltResult<Vec<u8>> {
    use designllm_contracts::EMU_PER_PT;
    let (rows, index, count, insert, size) = match *edit {
        OfficeEdit::RowHeight { row, height } => (true, row, 1, false, Some(height)),
        OfficeEdit::ColumnWidth { column, width } => (false, column, 1, false, Some(width)),
        OfficeEdit::InsertRows { row, count, .. } => (true, row, count, true, None),
        OfficeEdit::InsertColumns { column, count } => (false, column, count, true, None),
        OfficeEdit::DeleteRows { row, count } => (true, row, count, false, None),
        OfficeEdit::DeleteColumns { column, count } => (false, column, count, false, None),
        _ => return Err(unsupported("expected a table edit")),
    };
    let (index, count) = (index as usize, count as usize);
    let grid = child(tbl, NS_A, "tblGrid").unwrap();
    let (parent, track, dim, span) = if rows { (tbl, "tr", "h", "rowSpan") } else { (grid, "gridCol", "w", "gridSpan") };
    let tracks: Vec<_> = children(parent, NS_A, track).collect();
    let n = tracks.len();
    if count == 0 || index > n || (!insert && count > n - index) {
        return Err(invalid("table edit outside grid"));
    }
    if let Some(points) = size {
        let emu = (points * EMU_PER_PT as f64).round();
        if !(1.0..=f64::from(u32::MAX)).contains(&emu) {
            return Err(invalid("table dimension must be positive and finite in points"));
        }
        return xml::apply_checked(bytes, vec![xml::set_attribute(bytes, &tracks[index].range(), dim, &(emu as u32).to_string())?]);
    }
    if !insert && count == n {
        return Err(invalid("cannot delete the last row or column"));
    }
    let other = if rows { cells[0].len() } else { cells.len() };
    if insert && (n + count).saturating_mul(other) > 100_000 {
        return Err(invalid("too many table cells"));
    }
    let mut edits = vec![];
    let mut blanks = vec![String::new(); other];
    for (r, row) in cells.iter().enumerate() {
        for (c, &tc) in row.iter().enumerate() {
            let (at, cross) = if rows { (r, c) } else { (c, r) };
            let len = val(tc, span) as usize;
            if len <= 1 { continue; }
            if len > n - at { return Err(invalid("invalid merged cell extent")); }
            if !insert && (index..index + count).contains(&at) && at + len > index + count {
                return Err(unsupported("split the merged cell before deleting its anchor"));
            }
            if at < index && index < at + len {
                let new = if insert {
                    let (flag, other_flag, other_span) = if rows { ("vMerge", "hMerge", "gridSpan") } else { ("hMerge", "vMerge", "rowSpan") };
                    let merged = u8::from(matches!(tc.attribute(other_flag), Some("1" | "true")));
                    blanks[cross] = format!(r#" {flag}="1" {other_flag}="{merged}" {other_span}="{}""#, val(tc, other_span));
                    len + count
                } else {
                    len - count.min(at + len - index)
                };
                edits.push(xml::set_attribute(bytes, &tc.range(), span, &new.to_string())?);
            }
        }
    }
    if insert {
        let reference = if rows { index.saturating_sub(1) } else { index.min(n - 1) };
        let length = val(tracks[reference], dim);
        if !rows {
            // Insert before a column of the same width, then fit all columns back into the original width.
            let mut weights: Vec<_> = tracks.iter().map(|t| val(*t, "w")).collect();
            let total = weights.iter().map(|&w| i64::from(w)).sum();
            weights.splice(index..index, std::iter::repeat_n(length, count));
            let mut widths = designllm_pptx::writer::table_widths(total, &weights)?;
            let mut added = String::new();
            for w in widths.drain(index..index + count) {
                added.push_str(&format!(r#"<gridCol xmlns="{NS_A}" w="{w}"/>"#));
            }
            for (track, w) in tracks.iter().zip(widths) {
                edits.push(xml::set_attribute(bytes, &track.range(), "w", &w.to_string())?);
            }
            edits.push(xml::insert_at(insert_position(&tracks, index), &added));
        }
        let blank = |attr: &str| format!(r#"<tc xmlns="{NS_A}"{attr}><txBody><bodyPr/><lstStyle/><p/></txBody><tcPr/></tc>"#);
        if rows {
            let body: String = blanks.iter().map(|a| blank(a)).collect();
            let tr = format!(r#"<tr xmlns="{NS_A}" h="{length}">{body}</tr>"#);
            edits.push(xml::insert_at(insert_position(&tracks, index), &tr.repeat(count)));
        } else {
            for (row, attr) in cells.iter().zip(blanks) {
                edits.push(xml::insert_at(insert_position(row, index), &blank(&attr).repeat(count)));
            }
        }
    } else {
        edits.extend(tracks[index..index + count].iter().map(|t| xml::remove_element(&t.range())));
        if !rows {
            for row in cells {
                edits.extend(row[index..index + count].iter().map(|tc| xml::remove_element(&tc.range())));
            }
        }
    }
    xml::apply_checked(bytes, edits)
}

fn insert_position(elements: &[El], index: usize) -> usize {
    elements.get(index).map_or_else(|| elements.last().unwrap().range().end, |e| e.range().start)
}

fn table_edit(bytes: &[u8], tbl: El, edit: &OfficeEdit) -> DltResult<Vec<u8>> {
    let cells = grid(tbl)?;
    let (r, c) = match edit {
        OfficeEdit::TableText { row, column, .. }
        | OfficeEdit::Merge { row, column, .. }
        | OfficeEdit::Split { row, column, .. } => (*row as usize, *column as usize),
        _ => return table_grid_edit(bytes, tbl, &cells, edit),
    };
    let tc = *cells.get(r).and_then(|row| row.get(c)).ok_or_else(|| unsupported("cell is outside table"))?;
    if covered(tc) {
        return Err(unsupported("select the top-left cell of the merged area"));
    }
    let body = child(tc, NS_A, "txBody").ok_or_else(|| unsupported("missing cell text body"))?;
    let mut edits = Vec::new();
    if let OfficeEdit::TableText { text, .. } = edit {
        let ps: Vec<_> = children(body, NS_A, "p").collect();
        let lines: Vec<_> = text.split('\n').collect();
        for (p, t) in ps.iter().zip(&lines) {
            edits.extend(replace_para(bytes, *p, t)?);
        }
        for p in ps.iter().skip(lines.len()) {
            edits.push(xml::remove_element(&p.range()));
        }
        let mut extra = String::new();
        for line in lines.iter().skip(ps.len()) {
            extra.push_str(&format!(r#"<p xmlns="{NS_A}"><r><t>{}</t></r></p>"#, xml::escape_text(line)?));
        }
        if !extra.is_empty() {
            edits.push(xml::insert_child(bytes, &body.range(), None, &extra)?);
        }
    } else {
        let merging = matches!(edit, OfficeEdit::Merge { .. });
        let (h, w) = match edit {
            OfficeEdit::Merge { row_span, column_span, .. } => (*row_span as usize, *column_span as usize),
            _ => (val(tc, "rowSpan") as usize, val(tc, "gridSpan") as usize),
        };
        if h == 0 || w == 0 || h == 1 && w == 1 || h > cells.len() - r || w > cells[r].len() - c {
            return Err(unsupported("select a valid rectangle of two or more cells"));
        }
        let mut moved = String::new();
        for (y, row) in cells[r..r + h].iter().enumerate() {
            for (x, &cell) in row[c..c + w].iter().enumerate() {
                if merging && (covered(cell) || val(cell, "rowSpan") != 1 || val(cell, "gridSpan") != 1) {
                    return Err(unsupported("split existing merged cells before merging this rectangle"));
                }
                for (k, v) in [
                    ("rowSpan", if merging && y == 0 { h } else { 1 }),
                    ("gridSpan", if merging && x == 0 { w } else { 1 }),
                    ("hMerge", usize::from(merging && x > 0)),
                    ("vMerge", usize::from(merging && y > 0)),
                ] {
                    edits.push(xml::set_attribute(bytes, &cell.range(), k, &v.to_string())?);
                }
                if merging && (x != 0 || y != 0) {
                    let b = child(cell, NS_A, "txBody").ok_or_else(|| unsupported("missing cell text body"))?;
                    for p in children(b, NS_A, "p") {
                        if !para_text(p).is_empty() {
                            moved.push_str(
                                std::str::from_utf8(&bytes[p.range()]).map_err(|e| DltError::invalid(e.to_string()))?,
                            );
                        }
                        edits.push(xml::remove_element(&p.range()));
                    }
                    edits.push(xml::insert_child(bytes, &b.range(), None, &format!(r#"<p xmlns="{NS_A}"/>"#))?);
                }
            }
        }
        if !moved.is_empty() {
            let mut ps = children(body, NS_A, "p");
            if let Some(p) = ps.next().filter(|p| {
                ps.next().is_none()
                    && p.children().all(|n| {
                        !n.is_element() || n.has_tag_name((NS_A, "endParaRPr")) || n.has_tag_name((NS_A, "pPr"))
                    })
            }) {
                edits.push(xml::remove_element(&p.range()));
            }
            edits.push(xml::insert_child(bytes, &body.range(), None, &moved)?);
        }
    }
    xml::apply_checked(bytes, edits)
}
fn embedded(pkg: &Package, part: &str, chart: &Document) -> DltResult<Option<String>> {
    chart
        .descendants()
        .find(|n| n.has_tag_name((C, "externalData")))
        .map(|n| rel(pkg, part, n.attribute((NS_R, "id")).unwrap_or(""), "package"))
        .transpose()
}
fn chart_edit(pkg: &mut Package, part: &str, series: u32, field: &str, index: u32, new: &str) -> DltResult<()> {
    let chart = doc(pkg.part(part)?)?;
    if field == "title" && series == 0 {
        let ps = title_paragraphs(&chart);
        let p =
            ps.get(index as usize).ok_or_else(|| unsupported("chart has no editable title paragraph at this index"))?;
        let bytes = pkg.part(part)?;
        let changes = replace_para(bytes, *p, new)?;
        return pkg.set_part(part, xml::apply_checked(bytes, changes)?);
    }
    let all = points(&chart);
    let point = all
        .iter()
        .find(|v| (v.series, v.field, v.index) == (series, field, index))
        .ok_or_else(|| unsupported("unknown chart field"))?;
    if point.numeric && !new.parse::<f64>().is_ok_and(f64::is_finite) {
        return Err(DltError::invalid("expected a finite chart number"));
    }
    let addr = point.formula.map(|f| designllm_xlsx::chart_address(f, index)).transpose()?;
    let book = embedded(pkg, part, &chart)?;
    let literal = if point.numeric { new.to_owned() } else { format!("'{new}") };
    let direct = point.value.range();
    let source = book
        .as_ref()
        .zip(addr.as_ref())
        .map(|(path, (sheet, cell))| {
            designllm_xlsx::edit_chart_cell(pkg.part(path)?, sheet, cell, &literal).map(|bytes| (path.clone(), bytes))
        })
        .transpose()?;
    let mut patches = BTreeMap::new();
    patches.insert(part.to_owned(), vec![xml::set_text(pkg.part(part)?, &direct, new)?]);
    if let Some(addr) = &addr {
        let types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml")?)?;
        for path in pkg.names().into_iter().filter(|p| {
            p == part
                || book.is_some()
                    && types.content_type_for(p)
                        == Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml")
        }) {
            let bytes = pkg.part(&path)?;
            let d = doc(bytes)?;
            if path != part && embedded(pkg, &path, &d).ok().flatten() != book {
                continue;
            }
            for p in points(&d) {
                if path == part && p.value.range() == direct {
                    continue;
                }
                if let Some((sheet, cell)) = p.formula.and_then(|f| designllm_xlsx::chart_address(f, p.index).ok()) {
                    let value = if sheet.eq_ignore_ascii_case(&addr.0) && cell == addr.1 {
                        Some(new)
                    } else {
                        source
                            .as_ref()
                            .and_then(|(_, book)| book.changed.get(&(sheet.to_lowercase(), cell)).map(String::as_str))
                    };
                    if let Some(value) = value {
                        if p.numeric && !value.parse::<f64>().is_ok_and(f64::is_finite) {
                            return Err(unsupported("a shared chart source requires a number"));
                        }
                        patches.entry(path.clone()).or_default().push(xml::set_text(bytes, &p.value.range(), value)?);
                    }
                }
            }
        }
    }
    if let Some((book, updated)) = source {
        pkg.set_part(&book, updated.bytes)?;
    }
    for (path, changes) in patches {
        let bytes = xml::apply_checked(pkg.part(&path)?, changes)?;
        pkg.set_part(&path, bytes)?;
    }
    Ok(())
}

fn edit_one(state: &SlideState, pkg: &mut Package, id: &str, edit: &OfficeEdit) -> DltResult<()> {
    let (page, num) = id.rsplit_once(':').ok_or_else(|| unsupported("invalid native object ID"))?;
    if !state.pages.iter().any(|p| p.id == page) {
        return Err(unsupported("slide no longer exists"));
    }
    let path = page_map(&state.mappings, page)?.part;
    let bytes = pkg.part(&path)?;
    let d = doc(bytes)?;
    let data = frames(&d)
        .find(|(_, n)| n.attribute("id") == Some(num))
        .and_then(|(f, _)| frame_body(f))
        .ok_or_else(|| unsupported("native object no longer exists"))?;
    if data.has_tag_name((NS_A, "tbl")) {
        let updated = table_edit(bytes, data, edit)?;
        pkg.set_part(&path, updated)
    } else if let OfficeEdit::ChartValue { series, field, index, value } = edit {
        if !data.has_tag_name((C, "chart")) {
            return Err(unsupported("expected native chart"));
        }
        let part = rel(pkg, &path, data.attribute((NS_R, "id")).unwrap_or(""), "chart")?;
        chart_edit(pkg, &part, *series, field, *index, value)
    } else {
        Err(unsupported("unsupported native slide edit"))
    }
}
fn group_target(op: &Operation) -> Option<(&str, &str)> {
    let id = match op {
        Operation::SetGeometry { node_id, .. } | Operation::SetNodeTransform { node_id, .. }
        | Operation::RemoveNode { node_id } => node_id,
        _ => return None,
    };
    let (page, _) = id.rsplit_once(":group:")?;
    Some((page, id))
}

pub(super) fn is_native(op: &Operation) -> bool {
    matches!(op, Operation::EditOfficeObject { .. })
        || matches!(op, Operation::AddNode { parent_id: None, node, .. } if node.ext.table.is_some())
        || group_target(op).is_some()
}

// A new slide has no source part yet. Materialize just that page alongside the existing sources,
// keeping pending model edits (and caller IDs) separate from the native package.
fn ensure_part(state: &SlideState, pkg: &mut Package, page: &str, map: &mut PageMap, ctx: &EngineContext<'_>) -> DltResult<()> {
    if map.origin == designllm_pptx::ORIGIN_SOURCE {
        return Ok(());
    }
    let mut base = designllm_pptx::open_deck(pkg, &|bytes, mime| ctx.assets.put(bytes, mime))?;
    let mut target = state.pages.iter().find(|p| p.id == page).ok_or_else(|| invalid("slide no longer exists"))?.clone();
    let mut nodes = vec![];
    for node in target.nodes {
        let shape = shape_map(&state.mappings, &node.id)?;
        if shape.origin == designllm_pptx::ORIGIN_SOURCE {
            base.mappings.insert(node.id.clone(), state.mappings[&node.id].clone());
            nodes.push(node);
        }
    }
    target.nodes = nodes;
    base.pages.push(target);
    base.mappings.insert(page.into(), designllm_pptx::model::to_value(map)?);
    *pkg = designllm_pptx::write_deck_reporting(pkg, &base.pages, &base.mappings, &state.page_layouts, ctx.assets)?.0;
    map.origin = designllm_pptx::ORIGIN_SOURCE.into();
    map.copy_of = None;
    Ok(())
}

fn add_table(state: &mut SlideState, pkg: &mut Package, page: &str, node: &Node, ctx: &EngineContext<'_>) -> DltResult<String> {
    if node.id.is_empty() || ids_in_use(&state.pages).contains(&node.id)
        || list(state, pkg)?.iter().any(|obj| obj.name == node.id || obj.id == node.id)
    {
        return Err(invalid("table ID must be nonempty and unique"));
    }
    if !state.pages.iter().any(|p| p.id == page) {
        return Err(invalid("slide no longer exists"));
    }
    let mut map = page_map(&state.mappings, page)?;
    ensure_part(state, pkg, page, &mut map, ctx)?;
    let num = map.max_shape_id.max(1).checked_add(1).ok_or_else(|| invalid("no free shape ID"))?;
    let updated = designllm_pptx::writer::insert_table(pkg.part(&map.part)?, num, node)?;
    pkg.set_part(&map.part, updated)?;
    map.max_shape_id = num;
    state.mappings.insert(page.into(), designllm_pptx::model::to_value(&map)?);
    let id = format!("{page}:{num}");
    let table = node.ext.table.as_ref().unwrap();
    for (r, row) in table.rows.iter().enumerate() {
        for (c, key) in row.cell_ids.iter().enumerate() {
            if let Some(span) = table.cell_spans.get(key) {
                edit_one(state, pkg, &id, &OfficeEdit::Merge {
                    row: r as u32, column: c as u32, row_span: span.row_span, column_span: span.column_span,
                })?;
            }
        }
    }
    Ok(id)
}

fn refresh_groups(state: &mut SlideState, reopened: &designllm_pptx::OpenedDeck, pages: BTreeSet<Id>) -> DltResult<()> {
    for page_id in pages {
        let mut map = page_map(&state.mappings, &page_id)?;
        let fresh = page_map(&reopened.mappings, &page_id)?;
        let page = state.pages.iter_mut().find(|p| p.id == page_id).ok_or_else(|| invalid("slide no longer exists"))?;
        let source = reopened.pages.iter().find(|p| p.id == page_id).ok_or_else(|| invalid("missing group slide"))?;
        // Removing the penultimate member promotes the survivor to a regular slide shape.
        let prefix = format!("{page_id}:group:");
        let members: BTreeMap<_, _> = map.display.iter().filter(|d| d.node.id.starts_with(&prefix))
            .map(|d| (d.map.cnvpr_id, &d.after)).collect();
        for node in &source.nodes {
            let shape = shape_map(&reopened.mappings, &node.id)?;
            let Some(after) = members.get(&shape.cnvpr_id) else { continue };
            if state.mappings.contains_key(&node.id) {
                return Err(invalid("the ungrouped shape's ID is already in use"));
            }
            let at = page.nodes.iter().position(|n| Some(&n.id) == after.as_ref()).map_or(0, |i| i + 1);
            state.mappings.insert(node.id.clone(), reopened.mappings[&node.id].clone());
            page.nodes.insert(at, node.clone());
            state.opaque.extend(reopened.opaque.iter().filter(|r| r.part == map.part && r.anchor.starts_with(&shape.anchor)).cloned());
        }
        map.display = fresh.display;
        let group = |r: &OpaqueRegion| r.part == map.part && r.anchor.contains("/p:grpSp#");
        state.opaque.retain(|r| !group(r));
        state.opaque.extend(reopened.opaque.iter().filter(|r| group(r)).cloned());
        state.mappings.insert(page_id, designllm_pptx::model::to_value(&map)?);
    }
    Ok(())
}

pub(super) fn prepare(
    artifact: &Artifact,
    mut state: SlideState,
    mut pkg: Package,
    ops: &[Operation],
    ctx: &EngineContext<'_>,
) -> DltResult<PreparedChange> {
    let mut ids = BTreeSet::new();
    let mut diagnostics = vec![];
    let mut added = BTreeMap::new();
    let mut latest = None;
    for group in ops.chunk_by(|a, b| is_native(a) == is_native(b)) {
        if is_native(&group[0]) {
            latest = None;
            let mut group_pages = BTreeSet::new();
            for op in group {
                match op {
                    Operation::AddNode { page_id, node, .. } => {
                        let id = add_table(&mut state, &mut pkg, page_id, node, ctx)?;
                        added.insert(node.id.clone(), id.clone());
                        ids.insert(id);
                    }
                    Operation::EditOfficeObject { object_id, edit } => {
                        edit.refuse_document_options()?;
                        let id = added.get(object_id).unwrap_or(object_id);
                        edit_one(&state, &mut pkg, id, edit)?;
                        ids.insert(id.clone());
                    }
                    _ => {
                        let (page, id) = group_target(op).unwrap();
                        if find_node(&state.pages, id).is_some() {
                            let (next, changed, notes) = ops::apply_all(state, std::slice::from_ref(op), &pkg, ctx)?;
                            state = next;
                            ids.extend(changed);
                            diagnostics.extend(notes);
                            continue;
                        }
                        let map = page_map(&state.mappings, page)?;
                        let item = map.display.iter().find(|d| d.node.id == id).ok_or_else(|| invalid("unknown group or member"))?;
                        if map.origin != designllm_pptx::ORIGIN_SOURCE || state.pages.iter().any(|p| {
                            state.mappings.get(&p.id).and_then(|m| m["copy_of"].as_str()) == Some(map.part.as_str())
                        }) {
                            return Err(unsupported("save and reopen the duplicated slide before editing its groups"));
                        }
                        let updated = designllm_pptx::writer::edit_group(pkg.part(&map.part)?, item.map.cnvpr_id, op)?;
                        pkg.set_part(&map.part, updated)?;
                        group_pages.insert(page.to_owned());
                        ids.insert(id.to_owned());
                    }
                }
            }
            if !group_pages.is_empty() {
                let reopened = designllm_pptx::open_deck(&pkg, &|bytes, mime| ctx.assets.put(bytes, mime))?;
                refresh_groups(&mut state, &reopened, group_pages)?;
                latest = Some(reopened);
            }
        } else {
            let (next, changed, notes) = ops::apply_all(state, group, &pkg, ctx)?;
            state = next;
            ids.extend(changed);
            diagnostics.extend(notes);
        }
    }
    let reopened = match latest {
        Some(reopened) => reopened,
        None => designllm_pptx::open_deck(&pkg, &|bytes, mime| ctx.assets.put(bytes, mime))?,
    };
    let hashes: BTreeMap<_, _> = reopened.opaque.iter().map(|r| ((&r.part, &r.anchor), &r.sha256)).collect();
    for r in &mut state.opaque {
        if let Some(h) = hashes.get(&(&r.part, &r.anchor)) {
            r.sha256 = (*h).clone();
        }
    }
    if !added.is_empty() {
        let parts = state.pages.iter().map(|p| page_map(&state.mappings, &p.id).map(|m| m.part)).collect::<DltResult<BTreeSet<_>>>()?;
        let existing: BTreeSet<_> = state.opaque.iter().map(|r| (r.part.clone(), r.anchor.clone())).collect();
        state.opaque.extend(reopened.opaque.into_iter().filter(|r| {
            r.anchor.contains("graphicFrame") && !existing.contains(&(r.part.clone(), r.anchor.clone()))
                && parts.contains(&r.part)
        }));
    }
    state.manifest = reopened.manifest;
    guard::check_pages(&state.pages)?;
    let mut next = with_state(artifact, &state);
    let native = next.native.as_mut().ok_or_else(|| unsupported("missing native presentation"))?;
    native.asset = ctx.assets.put(&pkg.encode()?, designllm_pptx::presentation_mime(&pkg)?)?;
    native.preservation.parts = state.manifest.parts;
    Ok(PreparedChange { artifact: next, changed_ids: ids.into_iter().collect(), diagnostics })
}
