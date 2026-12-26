//! Edits of table cells that the flow model does not hold: the split of one cell, the height of a row, the alignment, the borders and the
//! shading. Borders and shading go on paragraphs too.
use std::collections::BTreeMap;

use designllm_contracts::{BorderMode, BorderSide, DltError, DltResult, SplitInto, StylePatch, VerticalAlign, EMU_PER_HWPUNIT};
use designllm_hwp::table_grid::line_sizes;
use roxmltree::Node;

use super::edits::Shape;
use super::{not_found, SplitCells, TableHost, Work};
use crate::diag;
use crate::header::{child_el, is_el};
use crate::section::PCell;
use crate::xmlx::{Xml, NS_HC, NS_HH, NS_HP};

/// A border fill without lines and colour.
const BLANK: &str = concat!(
    r#"<hh:borderFill id="0" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>"#,
    r##"<hh:leftBorder type="NONE" width="0.1 mm" color="#000000"/><hh:rightBorder type="NONE" width="0.1 mm" color="#000000"/><hh:topBorder type="NONE" width="0.1 mm" color="#000000"/>"##,
    r##"<hh:bottomBorder type="NONE" width="0.1 mm" color="#000000"/><hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill>"##
);

const SIDES: [BorderSide; 4] = [BorderSide::Left, BorderSide::Right, BorderSide::Top, BorderSide::Bottom];

fn lost() -> DltError {
    diag::malformed("table anchor lost")
}

/// The cells that `id` names: one cell, or all of a table.
fn cells_of<'a>(work: &Work<'a>, id: &str) -> Option<(TableHost<'a>, Vec<(usize, &'a PCell)>)> {
    if let Some((host, row, cell)) = work.cell(id) {
        return Some((host, vec![(row, cell)]));
    }
    let host = work.table(id).ok()?;
    Some((host, all_cells(host).collect()))
}

fn all_cells<'a>(host: TableHost<'a>) -> impl Iterator<Item = (usize, &'a PCell)> {
    host.table.rows.iter().enumerate().flat_map(|(row, cells)| cells.iter().map(move |cell| (row, cell)))
}

/// Sets the vertical alignment of the text of cells.
pub(super) fn align(work: &mut Work<'_>, node_ids: &[String], patch: &StylePatch) -> DltResult<()> {
    let value = match patch.vertical_align {
        Some(VerticalAlign::Top) => "TOP",
        Some(VerticalAlign::Middle) => "CENTER",
        Some(VerticalAlign::Bottom) => "BOTTOM",
        None => return Err(DltError::invalid("no vertical alignment is given")),
    };
    for id in node_ids {
        let (host, cells) = cells_of(work, id).ok_or_else(|| diag::unsupported(format!("vertical_align is for table cells in HWPX, and {id} is none")))?;
        for (_, cell) in cells {
            let xml = &work.sections[host.section];
            let list = xml.node(&cell.key).and_then(|node| child_el(node, NS_HP, "subList")).ok_or_else(lost)?;
            if list.attribute("vertAlign") != Some(value) {
                work.section_edits[host.section].attr(xml, list, "vertAlign", value)?;
            }
        }
        work.loose.insert(host.table.id.clone());
        work.change(id);
    }
    Ok(())
}

