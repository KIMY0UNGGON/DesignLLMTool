//! DrawingML charts (`c:chartSpace`), read from their cached values and drawn with rectangles, ellipses, lines and paths.
//!
//! Format-neutral: the same code draws a chart in any container (DOCX, PPTX). The caller finds the chart part, reads its
//! bytes and the theme part, and passes them to [`parse`]; [`paint`] returns the primitives at a bounds rectangle. A chart is
//! read from the caches of its series (`c:cat` and `c:val` as `strCache` / `numCache` or the literal forms); an embedded
//! workbook is never read.
//!
//! Supported: clustered and stacked bar and column charts (`c:barDir` `col` or `bar`), line charts with standard grouping,
//! area, scatter, pie and doughnut charts, and column/line/area combinations with one or two axis pairs.
//! Colours resolve through the theme's colour scheme with `lumMod`, `lumOff`, `tint` and `shade` (the shared DrawingML rule,
//! `contracts::color::apply_drawingml_transforms`). Text sizes and colours come from the
//! `txPr` of each element (title, axes, legend, data labels). Data labels show the value for clustered and stacked bars, lines
//! and pies.
//! Not drawn: tick marks, smoothed lines, per-point labels (`c:dLbl`), pie explosion, marker shapes other than a circle,
//! gradient and pattern fills (the automatic colour is used instead).

use std::collections::BTreeMap;

pub mod workbook;
pub mod write;
pub use write::{ChartCache, SeriesCache};

use designllm_contracts::{DltResult, FillRule, Id, NodeTransform, PathCommand, PathSpec, Point, Primitive, Rect, RenderProvider, Style, WorkbookChartSeries, WorkbookChartSpec, WorkbookChartType, EMU_PER_PT};
use roxmltree::Node;

/// The DrawingML chart namespace (the `a:graphicData` URI of a chart and the `c:` prefix of its parts).
pub const NS_CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_C: &str = NS_CHART;
/// The family when the document theme names no minor face.
const DEFAULT_FAMILY: &str = "Pretendard";
/// The Office 2013 accents, used when the theme part is missing (accent1 to accent6).
const OFFICE_ACCENTS: [&str; 6] = ["#4472C4", "#ED7D31", "#A5A5A5", "#FFC000", "#5B9BD5", "#70AD47"];
const DEFAULT_TEXT: &str = "#595959";
const DEFAULT_LABEL: &str = "#404040";
const DEFAULT_GRID: &str = "#D9D9D9";
const DEFAULT_LINE: i64 = 9_525;
/// The width of a line series when its `a:ln` gives none (2.25 pt, the Office default).
const DEFAULT_SERIES_LINE: i64 = 28_575;
const MARKER_SIZE: i64 = 5;
const TITLE_SIZE: i64 = 14 * EMU_PER_PT;
const AXIS_SIZE: i64 = 10 * EMU_PER_PT;
const AXIS_TITLE_SIZE: i64 = 10 * EMU_PER_PT;
/// The most major intervals an automatic value axis takes (X10). The one Excel export compared (S5, visual, not COM) drew data
/// up to 4.5 as 0 to 5 by 0.5: ten intervals.
const MAX_INTERVALS: f64 = 10.0;
/// The room one tick label of an automatic value axis needs along the axis, in label heights: fewer intervals fit a short axis.
/// Not fitted to Excel yet (needs the COM readback of MajorUnit at several chart heights).
const TICK_ROOM: f64 = 1.5;
/// Padding inside the chart area, the gap between an axis label and its axis, between the title and the plot, and between
/// the plot and the legend, and the gap between a data label and its bar or point (EMU). Measured against Word's rendering.
const PAD: i64 = 8 * EMU_PER_PT;
const AXIS_GAP: i64 = 8 * EMU_PER_PT;
const TITLE_GAP: i64 = 12 * EMU_PER_PT;
const LEGEND_GAP: i64 = 10 * EMU_PER_PT;
const GAP: i64 = 3 * EMU_PER_PT;
const KEY_GAP: i64 = 3 * EMU_PER_PT;
const ENTRY_GAP: i64 = 12 * EMU_PER_PT;
const ROW_GAP: i64 = 2 * EMU_PER_PT;
/// Upper bounds on the cached points of one series and on the ticks of an axis (a corrupt cache cannot exhaust memory).
const MAX_POINTS: usize = 100_000;
const MAX_TICKS: usize = 500;

/// What a chart draws: the chart type of its plot area. A combined chart (`Combo`) draws its columns and its lines or areas on one
/// set of axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Columns (`horizontal` false) or bars. `stacked` puts the series of a category on one another.
    Bar { horizontal: bool, stacked: bool },
    Line,
    /// Filled areas from zero. `stacked` puts each series on the one below it.
    Area { stacked: bool },
    /// Markers at numeric x and y positions; both axes are value axes.
    Scatter,
    /// Columns with lines or areas on the same axes.
    Combo,
    Pie,
    /// A doughnut; `hole` is the hole's diameter in percent of the outer diameter.
    Doughnut { hole: i64 },
}

/// The plot a series is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Bar,
    Line,
    Area,
    Scatter,
    Pie,
}

/// A font of chart text: size and colour (EMU, `#RRGGBB`) and weight.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub size: i64,
    pub color: String,
    pub bold: bool,
}

/// The value labels of a series: their position (`ctr`, `inEnd`, `inBase`, `outEnd`, `t`, `b`, `l`, `r`, `bestFit`) and the
/// number format (None: the source format of the values).
#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    pub position: String,
    pub format: Option<String>,
    pub text: TextStyle,
}

/// One series: its fills and outline, and its cached values per category (None where the cache has no point). `x_values` are the
/// x positions of a scatter series. `value_ref`, `x_ref` and `name_ref` are the sheet references of the series, when it has them.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    /// The fill of a bar, an area or a wedge ("none" when it has none).
    pub fill: String,
    /// The outline of a bar, an area or a wedge: colour and width (EMU).
    pub outline: Option<(String, i64)>,
    /// The fills of single points by category index (`c:dPt`, and the automatic colours of a varied pie or bar).
    pub point_fills: BTreeMap<usize, String>,
    pub values: Vec<Option<f64>>,
    pub x_values: Vec<Option<f64>>,
    /// A line series (or the line of a scatter series): its colour and width (EMU). None: not drawn.
    pub line: Option<(String, i64)>,
    /// The diameter (EMU) of the markers of a line or scatter series; None: no markers.
    pub marker: Option<i64>,
    pub labels: Option<Labels>,
    pub drawn: Drawn,
    /// The colour the file gives the series itself (`#RRGGBB`); None when the series takes the theme colour.
    pub colour: Option<String>,
    pub value_ref: Option<String>,
    pub x_ref: Option<String>,
    pub name_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ValueAxis {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub major: Option<f64>,
    pub reversed: bool,
    pub deleted: bool,
    /// The major gridlines: colour and width (EMU); None when the axis has none.
    pub gridlines: Option<(String, i64)>,
    /// The number format of the tick labels when the axis does not take the source format.
    pub format: Option<String>,
    /// The axis title's text, when the axis has one.
    pub title: Option<String>,
    /// The axis line (X10): colour and width (EMU) when the axis's `c:spPr` gives a line; None: no line.
    pub line: Option<(String, i64)>,
    /// The font of the title (None: the default, 10 pt #595959) and the turn of its `a:bodyPr rot` (60 000ths of a degree).
    pub title_style: Option<TextStyle>,
    pub title_rotation: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CategoryAxis {
    pub reversed: bool,
    pub deleted: bool,
    /// The axis line: colour and width (EMU); None: no line.
    pub line: Option<(String, i64)>,
    /// The axis title's text, when the axis has one.
    pub title: Option<String>,
    /// The font of the title and the turn of its `a:bodyPr rot`, as on [`ValueAxis`].
    pub title_style: Option<TextStyle>,
    pub title_rotation: Option<i64>,
}

/// A chart read from its part: the kind, the categories, the series, and the layout options.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    /// Plot groups bound to the other axis pair. They share the frame, title, legend and plot rectangle.
    pub secondary: Option<Box<Chart>>,
    pub kind: Kind,
    pub categories: Vec<String>,
    pub series: Vec<Series>,
    /// `c:gapWidth` and `c:overlap` in percent.
    pub gap_width: i64,
    pub overlap: i64,
    /// `c:firstSliceAng` in degrees, clockwise from twelve o'clock.
    pub first_slice_angle: i64,
    pub title: Option<(String, TextStyle)>,
    /// The legend position (`b`, `t`, `l`, `r`, `tr`) and the text style.
    pub legend: Option<(String, TextStyle)>,
    /// The value axis (the y axis of a scatter chart).
    pub value_axis: ValueAxis,
    /// The x axis of a scatter chart.
    pub x_axis: Option<ValueAxis>,
    pub category_axis: CategoryAxis,
    pub axis_text: TextStyle,
    /// `c:crossBetween` `midCat`: the points of a line chart sit on the ticks, not between them.
    pub mid_category: bool,
    /// The number format of the first series' values in the cache.
    pub source_format: String,
    /// The chart area: fill ("none" when it has none) and outline.
    pub area_fill: String,
    pub area_line: Option<(String, i64)>,
    pub font_family: String,
    /// The sheet reference of the categories, when the chart has one.
    pub category_ref: Option<String>,
}

// ------------------------------------------------------------------------------------------------ parsing

/// A series as the file gives it, before its values are placed in the chart.
struct RawSeries<'a, 'i> {
    name: String,
    values: Vec<Option<f64>>,
    x_values: Vec<Option<f64>>,
    format: Option<String>,
    value_ref: Option<String>,
    x_ref: Option<String>,
    name_ref: Option<String>,
    index: usize,
    drawn: Drawn,
    group: Node<'a, 'i>,
    ser: Node<'a, 'i>,
}

/// The spec of a chart the workbook edits (X5-F): its type, its sheet ranges, titles, legend and data labels. A combined chart
/// gives its other series their own type (X10). None when a series has no sheet range (literal values).
pub fn spec_of(chart: &Chart) -> Option<WorkbookChartSpec> {
    // WorkbookChartSpec cannot express two axis pairs. Rewriting it would silently collapse the scales.
    if chart.secondary.is_some() {
        return None;
    }
    let chart_type = match chart.kind {
        Kind::Bar { horizontal: false, stacked: false } => WorkbookChartType::ColumnClustered,
        Kind::Bar { horizontal: false, stacked: true } => WorkbookChartType::ColumnStacked,
        Kind::Bar { horizontal: true, stacked: false } => WorkbookChartType::BarClustered,
        Kind::Bar { horizontal: true, stacked: true } => WorkbookChartType::BarStacked,
        Kind::Line => WorkbookChartType::Line,
        Kind::Area { stacked: false } => WorkbookChartType::Area,
        Kind::Area { stacked: true } => WorkbookChartType::AreaStacked,
        Kind::Scatter => WorkbookChartType::Scatter,
        Kind::Pie => WorkbookChartType::Pie,
        Kind::Doughnut { .. } => WorkbookChartType::Doughnut,
        // X10: a combination chart is the type of its columns (else its lines, else its areas), and each series of another
        // type names its own.
        Kind::Combo => {
            let has = |drawn: Drawn| chart.series.iter().any(|s| s.drawn == drawn);
            if has(Drawn::Bar) {
                WorkbookChartType::ColumnClustered
            } else if has(Drawn::Line) {
                WorkbookChartType::Line
            } else {
                WorkbookChartType::Area
            }
        }
    };
    let mut series = Vec::with_capacity(chart.series.len());
    for item in &chart.series {
        let values = item.value_ref.clone()?;
        let own = match item.drawn {
            Drawn::Bar => WorkbookChartType::ColumnClustered,
            Drawn::Line => WorkbookChartType::Line,
            Drawn::Area => WorkbookChartType::Area,
            Drawn::Scatter | Drawn::Pie => chart_type,
        };
        series.push(WorkbookChartSeries {
            chart_type: (chart.kind == Kind::Combo && own != chart_type).then_some(own),
            name_ref: item.name_ref.clone(),
            name: if item.name_ref.is_some() { None } else { Some(item.name.clone()) },
            values,
            x_values: item.x_ref.clone(),
            color: item.colour.clone(),
        });
    }
    let scatter = chart.kind == Kind::Scatter;
    Some(WorkbookChartSpec {
        chart_type,
        series,
        categories: chart.category_ref.clone(),
        title: chart.title.as_ref().map(|(text, _)| text.clone()),
        x_axis_title: if scatter { chart.x_axis.as_ref().and_then(|axis| axis.title.clone()) } else { chart.category_axis.title.clone() },
        y_axis_title: chart.value_axis.title.clone(),
        legend: chart.legend.as_ref().map(|(position, _)| position.clone()),
        data_labels: chart.series.iter().any(|item| item.labels.is_some()),
    })
}

/// Parses `c:chartSpace`. `None` for a chart this module does not draw (see the module documentation).
pub fn parse(chart_xml: &[u8], theme_xml: Option<&[u8]>) -> Option<Chart> {
    let doc = document(chart_xml)?;
    let space = doc.root_element();
    if !is_ns(space, NS_C, "chartSpace") {
        return None;
    }
    parse_layer(space, theme_xml, false)
}

