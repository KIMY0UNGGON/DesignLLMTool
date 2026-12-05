mod number_format;
mod filter; mod calc_mode;
mod defined_names;
mod trace;
pub(in crate::app) mod error_check;
mod evaluate;
pub(in crate::app) mod functions;
mod pivot;
mod fill;
pub(super) mod conditional;
mod validation;
mod data_tools;
#[cfg(test)]
mod label_truth_tests;
#[cfg(test)]
mod command_gate_tests;
/// The alert of a refused cell entry, read from an error by the reply handler (replies.rs) to skip the generic notice.
pub(crate) use validation::refusal_alert;
pub(super) mod page;
pub(in crate::app) mod x5g;
pub(in crate::app) mod format_painter;
pub(in crate::app) mod styles;
pub(in crate::app) mod table_tools;
pub(in crate::app) mod find;
pub(in crate::app) mod split;
pub(in crate::app) mod charts;
use number_format::format_summary_number;

use super::*;
use crate::{theme, widgets};
use designllm_contracts::{OfficeEdit, Worksheet};
use eframe::egui::{Align2, Color32, Key, RichText, Stroke, StrokeKind};

const ROW: f32 = 27.0;
const GUTTER: f32 = 48.0;
const MAX_ROW: u32 = 1_048_576;
const MAX_COL: u32 = 16_384;

pub(super) const NUMBER_FORMATS: [(&str, &str, &str); 11] = [
    ("general", "일반", "General"), ("number", "숫자", "#,##0.00"),
    // The codes Excel 16 (Korean) writes to the file: a literal ₩ is quoted, a literal minus in the negative section is escaped.
    ("currency", "통화", "\"₩\"#,##0"), ("accounting", "회계", "_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-"),
    ("short_date", "간단한 날짜", "yyyy-mm-dd"), ("long_date", "자세한 날짜", "yyyy\"년\"\\ m\"월\"\\ d\"일\"\\ dddd"),
    ("time", "시간", "h:mm:ss AM/PM"), ("percentage", "백분율", "0.00%"),
    ("fraction", "분수", "# ?/?"), ("scientific", "지수", "0.00E+00"), ("text", "텍스트", "@"),
];

fn number_category(code: &str) -> &'static str {
    if let Some((id, _, _)) = NUMBER_FORMATS.iter().find(|(_, _, preset)| preset.eq_ignore_ascii_case(code)) { return id; }
    let lower = code.to_ascii_lowercase();
    let mut tokens = String::new();
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    for ch in lower.chars() {
        if !quoted && !bracket && !escaped { tokens.push(ch); }
        if !escaped { match ch { '"' if !bracket => quoted = !quoted, '[' if !quoted => bracket = true, ']' if !quoted => bracket = false, _ => {} } }
        if escaped { escaped = false; } else if !quoted && matches!(ch, '\\' | '_' | '*') { escaped = true; }
    }
    if lower.is_empty() || lower == "general" { "general" }
    else if lower.contains('%') { "percentage" }
    else if lower.contains("e+") || lower.contains("e-") { "scientific" }
    else if lower.contains('/') && lower.contains('?') { "fraction" }
    else if lower.contains('₩') && lower.contains('*') { "accounting" }
    else if lower.contains('₩') || lower.contains('$') || lower.contains('€') { "currency" }
    else if tokens.contains('y') || tokens.contains('d') { "short_date" }
    else if tokens.contains('h') || tokens.contains('s') { "time" }
    else if lower.contains('@') && !lower.contains('0') { "text" }
    else if lower.contains('0') || lower.contains('#') { "number" }
    else { "general" }
}

fn decimal_format(code: &str, display: &str, increase: bool) -> String {
    if code.is_empty() || code.eq_ignore_ascii_case("general") {
        let shown = display.split(['e', 'E']).next().unwrap_or(display);
        let digits = shown.split_once('.').map_or(0, |(_, d)| d.chars().take_while(char::is_ascii_digit).count());
        let count = if increase { digits.saturating_add(1) } else { digits.saturating_sub(1) }.min(30);
        return if count == 0 { "0".into() } else { format!("0.{}", "0".repeat(count)) };
    }
    let mut out = String::new();
    let mut section = String::new();
    let mut quoted = false;
    let mut bracket = false;
    let mut escaped = false;
    let mut indices = Vec::new();
    for ch in code.chars().chain(std::iter::once(';')) {
        if ch == ';' && !quoted && !bracket && !escaped {
            if !indices.is_empty() {
                let first = indices[0];
                let end = indices.iter().copied().take_while(|&i| !section[first..i].contains(['E', 'e', '/'])).last().unwrap();
                let dot = section[first..=end].find('.').map(|i| first + i);
                if let Some(dot) = dot {
                    let digits_end = section[dot + 1..].char_indices().take_while(|(_, c)| matches!(c, '0' | '#' | '?')).last().map_or(dot + 1, |(i, c)| dot + 1 + i + c.len_utf8());
                    let count = digits_end - dot - 1;
                    if increase && count < 30 { section.insert(digits_end, '0'); }
                    else if !increase && count > 0 { section.remove(digits_end - 1); if count == 1 { section.remove(dot); } }
                } else if increase && !section.contains('/') { section.insert_str(end + 1, ".0"); }
            }
            out.push_str(&section);
            out.push(';');
            section.clear(); indices.clear();
            continue;
        }
        if !quoted && !bracket && !escaped && matches!(ch, '0' | '#' | '?') { indices.push(section.len()); }
        if !escaped {
            match ch { '"' if !bracket => quoted = !quoted, '[' if !quoted => bracket = true, ']' if !quoted => bracket = false, _ => {} }
        }
        if escaped { escaped = false; } else if !quoted && matches!(ch, '\\' | '_' | '*') { escaped = true; }
        section.push(ch);
    }
    out.pop();
    out
}

#[cfg(test)]
#[test]
fn decimal_formats_keep_the_rest_of_each_section() {
    for (code, display, increase, expected) in [
        ("General", "1.23", true, "0.000"), ("General", "1.23", false, "0.0"),
        ("0", "1", true, "0.0"), ("0.00", "1.23", false, "0.0"),
        ("#,##0", "1,234", true, "#,##0.0"), ("0%", "25%", true, "0.0%"),
        ("0.00E+00", "1.23E+03", true, "0.000E+00"),
        ("_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-", "1", true, "_-\"₩\"* #,##0.0_-;\\-\"₩\"* #,##0.0_-;_-\"₩\"* \"-\"_-;_-@_-"),
        ("0.0\".x\"", "1.0.x", false, "0\".x\""),
    ] { assert_eq!(decimal_format(code, display, increase), expected, "{code}"); }
    for (id, _, code) in NUMBER_FORMATS { assert_eq!(number_category(code), id); }
    assert_eq!(number_category("0.0%"), "percentage");
    assert_eq!(number_category("#,##0.0"), "number");
    assert_eq!(number_category("[Red]0.00\" days\""), "number");
}

struct Axis {
    default: f32,
    changes: Vec<(u32, f32, f32)>,
}

impl Axis {
    fn scale(&mut self, zoom: f32) {
        self.default *= zoom;
        for (_, size, total) in &mut self.changes { *size *= zoom; *total *= zoom; }
    }
    fn new(default: f32, values: impl IntoIterator<Item = (u32, f32)>) -> Self {
        let mut values: Vec<_> = values.into_iter().collect();
        values.sort_by_key(|v| v.0);
        let mut total = 0.0;
        let changes = values.into_iter().map(|(index, size)| {
            let size = size.max(0.0);
            total += size - default;
            (index, size, total)
        }).collect();
        Self { default, changes }
    }
    fn offset(&self, index: u32) -> f32 {
        let i = self.changes.partition_point(|v| v.0 < index);
        (index.saturating_sub(1) as f32 * self.default + if i == 0 { 0.0 } else { self.changes[i - 1].2 }).max(0.0)
    }
    fn size(&self, index: u32) -> f32 {
        self.changes.binary_search_by_key(&index, |v| v.0).ok().map_or(self.default, |i| self.changes[i].1)
    }
    fn at(&self, offset: f32, limit: u32) -> u32 {
        let (mut lo, mut hi) = (1, limit.saturating_add(1));
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.offset(mid.saturating_add(1)) <= offset { lo = mid + 1; } else { hi = mid; }
        }
        lo.min(limit)
    }
}

/// The frozen band: the rows and columns pinned to the window's top and left edges. It starts at the window origin
/// (the file's `view_top_left_cell`), so the band is rows `row..row + rows`, and the scrolling area starts right after it.
#[derive(Clone, Copy)]
struct Band {
    row: u32,
    rows: u32,
    col: u32,
    cols: u32,
    base_y: f32,
    base_x: f32,
    height: f32,
    width: f32,
}

impl Band {
    fn new(x_axis: &Axis, y_axis: &Axis, (row, rows): (u32, u32), (col, cols): (u32, u32)) -> Self {
        let base_y = if rows > 0 { y_axis.offset(row) } else { 0.0 };
        let base_x = if cols > 0 { x_axis.offset(col) } else { 0.0 };
        Self {
            row,
            rows,
            col,
            cols,
            base_y,
            base_x,
            height: if rows > 0 { y_axis.offset(row + rows) - base_y } else { 0.0 },
            width: if cols > 0 { x_axis.offset(col + cols) - base_x } else { 0.0 },
        }
    }
    fn pins_row(&self, r: u32) -> bool {
        self.rows > 0 && (self.row..self.row + self.rows).contains(&r)
    }
    fn pins_col(&self, c: u32) -> bool {
        self.cols > 0 && (self.col..self.col + self.cols).contains(&c)
    }
    /// The first row and column of the scrolling area, the ones right after the band.
    fn scroll_row(&self) -> u32 {
        if self.rows > 0 { self.row + self.rows } else { 1 }
    }
    fn scroll_col(&self) -> u32 {
        if self.cols > 0 { self.col + self.cols } else { 1 }
    }
    /// Position of a row's top edge, measured from the window origin.
    fn y(&self, y_axis: &Axis, r: u32) -> f32 {
        y_axis.offset(r) - self.base_y
    }
    /// Position of a column's left edge, measured from the window origin.
    fn x(&self, x_axis: &Axis, c: u32) -> f32 {
        x_axis.offset(c) - self.base_x
    }
    /// Scroll offset that puts `index` at the start of the scrolling area. Indexes inside the band need no scroll.
    fn scroll_to(&self, axis: &Axis, index: u32, start: u32) -> f32 {
        (axis.offset(index.max(start)) - axis.offset(start)).max(0.0)
    }
}

fn column_pixels(width: f64, mdw: f64) -> f32 { (if width.is_finite() { width.clamp(0.0, 255.0) } else { 8.43 } * mdw + 5.0).trunc() as f32 }
fn row_pixels(height: f64) -> f32 { (if height.is_finite() { height.clamp(0.0, 409.0) } else { 15.0 } * 4.0 / 3.0) as f32 }

fn axes(ws: &Worksheet, mdw: f64) -> (Axis, Axis) {
    let mut columns = std::collections::BTreeMap::new();
    for col in &ws.column_widths {
        for c in col.min.max(1)..=col.max.min(MAX_COL) {
            columns.insert(c, if col.hidden { 0.0 } else { column_pixels(col.width, mdw) });
        }
    }
    let mut rows: std::collections::BTreeMap<u32, f32> = ws.row_heights.iter().filter_map(|(r, h)| r.parse::<u32>().ok().filter(|r| (1..=MAX_ROW).contains(r)).map(|r| (r, row_pixels(*h)))).collect();
    for &r in &ws.hidden_rows { rows.insert(r, 0.0); }
    (Axis::new(column_pixels(ws.default_column_width.unwrap_or(8.43), mdw), columns), Axis::new(row_pixels(ws.default_row_height.unwrap_or(15.0)), rows))
}

fn horizontal_alignment(align: &str, kind: Option<&str>) -> egui::Align {
    match align.to_ascii_lowercase().as_str() {
        "center" | "centre" | "centercontinuous" => egui::Align::Center,
        "right" => egui::Align::Max,
        "general" | "" => match kind { Some("number" | "date") => egui::Align::Max, Some("boolean" | "error") => egui::Align::Center, _ => egui::Align::Min },
        _ => egui::Align::Min,
    }
}

fn spill_columns(col: u32, occupied: &[u32], align: egui::Align, limit: u32) -> (u32, u32) {
    let index = occupied.partition_point(|&c| c < col);
    let left = if align == egui::Align::Min { col } else { index.checked_sub(1).map_or(1, |i| occupied[i] + 1) };
    let next = occupied.partition_point(|&c| c <= col);
    let right = if align == egui::Align::Max { col } else { occupied.get(next).map_or(limit, |c| c.saturating_sub(1)) };
    (left, right)
}

pub(super) fn merge_range(s: &str) -> Option<((u32, u32), (u32, u32))> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let (a, b) = (parse_address(a)?, parse_address(b)?);
    (a.0 <= b.0 && a.1 <= b.1).then_some((a, b))
}

fn paint_border(painter: &egui::Painter, a: Pos2, b: Pos2, style: &str, color: Color32) {
    let width = if style.contains("thick") { 3.0 } else if style.contains("medium") { 2.0 } else { 1.0 };
    let stroke = Stroke::new(width, color);
    let clip = painter.clip_rect();
    let horizontal = a.y == b.y;
    let (start, end) = if horizontal { (a.x.max(clip.left()), b.x.min(clip.right())) } else { (a.y.max(clip.top()), b.y.min(clip.bottom())) };
    if end <= start { return; }
    let point = |v| if horizontal { Pos2::new(v, a.y) } else { Pos2::new(a.x, v) };
    if style.contains("dash") || style.contains("dot") {
        let (dash, gap) = if style.contains("dot") && !style.contains("dash") { (1.0, 2.0) } else { (4.0, 3.0) };
        let mut pos = start;
        while pos < end { painter.line_segment([point(pos), point((pos + dash).min(end))], stroke); pos += dash + gap; }
    } else if style == "double" {
        let delta = if horizontal { egui::vec2(0.0, 1.0) } else { egui::vec2(1.0, 0.0) };
        painter.line_segment([point(start) - delta, point(end) - delta], stroke);
        painter.line_segment([point(start) + delta, point(end) + delta], stroke);
    } else {
        painter.line_segment([point(start), point(end)], stroke);
    }
}

#[derive(Clone)]
pub(super) struct GridClip { sheet: usize, range: String, cut: bool, pub(super) marquee: bool }

#[derive(Default)]
pub(super) struct GridState {
    pub(super) clip: Option<GridClip>,
    /// The X5-G tools' UI state: format painter, find dialog, formula bar, viewport width.
    pub(in crate::app) x5g: x5g::State,
    /// The charts of the workbook in the grid (X5-F): pictures, selection, drag, dialog and the queued requests.
    pub(in crate::app) charts: charts::ChartState,
    clipboard_text: Option<String>,
    pub(super) sheet: usize,
    row: u32,
    col: u32,
    selection: Option<((u32, u32), (u32, u32))>,
    dragging: bool,
    address: String,
    original: String,
    input: String,
    revision: u64,
    pending: Option<u64>,
    save_after: bool,
    confirmed: Option<u64>,
    jump: bool,
    live_jump: bool,
    focus: bool,
    follow: Option<(usize, u32, u32)>,
    focus_cell: bool,
    grid_focused: bool,
    requested_fonts: std::collections::HashSet<String>,
    rename: Option<(usize, String, bool)>,
    rename_pending: bool,
    scroll_x: f32,
    scroll_max: f32,
    scroll_page: f32,
    scroll_override: bool,
    /// The scroll of the scrolling pane when the sheet opens. Applied one frame late: the first frame does not know the
    /// content size yet, so egui would clamp the offset to zero.
    open_scroll: Option<(f32, f32)>,
    open_scroll_armed: bool,
    tab_scroll: Option<usize>,
    tab_position: usize,
    last_tab_sheet: Option<usize>,
    editing: bool,
    filter_menu: Option<filter::FilterMenu>,
    /// Top-left visible cell (one-based) as the last frame drew it; a freeze split counts from it.
    view_origin: (u32, u32),
    /// A fill-handle drag in progress (`fill.rs`).
    fill: Option<fill::FillDrag>,
    /// The page layout view: the page-break preview switch and the print preview window (`print_preview.rs`).
    pub(super) page: super::print_preview::PageState,
    /// The conditional-format window (rule manager or new-rule dialog) and the data-validation dialog (`conditional.rs`, `validation.rs`).
    pub(super) cf_dialog: Option<conditional::CfDialog>,
    /// The defined-name windows (이름 관리자, 새 이름, 선택 영역에서 이름 만들기; `defined_names.rs`).
    pub(super) name_dialog: Option<defined_names::NameDialog>,
    /// The pivot-table windows (피벗 테이블 만들기, 피벗 테이블 필드; `pivot.rs`).
    pub(super) pivot_dialog: Option<pivot::PivotDialog>,
    pub(super) dv_dialog: Option<validation::DvDraft>,
    pub(super) data_tools: data_tools::State,
    /// The alert of a refused entry (Stop, or Warning and Information until the user answers it).
    pub(super) message_alert: Option<validation::RefusalAlert>,
    /// 잘못된 데이터 표시: the validation circles of the cells on screen.
    pub(super) show_invalid: bool,
    /// 수식 표시: formula cells paint their formulas instead of their values.
    pub(super) show_formulas: bool,
    /// The trace arrows of the open workbook (`trace.rs`).
    trace: trace::TraceState,
    /// The error checking of this view (`error_check.rs`).
    pub(super) error: error_check::ErrorState,
    /// The 함수 삽입 window (`functions.rs`), and the functions chosen most recently, newest first (최근 사용 항목).
    function_dialog: Option<functions::FunctionDialog>,
    evaluate: Option<evaluate::EvaluateDialog>,
    /// The formula bar's selection (char positions, start and end), as the text edit last had it.
    formula_cursor: Option<(usize, usize)>,
    /// A caret position the formula bar takes on its next frame (set by a command that inserts text).
    formula_cursor_set: Option<usize>,
    pub(super) recent_functions: Vec<&'static str>,
    /// The conditional-format overrides of a sheet, by revision.
    pub(super) cf_cache: Option<(u64, usize, std::sync::Arc<std::collections::BTreeMap<(u32, u32), designllm_workbook_render::CfOverride>>)>,
}

