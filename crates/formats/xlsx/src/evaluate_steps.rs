//! 수식 계산 (Evaluate Formula) as a read query: the steps of one formula, each value computed by the engine.
//!
//! The steps are the sub-expressions in evaluation order: the operands of an operator before the operator, the whole
//! formula last. A step replaces its text with its value. Two references are not steps, because a value would change
//! what they mean: a reference passed to a function (`ISBLANK(A1)`, `ROW(A1)`), and an empty cell under an operator
//! (`A1=""` must see the empty cell). Each value comes from the engine: the step's text, with the steps before it
//! already replaced, is written into the formula's own cell of the throwaway model and evaluated there. So the last
//! step is the cell's own result.
use crate::invalid;
use designllm_contracts::{DltResult, WorkbookEvaluateStep, WorkbookEvaluateStepResult, WorkbookEvaluateTarget, WorkbookTextSpan};
use ironcalc::base::{cell::CellValue, types::CellType, Model};

const MAX_ROWS: i32 = 1_048_576;
const MAX_COLUMNS: i32 = 16_384;
/// Excel's error literals, as a formula writes them.
const ERRORS: [&str; 7] = ["#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A"];
/// The binary operators by precedence, lowest first (Excel: comparison, `&`, `+ -`, `* /`, `^`).
const LEVELS: [&[&str]; 5] = [&["=", "<>", "<", ">", "<=", ">="], &["&"], &["+", "-"], &["*", "/"], &["^"]];

/// A position in a reference's sheet: the formula's own sheet when `sheet` is None.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    sheet: Option<String>,
    row: i32,
    column: i32,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Cell(i32, i32),
    Column(i32),
    Row(i32),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A number, text, TRUE or FALSE, an error or an array constant, as written.
    Literal,
    Cell(Target),
    /// A range, a whole column or row, or a structured reference: never a step.
    Range,
    Name,
    /// A name followed by `(`: the `(` is the next token.
    Func,
    Op(&'static str),
}

#[derive(Debug)]
struct Token {
    tok: Tok,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Literal,
    Cell,
    Range,
    Name,
    Unary,
    Percent,
    Binary,
    Func,
    Paren,
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    start: usize,
    end: usize,
    children: Vec<usize>,
    target: Option<Target>,
}

struct Tree {
    nodes: Vec<Node>,
    root: usize,
    parent: Vec<Option<usize>>,
}

impl Tree {
    fn new(nodes: Vec<Node>, root: usize) -> Self {
        let mut parent = vec![None; nodes.len()];
        for (i, node) in nodes.iter().enumerate() {
            for &c in &node.children {
                parent[c] = Some(i);
            }
        }
        Tree { nodes, root, parent }
    }
}

/// The text of a cell position: `A1` for (1, 1). Rows and columns are one-based.
fn a1(row: i32, column: i32) -> String {
    let mut n = column;
    let mut letters = Vec::new();
    while n > 0 {
        letters.push((b'A' + ((n - 1) % 26) as u8) as char);
        n = (n - 1) / 26;
    }
    letters.iter().rev().collect::<String>() + &row.to_string()
}

/// Column letters to a one-based column number (`A` is 1, `XFD` is 16384).
fn column_number(letters: &str) -> Option<i32> {
    // XFD has three letters; a longer text is no column (and would overflow the sum).
    if letters.len() > 3 {
        return None;
    }
    let mut n = 0i32;
    for c in letters.chars() {
        if !c.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + (c.to_ascii_uppercase() as i32 - 'A' as i32 + 1);
    }
    (1..=MAX_COLUMNS).contains(&n).then_some(n)
}

/// A reference part: `A1`, `$B$2`, a column `C`, or a row `3`.
fn part(text: &str) -> Option<Part> {
    let text = text.strip_prefix('$').unwrap_or(text);
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        let row: i32 = text.parse().ok()?;
        return (1..=MAX_ROWS).contains(&row).then_some(Part::Row(row));
    }
    let split = text.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(text.len());
    let (letters, rest) = text.split_at(split);
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let column = column_number(letters)?;
    if rest.is_empty() {
        return Some(Part::Column(column));
    }
    let rest = rest.strip_prefix('$').unwrap_or(rest);
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row: i32 = rest.parse().ok()?;
    (1..=MAX_ROWS).contains(&row).then_some(Part::Cell(row, column))
}

