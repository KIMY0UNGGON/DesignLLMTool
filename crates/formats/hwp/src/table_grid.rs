//! Hangul's table grid under merge, and row and column insert and delete. The HWP and HWPX engines share these rules.
//! Measured with Hangul 11 (docs/office/hangul-table-model.md, tests/hangul-oracle/hangul_table_model.py):
//!
//! - A merge takes the rectangle that holds the first and the last cell of the asked area. A cell that this rectangle
//!   cuts refuses the merge.
//! - A line on which no cell starts goes, and its size is added to the line before it. Hangul does not open an HWPX with
//!   such a row.
//! - An inserted line copies the line it is inserted before; at the end of the table, the last line. A new cell has the
//!   format, and across the line the span and the size, of the cell that lies on the copied line. A merged cell that
//!   crosses the insertion point grows and takes the place of the new cells.
//! - Deleted lines shrink the merged cells that cross them. A merged cell that starts on them keeps its content.
//! - A split of a cell that no merge made cuts it into equal parts, the last one with the rest. The new lines go through
//!   this cell only: a cell that they would cut reaches over more lines, and the table keeps its size.
//! - The height of a row is that of its cells. A merged cell that reaches over the row changes by the difference.
//!
//! "Line" is a row or a column. Sizes are HWPUNIT, or any other unit used throughout.

/// Where a cell of the grid comes from: a cell of the table before the edit, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The cell itself.
    Kept(usize),
    /// A new empty cell with the format of this one.
    Copied(usize),
}

/// Position, size and extent of a cell along one axis: the first line, how many lines, and the size over them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub at: usize,
    pub lines: usize,
    pub size: i64,
}

impl Span {
    fn end(self) -> usize {
        self.at + self.lines
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridCell {
    pub row: Span,
    pub column: Span,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Rows,
    Columns,
}

impl GridCell {
    fn along(&self, axis: Axis) -> Span {
        match axis {
            Axis::Rows => self.row,
            Axis::Columns => self.column,
        }
    }

    fn along_mut(&mut self, axis: Axis) -> &mut Span {
        match axis {
            Axis::Rows => &mut self.row,
            Axis::Columns => &mut self.column,
        }
    }

    fn covers(&self, row: usize, column: usize) -> bool {
        (self.row.at..self.row.end()).contains(&row) && (self.column.at..self.column.end()).contains(&column)
    }
}

/// A complete table grid: every position lies in exactly one cell. Cells are in row-major order of their first position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    pub row_heights: Vec<i64>,
    pub column_widths: Vec<i64>,
    pub cells: Vec<GridCell>,
}

/// The merged rectangle, in lines before the edit: the cell that holds it now, and the cells that went into it, in
/// reading order. The cells are numbers of cells before the edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub anchor: usize,
    pub covered: Vec<usize>,
    /// First row and column of the rectangle.
    pub at: (usize, usize),
    /// Number of rows and columns of the rectangle.
    pub lines: (usize, usize),
}

/// The size of each of `count` lines from the cells `(first line, lines, size)` that lie on them. A cell on one line gives
/// that line's size (the first such cell). The other lines follow from the merged cells, narrow ones first: when a cell
/// starts on every line and the sizes add up, a cell that ends after a line leaves only that line open. `None`: no cell
/// tells the size.
pub fn line_sizes(count: usize, cells: &[(usize, usize, i64)]) -> Vec<Option<i64>> {
    let mut sizes: Vec<Option<i64>> = vec![None; count];
    let mut cells: Vec<_> = cells.iter().copied().filter(|&(at, lines, size)| lines > 0 && at + lines <= count && size > 0).collect();
    for &(at, _, size) in cells.iter().filter(|cell| cell.1 == 1) {
        sizes[at].get_or_insert(size);
    }
    if sizes.iter().all(Option::is_some) {
        return sizes;
    }
    // What a merged cell leaves for the lines of it that are still unknown.
    let rest = |sizes: &[Option<i64>], (at, lines, size): (usize, usize, i64)| -> (Vec<usize>, i64) {
        let unknown = (at..at + lines).filter(|&line| sizes[line].is_none()).collect();
        (unknown, size - sizes[at..at + lines].iter().flatten().sum::<i64>())
    };
    cells.sort_by_key(|&(at, lines, _)| (lines, at));
    let settle = |sizes: &mut Vec<Option<i64>>| loop {
        let found = cells.iter().find_map(|&cell| match rest(sizes, cell) {
            (unknown, left) if unknown.len() == 1 && left > 0 => Some((unknown[0], left)),
            _ => None,
        });
        match found {
            Some((line, size)) => sizes[line] = Some(size),
            None => break,
        }
    };
    // Lines that no cell edge separates share what is left.
    loop {
        settle(&mut sizes);
        let Some((unknown, left)) = cells.iter().map(|&cell| rest(&sizes, cell)).find(|(unknown, left)| !unknown.is_empty() && *left >= unknown.len() as i64) else { break };
        let share = left / unknown.len() as i64;
        for (i, &line) in unknown.iter().enumerate() {
            sizes[line] = Some(if i == 0 { left - share * (unknown.len() as i64 - 1) } else { share });
        }
    }
    sizes
}

