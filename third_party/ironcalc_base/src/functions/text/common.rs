use super::byte_functions::Units;
use crate::{
    arithmetic::bcast_idx,
    calc_result::CalcResult,
    cast::{array_node_to_string, calc_result_to_array_node},
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    formatter::format::{format_number_with_date_offset, parse_formatted_number},
    functions::{
        text::util::{substitute, text_after, text_before, Case},
        util::from_wildcard_to_regex,
    },
    model::Model,
    number_format::to_precision,
};
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
use regex_lite as regex;

/// An argument of a text function that works element by element (LEFT, MID,
/// EXACT, FIND, ...): a single scalar value or a 2-D array of values.
/// When any argument is an array (e.g. a SEQUENCE or a multi-cell range) the
/// scalar arguments are broadcast across it and the result is an array.
pub(super) enum TextArg {
    Scalar(ArrayNode),
    Array(Vec<Vec<ArrayNode>>),
    /// An argument that is an error. It is broadcast like any other scalar, so
    /// that next to an array it gives an array of errors. The error is kept
    /// twice: as the element to broadcast and as it was, to be returned whole
    /// when no argument is an array.
    Error(ArrayNode, CalcResult),
}

/// What an array has beyond its end, when it is used next to a longer one.
static MISSING: ArrayNode = ArrayNode::Error(Error::NA);

impl TextArg {
    /// The (rows, columns) shape of this argument.
    pub(super) fn dims(&self) -> (usize, usize) {
        match self {
            TextArg::Scalar(_) | TextArg::Error(..) => (1, 1),
            TextArg::Array(a) => (a.len(), a.first().map(|r| r.len()).unwrap_or(0)),
        }
    }

    /// Returns the element at (`i`, `j`), broadcasting scalars and length-1 dimensions.
    ///
    /// Where the array is too short for that position the element is `#N/A`,
    /// as in Excel. It is an error like any other: if an earlier argument of
    /// the function is an error too, that one comes first.
    pub(super) fn elem(&self, i: usize, j: usize) -> &ArrayNode {
        match self {
            TextArg::Scalar(n) | TextArg::Error(n, _) => n,
            TextArg::Array(a) => bcast_idx(a.len(), i)
                .and_then(|ri| a.get(ri))
                .and_then(|row| bcast_idx(row.len(), j).and_then(|cj| row.get(cj)))
                .unwrap_or(&MISSING),
        }
    }
}

// The fourth format section is for text, including logical values.
fn text_section(code: &str, value: &str, korean: bool) -> Option<Result<String, Error>> {
    let mut quoted = false;
    let mut sections = 0;
    let mut result = String::new();
    let mut chars = code.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            ';' if !quoted => sections += 1,
            '\\' if !quoted && !korean => {
                let escaped = chars.next()?;
                if sections == 3 {
                    result.push(escaped);
                }
            }
            _ if sections < 3 => continue,
            _ if sections > 3 => return Some(Err(Error::VALUE)),
            _ if quoted => result.push(ch),
            '@' => result.push_str(value),
            '\\' if korean => result.push('₩'),
            _ if ch.is_ascii_alphabetic() => return Some(Err(Error::VALUE)),
            _ => result.push(ch),
        }
        if result.len() > 4 * 32767 {
            return Some(Err(Error::VALUE));
        }
    }
    if sections < 3 {
        return None;
    }
    Some(
        if quoted || sections > 3 || result.encode_utf16().count() > 32767 {
            Err(Error::VALUE)
        } else {
            Ok(result)
        },
    )
}

pub(super) fn position_text(node: &ArrayNode) -> Result<String, Error> {
    let text = array_node_to_string(node)?;
    if text.contains("_x00") {
        Ok(super::byte_functions::control_units(&text))
    } else {
        Ok(text)
    }
}

// Map each half of a surrogate pair to one regex character. This lets
// SEARCH("?B", "A😃B") start at the low surrogate without slicing UTF-8.
fn search_units(text: &str) -> String {
    text.encode_utf16()
        .filter_map(|u| char::from_u32(u as u32).or_else(|| char::from_u32(0x10000 + u as u32)))
        .collect()
}

fn find_element(
    find_text: &ArrayNode,
    within_text: &ArrayNode,
    start_num: Result<f64, Error>,
    is_search: bool,
    units: Units,
) -> Result<ArrayNode, Error> {
    let needle = position_text(find_text)?;
    let text = position_text(within_text)?;
    let start = (start_num? as usize).checked_sub(1).ok_or(Error::VALUE)?;
    if needle.is_empty() && start <= units.len(&text) {
        return Ok(ArrayNode::Number((start + 1) as f64));
    }
    let text = search_units(&text);
    let needle = search_units(&needle);
    let width = |ch: char| {
        if ch.len_utf16() == 2 {
            1
        } else {
            units.width(ch)
        }
    };
    let mut pos = 0;
    for (index, ch) in text.char_indices() {
        if pos >= start {
            let tail = &text[index..];
            let hit = if is_search {
                from_wildcard_to_regex(&needle, false)
                    .ok()
                    .and_then(|r| regex::Regex::new(&format!("(?is){}", r.as_str())).ok())
                    .and_then(|re| re.find(tail).map(|m| m.start()))
            } else {
                tail.find(&needle)
            }
            .ok_or(Error::VALUE)?;
            pos += tail[..hit].chars().map(width).sum::<usize>();
            return Ok(ArrayNode::Number((pos + 1) as f64));
        }
        pos += width(ch);
    }
    Err(Error::VALUE)
}

