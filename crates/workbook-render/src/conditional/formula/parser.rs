//! Tokens to the syntax tree, with Excel's precedence and the nesting and length limits.

use super::*;

/// Formula syntax tree. A reference keeps the row and column as written in the formula, which are relative to the
/// anchor cell unless absolute. The operators of one precedence level form one `Chain`, evaluated left to right, so a long
/// sum is a flat list and the tree is only as deep as the formula's nesting (`MAX_NESTING`).
#[derive(Debug, Clone, PartialEq)]
pub(in crate::conditional) enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Ref { row: i64, col: i64, abs_row: bool, abs_col: bool },
    Range(Box<Expr>, Box<Expr>),
    Error(String),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    /// `first op1 e1 op2 e2 ...`: all binary operators are left-associative, as Excel's are (`2^3^2` is 64).
    Chain(Box<Expr>, Vec<(BinOp, Expr)>),
    Call(Func, Vec<Expr>),
}

/// Longest formula the parser reads, in characters (Excel's own limit). A longer one is a rule that does not apply.
pub(in crate::conditional) const MAX_FORMULA_CHARS: usize = 8192;
/// Deepest nesting of parentheses, function calls and signs the parser follows (Excel nests functions 64 deep). A deeper
/// formula is a rule that does not apply, so parsing, evaluating and dropping it never runs out of stack.
pub(in crate::conditional) const MAX_NESTING: usize = 64;

