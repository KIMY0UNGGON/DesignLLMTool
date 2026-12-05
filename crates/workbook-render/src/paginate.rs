//! Excel's page breaks: which rows and columns share a page at a given scale, in "down, then over" order.

use crate::draw;
use crate::geometry::{title_columns, title_rows, Grid};
use designllm_contracts::WorkbookPageSetup;
use std::collections::BTreeSet;

/// Paper size in points for one orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub width: f64,
    pub height: f64,
}

/// One printed page: the rows and columns it shows, with the title rows and columns first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub rows: Vec<u32>,
    pub cols: Vec<u32>,
}

/// The page plan of one sheet.
pub struct Plan {
    pub tiles: Vec<Tile>,
    /// Scale as a fraction: 1.0 is 100 %.
    pub scale: f64,
    pub paper: Paper,
}

/// Paper for the orientation of the setup.
pub fn paper_for(setup: &WorkbookPageSetup) -> Paper {
    let (w, h) = crate::geometry::paper_points(setup.paper_size);
    if setup.orientation.eq_ignore_ascii_case("landscape") {
        Paper { width: h, height: w }
    } else {
        Paper { width: w, height: h }
    }
}

/// Printable width and height in points: the paper less the left, right, top and bottom margins.
pub fn printable(setup: &WorkbookPageSetup, paper: Paper) -> (f64, f64) {
    let m = &setup.margins;
    (
        (paper.width - (m.left + m.right) * 72.0).max(1.0),
        (paper.height - (m.top + m.bottom) * 72.0).max(1.0),
    )
}

/// Splits `first..=last` into strips whose sizes (in points, at the scale) fit in `avail` points.
/// `titles` repeat at the start of every strip that begins after them. `breaks` start a new strip.
fn strips(
    first: u32,
    last: u32,
    size: impl Fn(u32) -> f64,
    avail: f64,
    breaks: &BTreeSet<u32>,
    titles: &[u32],
) -> Vec<Vec<u32>> {
    let title_size: f64 = titles.iter().map(|&t| size(t)).sum();
    let title_last = titles.iter().copied().max().unwrap_or(0);
    let repeats = |start: u32| !titles.is_empty() && start > title_last;
    let finish = |body: Vec<u32>| -> Vec<u32> {
        if repeats(body[0]) {
            titles.iter().copied().chain(body).collect()
        } else {
            body
        }
    };
    let mut out = Vec::new();
    let mut body: Vec<u32> = Vec::new();
    let mut used = 0.0;
    let mut cap = avail;
    for i in first..=last {
        let s = size(i);
        if s <= 0.0 {
            continue;
        }
        if !body.is_empty() && (breaks.contains(&i) || used + s > cap) {
            out.push(finish(std::mem::take(&mut body)));
            used = 0.0;
        }
        if body.is_empty() {
            cap = avail - if repeats(i) { title_size } else { 0.0 };
        }
        body.push(i);
        used += s;
    }
    if !body.is_empty() {
        out.push(finish(body));
    }
    out
}

/// Column strips and row strips at `scale` on a page of `pw` by `ph` points. Each row and column takes its device-pixel size at
/// that scale (`draw::device_scaled`); the headings take their share of the page.
fn strips_for(grid: &Grid<'_>, setup: &WorkbookPageSetup, scale: f64, pw: f64, ph: f64) -> (Vec<Vec<u32>>, Vec<Vec<u32>>) {
    let p = grid.print;
    let col_titles = setup.print_title_columns.as_deref().map(title_columns).unwrap_or_default();
    let row_titles = setup.print_title_rows.as_deref().map(title_rows).unwrap_or_default();
    let col_breaks: BTreeSet<u32> = setup.column_breaks.iter().copied().collect();
    let row_breaks: BTreeSet<u32> = setup.row_breaks.iter().copied().collect();
    let avail_w = pw - heading_w(grid) * scale;
    let avail_h = ph - heading_h(grid) * scale;
    let cols = strips(p.c0, p.c1, |c| draw::device_scaled(grid.col_pt[c as usize], scale), avail_w, &col_breaks, &col_titles);
    let rows = strips(p.r0, p.r1, |r| draw::device_scaled(grid.row_pt[r as usize], scale), avail_h, &row_breaks, &row_titles);
    (cols, rows)
}

