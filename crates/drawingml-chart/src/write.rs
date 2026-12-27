//! Writes the chart part of a chart spec (X5-F): the DrawingML chart XML that Excel reads. The elements follow the order of the
//! schema (CT_ChartSpace, CT_Chart, CT_PlotArea, the chart groups, CT_CatAx, CT_ValAx, CT_Legend); Excel repairs a file whose
//! children are out of order. The references point at the sheet; the cached values let a reader without the sheet still
//! draw the chart.

use designllm_contracts::{WorkbookChartSeries, WorkbookChartSpec, WorkbookChartType};

/// Values written beside the references: the category labels, and per series its name and its values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartCache {
    pub categories: Vec<String>,
    pub series: Vec<SeriesCache>,
}

/// The cached name, values and x values of one series.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeriesCache {
    pub name: String,
    pub values: Vec<Option<f64>>,
    pub x_values: Vec<Option<f64>>,
}

const AXIS_CATEGORY: u32 = 50_010;
const AXIS_VALUE: u32 = 50_020;
const AXIS_X: u32 = 50_030;
const GRID_LINE: &str = r#"<c:spPr><a:ln w="9525"><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="15000"/><a:lumOff val="85000"/></a:schemeClr></a:solidFill></a:ln></c:spPr>"#;
/// X10: the axis lines and fonts are written out, so Excel and the renderer draw the same values instead of each its own default.
/// The values are the Office 2013 chart style: a #D9D9D9 category axis line, no value axis line, 9 pt #595959 axis labels and
/// legend, 9 pt #404040 data labels.
const CATEGORY_AXIS_LINE: &str = r#"<c:spPr><a:noFill/><a:ln w="9525" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="15000"/><a:lumOff val="85000"/></a:schemeClr></a:solidFill><a:round/></a:ln></c:spPr>"#;
const VALUE_AXIS_LINE: &str = r#"<c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr>"#;
/// `tx1` at 65 % luminance plus 35 % (#595959 on the Office theme) and at 75 % plus 25 % (#404040).
const TEXT_COLOUR: &str = r#"<a:solidFill><a:schemeClr val="tx1"><a:lumMod val="65000"/><a:lumOff val="35000"/></a:schemeClr></a:solidFill>"#;
const LABEL_COLOUR: &str = r#"<a:solidFill><a:schemeClr val="tx1"><a:lumMod val="75000"/><a:lumOff val="25000"/></a:schemeClr></a:solidFill>"#;

