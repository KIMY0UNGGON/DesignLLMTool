//! Evaluator for the arguments of AGGREGATE and DOLLAR.
//!
//! It handles literals, cell and range references, arithmetic, `&`, and the functions SUM, AVERAGE, MIN, MAX, COUNT,
//! ABS, INT and ROUND. Anything else (comparisons, other functions, names, array constants in scalar position) gives
//! `None`, so the calling cell is left unknown rather than guessed.

use super::decimal;

/// A cell value as the evaluator sees it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Number(f64),
    Text(String),
    Bool(bool),
    /// An Excel error such as `#DIV/0!`.
    Error(String),
    Blank,
}

/// Read access to the workbook. `None` from a read means the cell cannot be used.
pub(super) trait Sheets {
    fn sheet_index(&self, name: &str) -> Option<u32>;
    /// Largest used row and column of a sheet. Whole-column and whole-row references end there.
    fn extent(&self, sheet: u32) -> (i32, i32);
    fn value(&self, sheet: u32, row: i32, column: i32) -> Option<Value>;
    /// Formula text of a cell without `=`, or `None` for a constant.
    fn formula(&self, sheet: u32, row: i32, column: i32) -> Option<String>;
    fn row_hidden(&self, sheet: u32, row: i32) -> bool;
}

/// A rectangle of cells on one sheet. Rows and columns are 1-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    pub(super) sheet: u32,
    pub(super) top: i32,
    pub(super) left: i32,
    pub(super) bottom: i32,
    pub(super) right: i32,
}

/// Largest range read into memory for one argument.
const MAX_CELLS: i64 = 1_000_000;

const ERRORS: [&str; 7] = ["#DIV/0!", "#N/A", "#NAME?", "#NULL!", "#NUM!", "#REF!", "#VALUE!"];

/// The value of an expression: one scalar, or the cells of a reference (usable only as a function argument).
enum Operand {
    Scalar(Value),
    Cells(Vec<Value>),
}

/// The scalar value of `text`, evaluated on `sheet`.
pub(super) fn scalar(sheets: &dyn Sheets, sheet: u32, text: &str) -> Option<Value> {
    match parse(sheets, sheet, text)? {
        Operand::Scalar(value) => Some(value),
        Operand::Cells(_) => None,
    }
}

/// The numeric value of `text`. The inner `Err` carries the error that the expression produced.
pub(super) fn number(sheets: &dyn Sheets, sheet: u32, text: &str) -> Option<Result<f64, Value>> {
    let value = scalar(sheets, sheet, text)?;
    Some(to_number(&value))
}

/// The reference `text` names, if it is one (`A1`, `$A$1:B2`, `Sheet2!A:A`, `'My sheet'!3:4`).
pub(super) fn reference(sheets: &dyn Sheets, sheet: u32, text: &str) -> Option<Area> {
    let mut parser = Parser::new(text, sheets, sheet);
    let area = parser.reference_area()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    Some(area)
}

/// The values of an array constant such as `{1,"a",TRUE}`.
pub(super) fn constant(text: &str) -> Option<Vec<Value>> {
    let inner = text.trim().strip_prefix('{')?.strip_suffix('}')?;
    let bytes = inner.as_bytes();
    let mut values = Vec::new();
    let mut pos = 0;
    loop {
        while bytes.get(pos) == Some(&b' ') {
            pos += 1;
        }
        let (value, next) = literal(inner, pos)?;
        values.push(value);
        pos = next;
        while bytes.get(pos) == Some(&b' ') {
            pos += 1;
        }
        match bytes.get(pos) {
            None => return Some(values),
            Some(b',' | b';') => pos += 1,
            Some(_) => return None,
        }
    }
}

