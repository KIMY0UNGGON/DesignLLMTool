use crate::expressions::types::CellReferenceIndex;

use crate::{
    calc_result::CalcResult, expressions::parser::Node, expressions::token::Error, model::Model,
};

type TwoMatricesResult = (i32, i32, Vec<Option<f64>>, Vec<Option<f64>>);

// Helper to check if two shapes are the same or compatible 1D shapes
fn is_same_shape_or_1d(rows1: i32, cols1: i32, rows2: i32, cols2: i32) -> bool {
    (rows1 == rows2 && cols1 == cols2)
        || (rows1 == 1 && cols2 == 1 && cols1 == rows2)
        || (rows2 == 1 && cols1 == 1 && cols2 == rows1)
}

impl<'a> Model<'a> {
    // SUMX2MY2(array_x, array_y) - Returns the sum of the difference of squares
    pub(crate) fn fn_sumx2my2(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let result = match self.fn_get_two_matrices(args, cell) {
            Ok(s) => s,
            Err(s) => return s,
        };

        let (_, _, values_left, values_right) = result;

        let mut sum = 0.0;
        for (x_opt, y_opt) in values_left.into_iter().zip(values_right) {
            let (Some(x), Some(y)) = (x_opt, y_opt) else {
                continue;
            };
            sum += x * x - y * y;
        }

        CalcResult::Number(sum)
    }

    // SUMX2PY2(array_x, array_y) - Returns the sum of the sum of squares
    pub(crate) fn fn_sumx2py2(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let result = match self.fn_get_two_matrices(args, cell) {
            Ok(s) => s,
            Err(s) => return s,
        };

        let (_rows, _cols, values_left, values_right) = result;

        let mut sum = 0.0;
        for (x_opt, y_opt) in values_left.into_iter().zip(values_right) {
            let (Some(x), Some(y)) = (x_opt, y_opt) else {
                continue;
            };
            sum += x * x + y * y;
        }

        CalcResult::Number(sum)
    }

    // SUMXMY2(array_x, array_y) - Returns the sum of squares of differences
    pub(crate) fn fn_sumxmy2(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        let result = match self.fn_get_two_matrices(args, cell) {
            Ok(s) => s,
            Err(s) => return s,
        };

        let (_, _, values_left, values_right) = result;

        let mut sum = 0.0;
        for (x_opt, y_opt) in values_left.into_iter().zip(values_right) {
            let (Some(x), Some(y)) = (x_opt, y_opt) else {
                continue;
            };
            let diff = x - y;
            sum += diff * diff;
        }

        CalcResult::Number(sum)
    }

    // Helper function to extract and validate two matrices (ranges or arrays) with compatible shapes.
    // Returns (rows, cols, values_left, values_right) or an error.
    pub(crate) fn fn_get_two_matrices(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> Result<TwoMatricesResult, CalcResult> {
        if args.len() != 2 {
            return Err(CalcResult::new_args_number_error(cell));
        }
        let left = self.evaluate_node_in_context(&args[0], cell);
        let right = self.evaluate_node_in_context(&args[1], cell);
        let shape = |value: &CalcResult| match value {
            CalcResult::Range { left, right } if left.sheet == right.sheet => {
                Ok((right.row - left.row + 1, right.column - left.column + 1))
            }
            CalcResult::Array(a) => Ok((a.len() as i32, a.first().map_or(0, |r| r.len()) as i32)),
            CalcResult::Number(_) => Ok((1, 1)),
            e @ CalcResult::Error { .. } => Err(e.clone()),
            _ => Err(CalcResult::new_error(
                Error::VALUE,
                cell,
                "Expected numeric arrays".into(),
            )),
        };
        let (rows, cols) = shape(&left)?;
        let (other_rows, other_cols) = shape(&right)?;
        if !is_same_shape_or_1d(rows, cols, other_rows, other_cols) {
            return Err(CalcResult::new_error(
                Error::NA,
                cell,
                "Different array sizes".into(),
            ));
        }
        if let Some((error, message)) =
            super::array_size::check_array_size(rows as usize, cols as usize)
        {
            return Err(CalcResult::new_error(error, cell, message));
        }
        let mut values = |value| match value {
            CalcResult::Range { left, right } => self.values_from_range(left, right),
            CalcResult::Array(a) => self
                .values_from_array(a)
                .map_err(|e| CalcResult::new_error(e, cell, "Array error".into())),
            CalcResult::Number(n) => Ok(vec![Some(n)]),
            _ => unreachable!("validated numeric data"),
        };
        let result = (rows, cols, values(left)?, values(right)?);
        Ok(result)
    }
}
