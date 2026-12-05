//! Error checking (X5-D, 오류 검사): the rules of 오류 검사 옵션, evaluated from the worksheet the grid holds. A flagged cell gets a
//! green triangle at its top left corner, unless the sheet's `ignoredErrors` ignore its error (오류 무시, written to the file).
//! Rule 9 compares each table column's formulas with the most common one, not with Excel's calculated-column formula, which
//! the workbook does not keep.


pub use super::trace::{a1, parse_a1, Cell};
use super::*;
pub use designllm_contracts::{AutoFillKind, OfficeEdit, Worksheet, IGNORABLE_ERROR_ATTRIBUTES};
pub use egui::{self, Align2, Area, Color32, FontId, Frame, Key, Order, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// The rules of 오류 검사 옵션 in ignoredErrors attribute order (bit `i` of a rules mask is `RULES[i]`), without the accelerator
/// letters, and whether the worksheet data can evaluate each one. The labels are Excel 16's (see label_truth_tests.rs).
pub const RULES: [(&str, bool); 9] = [
    ("오류를 반환하는 수식이 있는 셀", true),
    ("2자리로 표시된 연도가 있는 셀", true),
    ("앞에 아포스트로피가 있거나 텍스트로 서식이 지정된 숫자", true),
    ("한 영역에서 다른 수식이 사용된 셀 표시", true),
    ("수식에 사용된 영역에 누락된 셀 있음 표시", true),
    ("수식을 포함한 셀 잠그지 않음", true),
    ("빈 셀을 참조하는 수식 사용", true),
    ("표 데이터 유효성 오류", true),
    ("한 표에서 다른 계산된 열 수식이 사용된 셀 표시", true),
];

/// The order Excel 16 lists the rules in, as indices into `RULES`.
pub const DISPLAY_ORDER: [usize; 9] = [0, 8, 1, 2, 3, 4, 5, 6, 7];

/// Labels of the 오류 검사 옵션 dialog (the 수식 page of Excel 옵션), as Korean keys (`tr` gives the English).
pub const TITLE: &str = "Excel 옵션";
pub const GROUP_LABEL: &str = "오류 검사";
pub const BACKGROUND_LABEL: &str = "다른 작업을 수행하면서 오류 검사";
pub const INDICATOR_LABEL: &str = "오류 표시 색";
pub const RESET_LABEL: &str = "무시한 오류를 원래대로";
pub const RULES_HEADING: &str = "오류 검사 규칙";
pub const OK_LABEL: &str = "확인";
pub const CANCEL_LABEL: &str = "취소";
/// The first row of the 오류 표시 색 gallery: the automatic colour (labels_truth.json, dialog indicator_colour).
pub const AUTOMATIC_LABEL: &str = "자동";

/// The rules on at the start: every rule but the empty-cell rule (index 6), which Excel leaves off.
pub const DEFAULT_RULES: u16 = 0x1FF & !(1 << 6);

/// The one error the formula error rule leaves out: Excel does not flag `#N/A` (Range.Errors and the grid show no button for it).
const NOT_FLAGGED_ERROR: &str = "#N/A";

/// The error checking of one workbook view: the rules on, background checking, and the flags for the revision on screen. The
/// ignored errors are the sheet's `ignoredErrors`, which `evaluate` applies. The smart tag keeps its open menu and what it drew.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorState {
    pub rules: u16,
    pub background: bool,
    pub dialog_open: bool,
    /// The rules and background checking as the dialog found them: 취소 and its close button put them back.
    pub saved: Option<(u16, bool)>,
    /// The 오류 표시 색 the dialog shows (None is 자동). It is set when the dialog opens: 확인 applies it to every workbook
    /// (`indicator_choice`), 취소 and the close button drop it, so the colour saved when the dialog opened stays.
    pub indicator_pick: Option<Color32>,
    cache: Option<(u64, usize, u16, Arc<HashMap<Cell, u16>>)>,
    /// The sheet and active cell whose smart tag menu is open.
    pub menu: Option<(usize, Cell)>,
    /// The menu's rectangle as drawn last frame: a click outside it and the button closes the menu.
    pub menu_rect: Option<Rect>,
    /// The item clicked last frame, run by `dispatch_smart_tag` on the next frame.
    pub pending: Option<SmartTagAction>,
}

impl Default for ErrorState {
    fn default() -> Self {
        Self { rules: DEFAULT_RULES, background: true, dialog_open: false, saved: None, indicator_pick: None, cache: None, menu: None, menu_rect: None, pending: None }
    }
}

impl ErrorState {
    /// The rule bits that flag each cell of `sheet`. Empty while background checking is off.
    pub fn flags(&mut self, revision: u64, sheet: usize, ws: Option<&Worksheet>) -> Arc<HashMap<Cell, u16>> {
        if !self.background {
            return Arc::default();
        }
        if let Some((rev, s, rules, flags)) = &self.cache {
            if *rev == revision && *s == sheet && *rules == self.rules {
                return flags.clone();
            }
        }
        let flags = Arc::new(ws.map(|ws| evaluate(ws, self.rules)).unwrap_or_default());
        self.cache = Some((revision, sheet, self.rules, flags.clone()));
        flags
    }
}

