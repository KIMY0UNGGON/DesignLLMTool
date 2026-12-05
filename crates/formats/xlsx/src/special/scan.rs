//! Finds AGGREGATE and DOLLAR calls in formula text.

/// The functions this module computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Name {
    Aggregate,
    Dollar,
}

/// One call. `start..end` covers the function name (with any `_xlfn.` prefix) through the closing parenthesis.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Call {
    pub(super) name: Name,
    pub(super) start: usize,
    pub(super) end: usize,
    /// Byte ranges of the arguments, without surrounding spaces. Empty for `f()`.
    pub(super) args: Vec<(usize, usize)>,
}

/// Every call in `body`, nested calls included, ordered by start.
pub(super) fn find(body: &str) -> Vec<Call> {
    let bytes = body.as_bytes();
    let mut calls = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' || c == b'\'' {
            i = skip_quoted(bytes, i);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
                i += 1;
            }
            if bytes.get(i) == Some(&b'(') {
                if let Some(name) = name_of(&body[start..i]) {
                    if let Some(close) = closing(bytes, i) {
                        calls.push(Call { name, start, end: close + 1, args: arguments(bytes, i + 1, close) });
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    calls
}

fn name_of(word: &str) -> Option<Name> {
    let upper = word.to_ascii_uppercase();
    match upper.strip_prefix("_XLFN.").unwrap_or(upper.as_str()) {
        "AGGREGATE" => Some(Name::Aggregate),
        "DOLLAR" => Some(Name::Dollar),
        _ => None,
    }
}

/// Index after the closing quote of the string or quoted sheet name starting at `start`. A doubled quote stays inside.
fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// Index of the parenthesis closing the one at `open`.
fn closing(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_quoted(bytes, i);
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Argument spans between `from` and `to`, split at commas outside nested brackets and strings.
fn arguments(bytes: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    if from == to {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut depth = 0usize;
    let mut start = from;
    let mut i = from;
    while i < to {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_quoted(bytes, i);
                continue;
            }
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                spans.push(trim(bytes, start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    spans.push(trim(bytes, start, to));
    spans
}

fn trim(bytes: &[u8], mut start: usize, mut end: usize) -> (usize, usize) {
    while start < end && bytes[start] == b' ' {
        start += 1;
    }
    while end > start && bytes[end - 1] == b' ' {
        end -= 1;
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_top_level_and_nested_calls() {
        let calls = find("IFERROR(_xlfn.AGGREGATE(9, 6, A1:A3), DOLLAR(B1, 2))");
        let names: Vec<Name> = calls.iter().map(|c| c.name).collect();
        assert_eq!(names, vec![Name::Aggregate, Name::Dollar]);
        assert_eq!(&"IFERROR(_xlfn.AGGREGATE(9, 6, A1:A3), DOLLAR(B1, 2))"[calls[0].start..calls[0].end], "_xlfn.AGGREGATE(9, 6, A1:A3)");
        assert_eq!(calls[0].args.len(), 3);
    }

    #[test]
    fn ignores_names_inside_strings_and_sheet_names() {
        assert!(find("\"DOLLAR(1)\"&'AGGREGATE(x)'!A1").is_empty());
        assert_eq!(find("\"a,)\"&DOLLAR(1,2)").len(), 1);
    }

    #[test]
    fn empty_argument_lists_are_kept_as_empty_spans() {
        let calls = find("DOLLAR(1234.5,)");
        assert_eq!(calls[0].args.len(), 2);
        assert_eq!(calls[0].args[1], (14, 14));
        assert!(find("DOLLAR()")[0].args.is_empty());
    }
}
