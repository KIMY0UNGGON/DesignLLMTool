//! Workbook pages (X5-E): Excel's print layout for worksheets, as `RenderScene` pages that the render engine
//! encodes as PDF or PNG. Pagination follows Excel: sheet sizes in points (96 dpi pixels x 0.75), scale or
//! fit-to-page, manual breaks, print titles, and "down, then over" page order.

pub mod a1;
mod charts;
pub mod color;
mod conditional;
mod device_widths;
mod icons;
mod draw;
mod geometry;
mod header;
mod objects;
mod paginate;
mod picture;
mod placement;
mod table_look;
mod table_style;
#[cfg(test)]
mod tests;

pub use charts::chart_scene;
pub use geometry::{parse_range, Span};
pub use header::{print_date, print_time};
pub use picture::picture_info;
pub use table_style::{builtin, TableStyleSpec};
pub use table_look::TableLooks;
pub use conditional::{evaluate, evaluate_detailed, CfEvaluation, CfGrid, CfOverride, CfValue, DataBarMark, IconMark};

use designllm_contracts::{
    AssetRef, Diagnostic, DltResult, Primitive, RenderPage, RenderProvider, RenderScene, Size, Style, WorkbookPageSetup, Worksheet,
};
use std::collections::BTreeMap;

/// A picture of a workbook drawing, stored as an asset, with its size in pixels (to cut it at the page edge).
#[derive(Debug, Clone)]
pub struct WorkbookImage {
    pub asset: AssetRef,
    pub width_px: u32,
    pub height_px: u32,
}

/// Text the layout needs besides the worksheets.
#[derive(Debug, Clone, Default)]
pub struct LayoutOptions {
    /// File name for `&F`.
    pub file_name: String,
    /// Date and time for `&D` and `&T`, already formatted by the caller.
    pub print_date: String,
    pub print_time: String,
    /// Pictures of the drawings by their package part name (`xl/media/image1.png`). A picture whose part is missing prints
    /// nothing. A chart frame without its cached picture is a bordered placeholder with the chart title.
    pub images: BTreeMap<String, WorkbookImage>,
    /// Chart parts by package name (`xl/charts/chart1.xml`), and the theme part (`xl/theme/theme1.xml`) they take their automatic
    /// colours and fonts from. A chart frame whose part is missing prints its placeholder.
    pub charts: BTreeMap<String, Vec<u8>>,
}

/// Lays out the visible sheets of a workbook, in tab order, into one scene. `page_index` runs across the sheets. A job of more
/// than `paginate::MAX_PAGES` pages keeps the first ones and carries a `WORKBOOK_PAGES_TRUNCATED` diagnostic.
pub fn layout(sheets: &[Worksheet], renderer: &dyn RenderProvider, options: &LayoutOptions) -> DltResult<RenderScene> {
    // Excel numbers &P and &N across the sheets of one print job, so every printed sheet is planned before any is laid out.
    let mut planned: Vec<SheetPlan<'_>> = Vec::new();
    let mut room = paginate::MAX_PAGES;
    let mut truncated = false;
    for (sheet_no, ws) in sheets.iter().enumerate().filter(|(_, ws)| ws.visible && !ws.very_hidden) {
        let setup: WorkbookPageSetup = ws.page_setup.clone().unwrap_or_default();
        let Some(mut grid) = geometry::Grid::build(ws, &setup, renderer, Some(&options.print_date)) else {
            if setup.print_area.is_some() {
                return Err(designllm_contracts::DltError::unsupported(format!("cannot lay out the print area of {}", ws.name)));
            }
            continue;
        };
        let mut plans = Vec::new();
        for area in std::mem::take(&mut grid.areas) {
            if room == 0 { truncated = true; break; }
            grid.print = area;
            let plan = paginate::plan(&grid, &setup, room);
            room -= plan.tiles.len();
            truncated |= plan.truncated;
            plans.push((area, plan));
        }
        planned.push(SheetPlan { sheet_no, ws, setup, grid, plans });
    }
    let job_total = (paginate::MAX_PAGES - room) as u32;
    let mut pages: Vec<RenderPage> = Vec::new();
    let mut diagnostics = Vec::new();
    for sheet in &mut planned {
        let before = pages.len() as u32;
        for (area, plan) in &sheet.plans {
            sheet.grid.print = *area;
            let numbering = Numbering { before, job_total, on_sheet: pages.len() as u32 - before };
            pages.append(&mut sheet_pages(sheet, plan, sheets, renderer, options, numbering, &mut diagnostics)?);
        }
    }
    for (index, page) in pages.iter_mut().enumerate() {
        page.page_index = index as u32;
    }
    diagnostics.extend(truncated.then(|| Diagnostic {
        code: "WORKBOOK_PAGES_TRUNCATED".into(),
        message: format!("the print job has more than {} pages; only the first {} are laid out", paginate::MAX_PAGES, paginate::MAX_PAGES),
        node_id: None,
        blocking: false,
        params: BTreeMap::new(),
    }));
    Ok(RenderScene {
        pages,
        font_fingerprint: renderer.font_catalog_fingerprint(),
        diagnostics,
        metadata: BTreeMap::new(),
        links: Vec::new(),
    })
}

