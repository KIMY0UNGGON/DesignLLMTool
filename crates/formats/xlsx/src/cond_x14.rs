//! The x14 part of the conditional formats (X5-C item 4). Excel 2010 and later keep three icon sets, and the options of a data
//! bar, in the worksheet `extLst` (`x14:conditionalFormattings`). The XML here is Excel 16's, captured with COM
//! (target/agile/x5/c/x14_truth.json and x14_truth2.json): the attributes and children come in Excel's order, and an x14 data
//! bar has no `showValue` (the main part carries it).
use crate::color::hex_of_argb;
use designllm_drawingml_chart::workbook::BarLayout;
use super::cond_format::{argb_of_hex, X14, XM};
use super::*;
use designllm_package::xml;
use roxmltree::Node;

/// Icon sets that exist only in the x14 part. A rule with one of these has no `cfRule` in the main part.
pub(super) const X14_ICON_SETS: [&str; 3] = ["3Stars", "3Triangles", "5Boxes"];

pub(super) fn is_x14_icon_set(set: &str) -> bool {
    X14_ICON_SETS.contains(&set)
}

/// A threshold in the x14 form: `<xm:f>` holds the value, and `min` and `max` have none.
pub(super) fn x14_cfvo(point: &WorkbookCfPoint) -> DltResult<String> {
    let kind = xml::escape_attr(&point.kind)?;
    if matches!(point.kind.as_str(), "min" | "max") {
        return Ok(format!(r#"<x14:cfvo type="{kind}"/>"#));
    }
    let gte = if point.gte { "" } else { r#" gte="0""# };
    Ok(format!(r#"<x14:cfvo type="{kind}"{gte}><xm:f>{}</xm:f></x14:cfvo>"#, xml::escape_text(&point.value)?))
}

/// The `x14:conditionalFormatting` entry of an x14-only icon set. `priority` is its sheet priority.
pub(super) fn icon_entry(guid: &str, priority: u32, sqref: &str, set: &str, points: &[WorkbookCfPoint], reverse: bool, show_value: bool) -> DltResult<String> {
    let count = points.len();
    if !(3..=5).contains(&count) || set_icon_count(set) != count {
        return Err(invalid("an icon set has one threshold per icon (3, 4 or 5)"));
    }
    let cfvos: String = points.iter().map(x14_cfvo).collect::<DltResult<_>>()?;
    Ok(format!(
        r#"<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="iconSet" priority="{priority}" id="{guid}"><x14:iconSet iconSet="{}"{}{}>{cfvos}</x14:iconSet></x14:cfRule><xm:sqref>{}</xm:sqref></x14:conditionalFormatting>"#,
        xml::escape_attr(set)?,
        if show_value { "" } else { r#" showValue="0""# },
        if reverse { r#" reverse="1""# } else { "" },
        xml::escape_text(sqref)?
    ))
}

/// The number of icons in an icon set name (`3Stars` is 3).
pub(super) fn set_icon_count(set: &str) -> usize {
    set.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
}

/// The `x14:conditionalFormatting` entry of a data bar: its thresholds (the same as the main part's) and its options.
pub(super) fn data_bar_entry(guid: &str, sqref: &str, min: &WorkbookCfPoint, max: &WorkbookCfPoint, options: &WorkbookDataBarOptions) -> DltResult<String> {
    Ok(format!(
        r#"<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{guid}">{}</x14:cfRule><xm:sqref>{}</xm:sqref></x14:conditionalFormatting>"#,
        data_bar_xml(min, max, options)?,
        xml::escape_text(sqref)?
    ))
}

/// The `x14:dataBar` element. Attribute order: border, gradient, negative colour, negative border, axis. Children: thresholds,
/// then the border, negative and axis colours.
fn data_bar_xml(min: &WorkbookCfPoint, max: &WorkbookCfPoint, options: &WorkbookDataBarOptions) -> DltResult<String> {
    let border = if options.border_color.is_some() { r#" border="1""# } else { "" };
    let gradient = if options.gradient { "" } else { r#" gradient="0""# };
    let same_fill = if options.negative_fill_color.is_none() { r#" negativeBarColorSameAsPositive="1""# } else { "" };
    let other_border = if options.negative_border_color.is_some() { r#" negativeBarBorderColorSameAsPositive="0""# } else { "" };
    let axis = match options.axis {
        WorkbookDataBarAxis::Automatic => "",
        WorkbookDataBarAxis::Midpoint => r#" axisPosition="middle""#,
        WorkbookDataBarAxis::NoAxis => r#" axisPosition="none""#,
    };
    let mut min = min.clone();
    let layout = BarLayout::take(&mut min);
    let (low, high) = (layout.min, layout.max);
    let direction = if layout.rtl { r#" direction="rightToLeft""# } else { "" };
    let mut children = format!("{}{}", x14_cfvo(&min)?, x14_cfvo(max)?);
    if let Some(colour) = &options.border_color {
        children.push_str(&format!(r#"<x14:borderColor rgb="{}"/>"#, argb_of_hex(colour)?));
    }
    if let Some(colour) = &options.negative_fill_color {
        children.push_str(&format!(r#"<x14:negativeFillColor rgb="{}"/>"#, argb_of_hex(colour)?));
    }
    if let Some(colour) = &options.negative_border_color {
        children.push_str(&format!(r#"<x14:negativeBorderColor rgb="{}"/>"#, argb_of_hex(colour)?));
    }
    if !matches!(options.axis, WorkbookDataBarAxis::NoAxis) {
        // Excel writes the axis colour whenever an axis is drawn; black is its default.
        let colour = options.axis_color.clone().unwrap_or_else(|| "#000000".to_owned());
        children.push_str(&format!(r#"<x14:axisColor rgb="{}"/>"#, argb_of_hex(&colour)?));
    }
    Ok(format!(r#"<x14:dataBar minLength="{low}" maxLength="{high}"{direction}{border}{gradient}{same_fill}{other_border}{axis}>{children}</x14:dataBar>"#))
}

pub(super) fn bar_layout(main: Node, extended: Option<Node>) -> BarLayout {
    let attr = |name: &str| extended.and_then(|bar| bar.attribute(name)).or_else(|| main.attribute(name));
    let length = |name, default| attr(name).and_then(|s| s.parse::<u8>().ok()).filter(|v| *v <= 100).unwrap_or(default);
    let min = length("minLength", if extended.is_none() { 10 } else { 0 });
    let max = length("maxLength", if extended.is_none() { 90 } else { 100 });
    let rtl = match attr("direction") {
        Some("rightToLeft") => true,
        Some("leftToRight") => false,
        _ => main.document().descendants().find(|n| n.has_tag_name((cond_format::MAIN, "sheetView")))
            .is_some_and(|view| matches!(view.attribute("rightToLeft"), Some("1" | "true"))),
    };
    BarLayout { min: min.min(max), max, rtl }
}

/// The options of an `x14:dataBar` element, read the way Excel writes them. A missing `axisPosition` is `auto`.
pub(super) fn read_options(bar: Node) -> WorkbookDataBarOptions {
    let child = |name: &str| bar.children().find(|n| n.has_tag_name((X14, name))).and_then(|n| n.attribute("rgb")).and_then(hex_of_argb);
    let axis = match bar.attribute("axisPosition") {
        Some("middle" | "midpoint") => WorkbookDataBarAxis::Midpoint,
        Some("none") => WorkbookDataBarAxis::NoAxis,
        _ => WorkbookDataBarAxis::Automatic,
    };
    WorkbookDataBarOptions {
        gradient: !matches!(bar.attribute("gradient"), Some("0" | "false")),
        border_color: (bar.attribute("border") == Some("1")).then(|| child("borderColor").unwrap_or_else(|| "#000000".to_owned())),
        axis,
        axis_color: (!matches!(axis, WorkbookDataBarAxis::NoAxis)).then(|| child("axisColor").unwrap_or_else(|| "#000000".to_owned())),
        negative_fill_color: if bar.attribute("negativeBarColorSameAsPositive") == Some("1") { None } else { child("negativeFillColor") },
        negative_border_color: if bar.attribute("negativeBarBorderColorSameAsPositive") == Some("0") { child("negativeBorderColor") } else { None },
    }
}

/// Reads an x14 icon-set rule: its priority, icon set, thresholds (the `xm:f` text), reverse and value flags.
pub(super) fn read_icon_rule(rule: Node) -> Option<WorkbookCfRule> {
    let priority: u32 = rule.attribute("priority")?.parse().ok()?;
    let set = rule.children().find(|n| n.has_tag_name((X14, "iconSet")))?;
    let points: Vec<WorkbookCfPoint> = set
        .children()
        .filter(|n| n.has_tag_name((X14, "cfvo")))
        .map(|n| WorkbookCfPoint {
            kind: n.attribute("type").unwrap_or("").to_owned(),
            value: n.children().find(|c| c.has_tag_name((XM, "f"))).and_then(|c| c.text()).unwrap_or("").to_owned(),
            gte: !matches!(n.attribute("gte"), Some("0" | "false")),
        })
        .collect();
    let kind = WorkbookCfKind::IconSet {
        set: set.attribute("iconSet")?.to_owned(),
        points,
        reverse: matches!(set.attribute("reverse"), Some("1" | "true")),
        show_value: set.attribute("showValue") != Some("0"),
    };
    Some(WorkbookCfRule { priority, stop_if_true: false, kind, format: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cond_format::{apply, view, MAIN};

    fn point(kind: &str, value: &str) -> WorkbookCfPoint {
        WorkbookCfPoint { kind: kind.into(), value: value.into(), gte: true }
    }

    #[test]
    fn bar_geometry_uses_the_main_defaults_and_the_sheet_direction() {
        for (main, extra, expected) in [
            ("", "", BarLayout { min: 10, max: 90, rtl: false }),
            ("minLength='12' maxLength='85'", "", BarLayout { min: 12, max: 85, rtl: false }),
            ("", "direction='rightToLeft'", BarLayout { min: 0, max: 100, rtl: true }),
            ("", "direction='context' minLength='20' maxLength='80'", BarLayout { min: 20, max: 80, rtl: true }),
            ("", "direction='leftToRight'", BarLayout::default()),
        ] {
            let xml = format!("<worksheet><sheetView xmlns='{MAIN}' rightToLeft='{}'/><main {main}/><extension {extra}/></worksheet>", u8::from(!extra.is_empty()));
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let main = doc.descendants().find(|n| n.has_tag_name("main")).unwrap();
            let ext = doc.descendants().find(|n| n.has_tag_name("extension") && !extra.is_empty());
            let layout = bar_layout(main, ext);
            assert_eq!(layout, expected);
            let mut min = point("num", "-8");
            layout.attach(&mut min);
            let bar = data_bar_xml(&min, &point("max", ""), &Default::default()).unwrap();
            assert!(bar.contains("<xm:f>-8</xm:f>"));
            assert_eq!(bar.contains("rightToLeft"), expected.rtl);
            assert!(bar.contains(&format!("minLength=\"{}\"", expected.min)));
        }
    }

    fn sheet(extra_ext: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>-5</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>{extra_ext}</worksheet>"#
        )
        .into_bytes()
    }

    /// Excel 16's `x14:dataBar` element for each option set, as captured (x14_truth.json, x14_truth2.json, minus the GUIDs).
    #[test]
    fn data_bar_elements_match_the_saved_excel_xml() {
        let (min, max) = (point("min", ""), point("max", ""));
        let cases: Vec<(WorkbookDataBarOptions, &str)> = vec![
            (WorkbookDataBarOptions::default(), r#"<x14:dataBar minLength="0" maxLength="100" negativeBarColorSameAsPositive="1" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/></x14:dataBar>"#),
            (
                WorkbookDataBarOptions { gradient: false, ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" gradient="0" negativeBarColorSameAsPositive="1" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions { border_color: Some("#FF0000".into()), ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" border="1" negativeBarColorSameAsPositive="1" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:borderColor rgb="FFFF0000"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Automatic, axis_color: Some("#000000".into()), ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" negativeBarColorSameAsPositive="1"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:axisColor rgb="FF000000"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Midpoint, axis_color: Some("#000000".into()), ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" negativeBarColorSameAsPositive="1" axisPosition="middle"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:axisColor rgb="FF000000"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Midpoint, negative_fill_color: Some("#00B050".into()), axis_color: Some("#000000".into()), ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" axisPosition="middle"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:negativeFillColor rgb="FF00B050"/><x14:axisColor rgb="FF000000"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions { border_color: Some("#0070C0".into()), negative_border_color: Some("#7030A0".into()), ..Default::default() },
                r#"<x14:dataBar minLength="0" maxLength="100" border="1" negativeBarColorSameAsPositive="1" negativeBarBorderColorSameAsPositive="0" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:borderColor rgb="FF0070C0"/><x14:negativeBorderColor rgb="FF7030A0"/></x14:dataBar>"#,
            ),
            (
                WorkbookDataBarOptions {
                    gradient: false,
                    border_color: Some("#FF0000".into()),
                    axis: WorkbookDataBarAxis::Midpoint,
                    axis_color: Some("#404040".into()),
                    negative_fill_color: Some("#00B050".into()),
                    negative_border_color: Some("#00B050".into()),
                },
                r#"<x14:dataBar minLength="0" maxLength="100" border="1" gradient="0" negativeBarBorderColorSameAsPositive="0" axisPosition="middle"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:borderColor rgb="FFFF0000"/><x14:negativeFillColor rgb="FF00B050"/><x14:negativeBorderColor rgb="FF00B050"/><x14:axisColor rgb="FF404040"/></x14:dataBar>"#,
            ),
        ];
        for (options, expected) in cases {
            let xml = data_bar_xml(&min, &max, &options).unwrap();
            assert_eq!(xml, expected, "options {options:?}");
            let wrapped = format!(r#"<x14:conditionalFormatting xmlns:x14="{X14}" xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{{1}}">{xml}</x14:cfRule></x14:conditionalFormatting>"#);
            let doc = roxmltree::Document::parse(&wrapped).unwrap();
            let bar = doc.descendants().find(|n| n.has_tag_name((X14, "dataBar"))).unwrap();
            assert_eq!(read_options(bar), options, "round trip of {xml}");
        }
    }

    /// Excel 16's x14-only icon set entries (x14_truth.json): the rule has no `cfRule` in the main part.
    #[test]
    fn x14_icon_sets_write_excels_entry_and_read_back() {
        let points = vec![point("percent", "0"), point("percent", "33"), point("percent", "67")];
        let entry = icon_entry("{75DE7965-BA38-486B-B7A4-903A6AE5B212}", 1, "A1:A5", "3Stars", &points, false, true).unwrap();
        assert_eq!(
            entry,
            r#"<x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="iconSet" priority="1" id="{75DE7965-BA38-486B-B7A4-903A6AE5B212}"><x14:iconSet iconSet="3Stars"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>A1:A5</xm:sqref></x14:conditionalFormatting>"#
        );
        let five: Vec<WorkbookCfPoint> = [0, 20, 40, 60, 80].iter().map(|v| point("percent", &v.to_string())).collect();
        let boxes = icon_entry("{8092B9A6-C58A-4807-8B61-B066B36CC837}", 2, "A1:A5", "5Boxes", &five, false, true).unwrap();
        assert!(boxes.contains(r#"<x14:iconSet iconSet="5Boxes"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>20</xm:f></x14:cfvo>"#), "{boxes}");
        assert!(icon_entry("{1}", 1, "A1", "3Stars", &five, false, true).is_err());
    }

    /// Excel 16's saved entry for a hidden 3 stars set (x14_truth2.json, is_3stars_hidden_reversed): `showValue="0"` hides the number.
    #[test]
    fn excel_saved_hidden_icon_set_reads_back() {
        let saved = format!(
            r#"<x14:conditionalFormatting xmlns:x14="{X14}" xmlns:xm="{XM}"><x14:cfRule type="iconSet" priority="1" id="{{A1D52CC8-F758-46F5-AC52-B6135A65BD5E}}"><x14:iconSet iconSet="3Stars" showValue="0"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>A1:A5</xm:sqref></x14:conditionalFormatting>"#
        );
        let doc = roxmltree::Document::parse(&saved).unwrap();
        let rule = doc.descendants().find(|n| n.has_tag_name((X14, "cfRule"))).unwrap();
        let read = read_icon_rule(rule).unwrap();
        assert_eq!(read.priority, 1);
        assert_eq!(
            read.kind,
            WorkbookCfKind::IconSet { set: "3Stars".into(), points: vec![point("percent", "0"), point("percent", "33"), point("percent", "67")], reverse: false, show_value: false }
        );
    }

    /// A threshold set to Excel's "greater than" is written as `cfvo gte="0"` and read back with the same comparison.
    #[test]
    fn x14_icon_threshold_greater_than_round_trips() {
        let points = vec![point("percent", "0"), WorkbookCfPoint { gte: false, ..point("num", "5") }, point("num", "10")];
        let entry = icon_entry("{75DE7965-BA38-486B-B7A4-903A6AE5B212}", 1, "A1:A5", "3Stars", &points, false, true).unwrap();
        assert!(entry.contains(r#"<x14:cfvo type="num" gte="0"><xm:f>5</xm:f></x14:cfvo><x14:cfvo type="num"><xm:f>10</xm:f></x14:cfvo>"#), "{entry}");
        let saved = format!(r#"<x14:conditionalFormattings xmlns:x14="{X14}">{entry}</x14:conditionalFormattings>"#);
        let doc = roxmltree::Document::parse(&saved).unwrap();
        let rule = doc.descendants().find(|n| n.has_tag_name((X14, "cfRule"))).unwrap();
        match read_icon_rule(rule).unwrap().kind {
            WorkbookCfKind::IconSet { points, .. } => assert_eq!(points.iter().map(|p| p.gte).collect::<Vec<_>>(), vec![true, false, true]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn x14_icon_set_is_added_listed_moved_and_deleted_in_the_x14_part() {
        let styles: Vec<u8> = Vec::new();
        let rule = |set: &str, points: Vec<WorkbookCfPoint>| WorkbookCfRule {
            priority: 1,
            stop_if_true: false,
            kind: WorkbookCfKind::IconSet { set: set.into(), points, reverse: false, show_value: true },
            format: None,
        };
        let three = vec![point("percent", "0"), point("percent", "33"), point("percent", "67")];
        let base = sheet("");
        let (added, _) = apply(&base, &styles, &OfficeEdit::AddConditionalFormat { range: "A1:A5".into(), rule: rule("3Stars", three.clone()) }).unwrap();
        let text = String::from_utf8(added.clone()).unwrap();
        assert!(!text.contains(r#"<conditionalFormatting"#), "no main-part rule for an x14-only set: {text}");
        assert!(text.contains(r#"<x14:iconSet iconSet="3Stars">"#), "{text}");
        let blocks = view(&added, &styles).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].ranges, vec!["A1:A5".to_owned()]);
        assert_eq!(blocks[0].rules[0].priority, 1);
        assert_eq!(blocks[0].rules[0].kind, rule("3Stars", three.clone()).kind);

        // A second, base icon set takes priority 2 and stays in the main part.
        let (both, _) = apply(&added, &styles, &OfficeEdit::AddConditionalFormat { range: "B1:B5".into(), rule: rule("3Arrows", three.clone()) }).unwrap();
        let text = String::from_utf8(both.clone()).unwrap();
        assert!(text.contains(r#"<cfRule type="iconSet" priority="2"><iconSet iconSet="3Arrows">"#), "{text}");

        // Moving the x14 rule to 2 renumbers the base rule to 1; deleting the x14 rule leaves the base rule alone.
        let (moved, _) = apply(&both, &styles, &OfficeEdit::MoveConditionalFormat { priority: 1, to: 2 }).unwrap();
        let blocks = view(&moved, &styles).unwrap();
        let priorities: Vec<(u32, String)> = blocks.iter().flat_map(|b| b.rules.iter().map(|r| (r.priority, match &r.kind { WorkbookCfKind::IconSet { set, .. } => set.clone(), _ => String::new() }))).collect();
        assert_eq!(priorities, vec![(1, "3Arrows".to_owned()), (2, "3Stars".to_owned())]);
        let (deleted, _) = apply(&moved, &styles, &OfficeEdit::DeleteConditionalFormat { priority: 2 }).unwrap();
        let text = String::from_utf8(deleted.clone()).unwrap();
        assert!(!text.contains("iconSet=\"3Stars\""), "{text}");
        assert!(!text.contains("x14:conditionalFormatting"), "an emptied container goes: {text}");
        assert!(text.contains(r#"<iconSet iconSet="3Arrows">"#));
    }

    #[test]
    fn data_bar_options_are_written_read_and_kept_by_an_edit() {
        let styles: Vec<u8> = Vec::new();
        let bar = WorkbookCfRule {
            priority: 1,
            stop_if_true: false,
            kind: WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true, options: None },
            format: None,
        };
        let (added, _) = apply(&sheet(""), &styles, &OfficeEdit::AddConditionalFormat { range: "A1:A5".into(), rule: bar.clone() }).unwrap();
        let options = WorkbookDataBarOptions { gradient: false, border_color: Some("#FF0000".into()), ..Default::default() };
        let (set, _) = apply(&added, &styles, &OfficeEdit::SetDataBarOptions { priority: 1, options: options.clone() }).unwrap();
        assert_eq!(crate::cond_format::data_bar_options(&set, 1).unwrap(), Some(options.clone()));
        let blocks = view(&set, &styles).unwrap();
        let WorkbookCfKind::DataBar { options: shown, .. } = &blocks[0].rules[0].kind else { panic!("not a data bar") };
        assert_eq!(shown.as_ref(), Some(&options));
        let text = String::from_utf8(set.clone()).unwrap();
        assert_eq!(text.matches("x14:dataBar ").count(), 1, "the old entry is replaced, not duplicated: {text}");
        // Editing the bar's colour gives it a new GUID; the options follow the bar.
        let edited = WorkbookCfRule { kind: WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#FF0000".into(), show_value: true, options: None }, ..bar };
        let (after, _) = apply(&set, &styles, &OfficeEdit::EditConditionalFormat { priority: 1, range: None, rule: edited }).unwrap();
        assert_eq!(crate::cond_format::data_bar_options(&after, 1).unwrap(), Some(options));
        let text = String::from_utf8(after).unwrap();
        assert_eq!(text.matches("x14:dataBar ").count(), 1, "{text}");
    }
}
