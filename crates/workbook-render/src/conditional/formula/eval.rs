//! Values as the evaluator sees them, Excel's comparisons and conversions, and the evaluation of a syntax tree.

use super::*;

/// A cell value, or the value of a formula, as the evaluator sees it.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::conditional) enum Val {
    Blank,
    Num(f64),
    Text(String),
    Bool(bool),
    Err(String),
}

pub(in crate::conditional) fn cell_val(value: CfValue) -> Val {
    match value {
        CfValue::Blank => Val::Blank,
        CfValue::Boolean(b) => Val::Bool(b),
        CfValue::Number(n) if n.is_finite() => Val::Num(n),
        CfValue::Number(_) => Val::Err("#NUM!".to_string()),
        CfValue::Text(text) => Val::Text(text),
        CfValue::Error(text) => Val::Err(text),
    }
}

pub(in crate::conditional) fn truthy(value: &Val) -> bool {
    match value {
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0,
        _ => false,
    }
}

pub(in crate::conditional) fn to_num(value: &Val) -> Result<f64, String> {
    match value {
        Val::Num(n) => Ok(*n),
        Val::Blank => Ok(0.0),
        Val::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Val::Text(text) => text.trim().parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(|| "#VALUE!".to_string()),
        Val::Err(text) => Err(text.clone()),
    }
}

pub(in crate::conditional) fn to_text(value: &Val) -> Result<String, String> {
    match value {
        Val::Text(text) => Ok(text.clone()),
        Val::Num(n) => Ok(number_text(*n)),
        Val::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
        Val::Blank => Ok(String::new()),
        Val::Err(text) => Err(text.clone()),
    }
}

pub(in crate::conditional) fn to_bool(value: &Val) -> Result<bool, String> {
    match value {
        Val::Bool(b) => Ok(*b),
        Val::Num(n) => Ok(*n != 0.0),
        Val::Blank => Ok(false),
        Val::Text(_) => Err("#VALUE!".to_string()),
        Val::Err(text) => Err(text.clone()),
    }
}