fn parse_layer(space: Node<'_, '_>, theme_xml: Option<&[u8]>, other: bool) -> Option<Chart> {
    let scheme = Scheme::parse(theme_xml);
    let chart_node = kid(space, NS_C, "chart")?;
    let plot = kid(chart_node, NS_C, "plotArea")?;
    let mut groups: Vec<(Node<'_, '_>, Drawn)> = Vec::new();
    let mut cat_axes = Vec::new();
    let mut val_axes: Vec<Node<'_, '_>> = Vec::new();
    for child in elements(plot) {
        match child.tag_name().name() {
            "layout" | "spPr" | "extLst" => {}
            "catAx" | "dateAx" => cat_axes.push(child),
            "valAx" => val_axes.push(child),
            "barChart" => groups.push((child, Drawn::Bar)),
            "lineChart" => groups.push((child, Drawn::Line)),
            "areaChart" => groups.push((child, Drawn::Area)),
            "scatterChart" => groups.push((child, Drawn::Scatter)),
            "pieChart" | "doughnutChart" => groups.push((child, Drawn::Pie)),
            _ => return None,
        }
    }
    let dual = val_axes.len() == 2 && !groups.iter().any(|(_, kind)| matches!(kind, Drawn::Pie | Drawn::Scatter));
    let mut cat_axis = cat_axes.first().copied();
    let mut secondary = None;
    if dual {
        // Excel can put the secondary value axis before its category axis. Bind by id, never by XML order.
        let right = val_axes.iter().position(|a| matches!(val(kid(*a, NS_C, "axPos")), Some("r" | "t"))).unwrap_or(1);
        let axis = val_axes[if other { right } else { 1 - right }];
        let id = val(kid(axis, NS_C, "axId"))?;
        groups.retain(|(g, _)| kids(*g, NS_C, "axId").iter().any(|n| val(Some(*n)) == Some(id)));
        val_axes = vec![axis];
        let cross = val(kid(axis, NS_C, "crossAx"));
        cat_axis = cat_axes.into_iter().find(|a| {
            cross.is_some() && val(kid(*a, NS_C, "axId")) == cross || val(kid(*a, NS_C, "crossAx")) == Some(id)
        });
        if !other {
            secondary = Some(Box::new(parse_layer(space, theme_xml, true)?));
        }
    }
    // Repeated groups on a single axis pair are ambiguous.
    for (i, (_, drawn)) in groups.iter().enumerate() {
        if groups[..i].iter().any(|(_, earlier)| earlier == drawn) {
            return None;
        }
    }
    let (first, first_drawn) = *groups.first()?;
    let pie_like = first_drawn == Drawn::Pie;
    let scatter = first_drawn == Drawn::Scatter;
    // Pies, doughnuts and scatter charts stand alone in their plot area; columns, lines and areas combine.
    if (pie_like || scatter) && groups.len() != 1 {
        return None;
    }
    let bar = groups.iter().find(|(_, drawn)| *drawn == Drawn::Bar).map(|(group, _)| *group);
    let kind = if groups.len() > 1 {
        // A combined chart draws clustered columns with lines or areas on the same axes.
        if let Some(b) = bar {
            if val(kid(b, NS_C, "barDir")).unwrap_or("col") != "col" || grouping_of(b, "clustered") != "clustered" {
                return None;
            }
        }
        if groups.iter().any(|(group, drawn)| *drawn != Drawn::Bar && grouping_of(*group, "standard") != "standard") {
            return None;
        }
        Kind::Combo
    } else {
        match first.tag_name().name() {
            "barChart" => {
                let horizontal = match val(kid(first, NS_C, "barDir")).unwrap_or("col") {
                    "col" => false,
                    "bar" => true,
                    _ => return None,
                };
                let stacked = match grouping_of(first, "clustered") {
                    "clustered" => false,
                    "stacked" => true,
                    _ => return None,
                };
                Kind::Bar { horizontal, stacked }
            }
            "lineChart" => match grouping_of(first, "standard") {
                "standard" => Kind::Line,
                _ => return None,
            },
            "areaChart" => {
                let stacked = match grouping_of(first, "standard") {
                    "standard" => false,
                    "stacked" => true,
                    _ => return None,
                };
                Kind::Area { stacked }
            }
            "scatterChart" => Kind::Scatter,
            "pieChart" => Kind::Pie,
            _ => Kind::Doughnut { hole: int_of(kid(first, NS_C, "holeSize"), 50).clamp(1, 99) },
        }
    };
    let stacked = matches!(kind, Kind::Bar { stacked: true, .. } | Kind::Area { stacked: true });
    // Scatter charts have two value axes: the horizontal one (`b` or `t`) is the x axis.
    let (value_node, x_node) = if scatter {
        let horizontal = |axis: &Node<'_, '_>| matches!(val(kid(*axis, NS_C, "axPos")), Some("b" | "t"));
        (val_axes.iter().copied().find(|a| !horizontal(a)), val_axes.iter().copied().find(|a| horizontal(a)))
    } else {
        if val_axes.len() > 1 {
            return None;
        }
        (val_axes.first().copied(), None)
    };
    let (value_axis, mid_category, axis_text_node) = match value_node {
        Some(axis) => {
            let mid = val(kid(axis, NS_C, "crossBetween")) == Some("midCat");
            (value_axis_of(axis, &scheme)?, mid, kid(axis, NS_C, "txPr"))
        }
        None => (ValueAxis::default(), false, None),
    };
    let x_axis = match x_node {
        Some(axis) => Some(value_axis_of(axis, &scheme)?),
        None => None,
    };
    let category_axis = match cat_axis {
        Some(axis) => category_axis_of(axis, &scheme),
        None => CategoryAxis { reversed: false, deleted: pie_like || scatter || other, line: None, title: None, title_style: None, title_rotation: None },
    };
    let axis_text = text_style(
        axis_text_node.or_else(|| cat_axis.and_then(|a| kid(a, NS_C, "txPr"))),
        &scheme,
        AXIS_SIZE,
        false,
        DEFAULT_TEXT,
    );
    let auto_title_deleted = flag(kid(chart_node, NS_C, "autoTitleDeleted"), false);
    let title = kid(chart_node, NS_C, "title").and_then(|t| {
        let text = match kid(t, NS_C, "tx").and_then(text_of) {
            Some(text) => text,
            // A title without text is the automatic title, unless the chart deletes automatic titles.
            None if auto_title_deleted => String::new(),
            None => automatic_title(t, chart_node),
        };
        (!text.is_empty()).then(|| (text, text_style(Some(t), &scheme, TITLE_SIZE, true, DEFAULT_TEXT)))
    });
    let legend = kid(chart_node, NS_C, "legend").map(|l| {
        let position = val(kid(l, NS_C, "legendPos")).unwrap_or("r").to_string();
        (position, text_style(kid(l, NS_C, "txPr"), &scheme, AXIS_SIZE, false, DEFAULT_TEXT))
    });

    let mut sers: Vec<(Node<'_, '_>, Drawn, Node<'_, '_>)> = Vec::new();
    for (group, drawn) in &groups {
        for ser in kids(*group, NS_C, "ser") {
            sers.push((ser, *drawn, *group));
        }
    }
    sers.sort_by_key(|(ser, _, _)| int_of(kid(*ser, NS_C, "order"), 0));
    let vary = flag(kid(first, NS_C, "varyColors"), pie_like);
    let vary = vary && (pie_like || sers.len() == 1);
    let doughnut = matches!(kind, Kind::Doughnut { .. });
    let mut categories: Vec<String> = Vec::new();
    let mut category_ref = None;
    for (ser, _, _) in &sers {
        if let Some(cat) = kid(*ser, NS_C, "cat") {
            categories = texts_of(cat);
            category_ref = formula_of(cat);
            break;
        }
    }
    let mut parsed: Vec<RawSeries<'_, '_>> = Vec::new();
    for (position, (ser, drawn, group)) in sers.iter().enumerate() {
        let is_scatter = *drawn == Drawn::Scatter;
        let value_node = kid(*ser, NS_C, if is_scatter { "yVal" } else { "val" });
        let (values, format) = match value_node {
            Some(node) => values_of(node),
            None => (Vec::new(), None),
        };
        let (x_values, x_ref) = match kid(*ser, NS_C, "xVal") {
            Some(node) if is_scatter => (values_of(node).0, formula_of(node)),
            _ => (Vec::new(), None),
        };
        let index = int_of(kid(*ser, NS_C, "idx"), position as i64).max(0) as usize;
        parsed.push(RawSeries {
            name: series_name(*ser),
            values,
            x_values,
            format,
            value_ref: value_node.and_then(formula_of),
            x_ref,
            name_ref: kid(*ser, NS_C, "tx").and_then(formula_of),
            index,
            drawn: *drawn,
            group: *group,
            ser: *ser,
        });
    }
    let longest = parsed.iter().map(|p| p.values.len().max(p.x_values.len())).max().unwrap_or(0);
    let count = categories.len().max(longest);
    while categories.len() < count {
        categories.push((categories.len() + 1).to_string());
    }
    let source_format = parsed.iter().find_map(|p| p.format.clone()).unwrap_or_else(|| "General".to_string());
    let mut series = Vec::with_capacity(parsed.len());
    for raw in parsed {
        let RawSeries { name, mut values, mut x_values, index, drawn, group, ser, value_ref, x_ref, name_ref, .. } = raw;
        values.resize(count, None);
        x_values.resize(count, None);
        let sppr = kid(ser, NS_C, "spPr");
        let automatic = scheme.accent(index);
        let fill = match paint_of(sppr, &scheme) {
            Paint::Colour(colour) => colour,
            Paint::Off => "none".to_string(),
            Paint::Absent => automatic.clone(),
        };
        let mut point_fills = BTreeMap::new();
        for point in kids(ser, NS_C, "dPt") {
            let at = int_of(kid(point, NS_C, "idx"), -1);
            if let (Paint::Colour(colour), true) = (paint_of(kid(point, NS_C, "spPr"), &scheme), at >= 0) {
                point_fills.insert(at as usize, colour);
            }
        }
        if vary {
            for i in 0..count {
                point_fills.entry(i).or_insert_with(|| scheme.accent(i));
            }
        }
        // The fill the file gives the markers of a line or scatter series (`c:marker/c:spPr`), when it gives one.
        let marker_given = kid(ser, NS_C, "marker").and_then(|m| kid(m, NS_C, "spPr")).and_then(|p| match paint_of(Some(p), &scheme) {
            Paint::Colour(colour) => Some(colour),
            _ => None,
        });
        let (fill, outline, line, marker) = match drawn {
            Drawn::Line | Drawn::Scatter => {
                let line = match drawn {
                    Drawn::Scatter if matches!(val(kid(group, NS_C, "scatterStyle")), Some("marker" | "none")) => None,
                    _ => outline_of(sppr, &scheme, Some((automatic.clone(), DEFAULT_SERIES_LINE)), DEFAULT_SERIES_LINE),
                };
                let marker_node = kid(ser, NS_C, "marker");
                let symbol = val(marker_node.and_then(|m| kid(m, NS_C, "symbol")));
                let marker = if flag(kid(group, NS_C, "marker"), true) && symbol != Some("none") {
                    let size = int_of(marker_node.and_then(|m| kid(m, NS_C, "size")), MARKER_SIZE).clamp(2, 72);
                    Some(size * EMU_PER_PT)
                } else {
                    None
                };
                // The markers take the fill the file gives them, else the line colour, else the automatic colour. `fill` holds it.
                let marker_colour = marker_given.clone().or_else(|| line.as_ref().map(|(c, _)| c.clone())).unwrap_or_else(|| automatic.clone());
                (marker_colour, None, line, marker)
            }
            Drawn::Bar | Drawn::Area | Drawn::Pie => (fill, outline_of(sppr, &scheme, None, DEFAULT_LINE), None, None),
        };
        let default_position = match drawn {
            Drawn::Bar if stacked => "ctr",
            Drawn::Bar => "outEnd",
            Drawn::Line | Drawn::Scatter => "r",
            Drawn::Area => "ctr",
            Drawn::Pie if doughnut => "ctr",
            Drawn::Pie => "bestFit",
        };
        let labels = labels_of(kid(ser, NS_C, "dLbls").or_else(|| kid(group, NS_C, "dLbls")), default_position, &scheme);
        let colour = match drawn {
            Drawn::Line => outline_of(sppr, &scheme, None, DEFAULT_SERIES_LINE).map(|(c, _)| c),
            Drawn::Scatter => marker_given.clone().or_else(|| outline_of(sppr, &scheme, None, DEFAULT_SERIES_LINE).map(|(c, _)| c)),
            Drawn::Bar | Drawn::Area => match paint_of(sppr, &scheme) {
                Paint::Colour(c) => Some(c),
                _ => None,
            },
            Drawn::Pie => None,
        };
        series.push(Series {
            name,
            fill,
            colour,
            outline,
            point_fills,
            values,
            x_values,
            line,
            marker,
            labels,
            drawn,
            value_ref,
            x_ref,
            name_ref,
        });
    }

    let space_sppr = kid(space, NS_C, "spPr");
    let area_fill = match paint_of(space_sppr, &scheme) {
        Paint::Colour(colour) => colour,
        _ => "none".to_string(),
    };
    let area_line = outline_of(space_sppr, &scheme, None, DEFAULT_LINE);
    let font_family = minor_latin(theme_xml).unwrap_or_else(|| DEFAULT_FAMILY.to_string());
    // The gap and overlap of the columns, or of the first group when there are no columns.
    let anchor = bar.unwrap_or(first);
    let gap_width = int_of(kid(anchor, NS_C, "gapWidth"), 150).clamp(0, 500);
    let overlap = int_of(kid(anchor, NS_C, "overlap"), if stacked { 100 } else { 0 }).clamp(-100, 100);
    Some(Chart {
        secondary,
        kind,
        categories,
        series,
        gap_width,
        overlap,
        first_slice_angle: int_of(kid(first, NS_C, "firstSliceAng"), 0).rem_euclid(360),
        title,
        legend,
        value_axis,
        x_axis,
        category_axis,
        axis_text,
        mid_category,
        source_format,
        area_fill,
        area_line,
        font_family,
        category_ref,
    })
}

/// The grouping of a plot group (`c:grouping`), or `default` when the file leaves it out.
fn grouping_of<'a, 'i: 'a>(group: Node<'a, 'i>, default: &'static str) -> &'a str {
    val(kid(group, NS_C, "grouping")).unwrap_or(default)
}