/// One printed sheet with its grid and page plan, built once for the page count and the pages.
struct SheetPlan<'a> {
    sheet_no: usize,
    ws: &'a Worksheet,
    setup: WorkbookPageSetup,
    grid: geometry::Grid<'a>,
    plans: Vec<(Span, paginate::Plan)>,
}

/// The page boundaries of one sheet under its page setup, for the page-break preview: the first rows and first columns of the
/// pages after the first. Empty when the sheet has no printable cells. The print range is extended by the overflowing text
/// measured with `renderer`, as the printed pages are.
pub fn page_breaks(sheet: &Worksheet, setup: &WorkbookPageSetup, renderer: &dyn RenderProvider) -> (Vec<u32>, Vec<u32>) {
    let (mut rows, mut cols) = (Vec::new(), Vec::new());
    if let Some(mut grid) = geometry::Grid::new_measured(sheet, setup, renderer) {
        for area in std::mem::take(&mut grid.areas) {
            grid.print = area;
            let (r, c) = paginate::page_breaks(&grid, setup);
            rows.extend(r);
            cols.extend(c);
        }
        for axis in [&mut rows, &mut cols] {
            axis.sort_unstable();
            axis.dedup();
        }
    }
    (rows, cols)
}

/// The scene restricted to `page_indices` (every page when `None`), in the order given.
pub fn select_pages(scene: &RenderScene, page_indices: Option<&[u32]>) -> RenderScene {
    let Some(indices) = page_indices else { return scene.clone() };
    RenderScene {
        pages: indices.iter().filter_map(|&i| {
            // A full layout has consecutive indices. An earlier selection may have reordered them.
            scene.pages.get(i as usize).filter(|p| p.page_index == i)
                .or_else(|| scene.pages.iter().find(|p| p.page_index == i)).cloned()
        }).collect(),
        font_fingerprint: scene.font_fingerprint.clone(),
        diagnostics: scene.diagnostics.clone(),
        metadata: scene.metadata.clone(),
        links: scene.links.clone(),
    }
}

fn emu(pt: f64) -> i64 {
    draw::emu(pt)
}

/// Where a sheet's pages sit in its print job: the pages printed before it, and the job's page total.
#[derive(Debug, Clone, Copy)]
struct Numbering {
    before: u32,
    job_total: u32,
    on_sheet: u32,
}

