//! Manual hiding of rows and columns (Excel's Hide and Unhide). A hidden row is `hidden="1"` on its `row` element. A hidden
//! column is `hidden="1"` on a `col` element with `width="0"`, as Excel writes it; showing it again restores the default width.
//! Each change splices the element in place and keeps its other attributes.
use super::*;
use crate::sheet::{child, document, normal_width_padding};
use designllm_package::xml::{self, Splice};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// Hides or shows `count` rows from the zero-based `row` (row 0 is sheet row 1).
pub(super) fn set_rows_hidden(pkg: &mut Package, part: &str, row: u32, count: u32, hidden: bool) -> DltResult<()> {
    if count == 0 { return Ok(()); }
    let first = row.checked_add(1).filter(|v| *v <= 1_048_576).ok_or_else(|| invalid("invalid row"))?;
    let last = row.checked_add(count).filter(|v| *v <= 1_048_576).ok_or_else(|| invalid("invalid row count"))?;
    for index in first..=last {
        set_row(pkg, part, index, hidden)?;
    }
    Ok(())
}

/// Hides or shows `count` columns from the zero-based `column` (A is 0).
pub(super) fn set_columns_hidden(pkg: &mut Package, part: &str, column: u32, count: u32, hidden: bool) -> DltResult<()> {
    if count == 0 { return Ok(()); }
    let first = column.checked_add(1).filter(|v| *v <= 16_384).ok_or_else(|| invalid("invalid column"))?;
    let last = column.checked_add(count).filter(|v| *v <= 16_384).ok_or_else(|| invalid("invalid column count"))?;
    for index in first..=last {
        set_column(pkg, part, index, hidden)?;
    }
    Ok(())
}

fn is_on(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

fn set_row(pkg: &mut Package, part: &str, index: u32, hidden: bool) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = document(&bytes)?;
    let root = doc.root_element();
    if !crate::protect::allows(root, "formatRows") { return Err(DltError::unsupported("worksheet is protected")); }
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut before = None;
    let mut found = None;
    for n in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let r: u32 = n.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if r == index {
            found = Some((n.range(), is_on(n.attribute("hidden"))));
            break;
        }
        if r > index {
            before = Some(n.range().start);
            break;
        }
    }
    let splice = match found {
        Some((range, was_hidden)) => {
            if was_hidden == hidden { return Ok(()); }
            if hidden {
                let original = &bytes[range.clone()];
                let updated = xml::apply(original, vec![xml::set_attribute(original, &(0..original.len()), "hidden", "1")?])?;
                Splice { range, replacement: updated }
            } else {
                match crate::filter::remove_attribute(&bytes, &range, "hidden")? {
                    Some(splice) => splice,
                    None => return Ok(()),
                }
            }
        }
        None if hidden => xml::insert_child(&bytes, &data.range(), before, &format!(r#"<row xmlns="{NS}" r="{index}" hidden="1"/>"#))?,
        None => return Ok(()),
    };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}

fn set_column(pkg: &mut Package, part: &str, index: u32, hidden: bool) -> DltResult<()> {
    let padding = normal_width_padding(pkg);
    let default_width = ((8.43 + padding) * 256.0).trunc() / 256.0;
    let bytes = pkg.part(part)?.to_vec();
    let doc = document(&bytes)?;
    let root = doc.root_element();
    if !crate::protect::allows(root, "formatColumns") { return Err(DltError::unsupported("worksheet is protected")); }
    let Some(cols) = child(root, "cols") else {
        if !hidden { return Ok(()); }
        let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
        let fragment = format!(r#"<cols xmlns="{NS}"><col min="{index}" max="{index}" width="0" hidden="1" customWidth="1"/></cols>"#);
        let splice = xml::insert_child(&bytes, &root.range(), Some(data.range().start), &fragment)?;
        return pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?);
    };
    let mut before = None;
    let mut found = None;
    for n in cols.children().filter(|n| n.has_tag_name((NS, "col"))) {
        let min: u32 = n.attribute("min").ok_or_else(|| invalid("missing column min"))?.parse().map_err(invalid)?;
        let max: u32 = n.attribute("max").ok_or_else(|| invalid("missing column max"))?.parse().map_err(invalid)?;
        if min == 0 || max < min || max > 16_384 { return Err(invalid("invalid column range")); }
        if (min..=max).contains(&index) {
            found = Some((n.range(), min, max, is_on(n.attribute("hidden"))));
            break;
        }
        if min > index {
            before = Some(n.range().start);
            break;
        }
    }
    let splice = match found {
        Some((range, min, max, was_hidden)) => {
            if was_hidden == hidden { return Ok(()); }
            let original = bytes[range.clone()].to_vec();
            // One `col` element per run: the run before, the column itself, and the run after keep the other attributes.
            let piece = |a: u32, b: u32, changed: bool| -> DltResult<Vec<u8>> {
                let mut x = original.clone();
                for (name, value) in [("min", a.to_string()), ("max", b.to_string())] {
                    let edit = xml::set_attribute(&x, &(0..x.len()), name, &value)?;
                    x = xml::apply(&x, vec![edit])?;
                }
                if !changed { return Ok(x); }
                if hidden {
                    for (name, value) in [("width", "0"), ("hidden", "1"), ("customWidth", "1")] {
                        let edit = xml::set_attribute(&x, &(0..x.len()), name, value)?;
                        x = xml::apply(&x, vec![edit])?;
                    }
                } else {
                    if let Some(edit) = crate::filter::remove_attribute(&x, &(0..x.len()), "hidden")? { x = xml::apply(&x, vec![edit])?; }
                    let edit = xml::set_attribute(&x, &(0..x.len()), "width", &default_width.to_string())?;
                    x = xml::apply(&x, vec![edit])?;
                }
                Ok(x)
            };
            let mut replacement = Vec::new();
            if min < index { replacement.extend(piece(min, index - 1, false)?); }
            replacement.extend(piece(index, index, true)?);
            if index < max { replacement.extend(piece(index + 1, max, false)?); }
            Splice { range, replacement }
        }
        None if hidden => xml::insert_child(&bytes, &cols.range(), before, &format!(r#"<col xmlns="{NS}" min="{index}" max="{index}" width="0" hidden="1" customWidth="1"/>"#))?,
        None => return Ok(()),
    };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}
