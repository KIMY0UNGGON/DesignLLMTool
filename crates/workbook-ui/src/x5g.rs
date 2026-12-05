//! X5-G workbook tools: 서식 복사, 셀 스타일, 표로 서식 지정, 찾기 및 선택, 보기 탭 (눈금선, 머리글, 수식 입력줄,
//! 확대/축소, 나누기). Each command sends the edits the Excel command maps to; the engine writes the file. The UI state
//! (painter, dialog, formula bar, split drag) lives in `State` on the grid of the sheet and is not saved in the file.


use super::*;
pub use designllm_contracts::{OfficeEdit, Worksheet};
pub use serde_json::Value;

/// Every command this module runs. The router in `workbook_x5g_command` and the dispatcher both read this list.
pub const IDS: &[&str] = &[
    "workbook.format_painter",
    "workbook.cell_style_apply",
    "workbook.cell_style_new",
    "workbook.cell_style_modify",
    "workbook.cell_style_delete",
    "workbook.table_style",
    "workbook.table_totals",
    "workbook.table_total_function",
    "workbook.table_banded_rows",
    "workbook.table_banded_columns",
    "workbook.table_first_column",
    "workbook.table_last_column",
    "workbook.find",
    "workbook.replace",
    "workbook.goto",
    "workbook.view_gridlines",
    "workbook.view_headings",
    "workbook.view_formula_bar",
    "workbook.zoom_100",
    "workbook.zoom_selection",
    "workbook.split",
    "workbook.cell_style_dialog",
    "workbook.cell_style_duplicate",
    "workbook.table_header",
    "workbook.table_filter",
    "workbook.table_resize",
    "workbook.table_to_range",
    "workbook.table_rename",
];

/// Whether this module runs `id`.
pub fn handles(id: &str) -> bool {
    IDS.contains(&id)
}

/// UI state of one grid for the X5-G tools. The fields that the drawing code reads are set there, the rest by the commands.
#[derive(Default)]
pub struct State {
    /// The armed format painter, if any.
    pub painter: Option<format_painter::Painter>,
    /// The find and replace dialog (찾기 및 바꾸기), and the 이동 dialog.
    pub find: find::Dialog,
    /// Whether the formula bar is hidden (보기 > 수식 입력줄). UI only.
    pub formula_bar_hidden: bool,
    /// Width of the grid area in points, set while drawing. Zoom to selection uses it.
    pub viewport_width: f32,
    /// The scroll offsets of the split panes (보기 > 나누기), kept in step with the file.
    pub split: split::Scroll,
    /// The 스타일 dialog (셀 스타일 새로 만들기 and 수정), while it is open.
    pub style_dialog: Option<styles::Dialog>,
    /// The 필터 단추 state that the desktop last set for each table, by table name. The file does not report the state.
    pub table_filters: std::collections::HashMap<String, bool>,
}

/// The sheet the grid is on. Rows and columns are one-based, as the grid keeps them.
pub struct Sheet<'a> {
    pub index: usize,
    /// The one-based sheet number that `object_id` takes.
    pub object_id: String,
    pub data: &'a Worksheet,
    pub active: (u32, u32),
    pub selection: ((u32, u32), (u32, u32)),
}

/// Parses an A1 cell or range (`B2`, `$B$2:C5`) into one-based (row, column) bounds.
pub fn parse_area(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    let (r1, c1) = parse_cell(first)?;
    let (r2, c2) = parse_cell(last)?;
    Some(((r1.min(r2), c1.min(c2)), (r1.max(r2), c1.max(c2))))
}

fn parse_cell(text: &str) -> Option<(u32, u32)> {
    let text: String = text.trim().chars().filter(|c| *c != '$').collect();
    let letters: String = text.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &text[letters.len()..];
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let column = letters.to_ascii_uppercase().bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1));
    let row: u32 = digits.parse().ok()?;
    (row >= 1).then_some((row, column))
}

pub fn inside(bounds: ((u32, u32), (u32, u32)), (row, col): (u32, u32)) -> bool {
    let ((top, left), (bottom, right)) = bounds;
    (top..=bottom).contains(&row) && (left..=right).contains(&col)
}

/// The A1 address of a one-based (row, column) cell.
pub fn a1(row: u32, column: u32) -> String {
    format!("{}{}", column_name(column), row)
}

/// The A1 text of one-based bounds, such as `B2:C5`; a single cell gives `B2:B2`.
pub fn a1_range(bounds: ((u32, u32), (u32, u32))) -> String {
    let ((top, left), (bottom, right)) = bounds;
    format!("{}:{}", a1(top, left), a1(bottom, right))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_handles_only_the_x5g_commands() {
        for id in IDS {
            assert!(handles(id), "{id}");
        }
        assert!(!handles("workbook.freeze_panes"));
        assert!(!handles("view.zoom_in"));
    }

    #[test]
    fn x5g_addresses_convert_both_ways() {
        assert_eq!(a1(1, 1), "A1");
        assert_eq!(a1(10, 28), "AB10");
        assert_eq!(a1_range(((1, 1), (2, 3))), "A1:C2");
        assert_eq!(parse_area("B2:C3"), Some(((2, 2), (3, 3))));
        assert!(inside(((2, 2), (3, 3)), (3, 3)));
        assert!(!inside(((2, 2), (3, 3)), (4, 3)));
    }
}
