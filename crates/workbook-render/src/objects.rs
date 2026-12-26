//! Worksheet drawings. Pictures use a source crop and charts keep the same plot under a page clip.
//! Shapes and lines are printed on the page of their top-left corner.

use crate::charts::{drawn_chart, ChartSource};
use crate::draw::{emu, place, text_shape, wrap_lines, Halign, EMU_PT};
use crate::geometry::Grid;
use crate::paginate::Tile;
use crate::WorkbookImage;
use designllm_contracts::{
    DltResult, NodeClip, NodeTransform, PixelRect, Point, Primitive, Rect, RenderProvider, Style, WorkbookAnchor, WorkbookDrawing, WorkbookDrawingKind,
};
use std::collections::BTreeMap;

/// Inset of shape text from the left and right edges, and from the top and bottom edges, in points (OOXML defaults).
const TEXT_INSET_X_PT: f64 = 7.2;
const TEXT_INSET_Y_PT: f64 = 3.6;
/// Outline of a chart placeholder, in points, and its colours.
const CHART_FRAME_PT: f64 = 0.75;
const CHART_FRAME: &str = "#7F7F7F";
const CHART_FILL: &str = "#FFFFFF";
/// Outline of a line whose file gives none, in points.
const DEFAULT_LINE_PT: f64 = 0.75;

pub(crate) fn printable(drawing: &WorkbookDrawing) -> bool {
    drawing.to.is_none() || drawing.size_emu != designllm_drawingml_chart::workbook::SCREEN_ONLY_EXTENT
}

/// Width of a column (1-based index) in points, unscaled.
fn col_width(grid: &Grid, column: u32) -> f64 {
    grid.col_pt.get(column as usize).copied().unwrap_or(grid.default_col_pt)
}

/// Height of a row (1-based index) in points, unscaled.
fn row_height(grid: &Grid, row: u32) -> f64 {
    grid.row_pt.get(row as usize).copied().unwrap_or(grid.default_row_pt)
}

/// The point of an anchor, in points from the sheet's A1. Its 0-based column and row are the 1-based ones before it, so their
/// left and top edges are the edges through the columns and rows before them.
fn anchor_point(grid: &Grid, anchor: WorkbookAnchor) -> (f64, f64) {
    (
        grid.col_edges.through(anchor.col) + anchor.col_off as f64 / EMU_PT,
        grid.row_edges.through(anchor.row) + anchor.row_off as f64 / EMU_PT,
    )
}

