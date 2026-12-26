//! Excel's page breaks: which rows and columns share a page at a given scale, in "down, then over" order.

use crate::draw;
use crate::geometry::{title_columns, title_rows, Grid};
use designllm_contracts::WorkbookPageSetup;
use std::collections::BTreeSet;

/// Most pages one print job lays out. A print range of the whole sheet (`A1:XFD1048576`, from a cell, a merge, a drawing or the
/// print area) breaks into tens of millions of pages; the job keeps the first ones in print order and marks the cut
/// (`Plan::truncated`).
pub const MAX_PAGES: usize = 10_000;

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
    pub repeat_rows: usize,
    pub repeat_cols: usize,
}

/// The page plan of one sheet.
pub struct Plan {
    pub tiles: Vec<Tile>,
    /// Scale as a fraction: 1.0 is 100 %.
    pub scale: f64,
    pub paper: Paper,
    /// The sheet breaks into more pages than the plan may hold: `tiles` are the first ones in print order.
    pub truncated: bool,
}

/// A run of rows or columns that shares a page: its own indices, and whether the print titles repeat in front of them.
#[derive(Debug, Clone, PartialEq)]
struct Strip {
    body: Vec<u32>,
    titled: bool,
}

/// The strips of one axis, with the print titles that repeat in front of the titled ones. The titles are kept once, not in
/// every strip, so a sheet of many strips costs no more than its rows.
#[derive(Debug)]
struct Strips {
    strips: Vec<Strip>,
    titles: Vec<u32>,
}

impl Strips {
    /// The indices a page of `strip` shows: the titles first when they repeat.
    fn indices(&self, strip: &Strip) -> Vec<u32> {
        if strip.titled {
            self.titles.iter().chain(&strip.body).copied().collect()
        } else {
            strip.body.clone()
        }
    }

    /// Where the body of every strip after the first starts.
    fn boundaries(&self) -> Vec<u32> {
        self.strips.iter().skip(1).map(|strip| strip.body[0]).collect()
    }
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

/// Splits `first..=last` into strips whose sizes (in points, at the scale) fit in `avail` points. `breaks` start a new strip.
/// The print `titles` repeat in front of every strip that begins after them, and take their room from it. Hidden indices
/// (size 0) are left out, titles too. So are titles past `last`: every strip begins at or before `last`, so those never repeat,
/// and they lie past the sized rows and columns of the grid.
fn strips(first: u32, last: u32, size: impl Fn(u32) -> f64, avail: f64, breaks: &BTreeSet<u32>, titles: &[u32]) -> Strips {
    let titles: Vec<u32> = titles.iter().copied().filter(|&t| t <= last && size(t) > 0.0).collect();
    let title_size: f64 = titles.iter().map(|&t| size(t)).sum();
    let title_last = titles.iter().copied().max();
    let repeats = |start: u32| title_last.is_some_and(|t| start > t);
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
            let titled = repeats(body[0]);
            out.push(Strip { body: std::mem::take(&mut body), titled });
            used = 0.0;
        }
        if body.is_empty() {
            cap = avail - if repeats(i) { title_size } else { 0.0 };
        }
        body.push(i);
        used += s;
    }
    if !body.is_empty() {
        let titled = repeats(body[0]);
        out.push(Strip { body, titled });
    }
    Strips { strips: out, titles }
}

/// Column strips and row strips at `scale` on a page of `pw` by `ph` points. Each row and column takes its device-pixel size at
/// that scale (`draw::device_scaled`); the headings take their share of the page.
fn strips_for(grid: &Grid<'_>, setup: &WorkbookPageSetup, scale: f64, pw: f64, ph: f64) -> (Strips, Strips) {
    let p = grid.print;
    let col_titles = setup.print_title_columns.as_deref().map(title_columns).unwrap_or_default();
    let row_titles = setup.print_title_rows.as_deref().map(title_rows).unwrap_or_default();
    let col_breaks = if setup.fit_to_page && setup.fit_to_width == 1 {
        BTreeSet::new()
    } else {
        setup.column_breaks.iter().copied().collect()
    };
    let row_breaks: BTreeSet<u32> = setup.row_breaks.iter().copied().collect();
    let avail_w = pw - heading_w(grid) * scale;
    // Leave the top and bottom edges of the printed grid inside the printable area.
    let avail_h = ph - heading_h(grid) * scale - 2.0 * draw::GRID_ORIGIN_PT;
    let cols = strips(p.c0, p.c1, |c| draw::device_scaled(grid.col_pt[c as usize], scale), avail_w, &col_breaks, &col_titles);
    let rows = strips(p.r0, p.r1, |r| draw::device_scaled(grid.row_pt[r as usize], scale), avail_h, &row_breaks, &row_titles);
    (cols, rows)
}

