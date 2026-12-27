//! One cell cut into several (§8.9 of docs/office/word-table-edit-model.md).

use designllm_contracts::{EngineAdapter, SplitInto, EMU_PER_TWIP};

use super::*;
use crate::styles::{CellPlace, StyleTable, TableLook};

/// The most rows and columns a cell is split into.
const MOST_PARTS: u32 = 63;

impl<'t> TableXml<'t> {
    /// Word's Split Cells on the cell of row `row` that starts at grid column `column`. Word tracks nothing of it, also with Track
    /// Changes on. `laid_out` gives the height of that row on the page in twips, without its lines.
    pub(super) fn split_cell(
        &mut self,
        row: u32,
        column: u32,
        into: SplitInto,
        styles: &StyleTable,
        laid_out: &dyn Fn() -> DltResult<i64>,
    ) -> DltResult<()> {
        if !(1..=MOST_PARTS).contains(&into.rows) || !(1..=MOST_PARTS).contains(&into.columns) || (into.rows, into.columns) == (1, 1) {
            return Err(DltError::invalid(format!("a cell is split into 1 to {MOST_PARTS} rows and 1 to {MOST_PARTS} columns, at least two cells")));
        }
        let grid = self.grid()?;
        let (row, place) = self.cell_at(row, column).ok_or_else(|| DltError::invalid(format!("no cell starts at row {row}, column {column}")))?;
        let cell = &self.rows[row].cells[place];
        let (rows, columns) = (into.rows as usize, into.columns as usize);
        if cell.span() > 1 || cell.merge() != Merge::None {
            return self.split_merged(row, place, rows, columns, &grid);
        }
        if self.widths(&grid)[row][place] < columns as i64 {
            return Err(DltError::unsupported(format!("the cell is too narrow for {columns} columns")));
        }
        // Word divides the row first: the cells below take the first paragraph's properties, those beside the last one's.
        if rows > 1 {
            let stripes = self.stripes();
            let heights = self.split_heights(row, rows, laid_out)?;
            let fills = self.style_fills(row, grid.len(), styles);
            self.split_down(row, place, &heights, &fills)?;
            self.restripe(&stripes);
        }
        if columns > 1 {
            let stripes = self.first_column_stripes();
            let mut widths = self.widths(&grid);
            for (index, widths) in widths.iter_mut().enumerate().skip(row).take(rows) {
                self.split_across(index, place, columns, widths)?;
            }
            let grid = self.regrid(&widths)?;
            self.set_grid(&grid, None);
            self.restripe_first_column(&stripes);
        }
        Ok(())
    }

    /// Splits a merged cell in the ways measured in Word (§3): one merged over `rows` rows and no columns back into its rows, one
    /// merged over rows only into columns through all of them, and one merged over columns only at lines the grid already has.
    fn split_merged(&mut self, row: usize, place: usize, rows: usize, columns: usize, grid: &[i64]) -> DltResult<()> {
        let refused = |how: &str| Err(DltError::unsupported(format!("the cell is a merged one, and {how}")));
        let (span, start, merge) = (self.rows[row].cells[place].span(), self.rows[row].cells[place].start, self.rows[row].cells[place].merge());
        if merge == Merge::Continued {
            return refused("this row is not its first; give the row it starts in");
        }
        if span > 1 && merge != Merge::None {
            return refused("it is merged over both rows and columns, which cannot be split");
        }
        let goes_on = |index: &usize| self.rows[*index].cells.iter().any(|c| c.start == start && c.merge() == Merge::Continued);
        let height = if merge == Merge::Head { 1 + (row + 1..self.rows.len()).take_while(goes_on).count() } else { 1 };
        if rows > 1 {
            if span > 1 || columns > 1 || rows != height {
                return refused(&format!("it can be split into rows only as the {height} rows it covers, one column wide"));
            }
            for index in row..row + rows {
                self.set_merge(index, start, Merge::None);
            }
            return Ok(());
        }
        let mut widths = self.widths(grid);
        let whole = widths[row][place];
        if whole < columns as i64 {
            return Err(DltError::unsupported(format!("the cell is too narrow for {columns} columns")));
        }
        if span > 1 {
            let lines: BTreeSet<i64> = grid[start..start + span].iter().scan(0, |x, w| { *x += w; Some(*x) }).collect();
            if !(1..=columns as i64).all(|k| lines.contains(&(whole * k / columns as i64))) {
                return refused(&format!("{columns} equal columns do not fall on the columns it covers"));
            }
        }
        let stripes = self.first_column_stripes();
        for (index, row_widths) in widths.iter_mut().enumerate().skip(row).take(height) {
            let place = self.rows[index].cells.iter().position(|c| c.start == start).ok_or_else(|| DltError::new(ErrorCode::IntegrityError, "a merged cell has no cell in one of its rows"))?;
            self.split_across(index, place, columns, row_widths)?;
        }
        let grid = self.regrid(&widths)?;
        self.set_grid(&grid, None);
        self.restripe_first_column(&stripes);
        Ok(())
    }