/// Sets the height of a table row in points: that of its cells, and with it that of the cells that reach over it and of the table.
pub(super) fn row_height(work: &mut Work<'_>, table_id: &str, row: usize, height: f64) -> DltResult<()> {
    if !(height > 0.0 && height <= 1584.0) {
        return Err(DltError::invalid("a row is more than 0 and at most 1584 pt high"));
    }
    let host = work.table(table_id)?;
    if row >= host.table.rows.len() {
        return Err(not_found("table row", &row.to_string()));
    }
    let height = ((height * 100.0).round() as i64).max(1);
    let sizes: Vec<(usize, usize, i64)> = all_cells(host).map(|(row, cell)| (row, cell.row_span as usize, cell.height_hu)).collect();
    let alone = sizes.iter().filter(|(first, lines, _)| (*first, *lines) == (row, 1)).map(|(_, _, size)| *size).max();
    let known = line_sizes(host.table.rows.len(), &sizes);
    let now = alone.or(known.get(row).copied().flatten()).ok_or_else(|| diag::unsupported("every cell of the row reaches over other rows, and its height is not known"))?;
    let xml = &work.sections[host.section];
    let edits = &mut work.section_edits[host.section];
    for (first, cell) in all_cells(host).filter(|(first, cell)| (*first..*first + cell.row_span as usize).contains(&row)) {
        let new = if cell.row_span == 1 && first == row { height } else { (cell.height_hu + height - now).max(1) };
        edits.attr(xml, xml.node(&cell.width_key).ok_or_else(lost)?, "height", new)?;
    }
    if let Some(size) = host.table.sz_key.as_ref().and_then(|key| xml.node(key)) {
        edits.attr(xml, size, "height", (host.table.height_hu + height - now).max(1))?;
    }
    work.touch(host.section, host.block);
    work.change(table_id);
    Ok(())
}

/// Cuts the cell at (`row`, `column`), which no merge made, into `into`. As in Hangul the new lines go through this cell only: a cell that
/// they would cut reaches over more rows or columns, the text stays in the first cell, and the table keeps its size.
pub(super) fn split(work: &mut Work<'_>, table_id: &str, (row, column): (usize, usize), into: SplitInto) -> DltResult<()> {
    let (rows, columns) = (into.rows as usize, into.columns as usize);
    if !(1..=63).contains(&rows) || !(1..=63).contains(&columns) || (rows, columns) == (1, 1) {
        return Err(DltError::invalid("a cell splits into 1 to 63 rows and columns, and into two cells or more"));
    }
    let host = work.table(table_id)?;
    let table = host.table;
    let cell = table.rows.get(row).and_then(|cells| cells.iter().find(|cell| cell.col as usize == column));
    let cell = cell.ok_or_else(|| not_found("table cell", &format!("{row},{column}")))?;
    if (cell.row_span, cell.col_span) != (1, 1) {
        return Err(diag::unsupported("a merged cell splits into the cells it was made of: leave out into"));
    }
    if table.widths_hu.len() + columns - 1 > 1_024 {
        return Err(diag::unsupported("the table would have more than 1024 columns"));
    }
    let xml = &work.sections[host.section];
    let edits = &mut work.section_edits[host.section];
    let node = |key: &str| xml.node(key).ok_or_else(lost);
    let grid = node(&table.tbl_key)?;
    if child_el(grid, NS_HP, "cellzoneList").is_some() {
        return Err(diag::unsupported("the table has cell zones, which a split cannot move"));
    }
    let padding = table.frame.cell_padding;
    let sides = cell.padding.left.unwrap_or(padding[3]) + cell.padding.right.unwrap_or(padding[1]);
    if cell.width_hu / columns as i64 <= sides / EMU_PER_HWPUNIT {
        return Err(diag::unsupported("the cell is too narrow for so many columns"));
    }
    // Equal parts; the last one takes the rest.
    let part = |size: i64, parts: usize, index: usize| if index + 1 == parts { size - size / parts as i64 * (parts as i64 - 1) } else { size / parts as i64 };

    for (r, other) in all_cells(host).filter(|(_, other)| other.id != cell.id) {
        let c = other.col as usize;
        let (more_rows, more_columns) = (rows as u32 - 1, columns as u32 - 1);
        let (move_down, move_right) = (r > row && more_rows > 0, c > column && more_columns > 0);
        if move_down || move_right {
            let address = node(other.addr_key.as_ref().ok_or_else(|| diag::unsupported("a table cell has no address"))?)?;
            if move_down {
                edits.attr(xml, address, "rowAddr", r + rows - 1)?;
            }
            if move_right {
                edits.attr(xml, address, "colAddr", c + columns - 1)?;
            }
        }
        let over_row = more_rows > 0 && (r..r + other.row_span as usize).contains(&row);
        let over_column = more_columns > 0 && (c..c + other.col_span as usize).contains(&column);
        if over_row || over_column {
            let span = node(other.span_key.as_ref().ok_or_else(|| diag::unsupported("a table cell has no hp:cellSpan"))?)?;
            if over_row {
                edits.attr(xml, span, "rowSpan", other.row_span + more_rows)?;
            }
            if over_column {
                edits.attr(xml, span, "colSpan", other.col_span + more_columns)?;
            }
        }
    }

    let source = node(&cell.key)?;
    let list = child_el(source, NS_HP, "subList").ok_or_else(lost)?;
    let paragraph = child_el(list, NS_HP, "p").ok_or_else(|| diag::unsupported("the cell has no paragraph"))?;
    let number = |node: Option<Node<'_, '_>>, name: &str| node.and_then(|n| n.attribute(name)).and_then(|v| v.parse().ok()).unwrap_or(0u32);
    let shapes = (number(Some(paragraph), "paraPrIDRef"), number(Some(paragraph), "styleIDRef"), number(child_el(paragraph, NS_HP, "run"), "charPrIDRef"));
    let list_tag = xml.src[xml.span(list).0..=xml.start_tag_end(list)].to_string();
    let margin = child_el(source, NS_HP, "cellMargin").map_or("", |margin| xml.raw(margin));
    let empty = |r: usize, c: usize| {
        format!(
            r#"{}{list_tag}{}</{}><hp:cellAddr colAddr="{}" rowAddr="{}"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="{}" height="{}"/>{margin}</{}>"#,
            start_without_name(xml, source), super::inline::paragraph(0, shapes, ""), xml.qname(list), column + c, row + r,
            part(cell.width_hu, columns, c), part(cell.height_hu, rows, r), xml.qname(source)
        )
    };
    let size = node(&cell.width_key)?;
    edits.attr(xml, size, "width", part(cell.width_hu, columns, 0))?;
    edits.attr(xml, size, "height", part(cell.height_hu, rows, 0))?;
    edits.insert(xml.span(source).1, (1..columns).map(|c| empty(0, c)).collect::<String>());
    let line = node(&table.row_keys[row])?;
    let name = xml.qname(line);
    let lines: String = (1..rows).map(|r| format!("<{name}>{}</{name}>", (0..columns).map(|c| empty(r, c)).collect::<String>())).collect();
    edits.insert(xml.span(line).1, lines);
    edits.attr(xml, grid, "rowCnt", table.rows.len() + rows - 1)?;
    edits.attr(xml, grid, "colCnt", table.widths_hu.len() + columns - 1)?;

    work.split = Some(SplitCells { table: table.id.clone(), row, column, rows, columns });
    work.loose.insert(table.id.clone());
    work.touch(host.section, host.block);
    work.change(table_id);
    work.change(&cell.id);
    Ok(())
}