/// The page plan of a sheet. Fit-to-page takes the largest whole percentage (at most 100 %) whose strips fit the page. Excel
/// fits in whole percentages, and each row counts at its device-pixel size at that scale: H04 (46 rows of 121 px) fits at
/// 73 % (88 px rows, 485.8 pt in 487.28 pt) and not at 74 % (90 px rows, 496.8 pt).
pub fn plan(grid: &Grid<'_>, setup: &WorkbookPageSetup) -> Plan {
    let paper = paper_for(setup);
    let (pw, ph) = printable(setup, paper);
    let fits = |scale: f64| {
        let (cols, rows) = strips_for(grid, setup, scale, pw, ph);
        (setup.fit_to_width == 0 || cols.len() as u32 <= setup.fit_to_width) && (setup.fit_to_height == 0 || rows.len() as u32 <= setup.fit_to_height)
    };
    let scale = if setup.fit_to_page {
        (10..=100u32).rev().map(|pct| f64::from(pct) / 100.0).find(|&s| fits(s)).unwrap_or(0.10)
    } else {
        f64::from(setup.scale.clamp(10, 400)) / 100.0
    };
    let (cols, rows) = strips_for(grid, setup, scale, pw, ph);
    let mut tiles = Vec::with_capacity(cols.len() * rows.len());
    for c in &cols {
        for r in &rows {
            tiles.push(Tile { rows: r.clone(), cols: c.clone() });
        }
    }
    Plan { tiles, scale, paper }
}

/// The page boundaries of a sheet for the page-break preview: the first body row and first body column of every strip after
/// the first, ascending. Title rows and columns that repeat at the head of a strip are skipped, so a boundary is where the body
/// of that page starts.
pub fn page_breaks(grid: &Grid<'_>, setup: &WorkbookPageSetup) -> (Vec<u32>, Vec<u32>) {
    let plan = plan(grid, setup);
    let Some(first) = plan.tiles.first() else { return (Vec::new(), Vec::new()) };
    let row_titles = setup.print_title_rows.as_deref().map(title_rows).unwrap_or_default();
    let col_titles = setup.print_title_columns.as_deref().map(title_columns).unwrap_or_default();
    let body_start = |strip: &[u32], titles: &[u32]| strip.iter().copied().find(|index| !titles.contains(index));
    let row_strips = plan.tiles.iter().take_while(|tile| tile.cols == first.cols).map(|tile| tile.rows.as_slice());
    let col_strips = plan.tiles.iter().filter(|tile| tile.rows == first.rows).map(|tile| tile.cols.as_slice());
    let rows = row_strips.skip(1).filter_map(|strip| body_start(strip, &row_titles)).collect();
    let cols = col_strips.skip(1).filter_map(|strip| body_start(strip, &col_titles)).collect();
    (rows, cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(values: &[u32]) -> BTreeSet<u32> {
        values.iter().copied().collect()
    }

    #[test]
    fn strips_fill_each_page_then_start_the_next() {
        let out = strips(1, 10, |_| 10.0, 35.0, &set(&[]), &[]);
        assert_eq!(out, vec![vec![1, 2, 3], vec![4, 5, 6], vec![7, 8, 9], vec![10]]);
    }

    #[test]
    fn a_manual_break_starts_a_strip_even_when_space_remains() {
        let out = strips(1, 6, |_| 10.0, 1000.0, &set(&[4]), &[]);
        assert_eq!(out, vec![vec![1, 2, 3], vec![4, 5, 6]]);
    }

    #[test]
    fn title_rows_repeat_after_the_first_strip_only() {
        let out = strips(1, 20, |_| 10.0, 60.0, &set(&[]), &[1, 2]);
        assert_eq!(out[0], vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(out[1], vec![1, 2, 7, 8, 9, 10]);
    }

    #[test]
    fn hidden_rows_take_no_space_and_are_left_out() {
        let out = strips(1, 4, |r| if r == 2 { 0.0 } else { 10.0 }, 20.0, &set(&[]), &[]);
        assert_eq!(out, vec![vec![1, 3], vec![4]]);
    }
}

/// Width the row headings take from the page, in points at 100 % (zero when headings do not print).
fn heading_w(grid: &Grid<'_>) -> f64 {
    grid.heading_pt.map_or(0.0, |(w, _)| w)
}

/// Height the column headings take from the page, in points at 100 % (zero when headings do not print).
fn heading_h(grid: &Grid<'_>) -> f64 {
    grid.heading_pt.map_or(0.0, |(_, h)| h)
}