/// A `c:txPr` of one size (hundredths of a point) and colour fill.
fn text_props(size: u32, fill: &str) -> String {
    format!(r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="{size}" b="0">{fill}</a:defRPr></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr>"#)
}

/// The chart part for `spec`, with `cache` written beside its references.
pub fn write(spec: &WorkbookChartSpec, cache: &ChartCache) -> String {
    write_with_title(spec, cache, false)
}

/// Excel supplies the title of a newly inserted chart from its language or its single series.
pub fn write_with_title(spec: &WorkbookChartSpec, cache: &ChartCache, automatic: bool) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#);
    out.push_str(r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#);
    out.push_str(r#"<c:date1904 val="0"/><c:lang val="en-US"/><c:roundedCorners val="0"/><c:chart>"#);
    match spec.title.as_deref().filter(|t| !t.is_empty()) {
        Some(title) => {
            out.push_str("<c:title>");
            rich_text(&mut out, title, 1400, true);
            out.push_str(r#"<c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>"#);
        }
        None if automatic => {
            out.push_str(r#"<c:title><c:overlay val="0"/><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln><a:effectLst/></c:spPr>"#);
            out.push_str(r#"<c:txPr><a:bodyPr rot="0" spcFirstLastPara="1" vertOverflow="ellipsis" vert="horz" wrap="square" anchor="ctr" anchorCtr="1"/><a:lstStyle/><a:p><a:pPr>"#);
            out.push_str(r#"<a:defRPr sz="1400" b="0" i="0" u="none" strike="noStrike" kern="1200" spc="0" baseline="0"><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="65000"/><a:lumOff val="35000"/></a:schemeClr></a:solidFill>"#);
            out.push_str(r#"<a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:pPr><a:endParaRPr lang="ko-KR"/></a:p></c:txPr></c:title><c:autoTitleDeleted val="0"/>"#);
        }
        None => out.push_str(r#"<c:autoTitleDeleted val="1"/>"#),
    }
    out.push_str("<c:plotArea><c:layout/>");
    plot(&mut out, spec, cache);
    out.push_str("</c:plotArea>");
    if let Some(position) = spec.legend.as_deref() {
        out.push_str(&format!(r#"<c:legend><c:legendPos val="{}"/><c:overlay val="0"/>{}</c:legend>"#, escape(position), text_props(900, TEXT_COLOUR)));
    }
    out.push_str(r#"<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart>"#);
    out.push_str(r#"<c:spPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill><a:ln w="9525"><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="15000"/><a:lumOff val="85000"/></a:schemeClr></a:solidFill></a:ln></c:spPr>"#);
    out.push_str("</c:chartSpace>");
    out
}

/// The types a combination chart mixes on its one pair of axes (X10), in the order its plot groups are written and drawn.
const COMBINABLE: [WorkbookChartType; 3] = [WorkbookChartType::Area, WorkbookChartType::ColumnClustered, WorkbookChartType::Line];

type PlotGroup = (WorkbookChartType, Vec<usize>);

/// The plot groups of a combination chart (X10): each type with the positions of its series, areas first, then columns, then
/// lines. None when every series takes the chart's type. `Err` when a series type cannot combine: only clustered columns, lines
/// and areas share one pair of axes (a secondary axis is not written).
pub fn combo_groups(spec: &WorkbookChartSpec) -> Result<Option<Vec<PlotGroup>>, &'static str> {
    let own = |series: &WorkbookChartSeries| series.chart_type.unwrap_or(spec.chart_type);
    if spec.series.iter().all(|series| own(series) == spec.chart_type) {
        return Ok(None);
    }
    if spec.series.iter().any(|series| !COMBINABLE.contains(&own(series))) {
        return Err("a combination chart mixes only clustered columns, lines and areas");
    }
    Ok(Some(
        COMBINABLE
            .iter()
            .filter_map(|kind| {
                let positions: Vec<usize> = spec.series.iter().enumerate().filter(|(_, series)| own(series) == *kind).map(|(i, _)| i).collect();
                (!positions.is_empty()).then_some((*kind, positions))
            })
            .collect(),
    ))
}

/// The plot groups of a combination chart on one category and one value axis (X10). Each series keeps its position as its index,
/// so it keeps its automatic colour.
fn combo(out: &mut String, spec: &WorkbookChartSpec, cache: &ChartCache, groups: &[PlotGroup]) {
    let cached_of = |index: usize| cache.series.get(index).cloned().unwrap_or_default();
    for (kind, positions) in groups {
        match kind {
            WorkbookChartType::Area => {
                out.push_str(r#"<c:areaChart><c:grouping val="standard"/><c:varyColors val="0"/>"#);
                for &i in positions {
                    area_series(out, i, &spec.series[i], &cached_of(i), spec, cache);
                }
                out.push_str(&format!(r#"<c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:areaChart>"#));
            }
            WorkbookChartType::Line => {
                out.push_str(r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>"#);
                for &i in positions {
                    line_series(out, i, &spec.series[i], &cached_of(i), spec, cache);
                }
                out.push_str(&format!(r#"<c:marker val="1"/><c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:lineChart>"#));
            }
            _ => {
                out.push_str(r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>"#);
                for &i in positions {
                    bar_series(out, i, &spec.series[i], &cached_of(i), spec, cache);
                }
                out.push_str(&format!(r#"<c:gapWidth val="219"/><c:overlap val="-27"/><c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:barChart>"#));
            }
        }
    }
    category_axes(out, spec, false, "between");
}

fn plot(out: &mut String, spec: &WorkbookChartSpec, cache: &ChartCache) {
    if let Ok(Some(groups)) = combo_groups(spec) {
        combo(out, spec, cache, &groups);
        return;
    }
    // The cached values of series `index`; a series the cache lacks is written without values.
    let cached_of = |index: usize| cache.series.get(index).cloned().unwrap_or_default();
    match spec.chart_type {
        WorkbookChartType::ColumnClustered | WorkbookChartType::ColumnStacked | WorkbookChartType::BarClustered | WorkbookChartType::BarStacked => {
            let horizontal = matches!(spec.chart_type, WorkbookChartType::BarClustered | WorkbookChartType::BarStacked);
            let stacked = matches!(spec.chart_type, WorkbookChartType::ColumnStacked | WorkbookChartType::BarStacked);
            let grouping = if stacked { "stacked" } else { "clustered" };
            let overlap = if stacked { 100 } else { -27 };
            out.push_str(&format!(
                r#"<c:barChart><c:barDir val="{}"/><c:grouping val="{grouping}"/><c:varyColors val="0"/>"#,
                if horizontal { "bar" } else { "col" }
            ));
            for (index, item) in spec.series.iter().enumerate() {
                bar_series(out, index, item, &cached_of(index), spec, cache);
            }
            out.push_str(&format!(r#"<c:gapWidth val="219"/><c:overlap val="{overlap}"/><c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:barChart>"#));
            category_axes(out, spec, horizontal, "between");
        }
        WorkbookChartType::Line => {
            out.push_str(r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>"#);
            for (index, item) in spec.series.iter().enumerate() {
                line_series(out, index, item, &cached_of(index), spec, cache);
            }
            out.push_str(&format!(r#"<c:marker val="1"/><c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:lineChart>"#));
            category_axes(out, spec, false, "between");
        }
        WorkbookChartType::Area | WorkbookChartType::AreaStacked => {
            let grouping = if spec.chart_type == WorkbookChartType::AreaStacked { "stacked" } else { "standard" };
            out.push_str(&format!(r#"<c:areaChart><c:grouping val="{grouping}"/><c:varyColors val="0"/>"#));
            for (index, item) in spec.series.iter().enumerate() {
                area_series(out, index, item, &cached_of(index), spec, cache);
            }
            out.push_str(&format!(r#"<c:axId val="{AXIS_CATEGORY}"/><c:axId val="{AXIS_VALUE}"/></c:areaChart>"#));
            category_axes(out, spec, false, "midCat");
        }
        WorkbookChartType::Pie | WorkbookChartType::Doughnut => {
            let doughnut = spec.chart_type == WorkbookChartType::Doughnut;
            out.push_str(if doughnut { r#"<c:doughnutChart><c:varyColors val="1"/>"# } else { r#"<c:pieChart><c:varyColors val="1"/>"# });
            // Every series is kept; a pie draws its first series only, as Excel does.
            for (index, item) in spec.series.iter().enumerate() {
                pie_series(out, index, item, &cached_of(index), spec, cache);
            }
            out.push_str(if doughnut { r#"<c:firstSliceAng val="0"/><c:holeSize val="50"/></c:doughnutChart>"# } else { r#"<c:firstSliceAng val="0"/></c:pieChart>"# });
        }
        WorkbookChartType::Scatter => {
            out.push_str(r#"<c:scatterChart><c:scatterStyle val="lineMarker"/><c:varyColors val="0"/>"#);
            for (index, item) in spec.series.iter().enumerate() {
                scatter_series(out, index, item, &cached_of(index), spec, cache);
            }
            out.push_str(&format!(r#"<c:axId val="{AXIS_X}"/><c:axId val="{AXIS_VALUE}"/></c:scatterChart>"#));
            scatter_axes(out, spec);
        }
    }
}

/// `c:ser` of a column or bar: the fill, then the labels, categories and values.
fn bar_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache, spec: &WorkbookChartSpec, cache: &ChartCache) {
    open_series(out, index, item, cached);
    if let Some(colour) = &item.color {
        out.push_str(&format!(r#"<c:spPr><a:solidFill><a:srgbClr val="{}"/></a:solidFill></c:spPr>"#, escape(colour)));
    }
    out.push_str(r#"<c:invertIfNegative val="0"/>"#);
    data_labels(out, spec);
    categories(out, spec, cache);
    values(out, &item.values, &cached.values);
    out.push_str("</c:ser>");
}

/// `c:ser` of a line: a line in the series colour, without markers.
fn line_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache, spec: &WorkbookChartSpec, cache: &ChartCache) {
    open_series(out, index, item, cached);
    out.push_str(r#"<c:spPr><a:ln w="28575" cap="rnd">"#);
    if let Some(colour) = &item.color {
        out.push_str(&format!(r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#, escape(colour)));
    }
    out.push_str(r#"<a:round/></a:ln></c:spPr><c:marker><c:symbol val="none"/></c:marker>"#);
    data_labels(out, spec);
    categories(out, spec, cache);
    values(out, &item.values, &cached.values);
    out.push_str(r#"<c:smooth val="0"/></c:ser>"#);
}

/// `c:ser` of an area: the fill, then the labels, categories and values.
fn area_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache, spec: &WorkbookChartSpec, cache: &ChartCache) {
    open_series(out, index, item, cached);
    if let Some(colour) = &item.color {
        out.push_str(&format!(r#"<c:spPr><a:solidFill><a:srgbClr val="{}"/></a:solidFill></c:spPr>"#, escape(colour)));
    }
    data_labels(out, spec);
    categories(out, spec, cache);
    values(out, &item.values, &cached.values);
    out.push_str("</c:ser>");
}

/// `c:ser` of a pie or doughnut: slices take the automatic colours of the theme (`varyColors`).
fn pie_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache, spec: &WorkbookChartSpec, cache: &ChartCache) {
    open_series(out, index, item, cached);
    data_labels(out, spec);
    categories(out, spec, cache);
    values(out, &item.values, &cached.values);
    out.push_str("</c:ser>");
}

/// `c:ser` of a scatter: a line in the series colour (none when the colour is `none`) and round markers.
fn scatter_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache, spec: &WorkbookChartSpec, _cache: &ChartCache) {
    open_series(out, index, item, cached);
    // Markers only, as the Scatter type draws: the series line is off, and the colour goes on the markers.
    out.push_str(r#"<c:spPr><a:ln w="19050"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val="circle"/><c:size val="6"/>"#);
    if let Some(colour) = &item.color {
        let colour = escape(colour);
        out.push_str(&format!(r#"<c:spPr><a:solidFill><a:srgbClr val="{colour}"/></a:solidFill><a:ln w="9525"><a:solidFill><a:srgbClr val="{colour}"/></a:solidFill></a:ln></c:spPr>"#));
    }
    out.push_str("</c:marker>");
    data_labels(out, spec);
    let x_ref = item.x_values.as_deref().unwrap_or(&item.values);
    out.push_str("<c:xVal>");
    num_ref(out, x_ref, &cached.x_values);
    out.push_str("</c:xVal><c:yVal>");
    num_ref(out, &item.values, &cached.values);
    out.push_str(r#"</c:yVal><c:smooth val="0"/></c:ser>"#);
}

/// The opening of a series: its index, order and name.
fn open_series(out: &mut String, index: usize, item: &WorkbookChartSeries, cached: &SeriesCache) {
    out.push_str(&format!(r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx>"#));
    match &item.name_ref {
        Some(reference) => {
            let name = if cached.name.is_empty() { item.name.clone().unwrap_or_default() } else { cached.name.clone() };
            out.push_str(&format!(r#"<c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>{}</c:v></c:pt></c:strCache></c:strRef>"#, escape(reference), escape(&name)));
        }
        None => out.push_str(&format!("<c:v>{}</c:v>", escape(item.name.as_deref().unwrap_or("")))),
    }
    out.push_str("</c:tx>");
}

/// The data labels of a series: the values, when the spec asks for them.
fn data_labels(out: &mut String, spec: &WorkbookChartSpec) {
    if spec.data_labels {
        out.push_str("<c:dLbls>");
        out.push_str(&text_props(900, LABEL_COLOUR));
        out.push_str(r#"<c:showLegendKey val="0"/><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showBubbleSize val="0"/></c:dLbls>"#);
    }
}

fn categories(out: &mut String, spec: &WorkbookChartSpec, cache: &ChartCache) {
    if let Some(reference) = &spec.categories {
        out.push_str(&format!(r#"<c:cat><c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val="{}"/>"#, escape(reference), cache.categories.len()));
        for (i, label) in cache.categories.iter().enumerate() {
            out.push_str(&format!(r#"<c:pt idx="{i}"><c:v>{}</c:v></c:pt>"#, escape(label)));
        }
        out.push_str("</c:strCache></c:strRef></c:cat>");
    }
}

fn values(out: &mut String, reference: &str, cached: &[Option<f64>]) {
    out.push_str("<c:val>");
    num_ref(out, reference, cached);
    out.push_str("</c:val>");
}

fn num_ref(out: &mut String, reference: &str, cached: &[Option<f64>]) {
    out.push_str(&format!(r#"<c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{}"/>"#, escape(reference), cached.len()));
    for (i, value) in cached.iter().enumerate() {
        if let Some(value) = value {
            out.push_str(&format!(r#"<c:pt idx="{i}"><c:v>{value}</c:v></c:pt>"#));
        }
    }
    out.push_str("</c:numCache></c:numRef>");
}

/// The category and value axes of a column, bar, line or area chart. A horizontal bar chart puts the categories on the left.
fn category_axes(out: &mut String, spec: &WorkbookChartSpec, horizontal: bool, cross_between: &str) {
    let (category_pos, value_pos) = if horizontal { ("l", "b") } else { ("b", "l") };
    out.push_str(&format!(r#"<c:catAx><c:axId val="{AXIS_CATEGORY}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="{category_pos}"/>"#));
    axis_title(out, spec.x_axis_title.as_deref(), horizontal);
    let labels = text_props(900, TEXT_COLOUR);
    out.push_str(&format!(r#"<c:numFmt formatCode="General" sourceLinked="1"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="nextTo"/>{CATEGORY_AXIS_LINE}{labels}<c:crossAx val="{AXIS_VALUE}"/><c:crosses val="autoZero"/><c:auto val="1"/><c:lblAlgn val="ctr"/><c:lblOffset val="100"/><c:noMultiLvlLbl val="0"/></c:catAx>"#));
    out.push_str(&format!(r#"<c:valAx><c:axId val="{AXIS_VALUE}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="{value_pos}"/><c:majorGridlines>{GRID_LINE}</c:majorGridlines>"#));
    axis_title(out, spec.y_axis_title.as_deref(), !horizontal);
    out.push_str(&format!(r#"<c:numFmt formatCode="General" sourceLinked="1"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="nextTo"/>{VALUE_AXIS_LINE}{labels}<c:crossAx val="{AXIS_CATEGORY}"/><c:crosses val="autoZero"/><c:crossBetween val="{cross_between}"/></c:valAx>"#));
}

/// The two value axes of a scatter chart: the horizontal x axis and the vertical y axis.
fn scatter_axes(out: &mut String, spec: &WorkbookChartSpec) {
    out.push_str(&format!(r#"<c:valAx><c:axId val="{AXIS_X}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/>"#));
    axis_title(out, spec.x_axis_title.as_deref(), false);
    let labels = text_props(900, TEXT_COLOUR);
    // The x axis keeps the line Excel gives an axis without `c:spPr` (not measured, so not written).
    out.push_str(&format!(r#"<c:numFmt formatCode="General" sourceLinked="1"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="nextTo"/>{labels}<c:crossAx val="{AXIS_VALUE}"/><c:crosses val="autoZero"/><c:crossBetween val="midCat"/></c:valAx>"#));
    out.push_str(&format!(r#"<c:valAx><c:axId val="{AXIS_VALUE}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines>{GRID_LINE}</c:majorGridlines>"#));
    axis_title(out, spec.y_axis_title.as_deref(), true);
    out.push_str(&format!(r#"<c:numFmt formatCode="General" sourceLinked="1"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="nextTo"/>{VALUE_AXIS_LINE}{labels}<c:crossAx val="{AXIS_X}"/><c:crosses val="autoZero"/><c:crossBetween val="midCat"/></c:valAx>"#));
}

/// The title of an axis, 10 pt. The title of a vertical axis is turned a quarter counter-clockwise (`rot="-5400000"`), as Excel
/// writes it.
fn axis_title(out: &mut String, title: Option<&str>, vertical: bool) {
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        out.push_str("<c:title>");
        rich_text_turned(out, title, 1000, false, if vertical { Some(-5_400_000) } else { None });
        out.push_str(r#"<c:overlay val="0"/></c:title>"#);
    }
}

/// A rich text body with one run, in hundredths of a point.
fn rich_text(out: &mut String, text: &str, size: u32, bold: bool) {
    rich_text_turned(out, text, size, bold, None);
}

/// A rich text body with one run in #595959, in hundredths of a point, its body turned by `rot` (60 000ths of a degree).
fn rich_text_turned(out: &mut String, text: &str, size: u32, bold: bool, rot: Option<i64>) {
    let weight = if bold { " b=\"1\"" } else { " b=\"0\"" };
    let body = match rot {
        Some(rot) => format!(r#"<a:bodyPr rot="{rot}" vert="horz"/>"#),
        None => "<a:bodyPr/>".to_string(),
    };
    out.push_str(&format!(
        r#"<c:tx><c:rich>{body}<a:lstStyle/><a:p><a:pPr><a:defRPr sz="{size}"{weight}>{TEXT_COLOUR}</a:defRPr></a:pPr><a:r><a:rPr lang="en-US" sz="{size}"{weight}>{TEXT_COLOUR}</a:rPr><a:t>{}</a:t></a:r></a:p></c:rich></c:tx>"#,
        escape(text)
    ));
}

/// Escapes text for XML text or attribute values; characters XML cannot hold (a stray control character in a series
/// name) are dropped, so the chart part always parses.
fn escape(text: &str) -> String {
    designllm_contracts::xml_escape::escape_lossy(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(chart_type: WorkbookChartType) -> WorkbookChartSpec {
        WorkbookChartSpec {
            chart_type,
            series: vec![WorkbookChartSeries {
                chart_type: None,
                name_ref: Some("Sheet1!$B$1".into()),
                name: None,
                values: "Sheet1!$B$2:$B$4".into(),
                x_values: None,
                color: Some("#1F77B4".into()),
            }],
            categories: Some("Sheet1!$A$2:$A$4".into()),
            title: Some("Sales & <costs>".into()),
            x_axis_title: None,
            y_axis_title: Some("Units".into()),
            legend: Some("b".into()),
            data_labels: true,
        }
    }

    fn cache() -> ChartCache {
        ChartCache {
            categories: vec!["Q1".into(), "Q2".into(), "Q3".into()],
            series: vec![SeriesCache { name: "North".into(), values: vec![Some(4.5), None, Some(2.0)], x_values: vec![] }],
        }
    }

    #[test]
    fn a_column_chart_names_its_references_and_escapes_its_title() {
        let xml = write(&spec(WorkbookChartType::ColumnClustered), &cache());
        assert!(xml.contains("<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>"));
        assert!(xml.contains("<c:f>Sheet1!$B$2:$B$4</c:f>"));
        assert!(xml.contains("<c:f>Sheet1!$A$2:$A$4</c:f>"));
        assert!(xml.contains("Sales &amp; &lt;costs&gt;"));
        assert!(xml.contains(r#"<c:pt idx="0"><c:v>4.5</c:v></c:pt>"#));
        let values = xml.split("<c:numCache>").nth(1).and_then(|rest| rest.split("</c:numCache>").next()).unwrap_or("");
        assert!(values.contains(r#"<c:ptCount val="3"/>"#) && !values.contains(r#"<c:pt idx="1">"#), "a blank value has no point");
    }

    #[test]
    fn every_chart_type_writes_a_plot_group_and_its_axes() {
        for chart_type in [
            WorkbookChartType::ColumnClustered,
            WorkbookChartType::ColumnStacked,
            WorkbookChartType::BarClustered,
            WorkbookChartType::BarStacked,
            WorkbookChartType::Line,
            WorkbookChartType::Area,
            WorkbookChartType::AreaStacked,
            WorkbookChartType::Pie,
            WorkbookChartType::Doughnut,
            WorkbookChartType::Scatter,
        ] {
            let xml = write(&spec(chart_type), &cache());
            roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{chart_type:?} is not well formed: {e}"));
        }
    }

    #[test]
    fn a_stacked_column_overlaps_fully_and_a_horizontal_bar_puts_categories_on_the_left() {
        let stacked = write(&spec(WorkbookChartType::ColumnStacked), &cache());
        assert!(stacked.contains(r#"<c:overlap val="100"/>"#));
        let bar = write(&spec(WorkbookChartType::BarClustered), &cache());
        assert!(bar.contains(r#"<c:barDir val="bar"/>"#));
        assert!(bar.contains(r#"<c:catAx><c:axId val="50010"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/>"#));
    }

    #[test]
    fn a_scatter_chart_writes_x_and_y_values_and_two_value_axes() {
        let mut scatter = spec(WorkbookChartType::Scatter);
        scatter.categories = None;
        scatter.series[0].x_values = Some("Sheet1!$A$2:$A$4".into());
        let mut cached = cache();
        cached.series[0].x_values = vec![Some(1.0), Some(2.0), Some(3.0)];
        let xml = write(&scatter, &cached);
        assert!(xml.contains("<c:xVal><c:numRef><c:f>Sheet1!$A$2:$A$4</c:f>"));
        assert!(xml.contains("<c:yVal><c:numRef><c:f>Sheet1!$B$2:$B$4</c:f>"));
        assert_eq!(xml.matches("<c:valAx>").count(), 2);
        assert!(!xml.contains("<c:catAx>"));
        assert!(xml.contains(r#"<c:spPr><a:ln w="19050"><a:noFill/></a:ln></c:spPr><c:marker>"#), "markers only: no series line");
    }

    #[test]
    fn a_scatter_series_read_back_has_markers_in_its_colour_and_no_line() {
        let mut scatter = spec(WorkbookChartType::Scatter);
        scatter.categories = None;
        scatter.series[0].x_values = Some("Sheet1!$A$2:$A$4".into());
        scatter.series[0].color = Some("#C00000".into());
        let mut cached = cache();
        cached.series[0].x_values = vec![Some(1.0), Some(2.0), Some(3.0)];
        let chart = crate::parse(write(&scatter, &cached).as_bytes(), None).expect("the written chart parses");
        let series = &chart.series[0];
        assert!(series.line.is_none(), "no connecting line");
        assert!(series.marker.is_some(), "markers drawn");
        assert_eq!(series.fill, "#C00000", "the markers take the series colour");
        assert_eq!(series.colour.as_deref(), Some("#C00000"));
    }

    fn two_series(chart_type: WorkbookChartType, second: Option<WorkbookChartType>) -> (WorkbookChartSpec, ChartCache) {
        let mut combo = spec(chart_type);
        combo.data_labels = false;
        let mut line = combo.series[0].clone();
        line.values = "Sheet1!$C$2:$C$4".into();
        line.name_ref = Some("Sheet1!$C$1".into());
        line.color = None;
        line.chart_type = second;
        combo.series.push(line);
        let mut cached = cache();
        cached.series.push(SeriesCache { name: "South".into(), values: vec![Some(10.0), Some(20.0), Some(30.0)], x_values: vec![] });
        (combo, cached)
    }

    #[test]
    fn a_series_of_another_type_makes_a_combination_chart_that_reads_back_with_its_types() {
        let (combo, cached) = two_series(WorkbookChartType::ColumnClustered, Some(WorkbookChartType::Line));
        let xml = write(&combo, &cached);
        assert_eq!(xml.matches("<c:barChart>").count(), 1);
        assert_eq!(xml.matches("<c:lineChart>").count(), 1);
        assert!(xml.find("<c:barChart>") < xml.find("<c:lineChart>"), "columns are drawn under the line");
        assert_eq!(xml.matches(r#"<c:axId val="50020"/>"#).count(), 3, "both groups and the value axis share one value axis");
        assert!(xml.contains(r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/><c:ser><c:idx val="1"/>"#), "the line keeps its position as its index");
        let chart = crate::parse(xml.as_bytes(), None).expect("a column and line chart parses");
        assert_eq!(chart.kind, crate::Kind::Combo);
        let back = crate::spec_of(&chart).expect("the combination chart has a spec");
        assert_eq!(back.chart_type, WorkbookChartType::ColumnClustered);
        assert_eq!(back.series[0].chart_type, None);
        assert_eq!(back.series[1].chart_type, Some(WorkbookChartType::Line));
        assert_eq!(write(&back, &cached), xml, "the spec read back writes the same part");
    }

    #[test]
    fn a_pie_writes_every_series_and_reads_them_back() {
        // Excel saves both series of a pie whose range covers two columns (measured 2026-12-13); the pie draws the first.
        let (pie, cached) = two_series(WorkbookChartType::Pie, None);
        let xml = write(&pie, &cached);
        assert_eq!(xml.matches("<c:ser>").count(), 2, "both series are written");
        let chart = crate::parse(xml.as_bytes(), None).expect("the pie reads back");
        let back = crate::spec_of(&chart).expect("the pie has a spec");
        assert_eq!(back.chart_type, WorkbookChartType::Pie);
        assert_eq!(back.series.len(), 2);
        assert_eq!(back.series[1].values, "Sheet1!$C$2:$C$4");
    }

    #[test]
    fn a_series_type_that_takes_the_charts_own_type_is_not_a_combination() {
        let (same, _) = two_series(WorkbookChartType::Line, Some(WorkbookChartType::Line));
        assert_eq!(combo_groups(&same), Ok(None));
        let (pie, cached) = two_series(WorkbookChartType::ColumnClustered, Some(WorkbookChartType::Pie));
        assert!(combo_groups(&pie).is_err(), "a pie does not share the axes");
        assert!(!write(&pie, &cached).contains("<c:pieChart>"), "the writer keeps the chart's own type");
        let (area, _) = two_series(WorkbookChartType::Line, Some(WorkbookChartType::Area));
        let groups = combo_groups(&area).unwrap().unwrap();
        assert_eq!(groups, vec![(WorkbookChartType::Area, vec![1]), (WorkbookChartType::Line, vec![0])], "areas go first, under the line");
    }

    #[test]
    fn axis_fonts_lines_and_the_vertical_title_turn_are_written_out() {
        let xml = write(&spec(WorkbookChartType::ColumnClustered), &cache());
        roxmltree::Document::parse(&xml).expect("well formed");
        let chart = crate::parse(xml.as_bytes(), None).expect("parses");
        assert_eq!(chart.axis_text.size, 9 * designllm_contracts::EMU_PER_PT, "9 pt tick labels");
        assert_eq!(chart.axis_text.color, "#595959");
        assert_eq!(chart.legend.as_ref().map(|(_, style)| style.size), Some(9 * designllm_contracts::EMU_PER_PT));
        assert_eq!(chart.series[0].labels.as_ref().map(|labels| labels.text.color.as_str()), Some("#404040"));
        assert_eq!(chart.category_axis.line, Some(("#D9D9D9".to_string(), 9525)));
        assert_eq!(chart.value_axis.line, None, "no value axis line");
        assert_eq!(chart.value_axis.title.as_deref(), Some("Units"));
        assert_eq!(chart.value_axis.title_rotation, Some(-5_400_000), "the value axis title is turned");
        let title = chart.value_axis.title_style.clone().expect("a title font");
        assert_eq!((title.size, title.bold, title.color.as_str()), (10 * designllm_contracts::EMU_PER_PT, false, "#595959"));
        let bar = write(&WorkbookChartSpec { x_axis_title: Some("Region".into()), ..spec(WorkbookChartType::BarClustered) }, &cache());
        let chart = crate::parse(bar.as_bytes(), None).expect("parses");
        assert_eq!(chart.category_axis.title_rotation, Some(-5_400_000), "a bar chart's category axis is the vertical one");
        assert_eq!(chart.value_axis.title_rotation, None);
    }

    #[test]
    fn a_chart_without_title_or_legend_deletes_the_automatic_title_and_writes_no_legend() {
        let mut plain = spec(WorkbookChartType::Line);
        plain.title = None;
        plain.legend = None;
        let xml = write(&plain, &cache());
        assert!(xml.contains(r#"<c:autoTitleDeleted val="1"/>"#));
        assert!(!xml.contains("<c:legend>"));
    }
}
