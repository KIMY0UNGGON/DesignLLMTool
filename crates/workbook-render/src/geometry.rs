//! Sheet geometry for printing: Excel's column and row sizes in points, the print range, paper sizes and A1 references.

use crate::draw;
use designllm_contracts::{RenderProvider, Style, WorkbookCell, WorkbookDrawing, WorkbookPageSetup, Worksheet};
use std::collections::HashMap;

/// Columns past the print range that unwrapped text may run into (see `spill_reach`).
const SPILL_COLUMNS: u32 = 64;

pub use crate::a1::{column_index, parse_cell, MAX_COLUMN, MAX_ROW};
pub use designllm_contracts::workbook_metrics::{self as metrics, DEVICE_PT};

/// An inclusive, 1-based rectangle of cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub r0: u32,
    pub r1: u32,
    pub c0: u32,
    pub c1: u32,
}

impl Span {
    pub fn union(self, other: Span) -> Span {
        Span {
            r0: self.r0.min(other.r0),
            r1: self.r1.max(other.r1),
            c0: self.c0.min(other.c0),
            c1: self.c1.max(other.c1),
        }
    }
}

/// An A1 range such as `A1:C4` (a single cell is a 1x1 span; a sheet prefix is dropped). Only the first area of a list is used.
pub fn parse_range(text: &str) -> Option<Span> {
    let part = text.rsplit('!').next()?.split(',').next()?;
    let ((r0, c0), (r1, c1)) = crate::a1::parse_area(part)?;
    Some(Span { r0, r1, c0, c1 })
}

/// Excel limits a whole-row or whole-column print area to the populated extent on its other axis.
fn print_area(text: &str, used: Option<Span>) -> Option<Span> {
    let text = text.trim();
    if let Some(span) = parse_range(text) { return Some(span); }
    let used = used?;
    let plain = text.replace('$', "");
    let (a, b) = plain.split_once(':')?;
    if let (Some(x), Some(y)) = (column_index(a), column_index(b)) {
        return Some(Span { c0: x.min(y), c1: x.max(y), ..used });
    }
    let (x, y) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
    (x.min(y) > 0 && x.max(y) <= MAX_ROW).then_some(Span { r0: x.min(y), r1: x.max(y), ..used })
}

/// Running totals of the sizes along one axis, so the edge of any row or column is one lookup. Indices past the sized ones
/// take the default size, up to the last index of the sheet.
pub struct Edges {
    /// `sums[i]`: the sizes of indices 1 to `i` together (`sums[0]` is 0).
    sums: Vec<f64>,
    default: f64,
    max: u32,
}

impl Edges {
    /// `sizes[i]` is the size of index `i`, 1-based (`sizes[0]` is 0).
    fn new(sizes: &[f64], default: f64, max: u32) -> Edges {
        let mut total = 0.0;
        let sums = sizes.iter().map(|size| {
            total += size;
            total
        });
        Edges { sums: sums.collect(), default, max }
    }

    /// A fixed-size object ends in the first cell whose far edge reaches the requested extent.
    fn far_cell(&self, start: u32, offset: i64, size: i64) -> u32 {
        let end = self.through(start) + offset.saturating_add(size) as f64 / draw::EMU_PT;
        let (mut lo, mut hi) = (start.min(self.max), self.max);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.through(mid) < end { lo = mid + 1; } else { hi = mid; }
        }
        lo
    }

    /// The sizes of indices 1 to `n` together: the far edge of index `n`, which is the near edge of index `n + 1`. An `n` past
    /// the sheet counts as its last index.
    pub fn through(&self, n: u32) -> f64 {
        let n = n.min(self.max);
        match self.sums.get(n as usize) {
            Some(&sum) => sum,
            None => {
                let last = self.sums.len().saturating_sub(1);
                self.sums.get(last).copied().unwrap_or(0.0) + f64::from(n - last as u32) * self.default
            }
        }
    }
}