/// The start tag of the cell `node` without the name of the cell, which is its own.
fn start_without_name(xml: &Xml<'_>, node: Node<'_, '_>) -> String {
    let (start, end) = (xml.span(node).0, xml.start_tag_end(node) + 1);
    match node.attributes().find(|a| a.namespace().is_none() && a.name() == "name") {
        Some(name) => format!("{}name=\"\"{}", &xml.src[start..name.range().start], &xml.src[name.range().end..end]),
        None => xml.src[start..end].to_string(),
    }
}

/// What an edit does to the lines and the colour of a cell or paragraph.
#[derive(Clone, Default)]
struct Change {
    /// By [`SIDES`]: a line, or none.
    sides: [Option<bool>; 4],
    /// `none` or `#RRGGBB`.
    shading: Option<String>,
}

fn index_of(side: BorderSide) -> usize {
    SIDES.iter().position(|s| *s == side).unwrap_or(0)
}

/// Sets lines and colour of table cells and paragraphs. A line between two cells belongs to both, so the cell on its other side changes too.
pub(super) fn borders(work: &mut Work<'_>, ids: &[String], borders: Option<&[BorderSide]>, mode: BorderMode, shading: Option<&str>) -> DltResult<()> {
    if ids.is_empty() {
        return Err(DltError::invalid("give the paragraphs or table cells in paragraph_ids"));
    }
    if borders.is_none() && shading.is_none() {
        return Err(DltError::invalid("give borders or shading"));
    }
    let shading = shading.map(color).transpose()?;
    let (mut paragraphs, mut tables) = (Vec::new(), BTreeMap::new());
    for id in ids {
        match cells_of(work, id) {
            Some((host, cells)) => {
                let (_, chosen) = tables.entry(host.table.id.clone()).or_insert_with(|| (host, BTreeMap::new()));
                chosen.extend(cells.into_iter().map(|(row, cell)| ((row, cell.col as usize), cell)));
            }
            None => paragraphs.push(work.paragraph(id)?),
        }
        work.change(id);
    }
    // Toggled lines go when everything has all of them.
    let fills = tables.values().flat_map(|(_, cells)| cells.values().map(|cell| cell.border_fill)).chain(paragraphs.iter().map(|host| paragraph_fill(work, host.para.para_pr)));
    let every = borders.is_some_and(|sides| fills.map(|fill| lines_of(work, fill)).all(|has| sides.iter().all(|side| has[index_of(*side)])));
    let wanted = |side: BorderSide| {
        let named = borders?.contains(&side);
        match mode {
            BorderMode::Add => named.then_some(true),
            BorderMode::Toggle => named.then_some(!every),
            BorderMode::Replace => Some(named),
        }
    };
    let own = Change { sides: SIDES.map(wanted), shading };

    for (host, chosen) in tables.values() {
        let mut changes: BTreeMap<(usize, usize), (&PCell, Change)> = BTreeMap::new();
        // The new lines are set last: a line that one cell takes away and the next one sets stays.
        for line in [false, true] {
            for (side, _) in own.sides.iter().enumerate().filter(|(_, wanted)| **wanted == Some(line)) {
                for (at, cell) in beside(*host, chosen, side) {
                    changes.entry(at).or_insert_with(|| (cell, Change::default())).1.sides[side ^ 1] = Some(line);
                }
            }
            for (at, cell) in chosen {
                let change = &mut changes.entry(*at).or_insert_with(|| (cell, Change::default())).1;
                change.shading.clone_from(&own.shading);
                (0..4).filter(|side| own.sides[*side] == Some(line)).for_each(|side| change.sides[side] = Some(line));
            }
        }
        for (cell, change) in changes.values() {
            let fill = changed_fill(work, cell.border_fill, change, mode)?;
            let xml = &work.sections[host.section];
            work.section_edits[host.section].attr(xml, xml.node(&cell.key).ok_or_else(lost)?, "borderFillIDRef", fill)?;
        }
        work.loose.insert(host.table.id.clone());
    }
    for host in paragraphs {
        let fill = changed_fill(work, paragraph_fill(work, host.para.para_pr), &own, mode)?;
        let raw = work.shapes.raw(Shape::Para, host.para.para_pr).ok_or_else(|| diag::malformed("paragraph shape lost"))?;
        let raw = work.shapes.reshape(raw, |xml, node, edits| match child_el(node, NS_HH, "border") {
            Some(border) => edits.attr(xml, border, "borderFillIDRef", fill),
            None => {
                let end = xml.close_tag_start(node).ok_or_else(|| diag::unsupported("an empty paragraph shape cannot take a border"))?;
                edits.insert(end, format!(r#"<hh:border borderFillIDRef="{fill}" offsetLeft="0" offsetRight="0" offsetTop="0" offsetBottom="0" connect="0" ignoreMargin="0"/>"#));
                Ok(())
            }
        })?;
        let shape = work.shapes.intern(Shape::Para, &raw);
        let xml = &work.sections[host.section];
        work.section_edits[host.section].attr(xml, xml.node(&host.para.key).ok_or_else(lost)?, "paraPrIDRef", shape)?;
    }
    Ok(())
}

/// `none` or `#RRGGBB`.
fn color(value: &str) -> DltResult<String> {
    if value.eq_ignore_ascii_case("none") {
        return Ok("none".into());
    }
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DltError::invalid(format!("{value} is not a colour: give #RRGGBB or none")));
    }
    Ok(format!("#{}", digits.to_ascii_uppercase()))
}