fn workbook_font(ui: &Ui, requested: &mut std::collections::HashSet<String>, name: &str, bold: bool, italic: bool, size: f32) -> egui::FontId {
    let fallback = theme::display_font(bold, size);
    if name.is_empty() { return fallback; }
    static FONTS: std::sync::OnceLock<fontdb::Database> = std::sync::OnceLock::new();
    let db = FONTS.get_or_init(|| { let mut db = fontdb::Database::new(); db.load_system_fonts(); db });
    let families = [fontdb::Family::Name(name)];
    let query = fontdb::Query { families: &families, weight: if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL }, style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal }, ..Default::default() };
    let Some(id) = db.query(&query) else { return fallback };
    let synthetic = italic && db.face(id).is_some_and(|face| face.style == fontdb::Style::Normal);
    let key = format!("workbook:{name}:{bold}:{italic}:{synthetic}");
    let family = egui::FontFamily::Name(key.clone().into());
    if ui.fonts(|fonts| fonts.families().contains(&family)) { return egui::FontId::new(size, family); }
    if requested.insert(key.clone()) {
        if let Some(data) = db.with_face_data(id, |bytes, index| { let mut data = egui::FontData::from_owned(bytes.to_vec()); data.index = index; data }) {
            ui.ctx().add_font(egui::epaint::text::FontInsert::new(&key, data, vec![egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Highest }]));
            ui.ctx().request_repaint();
        }
    }
    fallback
}

pub(super) fn column_name(mut col: u32) -> String {
    let mut buf = Vec::new();
    while col > 0 {
        col -= 1;
        buf.push(b'A' + (col % 26) as u8);
        col /= 26;
    }
    buf.into_iter().rev().map(char::from).collect()
}

fn parse_address(addr: &str) -> Option<(u32, u32)> {
    let s = addr.trim().to_ascii_uppercase();
    let split = s.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&split) {
        return None;
    }
    let (col, row) = s.split_at(split);
    let col = col.bytes().fold(0u32, |n, b| n * 26 + u32::from(b - b'A' + 1));
    let row = row.parse::<u32>().ok()?;
    ((1..=MAX_ROW).contains(&row) && col <= MAX_COL).then_some((row, col))
}

impl GridState {
    #[cfg(test)]
    pub(super) fn select_for_test(&mut self, a: (u32, u32), b: (u32, u32)) {
        self.selection = Some((a, b));
    }
    #[cfg(test)]
    pub(super) fn destination_for_test(&mut self, a: (u32, u32), b: (u32, u32)) {
        (self.row, self.col) = a;
        self.selection = Some((a, b));
    }
    #[cfg(test)]
    pub(super) fn set_pending_for_test(&mut self, ticket: u64) {
        self.pending = Some(ticket);
    }
    #[cfg(test)]
    pub(super) fn formula_bar_for_test(&self) -> &str {
        &self.input
    }
    /// The formula bar of a selected formula cell whose formula is `text` (what `choose` loads from the cell).
    #[cfg(test)]
    pub(super) fn set_formula_for_test(&mut self, text: &str) {
        self.original = text.to_owned();
        self.input = text.to_owned();
    }
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn has_edits(&self) -> bool {
        self.input != self.original || self.pending.is_some()
    }
    fn choose(&mut self, sheet: usize, row: u32, col: u32, ws: &Worksheet, revision: u64) {
        self.sheet = sheet;
        self.row = row;
        self.col = col;
        self.selection = None;
        self.address = format!("{}{row}", column_name(col));
        self.original = ws.cells.get(&self.address).map(|cell| cell.input.clone()).unwrap_or_default();
        self.input.clone_from(&self.original);
        self.revision = revision;
    }

    fn selection_bounds(&self) -> ((u32, u32), (u32, u32)) {
        let (a, b) = self.selection.unwrap_or(((self.row, self.col), (self.row, self.col)));
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    }

    fn keyboard_cell(&self) -> (u32, u32) {
        self.selection.map(|v| v.1).filter(|&(r, c)| r != MAX_ROW && c != MAX_COL).unwrap_or((self.row, self.col))
    }
}