/// The rule bit of each flagged cell of `ws`, for the rules `rules` turns on.
pub fn evaluate(ws: &Worksheet, rules: u16) -> HashMap<Cell, u16> {
    let on = |rule: usize| rules & (1 << rule) != 0;
    let mut flags: HashMap<Cell, u16> = HashMap::new();
    for (key, cell) in &ws.cells {
        let Some(at) = parse_a1(key) else { continue };
        let kind = cell.value_kind.as_deref();
        if cell.input.starts_with('=') {
            if on(0) && kind == Some("error") && cell.display != NOT_FLAGGED_ERROR {
                mark(&mut flags, at, 0);
            }
            if on(5) && cell.unlocked {
                mark(&mut flags, at, 5);
            }
            if on(3) && inconsistency(ws, at, &cell.input).is_some() {
                mark(&mut flags, at, 3);
            }
            for (first, last) in references(&cell.input, &ws.name) {
                match last {
                    Some(last) => {
                        if on(4) && omits_adjacent_number(ws, first, last) {
                            mark(&mut flags, at, 4);
                        }
                    }
                    None => {
                        if on(6) && is_empty_cell(ws, first) {
                            mark(&mut flags, at, 6);
                        }
                    }
                }
            }
        } else if kind == Some("text") {
            // A typed apostrophe only marks the text as text; the rest is read as it is.
            let text = cell.input.strip_prefix('\'').unwrap_or(&cell.input);
            if on(1) && two_digit_year(text) {
                mark(&mut flags, at, 1);
            }
            if on(2) && number_text(text) {
                mark(&mut flags, at, 2);
            }
        }
    }
    for table in &ws.tables {
        let Some(((top, left), (bottom, right))) = super::conditional::range_bounds(&table.range) else { continue };
        if on(7) {
            for row in top..=bottom {
                for col in left..=right {
                    let Some(cell) = ws.cells.get(&a1(row, col)) else { continue };
                    if super::validation::validation_at(ws, row, col).is_some_and(|v| super::validation::breaks_rule(&v.rule, cell)) {
                        mark(&mut flags, (row, col), 7);
                    }
                }
            }
        }
        if on(8) {
            let first = top + u32::from(table.header_row);
            let last = bottom.saturating_sub(u32::from(table.totals_row));
            for col in left..=right {
                let formulas: Vec<(Cell, String)> = (first..=last)
                    .filter_map(|row| {
                        let cell = ws.cells.get(&a1(row, col))?;
                        cell.input.starts_with('=').then(|| ((row, col), r1c1(&cell.input, row, col)))
                    })
                    .collect();
                if let Some(common) = majority(formulas.iter().map(|(_, f)| f.as_str())) {
                    for (at, f) in &formulas {
                        if f.as_str() != common {
                            mark(&mut flags, *at, 8);
                        }
                    }
                }
            }
        }
    }
    apply_ignored(ws, &mut flags);
    flags
}

/// Clears the rules that the sheet's `ignoredErrors` ignore from the cells they cover, and drops the cells left with no rule.
fn apply_ignored(ws: &Worksheet, flags: &mut HashMap<Cell, u16>) {
    let ignored: Vec<(Vec<((u32, u32), (u32, u32))>, u16)> = ws
        .ignored_errors
        .iter()
        .filter_map(|entry| {
            let bits = entry
                .rules
                .iter()
                .filter_map(|rule| IGNORABLE_ERROR_ATTRIBUTES.iter().position(|name| *name == rule.as_str()))
                .fold(0u16, |bits, index| bits | (1 << index));
            let ranges: Vec<_> = entry.sqref.split_whitespace().filter_map(super::conditional::range_bounds).collect();
            (bits != 0 && !ranges.is_empty()).then_some((ranges, bits))
        })
        .collect();
    if ignored.is_empty() {
        return;
    }
    for (cell, bits) in flags.iter_mut() {
        for (ranges, mask) in &ignored {
            if ranges.iter().any(|((top, left), (bottom, right))| (*top..=*bottom).contains(&cell.0) && (*left..=*right).contains(&cell.1)) {
                *bits &= !*mask;
            }
        }
    }
    flags.retain(|_, bits| *bits != 0);
}

fn mark(flags: &mut HashMap<Cell, u16>, at: Cell, rule: usize) {
    *flags.entry(at).or_default() |= 1 << rule;
}

/// The one most common item, when it occurs at least twice and no other item ties with it.
fn majority<'a>(items: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut counts: HashMap<&'a str, usize> = HashMap::new();
    for item in items {
        *counts.entry(item).or_default() += 1;
    }
    let most = counts.values().copied().max()?;
    let mut top = counts.iter().filter(|(_, count)| **count == most);
    let (item, _) = top.next()?;
    (most >= 2 && top.next().is_none()).then_some(*item)
}

/// The R1C1 form of the formula at `(row, col)`, when that cell holds a formula.
fn formula_r1c1(ws: &Worksheet, row: i64, col: i64) -> Option<String> {
    let row = u32::try_from(row).ok().filter(|row| *row >= 1)?;
    let col = u32::try_from(col).ok().filter(|col| *col >= 1)?;
    let cell = ws.cells.get(&a1(row, col))?;
    cell.input.starts_with('=').then(|| r1c1(&cell.input, row, col))
}

/// The formula differs from its two neighbours above and below, or from its two neighbours to the left and right, when those
/// two agree with each other. The result names the pair that agrees: above first, as Excel's menu offers the copy.
pub fn inconsistency(ws: &Worksheet, (row, col): Cell, formula: &str) -> Option<CopyFrom> {
    let here = r1c1(formula, row, col);
    let (r, c) = (i64::from(row), i64::from(col));
    let differs = |a: Option<String>, b: Option<String>| a.is_some() && a == b && a.as_deref() != Some(here.as_str());
    if differs(formula_r1c1(ws, r - 1, c), formula_r1c1(ws, r + 1, c)) {
        Some(CopyFrom::Above)
    } else if differs(formula_r1c1(ws, r, c - 1), formula_r1c1(ws, r, c + 1)) {
        Some(CopyFrom::Left)
    } else {
        None
    }
}

/// A typed number next to the range, on the range's own column or row, that the range leaves out.
fn omits_adjacent_number(ws: &Worksheet, first: Cell, last: Cell) -> bool {
    let number = |row: i64, col: i64| {
        let (Ok(row), Ok(col)) = (u32::try_from(row), u32::try_from(col)) else { return false };
        ws.cells.get(&a1(row, col)).is_some_and(|cell| !cell.input.starts_with('=') && cell.numeric_value.is_some())
    };
    let (top, bottom) = (first.0.min(last.0), first.0.max(last.0));
    let (left, right) = (first.1.min(last.1), first.1.max(last.1));
    if left == right {
        number(i64::from(top) - 1, i64::from(left)) || number(i64::from(bottom) + 1, i64::from(left))
    } else if top == bottom {
        number(i64::from(top), i64::from(left) - 1) || number(i64::from(top), i64::from(right) + 1)
    } else {
        false
    }
}