/// Computes a single REPT result from one element of each argument.
fn rept_element(text: &ArrayNode, number_times: Result<f64, Error>) -> Result<ArrayNode, Error> {
    let text = array_node_to_string(text)?;
    let number_times = number_times?.floor();
    // We normally don't follow Excel's sometimes archaic size's restrictions
    // But this might be a security issue
    if number_times < 0.0 || text.len() as f64 * number_times > 32767.0 {
        return Err(Error::VALUE);
    }
    Ok(ArrayNode::String(text.repeat(number_times as usize)))
}

/// Computes a single SUBSTITUTE result from one element of each argument.
/// Without an `instance_num` every instance is replaced.
fn substitute_element(
    text: &ArrayNode,
    old_text: &ArrayNode,
    new_text: &ArrayNode,
    instance_num: Option<Result<f64, Error>>,
) -> Result<ArrayNode, Error> {
    let text = array_node_to_string(text)?;
    let old_text = array_node_to_string(old_text)?;
    let new_text = array_node_to_string(new_text)?;
    let instance_num = match instance_num {
        Some(n) => {
            let n = n?.floor();
            if n < 1.0 {
                return Err(Error::VALUE);
            }
            Some(n.min(i32::MAX as f64) as i32)
        }
        None => None,
    };
    if old_text.is_empty() {
        return Ok(ArrayNode::String(text));
    }
    Ok(ArrayNode::String(match instance_num {
        Some(n) => substitute(&text, &old_text, &new_text, n),
        None => text.replace(&old_text, &new_text),
    }))
}

/// Computes a single EXACT result from one element of each argument.
fn exact_element(text1: &ArrayNode, text2: &ArrayNode) -> Result<ArrayNode, Error> {
    if let (ArrayNode::Number(number1), ArrayNode::Number(number2)) = (text1, text2) {
        // In Excel two numbers are the same if they are the same up to 15 digits.
        return Ok(ArrayNode::Boolean(
            to_precision(*number1, 15) == to_precision(*number2, 15),
        ));
    }
    let string1 = array_node_to_string(text1)?;
    let string2 = array_node_to_string(text2)?;
    Ok(ArrayNode::Boolean(string1 == string2))
}

/// Broadcasts `compute` over the (possibly array) `operands`. When every operand
/// is a scalar the result is a single value; otherwise it is an array whose shape
/// is the element-wise maximum of the operand shapes.
pub(super) fn broadcast_text(
    cell: CellReferenceIndex,
    operands: &[&TextArg],
    compute: impl Fn(usize, usize) -> Result<ArrayNode, Error>,
) -> CalcResult {
    let mut rows = 1;
    let mut cols = 1;
    for operand in operands {
        let (r, c) = operand.dims();
        rows = rows.max(r);
        cols = cols.max(c);
    }

    // All scalars: return a single value.
    if rows <= 1 && cols <= 1 {
        // An argument that is an error is the result, as it came.
        for operand in operands {
            if let TextArg::Error(_, error) = operand {
                return error.clone();
            }
        }
        return match compute(0, 0) {
            Ok(ArrayNode::String(s)) => CalcResult::String(s),
            Ok(ArrayNode::Number(n)) => CalcResult::Number(n),
            Ok(ArrayNode::Boolean(b)) => CalcResult::Boolean(b),
            Ok(ArrayNode::Empty) => CalcResult::String(String::new()),
            Ok(ArrayNode::Error(e)) | Err(e) => CalcResult::new_error(e, cell, String::new()),
        };
    }

    let mut result = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut data_row = Vec::with_capacity(cols);
        for j in 0..cols {
            data_row.push(compute(i, j).unwrap_or_else(ArrayNode::Error));
        }
        result.push(data_row);
    }
    CalcResult::Array(result)
}

