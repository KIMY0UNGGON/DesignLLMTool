//! AGGREGATE: functions 1-19 with options 0-7, in reference form (1-13) and array form (14-19).
//!
//! Options: 4 ignores nothing; 0 to 3 skip formulas that contain SUBTOTAL or AGGREGATE; 1, 3, 5 and 7 skip hidden
//! rows; 2, 3, 6 and 7 skip error values. Results are checked against Excel for empty, single-value, text, and
//! boolean ranges in `truth/excel_truth.tsv`.

use std::collections::HashMap;

use super::expr::{self, Area, Sheets, Value};

/// The result of `AGGREGATE(args…)`, or `None` when the arguments cannot be evaluated here.
pub(super) fn compute(sheets: &dyn Sheets, sheet: u32, args: &[String]) -> Option<Value> {
    if args.len() < 2 {
        return None;
    }
    let function = match expr::number(sheets, sheet, &args[0])? {
        Ok(n) => n.trunc(),
        Err(error) => return Some(error),
    };
    let option = match expr::number(sheets, sheet, &args[1])? {
        Ok(n) => n.trunc(),
        Err(error) => return Some(error),
    };
    if !(1.0..=19.0).contains(&function) || !(0.0..=7.0).contains(&option) {
        return Some(error("#VALUE!"));
    }
    let (function, option) = (function as u8, option as u8);
    if function <= 13 {
        if args.len() < 3 {
            return None;
        }
        let mut items = Vec::new();
        let mut invalid = None;
        for text in &args[2..] {
            match sources(sheets, sheet, text, option, true)? {
                Ok(values) => items.extend(values),
                Err(Value::Error(e)) if e == "#VALUE!" => invalid = Some(error("#VALUE!")),
                Err(error) => return Some(error),
            }
        }
        invalid.or_else(|| Some(aggregate(function, &items, None)))
    } else {
        // Excel returns #VALUE! when the array form has no `k`.
        if args.len() == 3 {
            return Some(error("#VALUE!"));
        }
        if args.len() != 4 {
            return None;
        }
        let items = match sources(sheets, sheet, &args[2], option, false)? {
            Ok(values) => values,
            Err(error) => return Some(error),
        };
        let k = match expr::number(sheets, sheet, &args[3])? {
            Ok(k) => k,
            Err(error) => return Some(error),
        };
        Some(aggregate(function, &items, Some(k)))
    }
}

/// Functions 1–13 need references. Array-form functions also accept array constants.
fn sources(sheets: &dyn Sheets, sheet: u32, text: &str, option: u8, reference_form: bool) -> Option<Result<Vec<Value>, Value>> {
    if reference_form {
        return match expr::reference_expression(sheets, sheet, text)? {
            Ok(area) => Some(Ok(area_values(sheets, area, option)?)),
            Err(error) => Some(Err(error)),
        };
    }
    if let Some(area) = expr::reference(sheets, sheet, text) {
        return Some(Ok(area_values(sheets, area, option)?));
    }
    Some(Ok(expr::constant(text)?))
}

/// Cells of a reference that the option keeps, in row-major order.
fn area_values(sheets: &dyn Sheets, area: Area, option: u8) -> Option<Vec<Value>> {
    let skip_hidden = matches!(option, 1 | 3 | 5 | 7);
    let skip_errors = matches!(option, 2 | 3 | 6 | 7);
    let skip_nested = matches!(option, 0..=3);
    let mut values = Vec::new();
    for row in area.top..=area.bottom {
        if skip_hidden && sheets.row_hidden(area.sheet, row) {
            continue;
        }
        for column in area.left..=area.right {
            if skip_nested && sheets.formula(area.sheet, row, column).is_some_and(|formula| is_nested(&formula)) {
                continue;
            }
            let value = sheets.value(area.sheet, row, column)?;
            if skip_errors && matches!(value, Value::Error(_)) {
                continue;
            }
            values.push(value);
        }
    }
    Some(values)
}

fn is_nested(formula: &str) -> bool {
    let upper = formula.to_ascii_uppercase();
    upper.contains("SUBTOTAL(") || upper.contains("AGGREGATE(")
}

