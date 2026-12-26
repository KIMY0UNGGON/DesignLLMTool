//! Columns put into and taken out of a table (§8.3, §8.4 of docs/office/word-table-edit-model.md).

use super::*;

/// The most columns a Word table has.
const MOST_COLUMNS: usize = 63;

/// The cell properties a new column does not take from the cell it is a copy of.
const NOT_COPIED: [&str; 5] = ["w:vMerge", "w:noWrap", "w:tcMar", "w:tcFitText", "w:vAlign"];

impl<'t> TableXml<'t> {
    /// Word's Insert Columns Left (`at` is the first grid column of the cell with the caret) and Right (`at` is the grid column
    /// after that cell). Word counts cells, not grid columns, in every row: `count` copies of the row's cell number `at` go before
    /// it, and a row with fewer cells gets as many more copies of its last cell at its end.
    pub(super) fn insert_columns(&mut self, at: u32, count: u32, marks: &mut Option<Marks>) -> DltResult<()> {
        let (at, count) = (at as usize, count as usize);
        let grid = self.grid()?;
        if count == 0 {
            return Err(DltError::invalid("the number of new columns must be at least 1"));
        }
        if at > grid.len() {
            return Err(DltError::invalid(format!("column {at} is outside the table of {} columns", grid.len())));
        }
        let stripes = self.first_column_stripes();
        let mut widths = self.widths(&grid);
        for (row, widths) in self.rows.iter_mut().zip(&mut widths) {
            let cells = row.cells.len();
            let place = at.min(cells);
            let from = place.min(cells - 1);
            let mut source = row.cells[from].clone();
            source.pr.remove(&NOT_COPIED);
            if place > 0 && place < cells {
                // The line between the new cell and its source is the source's left one.
                if let Some(borders) = line_copied(self.tree, &source, "left", "right")? {
                    source.pr.set("w:tcBorders", borders);
                }
            }
            row.raw = None;
            for _ in 0..count + at.saturating_sub(cells) {
                let mut cell = source.clone();
                empty_cell(self.tree, &mut cell, marks.as_mut())?;
                row.cells.insert(place, cell);
                widths.insert(place, widths[from.min(widths.len() - 1)]);
            }
        }
        let auto_stays = at == 0;
        let new = self.regrid(&widths)?;
        self.fit_table(&grid, &new, &widths, auto_stays, marks);
        self.restripe_first_column(&stripes);
        Ok(())
    }

    /// Word's Delete Columns on the grid columns `at..at + count`: every cell over one of them goes. Returns the cells taken out.
    pub(super) fn delete_columns(&mut self, at: u32, count: u32, marks: &mut Option<Marks>) -> DltResult<Vec<Node<'t, 't>>> {
        let (at, count) = (at as usize, count as usize);
        let grid = self.grid()?;
        if count == 0 || at + count > grid.len() {
            return Err(DltError::invalid(format!("columns {at} to {} are outside the table of {} columns", at + count, grid.len())));
        }
        let goes = |cell: &CellXml<'_>| cell.start < at + count && cell.start + cell.span() > at;
        if self.rows.iter().all(|r| r.cells.iter().all(goes)) {
            return Err(DltError::unsupported("these are all the columns of the table; delete the table instead"));
        }
        if let Some(row) = self.rows.iter().position(|r| r.cells.iter().all(goes)) {
            return Err(DltError::unsupported(format!("row {row} would lose all its cells; delete that row first")));
        }
        let removed: Vec<Node<'t, 't>> = self.rows.iter().flat_map(|r| &r.cells).filter(|c| goes(c)).filter_map(|c| c.node).collect();
        let mut open = open_marks(self.tree, &removed)?.into_iter();
        let stripes = self.first_column_stripes();
        let mut widths = self.widths(&grid);
        for (row, widths) in self.rows.iter_mut().zip(&mut widths) {
            let (mut lead, mut cells, mut kept) = (String::new(), Vec::new(), Vec::new());
            for (mut cell, width) in std::mem::take(&mut row.cells).into_iter().zip(widths.iter()) {
                if goes(&cell) {
                    lead.push_str(cell.lead.trim());
                    lead.push_str(&open.next().unwrap_or_default());
                    row.raw = None;
                } else {
                    cell.lead.insert_str(0, &std::mem::take(&mut lead));
                    cells.push(cell);
                    kept.push(*width);
                }
            }
            row.tail.insert_str(0, &lead);
            (row.cells, *widths) = (cells, kept);
        }
        let new = self.regrid(&widths)?;
        self.fit_table(&grid, &new, &widths, true, marks);
        self.restripe_first_column(&stripes);
        Ok(removed)
    }