    /// The cell becomes `columns` cells beside each other: equal widths, and the paragraphs shared among them. `widths` are those of
    /// the row's cells.
    fn split_across(&mut self, row: usize, place: usize, columns: usize, widths: &mut Vec<i64>) -> DltResult<()> {
        let whole = widths[place];
        let mut source = self.rows[row].cells[place].clone();
        let body = std::mem::take(&mut source.body);
        // A cell without a paragraph of its own gets an empty one with the last paragraph's properties.
        let empty = match source.node {
            Some(node) => empty_paragraph(self.tree, elements(node).into_iter().rfind(|n| is_w(*n, "p")), true, true, None),
            None => body.iter().map(|p| p.markup.as_str()).collect(),
        };
        let edge = |k: usize| whole * k as i64 / columns as i64;
        let mut parts = Vec::with_capacity(columns);
        for (k, body) in distributed(body, columns)?.into_iter().enumerate() {
            let mut cell = source.clone();
            if k > 0 {
                cell.pr.remove(&["w:hideMark", "w:noWrap", "w:tcMar", "w:tcPrChange", "w:cellIns", "w:cellDel", "w:cellMerge"]);
                cell.lead = String::new();
                cell.open = "<w:tc>".into();
                (cell.node, cell.origin) = (None, None);
            }
            cell.body = if body.is_empty() { vec![Piece { paragraph: true, markup: empty.clone() }] } else { body };
            cell.raw = None;
            cell.set_share(edge(k + 1) - edge(k), whole);
            parts.push(cell);
        }
        widths.splice(place..=place, (0..columns).map(|k| edge(k + 1) - edge(k)));
        self.rows[row].cells.splice(place..=place, parts);
        self.rows[row].raw = None;
        Ok(())
    }

