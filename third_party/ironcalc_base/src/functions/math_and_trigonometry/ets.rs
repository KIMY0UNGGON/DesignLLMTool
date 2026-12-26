//! Additive error, trend and seasonality. No clock or online data source.
use crate::{
    calc_result::CalcResult,
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    functions::Function,
    model::Model,
};
use statrs::distribution::{ContinuousCDF, Normal};

impl Model<'_> {
    fn ets_series(
        &mut self,
        node: &Node,
        cell: CellReferenceIndex,
    ) -> Result<Vec<ArrayNode>, CalcResult> {
        let result = self.evaluate_node_with_reference(node, cell);
        match &result {
            CalcResult::Range { left, right } => {
                if left.sheet != right.sheet
                    || (left.row != right.row && left.column != right.column)
                {
                    return Err(CalcResult::new_error(
                        Error::VALUE,
                        cell,
                        "Expected a vector".into(),
                    ));
                }
            }
            CalcResult::Array(_) => {}
            CalcResult::Error { .. } => return Err(result),
            _ => {
                return Err(CalcResult::new_error(
                    Error::VALUE,
                    cell,
                    "Expected a series".into(),
                ))
            }
        }
        Ok(self
            .result_to_array(result, cell)?
            .into_iter()
            .flatten()
            .collect())
    }

    pub(crate) fn ets(
        &mut self,
        kind: &Function,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<CalcResult, CalcResult> {
        use Function::*;
        let conf = *kind == ForecastEtsConfint;
        let season = *kind == ForecastEtsSeasonality;
        let stat = *kind == ForecastEtsStat;
        let first = usize::from(!stat && !season);
        let required = if season { 2 } else { 3 };
        let options = required + usize::from(conf);
        if args.len() < required || args.len() > options + 3 - usize::from(season) {
            return Err(CalcResult::new_args_number_error(cell));
        }
        let error = |e| CalcResult::new_error(e, cell, "Invalid ETS input".into());
        let values = self.ets_series(&args[first], cell)?;
        let times = self.ets_series(&args[first + 1], cell)?;
        if values.len() != times.len() {
            return Err(error(Error::NA));
        }
        let mut option = |i, default| match args.get(i) {
            Some(Node::EmptyArgKind) | None => Ok(default),
            Some(node) => self.get_number(node, cell),
        };
        let target = if first == 1 {
            Some(option(0, 0.0)?)
        } else {
            None
        };
        let statistic = if stat {
            option(2, 0.0)?.trunc() as i32
        } else {
            1
        };
        let level = if conf { option(3, 0.95)? } else { 0.95 };
        let period = if season {
            1.0
        } else {
            option(options, 1.0)?.trunc()
        };
        let completion = option(options + usize::from(!season), 1.0)?;
        let aggregation = option(options + usize::from(!season) + 1, 1.0)?.trunc() as i32;
        if !(1..=8).contains(&statistic)
            || !(0.0..1.0).contains(&level)
            || period < 0.0
            || !matches!(completion, 0.0 | 1.0)
            || !(1..=7).contains(&aggregation)
        {
            return Err(error(Error::NUM));
        }
        let mut points = Vec::with_capacity(times.len());
        for (time, value) in times.into_iter().zip(values) {
            let time = match time {
                ArrayNode::Number(n) => n,
                ArrayNode::Error(e) => return Err(error(e)),
                _ => return Err(error(Error::VALUE)),
            };
            let number = match value {
                ArrayNode::Number(n) => Some(n),
                ArrayNode::Error(e) => return Err(error(e)),
                _ => None,
            };
            points.push((time, number));
        }
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut samples = Vec::new();
        for group in points.chunk_by(|a, b| a.0 == b.0) {
            let mut values: Vec<_> = group.iter().filter_map(|p| p.1).collect();
            let n = values.len() as f64;
            let v = match aggregation {
                2 => n,
                3 => group.len() as f64,
                _ if values.is_empty() => continue,
                4 => values.into_iter().fold(f64::NEG_INFINITY, f64::max),
                5 => {
                    values.sort_by(f64::total_cmp);
                    (values[values.len() / 2] + values[(values.len() - 1) / 2]) * 0.5
                }
                6 => values.into_iter().fold(f64::INFINITY, f64::min),
                7 => values.iter().sum(),
                _ => values.iter().sum::<f64>() / n,
            };
            samples.push((group[0].0, v));
        }
        if samples.len() < 2 {
            return Err(error(Error::NUM));
        }
        let start = samples[0].0;
        let end = samples[samples.len() - 1].0;
        let step = samples
            .windows(2)
            .map(|w| w[1].0 - w[0].0)
            .fold(f64::INFINITY, f64::min);
        if !step.is_finite()
            || step <= 0.0
            || target.is_some_and(|t| t < start || (conf && t <= end))
        {
            return Err(error(Error::NUM));
        }
        let mut series = vec![samples[0].1];
        for pair in samples.windows(2) {
            let gap = (pair[1].0 - pair[0].0) / step;
            if !gap.is_finite()
                || (gap - gap.round()).abs() > 1e-6
                || gap > samples.len() as f64
                || series.len() + gap.round() as usize > samples.len() * 10 / 7
            {
                return Err(error(Error::NUM));
            }
            for j in 1..gap.round() as usize {
                series.push(if completion == 0.0 {
                    0.0
                } else {
                    pair[0].1 + (pair[1].1 - pair[0].1) * j as f64 / gap
                });
            }
            series.push(pair[1].1);
        }
        let period = match period as usize {
            1 => detect_period(&series),
            p if p > 8760 || p > series.len() / 2 => 0,
            p => p,
        };
        if season {
            return Ok(CalcResult::Number(period as f64));
        }
        let model = fit(&series, period, series.len() != samples.len());
        if stat {
            return Ok(CalcResult::Number(
                model.statistic(statistic, &series, step),
            ));
        }
        let h = (target.unwrap_or(end) - end) / step;
        if !h.is_finite() || h.abs() > (1_u64 << 53) as f64 {
            return Err(error(Error::NUM));
        }
        let result = if conf {
            let z = Normal::standard().inverse_cdf((1.0 + level) * 0.5);
            model.confidence(h, z)
        } else {
            let base = h.floor() as i64;
            let low = model.predict(base);
            low + (model.predict(base + 1) - low) * (h - h.floor())
        };
        Ok(CalcResult::Number(result))
    }
}