/// The merged areas of a sheet, found by cell in logarithmic time. Excel's merged areas do not overlap (Excel repairs a file
/// where they do), so the areas that span one whole run of rows lie apart in columns. A segment tree over the rows keeps, at
/// each node, the areas that span the node's rows, by first column; a lookup checks one area per node on the way from the
/// cell's row to the root.
pub struct Merges {
    areas: Vec<Span>,
    /// Row boundaries, ascending: every first row and every row after a last row. Leaf `i` holds the rows from `rows[i]` up to
    /// `rows[i + 1]`.
    rows: Vec<u32>,
    /// Nodes in heap order (the root is 1, leaf `i` is `rows.len() + i`): indices into `areas`, by first column.
    nodes: Vec<Vec<u32>>,
}

impl Merges {
    fn new(areas: Vec<Span>) -> Merges {
        let mut rows: Vec<u32> = areas.iter().flat_map(|a| [a.r0, a.r1 + 1]).collect();
        rows.sort_unstable();
        rows.dedup();
        let leaves = rows.len();
        let leaf = |row: u32| rows.binary_search(&row).unwrap_or_else(|at| at) + leaves;
        let mut nodes = vec![Vec::new(); 2 * leaves];
        for (k, area) in areas.iter().enumerate() {
            let (mut lo, mut hi) = (leaf(area.r0), leaf(area.r1 + 1));
            while lo < hi {
                if lo & 1 == 1 {
                    nodes[lo].push(k as u32);
                    lo += 1;
                }
                if hi & 1 == 1 {
                    hi -= 1;
                    nodes[hi].push(k as u32);
                }
                lo >>= 1;
                hi >>= 1;
            }
        }
        for node in &mut nodes {
            node.sort_unstable_by_key(|&k| areas[k as usize].c0);
        }
        Merges { areas, rows, nodes }
    }

    /// The merged area that holds the cell.
    pub fn at(&self, row: u32, col: u32) -> Option<Span> {
        let mut node = self.rows.partition_point(|&start| start <= row).checked_sub(1)? + self.rows.len();
        while node > 0 {
            let list = &self.nodes[node];
            let before = list.partition_point(|&k| self.areas[k as usize].c0 <= col);
            if let Some(area) = before.checked_sub(1).map(|i| self.areas[list[i] as usize]) {
                if col <= area.c1 {
                    return Some(area);
                }
            }
            node >>= 1;
        }
        None
    }
}

/// Rows of a print-title reference such as `1:2` or `$1:$2`, in order.
pub fn title_rows(text: &str) -> Vec<u32> {
    let clean: String = text.chars().filter(|c| *c != '$').collect();
    let Some((a, b)) = clean.split_once(':') else { return Vec::new() };
    match (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
        (Ok(x), Ok(y)) => {
            let (x, y) = (x.min(MAX_ROW), y.min(MAX_ROW));
            (x.min(y).max(1)..=x.max(y)).collect()
        }
        _ => Vec::new(),
    }
}