    /// The shading the table style paints each cell of row `row` with, for the cells without one of their own that no merge holds.
    fn style_fills(&self, row: usize, cols: usize, styles: &StyleTable) -> Vec<Option<String>> {
        let look = TableLook::word_shading(child_of(self.node, "tblPr"));
        let cells = &self.rows[row].cells;
        let place = |index: usize, cell: &CellXml<'_>| CellPlace {
            row,
            row_end: row + 1,
            col: cell.start,
            col_end: cell.start + cell.span(),
            rows: self.rows.len(),
            cols,
            index,
            count: cells.len(),
        };
        cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let free = cell.merge() == Merge::None && cell.pr.get("w:shd").is_none();
                let color = free.then(|| styles.cell_shading(&look, place(index, cell))).flatten()?;
                Some(format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{}"/>"#, color.trim_start_matches('#')))
            })
            .collect()
    }

    /// The row becomes one row for each of `heights`: the cell at `split` gets empty cells below, and every other cell goes on
    /// through the new rows. The new cells keep the colour the table style gave the row (`fills`) as their own.
    fn split_down(&mut self, row: usize, split: usize, heights: &[String], fills: &[Option<String>]) -> DltResult<()> {
        let mut source = self.rows[row].clone();
        source.lead = String::new();
        source.open = "<w:tr>".into();
        source.tail = "</w:tr>".into();
        (source.raw, source.node, source.origin) = (None, None, None);
        source.exceptions.remove(&["w:tblPrExChange"]);
        source.pr.remove(&["w:trPrChange"]);
        // In the last row of the table every new cell but the last closes with its own top line, as for a row put below it (§8.1).
        let closed = if row + 1 == self.rows.len() { line_copied(self.tree, &source.cells[split], "top", "bottom")? } else { None };
        let mut new = Vec::with_capacity(heights.len() - 1);
        for (index, height) in heights.iter().enumerate().skip(1) {
            let mut below = source.clone();
            below.pr.set("w:trHeight", height.as_str());
            for (place, cell) in below.cells.iter_mut().enumerate() {
                empty_cell(self.tree, cell, None)?;
                if let Some(fill) = &fills[place] {
                    cell.pr.set("w:shd", fill.as_str());
                }
                if place != split {
                    cell.set_merge(Merge::Continued);
                    // The merged cell has its top line in its first row and its bottom line in its last one.
                    cell.drop_line("w:top");
                    if index + 1 < heights.len() {
                        cell.drop_line("w:bottom");
                    }
                } else if let (Some(borders), true) = (&closed, index + 1 < heights.len()) {
                    cell.pr.set("w:tcBorders", borders.as_str());
                }
            }
            new.push(below);
        }
        let first = &mut self.rows[row];
        first.raw = None;
        first.pr.set("w:trHeight", heights[0].as_str());
        if let Some(borders) = &closed {
            first.cells[split].pr.set("w:tcBorders", borders.as_str());
            first.cells[split].raw = None;
        }
        for (_, cell) in first.cells.iter_mut().enumerate().filter(|(place, _)| *place != split) {
            match cell.merge() {
                Merge::None => cell.set_merge(Merge::Head),
                Merge::Head => {}
                Merge::Continued => cell.drop_line("w:top"),
            }
            cell.drop_line("w:bottom");
        }
        self.rows.splice(row + 1..row + 1, new);
        Ok(())
    }

    /// The `w:trHeight` of each of the `rows` rows that row `row` becomes. Word shares the height of the row among them; of an
    /// exact row the first new one becomes an at-least row.
    fn split_heights(&self, row: usize, rows: usize, laid_out: &dyn Fn() -> DltResult<i64>) -> DltResult<Vec<String>> {
        let given = self.rows[row].pr.get("w:trHeight").map(|b| String::from_utf8_lossy(b).into_owned());
        let exact = given.as_deref().filter(|h| attribute(h, "w:hRule").as_deref() == Some("exact")).and_then(|h| attribute(h, "w:val")?.trim().parse::<i64>().ok());
        let total = match exact {
            Some(height) => tens(height - 15),
            None => laid_out()?,
        }
        .max(rows as i64);
        let (share, rest) = (total / rows as i64, total % rows as i64);
        Ok((0..rows as i64)
            .map(|k| {
                let rule = if exact.is_some() && k > 0 { r#" w:hRule="exact""# } else { "" };
                format!(r#"<w:trHeight w:val="{}"{rule}/>"#, share + i64::from(k < rest))
            })
            .collect())
    }
}

impl CellXml<'_> {
    /// Gives the cell `part` of the width of the cell of width `whole` it comes from.
    fn set_share(&mut self, part: i64, whole: i64) {
        let old = self.pr.get("w:tcW").and_then(|b| attribute(&String::from_utf8_lossy(b), "w:w")?.trim().parse::<i64>().ok());
        match (self.width_kind().as_str(), old) {
            ("dxa", Some(_)) => self.pr.set("w:tcW", format!(r#"<w:tcW w:w="{part}" w:type="dxa"/>"#)),
            ("pct", Some(old)) => self.pr.set("w:tcW", format!(r#"<w:tcW w:w="{}" w:type="pct"/>"#, share(old * part, whole))),
            _ => {}
        }
    }

    /// Takes one line out of the cell's own borders.
    fn drop_line(&mut self, side: &str) {
        let Some(markup) = self.pr.get("w:tcBorders").map(|b| String::from_utf8_lossy(b).into_owned()) else { return };
        let kept = without_child(&markup, side);
        if kept.len() != markup.len() {
            if kept.contains("<w:tcBorders></w:tcBorders>") { self.pr.remove(&["w:tcBorders"]) } else { self.pr.set("w:tcBorders", kept) }
            self.raw = None;
        }
    }
}

/// `markup` without its child element `name`, which has no content.
fn without_child(markup: &str, name: &str) -> String {
    let Some(start) = [" ", "/"].iter().find_map(|next| markup.find(&format!("<{name}{next}"))) else { return markup.to_string() };
    let Some(end) = markup[start..].find('>').map(|at| start + at + 1) else { return markup.to_string() };
    let rest = &markup[end..];
    let rest = if markup[start..end].ends_with("/>") { rest } else { rest.trim_start().strip_prefix(&format!("</{name}>")).unwrap_or(rest) };
    format!("{}{rest}", &markup[..start])
}

/// Word's sharing of a cell's paragraphs among `columns` cells: in order, as evenly as they go, the first cells one more.
fn distributed(body: Vec<Piece>, columns: usize) -> DltResult<Vec<Vec<Piece>>> {
    let count = body.iter().filter(|p| p.paragraph).count();
    let mut out = vec![Vec::new(); columns];
    let (mut done, mut waiting) = (0, Vec::new());
    for piece in body {
        if !piece.paragraph {
            if ["<w:tbl", "<w:sdt", "<w:customXml", "<w:altChunk"].iter().any(|block| piece.markup.contains(block)) {
                return Err(DltError::unsupported("the cell holds a nested table or content control; it can be split into rows but not into columns"));
            }
            waiting.push(piece);
            continue;
        }
        let (each, more) = (count / columns, count % columns);
        let column = if done < more * (each + 1) { done / (each + 1) } else { more + (done - more * (each + 1)) / each.max(1) };
        out[column].append(&mut waiting);
        out[column].push(piece);
        done += 1;
    }
    // Range marks after the last paragraph stay behind it.
    if let Some(last) = out.iter_mut().rev().find(|cell| !cell.is_empty()) {
        last.append(&mut waiting);
    }
    Ok(out)
}

/// `twips` rounded to tens, halves to the even ten.
fn tens(twips: i64) -> i64 {
    let (whole, rest) = (twips.div_euclid(10), twips.rem_euclid(10));
    10 * (whole + i64::from(rest > 5 || rest == 5 && whole % 2 != 0))
}

/// The height in twips of the row that the cell `at` (row, place in the model's row) of the table is in, as the product lays the
/// document out, without the cell margins and the parts of the lines above (`lines.0`) and below it (`lines.1`, EMU) that the row
/// holds: `w:trHeight` leaves those out.
pub(super) fn laid_out_height(engine: &DocxEngine, artifact: &Artifact, table_id: &str, at: (usize, usize), lines: (i64, i64), context: &EngineContext<'_>) -> DltResult<i64> {
    let missing = || DltError::new(ErrorCode::NotFound, format!("table {table_id} was not found in the document"));
    let mut document = document_of(artifact)?.clone();
    let row = flow::tree::find_table_mut(&mut document, table_id).and_then(|t| t.rows.get(at.0)).ok_or_else(missing)?;
    let cell = &row.get(at.1).ok_or_else(missing)?.id;
    let margin = |side: fn(&TableCell) -> Option<i64>, ends: bool| row.iter().filter(|c| !ends || c.row_span == 1).filter_map(side).max().unwrap_or(0);
    let margins = margin(|c| c.padding.top, false) + margin(|c| c.padding.bottom, true);
    let scene = engine.layout(artifact, context)?;
    let height: i64 = scene.pages.iter().flat_map(|p| &p.source_map).filter(|r| &r.node_id == cell).map(|r| r.bounds.height).sum();
    if height <= 0 {
        return Err(DltError::unsupported("the row of the cell is not on a page, so its height is unknown; it cannot be split into rows"));
    }
    let inside = height - margins - lines.0 / 2 - (lines.1 - lines.1 / 2);
    // Round directly to ten twips. Rounding first to one twip makes 2165.03 an even tie (split_paras).
    Ok((inside as f64 / (10 * EMU_PER_TWIP) as f64).round_ties_even() as i64 * 10)
}

/// The layout widths of the lines above and below row `row` of a table (EMU).
pub(super) fn row_lines(table: Node<'_, '_>, styles: &StyleTable, row: usize) -> (i64, i64) {
    let flags = crate::table_rows::table_flags(table, styles);
    (flags.lines.get(row).copied().unwrap_or(0), flags.lines.get(row + 1).copied().unwrap_or(0))
}