fn is_empty_cell(ws: &Worksheet, (row, col): Cell) -> bool {
    ws.cells.get(&a1(row, col)).is_none_or(|cell| cell.input.is_empty())
}

/// Text that reads as a date with a two-digit year, such as `1/5/24` or `24-01-05`.
fn two_digit_year(text: &str) -> bool {
    let parts: Vec<&str> = text.trim().split(['/', '-', '.']).collect();
    let short_digits = |part: &&str| !part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit());
    parts.len() == 3 && parts.iter().all(short_digits) && (parts[0].len() == 2 || parts[2].len() == 2)
}

/// Text that reads as a finite number, such as ` 12.5 `.
pub fn number_text(text: &str) -> bool {
    let text = text.trim();
    text.bytes().any(|b| b.is_ascii_digit()) && text.parse::<f64>().is_ok_and(f64::is_finite)
}

/// One column (`col_abs`, `col`) and row (`row_abs`, `row`) of a reference, as written.
#[derive(Clone, Copy)]
struct Part {
    col_abs: bool,
    col: u32,
    row_abs: bool,
    row: u32,
}

/// A piece of a formula: text copied as it is, or a reference (`A1`, `$B$2`, `A1:B3`) with the sheet it names, if any.
enum Piece {
    Text(String),
    Reference { sheet: Option<String>, first: Part, last: Option<Part> },
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '$' | '_' | '.')
}

fn parse_part(word: &str) -> Option<Part> {
    let (col_abs, rest) = match word.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, word),
    };
    let letter_count = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letter_count == 0 || letter_count > 3 {
        return None;
    }
    let (letters, rest) = rest.split_at(letter_count);
    let (row_abs, digits) = match rest.strip_prefix('$') {
        Some(digits) => (true, digits),
        None => (false, rest),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let col = letters.to_ascii_uppercase().bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1));
    let row: u32 = digits.parse().ok()?;
    ((1..=16_384).contains(&col) && (1..=1_048_576).contains(&row)).then_some(Part { col_abs, col, row_abs, row })
}

/// The sheet a reference names when `text` ends with `Sheet1!` or `'My sheet'!`.
fn sheet_before(text: &str) -> Option<String> {
    let name = text.strip_suffix('!')?;
    if name.len() >= 2 && name.starts_with('\'') && name.ends_with('\'') {
        return Some(name[1..name.len() - 1].replace("''", "'"));
    }
    let start = name.char_indices().rev().find(|(_, c)| !is_name_char(*c)).map_or(0, |(i, c)| i + c.len_utf8());
    (start < name.len()).then(|| name[start..].to_string())
}

fn flush(out: &mut Vec<Piece>, text: &mut String) {
    if !text.is_empty() {
        out.push(Piece::Text(std::mem::take(text)));
    }
}

fn pieces(formula: &str) -> Vec<Piece> {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // A string literal or a quoted sheet name, copied as text; a doubled quote stays inside it.
            let start = i;
            i += 1;
            while i < chars.len() && !(chars[i] == c && chars.get(i + 1) != Some(&c)) {
                i += if chars[i] == c { 2 } else { 1 };
            }
            i = (i + 1).min(chars.len());
            text.extend(&chars[start..i]);
        } else if is_name_char(c) {
            let start = i;
            while i < chars.len() && is_name_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let after_name = start > 0 && is_name_char(chars[start - 1]);
            let call = chars.get(i) == Some(&'(');
            match parse_part(&word) {
                Some(first) if !after_name && !call && chars.get(i) != Some(&'!') => {
                    let mut last = None;
                    if chars.get(i) == Some(&':') {
                        let mut end = i + 1;
                        while end < chars.len() && is_name_char(chars[end]) {
                            end += 1;
                        }
                        let second: String = chars[i + 1..end].iter().collect();
                        if let Some(part) = parse_part(&second) {
                            last = Some(part);
                            i = end;
                        }
                    }
                    let sheet = sheet_before(&text);
                    flush(&mut out, &mut text);
                    out.push(Piece::Reference { sheet, first, last });
                }
                _ => text.push_str(&word),
            }
        } else {
            text.push(c);
            i += 1;
        }
    }
    flush(&mut out, &mut text);
    out
}

fn relative(part: Part, row: u32, col: u32) -> String {
    let r = if part.row_abs {
        format!("R{}", part.row)
    } else if part.row == row {
        "R".to_string()
    } else {
        format!("R[{}]", i64::from(part.row) - i64::from(row))
    };
    let c = if part.col_abs {
        format!("C{}", part.col)
    } else if part.col == col {
        "C".to_string()
    } else {
        format!("C[{}]", i64::from(part.col) - i64::from(col))
    };
    r + &c
}

/// The formula with each reference written relative to its own cell `(row, col)`, so that formulas filled along a row or a
/// column compare equal (`R[-1]C[-2]`; an absolute reference keeps its number, `R1C1`).
pub fn r1c1(formula: &str, row: u32, col: u32) -> String {
    let mut out = String::new();
    for piece in pieces(formula) {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Reference { first, last, .. } => {
                out.push_str(&relative(first, row, col));
                if let Some(last) = last {
                    out.push(':');
                    out.push_str(&relative(last, row, col));
                }
            }
        }
    }
    out
}

/// The references of a formula to the worksheet `sheet`, each as its first cell and, for a range, its last cell.
fn references(formula: &str, sheet: &str) -> Vec<(Cell, Option<Cell>)> {
    pieces(formula)
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Reference { sheet: named, first, last } if named.as_deref().is_none_or(|name| name.eq_ignore_ascii_case(sheet)) => {
                Some(((first.row, first.col), last.map(|part| (part.row, part.col))))
            }
            _ => None,
        })
        .collect()
}