/// The cells that have a line in common with the `side` of the `chosen` cells, for which the chosen cells take that whole line.
fn beside<'a>(host: TableHost<'a>, chosen: &BTreeMap<(usize, usize), &'a PCell>, side: usize) -> Vec<((usize, usize), &'a PCell)> {
    // The edge of a cell (row, column) on a side, and the lines along which it runs.
    let edge = |(r, c): (usize, usize), cell: &PCell, side: usize| {
        let (rows, columns) = (r..r + cell.row_span as usize, c..c + cell.col_span as usize);
        match SIDES[side] {
            BorderSide::Left => (columns.start, rows),
            BorderSide::Right => (columns.end, rows),
            BorderSide::Top => (rows.start, columns),
            BorderSide::Bottom => (rows.end, columns),
        }
    };
    let edges: Vec<_> = chosen.iter().map(|(at, cell)| edge(*at, cell, side)).collect();
    all_cells(host)
        .map(|(row, cell)| ((row, cell.col as usize), cell))
        .filter(|(at, cell)| {
            let (place, mut lines) = edge(*at, cell, side ^ 1);
            lines.all(|line| edges.iter().any(|(edge, along)| *edge == place && along.contains(&line)))
        })
        .collect()
}

/// The border fill of the paragraph shape `para_pr`.
fn paragraph_fill(work: &Work<'_>, para_pr: u32) -> Option<u32> {
    let node = work.header.doc.descendants().find(|n| is_el(*n, NS_HH, "paraPr") && work.header.attr_u32(*n, "id") == Some(para_pr))?;
    work.header.attr_u32(child_el(node, NS_HH, "border")?, "borderFillIDRef")
}

