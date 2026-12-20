//! Pivot cache (X5-F): the snapshot of the source range a pivot table is computed from. Writes `pivotCacheDefinition` and
//! `pivotCacheRecords` the way Excel 16 does: text fields and axis fields keep shared items (records refer to them with `x`),
//! other numeric fields are stored inline (`n`). Reads the source from the calculation model and parses an existing definition.
use super::pivot_layout::{number_text, Key, Source};
use designllm_contracts::{DltError, DltResult};
use designllm_package::xml;
use ironcalc::base::{cell::CellValue, Model};
use roxmltree::Document;

pub(crate) const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(crate) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn invalid(message: impl Into<String>) -> DltError {
    DltError::invalid(format!("XLSX: {}", message.into()))
}

/// Reads the source range from the model (1-based bounds). The first row holds the field names.
pub(crate) fn read_source(model: &Model, sheet: u32, bounds: ((i32, i32), (i32, i32))) -> DltResult<Source> {
    let ((top, left), (bottom, right)) = bounds;
    if bottom <= top {
        return Err(invalid("pivot source needs a header row and at least one data row"));
    }
    let cell = |row: i32, column: i32| model.get_cell_value_by_index(sheet, row, column).map_err(invalid);
    let mut fields = Vec::new();
    for column in left..=right {
        let name = match cell(top, column)? {
            CellValue::String(text) => text,
            CellValue::Number(n) => number_text(n),
            CellValue::Boolean(b) => if b { "TRUE".into() } else { "FALSE".into() },
            CellValue::None => String::new(),
        };
        if name.trim().is_empty() {
            return Err(invalid("pivot source header cells must not be blank"));
        }
        if fields.contains(&name) {
            return Err(invalid(format!("pivot source header {name} is repeated")));
        }
        fields.push(name);
    }
    let mut records = Vec::new();
    for row in top + 1..=bottom {
        let mut record = Vec::with_capacity(fields.len());
        for column in left..=right {
            record.push(match cell(row, column)? {
                CellValue::None => Key::Blank,
                CellValue::String(text) if text.is_empty() => Key::Blank,
                CellValue::String(text) => Key::Text(text),
                CellValue::Number(n) => Key::Number(n),
                CellValue::Boolean(b) => Key::Bool(b),
            });
        }
        records.push(record);
    }
    Ok(Source { fields, records })
}

/// Whether a field keeps shared items: text, boolean and blank values always do, as do the axis fields.
fn keeps_shared(source: &Source, field: usize, axis: bool) -> bool {
    axis || source.records.iter().any(|r| !matches!(r[field], Key::Number(_)))
}

/// The shared items of every field (first-seen order), or None for a field stored inline.
pub(crate) fn shared_items(source: &Source, axis: &[bool]) -> Vec<Option<Vec<Key>>> {
    (0..source.fields.len())
        .map(|f| {
            if !keeps_shared(source, f, axis[f]) {
                return None;
            }
            let mut items: Vec<Key> = Vec::new();
            for record in &source.records {
                if !items.contains(&record[f]) {
                    items.push(record[f].clone());
                }
            }
            Some(items)
        })
        .collect()
}

/// The shared item position of a key (a key outside the list is not possible for a shared field).
pub(crate) fn shared_position(items: &[Key], key: &Key) -> usize {
    items.iter().position(|k| k == key).unwrap_or(0)
}

fn excel_serial_now() -> f64 {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    seconds / 86_400.0 + 25_569.0
}