/// A literal number, string or boolean at `pos`, and the position after it.
fn literal(text: &str, pos: usize) -> Option<(Value, usize)> {
    let bytes = text.as_bytes();
    match bytes.get(pos)? {
        b'"' => {
            let (value, next) = quoted(text, pos, b'"')?;
            Some((Value::Text(value), next))
        }
        b'-' | b'0'..=b'9' | b'.' => {
            let mut end = pos;
            if bytes[end] == b'-' {
                end += 1;
            }
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            let number: f64 = text[pos..end].parse().ok()?;
            Some((Value::Number(number), end))
        }
        _ => {
            let end = pos + bytes[pos..].iter().take_while(|b| b.is_ascii_alphabetic()).count();
            match text[pos..end].to_ascii_uppercase().as_str() {
                "TRUE" => Some((Value::Bool(true), end)),
                "FALSE" => Some((Value::Bool(false), end)),
                _ => None,
            }
        }
    }
}

/// The text of a quoted run starting at `pos` (a doubled quote stands for one quote), and the position after it.
fn quoted(text: &str, pos: usize, quote: u8) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = pos + 1;
    loop {
        let &byte = bytes.get(i)?;
        if byte == quote {
            if bytes.get(i + 1) == Some(&quote) {
                out.push(quote as char);
                i += 2;
                continue;
            }
            return Some((out, i + 1));
        }
        let ch = text[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// Converts a value the way Excel converts it for arithmetic. The `Err` carries the error to return.
pub(super) fn to_number(value: &Value) -> Result<f64, Value> {
    match value {
        Value::Number(n) => Ok(*n),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Blank => Ok(0.0),
        Value::Text(text) => match text.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(n),
            _ => Err(Value::Error("#VALUE!".to_owned())),
        },
        Value::Error(error) => Err(Value::Error(error.clone())),
    }
}

fn parse(sheets: &dyn Sheets, sheet: u32, text: &str) -> Option<Operand> {
    let mut parser = Parser::new(text, sheets, sheet);
    let operand = parser.expression()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    Some(operand)
}

struct Parser<'t> {
    bytes: &'t [u8],
    sheets: &'t dyn Sheets,
    sheet: u32,
    pos: usize,
}

impl<'t> Parser<'t> {
    fn new(text: &'t str, sheets: &'t dyn Sheets, sheet: u32) -> Self {
        Parser { bytes: text.as_bytes(), sheets, sheet, pos: 0 }
    }

    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expression(&mut self) -> Option<Operand> {
        let value = self.concatenation()?;
        if matches!(self.peek(), Some(b'=' | b'<' | b'>')) {
            return None;
        }
        Some(value)
    }

    fn concatenation(&mut self) -> Option<Operand> {
        let mut left = self.additive()?;
        while self.eat(b'&') {
            let right = self.additive()?;
            left = concat(left, right)?;
        }
        Some(left)
    }

    fn additive(&mut self) -> Option<Operand> {
        let mut left = self.multiplicative()?;
        loop {
            if self.eat(b'+') {
                let right = self.multiplicative()?;
                left = arithmetic(left, right, |a, b| Ok(a + b))?;
            } else if self.eat(b'-') {
                let right = self.multiplicative()?;
                left = arithmetic(left, right, |a, b| Ok(a - b))?;
            } else {
                return Some(left);
            }
        }
    }

    fn multiplicative(&mut self) -> Option<Operand> {
        let mut left = self.power()?;
        loop {
            if self.eat(b'*') {
                let right = self.power()?;
                left = arithmetic(left, right, |a, b| Ok(a * b))?;
            } else if self.eat(b'/') {
                let right = self.power()?;
                left = arithmetic(left, right, |a, b| if b == 0.0 { Err("#DIV/0!") } else { Ok(a / b) })?;
            } else {
                return Some(left);
            }
        }
    }