    /// The widths of the grid columns, when every row covers them all.
    pub(super) fn grid(&self) -> DltResult<Vec<i64>> {
        let grid: Vec<i64> = child_of(self.node, "tblGrid")
            .into_iter()
            .flat_map(elements)
            .filter(|n| is_w(*n, "gridCol"))
            .filter_map(|n| w_attr(n, "w").and_then(crate::units::parse_int))
            .collect();
        if grid.is_empty() || grid.iter().any(|w| *w <= 0) {
            return Err(DltError::unsupported("the table has no column widths (w:tblGrid); set the widths before editing its columns"));
        }
        for (index, row) in self.rows.iter().enumerate() {
            let end = row.cells.last().map_or(0, |c| c.start + c.span());
            if row.before > 0 || end != grid.len() {
                return Err(DltError::unsupported(format!(
                    "row {index} does not cover every column of the table (w:gridBefore or w:gridAfter); columns of such a table cannot be inserted, deleted or split"
                )));
            }
        }
        Ok(grid)
    }

    /// The width of each cell of each row on the grid.
    pub(super) fn widths(&self, grid: &[i64]) -> Vec<Vec<i64>> {
        self.rows.iter().map(|r| r.cells.iter().map(|c| grid[c.start..c.start + c.span()].iter().sum()).collect()).collect()
    }

