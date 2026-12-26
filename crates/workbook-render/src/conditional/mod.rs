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
//!   in RGB. Excel truncates the signed change to each channel before adding it to the first colour.
//! - Data bar `min` and `max` are the lowest and highest numeric values. When they are equal, the bar is half the cell.
//! - An icon is reached when the value is greater than or equal to its threshold. A threshold with `gte` false (Excel's
//!   "greater than", `cfvo/@gte="0"`) needs a value strictly above it; the lowest threshold is always reached.
//! - `cellIs`: a blank cell counts as 0 against a number and as "" against text. Text sorts after numbers. Text equality
//!   is case-insensitive. `between` takes its bounds in either order. Error values never match.
//! - `containsText` and `notContainsText` use SEARCH semantics (`*`, `?` and `~` are wildcards). `notContainsText` also
//!   matches blank and error cells. `beginsWith` and `endsWith` compare case-insensitively, without wildcards.
//! - `expression` matches when its formula gives TRUE or a non-zero number. Text, blank and error results do not match.
//! - Rules this module cannot evaluate (unknown operators or functions, cross-sheet references,
//!   invalid colours) match no cell. `evaluate_detailed` counts them.

use crate::a1::{column_index, MAX_COLUMN, MAX_ROW};
use crate::color::rgb_text as hex_string;
use crate::geometry::{parse_range, Span};
use designllm_contracts::{WorkbookCfKind, WorkbookCfPoint, WorkbookConditionalFormat, WorkbookDataBarAxis, WorkbookDataBarOptions, WorkbookDxf};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

pub(crate) mod dates;
mod formula;
mod rules;
mod scale;

use formula::*;
use rules::*;
use scale::*;

/// A cell value as the evaluator reads it. `Error` carries the error text, such as `#N/A`.
#[derive(Debug, Clone, PartialEq)]
pub enum CfValue {
    Blank,
    Number(f64),
    Boolean(bool),
    Text(String),
    Error(String),
}

/// Cell values for the evaluator. `row` and `col` are 1-based, like A1 references.
pub trait CfGrid {
    fn value(&self, row: u32, col: u32) -> CfValue;
}

/// A data bar's position and length as fractions of the cell width, its colours, and an optional axis.
#[derive(Debug, Clone, PartialEq)]
pub struct DataBarMark {
    pub start: f64,
    pub fraction: f64,
    pub color: String,
    pub show_value: bool,
    pub gradient: bool,
    pub border_color: Option<String>,
    pub axis: Option<(f64, String)>,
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
    pub bar_reversed: bool,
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
    evaluate_at(formats, grid, rows, cols, None)
}