    fn power(&mut self) -> Option<Operand> {
        let mut left = self.unary()?;
        while self.eat(b'^') {
            let right = self.unary()?;
            left = arithmetic(left, right, |a, b| Ok(a.powf(b)))?;
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<Operand> {
        if self.eat(b'-') {
            let value = self.unary()?;
            return map_number(value, |x| Ok(-x));
        }
        if self.eat(b'+') {
            return self.unary();
        }
        self.percent()
    }

    fn percent(&mut self) -> Option<Operand> {
        let mut value = self.primary()?;
        while self.eat(b'%') {
            value = map_number(value, |x| Ok(x / 100.0))?;
        }
        Some(value)
    }

    fn primary(&mut self) -> Option<Operand> {
        match self.peek()? {
            b'(' => {
                self.pos += 1;
                let value = self.expression()?;
                if !self.eat(b')') {
                    return None;
                }
                Some(value)
            }
            b'"' => {
                let (text, next) = quoted(std::str::from_utf8(self.bytes).ok()?, self.pos, b'"')?;
                self.pos = next;
                Some(Operand::Scalar(Value::Text(text)))
            }
            b'#' => self.error_literal(),
            b'0'..=b'9' | b'.' => self.number(),
            b'\'' | b'$' | b'_' | b'A'..=b'Z' | b'a'..=b'z' => self.name(),
            _ => None,
        }
    }

    fn error_literal(&mut self) -> Option<Operand> {
        let rest = &self.bytes[self.pos..];
        let found = ERRORS.iter().find(|error| rest.len() >= error.len() && rest[..error.len()].eq_ignore_ascii_case(error.as_bytes()))?;
        self.pos += found.len();
        Some(Operand::Scalar(Value::Error((*found).to_owned())))
    }

    fn number(&mut self) -> Option<Operand> {
        let start = self.pos;
        while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9' | b'.')) {
            self.pos += 1;
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            let mut exponent = self.pos + 1;
            if matches!(self.bytes.get(exponent), Some(b'+' | b'-')) {
                exponent += 1;
            }
            if matches!(self.bytes.get(exponent), Some(b'0'..=b'9')) {
                while matches!(self.bytes.get(exponent), Some(b'0'..=b'9')) {
                    exponent += 1;
                }
                self.pos = exponent;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        let value: f64 = text.parse().ok()?;
        Some(Operand::Scalar(Value::Number(value)))
    }

    /// A sheet prefix, if any, then a reference or a function call.
    fn name(&mut self) -> Option<Operand> {
        let start = self.pos;
        let sheet = if self.bytes[start] == b'\'' {
            let (name, next) = quoted(std::str::from_utf8(self.bytes).ok()?, start, b'\'')?;
            if self.bytes.get(next) != Some(&b'!') {
                return None;
            }
            self.pos = next + 1;
            Some(self.sheets.sheet_index(&name)?)
        } else {
            let word = self.word();
            if !word.is_empty() && self.bytes.get(self.pos) == Some(&b'!') {
                self.pos += 1;
                let index = self.sheets.sheet_index(&word)?;
                Some(index)
            } else {
                self.pos = start;
                None
            }
        };
        if sheet.is_none() {
            let word = self.word();
            if !word.is_empty() && self.bytes.get(self.pos) == Some(&b'(') {
                self.pos += 1;
                return self.call(&word.to_ascii_uppercase());
            }
            match word.to_ascii_uppercase().as_str() {
                "TRUE" => return Some(Operand::Scalar(Value::Bool(true))),
                "FALSE" => return Some(Operand::Scalar(Value::Bool(false))),
                _ => self.pos = start,
            }
        }
        let area = self.reference_area_in(sheet.unwrap_or(self.sheet))?;
        if area.top == area.bottom && area.left == area.right {
            let value = self.sheets.value(area.sheet, area.top, area.left)?;
            return Some(Operand::Scalar(value));
        }
        self.items(area).map(Operand::Cells)
    }

    /// Reads a reference on the current sheet, or with its own sheet prefix.
    fn reference_area(&mut self) -> Option<Area> {
        let start = self.pos;
        let sheet = if self.bytes.get(start) == Some(&b'\'') {
            let (name, next) = quoted(std::str::from_utf8(self.bytes).ok()?, start, b'\'')?;
            if self.bytes.get(next) != Some(&b'!') {
                return None;
            }
            self.pos = next + 1;
            self.sheets.sheet_index(&name)?
        } else {
            let word = self.word();
            if !word.is_empty() && self.bytes.get(self.pos) == Some(&b'!') {
                self.pos += 1;
                self.sheets.sheet_index(&word)?
            } else {
                self.pos = start;
                self.sheet
            }
        };
        self.reference_area_in(sheet)
    }

    fn reference_area_in(&mut self, sheet: u32) -> Option<Area> {
        let start = self.pos;
        while matches!(self.bytes.get(self.pos), Some(b'$' | b':' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z')) {
            self.pos += 1;
        }
        let token = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        match area_of(self.sheets, sheet, token) {
            Some(area) => Some(area),
            None => {
                self.pos = start;
                None
            }
        }
    }

    /// Letters, digits and underscores at the current position (no `$` or `:`).
    fn word(&mut self) -> String {
        let start = self.pos;
        while matches!(self.bytes.get(self.pos), Some(b'_' | b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z')) {
            self.pos += 1;
        }
        std::str::from_utf8(&self.bytes[start..self.pos]).unwrap_or("").to_owned()
    }

    fn items(&self, area: Area) -> Option<Vec<Value>> {
        let rows = i64::from(area.bottom - area.top + 1);
        let columns = i64::from(area.right - area.left + 1);
        if rows * columns > MAX_CELLS {
            return None;
        }
        let mut values = Vec::with_capacity((rows * columns) as usize);
        for row in area.top..=area.bottom {
            for column in area.left..=area.right {
                values.push(self.sheets.value(area.sheet, row, column)?);
            }
        }
        Some(values)
    }

    /// A function call. The opening parenthesis is already consumed.
    fn call(&mut self, name: &str) -> Option<Operand> {
        let mut args = Vec::new();
        if !self.eat(b')') {
            loop {
                args.push(self.expression()?);
                if self.eat(b',') {
                    continue;
                }
                if self.eat(b')') {
                    break;
                }
                return None;
            }
        }
        match (name, args.len()) {
            ("SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT", _) => fold(name, &args),
            ("ABS", 1) => map_number(args.pop()?, |x| Ok(x.abs())),
            ("INT", 1) => map_number(args.pop()?, |x| Ok(x.floor())),
            ("ROUND", 2) => {
                let places = args.pop()?;
                let value = args.pop()?;
                let places = match scalar_of(places)? {
                    Value::Error(error) => return Some(Operand::Scalar(Value::Error(error))),
                    other => match to_number(&other) {
                        Ok(n) => n.trunc(),
                        Err(error) => return Some(Operand::Scalar(error)),
                    },
                };
                if !(-1000.0..=1000.0).contains(&places) {
                    return None;
                }
                let places = places as i64;
                map_number(value, move |x| decimal::round_number(x, places).ok_or("#NUM!"))
            }
            _ => None,
        }
    }
}

/// The area a reference token names on `sheet`: `A1`, `A1:B2`, `A:C`, `2:3`. `None` for anything else.
fn area_of(sheets: &dyn Sheets, sheet: u32, token: &str) -> Option<Area> {
    let parts: Vec<&str> = token.split(':').collect();
    let (top, left, bottom, right) = match parts.as_slice() {
        [single] => {
            let (row, column) = cell(single)?;
            (row, column, row, column)
        }
        [first, second] => {
            if let (Some((r1, c1)), Some((r2, c2))) = (cell(first), cell(second)) {
                (r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2))
            } else if let (Some(c1), Some(c2)) = (column_only(first), column_only(second)) {
                (1, c1.min(c2), sheets.extent(sheet).0, c1.max(c2))
            } else if let (Some(r1), Some(r2)) = (row_only(first), row_only(second)) {
                (r1.min(r2), 1, r1.max(r2), sheets.extent(sheet).1)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(Area { sheet, top, left, bottom, right })
}

/// `$A$1` as (row, column). Row 1 to 1048576, column A to XFD.
fn cell(text: &str) -> Option<(i32, i32)> {
    let text: String = text.chars().filter(|&c| c != '$').collect();
    let letters = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let (column, row) = text.split_at(letters);
    if row.is_empty() || !row.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let column = column_number(column)?;
    let row: i32 = row.parse().ok()?;
    if (1..=1_048_576).contains(&row) && (1..=16_384).contains(&column) {
        Some((row, column))
    } else {
        None
    }
}

/// `$C` as a column number, for whole-column references.
fn column_only(text: &str) -> Option<i32> {
    let text = text.trim_start_matches('$');
    if text.is_empty() || text.len() > 3 || !text.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    column_number(text).filter(|c| (1..=16_384).contains(c))
}

/// `$3` as a row number, for whole-row references.
fn row_only(text: &str) -> Option<i32> {
    let text = text.trim_start_matches('$');
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok().filter(|r| (1..=1_048_576).contains(r))
}

fn column_number(letters: &str) -> Option<i32> {
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some(letters.bytes().fold(0i32, |acc, b| acc * 26 + i32::from(b.to_ascii_uppercase() - b'A' + 1)))
}

fn scalar_of(operand: Operand) -> Option<Value> {
    match operand {
        Operand::Scalar(value) => Some(value),
        Operand::Cells(_) => None,
    }
}

fn arithmetic(left: Operand, right: Operand, op: impl Fn(f64, f64) -> Result<f64, &'static str>) -> Option<Operand> {
    let (a, b) = (scalar_of(left)?, scalar_of(right)?);
    let result = match (to_number(&a), to_number(&b)) {
        (Ok(x), Ok(y)) => match op(x, y) {
            Ok(n) if n.is_finite() => Value::Number(n),
            Ok(_) => Value::Error("#NUM!".to_owned()),
            Err(error) => Value::Error(error.to_owned()),
        },
        (Err(error), _) | (_, Err(error)) => error,
    };
    Some(Operand::Scalar(result))
}

fn map_number(operand: Operand, op: impl Fn(f64) -> Result<f64, &'static str>) -> Option<Operand> {
    let value = scalar_of(operand)?;
    let result = match to_number(&value) {
        Ok(x) => match op(x) {
            Ok(n) if n.is_finite() => Value::Number(n),
            Ok(_) => Value::Error("#NUM!".to_owned()),
            Err(error) => Value::Error(error.to_owned()),
        },
        Err(error) => error,
    };
    Some(Operand::Scalar(result))
}

fn concat(left: Operand, right: Operand) -> Option<Operand> {
    let (a, b) = (scalar_of(left)?, scalar_of(right)?);
    if let Value::Error(_) = a {
        return Some(Operand::Scalar(a));
    }
    if let Value::Error(_) = b {
        return Some(Operand::Scalar(b));
    }
    Some(Operand::Scalar(Value::Text(format!("{}{}", text_of(&a)?, text_of(&b)?))))
}

/// Text of a value for `&`. Numbers are not converted (their General format is not implemented).
fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.clone()),
        Value::Bool(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
        Value::Blank => Some(String::new()),
        Value::Number(_) | Value::Error(_) => None,
    }
}

/// SUM, AVERAGE, MIN, MAX and COUNT. Direct arguments count as Excel counts them; references count numbers only.
fn fold(name: &str, args: &[Operand]) -> Option<Operand> {
    let mut numbers = Vec::new();
    for arg in args {
        match arg {
            Operand::Scalar(value) => match value {
                Value::Error(_) if name == "COUNT" => return None,
                Value::Error(_) => return Some(Operand::Scalar(value.clone())),
                Value::Blank => {}
                Value::Bool(b) => numbers.push(if *b { 1.0 } else { 0.0 }),
                Value::Number(n) => numbers.push(*n),
                Value::Text(text) => match text.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() => numbers.push(n),
                    _ if name == "COUNT" => {}
                    _ => return None,
                },
            },
            Operand::Cells(items) => {
                for item in items {
                    match item {
                        Value::Error(_) if name == "COUNT" => {}
                        Value::Error(_) => return Some(Operand::Scalar(item.clone())),
                        Value::Number(n) => numbers.push(*n),
                        _ => {}
                    }
                }
            }
        }
    }
    let result = match name {
        "SUM" => numbers.iter().sum::<f64>(),
        "AVERAGE" if numbers.is_empty() => return Some(Operand::Scalar(Value::Error("#DIV/0!".to_owned()))),
        "AVERAGE" => numbers.iter().sum::<f64>() / numbers.len() as f64,
        "MIN" => numbers.iter().copied().reduce(f64::min).unwrap_or(0.0),
        "MAX" => numbers.iter().copied().reduce(f64::max).unwrap_or(0.0),
        "COUNT" => numbers.len() as f64,
        _ => return None,
    };
    Some(Operand::Scalar(Value::Number(result)))
}