/// The sheet reference of a reference element (`c:f` under it), such as `Sheet1!$B$2:$B$5`.
fn formula_of(node: Node<'_, '_>) -> Option<String> {
    node.descendants().find(|n| is_ns(*n, NS_C, "f")).and_then(|f| f.text()).map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

fn value_axis_of(axis: Node<'_, '_>, scheme: &Scheme) -> Option<ValueAxis> {
    let scaling = kid(axis, NS_C, "scaling");
    if scaling.and_then(|s| kid(s, NS_C, "logBase")).is_some() {
        return None;
    }
    let number = |node: Option<Node<'_, '_>>| node.and_then(|n| n.attribute("val")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let format = format_of(axis);
    Some(ValueAxis {
        min: number(scaling.and_then(|s| kid(s, NS_C, "min"))),
        max: number(scaling.and_then(|s| kid(s, NS_C, "max"))),
        major: number(kid(axis, NS_C, "majorUnit")).filter(|v| *v > 0.0),
        reversed: val(scaling.and_then(|s| kid(s, NS_C, "orientation"))) == Some("maxMin"),
        deleted: flag(kid(axis, NS_C, "delete"), false),
        gridlines: kid(axis, NS_C, "majorGridlines").and_then(|grid| outline_of(kid(grid, NS_C, "spPr"), scheme, Some((DEFAULT_GRID.to_string(), DEFAULT_LINE)), DEFAULT_LINE)),
        format,
        title: kid(axis, NS_C, "title").and_then(|title| kid(title, NS_C, "tx")).and_then(text_of),
        line: outline_of(kid(axis, NS_C, "spPr"), scheme, None, DEFAULT_LINE),
        title_style: kid(axis, NS_C, "title").map(|t| axis_title_style(t, scheme)),
        title_rotation: kid(axis, NS_C, "title").and_then(title_rotation_of),
    })
}

fn category_axis_of(axis: Node<'_, '_>, scheme: &Scheme) -> CategoryAxis {
    let scaling = kid(axis, NS_C, "scaling");
    CategoryAxis {
        reversed: val(scaling.and_then(|s| kid(s, NS_C, "orientation"))) == Some("maxMin"),
        deleted: flag(kid(axis, NS_C, "delete"), false),
        line: outline_of(kid(axis, NS_C, "spPr"), scheme, Some((DEFAULT_GRID.to_string(), DEFAULT_LINE)), DEFAULT_LINE),
        title: kid(axis, NS_C, "title").and_then(|title| kid(title, NS_C, "tx")).and_then(text_of),
        title_style: kid(axis, NS_C, "title").map(|t| axis_title_style(t, scheme)),
        title_rotation: kid(axis, NS_C, "title").and_then(title_rotation_of),
    }
}

/// The font of an axis title (`c:title`): its rich text's run or paragraph default, else its `c:txPr`; 10 pt, not bold, #595959
/// when neither sets one (the Office 2013 chart style).
fn axis_title_style(title: Node<'_, '_>, scheme: &Scheme) -> TextStyle {
    let rich = kid(title, NS_C, "tx").and_then(|tx| kid(tx, NS_C, "rich"));
    text_style(rich.or_else(|| kid(title, NS_C, "txPr")), scheme, AXIS_TITLE_SIZE, false, DEFAULT_TEXT)
}

/// The `rot` of a title's `a:bodyPr` (in its rich text or its `c:txPr`), in 60 000ths of a degree.
fn title_rotation_of(title: Node<'_, '_>) -> Option<i64> {
    title
        .descendants()
        .find(|n| is_ns(*n, NS_A, "bodyPr") && n.attribute("rot").is_some())
        .and_then(|body| body.attribute("rot")?.trim().parse::<i64>().ok())
}

/// The number format of a `c:numFmt` that does not take the source format (`sourceLinked` not 1, and not General).
fn format_of(node: Node<'_, '_>) -> Option<String> {
    let num_fmt = kid(node, NS_C, "numFmt")?;
    if num_fmt.attribute("sourceLinked") == Some("1") {
        return None;
    }
    let code = num_fmt.attribute("formatCode")?;
    (!code.eq_ignore_ascii_case("general")).then(|| code.to_string())
}

fn labels_of(node: Option<Node<'_, '_>>, default_position: &str, scheme: &Scheme) -> Option<Labels> {
    let node = node?;
    if flag(kid(node, NS_C, "delete"), false) || !flag(kid(node, NS_C, "showVal"), false) {
        return None;
    }
    Some(Labels {
        position: val(kid(node, NS_C, "dLblPos")).unwrap_or(default_position).to_string(),
        format: format_of(node),
        text: text_style(kid(node, NS_C, "txPr"), scheme, AXIS_SIZE, false, DEFAULT_LABEL),
    })
}

/// The text of a `c:tx` (a rich text or the cache of a cell reference), if it has any.
fn text_of(tx: Node<'_, '_>) -> Option<String> {
    if let Some(rich) = kid(tx, NS_C, "rich") {
        return Some(
            kids(rich, NS_A, "p")
                .into_iter()
                .map(|p| p.descendants().filter(|n| is_ns(*n, NS_A, "t")).filter_map(|t| t.text()).collect::<String>())
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let (_, points) = cache_points(cache_of(tx)?);
    points.into_iter().find(|(index, _)| *index == 0).map(|(_, text)| text)
}

fn series_name(ser: Node<'_, '_>) -> String {
    let Some(tx) = kid(ser, NS_C, "tx") else { return String::new() };
    match cache_of(tx) {
        Some(cache) => cache_points(cache).1.into_iter().find(|(index, _)| *index == 0).map(|(_, text)| text).unwrap_or_default(),
        None => kid(tx, NS_C, "v").and_then(|v| v.text()).unwrap_or("").to_string(),
    }
}

/// The text PowerPoint shows for a chart title that has no text: the name of the chart's only series, else the default title,
/// "차트 제목" in Korean and "Chart Title" otherwise (the language of the title's text).
fn automatic_title(title: Node<'_, '_>, chart_node: Node<'_, '_>) -> String {
    let series: Vec<Node<'_, '_>> = chart_node.descendants().filter(|n| is_ns(*n, NS_C, "ser")).collect();
    if let [only] = series.as_slice() {
        let name = series_name(*only);
        if !name.is_empty() {
            return name;
        }
    }
    let korean = title.descendants().find_map(|n| n.attribute("lang")).is_some_and(|lang| lang.starts_with("ko"));
    if korean { "차트 제목".to_owned() } else { "Chart Title".to_owned() }
}

/// The category labels of a `c:cat`: the text of each cached point.
fn texts_of(node: Node<'_, '_>) -> Vec<String> {
    let Some(cache) = cache_of(node) else { return Vec::new() };
    let (count, points) = cache_points(cache);
    let len = points.iter().map(|(index, _)| index + 1).max().unwrap_or(0).max(count).min(MAX_POINTS);
    let mut out = vec![String::new(); len];
    for (index, text) in points {
        if index < len {
            out[index] = text;
        }
    }
    out
}

/// The values of a `c:val` and the format code of its cache.
fn values_of(node: Node<'_, '_>) -> (Vec<Option<f64>>, Option<String>) {
    let Some(cache) = cache_of(node) else { return (Vec::new(), None) };
    let (count, points) = cache_points(cache);
    let len = points.iter().map(|(index, _)| index + 1).max().unwrap_or(0).max(count).min(MAX_POINTS);
    let mut values = vec![None; len];
    for (index, text) in points {
        if index < len {
            values[index] = text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        }
    }
    let format = kid(cache, NS_C, "formatCode").and_then(|n| n.text()).map(str::to_string);
    (values, format)
}

/// The first cache (`strCache`, `numCache`, or a literal form) under a reference element.
fn cache_of<'a, 'i>(node: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    node.descendants().find(|n| ["strCache", "numCache", "strLit", "numLit"].iter().any(|local| is_ns(*n, NS_C, local)))
}

/// The point count of a cache and its points as (index, text).
fn cache_points(cache: Node<'_, '_>) -> (usize, Vec<(usize, String)>) {
    let count = int_of(kid(cache, NS_C, "ptCount"), 0).max(0) as usize;
    let points = kids(cache, NS_C, "pt")
        .into_iter()
        .filter_map(|point| {
            let index: usize = point.attribute("idx")?.trim().parse().ok()?;
            let text = kid(point, NS_C, "v").and_then(|v| v.text()).unwrap_or("").to_string();
            (index < MAX_POINTS).then_some((index, text))
        })
        .collect();
    (count.min(MAX_POINTS), points)
}

/// The text style of a `a:txPr` or a `c:rich`: the size and weight of its first run or paragraph default that sets a size,
/// and the first colour under it.
fn text_style(node: Option<Node<'_, '_>>, scheme: &Scheme, default_size: i64, default_bold: bool, default_colour: &str) -> TextStyle {
    let mut style = TextStyle { size: default_size, color: default_colour.to_string(), bold: default_bold };
    let Some(node) = node else { return style };
    let props = node.descendants().find(|n| (is_ns(*n, NS_A, "rPr") || is_ns(*n, NS_A, "defRPr")) && n.attribute("sz").is_some());
    if let Some(props) = props {
        if let Some(size) = props.attribute("sz").and_then(|v| v.trim().parse::<i64>().ok()) {
            style.size = size * EMU_PER_PT / 100;
        }
        if let Some(bold) = props.attribute("b") {
            style.bold = bold == "1" || bold == "true";
        }
    }
    let colour = node
        .descendants()
        .filter(|n| is_ns(*n, NS_A, "defRPr") || is_ns(*n, NS_A, "rPr"))
        .find_map(|props| kid(props, NS_A, "solidFill").and_then(|fill| elements(fill).into_iter().find_map(|c| colour_of(c, scheme))));
    if let Some(colour) = colour {
        style.color = colour;
    }
    style
}

// ------------------------------------------------------------------------------------------------ colours

/// The colours of the document theme by scheme name (`accent1`, `dk1`, `tx1`, ...).
#[derive(Clone, Debug, Default)]
struct Scheme {
    colours: BTreeMap<String, String>,
}

/// A fill or an outline: not given, no fill, or a colour.
enum Paint {
    Absent,
    Off,
    Colour(String),
}

impl Scheme {
    /// The theme's colour scheme over the Office defaults. `tx1`, `bg1`, `tx2` and `bg2` name `dk1`, `lt1`, `dk2` and `lt2`.
    fn parse(theme_xml: Option<&[u8]>) -> Self {
        let mut colours = BTreeMap::new();
        for (name, colour) in [("dk1", "#000000"), ("lt1", "#FFFFFF"), ("dk2", "#44546A"), ("lt2", "#E7E6E6")] {
            colours.insert(name.to_string(), colour.to_string());
        }
        for (index, colour) in OFFICE_ACCENTS.iter().enumerate() {
            colours.insert(format!("accent{}", index + 1), (*colour).to_string());
        }
        if let Some(bytes) = theme_xml {
            if let Some(parsed) = document(bytes) {
                let root = parsed.root_element();
                if let Some(scheme) = kid(root, NS_A, "themeElements").and_then(|t| kid(t, NS_A, "clrScheme")) {
                    for child in elements(scheme) {
                        if let Some(colour) = elements(child).into_iter().find_map(literal_colour) {
                            colours.insert(child.tag_name().name().to_string(), colour);
                        }
                    }
                }
            }
        }
        for (alias, base) in [("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")] {
            if let Some(colour) = colours.get(base).cloned() {
                colours.insert(alias.to_string(), colour);
            }
        }
        Scheme { colours }
    }

    /// The automatic colour of series `index`: accent 1 to accent 6, in turn.
    fn accent(&self, index: usize) -> String {
        let name = format!("accent{}", index % 6 + 1);
        self.colours.get(&name).cloned().unwrap_or_else(|| OFFICE_ACCENTS[index % 6].to_string())
    }
}

/// `#RRGGBB` of a literal colour element (`srgbClr`, `sysClr`, or the black and white `prstClr`).
fn literal_colour(node: Node<'_, '_>) -> Option<String> {
    match node.tag_name().name() {
        "srgbClr" => node.attribute("val").and_then(normalise_hex),
        "sysClr" => node.attribute("lastClr").and_then(normalise_hex),
        "prstClr" => match node.attribute("val")? {
            "black" => Some("#000000".to_string()),
            "white" => Some("#FFFFFF".to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn normalise_hex(text: &str) -> Option<String> {
    designllm_contracts::color::parse_rgb6_lenient(text).map(designllm_contracts::color::rgb_to_hex)
}

/// The colour of a colour element, with its colour transforms (`lumMod`, `lumOff`, `tint`, `shade`) applied in document
/// order by the one DrawingML rule shapes use too (`contracts::color::apply_drawingml_transforms`).
fn colour_of(node: Node<'_, '_>, scheme: &Scheme) -> Option<String> {
    use designllm_contracts::color::{apply_drawingml_transforms, parse_hex, rgb_to_hex, DRAWINGML_TRANSFORMS};
    let base = match node.tag_name().name() {
        "schemeClr" => scheme.colours.get(node.attribute("val")?)?.clone(),
        _ => literal_colour(node)?,
    };
    let transforms: Vec<(&str, f64)> = elements(node)
        .into_iter()
        .filter(|modifier| DRAWINGML_TRANSFORMS.contains(&modifier.tag_name().name()))
        .filter_map(|modifier| Some((modifier.tag_name().name(), modifier.attribute("val")?.trim().parse::<f64>().ok()?)))
        .collect();
    if transforms.is_empty() {
        return Some(base);
    }
    Some(rgb_to_hex(apply_drawingml_transforms(parse_hex(&base)?.rgb(), transforms)))
}

/// The fill of a shape property node (`c:spPr`, `a:ln`, `c:dPt`'s `c:spPr`): a solid colour, no fill, or not given.
fn paint_of(sppr: Option<Node<'_, '_>>, scheme: &Scheme) -> Paint {
    let Some(sppr) = sppr else { return Paint::Absent };
    if let Some(solid) = kid(sppr, NS_A, "solidFill") {
        return elements(solid).into_iter().find_map(|c| colour_of(c, scheme)).map_or(Paint::Absent, Paint::Colour);
    }
    if kid(sppr, NS_A, "noFill").is_some() {
        return Paint::Off;
    }
    Paint::Absent
}

/// The outline of a shape property node: the colour and width of its `a:ln`. `default` when the node gives no line.
fn outline_of(sppr: Option<Node<'_, '_>>, scheme: &Scheme, default: Option<(String, i64)>, default_width: i64) -> Option<(String, i64)> {
    let Some(ln) = sppr.and_then(|s| kid(s, NS_A, "ln")) else { return default };
    let width = ln.attribute("w").and_then(|w| w.trim().parse::<i64>().ok()).unwrap_or(default_width);
    match paint_of(Some(ln), scheme) {
        Paint::Colour(colour) => Some((colour, width)),
        Paint::Off => None,
        Paint::Absent => default,
    }
}

fn document(bytes: &[u8]) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse(std::str::from_utf8(bytes).ok()?).ok()
}

fn is_ns(node: Node<'_, '_>, ns: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(ns) && node.tag_name().name() == local
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    node.children().filter(|n| n.is_element()).collect()
}

/// The typeface of the theme's minor Latin font (`a:minorFont/a:latin`), when it names one.
fn minor_latin(theme_xml: Option<&[u8]>) -> Option<String> {
    let doc = document(theme_xml?)?;
    let minor = doc.descendants().find(|n| is_ns(*n, NS_A, "minorFont"))?;
    let latin = elements(minor).into_iter().find(|n| is_ns(*n, NS_A, "latin"))?;
    latin.attribute("typeface").filter(|face| !face.is_empty()).map(str::to_string)
}

// ------------------------------------------------------------------------------------------------ XML helpers

fn kids<'a, 'i>(node: Node<'a, 'i>, ns: &str, local: &str) -> Vec<Node<'a, 'i>> {
    elements(node).into_iter().filter(|n| is_ns(*n, ns, local)).collect()
}

fn kid<'a, 'i>(node: Node<'a, 'i>, ns: &str, local: &str) -> Option<Node<'a, 'i>> {
    elements(node).into_iter().find(|n| is_ns(*n, ns, local))
}

fn val<'a>(node: Option<Node<'a, '_>>) -> Option<&'a str> {
    node.and_then(|n| n.attribute("val"))
}

fn int_of(node: Option<Node<'_, '_>>, default: i64) -> i64 {
    val(node).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(default)
}

/// A boolean element (`val` 1 or 0, `true` or `false`); the default when the element or its value is missing.
fn flag(node: Option<Node<'_, '_>>, default: bool) -> bool {
    match val(node) {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => default,
    }
}

// ------------------------------------------------------------------------------------------------ numbers

/// The text of a number in an Excel number format. `General` and the formats this module does not read (dates, fractions,
/// conditions, scientific notation) show the number in General form.
pub fn format_number(value: f64, code: &str) -> String {
    if !value.is_finite() {
        return String::new();
    }
    match NumberFormat::parse(code) {
        Some(format) => format.render(value),
        None => general(value),
    }
}

/// The General form: at most ten decimals, without trailing zeros.
fn general(value: f64) -> String {
    let text = format!("{value:.10}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// A number format of digit placeholders (`0`, `#`), `,` for thousands, `.`, `%`, and literal text.
struct NumberFormat {
    prefix: String,
    suffix: String,
    min_int: usize,
    decimals: usize,
    min_decimals: usize,
    grouping: bool,
    percent: bool,
}

impl NumberFormat {
    fn parse(code: &str) -> Option<Self> {
        let section = code.split(';').next()?.trim();
        if section.is_empty() || section.eq_ignore_ascii_case("general") {
            return None;
        }
        let mut format = NumberFormat { prefix: String::new(), suffix: String::new(), min_int: 0, decimals: 0, min_decimals: 0, grouping: false, percent: false };
        let (mut quoted, mut started, mut ended, mut point) = (false, false, false, false);
        for c in section.chars() {
            if c == '"' {
                quoted = !quoted;
                continue;
            }
            let literal = |format: &mut NumberFormat, c: char, started: bool| {
                if started {
                    format.suffix.push(c);
                } else {
                    format.prefix.push(c);
                }
            };
            if quoted {
                if started {
                    ended = true;
                }
                literal(&mut format, c, started);
                continue;
            }
            match c {
                '0' | '#' => {
                    if ended {
                        return None;
                    }
                    started = true;
                    if point {
                        format.decimals += 1;
                        if c == '0' {
                            format.min_decimals = format.decimals;
                        }
                    } else if c == '0' {
                        format.min_int += 1;
                    }
                }
                '.' => {
                    if ended || point {
                        return None;
                    }
                    point = true;
                }
                ',' => {
                    if !started || point || ended {
                        return None;
                    }
                    format.grouping = true;
                }
                '%' => {
                    format.percent = true;
                    if started {
                        ended = true;
                    }
                    literal(&mut format, c, started);
                }
                '$' | '-' | '+' | '(' | ')' | ' ' | '€' | '£' | '¥' | '₩' => {
                    if started {
                        ended = true;
                    }
                    literal(&mut format, c, started);
                }
                c if c.is_ascii_alphabetic() || matches!(c, '\\' | '_' | '*' | '?' | '/' | '[' | ']' | '@' | '!' | 'E') => return None,
                other => {
                    if started {
                        ended = true;
                    }
                    literal(&mut format, other, started);
                }
            }
        }
        started.then_some(format)
    }

    fn render(&self, value: f64) -> String {
        let scaled = if self.percent { value * 100.0 } else { value };
        let factor = 10f64.powi(self.decimals as i32);
        let rounded = (scaled.abs() * factor).round() / factor;
        let text = format!("{:.*}", self.decimals, rounded);
        let (int_text, frac_text) = text.split_once('.').unwrap_or((text.as_str(), ""));
        let mut frac = frac_text.to_string();
        while frac.len() > self.min_decimals && frac.ends_with('0') {
            frac.pop();
        }
        let mut int = if int_text == "0" && self.min_int == 0 { String::new() } else { int_text.to_string() };
        while int.len() < self.min_int {
            int.insert(0, '0');
        }
        if self.grouping {
            int = group_thousands(&int);
        }
        let mut out = String::new();
        if scaled < 0.0 && rounded != 0.0 {
            out.push('-');
        }
        out.push_str(&self.prefix);
        out.push_str(&int);
        if !frac.is_empty() {
            out.push('.');
            out.push_str(&frac);
        }
        out.push_str(&self.suffix);
        out
    }
}

fn group_thousands(digits: &str) -> String {
    let mut out = String::new();
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A value axis: the first and last tick, and the step between ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

/// The smallest 1, 2, 5 or 10 times a power of ten that is at least `raw`.
fn nice_step(raw: f64) -> f64 {
    if !(raw > 0.0) || !raw.is_finite() {
        return 1.0;
    }
    let base = 10f64.powf(raw.log10().floor());
    for multiple in [1.0, 2.0, 5.0, 10.0] {
        if multiple * base >= raw * (1.0 - 1e-9) {
            return multiple * base;
        }
    }
    base * 10.0
}

/// The scale of a value axis over the data range `lo..=hi`. The axis starts at zero unless the data sit well above it, and
/// its top is five percent above the data, rounded up to the step; the step is about a sixth of the range.
pub fn scale_of(lo: f64, hi: f64, axis: &ValueAxis) -> Scale {
    let (low, high) = padded(lo, hi);
    scale_with(low, high, nice_step((high - low) / 6.0), axis)
}

/// The data range `lo..=hi` as the automatic axis pads it: from zero unless the data sit well above it, and five percent of the
/// range past the data.
fn padded(lo: f64, hi: f64) -> (f64, f64) {
    let starts_at_zero = lo >= 0.0 && (hi <= 0.0 || (hi - lo) / hi > 1.0 / 6.0);
    let low = if starts_at_zero {
        0.0
    } else if lo >= 0.0 {
        (lo - 0.5 * (hi - lo)).max(0.0)
    } else {
        lo - 0.05 * (hi - lo)
    };
    let mut high = if hi > 0.0 { hi + 0.05 * (hi - lo) } else { 0.0 };
    if high <= low {
        high = low + 1.0;
    }
    (low, high)
}

/// The scale of a value axis whose length leaves room for at most `max_intervals` major intervals (X10): the padded range of
/// [`scale_of`] with the smallest 1, 2 or 5 step (times a power of ten) that covers it in that many intervals, and never more
/// than [`MAX_INTERVALS`]. A minimum, maximum or major unit the file gives is kept.
pub fn scale_fit(lo: f64, hi: f64, axis: &ValueAxis, max_intervals: f64) -> Scale {
    let intervals = if max_intervals.is_finite() { max_intervals.floor().clamp(1.0, MAX_INTERVALS) } else { MAX_INTERVALS };
    let (low, high) = padded(lo, hi);
    let (fit_low, fit_high) = (axis.min.unwrap_or(low), axis.max.unwrap_or(high).max(axis.min.unwrap_or(low)));
    let mut step = axis.major.unwrap_or_else(|| nice_step((fit_high - fit_low) / intervals));
    for _ in (0..8).filter(|_| axis.major.is_none()) {
        let first = ((fit_low / step) + 1e-9).floor();
        let last = ((fit_high / step) - 1e-9).ceil();
        if last - first <= intervals + 1e-9 {
            break;
        }
        step = nice_step(step * 1.01);
    }
    let fixed = ValueAxis { major: axis.major.or(Some(step)), ..axis.clone() };
    scale_with(low, high, step, &fixed)
}

/// The scale from the padded range `low..high` and the automatic step, with the minimum, maximum and major unit of `axis`.
fn scale_with(mut low: f64, mut high: f64, auto_step: f64, axis: &ValueAxis) -> Scale {
    let auto_min = ((low / auto_step) + 1e-9).floor() * auto_step;
    let auto_max = ((high / auto_step) - 1e-9).ceil() * auto_step;
    low = axis.min.unwrap_or(auto_min);
    high = axis.max.unwrap_or(auto_max);
    let step = match axis.major {
        Some(major) => major,
        None if axis.min.is_some() || axis.max.is_some() => nice_step((high - low) / 6.0),
        None => auto_step,
    };
    if high <= low {
        high = low + step;
    }
    Scale { min: low, max: high, step }
}

/// The tick values of a scale, from the first multiple of the step at or above the minimum up to the maximum.
fn ticks(scale: Scale) -> Vec<f64> {
    if !(scale.step > 0.0) || !scale.step.is_finite() {
        return vec![scale.min];
    }
    let first = (scale.min / scale.step).round() as i64;
    let last = (scale.max / scale.step).round() as i64;
    (first..=last).take(MAX_TICKS).map(|k| k as f64 * scale.step).collect()
}

/// The range (lo, hi) of the values to draw on the value axis, from the stacks of the categories or from all values.
fn extent(chart: &Chart) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    match chart.kind {
        Kind::Bar { stacked: true, .. } | Kind::Area { stacked: true } => {
            for i in 0..chart.categories.len() {
                let (mut positive, mut negative) = (0.0f64, 0.0f64);
                for series in &chart.series {
                    if let Some(Some(value)) = series.values.get(i) {
                        if *value >= 0.0 {
                            positive += value;
                        } else {
                            negative += value;
                        }
                    }
                }
                hi = hi.max(positive);
                lo = lo.min(negative);
            }
        }
        _ => {
            for series in &chart.series {
                for value in series.values.iter().flatten() {
                    lo = lo.min(*value);
                    hi = hi.max(*value);
                }
            }
        }
    }
    if lo > hi {
        (0.0, 0.0)
    } else {
        (lo, hi)
    }
}

// ------------------------------------------------------------------------------------------------ drawing

/// The painted primitives of a chart in `bounds` (page EMU), all owned by `node_id`. The chart's text is shaped by `renderer`.
/// The axis titles are not drawn: a title along a vertical axis needs a turn that a list of primitives cannot carry. See
/// [`paint_turned`].
pub fn paint(chart: &Chart, bounds: Rect, node_id: &Id, renderer: &dyn RenderProvider) -> DltResult<Vec<Primitive>> {
    Ok(paint_parts(chart, bounds, node_id, renderer, false)?.0)
}

/// [`paint`] with the axis titles (X10). A title along a vertical axis is drawn as a horizontal line of text that its node
/// transform turns a quarter about its centre (counter-clockwise for Excel's default `rot="-5400000"`): the caller adds the
/// returned transforms to the page (`RenderPage.node_transforms`). The turned titles are owned by `<node_id>-axis-title-<n>`.
pub fn paint_turned(chart: &Chart, bounds: Rect, node_id: &Id, renderer: &dyn RenderProvider) -> DltResult<(Vec<Primitive>, Vec<NodeTransform>)> {
    paint_parts(chart, bounds, node_id, renderer, true)
}

fn paint_parts(chart: &Chart, bounds: Rect, node_id: &Id, renderer: &dyn RenderProvider, axis_titles: bool) -> DltResult<(Vec<Primitive>, Vec<NodeTransform>)> {
    let mut painter = Painter { renderer, family: chart.font_family.as_str(), node: node_id, out: Vec::new(), turns: Vec::new() };
    painter.shape(bounds, &chart.area_fill, chart.area_line.as_ref());
    let mut area = inset(bounds, PAD);
    if let Some((text, style)) = &chart.title {
        let measure = painter.measure(text, style)?;
        painter.text(text, style, area.x + area.width / 2, area.y + measure.ascent, Anchor::Centre)?;
        let used = measure.ascent + measure.descent + TITLE_GAP;
        area = Rect { y: area.y + used, height: (area.height - used).max(0), ..area };
    }
    if let Some((position, style)) = &chart.legend {
        area = legend(&mut painter, chart, position, style, area)?;
    }
    if axis_titles {
        area = draw_axis_titles(&mut painter, chart, area, false)?;
        if let Some(second) = &chart.secondary {
            area = draw_axis_titles(&mut painter, second, area, true)?;
        }
    }
    match chart.kind {
        Kind::Pie | Kind::Doughnut { .. } => pie(&mut painter, chart, area)?,
        Kind::Scatter => scatter(&mut painter, chart, area)?,
        _ => cartesian(&mut painter, chart, area)?,
    }
    Ok((painter.out, painter.turns))
}

/// An axis title to draw: its text, its font and its turn (`a:bodyPr rot`, 60 000ths of a degree).
struct AxisTitleDraw<'c> {
    text: &'c str,
    style: TextStyle,
    rotation: Option<i64>,
}

fn title_draw<'c>(text: Option<&'c String>, style: Option<&TextStyle>, rotation: Option<i64>, deleted: bool) -> Option<AxisTitleDraw<'c>> {
    let text = text.map(String::as_str).filter(|t| !t.trim().is_empty() && !deleted)?;
    let style = style.cloned().unwrap_or(TextStyle { size: AXIS_TITLE_SIZE, color: DEFAULT_TEXT.to_string(), bold: false });
    Some(AxisTitleDraw { text, style, rotation })
}

/// The axis titles of a chart with axes (X10): the title of the horizontal axis below the plot, the title of the vertical axis at
/// its left, as Excel places them. Returns the area left for the plot and its labels.
fn draw_axis_titles(painter: &mut Painter<'_>, chart: &Chart, mut area: Rect, other: bool) -> DltResult<Rect> {
    let category = &chart.category_axis;
    let value = &chart.value_axis;
    let (bottom, left) = match chart.kind {
        Kind::Pie | Kind::Doughnut { .. } => return Ok(area),
        Kind::Scatter => {
            let x = chart.x_axis.as_ref();
            (
                x.and_then(|x| title_draw(x.title.as_ref(), x.title_style.as_ref(), x.title_rotation, x.deleted)),
                title_draw(value.title.as_ref(), value.title_style.as_ref(), value.title_rotation, value.deleted),
            )
        }
        Kind::Bar { horizontal: true, .. } => (
            title_draw(value.title.as_ref(), value.title_style.as_ref(), value.title_rotation, value.deleted),
            title_draw(category.title.as_ref(), category.title_style.as_ref(), category.title_rotation, category.deleted),
        ),
        _ => (
            title_draw(category.title.as_ref(), category.title_style.as_ref(), category.title_rotation, category.deleted),
            title_draw(value.title.as_ref(), value.title_style.as_ref(), value.title_rotation, value.deleted),
        ),
    };
    if let Some(title) = bottom {
        let measure = painter.measure(title.text, &title.style)?;
        let height = measure.ascent + measure.descent;
        let baseline = if other { area.y + measure.ascent } else { area.y + area.height - measure.descent };
        painter.text(title.text, &title.style, area.x + area.width / 2, baseline, Anchor::Centre)?;
        if other { area.y += height + AXIS_GAP; }
        area.height = (area.height - height - AXIS_GAP).max(0);
    }
    if let Some(title) = left {
        let measure = painter.measure(title.text, &title.style)?;
        let height = measure.ascent + measure.descent;
        let middle = area.y + area.height / 2;
        let turn = match title.rotation {
            Some(0) => 0,
            Some(rot) if rot > 0 => 90_000,
            _ => -90_000,
        };
        let width = if turn == 0 { measure.width } else { height };
        let x = if other { area.x + area.width - width } else { area.x };
        if turn == 0 {
            painter.text(title.text, &title.style, x, middle + (measure.ascent - measure.descent) / 2, Anchor::Left)?;
        } else {
            // The line is laid out centred on the point the turned title is centred on, then turned about that centre.
            let centre_x = x + height / 2;
            painter.text(title.text, &title.style, centre_x, middle - height / 2 + measure.ascent, Anchor::Centre)?;
            let id = format!("{}-axis-title-{}", painter.node, painter.turns.len());
            if let Some(Primitive::Text { node_id, bounds, .. }) = painter.out.last_mut() {
                *node_id = id.clone();
                painter.turns.push(NodeTransform { node_id: id, bounds: *bounds, rotation_millidegrees: turn, flip_h: false, flip_v: false });
            }
        }
        if !other { area.x += width + AXIS_GAP; }
        area.width = (area.width - width - AXIS_GAP).max(0);
    }
    Ok(area)
}

fn inset(area: Rect, by: i64) -> Rect {
    Rect { x: area.x + by, y: area.y + by, width: (area.width - 2 * by).max(0), height: (area.height - 2 * by).max(0) }
}

#[derive(Clone, Copy)]
enum Anchor {
    Left,
    Centre,
    Right,
}

/// The width, ascent and descent of one line of text (EMU).
#[derive(Clone, Copy)]
struct Measure {
    width: i64,
    ascent: i64,
    descent: i64,
}

struct Painter<'a> {
    renderer: &'a dyn RenderProvider,
    family: &'a str,
    node: &'a Id,
    out: Vec<Primitive>,
    /// The turns of the vertical axis titles (X10), for the page's node transforms.
    turns: Vec<NodeTransform>,
}

fn outline_parts(outline: Option<&(String, i64)>) -> (String, i64) {
    match outline {
        Some((colour, width)) => (colour.clone(), *width),
        None => ("none".to_string(), 0),
    }
}

fn commands_bounds(commands: &[PathCommand]) -> Rect {
    let mut points: Vec<(i64, i64)> = Vec::new();
    for command in commands {
        match *command {
            PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => points.push((x, y)),
            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => points.extend([(x1, y1), (x2, y2), (x, y)]),
            PathCommand::Close => {}
        }
    }
    let min_x = points.iter().map(|p| p.0).min().unwrap_or(0);
    let min_y = points.iter().map(|p| p.1).min().unwrap_or(0);
    let max_x = points.iter().map(|p| p.0).max().unwrap_or(0);
    let max_y = points.iter().map(|p| p.1).max().unwrap_or(0);
    Rect { x: min_x, y: min_y, width: max_x - min_x, height: max_y - min_y }
}

impl Painter<'_> {
    fn style(&self, text: &TextStyle) -> Style {
        Style {
            font_family: self.family.to_string(),
            font_size: text.size,
            color: text.color.clone(),
            fill: "none".to_string(),
            stroke: "none".to_string(),
            stroke_width: 0,
            bold: text.bold,
            align: "left".to_string(),
            ..Style::default()
        }
    }

    fn measure(&self, text: &str, style: &TextStyle) -> DltResult<Measure> {
        let shaped = self.renderer.shape_text(text, &self.style(style))?;
        Ok(Measure { width: shaped.size.width, ascent: shaped.ascent, descent: shaped.descent })
    }

    /// A line of text whose origin is `x` (left, centre or right, by `anchor`) on the baseline `baseline`.
    fn text(&mut self, text: &str, style: &TextStyle, x: i64, baseline: i64, anchor: Anchor) -> DltResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        let style_for = self.style(style);
        let shaped = self.renderer.shape_text(text, &style_for)?;
        let width = shaped.size.width;
        let left = match anchor {
            Anchor::Left => x,
            Anchor::Centre => x - width / 2,
            Anchor::Right => x - width,
        };
        self.out.push(Primitive::Text {
            node_id: self.node.clone(),
            bounds: Rect { x: left, y: baseline - shaped.ascent, width, height: shaped.ascent + shaped.descent },
            origin: Point { x: left, y: baseline },
            text: text.to_string(),
            style: style_for,
            shaped,
        });
        Ok(())
    }

    fn shape(&mut self, bounds: Rect, fill: &str, outline: Option<&(String, i64)>) {
        let (stroke, stroke_width) = outline_parts(outline);
        self.out.push(Primitive::Shape {
            node_id: self.node.clone(),
            bounds,
            shape: "rect".to_string(),
            style: Style { fill: fill.to_string(), stroke, stroke_width, ..Style::default() },
        });
    }

    fn ellipse(&mut self, bounds: Rect, fill: &str, outline: Option<&(String, i64)>) {
        let (stroke, stroke_width) = outline_parts(outline);
        self.out.push(Primitive::Shape {
            node_id: self.node.clone(),
            bounds,
            shape: "ellipse".to_string(),
            style: Style { fill: fill.to_string(), stroke, stroke_width, ..Style::default() },
        });
    }

    fn line(&mut self, from: Point, to: Point, colour: &str, width: i64) {
        self.out.push(Primitive::Line {
            node_id: self.node.clone(),
            from,
            to,
            style: Style { fill: "none".to_string(), stroke: colour.to_string(), stroke_width: width.max(1), ..Style::default() },
            arrow: false,
        });
    }

    /// A closed or open path, filled with `fill` and outlined when `outline` is given.
    fn path(&mut self, commands: Vec<PathCommand>, fill: &str, outline: Option<&(String, i64)>) {
        let bounds = commands_bounds(&commands);
        let (stroke, stroke_width) = outline_parts(outline);
        self.out.push(Primitive::Path {
            node_id: self.node.clone(),
            bounds,
            path: PathSpec { view_box: bounds, fill_rule: FillRule::Nonzero, commands },
            style: Style { fill: fill.to_string(), stroke, stroke_width, ..Style::default() },
        });
    }

    /// A legend key: a square of `size` centred on `mid`, or a short line of the series width for a line series.
    fn key(&mut self, x: i64, mid: i64, size: i64, colour: &str, line: Option<i64>) {
        match line {
            Some(width) => self.line(Point { x, y: mid }, Point { x: x + 2 * size, y: mid }, colour, width),
            None => self.shape(Rect { x, y: mid - size / 2, width: size, height: size }, colour, None),
        }
    }
}

/// The legend entries: (name, colour, line width of a line series).
fn legend_entries(chart: &Chart) -> Vec<(String, String, Option<i64>)> {
    match chart.kind {
        Kind::Pie | Kind::Doughnut { .. } => match chart.series.first() {
            Some(series) => chart
                .categories
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), series.point_fills.get(&i).cloned().unwrap_or_else(|| series.fill.clone()), None))
                .collect(),
            None => Vec::new(),
        },
        _ => chart
            .series
            .iter()
            .chain(chart.secondary.iter().flat_map(|c| &c.series))
            .map(|s| match (&s.line, s.drawn) {
                (line, Drawn::Line | Drawn::Scatter) => match line {
                    Some((colour, width)) => (s.name.clone(), colour.clone(), Some(*width)),
                    None => (s.name.clone(), s.fill.clone(), None),
                },
                _ => (s.name.clone(), s.fill.clone(), None),
            })
            .collect(),
    }
}

