//! Charts of a worksheet (X5-F): inserting a chart from a selection, rewriting the spec of a chart, moving or resizing a drawing,
//! and deleting one. The parts that change are written here; every other part is kept as it was read, so an untouched workbook
//! keeps its bytes.

use crate::drawings;
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, WorkbookAnchor, WorkbookChartSeries, WorkbookChartSpec, WorkbookChartType};
use designllm_drawingml_chart::write::{combo_groups, write as write_chart, ChartCache, SeriesCache};
use designllm_package::{opc, xml, Package};
use ironcalc::base::{cell::CellValue, Model};
use roxmltree::{Document, Node};

const CONTENT_TYPES: &str = "[Content_Types].xml";
const CT_CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const CT_DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const REL_CHART: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
const REL_DRAWING: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const EMPTY_DRAWING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"></xdr:wsDr>"#;
/// The elements that follow `drawing` in a worksheet: it goes before the first of them.
const AFTER_DRAWING: [&str; 9] = ["legacyDrawing", "legacyDrawingHF", "drawingHF", "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst"];
/// A chart inserted without a placement covers this many columns and rows, beside the selection.
const DEFAULT_COLUMNS: i32 = 8;
const DEFAULT_ROWS: i32 = 16;

/// `OfficeEdit::InsertChart` (X5-F): a chart of `chart_type` from the selection `data` on worksheet `sheet` (0-based), placed over
/// the A1 range `place`, or beside the selection when `place` is empty. The series come from the selection the way Excel's insert
/// from selection reads it: a first column of text holds the categories, and a first row of text holds the series names.
pub(crate) fn insert(package: &mut Package, model: &Model, sheet: usize, sheet_part: &str, data: &str, place: &str, chart_type: WorkbookChartType) -> DltResult<()> {
    let sheet_name = model.get_worksheets_properties().get(sheet).map(|p| p.name.clone()).ok_or_else(|| invalid("unknown worksheet"))?;
    let selection = bounds_of(without_sheet(data, &sheet_name)?)?;
    let spec = spec_from_selection(model, sheet as u32, &sheet_name, selection, chart_type, true)?;
    let (from, to) = if place.trim().is_empty() {
        let (r0, _, _, c1) = selection;
        (anchor(r0 - 1, c1), anchor(r0 - 1 + DEFAULT_ROWS, c1 + DEFAULT_COLUMNS))
    } else {
        let (r0, c0, r1, c1) = bounds_of(place)?;
        (anchor(r0 - 1, c0 - 1), anchor(r1, c1))
    };
    let drawing = drawing_for(package, sheet_part)?;
    let chart_part = next_part(package, "xl/charts/chart", ".xml");
    write_chart_part(package, model, &chart_part, &spec)?;
    set_content_type(package, &chart_part, CT_CHART)?;
    let chart_rel = add_relationship(package, &drawing, REL_CHART, &format!("/{chart_part}"))?;
    insert_frame(package, &drawing, &from, &to, &chart_rel)
}

/// `OfficeEdit::EditChart` (X5-F): rewrites the chart part of drawing `index` from `spec`. The anchor and the frame are kept.
pub(crate) fn edit(package: &mut Package, model: &Model, sheet_part: &str, index: u32, spec: &WorkbookChartSpec) -> DltResult<()> {
    let slot = slot_at(package, sheet_part, index)?;
    let chart_rel = slot.chart_rel.clone().ok_or_else(|| invalid("the drawing is not a chart"))?;
    let chart_part = chart_part_of(package, &slot.drawing_part, &chart_rel)?;
    let generated = chart_xml(model, &categories_after_type_change(spec), false)?;
    let kept = keep_value_axis(package.part(&chart_part)?, generated.as_bytes())?;
    package.set_part(&chart_part, kept)
}

/// The value axis of a plot area: the axis the last axis id of its first plot group names (the vertical axis of a column chart,
/// the y axis of a scatter).
fn value_axis_of<'a>(plot: Node<'a, 'a>) -> Option<Node<'a, 'a>> {
    let group = plot.children().find(|n| n.is_element() && n.tag_name().namespace() == Some(NS_C) && n.tag_name().name().ends_with("Chart"))?;
    let id = group.children().filter(|n| n.has_tag_name((NS_C, "axId"))).last()?.attribute("val")?;
    plot.children().find(|n| n.has_tag_name((NS_C, "valAx")) && chart_child(*n, "axId").and_then(|a| a.attribute("val")) == Some(id))
}