impl DesktopApp {
    pub(super) fn workbook_has_clip(&self) -> bool {
        self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).is_some_and(|g| g.clip.is_some())
    }

    pub(super) fn workbook_clipboard_command(&mut self, id: &str) -> Result<(), String> {
        use designllm_contracts::{CopyMode, OfficeEdit};
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let artifact_id = active.id.clone();
        let grid = self.workbook_grids.get(&artifact_id).ok_or("셀을 선택해 주세요")?;
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        if r1 == 0 || c1 == 0 { return Err("셀을 선택해 주세요".into()); }
        let address = |r, c| format!("{}{r}", column_name(c));
        if matches!(id, "workbook.copy" | "workbook.cut") {
            if u64::from(r2-r1+1) * u64::from(c2-c1+1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
            let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == artifact_id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else { return Err("통합 문서가 아닙니다".into()) };
            let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
            let text = (r1..=r2).map(|r| (c1..=c2).map(|c| ws.cells.get(&address(r, c)).map_or("", |cell| cell.display.as_str())).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n");
            let clip = GridClip { sheet: grid.sheet, range: format!("{}:{}", address(r1, c1), address(r2, c2)), cut: id == "workbook.cut", marquee: true };
            let grid = self.workbook_grids.get_mut(&artifact_id).unwrap();
            grid.clip = Some(clip);
            grid.clipboard_text = Some(text);
            return Ok(());
        }
        let clip = grid.clip.clone().ok_or("복사한 셀이 없습니다")?;
        if clip.sheet != grid.sheet { return Err("다른 시트에는 붙여넣을 수 없습니다".into()); }
        let (start, end) = merge_range(&clip.range).ok_or("셀을 선택해 주세요")?;
        let (height, width) = (end.0-start.0+1, end.1-start.1+1);
        let (row, col, height, width) = if !clip.cut && r2-r1+1 >= height && c2-c1+1 >= width {
            (r1, c1, r2-r1+1, c2-c1+1)
        } else { (grid.row, grid.col, height, width) };
        let end_row = row.checked_add(height-1).filter(|&r| r <= MAX_ROW).ok_or("선택 범위가 너무 큽니다")?;
        let end_col = col.checked_add(width-1).filter(|&c| c <= MAX_COL).ok_or("선택 범위가 너무 큽니다")?;
        if u64::from(height) * u64::from(width) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
        let to = format!("{}:{}", address(row, col), address(end_row, end_col));
        let edit = if clip.cut { OfficeEdit::MoveRange { from: clip.range, to } } else {
            let mode = match id { "workbook.paste" => CopyMode::All, "workbook.paste_values" => CopyMode::Values, "workbook.paste_formats" => CopyMode::Formats, _ => return Err("알 수 없는 명령입니다".into()) };
            OfficeEdit::CopyRange { from: clip.range, to, mode }
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id: (grid.sheet + 1).to_string(), edit }])?;
        if clip.cut { self.workbook_grids.get_mut(&artifact_id).unwrap().clip = None; }
        Ok(())
    }

    pub(super) fn workbook_border_command(&mut self, id: &str) -> Result<(), String> {
        use designllm_contracts::{BorderPreset, OfficeEdit};
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let (sheet, r1, c1, r2, c2, _) = self.workbook_selection_key().ok_or("셀을 선택해 주세요")?;
        let preset = match id {
            "workbook.border_all" => BorderPreset::All, "workbook.border_outside" => BorderPreset::Outside,
            "workbook.border_none" => BorderPreset::None, "workbook.border_bottom" => BorderPreset::Bottom,
            "workbook.border_top" => BorderPreset::Top, "workbook.border_left" => BorderPreset::Left,
            "workbook.border_right" => BorderPreset::Right, "workbook.border_thick_outside" => BorderPreset::ThickOutside,
            _ => return Err("알 수 없는 명령입니다".into()),
        };
        let range = format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2);
        self.change_needed(vec![Operation::EditOfficeObject { object_id: (sheet + 1).to_string(), edit: OfficeEdit::SetBorders { range, preset, color: None } }])
    }

    pub(super) fn workbook_indent_command(&mut self, id: &str) -> Result<(), String> {
        use designllm_contracts::{OfficeEdit, UnderlineKind};
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let (sheet, r1, c1, r2, c2, _) = self.workbook_selection_key().ok_or("셀을 선택해 주세요")?;
        let range = format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2);
        let edit = match id {
            "workbook.indent_increase" => OfficeEdit::CellIndent { range, delta: 1 },
            "workbook.indent_decrease" => OfficeEdit::CellIndent { range, delta: -1 },
            "workbook.underline_double" => OfficeEdit::CellUnderline { range, kind: UnderlineKind::Double },
            _ => return Err("알 수 없는 명령입니다".into()),
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id: (sheet + 1).to_string(), edit }])
    }

    pub(super) fn workbook_edit_command(&mut self, id: &str) -> Result<(), String> {
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else { return Err("통합 문서가 아닙니다".into()) };
        let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        if r1 == 0 || c1 == 0 { return Err("셀을 선택해 주세요".into()); }
        let address = |row, col| format!("{}{row}", column_name(col));
        let occupied = |row, col| ws.cells.get(&address(row, col)).is_some_and(|c| !c.input.is_empty());
        let numeric = |row, col| ws.cells.get(&address(row, col)).is_some_and(|c| c.value_kind.as_deref() == Some("number"));
        let sheet = grid.sheet + 1;
        let mut ops = Vec::new();
        if matches!(id, "workbook.sort_ascending" | "workbook.sort_descending") {
            let (mut top, mut left, mut bottom, mut right) = (r1, c1, r2, c2);
            if r1 == r2 && c1 == c2 {
                loop {
                    let previous = (top, left, bottom, right);
                    if top > 1 && (left..=right).any(|c| occupied(top - 1, c)) { top -= 1; }
                    if bottom < MAX_ROW && (left..=right).any(|c| occupied(bottom + 1, c)) { bottom += 1; }
                    if left > 1 && (top..=bottom).any(|r| occupied(r, left - 1)) { left -= 1; }
                    if right < MAX_COL && (top..=bottom).any(|r| occupied(r, right + 1)) { right += 1; }
                    if previous == (top, left, bottom, right) { break; }
                    if u64::from(bottom - top + 1) * u64::from(right - left + 1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
                }
            }
            let range = format!("{}:{}", address(top, left), address(bottom, right));
            let key_column = grid.selection.map_or(grid.col, |selection| selection.0.1);
            let header = r1 == r2 && c1 == c2 && top < bottom && (left..=right).any(|col| {
                match (ws.cells.get(&address(top, col)), ws.cells.get(&address(top + 1, col))) {
                    (Some(a), Some(b)) if !a.input.is_empty() && !b.input.is_empty() =>
                        (a.value_kind.as_deref() == Some("text") && matches!(b.value_kind.as_deref(), Some("number" | "date"))) || a.bold != b.bold || a.fill != b.fill,
                    _ => false,
                }
            });
            return self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet.to_string(), edit: designllm_contracts::OfficeEdit::SortRange { range, key_column, descending: id == "workbook.sort_descending", header } }]);
        }
        if matches!(id, "workbook.clear_contents" | "workbook.clear_all" | "workbook.clear_formats") {
            use designllm_contracts::{ClearCellsWhat, OfficeEdit};
            let what = match id { "workbook.clear_all" => ClearCellsWhat::All, "workbook.clear_formats" => ClearCellsWhat::Formats, _ => ClearCellsWhat::Contents };
            let range = format!("{}:{}", address(r1, c1), address(r2, c2));
            return self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet.to_string(), edit: OfficeEdit::ClearCells { range, what } }]);
        } else {
            let function = match id {
                "workbook.sum" => "SUM", "workbook.average" => "AVERAGE", "workbook.count" => "COUNT",
                "workbook.max" => "MAX", "workbook.min" => "MIN", _ => return Err("알 수 없는 명령입니다".into()),
            };
            if u64::from(r2 - r1 + 1) * u64::from(c2 - c1 + 1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
            if r1 == r2 && c1 == c2 {
                let (start, end, source) = if r1 > 1 && numeric(r1 - 1, c1) {
                    let mut top = r1 - 1;
                    while top > 1 && numeric(top - 1, c1) { top -= 1; }
                    (address(top, c1), address(r1 - 1, c1), address(r1 - 1, c1))
                } else if c1 > 1 && numeric(r1, c1 - 1) {
                    let mut left = c1 - 1;
                    while left > 1 && numeric(r1, left - 1) { left -= 1; }
                    (address(r1, left), address(r1, c1 - 1), address(r1, c1 - 1))
                } else { return Err("인접한 숫자 셀이 없습니다".into()) };
                let dest = address(r1, c1);
                ops.push(Operation::SetText { node_id: format!("{sheet}!{dest}"), text: format!("={function}({start}:{end})") });
                if let Some(cell) = ws.cells.get(&source).filter(|c| !c.number_format.eq_ignore_ascii_case("general") && !c.number_format.is_empty()) {
                    if ws.cells.get(&dest).is_none_or(|c| c.number_format.is_empty() || c.number_format.eq_ignore_ascii_case("general")) {
                        ops.push(Operation::EditOfficeObject { object_id: sheet.to_string(), edit: designllm_contracts::OfficeEdit::CellFormat { range: dest, number_format: Some(cell.number_format.clone()), wrap_text: None } });
                    }
                }
            } else if r1 == r2 {
                let in_selection = !occupied(r1, c2) && (c1..c2).any(|c| numeric(r1, c));
                let col = if in_selection { c2 } else { c2.checked_add(1).filter(|c| *c <= MAX_COL).ok_or("결과를 쓸 셀이 없습니다")? };
                let end_col = if in_selection { c2 - 1 } else { c2 };
                let dest = address(r1, col);
                ops.push(Operation::SetText { node_id: format!("{sheet}!{dest}"), text: format!("={function}({}:{})", address(r1, c1), address(r1, end_col)) });
                if let Some(cell) = (c1..=end_col).rev().filter_map(|c| ws.cells.get(&address(r1, c))).find(|c| c.numeric_value.is_some()) {
                    if !cell.number_format.is_empty() && !cell.number_format.eq_ignore_ascii_case("general") && ws.cells.get(&dest).is_none_or(|c| c.number_format.is_empty() || c.number_format.eq_ignore_ascii_case("general")) {
                        ops.push(Operation::EditOfficeObject { object_id: sheet.to_string(), edit: designllm_contracts::OfficeEdit::CellFormat { range: dest, number_format: Some(cell.number_format.clone()), wrap_text: None } });
                    }
                }
            } else {
                for col in c1..=c2 {
                    let in_selection = !occupied(r2, col) && (r1..r2).any(|r| numeric(r, col));
                    let row = if in_selection { r2 } else { r2.checked_add(1).filter(|r| *r <= MAX_ROW).ok_or("결과를 쓸 셀이 없습니다")? };
                    let end_row = if in_selection { r2 - 1 } else { r2 };
                    let dest = address(row, col);
                    ops.push(Operation::SetText { node_id: format!("{sheet}!{dest}"), text: format!("={function}({}:{})", address(r1, col), address(end_row, col)) });
                    if let Some(cell) = (r1..=end_row).rev().filter_map(|r| ws.cells.get(&address(r, col))).find(|c| c.numeric_value.is_some()) {
                        if !cell.number_format.is_empty() && !cell.number_format.eq_ignore_ascii_case("general") && ws.cells.get(&dest).is_none_or(|c| c.number_format.is_empty() || c.number_format.eq_ignore_ascii_case("general")) {
                            ops.push(Operation::EditOfficeObject { object_id: sheet.to_string(), edit: designllm_contracts::OfficeEdit::CellFormat { range: dest, number_format: Some(cell.number_format.clone()), wrap_text: None } });
                        }
                    }
                }
            }
        }
        if ops.len() > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
        if ops.is_empty() { return Ok(()); }
        self.change_needed(ops)
    }

    pub(super) fn workbook_active_number(&self) -> Option<(String, String)> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook())?;
        let grid = self.workbook_grids.get(&active.id)?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision)?.body else { return None };
        let cell = sheets.get(grid.sheet)?.cells.get(&format!("{}{}", column_name(grid.col), grid.row));
        Some(cell.map_or_else(|| ("General".into(), String::new()), |c| (c.number_format.clone(), c.display.clone())))
    }

    pub(super) fn workbook_number_category(&self) -> &'static str {
        self.workbook_active_number().map_or("general", |(code, _)| number_category(&code))
    }

    pub(super) fn workbook_number_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        use designllm_contracts::OfficeEdit;
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let (sheet, r1, c1, r2, c2, _) = self.workbook_selection_key().ok_or("셀을 선택해 주세요")?;
        if u64::from(r2 - r1 + 1) * u64::from(c2 - c1 + 1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
        let (current, display) = self.workbook_active_number().ok_or("셀을 선택해 주세요")?;
        let code = match id {
            "workbook.number_format" => NUMBER_FORMATS.iter().find(|(key, _, _)| Some(*key) == args.get("value").and_then(Value::as_str)).map(|(_, _, code)| (*code).to_owned()).ok_or("지원하지 않는 표시 형식입니다")?,
            "workbook.percent_style" => "0%".into(),
            "workbook.comma_style" => "_-* #,##0_-;-* #,##0_-;_-* \"-\"_-;_-@_-".into(),
            "workbook.decimal_increase" | "workbook.decimal_decrease" => decimal_format(&current, &display, id == "workbook.decimal_increase"),
            _ => return Err("알 수 없는 명령입니다".into()),
        };
        let range = format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2);
        self.change_needed(vec![Operation::EditOfficeObject { object_id: (sheet + 1).to_string(), edit: OfficeEdit::CellFormat { range, number_format: Some(code), wrap_text: None } }])
    }
    pub(super) fn workbook_selection_key(&self) -> Option<(usize, u32, u32, u32, u32, u64)> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook())?;
        let grid = self.workbook_grids.get(&active.id)?;
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        (r1 > 0 && c1 > 0).then_some((grid.sheet, r1, c1, r2, c2, grid.revision))
    }

    pub(super) fn workbook_active_font(&self) -> Option<(String, f64, bool, bool, bool, bool)> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook())?;
        let grid = self.workbook_grids.get(&active.id)?;
        let artifact = self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision)?;
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return None };
        let sheet = sheets.get(grid.sheet)?;
        let address = format!("{}{}", column_name(grid.col), grid.row);
        let cell = sheet.cells.get(&address);
        Some((
            cell.filter(|c| !c.font_family.is_empty()).map(|c| c.font_family.clone()).or_else(|| sheet.normal_font_family.clone()).unwrap_or_else(|| "Calibri".into()),
            cell.filter(|c| c.font_size > 0.0).map(|c| c.font_size).or(sheet.normal_font_size).unwrap_or(11.0),
            cell.is_some_and(|c| c.bold), cell.is_some_and(|c| c.italic),
            cell.is_some_and(|c| c.underline || c.underline_kind.as_deref().is_some_and(|k| k != "none")),
            cell.is_some_and(|c| c.strikethrough),
        ))
    }

    pub(super) fn workbook_active_alignment(&self) -> Option<(String, String, bool, bool)> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook())?;
        let grid = self.workbook_grids.get(&active.id)?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision)?.body else { return None };
        let sheet = sheets.get(grid.sheet)?;
        let cell = sheet.cells.get(&format!("{}{}", column_name(grid.col), grid.row));
        let merged = sheet.merges.iter().filter_map(|s| merge_range(s)).any(|((r1, c1), (r2, c2))| r1 <= grid.row && grid.row <= r2 && c1 <= grid.col && grid.col <= c2);
        Some((cell.map_or("general", |c| c.align.as_str()).to_owned(), cell.map_or("bottom", |c| c.vertical_align.as_str()).to_owned(), cell.is_some_and(|c| c.wrap), merged))
    }

    pub(super) fn workbook_font_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        use designllm_contracts::{StylePatch, EMU_PER_PT};
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let (sheet, r1, c1, r2, c2, _) = self.workbook_selection_key().ok_or("셀을 선택해 주세요")?;
        if u64::from(r2 - r1 + 1) * u64::from(c2 - c1 + 1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
        let (_, size, bold, italic, underline, strike) = self.workbook_active_font().ok_or("셀을 선택해 주세요")?;
        let mut patch = StylePatch::default();
        match id {
            "workbook.font_family" => {
                let name = args.get("value").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control)).ok_or("유효한 글꼴을 입력해 주세요")?;
                patch.font_family = Some(name.to_owned());
            }
            "workbook.font_size" | "workbook.font_grow" | "workbook.font_shrink" => {
                const STEPS: [f64; 16] = [8., 9., 10., 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36., 48., 72.];
                let value = match id {
                    "workbook.font_grow" => STEPS.into_iter().find(|v| *v > size).unwrap_or(size),
                    "workbook.font_shrink" => STEPS.into_iter().rev().find(|v| *v < size).unwrap_or(size),
                    _ => args.get("value").and_then(Value::as_f64).ok_or("유효한 크기를 입력해 주세요")?,
                };
                if !value.is_finite() || value <= 0.0 || value > 409.0 { return Err("유효한 크기를 입력해 주세요".into()); }
                patch.font_size = Some((value * EMU_PER_PT as f64).round() as i64);
            }
            "workbook.bold" => patch.bold = Some(!bold),
            "workbook.italic" => patch.italic = Some(!italic),
            "workbook.underline" => {
                patch.underline = Some(match args.get("kind").and_then(Value::as_str) {
                    None => !underline,
                    Some("single") => true,
                    _ => return Err("지원하지 않는 밑줄입니다".into()),
                });
            }
            "workbook.strikethrough" => patch.strikethrough = Some(!strike),
            "workbook.fill_color" | "workbook.font_color" => {
                let color = args.get("color").and_then(Value::as_str).ok_or("유효한 색을 입력해 주세요")?;
                if color != "none" && !(color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|c| c.is_ascii_hexdigit())) { return Err("유효한 색을 입력해 주세요".into()); }
                if id == "workbook.fill_color" { patch.fill = Some(color.into()); }
                else { patch.color = Some(if color == "none" { "#000000" } else { color }.into()); }
            }
            _ => return Err("알 수 없는 명령입니다".into()),
        }
        let target = format!("{}!{}{}:{}{}", sheet + 1, column_name(c1), r1, column_name(c2), r2);
        self.change_needed(vec![Operation::SetStyle { node_ids: vec![target], patch }])
    }

    pub(super) fn workbook_alignment_command(&mut self, id: &str) -> Result<(), String> {
        use designllm_contracts::{OfficeEdit, StylePatch, VerticalAlign};
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let (sheet, r1, c1, r2, c2, _) = self.workbook_selection_key().ok_or("셀을 선택해 주세요")?;
        if u64::from(r2 - r1 + 1) * u64::from(c2 - c1 + 1) > 100_000 { return Err("선택 범위가 너무 큽니다".into()); }
        let active = self.active.as_ref().ok_or("셀을 선택해 주세요")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let artifact = self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return Err("통합 문서가 아닙니다".into()) };
        let worksheet = sheets.get(sheet).ok_or("셀을 선택해 주세요")?;
        let range = format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2);
        let object_id = (sheet + 1).to_string();
        let target = format!("{object_id}!{range}");
        let style = |patch| Operation::SetStyle { node_ids: vec![target.clone()], patch };
        let edit = |edit| Operation::EditOfficeObject { object_id: object_id.clone(), edit };
        let mut ops = Vec::new();
        match id {
            "workbook.align_left" | "workbook.align_center" | "workbook.align_right" => {
                let align = id.strip_prefix("workbook.align_").unwrap().to_owned();
                ops.push(style(StylePatch { align: Some(align), ..Default::default() }));
            }
            "workbook.align_top" | "workbook.align_middle" | "workbook.align_bottom" => {
                let vertical_align = match id { "workbook.align_top" => VerticalAlign::Top, "workbook.align_middle" => VerticalAlign::Middle, _ => VerticalAlign::Bottom };
                ops.push(style(StylePatch { vertical_align: Some(vertical_align), ..Default::default() }));
            }
            "workbook.wrap_text" => {
                let cell = worksheet.cells.get(&format!("{}{}", column_name(grid.col), grid.row));
                ops.push(edit(OfficeEdit::CellFormat { range, number_format: None, wrap_text: Some(!cell.is_some_and(|c| c.wrap)) }));
            }
            "workbook.merge_center" | "workbook.merge_across" | "workbook.merge_cells" | "workbook.unmerge" => {
                if id == "workbook.unmerge" {
                    for merged in &worksheet.merges {
                        if let Some(((a, b), (c, d))) = merge_range(merged) {
                            if a <= r2 && c >= r1 && b <= c2 && d >= c1 {
                                ops.push(edit(OfficeEdit::Split { row: a - 1, column: b - 1 }));
                            }
                        }
                    }
                    if ops.is_empty() { return Err("병합된 셀이 없습니다".into()); }
                } else {
                    if r1 == r2 && c1 == c2 || id == "workbook.merge_across" && c1 == c2 { return Err("두 개 이상의 셀을 선택해 주세요".into()); }
                    if worksheet.cells.iter().any(|(address, cell)| parse_address(address).is_some_and(|(r, c)| {
                        r1 <= r && r <= r2 && c1 <= c && c <= c2 && (c != c1 || (id != "workbook.merge_across" && r != r1)) && !cell.input.is_empty()
                    })) { return Err("병합하면 다른 셀의 내용이 사라집니다. 내용을 먼저 지워 주세요".into()); }
                    if id == "workbook.merge_across" {
                        for row in r1..=r2 { ops.push(edit(OfficeEdit::Merge { row: row - 1, column: c1 - 1, row_span: 1, column_span: c2 - c1 + 1 })); }
                    } else {
                        ops.push(edit(OfficeEdit::Merge { row: r1 - 1, column: c1 - 1, row_span: r2 - r1 + 1, column_span: c2 - c1 + 1 }));
                    }
                    if id == "workbook.merge_center" {
                        ops.push(style(StylePatch { align: Some("center".into()), ..Default::default() }));
                    }
                }
            }
            _ => return Err("알 수 없는 명령입니다".into()),
        }
        self.change_needed(ops)
    }

    pub(super) fn workbook_cell_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        use designllm_contracts::{DeleteShift, InsertShift, OfficeEdit};
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ((r1, c1), (r2, c2)) = grid.selection_bounds();
        if r1 == 0 || c1 == 0 { return Err("셀을 선택해 주세요".into()); }
        if !self.x5g_cells_ready() { return Err("셀 편집을 먼저 완료해 주세요".into()); }
        let sheet = (grid.sheet + 1).to_string();
        let edit = match id {
            "workbook.insert_rows" => OfficeEdit::InsertRows { row: r1 - 1, count: r2 - r1 + 1 },
            "workbook.delete_rows" => OfficeEdit::DeleteRows { row: r1 - 1, count: r2 - r1 + 1 },
            "workbook.insert_columns" => OfficeEdit::InsertColumns { column: c1 - 1, count: c2 - c1 + 1 },
            "workbook.insert_cells_right" => OfficeEdit::InsertCells { range: format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2), shift: InsertShift::Right },
            "workbook.insert_cells_down" => OfficeEdit::InsertCells { range: format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2), shift: InsertShift::Down },
            "workbook.delete_cells_left" => OfficeEdit::DeleteCells { range: format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2), shift: DeleteShift::Left },
            "workbook.delete_cells_up" => OfficeEdit::DeleteCells { range: format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2), shift: DeleteShift::Up },
            "workbook.delete_columns" => OfficeEdit::DeleteColumns { column: c1 - 1, count: c2 - c1 + 1 },
            "workbook.hide_rows" | "workbook.unhide_rows" => {
                let edit = OfficeEdit::SetRowsHidden { row: r1 - 1, count: r2 - r1 + 1, hidden: id == "workbook.hide_rows" };
                return self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet, edit }]);
            }
            "workbook.hide_columns" | "workbook.unhide_columns" => {
                let edit = OfficeEdit::SetColumnsHidden { column: c1 - 1, count: c2 - c1 + 1, hidden: id == "workbook.hide_columns" };
                return self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet, edit }]);
            }
            "workbook.row_height" | "workbook.column_width" => {
                let value = args.get("value").and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0 && *v <= if id == "workbook.row_height" { 409.0 } else { 255.0 }).ok_or("유효한 크기를 입력해 주세요")?;
                let (start, end) = if id == "workbook.row_height" { (r1, r2) } else { (c1, c2) };
                if end - start >= 10_000 { return Err("선택 범위가 너무 큽니다".into()); }
                let ops = (start..=end).map(|index| Operation::EditOfficeObject {
                    object_id: sheet.clone(),
                    edit: if id == "workbook.row_height" { OfficeEdit::RowHeight { row: index - 1, height: value } } else { OfficeEdit::ColumnWidth { column: index - 1, width: value } },
                }).collect();
                return self.change_needed(ops);
            }
            _ => return Err("알 수 없는 명령입니다".into()),
        };
        self.change_needed(vec![Operation::EditOfficeObject { object_id: sheet, edit }])
    }

    fn submit_workbook_edit(&mut self, id: &str) {
        self.submit_workbook_entry(id, false);
    }

    /// Sends the grid's entry to its cell. `confirmed` is set once the user has answered a Warning or Information alert with 예 or 확인.
    fn submit_workbook_entry(&mut self, id: &str, confirmed: bool) {
        let Some(grid) = self.workbook_grids.get(id) else { return };
        if grid.pending.is_some() || grid.input == grid.original {
            return;
        }
        let op = Operation::EditOfficeObject {
            object_id: (grid.sheet + 1).to_string(),
            edit: OfficeEdit::SetCellText { cell: format!("{}{}", column_name(grid.col), grid.row), text: grid.input.clone(), confirmed },
        };
        let allowed = op.intents();
        let ticket = self.apply_changes(vec![op], allowed, grid.revision, PendingAction::Apply);
        if let Some(grid) = self.workbook_grids.get_mut(id) {
            grid.pending = ticket;
        }
    }

    /// Draws the alert of a refused entry of the active worksheet and sends the entry as confirmed when the user answers 예 or 확인.
    pub(super) fn draw_workbook_alert(&mut self, ctx: &egui::Context) {
        let Some(id) = self.active.as_ref().map(|active| active.id.clone()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&id) else { return };
        if validation::draw_refusal_alert(ctx, grid) == Some(validation::AlertAnswer::Confirm) {
            self.submit_workbook_entry(&id, true);
        }
    }

    pub(super) fn defer_workbook_save(&mut self) -> bool {
        let Some(id) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else {
            return false;
        };
        let Some(grid) = self.workbook_grids.get_mut(&id) else { return false };
        if !grid.has_edits() && grid.confirmed.is_none() {
            return false;
        }
        grid.save_after = true;
        self.submit_workbook_edit(&id);
        true
    }

    pub(super) fn answer_workbook_edit(&mut self, ticket: u64, result: &Result<RpcPayload, DltError>) {
        let Some(grid) = self.workbook_grids.values_mut().find(|grid| grid.pending == Some(ticket)) else { return };
        grid.pending = None;
        if let Err(error) = result {
            if let Some(alert) = validation::refusal_alert(error) {
                grid.message_alert = Some(alert);
            }
        }
        if std::mem::take(&mut grid.rename_pending) {
            if result.is_ok() { grid.rename = None; }
            else if let Some(rename) = &mut grid.rename { rename.2 = true; }
        }
        if let Ok(RpcPayload::Json(value)) = result {
            grid.original.clone_from(&grid.input);
            grid.confirmed = Some(value.get("revision").and_then(Value::as_u64).unwrap_or(grid.revision + 1));
        } else {
            grid.save_after = false;
            grid.follow = None;
        }
    }

    pub(super) fn workbook_sheets(&mut self, ui: &mut Ui, p: &theme::Palette, sidebar: bool) {
        let Some(a) = self.artifact.as_ref() else { return };
        let ArtifactBody::Workbook(sheets) = &a.body else { return };
        let id = a.id.clone();
        let revision = a.revision;
        let grid = self.workbook_grids.entry(id.clone()).or_default();
        let enabled = !grid.has_edits() && grid.confirmed.is_none();
        for (index, sheet) in sheets.iter().enumerate().filter(|(_, sheet)| sheet.visible) {
            let selected = grid.sheet == index;
            let response = ui
                .add_enabled_ui(enabled, |ui| {
                    if sidebar {
                        widgets::menu_item_verbatim(ui, p, Some("data-sheet"), &sheet.name, selected)
                    } else {
                        ui.add(egui::Button::selectable(selected, &sheet.name))
                    }
                })
                .inner;
            if response.clicked() && !selected {
                grid.choose(index, 1, 1, sheet, revision);
                grid.jump = true;
            }
        }
        let add_sheet = ui
            .add_enabled_ui(enabled, |ui| {
                if sidebar {
                    widgets::labeled_button(ui, p, Some("add"), "시트 추가", false)
                } else {
                    widgets::icon_button(ui, p, "add", "시트 추가", false)
                }
            })
            .inner
            .clicked();
        if add_sheet {
            self.invoke_ui("workbook.add_sheet", json!({}));
        }
    }

    pub(super) fn can_add_workbook_sheet(&self) -> bool {
        self.artifact.as_ref().is_some_and(|a| {
            a.kind.is_workbook()
                && self.context.as_ref().is_some_and(|ctx| ctx.artifact_id == a.id && ctx.revision == a.revision)
                && self.workbook_grids.get(&a.id).is_none_or(|g| !g.has_edits() && g.confirmed.is_none())
        })
    }

    pub(super) fn add_workbook_sheet(&mut self, args: &Value) -> Result<(), String> {
        if !self.can_add_workbook_sheet() {
            return Err("시트를 추가할 수 없습니다".into());
        }
        let Some(a) = self.artifact.as_ref() else { return Err("작업물을 찾지 못했습니다".into()) };
        let ArtifactBody::Workbook(sheets) = &a.body else { return Err("통합 문서가 아닙니다".into()) };
        let (id, revision) = (a.id.clone(), a.revision);
        self.workbook_grids.entry(id.clone()).or_default();
        let mut n = sheets.len() + 1;
        while sheets.iter().any(|sheet| sheet.name.eq_ignore_ascii_case(&format!("Sheet{n}"))) {
            n += 1;
        }
        let index = args.get("sheet").and_then(Value::as_u64).and_then(|n| n.checked_sub(1)).and_then(|n| usize::try_from(n).ok()).filter(|&i| i < sheets.len()).unwrap_or_else(|| (self.workbook_grids[&id].sheet + 1).min(sheets.len()));
        let page = Page {
            id: new_id(),
            name: Some(format!("Sheet{n}")),
            size: Size::a4(),
            nodes: vec![],
            notes: String::new(),
            role: None,
        };
        let operation = Operation::InsertPage { index: index as u32, page };
        let allowed = operation.intents();
        let ticket = self.apply_changes(vec![operation], allowed, revision, PendingAction::Apply);
        if let Some(grid) = self.workbook_grids.get_mut(&id) {
            grid.pending = ticket;
            grid.follow = ticket.map(|_| (index, 1, 1));
        }
        ticket.map(|_| ()).ok_or_else(|| "시트 추가를 시작하지 못했습니다".into())
    }

    pub(super) fn workbook_sheet_command(&mut self, command: &str, args: &Value) -> Result<(), String> {
        if !self.can_add_workbook_sheet() { return Err("시트 편집을 완료해 주세요".into()); }
        let a = self.artifact.as_ref().ok_or("통합 문서가 아닙니다")?;
        let ArtifactBody::Workbook(sheets) = &a.body else { return Err("통합 문서가 아닙니다".into()) };
        let active = self.workbook_grids.get(&a.id).map_or(0, |g| g.sheet);
        let index = args.get("sheet").and_then(Value::as_u64).and_then(|n| n.checked_sub(1)).and_then(|n| usize::try_from(n).ok()).unwrap_or(active);
        let target = sheets.get(index).ok_or("시트를 찾을 수 없습니다")?;
        if command == "workbook.unhide_sheet" && (target.visible || target.very_hidden) { return Err("숨기기 취소할 수 없는 시트입니다".into()); }
        if command != "workbook.unhide_sheet" && !target.visible { return Err("숨겨진 시트입니다".into()); }
        if matches!(command, "workbook.delete_sheet" | "workbook.hide_sheet") && sheets.iter().filter(|s| s.visible).count() <= 1 {
            return Err("마지막 시트는 삭제하거나 숨길 수 없습니다".into());
        }
        if command == "workbook.rename_sheet" {
            let name = args.get("name").and_then(Value::as_str).ok_or("이름이 필요합니다")?;
            if name.trim().is_empty() || name.encode_utf16().count() > 31 || name.contains(['[', ']', ':', '*', '?', '/', '\\']) || name.starts_with('\'') || name.ends_with('\'') || name.eq_ignore_ascii_case("History") || name.chars().any(char::is_control) || sheets.iter().enumerate().any(|(i, s)| i != index && s.name.to_lowercase() == name.to_lowercase()) {
                return Err("시트 이름이 유효하지 않거나 이미 사용 중입니다".into());
            }
        }
        let page_id = (index + 1).to_string();
        let operation = match command {
            "workbook.rename_sheet" => Operation::RenamePage { page_id, name: Some(args.get("name").and_then(Value::as_str).ok_or("이름이 필요합니다")?.to_owned()) },
            "workbook.delete_sheet" => Operation::RemovePage { page_id },
            "workbook.hide_sheet" | "workbook.unhide_sheet" => Operation::EditOfficeObject { object_id: page_id, edit: designllm_contracts::OfficeEdit::SetSheetVisibility { visible: command == "workbook.unhide_sheet" } },
            _ => return Err("알 수 없는 명령입니다".into()),
        };
        let (id, revision) = (a.id.clone(), a.revision);
        let fallback = sheets.iter().enumerate().find(|(i, s)| *i != index && s.visible).map(|(i, _)| if command == "workbook.delete_sheet" && i > index { i - 1 } else { i });
        let allowed = operation.intents();
        let ticket = self.apply_changes(vec![operation], allowed, revision, PendingAction::Apply);
        if let Some(grid) = self.workbook_grids.get_mut(&id) {
            grid.pending = ticket;
            if command == "workbook.rename_sheet" && grid.rename.as_ref().is_some_and(|r| r.0 == index) { grid.rename_pending = ticket.is_some(); }
            if matches!(command, "workbook.delete_sheet" | "workbook.hide_sheet") { grid.follow = ticket.and_then(|_| fallback.map(|i| (i, 1, 1))); }
        }
        ticket.map(|_| ()).ok_or_else(|| "시트 변경을 시작하지 못했습니다".into())
    }

    fn workbook_bottom(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let Some(a) = self.artifact.as_ref() else { return };
        let ArtifactBody::Workbook(sheets) = &a.body else { return };
        let (id, revision) = (a.id.clone(), a.revision);
        let calc_pending = a.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::WORKBOOK_CALC_KEY)).and_then(|v| v["pending"].as_bool()).unwrap_or(false);
        let zoom = self.view_ref().zoom;
        let grid = self.workbook_grids.entry(id.clone()).or_default();
        let enabled = !grid.has_edits() && grid.confirmed.is_none();
        let mut action: Option<(&str, Value)> = None;
        let mut new_zoom = None;
        let rect = Rect::from_min_max(Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - 56.0), ui.max_rect().max);
        let mut bottom = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        bottom.painter().rect_filled(rect, 0.0, p.surface);
        bottom.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p.line));
        bottom.spacing_mut().item_spacing.y = 0.0;
        bottom.allocate_ui_with_layout(egui::vec2(rect.width(), 34.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            let visible: Vec<_> = sheets.iter().enumerate().filter(|(_, s)| s.visible).map(|(i, _)| i).collect();
            if grid.last_tab_sheet != Some(grid.sheet) {
                grid.last_tab_sheet = Some(grid.sheet);
                if let Some(position) = visible.iter().position(|&i| i == grid.sheet) { grid.tab_position = position; grid.tab_scroll = Some(grid.sheet); }
            }
            grid.tab_position = grid.tab_position.min(visible.len().saturating_sub(1));
            if ui.button("◀").clicked() { grid.tab_position = grid.tab_position.saturating_sub(1); grid.tab_scroll = visible.get(grid.tab_position).copied(); }
            if ui.button("▶").clicked() { grid.tab_position = (grid.tab_position + 1).min(visible.len().saturating_sub(1)); grid.tab_scroll = visible.get(grid.tab_position).copied(); }
            let width = (rect.width() * 0.6 - 70.0).max(20.0);
            egui::ScrollArea::horizontal().id_salt(("sheet-tabs", &id)).max_width(width).auto_shrink([true, true]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, sheet) in sheets.iter().enumerate().filter(|(_, s)| s.visible) {
                        if grid.rename.as_ref().is_some_and(|r| r.0 == index) {
                            let (_, name, focus) = grid.rename.as_mut().unwrap();
                            let response = ui.add(egui::TextEdit::singleline(name).desired_width(110.0).id_salt(("sheet-rename", index)));
                            if *focus { response.request_focus(); *focus = false; }
                            if ui.input(|i| i.key_pressed(Key::Escape)) { grid.rename = None; }
                            else if !grid.rename_pending && (response.lost_focus() || response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
                                action = Some(("workbook.rename_sheet", json!({"sheet": index + 1, "name": name.clone()})));
                            }
                            continue;
                        }
                        let response = ui.add_enabled(enabled, egui::Button::selectable(grid.sheet == index, &sheet.name));
                        if grid.tab_scroll == Some(index) { response.scroll_to_me(Some(egui::Align::Center)); grid.tab_scroll = None; }
                        if response.clicked() || response.secondary_clicked() {
                            if grid.sheet != index { grid.choose(index, 1, 1, sheet, revision); grid.jump = true; }
                            grid.tab_position = visible.iter().position(|&i| i == index).unwrap_or(0);
                        }
                        if response.double_clicked() { grid.rename = Some((index, sheet.name.clone(), true)); }
                        response.context_menu(|ui| {
                            if ui.button(crate::i18n::tr("삽입")).clicked() { action = Some(("workbook.add_sheet", json!({"sheet": index + 1}))); ui.close(); }
                            let can_remove = sheets.iter().filter(|s| s.visible).count() > 1;
                            if ui.add_enabled(can_remove, egui::Button::new(crate::i18n::tr("삭제"))).clicked() { action = Some(("workbook.delete_sheet", json!({}))); ui.close(); }
                            if ui.button(crate::i18n::tr("이름 바꾸기")).clicked() { grid.rename = Some((index, sheet.name.clone(), true)); ui.close(); }
                            if ui.add_enabled(can_remove, egui::Button::new(crate::i18n::tr("숨기기"))).clicked() { action = Some(("workbook.hide_sheet", json!({}))); ui.close(); }
                            ui.add_enabled_ui(sheets.iter().any(|s| !s.visible && !s.very_hidden), |ui| {
                                ui.menu_button(crate::i18n::tr("숨기기 취소…"), |ui| {
                                    for (i, hidden) in sheets.iter().enumerate().filter(|(_, s)| !s.visible && !s.very_hidden) {
                                        if ui.button(&hidden.name).clicked() { action = Some(("workbook.unhide_sheet", json!({"sheet": i + 1}))); ui.close(); }
                                    }
                                });
                            });
                        });
                    }
                });
            });
            if ui.add_enabled(enabled, egui::Button::new("+")).on_hover_text(crate::i18n::tr("시트 추가")).clicked() { action = Some(("workbook.add_sheet", json!({}))); }
            let width = (ui.available_width() - 12.0).max(0.0);
            if grid.scroll_max > 0.0 {
                let (track, response) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::click_and_drag());
                ui.painter().hline(track.x_range(), track.center().y, Stroke::new(1.0, p.line));
                let thumb_width = (width * grid.scroll_page / (grid.scroll_page + grid.scroll_max)).clamp(16.0_f32.min(width), width);
                let travel = width - thumb_width;
                let left = track.left() + travel * grid.scroll_x / grid.scroll_max;
                let thumb = Rect::from_min_size(Pos2::new(left, track.center().y - 2.0), egui::vec2(thumb_width, 4.0));
                ui.painter().rect_filled(thumb, 2.0, ui.visuals().widgets.inactive.bg_fill);
                if response.dragged() && travel > 0.0 {
                    grid.scroll_x = (grid.scroll_x + response.drag_delta().x / travel * grid.scroll_max).clamp(0.0, grid.scroll_max);
                    grid.scroll_override = true;
                } else if response.clicked() && travel > 0.0 {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        if !thumb.contains(pointer) {
                            grid.scroll_x = ((pointer.x - track.left() - thumb_width / 2.0) / travel).clamp(0.0, 1.0) * grid.scroll_max;
                            grid.scroll_override = true;
                        }
                    }
                }
            }
        });
        bottom.allocate_ui_with_layout(egui::vec2(rect.width(), 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            ui.label(crate::i18n::tr(if grid.editing || grid.has_edits() { "입력" } else if calc_pending { "계산" } else { "준비" }));
            if let Some(text) = sheets.get(grid.sheet).and_then(filter::status_text) {
                ui.label(text);
            }
            if let Some(ws) = sheets.get(grid.sheet) {
                let ((r1, c1), (r2, c2)) = grid.selection_bounds();
                let selected: Vec<_> = ws.cells.iter().filter(|(a, c)| parse_address(a).is_some_and(|(r, col)| (r1..=r2).contains(&r) && (c1..=c2).contains(&col) && !ws.hidden_rows.contains(&r) && !ws.column_widths.iter().rev().find(|v| (v.min..=v.max).contains(&col)).is_some_and(|v| v.hidden)) && (!c.input.is_empty() || !c.display.is_empty())).map(|(_, c)| c).collect();
                if selected.len() >= 2 {
                    let numbers: Vec<_> = selected.iter().filter_map(|c| c.numeric_value).collect();
                    if !numbers.is_empty() {
                        let address = format!("{}{}", column_name(grid.col), grid.row);
                        let code = ws.cells.get(&address).filter(|c| c.numeric_value.is_some()).map_or("General", |c| c.number_format.as_str());
                        let sum: f64 = numbers.iter().sum();
                        ui.label(format!("{}: {}", crate::i18n::tr("평균"), format_summary_number(sum / numbers.len() as f64, code)));
                        ui.label(format!("{}: {}", crate::i18n::tr("개수"), selected.len()));
                        ui.label(format!("{}: {}", crate::i18n::tr("합계"), format_summary_number(sum, code)));
                    } else { ui.label(format!("{}: {}", crate::i18n::tr("개수"), selected.len())); }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                ui.label(format!("{:.0}%", zoom * 100.0));
                if ui.button("+").clicked() { action = Some(("view.zoom_in", json!({}))); }
                let mut percent = zoom * 100.0;
                let (track, _) = ui.allocate_exact_size(egui::vec2(100.0, 20.0), egui::Sense::hover());
                ui.painter().hline((track.left() + 5.0)..=(track.right() - 5.0), track.center().y, Stroke::new(2.0, p.ink_2));
                if ui.put(track, egui::Slider::new(&mut percent, 10.0..=400.0).show_value(false)).changed() { new_zoom = Some(percent / 100.0); }
                if ui.button("−").clicked() { action = Some(("view.zoom_out", json!({}))); }
            });
        });
        if let Some((command, args)) = action {
            if let Err(message) = self.invoke(command, args) {
                if command == "workbook.rename_sheet" { if let Some(rename) = self.workbook_grids.get_mut(&id).and_then(|g| g.rename.as_mut()) { rename.2 = true; } }
                self.set_error(message);
            }
        }
        if let (Some(zoom), Some(rect)) = (new_zoom, self.board_rect) { self.set_zoom(rect, zoom); }
    }

    pub(super) fn workbook_live_busy(&self) -> bool {
        self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).is_some_and(|g|
            g.has_edits() || g.editing || g.dragging || g.rename.is_some() || g.confirmed.is_some())
    }

    pub(super) fn reveal_live_cells(&mut self, id: &str) {
        let Some((sheet, range)) = id.split_once('!') else { return };
        let Some(sheet) = sheet.parse::<usize>().ok().and_then(|s| s.checked_sub(1)) else { return };
        let Some((first, last)) = merge_range(range) else { return };
        let Some(artifact) = self.artifact.as_ref() else { return };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return };
        let Some(ws) = sheets.get(sheet).filter(|s| s.visible) else { return };
        let fit = self.board_rect.map(|room| {
            let (x, y) = axes(ws, if matches!(ws.normal_font_family.as_deref(), Some("맑은 고딕" | "Malgun Gothic")) { 8. } else { 7. });
            let width = x.offset(last.1+1) - x.offset(first.1);
            let height = y.offset(last.0+1) - y.offset(first.0);
            let current = self.view_ref().zoom.clamp(0.1,4.);
            // A whole row or column keeps its readable zoom; only the finite span needs to fit.
            let horizontal = if last.1 == MAX_COL { current } else { (room.width()-GUTTER-32.).max(1.) / width.max(1.) };
            let vertical = if last.0 == MAX_ROW { current } else { (room.height()-96.).max(1.) / height.max(1.) };
            current.min(horizontal).min(vertical).clamp(0.1,4.)
        });
        let grid = self.workbook_grids.entry(artifact.id.clone()).or_default();
        grid.choose(sheet, first.0, first.1, ws, artifact.revision);
        grid.selection = Some((first, last));
        grid.jump = true;
        grid.live_jump = true;
        if let Some(zoom) = fit { self.view().zoom = zoom; }
    }

    pub(super) fn draw_workbook(&mut self, ui: &mut Ui, p: &theme::Palette) {
        self.draw_find_dialog(ui.ctx());
        self.draw_style_dialog(ui.ctx());
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.surface);
        self.workbook_bottom(ui, p);
        self.draw_print_preview(ui);
        self.draw_workbook_alert(ui.ctx());
        self.draw_cf_dialog(ui.ctx());
        self.draw_name_dialog(ui.ctx());
        self.draw_error_dialog(ui.ctx());
        self.draw_function_dialog(ui.ctx());
        self.draw_evaluate_dialog(ui.ctx());
        self.draw_pivot_dialog(ui.ctx());
        self.draw_dv_dialog(ui.ctx());
        self.draw_data_dialogs(ui.ctx());
        self.dispatch_smart_tag();
        let flashes = self.live.cell_flashes(self.active.as_ref().map_or("", |a| a.id.as_str()));
        self.live.cell_rects.borrow_mut().clear();
        ui.set_max_height((ui.available_height() - 56.0).max(0.0));
        let zoom = self.view_ref().zoom;
        let Some(a) = self.artifact.as_ref() else { return };
        let ArtifactBody::Workbook(sheets) = &a.body else { return };
        let Some(visible) = sheets.iter().position(|s| s.visible) else { return };
        let id = a.id.clone();
        let revision = a.revision;
        let grid = self.workbook_grids.entry(id.clone()).or_default();
        let cached = grid.cf_cache.as_ref().filter(|(rev, sheet, _)| *rev == revision && *sheet == grid.sheet).map(|(_, _, map)| map.clone());
        let cf_overrides = match cached {
            Some(map) => map,
            None => {
                let map = std::sync::Arc::new(sheets.get(grid.sheet).map(conditional::cf_overrides).unwrap_or_default());
                grid.cf_cache = Some((revision, grid.sheet, map.clone()));
                map
            }
        };
        let error_flags = {
            let sheet = grid.sheet;
            grid.error.flags(revision, sheet, sheets.get(sheet))
        };
        // Excel shows no input message while a dialog or an alert is open: the message would sit over the window.
        let window_open = grid.dv_dialog.is_some() || grid.data_tools.is_open() || grid.cf_dialog.is_some() || grid.name_dialog.is_some() || grid.pivot_dialog.is_some() || grid.message_alert.is_some() || grid.error.dialog_open || grid.function_dialog.is_some() || grid.evaluate.is_some();
        let validation_input = sheets.get(grid.sheet).filter(|_| !window_open).and_then(|ws| validation::validation_at(ws, grid.row, grid.col)).and_then(|v| v.rule.input.as_ref()).map(|i| (i.title.clone(), i.text.clone()));
        let mut selected_rect: Option<Rect> = None;
        if let Some(text) = grid.clipboard_text.take() { ui.ctx().copy_text(text); }
        let first_open = grid.row == 0 || !sheets.get(grid.sheet).is_some_and(|s| s.visible);
        if first_open {
            grid.choose(visible, 1, 1, &sheets[visible], revision);
        }
        let mut save = false;
        if grid.confirmed.is_some_and(|rev| revision >= rev) {
            grid.confirmed = None;
            save = std::mem::take(&mut grid.save_after);
            if let Some((s, r, c)) = grid.follow.take() {
                if let Some(ws) = sheets.get(s).filter(|s| s.visible) {
                    grid.choose(s, r, c, ws, revision);
                    grid.focus_cell = true;
                }
            }
        }
        let ws = &sheets[grid.sheet];
        let page_breaks = if grid.page.break_preview { Some(grid.page.page_breaks(grid.sheet, revision, ws)) } else { None };
        if let Some(kind) = &ws.sheet_kind {
            if kind.as_str() != "chartsheet" || !charts::draw_chart_sheet(ui, ws, grid, revision) {
                let label = match kind.as_str() { "chartsheet" => "차트 시트", "dialogsheet" => "대화 상자 시트", "macrosheet" => "매크로 시트", _ => "시트" };
                ui.vertical_centered(|ui| { ui.add_space(48.0); ui.heading(label); ui.label(&ws.name); });
            }
            self.chart_flush();
            return;
        }
        if revision != grid.revision && !grid.has_edits() && grid.confirmed.is_none() {
            grid.clip = None;
            let selection = grid.selection;
            grid.choose(grid.sheet, grid.row, grid.col, ws, revision);
            grid.selection = selection;
        }
        let waiting = grid.pending.is_some() || grid.confirmed.is_some();
        if grid.grid_focused && !grid.has_edits() && !waiting && !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            grid.clip = None;
            // 서식 복사 (X5-G): Esc turns the painter off, sticky or not.
            grid.x5g.painter = None;
        }
        let mut commit = false;
        let mut next = None;
        let mut next_selection = None;
        let mut handled_keyboard = false;
        let mut requested_grid_focus = false;
        let mut clear_contents = false;
        let mut clipboard_command = None;
        // 서식 복사 target (a clicked cell or a dropped range) and the split that a dropped split bar makes.
        let mut paint_target: Option<((u32, u32), (u32, u32))> = None;
        let mut split_edit: Option<designllm_contracts::OfficeEdit> = None;
        // 보기 > 수식 입력줄 hides the formula row (UI only). A hidden row cannot hold focus.
        if grid.x5g.formula_bar_hidden {
            grid.editing = false;
        } else {
        ui.horizontal(|ui| {
            let response = ui.add_enabled(
                !grid.has_edits() && !waiting,
                egui::TextEdit::singleline(&mut grid.address).desired_width(72.0),
            );
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Some((r, c)) = parse_address(&grid.address) {
                    next = Some((grid.sheet, r, c));
                    grid.jump = true;
                } else {
                    grid.address = format!("{}{}", column_name(grid.col), grid.row);
                }
            }
            let response = ui.add_enabled(
                !waiting,
                egui::TextEdit::singleline(&mut grid.input).id_salt(("formula-bar", &id)).desired_width(
                    (ui.available_width() - 2.0 * theme::ICON_BUTTON - 3.0 * ui.spacing().item_spacing.x - 8.0)
                        .max(50.0),
                ),
            );
            grid.editing = response.has_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                match grid.formula_cursor_set.take() {
                    Some(caret) => {
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(caret))));
                        state.store(ui.ctx(), response.id);
                    }
                    None => {
                        if let Some(range) = state.cursor.char_range() {
                            let (primary, secondary) = (range.primary.index, range.secondary.index);
                            grid.formula_cursor = Some((primary.min(secondary), primary.max(secondary)));
                        }
                    }
                }
            }
            if grid.focus {
                response.request_focus();
                grid.focus = false;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Tab)) {
                let forward = !ui.input(|i| i.modifiers.shift);
                let step =
                    |n: u32, limit| if forward { n.saturating_add(1).min(limit) } else { n.saturating_sub(1).max(1) };
                next = Some(if ui.input(|i| i.key_pressed(Key::Tab)) {
                    (grid.sheet, grid.row, step(grid.col, MAX_COL))
                } else {
                    (grid.sheet, step(grid.row, MAX_ROW), grid.col)
                });
                grid.focus_cell = true;
                commit = true;
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) && !waiting {
                grid.choose(grid.sheet, grid.row, grid.col, ws, revision);
            }
            if ui
                .add_enabled_ui(grid.has_edits() && !waiting, |ui| widgets::icon_button(ui, p, "check", "적용", false))
                .inner
                .clicked()
            {
                commit = true;
            }
            if ui
                .add_enabled_ui(grid.has_edits() && !waiting, |ui| widgets::icon_button(ui, p, "close", "취소", false))
                .inner
                .clicked()
            {
                grid.choose(grid.sheet, grid.row, grid.col, ws, revision);
            }
        });
        }
        if grid.has_edits() { grid.clip = None; }
        let merges: Vec<_> = ws.merges.iter().filter_map(|s| merge_range(s)).collect();
        let mut occupied = std::collections::BTreeMap::<u32, Vec<u32>>::new();
        for (address, cell) in &ws.cells {
            if (!cell.input.is_empty() || !cell.display.is_empty()) && cell.value_kind.as_deref() != Some("empty") {
                if let Some((r, c)) = parse_address(address) { occupied.entry(r).or_default().push(c); }
            }
        }
        for columns in occupied.values_mut() { columns.sort_unstable(); }
        let merge_rows = merges.iter().map(|v| v.1.0).max().unwrap_or(0);
        let merge_cols = merges.iter().map(|v| v.1.1).max().unwrap_or(0);
        let endpoint = grid.selection.map_or((grid.row, grid.col), |v| v.1);
        let rows = ws.rows.max(grid.row).max(endpoint.0).max(merge_rows).saturating_add(30).clamp(100, MAX_ROW);
        let cols = ws.columns.max(grid.col).max(endpoint.1).max(merge_cols).saturating_add(6).clamp(26, MAX_COL);
        let family = ws.normal_font_family.as_deref().unwrap_or("Calibri");
        let fallback_mdw = if matches!(family.to_ascii_lowercase().as_str(), "맑은 고딕" | "malgun gothic") { 8.0 } else { 7.0 } * ws.normal_font_size.unwrap_or(11.0) / 11.0;
        let normal_font = workbook_font(ui, &mut grid.requested_fonts, family, false, false, row_pixels(ws.normal_font_size.unwrap_or(11.0)));
        let mdw = if matches!(&normal_font.family, egui::FontFamily::Name(name) if name.starts_with("workbook:")) {
            ('0'..='9').map(|digit| ui.painter().layout_no_wrap(digit.to_string(), normal_font.clone(), Color32::BLACK).size().x).fold(0.0_f32, f32::max).round() as f64
        } else { fallback_mdw };
        // 보기 > 확대/축소: the sheet's zoom scale (percent) multiplies the app zoom.
        let zoom = zoom * ws.zoom_scale.map_or(1.0, |scale| scale as f32 / 100.0);
        let (mut x_axis, mut y_axis) = axes(ws, mdw.max(1.0));
        x_axis.scale(zoom);
        y_axis.scale(zoom);
        // 보기 > 머리글 off: the header bands are removed, so the cells start at the sheet's corner.
        let headings = ws.show_headers;
        grid.x5g.viewport_width = ui.available_width();
        let (gutter, row_header) = if headings { (GUTTER * zoom, ROW * zoom) } else { (0.0, 0.0) };
        let frozen_cols = ws.frozen_panes.as_ref().map_or(0, |v| (v.x_split as u32).min(cols));
        let frozen_rows = ws.frozen_panes.as_ref().map_or(0, |v| (v.y_split as u32).min(rows));
        let window_origin = ws.frozen_panes.as_ref().and_then(|p| p.view_top_left_cell.as_deref()).and_then(parse_address).unwrap_or((1, 1));
        let band = Band::new(&x_axis, &y_axis, (window_origin.0.clamp(1, rows.max(1)), frozen_rows), (window_origin.1.clamp(1, cols.max(1)), frozen_cols));
        let layout = split::Layout::of(if ws.frozen_panes.is_some() { None } else { ws.split_panes.as_ref() }, zoom);
        let split_on = layout.is_split();
        // The grid area, which the split panes divide. The top-left pane starts after the headings.
        let area = ui.available_rect_before_wrap();
        // 서식 복사 armed: the pointer over the grid is a crosshair (an approximation of Excel's brush pointer).
        if grid.x5g.painter.is_some() && ui.rect_contains_pointer(area) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let panes = if split_on { layout.panes(area, gutter, row_header) } else { vec![split::Pane { row: 0, col: 0, rect: area }] };
        grid.x5g.split.zoom = zoom;
        grid.x5g.split.mdw = mdw;
        if !split_on {
            grid.x5g.split.sheet = None;
        } else if grid.x5g.split.sheet != Some(grid.sheet) {
            // A split opens at the offsets the file holds: the first cell of the top-left pane and of the bottom-right pane.
            let top_left = ws.split_panes.as_ref().and_then(|s| s.view_top_left_cell.as_deref()).and_then(parse_address).unwrap_or((1, 1));
            let bottom_right = ws.split_panes.as_ref().and_then(|s| s.top_left_cell.as_deref()).and_then(parse_address).unwrap_or(top_left);
            let split = &mut grid.x5g.split;
            split.y = [y_axis.offset(top_left.0), y_axis.offset(bottom_right.0)];
            split.x = [x_axis.offset(top_left.1), x_axis.offset(bottom_right.1)];
            split.active = (0, 0);
            split.sheet = Some(grid.sheet);
            split.dirty = false;
        }
        if split_on {
            if std::mem::take(&mut grid.scroll_override) {
                grid.x5g.split.x[grid.x5g.split.active.1] = grid.scroll_x;
                grid.x5g.split.touch();
            }
            if std::mem::take(&mut grid.jump) {
                let (row, col) = if std::mem::take(&mut grid.live_jump) { (grid.row, grid.col) }
                    else { grid.selection.map_or((grid.row, grid.col), |v| v.1) };
                let (row_band, col_band) = grid.x5g.split.active;
                let visible_h = panes.iter().find(|p| p.row == row_band).map_or(area.height(), |p| p.rect.height()) - if headings && row_band == 0 { ROW * zoom } else { 0.0 };
                let visible_w = panes.iter().find(|p| p.col == col_band).map_or(area.width(), |p| p.rect.width()) - if headings && col_band == 0 { GUTTER * zoom } else { 0.0 };
                split::follow(&y_axis, &mut grid.x5g.split.y[row_band], visible_h, row.clamp(1, rows));
                split::follow(&x_axis, &mut grid.x5g.split.x[col_band], visible_w, col.clamp(1, cols));
                grid.x5g.split.touch();
            }
            // The bottom and right bands do not scroll above the split edge.
            if layout.y > 0.0 {
                let edge = y_axis.offset(y_axis.at(grid.x5g.split.y[0] + layout.y, rows));
                grid.x5g.split.y[1] = grid.x5g.split.y[1].max(edge);
            }
            if layout.x > 0.0 {
                let edge = x_axis.offset(x_axis.at(grid.x5g.split.x[0] + layout.x, cols));
                grid.x5g.split.x[1] = grid.x5g.split.x[1].max(edge);
            }
        }
        let mut filter_command: Option<(&'static str, serde_json::Value)> = None;
        let mut fill_command: Option<Operation> = None;
        let mut draw_pane = |ui: &mut Ui, grid: &mut GridState, pane: split::Pane| {
            // A pane shows the headings of its band: the top band the column headings, the left band the row headings.
            let (col_headings, row_headings) = if split_on { pane.headings() } else { (true, true) };
            let (headings_col, headings_row) = (headings && col_headings, headings && row_headings);
            let (gutter, row_header) = (if headings_row { GUTTER * zoom } else { 0.0 }, if headings_col { ROW * zoom } else { 0.0 });
            let pane_id = if split_on { format!("{id}#{}", pane.key()) } else { id.clone() };
            let mut scroll = egui::ScrollArea::both().id_salt(("worksheet", &id, grid.sheet, pane.key())).auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if split_on {
                scroll = scroll.scroll_offset(egui::vec2(grid.x5g.split.x[pane.col], grid.x5g.split.y[pane.row]));
            } else {
                if std::mem::take(&mut grid.scroll_override) { scroll = scroll.horizontal_scroll_offset(grid.scroll_x); }
                if std::mem::take(&mut grid.jump) {
                    let (row, col) = if std::mem::take(&mut grid.live_jump) { (grid.row, grid.col) }
                        else { grid.selection.map_or((grid.row, grid.col), |v| v.1) };
                    scroll = scroll.scroll_offset(egui::vec2(
                        band.scroll_to(&x_axis, col.saturating_sub(1), band.scroll_col()),
                        band.scroll_to(&y_axis, row.saturating_sub(1), band.scroll_row()),
                    ));
                } else if first_open {
                    // The scrolling pane opens at its own top-left cell; without one, right after the band (or at the window origin).
                    let opened = ws.frozen_panes.as_ref().and_then(|p| p.top_left_cell.as_deref()).and_then(parse_address);
                    let (r, c) = opened.unwrap_or((if band.rows > 0 { band.scroll_row() } else { window_origin.0 }, if band.cols > 0 { band.scroll_col() } else { window_origin.1 }));
                    grid.open_scroll = Some((band.scroll_to(&x_axis, c, band.scroll_col()), band.scroll_to(&y_axis, r, band.scroll_row())));
                    grid.open_scroll_armed = false;
                }
                if let Some((x, y)) = grid.open_scroll.take() {
                    if grid.open_scroll_armed {
                        scroll = scroll.scroll_offset(egui::vec2(x, y));
                    } else {
                        grid.open_scroll = Some((x, y));
                        grid.open_scroll_armed = true;
                        ui.ctx().request_repaint();
                    }
                }
            }
            scroll.show_viewport(ui, |ui, viewport| {
            let origin = ui.min_rect().min;
            ui.set_min_size(egui::vec2(gutter + band.x(&x_axis, cols + 1), row_header + band.y(&y_axis, rows + 1)));
            let first_row = y_axis.at((viewport.top() - row_header + y_axis.offset(band.scroll_row())).max(0.0), rows).max(band.scroll_row()).min(rows);
            let last_row = y_axis.at((viewport.bottom() - row_header + band.base_y).max(0.0), rows);
            let first_col = x_axis.at((viewport.left() - gutter + x_axis.offset(band.scroll_col())).max(0.0), cols).max(band.scroll_col()).min(cols);
            let last_col = x_axis.at((viewport.right() - gutter + band.base_x).max(0.0), cols);
            let mut visible_rows: Vec<u32> = (band.row..(band.row + band.rows).min(rows + 1)).chain(first_row..=last_row).filter(|&r| y_axis.size(r) > 0.0).collect();
            let mut visible_cols: Vec<u32> = (band.col..(band.col + band.cols).min(cols + 1)).chain(first_col..=last_col).filter(|&c| x_axis.size(c) > 0.0).collect();
            let mut visible_merges = Vec::new();
            for &((r, c), (end_r, end_c)) in &merges {
                if visible_rows.iter().any(|&n| (r..=end_r).contains(&n)) && visible_cols.iter().any(|&n| (c..=end_c).contains(&n)) {
                    visible_rows.push(r);
                    visible_cols.push(c);
                    visible_merges.push(((r, c), (end_r, end_c)));
                }
            }
            visible_rows.sort_unstable(); visible_rows.dedup();
            visible_cols.sort_unstable(); visible_cols.dedup();
            let line = Stroke::new(theme::hairline(ui.ctx()), p.line);
            let painter = ui.painter().clone();
            let mut pane_active: Option<Rect> = None;
            let mut text_paints = Vec::new();
            for &c in visible_cols.iter().filter(|_| headings_col) {
                let x = origin.x + gutter + band.x(&x_axis, c) + if band.pins_col(c) { viewport.left() } else { 0.0 };
                let clip = if band.pins_col(c) { ui.clip_rect() } else { ui.clip_rect().intersect(Rect::from_min_max(Pos2::new(origin.x + viewport.left() + gutter + band.width, ui.clip_rect().top()), ui.clip_rect().max)) };
                let painter = painter.with_clip_rect(clip);
                let rect = Rect::from_min_size(Pos2::new(x, origin.y + viewport.top()), egui::vec2(x_axis.size(c), row_header));
                painter.rect_filled(rect, 0.0, p.surface_2);
                painter.rect_stroke(rect, 0.0, line, StrokeKind::Inside);
                painter.text(rect.center(), Align2::CENTER_CENTER, column_name(c), theme::display_font(false, 12.0 * zoom), p.ink_2);
                if ui.interact(rect.intersect(clip), ui.make_persistent_id((&pane_id, grid.sheet, "column", c)), Sense::click()).clicked() && !waiting && !grid.has_edits() {
                    next = Some((grid.sheet, 1, c));
                    next_selection = Some(((1, c), (MAX_ROW, c)));
                    grid.focus_cell = true;
                }
            }
            for &r in &visible_rows {
                let y = origin.y + row_header + band.y(&y_axis, r) + if band.pins_row(r) { viewport.top() } else { 0.0 };
                let clip = if band.pins_row(r) { ui.clip_rect() } else { ui.clip_rect().intersect(Rect::from_min_max(Pos2::new(ui.clip_rect().left(), origin.y + viewport.top() + row_header + band.height), ui.clip_rect().max)) };
                let row_painter = painter.with_clip_rect(clip);
                if headings_row {
                    let header = Rect::from_min_size(Pos2::new(origin.x + viewport.left(), y), egui::vec2(gutter, y_axis.size(r)));
                    row_painter.rect_filled(header, 0.0, p.surface_2);
                    row_painter.rect_stroke(header, 0.0, line, StrokeKind::Inside);
                    row_painter.text(header.center(), Align2::CENTER_CENTER, r.to_string(), theme::display_font(false, 12.0 * zoom), p.ink_2);
                    if ui.interact(header.intersect(clip), ui.make_persistent_id((&pane_id, grid.sheet, "row", r)), Sense::click()).clicked() && !waiting && !grid.has_edits() {
                        next = Some((grid.sheet, r, 1));
                        next_selection = Some(((r, 1), (r, MAX_COL)));
                        grid.focus_cell = true;
                    }
                }
                for &c in &visible_cols {
                    let merged = visible_merges.iter().find(|&&((r0,c0),(r1,c1))| (r0..=r1).contains(&r) && (c0..=c1).contains(&c));
                    let (pane_r, pane_c) = (r, c);
                    if let Some(&((r0, c0), (r1, c1))) = merged {
                        let first_r = visible_rows.iter().copied().find(|&n| (r0..=r1).contains(&n) && band.pins_row(n) == band.pins_row(r));
                        let first_c = visible_cols.iter().copied().find(|&n| (c0..=c1).contains(&n) && band.pins_col(n) == band.pins_col(c));
                        if first_r != Some(r) || first_c != Some(c) { continue; }
                    }
                    let (r, c) = merged.map_or((r, c), |v| v.0);
                    let (end_r, end_c) = merged.map_or((r, c), |v| v.1);
                    let x = origin.x + gutter + band.x(&x_axis, c) + if band.pins_col(pane_c) { viewport.left() } else { 0.0 };
                    let y = origin.y + row_header + band.y(&y_axis, r) + if band.pins_row(pane_r) { viewport.top() } else { 0.0 };
                    let rect = Rect::from_min_size(
                        Pos2::new(x, y),
                        egui::vec2(x_axis.offset(end_c + 1) - x_axis.offset(c), y_axis.offset(end_r + 1) - y_axis.offset(r)),
                    );
                    let min_x = origin.x + viewport.left() + gutter + if band.pins_col(pane_c) { 0.0 } else { band.width };
                    let min_y = origin.y + viewport.top() + row_header + if band.pins_row(pane_r) { 0.0 } else { band.height };
                    let max_x = if band.pins_col(pane_c) { min_x + band.width } else { ui.clip_rect().right() };
                    let max_y = if band.pins_row(pane_r) { min_y + band.height } else { ui.clip_rect().bottom() };
                    let clip = ui.clip_rect().intersect(Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x.max(min_x), max_y.max(min_y))));
                    if !rect.intersects(clip) { continue; }
                    let painter = ui.painter().with_clip_rect(clip);
                    let addr = format!("{}{r}", column_name(c));
                    let cell = ws.cells.get(&addr);
                    let selected = grid.row == r && grid.col == c;
                    let (start, end) = grid.selection_bounds();
                    let in_selection = r <= end.0 && end_r >= start.0 && c <= end.1 && end_c >= start.1;
                    let fill =
                        cell.and_then(|v| v.fill.as_deref()).and_then(widgets::parse_hex).unwrap_or(Color32::WHITE);
                    let cf = cf_overrides.get(&(r, c));
                    let fill = cf.and_then(conditional::cf_fill).unwrap_or(fill);
                    painter.rect_filled(rect, 0.0, fill);
                    if let Some(bar) = cf.and_then(|o| o.data_bar.as_ref()) {
                        conditional::paint_data_bar(&painter, rect, bar);
                    }
                    if let Some(icon) = cf.and_then(|o| o.icon.as_ref()) {
                        conditional::paint_icon(&painter, Pos2::new(rect.left() + 8.0, rect.center().y), icon);
                    }
                    if in_selection && !selected {
                        painter.rect_filled(rect, 0.0, p.accent.gamma_multiply(0.16));
                    }
                    // 보기 > 눈금선 off: only the selected cell keeps an outline.
                    if selected || ws.show_grid_lines {
                        painter.rect_stroke(
                            rect,
                            0.0,
                            if selected { Stroke::new(2.0, p.accent) } else { line },
                            StrokeKind::Inside,
                        );
                    }
                    // 수식 표시 paints a formula cell's formula; every other cell keeps the text it displays.
                    let formula = grid.show_formulas.then(|| cell.filter(|v| v.input.starts_with('=')).map(|v| v.input.as_str())).flatten();
                    let mut label = formula.unwrap_or_else(|| cell.map_or("", |v| v.display.as_str())).to_owned();
                    let color =
                        cell.and_then(|v| v.color.as_deref()).and_then(widgets::parse_hex).unwrap_or(Color32::BLACK);
                    let color = cf.and_then(|o| o.font_color.as_deref()).and_then(widgets::parse_hex).unwrap_or(color);
                    if let Some(cell) = cell {
                        for (side, a, b) in [("top", rect.left_top(), rect.right_top()), ("bottom", rect.left_bottom(), rect.right_bottom()), ("left", rect.left_top(), rect.left_bottom()), ("right", rect.right_top(), rect.right_bottom())] {
                            if let Some(border) = cell.border.get(side).filter(|v| !v.is_null()) {
                                let color = border.get("color").and_then(Value::as_str).and_then(widgets::parse_hex).unwrap_or(Color32::BLACK);
                                let style = border.get("style").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                                paint_border(&painter, a, b, &style, color);
                            }
                        }
                    }
                    let size = cell.map_or(13.0, |v| if v.font_size > 0.0 { row_pixels(v.font_size) } else { 13.0 });
                    let size = size * zoom;
                    let font = cell.map_or_else(|| theme::display_font(false, size), |cell| workbook_font(ui, &mut grid.requested_fonts, &cell.font_family, cf.and_then(|o| o.bold).unwrap_or(cell.bold), cf.and_then(|o| o.italic).unwrap_or(cell.italic), size));
                    let actual_face = matches!(&font.family, egui::FontFamily::Name(name) if name.starts_with("workbook:") && !name.ends_with(":true"));
                    let content = rect.shrink2(egui::vec2(6.0, 2.0));
                    let content = if cf.is_some_and(|o| o.icon.is_some()) { Rect::from_min_max(Pos2::new(content.left() + 14.0, content.top()), content.max) } else { content };
                    if formula.is_none() && cell.is_some_and(|v| matches!(v.value_kind.as_deref(), Some("number" | "date"))) && ui.painter().layout_no_wrap(label.clone(), font.clone(), color).size().x > content.width() {
                        let hash_width = ui.painter().layout_no_wrap("#".to_owned(), font.clone(), color).size().x.max(1.0);
                        label = "#".repeat((content.width().max(0.0) / hash_width).floor() as usize);
                    }
                    if cell.is_some_and(|v| v.align.eq_ignore_ascii_case("fill")) && !label.is_empty() {
                        let width = ui.painter().layout_no_wrap(label.clone(), font.clone(), color).size().x.max(1.0);
                        label = label.repeat((content.width().max(0.0) / width).ceil().max(1.0) as usize);
                    }
                    let mut text = RichText::new(label).font(font).color(color);
                    if !actual_face && cf.and_then(|o| o.italic).unwrap_or(cell.is_some_and(|v| v.italic)) {
                        text = text.italics();
                    }
                    if cell.is_some_and(|v| v.underline || v.underline_kind.as_deref().is_some_and(|k| k != "none")) { text = text.underline(); }
                    if cf.and_then(|o| o.strikethrough).unwrap_or(cell.is_some_and(|v| v.strikethrough)) { text = text.strikethrough(); }
                    // A formula shown as text is left-aligned, as Excel does in 수식 표시.
                    let horizontal = if formula.is_some() { egui::Align::Min } else { cell.map_or(egui::Align::Min, |v| horizontal_alignment(&v.align, v.value_kind.as_deref())) };
                    let vertical = match cell.map(|v| v.vertical_align.as_str()) { Some("top") => egui::Align::Min, Some("center") | Some("middle") => egui::Align::Center, _ => egui::Align::Max };
                    let justify = cell.is_some_and(|v| v.align.eq_ignore_ascii_case("justify"));
                    let wrap = cell.is_some_and(|v| v.wrap) || justify;
                    let galley = if justify {
                        let mut job = (*egui::WidgetText::from(text).into_layout_job(ui.style(), egui::TextStyle::Body.into(), egui::Align::Min)).clone();
                        job.justify = true;
                        job.wrap.max_width = content.width();
                        ui.fonts_mut(|fonts| fonts.layout_job(job))
                    } else {
                        egui::WidgetText::from(text).into_galley(ui, Some(if wrap { egui::TextWrapMode::Wrap } else { egui::TextWrapMode::Extend }), content.width(), egui::TextStyle::Body)
                    };
                    let position = Pos2::new(match horizontal { egui::Align::Min => content.left(), egui::Align::Center => content.center().x - galley.size().x / 2.0, egui::Align::Max => content.right() - galley.size().x }, match vertical { egui::Align::Min => content.top(), egui::Align::Center => content.center().y - galley.size().y / 2.0, egui::Align::Max => content.bottom() - galley.size().y });
                    let mut text_clip = egui::Rect::from_min_max(egui::pos2(content.left(), rect.top()), egui::pos2(content.right(), rect.bottom()));
                    if merged.is_none() && !wrap && (formula.is_some() || cell.is_some_and(|v| v.value_kind.as_deref() == Some("text"))) {
                        let (mut left, mut right) = spill_columns(c, occupied.get(&r).map_or(&[], Vec::as_slice), horizontal, cols);
                        for &((r0, c0), (r1, c1)) in &merges {
                            if (r0..=r1).contains(&r) {
                                if c1 < c { left = left.max(c1 + 1); }
                                if c0 > c { right = right.min(c0 - 1); }
                            }
                        }
                        let shift = if band.pins_col(pane_c) { viewport.left() } else { 0.0 };
                        text_clip.min.x = origin.x + gutter + x_axis.offset(left) + shift;
                        text_clip.max.x = origin.x + gutter + x_axis.offset(right + 1) + shift;
                    }
                    let double_underline = cell.is_some_and(|v| matches!(v.underline_kind.as_deref(), Some("double" | "doubleAccounting")));
                    text_paints.push((clip.intersect(text_clip), position, galley, color, double_underline));
                    if let Some((start, end)) = grid.clip.as_ref().filter(|clip| clip.marquee && clip.sheet == grid.sheet).and_then(|clip| merge_range(&clip.range)) {
                        if r == start.0 && (start.1..=end.1).contains(&c) { paint_border(&painter, rect.left_top(), rect.right_top(), "dashed", p.accent); }
                        if end_r == end.0 && (start.1..=end.1).contains(&c) { paint_border(&painter, rect.left_bottom(), rect.right_bottom(), "dashed", p.accent); }
                        if c == start.1 && (start.0..=end.0).contains(&r) { paint_border(&painter, rect.left_top(), rect.left_bottom(), "dashed", p.accent); }
                        if end_c == end.1 && (start.0..=end.0).contains(&r) { paint_border(&painter, rect.right_top(), rect.right_bottom(), "dashed", p.accent); }
                    }
                    if selected {
                        selected_rect = Some(rect);
                        pane_active = Some(rect);
                        if let Some(v) = sheets.get(grid.sheet).and_then(|ws| validation::validation_at(ws, r, c)) {
                            if matches!(v.rule.kind, designllm_contracts::WorkbookValidationKind::List { .. }) && v.rule.in_cell_dropdown {
                                validation::paint_list_arrow(&painter, rect);
                            }
                        }
                    }
                    if grid.show_invalid {
                        if let (Some(cell), Some(v)) = (cell, sheets.get(grid.sheet).and_then(|sheet| validation::validation_at(sheet, r, c))) {
                            if validation::breaks_rule(&v.rule, cell) {
                                validation::paint_invalid_circle(&painter, rect);
                            }
                        }
                    }
                    if error_flags.get(&(r, c)).is_some_and(|rules| *rules != 0) {
                        error_check::paint_triangle(&painter, rect, error_check::indicator_colour());
                    }
                    let response = ui.interact(rect.intersect(clip), ui.make_persistent_id((&pane_id, grid.sheet, r, c, band.pins_row(pane_r), band.pins_col(pane_c))), Sense::click_and_drag());
                    for (sheet, (first, last), progress, _label) in flashes.iter().filter(|(s, (first,last), _, _)| {
                        *s == grid.sheet && r <= last.0 && end_r >= first.0 && c <= last.1 && end_c >= first.1
                    }) {
                        let overlay = painter.with_clip_rect(clip);
                        self.live.cell_rects.borrow_mut().entry((*sheet, (*first, *last))).and_modify(|r| *r = r.union(rect)).or_insert(rect);
                        overlay.rect_filled(rect, 0, p.accent.gamma_multiply(0.25 * (1. - progress)));
                        let line = Stroke::new(2., p.accent.gamma_multiply(1. - progress));
                        if r <= first.0 { overlay.line_segment([rect.left_top(), rect.right_top()], line); }
                        if end_r >= last.0 { overlay.line_segment([rect.left_bottom(), rect.right_bottom()], line); }
                        if c <= first.1 { overlay.line_segment([rect.left_top(), rect.left_bottom()], line); }
                        if end_c >= last.1 { overlay.line_segment([rect.right_top(), rect.right_bottom()], line); }
                    }
                    if grid.keyboard_cell() == (r, c) && std::mem::take(&mut grid.focus_cell) {
                        response.request_focus();
                        requested_grid_focus = true;
                    }
                    if response.clicked() && !waiting {
                        grid.charts.deselect();
                        if split_on { grid.x5g.split.active = (pane.row, pane.col); }
                        if grid.x5g.painter.is_some() {
                            paint_target = Some(((r, c), (r, c)));
                        }
                        requested_grid_focus = true;
                        if ui.input(|i| i.modifiers.shift) && !grid.has_edits() {
                            let anchor = grid.selection.map_or((grid.row, grid.col), |v| v.0);
                            grid.selection = Some((anchor, (r, c)));
                            response.request_focus();
                        } else {
                            next = Some((grid.sheet, r, c));
                            response.request_focus();
                        }
                    }
                    if response.drag_started() && !waiting && !grid.has_edits() {
                        if split_on { grid.x5g.split.active = (pane.row, pane.col); }
                        requested_grid_focus = true;
                        next = Some((grid.sheet, r, c));
                        next_selection = Some(((r, c), (r, c)));
                        grid.dragging = true;
                        response.request_focus();
                    }
                    if grid.dragging && !waiting && ui.input(|i| i.pointer.primary_down() && i.pointer.interact_pos().is_some_and(|pos| rect.intersect(clip).contains(pos))) {
                        let anchor = next_selection.or(grid.selection).map_or((grid.row, grid.col), |v| v.0);
                        next_selection = Some((anchor, (r, c)));
                    }
                    if grid.fill.is_some() && !waiting && ui.input(|i| i.pointer.primary_down() && i.pointer.interact_pos().is_some_and(|pos| rect.intersect(clip).contains(pos))) {
                        if let Some(drag) = grid.fill.as_mut() { drag.hover = Some((r, c)); }
                    }
                    if !handled_keyboard && response.has_focus() && !waiting && !grid.has_edits() {
                        handled_keyboard = true;
                        clear_contents = ui.input(|i| i.key_pressed(Key::Delete)) && grid.charts.selected.is_none();
                        clipboard_command = ui.input(|i| {
                            if i.key_pressed(Key::Escape) { Some("escape") }
                            else if (i.modifiers.command && i.key_pressed(Key::C)) || i.events.iter().any(|e| matches!(e, egui::Event::Copy)) { Some("workbook.copy") }
                            else if (i.modifiers.command && i.key_pressed(Key::X)) || i.events.iter().any(|e| matches!(e, egui::Event::Cut)) { Some("workbook.cut") }
                            else if (i.modifiers.command && i.key_pressed(Key::V)) || i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))) { Some("workbook.paste") }
                            else { None }
                        });
                        let (r, c) = grid.keyboard_cell();
                        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::A)) {
                            grid.selection = Some(((1, 1), (MAX_ROW, MAX_COL)));
                            grid.focus_cell = true;
                        }
                        let key = ui.input(|i| {
                            [Key::ArrowDown, Key::ArrowUp, Key::ArrowRight, Key::ArrowLeft]
                                .into_iter()
                                .find(|k| i.key_pressed(*k))
                        });
                        if let Some(key) = key {
                            let extending = ui.input(|i| i.modifiers.shift);
                            let (r, c) = if extending { grid.selection.map_or((r, c), |v| v.1) } else { (r, c) };
                            let dest = match key {
                                Key::ArrowDown => (grid.sheet, (r + 1).min(MAX_ROW), c),
                                Key::ArrowUp => (grid.sheet, r.saturating_sub(1).max(1), c),
                                Key::ArrowRight => (grid.sheet, r, (c + 1).min(MAX_COL)),
                                _ => (grid.sheet, r, c.saturating_sub(1).max(1)),
                            };
                            if extending {
                                let anchor = grid.selection.map_or((grid.row, grid.col), |v| v.0);
                                grid.selection = Some((anchor, (dest.1, dest.2)));
                                grid.focus_cell = true;
                            } else {
                                next = Some(dest);
                                grid.focus_cell = true;
                            }
                            if dest.1 < first_row || dest.1 >= last_row || dest.2 < first_col || dest.2 >= last_col {
                                grid.jump = true;
                            }
                        }
                        let typed = ui.input(|i| {
                            i.events
                                .iter()
                                .filter_map(|e| match e {
                                    egui::Event::Text(t) | egui::Event::Paste(t) => Some(t.as_str()),
                                    _ => None,
                                })
                                .collect::<String>()
                        });
                        if !typed.is_empty() && clipboard_command.is_none() {
                            grid.input = typed;
                            grid.focus = true;
                        }
                        if ui.input(|i| i.key_pressed(Key::Enter)) {
                            grid.focus = true;
                        }
                    }
                    if (response.double_clicked() || response.has_focus() && ui.input(|i| i.key_pressed(Key::F2)))
                        && !waiting
                        && (!grid.has_edits() || selected)
                    {
                        grid.focus = true;
                    }
                }
            }
            // The page-break preview: dashed lines where the printed pages after the first begin (`workbook.page_break_preview`).
            if let Some((row_starts, col_starts)) = &page_breaks {
                let dash = Stroke::new(1.0, p.accent);
                for &r in row_starts {
                    let y = origin.y + row_header + band.y(&y_axis, r) + if band.pins_row(r) { viewport.top() } else { 0.0 };
                    painter.extend(egui::Shape::dashed_line(&[Pos2::new(origin.x + gutter, y), Pos2::new(ui.clip_rect().right(), y)], dash, 6.0, 4.0));
                }
                for &c in col_starts {
                    let x = origin.x + gutter + band.x(&x_axis, c) + if band.pins_col(c) { viewport.left() } else { 0.0 };
                    painter.extend(egui::Shape::dashed_line(&[Pos2::new(x, origin.y + row_header), Pos2::new(x, ui.clip_rect().bottom())], dash, 6.0, 4.0));
                }
            }
            for (clip, position, galley, color, double_underline) in text_paints {
                let painter = painter.with_clip_rect(clip);
                if double_underline {
                    let y = position.y + galley.size().y - 1.0;
                    painter.line_segment([Pos2::new(position.x, y), Pos2::new(position.x + galley.size().x, y)], Stroke::new(1.0, color));
                }
                painter.galley(position, galley, color);
            }
            if grid.trace.arrows_on(grid.sheet).next().is_some() {
                // Arrow ends are cell centres, placed as the cell loop places them (a frozen row or column stays pinned).
                let centre = |(row, col): (u32, u32)| {
                    let x = origin.x + gutter + band.x(&x_axis, col) + if band.pins_col(col) { viewport.left() } else { 0.0 };
                    let y = origin.y + row_header + band.y(&y_axis, row) + if band.pins_row(row) { viewport.top() } else { 0.0 };
                    Pos2::new(x + x_axis.size(col) / 2.0, y + y_axis.size(row) / 2.0)
                };
                let arrows = painter.with_clip_rect(ui.clip_rect().intersect(Rect::from_min_max(Pos2::new(origin.x + gutter, origin.y + row_header), ui.clip_rect().max)));
                for arrow in grid.trace.arrows_on(grid.sheet) {
                    let (from, to) = (centre(arrow.from), centre(arrow.to));
                    arrows.arrow(from, to - from, Stroke::new(1.5, p.accent));
                }
            }
            let divider = Stroke::new(1.5, p.ink_2);
            if let (Some(rect), Some((title, text))) = (selected_rect, validation_input.as_ref()) {
                validation::paint_input_message(ui.ctx(), rect.left_bottom() + egui::vec2(0.0, 2.0), title, text);
            }
            if let Some(active) = pane_active {
                error_check::smart_tag(ui, grid, ws, active, &error_flags);
            }
            if band.cols > 0 {
                let x = origin.x + viewport.left() + gutter + band.width;
                painter.line_segment([Pos2::new(x, origin.y + viewport.top()), Pos2::new(x, origin.y + viewport.bottom())], divider);
            }
            if band.rows > 0 {
                let y = origin.y + viewport.top() + row_header + band.height;
                painter.line_segment([Pos2::new(origin.x + viewport.left(), y), Pos2::new(origin.x + viewport.right(), y)], divider);
            }
            if !split_on || pane.key() == 0 {
            grid.view_origin = (
                if band.rows > 0 { band.row } else { y_axis.at((viewport.top() - row_header).max(0.0), rows) },
                if band.cols > 0 { band.col } else { x_axis.at((viewport.left() - gutter).max(0.0), cols) },
            );
            }
            let funnels = filter::Funnels {
                origin, gutter, row_header, x_axis: &x_axis, y_axis: &y_axis, band, viewport, zoom,
            };
            filter_command = filter::draw_funnels(ui, p, ws, grid, &pane_id, &funnels);
            fill_command = fill::draw_handle(ui, p, ws, grid, &pane_id, &funnels);
            charts::draw_charts(ui, p, ws, grid, revision, &pane_id, &funnels);
            })
        };
        let mut horizontal: Option<(f32, f32)> = None;
        for pane in panes.iter().copied() {
            let before = (grid.x5g.split.x[pane.col], grid.x5g.split.y[pane.row]);
            let output = ui.scope_builder(egui::UiBuilder::new().max_rect(pane.rect), |ui| draw_pane(ui, grid, pane)).inner;
            if split_on {
                let offset = output.state.offset;
                if (offset.x - before.0).abs() > 0.5 {
                    grid.x5g.split.x[pane.col] = offset.x;
                    grid.x5g.split.touch();
                }
                if (offset.y - before.1).abs() > 0.5 {
                    grid.x5g.split.y[pane.row] = offset.y;
                    grid.x5g.split.touch();
                }
                if pane.col == grid.x5g.split.active.1 {
                    horizontal = Some(((output.content_size.x - output.inner_rect.width()).max(0.0), output.inner_rect.width()));
                }
            } else {
                grid.scroll_x = output.state.offset.x;
                grid.scroll_max = (output.content_size.x - output.inner_rect.width()).max(0.0);
                grid.scroll_page = output.inner_rect.width();
            }
            let vertical_max = (output.content_size.y - output.inner_rect.height()).max(0.0);
            if vertical_max > 0.0 && (!split_on || pane.col == 1) {
                let rect = Rect::from_min_max(Pos2::new(output.inner_rect.right() - 14.0, output.inner_rect.top()), output.inner_rect.right_bottom());
                let mut offset = if split_on { grid.x5g.split.y[pane.row] } else { output.state.offset.y };
                ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(2.0, p.ink_2));
                if ui.put(rect, egui::Slider::new(&mut offset, vertical_max..=0.0).vertical().show_value(false)).changed() {
                    if split_on {
                        grid.x5g.split.y[pane.row] = offset;
                        grid.x5g.split.touch();
                    } else {
                        let mut state = output.state;
                        state.offset.y = offset;
                        state.store(ui.ctx(), output.id);
                    }
                }
            }
        }
        if let (true, Some((max, page))) = (split_on, horizontal) {
            grid.scroll_x = grid.x5g.split.x[grid.x5g.split.active.1];
            grid.scroll_max = max;
            grid.scroll_page = page;
        }
        if split_on {
            // 보기 > 나누기: the split bars. A dragged bar moves the split to the boundary it is dropped on, a double-click
            // removes that split, and the offsets are saved once they have been still for a few frames.
            let bar = Stroke::new(2.0, p.ink_2);
            let (top, bottom, left, right) = (area.top(), area.bottom(), area.left(), area.right());
            let (split_x, split_y) = ws.split_panes.as_ref().map_or((0, 0), |s| (s.x_split.round() as u32, s.y_split.round() as u32));
            let (tl_row, tl_col) = (y_axis.at(grid.x5g.split.y[0], rows), x_axis.at(grid.x5g.split.x[0], cols));
            let active = (grid.row, grid.col);
            let mut edit = None;
            if layout.x > 0.0 {
                let x = left + gutter + layout.x;
                ui.painter().line_segment([Pos2::new(x, top), Pos2::new(x, bottom)], bar);
                let grip = Rect::from_min_max(Pos2::new(x - 4.0, top), Pos2::new(x + 4.0, bottom));
                let response = ui.interact(grip, ui.make_persistent_id((&id, grid.sheet, "split-x")), Sense::click_and_drag());
                if response.double_clicked() {
                    let (row, col) = (y_axis.at(grid.x5g.split.y[1], rows), x_axis.at(grid.x5g.split.x[1], cols));
                    edit = Some(split::window_split(0, split_y, (tl_row, tl_col), (row, col), Some(active)));
                } else if let (true, Some(pos)) = (response.drag_stopped(), response.interact_pointer_pos()) {
                    let boundary = split::drop_boundary(&x_axis, tl_col, pos.x - (left + gutter), cols);
                    let new_x = if boundary > tl_col { split::twips(x_axis.offset(boundary) - x_axis.offset(tl_col), zoom) } else { 0 };
                    grid.x5g.split.x[1] = grid.x5g.split.x[1].max(x_axis.offset(boundary));
                    grid.x5g.split.dirty = false;
                    let (row, col) = (y_axis.at(grid.x5g.split.y[1], rows), x_axis.at(grid.x5g.split.x[1], cols));
                    edit = Some(split::window_split(new_x, split_y, (tl_row, tl_col), (row, col), Some(active)));
                }
            }
            if layout.y > 0.0 {
                let y = top + row_header + layout.y;
                ui.painter().line_segment([Pos2::new(left, y), Pos2::new(right, y)], bar);
                let grip = Rect::from_min_max(Pos2::new(left, y - 4.0), Pos2::new(right, y + 4.0));
                let response = ui.interact(grip, ui.make_persistent_id((&id, grid.sheet, "split-y")), Sense::click_and_drag());
                if response.double_clicked() {
                    let (row, col) = (y_axis.at(grid.x5g.split.y[1], rows), x_axis.at(grid.x5g.split.x[1], cols));
                    edit = Some(split::window_split(split_x, 0, (tl_row, tl_col), (row, col), Some(active)));
                } else if let (true, Some(pos)) = (response.drag_stopped(), response.interact_pointer_pos()) {
                    let boundary = split::drop_boundary(&y_axis, tl_row, pos.y - (top + row_header), rows);
                    let new_y = if boundary > tl_row { split::twips(y_axis.offset(boundary) - y_axis.offset(tl_row), zoom) } else { 0 };
                    grid.x5g.split.y[1] = grid.x5g.split.y[1].max(y_axis.offset(boundary));
                    grid.x5g.split.dirty = false;
                    let (row, col) = (y_axis.at(grid.x5g.split.y[1], rows), x_axis.at(grid.x5g.split.x[1], cols));
                    edit = Some(split::window_split(split_x, new_y, (tl_row, tl_col), (row, col), Some(active)));
                }
            }
            if edit.is_none() && grid.x5g.split.dirty {
                grid.x5g.split.quiet += 1;
                if grid.x5g.split.quiet >= 15 {
                    grid.x5g.split.dirty = false;
                    let (row, col) = (y_axis.at(grid.x5g.split.y[1], rows), x_axis.at(grid.x5g.split.x[1], cols));
                    edit = Some(split::window_split(split_x, split_y, (tl_row, tl_col), (row, col), Some(active)));
                } else {
                    ui.ctx().request_repaint();
                }
            }
            if edit.is_some() {
                split_edit = edit;
            }
        }
        if let Some((s, r, c)) = next {
            if grid.has_edits() && (s, r, c) != (grid.sheet, grid.row, grid.col) {
                grid.follow = Some((s, r, c));
                commit = true;
            } else if !grid.has_edits() {
                grid.choose(s, r, c, &sheets[s], revision);
            }
        }
        if let Some(selection) = next_selection {
            grid.selection = Some(selection);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            if grid.dragging {
                grid.focus_cell = true;
            }
            if grid.dragging && grid.x5g.painter.is_some() {
                paint_target = Some(grid.selection_bounds());
            }
            grid.dragging = false;
        }
        grid.grid_focused = handled_keyboard || requested_grid_focus;
        charts::chart_dialog(ui.ctx(), ws, grid);
        if let Some(edit) = split_edit.take() {
            let sheet_no = (grid.sheet + 1).to_string();
            if let Err(message) = self.x5g_send_needed(&sheet_no, vec![edit]) {
                self.set_error(message);
            }
        }
        if let Some(target) = paint_target.take() {
            if let Err(message) = self.paint_apply(target) {
                self.set_error(message);
            }
        }
        if commit {
            self.submit_workbook_edit(&id);
        }
        if let Some(command) = clipboard_command {
            if command == "escape" { self.workbook_grids.get_mut(&id).unwrap().clip = None; } else { self.invoke_ui(command, json!({})); }
            if let Some(text) = self.workbook_grids.get_mut(&id).and_then(|grid| grid.clipboard_text.take()) { ui.ctx().copy_text(text); }
        }
        if clear_contents {
            self.invoke_ui("workbook.clear_contents", json!({}));
        }
        if let Some((command, args)) = filter_command {
            self.invoke_ui(command, args);
        }
        if let Some(operation) = fill_command {
            if let Err(message) = self.change_needed(vec![operation]) {
                self.set_error(message);
            }
        }
        self.chart_flush();
        if save {
            self.save_active();
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// The tab row is the bottom 56 px of the 1280 x 800 test window (34 px tab row above the 22 px status bar). The sidebar
    /// also lists the sheet names, so the tab text is the one below this line.
    const TAB_ROW_TOP: f32 = 800.0 - 56.0;

    #[test]
    fn add_tab_follows_last_tab_and_scrollbar_shares_its_row() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Tab geometry");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.draw(&mut host, 1.0);
        let text = |label: &str| window.shapes.iter().filter_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == label => Some((t.pos, t.galley.size())), _ => None,
        }).collect::<Vec<_>>();
        let (tab, size) = text("Sheet1").into_iter().find(|(p, _)| p.y > TAB_ROW_TOP).unwrap();
        let plus = text("+").into_iter().find(|(p, _)| (p.y - tab.y).abs() < 20.0).unwrap().0;
        assert!(plus.x > tab.x + size.x && plus.x < tab.x + size.x + 40.0);
        assert!(window.shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::LineSegment { points, .. } => points[0].x > plus.x && (points[0].y - tab.y).abs() < 20.0 && (points[0].y - points[1].y).abs() < 1.0 && points[1].x - points[0].x > 50.0,
            _ => false,
        }));
    }

    #[test]
    fn workbook_zoom_uses_ten_percent_steps_and_excel_limits() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Zoom");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.step(&mut host, "view.zoom_in", json!({})).unwrap();
        assert!((window.app.view_ref().zoom - 1.1).abs() < 0.001);
        window.app.view().zoom = 4.0;
        window.step(&mut host, "view.zoom_in", json!({})).unwrap();
        assert!((window.app.view_ref().zoom - 4.0).abs() < 0.001);
        window.app.view().zoom = 0.1;
        window.step(&mut host, "view.zoom_out", json!({})).unwrap();
        assert!((window.app.view_ref().zoom - 0.1).abs() < 0.001);
    }

    #[test]
    fn status_excludes_hidden_rows_and_columns() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Hidden cells");
        host.apply(&id, vec![
            Operation::SetText { node_id: "1!A1".into(), text: "1".into() },
            Operation::SetText { node_id: "1!A2".into(), text: "2".into() },
            Operation::SetText { node_id: "1!B1".into(), text: "100".into() },
            Operation::SetText { node_id: "1!A3".into(), text: "200".into() },
        ], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        if let Some(a) = &mut window.app.artifact {
            if let ArtifactBody::Workbook(sheets) = &mut a.body {
                sheets[0].hidden_rows.insert(3);
                sheets[0].column_widths.push(designllm_contracts::WorkbookColumnWidth { min: 2, max: 2, width: 8.0, hidden: true });
            }
        }
        window.app.workbook_grids.get_mut(&id).unwrap().select_for_test((1, 1), (3, 2));
        window.draw(&mut host, 1.0);
        let labels: Vec<_> = window.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.text()), _ => None }).collect();
        assert!(labels.iter().any(|s| *s == "개수: 2" || *s == "Count: 2"));
        assert!(labels.iter().any(|s| *s == "합계: 3" || *s == "Sum: 3"));
    }

    #[test]
    fn insert_sheet_command_places_context_insert_before_and_plus_after() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Insert position");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.step(&mut host, "workbook.add_sheet", json!({"sheet": 1})).unwrap();
        window.settle(&mut host);
        let ArtifactBody::Workbook(sheets) = &window.app.artifact.as_ref().unwrap().body else { panic!() };
        assert_eq!(sheets[0].name, "Sheet2");
        window.draw(&mut host, 1.0);
        window.step(&mut host, "workbook.add_sheet", json!({})).unwrap();
        window.settle(&mut host);
        let ArtifactBody::Workbook(sheets) = &window.app.artifact.as_ref().unwrap().body else { panic!() };
        assert_eq!(sheets[1].name, "Sheet3");
    }

    #[test]
    fn very_hidden_sheet_cannot_be_unhidden_by_command() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Very hidden");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.step(&mut host, "workbook.add_sheet", json!({})).unwrap();
        window.settle(&mut host);
        if let ArtifactBody::Workbook(sheets) = &mut window.app.artifact.as_mut().unwrap().body {
            sheets[1].visible = false;
            sheets[1].very_hidden = true;
        }
        assert!(window.step(&mut host, "workbook.unhide_sheet", json!({"sheet": 2})).is_err());
    }

    #[test]
    fn invalid_rename_keeps_the_editor_and_focus_loss_commits_its_own_tab() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Rename");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.step(&mut host, "workbook.add_sheet", json!({})).unwrap();
        window.settle(&mut host);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().rename = Some((0, "Bad/Name".into(), true));
        window.draw(&mut host, 1.0);
        window.frame(&mut host, 1.0, vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(window.app.workbook_grids[&id].rename.as_ref().unwrap().1, "Bad/Name");
        window.app.workbook_grids.get_mut(&id).unwrap().rename.as_mut().unwrap().1 = "Renamed".into();
        window.draw(&mut host, 1.0);
        let other = window.shapes.iter().find_map(|s| match &s.shape { egui::epaint::Shape::Text(t) if t.galley.text() == "Sheet2" && t.pos.y > TAB_ROW_TOP => Some(t.pos + t.galley.size() * 0.5), _ => None }).unwrap();
        window.click(&mut host, 1.0, other, false);
        window.draw(&mut host, 1.0);
        window.settle(&mut host);
        let ArtifactBody::Workbook(sheets) = &window.app.artifact.as_ref().unwrap().body else { panic!() };
        assert_eq!(sheets[0].name, "Renamed");
        assert_eq!(sheets[1].name, "Sheet2");
    }

    #[test]
    fn status_counts_text_and_formats_numeric_selection() {
        use super::super::test_support::{Host, Window};
        use designllm_contracts::OfficeEdit;
        let mut host = Host::start();
        let id = host.create("xlsx", "Status");
        host.apply(&id, vec![
            Operation::SetText { node_id: "1!A1".into(), text: "0.2".into() },
            Operation::SetText { node_id: "1!A2".into(), text: "0.4".into() },
            Operation::SetText { node_id: "1!A3".into(), text: "text".into() },
            Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::CellFormat { range: "A1".into(), number_format: Some("0%".into()), wrap_text: None } },
        ], [Intent::Content, Intent::Design].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().select_for_test((1, 1), (3, 1));
        window.draw(&mut host, 1.0);
        let labels: Vec<_> = window.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.text()), _ => None }).collect();
        assert!(labels.iter().any(|s| *s == "개수: 3" || *s == "Count: 3"));
        assert!(labels.iter().any(|s| *s == "평균: 30%" || *s == "Average: 30%"));
        assert!(labels.iter().any(|s| *s == "합계: 60%" || *s == "Sum: 60%"));
    }

    #[test]
    fn status_shows_only_count_for_text_cells() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Status text");
        host.apply(&id, vec![Operation::SetText { node_id: "1!A1".into(), text: "one".into() }, Operation::SetText { node_id: "1!A2".into(), text: "two".into() }], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().select_for_test((1, 1), (2, 1));
        window.draw(&mut host, 1.0);
        let labels: Vec<_> = window.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.text()), _ => None }).collect();
        assert!(labels.iter().any(|s| *s == "개수: 2" || *s == "Count: 2"));
        assert!(!labels.iter().any(|s| s.starts_with("평균:") || s.starts_with("Average:") || s.starts_with("합계:") || s.starts_with("Sum:")));
    }

    #[test]
    fn underlined_cell_text_is_not_clipped_at_the_bottom() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Underline");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.invoke_ui("text.set", json!({"node_id":"1!A1", "text":"Cherry"}));
        window.settle(&mut host);
        window.draw(&mut host, 1.0);
        window.app.invoke_ui("workbook.underline", json!({}));
        window.settle(&mut host);
        window.draw(&mut host, 1.0);
        let (clip, text) = window.shapes.iter().find_map(|shape| match &shape.shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == "Cherry" && text.galley.job.sections.iter().any(|s| s.format.underline != Stroke::NONE) => Some((shape.clip_rect, text)),
            _ => None,
        }).expect("underlined cell text");
        assert!(clip.bottom() > text.pos.y + text.galley.size().y, "underline clipped: {clip:?}");
    }

    #[test]
    fn selection_bounds_normalize_reverse_and_full_ranges() {
        let mut grid = GridState { row: 5, col: 4, ..Default::default() };
        assert_eq!(grid.selection_bounds(), ((5, 4), (5, 4)));
        grid.selection = Some(((5, 4), (2, 7)));
        assert_eq!(grid.selection_bounds(), ((2, 4), (5, 7)));
        assert_eq!(grid.keyboard_cell(), (2, 7));
        grid.selection = Some(((MAX_ROW, MAX_COL), (1, 1)));
        assert_eq!(grid.selection_bounds(), ((1, 1), (MAX_ROW, MAX_COL)));
        grid.selection = Some(((1, 1), (MAX_ROW, MAX_COL)));
        assert_eq!(grid.keyboard_cell(), (5, 4));
    }

    #[test]
    fn copied_range_exports_displayed_values_and_escape_clears_it() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Clipboard text");
        host.apply(&id, vec![
            Operation::SetText { node_id: "1!A1".into(), text: "1".into() },
            Operation::SetText { node_id: "1!B1".into(), text: "2".into() },
            Operation::SetText { node_id: "1!B2".into(), text: "x".into() },
        ], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().select_for_test((1, 1), (2, 2));
        window.step(&mut host, "workbook.copy", json!({})).unwrap();
        let output = window.ctx.run(super::super::test_support::screen(1.0, 1280.0, 800.0), |ctx| { window.app.draw_frame(ctx); });
        assert!(output.platform_output.commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "1\t2\n\tx")));
        window.app.workbook_grids.get_mut(&id).unwrap().focus_cell = true;
        window.frame(&mut host, 1.0, Vec::new());
        assert!(window.app.workbook_grids[&id].grid_focused, "the grid has keyboard focus");
        let mut input = super::super::test_support::screen(1.0, 1280.0, 800.0);
        input.events.push(egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        let _ = window.ctx.run(input, |ctx| { window.app.handle_shortcuts(ctx); window.app.draw_frame(ctx); });
        assert!(!window.app.workbook_has_clip());
    }

    #[test]
    fn control_c_then_control_v_copies_the_focused_cells() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Keyboard clipboard");
        host.apply(&id, vec![Operation::SetText { node_id: "1!A1".into(), text: "42".into() }], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let board = window.app.board_rect.unwrap();
        let text = |label: &str| window.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5), _ => None,
        }).find(|p| board.contains(*p)).unwrap();
        let (a, b, row) = (text("A").x, text("B").x, text("1").y);
        window.click(&mut host, 1.0, Pos2::new(a, row), false);
        let modifiers = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        let mut input = super::super::test_support::screen(1.0, 1280.0, 800.0);
        input.modifiers = modifiers;
        input.events.push(egui::Event::Key { key: Key::C, physical_key: None, pressed: true, repeat: false, modifiers });
        let output = window.ctx.run(input, |ctx| { window.app.handle_shortcuts(ctx); window.app.draw_frame(ctx); });
        window.settle(&mut host);
        assert!(output.platform_output.commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "42")));
        for _ in 0..10 { window.frame(&mut host, 1.0, Vec::new()); }
        window.click(&mut host, 1.0, Pos2::new(b, row), false);
        assert!(window.app.workbook_has_clip(), "copy lost after choosing destination");
        assert_eq!((window.app.workbook_grids[&id].row, window.app.workbook_grids[&id].col), (1, 2));
        let mark = window.calls.len();
        let mut input = super::super::test_support::screen(1.0, 1280.0, 800.0);
        input.modifiers = modifiers;
        input.events.push(egui::Event::Key { key: Key::V, physical_key: None, pressed: true, repeat: false, modifiers });
        let _ = window.ctx.run(input, |ctx| { window.app.handle_shortcuts(ctx); window.app.draw_frame(ctx); });
        window.settle(&mut host);
        assert!(window.calls[mark..].iter().any(|(method, args, _)| method == "changes.apply" && args["operations"][0]["edit"]["action"] == "copy_range" && args["operations"][0]["edit"]["to"] == "B1:B1"), "calls: {:?}, message: {:?}", &window.calls[mark..], window.message());
    }

    #[test]
    fn delete_key_clears_the_selected_range() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Delete");
        host.apply(&id, vec![Operation::SetText { node_id: "1!A1".into(), text: "7".into() }], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let board = window.app.board_rect.unwrap();
        let text = |label: &str| window.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        }).find(|p| board.contains(*p)).unwrap();
        let cell = Pos2::new(text("A").x, text("1").y);
        window.click(&mut host, 1.0, cell, false);
        let mark = window.calls.len();
        window.frame(&mut host, 1.0, vec![egui::Event::Key { key: Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert!(window.calls[mark..].iter().any(|(method, args, _)| method == "changes.apply" && args["operations"][0]["edit"]["action"] == "clear_cells"));
    }

    #[test]
    fn empty_formula_bar_commit_sends_an_empty_cell_value() {
        use super::super::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "Formula bar");
        host.apply(&id, vec![Operation::SetText { node_id: "1!A1".into(), text: "7".into() }], [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).unwrap().input.clear();
        let mark = window.calls.len();
        window.app.submit_workbook_edit(&id);
        window.settle(&mut host);
        assert!(window.calls[mark..].iter().any(|(method, args, _)| method == "changes.apply"
            && args["operations"][0]["object_id"] == "1"
            && args["operations"][0]["edit"]["action"] == "set_cell_text"
            && args["operations"][0]["edit"]["cell"] == "A1"
            && args["operations"][0]["edit"]["text"] == ""));
    }

    #[test]
    fn drag_and_headers_select_ranges_in_the_workbook() {
        use super::super::test_support::{primary_button, Host, Window};
        use egui::epaint::Shape;

        let mut host = Host::start();
        let id = host.create("xlsx", "Selection");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        let board = window.app.board_rect.expect("workbook board");
        let text = |label: &str| window.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        }).find(|p| board.contains(*p)).unwrap_or_else(|| panic!("missing grid header {label}"));
        let (a, b, one, two) = (text("A"), text("B"), text("1"), text("2"));
        let first = Pos2::new(a.x, one.y);
        let last = Pos2::new(b.x, two.y);
        window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(first), primary_button(first, true)]);
        window.frame(&mut host, 1.0, vec![egui::Event::PointerMoved(last)]);
        window.frame(&mut host, 1.0, vec![primary_button(last, false)]);
        assert_eq!(window.app.workbook_grids[&id].selection_bounds(), ((1, 1), (2, 2)));
        window.draw(&mut host, 1.0);
        let shift = egui::Modifiers { shift: true, ..Default::default() };
        let at = Pos2::new(b.x, one.y);
        let mut input = super::super::test_support::screen(1.0, 1280.0, 800.0);
        input.modifiers = shift;
        input.events = vec![egui::Event::PointerMoved(at),
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: shift },
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: shift }];
        let _ = window.ctx.run(input, |ctx| { window.app.draw_frame(ctx); });
        window.settle(&mut host);
        assert_eq!(window.app.workbook_grids[&id].selection_bounds(), ((1, 1), (1, 2)));
        for (key, modifiers, expected) in [
            (Key::ArrowDown, shift, ((1, 1), (2, 2))),
            (Key::A, egui::Modifiers { ctrl: true, command: true, ..Default::default() }, ((1, 1), (MAX_ROW, MAX_COL))),
        ] {
            let mut input = super::super::test_support::screen(1.0, 1280.0, 800.0);
            input.modifiers = modifiers;
            input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
            let _ = window.ctx.run(input, |ctx| { window.app.draw_frame(ctx); });
            window.settle(&mut host);
            assert_eq!(window.app.workbook_grids[&id].selection_bounds(), expected);
            window.draw(&mut host, 1.0);
        }
        window.click(&mut host, 1.0, b, false);
        assert_eq!(window.app.workbook_grids[&id].selection_bounds(), ((1, 2), (MAX_ROW, 2)));
        window.click(&mut host, 1.0, two, false);
        assert_eq!(window.app.workbook_grids[&id].selection_bounds(), ((2, 1), (2, MAX_COL)));
    }

    #[test]
    fn sparse_axis_handles_sizes_hidden_cells_and_lookup() {
        let axis = Axis::new(10.0, [(2, 20.0), (3, 0.0), (5, 15.0)]);
        assert_eq!((1..=7).map(|i| axis.offset(i)).collect::<Vec<_>>(), [0.0, 10.0, 30.0, 30.0, 40.0, 55.0, 65.0]);
        assert_eq!((axis.at(0.0, 6), axis.at(10.0, 6), axis.at(30.0, 6)), (1, 2, 4));
        assert_eq!(column_pixels(18.0, 8.0), 149.0);
        assert_eq!(column_pixels(8.38, 8.0), 72.0);
        assert_eq!(column_pixels(8.43, 7.0), 64.0);
        assert_eq!(row_pixels(15.0), 20.0);
    }

    #[test]
    fn general_alignment_uses_cell_type() {
        assert_eq!(horizontal_alignment("general", Some("number")), egui::Align::Max);
        assert_eq!(horizontal_alignment("general", Some("date")), egui::Align::Max);
        assert_eq!(horizontal_alignment("general", Some("text")), egui::Align::Min);
        assert_eq!(horizontal_alignment("general", Some("boolean")), egui::Align::Center);
        assert_eq!(horizontal_alignment("general", Some("error")), egui::Align::Center);
        assert_eq!(horizontal_alignment("centerContinuous", Some("number")), egui::Align::Center);
    }

    #[test]
    fn spill_stops_at_occupied_cells() {
        let occupied = [2, 5, 9];
        assert_eq!(spill_columns(5, &occupied, egui::Align::Min, 12), (5, 8));
        assert_eq!(spill_columns(5, &occupied, egui::Align::Max, 12), (3, 5));
        assert_eq!(spill_columns(5, &occupied, egui::Align::Center, 12), (3, 8));
    }

    #[test]
    fn parses_merged_ranges() {
        assert_eq!(merge_range("B2:D4"), Some(((2, 2), (4, 4))));
        assert_eq!(merge_range("D4:B2"), None);
    }
}
