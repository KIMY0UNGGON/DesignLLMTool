use super::byte_functions::Units;
// DOLLAR, FIXED, NUMBERVALUE, PROPER, REPLACE, ARRAYTOTEXT

use crate::{
    calc_result::CalcResult,
    cast::array_node_to_string,
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    model::Model,
};

use super::common::{broadcast_text, position_text};
use crate::number_format::to_precision;

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result.chars().rev().collect()
}

/// Formats a non-negative f64 with the given decimal places and optional thousands separator.
/// Returns the formatted string without sign.
fn format_abs(abs_value: f64, decimals: i32, use_thousands: bool) -> String {
    if decimals >= 0 {
        let factor = 10f64.powi(decimals);
        let rounded = to_precision(abs_value * factor, 15).round() / factor;
        let int_part = rounded.floor() as u64;
        let int_str = if use_thousands {
            format_thousands(int_part)
        } else {
            int_part.to_string()
        };
        if decimals == 0 {
            int_str
        } else {
            let frac = rounded - rounded.floor();
            let frac_digits = (frac * factor).round() as u64;
            format!(
                "{}.{:0>width$}",
                int_str,
                frac_digits,
                width = decimals as usize
            )
        }
    } else {
        // Negative decimals: round to 10^(-decimals) places
        let factor = 10f64.powi(-decimals);
        let rounded = ((abs_value / factor).round() * factor) as u64;
        if use_thousands {
            format_thousands(rounded)
        } else {
            rounded.to_string()
        }
    }
}

impl<'a> Model<'a> {
    /// DOLLAR(number, [decimals]) — Formats a number as a dollar currency string.
    /// Negative numbers use parentheses: ($1,234.57)
    pub(crate) fn fn_dollar(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.is_empty() || args.len() > 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let value = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let decimals = if args.len() == 2 {
            match self.get_number(&args[1], cell) {
                Ok(f) if (-308.0..=127.0).contains(&f) => f as i32,
                Ok(_) => {
                    return CalcResult::new_error(
                        Error::VALUE,
                        cell,
                        "Decimal places out of bounds".into(),
                    )
                }
                Err(e) => return e,
            }
        } else {
            2
        };
        let formatted = format_abs(value.abs(), decimals, true);
        let result = if value < 0.0 {
            format!("(${})", formatted)
        } else {
            format!("${}", formatted)
        };
        CalcResult::String(result)
    }

    /// FIXED(number, [decimals], [no_commas]) — Formats a number as text with fixed decimal places.
    pub(crate) fn fn_fixed(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.is_empty() || args.len() > 3 {
            return CalcResult::new_args_number_error(cell);
        }
        let value = match self.get_number(&args[0], cell) {
            Ok(f) => f,
            Err(e) => return e,
        };
        let decimals = if args.len() >= 2 && !matches!(args[1], Node::EmptyArgKind) {
            match self.get_number(&args[1], cell) {
                Ok(f) if (-308.0..=127.0).contains(&f) => f as i32,
                Ok(_) => {
                    return CalcResult::new_error(
                        Error::VALUE,
                        cell,
                        "Decimal places out of bounds".into(),
                    )
                }
                Err(e) => return e,
            }
        } else {
            2
        };
        let no_commas = if args.len() == 3 {
            match self.get_boolean(&args[2], cell) {
                Ok(b) => b,
                Err(e) => return e,
            }
        } else {
            false
        };
        let use_thousands = !no_commas;
        let formatted = format_abs(value.abs(), decimals, use_thousands);
        let result = if value < 0.0 && formatted.contains(|c: char| matches!(c, '1'..='9')) {
            format!("-{}", formatted)
        } else {
            formatted
        };
        CalcResult::String(result)
    }