impl Grid {
    /// The grid of a table of `rows` x `columns` with `cells` as `(row, column)` spans. A cell's number is its index.
    pub fn new(rows: usize, columns: usize, cells: &[(Span, Span)]) -> Result<Self, &'static str> {
        let mut covered = vec![false; rows * columns];
        for (row, column) in cells {
            if row.lines == 0 || column.lines == 0 || row.end() > rows || column.end() > columns {
                return Err("a table cell extends beyond the table");
            }
            for r in row.at..row.end() {
                for flag in &mut covered[r * columns + column.at..r * columns + column.end()] {
                    if std::mem::replace(flag, true) {
                        return Err("table cells overlap");
                    }
                }
            }
        }
        if covered.is_empty() || covered.contains(&false) {
            return Err("a table grid position has no cell");
        }
        let sizes = |count: usize, spans: Vec<Span>| -> Vec<i64> {
            let spans: Vec<_> = spans.into_iter().map(|span| (span.at, span.lines, span.size)).collect();
            line_sizes(count, &spans).into_iter().map(|size| size.unwrap_or(0)).collect()
        };
        let mut grid = Grid {
            row_heights: sizes(rows, cells.iter().map(|cell| cell.0).collect()),
            column_widths: sizes(columns, cells.iter().map(|cell| cell.1).collect()),
            cells: cells.iter().enumerate().map(|(i, &(row, column))| GridCell { row, column, source: Source::Kept(i) }).collect(),
        };
        grid.sort();
        Ok(grid)
    }

    /// Index of the original cell containing this position, including a covered position.
    pub fn original_at(&self, row: usize, column: usize) -> Option<usize> {
        match self.cells.iter().find(|cell| cell.covers(row, column))?.source {
            Source::Kept(index) => Some(index),
            Source::Copied(_) => None,
        }
    }

    fn sort(&mut self) {
        self.cells.sort_by_key(|cell| (cell.row.at, cell.column.at));
    }

    fn sizes(&mut self, axis: Axis) -> &mut Vec<i64> {
        match axis {
            Axis::Rows => &mut self.row_heights,
            Axis::Columns => &mut self.column_widths,
        }
    }

    /// Merges the area `rows` x `columns` from (`row`, `column`).
    pub fn merge(&mut self, (row, column): (usize, usize), (rows, columns): (usize, usize)) -> Result<Merged, &'static str> {
        if rows == 0 || columns == 0 || (rows == 1 && columns == 1) {
            return Err("select a merged cell or a rectangle of at least two cells");
        }
        if row + rows > self.row_heights.len() || column + columns > self.column_widths.len() {
            return Err("the merge area is outside the table");
        }
        let at = |r: usize, c: usize| self.cells.iter().find(|cell| cell.covers(r, c)).copied().ok_or("a table grid position has no cell");
        let (first, last) = (at(row, column)?, at(row + rows - 1, column + columns - 1)?);
        let span = |axis: Axis| {
            let (a, b) = (first.along(axis), last.along(axis));
            let start = a.at.min(b.at);
            (start, a.end().max(b.end()) - start)
        };
        let ((r0, h), (c0, w)) = (span(Axis::Rows), span(Axis::Columns));
        let (mut inside, mut outside) = (Vec::new(), Vec::new());
        for cell in &self.cells {
            let meets = cell.row.at < r0 + h && cell.row.end() > r0 && cell.column.at < c0 + w && cell.column.end() > c0;
            if !meets {
                outside.push(*cell);
            } else if cell.row.at < r0 || cell.row.end() > r0 + h || cell.column.at < c0 || cell.column.end() > c0 + w {
                return Err("the merge area cuts through a merged cell");
            } else {
                inside.push(*cell);
            }
        }
        let number = |cell: &GridCell| match cell.source {
            Source::Kept(i) | Source::Copied(i) => i,
        };
        // The first cell in reading order starts at the top left of the rectangle, because no cell is cut.
        let mut merged = *inside.first().ok_or("the merge area holds no cell")?;
        if inside.len() == 1 {
            return Err("the merge area lies in one cell");
        }
        merged.row = Span { at: r0, lines: h, size: self.row_heights[r0..r0 + h].iter().sum() };
        merged.column = Span { at: c0, lines: w, size: self.column_widths[c0..c0 + w].iter().sum() };
        let result = Merged { anchor: number(&merged), covered: inside[1..].iter().map(number).collect(), at: (r0, c0), lines: (h, w) };
        outside.push(merged);
        self.cells = outside;
        self.sort();
        self.collapse();
        Ok(result)
    }

    /// Cuts the single cell at (`row`, `column`) into `rows` x `columns` cells. It keeps the first part.
    pub fn split(&mut self, (row, column): (usize, usize), (rows, columns): (usize, usize)) -> Result<(), &'static str> {
        if rows == 0 || columns == 0 || (rows, columns) == (1, 1) {
            return Err("a cell splits into two cells or more");
        }
        let cell = self.cells.iter().position(|cell| (cell.row.at, cell.column.at) == (row, column)).ok_or("select the top-left cell")?;
        let cell = self.cells.remove(cell);
        if (cell.row.lines, cell.column.lines) != (1, 1) {
            return Err("a merged cell splits into the cells it was made of: leave out into");
        }
        let (Source::Kept(number) | Source::Copied(number)) = cell.source;
        let parts = |size: i64, count: usize| -> Vec<i64> {
            let part = size / count as i64;
            (0..count).map(|i| if i + 1 == count { size - part * (count as i64 - 1) } else { part }).collect()
        };
        let (heights, widths) = (parts(cell.row.size, rows), parts(cell.column.size, columns));
        for (axis, at, count) in [(Axis::Rows, row, rows), (Axis::Columns, column, columns)] {
            for other in &mut self.cells {
                let span = other.along_mut(axis);
                if span.at > at {
                    span.at += count - 1;
                } else if span.end() > at {
                    span.lines += count - 1;
                }
            }
            let lines = parts(self.sizes(axis)[at], count);
            self.sizes(axis).splice(at..=at, lines);
        }
        for (r, height) in heights.iter().enumerate() {
            for (c, width) in widths.iter().enumerate() {
                self.cells.push(GridCell {
                    row: Span { at: row + r, lines: 1, size: *height },
                    column: Span { at: column + c, lines: 1, size: *width },
                    source: if (r, c) == (0, 0) { cell.source } else { Source::Copied(number) },
                });
            }
        }
        self.sort();
        Ok(())
    }

    /// Gives the row `row` the height `height`.
    pub fn set_row_height(&mut self, row: usize, height: i64) -> Result<(), &'static str> {
        let old = *self.row_heights.get(row).ok_or("the row is outside the table")?;
        for cell in self.cells.iter_mut().filter(|cell| (cell.row.at..cell.row.end()).contains(&row)) {
            cell.row.size = if cell.row.lines == 1 { height } else { (cell.row.size + height - old).max(1) };
        }
        self.row_heights[row] = height;
        Ok(())
    }

    /// Inserts `count` lines before line `at` (after the last line when `at` is the number of lines).
    pub fn insert(&mut self, axis: Axis, at: usize, count: usize) -> Result<(), &'static str> {
        let lines = self.sizes(axis).len();
        if count == 0 {
            return Err("at least one row or column must be inserted");
        }
        if at > lines {
            return Err("the insertion point is past the end of the table");
        }
        let copied = at.min(lines - 1);
        let size = self.sizes(axis)[copied];
        let mut added = Vec::new();
        for cell in &mut self.cells {
            let span = cell.along(axis);
            let crosses = span.at < at && span.end() > at;
            if !crosses && (span.at..span.end()).contains(&copied) {
                let (Source::Kept(i) | Source::Copied(i)) = cell.source;
                for line in at..at + count {
                    let mut new = GridCell { source: Source::Copied(i), ..*cell };
                    *new.along_mut(axis) = Span { at: line, lines: 1, size };
                    added.push(new);
                }
            }
            let span = cell.along_mut(axis);
            if crosses {
                span.lines += count;
                span.size += size * count as i64;
            } else if span.at >= at {
                span.at += count;
            }
        }
        self.cells.extend(added);
        self.sizes(axis).splice(at..at, std::iter::repeat_n(size, count));
        self.sort();
        self.collapse();
        Ok(())
    }

    /// Deletes `count` lines from line `at`.
    pub fn delete(&mut self, axis: Axis, at: usize, count: usize) -> Result<(), &'static str> {
        let sizes = self.sizes(axis).clone();
        let end = at + count;
        if count == 0 {
            return Err("at least one row or column must be deleted");
        }
        if end > sizes.len() {
            return Err("the lines to delete are past the end of the table");
        }
        if count == sizes.len() {
            return Err("the table must keep at least one row and one column");
        }
        self.cells.retain(|cell| cell.along(axis).at < at || cell.along(axis).end() > end);
        for cell in &mut self.cells {
            let span = cell.along_mut(axis);
            let gone = span.at.max(at)..span.end().min(end);
            if !gone.is_empty() {
                span.lines -= gone.len();
                span.size = (span.size - sizes[gone].iter().sum::<i64>()).max(0);
            }
            if span.at >= at {
                span.at = at.max(span.at.saturating_sub(count));
            }
        }
        self.sizes(axis).drain(at..end);
        self.sort();
        self.collapse();
        Ok(())
    }

    /// Removes every line on which no cell starts. The cells keep their sizes, so the line before takes the size.
    fn collapse(&mut self) {
        for axis in [Axis::Rows, Axis::Columns] {
            for line in (1..self.sizes(axis).len()).rev() {
                if self.cells.iter().any(|cell| cell.along(axis).at == line) {
                    continue;
                }
                let size = self.sizes(axis).remove(line);
                self.sizes(axis)[line - 1] += size;
                for cell in &mut self.cells {
                    let span = cell.along_mut(axis);
                    if span.at > line {
                        span.at -= 1;
                    } else if span.end() > line {
                        span.lines -= 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Hangul's answers (docs/office/hangul-table-model.md).
    const CASES: &str = include_str!("../../../../docs/office/hangul-table-model.jsonl");

    fn n(value: &Value) -> usize {
        value.as_u64().unwrap() as usize
    }

    fn size(value: &Value) -> i64 {
        value.as_i64().unwrap()
    }

    /// A measured table as a grid; its colour tells which cell of the input each cell is or copies.
    fn grid(table: &Value) -> Grid {
        let cells: Vec<_> = table["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (Span { at: n(&c[0]), lines: n(&c[2]), size: size(&c[5]) }, Span { at: n(&c[1]), lines: n(&c[3]), size: size(&c[4]) }))
            .collect();
        Grid::new(n(&table["rows"]), n(&table["cols"]), &cells).unwrap()
    }

    /// `[row, column, row span, column span, [row, column] of the cell of the input it is or copies]` of each cell.
    fn shape(grid: &Grid, input: &Value) -> Vec<Value> {
        grid.cells
            .iter()
            .map(|cell| {
                let (Source::Kept(i) | Source::Copied(i)) = cell.source;
                serde_json::json!([cell.row.at, cell.column.at, cell.row.lines, cell.column.lines, input["cells"][i][6]])
            })
            .collect()
    }

    fn cases() -> Vec<Value> {
        CASES.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).filter(|v: &Value| v.get("id").is_some()).collect()
    }

    /// The product's edit for Hangul's `edit` on `input`, or `None` for an edit the product does another way (a split) or
    /// does not have (a line edit from a merged caret cell that spans several lines).
    fn edited(input: &Grid, edit: &Value) -> Option<Result<Grid, &'static str>> {
        let mut grid = input.clone();
        let (r, c) = (n(&edit[1]), n(&edit[2]));
        let caret = *input.cells.iter().find(|cell| cell.covers(r, c)).unwrap();
        let result = match edit[0].as_str().unwrap() {
            "merge" => grid.merge((r, c), (n(&edit[3]), n(&edit[4]))).map(|_| ()),
            "upper" => grid.insert(Axis::Rows, caret.row.at, 1),
            "left" => grid.insert(Axis::Columns, caret.column.at, 1),
            // Below a line in the middle of the table is the product's "before the next line": it copies the next line.
            "lower" if caret.row.end() == input.row_heights.len() => grid.insert(Axis::Rows, caret.row.end(), 1),
            "right" if caret.column.end() == input.column_widths.len() => grid.insert(Axis::Columns, caret.column.end(), 1),
            "delrow" => grid.delete(Axis::Rows, caret.row.at, caret.row.lines),
            "delcol" => grid.delete(Axis::Columns, caret.column.at, caret.column.lines),
            _ => return None,
        };
        Some(result.map(|()| grid))
    }

    #[test]
    fn every_measured_edit_gives_hanguls_grid() {
        let mut compared = 0;
        for case in cases() {
            let mut input = case["setup"].clone();
            for (edit, step) in case["edits"].as_array().unwrap().iter().zip(case["steps"].as_array().unwrap()) {
                if edit[0] == "reopen" {
                    continue;
                }
                let hangul = &step["table"];
                match edited(&grid(&input), edit) {
                    None => {}
                    Some(Err(e)) => assert_eq!(step["ok"], false, "{} {edit}: refused ({e})", case["id"]),
                    Some(Ok(ours)) => {
                        assert_eq!(step["ok"], true, "{} {edit}: Hangul refuses", case["id"]);
                        // The colours name cells of the case's input, so a second step reads them from its own input.
                        let theirs: Vec<Value> = hangul["cells"].as_array().unwrap().iter().map(|c| serde_json::json!([c[0], c[1], c[2], c[3], c[6]])).collect();
                        assert_eq!(shape(&ours, &input), theirs, "{} {edit}", case["id"]);
                        // Hangul leaves the size of a cell that an insertion grew as it was, and gives a column without a
                        // cell of its own the width of the merged cell. Every other size is the same.
                        let before = grid(&input);
                        for (cell, theirs) in ours.cells.iter().zip(hangul["cells"].as_array().unwrap()) {
                            let grown = |old: &GridCell| cell.row.lines > old.row.lines || cell.column.lines > old.column.lines;
                            let inserted = matches!(edit[0].as_str(), Some("upper" | "lower" | "left" | "right"));
                            let left_as_is = match cell.source {
                                Source::Kept(_) => inserted && before.cells.iter().any(|old| old.source == cell.source && grown(old)),
                                Source::Copied(_) => case["id"].as_str().unwrap().starts_with("nosingle/"),
                            };
                            if !left_as_is {
                                assert_eq!((cell.column.size, cell.row.size), (size(&theirs[4]), size(&theirs[5])), "{} {edit}: size at {theirs}", case["id"]);
                            }
                        }
                        compared += 1;
                    }
                }
                input = hangul.clone();
            }
        }
        assert_eq!(compared, 128, "edits compared");
    }

    #[test]
    fn inserted_lines_take_the_size_of_the_copied_line() {
        for case in cases().iter().filter(|c| c["id"].as_str().unwrap().starts_with("insert/plain/")) {
            let (edit, hangul) = (&case["edits"][0], grid(&case["steps"][0]["table"]));
            if let Some(ours) = edited(&grid(&case["setup"]), edit) {
                let ours = ours.unwrap();
                assert_eq!((ours.row_heights, ours.column_widths), (hangul.row_heights, hangul.column_widths), "{}", case["id"]);
            }
        }
    }

    #[test]
    fn a_line_without_a_cell_of_its_own_gets_its_size_from_the_merged_cells() {
        // [0 0 1] [2 3 3]: the middle column has no cell of its own.
        let wide = |at, lines, size| (at, lines, size);
        assert_eq!(line_sizes(3, &[wide(0, 2, 15), wide(2, 1, 13), wide(0, 1, 6), wide(1, 2, 22)]), [Some(6), Some(9), Some(13)]);
        // [0 1 1 1 1] [2 2 3 3 3] [4 4 4 5 5] [6 6 6 6 7]: only the first and the last column have one.
        let sums = [wide(0, 1, 2), wide(1, 4, 28), wide(0, 2, 5), wide(2, 3, 25), wide(0, 3, 10), wide(3, 2, 20), wide(0, 4, 17), wide(4, 1, 13)];
        assert_eq!(line_sizes(5, &sums), [Some(2), Some(3), Some(5), Some(7), Some(13)]);
        assert_eq!(line_sizes(2, &[(0, 2, 5)]), [Some(3), Some(2)], "no edge between the lines");
        assert_eq!(line_sizes(2, &[(0, 1, 5)]), [Some(5), None]);
        assert_eq!(line_sizes(2, &[(0, 1, 5), (1, 1, 0)]), [Some(5), None], "a zero size tells nothing");
    }

    #[test]
    fn grids_with_gaps_or_overlaps_are_refused() {
        let cell = |r, rs, c, cs| (Span { at: r, lines: rs, size: 1 }, Span { at: c, lines: cs, size: 1 });
        assert!(Grid::new(1, 2, &[cell(0, 1, 0, 1)]).is_err());
        assert!(Grid::new(1, 2, &[cell(0, 1, 0, 2), cell(0, 1, 1, 1)]).is_err());
        assert!(Grid::new(1, 2, &[cell(0, 1, 0, 3)]).is_err());
        assert!(Grid::new(0, 0, &[]).is_err());
    }
}