/// The function applied to the kept values. `k` is the last argument of the array form.
fn aggregate(function: u8, items: &[Value], k: Option<f64>) -> Value {
    match function {
        2 => return number(items.iter().filter(|v| matches!(v, Value::Number(_))).count() as f64),
        3 => return number(items.iter().filter(|v| !matches!(v, Value::Blank)).count() as f64),
        _ => {}
    }
    if let Some(Value::Error(first)) = items.iter().find(|v| matches!(v, Value::Error(_))) {
        return Value::Error(first.clone());
    }
    let ordered: Vec<f64> = items
        .iter()
        .filter_map(|v| match v {
            Value::Number(n) => Some(*n),
            _ => None,
        })
        .collect();
    let mut sorted = ordered.clone();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    match function {
        1 if n == 0 => error("#DIV/0!"),
        1 => number(sorted.iter().sum::<f64>() / n as f64),
        4 => number(sorted.last().copied().unwrap_or(0.0)),
        5 => number(sorted.first().copied().unwrap_or(0.0)),
        6 => number(if n == 0 { 0.0 } else { sorted.iter().product() }),
        7 if n < 2 => error("#DIV/0!"),
        7 => number(variance(&sorted, true).sqrt()),
        8 if n == 0 => error("#DIV/0!"),
        8 => number(variance(&sorted, false).sqrt()),
        9 => number(sorted.iter().sum()),
        10 if n < 2 => error("#DIV/0!"),
        10 => number(variance(&sorted, true)),
        11 if n == 0 => error("#DIV/0!"),
        11 => number(variance(&sorted, false)),
        12 if n == 0 => error("#NUM!"),
        12 => number(if n % 2 == 1 { sorted[n / 2] } else { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 }),
        13 => match mode(&ordered) {
            Some(value) => number(value),
            None => error("#N/A"),
        },
        14..=19 => k_based(function, &sorted, k.unwrap_or(f64::NAN)),
        _ => error("#VALUE!"),
    }
}

/// LARGE, SMALL, PERCENTILE and QUARTILE (both INC and EXC). `sorted` is ascending.
fn k_based(function: u8, sorted: &[f64], k: f64) -> Value {
    let n = sorted.len();
    let fail = || error("#NUM!");
    match function {
        14 => {
            let k = k.trunc();
            if n == 0 || !(k >= 1.0 && k <= n as f64) {
                return fail();
            }
            number(sorted[n - k as usize])
        }
        15 => {
            let k = k.trunc();
            if n == 0 || !(k >= 1.0 && k <= n as f64) {
                return fail();
            }
            number(sorted[k as usize - 1])
        }
        16 if n == 0 || !(0.0..=1.0).contains(&k) => fail(),
        16 => number(percentile_inc(sorted, k)),
        17 => {
            let quartile = k.trunc();
            if n == 0 || !(0.0..=4.0).contains(&quartile) {
                return fail();
            }
            number(percentile_inc(sorted, quartile / 4.0))
        }
        18 if n == 0 || !(k > 0.0 && k < 1.0) => fail(),
        18 => percentile_exc(sorted, k).map_or_else(fail, number),
        19 => {
            let quartile = k.trunc();
            if n == 0 || !(1.0..=3.0).contains(&quartile) {
                return fail();
            }
            percentile_exc(sorted, quartile / 4.0).map_or_else(fail, number)
        }
        _ => error("#VALUE!"),
    }
}

/// PERCENTILE.INC: linear interpolation between the ranks `p × (n − 1)`.
fn percentile_inc(sorted: &[f64], p: f64) -> f64 {
    let rank = p * (sorted.len() - 1) as f64;
    let low = rank.floor() as usize;
    let fraction = rank - low as f64;
    if low + 1 < sorted.len() {
        sorted[low] + fraction * (sorted[low + 1] - sorted[low])
    } else {
        sorted[low]
    }
}

/// PERCENTILE.EXC: interpolation at the 1-based rank `p × (n + 1)`. `None` when the rank is outside 1..=n.
fn percentile_exc(sorted: &[f64], p: f64) -> Option<f64> {
    let rank = p * (sorted.len() + 1) as f64;
    if rank < 1.0 || rank > sorted.len() as f64 {
        return None;
    }
    let low = rank.floor() as usize;
    let fraction = rank - low as f64;
    let below = sorted[low - 1];
    if low < sorted.len() {
        Some(below + fraction * (sorted[low] - below))
    } else {
        Some(below)
    }
}

/// Sample (`n − 1`) or population (`n`) variance.
fn variance(values: &[f64], sample: bool) -> f64 {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let squares: f64 = values.iter().map(|x| (x - mean) * (x - mean)).sum();
    squares / if sample { n - 1.0 } else { n }
}

/// The most frequent value; on a tie, the one that appears first. `None` when no value repeats.
fn mode(ordered: &[f64]) -> Option<f64> {
    let mut counts: HashMap<u64, (usize, usize)> = HashMap::new();
    for (index, value) in ordered.iter().enumerate() {
        // `+ 0.0` turns -0.0 into 0.0 so that equal numbers share a key.
        counts.entry((value + 0.0).to_bits()).or_insert((0, index)).0 += 1;
    }
    counts
        .into_iter()
        .filter(|(_, (count, _))| *count >= 2)
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1)))
        .map(|(bits, _)| f64::from_bits(bits))
}

fn number(value: f64) -> Value {
    if value.is_finite() { Value::Number(value) } else { error("#NUM!") }
}

fn error(text: &str) -> Value {
    Value::Error(text.to_owned())
}