/// The triangle of a flagged cell, at its top left corner, in the colour of 오류 표시 색 (`indicator_colour`).
pub fn paint_triangle(painter: &egui::Painter, rect: Rect, colour: Color32) {
    let corner = rect.left_top();
    let points = vec![corner, corner + egui::vec2(7.0, 0.0), corner + egui::vec2(0.0, 7.0)];
    painter.add(egui::Shape::convex_polygon(points, colour, Stroke::NONE));
}

/// The triangle while 오류 표시 색 is 자동 (Excel's xlColorIndexAutomatic). Measured in Excel 16 ko-KR (S2-0s): the A1 triangle of
/// `=1/0` is #008000.
pub const AUTOMATIC_TRIANGLE: Color32 = Color32::from_rgb(0x00, 0x80, 0x00);
/// The fill of the warning diamond on the smart tag button (Excel 16 colour).
pub const WARNING_DIAMOND: Color32 = Color32::from_rgb(0xF2, 0xB1, 0x3A);

/// Excel 16's 오류 표시 색 gallery as measured on screen (S2-0s): 자동 on top, then 56 colours, 8 to a row, row by row. These are the
/// legacy default palette's colours in the gallery's order, as 0xRRGGBB; some colours appear twice, as in Excel.
pub const INDICATOR_PALETTE: [u32; 56] = [
    0x000000, 0x993300, 0x333300, 0x003300, 0x003366, 0x000080, 0x333399, 0x333333,
    0x800000, 0xFF6600, 0x808000, 0x008000, 0x008080, 0x0000FF, 0x666699, 0x808080,
    0xFF0000, 0xFF9900, 0x99CC00, 0x339966, 0x33CCCC, 0x3366FF, 0x800080, 0x969696,
    0xFF00FF, 0xFFCC00, 0xFFFF00, 0x00FF00, 0x00FFFF, 0x00CCFF, 0x993366, 0xC0C0C0,
    0xFF99CC, 0xFFCC99, 0xFFFF99, 0xCCFFCC, 0xCCFFFF, 0x99CCFF, 0xCC99FF, 0xFFFFFF,
    0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF,
    0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF,
];

/// The colour of the error triangles, app-wide like Excel's Application.ErrorCheckingOptions.IndicatorColorIndex (not a workbook
/// setting): `AUTOMATIC`, or 0xRRGGBB. The window settings keep it (`indicator_setting`, settings.rs).
static INDICATOR: AtomicU32 = AtomicU32::new(AUTOMATIC);
const AUTOMATIC: u32 = u32::MAX;

fn colour_of(code: u32) -> Color32 {
    Color32::from_rgb((code >> 16) as u8, (code >> 8) as u8, code as u8)
}

fn code_of(colour: Color32) -> u32 {
    (u32::from(colour.r()) << 16) | (u32::from(colour.g()) << 8) | u32::from(colour.b())
}

/// The colour the error triangles are drawn in: the chosen 오류 표시 색, or 자동 (`AUTOMATIC_TRIANGLE`).
pub fn indicator_colour() -> Color32 {
    indicator_choice().unwrap_or(AUTOMATIC_TRIANGLE)
}

/// The chosen 오류 표시 색 (None is 자동).
pub fn indicator_choice() -> Option<Color32> {
    match INDICATOR.load(Ordering::Relaxed) {
        AUTOMATIC => None,
        code => Some(colour_of(code)),
    }
}

/// Sets the 오류 표시 색 (None is 자동).
pub fn set_indicator_choice(choice: Option<Color32>) {
    INDICATOR.store(choice.map_or(AUTOMATIC, code_of), Ordering::Relaxed);
}

/// The chosen colour as the window settings keep it: empty for 자동, else `#RRGGBB`.
pub fn indicator_setting() -> String {
    indicator_choice().map_or_else(String::new, |colour| format!("#{:02X}{:02X}{:02X}", colour.r(), colour.g(), colour.b()))
}

/// Sets the colour from the text `indicator_setting` wrote; anything else is 자동.
pub fn load_indicator_setting(text: &str) {
    let choice = text.strip_prefix('#').filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|hex| u32::from_str_radix(hex, 16).ok());
    set_indicator_choice(choice.map(colour_of));
}

/// What a smart tag menu item does. Each is an item Excel 16 shows that the engine can carry out (see `menu_entries`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartTagAction {
    /// 계산 단계 표시...: the Evaluate Formula dialog of the active cell.
    Evaluate,
    /// 숫자로 변환: the text number is entered again, as a number.
    ConvertNumber,
    /// 위쪽에서 수식 복사 or 왼쪽에서 수식 복사: the formula of the neighbour that agrees is filled into the cell.
    CopyFormula(CopyFrom),
    /// 오류 무시 for the rule `rule` (an index into `RULES`), on the selection or the active cell.
    Ignore { rule: usize },
    /// 수식 입력줄에서 편집: the formula bar takes the focus.
    EditInFormulaBar,
    /// 오류 검사 옵션...: the 오류 검사 옵션 dialog.
    Options,
}

/// The neighbour that an inconsistent formula agrees with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFrom {
    Above,
    Left,
}

/// One line of a smart tag menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Header(&'static str),
    Item(SmartTagAction),
    Separator,
}

/// The header of each rule's menu by rule index. Rule 0 has one header per error, see `error_header`.
const RULE_HEADERS: [&str; 9] = [
    "",
    "텍스트 날짜를 2자리 연도로 표시",
    "텍스트 형식으로 저장된 숫자",
    "일치하지 않는 수식",
    "수식에서 인접한 셀 생략",
    "보호되지 않는 수식",
    "수식에서 빈 셀 참조",
    "데이터 유효성 오류",
    "다른 계산된 열 수식",
];

