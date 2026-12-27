//! Page content: cell fills, borders, gridlines and text (wrapped, clipped or spilling into blank cells as Excel does).

use crate::a1::column_letters;
use crate::geometry::{Grid, Span};
use crate::device_widths;
use crate::paginate::Tile;
use crate::placement;
use designllm_contracts::{
    DltResult, Gradient, GradientStop, NodeTransform, PathSpec, Point, Primitive, Rect, RenderProvider, ShapedText, Style,
    StrokeDash, WorkbookCell,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use unicode_segmentation::UnicodeSegmentation;

/// EMU per point.
pub const EMU_PT: f64 = 12_700.0;
/// Excel's grid origin sits 4 device px (0.48 pt) inside the page margin, so a thin border centred on a grid line lies
/// 0.48 pt in from the margin (Excel 16 at 600 dpi, margin calibration on nine margin settings).
pub const GRID_ORIGIN_PT: f64 = 0.48;
/// Printed gridlines (Excel 16 at 600 dpi, border calibration). Black. An interior gridline is 1 px (0.12 pt) wide and its
/// ink starts on its grid line. Every edge of a printed page's body is an 8 px (0.96 pt) band centred on the grid line, on
/// the page's own edges as well as at a page break (H02, H05: every page of a multi-page print has the frame).
const GRID_COLOR: &str = "#000000";
const HAIRLINE_PT: f64 = 0.12;
/// Centre of a 1 px line whose ink starts on its grid line: half a pixel past the grid line.
const HAIRLINE_OFFSET_PT: f64 = 0.06;
/// Thin border width and outer gridline band width: 8 px at 600 dpi.
const THIN_PT: f64 = 0.96;
/// Width of one indent level (`alignment indent`), in points at 100 %. Excel 16 PDF (cal_text, default font): 11.52 pt per level.
const INDENT_PT: f64 = 11.52;

/// Points to EMU.
pub fn emu(pt: f64) -> i64 {
    (pt * EMU_PT).round() as i64
}

/// A length in points at `scale`, rounded to whole device pixels (600 dpi, 0.12 pt). Excel rounds every scaled row height,
/// column width and font size this way. Excel 16 PDF: 121 px rows at 0.72953 print 88 px (10.56 pt); 11 pt prints 11.04 pt at
/// 100 % (92 px) and 9 pt at 85 % prints 7.68 pt (64 px).
pub fn device_scaled(pt: f64, scale: f64) -> f64 {
    (pt * scale / placement::DEVICE_PT).round() * placement::DEVICE_PT
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Halign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Valign {
    Top,
    Middle,
    Bottom,
}

/// Where the rows and columns of a tile sit on the page, in points with the scale applied.
pub struct TileBox {
    repeat_cols: usize,
    /// (column, left, right), ascending by column.
    cols: Vec<(u32, f64, f64)>,
    /// (row, top, bottom), ascending by row.
    rows: Vec<(u32, f64, f64)>,
}

impl TileBox {
    pub fn new(grid: &Grid<'_>, tile: &Tile, origin: (f64, f64), scale: f64) -> TileBox {
        let mut x = origin.0;
        let mut cols = Vec::with_capacity(tile.cols.len());
        for &c in &tile.cols {
            let w = device_scaled(grid.col_pt[c as usize], scale);
            cols.push((c, x, x + w));
            x += w;
        }
        let mut y = origin.1;
        let mut rows = Vec::with_capacity(tile.rows.len());
        for &r in &tile.rows {
            let h = device_scaled(grid.row_pt[r as usize], scale);
            rows.push((r, y, y + h));
            y += h;
        }
        TileBox { cols, rows, repeat_cols: tile.repeat_cols }
    }

    fn col(&self, c: u32) -> Option<(f64, f64)> {
        let i = self.cols.binary_search_by_key(&c, |e| e.0).ok()?;
        Some((self.cols[i].1, self.cols[i].2))
    }

    fn row(&self, r: u32) -> Option<(f64, f64)> {
        let i = self.rows.binary_search_by_key(&r, |e| e.0).ok()?;
        Some((self.rows[i].1, self.rows[i].2))
    }

    /// Page rectangle (left, top, right, bottom) of the part of `span` on this tile, if any.
    pub fn rect(&self, span: Span) -> Option<(f64, f64, f64, f64)> {
        let mut out: Option<(f64, f64, f64, f64)> = None;
        for &(c, cl, cr) in &self.cols {
            if c < span.c0 || c > span.c1 {
                continue;
            }
            for &(r, rt, rb) in &self.rows {
                if r < span.r0 || r > span.r1 {
                    continue;
                }
                out = Some(match out {
                    None => (cl, rt, cr, rb),
                    Some((a, b, x, y)) => (a.min(cl), b.min(rt), x.max(cr), y.max(rb)),
                });
            }
        }
        out
    }
}

/// Paints the cells of one tile into primitives.
pub struct Painter<'g, 's> {
    pub grid: &'g Grid<'s>,
    pub renderer: &'g dyn RenderProvider,
    pub sheet_no: usize,
    pub scale: f64,
    pub gridlines: bool,
    /// Left edge of every column in points at the scale: `left[c]` is the sheet x of column `c`.
    left: Vec<f64>,
    /// Text that runs past the inner edge of its own cell, by (row, column).
    spills: HashMap<(u32, u32), Spill>,
    /// Vertical gridlines that overflowing text covers, by (row, column): the gridline on the right of that column. Excel does
    /// not print them under the text.
    hidden: HashSet<(u32, u32)>,
}

/// Where the text of an overflowing cell runs on the sheet, in points at the scale. Excel lays the text out on the whole sheet and
/// cuts it at the edges of each printed page, so the text continues on the next page of its row (X5-E, H05).
#[derive(Debug, Clone, Copy)]
struct Spill {
    first: u32,
    last: u32,
    start: f64,
    end: f64,
}

/// Left edge of every column in points at `scale`: `left[c]` is the sheet x of column `c`, and column 0 is 0 wide. Each column is
/// rounded to device pixels on its own (`device_scaled`), as `TileBox` does.
fn left_edges(col_pt: &[f64], scale: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(col_pt.len() + 1);
    let mut x = 0.0;
    out.push(x);
    for &w in col_pt {
        x += device_scaled(w, scale);
        out.push(x);
    }
    out
}

impl<'g, 's> Painter<'g, 's> {
    /// The painter of one sheet at `scale`. The overflowing texts are measured once here.
    pub fn new(grid: &'g Grid<'s>, renderer: &'g dyn RenderProvider, sheet_no: usize, scale: f64, gridlines: bool) -> Self {
        let mut painter = Painter {
            grid,
            renderer,
            sheet_no,
            scale,
            gridlines,
            left: left_edges(&grid.col_pt, scale),
            spills: HashMap::new(),
            hidden: HashSet::new(),
        };
        painter.spills = painter.measure_spills();
        painter.hidden = painter.covered_gridlines();
        painter
    }

    /// The gridlines under overflowing text: the line between columns `k` and `k + 1` of a row when the text of a column at or
    /// left of `k` ends beyond it.
    fn covered_gridlines(&self) -> HashSet<(u32, u32)> {
        let mut out = HashSet::new();
        for (&(r, _), s) in &self.spills {
            for k in s.first..s.last {
                out.insert((r, k));
            }
        }
        out
    }
}

impl Painter<'_, '_> {
    /// Paints one tile. `turned` receives the node transforms of rotated text (page EMU bounds, clockwise rotation).
    pub fn paint(&self, tb: &TileBox, out: &mut Vec<Primitive>, turned: &mut Vec<NodeTransform>, clips: &mut Vec<designllm_contracts::NodeClip>) -> DltResult<()> {
        self.fills(tb, out);
        if self.gridlines {
            self.grid_lines(tb, out);
        }
        self.borders(tb, out);
        self.texts(tb, out, turned)?;
        self.continuations(tb, out)?;
        if let (Some(first), Some(last)) = (tb.cols.get(tb.repeat_cols), tb.cols.last()) {
            for (&(r, c), s) in &self.spills {
                if s.first > last.0 || s.last < first.0 { continue; }
                let Some((t, b)) = tb.row(r) else { continue };
                let left = self.to_page(tb, self.left[s.first as usize]).max(first.1);
                let right = self.to_page(tb, self.left[s.last as usize + 1]).min(last.2);
                if self.to_page(tb, s.start) < left || self.to_page(tb, s.end) > right {
                    clips.push(designllm_contracts::NodeClip { node_id: self.node(r, c, "text"), rect: rect_emu((left, t, right, b)) });
                }
            }
            clips.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        }
        if self.gridlines {
            self.frame(tb, out);
        }
        Ok(())
    }

    /// White over the page beside the body of a tile. Overflowing text is cut at the edges of the body, as Excel prints it. The
    /// headings are drawn after this, so they stay in view.
    pub fn masks(&self, tb: &TileBox, page_width: f64, out: &mut Vec<Primitive>) {
        let (Some(&(_, left, _)), Some(&(_, _, right)), Some(&(_, top, _)), Some(&(_, _, bottom))) =
            (tb.cols.first(), tb.cols.last(), tb.rows.first(), tb.rows.last())
        else {
            return;
        };
        // The frame (`frame`) is centred on the body's edge; the mask starts where the frame ends.
        let band = THIN_PT * self.scale / 2.0;
        if left - band > 0.0 {
            out.push(rect_shape(self.node(0, 0, "mask-left"), (0.0, top, left - band, bottom), "#ffffff"));
        }
        if right + band < page_width {
            out.push(rect_shape(self.node(0, 0, "mask-right"), (right + band, top, page_width, bottom), "#ffffff"));
        }
    }

    /// Page x of a sheet x, in the frame of the tile.
    fn to_page(&self, tb: &TileBox, sheet_x: f64) -> f64 {
        let (first, origin, _) = tb.cols[tb.repeat_cols];
        origin + sheet_x - self.left[first as usize]
    }

    /// Place the complete run once, then walk in either direction until a non-empty neighbour or a print edge.
    fn measure_spills(&self) -> HashMap<(u32, u32), Spill> {
        let grid = self.grid;
        let print = grid.print;
        let mut out = HashMap::new();
        for (&(r, c), cell) in &grid.cells {
            if !(print.r0..=print.r1).contains(&r) || !(print.c0..=print.c1).contains(&c) || hidden_by_format(cell) || grid.col_pt[c as usize] == 0.0 {
                continue;
            }
            let numeric = is_numeric(cell);
            if numeric
                || cell.wrap
                || matches!(cell.value_kind.as_deref(), Some("boolean" | "error"))
                || rotation_degrees(cell.text_rotation).is_some()
                || grid.merge_at(r, c).is_some()
                || grid.is_covered(r, c)
            {
                continue;
            }
            let style = self.text_style(cell, grid.tables.at(r, c), grid.cf.get(&(r, c)));
            let size_pt = if cell.font_size > 0.0 { cell.font_size } else { grid.normal_pt };
            let inset = placement::placement(&style.font_family, device_scaled(size_pt, self.scale)).inset_pt();
            let indent = f64::from(cell.indent) * INDENT_PT * self.scale;
            let Ok(shaped) = shape(self.renderer, &cell.display, &style) else { continue };
            let width = shaped.size.width as f64 / EMU_PT;
            let align = halign(cell, false);
            let left = self.left[c as usize] + inset + if align == Halign::Left { indent } else { 0.0 };
            let right = self.left[c as usize + 1] - inset - if align == Halign::Right { indent } else { 0.0 };
            if width <= right - left { continue; }
            let start = place(align, left, right, width) + if align == Halign::Center {
                placement::CENTRE_SHIFT_PX * placement::DEVICE_PT * self.scale
            } else { 0.0 };
            let end = start + width;
            let (mut first, mut last) = (c, c);
            while first > print.c0 && start < self.left[first as usize] && grid.is_blank(r, first - 1) {
                first -= 1;
            }
            while last < print.c1 && end > self.left[last as usize + 1] && grid.is_blank(r, last + 1) {
                last += 1;
            }
            out.insert((r, c), Spill { first, last, start, end });
        }
        out
    }

    fn continuations(&self, tb: &TileBox, out: &mut Vec<Primitive>) -> DltResult<()> {
        let (Some(&(first, _, _)), Some(&(last, _, _))) = (tb.cols.get(tb.repeat_cols), tb.cols.last()) else { return Ok(()) };
        let mut found: Vec<(u32, u32)> = self
            .spills
            .iter()
            .filter(|(&(r, c), s)| tb.col(c).is_none() && s.first <= last && s.last >= first && tb.row(r).is_some())
            .map(|(&key, _)| key)
            .collect();
        found.sort_unstable();
        for (r, c) in found {
            let Some(cell) = self.grid.cell(r, c) else { continue };
            let Some((t, b)) = tb.row(r) else { continue };
            let l = self.to_page(tb, self.left[c as usize]);
            let right = self.to_page(tb, self.left[c as usize + 1]);
            self.text_box(tb, (r, c), cell, (l, t, right, b), true, out)?;
        }
        Ok(())
    }

    fn node(&self, r: u32, c: u32, kind: &str) -> String {
        format!("s{}-{}-{}-{}", self.sheet_no, kind, r, c)
    }

    /// Page rectangle of the cell, or of its merged area when the cell anchors one.
    fn area(&self, tb: &TileBox, r: u32, c: u32) -> Option<(f64, f64, f64, f64)> {
        match self.grid.merge_at(r, c) {
            Some(span) => tb.rect(span),
            None => {
                let (l, right) = tb.col(c)?;
                let (t, b) = tb.row(r)?;
                Some((l, t, right, b))
            }
        }
    }

    fn fills(&self, tb: &TileBox, out: &mut Vec<Primitive>) {
        for &(r, _, _) in &tb.rows {
            for &(c, _, _) in &tb.cols {
                if self.grid.is_covered(r, c) {
                    continue;
                }
                let cell = self.grid.cell(r, c);
                let over = self.grid.cf.get(&(r, c));
                if cell.is_none() && over.is_none() { continue; }
                let own = cell.and_then(|cell| cell.fill.as_deref().filter(|f| !f.is_empty()).or(self.grid.tables.at(r, c).fill));
                let Some((l, t, right, b)) = self.area(tb, r, c) else { continue };
                if let Some(fill) = over.and_then(|o| o.fill.as_deref().or(o.scale_fill.as_deref())).or(own) {
                    out.push(rect_shape(self.node(r, c, "fill"), (l, t, right, b), fill));
                }
                if let Some(bar) = over.and_then(|o| o.data_bar.as_ref()) {
                    self.data_bar(r, c, (l, t, right, b), bar, out);
                }
                if let Some(icon) = over.and_then(|o| o.icon.as_ref()) {
                    self.icon(r, c, (l, t, right, b), icon, out);
                }
            }
        }
    }

    /// A data bar and optional axis, inset to match the workbook's print layout.
    fn data_bar(&self, r: u32, c: u32, (l, t, right, b): (f64, f64, f64, f64), bar: &crate::conditional::DataBarMark, out: &mut Vec<Primitive>) {
        let k = self.scale;
        let available = (right - l - 2.0 * k).max(0.0);
        let start = l + k + available * bar.start.clamp(0.0, 1.0);
        let width = available * bar.fraction.clamp(0.0, 1.0);
        if width > 0.0 {
            let mut prim = rect_shape(self.node(r, c, "databar"), (start, t + k, start + width, b - 1.8 * k), &bar.color);
            if let Primitive::Shape { style, .. } = &mut prim {
                if bar.gradient {
                    style.gradient = Some(Gradient {
                        angle_millideg: if self.grid.cf[&(r, c)].bar_reversed { 270_000 } else { 90_000 },
                        stops: vec![
                            GradientStop { pos_milli: 0, color: bar.color.clone() },
                            GradientStop { pos_milli: 1000, color: tint_towards_white(&bar.color, 0.86) },
                        ],
                    });
                }
                if let Some(border) = &bar.border_color { style.stroke = border.clone(); style.stroke_width = emu(k); }
            }
            out.push(prim);
        }
        if let Some((position, color)) = &bar.axis {
            let x = l + k + available * position.clamp(0.0, 1.0);
            // Excel PDF dashes share a page origin and continue up to the lower grid band.
            let (step, dash) = (3.84 * k, 2.76 * k);
            let start = (t / step).floor() * step;
            for i in 0..(((b - start) / step).ceil() as usize).min(512) {
                let y = start + i as f64 * step;
                let lo = y.max(t + GRID_ORIGIN_PT * k);
                let hi = (y + dash).min(b + 0.36 * k);
                if lo < hi {
                    out.push(line_shape(self.node(r, c, "databar-axis"), (x, lo), (x, hi), k, color, None));
                }
            }
        }
    }

    /// An icon of an icon set, 12 pt square at the cell's left edge (1.56 pt in) and 1.38 pt below the middle of the cell.
    fn icon(&self, r: u32, c: u32, (l, t, _right, b): (f64, f64, f64, f64), icon: &crate::conditional::IconMark, out: &mut Vec<Primitive>) {
        let k = self.scale;
        let size = 12.0 * k;
        let x = l + 1.56 * k;
        let y = t + (b - t - size) / 2.0 + 1.38 * k;
        for (n, glyph) in crate::icons::glyphs(&icon.set, icon.index, icon.count).iter().enumerate() {
            let (commands, fill_rule) = crate::icons::path_of(glyph);
            out.push(Primitive::Path {
                node_id: format!("{}-{n}", self.node(r, c, "icon")),
                bounds: rect_emu((x, y, x + size, y + size)),
                path: PathSpec {
                    view_box: Rect { x: 0, y: 0, width: crate::icons::VIEW, height: crate::icons::VIEW },
                    fill_rule,
                    commands,
                },
                style: Style { fill: glyph.fill.into(), stroke: "none".into(), stroke_width: 0, ..Style::default() },
            });
        }
    }

    /// The interior gridlines of a tile: the line on the right of each cell and the line under it. The edges of the body are the
    /// frame (`frame`), and a line under overflowing text is not printed.
    fn grid_lines(&self, tb: &TileBox, out: &mut Vec<Primitive>) {
        // The PDF grid has both a hairline and its ink band at 600 dpi.
        let width = 2.0 * HAIRLINE_PT * self.scale;
        let shift = HAIRLINE_OFFSET_PT * self.scale;
        let (Some(&(last_row, _, _)), Some(&(last_col, _, _))) = (tb.rows.last(), tb.cols.last()) else { return };
        for &(r, _, _) in &tb.rows {
            for &(c, _, _) in &tb.cols {
                if self.grid.is_covered(r, c) {
                    continue;
                }
                let Some((l, t, right, b)) = self.area(tb, r, c) else { continue };
                let node = self.node(r, c, "grid");
                if c != last_col && !self.hidden.contains(&(r, c)) {
                    out.push(line_shape(node.clone(), (right + shift, t), (right + shift, b), width, GRID_COLOR, None));
                }
                if r != last_row {
                    out.push(line_shape(node, (l, b + shift), (right, b + shift), width, GRID_COLOR, None));
                }
            }
        }
    }

    /// The 8 px frame around the body of a tile, centred on its edges. Excel prints it on all four edges of every page, over the
    /// text, so text cut at an edge ends under the frame.
    fn frame(&self, tb: &TileBox, out: &mut Vec<Primitive>) {
        let band = THIN_PT * self.scale;
        let half = band / 2.0;
        let (Some(&(first_row, _, _)), Some(&(first_col, _, _))) = (tb.rows.first(), tb.cols.first()) else { return };
        let (Some(&(last_row, _, _)), Some(&(last_col, _, _))) = (tb.rows.last(), tb.cols.last()) else { return };
        let Some((x0, y0, _, _)) = self.area(tb, first_row, first_col) else { return };
        let Some((_, _, x1, y1)) = self.area(tb, last_row, last_col) else { return };
        let node = self.node(first_row, first_col, "frame");
        for (l, t, r, b) in [
            (x0 - half, y0 - half, x1 + half, y0 + half),
            (x0 - half, y1 - half, x1 + half, y1 + half),
            (x0 - half, y0 - half, x0 + half, y1 + half),
            (x1 - half, y0 - half, x1 + half, y1 + half),
        ] {
            out.push(rect_shape(node.clone(), (l, t, r, b), GRID_COLOR));
        }
    }

    fn borders(&self, tb: &TileBox, out: &mut Vec<Primitive>) {
        for &(r, _, _) in &tb.rows {
            for &(c, _, _) in &tb.cols {
                let Some(cell) = self.grid.cell(r, c) else { continue };
                let (Some((cl, cr)), Some((rt, rb))) = (tb.col(c), tb.row(r)) else { continue };
                let merge = self.grid.merge_at(r, c);
                // Edges inside a merged area are not drawn.
                let interior = |side: &str| match merge {
                    None => false,
                    Some(m) => match side {
                        "left" => c > m.c0,
                        "right" => c < m.c1,
                        "top" => r > m.r0,
                        _ => r < m.r1,
                    },
                };
                let edges = [
                    ("top", (cl, rt), (cr, rt)),
                    ("bottom", (cl, rb), (cr, rb)),
                    ("left", (cl, rt), (cl, rb)),
                    ("right", (cr, rt), (cr, rb)),
                ];
                for (side, from, to) in edges {
                    if interior(side) {
                        continue;
                    }
                    let table_edge = match side { "top" => self.grid.tables.at(r, c).top, "bottom" => self.grid.tables.at(r, c).bottom, _ => None };
                    let Some((style, color)) = side_border(cell, side).or_else(|| table_edge.map(|col| ("thin".to_string(), col.to_string()))) else { continue };
                    push_border(out, self.node(r, c, side), from, to, &style, &color, self.scale);
                }
            }
        }
    }

    fn texts(&self, tb: &TileBox, out: &mut Vec<Primitive>, turned: &mut Vec<NodeTransform>) -> DltResult<()> {
        for &(r, _, _) in &tb.rows {
            for &(c, _, _) in &tb.cols {
                if self.grid.is_covered(r, c) {
                    continue;
                }
                let Some(cell) = self.grid.cell(r, c) else { continue };
                if hidden_by_format(cell) {
                    continue;
                }
                // An icon or data bar with "show value" off hides the cell's value.
                let hidden = self.grid.cf.get(&(r, c)).is_some_and(|o| {
                    o.icon.as_ref().is_some_and(|i| !i.show_value) || o.data_bar.as_ref().is_some_and(|d| !d.show_value)
                });
                if hidden {
                    continue;
                }
                self.text_in_cell(tb, r, c, cell, out, turned)?;
            }
        }
        Ok(())
    }

    fn text_style(&self, cell: &WorkbookCell, look: crate::table_look::Look, over: Option<&crate::conditional::CfOverride>) -> Style {
        let family = if cell.font_family.is_empty() {
            self.grid.normal_family.clone()
        } else {
            cell.font_family.clone()
        };
        let size_pt = if cell.font_size > 0.0 { cell.font_size } else { self.grid.normal_pt };
        Style {
            font_family: family,
            font_size: emu(device_scaled(size_pt, self.scale)),
            color: over.and_then(|o| o.font_color.clone()).or_else(|| cell.color.clone().filter(|c| !c.is_empty())).or_else(|| look.font_color.map(str::to_string)).unwrap_or_else(|| "#000000".into()),
            fill: "none".into(),
            stroke: "none".into(),
            stroke_width: 0,
            bold: over.and_then(|o| o.bold).unwrap_or(cell.bold || look.bold),
            italic: over.and_then(|o| o.italic).unwrap_or(cell.italic),
            underline: cell.underline.then_some(true),
            strikethrough: match over.and_then(|o| o.strikethrough) { Some(v) => v.then_some(true), None => cell.strikethrough.then_some(true) },
            ..Style::default()
        }
    }

    fn text_in_cell(&self, tb: &TileBox, r: u32, c: u32, cell: &WorkbookCell, out: &mut Vec<Primitive>, turned: &mut Vec<NodeTransform>) -> DltResult<()> {
        let Some(area) = self.area(tb, r, c) else { return Ok(()) };
        let Some(angle) = rotation_degrees(cell.text_rotation) else {
            return self.text_box(tb, (r, c), cell, area, true, out);
        };
        // Rotated text is laid out in the cell turned about its centre, and each of its nodes is turned back by a transform.
        let (l, t, rr, b) = area;
        let (cx, cy) = ((l + rr) / 2.0, (t + b) / 2.0);
        let box_area = (cx - (b - t) / 2.0, cy - (rr - l) / 2.0, cx + (b - t) / 2.0, cy + (rr - l) / 2.0);
        let first = out.len();
        self.text_box(tb, (r, c), cell, box_area, false, out)?;
        let mut done: Vec<String> = Vec::new();
        for id in out[first..].iter().filter_map(node_of) {
            if done.contains(&id) {
                continue;
            }
            turned.push(NodeTransform {
                node_id: id.clone(),
                bounds: rect_emu(box_area),
                rotation_millidegrees: (-angle * 1000.0).round() as i32,
                flip_h: false,
                flip_v: false,
            });
            done.push(id);
        }
        Ok(())
    }

    /// Lays out the text of one cell inside `area` (l, t, r, b). `allow_spill` lets text run into blank neighbours.
    fn text_box(&self, tb: &TileBox, (r, c): (u32, u32), cell: &WorkbookCell, area: (f64, f64, f64, f64), allow_spill: bool, out: &mut Vec<Primitive>) -> DltResult<()> {
        let (l, t, rr, b) = area;
        let merged = self.grid.merge_at(r, c).is_some();
        let numeric = is_numeric(cell);
        let halign = halign(cell, numeric);
        let valign = valign(cell);
        let style = self.text_style(cell, self.grid.tables.at(r, c), self.grid.cf.get(&(r, c)));
        // Where Excel puts the glyphs of this font and size inside the cell (see `placement.rs`).
        let size_pt = if cell.font_size > 0.0 { cell.font_size } else { self.grid.normal_pt };
        let face = placement::placement(&style.font_family, device_scaled(size_pt, self.scale));
        let pad_x = face.inset_pt();
        let centre_shift = placement::CENTRE_SHIFT_PX * placement::DEVICE_PT * self.scale;
        let text = cell.display.as_str();

        let indent = f64::from(cell.indent) * INDENT_PT * self.scale;
        let (indent_l, indent_r) = match halign {
            Halign::Left => (indent, 0.0),
            Halign::Right => (0.0, indent),
            Halign::Center => (0.0, 0.0),
        };
        if cell.wrap {
            let (lo, hi) = (l + pad_x + indent_l, rr - pad_x - indent_r);
            // Excel steps wrapped lines of the normal font by the default row height (Malgun Gothic 11: 16.68 pt, cal_clip).
            // Other fonts keep the shaped line height.
            let normal_h = (style.font_family == self.grid.normal_family)
                .then(|| self.grid.default_row_pt * size_pt / self.grid.normal_pt * self.scale)
                .filter(|h| *h > 0.0);
            // Excel shows the first ceil(inner height / line height) lines (at least one), anchored by the vertical alignment.
            // Lines past that are clipped by the cell; a partly visible last line is drawn whole (no clip primitive here).
            // The inner padding here is the 0.48 pt border offset (not measured for wrapped text).
            let visible = |line_h: f64| ((b - t - 2.0 * GRID_ORIGIN_PT * self.scale) / line_h).ceil().max(1.0) as usize;
            // With the normal font the line height is known before wrapping, so the text is wrapped only as far as it shows.
            // Merged headers wrap inside the outer edges of the merged area.
            let edges = if self.grid.merge_at(r, c).is_some() { 2.0 * GRID_ORIGIN_PT * self.scale } else { 0.0 };
            let inner = (hi - lo - edges).max(0.0);
            let lines = wrap_lines(self.renderer, text, &style, emu(inner), normal_h.map_or(usize::MAX, visible))?;
            let mut shaped_lines = Vec::with_capacity(lines.len());
            for line in &lines {
                shaped_lines.push(shape(self.renderer, line, &style)?);
            }
            let line_h = normal_h.unwrap_or_else(|| shaped_lines.iter().map(|s| s.size.height).max().unwrap_or(0) as f64 / EMU_PT);
            let shown = if line_h > 0.0 { lines.len().min(visible(line_h)) } else { lines.len() };
            let block = line_h * shown as f64;
            // Baseline of the first line. Top: the top offset. Middle: the block centred in the cell, each line centred in
            // its own line pitch. Bottom: the last line's baseline sits the bottom offset above the bottom edge.
            let first_baseline = match valign {
                Valign::Top => t + face.top_baseline_pt(),
                Valign::Middle => t + ((b - t) - block) / 2.0 + face.centre_offset_pt(line_h),
                Valign::Bottom => b - face.bottom_baseline_pt() - line_h * (shown as f64 - 1.0),
            };
            for (i, (line, shaped)) in lines.into_iter().zip(shaped_lines).take(shown).enumerate() {
                if line.is_empty() {
                    continue;
                }
                let w = shaped.size.width as f64 / EMU_PT;
                let base = shaped.baseline as f64 / EMU_PT;
                let x = place(halign, lo, hi, w) + if halign == Halign::Center { centre_shift } else { 0.0 };
                let top = first_baseline + line_h * i as f64 - base;
                out.push(text_shape(self.node(r, c, &format!("l{i}")), x, top, w, line_h, base, line, style.clone(), shaped));
            }
            return Ok(());
        }

        let (lo, hi) = (l + pad_x + indent_l, rr - pad_x - indent_r);
        let avail = emu((hi - lo).max(0.0));
        let spill = self.spills.get(&(r, c)).filter(|_| !merged && allow_spill && !tb.cols[..tb.repeat_cols].iter().any(|col| col.0 == c));
        let (shown, shaped, x) = if let Some(s) = spill {
            let x = self.to_page(tb, s.start);
            let first = &tb.cols[tb.repeat_cols];
            let last = tb.cols.last().unwrap();
            let left = self.to_page(tb, self.left[s.first as usize]).max(first.1);
            let right = self.to_page(tb, self.left[s.last as usize + 1]).min(last.2);
            let cut_left = emu((left - x).max(0.0));
            let cut_right = emu((right - x).min(s.end - s.start).max(0.0));
            let (shown, shaped, offset) = visible_run(self.renderer, text, &style, cut_left, cut_right,
                s.first < first.0, s.last > last.0)?;
            (shown, shaped, x + offset as f64 / EMU_PT)
        } else {
            let (shown, shaped) = if numeric {
                fit_number(self.renderer, cell, &style, avail)?
            } else {
                fit_prefix(self.renderer, text, &style, avail)?
            };
            let width = shaped.size.width as f64 / EMU_PT;
            let x = place(halign, lo, hi, width) + if halign == Halign::Center { centre_shift } else { 0.0 };
            (shown, shaped, x)
        };
        if shown.is_empty() { return Ok(()); }
        let w = shaped.size.width as f64 / EMU_PT;
        let h = shaped.size.height as f64 / EMU_PT;
        let base = shaped.baseline as f64 / EMU_PT;
        let baseline = match valign {
            Valign::Top => t + face.top_baseline_pt(),
            Valign::Middle => t + face.centre_offset_pt(b - t),
            Valign::Bottom => b - face.bottom_baseline_pt(),
        };
        let top = baseline - base;
        out.push(text_shape(self.node(r, c, "text"), x, top, w, h, base, shown, style, shaped));
        Ok(())
    }
}

/// Turn of a cell's `textRotation` in degrees counter-clockwise. `None` for horizontal text (0) and stacked text (255).
pub(crate) fn rotation_degrees(value: u16) -> Option<f64> {
    match value {
        1..=90 => Some(f64::from(value)),
        91..=180 => Some(-f64::from(value - 90)),
        _ => None,
    }
}

/// The node id of a primitive, which node transforms refer to.
fn node_of(p: &Primitive) -> Option<String> {
    match p {
        Primitive::Text { node_id, .. }
        | Primitive::Shape { node_id, .. }
        | Primitive::Line { node_id, .. }
        | Primitive::Image { node_id, .. }
        | Primitive::Path { node_id, .. } => Some(node_id.clone()),
    }
}

/// A rectangle given as (left, top, right, bottom) in points, as page EMU.
fn rect_emu((l, t, r, b): (f64, f64, f64, f64)) -> Rect {
    Rect { x: emu(l), y: emu(t), width: emu(r - l), height: emu(b - t) }
}

/// Filled rectangle without a stroke.
fn rect_shape(node: String, area: (f64, f64, f64, f64), fill: &str) -> Primitive {
    let (l, t, r, b) = area;
    Primitive::Shape {
        node_id: node,
        bounds: Rect { x: emu(l), y: emu(t), width: emu(r - l), height: emu(b - t) },
        shape: "rect".into(),
        style: Style { fill: fill.into(), stroke: "none".into(), stroke_width: 0, ..Style::default() },
    }
}

fn line_shape(node: String, from: (f64, f64), to: (f64, f64), width_pt: f64, color: &str, dash: Option<StrokeDash>) -> Primitive {
    Primitive::Line {
        node_id: node,
        from: Point { x: emu(from.0), y: emu(from.1) },
        to: Point { x: emu(to.0), y: emu(to.1) },
        style: Style { stroke: color.into(), stroke_width: emu(width_pt), stroke_dash: dash, ..Style::default() },
        arrow: false,
    }
}

/// Border width in points at 100 % (Excel 16 at 600 dpi: thin 8 px, medium 16 px, thick 24 px, hair 1 px), dash, and
/// whether the style is a double line. Dash styles are not measured and keep their earlier widths.
fn border_style(style: &str) -> (f64, Option<StrokeDash>, bool) {
    match style {
        "hair" => (HAIRLINE_PT, Some(StrokeDash::Dotted), false),
        "dotted" => (0.75, Some(StrokeDash::Dotted), false),
        "dashed" | "dashDot" | "dashDotDot" | "slantDashDot" => (0.75, Some(StrokeDash::Dashed), false),
        "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" => (1.5, Some(StrokeDash::Dashed), false),
        "medium" => (1.92, None, false),
        "thick" => (2.88, None, false),
        "double" => (THIN_PT, None, true),
        _ => (THIN_PT, None, false),
    }
}

/// Style and colour of one side from the cell's `border` JSON, for example `{"left":{"style":"thin","color":"#000000"}}`.
fn side_border(cell: &WorkbookCell, side: &str) -> Option<(String, String)> {
    let v = cell.border.get(side)?;
    let style = v.get("style")?.as_str()?.to_string();
    if style.is_empty() || style == "none" {
        return None;
    }
    let color = v.get("color").and_then(Value::as_str).unwrap_or("#000000").to_string();
    Some((style, color))
}

fn push_border(out: &mut Vec<Primitive>, node: String, from: (f64, f64), to: (f64, f64), style: &str, color: &str, scale: f64) {
    let (width, dash, double) = border_style(style);
    let horizontal = (from.1 - to.1).abs() < f64::EPSILON;
    if double {
        // Two thin lines, each centred 0.96 pt either side of the grid line.
        for offset in [-THIN_PT * scale, THIN_PT * scale] {
            let (a, b) = if horizontal {
                ((from.0, from.1 + offset), (to.0, to.1 + offset))
            } else {
                ((from.0 + offset, from.1), (to.0 + offset, to.1))
            };
            out.push(line_shape(node.clone(), a, b, THIN_PT * scale, color, None));
        }
    } else {
        // A 1 px line starts on its grid line, so its centre is half a pixel past it; wider lines are centred on it.
        let shift = if style == "hair" { HAIRLINE_OFFSET_PT * scale } else { 0.0 };
        let (a, b) = if horizontal {
            ((from.0, from.1 + shift), (to.0, to.1 + shift))
        } else {
            ((from.0 + shift, from.1), (to.0 + shift, to.1))
        };
        out.push(line_shape(node, a, b, width * scale, color, dash));
    }
}

fn is_numeric(cell: &WorkbookCell) -> bool {
    match cell.value_kind.as_deref() {
        Some("number") | Some("date") => true,
        Some(_) => false,
        None => cell.numeric_value.is_some(),
    }
}

fn halign(cell: &WorkbookCell, numeric: bool) -> Halign {
    match cell.align.as_str() {
        "center" | "centerContinuous" => Halign::Center,
        "right" => Halign::Right,
        "left" | "fill" | "justify" | "distributed" => Halign::Left,
        _ if numeric => Halign::Right,
        _ => match cell.value_kind.as_deref() {
            Some("boolean") | Some("error") => Halign::Center,
            _ => Halign::Left,
        },
    }
}

fn valign(cell: &WorkbookCell) -> Valign {
    match cell.vertical_align.as_str() {
        "top" => Valign::Top,
        "center" | "middle" => Valign::Middle,
        _ => Valign::Bottom,
    }
}

/// Left edge of a run of `width` points placed in the band `lo..hi`.
pub(crate) fn place(halign: Halign, lo: f64, hi: f64, width: f64) -> f64 {
    match halign {
        Halign::Left => lo,
        Halign::Right => hi - width,
        Halign::Center => (lo + hi) / 2.0 - width / 2.0,
    }
}

/// A line of text. `top` is the top of its line box; the baseline sits `shaped.baseline` below it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn text_shape(
    node: String,
    x: f64,
    top: f64,
    width: f64,
    height: f64,
    baseline: f64,
    text: String,
    style: Style,
    mut shaped: ShapedText,
) -> Primitive {
    // Measured 600 dpi PDF origins drift by about 0.2 pt per 1000 pt from the page origin.
    let x = x * 1.0002 + 0.02;
    let top = top + placement::DEVICE_PT / 2.0;
    // In Arial 10 pt the printed run contracts by 0.4 pt per 1000 pt, visible across horizontal page breaks.
    if style.font_family.eq_ignore_ascii_case("Arial") && style.font_size == emu(device_scaled(10.0, 1.0)) {
        for glyph in &mut shaped.glyphs {
            glyph.position.x = (glyph.position.x as f64 * 0.9996).round() as i64;
        }
    }
    Primitive::Text {
        node_id: node,
        bounds: Rect { x: emu(x), y: emu(top), width: emu(width), height: emu(height) },
        origin: Point { x: emu(x), y: emu(top + baseline) },
        text,
        style,
        shaped,
    }
}

/// Shapes a run of text for the print grid. Excel prints each glyph advance as a whole number of device px (0.12 pt, 600 dpi).
/// Arial glyphs at 8 to 12 pt take that width from the font's `hdmx` table (`device_widths`), as Excel's PDFs show. Other glyphs
/// round their exact advance to the nearest device px. The glyphs are placed from those sums (X5-E).
pub(crate) fn shape(renderer: &dyn RenderProvider, text: &str, style: &Style) -> DltResult<ShapedText> {
    let mut shaped = renderer.shape_text(text, style)?;
    let step = (placement::DEVICE_PT * EMU_PT).round() as i64;
    let starts: Vec<u32> = shaped.glyphs.iter().map(|glyph| glyph.grapheme_start).collect();
    let table = device_widths::glyph_device_px(text, style, &starts);
    let mut x = shaped.glyphs.first().map_or(0, |g| g.position.x);
    for (glyph, px) in shaped.glyphs.iter_mut().zip(table) {
        glyph.position.x = x;
        let device_px = match px {
            Some(px) => i64::from(px),
            None => (glyph.advance_x as f64 / step as f64).round() as i64,
        };
        x += device_px * step;
    }
    if !shaped.glyphs.is_empty() {
        shaped.size.width = x;
    }
    Ok(shaped)
}

/// Formatted display is authoritative. Also protect older snapshots that retained raw text for empty sections.
pub(crate) fn hidden_by_format(cell: &WorkbookCell) -> bool {
    if cell.display.is_empty() { return true; }
    let code = &cell.number_format;
    if !code.contains(';') || cell.value_kind.as_deref() == Some("error") { return false; }
    let mut quoted = false;
    let mut chars = code.char_indices();
    let mut boundaries = [0; 3];
    let mut n = 0;
    while let Some((at, ch)) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '[' if !quoted => {
                if code[at + 1..].starts_with(['<', '>', '=']) { return false; }
                for (_, inner) in chars.by_ref() {
                    if inner == ']' { break; }
                }
            }
            '\\' | '_' | '*' if !quoted => { chars.next(); }
            ';' if !quoted && n < 3 => { boundaries[n] = at; n += 1; }
            _ => {}
        }
    }
    let section = match cell.numeric_value {
        Some(v) if v < 0.0 && n >= 1 => 1,
        Some(0.0) if n >= 2 => 2,
        Some(_) => 0,
        None if n == 3 => 3,
        None => return false,
    };
    let from = if section == 0 { 0 } else { boundaries[section - 1] + 1 };
    let to = if section == n { code.len() } else { boundaries[section] };
    matches!(&code[from..to], "" | "\"\"")
}

