//! Data > Subtotals (Excel 16). A run of equal values in the group column (case ignored) gets a summary row after it, labelled
//! "<first value> <label>" with one SUBTOTAL formula per summarised column; a grand total row goes below the data.
//! A blank group cell forms no group and gets no summary row, but it still ends the run before it.
//! Outline levels as Excel writes them: detail rows 2, summary rows and blank-group rows 1, the grand total 1 only when the data ends in a blank-group row.
use super::*;
use designllm_contracts::SubtotalFunction;
use ironcalc::base::cell::CellValue;
use std::collections::BTreeSet;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

type Bounds = ((i32, i32), (i32, i32));

/// Excel 16 labels: the summary label after a group value, and the grand total label (captured from Subtotal through COM).
fn labels(function: SubtotalFunction) -> (&'static str, &'static str) {
    match function {
        SubtotalFunction::Average => ("평균", "전체 평균"),
        SubtotalFunction::Count | SubtotalFunction::CountNumbers => ("개수", "전체 개수"),
        SubtotalFunction::Max => ("최대", "전체 최대값"),
        SubtotalFunction::Min => ("최소", "전체 최소값"),
        SubtotalFunction::Product => ("곱", "전체 곱"),
        SubtotalFunction::StdDev => ("표본 표준 편차", "전체 표본 표준 편차"),
        SubtotalFunction::StdDevP => ("표준 편차", "전체 표준 편차"),
        SubtotalFunction::Sum => ("요약", "총합계"),
        SubtotalFunction::Var => ("표본 분산", "전체 표본 분산"),
        SubtotalFunction::VarP => ("분산", "전체 분산"),
    }
}

/// The text a group cell shows; blank cells have none.
fn group_text(value: &CellValue) -> Option<String> {
    match value {
        CellValue::None => None,
        CellValue::String(text) if text.is_empty() => None,
        CellValue::String(text) => Some(text.clone()),
        CellValue::Number(number) => Some(number.to_string()),
        CellValue::Boolean(flag) => Some(if *flag { "TRUE" } else { "FALSE" }.to_string()),
    }
}

/// One stretch of the data rows (one-based, inclusive): a run of one group value, or a single blank group row.
enum Segment {
    Group { first: i32, last: i32, text: String },
    Blank(i32),
}

/// Where a segment ends up after the summary rows are inserted.
enum Placed {
    Group { details: (i32, i32), summary: i32, text: String },
    Blank(i32),
}

