//! Excel's prefixes for the functions added after Excel 2007 ([MS-XLSX] 2.2.2, "future functions"). The file stores
//! `XLOOKUP(...)` as `_xlfn.XLOOKUP(...)`, and the worksheet-only FILTER and SORT as `_xlfn._xlws.FILTER(...)`. Without
//! the prefix Excel reads the name as an unknown one and the cell shows #NAME?. The engine reads both forms (IronCalc's
//! parser drops the prefix), so the prefix is added only where a formula is written.

/// Future functions written with `_xlfn.`.
const FUTURE: &[&str] = &[
    "ACOT", "ACOTH", "AGGREGATE", "ANCHORARRAY", "ARABIC", "ARRAYTOTEXT", "BASE", "BETA.DIST", "BETA.INV", "BINOM.DIST",
    "BINOM.DIST.RANGE", "BINOM.INV", "BITAND", "BITLSHIFT", "BITOR", "BITRSHIFT", "BITXOR", "BYCOL", "BYROW", "CEILING.MATH",
    "CEILING.PRECISE", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST", "CHOOSECOLS", "CHOOSEROWS",
    "COMBINA", "CONCAT", "CONFIDENCE.NORM", "CONFIDENCE.T", "COT", "COTH", "COVARIANCE.P", "COVARIANCE.S", "CSC", "CSCH", "DAYS",
    "DECIMAL", "DROP", "ECMA.CEILING", "ENCODEURL", "ERF.PRECISE", "ERFC.PRECISE", "EXPAND", "EXPON.DIST", "F.DIST", "F.DIST.RT",
    "F.INV", "F.INV.RT", "F.TEST", "FIELDVALUE", "FILTERXML", "FLOOR.MATH", "FLOOR.PRECISE", "FORECAST.ETS", "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY", "FORECAST.ETS.STAT", "FORECAST.LINEAR", "FORMULATEXT", "GAMMA", "GAMMA.DIST", "GAMMA.INV",
    "GAMMALN.PRECISE", "GAUSS", "GROUPBY", "HSTACK", "HYPGEOM.DIST", "IFNA", "IFS", "IMAGE", "IMCOSH", "IMCOT", "IMCSC", "IMCSCH",
    "IMSEC", "IMSECH", "IMSINH", "IMTAN", "ISFORMULA", "ISO.CEILING", "ISOMITTED", "ISOWEEKNUM", "LAMBDA", "LET", "LOGNORM.DIST",
    "LOGNORM.INV", "MAKEARRAY", "MAP", "MAXIFS", "MINIFS", "MODE.MULT", "MODE.SNGL", "MUNIT", "NEGBINOM.DIST", "NETWORKDAYS.INTL",
    "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV", "NUMBERVALUE", "PDURATION", "PERCENTILE.EXC", "PERCENTILE.INC",
    "PERCENTOF", "PERCENTRANK.EXC", "PERCENTRANK.INC", "PERMUTATIONA", "PHI", "PIVOTBY", "POISSON.DIST", "QUARTILE.EXC",
    "QUARTILE.INC", "RANDARRAY", "RANK.AVG", "RANK.EQ", "REDUCE", "REGEXEXTRACT", "REGEXREPLACE", "REGEXTEST", "RRI", "SCAN", "SEC",
    "SECH", "SEQUENCE", "SHEET", "SHEETS", "SINGLE", "SKEW.P", "SORTBY", "STDEV.P", "STDEV.S", "STOCKHISTORY", "SWITCH", "T.DIST",
    "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TAKE", "TEXTAFTER", "TEXTBEFORE", "TEXTJOIN", "TEXTSPLIT", "TOCOL",
    "TOROW", "TRIMRANGE", "UNICHAR", "UNICODE", "UNIQUE", "VALUETOTEXT", "VAR.P", "VAR.S", "VSTACK", "WEBSERVICE", "WEIBULL.DIST",
    "WORKDAY.INTL", "WRAPCOLS", "WRAPROWS", "XLOOKUP", "XMATCH", "XOR", "Z.TEST",
];

/// Worksheet-only future functions, written with `_xlfn._xlws.`.
const WORKSHEET_ONLY: &[&str] = &["FILTER", "SORT"];

/// `name` without Excel's `_xlfn.` or `_xlfn._xlws.` prefix (in any letter case).
pub(crate) fn bare(name: &str) -> &str {
    let after_fn = strip_prefix_ignoring_case(name, "_xlfn.").unwrap_or(name);
    strip_prefix_ignoring_case(after_fn, "_xlws.").unwrap_or(after_fn)
}