/// The object's rectangle on the sheet in points: (left, top, right, bottom).
pub(crate) fn object_rect(grid: &Grid, drawing: &WorkbookDrawing) -> (f64, f64, f64, f64) {
    let (x0, y0) = anchor_point(grid, drawing.from);
    let (x1, y1) = match drawing.to {
        Some(to) => anchor_point(grid, to),
        None => (x0 + drawing.size_emu.0 as f64 / EMU_PT, y0 + drawing.size_emu.1 as f64 / EMU_PT),
    };
    (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

/// The rectangle of a page's tile on the sheet in points: (left, top, right, bottom). Tile indices are 1-based.
fn tile_rect(grid: &Grid, tile: &Tile) -> (f64, f64, f64, f64) {
    let left = tile.cols.get(tile.repeat_cols).map_or(0.0, |&c| grid.col_edges.through(c - 1));
    let width: f64 = tile.cols[tile.repeat_cols..].iter().map(|&c| col_width(grid, c)).sum();
    let top = tile.rows.get(tile.repeat_rows).map_or(0.0, |&r| grid.row_edges.through(r - 1));
    let height: f64 = tile.rows[tile.repeat_rows..].iter().map(|&r| row_height(grid, r)).sum();
    (left, top, left + width, top + height)
}

/// A picture's source window for the part of it between `from` and `to` (both in points) of the object's span `start..end`,
/// as fractions of the source picture. `crop` is the file's cut from the left, top, right and bottom.
fn source_fraction(crop_lo: f64, crop_hi: f64, start: f64, end: f64, from: f64, to: f64) -> (f64, f64) {
    let span = end - start;
    let visible = 1.0 - crop_lo - crop_hi;
    (crop_lo + (from - start) / span * visible, crop_lo + (to - start) / span * visible)
}

/// Draws the drawings of one page. `origin` is where the tile's first body cell starts on the page, `scale` the page scale.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    grid: &Grid<'_>,
    tile: &Tile,
    origin: (f64, f64),
    scale: f64,
    sheet_no: usize,
    page_no: usize,
    renderer: &dyn RenderProvider,
    images: &BTreeMap<String, WorkbookImage>,
    charts: &ChartSource<'_>,
    out: &mut Vec<Primitive>,
    turns: &mut Vec<NodeTransform>,
    clips: &mut Vec<NodeClip>,
    diagnostics: &mut Vec<designllm_contracts::Diagnostic>,
) -> DltResult<()> {
    if grid.drawings.is_empty() {
        return Ok(());
    }
    let (tl, tt, tr, tb) = tile_rect(grid, tile);
    let origin = (
        origin.0 + tile.cols[..tile.repeat_cols].iter().map(|&c| crate::draw::device_scaled(col_width(grid, c), scale)).sum::<f64>(),
        origin.1 + tile.rows[..tile.repeat_rows].iter().map(|&r| crate::draw::device_scaled(row_height(grid, r), scale)).sum::<f64>(),
    );
    let page_x = |x: f64| origin.0 + (x - tl) * scale;
    let page_y = |y: f64| origin.1 + (y - tt) * scale;
    let page_rect = |l: f64, t: f64, r: f64, b: f64| Rect {
        x: emu(page_x(l)),
        y: emu(page_y(t)),
        width: emu((r - l) * scale),
        height: emu((b - t) * scale),
    };
    let family = grid.normal_family.clone();
    for (k, drawing) in grid.drawings.iter().enumerate() {
        if !printable(drawing) { continue; }
        let (x0, y0, x1, y1) = object_rect(grid, drawing);
        let node = format!("s{sheet_no}-p{page_no}-obj{k}");
        // Only the tile that holds the object's top-left corner prints a whole object.
        let owner = x0 >= tl && x0 < tr && y0 >= tt && y0 < tb;
        match &drawing.kind {
            WorkbookDrawingKind::Picture { media, crop } => {
                let Some(image) = images.get(media) else { continue };
                let (ix0, iy0, ix1, iy1) = (x0.max(tl), y0.max(tt), x1.min(tr), y1.min(tb));
                if ix1 <= ix0 || iy1 <= iy0 || x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let crop = sanitized_crop(*crop);
                let (u0, u1) = source_fraction(crop[0], crop[2], x0, x1, ix0, ix1);
                let (v0, v1) = source_fraction(crop[1], crop[3], y0, y1, iy0, iy1);
                let (pw, ph) = (f64::from(image.width_px.max(1)), f64::from(image.height_px.max(1)));
                let px = (u0 * pw).round().clamp(0.0, pw - 1.0);
                let py = (v0 * ph).round().clamp(0.0, ph - 1.0);
                let width = ((u1 - u0) * pw).round().clamp(1.0, pw - px);
                let height = ((v1 - v0) * ph).round().clamp(1.0, ph - py);
                out.push(Primitive::Image {
                    node_id: node,
                    bounds: page_rect(ix0, iy0, ix1, iy1),
                    asset: image.asset.clone(),
                    fit: None,
                    image_crop_pixel_rect: Some(PixelRect { x: px as u32, y: py as u32, width: width as u32, height: height as u32 }),
                    style: None,
                });
            }
            WorkbookDrawingKind::Shape { preset, fill, line, line_width_emu, arrow_end, text, text_size_pt, text_color, bold, align, anchor_middle } => {
                if !owner {
                    continue;
                }
                let width_emu = if *line_width_emu > 0 { *line_width_emu } else { emu(DEFAULT_LINE_PT * scale) };
                if preset == "line" || preset == "straightConnector1" {
                    // A connector runs from the top-left to the bottom-right corner, mirrored by its flips.
                    let (mut sx, mut ex) = (x0, x1);
                    let (mut sy, mut ey) = (y0, y1);
                    if drawing.flip_h {
                        std::mem::swap(&mut sx, &mut ex);
                    }
                    if drawing.flip_v {
                        std::mem::swap(&mut sy, &mut ey);
                    }
                    out.push(Primitive::Line {
                        node_id: node,
                        from: Point { x: emu(page_x(sx)), y: emu(page_y(sy)) },
                        to: Point { x: emu(page_x(ex)), y: emu(page_y(ey)) },
                        style: Style {
                            stroke: line.clone().unwrap_or_else(|| "#000000".into()),
                            stroke_width: width_emu,
                            fill: "none".into(),
                            ..Style::default()
                        },
                        arrow: *arrow_end,
                    });
                    continue;
                }
                let style = Style {
                    fill: fill.clone().unwrap_or_else(|| "none".into()),
                    stroke: line.clone().unwrap_or_else(|| "none".into()),
                    stroke_width: if line.is_some() { width_emu } else { 0 },
                    ..Style::default()
                };
                out.push(Primitive::Shape { node_id: node.clone(), bounds: page_rect(x0, y0, x1, y1), shape: preset.clone(), style });
                let area = (page_x(x0), page_y(y0), page_x(x1), page_y(y1));
                let size_pt = if *text_size_pt > 0.0 { *text_size_pt } else { 11.0 };
                let text_style = TextStyle { family: &family, size_pt, color: text_color.as_deref(), bold: *bold, align, middle: *anchor_middle };
                push_text(renderer, &format!("{node}-txt"), area, text, &text_style, scale, out)?;
            }
            WorkbookDrawingKind::Chart { title, media, part, .. } => {
                let (left, top, right, bottom) = (x0.max(tl), y0.max(tt), x1.min(tr), y1.min(tb));
                if right <= left || bottom <= top { continue; }
                let split = (left, top, right, bottom) != (x0, y0, x1, y1);
                let rect = page_rect(left, top, right, bottom);
                if split {
                    clips.push(NodeClip { node_id: node.clone(), rect });
                }
                if let Some(chart) = drawn_chart(charts, part) {
                    let bounds = page_rect(x0, y0, x1, y1);
                    // X10: with the axis titles; a vertical title is turned by its node transform.
                    let (primitives, turned) = designllm_drawingml_chart::paint_turned(&chart, bounds, &node, renderer)?;
                    if split {
                        clips.extend(turned.iter().map(|t| NodeClip { node_id: t.node_id.clone(), rect }));
                    }
                    // PDF extraction sees text even behind a clip. Omit labels outside this slice altogether.
                    out.extend(primitives.into_iter().filter(|p| match p {
                        Primitive::Text { bounds, node_id, .. } if split => {
                            let bounds = if turned.iter().any(|t| t.node_id == *node_id) {
                                Rect {
                                    x: bounds.x + (bounds.width - bounds.height) / 2,
                                    y: bounds.y + (bounds.height - bounds.width) / 2,
                                    width: bounds.height, height: bounds.width,
                                }
                            } else { *bounds };
                            bounds.x < rect.x + rect.width && bounds.x + bounds.width > rect.x
                                && bounds.y < rect.y + rect.height && bounds.y + bounds.height > rect.y
                        }
                        _ => true,
                    }));
                    turns.extend(turned);
                    continue;
                }
                if let Some(image) = media.as_ref().and_then(|m| images.get(m)) {
                    out.push(Primitive::Image {
                        node_id: node,
                        bounds: page_rect(x0, y0, x1, y1),
                        asset: image.asset.clone(),
                        fit: None,
                        image_crop_pixel_rect: None,
                        style: None,
                    });
                    continue;
                }
                let id = format!("chart-s{sheet_no}-d{k}");
                if !diagnostics.iter().any(|d| d.node_id.as_ref() == Some(&id)) {
                    diagnostics.push(designllm_contracts::Diagnostic {
                        code: "WORKBOOK_CHART_PLACEHOLDER".into(),
                        message: format!("{} chart {} ({}): no drawable series or cached picture", charts.sheets[sheet_no].name, k + 1, drawing.name),
                        node_id: Some(id), blocking: false, params: BTreeMap::new(),
                    });
                }
                let style = Style {
                    fill: CHART_FILL.into(),
                    stroke: CHART_FRAME.into(),
                    stroke_width: emu(CHART_FRAME_PT * scale),
                    ..Style::default()
                };
                out.push(Primitive::Shape { node_id: node.clone(), bounds: page_rect(x0, y0, x1, y1), shape: "rect".into(), style });
                if owner && !title.is_empty() {
                    let area = (page_x(x0), page_y(y0), page_x(x1), page_y(y1));
                    let text_style = TextStyle { family: &family, size_pt: 11.0, color: None, bold: true, align: "ctr", middle: false };
                    push_text(renderer, &format!("{node}-title"), area, std::slice::from_ref(title), &text_style, scale, out)?;
                }
            }
            WorkbookDrawingKind::Unsupported { .. } => {}
        }
    }
    Ok(())
}

/// A crop that keeps a positive part of the picture; anything else is no crop.
fn sanitized_crop(crop: [f64; 4]) -> [f64; 4] {
    let ok = crop.iter().all(|v| (0.0..1.0).contains(v)) && crop[0] + crop[2] < 1.0 && crop[1] + crop[3] < 1.0;
    if ok {
        crop
    } else {
        [0.0; 4]
    }
}

/// How the text of a shape is set.
struct TextStyle<'a> {
    family: &'a str,
    size_pt: f64,
    color: Option<&'a str>,
    bold: bool,
    /// `l`, `ctr` or `r`.
    align: &'a str,
    /// Vertically centred instead of top-aligned.
    middle: bool,
}