/// Draws the legend at its position and returns the area left for the plot.
fn legend(painter: &mut Painter<'_>, chart: &Chart, position: &str, style: &TextStyle, area: Rect) -> DltResult<Rect> {
    let entries = legend_entries(chart);
    if entries.is_empty() {
        return Ok(area);
    }
    let mut measures = Vec::with_capacity(entries.len());
    for (name, _, _) in &entries {
        measures.push(painter.measure(name, style)?);
    }
    let key = (style.size * 7 / 10).max(1);
    // A line key spans two squares, so the text after it starts past the full length of the key.
    let spans: Vec<i64> = entries.iter().map(|(_, _, line)| if line.is_some() { 2 * key } else { key }).collect();
    let ascent = measures.iter().map(|m| m.ascent).max().unwrap_or(0);
    let row = measures.iter().map(|m| m.ascent + m.descent).max().unwrap_or(0).max(key);
    if matches!(position, "l" | "r" | "tr") {
        let key_span = spans.iter().copied().max().unwrap_or(key);
        let block_w = measures.iter().map(|m| m.width).max().unwrap_or(0) + key_span + KEY_GAP;
        let block_h = entries.len() as i64 * row + (entries.len() as i64 - 1) * ROW_GAP;
        let x = if position == "l" { area.x } else { area.x + area.width - block_w };
        let mut y = area.y + (area.height - block_h).max(0) / 2;
        for (name, colour, line) in &entries {
            painter.key(x, y + row / 2, key, colour, *line);
            painter.text(name, style, x + key_span + KEY_GAP, y + ascent, Anchor::Left)?;
            y += row + ROW_GAP;
        }
        let used = block_w + LEGEND_GAP;
        return Ok(if position == "l" {
            Rect { x: area.x + used, width: (area.width - used).max(0), ..area }
        } else {
            Rect { width: (area.width - used).max(0), ..area }
        });
    }
    let total: i64 = measures.iter().zip(&spans).map(|(m, span)| span + KEY_GAP + m.width).sum::<i64>() + (entries.len() as i64 - 1) * ENTRY_GAP;
    let mut x = area.x + (area.width - total).max(0) / 2;
    let top = if position == "t" { area.y } else { area.y + area.height - row };
    for (((name, colour, line), measure), span) in entries.iter().zip(&measures).zip(&spans) {
        painter.key(x, top + row / 2, key, colour, *line);
        painter.text(name, style, x + span + KEY_GAP, top + ascent, Anchor::Left)?;
        x += span + KEY_GAP + measure.width + ENTRY_GAP;
    }
    Ok(if position == "t" {
        Rect { y: area.y + row + LEGEND_GAP, height: (area.height - row - LEGEND_GAP).max(0), ..area }
    } else {
        Rect { height: (area.height - row - LEGEND_GAP).max(0), ..area }
    })
}