/// The last column that unwrapped text of the print rows runs into. Text in a left-aligned or general cell continues into the
/// empty cells on its right until its measured width is used up; the columns it runs over print too (Excel 16, H05: the
/// print range runs on to the column where the longest overflow ends). A blocked spill (a filled cell) stops the text and
/// adds nothing. Only text is measured: numbers and wrapped text never overflow.
fn spill_reach(
    cells: &HashMap<(u32, u32), &WorkbookCell>,
    print: Span,
    col_pt: &[f64],
    normal_family: &str,
    normal_pt: f64,
    renderer: &dyn RenderProvider,
) -> u32 {
    let filled = |r: u32, c: u32| cells.get(&(r, c)).is_some_and(|cell| !cell.display.is_empty());
    let last = col_pt.len() as u32 - 1;
    let mut reach = print.c1;
    for (&(r, c), cell) in cells {
        if !(print.r0..=print.r1).contains(&r) || c > print.c1 || draw::hidden_by_format(cell) || cell.numeric_value.is_some() || cell.wrap {
            continue;
        }
        if !matches!(cell.align.as_str(), "" | "general" | "left" | "center" | "centerContinuous") {
            continue;
        }
        let style = Style {
            font_family: if cell.font_family.is_empty() { normal_family.to_string() } else { cell.font_family.clone() },
            font_size: draw::emu(if cell.font_size > 0.0 { cell.font_size } else { normal_pt }),
            bold: cell.bold,
            italic: cell.italic,
            ..Style::default()
        };
        let Ok(shaped) = draw::shape(renderer, &cell.display, &style) else { continue };
        let mut width = shaped.size.width as f64 / draw::EMU_PT;
        let mut room = col_pt[c as usize];
        if matches!(cell.align.as_str(), "center" | "centerContinuous") {
            width = (width + room) / 2.0;
        }
        let mut col = c;
        while room < width && col < last {
            col += 1;
            if filled(r, col) {
                break;
            }
            room += col_pt[col as usize];
            if room >= width {
                reach = reach.max(col);
            }
        }
    }
    reach
}

/// Columns of a print-title reference such as `A:B`, in order.
pub fn title_columns(text: &str) -> Vec<u32> {
    let clean: String = text.chars().filter(|c| *c != '$').collect();
    let Some((a, b)) = clean.split_once(':') else { return Vec::new() };
    match (column_index(a.trim()), column_index(b.trim())) {
        (Some(x), Some(y)) => (x.min(y)..=x.max(y)).collect(),
        _ => Vec::new(),
    }
}

/// Portrait paper width and height in points for an OOXML `paperSize` code. Unknown codes use A4.
pub fn paper_points(code: u32) -> (f64, f64) {
    match code {
        1 => (612.0, 792.0),
        3 => (792.0, 1224.0),
        5 => (612.0, 1008.0),
        8 => (841.89, 1190.55),
        11 => (419.53, 595.28),
        12 => (728.5, 1031.81),
        13 => (515.9, 728.5),
        _ => (595.28, 841.89),
    }
}

/// The cells, sizes and print range of one worksheet.
pub struct Grid<'a> {
    pub cells: HashMap<(u32, u32), &'a WorkbookCell>,
    /// Merged areas with more than one cell.
    pub merges: Merges,
    /// Column widths in points, indexed by 1-based column (0 when hidden). Covers the print range.
    pub col_pt: Vec<f64>,
    /// Row heights in points, indexed by 1-based row (0 when hidden). Covers the print range.
    pub row_pt: Vec<f64>,
    /// Left edges of the columns and top edges of the rows on the sheet, in points at 100 %: `col_pt` and `row_pt` added up, with
    /// the default sizes past them.
    pub col_edges: Edges,
    pub row_edges: Edges,
    pub print: Span,
    pub areas: Vec<Span>,
    pub normal_family: String,
    pub normal_pt: f64,
    /// Default row height in points (unscaled). Excel steps wrapped lines of the normal font by this height.
    pub default_row_pt: f64,
    /// Built-in table styles of the sheet's Excel tables (X5-E).
    pub tables: crate::table_look::TableLooks,
    /// Conditional-format overrides of the cells, from the evaluator (X5-E).
    pub cf: std::collections::BTreeMap<(u32, u32), crate::conditional::CfOverride>,
    /// Width of the row-heading column and height of the column-heading row in points, when headings print.
    pub heading_pt: Option<(f64, f64)>,
    /// Drawings of the sheet (X5-E), in file order.
    pub drawings: &'a [WorkbookDrawing],
    /// Width of a column that is not in `col_pt` (beyond the print range), in points.
    pub default_col_pt: f64,
}

/// The cell values of a sheet as the conditional-format evaluator reads them.
struct SheetValues<'a, 'b>(&'a HashMap<(u32, u32), &'b WorkbookCell>);