fn strip_prefix_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len()).filter(|head| head.eq_ignore_ascii_case(prefix)).map(|_| &text[prefix.len()..])
}

/// The prefix Excel writes before a call of `name`: `None` for a function of Excel 2007 or earlier, an unknown name, and a
/// name that already carries an `_xl` prefix.
fn prefix_of(name: &str) -> Option<&'static str> {
    let upper = name.to_ascii_uppercase();
    if upper.starts_with("_XL") {
        None
    } else if WORKSHEET_ONLY.contains(&upper.as_str()) {
        Some("_xlfn._xlws.")
    } else if FUTURE.contains(&upper.as_str()) {
        Some("_xlfn.")
    } else {
        None
    }
}

/// `formula` (without the leading `=`) with Excel's prefix before each call of a future function that has none. Text in
/// strings, quoted sheet names and brackets (structured and external references), and a name that is not called, stay as
/// they are.
pub(crate) fn with_prefixes(formula: &str) -> String {
    let mut out = String::with_capacity(formula.len());
    let mut rest = formula;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '"' | '\'' => quoted_len(rest, c),
            '[' => bracket_len(rest),
            c if c.is_ascii_digit() => rest.find(|ch: char| !(ch.is_alphanumeric() || ch == '.')).unwrap_or(rest.len()),
            c if c.is_alphabetic() || c == '_' || c == '\\' => {
                let len = rest.find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '.' | '\\'))).unwrap_or(rest.len());
                if rest[len..].starts_with('(') {
                    if let Some(prefix) = prefix_of(&rest[..len]) {
                        out.push_str(prefix);
                    }
                }
                len
            }
            c => c.len_utf8(),
        };
        out.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    out
}

/// Length of the string or quoted name at the start of `text`, closing quote included. A doubled quote stays inside.
fn quoted_len(text: &str, quote: char) -> usize {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, ch)) = chars.next() {
        if ch == quote {
            if chars.peek().is_some_and(|(_, next)| *next == quote) {
                chars.next();
                continue;
            }
            return at + ch.len_utf8();
        }
    }
    text.len()
}

/// Length of the bracketed reference at the start of `text`, nested brackets included. `'` escapes the next character, as
/// in a structured reference (`Table1[a'[b']`).
fn bracket_len(text: &str) -> usize {
    let mut depth = 0usize;
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\'' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn future_functions_take_their_prefix_once() {
        assert_eq!(with_prefixes("XLOOKUP(1,A1:A3,B1:B3)"), "_xlfn.XLOOKUP(1,A1:A3,B1:B3)");
        assert_eq!(with_prefixes("IFS(A1>0,\"IFS(\",TRUE,TEXTJOIN(\",\",TRUE,B1:B2))"), "_xlfn.IFS(A1>0,\"IFS(\",TRUE,_xlfn.TEXTJOIN(\",\",TRUE,B1:B2))");
        assert_eq!(with_prefixes("stdev.s(A1:A9)+SUM(A1)"), "_xlfn.stdev.s(A1:A9)+SUM(A1)");
        assert_eq!(with_prefixes("FILTER(A1:B9,A1:A9>1)"), "_xlfn._xlws.FILTER(A1:B9,A1:A9>1)");
        assert_eq!(with_prefixes("SORT(A1:A9)"), "_xlfn._xlws.SORT(A1:A9)");
        let once = with_prefixes("_xlfn.XLOOKUP(1,A1:A3,B1:B3)+_xlfn._xlws.FILTER(A1:A2,B1:B2)");
        assert_eq!(once, "_xlfn.XLOOKUP(1,A1:A3,B1:B3)+_xlfn._xlws.FILTER(A1:A2,B1:B2)");
    }

    #[test]
    fn names_strings_sheets_and_brackets_are_left_alone() {
        for formula in ["SUM(A1:A3)", "XLOOKUP+1", "'XLOOKUP(x'!A1", "\"XLOOKUP(\"", "Table1[XLOOKUP(]", "Table1[a'[XOR(]", "MyXOR(1)", "1.5E+3"] {
            assert_eq!(with_prefixes(formula), formula);
        }
    }

    #[test]
    fn bare_drops_either_prefix() {
        assert_eq!(bare("_xlfn.AGGREGATE"), "AGGREGATE");
        assert_eq!(bare("_XLFN._XLWS.FILTER"), "FILTER");
        assert_eq!(bare("DOLLAR"), "DOLLAR");
        assert_eq!(bare("_xl"), "_xl");
    }
}