/// The mapping of the plot: categories along one axis, values along the other.
struct Geometry {
    plot: Rect,
    horizontal: bool,
    min: f64,
    max: f64,
    reversed_value: bool,
    reversed_category: bool,
    mid_category: bool,
    count: usize,
}

impl Geometry {
    /// The screen position of a value on the value axis: y for columns, x for bars.
    fn value_at(&self, value: f64) -> i64 {
        let span = self.max - self.min;
        let fraction = if span == 0.0 { 0.0 } else { (value - self.min) / span };
        if self.horizontal {
            let offset = (fraction * self.plot.width as f64).round() as i64;
            if self.reversed_value {
                self.plot.x + self.plot.width - offset
            } else {
                self.plot.x + offset
            }
        } else {
            let offset = (fraction * self.plot.height as f64).round() as i64;
            if self.reversed_value {
                self.plot.y + offset
            } else {
                self.plot.y + self.plot.height - offset
            }
        }
    }

    /// The plot's extent along the value axis (min, max in screen coordinates).
    fn value_range(&self) -> (i64, i64) {
        if self.horizontal {
            (self.plot.x, self.plot.x + self.plot.width)
        } else {
            (self.plot.y, self.plot.y + self.plot.height)
        }
    }

    fn slot_size(&self) -> i64 {
        let length = if self.horizontal { self.plot.height } else { self.plot.width };
        length / self.count.max(1) as i64
    }

    /// The start of the slot of category `i` along the category axis: its left for columns, its top for bars.
    fn slot_start(&self, i: usize) -> i64 {
        let slot = self.slot_size();
        if self.horizontal {
            let row = if self.reversed_category { i } else { self.count - 1 - i };
            self.plot.y + row as i64 * slot
        } else {
            let column = if self.reversed_category { self.count - 1 - i } else { i };
            self.plot.x + column as i64 * slot
        }
    }

    /// Where category `i` sits along the category axis: the centre of its slot, or its tick in a line chart with midCat.
    fn category_centre(&self, i: usize) -> i64 {
        if !self.horizontal && self.mid_category && self.count > 1 {
            let column = if self.reversed_category { self.count - 1 - i } else { i };
            return self.plot.x + column as i64 * self.plot.width / (self.count as i64 - 1);
        }
        self.slot_start(i) + self.slot_size() / 2
    }
}

/// The room one tick label of the value axis takes along the axis, and the axis's length (EMU), before the scale is known (X10):
/// a label height on a vertical axis and the widest end label on a horizontal one, each times [`TICK_ROOM`]. The length leaves
/// out the category labels (the first 50 are measured).
fn tick_room(painter: &Painter<'_>, chart: &Chart, format: &str, (lo, hi): (f64, f64), horizontal: bool, area: Rect) -> DltResult<(i64, i64)> {
    let mut height = 0;
    let mut widest_value = 0;
    for value in [lo, hi, 0.0] {
        let measure = painter.measure(&format_number(value, format), &chart.axis_text)?;
        height = height.max(measure.ascent + measure.descent);
        widest_value = widest_value.max(measure.width);
    }
    let shown = !chart.category_axis.deleted;
    if horizontal {
        let mut widest_category = 0;
        for name in chart.categories.iter().take(50).filter(|_| shown) {
            widest_category = widest_category.max(painter.measure(name, &chart.axis_text)?.width);
        }
        let per_tick = ((widest_value + AXIS_GAP) as f64 * TICK_ROOM) as i64;
        Ok((per_tick, area.width - if shown { widest_category + AXIS_GAP } else { 0 }))
    } else {
        let per_tick = (height as f64 * TICK_ROOM) as i64;
        Ok((per_tick, area.height - height / 2 - if shown { height + AXIS_GAP } else { 0 }))
    }
}

struct CartesianAxes {
    scale: Scale,
    tick_values: Vec<f64>,
    tick_labels: Vec<String>,
    tick_metrics: Vec<Measure>,
    category_metrics: Vec<Measure>,
    left: i64,
    bottom: i64,
    top: i64,
    right: i64,
}

fn measure_axes(painter: &Painter<'_>, chart: &Chart, area: Rect) -> DltResult<CartesianAxes> {
    let count = chart.categories.len();
    let horizontal = matches!(chart.kind, Kind::Bar { horizontal: true, .. });
    let (lo, hi) = extent(chart);
    let format = chart.value_axis.format.clone().unwrap_or_else(|| chart.source_format.clone());
    let (per_tick, length) = tick_room(painter, chart, &format, (lo, hi), horizontal, area)?;
    let scale = scale_fit(lo, hi, &chart.value_axis, length as f64 / per_tick.max(1) as f64);
    let tick_values = ticks(scale);
    let tick_labels: Vec<String> = tick_values.iter().map(|v| format_number(*v, &format)).collect();
    let mut tick_metrics = Vec::with_capacity(tick_labels.len());
    for label in &tick_labels {
        tick_metrics.push(painter.measure(label, &chart.axis_text)?);
    }
    let mut category_metrics = Vec::with_capacity(count);
    for name in &chart.categories {
        category_metrics.push(painter.measure(name, &chart.axis_text)?);
    }
    let line_height = tick_metrics.iter().chain(&category_metrics).map(|m| m.ascent + m.descent).max().unwrap_or(0);
    let value_shown = !chart.value_axis.deleted;
    let category_shown = !chart.category_axis.deleted;
    let widest_tick = tick_metrics.iter().map(|m| m.width).max().unwrap_or(0);
    let widest_category = category_metrics.iter().map(|m| m.width).max().unwrap_or(0);
    let (left, bottom, top, right) = if horizontal {
        (if category_shown { widest_category + AXIS_GAP } else { 0 },
         if value_shown { line_height + AXIS_GAP } else { 0 }, 0,
         if value_shown { tick_metrics.last().map_or(0, |m| m.width / 2) } else { 0 })
    } else {
        (if value_shown { widest_tick + AXIS_GAP } else { 0 },
         if category_shown { line_height + AXIS_GAP } else { 0 },
         if value_shown { line_height / 2 } else { 0 }, 0)
    };
    Ok(CartesianAxes { scale, tick_values, tick_labels, tick_metrics, category_metrics, left, bottom, top, right })
}

fn cartesian(painter: &mut Painter<'_>, chart: &Chart, area: Rect) -> DltResult<()> {
    let first = measure_axes(painter, chart, area)?;
    let second = chart.secondary.as_deref().map(|c| measure_axes(painter, c, area)).transpose()?;
    let top = first.top + second.as_ref().map_or(0, |a| a.bottom);
    let right = first.right + second.as_ref().map_or(0, |a| a.left);
    let plot = Rect {
        x: area.x + first.left, y: area.y + top,
        width: (area.width - first.left - right).max(1),
        height: (area.height - first.bottom - top).max(1),
    };
    draw_layer(painter, chart, plot, first, false)?;
    if let (Some(chart), Some(axes)) = (&chart.secondary, second) {
        draw_layer(painter, chart, plot, axes, true)?;
    }
    Ok(())
}