/// Every Korean text a smart tag menu can show (headers and items), for the label tests.
#[cfg(test)]
pub const SMART_TAG_LABELS: &[&str] = &[
    "0으로 나누기 오류",
    "값 오류",
    "잘못된 셀 참조 오류",
    "잘못된 이름 오류",
    "숫자 오류",
    "Null 오류",
    "텍스트 날짜를 2자리 연도로 표시",
    "텍스트 형식으로 저장된 숫자",
    "일치하지 않는 수식",
    "수식에서 인접한 셀 생략",
    "보호되지 않는 수식",
    "수식에서 빈 셀 참조",
    "데이터 유효성 오류",
    "다른 계산된 열 수식",
    "계산 단계 표시...",
    "숫자로 변환",
    "위쪽에서 수식 복사",
    "왼쪽에서 수식 복사",
    "오류 무시",
    "수식 입력줄에서 편집",
    "오류 검사 옵션...",
];

const MENU_WIDTH: f32 = 236.0;
const MENU_ROW_HEIGHT: f32 = 22.0;

/// The header of the menu of a formula error, by the error the cell shows (Excel 16 ko-KR). `None` for an error whose Excel text
/// is not known here, so the menu has no header rather than a made-up one.
pub fn error_header(display: &str) -> Option<&'static str> {
    match display {
        "#DIV/0!" => Some("0으로 나누기 오류"),
        "#VALUE!" => Some("값 오류"),
        "#REF!" => Some("잘못된 셀 참조 오류"),
        "#NAME?" => Some("잘못된 이름 오류"),
        "#NUM!" => Some("숫자 오류"),
        "#NULL!" => Some("Null 오류"),
        _ => None,
    }
}

/// The text of a menu item.
pub fn action_label(action: SmartTagAction) -> &'static str {
    match action {
        SmartTagAction::Evaluate => "계산 단계 표시...",
        SmartTagAction::ConvertNumber => "숫자로 변환",
        SmartTagAction::CopyFormula(CopyFrom::Above) => "위쪽에서 수식 복사",
        SmartTagAction::CopyFormula(CopyFrom::Left) => "왼쪽에서 수식 복사",
        SmartTagAction::Ignore { .. } => "오류 무시",
        SmartTagAction::EditInFormulaBar => "수식 입력줄에서 편집",
        SmartTagAction::Options => "오류 검사 옵션...",
    }
}

/// The lines of the smart tag menu of a flagged cell: the header, the rule's own items, then 오류 무시, 수식 입력줄에서 편집 and
/// 오류 검사 옵션. Excel's items that the engine cannot carry out are left out: 이 오류에 대한 도움말 (no help topics), XX을(를)
/// 19XX(으)로 변환 and XX을(를) 20XX(으)로 변환 (no verified year rewrite), 수식 업데이트하여 셀 포함 (no formula rewrite), 셀 잠금
/// (no cell lock edit), 빈 셀 추적 (not the precedent trace), 형식 정보 표시 (the grid already shows input messages) and 계산된
/// 열 수식으로 복원 (the workbook keeps no calculated-column formula). `display` is the error the cell shows and `copy` the
/// neighbour an inconsistent formula agrees with.
pub fn menu_entries(rule: usize, display: &str, copy: Option<CopyFrom>) -> Vec<Entry> {
    let mut lines = Vec::new();
    let header = if rule == 0 { error_header(display) } else { Some(RULE_HEADERS[rule]) };
    lines.extend(header.map(Entry::Header));
    let own: Vec<SmartTagAction> = match rule {
        0 => vec![SmartTagAction::Evaluate],
        2 => vec![SmartTagAction::ConvertNumber],
        3 => copy.map(SmartTagAction::CopyFormula).into_iter().collect(),
        _ => Vec::new(),
    };
    if !own.is_empty() {
        lines.extend(own.into_iter().map(Entry::Item));
        lines.push(Entry::Separator);
    }
    lines.push(Entry::Item(SmartTagAction::Ignore { rule }));
    lines.push(Entry::Item(SmartTagAction::EditInFormulaBar));
    lines.push(Entry::Separator);
    lines.push(Entry::Item(SmartTagAction::Options));
    lines
}

/// The rule whose menu a flagged cell shows: the first of its rules in 오류 검사 옵션 order. Measured: a #DIV/0! cell that is also
/// an inconsistent formula shows the formula error first.
pub fn primary_rule(bits: u16) -> Option<usize> {
    DISPLAY_ORDER.into_iter().find(|&rule| bits & (1 << rule) != 0)
}

/// The neighbour an inconsistent formula at `at` agrees with, when the cell holds such a formula.
pub fn copy_source(ws: &Worksheet, at: Cell) -> Option<CopyFrom> {
    let formula = ws.cells.get(&a1(at.0, at.1))?.input.as_str();
    formula.starts_with('=').then(|| inconsistency(ws, at, formula)).flatten()
}

/// The A1 source and destination of the fill that copies the neighbour's formula into `at`: the source is the neighbour and the
/// destination runs from it to the cell, as the fill handle does.
pub fn copy_range(at: Cell, from: CopyFrom) -> Option<(String, String)> {
    let neighbour = match from {
        CopyFrom::Above => (at.0.checked_sub(1)?, at.1),
        CopyFrom::Left => (at.0, at.1.checked_sub(1)?),
    };
    (neighbour.0 >= 1 && neighbour.1 >= 1).then(|| (a1(neighbour.0, neighbour.1), format!("{}:{}", a1(neighbour.0, neighbour.1), a1(at.0, at.1))))
}