const NAMES: [&str; 4] = ["leftBorder", "rightBorder", "topBorder", "bottomBorder"];

/// Which sides of a border fill have a line, by [`SIDES`].
fn lines_of(work: &Work<'_>, fill: Option<u32>) -> [bool; 4] {
    let fill = fill.and_then(|id| work.header.doc.descendants().find(|n| is_el(*n, NS_HH, "borderFill") && work.header.attr_u32(*n, "id") == Some(id)));
    NAMES.map(|name| fill.and_then(|fill| child_el(fill, NS_HH, name)).and_then(|line| line.attribute("type")).is_some_and(|kind| kind != "NONE"))
}

/// The border fill `fill` with `change`. A line that is there keeps its look, unless the lines are replaced.
fn changed_fill(work: &mut Work<'_>, fill: Option<u32>, change: &Change, mode: BorderMode) -> DltResult<u32> {
    let raw = fill.and_then(|id| work.shapes.raw(Shape::Border, id)).unwrap_or(BLANK);
    let raw = work.shapes.reshape(raw, |xml, node, edits| {
        for (name, line) in NAMES.iter().zip(change.sides).filter_map(|(name, line)| Some((name, line?))) {
            let side = child_el(node, NS_HH, name).ok_or_else(|| diag::unsupported(format!("a border fill of the document has no hh:{name}")))?;
            let has = side.attribute("type").is_some_and(|kind| kind != "NONE");
            if line && has && mode != BorderMode::Replace {
                continue;
            }
            let (kind, width) = if line { ("SOLID", "0.12 mm") } else { ("NONE", "0.1 mm") };
            for (name, value) in [("type", kind), ("width", width), ("color", "#000000")] {
                edits.attr(xml, side, name, value)?;
            }
        }
        let Some(color) = &change.shading else { return Ok(()) };
        let brush = if color == "none" {
            String::new()
        } else {
            format!(r##"<hc:fillBrush><hc:winBrush faceColor="{color}" hatchColor="#000000" alpha="0"/></hc:fillBrush>"##)
        };
        match (child_el(node, NS_HC, "fillBrush"), xml.close_tag_start(node)) {
            (Some(old), _) => edits.replace(xml.span(old), brush),
            (None, Some(end)) => edits.insert(end, brush),
            (None, None) => return Err(diag::unsupported("an empty border fill cannot take a colour")),
        }
        Ok(())
    })?;
    Ok(work.shapes.intern(Shape::Border, &raw))
}