fn slice(chars: &[(usize, char)], from: usize, to: usize) -> String {
    chars[from..to].iter().map(|c| c.1).collect()
}

/// The index after the closing quote of the text that starts at `i`; a doubled quote stays inside the text.
fn quoted(chars: &[(usize, char)], i: usize, quote: char) -> Result<usize, String> {
    let mut k = i + 1;
    loop {
        match chars.get(k) {
            None => return Err("unterminated text".into()),
            Some(&(_, c)) if c == quote => {
                if chars.get(k + 1).is_some_and(|d| d.1 == quote) {
                    k += 2;
                } else {
                    return Ok(k + 1);
                }
            }
            Some(_) => k += 1,
        }
    }
}

fn array(chars: &[(usize, char)], i: usize) -> Result<usize, String> {
    let mut k = i + 1;
    loop {
        match chars.get(k).map(|c| c.1) {
            None => return Err("unterminated array constant".into()),
            Some('"') => k = quoted(chars, k, '"')?,
            Some('}') => return Ok(k + 1),
            Some(_) => k += 1,
        }
    }
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '\\' | '$')
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '\\' | '$' | '.')
}

fn word_end(chars: &[(usize, char)], mut k: usize) -> usize {
    while chars.get(k).is_some_and(|c| is_word_char(c.1)) {
        k += 1;
    }
    k
}

fn number(chars: &[(usize, char)], i: usize) -> (Tok, usize) {
    let digits = |mut k: usize| {
        while chars.get(k).is_some_and(|c| c.1.is_ascii_digit()) {
            k += 1;
        }
        k
    };
    let mut k = digits(i);
    // A row range such as `1:3`.
    if chars.get(k).is_some_and(|c| c.1 == ':') && chars.get(k + 1).is_some_and(|c| c.1.is_ascii_digit()) {
        return (Tok::Range, digits(k + 1));
    }
    if chars.get(k).is_some_and(|c| c.1 == '.') {
        k = digits(k + 1);
    }
    if chars.get(k).is_some_and(|c| c.1 == 'E' || c.1 == 'e') {
        let mut m = k + 1;
        if chars.get(m).is_some_and(|c| c.1 == '+' || c.1 == '-') {
            m += 1;
        }
        if chars.get(m).is_some_and(|c| c.1.is_ascii_digit()) {
            k = digits(m);
        }
    }
    (Tok::Literal, k)
}

fn word(chars: &[(usize, char)], i: usize) -> Result<(Tok, usize), String> {
    // A sheet prefix: `'Sheet name'!` or `Sheet!`.
    let (sheet, start) = if chars[i].1 == '\'' {
        let close = quoted(chars, i, '\'')?;
        if chars.get(close).map(|c| c.1) != Some('!') {
            return Err("unsupported quoted name".into());
        }
        (Some(slice(chars, i + 1, close - 1).replace("''", "'")), close + 1)
    } else {
        let e = word_end(chars, i);
        if chars.get(e).map(|c| c.1) == Some('!') {
            (Some(slice(chars, i, e)), e + 1)
        } else {
            (None, i)
        }
    };
    let end = word_end(chars, start);
    let text = slice(chars, start, end);
    if text.is_empty() {
        return Err("unsupported reference".into());
    }
    let after = chars.get(end).map(|c| c.1);
    if sheet.is_none() && after == Some('(') {
        return Ok((Tok::Func, end));
    }
    if sheet.is_none() && after == Some('[') {
        // A structured reference: `Table1[Column]`, nested brackets included.
        let mut depth = 0;
        let mut k = end;
        loop {
            match chars.get(k).map(|c| c.1) {
                None => return Err("unterminated structured reference".into()),
                Some('[') => depth += 1,
                Some(']') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok((Tok::Range, k + 1));
                    }
                }
                Some(_) => {}
            }
            k += 1;
        }
    }
    if after == Some(':') {
        let second_end = word_end(chars, end + 1);
        if second_end > end + 1 {
            let second = slice(chars, end + 1, second_end);
            return match (part(&text), part(&second)) {
                (Some(Part::Cell(..)), Some(Part::Cell(..)))
                | (Some(Part::Column(_)), Some(Part::Column(_)))
                | (Some(Part::Row(_)), Some(Part::Row(_))) => Ok((Tok::Range, second_end)),
                _ => Err(format!("unsupported reference {text}:{second}")),
            };
        }
    }
    if sheet.is_none() && (text.eq_ignore_ascii_case("TRUE") || text.eq_ignore_ascii_case("FALSE")) {
        return Ok((Tok::Literal, end));
    }
    if let Some(Part::Cell(row, column)) = part(&text) {
        return Ok((Tok::Cell(Target { sheet, row, column }), end));
    }
    Ok((Tok::Name, end))
}