    /// NUMBERVALUE(text, [decimal_separator], [group_separator])
    /// Converts text to a number using the given separators.
    pub(crate) fn fn_numbervalue(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.is_empty() || args.len() > 3 {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.get_string(&args[0], cell) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let mut separators = ['.', ','];
        for (index, arg) in args.iter().skip(1).enumerate() {
            match self.get_string(arg, cell) {
                Ok(s) => match s.chars().next() {
                    Some(ch) => separators[index] = ch,
                    None => {
                        return CalcResult::new_error(Error::VALUE, cell, "Empty separator".into())
                    }
                },
                Err(e) => return e,
            }
        }
        if args.len() == 2 && separators[0] == ',' {
            separators[1] = '.';
        }
        let [decimal, group] = separators;
        if decimal == group && args.len() == 3 {
            return CalcResult::new_error(Error::VALUE, cell, "Identical separators".into());
        }
        if text.is_empty() {
            return CalcResult::Number(0.0);
        }
        let mut cleaned = String::new();
        let mut fraction = false;
        for ch in text.chars().filter(|c| *c != ' ') {
            if ch == decimal {
                if fraction {
                    return CalcResult::new_error(
                        Error::VALUE,
                        cell,
                        "Repeated decimal separator".into(),
                    );
                }
                fraction = true;
                cleaned.push('.');
            } else if ch == group {
                if fraction {
                    return CalcResult::new_error(Error::VALUE, cell, "Group after decimal".into());
                }
            } else {
                cleaned.push(ch);
            }
        }
        match self.excel_value(&cleaned) {
            Some(v) => CalcResult::Number(v),
            None => CalcResult::new_error(Error::VALUE, cell, "Cannot parse number".into()),
        }
    }

    /// PROPER(text) — Converts text to title case (first letter of each word uppercase).
    pub(crate) fn fn_proper(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.apply_text_unary(args, cell, proper_case)
    }

    /// REPLACE(old_text, start_num, num_chars, new_text)
    /// Replaces num_chars characters starting at start_num (1-indexed) with new_text.
    /// If any of the arguments is an array it works element by element.
    pub(crate) fn fn_replace(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.replace_text(args, cell, Units::Utf16)
    }
    pub(super) fn replace_text(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        units: Units,
    ) -> CalcResult {
        if args.len() != 4 {
            return CalcResult::new_args_number_error(cell);
        }
        let old_text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let start_num = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let num_chars = match self.text_arg(&args[2], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let new_text = match self.text_arg(&args[3], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        broadcast_text(
            cell,
            &[&old_text, &start_num, &num_chars, &new_text],
            |i, j| {
                replace_element(
                    old_text.elem(i, j),
                    self.text_number(start_num.elem(i, j)),
                    self.text_number(num_chars.elem(i, j)),
                    new_text.elem(i, j),
                    units,
                )
            },
        )
    }
}

/// Computes a single REPLACE result from one element of each argument.
fn replace_element(
    old_text: &ArrayNode,
    start_num: Result<f64, Error>,
    num_chars: Result<f64, Error>,
    new_text: &ArrayNode,
    units: Units,
) -> Result<ArrayNode, Error> {
    let old_text = position_text(old_text)?;
    let start_num = start_num?.floor();
    if start_num < 1.0 {
        return Err(Error::VALUE);
    }
    let num_chars = num_chars?.floor();
    if num_chars < 0.0 {
        return Err(Error::VALUE);
    }
    let new_text = array_node_to_string(new_text)?;

    if num_chars > i32::MAX as f64 {
        return Err(Error::VALUE);
    }
    let start = start_num as usize - 1;
    let mut result = units.slice(&old_text, 0, start);
    result.push_str(&new_text);
    result.push_str(&units.slice(
        &old_text,
        start.saturating_add(num_chars as usize),
        usize::MAX,
    ));
    Ok(ArrayNode::String(result))
}

fn proper_case(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut capitalize_next = true;
    for c in super::byte_functions::control_units(s).chars() {
        if super::byte_functions::xml_control(c) {
            result.push(c);
            capitalize_next = true;
        } else if c.is_alphabetic() {
            if capitalize_next {
                result.extend(c.to_uppercase());
                capitalize_next = false;
            } else {
                result.extend(c.to_lowercase());
            }
        } else {
            result.push(c);
            capitalize_next = true;
        }
    }
    result
}