pub(super) fn apply(pkg: &mut Package, (part, sheet_index): (&str, usize), range: Bounds, group_column: i32, function: SubtotalFunction, columns: &[i32], header: bool) -> DltResult<BTreeSet<String>> {
    let ((first_row, left), (last_row, right)) = range;
    if columns.is_empty() { return Err(invalid("choose at least one column to subtotal")); }
    if !(left..=right).contains(&group_column) || columns.iter().any(|column| !(left..=right).contains(column)) {
        return Err(invalid("subtotal columns must be within the range"));
    }
    let top = first_row + i32::from(header);
    if top > last_row { return Ok(BTreeSet::new()); }
    {
        let bytes = pkg.part(part)?;
        let doc = sheet::document(bytes)?;
        let root = doc.root_element();
        if sheet::child(root, "sheetProtection").is_some() { return Err(DltError::unsupported("worksheet is protected")); }
        for row in root.descendants().filter(|n| n.has_tag_name((NS, "row"))) {
            let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
            if (top..=last_row).contains(&index) && row.attribute("outlineLevel").is_some() {
                return Err(DltError::unsupported("subtotals over rows that already have an outline (old subtotals or groups) are not supported"));
            }
        }
        for merge in root.descendants().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
            let ((r1, c1), (r2, c2)) = sheet::bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?)?;
            if r1 <= last_row && r2 >= top && c1 <= right && c2 >= left {
                return Err(DltError::unsupported("subtotals over merged cells are not supported"));
            }
        }
    }
    let sheet_id = sheet_index as u32;
    let model = read_model(&pkg.encode()?)?;
    let mut segments: Vec<Segment> = Vec::new();
    for row in top..=last_row {
        let value = model.get_cell_value_by_index(sheet_id, row, group_column).map_err(invalid)?;
        match group_text(&value) {
            None => segments.push(Segment::Blank(row)),
            Some(text) => {
                if let Some(Segment::Group { last, text: current, .. }) = segments.last_mut() {
                    if *last == row - 1 && current.to_lowercase() == text.to_lowercase() {
                        *last = row;
                        continue;
                    }
                }
                segments.push(Segment::Group { first: row, last: row, text });
            }
        }
    }

    // Final positions: each summary row pushes the rows below it down by one.
    let mut shift = 0;
    let mut placed = Vec::new();
    let mut last_detail_shift = 0;
    for segment in &segments {
        match segment {
            Segment::Group { first, last, text } => {
                last_detail_shift = shift;
                placed.push(Placed::Group { details: (first + shift, last + shift), summary: last + shift + 1, text: text.clone() });
                shift += 1;
            }
            Segment::Blank(row) => {
                last_detail_shift = shift;
                placed.push(Placed::Blank(row + shift));
            }
        }
    }
    let grand_row = last_row + shift + 1;
    let grand_end = last_row + last_detail_shift;

    // Insert bottom-up in the original numbering: the grand total first, then one summary row after each group, last group first.
    let mut changed = BTreeSet::new();
    changed.extend(structural::apply(pkg, sheet_index, refshift::Axis::Row, last_row as u32, 1, true)?);
    for segment in segments.iter().rev() {
        if let Segment::Group { last, .. } = segment {
            changed.extend(structural::apply(pkg, sheet_index, refshift::Axis::Row, *last as u32, 1, true)?);
        }
    }

    let (summary_label, grand_label) = labels(function);
    let code = function.code();
    let mut deepest = 0u8;
    for item in &placed {
        match item {
            Placed::Group { details: (first, last), summary, text } => {
                write_text(pkg, part, *summary, group_column, &format!("{text} {summary_label}"))?;
                for column in columns {
                    let letter = number_to_column(*column).ok_or_else(|| invalid("invalid column"))?;
                    write_text(pkg, part, *summary, *column, &format!("=SUBTOTAL({code},{letter}{first}:{letter}{last})"))?;
                }
                for row in *first..=*last {
                    outline::set_row_level(pkg, part, row, Some(2))?;
                }
                outline::set_row_level(pkg, part, *summary, Some(1))?;
                deepest = 2;
            }
            Placed::Blank(row) => {
                outline::set_row_level(pkg, part, *row, Some(1))?;
                deepest = deepest.max(1);
            }
        }
    }
    write_text(pkg, part, grand_row, group_column, grand_label)?;
    for column in columns {
        let letter = number_to_column(*column).ok_or_else(|| invalid("invalid column"))?;
        write_text(pkg, part, grand_row, *column, &format!("=SUBTOTAL({code},{letter}{top}:{letter}{grand_end})"))?;
    }
    // Excel 16: the grand total is at level 1 when the data ends in a blank group row, and unoutlined after a summary row.
    if matches!(segments.last(), Some(Segment::Blank(_))) {
        outline::set_row_level(pkg, part, grand_row, Some(1))?;
    }
    outline::set_deepest_row_level(pkg, part, deepest)?;
    changed.insert(format!("{}!{first_row}:{grand_row}", sheet_index + 1));
    Ok(changed)
}

/// Writes one typed cell (text, or a formula when the text starts with `=`) through the same path as a grid entry.
fn write_text(pkg: &mut Package, part: &str, row: i32, column: i32, text: &str) -> DltResult<()> {
    let letter = number_to_column(column).ok_or_else(|| invalid("invalid column"))?;
    let address = format!("{letter}{row}");
    let updated = sheet::set_cell(pkg, part, &address, row, column, text)?;
    pkg.set_part(part, updated)
}
