//! Pivot table part (X5-F): writes `pivotTableDefinition` from a computed `Layout`, and reads one back. The full spec is kept in an
//! `extLst` entry of this crate's own URI, so a table we wrote round-trips exactly; a table saved by Excel is read from its standard
//! elements (axis fields, items, data fields and the layout flags).
use super::pivot_cache::{shared_position, NS, REL};
use super::pivot_layout::{subtotal_name, ItemKind, ItemRecord, Key, Layout};
use designllm_contracts::{
    DltError, DltResult, WorkbookPivotFilter, WorkbookPivotFunction, WorkbookPivotLayout, WorkbookPivotPage, WorkbookPivotShowAs,
    WorkbookPivotSort, WorkbookPivotSpec, WorkbookPivotValue,
};
use designllm_package::xml;
use roxmltree::{Document, Node};

/// The extension URI that carries the spec JSON inside `pivotTableDefinition/extLst`.
pub(crate) const SPEC_EXT_URI: &str = "{7B3C6A1E-2F4D-4A8B-9C5E-1D2F3A4B5C6D}";
const SPEC_NS: &str = "urn:designllm:pivot:1";
pub(crate) const DATA_CAPTION: &str = "값";

fn invalid(message: impl Into<String>) -> DltError {
    DltError::invalid(format!("XLSX: {}", message.into()))
}