/// Keep intersecting glyphs at a page break. At an occupied neighbour, round the cut to the nearest glyph edge.
fn visible_run(renderer: &dyn RenderProvider, text: &str, style: &Style, left: i64, right: i64, prev: bool, next: bool) -> DltResult<(String, ShapedText, i64)> {
    let full = shape(renderer, text, style)?;
    if left == 0 && right >= full.size.width { return Ok((text.to_owned(), full, 0)); }
    let mut edges: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
    edges.push(text.len());
    let len = edges.len() - 1;
    let at = |i: usize| {
        if i == len { return full.size.width; }
        full.glyphs.get(full.glyphs.partition_point(|g| (g.grapheme_start as usize) < i))
            .map_or_else(|| full.size.width * i as i64 / len.max(1) as i64, |g| g.position.x)
    };
    let first = (0..len).find(|&i| if prev { at(i + 1) > left } else { at(i) >= left }).unwrap_or(len);
    let last = (first..len).find(|&i| {
        if next {
            at(i) >= right
        } else if full.glyphs.is_empty() {
            // Without glyph positions only include complete advances.
            at(i + 1) > right
        } else {
            (at(i) + at(i + 1)) / 2 > right
        }
    }).unwrap_or(len);
    let shown = &text[edges[first]..edges[last]];
    Ok((shown.to_owned(), shape(renderer, shown, style)?, at(first)))
}