fn sheet_pages(sheet: &SheetPlan<'_>, plan: &paginate::Plan, sheets: &[Worksheet], renderer: &dyn RenderProvider, options: &LayoutOptions, numbering: Numbering, diagnostics: &mut Vec<Diagnostic>) -> DltResult<Vec<RenderPage>> {
    let SheetPlan { sheet_no, ws, setup, grid, .. } = sheet;
    let sheet_no = *sheet_no;
    let scale = plan.scale;
    let paper = plan.paper;
    let (printable_w, printable_h) = paginate::printable(setup, paper);
    let margins = &setup.margins;
    let total = numbering.job_total;
    // A sheet with its own first page number starts there; otherwise numbering continues from the sheets before it.
    let first_number = if setup.use_first_page_number { setup.first_page_number } else { numbering.before + 1 };
    let painter = draw::Painter::new(grid, renderer, sheet_no, scale, setup.print_gridlines);
    let mut pages = Vec::with_capacity(plan.tiles.len());
    for (n, tile) in plan.tiles.iter().enumerate() {
        let (content_w, content_h) = tile_size(grid, tile, scale);
        // Printed headings take a strip on the left and on the top of the page; the body starts after them.
        let (head_w, head_h) = grid.heading_pt.map_or((0.0, 0.0), |(w, h)| (w * scale, h * scale));
        // The grid starts 0.48 pt inside the margin at every zoom (see `draw::GRID_ORIGIN_PT`): H04 at 73 % has the origin
        // at 0.48 pt, not scaled.
        let mut x = margins.left * 72.0 + draw::GRID_ORIGIN_PT;
        if setup.center_horizontally {
            x += (printable_w - content_w - head_w) / 2.0;
        }
        let mut y = margins.top * 72.0 + draw::GRID_ORIGIN_PT;
        if setup.center_vertically {
            y += (printable_h - content_h - head_h) / 2.0;
        }
        let tb = draw::TileBox::new(grid, tile, (x + head_w, y + head_h), scale);
        let mut primitives: Vec<Primitive> = Vec::new();
        let mut node_transforms = Vec::new();
        let mut node_clips = Vec::new();
        painter.paint(&tb, &mut primitives, &mut node_transforms, &mut node_clips)?;
        painter.masks(&tb, paper.width, &mut primitives);
        let charts = charts::ChartSource { parts: &options.charts, sheets };
        objects::draw(grid, tile, (x + head_w, y + head_h), scale, sheet_no, n, renderer, &options.images, &charts, &mut primitives, &mut node_transforms, &mut node_clips, diagnostics)?;
        painter.headings(&tb, (x, y), &mut primitives)?;
        let on_sheet = numbering.on_sheet + n as u32;
        let fields = header::Fields {
            page: first_number.saturating_add(on_sheet),
            pages: total,
            date: &options.print_date,
            time: &options.print_time,
            file: &options.file_name,
            sheet: &ws.name,
        };
        header_footer(&mut primitives, sheet_no, paper, setup, grid, &fields, renderer)?;
        pages.push(RenderPage {
            id: format!("sheet{sheet_no}-page{}", on_sheet + 1),
            page_index: 0,
            size: Size { width: emu(paper.width), height: emu(paper.height) },
            primitives,
            source_map: Vec::new(),
            node_transforms,
            node_clips,
        });
    }
    Ok(pages)
}

/// Width and height of a tile on the page in points, scale applied.
fn tile_size(grid: &geometry::Grid<'_>, tile: &paginate::Tile, scale: f64) -> (f64, f64) {
    let w: f64 = tile.cols.iter().map(|&c| draw::device_scaled(grid.col_pt[c as usize], scale)).sum();
    let h: f64 = tile.rows.iter().map(|&r| draw::device_scaled(grid.row_pt[r as usize], scale)).sum();
    (w, h)
}

/// Header and footer text of one page: three sections each, at the header and footer margins.
fn header_footer(
    out: &mut Vec<Primitive>,
    sheet_no: usize,
    paper: paginate::Paper,
    setup: &WorkbookPageSetup,
    grid: &geometry::Grid<'_>,
    fields: &header::Fields<'_>,
    renderer: &dyn RenderProvider,
) -> DltResult<()> {
    let m = &setup.margins;
    let style = Style {
        font_family: grid.normal_family.clone(),
        font_size: emu(grid.normal_pt),
        color: "#000000".into(),
        fill: "none".into(),
        stroke: "none".into(),
        stroke_width: 0,
        ..Style::default()
    };
    let left = m.left * 72.0;
    let right = paper.width - m.right * 72.0;
    for (is_header, band) in [(true, &setup.header), (false, &setup.footer)] {
        let sections = [
            (draw::Halign::Left, &band.left),
            (draw::Halign::Center, &band.center),
            (draw::Halign::Right, &band.right),
        ];
        for (index, (align, raw)) in sections.into_iter().enumerate() {
            let text = header::substitute(raw, fields);
            if text.is_empty() {
                continue;
            }
            let shaped = draw::shape(renderer, &text, &style)?;
            let w = shaped.size.width as f64 / draw::EMU_PT;
            let h = shaped.size.height as f64 / draw::EMU_PT;
            let base = shaped.baseline as f64 / draw::EMU_PT;
            let top = if is_header { m.header * 72.0 } else { paper.height - m.footer * 72.0 - h };
            let x = draw::place(align, left, right, w);
            let kind = if is_header { "hdr" } else { "ftr" };
            out.push(draw::text_shape(
                format!("s{sheet_no}-{kind}-{index}"),
                x,
                top,
                w,
                h,
                base,
                text,
                style.clone(),
                shaped,
            ));
        }
    }
    Ok(())
}
