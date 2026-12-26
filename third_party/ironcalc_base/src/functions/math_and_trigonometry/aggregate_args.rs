use crate::{
    calc_result::{CalcResult, Range},
    constants::{LAST_COLUMN, LAST_ROW},
    expressions::{
        parser::{ArrayNode, Node},
        token::Error,
        types::CellReferenceIndex,
    },
    functions::Function,
    model::Model,
};

fn range_node(range: Range) -> Node {
    Node::RangeKind {
        sheet_name: None,
        sheet_index: range.left.sheet,
        absolute_row1: true,
        absolute_column1: true,
        absolute_row2: true,
        absolute_column2: true,
        row1: range.left.row,
        column1: range.left.column,
        row2: range.right.row,
        column2: range.right.column,
    }
}

impl Model<'_> {
    pub(crate) fn covariance_pairs(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<Vec<Node>, CalcResult> {
        let (_, _, xs, ys) = self.fn_get_two_matrices(args, cell)?;
        let mut left = Vec::new();
        let mut right = Vec::new();
        for (x, y) in xs.into_iter().zip(ys) {
            if let (Some(a), Some(b)) = (x, y) {
                left.push(ArrayNode::Number(a));
                right.push(ArrayNode::Number(b));
            }
        }
        if left.is_empty() {
            return Err(CalcResult::new_error(
                Error::DIV,
                cell,
                "No numeric pairs".into(),
            ));
        }
        Ok(vec![
            Node::ArrayKind(vec![left]),
            Node::ArrayKind(vec![right]),
        ])
    }

    pub(crate) fn rate_with_guess(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> CalcResult {
        let mut numbers = [0.0; 6];
        for (i, arg) in args.iter().enumerate() {
            numbers[i] = match self.get_number(arg, cell) {
                Ok(_) if i == 5 && matches!(arg, Node::EmptyArgKind) => 0.1,
                Ok(n) => n,
                Err(e) => return e,
            };
        }
        let [n, pmt, pv, fv, timing, mut r] = numbers;
        if r <= -1.0 {
            return CalcResult::new_error(Error::VALUE, cell, "Invalid initial rate".into());
        }
        let due = u8::from(timing != 0.0) as f64;
        for _ in 0..50 {
            if n <= 0.0 || r <= -1.0 || !r.is_finite() {
                break;
            }
            let growth = (r.ln_1p() * n).exp_m1();
            let derivative = n * (growth + 1.0) / (1.0 + r);
            let (factor, slope) = if r.abs() < 1e-9 {
                let slope = n * (n - 1.0) * 0.5;
                (n + slope * r, slope)
            } else {
                (growth / r, (derivative - growth / r) / r)
            };
            let value = pv * (1.0 + growth) + pmt * (1.0 + due * r) * factor + fv;
            if value == 0.0 {
                return CalcResult::Number(r);
            }
            let step = value / (pv * derivative + pmt * (due * factor + (1.0 + due * r) * slope));
            r -= step;
            if step.abs() < 1e-10 && r > -1.0 {
                return CalcResult::Number(r);
            }
        }
        CalcResult::new_error(Error::NUM, cell, "RATE did not converge".into())
    }

    // A constant predictor has zero slope. With an intercept the only
    // fitted value is the mean (the geometric mean for log regression).
    fn constant_fit(
        &mut self,
        kind: &Function,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Option<CalcResult> {
        use Function::*;
        let log = matches!(kind, Growth | Logest);
        let (height, intercept) = match args {
            [Node::NumberKind(n)] => (1, *n),
            [y, x]
                if matches!(x, Node::RangeKind { .. } | Node::ArrayKind(_))
                    && matches!(y, Node::RangeKind { .. } | Node::ArrayKind(_)) =>
            {
                let (height, width, ys, xs) = self.fn_get_two_matrices(args, cell).ok()?;
                if width != 1 || xs.is_empty() || xs[0].is_none() || !xs.iter().all(|v| *v == xs[0])
                {
                    return None;
                }
                let mut total = 0.0;
                for value in ys {
                    let v = value?;
                    if log && v <= 0.0 {
                        return None;
                    }
                    total += if log { v.ln() } else { v };
                }
                let mean = total / f64::from(height);
                (height, if log { mean.exp() } else { mean })
            }
            _ => return None,
        };
        if log && intercept <= 0.0 {
            return None;
        }
        let level = ArrayNode::Number(intercept);
        Some(CalcResult::Array(if matches!(kind, Trend | Growth) {
            vec![vec![level]; height as usize]
        } else {
            vec![vec![ArrayNode::Number(if log { 1.0 } else { 0.0 }), level]]
        }))
    }

    pub(crate) fn regression_args(
        &mut self,
        kind: &Function,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<Vec<Node>, CalcResult> {
        let mut nodes = args.to_vec();
        let predict = matches!(kind, Function::Trend | Function::Growth);
        while matches!(nodes.last(), Some(Node::EmptyArgKind)) && nodes.len() > 1 {
            nodes.pop();
        }
        if let Some(result) = self.constant_fit(kind, &nodes, cell) {
            return Err(result);
        }
        if matches!(nodes.get(1), Some(Node::ReferenceKind { .. }))
            && matches!(&nodes[0],Node::ArrayKind(rows) if rows.len()>1)
        {
            return Err(CalcResult::new_error(
                Error::REF,
                cell,
                "Known series have different lengths".into(),
            ));
        }
        if predict
            && matches!(nodes.get(2), Some(Node::ReferenceKind { .. }))
            && matches!(
                self.evaluate_node_in_context(&nodes[2], cell),
                CalcResult::EmptyCell
            )
        {
            return Err(CalcResult::new_error(
                Error::VALUE,
                cell,
                "Blank predictor".into(),
            ));
        }
        for (index, arg) in nodes.iter_mut().enumerate() {
            if index >= if predict { 3 } else { 2 } {
                match self.evaluate_node_in_context(arg, cell) {
                    CalcResult::String(_) => {
                        return Err(CalcResult::new_error(
                            Error::VALUE,
                            cell,
                            "Expected a logical flag".into(),
                        ))
                    }
                    CalcResult::EmptyCell => *arg = Node::BooleanKind(false),
                    CalcResult::EmptyArg => *arg = Node::BooleanKind(index == 2 || predict),
                    CalcResult::Boolean(b) => *arg = Node::BooleanKind(b),
                    CalcResult::Number(n) => *arg = Node::BooleanKind(n != 0.0),
                    e @ CalcResult::Error { .. } => return Err(e),
                    _ => {}
                }
            } else if let Node::ErrorKind(e) = arg {
                return Err(CalcResult::new_error(
                    e.clone(),
                    cell,
                    "Regression argument error".into(),
                ));
            }
        }
        Ok(nodes)
    }

    // Keep the reference until we know the dimensions. Single-cell arguments
    // otherwise evaluate to their contents before the *IFS walkers see them.
    pub(crate) fn conditional_args(
        &mut self,
        kind: &Function,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<Vec<Node>, CalcResult> {
        use Function::*;
        let mut nodes = args.to_vec();
        let single = matches!(kind, Sumif | Averageif);
        let first = usize::from(!matches!(kind, Countif | Countifs) && !single);
        let mut shape = None;
        for (i, arg) in nodes.iter_mut().enumerate() {
            if i != 0 && i % 2 != first {
                continue;
            }
            let mut range = self.get_reference(arg, cell)?;
            let (left, right) = (range.left, range.right);
            let size = (
                (right.row - left.row).abs(),
                (right.column - left.column).abs(),
            );
            range.left.row = left.row.min(right.row);
            range.left.column = left.column.min(right.column);
            let (rows, cols) = *shape.get_or_insert(size);
            if left.sheet != right.sheet || (!single && size != (rows, cols)) {
                return Err(CalcResult::new_error(
                    Error::VALUE,
                    cell,
                    "Incompatible ranges".into(),
                ));
            }
            range.right.row = range.left.row + rows;
            range.right.column = range.left.column + cols;
            if range.right.row > LAST_ROW || range.right.column > LAST_COLUMN {
                return Err(CalcResult::new_error(
                    Error::REF,
                    cell,
                    "Range outside worksheet".into(),
                ));
            }
            *arg = range_node(range);
        }
        Ok(nodes)
    }

    // Inline literals are a collection, not a list of scalar arguments.
    // In particular, logical values in a literal do not contribute a sample.
    pub(crate) fn aggregate_args(
        &mut self,
        kind: &Function,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<Vec<Node>, CalcResult> {
        use Function::*;
        let variance = matches!(
            kind,
            StDevP
                | StDevS
                | Stdev
                | StDevPCompat
                | Stdevpa
                | Stdeva
                | VarP
                | VarS
                | VarCompat
                | VarPCompat
                | VarpA
                | VarA
        );
        let mut nodes = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            if *kind == Npv && i == 0 {
                let rate = self.get_number(arg, cell)?;
                if rate == -1.0 {
                    return Err(CalcResult::new_error(
                        Error::DIV,
                        cell,
                        "Zero discount factor".into(),
                    ));
                }
                nodes.push(Node::NumberKind(rate));
                continue;
            }
            match arg {
                Node::ArrayKind(rows) => {
                    for item in rows.iter().flatten() {
                        match item {
                            ArrayNode::Number(n) => nodes.push(Node::NumberKind(*n)),
                            ArrayNode::Error(e) => nodes.push(Node::ErrorKind(e.clone())),
                            ArrayNode::String(_) if *kind == Averagea => {
                                nodes.push(Node::NumberKind(0.0))
                            }
                            _ => {}
                        }
                    }
                }
                Node::ReferenceKind { .. }
                    if variance || matches!(kind, MaxA | MinA | Averagea) =>
                {
                    nodes.push(range_node(self.get_reference(arg, cell)?));
                }
                Node::StringKind(text) if variance || matches!(kind, Sumsq | Npv) => {
                    if let Some(n) = self.cast_number(text) {
                        nodes.push(Node::NumberKind(n));
                    } else {
                        nodes.push(Node::ErrorKind(Error::VALUE));
                    }
                }
                Node::BooleanKind(b) if variance || matches!(kind, Sumsq | Npv) => {
                    nodes.push(Node::NumberKind(u8::from(*b) as f64))
                }
                _ => nodes.push(arg.clone()),
            }
        }
        if args.len() > usize::from(*kind == Npv) && nodes.len() == usize::from(*kind == Npv) {
            return Err(match kind {
                Count | Product | MaxA | MinA | Sumsq | Npv => CalcResult::Number(0.0),
                Median => CalcResult::new_error(Error::NUM, cell, "No numbers".into()),
                _ => CalcResult::new_error(Error::DIV, cell, "No numbers".into()),
            });
        }
        Ok(nodes)
    }
}