/// The `sharedItems` element of a field and its `cacheField` attributes.
fn shared_items_xml(items: Option<&Vec<Key>>, numbers: &[f64], all_integers: bool) -> String {
    match items {
        None => {
            let (min, max) = (numbers.iter().copied().fold(f64::INFINITY, f64::min), numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max));
            let integer = if all_integers { r#" containsInteger="1""# } else { "" };
            let range = if numbers.is_empty() { String::new() } else { format!(r#" minValue="{min}" maxValue="{max}""#) };
            format!(r#"<sharedItems containsSemiMixedTypes="0" containsString="0" containsNumber="1"{integer}{range}/>"#)
        }
        Some(items) => {
            let has_text = items.iter().any(|k| matches!(k, Key::Text(_)));
            let has_number = items.iter().any(|k| matches!(k, Key::Number(_)));
            let has_bool = items.iter().any(|k| matches!(k, Key::Bool(_)));
            let has_blank = items.iter().any(|k| matches!(k, Key::Blank));
            let mut attrs = String::new();
            if has_blank {
                attrs.push_str(r#" containsBlank="1""#);
            }
            let kinds = usize::from(has_text) + usize::from(has_number) + usize::from(has_bool);
            if kinds > 1 {
                attrs.push_str(r#" containsMixedTypes="1""#);
                if has_number {
                    attrs.push_str(r#" containsNumber="1""#);
                }
                if has_text {
                    attrs.push_str(r#" containsString="1""#);
                }
                if has_bool {
                    attrs.push_str(r#" containsBool="1""#);
                }
            } else if has_bool && !has_text && !has_number {
                attrs.push_str(r#" containsBool="1""#);
            } else if has_number && !has_text && !has_bool {
                let numeric: Vec<f64> = items.iter().filter_map(|k| if let Key::Number(n) = k { Some(*n) } else { None }).collect();
                let min = numeric.iter().copied().fold(f64::INFINITY, f64::min);
                let max = numeric.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                attrs.push_str(r#" containsSemiMixedTypes="0" containsString="0" containsNumber="1""#);
                if numeric.iter().all(|n| n.fract() == 0.0) {
                    attrs.push_str(r#" containsInteger="1""#);
                }
                attrs.push_str(&format!(r#" minValue="{min}" maxValue="{max}""#));
            }
            // Text only writes no type flag (Excel reads a string list with `count` alone).
            let mut body = String::new();
            for key in items {
                body.push_str(&match key {
                    Key::Blank => "<m/>".to_owned(),
                    Key::Bool(b) => format!(r#"<b v="{}"/>"#, u8::from(*b)),
                    Key::Number(n) => format!(r#"<n v="{n}"/>"#),
                    Key::Text(t) => format!(r#"<s v="{}"/>"#, xml::escape_attr(t).unwrap_or_default()),
                });
            }
            format!(r#"<sharedItems{attrs} count="{}">{body}</sharedItems>"#, items.len())
        }
    }
}

/// The `pivotCacheDefinition` part of a source. `records_id` is the relationship id of the records part.
pub(crate) fn definition_xml(source: &Source, shared: &[Option<Vec<Key>>], sheet_name: &str, source_ref: &str, source_name: Option<&str>, records_id: &str) -> DltResult<String> {
    let mut fields = String::new();
    for (f, name) in source.fields.iter().enumerate() {
        let numbers: Vec<f64> = source.records.iter().filter_map(|r| if let Key::Number(n) = r[f] { Some(n) } else { None }).collect();
        let all_integers = numbers.iter().all(|n| n.fract() == 0.0);
        let items = shared[f].as_ref();
        fields.push_str(&format!(
            r#"<cacheField name="{}" numFmtId="0">{}</cacheField>"#,
            xml::escape_attr(name)?,
            shared_items_xml(items, &numbers, all_integers)
        ));
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<pivotCacheDefinition xmlns="{NS}" xmlns:r="{REL}" r:id="{records_id}" refreshedBy="DesignLLMTool" refreshedDate="{date}" createdVersion="6" refreshedVersion="6" minRefreshableVersion="3" recordCount="{count}"><cacheSource type="worksheet"><worksheetSource {source_attrs}/></cacheSource><cacheFields count="{n}">{fields}</cacheFields></pivotCacheDefinition>"#,
        date = excel_serial_now(),
        count = source.records.len(),
        source_attrs = match source_name { Some(name) => format!("name=\"{}\"", xml::escape_attr(name)?), None => format!("ref=\"{}\" sheet=\"{}\"", xml::escape_attr(source_ref)?, xml::escape_attr(sheet_name)?) },
        n = source.fields.len(),
    ))
}

/// The `pivotCacheRecords` part: one `r` per source record, with shared item positions or inline numbers.
pub(crate) fn records_xml(source: &Source, shared: &[Option<Vec<Key>>]) -> String {
    let mut body = String::new();
    for record in &source.records {
        body.push_str("<r>");
        for (f, key) in record.iter().enumerate() {
            match &shared[f] {
                Some(items) => body.push_str(&format!(r#"<x v="{}"/>"#, shared_position(items, key))),
                None => match key {
                    Key::Number(n) => body.push_str(&format!(r#"<n v="{n}"/>"#)),
                    _ => body.push_str("<m/>"),
                },
            }
        }
        body.push_str("</r>");
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<pivotCacheRecords xmlns="{NS}" xmlns:r="{REL}" count="{}">{body}</pivotCacheRecords>"#,
        source.records.len()
    )
}

/// The parsed `pivotCacheDefinition`: the source reference and, per field, the field name and its shared item labels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CacheMeta {
    pub(crate) source_sheet: String,
    pub(crate) source_ref: String,
    pub(crate) source_name: Option<String>,
    pub(crate) fields: Vec<(String, Vec<String>)>,
}

/// Parses a cache definition. Shared item labels follow the item types: `s` text, `n` number, `b` boolean, `m` blank.
pub(crate) fn parse_definition(bytes: &[u8]) -> DltResult<CacheMeta> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("pivot cache is not UTF-8"))?;
    let doc = Document::parse(text).map_err(|e| invalid(format!("pivot cache is not valid XML: {e}")))?;
    let root = doc.root_element();
    let source = root
        .descendants()
        .find(|n| n.has_tag_name((NS, "worksheetSource")))
        .ok_or_else(|| invalid("pivot cache has no worksheet source"))?;
    let mut fields = Vec::new();
    for field in root.descendants().filter(|n| n.has_tag_name((NS, "cacheField"))) {
        let name = field.attribute("name").unwrap_or_default().to_owned();
        let shared = field
            .children()
            .find(|n| n.has_tag_name((NS, "sharedItems")))
            .map(|items| {
                items
                    .children()
                    .filter(|n| n.is_element())
                    .map(|item| match item.tag_name().name() {
                        "s" => item.attribute("v").unwrap_or_default().to_owned(),
                        "n" => item.attribute("v").unwrap_or_default().to_owned(),
                        "b" => if item.attribute("v") == Some("1") { "TRUE".into() } else { "FALSE".into() },
                        _ => super::pivot_layout::BLANK_LABEL.into(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        fields.push((name, shared));
    }
    Ok(CacheMeta {
        source_sheet: source.attribute("sheet").unwrap_or_default().to_owned(),
        source_ref: source.attribute("ref").unwrap_or_default().to_owned(),
        source_name: source.attribute("name").map(str::to_owned),
        fields,
    })
}