/// Binary operators by precedence, lowest first: comparison, `&`, `+ -`, `* /`, `^`.
pub(in crate::conditional) const LEVELS: [&[(&str, BinOp)]; 5] = [
    &[("=", BinOp::Eq), ("<>", BinOp::Ne), ("<", BinOp::Lt), ("<=", BinOp::Le), (">", BinOp::Gt), (">=", BinOp::Ge)],
    &[("&", BinOp::Concat)],
    &[("+", BinOp::Add), ("-", BinOp::Sub)],
    &[("*", BinOp::Mul), ("/", BinOp::Div)],
    &[("^", BinOp::Pow)],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::conditional) enum BinOp {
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
pub(in crate::conditional) enum Func {
    And,
    Or,
    Not,
    IsBlank,
    IsNumber,
    IsText,
    IsError,
    IfError,
    Len,
    Abs,
    Mod,
    Round,
    Trim,
    Row,
    Column,
    Sum,
    Count,
    CountA,
    CountIf,
    Min,
    Max,
    Average,
    IsLogical,
}

pub(in crate::conditional) fn func_named(name: &str) -> Option<Func> {
    Some(match name.to_ascii_uppercase().as_str() {
        "AND" => Func::And,
        "OR" => Func::Or,
        "NOT" => Func::Not,
        "ISBLANK" => Func::IsBlank,
        "ISNUMBER" => Func::IsNumber,
        "ISTEXT" => Func::IsText,
        "ISERROR" => Func::IsError,
        "IFERROR" => Func::IfError,
        "LEN" => Func::Len,
        "ABS" => Func::Abs,
        "MOD" => Func::Mod,
        "ROUND" => Func::Round,
        "TRIM" => Func::Trim,
        "ROW" => Func::Row,
        "COLUMN" => Func::Column,
        "SUM" => Func::Sum,
        "COUNT" => Func::Count,
        "COUNTA" => Func::CountA,
        "COUNTIF" => Func::CountIf,
        "MIN" => Func::Min,
        "MAX" => Func::Max,
        "AVERAGE" => Func::Average,
        "ISLOGICAL" => Func::IsLogical,
        _ => return None,
    })
}

pub(in crate::conditional) fn arity_ok(func: Func, count: usize) -> bool {
    match func {
        Func::And | Func::Or => count >= 1,
        Func::Mod | Func::Round | Func::CountIf | Func::IfError => count == 2,
        Func::Row | Func::Column => count <= 1,
        Func::Sum | Func::Count | Func::CountA | Func::Min | Func::Max | Func::Average => count >= 1,
        _ => count == 1,
    }
}

/// Parses a formula (an optional leading `=` is allowed). Anything outside the supported grammar is `Unsupported`.
pub(in crate::conditional) fn parse_formula(text: &str) -> Result<Expr, Unsupported> {
    let trimmed = text.trim();
    let body = trimmed.strip_prefix('=').unwrap_or(trimmed);
    if body.chars().count() > MAX_FORMULA_CHARS {
        return Err(Unsupported);
    }
    let toks = tokenize(body).ok_or(Unsupported)?;
    if toks.is_empty() {
        return Err(Unsupported);
    }
    let mut parser = Parser { toks, pos: 0, nesting: 0 };
    let expr = parser.expression().ok_or(Unsupported)?;
    if parser.pos != parser.toks.len() {
        return Err(Unsupported);
    }
    Ok(expr)
}

/// Recursive-descent parser with Excel's precedence (`LEVELS`, then the unary sign). Parentheses, function calls and signs
/// count as nesting, and a formula nested deeper than `MAX_NESTING` does not parse.
pub(in crate::conditional) struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    nesting: usize,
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

    /// The binary operator of `ops` at the cursor, taken.
    fn take_binary(&mut self, ops: &[(&str, BinOp)]) -> Option<BinOp> {
        let Some(Tok::Op(op)) = self.toks.get(self.pos) else { return None };
        let (_, bin) = ops.iter().find(|(text, _)| text == op)?;
        self.pos += 1;
        Some(*bin)
    }

    /// `inner` one or more levels deeper (`levels`), or `None` past `MAX_NESTING`.
    fn nested<T>(&mut self, levels: usize, inner: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        self.nesting += levels;
        if self.nesting > MAX_NESTING {
            return None;
        }
        let out = inner(self);
        self.nesting -= levels;
        out
    }

    fn expression(&mut self) -> Option<Expr> {
        self.level(0)
    }

    /// The operators of precedence level `n` and above, left to right.
    fn level(&mut self, n: usize) -> Option<Expr> {
        let Some(ops) = LEVELS.get(n) else { return self.unary() };
        let first = self.level(n + 1)?;
        let mut rest = Vec::new();
        while let Some(op) = self.take_binary(ops) {
            rest.push((op, self.level(n + 1)?));
        }
        Some(if rest.is_empty() { first } else { Expr::Chain(Box::new(first), rest) })
    }

    /// Leading signs, read in a loop: each one is a level of nesting.
    fn unary(&mut self) -> Option<Expr> {
        let mut signs = Vec::new();
        while let Some(op) = self.take_op(&["-", "+"]) {
            signs.push(op == "-");
        }
        let mut expr = self.nested(signs.len(), Self::primary)?;
        for negative in signs.into_iter().rev() {
            expr = if negative { Expr::Neg(Box::new(expr)) } else { Expr::Pos(Box::new(expr)) };
        }
        Some(expr)
    }

    fn primary(&mut self) -> Option<Expr> {
        let tok = self.toks.get(self.pos)?.clone();
        self.pos += 1;
        match tok {
            Tok::Num(n) => Some(Expr::Num(n)),
            Tok::Str(text) => Some(Expr::Str(text)),
            Tok::Bool(b) => Some(Expr::Bool(b)),
            Tok::Cell { row, col, abs_row, abs_col } => Some(Expr::Ref { row, col, abs_row, abs_col }),
            Tok::Op("(") => self.nested(1, |parser| {
                let inner = parser.expression()?;
                parser.take_op(&[")"])?;
                Some(inner)
            }),
            Tok::Word(name) => {
                let func = func_named(&name)?;
                self.take_op(&["("])?;
                let args = self.nested(1, Self::arguments)?;
                arity_ok(func, args.len()).then_some(Expr::Call(func, args))
            }
            _ => None,
        }
    }

    /// The arguments of a call after its `(`, through the closing `)`.
    fn arguments(&mut self) -> Option<Vec<Expr>> {
        let mut args = Vec::new();
        if self.take_op(&[")"]).is_some() {
            return Some(args);
        }
        loop {
            let mut arg = self.expression()?;
            if self.take_op(&[":"]).is_some() {
                let last = self.primary()?;
                if !matches!(arg, Expr::Ref { .. }) || !matches!(last, Expr::Ref { .. }) { return None; }
                arg = Expr::Range(Box::new(arg), Box::new(last));
            }
            args.push(arg);
            if self.take_op(&[","]).is_none() {
                self.take_op(&[")"])?;
                return Some(args);
            }
        }
    }
}
