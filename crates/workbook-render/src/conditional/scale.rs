//! Thresholds and colours of colour scales, data bars and icon sets: numeric cells, percentiles and interpolation.

use super::*;

/// Numeric cells of the list with their values. Text, blank and error cells are left out.
pub(super) fn numeric_cells(grid: &dyn CfGrid, cells: &[(u32, u32)]) -> Vec<((u32, u32), f64)> {
    cells
        .iter()
        .filter_map(|&(row, col)| match grid.value(row, col) {
            CfValue::Number(n) if n.is_finite() => Some(((row, col), n)),
            _ => None,
        })
        .collect()
}

pub(super) fn sorted_values(nums: &[((u32, u32), f64)]) -> Vec<f64> {
    let mut values: Vec<f64> = nums.iter().map(|(_, v)| *v).collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    values
}

/// Values of every threshold, or `None` when one cannot be computed (no numbers, or a formula that fails).
pub(super) fn cut_values(cuts: &[Cut], sorted: &[f64], anchor: (u32, u32), grid: &dyn CfGrid) -> Option<Vec<f64>> {
    cuts.iter().map(|cut| cut_value(cut, sorted, anchor, grid)).collect()
}

pub(super) fn cut_value(cut: &Cut, sorted: &[f64], anchor: (u32, u32), grid: &dyn CfGrid) -> Option<f64> {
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
        Cut::Formula(expr) => match eval(expr, &Ctx { grid, anchor, target: anchor, reads: &std::cell::Cell::new(MAX_CF_CELLS) }) {
            Val::Num(n) if n.is_finite() => Some(n),
            _ => None,
        },
    }
}

/// PERCENTILE.INC on sorted values: linear interpolation at rank `p * (n - 1)`.
pub(super) fn percentile_inc(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() || !(0.0..=1.0).contains(&p) {
        return None;
    }
    let rank = (sorted.len() - 1) as f64 * p;
    let lo = rank.floor() as usize;
    let hi = (rank.ceil() as usize).min(sorted.len() - 1);
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64))
}

/// Colour at `x` on the stops (threshold values in order). Values beyond the first or last stop take that stop's colour.
pub(super) fn interpolate(x: f64, stops: &[f64], colors: &[[u8; 3]]) -> [u8; 3] {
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
            // Excel uses a single 0..2 coordinate for three stops. The second segment loses a bit at 1 + 1/3.
            let position = i as f64 + (x - stops[i]) / span;
            return lerp_rgb(colors[i], colors[i + 1], position - i as f64);
        }
    }
    colors[last]
}

pub(super) fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let mut out = [0u8; 3];
    for k in 0..3 {
        let delta = (f64::from(b[k]) - f64::from(a[k])) * t;
        out[k] = (f64::from(a[k]) + delta.trunc()) as u8;
    }
    out
}