fn record_xml(tag_attrs: String, record: &ItemRecord, grand_children: bool) -> String {
    let mut attrs = tag_attrs;
    if record.repeat > 0 {
        attrs.push_str(&format!(r#" r="{}""#, record.repeat));
    }
    match record.kind {
        ItemKind::Subtotal => attrs.push_str(r#" t="default""#),
        ItemKind::Grand => attrs.push_str(r#" t="grand""#),
        ItemKind::Item => {}
    }
    let mut children = String::new();
    if record.kind == ItemKind::Grand && grand_children {
        children.push_str("<x/>");
    }
    for &position in &record.path {
        if position == 0 {
            children.push_str("<x/>");
        } else {
            children.push_str(&format!(r#"<x v="{position}"/>"#));
        }
    }
    if children.is_empty() {
        format!("<i{attrs}/>")
    } else {
        format!("<i{attrs}>{children}</i>")
    }
}

fn data_index_attr(data: usize, multi: bool) -> String {
    if multi && data != 0 { format!(r#" i="{data}""#) } else { String::new() }
}

/// The spec JSON stored in the extension.
fn spec_extension(spec: &WorkbookPivotSpec) -> DltResult<String> {
    let json = serde_json::to_string(spec).map_err(|e| invalid(e.to_string()))?;
    Ok(format!(
        r#"<extLst><ext uri="{SPEC_EXT_URI}"><pivotSpec xmlns="{SPEC_NS}">{}</pivotSpec></ext></extLst>"#,
        xml::escape_text(&json)?
    ))
}

/// The `pivotTableDefinition` part of a computed pivot table.
pub(crate) fn table_xml(layout: &Layout, shared: &[Option<Vec<Key>>], field_names: &[String], spec: &WorkbookPivotSpec, (name, cache_id, location_ref): (&str, u32, &str), format_ids: &[Option<i32>], preserve_formatting: bool) -> DltResult<String> {
    let value_count = layout.value_fields.len();
    let multi = value_count > 1;
    let fields = shared.len();
    let mut pivot_fields = String::new();
    for f in 0..fields {
        let axis = if layout.row_fields.contains(&f) {
            Some("axisRow")
        } else if layout.col_fields.contains(&f) {
            Some("axisCol")
        } else if layout.page_fields.iter().any(|(p, _)| *p == f) {
            Some("axisPage")
        } else {
            None
        };
        let mut attrs = String::new();
        if let Some(axis) = axis {
            attrs.push_str(&format!(r#" axis="{axis}""#));
        }
        if layout.value_fields.iter().any(|v| v.field == f) {
            attrs.push_str(r#" dataField="1""#);
        }
        if !layout.subtotal[f] && axis.is_some() {
            attrs.push_str(r#" defaultSubtotal="0""#);
        }
        if let Some(sort) = spec.sorts.iter().find(|s: &&WorkbookPivotSort| s.field == field_names[f]) {
            attrs.push_str(if sort.descending { r#" sortType="descending""# } else { r#" sortType="ascending""# });
        }
        attrs.push_str(r#" showAll="0""#);
        match axis {
            Some(_) => {
                let shared_items = shared[f].as_ref().ok_or_else(|| invalid("axis field without shared items"))?;
                let mut items = String::new();
                let mut count = 0usize;
                for key in &layout.items[f] {
                    let hidden = layout.hidden[f].contains(&key.label());
                    let hidden_attr = if hidden { r#" h="1""# } else { "" };
                    items.push_str(&format!(r#"<item x="{}"{hidden_attr}/>"#, shared_position(shared_items, key)));
                    count += 1;
                }
                if layout.subtotal[f] {
                    items.push_str(r#"<item t="default"/>"#);
                    count += 1;
                }
                pivot_fields.push_str(&format!(r#"<pivotField{attrs}><items count="{count}">{items}</items></pivotField>"#));
            }
            None => pivot_fields.push_str(&format!("<pivotField{attrs}/>")),
        }
    }

    let mut row_fields = String::new();
    if !layout.row_fields.is_empty() {
        for &f in &layout.row_fields {
            row_fields.push_str(&format!(r#"<field x="{f}"/>"#));
        }
    }
    let row_items: String = layout.row_items.iter().map(|r| record_xml(String::new(), r, true)).collect();

    let mut col_fields = String::new();
    let mut col_count = layout.col_fields.len();
    for &f in &layout.col_fields {
        col_fields.push_str(&format!(r#"<field x="{f}"/>"#));
    }
    if multi {
        col_fields.push_str(r#"<field x="-2"/>"#);
        col_count += 1;
    }
    let col_items: String = if layout.col_fields.is_empty() {
        layout.col_items.iter().map(|r| record_xml(data_index_attr(r.data, multi), r, false)).collect()
    } else {
        layout.col_items.iter().map(|r| record_xml(data_index_attr(r.data, multi), r, true)).collect()
    };
    let col_item_count = layout.col_items.len();

    let mut page_fields = String::new();
    let mut page_location = String::new();
    if !layout.page_fields.is_empty() {
        for (f, item) in &layout.page_fields {
            let item_attr = item.map(|i| format!(r#" item="{i}""#)).unwrap_or_default();
            page_fields.push_str(&format!(r#"<pageField fld="{f}"{item_attr} hier="-1"/>"#));
        }
        page_location = format!(r#" rowPageCount="{}" colPageCount="1""#, layout.page_fields.len());
    }
    let page_block = if layout.page_fields.is_empty() {
        String::new()
    } else {
        format!(r#"<pageFields count="{}">{page_fields}</pageFields>"#, layout.page_fields.len())
    };

    let mut data_fields = String::new();
    for (index, value) in layout.value_fields.iter().enumerate() {
        let subtotal = subtotal_name(value.function).map(|s| format!(r#" subtotal="{s}""#)).unwrap_or_default();
        let show_as = match value.show_as {
            WorkbookPivotShowAs::None => String::new(),
            WorkbookPivotShowAs::PercentOfTotal => r#" showDataAs="percentOfTotal""#.into(),
            WorkbookPivotShowAs::PercentOfRow => r#" showDataAs="percentOfRow""#.into(),
            WorkbookPivotShowAs::PercentOfColumn => r#" showDataAs="percentOfCol""#.into(),
        };
        let number_format = format_ids.get(index).copied().flatten().map(|id| format!(r#" numFmtId="{id}""#)).unwrap_or_default();
        data_fields.push_str(&format!(
            r#"<dataField name="{}" fld="{}"{subtotal}{show_as}{number_format} baseField="0" baseItem="0"/>"#,
            xml::escape_attr(&value.name)?,
            value.field
        ));
    }

    let style = spec.style.clone().unwrap_or_else(|| "PivotStyleLight16".into());
    // Layout flags: compact (the defaults), outline (compact="0", outline="1") and tabular (compact="0", outline="0").
    // Verified against Excel-saved parts in the parity cases; change here only.
    let (outline, layout_attrs) = match layout.layout {
        WorkbookPivotLayout::Compact => ("1", ""),
        WorkbookPivotLayout::Outline => ("1", r#" compact="0" compactData="0""#),
        WorkbookPivotLayout::Tabular => ("0", r#" compact="0" compactData="0""#),
    };
    let grand = format!(
        "{}{}",
        if layout.row_grand { "" } else { r#" rowGrandTotals="0""# },
        if layout.column_grand { "" } else { r#" colGrandTotals="0""# }
    );
    let header_rows = layout.header_rows;
    let first_header_row = usize::from(!multi || !layout.col_fields.is_empty());
    let label_columns = layout.label_columns;
    let row_count = layout.row_items.len();
    let row_fields_block = if layout.row_fields.is_empty() { String::new() } else { format!(r#"<rowFields count="{}">{row_fields}</rowFields>"#, layout.row_fields.len()) };
    let col_fields_block = if col_count == 0 { String::new() } else { format!(r#"<colFields count="{col_count}">{col_fields}</colFields>"#) };
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<pivotTableDefinition xmlns="{NS}" xmlns:r="{REL}" name="{name}" cacheId="{cache_id}" applyNumberFormats="0" applyBorderFormats="0" applyFontFormats="0" applyPatternFormats="0" applyAlignmentFormats="0" applyWidthHeightFormats="1" dataCaption="{DATA_CAPTION}"{grand}{preserve} updatedVersion="6" minRefreshableVersion="3" useAutoFormatting="1" itemPrintTitles="1" createdVersion="6" indent="0" outline="{outline}" outlineData="{outline}"{layout_attrs} multipleFieldFilters="0"><location ref="{location_ref}" firstHeaderRow="{first_header_row}" firstDataRow="{header_rows}" firstDataCol="{label_columns}"{page_location}/><pivotFields count="{fields}">{pivot_fields}</pivotFields>{row_fields_block}<rowItems count="{row_count}">{row_items}</rowItems>{col_fields_block}<colItems count="{col_item_count}">{col_items}</colItems>{page_block}<dataFields count="{value_count}">{data_fields}</dataFields><pivotTableStyleInfo name="{style}" showRowHeaders="1" showColHeaders="1" showRowStripes="0" showColStripes="0" showLastColumn="1"/>{ext}</pivotTableDefinition>"#,
        name = xml::escape_attr(name)?,
        preserve = if preserve_formatting { "" } else { r#" preserveFormatting="0""# },
        ext = spec_extension(spec)?,
    ))
}

/// A pivot table as read back: its name, cache, location, and its spec (from the extension when present, else the XML).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Parsed {
    pub(crate) name: String,
    pub(crate) cache_id: u32,
    pub(crate) location_ref: String,
    pub(crate) header_rows: usize,
    pub(crate) label_columns: usize,
    pub(crate) page_rows: usize,
    pub(crate) preserve_formatting: bool,
    pub(crate) row_keys: Vec<Option<String>>,
    pub(crate) spec: WorkbookPivotSpec,
    /// Cache field names, in cache order.
    pub(crate) fields: Vec<String>,
    /// The item labels of every axis field in display order, and their hidden labels.
    pub(crate) items: Vec<(String, Vec<String>, Vec<String>)>,
}

fn attr_usize(node: Node, name: &str, default: usize) -> usize {
    node.attribute(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn attr_bool(node: Node, name: &str, default: bool) -> bool {
    match node.attribute(name) {
        Some(v) => v == "1" || v == "true",
        None => default,
    }
}

/// Parses a pivot table part. `cache_fields` are the cache field names and `shared` their shared item labels (both from the cache).
pub(crate) fn parse_table(bytes: &[u8], cache_fields: &[(String, Vec<String>)], styles: &[u8]) -> DltResult<Parsed> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("pivot table is not UTF-8"))?;
    let doc = Document::parse(text).map_err(|e| invalid(format!("pivot table is not valid XML: {e}")))?;
    let root = doc.root_element();
    let name = root.attribute("name").unwrap_or_default().to_owned();
    let cache_id = attr_usize(root, "cacheId", 0) as u32;
    let location = root.children().find(|n| n.has_tag_name((NS, "location"))).ok_or_else(|| invalid("pivot table has no location"))?;
    let location_ref = location.attribute("ref").unwrap_or_default().to_owned();
    let header_rows = attr_usize(location, "firstDataRow", 1);
    let label_columns = attr_usize(location, "firstDataCol", 1);
    let page_rows = if attr_usize(location, "rowPageCount", 0) > 0 { attr_usize(location, "rowPageCount", 0) + 1 } else { 0 };
    let preserve_formatting = attr_bool(root, "preserveFormatting", true);
    let row_keys = row_item_keys(root, cache_fields);
    let field_name = |x: usize| cache_fields.get(x).map(|(n, _)| n.clone()).unwrap_or_default();

    // The spec from our extension, when present.
    if let Some(ext) = root.descendants().find(|n| n.has_tag_name((NS, "ext")) && n.attribute("uri") == Some(SPEC_EXT_URI)) {
        if let Some(spec_node) = ext.children().find(|n| n.is_element()) {
            let json = spec_node.text().unwrap_or_default();
            let mut spec: WorkbookPivotSpec = serde_json::from_str(json).map_err(|e| invalid(format!("pivot spec is not valid: {e}")))?;
            let data_fields: Vec<_> = root.descendants().filter(|n| n.has_tag_name((NS, "dataField"))).collect();
            if data_fields.len() != spec.values.len() { return Err(DltError::unsupported("pivot values were changed outside this application")); }
            for (value, node) in spec.values.iter_mut().zip(data_fields) {
                let expected = match value.show_as { WorkbookPivotShowAs::None => "normal", WorkbookPivotShowAs::PercentOfTotal => "percentOfTotal", WorkbookPivotShowAs::PercentOfRow => "percentOfRow", WorkbookPivotShowAs::PercentOfColumn => "percentOfCol" };
                if node.attribute("showDataAs").unwrap_or("normal") != expected || node.attribute("subtotal").unwrap_or("sum") != subtotal_name(value.function).unwrap_or("sum") {
                    return Err(DltError::unsupported("pivot value calculation was changed outside this application"));
                }
                if !cache_fields.is_empty() && field_name(attr_usize(node, "fld", 0)) != value.field { return Err(DltError::unsupported("pivot value field was changed outside this application")); }
                if let Some(id) = node.attribute("numFmtId") { value.number_format = Some(crate::style::number_format_code(styles, id.parse().map_err(|e: std::num::ParseIntError| invalid(e.to_string()))?)?); }
            }
            return Ok(Parsed { name, cache_id, location_ref, header_rows, label_columns, page_rows, preserve_formatting, row_keys, spec, fields: cache_fields.iter().map(|(n, _)| n.clone()).collect(), items: items_of(root, cache_fields) });
        }
    }

    // Otherwise the standard elements.
    let rows: Vec<String> = root
        .children()
        .find(|n| n.has_tag_name((NS, "rowFields")))
        .map(|rf| rf.children().filter(|n| n.has_tag_name((NS, "field"))).filter_map(|n| n.attribute("x")?.parse::<i64>().ok()).filter(|x| *x >= 0).map(|x| field_name(x as usize)).collect())
        .unwrap_or_default();
    let columns: Vec<String> = root
        .children()
        .find(|n| n.has_tag_name((NS, "colFields")))
        .map(|cf| cf.children().filter(|n| n.has_tag_name((NS, "field"))).filter_map(|n| n.attribute("x")?.parse::<i64>().ok()).filter(|x| *x >= 0).map(|x| field_name(x as usize)).collect())
        .unwrap_or_default();
    let pages: Vec<WorkbookPivotPage> = root
        .children()
        .find(|n| n.has_tag_name((NS, "pageFields")))
        .map(|pf| {
            pf.children()
                .filter(|n| n.has_tag_name((NS, "pageField")))
                .map(|n| {
                    let fld = attr_usize(n, "fld", 0);
                    let item = n.attribute("item").and_then(|i| i.parse::<usize>().ok()).and_then(|i| {
                        let field_items = items_of(root, cache_fields);
                        field_items.get(fld).and_then(|(_, labels, _)| labels.get(i).cloned())
                    });
                    WorkbookPivotPage { field: field_name(fld), item }
                })
                .collect()
        })
        .unwrap_or_default();
    let values: Vec<WorkbookPivotValue> = root
        .children()
        .find(|n| n.has_tag_name((NS, "dataFields")))
        .map(|df| {
            df.children()
                .filter(|n| n.has_tag_name((NS, "dataField")))
                .map(|n| {
                    let function = match n.attribute("subtotal") {
                        None | Some("sum") => WorkbookPivotFunction::Sum,
                        Some("count") => WorkbookPivotFunction::Count,
                        Some("average") => WorkbookPivotFunction::Average,
                        Some("max") => WorkbookPivotFunction::Max,
                        Some("min") => WorkbookPivotFunction::Min,
                        Some("product") => WorkbookPivotFunction::Product,
                        Some("countNums") => WorkbookPivotFunction::CountNums,
                        Some("stdDev") => WorkbookPivotFunction::StdDev,
                        Some("stdDevP") => WorkbookPivotFunction::StdDevP,
                        Some("var") => WorkbookPivotFunction::Var,
                        Some("varP") => WorkbookPivotFunction::VarP,
                        Some(other) => return Err(DltError::unsupported(format!("unsupported pivot summary function {other}"))),
                    };
                    let show_as = match n.attribute("showDataAs") {
                        Some("percentOfTotal") => WorkbookPivotShowAs::PercentOfTotal,
                        Some("percentOfRow") => WorkbookPivotShowAs::PercentOfRow,
                        Some("percentOfCol") => WorkbookPivotShowAs::PercentOfColumn,
                        None | Some("normal") => WorkbookPivotShowAs::None,
                        Some(other) => return Err(DltError::unsupported(format!("unsupported pivot value calculation {other}"))),
                    };
                    Ok(WorkbookPivotValue {
                        field: field_name(attr_usize(n, "fld", 0)),
                        function,
                        name: n.attribute("name").map(str::to_owned),
                        number_format: n.attribute("numFmtId").map(|id| id.parse::<i32>().map_err(|e| invalid(e.to_string())).and_then(|id| crate::style::number_format_code(styles, id))).transpose()?,
                        show_as,
                    })
                })
                .collect::<DltResult<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let layout = if attr_bool(root, "compact", true) {
        WorkbookPivotLayout::Compact
    } else if attr_bool(root, "outline", true) {
        WorkbookPivotLayout::Outline
    } else {
        WorkbookPivotLayout::Tabular
    };
    let pivot_fields: Vec<Node> = root.children().find(|n| n.has_tag_name((NS, "pivotFields"))).map(|pf| pf.children().filter(|n| n.has_tag_name((NS, "pivotField"))).collect()).unwrap_or_default();
    let mut sorts = Vec::new();
    let mut filters = Vec::new();
    let mut subtotals_off = Vec::new();
    for (f, pf) in pivot_fields.iter().enumerate() {
        let field = field_name(f);
        if pf.attribute("sortType") == Some("descending") {
            sorts.push(WorkbookPivotSort { field: field.clone(), descending: true });
        } else if pf.attribute("sortType") == Some("ascending") {
            sorts.push(WorkbookPivotSort { field: field.clone(), descending: false });
        }
        if pf.attribute("defaultSubtotal") == Some("0") && pf.attribute("axis").is_some() {
            subtotals_off.push(field.clone());
        }
        let hidden: Vec<String> = pf
            .descendants()
            .filter(|n| n.has_tag_name((NS, "item")) && n.attribute("h") == Some("1"))
            .filter_map(|n| n.attribute("x").and_then(|x| x.parse::<usize>().ok()))
            .filter_map(|x| cache_fields.get(f).and_then(|(_, labels)| labels.get(x).cloned()))
            .collect();
        if !hidden.is_empty() {
            filters.push(WorkbookPivotFilter { field, hidden });
        }
    }
    let spec = WorkbookPivotSpec {
        rows,
        columns,
        pages,
        values,
        layout,
        row_grand_totals: attr_bool(root, "rowGrandTotals", true),
        column_grand_totals: attr_bool(root, "colGrandTotals", true),
        subtotals_off,
        filters,
        sorts,
        style: root.descendants().find(|n| n.has_tag_name((NS, "pivotTableStyleInfo"))).and_then(|n| n.attribute("name")).map(str::to_owned),
    };
    Ok(Parsed { name, cache_id, location_ref, header_rows, label_columns, page_rows, preserve_formatting, row_keys, spec, fields: cache_fields.iter().map(|(n, _)| n.clone()).collect(), items: items_of(root, cache_fields) })
}

/// Match the displayed item path, including repeated prefixes and the synthetic values field.
pub(super) fn data_offset(root: Node<'_, '_>, parsed: &Parsed, field: &str, filters: &[(String, String)]) -> Option<(usize, usize)> {
    let child = |name| root.children().find(|n| n.has_tag_name((NS, name)));
    let data = child("dataFields")?.children().filter(|n| n.has_tag_name((NS, "dataField"))).position(|n| {
        n.attribute("name").is_some_and(|v| v.eq_ignore_ascii_case(field))
            || parsed.fields.get(attr_usize(n, "fld", usize::MAX)).is_some_and(|v| v.eq_ignore_ascii_case(field))
    })?;
    let spec = &parsed.spec;
    if filters.iter().any(|(f, _)| !spec.rows.iter().chain(&spec.columns).any(|name| name.eq_ignore_ascii_case(f))) { return None; }
    let axis = |tag, fields: &[String], column: bool| {
        let wanted: Vec<_> = fields.iter().map(|field| filters.iter().find(|(f, _)| f.eq_ignore_ascii_case(field)).map(|(_, v)| v)).collect();
        let depth = wanted.iter().take_while(|v| v.is_some()).count();
        if wanted[depth..].iter().any(Option::is_some) { return None; }
        let mut positions = Vec::new();
        for (offset, item) in child(tag)?.children().filter(|n| n.has_tag_name((NS, "i"))).enumerate() {
            let repeat = attr_usize(item, "r", 0);
            if repeat > positions.len() { return None; }
            positions.truncate(repeat);
            positions.extend(item.children().filter(|n| n.has_tag_name((NS, "x"))).map(|n| attr_usize(n, "v", 0)));
            if column && attr_usize(item, "i", 0) != data { continue; }
            if fields.is_empty() { return Some(offset); }
            if item.attribute("t") == Some("grand") {
                if depth == 0 { return Some(offset); }
                continue;
            }
            if depth == 0 || positions.len().min(fields.len()) != depth { continue; }
            if (0..depth).all(|i| parsed.items.iter().find(|(f, _, _)| f == &fields[i])
                .and_then(|(_, labels, _)| labels.get(positions[i]))
                .is_some_and(|label| wanted[i].is_some_and(|v| v.eq_ignore_ascii_case(label)))) {
                return Some(offset);
            }
        }
        None
    };
    Some((parsed.header_rows.checked_add(axis("rowItems", &spec.rows, false)?)?,
          parsed.label_columns.checked_add(axis("colItems", &spec.columns, true)?)?))
}

/// Stable row identities use field names and item labels, rather than their changing row coordinates.
fn row_item_keys(root: Node, cache_fields: &[(String, Vec<String>)]) -> Vec<Option<String>> {
    let fields: Vec<usize> = root.children().find(|n| n.has_tag_name((NS, "rowFields"))).into_iter().flat_map(|n| n.children().filter(|n| n.has_tag_name((NS, "field")))).filter_map(|n| n.attribute("x")?.parse().ok()).collect();
    let items = items_of(root, cache_fields);
    let Some(rows) = root.children().find(|n| n.has_tag_name((NS, "rowItems"))) else { return Vec::new() };
    let mut previous = Vec::<usize>::new();
    rows.children().filter(|n| n.has_tag_name((NS, "i"))).map(|row| {
        let kind = row.attribute("t").unwrap_or("item");
        if kind == "grand" { return Some("grand".to_owned()); }
        let repeat = attr_usize(row, "r", 0);
        if repeat > previous.len() { return None; }
        let mut positions = previous[..repeat].to_vec();
        positions.extend(row.children().filter(|n| n.has_tag_name((NS, "x"))).map(|n| attr_usize(n, "v", 0)));
        let labels: Option<Vec<_>> = positions.iter().enumerate().map(|(level, &position)| {
            let field = *fields.get(level)?;
            Some((cache_fields.get(field)?.0.clone(), items.get(field)?.1.get(position)?.clone()))
        }).collect();
        previous = positions;
        labels.and_then(|labels| serde_json::to_string(&(kind, labels)).ok())
    }).collect()
}

/// The item labels of every field that has a `pivotField` with items: (field name, labels in display order, hidden labels).
fn items_of(root: Node, cache_fields: &[(String, Vec<String>)]) -> Vec<(String, Vec<String>, Vec<String>)> {
    let fields: Vec<Node> = root
        .children()
        .find(|n| n.has_tag_name((NS, "pivotFields")))
        .map(|pf| pf.children().filter(|n| n.has_tag_name((NS, "pivotField"))).collect())
        .unwrap_or_default();
    fields
        .iter()
        .enumerate()
        .map(|(f, pf)| {
            let (name, shared) = cache_fields.get(f).cloned().unwrap_or_default();
            let mut labels = Vec::new();
            let mut hidden = Vec::new();
            for item in pf.descendants().filter(|n| n.has_tag_name((NS, "item"))) {
                if let Some(x) = item.attribute("x").and_then(|x| x.parse::<usize>().ok()) {
                    let label = shared.get(x).cloned().unwrap_or_default();
                    if item.attribute("h") == Some("1") {
                        hidden.push(label.clone());
                    }
                    labels.push(label);
                }
            }
            (name, labels, hidden)
        })
        .collect()
}
