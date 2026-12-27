//! The pure workbook grid and dialogs of the desktop window: no app glue, so this crate builds without designllm-desktop.

pub mod number_format;
pub mod filter;
pub mod calc_mode;
pub mod page_state;
pub mod defined_names;
pub mod trace;
pub mod error_check;
pub mod evaluate;
pub mod functions;
mod function_help;
pub mod pivot;
pub mod fill;
pub mod conditional;
pub mod validation;
pub mod data_tools;
#[cfg(test)]
pub mod label_truth_tests;

/// The alert of a refused cell entry, read from an error by the reply handler (replies.rs) to skip the generic notice.
pub use validation::refusal_alert;
pub mod page;
pub mod x5g;
pub mod format_painter;
pub mod styles;
pub mod table_tools;
pub mod find;
pub mod split;
pub mod charts;
pub use number_format::format_summary_number;

use designllm_contracts::{Intent, Operation, Worksheet};
use designllm_desktop_ui::{theme, widgets};
use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui};

pub const ROW: f32 = 27.0;
pub const GUTTER: f32 = 48.0;
pub const MAX_ROW: u32 = a1::MAX_ROW;
pub const MAX_COL: u32 = a1::MAX_COLUMN;

use designllm_workbook_render::a1;
/// Letters of a one-based column (`A`, `AB`); column 0 has none.
pub use designllm_workbook_render::a1::column_letters as column_name;
/// A cell address such as `B2` or `$B$2` as one-based (row, column), inside the sheet.
pub use designllm_workbook_render::a1::parse_cell as parse_address;

pub const NUMBER_FORMATS: [(&str, &str, &str); 11] = [
    ("general", "일반", "General"), ("number", "숫자", "#,##0.00"),
    // The codes Excel 16 (Korean) writes to the file: a literal ₩ is quoted, a literal minus in the negative section is escaped.
    ("currency", "통화", "\"₩\"#,##0"), ("accounting", "회계", "_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-"),
    ("short_date", "간단한 날짜", "yyyy-mm-dd"), ("long_date", "자세한 날짜", "yyyy\"년\"\\ m\"월\"\\ d\"일\"\\ dddd"),
    ("time", "시간", "h:mm:ss AM/PM"), ("percentage", "백분율", "0.00%"),
    ("fraction", "분수", "# ?/?"), ("scientific", "지수", "0.00E+00"), ("text", "텍스트", "@"),
];

pub fn number_category(code: &str) -> &'static str {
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