fn fit_number(renderer: &dyn RenderProvider, cell: &WorkbookCell, style: &Style, width: i64) -> DltResult<(String, ShapedText)> {
    let full = shape(renderer, &cell.display, style)?;
    if full.size.width <= width { return Ok((cell.display.clone(), full)); }
    if let Some(value) = cell.numeric_value.filter(|v| v.is_finite() && (cell.number_format.is_empty() || cell.number_format.eq_ignore_ascii_case("general"))) {
        for digits in (0..=14).rev() {
            let sci = format!("{value:.digits$E}");
            let Some((mantissa, exp)) = sci.split_once('E') else { continue };
            let mantissa = if digits == 0 { mantissa } else { mantissa.trim_end_matches('0').trim_end_matches('.') };
            let candidate = format!("{mantissa}E{:+03}", exp.parse::<i32>().unwrap_or_default());
            let shaped = shape(renderer, &candidate, style)?;
            if shaped.size.width <= width { return Ok((candidate, shaped)); }
        }
    }
    let mark = shape(renderer, "#", style)?.size.width.max(1);
    let hashes = "#".repeat((width / mark).clamp(1, 32767) as usize);
    let shaped = shape(renderer, &hashes, style)?;
    Ok((hashes, shaped))
}

/// The longest run of leading graphemes of `text` whose shaped width is at most `max` EMU, with its shaping.
pub fn fit_prefix(renderer: &dyn RenderProvider, text: &str, style: &Style, max: i64) -> DltResult<(String, ShapedText)> {
    let full = shape(renderer, text, style)?;
    if full.size.width <= max {
        return Ok((text.to_string(), full));
    }
    let graphemes: Vec<&str> = text.graphemes(true).collect();
    let (mut lo, mut hi) = (0usize, graphemes.len());
    let mut best = (String::new(), shape(renderer, "", style)?);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = graphemes[..mid].concat();
        let shaped = shape(renderer, &candidate, style)?;
        if shaped.size.width <= max {
            lo = mid;
            best = (candidate, shaped);
        } else {
            hi = mid - 1;
        }
    }
    Ok(best)
}

