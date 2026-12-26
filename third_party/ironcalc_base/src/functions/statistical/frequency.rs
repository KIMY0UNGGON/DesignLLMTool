use crate::constants::LAST_ROW;
use crate::expressions::parser::ArrayNode;
use crate::expressions::types::CellReferenceIndex;
use crate::functions::Function;
use crate::{calc_result::CalcResult, expressions::parser::Node, model::Model};

impl<'a> Model<'a> {
    // For a column comparison with scalar branches every unused row produces the same
    // IF result. Evaluate one of them and retain its multiplicity, even for blank criteria.
    fn frequency_column(&mut self, arg: &Node, cell: CellReferenceIndex) -> Option<(Node, usize)> {
        let scalar = |n: &Node| {
            matches!(
                n,
                Node::NumberKind(_)
                    | Node::BooleanKind(_)
                    | Node::StringKind(_)
                    | Node::ReferenceKind { .. }
                    | Node::FunctionKind {
                        kind: Function::Match,
                        ..
                    }
            )
        };
        let mut expression = arg.clone();
        let conditional = match &mut expression {
            Node::FunctionKind {
                kind: Function::Iferror,
                args,
            } if args.len() == 2 && scalar(&args[1]) => &mut args[0],
            other => other,
        };
        let Node::FunctionKind {
            kind: Function::If,
            args,
        } = conditional
        else {
            return None;
        };
        if !(2..=3).contains(&args.len()) || !args[1..].iter().all(scalar) {
            return None;
        }
        let Node::CompareKind { left, right, .. } = &mut args[0] else {
            return None;
        };
        if !scalar(right) {
            return None;
        }
        let Node::RangeKind {
            sheet_index,
            absolute_row1: true,
            row1: 1,
            absolute_row2: true,
            row2,
            column1,
            column2,
            absolute_column1,
            absolute_column2,
            ..
        } = left.as_mut()
        else {
            return None;
        };
        if *row2 != LAST_ROW || column1 != column2 || absolute_column1 != absolute_column2 {
            return None;
        }
        let column = if *absolute_column1 {
            *column1
        } else {
            *column1 + cell.column
        };
        let (last, _) = self
            .clip_to_used_area(*sheet_index, 1, column, LAST_ROW, column)
            .ok()?;
        if last >= LAST_ROW - 1 {
            return None;
        }
        *row2 = last + 1;
        Some((expression, (LAST_ROW - last - 1) as usize))
    }

    fn collect_freq_values(
        &mut self,
        arg: &Node,
        cell: CellReferenceIndex,
    ) -> Result<Vec<f64>, CalcResult> {
        let compact = self.frequency_column(arg, cell);
        let (arg, repeat) = compact.as_ref().map_or((arg, 0), |(expr, n)| (expr, *n));
        match self.evaluate_node_in_context(arg, cell) {
            CalcResult::Range { left, right } => match self.values_from_range(left, right) {
                Ok(v) => Ok(v.into_iter().flatten().collect()),
                Err(e) => Err(e),
            },
            CalcResult::Array(arr) => match self.values_from_array(arr) {
                Ok(v) => {
                    let tail = v.last().copied().flatten();
                    let mut numbers: Vec<_> = v.into_iter().flatten().collect();
                    if let Some(value) = tail {
                        numbers.resize(numbers.len() + repeat, value);
                    }
                    Ok(numbers)
                }
                Err(e) => Err(CalcResult::new_error(e, cell, "Error in array".to_string())),
            },
            CalcResult::Number(n) => Ok(vec![n]),
            error @ CalcResult::Error { .. } => Err(error),
            CalcResult::String(_) | CalcResult::Boolean(_)
                if !matches!(arg, Node::ReferenceKind { .. }) =>
            {
                Err(CalcResult::new_error(
                    crate::expressions::token::Error::VALUE,
                    cell,
                    "FREQUENCY expects a numeric array".to_string(),
                ))
            }
            _ => Ok(vec![]),
        }
    }

    // FREQUENCY(data_array, bins_array)
    // Returns a vertical array: result[i] = count of values in the i-th bin interval.
    // The result has one more element than bins_array.
    pub(crate) fn fn_frequency(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }

        let data = match self.collect_freq_values(&args[0], cell) {
            Ok(v) => v,
            Err(e) => return e,
        };

        let bins_raw = match self.collect_freq_values(&args[1], cell) {
            Ok(v) => v,
            Err(e) => return e,
        };

        let bins_raw = if bins_raw.is_empty() {
            vec![0.0]
        } else {
            bins_raw
        };

        let n_bins = bins_raw.len();

        // Sort bins by value but remember their original positions so that output
        // is placed back in the original (unsorted) bin order, matching Excel.
        let mut indexed_bins: Vec<(f64, usize)> = bins_raw
            .into_iter()
            .enumerate()
            .map(|(i, v)| (v, i))
            .collect();
        indexed_bins.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // sorted_bins[i] = (value, original_index)
        let sorted_vals: Vec<f64> = indexed_bins.iter().map(|&(v, _)| v).collect();

        // counts[i] is the count for sorted bin i; counts[n_bins] is the overflow bucket.
        let mut sorted_counts = vec![0u64; n_bins + 1];
        for &val in &data {
            let idx = sorted_vals.partition_point(|&b| b < val);
            sorted_counts[idx] += 1;
        }

        // Map sorted counts back to original bin positions.
        let mut result_counts = vec![0u64; n_bins + 1];
        for (sorted_idx, &(_, orig_idx)) in indexed_bins.iter().enumerate() {
            result_counts[orig_idx] = sorted_counts[sorted_idx];
        }
        // The overflow bucket is always last.
        result_counts[n_bins] = sorted_counts[n_bins];

        let result: Vec<Vec<ArrayNode>> = result_counts
            .iter()
            .map(|&c| vec![ArrayNode::Number(c as f64)])
            .collect();

        CalcResult::Array(result)
    }
}