fn detect_period(y: &[f64]) -> usize {
    // Compare changes so a linear trend does not mask the seasonal cycle.
    let diff: Vec<_> = y.windows(2).map(|w| w[1] - w[0]).collect();
    let stride = (diff.len() / 1024).max(1);
    let loss = |lag: usize| {
        let mut total = 0.0;
        let mut count = 0;
        for i in (lag..diff.len()).step_by(stride) {
            total += (diff[i] - diff[i - lag]).powi(2);
            count += 1;
        }
        total / count.max(1) as f64
    };
    let mut best = (0, loss(1));
    for lag in 2..=(y.len() / 3).min(8760) {
        let score = loss(lag);
        if score < best.1 {
            best = (lag, score);
        }
    }
    best.0
}

struct Fit {
    level: f64,
    trend: f64,
    factors: Vec<f64>,
    errors: Vec<f64>,
    weights: [f64; 3],
}

impl Fit {
    fn predict(&self, h: i64) -> f64 {
        let i = (self.errors.len() as i64 - 1 + h).rem_euclid(self.factors.len() as i64);
        self.level + self.trend * h as f64 + self.factors[i as usize]
    }

    fn confidence(&self, h: f64, z: f64) -> f64 {
        let [a, b, g] = self.weights;
        let m = self.factors.len() as f64;
        let rms =
            (self.errors.iter().map(|e| e * e).sum::<f64>() / self.errors.len() as f64).sqrt();
        let width = |n: f64| {
            let k = (n / m).floor();
            let variance = 1.0
                + n * a * a
                + a * b * n * (n + 1.0)
                + b * b * n * (n + 1.0) * (2.0 * n + 1.0) / 6.0
                + k * g * (2.0 * a + g + b * m * (k + 1.0));
            rms * z * variance.sqrt()
        };
        let n = (h - 1.0).max(0.0);
        width(n.floor()) + (width(n.ceil()) - width(n.floor())) * n.fract()
    }

    fn statistic(&self, k: i32, y: &[f64], step: f64) -> f64 {
        let start = y.len() * 2 / 3;
        let tail = &self.errors[start..];
        let mean = |sum: f64| sum / tail.len() as f64;
        let mae = mean(tail.iter().map(|e| e.abs()).sum());
        match k {
            1..=3 => self.weights[(k - 1) as usize],
            4 => {
                let scale =
                    y.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (y.len() - 1) as f64;
                if scale == 0.0 {
                    0.0
                } else {
                    mae / scale
                }
            }
            5 => mean(
                tail.iter()
                    .zip(&y[start..])
                    .map(|(e, v)| {
                        let denom = v.abs() + (v - e).abs();
                        if denom == 0.0 {
                            0.0
                        } else {
                            2.0 * e.abs() / denom
                        }
                    })
                    .sum(),
            ),
            6 => mae,
            7 => mean(tail.iter().map(|e| e * e).sum()).sqrt(),
            _ => step,
        }
    }
}