fn draw_layer(painter: &mut Painter<'_>, chart: &Chart, plot: Rect, axes: CartesianAxes, other: bool) -> DltResult<()> {
    let CartesianAxes { scale, tick_values, tick_labels, tick_metrics, category_metrics, .. } = axes;
    let horizontal = matches!(chart.kind, Kind::Bar { horizontal: true, .. });
    let value_shown = !chart.value_axis.deleted;
    let category_shown = !chart.category_axis.deleted;
    let edge_x = if other { plot.x + plot.width } else { plot.x };
    let edge_y = if other { plot.y } else { plot.y + plot.height };
    let side = if other { Anchor::Left } else { Anchor::Right };
    let label_x = edge_x + if other { AXIS_GAP } else { -AXIS_GAP };
    let label_y = |m: Measure| edge_y + if other { -AXIS_GAP - m.descent } else { AXIS_GAP + m.ascent };
    let geometry = Geometry {
        plot,
        horizontal,
        min: scale.min,
        max: scale.max,
        reversed_value: chart.value_axis.reversed,
        reversed_category: chart.category_axis.reversed,
        mid_category: chart.mid_category,
        count: chart.categories.len(),
    };

    if let Some((colour, width)) = &chart.value_axis.gridlines {
        for value in &tick_values {
            let at = geometry.value_at(*value);
            if horizontal {
                painter.line(Point { x: at, y: plot.y }, Point { x: at, y: plot.y + plot.height }, colour, *width);
            } else {
                painter.line(Point { x: plot.x, y: at }, Point { x: plot.x + plot.width, y: at }, colour, *width);
            }
        }
    }
    if let Some((colour, width)) = chart.category_axis.line.as_ref().filter(|_| category_shown) {
        let (low, high) = geometry.value_range();
        let zero = if other { if horizontal { edge_x } else { edge_y } } else { geometry.value_at(0.0).clamp(low, high) };
        if horizontal {
            painter.line(Point { x: zero, y: plot.y }, Point { x: zero, y: plot.y + plot.height }, colour, *width);
        } else {
            painter.line(Point { x: plot.x, y: zero }, Point { x: plot.x + plot.width, y: zero }, colour, *width);
        }
    }
    // The value axis line (X10), where the category axis starts: the left edge of columns, the bottom edge of bars.
    if let Some((colour, width)) = chart.value_axis.line.as_ref().filter(|_| value_shown) {
        if horizontal {
            painter.line(Point { x: plot.x, y: edge_y }, Point { x: plot.x + plot.width, y: edge_y }, colour, *width);
        } else {
            painter.line(Point { x: edge_x, y: plot.y }, Point { x: edge_x, y: plot.y + plot.height }, colour, *width);
        }
    }

    match chart.kind {
        Kind::Bar { stacked, .. } => bars(painter, chart, &geometry, stacked)?,
        Kind::Line => lines(painter, chart, &geometry)?,
        Kind::Area { stacked } => areas(painter, chart, &geometry, stacked)?,
        Kind::Combo => {
            areas(painter, chart, &geometry, false)?;
            bars(painter, chart, &geometry, false)?;
            lines(painter, chart, &geometry)?;
        }
        Kind::Scatter | Kind::Pie | Kind::Doughnut { .. } => {}
    }

    if value_shown {
        for (index, value) in tick_values.iter().enumerate() {
            let label = &tick_labels[index];
            let metric = tick_metrics[index];
            if horizontal {
                let x = geometry.value_at(*value);
                painter.text(label, &chart.axis_text, x, label_y(metric), Anchor::Centre)?;
            } else {
                let y = geometry.value_at(*value);
                painter.text(label, &chart.axis_text, label_x, y + (metric.ascent - metric.descent) / 2, side)?;
            }
        }
    }
    if category_shown {
        for (index, name) in chart.categories.iter().enumerate() {
            let metric = category_metrics[index];
            let centre = geometry.category_centre(index);
            if horizontal {
                painter.text(name, &chart.axis_text, label_x, centre + (metric.ascent - metric.descent) / 2, side)?;
            } else {
                painter.text(name, &chart.axis_text, centre, label_y(metric), Anchor::Centre)?;
            }
        }
    }
    Ok(())
}

/// The bars of a column or bar chart. Clustered series share each category's slot (`gapWidth` and `overlap`); stacked series
/// sit on each other from zero, positive values up (or right) and negative values down (or left).
fn bars(painter: &mut Painter<'_>, chart: &Chart, geometry: &Geometry, stacked: bool) -> DltResult<()> {
    let count = chart.categories.len();
    if count == 0 {
        return Ok(());
    }
    let slot = geometry.slot_size() as f64;
    let gap = chart.gap_width as f64 / 100.0;
    let overlap = if stacked { 1.0 } else { chart.overlap as f64 / 100.0 };
    let bar_series: Vec<&Series> = chart.series.iter().filter(|s| s.drawn == Drawn::Bar).collect();
    let series_count = bar_series.len().max(1) as f64;
    let width = if stacked { slot / (1.0 + gap) } else { slot / (series_count - (series_count - 1.0) * overlap + gap) };
    let base = gap * width / 2.0;
    let step = if stacked { 0.0 } else { width * (1.0 - overlap) };
    let (low, high) = geometry.value_range();
    let mut positive = vec![0.0f64; count];
    let mut negative = vec![0.0f64; count];
    let mut drawn: Vec<(Rect, usize, f64)> = Vec::new();
    for (k, series) in bar_series.iter().enumerate() {
        for i in 0..count {
            let Some(value) = series.values.get(i).copied().flatten() else { continue };
            let (from, to) = if stacked {
                if value >= 0.0 {
                    let start = positive[i];
                    positive[i] += value;
                    (start, positive[i])
                } else {
                    let start = negative[i];
                    negative[i] += value;
                    (negative[i], start)
                }
            } else {
                (value.min(0.0), value.max(0.0))
            };
            let (a, b) = (geometry.value_at(from), geometry.value_at(to));
            let (value_low, value_high) = (a.min(b).clamp(low, high), a.max(b).clamp(low, high));
            let offset = (base + k as f64 * step).round() as i64;
            let length = width.round() as i64;
            let start = geometry.slot_start(i);
            let rect = if geometry.horizontal {
                let top = if geometry.reversed_category { start + offset } else { start + slot.round() as i64 - offset - length };
                Rect { x: value_low, y: top, width: value_high - value_low, height: length }
            } else {
                Rect { x: start + offset, y: value_low, width: length, height: value_high - value_low }
            };
            if rect.width <= 0 || rect.height <= 0 {
                continue;
            }
            let fill = series.point_fills.get(&i).cloned().unwrap_or_else(|| series.fill.clone());
            if fill != "none" || series.outline.is_some() {
                painter.shape(rect, &fill, series.outline.as_ref());
            }
            drawn.push((rect, k, value));
        }
    }
    for (rect, k, value) in drawn {
        if let Some(labels) = &bar_series[k].labels {
            let text = format_number(value, labels.format.as_deref().unwrap_or(&chart.source_format));
            let metric = painter.measure(&text, &labels.text)?;
            let positive_value = value >= 0.0;
            if geometry.horizontal {
                let middle = rect.y + rect.height / 2 + (metric.ascent - metric.descent) / 2;
                let (x, anchor) = match (labels.position.as_str(), positive_value) {
                    ("ctr", _) => (rect.x + rect.width / 2, Anchor::Centre),
                    ("inEnd", true) | ("inBase", false) => (rect.x + rect.width - GAP, Anchor::Right),
                    ("inEnd", false) | ("inBase", true) => (rect.x + GAP, Anchor::Left),
                    (_, true) => (rect.x + rect.width + GAP, Anchor::Left),
                    (_, false) => (rect.x - GAP, Anchor::Right),
                };
                painter.text(&text, &labels.text, x, middle, anchor)?;
            } else {
                let centre = rect.x + rect.width / 2;
                let baseline = match (labels.position.as_str(), positive_value) {
                    ("ctr", _) => rect.y + rect.height / 2 + (metric.ascent - metric.descent) / 2,
                    ("inEnd", true) | ("inBase", false) => rect.y + GAP + metric.ascent,
                    ("inEnd", false) | ("inBase", true) => rect.y + rect.height - GAP - metric.descent,
                    (_, true) => rect.y - GAP - metric.descent,
                    (_, false) => rect.y + rect.height + GAP + metric.ascent,
                };
                painter.text(&text, &labels.text, centre, baseline, Anchor::Centre)?;
            }
        }
    }
    Ok(())
}

/// The line series of a line chart: one open path per run of cached points, markers, and value labels.
fn lines(painter: &mut Painter<'_>, chart: &Chart, geometry: &Geometry) -> DltResult<()> {
    let count = chart.categories.len();
    for series in chart.series.iter().filter(|s| s.drawn == Drawn::Line) {
        let points: Vec<Option<Point>> = (0..count)
            .map(|i| series.values.get(i).copied().flatten().map(|v| Point { x: geometry.category_centre(i), y: geometry.value_at(v) }))
            .collect();
        if let Some((colour, width)) = &series.line {
            if colour.as_str() != "none" {
                for run in line_runs(&points) {
                    painter.path(run, "none", Some(&(colour.clone(), *width)));
                }
            }
        }
        if let Some(diameter) = series.marker {
            let colour = series.fill.clone();
            for point in points.iter().flatten() {
                let bounds = Rect { x: point.x - diameter / 2, y: point.y - diameter / 2, width: diameter, height: diameter };
                painter.ellipse(bounds, &colour, Some(&(colour.clone(), DEFAULT_LINE)));
            }
        }
        if let Some(labels) = &series.labels {
            for (i, point) in points.iter().enumerate() {
                let (Some(point), Some(value)) = (point, series.values.get(i).copied().flatten()) else { continue };
                let text = format_number(value, labels.format.as_deref().unwrap_or(&chart.source_format));
                let metric = painter.measure(&text, &labels.text)?;
                let middle = point.y + (metric.ascent - metric.descent) / 2;
                match labels.position.as_str() {
                    "ctr" => painter.text(&text, &labels.text, point.x, middle, Anchor::Centre)?,
                    "l" => painter.text(&text, &labels.text, point.x - GAP, middle, Anchor::Right)?,
                    "t" => painter.text(&text, &labels.text, point.x, point.y - GAP - metric.descent, Anchor::Centre)?,
                    "b" => painter.text(&text, &labels.text, point.x, point.y + GAP + metric.ascent, Anchor::Centre)?,
                    _ => painter.text(&text, &labels.text, point.x + GAP, middle, Anchor::Left)?,
                }
            }
        }
    }
    Ok(())
}

/// The areas of an area chart, and of the area series of a combined chart: each series fills the space from zero up to its values,
/// or from the series below it when stacked. Series are drawn in order.
fn areas(painter: &mut Painter<'_>, chart: &Chart, geometry: &Geometry, stacked: bool) -> DltResult<()> {
    let count = chart.categories.len();
    if count == 0 {
        return Ok(());
    }
    let (low, high) = geometry.value_range();
    let baseline = geometry.value_at(0.0).clamp(low, high);
    let mut below = vec![0.0f64; count];
    for series in chart.series.iter().filter(|s| s.drawn == Drawn::Area) {
        let mut top = Vec::with_capacity(count);
        let mut bottom = Vec::with_capacity(count);
        for (i, edge) in below.iter_mut().enumerate() {
            let value = series.values.get(i).copied().flatten().unwrap_or(0.0);
            let (from, to) = if stacked { (*edge, *edge + value) } else { (0.0, value) };
            if stacked {
                *edge = to;
            }
            let x = geometry.category_centre(i);
            top.push(Point { x, y: geometry.value_at(to) });
            bottom.push(Point { x, y: if stacked { geometry.value_at(from) } else { baseline } });
        }
        let mut commands = vec![PathCommand::MoveTo { x: top[0].x, y: top[0].y }];
        commands.extend(top[1..].iter().map(|p| PathCommand::LineTo { x: p.x, y: p.y }));
        commands.extend(bottom.iter().rev().map(|p| PathCommand::LineTo { x: p.x, y: p.y }));
        commands.push(PathCommand::Close);
        if series.fill != "none" || series.outline.is_some() {
            painter.path(commands, &series.fill, series.outline.as_ref());
        }
    }
    Ok(())
}