    /// Fits the cells to the grid that their `widths` need, a column at every cell edge of any row: the spans, and the columns that
    /// a shorter row leaves empty. Returns the widths of the grid columns.
    pub(super) fn regrid(&mut self, widths: &[Vec<i64>]) -> DltResult<Vec<i64>> {
        let mut edges = BTreeSet::new();
        for row in widths {
            row.iter().fold(0, |x, w| {
                edges.insert(x + w);
                x + w
            });
        }
        let edges: Vec<i64> = edges.into_iter().collect();
        if edges.len() > MOST_COLUMNS {
            return Err(DltError::unsupported(format!("the table would have {} columns; Word tables have at most {MOST_COLUMNS}", edges.len())));
        }
        for (row, widths) in self.rows.iter_mut().zip(widths) {
            let (mut x, mut start) = (0, 0);
            for (cell, width) in row.cells.iter_mut().zip(widths) {
                x += width;
                let end = edges.partition_point(|e| *e <= x);
                if cell.span() != end - start {
                    cell.set_span(end - start);
                    row.raw = None;
                }
                cell.start = start;
                start = end;
            }
            if start < edges.len() {
                row.pr.set("w:gridAfter", format!(r#"<w:gridAfter w:val="{}"/>"#, edges.len() - start));
                row.pr.set("w:wAfter", format!(r#"<w:wAfter w:w="{}" w:type="dxa"/>"#, edges[edges.len() - 1] - x));
                row.raw = None;
            }
        }
        if self.rows.windows(2).any(|pair| {
            pair[1].cells.iter().filter(|c| c.merge() == Merge::Continued).any(|c| !pair[0].cells.iter().any(|a| a.start == c.start && a.span() == c.span() && a.merge() != Merge::None))
        }) {
            return Err(DltError::unsupported("the rows have different numbers of cells, and the cells merged over rows would come apart; split them first"));
        }
        Ok(edges.iter().scan(0, |x, e| Some(e - std::mem::replace(x, *e))).collect())
    }

    /// Fits the table to its `new` grid after its columns changed from the `old` one: the width of the table, unless it is automatic
    /// and `auto_stays`, and cell widths in percent.
    fn fit_table(&mut self, old: &[i64], new: &[i64], widths: &[Vec<i64>], auto_stays: bool, marks: &mut Option<Marks>) {
        let (before, total) = (old.iter().sum::<i64>(), new.iter().sum::<i64>());
        let kinds: BTreeSet<String> = self.rows.iter().flat_map(|r| &r.cells).map(|c| c.width_kind()).collect();
        let all = |kind: &str| kinds.len() == 1 && kinds.contains(kind);
        if all("pct") {
            for (row, widths) in self.rows.iter_mut().zip(widths) {
                row.raw = None;
                for (cell, width) in row.cells.iter_mut().zip(widths) {
                    cell.pr.set("w:tcW", format!(r#"<w:tcW w:w="{}" w:type="pct"/>"#, share(5_000 * width, total)));
                    cell.raw = None;
                }
            }
        }
        let mut properties = Props::read(self.tree, child_of(self.node, "tblPr"), "w:tblPr");
        let former = properties.current();
        let (kind, value) = child_of(self.node, "tblPr")
            .and_then(|pr| child_of(pr, "tblW"))
            .map_or(("auto", 0), |n| (w_attr(n, "type").unwrap_or("dxa"), w_attr(n, "w").and_then(crate::units::parse_int).unwrap_or(0)));
        match kind {
            "pct" => properties.set("w:tblW", format!(r#"<w:tblW w:w="{}" w:type="pct"/>"#, share(value * total, before))),
            "dxa" => properties.set("w:tblW", format!(r#"<w:tblW w:w="{total}" w:type="dxa"/>"#)),
            _ if !auto_stays && all("dxa") => properties.set("w:tblW", format!(r#"<w:tblW w:w="{total}" w:type="dxa"/>"#)),
            _ => {}
        }
        self.set_grid(new, marks.as_mut());
        if let Some(marks) = marks {
            properties.track(&former, marks);
            self.track_cells(marks);
        }
        self.set_head("tblPr", &properties.xml());
    }

    /// Writes the widths of the grid columns. A former grid of a tracked change stays; `marks` tracks this one, for which Word
    /// writes the new grid.
    pub(super) fn set_grid(&mut self, grid: &[i64], marks: Option<&mut Marks>) {
        let columns: String = grid.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
        let mut change = child_of(self.node, "tblGrid").and_then(|g| child_of(g, "tblGridChange")).map(|n| text(self.tree, n)).unwrap_or_default();
        if let (Some(marks), true) = (marks, change.is_empty()) {
            change = format!(r#"<w:tblGridChange w:id="{}"><w:tblGrid>{columns}</w:tblGrid></w:tblGridChange>"#, marks.next);
            marks.next += 1;
        }
        self.set_head("tblGrid", &format!("<w:tblGrid>{columns}{change}</w:tblGrid>"));
    }

    /// Word tracks a change of the columns as one of the properties of every row and cell, whose former state is the new one.
    fn track_cells(&mut self, marks: &mut Marks) {
        for row in &mut self.rows {
            row.raw = None;
            if !row.exceptions.parts.is_empty() {
                let now = row.exceptions.current();
                row.exceptions.track(&now, marks);
            }
            if !row.pr.parts.is_empty() {
                let mut former = row.pr.clone();
                former.remove(&["w:wAfter"]);
                row.pr.track(&former.current(), marks);
            }
            for cell in &mut row.cells {
                let now = cell.pr.current();
                cell.pr.track(&now, marks);
                cell.raw = None;
            }
        }
    }

    /// Puts `markup` in the place of the table's `w:tblPr` or `w:tblGrid`; the later one first.
    fn set_head(&mut self, name: &str, markup: &str) {
        if let Some(node) = child_of(self.node, name) {
            let (span, origin) = (self.tree.span(node), self.tree.span(self.node).start);
            self.head.replace_range(span.start - origin..span.end - origin, markup);
        }
    }

    /// The `w:cnfStyle` of the first cell of each row, when the file has them.
    pub(super) fn first_column_stripes(&self) -> Vec<Option<String>> {
        let found: Vec<Option<String>> =
            self.rows.iter().map(|r| r.cells.first()?.pr.get("w:cnfStyle").map(|b| String::from_utf8_lossy(b).into_owned())).collect();
        if found.iter().all(Option::is_none) { Vec::new() } else { found }
    }

    /// The first column's `w:cnfStyle` stays with the first cell (§8.6): a cell that comes there takes it and its paragraphs lose
    /// the row's, and the cell that leaves the place gets the row's.
    pub(super) fn restripe_first_column(&mut self, old: &[Option<String>]) {
        for (row, first) in self.rows.iter_mut().zip(old) {
            let Some(first) = first else { continue };
            let stripe = row.pr.get("w:cnfStyle").map_or_else(|| PLAIN_STRIPE.to_string(), |b| String::from_utf8_lossy(b).into_owned());
            for (index, cell) in row.cells.iter_mut().enumerate() {
                let has = cell.pr.get("w:cnfStyle").map(String::from_utf8_lossy).as_deref() == Some(first.as_str());
                if has == (index == 0) {
                    continue;
                }
                if index == 0 {
                    cell.pr.set("w:cnfStyle", first.as_str());
                    cell.restripe(None);
                } else {
                    cell.pr.remove(&["w:cnfStyle"]);
                    cell.restripe(Some(&stripe));
                }
                (cell.raw, row.raw) = (None, None);
            }
        }
    }
}

impl CellXml<'_> {
    fn restripe(&mut self, stripe: Option<&str>) {
        for piece in self.body.iter_mut().filter(|p| p.paragraph) {
            piece.markup = striped(&piece.markup, stripe);
        }
    }
}
