//! The charts a worksheet draws (X5-F). The chart part is read with its cached values, and every sheet reference in it (series
//! values, x values, names, categories) is read again from the workbook's current cells, so the chart shows the cells as they
//! are now, as Excel draws it.

use crate::draw::emu;
use crate::geometry::{parse_range, Grid, Span};
use crate::objects::object_rect;
use designllm_contracts::{
    DltResult, Rect, RenderPage, RenderProvider, RenderScene, Size, WorkbookCell, WorkbookDrawingKind, Worksheet,
};
use designllm_drawingml_chart::Chart;
use std::collections::{BTreeMap, HashMap};

/// The scene of chart drawing `drawing` of sheet `sheet` (both zero-based), as one page the size of the chart (X5-F): what the
/// desktop's grid and chart sheet show. `parts` are the workbook's chart parts by package name. None when that drawing is not a
/// chart the renderer draws.
pub fn chart_scene(sheets: &[Worksheet], sheet: usize, drawing: usize, parts: &BTreeMap<String, Vec<u8>>, renderer: &dyn RenderProvider) -> DltResult<Option<RenderScene>> {
    let Some(ws) = sheets.get(sheet) else { return Ok(None) };
    let Some(item) = ws.drawings.get(drawing) else { return Ok(None) };
    let WorkbookDrawingKind::Chart { part, .. } = &item.kind else { return Ok(None) };
    let Some(chart) = drawn_chart(&ChartSource { parts, sheets }, part) else { return Ok(None) };
    let Some(grid) = Grid::build(ws, &Default::default(), renderer, None) else { return Ok(None) };
    let (x0, y0, x1, y1) = object_rect(&grid, item);
    let size = Size { width: emu(x1 - x0), height: emu(y1 - y0) };
    let id = format!("chart-s{sheet}-d{drawing}");
    let bounds = Rect { x: 0, y: 0, width: size.width, height: size.height };
    // X10: the axis titles too; a vertical title is turned by its node transform.
    let (primitives, node_transforms) = designllm_drawingml_chart::paint_turned(&chart, bounds, &id, renderer)?;
    Ok(Some(RenderScene {
        pages: vec![RenderPage { id: id.clone(), page_index: 0, size, primitives, source_map: Vec::new(), node_transforms, node_clips: Vec::new() }],
        font_fingerprint: renderer.font_catalog_fingerprint(),
        diagnostics: Vec::new(),
        metadata: BTreeMap::new(),
        links: Vec::new(),
    }))
}

/// The package name of the theme part, which the chart's automatic colours and fonts come from.
pub(crate) const THEME_PART: &str = "xl/theme/theme1.xml";

/// What the charts are drawn from: the chart parts and the theme by package name, and the workbook's sheets.
pub(crate) struct ChartSource<'a> {
    pub parts: &'a BTreeMap<String, Vec<u8>>,
    pub sheets: &'a [Worksheet],
}

/// The chart of package part `part`, parsed and with its references read from the current cells. None when the part is missing
/// or the chart is not one the renderer draws (the caller then draws its placeholder).
pub(crate) fn drawn_chart(source: &ChartSource<'_>, part: &str) -> Option<Chart> {
    let bytes = source.parts.get(part)?;
    let theme = source.parts.get(THEME_PART).map(Vec::as_slice);
    let mut chart = designllm_drawingml_chart::parse(bytes, theme)?;
    resolve(&mut chart, source.sheets);
    Some(chart)
}

/// Replaces the cached values of `chart` with the values of its sheet references, and makes every series as long as the
/// categories. A reference to a sheet that does not exist keeps the cached values.
pub(crate) fn resolve(chart: &mut Chart, sheets: &[Worksheet]) {
    if let Some(other) = &mut chart.secondary {
        resolve(other, sheets);
    }
    if let Some(labels) = chart.category_ref.as_deref().and_then(|reference| texts(sheets, reference)) {
        chart.categories = labels;
    }
    for series in &mut chart.series {
        if let Some(values) = series.value_ref.as_deref().and_then(|reference| numbers(sheets, reference)) {
            series.values = values;
        }
        if let Some(values) = series.x_ref.as_deref().and_then(|reference| numbers(sheets, reference)) {
            series.x_values = values;
        }
        if let Some(name) = series.name_ref.as_deref().and_then(|reference| texts(sheets, reference)).and_then(|names| names.into_iter().next()) {
            series.name = name;
        }
    }
    // A category range can be longer than the series (Excel's one-point chart with a two-cell label range).
    let count = chart.series.iter().map(|s| {
        if s.drawn == designllm_drawingml_chart::Drawn::Scatter { s.values.len().max(s.x_values.len()) } else { s.values.len() }
    }).max().unwrap_or(0);
    chart.categories.truncate(count);
    while chart.categories.len() < count {
        chart.categories.push((chart.categories.len() + 1).to_string());
    }
    for series in &mut chart.series {
        series.values.resize(count, None);
        series.x_values.resize(count, None);
    }
}

/// The cells of a sheet by (row, column), both one-based.
fn cells_of(sheet: &Worksheet) -> HashMap<(u32, u32), &WorkbookCell> {
    sheet.cells.iter().filter_map(|(key, cell)| crate::geometry::parse_cell(key).map(|rc| (rc, cell))).collect()
}

/// The positions of a span in reading order: down one column, across one row, or row by row for a block.
fn positions(span: Span) -> Vec<(u32, u32)> {
    if span.c0 == span.c1 {
        (span.r0..=span.r1).map(|r| (r, span.c0)).collect()
    } else if span.r0 == span.r1 {
        (span.c0..=span.c1).map(|c| (span.r0, c)).collect()
    } else {
        (span.r0..=span.r1).flat_map(|r| (span.c0..=span.c1).map(move |c| (r, c))).collect()
    }
}

/// The sheet a reference names and the span it covers. None for a reference to a sheet the workbook does not have.
fn locate<'a>(sheets: &'a [Worksheet], reference: &str) -> Option<(&'a Worksheet, Span)> {
    let (sheet_name, _) = reference.rsplit_once('!')?;
    let name = match sheet_name.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("''", "'"),
        None => sheet_name.to_string(),
    };
    let sheet = sheets.iter().find(|s| s.name.eq_ignore_ascii_case(&name))?;
    Some((sheet, parse_range(reference)?))
}

/// The numbers of a range. A blank cell is a gap; a text cell counts as zero, as Excel plots it.
fn numbers(sheets: &[Worksheet], reference: &str) -> Option<Vec<Option<f64>>> {
    let (sheet, span) = locate(sheets, reference)?;
    let cells = cells_of(sheet);
    Some(
        positions(span)
            .into_iter()
            .map(|position| {
                let cell = cells.get(&position)?;
                if let Some(value) = cell.numeric_value {
                    return Some(value);
                }
                let text = cell.display.trim();
                if text.is_empty() {
                    None
                } else {
                    Some(text.parse::<f64>().unwrap_or(0.0))
                }
            })
            .collect(),
    )
}

/// The texts of a range: what each cell shows.
fn texts(sheets: &[Worksheet], reference: &str) -> Option<Vec<String>> {
    let (sheet, span) = locate(sheets, reference)?;
    let cells = cells_of(sheet);
    Some(positions(span).into_iter().map(|position| cells.get(&position).map(|cell| cell.display.clone()).unwrap_or_default()).collect())
}