/// The A1 range that 오류 무시 applies to: the selection when the active cell is inside a larger one, else the active cell.
pub fn ignore_range(selection: ((u32, u32), (u32, u32)), active: Cell) -> String {
    let ((top, left), (bottom, right)) = selection;
    let inside = (top..=bottom).contains(&active.0) && (left..=right).contains(&active.1);
    if inside && (top, left) != (bottom, right) {
        format!("{}:{}", a1(top, left), a1(bottom, right))
    } else {
        a1(active.0, active.1)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Header,
    Item,
}

/// One row of the smart tag menu. The header is highlighted and does nothing; an item is highlighted while the pointer is on it.
fn menu_row(ui: &mut Ui, label: &str, row: Row) -> egui::Response {
    let sense = if row == Row::Item { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), MENU_ROW_HEIGHT), sense);
    let visuals = ui.visuals();
    if row == Row::Header || response.hovered() {
        ui.painter().rect_filled(rect, 0.0, visuals.widgets.hovered.weak_bg_fill);
    }
    ui.painter().text(Pos2::new(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(13.0), visuals.text_color());
    response
}

/// The smart tag button: a white box with a grey edge, an amber warning diamond with an exclamation mark, and a down arrow.
fn paint_button(painter: &egui::Painter, rect: Rect, hovered: bool) {
    let edge = if hovered { Color32::from_rgb(0x6E, 0x6E, 0x6E) } else { Color32::from_rgb(0xB8, 0xB8, 0xB8) };
    painter.rect_filled(rect, 2.0, Color32::WHITE);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let (cx, cy) = (rect.left() + 8.0, rect.center().y);
    let r = 5.0;
    let ink = Color32::from_rgb(0x3A, 0x2A, 0x05);
    let diamond = vec![Pos2::new(cx, cy - r), Pos2::new(cx + r, cy), Pos2::new(cx, cy + r), Pos2::new(cx - r, cy)];
    painter.add(egui::Shape::convex_polygon(diamond, WARNING_DIAMOND, Stroke::new(0.8, Color32::from_rgb(0xB9, 0x7A, 0x12))));
    painter.line_segment([Pos2::new(cx, cy - 2.6), Pos2::new(cx, cy + 0.6)], Stroke::new(1.5, ink));
    painter.circle_filled(Pos2::new(cx, cy + 2.2), 0.9, ink);
    let (ax, ay) = (rect.right() - 7.0, rect.center().y);
    let arrow = vec![Pos2::new(ax - 3.0, ay - 1.5), Pos2::new(ax + 3.0, ay - 1.5), Pos2::new(ax, ay + 2.0)];
    painter.add(egui::Shape::convex_polygon(arrow, Color32::from_rgb(0x40, 0x40, 0x40), Stroke::NONE));
}

/// The smart tag of the active cell: the button left of the cell when that cell is flagged, and its menu while it is open. An item
/// clicked this frame is left in `pending` for `DesktopApp::dispatch_smart_tag`.
pub fn smart_tag(ui: &mut Ui, grid: &mut GridState, ws: &Worksheet, cell: Rect, flags: &HashMap<Cell, u16>) {
    let (sheet, at) = (grid.sheet, (grid.row, grid.col));
    let Some(rule) = flags.get(&at).copied().and_then(primary_rule) else {
        grid.error.menu = None;
        grid.error.menu_rect = None;
        return;
    };
    let clip = ui.clip_rect();
    let width = 26.0;
    let height = cell.height().clamp(14.0, 20.0);
    // Excel draws the button left of the cell. With no room there (column A), it goes inside the cell's left edge.
    let left = if cell.left() - width - 2.0 >= clip.left() { cell.left() - width - 2.0 } else { cell.left() + 2.0 };
    let button = Rect::from_min_size(Pos2::new(left, cell.center().y - height / 2.0), Vec2::new(width, height));
    let response = ui.interact(button.intersect(clip), ui.make_persistent_id(("smart-tag", sheet, at)), Sense::click());
    paint_button(ui.painter(), button, response.hovered());

    let menu_rect = grid.error.menu_rect;
    let mut open = grid.error.menu == Some((sheet, at));
    if response.clicked() {
        open = !open;
    }
    let outside = ui.input(|i| i.pointer.primary_clicked() && i.pointer.interact_pos().is_some_and(|pos| !button.contains(pos) && !menu_rect.is_some_and(|rect| rect.contains(pos))));
    if outside || ui.input(|i| i.key_pressed(Key::Escape)) {
        open = false;
    }
    if !open {
        grid.error.menu = None;
        grid.error.menu_rect = None;
        return;
    }
    grid.error.menu = Some((sheet, at));

    let display = ws.cells.get(&a1(at.0, at.1)).map_or("", |c| c.display.as_str());
    let entries = menu_entries(rule, display, copy_source(ws, at));
    let mut clicked = None;
    let area = Area::new(ui.make_persistent_id(("smart-tag-menu", sheet, at)))
        .order(Order::Foreground)
        .fixed_pos(button.left_bottom())
        .constrain(true)
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(MENU_WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                for entry in &entries {
                    match *entry {
                        Entry::Separator => {
                            ui.separator();
                        }
                        Entry::Header(text) => {
                            menu_row(ui, &designllm_desktop_ui::i18n::tr(text), Row::Header);
                        }
                        Entry::Item(action) => {
                            let response = menu_row(ui, &designllm_desktop_ui::i18n::tr(action_label(action)), Row::Item);
                            if response.clicked() {
                                clicked = Some(action);
                            }
                        }
                    }
                }
            });
        });
    grid.error.menu_rect = Some(area.response.rect);
    if let Some(action) = clicked {
        grid.error.pending = Some(action);
        grid.error.menu = None;
        grid.error.menu_rect = None;
    }
}

/// A section title of the options page: text on a grey band across the width, as Excel's option sections are drawn.
pub fn section_header(ui: &mut Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
    ui.painter().text(Pos2::new(rect.left() + 6.0, rect.center().y), Align2::LEFT_CENTER, designllm_desktop_ui::i18n::tr(label).as_ref(), FontId::proportional(14.0), ui.visuals().text_color());
}