/// A number as Excel's General format shows it: up to 15 significant digits, without trailing zeros.
pub(in crate::conditional) fn number_text(n: f64) -> String {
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
pub(in crate::conditional) fn compare(a: &Val, b: &Val) -> Ordering {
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

pub(in crate::conditional) fn blank_as(value: &Val, other: &Val) -> Val {
    match (value, other) {
        (Val::Blank, Val::Num(_)) => Val::Num(0.0),
        (Val::Blank, Val::Text(_)) => Val::Text(String::new()),
        (Val::Blank, Val::Bool(_)) => Val::Bool(false),
        _ => value.clone(),
    }
}

pub(in crate::conditional) fn type_rank(value: &Val) -> u8 {
    match value {
        Val::Num(_) | Val::Blank => 0,
        Val::Text(_) => 1,
        Val::Bool(_) => 2,
        Val::Err(_) => 3,
    }
}

/// What a formula is evaluated against: the cell it is evaluated for, and the anchor its references are written for.
pub(in crate::conditional) struct Ctx<'a> {
    pub(in crate::conditional) reads: &'a std::cell::Cell<usize>,
    pub(in crate::conditional) grid: &'a dyn CfGrid,
    pub(in crate::conditional) anchor: (u32, u32),
    pub(in crate::conditional) target: (u32, u32),
}

pub(in crate::conditional) fn eval(expr: &Expr, ctx: &Ctx) -> Val {
    match expr {
        Expr::Num(n) => Val::Num(*n),
        Expr::Error(e) => Val::Err(e.clone()),
        Expr::Str(text) => Val::Text(text.clone()),
        Expr::Bool(b) => Val::Bool(*b),
        Expr::Ref { .. } => match address(expr, ctx) {
            Some((r, c)) => cell_val(ctx.grid.value(r, c)),
            None => Val::Err("#REF!".into()),
        },
        Expr::Range(..) => Val::Err("#VALUE!".into()),
        Expr::Neg(inner) => match to_num(&eval(inner, ctx)) {
            Ok(n) => Val::Num(-n),
            Err(text) => Val::Err(text),
        },
        Expr::Pos(inner) => eval(inner, ctx),
        Expr::Chain(first, rest) => rest.iter().fold(eval(first, ctx), |acc, (op, rhs)| binary(*op, &acc, &eval(rhs, ctx))),
        Expr::Call(func, args) => call(*func, args, ctx),
    }
}

pub(in crate::conditional) fn binary(op: BinOp, x: &Val, y: &Val) -> Val {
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

pub(in crate::conditional) fn arithmetic(op: BinOp, x: &Val, y: &Val) -> Val {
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

pub(in crate::conditional) fn call(func: Func, args: &[Expr], ctx: &Ctx) -> Val {
    let arg = |i: usize| -> Val {
        match args.get(i) {
            Some(expr) => eval(expr, ctx),
            None => Val::Err("#VALUE!".to_string()),
        }
    };
    match func {
        Func::Trim => match to_text(&arg(0)) {
            Ok(s) => Val::Text(s.split(' ').filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")),
            Err(e) => Val::Err(e),
        },
        Func::IsLogical => Val::Bool(matches!(arg(0), Val::Bool(_))),
        Func::Row | Func::Column => {
            let pos = match args.first() {
                None => Some(ctx.target),
                Some(Expr::Range(first, _)) => address(first, ctx),
                Some(reference) => address(reference, ctx),
            };
            match pos {
                Some((r, c)) => Val::Num(f64::from(if func == Func::Row { r } else { c })),
                None => Val::Err("#REF!".into()),
            }
        }
        Func::Sum | Func::Count | Func::CountA | Func::CountIf | Func::Min | Func::Max | Func::Average => {
            aggregate(func, args, ctx).unwrap_or_else(Val::Err)
        }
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
        Func::IfError => match arg(0) {
            Val::Err(_) => arg(1),
            value => value,
        },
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

fn address(expr: &Expr, ctx: &Ctx) -> Option<(u32, u32)> {
    let Expr::Ref { row, col, abs_row, abs_col } = *expr else { return None };
    let r = if abs_row { row } else { row + i64::from(ctx.target.0) - i64::from(ctx.anchor.0) };
    let c = if abs_col { col } else { col + i64::from(ctx.target.1) - i64::from(ctx.anchor.1) };
    ((1..=i64::from(MAX_ROW)).contains(&r) && (1..=i64::from(MAX_COLUMN)).contains(&c)).then_some((r as u32, c as u32))
}

pub(in crate::conditional) fn spend(reads: &std::cell::Cell<usize>, cost: usize) -> bool {
    let Some(left) = reads.get().checked_sub(cost) else { return false };
    reads.set(left);
    true
}

fn criterion(value: &Val, test: &Val) -> bool {
    let Val::Text(s) = test else { return dup_key(value).is_some() && dup_key(value) == dup_key(test); };
    let (op, rest) = ["<>", "<=", ">=", "=", "<", ">"].iter()
        .find_map(|op| s.strip_prefix(op).map(|rest| (*op, rest))).unwrap_or(("=", s));
    let equal = match value {
        Val::Blank => rest.is_empty(),
        Val::Text(text) => wildcard_match(rest, text, true),
        Val::Err(error) => rest.eq_ignore_ascii_case(error),
        Val::Num(n) => rest.parse::<f64>() == Ok(*n),
        Val::Bool(b) => rest.eq_ignore_ascii_case(if *b { "true" } else { "false" }),
    };
    if matches!(op, "=" | "<>") { return equal == (op == "="); }
    let limit = rest.parse::<f64>().map(Val::Num).unwrap_or_else(|_| Val::Text(rest.into()));
    if type_rank(value) != type_rank(&limit) || matches!(value, Val::Blank) { return false; }
    match op {
        "<" => compare(value, &limit).is_lt(),
        "<=" => compare(value, &limit).is_le(),
        ">" => compare(value, &limit).is_gt(),
        _ => compare(value, &limit).is_ge(),
    }
}

fn aggregate(func: Func, args: &[Expr], ctx: &Ctx) -> Result<Val, String> {
    let mut count = 0_u64;
    let mut result = 0.0_f64;
    let test = (func == Func::CountIf).then(|| eval(&args[1], ctx));
    let mut accept = |value: Val, referenced: bool| -> Result<(), String> {
        if let Some(test) = &test {
            count += u64::from(criterion(&value, test));
        } else if func == Func::CountA {
            count += u64::from(!matches!(value, Val::Blank));
        } else {
            let n = match value {
                Val::Num(n) => n,
                Val::Err(e) if func != Func::Count => return Err(e),
                _ if referenced => return Ok(()),
                _ if func == Func::Count && to_num(&value).is_err() => return Ok(()),
                _ => to_num(&value)?,
            };
            result = match func {
                Func::Min if count > 0 => result.min(n),
                Func::Max if count > 0 => result.max(n),
                Func::Min | Func::Max => n,
                _ => result + n,
            };
            count += 1;
        }
        Ok(())
    };
    for arg in &args[..args.len() - usize::from(test.is_some())] {
        if let Expr::Range(first, last) = arg {
            let (r, c) = address(first, ctx).ok_or("#REF!")?;
            let (rr, cc) = address(last, ctx).ok_or("#REF!")?;
            let cost = (r.abs_diff(rr) as usize + 1).saturating_mul(c.abs_diff(cc) as usize + 1);
            if !spend(ctx.reads, cost) { return Err("#NUM!".into()); }
            for row in r.min(rr)..=r.max(rr) {
                for col in c.min(cc)..=c.max(cc) {
                    accept(cell_val(ctx.grid.value(row, col)), true)?;
                }
            }
        } else {
            accept(eval(arg, ctx), matches!(arg, Expr::Ref { .. }))?;
        }
    }
    Ok(Val::Num(match func {
        Func::Count | Func::CountA | Func::CountIf => count as f64,
        Func::Average if count == 0 => return Err("#DIV/0!".into()),
        Func::Average => result / count as f64,
        _ => result,
    }))
}

/// Absolute aggregate operands have the same result at every target, including any error.
pub(in crate::conditional) fn fold_aggregates(expr: &mut Expr, ctx: &Ctx) {
    match expr {
        Expr::Call(func, args) => {
            for arg in args.iter_mut() { fold_aggregates(arg, ctx); }
            let fixed = |r: &Expr| matches!(r, Expr::Ref { abs_row: true, abs_col: true, .. });
            if matches!(func, Func::Sum | Func::Count | Func::CountA | Func::CountIf | Func::Min | Func::Max | Func::Average)
                && args.iter().all(|arg| match arg {
                    Expr::Range(a, b) => fixed(a) && fixed(b),
                    Expr::Str(_) | Expr::Num(_) | Expr::Bool(_) => true,
                    _ => fixed(arg),
                }) {
                match aggregate(*func, args, ctx) {
                    Ok(Val::Num(n)) => *expr = Expr::Num(n),
                    Err(e) => *expr = Expr::Error(e),
                    _ => {}
                }
            }
        }
        Expr::Chain(first, rest) => {
            fold_aggregates(first, ctx);
            for (_, arg) in rest { fold_aggregates(arg, ctx); }
        }
        Expr::Neg(arg) | Expr::Pos(arg) => fold_aggregates(arg, ctx),
        _ => {}
    }
}