pub(crate) fn evaluate_at(formats: &[WorkbookConditionalFormat], grid: &dyn CfGrid, rows: u32, cols: u32, today: Option<i32>) -> CfEvaluation {
    let mut result = CfEvaluation::default();
    let mut prepared: Vec<Prepared> = Vec::new();
    let mut seq = 0usize;
    // Cell evaluations left for the whole sheet: each rule spends one per cell it runs on.
    let mut budget = MAX_CF_CELLS;
    for block in formats {
        let areas: Vec<Span> = block
            .ranges
            .iter()
            .flat_map(|text| text.split(|c: char| c.is_whitespace() || c == ','))
            .filter(|part| !part.is_empty())
            .filter_map(parse_range)
            .collect();
        let anchor = areas.first().map(|first| (first.r0, first.c0));
        let cells: Rc<[(u32, u32)]> = clipped_cells(&areas, rows, cols, budget).into();
        for rule in &block.rules {
            let this_seq = seq;
            seq += 1;
            // A block without a usable range matches nothing.
            let Some(anchor) = anchor else { continue };
            match plan_for(&rule.kind, today) {
                Ok(plan) => {
                    // The rules of a block share its cells; a rule past the budget runs on the cells that fit, in row order.
                    let count = cells.len().min(budget);
                    budget -= count;
                    let cells = if count == cells.len() { Rc::clone(&cells) } else { cells[..count].into() };
                    prepared.push(Prepared {
                        priority: rule.priority,
                        seq: this_seq,
                        stop: rule.stop_if_true,
                        format: rule.format.as_ref(),
                        cells,
                        anchor,
                        plan,
                    })
                }
                Err(Unsupported) => result.unsupported_rules += 1,
            }
        }
    }
    prepared.sort_by_key(|rule| (rule.priority, rule.seq));
    let mut stopped: BTreeSet<(u32, u32)> = BTreeSet::new();
    let reads = std::cell::Cell::new(MAX_CF_CELLS * 10);
    for rule in &mut prepared {
        let ctx = Ctx { grid, anchor: rule.anchor, target: rule.anchor, reads: &reads };
        match &mut rule.plan {
            Plan::Expression { expr } => fold_aggregates(expr, &ctx),
            Plan::CellIs { operands, .. } => {
                for expr in operands { fold_aggregates(expr, &ctx); }
            }
            _ => {}
        }
        for (cell, effect) in run_plan(rule, grid, &reads) {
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
    cells: Rc<[(u32, u32)]>,
    anchor: (u32, u32),
    plan: Plan,
}

/// Cell evaluations of all the conditional-format rules of a sheet together (a rule spends one per cell of its ranges), so
/// whole-sheet ranges (`A1:XFD1048576`) in many blocks and rules stay bounded in time and memory.
const MAX_CF_CELLS: usize = 500_000;

/// Cells of the ranges, clipped to `rows` x `cols`, in row-major order without duplicates. At most `limit` cells are visited;
/// an area repeated in the list is visited once, and an area wholly outside the clip is skipped without visiting its rows.
fn clipped_cells(areas: &[Span], rows: u32, cols: u32, limit: usize) -> Vec<(u32, u32)> {
    let mut areas = areas.to_vec();
    areas.sort_unstable_by_key(|a| (a.r0, a.c0, a.r1, a.c1));
    areas.dedup();
    let mut out = Vec::new();
    'areas: for area in &areas {
        let (last_row, last_col) = (area.r1.min(rows), area.c1.min(cols));
        if area.r0 > last_row || area.c0 > last_col {
            continue;
        }
        for row in area.r0..=last_row {
            for col in area.c0..=last_col {
                if out.len() >= limit {
                    break 'areas;
                }
                out.push((row, col));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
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
        Effect::Bar(bar, reversed) => {
            if entry.data_bar.is_none() {
                entry.data_bar = Some(bar);
                entry.bar_reversed = reversed;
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
        WorkbookCfPoint { kind: kind.to_string(), value: value.to_string(), gte: true }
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
    fn relative_formulas_use_the_target_and_bounded_ranges() {
        let grid = sheet(vec![n(1, 1, 2.0), n(2, 1, 4.0), t(3, 1, "apple"), e(4, 1, "#N/A"), t(5, 1, "  ")]);
        let hit = |formula: &str| matched(WorkbookCfKind::Expression { formula: formula.into() }, &["B1:B5"], &grid);
        assert_eq!(hit("AND(MOD(ROW(),2)=0,COLUMN()=2)"), vec![(2, 2), (4, 2)]);
        assert_eq!(hit("AND(ISNUMBER(A1),A1>AVERAGE($A$1:$A$3))"), vec![(2, 2)]);
        assert_eq!(hit("SUM(A1:A2)=6"), vec![(1, 2)]);
        assert_eq!(hit("AND(MAX($A$1:$A$2)=4,MIN($A$1:$A$2)=2,COUNT($A$1:$A$5)=2)").len(), 5);
        assert_eq!(hit(r#"AND(COUNTIF($A$1:$A$5,"a*")=1,COUNTIF($A$1:$A$5,">2")=1)"#).len(), 5);
        assert_eq!(hit("ISERROR(AVERAGE($A$1:$A$4))").len(), 5);
        assert_eq!(hit("LEN(TRIM(A1))=0"), vec![(5, 2)]);
        assert_eq!(hit("IFERROR(LEN(TRIM(A1))>0,TRUE)").len(), 4);
        assert!(hit("SUM(A1:XFD1048576)>0").is_empty());
        let grid = sheet(vec![n(1, 1, 1.0), n(3000, 1, 10.0)]);
        let expr = WorkbookCfKind::Expression { formula: "A1>AVERAGE($A$1:$A$3000)".into() };
        let rules = [block(&["A1:A3000"], vec![rule(1, expr, fill("#FF0000"))])];
        assert_eq!(evaluate(&rules, &grid, 3000, 1).into_keys().collect::<Vec<_>>(), col_a(&[3000]));
    }

    #[test]
    fn all_ten_periods_use_the_print_date_and_sunday_weeks() {
        // Excel 16 DisplayFormat on 2026-12-26. A7 and A8 are EDATE offsets.
        let today = dates::serial("2026-12-26").unwrap();
        assert_eq!(today, 46382);
        let grid = sheet([0, -1, 1, -6, -7, 7, -30, 31].into_iter().enumerate()
            .map(|(i, offset)| n(i as u32 + 1, 1, f64::from(today + offset) + 0.5)).collect());
        for (period, rows) in [
            ("today", vec![1]), ("yesterday", vec![2]), ("tomorrow", vec![3]),
            ("last7Days", vec![1, 2, 4]), ("thisWeek", vec![1, 2, 4]), ("lastWeek", vec![5]),
            ("nextWeek", vec![3, 6]), ("thisMonth", vec![1, 2, 3, 4, 5]),
            ("lastMonth", vec![7]), ("nextMonth", vec![6, 8]),
        ] {
            let kind = WorkbookCfKind::TimePeriod { period: period.into() };
            let rules = [block(&["A1:A8"], vec![rule(1, kind, fill("#FFAABB"))])];
            let out = evaluate_at(&rules, &grid, 8, 1, Some(today));
            assert_eq!(out.cells.into_keys().collect::<Vec<_>>(), col_a(&rows), "{period}");
        }
        let sunday = dates::serial("2026-12-13").unwrap();
        assert_eq!(dates::period("thisWeek", Some(sunday)), Some(sunday..sunday + 7));
        assert_eq!(dates::period("lastMonth", dates::serial("2024-03-01")).unwrap().len(), 29);
    }

    #[test]
    fn error_values_booleans_and_wildcards_have_distinct_identities() {
        let grid = sheet(vec![t(1, 1, "abc"), t(2, 1, "a*c"), e(3, 1, "#N/A"),
            ((4, 1), CfValue::Boolean(true)), t(5, 1, "TRUE"), n(6, 1, 1.0)]);
        assert_eq!(matched(WorkbookCfKind::Duplicate { unique: false }, &["A1:A7"], &grid), col_a(&[2]));
        assert_eq!(matched(WorkbookCfKind::Duplicate { unique: true }, &["A1:A7"], &grid), col_a(&[1, 3, 4, 5, 6]));
        assert_eq!(matched(WorkbookCfKind::Expression { formula: "ISTEXT(A1)".into() }, &["A1:A7"], &grid), col_a(&[1, 2, 5]));
        let grid = sheet(vec![n(1, 1, 0.0), n(2, 1, 1.0), e(3, 1, "#N/A")]);
        for above in [false, true] {
            let kind = WorkbookCfKind::AboveAverage { above, equal_average: false, std_dev: 1 };
            assert!(matched(kind, &["A1:A3"], &grid).is_empty());
        }
    }

    #[test]
    fn excel_truncates_changes_on_the_two_segments_of_a_colour_scale() {
        let (red, yellow, green) = ([248, 105, 107], [255, 235, 132], [99, 190, 123]);
        assert_eq!(interpolate(10.0, &[-8.0, 20.0], &[red, green]), [153, 159, 117]);
        assert_eq!(interpolate(10.0, &[-8.0, 5.0, 20.0], &[red, yellow, green]), [204, 221, 130]);
        assert_eq!(interpolate(10.0, &[5.0, 20.0], &[yellow, green]), [203, 220, 129]);
    }

    #[test]
    fn bar_length_direction_and_axis_are_independent() {
        use designllm_drawingml_chart::workbook::BarLayout;
        let grid = sheet(vec![n(1, 1, -8.0), n(2, 1, 0.0), n(3, 1, 20.0)]);
        let bars = |layout: BarLayout, axis, mut min: WorkbookCfPoint| {
            layout.attach(&mut min);
            let options = Some(WorkbookDataBarOptions { axis, ..Default::default() });
            let kind = WorkbookCfKind::DataBar { min, max: point("max", ""), color: "#638EC6".into(), show_value: true, options };
            evaluate(&[block(&["A1:A3"], vec![rule(1, kind, None)])], &grid, 3, 1)
                .into_values().map(|o| o.data_bar.unwrap()).collect::<Vec<_>>()
        };
        let old = bars(BarLayout { min: 10, max: 90, rtl: false }, WorkbookDataBarAxis::NoAxis, point("min", ""));
        assert_close(old[0].fraction, 0.1);
        assert_close(old[2].fraction, 0.9);
        let limited = bars(BarLayout { min: 20, max: 80, rtl: false }, WorkbookDataBarAxis::Automatic, point("min", ""));
        assert_close(limited[1].axis.as_ref().unwrap().0, 0.2 + 0.6 * 8.0 / 28.0);
        assert_close(limited[0].start, 0.1);
        assert_close(limited[2].start + limited[2].fraction, 0.9);
        let rtl = bars(BarLayout { rtl: true, ..Default::default() }, WorkbookDataBarAxis::Automatic, point("min", ""));
        assert_close(rtl[0].start, 20.0 / 28.0);
        assert_close(rtl[2].start, 0.0);
        assert_close(rtl[2].fraction, 20.0 / 28.0);
        let fixed = bars(BarLayout::default(), WorkbookDataBarAxis::Automatic, point("num", "0"));
        assert!(fixed.iter().all(|b| b.axis.is_none()));
        assert_eq!(fixed[0].fraction, 0.0);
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
        for formula in ["SUM(A1:)>0", "A1:A3>0", "Sheet2!A1>0", "VLOOKUP(A1,A1:A3,1,0)>0", "A1%>0"] {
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
                rule(3, WorkbookCfKind::DataBar { min: point("min", ""), max: point("nope", ""), color: "#638EC6".into(), show_value: true, options: None }, None),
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
        let ctx = Ctx { reads: &std::cell::Cell::new(MAX_CF_CELLS), grid: &grid, anchor: (1, 1), target: (1, 1) };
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
        assert_eq!(value("SUM(1,2)"), Val::Num(3.0));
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
    fn colour_scale_truncates_the_channel_delta() {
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
        let default_bar = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "FF638EC6".into(), show_value: true, options: None };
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
        let fixed = WorkbookCfKind::DataBar { min: point("num", "0"), max: point("num", "20"), color: "#638EC6".into(), show_value: false, options: None };
        let formats = vec![block(&["A1:A2"], vec![rule(1, fixed, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        assert_close(out[&(1, 1)].data_bar.as_ref().unwrap().fraction, 1.0);
        assert_close(out[&(2, 1)].data_bar.as_ref().unwrap().fraction, 0.0);
        assert!(!out[&(1, 1)].data_bar.as_ref().unwrap().show_value);
        // Equal bounds draw a half-width bar (Excel: 242 px of a 484 px full bar).
        let grid = sheet(vec![n(1, 1, 5.0), n(2, 1, 5.0)]);
        let flat = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true, options: None };
        let formats = vec![block(&["A1:A2"], vec![rule(1, flat, None)])];
        let out = evaluate(&formats, &grid, 10, 5);
        assert_close(out[&(2, 1)].data_bar.as_ref().unwrap().fraction, 0.5);
    }

    #[test]
    fn negative_data_bars_use_the_saved_axis_and_colors() {
        let grid = sheet(vec![n(1, 1, -10.0), n(2, 1, 0.0), n(3, 1, 20.0)]);
        let options = WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Automatic, axis_color: Some("#010203".into()), negative_fill_color: Some("#FF0000".into()), gradient: false, ..Default::default() };
        let kind = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true, options: Some(options) };
        let out = evaluate(&[block(&["A1:A3"], vec![rule(1, kind, None)])], &grid, 10, 5);
        let negative = out[&(1, 1)].data_bar.as_ref().unwrap();
        assert_close(negative.start, 0.0);
        assert_close(negative.fraction, 1.0 / 3.0);
        assert_eq!(negative.color, "#FF0000");
        assert!(!negative.gradient);
        assert_eq!(negative.axis.as_ref().unwrap().1, "#010203");
        assert_close(out[&(2, 1)].data_bar.as_ref().unwrap().fraction, 0.0);
        let positive = out[&(3, 1)].data_bar.as_ref().unwrap();
        assert_close(positive.start, 1.0 / 3.0);
        assert_close(positive.fraction, 2.0 / 3.0);
        assert_eq!(positive.color, "#638EC6");
        let options = WorkbookDataBarOptions { axis: WorkbookDataBarAxis::Midpoint, ..Default::default() };
        let kind = WorkbookCfKind::DataBar { min: point("min", ""), max: point("max", ""), color: "#638EC6".into(), show_value: true, options: Some(options) };
        let out = evaluate(&[block(&["A1:A3"], vec![rule(1, kind, None)])], &grid, 10, 5);
        assert_close(out[&(1, 1)].data_bar.as_ref().unwrap().start, 0.25);
        assert_close(out[&(1, 1)].data_bar.as_ref().unwrap().fraction, 0.25);
        assert_close(out[&(3, 1)].data_bar.as_ref().unwrap().start, 0.5);
        assert_close(out[&(3, 1)].data_bar.as_ref().unwrap().fraction, 0.5);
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
    fn icon_greater_than_threshold_needs_a_value_above_it() {
        // Excel 16 (docs/office/excel-cf.jsonl, icon/icon_flags_gt/col): 3Flags with thresholds 0 %, then 5 and 10 set to
        // "greater than" (cfvo gte="0"). A value equal to a threshold does not reach it: 5 is icon 0, 10 is icon 1.
        let values = [5.0, 10.0, 10.0, -3.0, 7.5, 0.0, 20.0, 2.5, -8.0];
        let grid = sheet(values.iter().enumerate().map(|(i, &v)| n(i as u32 + 1, 1, v)).collect());
        let greater = |value: &str| WorkbookCfPoint { gte: false, ..point("num", value) };
        let kind = WorkbookCfKind::IconSet { set: "3Flags".into(), points: vec![point("percent", "0"), greater("5"), greater("10")], reverse: false, show_value: true };
        let out = evaluate(&[block(&["A1:A9"], vec![rule(1, kind, None)])], &grid, 10, 5);
        let indices: Vec<u32> = (1..=9).map(|r| out[&(r, 1)].icon.as_ref().unwrap().index).collect();
        assert_eq!(indices, vec![0, 1, 1, 0, 1, 0, 2, 0, 0]);
    }

    #[test]
    fn a_block_with_no_range_matches_nothing() {
        let grid = sheet(vec![n(1, 1, 1.0)]);
        let formats = vec![block(&["not a range"], vec![rule(1, cell_kind("equal", &["1"]), fill("#FF0000"))])];
        assert!(evaluate(&formats, &grid, 10, 5).is_empty());
    }

    #[test]
    fn deep_or_long_formulas_do_not_apply_instead_of_overflowing_the_stack() {
        let nested = |depth: usize| format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        assert!(parse_formula(&nested(MAX_NESTING)).is_ok());
        assert!(parse_formula(&nested(MAX_NESTING + 1)).is_err());
        // Within the length limit, so the nesting limit refuses them.
        assert!(parse_formula(&nested(4_000)).is_err());
        assert!(parse_formula(&format!("{}1", "-".repeat(8_000))).is_err());
        assert!(parse_formula(&format!("{}1{}", "ABS(".repeat(1_500), ")".repeat(1_500))).is_err());
        assert!(parse_formula(&format!("--{}", nested(MAX_NESTING - 2))).is_ok(), "signs count as nesting too");
        assert!(parse_formula(&format!("--{}", nested(MAX_NESTING - 1))).is_err());
        assert!(parse_formula(&nested(100_000)).is_err());
        // A long flat sum is one chain, not a deep tree: it parses and evaluates.
        let grid = sheet(vec![]);
        let ctx = Ctx { reads: &std::cell::Cell::new(MAX_CF_CELLS), grid: &grid, anchor: (1, 1), target: (1, 1) };
        let sum = format!("{}1", "1+".repeat(4_000));
        assert_eq!(eval(&parse_formula(&sum).expect("a flat sum"), &ctx), Val::Num(4_001.0));
        assert!(parse_formula(&format!("{}1", "1+".repeat(MAX_FORMULA_CHARS))).is_err(), "longer than Excel allows");
        // Through the evaluator, such a rule is unsupported and matches nothing.
        let formats = vec![block(&["A1"], vec![rule(1, WorkbookCfKind::Expression { formula: nested(4_000) }, fill("#FF0000"))])];
        let detail = evaluate_detailed(&formats, &grid, 10, 10);
        assert!(detail.cells.is_empty());
        assert_eq!(detail.unsupported_rules, 1);
    }

    #[test]
    fn the_cell_budget_is_shared_by_every_block_and_rule() {
        /// A blank sheet that counts its reads.
        struct Counting(std::cell::Cell<usize>);
        impl CfGrid for Counting {
            fn value(&self, _row: u32, _col: u32) -> CfValue {
                self.0.set(self.0.get() + 1);
                CfValue::Blank
            }
        }
        let grid = Counting(std::cell::Cell::new(0));
        // Blank is 0, never above 1: every cell is read and none matches.
        let above_one = || cell_kind("greaterThan", &["1"]);
        let whole = || block(&["A1:XFD1048576 A1:XFD1048576"], vec![rule(1, above_one(), fill("#FF0000")), rule(2, above_one(), fill("#00FF00"))]);
        let formats: Vec<_> = (0..8).map(|_| whole()).collect();
        assert!(evaluate(&formats, &grid, MAX_ROW, MAX_COLUMN).is_empty());
        assert_eq!(grid.0.get(), MAX_CF_CELLS, "eight blocks of two rules read the sheet's budget once in all");
        // An area outside the clip is skipped without walking its rows; a repeated area is visited once.
        assert!(clipped_cells(&[Span { r0: 1, r1: MAX_ROW, c0: MAX_COLUMN, c1: MAX_COLUMN }], MAX_ROW, 5, usize::MAX).is_empty());
        let a = Span { r0: 1, r1: 2, c0: 1, c1: 2 };
        assert_eq!(clipped_cells(&[a, a], 10, 10, 4), vec![(1, 1), (1, 2), (2, 1), (2, 2)]);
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