/// The 오류 표시 색 dropdown: Excel's colour control. It shows the colour the dialog holds (the draft; 자동 is the automatic green)
/// and opens the gallery. The draft becomes the triangle colour only when 확인 is pressed (`draw_error_dialog`).
pub fn indicator_dropdown(ui: &mut Ui, draft: &mut Option<Color32>) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(40.0, 22.0), Sense::click());
    let painter = ui.painter();
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::from_gray(0xB8)), egui::StrokeKind::Inside);
    painter.rect_filled(Rect::from_min_max(Pos2::new(rect.left() + 6.0, rect.bottom() - 6.0), Pos2::new(rect.left() + 24.0, rect.bottom() - 3.0)), 0.0, draft.unwrap_or(AUTOMATIC_TRIANGLE));
    let (ax, ay) = (rect.right() - 8.0, rect.center().y);
    let arrow = vec![Pos2::new(ax - 3.5, ay - 1.5), Pos2::new(ax + 3.5, ay - 1.5), Pos2::new(ax, ay + 2.0)];
    painter.add(egui::Shape::convex_polygon(arrow, Color32::from_gray(0x40), Stroke::NONE));
    egui::Popup::from_toggle_button_response(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| indicator_gallery(ui, draft));
}

/// The gallery's swatch size, pitch and margin in points: Excel's gallery is 18-point swatches on a 24-point pitch, 4 points from the edge.
pub const GALLERY_SWATCH: f32 = 18.0;
const GALLERY_PITCH: f32 = 24.0;
const GALLERY_MARGIN: f32 = 4.0;