/// Word wrap of `text` to `max` EMU, filling each line greedily (Excel 16). Explicit line breaks are kept. A line takes text up
/// to the last break opportunity that still fits. Breaks come after a space, and between two Hangul syllables: ko-KR text
/// splits as `있었습니` and `다.`, and `진` and `행될`. A long word takes as many whole graphemes as fit.
/// Wrapping stops after `max_lines` lines (the ones a cell shows), so a long text in a short cell is not wrapped to its end.
pub fn wrap_lines(renderer: &dyn RenderProvider, text: &str, style: &Style, max: i64, max_lines: usize) -> DltResult<Vec<String>> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut start = 0usize;
        loop {
            if lines.len() >= max_lines {
                return Ok(lines);
            }
            if paragraph[start..].trim().is_empty() {
                if start == 0 {
                    lines.push(String::new());
                }
                break;
            }
            if fits(renderer, &paragraph[start..], style, max)? {
                lines.push(paragraph[start..].trim_end().to_string());
                break;
            }
            let mut end = None;
            for at in break_opportunities(paragraph, start) {
                if fits(renderer, &paragraph[start..at], style, max)? {
                    end = Some(at);
                } else {
                    break;
                }
            }
            let end = match end {
                Some(at) => at,
                None => {
                    let rest = &paragraph[start..];
                    let (prefix, _) = fit_prefix(renderer, rest, style, max)?;
                    start + prefix.len().max(rest.graphemes(true).next().map_or(1, str::len))
                }
            };
            lines.push(paragraph[start..end].trim_end().to_string());
            start = end;
            while paragraph[start..].starts_with(' ') {
                start += 1;
            }
        }
    }
    Ok(lines)
}