/// The regenerated chart part `generated` with the manual settings of the value axis in `source` (X5-F): its minimum, maximum,
/// major unit and number format. Excel keeps them when a chart's title, type or series change (measured 2026-12-13). The rest of
/// the regenerated part stands.
fn keep_value_axis(source: &[u8], generated: &[u8]) -> DltResult<Vec<u8>> {
    let old_doc = sheet::document(source)?;
    let new_text = std::str::from_utf8(generated).map_err(invalid)?;
    let new_doc = Document::parse(new_text).map_err(invalid)?;
    let old_plot = old_doc.descendants().find(|n| n.has_tag_name((NS_C, "plotArea"))).ok_or_else(|| invalid("missing chart plot area"))?;
    let new_plot = new_doc.descendants().find(|n| n.has_tag_name((NS_C, "plotArea"))).ok_or_else(|| invalid("missing chart plot area"))?;
    let (Some(old_axis), Some(new_axis)) = (value_axis_of(old_plot), value_axis_of(new_plot)) else {
        return Ok(generated.to_vec());
    };
    let text = |node: Option<Node<'_, '_>>| node.and_then(|n| n.attribute("val")).map(str::to_string);
    let scaling = chart_child(old_axis, "scaling");
    let orientation = scaling.and_then(|s| chart_child(s, "orientation")).and_then(|n| n.attribute("val")).unwrap_or("minMax");
    let minimum = text(scaling.and_then(|s| chart_child(s, "min")));
    let maximum = text(scaling.and_then(|s| chart_child(s, "max")));
    let major = text(chart_child(old_axis, "majorUnit"));
    let format = chart_child(old_axis, "numFmt").and_then(|n| Some((n.attribute("formatCode")?.to_string(), n.attribute("sourceLinked")?.to_string())));
    let mut scale_xml = format!(r#"<c:scaling><c:orientation val="{}"/>"#, xml::escape_attr(orientation)?);
    if let Some(value) = &maximum {
        scale_xml.push_str(&format!(r#"<c:max val="{}"/>"#, xml::escape_attr(value)?));
    }
    if let Some(value) = &minimum {
        scale_xml.push_str(&format!(r#"<c:min val="{}"/>"#, xml::escape_attr(value)?));
    }
    scale_xml.push_str("</c:scaling>");
    let scaling_new = chart_child(new_axis, "scaling").ok_or_else(|| invalid("a value axis has no scaling"))?;
    let mut edits = vec![xml::replace_element(&scaling_new.range(), &scale_xml)];
    if let Some((code, linked)) = &format {
        let numfmt_new = chart_child(new_axis, "numFmt").ok_or_else(|| invalid("a value axis has no number format"))?;
        let fragment = format!(r#"<c:numFmt formatCode="{}" sourceLinked="{}"/>"#, xml::escape_attr(code)?, xml::escape_attr(linked)?);
        edits.push(xml::replace_element(&numfmt_new.range(), &fragment));
    }
    match (major, chart_child(new_axis, "majorUnit")) {
        (Some(value), Some(node)) => edits.push(xml::replace_element(&node.range(), &format!(r#"<c:majorUnit val="{}"/>"#, xml::escape_attr(&value)?))),
        (Some(value), None) => {
            // The major unit follows the crossing settings and precedes the minor unit, display units and extensions.
            let before = ["minorUnit", "dispUnits", "extLst"].iter().find_map(|tag| chart_child(new_axis, tag)).map(|n| n.range().start);
            edits.push(xml::insert_child(generated, &new_axis.range(), before, &format!(r#"<c:majorUnit val="{}"/>"#, xml::escape_attr(&value)?))?);
        }
        (None, Some(node)) => edits.push(xml::remove_element(&node.range())),
        (None, None) => {}
    }
    xml::apply_checked(generated, edits)
}

/// A scatter chart's x values become its categories when the chart changes to another type, as Excel keeps them: the category
/// axis of the new type reads the same range. A spec that already names categories is kept.
fn categories_after_type_change(spec: &WorkbookChartSpec) -> WorkbookChartSpec {
    let mut next = spec.clone();
    if next.chart_type != WorkbookChartType::Scatter && next.categories.is_none() {
        next.categories = next.series.iter().find_map(|item| item.x_values.clone());
    }
    next
}

/// `OfficeEdit::SetChartData` (X5-F): points drawing `index` at the sheet range `data`, read as an insert from selection reads it.
/// The chart's type, titles, legend and data labels are kept, and a series keeps the colour of the series at its position.
/// On a chart sheet (X10) the range names the worksheet it is on (`Data!A1:C5`). A series keeps the type of the series at its
/// position too, so a combination chart stays one.
pub(crate) fn set_data(package: &mut Package, model: &Model, sheet: usize, sheet_part: &str, index: u32, data: &str) -> DltResult<()> {
    let chart_sheet = crate::sheet::part_kind(package, sheet_part)? == "chartsheet";
    let (data_sheet, sheet_name, range) = data_source(model, sheet, data, chart_sheet)?;
    let selection = bounds_of(&range)?;
    let slot = slot_at(package, sheet_part, index)?;
    let chart_rel = slot.chart_rel.clone().ok_or_else(|| invalid("the drawing is not a chart"))?;
    let chart_part = chart_part_of(package, &slot.drawing_part, &chart_rel)?;
    let current = drawings::chart_spec(package, &chart_part).ok_or_else(|| invalid("the chart cannot be read"))?;
    let mut spec = spec_from_selection(model, data_sheet, &sheet_name, selection, current.chart_type, false)?;
    spec.data_labels = current.data_labels;
    // A series the range adds takes the type of the chart's last plot group, as Excel gives it (X10).
    let last = last_group_type(package.part(&chart_part)?)?;
    let base = spec.chart_type;
    for (k, series) in spec.series.iter_mut().enumerate() {
        series.chart_type = match current.series.get(k) {
            Some(old) => old.chart_type,
            None => last.filter(|kind| *kind != base),
        };
    }
    combo_groups(&spec).map_err(invalid)?;
    let cache = cache_of(model, &spec)?;
    let generated = write_chart(&spec, &cache);
    let updated = update_chart_data(package.part(&chart_part)?, &generated)?;
    package.set_part(&chart_part, updated)
}

fn chart_child<'a>(node: Node<'a, 'a>, tag: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((NS_C, tag)))
}

/// The type of the last plot group in a chart part's plot area, as a chart type (X10). A series a changed range adds takes it.
fn last_group_type(source: &[u8]) -> DltResult<Option<WorkbookChartType>> {
    let doc = sheet::document(source)?;
    let plot = doc.descendants().find(|n| n.has_tag_name((NS_C, "plotArea"))).ok_or_else(|| invalid("missing chart plot area"))?;
    let groups: Vec<Node> = plot.children().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS_C) && n.tag_name().name().ends_with("Chart")).collect();
    let Some(group) = groups.last().copied() else { return Ok(None) };
    let grouping = chart_child(group, "grouping").and_then(|n| n.attribute("val")).unwrap_or("");
    let horizontal = chart_child(group, "barDir").and_then(|n| n.attribute("val")) == Some("bar");
    Ok(Some(match group.tag_name().name() {
        "barChart" => match (horizontal, grouping == "stacked") {
            (false, false) => WorkbookChartType::ColumnClustered,
            (false, true) => WorkbookChartType::ColumnStacked,
            (true, false) => WorkbookChartType::BarClustered,
            (true, true) => WorkbookChartType::BarStacked,
        },
        "lineChart" => WorkbookChartType::Line,
        "areaChart" if grouping == "stacked" => WorkbookChartType::AreaStacked,
        "areaChart" => WorkbookChartType::Area,
        "scatterChart" => WorkbookChartType::Scatter,
        "pieChart" => WorkbookChartType::Pie,
        "doughnutChart" => WorkbookChartType::Doughnut,
        _ => return Ok(None),
    }))
}

fn ordered_series<'a>(group: Node<'a, 'a>) -> Vec<Node<'a, 'a>> {
    let mut items: Vec<_> = group.children().filter(|n| n.has_tag_name((NS_C, "ser"))).collect();
    items.sort_by_key(|n| chart_child(*n, "order").and_then(|v| v.attribute("val")?.parse::<u32>().ok()).unwrap_or_default());
    items
}

/// SetChartData edits bindings and caches. Recreating the chart would lose manual axes, formats and extensions.
fn update_chart_data(source: &[u8], generated: &str) -> DltResult<Vec<u8>> {
    let original = sheet::document(source)?;
    let replacement = Document::parse(generated).map_err(invalid)?;
    fn plot<'a>(doc: &'a Document<'_>) -> DltResult<Node<'a, 'a>> {
        doc.descendants().find(|n| n.has_tag_name((NS_C, "plotArea"))).ok_or_else(|| invalid("missing chart plot area"))
    }
    let old_plot = plot(&original)?;
    let new_plot = plot(&replacement)?;
    let count = |node: Node| node.descendants().filter(|n| n.has_tag_name((NS_C, "ser"))).count();
    let renumber = count(old_plot) != count(new_plot);
    // A source file can bind the chart namespace to a different prefix.
    let fragment = |node: Node| {
        let tag = node.tag_name().name();
        generated[node.range()].replacen(&format!("<c:{tag}"), &format!(r#"<c:{tag} xmlns:c="{NS_C}" xmlns:a="{NS_A}""#), 1)
    };
    let mut edits = Vec::new();
    for group in old_plot.children().filter(|n| chart_child(*n, "ser").is_some()) {
        let Some(new_group) = chart_child(new_plot, group.tag_name().name()) else {
            edits.push(xml::remove_element(&group.range()));
            continue;
        };
        let old = ordered_series(group);
        let new = ordered_series(new_group);
        for (&series, &fresh) in old.iter().zip(&new) {
            for tag in ["idx", "order", "tx", "cat", "val", "xVal", "yVal"] {
                if !renumber && matches!(tag, "idx" | "order") { continue; }
                match (chart_child(series, tag), chart_child(fresh, tag)) {
                    (Some(node), Some(next)) => edits.push(xml::replace_element(&node.range(), &fragment(next))),
                    (Some(node), None) => edits.push(xml::remove_element(&node.range())),
                    (None, Some(next)) => {
                        let before = match tag {
                            "tx" => chart_child(series, "order").map(|n| n.range().end),
                            "cat" => chart_child(series, "val").map(|n| n.range().start),
                            "xVal" => chart_child(series, "yVal").map(|n| n.range().start),
                            _ => None,
                        }.ok_or_else(|| invalid("cannot safely insert a missing chart series field"))?;
                        edits.push(xml::insert_child(source, &series.range(), Some(before), &fragment(next))?);
                    }
                    (None, None) => {}
                }
            }
        }
        for series in old.iter().skip(new.len()) {
            edits.push(xml::remove_element(&series.range()));
        }
        if new.len() > old.len() {
            let at = group.children().rfind(|n| n.has_tag_name((NS_C, "ser"))).unwrap().range().end;
            for &series in new.iter().skip(old.len()) {
                edits.push(xml::insert_child(source, &group.range(), Some(at), &fragment(series))?);
            }
        }
    }
    xml::apply_checked(source, edits)
}

/// The worksheet a chart's data range is on: its index and name, and the range without the sheet. A worksheet's chart takes its
/// data from its own sheet; a chart sheet has no cells, so its range must name a worksheet.
fn data_source(model: &Model, sheet: usize, data: &str, chart_sheet: bool) -> DltResult<(u32, String, String)> {
    let names: Vec<String> = model.get_worksheets_properties().iter().map(|p| p.name.clone()).collect();
    if chart_sheet {
        if !data.contains('!') {
            return Err(invalid("the data range of a chart sheet names its worksheet, such as Data!A1:C5"));
        }
        let (name, range) = split_reference(data)?;
        let at = names.iter().position(|n| n.eq_ignore_ascii_case(&name)).ok_or_else(|| invalid("a chart reference names a sheet the workbook lacks"))?;
        return Ok((at as u32, names[at].clone(), range));
    }
    let name = names.get(sheet).cloned().ok_or_else(|| invalid("unknown worksheet"))?;
    let range = without_sheet(data, &name)?.to_string();
    Ok((sheet as u32, name, range))
}

const CT_CHARTSHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";
const REL_CHARTSHEET: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet";
const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const BOOK: &str = "xl/workbook.xml";
/// The chart of a new chart sheet (X10): a Letter page across less Excel's default margins (0.7 in at the sides, 0.75 in at the
/// top and bottom), 9.6 in by 7 in, in EMU. Excel fits a chart sheet's chart to its window (`zoomToFit`).
const SHEET_CHART_CX: i64 = 8_778_240;
const SHEET_CHART_CY: i64 = 6_400_800;

/// `OfficeEdit::InsertChartSheet` (X10): a chart sheet after the last sheet, named `name` or the first free `Chart<n>`, holding a
/// chart of `chart_type` from the range `data` of worksheet `sheet`, read as `insert` reads it.
pub(crate) fn insert_sheet(package: &mut Package, model: &Model, sheet: usize, data: &str, chart_type: WorkbookChartType, name: &str) -> DltResult<()> {
    let (data_sheet, sheet_name, range) = data_source(model, sheet, data, false)?;
    let spec = spec_from_selection(model, data_sheet, &sheet_name, bounds_of(&range)?, chart_type, true)?;
    let part = append_chart_sheet(package, name.trim())?;
    let drawing = next_part(package, "xl/drawings/drawing", ".xml");
    package.set_part(&drawing, EMPTY_DRAWING.as_bytes().to_vec())?;
    set_content_type(package, &drawing, CT_DRAWING)?;
    let drawing_rel = add_relationship(package, &part, REL_DRAWING, &format!("/{drawing}"))?;
    package.set_part(&part, chart_sheet_xml(&drawing_rel).into_bytes())?;
    let chart_part = next_part(package, "xl/charts/chart", ".xml");
    write_chart_part(package, model, &chart_part, &spec)?;
    set_content_type(package, &chart_part, CT_CHART)?;
    let chart_rel = add_relationship(package, &drawing, REL_CHART, &format!("/{chart_part}"))?;
    let bytes = package.part(&drawing)?.to_vec();
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let at = text.rfind("</").ok_or_else(|| invalid("the drawing part has no root element"))?;
    package.set_part(&drawing, xml::apply_checked(&bytes, vec![xml::insert_at(at, &absolute_frame_xml(&chart_rel))])?)
}

/// Adds a chart sheet entry to the workbook (its `sheet`, relationship and content type) and returns the new part's name.
fn append_chart_sheet(package: &mut Package, name: &str) -> DltResult<String> {
    let bytes = package.part(BOOK)?.to_vec();
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let root = doc.root_element();
    if root.children().any(|n| n.is_element() && n.tag_name().name() == "workbookProtection") {
        return Err(designllm_contracts::DltError::unsupported("workbook structure is protected"));
    }
    let tabs = root.children().find(|n| n.is_element() && n.tag_name().name() == "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let entries: Vec<_> = tabs.children().filter(|n| n.is_element() && n.tag_name().name() == "sheet").collect();
    let taken: Vec<String> = entries.iter().filter_map(|n| n.attribute("name")).map(str::to_lowercase).collect();
    let name = if name.is_empty() {
        (1..).map(|n| format!("Chart{n}")).find(|candidate| !taken.contains(&candidate.to_lowercase())).unwrap_or_default()
    } else {
        name.to_string()
    };
    if name.eq_ignore_ascii_case("History")
        || name.encode_utf16().count() > 31
        || name.contains([':', '\\', '/', '?', '*', '[', ']'])
        || name.starts_with('\'')
        || name.ends_with('\'')
    {
        return Err(invalid("invalid worksheet name"));
    }
    if taken.contains(&name.to_lowercase()) {
        return Err(invalid("worksheet name already exists"));
    }
    let sheet_id = entries.iter().filter_map(|n| n.attribute("sheetId")?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
    let part = next_part(package, "xl/chartsheets/sheet", ".xml");
    let rel_id = add_relationship(package, BOOK, REL_CHARTSHEET, &format!("/{part}"))?;
    let entry = format!(r#"<sheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}" name="{}" sheetId="{sheet_id}" r:id="{rel_id}"/>"#, xml::escape_attr(&name)?);
    let edit = xml::insert_child(&bytes, &tabs.range(), None, &entry)?;
    package.set_part(BOOK, xml::apply_checked(&bytes, vec![edit])?)?;
    set_content_type(package, &part, CT_CHARTSHEET)?;
    Ok(part)
}

/// A chart sheet part whose one drawing is relationship `drawing_rel`, fitted to the window as Excel makes it.
fn chart_sheet_xml(drawing_rel: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<chartsheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetPr/><sheetViews><sheetView workbookViewId="0" zoomToFit="1"/></sheetViews><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><drawing r:id="{drawing_rel}"/></chartsheet>"#
    )
}

/// The frame of a chart sheet's chart: an absolute anchor at the sheet's origin.
fn absolute_frame_xml(chart_rel: &str) -> String {
    format!(
        r#"<xdr:absoluteAnchor xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" xmlns:c="{NS_C}" xmlns:r="{NS_R}"><xdr:pos x="0" y="0"/><xdr:ext cx="{SHEET_CHART_CX}" cy="{SHEET_CHART_CY}"/><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart 1"/><xdr:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></xdr:cNvGraphicFramePr></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{NS_C}"><c:chart r:id="{chart_rel}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:absoluteAnchor>"#
    )
}

/// `OfficeEdit::SetDrawingAnchor` (X5-F): moves or resizes drawing `index` to the cells from `from` to `to`. A one-cell anchor
/// becomes a two-cell anchor with the same frame.
pub(crate) fn set_anchor(package: &mut Package, sheet_part: &str, index: u32, from: WorkbookAnchor, to: WorkbookAnchor) -> DltResult<()> {
    let slot = slot_at(package, sheet_part, index)?;
    let bytes = package.part(&slot.drawing_part)?.to_vec();
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let anchor = doc
        .root_element()
        .children()
        .find(|n| n.is_element() && n.range() == slot.anchor)
        .ok_or_else(|| invalid("the drawing anchor is missing"))?;
    let qualified = xml::qname(&bytes, slot.anchor.start)?;
    let prefix = qualified.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_default();
    let edit_as = anchor.attribute("editAs").map(|value| format!(r#" editAs="{value}""#)).unwrap_or_default();
    let mut kept = String::new();
    for child in anchor.children().filter(|n| n.is_element()) {
        if !matches!(child.tag_name().name(), "from" | "to" | "ext") {
            kept.push_str(&text[child.range()]);
        }
    }
    // The new anchor declares the namespaces its kept children use: the declarations of the anchor it replaces go with it.
    let fragment = format!(
        r#"<{prefix}twoCellAnchor{edit_as} xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" xmlns:c="{NS_C}" xmlns:r="{NS_R}">{}{}{kept}</{prefix}twoCellAnchor>"#,
        marker(&prefix, "from", &from),
        marker(&prefix, "to", &to)
    );
    let edited = xml::apply_checked(&bytes, vec![xml::replace_element(&slot.anchor, &fragment)])?;
    package.set_part(&slot.drawing_part, edited)
}

/// `OfficeEdit::DeleteDrawing` (X5-F): removes drawing `index`. A chart's part, its relationship and its content type go with it.
pub(crate) fn delete(package: &mut Package, sheet_part: &str, index: u32) -> DltResult<()> {
    let slot = slot_at(package, sheet_part, index)?;
    let bytes = package.part(&slot.drawing_part)?.to_vec();
    package.set_part(&slot.drawing_part, xml::apply_checked(&bytes, vec![xml::remove_element(&slot.anchor)])?)?;
    let Some(chart_rel) = slot.chart_rel else { return Ok(()) };
    let chart_part = chart_part_of(package, &slot.drawing_part, &chart_rel)?;
    let rels_part = opc::rels_part_for(&slot.drawing_part);
    let kept: Vec<opc::Relationship> = relationships(package, &rels_part)?.into_iter().filter(|r| r.id != chart_rel).collect();
    package.set_part(&rels_part, opc::rels_to_xml(&kept))?;
    // The chart's own parts (its style and colours) go too.
    let chart_rels_part = opc::rels_part_for(&chart_part);
    for rel in relationships(package, &chart_rels_part)? {
        if rel.external {
            continue;
        }
        if let Ok(target) = opc::resolve_target(&chart_part, &rel.target) {
            remove_content_type(package, &target)?;
            if package.has_part(&target) {
                package.remove_part(&target)?;
            }
        }
    }
    if package.has_part(&chart_rels_part) {
        package.remove_part(&chart_rels_part)?;
    }
    remove_content_type(package, &chart_part)?;
    if package.has_part(&chart_part) {
        package.remove_part(&chart_part)?;
    }
    Ok(())
}

fn slot_at(package: &Package, sheet_part: &str, index: u32) -> DltResult<drawings::Slot> {
    drawings::slots(package, sheet_part)?
        .into_iter()
        .nth(index as usize)
        .ok_or_else(|| invalid("no drawing with that index on this worksheet"))
}

fn chart_part_of(package: &Package, drawing: &str, rel: &str) -> DltResult<String> {
    let rels = relationships(package, &opc::rels_part_for(drawing))?;
    let target = rels.iter().find(|r| r.id == rel && !r.external).ok_or_else(|| invalid("the chart relationship is missing"))?;
    opc::resolve_target(drawing, &target.target)
}

/// The rewritten chart part: the spec with the cached values of its references.
fn write_chart_part(package: &mut Package, model: &Model, part: &str, spec: &WorkbookChartSpec) -> DltResult<()> {
    package.set_part(part, chart_xml(model, spec, true)?.into_bytes())
}

/// The chart part `spec` writes, with the cached values of its references.
fn chart_xml(model: &Model, spec: &WorkbookChartSpec, automatic_title: bool) -> DltResult<String> {
    if spec.series.is_empty() {
        return Err(invalid("a chart needs a series"));
    }
    // X10: a series of another type makes a combination chart, which mixes only clustered columns, lines and areas.
    combo_groups(spec).map_err(invalid)?;
    let cache = cache_of(model, spec)?;
    Ok(designllm_drawingml_chart::write::write_with_title(spec, &cache, automatic_title))
}

/// The spec of a chart made from a selection (Excel's insert from selection): categories from a first column of text, series
/// names from a first row of text, and for a scatter chart the first column is the x values. A pie or doughnut takes one series
/// when `single_pie` (an insert), and one series per column otherwise (a changed range: Excel keeps every column's series).
fn spec_from_selection(model: &Model, sheet: u32, sheet_name: &str, selection: (i32, i32, i32, i32), chart_type: WorkbookChartType, single_pie: bool) -> DltResult<WorkbookChartSpec> {
    let (r0, c0, r1, c1) = selection;
    let value = |r: i32, c: i32| model.get_cell_value_by_index(sheet, r, c).unwrap_or(CellValue::None);
    let is_text = |r: i32, c: i32| matches!(value(r, c), CellValue::String(ref text) if !text.trim().is_empty());
    let width = c1 - c0 + 1;
    let scatter = chart_type == WorkbookChartType::Scatter;
    let pie = matches!(chart_type, WorkbookChartType::Pie | WorkbookChartType::Doughnut);
    let first_column_text = r1 > r0 && ((r0 + 1)..=r1).any(|r| is_text(r, c0));
    let lead = width > 1 && (scatter || first_column_text);
    let data_c0 = if lead { c0 + 1 } else { c0 };
    if data_c0 > c1 {
        return Err(invalid("the selection has no data column"));
    }
    let header = r1 > r0 && (data_c0..=c1).all(|c| is_text(r0, c));
    let first_row = if header { r0 + 1 } else { r0 };
    if first_row > r1 {
        return Err(invalid("the selection has no data rows"));
    }
    let categories = (lead && !scatter).then(|| span_ref(sheet_name, c0, first_row, c0, r1));
    let x_column = (scatter && lead).then_some(c0);
    let columns: Vec<i32> = if pie && single_pie { vec![data_c0] } else { (data_c0..=c1).collect() };
    let series = columns
        .into_iter()
        .enumerate()
        .map(|(k, c)| WorkbookChartSeries {
            chart_type: None,
            name_ref: header.then(|| span_ref(sheet_name, c, r0, c, r0)),
            name: (!header).then(|| format!("Series{}", k + 1)),
            values: span_ref(sheet_name, c, first_row, c, r1),
            x_values: x_column.map(|x| span_ref(sheet_name, x, first_row, x, r1)),
            color: None,
        })
        .collect::<Vec<_>>();
    let legend = (pie || series.len() > 1).then_some("b");
    Ok(WorkbookChartSpec {
        chart_type,
        series,
        categories,
        title: None,
        x_axis_title: None,
        y_axis_title: None,
        legend: legend.map(str::to_string),
        data_labels: false,
    })
}

/// The cached values of a spec: the category texts, and per series its name and its values (and x values).
fn cache_of(model: &Model, spec: &WorkbookChartSpec) -> DltResult<ChartCache> {
    let categories = match &spec.categories {
        Some(reference) => texts(model, reference)?,
        None => Vec::new(),
    };
    let mut series = Vec::with_capacity(spec.series.len());
    for item in &spec.series {
        let name = match (&item.name_ref, &item.name) {
            (Some(reference), _) => texts(model, reference)?.into_iter().next().unwrap_or_default(),
            (None, Some(name)) => name.clone(),
            (None, None) => String::new(),
        };
        let values = numbers(model, &item.values)?;
        let x_values = match &item.x_values {
            Some(reference) => numbers(model, reference)?,
            None => Vec::new(),
        };
        series.push(SeriesCache { name, values, x_values });
    }
    Ok(ChartCache { categories, series })
}

/// The worksheet index (0-based) and the cells of a sheet reference, in the order a chart reads them: down one column, across one
/// row, or row by row for a block. The same order as the renderer's.
fn cells_of_reference(model: &Model, reference: &str) -> DltResult<(u32, Vec<(i32, i32)>)> {
    let (sheet_name, range) = split_reference(reference)?;
    let sheet = model
        .get_worksheets_properties()
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(&sheet_name))
        .ok_or_else(|| invalid("a chart reference names a sheet the workbook lacks"))? as u32;
    let (r0, c0, r1, c1) = bounds_of(&range)?;
    let cells = if c0 == c1 {
        (r0..=r1).map(|r| (r, c0)).collect()
    } else if r0 == r1 {
        (c0..=c1).map(|c| (r0, c)).collect()
    } else {
        (r0..=r1).flat_map(|r| (c0..=c1).map(move |c| (r, c))).collect()
    };
    Ok((sheet, cells))
}

fn texts(model: &Model, reference: &str) -> DltResult<Vec<String>> {
    let (sheet, cells) = cells_of_reference(model, reference)?;
    Ok(cells.into_iter().map(|(r, c)| model.get_formatted_cell_value(sheet, r, c).unwrap_or_default()).collect())
}

/// The values of a range as a chart reads them: a number, a text that is a number, or zero for other text; a blank is a gap.
fn numbers(model: &Model, reference: &str) -> DltResult<Vec<Option<f64>>> {
    let (sheet, cells) = cells_of_reference(model, reference)?;
    Ok(cells
        .into_iter()
        .map(|(r, c)| match model.get_cell_value_by_index(sheet, r, c) {
            Ok(CellValue::Number(number)) => Some(number),
            Ok(CellValue::String(text)) => {
                let text = text.trim();
                if text.is_empty() {
                    None
                } else {
                    Some(text.parse::<f64>().unwrap_or(0.0))
                }
            }
            Ok(CellValue::Boolean(_)) => Some(0.0),
            _ => None,
        })
        .collect())
}

/// The sheet name and the range of a reference such as `Sheet1!$B$2:$B$7` or `'My sheet'!A1`.
fn split_reference(reference: &str) -> DltResult<(String, String)> {
    let (sheet, range) = reference.rsplit_once('!').ok_or_else(|| invalid("a chart reference needs a worksheet name"))?;
    let name = match sheet.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("''", "'"),
        None => sheet.to_string(),
    };
    Ok((name, range.to_string()))
}

/// The range without its sheet name; a sheet name other than `sheet_name` is refused.
fn without_sheet<'a>(data: &'a str, sheet_name: &str) -> DltResult<&'a str> {
    match data.rsplit_once('!') {
        Some((prefix, range)) => {
            let (name, _) = split_reference(&format!("{prefix}!"))?;
            if name.eq_ignore_ascii_case(sheet_name) {
                Ok(range)
            } else {
                Err(invalid("a chart can take its data only from the worksheet it is on"))
            }
        }
        None => Ok(data),
    }
}

/// The bounds of an A1 range, `(first row, first column, last row, last column)`, all one-based and in order.
fn bounds_of(range: &str) -> DltResult<(i32, i32, i32, i32)> {
    let clean = range.replace('$', "");
    let (a, b) = clean.split_once(':').unwrap_or((&clean, &clean));
    let (ra, ca) = sheet::coordinate(a.trim())?;
    let (rb, cb) = sheet::coordinate(b.trim())?;
    Ok((ra.min(rb), ca.min(cb), ra.max(rb), ca.max(cb)))
}

fn anchor(row: i32, column: i32) -> WorkbookAnchor {
    WorkbookAnchor { col: column.max(0) as u32, col_off: 0, row: row.max(0) as u32, row_off: 0 }
}

/// The letters of a one-based column number (1 is `A`).
fn column_letters(mut column: i32) -> String {
    let mut letters = Vec::new();
    while column > 0 {
        letters.push((b'A' + ((column - 1) % 26) as u8) as char);
        column = (column - 1) / 26;
    }
    letters.iter().rev().collect()
}

fn span_ref(sheet_name: &str, c0: i32, r0: i32, c1: i32, r1: i32) -> String {
    let sheet = crate::tabs::quoted(sheet_name);
    if c0 == c1 && r0 == r1 {
        return format!("{sheet}!${}${}", column_letters(c0), r0);
    }
    format!("{sheet}!${}${}:${}${}", column_letters(c0), r0, column_letters(c1), r1)
}

/// The drawing part of a sheet: its existing one, or a new drawing part linked to the sheet.
fn drawing_for(package: &mut Package, sheet_part: &str) -> DltResult<String> {
    let rels = relationships(package, &opc::rels_part_for(sheet_part))?;
    if let Some(found) = rels.iter().find(|r| r.rel_type == REL_DRAWING && !r.external) {
        return opc::resolve_target(sheet_part, &found.target);
    }
    let drawing = next_part(package, "xl/drawings/drawing", ".xml");
    package.set_part(&drawing, EMPTY_DRAWING.as_bytes().to_vec())?;
    set_content_type(package, &drawing, CT_DRAWING)?;
    let rel_id = add_relationship(package, sheet_part, REL_DRAWING, &format!("/{drawing}"))?;
    link_drawing(package, sheet_part, &rel_id)?;
    Ok(drawing)
}

/// Adds `<drawing r:id>` to a worksheet, before the elements that must follow it.
fn link_drawing(package: &mut Package, sheet_part: &str, rel_id: &str) -> DltResult<()> {
    let bytes = package.part(sheet_part)?.to_vec();
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let at = doc
        .root_element()
        .children()
        .filter(|n| n.is_element())
        .find(|n| AFTER_DRAWING.contains(&n.tag_name().name()))
        .map(|n| n.range().start)
        .unwrap_or_else(|| text.rfind("</").unwrap_or(text.len()));
    let fragment = format!(r#"<drawing xmlns:r="{NS_R}" r:id="{rel_id}"/>"#);
    package.set_part(sheet_part, xml::apply_checked(&bytes, vec![xml::insert_at(at, &fragment)])?)
}

/// Adds the chart frame to the drawing part, with the next free shape id.
fn insert_frame(package: &mut Package, drawing: &str, from: &WorkbookAnchor, to: &WorkbookAnchor, chart_rel: &str) -> DltResult<()> {
    let bytes = package.part(drawing)?.to_vec();
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let id = next_shape_id(text);
    let fragment = frame_xml(from, to, id, chart_rel);
    let at = text.rfind("</").ok_or_else(|| invalid("the drawing part has no root element"))?;
    package.set_part(drawing, xml::apply_checked(&bytes, vec![xml::insert_at(at, &fragment)])?)
}

fn next_shape_id(text: &str) -> u32 {
    const KEY: &str = "cNvPr id=\"";
    text.match_indices(KEY)
        .filter_map(|(at, _)| text[at + KEY.len()..].split('"').next()?.parse::<u32>().ok())
        .max()
        .unwrap_or(1)
        + 1
}

fn frame_xml(from: &WorkbookAnchor, to: &WorkbookAnchor, id: u32, chart_rel: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" xmlns:c="{NS_C}" xmlns:r="{NS_R}">{}{}<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="Chart {}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{NS_C}"><c:chart r:id="{chart_rel}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>"#,
        marker("xdr:", "from", from),
        marker("xdr:", "to", to),
        id - 1
    )
}

/// An anchor marker (`from` or `to`) with the given element prefix.
fn marker(prefix: &str, tag: &str, at: &WorkbookAnchor) -> String {
    format!(
        "<{prefix}{tag}><{prefix}col>{}</{prefix}col><{prefix}colOff>{}</{prefix}colOff><{prefix}row>{}</{prefix}row><{prefix}rowOff>{}</{prefix}rowOff></{prefix}{tag}>",
        at.col, at.col_off, at.row, at.row_off
    )
}

fn relationships(package: &Package, part: &str) -> DltResult<Vec<opc::Relationship>> {
    if !package.has_part(part) {
        return Ok(Vec::new());
    }
    opc::parse_rels(package.part(part)?)
}

/// Adds a relationship to `owner` (a part name) and returns its id.
fn add_relationship(package: &mut Package, owner: &str, rel_type: &str, target: &str) -> DltResult<String> {
    let rels_part = opc::rels_part_for(owner);
    let mut rels = relationships(package, &rels_part)?;
    let id = opc::next_rel_id(&rels);
    rels.push(opc::Relationship { id: id.clone(), rel_type: rel_type.to_string(), target: target.to_string(), external: false });
    package.set_part(&rels_part, opc::rels_to_xml(&rels))?;
    Ok(id)
}

/// The first free part name of the form `prefix<n>suffix`.
fn next_part(package: &Package, prefix: &str, suffix: &str) -> String {
    let mut n = 1;
    loop {
        let name = format!("{prefix}{n}{suffix}");
        if !package.has_part(&name) {
            return name;
        }
        n += 1;
    }
}

fn set_content_type(package: &mut Package, part: &str, content_type: &str) -> DltResult<()> {
    let mut types = opc::ContentTypes::parse(package.part(CONTENT_TYPES)?)?;
    types.set_override(part, content_type);
    package.set_part(CONTENT_TYPES, types.to_xml())
}

fn remove_content_type(package: &mut Package, part: &str) -> DltResult<()> {
    let mut types = opc::ContentTypes::parse(package.part(CONTENT_TYPES)?)?;
    types.remove_override(part);
    package.set_part(CONTENT_TYPES, types.to_xml())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_letters_follow_excel_names() {
        assert_eq!(column_letters(1), "A");
        assert_eq!(column_letters(26), "Z");
        assert_eq!(column_letters(27), "AA");
        assert_eq!(column_letters(702), "ZZ");
    }

    #[test]
    fn a_sheet_name_is_quoted_only_when_it_needs_it() {
        assert_eq!(span_ref("Sheet1", 2, 2, 2, 7), "Sheet1!$B$2:$B$7");
        assert_eq!(span_ref("Sales 2026", 1, 2, 1, 3), "'Sales 2026'!$A$2:$A$3");
        assert_eq!(span_ref("Data", 2, 1, 2, 1), "Data!$B$1");
        assert_eq!(span_ref("O'Brien", 1, 1, 1, 1), "'O''Brien'!$A$1");
    }

    #[test]
    fn a_range_and_a_reference_are_read_in_order() {
        assert_eq!(bounds_of("$B$7:$B$2").unwrap(), (2, 2, 7, 2));
        assert_eq!(split_reference("'Sales 2026'!$A$1").unwrap(), ("Sales 2026".to_string(), "$A$1".to_string()));
    }
}