/// The gallery of the dropdown: the 자동 row, then the 56 colours of `INDICATOR_PALETTE`, eight to a row. A click picks the colour
/// into the draft and closes the gallery.
fn indicator_gallery(ui: &mut Ui, draft: &mut Option<Color32>) {
    let width = 8.0 * GALLERY_PITCH - (GALLERY_PITCH - GALLERY_SWATCH) + 2.0 * GALLERY_MARGIN;
    let (row, row_response) = ui.allocate_exact_size(Vec2::new(width, GALLERY_SWATCH + 2.0 * GALLERY_MARGIN), Sense::click());
    if row_response.hovered() {
        ui.painter().rect_filled(row, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let swatch = Rect::from_min_size(row.min + Vec2::splat(GALLERY_MARGIN), Vec2::splat(GALLERY_SWATCH));
    ui.painter().rect_filled(swatch, 0.0, AUTOMATIC_TRIANGLE);
    ui.painter().text(Pos2::new(swatch.right() + 8.0, row.center().y), Align2::LEFT_CENTER, designllm_desktop_ui::i18n::tr(AUTOMATIC_LABEL).as_ref(), FontId::proportional(14.0), ui.visuals().text_color());
    if row_response.clicked() {
        *draft = None;
        ui.close();
    }
    ui.add_space(5.0);
    let (block, _) = ui.allocate_exact_size(Vec2::new(width, 7.0 * GALLERY_PITCH - (GALLERY_PITCH - GALLERY_SWATCH) + 2.0 * GALLERY_MARGIN), Sense::hover());
    let origin = block.min + Vec2::splat(GALLERY_MARGIN);
    for (index, &code) in INDICATOR_PALETTE.iter().enumerate() {
        let colour = colour_of(code);
        let cell = Rect::from_min_size(origin + Vec2::new((index % 8) as f32 * GALLERY_PITCH, (index / 8) as f32 * GALLERY_PITCH), Vec2::splat(GALLERY_SWATCH));
        let response = ui.interact(cell, ui.id().with(("indicator_swatch", index)), Sense::click());
        let edge = if response.hovered() { Stroke::new(2.0, Color32::from_gray(0x20)) } else { Stroke::new(1.0, Color32::from_gray(0xB8)) };
        ui.painter().rect_filled(cell, 0.0, colour);
        ui.painter().rect_stroke(cell, 0.0, edge, egui::StrokeKind::Inside);
        if response.clicked() {
            *draft = Some(colour);
            ui.close();
        }
    }
}

/// The checkbox of one rule (`index` into `RULES`) in the 오류 검사 규칙 section.
pub fn rule_checkbox(ui: &mut Ui, rules: &mut u16, index: usize) {
    let (label, evaluable) = RULES[index];
    let bit = 1u16 << index;
    let mut on = *rules & bit != 0;
    let changed = ui.add_enabled_ui(evaluable, |ui| ui.checkbox(&mut on, designllm_desktop_ui::i18n::tr(label).as_ref()).changed()).inner;
    if changed {
        if on {
            *rules |= bit;
        } else {
            *rules &= !bit;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worksheet from (address, input, value kind, numeric value) rows.
    fn sheet(cells: &[(&str, &str, Option<&str>, Option<f64>)]) -> Worksheet {
        let mut map = serde_json::Map::new();
        for (address, input, kind, numeric) in cells {
            map.insert(
                (*address).to_string(),
                serde_json::json!({ "input": input, "display": input, "bold": false, "italic": false, "value_kind": kind, "numeric_value": numeric }),
            );
        }
        serde_json::from_value(serde_json::json!({ "name": "Sheet1", "visible": true, "rows": 100, "columns": 100, "cells": map }))
            .expect("a worksheet with the fields the test needs")
    }

    #[test]
    fn r1c1_writes_each_reference_relative_to_its_cell() {
        assert_eq!(r1c1("=A1+B1", 2, 3), "=R[-1]C[-2]+R[-1]C[-1]");
        assert_eq!(r1c1("=$A$1*B2", 5, 3), "=R1C1*R[-3]C[-1]");
        assert_eq!(r1c1("=\"A1\"&Sheet2!B3", 1, 1), "=\"A1\"&Sheet2!R[2]C[1]");
        assert_eq!(r1c1("=LOG10(D1)", 1, 4), "=LOG10(RC)");
    }

    #[test]
    fn a_formula_that_differs_from_agreeing_neighbours_is_flagged() {
        let ws = sheet(&[("B1", "=A1*2", None, None), ("B2", "=A2*3", None, None), ("B3", "=A3*2", None, None)]);
        let flags = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(flags.get(&(2, 2)).copied(), Some(1 << 3));
        assert_eq!(flags.get(&(1, 2)).copied(), None);
    }

    #[test]
    fn an_unlocked_formula_is_flagged_until_its_error_is_ignored() {
        let mut ws = sheet(&[("A1", "=1+1", None, None), ("A2", "=2+2", None, None)]);
        ws.cells.get_mut("A1").expect("A1").unlocked = true;
        let flags = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(flags.get(&(1, 1)).copied(), Some(1 << 5));
        assert_eq!(flags.get(&(2, 1)).copied(), None);
        ws.ignored_errors.push(designllm_contracts::WorkbookIgnoredError { sqref: "A1".into(), rules: vec!["unlockedFormula".into()] });
        assert!(evaluate(&ws, DEFAULT_RULES).is_empty());
    }

    #[test]
    fn errors_numbers_stored_as_text_and_two_digit_years_are_flagged() {
        let ws = sheet(&[
            ("A1", "=1/0", Some("error"), None),
            ("A2", "12", Some("text"), None),
            ("A3", "1/5/24", Some("text"), None),
            ("A4", "Total", Some("text"), None),
        ]);
        let flags = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(flags.get(&(1, 1)).copied(), Some(1 << 0));
        assert_eq!(flags.get(&(2, 1)).copied(), Some(1 << 2));
        assert_eq!(flags.get(&(3, 1)).copied(), Some(1 << 1));
        assert_eq!(flags.get(&(4, 1)), None);
    }

    #[test]
    fn omitted_numbers_and_empty_references_follow_their_rules() {
        let ws = sheet(&[
            ("A1", "1", None, Some(1.0)),
            ("A2", "2", None, Some(2.0)),
            ("A3", "3", None, Some(3.0)),
            ("C1", "=SUM(A1:A2)", None, None),
            ("C2", "=A7+1", None, None),
        ]);
        let with_empty = evaluate(&ws, 0x1FF);
        assert_eq!(with_empty.get(&(1, 3)).copied(), Some(1 << 4), "A3 is a number right below A1:A2");
        assert_eq!(with_empty.get(&(2, 3)).copied(), Some(1 << 6), "A7 is empty");
        let without_empty = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(without_empty.get(&(2, 3)), None, "the empty-cell rule is off by default");
    }

    #[test]
    fn a_table_column_formula_that_differs_from_the_others_is_flagged() {
        let mut ws = sheet(&[
            ("B1", "Amount", Some("text"), None),
            ("B2", "=C2*2", None, None),
            ("B3", "=C3*2", None, None),
            ("B4", "=C4*5", None, None),
        ]);
        ws.tables = serde_json::from_value(serde_json::json!([{ "name": "T1", "range": "B1:B4", "header_row": true, "totals_row": false }]))
            .expect("a table with the fields the test needs");
        let flags = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(flags.get(&(4, 2)).copied(), Some(1 << 8));
        assert_eq!(flags.get(&(2, 2)), None);
    }

    #[test]
    fn the_copy_direction_is_the_neighbours_that_agree() {
        let above = sheet(&[("B1", "=A1*2", None, None), ("B2", "=A2*3", None, None), ("B3", "=A3*2", None, None)]);
        assert_eq!(inconsistency(&above, (2, 2), "=A2*3"), Some(CopyFrom::Above));
        let left = sheet(&[("B2", "=A2*2", None, None), ("C2", "=B2*3", None, None), ("D2", "=C2*2", None, None)]);
        assert_eq!(inconsistency(&left, (2, 3), "=B2*3"), Some(CopyFrom::Left));
        assert_eq!(copy_source(&left, (2, 3)), Some(CopyFrom::Left));
        assert_eq!(copy_source(&left, (2, 2)), None, "B2 has no agreeing pair around it");
    }

    #[test]
    fn the_copy_fills_the_neighbour_formula_into_the_cell() {
        assert_eq!(copy_range((5, 2), CopyFrom::Above), Some(("B4".to_owned(), "B4:B5".to_owned())));
        assert_eq!(copy_range((5, 2), CopyFrom::Left), Some(("A5".to_owned(), "A5:B5".to_owned())));
        assert_eq!(copy_range((1, 2), CopyFrom::Above), None, "row 1 has no row above it");
        assert_eq!(copy_range((1, 1), CopyFrom::Left), None, "column A has no column to its left");
    }

    #[test]
    fn ignore_covers_the_selection_only_when_the_active_cell_is_in_it() {
        assert_eq!(ignore_range(((2, 1), (4, 3)), (3, 2)), "A2:C4");
        assert_eq!(ignore_range(((2, 1), (4, 3)), (6, 2)), "B6");
        assert_eq!(ignore_range(((5, 2), (5, 2)), (5, 2)), "B5");
    }

    #[test]
    fn the_formula_error_menu_comes_before_the_copy_menu() {
        assert_eq!(primary_rule((1 << 0) | (1 << 3)), Some(0), "E_MULTI: a #DIV/0! cell that is also an inconsistent formula");
        assert_eq!(primary_rule(1 << 3), Some(3));
        assert_eq!(primary_rule(0), None);
    }

    #[test]
    fn a_na_error_is_not_flagged_but_another_error_is() {
        let mut ws = sheet(&[("A1", "=NA()", Some("error"), None), ("A2", "=1/0", Some("error"), None)]);
        ws.cells.get_mut("A1").expect("A1").display = "#N/A".into();
        ws.cells.get_mut("A2").expect("A2").display = "#DIV/0!".into();
        let flags = evaluate(&ws, DEFAULT_RULES);
        assert_eq!(flags.get(&(1, 1)), None);
        assert_eq!(flags.get(&(2, 1)).copied(), Some(1 << 0));
    }
}
