//! Conditional formats for the workbook print layout (X5-E).
//!
//! [`evaluate`] turns a worksheet's conditional-format blocks into the overrides a page paints for each cell: format
//! changes, colour-scale fills, data bars and icons. It is pure: cell values come from [`CfGrid`], and nothing is read
//! from files, assets or the renderer. No xlsx types are used.
//!
//! The rules follow Excel 16, as checked through Excel COM:
//! - Rules run in ascending priority. Each property keeps the value of the highest-priority rule that sets it. A colour
//!   scale and a format fill share the background, so at most one of `fill` and `scale_fill` is set.
//! - `stopIfTrue` ends evaluation for a cell once its rule matches.
//! - Top or bottom N: the count is `max(1, floor(numeric cells * N / 100))` for percent, else `min(N, numeric cells)`.
//!   Every cell that ties with the last counted value matches. Text and blank cells are ignored.
//! - Above or below average ignores text and blank cells. A standard-deviation rule uses the population deviation and
//!   includes the boundary.
//! - Duplicate values compare text case-insensitively, and text that reads as a number equals that number. Blank cells
//!   never match.
//! - Thresholds: `percentile` is PERCENTILE.INC; `percent` is min + (max - min) * p / 100. Colours interpolate linearly
//!   in RGB and round half up. On a white-black-white scale, Excel is one unit lower in 7 of 9 channels above the
//!   midpoint; that is not replicated.
//! - Data bar `min` and `max` are the lowest and highest numeric values. When they are equal, the bar is half the cell.
//! - An icon is reached when the value is greater than or equal to its threshold.
//! - `cellIs`: a blank cell counts as 0 against a number and as "" against text. Text sorts after numbers. Text equality
//!   is case-insensitive. `between` takes its bounds in either order. Error values never match.
//! - `containsText` and `notContainsText` use SEARCH semantics (`*`, `?` and `~` are wildcards). `notContainsText` also
//!   matches blank and error cells. `beginsWith` and `endsWith` compare case-insensitively, without wildcards.
//! - `expression` matches when its formula gives TRUE or a non-zero number. Text, blank and error results do not match.
//! - Rules this module cannot evaluate (timePeriod, unknown operators or functions, range or cross-sheet references,
//!   invalid colours) match no cell. `evaluate_detailed` counts them.

use crate::geometry::{column_index, parse_range, Span, MAX_COLUMN, MAX_ROW};
use designllm_contracts::{WorkbookCfKind, WorkbookCfPoint, WorkbookConditionalFormat, WorkbookDxf};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A cell value as the evaluator reads it. `Error` carries the error text, such as `#N/A`.
#[derive(Debug, Clone, PartialEq)]
pub enum CfValue {
    Blank,
    Number(f64),
    Text(String),
    Error(String),
}

/// Cell values for the evaluator. `row` and `col` are 1-based, like A1 references.
pub trait CfGrid {
    fn value(&self, row: u32, col: u32) -> CfValue;
}

/// A data bar on one cell: `fraction` of the cell width (0.0 to 1.0), and its colour as `#RRGGBB`.
#[derive(Debug, Clone, PartialEq)]
pub struct DataBarMark {
    pub fraction: f64,
    pub color: String,
    pub show_value: bool,
}

/// An icon of an icon set on one cell. `index` 0 is the lowest of `count` icons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconMark {
    pub set: String,
    pub index: u32,
    pub count: u32,
    pub show_value: bool,
}

/// What the matching rules change on one cell. A property holds the value of the highest-priority rule that sets it.
/// `fill` and `scale_fill` share the background, so at most one of them is set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CfOverride {
    /// Background from a format (`#RRGGBB`).
    pub fill: Option<String>,
    pub font_color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub strikethrough: Option<bool>,
    /// Background from a colour scale (`#RRGGBB`).
    pub scale_fill: Option<String>,
    pub data_bar: Option<DataBarMark>,
    pub icon: Option<IconMark>,
}

/// The evaluation result: the matched cells and the number of rules that could not be evaluated.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CfEvaluation {
    /// Cells that matched at least one rule, keyed by 1-based (row, col).
    pub cells: BTreeMap<(u32, u32), CfOverride>,
    /// Rules with an unsupported operator, function, reference or colour. They match no cell.
    pub unsupported_rules: u32,
}

/// The overrides of the cells that matched at least one rule, within `rows` x `cols`.
pub fn evaluate(formats: &[WorkbookConditionalFormat], grid: &dyn CfGrid, rows: u32, cols: u32) -> BTreeMap<(u32, u32), CfOverride> {
    evaluate_detailed(formats, grid, rows, cols).cells
}

/// Like [`evaluate`], and also counts the rules that could not be evaluated.
pub fn evaluate_detailed(formats: &[WorkbookConditionalFormat], grid: &dyn CfGrid, rows: u32, cols: u32) -> CfEvaluation {
    let mut result = CfEvaluation::default();
    let mut prepared: Vec<Prepared> = Vec::new();
    let mut seq = 0usize;
    for block in formats {
        let areas: Vec<Span> = block
            .ranges
            .iter()
            .flat_map(|text| text.split(|c: char| c.is_whitespace() || c == ','))
            .filter(|part| !part.is_empty())
            .filter_map(parse_range)
            .collect();
        let anchor = areas.first().map(|first| (first.r0, first.c0));
        let cells = clipped_cells(&areas, rows, cols);
        for rule in &block.rules {
            let this_seq = seq;
            seq += 1;
            // A block without a usable range matches nothing.
            let Some(anchor) = anchor else { continue };
            match plan_for(&rule.kind) {
                Ok(plan) => prepared.push(Prepared {
                    priority: rule.priority,
                    seq: this_seq,
                    stop: rule.stop_if_true,
                    format: rule.format.as_ref(),
                    cells: cells.clone(),
                    anchor,
                    plan,
                }),
                Err(Unsupported) => result.unsupported_rules += 1,
            }
        }
    }
    prepared.sort_by_key(|rule| (rule.priority, rule.seq));
    let mut stopped: BTreeSet<(u32, u32)> = BTreeSet::new();
    for rule in &prepared {
        for (cell, effect) in run_plan(rule, grid) {
            if stopped.contains(&cell) {
                continue;
            }
            let entry = result.cells.entry(cell).or_default();
            apply(entry, effect, rule.format);
            if rule.stop {
                stopped.insert(cell);
            }
        }
    }
    result
}

/// Marker for a rule this evaluator cannot run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unsupported;

/// One rule ready to run: its clipped cells, the formula anchor (top-left of the first range), and its plan.
struct Prepared<'a> {
    priority: u32,
    seq: usize,
    stop: bool,
    format: Option<&'a WorkbookDxf>,
    cells: Vec<(u32, u32)>,
    anchor: (u32, u32),
    plan: Plan,
}