fn fit(y: &[f64], period: usize, gaps: bool) -> Fit {
    let (trend, factors) = initial(y, period);
    let run = |weights: [f64; 3]| {
        let [a, b, g] = weights;
        let mut model = Fit {
            level: y[0] - factors[0],
            trend,
            factors: factors.clone(),
            errors: vec![0.0],
            weights,
        };
        for (i, &value) in y.iter().enumerate().skip(1) {
            let j = i % model.factors.len();
            let predicted = model.level + model.trend;
            let e = value - (predicted + model.factors[j]);
            model.errors.push(e);
            model.level = predicted + a * e;
            model.trend += b * e;
            model.factors[j] += g * e;
        }
        model
    };
    // shortcut: calibrated Excel 16 candidate grid, expand when more seasonal histories are measured.
    let seasonal = period > 0;
    let mut best = if seasonal {
        run([0.998, 0.249, 0.001])
    } else {
        run([0.9, 0.001, 0.0])
    };
    let stop = if seasonal {
        y.len()
    } else {
        (y.len() * 2 / 3).max(2)
    };
    let score = |model: &Fit| model.errors[..stop].iter().map(|e| e * e).sum::<f64>();
    let mut loss = score(&best);
    if loss <= f64::EPSILON * f64::EPSILON * y.iter().map(|v| v * v).sum::<f64>() * 16.0 {
        return best;
    }
    if gaps && seasonal {
        // Avoid fitting a jump at an interpolated point to a repeating pattern.
        let smooth = run([0.501, 0.001, 0.001]);
        let training = &smooth.errors[..y.len() * 2 / 3];
        if training.iter().map(|v| v * v).sum::<f64>() < score(&smooth) * 0.01 {
            return smooth;
        }
    }
    let alphas: &[f64] = if seasonal {
        &[0.002, 0.126, 0.251, 0.501, 0.751, 0.998]
    } else {
        &[0.002, 0.1, 0.126, 0.25, 0.5, 0.75, 0.9]
    };
    let gammas: &[f64] = if seasonal {
        &[0.001, 0.125, 0.25, 0.5, 0.75]
    } else {
        &[0.0]
    };
    for &a in alphas {
        for &g in gammas {
            if seasonal && !(0.127..1.0).contains(&(a + g)) {
                continue;
            }
            for b in [0.001, 0.125, 0.249, 0.5] {
                if b >= a {
                    break;
                }
                let trial = run([a, b, g]);
                let cost = score(&trial);
                if cost < loss {
                    best = trial;
                    loss = cost;
                }
            }
        }
    }
    best
}

fn initial(y: &[f64], period: usize) -> (f64, Vec<f64>) {
    // Short-series initialization filters measured by unit perturbations.
    // Each seasonal contrast cancels both a constant and a linear trend.
    let dot = |weights: [i32; 12], scale: f64| {
        y.iter()
            .zip(weights)
            .map(|(v, w)| v * f64::from(w))
            .sum::<f64>()
            / scale
    };
    if period == 4 && y.len() >= 12 {
        let trend = dot(
            [
                -1391, -1135, -2047, -2431, -104, -640, 64, 128, 1495, 1775, 1983, 2303,
            ],
            58240.0,
        );
        return (
            trend,
            vec![
                0.0,
                dot([-1, 7, -1, 1, -16, 8, 0, 0, 1, 1, 1, -1], 16.0),
                dot([-5, -5, 59, 11, -120, 0, 64, 0, -3, 5, 5, -11], 128.0),
                dot([0, 0, -1, 8, -8, 0, 0, 0, 0, 0, 1, 0], 8.0),
            ],
        );
    }
    let n = y.len() as f64;
    let slope = |s: &[f64]| {
        y.iter()
            .enumerate()
            .map(|(i, v)| (i as f64 - (n - 1.0) * 0.5) * (v - s[i % s.len()]))
            .sum::<f64>()
            * 12.0
            / (n * (n * n - 1.0))
    };
    let mut factors = vec![0.0; period.max(1)];
    if period == 3 && y.len() >= 12 {
        factors[1] = dot([-10, 17, -1, -11, 16, -2, -14, 1, 1, -1, 2, 2], 36.0);
        factors[2] = dot([-10, 2, 17, -11, 1, 16, -14, -2, 1, -1, -1, 2], 36.0);
    } else if period > 0 {
        let t = y.iter().zip(&y[period..]).map(|(a, b)| b - a).sum::<f64>()
            / ((y.len() - period) * period) as f64;
        for (j, v) in factors.iter_mut().enumerate() {
            let mut count = 0;
            for i in (j..y.len()).step_by(period) {
                *v += y[i] - t * i as f64;
                count += 1;
            }
            *v /= count as f64;
        }
    }
    (slope(&factors), factors)
}