/// Whether `text` (trailing spaces ignored) is at most `max` EMU wide in `style`.
fn fits(renderer: &dyn RenderProvider, text: &str, style: &Style, max: i64) -> DltResult<bool> {
    Ok(shape(renderer, text.trim_end(), style)?.size.width <= max)
}

/// Byte offsets after `start` where a wrapped line may begin: after a space, or between two Hangul characters. Lazy, so a line
/// reads only as far as it reaches.
fn break_opportunities(paragraph: &str, start: usize) -> impl Iterator<Item = usize> + '_ {
    let rest = &paragraph[start..];
    rest.chars()
        .zip(rest.char_indices().skip(1))
        .filter_map(move |(before, (at, after))| (before == ' ' || (is_hangul(before) && is_hangul(after))).then_some(start + at))
}

/// Hangul syllables and the Hangul jamo blocks.
fn is_hangul(c: char) -> bool {
    matches!(c, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}')
}

/// Printed headings (X5-E), calibrated on Excel 16 PDF output (head/h_mg11_small: Malgun Gothic 11, 100 %, gridlines off).
/// Each heading rule is a black rectangle 0.96 pt wide. Its line sits 0.06 pt after the cell boundary, and the rectangle starts
/// 0.06 pt before the line and ends 0.90 pt after it. The rules that frame the body run 0.84 pt past the body's right and
/// bottom edges. Labels are centred 0.84 pt right of their cell, column labels sit on the cell bottom like body text, and row
/// labels sit 0.48 pt higher.
const HEAD_RULE_PT: f64 = 0.96;
const HEAD_OFFSET_PT: f64 = 0.06;
const HEAD_SHIFT_PT: f64 = 0.84;
const HEAD_ROW_LABEL_RAISE_PT: f64 = 0.48;