fn operator(chars: &[(usize, char)], i: usize) -> Option<(&'static str, usize)> {
    const OPS: [&str; 16] = ["<>", "<=", ">=", "+", "-", "*", "/", "^", "&", "=", "<", ">", "%", "(", ")", ","];
    OPS.iter().find_map(|op| {
        let len = op.chars().count();
        let matches = op.chars().enumerate().all(|(k, c)| chars.get(i + k).is_some_and(|x| x.1 == c));
        matches.then(|| (*op, len))
    })
}

fn lex(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let (tok, next) = if c == '"' {
            (Tok::Literal, quoted(&chars, i, '"')?)
        } else if c == '{' {
            (Tok::Literal, array(&chars, i)?)
        } else if c == '#' {
            let rest: String = chars[i..chars.len().min(i + 8)].iter().map(|c| c.1.to_ascii_uppercase()).collect();
            let error = ERRORS.iter().find(|e| rest.starts_with(*e)).ok_or("unsupported error literal")?;
            (Tok::Literal, i + error.chars().count())
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.1.is_ascii_digit())) {
            number(&chars, i)
        } else if c == '\'' || is_word_start(c) {
            word(&chars, i)?
        } else if let Some((op, len)) = operator(&chars, i) {
            (Tok::Op(op), i + len)
        } else {
            return Err(format!("unsupported character {c:?}"));
        };
        tokens.push(Token { tok, start: byte(i), end: byte(next) });
        i = next;
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    nodes: Vec<Node>,
}