/// Lines of text inside `area` (page points: left, top, right, bottom). Each paragraph wraps to the inset width; an empty
/// paragraph keeps its line.
fn push_text(
    renderer: &dyn RenderProvider,
    node: &str,
    area: (f64, f64, f64, f64),
    paragraphs: &[String],
    text: &TextStyle<'_>,
    scale: f64,
    out: &mut Vec<Primitive>,
) -> DltResult<()> {
    if paragraphs.iter().all(|p| p.is_empty()) {
        return Ok(());
    }
    let (l, t, r, b) = area;
    let (lo, hi) = (l + TEXT_INSET_X_PT * scale, r - TEXT_INSET_X_PT * scale);
    if hi <= lo {
        return Ok(());
    }
    let style = Style {
        font_family: text.family.to_string(),
        font_size: emu(text.size_pt * scale),
        color: text.color.unwrap_or("#000000").to_string(),
        fill: "none".into(),
        stroke: "none".into(),
        stroke_width: 0,
        bold: text.bold,
        ..Style::default()
    };
    let halign = match text.align {
        "ctr" => Halign::Center,
        "r" => Halign::Right,
        _ => Halign::Left,
    };
    let mut rows: Vec<String> = Vec::new();
    for paragraph in paragraphs {
        if paragraph.is_empty() {
            rows.push(String::new());
        } else {
            rows.extend(wrap_lines(renderer, paragraph, &style, emu(hi - lo), usize::MAX)?);
        }
    }
    // Every line takes the font's line box, as in a cell.
    let reference = renderer.shape_text("A", &style)?;
    let line_h = reference.size.height as f64 / EMU_PT;
    let base = reference.baseline as f64 / EMU_PT;
    let total = line_h * rows.len() as f64;
    let mut top = if text.middle { (t + b - total) / 2.0 } else { t + TEXT_INSET_Y_PT * scale };
    for (i, line) in rows.iter().enumerate() {
        if !line.is_empty() {
            let shaped = renderer.shape_text(line, &style)?;
            let w = shaped.size.width as f64 / EMU_PT;
            let x = place(halign, lo, hi, w);
            out.push(text_shape(format!("{node}-l{i}"), x, top, w, line_h, base, line.clone(), style.clone(), shaped));
        }
        top += line_h;
    }
    Ok(())
}