/// A heading rule along an axis-aligned line from `from` to `to`, drawn as a filled rectangle.
fn head_rule(node: String, from: (f64, f64), to: (f64, f64), k: f64) -> Primitive {
    let o = HEAD_OFFSET_PT * k;
    let w = HEAD_RULE_PT * k;
    let area = if (from.0 - to.0).abs() < 1e-9 {
        let (a, b) = (from.1.min(to.1), from.1.max(to.1));
        (from.0 - o, a - o, from.0 - o + w, b + o)
    } else {
        let (a, b) = (from.0.min(to.0), from.0.max(to.0));
        (a - o, from.1 - o, b + o, from.1 - o + w)
    };
    rect_shape(node, area, GRID_COLOR)
}

impl Painter<'_, '_> {
    /// Printed headings of one tile: the row-heading column left of the body and the column-heading row above it, with their
    /// rules and labels. `origin` is the top-left corner of the heading block on the page; the tile body starts after it.
    pub fn headings(&self, tb: &TileBox, origin: (f64, f64), out: &mut Vec<Primitive>) -> DltResult<()> {
        if self.grid.heading_pt.is_none() {
            return Ok(());
        }
        let (Some(&(_, body_top, _)), Some(&(_, _, body_bottom))) = (tb.rows.first(), tb.rows.last()) else { return Ok(()) };
        let (Some(&(_, body_left, _)), Some(&(_, _, body_right))) = (tb.cols.first(), tb.cols.last()) else { return Ok(()) };
        let k = self.scale;
        let o = HEAD_OFFSET_PT * k;
        let shift = HEAD_SHIFT_PT * k;
        let (x0, y0) = origin;
        let sheet = self.sheet_no;
        let (frame_top, frame_left) = (y0 + o, x0 + o);
        let (right, bottom) = (body_right + o, body_bottom + o);
        let mut rules: Vec<Primitive> = Vec::new();
        let mut n = 0usize;
        let mut rule = |from: (f64, f64), to: (f64, f64)| {
            n += 1;
            head_rule(format!("s{sheet}-hrule-{n}"), from, to, k)
        };
        // Frame: top and left of the heading block, right and bottom of the body (both run past the body by the shift).
        rules.push(rule((frame_left, frame_top), (right + shift, frame_top)));
        rules.push(rule((frame_left, frame_top), (frame_left, bottom + shift)));
        rules.push(rule((right, frame_top), (right, bottom + shift)));
        rules.push(rule((frame_left, bottom), (right + shift, bottom)));
        // Column-heading rules: at the left edge of the body (also down the body) and at each column boundary in the heading row.
        let mut boundaries = vec![body_left];
        boundaries.extend(tb.cols.iter().take(tb.cols.len().saturating_sub(1)).map(|&(_, _, r)| r));
        for &b in &boundaries {
            rules.push(rule((b + o, frame_top + shift), (b + o, body_top + o + 0.72 * k)));
        }
        rules.push(rule((body_left + o, body_top + o + shift), (body_left + o, bottom + shift)));
        // Row-heading rules: at the top of the body and at each row boundary within the row-heading column.
        let mut row_bounds = vec![body_top];
        row_bounds.extend(tb.rows.iter().take(tb.rows.len().saturating_sub(1)).map(|&(_, _, b)| b));
        for &b in &row_bounds {
            rules.push(rule((x0 + o + 0.98 * k, b + o), (body_left + o + 0.72 * k, b + o)));
        }
        rules.push(rule((body_left + o + shift, body_top + o), (right + shift, body_top + o)));
        out.append(&mut rules);

        let style = Style {
            font_family: self.grid.normal_family.clone(),
            font_size: emu(self.grid.normal_pt),
            color: "#000000".into(),
            fill: "none".into(),
            stroke: "none".into(),
            stroke_width: 0,
            ..Style::default()
        };
        // The label font is the normal font at its own size (the label style is not scaled, as before).
        let face = placement::placement(&style.font_family, self.grid.normal_pt);
        let column_labels = tb.cols.iter().map(|&(c, l, r)| (format!("s{sheet}-hcol-{c}"), column_letters(c), (l + r) / 2.0 + o + shift, body_top));
        let row_labels = tb.rows.iter().map(|&(r, _, b)| (format!("s{sheet}-hrow-{r}"), r.to_string(), (x0 + body_left) / 2.0 + o + shift, b - HEAD_ROW_LABEL_RAISE_PT * k));
        // Bottom-aligned, as a body cell is: the baseline sits the font's bottom offset above the bottom edge.
        for (node, text, centre, bottom_edge) in column_labels.chain(row_labels) {
            let shaped = shape(self.renderer, &text, &style)?;
            let w = shaped.size.width as f64 / EMU_PT;
            let h = shaped.size.height as f64 / EMU_PT;
            let base = shaped.baseline as f64 / EMU_PT;
            let baseline = bottom_edge - face.bottom_baseline_pt();
            out.push(text_shape(node, centre - w / 2.0, baseline - base, w, h, base, text, style.clone(), shaped));
        }
        Ok(())
    }
}

/// `colour` (`#RRGGBB`) moved `amount` of the way towards white. Colours that do not parse stay as they are.
fn tint_towards_white(colour: &str, amount: f64) -> String {
    let Some(rgb) = crate::color::parse_rgb(colour.trim_start_matches('#')) else { return colour.to_string() };
    crate::color::rgb_text(rgb.map(|v| (f64::from(v) + (255.0 - f64::from(v)) * amount).round().clamp(0.0, 255.0) as u8))
}