pub fn decimal_format(code: &str, display: &str, increase: bool) -> String {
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

pub struct Axis {
    default: f32,
    changes: Vec<(u32, f32, f32)>,
}

impl Axis {
    pub fn scale(&mut self, zoom: f32) {
        self.default *= zoom;
        for (_, size, total) in &mut self.changes { *size *= zoom; *total *= zoom; }
    }
    pub fn new(default: f32, values: impl IntoIterator<Item = (u32, f32)>) -> Self {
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
    pub fn offset(&self, index: u32) -> f32 {
        let i = self.changes.partition_point(|v| v.0 < index);
        (index.saturating_sub(1) as f32 * self.default + if i == 0 { 0.0 } else { self.changes[i - 1].2 }).max(0.0)
    }
    pub fn size(&self, index: u32) -> f32 {
        self.changes.binary_search_by_key(&index, |v| v.0).ok().map_or(self.default, |i| self.changes[i].1)
    }
    pub fn at(&self, offset: f32, limit: u32) -> u32 {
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
pub struct Band {
    pub row: u32,
    pub rows: u32,
    pub col: u32,
    pub cols: u32,
    pub base_y: f32,
    pub base_x: f32,
    pub height: f32,
    pub width: f32,
}

impl Band {
    pub fn new(x_axis: &Axis, y_axis: &Axis, (row, rows): (u32, u32), (col, cols): (u32, u32)) -> Self {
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
    pub fn pins_row(&self, r: u32) -> bool {
        self.rows > 0 && (self.row..self.row + self.rows).contains(&r)
    }
    pub fn pins_col(&self, c: u32) -> bool {
        self.cols > 0 && (self.col..self.col + self.cols).contains(&c)
    }
    /// The first row and column of the scrolling area, the ones right after the band.
    pub fn scroll_row(&self) -> u32 {
        if self.rows > 0 { self.row + self.rows } else { 1 }
    }
    pub fn scroll_col(&self) -> u32 {
        if self.cols > 0 { self.col + self.cols } else { 1 }
    }
    /// Position of a row's top edge, measured from the window origin.
    pub fn y(&self, y_axis: &Axis, r: u32) -> f32 {
        y_axis.offset(r) - self.base_y
    }
    /// Position of a column's left edge, measured from the window origin.
    pub fn x(&self, x_axis: &Axis, c: u32) -> f32 {
        x_axis.offset(c) - self.base_x
    }
    /// Scroll offset that puts `index` at the start of the scrolling area. Indexes inside the band need no scroll.
    pub fn scroll_to(&self, axis: &Axis, index: u32, start: u32) -> f32 {
        (axis.offset(index.max(start)) - axis.offset(start)).max(0.0)
    }
}

pub fn column_pixels(width: f64, mdw: f64) -> f32 { (if width.is_finite() { width.clamp(0.0, 255.0) } else { 8.43 } * mdw + 5.0).trunc() as f32 }
pub fn row_pixels(height: f64) -> f32 { (if height.is_finite() { height.clamp(0.0, 409.0) } else { 15.0 } * 4.0 / 3.0) as f32 }

pub fn axes(ws: &Worksheet, mdw: f64) -> (Axis, Axis) {
    let mut columns = std::collections::BTreeMap::new();
    for col in &ws.column_widths {
        for c in col.min.max(1)..=col.max.min(MAX_COL) {
            columns.insert(c, if col.hidden { 0.0 } else { column_pixels(col.width, mdw) });
        }
    }
    let mut rows: std::collections::BTreeMap<u32, f32> = ws.row_heights.iter().filter_map(|(r, h)| r.parse::<u32>().ok().filter(|r| (1..=MAX_ROW).contains(r)).map(|r| (r, row_pixels(*h)))).collect();
    for &r in ws.hidden_rows.range(1..=MAX_ROW) { rows.insert(r, 0.0); }
    (Axis::new(column_pixels(ws.default_column_width.unwrap_or(8.43), mdw), columns), Axis::new(row_pixels(ws.default_row_height.unwrap_or(15.0)), rows))
}

pub fn horizontal_alignment(align: &str, kind: Option<&str>) -> egui::Align {
    match align.to_ascii_lowercase().as_str() {
        "center" | "centre" | "centercontinuous" => egui::Align::Center,
        "right" => egui::Align::Max,
        "general" | "" => match kind { Some("number" | "date") => egui::Align::Max, Some("boolean" | "error") => egui::Align::Center, _ => egui::Align::Min },
        _ => egui::Align::Min,
    }
}

pub fn spill_columns(col: u32, occupied: &[u32], align: egui::Align, limit: u32) -> (u32, u32) {
    let index = occupied.partition_point(|&c| c < col);
    let left = if align == egui::Align::Min { col } else { index.checked_sub(1).map_or(1, |i| occupied[i] + 1) };
    let next = occupied.partition_point(|&c| c <= col);
    let right = if align == egui::Align::Max { col } else { occupied.get(next).map_or(limit, |c| c.saturating_sub(1)) };
    (left, right)
}

/// A range written top-left first (`B2:D4`, or one cell) as its two corners; `None` for a range written the other way round.
pub fn merge_range(s: &str) -> Option<((u32, u32), (u32, u32))> {
    let (a, b) = a1::parse_corners(s)?;
    (a.0 <= b.0 && a.1 <= b.1).then_some((a, b))
}

pub fn paint_border(painter: &egui::Painter, a: Pos2, b: Pos2, style: &str, color: Color32) {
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
pub struct GridClip { pub sheet: usize, pub range: String, pub cut: bool, pub marquee: bool }

type FormatOverrides = std::collections::BTreeMap<trace::Cell, designllm_workbook_render::CfOverride>;

#[derive(Default)]
pub struct GridState {
    pub clip: Option<GridClip>,
    /// The X5-G tools' UI state: format painter, find dialog, formula bar, viewport width.
    pub x5g: x5g::State,
    /// The charts of the workbook in the grid (X5-F): pictures, selection, drag, dialog and the queued requests.
    pub charts: charts::ChartState,
    pub clipboard_text: Option<String>,
    pub sheet: usize,
    pub row: u32,
    pub col: u32,
    pub selection: Option<((u32, u32), (u32, u32))>,
    pub dragging: bool,
    pub address: String,
    pub original: String,
    pub input: String,
    pub revision: u64,
    pub pending: Option<u64>,
    pub save_after: bool,
    pub confirmed: Option<u64>,
    pub jump: bool,
    pub live_jump: bool,
    pub focus: bool,
    pub follow: Option<(usize, u32, u32)>,
    pub focus_cell: bool,
    pub grid_focused: bool,
    pub requested_fonts: std::collections::HashSet<String>,
    pub rename: Option<(usize, String, bool)>,
    pub rename_pending: bool,
    pub scroll_x: f32,
    pub scroll_max: f32,
    pub scroll_page: f32,
    pub scroll_override: bool,
    /// The scroll of the scrolling pane when the sheet opens. Applied one frame late: the first frame does not know the
    /// content size yet, so egui would clamp the offset to zero.
    pub open_scroll: Option<(f32, f32)>,
    pub open_scroll_armed: bool,
    pub tab_scroll: Option<usize>,
    pub tab_position: usize,
    pub last_tab_sheet: Option<usize>,
    pub editing: bool,
    filter_menu: Option<filter::FilterMenu>,
    /// Top-left visible cell (one-based) as the last frame drew it; a freeze split counts from it.
    pub view_origin: (u32, u32),
    /// A fill-handle drag in progress (`fill.rs`).
    pub fill: Option<fill::FillDrag>,
    /// The page layout view: the page-break preview switch and the print preview window (`print_preview.rs`).
    pub page: crate::page_state::PageState,
    /// The conditional-format window (rule manager or new-rule dialog) and the data-validation dialog (`conditional.rs`, `validation.rs`).
    pub cf_dialog: Option<conditional::CfDialog>,
    /// The defined-name windows (이름 관리자, 새 이름, 선택 영역에서 이름 만들기; `defined_names.rs`).
    pub name_dialog: Option<defined_names::NameDialog>,
    /// The pivot-table windows (피벗 테이블 만들기, 피벗 테이블 필드; `pivot.rs`).
    pub pivot_dialog: Option<pivot::PivotDialog>,
    pub dv_dialog: Option<validation::DvDraft>,
    pub data_tools: data_tools::State,
    /// The alert of a refused entry (Stop, or Warning and Information until the user answers it).
    pub message_alert: Option<validation::RefusalAlert>,
    /// 잘못된 데이터 표시: the validation circles of the cells on screen.
    pub show_invalid: bool,
    /// 수식 표시: formula cells paint their formulas instead of their values.
    pub show_formulas: bool,
    /// The trace arrows of the open workbook (`trace.rs`).
    pub trace: trace::TraceState,
    /// The error checking of this view (`error_check.rs`).
    pub error: error_check::ErrorState,
    /// The 함수 삽입 window (`functions.rs`), and the functions chosen most recently, newest first (최근 사용 항목).
    pub function_dialog: Option<functions::FunctionDialog>,
    pub evaluate: Option<evaluate::EvaluateDialog>,
    /// The formula bar's selection (char positions, start and end), as the text edit last had it.
    pub formula_cursor: Option<(usize, usize)>,
    /// A caret position the formula bar takes on its next frame (set by a command that inserts text).
    pub formula_cursor_set: Option<usize>,
    pub recent_functions: Vec<&'static str>,
    /// The conditional-format overrides of a sheet, by revision.
    pub cf_cache: Option<(u64, usize, std::sync::Arc<FormatOverrides>)>,
}

pub fn workbook_font(ui: &Ui, requested: &mut std::collections::HashSet<String>, name: &str, bold: bool, italic: bool, size: f32) -> egui::FontId {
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

impl GridState {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn select_for_test(&mut self, a: (u32, u32), b: (u32, u32)) {
        self.selection = Some((a, b));
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn destination_for_test(&mut self, a: (u32, u32), b: (u32, u32)) {
        (self.row, self.col) = a;
        self.selection = Some((a, b));
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_pending_for_test(&mut self, ticket: u64) {
        self.pending = Some(ticket);
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn formula_bar_for_test(&self) -> &str {
        &self.input
    }
    /// The formula bar of a selected formula cell whose formula is `text` (what `choose` loads from the cell).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_formula_for_test(&mut self, text: &str) {
        self.original = text.to_owned();
        self.input = text.to_owned();
    }
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    pub fn has_edits(&self) -> bool {
        self.input != self.original || self.pending.is_some()
    }
    pub fn choose(&mut self, sheet: usize, row: u32, col: u32, ws: &Worksheet, revision: u64) {
        self.sheet = sheet;
        self.row = row;
        self.col = col;
        self.selection = None;
        self.address = format!("{}{row}", column_name(col));
        self.original = ws.cells.get(&self.address).map(|cell| cell.input.clone()).unwrap_or_default();
        self.input.clone_from(&self.original);
        self.revision = revision;
    }

    pub fn selection_bounds(&self) -> ((u32, u32), (u32, u32)) {
        let (a, b) = self.selection.unwrap_or(((self.row, self.col), (self.row, self.col)));
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    }

    pub fn keyboard_cell(&self) -> (u32, u32) {
        self.selection.map(|v| v.1).filter(|&(r, c)| r != MAX_ROW && c != MAX_COL).unwrap_or((self.row, self.col))
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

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
        assert_eq!(merge_range("B2"), Some(((2, 2), (2, 2))));
        assert_eq!(parse_address("$B$2"), Some((2, 2)));
        assert_eq!((column_name(0), column_name(28)), (String::new(), "AB".to_owned()));
    }

    #[test]
    fn hidden_rows_outside_the_sheet_do_not_move_the_rows() {
        let ws: Worksheet = serde_json::from_value(serde_json::json!({
            "name": "S", "visible": true, "rows": 0, "columns": 0, "cells": {}, "merges": [], "column_widths": [],
            "row_heights": {}, "hidden_rows": [0, 3, MAX_ROW + 1]
        }))
        .expect("a worksheet");
        let (_, rows) = axes(&ws, 7.0);
        let default = rows.size(1);
        assert_eq!(rows.offset(2), default, "row 0 hides nothing");
        assert_eq!(rows.size(3), 0.0);
        assert_eq!(rows.offset(5), 3.0 * default);
    }
}