impl crate::conditional::CfGrid for SheetValues<'_, '_> {
    fn value(&self, row: u32, col: u32) -> crate::conditional::CfValue {
        use crate::conditional::CfValue;
        let Some(cell) = self.0.get(&(row, col)) else { return CfValue::Blank };
        match cell.value_kind.as_deref() {
            Some("boolean") => CfValue::Boolean(cell.display.eq_ignore_ascii_case("TRUE") || cell.input.eq_ignore_ascii_case("TRUE")),
            Some("date" | "number") => cell.numeric_value.map_or(CfValue::Blank, CfValue::Number),
            Some("error") => CfValue::Error(cell.display.clone()),
            Some("text") if cell.input.starts_with('=') => CfValue::Text(cell.display.clone()),
            _ if cell.display.is_empty() => CfValue::Blank,
            _ => CfValue::Text(cell.display.clone()),
        }
    }
}

impl<'a> Grid<'a> {
    /// `None` when the sheet has no cell to print. The print range also takes the columns that unwrapped text overflows into,
    /// measured with `renderer`.
    pub fn new_measured(sheet: &'a Worksheet, setup: &WorkbookPageSetup, renderer: &dyn RenderProvider) -> Option<Grid<'a>> {
        Self::build(sheet, setup, renderer, Some(""))
    }

    pub(crate) fn build(sheet: &'a Worksheet, setup: &WorkbookPageSetup, renderer: &dyn RenderProvider, print_date: Option<&str>) -> Option<Grid<'a>> {
        let mut cells = HashMap::new();
        for (key, cell) in &sheet.cells {
            if let Some(rc) = parse_cell(key) {
                cells.insert(rc, cell);
            }
        }
        let merges: Vec<Span> = sheet
            .merges
            .iter()
            .filter_map(|m| parse_range(m))
            .filter(|s| s.r0 < s.r1 || s.c0 < s.c1)
            .collect();
        // Excel prints from A1 through the last used cell, so empty leading rows and columns print as well (cal_clip,
        // Excel 16: row 1 empty but 16.68 pt tall before the first text).
        // Drawings count too: the cells their two corners sit in are printed, as Excel prints shapes past the cells.
        let clamp_anchor = |r: u32, c: u32| {
            let rr = r.saturating_add(1).clamp(1, MAX_ROW);
            let cc = c.saturating_add(1).clamp(1, MAX_COLUMN);
            Span { r0: rr, r1: rr, c0: cc, c1: cc }
        };
        let drawings = || sheet.drawings.iter().filter(|d| print_date.is_none() || crate::objects::printable(d));
        let drawn = drawings().flat_map(|d| {
            let from = clamp_anchor(d.from.row, d.from.col);
            let to = d.to.map(|t| clamp_anchor(t.row, t.col));
            std::iter::once(from).chain(to)
        });
        let today = print_date.and_then(crate::conditional::dates::serial).or_else(|| {
            cells.values().find(|c| c.input.eq_ignore_ascii_case("=TODAY()"))
                .and_then(|c| c.numeric_value).filter(|v| (1.0..=2958465.0).contains(v)).map(|v| v as i32)
        });
        let bounds = sheet.conditional_formats.iter().flat_map(|block| &block.ranges)
            .filter_map(|range| parse_range(range))
            .filter(|span| span.r1 < MAX_ROW && span.c1 < MAX_COLUMN)
            .reduce(Span::union);
        let mut used = cells
            .keys()
            .map(|&(r, c)| Span { r0: r, r1: r, c0: c, c1: c })
            .chain(merges.iter().copied())
            .chain(drawn)
            .reduce(Span::union)
            .map(|s| Span { r0: 1, c0: 1, r1: s.r1.clamp(1, MAX_ROW), c1: s.c1.clamp(1, MAX_COLUMN) });
        // A finite sqref can supply the only ink. A rule that matches nothing must not add blank pages.
        let limit = used.into_iter().chain(bounds).reduce(Span::union);
        let mut cf = None;
        if let Some(limit) = limit.filter(|_| print_date.is_some() && setup.print_area.is_none() && bounds.is_some()) {
            let matches = crate::conditional::evaluate_at(&sheet.conditional_formats, &SheetValues(&cells), limit.r1, limit.c1, today).cells;
            for (&(r, c), effect) in &matches {
                if effect.fill.is_some() || effect.scale_fill.is_some() {
                    let span = Span { r0: 1, c0: 1, r1: r, c1: c };
                    used = Some(used.map_or(span, |area| area.union(span)));
                }
            }
            cf = Some(matches);
        }
        // Size the sheet once. Each area is paginated separately, never the gaps between them.
        let mut areas = Vec::new();
        let mut print = if let Some(list) = &setup.print_area {
            for part in list.split(',').take(crate::paginate::MAX_PAGES + 1) {
                areas.push(print_area(part, used)?);
            }
            areas.iter().copied().reduce(Span::union)?
        } else { used? };
        print.r0 = print.r0.clamp(1, MAX_ROW);
        print.r1 = print.r1.clamp(print.r0, MAX_ROW);
        print.c0 = print.c0.clamp(1, MAX_COLUMN);
        print.c1 = print.c1.clamp(print.c0, MAX_COLUMN);
        // A defined print area is fixed; otherwise overflowing text can extend the range (see `spill_reach`).
        let implicit = setup.print_area.is_none();

        let normal_pt = sheet.normal_font_size.unwrap_or(11.0);
        let normal_family = sheet.normal_font_family.clone().unwrap_or_else(|| "Calibri".into());
        let font = metrics::print_metrics(&normal_family, normal_pt, sheet.default_row_height);
        // Columns and rows are whole device pixels of the 600 dpi print grid (see `designllm_contracts::workbook_metrics`).
        let default_col = match sheet.default_column_width {
            Some(model) => metrics::column_device_px(model, &font) * DEVICE_PT,
            None => metrics::column_device_px(font.default_width, &font) * DEVICE_PT,
        };
        // Columns up to SPILL_COLUMNS past the print range are sized as well, for the overflow.
        let fixed = || drawings().filter(|d| d.to.is_none());
        let has_extent = implicit && fixed().next().is_some();
        let last_col = if has_extent { MAX_COLUMN } else if implicit { (print.c1 + SPILL_COLUMNS).min(MAX_COLUMN) } else { print.c1 };
        let mut col_pt = vec![default_col; (last_col + 1) as usize];
        col_pt[0] = 0.0;
        for w in &sheet.column_widths {
            let hi = w.max.min(last_col);
            for c in w.min.max(1)..=hi {
                col_pt[c as usize] = if w.hidden { 0.0 } else { metrics::column_device_px(w.width, &font) * DEVICE_PT };
            }
        }

        let default_row = font.default_row_px * DEVICE_PT;
        let last_row = if has_extent {
            sheet.row_heights.keys().filter_map(|s| s.parse::<u32>().ok())
                .chain(sheet.hidden_rows.iter().copied()).fold(print.r1, u32::max).min(MAX_ROW)
        } else { print.r1 };
        let mut row_pt = vec![default_row; (last_row + 1) as usize];
        row_pt[0] = 0.0;
        for (key, height) in &sheet.row_heights {
            if let Ok(r) = key.parse::<u32>() {
                if (1..=last_row).contains(&r) {
                    row_pt[r as usize] = metrics::row_device_px(*height, &font) * DEVICE_PT;
                }
            }
        }
        for &r in &sheet.hidden_rows {
            if (1..=last_row).contains(&r) {
                row_pt[r as usize] = 0.0;
            }
        }

        if has_extent {
            let columns = Edges::new(&col_pt, default_col, MAX_COLUMN);
            let rows = Edges::new(&row_pt, default_row, MAX_ROW);
            for drawing in fixed() {
                let from = drawing.from;
                print.c1 = print.c1.max(columns.far_cell(from.col, from.col_off, drawing.size_emu.0));
                print.r1 = print.r1.max(rows.far_cell(from.row, from.row_off, drawing.size_emu.1));
            }
            row_pt.resize(print.r1 as usize + 1, default_row);
            col_pt.truncate((print.c1 + SPILL_COLUMNS).min(MAX_COLUMN) as usize + 1);
        }
        if implicit {
            print.c1 = spill_reach(&cells, print, &col_pt, &normal_family, normal_pt, renderer);
        }
        if areas.is_empty() { areas.push(print); }
        let cf = cf.unwrap_or_else(|| crate::conditional::evaluate_at(&sheet.conditional_formats, &SheetValues(&cells), print.r1, print.c1, today).cells);
        let heading_pt = setup.print_headings.then(|| {
            (metrics::row_heading_device_px(print.r1, &font) * DEVICE_PT, default_row)
        });
        Some(Grid {
            cells,
            cf,
            heading_pt,
            drawings: &sheet.drawings,
            default_col_pt: default_col,
            merges: Merges::new(merges),
            col_edges: Edges::new(&col_pt, default_col, MAX_COLUMN),
            row_edges: Edges::new(&row_pt, default_row, MAX_ROW),
            col_pt,
            row_pt,
            print,
            areas,
            normal_family,
            normal_pt,
            default_row_pt: default_row,
            tables: crate::table_look::TableLooks::new(&sheet.tables),
        })
    }

    pub fn cell(&self, row: u32, col: u32) -> Option<&'a WorkbookCell> {
        self.cells.get(&(row, col)).copied()
    }

    /// The merged area that contains the cell (the anchor and the covered cells alike).
    pub fn merge_at(&self, row: u32, col: u32) -> Option<Span> {
        self.merges.at(row, col)
    }

    /// True for a cell inside a merged area that is not the area's top-left anchor.
    pub fn is_covered(&self, row: u32, col: u32) -> bool {
        self.merge_at(row, col).is_some_and(|m| (m.r0, m.c0) != (row, col))
    }

    /// True when the cell shows nothing and is not part of a merge, so text may spill into it.
    pub fn is_blank(&self, row: u32, col: u32) -> bool {
        self.merge_at(row, col).is_none() && self.cell(row, col).is_none_or(|c| c.display.is_empty() && c.input.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(r0: u32, c0: u32, r1: u32, c1: u32) -> Span {
        Span { r0, r1, c0, c1 }
    }

    #[test]
    fn merges_are_found_from_every_cell_they_cover_and_nowhere_else() {
        let areas = vec![span(1, 1, 1, 3), span(2, 2, 6, 2), span(4, 4, 5, 9), span(3, 5, 3, 6), span(1, 10, MAX_ROW, MAX_COLUMN)];
        let index = Merges::new(areas.clone());
        for row in 1..=12 {
            for col in 1..=12 {
                let expected = areas.iter().copied().find(|a| (a.r0..=a.r1).contains(&row) && (a.c0..=a.c1).contains(&col));
                assert_eq!(index.at(row, col), expected, "({row}, {col})");
            }
        }
        assert_eq!(index.at(MAX_ROW, MAX_COLUMN), Some(span(1, 10, MAX_ROW, MAX_COLUMN)));
        assert_eq!(Merges::new(Vec::new()).at(1, 1), None);
    }

    #[test]
    fn edges_add_up_the_sizes_and_continue_with_the_default_up_to_the_sheet_end() {
        let edges = Edges::new(&[0.0, 10.0, 0.0, 5.0], 2.0, MAX_COLUMN);
        assert_eq!((edges.through(0), edges.through(1), edges.through(3)), (0.0, 10.0, 15.0));
        assert_eq!(edges.through(5), 19.0);
        let far = edges.through(MAX_COLUMN);
        assert_eq!(far, 15.0 + f64::from(MAX_COLUMN - 3) * 2.0);
        assert_eq!(edges.through(u32::MAX), far, "an anchor past the sheet stops at its end");
    }
}