impl<'a> Model<'a> {
    pub(crate) fn fn_concat(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let mut result = "".to_string();
        for arg in args {
            match self.evaluate_node_in_context(arg, cell) {
                CalcResult::String(value) => result = format!("{result}{value}"),
                CalcResult::Number(value) => result = format!("{result}{value}"),
                CalcResult::EmptyCell | CalcResult::EmptyArg => {}
                CalcResult::Boolean(value) => {
                    if value {
                        result = format!("{result}TRUE");
                    } else {
                        result = format!("{result}FALSE");
                    }
                }
                error @ CalcResult::Error { .. } => return error,
                CalcResult::Range { left, right } => {
                    if left.sheet != right.sheet {
                        return CalcResult::new_error(
                            Error::VALUE,
                            cell,
                            "Ranges are in different sheets".to_string(),
                        );
                    }
                    for row in left.row..(right.row + 1) {
                        for column in left.column..(right.column + 1) {
                            match self.evaluate_cell(CellReferenceIndex {
                                sheet: left.sheet,
                                row,
                                column,
                            }) {
                                CalcResult::String(value) => {
                                    result = format!("{result}{value}");
                                }
                                CalcResult::Number(value) => result = format!("{result}{value}"),
                                CalcResult::Boolean(value) => {
                                    if value {
                                        result = format!("{result}TRUE");
                                    } else {
                                        result = format!("{result}FALSE");
                                    }
                                }
                                error @ CalcResult::Error { .. } => return error,
                                CalcResult::EmptyCell | CalcResult::EmptyArg => {}
                                CalcResult::Range { .. } => {}
                                CalcResult::Array(_) | CalcResult::Lambda(_) => {
                                    return CalcResult::Error {
                                        error: Error::NIMPL,
                                        origin: cell,
                                        message: "Arrays not supported yet".to_string(),
                                    }
                                }
                            }
                        }
                    }
                }
                CalcResult::Array(_) | CalcResult::Lambda(_) => {
                    return CalcResult::Error {
                        error: Error::NIMPL,
                        origin: cell,
                        message: "Arrays not supported yet".to_string(),
                    }
                }
            };
        }
        CalcResult::String(result)
    }
    pub(crate) fn fn_text(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let value = match self.text_arg(&args[0], cell) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let code = match self.get_string(&args[1], cell) {
            Ok(s) => Ok(s),
            Err(CalcResult::Error { error, .. }) => Err(error),
            Err(e) => return e,
        };
        broadcast_text(cell, &[&value], |i, j| {
            let node = value.elem(i, j);
            if let ArrayNode::Error(e) = node {
                return Err(e.clone());
            }
            let code = code.as_ref().map_err(Clone::clone)?;
            let number = match node {
                ArrayNode::Number(n) => *n,
                ArrayNode::Empty => 0.0,
                _ => {
                    let text = array_node_to_string(node)?;
                    if let Some(section) =
                        text_section(code, &text, self.evaluation.korean_text_format)
                    {
                        return section.map(ArrayNode::String);
                    }
                    let Some(n) = self.excel_value(&text) else {
                        return Ok(ArrayNode::String(text));
                    };
                    n
                }
            };
            self.format_text_number(number, code).map(ArrayNode::String)
        })
    }

    fn format_text_number(&self, mut value: f64, code: &str) -> Result<String, Error> {
        let offset = self.evaluation.date_offset;
        if code.is_empty() || code.chars().all(|ch| ch.is_ascii_digit() && ch != '0') {
            return Ok(code.to_string());
        }
        if code == "@" {
            return Ok(crate::number_format::to_excel_precision_str(value));
        }
        if self.evaluation.korean_text_format && code.eq_ignore_ascii_case("general") {
            return Err(Error::VALUE);
        }
        // Excel accepts unquoted literal letters around a Buddhist year.
        if code.chars().all(|ch| ch.is_ascii_alphabetic())
            && !code
                .to_ascii_lowercase()
                .contains(['d', 'm', 'y', 'h', 's', 'g', 'e'])
            && !code.to_ascii_lowercase().contains("aaa")
        {
            let (year, _, _) = crate::formatter::dates::excel_serial_to_ymd(
                (value.floor() + offset as f64) as i64,
            )
            .ok_or(Error::VALUE)?;
            let mut chars = code.chars().peekable();
            let mut out = String::new();
            while let Some(ch) = chars.next() {
                if !ch.eq_ignore_ascii_case(&'b') {
                    out.push(ch);
                    continue;
                }
                let mut count = 1;
                while chars.next_if(|c| c.eq_ignore_ascii_case(&'b')).is_some() {
                    count += 1;
                }
                let year = year + 543;
                if count <= 2 {
                    out.push_str(&format!("{:02}", year % 100));
                } else {
                    out.push_str(&year.to_string());
                }
            }
            return Ok(out);
        }
        // One-digit mixed fractions have at most nine candidate denominators.
        if code == "# ?/?" {
            let n = value.abs();
            let frac = n.fract();
            let mut best = (0.0, 1.0, frac);
            for q in 2..=9 {
                let q = q as f64;
                let p = (frac * q).round();
                let diff = (frac - p / q).abs();
                if diff < best.2 {
                    best = (p, q, diff);
                }
            }
            let sign = if value < 0.0 { "-" } else { "" };
            let (p, q, _) = best;
            return Ok(if p == 0.0 || p == q {
                format!("{sign}{}    ", n.round())
            } else {
                let whole = if n < 1.0 {
                    String::new()
                } else {
                    format!("{} ", n.floor())
                };
                format!("{sign}{whole}{p}/{q}")
            });
        }
        // Round decimal ties away from zero before the formatter sees binary tails.
        if code.contains('0') && !code.contains([';', '/', 'e', 'E', 'h', 's', 'd', 'y', '[']) {
            let places = code.split_once('.').map_or(0, |(_, tail)| {
                tail.chars()
                    .take_while(|c| matches!(c, '0' | '#' | '?'))
                    .count()
            }) + 2 * code.matches('%').count();
            let scale = 10f64.powi(places.min(15) as i32);
            if value.abs() * scale < 1e15 {
                value = to_precision(value * scale, 15).round() / scale;
            }
        }
        let d = format_number_with_date_offset(value, code, self.locale, offset);
        if d.error.is_some() {
            return Err(Error::VALUE);
        }
        if code.contains("E+") && d.text.ends_with("E-00") {
            return Ok(d.text.replace("E-00", "E+00"));
        }
        Ok(d.text)
    }

