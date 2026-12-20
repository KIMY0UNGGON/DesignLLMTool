//! The plan of each rule kind and the cells it matches: `cellIs`, text, top/bottom, average, duplicates, expressions,
//! colour scales, data bars and icon sets.

use super::*;

#[derive(Debug, Clone)]
pub(super) enum Plan {
    CellIs { op: CellOp, operands: Vec<Expr> },
    Text { op: TextOp, text: String },
    Expression { expr: Expr },
    TopBottom { bottom: bool, percent: bool, rank: u32 },
    AboveAverage { above: bool, equal: bool, std_dev: u32 },
    Duplicate { unique: bool },
    ColorScale { cuts: Vec<Cut>, colors: Vec<[u8; 3]> },
    DataBar { min: Cut, max: Cut, color: String, show_value: bool, options: Option<WorkbookDataBarOptions> },
    IconSet { set: String, cuts: Vec<Cut>, reverse: bool, show_value: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CellOp {
    Less,
    LessEq,
    Equal,
    NotEqual,
    GreaterEq,
    Greater,
    Between,
    NotBetween,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextOp {
    Contains,
    NotContains,
    Begins,
    Ends,
}

/// A threshold of a colour scale, data bar or icon set.
#[derive(Debug, Clone)]
pub(super) enum Cut {
    Min,
    Max,
    Num(f64),
    /// 0 to 100, of the range between its lowest and highest values.
    Percent(f64),
    /// 0 to 100, PERCENTILE.INC.
    Percentile(f64),
    Formula(Expr),
}

/// What a matching rule does to one cell.
pub(super) enum Effect {
    Format,
    Scale(String),
    Bar(DataBarMark),
    Icon(IconMark),
}

pub(super) fn plan_for(kind: &WorkbookCfKind) -> Result<Plan, Unsupported> {
    Ok(match kind {
        WorkbookCfKind::CellIs { operator, formulas } => {
            let op = cell_op(operator)?;
            let needed = if matches!(op, CellOp::Between | CellOp::NotBetween) { 2 } else { 1 };
            if formulas.len() < needed {
                return Err(Unsupported);
            }
            let operands = formulas.iter().take(needed).map(|text| parse_formula(text)).collect::<Result<Vec<_>, _>>()?;
            Plan::CellIs { op, operands }
        }
        WorkbookCfKind::Text { operator, text } => Plan::Text { op: text_op(operator)?, text: text.clone() },
        WorkbookCfKind::Expression { formula } => Plan::Expression { expr: parse_formula(formula)? },
        WorkbookCfKind::TopBottom { bottom, percent, rank } => Plan::TopBottom { bottom: *bottom, percent: *percent, rank: *rank },
        WorkbookCfKind::AboveAverage { above, equal_average, std_dev } => {
            Plan::AboveAverage { above: *above, equal: *equal_average, std_dev: *std_dev }
        }
        WorkbookCfKind::Duplicate { unique } => Plan::Duplicate { unique: *unique },
        WorkbookCfKind::ColorScale { points, colors } => {
            if !(2..=3).contains(&points.len()) || points.len() != colors.len() {
                return Err(Unsupported);
            }
            let cuts = points.iter().map(parse_cut).collect::<Result<Vec<_>, _>>()?;
            let colors = colors.iter().map(|text| parse_color(text)).collect::<Result<Vec<_>, _>>()?;
            Plan::ColorScale { cuts, colors }
        }
        WorkbookCfKind::DataBar { min, max, color, show_value, options } => Plan::DataBar {
            min: parse_cut(min)?,
            max: parse_cut(max)?,
            color: hex_string(parse_color(color)?),
            show_value: *show_value,
            options: options.clone(),
        },
        WorkbookCfKind::IconSet { set, points, reverse, show_value } => {
            if points.len() < 2 {
                return Err(Unsupported);
            }
            let cuts = points.iter().map(parse_cut).collect::<Result<Vec<_>, _>>()?;
            Plan::IconSet { set: set.clone(), cuts, reverse: *reverse, show_value: *show_value }
        }
        // timePeriod depends on today's date and is not evaluated.
        WorkbookCfKind::TimePeriod { .. } => return Err(Unsupported),
    })
}

pub(super) fn cell_op(name: &str) -> Result<CellOp, Unsupported> {
    Ok(match name {
        "lessThan" => CellOp::Less,
        "lessThanOrEqual" => CellOp::LessEq,
        "equal" => CellOp::Equal,
        "notEqual" => CellOp::NotEqual,
        "greaterThanOrEqual" => CellOp::GreaterEq,
        "greaterThan" => CellOp::Greater,
        "between" => CellOp::Between,
        "notBetween" => CellOp::NotBetween,
        _ => return Err(Unsupported),
    })
}

pub(super) fn text_op(name: &str) -> Result<TextOp, Unsupported> {
    Ok(match name {
        "containsText" => TextOp::Contains,
        "notContainsText" | "notContains" => TextOp::NotContains,
        "beginsWith" => TextOp::Begins,
        "endsWith" => TextOp::Ends,
        _ => return Err(Unsupported),
    })
}

pub(super) fn parse_cut(point: &WorkbookCfPoint) -> Result<Cut, Unsupported> {
    let number = || point.value.trim().parse::<f64>().ok().filter(|n| n.is_finite()).ok_or(Unsupported);
    Ok(match point.kind.as_str() {
        "min" => Cut::Min,
        "max" => Cut::Max,
        "num" => Cut::Num(number()?),
        "percent" => Cut::Percent(in_hundred(number()?)?),
        "percentile" => Cut::Percentile(in_hundred(number()?)?),
        "formula" => Cut::Formula(parse_formula(&point.value)?),
        _ => return Err(Unsupported),
    })
}

pub(super) fn in_hundred(p: f64) -> Result<f64, Unsupported> {
    if (0.0..=100.0).contains(&p) {
        Ok(p)
    } else {
        Err(Unsupported)
    }
}

/// `#RRGGBB`, `RRGGBB` or `AARRGGBB` to channels (`contracts::color::parse_argb`).
pub(super) fn parse_color(text: &str) -> Result<[u8; 3], Unsupported> {
    designllm_contracts::color::parse_argb(text.trim().trim_start_matches('#')).ok_or(Unsupported)
}

pub(super) fn run_plan(rule: &Prepared, grid: &dyn CfGrid) -> Vec<((u32, u32), Effect)> {
    match &rule.plan {
        Plan::CellIs { op, operands } => rule
            .cells
            .iter()
            .filter_map(|&cell| {
                let ctx = Ctx { grid, anchor: rule.anchor, target: cell };
                let value = cell_val(grid.value(cell.0, cell.1));
                let ops: Vec<Val> = operands.iter().map(|expr| eval(expr, &ctx)).collect();
                cell_is(*op, &value, &ops).then_some((cell, Effect::Format))
            })
            .collect(),
        Plan::Text { op, text } => rule
            .cells
            .iter()
            .filter_map(|&cell| {
                let value = cell_val(grid.value(cell.0, cell.1));
                text_matches(*op, text, &value).then_some((cell, Effect::Format))
            })
            .collect(),
        Plan::Expression { expr } => rule
            .cells
            .iter()
            .filter_map(|&cell| {
                let ctx = Ctx { grid, anchor: rule.anchor, target: cell };
                truthy(&eval(expr, &ctx)).then_some((cell, Effect::Format))
            })
            .collect(),
        Plan::TopBottom { bottom, percent, rank } => {
            let nums = numeric_cells(grid, &rule.cells);
            let n = nums.len();
            if n == 0 || *rank == 0 {
                return Vec::new();
            }
            let counted = if *percent {
                ((n as u64 * u64::from(*rank)) / 100).max(1) as usize
            } else {
                *rank as usize
            };
            let k = counted.min(n);
            let sorted = sorted_values(&nums);
            let threshold = if *bottom { sorted[k - 1] } else { sorted[n - k] };
            nums.into_iter()
                .filter(|(_, v)| if *bottom { *v <= threshold } else { *v >= threshold })
                .map(|(cell, _)| (cell, Effect::Format))
                .collect()
        }
        Plan::AboveAverage { above, equal, std_dev } => {
            let nums = numeric_cells(grid, &rule.cells);
            if nums.is_empty() {
                return Vec::new();
            }
            let n = nums.len() as f64;
            let mean = nums.iter().map(|(_, v)| *v).sum::<f64>() / n;
            let tol = 1e-9 * mean.abs().max(1.0);
            let spread = if *std_dev > 0 {
                let variance = nums.iter().map(|(_, v)| (*v - mean) * (*v - mean)).sum::<f64>() / n;
                f64::from(*std_dev) * variance.sqrt()
            } else {
                0.0
            };
            let hit = |v: f64| -> bool {
                if *std_dev > 0 {
                    // The deviation rule includes the boundary (checked in Excel with a value exactly one deviation away).
                    if *above {
                        v >= mean + spread - tol
                    } else {
                        v <= mean - spread + tol
                    }
                } else if *above {
                    if *equal {
                        v >= mean - tol
                    } else {
                        v > mean + tol
                    }
                } else if *equal {
                    v <= mean + tol
                } else {
                    v < mean - tol
                }
            };
            nums.into_iter().filter(|(_, v)| hit(*v)).map(|(cell, _)| (cell, Effect::Format)).collect()
        }
        Plan::Duplicate { unique } => {
            let keys: Vec<Option<DupKey>> = rule
                .cells
                .iter()
                .map(|&(row, col)| dup_key(&cell_val(grid.value(row, col))))
                .collect();
            let mut counts: HashMap<DupKey, usize> = HashMap::new();
            for key in keys.iter().flatten() {
                *counts.entry(key.clone()).or_insert(0) += 1;
            }
            rule.cells
                .iter()
                .zip(keys.iter())
                .filter_map(|(&cell, key)| {
                    let key = key.as_ref()?;
                    let count = *counts.get(key)?;
                    let hit = if *unique { count == 1 } else { count >= 2 };
                    hit.then_some((cell, Effect::Format))
                })
                .collect()
        }
        Plan::ColorScale { cuts, colors } => {
            let nums = numeric_cells(grid, &rule.cells);
            let sorted = sorted_values(&nums);
            let Some(stops) = cut_values(cuts, &sorted, rule.anchor, grid) else {
                return Vec::new();
            };
            nums.into_iter()
                .map(|(cell, v)| (cell, Effect::Scale(hex_string(interpolate(v, &stops, colors)))))
                .collect()
        }
        Plan::DataBar { min, max, color, show_value, options } => {
            let nums = numeric_cells(grid, &rule.cells);
            let sorted = sorted_values(&nums);
            let (Some(lo), Some(hi)) = (cut_value(min, &sorted, rule.anchor, grid), cut_value(max, &sorted, rule.anchor, grid))
            else {
                return Vec::new();
            };
            nums.into_iter()
                .map(|(cell, v)| {
                    let default_options = WorkbookDataBarOptions::default();
                    let options = options.as_ref().unwrap_or(&default_options);
                    let normalized = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.5 };
                    let axis = match options.axis {
                        WorkbookDataBarAxis::NoAxis => None,
                        WorkbookDataBarAxis::Midpoint => Some(0.5),
                        WorkbookDataBarAxis::Automatic if hi > lo => Some((-lo / (hi - lo)).clamp(0.0, 1.0)),
                        WorkbookDataBarAxis::Automatic => Some(if hi < 0.0 { 1.0 } else { 0.0 }),
                    };
                    let end = match options.axis {
                        WorkbookDataBarAxis::Midpoint => 0.5 + 0.5 * (v / lo.abs().max(hi.abs()).max(f64::EPSILON)).clamp(-1.0, 1.0),
                        _ => normalized,
                    };
                    let origin = axis.unwrap_or(0.0);
                    let negative = v < 0.0;
                    let color = if negative { options.negative_fill_color.clone().unwrap_or_else(|| color.clone()) } else { color.clone() };
                    let border_color = if negative { options.negative_border_color.clone().or_else(|| options.border_color.clone()) } else { options.border_color.clone() };
                    (cell, Effect::Bar(DataBarMark { start: origin.min(end), fraction: (origin - end).abs(), color, show_value: *show_value, gradient: options.gradient, border_color, axis: axis.map(|position| (position, options.axis_color.clone().unwrap_or_else(|| "#000000".into()))) }))
                })
                .collect()
        }
        Plan::IconSet { set, cuts, reverse, show_value } => {
            let nums = numeric_cells(grid, &rule.cells);
            let sorted = sorted_values(&nums);
            let Some(stops) = cut_values(cuts, &sorted, rule.anchor, grid) else {
                return Vec::new();
            };
            let count = stops.len();
            nums.into_iter()
                .map(|(cell, v)| {
                    let reached = stops[1..].iter().filter(|&&t| v >= t - 1e-9 * t.abs().max(1.0)).count();
                    let index = if *reverse { count - 1 - reached } else { reached };
                    let mark = IconMark { set: set.clone(), index: index as u32, count: count as u32, show_value: *show_value };
                    (cell, Effect::Icon(mark))
                })
                .collect()
        }
    }
}

/// Identity of a value for duplicate counting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum DupKey {
    Number(u64),
    Text(String),
}

pub(super) fn dup_key(value: &Val) -> Option<DupKey> {
    match value {
        Val::Num(n) => Some(DupKey::Number(canonical_bits(*n))),
        Val::Text(s) => Some(match s.parse::<f64>() {
            Ok(n) if n.is_finite() => DupKey::Number(canonical_bits(n)),
            _ => DupKey::Text(s.to_lowercase()),
        }),
        Val::Bool(b) => Some(DupKey::Text(if *b { "true" } else { "false" }.to_string())),
        Val::Blank | Val::Err(_) => None,
    }
}

pub(super) fn canonical_bits(n: f64) -> u64 {
    if n == 0.0 {
        0.0f64.to_bits()
    } else {
        n.to_bits()
    }
}

/// Whether a `cellIs` rule matches the cell value. Errors never match.
pub(super) fn cell_is(op: CellOp, value: &Val, ops: &[Val]) -> bool {
    if matches!(value, Val::Err(_)) || ops.iter().any(|v| matches!(v, Val::Err(_))) {
        return false;
    }
    let Some(first) = ops.first() else { return false };
    match op {
        CellOp::Less => compare(value, first) == Ordering::Less,
        CellOp::LessEq => compare(value, first) != Ordering::Greater,
        CellOp::Equal => compare(value, first) == Ordering::Equal,
        CellOp::NotEqual => compare(value, first) != Ordering::Equal,
        CellOp::GreaterEq => compare(value, first) != Ordering::Less,
        CellOp::Greater => compare(value, first) == Ordering::Greater,
        CellOp::Between | CellOp::NotBetween => {
            let Some(second) = ops.get(1) else { return false };
            let (lo, hi) = if compare(first, second) == Ordering::Greater { (second, first) } else { (first, second) };
            let inside = compare(value, lo) != Ordering::Less && compare(value, hi) != Ordering::Greater;
            if op == CellOp::Between {
                inside
            } else {
                !inside
            }
        }
    }
}

/// Whether a text rule matches the cell value. An error cell has no text, so only `notContainsText` matches it.
pub(super) fn text_matches(op: TextOp, pattern: &str, value: &Val) -> bool {
    let Ok(text) = to_text(value) else {
        return op == TextOp::NotContains;
    };
    match op {
        TextOp::Contains => wildcard_contains(pattern, &text),
        TextOp::NotContains => !wildcard_contains(pattern, &text),
        TextOp::Begins => fold_chars(&text).starts_with(&fold_chars(pattern)),
        TextOp::Ends => fold_chars(&text).ends_with(&fold_chars(pattern)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Wild {
    Lit(char),
    One,
    Many,
}

/// SEARCH semantics: whether `pattern`, with `*`, `?` and `~` escapes, matches some part of `text`. Case-insensitive.
pub(super) fn wildcard_contains(pattern: &str, text: &str) -> bool {
    let mut parts: Vec<Wild> = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '~' => match chars.peek().copied() {
                Some(next @ ('*' | '?' | '~')) => {
                    chars.next();
                    parts.push(Wild::Lit(next));
                }
                _ => parts.push(Wild::Lit('~')),
            },
            '*' => {
                if parts.last() != Some(&Wild::Many) {
                    parts.push(Wild::Many);
                }
            }
            '?' => parts.push(Wild::One),
            other => parts.extend(fold_chars(&other.to_string()).into_iter().map(Wild::Lit)),
        }
    }
    let text_chars = fold_chars(text);
    let n = text_chars.len();
    // next[j]: the parts from the current index match some prefix of text[j..].
    let mut next = vec![true; n + 1];
    for part in parts.iter().rev() {
        let mut cur = vec![false; n + 1];
        for j in (0..=n).rev() {
            cur[j] = match *part {
                Wild::Lit(c) => j < n && text_chars[j] == c && next[j + 1],
                Wild::One => j < n && next[j + 1],
                Wild::Many => next[j] || (j < n && cur[j + 1]),
            };
        }
        next = cur;
    }
    next.iter().any(|&matched| matched)
}

pub(super) fn fold_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(|c| c.to_lowercase()).collect()
}