/// The print scale as a fraction (1.0 is 100 %). Fit-to-page takes the largest whole percentage (at most 100 %) whose strips fit
/// the page. Excel fits in whole percentages, and each row counts at its device-pixel size at that scale: H04 (46 rows of
/// 121 px) fits at 73 % (88 px rows, 485.8 pt in 487.28 pt) and not at 74 % (90 px rows, 496.8 pt).
fn print_scale(grid: &Grid<'_>, setup: &WorkbookPageSetup, pw: f64, ph: f64) -> f64 {
    if !setup.fit_to_page {
        return f64::from(setup.scale.clamp(10, 400)) / 100.0;
    }
    let within = |count: usize, most: u32| most == 0 || count as u64 <= u64::from(most);
    let fits = |scale: f64| {
        let (cols, rows) = strips_for(grid, setup, scale, pw, ph);
        within(cols.strips.len(), setup.fit_to_width) && within(rows.strips.len(), setup.fit_to_height)
    };
    (10..=100u32).rev().map(|pct| f64::from(pct) / 100.0).find(|&s| fits(s)).unwrap_or(0.10)
}

/// The paper, the scale and the column and row strips of a sheet under its setup.
fn arrange(grid: &Grid<'_>, setup: &WorkbookPageSetup) -> (Paper, f64, Strips, Strips) {
    let paper = paper_for(setup);
    let (pw, ph) = printable(setup, paper);
    let scale = print_scale(grid, setup, pw, ph);
    let (cols, rows) = strips_for(grid, setup, scale, pw, ph);
    (paper, scale, cols, rows)
}

/// The page plan of a sheet, at most `max_pages` pages in "down, then over" order.
pub fn plan(grid: &Grid<'_>, setup: &WorkbookPageSetup, max_pages: usize) -> Plan {
    let (paper, scale, cols, rows) = arrange(grid, setup);
    let pages = cols.strips.len().saturating_mul(rows.strips.len());
    let tiles = cols
        .strips
        .iter()
        .flat_map(|c| rows.strips.iter().map(move |r| (c, r)))
        .take(max_pages)
        .map(|(c, r)| Tile {
            rows: rows.indices(r), cols: cols.indices(c),
            repeat_rows: if r.titled { rows.titles.len() } else { 0 },
            repeat_cols: if c.titled { cols.titles.len() } else { 0 },
        })
        .collect();
    Plan { tiles, scale, paper, truncated: pages > max_pages }
}

/// The page boundaries of a sheet for the page-break preview: the first body row and first body column of every strip after
/// the first, ascending. Title rows and columns that repeat at the head of a strip are not counted, so a boundary is where the
/// body of that page starts. Only the strips are computed, never the pages, so a sheet of millions of pages costs its rows.
pub fn page_breaks(grid: &Grid<'_>, setup: &WorkbookPageSetup) -> (Vec<u32>, Vec<u32>) {
    let (_, _, cols, rows) = arrange(grid, setup);
    if cols.strips.is_empty() || rows.strips.is_empty() {
        return (Vec::new(), Vec::new());
    }
    (rows.boundaries(), cols.boundaries())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(values: &[u32]) -> BTreeSet<u32> {
        values.iter().copied().collect()
    }

    /// The indices of every page of the strips, titles included.
    fn pages(out: &Strips) -> Vec<Vec<u32>> {
        out.strips.iter().map(|strip| out.indices(strip)).collect()
    }

    #[test]
    fn strips_fill_each_page_then_start_the_next() {
        let out = strips(1, 10, |_| 10.0, 35.0, &set(&[]), &[]);
        assert_eq!(pages(&out), vec![vec![1, 2, 3], vec![4, 5, 6], vec![7, 8, 9], vec![10]]);
        assert_eq!(out.boundaries(), vec![4, 7, 10]);
    }

    #[test]
    fn a_manual_break_starts_a_strip_even_when_space_remains() {
        let out = strips(1, 6, |_| 10.0, 1000.0, &set(&[4]), &[]);
        assert_eq!(pages(&out), vec![vec![1, 2, 3], vec![4, 5, 6]]);
    }

    #[test]
    fn title_rows_repeat_after_the_first_strip_only() {
        let out = strips(1, 20, |_| 10.0, 60.0, &set(&[]), &[1, 2]);
        let pages = pages(&out);
        assert_eq!(pages[0], vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(pages[1], vec![1, 2, 7, 8, 9, 10]);
        assert_eq!(out.boundaries()[0], 7, "a boundary is where the body starts, after the repeated titles");
    }

    #[test]
    fn hidden_rows_take_no_space_and_are_left_out() {
        let out = strips(1, 4, |r| if r == 2 { 0.0 } else { 10.0 }, 20.0, &set(&[]), &[]);
        assert_eq!(pages(&out), vec![vec![1, 3], vec![4]]);
    }

    #[test]
    fn titles_past_the_last_index_are_never_sized_or_repeated() {
        // Only 1..=3 are sized: asking for the size of 5 would be out of bounds.
        let sized = [0.0, 10.0, 10.0, 10.0];
        let out = strips(1, 3, |i| sized[i as usize], 15.0, &set(&[]), &[5]);
        assert!(out.titles.is_empty());
        assert_eq!(pages(&out), vec![vec![1], vec![2], vec![3]]);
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
