//! Data > Text to Columns (Excel 16). The first column of the range is split row by row. The parts go into the cells to its
//! right, overwriting them. A part whose column format is Skip is left out, and the parts after it move one column left. Each
//! part takes the data format of its column: General, Text, or a date order. The value it stores and the number format of its
//! cell follow Excel (see text_values). An empty part leaves its cell empty; only text cells are split.
use super::*;
use super::text_values::{self, Order, Stored};
use designllm_contracts::text_to_columns::{parts, TextColumnFormat};
use designllm_contracts::TextSplit;
use ironcalc::base::cell::CellValue;
use std::collections::BTreeSet;

type Bounds = ((i32, i32), (i32, i32));

/// The date order of a column format. General, Text and Skip have none.
fn order_of(format: TextColumnFormat) -> Option<Order> {
    match format {
        TextColumnFormat::Mdy => Some(Order::Mdy),
        TextColumnFormat::Dmy => Some(Order::Dmy),
        TextColumnFormat::Ymd => Some(Order::Ymd),
        TextColumnFormat::Ydm => Some(Order::Ydm),
        TextColumnFormat::Myd => Some(Order::Myd),
        TextColumnFormat::Dym => Some(Order::Dym),
        TextColumnFormat::General | TextColumnFormat::Text | TextColumnFormat::Skip => None,
    }
}

/// The cell input that stores `stored`, and the number format Excel gives the cell (None is General). A text is entered
/// with a leading apostrophe, so it stays text whatever it looks like.
fn written(stored: &Stored) -> (String, Option<&'static str>) {
    match stored {
        Stored::Text(text) if text.is_empty() => (String::new(), None),
        Stored::Text(text) => (format!("'{text}"), None),
        Stored::Bool(value) => (if *value { "TRUE" } else { "FALSE" }.to_owned(), None),
        Stored::Number { value, format } => (value.to_string(), *format),
        Stored::Date { serial, format } => (serial.to_string(), Some(*format)),
    }
}

pub(super) fn apply(
    pkg: &mut Package,
    part: &str,
    sheet_index: usize,
    bounds: Bounds,
    split: &TextSplit,
    columns: &[TextColumnFormat],
) -> DltResult<BTreeSet<String>> {
    if let TextSplit::Fixed { breaks } = split {
        if breaks.iter().any(|b| *b == 0) {
            return Err(invalid("a fixed-width break must be after at least one character"));
        }
    }
    let ((top, left), (bottom, _)) = bounds;
    let sheet_id = sheet_index as u32;
    let model = read_model(&pkg.encode()?)?;
    let mut jobs: Vec<(i32, Vec<(TextColumnFormat, String)>)> = Vec::new();
    for row in top..=bottom {
        if let CellValue::String(text) = model.get_cell_value_by_index(sheet_id, row, left).map_err(invalid)? {
            if !text.is_empty() {
                let placed = parts(&text, split)
                    .into_iter()
                    .enumerate()
                    .map(|(index, piece)| (columns.get(index).copied().unwrap_or_default(), piece))
                    .filter(|(format, _)| *format != TextColumnFormat::Skip)
                    .collect();
                jobs.push((row, placed));
            }
        }
    }
    let widest = jobs.iter().map(|(_, values)| values.len()).max().unwrap_or(0);
    let year = text_values::current_year();
    let date_offset = sheet::date_system_offset(pkg)?;
    let short_date = ironcalc::base::number_format::get_num_fmt(14, &[]);
    let mut changed = BTreeSet::new();
    for (row, values) in jobs {
        for (offset, (format, piece)) in values.into_iter().enumerate() {
            let column = left + offset as i32;
            let letter = number_to_column(column).ok_or_else(|| invalid("invalid column"))?;
            let mut stored = match format {
                TextColumnFormat::Text => Stored::Text(piece),
                _ => text_values::stored(&piece, order_of(format), year),
            };
            if let Stored::Date { serial, .. } = &mut stored {
                *serial -= date_offset;
            }
            let (input, number_format) = written(&stored);
            // Excel stores the locale-dependent short date as built-in 14.
            let number_format = number_format.map(|code| if code == text_values::DATE { short_date.as_str() } else { code });
            let number_format = if format == TextColumnFormat::Text { Some("@") } else { number_format.or(Some("General")) };
            let updated = sheet::set_cell(pkg, part, &format!("{letter}{row}"), row, column, &input)?;
            pkg.set_part(part, updated)?;
            style::format(pkg, part, ((row, column), (row, column)), number_format, None)?;
        }
    }
    if widest > 0 {
        let last = number_to_column(left + widest as i32 - 1).ok_or_else(|| invalid("invalid column"))?;
        let first = number_to_column(left).ok_or_else(|| invalid("invalid column"))?;
        changed.insert(format!("{}!{first}{top}:{last}{bottom}", sheet_index + 1));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_general_part_that_is_text_is_stored_as_text_with_an_apostrophe() {
        assert_eq!(written(&Stored::Text("abc".into())), ("'abc".to_owned(), None));
        assert_eq!(written(&Stored::Text(String::new())), (String::new(), None));
    }

    #[test]
    fn numbers_bools_and_dates_are_stored_as_their_values_with_their_formats() {
        assert_eq!(written(&Stored::Bool(true)), ("TRUE".to_owned(), None));
        assert_eq!(written(&Stored::Number { value: 1234.0, format: Some("#,##0") }), ("1234".to_owned(), Some("#,##0")));
        assert_eq!(written(&Stored::Date { serial: 46360.0, format: "yyyy-mm-dd" }), ("46360".to_owned(), Some("yyyy-mm-dd")));
    }
}