    /// FIND(find_text, within_text, [start_num])
    ///  * FIND and FINDB are case sensitive and don't allow wildcard characters.
    ///  * If find_text is "" (empty text), FIND matches the first character in the search string (that is, the character numbered start_num or 1).
    ///  * Find_text cannot contain any wildcard characters.
    ///  * If find_text does not appear in within_text, FIND and FINDB return the #VALUE! error value.
    ///  * If start_num is not greater than zero, FIND and FINDB return the #VALUE! error value.
    ///  * If start_num is greater than the length of within_text, FIND and FINDB return the #VALUE! error value.
    ///  * If any of the arguments is an array it works element by element.
    pub(crate) fn fn_find(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.find_or_search(args, cell, false, Units::Utf16)
    }

    /// Same API as FIND but:
    ///  * Allows wildcards
    ///  * It is case insensitive
    ///    SEARCH(find_text, within_text, [start_num])
    pub(crate) fn fn_search(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.find_or_search(args, cell, true, Units::Utf16)
    }

    pub(super) fn find_or_search(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        is_search: bool,
        units: Units,
    ) -> CalcResult {
        if args.len() < 2 || args.len() > 3 {
            return CalcResult::new_args_number_error(cell);
        }
        let find_text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let within_text = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let start_num = if args.len() == 3 {
            match self.text_arg(&args[2], cell) {
                Ok(o) => o,
                Err(e) => return e,
            }
        } else {
            TextArg::Scalar(ArrayNode::Number(1.0))
        };
        broadcast_text(cell, &[&find_text, &within_text, &start_num], |i, j| {
            find_element(
                find_text.elem(i, j),
                within_text.elem(i, j),
                self.text_number(start_num.elem(i, j)),
                is_search,
                units,
            )
        })
    }

    /// Coerces a single array element to a number the way a number argument
    /// is: booleans are 0 and 1, text has to read as a number, empties are 0
    /// and errors propagate.
    ///
    /// The number is finite. A calculation that overflowed inside the formula
    /// can hand over an infinity or a NaN: they are not positions or counts,
    /// and every comparison with a NaN is false, so no check of a range would
    /// stop one.
    pub(super) fn text_number(&self, node: &ArrayNode) -> Result<f64, Error> {
        let number = match node {
            ArrayNode::Number(v) => *v,
            ArrayNode::Boolean(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            ArrayNode::Empty => 0.0,
            ArrayNode::String(s) => self.cast_number(s).ok_or(Error::VALUE)?,
            ArrayNode::Error(e) => return Err(e.clone()),
        };
        if !number.is_finite() {
            return Err(Error::VALUE);
        }
        Ok(number)
    }

    // LEN, LEFT, RIGHT, MID, LOWER, UPPER, TRIM
    pub(crate) fn fn_len(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.text_len(args, cell, false)
    }

    pub(super) fn text_len(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        bytes: bool,
    ) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        broadcast_text(cell, &[&text], |i, j| {
            let s = position_text(text.elem(i, j))?;
            Ok(ArrayNode::Number(if bytes {
                s.len()
            } else {
                s.encode_utf16().count()
            } as f64))
        })
    }

