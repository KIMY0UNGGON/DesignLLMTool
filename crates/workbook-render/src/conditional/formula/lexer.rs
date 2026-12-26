//! Formula text to tokens. A cell reference is checked against the sheet bounds here.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::conditional) enum Tok {
    Num(f64),
    Str(String),
    Bool(bool),
    Word(String),
    Cell { row: i64, col: i64, abs_row: bool, abs_col: bool },
    Op(&'static str),
}

pub(in crate::conditional) fn tokenize(text: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = text.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let literal: String = chars[start..i].iter().collect();
            toks.push(Tok::Num(literal.parse::<f64>().ok()?));
            continue;
        }
        if c == '"' {
            i += 1;
            let mut text = String::new();
            loop {
                let ch = *chars.get(i)?;
                i += 1;
                if ch == '"' {
                    if chars.get(i) == Some(&'"') {
                        text.push('"');
                        i += 1;
                        continue;
                    }
                    break;
                }
                text.push(ch);
            }
            toks.push(Tok::Str(text));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '$' || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '$' | '_' | '.')) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let mut k = i;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if chars.get(k) == Some(&'(') {
                toks.push(Tok::Word(word));
                continue;
            }
            if let Some(cell) = cell_token(&word) {
                toks.push(cell);
                continue;
            }
            match word.to_ascii_uppercase().as_str() {
                "TRUE" => toks.push(Tok::Bool(true)),
                "FALSE" => toks.push(Tok::Bool(false)),
                _ => return None,
            }
            continue;
        }
        let next = chars.get(i + 1).copied();
        let op: &'static str = match (c, next) {
            ('<', Some('>')) => "<>",
            ('<', Some('=')) => "<=",
            ('>', Some('=')) => ">=",
            ('+', _) => "+",
            ('-', _) => "-",
            ('*', _) => "*",
            ('/', _) => "/",
            ('^', _) => "^",
            ('&', _) => "&",
            ('=', _) => "=",
            ('<', _) => "<",
            ('>', _) => ">",
            ('(', _) => "(",
            (')', _) => ")",
            (':', _) => ":",
            (',', _) => ",",
            _ => return None,
        };
        i += op.chars().count();
        toks.push(Tok::Op(op));
    }
    Some(toks)
}

/// `B3`, `$B3`, `B$3` or `$B$3` as a cell token. Anything else is not a cell.
pub(in crate::conditional) fn cell_token(word: &str) -> Option<Tok> {
    let (abs_col, rest) = match word.strip_prefix('$') {
        Some(stripped) => (true, stripped),
        None => (false, word),
    };
    let letters_end = rest.find(|ch: char| !ch.is_ascii_alphabetic())?;
    if letters_end == 0 {
        return None;
    }
    let (letters, tail) = rest.split_at(letters_end);
    let (abs_row, digits) = match tail.strip_prefix('$') {
        Some(stripped) => (true, stripped),
        None => (false, tail),
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let col = column_index(letters)?;
    let row: u32 = digits.parse().ok()?;
    if !(1..=MAX_ROW).contains(&row) {
        return None;
    }
    Some(Tok::Cell { row: i64::from(row), col: i64::from(col), abs_row, abs_col })
}