#[derive(Debug, Clone)]
enum Plan {
    CellIs { op: CellOp, operands: Vec<Expr> },
    Text { op: TextOp, text: String },
    Expression { expr: Expr },
    TopBottom { bottom: bool, percent: bool, rank: u32 },
    AboveAverage { above: bool, equal: bool, std_dev: u32 },
    Duplicate { unique: bool },
    ColorScale { cuts: Vec<Cut>, colors: Vec<[u8; 3]> },
    DataBar { min: Cut, max: Cut, color: String, show_value: bool },
    IconSet { set: String, cuts: Vec<Cut>, reverse: bool, show_value: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellOp {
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
enum TextOp {
    Contains,
    NotContains,
    Begins,
    Ends,
}

/// A threshold of a colour scale, data bar or icon set.
#[derive(Debug, Clone)]
enum Cut {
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
enum Effect {
    Format,
    Scale(String),
    Bar(DataBarMark),
    Icon(IconMark),
}

fn plan_for(kind: &WorkbookCfKind) -> Result<Plan, Unsupported> {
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
        WorkbookCfKind::DataBar { min, max, color, show_value } => Plan::DataBar {
            min: parse_cut(min)?,
            max: parse_cut(max)?,
            color: hex_string(parse_color(color)?),
            show_value: *show_value,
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

fn cell_op(name: &str) -> Result<CellOp, Unsupported> {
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

fn text_op(name: &str) -> Result<TextOp, Unsupported> {
    Ok(match name {
        "containsText" => TextOp::Contains,
        "notContainsText" | "notContains" => TextOp::NotContains,
        "beginsWith" => TextOp::Begins,
        "endsWith" => TextOp::Ends,
        _ => return Err(Unsupported),
    })
}

fn parse_cut(point: &WorkbookCfPoint) -> Result<Cut, Unsupported> {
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

fn in_hundred(p: f64) -> Result<f64, Unsupported> {
    if (0.0..=100.0).contains(&p) {
        Ok(p)
    } else {
        Err(Unsupported)
    }
}

/// `#RRGGBB`, `RRGGBB` or `AARRGGBB` to channels.
fn parse_color(text: &str) -> Result<[u8; 3], Unsupported> {
    let trimmed = text.trim().trim_start_matches('#');
    if !trimmed.is_ascii() {
        return Err(Unsupported);
    }
    let hex = if trimmed.len() == 8 { &trimmed[2..] } else { trimmed };
    if hex.len() != 6 {
        return Err(Unsupported);
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| Unsupported);
    Ok([channel(0)?, channel(2)?, channel(4)?])
}

fn hex_string(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// Cells of the ranges, clipped to `rows` x `cols`, in row-major order without duplicates.
fn clipped_cells(areas: &[Span], rows: u32, cols: u32) -> Vec<(u32, u32)> {
    let mut set = BTreeSet::new();
    for area in areas {
        let last_row = area.r1.min(rows);
        let last_col = area.c1.min(cols);
        for row in area.r0..=last_row {
            for col in area.c0..=last_col {
                set.insert((row, col));
            }
        }
    }
    set.into_iter().collect()
}

fn apply(entry: &mut CfOverride, effect: Effect, format: Option<&WorkbookDxf>) {
    match effect {
        Effect::Format => {
            if let Some(dxf) = format {
                apply_dxf(entry, dxf);
            }
        }
        Effect::Scale(hex) => {
            if entry.fill.is_none() && entry.scale_fill.is_none() {
                entry.scale_fill = Some(hex);
            }
        }
        Effect::Bar(bar) => {
            if entry.data_bar.is_none() {
                entry.data_bar = Some(bar);
            }
        }
        Effect::Icon(icon) => {
            if entry.icon.is_none() {
                entry.icon = Some(icon);
            }
        }
    }
}

/// Sets the properties the format has, unless a higher-priority rule already set them.
fn apply_dxf(entry: &mut CfOverride, dxf: &WorkbookDxf) {
    if let Some(fill) = &dxf.fill {
        if entry.fill.is_none() && entry.scale_fill.is_none() {
            entry.fill = Some(fill.clone());
        }
    }
    if entry.font_color.is_none() {
        entry.font_color = dxf.font_color.clone();
    }
    if entry.bold.is_none() {
        entry.bold = dxf.bold;
    }
    if entry.italic.is_none() {
        entry.italic = dxf.italic;
    }
    if entry.strikethrough.is_none() {
        entry.strikethrough = dxf.strikethrough;
    }
}

fn run_plan(rule: &Prepared, grid: &dyn CfGrid) -> Vec<((u32, u32), Effect)> {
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
        Plan::DataBar { min, max, color, show_value } => {
            let nums = numeric_cells(grid, &rule.cells);
            let sorted = sorted_values(&nums);
            let (Some(lo), Some(hi)) = (cut_value(min, &sorted, rule.anchor, grid), cut_value(max, &sorted, rule.anchor, grid))
            else {
                return Vec::new();
            };
            nums.into_iter()
                .map(|(cell, v)| {
                    let fraction = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.5 };
                    (cell, Effect::Bar(DataBarMark { fraction, color: color.clone(), show_value: *show_value }))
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

/// Numeric cells of the list with their values. Text, blank and error cells are left out.
fn numeric_cells(grid: &dyn CfGrid, cells: &[(u32, u32)]) -> Vec<((u32, u32), f64)> {
    cells
        .iter()
        .filter_map(|&(row, col)| match grid.value(row, col) {
            CfValue::Number(n) if n.is_finite() => Some(((row, col), n)),
            _ => None,
        })
        .collect()
}

fn sorted_values(nums: &[((u32, u32), f64)]) -> Vec<f64> {
    let mut values: Vec<f64> = nums.iter().map(|(_, v)| *v).collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    values
}

/// Values of every threshold, or `None` when one cannot be computed (no numbers, or a formula that fails).
fn cut_values(cuts: &[Cut], sorted: &[f64], anchor: (u32, u32), grid: &dyn CfGrid) -> Option<Vec<f64>> {
    cuts.iter().map(|cut| cut_value(cut, sorted, anchor, grid)).collect()
}

fn cut_value(cut: &Cut, sorted: &[f64], anchor: (u32, u32), grid: &dyn CfGrid) -> Option<f64> {
    match cut {
        Cut::Min => sorted.first().copied(),
        Cut::Max => sorted.last().copied(),
        Cut::Num(v) => Some(*v),
        Cut::Percent(p) => {
            let lo = *sorted.first()?;
            let hi = *sorted.last()?;
            Some(lo + (hi - lo) * p / 100.0)
        }
        Cut::Percentile(p) => percentile_inc(sorted, p / 100.0),
        Cut::Formula(expr) => match eval(expr, &Ctx { grid, anchor, target: anchor }) {
            Val::Num(n) if n.is_finite() => Some(n),
            _ => None,
        },
    }
}

/// PERCENTILE.INC on sorted values: linear interpolation at rank `p * (n - 1)`.
fn percentile_inc(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() || !(0.0..=1.0).contains(&p) {
        return None;
    }
    let rank = (sorted.len() - 1) as f64 * p;
    let lo = rank.floor() as usize;
    let hi = (rank.ceil() as usize).min(sorted.len() - 1);
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64))
}

/// Colour at `x` on the stops (threshold values in order). Values beyond the first or last stop take that stop's colour.
fn interpolate(x: f64, stops: &[f64], colors: &[[u8; 3]]) -> [u8; 3] {
    let last = stops.len() - 1;
    if x <= stops[0] {
        return colors[0];
    }
    for i in 0..last {
        if x <= stops[i + 1] {
            let span = stops[i + 1] - stops[i];
            if span <= 0.0 {
                return colors[i + 1];
            }
            return lerp_rgb(colors[i], colors[i + 1], (x - stops[i]) / span);
        }
    }
    colors[last]
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let mut out = [0u8; 3];
    for k in 0..3 {
        let value = f64::from(a[k]) + (f64::from(b[k]) - f64::from(a[k])) * t;
        out[k] = value.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Identity of a value for duplicate counting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DupKey {
    Number(u64),
    Text(String),
}

fn dup_key(value: &Val) -> Option<DupKey> {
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

fn canonical_bits(n: f64) -> u64 {
    if n == 0.0 {
        0.0f64.to_bits()
    } else {
        n.to_bits()
    }
}

/// Whether a `cellIs` rule matches the cell value. Errors never match.
fn cell_is(op: CellOp, value: &Val, ops: &[Val]) -> bool {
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
fn text_matches(op: TextOp, pattern: &str, value: &Val) -> bool {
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
enum Wild {
    Lit(char),
    One,
    Many,
}

/// SEARCH semantics: whether `pattern`, with `*`, `?` and `~` escapes, matches some part of `text`. Case-insensitive.
fn wildcard_contains(pattern: &str, text: &str) -> bool {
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

fn fold_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(|c| c.to_lowercase()).collect()
}

/// A cell value, or the value of a formula, as the evaluator sees it.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Blank,
    Num(f64),
    Text(String),
    Bool(bool),
    Err(String),
}

fn cell_val(value: CfValue) -> Val {
    match value {
        CfValue::Blank => Val::Blank,
        CfValue::Number(n) if n.is_finite() => Val::Num(n),
        CfValue::Number(_) => Val::Err("#NUM!".to_string()),
        CfValue::Text(text) => Val::Text(text),
        CfValue::Error(text) => Val::Err(text),
    }
}

fn truthy(value: &Val) -> bool {
    match value {
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0,
        _ => false,
    }
}

fn to_num(value: &Val) -> Result<f64, String> {
    match value {
        Val::Num(n) => Ok(*n),
        Val::Blank => Ok(0.0),
        Val::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Val::Text(text) => text.trim().parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(|| "#VALUE!".to_string()),
        Val::Err(text) => Err(text.clone()),
    }
}

fn to_text(value: &Val) -> Result<String, String> {
    match value {
        Val::Text(text) => Ok(text.clone()),
        Val::Num(n) => Ok(number_text(*n)),
        Val::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
        Val::Blank => Ok(String::new()),
        Val::Err(text) => Err(text.clone()),
    }
}

fn to_bool(value: &Val) -> Result<bool, String> {
    match value {
        Val::Bool(b) => Ok(*b),
        Val::Num(n) => Ok(*n != 0.0),
        Val::Blank => Ok(false),
        Val::Text(_) => Err("#VALUE!".to_string()),
        Val::Err(text) => Err(text.clone()),
    }
}

/// A number as Excel's General format shows it: up to 15 significant digits, without trailing zeros.
fn number_text(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let sci = format!("{:.14e}", n);
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if mantissa.starts_with('-') { "-" } else { "" };
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if (-9..15).contains(&exponent) {
        let point = exponent + 1;
        let body = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
        };
        format!("{sign}{body}")
    } else {
        let (first, rest) = digits.split_at(1);
        let mantissa_text = if rest.is_empty() { first.to_string() } else { format!("{first}.{rest}") };
        let exp_sign = if exponent < 0 { '-' } else { '+' };
        format!("{sign}{mantissa_text}E{exp_sign}{:02}", exponent.abs())
    }
}

/// Excel's ordering for comparisons: blank is 0, "" or FALSE depending on the other side; numbers sort before text,
/// and text before logical values. Text compares case-insensitively. Error values must be excluded by the caller.
fn compare(a: &Val, b: &Val) -> Ordering {
    let left = blank_as(a, b);
    let right = blank_as(b, a);
    match (&left, &right) {
        (Val::Blank, Val::Blank) => Ordering::Equal,
        (Val::Num(x), Val::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Val::Text(x), Val::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Val::Bool(x), Val::Bool(y)) => x.cmp(y),
        _ => type_rank(&left).cmp(&type_rank(&right)),
    }
}

fn blank_as(value: &Val, other: &Val) -> Val {
    match (value, other) {
        (Val::Blank, Val::Num(_)) => Val::Num(0.0),
        (Val::Blank, Val::Text(_)) => Val::Text(String::new()),
        (Val::Blank, Val::Bool(_)) => Val::Bool(false),
        _ => value.clone(),
    }
}

fn type_rank(value: &Val) -> u8 {
    match value {
        Val::Num(_) | Val::Blank => 0,
        Val::Text(_) => 1,
        Val::Bool(_) => 2,
        Val::Err(_) => 3,
    }
}

/// Formula syntax tree. A reference keeps the row and column as written in the formula, which are relative to the
/// anchor cell unless absolute.
#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Ref { row: i64, col: i64, abs_row: bool, abs_col: bool },
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func {
    And,
    Or,
    Not,
    IsBlank,
    IsNumber,
    IsText,
    IsError,
    Len,
    Abs,
    Mod,
    Round,
}

fn func_named(name: &str) -> Option<Func> {
    Some(match name.to_ascii_uppercase().as_str() {
        "AND" => Func::And,
        "OR" => Func::Or,
        "NOT" => Func::Not,
        "ISBLANK" => Func::IsBlank,
        "ISNUMBER" => Func::IsNumber,
        "ISTEXT" => Func::IsText,
        "ISERROR" => Func::IsError,
        "LEN" => Func::Len,
        "ABS" => Func::Abs,
        "MOD" => Func::Mod,
        "ROUND" => Func::Round,
        _ => return None,
    })
}

fn arity_ok(func: Func, count: usize) -> bool {
    match func {
        Func::And | Func::Or => count >= 1,
        Func::Mod | Func::Round => count == 2,
        _ => count == 1,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Bool(bool),
    Word(String),
    Cell { row: i64, col: i64, abs_row: bool, abs_col: bool },
    Op(&'static str),
}

/// Parses a formula (an optional leading `=` is allowed). Anything outside the supported grammar is `Unsupported`.
fn parse_formula(text: &str) -> Result<Expr, Unsupported> {
    let trimmed = text.trim();
    let body = trimmed.strip_prefix('=').unwrap_or(trimmed);
    let toks = tokenize(body).ok_or(Unsupported)?;
    if toks.is_empty() {
        return Err(Unsupported);
    }
    let mut parser = Parser { toks, pos: 0 };
    let expr = parser.comparison().ok_or(Unsupported)?;
    if parser.pos != parser.toks.len() {
        return Err(Unsupported);
    }
    Ok(expr)
}

fn tokenize(text: &str) -> Option<Vec<Tok>> {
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
            (',', _) => ",",
            _ => return None,
        };
        i += op.chars().count();
        toks.push(Tok::Op(op));
    }
    Some(toks)
}

/// `B3`, `$B3`, `B$3` or `$B$3` as a cell token. Anything else is not a cell.
fn cell_token(word: &str) -> Option<Tok> {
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

/// Recursive-descent parser with Excel's precedence: comparison, `&`, `+ -`, `* /`, `^`, unary sign.
struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn take_op(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        match self.toks.get(self.pos) {
            Some(Tok::Op(op)) if ops.contains(op) => {
                self.pos += 1;
                Some(*op)
            }
            _ => None,
        }
    }

    fn comparison(&mut self) -> Option<Expr> {
        let mut lhs = self.concat()?;
        while let Some(op) = self.take_op(&["=", "<>", "<", "<=", ">", ">="]) {
            let rhs = self.concat()?;
            let bin = match op {
                "=" => BinOp::Eq,
                "<>" => BinOp::Ne,
                "<" => BinOp::Lt,
                "<=" => BinOp::Le,
                ">" => BinOp::Gt,
                _ => BinOp::Ge,
            };
            lhs = Expr::Bin(bin, Box::new(lhs), Box::new(rhs));
        }
        Some(lhs)
    }

    fn concat(&mut self) -> Option<Expr> {
        let mut lhs = self.additive()?;
        while self.take_op(&["&"]).is_some() {
            let rhs = self.additive()?;
            lhs = Expr::Bin(BinOp::Concat, Box::new(lhs), Box::new(rhs));
        }
        Some(lhs)
    }

    fn additive(&mut self) -> Option<Expr> {
        let mut lhs = self.multiplicative()?;
        while let Some(op) = self.take_op(&["+", "-"]) {
            let rhs = self.multiplicative()?;
            let bin = if op == "+" { BinOp::Add } else { BinOp::Sub };
            lhs = Expr::Bin(bin, Box::new(lhs), Box::new(rhs));
        }
        Some(lhs)
    }

    fn multiplicative(&mut self) -> Option<Expr> {
        let mut lhs = self.power()?;
        while let Some(op) = self.take_op(&["*", "/"]) {
            let rhs = self.power()?;
            let bin = if op == "*" { BinOp::Mul } else { BinOp::Div };
            lhs = Expr::Bin(bin, Box::new(lhs), Box::new(rhs));
        }
        Some(lhs)
    }

    fn power(&mut self) -> Option<Expr> {
        let mut lhs = self.unary()?;
        while self.take_op(&["^"]).is_some() {
            let rhs = self.unary()?;
            lhs = Expr::Bin(BinOp::Pow, Box::new(lhs), Box::new(rhs));
        }
        Some(lhs)
    }

    fn unary(&mut self) -> Option<Expr> {
        match self.take_op(&["-", "+"]) {
            Some("-") => Some(Expr::Neg(Box::new(self.unary()?))),
            Some(_) => Some(Expr::Pos(Box::new(self.unary()?))),
            None => self.primary(),
        }
    }

    fn primary(&mut self) -> Option<Expr> {
        let tok = self.toks.get(self.pos)?.clone();
        self.pos += 1;
        match tok {
            Tok::Num(n) => Some(Expr::Num(n)),
            Tok::Str(text) => Some(Expr::Str(text)),
            Tok::Bool(b) => Some(Expr::Bool(b)),
            Tok::Cell { row, col, abs_row, abs_col } => Some(Expr::Ref { row, col, abs_row, abs_col }),
            Tok::Op("(") => {
                let inner = self.comparison()?;
                self.take_op(&[")"])?;
                Some(inner)
            }
            Tok::Word(name) => {
                let func = func_named(&name)?;
                self.take_op(&["("])?;
                let mut args = Vec::new();
                if self.take_op(&[")"]).is_none() {
                    loop {
                        args.push(self.comparison()?);
                        if self.take_op(&[","]).is_some() {
                            continue;
                        }
                        self.take_op(&[")"])?;
                        break;
                    }
                }
                if !arity_ok(func, args.len()) {
                    return None;
                }
                Some(Expr::Call(func, args))
            }
            _ => None,
        }
    }
}

/// What a formula is evaluated against: the cell it is evaluated for, and the anchor its references are written for.
struct Ctx<'a> {
    grid: &'a dyn CfGrid,
    anchor: (u32, u32),
    target: (u32, u32),
}

fn eval(expr: &Expr, ctx: &Ctx) -> Val {
    match expr {
        Expr::Num(n) => Val::Num(*n),
        Expr::Str(text) => Val::Text(text.clone()),
        Expr::Bool(b) => Val::Bool(*b),
        Expr::Ref { row, col, abs_row, abs_col } => {
            let r = if *abs_row { *row } else { i64::from(ctx.target.0) + (*row - i64::from(ctx.anchor.0)) };
            let c = if *abs_col { *col } else { i64::from(ctx.target.1) + (*col - i64::from(ctx.anchor.1)) };
            if r < 1 || r > i64::from(MAX_ROW) || c < 1 || c > i64::from(MAX_COLUMN) {
                return Val::Err("#REF!".to_string());
            }
            cell_val(ctx.grid.value(r as u32, c as u32))
        }
        Expr::Neg(inner) => match to_num(&eval(inner, ctx)) {
            Ok(n) => Val::Num(-n),
            Err(text) => Val::Err(text),
        },
        Expr::Pos(inner) => eval(inner, ctx),
        Expr::Bin(op, lhs, rhs) => binary(*op, &eval(lhs, ctx), &eval(rhs, ctx)),
        Expr::Call(func, args) => call(*func, args, ctx),
    }
}

fn binary(op: BinOp, x: &Val, y: &Val) -> Val {
    if let Val::Err(text) = x {
        return Val::Err(text.clone());
    }
    if let Val::Err(text) = y {
        return Val::Err(text.clone());
    }
    match op {
        BinOp::Concat => match (to_text(x), to_text(y)) {
            (Ok(a), Ok(b)) => Val::Text(a + &b),
            (Err(text), _) | (_, Err(text)) => Val::Err(text),
        },
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let ord = compare(x, y);
            Val::Bool(match op {
                BinOp::Eq => ord == Ordering::Equal,
                BinOp::Ne => ord != Ordering::Equal,
                BinOp::Lt => ord == Ordering::Less,
                BinOp::Le => ord != Ordering::Greater,
                BinOp::Gt => ord == Ordering::Greater,
                _ => ord != Ordering::Less,
            })
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => arithmetic(op, x, y),
    }
}

fn arithmetic(op: BinOp, x: &Val, y: &Val) -> Val {
    let (a, b) = match (to_num(x), to_num(y)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(text), _) | (_, Err(text)) => return Val::Err(text),
    };
    let result = match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => {
            if b == 0.0 {
                return Val::Err("#DIV/0!".to_string());
            }
            a / b
        }
        BinOp::Pow => {
            if a == 0.0 && b < 0.0 {
                return Val::Err("#DIV/0!".to_string());
            }
            a.powf(b)
        }
        _ => return Val::Err("#VALUE!".to_string()),
    };
    if result.is_finite() {
        Val::Num(result)
    } else {
        Val::Err("#NUM!".to_string())
    }
}

fn call(func: Func, args: &[Expr], ctx: &Ctx) -> Val {
    let arg = |i: usize| -> Val {
        match args.get(i) {
            Some(expr) => eval(expr, ctx),
            None => Val::Err("#VALUE!".to_string()),
        }
    };
    match func {
        Func::And | Func::Or => {
            let is_and = func == Func::And;
            let mut any = false;
            let mut acc = is_and;
            for expr in args {
                match eval(expr, ctx) {
                    Val::Err(text) => return Val::Err(text),
                    Val::Blank => {}
                    value => match to_bool(&value) {
                        Ok(b) => {
                            any = true;
                            acc = if is_and { acc && b } else { acc || b };
                        }
                        Err(text) => return Val::Err(text),
                    },
                }
            }
            if any {
                Val::Bool(acc)
            } else {
                Val::Err("#VALUE!".to_string())
            }
        }
        Func::Not => match arg(0) {
            Val::Err(text) => Val::Err(text),
            Val::Blank => Val::Bool(true),
            value => match to_bool(&value) {
                Ok(b) => Val::Bool(!b),
                Err(text) => Val::Err(text),
            },
        },
        Func::IsBlank => Val::Bool(matches!(arg(0), Val::Blank)),
        Func::IsNumber => Val::Bool(matches!(arg(0), Val::Num(_))),
        Func::IsText => Val::Bool(matches!(arg(0), Val::Text(_))),
        Func::IsError => Val::Bool(matches!(arg(0), Val::Err(_))),
        Func::Len => match to_text(&arg(0)) {
            Ok(text) => Val::Num(text.encode_utf16().count() as f64),
            Err(text) => Val::Err(text),
        },
        Func::Abs => match to_num(&arg(0)) {
            Ok(n) => Val::Num(n.abs()),
            Err(text) => Val::Err(text),
        },
        Func::Mod => {
            let (a, b) = match (to_num(&arg(0)), to_num(&arg(1))) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(text), _) | (_, Err(text)) => return Val::Err(text),
            };
            if b == 0.0 {
                return Val::Err("#DIV/0!".to_string());
            }
            Val::Num(a - b * (a / b).floor())
        }
        Func::Round => {
            let (a, digits) = match (to_num(&arg(0)), to_num(&arg(1))) {
                (Ok(a), Ok(d)) => (a, d),
                (Err(text), _) | (_, Err(text)) => return Val::Err(text),
            };
            let digits = digits.trunc() as i32;
            let factor = 10f64.powi(digits.abs());
            let rounded = if digits >= 0 { (a * factor).round() / factor } else { (a / factor).round() * factor };
            if rounded.is_finite() {
                Val::Num(rounded)
            } else {
                Val::Err("#NUM!".to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::WorkbookCfRule;

    /// A sheet of explicit cells; every other cell is blank.
    struct Sheet(BTreeMap<(u32, u32), CfValue>);

    impl CfGrid for Sheet {
        fn value(&self, row: u32, col: u32) -> CfValue {
            self.0.get(&(row, col)).cloned().unwrap_or(CfValue::Blank)
        }
    }

    fn sheet(cells: Vec<((u32, u32), CfValue)>) -> Sheet {
        Sheet(cells.into_iter().collect())
    }

    fn n(row: u32, col: u32, v: f64) -> ((u32, u32), CfValue) {
        ((row, col), CfValue::Number(v))
    }

    fn t(row: u32, col: u32, s: &str) -> ((u32, u32), CfValue) {
        ((row, col), CfValue::Text(s.to_string()))
    }

    fn e(row: u32, col: u32, text: &str) -> ((u32, u32), CfValue) {
        ((row, col), CfValue::Error(text.to_string()))
    }

    fn fill(color: &str) -> Option<WorkbookDxf> {
        Some(WorkbookDxf { fill: Some(color.to_string()), ..Default::default() })
    }

    fn rule(priority: u32, kind: WorkbookCfKind, format: Option<WorkbookDxf>) -> WorkbookCfRule {
        WorkbookCfRule { priority, stop_if_true: false, kind, format }
    }

    fn block(ranges: &[&str], rules: Vec<WorkbookCfRule>) -> WorkbookConditionalFormat {
        WorkbookConditionalFormat { ranges: ranges.iter().map(|s| s.to_string()).collect(), rules }
    }

    fn cell_kind(operator: &str, formulas: &[&str]) -> WorkbookCfKind {
        WorkbookCfKind::CellIs { operator: operator.to_string(), formulas: formulas.iter().map(|s| s.to_string()).collect() }
    }

    fn text_rule(operator: &str, text: &str) -> WorkbookCfKind {
        WorkbookCfKind::Text { operator: operator.to_string(), text: text.to_string() }
    }

    fn point(kind: &str, value: &str) -> WorkbookCfPoint {
        WorkbookCfPoint { kind: kind.to_string(), value: value.to_string() }
    }

    /// Matched cells of one rule over `A1:A`-style ranges, as `(row, col)`.
    fn matched(kind: WorkbookCfKind, ranges: &[&str], grid: &Sheet) -> Vec<(u32, u32)> {
        let formats = vec![block(ranges, vec![rule(1, kind, fill("#FF0000"))])];
        evaluate(&formats, grid, 100, 20).keys().copied().collect()
    }

    fn col_a(rows: &[u32]) -> Vec<(u32, u32)> {
        rows.iter().map(|&r| (r, 1)).collect()
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn lower_priority_number_wins_per_property() {
        let grid = sheet(vec![n(1, 1, 7.0)]);
        let high = WorkbookDxf { fill: Some("#00FF00".into()), ..Default::default() };
        let low = WorkbookDxf { fill: Some("#FF0000".into()), bold: Some(true), ..Default::default() };
        let formats = vec![
            block(&["A1"], vec![rule(2, cell_kind("greaterThan", &["5"]), Some(low))]),
            block(&["A1"], vec![rule(1, cell_kind("greaterThan", &["5"]), Some(high))]),
        ];
        let out = evaluate(&formats, &grid, 10, 10);
        let cell = &out[&(1, 1)];
        assert_eq!(cell.fill.as_deref(), Some("#00FF00"));
        assert_eq!(cell.bold, Some(true));
    }

    #[test]
    fn stop_if_true_ends_lower_rules_for_that_cell() {
        let grid = sheet(vec![n(1, 1, 7.0), n(2, 1, 3.0)]);
        let mut first = rule(1, cell_kind("greaterThan", &["5"]), fill("#00FF00"));
        first.stop_if_true = true;
        let second = rule(2, cell_kind("greaterThan", &["0"]), fill("#FF0000"));
        let formats = vec![block(&["A1:A2"], vec![first, second])];
        let out = evaluate(&formats, &grid, 10, 10);
        assert_eq!(out[&(1, 1)].fill.as_deref(), Some("#00FF00"));
        assert_eq!(out[&(2, 1)].fill.as_deref(), Some("#FF0000"));
    }

    #[test]
    fn cell_is_blank_text_error_and_between_rules() {
        // A1=3, A2 blank, A3 "abc", A4 "ABC", A5 #N/A, A6=7
        let grid = sheet(vec![n(1, 1, 3.0), t(3, 1, "abc"), t(4, 1, "ABC"), e(5, 1, "#N/A"), n(6, 1, 7.0)]);
        assert_eq!(matched(cell_kind("lessThan", &["5"]), &["A1:A6"], &grid), col_a(&[1, 2]));
        assert_eq!(matched(cell_kind("greaterThan", &["5"]), &["A1:A6"], &grid), col_a(&[3, 4, 6]));
        assert_eq!(matched(cell_kind("equal", &["\"abc\""]), &["A1:A6"], &grid), col_a(&[3, 4]));
        // Reversed bounds: 10 and 5 select 5..=10.
        assert_eq!(matched(cell_kind("between", &["10", "5"]), &["A1:A6"], &grid), col_a(&[6]));
        assert_eq!(matched(cell_kind("notBetween", &["5", "10"]), &["A1:A6"], &grid), col_a(&[1, 2, 3, 4]));
        // Errors match no cellIs rule.
        assert!(!matched(cell_kind("notEqual", &["1"]), &["A5"], &grid).contains(&(5, 1)));
    }

    #[test]
    fn cell_is_operand_can_be_a_reference() {
        let grid = sheet(vec![n(1, 1, 4.0), n(2, 1, 9.0), n(1, 2, 5.0)]);
        // $B$1 is 5: A1 (4) is less, A2 (9) is not.
        assert_eq!(matched(cell_kind("lessThan", &["$B$1"]), &["A1:A2"], &grid), col_a(&[1]));
    }

    #[test]
    fn text_rules_use_search_semantics_and_error_cells() {
        // A1 "abc", A2 "ABC", A3 12, A4 blank, A5 #N/A, A6 "a*c"
        let grid = sheet(vec![t(1, 1, "abc"), t(2, 1, "ABC"), n(3, 1, 12.0), t(6, 1, "a*c"), e(5, 1, "#N/A")]);
        assert_eq!(matched(text_rule("containsText", "a*c"), &["A1:A6"], &grid), col_a(&[1, 2, 6]));
        assert_eq!(matched(text_rule("containsText", "a~*c"), &["A1:A6"], &grid), col_a(&[6]));
        assert_eq!(matched(text_rule("containsText", "1"), &["A1:A6"], &grid), col_a(&[3]));
        assert_eq!(matched(text_rule("beginsWith", "AB"), &["A1:A6"], &grid), col_a(&[1, 2]));
        assert_eq!(matched(text_rule("endsWith", "c"), &["A1:A6"], &grid), col_a(&[1, 2, 6]));
        assert_eq!(matched(text_rule("beginsWith", "1"), &["A1:A6"], &grid), col_a(&[3]));
        // notContainsText matches blank (SEARCH fails) and error (ISERROR) cells.
        assert_eq!(matched(text_rule("notContainsText", "b"), &["A1:A6"], &grid), col_a(&[3, 4, 5, 6]));
    }

    #[test]
    fn wildcard_contains_cases() {
        assert!(wildcard_contains("a*c", "abc"));
        assert!(wildcard_contains("a*c", "ac"));
        assert!(wildcard_contains("a?c", "abc"));
        assert!(wildcard_contains("a?c", "xabcx"));
        assert!(!wildcard_contains("a?c", "xabx"));
        assert!(!wildcard_contains("a?c", "ac"));
        assert!(wildcard_contains("~*", "a*c"));
        assert!(!wildcard_contains("~*", "abc"));
        assert!(wildcard_contains("", ""));
        assert!(wildcard_contains("", "x"));
        assert!(!wildcard_contains("x", ""));
        assert!(wildcard_contains("B", "abc"));
    }

    #[test]
    fn expression_uses_relative_references_from_the_first_range() {
        // B2=5, B3=20, B4 blank. The rule applies to C2:C4 and is written for C2.
        let grid = sheet(vec![n(2, 2, 5.0), n(3, 2, 20.0)]);
        let relative = vec![block(&["C2:C4"], vec![rule(1, WorkbookCfKind::Expression { formula: "B2>10".into() }, fill("#FF0000"))])];
        let out = evaluate(&relative, &grid, 10, 10);
        assert_eq!(out.keys().copied().collect::<Vec<_>>(), vec![(3, 3)]);
        let absolute = vec![block(&["C2:C4"], vec![rule(1, WorkbookCfKind::Expression { formula: "$B$3>10".into() }, fill("#FF0000"))])];
        assert_eq!(evaluate(&absolute, &grid, 10, 10).len(), 3);
        let arithmetic = vec![block(&["C2:C4"], vec![rule(1, WorkbookCfKind::Expression { formula: "=(B2+1)*2=12".into() }, fill("#FF0000"))])];
        assert_eq!(evaluate(&arithmetic, &grid, 10, 10).keys().copied().collect::<Vec<_>>(), vec![(2, 3)]);
    }

    #[test]
    fn unsupported_functions_and_ranges_match_nothing() {
        let grid = sheet(vec![n(1, 1, 5.0)]);
        for formula in ["SUM(A1:A3)>0", "A1:A3>0", "Sheet2!A1>0", "VLOOKUP(A1,A1:A3,1,0)>0", "A1%>0"] {
            let formats = vec![block(&["B1:B3"], vec![rule(1, WorkbookCfKind::Expression { formula: formula.into() }, fill("#FF0000"))])];
            let detail = evaluate_detailed(&formats, &grid, 10, 10);
            assert!(detail.cells.is_empty(), "{formula}");
            assert_eq!(detail.unsupported_rules, 1, "{formula}");
        }
        // Unknown operator, invalid colour and unsupported threshold are counted too.
        let formats = vec![block(
            &["A1"],
            vec![
                rule(1, cell_kind("containsBlanks", &["1"]), fill("#FF0000")),
                rule(2, WorkbookCfKind::ColorScale { points: vec![point("min", ""), point("max", "")], colors: vec!["#GG0000".into(), "#000000".into()] }, None),
                rule(3, WorkbookCfKind::DataBar { min: point("min", ""), max: point("nope", ""), color: "#638EC6".into(), show_value: true }, None),
            ],
        )];
        let detail = evaluate_detailed(&formats, &grid, 10, 10);
        assert!(detail.cells.is_empty());
        assert_eq!(detail.unsupported_rules, 3);
    }

    #[test]
    fn expression_text_and_error_results_do_not_match() {
        let grid = sheet(vec![n(1, 1, 3.0), t(2, 1, "x"), e(3, 1, "#N/A")]);
        let formats = vec![block(&["A1:A3"], vec![rule(1, WorkbookCfKind::Expression { formula: "A1".into() }, fill("#FF0000"))])];
        // Only the number 3 is true: the formula for A2 is A2 (text) and for A3 is A3 (error).
        let formulas_rows = evaluate(&formats, &grid, 10, 10);
        assert_eq!(formulas_rows.keys().copied().collect::<Vec<_>>(), vec![(1, 1)]);
    }

    #[test]
    fn expression_evaluator_arithmetic_functions_and_coercion() {
        let grid = sheet(vec![e(9, 9, "#N/A")]);
        let ctx = Ctx { grid: &grid, anchor: (1, 1), target: (1, 1) };
        let value = |text: &str| eval(&parse_formula(text).expect(text), &ctx);
        assert_eq!(value("2+3*4"), Val::Num(14.0));
        assert_eq!(value("-2^2"), Val::Num(4.0));
        assert_eq!(value("2^3^2"), Val::Num(64.0));
        assert_eq!(value("\"a\"&1&TRUE"), Val::Text("a1TRUE".into()));
        assert_eq!(value("1<2"), Val::Bool(true));
        assert_eq!(value("\"abc\"=\"ABC\""), Val::Bool(true));
        assert_eq!(value("\"abc\"<\"b\""), Val::Bool(true));
        assert_eq!(value("ROUND(2.5,0)"), Val::Num(3.0));
        assert_eq!(value("ROUND(-2.5,0)"), Val::Num(-3.0));
        assert_eq!(value("MOD(-7,3)"), Val::Num(2.0));
        assert_eq!(value("LEN(12.5)"), Val::Num(4.0));
        assert_eq!(value("ABS(-3)"), Val::Num(3.0));
        assert_eq!(value("ISNUMBER(\"5\")"), Val::Bool(false));
        assert_eq!(value("ISTEXT(\"5\")"), Val::Bool(true));
        assert_eq!(value("ISERROR(1/0)"), Val::Bool(true));
        assert_eq!(value("1/0"), Val::Err("#DIV/0!".into()));
        assert_eq!(value("NOT(0)"), Val::Bool(true));
        assert_eq!(value("AND(1,TRUE,2>1)"), Val::Bool(true));
        assert_eq!(value("OR(0,FALSE)"), Val::Bool(false));
        assert_eq!(value("ISBLANK(Z9)"), Val::Bool(true));
        assert_eq!(value("ISERROR(I9)"), Val::Bool(true));
        assert_eq!(value("5+\"3\""), Val::Num(8.0));
        assert_eq!(value("\"x\"+1"), Val::Err("#VALUE!".into()));
        assert!(parse_formula("SUM(1,2)").is_err());
        assert!(parse_formula("ABS(1,2)").is_err());
    }

    #[test]
    fn number_text_uses_general_format() {
        assert_eq!(number_text(0.5), "0.5");
        assert_eq!(number_text(12.0), "12");
        assert_eq!(number_text(-2.5), "-2.5");
        assert_eq!(number_text(1e20), "1E+20");
        assert_eq!(number_text(0.1 + 0.2), "0.3");
        assert_eq!(number_text(1234567.891), "1234567.891");
    }

    #[test]
    fn top_bottom_percent_counts_numeric_cells_with_a_minimum_of_one() {
        // Verified in Excel: count = max(1, floor(numeric cells * N / 100)).
        let cases = [(3, 1), (5, 1), (11, 1), (14, 1), (15, 1), (19, 1), (24, 2), (26, 2), (29, 2), (30, 3)];
        for (count, expected) in cases {
            let cells: Vec<_> = (1..=count).map(|r| n(r, 1, f64::from(r))).collect();
            let grid = sheet(cells);
            let hits = matched(WorkbookCfKind::TopBottom { bottom: false, percent: true, rank: 10 }, &[&format!("A1:A{count}")], &grid);
            assert_eq!(hits.len(), expected as usize, "count {count}");
            assert!(hits.contains(&(count as u32, 1)), "largest value of {count}");
        }
    }

    #[test]
    fn top_bottom_ignores_text_and_blank_and_keeps_ties() {
        // 15 numbers and 5 blank cells: the base is the 15 numbers, so the count is 1.
        let mut cells: Vec<_> = (1..=15).map(|r| n(r, 1, f64::from(r))).collect();
        cells.push(t(16, 1, "x"));
        let grid = sheet(cells);
        let hits = matched(WorkbookCfKind::TopBottom { bottom: false, percent: true, rank: 10 }, &["A1:A20"], &grid);
        assert_eq!(hits, col_a(&[15]));
        // Ties with the second largest value all match.
        let grid = sheet(vec![n(1, 1, 10.0), n(2, 1, 10.0), n(3, 1, 10.0), n(4, 1, 5.0), t(5, 1, "abc")]);
        let hits = matched(WorkbookCfKind::TopBottom { bottom: false, percent: false, rank: 2 }, &["A1:A5"], &grid);
        assert_eq!(hits, col_a(&[1, 2, 3]));
        // Bottom 1 ignores text and blank cells.
        let grid = sheet(vec![n(1, 1, 5.0), t(2, 1, "abc"), n(4, 1, 3.0), n(5, 1, 4.0), n(6, 1, 1.0)]);
        assert_eq!(matched(WorkbookCfKind::TopBottom { bottom: true, percent: false, rank: 1 }, &["A1:A6"], &grid), col_a(&[6]));
        // A rank above the count matches every numeric cell.
        let grid = sheet(vec![n(1, 1, 1.0), n(2, 1, 2.0), n(3, 1, 3.0)]);
        assert_eq!(matched(WorkbookCfKind::TopBottom { bottom: false, percent: false, rank: 10 }, &["A1:A3"], &grid).len(), 3);
    }

    #[test]
    fn above_average_variants() {
        let grid = sheet(vec![n(1, 1, 1.0), n(2, 1, 2.0), n(3, 1, 3.0)]);
        let above = WorkbookCfKind::AboveAverage { above: true, equal_average: false, std_dev: 0 };
        let above_equal = WorkbookCfKind::AboveAverage { above: true, equal_average: true, std_dev: 0 };
        let below = WorkbookCfKind::AboveAverage { above: false, equal_average: false, std_dev: 0 };
        let below_equal = WorkbookCfKind::AboveAverage { above: false, equal_average: true, std_dev: 0 };
        assert_eq!(matched(above.clone(), &["A1:A3"], &grid), col_a(&[3]));
        assert_eq!(matched(above_equal, &["A1:A3"], &grid), col_a(&[2, 3]));
        assert_eq!(matched(below, &["A1:A3"], &grid), col_a(&[1]));
        assert_eq!(matched(below_equal, &["A1:A3"], &grid), col_a(&[1, 2]));
        // Text and blank cells are left out of the average: the mean stays 2.
        let grid = sheet(vec![n(1, 1, 1.0), n(2, 1, 2.0), n(3, 1, 3.0), t(5, 1, "x")]);
        assert_eq!(matched(above.clone(), &["A1:A5"], &grid), col_a(&[3]));
    }

    #[test]
    fn above_std_dev_uses_population_deviation_and_includes_the_boundary() {
        // Mean 3.25, population SD 3.269, threshold 6.519. The sample SD would give 7.025 and exclude 7; Excel matches the population SD.
        let grid = sheet(vec![n(1, 1, 0.0), n(2, 1, 0.0), n(3, 1, 6.0), n(4, 1, 7.0)]);
        let one_sd = WorkbookCfKind::AboveAverage { above: true, equal_average: false, std_dev: 1 };
        assert_eq!(matched(one_sd, &["A1:A4"], &grid), col_a(&[4]));
        // Mean 2, population SD 1: the value 3 is exactly one deviation above, and it matches.
        let grid = sheet(vec![n(1, 1, 1.0), n(2, 1, 3.0)]);
        let one_sd = WorkbookCfKind::AboveAverage { above: true, equal_average: false, std_dev: 1 };
        assert_eq!(matched(one_sd, &["A1:A2"], &grid), col_a(&[2]));
        let below_sd = WorkbookCfKind::AboveAverage { above: false, equal_average: false, std_dev: 1 };
        assert_eq!(matched(below_sd, &["A1:A2"], &grid), col_a(&[1]));
    }

    #[test]
    fn duplicates_are_case_insensitive_and_read_numeric_text_as_numbers() {
        // A1 Apple, A2 apple, A3 blank, A4 5, A5 5, A6 "5" (text), A7 " ", A8 x
        let grid = sheet(vec![t(1, 1, "Apple"), t(2, 1, "apple"), n(4, 1, 5.0), n(5, 1, 5.0), t(6, 1, "5"), t(7, 1, " "), t(8, 1, "x")]);
        let dup = WorkbookCfKind::Duplicate { unique: false };
        assert_eq!(matched(dup, &["A1:A8"], &grid), col_a(&[1, 2, 4, 5, 6]));
        let unique = WorkbookCfKind::Duplicate { unique: true };
        assert_eq!(matched(unique, &["A1:A8"], &grid), col_a(&[7, 8]));
    }

    #[test]
    fn colour_scale_interpolates_linearly_and_rounds_half_up() {
        let values: Vec<_> = (0..=10).map(|v| n(v + 1, 1, f64::from(v))).collect();
        let grid = sheet(values);
        let two_colour = |p2: WorkbookCfPoint, c2: &str| WorkbookCfKind::ColorScale {
            points: vec![point("min", ""), p2],
            colors: vec!["#FFFFFF".into(), c2.into()],
        };
        let formats = vec![block(&["A1:A11"], vec![rule(1, two_colour(point("max", ""), "#000000"), None)])];
        let out = evaluate(&formats, &grid, 20, 5);
        let colour = |row: u32| out[&(row, 1)].scale_fill.clone().unwrap();
        assert_eq!(colour(6), "#808080", "midpoint 127.5 rounds up");
        assert_eq!(colour(2), "#E6E6E6", "229.5 rounds up");
        assert_eq!(colour(1), "#FFFFFF");
        assert_eq!(colour(11), "#000000");
        // Percentile 25 is 2.5 (PERCENTILE.INC): value 2 is 0.8 of the way, value 3 is at the top.
        let formats = vec![block(&["A1:A11"], vec![rule(1, two_colour(point("percentile", "25"), "#000000"), None)])];
        let out = evaluate(&formats, &grid, 20, 5);
        assert_eq!(out[&(3, 1)].scale_fill.as_deref(), Some("#333333"));
        assert_eq!(out[&(4, 1)].scale_fill.as_deref(), Some("#000000"));
        // Percent 50 is 5 (min + 0.5 * range).
        let formats = vec![block(&["A1:A11"], vec![rule(1, two_colour(point("percent", "50"), "#000000"), None)])];
        let out = evaluate(&formats, &grid, 20, 5);
        assert_eq!(out[&(5, 1)].scale_fill.as_deref(), Some("#333333"));
        assert_eq!(out[&(6, 1)].scale_fill.as_deref(), Some("#000000"));
    }

    #[test]
    fn three_colour_scale_hits_its_middle_stop_exactly() {
        let grid = sheet(vec![n(1, 1, 0.0), n(2, 1, 5.0), n(3, 1, 10.0)]);
        let kind = WorkbookCfKind::ColorScale {
            points: vec![point("min", ""), point("percentile", "50"), point("max", "")],
            colors: vec!["#FFFFFF".into(), "#000000".into(), "#FFFFFF".into()],
        };
        let formats = vec![block(&["A1:A3"], vec![rule(1, kind, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        assert_eq!(out[&(2, 1)].scale_fill.as_deref(), Some("#000000"));
        assert_eq!(out[&(1, 1)].scale_fill.as_deref(), Some("#FFFFFF"));
    }

    #[test]
    fn interpolate_clamps_outside_the_stops() {
        let white = [255, 255, 255];
        let black = [0, 0, 0];
        assert_eq!(interpolate(5.0, &[0.0, 10.0], &[white, black]), [128, 128, 128]);
        assert_eq!(interpolate(-1.0, &[0.0, 10.0], &[white, black]), white);
        assert_eq!(interpolate(11.0, &[0.0, 10.0], &[white, black]), black);
        assert_eq!(interpolate(2.5, &[0.0, 5.0, 10.0], &[white, black, white]), [128, 128, 128]);
    }

    #[test]
    fn data_bar_defaults_to_lowest_and_highest_and_clamps() {
        let grid = sheet(vec![n(1, 1, 10.0), n(2, 1, 20.0), n(3, 1, 30.0), n(4, 1, 40.0)]);
        let default_bar = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "FF638EC6".into(), show_value: true };
        let formats = vec![block(&["A1:A4"], vec![rule(1, default_bar, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        let fractions: Vec<f64> = (1..=4).map(|r| out[&(r, 1)].data_bar.as_ref().unwrap().fraction).collect();
        assert_close(fractions[0], 0.0);
        assert_close(fractions[1], 1.0 / 3.0);
        assert_close(fractions[2], 2.0 / 3.0);
        assert_close(fractions[3], 1.0);
        assert_eq!(out[&(1, 1)].data_bar.as_ref().unwrap().color, "#638EC6");
        // Fixed bounds clamp: 30 with max 20 is full, -5 with min 0 is empty.
        let grid = sheet(vec![n(1, 1, 30.0), n(2, 1, -5.0)]);
        let fixed = WorkbookCfKind::DataBar { min: point("num", "0"), max: point("num", "20"), color: "#638EC6".into(), show_value: false };
        let formats = vec![block(&["A1:A2"], vec![rule(1, fixed, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        assert_close(out[&(1, 1)].data_bar.as_ref().unwrap().fraction, 1.0);
        assert_close(out[&(2, 1)].data_bar.as_ref().unwrap().fraction, 0.0);
        assert!(!out[&(1, 1)].data_bar.as_ref().unwrap().show_value);
        // Equal bounds draw a half-width bar (Excel: 242 px of a 484 px full bar).
        let grid = sheet(vec![n(1, 1, 5.0), n(2, 1, 5.0)]);
        let flat = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true };
        let formats = vec![block(&["A1:A2"], vec![rule(1, flat, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        assert_close(out[&(2, 1)].data_bar.as_ref().unwrap().fraction, 0.5);
    }

    #[test]
    fn icon_threshold_is_inclusive_and_reverse_flips_the_index() {
        let grid = sheet(vec![n(1, 1, 0.0), n(2, 1, 9.99), n(3, 1, 10.0), n(4, 1, 19.99), n(5, 1, 20.0), n(6, 1, 25.0)]);
        let set = |reverse: bool| WorkbookCfKind::IconSet {
            set: "3TrafficLights1".into(),
            points: vec![point("min", ""), point("num", "10"), point("num", "20")],
            reverse,
            show_value: true,
        };
        let indices = |reverse: bool| {
            let formats = vec![block(&["A1:A6"], vec![rule(1, set(reverse), None)])];
            let out = evaluate(&formats, &grid, 10, 5);
            (1..=6).map(|r| out[&(r, 1)].icon.as_ref().unwrap().index).collect::<Vec<u32>>()
        };
        assert_eq!(indices(false), vec![0, 0, 1, 1, 2, 2]);
        assert_eq!(indices(true), vec![2, 2, 1, 1, 0, 0]);
        let formats = vec![block(&["A1"], vec![rule(1, set(false), None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        let mark = out[&(1, 1)].icon.clone().unwrap();
        assert_eq!((mark.set.as_str(), mark.count), ("3TrafficLights1", 3));
    }

    #[test]
    fn icon_percent_thresholds_on_a_range_of_0_to_30() {
        // Percent thresholds of 0..30 are 9.9 (33 %) and 20.1 (67 %). Not checked in Excel.
        let grid = sheet(vec![n(1, 1, 0.0), n(2, 1, 10.0), n(3, 1, 20.0), n(4, 1, 30.0)]);
        let kind = WorkbookCfKind::IconSet {
            set: "3TrafficLights1".into(),
            points: vec![point("percent", "0"), point("percent", "33"), point("percent", "67")],
            reverse: false,
            show_value: true,
        };
        let formats = vec![block(&["A1:A4"], vec![rule(1, kind, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        let indices: Vec<u32> = (1..=4).map(|r| out[&(r, 1)].icon.as_ref().unwrap().index).collect();
        assert_eq!(indices, vec![0, 1, 1, 2]);
    }

    #[test]
    fn priority_between_fill_and_colour_scale_follows_the_rule_order() {
        let values: Vec<_> = (0..=10).map(|v| n(v + 1, 1, f64::from(v))).collect();
        let grid = sheet(values);
        let scale = || WorkbookCfKind::ColorScale { points: vec![point("min", ""), point("max", "")], colors: vec!["#FFFFFF".into(), "#000000".into()] };
        let red_above_five = || cell_kind("greaterThan", &["5"]);
        // Scale first: the scale shows on cells above 5 and the fill does not.
        let scale_first = vec![block(&["A1:A11"], vec![rule(1, scale(), None), rule(2, red_above_five(), fill("#FF0000"))])];
        let out = evaluate(&scale_first, &grid, 20, 5);
        assert!(out[&(8, 1)].fill.is_none());
        assert_eq!(out[&(8, 1)].scale_fill.as_deref(), Some("#4D4D4D"));
        // Fill first: the fill wins on cells above 5, and the scale fills the rest.
        let fill_first = vec![block(&["A1:A11"], vec![rule(1, red_above_five(), fill("#FF0000")), rule(2, scale(), None)])];
        let out = evaluate(&fill_first, &grid, 20, 5);
        assert_eq!(out[&(8, 1)].fill.as_deref(), Some("#FF0000"));
        assert!(out[&(8, 1)].scale_fill.is_none());
        assert_eq!(out[&(3, 1)].scale_fill.as_deref(), Some("#CCCCCC"));
    }

    #[test]
    fn clipping_limits_cells_to_the_sheet() {
        let grid = sheet(vec![n(1, 1, 1.0), n(3, 1, 1.0), n(4, 1, 1.0)]);
        let formats = vec![block(&["A1:A100", "Z1"], vec![rule(1, cell_kind("equal", &["1"]), fill("#FF0000"))])];
        let out = evaluate(&formats, &grid, 3, 5);
        assert_eq!(out.keys().copied().collect::<Vec<_>>(), vec![(1, 1), (3, 1)]);
    }

    #[test]
    fn a_block_with_no_range_matches_nothing() {
        let grid = sheet(vec![n(1, 1, 1.0)]);
        let formats = vec![block(&["not a range"], vec![rule(1, cell_kind("equal", &["1"]), fill("#FF0000"))])];
        assert!(evaluate(&formats, &grid, 10, 5).is_empty());
    }

    #[test]
    fn interpolation_helpers_handle_degenerate_inputs() {
        assert_eq!(fold_chars("ABC"), vec!['a', 'b', 'c']);
        assert_eq!(percentile_inc(&[1.0, 2.0, 3.0, 4.0, 100.0], 0.25), Some(2.0));
        assert_eq!(percentile_inc(&[], 0.5), None);
        assert_eq!(percentile_inc(&[1.0, 2.0], 1.5), None);
        assert_eq!(parse_color("FF638EC6"), Ok([0x63, 0x8E, 0xC6]));
        assert_eq!(parse_color("#GG0000"), Err(Unsupported));
        assert_eq!(hex_string([1, 171, 255]), "#01ABFF");
    }
}
