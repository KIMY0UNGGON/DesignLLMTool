//! 찾기 및 바꾸기 and 이동 (홈 > 편집 > 찾기 및 선택). 모두 찾기 and 다음 찾기 search the cells the grid holds (formula text
//! or displayed value, with 대/소문자 구분 and 전체 셀 내용 일치). 바꾸기 changes the active cell and 모두 바꾸기 changes the
//! selection (or the sheet when one cell is selected) through the engine's `ReplaceText` edit. Cell notes are not searched.


use super::x5g::*;
pub use designllm_contracts::{FindLookIn, FindOptions, FindSearch, OfficeEdit, WorkbookCell};

/// The dialog state. The dialog and the 이동 box are UI state; they are not saved in the file.
#[derive(Clone, Debug, Default)]
pub struct Dialog {
    pub open: bool,
    /// Shows the 바꿀 내용 field and the replace buttons.
    pub replace_mode: bool,
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub entire_cell: bool,
    /// Search the displayed values (true) or the formula text (false, 찾는 위치: 수식).
    pub in_values: bool,
    /// Search column by column (true) or row by row (false, 검색: 행).
    pub by_columns: bool,
    /// The results of 모두 찾기: one-based (row, column) of each matching cell, in search order.
    pub results: Vec<(u32, u32)>,
    pub message: String,
    pub goto_open: bool,
    pub goto_text: String,
    /// A 이동 to a range that waited for an entry on the bar (`x5g_select`); see `settle_pending_move`.
    pub pending_move: Option<PendingMove>,
}

/// A 이동 to a range whose entry on the bar had to be applied first: the range is selected once the move has happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingMove {
    pub sheet: usize,
    pub bounds: ((u32, u32), (u32, u32)),
}

/// What the dialog asked for this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FindAction {
    FindAll,
    FindNext,
    ReplaceOne,
    ReplaceAll,
    Select(usize),
    Goto,
}

fn cell_text(cell: &WorkbookCell, in_values: bool) -> &str {
    if in_values {
        &cell.display
    } else {
        &cell.input
    }
}

pub fn hits(text: &str, dialog: &Dialog) -> bool {
    if dialog.find.is_empty() {
        return false;
    }
    let fold = |text: &str| if dialog.match_case { text.to_owned() } else { text.to_lowercase() };
    let (text, find) = (fold(text), fold(&dialog.find));
    if dialog.entire_cell {
        text == find
    } else {
        text.contains(&find)
    }
}

/// The matching cells in search order (by rows, or by columns), one-based. `within` limits the search to a range.
pub fn matching_cells(data: &Worksheet, dialog: &Dialog, within: Option<((u32, u32), (u32, u32))>) -> Vec<(u32, u32)> {
    let mut found: Vec<(u32, u32)> = data
        .cells
        .iter()
        .filter_map(|(address, cell)| {
            let at = parse_area(address)?.0;
            if within.is_some_and(|bounds| !inside(bounds, at)) {
                return None;
            }
            hits(cell_text(cell, dialog.in_values), dialog).then_some(at)
        })
        .collect();
    if dialog.by_columns {
        found.sort_by_key(|(row, column)| (*column, *row));
    } else {
        found.sort();
    }
    found
}

/// The search order key of a cell: (row, column) when searching by rows, (column, row) when by columns.
pub fn order_key(at: (u32, u32), by_columns: bool) -> (u32, u32) {
    if by_columns {
        (at.1, at.0)
    } else {
        at
    }
}

pub fn options(dialog: &Dialog) -> FindOptions {
    FindOptions {
        match_case: dialog.match_case,
        entire_cell: dialog.entire_cell,
        look_in: if dialog.in_values { FindLookIn::Values } else { FindLookIn::Formulas },
        search: if dialog.by_columns { FindSearch::ByColumns } else { FindSearch::ByRows },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(find: &str) -> Dialog {
        Dialog { find: find.to_owned(), ..Dialog::default() }
    }

    #[test]
    fn x5g_find_text_respects_case_and_whole_cell() {
        assert!(hits("xABy", &dialog("ab")));
        assert!(!hits("xABy", &Dialog { match_case: true, ..dialog("ab") }));
        let whole = Dialog { entire_cell: true, ..dialog("ab") };
        assert!(hits("AB", &whole));
        assert!(!hits("ABC", &whole));
        assert!(!hits("anything", &dialog("")));
    }

    #[test]
    fn x5g_find_order_follows_the_search_direction() {
        assert_eq!(order_key((2, 5), false), (2, 5));
        assert_eq!(order_key((2, 5), true), (5, 2));
    }

    #[test]
    fn x5g_find_options_map_the_dialog_flags() {
        let found = options(&Dialog { in_values: true, by_columns: true, match_case: true, entire_cell: true, ..Dialog::default() });
        assert!(found.match_case && found.entire_cell);
        assert!(matches!(found.look_in, FindLookIn::Values));
        assert!(matches!(found.search, FindSearch::ByColumns));
        let default = options(&Dialog::default());
        assert!(matches!(default.look_in, FindLookIn::Formulas));
        assert!(matches!(default.search, FindSearch::ByRows));
    }
}