/// A scatter chart: markers at numeric (x, y) positions, with the lines the series has. Both axes are value axes; the gridlines
/// are those of the value axis (y). Tick labels use the number formats of the axes.
fn scatter(painter: &mut Painter<'_>, chart: &Chart, area: Rect) -> DltResult<()> {
    let (mut xlo, mut xhi, mut ylo, mut yhi) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for series in chart.series.iter().filter(|s| s.drawn == Drawn::Scatter) {
        for x in series.x_values.iter().flatten() {
            xlo = xlo.min(*x);
            xhi = xhi.max(*x);
        }
        for y in series.values.iter().flatten() {
            ylo = ylo.min(*y);
            yhi = yhi.max(*y);
        }
    }
    let (xlo, xhi) = if xlo > xhi { (0.0, 0.0) } else { (xlo, xhi) };
    let (ylo, yhi) = if ylo > yhi { (0.0, 0.0) } else { (ylo, yhi) };
    let x_axis = chart.x_axis.clone().unwrap_or_default();
    let x_format = x_axis.format.clone().unwrap_or_else(|| chart.source_format.clone());
    let y_format = chart.value_axis.format.clone().unwrap_or_else(|| chart.source_format.clone());
    // X10: as many intervals as the labels leave room for, as on the value axis of a column chart.
    let mut label_height = 0;
    let mut x_widest = 0;
    for value in [xlo, xhi, 0.0] {
        let measure = painter.measure(&format_number(value, &x_format), &chart.axis_text)?;
        label_height = label_height.max(measure.ascent + measure.descent);
        x_widest = x_widest.max(measure.width);
    }
    let y_room = (label_height as f64 * TICK_ROOM).max(1.0);
    let x_room = ((x_widest + AXIS_GAP) as f64 * TICK_ROOM).max(1.0);
    let x_scale = scale_fit(xlo, xhi, &x_axis, area.width as f64 / x_room);
    let y_scale = scale_fit(ylo, yhi, &chart.value_axis, (area.height - 2 * label_height) as f64 / y_room);
    let x_ticks = ticks(x_scale);
    let y_ticks = ticks(y_scale);
    let x_labels: Vec<String> = x_ticks.iter().map(|v| format_number(*v, &x_format)).collect();
    let y_labels: Vec<String> = y_ticks.iter().map(|v| format_number(*v, &y_format)).collect();
    let mut x_metrics = Vec::with_capacity(x_labels.len());
    for label in &x_labels {
        x_metrics.push(painter.measure(label, &chart.axis_text)?);
    }
    let mut y_metrics = Vec::with_capacity(y_labels.len());
    for label in &y_labels {
        y_metrics.push(painter.measure(label, &chart.axis_text)?);
    }
    let line_height = x_metrics.iter().chain(&y_metrics).map(|m| m.ascent + m.descent).max().unwrap_or(0);
    let x_shown = !x_axis.deleted;
    let y_shown = !chart.value_axis.deleted;
    let widest = y_metrics.iter().map(|m| m.width).max().unwrap_or(0);
    let left = if y_shown { widest + AXIS_GAP } else { 0 };
    let bottom = if x_shown { line_height + AXIS_GAP } else { 0 };
    let top = if y_shown { line_height / 2 } else { 0 };
    let right = if x_shown { x_metrics.last().map_or(0, |m| m.width / 2) } else { 0 };
    let plot = Rect {
        x: area.x + left,
        y: area.y + top,
        width: (area.width - left - right).max(1),
        height: (area.height - top - bottom).max(1),
    };
    let x_at = |x: f64| -> i64 {
        let span = x_scale.max - x_scale.min;
        let fraction = if span == 0.0 { 0.0 } else { (x - x_scale.min) / span };
        let offset = (fraction * plot.width as f64).round() as i64;
        if x_axis.reversed { plot.x + plot.width - offset } else { plot.x + offset }
    };
    let y_at = |y: f64| -> i64 {
        let span = y_scale.max - y_scale.min;
        let fraction = if span == 0.0 { 0.0 } else { (y - y_scale.min) / span };
        let offset = (fraction * plot.height as f64).round() as i64;
        if chart.value_axis.reversed { plot.y + offset } else { plot.y + plot.height - offset }
    };
    if let Some((colour, width)) = &chart.value_axis.gridlines {
        for value in &y_ticks {
            let at = y_at(*value);
            painter.line(Point { x: plot.x, y: at }, Point { x: plot.x + plot.width, y: at }, colour, *width);
        }
    }
    for series in chart.series.iter().filter(|s| s.drawn == Drawn::Scatter) {
        let n = series.values.len().max(series.x_values.len());
        let points: Vec<Option<Point>> = (0..n)
            .map(|i| match (series.x_values.get(i).copied().flatten(), series.values.get(i).copied().flatten()) {
                (Some(x), Some(y)) => Some(Point { x: x_at(x), y: y_at(y) }),
                _ => None,
            })
            .collect();
        if let Some((colour, width)) = &series.line {
            if colour.as_str() != "none" {
                for run in line_runs(&points) {
                    painter.path(run, "none", Some(&(colour.clone(), *width)));
                }
            }
        }
        if let Some(diameter) = series.marker {
            let colour = series.fill.clone();
            for point in points.iter().flatten() {
                let bounds = Rect { x: point.x - diameter / 2, y: point.y - diameter / 2, width: diameter, height: diameter };
                painter.ellipse(bounds, &colour, Some(&(colour.clone(), DEFAULT_LINE)));
            }
        }
        if let Some(labels) = &series.labels {
            for (i, point) in points.iter().enumerate() {
                let (Some(point), Some(value)) = (point, series.values.get(i).copied().flatten()) else { continue };
                let text = format_number(value, labels.format.as_deref().unwrap_or(&chart.source_format));
                let metric = painter.measure(&text, &labels.text)?;
                let middle = point.y + (metric.ascent - metric.descent) / 2;
                match labels.position.as_str() {
                    "ctr" => painter.text(&text, &labels.text, point.x, middle, Anchor::Centre)?,
                    "l" => painter.text(&text, &labels.text, point.x - GAP, middle, Anchor::Right)?,
                    "t" => painter.text(&text, &labels.text, point.x, point.y - GAP - metric.descent, Anchor::Centre)?,
                    "b" => painter.text(&text, &labels.text, point.x, point.y + GAP + metric.ascent, Anchor::Centre)?,
                    _ => painter.text(&text, &labels.text, point.x + GAP, middle, Anchor::Left)?,
                }
            }
        }
    }
    if y_shown {
        for (index, value) in y_ticks.iter().enumerate() {
            let metric = y_metrics[index];
            painter.text(&y_labels[index], &chart.axis_text, plot.x - AXIS_GAP, y_at(*value) + (metric.ascent - metric.descent) / 2, Anchor::Right)?;
        }
    }
    if x_shown {
        for (index, value) in x_ticks.iter().enumerate() {
            let metric = x_metrics[index];
            painter.text(&x_labels[index], &chart.axis_text, x_at(*value), plot.y + plot.height + AXIS_GAP + metric.ascent, Anchor::Centre)?;
        }
    }
    Ok(())
}

/// The runs of consecutive cached points of a line series, each as a path (a missing point breaks the line).
fn line_runs(points: &[Option<Point>]) -> Vec<Vec<PathCommand>> {
    let mut runs: Vec<Vec<PathCommand>> = Vec::new();
    let mut current: Option<Vec<PathCommand>> = None;
    for point in points {
        match point {
            Some(point) => match current.as_mut() {
                Some(commands) => commands.push(PathCommand::LineTo { x: point.x, y: point.y }),
                None => current = Some(vec![PathCommand::MoveTo { x: point.x, y: point.y }]),
            },
            None => {
                if let Some(commands) = current.take() {
                    runs.push(commands);
                }
            }
        }
    }
    if let Some(commands) = current {
        runs.push(commands);
    }
    runs.into_iter().filter(|commands| commands.len() > 1).collect()
}