impl Parser<'_> {
    fn op(&self, ops: &[&str]) -> Option<&'static str> {
        match self.tokens.get(self.at).map(|t| &t.tok) {
            Some(Tok::Op(o)) if ops.contains(o) => Some(*o),
            _ => None,
        }
    }

    fn expect(&mut self, op: &str) -> Result<usize, String> {
        match self.tokens.get(self.at) {
            Some(Token { tok: Tok::Op(o), end, .. }) if *o == op => {
                let end = *end;
                self.at += 1;
                Ok(end)
            }
            _ => Err(format!("expected {op}")),
        }
    }

    fn push(&mut self, kind: Kind, start: usize, end: usize, children: Vec<usize>, target: Option<Target>) -> usize {
        self.nodes.push(Node { kind, start, end, children, target });
        self.nodes.len() - 1
    }

    fn join(&mut self, kind: Kind, left: usize, right: usize) -> usize {
        let (start, end) = (self.nodes[left].start, self.nodes[right].end);
        self.push(kind, start, end, vec![left, right], None)
    }

    fn binary(&mut self, level: usize) -> Result<usize, String> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        while self.op(LEVELS[level]).is_some() {
            self.at += 1;
            let right = self.binary(level + 1)?;
            left = self.join(Kind::Binary, left, right);
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<usize, String> {
        if self.op(&["-", "+"]).is_some() {
            let start = self.tokens[self.at].start;
            self.at += 1;
            let child = self.unary()?;
            let end = self.nodes[child].end;
            return Ok(self.push(Kind::Unary, start, end, vec![child], None));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<usize, String> {
        let mut node = self.primary()?;
        while self.op(&["%"]).is_some() {
            let end = self.tokens[self.at].end;
            self.at += 1;
            let start = self.nodes[node].start;
            node = self.push(Kind::Percent, start, end, vec![node], None);
        }
        Ok(node)
    }

    fn primary(&mut self) -> Result<usize, String> {
        let tokens = self.tokens;
        let token = tokens.get(self.at).ok_or("the formula ends early")?;
        let (start, end) = (token.start, token.end);
        self.at += 1;
        match &token.tok {
            Tok::Literal => Ok(self.push(Kind::Literal, start, end, vec![], None)),
            Tok::Range => Ok(self.push(Kind::Range, start, end, vec![], None)),
            Tok::Name => Ok(self.push(Kind::Name, start, end, vec![], None)),
            Tok::Cell(target) => Ok(self.push(Kind::Cell, start, end, vec![], Some(target.clone()))),
            Tok::Func => {
                self.expect("(")?;
                let mut args = Vec::new();
                if self.op(&[")"]).is_none() {
                    loop {
                        args.push(self.binary(0)?);
                        if self.op(&[","]).is_some() {
                            self.at += 1;
                        } else {
                            break;
                        }
                    }
                }
                let close = self.expect(")")?;
                Ok(self.push(Kind::Func, start, close, args, None))
            }
            Tok::Op("(") => {
                let inner = self.binary(0)?;
                if self.op(&[","]).is_some() {
                    return Err("unions of references are not supported".into());
                }
                let close = self.expect(")")?;
                Ok(self.push(Kind::Paren, start, close, vec![inner], None))
            }
            Tok::Op(_) => Err(format!("unexpected operator at {start}")),
        }
    }
}

/// The formula's tree, and its root node.
fn parse(text: &str) -> Result<Tree, String> {
    let tokens = lex(text)?;
    if tokens.is_empty() {
        return Err("the formula is empty".into());
    }
    let mut parser = Parser { tokens: &tokens, at: 0, nodes: Vec::new() };
    let root = parser.binary(0)?;
    if parser.at != tokens.len() {
        return Err("unexpected text after the formula".into());
    }
    Ok(Tree::new(parser.nodes, root))
}

/// Whether a node is a step. `empty` marks the cell references whose cell is empty.
fn is_step(tree: &Tree, empty: &[bool], enterable: &[bool], n: usize) -> bool {
    let top = tree.parent[n].is_none();
    // The nearest ancestor that is not a parenthesis, and whether it takes this node's value as an operand.
    let mut up = tree.parent[n];
    while let Some(i) = up.filter(|&i| tree.nodes[i].kind == Kind::Paren) {
        up = tree.parent[i];
    }
    let operand = match up {
        None => true,
        Some(i) => matches!(tree.nodes[i].kind, Kind::Unary | Kind::Percent | Kind::Binary),
    };
    match tree.nodes[n].kind {
        Kind::Literal => false,
        Kind::Range => !operand && enterable[n],
        Kind::Paren => top,
        Kind::Cell => (operand && (top || !empty[n])) || (!operand && enterable[n]),
        Kind::Name => operand,
        Kind::Unary | Kind::Percent | Kind::Binary | Kind::Func => true,
    }
}

/// The steps in evaluation order: operands first, the root last.
fn steps(tree: &Tree, empty: &[bool], enterable: &[bool]) -> Vec<usize> {
    fn visit(tree: &Tree, empty: &[bool], enterable: &[bool], n: usize, out: &mut Vec<usize>) {
        for &c in &tree.nodes[n].children {
            visit(tree, empty, enterable, c, out);
        }
        if is_step(tree, empty, enterable, n) {
            out.push(n);
        }
    }
    let mut out = Vec::new();
    visit(tree, empty, enterable, tree.root, &mut out);
    out
}

/// The text of `start..end`, with the replacements inside it applied.
fn render(text: &str, start: usize, end: usize, replaced: &[(usize, usize, String)]) -> String {
    let mut out = String::new();
    let mut at = start;
    for (s, e, value) in replaced.iter().filter(|(s, e, _)| *s >= start && *e <= end) {
        out.push_str(&text[at..*s]);
        out.push_str(value);
        at = *e;
    }
    out.push_str(&text[at..end]);
    out
}

/// Records that `start..end` now reads `value`. A replacement inside the span is dropped: it is part of the value.
fn replace(replaced: &mut Vec<(usize, usize, String)>, start: usize, end: usize, value: String) {
    replaced.retain(|(s, e, _)| !(*s >= start && *e <= end));
    replaced.push((start, end, value));
    replaced.sort_by_key(|r| r.0);
}

/// A position in the text after the replacements that come before it.
fn shifted(pos: usize, replaced: &[(usize, usize, String)]) -> usize {
    let mut out = pos as isize;
    for (s, e, value) in replaced {
        if *e <= pos {
            out += value.len() as isize - (*e - *s) as isize;
        }
    }
    out as usize
}

/// The engine's value of a cell as literal text. A negative number is parenthesised where it is an operand.
fn literal(model: &Model<'_>, sheet: u32, row: i32, column: i32, operand: bool) -> DltResult<String> {
    if matches!(model.get_cell_type(sheet, row, column).map_err(invalid)?, CellType::ErrorValue) {
        if let CellValue::String(error) = model.get_cell_value_by_index(sheet, row, column).map_err(invalid)? {
            return Ok(error);
        }
    }
    Ok(match model.get_cell_value_by_index(sheet, row, column).map_err(invalid)? {
        CellValue::Number(n) if operand && n.is_sign_negative() => format!("({n})"),
        CellValue::Number(n) => format!("{n}"),
        CellValue::Boolean(b) => (if b { "TRUE" } else { "FALSE" }).to_string(),
        CellValue::String(s) => format!("\"{}\"", s.replace('"', "\"\"")),
        CellValue::None => "0".to_string(),
    })
}

fn sheet_index(model: &Model<'_>, name: &str) -> Option<u32> {
    model.workbook.worksheets.iter().position(|w| w.get_name().eq_ignore_ascii_case(name)).map(|i| i as u32)
}

/// Finds the formulas in a plain A1 range without expanding the range's empty cells.
fn range_formulas(model: &Model<'_>, cells: &[(u32, i32, i32)], current_sheet: u32, text: &str) -> Option<Vec<(u32, i32, i32)>> {
    let (sheet, text) = match text.rsplit_once('!') {
        Some((name, range)) => {
            let name = name.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(name).replace("''", "'");
            (sheet_index(model, &name)?, range)
        }
        None => (current_sheet, text),
    };
    let (left, right) = text.split_once(':')?;
    let (r1, c1, r2, c2) = match (part(left)?, part(right)?) {
        (Part::Cell(r1, c1), Part::Cell(r2, c2)) => (r1, c1, r2, c2),
        (Part::Row(r1), Part::Row(r2)) => (r1, 1, r2, MAX_COLUMNS),
        (Part::Column(c1), Part::Column(c2)) => (1, c1, MAX_ROWS, c2),
        _ => return None,
    };
    let mut found: Vec<_> = cells.iter().copied()
        .filter(|(s, r, c)| *s == sheet && (r1.min(r2)..=r1.max(r2)).contains(r) && (c1.min(c2)..=c1.max(c2)).contains(c))
        .collect();
    found.sort_unstable();
    Some(found)
}

fn function_argument(tree: &Tree, n: usize) -> bool {
    let mut parent = tree.parent[n];
    while let Some(i) = parent.filter(|&i| tree.nodes[i].kind == Kind::Paren) {
        parent = tree.parent[i];
    }
    parent.is_some_and(|i| tree.nodes[i].kind == Kind::Func)
}

/// Answers one query of 수식 계산 on `request.cell`. The model is a throwaway copy: its formula cell is overwritten.
pub(crate) fn step(model: &mut Model<'_>, request: &WorkbookEvaluateStep, input: Option<&str>) -> DltResult<WorkbookEvaluateStepResult> {
    let sheet = request
        .sheet
        .checked_sub(1)
        .filter(|&s| (s as usize) < model.workbook.worksheets.len())
        .ok_or_else(|| invalid(format!("unknown sheet {}", request.sheet)))?;
    let (row, column) = parse_a1(&request.cell).ok_or_else(|| invalid(format!("invalid cell {}", request.cell)))?;
    let formula = match input {
        Some(input) => input.to_owned(),
        None => model.get_cell_formula(sheet, row, column).map_err(invalid)?.ok_or_else(|| invalid(format!("{} has no formula", request.cell)))?,
    };
    let formula = formula.strip_prefix('=').unwrap_or(&formula).to_string();
    let tree = parse(&formula).map_err(invalid)?;

    let mut targets: Vec<Option<(u32, i32, i32)>> = vec![None; tree.nodes.len()];
    let mut range_targets = vec![Vec::new(); tree.nodes.len()];
    let mut empty = vec![false; tree.nodes.len()];
    let formula_cells = tree.nodes.iter().enumerate().any(|(n, node)| node.kind == Kind::Range && function_argument(&tree, n)).then(|| {
        model.get_all_cells().into_iter().filter_map(|p| model.get_cell_formula(p.index, p.row, p.column).ok().flatten().map(|_| (p.index, p.row, p.column))).collect::<Vec<_>>()
    });
    for (n, node) in tree.nodes.iter().enumerate() {
        if let Some(target) = &node.target {
            let s = match &target.sheet {
                None => sheet,
                Some(name) => sheet_index(model, name).ok_or_else(|| invalid(format!("unknown sheet {name}")))?,
            };
            targets[n] = Some((s, target.row, target.column));
            empty[n] = matches!(model.get_cell_value_by_index(s, target.row, target.column), Ok(CellValue::None));
        } else if node.kind == Kind::Range && function_argument(&tree, n) {
            range_targets[n] = range_formulas(model, formula_cells.as_deref().unwrap_or(&[]), sheet, &formula[node.start..node.end]).unwrap_or_default();
        }
    }
    let enterable: Vec<_> = targets.iter().enumerate().map(|(n, target)| !range_targets[n].is_empty() || target.is_some_and(|(s, r, c)| model.get_cell_formula(s, r, c).ok().flatten().is_some())).collect();
    let steps: Vec<_> = steps(&tree, &empty, &enterable).into_iter().flat_map(|n| {
        if tree.nodes[n].kind == Kind::Range {
            range_targets[n].iter().copied().map(|target| (n, Some(target))).collect::<Vec<_>>()
        } else {
            vec![(n, targets[n])]
        }
    }).collect();
    let done = (request.step as usize).min(steps.len());

    let mut replaced: Vec<(usize, usize, String)> = Vec::new();
    let mut last = None;
    for &(n, _) in &steps[..done] {
        let node = &tree.nodes[n];
        if matches!(node.kind, Kind::Cell | Kind::Range) && function_argument(&tree, n) {
            continue;
        }
        let operand = tree.parent[n].is_some();
        let value = match targets[n] {
            Some((s, r, c)) if node.kind == Kind::Cell => literal(model, s, r, c, operand)?,
            _ => {
                let text = render(&formula, node.start, node.end, &replaced);
                model.set_user_input(sheet, row, column, format!("={text}")).map_err(invalid)?;
                model.evaluate();
                let upper = text.to_ascii_uppercase();
                if (upper.contains("AGGREGATE(") || upper.contains("DOLLAR(")) && !crate::special::apply(model) {
                    return Err(invalid("formula evaluation did not converge"));
                }
                literal(model, sheet, row, column, operand)?
            }
        };
        replace(&mut replaced, node.start, node.end, value.clone());
        last = Some(value);
    }

    let next = steps.get(done).copied();
    let underline = next.map(|(n, _)| WorkbookTextSpan {
        start: 1 + shifted(tree.nodes[n].start, &replaced),
        end: 1 + shifted(tree.nodes[n].end, &replaced),
    });
    let mut enter = None;
    if let Some((_, target)) = next {
        if let Some((s, r, c)) = target {
            if model.get_cell_formula(s, r, c).map_err(invalid)?.is_some() {
                enter = Some(WorkbookEvaluateTarget { sheet: s + 1, cell: a1(r, c) });
            }
        }
    }
    let value = if done == steps.len() {
        Some(match last {
            Some(value) => value,
            None => literal(model, sheet, row, column, false)?,
        })
    } else {
        None
    };
    Ok(WorkbookEvaluateStepResult {
        formula: format!("={}", render(&formula, 0, formula.len(), &replaced)),
        underline,
        steps: steps.len() as u32,
        enter,
        value,
    })
}

/// A1 to (row, column), one-based.
fn parse_a1(text: &str) -> Option<(i32, i32)> {
    let text = text.replace('$', "");
    let split = text.find(|c: char| !c.is_ascii_alphabetic())?;
    let (letters, digits) = text.split_at(split);
    let row: i32 = digits.parse().ok()?;
    let column = column_number(letters)?;
    (1..=MAX_ROWS).contains(&row).then_some((row, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workbook of one sheet with the given inputs; the formula cells are evaluated.
    fn book(cells: &[(&str, &str)]) -> Model<'static> {
        let mut model = Model::new_empty("Workbook", "en", "UTC", "en").unwrap();
        for (address, input) in cells {
            let (row, column) = parse_a1(address).unwrap();
            model.set_user_input(0, row, column, input.to_string()).unwrap();
        }
        model.evaluate();
        model
    }

    /// A cell text with more column letters than XFD is refused (it used to overflow the column sum and panic).
    #[test]
    fn long_column_letters_are_not_a_cell() {
        assert_eq!(parse_a1("XFD1048576"), Some((1_048_576, 16_384)));
        assert_eq!(parse_a1("XFE1"), None);
        assert_eq!(parse_a1(&format!("{}1", "Z".repeat(40))), None);
        assert!(step_of(&mut book(&[]), &format!("{}1", "Z".repeat(40)), 0).is_err());
    }

    /// A query on a fresh copy of the workbook: `step` overwrites the formula cell of the copy it runs on.
    fn query(cells: &[(&str, &str)], cell: &str, step: u32) -> WorkbookEvaluateStepResult {
        let mut model = book(cells);
        step_of(&mut model, cell, step).unwrap()
    }

    fn step_of(model: &mut Model<'_>, cell: &str, step: u32) -> DltResult<WorkbookEvaluateStepResult> {
        super::step(model, &WorkbookEvaluateStep { sheet: 1, cell: cell.into(), step, formula: None }, None)
    }

    /// Runs every step and returns the formula text after each one, the underlined text, and the final value.
    fn walk(cells: &[(&str, &str)], cell: &str) -> (Vec<String>, Vec<String>, String) {
        let model = book(cells);
        let expected = {
            let (row, column) = parse_a1(cell).unwrap();
            literal(&model, 0, row, column, false).unwrap()
        };
        let total = query(cells, cell, 0).steps;
        let mut texts = Vec::new();
        let mut underlined = Vec::new();
        for k in 0..total {
            let result = query(cells, cell, k);
            let span = result.underline.expect("a step is underlined");
            underlined.push(result.formula[span.start..span.end].to_string());
            texts.push(result.formula);
        }
        let last = query(cells, cell, total);
        assert!(last.underline.is_none());
        let value = last.value.unwrap();
        assert_eq!(value, expected, "the final value must equal the engine's result");
        texts.push(last.formula);
        (texts, underlined, value)
    }

    #[test]
    fn operands_are_replaced_before_their_operator() {
        let (texts, underlined, value) = walk(&[("A1", "1"), ("B1", "2"), ("C1", "3"), ("D1", "=A1+B1*C1")], "D1");
        assert_eq!(underlined, ["A1", "B1", "C1", "2*3", "1+6"]);
        assert_eq!(texts, ["=A1+B1*C1", "=1+B1*C1", "=1+2*C1", "=1+2*3", "=1+6", "=7"]);
        assert_eq!(value, "7");
    }

    #[test]
    fn a_function_call_with_a_range_is_one_step() {
        let (_, underlined, value) = walk(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("B1", "=SUM(A1:A3)")], "B1");
        assert_eq!(underlined, ["SUM(A1:A3)"]);
        assert_eq!(value, "6");
    }

    #[test]
    fn a_reference_passed_to_a_function_stays_a_reference() {
        let (_, underlined, value) = walk(&[("B1", "=ISBLANK(A1)")], "B1");
        assert_eq!(underlined, ["ISBLANK(A1)"]);
        assert_eq!(value, "TRUE");
    }

    #[test]
    fn an_empty_cell_under_an_operator_keeps_its_meaning() {
        let (_, underlined, value) = walk(&[("B1", "=A1=\"\"")], "B1");
        assert_eq!(underlined, ["A1=\"\""]);
        assert_eq!(value, "TRUE");
    }

    #[test]
    fn errors_propagate_as_literals() {
        let (texts, underlined, value) = walk(&[("B1", "=1/0+1")], "B1");
        assert_eq!(underlined, ["1/0", "#DIV/0!+1"]);
        assert_eq!(texts[1], "=#DIV/0!+1");
        assert_eq!(value, "#DIV/0!");
    }

    #[test]
    fn a_negative_operand_is_parenthesised() {
        let (texts, _, value) = walk(&[("A1", "3"), ("B1", "=-A1^2")], "B1");
        assert_eq!(texts[2], "=(-3)^2");
        assert_eq!(value, "9");
    }

    #[test]
    fn text_and_percent_follow_the_engine() {
        let (_, _, value) = walk(&[("A1", "5"), ("B1", "=\"a\"&A1")], "B1");
        assert_eq!(value, "\"a5\"");
        let (_, _, value) = walk(&[("A1", "50"), ("B1", "=A1%")], "B1");
        assert_eq!(value, "0.5");
    }

    #[test]
    fn a_reference_to_a_formula_cell_can_be_entered() {
        let first = query(&[("A1", "2"), ("B1", "=A1+1"), ("C1", "=B1*2")], "C1", 0);
        assert_eq!(first.enter, Some(WorkbookEvaluateTarget { sheet: 1, cell: "B1".into() }));
        let (_, _, value) = walk(&[("A1", "2"), ("B1", "=A1+1"), ("C1", "=B1*2")], "C1");
        assert_eq!(value, "6");
    }

    #[test]
    fn a_formula_reference_in_a_function_can_be_entered_without_changing_its_meaning() {
        let cells = [("A1", "=\"text\""), ("B1", "=SUM(A1)")];
        let first = query(&cells, "B1", 0);
        let span = first.underline.unwrap();
        assert_eq!(&first.formula[span.start..span.end], "A1");
        assert_eq!(first.enter, Some(WorkbookEvaluateTarget { sheet: 1, cell: "A1".into() }));
        let second = query(&cells, "B1", 1);
        assert_eq!(second.formula, "=SUM(A1)");
        assert_eq!(query(&cells, "B1", second.steps).value.as_deref(), Some("0"));
    }

    #[test]
    fn a_formula_inside_a_function_range_can_be_entered() {
        let cells = [("A1", "1"), ("A2", "=2+1"), ("A3", "=2*2"), ("B1", "=SUM(A1:A3)")];
        let first = query(&cells, "B1", 0);
        let span = first.underline.unwrap();
        assert_eq!(&first.formula[span.start..span.end], "A1:A3");
        assert_eq!(first.enter, Some(WorkbookEvaluateTarget { sheet: 1, cell: "A2".into() }));
        let second = query(&cells, "B1", 1);
        assert_eq!(second.formula, "=SUM(A1:A3)");
        assert_eq!(second.enter, Some(WorkbookEvaluateTarget { sheet: 1, cell: "A3".into() }));
        assert_eq!(query(&cells, "B1", first.steps).value.as_deref(), Some("8"));
    }

    #[test]
    fn a_quoted_sheet_range_targets_the_right_sheet() {
        let mut model = book(&[("A1", "=2+3"), ("A2", "1")]);
        model.rename_sheet("Sheet1", "Data Q").unwrap();
        let sheet = model.new_sheet().1;
        model.set_user_input(sheet, 1, 2, "=SUM('Data Q'!A1:A2)".into()).unwrap();
        model.evaluate();
        let result = super::step(&mut model, &WorkbookEvaluateStep { sheet: sheet + 1, cell: "B1".into(), step: 0, formula: None }, None).unwrap();
        assert_eq!(result.enter, Some(WorkbookEvaluateTarget { sheet: 1, cell: "A1".into() }));
    }

    #[test]
    fn a_formula_outside_the_supported_grammar_is_an_error() {
        assert!(parse("1 2").is_err());
        assert!(parse("(1+2").is_err());
        assert!(parse("1+").is_err());
    }

    #[test]
    fn the_cell_must_hold_a_formula() {
        let mut model = book(&[("A1", "5")]);
        assert!(step_of(&mut model, "A1", 0).is_err());
    }
}