    pub(crate) fn fn_trim(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        // Excel TRIM operates on the ASCII space (0x20) only: it removes
        // leading and trailing spaces and collapses each internal run of two
        // or more spaces to a single space. It must NOT touch tab (0x09),
        // non-breaking space (0xA0), or any other Unicode whitespace, so we
        // deliberately split on ' ' rather than using `str::trim`.
        self.apply_text_unary(args, cell, |s| {
            s.split(' ')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    pub(crate) fn fn_lower(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.apply_text_unary(args, cell, |s| s.to_lowercase())
    }

    /// Applies a single-argument string transform element-wise.
    /// A scalar argument yields a single String; a range or array argument yields
    /// an array (which spills, or is consumed element-wise in array contexts such
    /// as SUMPRODUCT). Used by text functions like UPPER and LOWER.
    pub(crate) fn apply_text_unary(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        f: impl Fn(&str) -> String,
    ) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        match self.get_string_or_array(&args[0], cell) {
            Ok(crate::cast::StringOrArray::String(s)) => CalcResult::String(f(&s)),
            Ok(crate::cast::StringOrArray::Array(arr)) => CalcResult::Array(
                arr.iter()
                    .map(|row| {
                        row.iter()
                            .map(|n| match crate::cast::array_node_to_string(n) {
                                Ok(s) => crate::expressions::parser::ArrayNode::String(f(&s)),
                                Err(e) => crate::expressions::parser::ArrayNode::Error(e),
                            })
                            .collect()
                    })
                    .collect(),
            ),
            Err(e) => e,
        }
    }

    pub(crate) fn fn_unicode(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() == 1 {
            let s = match self.evaluate_node_in_context(&args[0], cell) {
                CalcResult::Number(v) => format!("{v}"),
                CalcResult::String(v) => v,
                CalcResult::Boolean(b) => {
                    if b {
                        "TRUE".to_string()
                    } else {
                        "FALSE".to_string()
                    }
                }
                error @ CalcResult::Error { .. } => return error,
                CalcResult::Range { .. } => {
                    // Implicit Intersection not implemented
                    return CalcResult::Error {
                        error: Error::NIMPL,
                        origin: cell,
                        message: "Implicit Intersection not implemented".to_string(),
                    };
                }
                CalcResult::EmptyCell | CalcResult::EmptyArg => {
                    return CalcResult::Error {
                        error: Error::VALUE,
                        origin: cell,
                        message: "Empty cell".to_string(),
                    }
                }
                CalcResult::Array(_) | CalcResult::Lambda(_) => {
                    return CalcResult::Error {
                        error: Error::NIMPL,
                        origin: cell,
                        message: "Arrays not supported yet".to_string(),
                    }
                }
            };

            match s.chars().next() {
                Some(c) => {
                    let unicode_number = c as u32;
                    return CalcResult::Number(unicode_number as f64);
                }
                None => {
                    return CalcResult::Error {
                        error: Error::VALUE,
                        origin: cell,
                        message: "Empty cell".to_string(),
                    };
                }
            }
        }
        CalcResult::new_args_number_error(cell)
    }

    pub(crate) fn fn_upper(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.apply_text_unary(args, cell, |s| s.to_uppercase())
    }

    /// Evaluates an argument of a text function into a scalar value or a 2-D array of
    /// values. References to a single cell collapse to a scalar; multi-cell ranges
    /// and array literals/spills become arrays that the result is broadcast over.
    pub(super) fn text_arg(
        &mut self,
        node: &Node,
        cell: CellReferenceIndex,
    ) -> Result<TextArg, CalcResult> {
        match self.evaluate_node_in_context(node, cell) {
            CalcResult::Error {
                error,
                origin,
                message,
            } => Ok(TextArg::Error(
                ArrayNode::Error(error.clone()),
                CalcResult::Error {
                    error,
                    origin,
                    message,
                },
            )),
            CalcResult::Range { left, right } => {
                Ok(TextArg::Array(self.evaluate_range(left, right)))
            }
            CalcResult::Array(a) => Ok(TextArg::Array(a)),
            CalcResult::Lambda(_) => Err(CalcResult::new_error(
                Error::VALUE,
                cell,
                "Expecting a value".to_string(),
            )),
            other => Ok(TextArg::Scalar(calc_result_to_array_node(other))),
        }
    }

    pub(crate) fn fn_left(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.edge_text(args, cell, false, Units::Utf16)
    }

    pub(crate) fn fn_right(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.edge_text(args, cell, true, Units::Utf16)
    }

    pub(super) fn edge_text(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        right: bool,
        units: Units,
    ) -> CalcResult {
        if !(1..=2).contains(&args.len()) {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.text_arg(&args[0], cell) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let num = if args.len() == 2 {
            match self.text_arg(&args[1], cell) {
                Ok(t) => t,
                Err(e) => return e,
            }
        } else {
            TextArg::Scalar(ArrayNode::Number(1.0))
        };
        broadcast_text(cell, &[&text, &num], |i, j| {
            let s = position_text(text.elem(i, j))?;
            let n = self.text_number(num.elem(i, j))?;
            if n < 0.0 {
                return Err(Error::VALUE);
            }
            let n = n as usize;
            let start = if right {
                units.len(&s).saturating_sub(n)
            } else {
                0
            };
            Ok(ArrayNode::String(units.slice(
                &s,
                start,
                start.saturating_add(n),
            )))
        })
    }

    pub(crate) fn fn_mid(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.mid_text(args, cell, Units::Utf16)
    }

    pub(super) fn mid_text(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
        units: Units,
    ) -> CalcResult {
        if args.len() != 3 {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let start = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let length = match self.text_arg(&args[2], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        broadcast_text(cell, &[&text, &start, &length], |i, j| {
            let s = position_text(text.elem(i, j))?;
            let begin = self.text_number(start.elem(i, j))?;
            let count = self.text_number(length.elem(i, j))?;
            if begin < 1.0 || !(0.0..=i32::MAX as f64).contains(&count) {
                return Err(Error::VALUE);
            }
            let start = begin as usize - 1;
            Ok(ArrayNode::String(units.slice(
                &s,
                start,
                start.saturating_add(count as usize),
            )))
        })
    }

    // REPT(text, number_times)
    pub(crate) fn fn_rept(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let number_times = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        broadcast_text(cell, &[&text, &number_times], |i, j| {
            rept_element(text.elem(i, j), self.text_number(number_times.elem(i, j)))
        })
    }

    // TEXTAFTER(text, delimiter, [instance_num], [match_mode], [match_end], [if_not_found])
    pub(crate) fn fn_textafter(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let arg_count = args.len();
        if !(2..=6).contains(&arg_count) {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.get_string(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let delimiter = match self.get_string(&args[1], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let instance_num = if arg_count > 2 {
            match self.get_number(&args[2], cell) {
                Ok(f) => f.floor() as i32,
                Err(s) => return s,
            }
        } else {
            1
        };
        let match_mode = if arg_count > 3 {
            match self.get_number(&args[3], cell) {
                Ok(f) => {
                    if f == 0.0 {
                        Case::Sensitive
                    } else {
                        Case::Insensitive
                    }
                }
                Err(s) => return s,
            }
        } else {
            Case::Sensitive
        };

        let match_end = if arg_count > 4 {
            match self.get_number(&args[4], cell) {
                Ok(f) => f,
                Err(s) => return s,
            }
        } else {
            // disabled by default
            // the delimiter is specified in the formula
            0.0
        };
        if instance_num == 0 {
            return CalcResult::Error {
                error: Error::VALUE,
                origin: cell,
                message: "instance_num must be <> 0".to_string(),
            };
        }
        if delimiter.len() > text.len() {
            // so this is fun(!)
            // if the function was provided with two arguments is a #VALUE!
            // if it had more is a #N/A (irrespective of their values)
            if arg_count > 2 {
                return CalcResult::Error {
                    error: Error::VALUE,
                    origin: cell,
                    message: "The delimiter is longer than the text is trying to match".to_string(),
                };
            } else {
                return CalcResult::Error {
                    error: Error::NA,
                    origin: cell,
                    message: "The delimiter is longer than the text is trying to match".to_string(),
                };
            }
        }
        if match_end != 0.0 && match_end != 1.0 {
            return CalcResult::Error {
                error: Error::VALUE,
                origin: cell,
                message: "argument must be 0 or 1".to_string(),
            };
        };
        match text_after(&text, &delimiter, instance_num, match_mode) {
            Some(s) => CalcResult::String(s),
            None => {
                if match_end == 1.0 {
                    if instance_num == 1 {
                        return CalcResult::String("".to_string());
                    } else if instance_num == -1 {
                        return CalcResult::String(text);
                    }
                }
                if arg_count == 6 {
                    // An empty cell is converted to empty string (not 0)
                    match self.evaluate_node_in_context(&args[5], cell) {
                        CalcResult::EmptyCell => CalcResult::String("".to_string()),
                        result => result,
                    }
                } else {
                    CalcResult::Error {
                        error: Error::NA,
                        origin: cell,
                        message: "Value not found".to_string(),
                    }
                }
            }
        }
    }

    pub(crate) fn fn_textbefore(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let arg_count = args.len();
        if !(2..=6).contains(&arg_count) {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.get_string(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let delimiter = match self.get_string(&args[1], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let instance_num = if arg_count > 2 {
            match self.get_number(&args[2], cell) {
                Ok(f) => f.floor() as i32,
                Err(s) => return s,
            }
        } else {
            1
        };
        let match_mode = if arg_count > 3 {
            match self.get_number(&args[3], cell) {
                Ok(f) => {
                    if f == 0.0 {
                        Case::Sensitive
                    } else {
                        Case::Insensitive
                    }
                }
                Err(s) => return s,
            }
        } else {
            Case::Sensitive
        };

        let match_end = if arg_count > 4 {
            match self.get_number(&args[4], cell) {
                Ok(f) => f,
                Err(s) => return s,
            }
        } else {
            // disabled by default
            // the delimiter is specified in the formula
            0.0
        };
        if instance_num == 0 {
            return CalcResult::Error {
                error: Error::VALUE,
                origin: cell,
                message: "instance_num must be <> 0".to_string(),
            };
        }
        if delimiter.len() > text.len() {
            // so this is fun(!)
            // if the function was provided with two arguments is a #VALUE!
            // if it had more is a #N/A (irrespective of their values)
            if arg_count > 2 {
                return CalcResult::Error {
                    error: Error::VALUE,
                    origin: cell,
                    message: "The delimiter is longer than the text is trying to match".to_string(),
                };
            } else {
                return CalcResult::Error {
                    error: Error::NA,
                    origin: cell,
                    message: "The delimiter is longer than the text is trying to match".to_string(),
                };
            }
        }
        if match_end != 0.0 && match_end != 1.0 {
            return CalcResult::Error {
                error: Error::VALUE,
                origin: cell,
                message: "argument must be 0 or 1".to_string(),
            };
        };
        match text_before(&text, &delimiter, instance_num, match_mode) {
            Some(s) => CalcResult::String(s),
            None => {
                if match_end == 1.0 {
                    if instance_num == -1 {
                        return CalcResult::String("".to_string());
                    } else if instance_num == 1 {
                        return CalcResult::String(text);
                    }
                }
                if arg_count == 6 {
                    // An empty cell is converted to empty string (not 0)
                    match self.evaluate_node_in_context(&args[5], cell) {
                        CalcResult::EmptyCell => CalcResult::String("".to_string()),
                        result => result,
                    }
                } else {
                    CalcResult::Error {
                        error: Error::NA,
                        origin: cell,
                        message: "Value not found".to_string(),
                    }
                }
            }
        }
    }

    // TEXTJOIN(delimiter, ignore_empty, text1, [text2], …)
    pub(crate) fn fn_textjoin(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let arg_count = args.len();
        if arg_count < 3 {
            return CalcResult::new_args_number_error(cell);
        }
        let delimiter = match self.get_string(&args[0], cell) {
            Ok(s) => s,
            Err(error) => return error,
        };
        let ignore_empty = match self.get_boolean(&args[1], cell) {
            Ok(b) => b,
            Err(error) => return error,
        };
        let mut values = Vec::new();
        for arg in &args[2..] {
            match self.evaluate_node_in_context(arg, cell) {
                CalcResult::Number(value) => values.push(format!("{value}")),
                CalcResult::Range { left, right } => {
                    if left.sheet != right.sheet {
                        return CalcResult::new_error(
                            Error::VALUE,
                            cell,
                            "Ranges are in different sheets".to_string(),
                        );
                    }
                    let row1 = left.row;
                    let mut row2 = right.row;
                    let column1 = left.column;
                    let mut column2 = right.column;
                    match self.clip_to_used_area(left.sheet, row1, column1, row2, column2) {
                        Ok((r, c)) => {
                            row2 = r;
                            column2 = c;
                        }
                        Err(message) => return CalcResult::new_error(Error::ERROR, cell, message),
                    }
                    for row in row1..row2 + 1 {
                        for column in column1..(column2 + 1) {
                            match self.evaluate_cell(CellReferenceIndex {
                                sheet: left.sheet,
                                row,
                                column,
                            }) {
                                CalcResult::Number(value) => {
                                    values.push(format!("{value}"));
                                }
                                CalcResult::String(value) => values.push(value),
                                CalcResult::Boolean(value) => {
                                    if value {
                                        values.push("TRUE".to_string())
                                    } else {
                                        values.push("FALSE".to_string())
                                    }
                                }
                                CalcResult::EmptyCell => {
                                    if !ignore_empty {
                                        values.push("".to_string())
                                    }
                                }
                                error @ CalcResult::Error { .. } => return error,
                                CalcResult::EmptyArg | CalcResult::Range { .. } => {}
                                CalcResult::Array(_) | CalcResult::Lambda(_) => {
                                    return CalcResult::Error {
                                        error: Error::NIMPL,
                                        origin: cell,
                                        message: "Arrays not supported yet".to_string(),
                                    }
                                }
                            }
                        }
                    }
                }
                error @ CalcResult::Error { .. } => return error,
                CalcResult::String(value) => values.push(value),
                CalcResult::Boolean(value) => {
                    if value {
                        values.push("TRUE".to_string())
                    } else {
                        values.push("FALSE".to_string())
                    }
                }
                CalcResult::EmptyCell => {
                    if !ignore_empty {
                        values.push("".to_string())
                    }
                }
                CalcResult::EmptyArg => {}
                CalcResult::Array(_) | CalcResult::Lambda(_) => {
                    return CalcResult::Error {
                        error: Error::NIMPL,
                        origin: cell,
                        message: "Arrays not supported yet".to_string(),
                    }
                }
            };
        }
        let result = values.join(&delimiter);
        CalcResult::String(result)
    }

    // SUBSTITUTE(text, old_text, new_text, [instance_num])
    pub(crate) fn fn_substitute(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let arg_count = args.len();
        if !(3..=4).contains(&arg_count) {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let old_text = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let new_text = match self.text_arg(&args[2], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        // Without it every instance is replaced
        let instance_num = if arg_count > 3 {
            match self.text_arg(&args[3], cell) {
                Ok(o) => Some(o),
                Err(e) => return e,
            }
        } else {
            None
        };
        let mut operands = vec![&text, &old_text, &new_text];
        if let Some(instance_num) = &instance_num {
            operands.push(instance_num);
        }
        broadcast_text(cell, &operands, |i, j| {
            substitute_element(
                text.elem(i, j),
                old_text.elem(i, j),
                new_text.elem(i, j),
                instance_num.as_ref().map(|n| match n.elem(i, j) {
                    ArrayNode::Boolean(_) => Err(Error::VALUE),
                    v => self.text_number(v),
                }),
            )
        })
    }
    pub(crate) fn fn_concatenate(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let arg_count = args.len();
        if arg_count == 0 {
            return CalcResult::new_args_number_error(cell);
        }
        let mut text_array = Vec::new();
        for arg in args {
            let text = match self.get_string(arg, cell) {
                Ok(s) => s,
                Err(error) => return error,
            };
            text_array.push(text)
        }
        CalcResult::String(text_array.join(""))
    }

    // EXACT(text1, text2)
    // If any of the arguments is an array it compares element by element.
    pub(crate) fn fn_exact(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }
        let text1 = match self.text_arg(&args[0], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        let text2 = match self.text_arg(&args[1], cell) {
            Ok(o) => o,
            Err(e) => return e,
        };
        broadcast_text(cell, &[&text1, &text2], |i, j| {
            exact_element(text1.elem(i, j), text2.elem(i, j))
        })
    }
    // VALUE(text)
    pub(super) fn excel_value(&self, text: &str) -> Option<f64> {
        use crate::formatter::dates::{date_to_serial_number, excel_serial_to_ymd};
        use crate::functions::date_and_time::{
            parse_datevalue_text, parse_time_string, whole_days_in_time,
        };
        let normalized: String = text
            .trim()
            .chars()
            .map(|ch| match ch {
                '０'..='９' => char::from(b'0' + (ch as u32 - '０' as u32) as u8),
                _ => ch,
            })
            .collect();
        let mut text = normalized.as_str();
        if text.is_empty() {
            return None;
        }
        if let Ok(serial) = parse_datevalue_text(text) {
            return Some(
                serial as f64 - self.evaluation.date_offset as f64
                    + parse_time_string(text).unwrap_or(0.0),
            );
        }
        if text.contains(':') {
            return Some(parse_time_string(text)? + whole_days_in_time(text) as f64);
        }
        if let Some((left, right)) = text.split_once('/') {
            let second = right.parse::<u32>().ok()?;
            if let Some((n, num)) = left.split_once(' ') {
                let n = n.parse::<f64>().ok()?;
                let num = num.trim().parse::<u32>().ok()?;
                return (second != 0 && n.is_finite())
                    .then(|| n + (num as f64 / second as f64).copysign(n));
            }
            let first = left.parse::<u32>().ok()?;
            let (year, _, _) =
                excel_serial_to_ymd(crate::tz::excel_serial_for_now(&self.tz)? as i64)?;
            return Some(
                date_to_serial_number(second, first, year).ok()? as f64
                    - self.evaluation.date_offset as f64,
            );
        }
        let mut scale = 1.0;
        if let Some(inner) = text.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
            text = inner.trim();
            if text.starts_with(['+', '-']) {
                return None;
            }
            scale = -1.0;
        }
        while let Some(inner) = text.strip_suffix('%') {
            scale /= 100.0;
            text = inner.trim_end();
        }
        let text = text.strip_prefix('₩').unwrap_or(text);
        let (v, _) = parse_formatted_number(text, &["$", "€"], self.locale).ok()?;
        (v * scale).is_finite().then_some(v * scale)
    }

    pub(crate) fn fn_value(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        match self.evaluate_node_in_context(&args[0], cell) {
            CalcResult::String(text) => {
                if let Some(value) = self.excel_value(&text) {
                    return CalcResult::Number(value);
                };
                CalcResult::Error {
                    error: Error::VALUE,
                    origin: cell,
                    message: "Invalid number".to_string(),
                }
            }
            CalcResult::Number(f) => CalcResult::Number(f),
            CalcResult::Boolean(_) => CalcResult::Error {
                error: Error::VALUE,
                origin: cell,
                message: "Invalid number".to_string(),
            },
            error @ CalcResult::Error { .. } => error,
            CalcResult::Range { .. } => {
                // TODO Implicit Intersection
                CalcResult::Error {
                    error: Error::VALUE,
                    origin: cell,
                    message: "Invalid number".to_string(),
                }
            }
            CalcResult::EmptyCell | CalcResult::EmptyArg => CalcResult::Number(0.0),
            CalcResult::Array(_) | CalcResult::Lambda(_) => CalcResult::Error {
                error: Error::NIMPL,
                origin: cell,
                message: "Arrays not supported yet".to_string(),
            },
        }
    }

    pub(crate) fn fn_t(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        // FIXME: Implicit intersection
        let result = self.evaluate_node_in_context(&args[0], cell);
        match result {
            CalcResult::String(_) => result,
            error @ CalcResult::Error { .. } => error,
            _ => CalcResult::String("".to_string()),
        }
    }

    // VALUETOTEXT(value)
    pub(crate) fn fn_valuetotext(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 1 {
            return CalcResult::new_args_number_error(cell);
        }
        let text = match self.get_string(&args[0], cell) {
            Ok(s) => s,
            Err(error) => match error {
                CalcResult::Error { error, .. } => error.to_string(),
                _ => "".to_string(),
            },
        };
        CalcResult::String(text)
    }
}