/// The wedges of a pie (or the ring of a doughnut) from the first series, from twelve o'clock clockwise, with the value labels.
fn pie(painter: &mut Painter<'_>, chart: &Chart, area: Rect) -> DltResult<()> {
    let Some(series) = chart.series.first() else { return Ok(()) };
    let values: Vec<f64> = (0..chart.categories.len()).map(|i| series.values.get(i).copied().flatten().unwrap_or(0.0).max(0.0)).collect();
    let total: f64 = values.iter().sum();
    if total <= 0.0 {
        return Ok(());
    }
    let hole = match chart.kind {
        Kind::Doughnut { hole } => hole as f64 / 100.0,
        _ => 0.0,
    };
    let outside = series.labels.as_ref().is_some_and(|l| l.position == "outEnd");
    let centre = Point { x: area.x + area.width / 2, y: area.y + area.height / 2 };
    let share = if outside { 0.8 } else { 0.92 };
    let radius = area.width.min(area.height) as f64 * share / 2.0;
    let inner = radius * hole;
    let point_at = |r: f64, degrees: f64| {
        let radians = degrees.to_radians();
        Point { x: centre.x + (r * radians.sin()).round() as i64, y: centre.y - (r * radians.cos()).round() as i64 }
    };
    let mut angle = chart.first_slice_angle as f64;
    for (i, value) in values.iter().enumerate() {
        if *value <= 0.0 {
            continue;
        }
        let sweep = value / total * 360.0;
        let steps = ((sweep / 2.0).ceil() as usize).max(1);
        let fill = series.point_fills.get(&i).cloned().unwrap_or_else(|| series.fill.clone());
        let mut commands = Vec::with_capacity(2 * steps + 4);
        if hole > 0.0 {
            for step in 0..=steps {
                let point = point_at(radius, angle + sweep * step as f64 / steps as f64);
                commands.push(if step == 0 { PathCommand::MoveTo { x: point.x, y: point.y } } else { PathCommand::LineTo { x: point.x, y: point.y } });
            }
            for step in (0..=steps).rev() {
                let point = point_at(inner, angle + sweep * step as f64 / steps as f64);
                commands.push(PathCommand::LineTo { x: point.x, y: point.y });
            }
        } else {
            commands.push(PathCommand::MoveTo { x: centre.x, y: centre.y });
            for step in 0..=steps {
                let point = point_at(radius, angle + sweep * step as f64 / steps as f64);
                commands.push(PathCommand::LineTo { x: point.x, y: point.y });
            }
        }
        commands.push(PathCommand::Close);
        painter.path(commands, &fill, series.outline.as_ref());
        if let Some(labels) = &series.labels {
            let text = format_number(*value, labels.format.as_deref().unwrap_or(&chart.source_format));
            let metric = painter.measure(&text, &labels.text)?;
            let middle_angle = angle + sweep / 2.0;
            if outside {
                let point = point_at(radius + GAP as f64, middle_angle);
                let anchor = if middle_angle.to_radians().sin() >= 0.0 { Anchor::Left } else { Anchor::Right };
                painter.text(&text, &labels.text, point.x, point.y + (metric.ascent - metric.descent) / 2, anchor)?;
            } else {
                let at = if hole > 0.0 { (radius + inner) / 2.0 } else { radius * 0.6 };
                let point = point_at(at, middle_angle);
                painter.text(&text, &labels.text, point.x, point.y + (metric.ascent - metric.descent) / 2, Anchor::Centre)?;
            }
        }
        angle += sweep;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS_DECL: &str = r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    fn str_cache(points: &[&str]) -> String {
        let pts: String = points.iter().enumerate().map(|(i, v)| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#)).collect();
        format!(r#"<c:strRef><c:f>Sheet1!A</c:f><c:strCache><c:ptCount val="{}"/>{pts}</c:strCache></c:strRef>"#, points.len())
    }

    fn num_cache(points: &[Option<&str>]) -> String {
        let pts: String = points
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.map(|v| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#)))
            .collect();
        format!(
            r#"<c:numRef><c:f>Sheet1!B</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{}"/>{pts}</c:numCache></c:numRef>"#,
            points.len()
        )
    }

    fn series(index: usize, name: &str, fill: &str, cats: &[&str], values: &[Option<&str>]) -> String {
        format!(
            r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx>{}</c:tx>{fill}<c:cat>{}</c:cat><c:val>{}</c:val></c:ser>"#,
            str_cache(&[name]),
            str_cache(cats),
            num_cache(values)
        )
    }

    fn space(body: &str) -> String {
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace {NS_DECL}><c:chart><c:plotArea><c:layout/>{body}</c:plotArea><c:legend><c:legendPos val="b"/></c:legend></c:chart></c:chartSpace>"#)
    }

    fn cat_val_axes() -> &'static str {
        r#"<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:numFmt formatCode="0.0" sourceLinked="0"/><c:crossBetween val="between"/></c:valAx>"#
    }

    const SCHEME_FILL: &str = r#"<c:spPr><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></c:spPr>"#;
    const CATS: &[&str] = &["Q1", "Q2", "Q3"];

    /// A clustered column chart whose `c:chart` starts with `head` (its title and `autoTitleDeleted`), with the given series.
    fn titled_chart(head: &str, series_xml: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace {NS_DECL}><c:chart>{head}<c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series_xml}<c:gapWidth val="219"/><c:axId val="1"/><c:axId val="2"/></c:barChart>{axes}</c:plotArea><c:legend><c:legendPos val="b"/></c:legend></c:chart></c:chartSpace>"#,
            axes = cat_val_axes()
        )
    }

    fn textless_title(lang: &str) -> String {
        format!(
            r#"<c:title><c:overlay val="0"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1862"/></a:pPr><a:endParaRPr lang="{lang}"/></a:p></c:txPr></c:title><c:autoTitleDeleted val="0"/>"#
        )
    }

    #[test]
    fn a_title_without_text_is_the_default_title_in_its_language() {
        let two = format!("{}{}", series(0, "North", "", CATS, &[Some("4.3"), Some("2.5"), Some("3.5")]), series(1, "South", "", CATS, &[Some("2.4"), None, Some("1.8")]));
        let korean = parse(titled_chart(&textless_title("ko-KR"), &two).as_bytes(), None).expect("the chart is drawn");
        assert_eq!(korean.title.as_ref().map(|(text, _)| text.as_str()), Some("차트 제목"));
        let english = parse(titled_chart(&textless_title("en-US"), &two).as_bytes(), None).expect("the chart is drawn");
        assert_eq!(english.title.as_ref().map(|(text, _)| text.as_str()), Some("Chart Title"));
    }

    #[test]
    fn a_title_without_text_is_the_name_of_a_single_series() {
        let one = series(0, "North", "", CATS, &[Some("4.3"), Some("2.5"), Some("3.5")]);
        let chart = parse(titled_chart(&textless_title("ko-KR"), &one).as_bytes(), None).expect("the chart is drawn");
        assert_eq!(chart.title.as_ref().map(|(text, _)| text.as_str()), Some("North"));
    }

    #[test]
    fn a_title_is_not_drawn_when_the_chart_deletes_automatic_titles() {
        let one = series(0, "North", "", CATS, &[Some("4.3"), Some("2.5"), Some("3.5")]);
        let head = textless_title("ko-KR").replace(r#"<c:autoTitleDeleted val="0"/>"#, r#"<c:autoTitleDeleted val="1"/>"#);
        let chart = parse(titled_chart(&head, &one).as_bytes(), None).expect("the chart is drawn");
        assert!(chart.title.is_none(), "a deleted automatic title is not drawn");
    }

    #[test]
    fn a_clustered_column_chart_is_read_from_its_caches() {
        let fill = SCHEME_FILL;
        let bar = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{}{}<c:dLbls><c:showVal val="0"/></c:dLbls><c:gapWidth val="219"/><c:overlap val="-27"/><c:axId val="1"/><c:axId val="2"/></c:barChart>{}"#,
            series(0, "North", "", CATS, &[Some("4.3"), Some("2.5"), Some("3.5")]),
            series(1, "South", fill, CATS, &[Some("2.4"), None, Some("1.8")]),
            cat_val_axes()
        );
        let chart = parse(space(&bar).as_bytes(), None).expect("a clustered column chart is drawn");
        assert_eq!(chart.kind, Kind::Bar { horizontal: false, stacked: false });
        assert_eq!(chart.categories, ["Q1", "Q2", "Q3"]);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].name, "North");
        assert_eq!(chart.series[0].values, vec![Some(4.3), Some(2.5), Some(3.5)]);
        assert_eq!(chart.series[1].values, vec![Some(2.4), None, Some(1.8)], "a missing cache point is a gap");
        assert_eq!((chart.gap_width, chart.overlap), (219, -27));
        assert_eq!(chart.series[0].fill, "#4472C4", "no series fill: the automatic accent 1");
        assert_eq!(chart.series[1].fill, "#ED7D31", "a schemeClr accent2 without a theme: the Office accent 2");
        assert!(chart.series[0].labels.is_none(), "showVal 0 shows no value labels");
        assert_eq!(chart.value_axis.gridlines.as_ref().map(|g| g.0.as_str()), Some("#D9D9D9"));
        assert_eq!(chart.value_axis.format.as_deref(), Some("0.0"));
        assert_eq!(chart.source_format, "General");
    }

    #[test]
    fn a_stacked_bar_chart_stacks_its_series_and_takes_the_theme_accent() {
        let theme = br#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="1F2A44"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2><a:accent1><a:srgbClr val="0F6CBD"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#;
        let bar = format!(
            r#"<c:barChart><c:barDir val="bar"/><c:grouping val="stacked"/><c:varyColors val="0"/>{}{}<c:axId val="1"/><c:axId val="2"/></c:barChart>{}"#,
            series(0, "A", "", CATS, &[Some("1"), Some("2"), Some("3")]),
            series(1, "B", "", CATS, &[Some("4"), Some("5"), Some("6")]),
            cat_val_axes()
        );
        let chart = parse(space(&bar).as_bytes(), Some(theme)).expect("a stacked bar chart is drawn");
        assert_eq!(chart.kind, Kind::Bar { horizontal: true, stacked: true });
        assert_eq!(chart.overlap, 100, "stacked series overlap by default");
        assert_eq!(chart.series[0].fill, "#0F6CBD", "the automatic colour is the theme's accent 1");
        assert_eq!(chart.series[1].fill, "#ED7D31", "accent 2 falls back to the Office default");
        let extent = extent(&chart);
        assert_eq!(extent, (0.0, 9.0), "a stack's top is the sum of its positive values");
    }

    #[test]
    fn a_line_chart_keeps_its_line_colour_width_markers_and_gaps() {
        let line_fill = r#"<c:spPr><a:ln w="19050"><a:solidFill><a:srgbClr val="c00000"/></a:solidFill></a:ln></c:spPr>"#;
        let line = format!(
            r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>{}{}<c:marker val="1"/><c:axId val="1"/><c:axId val="2"/></c:lineChart>{}"#,
            series(0, "Trend", line_fill, CATS, &[Some("1"), None, Some("3")]),
            series(1, "Plain", "", CATS, &[Some("2"), Some("2"), Some("2")]),
            cat_val_axes()
        );
        let chart = parse(space(&line).as_bytes(), None).expect("a line chart is drawn");
        assert_eq!(chart.kind, Kind::Line);
        assert_eq!(chart.series[0].line, Some(("#C00000".to_string(), 19_050)), "the line's own colour and width");
        assert_eq!(chart.series[1].line, Some(("#ED7D31".to_string(), DEFAULT_SERIES_LINE)), "no a:ln: the automatic colour, 2.25 pt");
        assert_eq!(chart.series[0].marker, Some(MARKER_SIZE * EMU_PER_PT), "markers default to 5 pt");
        assert_eq!(chart.series[0].values, vec![Some(1.0), None, Some(3.0)]);
        assert_eq!(line_runs(&[Some(Point { x: 0, y: 0 }), None, Some(Point { x: 5, y: 5 })]).len(), 0, "a single point is no run");
    }

    #[test]
    fn a_pie_chart_takes_the_first_series_with_its_categories_and_point_colours() {
        let dpt = r#"<c:dPt><c:idx val="1"/><c:spPr><a:solidFill><a:srgbClr val="00AA00"/></a:solidFill></c:spPr></c:dPt>"#;
        let pie_series = format!(
            r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:tx>{}</c:tx>{dpt}<c:cat>{}</c:cat><c:val>{}</c:val></c:ser>"#,
            str_cache(&["Share"]),
            str_cache(&["Apples", "Pears", "Plums"]),
            num_cache(&[Some("50"), Some("30"), Some("20")])
        );
        let other = series(1, "Ignored", "", &["Apples", "Pears", "Plums"], &[Some("1"), Some("1"), Some("1")]);
        let pie = format!(
            r#"<c:pieChart><c:varyColors val="1"/>{pie_series}{other}<c:dLbls><c:showVal val="1"/><c:dLblPos val="outEnd"/></c:dLbls><c:firstSliceAng val="90"/></c:pieChart>"#
        );
        let chart = parse(space(&pie).as_bytes(), None).expect("a pie chart is drawn");
        assert_eq!(chart.kind, Kind::Pie);
        // Every series is read (Excel keeps them); the pie draws the first only (`pie`, `chart.series.first()`).
        assert_eq!(chart.series.len(), 2, "every series of a pie is read");
        assert_eq!(chart.series[1].name, "Ignored");
        assert_eq!(chart.categories, ["Apples", "Pears", "Plums"]);
        assert_eq!(chart.series[0].values, vec![Some(50.0), Some(30.0), Some(20.0)]);
        assert_eq!(chart.first_slice_angle, 90);
        assert_eq!(chart.series[0].point_fills.get(&0).map(String::as_str), Some("#4472C4"), "varied: accent 1 for the first slice");
        assert_eq!(chart.series[0].point_fills.get(&1).map(String::as_str), Some("#00AA00"), "a point's own colour wins");
        assert_eq!(chart.series[0].point_fills.get(&2).map(String::as_str), Some("#A5A5A5"), "varied: accent 3 for the third slice");
        let labels = chart.series[0].labels.as_ref().expect("showVal 1 labels the slices");
        assert_eq!(labels.position, "outEnd");
        assert_eq!(chart.legend.as_ref().map(|l| l.0.as_str()), Some("b"));
    }

    #[test]
    fn a_doughnut_chart_reads_its_hole() {
        let doughnut = format!(
            r#"<c:doughnutChart><c:varyColors val="1"/>{}<c:holeSize val="60"/></c:doughnutChart>"#,
            series(0, "Share", "", &["A", "B"], &[Some("1"), Some("3")])
        );
        let chart = parse(space(&doughnut).as_bytes(), None).expect("a doughnut is drawn");
        assert_eq!(chart.kind, Kind::Doughnut { hole: 60 });
    }

    #[test]
    fn an_unsupported_kind_is_not_drawn() {
        let percent = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="percentStacked"/><c:varyColors val="0"/><c:axId val="1"/><c:axId val="2"/></c:barChart>{}"#,
            cat_val_axes()
        );
        assert!(parse(space(&percent).as_bytes(), None).is_none(), "a percent-stacked bar keeps its placeholder");
        let stacked_combo = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="stacked"/><c:varyColors val="0"/><c:axId val="1"/><c:axId val="2"/></c:barChart><c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/><c:axId val="1"/><c:axId val="2"/></c:lineChart>{}"#,
            cat_val_axes()
        );
        assert!(parse(space(&stacked_combo).as_bytes(), None).is_none(), "a stacked column with a line keeps its placeholder");
    }

    #[test]
    fn the_scale_starts_at_zero_and_rounds_the_top_to_a_step() {
        let axis = ValueAxis::default();
        let scale = scale_of(1.8, 5.0, &axis);
        assert_eq!(scale, Scale { min: 0.0, max: 6.0, step: 1.0 }, "the data 1.8 to 5 gives 0 to 6 in steps of 1");
        assert_eq!(ticks(scale), vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let zero = scale_of(0.0, 0.0, &axis);
        assert!(zero.min.abs() < 1e-9 && (zero.max - 1.0).abs() < 1e-9 && (zero.step - 0.2).abs() < 1e-9, "an all-zero axis is 0 to 1: {zero:?}");
        let fixed = ValueAxis { min: Some(0.0), max: Some(10.0), major: Some(2.5), ..ValueAxis::default() };
        assert_eq!(ticks(scale_of(1.0, 9.0, &fixed)), vec![0.0, 2.5, 5.0, 7.5, 10.0]);
    }

    fn close(scale: Scale, min: f64, max: f64, step: f64) -> bool {
        (scale.min - min).abs() < 1e-9 && (scale.max - max).abs() < 1e-9 && (scale.step - step).abs() < 1e-9
    }

    #[test]
    fn a_fitted_scale_takes_the_finest_step_the_axis_has_room_for() {
        let axis = ValueAxis::default();
        // X10: the S5 comparison, data up to 4.5 on a tall axis: Excel drew 0 to 5 by 0.5.
        let tall = scale_fit(0.0, 4.5, &axis, 12.0);
        assert!(close(tall, 0.0, 5.0, 0.5), "{tall:?}");
        assert_eq!(ticks(tall).len(), 11);
        let short = scale_fit(0.0, 4.5, &axis, 5.0);
        assert!(close(short, 0.0, 5.0, 1.0), "a short axis has room for five intervals: {short:?}");
        let hundred = scale_fit(10.0, 100.0, &axis, 10.0);
        assert!(close(hundred, 0.0, 120.0, 20.0), "{hundred:?}");
        let zero = scale_fit(0.0, 0.0, &axis, 10.0);
        assert!(close(zero, 0.0, 1.0, 0.1), "{zero:?}");
        assert!(close(scale_fit(0.0, 4.5, &axis, f64::NAN), 0.0, 5.0, 0.5), "no measured length: at most ten intervals");
        assert!(close(scale_fit(0.0, 4.5, &axis, 0.2), 0.0, 5.0, 5.0), "at least one interval");
    }

    #[test]
    fn a_fitted_scale_keeps_the_bounds_and_the_unit_the_file_gives() {
        let bounded = ValueAxis { min: Some(0.0), max: Some(10.0), ..ValueAxis::default() };
        assert!(close(scale_fit(1.0, 9.0, &bounded, 10.0), 0.0, 10.0, 1.0));
        let unit = ValueAxis { major: Some(2.0), ..ValueAxis::default() };
        assert!(close(scale_fit(0.0, 4.5, &unit, 10.0), 0.0, 6.0, 2.0), "the major unit is kept and the top rounds up to it");
        let negative = scale_fit(-3.0, 4.0, &ValueAxis::default(), 10.0);
        assert!(negative.min <= -3.0 && negative.max >= 4.0 && (negative.max - negative.min) / negative.step <= 10.0 + 1e-9, "{negative:?}");
    }

    #[test]
    fn number_formats_show_general_and_the_common_patterns() {
        assert_eq!(format_number(4.5, "General"), "4.5");
        assert_eq!(format_number(5.0, "General"), "5");
        assert_eq!(format_number(4.400_000_000_000_000_4, "General"), "4.4", "a float's noise is not shown");
        assert_eq!(format_number(0.1 + 0.2, "General"), "0.3");
        assert_eq!(format_number(1234.5, "#,##0"), "1,235");
        assert_eq!(format_number(2.25, "0.0"), "2.3", "half values round away from zero");
        assert_eq!(format_number(0.256, "0.0%"), "25.6%");
        assert_eq!(format_number(-1234.0, "#,##0\"원\""), "-1,234원");
        assert_eq!(format_number(3.0, "0.00"), "3.00");
        assert_eq!(format_number(12.0, "yyyy-mm-dd"), "12", "an unsupported format shows General");
    }

    #[test]
    fn the_colour_modifiers_follow_the_hsl_luminance() {
        let scheme = Scheme::parse(None);
        let grey = |xml: &str| {
            let tree = document(xml.as_bytes()).unwrap();
            colour_of(tree.root_element(), &scheme)
        };
        let text = r#"<a:schemeClr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" val="tx1"><a:lumMod val="65000"/><a:lumOff val="35000"/></a:schemeClr>"#;
        assert_eq!(grey(text).as_deref(), Some("#595959"), "tx1 at 65% plus 35% is the Office text grey");
        let gridline = r#"<a:schemeClr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" val="tx1"><a:lumMod val="15000"/><a:lumOff val="85000"/></a:schemeClr>"#;
        assert_eq!(grey(gridline).as_deref(), Some("#D9D9D9"));
        // A shade darkens a chart colour as it darkens a shape (it used to be ignored here, so the two differed).
        let shaded = r#"<a:srgbClr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" val="4472C4"><a:shade val="50000"/></a:srgbClr>"#;
        let expected = designllm_contracts::color::apply_drawingml_transforms([0x44, 0x72, 0xC4], [("shade", 50_000.0)]);
        assert_eq!(grey(shaded), Some(designllm_contracts::color::rgb_to_hex(expected)));
        assert_ne!(grey(shaded).as_deref(), Some("#4472C4"));
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;

    const NS_DECL: &str = r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

    fn cache(points: &[Option<&str>]) -> String {
        let pts: String = points.iter().enumerate().filter_map(|(i, v)| v.map(|v| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#))).collect();
        format!(r#"<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{}"/>{pts}</c:numCache>"#, points.len())
    }

    fn ser(index: usize, values: &[Option<&str>], sheet_ref: &str) -> String {
        format!(
            r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx><c:strRef><c:f>Sheet1!$A${}</c:f></c:strRef></c:tx><c:val><c:numRef><c:f>{sheet_ref}</c:f>{}</c:numRef></c:val></c:ser>"#,
            index + 2,
            cache(values)
        )
    }

    fn axes_cat_val() -> &'static str {
        r#"<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossBetween val="between"/></c:valAx>"#
    }

    fn chart(plot: &str) -> Vec<u8> {
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace {NS_DECL}><c:chart><c:plotArea><c:layout/>{plot}</c:plotArea></c:chart></c:chartSpace>"#).into_bytes()
    }

    #[test]
    fn an_area_chart_keeps_its_grouping_and_the_references_of_its_series() {
        let body = format!(
            r#"<c:areaChart><c:grouping val="stacked"/><c:varyColors val="0"/>{}{}<c:axId val="1"/><c:axId val="2"/></c:areaChart>{}"#,
            ser(0, &[Some("1"), Some("2")], "Sheet1!$B$2:$B$3"),
            ser(1, &[Some("3"), None], "Sheet1!$C$2:$C$3"),
            axes_cat_val()
        );
        let parsed = parse(&chart(&body), None).expect("an area chart is drawn");
        assert_eq!(parsed.kind, Kind::Area { stacked: true });
        assert_eq!(parsed.series.len(), 2);
        assert!(parsed.series.iter().all(|s| s.drawn == Drawn::Area));
        assert_eq!(parsed.series[0].value_ref.as_deref(), Some("Sheet1!$B$2:$B$3"));
        assert_eq!(parsed.series[1].values, vec![Some(3.0), None]);
    }

    #[test]
    fn a_scatter_chart_has_x_values_and_two_value_axes() {
        let xs = format!(r#"<c:xVal><c:numRef><c:f>Sheet1!$A$2:$A$4</c:f>{}</c:numRef></c:xVal>"#, cache(&[Some("1"), Some("2"), Some("4")]));
        let ys = format!(r#"<c:yVal><c:numRef><c:f>Sheet1!$B$2:$B$4</c:f>{}</c:numRef></c:yVal>"#, cache(&[Some("2"), Some("3"), Some("5")]));
        let body = format!(
            r#"<c:scatterChart><c:scatterStyle val="lineMarker"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/>{xs}{ys}</c:ser><c:axId val="1"/><c:axId val="2"/></c:scatterChart><c:valAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/></c:valAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/></c:valAx>"#
        );
        let parsed = parse(&chart(&body), None).expect("a scatter chart is drawn");
        assert_eq!(parsed.kind, Kind::Scatter);
        assert_eq!(parsed.series[0].x_values, vec![Some(1.0), Some(2.0), Some(4.0)]);
        assert_eq!(parsed.series[0].values, vec![Some(2.0), Some(3.0), Some(5.0)]);
        assert_eq!(parsed.series[0].x_ref.as_deref(), Some("Sheet1!$A$2:$A$4"));
        assert!(parsed.x_axis.is_some(), "the horizontal value axis is the x axis");
        assert!(parsed.series[0].line.is_some(), "lineMarker draws the lines");
    }

    #[test]
    fn a_column_and_line_chart_is_a_combo_with_both_plots() {
        let bars = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{}<c:gapWidth val="150"/><c:axId val="1"/><c:axId val="2"/></c:barChart>"#,
            ser(0, &[Some("1"), Some("2")], "Sheet1!$B$2:$B$3")
        );
        let lines = format!(
            r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>{}<c:marker val="1"/><c:axId val="1"/><c:axId val="2"/></c:lineChart>"#,
            ser(1, &[Some("5"), Some("6")], "Sheet1!$C$2:$C$3")
        );
        let parsed = parse(&chart(&format!("{bars}{lines}{}", axes_cat_val())), None).expect("a combined chart is drawn");
        assert_eq!(parsed.kind, Kind::Combo);
        assert_eq!(parsed.series[0].drawn, Drawn::Bar);
        assert_eq!(parsed.series[1].drawn, Drawn::Line);
        assert!(parsed.series[1].line.is_some());
    }

    #[test]
    fn repeated_groups_on_the_same_axis_pair_are_rejected() {
        let bars = format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{}<c:axId val="1"/><c:axId val="2"/></c:barChart>"#,
            ser(0, &[Some("1")], "Sheet1!$B$2")
        );
        assert!(parse(&chart(&format!("{bars}{bars}{}", axes_cat_val())), None).is_none());
    }
}
